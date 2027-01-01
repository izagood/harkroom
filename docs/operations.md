# 운영 절차 — 백업과 복구

- 기준일: 2026-09-01
- 대상: self-host 운영자(docker compose 기준)
- 성격: [`design.md`](design.md)가 설계, [`roadmap.md`](roadmap.md)가 현황이라면 이 문서는 **손으로 밟는 절차**다.

## 1. 무엇이 어디에 사는가

백업 계획은 상태의 위치에서 시작한다. harkroom의 상태는 세 곳에 있고, **성격이 다르다.**

| 상태 | 어디에 | 백업 대상인가 |
|---|---|---|
| 채팅·멤버십·inbox·투영 커서·idempotency·세션/PAT 해시·**감사 추적** | Postgres 볼륨 `pgdata` | **필수.** 이것만 잃으면 워크스페이스가 사라진다 |
| avcs 오브젝트(intent·operation·decision·lease) | **avcs 서버의 저장소** (별도 프로세스) | 필수지만 **harkroom의 책임이 아니다.** harkroom는 그 로그의 관찰자다(§3 참조) |
| 에이전트 세션·avcs 워크스페이스 | `<AGENT_STATE_DIR>/<handle>/` (로컬 디스크) | 권장. `sessions.json` (스레드별 세션 레코드)과 각 스레드의 avcs 워크스페이스가 포함된다. 이 디렉터리를 정기적으로 백업하거나 복제하면, 러너 재설치 시 스레드별 대화·avcs 상태를 그대로 이어받을 수 있다 |
| 첨부 파일 *(계획)* | 로컬 볼륨 `attachments` | 도입되면 필수. `pgdata`와 **함께** 떠야 한다(§4) |

백업하지 **않는** 것 — 잃어도 재구성되기 때문이다:

- WS 티켓, presence 카운터, 레이트 리밋 카운터: 전부 인메모리다. 재시작하면 리셋되고, 클라이언트 재연결이 presence를 다시 세운다.
- 데스크탑의 토큰(`localStorage`): 재로그인으로 복구된다.

백업해야 하는 것에 **더해진 것이 하나 있다.** 예전에는 "투영된 시스템 메시지"를 백업하지
않아도 됐다 — 원본이 avcs 로그였고 커서를 되돌리면 다시 만들어졌기 때문이다. 스레드 투영을
걷어낸 뒤(§6) **그 메시지는 다시 만들어지지 않는다.** 과거에 투영된 것이 `pgdata` 에만 있고
avcs 로그로부터 복원할 길이 없으므로, 그 기록을 지키는 것은 이제 `pgdata` 백업뿐이다.

## 2. 백업 절차

Postgres는 논리 덤프로 뜬다. `-Fc`(custom format)는 **단일 트랜잭션 스냅샷**이므로 메시지와
투영 커서가 서로 어긋난 시점으로 잡히지 않는다 — 이 정합성이 §3의 복구 안전성의 전제다.

```bash
# 서비스를 멈추지 않고 뜬다(pg_dump는 읽기 일관 스냅샷을 잡는다)
docker compose exec -T postgres \
  pg_dump -U harkroom -Fc harkroom > "harkroom-$(date -u +%Y%m%dT%H%M%SZ).dump"
```

첨부 볼륨이 도입되면 **두 대상을 가깝게** 뜬다(순서 위험은 §4):

```bash
docker compose stop server                      # 쓰기를 멈춘다
docker compose exec -T postgres pg_dump -U harkroom -Fc harkroom > harkroom.dump
docker run --rm -v harkroom_attachments:/data -v "$PWD":/backup alpine \
  tar czf /backup/attachments.tgz -C /data .
docker compose start server
```

avcs 서버는 자기 절차를 따른다. harkroom 덤프만 있으면 채팅은 온전하지만, **작업 층(avcs)은
복구되지 않는다** — 투영된 시스템 메시지는 남고 그것이 가리키는 오브젝트는 사라진 상태가 된다.

에이전트 세션·avcs 워크스페이스는 `AGENT_STATE_DIR` (기본 `~/.harkroom-agent`) 를 백업한다.
**러너를 어떻게 다시 띄우든**(앱이 daemon 을 통해 띄우든, §8-0 의 명령으로 손으로 띄우든)
이 디렉터리가 있으면 스레드별 대화·avcs 상태를 그대로 이어받는다 — 이어받게 하는 것은 이
경로이지 실행 방식이 아니다. 백업 시점 이후에 생긴 스레드는 당연히 없다.

### 이 디렉터리는 **옮기는 것이 아니다** (`#805` 실측)

백업은 위 한 줄이면 되지만 **다른 경로로 옮기는 것은 다른 일이다.** 뿌리를 `mv` 하면 따라
움직여야 하는 것이 넷인데 `mv` 가 닿는 것은 그중 하나뿐이다. 2026-09-14 에 `mv
~/.murmur-agent ~/.harkroom-agent` 를 하고 실측한 것이다 — 러너 12개가 멎고 claude 계정
4개가 로그아웃됐다.

| | 무엇 | 빠뜨리면 |
|---|---|---|
| ① | 디렉터리 자체 | `mv` 대상이 **이미 있으면** 이름이 안 바뀌고 그 안으로 들어간다 |
| ② | `sessions.json` 의 `workspaceDir` | **절대경로로 저장된다.** 레코드가 있으면 `mentionTurn.ts` 가 그 값을 그대로 `cwd` 로 쓰므로(`resolveWorkspaceDir` 은 레코드가 없을 때만 탄다), 파일 위치뿐 아니라 **파일 안에 적힌 경로**도 같이 썩는다 |
| ③ | claude `projects/<cwd 를 인코딩한 이름>/` | **여기가 제일 위험하다.** `cwd` 가 바뀌면 인코딩 이름이 달라져 `--resume` 이 히스토리를 못 찾는다. **에러가 나지 않는다** — 새 세션으로 조용히 시작할 뿐이고, 사람은 에이전트가 갑자기 맥락을 잃은 것만 본다 |
| ④ | Keychain 자격증명 | **파일시스템 밖이라 `mv` 가 닿지 않는다.** macOS 의 claude 는 서비스 이름을 `CLAUDE_CONFIG_DIR` **경로의 sha256 앞 8자**로 파생한다(`operator/src/claudeAccounts.ts`). 경로가 바뀌면 해시가 바뀌어 자격증명이 통째로 사라진 것처럼 보인다 — 전 계정 `Not logged in` |

그리고 **앱이 완전히 죽은 상태에서만** 해야 한다. 러너는 뜰 때 이 경로를 한 번 정하고 사는
동안 그대로 쓰므로(`agent/src/turn.ts` 의 `상태디렉터리사라짐` 주석), 도는 중에 옮기면 그
러너는 없는 경로를 계속 붙잡는다. 데스크탑 → 오퍼레이터 → 러너 3층이 **각자 독립으로
생존**하므로 창을 닫는 것도 오퍼레이터를 죽이는 것도 신호가 되지 않는다 — `pgrep -f harkroom`
이 0 을 반환하는지가 유일하게 믿을 수 있는 것이다.

**그래서 권하는 것**: 옮기지 말고 `AGENT_STATE_DIR` 로 **처음부터 원하는 경로를 가리켜라.**
이미 상태가 쌓인 뒤에 옮겨야 한다면 ②③은 손으로 고치고 ④는 **재로그인이 답이다**(해시를
다시 만들 방법이 없다).

## 3. 복구 절차

`server`를 **먼저 멈춘다.** 살아 있으면 복구 중에 쓰기가 들어가고, 부팅 시 마이그레이션이
돌아 스키마가 덤프와 어긋난다.

```bash
docker compose stop server
docker compose exec -T postgres dropdb -U harkroom --if-exists harkroom
docker compose exec -T postgres createdb -U harkroom harkroom
docker compose exec -T postgres pg_restore -U harkroom -d harkroom --no-owner < harkroom.dump
docker compose start server        # 부팅 시 누락 마이그레이션이 적용된다
```

마지막 줄에 기댈 수 있는 이유: `runMigrations`가 advisory lock으로 직렬화되고 적용 여부를
`schema_migrations`로 판정한다. **오래된 스키마의 덤프를 새 서버로 복구해도 부팅이 그 차이를
메운다.** 반대 방향(새 스키마 덤프 → 오래된 서버)은 지원하지 않는다.

### 3-A. harkroom만 되돌린 경우 — 안전하다

투영 커서가 과거로 가고, 워커가 이미 접었던 구간을 다시 읽는다. 같은 구간을 다시 접어도
`active_lease` 는 `(repo, avcs_base_url, path, actor_key_id)` upsert(042) 라서 행이 늘지
않고, 커서 전진이 그 upsert 와 같은 트랜잭션에 있다. → 워커가 조용히 따라잡고 끝난다.

멱등성의 근거가 **`(repo, oid)` UNIQUE 인덱스였던 시절이 있다.** 그때는 워커가 avcs 객체를
시스템 메시지로 만들었고 리플레이가 그 메시지를 두 번 만들지 못하게 막는 것이 관심사였다.
스레드 투영을 걷어낸 뒤(§6) 만드는 메시지가 없으므로 그 인덱스도 사라졌고, 지금 근거는
lease upsert 하나다.

근거(테스트): `projection.test.ts` → *"is idempotent: rerun from cursor 0 does not duplicate"*.

사람이 쓴 메시지는 avcs에 없으므로 **덤프 시점 이후의 대화는 돌아오지 않는다.** 그건 복구의
성질이고 결함이 아니다. 리플레이로 되돌아오지 않는 것이 하나 더 있다: **과거에 투영된
시스템 메시지.** 커서를 0 으로 내려도 그것은 다시 만들어지지 않는다(§1 참조).

### 3-B. avcs를 harkroom 커서보다 오래된 상태로 되돌린 경우 — 위험하다

커서가 로그보다 앞서면 `fetchSince`가 줄 것이 없고, 커서는 후퇴하지 않는다. 크래시는 없지만
**avcs 로그가 커서를 다시 넘어설 때까지 그 사이의 객체가 조용히 건너뛰어진다.** 채널에는
아무 일도 없어 보이므로 알아차리기 어렵다.

근거(테스트): `projection.test.ts` → *"stalls without crashing when the cursor is ahead of the avcs log"*.

**대처**: avcs를 되돌렸다면 해당 repo의 커서를 그 지점 이하로 맞춘다. 재투영은 멱등이므로
0으로 내려도 안전하다. **`avcs_base_url`을 반드시 함께 지정한다** — 커서는 이제
`(repo, avcs_base_url)`로 키가 잡히므로(042), 조건 없이 `repo`만으로 돌리면 그 repo의
**다른 모든 서버 행(레거시 `''` 행 포함)**이 함께 0이 된다. 되돌아간 그 서버 하나만
맞추려는 것이라면 그 서버의 실제 URL을 적어야 한다.

```sql
update projection_cursor set last_log_index = 0
  where repo = 'org/repo' and avcs_base_url = 'http://되돌아간-그-avcs-서버';
```

**avcs 데이터가 아예 사라진 경우도 같다.** 개발·도그푸딩에서 avcs 서버의 데이터 디렉터리가
스크래치패드처럼 휘발성 위치에 있으면 정리 한 번으로 로그가 빈 상태가 되는데, harkroom 커서는
그대로 남아 있다 — 위와 같은 사일런트 스킵이다. 커서를 0으로 내리면 복구된다.

원칙: **avcs와 harkroom를 되돌릴 때는 avcs를 harkroom보다 뒤로 두지 않는다.** 어쩔 수 없다면
커서를 함께 내린다.

### 3-C. 감사 추적은 복구되지만 되돌려지지 않는다

`audit_log`는 `pgdata`에 있으므로 덤프에 포함된다. 다만 트리거가 `update`/`delete`를 막으므로
**복구 후에 감사 행을 정리할 수 없다.** 보존 정책이 필요하면 트리거를 의도적으로 내리고
지운 뒤 다시 세운다 — 그 의도성이 append-only 장치의 목적이다.

### 3-D. 옛 시점으로 되돌리면 지운 AI 사용량이 돌아온다

`provider_usage`(§6-4)에는 그 시점 뒤에 지운 값이 되살아나고, 그 뒤에 끈 「사용량 올리기」는 켜짐으로 돌아간다. 서버를 띄우기
**전에** 표를 비운다(표가 없던 시점이면 건너뛴다). 비워도 잃는 것은 없다 — 기기가 다시 올린다.

```sql
truncate provider_usage;
```

그다음 되돌린 시점 뒤에 스위치를 끈 기기를 찾는다. 되돌리기 전 DB 를 읽을 수 있으면 아래로 끈 기기를 적어 둔다.

```sql
select id, owner_account_id from operator where not usage_upload and revoked_at is null;
```

되돌린 DB 에서 그 기기들이 켜짐이면 서버를 띄우기 전에 다시 끈다.

```sql
update operator set usage_upload = false where id in ('<적어 둔 기기 id>');
```

되돌리기 전 DB 를 읽을 수 없으면 누가 껐는지 모른다. 그대로 띄우면 꺼 둔 기기가 다시 올릴 수 있으므로, 서버를 띄우기 **전에** 모든
기기를 끈다.

```sql
update operator set usage_upload = false where usage_upload and revoked_at is null;
```

그다음 서버를 띄운다. 기능은 켜져 있어도 끈 기기는 올리지 않는다. 기기 주인들에게 「사용량 올리기」가 모두 꺼졌다고 알리고, 원하는
기기만 데스크톱의 「설정 › 실행 기기」에서 다시 켜 달라고 한다. 옛 버전 기기는 하크룸을 업데이트한 뒤에 켤 수 있다.

마이그레이션 340 앞의 시점으로 되돌렸으면 `usage_upload` 칸이 없으니 위 고침을 건너뛴다. 안내를 확인한 기록도 함께 사라져, 주인이 다시
확인하기 전에는 어느 기기도 올리지 않는다. 다시 확인하면 꺼 두었던 기기도 올리기 시작한다. 빼고 싶은 기기는 확인하기 전에 끄라고
주인들에게 알린다.

기능을 끈 채 띄우고 주인들에게 스위치를 봐 달라고 하지 않는다 — **꺼진 서버에서는 앱에 스위치가 보이지 않는다.**

## 4. 첨부 볼륨의 순서 위험 (도입 시)

`pgdata`와 `attachments`는 **다른 시점으로 뜰 수 있다.** DB가 더 새로우면 메시지가 존재하지
않는 파일을 가리키고(다운로드 404), 볼륨이 더 새로우면 아무도 참조하지 않는 파일이 남는다.
둘 중 **후자가 안전하다** — 그래서 순서는 `볼륨 → DB`가 아니라 `server 정지 → 둘 다 → 시작`이다.
정지 없이 뜬다면 볼륨을 먼저 뜬다.

## 5. 복구 리허설 체크리스트

복구는 **해 본 적 있을 때만** 절차다. 다음을 실제로 밟아 확인한다.

- [ ] 덤프를 **다른 데이터베이스 이름**으로 복구해 본다(운영 DB를 건드리지 않고 검증)
- [ ] 복구본으로 서버를 띄우고 `GET /readyz` 200, `GET /healthz`의 `avcs.connected` 확인(`avcs.configured` 가 `false` 면 주소가 없는 것이라 `false` 가 정상이다)
- [ ] 로그인 → 채널 목록 → 메시지 히스토리가 보이는지
- [ ] 에이전트 PAT로 `inbox.poll` 1회가 정상 응답하는지
- [ ] 바인딩된 repo 의 커서가 전진하는지(`GET /projection/status`) — 채널을 보고 판정하지
      않는다: 투영이 남기는 것은 `lease` 뿐이라 채널에는 아무 일도 일어나지 않는다(§6)
- [ ] `lease` 객체가 있는 repo 라면 사이드바 ACTIVE WORK 에 뜨는지

## 6. AVCS_BASE_URL — 투영 활성화와 그 상태 읽기

harkroom 는 avcs 서버를 폴링해 **`lease` 객체를 `active_lease` 상태로** 투영한다. 이 투영을
켜는 값에는 **두 출처**가 있다: 데스크탑 앱 `설정 › 연동`(avcs 투영) 에서 admin 이 저장한 값과,
환경변수 하나:

```bash
AVCS_BASE_URL=https://your-avcs-server.example.com
```

**앱에 저장된 값이 있으면 그것이 env 를 이긴다.** `[지우기]` 로 앱 값을 지우면 env 로
복귀하고, 둘 다 없으면 투영은 꺼진다 — 판정은 `resolveProjectionUrl`
(`packages/shared/src/index.ts`) 한 곳뿐이다.

**두 출처 모두 없을 때 무엇이 꺼지는지는 이 절 하나에만 적는다**(#371).
루트 `README.md` 와 `docs/design.md` 는 여기를 가리키기만 한다 — 같은 목록을 여러 곳에
두면 한 곳만 낡고, 낡은 쪽을 읽은 사람이 손해를 본다.

앱에서 켜고 끄는 것은 **서버 재시작 없이** 그 자리에서 적용된다 — 투영 루프
(`crates/harkroom-server/src/loops/projection.rs`)가 사이클마다 `projection_config` 를 다시 읽는다. 값을 바꿀 때마다
`audit_log` 에 `projection.url.updated` 로 남는다(`before`·`after` 의 출처와 앱 값 포함) —
"누가 서버의 아웃바운드 대상을 바꿨나" 를 나중에 확인할 자리다.

투영 상태(커서·리스)는 `(repo, avcs 서버)` 로 키가 잡힌다 — avcs 서버를 바꾸면 그 서버에
대해 커서가 0 에서 다시 시작하고(전재스캔 한 번, idempotent), 되돌아가면 이어서 따라간다.

### 먼저 알아야 할 것 — 채널에 보이는 avcs 시스템 메시지는 과거의 것이다

**예전에는 이 워커가 avcs 객체를 채널 메시지로도 만들었다.** `intent` 를 스레드 뿌리로
세우고 `operation`·`decision`·`evidence` 를 그 아래 답글로, `checkpoint`·`release`·finalize
를 채널 메시지로 붙였다. #534 가 그것을 걷어냈다 — harkroom 의 자리는 제안을 **보는 화면**
(협업 탭)이고, 제안을 대화로 바꿔 흘려보내는 것은 그 자리가 아니었다. 근거는
[`desktop-collab.html`](desktop-collab.html) 에 있다.

운영자가 알아야 할 결과는 이것이다:

- **이미 투영된 `system` 메시지는 DB 에 그대로 남아 있다.** 한 행도 지우지 않았다
  (`040_drop_thread_projection.sql`). 그것은 기록이고, 지우면 그 메시지에 달린 리액션·
  답글·inbox 항목이 FK 를 타고 연쇄로 사라진다.
- **그래서 채널에서 avcs 시스템 메시지를 보는 것은 "투영이 아직 돈다"는 뜻이 아니다.**
  새 avcs 객체가 채널 메시지가 되는 일은 더 이상 없다. 지금 워커가 돌고 있는지는
  아래 `GET /projection/status` 와 `harkroom_projection_cursor` 메트릭으로 판정한다.
- 같은 이유로 `harkroom` 시스템 계정 **행**도 운영 DB 에 남는다(과거 메시지의 저자다).
  다만 새로 만드는 코드(`ensureSystemAccount`)는 사라졌으므로 **새로 붓는 DB 에는 애초에
  생기지 않는다.** 둘 다 맞는 상태다.
- 과거 투영 메시지의 `meta` 에 있던 `(repo, oid)` 유니크 인덱스(`message_avcs_oid`)도
  같은 마이그레이션에서 사라졌다. 메시지는 계속 조회되고 계속 보이지만, 이제 아무도 그
  유니크를 요구하지 않는다.

### 꺼지는 것은 하나다 — 투영 워커

`AVCS_BASE_URL` 을 코드가 다루는 자리(Rust 서버 `crates/harkroom-server`):

| 자리 | 하는 일 |
|---|---|
| `src/env_once.rs` | env `AVCS_BASE_URL` 원문을 읽는다 |
| `src/loops/projection.rs` | `resolve_url(env, 앱 저장값)` 으로 실제로 쓸 URL 을 정한다 — 사이클마다 `projection_config` 를 다시 읽고, URL 이 있을 때만 투영한다 |
| `src/core/settings_rest.rs` | `GET`·`PUT /settings/projection` 이 같은 판정(`resolve_projection_url`)으로 어느 출처가 이겼는지 돌려준다 |

그래서 꺼지는 것은 **투영 워커 하나**다. 없어지는 라우트도, 404 가 되는 경로도 없다 —
전부 200 으로 답하고 **결과가 비어 있을 뿐**이다. 그것이 이 절이 필요한 이유다.

| 기능 | 워커가 없을 때 | 그렇게 되는 근거 |
|---|---|---|
| 사이드바 ACTIVE WORK 의 리스 목록 | `GET /leases` 가 늘 `{leases: []}` | `active_lease` 의 유일한 작성자가 `projection.ts` 의 `runOnce` |
| `harkroom_projection_cursor` 메트릭 | 시계열이 **아예 없다**(0 이 아니라 없음) | `projection_cursor` 의 유일한 작성자가 같은 `runOnce` |
| `GET /healthz` 의 `avcs` | `connected` 는 항상 `false`, `configured` 도 `false`(「미설정」) | 주소가 없으면 투영 루프가 `projection_status` 에 `configured = false` 를 쓰고 쉰다 |
| 채팅 전부 — 채널·스레드·DM·검색·첨부·반응·WS·PAT·MCP·러너 릴레이 | **그대로 동작한다** | `buildServer.ts` 가 라우트 모듈에 avcs 클라이언트를 넘기지 않는다 |

이 표에 **두 줄이 더 있었다.** "avcs 객체 → 채널 시스템 메시지 투영"과 "`harkroom` 시스템
계정"이다. 둘 다 스레드 투영과 함께 사라졌으므로 이제 `AVCS_BASE_URL` 이 있어도 **켜지지
않는다** — 즉 워커의 유무와 무관한 항목이 됐다. 위 「먼저 알아야 할 것」 참조.

### 말없이 성공하는 자리 — 둘 다 닫혔다

투영이 꺼져 있어도 **성공 응답을 주면서 아무 일도 하지 않는** 경로가 둘 있었다. 둘 다
화면에 표시가 없어서 사람을 속였고, 둘 다 이제 코드로 닫혔다 — 이 절이 남는 이유는
**어떻게 닫혔는지가 곧 판단이기 때문**이다.

- **채널에 repo 바인딩** (`POST /channels` · `PATCH /channels/:id`, 데스크탑은
  `Sidebar.tsx` 의 Repository 입력) — 값이 저장되고 사이드바와 채널 헤더에 배지까지 뜨는데
  그 값을 읽는 곳은 투영 워커의 `listBoundRepos` 호출 뿐이다. **폼 안에 경고를 붙여
  닫았다**(#381): 투영이 `unconfigured` 일 때만 `PROJECTION_UNCONFIGURED_NOTICE` 를
  같은 폼에 띄운다(`Sidebar.tsx`). 문구는 사이드바 배너와 **같은 상수**다 — 사본을 만들면
  둘이 갈라진다.
- **MCP `work.link`** — repo 가 바인딩된 채널만 있으면 `{ ok: true }` 를 주고 `work_thread`
  행까지 쓰는데, 그 행을 읽는 곳은 투영 워커 하나뿐이어서 투영이 꺼져 있으면 에이전트가
  작업을 스레드에 묶었다고 믿은 채 아무도 그 행을 읽지 않았다. **도구 자체가 사라져
  닫혔다**(#534): 그 도구는 스레드 투영의 배선이었으므로 투영을 걷어낼 때 함께 없앴다.
  **껍데기를 남겨 계속 `{ ok: true }` 를 주지 않은 것이 그 판단이다** — 그러면 아무 일도
  일어나지 않는데 성공을 받는 이 함정이 그대로 남는다. 없는 도구는 MCP 가 "그런 도구 없음"
  으로 답하고, 그것이 정직하다.

원칙은 하나다: **말없는 성공은 문서가 아니라 코드로 닫는다.** 문서에만 적으면 그 문서를
읽지 않은 사람이 정확히 같은 함정에 빠진다.

### 꺼져 있을 때 보이는 것

- 서버 기동 로그에 경고 한 줄: `avcs projection is disabled — set AVCS_BASE_URL to enable it`
  (`avcs/projection.ts` 의 `warnIfProjectionDisabled`)
- `GET /projection/status` 가 `state: "unconfigured"` 를 준다
- "투영이 설정되지 않았다 / 앱 설정이나 AVCS_BASE_URL 로 켠다" 문구가 화면에 뜬다. **판정은
  `desktop/src/lib/projectionBanner.ts` 한 곳이 하고**, 그리는 자리는 여럿이다
  (`ProjectionBanner.tsx` 의 상단 띠, `LeasePanel.tsx` 의 ACTIVE WORK 구역,
  `settings/IntegrationsSettings.tsx`, 그리고 repo 바인딩 폼) — 사정을 가르는 코드가
  한 벌이라 문구가 자리마다 갈라지지 않는다

이 자리들이 **모두 필요한 이유**: 예전에는 투영이 꺼져 있어도 화면이 평소와 똑같이
"No active work" 였다. 아무 일도 안 일어나는 것과 아무도 보고 있지 않은 것이 같은
그림이라 도그푸딩 중에 투영이 끊긴 것을 며칠 동안 아무도 몰랐다
(`docs/design.md` §4: "없다"와 "못 읽었다"를 한 화면에 두지 않는다).

### 켜져 있을 때 — `GET /projection/status`

로그인이 필요하다(`requireAccount`). 응답은 워커의 원자료에 `state` 하나를 더한 것이다:

| 필드 | 뜻 |
|---|---|
| `state` | `unconfigured` · `stalled` · `ok` |
| `configured` | 판정된 투영 URL(`resolveProjectionUrl` 의 결과)이 있어 워커가 떴는가 |
| `repo` | 마지막으로 폴링한 저장소 |
| `lastLogIndex` | 커서 위치 |
| `lastPolledAt` | 마지막 폴링 시각(ms) — **살아 있음의 신호** |
| `lastAdvancedAt` | 커서가 마지막으로 전진한 시각(ms) |
| `lastError` | 마지막 실패 메시지(200자). 성공 폴링이 지운다 |

`state` 판정:

- `unconfigured` — 앱 저장값도 `AVCS_BASE_URL` 도 없다
- `stalled` — 켜져 있는데 `lastPolledAt` 이 없거나 **5분**보다 오래됐거나 `lastError` 가 있다
- `ok` — 그 외

> **커서가 안 움직이는 것은 장애가 아니다.** 아무도 커밋하지 않는 조용한 저장소도
> `lastAdvancedAt` 이 그대로다. 그것을 장애로 부르면 정상인 저장소가 영영 빨갛고,
> 사람은 곧 이 표시를 무시하게 된다. 신호는 `lastAdvancedAt` 이 아니라
> **`lastPolledAt`** 이다 — 우리가 물어보고 있는가.

### 사이드바 ACTIVE WORK 가 말하는 네 가지

앱은 기동 시 한 번, 이후 60초마다 이 상태를 다시 읽는다.

| 상황 | 표시 |
|---|---|
| 상태를 못 읽었다(요청 실패) | "투영 상태를 읽지 못했다" + 사유 |
| 아직 첫 응답 전 | "투영 상태를 확인하는 중…" |
| `unconfigured` | "투영이 설정되지 않았다" + "앱 설정이나 `AVCS_BASE_URL` 로 켠다" |
| `stalled` | "투영이 N분 전부터 멈춰 있다" (+ `lastError`) |
| `ok` + 빈 목록 | "No active work" |
| `ok` + 항목 | 저장소별 리스 목록 |

"No active work" 는 **상태를 읽었고 정상일 때만** 쓴다. 나머지는 왜 비어 있는지를
먼저 말한다.

### `/healthz` 와의 차이

`GET /healthz` 의 `avcs.connected` 는 **avcs 서버에 붙었는가**이고,
`/projection/status` 는 **투영이 돌고 있는가**다. 다른 사실이라 한 객체에 싣지 않는다 —
붙어 있어도 폴링이 멈출 수 있고, 잠깐 끊겨도 투영은 곧 따라잡는다.

"투영을 끈 것"과 "켰는데 못 붙은 것"은 둘 다 `connected: false` 다. `/healthz` 는 그 둘을
`avcs.configured` 로 가른다 — `false` 면 avcs 주소가 env 에도 앱 설정에도 없는 「미설정」이고(고장이 아니다),
`true` 인데 `connected: false` 면 「끊김」이다. `null` 은 서버가 그 상태를 읽지 못했다는 뜻이다(이 칸이 없는
옛 서버도 모름으로 읽는다). 더 자세한 구분은 `/projection/status` 의 `state` 가 한다:
끈 것은 `unconfigured`, 켰는데 안 도는 것은 `stalled` 다. 감시를 붙인다면 `/healthz` 가
아니라 이쪽을 봐야 한다.

### 끊긴 곳: `.avcs` 가 `git clean` 에 지워진다

투영이 켜져 있어도 브리지 쪽에서 `.avcs` 디렉터리가 지워지면 로그가 흐르지 않는다.
이것은 이 저장소 밖(avcs 브리지)의 일이라 여기서 고치지 않는다 — 위 표시가 그때
`stalled` 로 보이게 하는 것이 harkroom 쪽의 몫이다.

## 6-1. 임베딩 서비스 (기억 벡터 검색)

`docker-compose.yml` 의 `embed` 는 `--profile embed` 로만 뜨고 `HARKROOM_EMBED_URL` 을 줘야 서버가 쓴다. 준비 전·장애 중에는
낱말 검색만 쓴다. 운영에서는 `HARKROOM_EMBED_TAG=sha-<7자>` 로 태그를 고정한다(`latest` 는 바뀐다). 켜기 전에 **그 호스트에서**
지연을 잰다 — CPU 에 따라 몇 배 다르다. 질의 시한은 1,200ms 다(`embed::QUERY_TIMEOUT`). 500자 질의 p95 가 그것을 넘으면 긴 질의는
낱말로만 답한다. 코어가 적은 저전력 CPU 에서는 `EMBED_THREADS=2` 가 4보다 p95 가 낮았다(500자 약 390ms):

```bash
docker compose --profile embed up -d embed
docker compose exec -T embed python - < ops/embed/bench.py
```

### 기억 조각 표 (pgvector)

벡터는 같은 Postgres 의 `agent_memory_chunk` 에 둔다. pgvector 를 켤 수 없으면 마이그레이션(195)이 표를 만들지 않고 넘어가며
서버는 낱말 검색만 쓴다. 켜는 순서:

1. pgvector 가 든 Postgres 를 쓴다. compose 는 `HARKROOM_DB_IMAGE=pgvector/pgvector:0.8.7-pg16`. **alpine 이미지의 볼륨을 그대로
   물리지 않는다** — 글 정렬(musl ↔ glibc)이 달라 text 색인이 어긋난다. 2절의 덤프를 떠서 **새 볼륨**에 복원한다.
2. 이미 195 가 지나간 DB 라면 확장을 켤 수 있는 역할로 `create extension vector;`, 마이그레이션 역할로
   `select memory_chunk_setup();` 을 부른다(`t` 면 됐다).
3. 쓰기 역할에 준다: `grant select, insert, delete on agent_memory_chunk to <쓰기 역할>;` — `agent_memory` 읽기 권한도 있어야 한다.
   읽기 역할에도 `select` 를 준다.
4. 서버를 다시 띄운다. 로그의 `front: loop memory.embed on` 뒤로 30초마다 50개씩 채운다(처음 한 번이 백필이다).
5. (선택) 「같은 걸 또 적음」 검수 표: `grant insert, delete on memory_new_nearest to <쓰기 역할>;`
   `grant usage on sequence memory_new_nearest_id_seq to <쓰기 역할>;` — 없으면 기동 로그가 `redup table off` 이고 히스토그램
   (`harkroom_new_memory_nearest_similarity`)만 남는다. 같은 slug 문장 재추가(`harkroom_memory_rewrite_repeated_sentences`)는
   `agent_memory_revision` 읽기 권한이 있어야 센다(`rewrites on`).
   같은 표를 매일 기억 정리의 「비슷한 기억」 신호와 `memory.audit` 의 `nearDuplicates` 도 읽는다(읽기 역할 `select`).

기억 읽은 사건 표(`memory.get`, 229, pgvector 와 무관): `grant select, insert, delete on memory_read_event to <쓰기 역할>;` —
없으면 사건만 안 적히고 읽기·`read_count` 는 그대로 돈다.

끄려면 `HARKROOM_EMBED_URL` 을 비운다. 조각은 본문 사본이 아니라 벡터와 자리만 담는다.

## 6-2. DB 로캘(ctype) 이전 — 한글 부분 검색 색인

본문 부분 일치 검색(`lower(body) like '%…%'`)은 trigram 색인(`message_body_trgm_idx`)을 탄다. 그런데 DB 의 **ctype 이 `C`(또는
`POSIX`)면 pg_trgm 이 한글을 낱말 글자로 보지 않아** `show_trgm('페르소나')` 가 빈 배열이고, 한글 검색어는 색인을 못 타 `message`
를 전부 훑는다(검색 문장 시한에 걸려 `search_timeout` 이 난다). 서버는 기동할 때 이것을 한 줄로 알린다:

```
front: search warning — database ctype is C: the Korean substring search index does not work (…)
```

ctype 은 DB 를 만들 때 정해지고 바꿀 수 없다. **ctype `C.utf8` 로 새 DB 를 만들어 옮긴다.** 정렬(collate)은 `C` 그대로 둔다 —
text 색인의 순서가 바뀌지 않고, 바뀌는 것은 글자 분류뿐이다(한글 trigram 이 뽑히고, `lower()` 가 `É`→`é` 처럼 비ASCII 대문자도
소문자로 바꾼다). 새로 띄우는 compose·CI 는 이미 이 값으로 initdb 한다(`POSTGRES_INITDB_ARGS`) — 이 절은 **있던 DB** 를 옮기는 법이다.

확인:

```sql
select datcollate, datctype from pg_database where datname = current_database();  -- C / C 면 옮길 대상
```

### 먼저 — 리허설

같은 이미지로 **따로 띄운** 인스턴스에 2절의 덤프를 아래 4~5 단계대로 복원해 본다. 잴 것: 덤프·복원 시간(색인 생성 포함),
복원 뒤 크기, 새 DB 에서 `show_trgm('페르소나')` 가 비지 않는지, 검색 문장의 `EXPLAIN` 에 `BitmapOr`(본문 tsvector 색인 +
trigram 색인)가 나오는지. 이 시간이 운영에서 쓰기가 멈추는 시간의 바탕이다. 이미지에 `C.utf8` 로캘이 있어야 한다(`locale -a`
— 공식 debian·alpine 이미지에는 있다).

### 절차

쓰기를 멈추고 옮긴다. 옛 DB 는 **지우지 않는다** — 그것이 되돌리기다.

1. 옛 DB 의 DB 단위 설정을 적어 둔다 — `pg_dump` 는 DB 자체에 붙은 것(`grant connect on database …`, `alter database … set …`)을
   싣지 않는다: `select datacl from pg_database where datname = '<옛 DB>';`, `\drds`.
2. 서버를 멈춘다(compose: `docker compose stop server`, 쿠버네티스: replicas 를 0 으로). 쓰는 것이 남지 않았는지
   `pg_stat_activity` 로 본다.
3. 새 DB 를 만든다 — 옛 DB 의 소유 역할로, `template0` 에서:

   ```bash
   createdb --template=template0 --locale-provider=libc --lc-collate=C --lc-ctype=C.utf8 -E UTF8 \
     -O <소유 역할> <새 DB>
   ```

4. 옮긴다. 표의 권한(GRANT)은 덤프에 들어 있어 그대로 복원된다 — `--no-acl` 을 붙이지 않는다. 확장(`pg_trgm`·`vector`)은
   먼저 슈퍼유저로 새 DB 에 `create extension` 해 두고, 소유 역할이 고칠 수 없는 확장 설명(`COMMENT ON EXTENSION`)은 복원 목록에서
   뺀다 — 빼지 않으면 `must be owner of extension` 으로 `--exit-on-error` 가 멈춘다.

   ```bash
   pg_dump -Fc -U <소유 역할> <옛 DB> > before-ctype.dump      # 서버를 멈춘 뒤의 최종 덤프
   pg_restore -l before-ctype.dump | grep -v 'COMMENT - EXTENSION' > before-ctype.toc
   pg_restore -U <소유 역할> -d <새 DB> --exit-on-error -L before-ctype.toc before-ctype.dump
   ```

5. 1 에서 적은 DB 단위 권한·설정을 새 DB 에 다시 준다. 확인한다: `show_trgm('페르소나')` 가 비지 않음, `\di message*` 의 색인이
   옛 DB 와 같음, 큰 표 몇 개의 `count(*)` 가 같음, `schema_migrations` 의 행 수가 같음.
6. 서버의 DB 접속 주소(`DATABASE_URL` 과 따로 준 쓰기·마이그레이션 주소 전부)에서 DB 이름만 새 DB 로 바꾸고 서버를 올린다.
   기동 로그에 위 `search warning` 줄이 **없어야** 한다. `/healthz` 와 한글 검색 한 번으로 확인한다.
   주소를 바꾸기 어려우면 대신 이름을 맞바꾼다(`alter database <옛 DB> rename to <옛 DB>_c;` → `alter database <새 DB> rename to
   <옛 DB>;`, 둘 다 접속이 없을 때만 된다).

### 되돌리기와 정리

- 되돌리기: 서버를 멈추고 접속 주소를 옛 DB 로 되돌려(이름을 맞바꿨으면 다시 맞바꿔) 올린다. **전환 뒤에 쓴 글은 옛 DB 에 없다**
  — 되돌릴지는 전환 직후 확인에서 정한다.
- 정리: 며칠 돌려 보고(검색 전후 수치까지 잰 뒤) 옛 DB 를 지운다(`dropdb <옛 DB>`). 그 전에 2절대로 새 DB 의 백업이 돌고
  있는지 본다. 최종 덤프·목록 파일(`before-ctype.dump`·`.toc`)은 운영 데이터이니 옛 DB 를 지울 때 같이 지운다.

## 6-3. 직접 연결 입구 (iroh, 시험판)

오퍼레이터가 https 옆의 두 번째 길로 서버에 바로 붙게 하는 입구다. **기본은 꺼짐**이고, `HARKROOM_DIRECT_RELAY_URL` 이 비면
UDP 소켓도 열지 않는다.

| 환경 변수 | 값 |
|---|---|
| `HARKROOM_DIRECT_RELAY_URL` | 서버와 기기가 처음 만나는 iroh 릴레이 주소(https). 제품 기본값은 없다 |
| `HARKROOM_DIRECT_EXTRA_RELAY_URLS` | 더 쓸 릴레이 주소(쉼표로 나눈다, 위의 것과 합쳐 5개까지). 비워도 된다. 위 주소가 비면 이것도 보지 않는다 |
| `HARKROOM_DIRECT_KEY_FILE` | 서버 비밀 키 파일 경로. 릴레이 주소가 있는데 이 파일이 없거나 틀리면 **기동을 거절한다** |

- **키 파일**: 소문자 hex 64자(32바이트). `openssl rand -hex 32` 로 만든다. 다른 사용자가 읽을 수 있으면 거절한다(`0440`·`0400`).
  쿠버네티스 Secret 볼륨이면 `defaultMode: 0440` 과 `fsGroup`(이미지 사용자 65532)을 준다.
- **릴레이는 둘 이상 적는다**: 서버와 기기는 릴레이의 UDP 7842 에 물어 자기 바깥 주소를 알아낸다. 망에 따라 어떤 릴레이는 https 로는
  붙어도 이 포트에 답하지 않는다. 그 릴레이 하나만 쓰면 바깥 주소를 몰라 직접 길이 서지 않는다. 하나라도 답하면 된다.
  다만 답하지 않는 릴레이가 섞이면 첫 점검이 약 3초 걸리니(모두 답하면 1초 안쪽) 답하는 것들로 고른다. 답했는지는 아래 망 진단에 남는다.
  어느 릴레이에 붙을지는 서버가 응답 시간을 재어 고르고, 오퍼레이터에게는 `relayUrl`(지금 붙은 것)과 `relayUrls`(전부)를 준다.
  `relayUrl` 만 읽는 옛 오퍼레이터도 붙지만, 그 기기는 릴레이 하나로만 바깥 주소를 묻는다.
- **네트워크**: 밖으로 나가는 TCP 443(릴레이)과 UDP 전부가 필요하다. 공유기 포트를 열거나 들어오는 규칙을 더할 필요는 없다.
  UDP 가 막히면 직접 경로가 서지 않고, 서버는 30초 뒤 그 연결을 끊는다. 요청은 릴레이로 오가지 않는다.
- **데이터베이스**: 쓰기 역할에 `operator_device_key`·`operator_device_challenge` 의 `select, insert, update, delete`.
  폰까지 받으려면 `session_device_key`·`session_device_challenge` 에도 같은 권한을 준다. 없으면 폰의 등록만 503 이고 나머지는 그대로다.
  읽기 역할에는 `session_device_key` 의 `select` 를 준다(`pg_read_all_data` 가 있으면 따로 줄 것이 없다). 없으면 등록은 되는데 폰의
  직접 연결만 거절되고, 서버 로그에 `direct: phones are not accepted` 가 한 줄 남는다.
- **서버를 바꿔 띄울 때**: 새 서버와 옛 서버가 같은 키로 겹쳐도 된다. 이미 붙은 연결은 옛 서버에 남고, 새 연결은 나중에 릴레이에
  붙은 서버로 간다. 옛 서버가 내려가면 그 연결만 끊긴다.
- **키가 샜으면** 새 파일로 바꾸고 다시 띄운다. **급히 끄려면** 릴레이 주소를 비우고 다시 띄운다. https 길은 그대로다.
- **기록**: 감사의 `operator.direct.connected`·`operator.direct.disconnected`(끊긴 까닭, 직접·릴레이로 오간 바이트). 이 길로 온 요청의
  감사 줄에는 `via: "iroh"` 와 `deviceOperatorId` 가 붙는다. 승인·위임장처럼 `via` 를 이미 다른 뜻으로 쓰는 줄은 그 값을 두고
  `connectionVia: "iroh"` 를 붙인다. 거절한 시도는 1분에 한 줄로 묶어 서버 로그에 남긴다.
- **직접 길을 떠난 까닭**: `disconnected` 의 `reason` 이 `left_direct_path` 이면 `leftTo` 가 그때 남아 있던 길이다 — `none`(열린 길이 없어 3초를
  기다렸으나 직접 길이 돌아오지 않음)·`relay`(중계뿐이라 바로 끊음)·`undecided`(IP 길이 있으나 1초 안에 고르지 못함). `emptyPathRecovered` 는
  그 연결에서 열린 길이 없다가 직접 길이 돌아와 끊지 않은 횟수다. 연결이 끝날 때 적으므로 붙어 있는 연결의 몫은 아직 없다.
- **망 진단**: 두 감사 줄의 `net` 칸과 서버 로그의 `direct: net` 줄(알아낸 것이 바뀔 때만). 아래 표와 같은 꼴이고 IP 값은 싣지 않는다.

- **침묵**: 직접 길에서 10초 동안 아무것도 못 받으면 서버가 먼저 닫는다(`silent`). iroh 는 15초에 그 길을 버리고 보내던 것을 릴레이로
  다시 보내므로 그 전에 끊는다.

### 6-3-0. 상주 오퍼레이터의 요청

등록된 기기의 상주 오퍼레이터는 서버로 보내는 요청(러너의 MCP·API 호출, PR 감시 보고)을 직접 연결로 보낸다. 켜고 끄는 설정은 없다.
서버에 붙는 WebSocket(`/operator`)은 https 그대로다.

| 상황 | 하는 일 |
|---|---|
| 등록되지 않은 기기, 폐기된 기기, 서버의 릴레이 설정이 빔, 옛 서버 | https 로만 간다 |
| 직접 길이 서 있음 | 새 요청을 직접 보낸다 |
| 직접 길이 5초 조용함 | 새 요청은 https 로. 기다리던 읽기(GET·HEAD)는 https 로 다시 한다 |
| 10초 조용함, 또는 릴레이만 남음 | 연결을 닫는다. 기다리던 쓰기는 오류로 돌려주고 **다시 보내지 않는다**(서버가 받았는지 모른다) |
| 닫힌 뒤 | 5초부터 5분까지 늘려 가며 다시 찾는다. 이 기기의 주소가 바뀌면(망을 옮김) 바로 다시 찾는다 |

- 서버를 먼저 올려야 켜진다: 오퍼레이터는 서버가 `direct.requests: true` 를 줄 때만 요청을 옮긴다.
- 서버가 준 릴레이 주소는 오퍼레이터도 검사한다(https 만, 계정·쿼리·조각 없음). 하나라도 틀리면 쓰지 않는다.
- 오퍼레이터 로그의 `직접 연결:` 줄에 붙은 때·끊긴 까닭이 남는다.

### 6-3-1. 맥 앱의 요청과 첫 기기 등록

맥 앱도 같은 직접 연결을 쓴다. 켜고 끄는 설정도, 어느 길인지 보여 주는 화면도 없다.

- **길**: 앱이 `127.0.0.1` 의 임의 포트를 쥐고, 받은 요청을 오퍼레이터 소켓으로 넘긴다. 오퍼레이터가 검사한 뒤 직접 연결로 보낸다.
  직접 길이 10초 이어지면 옮겨 가고, 끊기거나 오퍼레이터가 꺼지면 바로 https 로 돌아온다. 파일 올리기와 진행률을 그리는 내려받기는 늘 https 다.
- **다시 보내기**: 보내지 않은 것이 확실하면 https 로 보낸다. 보낸 뒤 끊겼으면 읽기와, 서버가 중복을 거르는 글 보내기만 다시 보낸다.
  나머지 쓰기는 오류로 보인다.
- **첫 등록**: 앱이 띄운 오퍼레이터는 서버가 허락할 때(`autoRegister`) 한 번 스스로 등록한다. 서버는 직접 연결이 켜져 있고, 소유자가
  owner·admin 이고, 기기 키를 둔 적이 없는 기기에만 허락한다. 감사 `operator.device_key.registered` 에 `auto: true` 가 남는다.
- **알아둘 것**: owner·admin 의 맥은 묻지 않고 등록되고, 그 기기의 IP 가 릴레이 운영자에게 보인다. 원하지 않는 기기는 아래처럼 폐기한다.

| 지운 방법 | 자동 등록 | 손으로 `direct register` |
|---|---|---|
| 사람이 서버에서 폐기(`DELETE /operators/{id}/device-key`, 키가 없어도 된다) | 안 됨 | 안 됨. 기기를 새로 등록하면(새 등록 코드) 다시 쓴다 |
| 기기에서 `direct forget` | 안 됨 | 됨 |

기기를 믿을 수 없으면 키가 아니라 오퍼레이터를 폐기한다. 키 폐기는 직접 연결만 끈다.
이때 그 기기의 사람 로그인도 끊는다. 기기가 손에 있으면 앱에서 로그아웃하고, 없으면 다른 기기에서 비밀번호를 바꾼다(§10-1, 다른 세션이 모두 끊긴다).

**오퍼레이터를 폐기한 뒤**: 앱을 다시 켜도 그 기기는 저절로 등록되지 않는다. 다시 쓰려면 사람이 그 기기의 설정 › 실행 기기에서
[다시 등록]을 누른다. 앱이 저절로 다시 등록하는 것은 서버가 그 기기를 모른다고 답할 때(서버 DB 를 새로 만든 경우)뿐이고, 기기 상태를
답하지 않는 옛 서버에서는 그때도 사람이 등록한다.

### 6-3-2. 폰의 기기 키

폰에는 오퍼레이터가 없어 기기 키를 **로그인 세션**에 묶는다. 세션이 끝나면 키도, 열린 직접 연결도 함께 끝난다.

- **누가**: owner·admin 이 사람으로 로그인한 세션만 등록한다. 만료된 세션, 꺼진 계정, 역할이 내려간 계정의 키는 받지 않는다.
- **무엇을 나르나**: 폰의 직접 연결은 키를 등록한 그 세션의 요청만 받는다. 다른 세션·PAT·오퍼레이터 토큰은 403 `direct_session_mismatch`,
  다른 세션의 `/ws`·`/agent-attach` 티켓은 닫기 코드 4403 이다.
- **알아둘 것**: owner·admin 폰의 IP 가 릴레이 운영자에게 보인다. 처리방침(`apps/legal`)에도 적혀 있다.
- **앱의 동작**: 로그인하면 앱이 스스로 등록하고, 직접 길이 10초 이어지면 요청과 `/ws` 를 옮긴다. 앱 안 통로는 앱 폴더의 Unix 소켓이고
  TCP 포트는 열지 않는다. 앱이 뒤로 가면 바로 닫고, 돌아오면 https 로 시작해 다시 붙는다. 로그인·로그아웃·비밀번호·계정 삭제, 첨부 파일의
  바이트, 그림은 늘 https 로 간다. 보낸 뒤 끊기면 읽기와 `idempotency-key` 가 실린 글만 https 로 다시 보낸다.
- **기록**: 감사의 `session.device_key.registered`·`session.device.ended`·`phone.direct.connected`·`phone.direct.disconnected`. 이 길로 온
  요청의 감사 줄에는 `devicePhoneId` 가 붙는다. 세션 해시는 남기지 않는다.

잃어버린 폰은 본인이 다른 기기에 로그인해 끊는다. 화면은 아직 없다.

| 방법 | 끊기는 것 |
|---|---|
| `GET /auth/devices` 로 `id` 를 찾아 `DELETE /auth/devices/{id}` | 그 폰의 로그인과 직접 연결만. 직접 연결 키를 등록한 폰만 목록에 나온다 |
| 비밀번호 변경 | 바꾼 기기 말고 모두 |

### 6-3-A. 기기에서 재기 (`harkroom-operator direct`, 시험판)

사람이 터미널에서 칠 때만 돈다. 상주 오퍼레이터와 같은 기기 키를 쓰므로, 그쪽이 붙어 있는 동안 재면 둘이 서로 릴레이 자리를 뺏어
끊길 수 있다 — 잴 때는 앱을 끈다.

```
BIN=/Applications/Harkroom.app/Contents/MacOS/harkroom-operator
"$BIN" direct register <서버 주소> && "$BIN" direct test <서버 주소> --minutes 10 | tee ~/Desktop/harkroom-direct.jsonl
```

| 명령 | 하는 일 |
|---|---|
| `register` | 기기 키를 만들어 서버에 등록한다. 사람이 서버에서 폐기한 기기는 거절된다 |
| `status` | 이 기기가 등록됐는지, 서버가 직접 연결을 받는지 |
| `test` | 정한 시간(기본 10분) 동안 직접 연결을 붙들고 5초마다 `/healthz` 를 직접 길과 https 로 하나씩 부른다. 끊기면 다시 붙는다 |
| `forget` | 서버에서 키를 폐기하고 이 기기의 키 파일을 지운다 |

- **집 밖 망에서 재기**: 휴대폰 핫스팟에 붙인 뒤 `test` 를 친다. 도중에 망을 바꾸면 끊긴 것과 다시 붙은 것이 줄로 남는다.
- **출력**: 한 줄에 JSON 하나. 토큰·키·IP 는 싣지 않는다. 마지막 `summary` 줄이 요약이다.

| 칸 | 뜻 |
|---|---|
| `directMs`·`httpsMs` | 두 길의 응답 시간. 못 받았으면 `directMs` 에 까닭이, `httpsMs` 에 `null` 이 온다 |
| `cut` 의 `reason` | `left_direct_path`(릴레이만 남아 기기가 닫음)·`timed_out`(상대가 조용해짐)·`server_saw_relay`·`server_revoked`·`server_closed` 등 |
| `cut` 의 `sinceLastReplyMs` | 마지막 답부터 끊김을 알아채기까지. 5초마다 재므로 실제보다 최대 5초쯤 길게 나온다 |
| `longestDirectSeconds` | 끊기지 않고 이어진 가장 긴 시간 |
| `relaySentBytes` | 이 기기가 릴레이로 보낸 바이트. 처음 만나는 악수가 들어가 연결마다 약 17KB 다. 새 요청은 직접 길이 서 있을 때만 보낸다 |

`direct`·`connect_failed` 줄의 `net` 칸은 직접 길이 왜 섰는지·안 섰는지를 가른다(서버 쪽은 감사 줄의 `net`). IP 값은 없고 유무와 개수뿐이다.

| 칸 | 뜻 |
|---|---|
| `checked` | 첫 망 점검이 끝났나. `false` 면 나머지는 아직 모르는 것이다 |
| `publicV4`·`publicV6` | 자기 바깥 주소를 알아냈나 |
| `v4PortVaries` | 상대마다 바깥 포트가 달라지나. `true` 면 직접 길이 서기 어려운 망이다. 릴레이 둘 이상이 답해야 알고, 모르면 `null` |
| `relays[].udpV4`·`udpV6`·`https` | 그 릴레이가 한 번이라도 답했나. 앞의 둘이 UDP 7842 다. `false` 는 답을 못 본 것이다 — 다른 릴레이가 먼저 답해 물음을 거뒀을 수도 있다 |
| `candidates` | 자기가 내놓은 주소 후보의 종류별 개수 |
| `received` | (기기만) 서버가 알려 온 후보의 종류별 개수. 이번 연결에서 못 받았으면 `null` |

- 이 기기에 듣는 TCP 포트를 열지 않는다. 직접 길이 죽고 릴레이만 남으면 15~20초 뒤 알아채고 연결을 닫는다.
  **알아채기 전까지는** 이미 보낸 `/healthz` 와 그사이 새로 보낸 `/healthz` 가 릴레이로 나갈 수 있다. 토큰은 싣지 않고, 릴레이는
  암호화된 것만 본다.
- 직접 길이 여럿이면 iroh 가 하나로 정리하는 동안 고른 길이 잠깐 빈다. 이때는 최대 1초 기다리고 새 요청을 보내지 않는다. 직접 길이
  다시 서면 그대로 잇고, 릴레이를 고르거나 1초가 넘으면 닫는다.

## 6-4. 내 기기들의 AI 사용량 (`provider_usage`)

기기가 올린 AI 구독 사용량을 기기 주인에게만 보여 주는 기능의 표다. 마이그레이션 340 이 만든다. 올리기 전 안내를 확인한 사람은
`provider_usage_notice`(343)에 적는다.

- **권한**: 쓰기 역할에 아래 둘을 **함께** 준다. 하나라도 없으면 이 기능만 꺼지고(앱에 안내도 뜨지 않는다) 서버 로그에
  `core: provider usage off` 가 한 줄 남는다. 준 뒤에는 서버를 다시 띄운다. 기기 폐기와 계정 삭제는 권한과 상관없이 된다.

  ```sql
  begin;
  grant select, insert on provider_usage_notice to <쓰기 역할>;
  grant select, insert, update, delete on provider_usage to <쓰기 역할>;
  commit;
  ```
- **올리기 전 안내**: 안내를 확인한 사람의 기기만 올린다. 사람마다, 이 서버에서 한 번 확인한다. 확인 전에는 기기에 꺼짐을 알리고
  보고가 와도 저장하지 않는다. 확인해도 스위치를 끈 기기는 꺼져 있다.
- **서버 키**: 새로 만들 것이 없다. `HARKROOM_MACHINE_ID_KEY` 가 있으면 그 키로 「같은 구독인가」를 견주는 값을 섞는다. 없으면 같은
  구독도 기기마다 따로 보이고, 같은 자리에 다른 계정이 로그인한 것을 알아채지 못한다.
- **보관**: 읽은 때부터 7일. 한 시간마다 늘 지운다(`HARKROOM_RETENTION_DELETE` 와 무관). 권한을 거둬 기능을 끄면 이 지우기도 멈춘다.
- **끄기**: 화면의 「사용량 올리기」(서버에 저장)로 끈다. 기기에서 직접 끄려면 그 커뮤니티의 `operator.json` 최상위에
  `"usageUpload": false` 를 적는다 — 오퍼레이터를 다시 띄우지 않아도 15초 안에 듣고, 서버는 그 기기의 값을 지운다. 둘 중 하나라도
  꺼져 있으면 올라가지 않는다. 둘 다 커뮤니티마다 따로다. 파일이 깨져 읽히지 않으면 아무것도 올리지 않는다.
- **기능을 오래 끌 때**: 권한을 거두면 화면에서는 사라져도 표의 값은 남는다. 아래 차례로 표를 비운다. 비워도 잃는 것은 없다 — 다시
  켜면 기기가 새로 올린다. 기기마다 켜고 끈 것은 `operator` 에 있어 그대로다.
  1. 쓰기 권한을 거둔다: `revoke insert, update, delete on provider_usage from <쓰기 역할>;`
  2. 서버를 다시 띄우고 로그에 `core: provider usage off` 가 있는지 본다. superuser 로 붙는 서버에는 `revoke` 가 듣지 않으니 먼저
     superuser 가 아닌 쓰기 역할로 바꾼다.
  3. 표 주인이나 superuser 로 `truncate provider_usage;` 를 돌린다. 서버가 아직 켜져 있을 때 비우면 기기가 다시 채운다.
- **계정 이름**: 팀 이름이나 메일은 암호문으로만 저장한다(341). 키는 `HARKROOM_MACHINE_ID_KEY` 에서 이 용도로 따로 만들고 DB 에는
  두지 않는다. 키가 없으면 이름을 저장하지 않는다. 사용률·시각·기기 안의 계정 자리 이름은 암호화하지 않는다.
- **서버 키를 바꾸면**: 이름과 사용률이 함께 빈다. 이름은 기기의 첫 보고에서 돌아오고, 사용률은 새로 잰 값이 올 때까지 비어 있다.
- **권한을 주는 때**: 아래 둘이 **모두** 끝난 뒤에만 위 권한을 준다. 앞 판으로 되돌릴 때는 권한부터 거둔다.
  - 이름 암호화(341)와 안내 확인(343)이 둘 다 든 서버 판이 모든 서버 프로세스에 올라갔다. 341 의 앞 판은 이름을 평문으로 적어 백업에
    남기고, 343 의 앞 판은 안내를 확인하지 않은 사람의 값도 받는다. 그래서 341 만 든 판은 운영에 올리지 않는다.
  - 「사용량 올리기」 스위치가 든 데스크톱 앱이 나왔다. 안내가 데스크톱에서 끌 수 있다고 말하기 때문이다.
- **서버가 표 주인이나 superuser 로 DB 에 붙으면**: 권한을 주지 않아도 이 기능이 켜진다. 새 표의 권한을 처음부터 갖기 때문이라, 판을
  올리면 바로 켜진다. 표 주인의 권한은 `revoke` 로 거둘 수 있지만 superuser 의 권한은 거둘 수 없다.
- **백업**: DB 전체를 뜨는 물리 백업과 WAL 보관은 표 하나를 빼지 못한다. 화면에서 끄거나 7일이 지나 지운 값도 그 백업이 지워질
  때까지 남는다 — 이름은 암호문으로, 사용률과 시각은 그대로. **키를 DB 백업과 같은 곳에 두지 않는다**(둘이 모이면 이름이 풀린다).
  `pg_dump` 로 뜨는 곳이면 `--exclude-table-data=public.provider_usage` 로 내용을 뺄 수 있다. 다시 재면 생기는 값이다.
- **복구**: 옛 시점으로 되돌렸으면 §3-D 를 따른다.

## 6-5. API 키별·모델별 토큰 사용량 (`key_usage`)

에이전트가 API 키로 쓴 토큰을 키 연결 × 모델 × 날(한국 시간)로 모아 **키 주인에게만** 보여 주는 기능이다. 마이그레이션 345 가 표를,
346 이 임대 색인을 만든다. 하크룸에서 쓴 양만 세고, 「사용량 올리기」 스위치와 안내 확인과는 상관없이 센다.

- **권한**: 쓰기 역할에 아래를 준다. 하나라도 없으면 이 기능만 꺼지고 서버 로그에 `front: loop key.usage off` 와 모자란 권한이 남는다.
  준 뒤에는 서버를 다시 띄운다. 꺼져 있던 동안의 기록은 켠 뒤에 채워진다. 계정 삭제는 권한과 상관없이 된다.

  ```sql
  begin;
  grant select, insert, update, delete on key_usage, key_usage_day to <쓰기 역할>;
  grant select, insert, delete on key_usage_seen to <쓰기 역할>;
  grant select, update on key_usage_cursor to <쓰기 역할>;
  grant select (id, kind, account_id, detail, created_at) on measure_event to <쓰기 역할>;
  commit;
  ```

  마지막 줄은 표 단위 SELECT 나 `pg_read_all_data` 가 이미 있으면 필요 없다. 화면은 읽기 역할로 읽으므로 읽기 역할에도 네 표와
  `secret_access_log` 의 SELECT 가 있어야 한다.
- **「토큰 기록이 없는 턴」**: 끝난 턴 가운데 그 키를 받은 적이 있는데(`secret_access_log` 의 `granted`) 토큰 기록이 오지 않은 턴의 수다.
  저장하지 않고 화면을 열 때마다 센다. 키를 받기 전에 막힌 턴은 세지 않는다. 키 연결이 다른 비밀을 가리키게 바꾸면 그 전 턴은 빠진다.
- **채우기**: 턴 끝 토큰 기록(`measure_event`)을 30초마다 접어 넣는다. 화면에는 1~2분 늦게 보인다. 처음 켜지면 90일 전부터 여섯 시간씩
  나눠 채운다. 그때 이미 지워진 키 연결의 기록은 주인을 확인할 수 없어 채우지 않는다. 어디까지 왔는지는 `select upto from key_usage_cursor;`.
  턴의 임대가 끝나고 하루 안에 온 기록만 센다.
- **보관**: 90일. 한 시간마다 늘 지운다(`HARKROOM_RETENTION_DELETE` 와 무관). 지운 키의 기록도 같다. 계정을 지우면 바로 지운다.
  **지워지는 것은 모아 둔 이 표들(`key_usage*`)뿐이다.** 재료인 `measure_event` 의 `turn.tokens` 줄은 90일이 지나거나 계정을 지워도 남는다.
  그 줄에는 턴마다 키 연결 id·모델 이름·토큰 수·시도 id 등이 있다. 지우는 작업은 아직 없다.
- **백업**: 물리 백업과 WAL 보관은 표 하나를 빼지 못하므로, 지운 기록도 그 백업이 지워질 때까지 남는다. 표에는 키 값도 키 연결 이름도
  없고, 키 연결과 주인의 id·모델 이름·날짜·수만 있다.
- **복구**: 옛 시점으로 되돌리면 그 뒤에 지운 계정의 줄이 계정과 함께 돌아온다. 90일이 지난 줄은 서버가 뜨면 다시 지워진다.

## 7. 관측 지점

문제가 났을 때 먼저 볼 곳:

| 무엇 | 어디 |
|---|---|
| 요청 실패율·지연 | `GET /metrics` → `harkroom_http_requests_total{status=...}`, `harkroom_http_request_duration_seconds` |
| 지금 몇 명이 붙어 있나 | `harkroom_ws_connections` |
| **DB 풀이 찼나** | `harkroom_db_pool_waiting` — 0 보다 크게 머물면 풀 포화다(`harkroom_db_pool_total`·`_idle` 와 함께 본다). 이때 DB 를 거치는 요청과 `/readyz` 만 느려지고 `/healthz`·CPU·로그는 멀쩡하다. 풀은 최대 20개, 빈자리를 5초까지 기다린 뒤 실패한다(`db/pool.ts`) |
| **DB 가 막혔을 때 무엇이 막았나** | 서버 로그의 `db-trace:` 줄. ① `request failed` 의 `cause`(`pool_timeout` = 연결을 못 빌림, `db:<SQLSTATE>` = 쿼리 실패) ② `pool busy` 로 그때 연결을 쥔 작업 ③ `lock wait` 의 `by` 로 막은 작업과 잠금 ④ `slow sql`·`lock span` 으로 걸린 시간. DB 의 `pg_stat_activity.application_name` 에도 `<풀> <작업>`(예: `hk-write POST /mcp message.post`)이 있다. SQL 원문과 값은 남지 않는다 |
| **투영이 멈췄나** | `harkroom_projection_cursor`(모든 저장소의 합) — 값이 오르지 않으면 §3-B의 사일런트 스킵을 의심한다 |
| **에이전트가 답하지 않나** | `harkroom_agent_oldest_unread_seconds{handle=...}` — 값이 커지면 그 에이전트의 **러너 프로세스가 죽었을 가능성이 가장 크다**. 서버는 정상이고 다른 지표도 정상인 채로 사용자만 답을 못 받는 상태다(2026-09-01 실제 발생). **답할 의무가 있는 계정만 센다** — 사람과, 정의(`agent_config`)가 없는 에이전트 계정은 없다(아래 §7) |
| avcs 연결 상태 | `GET /healthz` → `avcs.connected`. `avcs.configured` 가 `false` 면 끊긴 것이 아니라 주소를 정하지 않은 것이다 |
| **지금 도는 서버가 무슨 코드인가** | `GET /healthz` → `version`·`commit`·`startedAt` (아래 §7-A) |
| 누가 무엇을 바꿨나 | `GET /audit` (admin) |
| 개별 요청 | 컨테이너 로그(stderr) |

스크레이프에는 인증이 필요하다. 만료 없는 **에이전트 PAT**를 쓰는 것이 실용적이다
(사람 세션 토큰은 안 쓰면 14일에 만료되고, 쓰는 동안 늘어나도 처음 로그인에서 90일이 상한이다).

### 7-A. 배포가 낡았는지 — 서버가 스스로 말한다

`GET /healthz` 가 자기 버전을 싣는다(인증 없이 읽힌다):

```
$ curl -fsS http://localhost:3400/healthz
{"ok":true,"avcs":{"configured":false,"connected":false},
 "version":"0.1.174","commit":"bd06243","startedAt":"2026-09-10T09:12:03.114Z"}
```

세 값이 **각각 다른 질문**에 답한다 — 하나만 보고 판단하지 마라:

| 값 | 답하는 질문 | 어디서 오나 |
|---|---|---|
| `version` | 무슨 릴리스인가 | `packages/desktop/src-tauri/tauri.conf.json`(버전 정본)을 이미지에 실어 읽는다 |
| `commit` | 정확히 무슨 코드인가 | **빌드가 심는다.** 릴리스 하나에 커밋이 여럿 들어가므로 `git log` 로 따지려면 이것이 필요하다 |
| `startedAt` | 언제 뜬 것인가 | 프로세스 기동 시각. **버전이 안 바뀌는 재배포에서는 이것만 달라진다** |

**커밋을 심으려면 빌드할 때 넘겨라.** 안 넘겨도 빌드는 되고 `commit` 이 `null` 일 뿐이다:

```
HARKROOM_COMMIT=$(git rev-parse --short HEAD) \
  docker compose -p <프로젝트> build server
```

**아니면 손으로 빌드하지 말고 공식 이미지를 당겨라.** 그쪽은 CI 가 커밋을 **항상** 심고,
버전도 릴리스 태그에서 구운 것이라 둘 다 어긋날 자리가 없다. 넘기는 것을 한 번 잊으면
`commit: null` 이 되고, 그 배포는 "지금 도는 게 무슨 코드인가"에 답하지 못한다
(2026-09-14 에 실제로 그 상태였다):

```
HARKROOM_SERVER_TAG=<릴리스 번호> docker compose -p <프로젝트> pull server
HARKROOM_SERVER_TAG=<릴리스 번호> docker compose -p <프로젝트> up -d --no-deps server
```

`--no-deps` 를 빼지 마라 — 없으면 compose 가 postgres 까지 손댈 수 있다. 되돌리기는 그
숫자를 전 릴리스로 바꿔 두 줄을 다시 돌리는 것이다.

데스크탑 앱은 이것을 **설정 → Communities** 의 각 줄에 그린다. **`version` 이 아예 안 오는
서버**는 이 필드가 생기기 전 판이므로 그 자체가 재배포 신호다.

#### 뒤처진 것과 안 도는 것은 다르다

앱은 두 가지를 **갈라서** 말한다. 버전이 다른 것만으로 경고를 켜면 그 경고는 거의 항상
켜져 있고(릴리스는 하루에도 여러 번 돌고 서버는 손으로 재배포한다), 그러면 아무도 안 본다.

| 서버가 | 화면이 | 지금 할 일 |
|---|---|---|
| 앱과 같거나 앞선다 | 숫자만 | 없다 |
| 뒤처졌지만 **호환 하한은 넘는다** | 주의색 한 줄 — *"뒤처졌지만 요구 버전은 넘는다"* | 없다. 편할 때 재배포 |
| **호환 하한보다 낮다** | 화면 위쪽 **붉은 띠** + 줄이 고장색 — *"v{하한} 이상으로 재배포해라"* | **지금 재배포** |
| 버전을 안 싣는다 | 주의색 — *"버전을 싣기 전 판이다"* | 재배포하면 숫자가 보인다 |

**호환 하한**은 `packages/shared/src/compat.ts` 의 `MIN_SERVER_VERSION` 이다 — *"이 앱이
제대로 돌려면 서버가 최소 이 버전이어야 한다"*. 자동으로 오르지 않는다: 서버 표면에
기대는 것을 앱에 새로 넣은 사람이 그 PR 에서 함께 올리고, 무엇이 깨지는지를 그 파일의
표에 적는다(`CONTRIBUTING.md` §*When your change needs a newer server*). 하한 아래 서버는
**띠가 서므로 설정을 열지 않아도 보인다**(활성 커뮤니티 기준, 그 버전에 대해 닫을 수 있다).

지금 값과 근거는 그 파일 하나만 열면 된다. 서버에서 하한을 넘는지 눈으로 확인하려면:

```
curl -fsS http://localhost:3400/healthz | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])'
```

> 이 표면이 생긴 이유: 2026-09-10 에 머지 10분 **전**에 빌드된 이미지가 34시간을 돌았고,
> 그 사이 그 머지가 막았어야 할 사고가 났다. 화면에는 `Connected` 만 떠 있어 아무도
> 배포가 낡은 것을 몰랐다. **원인 분석의 첫 질문을 "지금 도는 것이 무슨 코드인가"로
> 만들려면 그것이 한 번의 curl 로 나와야 한다.**

## 8. 에이전트가 답하지 않을 때

2026-09-01 실측: 사용자가 `@agent`를 불렀는데 답이 없었다. **서버·DB·투영 전부 정상이었고
러너 프로세스가 죽어 있었다.** 그 상태에서 보이는 것과 안 보이는 것:

| 어디 | 무엇이 보이나 |
|---|---|
| 데스크탑 | **아무것도.** 부른 상대가 조용한 것만 보인다 — 러너가 죽었다는 신호가 UI에 없다 |
| 사이드바 presence | 에이전트는 WS를 물지 않으므로 **원래부터 회색**이다. 살았는지 죽었는지 구분되지 않는다 |
| `GET /healthz`·`/metrics` 기본 지표 | 전부 정상 |
| **`harkroom_agent_oldest_unread_seconds`** | **값이 계속 커진다** ← 유일한 신호 |

### 지표에 없는 계정 — 그것이 의도다

`kind='agent'` 라도 **정의(`agent_config` 행)가 없는 계정은 이 지표에 나오지 않는다.** 둘이 있다:

- `harkroom` — avcs 투영용 시스템 계정. 투영 워커가 만들고 러너가 없다.
- 정의 없이 만들어진 계정(옛 테스트 계정 등) — 답할 러너가 없고 앞으로도 없다.

사용자는 사이드바에 보이니 자연스럽게 부른다. 그 미처리를 지표에 넣으면 **영원히 쌓이며 절대
내려오지 않는다** — 경보가 반복되고, 사람이 경보를 무시하게 되고, 그때 진짜 러너가 죽으면
아무도 안 본다. 그래서 뺀다. **"부름이 처리되지 않는다"가 문제인 것은 답할 의무가 있는
상대일 때뿐이다.**

정의 없는 에이전트를 사용자가 계속 부른다면 지표가 아니라 그 계정을 정리하거나 정의를 붙이는
것이 답이다(UI 의 Add/Edit agent).

확인 순서:
1. `GET /metrics`에서 그 핸들의 값을 본다. 커지고 있으면 러너 쪽이다.
   **값이 아예 없으면** 그 계정에 정의가 없는 것이다(위 문단) — 러너 문제가 아니다.
2. **오퍼레이터**가 살아 있는지 본다 — 러너를 띄우고 다시 띄우는 것은 오퍼레이터다(8-0).
   앱이 있는 머신이면 설정 › Operators 에서 그 오퍼레이터가 온라인인지, 앱 없는 머신이면
   `launchctl list | grep dev.harkroom.operator`(PID 자리가 `-` 면 죽어 있고 재시작을 못 하는
   상태다) 또는 `systemctl --user status harkroom-operator`. 그리고 설정 › 에이전트 상세에서 그
   에이전트가 **배정돼 있는지** — 배정이 없으면 어느 오퍼레이터도 띄우지 않는다.
3. 로그를 본다. 오퍼레이터: 데이터 디렉터리의 `operator/operator-v1.log`(앱이 띄운 경우),
   `~/Library/Logs/harkroom-operator.<8자>.log`(launchd 템플릿), `journalctl --user -u harkroom-operator`
   (systemd). 러너: 같은 디렉터리의 `operator/runner-<agentId>.log` — 러너가 배정을 거절당했으면
   (`personal_on_foreign_operator`·`operator_owner_unknown`(소유자를 아직 확인하지 못함 — 스스로 다시 묻는다)·`mcp_config_write_failed`) 오퍼레이터 로그에 사유가 있다.
4. 러너가 뜨면 쌓인 것을 처리한다. 설계가 at-least-once이므로 **늦게라도 답한다** —
   inbox 항목은 읽음 처리 전까지 남는다.

### 답할 러너가 없는 계정 (지표에는 안 나온다)

`kind='agent'`이지만 정의(harness)가 없는 계정이 있다 — `harkroom`(avcs 투영용 시스템 계정)과
과거 검증에 쓴 테스트 계정들. 사이드바에 DM으로 보이므로 사용자가 자연스럽게 부르지만
답할 주체가 없다.

**지표는 이들을 세지 않는다**(답할 의무가 있는 계정만 센다). 그래서 값이 아예 없다.
그 자체가 신호다 — 사용자는 부른 상대가 조용한 것을 보는데 지표에는 아무것도 없다.
확인:

```sql
select a.handle, c.harness
from account a left join agent_config c on c.account_id = a.id
where a.kind = 'agent';
```

`harness`가 비어 있으면 harkroom가 실행할 수 없는 계정이다. 답은 지표를 고치는 것이 아니라
그 계정을 정리하거나 정의를 붙이는 것이다(UI의 Add/Edit agent).

## 8-0. 오퍼레이터가 띄우는 러너 (#250 → `#431` → 스펙 2026-09-20)

감독(8-1) 대신 **오퍼레이터**에 맡기는 길이 있다. 오퍼레이터는 머신마다 하나 상주하며
서버에 붙어 **배정**을 받는다 — 설정 › Operators 에서 등록 코드를 발급해 그 머신에서
`harkroom-operator register` 에 넣고, 설정 › 에이전트 상세에서 그 오퍼레이터를 배정하면
러너가 뜬다. **앱은 러너를 띄우지 않는다.** 앞 판본(#250)의 *"앱이 내가 소유한 에이전트를
띄운다"* 는 서버를 원격지로 옮기자 드러난 결함의 원인이었다 — 앱이 없으면 에이전트도 없었다.
배정되지 않은 에이전트는 지금도 사람이 띄운다(그 명령은 아래 "손으로 띄우는 길" 이다).

### 앱은 러너의 부모가 아니다 — daemon 이 띄운다 (`#431` 2단계)

**이 절이 서술하던 구조가 바뀌었다.** 예전에는 앱이 `pnpm` 을 자식으로 직접 띄웠고, 그래서
"저장소가 어디 있나"·"`pnpm` 이 어디 있나"를 사람이 설정으로 알려 줘야 했다. 지금은 셋 다 없다:

| 무엇 | 예전 | 지금 |
|---|---|---|
| 러너 실행 파일 | `pnpm --filter @harkroom/agent start`(소스) | **단일 번들**을 Tauri 사이드카(`externalBin`)로 앱과 함께 배포 |
| 러너의 부모 프로세스 | 앱 | **daemon**(앱은 소켓으로 "띄워라"라고 말할 뿐이다) |
| 사람이 정하던 설정 | harkroom repository path · pnpm path | **없어졌다** — 물음 자체가 사라졌다 |

사이드카는 앱 실행 파일과 **같은 디렉터리**에 놓인다(macOS `.app` 이면
`Contents/MacOS/harkroom-runner`). 그래서 앱도 daemon 도 러너를 `PATH` 에서 찾지 않고 자기
옆에서 찾는다 — 저장소 경로를 지어내던 옛 문제가 통째로 사라진 이유다.

daemon 을 앞에 세운 것은 `#430` 의 실측 때문이다: 앱이 러너의 부모이면 앱이 죽을 때 러너도
같이 죽고, 살아 있는 러너를 서버 presence 로 추측해 판정하다가 **남의 러너 하나에 앱 전체가
아무것도 못 띄우는** 상태가 됐다. 지금 판정은 daemon 이 자기 장부와 `kill(pid, 0)` 으로 한다
(상태 표는 아래).

설정 → 연결의 *Auto-start runners* 토글은 **사라졌다** — 앱이 띄우지 않으니 켜고 끌 것이
없다. 그 자리는 설정 › Operators(등록·폐기)와 에이전트 상세의 배정이다.

**명령은 설정에서 바꿀 수 없다.** 이 성질은 그대로다 — 다만 근거가 바뀌었다. 예전 근거는
"Tauri shell 스코프에 그 명령 한 줄만 허용해 뒀다" 였는데, **러너는 이제 shell 플러그인으로
뜨지 않는다**(Rust invoke → daemon). 지금 근거는 `#425` 의 패턴이다: 웹뷰는 실행 대상도
인자도 넘기지 않고, 무엇을 띄울지는 Rust 와 daemon 안에 고정돼 있다. 사람이 편집할 수 있는
명령을 만들면 그 순간 웹뷰가 임의 명령을 실행할 수 있는 표면이 된다.

### 손으로 띄우는 길 — 사라졌다

앞 판본은 여기 `HARKROOM_URL=… HARKROOM_PAT=… harkroom-runner` 명령을 두 갈래(사이드카·pnpm)로
적어 뒀다. 단계 4(스펙 2026-09-20 §5)에서 그 길이 닫혔다: **러너는 서버를 모른다.** 러너가
받는 env 는 이 머신의 오퍼레이터 소켓과 자기 id·secret, 그리고 `harkroom-operator` 경로뿐이고,
서버 URL 도 PAT 도 없다. 서버에 말하는 것은 오퍼레이터이며 인증은 오퍼레이터 토큰 +
`X-Harkroom-Agent` 다(배정이 곧 인가). 사이드카(`/Applications/Harkroom.app/Contents/MacOS/harkroom-runner`)
는 그대로 배포되지만 그것을 실행하는 것은 사람이 아니라 옆에 놓인 `harkroom-operator` 다. 앱 번들에는 Rust 러너만
들어 있다(Node 러너 `harkroom-runner` 는 번들에서 빠졌다).

배정되지 않은 에이전트는 **돌지 않는다** — 그것이 이제 정상 상태이고, 화면(에이전트 상세의
"어디서 돌리나")이 그 사실을 말한다. 예전의 개발용 `pnpm --filter @harkroom/agent start`(Node 러너 소스)는
2026-11-21 TS 러너와 함께 저장소에서 빠졌다 — 러너는 Rust(`crates/harkroom-runner`) 하나다.

**손으로 띄운 러너가 앱의 러너 목록에 나타나지 않는다**는 앞 판본의 문장은 그래서 대상이 없어졌다 —
러너는 전부 오퍼레이터의 장부에 있고, 앱은 이 머신의 그 장부를 읽을 뿐이다. 다른 머신의
오퍼레이터가 돌리는 러너는 여기 안 보이고, 얼굴은 서버 presence 를 따른다.

### 함정: GUI 로 띄운 앱의 `PATH` (8-1 과 같은 함정이다)

macOS 에서 Finder/Dock 으로 띄운 앱의 `PATH` 는 로그인 셸의 것이 아니라
`/usr/bin:/bin:/usr/sbin:/sbin` 정도다 — launchd 감독(8-1)이 겪는 그 함정과 같은 것이다.

**표적이 두 번 바뀌었다.** 처음에는 못 찾는 것이 `pnpm` 이었고 러너가 아예 안 떴다.
사이드카 배포 뒤에는 사이드카 자체가 `PATH` 에서 찾는 대상이 아니게 됐고(앱이 그 경로를
직접 안다), 남은 표적은 러너가 턴마다 부르는 `claude`·`codex`·`avcs`·`git` 이었다.

**그런데 한 자리가 빠져 있었다 — `#513`.** 사이드카는 셔뱅 스크립트(`#!/usr/bin/env node`)라
**그것을 실행할 `node` 자신이 `PATH` 에서 발견돼야 한다.** GUI 로 띄운 앱의 `PATH` 에는
Homebrew 도 nvm 도 없으므로, 실측(2026-09-06 — `.dmg` 설치 + Finder 로 열기)에서 daemon 이
이렇게 죽었다:

```
env: node: No such file or directory       # 종료 코드 127
```

daemon 이 안 뜨면 러너도 안 뜬다(daemon 이 러너의 부모다) — **모든 에이전트가 기동에
실패했다.** `#305` 의 장치가 있었는데도 걸린 이유는 그 값이 **러너에만** 넘어가고
`spawn_daemon` 에는 안 닿았기 때문이다.

지금 장치는 이렇다(`#513`):

1. **Rust 가 로그인 셸의 `PATH` 를 한 번 캐내 캐시한다**
   (`src-tauri/src/login_path.rs`). `$SHELL -lc 'echo $PATH'` 를 `PATH` 를 얻기 위해서만
   돌리고(자식을 이 셸로 띄우는 것이 아니다), 그 값을 **daemon 과 러너 양쪽**의 자식
   `PATH` 로 넘긴다. 프로세스 생애 동안 한 번만 읽는다.
2. **못 읽으면 `SYSTEM_PATH_FALLBACK`**(`/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin`)으로
   물러난다. **빈 `PATH` 를 넘기지 않는 것**이 계약이다 — 빈 값은 없는 것보다 나쁘다.
3. **그래도 `node` 가 없으면 화면이 말한다.** daemon 이 127 로 죽고 그 로그가 `node` 부재를
   말하면, 앱이 *"`node` 를 못 찾았다 + 여기서 받아라 + 이때 쓴 `PATH` 는 이것이다"* 를
   러너 상태 사유로 올린다(`daemon_client::node_missing_reason`, `#476` 의 안내를 재사용).

**왜 웹뷰가 아니라 Rust 인가 — 순서 때문이다.** daemon 은 웹뷰보다 먼저 뜬다(`#431`
2단계 A: `controller.start` 가 러너를 띄울지 정하기 **전에** `ensureDaemon` 을 부른다).
그래서 웹뷰가 캐낸 값을 기다릴 수 없다. 그리고 Rust 가 캐내면서 웹뷰까지 자기 셸을 계속
부르면 **출처가 둘**이 되므로, 웹뷰 쪽은 값을 만들지 않고 `login_path` invoke 로 **묻기만**
한다 — 값도 캐시도 하나다.

디렉터리 하나만 남기지 않는 이유가 위의 하네스 목록이다. 턴이 실패하면 그 사유는 앱이
지어내지 않고 러너 자신의 출력이 그대로 사람에게 보인다(`#368`).

**웹뷰의 실행 표면은 이제 0개다.** `#305` 가 남겨 뒀던 `capabilities/default.json` 의
`login-path` 항목(`shell:allow-execute`)이 `#513` 에서 통째로 사라졌다 — 셸을 부르는 일이
Rust 로 옮겨갔기 때문이다. `#250` 이 좁히기 시작한 경계가 여기서 비었고,
`test/runnerShellScope.test.ts` 가 그것이 다시 열리지 않는지 지킨다. Rust 쪽 셸 호출도
인자가 리터럴(`["-lc", "echo $PATH"]`)이라 임의 명령을 실행하지 않는다 — 같은 파일이
그것도 함께 못박는다.

### 앱 없는 머신 — `register` 와 `serve` (단계 6 → Rust 전환 P1b)

앱이 있는 머신은 **설정 › Operators › "이 머신을 등록"** 한 번이면 끝이다 — 앱이 코드를 발급해 이
머신의 오퍼레이터에 넘기고, 오퍼레이터가 claim 해 곧바로 그 커뮤니티에 붙는다. 아래는 앱이 없는
머신의 길이고, CLI `register` 도 **그 커뮤니티의** 오퍼레이터 소켓이 떠 있으면 그쪽에 시킨다(재시작 없음).

오퍼레이터는 **커뮤니티 하나에 하나**다(`harkroom-operator serve --base-url <주소>`). 옛 Node 판처럼 한
프로세스가 여러 커뮤니티를 맡는 길은 없다 — 커뮤니티가 둘이면 `serve` 도 둘 띄운다.
각 오퍼레이터의 자리(뿌리)는 `~/.harkroom-agent/c/<sha256(주소) 앞 8자>/` 이고, 소켓·설정·토큰이 그 아래 있다.

```sh
# 1. 설정 › Operators(아무 기기의 앱)에서 등록 코드를 발급한다 — 5분·1회용.
# 2. 그 머신에서 코드를 토큰으로 바꾼다. 토큰은 <뿌리>/operator/secrets/ 에 0600 파일로 남고(키체인을 쓰지 않는다 —
#    키체인 없는 Linux 도 같다), <뿌리>/operator/operator.json 에 그 서버의 자리가 생긴다.
#    끝에 이 커뮤니티의 오퍼레이터를 띄울 serve 명령을 보여 준다.
harkroom-operator register https://<host> <코드> --name lab-mac
# 3. 그 자리에 이 머신이 돌릴 에이전트를 적는다(키는 에이전트 계정 id). 앱이 있는 머신이면
#    설정 › 에이전트 상세의 "이 머신" 절이 같은 파일에 같은 것을 쓴다 — 손으로는 앱 없는 머신에서만.
#    { "communities": { "https://<host>": { "agents": { "<agentId>": { "workingDir": "~/dev/x" } } } } }
# 4. 상주시킨다 — register 가 보여 준 명령 그대로. 같은 머신에 앱이 나중에 떠도 같은 소켓을 보고
#    "이미 서비스 중"으로 물러난다. 러너는 오퍼레이터 옆의 harkroom-runner 로 뜬다(없으면 배정을 받아도 못 띄운다).
harkroom-operator serve --base-url https://<host>
# 5. 설정 › 에이전트 상세에서 그 오퍼레이터를 배정한다. 러너가 뜬다.
```

register 가 보여 준 명령에 `--app-data <dir>` 이 붙어 있으면, 그 커뮤니티의 뿌리를 앱 데이터 디렉터리의
색인(`operators.json`)이 정한 것이다(앱이 옛 단일 자리를 그대로 쓰게 적어 둔 legacy 칸 등). 감독 설정에도 그 인자를
그대로 넣는다 — 빼면 오퍼레이터가 계산한 뿌리를 보고 "토큰이 없다(등록 전)"로 서버에 붙지 않는다.

**한 기기에 같은 커뮤니티의 오퍼레이터를 둘 두려면** 둘째를 `--app-data <절대 경로>` 로 등록한다(기본 데이터 디렉터리가
아닌 폴더). `register` 가 그 폴더의 색인에 뿌리 `<dir>/c/<8자>` 를 적으므로 토큰·소켓·설정이 첫째와 갈린다 —
이 인자 없이 한 번 더 등록하면 뿌리가 같아서 **첫째의 등록을 덮는다.** 둘째에게 가는 명령(`serve`·`agent`·`account`·
`doctor`)에는 늘 같은 `--app-data` 를 붙인다.

```bash
harkroom-operator register https://<host> <코드> --name <둘째 이름> --app-data ~/.harkroom-op2
harkroom-operator agent add <agent-id> --base-url https://<host> --app-data ~/.harkroom-op2
harkroom-operator serve --base-url https://<host> --app-data ~/.harkroom-op2
```

- systemd 유닛 이름은 register 가 찍은 것을 쓴다. 커뮤니티 키(`<8자>`)의 env 파일을 첫째가 쓰고 있으면
  `<8자>-<4자>` 로 안내한다 — 같은 이름으로 적으면 첫째의 env 파일을 덮는다.
- 러너 상태(세션·워크스페이스)는 여전히 `AGENT_STATE_DIR`(기본 `~/.harkroom-agent`)다. **같은 에이전트를 두 오퍼레이터에
  배정할 것이면** 둘째의 env 파일에 `AGENT_STATE_DIR=<다른 절대 경로>` 를 한 줄 더 적어 러너 상태도 가른다.
  하네스 로그인(claude·codex 계정)은 HOME 의 것을 둘이 함께 쓴다.

**옛 Node `run` 머신(앱 없음)은 그대로 옮겨지지 않는다.** 옛 단일 자리(`<데이터 디렉터리>/operator/operator.json`)는
색인에 legacy 칸이 있을 때만 읽히는데, 그 칸은 앱이 뜰 때만 적는다. 앱이 없는 머신은 새로 `register` 한다.

소켓 경로는 100바이트까지다(`socket_path_too_long` 으로 거절). 계산한 뿌리면 HOME 이 47바이트까지 된다.

데이터 디렉터리(색인 `operators.json` 이 사는 곳)의 기본값은 앱과 같다: macOS `~/Library/Application Support/app.harkroom.desktop`,
리눅스 `$XDG_DATA_HOME/app.harkroom.desktop`. 감독(launchd/systemd)은 8-1 이다.

에이전트에 `mcpServers` 이름이 달려 있으면 그 정의는 **이 머신**에 있어야 한다 —
`<뿌리>/operator/mcp-servers.json`(`{ "<이름>": { "command": …, "args": […], "env": {…} } }`)
또는 `~/.claude.json` 의 `mcpServers`. 없는 이름이 있으면 오퍼레이터는 **그 MCP만 빼고** 띄운다.
빠진 이름은 오퍼레이터 로그와 설정 › 에이전트의 기기 줄에 보인다. 쓰려면 그 기기에 정의를 더하고 에이전트를 다시 시작한다.

### PAT 는 없다 — 배정이 곧 인가

앞 판본 둘을 지나 왔다: *"PAT 는 앱이 쥐고, 회전은 사람이 누를 때만"*(앱이 키체인에 두고 러너에
넘겼다) → *"PAT 는 오퍼레이터가 받아 간다"*(단계 2~3 의 임시 경로, `POST /operator/agents/:id/pat`).
**둘 다 사라졌다.** 지금 오퍼레이터가 돌리는 에이전트에는 PAT 자체가 없다: 오퍼레이터가 러너
대신 서버에 말하고, 서버는 (오퍼레이터, 에이전트) 쌍이 `agent_assignment` 에 있는지 보고 그
요청을 그 에이전트로 세운다(`auth/plugin.ts` 의 `X-Harkroom-Agent`). PAT 는 `design.md` §1 의
외부 접속형(오퍼레이터 없이 직접 붙는 에이전트·Claude Code 등록)에만 남는다.

서버가 오퍼레이터를 거절하면(토큰 폐기·배정 해제) 러너는 다음 호출에서 401/403 을 받고 **종료
코드 78**로 스스로 물러난다 — 서버가 진실의 원천이라는 성질은 그대로다. 그 안내문은 PAT 교체가
아니라 설정 › Operators 와 배정을 가리킨다. 배정이 살아 있으면 오퍼레이터가 백오프 뒤 다시 띄운다.

옛 키체인 항목(`harkroom.runner.pat.*`)은 앱이 더 읽지 않는다 — 손으로 지운다: 키체인 접근에서
`harkroom.runner` 로 검색해 항목을 삭제한다(macOS). 서버 쪽 옛 PAT 는 설정 › 에이전트 상세의
PAT 절에서 폐기한다.

### 상태 표시가 말하는 것

| 표시 | 뜻 |
|---|---|
| 이 기기에서 실행 중 | 이 머신의 오퍼레이터 장부에 있고 `kill(pid, 0)` 으로 살아 있음을 확인했다. 단계 2 뒤로 앱이 만드는 상태는 이것 하나다 — 앱은 어떤 러너도 띄우지 않으므로 전부 "들고 있음"이다 |
| (없음) | 이 머신의 장부에 없다. 다른 머신의 오퍼레이터가 돌리는 러너는 여기 안 보이고, 얼굴은 서버 presence 를 따른다 |

앞 판본의 '실행 중'·'종료 (78 …)'·'기동 실패' 행은 앱이 러너를 띄우던 시절의 판정이다.
그 사실들(하네스가 없다·로그인이 풀렸다·PAT 가 폐기됐다)은 오퍼레이터가 알고, 능력
(`hello.capabilities.harnesses`)으로 서버에 오른다 — 화면이 그것을 다시 보이는 것은 뒤 단계다.

문구의 정본은 `packages/desktop/src/components/RunnerStatus.tsx::runnerStatusLabel` 이다.
**옛 표에는 `외부에서 실행 중`(이미 러너가 붙어 있다 — presence)이 있었다.** 그 이름과 그
판정 근거가 함께 사라진 것이 `#430`·`#482` 다: presence 는 서버의 추측이라 "내가 모르는
러너가 이 계정으로 붙어 있다"와 "내 러너가 살아 있다"를 못 가른다. 지금 값(`adopted`)이
말하는 것은 **daemon 이 직접 확인한 생사**뿐이고, presence 와의 어긋남은 상태가 아니라
사유 한 줄로 붙는다.

**키체인을 읽지 못하면 발급하지 않는다.** '없다'로 삼키면 앱은 새 PAT 를 발급하고 옛 것을
폐기하는데, 그 옛 PAT 로 지금 일하고 있는 러너가 죽는다 — 키체인 한 번의 실패로 회전
금지 결정이 무너진다. 그 경우 상태는 '기동 실패' 로 남고 사유를 말한다(키체인 잠김은 사람이
푸는 것이고, 조용한 재시도는 실패를 다시 숨긴다).

## 8-1. 오퍼레이터를 감독 하에 두기

감독할 대상은 **오퍼레이터**다 — 러너가 아니다(스펙 2026-09-20 §8). 앞 판본은 에이전트마다
`dev.harkroom.agent.<handle>.plist` 하나씩 러너를 감독했고 그 plist 에 서버 URL 과 PAT 가 평문으로
담겼다. 지금은 **커뮤니티마다 오퍼레이터 하나**(`harkroom-operator serve --base-url <주소>`)이고 러너는 그
오퍼레이터가 배정을 받아 띄우며, 죽으면 백오프 뒤 다시 띄운다. 감독 설정에는 서버 주소만 있고 비밀이
없다 — 토큰은 그 커뮤니티 뿌리의 `operator/secrets/` 에 있다. 커뮤니티 키(`<8자>`)는 register 가 찍은 설정 경로의
`c/<8자>` 다.

| 플랫폼 | 템플릿 | 붙이는 법 |
|---|---|---|
| macOS | [`ops/operator.plist.template`](../ops/operator.plist.template) | `@BIN@`·`@RUNNER@`·`@BASE_URL@`·`@KEY@`·`@USER@` 를 채워 `~/Library/LaunchAgents/dev.harkroom.operator.<8자>.plist` 로, `launchctl load` |
| Linux | [`ops/operator@.service.template`](../ops/operator@.service.template) | `@BIN@`·`@RUNNER@` 을 채워 `~/.config/systemd/user/harkroom-operator@.service` 로(한 번), 커뮤니티마다 `~/.config/harkroom/operator-<8자>.env` 에 `BASE_URL=`, `systemctl --user enable --now harkroom-operator@<8자>`, `loginctl enable-linger` |

**Linux 는 설치 스크립트가 위 표의 앞 절반을 대신한다**(L1b). 릴리스의 `install.sh` 는 묶음을 https 로 받아
`SHA256SUMS` 와 맞지 않으면 멈추고, sudo 없이 `~/.local/share/harkroom` 에 풀고 `~/.local/bin/harkroom-operator` 를 잇고,
유닛 `~/.config/systemd/user/harkroom-operator@.service` 를 쓴다. 이어서 API 키 턴의 격리(linux claude 는 bubblewrap·socat 이
있어야 뜬다)를 준비한다 — sudo 를 쓰는 단계는 이것뿐이고 돌리기 전에 `[sudo]` 줄로 찍는다: 없으면 `apt-get` 으로 `bubblewrap`·`socat`
을 깔고(다른 배포판은 명령만 찍는다), `kernel.apparmor_restrict_unprivileged_userns=1` 이면서 `bwrap` 이 못 뜰 때만
`/etc/apparmor.d/bwrap`(userns 허용)을 깐다 — bwrap 프로필이 이미 있으면 덮지 않고, AppArmor 가 없으면 건너뛴다. 끝에
`bwrap --ro-bind / / true` 로 점검하고 실패하면 할 일을 찍는다. 어느 것도 설치를 멈추지 않으며, `--no-sandbox-deps` 는 sudo 단계를 빼고
명령만 찍는다. 깐 AppArmor 프로필은 `--uninstall` 이 지우지 않는다(다른 프로그램도 bwrap 을 쓴다). **아무것도 켜지 않는다** — 남은 순서는 사람 몫이다:

1. `harkroom-operator doctor` — 이 기기의 환경 점검을 먼저 본다.
2. `harkroom-operator register <서버 주소> <등록 코드>` — 찍힌 설정 경로의 `c/<8자>` 가 커뮤니티 키다.
3. `~/.config/harkroom/operator-<8자>.env` 에 `BASE_URL=<서버 주소>` (필요하면 `EXTRA_ARGS=`).
4. `systemctl --user enable --now harkroom-operator@<8자>` 와 `loginctl enable-linger "$USER"`(로그아웃 뒤에도 돈다).

셸 명령을 가두는 상자(`box-helper`, **아직 어느 턴도 쓰지 않는다**)의 장부는 OS 사용자마다 한 곳, 계정 홈의 `~/.harkroom-box` 다.
도우미가 `books_version` 이나 `books_not_private` 로 안 뜨면 그 폴더의 판이나 권한이 맞지 않는 것이다. `books_version` 이면 먼저
오퍼레이터를 새 판으로 올려 본다. 그래도 안 되면 이 사용자의 오퍼레이터를 모두 멈춘 뒤 폴더를 다른 이름으로 옮기고 다시 띄운다.
옮기기 전에 도우미가 강제로 죽은 적이 있으면 작업 폴더에 빈 `AGENTS.md`·`CLAUDE.md` 같은 것이 남을 수 있다 — 비어 있는지 보고 지운다.
다시 띄우기 전에, 옮긴 폴더의 `*.absent` 에 적힌 파일도 작업 폴더에 있으면 지운다. 경로는 작업 폴더 기준이고 NUL 로 나뉘어 있다.
경로 중간의 폴더가 링크면 지우지 않는다. 옮긴 폴더
안에서 이렇게 보면 작업 폴더(`==` 줄)와 그 파일들이 나온다: `for f in *.absent; do echo "== $(cat "${f%.absent}.use")"; tr '\0' '\n' < "$f"; done`

판올림은 **오퍼레이터가 스스로 한다**(묶음으로 깔고 systemd 아래에서 돌 때 기본 켬). `serve` 가 30분마다 릴리스의 서명된
목록(`operator-manifest.json` + `.sig`)을 구운 공개키로 검증하고, 새 판이면 도는 턴이 없을 때(2시간 넘게 안 비면 그때)
오퍼레이터와 러너를 함께 받아 크기·sha256 을 맞춘 뒤 바꾸고 끝난다 — 유닛의 `Restart=always` 가 새 판으로 띄운다. 이전
바이너리는 옆에 `.prev` 로 남고, 새 판이 3번 뜨고도 10분을 못 버티면 `.prev` 로 되돌린 뒤 그 판을 건너뛴다. 로그는
`자동 업데이트` 로 시작하는 줄이다. 공개키가 없는 빌드·앱 번들 안의 오퍼레이터(앱 업데이트가 맡는다)·개발 빌드에서는
돌지 않는다. 끄려면 env 파일의 `EXTRA_ARGS` 에 `--no-auto-update` 를 더하거나 `HARKROOM_AUTO_UPDATE=off` 를 적는다.
systemd 가 아닌 감독(다시 띄워 주는 것) 아래라면 `--auto-update` 로 켠다 — 감독이 없으면 새 판이 있다는 줄만 찍는다.
오퍼레이터는 제 실행 파일이 있는 폴더(`<PREFIX>/bin`)에 쓸 수 있어야 스스로 바꾼다 — root 가 가진 PREFIX 에 깔고 다른
사용자로 돌리면 확인 때마다 「바꾸지 못했다」 줄만 찍힌다(간격은 최대 6시간까지 늘어난다). 그런 설치는 자동 업데이트를
끄고 손으로 올린다. 뜨는 횟수는 소켓 자리를 쥔 `serve` 만 센다 — 이미 도는 인스턴스 옆에서 `serve` 를 또 띄워도 되돌림에
세지 않는다. 바꾸거나 되돌리면 `<PREFIX>/VERSION` 도 같은 판으로 고친다.
단계는 서버에도 남는다 — 받기·검증·풀기·재기동을 그때그때 `upgrade.progress` 로 내고, 성공(`healthy`)은 **새 판으로 다시
떠서 1분을 버틴 뒤** 서버에 붙어 있을 때 낸다(끊겨 있으면 붙은 뒤에). 되돌림(`rolled_back`)은 되돌린 이전 판이 다시 떠서
낸다. 실패(`failed`)의 까닭은 정해 둔 짧은 낱말뿐이고 자세한 오류 글은 이 기기의 로그에만 남는다. 기기 설정 화면의
업데이트 이력(최근 20줄)이 이것이다. 이 보고가 든 판끼리 바뀔 때부터 남는다(그 전 판에서 올라올 때는 줄이 없다).
손으로 올릴 때는 `harkroom-operator update`(같은 검증) 또는 `install.sh` 를 다시 돌린 뒤
`systemctl --user restart 'harkroom-operator@*'` 다 — 어느 길이든 상태(`~/.harkroom-agent`)와 env 파일은 건드리지 않는다. 지울 때는 `sh install.sh --uninstall`(유닛·실행 파일·링크만 지우고 상태·env 는 남긴다).
체크섬은 받다가 깨진 파일을 막는다. 출처 증명은 아니다 — 공식 릴리스 주소에서 받는다. glibc 2.35 미만·musl 은 소스 빌드다.

함정은 셋이고 전부 템플릿 주석에 있다:

- **감독할 대상은 실행 파일 그 자체다.** `pnpm` 같은 중간 프로세스를 감독하면 오퍼레이터가
  죽어도 그 프로세스가 남아 감독이 재시작하지 않는 경우가 생긴다. 사이드카
  (`/Applications/Harkroom.app/Contents/MacOS/harkroom-operator`)를 그대로 적는다.
- **`PATH` 를 명시한다.** launchd·systemd 는 로그인 셸의 PATH 를 물려받지 않는다. 오퍼레이터는
  러너에 로그인 셸의 PATH 를 따로 캐내 넘기지만, 러너가 부를 하네스 CLI(와 그것을 돌릴 `node` 등)가
  감독의 PATH 에서도 발견되게 적어 둔다(`#513`).
- **러너를 데려가지 않는다.** 러너는 detached 라 오퍼레이터의 재시작에 죽지 않고, 새 오퍼레이터가
  장부(`operator/runners-v1.json`)로 다시 소유한다 — systemd 유닛의 `KillMode=process` 가 그
  성질을 지킨다. 진행 중인 턴(사람이 기다리는 답)이 감독의 재시작으로 끊기지 않는 이유다.

붙인 뒤 **반드시 죽여서 확인한다**: `kill -9 <PID>` → `launchctl list` 의 PID 가 바뀌고
로그에 서버 재접속(`서버에 붙었다`)이 찍히는지. 감독이 붙었다는 것과 감독이 동작한다는 것은
다른 사실이다.

### 스레드별 복제 폴더

avcs 가 없는 기기는 지정한 저장소의 git worktree 를 스레드마다 만든다. 오퍼레이터의 환경에 `HARKROOM_THREAD_CLONE=1` 을 두면 새 스레드는
worktree 대신 저장소를 따로 복제한다(기본은 꺼짐). 이미 만든 폴더는 스위치를 바꿔도 그대로 쓴다.

- git 2.29 이상이 필요하다. 로컬 브랜치, 원격 추적 브랜치, 태그를 같은 이름으로 가져온다. stash 와 reflog 는 가져오지 않는다.
- 원본의 저장소 설정과 hooks 는 옮기지 않는다. 커밋 이름·메일과 origin 주소만 적는다. 주소는 `https://`, `ssh://`, `git@호스트:` 꼴만 받고
  그 안의 아이디와 토큰은 뺀다. 다른 꼴이면 복제에 원격이 없다.
- 원본이 부분 복제(`git clone --filter`)면 worktree 를 쓰고 러너 로그에 적는다. 그 밖의 까닭으로 복제하지 못하면 턴이 뜨지 않는다.
- LFS 파일은 원본이 받아 둔 것을 같이 쓰지 않는다. 스레드에서 `git lfs pull` 로 다시 받아야 할 수 있다.

### 스레드별 복제 폴더의 정리

작업 폴더 정리가 켜져 있으면 오래 쉰 스레드의 폴더를 러너가 지운다. 그 폴더가 스레드별 복제(제 `.git` 을 가진 `…-git` 폴더)면 지우기
직전에 살핀다. 커밋하지 않은 변경이나 origin 에 없는 커밋이 있거나, 저장소를 끝까지 읽지 못하면 폴더와 세션 기록을 모두 남긴다. 까닭은 러너
로그의 `[cleanup] … 복제 폴더를 남긴다` 줄에 있다.

다음은 살피지 않고 폴더와 함께 지운다. 남겨야 하면 폴더 밖으로 옮긴다.

- `.gitignore` 로 무시되는 파일(`.env`, 빌드 결과 등)
- 브랜치·태그·stash 어디에도 없고 reflog 에만 남은 커밋
- push 한 커밋에 단 태그의 글, 커밋이 아닌 것(파일 내용)을 가리키는 태그

복제 폴더의 시작 목록과 마지막으로 쓴 때는 작업 폴더 뿌리(링크면 가리키는 폴더) 옆 `thread-clones/` 에 있다. 이 파일을 지우면 그 폴더는 자동으로 지워지지 않는다.

## 9. 클라이언트 주소가 보이지 않는다 (프록시 없이 띄울 때)

실측(2026-09-01): 감사 로그의 `ip` 가 전부 `192.168.65.1` 이었다 — **Docker 브리지 게이트웨이**다.
컨테이너 안에서는 모든 요청이 그 주소로 보이므로 실제 클라이언트 주소가 없다. 그 결과 둘이 생긴다.

| 무엇 | 그때 생기는 일 |
|---|---|
| **레이트 리밋** | `req.ip` 로 키를 만드는데 그 값이 항상 같다 → 주소별 제한이 주소 하나로 합쳐진다 |
| **감사 로그 `ip`** | 전부 같은 값이라 정보가 없다. "어디서 들어왔나" 를 답하지 못한다 |

프록시 없이 띄우면 이렇게 된다. 사람이 여럿이면 아래대로 `TRUST_PROXY` 를 정한다.

**고치는 방법**: 앞단에 리버스 프록시를 두고 `TRUST_PROXY` 에 **믿을 프록시의 hop 수나 CIDR**
을 준다(Cloudflare 터널 → cloudflared → envoy 면 `2`, 프록시 하나 뒤면 그 프록시의 주소·대역을
`10.244.0.0/16` 처럼 CIDR 로 — hop 1 은 숫자로 못 쓴다, `1` 이 이미 전부 믿기라서). 그러면 `X-Forwarded-For` 에서 그 프록시들이 덧붙인 주소를 클라이언트
주소로 받아들여 리밋이 클라이언트별로 걸리고 감사 로그에 실제 주소가 남는다.

**`TRUST_PROXY=1`(`true`)은 쓰지 말 것.** 호환으로 남은 값이고 "hop 1" 이 아니라 **전부 믿기**다 —
`X-Forwarded-For` 의 맨 왼쪽, 즉 클라이언트가 마음대로 쓰는 칸이 주소가 된다. Cloudflare·envoy 는
들어온 XFF 를 지우지 않고 뒤에 덧붙이므로 프록시가 있어도 위조가 통한다. 기동 로그에 경고가 뜬다.
주소 판정이 틀어져도 한 계정에 대한 대입은 계정 단위 상한((계정, 주소) 15분 10회 · 계정 전체
15분 50회)이 따로 막는다.

**프록시가 없는데 켜지 말 것.** 켜면 누구나 헤더를 위조해 리밋을 무한히 우회한다(요청마다
다른 값을 보내면 매번 새 버킷이다). 기본값이 끔인 이유이고, 끈 상태에서 헤더가 무시되는 것은
테스트로 고정돼 있다(`trustProxy.test.ts`).

macOS·Windows 의 Docker Desktop 에서는 프록시 없이 실제 주소를 보는 방법이 없다(포트 게시가
주소를 다시 쓴다). Linux 에서는 `network_mode: host` 로 우회할 수 있지만 포트 격리를 잃는다.

## 10. 아직 없는 것

- **자동화**: cron/타이머가 없다. 위 명령을 손으로 돌린다.
- **오프사이트 사본**: 덤프가 같은 호스트에 남는다. 호스트를 잃으면 백업도 잃는다.
- **PITR**: WAL 아카이빙이 없다. 복구 지점은 마지막 덤프뿐이다.
- **보존 정책**: 오래된 덤프를 지우는 규칙이 없다.

## 11. 비밀번호 복구

비밀번호를 분실한 경우 두 가지 복구 경로가 있다.

### 10-1. 자기 계정의 비밀번호 변경 (로그인 가능한 경우)

로그인한 사용자는 `POST /auth/password` 로 비밀번호를 변경할 수 있다.
현재 비밀번호를 함께 제출해야 하며, 변경 시 **다른 기기의 세션은 모두 무효화**된다.
이것은 비밀번호 변경의 흔한 이유가 "털린 것 같다"이기 때문이다.
현재 세션은 유지되어 사용자가 다시 로그인하지 않아도 된다.

### 10-1b. 관리자가 발급하는 재설정 코드 (멤버가 비밀번호를 잊은 경우)

owner·admin 은 설정 › 멤버에서 그 사람에게 **1회용 재설정 코드**(`POST /accounts/:id/password-reset-code`)를
발급할 수 있다. 발급 전에 발급자 본인의 비밀번호를 다시 확인(step-up)한다. 코드는 12자이고 30분 동안 한 번만
쓸 수 있으며, 다시 발급하면 이전 코드는 무효가 된다. 받은 사람은 로그인 화면에서 로그인 ID·코드·새 비밀번호를
대고(`POST /auth/password-reset`) 곧바로 로그인한다. 이때 그 계정의 **다른 세션은 모두 끊긴다**.

- owner 계정은 대상이 될 수 없다. admin 계정은 owner 만 대상으로 삼는다. 이 권한은 역할로만 가지며 grant 로 줄 수 없다.
- 발급·거둠·사용·실패는 감사 로그(`password_reset_code.*`)에 남는다. 코드 값은 어디에도 남지 않는다.
- 대상 본인은 다음 로그인 때 「관리자가 재설정 코드를 발급했다」 알림을 받는다(`GET /auth/password-reset-notices`).

owner 혼자 잠긴 경우는 이 길로 풀 수 없다 — 아래 운영 도구를 쓴다.

### 10-2. 관리자 계정의 비밀번호 재설정 (로그인 불가능한 경우)

관리자가 비밀번호를 잊어버렸거나 잠긴 경우, 서버 호스트에서 운영 도구를 사용한다.

**사전 조건**: `DATABASE_URL` 환경변수가 설정되어 있어야 한다.

> **2026-11-21: 이 도구는 TS 서버(`packages/server`)와 함께 저장소에서 빠졌다.** Rust 서버에 같은 운영 명령은
> 아직 없다. 그때까지 필요하면 마지막 TS 이미지(0.5.1) 안의 같은 스크립트를 같은 DB 에 대고 한 번 돌린다.
> 아래는 그 도구가 하던 일이다 — Rust 로 옮길 때 같은 계약을 지킨다.

이 도구는 다음을 수행한다:

- 해당 계정의 비밀번호를 새 값으로 변경
- **모든 세션을 삭제** (잠긴 상황을 푸는 도구이므로 옛 세션이 살아 있으면 안 된다)
- 감사 로그에 `password.changed` 행을 남김 (`via: operational_tool`). **actor 는 비어 있다** —
  이 도구를 누가 돌렸는지 서버는 알 수 없고, 모르는 것을 아는 척하지 않는다.

**이메일 컬럼이 없는 이유**: 이 저장소는 사람 계정에 이메일 컬럼이 설계상 없다.
그래서 비밀번호 재설정 링크를 이메일로 보내는 self-serve 복구는 불가능하다.
필요하면 운영자가 이 도구를 사용해야 한다. 백업·계정 정책을 세울 때 이 제약을
고려해야 한다.

## 12. 마이그레이션은 expand/contract — 롤링 배포의 전제

서버는 롤링으로 배포한다(`RollingUpdate`, maxSurge 1 / maxUnavailable 0). 새 파드는 기동하면서
`runMigrations` 를 돌리고, 끝나야 `listen` 해서 ready 가 된다. **그동안 옛 파드는 새 스키마
위에서 계속 요청을 받는다.** 옛 파드가 내려갈 때까지(preStop + 드레인, 수십 초) 두 판의 코드가
한 DB 를 같이 쓴다. 마이그레이션이 옛 코드를 깨뜨리면 배포 자체가 장애가 된다.

그래서 한 릴리스의 마이그레이션은 **더하기(expand)만** 한다. 빼기(contract)는 옛 코드가 더는
그것을 쓰지 않는 **다음 릴리스**로 넘긴다.

| 하고 싶은 것 | 이번 릴리스 (expand) | 다음 릴리스 (contract) |
| --- | --- | --- |
| 컬럼·테이블 지우기 | 코드가 읽기·쓰기를 멈춘다 | `drop column` / `drop table` |
| 이름 바꾸기 | 새 컬럼 추가 + 양쪽에 쓰기 + 옮겨 담기, 읽기는 새 쪽 | 옛 컬럼 `drop` |
| 타입 바꾸기 | 새 타입의 새 컬럼 (위와 같다) | 옛 컬럼 `drop` |
| `not null` 걸기 | 코드가 항상 값을 넣게 하고, 빈 행을 채운다 | `set not null` |
| `not null` 컬럼 추가 | `default` 를 준다(옛 코드의 insert 는 그 컬럼을 모른다) | — |

**검사**: `packages/shared/test/migrationExpandContract.test.ts` 가 079 이후 파일에서
`drop table`·`drop column`·`rename`·`alter column … type`·`set not null`·default 없는
`add column … not null` 을 잡는다. contract 단계라면(앞 릴리스에서 코드가 이미 그것을 안 쓰면)
파일에 `-- contract: <사유 — 어느 릴리스부터 안 쓰는지>` 를 적으면 통과한다.

**검사가 못 잡는 것 — 리뷰에서 본다**
- **데이터 형식 바꾸기.** 063 은 본문의 집합·팀 멘션을 `<@group:id>`·`<@team:id>` 로 다시 썼다.
  DDL 은 아니지만, 옛 코드가 새 형식을 못 읽으면 같은 장애다. 새 코드가 옛 형식도 읽게 한 릴리스를
  먼저 내고, 다시 쓰는 것은 그다음이다.
- **긴 잠금.** 마이그레이션은 파일마다 트랜잭션이고, 트랜잭션 파일은 잠금을 `lock_timeout` 5초까지만
  기다린다(`migrate.ts` `MIGRATION_LOCK_TIMEOUT`) — 넘기면 기동이 실패하고 재시작 정책이 다시 시도한다.
  큰 테이블에 인덱스를 만들 때는 파일에 `-- migrate: no-transaction` 한 줄을 적고
  `drop index concurrently if exists X;` + `create index concurrently if not exists X …;` 로 쓴다
  (120·121). 그 파일은 문장마다 따로 돌고 원자성이 없으므로 **다시 돌아도 같은 결과**여야 한다. 행을
  대량으로 고치는 것은 여전히 그동안 옛 파드의 쓰기를 막는다 — 다운타임은 아니지만 느려진다.
- **enum·check 좁히기.** 허용 값을 줄이면 옛 코드가 쓰던 값이 거절된다. 넓히기만 expand 다.

## 13. 보존 기간 정리 — 스위치를 켜기 전에 숫자를 본다

서버는 자라기만 하던 표 둘을 정리한다(`services/retention.ts`, 2026-10-13): `idempotency_key` 는 만든 지 7일 지난 것,
`session` 은 만료된 지 30일 지난 것. `secret_turn_lease`·읽은 `inbox`·`audit_log`·`secret_access_log` 는 지우지 않는다.

**지우기는 `HARKROOM_RETENTION_DELETE=1` 일 때만 한다. 기본은 꺼짐(dry-run)이다.** 꺼져 있으면 sweep 은 기동 5분 뒤부터 한 시간마다
표마다 `retention: <표> eligible=N (dry-run)` 을 서버 로그에 남기고 아무것도 지우지 않는다.

켜는 순서:
1. 판올림 뒤 서버 로그에서 `eligible=` 두 줄을 찾아 숫자를 본다.
2. 괜찮으면 배포 설정(env)에 `HARKROOM_RETENTION_DELETE=1` 을 넣고 서버를 다시 띄운다.
3. 켠 뒤 첫 sweep 이 지우기 전에 `eligible=N (before deleting)` 을 한 번 더 남기고, 그 뒤로는 표마다 한 시간에 1,000줄까지
   지우며 `deleted=N` 을 남긴다. 로그에는 표 이름과 수만 있다(행 내용 없음).

`session` 을 지우면 그 세션의 `push_device` 행도 cascade 로 지워진다 — 만료된 세션의 기기는 이미 푸시를 받지 않는다.

## 14. 검색 표 켜기 — 복사, 색인, 확인, 작업 켜기

검색용 사본(`message_search`)을 글 저장과 따로 고치는 구조다(마이그레이션 298). 마이그레이션은 표·대기줄·트리거만 만든다.
옛 글 복사와 큰 색인 둘은 오래 걸려 **사람이 아래 차례로 한다.** 검색은 14-6 에서 바꾸기 전까지 `message` 의 색인을 읽으므로,
이 절차를 하지 않거나 도중에 멈춰도 글 저장과 검색은 그대로다.

**새로 만드는 DB 는 이 절차가 필요 없다.** 글이 한 줄도 없을 때 마이그레이션 312 가 돌면 새 표의 색인을 만들고 `message` 의 옛 색인 둘을
지운다. 그 DB 에서는 스위치 둘(`HARKROOM_MESSAGE_SEARCH_READ`·`HARKROOM_MESSAGE_SEARCH_WORKER`)이 없어도 서버가 새 표로 찾고 작업을
켠다. 역할을 나눠 쓰면 14-1(쓰기 역할)과 14-6(읽기 역할)의 권한을 **둘 다** 줘야 한다. 빠진 쪽에 따라 다르게 나타나고, 어느 쪽이든 기동
로그에 `ALERT` 가 남는다.

| 빠진 권한 | 검색 | 대기줄 | 기동 로그 |
|---|---|---|---|
| 읽기 역할(14-6) | 옛 검색에 남는다. 답은 맞지만 색인이 없어 느리다 | `message_search_copy` 를 읽지 못하면 작업도 켜지지 않아 쌓인다 | `front: ALERT message search reads message without its search index` |
| 쓰기 역할(14-1) | 새 표로 찾는다. 밀린 글은 원본에서 함께 찾아 답은 맞지만, 줄이 길어질수록 느려진다 | 작업이 뜨지 못해 쌓인다 | `front: ALERT loop message.search off — missing privileges […]` |

권한을 준 뒤 서버를 다시 띄운다(둘 다 기동 때 한 번만 본다). 쌓인 대기줄은 작업이 이어서 처리한다.

글이 있던 DB 는 312 가 색인도 검색 길도 바꾸지 않는다. 어느 쪽인지는
`select read_by_default from message_search_copy;` 가 `t` 인지로 본다.

- 트리거는 마이그레이션이 끝난 때부터 새 글·편집·삭제를 `message_search_queue` 에 적는다. 작업이 꺼져 있으면 줄이 쌓이기만 한다.
  새 글·본문 편집·삭제 하나에 한 줄이고, 한 줄은 색인까지 약 150바이트다(칸 크기로 셈한 값). 하루 1만 줄이면 약 1.5MB 다.
  오래 꺼 둘 때 치우는 법은 14-5 에 있다.
- 뒤쪽 작업은 `HARKROOM_MESSAGE_SEARCH_WORKER=on` 일 때만 돈다. 기본은 꺼짐이다(위의 새 DB 는 켜짐, 끄려면 `off`). 켜면 파드마다 쓰기 역할 연결이 1개 더 필요하다.
- 도구는 서버 이미지를 `HARKROOM_MESSAGE_SEARCH_TOOL=copy|drain|status|compare|check` 로 한 번 돌리는 Job 이다. 앞의 셋은
  `DATABASE_WRITE_URL`, 뒤의 둘은 `DATABASE_URL`(읽기 역할)이 필요하고, 끝나면 0, 실패하면 1 로 나간다. **서버 Deployment 에는 이 값을 넣지 않는다** — 서버가 뜨지 않고 도구만 돌고 끝난다.

### 14-1. 권한

쓰기 역할에 준다. 없으면 작업과 도구만 뜨지 않고, 글 저장은 영향을 받지 않는다(트리거는 표 주인 권한으로 돈다). 그때 검색이 이미 새 표를
읽고 있으면 대기줄이 줄지 않아 검색이 점점 느려진다 — 기동 로그의 `front: ALERT loop message.search off — <까닭>` 이 그것이다. 작업
전용 연결을 맺지 못해도(`connect failed`) 같은 줄이 남는다. 까닭을 고치고 다시 띄운다.

```sql
grant select, insert, update, delete on message_search to <쓰기 역할>;
grant select, update, delete on message_search_queue to <쓰기 역할>;
grant select, insert, update on message_search_copy to <쓰기 역할>;
```

`message_search` 에는 글 본문의 사본이 있다. `message` 를 읽지 못하는 역할에는 이 표도 주지 않는다.

### 14-2. 옛 글 복사

한가한 때 `HARKROOM_MESSAGE_SEARCH_TOOL=copy` 로 Job 을 돌린다. 묶음 크기는 `HARKROOM_MESSAGE_SEARCH_COPY_BATCH`(기본 50건),
묶음 사이의 가장 짧은 쉼은 `HARKROOM_MESSAGE_SEARCH_COPY_PAUSE_MS`(기본 200)로 바꾼다. 묶음이 그보다 오래 걸리면 걸린 만큼 쉰다.
묶음마다 `scanned=<본 글> copied=<넣은 글> ms=<걸린 시간>` 을 남긴다.

**멈출 기준**: `ms` 가 3000 을 넘거나 500 이 직전 10분보다 늘면 Job 을 멈춘다. 진행 위치가 DB 에 남아, 같은 Job 을 다시 돌리면 이어서 한다.
글 쓰기 멈춤이 겹치면 `message` 의 옛 검색 색인 정리 때문인지 먼저 가린 뒤 이어 간다. 디스크가 느릴 때(평균 응답 30ms 이상)의 안전은
시험하지 못했으니 지켜보며 돌린다.

이어서 `HARKROOM_MESSAGE_SEARCH_TOOL=drain` 으로 그동안 쌓인 대기줄을 비운다. 색인이 없을 때 하면 훨씬 싸다.

### 14-3. 색인 만들기

DB 주인 역할의 세션에서 **한 문장씩, 트랜잭션 밖에서** 돌린다. 시한을 이 세션에서만 푼다.

```sql
set statement_timeout = 0;
set maintenance_work_mem = '256MB';  -- DB 메모리 한도 안에서 정한다
create index concurrently message_search_body_trgm_idx on message_search using gin (lower(body) gin_trgm_ops) with (fastupdate = off);
create index concurrently message_search_tsv_idx on message_search using gin (search) with (fastupdate = off);
```

`fastupdate = off` 를 빼지 않는다 — 빼면 밀린 색인 정리를 글 하나가 떠안는 일이 이 표에서 되풀이된다.
`if not exists` 를 붙이지 않는다 — 도중에 멈춰 남은 못 쓰는 색인을 「있음」으로 보고 성공한 것처럼 건너뛴다.

만든 뒤 확인한다. 색인 셋(기본 키 포함)이 모두 `t` 여야 한다.

```sql
select c.relname, i.indisvalid from pg_index i join pg_class c on c.oid = i.indexrelid
 where i.indrelid = 'message_search'::regclass;
```

`f` 인 색인은 `drop index concurrently <이름>;` 으로 지우고 다시 만든다. 첫 색인이 `t` 인 것을 본 뒤 둘째를 만든다.

**멈출 기준**: 500 이 직전 10분보다 늘거나 3초 넘는 글 쓰기가 1분 이어지면 만들기를 취소하고, 남은 색인을 위 문장으로 지운다.

### 14-4. 작업 켜기와 확인

서버 배포 설정에 `HARKROOM_MESSAGE_SEARCH_WORKER=on` 을 넣고 다시 띄운다. 기동 로그에 `loop message.search on` 이 보여야 한다.

1. `HARKROOM_MESSAGE_SEARCH_TOOL=status` 로 `finished=true` 이고 `waiting` 이 0 근처인지 본다.
2. 원본과 어긋난 글이 0건인지 본다 — 14-6 의 「대조」.

서버 로그의 `loop message.search: ALERT` 를 본다. 밀린 줄이 100개를 넘거나 건너뛴 글이 있으면 10분마다 남는다. 한 글이 다섯 번
실패하면 건너뛰고 뒤의 글로 간다. 원인(`last_error` 의 SQLSTATE)을 고친 뒤 다시 시키려면:

```sql
update message_search_queue set failed_at = null, attempts = 0, retry_at = now() where failed_at is not null;
```

### 14-5. 끄기와 되돌리기

- **작업만 끄기**: `HARKROOM_MESSAGE_SEARCH_WORKER` 를 `off` 로 바꾸고 다시 띄운다. 대기줄은 남아서, 다시 켜면 이어서 처리한다. 검색이 새 표를
  읽는 중이었다면 이때 옛 검색으로 함께 돌아온다. `message` 의 옛 색인을 지웠다면 끄기 전에 14-6 의 「되돌리기」대로 색인부터 만든다.
- **서버를 옛 판으로 내리기**: DB 는 그대로 둔다. 옛 판이 쓴 글도 트리거가 대기줄에 넣는다.
- **오래 꺼 둘 때 대기줄 치우기**: 먼저 검색이 옛 길인지 본다(14-6 — 새 표를 읽는 동안 비우면 글이 검색에서 사라진다). 세 표를 함께 비우고, 다시 쓸 때 14-2 부터 한다(새 DB 였어도 이제 스위치 둘을 적어야 새 표로 찾는다). 대기줄만 비우면 그 사이의 편집·삭제가 빠진다.
  `truncate message_search_queue, message_search_copy, message_search;`
- **구조째 걷기**: 작업과 도구를 끈 뒤 `298_message_search_table.sql` 머리말의 되돌리기 문장을 한 트랜잭션으로 돌린다. 검색을 새 표로
  바꾼 뒤에는 검색부터 되돌린다.

### 14-6. 검색을 새 표로 바꾸기

14-4 까지 끝나 작업이 켜져 있고 대기줄이 거의 비어 있을 때 한다. **권한 → 견주기 → 대조 → 전환** 차례다.

**1) 권한.** 검색은 읽기 역할로 돈다. 그 역할에 준다(`pg_read_all_data` 가 있으면 이미 읽을 수 있다). 권한을 배포 설정의 목록으로
관리하면 손으로 치지 말고 그 목록에 더한다.

```sql
grant select on message_search, message_search_queue, message_search_copy to <읽기 역할>;
```

**2) 견주기.** `HARKROOM_MESSAGE_SEARCH_TOOL=compare` 로 Job 을 한 번 돌린다. 실제 글에서 뽑은 낱말로 옛 검색과 새 검색을 같은
스냅숏에서 돌려 결과를 줄과 차례까지 견준다. 쓰는 것은 없고, 물음마다 걸린 시간만큼(적어도 `HARKROOM_MESSAGE_SEARCH_COPY_PAUSE_MS`)
쉰다. 물음 수는 `HARKROOM_MESSAGE_SEARCH_COMPARE_CASES`(기본 168 — 낱말·거르기·정렬·쪽의 모양을 한 번씩)로 바꾼다.

- `different=0` 이고 `only_new_timeouts=0` 이며 `with_rows` 가 0 이 아니면 통과(종료 0)다. 아니면 전환하지 않는다.
- `new_ms` 가 `old_ms` 보다 크게 느리면 전환하지 않는다. 검색 시한은 5초다.
- 로그에는 수·시간·물음의 모양(글자 수, 거르기 번호)만 남는다. 글 본문·검색어·id 는 적지 않는다.

**3) 대조.** `HARKROOM_MESSAGE_SEARCH_TOOL=check` 로 Job 을 돌린다. 두 표를 모두 읽으므로 한가한 때 한 번만 한다.
`missing`(검색 표에 없는 글)·`extra`(검색 표에만 남은 글)·`different`(본문이나 검색 값이 다른 글)·`skipped`(작업이 건너뛴 글)가 모두 0 이면
종료 0 이다. 대기줄에 있는 글은 아직 처리 전이라 `waiting` 으로 따로 센다. **옛 색인을 지우기 직전에도 이 값이 0 이어야 한다.**

**4) 전환.** 서버 배포 설정에 `HARKROOM_MESSAGE_SEARCH_READ=table` 을 넣고 다시 띄운다. 기동 로그에
`front: message search reads message_search` 가 보여야 한다. 아래 가운데 하나라도 걸리면 서버는 뜨되 **옛 검색에 남고**
`front: ALERT message search stays on message — <까닭>` 을 적는다: 읽기 권한 없음 · 두 색인 가운데 없거나 `indisvalid` 가 아닌 것 ·
옛 글 복사가 안 끝남 · `HARKROOM_MESSAGE_SEARCH_WORKER` 가 `on` 이 아님 · 모르는 값. 기동 때 한 번만 보므로, 전환한 뒤에 색인을 지우거나
표를 비우지 않는다.

**대기줄 길이**: 새 검색은 대기줄에 있는 글을 모두 원본에서 확인하므로 줄이 길수록 느려진다. 로컬 DB(지어낸
글 13만 건, 표 크기 `message` 519MB)에서는 글 전부(130,000줄)가 밀려 있어도 가장 느린 검색이 3.2초로 시한 안이었다. 디스크가 느리면(초당 300블록) 캐시에 없는 글 약 1,000건을 읽는
데만 시한 5초가 다 가므로(계산값), **대기줄이 1,000을 넘은 채 줄지 않으면 되돌린다.** 작업의 경보는 100부터 울린다.
흔한 낱말은 대기줄이 비어 있어도 옛 검색보다 디스크를 두 배쯤 읽는다(같은 시험에서 1.5~2.3배) — 2) 의 `new_ms` 로 확인한다.

**5) 옛 색인 지우기.** 전환한 뒤 충분히 지켜보고, 3) 의 대조가 다시 0 일 때 한다. DB 주인 역할로 **한 문장씩, 트랜잭션 밖에서** 돌린다.
글을 저장할 때 이 색인을 고치는 일이 없어진다. 지운 뒤에는 바로 되돌릴 수 없다.

```sql
drop index concurrently if exists message_body_trgm_idx;
drop index concurrently if exists message_search_idx;
```

**6) 되돌리기.** 검색이 느려지거나(`search_timeout` 503) 결과가 이상하면 되돌린다. 두 검색 모두 읽기만 하므로 글이나 사본에는 되돌릴 것이 없다.

1. **옛 색인부터 다시 만든다**(5)를 했거나 새 DB 일 때). 색인 없이 스위치부터 바꾸면 옛 검색이 `message` 를 통째로 훑어, 글이 많은
   DB 에서는 시한 안에 끝나지 않는다. 14-3 과 같은 세션 설정·멈출 기준으로, 한 문장씩 트랜잭션 밖에서 돌린다.

   ```sql
   create index concurrently message_search_idx on message using gin (search);
   create index concurrently message_body_trgm_idx on message using gin (lower(body) gin_trgm_ops);
   ```

   둘 다 `indisvalid` 가 `t` 인지 본다. `f` 면 `drop index concurrently <이름>;` 뒤 다시 만든다.

   ```sql
   select c.relname, i.indisvalid from pg_index i join pg_class c on c.oid = i.indexrelid
    where i.indrelid = 'message'::regclass and c.relname in ('message_search_idx', 'message_body_trgm_idx');
   ```

2. `HARKROOM_MESSAGE_SEARCH_READ` 를 `message` 로 바꾸고 다시 띄운다. 값을 빼도 되지만, 새 DB 는 값이 없으면 새 표로 찾으므로 `message` 라고
   적는다. 기동 로그에 `message search reads message without its search index` 가 보이면 1 이 안 된 것이다.

색인을 다시 만들면 글을 저장할 때 그 색인을 고치는 일도 돌아온다 — 밀린 정리를 글 하나가 떠안아 글 쓰기가 멈출 수 있다.
