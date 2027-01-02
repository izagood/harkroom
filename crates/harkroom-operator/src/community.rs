//! 서버 링크의 배정 배선(s21c-1b-2b) — TS `community.ts` 의 `onFrame`(assign·unassign·agent.restart)·`ownerAccountId`·
//! `notifyRunnerStarted/Exited`·`onRunnerExit` 와 `communities.ts` 의 `runnerDeps` 이식.
//!
//! **TS 와 다른 점**
//! - 배정 처리(MCP 설정 쓰기·OAuth refresh·spawn)는 링크 스레드를 붙잡지 않게 **작업 스레드 하나**에서 차례로 한다. TS 의
//!   `assignsInFlight`(재시작이 앞 assign 을 기다림)는 같은 큐의 순서로 지켜진다 — assign 다음에 온 restart 는 assign 뒤에 돈다.
//! - 러너 종료 사유(`runnerExitReason(tailLines)`)는 serve.rs 가 종료 꼬리로 가려 넘긴다(`runner_log::runner_exit_reason`).
//! - `/operators/self` 의 operator id 를 `operator.json` 에 적는 일(`rememberOperatorId`)은 하지 않는다 — 앱 기본값용이고 아직 TS 몫.
use crate::assignments::{
    AssignOutcome, AssignmentDeps, AssignmentReconciler, Cancel, LocalAgent, OWNER_UNKNOWN, Sig,
    SpawnError, SpawnResult, Task,
};
use crate::forward::Transport;
use crate::local_agents::LocalAgents;
use crate::mcp_config::{
    build_mcp_config, config_lock, read_local_mcp_definitions, remote_def_refs,
    write_agent_mcp_config,
};
use crate::mcp_oauth::McpOAuth;
use crate::runner_link::RunnerLinkServer;
use crate::runners::{RunnerTable, SpawnOutcome, pid_alive};
use crate::turn_mcp_tokens::{ServerManaged, device_names};
use harkroom_proto::p2::{AgentDefinition, OperatorToServerFrame, ServerToOperatorFrame};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// personal 배정이 기다리는 최대 시간 — 붙자마자 온 assign 이 `/operators/self` 답을 기다린다(TS 는 약속을 기다린다).
pub const OWNER_WAIT: Duration = Duration::from_secs(15);

/// `/operators/self` 의 소유자 id — 붙을 때마다 새로 읽는다(TS `selfOwner`). 읽는 중이면 기다린다.
#[derive(Default)]
pub struct OwnerCell {
    st: Mutex<OwnerRead>,
    cv: Condvar,
}

#[derive(Default)]
struct OwnerRead {
    /// 몇 번째 읽기인가 — 다시 붙거나 끊기면 는다. 앞 연결의 늦은 답이 지금 값을 덮지 않게 한다.
    turn: u64,
    /// `None` = 읽는 중, `Some(None)` = 물었지만 모른다.
    answer: Option<Option<String>>,
}

impl OwnerCell {
    /// 새로 읽기 시작 — 그 사이 묻는 쪽은 기다린다.
    /// 돌려주는 번호는 [`Self::set`] 이 견준다.
    pub fn begin(&self) -> u64 {
        let mut g = lock(&self.st);
        g.turn += 1;
        g.answer = None;
        g.turn
    }
    /// 그 번호의 읽기가 아직 지금 것이면 답을 적고 `true`.
    pub fn set(&self, turn: u64, owner: Option<String>) -> bool {
        let mut g = lock(&self.st);
        if g.turn != turn {
            return false;
        }
        g.answer = Some(owner);
        self.cv.notify_all();
        true
    }
    /// 연결이 끊겼다 — 하던 읽기를 그만둔다. 이미 읽은 값은 두고, 읽는 중이었으면 「모른다」로 둔다.
    pub fn stop(&self) {
        let mut g = lock(&self.st);
        g.turn += 1;
        g.answer.get_or_insert(None);
        self.cv.notify_all();
    }
    fn is_current(&self, turn: u64) -> bool {
        lock(&self.st).turn == turn
    }
    /// 답이 오면 그 값, 시한을 넘기면 `None`(모른다 → personal 거절).
    pub fn wait(&self, timeout: Duration) -> Option<String> {
        let g = lock(&self.st);
        let (g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |s| s.answer.is_none())
            .unwrap_or_else(|p| p.into_inner());
        g.answer.clone().flatten()
    }
}

/// 소유자를 못 읽었을 때 다시 묻는 간격 — 마지막 값을 되풀이한다.
const OWNER_RETRY_SECS: [u64; 7] = [1, 2, 4, 8, 16, 32, 60];

/// 소유자를 읽을 때까지 묻는다. 서버의 일시 오류 한 번이 다음 접속 때까지 「주인을 모른다」로 굳지 않게 한다.
/// 읽으면 `on_known`(거절했던 배정을 다시 잰다)을 부르고 끝난다. 다시 붙거나 끊기면 그만둔다 — 그때는 새 읽기의 몫이다.
/// 못 읽은 동안은 「모른다」로 두어 personal 배정을 계속 거절한다.
pub fn read_owner_until_known(
    cell: &OwnerCell,
    turn: u64,
    read: &dyn Fn() -> Option<String>,
    sleep: &dyn Fn(Duration),
    on_known: &dyn Fn(),
) {
    let mut tries = 0;
    loop {
        let owner = read();
        let known = owner.is_some();
        if !cell.set(turn, owner) {
            return;
        }
        if known {
            if tries > 0 {
                eprintln!("이 기기의 소유자를 확인했다 — 거절했던 배정을 다시 본다");
            }
            on_known();
            return;
        }
        let secs = OWNER_RETRY_SECS[tries.min(OWNER_RETRY_SECS.len() - 1)];
        tries += 1;
        eprintln!("이 기기의 소유자를 확인하지 못했다 — {secs}초 뒤 다시 묻는다");
        sleep(Duration::from_secs(secs));
        if !cell.is_current(turn) {
            return;
        }
    }
}

/// TS `readSelf` — `GET <base>/operators/self`. 실패는 `None`(personal 배정 거절).
pub fn read_self(transport: &dyn Transport, base_url: &str, token: &str) -> Option<String> {
    let url = format!("{}/operators/self", base_url.trim_end_matches('/'));
    let headers = [("authorization".to_string(), format!("Bearer {token}"))];
    match transport.send("GET", &url, &headers, None) {
        Ok(r) if (200..300).contains(&r.status) => {
            let v: Value = serde_json::from_str(&r.body).ok()?;
            v.get("ownerAccountId")
                .and_then(Value::as_str)
                .map(str::to_string)
        }
        Ok(r) => {
            eprintln!("/operators/self 실패({}): {base_url}", r.status);
            None
        }
        Err(e) => {
            eprintln!("/operators/self 실패: {e}");
            None
        }
    }
}

/// 로컬 설정의 한 에이전트 칸 → 조정기의 `LocalAgent`. `pool_default` 는 오퍼레이터의 풀 기본값 스위치(뜰 때 한 번 읽은 값)다 —
/// `runnerPool` 을 안 적은 에이전트만 이 값을 따른다.
pub fn local_agent_of(entry: &Value, pool_default: bool) -> LocalAgent {
    let s = |k: &str| entry.get(k).and_then(Value::as_str).map(str::to_string);
    LocalAgent {
        working_dir: s("workingDir"),
        claude_pool: s("claudePool"),
        provider_lane: entry.get("providerLane").cloned(),
        runner: crate::local_agents::runner_kind_of(Some(entry)),
        pool: crate::local_agents::runner_pool_with_default(Some(entry), pool_default),
        auto: crate::local_agents::is_auto(entry),
    }
}

/// 새로 띄운 러너를 서버에 알리는 자리(agent id, runner id).
pub type StartedSink = Box<dyn Fn(&str, &str) + Send + Sync>;

/// 에이전트 id → 뺀 MCP 이름들.
pub type MissingMcp = Arc<Mutex<std::collections::HashMap<String, Vec<String>>>>;

/// TS `runnerDeps` — 실제 러너 표·러너 링크·로컬 설정·MCP 정의에 잇는다.
pub struct SystemDeps {
    pub runners: Arc<RunnerTable>,
    pub link: Arc<RunnerLinkServer>,
    pub local: LocalAgents,
    /// 러너 풀 기본값(뜰 때 읽은 값 + 지금 붙은 서버) — 자동으로 받은 칸을 읽을 때 쓴다.
    pub pool_default: crate::switches::PoolDefault,
    /// 깨움 넘기기 스위치 — 오퍼레이터가 뜰 때 읽은 값(`switches.rs`). 러너에 그대로 넘긴다.
    pub wake_turn: bool,
    /// 지금 안 쓰는 하네스를 여는 플래그 — 위와 같이 읽고 러너에 그대로 넘긴다.
    pub extra_harnesses: bool,
    pub mcp_registry: PathBuf,
    pub claude_config: Option<PathBuf>,
    pub oauth: Arc<McpOAuth>,
    /// 서버가 로그인을 맡은 도구 — 공용 설정에 싣지 않는다(턴마다 따로 받는다).
    pub server_managed: Arc<ServerManaged>,
    /// 에이전트마다 마지막 기동에서 정의가 없어 뺀 MCP 이름 — `on_started` 가 읽는다.
    pub missing_mcp: MissingMcp,
    /// 하네스 MCP 설정 파일을 쓸 폴더(`<root>/operator/mcp`).
    pub mcp_dir: PathBuf,
    pub operator_bin: String,
    /// 러너가 하네스에 넘기는 PATH(로그인 셸 PATH, 못 읽었으면 이 프로세스의 PATH) — avcs MCP 를 실을지 여기서 본다.
    pub harness_path: Option<String>,
    pub owner: Arc<OwnerCell>,
    /// 새로 띄웠으면 서버에 `runner.started` 를 낸다(TS `notifyRunnerStarted`).
    pub on_started: StartedSink,
    /// 스레드 없는 실행 조합 물음(CR5) — 브릿지의 문지기 물음과 같은 길(`GET /agent/exec-combo`).
    pub combo_boot: crate::bridge::ComboBoot,
    /// 앱이 띄운 오퍼레이터인가(`--launch-nonce` 를 받았다) — Claude in Chrome 판정의 첫 조건(s9 G6).
    pub app_launched: bool,
    /// Chrome native host 매니페스트를 찾을 HOME.
    pub home: String,
}

impl AssignmentDeps for SystemDeps {
    fn spawn(
        &self,
        agent_id: &str,
        env: &BTreeMap<String, String>,
        runner_id: &str,
        pick: crate::runner_pick::RunnerPick,
    ) -> Result<SpawnResult, SpawnError> {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        match self
            .runners
            .spawn_runner_with(agent_id, &env, Some(runner_id), pick)
        {
            Ok(SpawnOutcome::Started(r)) => {
                (self.on_started)(agent_id, &r.incarnation_id);
                Ok(SpawnResult {
                    spawned: true,
                    pid: r.pid,
                    runner_id: r.incarnation_id,
                })
            }
            Ok(SpawnOutcome::Existing(r)) => Ok(SpawnResult {
                spawned: false,
                pid: r.pid,
                runner_id: r.incarnation_id,
            }),
            Err(e) if e.starts_with(crate::runners::SPAWN_RETIRING) => Err(SpawnError::Retiring(e)),
            Err(e) => Err(SpawnError::Other(e)),
        }
    }

    fn signal(&self, agent_id: &str, sig: Sig) -> bool {
        match sig {
            Sig::Term => self.runners.kill_runner(agent_id, None).is_some(),
            Sig::Kill => self.runners.force_kill(agent_id),
        }
    }

    fn rust_runner_present(&self) -> bool {
        self.runners.rust_runner_present()
    }
    /// TS `chromeHostAvailable` — 배정마다 다시 잰다(확장을 깔면 오퍼레이터 재시작 없이 따라간다).
    fn chrome_host(&self) -> bool {
        crate::chrome_host::chrome_host_on_disk(self.app_launched, &self.home)
    }
    /// node 러너를 띄울 수 있는가 — node 러너 프로그램이 있고(앱 번들은 싣지 않는다), 그것이 물려받는 PATH(이 프로세스의
    /// PATH)에 실행할 수 있는 `node` 가 있는가(s9). 프로그램이 없으면 PATH 를 볼 것도 없다.
    fn node_present(&self) -> bool {
        self.runners.node_runner_present() && node_on_path(std::env::var_os("PATH").as_deref())
    }
    /// 러너와 같은 풀 해석(`harkroom-accounts::claude_account_use`, L3c-3e) — 러너 env 는 이 프로세스 env 위에 얹히므로 같은 env 로 잰다.
    /// HOME 을 모르면 닫힌 쪽(`Unreadable`).
    fn claude_account_use(
        &self,
        agent_id: &str,
        forced_pool: Option<&str>,
    ) -> crate::runner_pick::AccountUse {
        let Ok(home) = std::env::var("HOME") else {
            return crate::runner_pick::AccountUse::Unreadable;
        };
        harkroom_accounts::claude_account_use(
            agent_id,
            forced_pool,
            |k| std::env::var(k).ok(),
            std::path::Path::new(&home),
        )
        .into()
    }
    /// 러너가 그 이름으로 강제돼 떴을 때와 같은 env·같은 해석으로 잰다. HOME 을 모르면 거짓.
    fn account_pool_known(&self, harness: harkroom_accounts::AccountHarness, name: &str) -> bool {
        let Ok(home) = std::env::var("HOME") else {
            return false;
        };
        harkroom_accounts::named_pool_known(
            harness,
            name,
            |k| std::env::var(k).ok(),
            std::path::Path::new(&home),
        )
    }
    fn combo_boot(&self, agent_id: &str) -> Result<crate::assignments::ComboWant, String> {
        (self.combo_boot)(agent_id)
    }
    fn pool_room(&self, idle_pool_runners: &[String]) -> bool {
        let slots = crate::turn_slots::TurnSlots::process();
        let s = slots.lock().unwrap_or_else(|p| p.into_inner());
        let Some(max) = s.max() else {
            return true;
        };
        // 떠 있지만 아직 턴 칸을 안 잡은 풀 러너도 쓴 칸으로 친다.
        let by = s.by_runner();
        let idle = idle_pool_runners
            .iter()
            .filter(|r| by.get(r.as_str()).copied().unwrap_or(0) == 0)
            .count();
        s.in_use() + idle < max as usize
    }
    fn runner_took_turn(&self, runner_id: &str) -> bool {
        crate::turn_slots::TurnSlots::process()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take_took(runner_id)
    }

    fn is_alive(&self, agent_id: &str) -> bool {
        self.runners
            .records()
            .iter()
            .any(|r| r.agent_id == agent_id && pid_alive(r.pid))
    }

    fn list_runners(&self) -> Vec<Value> {
        crate::hello::announce_of(&self.runners)
            .into_iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect()
    }

    fn link_expect(&self, runner_id: &str, agent_id: &str, secret: &str) {
        self.link.expect(runner_id, agent_id, secret);
    }

    fn link_forget(&self, runner_id: &str) {
        self.link.forget(runner_id);
    }

    fn wake_turn(&self) -> bool {
        self.wake_turn
    }

    fn extra_harnesses(&self) -> bool {
        self.extra_harnesses
    }

    fn command_hook(&self) -> bool {
        self.local
            .read_config()
            .is_ok_and(|c| c.get("commandHook") == Some(&Value::Bool(true)))
    }

    fn post_tool_hook(&self) -> bool {
        self.local
            .read_config()
            .map_or(true, |c| c.get("postToolHook") != Some(&Value::Bool(false)))
    }

    fn operator_owner_id(&self) -> Option<String> {
        self.owner.wait(OWNER_WAIT)
    }

    fn auto_consent(
        &self,
        definition: &AgentDefinition,
        had: Option<LocalAgent>,
    ) -> Option<LocalAgent> {
        let id = definition.agent_id.as_str();
        if definition.line_pools.is_empty() {
            self.auto_release(id);
            return None;
        }
        // 주인을 못 읽었으면 새로 받지도, 받아 둔 것을 거두지도 않는다.
        let Some(owner) = self.operator_owner_id() else {
            return had;
        };
        if !auto_ok(definition, &owner, &|h, n| self.account_pool_known(h, n)) {
            self.auto_release(id);
            return None;
        }
        match self.local.auto_allow(id) {
            Ok(true) => eprintln!(
                "자동으로 받는다: agent={} — 기기 주인이 넣은 계정 풀이 이 기기에 있다",
                definition.handle
            ),
            Ok(false) => {}
            Err(e) => {
                eprintln!(
                    "자동으로 받은 것을 적지 못했다: agent={} — {e:?}",
                    definition.handle
                );
                return None;
            }
        }
        // 사람이 이 기기에서 끈 에이전트면 칸이 없다 → 거절.
        self.local
            .agent_entry(id)
            .map(|e| local_agent_of(&e, self.pool_default.on()))
    }

    fn local_entry(&self, agent_id: &str) -> Option<LocalAgent> {
        self.local
            .agent_entry(agent_id)
            .map(|e| local_agent_of(&e, self.pool_default.on()))
    }

    fn auto_agents(&self) -> Vec<String> {
        self.local.auto_agent_ids()
    }

    fn auto_release(&self, agent_id: &str) {
        match self.local.auto_release(agent_id) {
            Ok(true) => eprintln!("자동으로 받은 것을 푼다: agent={agent_id}"),
            Ok(false) => {}
            Err(e) => eprintln!("자동으로 받은 것을 풀지 못했다: agent={agent_id} — {e:?}"),
        }
    }

    fn mcp_config(&self, definition: &AgentDefinition) -> Result<String, String> {
        let (definitions, unread) =
            read_local_mcp_definitions(&self.mcp_registry, self.claude_config.as_deref());
        // 못 읽은 정의는 없는 정의와 같다 — 아래에서 그 이름만 빼고 띄운다.
        if let Some(e) = unread {
            eprintln!("MCP 정의를 읽지 못했다(읽은 것만으로 띄운다): {e}");
        }
        // 토큰을 읽은 뒤 쓰기 전에 다시 인증했으면 다시 읽는다 — 옛 토큰이 파일에 남지 않게.
        let mut tries = 0;
        let (mut built, _writing) = loop {
            let mut names = device_names(
                &self.server_managed,
                &definition.agent_id,
                &definition.mcp_servers,
            );
            let mut auth = self
                .oauth
                .tokens_for(&remote_def_refs(&names, &definitions))
                .unwrap_or_else(|e| {
                    eprintln!("MCP OAuth 토큰을 읽지 못했다(토큰 없이 띄운다): {e:?}");
                    Default::default()
                });
            let writing = config_lock();
            tries += 1;
            let moved = auth
                .tokens
                .iter()
                .any(|(n, t)| !self.oauth.is_current(n, t))
                || names
                    != device_names(
                        &self.server_managed,
                        &definition.agent_id,
                        &definition.mcp_servers,
                    );
            if moved && tries < 4 {
                continue;
            }
            // 그래도 계속 바뀌면 지금 것이 아닌 토큰과 그 사이 서버가 맡은 도구는 싣지 않는다.
            auth.tokens.retain(|n, t| self.oauth.is_current(n, t));
            names = device_names(&self.server_managed, &definition.agent_id, &names);
            let built = build_mcp_config(
                &self.operator_bin,
                &names,
                &definitions,
                &auth.tokens,
                &auth.expired,
            );
            break (built, writing);
        };
        // 없는 것만 빼고 띄운다 — MCP 하나 때문에 에이전트 전체가 답을 못 하면 안 된다. 빠진 이름은 `runner.started` 가 서버에 싣는다.
        if !built.missing.is_empty() {
            eprintln!(
                "이 머신에 정의가 없는 MCP 를 빼고 띄운다: agent={} — {}",
                definition.handle,
                built.missing.join(", ")
            );
        }
        lock(&self.missing_mcp).insert(definition.agent_id.clone(), built.missing);
        if crate::mcp_config::without_missing_avcs(
            &mut built.mcp_servers,
            self.harness_path.as_deref(),
            &crate::mcp_config::is_executable_file,
        ) {
            eprintln!(
                "avcs 가 PATH 에 없어 avcs MCP 를 싣지 않는다: agent={} (`doctor` 의 avcs 줄 참고)",
                definition.handle
            );
        }
        if !built.needs_auth.is_empty() {
            eprintln!(
                "MCP 인증 필요: agent={} — {} (데스크톱 › 에이전트 › MCP 에서 인증)",
                definition.handle,
                built.needs_auth.join(", ")
            );
        }
        write_agent_mcp_config(&self.mcp_dir, &definition.agent_id, &built.mcp_servers)
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn schedule(&self, task: Task, ms: u64) -> Cancel {
        schedule_thread(task, ms)
    }

    fn log(&self, line: &str) {
        eprintln!("{line}");
    }

    fn now_ms(&self) -> u64 {
        crate::runners::now_ms().max(0) as u64
    }
}

/// 예약 하나 = 잠자는 스레드 하나. 취소하면 깨어나도 아무것도 안 한다.
pub fn schedule_thread(task: Task, ms: u64) -> Cancel {
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancelled);
    let spawned = std::thread::Builder::new()
        .name("assign-timer".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            if !flag.load(Ordering::SeqCst) {
                task();
            }
        });
    if spawned.is_err() {
        eprintln!("예약 스레드를 띄우지 못했다({ms}ms)");
    }
    Box::new(move || cancelled.store(true, Ordering::SeqCst))
}

/// 로컬 설정에 없는 에이전트를 자동으로 받는 조건(순수). 서버 버그·잘못된 배정을 거른다 — 주인 값도 풀 이름도
/// 서버가 아는 값이라, 서버가 뚫린 경우까지 막지는 못한다. 견주는 것:
/// - 에이전트 주인 = 이 기기 주인. 남의 에이전트는 지금처럼 이 기기에서 사람이 넣어야 한다.
/// - 서버가 실은 계정 풀(이 기기 주인이 그 에이전트의 실행 줄에 넣은 것) 가운데 하나가 **실제로 이 기기에** 있다.
pub fn auto_ok(
    definition: &AgentDefinition,
    operator_owner: &str,
    pool_here: &dyn Fn(harkroom_accounts::AccountHarness, &str) -> bool,
) -> bool {
    !operator_owner.is_empty()
        && definition.owner_account_id.as_deref() == Some(operator_owner)
        && definition.line_pools.iter().any(|p| {
            harkroom_accounts::account_harness_of_server(&p.harness)
                .is_some_and(|h| pool_here(h, &p.name))
        })
}

/// 로컬 동의가 없어 거절한 배정의 사유 코드(`runner.exited.reason`).
pub const LOCAL_CONSENT_MISSING: &str = "local_consent_missing";

enum Job {
    /// 로컬 칸이 없으면(`None`) 작업 스레드가 자동으로 받을지 잰다(기기 주인을 읽느라 기다릴 수 있어 링크 스레드에서 하지 않는다).
    /// 끝 칸은 [`Live`] 의 번호 — 처리할 때 이 배정이 아직 유효한지 견준다.
    Assign(Box<AgentDefinition>, Option<LocalAgent>, u64),
    Unassign(String, bool),
    /// 이 기기의 설정이나 계정 풀이 바뀌었다 — 그것에 달린 배정을 다시 잰다([`Worker::recheck`]).
    Recheck,
    /// 배정 묶음에 없는 자동 칸 — 러너를 내린 뒤 칸을 지운다(칸을 먼저 지우면 이어받은 러너를 거둘 길이 없다).
    ReleaseAuto(String),
    /// 배정 묶음을 받았다 — 묶음에 없는 에이전트를 조정기의 배정 표와 다시 띄우기 예약에서 뺀다.
    DropUnsynced,
    Restart(String),
    /// 깨움(I1b) — 반납된 풀 에이전트면 러너를 빌려 띄운다.
    Wake(String),
    /// 앞에 넣은 일이 다 끝났다는 신호(시험·종료 정리용).
    Flush(Sender<()>),
}

/// 지금 유효한 배정(에이전트 id → 마지막 `Assign` 의 번호). 프레임을 받는 쪽만 고치고 작업 스레드는 읽기만 한다.
///
/// 배정 집합(`assigned`)·주인 표(`owners`)와의 순서: 뺄 때는 여기서 먼저 빼고, 작업 스레드가 넣을 때는 이 잠금을 쥔 채
/// 넣는다. 잠금은 `live` → `assigned` → `owners` 순서로만 겹쳐 잡는다.
#[derive(Default)]
struct Live {
    last: u64,
    seqs: HashMap<String, u64>,
}

impl Live {
    fn put(&mut self, agent_id: &str) -> u64 {
        self.last += 1;
        self.seqs.insert(agent_id.to_string(), self.last);
        self.last
    }

    /// 그 번호의 배정이 아직 유효한가 — 풀렸거나 더 새 배정이 왔으면 false.
    fn is(&self, agent_id: &str, seq: u64) -> bool {
        self.seqs.get(agent_id) == Some(&seq)
    }
}

/// 받아들인 배정에서 남겨 두는 것.
struct Accepted {
    owner: Option<String>,
    /// 그 에이전트가 켠 MCP 이름.
    mcp_servers: Vec<String>,
}

impl Accepted {
    fn of(def: &AgentDefinition) -> Self {
        Self {
            owner: def.owner_account_id.clone(),
            mcp_servers: def.mcp_servers.clone(),
        }
    }
}

/// 작업 스레드가 쥔 것.
struct Worker {
    rec: Arc<AssignmentReconciler>,
    live: Arc<Mutex<Live>>,
    assigned: Arc<Mutex<HashSet<String>>>,
    owners: Arc<Mutex<HashMap<String, Accepted>>>,
    synced: Arc<Mutex<SyncedState>>,
    base_url: String,
    send: SendFrame,
    new_id: Box<dyn Fn() -> String + Send>,
    /// 받을지가 이 기기의 설정·계정 풀에 달린 배정의 마지막 정의 — 로컬 동의가 없어 거절한 것과 자동으로 받은 것.
    /// 버리면 사람이 나중에 허용하거나 풀을 넣어도, 서버가 정의를 다시 보낼 때([다시 시작]·재접속)까지 뜨지 않는다.
    /// 번호는 그 정의가 온 `Assign` 의 것 — 다시 잴 때도 아직 유효한지 견준다.
    pending: HashMap<String, (AgentDefinition, u64)>,
    /// 이 기기의 소유자를 확인하지 못해 거절한 배정. 확인되면 다시 처리한다 — 서버는 정의를 다시 보내지 않는다.
    owner_wait: HashMap<String, (AgentDefinition, u64)>,
}

impl Worker {
    /// 양쪽 동의(서버의 배정과 이 기기의 로컬 설정)에서 이 기기 몫 — 사람이 넣은 칸이면 그것, 아니면 자동으로 받을지 잰다.
    fn consent(&self, def: &AgentDefinition, local: Option<LocalAgent>) -> Option<LocalAgent> {
        match local {
            Some(l) if !l.auto => Some(l),
            l => self.rec.auto_consent(def, l),
        }
    }

    fn refused(&self, agent_id: String, reason: String) {
        // 거절은 조용히 안 뜨는 것이 아니다 — 서버가 사유를 본다. runnerId 는 이 통지만을 위한 새 값.
        lock(&self.assigned).remove(&agent_id);
        lock(&self.owners).remove(&agent_id);
        (self.send)(OperatorToServerFrame::RunnerExited {
            runner_id: (self.new_id)(),
            code: None,
            reason: Some(reason),
            agent_id: Some(agent_id),
        });
    }

    fn assign(&mut self, def: AgentDefinition, local: Option<LocalAgent>, seq: u64) {
        // 큐에서 기다리는 사이 풀렸거나 더 새 배정이 왔다 — 뒤처리는 그 프레임의 몫이다.
        if !lock(&self.live).is(&def.agent_id, seq) {
            return;
        }
        // 받을지 재는 동안(기기 주인을 기다릴 수 있다) 앞서 받은 정의로 띄우지 않는다.
        self.rec.hold(&def.agent_id);
        let local = self.consent(&def, local);
        self.apply(def, local, seq);
    }

    /// 받을지 잰 답(`local`)대로 띄우거나 거절한다.
    fn apply(&mut self, def: AgentDefinition, local: Option<LocalAgent>, seq: u64) {
        let agent_id = def.agent_id.clone();
        self.owner_wait.remove(&agent_id);
        if local.as_ref().is_some_and(|l| !l.auto) {
            self.pending.remove(&agent_id);
        } else {
            self.pending.insert(agent_id.clone(), (def.clone(), seq));
        }
        // 이 기기가 받지 않으면 서버가 무엇을 내려도 띄우지 않는다.
        let Some(mut local) = local else {
            eprintln!("배정을 거절한다: agent={agent_id} — 이 머신의 로컬 설정에 없다");
            // 받았던 조건이 사라졌다 — 도는 러너가 있으면 턴을 마치고 내려간다. 배정 집합에 있었는지는
            // 보지 않는다: 다시 뜬 오퍼레이터는 집합이 비었어도 앞 오퍼레이터의 러너를 이어받아 있다.
            self.rec.on_unassign(&self.base_url, &agent_id, true);
            self.refused(agent_id, LOCAL_CONSENT_MISSING.into());
            return;
        };
        // MO5: 허용 표로만 온 추가 기기는 풀로 돈다(서버 표지) — 로컬에서 켠 풀은 그대로 둔다(켜기만, 끄지 않는다).
        if def.runner_pool {
            local.pool = true;
        }
        // 기기 주인을 기다릴 수 있다 — 아래의 「아직 유효한가」보다 먼저 잰다.
        let refused = self.rec.refusal(&def);
        // 기다리는 사이 연결이 바뀌었으면 지난 연결의 배정이다 — 띄우지 않는다. 다시 붙으면 서버가 다시 보낸다.
        // 그 사이 풀렸거나 더 새 배정이 왔을 수도 있다 — 넣기 직전에 잠금을 쥔 채 본다(잠금은 `synced` → `live` 순서).
        let (here, dropped, now) = {
            let st = lock(&self.synced);
            let (here, dropped) = match &st.keep {
                Some(keep) => (keep.contains(&agent_id), !keep.contains(&agent_id)),
                None => (st.defs.contains(&seq), false),
            };
            let live = lock(&self.live);
            let now = live.seqs.get(&agent_id).copied();
            if here && now == Some(seq) && refused.is_none() {
                self.rec.confirm(&def, &local);
                lock(&self.assigned).insert(agent_id.clone());
                lock(&self.owners).insert(agent_id.clone(), Accepted::of(&def));
            }
            (here, dropped, now)
        };
        if !here || now != Some(seq) {
            // 풀렸으면 방금 적은 자동 칸을 묶음 처리 쪽이 못 봤을 수 있다 — 여기서 거둔다.
            // 더 새 배정이 와 있으면 건드리지 않는다: 그 처리가 다시 잰다.
            if now.is_none() || (dropped && now == Some(seq)) {
                self.pending.remove(&agent_id);
                if local.auto {
                    self.rec.on_unassign(&self.base_url, &agent_id, true);
                    self.rec.auto_release(&agent_id);
                }
            }
            return;
        }
        if let Some(reason) = refused {
            if reason == OWNER_UNKNOWN {
                // 잠깐 못 읽었을 수 있다 — 도는 러너는 그대로 둔다.
                self.rec.drop_replaced(&agent_id);
                self.owner_wait.insert(agent_id.clone(), (def, seq));
            } else {
                // 로컬 동의가 없을 때와 같다 — 도는 러너는 턴을 마치고 내려간다.
                self.rec.on_unassign(&self.base_url, &agent_id, true);
            }
            self.refused(agent_id, reason.into());
            return;
        }
        match self.rec.start(&self.base_url, def, Some(local)) {
            Ok(AssignOutcome::Refused(reason)) => {
                // 띄우지 못했다 — 재는 동안 미룬 띄우기가 있으면 잃지 않게 한다.
                self.rec.release_held();
                self.refused(agent_id, reason);
            }
            Ok(_) => {}
            Err(e) => eprintln!("배정 처리 실패: {e}"),
        }
    }

    /// 쥔 정의마다 받을지 다시 재고, **답이 뒤집힌 것만** 처리한다(거절 통지를 되풀이하거나 반납된 러너를 깨우지 않게).
    /// 이번 연결에서 서버가 준 배정만 본다 — 끊긴 사이 풀린 배정을 옛 정의로 띄우지 않는다. 묶음 끝(`assign.synced`)을
    /// 받았으면 그 목록에 있는 것, 아직이면 이번 연결에서 정의가 온 것이다. 묶음 끝은 서버가 못 보낼 수 있어 기다리지 않는다.
    fn recheck(&mut self) {
        let (keep, defs) = {
            let st = lock(&self.synced);
            (st.keep.clone(), st.defs.clone())
        };
        if let Some(keep) = &keep {
            self.pending.retain(|a, _| keep.contains(a));
            self.owner_wait.retain(|a, _| keep.contains(a));
        }
        let ready = |seq: &u64| keep.is_some() || defs.contains(seq);
        let old: HashSet<&String> = self
            .pending
            .iter()
            .chain(&self.owner_wait)
            .filter(|(_, (_, seq))| !ready(seq))
            .map(|(a, _)| a)
            .collect();
        if !old.is_empty() {
            eprintln!(
                "배정 {}개는 다시 보지 않는다 — 이번 연결에서 정의도 묶음 끝(assign.synced)도 받지 못했다",
                old.len()
            );
        }
        let waiting: Vec<String> = self
            .owner_wait
            .iter()
            .filter(|(_, (_, seq))| ready(seq))
            .map(|(a, _)| a.clone())
            .collect();
        if !waiting.is_empty() {
            if self.rec.owner_known() {
                eprintln!(
                    "소유자를 몰라 거절했던 배정 {}개를 다시 처리한다(묶음 끝 {})",
                    waiting.len(),
                    if keep.is_some() {
                        "받음"
                    } else {
                        "아직 못 받음"
                    }
                );
                for id in waiting {
                    if let Some((def, seq)) = self.owner_wait.remove(&id) {
                        let local = self.rec.local_entry(&id);
                        self.assign(def, local, seq);
                    }
                }
            } else {
                // 아직 모르면 그대로 둔다 — 같은 거절을 되풀이해 알리지 않는다.
                eprintln!(
                    "소유자를 몰라 거절한 배정 {}개는 다시 보지 않는다 — 소유자를 아직 모른다",
                    waiting.len()
                );
            }
        }
        let held: Vec<(AgentDefinition, u64)> = self.pending.values().cloned().collect();
        for (def, seq) in held {
            if !ready(&seq) {
                continue;
            }
            // 그 사이 풀렸거나 더 새 배정이 왔다 — 그 프레임의 처리에 맡긴다.
            if !lock(&self.live).is(&def.agent_id, seq) {
                continue;
            }
            if self.owner_wait.contains_key(&def.agent_id) {
                continue;
            }
            let had = lock(&self.assigned).contains(&def.agent_id);
            let local = self.rec.local_entry(&def.agent_id);
            let local = self.consent(&def, local);
            if local.is_some() != had {
                self.apply(def, local, seq);
            }
        }
    }
}

/// 서버가 내린 배정 프레임을 조정기로 넘기는 배선. 처리는 작업 스레드 하나에서 받은 순서대로 한다.
pub struct AssignmentFrames {
    tx: Mutex<Sender<Job>>,
    live: Arc<Mutex<Live>>,
    assigned: Arc<Mutex<HashSet<String>>>,
    /// 받아들인 배정의 주인(`definition.ownerAccountId`)과 켠 MCP 이름 — gh 계정 보고가 머신 값을 실어도 되나 잰다(TS `assignments`).
    /// 거절된 배정은 작업 스레드가 `assigned` 와 함께 여기서도 지운다(security L1 — 안 붙은 주인 에이전트로 머신 값을 싣지 않게).
    owners: Arc<Mutex<HashMap<String, Accepted>>>,
    reconciler: Arc<AssignmentReconciler>,
    /// 회수 기준(s21c-2c-1b-2, TS community.ts `syncedKeep`) — 이번 연결에서 받은 「남길 것」. 못 받았으면 None.
    synced: Arc<Mutex<SyncedState>>,
}

#[derive(Default)]
struct SyncedState {
    keep: Option<HashSet<String>>,
    this_link: HashSet<String>,
    /// 이번 연결에서 온 정의의 [`Live`] 번호 — 묶음 끝을 못 받아도 이것만은 다시 볼 수 있다.
    defs: HashSet<u64>,
}

/// `assign.synced` 의 목록 모양 검사(TS `parseAssignSynced`) — 틀리면 None(= 못 받음 → 회수 안 함).
pub fn parse_synced_ids(ids: &[String]) -> Option<HashSet<String>> {
    if ids.len() > 10_000 {
        return None;
    }
    let mut out = HashSet::new();
    for id in ids {
        if id.is_empty() || id.chars().count() > 64 {
            return None;
        }
        out.insert(id.clone());
    }
    Some(out)
}

/// 배정에 없는 채택 러너 회수(TS `adoptedReap.ts`). 이 오퍼레이터는 커뮤니티 하나를 맡으므로 「모든 커뮤니티」는
/// 이 커뮤니티다. 채택한 러너 중 로컬 설정에 있는(`knows`) 에이전트이면서 남길 것에 없는 것만, 신호 직전에 남길 것을
/// 다시 보고 `kill_runner`(채택 러너면 커널 시작 시각 재대조)로 SIGTERM. 회수한 에이전트 id 를 돌려준다.
pub fn reap_unassigned_adopted(
    keep: &dyn Fn() -> Option<HashSet<String>>,
    table: &RunnerTable,
    knows: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut reaped = Vec::new();
    if keep().is_none() {
        return reaped;
    }
    for rec in table.records() {
        if !rec.adopted || !knows(&rec.agent_id) {
            continue;
        }
        // 다시 붙었거나 배정이 왔으면 안 죽인다 — 매번 지금 값을 본다.
        let unassigned = || matches!(keep(), Some(k) if !k.contains(&rec.agent_id));
        if !unassigned() {
            continue;
        }
        // 시작 시각 재대조(ps) 뒤 신호 직전에 한 번 더 본다 — ps 사이에 온 assign 을 놓치지 않게(security #1900 낮음).
        if table
            .kill_runner_if(&rec.agent_id, Some(&rec.incarnation_id), &unassigned)
            .is_some()
        {
            eprintln!(
                "채택 러너 회수: agent={} pid={} — 이 오퍼레이터의 배정에 없다(SIGTERM)",
                rec.agent_id, rec.pid
            );
            reaped.push(rec.agent_id);
        } else {
            eprintln!(
                "채택 러너 회수 안 함: agent={} pid={} — 세대가 바뀌었거나, 시작 시각이 장부와 다르거나, 그 사이 배정이 왔다",
                rec.agent_id, rec.pid
            );
        }
    }
    reaped
}

pub type SendFrame = Arc<dyn Fn(OperatorToServerFrame) -> bool + Send + Sync>;

impl AssignmentFrames {
    pub fn start(
        reconciler: Arc<AssignmentReconciler>,
        base_url: String,
        send: SendFrame,
        new_id: Box<dyn Fn() -> String + Send>,
    ) -> Arc<Self> {
        let (tx, rx) = channel::<Job>();
        let live = Arc::new(Mutex::new(Live::default()));
        let assigned = Arc::new(Mutex::new(HashSet::new()));
        let owners = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let synced = Arc::new(Mutex::new(SyncedState::default()));
        let mut worker = Worker {
            rec: Arc::clone(&reconciler),
            live: Arc::clone(&live),
            assigned: Arc::clone(&assigned),
            owners: Arc::clone(&owners),
            synced: Arc::clone(&synced),
            base_url,
            send,
            new_id,
            pending: HashMap::new(),
            owner_wait: HashMap::new(),
        };
        let _ = std::thread::Builder::new()
            .name("assignments".into())
            .spawn(move || {
                for job in rx {
                    match job {
                        Job::Assign(def, local, seq) => worker.assign(*def, local, seq),
                        Job::Recheck => worker.recheck(),
                        Job::Unassign(agent_id, drain) => {
                            worker.pending.remove(&agent_id);
                            worker.owner_wait.remove(&agent_id);
                            worker.rec.on_unassign(&worker.base_url, &agent_id, drain);
                            worker.rec.auto_release(&agent_id);
                        }
                        Job::ReleaseAuto(agent_id) => {
                            // 그 사이 배정이 왔거나 연결이 바뀌었으면 두고, 다음 묶음에서 다시 본다.
                            let unassigned = matches!(
                                &lock(&worker.synced).keep,
                                Some(k) if !k.contains(&agent_id)
                            );
                            if unassigned {
                                worker.pending.remove(&agent_id);
                                worker.owner_wait.remove(&agent_id);
                                worker.rec.on_unassign(&worker.base_url, &agent_id, true);
                                worker.rec.auto_release(&agent_id);
                            }
                        }
                        Job::DropUnsynced => {
                            // 그 사이 온 배정은 남길 것에 들어 있다. 연결이 바뀌었으면 다음 묶음에서 다시 본다.
                            // 확인 표시는 잠금을 쥔 채 한다 — 그 사이 끊긴 연결의 묶음으로 확인하지 않게.
                            let keep = {
                                let st = lock(&worker.synced);
                                if let Some(keep) = &st.keep {
                                    worker.rec.confirm_all(keep);
                                }
                                st.keep.clone()
                            };
                            if let Some(keep) = keep {
                                worker.rec.retain_assigned(&keep);
                                worker.rec.release_held();
                            }
                        }
                        Job::Flush(done) => {
                            let _ = done.send(());
                        }
                        Job::Wake(agent_id) => {
                            use crate::assignments::PoolWake;
                            match worker.rec.on_wake(&agent_id) {
                                PoolWake::Borrowed => {
                                    eprintln!(
                                        "러너 풀: 깨움으로 러너를 빌려 띄웠다: agent={agent_id}"
                                    )
                                }
                                PoolWake::WaitFull => {
                                    eprintln!("러너 풀: 턴 칸이 차서 기다린다: agent={agent_id}")
                                }
                                // 못 띄운 사유는 조정기가 적는다. 나머지(풀 아님·이미 떠 있음)는 조용히 둔다.
                                _ => {}
                            }
                        }
                        Job::Restart(agent_id) => {
                            if !worker.rec.restart(&agent_id) {
                                eprintln!("재시작 무시: agent={agent_id} — 배정·러너가 없다");
                            }
                        }
                    }
                }
            });
        Arc::new(Self {
            tx: Mutex::new(tx),
            live,
            assigned,
            owners,
            reconciler,
            synced,
        })
    }

    fn push(&self, job: Job) {
        if lock(&self.tx).send(job).is_err() {
            eprintln!("배정 작업 스레드가 없다 — 프레임을 버린다");
        }
    }

    /// 앞서 넣은 프레임 처리가 끝날 때까지 기다린다. 시한 안에 끝나면 `true`.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (tx, rx) = channel();
        self.push(Job::Flush(tx));
        rx.recv_timeout(timeout).is_ok()
    }

    /// 연결이 열리거나 끊겼다 — 받음 표지를 지운다(지난 연결의 목록으로 회수하지 않는다). 가진 배정은 이번 연결에서
    /// 다시 확인될 때까지 새 러너를 띄우지 않는다.
    pub fn reset_synced(&self) {
        let mut st = lock(&self.synced);
        *st = SyncedState::default();
        self.reconciler.link_reset();
    }

    /// 이번 연결의 「남길 것」. 아직 못 받았으면(옛 서버 포함) None.
    pub fn synced_keep(&self) -> Option<HashSet<String>> {
        lock(&self.synced).keep.clone()
    }

    /// assign·unassign·agent.restart 면 맡고 `true`. `local` 은 이 머신의 로컬 설정에서 그 에이전트 칸.
    pub fn on_frame(
        &self,
        frame: &ServerToOperatorFrame,
        local: &dyn Fn(&str) -> Option<LocalAgent>,
    ) -> bool {
        match frame {
            ServerToOperatorFrame::Assign {
                agent_id,
                definition,
            } => {
                // 「남길 것」은 받은 그대로 먼저 적는다 — 아래 검사로 거절해도 그 에이전트의 러너를 회수 길로 죽이지 않는다.
                {
                    let mut st = lock(&self.synced);
                    st.this_link.insert(agent_id.clone());
                    if let Some(k) = st.keep.as_mut() {
                        k.insert(agent_id.clone());
                    }
                }
                // 동의를 확인한 에이전트와 띄울 에이전트가 같아야 한다 — 다르면 로컬에 없는 에이전트가 남의 로컬 설정
                // (작업 폴더 등)으로 뜬다. 오퍼레이터는 서버만 믿지 않는다(security #1892 낮음).
                if definition.agent_id != *agent_id {
                    eprintln!(
                        "배정을 거절한다: agent={agent_id} — 정의의 agentId({})와 다르다",
                        definition.agent_id
                    );
                    return true;
                }
                let l = local(agent_id);
                let seq = lock(&self.live).put(agent_id);
                lock(&self.synced).defs.insert(seq);
                // 사람이 넣은 칸이면 곧바로 배정 집합에 든다(뒤따르는 깨움을 놓치지 않게). 없거나 자동으로 받은 칸은 작업 스레드가 재고 넣는다.
                if l.as_ref().is_some_and(|l| !l.auto) {
                    lock(&self.assigned).insert(agent_id.clone());
                    lock(&self.owners).insert(agent_id.clone(), Accepted::of(definition));
                }
                self.push(Job::Assign(Box::new(definition.clone()), l, seq));
                true
            }
            ServerToOperatorFrame::Unassign { agent_id, drain } => {
                lock(&self.live).seqs.remove(agent_id);
                lock(&self.assigned).remove(agent_id);
                lock(&self.owners).remove(agent_id);
                self.push(Job::Unassign(agent_id.clone(), *drain));
                true
            }
            ServerToOperatorFrame::AgentRestart { agent_id } => {
                self.push(Job::Restart(agent_id.clone()));
                true
            }
            ServerToOperatorFrame::AssignSynced { agent_ids } => {
                let Some(mut keep) = parse_synced_ids(agent_ids) else {
                    eprintln!("assign.synced 를 버린다 — agentIds 모양이 틀렸다");
                    return true;
                };
                {
                    let mut st = lock(&self.synced);
                    eprintln!(
                        "배정 묶음 끝(assign.synced)을 받았다 — 목록 {}개, 이번 연결에서 온 배정 {}개",
                        keep.len(),
                        st.this_link.len()
                    );
                    keep.extend(st.this_link.iter().cloned());
                    st.keep = Some(keep.clone());
                }
                // 끊긴 사이 서버에서 풀린 배정(지운 에이전트 등)은 `Unassign` 을 못 받았다 — 묶음에 없으면 배정 집합에서 뺀다.
                // 사람이 넣은 에이전트의 러너는 여기서 건드리지 않는다(회수는 채택 러너 길의 몫). 서버가 다시 `Assign` 을 보내면 그때 다시 든다.
                lock(&self.live).seqs.retain(|a, _| keep.contains(a));
                let gone: Vec<String> = {
                    let mut set = lock(&self.assigned);
                    let gone: Vec<String> =
                        set.iter().filter(|a| !keep.contains(*a)).cloned().collect();
                    set.retain(|a| keep.contains(a));
                    gone
                };
                // 자동으로 받은 것은 배정이 유일한 근거다 — 묶음에 없으면 러너까지 내린다. 다시 뜬 오퍼레이터는 배정 집합이
                // 비어 있으므로 집합이 아니라 로컬 칸에서 찾는다.
                for id in self.reconciler.auto_agents() {
                    if !keep.contains(&id) {
                        self.push(Job::ReleaseAuto(id));
                    }
                }
                if !gone.is_empty() {
                    lock(&self.owners).retain(|a, _| keep.contains(a));
                    eprintln!(
                        "배정 묶음에 없는 에이전트 {}개를 배정 집합에서 뺀다",
                        gone.len()
                    );
                }
                // 배정 집합에서만 빼면 앞서 걸린 다시 띄우기 예약이 옛 정의로 러너를 띄운다.
                self.push(Job::DropUnsynced);
                // 묶음을 받는 사이 바뀐 설정·풀은 건너뛰었다 — 지금 값으로 한 번 잰다.
                self.recheck();
                true
            }
            _ => false,
        }
    }

    /// 깨움 프레임(I1b) — 이 커뮤니티의 배정이면 조정기에 넘긴다(작업 스레드에서 차례로). 풀 에이전트가 아니면 거기서 아무 일도 없다.
    pub fn on_wake(&self, agent_id: &str) {
        if lock(&self.assigned).contains(agent_id) {
            self.push(Job::Wake(agent_id.to_string()));
        }
    }

    /// 이 커뮤니티에 배정된 풀 에이전트(`runnerPool: true`)인가 — 잡기(I2b)는 이것일 때만 묻는다.
    pub fn is_pool(&self, agent_id: &str) -> bool {
        lock(&self.assigned).contains(agent_id) && self.reconciler.is_pool(agent_id)
    }

    /// 이 커뮤니티에 배정된 풀 에이전트들(정렬) — 좁히지 않은 잡기(I2d)가 이들로 청한다.
    pub fn pool_agents(&self) -> Vec<String> {
        let assigned: Vec<String> = lock(&self.assigned).iter().cloned().collect();
        let mut v: Vec<String> = assigned
            .into_iter()
            .filter(|a| self.reconciler.is_pool(a))
            .collect();
        v.sort();
        v
    }

    /// TS `onRunnerExit` — 이 커뮤니티의 배정이면 조정기에(재기동 판단).
    pub fn on_runner_exit(&self, agent_id: &str, code: Option<i32>, reason: Option<&str>) {
        if lock(&self.assigned).contains(agent_id) {
            self.reconciler.on_runner_exit(agent_id, code, reason);
        }
    }

    /// TS `setAgents` — 배정된 에이전트의 로컬 설정을 조정기에 넘긴다.
    pub fn set_locals(&self, local: &dyn Fn(&str) -> Option<LocalAgent>) {
        let ids: Vec<String> = lock(&self.assigned).iter().cloned().collect();
        for id in ids {
            self.reconciler.set_local(&id, local(&id));
        }
        self.recheck();
    }

    /// 이 기기의 설정이나 계정 풀이 바뀌었다 — 거절했던 배정과 자동으로 받은 배정을 작업 스레드가 다시 잰다.
    pub fn recheck(&self) {
        self.push(Job::Recheck);
    }

    /// TS `ownAgentAttached` — 받아들인 배정 중 하나라도 주인이 `me` 와 같은가. 배정이 없거나 `me` 가 없으면 false.
    pub fn own_agent_attached(&self, me: Option<&str>) -> bool {
        let Some(me) = me else {
            return false;
        };
        lock(&self.owners)
            .values()
            .any(|a| a.owner.as_deref() == Some(me))
    }

    /// 받아들인 배정이 켠 MCP 이름(겹치면 하나) — 박동의 MCP 칸이 이 이름만 싣는다. 거절된 배정의 이름은 들지 않는다.
    pub fn mcp_names(&self) -> std::collections::BTreeSet<String> {
        lock(&self.owners)
            .values()
            .flat_map(|a| a.mcp_servers.iter().cloned())
            .collect()
    }

    /// 그 에이전트가 켠 MCP 이름 — 받아들인 배정이 없으면 비어 있다.
    pub fn mcp_names_of(&self, agent_id: &str) -> std::collections::BTreeSet<String> {
        lock(&self.owners)
            .get(agent_id)
            .map(|a| a.mcp_servers.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn is_assigned(&self, agent_id: &str) -> bool {
        lock(&self.assigned).contains(agent_id)
    }

    /// TS `community.laneMismatch` — 러너 모드가 그 에이전트의 지금 설정과 다른가(op-lane 턴 자리 막기).
    pub fn lane_mismatch(&self, runner_id: &str, agent_id: &str) -> bool {
        self.reconciler.lane_mismatch(runner_id, agent_id)
    }

    /// 문지기(J2c 「다」) — 조합이 바라는 모드와 러너 모드를 견주고, 다르면 다음 기동 모드를 적어 다시 띄운다. 막으면 true.
    pub fn combo_gate(
        &self,
        runner_id: &str,
        agent_id: &str,
        want: &crate::assignments::ComboWant,
    ) -> bool {
        self.reconciler.combo_gate(runner_id, agent_id, want)
    }

    /// 그 계정 풀 이름이 이 기기에서 계정으로 풀리는가(security J1).
    pub fn pool_known(&self, agent_id: &str, name: &str) -> bool {
        self.reconciler.pool_known(agent_id, name)
    }

    /// [`Self::pool_known`] 을 기동 답이 실은 줄 하네스(H4)로 본다 — 없으면 정의 하네스.
    pub fn pool_known_in(&self, agent_id: &str, harness: Option<&str>, name: &str) -> bool {
        self.reconciler.pool_known_in(agent_id, harness, name)
    }

    /// TS `community.noteRunnerLane` — 러너가 relay 로 알린 제 모드.
    pub fn note_runner_lane(&self, runner_id: &str, on: bool) {
        self.reconciler.note_runner_lane(runner_id, on);
    }
}

#[cfg(test)]
mod tests;

/// `PATH` 의 칸마다 실행할 수 있는 일반 파일 `node` 가 있는가 — `/usr/bin/env node` 가 찾는 것과 같은 순서.
pub fn node_on_path(path: Option<&std::ffi::OsStr>) -> bool {
    let Some(path) = path else { return false };
    let node = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::split_paths(path).any(|dir| harkroom_os::exe::is_executable_file(&dir.join(node)))
}

#[cfg(unix)]
#[cfg(test)]
mod node_on_path_tests {
    use super::node_on_path;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn finds_only_an_executable_node_file_on_path() {
        let base = std::env::temp_dir().join(format!("hk-node-path-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let joined = std::env::join_paths([&a, &b]).unwrap();
        assert!(!node_on_path(Some(&joined)));
        assert!(!node_on_path(None));
        // 실행 권한 없는 파일은 아니다.
        let f = b.join("node");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!node_on_path(Some(&joined)));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(node_on_path(Some(&joined)));
        // 디렉터리 이름이 node 여도 아니다.
        std::fs::create_dir(a.join("node")).ok();
        let only_a = std::env::join_paths([&a]).unwrap();
        assert!(!node_on_path(Some(&only_a)));
        std::fs::remove_dir_all(&base).ok();
    }
}
