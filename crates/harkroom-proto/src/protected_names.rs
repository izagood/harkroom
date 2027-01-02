//! 작업 폴더에서 **다음 턴**의 지시·도구·플러그인을 바꾸는 이름. 러너의 작업 폴더 검사(`lane_guard`)와 샌드박스의 쓰기 금지가
//! 같은 목록을 쓴다 — 한쪽에만 있는 이름은 틈이 된다.

/// [`same_name`] 꼴로 적은 이름. 비교하는 쪽도 그 함수를 지난 이름을 쓴다.
pub const PROTECTED_NAMES: &[&str] = &[
    // `.codex`: codex 프로젝트 설정 폴더(security F1). 러너는 여기 아무것도 깔지 않는다.
    ".claude",
    ".opencode",
    ".agents",
    ".codex",
    "claude.md",
    "claude.local.md",
    "agents.md",
    "context.md",
    ".mcp.json",
    "opencode.json",
    "opencode.jsonc",
    // kilo 프로젝트 설정·지시 이름(7.8.17 실측 — 이 이름들이 읽혔다).
    "kilo.json",
    "kilo.jsonc",
    ".kilo",
    ".kilocode",
    ".kilocoderules",
    // grok 프로젝트 설정 폴더.
    ".grok",
];

/// 하네스가 실제로 찾는 글자 그대로의 이름과, 폴더인지. 샌드박스는 없는 이름도 이 글자로 자리를 막는다.
pub const PROTECTED_LITERALS: &[(&str, bool)] = &[
    (".claude", true),
    (".opencode", true),
    (".agents", true),
    (".codex", true),
    ("CLAUDE.md", false),
    ("CLAUDE.local.md", false),
    ("AGENTS.md", false),
    ("CONTEXT.md", false),
    (".mcp.json", false),
    ("opencode.json", false),
    ("opencode.jsonc", false),
    ("kilo.json", false),
    ("kilo.jsonc", false),
    (".kilo", true),
    (".kilocode", true),
    (".kilocoderules", false),
    (".grok", true),
];

/// 이름을 비교할 때 쓰는 한 꼴 — 파일 시스템이 같게 보는 이름은 같은 글자가 된다. 이름을 견주는 곳은 모두 이 함수를 쓴다.
pub fn same_name(name: &str) -> String {
    name.to_lowercase()
        .replace('\u{17f}', "s")
        .replace(['\u{fb05}', '\u{fb06}'], "st")
}

pub fn is_protected(name: &str) -> bool {
    PROTECTED_NAMES.contains(&same_name(name).as_str())
}

/// 저장소의 git 폴더(워크트리에서는 파일). 작업 폴더는 저장소일 수 있어 [`PROTECTED_NAMES`] 에는 넣지 않는다.
const GIT_DIR: &str = ".git";

/// 파일 도구로 쓰지 않는 경로인가. 작업 폴더 기준 경로를 받고, 어느 깊이에 있는 이름이든 본다.
pub fn is_protected_path(path: &str) -> bool {
    path.split('/')
        .any(|name| is_protected(name) || same_name(name) == GIT_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_cover_every_protected_name() {
        let lower: Vec<String> = PROTECTED_LITERALS
            .iter()
            .map(|(n, _)| same_name(n))
            .collect();
        assert_eq!(lower, PROTECTED_NAMES);
        assert!(is_protected("Agents.MD") && !is_protected("README.md"));
    }

    #[test]
    fn names_are_compared_in_one_form() {
        for (name, form) in [
            ("Agents.MD", "agents.md"),
            ("AGENT\u{17f}.md", "agents.md"),
            ("\u{212a}ilo.json", "kilo.json"),
            ("te\u{fb05}", "test"),
            ("te\u{fb06}", "test"),
            ("보고서.md", "보고서.md"),
        ] {
            assert_eq!(same_name(name), form, "{name}");
        }
        assert!(is_protected("agent\u{17f}.md") && is_protected(".\u{212a}ilo"));
        assert!(is_protected_path("a/opencode.j\u{17f}on/b"));
        assert!(!is_protected("agentz.md"));
    }

    #[test]
    fn a_path_is_protected_by_any_of_its_names() {
        for (name, _) in PROTECTED_LITERALS {
            for path in [name.to_string(), format!("a/{name}"), format!("{name}/b/c")] {
                assert!(is_protected_path(&path), "{path}");
                assert!(is_protected_path(&path.to_uppercase()), "{path}");
            }
        }
        for path in [".git", "a/.git/config", ".GIT/x"] {
            assert!(is_protected_path(path), "{path}");
        }
        for path in ["", "a/b", ".gitignore", ".github/x", "git/x", "claude/x"] {
            assert!(!is_protected_path(path), "{path}");
        }
    }
}
