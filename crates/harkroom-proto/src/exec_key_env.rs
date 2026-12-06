//! 커스텀 키 줄의 모델·추가 env 규칙 — 서버(저장할 때·판정할 때)·오퍼레이터(넘길 때)·러너(턴 env 에 붙일 때) 모두 같은 판정을 쓴다.
//!
//! - 추가 env 는 **정확한 이름 허용 목록**([`ENV_ALLOWED`])에 든 것만 받는다. 머리(prefix)로 받지 않는다 — claude 바이너리는
//!   `CLAUDE_CODE_*` 만 천 개가 넘고, 그중에는 권한 검사 끄기·관리 설정 경로·플러그인 싣기·프록시·클라우드 전환·다른 주소 칸이 섞여 있다
//!   (security 검토, PR #2941). 하나 더할 때마다 security 검토를 받는다.
//! - 지금 목록은 claude-code 하네스 몫이다. 다른 하네스는 하네스별 목록을 따로 둔다(후속).
//! - 금지 목록([`ENV_DENIED`])과 비밀 끝 금지([`ENV_SECRET_SUFFIXES`])는 허용 목록이 실수로 넓어져도 막는 두 번째 장치로 남긴다.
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

/// 받는 이름 — 정확히 같을 때만. 손으로 게이트웨이를 띄울 때 쓰는 설정과 해가 없는 몇 개뿐이다.
pub const ENV_ALLOWED: &[&str] = &[
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "CLAUDE_CODE_AUTO_MODE_MODEL",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    "CLAUDE_CODE_AUTO_MODE_SERVER",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "MAX_THINKING_TOKENS",
    "DISABLE_TELEMETRY",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_AUTOUPDATER",
    "DISABLE_PROMPT_CACHING",
];

/// 허용 목록에 들어와도 받지 않는 이름(두 번째 장치) — harkroom 이 붙이는 주소·토큰·설정 폴더, 하위 프로세스 env 걷기 스위치.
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

/// 이름 판정 — 대문자·숫자·`_` 만, 첫 글자는 대문자, 허용 목록에 정확히 들고 금지·비밀 꼴이 아닐 때.
pub fn env_name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= ENV_NAME_MAX
        && b[0].is_ascii_uppercase()
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
        && ENV_ALLOWED.contains(&name)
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

    /// security 검토(PR #2941)의 ⓐ~ⓖ — 머리로 받던 때는 지나던 이름들. 정확한 목록 밖이라 막힌다.
    #[test]
    fn names_that_escape_harkroom_permissions_are_refused() {
        for n in [
            "CLAUDE_CODE_DANGEROUSLY_SKIP_PERMISSIONS",
            "CLAUDE_CODE_MANAGED_SETTINGS_PATH",
            "CLAUDE_CODE_REMOTE_SETTINGS_PATH",
            "CLAUDE_CODE_PLUGIN_DIRS",
            "CLAUDE_CODE_PLUGIN_ARCHIVE_URL",
            "CLAUDE_CODE_PLUGIN_SEED_DIR",
            "CLAUDE_CODE_LAUNCH_FOLDER_PLUGINS_TRUSTED",
            "CLAUDE_CODE_HTTPS_PROXY",
            "CLAUDE_CODE_PROXY_URL",
            "CLAUDE_CODE_USE_FOUNDRY",
            "CLAUDE_CODE_USE_MANTLE",
            "ANTHROPIC_BEDROCK_BASE_URL",
            "ANTHROPIC_VERTEX_BASE_URL",
            "CLAUDE_CODE_API_BASE_URL",
            "ANTHROPIC_IDENTITY_TOKEN_FILE",
            "ANTHROPIC_UNIX_SOCKET",
            "ANTHROPIC_CONFIG_DIR",
            "ANTHROPIC_LOG",
            "OPENAI_ORG",
            "CODEX_SANDBOX",
            "OPENCODE_PERMISSION",
            "DISABLE_SOMETHING_ELSE",
        ] {
            assert!(!env_name_ok(n), "{n}");
        }
    }

    #[test]
    fn every_allowed_name_passes_the_second_guard() {
        for n in ENV_ALLOWED {
            assert!(env_name_ok(n), "{n}");
        }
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
        // 상한은 목록 크기보다 크지 않으니 개수 넘침은 서버 파싱 앞단(JSON 객체 크기)에서만 생긴다 — 그 판정 자체는 남긴다.
        assert!(ENV_ALLOWED.len() <= ENV_MAX);
    }

    #[test]
    fn model_is_one_word() {
        assert!(model_ok("vendor/model-2.7"));
        assert!(!model_ok(""));
        assert!(!model_ok("a b"));
        assert!(!model_ok(&"m".repeat(MODEL_MAX + 1)));
    }
}
