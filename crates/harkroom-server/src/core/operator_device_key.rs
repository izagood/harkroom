//! 기기 키 등록·폐기 — 오퍼레이터가 서버와 직접 이어질 때 쓰는 공개키(표 `operator_device_key`, migration 286).
//!
//! - 키의 주인은 로그인 세션이 아니라 **`operator` 행**이다. 오퍼레이터가 자기 토큰(`hkop_`)으로만 등록한다. 그래서 오퍼레이터 폐기와
//!   계정 삭제가 기기 키도 함께 끝낸다.
//! - 에이전트로 선 요청(`X-Harkroom-Agent`)은 거절한다 — 러너의 요청도 같은 토큰을 달고 온다.
//! - 등록은 두 걸음이다: ① 1회용 값을 받는다 ② 그 값에 서명해 공개키와 함께 보낸다. 값은 60초 살고, 맞든 틀리든 한 번 쓰면 사라진다.
//! - **사람이 폐기한 기기는 그 `operator` 행으로 다시 등록할 수 없다**(`operator.device_key_closed`, migration 295). 기기에서 지운 것은
//!   손으로 등록하면 풀린다. 자동 등록(`auto`)은 한 번도 키를 둔 적이 없는 기기에만 된다. `auto` 는 보내는 쪽이 적는 값이라 폐기를 막는
//!   근거로 쓰지 않는다.
//! - 소유자의 역할이 owner·admin 인 오퍼레이터만 등록한다. 등록된 기기는 서버의 직접 주소를 알 수 있기 때문이다.
//! - **로그인을 대신하지 않는다.** 유효한 키의 정의는 [`ALLOWED_SQL`] 한 곳이다.
//! - 등록·교체·폐기는 감사 줄을 남기고 `operator.changed` 를 outbox 로 낸다(다른 서버 프로세스도 받는다).
use super::operator::OperatorCore;
use super::operator_rest::json_text;
use crate::auth::{Auth, RequireOperator};
use crate::directory::{internal, json_err};
use crate::perm::{Target, TargetKind, require_cap};
use crate::write::{AuditEntry, Body, emit_event, read_body, record_audit};
use crate::writes_settings::ip_of;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::sync::Arc;

/// 서명할 값이 사는 시간(초).
pub const CHALLENGE_TTL_SECS: i32 = 60;

/// 쓰기 역할에 있어야 하는 권한. 오퍼레이터 코어 묶음(`write::OPERATOR_PRIVILEGES`)에는 넣지 않는다 — GRANT 가 늦으면
/// 오퍼레이터 표면 전체가 꺼진다. 없으면 이 라우트만 503 이다.
pub const DEVICE_KEY_PRIVILEGES: &[(&str, &str)] = &[
    ("operator_device_key", "SELECT"),
    ("operator_device_key", "INSERT"),
    ("operator_device_key", "UPDATE"),
    ("operator_device_key", "DELETE"),
    ("operator_device_challenge", "SELECT"),
    ("operator_device_challenge", "INSERT"),
    ("operator_device_challenge", "UPDATE"),
    ("operator_device_challenge", "DELETE"),
];

/// 지금 직접 연결을 받아 줄 기기 — `(공개키, 오퍼레이터 id)`. 폐기·역할 내림·계정 끄기를 여기서 함께 거른다.
pub const ALLOWED_SQL: &str = "select k.public_key, k.operator_id::text from operator_device_key k \
     join operator o on o.id = k.operator_id join account a on a.id = o.owner_account_id \
     where o.revoked_at is null and a.disabled_at is null and a.role in ('owner', 'admin')";

/// 오퍼레이터가 서명하는 글. 앞머리로 용도를 못 박아 다른 서명과 섞이지 않게 한다.
pub fn signed_message(operator_id: &str, nonce: &str, public_key: &str) -> Vec<u8> {
    format!("harkroom-operator-device-key/v1\n{operator_id}\n{nonce}\n{public_key}").into_bytes()
}

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Registration {
    pub public_key: String,
    pub nonce: String,
    pub signature: String,
    /// 앱이 띄운 오퍼레이터가 스스로 하는 등록.
    pub auto: bool,
}

/// `{ publicKey: 소문자 hex 64, nonce: 1~128자, signature: 소문자 hex 128 }`.
pub fn parse_registration(body: &Body) -> Result<Registration, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("Expected object");
    };
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let (public_key, nonce, signature) = (text("publicKey"), text("nonce"), text("signature"));
    if !lower_hex(public_key, 64) {
        return Err("publicKey");
    }
    if nonce.is_empty() || nonce.len() > 128 {
        return Err("nonce");
    }
    if !lower_hex(signature, 128) {
        return Err("signature");
    }
    Ok(Registration {
        public_key: public_key.to_owned(),
        nonce: nonce.to_owned(),
        signature: signature.to_owned(),
        auto: o.get("auto").and_then(Value::as_bool) == Some(true),
    })
}

/// 공개키의 주인이 이 오퍼레이터·이 값에 서명했나.
pub fn proves_possession(operator_id: &str, r: &Registration) -> bool {
    verifies(&signed_message(operator_id, &r.nonce, &r.public_key), r)
}

/// `r` 의 서명이 `text` 의 것인가.
pub(super) fn verifies(text: &[u8], r: &Registration) -> bool {
    let (Ok(key), Ok(sig)) = (hex::decode(&r.public_key), hex::decode(&r.signature)) else {
        return false;
    };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(text, &sig)
        .is_ok()
}

pub(super) fn db_error(e: sqlx::Error) -> Response {
    // 42501 = 권한 없음. GRANT 가 아직이면 이 라우트만 닫힌다.
    if e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "42501")
    {
        eprintln!("core: device key off - write role lacks privileges");
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "device_key_unavailable",
            "device keys are not available on this server yet",
        );
    }
    internal(e)
}

fn forbidden() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "device_key_forbidden",
        "only devices of an owner or admin can register a device key",
    )
}

/// 에이전트로 선 요청이면 거절한다.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
fn operator_only(auth: &Auth) -> Result<(), Response> {
    if auth.account.is_some() {
        return Err(json_err(
            StatusCode::FORBIDDEN,
            "operator_only",
            "an agent cannot manage the device key",
        ));
    }
    Ok(())
}

/// `operator.changed` 를 outbox 로 낸다 — 이 서버와 다른 서버가 모두 받는다. 실패해도 응답은 바꾸지 않는다(60초 재확인이 받친다).
pub(super) async fn announce(core: &OperatorCore, operator_id: &str) {
    let ev = json!({ "type": "operator.changed", "operatorId": operator_id, "audience": "all" });
    let sent = match core.write.acquire().await {
        Ok(mut conn) => emit_event(&mut conn, &ev).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = sent {
        eprintln!(
            "core: operator.changed event failed: {}",
            crate::db_trace::kind(&e)
        );
    }
}

/// `POST /operators/self/device-key/challenge` — 서명할 1회용 값. 앞 값은 덮는다.
pub async fn challenge(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, auth): RequireOperator,
) -> Response {
    if let Err(r) = operator_only(&auth) {
        return r;
    }
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("os random");
    let nonce = hex::encode(b);
    let put = sqlx::query(
        "insert into operator_device_challenge (operator_id, nonce_hash, expires_at) \
         select o.id, $2, now() + make_interval(secs => $3) from operator o join account a on a.id = o.owner_account_id \
          where o.id = $1::uuid and o.revoked_at is null and a.disabled_at is null and a.role in ('owner', 'admin') \
         on conflict (operator_id) do update set nonce_hash = excluded.nonce_hash, expires_at = excluded.expires_at",
    )
    .bind(&op.id)
    .bind(crate::auth::hash_token(&nonce))
    .bind(f64::from(CHALLENGE_TTL_SECS))
    .execute(&core.write)
    .await;
    match put {
        Ok(r) if r.rows_affected() == 1 => json_text(
            json!({
                "operatorId": op.id,
                "nonce": nonce,
                "expiresInSeconds": CHALLENGE_TTL_SECS,
            })
            .to_string(),
        ),
        Ok(_) => forbidden(),
        Err(e) => db_error(e),
    }
}

/// `GET /operators/self/device-key` — 지금 등록된 키(없으면 null)와, 받아 줄 기기에게만 서버의 직접 연결 정보(`direct`).
pub async fn show(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, auth): RequireOperator,
) -> Response {
    if let Err(r) = operator_only(&auth) {
        return r;
    }
    let key: Result<Option<(String, bool)>, _> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select public_key, public_key in (select public_key from ({ALLOWED_SQL}) ok) \
         from operator_device_key where operator_id = $1::uuid"
    )))
    .bind(&op.id)
    .fetch_optional(&core.write)
    .await;
    match key {
        Ok(k) => {
            let direct = k
                .as_ref()
                .filter(|(_, allowed)| *allowed)
                .and(crate::direct::process_info())
                .map(crate::direct::Info::view);
            let auto = k.is_none()
                && crate::direct::process_info().is_some()
                && match may_auto_register(&core, &op.id).await {
                    Ok(v) => v,
                    Err(e) => return db_error(e),
                };
            let key = k.map(|(key, _)| key);
            json_text(
                json!({ "publicKey": key, "direct": direct, "autoRegister": auto }).to_string(),
            )
        }
        Err(e) => db_error(e),
    }
}

/// 이 기기 키의 감사에서 본 것 — (기기 키를 둔 적이 있나, 사람이 폐기한 적이 있나). 폐기 표시가 없던 옛 서버가 지운 것도 여기서 드러난다.
async fn past(core: &OperatorCore, operator_id: &str) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "select count(*) > 0, \
                coalesce(bool_or(action = 'operator.device_key.revoked' and actor_handle is not null), false) \
           from audit_log where target = $1 and action in ('operator.device_key.registered', \
                'operator.device_key.replaced', 'operator.device_key.revoked')",
    )
    .bind(operator_id)
    .fetch_one(&core.pool)
    .await
}

/// 스스로 등록해도 되는 기기인가 — 키를 둔 적도 폐기된 적도 없고, 소유자가 지금 owner·admin 이다.
async fn may_auto_register(core: &OperatorCore, operator_id: &str) -> Result<bool, sqlx::Error> {
    let open: bool = sqlx::query_scalar(
        "select exists (select 1 from operator o join account a on a.id = o.owner_account_id \
          where o.id = $1::uuid and o.device_key_closed is null and o.revoked_at is null \
            and a.disabled_at is null and a.role in ('owner', 'admin'))",
    )
    .bind(operator_id)
    .fetch_one(&core.write)
    .await?;
    Ok(open && !past(core, operator_id).await?.0)
}

enum Stored {
    /// 사람이 폐기했다.
    Closed,
    /// 스스로 등록할 수 있는 기기가 아니다.
    NotAuto,
    Same,
    New,
    Replaced,
    Forbidden,
    Taken,
}

async fn store(
    core: &OperatorCore,
    operator_id: &str,
    public_key: &str,
    auto: bool,
) -> Result<Stored, sqlx::Error> {
    let mut tx = core.write.begin().await?;
    // 폐기(`remove`)도 이 행을 먼저 잠근다 — 둘이 겹쳐도 폐기 뒤에 키가 남지 않는다.
    let closed: Option<Option<String>> =
        sqlx::query_scalar("select device_key_closed from operator where id = $1::uuid for update")
            .bind(operator_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(closed) = closed else {
        return Ok(Stored::Forbidden);
    };
    // 폐기된 오퍼레이터가 쥔 채 남은 같은 키는 비운다 — 같은 기기를 다시 등록하는 길이다.
    sqlx::query(
        "delete from operator_device_key k using operator o \
          where o.id = k.operator_id and k.public_key = $1 and o.revoked_at is not null",
    )
    .bind(public_key)
    .execute(&mut *tx)
    .await?;
    let before: Option<String> = sqlx::query_scalar(
        "select public_key from operator_device_key where operator_id = $1::uuid for update",
    )
    .bind(operator_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (had, by_person) = if before.is_none() && closed.is_none() {
        past(core, operator_id).await?
    } else {
        (false, false)
    };
    if by_person || closed.as_deref() == Some("person") {
        return Ok(Stored::Closed);
    }
    if auto && (had || closed.is_some() || before.as_deref().is_some_and(|b| b != public_key)) {
        return Ok(Stored::NotAuto);
    }
    let put = sqlx::query(
        "insert into operator_device_key (operator_id, public_key) \
         select o.id, $2 from operator o join account a on a.id = o.owner_account_id \
          where o.id = $1::uuid and o.revoked_at is null and a.disabled_at is null and a.role in ('owner', 'admin') \
         on conflict (operator_id) do update set public_key = excluded.public_key, registered_at = now()",
    )
    .bind(operator_id)
    .bind(public_key)
    .execute(&mut *tx)
    .await;
    match put {
        Ok(r) if r.rows_affected() == 0 => return Ok(Stored::Forbidden),
        Ok(_) => {}
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Ok(Stored::Taken);
        }
        Err(e) => return Err(e),
    }
    if closed.is_some() {
        sqlx::query("update operator set device_key_closed = null where id = $1::uuid")
            .bind(operator_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(match before {
        Some(b) if b == public_key => Stored::Same,
        Some(_) => Stored::Replaced,
        None => Stored::New,
    })
}

/// `PUT /operators/self/device-key` — 등록·교체. 앞 키는 곧바로 무효다.
pub async fn register(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, auth): RequireOperator,
    req: Request,
) -> Response {
    if let Err(r) = operator_only(&auth) {
        return r;
    }
    let (parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let reg = match parse_registration(&body) {
        Ok(r) => r,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "bad_request", m),
    };
    // 맞든 틀리든 지운다 — 값 하나로 서명을 여러 번 대 볼 수 없다.
    let fresh: Option<bool> = match sqlx::query_scalar(
        "delete from operator_device_challenge where operator_id = $1::uuid \
         returning nonce_hash = $2 and expires_at > now()",
    )
    .bind(&op.id)
    .bind(crate::auth::hash_token(&reg.nonce))
    .fetch_optional(&core.write)
    .await
    {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    if fresh != Some(true) || !proves_possession(&op.id, &reg) {
        return json_err(
            StatusCode::FORBIDDEN,
            "device_key_proof_failed",
            "the challenge is gone or the signature does not match",
        );
    }
    let action = match store(&core, &op.id, &reg.public_key, reg.auto).await {
        Ok(Stored::Same) => None,
        Ok(Stored::New) => Some("operator.device_key.registered"),
        Ok(Stored::Replaced) => Some("operator.device_key.replaced"),
        Ok(Stored::Forbidden) => return forbidden(),
        Ok(Stored::Closed) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "device_key_revoked",
                "a person revoked this device's key; add the device again to use it",
            );
        }
        Ok(Stored::NotAuto) => {
            return json_err(
                StatusCode::CONFLICT,
                "auto_register_refused",
                "this device cannot register itself",
            );
        }
        Ok(Stored::Taken) => {
            return json_err(
                StatusCode::CONFLICT,
                "device_key_taken",
                "this key belongs to another device",
            );
        }
        Err(e) => return db_error(e),
    };
    if let Some(action) = action {
        record_audit(
            &core.write,
            AuditEntry {
                action,
                actor_id: Some(&op.owner_account_id),
                actor_handle: None,
                target: Some(&op.id),
                ip: ip_of(&parts, &core.trust).as_deref(),
                detail: if reg.auto {
                    json!({ "auto": true })
                } else {
                    json!({})
                },
            },
        )
        .await;
        announce(&core, &op.id).await;
    }
    json_text(json!({ "publicKey": reg.public_key }).to_string())
}

/// 키와 남은 1회용 값을 지우고 까닭을 적는다. 사람의 폐기는 키가 없어도 적는다 — 첫 자동 등록 직전의 폐기를 잃지 않게.
/// 지웠거나(사람이면) 적었으면 참.
async fn close(core: &OperatorCore, id: &str, person: bool) -> Result<bool, sqlx::Error> {
    let mut tx = core.write.begin().await?;
    let found: Option<i32> =
        sqlx::query_scalar("select 1 from operator where id = $1::uuid for update")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if found.is_none() {
        return Ok(false);
    }
    let gone = sqlx::query("delete from operator_device_key where operator_id = $1::uuid")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if !gone && !person {
        return Ok(false);
    }
    sqlx::query("delete from operator_device_challenge where operator_id = $1::uuid")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "update operator set device_key_closed = case when $2 then 'person' \
           else coalesce(device_key_closed, 'device') end where id = $1::uuid",
    )
    .bind(id)
    .bind(person)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn remove(
    core: &OperatorCore,
    operator_id: &str,
    actor: (&str, Option<&str>),
    ip: Option<String>,
) -> Response {
    match close(core, operator_id, actor.1.is_some()).await {
        Ok(false) => {
            return json_err(StatusCode::NOT_FOUND, "not_found", "no device key");
        }
        Ok(true) => {}
        Err(e) => return db_error(e),
    }
    record_audit(
        &core.write,
        AuditEntry {
            action: "operator.device_key.revoked",
            actor_id: Some(actor.0),
            actor_handle: actor.1,
            target: Some(operator_id),
            ip: ip.as_deref(),
            detail: json!({}),
        },
    )
    .await;
    announce(core, operator_id).await;
    StatusCode::NO_CONTENT.into_response()
}

/// `DELETE /operators/self/device-key` — 오퍼레이터가 자기 키를 지운다.
pub async fn remove_self(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, auth): RequireOperator,
    req: Request,
) -> Response {
    if let Err(r) = operator_only(&auth) {
        return r;
    }
    let ip = ip_of(&req.into_parts().0, &core.trust);
    remove(&core, &op.id, (&op.owner_account_id, None), ip).await
}

/// `DELETE /operators/{id}/device-key` — 사람이 기기 키만 폐기한다(오퍼레이터는 계속 돈다). `operator.manage`.
pub async fn remove_by_id(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let target = Target {
        kind: TargetKind::Operator,
        id: &id,
    };
    let me = match require_cap(&core.pool, &auth, "operator.manage", Some(target)).await {
        Ok(me) => me,
        Err(r) => return r,
    };
    remove(
        &core,
        &id,
        (&me.id, Some(&me.handle)),
        ip_of(&parts, &core.trust),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;

    const OP: &str = "00000000-0000-4000-8000-000000000001";

    fn signed(op: &str, nonce: &str) -> Registration {
        let kp = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public_key = hex::encode(kp.public_key().as_ref());
        let signature = hex::encode(kp.sign(&signed_message(op, nonce, &public_key)));
        Registration {
            public_key,
            nonce: nonce.into(),
            signature,
            auto: false,
        }
    }

    #[test]
    fn signature_is_bound_to_operator_nonce_and_key() {
        let r = signed(OP, "n1");
        assert!(proves_possession(OP, &r));
        assert!(!proves_possession(
            "00000000-0000-4000-8000-000000000002",
            &r
        ));
        let other_nonce = Registration {
            nonce: "n2".into(),
            ..signed(OP, "n1")
        };
        assert!(!proves_possession(OP, &other_nonce));
        let other_key = Registration {
            public_key: "11".repeat(32),
            ..signed(OP, "n1")
        };
        assert!(!proves_possession(OP, &other_key));
    }

    #[test]
    fn registration_shape() {
        let r = signed(OP, "n1");
        let body = |k: &str, v: Value| {
            let mut o =
                json!({ "publicKey": r.public_key, "nonce": r.nonce, "signature": r.signature });
            o[k] = v;
            Body::Json(o)
        };
        assert_eq!(
            parse_registration(&body("nonce", json!("n1"))),
            Ok(signed(OP, "n1"))
        );
        assert!(parse_registration(&Body::None).is_err());
        assert!(
            parse_registration(&body("publicKey", json!(r.public_key.to_uppercase()))).is_err()
        );
        assert!(parse_registration(&body("publicKey", json!("ab"))).is_err());
        assert!(parse_registration(&body("signature", json!("ab"))).is_err());
        assert!(parse_registration(&body("nonce", json!(""))).is_err());
        assert!(parse_registration(&body("nonce", json!("x".repeat(129)))).is_err());
    }
}
