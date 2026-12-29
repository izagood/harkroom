//! 에이전트가 설정 REST 를 직접 부르지 못하게 막는다. 에이전트의 설정 변경은 판정([`super::setting_judge`])과 기록을 지나는 MCP 도구
//! 하나로만 한다.
//!
//! - 스위치 `HARKROOM_SETTING_CHANGE` 가 켜졌을 때만 막는다. 꺼져 있으면 REST 는 전과 같다.
//! - 지정됐는지는 보지 않는다 — 지정을 거둔 에이전트가 REST 로 돌아가지 못하게 모든 에이전트에 건다.
//! - 인증 층([`crate::auth::layer`])이 라우트마다 부른다. 지정하는 길은 원래 로그인한 사람만 쓴다. 자기 채널에서 나가기, 기억, 자동화 한 번 돌리기는 설정이 아니라 막지 않는다.
use super::setting_delegate::on;
use crate::auth::Auth;
use axum::http::Method;

pub(crate) const CLOSED: &str = r#"{"error":{"code":"use_settings_change","message":"agents change Harkroom settings only with the settings.change tool"}}"#;

/// 이 요청을 막나.
pub(crate) fn closed(method: &Method, path: &str, auth: &Auth) -> bool {
    match &auth.account {
        Some(a) if a.kind == "agent" => is_setting(method, path, &a.id) && on(),
        _ => false,
    }
}

fn is_setting(method: &Method, path: &str, me: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts[..] {
        ["accounts", "agents"] | ["accounts", "agents", _] => true,
        ["accounts", "agents", _, "invokers" | "delegates", ..] => true,
        ["accounts", _, "handle" | "role" | "grants", ..] => true,
        ["channels", _, "members"] | ["channels", _, "teams", _, "add"] => true,
        ["channels", _, "members", who] => !who.eq_ignore_ascii_case(me),
        ["automations", _, "run"] => false,
        ["automations" | "skills" | "exec", ..] => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_writes_to_settings_are_closed() {
        let me = "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f70";
        for (m, p) in [
            (Method::POST, "/accounts/agents"),
            (Method::PATCH, "/accounts/agents/x"),
            (Method::DELETE, "/accounts/agents/x"),
            (Method::PUT, "/accounts/agents/x/invokers/y"),
            (Method::PATCH, "/accounts/me/handle"),
            (Method::PUT, "/accounts/x/role"),
            (Method::PUT, "/accounts/x/grants"),
            (Method::POST, "/channels/c/members"),
            (Method::POST, "/channels/c/teams/t/add"),
            (Method::DELETE, "/channels/c/members/other"),
            (Method::POST, "/automations"),
            (Method::PATCH, "/automations/x"),
            (Method::POST, "/automations/x/approve"),
            (Method::DELETE, "/skills/x"),
            (Method::PUT, "/exec/agents/x/credential-tiers"),
        ] {
            assert!(is_setting(&m, p, me), "{m} {p}");
        }
        let leave = format!("/channels/c/members/{me}");
        for (m, p) in [
            (Method::GET, "/accounts/agents"),
            (Method::GET, "/automations"),
            (Method::DELETE, leave.as_str()),
            (Method::POST, "/automations/x/run"),
            (Method::PUT, "/accounts/agents/x/memory/core"),
            (Method::POST, "/channels/c/messages"),
            (Method::PUT, "/accounts/me/status"),
        ] {
            assert!(!is_setting(&m, p, me), "{m} {p}");
        }
    }
}
