//! 키 주소가 준 모델 이름 목록의 규칙 — 오퍼레이터(받을 때)와 서버(적을 때)가 같은 판정을 쓴다.
use crate::exec_key_env::model_ok;

/// 목록 하나에 담는 이름 수.
pub const LIST_MAX: usize = 500;

/// 목록을 못 받은 까닭 — 이 글자들만 서버로 간다.
pub const UNAUTHORIZED: &str = "unauthorized";
pub const NO_ROUTE: &str = "no_route";
pub const TIMEOUT: &str = "timeout";
pub const TOO_LARGE: &str = "too_large";
pub const REDIRECT: &str = "redirect";
pub const BAD_SHAPE: &str = "bad_shape";
pub const UNREACHABLE: &str = "unreachable";
pub const FAIL_CODES: &[&str] = &[
    UNAUTHORIZED,
    NO_ROUTE,
    TIMEOUT,
    TOO_LARGE,
    REDIRECT,
    BAD_SHAPE,
    UNREACHABLE,
];

/// 눈에 보이지 않는 글자 — 서식 문자·빈 채움 글자·변이 선택자. 화면에서 다른 이름처럼 보이게 한다.
fn invisible(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x034F | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x206F | 0x2800 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB
        | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A
        | 0xE0000..=0xE0FFF)
}

/// 목록에 담을 이름인가 — 모델 칸의 규칙([`model_ok`])에 더해 `-` 로 시작하지 않고(명령 인자로 읽힌다) 보이지 않는 글자가 없다.
pub fn list_name_ok(name: &str) -> bool {
    model_ok(name) && !name.starts_with('-') && !name.chars().any(invisible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_read_as_flags_or_hide_letters_are_out() {
        for ok in ["glm-4.6", "org/model:free", "claude-opus[1m]", "모델-1"] {
            assert!(list_name_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "-p",
            "--model",
            "a b",
            "a\nb",
            "a\u{200b}b",
            "a\u{202e}b",
            "\u{feff}a",
            "a\u{e0041}",
            &"a".repeat(121),
        ] {
            assert!(!list_name_ok(bad), "{bad:?}");
        }
    }
}
