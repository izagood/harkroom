//! 공통 지시문이 **에이전트에게 닿는 쪽** — 누가 받나, 턴에 싣기, 바뀔 때의 비밀 허락 정지, 주인 알림.
//! 저장·판 기록은 [`super::shared_instructions`] 다.
//!
//! - 싣는 자리는 `GET /agent/config` 하나다([`deliver`]). 화면이 읽는 AgentView(`operator_stop::agent_view`)에는 합치지 않는다 —
//!   섞이면 화면에서 저장할 때 공통 글이 에이전트 지시문 안에 들어간다.
//! - 「실리는 글이 바뀐 에이전트」는 저장·되돌리기·받기 바꾸기를 같은 식으로 센다([`Row::affected`]): 바꾸기 전에 실리던 글과 뒤에
//!   실릴 글을 견준다.
//! - 그 에이전트의 비밀 허락은 **비밀 주인이 바꾼 사람 본인인 것만** 남기고 정지한다([`super::grant_keep::suspend_others`]). 부르는 길은 전부 사람의
//!   로그인 세션만 받는다. 에이전트 지시문 등 정의 칸이 함께 바뀌면 정의 저장의 규칙([`super::grant_keep`])이다.
//! - 정지하거나 이미 정지된 허락이 있으면 에이전트마다 `secret.grant.suspended` 를 남긴다 — 다시 승인할 때 「본 뒤에 또
//!   바뀌었나」를 이 줄로 본다. 새 판·받기·정지·감사는 부르는 쪽의 한 트랜잭션이다.
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use super::shared_instructions::audit_in;
use crate::auth::Account;
use crate::write::AuditEntry;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// 저장 길의 권한에 더해 쓰기 풀에 있어야 하는 것.
pub const APPLY_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_config", "SELECT"),
    ("agent_config.account_id", "INSERT"),
    ("agent_config.shared_instructions", "INSERT"),
    ("agent_config.shared_instructions", "UPDATE"),
    ("agent_config.updated_at", "UPDATE"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
];

/// [`deliver`] 가 읽는 표 — 러너의 설정 조회는 읽기 풀로 돈다(쓰기 풀이 차도 턴이 시작되게).
pub const DELIVER_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("shared_instructions_revision", "SELECT"),
];

static DELIVER: AtomicBool = AtomicBool::new(false);

/// 턴에 싣기를 켠다. 켜진 뒤 공통 지시문을 못 읽으면 `/agent/config` 가 500 이라 턴이 시작되지 않는다(규칙 없이 도는 것보다 낫다).
pub fn enable_delivery() {
    DELIVER.store(true, Ordering::Relaxed);
}

/// 받기 판정 한 조각 — `c`(agent_config)와 지금 판을 쓴 사람. 정한 값이 없으면 그 사람이 주인일 때만 받는다.
macro_rules! receives {
    ($author:literal) => {
        concat!(
            "coalesce(c.shared_instructions, c.owner_account_id = ",
            $author,
            ", false)"
        )
    };
}

/// 자기 지시문과 실릴 공통 글을 **한 문장**으로 읽는다 — 「옛 규칙 빼기 + 받기 켬」을 한 번에 저장하는 사이에 읽어도 규칙이 두 번
/// 실리거나 빠지지 않는다.
const DELIVER_SQL: &str = concat!(
    "select coalesce(c.instructions, ''), case when ",
    receives!("h.author_id"),
    " then nullif(h.body, '') end \
       from account a left join agent_config c on c.account_id = a.id \
       left join (select author_id, body from shared_instructions_revision order by revision desc limit 1) h on true \
      where a.id = $1::uuid"
);

const SHARED_HEAD: &str = "[공통 지시문 — 여러 에이전트가 함께 지킨다. 아래 「이 에이전트의 지시문」과 어긋나면 그쪽을 따른다]";
const OWN_HEAD: &str = "[이 에이전트의 지시문]";

/// 모델이 받는 글 — 공통 지시문이 앞, 에이전트 지시문이 뒤.
pub fn compose(shared: &str, own: &str) -> String {
    if own.trim().is_empty() {
        return format!("{SHARED_HEAD}\n{shared}");
    }
    format!("{SHARED_HEAD}\n{shared}\n\n{OWN_HEAD}\n{own}")
}

/// 러너에게 줄 뷰에 공통 지시문을 합친다. 실을 것이 없으면 받은 글자를 **그대로** 돌려준다.
pub async fn deliver(pool: &PgPool, agent: &str, view: String) -> sqlx::Result<String> {
    if !DELIVER.load(Ordering::Relaxed) {
        return Ok(view);
    }
    let row: Option<(String, Option<String>)> = sqlx::query_as(DELIVER_SQL)
        .bind(agent)
        .fetch_optional(pool)
        .await?;
    let Some((own, Some(shared))) = row else {
        return Ok(view);
    };
    let mut v: Value =
        serde_json::from_str(&view).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    v["instructions"] = json!(compose(&shared, &own));
    Ok(v.to_string())
}

/// 무엇을 바꾸나.
pub enum Change<'a> {
    /// 새 판 저장·되돌리기.
    Save,
    /// 받기 바꾸기 — 에이전트 id → 켬/끔.
    Receive(&'a BTreeMap<String, bool>),
}

/// 에이전트 하나가 이 변경으로 어떻게 되나.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub handle: String,
    pub display_name: String,
    pub owner: Option<String>,
    pub setting: Option<bool>,
    pub before: bool,
    pub after: bool,
    /// 실리는 글이 바뀌나.
    pub affected: bool,
    /// 바꾼 사람이 비밀 주인이라 남는 허락·정지할 허락.
    pub keep: i64,
    pub suspend: i64,
}

type RowSql = (
    String,
    String,
    String,
    Option<String>,
    Option<bool>,
    bool,
    i64,
    i64,
);

/// `$1` = 바꾸는 사람, `$2` = 지금 판을 쓴 사람(없으면 null).
const ROWS_SQL: &str = concat!(
    "select a.id::text, a.handle, a.display_name, c.owner_account_id::text, c.shared_instructions, ",
    receives!("$2::uuid"),
    ", (select count(*) from secret_grant g join secret s on s.id = g.secret_id \
          where g.agent_id = a.id and g.suspended_at is null and s.owner_account_id = $1::uuid), \
       (select count(*) from secret_grant g join secret s on s.id = g.secret_id \
          where g.agent_id = a.id and g.suspended_at is null and s.owner_account_id <> $1::uuid) \
       from account a left join agent_config c on c.account_id = a.id \
      where a.kind = 'agent' and a.deleted_at is null order by a.id"
);

/// 받는 이와 영향을 센다. `old`·`new` 는 바꾸기 전후의 공통 글, `author` 는 지금 판을 쓴 사람.
pub async fn plan(
    conn: &mut PgConnection,
    actor: &str,
    author: Option<&str>,
    old: &str,
    new: &str,
    change: &Change<'_>,
) -> sqlx::Result<Vec<Row>> {
    let rows: Vec<RowSql> = sqlx::query_as(ROWS_SQL)
        .bind(actor)
        .bind(author)
        .fetch_all(conn)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, handle, display_name, owner, setting, before, keep, suspend)| {
                let after = match change {
                    Change::Save => {
                        before || (setting.is_none() && owner.as_deref() == Some(actor))
                    }
                    Change::Receive(m) => m.get(&id).copied().unwrap_or(before),
                };
                let text = |on: bool, t| if on { t } else { "" };
                Row {
                    affected: text(before, old) != text(after, new),
                    id,
                    handle,
                    display_name,
                    owner,
                    setting,
                    before,
                    after,
                    keep,
                    suspend,
                }
            },
        )
        .collect())
}

/// 화면이 본 계획의 지문 — 판, 새 글, 받는 이, 허락 수가 하나라도 다르면 다르다.
pub fn token(revision: i64, new: &str, rows: &[Row]) -> String {
    let seen: Vec<Value> = rows
        .iter()
        .filter(|r| r.before || r.after)
        .map(|r| json!([r.id, r.before, r.after, r.affected, r.keep, r.suspend]))
        .collect();
    crate::auth::hash_token(&json!([revision, new, seen]).to_string())
}

/// 확인 창에 보일 것.
pub fn preview_json(revision: i64, new: &str, rows: &[Row], me: &Account) -> Value {
    let affected: Vec<Value> = rows
        .iter()
        .filter(|r| r.affected)
        .map(|r| {
            json!({ "agentId": r.id, "handle": r.handle, "displayName": r.display_name,
                "ownerAccountId": r.owner, "mine": r.owner.as_deref() == Some(me.id.as_str()),
                "receivesBefore": r.before, "receivesAfter": r.after,
                "grantsKept": r.keep, "grantsSuspended": r.suspend })
        })
        .collect();
    let sum = |f: fn(&Row) -> i64| rows.iter().filter(|r| r.affected).map(f).sum::<i64>();
    json!({
        "token": token(revision, new, rows),
        "revision": revision,
        "receivers": rows.iter().filter(|r| r.after).count(),
        "agents": rows.len(),
        "grantsKept": sum(|r| r.keep),
        "grantsSuspended": sum(|r| r.suspend),
        "affected": affected,
    })
}

/// 이 변경이 받기 칸에 새로 쓸 값 — 저장이면 받게 된 null 을 true 로 굳힌다. 그대로 둘 줄이면 `None`.
fn new_setting(r: &Row, change: &Change<'_>) -> Option<bool> {
    match change {
        Change::Save => (r.after && r.setting.is_none()).then_some(true),
        Change::Receive(m) => m.get(&r.id).copied().filter(|on| r.setting != Some(*on)),
    }
}

/// [`plan`] 과 같고, 이 변경이 닿는 에이전트를 id 순으로 잠근 뒤 **다시** 센 것을 돌려준다([`super::grant_keep::lock`]). 기다리는 사이
/// 달라진 허락은 화면이 본 계획의 지문([`token`])과 어긋나 저장이 거절된다. 부르는 쪽이 [`super::shared_instructions::LOCK_SQL`] 을
/// 쥐고, 표에 쓰기 앞에 부른다.
pub async fn plan_locked(
    conn: &mut PgConnection,
    actor: &str,
    author: Option<&str>,
    old: &str,
    new: &str,
    change: &Change<'_>,
) -> sqlx::Result<Vec<Row>> {
    let rows = plan(conn, actor, author, old, new, change).await?;
    for r in &rows {
        if r.affected || new_setting(r, change).is_some() {
            super::grant_keep::lock(conn, &r.id).await?;
        }
    }
    plan(conn, actor, author, old, new, change).await
}

/// 받기 칸 쓰기([`new_setting`]).
pub(crate) async fn write_settings(
    conn: &mut PgConnection,
    rows: &[Row],
    change: &Change<'_>,
) -> sqlx::Result<()> {
    for r in rows {
        let Some(on) = new_setting(r, change) else {
            continue;
        };
        sqlx::query(
            "insert into agent_config (account_id, shared_instructions) values ($1::uuid, $2) \
             on conflict (account_id) do update set shared_instructions = excluded.shared_instructions, updated_at = now()",
        )
        .bind(&r.id)
        .bind(on)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// 주인이 바뀌었으면 받기를 「아직 안 정함」으로 되돌린다 — 새 주인이 읽고 켤 때까지 앞 주인의 선택으로 받지 않는다.
/// `before` 는 같은 트랜잭션에서 바꾸기 전에 읽은 (주인, 받기)다. 정한 값이 없으면 쓰지 않는다: 이 칸의 UPDATE 권한을 아직 주지
/// 않은 서버에서도 주인 바꾸기는 된다. 부르는 쪽이 [`super::shared_instructions::LOCK_SQL`] 을 쥔다.
pub(crate) async fn reset_on_new_owner(
    conn: &mut PgConnection,
    agent: &str,
    before: (Option<String>, Option<bool>),
) -> sqlx::Result<()> {
    let (owner, setting) = before;
    if setting.is_none() {
        return Ok(());
    }
    sqlx::query(
        "update agent_config set shared_instructions = null \
          where account_id = $1::uuid and owner_account_id is distinct from $2::uuid",
    )
    .bind(agent)
    .bind(owner)
    .execute(conn)
    .await
    .map(|_| ())
}

/// 누가 바꿨나(감사 칸).
#[derive(Clone, Copy)]
pub struct Actor<'a> {
    pub me: &'a Account,
    pub ip: Option<&'a str>,
}

/// 계획을 적용한다 — 받기 칸, 허락 정지, 에이전트마다 감사. 부르는 쪽이 에이전트를 잠그고([`plan_locked`]) 커밋하고, 돌려받은 멈춘 허락을 알린다([`super::grant_pause`]).
pub async fn apply(
    conn: &mut PgConnection,
    who: Actor<'_>,
    revision: i64,
    rows: &[Row],
    change: &Change<'_>,
) -> sqlx::Result<Vec<String>> {
    write_settings(conn, rows, change).await?;
    let mut stopped = Vec::new();
    for r in rows.iter().filter(|r| r.affected) {
        let s = super::grant_keep::suspend_others(&mut *conn, &r.id, &who.me.id).await?;
        // 이 길은 사람의 로그인 세션만 온다.
        super::mcp_login_hand::halt(conn, &r.id, &who.me.id, true).await?;
        let fields = &["sharedInstructions"];
        suspended_audit(conn, who, &r.id, Some(revision), fields, s.n).await?;
        stopped.extend(s.ids);
    }
    Ok(stopped)
}

/// `secret.grant.suspended` 한 줄(공통 지시문이 함께 바뀌었으면 그 판도) — 이번에 멈춘 것이 0 이어도 멈춰 있는 허락이 있으면 남긴다.
pub async fn suspended_audit(
    conn: &mut PgConnection,
    who: Actor<'_>,
    agent: &str,
    revision: Option<i64>,
    fields: &[&str],
    n: u64,
) -> sqlx::Result<()> {
    let any: bool = sqlx::query_scalar(
        "select exists (select 1 from secret_grant where agent_id = $1::uuid and suspended_at is not null)",
    )
    .bind(agent)
    .fetch_one(&mut *conn)
    .await?;
    if !any {
        return Ok(());
    }
    let mut detail = json!({ "reason": "definition_changed", "fields": fields, "suspended": n });
    if let Some(revision) = revision {
        detail["sharedRevision"] = json!(revision);
    }
    audit_in(
        conn,
        AuditEntry {
            action: "secret.grant.suspended",
            actor_id: Some(&who.me.id),
            actor_handle: Some(&who.me.handle),
            target: Some(agent),
            ip: who.ip,
            detail,
        },
    )
    .await
}

/// 공통 지시문이 바뀌어 멈춘 허락을 비밀 주인에게 알린다 — 이 길은 사람의 로그인 세션만 받는다.
pub fn notify_stopped(me: &Account, stopped: Vec<String>) {
    use super::grant_pause as pause;
    let fields = &["sharedInstructions"];
    let cause = pause::Cause::Definition;
    pause::notify(pause::Stop::new(&me.id, true, cause, fields, stopped));
}

static POST: OnceLock<PostState> = OnceLock::new();

/// 주인 알림을 켠다(프로세스에 한 번) — 글 쓰기 칸과 DM 칸이 다 있을 때만.
pub fn enable_notices(post: PostState) {
    let _ = POST.set(post);
}

/// 주인 한 사람에게 갈 알림 — 남이 바꿔서 실리는 글이 달라진 자기 에이전트들.
#[derive(Debug, PartialEq, Eq)]
pub struct Notice {
    pub owner: String,
    /// DM 을 세울 에이전트(첫 번째).
    pub agent: String,
    pub agents: usize,
    pub suspended: i64,
}

/// 무엇이 바뀌었나 — 문장이 갈린다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// 새 판 저장·되돌리기.
    Saved,
    /// 받기를 껐다 — 켜기는 주인만 하므로 남이 바꾼 받기는 늘 끄기다.
    ReceiveOff,
}

/// 주인마다 하나로 모은다. 바꾼 사람 자신과 주인 없는 에이전트는 뺀다.
pub fn notices(rows: &[Row], actor: &str) -> Vec<Notice> {
    let mut by: HashMap<&str, Notice> = HashMap::new();
    for r in rows.iter().filter(|r| r.affected) {
        let Some(owner) = r.owner.as_deref().filter(|o| *o != actor) else {
            continue;
        };
        let n = by.entry(owner).or_insert_with(|| Notice {
            owner: owner.to_owned(),
            agent: r.id.clone(),
            agents: 0,
            suspended: 0,
        });
        n.agents += 1;
        n.suspended += r.suspend;
    }
    let mut out: Vec<Notice> = by.into_values().collect();
    out.sort_by(|a, b| a.owner.cmp(&b.owner));
    out
}

/// 본문과 meta — 누가, 몇 판, 에이전트 몇, 멈춘 허락 몇. 공통 지시문의 글은 싣지 않는다. 시각은 글의 시각이다.
/// 앱은 `meta.i18n` 으로 제 언어로 적고(키 표 `packages/shared/src/systemI18n.ts`), 본문은 옛 앱·알림이 읽는다.
pub fn notice_line(
    kind: NoticeKind,
    n: &Notice,
    actor_id: &str,
    actor: &str,
    revision: i64,
) -> (String, Map<String, Value>) {
    let actor = actor.replace('@', "＠");
    let (agents, suspended) = (n.agents, n.suspended);
    let mut args = json!({ "actorId": actor_id, "agents": agents, "suspended": suspended });
    let (key, body) = match kind {
        NoticeKind::Saved => {
            args["revision"] = json!(revision);
            (
                "system.sharedInstructions.saved",
                format!(
                    "📌 {actor} 가 공통 지시문을 바꿨다({revision}판) · 실리는 글이 달라진 내 에이전트 {agents}명 · 멈춘 비밀 허락 {suspended}개 · 설정 › 에이전트 › 공통 지시문에서 글을 읽고 받기를 끌 수 있다"
                ),
            )
        }
        NoticeKind::ReceiveOff => (
            "system.sharedInstructions.receiveOff",
            format!(
                "📌 {actor} 가 내 에이전트 {agents}명의 공통 지시문 받기를 껐다 · 멈춘 비밀 허락 {suspended}개 · 받기는 설정 › 에이전트 › 공통 지시문에서 다시 켤 수 있다"
            ),
        ),
    };
    let mut meta = Map::new();
    meta.insert("i18n".into(), json!({ "key": key, "args": args }));
    meta.insert(
        "sharedInstructions".into(),
        json!({ "actorId": actor_id, "revision": revision, "agents": n.agents, "suspended": n.suspended }),
    );
    (body, meta)
}

async fn send(
    post: &PostState,
    kind: NoticeKind,
    n: &Notice,
    actor: (&str, &str),
    revision: i64,
) -> sqlx::Result<()> {
    let dm = super::decide_owner_notice::get_or_create_dm(&post.write, &n.agent, &n.owner).await?;
    let audience = super::audience::audience_for(&post.write, &dm)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, &dm).await?;
    let (body, meta) = notice_line(kind, n, actor.0, actor.1, revision);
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
    let out = post_in_tx(
        post, &dm, &n.agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    if !matches!(out, Outcome::Posted { .. }) {
        eprintln!("front: shared instructions notice not posted");
    }
    Ok(())
}

/// 커밋 **뒤**에 주인들에게 알린다 — 기다리지 않고, 실패해도 저장은 그대로다(로그만).
pub fn notify(kind: NoticeKind, rows: &[Row], me: &Account, revision: i64) {
    let list = notices(rows, &me.id);
    let Some(post) = POST.get() else {
        if !list.is_empty() {
            eprintln!(
                "front: shared instructions notice off — {} owner(s) not told",
                list.len()
            );
        }
        return;
    };
    let (id, handle) = (me.id.clone(), me.handle.clone());
    tokio::spawn(async move {
        for n in &list {
            if let Err(e) = send(post, kind, n, (&id, &handle), revision).await {
                eprintln!(
                    "front: shared instructions notice failed ({})",
                    e.as_database_error().map_or("io", |_| "db")
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, owner: Option<&str>, affected: bool, suspend: i64) -> Row {
        Row {
            id: id.into(),
            handle: id.into(),
            display_name: id.into(),
            owner: owner.map(str::to_owned),
            setting: None,
            before: false,
            after: true,
            affected,
            keep: 0,
            suspend,
        }
    }

    #[test]
    fn composed_text_puts_shared_first_and_says_who_wins() {
        let t = compose("Be brief.", "Write docs.");
        assert!(t.find("Be brief.").unwrap() < t.find("Write docs.").unwrap());
        assert!(t.starts_with(SHARED_HEAD) && t.contains(OWN_HEAD));
        assert!(!compose("Be brief.", " ").contains(OWN_HEAD));
    }

    #[test]
    fn one_notice_per_other_owner() {
        let rows = [
            row("a", Some("o1"), true, 1),
            row("b", Some("o1"), true, 2),
            row("c", Some("me"), true, 0),
            row("d", None, true, 0),
            row("e", Some("o2"), false, 0),
        ];
        let n = notices(&rows, "me");
        assert_eq!(
            n,
            [Notice {
                owner: "o1".into(),
                agent: "a".into(),
                agents: 2,
                suspended: 3
            }]
        );
        let (body, meta) = notice_line(NoticeKind::Saved, &n[0], "me", "x@y", 4);
        assert!(!body.contains('@') && body.contains("4판"));
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.sharedInstructions.saved",
                "args": { "actorId": "me", "revision": 4, "agents": 2, "suspended": 3 } })
        );
        let (body, meta) = notice_line(NoticeKind::ReceiveOff, &n[0], "me", "x@y", 4);
        assert!(!body.contains('@') && body.contains("받기를 껐다") && body.contains("허락 3개"));
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.sharedInstructions.receiveOff",
                "args": { "actorId": "me", "agents": 2, "suspended": 3 } })
        );
    }

    #[test]
    fn token_moves_with_receivers_and_grants() {
        let base = [row("a", Some("o"), true, 1)];
        let t = token(1, "x", &base);
        assert_eq!(t, token(1, "x", &base));
        assert_ne!(t, token(2, "x", &base));
        assert_ne!(t, token(1, "y", &base));
        assert_ne!(t, token(1, "x", &[row("a", Some("o"), true, 2)]));
        assert_ne!(
            t,
            token(1, "x", &[base[0].clone(), row("b", None, true, 0)])
        );
    }
}
