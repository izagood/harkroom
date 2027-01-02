//! 하네스 통과 기록 — 「이 하네스의 이 판이 이 OS 에서 무엇을 통과했나」. 표는 `harness_pass`·`harness_pass_request`(356).
//!
//! - **더하는 것은 사람이다.** 에이전트는 `harness.pass` 로 청하기만 한다([`ask`]). 누르는 사람과 승인 길은 스위치 카드
//!   ([`super::switch_card`])와 같다: 청한 에이전트의 소유자이면서 역할이 `owner` 인 사람의 로그인 세션([`answer`]).
//! - 적는 값은 요청 줄에 적어 둔 것뿐이다. 누를 때 하네스·글·지금 기록을 DB 에서 다시 본다. env 로는 기록이 생기지 않는다.
//! - **거두는 것은 관리자가 바로 한다**([`revoke`]). 장치가 꺼져 있어도 된다.
//! - **읽기는 [`passed`] 하나다.** 부르는 쪽의 트랜잭션에서 DB 를 바로 읽고 사본을 두지 않는다. 줄이 없거나, 읽을 수 없는 판이거나,
//!   아는 꼴이 아니면 통과가 아니다. DB 오류는 오류로 돌려준다 — 부르는 쪽은 그것을 통과로 치면 안 된다.
//! - 지금 이 기록을 읽어 일을 가르는 곳은 없다.
use super::ask::{AskState, Outcome as Answered, ok_json, record_permission_answer};
use super::ask_sync::announce_updated;
use super::card_state::terminal_refusal;
use super::decide_approve as da;
use super::decide_core as dc;
use super::decide_routes::{Taken, human_session};
use super::harness_pass_rule::{Line, Rule, Version, words};
use super::merge_approval_peek::sha256_hex;
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
    channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::msg_read::message_by_id;
use super::permission_card as pc;
use super::setting_judge::place;
use super::switch_card::{self as sc, Caller, Raised};
use super::switch_trial as trial;
use crate::auth::{Account, Auth, AuthPools, RequireAccount};
use crate::directory::{internal, json_err};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// `permission_request.kind`.
pub const KIND: &str = "harness";
/// 카드를 세우고 누르는 장치의 기동 스위치 — `on` 만 켬이다. 프로세스에서 한 번 읽는다.
pub const DEVICE_ENV: &str = "HARKROOM_HARNESS_PASS";
/// 한 에이전트가 기다리게 할 수 있는 카드.
const MAX_OPEN: i64 = 5;
/// 목록이 싣는 줄.
const MAX_LIST: i64 = 200;
const APPROVE: &str = "approve_once";
/// 카드를 세운 뒤 지금 기록이나 글이 바뀌었다.
const CHANGED: &str = "harness_pass_changed";

const PRIVILEGES: &[(&str, &str)] = &[
    ("harness_pass", "SELECT"),
    ("harness_pass", "INSERT"),
    ("harness_pass", "UPDATE"),
    ("harness_pass_request", "SELECT"),
    ("harness_pass_request", "INSERT"),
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

/// 카드를 세우고 누르는 데 쓰기 역할이 가져야 하는 것 전부 — (표, 시퀀스).
pub fn needed() -> (sc::Needs, sc::Needs) {
    sc::needed_with(PRIVILEGES)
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

pub fn open() -> bool {
    device_on() && READY.load(Ordering::Acquire)
}

// ───────────────────────── 읽기 ─────────────────────────

/// 지금 띄우려는 것. `version` 은 기기가 잰 판의 글자다.
#[derive(Debug, Clone, Copy)]
pub struct Running<'a> {
    pub harness: &'a str,
    pub version: &'a str,
    pub os: &'a str,
    pub adapter: i32,
}

type Stored = (Option<String>, Vec<String>, Vec<String>);

/// 이 하네스가 이 항목을 통과했는가. 부르는 쪽의 트랜잭션에서 읽는다.
pub async fn passed(conn: &mut PgConnection, r: Running<'_>, item: &str) -> sqlx::Result<bool> {
    let Some(version) = Version::parse(r.version) else {
        return Ok(false);
    };
    let row: Option<Stored> = sqlx::query_as(
        "select min_version, tested, blocked from harness_pass \
          where harness = $1 and os = $2 and item = $3 and adapter = $4 and ended_at is null",
    )
    .bind(r.harness)
    .bind(r.os)
    .bind(item)
    .bind(r.adapter)
    .fetch_optional(conn)
    .await?;
    Ok(row
        .and_then(|(min, tested, blocked)| Rule::read(min.as_deref(), &tested, &blocked))
        .is_some_and(|rule| rule.allows(version)))
}

// ───────────────────────── 지나는 조건 ─────────────────────────

/// 기록을 바꾸는 트랜잭션끼리 줄을 세운다.
async fn lock_writes(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtext('harkroom_harness_pass'), 0)")
        .execute(conn)
        .await?;
    Ok(())
}

enum Stop {
    Db(sqlx::Error),
    No(&'static str),
}

impl From<sqlx::Error> for Stop {
    fn from(e: sqlx::Error) -> Self {
        Stop::Db(e)
    }
}

/// 지금 줄의 id·최소 판·시험한 판·막은 판·시험 결과 글·검토 글·두 글의 본문 해시.
type Current = (
    String,
    Option<String>,
    Vec<String>,
    Vec<String>,
    String,
    String,
    String,
    String,
);

/// 카드가 링크한 글.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Linked {
    author: String,
    handle: String,
    sha256: String,
}

/// 이 자리에서 마지막으로 거둔 줄.
#[derive(Debug, Clone)]
struct Revoked {
    rule: Stored,
    at: String,
}

/// 이 자리의 줄 수 · 거둔 줄 수 · 마지막으로 거둔 줄. 줄은 지우지 않으므로 적기와 거두기마다 두 수 가운데 하나가 는다.
const PAST_SQL: &str = "select count(*) over (), count(*) filter (where end_reason = 'revoked') over (), \
       end_reason is not distinct from 'revoked', min_version, tested, blocked, \
       to_char(ended_at at time zone 'Asia/Seoul', 'YYYY-MM-DD HH24:MI') \
     from harness_pass where harness = $1 and os = $2 and item = $3 and adapter = $4 \
     order by (end_reason is not distinct from 'revoked') desc, ended_at desc, id limit 1";

type Past = (
    i64,
    i64,
    bool,
    Option<String>,
    Vec<String>,
    Vec<String>,
    Option<String>,
);

struct Checked {
    /// 같은 (하네스, OS, 항목, 연결 판)의 지금 줄.
    now: Option<(String, Stored)>,
    revoked: Option<Revoked>,
    test: Linked,
    review: Linked,
    digest: String,
}

/// 지금 DB 의 모습으로 이 줄을 다시 본다. 세울 때와 누를 때가 같이 쓴다.
async fn check(
    conn: &mut PgConnection,
    agent: &str,
    channel: &str,
    line: &Line,
) -> Result<(Checked, String), Stop> {
    if !trial::device()
        .openers
        .contains(&agent.to_ascii_lowercase())
    {
        return Err(Stop::No("not_opener"));
    }
    let owner = sc::presser(&mut *conn, agent)
        .await?
        .ok_or(Stop::No("no_owner_to_ask"))?;
    let mut links: HashMap<String, Linked> = sqlx::query_as::<_, (String, String, String, String)>(
        "select m.id::text, a.id::text, a.handle, encode(sha256(convert_to(m.body, 'UTF8')), 'hex') from message m join account a on a.id = m.author_id \
          where m.id in ($1::uuid, $2::uuid) and m.channel_id = $3::uuid and m.deleted_at is null and m.kind = 'user'",
    )
    .bind(&line.test)
    .bind(&line.review)
    .bind(channel)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|(id, author, handle, sha256)| (id, Linked { author, handle, sha256 }))
    .collect();
    // 둘이 같은 글이면 하나만 온다 — 그것도 거절이다.
    let (Some(test), Some(review)) = (links.remove(&line.test), links.remove(&line.review)) else {
        return Err(Stop::No("links_not_found"));
    };
    let row: Option<Current> =
        sqlx::query_as(
            "select id::text, min_version, tested, blocked, test_message_id::text, review_message_id::text, test_sha256, review_sha256 \
               from harness_pass where harness = $1 and os = $2 and item = $3 and adapter = $4 and ended_at is null",
        )
        .bind(&line.harness)
        .bind(&line.os)
        .bind(&line.item)
        .bind(line.adapter)
        .fetch_optional(&mut *conn)
        .await?;
    let past: Option<Past> = sqlx::query_as(PAST_SQL)
        .bind(&line.harness)
        .bind(&line.os)
        .bind(&line.item)
        .bind(line.adapter)
        .fetch_optional(conn)
        .await?;
    if let Some((_, min, tested, blocked, test_id, review_id, test_sha, review_sha)) = &row
        && *min == line.rule.min.map(|v| v.to_string())
        && *tested == words(&line.rule.tested)
        && *blocked == words(&line.rule.blocked)
        && (test_id, review_id) == (&line.test, &line.review)
        && (test_sha, review_sha) == (&test.sha256, &review.sha256)
    {
        return Err(Stop::No("already_set"));
    }
    let counts = past.as_ref().map(|p| (p.0, p.1));
    let posts = [&test, &review].map(|l| (&l.author, &l.handle, &l.sha256));
    let digest = sha256_hex(&json!([row.as_ref().map(|r| &r.0), counts, posts]).to_string());
    let revoked = past.filter(|p| p.2).map(|p| Revoked {
        rule: (p.3, p.4, p.5),
        at: p.6.unwrap_or_default(),
    });
    let checked = Checked {
        now: row.map(|r| (r.0, (r.1, r.2, r.3))),
        revoked,
        test,
        review,
        digest,
    };
    Ok((checked, owner))
}

// ───────────────────────── 카드 세우기 ─────────────────────────

fn rule_words(min: Option<&str>, tested: &[String], blocked: &[String]) -> String {
    let mut out = match min {
        Some(m) => format!("{m} 부터 (시험한 판 {})", tested.join(", ")),
        None => format!("시험한 판만 ({})", tested.join(", ")),
    };
    if !blocked.is_empty() {
        out.push_str(&format!(", 막은 판 {}", blocked.join(", ")));
    }
    out
}

/// 카드에 보일 줄들 — 적을 것을 빠짐없이 적는다.
fn lines(line: &Line, c: &Checked) -> Vec<String> {
    let item = match line.item.as_str() {
        "bridge" => "명령을 실행하기 전에 판정에 묻는 연결",
        "stage1" => "1단계(조사)",
        _ => "2단계(작업)",
    };
    let link = |id: &str, l: &Linked| format!("harkroom://message/{id} ({} 의 글)", l.handle);
    let rule = &line.rule;
    let min = rule.min.map(|v| v.to_string());
    let mut out = vec![
        format!("하네스: {} ({})", line.harness, line.os),
        format!("통과한 것: {item}"),
        format!(
            "판: {}",
            rule_words(min.as_deref(), &words(&rule.tested), &words(&rule.blocked))
        ),
        format!("하크룸 연결 판: {}", line.adapter),
        format!("시험 결과: {}", link(&line.test, &c.test)),
        format!("검토: {}", link(&line.review, &c.review)),
        match &c.now {
            None => "지금 기록: 없음".to_owned(),
            Some((_, (min, tested, blocked))) => format!(
                "지금 기록을 대신한다: {}",
                rule_words(min.as_deref(), tested, blocked)
            ),
        },
    ];
    if c.test.author == c.review.author {
        out.push("시험 결과와 검토를 같은 계정이 썼다".to_owned());
    }
    if let Some(r) = &c.revoked {
        let (min, tested, blocked) = &r.rule;
        out.push(format!(
            "거둔 기록 있음: {} — {} KST 에 거둠",
            rule_words(min.as_deref(), tested, blocked),
            r.at
        ));
    }
    out
}

const HEAD: &str = "하네스가 시험을 통과했다고 적으려 한다";

fn card_body(lines: &[String]) -> String {
    format!("권한 요청 · {HEAD}\n\n- {}", lines.join("\n- "))
}

fn card_meta(
    lines: &[String],
    agent: &str,
    owner: &str,
    channel: &str,
    now: &str,
    expires: &str,
) -> Map<String, Value> {
    let Value::Object(m) = json!({
        "kind": "ask",
        "ask": {
            "options": [
                { "id": APPROVE, "label": "통과로 적기" },
                { "id": "deny", "label": "거절" },
            ],
            "to": { "kind": "human" },
            // 글을 접어 그리는 화면에서도 적을 것이 보이게 같은 줄을 싣는다.
            "prompt": format!("{HEAD} — {}", lines.join(" · ")),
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

/// 이 에이전트의 같은 줄 카드 · 한 시간 안에 거절된 같은 줄 · 기다리는 카드 수. 누를 수 없게 된 카드는 세지 않는다.
const STANDING_SQL: &str = "select \
       (array_agg(p.card_message_id::text) filter (where p.status = 'pending' and p.expires_at > now() and m.id is not null \
          and s.line = $2::jsonb and s.before_digest = $3))[1], \
       coalesce(bool_or(p.status = 'denied' and p.decided_at > now() - interval '1 hour' and s.line = $2::jsonb), false), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now() and m.id is not null) \
     from harness_pass_request s join permission_request p on p.id = s.request_id \
     left join message m on m.id = p.card_message_id and m.deleted_at is null \
       and m.meta->'ask'->>'answeredWith' is null and m.meta->'ask'->>'closedAt' is null \
    where s.agent_id = $1::uuid";

struct Hook<'a> {
    who: Caller<'a>,
    at: (String, String),
    line: &'a Line,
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

impl Hook<'_> {
    /// `Some` 은 이미 기다리는 같은 카드다 — 새 글은 되돌린다.
    async fn work(
        &self,
        conn: &mut PgConnection,
        message: &str,
        notified: &HashSet<String>,
    ) -> Result<Option<String>, Stop> {
        lock_writes(conn).await?;
        let agent = self.who.agent;
        let (channel, thread) = &self.at;
        if place(conn, &sc::turn(&self.who)).await?.as_ref() != Some(&self.at) {
            return Err(Stop::No("no_live_turn"));
        }
        let (seen, owner) = check(conn, agent, channel, self.line).await?;
        if seen.digest != self.seen.digest {
            return Err(Stop::No("try_again"));
        }
        let line = self.line.to_json();
        let (same, denied, waiting): (Option<String>, bool, i64) = sqlx::query_as(STANDING_SQL)
            .bind(agent)
            .bind(&line)
            .bind(&seen.digest)
            .fetch_one(&mut *conn)
            .await?;
        if same.is_some() {
            return Ok(same);
        }
        if denied {
            return Err(Stop::No("denied"));
        }
        if waiting >= MAX_OPEN {
            return Err(Stop::No("too_many_cards"));
        }
        let target = format!(
            "{KIND}:{}:{}:{}",
            self.line.harness, self.line.os, self.line.item
        );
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
        let digest = sc::card_digest(conn, message)
            .await?
            .ok_or(Stop::No("try_again"))?;
        sqlx::query(
            "insert into harness_pass_request \
                (request_id, agent_id, owner_id, cause_message_id, line, before_digest, card_digest) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7)",
        )
        .bind(&id)
        .bind(agent)
        .bind(&owner)
        .bind(self.who.cause)
        .bind(&line)
        .bind(&seen.digest)
        .bind(&digest)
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
                code: "harness_pass".into(),
                message: String::new(),
            }))
        })
    }
}

fn closed_code() -> &'static str {
    if device_on() {
        "harness_pass_not_ready"
    } else {
        "harness_pass_off"
    }
}

/// 카드를 청한다. 카드는 이 턴이 도는 스레드에 선다. `Err` 는 거절 코드다.
pub async fn ask(
    st: &PostState,
    who: Caller<'_>,
    line: &Line,
) -> sqlx::Result<Result<Raised, &'static str>> {
    if !open() {
        return Ok(Err(closed_code()));
    }
    let mut conn = st.write.acquire().await?;
    let Some(at) = place(&mut conn, &sc::turn(&who)).await? else {
        return Ok(Err("no_live_turn"));
    };
    let (seen, owner) = match check(&mut conn, who.agent, &at.0, line).await {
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
    let lines = lines(line, &seen);
    let input = PostBody {
        body: card_body(&lines),
        attachment_ids: Vec::new(),
        thread_root: Some(at.1.clone()),
        also_in_channel: false,
    };
    let meta = card_meta(&lines, who.agent, &owner, &at.0, &now, &expires);
    let hook = Hook {
        who,
        at: at.clone(),
        line,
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
    line: Value,
    before_digest: String,
    card_digest: String,
    channel_id: Option<String>,
    thread_root_id: Option<String>,
}

const ROW_SQL: &str = "select s.request_id::text, s.agent_id::text, s.owner_id::text, s.cause_message_id::text, \
            s.line, s.before_digest, s.card_digest, p.channel_id::text, p.thread_root_id::text \
       from permission_request p join harness_pass_request s on s.request_id = p.id \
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
        line: r.try_get(4)?,
        before_digest: r.try_get(5)?,
        card_digest: r.try_get(6)?,
        channel_id: r.try_get(7)?,
        thread_root_id: r.try_get(8)?,
    }))
}

fn audit_json(row: &Row, card: &str) -> Value {
    json!({
        "requestId": row.request_id, "kind": KIND, "cardMessageId": card,
        "channelId": row.channel_id, "threadRootId": row.thread_root_id,
        "agentId": row.agent_id, "causeMessageId": row.cause_message_id, "line": row.line,
    })
}

async fn audit(
    conn: impl sqlx::PgExecutor<'_>,
    action: &str,
    actor: &str,
    target: &str,
    detail: Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "insert into audit_log (action, actor_id, target, detail) values ($1, $2::uuid, $3, $4::jsonb)",
    )
    .bind(action)
    .bind(actor)
    .bind(target)
    .bind(crate::direct::audit_detail(detail).to_string())
    .execute(conn)
    .await?;
    Ok(())
}

/// 같은 자리의 지금 줄을 끝내고 새 줄을 적는다. 새 줄의 id 를 준다.
async fn write(
    conn: &mut PgConnection,
    line: &Line,
    seen: &Checked,
    request: &str,
    by: &str,
) -> sqlx::Result<String> {
    sqlx::query(
        "update harness_pass set ended_at = now(), ended_by = $5::uuid, end_reason = 'replaced' \
          where harness = $1 and os = $2 and item = $3 and adapter = $4 and ended_at is null",
    )
    .bind(&line.harness)
    .bind(&line.os)
    .bind(&line.item)
    .bind(line.adapter)
    .bind(by)
    .execute(&mut *conn)
    .await?;
    sqlx::query_scalar(
        "insert into harness_pass (harness, os, item, adapter, min_version, tested, blocked, \
                test_message_id, review_message_id, request_id, approved_by, test_sha256, review_sha256) \
         values ($1, $2, $3, $4, $5, $6, $7, $8::uuid, $9::uuid, $10::uuid, $11::uuid, $12, $13) returning id::text",
    )
    .bind(&line.harness)
    .bind(&line.os)
    .bind(&line.item)
    .bind(line.adapter)
    .bind(line.rule.min.map(|v| v.to_string()))
    .bind(words(&line.rule.tested))
    .bind(words(&line.rule.blocked))
    .bind(&line.test)
    .bind(&line.review)
    .bind(request)
    .bind(by)
    .bind(&seen.test.sha256)
    .bind(&seen.review.sha256)
    .fetch_one(conn)
    .await
}

async fn press(
    st: &AskState,
    conn: &mut PgConnection,
    row: &Row,
    card: &str,
    human: &str,
) -> Result<(), Stop> {
    lock_writes(conn).await?;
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
    if sc::presser(conn, &row.agent_id).await?.as_deref() != Some(human) {
        return Err(Stop::No("forbidden"));
    }
    let standing: bool = sqlx::query_scalar(sc::CARD_OPEN_SQL)
        .bind(card)
        .fetch_one(&mut *conn)
        .await?;
    if !standing {
        return Err(Stop::No("card_closed"));
    }
    if sc::card_digest(conn, card).await?.as_deref() != Some(row.card_digest.as_str()) {
        return Err(Stop::No("card_edited"));
    }
    // 카드를 세운 뒤 규칙이 좁아졌으면 여기서 걸린다.
    let line = Line::parse(&row.line).map_err(|_| Stop::No(CHANGED))?;
    let channel = row.channel_id.as_deref().ok_or(Stop::No(CHANGED))?;
    let (now, _) = check(conn, &row.agent_id, channel, &line).await?;
    if now.digest != row.before_digest {
        return Err(Stop::No(CHANGED));
    }
    let id = write(conn, &line, &now, &row.request_id, human).await?;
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
    let mut detail = audit_json(row, card);
    detail["replacedId"] = json!(now.now.map(|n| n.0));
    audit(&mut *conn, "harness_pass.added", human, &id, detail).await?;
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
            return Ok(Ok(()));
        }
        Err(Stop::Db(e)) => return Err(e),
        Err(Stop::No(code)) => code,
    };
    tx.rollback().await?;
    let mut detail = audit_json(&row, &card);
    detail["code"] = json!(code);
    let mut tx = pool.begin().await?;
    audit(
        &mut *tx,
        "harness_pass.refused",
        &human,
        &row.agent_id,
        detail,
    )
    .await?;
    if stale(code) {
        super::setting_card::close_in(&mut tx, &row.request_id, "changed", &human).await?;
    }
    tx.commit().await?;
    Ok(Err(code))
}

fn why(code: &str) -> &'static str {
    match code {
        "forbidden" => "only the owner of this agent, signed in to the app, can do this",
        "card_edited" => "the card was edited after it was posted, so nothing was recorded",
        "request_expired" => "this card has expired",
        _ => "nothing was recorded",
    }
}

/// 답하기 라우트가 부른다. 이 종류의 카드에 온 승인만 맡고, 거절과 그 밖은 예전 길로 넘긴다.
pub async fn answer(st: &AskState, me: &Account, auth: &Auth, card: &str, option: &str) -> Taken {
    // 장치가 꺼진 서버는 새 표를 건드리지 않는다.
    if option != APPROVE || !open() {
        return Taken::Hand;
    }
    let Some(pool) = st.approve.as_ref() else {
        return Taken::Hand;
    };
    let row = match row_of_card(pool, card).await {
        Ok(Some(r)) => r,
        Ok(None) => return Taken::Hand,
        Err(e) => return Taken::Done(internal(e)),
    };
    if !human_session(me, auth) || row.owner_id != me.id {
        let code = "forbidden";
        return Taken::Done(json_err(StatusCode::FORBIDDEN, code, why(code)));
    }
    let job = run(
        st.clone(),
        pool.clone(),
        row,
        card.to_owned(),
        me.id.clone(),
    );
    Taken::Done(match super::agent_disable::detached(job).await {
        Some(Ok(Ok(()))) => match message_by_id(pool, card).await {
            Ok(row) => ok_json(row.unwrap_or_else(|| "null".to_owned())),
            Err(e) => internal(e),
        },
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

// ───────────────────────── 목록·거두기 ─────────────────────────

pub struct PassState {
    pub read: PgPool,
    /// 없으면 거두기가 503 이다.
    pub write: Option<PgPool>,
}

/// 로그인한 관리자인가. 아니면 답할 것.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
fn manager(me: &Account, auth: &Auth) -> Result<(), Response> {
    if me.is_admin && human_session(me, auth) {
        return Ok(());
    }
    Err(json_err(
        StatusCode::FORBIDDEN,
        "forbidden",
        "only a signed-in workspace admin can do this",
    ))
}

const LIST_SQL: &str = concat!(
    "select json_build_object('id', h.id, 'harness', h.harness, 'os', h.os, 'item', h.item, 'adapter', h.adapter, \
        'minVersion', h.min_version, 'tested', h.tested, 'blocked', h.blocked, \
        'testMessageId', h.test_message_id, 'reviewMessageId', h.review_message_id, \
        'testSha256', h.test_sha256, 'reviewSha256', h.review_sha256, \
        'approvedBy', h.approved_by, 'createdAt', ",
    crate::iso!("h.created_at"),
    ", 'endedAt', ",
    crate::iso!("h.ended_at"),
    ", 'endedBy', h.ended_by, 'endReason', h.end_reason) \
       from harness_pass h order by (h.ended_at is null) desc, h.created_at desc limit $1"
);

/// `GET /harness-passes` — 살아 있는 줄이 먼저다.
async fn list(
    State(st): State<Arc<PassState>>,
    RequireAccount(me, auth): RequireAccount,
) -> Response {
    if let Err(r) = manager(&me, &auth) {
        return r;
    }
    let rows: sqlx::Result<Vec<Value>> = sqlx::query_scalar(LIST_SQL)
        .bind(MAX_LIST)
        .fetch_all(&st.read)
        .await;
    match rows {
        Ok(passes) => ok_json(json!({ "passes": passes }).to_string()),
        Err(e) => internal(e),
    }
}

/// `DELETE /harness-passes/{id}` — 기록을 거둔다. 다음 읽기부터 통과가 아니다.
async fn revoke(
    State(st): State<Arc<PassState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = manager(&me, &auth) {
        return r;
    }
    if !crate::lists::is_zod_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let Some(pool) = &st.write else {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "this server cannot write",
        );
    };
    let done = async {
        let mut tx = pool.begin().await?;
        lock_writes(&mut tx).await?;
        let line: Option<Value> = sqlx::query_scalar(
            "update harness_pass set ended_at = now(), ended_by = $2::uuid, end_reason = 'revoked' \
              where id = $1::uuid and ended_at is null \
              returning jsonb_build_object('harness', harness, 'os', os, 'item', item, 'adapter', adapter, \
                'minVersion', min_version, 'tested', tested, 'blocked', blocked)",
        )
        .bind(&id)
        .bind(&me.id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(line) = line else {
            return Ok::<bool, sqlx::Error>(false);
        };
        audit(
            &mut *tx,
            "harness_pass.revoked",
            &me.id,
            &id,
            json!({ "line": line }),
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    };
    match done.await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => json_err(StatusCode::NOT_FOUND, "not_found", "no such live record"),
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: PassState,
    auth: AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    let t = crate::route_table::Table::<Arc<PassState>>::new()
        .get("/harness-passes", list)
        .delete("/harness-passes/{id}", revoke)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}
