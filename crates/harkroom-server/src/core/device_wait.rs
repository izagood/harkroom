//! 고른 기기가 모두 꺼져 있는 부름의 기다림(migration 357). 기기가 켜지면 서버가 시작하고, 7일이 지나면 주인에게 한 번 묻는다.
//!
//! - 스위치는 기기 고르기와 같다([`super::device_pick`]). 표의 권한이 없으면 기다리지 않는다([`ready`]).
//! - 세우는 곳도 깨우는 곳도 예약 루프의 훑기([`sweep`]) 하나다. 부르는 길(사람의 글, `agent.call`, 기기를 옮기는 `turn.wake`)은 글만 세운다.
//! - 세우기([`park`]): 처음 부른 글의 깨움을 닫고, 대기 줄 하나와 `device_wait` 한 줄을 같은 tx 에서 쓴다. 부름마다 하나다.
//!   맡은 일·시킨 사람·뿌리 일·위임·기기 목록을 함께 적는다. 뿌리는 id 만 적는다 — 그 일의 역할과 바깥 글 표시는 여기 없고(모름),
//!   깨어난 턴이 그때의 것을 읽는다.
//! - 시작하기 직전에 모두 다시 본다([`judge`]). 하나라도 아니거나 모르면 시작하지 않고 스레드에 알린다. 기다리는 동안에도 훑을 때마다 본다.
//! - 예약(`agent_wake`)이 아니다 — 시각이 되어 울리거나, 사람의 답글에 울리거나, 완료 보고에 접히지 않는다.
//! - 깨웠는데 전달되기 전에 기기가 다시 꺼지면 기다림으로 되돌린다([`take_back`]).
//! - 물음([`ask`])은 주인 한 사람에게 간다. 답은 그 사람의 로그인 세션만 하고([`answer`]), 누를 때 서버가 다시 읽는다. 답을 받을 때까지
//!   시작하지 않는다. 무엇을 고르든 이어지는 근거는 처음 시킨 일이고, 누른 사람의 것이 되지 않는다. 답은 에이전트를 깨우지 않는다.
use super::ask::{AskState, ok_json};
use super::ask_sync::announce_updated;
use super::audience::audience_for;
use super::device_line::Did;
use super::device_pick::{self as dp, Mode, Nowhere, Target};
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
    channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::msg_read::message_by_id;
use super::{invoke_gate, turn_settle, wake_origin, wake_preempt, wake_write};
use crate::auth::{Account, Auth};
use crate::directory::{internal, json_err};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// 대기 줄의 표지 `meta.wake.deviceWait`.
pub const LINE_KEY: &str = "deviceWait";
/// 물음의 표지. 이 카드의 답과 닫기는 [`answer`] 만 한다.
pub const CARD_KEY: &str = "deviceWaitCard";
pub const OPTION_KEEP: &str = "keep";
pub const OPTION_RELEASE: &str = "release";
pub const OPTION_STOP: &str = "stop";

/// 글 올리기·예약 루프·기기 고르기 위에 더 쓰는 권한. homelab GRANT 와 같아야 한다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("device_wait", "SELECT"),
    ("device_wait", "INSERT"),
    ("device_wait", "UPDATE"),
    ("wake", "SELECT"),
    ("wake", "INSERT"),
    ("wake", "UPDATE"),
    ("inbox", "INSERT"),
    ("auth_work", "SELECT"),
    ("message.meta", "UPDATE"),
    ("message.shadow_principal_id", "UPDATE"),
    ("message.shadow_principal_branch", "UPDATE"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// `main.rs` 가 권한을 본 뒤 한 번 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 기다리게 둘 수 있나 — 일을 읽지 못하는 서버에서는 기다리지 않는다.
pub fn ready() -> bool {
    READY.load(Ordering::Acquire) && dp::holds_ready() && wake_origin::ready()
}

/// 지금 닿지 않는 에이전트의 부름을 세워도 되나 — 기기를 적었거나(`listed`) 「여기서만」 이 걸려 있어 기다리게 될 때만이다. 못 읽으면 아니다.
pub async fn waits_for(pool: &PgPool, agent: &str, thread: Option<&str>, listed: bool) -> bool {
    if !ready() || dp::mode(agent) != Some(Mode::On) {
        return false;
    }
    if listed {
        return true;
    }
    let read = async {
        let mut c = pool.acquire().await?;
        let f = dp::prefs(&mut c, agent, thread).await?;
        Ok::<_, sqlx::Error>([f.agent, f.thread].into_iter().flatten().any(|p| p.only))
    };
    read.await.unwrap_or_else(|e| {
        skipped("only-here read", &e);
        false
    })
}

/// 글 `call` 의 부름을 대기 줄로 맡은 에이전트들 — 이미 시작했거나 끝난 것도 든다.
pub(super) async fn called(c: &mut PgConnection, call: &str) -> sqlx::Result<Vec<String>> {
    if !ready() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("select agent_id::text from device_wait where call_id = $1::uuid")
        .bind(call)
        .fetch_all(c)
        .await
}

/// 기다리게 둘 깨움의 출처 — 사람이나 에이전트가 부른 것과 기기를 옮기는 예약.
const PARKED_ORIGINS: &str =
    "('human_post', 'human_reply', 'message_edit', 'agent_call', 'delegation', 'scheduled')";

/// 정한 기기가 있을 수 있는, 아직 나가지 않은 부름 — (에이전트, 글, 스레드, 채널).
fn due_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select w.account_id::text, w.message_id::text, coalesce(m.thread_root_id, m.id)::text, m.channel_id::text \
               from wake w join message m on m.id = w.message_id \
              where w.state in ('pending', 'delivered') \
                and (exists (select 1 from turn_device_pick p where p.agent_id = w.account_id and p.message_id = w.message_id) \
                  or exists (select 1 from agent_device_pref f where f.agent_id = w.account_id and f.only_here)) \
                and not exists (select 1 from device_wait d where d.agent_id = w.account_id and d.call_id = w.message_id) \
              group by 1, 2, 3, 4 \
             having bool_and(w.state = 'pending' and w.origin in {PARKED_ORIGINS}) \
              order by min(w.created_at) limit 200"
        )
    })
}

/// 부름의 깨움을 잠근다 — (아직 안 나갔나, 일).
const LOCK_CALL_SQL: &str = "select w.state = 'pending' and (w.claimed_until is null or w.claimed_until <= now()) \
            and not exists (select 1 from secret_turn_lease l where l.agent_id = w.account_id and l.cause_message_id = w.message_id), \
            w.auth_work_id::text \
       from wake w where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state in ('pending', 'delivered') for update";

const CLOSE_CALL_SQL: &str = "update wake set state = 'canceled', closed_at = now() \
      where account_id = $1::uuid and message_id = $2::uuid and state = 'pending'";

/// 한 줄을 쓴다 — `$1` 에이전트, `$2` 채널, `$3` 스레드, `$4` 부른 글, `$5` 대기 줄, `$6` 맡은 일. 일의 담당이 이 에이전트일 때만 일을 적는다.
const INSERT_SQL: &str = "insert into device_wait (agent_id, channel_id, thread_root_id, call_id, line_id, auth_work_id, root_work_id, requester_id, delegation_id) \
     select $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, k.id, k.root_id, k.requester_account_id, \
            (select d.id from team_delegation d join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = $1::uuid \
              where d.message_id = $4::uuid order by d.created_at desc limit 1) \
       from (select 1) one left join auth_work k on k.id = $6::uuid and k.assignee_account_id = $1::uuid \
     returning id::text, root_work_id::text, delegation_id::text, \
       to_char(ask_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

/// 대기 줄에 시킨 사람을 적는다 — 부른 글에서 읽은 사람과 일을 시킨 사람이 같을 때만이고, 다르거나 모르면 표지만 남긴다.
const PRINCIPAL_SQL: &str = "update message l set shadow_principal_branch = 'wake', shadow_principal_id = ( \
       select d.requester_id from device_wait d join message c on c.id = d.call_id join account a on a.id = c.author_id \
        where d.line_id = l.id and d.requester_id = (case \
              when a.kind = 'human' and c.kind = 'user' then c.author_id \
              when c.shadow_principal_branch is not null then c.shadow_principal_id \
              else coalesce(c.shadow_principal_id, c.principal_account_id) end)) \
      where l.id = $1::uuid";

/// 대기 줄의 `deviceWait` 칸에 더한다 — 줄에 그 칸이 있을 때만.
const WAIT_MARK_SQL: &str = "update message set meta = jsonb_set(meta, '{wake,deviceWait}', (meta->'wake'->'deviceWait') || $2::jsonb) \
      where id = $1::uuid and jsonb_typeof(meta->'wake'->'deviceWait') = 'object'";

const LINE_MARK_SQL: &str = "update message set meta = jsonb_set(meta, '{wake}', (meta->'wake') || $2::jsonb) where id = $1::uuid";

/// 기다리는 줄 하나.
#[derive(Debug, Clone)]
struct Row {
    id: String,
    agent: String,
    channel: String,
    thread: String,
    call: String,
    line: String,
    work: Option<String>,
    requester: Option<String>,
    delegation: Option<String>,
    asked: bool,
    card: Option<String>,
    ask_due: bool,
    days: i64,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for Row {
    fn from_row(r: &'r sqlx::postgres::PgRow) -> sqlx::Result<Self> {
        use sqlx::Row as _;
        Ok(Row {
            id: r.try_get("id")?,
            agent: r.try_get("agent")?,
            channel: r.try_get("channel")?,
            thread: r.try_get("thread")?,
            call: r.try_get("call")?,
            line: r.try_get("line")?,
            work: r.try_get("work")?,
            requester: r.try_get("requester")?,
            delegation: r.try_get("delegation")?,
            asked: r.try_get("asked")?,
            card: r.try_get("card")?,
            ask_due: r.try_get("ask_due")?,
            days: r.try_get("days")?,
        })
    }
}

macro_rules! row {
    ($tail:literal) => {
        concat!(
            "select d.id::text as id, d.agent_id::text as agent, d.channel_id::text as channel, d.thread_root_id::text as thread, \
                    d.call_id::text as call, d.line_id::text as line, d.auth_work_id::text as work, d.requester_id::text as requester, \
                    d.delegation_id::text as delegation, d.asked, d.card_id::text as card, d.ask_at <= now() as ask_due, \
                    (extract(epoch from now() - d.created_at) / 86400)::int8 as days \
               from device_wait d where ",
            $tail
        )
    };
}

/// 살아 있는 것들 — (글·줄·스레드와 채널이 그대로인가, 에이전트가 켜져 있나, 시킨 사람의 계정이 살아 있나, 맡긴 일이 열려 있나).
const ALIVE_SQL: &str = "select \
       exists (select 1 from message c join message l on l.id = d.line_id and l.deleted_at is null \
                 join message r on r.id = d.thread_root_id and r.deleted_at is null \
                 join channel ch on ch.id = d.channel_id and ch.archived_at is null \
                where c.id = d.call_id and c.deleted_at is null), \
       exists (select 1 from account a where a.id = d.agent_id and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null), \
       exists (select 1 from account h where h.id = d.requester_id and h.kind = 'human' and h.deleted_at is null and h.disabled_at is null), \
       d.delegation_id is null or exists (select 1 from team_delegation t join team_delegation_item i on i.delegation_id = t.id \
                where t.id = d.delegation_id and t.notified_at is null and i.delegate_account_id = d.agent_id and i.outcome is null) \
     from device_wait d where d.id = $1::uuid";

/// 시작하지 않는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Gone,
    AgentOff,
    Requester,
    Closed,
    Canceled,
    Unknown,
    Devices,
    /// 주인이 물음에서 그만두기를 골랐다.
    Stopped,
}

impl Why {
    pub fn code(self) -> &'static str {
        match self {
            Why::Gone => "gone",
            Why::AgentOff => "agent_off",
            Why::Requester => "requester",
            Why::Closed => "closed",
            Why::Canceled => "canceled",
            Why::Unknown => "unknown",
            Why::Devices => "devices",
            Why::Stopped => "stopped",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Why::Gone => "부른 글이 지워졌거나 채널이 보관됐습니다",
            Why::AgentOff => "에이전트가 꺼져 있습니다",
            Why::Requester => "시킨 사람이 지금은 이 에이전트를 부를 수 없습니다",
            Why::Closed => "맡긴 일이 이미 닫혔습니다",
            Why::Canceled => "시킨 일이 멈췄습니다",
            Why::Unknown => "어느 일에서 온 부름인지 확인하지 못했습니다",
            Why::Devices => "기기 설정이 서로 달라 시작할 기기가 없습니다",
            Why::Stopped => "그만두기를 골랐습니다",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Start,
    Wait,
    End(Why),
}

/// 지금 시작해도 되나. 읽지 못하면 오류다 — 부르는 쪽은 시작하지 않고 다음 훑기가 다시 본다.
async fn judge(c: &mut PgConnection, r: &Row) -> sqlx::Result<Verdict> {
    let (place, agent, person, open): (bool, bool, bool, bool) = sqlx::query_as(ALIVE_SQL)
        .bind(&r.id)
        .fetch_one(&mut *c)
        .await?;
    let (Some(work), Some(requester)) = (&r.work, &r.requester) else {
        return Ok(Verdict::End(Why::Unknown));
    };
    for (ok, why) in [
        (place, Why::Gone),
        (agent, Why::AgentOff),
        (person, Why::Requester),
        (open, Why::Closed),
    ] {
        if !ok {
            return Ok(Verdict::End(why));
        }
    }
    match wake_origin::stopped(c, work).await.as_deref() {
        Some("false") => {}
        Some("true") => return Ok(Verdict::End(Why::Canceled)),
        _ => return Ok(Verdict::End(Why::Unknown)),
    }
    let sees: Option<bool> = sqlx::query_scalar(super::msg_read::visible_sql())
        .bind(requester)
        .bind(&r.channel)
        .fetch_optional(&mut *c)
        .await?;
    let facts = invoke_gate::invoke_facts_ordered(c, std::slice::from_ref(&r.agent)).await?;
    let ctx = invoke_gate::Ctx {
        caller_id: requester,
        channel_id: &r.channel,
        via: invoke_gate::Via::Mention,
        reply_grant_thread_id: None,
    };
    let may = match facts.first() {
        Some(f) => invoke_gate::may_invoke(c, f, &ctx).await?,
        None => false,
    };
    if sees != Some(true) || !may {
        return Ok(Verdict::End(Why::Requester));
    }
    // 스위치를 내린 동안은 다른 기기로 새지 않게 그대로 둔다.
    let on = dp::mode(&r.agent) == Some(Mode::On);
    Ok(
        match dp::target_of(c, &r.agent, &r.thread, Some(&r.line)).await? {
            Target::Nowhere(Nowhere::Conflict | Nowhere::OutsideOnly) => Verdict::End(Why::Devices),
            Target::Nowhere(Nowhere::Off) => Verdict::Wait,
            _ if !on || r.asked => Verdict::Wait,
            Target::Device(_) => Verdict::Start,
            Target::Anyone if dp::devices(c, &r.agent).await?.iter().any(|d| d.live) => {
                Verdict::Start
            }
            Target::Anyone => Verdict::Wait,
        },
    )
}

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!("device wait: {what} skipped ({})", crate::db_trace::kind(e));
}

fn lost(code: &str) -> Option<Rejection> {
    Some(Rejection {
        status: 409,
        code: code.into(),
        message: code.into(),
    })
}

struct Place<'a> {
    channel: &'a str,
    thread: &'a str,
    agent: &'a str,
}

/// 세우는 글의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Wake,
    Card,
    /// 시스템 줄 — 에이전트를 깨우지 않고, 그 에이전트가 일하는 중으로 읽히지 않는다.
    Notice,
}

/// 그 에이전트 이름으로 글 하나. `hook` 이 거절하면 글도 없다. 돌려주는 것은 글 id 와 알림을 받은 사람들.
async fn post(
    pool: &PgPool,
    at: Place<'_>,
    body: String,
    meta: Map<String, Value>,
    line: Line,
    hook: &dyn BeforeCommit,
) -> sqlx::Result<Option<(String, Vec<String>)>> {
    let audience = audience_for(pool, at.channel).await?.to_json();
    let is_dm = channel_is_dm(pool, at.channel).await?;
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: false,
    };
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(at.thread.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        meta,
        wake: line == Line::Wake,
        system: line == Line::Notice,
        server_notice: true,
        no_mentions: true,
        lane_cause: Some(at.thread.to_owned()),
        before_commit: Some(hook),
        ..Origin::default()
    };
    let out = post_in_tx(
        &st, at.channel, at.agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let Outcome::Posted { row, notified, .. } = out else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
        .map(|id| (id, notified)))
}

// ───────────────────────── 세우기 ─────────────────────────

#[derive(Debug)]
struct Park<'a> {
    agent: &'a str,
    call: &'a str,
    thread: &'a str,
    channel: &'a str,
}

impl BeforeCommit for Park<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        line: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let wakes: Vec<(bool, Option<String>)> = sqlx::query_as(LOCK_CALL_SQL)
                .bind(self.agent)
                .bind(self.call)
                .fetch_all(&mut **tx)
                .await?;
            if wakes.is_empty() || wakes.iter().any(|w| !w.0) {
                return Ok(lost("device_wait_moved"));
            }
            // 잠근 뒤 다시 본다 — 그 사이 기기가 켜졌으면 처음 깨움이 그대로 나간다.
            let to = dp::target_of(tx, self.agent, self.thread, Some(self.call)).await?;
            if to != Target::Nowhere(Nowhere::Off) {
                return Ok(lost("device_wait_moved"));
            }
            // 같은 글의 깨움이 여럿이면 일이 모두 같을 때만 그 일이다.
            let work = wakes[0]
                .1
                .clone()
                .filter(|w| wakes.iter().all(|x| x.1.as_ref() == Some(w)));
            sqlx::query(CLOSE_CALL_SQL)
                .bind(self.agent)
                .bind(self.call)
                .execute(&mut **tx)
                .await?;
            let (_, root, delegation, ask_at): (String, Option<String>, Option<String>, String) =
                sqlx::query_as(INSERT_SQL)
                    .bind(self.agent)
                    .bind(self.channel)
                    .bind(self.thread)
                    .bind(self.call)
                    .bind(line)
                    .bind(work)
                    .fetch_one(&mut **tx)
                    .await?;
            let mut mark =
                json!({ "wakeAt": ask_at, LINE_KEY: { "callId": self.call, "rootWorkId": root } });
            if let Some(d) = delegation {
                mark["delegationId"] = json!(d);
            }
            sqlx::query(LINE_MARK_SQL)
                .bind(line)
                .bind(mark)
                .execute(&mut **tx)
                .await?;
            sqlx::query(PRINCIPAL_SQL)
                .bind(line)
                .execute(&mut **tx)
                .await?;
            if let Some(w) = dp::written(tx, self.agent, self.thread, Some(self.call)).await? {
                w.carry_to(tx, self.agent, line).await?;
            }
            Ok(None)
        })
    }
}

/// 갈 수 있는 기기가 모두 꺼진 부름을 기다림으로 바꾼다.
async fn park(pool: &PgPool) -> sqlx::Result<()> {
    let due: Vec<(String, String, String, String)> =
        sqlx::query_as(due_sql()).fetch_all(pool).await?;
    for (agent, call, thread, channel) in &due {
        if dp::mode(agent) != Some(Mode::On) {
            continue;
        }
        let one = async {
            let to = {
                let mut c = pool.acquire().await?;
                dp::target_of(&mut c, agent, thread, Some(call)).await?
            };
            if to != Target::Nowhere(Nowhere::Off) {
                return Ok(());
            }
            let body = format!(
                "고른 기기가 꺼져 있어 기다립니다 — 켜지면 이 일을 시작합니다: harkroom://message/{call}"
            );
            let mut meta = Map::new();
            meta.insert("kind".into(), json!("wake"));
            meta.insert(
                "wake".into(),
                json!({ "wakeAt": iso_ms(now_ms()), "reason": body, LINE_KEY: {} }),
            );
            let hook = Park {
                agent,
                call,
                thread,
                channel,
            };
            let at = Place {
                channel,
                thread,
                agent,
            };
            post(pool, at, body, meta, Line::Wake, &hook)
                .await
                .map(|_| ())
        };
        if let Err(e) = one.await {
            skipped("park", &e);
        }
    }
    Ok(())
}

// ───────────────────────── 시작하거나 끝내기 ─────────────────────────

async fn fire(tx: &mut PgConnection, r: &Row, work: &str) -> sqlx::Result<()> {
    sqlx::query(
        "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'wake')",
    )
    .bind(&r.agent)
    .bind(&r.line)
    .execute(&mut *tx)
    .await?;
    let stamp = wake_origin::waited(work);
    wake_write::along_one(tx, &r.line, &r.agent, &stamp).await?;
    super::delegation_thread::stamp_wake_line(tx, &r.line, &r.agent).await;
    super::light_work::wake_fired(tx, &r.line, &r.agent).await;
    sqlx::query("update device_wait set fired_at = now() where id = $1::uuid")
        .bind(&r.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(LINE_MARK_SQL)
        .bind(&r.line)
        .bind(json!({ "firedAt": iso_ms(now_ms()) }))
        .execute(&mut *tx)
        .await?;
    announce_updated(tx, &r.line).await?;
    crate::write::emit_event(
        tx,
        &json!({ "type": "inbox.updated", "accountId": r.agent }),
    )
    .await
    .map(|_| ())
}

/// 대기 줄에 닫힌 시각을 적고, 맡긴 일이면 돌려주고, 화면에 알린다. 사람이 멈춘 일이면 맡긴 쪽을 깨우지 않는다.
async fn close_line(tx: &mut PgConnection, r: &Row, why: Why) -> sqlx::Result<()> {
    sqlx::query(WAIT_MARK_SQL)
        .bind(&r.line)
        .bind(json!({ "ended": why.code() }))
        .execute(&mut *tx)
        .await?;
    let mut out = wake_preempt::Preempted::default();
    turn_settle::closed_wakes(tx, vec![(None, r.line.clone())], &mut out).await?;
    if let (Some(d), false) = (&r.delegation, why == Why::Canceled) {
        turn_settle::give_back(tx, d, &r.agent, &mut out).await?;
    }
    wake_preempt::announce(tx, &out).await
}

const END_SQL: &str = "update device_wait set ended_at = now(), ended_how = $2 \
      where id = $1::uuid and fired_at is null and ended_at is null";

#[derive(Debug)]
struct End<'a> {
    row: &'a Row,
    why: Why,
    /// 그만두기를 고른 주인 — 열린 물음의 답도 끝과 같은 tx 에서 적는다.
    by: Option<&'a str>,
}

impl End<'_> {
    /// 끝을 적는다. 그 사이 시작했거나 닫혔으면 아무것도 적지 않고 `false` 다.
    async fn write(&self, tx: &mut PgConnection) -> sqlx::Result<bool> {
        let n = sqlx::query(END_SQL)
            .bind(&self.row.id)
            .bind(self.why.code())
            .execute(&mut *tx)
            .await?;
        if n.rows_affected() == 0 {
            return Ok(false);
        }
        if let Some(who) = self.by {
            settle_by(tx, self.row, who, OPTION_STOP, true).await?;
        }
        close_line(tx, self.row, self.why).await?;
        Ok(true)
    }
}

impl BeforeCommit for End<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        _message: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            Ok(if self.write(tx).await? {
                None
            } else {
                lost("device_wait_over")
            })
        })
    }
}

/// 시작하지 않기로 하고 스레드에 알린다 — 알림과 끝이 같은 tx 다. 알릴 수 없는 곳(지워진 스레드)이면 끝만 적는다.
/// 여기서 닫았으면 `true`, 그 사이 시작했거나 이미 닫혔으면 `false` 다.
async fn end(pool: &PgPool, row: &Row, why: Why, by: Option<&str>) -> sqlx::Result<bool> {
    let hook = End { row, why, by };
    let body = format!(
        "기다리던 일을 시작하지 않습니다 — {}: harkroom://message/{}",
        why.text(),
        row.call
    );
    let mut meta = Map::new();
    meta.insert(
        "deviceWaitEnded".into(),
        json!({ "lineId": row.line, "callId": row.call, "why": why.code() }),
    );
    let at = Place {
        channel: &row.channel,
        thread: &row.thread,
        agent: &row.agent,
    };
    if let Ok(Some(_)) = post(pool, at, body, meta, Line::Notice, &hook).await {
        return Ok(true);
    }
    let mut tx = pool.begin().await?;
    let closed = hook.write(&mut tx).await?;
    tx.commit().await?;
    Ok(closed)
}

/// 기다리는 줄 하나를 본다.
async fn step(pool: &PgPool, id: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let row: Option<Row> = sqlx::query_as(row!(
        "d.id = $1::uuid and d.fired_at is null and d.ended_at is null for update skip locked"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(());
    };
    let verdict = judge(&mut tx, &row).await?;
    if let (Verdict::Start, Some(work)) = (verdict, &row.work) {
        fire(&mut tx, &row, work).await?;
        return tx.commit().await;
    }
    tx.rollback().await?;
    match verdict {
        Verdict::End(why) => end(pool, &row, why, None).await.map(|_| ()),
        _ if row.card.is_none() && row.ask_due && dp::mode(&row.agent) == Some(Mode::On) => {
            ask(pool, &row).await
        }
        _ => Ok(()),
    }
}

/// 깨웠지만 나가지 않은 채 기기가 다시 꺼진 줄을 기다림으로 되돌린다 — 오래 뒤에 확인 없이 시작하지 않게 한다.
async fn take_back(pool: &PgPool) -> sqlx::Result<()> {
    const STALE_SQL: &str = row!(
        "d.fired_at < now() - interval '1 minute' and d.ended_at is null \
           and exists (select 1 from wake w where w.account_id = d.agent_id and w.message_id = d.line_id and w.state = 'pending') \
         order by d.fired_at limit 100"
    );
    let rows: Vec<Row> = sqlx::query_as(STALE_SQL).fetch_all(pool).await?;
    for r in &rows {
        if dp::mode(&r.agent) != Some(Mode::On) {
            continue;
        }
        let one = async {
            let mut tx = pool.begin().await?;
            let wakes: Vec<(bool, Option<String>)> = sqlx::query_as(LOCK_CALL_SQL)
                .bind(&r.agent)
                .bind(&r.line)
                .fetch_all(&mut *tx)
                .await?;
            let unsent = !wakes.is_empty() && wakes.iter().all(|w| w.0);
            if !unsent
                || dp::target_of(&mut tx, &r.agent, &r.thread, Some(&r.line)).await?
                    != Target::Nowhere(Nowhere::Off)
            {
                return Ok(());
            }
            sqlx::query(CLOSE_CALL_SQL)
                .bind(&r.agent)
                .bind(&r.line)
                .execute(&mut *tx)
                .await?;
            sqlx::query("update device_wait set fired_at = null where id = $1::uuid")
                .bind(&r.id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("update message set meta = (meta #- '{wake,firedAt}') #- '{wake,deviceWait,moved}' where id = $1::uuid")
                .bind(&r.line)
                .execute(&mut *tx)
                .await?;
            announce_updated(&mut tx, &r.line).await?;
            tx.commit().await
        };
        if let Err(e) = one.await {
            skipped("take back", &e);
        }
    }
    Ok(())
}

// ───────────────────────── 물음 ─────────────────────────

/// 다음에 물을 때를 미룬다 — 대기 줄의 `wakeAt` 도 같은 tx 에서 고치고 화면에 알린다.
async fn ask_later(tx: &mut PgConnection, id: &str, line: &str, days: i32) -> sqlx::Result<()> {
    let at: String = sqlx::query_scalar(
        "update device_wait set ask_at = now() + make_interval(days => $2) where id = $1::uuid \
         returning to_char(ask_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .bind(id)
    .bind(days)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(LINE_MARK_SQL)
        .bind(line)
        .bind(json!({ "wakeAt": at }))
        .execute(&mut *tx)
        .await?;
    announce_updated(tx, line).await
}

/// 지금 답할 사람 — 그 에이전트의 살아 있는 주인.
pub(super) async fn owner_of(c: &mut PgConnection, agent: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "select o.id::text from agent_config g join account o on o.id = g.owner_account_id \
          where g.account_id = $1::uuid and o.kind = 'human' and o.deleted_at is null and o.disabled_at is null",
    )
    .bind(agent)
    .fetch_optional(c)
    .await
}

pub(super) async fn sees(c: &mut PgConnection, who: &str, channel: &str) -> sqlx::Result<bool> {
    let v: Option<bool> = sqlx::query_scalar(super::msg_read::visible_sql())
        .bind(who)
        .bind(channel)
        .fetch_optional(c)
        .await?;
    Ok(v == Some(true))
}

/// 이 부름에 적은 기기를 풀면 갈 곳이 생기나 — 「여기서만」 은 풀리지 않는다.
async fn can_release(c: &mut PgConnection, r: &Row) -> sqlx::Result<bool> {
    Ok(!matches!(
        dp::target_of(c, &r.agent, &r.thread, None).await?,
        Target::Nowhere(_)
    ))
}

#[derive(Debug)]
struct Ask<'a>(&'a Row);

impl BeforeCommit for Ask<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        card: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let n = sqlx::query(
                "update device_wait set asked = true, card_id = $2::uuid \
                  where id = $1::uuid and card_id is null and fired_at is null and ended_at is null and ask_at <= now()",
            )
            .bind(&self.0.id)
            .bind(card)
            .execute(&mut **tx)
            .await?;
            Ok(if n.rows_affected() == 0 {
                lost("device_wait_over")
            } else {
                None
            })
        })
    }
}

async fn ask(pool: &PgPool, r: &Row) -> sqlx::Result<()> {
    let (owner, release) = {
        let mut c = pool.acquire().await?;
        let owner = match owner_of(&mut c, &r.agent).await? {
            Some(o) if sees(&mut c, &o, &r.channel).await? => Some(o),
            _ => None,
        };
        (owner, can_release(&mut c, r).await?)
    };
    let Some(owner) = owner else {
        // 물을 사람이 없어도 답 없이 시작하지 않는다. 하루 뒤에 다시 본다.
        let mut tx = pool.begin().await?;
        let n = sqlx::query(
            "update device_wait set asked = true \
              where id = $1::uuid and card_id is null and fired_at is null and ended_at is null and ask_at <= now()",
        )
        .bind(&r.id)
        .execute(&mut *tx)
        .await?;
        if n.rows_affected() > 0 {
            ask_later(&mut tx, &r.id, &r.line, 1).await?;
        }
        tx.commit().await?;
        eprintln!("device wait: not asked (no owner to ask)");
        return Ok(());
    };
    let mut options = vec![
        json!({ "id": OPTION_KEEP, "label": "계속 기다리기", "hint": "기기가 켜지면 시작합니다. 7일 뒤에도 꺼져 있으면 다시 묻습니다" }),
    ];
    if release {
        options.push(json!({ "id": OPTION_RELEASE, "label": "다른 기기에서 시작", "hint": "이 일에 고른 기기를 풀고, 켜져 있는 기기에서 시작합니다. 켜진 기기가 없으면 먼저 켜지는 기기에서 시작합니다" }));
    }
    options.push(
        json!({ "id": OPTION_STOP, "label": "그만두기", "hint": "이 일을 시작하지 않고, 맡긴 일이면 맡긴 쪽에 알립니다" }),
    );
    let Value::Object(meta) = json!({
        "kind": "ask",
        "ask": { "options": options, "to": { "kind": "account", "accountId": owner }, "prompt": "어떻게 할까요?" },
        CARD_KEY: { "lineId": r.line, "callId": r.call, "days": r.days },
    }) else {
        return Ok(());
    };
    let body = format!(
        "고른 기기를 {}일 기다렸지만 아직 시작하지 못한 일이 있습니다. 답하기 전에는 기기가 켜져도 시작하지 않습니다.\nharkroom://message/{}",
        r.days, r.call
    );
    let at = Place {
        channel: &r.channel,
        thread: &r.thread,
        agent: &r.agent,
    };
    if let Some((card, notified)) = post(pool, at, body, meta, Line::Card, &Ask(r)).await?
        && !notified.contains(&owner)
    {
        sqlx::query(super::permission_card::enqueue_ask_push_sql())
            .bind(&owner)
            .bind(&card)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 답이 없는 물음을 닫는다. 이미 답했거나 닫혔으면 그대로 둔다.
async fn expire(tx: &mut PgConnection, card: &str) -> sqlx::Result<()> {
    let n = sqlx::query(
        "update message set meta = jsonb_set(jsonb_set(meta, '{ask,closedAt}', to_jsonb(now())), '{ask,closedReason}', '\"expired\"') \
          where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null",
    )
    .bind(card)
    .execute(&mut *tx)
    .await?;
    if n.rows_affected() > 0 {
        announce_updated(tx, card).await?;
    }
    Ok(())
}

/// 물음이 필요 없어졌거나(끝남·깨움) 답 없이 닫히거나 지워진 카드를 맞춘다. 뒤의 것은 하루 뒤에 다시 묻고, 그동안 시작하지 않는다.
async fn settle_cards(pool: &PgPool) -> sqlx::Result<()> {
    let over: Vec<(String, String)> = sqlx::query_as(
        "select id::text, card_id::text from device_wait where card_id is not null and (ended_at is not null or fired_at is not null) limit 100",
    )
    .fetch_all(pool)
    .await?;
    for (id, card) in &over {
        let mut tx = pool.begin().await?;
        sqlx::query("update device_wait set card_id = null where id = $1::uuid")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        expire(&mut tx, card).await?;
        tx.commit().await?;
    }
    let dropped: Vec<(String, String, String)> = sqlx::query_as(
        "select d.id::text, d.line_id::text, d.card_id::text from device_wait d join message m on m.id = d.card_id \
          where d.asked and d.fired_at is null and d.ended_at is null \
            and (m.deleted_at is not null or (m.meta->'ask'->>'closedAt' is not null and m.meta->'ask'->>'answeredWith' is null)) \
          limit 100",
    )
    .fetch_all(pool)
    .await?;
    for (id, line, card) in &dropped {
        let mut tx = pool.begin().await?;
        let n = sqlx::query(
            "update device_wait set card_id = null \
              where id = $1::uuid and card_id = $2::uuid and fired_at is null and ended_at is null",
        )
        .bind(id)
        .bind(card)
        .execute(&mut *tx)
        .await?;
        if n.rows_affected() > 0 {
            ask_later(&mut tx, id, line, 1).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

const ANSWER_SQL: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(meta, '{ask,answeredWith}', to_jsonb($2::text)), \
            '{ask,answeredBy}', to_jsonb($3::text)), '{ask,answeredAt}', to_jsonb(now())) \
      where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null \
        and meta->'ask'->'options' @> jsonb_build_array(jsonb_build_object('id', $2::text)) returning id::text";

/// 답의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    /// 이 물음이 아니다.
    NotMine,
    Forbidden,
    /// 이미 답했거나 닫혔거나, 그 사이 기다림이 끝났다.
    Over,
    /// 풀어도 갈 기기가 없다 — 「여기서만」 이 걸려 있다.
    CannotRelease,
    Done,
}

/// 답 하나를 적용한다. `session` 은 사람의 로그인 세션인가다.
pub async fn decide(
    pool: &PgPool,
    who: &str,
    session: bool,
    card: &str,
    option: &str,
) -> sqlx::Result<Answered> {
    let mut tx = pool.begin().await?;
    let row: Option<Row> = sqlx::query_as(row!("d.card_id = $1::uuid for update"))
        .bind(card)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(row) = row else {
        return Ok(Answered::NotMine);
    };
    if !session
        || owner_of(&mut tx, &row.agent).await?.as_deref() != Some(who)
        || !sees(&mut tx, who, &row.channel).await?
    {
        return Ok(Answered::Forbidden);
    }
    let open: bool = sqlx::query_scalar(
        "select asked and fired_at is null and ended_at is null from device_wait where id = $1::uuid",
    )
    .bind(&row.id)
    .fetch_one(&mut *tx)
    .await?;
    if !open {
        return Ok(Answered::Over);
    }
    if option == OPTION_RELEASE && !can_release(&mut tx, &row).await? {
        return Ok(Answered::CannotRelease);
    }
    let wrote: Option<String> = sqlx::query_scalar(ANSWER_SQL)
        .bind(card)
        .bind(option)
        .bind(who)
        .fetch_optional(&mut *tx)
        .await?;
    if wrote.is_none() {
        return Ok(Answered::Over);
    }
    if option == OPTION_STOP {
        // 답과 끝은 `end` 의 한 tx 에서 적는다 — 그 사이 시작했으면 답도 남지 않는다.
        tx.rollback().await?;
        return Ok(if end(pool, &row, Why::Stopped, Some(who)).await? {
            Answered::Done
        } else {
            Answered::Over
        });
    }
    if option == OPTION_RELEASE {
        sqlx::query(
            "delete from turn_device_pick where agent_id = $1::uuid and message_id = $2::uuid",
        )
        .bind(&row.agent)
        .bind(&row.line)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("update device_wait set asked = false, card_id = null where id = $1::uuid")
        .bind(&row.id)
        .execute(&mut *tx)
        .await?;
    ask_later(&mut tx, &row.id, &row.line, 7).await?;
    announce_updated(&mut tx, card).await?;
    tx.commit().await?;
    Ok(Answered::Done)
}

/// 기다리는 줄 `line` 의 일을 기기 `device` 에서 지금 시작한다. 이 일에 고른 기기만 바꾸고 설정은 그대로다.
/// 시작해도 되는지는 기기가 켜져 시작할 때와 똑같이 다시 본다. 이어지는 근거도 처음 시킨 일이다.
pub(super) async fn start_on(
    pool: &PgPool,
    who: &str,
    line: &str,
    device: &str,
) -> sqlx::Result<Did> {
    let mut tx = pool.begin().await?;
    let row = match open_line(&mut tx, who, line).await? {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    if dp::mode(&row.agent) != Some(Mode::On) {
        return Ok(Did::PickOff);
    }
    // 「여기서만」 인 기기가 막 켜졌어도 다른 기기로는 옮기지 않는다.
    let prefs = dp::prefs(&mut tx, &row.agent, Some(&row.thread)).await?;
    if [&prefs.agent, &prefs.thread]
        .into_iter()
        .flatten()
        .any(|p| p.only)
        || !can_release(&mut tx, &row).await?
    {
        return Ok(Did::Fixed);
    }
    match dp::devices(&mut tx, &row.agent)
        .await?
        .iter()
        .find(|d| d.id == device)
    {
        None => return Ok(Did::Unavailable),
        Some(d) if !d.live => return Ok(Did::DeviceOff),
        Some(_) => {}
    }
    sqlx::query("delete from turn_device_pick where agent_id = $1::uuid and message_id = $2::uuid")
        .bind(&row.agent)
        .bind(&row.line)
        .execute(&mut *tx)
        .await?;
    dp::write(
        &mut tx,
        &row.agent,
        &row.line,
        &[device.to_owned()],
        who,
        who,
        None,
    )
    .await?;
    settle_by(&mut tx, &row, who, OPTION_RELEASE, false).await?;
    let now = Row {
        asked: false,
        card: None,
        ..row.clone()
    };
    match (judge(&mut tx, &now).await?, &row.work) {
        (Verdict::Start, Some(work)) => {
            sqlx::query(WAIT_MARK_SQL)
                .bind(&row.line)
                .bind(json!({ "moved": true }))
                .execute(&mut *tx)
                .await?;
            fire(&mut tx, &now, work).await?;
            tx.commit().await?;
            Ok(Did::Done)
        }
        (Verdict::End(why), _) => {
            tx.rollback().await?;
            end(pool, &row, why, None).await?;
            Ok(Did::Over)
        }
        _ => Ok(Did::DeviceOff),
    }
}

/// 기다리는 줄 `line` 의 일을 그만둔다.
pub(super) async fn stop(pool: &PgPool, who: &str, line: &str) -> sqlx::Result<Did> {
    let mut tx = pool.begin().await?;
    let row = match open_line(&mut tx, who, line).await? {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    tx.rollback().await?;
    if end(pool, &row, Why::Stopped, Some(who)).await? {
        return Ok(Did::Done);
    }
    // 그 사이 시작했거나 닫혔다 — 멈춘 것으로 답하지 않는다.
    let mut c = pool.acquire().await?;
    Ok(match open_line(&mut c, who, line).await? {
        Err(no) => no,
        Ok(_) => Did::Over,
    })
}

/// 그 줄을 잠그고 주인의 것이며 아직 기다리는지 본다.
async fn open_line(tx: &mut PgConnection, who: &str, line: &str) -> sqlx::Result<Result<Row, Did>> {
    let row: Option<Row> = sqlx::query_as(row!("d.line_id = $1::uuid for update"))
        .bind(line)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(row) = row else {
        return Ok(Err(Did::NoLine));
    };
    if owner_of(tx, &row.agent).await?.as_deref() != Some(who)
        || !sees(tx, who, &row.channel).await?
    {
        return Ok(Err(Did::Forbidden));
    }
    let (fired, ended): (bool, bool) = sqlx::query_as(
        "select fired_at is not null, ended_at is not null from device_wait where id = $1::uuid",
    )
    .bind(&row.id)
    .fetch_one(&mut *tx)
    .await?;
    Ok(if ended {
        Err(Did::Over)
    } else if fired {
        Err(Did::Started)
    } else {
        Ok(row)
    })
}

/// 열린 물음이 있으면 누른 것과 같은 답으로 닫는다 — 같은 일을 두 번 묻지 않는다.
/// 물음에 그 선택지가 없었으면 답 없이 닫는다. 열린 채 두면 아무도 답하거나 닫지 못한다.
async fn settle_by(
    tx: &mut PgConnection,
    row: &Row,
    who: &str,
    option: &str,
    asked: bool,
) -> sqlx::Result<()> {
    if let Some(card) = &row.card {
        let wrote: Option<String> = sqlx::query_scalar(ANSWER_SQL)
            .bind(card)
            .bind(option)
            .bind(who)
            .fetch_optional(&mut *tx)
            .await?;
        if wrote.is_some() {
            announce_updated(tx, card).await?;
        } else {
            expire(tx, card).await?;
        }
    }
    sqlx::query("update device_wait set asked = $2, card_id = null where id = $1::uuid")
        .bind(&row.id)
        .bind(asked)
        .execute(&mut *tx)
        .await
        .map(|_| ())
}

/// 이 스레드에서 시작을 기다리는 에이전트 — 가장 먼저 기다린 것.
pub async fn waiting_in(c: &mut PgConnection, thread: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "select agent_id::text from device_wait \
          where thread_root_id = $1::uuid and fired_at is null and ended_at is null order by created_at, id limit 1",
    )
    .bind(thread)
    .fetch_optional(c)
    .await
}

/// 카드에 온 답이 이 물음의 것이면 여기서 끝낸다. 아니면 `None`.
pub(super) async fn answer(
    st: &AskState,
    me: &Account,
    auth: &Auth,
    card: &str,
    option: &str,
) -> Option<Response> {
    if !ready() {
        return None;
    }
    let session = super::decide_routes::human_session(me, auth);
    let no = |s, code, msg| Some(json_err(s, code, msg));
    match decide(&st.write, &me.id, session, card, option).await {
        Ok(Answered::NotMine) => None,
        Ok(Answered::Forbidden) => no(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only the owner can answer, from a signed-in app",
        ),
        Ok(Answered::Over) => no(
            StatusCode::CONFLICT,
            "already_answered",
            "this question is already settled",
        ),
        Ok(Answered::CannotRelease) => no(
            StatusCode::CONFLICT,
            "device_outside_only",
            "this agent or thread is fixed to one device",
        ),
        Ok(Answered::Done) => match message_by_id(&st.write, card).await {
            Ok(Some(row)) => Some(ok_json(row)),
            Ok(None) => no(StatusCode::NOT_FOUND, "not_found", "message not found"),
            Err(e) => Some(internal(e)),
        },
        Err(e) => Some(internal(e)),
    }
}

/// 한 번 훑는다 — 예약 루프가 문지기 안에서 부른다.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    if !ready() {
        return Ok(());
    }
    take_back(pool).await?;
    park(pool).await?;
    let open: Vec<String> = sqlx::query_scalar(
        "select id::text from device_wait where fired_at is null and ended_at is null order by created_at, id",
    )
    .fetch_all(pool)
    .await?;
    for id in &open {
        if let Err(e) = step(pool, id).await {
            skipped("step", &e);
        }
    }
    settle_cards(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_its_own_word() {
        let all = [
            Why::Gone,
            Why::AgentOff,
            Why::Requester,
            Why::Closed,
            Why::Canceled,
            Why::Unknown,
            Why::Devices,
            Why::Stopped,
        ];
        let codes: HashSet<_> = all.iter().map(|w| w.code()).collect();
        let texts: HashSet<_> = all.iter().map(|w| w.text()).collect();
        assert_eq!((codes.len(), texts.len()), (all.len(), all.len()));
    }
}
