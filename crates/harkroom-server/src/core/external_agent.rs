//! 외부 실행 에이전트(`agent_config.execution = 'external'`, 마이그레이션 359~362) — 계정 종류는 에이전트지만 오퍼레이터가 아니라
//! 바깥 서비스가 돌린다. 아직 만드는 길이 없다. 여기는 **기본 막음**만 둔다:
//!
//! - 부르기: [`super::invoke_gate::may_invoke`] 가 언제나 거절한다.
//! - 인증: [`crate::auth`]·[`super::ws`] 의 에이전트 길이 이 계정으로 서지 않는다.
//! - 글쓰기: [`super::msg_post::post_tx`] 가 이 계정을 글쓴이로 받지 않는다.
//! - 설정: 표의 트리거·제약이 거절하고, 라우트는 그것을 [`refusal`] 로 409 로 바꾼다.
//!
//! 이 막음은 스위치([`super::switches::EXTERNAL_AGENTS`])와 상관없이 언제나 선다.
use axum::http::StatusCode;
use axum::response::Response;
use sqlx::PgExecutor;

pub const UNSUPPORTED: &str = "external_agent_unsupported";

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
