-- contract: `set not null` 이 옛 판(v0.5.393·c4c561ae, N1 뒤)을 깨지 않는다 — 옛 판도 글을 넣는 두 길(msg_post `lane_at_insert` 는 Option 아닌 Lane 을 bind, 233·234 bg_round 는 'work')에서 언제나 칸을 싣고 null 을 쓰지 않는다.
-- CL-9 N3 — 글의 칸(`lane`)을 빼놓을 수 없게 한다: 기본값 `human`, NOT NULL.
--
-- 앞 단계: 224 가 칸을 null 허용으로 더했고, N1(`core/chat_lane.rs`)부터 글을 넣는 INSERT 가 언제나 칸을 싣고,
-- 241 이 칸이 빈 옛 글을 같은 규칙으로 한 번에 채웠다. 그래서 이 판에서는 칸이 빈 글이 없어야 한다.
--
-- 글을 넣는 길은 둘뿐이고 둘 다 칸을 싣는다: 글 쓰기 한 길(`msg_post`, golden `post_insert` 의 `lane` 칸)과
-- 기억 정리 회차 뿌리 글(233·234 `bg_round_*`, `'work'`). 시스템 줄도 글 쓰기 한 길을 탄다. TS 몫으로 넘기는 갈래
-- (`Outcome::ToTs`)는 INSERT 앞에서 롤백하고 아무것도 쓰지 않는다(TS 서버는 11-21 에 지웠다). 기본값 `human` 은 칸을
-- 적지 않은 INSERT(시험 픽스처·손 SQL)가 실패하지 않게 하는 자리다 — 판정을 못 하면 사람 칸(숨기지 않는 쪽)이라는 규칙 4 와 같다.
--
-- **멈춤 조건**: 칸이 빈 글이 하나라도 남아 있으면 바꾸지 않고 오류로 멈춘다. 241 이관이 끝나기 전이거나, 칸을 싣지 않는
-- 옛 판(N1 앞)이 그 사이 글을 썼다는 뜻이다. 그때는 `select message_lane_backfill();`(241)로 남은 글을 채운 뒤 다시 돌린다.
--
-- 되돌리기: 이 마이그레이션 뒤에는 칸을 null 로 되돌릴 수 없다 — 241 기록 표로 「칸이 빈 글」 몫(원래 칸 null)을 되돌리던
-- UPDATE 는 NOT NULL 에 걸려 실패한다. 옛 찍기 글 몫(원래 칸 `work`)은 그대로 되돌릴 수 있다(`b.prior_lane is not null` 인 줄만).
-- 이 마이그레이션 자체를 거두려면 `alter table message alter column lane drop not null, alter column lane drop default;`.
--
-- **잠금**: 실행기는 이 파일을 트랜잭션 하나로 돌린다. `set not null` 은 ACCESS EXCLUSIVE 잠금 아래 표를 한 번 훑는다
-- (행마다 null 하나를 보는 값싼 일이지만 message 는 가장 큰 표다 — 운영 최대 테넌트 글 약 10만). 앞의 멈춤 조건 확인도 한 번 훑는다.
-- 그동안 message 의 읽기·쓰기가 기다린다. 기본값만 더하는 것은 카탈로그만 고친다(표를 다시 쓰지 않는다).

do $$
declare
  n bigint;
begin
  select count(*) into n from message where lane is null;
  if n > 0 then
    raise exception 'CL-9 N3: % message rows still have no lane — run migration 241 (select message_lane_backfill();) and retry', n
      using errcode = 'check_violation';
  end if;
end
$$;

alter table message
  alter column lane set default 'human',
  alter column lane set not null;
