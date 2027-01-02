//! S5.3 C6c-3 — 도는 턴을 멈춘 **뒤의 정리**. TS `services/turnCancel.ts::settleCanceledTurn` 을 옮긴다.
//!
//! - 멈춘 에이전트의 그 스레드 위임 의무(팀원이면 그 의무만 닫고 마지막이면 팀장을 깨운다 · 팀장이면 낸 위임을 전부 닫고 깨우지 않는다 —
//!   TS `cancelDelegationsFor`)와 그 에이전트·그 스레드의 예약(TS `cancelWakesForTurn`)을 **한 트랜잭션으로** 닫는다.
//! - 팀장을 깨울 때는 그 위임에 걸린 팀장의 예약도 접는다(TS `foldWakesForDelegation`).
//! - 신호는 커밋 뒤에 나가야 하므로 outbox 에 넣는다(같은 트랜잭션) — 순서도 TS 그대로: 깨운 팀장의 `inbox.updated` →
//!   보고처마다 `thread.reportWakes.changed` → 닫힌 대기 줄마다 `message.updated`([`super::wake_preempt::announce`]).
//! - **던지지 않는다.** 중단 신호는 이미 갔다. 잠금 오류면 새 트랜잭션으로 한 번 더 하고, 그래도 못 닫으면 롤백하고
//!   기한·예약 시각이 그 자리를 메운다(TS 와 같음). 로그에는 오류 종류만.
//! - 문장은 전부 TS 상수를 골든으로 받는다(`cancel_*`·`settled_*`·`fold_wakes_for_delegation`·`stamp_wake_closed`).
use super::decide_core::LockRetryError;
use super::wake_preempt::{Preempted, announce};
use serde_json::Value;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 이 정리가 쓰는 권한(표, 권한) — 오퍼레이터 권한 묶음(`write::OPERATOR_PRIVILEGES`)에 같이 든다(r3 와 같은 fail-closed).
pub const SETTLE_CANCEL_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("team_delegation.notified_at", "UPDATE"),
    ("team_delegation_item.outcome", "UPDATE"),
    ("team_delegation_item.closed_at", "UPDATE"),
    ("agent_wake", "SELECT"),
    ("agent_wake.canceled_at", "UPDATE"),
    ("agent_wake.canceled_by_message_id", "UPDATE"),
    ("message.meta", "UPDATE"),
    ("inbox", "INSERT"),
    ("event_outbox", "INSERT"),
];

/// 정리가 닫을 수 있는 위임(에이전트 `$1` 이 담당이거나 위임자, 스레드 `$2`)을 만든 순서로 한 번에 잠근다. 아래의 두 고르기가 담당인 것과
/// 위임자인 것을 따로 잠그면 그 둘 사이의 순서가 어긋나, 만든 순서로 잠그는 다른 길과 서로 물 수 있다. 무엇을 닫을지는 두 고르기가 정한다.
/// `$3` 은 기준 시각(없으면 null). 이 정리의 잠금은 모두 `no key` 다 — 그 위임을 부모로 적는 새 위임을 막지 않는다.
pub const HOLD_SETTLING_SQL: &str = "select d.id::text from team_delegation d \
      where d.thread_root_id = $2::uuid and ($3::timestamptz is null or d.created_at <= $3::timestamptz) \
        and ((d.lead_account_id = $1::uuid and d.notified_at is null) \
             or exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                           and i.delegate_account_id = $1::uuid and i.outcome is null)) \
      order by d.created_at, d.id for no key update of d";

struct Sql {
    as_delegate: String,
    delegate_item: String,
    as_lead: String,
    lead_items: String,
    lead_mark: String,
    still: String,
    mark: String,
    inbox: String,
    fold: String,
    wakes: String,
    /// P2a D1 — 작업 범위 중단: 그 작업과 작업 없는(`''`) 예약만 닫는다(`$3` 작업 id). 다른 작업의 예약은 산다.
    wakes_work: String,
    stamp: String,
    /// 아래로 전하는 멈춤 — **그 작업의** 예약만 닫는다(`$3` 작업 id). 작업 없는(`''`) 예약과 다른 작업의 예약은 산다.
    wakes_one_work: String,
    /// 아래로 전하는 멈춤 — 작업 없는(`''`) 예약 가운데 **원인 글이 그 위임을 가리키는** 것만 닫는다([`CAUSE_WAKES_COND`]).
    wakes_cause: String,
    /// 위 둘에 「그 사람이 시킨 턴이 건 것만」을 더한 꼴 — 시킨 본인의 멈춤이 아래로 전해질 때.
    wakes_one_work_of: String,
    wakes_cause_of: String,
    /// F3 뒤늦은 정리 — 위 넷과 같되 기준 시각(마지막 자리 인자, timestamptz 글자)까지 만든 것만 고른다.
    as_delegate_before: String,
    as_lead_before: String,
    wakes_before: String,
    wakes_work_before: String,
    /// 시킨 본인의 멈춤 — 그 사람이 시킨 턴이 건 예약만 닫는다([`super::cancel_requester::WAKES_COND`]).
    wakes_requester: String,
}

/// 글 조각의 `anchor` 앞에 조건을 끼운다.
fn insert_before(g: &str, anchor: &str, cond: &str) -> String {
    let i = g
        .find(anchor)
        .unwrap_or_else(|| panic!("golden anchor {anchor:?}"));
    format!("{}{cond}{}", &g[..i], &g[i..])
}

/// 잠금을 `no key` 로 바꾼 꼴.
fn no_key(g: &str) -> String {
    let n = g.matches("\n      for update").count();
    assert_eq!(n, 1, "golden anchor for update: {g}");
    g.replace("\n      for update", "\n      for no key update")
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            as_delegate: no_key(&frag("cancel_as_delegate")),
            delegate_item: frag("cancel_delegate_item"),
            // 위임을 여럿 잠그는 길은 모두 만든 순서다 — 순서가 다르면 서로 기다리다 한쪽의 정리가 통째로 되돌아간다.
            as_lead: insert_before(
                &no_key(&frag("cancel_as_lead")),
                "\n      for no key update",
                "\n      order by created_at",
            ),
            lead_items: frag("cancel_lead_items"),
            lead_mark: frag("cancel_lead_mark"),
            still: frag("settled_still"),
            mark: frag("settled_mark"),
            inbox: frag("settled_inbox"),
            fold: frag("fold_wakes_for_delegation"),
            wakes: frag("cancel_wakes_for_turn"),
            wakes_work: {
                let g = frag("cancel_wakes_for_turn");
                let i = g
                    .find("\n      returning")
                    .expect("golden anchor returning");
                format!("{} and w.work_key in ('', $3){}", &g[..i], &g[i..])
            },
            stamp: frag("stamp_wake_closed"),
            wakes_one_work: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                " and w.work_key = $3",
            ),
            wakes_cause: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                CAUSE_WAKES_COND,
            ),
            wakes_one_work_of: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                &format!(
                    " and w.work_key = $3{}",
                    super::cancel_requester::WORK_WAKES_COND
                ),
            ),
            wakes_cause_of: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                &format!(
                    "{CAUSE_WAKES_COND}{}",
                    super::cancel_requester::CAUSE_WAKES_COND
                ),
            ),
            as_delegate_before: insert_before(
                &no_key(&frag("cancel_as_delegate")),
                "\n      order by",
                " and d.created_at <= $3::timestamptz",
            ),
            as_lead_before: insert_before(
                &no_key(&frag("cancel_as_lead")),
                "\n      for no key update",
                " and created_at <= $3::timestamptz\n      order by created_at",
            ),
            wakes_before: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                " and w.created_at <= $3::timestamptz",
            ),
            wakes_work_before: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                " and w.work_key in ('', $3) and w.created_at <= $4::timestamptz",
            ),
            wakes_requester: insert_before(
                &frag("cancel_wakes_for_turn"),
                "\n      returning",
                super::cancel_requester::WAKES_COND,
            ),
        }
    })
}

/// 원인 글 사슬의 깊이 상한 — 예약으로 깬 턴이 다시 건 예약을 몇 번까지 거슬러 오르는가.
pub const CAUSE_CHAIN_MAX: usize = 8;

/// 작업 없는(`''`) 예약이 **그 위임의 일로 돈 턴이 건 것**인가 — 예약 줄의 원인 글(`message.cause_message_id`, 서버가 오퍼레이터를
/// 거친 요청에만 적는다)로 가린다. `$3` 위임, `$4` 그 위임이 낳은 작업 행(담당 `$2`).
/// 씨앗은 셋이다: 위임 글, 그 작업을 낳은 글, 그 작업으로 라우팅된 글. 거기에 그 담당이 그 스레드에 세운 예약 줄 가운데
/// 원인 글이 사슬 안인 것을 [`CAUSE_CHAIN_MAX`] 번까지 잇는다(예약으로 깬 턴이 다시 건 예약). 원인 글이 없는 예약,
/// 다른 글로 깬 턴이 건 예약, 작업 id 가 적힌 예약은 닿지 않는다.
pub const CAUSE_WAKES_COND: &str = " and w.work_key = '' and m.cause_message_id in ( \
       with recursive seed(id) as ( \
         select d.message_id from team_delegation d where d.id = $3::uuid \
         union \
         select x.source_message_id from work x \
          where x.id = $4::uuid and x.delegation_id = $3::uuid and x.assignee_account_id = $2::uuid \
            and x.source_message_id is not null \
         union \
         select (e.payload->>'messageId')::uuid from work x \
           join work_event e on e.work_id = x.id and e.kind = 'message.routed' \
          where x.id = $4::uuid and x.delegation_id = $3::uuid and x.assignee_account_id = $2::uuid \
            and e.payload->>'messageId' ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' \
       ), chain(id, depth) as ( \
         select id, 0 from seed \
         union \
         select c.id, chain.depth + 1 from message c join chain on c.cause_message_id = chain.id \
          where c.kind = 'wake' and c.author_id = $2::uuid and coalesce(c.thread_root_id, c.id) = $1::uuid \
            and chain.depth < 8 \
       ) select id from chain)";

/// TS `asReportTo` — 두 칸이 다 문자열일 때만.
pub(crate) fn report_to(v: &Value) -> Option<(String, String)> {
    Some((
        v.get("channelId")?.as_str()?.to_owned(),
        v.get("threadRootId")?.as_str()?.to_owned(),
    ))
}

/// TS `new Date().toISOString()` — 밀리초까지, UTC `Z`.
pub(crate) async fn now_iso(conn: &mut sqlx::PgConnection) -> Result<String, sqlx::Error> {
    sqlx::query_scalar(
        "select to_char(clock_timestamp() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .fetch_one(&mut *conn)
    .await
}

/// 접은 예약 줄들 — 보고처와 대기 줄을 모으고 meta 에 닫힌 시각을 적는다(TS `stampWakeClosed(…, 'canceledAt')`).
pub(crate) async fn closed_wakes(
    conn: &mut sqlx::PgConnection,
    rows: Vec<(Option<Value>, String)>,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    if rows.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = rows.iter().map(|(_, id)| id.clone()).collect();
    let at = now_iso(conn).await?;
    sqlx::query(sql().stamp.as_str())
        .bind(&ids)
        .bind(at)
        .bind("canceledAt")
        .execute(&mut *conn)
        .await?;
    for (report, id) in rows {
        if let Some(r) = report.as_ref().and_then(report_to) {
            out.report.push(r);
        }
        out.rows.push(id);
    }
    Ok(())
}

/// 위임 글의 `meta.delegation.assigned` — 그 글로 일을 받은 담당 계정 id 전부. 글을 세울 때 서버가 한 번 적고, 의무가
/// 닫히거나 대체돼도 **다시 쓰지 않는다**([`SYNC_OPEN_SQL`] 은 `open` 칸만 고친다). 도는 턴이 「이 턴을 띄운 글이 나에게 건
/// 위임이었나」를 닫힌 뒤에도 알 수 있게 하는 칸이다 — 지금 열려 있는지는 `open` 이 말한다. 이 칸이 없는 옛 글은 그대로 둔다.
pub(crate) const ASSIGNED_KEY: &str = "assigned";

/// 위임 글의 `meta.delegation.open` 을 **지금 미결인 담당**(`outcome is null`)으로 다시 쓴다 — 의무를 닫는 길은 모두 여기를 지난다
/// (결과 글·기한·중단 = [`notify_if_settled`], 넘긴 쪽이 닫음·새 위임으로 대체·나이·idle = [`sync_open_announce`]).
/// 화면의 대기 사슬과 스레드 머리의 `openAskLinks` 가 이 값을 읽는다. 같은 글에 묶인 위임을 함께 세고, 담당 집합이 같으면
/// (순서만 다르면) 건드리지 않는다. `open` 칸이 없는 옛 글은 그대로 둔다. 값이 바뀐 글 id 를 돌려준다.
pub(crate) const SYNC_OPEN_SQL: &str = "update message m \
        set meta = jsonb_set(m.meta, '{delegation,open}', s.open) \
       from (select d.message_id, \
                    coalesce(jsonb_agg(i.delegate_account_id::text order by i.delegate_account_id) \
                             filter (where i.outcome is null), '[]'::jsonb) as open \
               from team_delegation d \
               left join team_delegation_item i on i.delegation_id = d.id \
              where d.message_id in (select message_id from team_delegation where id = any($1::uuid[])) \
              group by d.message_id) s \
      where m.id = s.message_id and m.meta->>'kind' = 'delegation' \
        and not (m.meta->'delegation'->'open' @> s.open and m.meta->'delegation'->'open' <@ s.open) \
  returning m.id::text";

/// [`SYNC_OPEN_SQL`] — 바뀐 위임 글 id. `lead_stopped` 는 넘긴 쪽이 멈춰서 닫는가(보고 장부의 소식 종류에만 쓴다).
pub(crate) async fn sync_open(
    conn: &mut sqlx::PgConnection,
    delegations: &[String],
    lead_stopped: bool,
) -> Result<Vec<String>, sqlx::Error> {
    if delegations.is_empty() {
        return Ok(Vec::new());
    }
    // 보고 장부(적기만) — 의무를 닫는 길이 모두 여기를 지나므로 소식도 여기서만 적는다. 꺼져 있으면 아무 문장도 돌지 않는다.
    super::report_ledger::settled(conn, delegations, lead_stopped).await;
    sqlx::query_scalar(SYNC_OPEN_SQL)
        .bind(delegations)
        .fetch_all(&mut *conn)
        .await
}

/// 조용히 닫는 길(깨우지 않는 닫힘)용 — 열린 목록을 맞추고 바뀐 글마다 `message.updated` 를 outbox 에 넣는다(같은 tx, 커밋 뒤 배달).
pub(crate) async fn sync_open_announce(
    conn: &mut sqlx::PgConnection,
    delegations: &[String],
) -> Result<(), sqlx::Error> {
    for id in sync_open(conn, delegations, false).await? {
        super::ask_sync::announce_updated(&mut *conn, &id).await?;
    }
    Ok(())
}

/// TS `notifyIfSettled` — 미결이 0 이면 팀장을 **한 번만** 깨운다. 깨웠으면 팀장 id.
pub(crate) async fn notify_if_settled(
    conn: &mut sqlx::PgConnection,
    delegation: &str,
    out: &mut Preempted,
) -> Result<Option<String>, sqlx::Error> {
    let s = sql();
    let still: Vec<String> = sqlx::query_scalar(s.still.as_str())
        .bind(delegation)
        .fetch_all(&mut *conn)
        .await?;
    // 글의 열린 목록을 맞추고, 바뀐 글은 `out.updated` 로 — 부르는 쪽의 `announce` 가 `message.updated` 로 알린다.
    let changed = sync_open(conn, std::slice::from_ref(&delegation.to_owned()), false).await?;
    out.updated.extend(changed);
    if !still.is_empty() {
        return Ok(None);
    }
    let marked: Option<(String, String, String)> = sqlx::query_as(s.mark.as_str())
        .bind(delegation)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((lead, message, root)) = marked else {
        return Ok(None);
    };
    fold_wakes_for_delegation(conn, delegation, &lead, &root, &message, out).await?;
    // F1b — 자기 조각이고 열린 형제가 남았으면 깨우지 않는다(마지막 조각이 닫힐 때 표를 실어 한 번). 스위치가 꺼져 있으면 `None`.
    let mut told = vec![delegation.to_owned()];
    if let Some(g) = super::split_collect::gate(conn, delegation).await? {
        if g.verdict == super::split_collect::Verdict::Hold {
            return Ok(None);
        }
        told.extend(g.collected);
    }
    // 위임할 때 적어 둔 위임자의 일(적기만) — 모아 깨우면 모은 조각까지 모두 같은 일일 때만.
    let stamp = super::wake_origin::delegation_done(conn, &lead, &told).await;
    sqlx::query(s.inbox.as_str())
        .bind(&lead)
        .bind(&message)
        .execute(&mut *conn)
        .await?;
    super::wake_write::along_one(conn, &message, &lead, &stamp).await?;
    // W1 — 결말로 위임자를 깨운 행에 그 위임 id 를 찍는다(찍기만).
    super::delegation_thread::stamp_wake(conn, &message, &lead, delegation).await;
    Ok(Some(lead))
}

/// 담당 `agent` 가 시작하지 못하게 된 위임을 닫고, 남은 담당이 없으면 맡긴 쪽을 깨운다.
pub(crate) async fn give_back(
    conn: &mut sqlx::PgConnection,
    delegation: &str,
    agent: &str,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    let closed = sqlx::query(sql().delegate_item.as_str())
        .bind(delegation)
        .bind(agent)
        .execute(&mut *conn)
        .await?;
    if closed.rows_affected() > 0
        && let Some(lead) = notify_if_settled(conn, delegation, out).await?
    {
        out.woke.push(lead);
    }
    Ok(())
}

/// TS `foldWakesForDelegation` — 위임자의 그 위임에 걸린 대기 예약을 접는다(보고처·대기 줄은 `out` 에 모은다).
pub(crate) async fn fold_wakes_for_delegation(
    conn: &mut sqlx::PgConnection,
    delegation: &str,
    lead: &str,
    root: &str,
    message: &str,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    let folded: Vec<(Option<Value>, String)> = sqlx::query_as(sql().fold.as_str())
        .bind(delegation)
        .bind(lead)
        .bind(root)
        .bind(message)
        .fetch_all(&mut *conn)
        .await?;
    closed_wakes(conn, folded, out).await
}

/// 넘긴 쪽의 미결 위임 하나를 닫는다 — 열린 의무를 `canceled` 로, 글의 열린 목록을 맞추고, 깨우지 않게 알림 칸을 찍는다.
/// [`settle_in`] 의 ②와 아래로 전하는 멈춤([`super::cancel_down`])이 같이 쓴다.
pub(crate) async fn close_led(
    conn: &mut sqlx::PgConnection,
    delegation: &str,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    let s = sql();
    sqlx::query(s.lead_items.as_str())
        .bind(delegation)
        .execute(&mut *conn)
        .await?;
    let changed = sync_open(conn, std::slice::from_ref(&delegation.to_owned()), true).await?;
    out.updated.extend(changed);
    sqlx::query(s.lead_mark.as_str())
        .bind(delegation)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// 그 에이전트가 그 스레드에 **그 작업으로** 건 예약만 닫는다(작업 id 가 정확히 같을 때) — 아래로 전하는 멈춤
/// ([`super::cancel_down`])이 쓴다. 닫은 대기 줄·보고처는 `out` 에 모은다.
/// `only` 가 있으면(시킨 본인의 멈춤) 그 사람이 시킨 턴이 건 것만 닫는다.
pub(crate) async fn close_work_wakes(
    conn: &mut sqlx::PgConnection,
    thread_root: &str,
    agent: &str,
    work: &str,
    only: Option<&str>,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    if !crate::core::channels::is_uuid(work) {
        return Ok(());
    }
    let s = sql();
    let mut q = sqlx::query_as(match only {
        Some(_) => s.wakes_one_work_of.as_str(),
        None => s.wakes_one_work.as_str(),
    })
    .bind(thread_root)
    .bind(agent)
    .bind(work);
    if let Some(who) = only {
        q = q.bind(who);
    }
    let wakes: Vec<(Option<Value>, String)> = q.fetch_all(&mut *conn).await?;
    closed_wakes(conn, wakes, out).await
}

/// 그 에이전트가 그 스레드에 건 **작업 없는** 예약 가운데, 원인 글이 그 위임(과 그 작업)을 가리키는 것만 닫는다
/// ([`CAUSE_WAKES_COND`]) — 아래로 전하는 멈춤([`super::cancel_down`])이 제 스위치가 켜져 있을 때만 쓴다. 닫은 수.
/// `only` 는 [`close_work_wakes`] 와 같다.
pub(crate) async fn close_cause_wakes(
    conn: &mut sqlx::PgConnection,
    thread_root: &str,
    agent: &str,
    delegation: &str,
    work: &str,
    only: Option<&str>,
    out: &mut Preempted,
) -> Result<usize, sqlx::Error> {
    use crate::core::channels::is_uuid;
    if !is_uuid(work) || !is_uuid(delegation) {
        return Ok(0);
    }
    let s = sql();
    let mut q = sqlx::query_as(match only {
        Some(_) => s.wakes_cause_of.as_str(),
        None => s.wakes_cause.as_str(),
    })
    .bind(thread_root)
    .bind(agent)
    .bind(delegation)
    .bind(work);
    if let Some(who) = only {
        q = q.bind(who);
    }
    let wakes: Vec<(Option<Value>, String)> = q.fetch_all(&mut *conn).await?;
    let n = wakes.len();
    closed_wakes(conn, wakes, out).await?;
    Ok(n)
}

/// 트랜잭션 안의 본체 — TS `cancelDelegationsFor` 다음 `cancelWakesForTurn`.
/// `before` 가 있으면(F3 뒤늦은 정리) 그 시각까지 만든 위임·예약만 닫는다 — 기다리는 사이 새로 생긴 일은 산다.
/// `only` 가 있으면(시킨 본인의 멈춤) 그 사람이 시킨 위임·예약만 닫는다. 둘을 같이 주는 길은 없다.
async fn settle_in(
    conn: &mut sqlx::PgConnection,
    thread_root: &str,
    agent: &str,
    work: &str,
    before: Option<&str>,
    only: Option<&str>,
) -> Result<Preempted, sqlx::Error> {
    let s = sql();
    let mut out = Preempted::default();
    // 이 에이전트가 이 스레드에 쓰는 중인 글(부름)이 끝난 뒤에 고른다. 다른 줄을 잠그기 전에 잡는다.
    super::msg_post::lock_results(conn, agent, thread_root).await?;
    sqlx::query(HOLD_SETTLING_SQL)
        .bind(agent)
        .bind(thread_root)
        .bind(before)
        .execute(&mut *conn)
        .await?;
    // ① 팀원인 미결 의무 — 닫고, 마지막이었으면 팀장을 깨운다.
    let as_delegate: Vec<String> = match before {
        None => {
            sqlx::query_scalar(s.as_delegate.as_str())
                .bind(agent)
                .bind(thread_root)
                .fetch_all(&mut *conn)
                .await?
        }
        Some(b) => {
            sqlx::query_scalar(s.as_delegate_before.as_str())
                .bind(agent)
                .bind(thread_root)
                .bind(b)
                .fetch_all(&mut *conn)
                .await?
        }
    };
    let as_delegate = match only {
        Some(who) => super::cancel_requester::only_theirs(conn, as_delegate, who).await?,
        None => as_delegate,
    };
    for d in as_delegate {
        let closed = sqlx::query(s.delegate_item.as_str())
            .bind(&d)
            .bind(agent)
            .execute(&mut *conn)
            .await?;
        if closed.rows_affected() == 0 {
            continue;
        }
        if let Some(lead) = notify_if_settled(conn, &d, &mut out).await? {
            out.woke.push(lead);
        }
    }
    // ② 팀장인 미결 위임 — 전부 닫고 깨우지 않는다(깨우면 사람이 멈춘 턴이 되살아난다).
    let as_lead: Vec<String> = match before {
        None => {
            sqlx::query_scalar(s.as_lead.as_str())
                .bind(agent)
                .bind(thread_root)
                .fetch_all(&mut *conn)
                .await?
        }
        Some(b) => {
            sqlx::query_scalar(s.as_lead_before.as_str())
                .bind(agent)
                .bind(thread_root)
                .bind(b)
                .fetch_all(&mut *conn)
                .await?
        }
    };
    let as_lead = match only {
        Some(who) => super::cancel_requester::only_theirs(conn, as_lead, who).await?,
        None => as_lead,
    };
    for d in as_lead {
        close_led(conn, &d, &mut out).await?;
    }
    // 그 에이전트·그 스레드의 예약. 끊긴 턴이 작업을 밝혔으면(러너 세션 `workId`) 그 작업과 `''` 예약만.
    // 위임 ①②는 스레드 단위 그대로다 — 작업과 위임의 잇기는 아직 확인하지 않았다(후속).
    // 밝힌 작업은 서버 임대 줄(`agent_thread_claim.work_key`)과 대조한다 — 그 (에이전트, 스레드)로 그 작업을
    // 쥔 줄이 없으면 러너 값을 믿지 않고 `''`(스레드 전체 — 옛 동작)로 닫는다. 넓게 닫는 쪽으로 떨어진다.
    let work = if work.is_empty() || work_claimed(conn, agent, thread_root, work).await? {
        work
    } else {
        ""
    };
    let wakes: Vec<(Option<Value>, String)> = match (work.is_empty(), before) {
        _ if only.is_some() => {
            sqlx::query_as(s.wakes_requester.as_str())
                .bind(thread_root)
                .bind(agent)
                .bind(only)
                .bind(work)
                .fetch_all(&mut *conn)
                .await?
        }
        (true, None) => {
            sqlx::query_as(s.wakes.as_str())
                .bind(thread_root)
                .bind(agent)
                .fetch_all(&mut *conn)
                .await?
        }
        (false, None) => {
            sqlx::query_as(s.wakes_work.as_str())
                .bind(thread_root)
                .bind(agent)
                .bind(work)
                .fetch_all(&mut *conn)
                .await?
        }
        (true, Some(b)) => {
            sqlx::query_as(s.wakes_before.as_str())
                .bind(thread_root)
                .bind(agent)
                .bind(b)
                .fetch_all(&mut *conn)
                .await?
        }
        (false, Some(b)) => {
            sqlx::query_as(s.wakes_work_before.as_str())
                .bind(thread_root)
                .bind(agent)
                .bind(work)
                .bind(b)
                .fetch_all(&mut *conn)
                .await?
        }
    };
    closed_wakes(conn, wakes, &mut out).await?;
    Ok(out)
}

/// 그 에이전트가 그 스레드에서 그 작업으로 턴 임대를 쥐었는가(만료 여부는 보지 않는다 — 끊긴 턴의 임대는 막 풀렸을 수 있다).
const WORK_CLAIMED_SQL: &str = "select exists(select 1 from agent_thread_claim \
     where agent_id = $1::uuid and thread_root_id = $2::uuid and work_key = $3)";

async fn work_claimed(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    thread_root: &str,
    work: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(WORK_CLAIMED_SQL)
        .bind(agent)
        .bind(thread_root)
        .bind(work)
        .fetch_one(&mut *conn)
        .await
}

/// TS `settleCanceledTurn`. 무엇을 닫았는지 돌려준다(시험용). 실패하면 롤백하고 빈 결과 — 던지지 않는다.
/// `work` 는 끊긴 턴의 작업 id(`''` = 밝히지 않음 — 옛 동작). uuid 꼴이 아니면 `''` 로 본다.
pub async fn settle_canceled_turn(
    write: &PgPool,
    thread_root: &str,
    agent: &str,
    work: &str,
) -> Preempted {
    settle(write, thread_root, agent, work, None, None).await
}

/// 시킨 본인(`who`)의 멈춤 뒤 정리 — 그 사람이 시킨 위임과 예약만 닫는다([`super::cancel_requester`]).
pub async fn settle_canceled_turn_of(
    write: &PgPool,
    thread_root: &str,
    agent: &str,
    work: &str,
    who: &str,
) -> Preempted {
    settle(write, thread_root, agent, work, None, Some(who)).await
}

/// [`settle_canceled_turn`] 에 기준 시각(`before`, timestamptz 글자)을 더한 꼴 — F3 `turn.cancel` 의 뒤늦은 정리가 쓴다.
/// 그 시각까지 만든 위임(팀원·팀장 둘 다)과 예약만 닫는다. `None` 이면 [`settle_canceled_turn`] 과 같다.
pub async fn settle_canceled_turn_before(
    write: &PgPool,
    thread_root: &str,
    agent: &str,
    work: &str,
    before: Option<&str>,
) -> Preempted {
    settle(write, thread_root, agent, work, before, None).await
}

async fn settle(
    write: &PgPool,
    thread_root: &str,
    agent: &str,
    work: &str,
    before: Option<&str>,
    only: Option<&str>,
) -> Preempted {
    let work = if crate::core::channels::is_uuid(work) {
        work
    } else {
        ""
    };
    let run = super::decide_core::retry_lock_once(|| async {
        let mut tx = write.begin().await?;
        let out = settle_in(&mut tx, thread_root, agent, work, before, only).await?;
        announce(&mut tx, &out).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(out)
    });
    let settled = run.await;
    // 시킨 본인의 멈춤 — 서버가 건 예약과 PR 감시는 위가 커밋된 뒤에 따로 닫는다. 여기서 실패해도 위에서 닫은 것은 그대로다.
    if let Some(who) = only {
        super::requester_wakes::close(
            write,
            super::requester_wakes::Scope {
                agent,
                thread: thread_root,
                who,
                delegation: None,
            },
        )
        .await;
    }
    match settled {
        Ok(out) => out,
        Err(LockRetryError::Exhausted(e) | LockRetryError::Other(e)) => {
            // 값·id 를 남기지 않는다 — 종류만.
            eprintln!(
                "front: relay cancel could not close delegations/wakes ({}; the stop signal was already sent)",
                crate::db_trace::kind(&e)
            );
            Preempted::default()
        }
    }
}

/// 릴레이 라우트의 손잡이([`super::relay_routes::SettleCancel`])로 감싼다.
pub fn settle_hook(write: PgPool) -> super::relay_routes::SettleCancel {
    std::sync::Arc::new(
        move |thread: String, agent: String, work: String, only: Option<String>| {
            let write = write.clone();
            Box::pin(async move {
                match only {
                    Some(who) => {
                        settle_canceled_turn_of(&write, &thread, &agent, &work, &who).await
                    }
                    None => settle_canceled_turn(&write, &thread, &agent, &work).await,
                };
            })
        },
    )
}

#[cfg(test)]
mod tests {

    /// F3 뒤늦은 정리 꼴은 골든 문장에 기준 시각 조건 하나만 더한다.
    #[test]
    fn before_variants_only_add_the_cutoff() {
        let s = super::sql();
        let strip = |q: &str, c: &str| {
            assert!(q.contains(c), "{q}");
            q.replace(c, "")
        };
        assert_eq!(
            strip(
                &s.as_delegate_before,
                " and d.created_at <= $3::timestamptz"
            ),
            s.as_delegate
        );
        assert_eq!(
            strip(&s.as_lead_before, " and created_at <= $3::timestamptz"),
            s.as_lead
        );
        assert_eq!(
            strip(&s.wakes_before, " and w.created_at <= $3::timestamptz"),
            s.wakes
        );
        assert_eq!(
            strip(&s.wakes_work_before, " and w.created_at <= $4::timestamptz"),
            s.wakes_work
        );
        assert!(s.as_lead_before.find("created_at") < s.as_lead_before.find("for no key update"));
        for q in [
            &s.as_delegate,
            &s.as_lead,
            &s.as_delegate_before,
            &s.as_lead_before,
            super::HOLD_SETTLING_SQL,
        ] {
            assert!(q.contains(" for no key update"), "{q}");
            assert!(!q.contains("for update"), "{q}");
        }
    }

    #[test]
    fn work_wakes_only_add_the_work_filter() {
        let s = sql();
        assert_eq!(
            s.wakes_work.replace(" and w.work_key in ('', $3)", ""),
            s.wakes
        );
        assert!(!s.wakes.contains("work_key"));
        // 아래로 전하는 멈춤은 그 작업의 예약만 — `''` 예약은 닫지 않는다.
        // 원인 글로 닫는 문장은 골든에 조건 하나만 더한 것이고, 작업 없는 예약·그 담당·그 스레드·그 위임으로 좁다.
        assert_eq!(s.wakes_cause.replace(CAUSE_WAKES_COND, ""), s.wakes);
        for part in [
            "w.work_key = ''",
            "m.cause_message_id in (",
            "d.id = $3::uuid",
            "x.id = $4::uuid and x.delegation_id = $3::uuid and x.assignee_account_id = $2::uuid",
            "c.kind = 'wake' and c.author_id = $2::uuid and coalesce(c.thread_root_id, c.id) = $1::uuid",
        ] {
            assert!(CAUSE_WAKES_COND.contains(part), "{part}");
        }
        assert!(CAUSE_WAKES_COND.contains(&format!("chain.depth < {CAUSE_CHAIN_MAX}")));
        assert_eq!(
            s.wakes_one_work.replace(" and w.work_key = $3", ""),
            s.wakes
        );
        assert!(!s.wakes_one_work.contains("''"));
        // 시킨 본인의 멈춤은 같은 문장에 시킨 사람 조건 하나만 더한다.
        for (of, cond, base) in [
            (
                &s.wakes_one_work_of,
                crate::core::cancel_requester::WORK_WAKES_COND,
                &s.wakes_one_work,
            ),
            (
                &s.wakes_cause_of,
                crate::core::cancel_requester::CAUSE_WAKES_COND,
                &s.wakes_cause,
            ),
        ] {
            assert_eq!(of.matches(cond).count(), 1);
            assert_eq!(&of.replace(cond, ""), base);
        }
    }

    use super::*;

    #[test]
    fn golden_loads() {
        let s = sql();
        assert!(s.as_delegate.contains("for no key update of d"));
        assert!(SYNC_OPEN_SQL.contains("'{delegation,open}'"));
        // 닫는 길은 `open` 칸만 고친다 — 세울 때 적은 담당 칸(`assigned`)은 건드리지 않는다.
        assert!(!SYNC_OPEN_SQL.contains(ASSIGNED_KEY));
        assert_eq!(SYNC_OPEN_SQL.matches("jsonb_set(").count(), 1);
        assert!(SYNC_OPEN_SQL.contains("filter (where i.outcome is null)"));
        assert!(SYNC_OPEN_SQL.contains("returning m.id::text"));
        assert!(s.inbox.contains("'delegation_done'"));
        assert!(
            s.wakes
                .contains("coalesce(m.thread_root_id, m.id) = $1::uuid")
        );
        assert!(s.fold.contains("canceled_by_message_id = $4::uuid"));
    }

    #[test]
    fn privileges_cover_writes() {
        for want in [
            "team_delegation_item.outcome",
            "agent_wake.canceled_at",
            "message.meta",
            "inbox",
        ] {
            assert!(SETTLE_CANCEL_PRIVILEGES.iter().any(|(t, _)| *t == want));
        }
    }
}
