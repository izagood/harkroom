//! 사람 카드로 스위치를 바꾼다 — 예행(정한 계정에만 만료까지), 전체 켜기, 끄기. 표는 `switch_request`·`switch_canary`(353).
//!
//! - 에이전트는 `switch.change` 로 청하기만 한다([`ask`]). 청할 수 있는 이는 시험을 여는 목록([`trial::OPENERS_ENV`])과 같다.
//! - **켜는 것은 사람이다.** 청한 에이전트의 소유자이면서 워크스페이스 역할이 `owner` 인 사람의 로그인 세션이 카드를 눌러야 한다([`answer`]).
//!   이 종류는 묶음·거울·글 승인·보통 답 길이 허락하지 못한다([`super::owner_ask::is_kind`]). 거절은 예전 길이 받는다.
//! - 쓰는 값은 요청 줄에 적어 둔 것뿐이다. 누를 때 오는 것은 선택지 이름 하나다.
//! - 누르면 한 트랜잭션에서: 스위치 잠금 → 요청 줄 잠금 → 사람·에이전트·카드 글·지금 값·순서를 DB 에서 다시 본다 → 표 쓰기 → 기록 → 카드 답.
//!   하나라도 다르면 모두 되돌리고, 낡은 카드는 닫는다.
//! - 끄기는 줄을 지우지 않고 기본값을 적는다. 줄을 지우면 env 값으로 돌아간다.
//! - 순서는 [`super::switch_order`], 읽기는 [`super::switches`] 가 맡는다.
//! - 장치 env [`DEVICE_ENV`] 가 꺼져 있으면 청하기와 승인을 거절하고 예행 줄도 읽지 않는다. 카드로 적은 전체 값은 남는다.
use super::ask::{AskState, Outcome as Answered, ok_json, record_permission_answer};
use super::ask_sync::announce_updated;
use super::card_state::terminal_refusal;
use super::decide_approve as da;
use super::decide_core as dc;
use super::decide_routes::{Taken, human_session};
use super::merge_approval_peek::sha256_hex;
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
    channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::msg_read::message_by_id;
use super::permission_card as pc;
use super::setting_judge::{Turn, place};
use super::switch_order::{Canary, Change, No, Op, State, plan, related, tied};
use super::switch_trial as trial;
use super::switches;
use crate::auth::{Account, Auth};
use crate::directory::{internal, json_err};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// `permission_request.kind`.
pub const KIND: &str = "switch";
/// 장치의 기동 스위치 — `on` 만 켬이다. 프로세스에서 한 번 읽는다.
pub const DEVICE_ENV: &str = "HARKROOM_SWITCH_CARD";
/// 예행의 상한.
pub const MAX_CANARY_HOURS: i64 = 14 * 24;
pub const MAX_CANARY_ACCOUNTS: usize = 16;
/// 까닭 글자 수의 상한.
pub const MAX_REASON: usize = 200;
/// 한 에이전트가 기다리게 할 수 있는 카드. 끄기 카드는 세지도 막지도 않는다.
const MAX_OPEN: i64 = 5;
const APPROVE: &str = "approve_once";

/// 이 길이 더 쓰는 것. 전부는 [`needed`] 다.
const PRIVILEGES: &[(&str, &str)] = &[
    ("switch_request", "SELECT"),
    ("switch_request", "INSERT"),
    ("switch_canary", "SELECT"),
    ("switch_canary", "INSERT"),
    ("switch_canary", "UPDATE"),
    ("switch_canary", "DELETE"),
    ("switch_value", "SELECT"),
    ("switch_value", "INSERT"),
    ("switch_value", "UPDATE"),
    ("switch_trial", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.role", "SELECT"),
    ("account.handle", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("permission_request", "SELECT"),
];

/// (표나 시퀀스, 권한)들.
pub(super) type Needs = Vec<(&'static str, &'static str)>;

/// 카드를 세우고 누르는 데 쓰기 역할이 가져야 하는 것 전부 — (표, 시퀀스). 하나라도 없으면 [`enable`] 을 부르지 않는다.
/// 함께 쓰는 길이 읽는 표는 적지 않는다 — 쓰기 역할의 읽기는 `pg_read_all_data` 다([`crate::write::REQUIRED_PRIVILEGES`]).
pub fn needed() -> (Needs, Needs) {
    needed_with(PRIVILEGES)
}

/// 카드를 세우고 누르는 길이 함께 쓰는 권한에 `own` 을 더한 것.
pub(super) fn needed_with(own: &[(&'static str, &'static str)]) -> (Needs, Needs) {
    use super::{ask, wake_only, wake_write};
    let tables = [
        own,
        pc::REQUEST_WRITE_PRIVILEGES,
        pc::LINK_PUSH_PRIVILEGES,
        da::APPROVE_PRIVILEGES,
        ask::ASK_PRIVILEGES,
        wake_write::WAKE_WRITE_PRIVILEGES,
        wake_only::WAKE_ONLY_ON_PRIVILEGES,
    ];
    let sequences = [
        ask::ASK_SEQUENCE_PRIVILEGES,
        wake_write::WAKE_ALONE_SEQUENCES,
    ];
    (tables.concat(), sequences.concat())
}

pub fn device_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| trial::parse_device(std::env::var(DEVICE_ENV).ok().as_deref()))
}

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 쓰기 권한이 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 카드를 세우고 누를 수 있는가 — 장치가 켜져 있고, 쓸 권한이 있고, 예행 줄을 읽고 있다.
pub fn open() -> bool {
    device_on() && READY.load(Ordering::Acquire) && switches::canary_read()
}

fn closed_code() -> &'static str {
    if device_on() {
        "switch_card_not_ready"
    } else {
        "switch_card_off"
    }
}

/// 이 스위치를 카드가 맡고 있는가 — 순서로 묶였거나 예행 중이다. 그러면 시험을 열 수 없다.
pub async fn manages(conn: &mut PgConnection, key: &str) -> sqlx::Result<bool> {
    if !open() {
        return Ok(false);
    }
    if tied(key) {
        return Ok(true);
    }
    sqlx::query_scalar(
        "select exists (select 1 from switch_canary where key = $1 and expires_at > now())",
    )
    .bind(key)
    .fetch_one(conn)
    .await
}

// ───────────────────────── 지금 모습 ─────────────────────────

/// 순서 표에 있는 스위치 전부를 DB 에서 읽는다. 메모리 사본은 최대 30초 낡아서 쓰지 않는다.
async fn state(conn: &mut PgConnection) -> sqlx::Result<State> {
    let all: Vec<(String, String)> =
        sqlx::query_as("select key, value from switch_value where scope = 'all'")
            .fetch_all(&mut *conn)
            .await?;
    let all: HashMap<String, String> = all.into_iter().collect();
    let lines: Vec<(String, String, String, i64)> = sqlx::query_as(
        "select c.key, c.account_id::text, c.value, (extract(epoch from c.expires_at) * 1000)::int8 \
           from switch_canary c join account a on a.id = c.account_id and a.deleted_at is null \
          where c.expires_at > now()",
    )
    .fetch_all(conn)
    .await?;
    let mut out = State::default();
    for r in super::switch_order::ROWS {
        if let Some(sw) = switches::find(r.key) {
            let (v, from) = switches::all_value(sw, all.get(sw.key).map(String::as_str));
            out.all.insert(sw.key, (v, Some(from)));
        }
    }
    for (key, account, value, until) in lines {
        if let Some(sw) = switches::find(&key)
            && let Some(value) = switches::accept(sw, &value)
        {
            out.canary
                .insert((sw.key, account), Canary { value, until });
        }
    }
    Ok(out)
}

/// 이 스위치와 이어진 것 전부의 값·온 곳·예행 줄 — 카드의 「전」 이다.
fn before_json(s: &State, key: &str) -> Value {
    let scope = related(key);
    let all: Map<String, Value> = s
        .all
        .iter()
        .filter(|(k, _)| scope.contains(*k))
        .map(|(k, v)| {
            let from = v.1.map(super::switch_order::Source::code);
            ((*k).to_owned(), json!({ "value": v.0, "from": from }))
        })
        .collect();
    let canary: Vec<Value> = s
        .canary
        .iter()
        .filter(|(k, _)| scope.contains(k.0))
        .map(|(k, c)| json!({ "key": k.0, "accountId": k.1, "value": c.value, "until": iso_ms(c.until) }))
        .collect();
    json!({ "all": all, "canary": canary })
}

fn change_json(c: &Change) -> Value {
    let all: Vec<Value> = c
        .all
        .iter()
        .map(|(k, old, from, new)| json!({ "key": k, "before": old, "from": from.map(super::switch_order::Source::code), "after": new }))
        .collect();
    let dropped: Vec<Value> = c
        .dropped
        .iter()
        .map(|(k, a, v, u)| json!({ "key": k, "accountId": a, "value": v, "until": iso_ms(*u) }))
        .collect();
    let canary: Vec<Value> = c
        .canary
        .iter()
        .map(|(k, a, old, new, u)| json!({ "key": k, "accountId": a, "before": old, "after": new, "until": iso_ms(*u) }))
        .collect();
    json!({ "all": all, "droppedCanaries": dropped, "canaries": canary })
}

fn op_json(op: &Op) -> Value {
    match op {
        Op::Canary {
            key,
            value,
            accounts,
            until,
        } => {
            json!({ "op": "canary", "key": key, "value": value, "accounts": accounts, "until": until })
        }
        Op::All { key, value } => json!({ "op": "on", "key": key, "value": value }),
        Op::Off { key, dependents } => {
            json!({ "op": "off", "key": key, "withDependents": dependents })
        }
    }
}

/// 요청 줄의 글자 → 바꿀 것. 서버가 적은 것이라 꼴이 다르면 없는 것으로 본다.
fn op_of(v: &Value) -> Option<Op> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let key = text("key")?;
    Some(match v.get("op")?.as_str()? {
        "canary" => Op::Canary {
            key,
            value: text("value")?,
            accounts: serde_json::from_value(v.get("accounts")?.clone()).ok()?,
            until: v.get("until")?.as_i64()?,
        },
        "on" => Op::All {
            key,
            value: text("value")?,
        },
        "off" => Op::Off {
            key,
            dependents: v.get("withDependents")?.as_bool()?,
        },
        _ => return None,
    })
}

// ───────────────────────── 지나는 조건 ─────────────────────────

/// 거절이거나 DB 오류다.
enum Stop {
    Db(sqlx::Error),
    No(&'static str),
}

impl From<sqlx::Error> for Stop {
    fn from(e: sqlx::Error) -> Self {
        Stop::Db(e)
    }
}

impl From<No> for Stop {
    fn from(n: No) -> Self {
        Stop::No(n.code())
    }
}

/// 이 에이전트의 카드를 누를 사람 — 소유자이고 역할이 `owner` 이고 살아 있는 계정일 때만.
pub(super) async fn presser(conn: &mut PgConnection, agent: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "select o.id::text from agent_config c join account a on a.id = c.account_id \
           join account o on o.id = c.owner_account_id \
          where c.account_id = $1::uuid and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
            and o.kind = 'human' and o.role = 'owner' and o.deleted_at is null and o.disabled_at is null",
    )
    .bind(agent)
    .fetch_optional(conn)
    .await
}

struct Checked {
    change: Change,
    before: Value,
    digest: String,
    /// 예행 계정 id → 핸들.
    names: HashMap<String, String>,
}

/// 지금 DB 의 모습으로 이 변경을 다시 본다. 세울 때와 누를 때가 같이 쓴다.
async fn check(conn: &mut PgConnection, agent: &str, op: &Op) -> Result<(Checked, String), Stop> {
    if !trial::device()
        .openers
        .contains(&agent.to_ascii_lowercase())
    {
        return Err(Stop::No("not_opener"));
    }
    let owner = presser(&mut *conn, agent)
        .await?
        .ok_or(Stop::No("no_owner_to_ask"))?;
    let s = state(&mut *conn).await?;
    let change = plan(&s, op)?;
    let scope: Vec<&str> = related(op.key()).into_iter().collect();
    let trying: bool = sqlx::query_scalar(
        "select exists (select 1 from switch_trial where status = 'open' and key = any($1))",
    )
    .bind(&scope)
    .fetch_one(&mut *conn)
    .await?;
    if trying {
        return Err(Stop::No("trial_open"));
    }
    let wanted: HashSet<&str> = change.canary.iter().map(|c| c.1.as_str()).collect();
    if let Op::Canary { until, .. } = op
        && *until <= now_ms()
    {
        return Err(Stop::No("canary_over"));
    }
    let ids: Vec<&str> = wanted
        .iter()
        .copied()
        .chain(change.dropped.iter().map(|d| d.1.as_str()))
        .collect();
    let names: HashMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "select id::text, handle from account where id::text = any($1) and kind = 'agent' and deleted_at is null",
    )
    .bind(&ids)
    .fetch_all(conn)
    .await?
    .into_iter()
    .collect();
    if !wanted.iter().all(|w| names.contains_key(*w)) {
        return Err(Stop::No("not_agent"));
    }
    let before = before_json(&s, op.key());
    let digest = sha256_hex(&before.to_string());
    let checked = Checked {
        change,
        before,
        digest,
        names,
    };
    Ok((checked, owner))
}

// ───────────────────────── 카드 세우기 ─────────────────────────

/// 보이지 않거나 글 방향을 바꾸는 글자인가.
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}')
}

/// 까닭 글을 한 줄로 다듬는다. 링크나 부름이 될 수 있는 글자는 받지 않는다.
pub fn clean_reason(raw: &str) -> Result<String, &'static str> {
    let one = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = one.to_ascii_lowercase();
    if one.chars().count() > MAX_REASON {
        return Err("reason is too long");
    }
    let bad = |c: char| c.is_control() || unseen(c) || "[]<>`*_#|\\@".contains(c);
    if low.contains("://") || low.contains("www.") || one.chars().any(bad) {
        return Err("reason takes plain words only: no links, mentions or markup");
    }
    Ok(one)
}

fn head_of(op: &Op) -> &'static str {
    match op {
        Op::Canary { .. } => "스위치를 정한 에이전트에만 먼저 켜려 한다",
        Op::All { .. } => "스위치를 전체에 켜려 한다",
        Op::Off { .. } => "스위치를 전체에서 끄려 한다",
    }
}

/// 카드에 보일 줄들 — 바뀌는 것을 빠짐없이 적는다.
fn lines(op: &Op, c: &Checked, reason: &str) -> Vec<String> {
    let name = |id: &String| c.names.get(id).cloned().unwrap_or_else(|| id.clone());
    let at = |ms: i64| format!("{} UTC", iso_ms(ms).replace('T', " ").split_at(16).0);
    let mut out = Vec::new();
    for (k, old, from, new) in &c.change.all {
        let from = match from {
            Some(super::switch_order::Source::Table) => "스위치 표",
            Some(super::switch_order::Source::Env) => "서버 환경 변수",
            _ => "기본값",
        };
        out.push(format!("전체: {k} {old}({from}) → {new}"));
    }
    for (k, a, old, new, until) in &c.change.canary {
        out.push(format!(
            "{} 에게만: {k} {old} → {new}, {} 까지",
            name(a),
            at(*until)
        ));
    }
    for (k, a, v, _) in &c.change.dropped {
        out.push(format!("함께 지우는 에이전트별 값: {} 의 {k} {v}", name(a)));
    }
    if matches!(op, Op::Off { .. }) {
        out.push("끄면 에이전트가 할 수 있는 일이 넓어질 수 있다".into());
    }
    out.push("다른 서버에는 최대 30초 뒤에 적용된다".into());
    if !reason.is_empty() {
        out.push(format!("에이전트가 적은 까닭: {reason}"));
    }
    out
}

fn card_body(op: &Op, lines: &[String]) -> String {
    let mut out = format!("권한 요청 · {}\n", head_of(op));
    for l in lines {
        let _ = write!(out, "\n- {l}");
    }
    out
}

fn card_meta(
    op: &Op,
    lines: &[String],
    agent: &str,
    owner: &str,
    channel: &str,
    now: &str,
    expires: &str,
) -> Map<String, Value> {
    let yes = match op {
        Op::Canary { .. } => "정한 에이전트에만 켜기",
        Op::All { .. } => "전체에 켜기",
        Op::Off { .. } => "전체에서 끄기",
    };
    let Value::Object(m) = json!({
        "kind": "ask",
        "ask": {
            "options": [
                { "id": APPROVE, "label": yes },
                { "id": "deny", "label": "거절" },
            ],
            "to": { "kind": "human" },
            // 글을 접어 그리는 화면에서도 바뀌는 것이 보이게 같은 줄을 싣는다.
            "prompt": format!("{} — {}", head_of(op), lines.join(" · ")),
        },
        "permissionRequest": {
            "requestId": "", "agentId": agent, "ownerAccountId": owner,
            "kind": KIND, "target": "", "channelId": channel, "warnings": [], "reason": "",
            "requestedAt": now, "expiresAt": expires,
        },
    }) else {
        return Map::new();
    };
    m
}

/// 세운 글의 해시 — 글과 물음·선택지·받는 이. 고친 적이 있으면 없다.
const CARD_DIGEST_SQL: &str = "select encode(sha256(convert_to(jsonb_build_array(body, meta#>'{ask,options}', \
         meta#>'{ask,prompt}', meta#>'{ask,to}')::text, 'UTF8')), 'hex') \
       from message where id = $1::uuid and deleted_at is null and edited_at is null";

/// 카드에 답이나 닫힘이 없는가 — 결정 길의 답 쓰기는 닫힌 카드도 받으므로 여기서 본다.
pub(super) const CARD_OPEN_SQL: &str = "select exists (select 1 from message where id = $1::uuid and deleted_at is null \
       and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null)";

pub(super) async fn card_digest(
    conn: &mut PgConnection,
    card: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(CARD_DIGEST_SQL)
        .bind(card)
        .fetch_optional(conn)
        .await
}

/// 기다리는 카드는 아직 누를 수 있는 것만 센다 — 글이 지워졌거나 답·닫힘이 있으면 아니다([`CARD_OPEN_SQL`] 과 같은 조건).
/// 이 에이전트의 같은 변경 카드 · 한 시간 안에 거절된 같은 변경 · 기다리는 카드 수(끄기는 빼고).
const STANDING_SQL: &str = "select \
       (array_agg(p.card_message_id::text) filter (where p.status = 'pending' and p.expires_at > now() and m.id is not null \
          and s.op - 'until' = $2::jsonb - 'until' and s.before_digest = $3))[1], \
       coalesce(bool_or(p.status = 'denied' and p.decided_at > now() - interval '1 hour' \
          and s.op - 'until' = $2::jsonb - 'until'), false), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now() and m.id is not null and s.op->>'op' <> 'off') \
     from switch_request s join permission_request p on p.id = s.request_id \
     left join message m on m.id = p.card_message_id and m.deleted_at is null \
       and m.meta->'ask'->>'answeredWith' is null and m.meta->'ask'->>'closedAt' is null \
    where s.agent_id = $1::uuid";

/// 청하는 턴.
#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub agent: &'a str,
    pub operator: &'a str,
    pub cause: &'a str,
}

/// 카드가 섰거나, 같은 카드가 이미 기다리고 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raised {
    pub card: String,
    pub already: bool,
}

struct Hook<'a> {
    who: Caller<'a>,
    at: (String, String),
    op: &'a Op,
    seen: &'a Checked,
    now: String,
    expires: String,
    out: Mutex<Option<Result<Option<String>, &'static str>>>,
}

impl std::fmt::Debug for Hook<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hook").finish_non_exhaustive()
    }
}

pub(super) fn turn<'a>(who: &Caller<'a>) -> Turn<'a> {
    Turn {
        agent: who.agent,
        operator: who.operator,
        cause: who.cause,
    }
}

impl Hook<'_> {
    /// `Some` 은 이미 기다리는 같은 카드다 — 새 글은 되돌린다.
    async fn work(
        &self,
        conn: &mut PgConnection,
        message: &str,
        notified: &HashSet<String>,
    ) -> Result<Option<String>, Stop> {
        switches::lock_writes(conn).await?;
        let agent = self.who.agent;
        if place(conn, &turn(&self.who)).await?.as_ref() != Some(&self.at) {
            return Err(Stop::No("no_live_turn"));
        }
        let (now_seen, owner) = check(conn, agent, self.op).await?;
        // 글을 지은 뒤 값이 바뀌었으면 카드가 틀린 말을 한다.
        if now_seen.digest != self.seen.digest {
            return Err(Stop::No("try_again"));
        }
        let op = op_json(self.op);
        let off = matches!(self.op, Op::Off { .. });
        let (same, denied, waiting): (Option<String>, bool, i64) = sqlx::query_as(STANDING_SQL)
            .bind(agent)
            .bind(&op)
            .bind(&now_seen.digest)
            .fetch_one(&mut *conn)
            .await?;
        if same.is_some() {
            return Ok(same);
        }
        if denied && !off {
            return Err(Stop::No("denied"));
        }
        if waiting >= MAX_OPEN && !off {
            return Err(Stop::No("too_many_cards"));
        }
        let (channel, thread) = &self.at;
        let target = format!("{KIND}:{}", self.op.key());
        let id: String = sqlx::query_scalar(pc::REQUEST_INSERT_SQL)
            .bind(agent)
            .bind(KIND)
            .bind(&target)
            .bind("")
            .bind(Vec::<String>::new())
            .bind(channel)
            .bind(thread)
            .bind(&self.now)
            .bind(&self.expires)
            .bind(None::<&str>)
            .bind(None::<&str>)
            .fetch_one(&mut *conn)
            .await?;
        let digest = card_digest(conn, message)
            .await?
            .ok_or(Stop::No("try_again"))?;
        sqlx::query(
            "insert into switch_request \
                (request_id, agent_id, owner_id, cause_message_id, principal_id, op, before_digest, card_digest, detail) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                (select l.principal_account_id from secret_turn_lease l \
                  where l.agent_id = $2::uuid and l.cause_message_id = $4::uuid and l.operator_id = $5::uuid \
                  order by l.created_at desc limit 1), \
                $6, $7, $8, $9)",
        )
        .bind(&id)
        .bind(agent)
        .bind(&owner)
        .bind(self.who.cause)
        .bind(self.who.operator)
        .bind(&op)
        .bind(&now_seen.digest)
        .bind(&digest)
        .bind(json!({ "before": now_seen.before, "change": change_json(&now_seen.change) }))
        .execute(&mut *conn)
        .await?;
        sqlx::query(da::APPROVE_UPDATE_CARD)
            .bind(message)
            .bind(json!({ "requestId": id }).to_string())
            .execute(&mut *conn)
            .await?;
        sqlx::query(pc::LINK_CARD_SQL)
            .bind(&id)
            .bind(message)
            .execute(&mut *conn)
            .await?;
        sqlx::query(pc::REQUEST_AUDIT_SQL)
            .bind(agent)
            .bind(agent)
            .bind(pc::request_audit_detail(
                &id,
                KIND,
                &target,
                &[],
                channel,
                thread,
            ))
            .execute(&mut *conn)
            .await?;
        if !notified.contains(&owner) {
            sqlx::query(pc::enqueue_ask_push_sql())
                .bind(&owner)
                .bind(message)
                .execute(conn)
                .await?;
        }
        Ok(None)
    }
}

impl BeforeCommit for Hook<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let got = match self.work(tx, message_id, notified).await {
                Ok(same) => Ok(same),
                Err(Stop::No(code)) => Err(code),
                Err(Stop::Db(e)) => return Err(e),
            };
            let undo = !matches!(got, Ok(None));
            *self.out.lock().unwrap_or_else(|p| p.into_inner()) = Some(got);
            Ok(undo.then(|| Rejection {
                status: 409,
                code: "switch_card".into(),
                message: String::new(),
            }))
        })
    }
}

/// 카드를 청한다. 카드는 이 턴이 도는 스레드에 선다. `Err` 는 거절 코드다.
pub async fn ask(
    st: &PostState,
    who: Caller<'_>,
    op: &Op,
    reason: &str,
) -> sqlx::Result<Result<Raised, &'static str>> {
    if !open() {
        return Ok(Err(closed_code()));
    }
    let mut conn = st.write.acquire().await?;
    let Some(at) = place(&mut conn, &turn(&who)).await? else {
        return Ok(Err("no_live_turn"));
    };
    let (seen, owner) = match check(&mut conn, who.agent, op).await {
        Ok(c) => c,
        Err(Stop::No(code)) => return Ok(Err(code)),
        Err(Stop::Db(e)) => return Err(e),
    };
    drop(conn);
    let audience = super::audience::audience_for(&st.write, &at.0)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&st.write, &at.0).await?;
    let ms = now_ms();
    let (now, expires) = (iso_ms(ms), iso_ms(ms + pc::PERMISSION_REQUEST_TTL_MS));
    let lines = lines(op, &seen, reason);
    let input = PostBody {
        body: card_body(op, &lines),
        attachment_ids: Vec::new(),
        thread_root: Some(at.1.clone()),
        also_in_channel: false,
    };
    let meta = card_meta(op, &lines, who.agent, &owner, &at.0, &now, &expires);
    let hook = Hook {
        who,
        at: at.clone(),
        op,
        seen: &seen,
        now,
        expires,
        out: Mutex::new(None),
    };
    let origin = Origin {
        chain_cause: Some(who.cause),
        meta,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    let out = post_in_tx(
        st, &at.0, who.agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let got = hook.out.lock().unwrap_or_else(|p| p.into_inner()).take();
    Ok(match (out, got) {
        (Outcome::Posted { row, .. }, Some(Ok(None))) => {
            let row: Value =
                serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
            row["id"]
                .as_str()
                .map(|id| Raised {
                    card: id.to_owned(),
                    already: false,
                })
                .ok_or("thread_unavailable")
        }
        (_, Some(Ok(Some(card)))) => Ok(Raised {
            card,
            already: true,
        }),
        (_, Some(Err(code))) => Err(code),
        _ => Err("thread_unavailable"),
    })
}

// ───────────────────────── 누르기 ─────────────────────────

#[derive(Debug, Clone)]
struct Row {
    request_id: String,
    agent_id: String,
    owner_id: String,
    cause_message_id: Option<String>,
    principal_id: Option<String>,
    op: Value,
    before_digest: String,
    card_digest: String,
    detail: Value,
    channel_id: Option<String>,
    thread_root_id: Option<String>,
}

const ROW_SQL: &str = "select s.request_id::text, s.agent_id::text, s.owner_id::text, s.cause_message_id::text, \
            s.principal_id::text, s.op, s.before_digest, s.card_digest, s.detail, p.channel_id::text, p.thread_root_id::text \
       from permission_request p join switch_request s on s.request_id = p.id \
      where p.card_message_id = $1::uuid";

async fn row_of_card(pool: &PgPool, card: &str) -> sqlx::Result<Option<Row>> {
    use sqlx::Row as _;
    let Some(r) = sqlx::query(ROW_SQL).bind(card).fetch_optional(pool).await? else {
        return Ok(None);
    };
    Ok(Some(Row {
        request_id: r.try_get(0)?,
        agent_id: r.try_get(1)?,
        owner_id: r.try_get(2)?,
        cause_message_id: r.try_get(3)?,
        principal_id: r.try_get(4)?,
        op: r.try_get(5)?,
        before_digest: r.try_get(6)?,
        card_digest: r.try_get(7)?,
        detail: r.try_get(8)?,
        channel_id: r.try_get(9)?,
        thread_root_id: r.try_get(10)?,
    }))
}

fn audit_json(row: &Row, card: &str) -> Value {
    json!({
        "requestId": row.request_id, "kind": KIND, "cardMessageId": card,
        "channelId": row.channel_id, "threadRootId": row.thread_root_id,
        "agentId": row.agent_id, "causeMessageId": row.cause_message_id, "principalId": row.principal_id,
        "op": row.op, "before": row.detail["before"], "change": row.detail["change"],
    })
}

async fn audit(
    conn: impl sqlx::PgExecutor<'_>,
    action: &str,
    actor: &str,
    row: &Row,
    detail: Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "insert into audit_log (action, actor_id, target, detail) values ($1, $2::uuid, $3, $4::jsonb)",
    )
    .bind(action)
    .bind(actor)
    .bind(&row.agent_id)
    .bind(crate::direct::audit_detail(detail).to_string())
    .execute(conn)
    .await?;
    Ok(())
}

/// 표에 쓴다. 값은 전부 [`plan`] 이 낸 등록부의 글자다.
async fn write(conn: &mut PgConnection, c: &Change, request: &str, by: &str) -> sqlx::Result<()> {
    for (key, _, _, value) in &c.all {
        sqlx::query(
            "insert into switch_value (key, scope, value, updated_by) values ($1, 'all', $2, $3::uuid) \
             on conflict (key, scope) do update set value = excluded.value, updated_at = now(), updated_by = excluded.updated_by",
        )
        .bind(key)
        .bind(value)
        .bind(by)
        .execute(&mut *conn)
        .await?;
        sqlx::query("delete from switch_canary where key = $1")
            .bind(key)
            .execute(&mut *conn)
            .await?;
    }
    for (key, account, _, value, until) in &c.canary {
        sqlx::query(
            "insert into switch_canary (key, account_id, value, expires_at, request_id) \
             values ($1, $2::uuid, $3, $4::timestamptz, $5::uuid) \
             on conflict (key, account_id) do update set value = excluded.value, expires_at = excluded.expires_at, \
                request_id = excluded.request_id, created_at = now()",
        )
        .bind(key)
        .bind(account)
        .bind(value)
        .bind(iso_ms(*until))
        .bind(request)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query("delete from switch_canary where expires_at <= now()")
        .execute(conn)
        .await?;
    Ok(())
}

/// 카드를 세운 뒤 값·순서·글이 바뀌었다.
const CHANGED: &str = "switch_changed";

async fn press(
    st: &AskState,
    conn: &mut PgConnection,
    row: &Row,
    card: &str,
    human: &str,
) -> Result<(), Stop> {
    switches::lock_writes(conn).await?;
    let Some(locked) = dc::lock_request(conn, &row.request_id).await? else {
        return Err(Stop::No("card_gone"));
    };
    if locked.status != "pending" {
        return Err(Stop::No(
            terminal_refusal(&locked.status).map_or("already_decided", |t| t.code),
        ));
    }
    if locked.expired {
        return Err(Stop::No("request_expired"));
    }
    if presser(conn, &row.agent_id).await?.as_deref() != Some(human) {
        return Err(Stop::No("forbidden"));
    }
    let standing: bool = sqlx::query_scalar(CARD_OPEN_SQL)
        .bind(card)
        .fetch_one(&mut *conn)
        .await?;
    if !standing {
        return Err(Stop::No("card_closed"));
    }
    if card_digest(conn, card).await?.as_deref() != Some(row.card_digest.as_str()) {
        return Err(Stop::No("card_edited"));
    }
    let op = op_of(&row.op).ok_or(Stop::No(CHANGED))?;
    let (now, _) = check(conn, &row.agent_id, &op).await?;
    if now.digest != row.before_digest || change_json(&now.change) != row.detail["change"] {
        return Err(Stop::No(CHANGED));
    }
    write(conn, &now.change, &row.request_id, human).await?;
    let (at, at_iso, _, _): (String, String, String, String) = sqlx::query_as(da::TIMES)
        .bind(da::COMMAND_GRANT_TTL)
        .fetch_one(&mut *conn)
        .await?;
    sqlx::query(da::APPROVE_UPDATE_REQUEST)
        .bind(&row.request_id)
        .bind(human)
        .bind(&at)
        .bind(None::<&str>)
        .bind(None::<&str>)
        .execute(&mut *conn)
        .await?;
    sqlx::query(da::APPROVE_UPDATE_CARD)
        .bind(card)
        .bind(
            json!({ "status": "granted", "decidedAt": at_iso, "decidedBy": human, "decidedByOwner": true })
                .to_string(),
        )
        .execute(&mut *conn)
        .await?;
    audit(
        &mut *conn,
        "switch.changed",
        human,
        row,
        audit_json(row, card),
    )
    .await?;
    // 카드가 이미 답했거나 닫혔으면 표에 쓴 것까지 되돌린다.
    match record_permission_answer(&st.read, conn, card, human, APPROVE).await? {
        Answered::Row(_) => {}
        _ => return Err(Stop::No("already_decided")),
    }
    announce_updated(conn, card).await?;
    Ok(())
}

/// 다시 눌러도 되지 않는 까닭 — 카드를 닫는다.
fn stale(code: &str) -> bool {
    !matches!(
        code,
        "forbidden"
            | "card_gone"
            | "already_decided"
            | "request_expired"
            | "superseded"
            | "pr_closed"
            | "trial_open"
    )
}

async fn run(
    st: AskState,
    pool: PgPool,
    row: Row,
    card: String,
    human: String,
) -> sqlx::Result<Result<(), &'static str>> {
    let mut tx = pool.begin().await?;
    let code = match press(&st, &mut tx, &row, &card, &human).await {
        Ok(()) => {
            tx.commit().await?;
            // 이 서버는 알림을 기다리지 않는다. 실패해도 알림과 30초 읽기가 줍는다.
            let _ = switches::reload(&st.read).await;
            return Ok(Ok(()));
        }
        Err(Stop::Db(e)) => return Err(e),
        Err(Stop::No(code)) => code,
    };
    tx.rollback().await?;
    let mut detail = audit_json(&row, &card);
    detail["code"] = json!(code);
    let mut tx = pool.begin().await?;
    audit(&mut *tx, "switch.refused", &human, &row, detail).await?;
    if stale(code) {
        super::setting_card::close_in(&mut tx, &row.request_id, "changed", &human).await?;
    }
    tx.commit().await?;
    Ok(Err(code))
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Taken {
    Taken::Done(json_err(status, code, message))
}

fn why(code: &str) -> &'static str {
    match code {
        "forbidden" => "only the owner of this agent, signed in to the app, can do this",
        "card_edited" => "the card was edited after it was posted, so nothing was changed",
        "request_expired" => "this card has expired",
        "trial_open" => "a trial of one of these switches is open; nothing was changed",
        _ => "nothing was changed",
    }
}

/// 답하기 라우트가 다른 길보다 먼저 부른다. 이 종류의 카드에 온 「켜기/끄기」만 맡고, 거절과 그 밖은 예전 길로 넘긴다.
pub async fn answer(st: &AskState, me: &Account, auth: &Auth, card: &str, option: &str) -> Taken {
    // 표가 없는 서버에서 보통 카드의 답을 늦추거나 깨뜨리지 않는다.
    if option != APPROVE || !device_on() {
        return Taken::Hand;
    }
    let Some(pool) = st
        .approve
        .as_ref()
        .filter(|_| READY.load(Ordering::Acquire))
    else {
        return Taken::Hand;
    };
    let row = match row_of_card(pool, card).await {
        Ok(Some(r)) => r,
        Ok(None) => return Taken::Hand,
        Err(e) => return Taken::Done(internal(e)),
    };
    if !human_session(me, auth) || row.owner_id != me.id {
        return refuse(StatusCode::FORBIDDEN, "forbidden", why("forbidden"));
    }
    if !open() {
        return refuse(StatusCode::CONFLICT, closed_code(), why(""));
    }
    let job = run(
        st.clone(),
        pool.clone(),
        row,
        card.to_owned(),
        me.id.clone(),
    );
    Taken::Done(match super::agent_disable::detached(job).await {
        Some(Ok(Ok(()))) => reply(pool, card).await,
        Some(Ok(Err(code))) => {
            let status = if code == "forbidden" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::CONFLICT
            };
            json_err(status, code, why(code))
        }
        Some(Err(e)) => internal(e),
        None => internal(sqlx::Error::WorkerCrashed),
    })
}

async fn reply(pool: &PgPool, card: &str) -> Response {
    match message_by_id(pool, card).await {
        Ok(row) => ok_json(row.unwrap_or_else(|| "null".to_owned())),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_op_survives_the_request_row() {
        for op in [
            Op::Canary {
                key: "K".into(),
                value: "on".into(),
                accounts: vec!["a".into()],
                until: 7,
            },
            Op::All {
                key: "K".into(),
                value: "on".into(),
            },
            Op::Off {
                key: "K".into(),
                dependents: true,
            },
        ] {
            assert_eq!(op_of(&op_json(&op)), Some(op));
        }
        assert_eq!(op_of(&json!({ "op": "on", "key": "K" })), None);
        assert_eq!(op_of(&json!({ "op": "drop", "key": "K" })), None);
    }

    #[test]
    fn a_reason_is_one_plain_line() {
        assert_eq!(clean_reason(" a\n b ").unwrap(), "a b");
        for bad in [
            "see https://x.example",
            "[a](b)",
            "@someone",
            "www.x.example",
            "`x`",
            "a\u{202e}b",
            "a\u{200b}b",
            "a\u{2066}b",
        ] {
            assert!(clean_reason(bad).is_err(), "{bad}");
        }
        assert!(clean_reason(&"가".repeat(MAX_REASON)).is_ok());
        assert!(clean_reason(&"가".repeat(MAX_REASON + 1)).is_err());
    }

    #[test]
    fn this_kind_is_closed_to_the_general_approval_paths() {
        assert!(super::super::owner_ask::is_kind(KIND));
    }
}
