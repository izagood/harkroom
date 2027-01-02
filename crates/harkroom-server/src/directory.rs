//! 읽기① 디렉터리 묶음(S5.2 P1) — TS `directoryRoutes.ts`(`GET /accounts`·`GET /dms`)·`mcpServerRoutes.ts`(`GET /mcp-servers`)·
//! `auditRoutes.ts`(`GET /audit`)를 옮긴다. 질의는 TS 와 같은 문장이고, 응답 JSON 은 **Postgres 가 만든다**(`json_build_object`) —
//! node-pg 가 값을 JSON 으로 바꾸는 규칙을 SQL 로 맞춘다:
//! - `timestamptz` → node-pg 는 `Date` 로 읽고 `toISOString()`(UTC, 밀리초 3자리, `Z`)으로 낸다 → [`iso!`].
//! - `::text` 로 캐스팅한 값·uuid·`bigint::text` 는 문자열 그대로, `int`·`boolean` 은 그대로, `jsonb` 는 값으로.
//!
//! `GET /leases` 는 TS 에선 `projection.currentUrl()`(투영 워커 메모리)에 기댔지만, Rust 투영 루프는 사이클마다 설정을 다시 읽으므로
//! 같은 규칙으로 URL 을 풀어 여기서 답한다(`leases`).
use crate::auth::RequireAccount;
use crate::perm::require_cap;
use axum::extract::{RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use sqlx::PgPool;

/// TS `Date#toISOString()` 꼴. PG `MS` 는 마이크로초를 버려 밀리초로 만든다 — node-pg 가 `Date` 로 읽으며 버리는 것과 같다.
#[macro_export]
macro_rules! iso {
    ($col:literal) => {
        concat!(
            "to_char(",
            $col,
            " at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
        )
    };
}

pub(crate) fn json_ok(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

pub(crate) fn json_err(status: StatusCode, code: &str, message: &str) -> Response {
    let body = format!(
        r#"{{"error":{{"code":{},"message":{}}}}}"#,
        quote(code),
        quote(message)
    );
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

/// JSON 문자열 리터럴(따옴표 포함).
fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// DB 오류 → TS 의 오류 처리기와 같은 500 꼴. 원문은 싣지 않는다(앞단 `auth::layer` 와 같은 원칙).
/// 잠금을 정해진 시간 안에 못 잡았나(55P03 lock_not_available).
pub(crate) fn is_lock_timeout(e: &sqlx::Error) -> bool {
    e.as_database_error().and_then(|d| d.code()).as_deref() == Some("55P03")
}

/// DB 오류의 답 — 잠금을 못 잡은 것이면 503 `busy`(`retry-after`), 무거운 읽기의 차례를 못 얻었으면 503, 그 밖은 500.
pub(crate) fn internal(e: sqlx::Error) -> Response {
    // 외부 실행 에이전트에 안 되는 설정을 DB 가 막은 것 — 서버 오류가 아니라 거절이다.
    if let Some(r) = crate::core::external_agent::refusal(&e) {
        return r;
    }
    eprintln!(
        "front: directory query failed: {}",
        crate::db_trace::kind(&e)
    );
    if is_lock_timeout(&e) {
        let mut r = json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "another change is in progress; try again shortly",
        );
        r.headers_mut().insert(
            header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("2"),
        );
        return r;
    }
    // 무거운 읽기의 차례가 시한 안에 오지 않았다. 코드는 500 과 같은 `internal` — 앱이 아는 말(잠시 뒤 다시)로 보인다.
    if crate::core::read_gate::is_busy(&e) {
        let mut r = json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "internal",
            "too many heavy reads running; try again shortly",
        );
        r.headers_mut().insert(
            header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("2"),
        );
        return r;
    }
    json_err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "internal error",
    )
}

// 거절이 곧 axum 응답이라 그대로 돌려준다(`perm::require_cap` 과 같은 까닭, CI clippy 1.99).
#[allow(clippy::result_large_err)]
pub(crate) async fn one_json(
    pool: &PgPool,
    sql: &'static str,
    bind: Option<&str>,
) -> Result<String, Response> {
    let q = sqlx::query_scalar::<_, String>(sql);
    let q = match bind {
        Some(b) => q.bind(b),
        None => q,
    };
    q.fetch_one(pool).await.map_err(internal)
}

const ACCOUNTS: &str = concat!(
    "select json_build_object(",
    "'accounts', coalesce((select json_agg(x order by x.handle) from (",
    "select a.id, a.handle, a.display_name as \"displayName\", a.kind, a.is_admin as \"isAdmin\", a.role, ",
    "a.disabled_at is not null as disabled, a.deleted_at is not null as deleted, ",
    "a.status, a.status_text as \"statusText\", a.avatar_attachment_id as \"avatarAttachmentId\", ",
    "c.owner_account_id as \"ownerAccountId\", coalesce(c.execution = 'external', false) as external ",
    "from account a left join agent_config c on c.account_id = a.id) x), '[]'::json), ",
    // `listHandleGroups`(services/handleGroups.ts) 와 같은 칸.
    "'groups', coalesce((select json_agg(x order by x.handle) from (",
    "select g.id, g.handle, g.display_name as \"displayName\", ",
    iso!("g.created_at"),
    " as \"createdAt\", ",
    "(select count(*) from handle_group_member m where m.group_id = g.id)::int as \"memberCount\" ",
    "from handle_group g) x), '[]'::json), ",
    // `listTeams`(services/teams.ts) 와 같은 칸.
    "'teams', coalesce((select json_agg(x order by x.name) from (",
    "select t.id, t.name, t.created_by as \"createdBy\", ",
    iso!("t.created_at"),
    " as \"createdAt\", ",
    "t.lead_account_id as \"leadAccountId\", t.invoke_scope as \"invokeScope\", t.owner_account_id as \"ownerAccountId\", ",
    "(select count(*) from agent_team_member m where m.team_id = t.id)::int as \"memberCount\" ",
    "from agent_team t) x), '[]'::json)",
    ")::text"
);

/// `GET /accounts` — 비활성·삭제 계정도 준다(작성자 이름을 푸는 표다). 이유는 TS 주석 참고.
pub async fn accounts(State(pool): State<PgPool>, _: RequireAccount) -> Response {
    match one_json(&pool, ACCOUNTS, None).await {
        Ok(b) => json_ok(b),
        Err(r) => r,
    }
}

/// DM 목록에 싣는 마지막 글 앞부분의 글자 상한.
const DM_PREVIEW_MAX: usize = 300;

/// 마지막 글은 채널마다 `(channel_id, seq)` 색인의 맨 뒤 한 줄만 짚는다 — 시각(`lastMessageAt`)과 앞부분이 **같은 글**에서 나온다.
/// 전에는 `max(created_at)` 이 DM 의 글을 전부 읽었다(글이 쌓일수록 느려진다).
fn dms_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select json_build_object('dms', coalesce(json_agg(\
             json_build_object('id', x.id, 'memberIds', x.member_ids, 'lastMessageAt', l.at_text, 'lastMessage', l.msg) \
             order by l.at_text desc nulls last, x.created_at desc), '[]'::json))::text \
             from (select c.id, c.created_at, array_agg(cm.account_id order by cm.account_id) as member_ids \
               from channel c join channel_member cm on cm.channel_id = c.id \
               where c.kind = 'dm' and exists (select 1 from channel_member me where me.channel_id = c.id and me.account_id = $1::uuid) \
               group by c.id) x \
             left join lateral (\
               select m.created_at::text as at_text, json_build_object('id', m.id, 'authorId', m.author_id, 'kind', m.kind, \
                 'text', left({body}, {DM_PREVIEW_MAX})) as msg \
               from message m where m.channel_id = x.id and m.deleted_at is null order by m.seq desc limit 1) l on true",
            // 시스템 글의 자리표시자까지 푼 본문 — 다른 목록과 같은 조각.
            body = crate::core::channels::frag("display_body_m"),
        )
    })
}

/// `GET /dms` — 내가 든 DM, 마지막 말 시각 최근순.
pub async fn dms(State(pool): State<PgPool>, RequireAccount(me, _): RequireAccount) -> Response {
    match one_json(&pool, dms_sql(), Some(&me.id)).await {
        Ok(b) => json_ok(b),
        Err(r) => r,
    }
}

const MCP_SERVERS: &str = concat!(
    "select json_build_object('servers', coalesce((select json_agg(x order by x.name) from (",
    "select name, credential_kind as \"credentialKind\", created_by as \"createdBy\", ",
    iso!("created_at"),
    " as \"createdAt\" from mcp_server) x), '[]'::json))::text"
);

/// `GET /mcp-servers` — 레지스트리 이름 목록(로그인한 누구나).
pub async fn mcp_servers(State(pool): State<PgPool>, _: RequireAccount) -> Response {
    match one_json(&pool, MCP_SERVERS, None).await {
        Ok(b) => json_ok(b),
        Err(r) => r,
    }
}

/// `GET /audit` 의 질의 — TS zod `{ limit: coerce int 1..=500?, before: /^\d+$/?, action: max 64? }`. 모르는 키는 버린다(zod 기본).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AuditQuery {
    pub limit: Option<i64>,
    pub before: Option<String>,
    pub action: Option<String>,
}

/// zod `z.coerce.number()` 는 JS `Number(x)` 다. 여기선 그중 10진 꼴만 받는다(`0x10`·`1e2` 같은 꼴은 400 — TS 는 받는다, 화면은 쓰지 않는다).
pub(crate) fn coerce_int(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if t.is_empty() {
        return Some(0); // Number("") === 0 → min(1) 에서 걸린다.
    }
    let v: f64 = t.parse().ok().filter(|v: &f64| v.is_finite())?;
    if !t
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-' || b == b'+')
    {
        return None;
    }
    (v.fract() == 0.0 && v.abs() < 9e15).then_some(v as i64)
}

/// 거절이면 zod 오류처럼 400 `invalid_request` 를 낸다(문구는 TS 와 다르다 — zod 의 오류 JSON 을 따라 쓰지 않는다).
pub fn parse_audit_query(raw: Option<&str>) -> Result<AuditQuery, &'static str> {
    let mut q = AuditQuery::default();
    let mut seen: Vec<String> = vec![];
    for (k, v) in form_pairs(raw.unwrap_or("")) {
        if !matches!(k.as_str(), "limit" | "before" | "action") {
            continue;
        }
        // 같은 키가 둘이면 TS 는 배열을 받아 zod 가 거절한다.
        if seen.contains(&k) {
            return Err("duplicate query key");
        }
        seen.push(k.clone());
        match k.as_str() {
            "limit" => {
                let n = coerce_int(&v).ok_or("limit must be an integer")?;
                if !(1..=500).contains(&n) {
                    return Err("limit out of range");
                }
                q.limit = Some(n);
            }
            "before" => {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("before must be digits");
                }
                q.before = Some(v);
            }
            _ => {
                if v.encode_utf16().count() > 64 {
                    return Err("action too long");
                }
                q.action = Some(v);
            }
        }
    }
    Ok(q)
}

/// `application/x-www-form-urlencoded` 풀기(`+` 는 공백, `%xx` 는 바이트). 깨진 `%` 는 글자 그대로 둔다.
pub(crate) fn form_pairs(raw: &str) -> Vec<(String, String)> {
    fn dec(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    let hex = |c: u8| (c as char).to_digit(16);
                    match (hex(b[i + 1]), hex(b[i + 2])) {
                        (Some(h), Some(l)) => {
                            out.push((h * 16 + l) as u8);
                            i += 2;
                        }
                        _ => out.push(b'%'),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    raw.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (dec(k), dec(v)),
            None => (dec(p), String::new()),
        })
        .collect()
}

const AUDIT: &str = concat!(
    "select json_build_object('entries', coalesce(json_agg(json_build_object(",
    "'id', x.id::text, 'at', ",
    iso!("x.at"),
    ", 'action', x.action, 'actorId', x.actor_id, 'actorHandle', x.actor_handle, ",
    "'target', x.target, 'ip', x.ip, 'detail', x.detail) order by x.id desc), '[]'::json))::text ",
    "from (select * from audit_log ",
    "where ($1::bigint is null or id < $1::bigint) and ($2::text is null or action = $2::text) ",
    "order by audit_log.id desc limit $3) x"
);

/// `GET /audit` — `audit.read` 권한. TS 처럼 권한 판정이 질의 검사보다 먼저다.
pub async fn audit(
    State(pool): State<PgPool>,
    auth: axum::Extension<crate::auth::Auth>,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Err(r) = require_cap(&pool, &auth, "audit.read", None).await {
        return r;
    }
    let q = match parse_audit_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let res = sqlx::query_scalar::<_, String>(AUDIT)
        .bind(q.before)
        .bind(q.action)
        .bind(q.limit.unwrap_or(100))
        .fetch_one(&pool)
        .await;
    match res {
        Ok(b) => json_ok(b),
        Err(e) => internal(e),
    }
}

const LEASES: &str = concat!(
    "select json_build_object('leases', coalesce((select json_agg(x order by x.repo, x.path) from (",
    "select l.repo, l.path, l.actor_key_id as \"actorKeyId\", ",
    iso!("l.expires_at"),
    " as \"expiresAt\" from active_lease l where l.expires_at > now() and l.avcs_base_url = $2 ",
    "and exists (select 1 from channel c where c.repo = l.repo and c.kind = 'standard' and "
);

/// 부른 계정(`$1`)이 볼 수 있는 채널에 연결된 저장소의 리스만 — 술어는 글 읽기와 같은 골든이다.
fn leases_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "{LEASES}{})) x), '[]'::json))::text",
            crate::core::channels::frag("channel_visible_c_p1uuid")
        )
    })
}

/// `GET /leases` 가 읽는 칸 — 읽기 풀 GRANT 와 같아야 한다.
pub const LEASES_PRIVILEGES: &[(&str, &str)] = &[
    ("projection_config", "SELECT"),
    ("active_lease", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
];

/// `GET /leases` — 투영이 지금 보는 avcs 서버(TS `projection.currentUrl()`)의 살아 있는 리스.
/// 그 URL 은 투영 루프와 같은 규칙(`projection_config` → env `AVCS_BASE_URL`, [`resolve_url`](crate::loops::projection::resolve_url))으로
/// 사이클마다 다시 푼다 — Rust 루프는 캐시가 없으니 그것이 곧 「워커가 쓰는 URL」이다. 없으면 빈 목록(TS 와 같다).
pub async fn leases(State(pool): State<PgPool>, RequireAccount(me, _): RequireAccount) -> Response {
    let app: Option<String> =
        match sqlx::query_scalar("select avcs_base_url from projection_config where id = true")
            .fetch_optional(&pool)
            .await
        {
            Ok(v) => v.flatten(),
            Err(e) => return internal(e),
        };
    let env = crate::env_once::get(&crate::env_once::AVCS_BASE_URL).filter(|v| !v.is_empty());
    let Some(url) = crate::loops::projection::resolve_url(env, app.as_deref()) else {
        return json_ok(r#"{"leases":[]}"#.to_owned());
    };
    match sqlx::query_scalar::<_, String>(leases_sql())
        .bind(&me.id)
        .bind(&url)
        .fetch_one(&pool)
        .await
    {
        Ok(b) => json_ok(b),
        Err(e) => internal(e),
    }
}

/// shared `PROJECTION_STALL_MS`.
const PROJECTION_STALL_MS: i64 = 5 * 60 * 1000;

/// shared `projectionState`.
pub fn projection_state(r: &crate::loops::projection::Runtime, now_ms: i64) -> &'static str {
    if !r.configured {
        return "unconfigured";
    }
    match r.last_polled_at {
        None => "stalled",
        Some(t) if now_ms - t > PROJECTION_STALL_MS => "stalled",
        Some(_) if r.last_error.as_deref().is_some_and(|e| !e.is_empty()) => "stalled",
        Some(_) => "ok",
    }
}

/// `GET /projection/status` 가 싣는 오류 문구.
pub const PROJECTION_ERROR: &str = "avcs read failed (see server log)";

/// `GET /projection/status` 가 읽는 칸.
pub const PROJECTION_STATUS_PRIVILEGES: &[(&str, &str)] = &[("projection_status", "SELECT")];

/// `GET /projection/status` — Rust 투영 루프가 사이클마다 쓰는 `projection_status` 한 줄을 읽는다. 줄이 없으면 TS
/// `DISABLED_PROJECTION_STATUS`. 저장소 이름(`repo`)은 늘 `null`, 오류는 고정 문구다 — 원문은 서버 로그에 있다.
/// TS 응답은 워커 상태를 펼친 것이라 `connected` 도 실린다 — 같게 싣는다.
pub async fn projection_status(State(pool): State<PgPool>, _: RequireAccount) -> Response {
    let rt = match crate::loops::projection::read_status(&pool).await {
        Ok(Some((_, r))) => r,
        Ok(None) => crate::loops::projection::Runtime::default(),
        Err(e) => return internal(e),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let body = serde_json::json!({
        "configured": rt.configured,
        "connected": rt.connected,
        "repo": null,
        "lastLogIndex": rt.last_log_index,
        "lastPolledAt": rt.last_polled_at,
        "lastAdvancedAt": rt.last_advanced_at,
        "lastError": rt.last_error.as_deref().filter(|e| !e.is_empty()).map(|_| PROJECTION_ERROR),
        "state": projection_state(&rt, now),
    });
    json_ok(body.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn projection_state_follows_shared() {
        use crate::loops::projection::Runtime;
        let mut r = Runtime::default();
        assert_eq!(projection_state(&r, 1_000_000), "unconfigured");
        r.configured = true;
        assert_eq!(projection_state(&r, 1_000_000), "stalled");
        r.last_polled_at = Some(1_000_000);
        assert_eq!(projection_state(&r, 1_000_000 + PROJECTION_STALL_MS), "ok");
        assert_eq!(
            projection_state(&r, 1_000_001 + PROJECTION_STALL_MS),
            "stalled"
        );
        r.last_error = Some("x".into());
        assert_eq!(projection_state(&r, 1_000_000), "stalled");
    }

    use super::*;

    fn q(raw: &str) -> Result<AuditQuery, &'static str> {
        parse_audit_query(Some(raw))
    }

    #[test]
    fn coerce_int_follows_js_number_for_decimal_forms() {
        assert_eq!(coerce_int("5"), Some(5));
        assert_eq!(coerce_int(" 7 "), Some(7), "Number 은 앞뒤 공백을 버린다");
        assert_eq!(coerce_int("+3"), Some(3));
        assert_eq!(coerce_int("-2"), Some(-2));
        assert_eq!(coerce_int("10.0"), Some(10), ".0 은 정수다(z.int 통과)");
        assert_eq!(coerce_int(""), Some(0), "Number('') === 0");
        assert_eq!(coerce_int("1.5"), None, "z.int 거절");
        assert_eq!(coerce_int("abc"), None, "NaN");
        assert_eq!(coerce_int("Infinity"), None);
        assert_eq!(coerce_int("NaN"), None);
        // TS 는 받지만 여기선 거절하는 꼴(화면이 쓰지 않는다) — 바뀌면 PR 본문 차이 목록도 고친다.
        assert_eq!(coerce_int("1e2"), None);
        assert_eq!(coerce_int("0x10"), None);
    }

    #[test]
    fn form_pairs_decodes_like_urlsearchparams() {
        assert_eq!(
            form_pairs("a=1&b=x+y&c=%41%42&&d&e=%zz&f=%4"),
            vec![
                ("a".into(), "1".into()),
                ("b".into(), "x y".into()),
                ("c".into(), "AB".into()),
                ("d".into(), String::new()),
                ("e".into(), "%zz".into()),
                ("f".into(), "%4".into()),
            ]
        );
        assert_eq!(form_pairs("k=a=b"), vec![("k".into(), "a=b".into())]);
        assert_eq!(form_pairs("x=%ED%95%9C"), vec![("x".into(), "한".into())]);
        assert!(form_pairs("").is_empty());
    }

    #[test]
    fn audit_query_accepts_what_zod_accepts() {
        assert_eq!(parse_audit_query(None), Ok(AuditQuery::default()));
        assert_eq!(
            q("limit=2&action=login&before=123&other=zzz"),
            Ok(AuditQuery {
                limit: Some(2),
                before: Some("123".into()),
                action: Some("login".into()),
            })
        );
        assert_eq!(q("limit=1").unwrap().limit, Some(1));
        assert_eq!(q("limit=500").unwrap().limit, Some(500));
        assert_eq!(q("action=").unwrap().action, Some(String::new()));
        assert_eq!(
            q(&format!("action={}", "a".repeat(64)))
                .unwrap()
                .action
                .unwrap()
                .len(),
            64
        );
        // 64 는 UTF-16 단위다(JS string length) — 한글 64자는 통과.
        assert!(q(&format!("action={}", "%ED%95%9C".repeat(64))).is_ok());
    }

    #[test]
    fn audit_query_rejects_what_zod_rejects() {
        for bad in [
            "limit=0",
            "limit=501",
            "limit=",
            "limit=1.5",
            "limit=x",
            "before=",
            "before=12a",
            "before=-1",
            "limit=1&limit=2",
            "action=a&action=b",
        ] {
            assert!(q(bad).is_err(), "{bad}");
        }
        assert!(q(&format!("action={}", "a".repeat(65))).is_err());
    }
}
