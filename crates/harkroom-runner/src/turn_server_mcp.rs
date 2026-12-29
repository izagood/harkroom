//! 서버가 로그인을 맡은 MCP(slack·jira)의 호출용 토큰을 **이 턴에만** 받는다.
//!
//! 턴을 준비하기 전에 오퍼레이터에 묻는다([`fetch`]). 오퍼레이터는 토큰을 임대 폴더에 두고 주소와 경로만 준다 — 그 폴더는
//! 기록 가리기가 이미 읽는 자리라 값이 기록·화면에서 가려진다. 받은 것은 턴 MCP 설정(`turn-mcp/<턴>.json`)에만 쓰고 턴 끝에
//! 지운다. 못 받은 도구는 그 턴 설정에서 뺀다. 인자·환경 변수·로그에는 값을 싣지 않는다.
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};

use crate::provider_lane::TURN_MCP_DIR;
use crate::rest::HttpReply;

/// 한 도구의 주소와 토큰.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerTool {
    pub name: String,
    pub url: String,
    token: String,
}

impl std::fmt::Debug for ServerTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerTool")
            .field("name", &self.name)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// 이 턴에 실을 것과 뺄 것.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerMcp {
    pub tools: Vec<ServerTool>,
    /// 서버가 맡은 이름 전부 — 토큰을 못 받았으면 이 턴에는 없다.
    pub drop: Vec<String>,
}

impl ServerMcp {
    /// 턴 설정의 `mcpServers` 에 얹는다 — 있던 정의는 통째로 버린다(기기의 주소·헤더와 섞지 않는다).
    pub fn apply(&self, servers: &mut Map<String, Value>) {
        for n in &self.drop {
            servers.shift_remove(n);
        }
        for t in &self.tools {
            servers.shift_remove(&t.name);
            servers.insert(
                t.name.clone(),
                json!({
                    "type": "http",
                    "url": t.url,
                    "headers": { "Authorization": format!("Bearer {}", t.token) },
                }),
            );
        }
    }
}

/// 오퍼레이터가 늘 싣는 이름은 바꾸지 않는다.
fn name_ok(n: &str) -> bool {
    !matches!(n, "harkroom" | "avcs")
        && !n.is_empty()
        && n.len() <= 32
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 오퍼레이터의 답을 읽는다. 옛 오퍼레이터(길이 없음)·링크 끊김은 빈 답이다.
pub fn read_reply(r: &HttpReply) -> ServerMcp {
    if r.status != 200 {
        return ServerMcp::default();
    }
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    let mut out = ServerMcp {
        drop: v
            .get("drop")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter(|n| name_ok(n))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        ..ServerMcp::default()
    };
    for (name, t) in v
        .get("tools")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if !name_ok(name) {
            continue;
        }
        let s = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("");
        let token = fs::read_to_string(s("path")).unwrap_or_default();
        if s("url").starts_with("https://") && !token.is_empty() {
            out.tools.push(ServerTool {
                name: name.clone(),
                url: s("url").into(),
                token,
            });
        } else {
            eprintln!("[mentionTurn] {name} 토큰을 읽지 못해 이 턴에서 뺀다");
            out.drop.push(name.clone());
        }
    }
    out
}

/// 지난 러너가 턴 도중 죽어 남긴 턴 설정을 지운다. 물러나는 중인 옛 러너가 방금 쓴 것은 하네스가 아직 읽는 중일 수 있어
/// `before` 보다 먼저 쓴 것만 지운다.
pub fn sweep_turn_files(state_dir: &Path, before: SystemTime) -> usize {
    let Ok(rd) = fs::read_dir(state_dir.join(TURN_MCP_DIR)) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| {
            e.metadata()
                .is_ok_and(|m| !m.is_dir() && m.modified().is_ok_and(|t| t < before))
        })
        .filter(|e| fs::remove_file(e.path()).is_ok())
        .count()
}

/// 하네스가 설정을 읽기에 넉넉한 시간.
const SWEEP_GRACE: Duration = Duration::from_secs(60);

/// 기동 때 한 번 — 오래된 것은 지금, 나머지는 유예 뒤에 지운다. 이 러너가 쓴 것(기동 뒤)은 건드리지 않는다.
pub fn sweep_on_start(state_dir: &Path) {
    let started = SystemTime::now();
    if let Some(t) = started.checked_sub(SWEEP_GRACE) {
        sweep_turn_files(state_dir, t);
    }
    let dir = state_dir.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("turn-mcp-sweep".into())
        .spawn(move || {
            std::thread::sleep(SWEEP_GRACE);
            sweep_turn_files(&dir, started);
        });
}

#[cfg(test)]
#[path = "turn_server_mcp_tests.rs"]
mod tests;
