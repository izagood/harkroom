//! 새 터미널 턴 띄우기(정본 `interactiveTurn.ts` `spawn`, 분기 ③) — B-2c 2부의 글루.
//!
//! 판정은 떨어진 두 모듈이 한다: 조종 장부 절반은 [`crate::interactive_turn`], 회수 상태 기계는 [`crate::interactive_life`].
//! 여기는 그 둘에 정의·세션 기록·계정·명령 조립·PTY 를 잇는다. `RunnerMaker` 의 칸을 쓰려고 `call_maker` 의 자식 모듈로 둔다.
//!
//! 차례(정본 그대로): 정의 → 세션 기록(하네스가 바뀌었으면 세션만 버린다) → 계정(기록 계정을 따른다) → 모델 → 명령 조립
//! (interactive: 프롬프트·stdin 없음) → **한 잠금으로** 재검사·세션 열기·등록 → 관문(신뢰·bypass·codex 규칙) → PTY.
//! spawn 이 확인되면 곧장 `(sessionId, true)` 를 돌려준다(서버 10초 안에 티켓이 나가야 한다). 뜨기 전에 끝나면 열기 실패다.
//! 끝(어느 길이든): 회수 타이머 거두기 → codex 세션 id 찾기 → 세션 파일이 생겼으면 `turnsRun=1` → `lastFedSeq` 전진(클램프)
//! → 대기 장부 비우기 → 등록 해제 → 세션 닫기.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::RunnerMaker;
use crate::adapter::{AgentHarness, MentionPermission};
use crate::interactive_life::{Act, InteractiveLife};
use crate::interactive_turn::{self, Claim, MENTION_STARTING_REJECTION, NO_RELAY_REJECTION};
use crate::mention_clients::AgentLink;
use crate::pty_turn::{PromptHooks, PtyControls, PtyTurnOptions, PtyTurnSink, run_pty_turn};
use crate::relay_session::{InteractiveOpenRequest, OpenSessionInput, SessionHandle};
use crate::session_store::SessionRecord;
use crate::turn_command::{TurnCommandOptions, build_turn_command};
use crate::turn_preset::{TurnMode, chrome_turn_for, preassigns_session_id};
use crate::turn_registry::SharedControl;

/// 뷰어가 없을 때 회수까지의 유예.
pub const ORPHAN_GRACE: Duration = Duration::from_secs(60);
/// SIGTERM 뒤 SIGKILL 까지.
pub const KILL_GRACE: Duration = Duration::from_secs(5);
/// 멘션 턴이 등록되기를 기다리는 상한·간격(정본 `awaitMentionStart`).
const MENTION_START_WAIT: Duration = Duration::from_secs(30);
const MENTION_START_POLL: Duration = Duration::from_millis(100);
/// 끝 처리에서 읽는 스레드 글 상한.
const READ_LIMIT: u32 = 200;

/// 하나의 인터랙티브 턴이 쥐는 것 — 회수 상태 기계와 PTY 손잡이. 타이머 스레드와 PTY 루프가 같이 쥔다.
struct Live {
    life: InteractiveLife,
    controls: Option<PtyControls>,
    /// 고아 타이머 세대 — 거둔 타이머가 깨어나도 세대가 다르면 아무것도 하지 않는다.
    orphan_gen: u64,
}

type SharedLive = Arc<Mutex<Live>>;

/// 도는 새 터미널 턴 목록 — 러너가 물러날 때 하나씩 회수하고, 끝 처리(세션 기록 저장)까지 기다린다.
#[derive(Default)]
pub(super) struct Roster {
    inner: Mutex<RosterInner>,
    idle: std::sync::Condvar,
}

#[derive(Default)]
struct RosterInner {
    /// `shutdown_all` 을 지났다 — 새 턴은 받지 않는다.
    closed: bool,
    next: u64,
    live: Vec<(u64, SharedLive)>,
}

impl Roster {
    fn lock(&self) -> std::sync::MutexGuard<'_, RosterInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// 물러나는 중이면 `None` — 받지 않는다(받으면 회수 목록 밖에서 PTY 가 러너보다 오래 산다).
    fn add(&self, l: &SharedLive) -> Option<u64> {
        let mut g = self.lock();
        if g.closed {
            return None;
        }
        g.next += 1;
        let id = g.next;
        g.live.push((id, Arc::clone(l)));
        Some(id)
    }
    fn closed(&self) -> bool {
        self.lock().closed
    }
    /// 도는 턴이 없을 때만 닫는다 — 닫았으면 `true`. 「없음을 본 것」과 「닫은 것」이 한 잠금 안이라, 그 사이에 새 턴이
    /// 끼어들 수 없다(끼어든 쪽은 `add` 에서 거절된다).
    fn close_if_idle(&self) -> bool {
        let mut g = self.lock();
        if g.live.is_empty() {
            g.closed = true;
        }
        g.closed
    }
    fn remove(&self, id: u64) {
        let mut g = self.lock();
        g.live.retain(|(i, _)| *i != id);
        if g.live.is_empty() {
            self.idle.notify_all();
        }
    }
    /// 모두에 회수를 건다(SIGTERM → 유예 뒤 SIGKILL). 건 수를 돌려준다. 이 뒤로는 새 턴을 받지 않는다(같은 잠금에서 닫는다).
    fn shutdown_all(&self) -> usize {
        let lives: Vec<SharedLive> = {
            let mut g = self.lock();
            g.closed = true;
            g.live.iter().map(|(_, l)| Arc::clone(l)).collect()
        };
        for l in &lives {
            let acts = lock(l).life.shutdown();
            apply(l, acts);
        }
        lives.len()
    }
    /// 끝 처리까지 마친 턴이 0 이 되기를 `limit` 까지 기다린다. 남은 수를 돌려준다.
    fn wait_idle_for(&self, limit: Duration) -> usize {
        let deadline = std::time::Instant::now() + limit;
        let mut g = self.lock();
        while !g.live.is_empty() {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            g = self
                .idle
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        g.live.len()
    }
}

fn lock(l: &SharedLive) -> std::sync::MutexGuard<'_, Live> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

/// 상태 기계가 돌려준 일을 한다. 잠금 밖에서 부른다.
fn apply(live: &SharedLive, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::StartOrphan => {
                let generation = {
                    let mut g = lock(live);
                    g.orphan_gen += 1;
                    g.orphan_gen
                };
                let l = Arc::clone(live);
                let _ = std::thread::Builder::new()
                    .name("interactive-orphan".into())
                    .spawn(move || {
                        std::thread::sleep(ORPHAN_GRACE);
                        let acts = {
                            let mut g = lock(&l);
                            if g.orphan_gen != generation {
                                return;
                            }
                            g.life.orphan_fired()
                        };
                        apply(&l, acts);
                    });
            }
            Act::CancelOrphan => {
                lock(live).orphan_gen += 1;
            }
            Act::Terminate => {
                if let Some(c) = lock(live).controls.clone() {
                    c.kill(false);
                }
                let l = Arc::clone(live);
                let _ = std::thread::Builder::new()
                    .name("interactive-kill".into())
                    .spawn(move || {
                        std::thread::sleep(KILL_GRACE);
                        let acts = lock(&l).life.kill_grace_fired();
                        apply(&l, acts);
                    });
            }
            Act::Kill => {
                if let Some(c) = lock(live).controls.clone() {
                    c.kill(true);
                }
            }
        }
    }
}

/// 터미널 턴 종료 줄. 러너가 SIGTERM 으로 거둔 턴(고아 회수·중단·물러남)의 143 은 「러너 회수」로 적는다 —
/// 러너가 거두지 않은 143 과 다른 종료 코드는 그대로 둔다.
fn end_line(exit_code: i32, reclaimed: bool) -> String {
    if reclaimed && exit_code == crate::turn_run::SIGTERM_EXIT {
        format!("[interactive] 인터랙티브 턴 종료 (exitCode={exit_code} — 러너 회수(SIGTERM))")
    } else {
        format!("[interactive] 인터랙티브 턴 종료 (exitCode={exit_code})")
    }
}

/// PTY 콜백 — 입력 통로를 세션에 잇고, 출력을 세션에 밀고, spawn 을 알린다.
struct Sink {
    session: Arc<SessionHandle>,
    live: SharedLive,
    spawned_tx: Option<mpsc::Sender<()>>,
}

impl PromptHooks for Sink {}

impl PtyTurnSink for Sink {
    fn on_spawn(&mut self, controls: PtyControls) {
        self.session.bind_input(Arc::new(controls.clone()));
        let acts = {
            let mut g = lock(&self.live);
            g.controls = Some(controls);
            g.life.spawned()
        };
        apply(&self.live, acts);
        if let Some(tx) = self.spawned_tx.take() {
            let _ = tx.send(());
        }
    }
    fn on_output(&mut self, frame: &[u8]) {
        self.session.push(frame);
    }
}

/// 터미널 턴의 추가 MCP(harkroom·avcs 밖) — codex 만 argv 로 싣는다. 못 읽으면 경고하고 빈 표로 띄운다:
/// 사람이 앉아 있는 턴이라 터미널은 열리고, 빠진 것은 로그에 남는다(MCP 설정 파일은 오퍼레이터가 쓴다).
fn extra_mcp_for(
    harness: AgentHarness,
    mcp_config: &Path,
    log: &dyn Fn(&str),
) -> Vec<(String, crate::turn_files::McpServerEntry)> {
    if harness != AgentHarness::Codex {
        return Vec::new();
    }
    crate::turn_files::read_extra_mcp_servers(mcp_config).unwrap_or_else(|e| {
        log(&format!(
            "[interactive] 추가 MCP 를 읽지 못해 빼고 띄운다: {e:?}"
        ));
        Vec::new()
    })
}

/// 사람이 대화했는가 — 세션 파일이 생겼으면 다음 턴은 resume 으로 조립된다. 판정할 길이 없는 하네스는
/// 「안 생김」으로 둔다: 같은 id 로 첫 턴을 다시 시도하는 쪽이다.
fn session_materialized(
    harness: AgentHarness,
    session_id: &str,
    claude_dir: Option<&Path>,
) -> bool {
    match (harness, claude_dir) {
        (AgentHarness::ClaudeCode, Some(dir)) => {
            crate::account_assign::shared::claude_session_file_exists(session_id, dir)
        }
        _ => false,
    }
}

/// H4 — 대화형 턴의 하네스: 터미널 풀 답이 실은 줄 하네스가 있으면 그것, 없으면 정의 하네스. 둘째 값은 정의와 달라졌는가
/// (그러면 정의·스레드 모델을 버린다).
pub fn terminal_harness(def: AgentHarness, pick: Option<AgentHarness>) -> (AgentHarness, bool) {
    match pick {
        Some(h) if h != def => (h, true),
        _ => (def, false),
    }
}

/// 띄우기 직전의 작업 폴더 준비 — 폴더의 Claude Code 설정을 걷고(멘션 턴과 같다) 관문(신뢰·bypass)을 적는다.
/// 이미 도는 턴에 붙을 때는 부르지 않는다. `Err` 면 띄우지 않는다.
fn prepare_workspace(
    harness: AgentHarness,
    workspace_dir: &str,
    claude_dir: Option<&Path>,
    codex_home: Option<&Path>,
    home: &Path,
) -> Result<(), crate::skills_sync::SettingsInTheWay> {
    crate::skills_sync::scrub_workspace_settings(Path::new(workspace_dir))?;
    crate::workspace_trust::prepare_harness_gates(
        harness,
        workspace_dir,
        claude_dir,
        codex_home,
        home,
    );
    Ok(())
}

impl<L: AgentLink + Send + Sync + 'static> RunnerMaker<L> {
    /// 새 터미널 턴을 띄운다(정본 `spawn`). 이미 도는 턴이 있으면 거기 붙는다(`created: false`).
    pub fn interactive_open(
        self: &Arc<Self>,
        control: &SharedControl,
        req: &InteractiveOpenRequest,
    ) -> Result<(String, bool), String> {
        let relay = self
            .relay
            .clone()
            .ok_or_else(|| crate::interactive_open::RUNNER_STARTING.to_string())?;
        if self.interactive.closed() {
            return Err(crate::interactive_open::RUNNER_STOPPING.to_string());
        }
        let c = &self.cfg;
        let key = crate::mention_ledger::thread_key(&req.channel_id, Some(&req.thread_root_id));
        // 터미널이 사는 동안 청소기가 이 스레드의 폴더를 지우지 않는다.
        let hold = crate::cleanup_report::hold_open(&key);

        // 정의는 매번 새로 읽는다(하네스·모델이 UI 에서 바뀐다).
        let def = self
            .clients
            .rest()
            .definition()
            .map_err(|e| format!("에이전트 정의를 읽지 못했다: {}", e.message))?;
        let def_harness = def
            .get("harness")
            .and_then(Value::as_str)
            .and_then(AgentHarness::parse)
            .ok_or_else(|| "에이전트 정의의 하네스를 쓸 수 없다".to_string())?;
        // 터미널 턴은 턴 칸을 잡지 않는다 — 그 스레드에 정해진 풀을 오퍼레이터에 따로 묻는다(CR5). H4 — 풀로 지나가면 그 줄의
        // 하네스도 같이 온다: 멘션 턴과 같이 그 하네스로 뜬다(에이전트 하나 · 하네스 여럿). 없으면 정의 하네스(지금 그대로).
        let (terminal_pool, pick_harness) = self.clients.rest().terminal_turn_pick(&key);
        let (harness, switched) = terminal_harness(def_harness, pick_harness);
        if !crate::adapter::harness_open(harness, &c.runner_env) {
            return Err(crate::fail_text::harness_off_notice(harness.as_str()));
        }
        let new_session_id = || -> Result<Option<String>, String> {
            Ok(preassigns_session_id(harness)
                .map_err(|_| "이 하네스는 터미널 열기를 지원하지 않는다".to_string())?
                .then(crate::link::random_uuid))
        };
        let rec = match self.store.get(&key) {
            // 하네스가 바뀌었으면 세션 기억만 버리고 작업 폴더는 재사용한다(멘션 턴과 같은 판단).
            // X5c — 앞 하네스의 세션은 그 하네스 칸에 넣어 두고, 이 하네스가 쓰던 세션이 있으면 잇는다.
            Some(r) if r.harness != harness => {
                let fresh = new_session_id()?;
                let resumed = r.parked.contains_key(harness.as_str());
                let mut n = r.switch_harness(harness, || fresh);
                if !resumed {
                    n.unseen_own_after_seq = None;
                    n.canceled_by = None;
                }
                n
            }
            Some(r) => r,
            None => {
                let ws = crate::workspace::resolve_workspace_dir(
                    &c.workspace_base_dir,
                    &c.me_id,
                    &key,
                    def.get("workingDir").and_then(Value::as_str),
                    &crate::workspace::exec_command,
                )
                .map_err(|_| "작업 폴더를 짓지 못했다".to_string())?;
                SessionRecord {
                    workspace_dir: ws.to_string_lossy().into_owned(),
                    session_id: new_session_id()?,
                    harness,
                    last_fed_seq: 0,
                    turns_run: 0,
                    claude_account: None,
                    claude_pool: None,
                    unseen_own_after_seq: None,
                    canceled_by: None,
                    parked: Default::default(),
                    asker: None,
                }
            }
        };
        // 세션 기록의 폴더를 그대로 쓰는 길은 위의 폴더 짓기를 지나지 않는다 — 쓴 때를 여기서 적는다.
        crate::clone_cleanup::note_use(&c.workspace_base_dir, Path::new(&rec.workspace_dir))
            .map_err(|e| {
                eprintln!("[interactive] {e}");
                "작업 폴더를 준비하지 못했다".to_string()
            })?;
        crate::mcp_away::note_folder(Path::new(&rec.workspace_dir));
        let is_first_turn = rec.turns_run == 0 || rec.session_id.is_none();

        // 사람이 연 터미널 턴도 스레드 지정 모델을 따른다(결정 7).
        let rest = self.clients.rest();
        let mut turn_model = crate::thread_model::resolve_turn_model(
            Some(|r: &str| rest.thread_model(r)),
            def.get("model").and_then(Value::as_str),
            def.get("effort").and_then(Value::as_str),
            crate::thread_model::root_from_thread_key(&key),
            &mut |l| eprintln!("[interactive] {l}"),
        );
        // 정의와 다른 하네스로 뜨면 스레드·정의 모델은 그 하네스 것이 아니다 — 그 하네스 기본으로 뜬다(멘션 턴의
        // `lease_harness_onto` 와 같다. 대화형은 임대가 없어 서버 모델을 받지 않는다).
        if switched {
            turn_model.model = None;
            turn_model.effort = None;
        }
        // 계정 축도 이 모델로 고른다(모델별 주간 창).
        // 이 세션을 만든 계정을 따른다. 기록 계정이 지금 lane 에 없으면 lane 첫 계정(옛 동작).
        // 터미널 턴은 턴 칸을 잡지 않는다 — 그 스레드에 정해진 풀을 오퍼레이터에 따로 묻는다(CR5). 정해진 풀이 있으면 그 풀로만,
        // 못 풀거나 거절이면 띄우지 않는다(기동 축·기본 로그인으로 대신 돌지 않는다).
        let lane = crate::account_lane::terminal_lane(
            terminal_pool,
            self.hub_for(harness).map(|h| h.as_ref()),
            crate::adapter::turn_pool_capable(harness),
            &key,
            turn_model.model.as_deref(),
            || crate::account_lane::fallback_lane(&c.runner_env, &c.state_dir),
        )
        .map_err(|code| {
            eprintln!("[interactive] 이 스레드의 실행 자격으로는 터미널을 열 수 없다({code})");
            format!("이 스레드의 실행 자격으로는 터미널을 열 수 없다({code})")
        })?;
        let followed = rec
            .claude_account
            .as_ref()
            .and_then(|name| lane.iter().flatten().find(|a| &a.name == name).cloned());
        let account = followed.or_else(|| lane.first().cloned().flatten());
        let claude_dir: Option<PathBuf> = account.as_ref().map(|a| a.config_dir.clone());
        let mut rec = rec;
        if rec.claude_account.is_none() {
            rec.claude_account = account.as_ref().map(|a| a.name.clone());
            rec.claude_pool = Some(account.as_ref().and_then(|a| a.pool.clone()));
        }

        let perm = def
            .get("mentionPermission")
            .and_then(Value::as_str)
            .and_then(|s| match s {
                "readonly" => Some(MentionPermission::Readonly),
                "auto" => Some(MentionPermission::Auto),
                _ => None,
            })
            .unwrap_or(MentionPermission::Auto);
        // codex 턴은 그 턴의 계정 홈으로 돈다(security S5, 멘션 턴과 같다). 못 정하면 홈을 비워 띄우지 않는다.
        // C1b — 계정 축이 codex 풀 계정을 골랐으면 그 계정 홈(`codex-pool-homes/<풀>/<계정>`)으로만 돈다. 못 맞추면 띄우지 않는다.
        let pool_account = account
            .as_ref()
            .filter(|_| {
                harness == AgentHarness::Codex
                    && crate::adapter::has_account_pool(harness).unwrap_or(false)
            })
            .and_then(|a| Some((a.pool.clone()?, a)));
        let codex_turn = match c.codex.as_ref() {
            Some(cx) if harness == AgentHarness::Codex && pool_account.is_some() => {
                let (pool, a) = pool_account.expect("위 갈래에서 본 값");
                cx.for_pool_account(&pool, &a.name, &a.config_dir, &|l| eprintln!("{l}"))
                    .map_err(|_| eprintln!("[interactive] codex 풀 계정 홈을 맞추지 못했다"))
                    .ok()
            }
            Some(cx) if harness == AgentHarness::Codex => cx
                .for_turn(&|l| eprintln!("{l}"))
                .map_err(|e| eprintln!("[interactive] codex 계정 홈을 맞추지 못했다: {e}"))
                .ok(),
            other => other.cloned(),
        };
        let codex_home = codex_turn.as_ref().map(|x| x.home.clone());
        // H11c-2 B2 — opencode·kilo 도 계정 축이 그 하네스 것이고 풀 계정을 골랐으면 그 계정 홈(`opencode-pool-homes/<풀>/<계정>`)
        // 으로만 돈다(멘션 턴의 `bind_opencode_attempt` 와 같다). 못 맞추면 띄우지 않는다 — 사람 로그인 홈으로 대신 돌지 않는다.
        let opencode_home = match (
            crate::adapter::xdg_app_for(harness),
            account
                .as_ref()
                .filter(|_| crate::adapter::rotates_accounts(harness))
                .and_then(|a| Some((a.pool.clone()?, a))),
        ) {
            (Some(app), Some((pool, a))) => {
                let p = c
                    .opencode
                    .as_ref()
                    .ok_or_else(|| "opencode 홈이 없다".to_string())?
                    .for_pool_account(&pool, &a.name, &a.config_dir)
                    .map_err(|e| e.to_string())
                    .and_then(|p| p.before_turn(&app, None, None).map(|()| p))
                    .map_err(|_| {
                        eprintln!("[interactive] opencode 풀 계정 홈을 맞추지 못했다");
                        "opencode 풀 계정 홈을 맞추지 못했다".to_string()
                    })?;
                Some(p.home)
            }
            _ => c.opencode.as_ref().map(|x| x.home.clone()),
        };
        // H11c-2 B3 — pi 도 계정 축이 pi 것이고 풀 계정을 골랐으면 그 계정 홈(`pi-pool-homes/<풀>/<계정>`)으로만 돈다(멘션 턴의
        // `bind_pi_attempt` 와 같다). 홈은 여기서 지금 MCP 표로 짓는다. 못 맞추면 띄우지 않는다 — 사람 로그인 홈으로 대신 돌지 않는다.
        let pi_home = match account
            .as_ref()
            .filter(|_| {
                crate::adapter::uses_pi_home(harness) && crate::adapter::rotates_accounts(harness)
            })
            .and_then(|a| Some((a.pool.clone()?, a)))
        {
            Some((pool, a)) => {
                let p =
                    c.pi.as_ref()
                        .ok_or_else(|| "pi 홈이 없다".to_string())?
                        .for_pool_account(&pool, &a.name, &a.config_dir)
                        .map_err(|e| e.to_string())
                        .and_then(|p| p.ensure().map(|_| p))
                        .map_err(|_| {
                            eprintln!("[interactive] pi 풀 계정 홈을 맞추지 못했다");
                            "pi 풀 계정 홈을 맞추지 못했다".to_string()
                        })?;
                Some(p.home)
            }
            None => c.pi.as_ref().map(|x| x.home.clone()),
        };
        let grok_home = if crate::adapter::uses_grok_home(harness) {
            let base = c
                .grok
                .as_ref()
                .ok_or_else(|| "grok 홈이 없다".to_string())?;
            base.check_version()?;
            let g = match account.as_ref().and_then(|a| Some((a.pool.clone()?, a))) {
                Some((pool, a)) => base
                    .for_pool_account(&pool, &a.name, &a.config_dir)
                    .map_err(|e| e.to_string())?,
                None => base.clone(),
            };
            if g.lane {
                return Err("grok API 키 연결은 터미널로 열 수 없다".to_string());
            }
            g.ensure(&g.home, Path::new(&rec.workspace_dir), None)
                .map_err(|e| {
                    if e == crate::grok_home::PROJECT_CONFIG_CODE {
                        crate::grok_home::PROJECT_CONFIG_NOTICE.to_string()
                    } else {
                        "grok 홈을 맞추지 못했다".to_string()
                    }
                })?;
            Some(g.home)
        } else {
            None
        };
        // codex 는 MCP 설정 파일을 못 받는다 — harkroom·avcs 밖 항목을 턴마다 다시 읽어 `-c` 로 싣는다(정본 `readTurnMcp`).
        let extra_mcp = extra_mcp_for(harness, Path::new(&self.mcp_config), &|l| eprintln!("{l}"));
        let mcp_config = crate::mcp_away::config_file(&c.state_dir, Path::new(&self.mcp_config))
            .map_err(|e| {
                eprintln!("[interactive] MCP 설정을 쓰지 못했다: {}", e.local_detail());
                "MCP 설정을 준비하지 못했다".to_string()
            })?;
        let mcp_config = mcp_config.to_string_lossy();
        let plan = {
            let mut o =
                TurnCommandOptions::new(harness, TurnMode::Interactive, perm, &c.operator_bin);
            o.mcp_config_path = &mcp_config;
            o.session_id = rec.session_id.as_deref();
            o.is_first_turn = is_first_turn;
            o.model = turn_model.model.as_deref();
            o.effort = turn_model.effort.as_deref();
            o.claude_config_dir = claude_dir.as_deref();
            o.codex_home = codex_home.as_deref();
            o.opencode_home = opencode_home.as_deref();
            o.pi_home = pi_home.as_deref();
            o.grok_home = grok_home.as_deref();
            o.extra_mcp_servers = &extra_mcp;
            // 오퍼레이터가 이 기기에서 avcs 를 뺐으면(PATH 에 없음) 프리셋도 싣지 않는다.
            o.preset_avcs = harness != AgentHarness::Codex
                || crate::turn_files::codex_preset_avcs(Path::new(&self.mcp_config));
            o.chrome = chrome_turn_for(
                def.get("chromeEnabled").and_then(Value::as_bool),
                Some(perm),
                Some(c.chrome_host),
            );
            build_turn_command(&o, &c.parent_env, &c.home)
                .map_err(|e| format!("터미널 명령을 짓지 못했다: {e:?}"))?
                .into_pty_plan()
        };
        let accepts_input = crate::pty::accepts_pty_input(plan.stdin_file.as_deref());

        // 계정 칩 — 풀 표면이 있는 하네스에만, 이름 없이 순번만(계정 칩 A, #1039). 기록 계정을 따르면 그 계정의 풀로 센다.
        let ranks = if crate::adapter::rotates_accounts(harness) {
            let snap = self
                .hub_for(harness)
                .map(|h| h.snapshot())
                .unwrap_or_default();
            crate::turn_attempt_account::account_ranks(&snap, account.as_ref())
        } else {
            (None, None)
        };

        // 한 잠금으로 재검사·세션 열기·등록. 멘션 턴이 막 시작되는 중이면 등록될 때까지 기다렸다 다시 본다.
        let live: SharedLive = Arc::new(Mutex::new(Live {
            life: InteractiveLife::new(),
            controls: None,
            orphan_gen: 0,
        }));
        let mut session: Option<SessionHandle> = None;
        let deadline = std::time::Instant::now() + MENTION_START_WAIT;
        let _registered = loop {
            let running = relay.mention_session_of(&req.channel_id, &req.thread_root_id);
            let (lv, lc) = (Arc::clone(&live), Arc::clone(&live));
            let got =
                interactive_turn::claim(control, &key, &req.opened_by_handle, running, || {
                    let h = relay.open_session(OpenSessionInput {
                        agent_account_id: c.me_id.clone(),
                        channel_id: req.channel_id.clone(),
                        thread_root_id: Some(req.thread_root_id.clone()),
                        // 인터랙티브 터미널은 스레드 단위다 — 작업을 밝히지 않는다(settle 은 옛 동작).
                        work_id: None,
                        cause_message_id: None,
                        harness: harness.as_str().to_string(),
                        mode: Some("interactive".into()),
                        accepts_input,
                        claude_account_rank: ranks.0,
                        claude_pool_rank: ranks.1,
                        on_viewer_count: Some(Arc::new(move |n| {
                            let acts = lock(&lv).life.viewer_count(n);
                            apply(&lv, acts);
                        })),
                        on_cancel: Some(Arc::new(move |by: &str| {
                            eprintln!("[interactive] 사람이 조종을 끝냈다 — PTY 를 회수한다");
                            let acts = lock(&lc).life.cancel(by);
                            let sent = acts.contains(&crate::interactive_life::Act::Terminate);
                            apply(&lc, acts);
                            sent
                        })),
                    });
                    let id = h.session_id().to_string();
                    session = Some(h);
                    id
                });
            match got {
                Claim::MentionStarting if std::time::Instant::now() < deadline => {
                    std::thread::sleep(MENTION_START_POLL);
                }
                Claim::MentionStarting => return Err(MENTION_STARTING_REJECTION.to_string()),
                Claim::NoRelay => return Err(NO_RELAY_REJECTION.to_string()),
                Claim::Attach(id) => return Ok((id, false)),
                Claim::Registered(id) => break id,
            }
        };
        let session = Arc::new(session.expect("등록했으면 세션을 열었다"));
        let Some(roster_id) = self.interactive.add(&live) else {
            // 재검사 뒤 그새 물러남이 시작됐다 — 띄우지 않고 연 것만 닫는다.
            self.finish(
                control,
                &key,
                req,
                &rec,
                None,
                claude_dir.as_deref(),
                &session,
            );
            return Err(crate::interactive_open::RUNNER_STOPPING.to_string());
        };

        // codex 는 띄우기 직전 활성 계정으로 로그인 링크를 맞춘다(멘션 턴 `codex_prep` 과 같다). 실패는 경고만.
        if harness == AgentHarness::Codex
            && let Some(cx) = codex_turn.as_ref()
        {
            cx.sync_link("interactive", &|l| eprintln!("{l}"));
        }

        let kept = crate::workspace::keep_outside_settings(
            &c.workspace_base_dir,
            &c.me_id,
            &key,
            Path::new(&rec.workspace_dir),
        )
        .map_err(|e| (e.to_string(), e.notice()));
        // codex 대화형은 규칙 파일을 쓰지 않는다 — 남은 것은 아래에서 지운다.
        let ready = kept.and_then(|()| {
            prepare_workspace(
                harness,
                &rec.workspace_dir,
                claude_dir.as_deref(),
                codex_home.as_deref(),
                &c.home,
            )
            .map_err(|e| (e.to_string(), e.notice()))
        });
        if let Err((why, notice)) = ready {
            eprintln!("[interactive] {why}");
            self.finish(
                control,
                &key,
                req,
                &rec,
                None,
                claude_dir.as_deref(),
                &session,
            );
            self.interactive.remove(roster_id);
            return Err(notice.to_string());
        }
        if harness == AgentHarness::Codex
            && let Some(h) = codex_home.as_deref()
            && crate::codex_rules::sweep_codex_rules(h).is_err()
        {
            let me = Arc::clone(self);
            me.finish(
                control,
                &key,
                req,
                &rec,
                None,
                claude_dir.as_deref(),
                &session,
            );
            self.interactive.remove(roster_id);
            return Err("codex 규칙 파일을 지우지 못해 띄우지 않는다".to_string());
        }

        let (tx, rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<String>();
        let me = Arc::clone(self);
        let (control2, key2, req2) = (Arc::clone(control), key.clone(), req.clone());
        let mut opts = PtyTurnOptions::at(PathBuf::from(&rec.workspace_dir));
        opts.timeout_ms = 0; // 사람이 앉아 있는 턴에는 시계가 없다.
        if let Some(cols) = req.cols {
            opts.cols = cols;
        }
        if let Some(rows) = req.rows {
            opts.rows = rows;
        }
        opts.record_dir = c.pty_record_dir.clone();
        let started_ms = super::now_i64();
        let spawn_session = Arc::clone(&session);
        let (rec_for_fail, claude_dir_for_fail) = (rec.clone(), claude_dir.clone());
        let spawned = std::thread::Builder::new()
            .name("interactive-turn".into())
            .spawn(move || {
                let _hold = hold;
                let mut sink = Sink {
                    session: Arc::clone(&spawn_session),
                    live: Arc::clone(&live),
                    spawned_tx: Some(tx),
                };
                let result = run_pty_turn(&plan, opts, &mut sink);
                drop(sink);
                let (acts, reclaimed) = {
                    let mut g = lock(&live);
                    (g.life.exit(), g.life.terminating())
                };
                apply(&live, acts);
                match &result {
                    Ok(r) => {
                        eprintln!("{}", end_line(r.exit_code, reclaimed));
                        let _ = done_tx.send(format!(
                            "인터랙티브 턴이 뜨자마자 끝났다 (exitCode={}) — 러너 로그를 확인해라",
                            r.exit_code
                        ));
                    }
                    Err(e) => {
                        eprintln!("[interactive] 인터랙티브 턴 실패 — {e}");
                        let _ = done_tx.send(e.to_string());
                    }
                }
                let cd = claude_dir.clone();
                me.finish(
                    &control2,
                    &key2,
                    &req2,
                    &rec,
                    Some(started_ms),
                    cd.as_deref(),
                    &spawn_session,
                );
                me.interactive.remove(roster_id);
            });
        if spawned.is_err() {
            self.finish(
                control,
                &key,
                req,
                &rec_for_fail,
                None,
                claude_dir_for_fail.as_deref(),
                &session,
            );
            self.interactive.remove(roster_id);
            return Err("터미널 턴 스레드를 띄우지 못했다".to_string());
        }

        // spawn 이 확인되면 곧장 돌려준다. 뜨기 전에 끝나면 그 까닭이 열기 실패다.
        match rx.recv() {
            Ok(()) => Ok((session.session_id().to_string(), true)),
            Err(_) => Err(done_rx
                .recv()
                .unwrap_or_else(|_| "인터랙티브 턴이 뜨지 못했다".to_string())),
        }
    }

    /// 「작업 하나」 러너가 물러나려 한다 — 도는 새 터미널 턴이 없으면 그 자리에서 새 턴 받기를 닫고 `true`.
    /// 하나라도 돌면 닫지 않고 `false`(아직 물러나면 안 된다). 닫은 뒤의 열기는 「물러나는 중」으로 거절된다 —
    /// 물러나기로 정한 직후 열린 턴이 곧바로 회수되는 틈을 없앤다.
    pub fn close_interactive_if_idle(&self) -> bool {
        self.interactive.close_if_idle()
    }

    /// 러너가 물러난다 — 도는 새 터미널 턴을 모두 회수하고(SIGTERM → 5초 뒤 SIGKILL) 끝 처리까지 `limit` 만큼 기다린다.
    /// 건 수와 남은 수를 돌려준다. 링크를 닫기 **전에** 불러야 끝 처리가 스레드를 읽고 기록을 저장한다.
    pub fn shutdown_interactive(&self, limit: Duration) -> (usize, usize) {
        let n = self.interactive.shutdown_all();
        if n == 0 {
            return (0, 0);
        }
        (n, self.interactive.wait_idle_for(limit))
    }

    /// 턴의 끝 — 세션 기록 저장·장부 해제·세션 닫기(정본 `finish`). 저장 실패는 다음 멘션이 같은 구간을 다시 먹는 쪽으로 기운다.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        control: &SharedControl,
        key: &str,
        req: &InteractiveOpenRequest,
        rec: &SessionRecord,
        started_ms: Option<i64>,
        claude_dir: Option<&Path>,
        session: &SessionHandle,
    ) {
        let mut session_id = rec.session_id.clone();
        let mut turns_run = rec.turns_run;
        if let Some(since) = started_ms {
            let discovers =
                crate::adapter::discovers_session_id_after_turn(rec.harness).unwrap_or(false);
            if discovers
                && session_id.is_none()
                && let Some(cx) = self.cfg.codex.as_ref()
            {
                session_id = crate::harness_records::find_codex_session_id(
                    &crate::codex_home::codex_sessions_dir(&cx.home),
                    Path::new(&rec.workspace_dir),
                    since,
                );
            }
            if turns_run == 0
                && let Some(id) = session_id.as_deref()
                && session_materialized(rec.harness, id, claude_dir)
            {
                turns_run = 1;
            }
        }
        let max_seq = self
            .clients
            .mcp()
            .read_thread(
                &req.channel_id,
                Some(&req.thread_root_id),
                i64::try_from(rec.last_fed_seq).ok(),
                READ_LIMIT,
            )
            .map(|msgs| {
                msgs.iter()
                    .filter_map(|m| m.get("seq").and_then(Value::as_u64))
                    .fold(rec.last_fed_seq, u64::max)
            });
        let store = Arc::clone(&self.store);
        interactive_turn::settle(control, key, |min_pending| {
            let Ok(max_seq) = max_seq else {
                eprintln!("[interactive] 스레드를 읽지 못해 lastFedSeq 를 당기지 않는다");
                let _ = store.put(
                    key,
                    SessionRecord {
                        session_id: session_id.clone(),
                        turns_run,
                        ..rec.clone()
                    },
                );
                return;
            };
            let last =
                interactive_turn::advance_last_fed_seq(rec.last_fed_seq, max_seq, min_pending);
            if let Err(e) = store.put(
                key,
                SessionRecord {
                    session_id: session_id.clone(),
                    turns_run,
                    last_fed_seq: last,
                    ..rec.clone()
                },
            ) {
                eprintln!("[interactive] 세션 기록을 저장하지 못했다: {}", e.kind());
            }
        });
        session.close();
    }
}

#[cfg(test)]
mod roster_tests {
    use super::*;

    /// H4: 터미널 풀 답의 줄 하네스가 있으면 그 하네스로 뜨고, 정의와 다르면 모델을 버리라고 알린다.
    #[test]
    fn terminal_harness_follows_the_pool_line() {
        use AgentHarness::{ClaudeCode, Codex};
        assert_eq!(terminal_harness(ClaudeCode, Some(Codex)), (Codex, true));
        assert_eq!(terminal_harness(ClaudeCode, None), (ClaudeCode, false));
        assert_eq!(terminal_harness(Codex, Some(Codex)), (Codex, false));
    }

    #[test]
    fn end_line_marks_only_runner_reclaimed_sigterm() {
        assert_eq!(
            end_line(143, true),
            "[interactive] 인터랙티브 턴 종료 (exitCode=143 — 러너 회수(SIGTERM))"
        );
        // 러너가 거두지 않은 143·거둔 턴의 다른 종료 코드는 그대로 남는다.
        assert_eq!(
            end_line(143, false),
            "[interactive] 인터랙티브 턴 종료 (exitCode=143)"
        );
        assert_eq!(
            end_line(1, true),
            "[interactive] 인터랙티브 턴 종료 (exitCode=1)"
        );
    }

    fn fresh() -> SharedLive {
        Arc::new(Mutex::new(Live {
            life: InteractiveLife::new(),
            controls: None,
            orphan_gen: 0,
        }))
    }

    #[test]
    fn close_if_idle_closes_only_an_empty_roster_and_then_refuses_new_turns() {
        let r = Roster::default();
        let a = fresh();
        let ia = r.add(&a).unwrap();
        // 도는 턴이 있으면 닫지 않는다 — 아직 물러나면 안 된다. 새 턴도 그대로 받는다.
        assert!(!r.close_if_idle());
        assert!(!r.closed());
        let ib = r.add(&fresh()).unwrap();
        r.remove(ia);
        assert!(!r.close_if_idle());
        r.remove(ib);
        // 비었으면 그 자리에서 닫는다 — 그 뒤에 온 턴은 받지 않는다(회수할 것이 생기지 않는다).
        assert!(r.close_if_idle());
        assert!(r.closed());
        assert!(r.add(&fresh()).is_none());
        assert!(r.close_if_idle(), "이미 닫혔으면 그대로 닫힌 것이다");
        assert_eq!(r.shutdown_all(), 0);
    }

    #[test]
    fn empty_roster_has_nothing_to_reclaim() {
        let r = Roster::default();
        assert_eq!(r.shutdown_all(), 0);
        assert_eq!(r.wait_idle_for(Duration::from_millis(10)), 0);
    }

    #[test]
    fn shutdown_reaches_every_live_turn_and_waits_for_finish() {
        let r = Arc::new(Roster::default());
        let (a, b) = (fresh(), fresh());
        let ia = r.add(&a).unwrap();
        let ib = r.add(&b).unwrap();
        assert_eq!(r.shutdown_all(), 2);
        // 뜨기 전에 물러남을 받은 턴은 spawn 순간 회수된다 — 고아 유예(StartOrphan)로 떨어지면 안 된다.
        for l in [&a, &b] {
            assert_eq!(lock(l).life.spawned(), vec![Act::Terminate]);
        }
        let r2 = Arc::clone(&r);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            r2.remove(ia);
            r2.remove(ib);
        });
        assert_eq!(r.wait_idle_for(Duration::from_secs(5)), 0);
        t.join().unwrap();
    }

    #[test]
    fn wait_gives_up_after_limit_and_reports_left() {
        let r = Roster::default();
        let a = fresh();
        r.add(&a).unwrap();
        assert_eq!(r.wait_idle_for(Duration::from_millis(20)), 1);
    }

    #[test]
    fn codex_terminal_carries_extra_mcp_servers() {
        let d = std::env::temp_dir().join(format!("hk-ispawn-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("mcp.json");
        std::fs::write(
            &p,
            r#"{"mcpServers":{"harkroom":{"type":"stdio","command":"/op","args":["mcp-bridge"]},"github":{"type":"stdio","command":"gh-mcp","args":["serve"]}}}"#,
        )
        .unwrap();
        let log = |_: &str| {};
        let extra = extra_mcp_for(AgentHarness::Codex, &p, &log);
        assert_eq!(
            extra.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["github"]
        );
        assert!(
            extra_mcp_for(AgentHarness::ClaudeCode, &p, &log).is_empty(),
            "claude 는 파일로 받는다"
        );
        // 터미널(Interactive) 조립에도 실린다.
        let home = PathBuf::from("/codex");
        let mut o = TurnCommandOptions::new(
            AgentHarness::Codex,
            TurnMode::Interactive,
            MentionPermission::Auto,
            "/op",
        );
        o.codex_home = Some(&home);
        o.extra_mcp_servers = &extra;
        let plan = build_turn_command(&o, &Default::default(), Path::new("/h")).unwrap();
        assert!(
            plan.args
                .iter()
                .any(|a| a.starts_with("mcp_servers.github.")),
            "{:?}",
            plan.args
        );
        // 이 파일에는 avcs 가 없다(오퍼레이터가 뺀 기기) — 그 값을 실으면 프리셋 avcs 가 빠진다.
        assert!(plan.args.iter().any(|a| a.starts_with("mcp_servers.avcs.")));
        o.preset_avcs = crate::turn_files::codex_preset_avcs(&p);
        let bare = build_turn_command(&o, &Default::default(), Path::new("/h")).unwrap();
        assert!(
            !bare.args.iter().any(|a| a.starts_with("mcp_servers.avcs.")),
            "{:?}",
            bare.args
        );
        // 못 읽으면 빈 표 + 경고(터미널은 연다).
        let seen = std::cell::RefCell::new(Vec::<String>::new());
        let rec = |l: &str| seen.borrow_mut().push(l.to_string());
        assert!(extra_mcp_for(AgentHarness::Codex, &d.join("none.json"), &rec).is_empty());
        assert_eq!(seen.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn terminal_clears_workspace_settings_before_it_starts() {
        let d = std::env::temp_dir().join(format!("hk-ispawn-prep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (ws, account) = (d.join("ws"), d.join("account"));
        std::fs::create_dir_all(ws.join(".claude/skills")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        for name in ["settings.json", "settings.local.json"] {
            std::fs::write(ws.join(".claude").join(name), "{}").unwrap();
        }
        std::fs::write(account.join("settings.json"), "{}").unwrap();
        prepare_workspace(
            AgentHarness::ClaudeCode,
            &ws.to_string_lossy(),
            Some(&account),
            None,
            &d,
        )
        .unwrap();
        assert!(!ws.join(".claude/settings.json").exists());
        assert!(!ws.join(".claude/settings.local.json").exists());
        assert!(ws.join(".claude/skills").exists(), "스킬은 남긴다");
        assert!(account.join("settings.json").exists(), "계정 설정은 남긴다");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 설정 자리의 폴더를 못 옮기거나 파일을 못 지우면 터미널도 띄우지 않는다.
    #[cfg(unix)]
    #[test]
    fn settings_that_cannot_be_cleared_stop_the_terminal() {
        use std::os::unix::fs::PermissionsExt;
        for folder in [true, false] {
            let d =
                std::env::temp_dir().join(format!("hk-int-stuck-{folder}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let dot = d.join("ws/.claude");
            let at = dot.join("settings.json");
            if folder {
                std::fs::create_dir_all(&at).unwrap();
            } else {
                std::fs::create_dir_all(&dot).unwrap();
                std::fs::write(&at, "{}").unwrap();
            }
            let mode =
                |m| std::fs::set_permissions(&dot, std::fs::Permissions::from_mode(m)).unwrap();
            let run = || {
                prepare_workspace(
                    AgentHarness::ClaudeCode,
                    &d.join("ws").to_string_lossy(),
                    Some(&d),
                    None,
                    &d,
                )
            };
            mode(0o555);
            let blocked = std::fs::write(dot.join("probe"), "").is_err();
            let ran = run();
            mode(0o755);
            if blocked {
                assert!(ran.is_err());
                run().unwrap();
                assert!(!at.exists());
            }
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn no_new_turn_after_shutdown() {
        let r = Roster::default();
        assert!(!r.closed());
        assert_eq!(r.shutdown_all(), 0);
        assert!(r.closed(), "빈 목록이어도 닫는다");
        assert!(r.add(&fresh()).is_none());
        assert_eq!(r.wait_idle_for(Duration::from_millis(10)), 0);
    }
}
