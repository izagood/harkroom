//! 커스텀 키 줄의 모델·추가 env 규칙 — 서버(저장할 때)·오퍼레이터(넘길 때)·러너(턴 env 에 붙일 때) 세 곳이 같은 판정을 쓴다.
//!
//! - 추가 env 는 **허용 목록**(이름 머리)에 들고 **금지 목록**에 없을 때만 받는다. 실행 경로·로더·셸·홈을 바꾸는 이름
//!   (`PATH`·`LD_*`·`DYLD_*`·`HOME`·`NODE_OPTIONS` …)은 허용 머리에 애초에 없다.
//! - harkroom 이 직접 붙이는 이름(주소·토큰·설정 폴더·env 걷기)은 덮지 못한다 — 금지 목록.
//! - 비밀 값은 env 칸이 아니라 토큰 칸으로 — `_KEY`·`_TOKEN`·`_SECRET`·`_PASSWORD` 로 끝나는 이름은 받지 않는다.
//! - 값은 한 줄 글(제어 문자 없음)이고 [`ENV_VALUE_MAX`] 바이트까지, 줄 하나에 [`ENV_MAX`] 개까지.
//! - 모델 이름은 공백·제어 문자 없는 한 낱말([`MODEL_MAX`] 자까지).

/// 줄 하나의 추가 env 개수 상한.
pub const ENV_MAX: usize = 16;
/// 추가 env 이름 길이 상한.
pub const ENV_NAME_MAX: usize = 64;
/// 추가 env 값 길이 상한(바이트).
pub const ENV_VALUE_MAX: usize = 256;
/// 모델 이름 길이 상한.
pub const MODEL_MAX: usize = 120;

/// 받는 이름의 머리 — 하네스가 읽는 설정 env 만. 정확히 같은 이름도 머리로 본다(`MAX_THINKING_TOKENS`).
pub const ENV_ALLOWED_PREFIXES: &[&str] = &[
    "ANTHROPIC_",
    "CLAUDE_CODE_",
    "MAX_THINKING_TOKENS",
    "DISABLE_",
    "OPENAI_",
    "CODEX_",
    "OPENCODE_",
];

/// 허용 머리에 들어도 받지 않는 이름 — harkroom 이 붙이는 주소·토큰·설정 폴더, 하위 프로세스 env 걷기 스위치.
pub const ENV_DENIED: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_GIT_BASH_PATH",
    "CLAUDE_CODE_SHELL",
    "CLAUDE_CODE_SHELL_PREFIX",
    "CLAUDE_CODE_TMPDIR",
    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "CODEX_HOME",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_CONFIG_CONTENT",
];

/// 비밀로 읽히는 이름 끝 — 값은 토큰 칸으로 넣는다.
pub const ENV_SECRET_SUFFIXES: &[&str] = &["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];

/// 이름 판정 — 대문자·숫자·`_` 만, 첫 글자는 대문자, 허용 머리에 들고 금지·비밀 꼴이 아닐 때.
pub fn env_name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= ENV_NAME_MAX
        && b[0].is_ascii_uppercase()
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
        && ENV_ALLOWED_PREFIXES.iter().any(|p| name.starts_with(p))
        && !ENV_DENIED.contains(&name)
        && !ENV_SECRET_SUFFIXES.iter().any(|s| name.ends_with(s))
}

/// 값 판정 — 한 줄(제어 문자 없음), [`ENV_VALUE_MAX`] 바이트까지. 빈 값도 받는다(`=` 로 끄는 설정).
pub fn env_value_ok(value: &str) -> bool {
    value.len() <= ENV_VALUE_MAX && !value.chars().any(char::is_control)
}

/// 모델 이름 판정 — 공백·제어 문자 없는 한 낱말, [`MODEL_MAX`] 자까지.
pub fn model_ok(model: &str) -> bool {
    !model.is_empty()
        && model.chars().count() <= MODEL_MAX
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// JSON 객체 `{이름: 값}` 을 판정해 이름 순으로 돌려준다. 하나라도 어긋나면 `None`(어느 칸인지는 싣지 않는다).
pub fn parse_env(v: &serde_json::Value) -> Option<Vec<(String, String)>> {
    let o = v.as_object()?;
    if o.len() > ENV_MAX {
        return None;
    }
    let mut out = Vec::with_capacity(o.len());
    for (k, v) in o {
        let s = v.as_str()?;
        if !env_name_ok(k) || !env_value_ok(s) {
            return None;
        }
        out.push((k.clone(), s.to_owned()));
    }
    out.sort();
    Some(out)
}

/// claude-code 에서 모델 칸이 채우는 env — 손으로 띄울 때 쓰는 셋과 같다. 추가 env 에 같은 이름이 있으면 그쪽이 이긴다.
pub const CLAUDE_CODE_MODEL_ENVS: &[&str] = &[
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_AUTO_MODE_MODEL",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_from_a_hand_written_claude_code_launch_are_accepted() {
        for n in [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "CLAUDE_CODE_AUTO_MODE_MODEL",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
            "MAX_THINKING_TOKENS",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
            "CLAUDE_CODE_AUTO_MODE_SERVER",
        ] {
            assert!(env_name_ok(n), "{n}");
        }
    }

    #[test]
    fn loader_path_home_and_harkroom_owned_names_are_refused() {
        for n in [
            "PATH",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "HOME",
            "SHELL",
            "NODE_OPTIONS",
            "CLAUDE_CONFIG_DIR",
            "HARKROOM_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
            "CLAUDE_CODE_SHELL_PREFIX",
            "OPENAI_API_KEY",
            "ANTHROPIC_FOO_SECRET",
            "anthropic_model",
            "ANTHROPIC-MODEL",
            "",
        ] {
            assert!(!env_name_ok(n), "{n}");
        }
        assert!(!env_name_ok(&format!(
            "ANTHROPIC_{}",
            "A".repeat(ENV_NAME_MAX)
        )));
    }

    #[test]
    fn values_are_one_short_line() {
        assert!(env_value_ok("160000"));
        assert!(env_value_ok(""));
        assert!(!env_value_ok("a\nb"));
        assert!(!env_value_ok("a\0b"));
        assert!(!env_value_ok(&"a".repeat(ENV_VALUE_MAX + 1)));
    }

    #[test]
    fn env_object_is_all_or_nothing_and_sorted() {
        assert_eq!(
            parse_env(
                &json!({"MAX_THINKING_TOKENS": "16000", "CLAUDE_CODE_AUTO_MODE_SERVER": "0"})
            ),
            Some(vec![
                ("CLAUDE_CODE_AUTO_MODE_SERVER".into(), "0".into()),
                ("MAX_THINKING_TOKENS".into(), "16000".into()),
            ])
        );
        assert_eq!(parse_env(&json!({})), Some(vec![]));
        assert_eq!(
            parse_env(&json!({"MAX_THINKING_TOKENS": "1", "PATH": "/x"})),
            None
        );
        assert_eq!(parse_env(&json!({"MAX_THINKING_TOKENS": 1})), None);
        assert_eq!(parse_env(&json!(["MAX_THINKING_TOKENS"])), None);
        let many: serde_json::Map<_, _> = (0..=ENV_MAX)
            .map(|i| (format!("CLAUDE_CODE_X{i}"), json!("1")))
            .collect();
        assert_eq!(parse_env(&serde_json::Value::Object(many)), None);
    }

    #[test]
    fn model_is_one_word() {
        assert!(model_ok("vendor/model-2.7"));
        assert!(!model_ok(""));
        assert!(!model_ok("a b"));
        assert!(!model_ok(&"m".repeat(MODEL_MAX + 1)));
    }
}
