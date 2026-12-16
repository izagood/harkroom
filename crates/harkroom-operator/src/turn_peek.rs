//! 턴 도중 새 글 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/turnPeek.ts` 이식(s21b-3b).
//!
//! claude PostToolUse hook 이 hook 소켓으로 `thread.peek` 을 묻는다. 그 턴의 임대(cause = 턴을 띄운 글)로 앵커 스레드를
//! 정하고, 커서 뒤 **사람** 글만 돌려준다. 권한 판정이 아니라 알림이다 — 실패·임대 없음·서버 무응답은 전부 「실을 글 없음」.
//!
//! - 앵커는 인자로 받지 않는다(서버의 cause 글에서 정한다). 인자는 `sinceSeq` 뿐이다.
//! - 커서는 실은 글이 아니라 **본 글**까지 민다. 턴 커서는 500개까지(오래된 것부터 버림), 계정 표는 5분 캐시.
//! - `caller` 는 cause 글 작성자의 글인가(security F1) — 그 사람만 방향을 바꿀 수 있다. cause 가 에이전트 자신의 글이면 없음.
//! - 이 모듈은 I/O 를 하지 않는다 — GET 은 부르는 쪽이 `get` 으로 준다. 잠금은 I/O 사이에 쥐지 않는다.

use crate::turn_leases::TurnLease;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub const THREAD_PEEK_TOOL: &str = "thread.peek";
pub const PEEK_MAX_POSTS: usize = 10;
pub const PEEK_POST_CHARS: usize = 2_000;
pub const PEEK_TOTAL_CHARS: usize = 8_000;
const CURSOR_MAX: usize = 500;
const ACCOUNTS_TTL_MS: u64 = 5 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekPost {
    pub seq: i64,
    pub handle: String,
    pub body: String,
    pub caller: bool,
    /// 이 턴의 일을 넘긴 위임자(에이전트)의 부름인가(V6) — 사람 글이면 늘 `false`.
    pub delegator: bool,
}

#[derive(Clone)]
struct Cursor {
    channel_id: String,
    anchor: String,
    seq: i64,
    caller_id: Option<String>,
    /// 원인 글이 나에게 건 위임 글일 때 그 글을 쓴 계정(V6). 사람인지는 실을 때 계정 표로 가른다.
    delegator_id: Option<String>,
}

#[derive(Clone)]
struct Who {
    human: bool,
    handle: String,
}

#[derive(Default)]
struct State {
    cursors: HashMap<String, Cursor>,
    order: VecDeque<String>,
    accounts: HashMap<String, (u64, HashMap<String, Who>)>,
}

/// 도는 턴에 위임자의 부름도 끼울지(V6) — 기본 켬. 값이 없거나 비었으면 켜고, 있으면 `on` 일 때만 켠다
/// (`off` 도, 모르는 낱말도 끈다 — 끄려다 잘못 적은 값이 켬으로 읽히지 않게).
pub const PEEK_DELEGATOR_ENV: &str = "HARKROOM_PEEK_DELEGATOR";

pub fn delegator_enabled(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), None | Some("" | "on"))
}

/// 위임 글(`meta.kind = "delegation"`)의 `meta.delegation.<key>` 목록에 `agent_id` 가 있는가.
/// 이 칸들은 서버가 `agent.call` 을 받아 적는다 — 본문 글자로도, 글쓴이가 넘기는 값으로도 만들 수 없다.
fn delegation_lists(row: &Value, key: &str, agent_id: &str) -> bool {
    let Some(meta) = row.get("meta") else {
        return false;
    };
    meta.get("kind").and_then(Value::as_str) == Some("delegation")
        && meta
            .get("delegation")
            .and_then(|d| d.get(key))
            .and_then(Value::as_array)
            .is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some(agent_id)))
}

/// 위임 글이고 **지금 열린** 담당(`meta.delegation.open`)에 `agent_id` 가 있는가 — 뒤에 온 글은 이것으로만 본다.
fn delegates_to(row: &Value, agent_id: &str) -> bool {
    delegation_lists(row, "open", agent_id)
}

/// 이 턴을 띄운 글이 `agent_id` 에게 건 위임이었나 — 열린 담당이거나, 세울 때 적힌 담당(`meta.delegation.assigned`)이다.
/// 위임자가 같은 담당을 다시 부르면 서버는 앞 위임을 대체로 닫으며 `open` 을 비운다. 그때도 「이 턴의 일을 넘긴 이」는
/// 그대로여야 하므로 닫혀도 안 비워지는 `assigned` 를 함께 본다. 그 칸이 없는 옛 서버에서는 `open` 만 본다(전과 같다).
fn assigned_to(row: &Value, agent_id: &str) -> bool {
    delegates_to(row, agent_id) || delegation_lists(row, "assigned", agent_id)
}

pub struct TurnPeek {
    state: Mutex<State>,
    delegator: bool,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
}

/// 에이전트 자격으로 서버에 GET — 200 이 아니면 Err.
pub type Get<'a> = &'a dyn Fn(&str, &str) -> Result<Value, String>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `encodeURIComponent` 과 같은 집합.
fn enc(s: &str) -> String {
    crate::turn_leases::encode_component(s)
}

/// 앞 `n` 글자(UTF-16 이 아니라 char 단위 — TS 와 다를 수 있는 곳은 서로게이트 쌍뿐이다).
fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

impl TurnPeek {
    pub fn new(now: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        TurnPeek {
            state: Mutex::new(State::default()),
            delegator: false,
            now: Box::new(now),
        }
    }

    /// 위임자의 부름도 싣는다(V6).
    pub fn with_delegator(mut self, on: bool) -> Self {
        self.delegator = on;
        self
    }

    pub fn system() -> Self {
        Self::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0)
        })
        .with_delegator(delegator_enabled(
            std::env::var(PEEK_DELEGATOR_ENV).ok().as_deref(),
        ))
    }

    fn accounts_of(&self, agent_id: &str, get: Get) -> Result<HashMap<String, Who>, String> {
        let now = (self.now)();
        if let Some((at, by)) = lock(&self.state).accounts.get(agent_id)
            && now.saturating_sub(*at) < ACCOUNTS_TTL_MS
        {
            return Ok(by.clone());
        }
        let body = get(agent_id, "/accounts")?;
        let mut by = HashMap::new();
        for a in body
            .get("accounts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(id) = a.get("id").and_then(Value::as_str) {
                let handle = a.get("handle").and_then(Value::as_str).unwrap_or("unknown");
                by.insert(
                    id.to_string(),
                    Who {
                        human: a.get("kind").and_then(Value::as_str) == Some("human"),
                        handle: handle.to_string(),
                    },
                );
            }
        }
        lock(&self.state)
            .accounts
            .insert(agent_id.to_string(), (now, by.clone()));
        Ok(by)
    }

    /// 그 턴의 앵커 스레드에서 커서 뒤 사람 글. 임대가 없거나 다른 에이전트의 것이면 빈 목록.
    pub fn peek(
        &self,
        runner_id: &str,
        agent_id: &str,
        cause: Option<&str>,
        lease: Option<&TurnLease>,
        since_seq: i64,
        get: Get,
    ) -> Result<Vec<PeekPost>, String> {
        let Some(cause) = cause.filter(|c| !c.is_empty()) else {
            return Ok(vec![]);
        };
        match lease {
            Some(l) if l.agent_id == agent_id => {}
            _ => return Ok(vec![]),
        }
        let key = format!("{runner_id}:{cause}");
        let known = lock(&self.state).cursors.get(&key).cloned();
        let cur = match known {
            Some(c) => c,
            None => {
                let m = get(agent_id, &format!("/messages/{}", enc(cause)))?;
                let (Some(ch), Some(id)) = (
                    m.get("channelId").and_then(Value::as_str),
                    m.get("id").and_then(Value::as_str),
                ) else {
                    return Ok(vec![]);
                };
                let anchor = m.get("threadRootId").and_then(Value::as_str).unwrap_or(id);
                let caller_id = m
                    .get("authorId")
                    .and_then(Value::as_str)
                    .filter(|a| *a != agent_id)
                    .map(str::to_string);
                // 위임자는 원인 글에서만 정한다 — 이 턴이 그 위임 글로 떴을 때만 「이 일을 넘긴 이」가 분명하다.
                let delegator_id = caller_id
                    .clone()
                    .filter(|_| self.delegator && assigned_to(&m, agent_id));
                let c = Cursor {
                    channel_id: ch.to_string(),
                    anchor: anchor.to_string(),
                    seq: since_seq.max(0),
                    caller_id,
                    delegator_id,
                };
                let mut st = lock(&self.state);
                if !st.cursors.contains_key(&key) {
                    if st.cursors.len() >= CURSOR_MAX
                        && let Some(old) = st.order.pop_front()
                    {
                        st.cursors.remove(&old);
                    }
                    st.order.push_back(key.clone());
                }
                st.cursors.insert(key.clone(), c.clone());
                c
            }
        };
        let page = get(
            agent_id,
            &format!(
                "/channels/{}/messages?thread={}&since={}&limit=50",
                enc(&cur.channel_id),
                enc(&cur.anchor),
                cur.seq
            ),
        )?;
        let list = if page.is_array() {
            page.as_array()
        } else {
            page.get("messages").and_then(Value::as_array)
        };
        let mut rows: Vec<(i64, &Value)> = list
            .into_iter()
            .flatten()
            .filter_map(|r| r.get("seq").and_then(Value::as_i64).map(|s| (s, r)))
            .filter(|(s, _)| *s > cur.seq)
            .collect();
        rows.sort_by_key(|(s, _)| *s);
        let Some(&(last, _)) = rows.last() else {
            return Ok(vec![]);
        };
        if let Some(c) = lock(&self.state).cursors.get_mut(&key) {
            c.seq = c.seq.max(last);
        }
        let by = self.accounts_of(agent_id, get)?;
        let mut out = Vec::new();
        let mut total = 0usize;
        for (seq, r) in rows {
            let deleted = r
                .get("deletedAt")
                .is_some_and(|d| !d.is_null() && d != false && d != "");
            let author = r.get("authorId").and_then(Value::as_str);
            if r.get("kind").and_then(Value::as_str) != Some("user") || deleted {
                continue;
            }
            let Some(author) = author.filter(|a| *a != agent_id) else {
                continue;
            };
            let Some(who) = by.get(author) else {
                continue;
            };
            // 사람 글은 전처럼 모두. 에이전트 글은 이 턴의 일을 넘긴 위임자가 나에게 건 위임 글만(V6).
            let delegator = !who.human
                && cur.delegator_id.as_deref() == Some(author)
                && delegates_to(r, agent_id);
            if !who.human && !delegator {
                continue;
            }
            let body = clip(
                r.get("body").and_then(Value::as_str).unwrap_or(""),
                PEEK_POST_CHARS,
            );
            let len = body.chars().count();
            if out.len() >= PEEK_MAX_POSTS || total + len > PEEK_TOTAL_CHARS {
                break;
            }
            total += len;
            out.push(PeekPost {
                seq,
                handle: who.handle.clone(),
                body,
                caller: who.human && cur.caller_id.as_deref() == Some(author),
                delegator,
            });
        }
        Ok(out)
    }

    /// 처리했으면 응답, 아니면 None. `thread.peek` 만 받는다 — hook 소켓이 아니면 `hook_only`.
    #[allow(clippy::too_many_arguments)]
    pub fn maybe_handle(
        &self,
        runner_id: &str,
        agent_id: &str,
        req: &RunnerLinkRequest,
        kind: RunnerLinkKind,
        lease: Option<&TurnLease>,
        get: Get,
        log: &dyn Fn(&str),
    ) -> Option<RunnerLinkResponse> {
        let RunnerLinkRequest::McpRequest {
            id, payload, cause, ..
        } = req
        else {
            return None;
        };
        let call = tool_call(payload)?;
        if call
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            != Some(THREAD_PEEK_TOOL)
        {
            return None;
        }
        let rpc_id = call.get("id").cloned().unwrap_or(Value::Null);
        let reply = |v: Value| RunnerLinkResponse::McpResponse {
            id: id.clone(),
            messages: vec![tool_result(rpc_id.clone(), &v)],
        };
        if kind != RunnerLinkKind::Hook {
            return Some(reply(json!({"posts": [], "error": {
                "code": "hook_only", "message": "thread.peek is answered only on the hook link"}})));
        }
        let since = call
            .get("params")
            .and_then(|p| p.get("arguments"))
            .and_then(|a| a.get("sinceSeq"))
            .and_then(Value::as_f64)
            .filter(|f| f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0)
            .map(|f| f as i64)
            .unwrap_or(0);
        match self.peek(runner_id, agent_id, cause.as_deref(), lease, since, get) {
            Ok(posts) => {
                let posts: Vec<Value> = posts
                    .into_iter()
                    .map(|p| {
                        let mut v = json!({"seq": p.seq, "handle": p.handle, "body": p.body, "caller": p.caller});
                        if p.delegator {
                            v["delegator"] = Value::Bool(true);
                        }
                        v
                    })
                    .collect();
                Some(reply(json!({ "posts": posts })))
            }
            Err(e) => {
                log(&format!("thread.peek: 실패 — {e}"));
                Some(reply(json!({"posts": []})))
            }
        }
    }
}

/// JSON-RPC `tools/call` 이면 그 호출.
pub fn tool_call(payload: &Value) -> Option<&Value> {
    (payload.get("method").and_then(Value::as_str) == Some("tools/call")
        && payload.get("params").is_some_and(Value::is_object))
    .then_some(payload)
}

pub fn tool_result(id: Value, value: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": value.to_string()}]}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn lease(agent: &str) -> TurnLease {
        TurnLease {
            lease_id: "L".into(),
            token: "t".into(),
            agent_id: agent.into(),
        }
    }

    fn accounts() -> Value {
        json!({"accounts": [
            {"id": "h1", "kind": "human", "handle": "jaebin"},
            {"id": "h2", "kind": "human", "handle": "other"},
            {"id": "ag", "kind": "agent", "handle": "bot"}
        ]})
    }

    fn msgs(rows: Value) -> impl Fn(&str, &str) -> Result<Value, String> {
        move |_a: &str, path: &str| {
            if path.starts_with("/messages/") {
                Ok(json!({"id": "c1", "channelId": "ch", "threadRootId": "root", "authorId": "h1"}))
            } else if path == "/accounts" {
                Ok(accounts())
            } else {
                Ok(json!({"messages": rows.clone()}))
            }
        }
    }

    #[test]
    fn no_lease_or_other_agent_is_empty() {
        let p = TurnPeek::new(|| 0);
        let g = msgs(json!([]));
        assert!(
            p.peek("r", "ag", Some("c1"), None, 0, &g)
                .unwrap()
                .is_empty()
        );
        let l = lease("other");
        assert!(
            p.peek("r", "ag", Some("c1"), Some(&l), 0, &g)
                .unwrap()
                .is_empty()
        );
        let l = lease("ag");
        assert!(p.peek("r", "ag", None, Some(&l), 0, &g).unwrap().is_empty());
    }

    #[test]
    fn only_human_user_posts_and_caller_flag_and_cursor() {
        let p = TurnPeek::new(|| 0);
        let rows = json!([
            {"seq": 5, "kind": "user", "authorId": "h2", "body": "멈춰"},
            {"seq": 3, "kind": "user", "authorId": "h1", "body": "a\nb"},
            {"seq": 4, "kind": "user", "authorId": "ag", "body": "me"},
            {"seq": 6, "kind": "system", "authorId": "h1", "body": "sys"},
            {"seq": 7, "kind": "user", "authorId": "h1", "body": "gone", "deletedAt": "2026-01-01"},
            {"seq": 2, "kind": "user", "authorId": "h1", "body": "old"}
        ]);
        let g = msgs(rows);
        let l = lease("ag");
        let out = p.peek("r", "ag", Some("c1"), Some(&l), 2, &g).unwrap();
        assert_eq!(
            out,
            vec![
                PeekPost {
                    seq: 3,
                    handle: "jaebin".into(),
                    body: "a\nb".into(),
                    caller: true,
                    delegator: false,
                },
                PeekPost {
                    seq: 5,
                    handle: "other".into(),
                    body: "멈춰".into(),
                    caller: false,
                    delegator: false,
                },
            ]
        );
        // 커서가 본 글(7)까지 밀렸다 — 같은 행을 다시 싣지 않는다.
        assert!(
            p.peek("r", "ag", Some("c1"), Some(&l), 0, &g)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn anchor_from_cause_and_self_cause_has_no_caller() {
        let p = TurnPeek::new(|| 0);
        let seen = RefCell::new(Vec::<String>::new());
        let g = |_a: &str, path: &str| -> Result<Value, String> {
            seen.borrow_mut().push(path.to_string());
            if path.starts_with("/messages/") {
                Ok(json!({"id": "c 1", "channelId": "ch", "authorId": "ag"}))
            } else if path == "/accounts" {
                Ok(accounts())
            } else {
                Ok(json!([{"seq": 1, "kind": "user", "authorId": "h1", "body": "x"}]))
            }
        };
        let l = lease("ag");
        let out = p.peek("r", "ag", Some("c 1"), Some(&l), 0, &g).unwrap();
        assert!(!out[0].caller);
        let s = seen.borrow();
        assert_eq!(s[0], "/messages/c%201");
        assert_eq!(s[1], "/channels/ch/messages?thread=c%201&since=0&limit=50");
    }

    #[test]
    fn clips_and_caps() {
        let p = TurnPeek::new(|| 0);
        let long = "가".repeat(PEEK_POST_CHARS + 5);
        let rows: Vec<Value> = (1..=12)
            .map(|i| json!({"seq": i, "kind": "user", "authorId": "h1", "body": if i == 1 { long.clone() } else { "x".into() }}))
            .collect();
        let g = msgs(Value::Array(rows));
        let l = lease("ag");
        let out = p.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
        assert_eq!(out.len(), PEEK_MAX_POSTS);
        assert_eq!(out[0].body.chars().count(), PEEK_POST_CHARS + 1);
        assert!(out[0].body.ends_with('…'));
    }

    #[test]
    fn handle_is_hook_only_and_errors_are_empty() {
        let p = TurnPeek::new(|| 0);
        let req = RunnerLinkRequest::McpRequest {
            id: "q".into(),
            payload: json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "thread.peek", "arguments": {}}}),
            cause: Some("c1".into()),
            cwd: None,
            turn_id: None,
            command_files: None,
        };
        let l = lease("ag");
        let bad = |_: &str, _: &str| -> Result<Value, String> { Err("down".into()) };
        let text = |r: RunnerLinkResponse| match r {
            RunnerLinkResponse::McpResponse { messages, .. } => messages[0]["result"]["content"][0]
                ["text"]
                .as_str()
                .unwrap()
                .to_string(),
            other => panic!("{other:?}"),
        };
        let r = p
            .maybe_handle(
                "r",
                "ag",
                &req,
                RunnerLinkKind::Bridge,
                Some(&l),
                &bad,
                &|_| {},
            )
            .unwrap();
        assert!(text(r).contains("hook_only"));
        let r = p
            .maybe_handle(
                "r",
                "ag",
                &req,
                RunnerLinkKind::Hook,
                Some(&l),
                &bad,
                &|_| {},
            )
            .unwrap();
        assert_eq!(text(r), r#"{"posts":[]}"#);
        let other = RunnerLinkRequest::McpRequest {
            id: "q".into(),
            payload: json!({"method": "tools/call", "params": {"name": "message.read"}}),
            cause: None,
            cwd: None,
            turn_id: None,
            command_files: None,
        };
        assert!(
            p.maybe_handle(
                "r",
                "ag",
                &other,
                RunnerLinkKind::Hook,
                Some(&l),
                &bad,
                &|_| {}
            )
            .is_none()
        );
    }

    fn delegation_world(cause_meta: Value) -> impl Fn(&str, &str) -> Result<Value, String> {
        move |_a: &str, path: &str| {
            if path.starts_with("/messages/") {
                Ok(
                    json!({"id": "c1", "channelId": "ch", "threadRootId": "root",
                          "authorId": "lead", "meta": cause_meta.clone()}),
                )
            } else if path == "/accounts" {
                Ok(json!({"accounts": [
                    {"id": "h1", "kind": "human", "handle": "jaebin"},
                    {"id": "lead", "kind": "agent", "handle": "lead"},
                    {"id": "peer", "kind": "agent", "handle": "peer"},
                    {"id": "ag", "kind": "agent", "handle": "bot"}
                ]}))
            } else {
                let d = |to: &str| json!({"kind": "delegation", "delegation": {"open": [to]}});
                Ok(json!({"messages": [
                    {"seq": 1, "kind": "user", "authorId": "lead", "body": "call", "meta": d("ag")},
                    {"seq": 2, "kind": "user", "authorId": "lead", "body": "plain"},
                    {"seq": 3, "kind": "user", "authorId": "lead", "body": "to peer", "meta": d("peer")},
                    {"seq": 4, "kind": "user", "authorId": "peer", "body": "other lead", "meta": d("ag")},
                    {"seq": 5, "kind": "user", "authorId": "h1", "body": "human"}
                ]}))
            }
        }
    }

    fn open_to(agent: &str) -> Value {
        json!({"kind": "delegation", "delegation": {"open": [agent]}})
    }

    #[test]
    fn delegator_call_is_carried_only_when_on_and_only_from_the_turns_delegator() {
        let l = lease("ag");
        // 꺼짐(기본): 전과 같다 — 사람 글만.
        let off = TurnPeek::new(|| 0);
        let g = delegation_world(open_to("ag"));
        let out = off.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
        assert_eq!(out.iter().map(|p| p.seq).collect::<Vec<_>>(), vec![5]);
        assert!(!out[0].delegator && !out[0].caller);

        // 켬: 원인 글을 쓴 위임자가 나에게 건 위임 글(1)만 더 실린다 — 보통 글(2)·남에게 건 것(3)·다른 에이전트(4)는 빠진다.
        let on = TurnPeek::new(|| 0).with_delegator(true);
        let out = on.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
        assert_eq!(out.iter().map(|p| p.seq).collect::<Vec<_>>(), vec![1, 5]);
        assert!(out[0].delegator && !out[0].caller);
        assert!(!out[1].delegator);
    }

    #[test]
    fn no_delegator_when_cause_is_not_a_delegation_to_me() {
        let l = lease("ag");
        for meta in [json!({}), open_to("peer"), json!({"kind": "report"})] {
            let on = TurnPeek::new(|| 0).with_delegator(true);
            let g = delegation_world(meta);
            let out = on.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
            assert_eq!(out.iter().map(|p| p.seq).collect::<Vec<_>>(), vec![5]);
        }
    }

    /// 실제 서버 꼴(서버 DB 시험 `agent_call_expect` 가 읽은 그대로): 위임자가 같은 담당을 다시 부르면 앞 위임 글의
    /// `open` 은 비고 `assigned` 는 남는다. `assigned` 가 `None` 이면 그 칸이 없는 옛 서버다.
    struct Recall {
        recalled: std::cell::Cell<bool>,
        cause_kind: &'static str,
        assigned: Option<&'static str>,
    }

    impl Recall {
        fn new(cause_kind: &'static str, assigned: Option<&'static str>) -> Self {
            Recall {
                recalled: std::cell::Cell::new(false),
                cause_kind,
                assigned,
            }
        }

        fn deleg(open: &[&str], assigned: Option<&str>) -> Value {
            let mut d =
                json!({"to": ["bot"], "open": open, "unreachable": [], "closeOn": "report"});
            if let Some(a) = assigned {
                d["assigned"] = json!([a]);
            }
            d
        }

        fn get(&self, path: &str) -> Result<Value, String> {
            if path.starts_with("/messages/") {
                let open: &[&str] = if self.recalled.get() { &[] } else { &["ag"] };
                return Ok(
                    json!({"id": "c1", "channelId": "ch", "threadRootId": "root", "authorId": "lead",
                          "meta": {"kind": self.cause_kind, "delegation": Self::deleg(open, self.assigned)}}),
                );
            }
            if path == "/accounts" {
                return Ok(json!({"accounts": [
                    {"id": "h1", "kind": "human", "handle": "owner"},
                    {"id": "lead", "kind": "agent", "handle": "lead"},
                    {"id": "peer", "kind": "agent", "handle": "peer"},
                    {"id": "ag", "kind": "agent", "handle": "bot"}
                ]}));
            }
            if !self.recalled.get() {
                return Ok(json!({"messages": []}));
            }
            // 다시 부른 뒤: 위임자의 새 위임 글(11) · 다른 에이전트가 나에게 건 위임 글(12) ·
            // 위임자의 글이지만 이미 닫혀 `assigned` 에만 내가 남은 것(13 — 뒤에 온 글은 열린 목록으로만 본다).
            let d = |open: &[&str]| json!({"kind": "delegation", "delegation": Self::deleg(open, Some("ag"))});
            Ok(json!({"messages": [
                {"seq": 11, "kind": "user", "authorId": "lead", "body": "again", "meta": d(&["ag"])},
                {"seq": 12, "kind": "user", "authorId": "peer", "body": "not my lead", "meta": d(&["ag"])},
                {"seq": 13, "kind": "user", "authorId": "lead", "body": "closed one", "meta": d(&[])}
            ]}))
        }
    }

    fn seqs(out: &[PeekPost]) -> Vec<i64> {
        out.iter().map(|p| p.seq).collect()
    }

    #[test]
    fn recall_before_the_first_peek_still_carries_the_delegators_call() {
        let l = lease("ag");
        let w = Recall::new("delegation", Some("ag"));
        // 첫 도구 결과 전에 다시 불렀다 — 첫 peek 때 원인 글의 열린 목록은 이미 비어 있다.
        w.recalled.set(true);
        let on = TurnPeek::new(|| 0).with_delegator(true);
        let g = |_: &str, p: &str| w.get(p);
        let out = on.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
        // 위임자의 새 부름(11)만 — 위임자가 아닌 에이전트의 부름(12)·닫힌 글(13)은 안 끼운다.
        assert_eq!(seqs(&out), vec![11]);
        assert!(out[0].delegator && !out[0].caller);
    }

    #[test]
    fn recall_after_the_first_peek_carries_the_delegators_call() {
        let l = lease("ag");
        let w = Recall::new("delegation", Some("ag"));
        let on = TurnPeek::new(|| 0).with_delegator(true);
        let g = |_: &str, p: &str| w.get(p);
        assert!(
            on.peek("r", "ag", Some("c1"), Some(&l), 0, &g)
                .unwrap()
                .is_empty()
        );
        w.recalled.set(true);
        let out = on.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
        assert_eq!(seqs(&out), vec![11]);
        assert!(out[0].delegator);
    }

    #[test]
    fn emptied_open_list_without_me_assigned_has_no_delegator() {
        let l = lease("ag");
        // 옛 서버(칸 없음) · 남에게 건 위임(`assigned` 에 내가 없음) · 위임 글이 아닌 글 — 모두 위임자 없음.
        for (kind, assigned) in [
            ("delegation", None),
            ("delegation", Some("peer")),
            ("report", Some("ag")),
        ] {
            let w = Recall::new(kind, assigned);
            w.recalled.set(true);
            let on = TurnPeek::new(|| 0).with_delegator(true);
            let g = |_: &str, p: &str| w.get(p);
            let out = on.peek("r", "ag", Some("c1"), Some(&l), 0, &g).unwrap();
            assert!(out.is_empty(), "{kind} {assigned:?}");
        }
        // 꺼져 있으면 담당 칸이 있어도 안 끼운다.
        let w = Recall::new("delegation", Some("ag"));
        w.recalled.set(true);
        let off = TurnPeek::new(|| 0);
        let g = |_: &str, p: &str| w.get(p);
        assert!(
            off.peek("r", "ag", Some("c1"), Some(&l), 0, &g)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn delegator_switch_is_on_unless_set_to_something_else() {
        for v in [None, Some(""), Some("  "), Some("on"), Some(" on ")] {
            assert!(delegator_enabled(v), "{v:?}");
        }
        for v in ["off", " off ", "0", "false", "1", "true", "ON"] {
            assert!(!delegator_enabled(Some(v)), "{v}");
        }
    }
}
