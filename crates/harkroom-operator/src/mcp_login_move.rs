//! 서버 로그인으로 옮긴 MCP 도구의 **기기 쪽 옛 로그인**을 치운다.
//!
//! 이 기기의 주인이 「서버 로그인 사용」을 켠 도구를 서버에 주기적으로 묻고(`GET /operator/mcp-logins`), 그 도구마다
//! 갱신 멈춤 → 공급자에 취소 요청 → 기록 삭제 → 서버에 알림(`POST /operator/mcp-logins/cleared`)을 한다. 꺼져 있던 기기는 다시 떴을 때 한다.
//!
//! - 서버의 답을 들을 때까지, 그리고 옮긴 도구는 갱신하지 않는다([`Gate`]). 꺼져 있던 기기의 갱신이 서버의 새 로그인을 밀어내지 않게 한다.
//! - 옮긴 것을 아는 도구는 기기 로그인을 시작하지 않는다. 아직 모르면 시작한다 — 옮긴 것이었으면 답을 들은 뒤 치운다.
//! - 이 길이 없는 서버(404)는 옮긴 것이 없다는 뜻이다 — 지금처럼 기기가 갱신한다.
//! - 취소가 반만 된 채 사람이 서버 로그인을 끄면 마저 지우고 알린다 — 갱신되지 않는 로그인을 쓸 수 있는 것처럼 남기지 않는다.
//! - 취소 요청을 공급자가 받았다는 것(`accepted`)은 토큰이 죽었다는 뜻이 아니다.
use crate::forward::Transport;
use crate::mcp_oauth::{Asked, McpOAuth, Moved};
use crate::turn_mcp_tokens::{SERVER_LOGIN_NAMES, TurnMcpTokens};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PATH: &str = "/operator/mcp-logins";
const CLEARED_PATH: &str = "/operator/mcp-logins/cleared";
const EVERY: Duration = Duration::from_secs(20);
/// 이 길이 없는 서버에는 드물게 묻는다.
const EVERY_ABSENT: Duration = Duration::from_secs(300);
/// 공급자에 닿지 못하면 이만큼 해 보고 기록을 지운다.
const REVOKE_TRIES: u32 = 3;

#[derive(Default)]
enum Known {
    /// 아직 답을 못 들었다.
    #[default]
    No,
    Names(BTreeSet<String>),
}

/// 어느 도구의 갱신을 멈출지.
#[derive(Default)]
pub struct Gate(Mutex<Known>);

impl Gate {
    pub fn holds(&self, name: &str) -> bool {
        SERVER_LOGIN_NAMES.contains(&name)
            && match &*self.0.lock().unwrap_or_else(|p| p.into_inner()) {
                Known::No => true,
                Known::Names(s) => s.contains(name),
            }
    }

    /// 옮긴 것을 아는가. 아직 답을 못 들었으면 거짓이다 — 서버에 닿지 못하는 동안 기기 로그인까지 막지 않는다.
    pub fn moved(&self, name: &str) -> bool {
        matches!(&*self.0.lock().unwrap_or_else(|p| p.into_inner()), Known::Names(s) if s.contains(name))
    }

    /// 갱신과 기기 로그인 시작이 이 판단을 따르게 한다.
    pub fn attach(self: &Arc<Self>, oauth: &McpOAuth) {
        let (held, moved) = (Arc::clone(self), Arc::clone(self));
        oauth.set_held(Box::new(move |name| held.holds(name)));
        oauth.set_moved(Box::new(move |name| moved.moved(name)));
    }

    fn set(&self, names: BTreeSet<String>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Known::Names(names);
    }
}

/// (메서드, 경로, 본문) → (상태, 본문). 이 오퍼레이터의 자격으로 서버를 부른다.
pub type Http = Box<dyn Fn(&str, &str, Option<String>) -> Result<(u16, String), String> + Send>;
/// 공급자에 취소를 부탁한다.
pub type Revoker = Box<dyn Fn(&str, &Map<String, Value>) -> Asked + Send>;

pub fn http(
    transport: Arc<dyn Transport>,
    base_url: String,
    token: crate::op_token::SharedToken,
) -> Http {
    Box::new(move |method, path, body| {
        let url = format!("{}{}", base_url.trim_end_matches('/'), path);
        let mut h = vec![(
            "authorization".to_string(),
            format!("Bearer {}", token.get()),
        )];
        if body.is_some() {
            h.push(("content-type".to_string(), "application/json".to_string()));
        }
        let r = transport.send(method, &url, &h, body.map(String::into_bytes))?;
        Ok((r.status, r.body))
    })
}

pub struct Mover {
    pub gate: Arc<Gate>,
    pub oauth: Arc<McpOAuth>,
    pub turn: Arc<TurnMcpTokens>,
    pub http: Http,
    pub revoke: Revoker,
    tries: HashMap<String, u32>,
    /// 취소가 됐거나 반만 된 채 기록이 남은 이름. 지운 것을 확인해야 뺀다.
    partly: BTreeSet<String>,
}

impl Mover {
    pub fn new(
        gate: Arc<Gate>,
        oauth: Arc<McpOAuth>,
        turn: Arc<TurnMcpTokens>,
        http: Http,
        revoke: Revoker,
    ) -> Self {
        Self {
            gate,
            oauth,
            turn,
            http,
            revoke,
            tries: HashMap::new(),
            partly: BTreeSet::new(),
        }
    }

    /// 한 번 묻고 치운다. 다음까지 기다릴 시간을 준다.
    pub fn tick(&mut self) -> Duration {
        let (status, text) = match (self.http)("GET", PATH, None) {
            Ok(r) => r,
            Err(_) => return EVERY,
        };
        if status == 404 {
            self.finish_partly(&BTreeSet::new());
            self.gate.set(self.partly.clone());
            return if self.partly.is_empty() {
                EVERY_ABSENT
            } else {
                EVERY
            };
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let names = |k: &str| -> Option<BTreeSet<String>> {
            Some(
                v.get(k)?
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|n| SERVER_LOGIN_NAMES.contains(n))
                    .map(str::to_string)
                    .collect(),
            )
        };
        let (200, Some(moved), Some(ask)) = (status, names("moved"), names("ask")) else {
            return EVERY;
        };
        self.finish_partly(&moved);
        // 갱신을 먼저 멈춘다. 마저 지우지 못한 것도 막아 둔다 — 풀면 다음에 지울 때 그 사이 새로 한 로그인을 지운다.
        self.gate.set(moved.union(&self.partly).cloned().collect());
        self.tries.retain(|n, _| moved.contains(n));
        for name in &moved {
            self.clear(name, ask.contains(name));
        }
        EVERY
    }

    /// 반만 취소된 채 더는 옮긴 도구가 아니게 된 것을 마저 지운다. 막은 것([`Gate`])을 풀기 전에 부른다 — 그 사이 새로 한 로그인을 지우지 않게.
    /// 지우지 못한 것은 `partly` 에 남아 다음 물음에서 다시 한다.
    fn finish_partly(&mut self, moved: &BTreeSet<String>) {
        let left: Vec<String> = self.partly.difference(moved).cloned().collect();
        for name in left {
            self.tries.insert(name.clone(), REVOKE_TRIES);
            self.clear(&name, false);
        }
    }

    fn clear(&mut self, name: &str, asked: bool) {
        let tries = self.tries.entry(name.to_string()).or_default();
        let last = *tries + 1 >= REVOKE_TRIES;
        // 공급자가 하나라도 취소했다 — 기록이 남아도 온전한 로그인이 아니다.
        let broken = Cell::new(false);
        let revoke = |rec: &Map<String, Value>| {
            let answer = (self.revoke)(name, rec);
            broken.set(matches!(
                answer,
                Asked::Done(true) | Asked::Later { partly: true }
            ));
            answer
        };
        let accepted = match self.oauth.move_away(name, &revoke, last) {
            Ok(Moved::Kept { partly }) => {
                *tries += 1;
                if partly {
                    self.partly.insert(name.to_string());
                }
                return;
            }
            Ok(Moved::Gone { accepted }) => {
                eprintln!("MCP OAuth: {name} 은 서버 로그인을 쓴다 — 이 기기의 로그인을 지웠다");
                Some(accepted)
            }
            Ok(Moved::Nothing) if asked => None,
            Ok(Moved::Nothing) => {
                self.partly.remove(name);
                return;
            }
            Err(e) => {
                eprintln!(
                    "MCP OAuth: {name} 의 로그인을 지우지 못했다 — {}",
                    e.message
                );
                if broken.get() {
                    self.partly.insert(name.to_string());
                }
                return;
            }
        };
        *tries = 0;
        self.partly.remove(name);
        // 주소만 남은 정의도 뺀다 — 하네스가 따로 저장한 로그인으로 붙을 수 있다. 다른 사람의 에이전트는 다음 턴에 되돌아온다.
        self.turn.take_everywhere(name);
        let body = json!({"provider": name, "accepted": accepted}).to_string();
        match (self.http)("POST", CLEARED_PATH, Some(body)) {
            Ok((204, _)) => {}
            // 못 알렸으면 서버가 다음에 다시 묻는다.
            r => eprintln!(
                "MCP OAuth: {name} 을 지웠다고 알리지 못했다 — {}",
                r.map_or_else(|e| e, |(s, _)| format!("http_{s}"))
            ),
        }
    }
}

pub fn start(mut m: Mover) {
    let _ = std::thread::Builder::new()
        .name("mcp-login-move".into())
        .spawn(move || {
            loop {
                let wait = m.tick();
                std::thread::sleep(wait);
            }
        });
}

#[cfg(test)]
#[path = "mcp_login_move_tests.rs"]
mod tests;
