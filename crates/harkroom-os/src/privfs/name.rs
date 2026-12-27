//! 서버·에이전트가 준 이름을 경로 한 칸으로 쓸 때의 거름(두 OS 공통 규칙). 설계: internal#8 §9.

/// `name` 이 어느 OS 에서든 **폴더 안의 이름 한 칸**으로만 읽히면 참. 경로 구분자·드라이브·`.`/`..`·NUL·`:`·
/// Windows 예약 이름(CON·NUL·COM1·CONIN$ …, 확장자가 붙어도)·끝 점/공백·제어 문자는 거절한다.
/// 유닉스에서도 같은 규칙을 쓴다 — 같은 이름이 Windows 에서만 다르게 읽히는 일을 막는다.
pub fn is_safe_component(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 || name == "." || name == ".." {
        return false;
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    // CONIN$·CONOUT$ 는 콘솔 입출력 장치 이름이다(확장자가 붙어도 장치로 열린다).
    const RESERVED: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    if RESERVED.contains(&stem.as_str()) {
        return false;
    }
    if let Some(rest) = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
    {
        // COM0~9·LPT0~9 와 위첨자 숫자 ¹²³ 도 예약이다.
        let mut cs = rest.chars();
        if let (Some(d), None) = (cs.next(), cs.next())
            && (d.is_ascii_digit() || matches!(d, '¹' | '²' | '³'))
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::is_safe_component as ok;

    #[test]
    fn plain_names_pass() {
        for n in [
            "a",
            "turn-1.json",
            "x y",
            "CONSOLE",
            "CONIN",
            "com10",
            "lpt",
            ".hidden",
            "한글",
        ] {
            assert!(ok(n), "{n}");
        }
    }

    #[test]
    fn path_like_and_reserved_names_fail() {
        for n in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "C:",
            "C:x",
            "file:ads",
            "\\\\host\\share",
            "con",
            "NUL.txt",
            "com1",
            "Lpt9.log",
            "COM¹",
            "CONIN$",
            "conout$.txt",
            "aux ",
            "trail.",
            "trail ",
            "nul\0",
            "a\nb",
            "a*b",
            "a?b",
        ] {
            assert!(!ok(n), "{n:?}");
        }
        assert!(!ok(&"a".repeat(256)));
    }
}
