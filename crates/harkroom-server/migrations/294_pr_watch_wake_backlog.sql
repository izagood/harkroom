-- 이미 쌓인 PR 감시 깨움을 한 번 닫는다. 감시는 체크가 하나 움직일 때마다 깨움을 세워 왔고, 한 스레드의 턴은 하나씩 돌아서
-- 지나간 진행 알림 뒤로 사람 글·예약이 밀렸다. 앞으로 서는 것은 `pr_watch_status.rs` 가 같은 규칙으로 닫는다.
--
-- 닫는 것: 진행 줄(`prWatch.state = 'open'`)로 선 열린 깨움 가운데, 같은 감시·계정·스레드·일의 **더 새 깨움이 있는 것**. 그래서
-- 감시마다 가장 새 깨움 하나와 끝 줄은 늘 남는다. 사람 글·위임·예약·카드 답은 `prWatch` 가 없어 고르지 않는다.
-- 러너가 쥔 것(`claimed_until`)과 임대가 살아 있는 것은 도는 턴의 원인 글이라 그대로 둔다.
with line as (
  select w.id, w.account_id, w.wire_id, w.auth_work_id, w.state, w.inbox_id, w.claimed_until, w.message_id,
         m.thread_root_id, m.meta->'prWatch'->>'watchId' as watch_id, m.meta->'prWatch'->>'state' as watch_state
    from wake w join message m on m.id = w.message_id
   where w.origin = 'pr_watch' and m.kind = 'system' and m.meta ? 'prWatch'
)
update wake t set state = 'canceled', closed_at = now()
  from line o
 where t.id = o.id and o.state in ('pending', 'delivered') and o.watch_state = 'open' and o.inbox_id is null
   and (o.claimed_until is null or o.claimed_until <= now())
   and exists (select 1 from line n
                where n.watch_id = o.watch_id and n.account_id = o.account_id and n.thread_root_id = o.thread_root_id
                  and n.auth_work_id is not distinct from o.auth_work_id
                  and n.state <> 'canceled' and n.wire_id > o.wire_id)
   and not exists (select 1 from secret_turn_lease l
                    where l.agent_id = o.account_id and l.cause_message_id = o.message_id and l.ended_at is null);
