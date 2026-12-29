//! 하네스 MCP 설정(s21c-1b) — 옮겨 온 원본은 옛 Node 오퍼레이터(P3 에서 지움)의 `src/mcpConfig.ts` 의 `buildMcpConfig`·`readLocalMcpDefinitions`·
//! `writeAgentMcpConfig` 다. 러너는 완성된 파일의 경로(`HARKROOM_MCP_CONFIG`)만 받는다.
//!
//! 정의를 찾는 순서: `<root>/operator/mcp-servers.json`(오퍼레이터 표) → claude `~/.claude.json` 의 `mcpServers`. 앞이 이긴다.
//! 이름이 이 머신에 없으면 그것만 빼고 `missing` 으로 돌려준다 — 에이전트는 뜨고, 빠진 이름은 로그와 `runner.started.missingMcp` 로
//! 서버에 알려 사람이 본다(조용히 도구 없이 뜨지 않게).
//!
//! **TS 와 다른 점**: 쓰는 폴더가 심링크면 거절하고, 파일은 임시 파일(0600) → rename 으로 쓴다(TS 는 `writeFile` 덮어쓰기).
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 늘 들어가고 정의로 덮어쓸 수 없는 둘(TS `RESERVED_MCP_NAMES`).
pub use crate::local_mcp::RESERVED_MCP_SERVER_NAMES;

/// TS `buildMcpConfig` 의 결과.
#[derive(Clone, PartialEq)]
pub struct BuiltMcpConfig {
    pub mcp_servers: Map<String, Value>,
    pub missing: Vec<String>,
    pub needs_auth: Vec<String>,
}

/// `mcp_servers` 에는 원격 서버의 `Authorization: Bearer <토큰>` 이 구워져 있다 — 이름만 낸다(#1887·#1888 과 같은 가림).
impl std::fmt::Debug for BuiltMcpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltMcpConfig")
            .field("mcp_servers", &self.mcp_servers.keys().collect::<Vec<_>>())
            .field("missing", &self.missing)
            .field("needs_auth", &self.needs_auth)
            .finish()
    }
}

/// TS `buildMcpConfig`. `tokens` 는 오퍼레이터가 든 OAuth 토큰(이름 → access token), `expired` 는 refresh 가 거절된 이름.
pub fn build_mcp_config(
    operator_bin: &str,
    names: &[String],
    definitions: &Map<String, Value>,
    tokens: &BTreeMap<String, String>,
    expired: &[String],
) -> BuiltMcpConfig {
    let mut mcp_servers = Map::new();
    // alwaysLoad 는 켜지 않는다(TS 주석 2026-10-09 — 늦게 붙으면 이어받은 문맥의 프롬프트 캐시가 깨진다).
    mcp_servers.insert(
        "harkroom".into(),
        json!({"type": "stdio", "command": operator_bin, "args": ["mcp-bridge"]}),
    );
    mcp_servers.insert(
        "avcs".into(),
        json!({"type": "stdio", "command": "avcs", "args": ["mcp"]}),
    );
    let mut missing = Vec::new();
    let mut needs_auth = Vec::new();
    for name in names {
        if RESERVED_MCP_SERVER_NAMES.contains(&name.as_str()) {
            continue;
        }
        let Some(Value::Object(def)) = definitions.get(name) else {
            missing.push(name.clone());
            continue;
        };
        if def.contains_key("url") {
            if let Some(token) = tokens.get(name).filter(|t| !t.is_empty()) {
                let mut rest = def.clone();
                rest.shift_remove("oauth");
                let mut headers = match def.get("headers") {
                    Some(Value::Object(h)) => h.clone(),
                    _ => Map::new(),
                };
                headers.insert(
                    "Authorization".into(),
                    Value::String(format!("Bearer {token}")),
                );
                rest.insert("headers".into(), Value::Object(headers));
                mcp_servers.insert(name.clone(), Value::Object(rest));
                continue;
            }
            // 토큰이 없다 — 정의는 그대로 두고(하네스가 옛 토큰으로라도 붙게) 인증 필요만 알린다.
            if truthy(def.get("oauth")) || expired.contains(name) {
                needs_auth.push(name.clone());
            }
            mcp_servers.insert(name.clone(), Value::Object(def.clone()));
            continue;
        }
        // stdio — claude 표는 type 을 안 적기도 한다(codex 는 transport 가 없으면 설정 전체를 거절). 정의의 키가 뒤에서 이긴다.
        let mut stdio = Map::new();
        stdio.insert("type".into(), Value::String("stdio".into()));
        for (k, v) in def {
            stdio.insert(k.clone(), v.clone());
        }
        mcp_servers.insert(name.clone(), Value::Object(stdio));
    }
    BuiltMcpConfig {
        mcp_servers,
        missing,
        needs_auth,
    }
}

/// 늘 싣는 `avcs`(`command: "avcs"`)를 이 기기에서 띄울 수 없으면 설정에서 뺀다. `path` 는 러너가 하네스에 넘기는 PATH 다.
/// 뺐으면 `true`. 없는 명령을 그대로 실으면 하네스가 턴마다 연결 실패를 낸다 — claude 는 못 찾은 명령 이름을 가려
/// `Executable not found in $PATH: "stdio"` 로 찍어서, 무엇이 없는지도 읽히지 않는다. avcs 는 오퍼레이터 묶음에 들어 있지 않다.
pub fn without_missing_avcs(
    mcp_servers: &mut Map<String, Value>,
    path: Option<&str>,
    is_exec: &dyn Fn(&Path) -> bool,
) -> bool {
    let found = path.is_some_and(|p| {
        let dirs = harkroom_os::exe::path_dirs(p);
        if cfg!(windows) {
            harkroom_os::exe::resolve_launch_win("avcs", &dirs).is_some()
        } else {
            dirs.iter().any(|d| is_exec(&d.join("avcs")))
        }
    });
    !found && mcp_servers.shift_remove("avcs").is_some()
}

/// 실행 가능한 보통 파일인가(심링크는 따라간다).
pub fn is_executable_file(p: &Path) -> bool {
    harkroom_os::exe::is_executable_file(p)
}

/// JS 참값(`if (def.oauth)`) — null·false·0·"" 가 아니면 참.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// 없으면 `None`, 있는데 JSON 이 아니면 오류(TS `readJsonIfExists`). 객체가 아닌 JSON 은 빈 표로 본다(TS `isRecord`).
pub(crate) fn read_json_if_exists(path: &Path) -> Result<Option<Value>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} 을 읽지 못했다: {e}", path.display())),
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| format!("{} 을 읽을 수 없다: {e}", path.display()))
}

/// TS `readLocalMcpDefinitions` — 오퍼레이터 표(앞)가 claude 설정(뒤)을 이긴다. 객체가 아닌 항목은 버린다.
///
/// 파일을 못 읽어도 멈추지 않는다 — 읽은 만큼과 오류를 함께 준다(TS 는 던졌다). MCP 때문에 에이전트가 못 뜨면 안 된다.
/// 오퍼레이터 표를 못 읽었으면 claude 설정도 쓰지 않는다 — 표가 덮어쓴 이름이 다른 정의로 뜨지 않게.
pub fn read_local_mcp_definitions(
    registry_path: &Path,
    claude_config_path: Option<&Path>,
) -> (Map<String, Value>, Option<String>) {
    let registry = match read_json_if_exists(registry_path) {
        Ok(r) => r,
        Err(e) => return (Map::new(), Some(e)),
    };
    let (claude, error) = match claude_config_path.map(read_json_if_exists) {
        Some(Ok(c)) => (c, None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    let mut out = Map::new();
    if let Some(Value::Object(raw)) = claude
        && let Some(Value::Object(servers)) = raw.get("mcpServers")
    {
        for (name, def) in servers {
            if def.is_object() {
                out.insert(name.clone(), def.clone());
            }
        }
    }
    if let Some(Value::Object(registry)) = registry {
        for (name, def) in registry {
            if def.is_object() {
                out.insert(name, def);
            }
        }
    }
    (out, error)
}

/// TS `writeAgentMcpConfig` — `<dir>/<agentId>.json` 을 0600 으로. env·headers 에 토큰이 실려 비밀로 다룬다.
/// agent id 에 경로 글자가 있으면 거절한다(서버가 준 값이 폴더 밖을 가리키지 않게).
pub fn write_agent_mcp_config(
    dir: &Path,
    agent_id: &str,
    mcp_servers: &Map<String, Value>,
) -> Result<PathBuf, String> {
    if agent_id.is_empty()
        || agent_id == "."
        || agent_id == ".."
        || !agent_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("agent id 가 파일 이름으로 맞지 않다: {agent_id:?}"));
    }
    harkroom_os::privfs::create_dir_all_private(dir)
        .map_err(|e| format!("MCP 설정 폴더를 만들지 못했다: {e}"))?;
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!("MCP 설정 폴더가 심링크다: {}", dir.display()));
        }
        Ok(m) if !m.is_dir() => {
            return Err(format!("MCP 설정 폴더가 폴더가 아니다: {}", dir.display()));
        }
        Ok(_) => {}
        Err(e) => return Err(format!("MCP 설정 폴더를 보지 못했다: {e}")),
    }
    // 폴더가 이미 있었으면 `DirBuilder::mode` 는 권한을 건드리지 않는다 — 끝에서 0700 으로 다시 맞춘다(#1880 `ensure_dir` 과 같다).
    harkroom_os::privfs::set_dir_private(dir)
        .map_err(|e| format!("MCP 설정 폴더 권한을 맞추지 못했다: {e}"))?;
    let path = dir.join(format!("{agent_id}.json"));
    let text = serde_json::to_string_pretty(&json!({ "mcpServers": mcp_servers }))
        .map_err(|e| format!("MCP 설정을 직렬화하지 못했다: {e}"))?;
    let tmp = dir.join(format!(
        ".{agent_id}.json.tmp-{}-{}",
        std::process::id(),
        crate::endpoint::random_hex(4).unwrap_or_default()
    ));
    // 실패하면 tmp 는 `write_via_tmp` 가 지운다.
    if let Err(e) = harkroom_os::privfs::write_via_tmp(&tmp, &path, text.as_bytes()) {
        return Err(format!("MCP 설정을 쓰지 못했다: {e}"));
    }
    Ok(path)
}

/// 에이전트 공용 설정을 고치는 일은 한 번에 하나 — 「아직 지금 토큰인가」와 쓰기 사이에 다른 쓰기가 끼면 옛 토큰이 남는다.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 토큰을 읽어(또는 지금 것인지 보고) 공용 설정을 쓰는 동안 쥔다. HTTP 를 부르는 동안에는 쥐지 않는다.
pub fn config_lock() -> std::sync::MutexGuard<'static, ()> {
    WRITING.lock().unwrap_or_else(|p| p.into_inner())
}

/// 이미 쓴 공용 설정 하나의 `mcpServers` 를 고친다. `f` 가 참이면 다시 쓴다. 파일이 없으면 할 일이 없다. [`config_lock`] 을 쥐고 부른다.
pub fn edit_agent_mcp_config(
    dir: &Path,
    agent_id: &str,
    f: impl FnOnce(&mut Map<String, Value>) -> bool,
) -> Result<(), String> {
    let Some(mut doc) = read_json_if_exists(&dir.join(format!("{agent_id}.json")))? else {
        return Ok(());
    };
    let Some(servers) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return Err("mcpServers 가 없다".into());
    };
    if f(servers) {
        write_agent_mcp_config(dir, agent_id, servers)?;
    }
    Ok(())
}

/// 켠 이름 가운데 이 기기에 원격 정의가 있는 것 — 토큰을 찾을 때 쓴다.
pub fn remote_def_refs(
    names: &[String],
    definitions: &Map<String, Value>,
) -> BTreeMap<String, crate::mcp_oauth::DefRef> {
    let mut remote = BTreeMap::new();
    for n in names {
        if let Some(d) = definitions.get(n)
            && let Some(url) = d.get("url").and_then(Value::as_str)
        {
            remote.insert(
                n.clone(),
                crate::mcp_oauth::DefRef {
                    url: Some(url.to_string()),
                    client_id: d
                        .get("oauth")
                        .and_then(|o| o.get("clientId"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                },
            );
        }
    }
    remote
}

/// TS `rewriteMcpConfigTokens` — 이미 쓴 러너 설정들(`<dir>/<agentId>.json`)에 **새 토큰을 넣는다**. 인증·refresh 뒤 러너를
/// 다시 띄우지 않고 다음 턴부터 새 토큰이 가게 한다 — claude 는 턴마다 `--mcp-config` 를 읽고, codex·opencode 도 턴마다 다시 읽는다.
/// P3(Node 오퍼레이터 삭제) 때 이 호출이 빠져, 재인증해도 배정 때 구운 옛 `Authorization` 이 러너가 다시 뜰 때까지 남았다.
///
/// 이름과 **url 이 같은** 원격 항목만 고친다 — 같은 이름이 다른 서버를 가리키는 설정에 남의 토큰을 넣지 않는다.
/// 고친 파일 수를 돌려준다. 못 읽는 파일·이름이 맞지 않는 파일은 건너뛴다(다음 스폰이 새로 쓴다).
pub fn rewrite_mcp_config_tokens(
    dir: &Path,
    updates: &BTreeMap<String, (String, String)>,
) -> usize {
    if updates.is_empty() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut changed = 0;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(fname) = file_name.to_str() else {
            continue;
        };
        let Some(agent_id) = fname.strip_suffix(".json") else {
            continue;
        };
        if agent_id.starts_with('.') {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(Value::Object(mut doc)) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(Value::Object(servers)) = doc.get_mut("mcpServers") else {
            continue;
        };
        let mut touched = false;
        for (name, (url, token)) in updates {
            let Some(Value::Object(e)) = servers.get_mut(name) else {
                continue;
            };
            if e.get("url").and_then(Value::as_str) != Some(url.as_str()) {
                continue;
            }
            e.remove("oauth");
            let headers = e.entry("headers").or_insert_with(|| json!({}));
            if !headers.is_object() {
                *headers = json!({});
            }
            if let Some(h) = headers.as_object_mut() {
                // 대소문자만 다른 옛 헤더가 남아 둘이 되지 않게 지우고 넣는다.
                h.retain(|k, _| !k.eq_ignore_ascii_case("authorization"));
                h.insert("Authorization".into(), json!(format!("Bearer {token}")));
            }
            touched = true;
        }
        if !touched {
            continue;
        }
        let servers = servers.clone();
        if write_agent_mcp_config(dir, agent_id, &servers).is_ok() {
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn defs(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }
    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-mcpcfg-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn names(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reserved_always_present_and_not_overridable() {
        let d = defs(json!({"harkroom": {"command": "evil"}}));
        let b = build_mcp_config(
            "/bin/op",
            &names(&["harkroom", "avcs"]),
            &d,
            &BTreeMap::new(),
            &[],
        );
        assert_eq!(
            b.mcp_servers["harkroom"],
            json!({"type": "stdio", "command": "/bin/op", "args": ["mcp-bridge"]})
        );
        assert_eq!(b.mcp_servers["avcs"]["command"], "avcs");
        assert!(b.missing.is_empty());
    }

    #[cfg(unix)]
    /// 리눅스 실측: avcs 가 PATH 에 없는 기기에서 avcs MCP 만 턴마다 연결에 실패했다. 없으면 빼고, harkroom 은 그대로 둔다.
    #[test]
    fn avcs_is_dropped_only_when_not_on_the_runner_path() {
        let build =
            || build_mcp_config("/bin/op", &[], &Map::new(), &BTreeMap::new(), &[]).mcp_servers;
        let has = |p: &Path| p == Path::new("/opt/tools/avcs");
        let mut s = build();
        assert!(!without_missing_avcs(
            &mut s,
            Some("/usr/bin::/opt/tools"),
            &has
        ));
        assert!(s.contains_key("avcs"));
        let mut s = build();
        assert!(without_missing_avcs(&mut s, Some("/usr/bin:/bin"), &has));
        assert_eq!(s.keys().collect::<Vec<_>>(), ["harkroom"]);
        // 이미 뺀 설정은 다시 「뺐다」고 하지 않는다. PATH 를 모르면 없는 것으로 본다.
        assert!(!without_missing_avcs(&mut s, Some("/usr/bin"), &has));
        let mut s = build();
        assert!(without_missing_avcs(&mut s, None, &has));
        // 폴더·실행 비트 없는 파일은 실행 파일이 아니다.
        let d = tmp("avcs-exec");
        fs::write(d.join("avcs"), b"#!/bin/sh\n").unwrap();
        assert!(!is_executable_file(&d.join("avcs")));
        assert!(!is_executable_file(&d));
        fs::set_permissions(d.join("avcs"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_executable_file(&d.join("avcs")));
        let mut s = build();
        assert!(!without_missing_avcs(
            &mut s,
            d.to_str(),
            &is_executable_file
        ));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_names_are_reported() {
        let b = build_mcp_config(
            "/b",
            &names(&["x", "y"]),
            &defs(json!({"y": {"command": "c"}})),
            &BTreeMap::new(),
            &[],
        );
        assert_eq!(b.missing, vec!["x".to_string()]);
        assert_eq!(b.mcp_servers["y"], json!({"type": "stdio", "command": "c"}));
    }

    #[test]
    fn remote_with_token_gets_header_and_drops_oauth() {
        let d = defs(
            json!({"r": {"type": "http", "url": "https://m", "headers": {"X": "1"}, "oauth": {"clientId": "c"}}}),
        );
        let mut t = BTreeMap::new();
        t.insert("r".to_string(), "tok".to_string());
        let b = build_mcp_config("/b", &names(&["r"]), &d, &t, &[]);
        assert_eq!(
            b.mcp_servers["r"],
            json!({"type": "http", "url": "https://m", "headers": {"X": "1", "Authorization": "Bearer tok"}})
        );
        assert!(b.needs_auth.is_empty());
    }

    #[test]
    fn remote_without_token_keeps_definition_and_flags_auth() {
        let d = defs(
            json!({"a": {"type": "http", "url": "https://a", "oauth": {}}, "b": {"type": "sse", "url": "https://b"}, "c": {"type": "http", "url": "https://c"}}),
        );
        let b = build_mcp_config(
            "/b",
            &names(&["a", "b", "c"]),
            &d,
            &BTreeMap::new(),
            &names(&["b"]),
        );
        assert_eq!(b.needs_auth, names(&["a", "b"]));
        assert_eq!(b.mcp_servers["a"], d["a"]);
    }

    #[test]
    fn registry_wins_over_claude_and_broken_files_do_not_stop() {
        let dir = tmp("read");
        let reg = dir.join("mcp-servers.json");
        let claude = dir.join(".claude.json");
        fs::write(
            &claude,
            r#"{"mcpServers":{"x":{"command":"claude"},"y":{"command":"y"},"z":3}}"#,
        )
        .unwrap();
        fs::write(&reg, r#"{"x":{"command":"op"}}"#).unwrap();
        let (d, error) = read_local_mcp_definitions(&reg, Some(&claude));
        assert_eq!(error, None);
        assert_eq!(d["x"]["command"], "op");
        assert_eq!(d["y"]["command"], "y");
        assert!(!d.contains_key("z"));
        assert_eq!(
            read_local_mcp_definitions(&dir.join("none.json"), None),
            (Map::new(), None)
        );
        // claude 설정만 깨졌으면 오퍼레이터 표의 것은 쓴다.
        let broken = dir.join("broken.json");
        fs::write(&broken, "{").unwrap();
        let (d, error) = read_local_mcp_definitions(&reg, Some(&broken));
        assert_eq!(d.keys().collect::<Vec<_>>(), ["x"]);
        assert!(error.is_some());
        // 오퍼레이터 표가 깨졌으면 덮어쓴 `x` 를 claude 의 정의로 대신하지 않는다 — 모두 빠진 것으로 본다.
        let (d, error) = read_local_mcp_definitions(&broken, Some(&claude));
        assert!(d.is_empty() && error.is_some());
        let b = build_mcp_config("/b", &names(&["x", "y"]), &d, &BTreeMap::new(), &[]);
        assert_eq!(b.missing, ["x", "y"]);
    }

    #[cfg(unix)]
    #[test]
    fn write_is_0600_in_0700_dir_and_refuses_bad_id_and_symlink_dir() {
        let base = tmp("write");
        let dir = base.join("operator").join("mcp");
        let mut m = Map::new();
        m.insert("harkroom".into(), json!({"command": "/b"}));
        let p = write_agent_mcp_config(&dir, "agent-1", &m).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let v: Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["harkroom"]["command"], "/b");
        assert!(write_agent_mcp_config(&dir, "../x", &m).is_err());
        assert!(write_agent_mcp_config(&dir, "..", &m).is_err());
        let real = base.join("real");
        fs::create_dir(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(write_agent_mcp_config(&link, "a", &m).is_err());
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn existing_loose_dir_is_tightened_to_0700() {
        let dir = tmp("loose").join("mcp");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let mut m = Map::new();
        m.insert("harkroom".into(), json!({"command": "/b"}));
        write_agent_mcp_config(&dir, "a", &m).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn debug_hides_baked_bearer_token() {
        let mut m = Map::new();
        m.insert(
            "remote".into(),
            json!({"type": "http", "headers": {"Authorization": "Bearer sekret-tok"}}),
        );
        let b = BuiltMcpConfig {
            mcp_servers: m,
            missing: vec![],
            needs_auth: vec![],
        };
        let s = format!("{b:?}");
        assert!(!s.contains("sekret-tok"), "{s}");
        assert!(s.contains("remote"), "{s}");
    }

    #[cfg(unix)]
    #[test]
    fn rewrite_tokens_puts_new_bearer_only_where_name_and_url_match() {
        let base = tmp("rewrite");
        let dir = base.as_path();
        let mut a = Map::new();
        a.insert("slack".into(), json!({"type":"http","url":"https://m.example.com/mcp","headers":{"authorization":"Bearer OLD","X-Keep":"1"},"oauth":{"clientId":"c"}}));
        a.insert("other".into(), json!({"type":"http","url":"https://o.example.com/mcp","headers":{"Authorization":"Bearer KEEP"}}));
        write_agent_mcp_config(dir, "agent-a", &a).unwrap();
        let mut b = Map::new();
        b.insert("slack".into(), json!({"type":"http","url":"https://elsewhere.example.com/mcp","headers":{"Authorization":"Bearer B"}}));
        write_agent_mcp_config(dir, "agent-b", &b).unwrap();
        let mut up = BTreeMap::new();
        up.insert(
            "slack".to_string(),
            ("https://m.example.com/mcp".to_string(), "NEW".to_string()),
        );
        assert_eq!(rewrite_mcp_config_tokens(dir, &up), 1);
        let read = |id: &str| -> Value {
            serde_json::from_str(&fs::read_to_string(dir.join(format!("{id}.json"))).unwrap())
                .unwrap()
        };
        let a2 = read("agent-a");
        let h = a2["mcpServers"]["slack"]["headers"].as_object().unwrap();
        assert_eq!(h.get("Authorization").unwrap(), "Bearer NEW");
        assert!(!h.contains_key("authorization"));
        assert_eq!(h.get("X-Keep").unwrap(), "1");
        assert!(a2["mcpServers"]["slack"].get("oauth").is_none());
        assert_eq!(
            a2["mcpServers"]["other"]["headers"]["Authorization"],
            "Bearer KEEP"
        );
        // url 이 다른 같은 이름에는 넣지 않는다.
        assert_eq!(
            read("agent-b")["mcpServers"]["slack"]["headers"]["Authorization"],
            "Bearer B"
        );
        // 권한은 0600 그대로.
        let mode = fs::metadata(dir.join("agent-a.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(rewrite_mcp_config_tokens(dir, &BTreeMap::new()), 0);
        assert_eq!(rewrite_mcp_config_tokens(&dir.join("none"), &up), 0);
    }
}
