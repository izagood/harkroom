//! 외부 실행 에이전트(`agent_config.execution = 'external'`, 마이그레이션 359~362) — 계정 종류는 에이전트지만 오퍼레이터가 아니라
//! 바깥 서비스가 돌린다. 여기는 **기본 막음**과 그 일의 여러 파일이 함께 쓰는 조각을 둔다. 막음은 이렇다:
//!
//! - 부르기: [`super::invoke_gate::may_invoke`] 가 언제나 거절한다.
//! - 인증: [`crate::auth`]·[`super::ws`] 의 에이전트 길이 이 계정으로 서지 않는다.
//! - 글쓰기: [`super::msg_post::post_tx`] 가 이 계정을 글쓴이로 받지 않는다.
//! - 설정: 표의 트리거·제약이 거절하고, 라우트는 그것을 [`refusal`] 로 409 로 바꾼다.
//!
//! 이 막음은 스위치([`super::switches::EXTERNAL_AGENTS`])와 상관없이 언제나 선다.
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sqlx::{PgConnection, PgExecutor, PgPool};
use zeroize::Zeroizing;

pub const UNSUPPORTED: &str = "external_agent_unsupported";

/// 봇 입구의 경로.
pub const BOT_PATH: &str = "/bot/mcp";

/// 전체 스위치.
pub fn on() -> bool {
    super::switches::read(&super::switches::EXTERNAL_AGENTS) == "on"
}

/// 새 봇 토큰 — 원문은 만든 응답에 한 번만 나간다.
pub fn new_token() -> Zeroizing<String> {
    let mut raw = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut raw[..]).expect("os random");
    Zeroizing::new(format!(
        "{}{}",
        crate::auth::EXTERNAL_BOT_TOKEN_PREFIX,
        URL_SAFE_NO_PAD.encode(&raw[..])
    ))
}

/// 봇 줄을 잠그고 상태를 준다. 바꾸는 쪽은 `write`, 읽고 기대는 쪽은 아니다. 잠금 순서는 어디서나 봇 → 허용 → 이벤트 → 채널 글이다.
pub async fn lock_bot(
    c: &mut PgConnection,
    agent: &str,
    write: bool,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(if write {
        "select state from external_agent where account_id = $1::uuid for update"
    } else {
        "select state from external_agent where account_id = $1::uuid for share"
    })
    .bind(agent)
    .fetch_optional(c)
    .await
}

/// 기동 때 이 부분의 권한이 다 있는지. 모자라면 그 부분만 끄고 까닭을 한 줄 남긴다.
pub async fn can(pool: &PgPool, what: &str, need: &[&[(&str, &str)]]) -> bool {
    let all: Vec<(&str, &str)> = need.iter().flat_map(|p| p.iter().copied()).collect();
    match crate::write::missing_in(
        pool,
        &all,
        super::msg_post::MESSAGE_POST_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: external agents {what} off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: external agents {what} off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    }
}

/// 이 계정이 외부 실행 에이전트인가. DB 함수에 묻는다(표 읽기 권한이 필요 없다).
pub async fn is_external<'e>(
    db: impl PgExecutor<'e>,
    account_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("select is_external_agent($1::uuid)")
        .bind(account_id)
        .fetch_one(db)
        .await
}

pub(crate) fn unsupported() -> Response {
    crate::directory::json_err(
        StatusCode::CONFLICT,
        UNSUPPORTED,
        "this agent runs outside Harkroom, so this setting does not apply to it",
    )
}

/// DB 의 막음(트리거·제약)에 걸린 오류면 그 409 답. 아니면 `None`.
pub(crate) fn refusal(e: &sqlx::Error) -> Option<Response> {
    let d = e.as_database_error()?;
    let ours = d.constraint() == Some("agent_config_external_closed")
        || (d.code().as_deref() == Some("23514")
            && matches!(
                d.message(),
                UNSUPPORTED | "external_agent_fixed" | "external_agent_channel_not_allowed"
            ));
    ours.then(unsupported)
}

/// PATCH 본문이 외부 실행 에이전트에도 뜻이 있는 칸(이름·켜고 끄기)뿐인가.
pub(crate) fn patch_allowed(m: &serde_json::Map<String, serde_json::Value>) -> bool {
    m.keys()
        .all(|k| matches!(k.as_str(), "handle" | "displayName" | "disabled"))
}
