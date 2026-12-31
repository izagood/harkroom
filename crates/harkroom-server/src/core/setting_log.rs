//! 설정 변경 기록 읽기와, 이미 적힌 값을 사람이 가리는 길.
//!
//! - 기록은 **그 변경을 맡긴 사람**(되돌린 줄은 되돌린 사람)에게만 보인다 — 지시문·자동화 본문·풀 이름이 들어 있다. 관리자에게도 남의 것은 주지 않는다.
//!   로그인한 앱에서만 읽는다. 에이전트와 API 토큰은 닿지 못한다.
//! - 적을 때 비밀인 줄 몰랐던 값은 사람이 [`withhold`] 로 가린다. 지우는 곳은 셋이다: 변경 기록의 그 칸, 승인 카드(기다리는 중이면 닫는다),
//!   스킬의 이전 판과 확인된 본문(스킬을 정하는 관리자만). 가린 것은 되돌아오지 않는다.
//! - 받은 값은 SQL·감사·로그·답 어디에도 싣지 않는다. 견주기는 서버의 비밀 검사와 같다([`crate::secrets::leak`]).
//! - 카드를 먼저 닫는다: 요청 줄 잠금이 승인과 차례를 세우므로, 먼저 끝난 승인이 적은 기록까지 뒤에서 훑는다.
use super::setting_change::WITHHELD;
use super::shared_instructions::{audit_in, human_session};
use super::{setting_card, setting_skill};
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::secrets::keyring::SecretBytes;
use crate::secrets::leak::{LEAK_MIN_CHARS, LeakHit, LeakSecret, collect_strings, find_in_texts};
use crate::trust_proxy::TrustProxy;
use crate::write::AuditEntry;
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use futures_core::Stream;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 가리는 길이 카드([`setting_card`])·스킬([`setting_skill::PRIVILEGES`]) 권한에 더해 쓰는 것. 기록을 읽는 데에는 들지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("setting_change.fields", "UPDATE"),
    ("setting_request.changes", "UPDATE"),
    ("setting_request.digest", "UPDATE"),
    ("setting_request.detail", "UPDATE"),
];

const PAGE: i64 = 30;

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 가리는 데 드는 권한이 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

fn can_withhold() -> bool {
    READY.load(Ordering::Acquire) && setting_card::ready() && setting_skill::ready()
}

pub struct LogState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

fn answer(status: StatusCode, v: &Value) -> Response {
    let mut r = crate::directory::json_ok(v.to_string());
    *r.status_mut() = status;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn needs_human() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "human_session_required",
        "only a signed-in human can read or edit the record of setting changes",
    )
}

fn bad(message: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "bad_request", message)
}

// ───────────────────────── 읽기 ─────────────────────────

/// 이 줄 `c` 를 `$1` 이 볼 수 있나.
macro_rules! visible {
    () => {
        "coalesce(c.granted_by, c.decided_by) = $1::uuid"
    };
}

/// `$2` 이 줄 다음부터 · `$3` 종류 · `$4` 바꾼 에이전트 · `$5` 묶음 · `$6` 수. 이름은 지금 이름이고, 대상이 없으면 null 이다.
const LIST_SQL: &str = concat!(
    "select jsonb_build_object('id', c.id, 'batchId', c.batch_id, \
         'createdAt', to_char(c.created_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
         'how', c.how, 'agentId', c.agent_id, 'decidedBy', c.decided_by, 'action', c.action, \
         'kind', c.target_kind, 'targetId', c.target_id, 'fields', c.fields, \
         'channelId', c.channel_id, 'threadRootId', c.thread_root_id, 'reverts', c.reverts, \
         'revertedBy', (select r.id from setting_change r where r.reverts = c.id order by r.created_at desc, r.id limit 1), \
         'targetName', case c.target_kind \
            when 'agent' then (select a.handle from account a where a.id::text = c.target_id and a.deleted_at is null) \
            when 'automation' then (select u.name from automation u where u.id::text = c.target_id \
                                      and u.owner_id = $1::uuid and u.deleted_at is null) \
            else (select s.slug from workspace_skill s where s.slug = c.target_id) end) \
       from setting_change c where ",
    visible!(),
    " and ($2::uuid is null or (c.created_at, c.id) < (select b.created_at, b.id from setting_change b where b.id = $2::uuid)) \
        and ($3::text is null or c.target_kind = $3) and ($4::uuid is null or c.agent_id = $4::uuid) \
        and ($5::uuid is null or c.batch_id = $5::uuid) \
      order by c.created_at desc, c.id desc limit $6"
);

const COUNTS_SQL: &str = concat!(
    "select coalesce(jsonb_object_agg(k, n), '{}'::jsonb) from (select c.target_kind k, count(*) n from setting_change c where ",
    visible!(),
    " group by 1) q"
);

const AGENTS_SQL: &str = concat!(
    "select coalesce(jsonb_object_agg(k, v), '{}'::jsonb) from (select c.agent_id k, jsonb_build_object('total', count(*), \
         'last7Days', count(*) filter (where c.created_at > now() - interval '7 days'), \
         'lastAt', to_char(max(c.created_at) at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) v \
       from setting_change c where c.agent_id is not null and ",
    visible!(),
    " group by 1) q"
);

#[derive(Default)]
struct Asked {
    before: Option<String>,
    kind: Option<String>,
    agent: Option<String>,
    batch: Option<String>,
}

/// 모르는 칸과 두 번 적은 칸은 거절한다 — 거르지 않은 목록을 거른 것으로 읽지 않게.
fn asked(raw: &str) -> Option<Asked> {
    let mut q = Asked::default();
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        let slot = match &*k {
            "before" => &mut q.before,
            "kind" => &mut q.kind,
            "agentId" => &mut q.agent,
            "batchId" => &mut q.batch,
            _ => return None,
        };
        let ok = match &*k {
            "kind" => ["agent", "automation", "skill"].contains(&&*v),
            _ => is_zod_uuid(&v),
        };
        if !ok || slot.replace(v.into_owned()).is_some() {
            return None;
        }
    }
    Some(q)
}

/// `GET /setting-changes` — 새것부터 한 쪽. `next` 를 `before` 로 주면 이어서 읽는다.
async fn list(
    State(st): State<Arc<LogState>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    let Some(q) = asked(raw.as_deref().unwrap_or_default()) else {
        return bad(
            "before, agentId and batchId take an id; kind takes agent, automation or skill",
        );
    };
    match read(&st.write, &me.id, &q).await {
        Ok(v) => answer(StatusCode::OK, &v),
        Err(e) => internal(e),
    }
}

async fn read(pool: &PgPool, me: &str, q: &Asked) -> sqlx::Result<Value> {
    let mut rows: Vec<Value> = sqlx::query_scalar(LIST_SQL)
        .bind(me)
        .bind(&q.before)
        .bind(&q.kind)
        .bind(&q.agent)
        .bind(&q.batch)
        .bind(PAGE + 1)
        .fetch_all(pool)
        .await?;
    let more = rows.len() as i64 > PAGE;
    rows.truncate(PAGE as usize);
    let next = rows.last().filter(|_| more).map(|r| r["id"].clone());
    let counts: Value = sqlx::query_scalar(COUNTS_SQL)
        .bind(me)
        .fetch_one(pool)
        .await?;
    let agents: Value = sqlx::query_scalar(AGENTS_SQL)
        .bind(me)
        .fetch_one(pool)
        .await?;
    Ok(json!({
        "changes": rows, "next": next, "counts": counts, "agents": agents, "canWithhold": can_withhold(),
    }))
}

// ───────────────────────── 가리기 ─────────────────────────

/// 가릴 값. `Debug` 를 두지 않는다.
struct Needle(Vec<LeakSecret>);

impl Needle {
    /// 서버의 비밀 견주기와 같은 하한보다 짧으면 없다 — 다른 글까지 가린다.
    fn new(value: &str) -> Option<Self> {
        let hit = LeakHit {
            id: String::new(),
            name: String::new(),
        };
        let raw = SecretBytes::from_vec(value.as_bytes().to_vec());
        (value.trim().encode_utf16().count() >= LEAK_MIN_CHARS)
            .then(|| Needle(vec![LeakSecret::new(hit, raw)]))
    }

    fn hits(&self, v: &Value) -> bool {
        !find_in_texts(&self.0, &collect_strings(v)).is_empty()
    }

    fn hits_text(&self, s: &str) -> bool {
        !find_in_texts(&self.0, &[s]).is_empty()
    }

    /// 기록의 칸들. 앞뒤 가운데 하나에라도 있으면 그 칸을 통째로 가린다. 없으면 `None`.
    fn fields(&self, fields: &Value, by: &str) -> Option<Value> {
        let mut out = fields.clone();
        let mut any = false;
        for f in out.as_object_mut()?.values_mut() {
            if ["before", "after"].iter().any(|k| self.hits(&f[*k])) {
                *f = json!({ WITHHELD: true, "by": by });
                any = true;
            }
        }
        any.then_some(out)
    }

    /// 카드에 보인 것. 없으면 `None`.
    fn detail(&self, detail: &Value) -> Option<Value> {
        const HIDDEN: &str = "•••";
        let mut out = detail.clone();
        let mut any = false;
        let mut hide = |v: &mut Value| {
            if self.hits(v) {
                *v = json!(HIDDEN);
                any = true;
            }
        };
        for c in out["changes"].as_array_mut().into_iter().flatten() {
            if let Some(n) = c.get_mut("name") {
                hide(n);
            }
            let fields = c.get_mut("fields").and_then(Value::as_object_mut);
            for f in fields.into_iter().flat_map(|m| m.values_mut()) {
                for k in ["before", "after"] {
                    if let Some(v) = f.get_mut(k) {
                        hide(v);
                    }
                }
            }
        }
        let names = out.pointer_mut("/losses/automations/names");
        for n in names.and_then(Value::as_array_mut).into_iter().flatten() {
            hide(n);
        }
        any.then_some(out)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    changes: u64,
    cards: u64,
    /// `cards` 가운데 아직 기다리는 것 — 가리면 닫힌다.
    waiting: u64,
    versions: u64,
    /// 확인된 본문이 사라져, 설정을 맡은 에이전트가 다시 확인할 때까지 받지 못하는 스킬.
    confirmed: u64,
}

impl Found {
    fn json(&self, applied: bool) -> Value {
        json!({
            "applied": applied, "changes": self.changes, "cards": self.cards, "waitingCards": self.waiting,
            "skillVersions": self.versions, "confirmedSkills": self.confirmed,
        })
    }

    fn none(&self) -> bool {
        self.changes + self.cards + self.versions + self.confirmed == 0
    }
}

type CardRow = (String, bool, Value, Value);

async fn next<S: Stream + ?Sized>(rows: &mut Pin<Box<S>>) -> Option<S::Item> {
    std::future::poll_fn(|cx| rows.as_mut().poll_next(cx)).await
}

/// 찾는다. `apply` 면 같은 트랜잭션에서 가린다. 글은 한 줄씩 읽어 걸린 것만 쥔다.
async fn sweep(
    conn: &mut PgConnection,
    me: &Account,
    needle: &Needle,
    apply: bool,
) -> sqlx::Result<Found> {
    let mut out = Found::default();
    let mut cards: Vec<(String, bool, Value)> = Vec::new();
    {
        let mut rows = sqlx::query_as::<_, CardRow>(
            "select s.request_id::text, p.status = 'pending', s.changes, s.detail from setting_request s \
               join permission_request p on p.id = s.request_id where s.granted_by = $1::uuid order by s.request_id",
        )
        .bind(&me.id)
        .fetch(&mut *conn);
        while let Some(r) = next(&mut rows).await {
            let (id, waiting, changes, detail) = r?;
            let shown = needle.detail(&detail);
            if shown.is_some() || needle.hits(&changes) {
                cards.push((id, waiting, shown.unwrap_or(detail)));
            }
        }
    }
    for (id, waiting, detail) in cards {
        out.cards += 1;
        out.waiting += u64::from(waiting);
        if apply {
            // 승인이 먼저 끝났으면 닫을 것이 없다. 아니면 원문이 없는 카드는 승인할 수 없으므로 닫는다.
            setting_card::close_in(conn, &id, "changed", &me.id).await?;
            sqlx::query(
                "update setting_request set changes = '[]'::jsonb, digest = '', detail = $2 where request_id = $1::uuid",
            )
            .bind(&id)
            .bind(detail)
            .execute(&mut *conn)
            .await?;
        }
    }

    // 스킬은 관리자가 정한다.
    if me.role == "owner" || me.role == "admin" {
        let mut versions: Vec<i64> = Vec::new();
        {
            let mut rows = sqlx::query_as::<_, (i64, String)>(
                "select id, body from workspace_skill_revision order by id",
            )
            .fetch(&mut *conn);
            while let Some(r) = next(&mut rows).await {
                let (id, body) = r?;
                if needle.hits_text(&body) {
                    versions.push(id);
                }
            }
        }
        let mut confirmed: Vec<String> = Vec::new();
        {
            let mut rows = sqlx::query_as::<_, (String, String)>(
                "select slug, confirmed_body from workspace_skill where confirmed_body is not null order by slug",
            )
            .fetch(&mut *conn);
            while let Some(r) = next(&mut rows).await {
                let (slug, body) = r?;
                if needle.hits_text(&body) {
                    confirmed.push(slug);
                }
            }
        }
        out.versions = versions.len() as u64;
        out.confirmed = confirmed.len() as u64;
        if apply {
            // 일부만 가린 본문으로 되돌리면 그 글이 지시가 된다 — 판을 지운다.
            sqlx::query("delete from workspace_skill_revision where id = any($1)")
                .bind(versions)
                .execute(&mut *conn)
                .await?;
            sqlx::query("update workspace_skill set confirmed_body = null where slug = any($1)")
                .bind(confirmed)
                .execute(&mut *conn)
                .await?;
        }
    }

    let mut changes: Vec<(String, Value)> = Vec::new();
    {
        let mut rows = sqlx::query_as::<_, (String, Value)>(concat!(
            "select c.id::text, c.fields from setting_change c where ",
            visible!(),
            " order by c.id"
        ))
        .bind(&me.id)
        .fetch(&mut *conn);
        while let Some(r) = next(&mut rows).await {
            let (id, fields) = r?;
            if let Some(f) = needle.fields(&fields, &me.id) {
                changes.push((id, f));
            }
        }
    }
    out.changes = changes.len() as u64;
    if apply {
        for (id, fields) in changes {
            sqlx::query("update setting_change set fields = $2 where id = $1::uuid")
                .bind(id)
                .bind(fields)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(out)
}

async fn run(
    pool: PgPool,
    me: Account,
    ip: Option<String>,
    needle: Needle,
    apply: bool,
) -> sqlx::Result<Found> {
    let mut tx = pool.begin().await?;
    let found = sweep(&mut tx, &me, &needle, apply).await?;
    if apply && !found.none() {
        audit_in(
            &mut tx,
            AuditEntry {
                action: "setting_record.withheld",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: None,
                ip: ip.as_deref(),
                detail: found.json(true),
            },
        )
        .await?;
        tx.commit().await?;
    }
    Ok(found)
}

/// `POST /setting-changes/withhold` `{ "value": "…", "apply": false }` — 볼 수 있는 기록에서 이 값을 찾고, `apply` 면 가린다.
async fn withhold(
    State(st): State<Arc<LogState>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !can_withhold() {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "withhold_unavailable",
            "this server cannot edit the record of setting changes yet",
        );
    }
    let (parts, body) = req.into_parts();
    let body = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v.unwrap_or(Value::Null),
        Err(r) => return r,
    };
    let (Some(value), Some(apply)) = (body["value"].as_str(), body["apply"].as_bool()) else {
        return bad("send value and apply");
    };
    let Some(needle) = Needle::new(value) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "value_too_short",
            "the value must be at least 8 characters",
        );
    };
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    // 요청이 끊겨도 시작한 가리기는 끝낸다.
    let job = run(st.write.clone(), me, ip, needle, apply);
    match super::agent_disable::detached(job).await {
        Some(Ok(found)) => answer(StatusCode::OK, &found.json(apply && !found.none())),
        Some(Err(e)) => internal(e),
        None => internal(sqlx::Error::WorkerCrashed),
    }
}

pub fn routes(
    st: LogState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<LogState>>::new()
        .get("/setting-changes", list)
        .post("/setting-changes/withhold", withhold)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_only_what_holds_the_value() {
        assert!(Needle::new("  short  ").is_none());
        let n = Needle::new("quiet-harbor-42").unwrap();
        let rec = json!({
            "instructions": { "before": "use quiet-harbor-42", "after": "" },
            "trigger": { "before": null, "after": { "x": ["quiet-harbor-42"] } },
            "model": { "before": "a", "after": "b" },
            "pool": { "withheld": true },
        });
        let got = n.fields(&rec, "me").unwrap();
        let gone = json!({ "withheld": true, "by": "me" });
        assert_eq!((&got["instructions"], &got["trigger"]), (&gone, &gone));
        assert_eq!((&got["model"], &got["pool"]), (&rec["model"], &rec["pool"]));
        assert_eq!(n.fields(&got, "me"), None);
        // 표지의 이름 같은 말을 붙여 넣어도 이미 가린 칸은 그대로다.
        assert_eq!(Needle::new("withheld").unwrap().fields(&got, "x"), None);

        let card = json!({
            "why": ["delete"],
            "changes": [{ "name": "quiet-harbor-42", "fields": { "body": { "beforeWithheld": true, "after": "quiet-harbor-42" } } }],
            "losses": { "automations": { "names": ["ok", "quiet-harbor-42"], "others": 1 } },
        });
        let got = n.detail(&card).unwrap();
        assert!(!got.to_string().contains("quiet-harbor"), "{got}");
        assert_eq!(got["losses"]["automations"]["names"][0], "ok");
        assert_eq!(n.detail(&got), None);
    }
}
