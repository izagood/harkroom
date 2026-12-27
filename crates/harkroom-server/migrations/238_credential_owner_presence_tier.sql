-- X1 — 자격 줄을 기기에서 떼는 스키마(설계 최종판 harkroom://message/2974cf31-a1ec-4d62-8600-86c05c3a9fe2, D1·D4·D6).
-- contract: `drop table` 은 이 파일 안의 임시 표(x1_merge·x1_dup)뿐이다. 옛 코드가 쓰는 것을 빼는 것은 exec_credential_limit pkey(credential_id) 하나 — 롤링 사이 옛 파드의 `on conflict (credential_id)` 표지 쓰기(MARK_KEY_CAP·quota)가 실패하지만 운영 표지는 0줄(12-07 homelab 조회)이라 잃을 표지가 없다.
-- 이 판은 칸·표·옮기기만 한다. 고르기(RESOLVE·failover)는 여전히 `exec_credential.operator_id` 를 읽는다 — X3 이 presence 로 옮긴다.
--
-- 1) `exec_credential.owner_account_id` — 풀·기기 로그인 줄의 주인. **풀 정체 = (주인, 하네스, 풀 이름)** (security D4 막음 고침):
--    풀 이름은 기기가 hello 로 올리는 자유 라벨이라 (하네스, 이름)만으로 합치면 남의 구독으로 돈다.
--    - 채우기: 그 줄의 기기 주인. 줄을 넣는 길(옛 판 포함)이 주인을 안 적어도 트리거가 기기 주인으로 채운다.
--    - 같은 주인·하네스·이름의 풀 줄이 여러 기기에 있으면 **가장 먼저 만든 줄 하나로 합친다**(M2). 다른 주인은 절대 합치지 않는다(M1).
--      합칠 때 허용 줄·스레드 지정·임대·한도 표지는 같은 주인의 남는 줄로만 다시 건다(M6). 남는 줄의 `operator_id` 는 그 첫 기기다
--      — X3 전까지 옛 고르기는 그 기기에서만 그 풀을 고른다(합쳐진 다른 기기는 X3 의 presence 에서 다시 산다).
--    - 주인 없는 풀 줄(기기 주인 없음)은 합치지 않는다.
-- 2) 기기 로그인 줄 = `kind = 'local'` + `operator_id`(그 기기) + 주인. 옛 기기 없는 로컬 줄(워크스페이스 하나)은 그대로 둔다.
--    유일: 기기 없는 로컬 줄 하나, 기기 로그인 줄은 (주인, 하네스 목록, 기기)마다 하나.
-- 3) `credential_presence` — (자격, 기기) 「이 기기에 있음」. 세우는 조건: 기기 주인 = 자격 주인 ∧ 기기 안 폐기.
--    고르는 쪽(X3)이 고를 때마다 같은 조건을 다시 본다. `usable`·`capacity` 는 X2 hello 가 채운다(지금은 비움).
--    `capacity` 는 서버 상한(64) 안에서만 받는다 — 기기 보고를 그대로 믿지 않는다.
-- 4) `exec_credential_limit.operator_id` — 표지는 (자격, 기기) 단위다. `quota`·`auth` 는 기기 필수, `key_cap` 만 어디서나(null).
--    유일: (자격, 기기) — null 기기도 하나로 친다(nulls not distinct). reason 에 `auth`(키 401) 추가 — 적는 길은 뒤 판.
-- 5) `agent_exec_credential.tier` — 단계(D1). 같은 단계 안에서만 점수로 고르고, 다음 단계는 앞 단계가 모두 못 쓸 때만(X3).
--    - 기본값 100(맨 뒤): 이 칸을 모르는 옛 판이 판올림 중 넣은 줄이 1단계로 끼어들지 않는다.
--    - 옮기기(D6): 지금 순서(position, is_default desc, added_at, credential_id)대로 **줄마다 단계 하나**(1, 2, 3 …) — 지금
--      failover 와 같은 동작. 235 가 넣은 로컬 줄은 position 0 이라 1단계다. 채우는 것은 **모든 줄이 아직 100 인 에이전트**뿐이다.
-- 6) 허용 줄 중 넣은 사람 ≠ 풀 주인인 옛 줄(지금도 `allowed` 가 거짓이라 쓰이지 않던 줄)은 지우고 감사 줄을 남긴다(M5).
--
-- 다시 돌려도 같다(M7) — 합칠 것이 없으면 아무것도 바뀌지 않고, 채우기는 손대지 않은 목록만 본다.
-- 쓰기 역할 GRANT(없으면 X2·X3 이 그 기능만 켜지 않는다):
--   grant select, insert, update, delete on credential_presence to <쓰기 역할>;
--   grant select (owner_account_id) on exec_credential to <쓰기 역할>;
--   grant select (operator_id), insert (operator_id) on exec_credential_limit to <쓰기 역할>;
--   grant select (tier), update (tier) on agent_exec_credential to <쓰기 역할>;   -- 표 단위 UPDATE 가 이미 있으면 없어도 된다

-- 1) 주인 칸 + 채우기
alter table exec_credential
  add column if not exists owner_account_id uuid references account(id) on delete set null;

update exec_credential c
   set owner_account_id = o.owner_account_id
  from operator o
 where o.id = c.operator_id and c.owner_account_id is null and o.owner_account_id is not null;

create or replace function exec_credential_owner_fill() returns trigger
language plpgsql as $$
begin
  if new.owner_account_id is null and new.operator_id is not null then
    select o.owner_account_id into new.owner_account_id from operator o where o.id = new.operator_id;
  end if;
  return new;
end $$;

drop trigger if exists exec_credential_owner_fill on exec_credential;
create trigger exec_credential_owner_fill before insert on exec_credential
  for each row execute function exec_credential_owner_fill();

-- 3) 있음 표(합치기 전에 세워 옛 기기마다 줄을 남긴다)
create table if not exists credential_presence (
  credential_id uuid not null references exec_credential(id) on delete cascade,
  operator_id   uuid not null references operator(id) on delete cascade,
  usable        integer check (usable is null or usable between 0 and 64),
  capacity      integer check (capacity is null or capacity between 0 and 64),
  seen_at       timestamptz not null default now(),
  primary key (credential_id, operator_id)
);
create index if not exists credential_presence_operator_idx on credential_presence (operator_id);

insert into credential_presence (credential_id, operator_id)
select c.id, c.operator_id
  from exec_credential c
  join operator o on o.id = c.operator_id
 where c.kind in ('pool', 'local') and c.owner_account_id is not null
   and o.owner_account_id = c.owner_account_id and o.revoked_at is null
on conflict do nothing;

-- 4) 한도 표지 기기 칸(합치기에서 다시 걸 때 기기를 잃지 않도록 먼저)
alter table exec_credential_limit
  add column if not exists operator_id uuid references operator(id) on delete cascade;

update exec_credential_limit lm
   set operator_id = c.operator_id
  from exec_credential c
 where c.id = lm.credential_id and lm.operator_id is null and lm.reason <> 'key_cap'
   and c.operator_id is not null;

-- 기기를 알 수 없는 quota 표지(옛 줄)는 지운다 — 어디서나 막는 quota 표지는 두지 않는다. 표지는 하루 안에 풀린다.
delete from exec_credential_limit where reason <> 'key_cap' and operator_id is null;

alter table exec_credential_limit drop constraint if exists exec_credential_limit_pkey;
alter table exec_credential_limit drop constraint if exists exec_credential_limit_reason_check;
alter table exec_credential_limit
  add constraint exec_credential_limit_reason_check check (reason in ('quota', 'key_cap', 'auth'));
alter table exec_credential_limit drop constraint if exists exec_credential_limit_operator_check;
alter table exec_credential_limit
  add constraint exec_credential_limit_operator_check check (reason = 'key_cap' or operator_id is not null);
create unique index if not exists exec_credential_limit_uniq
  on exec_credential_limit (credential_id, operator_id) nulls not distinct;

-- 5) 단계 칸(합치기에서 남는 줄의 단계를 고를 수 있게 먼저)
alter table agent_exec_credential
  add column if not exists tier smallint not null default 100 check (tier between 1 and 100);

update agent_exec_credential a
   set tier = least(r.n, 99)::smallint
  from (select agent_id, credential_id,
               row_number() over (partition by agent_id
                                  order by position, is_default desc, added_at, credential_id) as n
          from agent_exec_credential) r
 where a.agent_id = r.agent_id and a.credential_id = r.credential_id
   and not exists (select 1 from agent_exec_credential z
                    where z.agent_id = a.agent_id and z.tier <> 100);

-- 2·1) 같은 주인 풀 합치기 (M2). 남는 줄 = 같은 (주인, 하네스, 이름) 중 가장 먼저 만든 줄.
drop table if exists x1_merge;
create temporary table x1_merge (old_id uuid primary key, keep_id uuid not null);
insert into x1_merge (old_id, keep_id)
select id, keep
  from (select c.id,
               first_value(c.id) over (partition by c.owner_account_id, c.pool_harness, c.pool_name
                                       order by c.created_at, c.id) as keep
          from exec_credential c
         where c.kind = 'pool' and c.owner_account_id is not null) t
 where id <> keep;

-- 있음 줄을 남는 줄로(같은 주인 기기만 — 세울 때 이미 걸렀다)
insert into credential_presence (credential_id, operator_id, usable, capacity, seen_at)
select m.keep_id, p.operator_id, p.usable, p.capacity, p.seen_at
  from credential_presence p join x1_merge m on m.old_id = p.credential_id
on conflict do nothing;

-- 허용 줄: 남는 줄에 이미 있으면 앞선 자리·단계·기본을 합치고, 없으면 옮긴다
drop table if exists x1_dup;
create temporary table x1_dup as
select o.agent_id, m.keep_id, min(o.position) as position, min(o.tier) as tier, bool_or(o.is_default) as is_default
  from agent_exec_credential o join x1_merge m on m.old_id = o.credential_id
 where exists (select 1 from agent_exec_credential k where k.agent_id = o.agent_id and k.credential_id = m.keep_id)
 group by o.agent_id, m.keep_id;
delete from agent_exec_credential o using x1_merge m, x1_dup d
 where o.credential_id = m.old_id and d.agent_id = o.agent_id and d.keep_id = m.keep_id;
update agent_exec_credential k
   set position = least(k.position, d.position),
       tier = least(k.tier, d.tier),
       is_default = k.is_default or d.is_default
  from x1_dup d
 where k.agent_id = d.agent_id and k.credential_id = d.keep_id;
drop table if exists x1_dup;
update agent_exec_credential o
   set credential_id = m.keep_id
  from x1_merge m
 where o.credential_id = m.old_id
   and not exists (select 1 from agent_exec_credential k
                    where k.agent_id = o.agent_id and k.credential_id = m.keep_id);
-- 스레드 지정·임대: 같은 주인 남는 줄로만
update thread_agent_credential t set credential_id = m.keep_id
  from x1_merge m where t.credential_id = m.old_id;
update secret_turn_lease l set credential_id = m.keep_id
  from x1_merge m where l.credential_id = m.old_id;
-- 한도 표지: 기기 칸이 있으니 (남는 줄, 그 기기)로. 겹치면 늦게 풀리는 쪽을 둔다
insert into exec_credential_limit (credential_id, operator_id, reason, until, noted_at)
select m.keep_id, lm.operator_id, lm.reason, lm.until, lm.noted_at
  from exec_credential_limit lm join x1_merge m on m.old_id = lm.credential_id
on conflict (credential_id, operator_id) do update
  set reason = case when exec_credential_limit.until > excluded.until then exec_credential_limit.reason else excluded.reason end,
      until = greatest(exec_credential_limit.until, excluded.until);
insert into audit_log (actor_id, action, target, detail)
select null, 'exec_credential.pool_merge', m.keep_id::text, jsonb_build_object('from', m.old_id)
  from x1_merge m;
delete from exec_credential c using x1_merge m where c.id = m.old_id;
drop table if exists x1_merge;

-- 기본 줄이 둘이 될 수 있었으면(합치기) 앞선 하나만 남긴다
update agent_exec_credential a set is_default = false
  from (select agent_id, credential_id,
               row_number() over (partition by agent_id order by tier, position, added_at, credential_id) as n
          from agent_exec_credential where is_default) d
 where a.agent_id = d.agent_id and a.credential_id = d.credential_id and d.n > 1;

-- 6) 넣은 사람 ≠ 풀 주인인 옛 허용 줄 (M5) — 감사 남기고 지운다
with gone as (
  delete from agent_exec_credential x
   using exec_credential c
   where c.id = x.credential_id and c.kind = 'pool'
     and c.owner_account_id is not null and x.added_by is distinct from c.owner_account_id
  returning x.agent_id, x.credential_id, x.added_by
)
insert into audit_log (actor_id, action, target, detail)
select null, 'exec_credential.allow_drop_foreign', g.agent_id::text,
       jsonb_build_object('credential', g.credential_id, 'addedBy', g.added_by)
  from gone g;

-- 정체 유일 조건·종류 조건
drop index if exists exec_credential_pool_uniq;
create unique index if not exists exec_credential_pool_owner_uniq
  on exec_credential (owner_account_id, pool_harness, pool_name) where kind = 'pool';
drop index if exists exec_credential_local_uniq;
create unique index if not exists exec_credential_local_uniq
  on exec_credential (kind) where kind = 'local' and operator_id is null;
create unique index if not exists exec_credential_login_uniq
  on exec_credential (owner_account_id, harnesses, operator_id) where kind = 'local' and operator_id is not null;

alter table exec_credential drop constraint if exists exec_credential_check;
alter table exec_credential drop constraint if exists exec_credential_shape_check;
alter table exec_credential add constraint exec_credential_shape_check check (
  (kind = 'key' and key_link_id is not null and cardinality(harnesses) >= 1
     and operator_id is null and pool_harness is null and pool_name is null)
  or (kind = 'pool' and pool_harness is not null and pool_name is not null
     and key_link_id is null and harnesses = array[pool_harness])
  or (kind = 'local' and key_link_id is null and pool_harness is null and pool_name is null
     and (operator_id is null or owner_account_id is not null))
);
