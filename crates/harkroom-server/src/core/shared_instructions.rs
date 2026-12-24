//! 공통 지시문 — 여러 에이전트가 함께 지킬 글을 한 번만 적는 자리(표 `shared_instructions_revision`, 마이그레이션 266).
//!
//! | 줄 | 하는 일 | 누가 |
//! |---|---|---|
//! | `GET /shared-instructions` | 지금 글·판 | 로그인한 사람 |
//! | `GET /shared-instructions/revisions` | 판 목록(본문 없음, 새것부터) | 로그인한 사람 |
//! | `GET /shared-instructions/revisions/{revision}` | 판 하나(본문) | 로그인한 사람 |
//! | `PUT /shared-instructions` | 새 판으로 저장 | 로그인한 소유자·관리자 |
//! | `POST /shared-instructions/revert` | 옛 판의 글을 새 판으로 저장 | 로그인한 소유자·관리자 |
//! | `DELETE /shared-instructions/revisions/{revision}/body` | 그 판의 본문만 지움 | 로그인한 소유자 |
//!
//! - 「로그인한 사람」은 **사람 계정 + 로그인 세션**이다([`human_session`]). `is_admin` 만 보지 않는다 — 에이전트 계정이나
//!   API 토큰이 관리자 역할을 가져도 쓰지 못한다.
//! - 저장은 화면이 본 판(`baseRevision`)이 지금 판일 때만 된다. 아니면 409 이고 지금 판을 같이 준다.
//! - 새 판과 감사 줄은 한 트랜잭션이다. 저장은 [`LOCK_SQL`] 로 줄 세운다.
//! - 저장·되돌리기는 [`enable_writes`] 를 부른 서버에서만 된다. 글이 턴에 실릴 때 비밀 허락을 다루는 코드와 **함께** 켜야 하기
//!   때문이다 — 그 전에 저장된 글이 아무 확인 없이 실리기 시작하는 일을 막는다. 꺼져 있으면 503 이다.
use crate::auth::{Account, Auth, RequireAccount, Via};
use crate::directory::{internal, json_err};
use crate::write::{AuditEntry, Body};
use crate::writes_settings::{body_then, ip_of};
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 쓰기 풀에 있어야 하는 권한 — 운영 GRANT 와 같아야 한다.
pub const SHARED_INSTRUCTIONS_PRIVILEGES: &[(&str, &str)] = &[
    ("shared_instructions_revision", "SELECT"),
    ("shared_instructions_revision", "INSERT"),
    ("shared_instructions_revision.body", "UPDATE"),
    ("shared_instructions_revision.redacted_at", "UPDATE"),
    ("shared_instructions_revision.redacted_by", "UPDATE"),
    ("account", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// 길이 상한 — 에이전트 지시문처럼 UTF-16 단위로 센다.
pub const MAX_LEN: usize = 4000;
const PAGE_MAX: i64 = 100;

static WRITES: AtomicBool = AtomicBool::new(false);

/// 저장·되돌리기를 켠다. 턴에 싣는 코드와 비밀 허락 처리가 붙은 서버만 부른다.
pub fn enable_writes() {
    WRITES.store(true, Ordering::Relaxed);
}

#[derive(Clone)]
pub struct SharedInstructionsState {
    pub write: PgPool,
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
}

/// 저장·되돌리기를 줄 세운다(서버가 여럿이어도) — 트랜잭션이 끝나면 풀린다.
const LOCK_SQL: &str = "select pg_advisory_xact_lock(hashtextextended('shared-instructions', 0))";

macro_rules! revision_json {
    ($body:literal) => {
        concat!(
            "json_build_object('revision', r.revision, ",
            $body,
            "'authorId', r.author_id, 'authorHandle', a.handle, 'authorDisplayName', a.display_name, \
             'revertedFrom', r.reverted_from, 'createdAt', ",
            crate::iso!("r.created_at"),
            ", 'redactedAt', ",
            crate::iso!("r.redacted_at"),
            ")::text from shared_instructions_revision r left join account a on a.id = r.author_id "
        )
    };
}

const CURRENT_SQL: &str = concat!(
    "select ",
    revision_json!("'body', r.body, "),
    "order by r.revision desc limit 1"
);
const ONE_SQL: &str = concat!(
    "select ",
    revision_json!("'body', r.body, "),
    "where r.revision = $1"
);
const LIST_SQL: &str = concat!(
    "select ",
    revision_json!("'length', char_length(r.body), "),
    "where ($1::int is null or r.revision < $1) order by r.revision desc limit $2"
);

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

/// 아직 아무도 저장하지 않은 때의 「지금 글」 — 판 0, 빈 글.
fn empty_revision() -> Value {
    json!({ "revision": 0, "body": "", "authorId": null, "authorHandle": null, "authorDisplayName": null,
        "revertedFrom": null, "createdAt": null, "redactedAt": null })
}

async fn current(conn: &mut PgConnection) -> sqlx::Result<Value> {
    let row: Option<String> = sqlx::query_scalar(CURRENT_SQL).fetch_optional(conn).await?;
    Ok(row.map_or_else(empty_revision, |r| parse(&r)))
}

fn revision_of(v: &Value) -> i64 {
    v["revision"].as_i64().unwrap_or(0)
}

/// 사람 계정이 로그인 세션으로 왔는가 — 에이전트와 API 토큰은 역할과 상관없이 아니다.
pub fn human_session(me: &Account, auth: &Auth) -> bool {
    me.kind == "human" && auth.via == Some(Via::Session)
}

#[allow(clippy::result_large_err)]
fn viewer(me: &Account, auth: &Auth) -> Result<(), Response> {
    if human_session(me, auth) {
        return Ok(());
    }
    Err(json_err(
        StatusCode::FORBIDDEN,
        "human_session_required",
        "only a signed-in human can use shared instructions",
    ))
}

#[allow(clippy::result_large_err)]
fn editor(me: &Account, auth: &Auth) -> Result<(), Response> {
    viewer(me, auth)?;
    if me.is_admin {
        return Ok(());
    }
    Err(json_err(
        StatusCode::FORBIDDEN,
        "forbidden",
        "admin required",
    ))
}

fn ok(v: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

fn invalid(field: &str) -> Response {
    json_err(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &format!("{field}: invalid"),
    )
}

fn not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such revision")
}

/// 0 이상의 판 번호.
fn revision_field(m: &Map<String, Value>, key: &str) -> Option<i32> {
    m.get(key)?
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n >= 0)
}

/// 저장할 글 — 상한을 넘으면 `None`. 빈칸뿐인 글은 빈 글로 접는다(아무것도 싣지 않는다는 뜻이 갈리지 않게).
fn clean_body(s: &str) -> Option<&str> {
    if s.encode_utf16().count() > MAX_LEN || s.contains('\0') {
        return None;
    }
    Some(if s.trim().is_empty() { "" } else { s })
}

fn current_answer(cur: Value, me: &Account) -> Value {
    json!({
        "current": cur,
        "maxLength": MAX_LEN,
        "canEdit": me.is_admin,
        "canRedact": me.role == "owner",
        "writable": WRITES.load(Ordering::Relaxed),
    })
}

/// `GET /shared-instructions`.
pub async fn get_current(
    State(st): State<Arc<SharedInstructionsState>>,
    RequireAccount(me, auth): RequireAccount,
) -> Response {
    if let Err(r) = viewer(&me, &auth) {
        return r;
    }
    let cur = async { current(&mut *st.write.acquire().await?).await }.await;
    match cur {
        Ok(c) => ok(current_answer(c, &me)),
        Err(e) => internal(e),
    }
}

/// `before`(그 판보다 앞)·`limit`(1~100, 기본 50). 모르는 키는 버리고, 숫자가 아니면 그 칸 이름을 준다.
fn parse_page(raw: Option<&str>) -> Result<(Option<i32>, i64), &'static str> {
    let (mut before, mut limit) = (None, 50);
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        match k.as_str() {
            "before" => before = Some(v.parse::<i32>().map_err(|_| "before")?),
            "limit" => {
                limit = v
                    .parse::<i64>()
                    .ok()
                    .filter(|n| (1..=PAGE_MAX).contains(n))
                    .ok_or("limit")?;
            }
            _ => {}
        }
    }
    Ok((before, limit))
}

/// `GET /shared-instructions/revisions?before=&limit=` — 새 판부터. 더 있으면 `nextBefore`.
pub async fn list(
    State(st): State<Arc<SharedInstructionsState>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Err(r) = viewer(&me, &auth) {
        return r;
    }
    let (before, limit) = match parse_page(raw.as_deref()) {
        Ok(p) => p,
        Err(f) => return invalid(f),
    };
    let rows: Vec<String> = match sqlx::query_scalar(LIST_SQL)
        .bind(before)
        .bind(limit + 1)
        .fetch_all(&st.write)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let more = rows.len() as i64 > limit;
    let revisions: Vec<Value> = rows.iter().take(limit as usize).map(|r| parse(r)).collect();
    let next = revisions.last().filter(|_| more).map(revision_of);
    ok(json!({ "revisions": revisions, "nextBefore": next }))
}

/// `GET /shared-instructions/revisions/{revision}`.
pub async fn get_one(
    State(st): State<Arc<SharedInstructionsState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(revision): Path<i32>,
) -> Response {
    if let Err(r) = viewer(&me, &auth) {
        return r;
    }
    let row: sqlx::Result<Option<String>> = sqlx::query_scalar(ONE_SQL)
        .bind(revision)
        .fetch_optional(&st.write)
        .await;
    match row {
        Ok(Some(r)) => ok(json!({ "revision": parse(&r) })),
        Ok(None) => not_found(),
        Err(e) => internal(e),
    }
}

/// 감사 한 줄을 **부른 쪽 트랜잭션 안에서** 적는다 — 적지 못하면 저장도 되돌아간다.
pub(crate) async fn audit_in(conn: &mut PgConnection, e: AuditEntry<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "insert into audit_log (action, actor_id, actor_handle, target, ip, detail) \
         values ($1, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(e.action)
    .bind(e.actor_id)
    .bind(e.actor_handle)
    .bind(e.target)
    .bind(e.ip)
    .bind(e.detail.to_string())
    .execute(conn)
    .await
    .map(|_| ())
}

/// 저장할 것 — 새 글이거나, 되돌릴 옛 판.
enum Source {
    Text(String),
    Revision(i32),
}

async fn save(
    st: &SharedInstructionsState,
    me: &Account,
    ip: Option<&str>,
    base: i32,
    source: Source,
) -> sqlx::Result<Response> {
    let mut tx = st.write.begin().await?;
    sqlx::query(LOCK_SQL).execute(&mut *tx).await?;
    let cur = current(&mut tx).await?;
    if revision_of(&cur) != i64::from(base) {
        // 그 사이 다른 사람이 저장했다 — 덮지 않고 지금 판을 같이 준다(화면은 내가 쓴 글을 남긴다).
        return Ok((
            StatusCode::CONFLICT,
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            json!({ "error": { "code": "revision_conflict", "message": "a newer revision was saved" }, "current": cur })
                .to_string(),
        )
            .into_response());
    }
    let (body, reverted_from) = match source {
        Source::Text(t) => (t, None),
        Source::Revision(n) => {
            let row: Option<(String, bool)> = sqlx::query_as(
                "select body, redacted_at is not null from shared_instructions_revision where revision = $1",
            )
            .bind(n)
            .fetch_optional(&mut *tx)
            .await?;
            match row {
                None => return Ok(not_found()),
                Some((_, true)) => {
                    return Ok(json_err(
                        StatusCode::CONFLICT,
                        "revision_redacted",
                        "the text of this revision was removed",
                    ));
                }
                Some((b, false)) => (b, Some(n)),
            }
        }
    };
    if cur["body"].as_str() == Some(body.as_str()) {
        // 바뀐 것이 없다 — 판을 늘리지 않는다.
        let mut v = current_answer(cur, me);
        v["saved"] = json!(false);
        return Ok(ok(v));
    }
    let next = base + 1;
    sqlx::query(
        "insert into shared_instructions_revision (revision, body, author_id, reverted_from) \
         values ($1, $2, $3::uuid, $4)",
    )
    .bind(next)
    .bind(&body)
    .bind(&me.id)
    .bind(reverted_from)
    .execute(&mut *tx)
    .await?;
    // 본문은 감사에 남기지 않는다 — 판 표에 있고, 소유자가 지울 수 있어야 한다.
    audit_in(
        &mut tx,
        AuditEntry {
            action: "shared_instructions.saved",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: None,
            ip,
            detail: json!({ "revision": next, "revertedFrom": reverted_from, "length": body.encode_utf16().count() }),
        },
    )
    .await?;
    let cur = current(&mut tx).await?;
    tx.commit().await?;
    let mut v = current_answer(cur, me);
    v["saved"] = json!(true);
    Ok(ok(v))
}

/// 저장·되돌리기의 앞단 — 권한, 스위치, 본문 객체, `baseRevision`.
#[allow(clippy::result_large_err)]
async fn write_request(
    st: &SharedInstructionsState,
    req: Request,
) -> Result<(Account, Option<String>, i32, Map<String, Value>), Response> {
    let (body, RequireAccount(me, auth), parts) = body_then::<RequireAccount>(req).await?;
    editor(&me, &auth)?;
    if !WRITES.load(Ordering::Relaxed) {
        return Err(json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "shared_instructions_unavailable",
            "shared instructions cannot be saved on this server yet",
        ));
    }
    let Body::Json(Value::Object(m)) = body else {
        return Err(invalid("body"));
    };
    let Some(base) = revision_field(&m, "baseRevision") else {
        return Err(invalid("baseRevision"));
    };
    Ok((me, ip_of(&parts, &st.trust), base, m))
}

/// `PUT /shared-instructions` — `{ body, baseRevision }`.
pub async fn put(State(st): State<Arc<SharedInstructionsState>>, req: Request) -> Response {
    let (me, ip, base, m) = match write_request(&st, req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(text) = m.get("body").and_then(Value::as_str) else {
        return invalid("body");
    };
    let Some(text) = clean_body(text) else {
        return invalid("body");
    };
    save(&st, &me, ip.as_deref(), base, Source::Text(text.to_owned()))
        .await
        .unwrap_or_else(internal)
}

/// `POST /shared-instructions/revert` — `{ revision, baseRevision }`. 저장한 사람은 **되돌린 사람**이다.
pub async fn revert(State(st): State<Arc<SharedInstructionsState>>, req: Request) -> Response {
    let (me, ip, base, m) = match write_request(&st, req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(n) = revision_field(&m, "revision") else {
        return invalid("revision");
    };
    save(&st, &me, ip.as_deref(), base, Source::Revision(n))
        .await
        .unwrap_or_else(internal)
}

async fn redact_in(
    st: &SharedInstructionsState,
    me: &Account,
    ip: Option<&str>,
    revision: i32,
) -> sqlx::Result<Response> {
    let mut tx = st.write.begin().await?;
    sqlx::query(LOCK_SQL).execute(&mut *tx).await?;
    // 지금 판의 본문을 지우면 모두의 지시문이 저장 절차 없이 바뀐다 — 새 판을 먼저 저장하게 한다.
    if revision_of(&current(&mut tx).await?) == i64::from(revision) {
        return Ok(json_err(
            StatusCode::CONFLICT,
            "current_revision",
            "save a new revision before removing the text of this one",
        ));
    }
    let done: Option<i32> = sqlx::query_scalar(
        "update shared_instructions_revision set body = '', redacted_at = now(), redacted_by = $2::uuid \
         where revision = $1 and redacted_at is null returning revision",
    )
    .bind(revision)
    .bind(&me.id)
    .fetch_optional(&mut *tx)
    .await?;
    let row: Option<String> = sqlx::query_scalar(ONE_SQL)
        .bind(revision)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(row) = row else {
        return Ok(not_found());
    };
    if done.is_some() {
        audit_in(
            &mut tx,
            AuditEntry {
                action: "shared_instructions.redacted",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: None,
                ip,
                detail: json!({ "revision": revision }),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(ok(json!({ "revision": parse(&row) })))
}

/// `DELETE /shared-instructions/revisions/{revision}/body` — 로그인한 소유자만. 이미 지웠으면 그대로 200.
pub async fn redact(
    State(st): State<Arc<SharedInstructionsState>>,
    Path(revision): Path<i32>,
    req: Request,
) -> Response {
    let (_, RequireAccount(me, auth), parts) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = viewer(&me, &auth) {
        return r;
    }
    if me.role != "owner" {
        return json_err(StatusCode::FORBIDDEN, "forbidden", "owner required");
    }
    redact_in(&st, &me, ip_of(&parts, &st.trust).as_deref(), revision)
        .await
        .unwrap_or_else(internal)
}

pub fn routes(
    st: SharedInstructionsState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<SharedInstructionsState>>::new()
        .get("/shared-instructions", get_current)
        .put("/shared-instructions", put)
        .post("/shared-instructions/revert", revert)
        .get("/shared-instructions/revisions", list)
        .get("/shared-instructions/revisions/{revision}", get_one)
        .delete("/shared-instructions/revisions/{revision}/body", redact)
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
    fn length_counts_utf16_and_blank_text_is_empty() {
        assert_eq!(clean_body(&"가".repeat(4000)).map(str::len), Some(12000));
        assert_eq!(clean_body(&"a".repeat(4001)), None);
        assert_eq!(clean_body(&"😀".repeat(2001)), None);
        assert_eq!(clean_body(" \n\t"), Some(""));
        assert_eq!(clean_body(" a\n"), Some(" a\n"));
    }

    #[test]
    fn page_query() {
        assert_eq!(parse_page(None), Ok((None, 50)));
        assert_eq!(parse_page(Some("before=7&limit=3&x=1")), Ok((Some(7), 3)));
        assert_eq!(parse_page(Some("limit=101")), Err("limit"));
        assert_eq!(parse_page(Some("before=a")), Err("before"));
    }

    #[test]
    fn revision_numbers_are_whole_and_not_negative() {
        let m = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(revision_field(&m(json!({ "n": 0 })), "n"), Some(0));
        for v in [json!(-1), json!(1.5), json!("1"), Value::Null] {
            assert_eq!(revision_field(&m(json!({ "n": v })), "n"), None);
        }
    }
}
