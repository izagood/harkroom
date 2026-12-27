//! 폰의 기기 키 — 앱이 서버와 직접 이어질 때 쓰는 공개키(표 `session_device_key`, migration 297).
//!
//! - 키의 주인은 **로그인 세션**이다. 세션이 끝나면 키도 끝난다. 그래서 폰을 끊는 길은 그 세션을 끝내는 것이고, 사람이 다시 로그인해야
//!   돌아온다. 오퍼레이터의 키는 [`super::operator_device_key`] 다.
//! - 사람의 로그인 세션으로만 등록한다(에이전트·PAT·오퍼레이터 토큰은 403). 역할은 owner·admin 이어야 한다.
//! - 등록은 두 걸음이다: ① 1회용 값을 받는다 ② 그 값에 서명해 공개키와 함께 보낸다. 값은 60초 살고, 맞든 틀리든 한 번 쓰면 사라진다.
//! - 유효한 키의 정의는 [`ALLOWED_SQL`] 한 곳이다. 등록·폐기와 세션이 지워지는 곳은 [`announce`] 로 입구에 알린다.
//! - 세션 해시는 답·감사·이벤트·로그에 싣지 않는다.
use super::operator_device_key::{CHALLENGE_TTL_SECS, db_error, parse_registration, verifies};
use super::operator_rest::json_text;
use crate::auth::{Auth, RequireAccount, Via};
use crate::directory::json_err;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, emit_event, record_audit};
use crate::writes_settings::{body_then, ip_of};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 역할에 있어야 하는 권한. 없으면 이 라우트만 503 이다.
pub const SESSION_KEY_PRIVILEGES: &[(&str, &str)] = &[
    ("session_device_key", "SELECT"),
    ("session_device_key", "INSERT"),
    ("session_device_key", "UPDATE"),
    ("session_device_key", "DELETE"),
    ("session_device_challenge", "SELECT"),
    ("session_device_challenge", "INSERT"),
    ("session_device_challenge", "UPDATE"),
    ("session_device_challenge", "DELETE"),
];

/// 한 계정이 둘 수 있는 키(`push_device` 와 같다). 넘으면 가장 오래된 것부터 지운다.
const KEYS_PER_ACCOUNT: i64 = 20;

/// 지금 직접 연결을 받아 줄 폰 — `(공개키, 키 id, 세션 해시)`. 만료된 세션 행은 바로 지워지지 않으므로 여기서 거른다.
pub const ALLOWED_SQL: &str = "select k.public_key, k.id::text, k.session_token_hash from session_device_key k \
     join session s on s.token_hash = k.session_token_hash join account a on a.id = s.account_id \
     where s.expires_at > now() and a.kind = 'human' and a.deleted_at is null and a.disabled_at is null \
       and a.role in ('owner', 'admin')";

/// 폰이 서명하는 글. 앞머리가 오퍼레이터의 것과 달라 서명을 서로 옮겨 쓸 수 없다.
pub fn signed_message(account_id: &str, nonce: &str, public_key: &str) -> Vec<u8> {
    format!("harkroom-session-device-key/v1\n{account_id}\n{nonce}\n{public_key}").into_bytes()
}

pub struct SessionKeyState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

struct Me {
    id: String,
    handle: String,
    session: String,
}

/// 사람의 로그인 세션만.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
fn person(RequireAccount(a, auth): RequireAccount) -> Result<Me, Response> {
    let Auth {
        credential_hash: Some(session),
        via: Some(Via::Session),
        ..
    } = auth
    else {
        return Err(session_only());
    };
    if a.kind != "human" {
        return Err(session_only());
    }
    Ok(Me {
        id: a.id,
        handle: a.handle,
        session,
    })
}

fn session_only() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "session_only",
        "only a signed-in person can manage their devices",
    )
}

fn forbidden() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "device_key_forbidden",
        "only an owner or admin can register a device key",
    )
}

/// 세션이 끝났거나 폰 키가 바뀌었다고 모든 서버의 직접 연결 입구에 알린다. **커밋한 뒤에** 부른다. 소켓으로는 나가지 않고, 어느
/// 세션인지도 싣지 않는다. 실패해도 응답은 바꾸지 않는다(60초 재확인이 받친다).
pub async fn announce(write: &PgPool) {
    let sent = match write.acquire().await {
        Ok(mut conn) => emit_event(&mut conn, &json!({ "type": "session.ended" }))
            .await
            .map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = sent {
        eprintln!(
            "core: session.ended event failed: {}",
            crate::db_trace::kind(&e)
        );
    }
}

/// `POST /auth/device-key/challenge` — 서명할 1회용 값. 앞 값은 덮는다.
pub async fn challenge(State(st): State<Arc<SessionKeyState>>, who: RequireAccount) -> Response {
    let me = match person(who) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("os random");
    let nonce = hex::encode(b);
    let put = sqlx::query(
        "insert into session_device_challenge (session_token_hash, nonce_hash, expires_at) \
         select s.token_hash, $2, now() + make_interval(secs => $3) from session s join account a on a.id = s.account_id \
          where s.token_hash = $1 and s.expires_at > now() and a.deleted_at is null and a.disabled_at is null \
            and a.role in ('owner', 'admin') \
         on conflict (session_token_hash) do update set nonce_hash = excluded.nonce_hash, expires_at = excluded.expires_at",
    )
    .bind(&me.session)
    .bind(crate::auth::hash_token(&nonce))
    .bind(f64::from(CHALLENGE_TTL_SECS))
    .execute(&st.write)
    .await;
    match put {
        Ok(r) if r.rows_affected() == 1 => json_text(
            json!({ "accountId": me.id, "nonce": nonce, "expiresInSeconds": CHALLENGE_TTL_SECS })
                .to_string(),
        ),
        Ok(_) => forbidden(),
        Err(e) => db_error(e),
    }
}

/// `GET /auth/device-key` — 이 세션의 키(없으면 null)와, 받아 줄 폰에게만 서버의 직접 연결 정보(`direct`). `canRegister` 가 참일
/// 때만 앱이 등록한다.
pub async fn show(State(st): State<Arc<SessionKeyState>>, who: RequireAccount) -> Response {
    let role_ok = matches!(who.0.role.as_str(), "owner" | "admin");
    let me = match person(who) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let key: Result<Option<(String, bool)>, _> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select public_key, public_key in (select public_key from ({ALLOWED_SQL}) ok) \
         from session_device_key where session_token_hash = $1"
    )))
    .bind(&me.session)
    .fetch_optional(&st.write)
    .await;
    let key = match key {
        Ok(k) => k,
        Err(e) => return db_error(e),
    };
    let info = crate::direct::process_info();
    let direct = key
        .as_ref()
        .filter(|(_, allowed)| *allowed)
        .and(info)
        .map(crate::direct::Info::view);
    json_text(
        json!({
            "publicKey": key.map(|(k, _)| k),
            "direct": direct,
            "canRegister": role_ok && info.is_some(),
        })
        .to_string(),
    )
}

enum Stored {
    Same,
    New(String),
    Forbidden,
    Taken,
}

async fn store(st: &SessionKeyState, me: &Me, public_key: &str) -> Result<Stored, sqlx::Error> {
    let mut tx = st.write.begin().await?;
    // 한 계정의 등록을 한 줄로 세운다 — 상한을 함께 넘지 않게.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('session_device_key:' || $1, 0))")
        .bind(&me.id)
        .execute(&mut *tx)
        .await?;
    let before: Option<String> = sqlx::query_scalar(
        "select public_key from session_device_key where session_token_hash = $1 for update",
    )
    .bind(&me.session)
    .fetch_optional(&mut *tx)
    .await?;
    let taken: bool = sqlx::query_scalar(
        "select exists (select 1 from operator_device_key where public_key = $1) \
             or exists (select 1 from session_device_key where public_key = $1 and session_token_hash <> $2)",
    )
    .bind(public_key)
    .bind(&me.session)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Ok(Stored::Taken);
    }
    // 새 키는 새 `id` 를 받는다 — 감사에서 앞 키와 섞이지 않게.
    let put: Result<Option<String>, _> = sqlx::query_scalar(
        "insert into session_device_key (session_token_hash, public_key) \
         select s.token_hash, $2 from session s join account a on a.id = s.account_id \
          where s.token_hash = $1 and s.expires_at > now() and a.deleted_at is null and a.disabled_at is null \
            and a.role in ('owner', 'admin') \
         on conflict (session_token_hash) do update set public_key = excluded.public_key, registered_at = now(), \
            id = case when session_device_key.public_key = excluded.public_key then session_device_key.id else gen_random_uuid() end \
         returning id::text",
    )
    .bind(&me.session)
    .bind(public_key)
    .fetch_optional(&mut *tx)
    .await;
    let id = match put {
        Ok(Some(id)) => id,
        Ok(None) => return Ok(Stored::Forbidden),
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Ok(Stored::Taken);
        }
        Err(e) => return Err(e),
    };
    sqlx::query(
        "delete from session_device_key where id in (\
           select k.id from session_device_key k join session s on s.token_hash = k.session_token_hash \
            where s.account_id = $1::uuid order by (s.expires_at > now()) desc, k.registered_at desc, k.id offset $2)",
    )
    .bind(&me.id)
    .bind(KEYS_PER_ACCOUNT)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if before.as_deref() == Some(public_key) {
        Stored::Same
    } else {
        Stored::New(id)
    })
}

/// `PUT /auth/device-key` — 이 세션의 키를 등록한다. 앞 키는 곧바로 무효다.
pub async fn register(State(st): State<Arc<SessionKeyState>>, req: Request) -> Response {
    let (body, who, parts) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let me = match person(who) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let reg = match parse_registration(&body) {
        Ok(r) => r,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "bad_request", m),
    };
    // 맞든 틀리든 지운다 — 값 하나로 서명을 여러 번 대 볼 수 없다.
    let fresh: Option<bool> = match sqlx::query_scalar(
        "delete from session_device_challenge where session_token_hash = $1 \
         returning nonce_hash = $2 and expires_at > now()",
    )
    .bind(&me.session)
    .bind(crate::auth::hash_token(&reg.nonce))
    .fetch_optional(&st.write)
    .await
    {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    let text = signed_message(&me.id, &reg.nonce, &reg.public_key);
    if fresh != Some(true) || !verifies(&text, &reg) {
        return json_err(
            StatusCode::FORBIDDEN,
            "device_key_proof_failed",
            "the challenge is gone or the signature does not match",
        );
    }
    let id = match store(&st, &me, &reg.public_key).await {
        Ok(Stored::Same) => None,
        Ok(Stored::New(id)) => Some(id),
        Ok(Stored::Forbidden) => return forbidden(),
        Ok(Stored::Taken) => {
            return json_err(
                StatusCode::CONFLICT,
                "device_key_taken",
                "this key belongs to another device",
            );
        }
        Err(e) => return db_error(e),
    };
    if let Some(id) = id {
        audit(&st, &me, &parts, "session.device_key.registered", &id).await;
        announce(&st.write).await;
    }
    json_text(json!({ "publicKey": reg.public_key }).to_string())
}

async fn audit(
    st: &SessionKeyState,
    me: &Me,
    parts: &axum::http::request::Parts,
    action: &str,
    id: &str,
) {
    record_audit(
        &st.write,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(id),
            ip: ip_of(parts, &st.trust).as_deref(),
            detail: json!({}),
        },
    )
    .await;
}

/// `GET /auth/devices` — 내 폰들(키를 등록한 살아 있는 세션). 세션 해시도 공개키도 싣지 않는다.
pub async fn list(State(st): State<Arc<SessionKeyState>>, who: RequireAccount) -> Response {
    let me = match person(who) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let rows: Result<String, _> = sqlx::query_scalar(concat!(
        "select coalesce(json_agg(json_build_object('id', k.id, 'registeredAt', ",
        crate::iso!("k.registered_at"),
        ", 'current', k.session_token_hash = $2) order by k.registered_at desc, k.id), '[]')::text \
           from session_device_key k join session s on s.token_hash = k.session_token_hash \
          where s.account_id = $1::uuid and s.expires_at > now()"
    ))
    .bind(&me.id)
    .bind(&me.session)
    .fetch_one(&st.write)
    .await;
    match rows {
        Ok(r) => json_text(format!("{{\"devices\":{r}}}")),
        Err(e) => db_error(e),
    }
}

/// `DELETE /auth/devices/{id}` — 내 폰 하나를 끊는다: **그 로그인 세션을 끝낸다.** 남의 것·없는 것은 똑같이 404 다.
pub async fn end(
    State(st): State<Arc<SessionKeyState>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (_, who, parts) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let me = match person(who) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let gone = sqlx::query(
        "delete from session s using session_device_key k \
          where k.session_token_hash = s.token_hash and k.id::text = $1 and s.account_id = $2::uuid",
    )
    .bind(&id)
    .bind(&me.id)
    .execute(&st.write)
    .await;
    match gone {
        Ok(r) if r.rows_affected() == 0 => {
            return json_err(StatusCode::NOT_FOUND, "not_found", "no such device");
        }
        Ok(_) => {}
        Err(e) => return db_error(e),
    }
    audit(&st, &me, &parts, "session.device.ended", &id).await;
    announce(&st.write).await;
    StatusCode::NO_CONTENT.into_response()
}

pub fn routes(
    st: SessionKeyState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    let t = crate::route_table::Table::<Arc<SessionKeyState>>::new()
        .post("/auth/device-key/challenge", challenge)
        .get("/auth/device-key", show)
        .put("/auth/device-key", register)
        .get("/auth/devices", list)
        .delete("/auth/devices/{id}", end)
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

    /// 오퍼레이터 등록에 쓴 서명은 폰 등록에 통하지 않는다(거꾸로도).
    #[test]
    fn the_two_kinds_of_signature_do_not_mix() {
        let (id, nonce, key) = ("00000000-0000-4000-8000-000000000001", "n", "k");
        assert_ne!(
            signed_message(id, nonce, key),
            super::super::operator_device_key::signed_message(id, nonce, key)
        );
    }

    /// 세션을 지우는 파일은 모두 [`announce`] 를 부른다 — 빠지면 로그아웃한 폰의 연결이 다음 재확인까지 남는다.
    #[test]
    fn every_place_that_ends_a_session_announces_it() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
        let mut seen = vec![];
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            if src.contains(concat!("delete from ", "session ")) {
                assert!(src.contains("announce(&st.write)"), "{}", p.display());
                seen.push(p.file_stem().unwrap().to_string_lossy().into_owned());
            }
        }
        seen.sort();
        assert_eq!(
            seen,
            [
                "account_delete",
                "auth_light",
                "auth_password",
                "password_reset_use",
                "session_device_key"
            ]
        );
    }
}
