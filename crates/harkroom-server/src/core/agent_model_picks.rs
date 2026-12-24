//! 스레드 모델 지정이 바뀐 한 줄([`Change`])과 하네스 이름 꼴([`harness_name_ok`]) — 사람의 작성창 칩([`super::msg_post_models`])과
//! 스레드 모델 고르기([`super::thread_model_set`])가 쓴다.
//!
//! 에이전트가 다른 에이전트를 부르며 모델·effort·하네스·실행 자격을 고르던 길은 걷었다(소유자 결정, 2026-12-25). 옛 러너가 보낸
//! `agentModels` 는 MCP 라우트가 버리고 결과에 알린다([`super::mcp::msg_post::drop_agent_picks`]).

/// 하네스 이름 꼴(`agent_harness.harness` 와 같은 1~32자, 소문자·숫자·`-`).
pub fn harness_name_ok(h: &str) -> bool {
    (1..=32).contains(&h.len())
        && h.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 바뀐 줄 — (에이전트, 모델·effort(None=풀기), 고른 하네스). 하네스는 시스템 줄에 함께 적는다.
pub type Change = (
    String,
    Option<(Option<String>, Option<String>)>,
    Option<String>,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_name_shape() {
        assert!(harness_name_ok("claude-code") && !harness_name_ok("../x") && !harness_name_ok(""));
    }
}
