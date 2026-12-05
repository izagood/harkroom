//! 턴 조립에 쓰는 파일·추가 MCP·codex lane 조각(`turn.ts` 의 `readMcpServers`·`readExtraMcpServers`·`codexBearerEnv`·
//! `codexMcpFlags`·`writeSystemPromptFile`·`writePromptFile`, `providerLane.ts` 의 `codexLaneArgs`) — s8 B3d-4.
//!
//! 오류 Display 에는 경로·파일 내용·토큰을 싣지 않는다(security B3d 낮음 「오류 Display 경로」) — 경로는 `local_detail` 로만 꺼낸다.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::opencode_home::LANE_REPLY_INSTRUCTIONS;
use crate::turn_env::RUNNER_TURN_KEY_BRIDGE_ENV;

/// 정본 `CODEX_LANE_KEY_ENV`.
pub const CODEX_LANE_KEY_ENV: &str = "HARKROOM_LANE_API_KEY";
/// 정본 `CODEX_LANE_BASE_URL_ENV`.
pub const CODEX_LANE_BASE_URL_ENV: &str = "HARKROOM_LANE_BASE_URL";
/// 정본 `CODEX_LANE_PROVIDER`.
pub const CODEX_LANE_PROVIDER: &str = "harkroom-lane";

/// 정본 `McpServerEntry`. 판정은 정본과 같이 `url` 칸의 유무다(`'url' in entry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerEntry {
    Stdio {
        command: String,
        args: Vec<String>,
        /// `None` = 칸 없음(정본은 `env` 칸이 있을 때만 `-c …env=` 를 붙인다 — 빈 표도 붙인다).
        env: Option<Vec<(String, String)>>,
    },
    Http {
        sse: bool,
        url: String,
        headers: Vec<(String, String)>,
    },
}

/// 읽기·쓰기 거절. Display 에 경로·내용을 싣지 않는다.
#[derive(Debug)]
pub enum TurnFileError {
    /// `HARKROOM_MCP_CONFIG` 를 읽거나 해석할 수 없다.
    McpConfigUnreadable {
        path: PathBuf,
        detail: String,
    },
    /// 항목 모양이 정본 `McpServerEntry` 가 아니다(그 이름만 싣는다).
    McpEntryInvalid {
        name: String,
    },
    /// 상태 디렉터리가 도는 중에 사라졌다(정본 `상태디렉터리사라짐`).
    StateDirGone {
        dir: PathBuf,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl TurnFileError {
    /// 로컬 로그 전용 — 경로·원인 문구. 채팅·서버로 보내지 않는다.
    pub fn local_detail(&self) -> String {
        match self {
            Self::McpConfigUnreadable { path, detail } => format!("{}: {detail}", path.display()),
            Self::McpEntryInvalid { name } => name.clone(),
            Self::StateDirGone { dir } => dir.display().to_string(),
            Self::Io { path, source } => format!("{}: {source}", path.display()),
        }
    }
}

impl fmt::Display for TurnFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::McpConfigUnreadable { .. } => f.write_str(
                "HARKROOM_MCP_CONFIG 를 읽을 수 없다 — 오퍼레이터가 spawn 전에 쓰는 파일이다",
            ),
            Self::McpEntryInvalid { .. } => f.write_str(
                "HARKROOM_MCP_CONFIG 의 MCP 항목이 틀렸다 — 이름은 소문자·숫자·`-` 1~64자, command 또는 url 은 문자열이어야 한다",
            ),
            Self::StateDirGone { .. } => f.write_str(
                "상태 디렉터리가 사라졌다. 러너는 뜰 때 이 경로를 한 번 정하고 사는 동안 그대로 쓴다 — 도는 중에 그 디렉터리를 옮기면 없는 경로를 계속 붙잡는다. 앱을 재시작하면 새 경로로 다시 잡는다.",
            ),
            Self::Io { source, .. } => write!(f, "턴 파일을 쓸 수 없다({:?})", source.kind()),
        }
    }
}

impl std::error::Error for TurnFileError {}

fn read_table(path: &Path) -> Result<Map<String, Value>, TurnFileError> {
    let unreadable = |detail: String| TurnFileError::McpConfigUnreadable {
        path: path.to_path_buf(),
        detail,
    };
    let text = fs::read_to_string(path).map_err(|e| unreadable(e.to_string()))?;
    let parsed: Value = serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?;
    // 정본: `parsed.mcpServers ?? {}`. 최상위가 객체가 아니면 TS 는 undefined → {} 로 간다.
    match parsed.get("mcpServers") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err(unreadable("mcpServers 가 객체가 아니다".into())),
    }
}

/// 정본 `readMcpServers` — 표를 **통째로**(harkroom·avcs 포함). opencode 가 제 설정으로 번역한다.
pub fn read_mcp_servers(path: &Path) -> Result<Map<String, Value>, TurnFileError> {
    read_table(path)
}

fn string_map(
    v: Option<&Value>,
    name: &str,
) -> Result<Option<Vec<(String, String)>>, TurnFileError> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) => Ok((k.clone(), s.clone())),
                _ => Err(TurnFileError::McpEntryInvalid { name: name.into() }),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(TurnFileError::McpEntryInvalid { name: name.into() }),
    }
}

/// 값 하나를 `McpServerEntry` 로. 정본은 타입 단언만 하고 거르지 않지만, Rust 는 argv 에 넣기 전에 문자열임을 확인한다.
pub fn parse_entry(name: &str, v: &Value) -> Result<McpServerEntry, TurnFileError> {
    let bad = || TurnFileError::McpEntryInvalid { name: name.into() };
    let obj = v.as_object().ok_or_else(bad)?;
    if let Some(url) = obj.get("url") {
        let url = url.as_str().ok_or_else(bad)?.to_owned();
        let sse = obj.get("type").and_then(Value::as_str) == Some("sse");
        let headers = string_map(obj.get("headers"), name)?.unwrap_or_default();
        return Ok(McpServerEntry::Http { sse, url, headers });
    }
    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(bad)?
        .to_owned();
    let args = match obj.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or_else(bad))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(bad()),
    };
    let env = string_map(obj.get("env"), name)?;
    Ok(McpServerEntry::Stdio { command, args, env })
}

/// MCP 이름 문법 `^[a-z0-9-]{1,64}$`. 이름은 codex `-c mcp_servers.<이름>.*` TOML 키에 그대로 들어가므로,
/// `.`·`=`·따옴표가 섞이면 다른 설정 키를 가리킬 수 있다(security B3d-4a 낮음 1).
pub fn is_valid_mcp_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 정본 `readExtraMcpServers` — harkroom·avcs(프리셋이 굽는다)를 뺀 추가 항목. 파일 순서를 지킨다.
/// 정본과 달리 이름 문법(`is_valid_mcp_name`)에 어긋나는 항목은 그 이름으로 거절한다.
pub fn read_extra_mcp_servers(path: &Path) -> Result<Vec<(String, McpServerEntry)>, TurnFileError> {
    let table = read_table(path)?;
    table
        .iter()
        .filter(|(name, _)| name.as_str() != "harkroom" && name.as_str() != "avcs")
        .map(|(name, v)| {
            if !is_valid_mcp_name(name) {
                return Err(TurnFileError::McpEntryInvalid { name: name.clone() });
            }
            Ok((name.clone(), parse_entry(name, v)?))
        })
        .collect()
}

/// codex 프리셋이 avcs 를 실을지 — 오퍼레이터가 쓴 설정 파일에 `avcs` 항목이 있는가.
/// 오퍼레이터는 그 기기 PATH 에 avcs 가 없으면 파일에서 avcs 를 뺀다. codex 는 그 파일을 못 받아 프리셋이 argv 로
/// 굽는데, 파일을 안 보고 늘 실으면 avcs 없는 기기에서 턴마다 없는 명령을 띄운다.
/// 파일을 못 읽으면 `true`(전과 같이 싣는다) — 읽지 못한 까닭은 추가 MCP 읽기가 따로 로그에 남긴다.
pub fn codex_preset_avcs(path: &Path) -> bool {
    read_table(path).map_or(true, |t| t.contains_key("avcs"))
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).expect("문자열 직렬화는 실패하지 않는다")
}

/// 정본 `tomlInlineTable` — `{ "K" = "v" }`(JSON 의 `{"K":"v"}` 는 TOML 인라인 표가 아니다).
fn toml_inline_table(record: &[(String, String)]) -> String {
    let body: Vec<String> = record
        .iter()
        .map(|(k, v)| format!("{} = {}", json_str(k), json_str(v)))
        .collect();
    format!("{{ {} }}", body.join(", "))
}

/// JS 정규식 `\s`(u 플래그 없음).
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JS 정규식 `.` 이 못 넘는 줄 끝.
fn js_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// 정본 `/^Bearer\s+(.+)$/i.exec(v)?.[1]` — `\s+` 는 욕심껏, `(.+)` 는 줄 끝 없이 하나 이상.
fn bearer_of(v: &str) -> Option<&str> {
    let head = v.get(..6)?;
    if !head.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let tail = &v[6..];
    // 가장 긴 공백 앞부분(하나 이상) 뒤에 줄 끝 없는 나머지(하나 이상)가 오는 자리를 뒤에서부터 찾는다.
    let bounds: Vec<usize> = tail.char_indices().map(|(i, _)| i).skip(1).collect();
    for &i in bounds.iter().rev() {
        let (w, r) = tail.split_at(i);
        if w.chars().all(js_space) && !r.chars().any(js_line_end) {
            return Some(r);
        }
    }
    None
}

/// 정본 `splitBearer` — `Authorization: Bearer <t>` 를 떼어 낸다(헤더 이름 대소문자 무시). 같은 이름이 여럿이면 뒤의 것이 이긴다.
fn split_bearer(headers: &[(String, String)]) -> (Option<String>, Vec<(String, String)>) {
    let mut bearer = None;
    let mut rest = Vec::new();
    for (k, v) in headers {
        let m = if k.to_lowercase() == "authorization" {
            bearer_of(v)
        } else {
            None
        };
        match m {
            Some(t) => bearer = Some(t.to_owned()),
            None => rest.push((k.clone(), v.clone())),
        }
    }
    (bearer, rest)
}

/// 정본 `codexBearerEnvName`. MCP 이름 문법은 `[a-z0-9-]` 다.
pub fn codex_bearer_env_name(name: &str) -> String {
    let up: String = name
        .to_uppercase()
        .chars()
        .map(|c| {
            if c.is_ascii_uppercase() || c.is_ascii_digit() {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("HARKROOM_MCP_BEARER_{up}")
}

/// 추가 MCP 의 나머지 HTTP 헤더 값을 실을 env 이름(서버 이름 + 헤더 순번 — 서버끼리 겹치지 않는다).
pub fn codex_header_env_name(name: &str, index: usize) -> String {
    let base = codex_bearer_env_name(name);
    let up = base.trim_start_matches("HARKROOM_MCP_BEARER_");
    format!("HARKROOM_MCP_HDR_{up}_{index}")
}

/// codex 셸 env 에서 걸러 낼 패턴 — 추가 MCP 의 bearer·헤더 값(`HARKROOM_MCP_BEARER_*`·`HARKROOM_MCP_HDR_*`)과
/// 그 밖의 `HARKROOM_MCP_*` 설정. MCP 서버는 `bearer_token_env_var`·`env_http_headers` 로 codex 자신의 env 에서 읽으므로
/// 셸 거르기와 무관하다.
pub const CODEX_MCP_SHELL_EXCLUDE: &str = "HARKROOM_MCP_*";

/// stdio MCP `env` 에서 codex 자식 env 로 옮기지 **않는** 이름(security #1945 낮음 2 의 조건 ①) — codex·셸·러너가 쓰는 자리라
/// 옮기면 codex 자신의 env 를 덮는다. 대소문자를 가리지 않고 본다.
pub fn is_reserved_mcp_env(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    ["PATH", "HOME", "USER", "SHELL", "TMPDIR", "NODE_OPTIONS"].contains(&up.as_str())
        || ["LD_", "DYLD_", "CODEX_", "OPENAI_", "HARKROOM_", "RUST_"]
            .iter()
            .any(|p| up.starts_with(p))
}

/// env 이름 문법 — `[A-Za-z_][A-Za-z0-9_]*`. 어긋나면 옮기지 않는다(codex `env_vars` 는 이름 그대로 읽는다).
fn is_env_name(name: &str) -> bool {
    let mut cs = name.chars();
    matches!(cs.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && cs.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// 추가 stdio MCP 의 `env` 값을 argv 대신 codex 자식 env 로 옮기는 계획(security #1945 낮음 2, 조건 넷).
/// codex `mcp_servers.<n>.env_vars` 는 **같은 이름**을 codex 자신의 env 에서 읽어 넘기므로 서버 사이·codex 사이 이름 충돌을
/// 여기서 한 번에 판정한다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexMcpEnvPlan {
    /// 옮길 이름 → 값(codex 자식 env 에 얹는다).
    pub moved: std::collections::BTreeMap<String, String>,
    /// argv(`env` 인라인 표)에 남는 값이 있는 서버 이름 — 로컬 로그에 이름만 남긴다(조건 ④).
    pub argv_servers: Vec<String>,
}

impl CodexMcpEnvPlan {
    /// 셸 `exclude` 에 이름 그대로 더할 것(조건 ③).
    pub fn moved_names(&self) -> Vec<String> {
        self.moved.keys().cloned().collect()
    }
    fn is_moved(&self, k: &str, v: &str) -> bool {
        self.moved.get(k).is_some_and(|m| m == v)
    }
}

/// 조건 ①(예약 이름) · 문법 · ②(서버끼리 같은 이름에 다른 값이면 둘 다 argv)를 따라 옮길 이름을 고른다.
/// `base` 는 codex 가 받을 자식 env(`child_env` 결과)다 — 거기에 **같은 이름·다른 값**이 이미 있으면(예: 사람의 `GH_TOKEN`)
/// 옮기면 codex 자신과 다른 MCP 가 바뀐 값을 보게 되므로 옮기지 않고 argv 에 남긴다(security #1952 낮음 1). 같은 값이면 옮겨도 그대로다.
pub fn plan_codex_mcp_env(
    servers: &[(String, McpServerEntry)],
    base: &std::collections::BTreeMap<String, String>,
) -> CodexMcpEnvPlan {
    let mut values: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for (_, entry) in servers {
        if let McpServerEntry::Stdio { env: Some(env), .. } = entry {
            for (k, v) in env {
                values.entry(k.as_str()).or_default().push(v.as_str());
            }
        }
    }
    let mut plan = CodexMcpEnvPlan::default();
    for (k, vs) in &values {
        let same = vs.windows(2).all(|w| w[0] == w[1]);
        let clashes_base = base.get(*k).is_some_and(|b| b != vs[0]);
        if same && !clashes_base && is_env_name(k) && !is_reserved_mcp_env(k) {
            plan.moved.insert((*k).to_owned(), vs[0].to_owned());
        }
    }
    for (name, entry) in servers {
        if let McpServerEntry::Stdio { env: Some(env), .. } = entry
            && env.iter().any(|(k, v)| !plan.is_moved(k, v))
        {
            plan.argv_servers.push(name.clone());
        }
    }
    plan
}

/// codex 자식 env 에 얹을 추가 MCP 의 비밀 값 — bearer 토큰과 나머지 HTTP 헤더 값(argv 에는 env 이름만).
/// 정본 `codexBearerEnv` 는 bearer 만 옮겼다 — 나머지 헤더 값도 argv(`ps` 로 보인다)에서 뺀다(security #1945 낮음 2).
/// `base` 는 [`plan_codex_mcp_env`] 와 같다.
pub fn codex_mcp_env(
    servers: &[(String, McpServerEntry)],
    base: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, entry) in servers {
        if let McpServerEntry::Http { headers, .. } = entry {
            let (bearer, rest) = split_bearer(headers);
            if let Some(b) = bearer {
                out.push((codex_bearer_env_name(name), b));
            }
            for (i, (_, v)) in rest.into_iter().enumerate() {
                out.push((codex_header_env_name(name, i), v));
            }
        }
    }
    // stdio `env` 중 옮긴 값(이름 그대로 — codex `env_vars` 가 그 이름을 읽는다).
    out.extend(plan_codex_mcp_env(servers, base).moved);
    out
}

/// 정본 `codexMcpFlags` — `-c mcp_servers.<name>.*`. transport 를 늘 적는다. Bearer 토큰·나머지 헤더 값은 argv 에 굽지 않는다.
pub fn codex_mcp_flags(name: &str, entry: &McpServerEntry, plan: &CodexMcpEnvPlan) -> Vec<String> {
    let key = format!("mcp_servers.{name}");
    let mut out = Vec::new();
    let mut c = |v: String| {
        out.push("-c".to_owned());
        out.push(v);
    };
    match entry {
        McpServerEntry::Http { sse, url, headers } => {
            let (bearer, rest) = split_bearer(headers);
            c(format!(
                "{key}.transport={}",
                json_str(if *sse { "sse" } else { "streamable_http" })
            ));
            c(format!("{key}.url={}", json_str(url)));
            if !rest.is_empty() {
                // 값은 env 로(argv 에는 헤더 이름 → env 이름만).
                let names: Vec<(String, String)> = rest
                    .iter()
                    .enumerate()
                    .map(|(i, (k, _))| (k.clone(), codex_header_env_name(name, i)))
                    .collect();
                c(format!(
                    "{key}.env_http_headers={}",
                    toml_inline_table(&names)
                ));
            }
            if bearer.is_some() {
                c(format!(
                    "{key}.bearer_token_env_var={}",
                    json_str(&codex_bearer_env_name(name))
                ));
            }
        }
        McpServerEntry::Stdio { command, args, env } => {
            c(format!("{key}.transport=\"stdio\""));
            c(format!("{key}.command={}", json_str(command)));
            c(format!(
                "{key}.args={}",
                serde_json::to_string(args).expect("문자열 배열 직렬화는 실패하지 않는다")
            ));
            if let Some(env) = env {
                // 옮긴 이름은 `env_vars`(이름만), 남는 것만 `env` 인라인 표(값이 argv 에 보인다 — 조건 ①②의 예외).
                let (moved, kept): (Vec<_>, Vec<_>) =
                    env.iter().cloned().partition(|(k, v)| plan.is_moved(k, v));
                if !moved.is_empty() {
                    let names: Vec<&str> = moved.iter().map(|(k, _)| k.as_str()).collect();
                    c(format!(
                        "{key}.env_vars={}",
                        serde_json::to_string(&names)
                            .expect("문자열 배열 직렬화는 실패하지 않는다")
                    ));
                }
                if !kept.is_empty() {
                    c(format!("{key}.env={}", toml_inline_table(&kept)));
                }
            }
        }
    }
    out
}

/// 정본 `codexLaneArgs` — codex API 키 연결 턴의 `-c` 덮어쓰기(키는 env 이름만, 셸 env 걷기, 업데이트 확인 끔).
/// `extra_exclude` 는 추가 MCP 에서 옮긴 stdio env 이름이다 — 이 `-c` 가 앞의 `exclude` 를 덮으므로 여기에도 넣는다.
pub fn codex_lane_args(base_url: &str, extra_exclude: &[String]) -> Vec<String> {
    let p = format!("model_providers.{CODEX_LANE_PROVIDER}");
    let mut names: Vec<&str> = vec![
        CODEX_LANE_KEY_ENV,
        CODEX_LANE_BASE_URL_ENV,
        RUNNER_TURN_KEY_BRIDGE_ENV,
        CODEX_MCP_SHELL_EXCLUDE,
    ];
    names.extend(extra_exclude.iter().map(String::as_str));
    let exclude = serde_json::to_string(&names).expect("문자열 배열 직렬화는 실패하지 않는다");
    let flags = [
        format!("model_provider={}", json_str(CODEX_LANE_PROVIDER)),
        format!("{p}.name={}", json_str(CODEX_LANE_PROVIDER)),
        format!("{p}.base_url={}", json_str(&format!("{base_url}/v1"))),
        format!("{p}.env_key={}", json_str(CODEX_LANE_KEY_ENV)),
        format!("{p}.wire_api=\"responses\""),
        "check_for_update_on_startup=false".to_owned(),
        format!(
            "developer_instructions={}",
            json_str(LANE_REPLY_INSTRUCTIONS)
        ),
        "features.shell_snapshot=false".to_owned(),
        "allow_login_shell=false".to_owned(),
        "features.unified_exec_tty=false".to_owned(),
        "shell_environment_policy.ignore_default_excludes=false".to_owned(),
        format!("shell_environment_policy.exclude={exclude}"),
    ];
    flags
        .into_iter()
        .flat_map(|f| ["-c".to_owned(), f])
        .collect()
}

/// 0600 임시 파일(`create_new`·`O_NOFOLLOW`) → rename(security B3d-4a 낮음 3). 그 자리에 링크가 있어도 링크를 따라가
/// 대상을 덮지 않고 링크째 바뀐다. 결과 파일은 늘 새로 만든 0600 이다(정본의 chmod 다시 걸기와 같은 끝 상태).
pub(crate) fn write_private(path: &Path, body: &str) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = path.with_file_name(tmp_name);
    let res = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// 스레드별 지시문 파일 자리(상태 폴더 아래, 0700).
pub const SYSTEM_PROMPT_DIR: &str = "system-prompts";
/// 옛 자리(에이전트당 한 파일) — 기동 때 쓸어 낸다.
const LEGACY_SYSTEM_PROMPT_FILE: &str = "system-prompt.txt";

/// 그 스레드의 지시문 파일 경로 — 스레드 열쇠 sha256 앞 16자(열쇠 원문은 이름에 넣지 않는다). 같은 에이전트가 두 스레드에서 동시에
/// 돌아도 서로의 지시문을 덮지 않는다(스레드 사이 지시문 섞임 방지).
pub fn system_prompt_path(dir: &Path, thread_key: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(thread_key.as_bytes());
    let name: String = d.iter().take(8).map(|b| format!("{b:02x}")).collect();
    dir.join(SYSTEM_PROMPT_DIR).join(format!("{name}.txt"))
}

/// 정본 `writeSystemPromptFile` — 매 턴 최신 지시문을 **그 스레드의** 파일에(0600). 상태 폴더가 사라졌으면 다시 만들지 않고 말한다
/// (스레드별 하위 폴더는 상태 폴더가 있을 때만 0700 으로 만든다).
pub fn write_system_prompt_file(
    dir: &Path,
    thread_key: &str,
    system_prompt: &str,
) -> Result<PathBuf, TurnFileError> {
    if !dir.is_dir() {
        return Err(TurnFileError::StateDirGone {
            dir: dir.to_path_buf(),
        });
    }
    let sub = dir.join(SYSTEM_PROMPT_DIR);
    if let Err(source) = fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&sub)
    {
        return Err(TurnFileError::Io { path: sub, source });
    }
    let path = system_prompt_path(dir, thread_key);
    match write_private(&path, system_prompt) {
        Ok(()) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(TurnFileError::StateDirGone {
            dir: dir.to_path_buf(),
        }),
        Err(source) => Err(TurnFileError::Io { path, source }),
    }
}

/// 턴(멘션)이 끝나면 그 스레드의 지시문 파일을 지운다. 없으면 아무 일도 없다.
pub fn remove_system_prompt_file(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        eprintln!("[turnFiles] 지시문 파일을 지우지 못했다({:?})", e.kind());
    }
}

/// 기동 때 — 지난 프로세스가 비정상 종료해 남긴 지시문 파일(스레드별 폴더 안의 것과 옛 에이전트당 한 파일)을 쓸어 낸다.
/// 지운 수를 돌려준다. 폴더 안의 링크·하위 폴더는 따라가지 않는다(파일만 지운다).
pub fn sweep_system_prompt_files(dir: &Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(dir.join(SYSTEM_PROMPT_DIR)) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink())
                && fs::remove_file(e.path()).is_ok()
            {
                n += 1;
            }
        }
    }
    if fs::symlink_metadata(dir.join(LEGACY_SYSTEM_PROMPT_FILE)).is_ok()
        && fs::remove_file(dir.join(LEGACY_SYSTEM_PROMPT_FILE)).is_ok()
    {
        n += 1;
    }
    n
}

/// 정본 `writePromptFile` — stdin 리다이렉션용 `stdin-prompt.txt`(0600, #92).
pub fn write_prompt_file(dir: &Path, prompt: &str) -> Result<PathBuf, TurnFileError> {
    let path = dir.join("stdin-prompt.txt");
    write_private(&path, prompt).map_err(|source| TurnFileError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

#[cfg(test)]
#[path = "turn_files_tests.rs"]
mod tests;
