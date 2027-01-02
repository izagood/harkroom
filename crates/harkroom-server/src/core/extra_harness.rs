//! 지금 안 쓰는 하네스(opencode·kilo·pi·omp)를 묶어 끄는 플래그 — 서버 몫.
//!
//! 기본은 꺼짐이다. 꺼져 있으면 서버는 그 하네스를 **새로 고르는 것**(만들기·기본값·에이전트 설정 바꾸기)만 거절한다. 이미 그
//! 하네스인 에이전트의 값은 건드리지 않는다 — 다른 칸을 고치는 저장도 통과하고, 턴은 러너가 「꺼진 하네스」로 분명히 실패시킨다.
//! 같은 env 이름을 오퍼레이터도 읽는다(`harkroom_accounts::extra`).
use axum::http::StatusCode;
use axum::response::Response;

/// 플래그 뒤에 있는 하네스(`harkroom_accounts::EXTRA_HARNESSES` 와 같다).
pub const EXTRA_HARNESSES: [&str; 5] = ["opencode", "kilo", "pi", "omp", "grok"];

/// 플래그 값의 뜻 — `on` 만 켜짐.
pub fn parse(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("on")
}

/// 이 서버에서 열려 있는가.
pub fn on() -> bool {
    parse(crate::env_once::EXTRA_HARNESSES.as_deref())
}

/// `before` 에서 `want` 로 바꾸는 것이 꺼진 하네스를 새로 고르는 일인가.
pub fn newly_closed(want: &str, before: Option<&str>, extra_on: bool) -> bool {
    !extra_on && EXTRA_HARNESSES.contains(&want) && before != Some(want)
}

/// 거절 답. 이름은 우리 목록의 고정 글자뿐이다.
pub fn refusal(harness: &str) -> Response {
    crate::directory::json_err(
        StatusCode::BAD_REQUEST,
        "harness_off",
        &format!(
            "꺼진 하네스({harness})는 고를 수 없다 — 다시 쓰려면 서버와 오퍼레이터에 HARKROOM_EXTRA_HARNESSES=on 을 준다"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_choices_of_the_four_are_refused_while_off() {
        assert!(!parse(None) && !parse(Some("off")) && !parse(Some("1")));
        assert!(parse(Some("on")));
        for h in EXTRA_HARNESSES {
            assert!(newly_closed(h, Some("claude-code"), false), "{h}");
            assert!(newly_closed(h, None, false), "{h}");
            assert!(
                !newly_closed(h, Some(h), false),
                "{h}: 그대로 두는 저장은 통과"
            );
            assert!(!newly_closed(h, None, true), "{h}: 켠 길");
        }
        assert!(!newly_closed("codex", Some("pi"), false));
        assert!(!newly_closed("claude-code", None, false));
    }
}
