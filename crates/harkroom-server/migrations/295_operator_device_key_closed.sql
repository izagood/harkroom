-- 기기 키가 지워진 까닭 — 자동 등록이 폐기된 기기를 되살리지 않게 한다.
--
-- - `person`: 사람이 폐기했다. 이 `operator` 행으로는 다시 등록할 수 없다(기기를 새로 등록하면 새 행이 생긴다).
-- - `device`: 기기에서 지웠다(`direct forget`). 자동 등록은 막고, 손으로 치는 `direct register` 로 풀린다.
-- - null: 지운 적이 없다.
--
-- 이 칸이 생기기 전에 지운 것은 감사 기록으로 채운다: 기기 키 감사가 있는데 지금 키가 없으면 지운 것이다. 옛 서버가 도는 동안 지운 것은
-- 서버가 등록할 때 같은 감사를 한 번 더 본다(`operator_device_key.rs`).
--
-- 롤링 배포: 더하기만 한다. 옛 서버는 모른 채 그대로 돈다.
-- GRANT: 새로 줄 것이 없다. 쓰기 역할의 `operator` UPDATE 는 표 단위로 이미 있다.
-- 되돌리기: alter table operator drop column if exists device_key_closed;
alter table operator add column if not exists device_key_closed text null
  check (device_key_closed in ('person', 'device'));

update operator o set device_key_closed = case when exists (
    select 1 from audit_log a
     where a.action = 'operator.device_key.revoked' and a.target = o.id::text and a.actor_handle is not null
  ) then 'person' else 'device' end
 where o.device_key_closed is null
   and exists (select 1 from audit_log a where a.target = o.id::text and a.action in
     ('operator.device_key.registered', 'operator.device_key.replaced', 'operator.device_key.revoked'))
   and not exists (select 1 from operator_device_key k where k.operator_id = o.id);
