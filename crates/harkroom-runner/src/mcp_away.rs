//! 이 기기에서 띄우는 MCP 서버를 작업 폴더 밖에서 띄운다.
//!
//! 이 기기에서 샌드박스를 쓴 적이 있을 때만 한다([`harkroom_os::boxes::used`]) — 그때는 연결 방식과 하네스를 가리지 않고 모든
//! 턴과 터미널에 한다. 쓴 적이 없는 기기와 리눅스가 아닌 기기는 설정이 전과 글자까지 같다.
//!
//! - 서버의 명령을 `harkroom-operator mcp-away <명령> <인자…>` 로 감싼다. 오퍼레이터가 `/` 로 옮긴 뒤 그 명령이 된다.
//! - 작업 폴더의 파일로 뜨는 서버는 옮길 수 없어 뺀다([`left_out`]). 뺀 이름은 지시문이 알린다.
//! - `harkroom` 은 그대로 둔다. 오퍼레이터 자신이고, 첨부를 올릴 때 작업 폴더가 어디인지 알아야 한다.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::provider_lane::{LaneFileError, read_json, to_json, write_atomic};

const SUBCOMMAND: &str = "mcp-away";
const KEPT: &str = "harkroom";

/// 이 러너의 턴이 쓴 작업 폴더들.
static FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// 시험에서 이 스레드만 켠다.
    pub(crate) static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 작업 폴더를 정한 자리에서 부른다. MCP 설정을 읽기 전이어야 한다.
pub fn note_folder(dir: &Path) {
    let mut all = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    for d in [Some(dir.to_path_buf()), dir.canonicalize().ok()]
        .into_iter()
        .flatten()
    {
        // `/` 를 넣으면 모든 서버가 빠진다.
        if d.parent().is_some() && !all.contains(&d) {
            all.push(d);
        }
    }
}

pub fn needed() -> bool {
    #[cfg(test)]
    if FORCED.get() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        harkroom_os::boxes::used()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// 서버 표를 고친다. 할 일이 없는 기기면 손대지 않는다.
pub fn apply(servers: &mut Map<String, Value>) {
    if !needed() {
        return;
    }
    let folders = FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let operator = crate::box_git::operator_path();
    servers.retain(
        |name, def| match operator.as_deref().and_then(Path::to_str) {
            _ if !is_local(name, def) => true,
            Some(op) if !tied(def, &folders) => wrap(def, op),
            _ => false,
        },
    );
}

/// 이 설정에서 뺄 서버의 이름. 설정을 못 읽으면 비어 있다 — 그 턴은 설정을 읽는 자리에서 실패한다.
pub fn left_out(config: &Path) -> Vec<String> {
    if !needed() {
        return Vec::new();
    }
    let doc = std::fs::read_to_string(config)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(before) = doc.as_ref().and_then(|d| d["mcpServers"].as_object()) else {
        return Vec::new();
    };
    let mut after = before.clone();
    apply(&mut after);
    before
        .keys()
        .filter(|n| !after.contains_key(*n))
        .cloned()
        .collect()
}

/// 설정 파일을 그대로 받는 하네스에 줄 파일. 할 일이 없는 기기면 `config` 그대로다.
pub fn config_file(state_dir: &Path, config: &Path) -> Result<PathBuf, LaneFileError> {
    if !needed() {
        return Ok(config.to_path_buf());
    }
    let mut doc = read_json(config)?;
    if let Some(servers) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) {
        apply(servers);
    }
    let path = state_dir.join("mcp-away.json");
    write_atomic(&path, &to_json(&doc))?;
    Ok(path)
}

fn is_local(name: &str, def: &Value) -> bool {
    name != KEPT && def.get("command").is_some()
}

fn wrap(def: &mut Value, operator: &str) -> bool {
    let Some(command) = def["command"].as_str().map(str::to_owned) else {
        return false;
    };
    let mut args = vec![json!(SUBCOMMAND), json!(command)];
    args.extend(def["args"].as_array().into_iter().flatten().cloned());
    def["command"] = json!(operator);
    def["args"] = Value::Array(args);
    true
}

/// 명령·인자·환경 변수가 작업 폴더의 파일이나 상대 경로를 가리키는가.
fn tied(def: &Value, folders: &[PathBuf]) -> bool {
    let command = def["command"].as_str().unwrap_or("./");
    let relative_command = command.contains('/') && !command.starts_with('/');
    let args = def["args"].as_array().into_iter().flatten();
    let env = def["env"].as_object().into_iter().flat_map(Map::values);
    relative_command
        || def.get("cwd").is_some()
        || std::iter::once(command)
            .chain(args.chain(env).filter_map(Value::as_str))
            .any(|v| points_into(v, folders))
}

/// `--flag=값` 과 `a:b` 꼴의 조각도 본다.
fn points_into(value: &str, folders: &[PathBuf]) -> bool {
    value.split(['=', ':', ',']).any(|v| {
        let p = Path::new(v);
        matches!(
            p.components().next(),
            Some(Component::CurDir | Component::ParentDir)
        ) || (p.is_absolute() && {
            let real = p.canonicalize();
            folders
                .iter()
                .any(|f| p.starts_with(f) || real.as_ref().is_ok_and(|r| r.starts_with(f)))
        })
    })
}

#[cfg(test)]
#[path = "mcp_away_tests.rs"]
mod tests;
