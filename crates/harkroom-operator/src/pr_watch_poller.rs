//! PR 감시 폴러(위임 재설계 P5, 서버 `services/prWatch.ts`) — TS `prWatchPoller.ts` 의 `createPrWatchPoller` 이식.
//!
//! 60초마다 이 오퍼레이터에 **배정된** 에이전트마다 서버에 열린 감시를 묻고(`GET /agent/pr-watches/due`),
//! `pr.status` 와 같은 gh 길(같은 계정 고르기 `GhTokens::token_for`·같은 관문 `PrGate::inspect` 의 고정 칸)로 읽어
//! `POST /agent/pr-watches/:id/status` 로 보낸다. 바뀐 것 가르기·끝내기·깨우기는 전부 서버다.
//!
//! 서버 스위치가 꺼지면 due 가 빈 목록이라 gh 를 부르지 않는다. 감시 하나의 실패는 로그만 남기고 넘긴다 — 오퍼레이터를 죽이지 않는다.
//! 저장소는 서버가 돌려준 감시 행의 것이다(서버가 머지 grant 를 보고 만든 행, 보고 때 다시 본다).
//!
//! 로컬 설정에만 있고 서버가 배정하지 않은 에이전트(지운 계정의 칸이 남은 경우·아직 배정 전)는 **묻지 않는다** — 서버는 그 요청에
//! 403 만 준다. 서버가 배정(`Assign`)을 보내면 그때부터 묻고, 배정을 풀면(`Unassign`) 그만 묻는다.
//!
//! 배정됐는데도 due 에 403 을 받은 에이전트는 **다음 hello 나 배정까지** 묻지 않는다 — 한 줄 로그만 남기고,
//! 서버 링크가 다시 붙거나(hello) 서버가 배정(`Assign`)을 보내 세대가 바뀌면 다시 물어본다.
use crate::forward::{AGENT_HEADER, Transport};
use crate::local_merge::gh_env;
use crate::merge::is_repo;
use crate::op_token::SharedToken;
use crate::pr_gate::{GhToken, PrInspection};
use crate::pr_usable as usable;
use crate::turn_git_pushed::{PUSHES_PATH, is_sha};
use crate::turn_pr_status::{TurnPrStatus, pick_pr_status};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// 폴링 주기(TS `PR_WATCH_POLL_MS`).
pub const PR_WATCH_POLL_MS: u64 = 60_000;
/// 열린 감시 묻기 자리.
pub const PR_WATCHES_DUE_PATH: &str = "/agent/pr-watches/due";

/// 한 tick 동안 읽은 gh 토큰(login → 토큰). tick 이 끝나면 버린다 — 다음 tick 은 다시 읽는다.
/// 성공한 것만 담는다(실패는 감시마다 다시 묻는다).
type TickTokens = HashMap<String, GhToken>;

/// 한 tick 동안 읽은 저장소마다의 공개된 최신 릴리스 태그. 못 읽은 것(`None`)도 담는다 — 다음 tick 에 다시 읽는다.
type TickReleases = HashMap<String, Option<String>>;

/// `PrWatchPoller::compared` 가 담는 수. 넘으면 비우고 다시 센다.
const COMPARED_MAX: usize = 1000;

/// 에이전트 자격의 서버 요청 — (agent id, method, path, JSON 본문) → (status, 본문). Err·status 0 은 닿지 못함.
/// TS 의 `deps.forward(agentId, {type: 'http.forward', …})` 자리다.
pub type AgentHttp =
    Arc<dyn Fn(&str, &str, &str, Option<String>) -> Result<(u16, String), String> + Send + Sync>;

/// TS `PrWatchPollerDeps` 의 Rust 판. `pr` 는 `pr.status` 손잡이와 **같은** `PrGate`·`GhTokens` 다(「처음 본 시각」 공유).
#[derive(Clone)]
pub struct PrWatchPoller {
    pub pr: TurnPrStatus,
    pub http: AgentHttp,
    pub agent_ids: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// 서버가 이 오퍼레이터에 배정한 에이전트인가 — 아니면 due 를 묻지 않는다(로컬 설정에만 남은 칸).
    pub assigned: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
    /// 링크 세대 — 링크가 hello 를 내거나 서버가 배정(`Assign`)을 보낼 때마다 1 오른다([`HelloGeneration`]).
    pub hello: HelloGeneration,
    /// due 에 403 을 받은 에이전트 → 그때의 hello 세대. 세대가 같은 동안은 건너뛴다.
    pub denied: Arc<Mutex<HashMap<String, u64>>>,
    /// `check_usable` 이 이미 견준 것(저장소·머지 커밋·견준 곳 → 들어 있나). 커밋끼리의 답은 바뀌지 않으므로 다시 묻지 않는다.
    /// 태그를 다른 커밋으로 옮기면 다음 릴리스나 재기동까지 옛 답이 남는다. 못 읽은 답은 담지 않는다.
    pub compared: Arc<Mutex<HashMap<String, bool>>>,
}

/// 링크 세대 수. 링크의 hello 손잡이와 배정 프레임 자리가 [`HelloGeneration::bump`] 하고, 폴러는 [`HelloGeneration::get`] 으로 읽는다.
#[derive(Clone, Default)]
pub struct HelloGeneration(Arc<AtomicU64>);

impl HelloGeneration {
    pub fn bump(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    pub fn get(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// `start` 가 돌려주는 손잡이 — `stop` 하면 다음 깨어날 때 고리를 나간다(TS `stop`).
pub struct PrWatchHandle {
    stop: Arc<AtomicBool>,
}

impl PrWatchHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// TS `encodeURIComponent` — 영숫자와 `-_.!~*'()` 만 그대로.
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 실제 서버로 가는 `AgentHttp` — `bridge.rs` `server_post` 와 같은 머리(오퍼레이터 토큰 + 에이전트 머리)로 이 커뮤니티 서버에 보낸다.
/// 러너 REST 허용 목록을 거치지 않는 오퍼레이터 자체 요청이다.
pub fn agent_http(
    transport: Arc<dyn Transport>,
    base_url: String,
    token: SharedToken,
) -> AgentHttp {
    Arc::new(move |agent_id, method, path, body| {
        let url = format!("{}{}", base_url.trim_end_matches('/'), path);
        let mut headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", token.get()),
            ),
            (AGENT_HEADER.to_string(), agent_id.to_string()),
        ];
        if body.is_some() {
            headers.push(("content-type".to_string(), "application/json".to_string()));
        }
        let r = transport.send(method, &url, &headers, body.map(String::into_bytes))?;
        Ok((r.status, r.body))
    })
}

/// GitHub `commits/{sha}/pulls` 의 답에서 이 저장소의 `branch` 에서 연 PR 번호. 열린 것이 먼저, 그다음 번호가 큰 것.
fn pr_of_branch(stdout: &str, repo: &str, branch: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(stdout).ok()?;
    v.as_array()?
        .iter()
        .filter(|p| {
            p.pointer("/head/ref").and_then(Value::as_str) == Some(branch)
                && p.pointer("/head/repo/full_name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.eq_ignore_ascii_case(repo))
        })
        .filter_map(|p| {
            let open = p.get("state").and_then(Value::as_str) == Some("open");
            Some((open, p.get("number")?.as_u64()?))
        })
        .max()
        .map(|(_, n)| n)
}

fn panic_text(e: &(dyn std::any::Any + Send)) -> String {
    e.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| e.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

impl PrWatchPoller {
    /// TS `http` — 닿지 못했거나 status 0 이면 None. 본문이 JSON 이 아니면 Null.
    fn http(
        &self,
        agent_id: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Option<(u16, Value)> {
        let (status, text) =
            (self.http)(agent_id, method, path, body.map(|b| b.to_string())).ok()?;
        if status == 0 {
            return None;
        }
        Some((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    /// 이 저장소를 읽을 gh 환경. 계정 고르기는 `GhTokens::token_for` 와 같다 — 같은 tick 에서 이미 읽은 계정이면 `gh auth token` 을 다시
    /// 띄우지 않는다. 못 고르면 코드.
    fn env_for(
        &self,
        repo: &str,
        tokens: &mut TickTokens,
    ) -> Result<Vec<(String, String)>, String> {
        let (login, why) = self
            .pr
            .tokens
            .login_for(repo)
            .map_err(|f| f.code.to_string())?;
        let tok = match tokens.get(&login) {
            Some(t) => t.clone(),
            None => {
                let t = self
                    .pr
                    .tokens
                    .token_for_login(&login, &why)
                    .map_err(|f| f.code.to_string())?;
                tokens.insert(login, t.clone());
                t
            }
        };
        Ok(gh_env(&self.pr.home, Some(&tok.token)))
    }

    /// 위임에 이은 push 의 PR 번호를 찾아 알린다(서버 `core/pr_link.rs`, 스위치 `HARKROOM_PR_LINK`). 같은 저장소의 같은 브랜치에서 연
    /// PR 만 본다 — 포크의 같은 이름 브랜치는 아니다. 아직 없으면 아무것도 보내지 않는다(서버가 다음에 다시 준다).
    fn find_pr(&self, agent_id: &str, p: &Value, tokens: &mut TickTokens) {
        let s = |k: &str| p.get(k).and_then(Value::as_str);
        let (Some(id), Some(repo), Some(branch), Some(head)) = (
            s("id"),
            s("repo").filter(|r| is_repo(r)),
            s("branch").filter(|b| crate::push::is_branch(b)),
            s("head").filter(|h| is_sha(h)),
        ) else {
            return;
        };
        let env = match self.env_for(repo, tokens) {
            Ok(e) => e,
            Err(code) => {
                (self.log)(&format!("pr.watch: {repo} gh 계정 없음({code})"));
                return;
            }
        };
        let args = [
            "api".to_string(),
            format!("repos/{repo}/commits/{head}/pulls"),
        ];
        let r = (self.pr.gate.gh)(&args, &env);
        if r.code != 0 {
            (self.log)(&format!("pr.watch: {repo} 커밋의 PR 읽기 실패"));
            return;
        }
        let Some(number) = pr_of_branch(&r.stdout, repo, branch) else {
            return;
        };
        let path = format!("{PUSHES_PATH}/{}/pr", encode_component(id));
        match self.http(agent_id, "POST", &path, Some(json!({ "number": number }))) {
            Some((s, _)) if s < 400 => {}
            r => {
                let s = r.map_or("unreachable".to_string(), |(s, _)| s.to_string());
                (self.log)(&format!("pr.watch: {repo}#{number} 잇기 실패({s})"));
            }
        }
    }

    /// 머지된 PR 이 서버나 릴리스에 들었는지 GitHub 에서 읽어 알린다(서버 `core/pr_usable.rs`, 스위치 `HARKROOM_PR_USABLE`).
    /// 못 읽은 칸은 빼고 보낸다 — 서버는 그 자리를 「모름」으로 적는다. 부르는 곳은 GitHub API 의 그 저장소뿐이다.
    fn check_usable(
        &self,
        agent_id: &str,
        u: &Value,
        tokens: &mut TickTokens,
        releases: &mut TickReleases,
    ) {
        let s = |k: &str| u.get(k).and_then(Value::as_str);
        let (Some(id), Some(repo), Some(number)) = (
            s("id"),
            s("repo").filter(|r| is_repo(r)),
            u.get("number")
                .and_then(Value::as_u64)
                .filter(|n| (1..=999_999_999).contains(n)),
        ) else {
            return;
        };
        let env = match self.env_for(repo, tokens) {
            Ok(e) => e,
            Err(code) => {
                (self.log)(&format!("pr.usable: {repo} gh 계정 없음({code})"));
                return;
            }
        };
        let get = |path: String| -> Option<Value> {
            let r = (self.pr.gate.gh)(&["api".to_string(), format!("repos/{repo}/{path}")], &env);
            (r.code == 0)
                .then(|| serde_json::from_str(&r.stdout).ok())
                .flatten()
        };
        let contains = |sha: &str, at: &str| -> Option<bool> {
            let seen = || self.compared.lock().unwrap_or_else(|e| e.into_inner());
            let key = format!("{repo} {sha} {at}");
            if let Some(has) = seen().get(&key) {
                return Some(*has);
            }
            let has = usable::contains(&get, sha, at)?;
            let mut seen = seen();
            if seen.len() >= COMPARED_MAX {
                seen.clear();
            }
            seen.insert(key, has);
            Some(has)
        };
        let mut body = json!({});
        let mut sha = s("mergeSha").filter(|h| is_sha(h)).map(str::to_owned);
        let mut to = (true, true);
        if sha.is_none()
            && let Some((m, server, release)) = usable::merged(&get, number, u.get("paths"))
        {
            body["merged"] = json!({"sha": m, "server": server, "release": release});
            sha = Some(m);
            to = (server, release);
        }
        if let Some(sha) = &sha {
            if to.0
                && let Some(c) = s("serverCommit").filter(|c| is_sha(c))
                && let Some(has) = contains(sha, c)
            {
                body["server"] = json!({"commit": c, "has": has});
            }
            if to.1
                && u.get("release") == Some(&Value::Bool(true))
                && let Some(tag) = releases
                    .entry(repo.to_owned())
                    .or_insert_with(|| {
                        get("releases/latest".into()).and_then(|r| usable::published(&r))
                    })
                    .clone()
                && let Some(has) = contains(sha, &format!("refs/tags/{tag}"))
            {
                body["release"] = json!({"tag": tag, "has": has});
            }
        }
        let path = format!("/agent/pr-usable/{}", encode_component(id));
        match self.http(agent_id, "POST", &path, Some(body)) {
            Some((s, _)) if s < 400 => {}
            r => {
                let s = r.map_or("unreachable".to_string(), |(s, _)| s.to_string());
                (self.log)(&format!("pr.usable: {repo}#{number} 보고 실패({s})"));
            }
        }
    }

    /// TS `pollOne` — 감시 하나. 모양이 틀리면 조용히 넘기고, gh·보고 실패는 로그만.
    fn poll_one(&self, agent_id: &str, w: &Value, tokens: &mut TickTokens) {
        let (Some(id), Some(repo), Some(n)) = (
            w.get("id").and_then(Value::as_str),
            w.get("repo").and_then(Value::as_str),
            w.get("number").and_then(Value::as_f64),
        ) else {
            return;
        };
        // TS `Number.isInteger` — 5.0 도 정수다. gh 에 넘길 수 있는 양의 정수만.
        if !is_repo(repo) || n.fract() != 0.0 || !(1.0..=999_999_999.0).contains(&n) {
            return;
        }
        let number = n as u64;
        let env = match self.env_for(repo, tokens) {
            Ok(e) => e,
            Err(code) => {
                (self.log)(&format!("pr.watch: {repo}#{number} gh 계정 없음({code})"));
                return;
            }
        };
        let (pr, queue, verdict) = match self.pr.gate.inspect(repo, number, &env, None, false) {
            PrInspection::Ok {
                pr, queue, verdict, ..
            } => (pr, queue, verdict),
            PrInspection::ViewFailed(_) => {
                (self.log)(&format!("pr.watch: {repo}#{number} gh pr view 실패"));
                return;
            }
        };
        let Some(picked) = pick_pr_status(&pr) else {
            return;
        };
        let mut body = json!({"state": picked["state"], "headRefOid": picked["headRefOid"], "checks": picked["checks"]});
        // 머지 상태 — 필수 체크가 다 통과한 때·충돌이 난 때를 서버가 이것으로 안다. 모르는 값은 서버가 버린다.
        if let Some(m) = picked["mergeStateStatus"].as_str() {
            body["mergeState"] = json!(m);
            // `UNSTABLE` 만으로는 필수 체크가 통과했는지 모른다 — 필수 체크를 읽어 본 머지 관문의 답을 같이 싣는다.
            if m == "UNSTABLE"
                && let Some(v) = &verdict
            {
                body["requiredPassed"] = json!(v.why.is_none());
            }
        }
        // 큐 칸 — 큐 정보를 읽었을 때만 싣는다(열린 PR 에서만 읽힌다. 못 읽으면 칸이 없고 서버는 큐 판정을 하지 않는다).
        // 큐를 쓰는 브랜치인데 큐 밖이면 마지막으로 빠진 까닭도 읽어 싣는다 — 빠졌다고 판정하고 줄을 세우는 것은 서버다.
        if let Some(q) = &queue {
            body["inQueue"] = json!(q.in_queue);
            if q.enabled
                && !q.in_queue
                && let Some(reason) = self.pr.gate.removed_reason(repo, number, &env)
            {
                body["queueRemovedReason"] = json!(reason);
            }
        }
        let path = format!("/agent/pr-watches/{}/status", encode_component(id));
        match self.http(agent_id, "POST", &path, Some(body)) {
            Some((s, _)) if s < 400 => {}
            r => {
                let s = r.map_or("unreachable".to_string(), |(s, _)| s.to_string());
                (self.log)(&format!("pr.watch: {repo}#{number} 보고 실패({s})"));
            }
        }
    }

    /// TS `tick` — 에이전트마다 due 를 묻고 감시마다 읽어 보고한다. 어떤 실패도 밖으로 내지 않는다.
    /// (TS 의 `running` 겹침 막기는 `start` 의 한 스레드가 차례로 부르므로 따로 두지 않는다.)
    pub fn tick(&self) {
        let mut tokens = TickTokens::new();
        let mut releases = TickReleases::new();
        let generation = self.hello.get();
        for agent_id in (self.agent_ids)() {
            if !(self.assigned)(&agent_id) {
                continue;
            }
            if self
                .denied
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&agent_id)
                == Some(&generation)
            {
                continue;
            }
            let (watches, pushes, usable) =
                match self.http(&agent_id, "GET", PR_WATCHES_DUE_PATH, None) {
                    Some((200, v)) => {
                        let list = |k: &str| v.get(k).and_then(Value::as_array).cloned();
                        match list("watches") {
                            // `pushes` 는 서버 스위치가 켜졌고 찾을 것이 있을 때만 온다.
                            // `usable` 도 같다(스위치 `HARKROOM_PR_USABLE`).
                            Some(w) => (
                                w,
                                list("pushes").unwrap_or_default(),
                                list("usable").unwrap_or_default(),
                            ),
                            None => continue,
                        }
                    }
                    Some((403, _)) => {
                        self.denied
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(agent_id.clone(), generation);
                        (self.log)(&format!(
                            "pr.watch: 에이전트 {agent_id} due 403 — 다음 hello·배정까지 건너뜀"
                        ));
                        continue;
                    }
                    _ => continue,
                };
            for w in &watches {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.poll_one(&agent_id, w, &mut tokens)
                }));
                if let Err(e) = r {
                    let id = w.get("id").map_or("undefined".to_string(), |v| match v {
                        Value::String(s) => s.clone(),
                        v => v.to_string(),
                    });
                    (self.log)(&format!(
                        "pr.watch: 감시 {id} 실패 — {}",
                        panic_text(e.as_ref())
                    ));
                }
            }
            for p in &pushes {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.find_pr(&agent_id, p, &mut tokens)
                }));
                if let Err(e) = r {
                    (self.log)(&format!(
                        "pr.watch: PR 찾기 실패 — {}",
                        panic_text(e.as_ref())
                    ));
                }
            }
            for u in &usable {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.check_usable(&agent_id, u, &mut tokens, &mut releases)
                }));
                if let Err(e) = r {
                    (self.log)(&format!(
                        "pr.usable: 확인 실패 — {}",
                        panic_text(e.as_ref())
                    ));
                }
            }
        }
    }

    /// TS `start` — 주기마다 `tick`. 첫 tick 은 한 주기 뒤다(setInterval). 스레드 하나가 차례로 돌아 겹치지 않는다.
    pub fn start(self) -> PrWatchHandle {
        self.start_every(Duration::from_millis(PR_WATCH_POLL_MS))
    }

    fn start_every(self, every: Duration) -> PrWatchHandle {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("pr-watch-poller".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(every);
                    if flag.load(Ordering::SeqCst) {
                        return;
                    }
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick()));
                }
            });
        if let Err(e) = spawned {
            eprintln!("pr.watch: 폴러 스레드를 못 띄웠다 — {e}");
        }
        PrWatchHandle { stop }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_merge::ExecResult;
    use crate::pr_gate::{GhTokens, PrGate};
    use std::collections::HashMap;
    use std::sync::Mutex;

    // PR 감시 폴러(P5) — due 가 비면 gh 를 부르지 않고, 읽은 고정 칸을 보고하고, 한 감시의 실패로 멈추지 않는다.
    // TS `test/prWatchPoller.test.ts` 이식.
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REPO: &str = "example-org/example-repo";

    type Seen = Arc<Mutex<Vec<String>>>;
    /// (agent, method, path, body)
    type Forwards = Arc<Mutex<Vec<(String, String, String, Option<String>)>>>;

    struct T {
        poller: PrWatchPoller,
        forwards: Forwards,
        execs: Seen,
        logs: Seen,
    }

    fn res(code: i32, out: &str, err: &str) -> ExecResult {
        ExecResult {
            code,
            stdout: out.into(),
            stderr: err.into(),
        }
    }

    fn setup(due: Value, view_fails: bool) -> T {
        setup_with_queue(due, view_fails, None)
    }

    /// `queue`: (큐를 쓰는 브랜치인가, 큐 안인가, 마지막으로 빠진 까닭). None 이면 큐 정보를 못 읽는다(전과 같다).
    fn setup_with_queue(
        due: Value,
        view_fails: bool,
        queue: Option<(bool, bool, Option<&'static str>)>,
    ) -> T {
        setup_with(due, view_fails, queue, "CLEAN", None)
    }

    /// `merge`: GitHub 의 머지 상태. `required`: 실패한 체크 하나 말고 통과한 필수 체크가 있나 — None 이면 필수 체크를 못 읽는다.
    fn setup_with(
        due: Value,
        view_fails: bool,
        queue: Option<(bool, bool, Option<&'static str>)>,
        merge: &'static str,
        required: Option<bool>,
    ) -> T {
        let execs: Seen = Arc::default();
        let logs: Seen = Arc::default();
        let forwards: Forwards = Arc::default();
        let script = move |args: &[String]| -> ExecResult {
            match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
                (Some("auth"), _) => res(0, "tok\n", ""),
                (Some("pr"), Some("view")) if view_fails => res(1, "", "boom"),
                (Some("pr"), Some("view")) => res(
                    0,
                    &json!({"state": "OPEN", "isDraft": false, "headRefOid": SHA, "baseRefName": "main",
                        "mergeStateStatus": merge,
                        "statusCheckRollup": [{"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS"}]})
                    .to_string(),
                    "",
                ),
                (Some("api"), Some("graphql")) => {
                    let joined = args.join(" ");
                    if let Some(required) = required
                        && joined.contains("isRequired")
                    {
                        let node = |name: &str, conclusion: &str, required: bool| {
                            json!({"__typename": "CheckRun", "name": name, "status": "COMPLETED", "conclusion": conclusion, "isRequired": required})
                        };
                        let nodes = [node("test", "SUCCESS", required), node("mac", "CANCELLED", false)];
                        return res(
                            0,
                            &json!({"data": {"repository": {"pullRequest": {"commits": {"nodes": [{"commit": {"oid": SHA,
                                "statusCheckRollup": {"contexts": {"pageInfo": {"hasNextPage": false}, "nodes": nodes}}}}]}}}}})
                            .to_string(),
                            "",
                        );
                    }
                    match queue {
                        Some((enabled, inside, _)) if joined.contains("isMergeQueueEnabled") => res(
                            0,
                            &json!({"data": {"repository": {"pullRequest": {"id": "PR_1",
                                "isMergeQueueEnabled": enabled, "isInMergeQueue": inside, "mergeQueueEntry": null}}}})
                            .to_string(),
                            "",
                        ),
                        Some((_, _, why)) if joined.contains("REMOVED_FROM_MERGE_QUEUE_EVENT") => {
                            let nodes = why.map_or(json!([]), |w| json!([{"reason": w}]));
                            res(
                                0,
                                &json!({"data": {"repository": {"pullRequest": {"timelineItems": {"nodes": nodes}}}}})
                                    .to_string(),
                                "",
                            )
                        }
                        _ => res(1, "", "unexpected"),
                    }
                }
                _ => res(1, "", "unexpected"),
            }
        };
        let script = Arc::new(script);
        let (e1, e2, s1, s2) = (execs.clone(), execs.clone(), script.clone(), script);
        let gate = PrGate {
            gh: Arc::new(move |args: &[String], _e: &[(String, String)]| {
                e1.lock().unwrap().push(args.join(" "));
                s1(args)
            }),
            now: Arc::new(|| 1_000),
            first_seen: Arc::new(Mutex::new(HashMap::new())),
            sleep: Arc::new(|_| {}),
        };
        let tokens = GhTokens {
            exec: Arc::new(move |_f: &str, args: &[String], _e: &[(String, String)]| {
                e2.lock().unwrap().push(args.join(" "));
                s2(args)
            }),
            gh_path: "/usr/bin/gh".into(),
            home: "/home/x".into(),
            gh_user_for: Arc::new(|r: &str| {
                r.starts_with("example-org/")
                    .then(|| ("alice".to_string(), "example-org/*".to_string()))
            }),
        };
        let f = forwards.clone();
        let http: AgentHttp = Arc::new(move |agent, method, path, body| {
            f.lock()
                .unwrap()
                .push((agent.into(), method.into(), path.into(), body));
            if method == "GET" {
                Ok((200, json!({"watches": due}).to_string()))
            } else {
                Ok((200, json!({"changed": true, "state": "done"}).to_string()))
            }
        });
        let l = logs.clone();
        T {
            poller: PrWatchPoller {
                pr: TurnPrStatus {
                    gate,
                    tokens,
                    home: "/home/x".into(),
                },
                http,
                agent_ids: Arc::new(|| vec!["a1".to_string()]),
                assigned: Arc::new(|_| true),
                log: Arc::new(move |line: &str| l.lock().unwrap().push(line.into())),
                hello: HelloGeneration::default(),
                denied: Arc::default(),
                compared: Arc::default(),
            },
            forwards,
            execs,
            logs,
        }
    }

    /// 머지된 PR 하나를 물으면 저장소의 GitHub 경로만 읽고, 못 읽은 칸은 빼고 알린다.
    #[test]
    fn a_merged_pull_request_is_checked_against_the_server_and_the_release() {
        let at = "b".repeat(40);
        let ask = |draft: bool, compare_ok: bool| {
            let mut t = setup(json!([]), false);
            let (f, at1) = (t.forwards.clone(), at.clone());
            t.poller.http = Arc::new(move |agent, method, path, body| {
                f.lock()
                    .unwrap()
                    .push((agent.into(), method.into(), path.into(), body));
                Ok((200, json!({"watches": [], "usable": [{"id": "u1", "repo": REPO, "number": 7, "serverCommit": at1, "release": true,
                    "paths": {"server": ["srv/"], "release": ["app/"]}}]}).to_string()))
            });
            let e = t.execs.clone();
            t.poller.pr.gate.gh = Arc::new(move |args: &[String], _e: &[(String, String)]| {
                e.lock().unwrap().push(args.join(" "));
                let p = args[1].strip_prefix(&format!("repos/{REPO}/")).unwrap();
                let v = match p {
                    "pulls/7" => json!({"merged": true, "merge_commit_sha": SHA}),
                    "releases/latest" => {
                        json!({"draft": draft, "prerelease": false, "tag_name": "v2"})
                    }
                    p if p.starts_with("pulls/7/files") => {
                        json!([{"filename": "srv/a"}, {"filename": "app/b"}])
                    }
                    p if p.starts_with("compare/") && compare_ok => {
                        json!({"status": if p.contains("...refs/tags/v2?") { "ahead" } else { "behind" }})
                    }
                    _ => return res(1, "", "boom"),
                };
                res(0, &v.to_string(), "")
            });
            t.poller.tick();
            let fw = t.forwards.lock().unwrap();
            let post = fw.iter().find(|f| f.1 == "POST").unwrap();
            assert_eq!(post.2, "/agent/pr-usable/u1");
            serde_json::from_str::<Value>(post.3.as_ref().unwrap()).unwrap()
        };
        let merged = json!({"sha": SHA, "server": true, "release": true});
        let server = json!({"commit": at, "has": false});
        assert_eq!(
            ask(false, true),
            json!({"merged": merged, "server": server, "release": {"tag": "v2", "has": true}})
        );
        assert_eq!(ask(true, true), json!({"merged": merged, "server": server}));
        assert_eq!(ask(false, false), json!({ "merged": merged }));
    }

    /// 최신 릴리스는 한 바퀴에 저장소마다 한 번만 읽고, 이미 견준 것은 다음 바퀴에도 다시 묻지 않는다. 못 읽은 것은 다시 묻는다.
    #[test]
    fn a_waiting_pull_request_costs_few_github_calls() {
        let at = "b".repeat(40);
        for (ok, first, second) in [(true, 3, 1), (false, 5, 5)] {
            let mut t = setup(json!([]), false);
            let one = |id: &str, n: u64| json!({"id": id, "repo": REPO, "number": n, "mergeSha": SHA, "serverCommit": at, "release": true});
            let due = json!({"watches": [], "usable": [one("u1", 7), one("u2", 8)]}).to_string();
            t.poller.http = Arc::new(move |_, _, _, _| Ok((200, due.clone())));
            let e = t.execs.clone();
            t.poller.pr.gate.gh = Arc::new(move |args: &[String], _e: &[(String, String)]| {
                e.lock().unwrap().push(args.join(" "));
                if args[1].ends_with("releases/latest") {
                    let r = json!({"draft": false, "prerelease": false, "tag_name": "v2"});
                    res(0, &r.to_string(), "")
                } else if ok {
                    res(0, r#"{"status":"behind"}"#, "")
                } else {
                    res(1, "", "boom")
                }
            });
            let calls = || {
                t.poller.tick();
                std::mem::take(&mut *t.execs.lock().unwrap())
                    .iter()
                    .filter(|c| c.starts_with("api "))
                    .count()
            };
            assert_eq!((calls(), calls()), (first, second), "compare ok: {ok}");
        }
    }

    fn one_watch() -> Value {
        json!([{"id": "w1", "repo": REPO, "number": 7, "head": SHA, "until": "checks"}])
    }

    #[test]
    fn empty_due_calls_no_gh() {
        let t = setup(json!([]), false);
        t.poller.tick();
        assert!(t.execs.lock().unwrap().is_empty());
        let paths: Vec<String> = t
            .forwards
            .lock()
            .unwrap()
            .iter()
            .map(|f| f.2.clone())
            .collect();
        assert_eq!(paths, vec![PR_WATCHES_DUE_PATH.to_string()]);
    }

    #[test]
    fn reads_each_watch_and_posts_fixed_fields() {
        let t = setup(one_watch(), false);
        t.poller.tick();
        let fw = t.forwards.lock().unwrap();
        let post = fw.iter().find(|f| f.1 == "POST").expect("POST 없음");
        assert_eq!(post.0, "a1");
        assert_eq!(post.2, "/agent/pr-watches/w1/status");
        let body: Value = serde_json::from_str(post.3.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"state": "OPEN", "headRefOid": SHA, "mergeState": "CLEAN", "checks": [{"name": "test", "conclusion": "SUCCESS"}]})
        );
        // pr.status 와 같은 gh 길 — 서버가 준 저장소로 `gh pr view`.
        assert!(
            t.execs
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.contains(&format!("pr view 7 -R {REPO}")))
        );
    }

    fn posted(t: &T) -> Value {
        let fw = t.forwards.lock().unwrap();
        let post = fw.iter().find(|f| f.1 == "POST").expect("POST 없음");
        serde_json::from_str(post.3.as_deref().unwrap()).unwrap()
    }

    fn graphql_calls(t: &T, needle: &str) -> usize {
        t.execs
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("api graphql") && c.contains(needle))
            .count()
    }

    /// `UNSTABLE` 이면 필수 체크가 통과했는지를 싣는다 — 필수 체크가 없거나 못 읽으면 통과가 아니다. 다른 상태에는 칸이 없다.
    #[test]
    fn unstable_says_whether_the_required_checks_passed() {
        for (required, passed) in [(Some(true), true), (Some(false), false), (None, false)] {
            let t = setup_with(one_watch(), false, None, "UNSTABLE", required);
            t.poller.tick();
            let body = posted(&t);
            assert_eq!(body["mergeState"], "UNSTABLE");
            assert_eq!(body["requiredPassed"], passed, "{required:?}");
        }
        for merge in ["CLEAN", "UNKNOWN", "BLOCKED"] {
            let t = setup_with(one_watch(), false, None, merge, Some(true));
            t.poller.tick();
            assert!(posted(&t).get("requiredPassed").is_none(), "{merge}");
        }
    }

    /// 큐 정보를 읽었으면 `inQueue` 를 싣는다. 큐 안이면 까닭은 묻지 않는다.
    #[test]
    fn in_queue_is_reported_without_asking_for_a_reason() {
        let t = setup_with_queue(one_watch(), false, Some((true, true, Some("old reason"))));
        t.poller.tick();
        let body = posted(&t);
        assert_eq!(body["inQueue"], true);
        assert_eq!(body["mergeState"], "CLEAN");
        assert!(body.get("queueRemovedReason").is_none());
        assert_eq!(graphql_calls(&t, "REMOVED_FROM_MERGE_QUEUE_EVENT"), 0);
    }

    /// 큐를 쓰는 브랜치인데 큐 밖 — `inQueue: false` 와 마지막으로 빠진 까닭. 까닭이 없으면 칸을 싣지 않는다.
    #[test]
    fn out_of_queue_carries_the_last_removal_reason() {
        let t = setup_with_queue(
            one_watch(),
            false,
            Some((true, false, Some("failed checks"))),
        );
        t.poller.tick();
        let body = posted(&t);
        assert_eq!(body["inQueue"], false);
        assert_eq!(body["queueRemovedReason"], "failed checks");
        assert_eq!(graphql_calls(&t, "REMOVED_FROM_MERGE_QUEUE_EVENT"), 1);

        let t = setup_with_queue(one_watch(), false, Some((true, false, None)));
        t.poller.tick();
        let body = posted(&t);
        assert_eq!(body["inQueue"], false);
        assert!(body.get("queueRemovedReason").is_none());
    }

    /// 큐를 안 쓰는 브랜치 — 칸은 싣되(서버는 큐 감시에만 쓴다) 까닭을 읽으러 gh 를 더 부르지 않는다.
    #[test]
    fn branch_without_a_queue_asks_for_no_reason() {
        let t = setup_with_queue(one_watch(), false, Some((false, false, Some("x"))));
        t.poller.tick();
        assert_eq!(posted(&t)["inQueue"], false);
        assert_eq!(graphql_calls(&t, "REMOVED_FROM_MERGE_QUEUE_EVENT"), 0);
    }

    /// 큐 정보를 못 읽으면 칸이 없다 — 서버는 큐 판정을 하지 않는다(전과 같은 보고).
    #[test]
    fn unreadable_queue_info_sends_no_queue_field() {
        let t = setup(one_watch(), false);
        t.poller.tick();
        let body = posted(&t);
        assert!(body.get("inQueue").is_none() && body.get("queueRemovedReason").is_none());
    }

    /// 같은 계정의 토큰은 tick 하나에 한 번만 읽는다 — 감시·에이전트가 여럿이어도. 다음 tick 은 다시 읽는다.
    #[test]
    fn gh_token_is_read_once_per_login_per_tick() {
        let mut t = setup(
            json!([
                {"id": "w1", "repo": REPO, "number": 7},
                {"id": "w2", "repo": REPO, "number": 8},
                {"id": "w3", "repo": "example-org/other-repo", "number": 9},
            ]),
            false,
        );
        t.poller.agent_ids = Arc::new(|| vec!["a1".to_string(), "a2".to_string()]);
        let count = |t: &T, head: &str| {
            t.execs
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with(head))
                .count()
        };
        t.poller.tick();
        assert_eq!(count(&t, "auth token -u alice"), 1);
        assert_eq!(count(&t, "pr view"), 6, "감시마다 PR 은 그대로 읽는다");
        assert_eq!(
            t.forwards
                .lock()
                .unwrap()
                .iter()
                .filter(|f| f.1 == "POST")
                .count(),
            6
        );
        t.poller.tick();
        assert_eq!(
            count(&t, "auth token -u alice"),
            2,
            "tick 을 넘겨 쥐지 않는다"
        );
    }

    /// 토큰을 못 읽으면 담아 두지 않는다 — 감시마다 다시 묻고 감시마다 기록한다(전과 같다).
    #[test]
    fn gh_token_failure_is_not_cached() {
        let mut t = setup(
            json!([
                {"id": "w1", "repo": REPO, "number": 7},
                {"id": "w2", "repo": REPO, "number": 8},
                {"id": "w3", "repo": "other-org/repo", "number": 9},
            ]),
            false,
        );
        let execs = t.execs.clone();
        t.poller.pr.tokens.exec =
            Arc::new(move |_f: &str, args: &[String], _e: &[(String, String)]| {
                execs.lock().unwrap().push(args.join(" "));
                res(1, "", "no oauth token found for alice")
            });
        t.poller.tick();
        let auth = t
            .execs
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("auth token"))
            .count();
        assert_eq!(auth, 2);
        let logs = t.logs.lock().unwrap();
        assert_eq!(
            logs.iter()
                .filter(|l| l.contains("gh 계정 없음(gh_user_not_logged_in)"))
                .count(),
            2
        );
        assert_eq!(
            logs.iter()
                .filter(|l| l.contains("gh 계정 없음(no_gh_user)"))
                .count(),
            1
        );
        assert!(!t.forwards.lock().unwrap().iter().any(|f| f.1 == "POST"));
    }

    #[test]
    fn gh_failure_only_logs_and_moves_on() {
        let t = setup(one_watch(), true);
        t.poller.tick();
        assert!(!t.forwards.lock().unwrap().iter().any(|f| f.1 == "POST"));
        assert!(t.logs.lock().unwrap().iter().any(|l| l.contains("실패")));
    }

    #[test]
    fn bad_rows_are_skipped_and_ids_are_encoded() {
        let t = setup(
            json!([
                {"id": "x", "repo": "../etc", "number": 7},
                {"id": "y", "repo": REPO, "number": 1.5},
                {"id": "a/b c", "repo": REPO, "number": 7},
            ]),
            false,
        );
        t.poller.tick();
        let fw = t.forwards.lock().unwrap();
        let posts: Vec<&str> = fw
            .iter()
            .filter(|f| f.1 == "POST")
            .map(|f| f.2.as_str())
            .collect();
        assert_eq!(posts, vec!["/agent/pr-watches/a%2Fb%20c/status"]);
    }

    #[test]
    fn report_failure_and_unreachable_server_only_log() {
        let mut t = setup(one_watch(), false);
        t.poller.http = Arc::new(|_a, method, _p, _b| {
            if method == "GET" {
                Ok((200, json!({"watches": one_watch()}).to_string()))
            } else {
                Err("down".into())
            }
        });
        t.poller.tick();
        assert!(
            t.logs
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("보고 실패(unreachable)"))
        );
        // due 가 닿지 않으면 gh 를 부르지 않는다.
        let t = setup(one_watch(), false);
        let mut p = t.poller.clone();
        p.http = Arc::new(|_a, _m, _p, _b| Ok((0, String::new())));
        p.tick();
        assert!(t.execs.lock().unwrap().is_empty());
    }

    #[test]
    fn start_ticks_on_interval_and_stops() {
        let t = setup(json!([]), false);
        let h = t.poller.clone().start_every(Duration::from_millis(5));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while t.forwards.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        h.stop();
        assert!(!t.forwards.lock().unwrap().is_empty());
    }

    /// due 403 을 받은 에이전트는 다음 hello 까지 묻지 않고(로그 한 줄), 다른 에이전트는 그대로 묻는다. hello 세대가 바뀌면 다시 묻는다.
    #[test]
    fn denied_agent_is_skipped_until_next_hello() {
        let mut t = setup(json!([]), false);
        let f = t.forwards.clone();
        t.poller.http = Arc::new(move |agent, method, path, body| {
            f.lock()
                .unwrap()
                .push((agent.into(), method.into(), path.into(), body));
            if agent == "gone" {
                Ok((403, json!({"error": "forbidden"}).to_string()))
            } else {
                Ok((200, json!({"watches": []}).to_string()))
            }
        });
        t.poller.agent_ids = Arc::new(|| vec!["gone".to_string(), "a1".to_string()]);
        let asked = |t: &T, who: &str| {
            t.forwards
                .lock()
                .unwrap()
                .iter()
                .filter(|(a, m, p, _)| a == who && m == "GET" && p == PR_WATCHES_DUE_PATH)
                .count()
        };
        t.poller.tick();
        t.poller.tick();
        t.poller.tick();
        assert_eq!(
            asked(&t, "gone"),
            1,
            "403 뒤에는 같은 hello 세대 동안 묻지 않는다"
        );
        assert_eq!(asked(&t, "a1"), 3, "다른 에이전트는 그대로 묻는다");
        let logs = t.logs.lock().unwrap().clone();
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("gone") && logs[0].contains("403"));
        t.poller.hello.bump();
        t.poller.tick();
        assert_eq!(asked(&t, "gone"), 2, "hello 세대가 바뀌면 다시 묻는다");
        t.poller.tick();
        assert_eq!(asked(&t, "gone"), 2);
        assert_eq!(t.logs.lock().unwrap().len(), 2);
    }

    /// 서버가 준 push 는 같은 저장소의 같은 브랜치에서 연 PR 로만 잇는다. PR 이 아직 없으면 아무것도 보내지 않는다.
    #[test]
    fn a_push_is_linked_to_the_pull_request_of_its_branch() {
        let pr = |n: u64, state: &str, branch: &str, repo: &str| json!({"number": n, "state": state, "head": {"ref": branch, "repo": {"full_name": repo}}});
        let ask = |pulls: Value| {
            let mut t = setup(json!([]), false);
            let f = t.forwards.clone();
            t.poller.http = Arc::new(move |agent, method, path, body| {
                f.lock()
                    .unwrap()
                    .push((agent.into(), method.into(), path.into(), body));
                Ok((
                    200,
                    json!({"watches": [], "pushes": [{"id": "p1", "repo": REPO, "branch": "feat/x", "head": SHA}]}).to_string(),
                ))
            });
            let e = t.execs.clone();
            t.poller.pr.gate.gh = Arc::new(move |args: &[String], _e: &[(String, String)]| {
                e.lock().unwrap().push(args.join(" "));
                res(0, &pulls.to_string(), "")
            });
            t.poller.tick();
            assert!(
                t.execs
                    .lock()
                    .unwrap()
                    .contains(&format!("api repos/{REPO}/commits/{SHA}/pulls"))
            );
            let fw = t.forwards.lock().unwrap();
            fw.iter()
                .find(|f| f.1 == "POST")
                .map(|f| (f.2.clone(), f.3.clone().unwrap()))
        };
        let linked = |n: u64| {
            Some((
                "/agent/pushes/p1/pr".to_string(),
                json!({ "number": n }).to_string(),
            ))
        };
        assert_eq!(
            ask(json!([
                pr(9, "closed", "feat/x", REPO),
                pr(7, "open", "feat/x", REPO),
                pr(8, "open", "feat/y", REPO),
                pr(10, "open", "feat/x", "someone/fork"),
            ])),
            linked(7)
        );
        assert_eq!(ask(json!([pr(9, "closed", "feat/x", REPO)])), linked(9));
        assert_eq!(ask(json!([])), None);
        assert_eq!(ask(json!({"message": "Not Found"})), None);
    }

    #[test]
    fn encode_matches_encode_uri_component() {
        assert_eq!(encode_component("w-1_.!~*'()"), "w-1_.!~*'()");
        assert_eq!(encode_component("a/b?c#é"), "a%2Fb%3Fc%23%C3%A9");
    }

    /// 로컬 설정에만 남은 에이전트(지운 계정·배정 전)는 hello 세대가 바뀌어도 묻지 않는다 — 서버 로그에 403 이 쌓이지 않는다.
    /// 서버가 배정하면 그 tick 부터 묻고, 배정이 풀리면 다시 묻지 않는다.
    #[test]
    fn unassigned_local_agent_is_never_asked() {
        let mut t = setup(json!([]), false);
        let f = t.forwards.clone();
        t.poller.http = Arc::new(move |agent, method, path, body| {
            f.lock()
                .unwrap()
                .push((agent.into(), method.into(), path.into(), body));
            if agent == "gone" {
                Ok((403, json!({"error": "forbidden"}).to_string()))
            } else {
                Ok((200, json!({"watches": []}).to_string()))
            }
        });
        t.poller.agent_ids = Arc::new(|| vec!["gone".to_string(), "a1".to_string()]);
        let assigned: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec!["a1".to_string()]));
        let a = assigned.clone();
        t.poller.assigned = Arc::new(move |id| a.lock().unwrap().iter().any(|x| x == id));
        let asked = |t: &T, who: &str| {
            t.forwards
                .lock()
                .unwrap()
                .iter()
                .filter(|(a, m, p, _)| a == who && m == "GET" && p == PR_WATCHES_DUE_PATH)
                .count()
        };
        t.poller.tick();
        t.poller.hello.bump();
        t.poller.tick();
        t.poller.hello.bump();
        t.poller.tick();
        assert_eq!(asked(&t, "gone"), 0, "배정되지 않은 에이전트는 묻지 않는다");
        assert_eq!(asked(&t, "a1"), 3, "배정된 에이전트는 그대로 묻는다");
        assert!(t.logs.lock().unwrap().is_empty(), "403 로그도 없다");
        // 배정되면 묻는다.
        assigned.lock().unwrap().push("gone".to_string());
        t.poller.tick();
        assert_eq!(asked(&t, "gone"), 1);
        // 배정이 풀리면(예: 에이전트를 지워 서버가 unassign 을 보냄) 다시 묻지 않는다.
        assigned.lock().unwrap().retain(|x| x != "gone");
        t.poller.hello.bump();
        t.poller.tick();
        assert_eq!(asked(&t, "gone"), 1);
    }
}
