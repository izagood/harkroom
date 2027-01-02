//! 서버가 맡은 MCP 로그인의 호출용 토큰을 **그 턴에만** 건넨다.
//!
//! 러너가 턴을 띄우기 직전 `POST /agent/turn-mcp {cause}` 를 부르면 여기서 답한다(서버로 넘기지 않는다). 그 에이전트가 켠
//! 이름마다 서버에 그 턴 임대로 묻고, 받은 토큰을 임대 폴더(`turn-secrets/<임대>`, 0600)에 쓴다. 답에는 주소와 **경로만** 싣는다.
//! 임대 폴더는 턴 끝·임대 만료·오퍼레이터 기동 때 지워지고, 러너의 기록 가리기가 그 안의 값을 이미 가린다.
//!
//! - 서버가 맡은 도구([`ServerManaged`])는 에이전트 공용 설정(`mcp/<에이전트>.json`)에서 뺀다. 기기의 정의로 돌아가는 것은 서버가
//!   `not_server_login` **코드**로 답할 때뿐이다 — 상태 번호나 장애로는 돌아가지 않는다.
//! - 코드 없는 404(스위치가 꺼졌거나 이 길이 없는 서버)·서버에 못 닿음은 아무것도 바꾸지 않는다: 맡았던 도구는 계속 빠져 있고,
//!   맡은 적 없는 도구는 지금처럼 기기의 정의를 쓴다.
//! - 주소와 헤더는 서버가 준 것만 쓴다. 기기의 같은 이름 정의와 섞지 않는다.
//! - 거절 보고는 토큰 번호로 서버에 알린다. 기기의 로그인([`McpOAuth`])은 건드리지 않는다.
use crate::mcp_config::{
    build_mcp_config, config_lock, edit_agent_mcp_config, read_local_mcp_definitions,
    remote_def_refs,
};
use crate::mcp_oauth::{McpOAuth, endpoint_allowed};
use crate::turn_leases::TurnLease;
use crate::turn_secrets::{Post, SecretsRoot, lease_body};
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// 러너가 부르는 로컬 길.
pub const TURN_MCP_PATH: &str = "/agent/turn-mcp";
/// 서버의 토큰 주기·거절 보고 길.
pub const TOKENS_PATH: &str = "/agent/mcp-tokens";
pub const REJECTED_PATH: &str = "/agent/mcp-tokens/rejected";
/// 서버가 로그인을 맡을 수 있는 이름. 다른 이름은 묻지 않는다.
pub const SERVER_LOGIN_NAMES: [&str; 2] = ["jira", "slack"];
/// 서버가 그 도구를 맡았다는 뜻의 거절 코드. 여기 없는 실패(임대·횟수·장애)는 맡았는지 말해 주지 않는다.
const MANAGED_CODES: [&str; 7] = [
    "account_inactive",
    "agent_not_personal",
    "device_not_allowed",
    "login_required",
    "not_owners_work",
    "token_unavailable",
    "tool_not_enabled",
];
/// 길은 살아 있는데 이 턴에는 답하지 않는다는 거절 — 맡았는지는 모르지만 이 턴에서는 뺀다.
const TURN_CODES: [&str; 2] = ["bg_round_not_allowed", "lease_invalid"];
const CAUSE_MAX: usize = 128;
/// 준 기록을 두는 때와 수 — 거절 보고가 어느 번호의 것인지 찾는 데만 쓴다. 턴 임대의 상한(70분)보다 길다.
const HANDED_KEEP_MS: f64 = 3.0 * 60.0 * 60.0 * 1000.0;
const HANDED_MAX: usize = 512;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

type Pairs = BTreeSet<(String, String)>;

/// 목록 파일. 보통은 맡은 것의 배열이다. 못 읽은 적이 있으면 아는 것만 담긴 목록이라는 표지와 함께 객체로 쓴다 —
/// 이 꼴을 모르는 옛 판은 못 읽은 것으로 보아 모두 맡은 것으로 둔다.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Saved {
    All(Pairs),
    Partial { managed: Pairs, released: Pairs },
}

/// 서버가 맡은 (에이전트, 도구). 서버에 못 닿은 턴과 다시 띄운 오퍼레이터가 기기 로그인으로 넘어가지 않게 파일에 남긴다. 값은 없다.
pub struct ServerManaged {
    path: PathBuf,
    set: Mutex<Pairs>,
    /// 파일을 못 읽었거나, 못 읽은 뒤에 아는 것만 적은 파일이다 — 서버가 맡지 않는다고 답한 것(`released`)만 빼고 모두 맡은 것으로 본다.
    unread: bool,
    released: Mutex<Pairs>,
}

impl ServerManaged {
    pub fn load(path: PathBuf) -> Self {
        let read = match std::fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).map_err(|_| "깨졌다".to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::All(Pairs::new())),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = &read {
            eprintln!(
                "turn-mcp: 서버가 맡은 도구 목록을 읽지 못했다 — {e}. 서버가 답할 때까지 맡은 것으로 본다"
            );
        }
        let (set, unread, released) = match read {
            Ok(Saved::All(set)) => (set, false, Pairs::new()),
            Ok(Saved::Partial { managed, released }) => (managed, true, released),
            Err(_) => (Pairs::new(), true, Pairs::new()),
        };
        Self {
            path,
            set: Mutex::new(set),
            unread,
            released: Mutex::new(released),
        }
    }

    pub fn has(&self, agent_id: &str, name: &str) -> bool {
        let k = (agent_id.to_string(), name.to_string());
        lock(&self.set).contains(&k)
            || self.unread
                && SERVER_LOGIN_NAMES.contains(&name)
                && !lock(&self.released).contains(&k)
    }

    /// 바뀌었으면 참. 파일에 못 써도 이 프로세스에서는 지킨다.
    pub(crate) fn put(&self, agent_id: &str, name: &str, on: bool) -> bool {
        let mut set = lock(&self.set);
        let k = (agent_id.to_string(), name.to_string());
        let mut released = lock(&self.released);
        let freed = self.unread
            && if on {
                released.remove(&k)
            } else {
                released.insert(k.clone())
            };
        let changed = if on { set.insert(k) } else { set.remove(&k) } || freed;
        if changed {
            let saved = if self.unread {
                Saved::Partial {
                    managed: set.clone(),
                    released: released.clone(),
                }
            } else {
                Saved::All(set.clone())
            };
            let text = serde_json::to_string(&saved).unwrap_or_default();
            let tmp = self
                .path
                .with_extension(format!("tmp-{}", std::process::id()));
            if let Err(e) = harkroom_os::privfs::write_via_tmp(&tmp, &self.path, text.as_bytes()) {
                eprintln!("turn-mcp: 서버가 맡은 도구 목록을 쓰지 못했다 — {e}");
            }
        }
        changed
    }
}

/// 준 토큰의 번호. 값은 없다.
struct Handed {
    agent_id: String,
    name: String,
    login_id: String,
    token_no: i64,
    at_ms: f64,
}

/// 에이전트 id → 켠 MCP 이름(받아들인 배정 기준).
pub type EnabledNames = Box<dyn Fn(&str) -> BTreeSet<String> + Send + Sync>;

pub struct TurnMcpTokens {
    pub managed: std::sync::Arc<ServerManaged>,
    pub enabled: EnabledNames,
    pub oauth: std::sync::Arc<McpOAuth>,
    pub mcp_registry: PathBuf,
    pub claude_config: Option<PathBuf>,
    /// 에이전트 공용 설정 폴더(`<operator>/mcp`).
    pub mcp_dir: PathBuf,
    handed: Mutex<Vec<Handed>>,
}

/// 서버의 답 하나.
enum Answer {
    Token {
        login_id: String,
        token_no: i64,
        url: String,
        token: String,
    },
    /// 기기의 정의를 쓴다.
    Device,
    /// 서버가 맡았지만 이 턴에는 주지 않는다.
    Refused(String),
    /// 이 턴에서만 뺀다.
    NotThisTurn(String),
    /// 맡았는지 알 수 없다.
    Unknown(String),
}

fn read_answer(r: Result<(u16, String), String>) -> Answer {
    let Ok((status, text)) = r else {
        return Answer::Unknown("unavailable".into());
    };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status != 200 {
        // 서버가 낸 글을 그대로 찍지 않는다 — 아는 코드만.
        let code = v.pointer("/error/code").and_then(Value::as_str);
        return match code {
            Some("not_server_login") => Answer::Device,
            Some(c) if MANAGED_CODES.contains(&c) => Answer::Refused(c.into()),
            Some(c) if TURN_CODES.contains(&c) => Answer::NotThisTurn(c.into()),
            _ if status == 429 => Answer::NotThisTurn("http_429".into()),
            _ => Answer::Unknown(format!("http_{status}")),
        };
    }
    let s = |k: &str| v.get(k).and_then(Value::as_str).filter(|x| !x.is_empty());
    match (
        s("loginId"),
        v.get("tokenNo").and_then(Value::as_i64),
        s("url").filter(|u| u.starts_with("https://") && endpoint_allowed(u)),
        // 헤더 한 줄에 들어갈 글자만.
        s("token").filter(|t| t.bytes().all(|b| b.is_ascii_graphic())),
    ) {
        (Some(l), Some(no), Some(u), Some(t)) => Answer::Token {
            login_id: l.into(),
            token_no: no,
            url: u.into(),
            token: t.into(),
        },
        _ => Answer::Refused("bad_answer".into()),
    }
}

impl TurnMcpTokens {
    pub fn new(
        managed: std::sync::Arc<ServerManaged>,
        enabled: EnabledNames,
        oauth: std::sync::Arc<McpOAuth>,
        mcp_registry: PathBuf,
        claude_config: Option<PathBuf>,
        mcp_dir: PathBuf,
    ) -> Self {
        Self {
            managed,
            enabled,
            oauth,
            mcp_registry,
            claude_config,
            mcp_dir,
            handed: Mutex::default(),
        }
    }

    /// 러너의 물음에 답한다. 이 길이 아니면 `None`. `server` 는 이 커뮤니티 서버의 주소다 — https(또는 루프백)일 때만 묻는다.
    /// `lease_of(cause)` 는 그 턴의 살아 있는 임대.
    #[allow(clippy::too_many_arguments)]
    pub fn maybe_handle(
        &self,
        agent_id: &str,
        req: &RunnerLinkRequest,
        from: RunnerLinkKind,
        server: &str,
        lease_of: &dyn Fn(&str) -> Option<TurnLease>,
        root: Option<&SecretsRoot>,
        post: Post<'_>,
    ) -> Option<RunnerLinkResponse> {
        let RunnerLinkRequest::HttpForward {
            id,
            method,
            path,
            body,
            ..
        } = req
        else {
            return None;
        };
        if method != "POST" || path.split('?').next() != Some(TURN_MCP_PATH) {
            return None;
        }
        let reply = |status: u16, body: Value| {
            Some(RunnerLinkResponse::HttpResponse {
                id: id.clone(),
                status,
                body: body.to_string(),
            })
        };
        if from != RunnerLinkKind::Relay {
            return reply(403, json!({"error": {"code": "forbidden"}}));
        }
        let cause = body
            .as_deref()
            .and_then(|b| serde_json::from_str::<Value>(b).ok())
            .and_then(|v| v.get("cause").and_then(Value::as_str).map(str::to_string))
            .filter(|c| !c.is_empty() && c.chars().count() <= CAUSE_MAX);
        let Some(cause) = cause else {
            return reply(400, json!({"error": {"code": "bad_request"}}));
        };
        let on = (self.enabled)(agent_id);
        let names: Vec<&str> = SERVER_LOGIN_NAMES
            .into_iter()
            .filter(|n| on.contains(*n))
            .collect();
        let mut tools = Map::new();
        let mut skip = BTreeSet::new();
        if let (Some(lease), Some(root), true) = (lease_of(&cause), root, endpoint_allowed(server))
        {
            for name in &names {
                if let Some((url, path)) = self.one(agent_id, name, &lease, root, post, &mut skip) {
                    tools.insert(
                        (*name).into(),
                        json!({"url": url, "path": path.to_string_lossy()}),
                    );
                }
            }
            // 쓰는 사이 임대가 끝났으면 폴더는 이미 지워졌고, 방금 쓴 것만 남는다.
            if !tools.is_empty() && lease_of(&cause).is_none_or(|l| l.lease_id != lease.lease_id) {
                root.drop_lease(&lease.lease_id);
                tools.clear();
            }
        }
        // 토큰을 못 받은 것까지 — 러너는 이 이름들의 기기 정의를 쓰지 않는다.
        let drop: Vec<&str> = names
            .into_iter()
            .filter(|n| skip.contains(*n) || self.managed.has(agent_id, n))
            .collect();
        reply(200, json!({"tools": tools, "drop": drop}))
    }

    fn one(
        &self,
        agent_id: &str,
        name: &str,
        lease: &TurnLease,
        root: &SecretsRoot,
        post: Post<'_>,
        skip: &mut BTreeSet<String>,
    ) -> Option<(String, PathBuf)> {
        let ask = lease_body(lease, Map::from_iter([("name".into(), json!(name))]));
        match read_answer(post(TOKENS_PATH, ask)) {
            Answer::Device => {
                self.give_back(agent_id, name);
                None
            }
            Answer::NotThisTurn(code) => {
                skip.insert(name.into());
                eprintln!("turn-mcp: agent={agent_id} {name} 을 이 턴에서 뺀다 — {code}");
                None
            }
            Answer::Unknown(code) => {
                eprintln!("turn-mcp: agent={agent_id} {name} 토큰을 묻지 못했다 — {code}");
                None
            }
            Answer::Refused(code) => {
                self.take(agent_id, name);
                eprintln!("turn-mcp: agent={agent_id} {name} 없이 띄운다 — {code}");
                None
            }
            Answer::Token {
                login_id,
                token_no,
                url,
                token,
            } => {
                self.take(agent_id, name);
                match root.write_value_file(
                    &lease.lease_id,
                    &format!("mcp-{name}"),
                    token.as_bytes(),
                ) {
                    Ok(path) => {
                        self.note(agent_id, name, login_id, token_no);
                        Some((url, path))
                    }
                    Err(e) => {
                        eprintln!("turn-mcp: agent={agent_id} {name} 토큰을 쓰지 못했다 — {e}");
                        None
                    }
                }
            }
        }
    }

    /// 서버가 맡은 도구로 적고 공용 설정에서 뺀다. 이미 적혀 있어도 설정은 다시 본다(앞에서 쓰기가 실패했을 수 있다).
    fn take(&self, agent_id: &str, name: &str) {
        let _g = config_lock();
        self.managed.put(agent_id, name, true);
        if let Err(e) =
            edit_agent_mcp_config(&self.mcp_dir, agent_id, |s| s.shift_remove(name).is_some())
        {
            eprintln!("turn-mcp: agent={agent_id} 설정에서 {name} 을 빼지 못했다 — {e}");
        }
    }

    /// 이 기기의 모든 에이전트에서 뺀다 — 기기의 로그인을 지운 뒤에 부른다. 서버가 맡지 않는 에이전트는 다음 턴의 답에 되돌아온다.
    pub fn take_everywhere(&self, name: &str) {
        for e in std::fs::read_dir(&self.mcp_dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json")
                && let Some(agent) = p.file_stem().and_then(|s| s.to_str())
            {
                self.take(agent, name);
            }
        }
    }

    /// 서버가 더는 맡지 않는다 — 기기의 정의와 토큰을 공용 설정에 돌려 둔다.
    fn give_back(&self, agent_id: &str, name: &str) {
        if !self.managed.has(agent_id, name) {
            return;
        }
        let (defs, _) =
            read_local_mcp_definitions(&self.mcp_registry, self.claude_config.as_deref());
        let names = [name.to_string()];
        let auth = self
            .oauth
            .tokens_for(&remote_def_refs(&names, &defs))
            .unwrap_or_default();
        let _g = config_lock();
        self.managed.put(agent_id, name, false);
        // 기다리는 사이 다시 인증했거나 지웠으면 들고 있는 것은 옛 토큰이다 — 새 토큰은 밀어 넣기가 넣는다.
        let mut tokens = auth.tokens;
        tokens.retain(|n, t| self.oauth.is_current(n, t));
        let mut built = build_mcp_config("", &names, &defs, &tokens, &auth.expired);
        let Some(entry) = built.mcp_servers.shift_remove(name) else {
            return;
        };
        if let Err(e) = edit_agent_mcp_config(&self.mcp_dir, agent_id, |s| {
            s.insert(name.into(), entry);
            true
        }) {
            eprintln!("turn-mcp: agent={agent_id} 설정에 {name} 을 돌려 두지 못했다 — {e}");
        }
    }

    fn note(&self, agent_id: &str, name: &str, login_id: String, token_no: i64) {
        let now = crate::runners::now_ms() as f64;
        let mut h = lock(&self.handed);
        h.retain(|x| now - x.at_ms < HANDED_KEEP_MS);
        if h.len() >= HANDED_MAX {
            h.remove(0);
        }
        h.push(Handed {
            agent_id: agent_id.into(),
            name: name.into(),
            login_id,
            token_no,
            at_ms: now,
        });
    }

    /// 거절 보고를 가른다 — 서버가 맡은 이름은 `servers` 에서 빼고 서버에 보낼 본문으로 돌려준다. 그 턴이 시작하기 전에
    /// 마지막으로 준 번호를 그 턴의 것으로 본다. 준 기록이 없으면 버린다.
    pub fn split_rejected(
        &self,
        agent_id: &str,
        servers: &mut Vec<String>,
        turn_started_at_ms: f64,
    ) -> Vec<String> {
        let handed = lock(&self.handed);
        let mut out = Vec::new();
        servers.retain(|name| {
            if !self.managed.has(agent_id, name) {
                return true;
            }
            if let Some(h) = handed.iter().rev().find(|h| {
                h.agent_id == agent_id && h.name == *name && h.at_ms <= turn_started_at_ms
            }) {
                out.push(json!({"loginId": h.login_id, "tokenNo": h.token_no}).to_string());
            }
            false
        });
        out
    }
}

/// 이 에이전트의 켠 이름 가운데 기기가 맡는 것.
pub fn device_names(managed: &ServerManaged, agent_id: &str, names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| !managed.has(agent_id, n))
        .cloned()
        .collect()
}

/// 서버가 맡은 목록의 자리.
pub fn managed_path(operator_dir: &Path) -> PathBuf {
    operator_dir.join("mcp-server-login.json")
}

#[cfg(test)]
#[path = "turn_mcp_tokens_tests.rs"]
mod tests;
