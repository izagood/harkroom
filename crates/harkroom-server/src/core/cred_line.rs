//! 자격 시스템 줄의 글 경로와 넘김의 꼴([`Over`]).
//!
//! 단계·선호가 바뀐 줄은 [`super::cred_route`] 가 같은 글 경로([`line_post`])로 올린다.
use super::cred_limit::Limit;

/// 넘긴 것 — 어느 줄(`from`)이 왜(`reason`) 막혀 어느 줄(`to`)을 쓰나. 줄 id 뿐이다(이름·주소 없음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    pub from: String,
    pub to: String,
    pub reason: Limit,
}

/// 줄에 싣는 자격 이름의 길이 상한(UTF-16 단위).
const LABEL_MAX: usize = 60;

/// 줄이 더 쓰는 권한 — 글 경로의 칸은 글 경로가 본다. 여기는 이름을 읽는 칸뿐이다.
pub const LINE_PRIVILEGES: &[(&str, &str)] =
    &[("exec_credential", "SELECT"), ("account", "SELECT")];

pub const HANDLE_SQL: &str = "select handle from account where id = $1::uuid";

static LINE_POST: std::sync::OnceLock<super::msg_post::PostState> = std::sync::OnceLock::new();

/// 넘김 줄을 켠다(프로세스에 한 번) — `main.rs` 가 글 경로와 권한을 본 뒤 부른다.
pub fn enable_line(post: super::msg_post::PostState) {
    let _ = LINE_POST.set(post);
}

/// 넘김 줄을 올릴 글 경로(P2 — 단계·선호 줄 [`super::cred_route`] 도 같은 길로 올린다).
pub fn line_post() -> Option<&'static super::msg_post::PostState> {
    LINE_POST.get()
}

/// 넘김 줄이 켜졌는가.
pub fn line_enabled() -> bool {
    LINE_POST.get().is_some()
}

/// 넘김 줄 멱등 열쇠의 머리 — 서버만 쓴다. 글 쓰기 HTTP 길은 이 머리로 시작하는 열쇠를 거절한다(`msg_post`).
pub const LINE_KEY_PREFIX: &str = "cred-failover:";

/// 사람이 붙인 이름을 줄에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다. 잘렸으면 끝이 `…` 다(상한 안에서).
pub fn plain_label(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let one = one.trim();
    if one.encode_utf16().count() <= LABEL_MAX {
        return one.to_owned();
    }
    let mut cut = super::api_results::js_slice(one, LABEL_MAX - 1);
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_is_cut_and_mentions_are_defused() {
        assert_eq!(plain_label(" work\nsub @all "), "work sub ＠all");
        let cut = plain_label(&"가".repeat(200));
        assert_eq!(cut.chars().count(), LABEL_MAX);
        assert!(cut.ends_with('…'));
        assert_eq!(plain_label(&"가".repeat(LABEL_MAX)), "가".repeat(LABEL_MAX));
    }
}
