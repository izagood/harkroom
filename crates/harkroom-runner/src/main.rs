//! `harkroom-runner` — Rust 러너 기동(L3d-3b-2). 설정을 읽고 오퍼레이터 링크에 붙은 뒤 인박스 폴 루프를 돈다.
//!
//! **기본 러너는 node 다.** 이 실행 파일은 오퍼레이터가 에이전트별로 `runner: "rust"` 를 준 에이전트에만 띄운다(B4-5 스위치,
//! C6 뒤). 이 파일이 들어와도 그 스위치가 켜지기 전에는 아무 에이전트도 이것으로 돌지 않는다.
//!
//! 물러나기 차례: 시그널·원격 종료 요청 → 폴 멈춤(`PollLoop::stop`) → 인박스 놓음 알림 → drain(턴 시한 + 5분까지만) →
//! 도는 턴에 물러남 표지(SIGTERM) → 10초 유예 → 남은 PTY 그룹에 SIGKILL → 남은 임대 장부 놓기(박동 멈춤·기록 가리기·끝 알림) → 링크 닫기.

/// 이 crate 의 `eprintln!` — 모든 로그 줄 앞에 시각(UTC)과, 걸려 있으면 세션 표지를 붙인다(`harkroom_proto::log_line`).
/// 줄 본문은 그대로다. (lib 의 것과 같다 — 매크로는 crate 를 넘지 않는다.)
macro_rules! eprintln {
    ($($arg:tt)*) => {
        ::std::eprintln!(
            "{}{}",
            ::harkroom_proto::log_line::head(),
            ::std::format_args!($($arg)*)
        )
    };
}

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harkroom_runner::call_maker::{Names, RunnerMaker, RunnerSink};
use harkroom_runner::config::{load_config, process_env, turn_secrets_dir};
use harkroom_runner::link::{LinkClient, LinkOptions};
use harkroom_runner::mention_admit_deps::{MentionLauncher, ThreadLauncher};
use harkroom_runner::mention_body::{BodyShared, body_fn};
use harkroom_runner::mention_clients::AgentClients;
use harkroom_runner::mention_hooks::{LeaseBook, LeaseHandoff};
use harkroom_runner::mention_ledger::Ledger;
use harkroom_runner::mention_sched::ChannelScheduler;
use harkroom_runner::poll_admit::link_admit_fn;
use harkroom_runner::poll_loop::{AdmitOutcome, BatchContext, LoopHooks, Me, PollLoop, Scheduler};
use harkroom_runner::poll_sched::{RunnerScheduler, Running, spawn_event_pump};
use harkroom_runner::rest::HarkroomError;
use harkroom_runner::runner_boot::{BootFacts, agent_state_dir, maker_config, state_dir_names};
use harkroom_runner::runner_wire::{BundlePoll, ExitPlan, LinkEvents, runner_exit_plan};
use harkroom_runner::thread_claims::ThreadClaims;
use harkroom_runner::turn_attempt_account::MentionSlots;
use serde_json::Value;

/// 물러남 표지 뒤 SIGKILL 전 유예.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

type Link = Arc<LinkClient>;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn exit_with(plan: ExitPlan) -> ! {
    for l in &plan.lines {
        eprintln!("{l}");
    }
    std::process::exit(plan.code);
}

/// 시그널 표지 — 처리기는 표지만 세우고, 지키는 스레드가 폴 루프를 멈춘다(처리기 안에서 잠금을 잡지 않는다).
static STOP_SIGNAL: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_sig: libc::c_int) {
    STOP_SIGNAL.store(true, Ordering::SeqCst);
}

/// 배치마다 짓개의 이름 표를 고치고 받아들인다(이름 바뀜·채널 이름·계정 handle).
struct NamingScheduler {
    inner: RunnerScheduler,
    maker: Arc<RunnerMaker<Link>>,
    poll: Arc<PollLoop>,
}

/// 오퍼레이터가 풀 에이전트의 러너에게 주는 표지(오퍼레이터 `assignments::RUNNER_ONE_JOB_ENV` 와 같은 이름).
const RUNNER_ONE_JOB_ENV: &str = "HARKROOM_RUNNER_ONE_JOB";

impl Scheduler for NamingScheduler {
    fn admit(&self, batch: &Value, ctx: &BatchContext) -> Result<AdmitOutcome, HarkroomError> {
        self.maker.set_names(Names {
            channel_names: ctx.channel_names.clone(),
            handles: ctx.handles.clone(),
            me_handle: self.poll.me().handle,
            agent_ids: Some(ctx.agent_ids.clone()),
        });
        self.inner.admit(batch, ctx)
    }
    fn holding_entries(&self) -> Vec<i64> {
        self.inner.holding_entries()
    }
    fn done_entries(&self) -> Vec<i64> {
        self.inner.done_entries()
    }
    fn drain(&self) {
        self.inner.drain();
    }
    fn idle(&self) -> bool {
        self.inner.idle()
    }
    fn sweep_orphans(&self, held_at_poll: &[i64]) {
        self.inner.sweep_orphans(held_at_poll);
    }
}

fn main() {
    // Windows: HOME 이 없으면 USERPROFILE 로(스레드를 띄우기 전에). 유닉스는 그대로.
    harkroom_os::home::fill_home_from_profile();
    // 판만 묻는 호출 — 설정(오퍼레이터가 심는 env)을 읽기 전에 답한다. 로그 머리 없이 stdout 한 줄.
    if std::env::args()
        .nth(1)
        .is_some_and(|a| harkroom_proto::version_line::is_version_arg(&a))
    {
        println!(
            "{}",
            harkroom_proto::version_line::version_line(
                "harkroom-runner",
                option_env!("HARKROOM_BUILD_VERSION"),
                env!("CARGO_PKG_VERSION"),
                option_env!("HARKROOM_BUILD_COMMIT"),
            )
        );
        return;
    }
    // s121 P3 — 프롬프트 덤프: 조립만 하고 하네스는 띄우지 않는다. 링크·설정 env 를 읽기 전에 답한다(오프라인).
    if std::env::args().nth(1).as_deref() == Some("dump-prompt") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        match harkroom_runner::prompt_dump::run_cli(&args) {
            Ok(line) => println!("{line}"),
            Err(e) => {
                ::std::eprintln!("{e}");
                std::process::exit(2);
            }
        }
        return;
    }
    let env = process_env();
    let config = match load_config(&env) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let started_at_ms = now_ms();
    let provider_lane = env.get("HARKROOM_PROVIDER_LANE").map(String::as_str) == Some("1");
    let mut opts = LinkOptions::new(config.operator_link.clone());
    opts.provider_lane = Some(provider_lane);
    // 오퍼레이터의 「물러나라」(Windows 의 SIGTERM 자리) — 시그널과 같은 표지를 세운다. 유닉스 오퍼레이터는 보내지 않는다.
    opts.on_shutdown = Box::new(|| {
        eprintln!("[main] 오퍼레이터가 물러나라고 했다(runner.shutdown)");
        STOP_SIGNAL.store(true, Ordering::SeqCst);
    });
    // 깨움 신호(E2b, 스위치 `HARKROOM_WAKE_TURN=on`) — 꺼져 있으면 프레임은 그림자다. 폴 루프가 선 뒤 `bind` 한다.
    let wake_signal = Arc::new(harkroom_runner::wake_signal::WakeSignal::new(
        harkroom_runner::wake_signal::wake_turn_enabled(
            env.get(harkroom_runner::wake_signal::WAKE_TURN_ENV)
                .map(String::as_str),
        ),
    ));
    {
        let sig = Arc::clone(&wake_signal);
        opts.on_wake = Box::new(move |f| {
            let note = sig.on_frame(&f);
            if sig.enabled() {
                eprintln!("[wake] 깨움 프레임: {note:?}");
            }
        });
    }
    // 다른 기기가 턴을 넘겨받았다는 통지(V10c) — 멘션 자리·임대 장부가 선 뒤 채운다. 그 전에는 도는 턴이 없다.
    let superseded_cell: Arc<std::sync::OnceLock<(MentionSlots, Arc<LeaseBook>)>> = Arc::default();
    {
        let cell = Arc::clone(&superseded_cell);
        opts.on_lease_superseded = Box::new(move |f| {
            if let Some((slots, book)) = cell.get()
                && slots.on_superseded(&f, |cause| book.lease_id(cause))
            {
                eprintln!("[main] 다른 기기가 이 턴을 넘겨받았다 — 접는다");
            }
        });
    }
    // 지난 러너가 남긴 lane 턴 파일을 기동 때 걷는다(정본 `main.ts` 655 `sweepLaneTurnDir`).
    harkroom_runner::provider_lane::sweep_lane_turn_dir(std::path::Path::new(&config.state_dir));
    // 턴 도중 죽은 러너가 남긴 턴 MCP 설정(다리 열쇠·서버 MCP 토큰)을 지운다.
    harkroom_runner::turn_server_mcp::sweep_on_start(std::path::Path::new(&config.state_dir));
    harkroom_runner::lane_shell_env::sweep(std::path::Path::new(&config.state_dir));
    // 옛 lane 대체 길이 남긴 `lane-mcp.json`(그때의 러너 링크 secret)을 지운다(정본 `sweepLaneMcpConfig`, L3c-3c).
    harkroom_runner::provider_lane::sweep_lane_mcp_config(std::path::Path::new(&config.state_dir));
    // 중계 세션 장부(정본 `relay.ts` 세션 절반)를 링크 고리 셋에 꽂는다 — 빠지면 `interactive.open`·`replay.request`·
    // `input` 이 모두 버려져 「터미널 열기」·턴 화면 보기·관문 화면 답하기가 504 로 끝난다.
    let relay_cell = harkroom_runner::interactive_open::ledger_cell();
    // 새 터미널 턴 띄우개(분기 ③, B-2c) — 짓개가 선 뒤 채운다. 그 전에 온 요청은 「준비 안 됨」으로 답한다.
    let spawner_cell = harkroom_runner::interactive_open::spawner_cell();
    let relay = harkroom_runner::relay_session::RelaySessions::new(
        Some(harkroom_runner::interactive_open::handler(
            relay_cell.clone(),
            spawner_cell.clone(),
            provider_lane,
        )),
        Box::new(|l: &str| eprintln!("{l}")),
    );
    harkroom_runner::interactive_open::fill(&relay_cell, &relay);
    // 링크가 열릴 때마다 열린 턴의 열쇠를 다시 맡긴다 — 손님 묶음은 링크 뒤에 서므로 칸으로 잇는다.
    let clients_cell: harkroom_runner::mention_clients::ClientsCell<Link> = Arc::default();
    opts.on_link_open = harkroom_runner::mention_clients::turn_keys_relink(clients_cell.clone());
    let opts = relay.wire(opts);
    let link: Link = LinkClient::new(opts);
    relay.attach_link(&link);
    link.start();
    if !link.when_connected(Duration::from_secs(10)) {
        eprintln!("오퍼레이터 링크가 10초 안에 붙지 않았다 — 계속 재시도한다");
    }

    let clients = Arc::new(AgentClients::new(
        Arc::clone(&link),
        // 서버에 알리는 러너 판 — 오퍼레이터가 심은 번들 판(`runner_version` 주석).
        harkroom_runner::runner_version::runner_version(|k| std::env::var(k).ok()),
    ));
    let _ = clients_cell.set(Arc::clone(&clients));
    let (me_id, me_handle) = match clients.mcp().me() {
        Ok(v) => v,
        Err(e) => {
            if let Some(p) = runner_exit_plan(&e) {
                exit_with(p);
            }
            eprintln!("내 계정을 읽지 못했다(상태 {:?}) — 물러난다", e.status);
            std::process::exit(1);
        }
    };
    // 하네스는 멘션마다 그 멘션이 읽은 정의에서 정한다(`call_maker::harness_of`) — 기동 때 가정하지 않는다.

    // 에이전트별 상태·작업 폴더 뿌리(정본 `resolveAgentStateDir`) — 작업 폴더 뿌리를 에이전트끼리 나누지 않는다.
    let base = PathBuf::from(&config.state_dir);
    let agent_state = agent_state_dir(
        &base,
        &me_id,
        config.agent_instance.as_deref(),
        &state_dir_names(&base),
    );
    // 지난 프로세스가 비정상 종료해 남긴 스레드별 지시문 파일을 쓸어 낸다(정상 종료면 멘션 끝에 지워져 없다).
    let swept = harkroom_runner::turn_files::sweep_system_prompt_files(&agent_state);
    if swept > 0 {
        eprintln!("[main] 지난 실행이 남긴 지시문 파일 {swept}개를 지웠다");
    }
    // P2a C 턴 키 스위치(기본 꺼짐) — 기동 때 한 번 읽는다.
    let work_key_on = harkroom_runner::work_key::work_key_enabled(
        &me_id,
        &agent_state,
        env.get(harkroom_runner::work_key::WORK_KEY_ENV)
            .map(String::as_str),
    );
    if work_key_on {
        eprintln!("[workKey] 켜짐 — 턴 키를 작업마다 나눈다");
    }
    // 스레드 임대 holder — 이 러너 프로세스 하나(같은 에이전트 러너 둘을 가른다).
    let claim_holder = format!(
        "{}-{}-{started_at_ms}",
        config.operator_link.runner_id,
        std::process::id()
    );
    let home = PathBuf::from(env.get("HOME").cloned().unwrap_or_default());
    let maker_cfg = maker_config(
        &config,
        &env,
        BootFacts {
            me_id: &me_id,
            claim_holder: &claim_holder,
            agent_state,
            home,
        },
    );
    let report_link = Arc::clone(&link);
    // claude 밖 하네스의 계정 축(C1b codex → H11c-2 B1 등록부 `pool_turns` 줄마다) — lane 러너는 계정 풀을 쓰지 않으므로 만들지 않는다.
    let pool_lane_sources = if provider_lane {
        Vec::new()
    } else {
        harkroom_runner::account_lane::LaneSource::pool_axis_sources(
            &maker_cfg.runner_env,
            &maker_cfg.home,
            &me_id,
        )
    };
    let lane_source = harkroom_runner::account_lane::LaneSource::from_env(
        &maker_cfg.runner_env,
        &maker_cfg.home,
        &me_id,
    );
    let mut maker = RunnerMaker::new(
        maker_cfg,
        Arc::clone(&clients),
        Box::new(move |servers: &[String], at: i64| {
            report_link.notify_mcp_auth_rejected(servers, at)
        }),
    );
    // claude 계정 축(L3c-3b·3d, 정본 `loadLane`). API 키 lane 러너는 계정 풀을 쓰지 않고 lane 전용 폴더 하나로 돈다 —
    // 기본 로그인 축으로 하네스를 띄우는 길이 없다. 풀 해석이 실패하면(예: 없는 강제 풀) 정본처럼 뜨지 않는다.
    let source = if provider_lane {
        match harkroom_runner::account_lane::LaneSource::provider_lane(&maker.config().state_dir) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "lane 전용 계정 폴더를 만들지 못했다 — 뜨지 않는다: {}",
                    e.kind()
                );
                std::process::exit(1);
            }
        }
    } else {
        lane_source
    };
    // API 키 연결(정본 `main.ts` 645 `createProviderLane`, L3c-3d2) — lane 러너만. 턴마다 오퍼레이터에 그 턴 키를
    // 마운트하고(REST `PROVIDER_LANE_MOUNT_PATH`) 하네스 env 에만 넣는다. codex lane 홈은 lane 전용 자리(정본
    // `providerLaneCodexDir`) — 거기 로그인(auth.json)이 있으면 띄우지 않는다.
    if provider_lane {
        let (mount_clients, result_link) = (Arc::clone(&clients), Arc::clone(&link));
        let state_dir = maker.config().state_dir.clone();
        let mut deps =
            harkroom_runner::provider_lane::ProviderLaneDeps::new(Box::new(move |cause: &str| {
                mount_clients.rest().mount_provider_lane(cause)
            }));
        deps.turn_secrets_dir = turn_secrets_dir(&env);
        deps.report = Some(Box::new(move |ok, code| {
            result_link.notify_provider_lane_result(ok, code)
        }));
        deps.codex_home = Some(state_dir.join("codex-provider-lane"));
        deps.claude_dir =
            Some(harkroom_runner::account_lane::provider_lane_account(&state_dir).config_dir);
        // 하네스 판(정본 `main.ts` 655 `harnessVersion`) — 턴마다 `--version` 을 묻는다. 없으면 잰 하네스도 늘 「판을 읽지 못함」이었다.
        {
            let base_path = env.get("PATH").cloned();
            let home = maker.config().home.clone();
            let omp_home = state_dir.join("omp-home");
            // lane 러너의 codex 홈(아래 `codex_lane_home` 과 같은 자리) — 판 묻기도 사람 `~/.codex` 가 아니라 여기를 쓴다.
            let codex_home = state_dir.join("codex-provider-lane");
            // lane 러너의 pi 루트(`pi_prep::pi_lane_root` 와 같은 자리) — 판 묻기도 사람 `~/.pi/agent` 가 아니라 여기를 쓴다.
            let pi_home = state_dir.join("pi-provider-lane");
            deps.harness_version = Some(Box::new(move |h| {
                harkroom_runner::lane_version::read_harness_version(
                    h,
                    base_path.as_deref(),
                    &home,
                    Some(&omp_home),
                    Some(&codex_home),
                    Some(&pi_home),
                )
            }));
        }
        deps.state_dir = Some(state_dir);
        maker.set_provider_lane(harkroom_runner::provider_lane::ProviderLane::new(deps));
    }
    // codex 격리 홈(c1, 정본 `main.ts` 361) — lane 러너는 lane 전용 자리, 아니면 `<state>/codex-home` 에 활성 계정 로그인 링크.
    // 이 홈이 없으면 codex 턴은 띄우지 않는다(`codex_home_missing`) — 사람 `~/.codex` 로 돌지 않게.
    {
        let state_dir = maker.config().state_dir.clone();
        let codex = if provider_lane {
            // claude lane 폴더와 같은 검사(security #2141 조건) — 링크·폴더 아님·남의 소유면 거절.
            let home = match harkroom_runner::codex_prep::codex_lane_home(&state_dir) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("codex lane 홈을 만들지 못했다 — 뜨지 않는다: {}", e.kind());
                    std::process::exit(1);
                }
            };
            harkroom_runner::codex_prep::CodexPrep {
                home,
                sync_auth: false,
                env: env.clone(),
                pin: None,
            }
        } else {
            let home = state_dir.join("codex-home");
            // 이 홈은 계정 없는 턴만 쓴다 — 시스템 로그인에만 맞춘다. 계정 턴은 턴마다 `codex-homes/<계정>` 을 쓴다(security S5).
            if let Err(e) = harkroom_runner::codex_home::sync_codex_system_auth(&home, &env) {
                eprintln!("codex 격리 홈을 맞추지 못했다 — 뜨지 않는다: {e}");
                std::process::exit(1);
            }
            harkroom_runner::codex_prep::CodexPrep {
                home,
                sync_auth: true,
                env: env.clone(),
                pin: None,
            }
        };
        // 승인 규칙 파일은 그것을 쓴 턴 동안만 둔다 — 기동 때 남은 것을 지운다(못 지우면 뜨지 않는다).
        if let Err(e) = harkroom_runner::codex_rules::sweep_codex_rules(&codex.home) {
            eprintln!(
                "codex 규칙 파일을 지우지 못했다 — 뜨지 않는다: {}",
                e.kind()
            );
            std::process::exit(1);
        }
        maker.set_codex(codex);
        // opencode·kilo 격리 XDG 홈(o1, 정본 `main.ts` 369~378) — 기동 때 모든 XDG 앱 설정을 쓴다. 실패하면 뜨지 않는다.
        let opencode = harkroom_runner::opencode_prep::OpencodePrep {
            home: state_dir.join("opencode-home"),
            lane: provider_lane,
            mcp_config_path: maker.config().mcp_config_path.clone(),
            user_xdg_config: env.get("XDG_CONFIG_HOME").cloned(),
            user_xdg_data: env.get("XDG_DATA_HOME").cloned(),
            user_home: maker.config().home.clone(),
            skills_dir: Some(harkroom_runner::skills_sync::runner_skills_dir(&state_dir)),
            pool_account: false,
        };
        if let Err(e) = opencode.boot() {
            eprintln!("opencode 홈을 마련하지 못했다 — 뜨지 않는다: {e}");
            std::process::exit(1);
        }
        maker.set_opencode(opencode);
        // pi 격리 루트(p2, 정본 `main.ts` 382~386) — lane 러너는 사람 로그인·제공자를 물려받지 않는 lane 루트(폴더 검사를 지나야 한다).
        // 실패하면 뜨지 않는다 — 사람 `~/.pi/agent` 로 돌지 않게.
        let pi_home = if provider_lane {
            match harkroom_runner::pi_prep::pi_lane_root(&state_dir) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("pi lane 홈을 만들지 못했다 — 뜨지 않는다: {}", e.kind());
                    std::process::exit(1);
                }
            }
        } else {
            harkroom_runner::pi_prep::pi_home_dir(&state_dir)
        };
        let pi = harkroom_runner::pi_prep::PiPrep {
            home: pi_home,
            lane: provider_lane,
            mcp_config_path: maker.config().mcp_config_path.clone(),
            source_dir: harkroom_runner::pi_home::source_pi_dir(&env),
            login_dir: None,
        };
        if let Err(e) = pi.ensure() {
            eprintln!("pi 홈을 마련하지 못했다 — 뜨지 않는다: {e}");
            std::process::exit(1);
        }
        maker.set_pi(pi);
        // grok 홈은 턴 직전에 짓는다(작업 폴더 신뢰를 함께 적는다). lane 러너는 사람 로그인을 물려받지 않는 자리를 쓴다.
        maker.set_grok(harkroom_runner::grok_home::GrokPrep {
            home: state_dir.join(if provider_lane {
                "grok-provider-lane"
            } else {
                "grok-home"
            }),
            lane: provider_lane,
            mcp_config_path: maker.config().mcp_config_path.clone(),
            login_dir: harkroom_runner::grok_home::source_grok_dir(
                env.get("GROK_HOME").map(String::as_str),
                &maker.config().home,
            ),
            base_path: env.get("PATH").cloned(),
            user_home: maker.config().home.clone(),
            operator_bin: maker.config().operator_bin.clone(),
        });
        // omp 러너 전용 홈(o2, 정본 `main.ts` 388) — HOME·agentdir·오버레이·빈 cwd 를 한 루트에 둔다(저장소 설정을 신뢰를 묻지
        // 않고 읽기 때문이다). 루트는 lane 폴더와 같은 검사를 지나야 쓴다. 실패하면 뜨지 않는다 — 사람 `~/.omp` 로 돌지 않게.
        let omp_home = match harkroom_runner::omp_prep::omp_home_root(&state_dir) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("omp 홈을 만들지 못했다 — 뜨지 않는다: {}", e.kind());
                std::process::exit(1);
            }
        };
        let omp = harkroom_runner::omp_prep::OmpPrep {
            home: omp_home,
            mcp_config_path: maker.config().mcp_config_path.clone(),
            state_dir: state_dir.clone(),
        };
        if let Err(e) = omp.ensure() {
            eprintln!("omp 홈을 마련하지 못했다 — 뜨지 않는다: {e}");
            std::process::exit(1);
        }
        maker.set_omp(omp);
    }
    match harkroom_runner::account_lane::AccountLaneHub::start(
        source,
        maker.store(),
        Arc::new(|l: &str| eprintln!("{l}")),
    ) {
        Ok(hub) => {
            let s = hub.snapshot();
            let n = s.lane.iter().flatten().count();
            eprintln!(
                "claude 계정 {n}개 (풀: {})",
                s.pool.as_deref().unwrap_or("기본(뿌리)")
            );
            maker.set_accounts(hub);
        }
        Err(e) => {
            eprintln!("claude 계정 축을 정하지 못했다 — 뜨지 않는다: {e}");
            std::process::exit(1);
        }
    }
    // claude 밖 하네스마다 계정 축(C1b → B1). 못 읽어도 러너는 뜬다 — 그 하네스 턴은 빈 축(`[None]`)으로 지금 길(codex 는
    // `active.json` 계정)을 탄다. 오류 글에는 경로·풀 이름이 있을 수 있다 — 싣지 않는다.
    for src in pool_lane_sources {
        let harness = src.harness;
        let id = harness.as_str();
        match harkroom_runner::account_lane::AccountLaneHub::start(
            src,
            maker.store(),
            Arc::new(|l: &str| eprintln!("{l}")),
        ) {
            Ok(hub) => {
                let n = hub.snapshot().lane.iter().flatten().count();
                eprintln!("{id} 풀 계정 {n}개");
                maker.set_pool_accounts(harness, hub);
            }
            Err(_) => eprintln!("{id} 계정 축을 정하지 못했다 — {id} 턴은 활성 계정 하나로 돈다"),
        }
    }
    maker.set_relay(Arc::clone(&relay));
    let maker = Arc::new(maker);
    install_cleanup_report(&maker, &clients);
    // 조종 장부 — 받아들이기와 인터랙티브 open·끝(B-2c)이 같은 값을 쥔다.
    let control = harkroom_runner::turn_registry::SharedControl::default();
    {
        let (spawn_maker, spawn_control) = (Arc::clone(&maker), Arc::clone(&control));
        harkroom_runner::interactive_open::fill_spawner(
            &spawner_cell,
            Arc::new(move |req| spawn_maker.interactive_open(&spawn_control, req)),
        );
    }

    // 백그라운드 회차(기억 정리 등) — API 키 lane 러너는 돌리지 않는다(키 없이 띄우지 않는다).
    let bg = if provider_lane {
        None
    } else {
        match harkroom_runner::bg_wire::start(&maker) {
            Ok(b) => Some(Arc::new(b)),
            Err(e) => {
                eprintln!("[bg] 주기 스레드를 띄우지 못했다: {}", e.kind());
                None
            }
        }
    };

    // 앞 세대 러너가 끝냈지만 읽음 처리를 못 한 entry(오퍼레이터가 `HARKROOM_HANDOVER_DONE` 으로 심는다) — 처음부터
    // 「끝났다」로 둔다. 다시 띄우지 않고 첫 폴에 읽음 처리만 한다.
    let handover_done = {
        let mut v: Vec<i64> = harkroom_runner::poll_loop::parse_entry_ids(
            env.get("HARKROOM_HANDOVER_DONE").map(String::as_str),
        )
        .into_iter()
        .collect();
        v.sort_unstable();
        v
    };
    if !handover_done.is_empty() {
        eprintln!(
            "[main] 앞 러너가 끝낸 entry {}개를 넘겨받았다 — 다시 띄우지 않고 읽음 처리만 한다",
            handover_done.len()
        );
    }
    let ledger = Arc::new(Mutex::new(Ledger::new(&handover_done, now_ms())));
    let exit_ledger = Arc::clone(&ledger);
    let slots = MentionSlots::default();
    // 턴 비밀 뿌리는 오퍼레이터가 준 값 그대로(없으면 임대 값 가리기만 건너뛴다).
    let book = Arc::new(LeaseBook::with_life(
        clients.lease_life(turn_secrets_dir(&env)),
    ));
    let _ = superseded_cell.set((slots.clone(), Arc::clone(&book)));
    let (tx, rx) = std::sync::mpsc::channel();
    let body = Arc::new(BodyShared {
        ledger: Arc::clone(&ledger),
        slots: slots.clone(),
        book: Arc::clone(&book),
        clients: maker.clients(),
        sched: ChannelScheduler(tx),
        maker: Arc::clone(&maker),
    });
    let launcher: Box<dyn MentionLauncher + Send> = Box::new(ThreadLauncher::new(
        slots.clone(),
        body_fn::<_, RunnerSink, _>(Arc::clone(&body)),
    ));
    let claims = Arc::new(
        ThreadClaims::new(Arc::clone(&clients), claim_holder.clone()).with_work_key(work_key_on),
    );
    let running = Arc::new(Running::default());
    let shutdown_slots = slots.clone();
    let admit = link_admit_fn(
        Arc::clone(&clients),
        Arc::clone(&claims),
        slots,
        Arc::clone(&control),
        now_ms,
    );
    let drain_limit = Duration::from_millis(config.turn_timeout_ms) + Duration::from_secs(5 * 60);
    let poll = PollLoop::new(
        Me {
            id: me_id.clone(),
            handle: me_handle,
        },
        started_at_ms as i64,
    );
    // 「작업 하나」 러너(I1b) — 오퍼레이터가 풀 에이전트에게만 '1' 을 준다. 그 밖의 값·없음은 상주다.
    let one_job = env.get(RUNNER_ONE_JOB_ENV).map(String::as_str) == Some("1");
    let poll = Arc::new(if one_job {
        eprintln!("[main] 작업 하나 러너({RUNNER_ONE_JOB_ENV}=1) — 할 일이 없으면 스스로 물러난다");
        // 폴더 정리 박동(30분)까지 살지 않는다 — 뜰 때 한 번 훑는다.
        harkroom_runner::cleanup_report::tick_now();
        // 터미널·중계 세션이 열려 있으면 물러나지 않는다(사람이 보고 있다).
        // 둘 다 비었으면 그 자리에서 새 터미널 턴 받기를 닫는다 — 물러나기로 정한 뒤에 열린 턴이 곧바로 회수되지 않게.
        // 이 물음은 물러남 판정의 맨 끝에서만 불린다(빈 폴·빈 스케줄러를 본 뒤) — 닫았으면 반드시 물러난다.
        // 백그라운드 회차는 그 앞에서 본다: 일감을 아직 안 물었으면 한 번 묻고, 도는 회차는 끝난 뒤에 물러난다.
        let (busy_relay, busy_maker) = (Arc::clone(&relay), Arc::clone(&maker));
        let busy_bg = bg.clone();
        poll.with_one_job(Box::new(move || {
            !busy_relay.is_empty()
                || !harkroom_runner::bg_wire::may_leave(busy_bg.as_deref(), || {
                    busy_maker.close_interactive_if_idle()
                })
        }))
    } else {
        poll
    });
    let sched = NamingScheduler {
        inner: RunnerScheduler::new(ledger, admit, launcher, Arc::clone(&running))
            .with_drain_limit(drain_limit)
            .with_clock(now_ms),
        maker: Arc::clone(&maker),
        poll: Arc::clone(&poll),
    };

    {
        let kick_poll = Arc::clone(&poll);
        wake_signal.bind(&me_id, Box::new(move || kick_poll.kick()));
        if wake_signal.enabled() {
            eprintln!("[wake] 깨움으로 당기기 켜짐(HARKROOM_WAKE_TURN=on)");
        }
    }
    let (stop_poll, lane_link) = (Arc::clone(&poll), Arc::clone(&link));
    let on_lane_turn: Option<Box<dyn Fn(bool) + Send + Sync>> = if provider_lane {
        Some(Box::new(move |ok| lane_link.notify_provider_lane_turn(ok)))
    } else {
        None
    };
    let events = Arc::new(LinkEvents::new(
        Arc::clone(&clients),
        Box::new(move |at: &str| {
            stop_poll.consider_stop_request(Some(at));
        }),
        Box::new(|p: ExitPlan| exit_with(p)),
        on_lane_turn,
    ));
    if let Err(e) = spawn_event_pump(rx, events, Arc::clone(&running)) {
        eprintln!("스케줄러 사건 받는 쪽을 띄우지 못했다: {e}");
        std::process::exit(1);
    }

    // SIGTERM·SIGINT → 폴 멈춤(도는 턴은 끝까지).
    // SAFETY: 처리기는 원자 표지 하나만 세운다(비동기 시그널 안전).
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
    // Windows: 콘솔 Ctrl-C·Ctrl-Break·창 닫기 → 같은 표지. 오퍼레이터가 보내는 길은 링크의 `runner.shutdown` 이다.
    // 창 닫기는 처리기가 돌아간 뒤 OS 가 몇 초 안에 프로세스를 끝낸다 — 도는 턴을 마칠 시간은 없다(턴 자식은 Job 이 거둔다, W3b).
    #[cfg(windows)]
    if let Err(e) = harkroom_os::proctree::on_console_interrupt(Box::new(|| {
        STOP_SIGNAL.store(true, Ordering::SeqCst);
    })) {
        eprintln!("콘솔 종료 신호 처리를 걸지 못했다: {e}");
    }
    let watch_poll = Arc::clone(&poll);
    let drain_slots = shutdown_slots.clone();
    let _ = std::thread::Builder::new()
        .name("signal-watch".into())
        .spawn(move || {
            while !STOP_SIGNAL.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
            }
            eprintln!("[main] 종료 시그널 — 폴을 멈추고 도는 턴을 마친 뒤 물러난다");
            // 도는 턴은 끝까지 두지만, 사람을 기다리는(관문) 턴은 접는다 — 새 러너가 화면·중계를 가져가 아무도 답할 수 없다.
            drain_slots.begin_drain();
            watch_poll.stop();
        });

    println!(
        "harkroom-runner: 오퍼레이터 {} (runner {}) — 인박스 폴을 시작한다",
        config.operator_link.socket_path, config.operator_link.runner_id
    );
    let src = BundlePoll::new(
        Arc::clone(&clients),
        config.poll_timeout_ms,
        config
            .inbox_lease
            .then(|| config.operator_link.runner_id.clone()),
    );
    let stopped_link = Arc::clone(&link);
    let note_maker = Arc::clone(&maker);
    let note_rev = move |rev: Option<&str>| note_maker.note_memory_rev(rev);
    let exit_if = |e: &HarkroomError| {
        if let Some(p) = runner_exit_plan(e) {
            exit_with(p);
        }
    };
    let bg_close = bg.clone();
    let poll_stopped = move |holding: &[i64], done: &[i64]| {
        if let Some(b) = &bg_close {
            b.close();
        }
        stopped_link.notify_poll_stopped(holding, done);
    };
    // 폴 멈춤 → 인박스 놓음 알림 → drain(시한) 은 `PollLoop::run` 안의 차례다.
    poll.run(
        &src,
        &sched,
        &LoopHooks {
            note_memory_rev: &note_rev,
            exit_if_unrecoverable: &exit_if,
            notify_poll_stopped: &poll_stopped,
        },
    );
    // 도는 백그라운드 회차를 죽이고 닫는다 — 링크를 닫기 전이어야 결과 보고와 열쇠 거두기가 간다.
    if let Some(b) = &bg
        && !b.shutdown(SHUTDOWN_GRACE)
    {
        eprintln!("[shutdown] 백그라운드 회차가 유예 안에 끝나지 않았다");
    }
    // drain 시한이 지나도 도는 턴이 있으면(P2): 물러남 표지 → 감시 루프가 SIGTERM → 10초 유예 → 남은 PTY 그룹에 SIGKILL.
    // 기록 가리기(아래 임대 놓기)는 SIGKILL **뒤**다 — 하네스가 죽은 뒤에 가려야 덮어쓰기에 지지 않는다.
    // 사람이 연 새 터미널 턴은 drain 이 기다리지 않는다(기다릴 답이 없다) — 바로 회수하고 끝 처리(기록 저장)까지 기다린다.
    // 링크를 닫기 전이어야 끝 처리가 스레드를 읽는다.
    let (reclaimed, left) = maker.shutdown_interactive(SHUTDOWN_GRACE);
    if reclaimed > 0 {
        eprintln!("[shutdown] 터미널 턴 {reclaimed}개 회수 — 남은 것 {left}개");
    }
    if shutdown_slots.stop_all() > 0 {
        let left = running.wait_idle_for(SHUTDOWN_GRACE);
        if left > 0 {
            let killed = shutdown_slots.kill_all();
            eprintln!(
                "[shutdown] 유예가 지나도 턴 {left}개가 돈다 — PTY 그룹 {killed}개에 SIGKILL"
            );
            let _ = running.wait_idle_for(Duration::from_secs(2));
        }
    }
    // drain 시한이 지나도 남은 임대를 놓는다(박동 멈춤 → 기록 가리기 → 끝 알림). 그 뒤 링크를 닫는다.
    for cause in book.causes() {
        if book.release(&cause) {
            LeaseHandoff::lease_ended(&*link, &cause);
        }
    }
    // 「작업 하나」 러너는 뜰 때 건 폴더 훑기가 끝난 뒤에 끝난다(링크가 살아 있는 동안 — 보고가 나간다).
    if one_job && !harkroom_runner::cleanup_report::flush(SHUTDOWN_GRACE) {
        eprintln!("[shutdown] 폴더 정리가 유예 안에 끝나지 않았다");
    }
    // 끝냈지만 읽음 처리를 못 한 entry(링크가 끊긴 사이 끝난 턴)를 마저 넘긴다 — 두면 다음 세대 러너가 같은 글에 턴을 또 띄운다.
    harkroom_runner::exit_flush::flush_done_unread(
        &exit_ledger,
        &harkroom_runner::exit_flush::FlushDeps {
            notify: &|holding, done| link.notify_poll_stopped(holding, done),
            wait_link: &|limit| link.when_connected(limit),
            mark_read: &|ids| {
                clients
                    .mcp()
                    .mark_read(ids)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            now: &now_ms,
            log: &|line| eprintln!("{line}"),
        },
        harkroom_runner::exit_flush::DONE_FLUSH_WAIT,
    );
    link.stop();
    println!("종료");
}

/// 작업 폴더 정리 보고(정본 `main.ts` `createCleanupReporter` 배선) — 턴 시작·끝·기동 한 번·30분 박동. 지우기는
/// 작업 폴더 뿌리 안·세션 레코드가 있는 스레드만.
fn install_cleanup_report(maker: &RunnerMaker<Link>, clients: &Arc<AgentClients<Link>>) {
    use harkroom_runner::cleanup_report as cr;
    let cfg = maker.config();
    let (base, state, home) = (
        cfg.workspace_base_dir.clone(),
        cfg.state_dir.clone(),
        cfg.home.clone(),
    );
    let env = cfg.runner_env.clone();
    let accounts_root = harkroom_accounts::claude_accounts_root(|k| env.get(k).cloned(), &home);
    let home_s = home.to_string_lossy().into_owned();
    let store = maker.store();
    let (send_c, ws_store, del_store) =
        (Arc::clone(clients), Arc::clone(&store), Arc::clone(&store));
    harkroom_runner::box_git::install(cfg.operator_bin.clone().into());
    // N2 — 작업 폴더 지문의 범위: 그 턴이 실제로 쓰는 작업 폴더 + 그 스레드의 턴이 만든 worktree(상태 폴더의 목록 파일).
    harkroom_runner::workdir_mark::install(maker.mark_resolver());
    let (del_root, del_base) = (accounts_root.clone(), base.clone());
    // 앞 러너가 만들거나 지우다 만 복제 폴더 — 크면 오래 걸려 따로 돈다.
    let sweep_base = base.clone();
    std::thread::spawn(move || harkroom_runner::clone_cleanup::sweep(&sweep_base));
    let reporter = cr::CleanupReporter::new(cr::CleanupDeps {
        send: Box::new(move |r| send_c.rest().report_cleanup(r)),
        list_worktrees: Box::new(cr::git_worktree_paths),
        home: home_s.clone(),
        workspace_dir_of: Box::new(move |k| ws_store.get(k).map(|r| r.workspace_dir)),
        delete_thread: Some(Box::new(move |k, busy| {
            cr::delete_thread(
                &del_store,
                &del_base,
                &cr::claude_project_roots_under(&del_root),
                k,
                busy,
            )
        })),
        now_iso: Box::new(cr::now_iso),
    });
    if let Err(e) = cr::install(reporter) {
        eprintln!("[cleanup] 정리 보고 일꾼을 띄우지 못했다: {e}");
        return;
    }
    cr::backfill_once(
        state.join(cr::CLEANUP_BACKFILL_MARKER),
        Box::new(move || {
            let sessions: Vec<(String, String)> = store
                .entries()
                .into_iter()
                .map(|(k, r)| (k, r.workspace_dir))
                .collect();
            cr::collect_backfill(
                &sessions,
                &cr::claude_project_roots_under(&accounts_root),
                &home_s,
                &|p| cr::git_worktree_paths(p),
            )
        }),
    );
}
