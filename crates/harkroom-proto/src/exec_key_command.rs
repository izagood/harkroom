//! API 키 연결의 claude 명령 규칙 — 서버(저장·내줄 때)·오퍼레이터(넘길 때)·러너(띄우기 직전)가 같은 판정을 쓴다.
//!
//! - 고칠 수 있는 것은 권한 모드와 추가 인자뿐이다. 환경변수는 추가 설정 env([`crate::exec_key_env`])가 맡는다.
//! - 고치지 않은 키(`None`)는 예전과 같은 명령으로 뜬다.
//! - 추가 인자는 **허용 목록**([`ARGS`])만 받는다. 세션·MCP·설정·거절 규칙은 harkroom 이 정하므로 잠긴다. 권한 검사를 건너뛰는
//!   모드는 어느 칸으로도 받지 않는다.
//! - 인자는 `--이름=값` 한 덩이로 고쳐 저장한다 — 뒤따르는 인자를 값으로 먹지 않는다.
//! - 오류에는 인자·env 의 이름만 싣고 값은 싣지 않는다.

use serde_json::{Value, json};

use crate::exec_key_env::ExtraEnv;

/// 추가 인자 개수 상한.
pub const ARGS_MAX: usize = 16;
/// 인자 값 하나의 상한(글자).
pub const ARG_VALUE_MAX: usize = 500;

/// 받는 추가 인자 — (이름, 값이 있어야 하나).
pub const ARGS: &[(&str, bool)] = &[
    ("--autocompact", true),
    ("--betas", true),
    ("--disable-slash-commands", false),
    ("--exclude-dynamic-system-prompt-sections", false),
    ("--fallback-model", true),
    ("--tools", true),
    ("--verbose", false),
];

/// harkroom 이 턴마다 정하는 인자 — 화면이 잠긴 칸으로 보이고, 넣으면 까닭을 따로 말한다.
pub const LOCKED_ARGS: &[&str] = &[
    "--session-id",
    "--resume",
    "--continue",
    "--fork-session",
    "--permission-mode",
    "--mcp-config",
    "--strict-mcp-config",
    "--settings",
    "--setting-sources",
    "--allowedTools",
    "--disallowedTools",
    "--append-system-prompt-file",
    "--model",
    "--effort",
    "--chrome",
    "--no-chrome",
];

/// [`LOCKED_ARGS`] 의 다른 표기.
const LOCKED_ALIASES: &[&str] = &["-r", "-c", "--allowed-tools", "--disallowed-tools"];

/// 하위 프로세스의 키 격리 스위치.
pub const ISOLATION_ENV: &str = "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB";
/// auto mode 의 안내 화면을 정하는 스위치.
pub const AUTO_SERVER_ENV: &str = "CLAUDE_CODE_AUTO_MODE_SERVER";
/// auto mode 가 명령을 판정할 때 쓰는 모델.
pub const AUTO_MODEL_ENV: &str = "CLAUDE_CODE_AUTO_MODE_MODEL";

/// auto 로 뜨는 턴에 얹는 env. 사람이 고르기 전에는 얹지 않는다.
pub const AUTO_ENV: &[(&str, &str)] = &[(ISOLATION_ENV, "0"), (AUTO_SERVER_ENV, "0")];

/// 받지 않는 까닭. 값은 싣지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// 칸의 꼴이 틀렸다.
    Shape,
    /// 고를 수 없는 권한 모드.
    Mode,
    /// 권한 검사를 건너뛰는 모드·인자·env.
    Bypass(String),
    /// harkroom 이 정하는 인자.
    ArgLocked(String),
    /// 허용 목록에 없는 인자.
    ArgUnknown(String),
    /// 값이 없거나, 값을 받지 않는데 있거나, 꼴이 틀렸거나, 같은 인자가 두 번이다.
    ArgValue(String),
    /// auto 인데 키 격리를 켜 두었다 — 수동으로 열린다.
    AutoIsolation,
    /// auto 인데 안내 화면을 켜 두었다 — 사람이 누를 때까지 턴이 선다.
    AutoServer,
    /// auto 인데 판정할 모델이 없다 — 명령이 막힌다.
    AutoModel,
}

impl CommandError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Shape => "command_invalid",
            Self::Mode => "command_mode_unsupported",
            Self::Bypass(_) => "command_bypass_refused",
            Self::ArgLocked(_) => "command_arg_locked",
            Self::ArgUnknown(_) => "command_arg_unknown",
            Self::ArgValue(_) => "command_arg_value",
            Self::AutoIsolation => "command_auto_isolation",
            Self::AutoServer => "command_auto_server",
            Self::AutoModel => "command_auto_model",
        }
    }

    /// 걸린 인자·env 의 이름.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Bypass(n) | Self::ArgLocked(n) | Self::ArgUnknown(n) | Self::ArgValue(n) => {
                Some(n)
            }
            Self::AutoIsolation => Some(ISOLATION_ENV),
            Self::AutoServer => Some(AUTO_SERVER_ENV),
            Self::AutoModel => Some(AUTO_MODEL_ENV),
            Self::Shape | Self::Mode => None,
        }
    }
}

/// 판정을 지난 명령. 둘 다 비면 고치지 않은 것과 같다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyCommand {
    /// 권한 모드를 auto 로 연다.
    pub auto: bool,
    /// `--이름` 또는 `--이름=값`.
    pub args: Vec<String>,
}

impl KeyCommand {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// `{permissionMode, args}`.
    pub fn to_json(&self) -> Value {
        json!({ "permissionMode": self.auto.then_some("auto"), "args": self.args })
    }
}

/// 낱말이 권한 검사를 건너뛰는 모드를 말하는가(대소문자·`-`·`_` 무시).
fn says_bypass(s: &str) -> bool {
    let s: String = s
        .chars()
        .filter(|c| !matches!(c, '-' | '_'))
        .collect::<String>()
        .to_ascii_lowercase();
    s.contains("bypasspermission") || s.contains("skippermission") || s.contains("dangerously")
}

/// 오류에 실을 이름 — 값(`=` 뒤)과 제어 문자를 떼고 짧게.
fn shown(arg: &str) -> String {
    arg.split('=')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}

fn value_ok(v: &str) -> bool {
    !v.is_empty()
        && !v.starts_with('-')
        && v.chars().count() <= ARG_VALUE_MAX
        && !v.chars().any(char::is_control)
}

/// 낱말 목록을 허용 목록으로 판정해 `--이름=값` 꼴로 고친다. 값은 `=` 뒤나 다음 낱말로 온다.
fn parse_args(words: &[&str]) -> Result<Vec<String>, CommandError> {
    if let Some(w) = words.iter().find(|w| says_bypass(w)) {
        return Err(CommandError::Bypass(if w.starts_with('-') {
            shown(w)
        } else {
            String::new()
        }));
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut it = words.iter().copied().peekable();
    while let Some(w) = it.next() {
        if !w.starts_with('-') {
            // 이름 없이 온 낱말은 값일 수 있다 — 되돌려 보이지 않는다.
            return Err(CommandError::ArgUnknown(String::new()));
        }
        let (name, inline) = match w.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (w, None),
        };
        if LOCKED_ARGS.contains(&name) || LOCKED_ALIASES.contains(&name) {
            return Err(CommandError::ArgLocked(name.to_owned()));
        }
        let Some((name, takes_value)) = ARGS.iter().copied().find(|(n, _)| *n == name) else {
            return Err(CommandError::ArgUnknown(shown(name)));
        };
        let bad = || CommandError::ArgValue(name.to_owned());
        if seen.contains(&name) || seen.len() == ARGS_MAX {
            return Err(bad());
        }
        seen.push(name);
        if !takes_value {
            if inline.is_some() {
                return Err(bad());
            }
            out.push(name.to_owned());
            continue;
        }
        let v = match inline {
            Some(v) => v,
            None => it.next().ok_or_else(bad)?,
        };
        if !value_ok(v) {
            return Err(bad());
        }
        out.push(format!("{name}={v}"));
    }
    Ok(out)
}

/// `null` 또는 `{permissionMode?, args?}` 를 판정한다. `null` 과 빈 칸은 기본값이다.
pub fn parse(v: &Value) -> Result<KeyCommand, CommandError> {
    let o = match v {
        Value::Null => return Ok(KeyCommand::default()),
        Value::Object(o) => o,
        _ => return Err(CommandError::Shape),
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "permissionMode" | "args"))
    {
        return Err(CommandError::Shape);
    }
    let auto = match o.get("permissionMode") {
        None | Some(Value::Null) => false,
        Some(Value::String(m)) if m == "auto" => true,
        Some(Value::String(m)) if says_bypass(m) => {
            return Err(CommandError::Bypass("--permission-mode".into()));
        }
        Some(Value::String(_)) => return Err(CommandError::Mode),
        Some(_) => return Err(CommandError::Shape),
    };
    let args = match o.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => {
            let words: Vec<&str> = a
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()
                .ok_or(CommandError::Shape)?;
            parse_args(&words)?
        }
        Some(_) => return Err(CommandError::Shape),
    };
    Ok(KeyCommand { auto, args })
}

/// 저장된 글(없으면 기본값)을 다시 판정한다.
pub fn read(text: Option<&str>) -> Result<KeyCommand, CommandError> {
    match text {
        None => Ok(KeyCommand::default()),
        Some(t) => parse(&serde_json::from_str(t).map_err(|_| CommandError::Shape)?),
    }
}

/// 권한 검사·설정의 경계를 바꾸는 env 이름인가 — 추가 설정으로 받지 않는다.
pub fn env_name_refused(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    const PARTS: &[&str] = &[
        "PERMISSION",
        "BYPASS",
        "DANGEROUS",
        "MANAGED_SETTINGS",
        "SERVE_SETTINGS",
        "REMOTE_SETTINGS",
        "SAFE_MODE",
        "MCP_CONFIG",
        "PLUGIN_DIR",
        "PLUGIN_SEED_DIR",
    ];
    matches!(n.as_str(), "BUN_OPTIONS" | "CLAUDE_CODE_SIMPLE")
        || n.starts_with("CLAUDE_") && PARTS.iter().any(|p| n.contains(p))
}

/// 추가 env 에 받지 않는 이름이 있으면 그 이름을 댄다.
pub fn check_env(env: &ExtraEnv) -> Result<(), CommandError> {
    match env.iter().find(|(k, _)| env_name_refused(k)) {
        Some((k, _)) => Err(CommandError::Bypass(shown(k))),
        None => Ok(()),
    }
}

/// 켜진 스위치로 읽히는 값인가.
pub fn is_on(v: &str) -> bool {
    !is_off(v)
}

fn is_off(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// 명령과 추가 env 를 함께 본다. `has_model` 은 추가 env 밖에서 판정 모델이 정해지는가.
pub fn check(cmd: &KeyCommand, env: &ExtraEnv, has_model: bool) -> Result<(), CommandError> {
    check_env(env)?;
    if !cmd.auto {
        return Ok(());
    }
    let get = |n: &str| env.iter().find_map(|(k, v)| (k == n).then_some(v.as_str()));
    if get(ISOLATION_ENV).is_some_and(|v| !is_off(v)) {
        return Err(CommandError::AutoIsolation);
    }
    if get(AUTO_SERVER_ENV).is_some_and(|v| !is_off(v)) {
        return Err(CommandError::AutoServer);
    }
    // 추가 env 에 적은 값이 모델 칸을 이긴다 — 비워 적었으면 모델이 없는 것이다.
    if !get(AUTO_MODEL_ENV).map_or(has_model, |v| !v.trim().is_empty()) {
        return Err(CommandError::AutoModel);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_key_env::parse_env;

    fn code(v: Value) -> &'static str {
        parse(&v).unwrap_err().code()
    }

    #[test]
    fn null_and_empty_are_the_default() {
        for v in [
            json!(null),
            json!({}),
            json!({"permissionMode": null, "args": []}),
        ] {
            assert!(parse(&v).unwrap().is_default(), "{v}");
        }
        assert!(read(None).unwrap().is_default());
        assert_eq!(read(Some("{")), Err(CommandError::Shape));
    }

    #[test]
    fn values_join_their_flag_and_survive_a_second_reading() {
        let c = parse(&json!({"permissionMode": "auto",
            "args": ["--verbose", "--fallback-model", "vendor/m", "--tools=Read,Bash"]}))
        .unwrap();
        assert!(c.auto);
        assert_eq!(
            c.args,
            [
                "--verbose",
                "--fallback-model=vendor/m",
                "--tools=Read,Bash"
            ]
        );
        assert_eq!(read(Some(&c.to_json().to_string())), Ok(c));
    }

    #[test]
    fn skipping_permission_checks_is_refused_in_every_field() {
        for v in [
            json!({"permissionMode": "bypassPermissions"}),
            json!({"permissionMode": "BYPASS_PERMISSIONS"}),
            json!({"args": ["--dangerously-skip-permissions"]}),
            json!({"args": ["--allow-dangerously-skip-permissions"]}),
            json!({"args": ["--permission-mode", "bypassPermissions"]}),
            json!({"args": ["--permission-mode=bypassPermissions"]}),
            json!({"args": ["--settings={\"permissions\":{\"defaultMode\":\"bypassPermissions\"}}"]}),
            json!({"args": ["--agents", "{\"a\":{\"permissionMode\":\"bypassPermissions\"}}"]}),
            json!({"args": ["--fallback-model", "--dangerously-skip-permissions"]}),
        ] {
            assert_eq!(code(v.clone()), "command_bypass_refused", "{v}");
        }
        for n in [
            "CLAUDE_CODE_PERMISSION_MODE",
            "claude_code_permission_mode",
            "CLAUDE_CODE_MANAGED_SETTINGS_PATH",
            "CLAUDE_CODE_REMOTE_SETTINGS_PATH",
            "CLAUDE_CODE_SIMPLE",
            "BUN_OPTIONS",
        ] {
            let e = check_env(&parse_env(&json!({ n: "1" })).unwrap()).unwrap_err();
            assert_eq!((e.code(), e.name()), ("command_bypass_refused", Some(n)));
        }
        for n in crate::exec_key_env::CLAUDE_CODE_MODEL_ENVS
            .iter()
            .chain(crate::exec_key_env::CONNECTION_ENVS)
            .chain(&[ISOLATION_ENV, AUTO_SERVER_ENV, "MY_PERMISSION"])
        {
            assert!(!env_name_refused(n), "{n}");
        }
    }

    #[test]
    fn locked_unknown_and_malformed_args_are_told_apart() {
        for a in LOCKED_ARGS.iter().chain(LOCKED_ALIASES) {
            assert_eq!(code(json!({ "args": [a] })), "command_arg_locked", "{a}");
        }
        for a in ["--agents", "--plugin-dir", "--add-dir", "-p", "--", "word"] {
            assert_eq!(code(json!({ "args": [a] })), "command_arg_unknown", "{a}");
        }
        for a in [
            json!(["--tools"]),
            json!(["--tools="]),
            json!(["--tools", "--verbose"]),
            json!(["--verbose=1"]),
            json!(["--verbose", "--verbose"]),
            json!(["--betas", "a\nb"]),
        ] {
            assert_eq!(code(json!({ "args": a })), "command_arg_value", "{a}");
        }
        for m in ["plan", "default", "acceptEdits"] {
            assert_eq!(
                code(json!({ "permissionMode": m })),
                "command_mode_unsupported"
            );
        }
        for v in [json!("auto"), json!({"args": "x"}), json!({"env": {}})] {
            assert_eq!(code(v), "command_invalid");
        }
    }

    #[test]
    fn errors_never_carry_values() {
        for a in [
            json!(["--unknown=hidden-value"]),
            json!(["hidden-value"]),
            json!(["--tools=-hidden-value"]),
        ] {
            let e = parse(&json!({ "args": a })).unwrap_err();
            assert!(!format!("{e:?}").contains("hidden-value"), "{e:?}");
        }
    }

    #[test]
    fn auto_needs_isolation_off_no_notice_and_a_model() {
        let auto = KeyCommand {
            auto: true,
            args: vec![],
        };
        let see = |env: Value, model| {
            check(&auto, &parse_env(&env).unwrap(), model).map_err(|e| e.code())
        };
        assert_eq!(see(json!({}), true), Ok(()));
        assert_eq!(see(json!({}), false), Err("command_auto_model"));
        assert_eq!(see(json!({ AUTO_MODEL_ENV: "m" }), false), Ok(()));
        assert_eq!(
            see(json!({ AUTO_MODEL_ENV: "" }), true),
            Err("command_auto_model")
        );
        assert_eq!(
            see(json!({ ISOLATION_ENV: "1" }), true),
            Err("command_auto_isolation")
        );
        assert_eq!(
            see(json!({ AUTO_SERVER_ENV: "1" }), true),
            Err("command_auto_server")
        );
        assert_eq!(
            see(json!({ ISOLATION_ENV: "0", AUTO_SERVER_ENV: "0" }), true),
            Ok(())
        );
        // 고치지 않은 키는 조건을 보지 않는다.
        let env = parse_env(&json!({ ISOLATION_ENV: "1" })).unwrap();
        assert_eq!(check(&KeyCommand::default(), &env, false), Ok(()));
    }
}
