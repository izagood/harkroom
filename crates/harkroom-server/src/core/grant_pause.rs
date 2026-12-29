//! 비밀 허락이 멈추면 비밀 주인에게 DM 카드로 알린다.
//!
//! - 알리는 정지: 정의·공통 지시문·에이전트 소유자를 바꿈, 「쓰는 차례」에 새 하네스의 줄을 더함(247 트리거), 실행 기기를 바꾸거나 뺌.
//!   에이전트 끄기·지우기로 멈춘 것은 알리지 않는다.
//! - 자리: 정지를 쓴 트랜잭션이 이번에 멈춘 허락의 id 를 모으고([`stopped_in`] · 정지 문장의 `returning`), 커밋 **뒤**에 [`notify`] 를
//!   부른다. 기다리지 않는다. 실패해도 저장은 그대로이고 로그 한 줄뿐이다. 새로 멈춘 것이 없으면 아무것도 쓰지 않는다.
//! - 받는 곳: 비밀 주인과 **처음** 멈춘 에이전트의 DM. 에이전트 이름의 시스템 줄(`serverNotice`)이다. 비밀 주인이 여럿이면 주인마다 따로다.
//! - 모으기: 같은 (비밀 주인, 고친 이, 까닭)의 마지막 정지 뒤 10분 안에 또 멈추면 그 카드에 더하고 본문도 고친다. 고치기는 푸시를
//!   보내지 않는다. 카드는 글 쓰기의 멱등 열쇠([`key_prefix`])로 찾는다 — 새 표도 새 색인도 없다. 찾기와 쓰기는 [`LOCK_SQL`] 이 줄 세운다.
//! - 카드(`meta.grantPause`)에는 에이전트·바뀐 칸 이름·고친 이·허락 id 와 멈춘 시각만 싣는다. 비밀 이름·지시문·채널은 싣지 않는다 —
//!   주인이 연 확인 창이 [`super::grant_pause_read`] 에서 읽는다. 카드는 아무것도 풀지 않는다: 푸는 길은 `secret_grant_give::reapprove` 하나다.
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use crate::auth::Account;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// 알림이 더 읽고 고치는 칸 — 글 쓰기 칸과 DM 칸(`decide_owner_notice::OWNER_NOTICE_PRIVILEGES`)에 더해 있어야 한다. 카드 고치기는
/// 글 고치기(`msg_edit`)와 같은 칸이다.
pub const PAUSE_NOTICE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret_grant.id", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("idempotency_key.key", "SELECT"),
    ("idempotency_key.author_id", "SELECT"),
    ("idempotency_key.channel_id", "SELECT"),
    ("idempotency_key.message_id", "SELECT"),
    ("message", "SELECT"),
    ("message.body", "UPDATE"),
    ("message.meta", "UPDATE"),
];

/// 한 카드에 담는 에이전트 수의 상한 — 넘으면 새 카드를 세운다.
const AGENTS_MAX: usize = 200;
/// 본문에 싣는 이름 하나의 상한(UTF-16 단위).
const NAME_MAX: usize = 80;

static POST: OnceLock<PostState> = OnceLock::new();

/// 켠다(프로세스에 한 번) — `main.rs` 가 권한을 확인한 뒤.
pub fn enable(post: PostState) {
    let _ = POST.set(post);
}

/// 켜져 있나 — 꺼져 있으면 정지 자리는 id 를 모으지 않는다.
pub fn on() -> bool {
    POST.get().is_some()
}

/// 왜 멈췄나 — 카드의 문장이 갈린다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// 정의 칸이나 공통 지시문.
    Definition,
    /// 에이전트의 소유자가 바뀜(다른 칸이 함께 바뀌었어도).
    Owner {
        from: Option<String>,
        to: Option<String>,
    },
    /// 「쓰는 차례」에 새 하네스의 줄.
    Line,
    /// 실행 기기를 바꾸거나 뺌.
    Device,
}

impl Cause {
    fn key(&self) -> &'static str {
        match self {
            Cause::Definition => "definition",
            Cause::Owner { .. } => "owner",
            Cause::Line => "line",
            Cause::Device => "device",
        }
    }
}

/// 한 번의 정지. `ids` 는 이번에 새로 멈춘 허락만이다.
#[derive(Debug, Clone)]
pub struct Stop {
    pub actor: String,
    /// 사람의 로그인 세션으로 했나 — 아니면서 비밀 주인 본인의 계정이면 「내 API 토큰으로」다.
    pub session: bool,
    pub cause: Cause,
    pub fields: Vec<String>,
    pub ids: Vec<String>,
}

impl Stop {
    pub fn new(
        actor: &str,
        session: bool,
        cause: Cause,
        fields: &[&str],
        ids: Vec<String>,
    ) -> Self {
        Stop {
            actor: actor.to_owned(),
            session,
            cause,
            fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            ids,
        }
    }
}

/// 정지 시각이 이 트랜잭션의 시작(`now()`)인 허락 — 트리거와 기기 쪽 정지 문장이 이 꼴로 쓴다.
const STOPPED_IN_SQL: &str = "select g.id::text from secret_grant g \
     where g.agent_id = $1::uuid and g.suspended_at = now() and g.suspend_reason = $2";

/// 이 트랜잭션이 `now()` 로 멈춘 허락의 id. 꺼져 있거나 읽지 못하면 비어 있다 — 세이브포인트 안에서 읽어 부른 쪽 일을 막지 않는다.
pub async fn stopped_in(tx: &mut PgConnection, agent: &str, reason: &str) -> Vec<String> {
    use sqlx::Connection;
    if !on() {
        return Vec::new();
    }
    let read = async {
        let mut sp = tx.begin().await?;
        let ids = sqlx::query_scalar(STOPPED_IN_SQL)
            .bind(agent)
            .bind(reason)
            .fetch_all(&mut *sp)
            .await?;
        sp.commit().await?;
        Ok::<Vec<String>, sqlx::Error>(ids)
    };
    read.await.unwrap_or_else(|e| {
        eprintln!(
            "front: grant pause ids not read ({})",
            crate::db_trace::kind(&e)
        );
        Vec::new()
    })
}

/// 이 트랜잭션이 멈춘 허락의 수와, 이 에이전트에 멈춘 허락이 하나라도 있는지. 알림 스위치와 상관없이 읽는다.
const DEVICE_STOPS_SQL: &str = "select count(*) filter (where g.suspended_at = now()), count(*) > 0 \
     from secret_grant g where g.agent_id = $1::uuid and g.suspended_at is not null";

/// 실행 기기를 바꾼 이.
#[derive(Clone, Copy)]
pub struct DeviceActor<'a> {
    pub id: &'a str,
    pub handle: Option<&'a str>,
    pub ip: Option<&'a str>,
}

/// 기기 쪽 정지의 기록 — 확인 창이 고친 사람과 시각을 여기서 읽고, 다시 승인이 「본 뒤 또 바뀌었나」를 본다. 정지와 한 트랜잭션이다.
/// `moved`(에이전트의 배정 기기가 실제로 바뀜)면 새로 멈춘 것이 0 이어도 멈춰 있는 허락이 있을 때 남긴다
/// (`shared_instructions_apply::suspended_audit` 와 같은 규칙). 알림이 꺼져 있어도 쓴다. 쓰지 못하면 정지는 그대로 두고 로그만 남긴다.
pub async fn device_audit(
    tx: &mut PgConnection,
    who: DeviceActor<'_>,
    agent: &str,
    reason: &str,
    moved: bool,
) {
    use sqlx::Connection;
    let write = async {
        let mut sp = tx.begin().await?;
        let (n, any): (i64, bool) = sqlx::query_as(DEVICE_STOPS_SQL)
            .bind(agent)
            .fetch_one(&mut *sp)
            .await?;
        if n > 0 || (moved && any) {
            super::shared_instructions::audit_in(
                &mut sp,
                crate::write::AuditEntry {
                    action: "secret.grant.suspended",
                    actor_id: Some(who.id),
                    actor_handle: who.handle,
                    target: Some(agent),
                    ip: who.ip,
                    detail: json!({ "reason": reason, "fields": ["operator"], "suspended": n }),
                },
            )
            .await?;
        }
        sp.commit().await
    };
    if let Err(e) = write.await {
        eprintln!(
            "front: grant pause audit not written ({})",
            crate::db_trace::kind(&e)
        );
    }
}

/// 멈춘 채인 허락과 그 비밀의 주인, 에이전트. 그 사이 다시 허락한 것은 빠진다.
const ROWS_SQL: &str = "select s.owner_account_id::text, g.agent_id::text, g.id::text, \
       to_char(g.suspended_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
     from secret_grant g join secret s on s.id = g.secret_id \
     where g.id = any($1::uuid[]) and g.suspended_at is not null order by g.suspended_at, g.agent_id, g.id";

const NAMES_SQL: &str = "select a.id::text, coalesce(nullif(a.display_name, ''), a.handle) from account a where a.id = any($1::uuid[])";

const LOCK_SQL: &str = "select pg_advisory_xact_lock(hashtextextended($1::text, 0))";

/// 이 묶음의 카드 가운데 마지막 정지가 10분 안인 것. 쓴 이가 에이전트인 DM 의 시스템 줄만 본다 — 사람이 같은 열쇠 글자로 쓴 글이
/// 카드로 읽히지 않는다.
const CARD_SQL: &str = "select m.id::text, m.meta::text from channel_member me \
       join channel c on c.id = me.channel_id and c.kind = 'dm' \
       join channel_member peer on peer.channel_id = c.id and peer.account_id <> me.account_id \
       join account a on a.id = peer.account_id and a.kind = 'agent' \
       join idempotency_key k on k.author_id = peer.account_id and k.channel_id = c.id and starts_with(k.key, $2) \
       join message m on m.id = k.message_id and m.deleted_at is null and m.kind = 'system' \
      where me.account_id = $1::uuid \
        and (m.meta->'grantPause'->>'lastAt')::timestamptz > $3::timestamptz - interval '10 minutes' \
      order by m.created_at desc limit 1";

const UPDATE_SQL: &str =
    "update message set body = $2, meta = meta || $3::jsonb where id = $1::uuid";

/// 묶음의 열쇠 앞부분. 뒤에 첫 정지 시각이 붙어 카드마다 다르다.
fn key_prefix(owner: &str, actor: &str, kind: &str) -> String {
    format!("grant-pause:{owner}:{actor}:{kind}:")
}

/// 카드의 줄에 이번 정지를 더한다(순수). 같은 에이전트는 한 줄이고, 같은 허락이 다시 멈췄으면 시각만 새것이 된다.
fn merge(items: &mut Vec<Value>, agent: &str, fields: &[String], grants: &[(String, String)]) {
    let at = match items.iter().position(|i| i["agentId"] == agent) {
        Some(at) => at,
        None => {
            items.push(json!({ "agentId": agent, "fields": [], "grants": [] }));
            items.len() - 1
        }
    };
    let item = &mut items[at];
    if let Some(have) = item["fields"].as_array_mut() {
        for f in fields {
            if !have.iter().any(|h| h == f) {
                have.push(json!(f));
            }
        }
    }
    if let Some(have) = item["grants"].as_array_mut() {
        for (id, at) in grants {
            have.retain(|g| g["id"] != json!(id));
            have.push(json!({ "id": id, "at": at }));
        }
    }
}

/// 사람이 붙인 글자를 본문에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다.
fn plain(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    super::api_results::js_slice(one.trim(), NAME_MAX)
}

/// 주격 조사 — 받침이 있으면 「이」, 없거나 한글이 아니면 「가」.
fn subject(name: &str) -> String {
    let last = name.chars().last().map_or(0, u32::from);
    let batchim = (0xac00..=0xd7a3).contains(&last) && !(last - 0xac00).is_multiple_of(28);
    format!("{name}{}", if batchim { "이" } else { "가" })
}

/// 옛 앱과 알림이 읽는 본문. 새 데스크톱은 이 글 대신 카드를 그린다.
fn body_line(kind: &str, token: bool, reapprovable: bool, actor: &str, names: &[String]) -> String {
    let n = names.len();
    let actor = subject(actor);
    let what = match (kind, token) {
        ("definition", true) => format!("내 API 토큰으로 내 에이전트 {n}개의 설정을 고쳐"),
        ("definition", false) => format!("{actor} 내 에이전트 {n}개의 설정을 고쳐"),
        ("line", _) => format!("내 에이전트 {n}개의 쓰는 차례가 바뀌어"),
        ("device", _) => format!("{actor} 내 에이전트 {n}개의 실행 기기를 바꿔"),
        _ => format!("{actor} 에이전트 {n}개의 소유자를 바꿔"),
    };
    let shown = names.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
    let more = if n > 2 {
        format!(" 외 {}개", n - 2)
    } else {
        String::new()
    };
    let next = if reapprovable {
        "데스크톱 앱의 설정 › 비밀과 API에서 다시 허락할 수 있다"
    } else {
        "내 비밀은 내 에이전트에게만 줄 수 있어 다시 허락할 수 없다"
    };
    format!("🔑 {what} 키 허락이 멈췄다 · {shown}{more} · {next}")
}

/// 한 프로세스의 알림은 한 번에 하나 — 잠금을 쥔 연결과 글 쓰기 연결, 둘만 쓴다.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 알림 한 번(기다린다) — [`notify`] 가 요청 밖에서 부른다.
pub async fn send(post: &PostState, stop: &Stop) -> sqlx::Result<()> {
    if stop.ids.is_empty() {
        return Ok(());
    }
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(ROWS_SQL)
        .bind(&stop.ids)
        .fetch_all(&post.write)
        .await?;
    // 비밀 주인 → [(에이전트, 허락 id, 시각)] — 순서는 멈춘 순서다.
    let mut by: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for (owner, agent, id, at) in rows {
        by.entry(owner).or_default().push((agent, id, at));
    }
    let _one = ONE_AT_A_TIME.lock().await;
    for (owner, rows) in &by {
        for chunk in rows
            .chunk_by(|a, b| a.0 == b.0)
            .collect::<Vec<_>>()
            .chunks(AGENTS_MAX)
        {
            // 한 주인에게 못 보내도 나머지 주인에게는 간다.
            if let Err(e) = send_to(post, stop, owner, chunk).await {
                eprintln!(
                    "front: grant pause notice failed for one owner ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    }
    Ok(())
}

async fn send_to(
    post: &PostState,
    stop: &Stop,
    owner: &str,
    agents: &[&[(String, String, String)]],
) -> sqlx::Result<()> {
    let Some(first) = agents.first().and_then(|a| a.first()) else {
        return Ok(());
    };
    let last_at = agents
        .iter()
        .flat_map(|a| a.iter().map(|g| g.2.as_str()))
        .max()
        .unwrap_or(&first.2);
    // 새 소유자가 곧 비밀 주인이면 그 사람은 다시 허락할 수 있다 — 설정이 바뀐 것으로 말한다.
    let (kind, moved) = match &stop.cause {
        Cause::Owner { to, .. } if to.as_deref() == Some(owner) => ("definition", None),
        Cause::Owner { from, to } => ("owner", Some(json!({ "from": from, "to": to }))),
        c => (c.key(), None),
    };
    let token = kind == "definition" && !stop.session && stop.actor == owner;
    let prefix = key_prefix(owner, &stop.actor, if token { "token" } else { kind });

    // 잠금만 쥐는 트랜잭션 — 새 글은 `post_in_tx` 가 제 트랜잭션으로 쓰고, 이 잠금은 그 커밋 뒤에 풀린다.
    let mut held = post.write.begin().await?;
    sqlx::query(LOCK_SQL)
        .bind(&prefix)
        .execute(&mut *held)
        .await?;
    let card: Option<(String, String)> = sqlx::query_as(CARD_SQL)
        .bind(owner)
        .bind(&prefix)
        .bind(last_at)
        .fetch_optional(&mut *held)
        .await?;
    let card = card.and_then(|(id, meta)| {
        let meta: Value = serde_json::from_str(&meta).ok()?;
        let pause = meta["grantPause"].as_object()?.clone();
        let items = pause["items"].as_array()?.clone();
        (items.len() + agents.len() <= AGENTS_MAX).then_some((id, pause, items))
    });
    let (id, mut pause, mut items) = match card {
        Some((id, pause, items)) => (Some(id), pause, items),
        None => {
            let mut p = Map::new();
            p.insert("v".into(), json!(1));
            p.insert("ownerId".into(), json!(owner));
            p.insert("actorId".into(), json!(stop.actor));
            p.insert("cause".into(), json!(kind));
            p.insert("token".into(), json!(token));
            p.insert("firstAt".into(), json!(first.2));
            (None, p, Vec::new())
        }
    };
    for rows in agents {
        let grants: Vec<(String, String)> =
            rows.iter().map(|r| (r.1.clone(), r.2.clone())).collect();
        let agent = &rows[0].0;
        merge(&mut items, agent, &stop.fields, &grants);
        if let (Some(m), Some(i)) = (&moved, items.iter_mut().find(|i| i["agentId"] == *agent)) {
            i["owner"] = m.clone();
        }
    }
    pause.insert("lastAt".into(), json!(last_at));

    let mut ask: Vec<String> = items
        .iter()
        .filter_map(|i| i["agentId"].as_str().map(str::to_owned))
        .collect();
    let order = ask.clone();
    ask.push(stop.actor.clone());
    let names: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(NAMES_SQL)
        .bind(&ask)
        .fetch_all(&mut *held)
        .await?
        .into_iter()
        .collect();
    let name = |id: &str| names.get(id).map_or_else(|| "?".to_owned(), |n| plain(n));
    let shown: Vec<String> = order.iter().map(|a| name(a)).collect();
    let body = body_line(kind, token, moved.is_none(), &name(&stop.actor), &shown);
    pause.insert("items".into(), Value::Array(items));
    let mut meta = Map::new();
    meta.insert("grantPause".into(), Value::Object(pause));

    if let Some(id) = id {
        sqlx::query(UPDATE_SQL)
            .bind(&id)
            .bind(&body)
            .bind(Value::Object(meta).to_string())
            .execute(&mut *held)
            .await?;
        super::ask_sync::announce_updated(&mut held, &id).await?;
        return held.commit().await;
    }
    let agent = &first.0;
    let dm = super::decide_owner_notice::get_or_create_dm(&post.write, agent, owner).await?;
    let audience = super::audience::audience_for(&post.write, &dm)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, &dm).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: None,
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let key = format!("{prefix}{}", first.2);
    let out = post_in_tx(
        post,
        &dm,
        agent,
        true,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    if !matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)) {
        eprintln!("front: grant pause notice not posted");
    }
    held.commit().await
}

/// 커밋 **뒤**에 알린다 — 기다리지 않는다. 꺼져 있거나 새로 멈춘 것이 없으면 아무것도 안 한다.
pub fn notify(stop: Stop) {
    let Some(post) = POST.get().filter(|_| !stop.ids.is_empty()) else {
        return;
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        if let Err(e) = send(post, &stop).await {
            eprintln!(
                "front: grant pause notice failed ({})",
                crate::db_trace::kind(&e)
            );
        }
    });
}

/// 「쓰는 차례」에 줄을 더해 멈춘 것을 알린다.
pub fn notify_line(me: &Account, session: bool, ids: Vec<String>) {
    notify(Stop::new(&me.id, session, Cause::Line, &["harnesses"], ids));
}

/// 실행 기기를 바꾸거나 빼서 멈춘 것을 알린다.
pub fn notify_device(actor: &str, session: bool, ids: Vec<String>) {
    notify(Stop::new(actor, session, Cause::Device, &["operator"], ids));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_agent_and_a_restopped_grant_takes_the_new_time() {
        let mut items = vec![];
        let g = |id: &str, at: &str| (id.to_owned(), at.to_owned());
        let f = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        merge(&mut items, "a", &f(&["instructions"]), &[g("1", "t1")]);
        merge(&mut items, "b", &f(&["harness"]), &[g("2", "t1")]);
        merge(
            &mut items,
            "a",
            &f(&["instructions", "mcpServers"]),
            &[g("1", "t2"), g("3", "t2")],
        );
        assert_eq!(
            Value::Array(items),
            json!([
                { "agentId": "a", "fields": ["instructions", "mcpServers"],
                  "grants": [{ "id": "1", "at": "t2" }, { "id": "3", "at": "t2" }] },
                { "agentId": "b", "fields": ["harness"], "grants": [{ "id": "2", "at": "t1" }] },
            ])
        );
    }

    #[test]
    fn body_says_who_what_and_where_to_go() {
        let names = |n: usize| (0..n).map(|i| format!("bot{i}")).collect::<Vec<_>>();
        assert_eq!(
            body_line("definition", false, true, "하늘", &names(8)),
            "🔑 하늘이 내 에이전트 8개의 설정을 고쳐 키 허락이 멈췄다 · bot0, bot1 외 6개 · 데스크톱 앱의 설정 › 비밀과 API에서 다시 허락할 수 있다"
        );
        assert!(body_line("definition", true, true, "x", &names(1)).contains("내 API 토큰으로"));
        assert!(
            body_line("device", false, true, "바다", &names(1))
                .contains("바다가 내 에이전트 1개의 실행 기기를 바꿔")
        );
        assert!(!body_line("line", false, true, "하늘", &names(1)).contains("하늘"));
        let moved = body_line("owner", false, false, "하늘", &names(2));
        assert!(moved.contains("소유자를 바꿔") && moved.ends_with("다시 허락할 수 없다"));
    }

    #[test]
    fn names_cannot_mention_or_break_the_line() {
        let s = plain("@all\nx");
        assert!(!s.contains('@') && !s.contains('\n'));
        assert_eq!(plain(&"x".repeat(200)).len(), NAME_MAX);
    }

    #[test]
    fn groups_split_by_owner_editor_and_cause() {
        let base = key_prefix("o", "a", "definition");
        for other in [
            key_prefix("o2", "a", "definition"),
            key_prefix("o", "a2", "definition"),
            key_prefix("o", "a", "device"),
        ] {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn never_reads_secret_values_or_names() {
        for q in [
            STOPPED_IN_SQL,
            DEVICE_STOPS_SQL,
            ROWS_SQL,
            NAMES_SQL,
            CARD_SQL,
            UPDATE_SQL,
        ] {
            assert!(!q.contains("sealed") && !q.contains("s.name"), "{q}");
        }
    }
}
