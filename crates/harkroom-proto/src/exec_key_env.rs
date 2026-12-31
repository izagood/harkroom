//! 커스텀 키 줄의 모델·추가 env 규칙 — 서버(저장할 때·판정할 때)·오퍼레이터(넘길 때)·러너(턴 env 에 붙일 때) 모두 같은 판정을 쓴다.
//!
//! - 추가 env 의 이름은 **자유**다(소유자 결정 2026-12-29). 환경변수로 성립하지 않는 것(빈 이름, `=`·NUL 이 든 이름, NUL 이 든 값)만
//!   거절한다. 넣을 수 있는 사람은 그대로다 — 직접 주소 키를 넣는 관리자이면서 주인인 사람.
//! - 하나만 예외다: harkroom 이 턴마다 직접 채우는 이름([`env_name_reserved`])은 덮으면 턴이 서지 않는다. 조용히 버리지 않고
//!   넣을 때 거절한다.
//! - 같은 이름을 harkroom 도 채우면(주소·토큰·모델·동작 스위치) **사용자 값이 이긴다**.
//! - 이름이 자유라 값에 비밀이 들 수 있다 — 서버는 봉인해 저장하고, [`ExtraEnv`] 의 `Debug` 는 이름만 보인다.
//! - 상한은 운영체제의 실행 인자·환경 합계(macOS 1 MiB)를 넘겨 턴이 뜨지 않는 일을 막는 것뿐이다.
//! - 모델 이름은 공백·제어 문자 없는 한 낱말([`MODEL_MAX`] 자까지).

use std::fmt;
use std::ops::Deref;

/// 추가 env 이름·값을 모두 더한 상한(바이트). macOS 의 실행 인자·환경 합계 1 MiB 안에 시스템 지시문·다른 env 자리를 남긴다.
pub const ENV_TOTAL_MAX: usize = 256 * 1024;
/// 값 하나의 상한(바이트). Linux 는 `이름=값` 하나가 128 KiB 를 넘으면 프로그램을 띄우지 못한다.
pub const ENV_VALUE_MAX: usize = 64 * 1024;
/// 모델 이름 길이 상한.
pub const MODEL_MAX: usize = 120;

/// 모델 주소·인증을 정하는 이름 — 추가 env 에 있으면 주소 칸·키 칸보다 이긴다. 모델 중계로 도는 턴은 이 이름과 함께 돌 수 없다.
pub const CONNECTION_ENVS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
];

/// harkroom 이 턴마다 직접 채우는 이름인가 — 턴 신원·열쇠(`HARKROOM_*`)와 세션·로그인 자리(`CLAUDE_CONFIG_DIR`).
/// 덮으면 도구 서버에 붙지 못하거나 이어 갈 세션을 찾지 못한다.
pub fn env_name_reserved(name: &str) -> bool {
    name == "CLAUDE_CONFIG_DIR" || name.starts_with("HARKROOM_")
}

/// 이름 판정 — 환경변수로 성립하고 harkroom 이 채우는 이름이 아닐 때.
pub fn env_name_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0']) && !env_name_reserved(name)
}

/// 값 판정 — NUL 없음, [`ENV_VALUE_MAX`] 바이트까지. 빈 값도 받는다(`=` 로 끄는 설정).
pub fn env_value_ok(value: &str) -> bool {
    value.len() <= ENV_VALUE_MAX && !value.contains('\0')
}

/// 판정을 지난 추가 env(이름 순). `Debug` 는 이름만 보인다.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ExtraEnv(Vec<(String, String)>);

impl fmt::Debug for ExtraEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(k, _)| k))
            .finish()
    }
}

impl Deref for ExtraEnv {
    type Target = [(String, String)];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ExtraEnv {
    /// `{이름: 값}` JSON 객체로.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.0
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect(),
        )
    }

    /// 주소·인증 이름([`CONNECTION_ENVS`])이 들었나.
    pub fn overrides_connection(&self) -> bool {
        self.0
            .iter()
            .any(|(k, _)| CONNECTION_ENVS.contains(&k.as_str()))
    }
}

/// 모델 이름 판정 — 공백·제어 문자 없는 한 낱말, [`MODEL_MAX`] 자까지.
pub fn model_ok(model: &str) -> bool {
    !model.is_empty()
        && model.chars().count() <= MODEL_MAX
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// JSON 객체 `{이름: 값}` 을 판정해 이름 순으로 돌려준다. 하나라도 어긋나면 `None`(어느 칸인지는 싣지 않는다).
pub fn parse_env(v: &serde_json::Value) -> Option<ExtraEnv> {
    let o = v.as_object()?;
    let mut out = Vec::with_capacity(o.len());
    let mut total = 0usize;
    for (k, v) in o {
        let s = v.as_str()?;
        total += k.len() + s.len();
        if !env_name_ok(k) || !env_value_ok(s) || total > ENV_TOTAL_MAX {
            return None;
        }
        out.push((k.clone(), s.to_owned()));
    }
    out.sort();
    Some(ExtraEnv(out))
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
    fn any_name_that_can_be_an_environment_variable_is_accepted() {
        for n in [
            "ANTHROPIC_MODEL",
            "API_TIMEOUT_MS",
            "HTTPS_PROXY",
            "https_proxy",
            "MY_CUSTOM_KEY",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
            "PATH",
            "npm_config_//registry.example.com/:_authToken",
            "한글",
        ] {
            assert!(env_name_ok(n), "{n}");
        }
        assert!(env_name_ok(&"A".repeat(300)));
    }

    #[test]
    fn impossible_names_and_names_harkroom_fills_every_turn_are_refused() {
        for n in [
            "",
            "A=B",
            "=A",
            "A\0B",
            "CLAUDE_CONFIG_DIR",
            "HARKROOM_TURN_ID",
            "HARKROOM_LANE_LOCAL",
        ] {
            assert!(!env_name_ok(n), "{n:?}");
        }
    }

    #[test]
    fn values_only_need_to_fit_and_have_no_nul() {
        for v in [
            "",
            "160000",
            "a\tb",
            "-----BEGIN-----\nx\n",
            &"a".repeat(4096),
        ] {
            assert!(env_value_ok(v));
        }
        assert!(!env_value_ok("a\0b"));
        assert!(!env_value_ok(&"a".repeat(ENV_VALUE_MAX + 1)));
    }

    #[test]
    fn env_object_is_all_or_nothing_and_sorted() {
        let e = parse_env(&json!({"my_name": "1", "API_TIMEOUT_MS": "600000"})).unwrap();
        assert_eq!(e[0], ("API_TIMEOUT_MS".into(), "600000".into()));
        assert_eq!(e[1], ("my_name".into(), "1".into()));
        assert_eq!(parse_env(&e.to_json()), Some(e));
        assert_eq!(parse_env(&json!({})), Some(ExtraEnv::default()));
        for bad in [json!({"A": "1", "": "2"}), json!({"A": 1}), json!(["A"])] {
            assert_eq!(parse_env(&bad), None, "{bad}");
        }
        // 개수로는 막지 않는다. 합계만 본다.
        let many: serde_json::Map<_, _> = (0..200).map(|i| (format!("N{i}"), json!("v"))).collect();
        assert_eq!(parse_env(&many.into()).map(|e| e.len()), Some(200));
        let big = "a".repeat(ENV_VALUE_MAX);
        assert_eq!(
            parse_env(&json!({"A": big, "B": big, "C": big, "D": big})),
            None
        );
    }

    #[test]
    fn debug_shows_names_only() {
        let e = parse_env(&json!({"MY_CUSTOM_KEY": "hidden-value"})).unwrap();
        assert_eq!(format!("{e:?}"), r#"["MY_CUSTOM_KEY"]"#);
        assert!(!e.overrides_connection());
        assert!(
            parse_env(&json!({"ANTHROPIC_BASE_URL": "x"}))
                .unwrap()
                .overrides_connection()
        );
    }

    #[test]
    fn model_is_one_word() {
        assert!(model_ok("vendor/model-2.7"));
        assert!(!model_ok(""));
        assert!(!model_ok("a b"));
        assert!(!model_ok(&"m".repeat(MODEL_MAX + 1)));
    }
}
