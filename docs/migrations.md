# 마이그레이션 쓰기 — 잠금을 짧게, 큰 이관은 떼어서

마이그레이션 한 파일이 서버 전체의 쓰기를 오래 막을 수 있다. 이 글은 그것을 피하는 규칙이다. 롤링 배포에서
옛 코드를 깨지 않는 규칙(expand/contract)은 [`operations.md` 12절](operations.md#12-마이그레이션은-expandcontract--롤링-배포의-전제)에
있고, 여기서는 **잠금과 시간**을 다룬다. 어긋나면 코드(`crates/harkroom-server/src/migrate.rs`)가 정본이다.

## 1. 실행기가 하는 일 (지금 코드 기준)

| 무엇 | 동작 |
|---|---|
| 켜기 | `HARKROOM_RUST_MIGRATE=1`(돌리고 서버로 뜸) 또는 `only`(돌리고 끝남 — 마이그레이션 Job 용). DDL 역할 주소 `DATABASE_MIGRATE_URL` 이 필요하다 |
| 차례 | `crates/harkroom-server/migrations/*.sql` 을 **파일 이름 오름차순**으로. `schema_migrations(name)` 에 적힌 이름은 건너뛴다 |
| 동시 실행 | 세션 advisory 잠금(키 `0x6d726d72`)을 250ms 마다 `pg_try_advisory_lock` 으로 두드린다. 다른 실행기가 쥐고 있으면 30초마다 기다린다는 줄을 남긴다 |
| 트랜잭션 파일(기본) | `begin` → `set local lock_timeout = '5s'` → 파일 본문 통째로 → 기록 → `commit`. 실패하면 통째로 롤백되고 기록하지 않는다 |
| `-- migrate: no-transaction` 표지가 있는 파일 | 줄 끝 `;` 에서 문장을 나눠 하나씩 트랜잭션 밖에서 보내고 끝에 기록한다. 원자성이 없다 — **다시 돌아도 같은 결과**여야 한다(`if not exists`·`if exists`). 이 파일에는 lock_timeout 이 걸리지 않는다 |
| statement_timeout | 이 세션에서 0(끊지 않음)으로 둔다 |
| 로그 | 잠금 대기 줄과 끝의 적용 개수뿐이다. 파일마다의 시작·끝은 남지 않는다 |

> 실행기 개선(파일마다 시작·끝·경과 로그, 모든 파일에 statement timeout 기본값과 머리줄로 늘리기, 잠금 실패 재시도,
> 취소된 시도 뒤 스스로 다시 돌지 않기)은 따로 진행 중이다. 그 PR 이 들어오면 이 표를 고친다.

**알아 둘 것** — `lock_timeout` 은 잠금을 **얻을 때까지** 기다리는 시간만 끊는다. 잠금을 곧바로 얻은 뒤 그 트랜잭션이
몇 시간 돌면, 그동안 쥔 잠금은 커밋까지 풀리지 않고 아무것도 끊지 않는다. 파일 하나의 **전체 길이**를 짧게 두는 것이
이 글의 요지다.

## 2. 원칙

1. **스키마 마이그레이션은 확장만 한다.** null 을 허용하는 칼럼·새 표·새 함수. 큰 표의 행을 고치는 일은 넣지 않는다.
2. **큰 데이터 이관은 마이그레이션에서 뗀다.** 수천 줄씩 끊은 배치로, 배치마다 커밋하고, 배치 사이를 쉰다. 커서
   (어디까지 했나)를 남겨 중간에 멈춰도 이어 갈 수 있게 한다. 한 트랜잭션으로 수만 줄을 고치면 그 줄들의 잠금과 그 줄이
   건드리는 다른 표(트리거·집계 표)의 잠금이 커밋까지 쥐여, 그 사이 들어오는 쓰기가 줄줄이 기다린다.
3. **막는 잠금을 쥐는 문장은 짧은 트랜잭션에 혼자 둔다.** 같은 파일에 긴 일과 섞지 않는다.
4. **실측한다.** 「몇 초면 된다」는 어림은 근거가 되지 못한다. 운영과 같은 줄 수·같은 인덱스를 가진 DB 에서 잰 시간을 적는다.

## 3. 패턴

### 큰 표를 가리키는 FK — `not valid` 로 만들고 따로 검증

```sql
-- 파일 N: 제약만 더한다(기존 행은 훑지 않는다). 짧게 끝난다.
alter table child
  add constraint child_parent_fk foreign key (parent_id) references parent(id) not valid;

-- 파일 N+1: 기존 행 검증. SHARE UPDATE EXCLUSIVE 라 parent·child 의 읽기·쓰기를 막지 않는다.
alter table child validate constraint child_parent_fk;
```

`create table … (x references big(id))` 처럼 FK 를 바로 만들면 가리키는 큰 표에 SHARE ROW EXCLUSIVE 잠금이 걸린다.
그 트랜잭션이 끝날 때까지 큰 표의 INSERT·UPDATE·DELETE 가 기다린다. 같은 파일에 긴 일이 있으면 그만큼 쓰기가 멈춘다.
이관 기록 표처럼 정합성을 FK 로 지킬 까닭이 적은 표는 FK 없이 두어도 된다.

### NOT NULL — 검사 제약을 거쳐서

```sql
-- 파일 N
alter table t add constraint t_x_not_null check (x is not null) not valid;
-- 파일 N+1 (쓰기를 막지 않고 훑는다)
alter table t validate constraint t_x_not_null;
-- 파일 N+2 (검증된 check 가 있으면 PostgreSQL 12+ 는 표를 다시 훑지 않는다)
alter table t alter column x set not null;
alter table t drop constraint t_x_not_null;
```

`set not null` 을 바로 쓰면 ACCESS EXCLUSIVE(읽기까지 막음) 아래 표를 한 번 다 훑는다. 줄이 적으면 짧지만, 큰 표에서는
그 시간만큼 모든 읽기·쓰기가 선다. 이 절차를 따라도 `set not null` 은 contract 단계다 — `operations.md` 12절의 표지를 적는다.

### 인덱스 — `concurrently` + no-transaction 표지

```sql
-- migrate: no-transaction
drop index concurrently if exists t_x_idx;
create index concurrently if not exists t_x_idx on t (x);
```

- 중간에 실패하면 INVALID 인덱스가 남는다. 다 만든 뒤 확인한다:
  `select c.relname, i.indisvalid from pg_index i join pg_class c on c.oid = i.indexrelid where c.relname = 't_x_idx';`
- 앞의 `drop … if exists` 가 다시 돌 때 INVALID 인덱스를 치운다.
- `concurrently` 없는 `create index` 는 표의 쓰기를 인덱스가 다 만들어질 때까지 막는다.

### GIN 인덱스·생성 칼럼이 있는 표

`message` 는 `search`(본문에서 만드는 `generated … stored` 칼럼)를 가진다. GIN 인덱스 두 개(`message_search_idx`·
`message_body_trgm_idx`)는 옛 검색으로 찾는 DB 에만 있다(새 DB 는 312 가 지우고, 옮긴 DB 는 `operations.md` 14-6 에서 지운다). 이런 표의 줄을 고치면:

- 줄마다 GIN 항목을 다시 쓸 수 있고, HOT 갱신(인덱스를 건드리지 않는 갱신)이 잘 일어나지 않아 디스크 쓰기가 크게 늘어난다.
  같은 줄 수라도 GIN 이 없는 표보다 훨씬 느리다.
- **배치를 작게**(2천 줄 이하부터) 잡고, 배치마다 고친 줄 수와 경과를 로그로 남긴다.
- **생성 칼럼 식에 든 칼럼(`body`)은 이관에서 건드리지 않는다.** 건드리면 생성 칼럼을 다시 계산하고 GIN 도 다시 쓴다.
- GIN 을 내렸다가 이관 뒤 다시 만드는 길은 빠르지만 그동안 본문 검색이 멈추거나 느려진다. 마이그레이션이나 자동 작업에
  넣지 않고, **운영자 확인을 받은 손 절차**로만 한다. 다시 만들 때는 `create index concurrently` 와 `indisvalid` 확인을 쓴다.

## 4. 잠금 표

| 문장 | 잠금 | 막는 것 |
|---|---|---|
| `alter table … add column x t`(default 없음·상수 default) | ACCESS EXCLUSIVE, 카탈로그만 고침 | 아주 짧다 — 앞선 긴 트랜잭션이 있으면 그 뒤에 서서 뒤의 모든 문장을 줄 세운다(그래서 lock_timeout) |
| `alter table … alter column x set not null` | ACCESS EXCLUSIVE + 표 훑기 | 그 표의 읽기·쓰기 전부, 훑는 동안 |
| `alter table … add constraint … check (…)`(바로) | ACCESS EXCLUSIVE + 표 훑기 | 그 표의 읽기·쓰기 전부 |
| `… check (…) not valid` / `… foreign key … not valid` | 짧은 잠금, 훑지 않음 | 거의 없음 |
| `alter table … validate constraint` | SHARE UPDATE EXCLUSIVE | 다른 DDL·VACUUM 만. 읽기·쓰기는 지나간다 |
| FK 만들기(`references`, 바로) | 가리키는 표에 SHARE ROW EXCLUSIVE + 훑기 | 가리키는 표의 쓰기, **트랜잭션 끝까지** |
| `create index`(concurrently 없음) | SHARE | 그 표의 쓰기, 다 만들 때까지 |
| `create index concurrently` | SHARE UPDATE EXCLUSIVE | 읽기·쓰기는 지나간다(트랜잭션 안에서는 못 쓴다 → no-transaction 표지) |
| `update` / `delete` 큰 범위 | 고친 줄의 줄 잠금 + 트리거가 고치는 다른 표의 줄 잠금 | 같은 줄·같은 집계 줄에 쓰는 요청, **트랜잭션 끝까지** |

## 5. 머지 전 확인

데이터를 고치거나 위 표의 막는 잠금을 쥐는 마이그레이션은 PR 본문에 다음을 적고 사람 확인을 받는다.

- [ ] 대상 표와 운영에서의 줄 수(가장 큰 배포 기준)
- [ ] 같은 크기 DB 에서 **잰** 시간(어림이 아니라). 인덱스·트리거·생성 칼럼이 운영과 같은지
- [ ] 트랜잭션 크기 — 한 번에 몇 줄인가. 배치로 나눴는가
- [ ] 쥐는 잠금과 그동안 막히는 것(위 표)
- [ ] 진행 시각 — 한가한 때인가, 미리 알렸는가
- [ ] 되돌리기 — 중간에 멈추면 어떤 상태가 남고, 다시 돌리면 같은 결과인가

## 6. 취소·재시도의 함정

- **Job 재시도가 같은 마이그레이션을 다시 시작한다.** 오래 도는 마이그레이션 쿼리를 취소하면 실행기가 실패로 끝나고,
  배포의 Job 재시도 정책이 새 파드에서 같은 파일을 처음부터 다시 돌린다. 취소하기 전에 Job 재시도를 멈추거나,
  재시도가 다시 같은 잠금을 쥔다는 것을 알고 한다.
- **Job·파드가 죽어도 PostgreSQL 세션은 남을 수 있다.** 서버 쪽 백엔드는 클라이언트가 사라진 것을 바로 알지 못한다.
  배포를 되돌렸다고 끝난 것이 아니다 — DB 에서 직접 본다:

  ```sql
  select pid, state, wait_event_type, wait_event, now() - xact_start as xact_age,
         pg_blocking_pids(pid) as blocked_by, left(query, 80)
  from pg_stat_activity
  where datname = current_database() and state <> 'idle'
  order by xact_start;
  ```

  남은 마이그레이션 세션은 `select pg_cancel_backend(<pid>);`(지금 쿼리 취소)로, 안 되면 `pg_terminate_backend`(연결 끊기)로
  거둔다. 트랜잭션 파일이면 롤백되어 기록도 남지 않는다 — 다음 실행이 그 파일을 다시 돈다.
- **no-transaction 파일은 중간까지 반영된 채 멈출 수 있다.** 다시 돌아도 같은 결과가 되게 써 두었는지가 여기서 갈린다.
