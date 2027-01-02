//! 키 바꾸기(K2b) — `PUT /exec/agents/{agentId}/keys/{credentialId}/value`. 「키 넣기」([`super::exec_key_enter`])로 세운 줄의
//! 값을 **같은 비밀의 새 판**으로 바꾼다. 줄·키 연결·부여·허용 목록·고정된 스레드는 그대로다 — 줄 id 가 바뀌지 않는다.
//!
//! - 누가: **그 에이전트의 주인이면서 그 비밀의 주인인 사람의 로그인 세션**만(넣기와 같은 판정 — 값을 들여오는 길이다).
//!   남의 에이전트·남의 비밀·없는 줄·그 목록에 없는 줄·옛 키 줄(표지 없음)·풀·로컬 줄은 가르지 않고 전부 `Forbidden` 이다.
//! - 한 tx: 목록 잠금 → 대상 읽기(비밀 줄 `for update`) → 가장 큰 판 + 1 로 봉인 → 새 판 넣기 → 옛 판 폐기(봉투 지움) → `updated_at`.
//!   비밀 화면의 값 바꾸기(`secret_writes`)와 같은 순서다. 어디서든 실패하면 옛 값이 그대로 남는다.
//! - 값: 답·감사·오류·로그 어디에도 싣지 않는다. 봉인은 판 번호가 정해진 뒤(AAD 에 판이 든다) 길이 넘긴 닫힘이 한다 —
//!   이 모듈의 tx 는 값을 보지 않는다.
//! - 기기 판정 스위치는 보지 않는다: 부여를 새로 세우지 않는다(있던 부여 그대로). 스위치가 꺼진 동안에도 샌 키는 바꿀 수 있어야 한다.
use super::exec_combo::ComboError;
use super::exec_key_enter as ke;
use crate::auth::{Account, Auth};
use sqlx::PgPool;

/// 이 길이 쓰는 권한 전부 — homelab GRANT 와 같아야 한다. 하나라도 없으면 `main.rs` 가 이 길만 붙이지 않는다.
/// 넣기 길에 없던 칸: `secret.kind` SELECT · `secret.updated_at` UPDATE(`for update` 도 이 칸으로 선다) ·
/// `secret_version` 의 판 읽기와 폐기(`sealed`·`revoked_at` UPDATE) · 자격 줄·허용 목록 읽기. 전부 비밀 쓰기·자격 길이 이미 쓰는 칸이다.
pub const KEY_REPLACE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_exec_credential.agent_id", "SELECT"),
    ("agent_exec_credential.credential_id", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("exec_credential.id", "SELECT"),
    ("exec_credential.kind", "SELECT"),
    ("exec_credential.key_link_id", "SELECT"),
    ("exec_key_link", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.kind", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.exec_entered", "SELECT"),
    ("secret.updated_at", "UPDATE"),
    ("secret_version.secret_id", "SELECT"),
    ("secret_version.version", "SELECT"),
    ("secret_version.revoked_at", "SELECT"),
    ("secret_version.secret_id", "INSERT"),
    ("secret_version.version", "INSERT"),
    ("secret_version.sealed", "INSERT"),
    ("secret_version.size_bytes", "INSERT"),
    ("secret_version.created_by", "INSERT"),
    ("secret_version.sealed", "UPDATE"),
    ("secret_version.revoked_at", "UPDATE"),
    ("audit_log", "INSERT"),
];

/// 켤 때 보는 권한 전부 — 위 표 + 기동 키 확인.
pub fn privileges() -> Vec<(&'static str, &'static str)> {
    KEY_REPLACE_PRIVILEGES
        .iter()
        .chain(crate::secrets::verify::SECRET_KEY_CHECK_PRIVILEGES)
        .copied()
        .collect()
}

/// 바꿀 비밀 — 사람(`$1`)이 에이전트(`$2`)의 주인이고, 줄(`$3`)이 그 에이전트 목록에 든 키 줄이며, 그 비밀이
/// 「키 넣기」 표지가 선 글 비밀이고 주인이 같은 사람일 때만 한 줄. 비밀 줄을 잠근다 — 같은 비밀의 다른 바꾸기·지우기와 줄 선다.
pub const TARGET_SQL: &str = "select s.id::text from agent_exec_credential l \
       join agent_config c on c.account_id = l.agent_id \
       join account a on a.id = c.account_id \
       join exec_credential x on x.id = l.credential_id \
       join exec_key_link k on k.id = x.key_link_id \
       join secret s on s.id = k.secret_id \
      where l.agent_id = $2::uuid and l.credential_id = $3::uuid \
        and c.owner_account_id = $1::uuid and a.kind = 'agent' and a.deleted_at is null \
        and x.kind = 'key' and s.exec_entered and s.kind = 'text' and s.owner_account_id = $1::uuid \
        for update of s";

/// 지금까지의 가장 큰 판 — 폐기된 판도 센다(번호를 다시 쓰지 않는다).
pub const MAX_VERSION_SQL: &str =
    "select coalesce(max(version), 0)::int from secret_version where secret_id = $1::uuid";

pub const VERSION_INSERT_SQL: &str = "insert into secret_version (secret_id, version, sealed, size_bytes, created_by) \
     values ($1::uuid, $2, $3, $4, $5::uuid)";

/// 옛 판 폐기 — 봉투를 지운다. 값 꺼내기는 폐기 안 된 가장 큰 판만 읽는다.
pub const REVOKE_OLD_SQL: &str = "update secret_version set sealed = null, revoked_at = now() \
     where secret_id = $1::uuid and version < $2 and revoked_at is null";

pub const TOUCH_SQL: &str = "update secret set updated_at = now() where id = $1::uuid";

/// 계정마다 분당 10번 — 넣기([`ke::RATE`])와 같은 값, 따로 센다.
pub const RATE: crate::rate_limit::Rule = ke::RATE;

/// 새 판의 봉인 글과 값 크기(바이트).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedVersion {
    pub sealed: String,
    pub size_bytes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replaced {
    pub version: i32,
}

/// 한 tx 로 바꾼다. `seal(비밀 id, 새 판)` 은 판 번호가 정해진 뒤 한 번 불린다 — 값은 그 닫힘 안에만 있다.
/// 대상이 아니면(주인 아님·없는 줄·표지 없는 줄 등) 전부 `Forbidden` 이고 `seal` 은 불리지 않는다.
pub async fn replace<F>(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
    seal: F,
) -> Result<Replaced, ComboError>
where
    F: FnOnce(&str, i32) -> SealedVersion + Send,
{
    if !ke::session_human(account, auth) {
        return Err(ComboError::Forbidden);
    }
    let actor = super::exec_combo::human(account, auth)?;
    super::exec_combo::uuid(agent_id, "agentId")?;
    super::exec_combo::uuid(credential_id, "credentialId")?;
    let mut tx = pool.begin().await?;
    sqlx::query(super::exec_credential::ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let secret_id: String = sqlx::query_scalar(TARGET_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let done = bump(&mut tx, actor, &secret_id, seal).await?;
    tx.commit().await?;
    Ok(done)
}

/// 새 판을 세우고 옛 판을 폐기한다 — 비밀 줄을 잠그고 주인을 본 tx 에서만 부른다. 부른 쪽이 commit 한다.
pub(crate) async fn bump<F>(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    secret_id: &str,
    seal: F,
) -> Result<Replaced, ComboError>
where
    F: FnOnce(&str, i32) -> SealedVersion + Send,
{
    let have: i32 = sqlx::query_scalar(MAX_VERSION_SQL)
        .bind(secret_id)
        .fetch_one(&mut *tx)
        .await?;
    let version = have.checked_add(1).ok_or(ComboError::Conflict)?;
    let s = seal(secret_id, version);
    sqlx::query(VERSION_INSERT_SQL)
        .bind(secret_id)
        .bind(version)
        .bind(&s.sealed)
        .bind(s.size_bytes)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    sqlx::query(REVOKE_OLD_SQL)
        .bind(secret_id)
        .bind(version)
        .execute(&mut *tx)
        .await?;
    sqlx::query(TOUCH_SQL)
        .bind(secret_id)
        .execute(&mut *tx)
        .await?;
    Ok(Replaced { version })
}

/// 값 하나를 그 판으로 봉인한다.
pub(crate) fn seal_text(
    keyring: &crate::secrets::keyring::SecretKeyring,
    value: &[u8],
    secret_id: &str,
    version: i32,
) -> SealedVersion {
    SealedVersion {
        sealed: keyring.seal(
            value,
            &crate::secrets::keyring::SecretAad {
                secret_id,
                version: version.into(),
                kind: crate::secrets::keyring::SecretKind::Text,
            },
        ),
        size_bytes: value.len() as i32,
    }
}

/// 요청 본문 — `{ "value": "…" }` 하나뿐. 모르는 칸은 거절한다.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    value: String,
}

/// 본문에서 값만 꺼낸다 — 넣기와 같은 규칙([`ke::key_line`]). 풀어 낸 글은 곧바로 `Zeroizing` 에 담아 떨어질 때 지운다
/// (받은 바이트 자체는 요청이 끝날 때까지 남는다). 꼴이 틀리면 `None` — 오류에 값을 싣지 않는다.
pub fn value_of(raw: &[u8]) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    // serde 는 구조체를 배열(`["…"]`)로도 푼다 — 객체만 받는다.
    if raw.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let body: Body = serde_json::from_slice(raw).ok()?;
    let text = zeroize::Zeroizing::new(body.value);
    ke::key_line(&text)
}

// ---------------------------------------------------------------------------------------------
// HTTP 길
// ---------------------------------------------------------------------------------------------

/// `PUT /exec/agents/{agentId}/keys/{credentialId}/value` — `{ value }` → 200 `{ id }`(같은 자격 줄 id).
/// 순서: 사람의 로그인 세션(PAT 아님) → 속도 제한 → 값 꼴 → 한 tx. 감사에는 줄 id 와 새 판 번호만 싣는다.
pub async fn replace_route(
    axum::extract::State(st): axum::extract::State<std::sync::Arc<ke::KeyEnterState>>,
    crate::auth::RequireAccount(me, auth): crate::auth::RequireAccount,
    axum::extract::Path((agent_id, credential_id)): axum::extract::Path<(String, String)>,
    parts: axum::http::request::Parts,
    raw: axum::body::Bytes,
) -> axum::response::Response {
    use super::exec_combo_routes::{fail, json_ok};
    use axum::http::StatusCode;
    if !ke::session_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let verdict = st.limiter.hit(&format!("exec-key-replace:{}", me.id), RATE);
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let Some(value) = value_of(&raw) else {
        return fail(ComboError::Invalid("value"));
    };
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        let seal =
            |secret_id: &str, version: i32| seal_text(&st.keyring, &value, secret_id, version);
        match replace(&st.write, &me, &auth, &agent_id, &credential_id, seal).await {
            Ok(done) => {
                let ip = crate::writes_settings::ip_of(&parts, &st.trust);
                crate::write::record_audit(
                    &st.write,
                    crate::write::AuditEntry {
                        action: "exec.key.replaced",
                        actor_id: Some(&me.id),
                        actor_handle: Some(&me.handle),
                        target: Some(&agent_id),
                        ip: ip.as_deref(),
                        detail: serde_json::json!({
                            "credentialId": credential_id,
                            "version": done.version,
                        }),
                    },
                )
                .await;
                json_ok(StatusCode::OK, serde_json::json!({ "id": credential_id }))
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub fn routes(
    st: ke::KeyEnterState,
    auth: crate::auth::AuthPools,
    cors: std::sync::Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<std::sync::Arc<ke::KeyEnterState>>::new()
        .put(
            "/exec/agents/{agentId}/keys/{credentialId}/value",
            replace_route,
        )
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
        router: t.router.with_state(std::sync::Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_one_value_and_nothing_else() {
        assert_eq!(
            value_of(br#"{"value":"  sk-new \n"}"#).unwrap().as_slice(),
            b"sk-new"
        );
        for bad in [
            &br#"{}"#[..],
            br#"{"value":""}"#,
            br#"{"value":"a b"}"#,
            br#"{"value":3}"#,
            br#"{"value":"k","provider":"openai"}"#,
            br#"{"value":"k","baseUrl":"https://gw.example.com"}"#,
            br#"["k"]"#,
            b"not json",
        ] {
            assert!(value_of(bad).is_none());
        }
        let max = format!(r#"{{"value":"{}"}}"#, "a".repeat(ke::KEY_MAX_BYTES));
        assert!(value_of(max.as_bytes()).is_some());
        let over = format!(r#"{{"value":"{}"}}"#, "a".repeat(ke::KEY_MAX_BYTES + 1));
        assert!(value_of(over.as_bytes()).is_none());
    }

    #[test]
    fn target_needs_owner_of_both_agent_and_secret_and_the_entered_mark() {
        for cond in [
            "c.owner_account_id = $1::uuid",
            "s.owner_account_id = $1::uuid",
            "a.deleted_at is null",
            "x.kind = 'key'",
            "s.exec_entered",
            "l.agent_id = $2::uuid and l.credential_id = $3::uuid",
            "for update of s",
        ] {
            assert!(TARGET_SQL.contains(cond), "{cond}");
        }
        assert!(REVOKE_OLD_SQL.contains("version < $2"));
        assert!(REVOKE_OLD_SQL.contains("sealed = null"));
    }
}
