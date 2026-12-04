//! 오퍼레이터가 턴을 띄울 때 그 턴의 **실행 자격**을 서버에 묻는 두 길. 길 이름의 `exec-combo` 는 옛 이름이 남은 것이다 —
//! 고르는 것은 자격 줄([`super::agent_exec_credential`])이다.
//!
//! - `GET /agent/exec-combo?threadRootId=` (기동 답) → `{comboId: null, credentialId, kind: "pool"|"key"|"none", accountPool}`.
//!   러너를 어떤 모드로 띄울지 고르는 **길잡이**다. 주소·비밀 id·값은 싣지 않는다. 허락이 아니다 — 값은 아래 길만 준다.
//! - `POST /agent/exec-combo/credential` `{leaseId, token}` (턴 답) → 풀이면 이름만, 키면 주소와 값.
//!   인자는 임대뿐이다. 어느 스레드·자격·비밀인지는 **서버가 임대에서** 고른다 — 본문의 다른 칸(`secretId`·`comboId`·
//!   `threadRootId`·`baseUrl`·`name`)은 읽지 않는다.
//!
//! 약속:
//! - 고르는 순서는 스레드 고정 → 에이전트 기본 → 로컬(`kind: none`)이다. 답의 `comboId` 칸은 늘 `null` 이다(오퍼레이터와의
//!   답 꼴 약속이라 칸은 남긴다).
//! - 키 줄의 값은 `agent_secret_reveal` 의 거절 사슬(만료 → 소유자 비활성 → `not_granted` → `not_own_agent` → `wrong_channel` →
//!   `wrong_operator` → `grant_suspended` → `no_value`)을 **그대로** 지나야 열린다. 속도 제한도 그 길과 같은 통이다.
//! - 값을 준 것·막은 것은 `secret_access_log` 한 줄로 남는다(그 길과 같다). 답은 전부 `cache-control: no-store`.
//! - 오퍼레이터를 거친 에이전트만(403 `forbidden`). 키링이 없으면 턴 답은 409(`secret_store_disabled`·`secret_key_mismatch`).
//! - 칸 권한은 [`super::agent_exec_credential::AGENT_EXEC_CREDENTIAL_PRIVILEGES`] — 쓰기 풀에 하나라도 없으면 `main.rs` 가
//!   두 길을 붙이지 않는다(404 — 오퍼레이터는 그것을 로컬로 읽는다).
use super::agent_exec_credential as xc;
use super::agent_secret_reveal::{
    AgentSecretRevealState, Revealed, Sel, no_store, read_lease, reveal_body, reveal_with,
};
use super::grant_reads::{parse_query, through_operator};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{FromRequestParts, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 자격 없음 — 오퍼레이터는 로컬 설정 길을 그대로 쓴다.
pub const NONE_BODY: &str = r#"{"comboId":null,"kind":"none","accountPool":null}"#;

fn denied_code(code: &str) -> Response {
    no_store(json_err(
        StatusCode::FORBIDDEN,
        code,
        &format!("exec combo not usable: {code}"),
    ))
}

const FORBIDDEN: &str = "only an agent through its operator can do this";

/// `GET /agent/exec-combo?threadRootId=`.
pub async fn startup(
    State(st): State<Arc<AgentSecretRevealState>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(q) = parse_query(raw.as_deref(), &[], &["threadRootId"]) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "threadRootId: Invalid uuid",
        );
    };
    let root = q[0].as_deref();
    let Some(op) = auth.operator.as_ref() else {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    };
    match startup_credential(&st, &me.id, &op.id, root).await {
        Err(e) => internal(e),
        Ok(Startup::Chosen(Err(d))) => denied_code(d.code()),
        Ok(Startup::Chosen(Ok(c))) => no_store(json_ok(xc::kind_body(&c))),
    }
}

/// 기동 답.
pub enum Startup {
    Chosen(Result<xc::Chosen, xc::Denial>),
}

/// 기동 답 — 스레드 고정 → 에이전트 기본 → 한 번도 설정 안 했으면 로컬. 로컬·풀은 여기서 고정한다.
pub async fn startup_credential(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    root: Option<&str>,
) -> sqlx::Result<Startup> {
    Ok(Startup::Chosen(
        super::cred_failover::choose(
            &st.write,
            agent_id,
            operator_id,
            root,
            None,
            xc::PinWhen::RootMember,
        )
        .await?
        .verdict,
    ))
}

/// `{leaseId: uuid, token: 1–200}` — 다른 칸은 읽지 않는다.
pub fn parse_body(v: &Value) -> Option<(String, String)> {
    let o = v.as_object()?;
    let lease_id = o.get("leaseId")?.as_str()?;
    if !crate::lists::is_zod_uuid(lease_id) {
        return None;
    }
    let token = o.get("token")?.as_str()?;
    if !(1..=200).contains(&super::secret_writes::len16(token)) {
        return None;
    }
    Some((lease_id.to_owned(), token.to_owned()))
}

/// 턴 답의 결과. 값은 `CredentialKey` 에만 있다.
pub enum Answer {
    /// 임대가 없거나 이 에이전트·오퍼레이터의 것이 아니거나 끝났다.
    LeaseInvalid,
    /// 값 사슬에서 막혔다(코드·상태는 `/agent/secrets/reveal` 과 같다).
    Secret(super::agent_secret_reveal::RevealDenial),
    /// 자격 줄(CR2)로 고른 로컬·풀 — 몸은 `xc::kind_body`.
    Chosen(xc::Chosen),
    /// 자격 줄을 쓸 수 없다.
    Refused(xc::Denial),
    /// 자격 줄의 키 — 값 사슬을 지났고 그 스레드에 고정됐다.
    CredentialKey {
        credential_id: String,
        base_url: String,
        reveal: zeroize::Zeroizing<String>,
    },
    /// 그 키가 오늘 상한에 닿았다(`key_budget`, 스위치 `on`) — 값 사슬에 들어가지 않았고 스레드도 고정하지 않았다.
    KeyCap,
    /// 값 사슬을 지나는 사이 그 스레드가 다른 자격으로 고정됐고, 서버가 한 번 다시 골라도 또 어긋났다 — 값을 내주지 않는다.
    Raced,
}

/// 고정 경합일 때 서버가 고르기를 되풀이하는 횟수(처음 + 다시 한 번).
pub const RACE_TRIES: usize = 2;

/// 턴 답 — 임대에서 스레드를 찾고 자격 줄을 고른다. 키 줄이면 값 사슬을 지난다.
pub async fn turn_credential(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease_id: &str,
    token: &str,
) -> sqlx::Result<Answer> {
    let now_ms = super::msg_post::now_ms();
    let now = super::msg_post::iso_ms(now_ms);
    let Some(lease) = read_lease(st, agent_id, operator_id, lease_id, token, &now).await? else {
        return Ok(Answer::LeaseInvalid);
    };
    // 값 사슬을 지나는 사이 다른 자격으로 고정됐으면(사람이 그 사이 바꿨거나 다른 턴이 먼저 적었다) 서버가
    // 한 번 다시 고른다 — 두 번째는 고정 줄로 풀린다. 오퍼레이터는 503 을 다시 묻지 않고 그 턴을 실패시키므로
    // 여기서 흡수한다. 두 번 다 어긋나면 그대로 `Raced` 다.
    let mut answer = Answer::Raced;
    for _ in 0..RACE_TRIES {
        answer = turn_chosen(st, agent_id, operator_id, lease.clone(), now_ms, &now).await?;
        if !matches!(answer, Answer::Raced) {
            break;
        }
    }
    Ok(answer)
}

/// 이 턴이 실제 쓴 자격 줄 id 를 그 임대에 적는다(s307 ②, 마이그레이션 217). 표시용 칸이라 실패해도 턴을 막지 않는다 —
/// 칸 권한(`update (credential_id)`)이 아직 없으면 기록만 남기고 넘어간다.
pub(crate) const RECORD_LEASE_CREDENTIAL_SQL: &str =
    "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid";

async fn record_lease_credential(w: &PgPool, lease_id: &str, credential_id: &str) {
    if let Err(e) = sqlx::query(RECORD_LEASE_CREDENTIAL_SQL)
        .bind(lease_id)
        .bind(credential_id)
        .execute(w)
        .await
    {
        eprintln!("exec-combo credential: lease credential not recorded: {e}");
    }
}

/// 임대의 스레드·채널로 자격 줄을 고른다. 키는 값 사슬을 지난 뒤에만 고정하고 값을 내준다.
///
/// 넘김(`cred_failover`, 스위치 `on`)이 고른 줄은 스레드에 고정하지 않는다. 키가 오늘 상한에 닿아 거절되면 그 줄에 표지를 적고
/// **같은 물음에서** 다시 고른다(줄마다 한 번). 다시 고른 줄이 키가 아니면 이 턴은 상한 답 그대로다 — 이 물음은 키 방식 러너의
/// 것이라 풀·로컬 줄로는 돌 수 없다. 표지가 남았으니 다음 턴의 기동 답이 그 줄을 고른다.
async fn turn_chosen(
    st: &AgentSecretRevealState,
    agent_id: &str,
    operator_id: &str,
    lease: super::agent_secret_reveal::Lease,
    now_ms: i64,
    now: &str,
) -> sqlx::Result<Answer> {
    use super::agent_secret_reveal::RevealDenial;
    use super::cred_failover as cf;
    let root = lease.thread_root_id.clone();
    let channel = lease.channel_id.clone();
    let lease_id = lease.id.clone();
    // 이 물음에서 상한으로 거절된 키 줄.
    let mut capped: Vec<String> = Vec::new();
    loop {
        let picked = cf::choose(
            &st.write,
            agent_id,
            operator_id,
            Some(&root),
            Some(&channel),
            xc::PinWhen::Lease,
        )
        .await?;
        let (credential_id, base_url, secret_id) = match picked.verdict {
            Err(d) => return Ok(Answer::Refused(d)),
            Ok(xc::Chosen::Key {
                id,
                base_url,
                secret_id,
            }) => (id, base_url, secret_id),
            Ok(_) if !capped.is_empty() => return Ok(Answer::KeyCap),
            Ok(c) => {
                if let Some(id) = c.id() {
                    record_lease_credential(&st.write, &lease_id, id).await;
                }
                return Ok(Answer::Chosen(c));
            }
        };
        // 이미 거절된 줄로 돌아왔다(넘길 줄이 없거나 넘기지 않는 스레드다) — 상한 답이다.
        if capped.contains(&credential_id) {
            return Ok(Answer::KeyCap);
        }
        // KB4 — 스위치가 `on` 이고 이 키가 오늘 상한에 닿았으면(사람이 직접 부른 턴 제외) 값 사슬 앞에서 거절한다.
        // 꺼짐·그림자·상한 없음은 바로 통과한다.
        if super::key_budget::gate(super::key_budget::Turn {
            lease_id: &lease_id,
            agent_id,
            channel_id: &channel,
            thread_root_id: &root,
            credential_id: &credential_id,
        })
        .await
            == super::key_budget::Gate::Refuse
        {
            match cf::mode() {
                Some(cf::Mode::On) if capped.len() < cf::MAX_CANDIDATES => {
                    cf::mark_key_cap(&st.write, &credential_id, now_ms).await?;
                    capped.push(credential_id);
                    continue;
                }
                Some(cf::Mode::Shadow) => cf::shadow(
                    &st.write,
                    agent_id,
                    operator_id,
                    Some(&root),
                    Some(&channel),
                    Some(&credential_id),
                ),
                _ => {}
            }
            return Ok(Answer::KeyCap);
        }
        let revealed = reveal_with(
            st,
            st.keyring.as_ref(),
            agent_id,
            operator_id,
            Some(lease.clone()),
            Sel::Id(&secret_id),
            now_ms,
            now,
        )
        .await?;
        return Ok(match revealed {
            // 판정과 읽기 사이에 비밀이 지워졌다 — 이름으로 다시 찾지 않는다.
            Revealed::Denied(RevealDenial::NotFound) => Answer::Refused(xc::Denial::Unusable),
            // 부여·채널·속도 제한 등으로 막혔다 — 그 턴은 막힌다. 다른 줄·로컬로 넘어가지 않고, 스레드도 고정하지 않는다.
            Revealed::Denied(d) => Answer::Secret(d),
            Revealed::Ok {
                secret,
                version,
                value,
            } => {
                // 넘겨서 고른 줄은 고정하지 않는다 — 앞 줄의 한도가 풀리면 그 줄로 돌아간다.
                if picked.over.is_none()
                    && !xc::pin_after_reveal(
                        &st.write,
                        agent_id,
                        operator_id,
                        &root,
                        &channel,
                        &credential_id,
                    )
                    .await?
                {
                    return Ok(Answer::Raced);
                }
                record_lease_credential(&st.write, &lease_id, &credential_id).await;
                // KB3 — 이 키의 오늘 쓴 양을 상한과 견준 그림자 한 줄. 기록만 한다(꺼져 있거나 `on` 이거나 상한이 없으면 아무것도 안 한다) — 답은 그대로다.
                super::key_budget::turn_key(super::key_budget::Turn {
                    lease_id: &lease_id,
                    agent_id,
                    channel_id: &channel,
                    thread_root_id: &root,
                    credential_id: &credential_id,
                });
                Answer::CredentialKey {
                    credential_id,
                    base_url,
                    reveal: zeroize::Zeroizing::new(reveal_body(
                        &secret.id,
                        &secret.name,
                        &secret.kind,
                        secret.filename.as_deref(),
                        version,
                        value.as_bytes(),
                    )),
                }
            }
        });
    }
}

/// `POST /agent/exec-combo/credential`.
pub async fn credential(State(st): State<Arc<AgentSecretRevealState>>, req: Request) -> Response {
    let (mut parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, crate::write::BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => {
            return json_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "fst_err_ctp_body_too_large",
                "Request body is too large",
            );
        }
    };
    let parsed = match crate::write::fastify_body(&parts.headers, &bytes) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (me, auth) = match RequireAccount::from_request_parts(&mut parts, &()).await {
        Ok(RequireAccount(me, auth)) => (me, auth),
        Err(r) => return r,
    };
    let op = match (&me.kind[..], auth.operator.as_ref()) {
        ("agent", Some(op)) => op,
        _ => return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN),
    };
    if st.keyring.is_none() {
        return super::secret_writes::disabled(st.mismatch);
    }
    let json = match &parsed {
        crate::write::Body::Json(v) => v.clone(),
        crate::write::Body::None => json!({}),
        crate::write::Body::Text(t) => Value::String(t.clone()),
    };
    let Some((lease_id, token)) = parse_body(&json) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "leaseId and token are required",
        );
    };
    match turn_credential(&st, &me.id, &op.id, &lease_id, &token).await {
        Err(e) => internal(e),
        Ok(Answer::LeaseInvalid) => no_store(json_err(
            StatusCode::FORBIDDEN,
            "lease_invalid",
            "exec combo not usable: lease_invalid",
        )),
        Ok(Answer::Secret(d)) => no_store(json_err(
            d.status(),
            d.code(),
            &format!("secret not revealed: {}", d.code()),
        )),
        Ok(Answer::Chosen(c)) => no_store(json_ok(xc::kind_body(&c))),
        Ok(Answer::Refused(d)) => denied_code(d.code()),
        Ok(Answer::KeyCap) => denied_code(super::key_budget::KEY_CAP_CODE),
        Ok(Answer::CredentialKey {
            credential_id,
            base_url,
            reveal,
        }) => no_store(json_ok(
            xc::key_body(&credential_id, &base_url, &reveal)
                .as_str()
                .to_owned(),
        )),
        // 서버가 한 번 다시 골라도 어긋났다. 오퍼레이터는 이 답을 다시 묻지 않는다 — `unavailable` 로 받아 그 턴을
        // 실패시킨다(값은 나가지 않았다). 다음 턴은 그때 고정된 줄로 풀린다.
        Ok(Answer::Raced) => no_store(json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "exec credential changed while resolving",
        )),
    }
}

/// 두 길 — `agent_secret_reveal::routes` 가 같은 상태·같은 층(auth·cors)으로 붙인다.
pub fn table() -> crate::route_table::Table<Arc<AgentSecretRevealState>> {
    crate::route_table::Table::new()
        .get("/agent/exec-combo", startup)
        .post("/agent/exec-combo/credential", credential)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_takes_only_the_lease() {
        const LEASE: &str = "11111111-1111-4111-8111-111111111111";
        let extra = json!({
            "leaseId": LEASE, "token": "t", "secretId": "x", "comboId": "y",
            "threadRootId": "z", "baseUrl": "https://evil.example.com", "name": "gh-token"
        });
        assert_eq!(parse_body(&extra), Some((LEASE.to_owned(), "t".to_owned())));
        assert!(parse_body(&json!({"leaseId": "nope", "token": "t"})).is_none());
        assert!(parse_body(&json!({"leaseId": LEASE, "token": ""})).is_none());
        assert!(parse_body(&json!({"leaseId": LEASE})).is_none());
        assert!(parse_body(&json!([])).is_none());
    }
}
