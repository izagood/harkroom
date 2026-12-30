//! 러너 표(S2 A3b) — 오퍼레이터가 띄운 러너를 에이전트당 하나씩 들고, `spawnRunner`·`killRunner`·`listRunners` 에
//! 답하고, 러너가 끝나면 `runnerExit` 이벤트를 낸다. 옮겨 온 원본은 옛 Node 오퍼레이터(P3 에서 지움)의 `src/runners.ts`(`RunnerRegistry`)다.
//!
//! **옮긴 성질**(TS 와 같다):
//! - 에이전트당 하나 — 표에 살아 있는 세대가 있으면 새로 띄우지 않고 그 레코드를 돌려준다.
//! - 프로그램·인자는 클라이언트가 고르지 못한다 — 기동 때 받은 고정값(`RunnerLaunch`)만 쓴다(`#250` 경계).
//!   클라이언트가 주는 것은 `env` 뿐이고, 오퍼레이터 자신의 env 위에 덮는다(`withUserEnv`).
//! - 러너는 자기 프로세스 그룹을 갖는다(pgid = pid) — 오퍼레이터 그룹에 보낸 시그널에 딸려 가지 않는다.
//!   TS 는 `setsid`(새 세션)이고 여기는 `process_group(0)`(새 그룹, `unsafe` 없음)이다 — 그룹 시그널 경로는 같이 막는다.
//! - `killRunner` 는 SIGTERM 하나뿐이다. **SIGKILL 승격 타이머를 넣지 마라**(TS `killRunner` 주석: 러너는 SIGTERM 을
//!   드레인으로 받고, 언제 끝낼지는 러너만 안다). 세대(`incarnationId`)가 어긋난 kill 은 없는 러너와 같다.
//! - `alive` 는 `kill(pid, 0)` 으로 커널에 직접 묻는다.
//! - 늦게 온 종료가 그 사이 새로 뜬 세대의 자리를 비우지 않는다(표에서 지금 세대일 때만 뺀다).
//!
//! - 장부(s21c-2b-2): 띄우고 끝날 때마다 표 전체를 `<appDataDir>/operator/runners-v1.json` 에 적는다(`set_ledger` 로 배선했을 때만).
//!   **표 잠금을 쥔 채 `save` 를 부른다** — JS 는 단일 스레드라 저절로 서는 「마지막 스냅샷 = 지금 표」를 여기서는 잠금이 세운다.
//!   커널 시작 시각(`bootTimeSec`)은 spawn 직후, **waiter 스레드가 `wait` 하기 전에** 읽는다 — 거두기 전이라 끝났어도 좀비가 pid 를
//!   쥐고 있어 재사용 창이 없다(TS 는 `child.on('exit')` 를 건 뒤 await 로 읽어 그 창이 조금 있다).
//!   링크 secret 은 요청 env 의 `HARKROOM_RUNNER_SECRET`(TS `runners.ts` 의 `linkSecret`)이다.
//!
//! - 러너 로그(s21c-2c-2a): `set_log_dir` 로 배선하면 러너의 stdout·stderr 를 `<appDataDir>/operator/runner-<agentId>.log` 에
//!   붙이고(파이프 아님, `runner_log.rs`), 종료 통지에 그 꼬리(`tailLines`)를 싣는다 — 꼬리를 **읽고 나서** 알린다(TS 와 같다).
//!   채택한 러너도 경로가 agentId 하나로 정해지므로 같은 꼬리를 싣는다.
//!
//! **아직 옮기지 않은 것**: 회수 중 세대(retiring·이관 보류 `HARKROOM_HANDOVER_HOLD/DONE`) — s21c-2c-2b.
use crate::adopt::Identity;
use crate::runner_ledger::{RunnerLedgerEntry, RunnerLedgerWriter};
#[cfg(unix)]
use harkroom_os::proctree::leftover::{Descendants, LEFTOVER_TERM_GRACE, ProcTable};
use serde_json::{Value, json};
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// 러너를 띄울 고정값. 기동 인자에서만 온다.
#[derive(Debug, Clone)]
pub struct RunnerLaunch {
    /// node 러너 프로그램(`--runner-command`). 앱 번들은 node 러너를 싣지 않으므로 앱이 띄운 오퍼레이터에서는 없다.
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Rust 러너 사이드카의 절대 경로(B4-5c) — 오퍼레이터 실행 파일 옆 고정 이름(`serve.rs`). 없으면 모든 러너가 node 다.
    pub rust_command: Option<String>,
}

/// `Debug` 는 손으로 쓴다 — `link_secret` 이 `{:?}` 로 새지 않게(장부 줄과 같은 이유).
#[derive(Clone, PartialEq)]
pub struct RunnerRecord {
    pub agent_id: String,
    pub pid: i32,
    pub incarnation_id: String,
    pub started_at_ms: i64,
    pub term_sent_at_ms: Option<i64>,
    /// 이 러너를 띄운 구현(B4-5c). 채택한 러너는 모른다(`None`).
    pub runner_impl: Option<crate::local_agents::RunnerKind>,
    /// `rust` 를 청했는데 node 로 떨어뜨린 이유(`runner_pick.rs`).
    pub runner_fallback: Option<crate::runner_pick::RunnerFallback>,
    /// 커널 시작 시각(초). 못 읽었으면 None — 그러면 다음 오퍼레이터가 채택하지 않는다(`adopt.rs`).
    pub boot_time_sec: Option<i64>,
    /// 러너 링크 secret(`HARKROOM_RUNNER_SECRET`). 장부에 실려 다음 오퍼레이터가 채택한 러너의 링크를 다시 받는다.
    pub link_secret: Option<String>,
    /// 앞 오퍼레이터가 남긴 고아를 채택한 줄인가(s21c-2b-3 에서 채운다).
    pub adopted: bool,
    /// 러너 로그 파일(TS `logPath`). 로그를 배선하지 않았거나 못 열었으면 None — 종료 꼬리는 빈 배열.
    pub log_path: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for RunnerRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunnerRecord")
            .field("agent_id", &self.agent_id)
            .field("pid", &self.pid)
            .field("incarnation_id", &self.incarnation_id)
            .field("started_at_ms", &self.started_at_ms)
            .field("term_sent_at_ms", &self.term_sent_at_ms)
            .field("boot_time_sec", &self.boot_time_sec)
            .field(
                "link_secret",
                &self.link_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("adopted", &self.adopted)
            .field("runner_impl", &self.runner_impl)
            .field("runner_fallback", &self.runner_fallback)
            .field("log_path", &self.log_path)
            .finish()
    }
}

/// 장부 배선(TS run.ts `ledgerSink`) — 쓰기 창구와 줄마다 찍을 출처(이 오퍼레이터의 launch nonce·앱 세대).
pub struct LedgerBinding {
    pub writer: RunnerLedgerWriter,
    pub nonce: String,
    /// 이 오퍼레이터의 판(`--app-version`, 묶음은 구운 판). 없으면 장부에 세대를 적지 않는다 — 판을 아는 다음 오퍼레이터는 낡은 세대로 본다.
    pub app_version: Option<String>,
}

impl LedgerBinding {
    fn entries(&self, table: &HashMap<String, RunnerRecord>) -> Vec<RunnerLedgerEntry> {
        let mut rows: Vec<&RunnerRecord> = table.values().collect();
        rows.sort_by_key(|r| r.started_at_ms);
        rows.into_iter()
            .map(|r| RunnerLedgerEntry {
                agent_id: r.agent_id.clone(),
                pid: r.pid,
                incarnation_id: r.incarnation_id.clone(),
                link_secret: r.link_secret.clone().filter(|s| !s.is_empty()),
                started_at_ms: r.started_at_ms,
                boot_time_sec: r.boot_time_sec,
                spawned_by_nonce: self.nonce.clone(),
                spawned_by_app_version: self.app_version.clone(),
                retiring: None,
            })
            .collect()
    }
}

/// 러너 종료 통지(`RunnerExitEvent`).
#[derive(Debug, Clone, PartialEq)]
pub struct RunnerExit {
    pub agent_id: String,
    /// 기기 기록(`log_line`)에만 쓴다 — 앱·서버로 가는 `to_json` 에는 싣지 않는다.
    pub pid: i32,
    pub incarnation_id: String,
    pub code: Option<i32>,
    pub signal: Option<String>,
    /// 러너 로그의 마지막 줄들(TS `tailLines`). 실을 것이 없으면 빈 배열 — 지어내지 않는다.
    pub tail_lines: Vec<String>,
    /// 표에서 뺐지만 끝난 것을 확인하지 못했다. 서버 링크에만 싣는다(앱으로 가는 `to_json` 은 그대로다).
    pub unconfirmed: bool,
}

impl RunnerExit {
    pub fn to_json(&self) -> Value {
        json!({
            "agentId": self.agent_id,
            "incarnationId": self.incarnation_id,
            "code": self.code,
            "signal": self.signal,
            "tailLines": self.tail_lines,
        })
    }

    /// 오퍼레이터 기록에 남기는 종료 한 줄. 러너 로그 꼬리는 넣지 않는다(글 내용이 섞일 수 있다).
    pub fn log_line(&self) -> String {
        format!(
            "러너 종료: agent={} pid={} code={:?} signal={:?}",
            self.agent_id, self.pid, self.code, self.signal
        )
    }
}

/// 강제 종료를 실제로 보냈을 때 기록에 남기는 한 줄.
fn force_kill_line(agent_id: &str, pid: i32) -> String {
    format!("강제 종료: agent={agent_id} pid={pid} — 유예가 지나도 살아 있어 SIGKILL 을 보냈다")
}

#[derive(Debug, PartialEq)]
pub enum SpawnOutcome {
    Started(RunnerRecord),
    /// 살아 있는 세대가 이미 있다 — 새로 안 띄웠다.
    Existing(RunnerRecord),
}

impl SpawnOutcome {
    pub fn record(&self) -> &RunnerRecord {
        match self {
            Self::Started(r) | Self::Existing(r) => r,
        }
    }
}

/// (agent id, 지금 세대 runner id).
pub type ReleaseHandover = Box<dyn Fn(&str, &str) + Send + Sync>;

/// spawn 거절 사유의 머리 — 앞 세대가 아직 인박스를 쥐고 있다(TS `code: 'retiring'`). 조정기가 이것으로 갈라 다시 시도한다.
pub const SPAWN_RETIRING: &str = "retiring:";

/// 끝남을 확인하지 못했던 러너가 끝난 것을 뒤늦게 확인했다 — (agent id, runner id). [`RunnerExit`] 와 따로 둔다: 그 에이전트에는
/// 이미 새 러너가 떠 있을 수 있어, 종료 통지를 한 번 더 내면 새 러너의 일을 놓거나 다시 띄우게 된다.
pub type ConfirmedGone = Box<dyn Fn(&str, &str) + Send + Sync>;

type ExitSink = Arc<dyn Fn(RunnerExit) + Send + Sync>;

type BootProbe = fn(i32) -> Option<i64>;

pub struct RunnerTable {
    launch: Option<RunnerLaunch>,
    by_agent: Mutex<HashMap<String, RunnerRecord>>,
    /// 회수 중 세대(s21c-2c-2b, TS `retiring`). **잠금 순서는 언제나 `by_agent` → `retiring`** 이다.
    retiring: Mutex<crate::retiring::RetiringSet>,
    /// 표에서 뺐지만 끝난 것을 확인하지 못한 러너들. 신호를 보내지 않고 자리도 막지 않는다 — hello 와 장부에 싣고, 끝난 것이
    /// 확인되면 뺀다. **잠금 순서의 맨 끝**(`by_agent` → `retiring` → 여기).
    unconfirmed: Mutex<Vec<RunnerLedgerEntry>>,
    confirmed_gone: OnceLock<ConfirmedGone>,
    /// 이관 보류를 풀라고 지금 세대 러너에게 알리는 자리(TS `releaseHandover` → `handover.released`). 없으면 러너의 시한이 백스톱.
    release_handover: OnceLock<ReleaseHandover>,
    /// 러너에게 물러나라고 청하는 자리 — Windows 에서만 쓴다(SIGTERM 자리, W3a-2). 유닉스는 SIGTERM 을 보낸다.
    request_shutdown: OnceLock<RequestShutdown>,
    on_exit: ExitSink,
    /// 장부. 배선 전(시험·토큰 없는 기동)에는 비어 있고 아무것도 쓰지 않는다.
    ledger: OnceLock<LedgerBinding>,
    /// 커널 시작 시각을 읽는 자리 — 실물은 `ps`, 시험은 주입.
    boot_probe: BootProbe,
    /// 러너 로그 뿌리(appDataDir). 배선 전에는 출력을 버린다(TS `logs === null`).
    log_dir: OnceLock<std::path::PathBuf>,
    /// 러너마다 그 아래에서 도는 프로세스(하네스·명령) — 러너가 먼저 죽으면 남은 것을 걷는다. Windows 는 턴 Job 이 걷는다.
    #[cfg(unix)]
    below: Mutex<HashMap<i32, Below>>,
}

/// 러너 하나의 아래와, 러너가 사라진 뒤 지난 주기 수.
#[cfg(unix)]
struct Below {
    tree: Descendants,
    gone_ticks: u32,
}

/// 러너가 사라졌는데 종료 처리가 가져가지 않은 줄(죽은 채택 러너 자리에 새 러너가 선 경우)을 이 주기 뒤에 걷는다.
#[cfg(unix)]
const BELOW_ORPHAN_TICKS: u32 = 5;

/// 러너가 죽은 뒤 하네스가 스스로 정리할 틈.
#[cfg(unix)]
const BELOW_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// TS `tailOf` — 경로가 없으면 빈 배열. 못 읽어도 빈 배열(던지면 종료 통지가 통째로 안 나간다).
fn tail_of(path: Option<&std::path::Path>) -> Vec<String> {
    path.map(|p| {
        crate::runner_log::read_runner_log_tail(p, crate::runner_log::RUNNER_EXIT_TAIL_LINES)
    })
    .unwrap_or_default()
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
pub use harkroom_os::proctree::signal_sent;

/// 그 pid 가 살아 있는가 — 유닉스 `kill(pid, 0)`, Windows `OpenProcess`+종료 코드(W3a-2). 신원 대조는 하지 않는다 —
/// 채택한 러너는 부르는 쪽이 커널 시작 시각을 따로 맞춘다.
pub fn pid_alive(pid: i32) -> bool {
    #[cfg(unix)]
    {
        signal_sent(pid, 0)
    }
    #[cfg(windows)]
    {
        harkroom_os::proctree::process_alive(pid)
    }
}

/// 러너를 강제로 끝낸다 — 유닉스 SIGKILL, Windows `TerminateProcess`(종료 코드 137). 보냈으면 `true`.
/// 채택한 러너의 신원 대조는 부르는 쪽이 **직전에** 한다(`force_kill`).
pub fn pid_kill(pid: i32) -> bool {
    #[cfg(unix)]
    {
        signal_sent(pid, libc::SIGKILL)
    }
    #[cfg(windows)]
    {
        harkroom_os::proctree::terminate_process(pid)
    }
}

/// Windows 에서 새 러너를 콘솔의 새 프로세스 그룹에 둔다(`CREATE_NEW_PROCESS_GROUP`) — 유닉스 `process_group(0)` 자리다.
/// 오퍼레이터 콘솔의 Ctrl-C 가 러너에 번지지 않는다. 러너를 멈추는 길은 신호가 아니라 링크의 `runner.shutdown` 이다.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// 러너 링크로 `runner.shutdown` 을 보낸다(runner id = 세대 id). 보냈으면 `true`.
pub type RequestShutdown = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// RFC 4122 v4 UUID(TS `randomUUID`). `/dev/urandom` 에서 16바이트.
pub fn new_incarnation_id() -> std::io::Result<String> {
    let h = crate::endpoint::random_hex(16)?;
    let mut b: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap_or(0))
        .collect();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let s: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    ))
}

#[cfg(unix)]
fn signal_name(sig: i32) -> String {
    match sig {
        libc::SIGTERM => "SIGTERM",
        libc::SIGKILL => "SIGKILL",
        libc::SIGINT => "SIGINT",
        libc::SIGHUP => "SIGHUP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGBUS => "SIGBUS",
        libc::SIGILL => "SIGILL",
        _ => return format!("SIG{sig}"),
    }
    .to_string()
}

/// 배정 조정기(`assignments.rs` `runner_env`)와 이관 보류가 **정하는** 러너 env 이름들. 오퍼레이터를 띄운 셸에 같은 이름이 있으면
/// 그 값이 러너로 새어 사람이 켜지 않은 기능이 켜진다(예: `HARKROOM_COMMAND_HOOK=1`, security #1888 낮음) — spawn 전에 부모 env 에서 걷어 낸다.
/// 요청 env 가 준 값은 그 뒤에 얹으므로 그대로 산다.
///
/// `HARKROOM_*` 전부가 아닌 이유: 러너는 부모 env 의 `HARKROOM_CLAUDE_ACCOUNTS_DIR`·`HARKROOM_AGENT_INSTANCE` 같은
/// 사람이 정한 손잡이도 읽는다(TS `withUserEnv` — "하네스가 무엇을 읽는지 모른다"). `CODEX_HOME` 도 러너가 로그인 원본으로 읽는다(`codexHome.ts`).
pub const COORDINATOR_OWNED_ENV: &[&str] = &[
    "HARKROOM_OPERATOR_SOCKET",
    "HARKROOM_RUNNER_ID",
    "HARKROOM_RUNNER_SECRET",
    "HARKROOM_OPERATOR_BIN",
    "HARKROOM_MCP_CONFIG",
    "HARKROOM_TURN_SECRETS_DIR",
    "HARKROOM_WORKING_DIR",
    // 계정 풀 이름 — 새 이름과 한 릴리스 별칭 **둘 다** 걷는다(셸에 남은 옛 이름이 러너로 새어 새 이름과 어긋나지 않게).
    harkroom_accounts::ACCOUNT_POOL_ENV,
    harkroom_accounts::ACCOUNT_POOL_ENV_ALIAS,
    "HARKROOM_COMMAND_HOOK",
    "HARKROOM_POST_TOOL_HOOK",
    "HARKROOM_CHROME_HOST",
    "HARKROOM_PROVIDER_LANE",
    "HARKROOM_HANDOVER_HOLD",
    "HARKROOM_HANDOVER_DONE",
    // 오퍼레이터가 뜰 때 읽은 값(env 또는 `operator.json`)을 늘 명시해 넘긴다(EE2, `switches.rs`).
    "HARKROOM_WAKE_TURN",
    harkroom_accounts::EXTRA_HARNESSES_ENV,
];

/// 러너 명령을 세운다 — 오퍼레이터 env 를 물려받되(`withUserEnv`) 조정기 몫 이름은 먼저 걷고, 요청 env 를 얹는다.
///
/// `log` 가 있으면 자식의 stdout·stderr 를 그 파일에 붙인다(파이프 아님 — 오퍼레이터가 죽어도 러너가 EPIPE 로 죽지 않는다).
/// 오퍼레이터 쪽 사본은 `Command` 가 spawn 뒤 떨굴 때 닫힌다(fd 가 쌓이지 않는다).
fn runner_command(
    program: &str,
    launch: &RunnerLaunch,
    env: &[(String, String)],
    log: Option<&std::fs::File>,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(&launch.args);
    for k in COORDINATOR_OWNED_ENV {
        cmd.env_remove(k);
    }
    cmd.envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null());
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    // 같은 열린 파일을 둘이 나눠 쓴다(TS `['ignore', logFd, logFd]`). 복제 실패는 버린다 — 로그는 기동 조건이 아니다.
    match log.map(|f| (f.try_clone(), f.try_clone())) {
        Some((Ok(out), Ok(err))) => cmd.stdout(out).stderr(err),
        _ => cmd.stdout(Stdio::null()).stderr(Stdio::null()),
    };
    cmd
}

/// 띄울 프로그램 — `Rust` 이고 `rust_command` 가 있을 때만 Rust 러너, 아니면 node 러너(B4-5c).
/// node 러너 프로그램이 없으면(`--runner-command` 없이 뜬 오퍼레이터) `None` 이다.
fn program_for(launch: &RunnerLaunch, kind: crate::local_agents::RunnerKind) -> Option<&str> {
    match (&launch.rust_command, kind) {
        (Some(rs), crate::local_agents::RunnerKind::Rust) => Some(rs),
        _ => launch.command.as_deref(),
    }
}

impl RunnerTable {
    pub fn new(launch: Option<RunnerLaunch>, on_exit: ExitSink) -> Arc<Self> {
        Arc::new(Self {
            launch,
            by_agent: Mutex::new(HashMap::new()),
            retiring: Mutex::new(crate::retiring::RetiringSet::new()),
            unconfirmed: Mutex::new(Vec::new()),
            confirmed_gone: OnceLock::new(),
            release_handover: OnceLock::new(),
            request_shutdown: OnceLock::new(),
            on_exit,
            ledger: OnceLock::new(),
            boot_probe: crate::adopt::ps_boot_time_sec,
            log_dir: OnceLock::new(),
            #[cfg(unix)]
            below: Mutex::new(HashMap::new()),
        })
    }

    /// 러너마다 그 아래 프로세스를 다시 적는다(2초 주기, `serve.rs`). 러너가 죽은 뒤에는 누구 것인지 알 길이 없어 미리 적는다 —
    /// 마지막 주기 뒤에 뜬 명령은, 적어 둔 부모가 살아 있을 때만 따라간다.
    #[cfg(unix)]
    pub fn note_below(&self) {
        // 채택·회수 중 러너는 내 자식이 아니다 — 처음 적을 때 시작 시각까지 맞춘다(뒤로는 적어 둔 시작 시각이 지킨다).
        let mut roots: Vec<(i32, Option<Option<i64>>)> = self
            .table()
            .values()
            .map(|r| (r.pid, r.adopted.then_some(r.boot_time_sec)))
            .collect();
        roots.extend(
            self.retiring_set()
                .boot_times()
                .into_iter()
                .map(|(pid, boot)| (pid, Some(boot))),
        );
        let known: Vec<i32> = self.below().keys().copied().collect();
        if roots.is_empty() && known.is_empty() {
            return;
        }
        roots.retain(|(pid, check)| {
            !known.contains(pid) && check.is_none_or(|boot| self.same_boot(*pid, boot))
        });
        let table = ProcTable::read();
        let mut orphaned = Vec::new();
        {
            // 잠금 순서는 표 → 회수 중 → 아래다. 표를 쥔 채 넣어, 그사이 끝나 버린 러너의 줄이 되살아나지 않게 한다.
            let listed = self.table();
            let retiring = self.retiring_set().boot_times();
            let mut below = self.below();
            roots.retain(|(pid, _)| {
                retiring.contains_key(pid) || listed.values().any(|r| r.pid == *pid)
            });
            for (pid, b) in below.iter_mut() {
                b.tree.refresh(&table);
                if b.tree.root_alive(&table) {
                    b.gone_ticks = 0;
                } else {
                    b.gone_ticks += 1;
                    if b.gone_ticks >= BELOW_ORPHAN_TICKS {
                        orphaned.push(*pid);
                    }
                }
            }
            for (pid, _) in roots {
                if let Some(tree) = Descendants::of(pid, &table) {
                    below.entry(pid).or_insert(Below {
                        tree,
                        gone_ticks: 0,
                    });
                }
            }
        }
        for pid in orphaned {
            self.sweep_below(pid);
        }
    }

    #[cfg(unix)]
    fn below(&self) -> std::sync::MutexGuard<'_, HashMap<i32, Below>> {
        self.below.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 끝난 러너가 남긴 하위 프로세스를 걷는다 — 막히므로 따로 스레드에서.
    ///
    /// 러너가 **아직 살아 있으면 아무것도 하지 않고** 적어 둔 것도 둔다. 시작 시각을 한 번 못 읽은 것만으로도 러너는 표에서
    /// 빠지는데(`forget_reused`·`finish_reaped`), 그때 걷으면 남은 턴을 끝내는 중인 러너의 일이 끊긴다. 그런 러너가 정말 끝나면
    /// [`Self::note_below`] 가 [`BELOW_ORPHAN_TICKS`] 뒤에 걷는다.
    #[cfg(unix)]
    fn sweep_below(&self, pid: i32) {
        let now = ProcTable::read();
        let mut b = {
            let mut below = self.below();
            match below.get(&pid) {
                Some(b) if !b.tree.root_alive(&now) => {}
                _ => return,
            }
            let Some(b) = below.remove(&pid) else { return };
            b
        };
        std::thread::spawn(move || {
            // 러너가 죽으면 PTY 가 닫혀 하네스가 스스로 정리한다(claude·pi·omp) — 그 틈을 준 뒤 남은 것만 끈다.
            b.tree.extend(&ProcTable::read());
            std::thread::sleep(BELOW_SETTLE);
            let line = b
                .tree
                .sweep(LEFTOVER_TERM_GRACE)
                .log_line(&format!("러너가 끝난 뒤 pid={pid}"));
            if let Some(l) = line {
                eprintln!("{l}");
            }
        });
    }

    /// 스스로 끝낸 러너(코드 0) — 하네스는 러너가 이미 걷었다. 적어 둔 것만 버린다.
    #[cfg(unix)]
    fn forget_below(&self, pid: i32) {
        self.below().remove(&pid);
    }

    /// 러너 로그를 건다(appDataDir). 한 번만.
    pub fn set_log_dir(&self, app_data_dir: std::path::PathBuf) {
        if self.log_dir.set(app_data_dir).is_err() {
            eprintln!("러너 로그가 이미 배선돼 있다 — 두 번째 배선을 버린다");
        }
    }

    /// 장부를 건다. 한 번만 — 두 번째는 stderr 에 남기고 버린다(`set_on_runner_exit` 와 같은 꼴).
    pub fn set_ledger(&self, binding: LedgerBinding) {
        if self.ledger.set(binding).is_err() {
            eprintln!("러너 장부가 이미 배선돼 있다 — 두 번째 배선을 버린다");
        }
    }

    /// 표 잠금을 쥔 자리에서만 부른다 — 스냅샷이 지금 표와 같은 순서로 창구에 들어가야 마지막 save 가 지금 표다.
    fn save_locked(&self, table: &HashMap<String, RunnerRecord>) {
        if let Some(l) = self.ledger.get() {
            let mut rows = l.entries(table);
            // 회수 중인 러너도 적는다 — 다음 오퍼레이터가 그 러너의 링크를 받아 남은 턴을 끝내게 한다(TS `records`).
            let pids: Vec<i32> = table.values().map(|r| r.pid).collect();
            rows.extend(
                self.retiring_set()
                    .ledger_rows(&pids, &l.nonce, l.app_version.as_deref()),
            );
            // 끝남을 확인하지 못한 러너도 적는다 — 다음 오퍼레이터가 다시 묻는다. 빼면 재시작 한 번에 「없음」이 된다.
            for e in self.unconfirmed().iter() {
                if !rows.iter().any(|r| r.pid == e.pid) {
                    rows.push(RunnerLedgerEntry {
                        spawned_by_nonce: l.nonce.clone(),
                        spawned_by_app_version: e
                            .spawned_by_app_version
                            .clone()
                            .or_else(|| l.app_version.clone()),
                        ..e.clone()
                    });
                }
            }
            l.writer.save(rows);
        }
    }

    fn retiring_set(&self) -> std::sync::MutexGuard<'_, crate::retiring::RetiringSet> {
        self.retiring.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn unconfirmed(&self) -> std::sync::MutexGuard<'_, Vec<RunnerLedgerEntry>> {
        self.unconfirmed.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn push_unconfirmed(&self, entry: RunnerLedgerEntry) {
        let mut list = self.unconfirmed();
        list.retain(|e| e.incarnation_id != entry.incarnation_id);
        list.push(entry);
    }

    /// 기동 때 채택도 회수도 하지 않은 러너 가운데 끝난 것을 확인하지 못한 것(`adopt_orphans`).
    pub fn note_unconfirmed(&self, entry: &RunnerLedgerEntry) {
        let table = self.table();
        self.push_unconfirmed(entry.clone());
        self.save_locked(&table);
    }

    /// 끝난 것을 확인하지 못한 러너들 — hello 에 실린다. (agent id, pid, runner id).
    /// 표·회수 중 표를 읽은 **뒤에** 부른다: 그 사이 옮겨 온 러너가 어느 쪽에도 안 실리는 일이 없다.
    pub fn unconfirmed_runners(&self) -> Vec<(String, i32, String)> {
        self.unconfirmed()
            .iter()
            .map(|e| (e.agent_id.clone(), e.pid, e.incarnation_id.clone()))
            .collect()
    }

    /// 뒤늦게 끝난 것을 확인했을 때 알리는 자리를 건다(한 번만).
    pub fn set_confirmed_gone(&self, f: ConfirmedGone) {
        if self.confirmed_gone.set(f).is_err() {
            eprintln!("끝남 확인 알림이 이미 배선돼 있다 — 두 번째 배선을 버린다");
        }
    }

    /// 확인하지 못한 러너를 다시 묻고, 끝난 것이 확인된 것만 빼고 알린다. 남은 것이 있으면 true.
    fn poll_unconfirmed(&self) -> bool {
        let rows = self.unconfirmed().clone();
        // 재는 것은 잠금 밖에서 한다(`probe_retiring` 과 같은 까닭).
        let gone: Vec<RunnerLedgerEntry> = rows
            .into_iter()
            .filter(|e| self.identity(e.pid, e.boot_time_sec) == Identity::Gone)
            .collect();
        if !gone.is_empty() {
            let table = self.table();
            self.unconfirmed()
                .retain(|e| !gone.iter().any(|g| g.incarnation_id == e.incarnation_id));
            self.save_locked(&table);
        }
        for e in &gone {
            if let Some(f) = self.confirmed_gone.get() {
                f(&e.agent_id, &e.incarnation_id);
            }
        }
        !self.unconfirmed().is_empty()
    }

    /// 이관 보류 풀기 알림을 건다(한 번만).
    pub fn set_release_handover(&self, f: ReleaseHandover) {
        if self.release_handover.set(f).is_err() {
            eprintln!("이관 보류 풀기 알림이 이미 배선돼 있다 — 두 번째 배선을 버린다");
        }
    }

    /// 러너 링크로 물러나라고 청하는 자리를 건다(Windows 의 SIGTERM 자리, 한 번만). 유닉스에서는 걸어도 쓰지 않는다.
    pub fn set_request_shutdown(&self, f: RequestShutdown) {
        if self.request_shutdown.set(f).is_err() {
            eprintln!("러너 물러나기 요청이 이미 배선돼 있다 — 두 번째 배선을 버린다");
        }
    }

    /// Windows: 러너 링크로 `runner.shutdown` 을 보낸다. 링크는 그 러너 자신의 인증된 세션이라 pid 재사용과 무관하다.
    /// 링크가 없으면(아직 안 붙음·끊김) 보내지 못한다 — 그때는 유예 뒤 강제 종료(`force_kill`)가 백스톱이다.
    /// **표 잠금 밖에서** 부른다(링크 쓰기가 막혀도 표를 쥐고 있지 않게).
    #[cfg(windows)]
    fn ask_runner_to_stop(&self, runner_id: &str) -> bool {
        let sent = self.request_shutdown.get().is_some_and(|f| f(runner_id));
        if !sent {
            eprintln!(
                "러너 물러나기 요청을 못 보냈다: runner={runner_id} — 링크가 없다. 유예 뒤 강제 종료가 백스톱이다"
            );
        }
        sent
    }

    /// 그 pid 가 장부가 아는 바로 그 프로세스인가 — 커널 시작 시각을 `ps` 로 다시 읽어 맞춘다. 모르면 **다르다**.
    /// 채택 러너의 신호(`kill_runner_if`)와 회수 중 세대의 생사·신호가 같은 판정을 쓴다(security #1898·#1906).
    fn same_boot(&self, pid: i32, expected: Option<i64>) -> bool {
        match expected {
            Some(b) => (self.boot_probe)(pid) == Some(b),
            None => false,
        }
    }

    /// 장부가 아는 러너가 지금 어떻게 됐나 — [`Self::same_boot`] 가 거짓일 때 「끝났다」와 「모른다」를 가른다.
    fn identity(&self, pid: i32, expected: Option<i64>) -> Identity {
        crate::adopt::identify(expected, pid_alive(pid), || (self.boot_probe)(pid))
    }

    /// 회수 중 세대의 생사를 **잠금 밖에서** 잰다 — `kill(pid,0)` **과** 커널 시작 시각 대조(`ps`). 회수 중 세대는 모두 내 자식이
    /// 아니라(앞 오퍼레이터의 고아) pid 가 재사용되면 `kill(pid,0)` 만으로는 「아직 인박스를 쥔 앞 세대」로 남아 새 세대를 막는다
    /// (security #1906 ①). `ps` 는 느리고 실패할 수 있어 표 잠금·회수 중 표 잠금을 쥔 채 부르지 않는다(security #1907 낮음):
    /// 장부의 시작 시각만 짧게 베끼고 잠금을 놓은 뒤에 잰다. 결과는 [`RetiringProbe::alive`] 로 잠금 안에서 대조만 한다.
    fn probe_retiring(&self) -> RetiringProbe {
        let boots = self.retiring_set().boot_times();
        let measured = boots
            .into_iter()
            .map(|(pid, boot)| (pid, (boot, self.identity(pid, boot))))
            .collect();
        RetiringProbe { measured }
    }

    /// 앞 오퍼레이터의 고아를 **표에 올리지 않고** 회수한다(TS `retire`) — 낡은 세대·회수 중 러너·로컬에 없는 에이전트.
    /// 회수 중 표에 적고(장부 사실·앞서 받은 「인박스를 놓았다」를 잇는다), 커널 시작 시각이 장부와 같을 때만 SIGTERM.
    /// 다르거나 못 읽으면 회수 중 표에 적지도 신호를 보내지도 않는다(`kill_runner_if` 와 같은 쪽, security #1906 ②) —
    /// 끝난 것을 확인하지 못했으면 그렇다고만 적는다.
    pub fn retire(&self, entry: &RunnerLedgerEntry) -> bool {
        let identity = self.identity(entry.pid, entry.boot_time_sec);
        if identity != Identity::Same {
            if identity == Identity::Unknown {
                self.note_unconfirmed(entry);
            }
            eprintln!(
                "회수 안 함: agent={} pid={} — 커널 시작 시각이 장부와 다르거나 읽히지 않는다",
                entry.agent_id, entry.pid
            );
            return false;
        }
        let table = self.table();
        self.retiring_set().insert(
            &entry.agent_id,
            crate::retiring::RetiringEntry {
                pid: entry.pid,
                incarnation_id: Some(entry.incarnation_id.clone()),
                poll_stopped: entry.retiring.clone(),
                ledger: Some(crate::retiring::RetiringLedgerFacts {
                    started_at_ms: entry.started_at_ms,
                    boot_time_sec: entry.boot_time_sec,
                    link_secret: entry.link_secret.clone(),
                    spawned_by_app_version: entry.spawned_by_app_version.clone(),
                }),
            },
        );
        #[cfg(unix)]
        let sent = signal_sent(entry.pid, libc::SIGTERM);
        self.save_locked(&table);
        #[cfg(windows)]
        let sent = {
            drop(table);
            self.ask_runner_to_stop(&entry.incarnation_id)
        };
        sent
    }

    /// 회수 중 러너가 「인박스를 놓았다」(`runner.pollStopped`). **그 러너 자신의 링크**가 보낸 것만 온다 —
    /// `runner_id` 는 링크 세션의 인증된 id 다(security #1906 ③). 회수 중 표에 그 id 가 없으면 아무것도 안 한다.
    pub fn note_poll_stopped(
        &self,
        agent_id: &str,
        runner_id: &str,
        holding: &[i64],
        done: &[i64],
    ) -> bool {
        let table = self.table();
        let changed = self
            .retiring_set()
            .note_poll_stopped(agent_id, runner_id, holding, done);
        if changed {
            self.save_locked(&table);
        }
        changed
    }

    /// 회수 중이고 살아 있는(시작 시각 대조), id 를 아는 러너들 — hello 의 announce 에 실린다(TS `retiringRunners`).
    pub fn retiring_runners(&self) -> Vec<(String, i32, String)> {
        let probe = self.probe_retiring();
        let set = self.retiring_set();
        // 확인하지 못한 줄도 싣는다 — 빼면 다음 주기에 거두기 전까지 서버가 「끝남」으로 읽는다.
        let maybe_alive = probe.maybe_alive(set.boot_times());
        set.announce(maybe_alive)
    }

    /// 거둔 회수 줄 가운데 끝난 것을 확인하지 못한 것을 옮겨 적는다. **회수 중 표 잠금을 쥔 채** 부른다 — 어느 목록에도 없는
    /// 틈에 hello 가 나가지 않게.
    fn keep_unconfirmed(&self, probe: &RetiringProbe, reaped: &[crate::retiring::Reaped]) {
        for r in reaped {
            if let Some(row) = &r.row
                && probe.unknown(r.pid)
            {
                self.push_unconfirmed(row.clone());
            }
        }
    }

    /// 물러난 회수 중 러너를 알린다(TS `reapRetiring` 뒷부분) — 표 잠금 **밖**에서 부른다.
    fn finish_reaped(&self, probe: &RetiringProbe, reaped: Vec<crate::retiring::Reaped>) {
        if reaped.is_empty() {
            return;
        }
        let current: HashMap<String, String> = {
            let table = self.table();
            self.save_locked(&table);
            table
                .values()
                .filter(|r| pid_alive(r.pid))
                .map(|r| (r.agent_id.clone(), r.incarnation_id.clone()))
                .collect()
        };
        for r in reaped {
            #[cfg(unix)]
            self.sweep_below(r.pid);
            // 앞 러너가 완전히 물러났다 — 보류를 푸는 유일한 정상 경로다(러너 쪽 시한은 백스톱).
            if r.release_handover
                && let (Some(now), Some(f)) =
                    (current.get(&r.agent_id), self.release_handover.get())
            {
                f(&r.agent_id, now);
            }
            // 내 자식이 아니라 wait 할 수 없다 — 코드도 시그널도 모른다.
            if let Some(id) = r.incarnation_id {
                (self.on_exit)(RunnerExit {
                    agent_id: r.agent_id,
                    pid: r.pid,
                    incarnation_id: id,
                    code: None,
                    signal: None,
                    tail_lines: Vec::new(),
                    unconfirmed: probe.unknown(r.pid),
                });
            }
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<String, RunnerRecord>> {
        self.by_agent.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 러너 하나를 띄운다. 표의 잠금을 쥔 채 띄워 같은 에이전트의 동시 spawn 이 둘을 만들지 않게 한다.
    ///
    /// `runner_id` 는 밖(배정 조정기)에서 정한 세대 id 다 — 러너는 그 id 를 env(`HARKROOM_RUNNER_ID`)로 받아 링크에 hello 하므로
    /// spawn **전에** 정해져 있어야 하고, 표의 `incarnation_id` 도 같은 값이어야 한다(TS `spawnRunner(agentId, env, incarnationId?)`).
    /// 없으면 여기서 만든다(앱 `spawnRunner` 요청 경로).
    pub fn spawn_runner(
        self: &Arc<Self>,
        agent_id: &str,
        env: &[(String, String)],
        runner_id: Option<&str>,
    ) -> Result<SpawnOutcome, String> {
        self.spawn_runner_with(
            agent_id,
            env,
            runner_id,
            crate::runner_pick::RunnerPick::NODE,
        )
    }

    /// `spawn_runner` + 고른 러너 구현(B4-5c, 배정 조정기가 `runner_pick` 으로 정한 값).
    pub fn spawn_runner_with(
        self: &Arc<Self>,
        agent_id: &str,
        env: &[(String, String)],
        runner_id: Option<&str>,
        pick: crate::runner_pick::RunnerPick,
    ) -> Result<SpawnOutcome, String> {
        let mut reaped = Vec::new();
        // 회수 중 세대의 생사는 표 잠금을 쥐기 **전에** 잰다(security #1907 낮음).
        let probe = self.probe_retiring();
        let out = self.spawn_inner(agent_id, env, runner_id, pick, &probe, &mut reaped);
        self.finish_reaped(&probe, reaped);
        out
    }

    fn spawn_inner(
        self: &Arc<Self>,
        agent_id: &str,
        env: &[(String, String)],
        runner_id: Option<&str>,
        pick: crate::runner_pick::RunnerPick,
        probe: &RetiringProbe,
        reaped: &mut Vec<crate::retiring::Reaped>,
    ) -> Result<SpawnOutcome, String> {
        let mut table = self.table();
        if let Some(existing) = table.get(agent_id)
            && pid_alive(existing.pid)
        {
            return Ok(SpawnOutcome::Existing(existing.clone()));
        }
        // 앞 세대가 아직 인박스를 쥐고 있으면 띄우지 않는다 — 같은 인박스를 둘이 폴하면 같은 멘션에 두 번 답한다
        // (TS `retiringHoldsInbox`). 죽었거나(시작 시각 대조) 폴을 놓았으면 통과하고, 놓은 목록을 이관 보류로 심는다.
        let handover = {
            let mut set = self.retiring_set();
            let alive = probe.alive(set.boot_times());
            let holder = set.holds_inbox(agent_id, alive, reaped);
            self.keep_unconfirmed(probe, reaped);
            if let Some(pid) = holder {
                return Err(format!(
                    "{SPAWN_RETIRING} 앞 세대 러너(pid {pid})가 아직 인박스를 쥐고 있다"
                ));
            }
            set.handover_env(agent_id)
        };
        let env: Vec<(String, String)> = env.iter().cloned().chain(handover).collect();
        let env = env.as_slice();
        let Some(launch) = &self.launch else {
            return Err(
                "이 오퍼레이터(Rust)에는 러너 프로그램이 정해지지 않았다(--runner-command)".into(),
            );
        };
        let incarnation_id = match runner_id {
            Some(id) if !id.is_empty() => id.to_string(),
            Some(_) => return Err("러너 id 가 비었다".into()),
            None => new_incarnation_id().map_err(|e| e.to_string())?,
        };
        // `rust` 는 고른 쪽(`runner_pick`)이 파일이 있는 것을 본 뒤에만 온다 — 여기서 다시 찾지 않는다.
        let kind = if launch.rust_command.is_some() {
            pick.kind
        } else {
            crate::local_agents::RunnerKind::Node
        };
        // node 러너 프로그램이 없는 오퍼레이터가 node 로 고른 러너를 받았다 — 배정 쪽(`node_present`)이 먼저 거절하므로
        // 여기까지 오면 안 된다. 와도 엉뚱한 것을 띄우지 않고 실패로 돌린다(로그 파일도 만들지 않는다).
        let Some(program) = program_for(launch, kind) else {
            return Err(
                "node 러너 프로그램이 없다(--runner-command) — 이 러너는 띄우지 않는다".into(),
            );
        };
        // 로그를 **spawn 보다 먼저** 연다 — 회전도 이 순간(러너가 아직 안 연 파일)에 한다(`runner_log.rs`).
        let log = self.log_dir.get().and_then(|dir| {
            crate::runner_log::open_runner_log(
                dir,
                agent_id,
                crate::runner_log::RUNNER_LOG_MAX_BYTES,
                &|l| eprintln!("{l}"),
            )
        });
        let mut cmd = runner_command(program, launch, env, log.as_ref().map(|(f, _)| f));
        let spawned = cmd.spawn();
        // 오퍼레이터 쪽 사본은 spawn 성패와 상관없이 바로 닫는다 — 자식은 이미 자기 복제본을 받았다(TS `finally` close).
        drop(cmd);
        let log_path = log.map(|(_, p)| p);
        let mut child = spawned.map_err(|e| format!("러너를 못 띄웠다: {e}"))?;
        let pid = i32::try_from(child.id()).map_err(|_| "러너 pid 가 범위를 넘었다".to_string())?;
        // 커널 시작 시각은 **waiter 가 거두기 전에** 읽는다 — 그 전까지는 러너가 끝났어도 좀비가 pid 를 쥐고 있어서
        // 무관한 프로세스의 시작 시각을 우리 러너 것으로 적을 길이 없다. 못 읽으면 None(다음 오퍼레이터가 채택하지 않는다).
        let boot_time_sec = (self.boot_probe)(pid);
        let record = RunnerRecord {
            agent_id: agent_id.to_string(),
            pid,
            incarnation_id: incarnation_id.clone(),
            started_at_ms: now_ms(),
            term_sent_at_ms: None,
            boot_time_sec,
            link_secret: env
                .iter()
                .find(|(k, _)| k == "HARKROOM_RUNNER_SECRET")
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty()),
            adopted: false,
            log_path: log_path.clone(),
            runner_impl: Some(kind),
            runner_fallback: pick.fallback,
        };
        table.insert(agent_id.to_string(), record.clone());
        self.save_locked(&table);
        drop(table);

        let pid = record.pid;
        // 종료를 지켜보는 스레드. wait 가 자식을 거두므로 좀비가 남지 않는다.
        let me = Arc::clone(self);
        let agent = agent_id.to_string();
        std::thread::spawn(move || {
            let status = child.wait();
            {
                let mut t = me.table();
                // 지금 세대일 때만 뺀다 — 늦은 종료가 새 세대의 자리를 비우면 앱이 러너를 하나 더 띄운다.
                if t.get(&agent).map(|r| r.incarnation_id.as_str()) == Some(incarnation_id.as_str())
                {
                    t.remove(&agent);
                    // 장부도 줄인다 — 정상 종료한 러너가 다음 오퍼레이터의 후보로 남지 않게(TS exit 핸들러와 같다).
                    me.save_locked(&t);
                }
            }
            let (code, signal) = match status {
                #[cfg(unix)]
                Ok(s) => (s.code(), s.signal().map(signal_name)),
                // Windows 에는 시그널이 없다 — 강제 종료는 종료 코드 137 로 보인다.
                #[cfg(windows)]
                Ok(s) => (s.code(), None),
                Err(_) => (None, None),
            };
            #[cfg(unix)]
            if code == Some(0) {
                me.forget_below(pid);
            } else {
                me.sweep_below(pid);
            }
            // 꼬리를 **읽고 나서** 알린다 — 코드만 실린 통지가 먼저 가면 앱이 그 순간 사유를 단정한다(TS #473).
            (me.on_exit)(RunnerExit {
                agent_id: agent,
                pid,
                incarnation_id,
                code,
                signal,
                tail_lines: tail_of(log_path.as_deref()),
                unconfirmed: false,
            });
        });
        Ok(SpawnOutcome::Started(record))
    }

    /// SIGTERM 하나. 여기서 끝이다 — 승격 타이머를 걸지 마라.
    pub fn kill_runner(
        &self,
        agent_id: &str,
        incarnation_id: Option<&str>,
    ) -> Option<RunnerRecord> {
        self.kill_runner_if(agent_id, incarnation_id, &|| true)
    }

    /// `kill_runner` 와 같되, 채택 러너의 시작 시각 재대조(`ps`) **뒤**·SIGTERM **직전**에 `still()` 을 한 번 더 본다.
    /// 거짓이면 보내지 않고 `None`. 배정에 없는 채택 러너 회수가 쓴다 — ps 가 도는 몇 ms 사이 온 assign 을 놓치지
    /// 않으려고(security #1900 낮음, TS `adoptedReap.ts` 가 ps 뒤 다시 보는 것과 같은 순서).
    pub fn kill_runner_if(
        &self,
        agent_id: &str,
        incarnation_id: Option<&str>,
        still: &dyn Fn() -> bool,
    ) -> Option<RunnerRecord> {
        let mut table = self.table();
        let record = table.get_mut(agent_id)?;
        if let Some(id) = incarnation_id
            && record.incarnation_id != id
        {
            return None;
        }
        if record.adopted && !self.same_process(record) {
            let inc = record.incarnation_id.clone();
            drop(table);
            self.forget_reused(agent_id, &inc);
            return None;
        }
        if !still() {
            return None;
        }
        if record.term_sent_at_ms.is_none() {
            record.term_sent_at_ms = Some(now_ms());
        }
        #[cfg(unix)]
        {
            signal_sent(record.pid, libc::SIGTERM);
            Some(record.clone())
        }
        #[cfg(windows)]
        {
            let out = record.clone();
            drop(table);
            self.ask_runner_to_stop(&out.incarnation_id);
            Some(out)
        }
    }

    /// SIGKILL — 배정 해제의 유예가 끝났을 때(TS `deps.signal(agentId, 'SIGKILL')`). 보냈으면 `true`.
    /// 채택한 러너는 `kill_runner` 와 같이 커널 시작 시각을 다시 대조한다.
    pub fn force_kill(&self, agent_id: &str) -> bool {
        let table = self.table();
        let Some(record) = table.get(agent_id) else {
            return false;
        };
        if record.adopted && !self.same_process(record) {
            let inc = record.incarnation_id.clone();
            drop(table);
            self.forget_reused(agent_id, &inc);
            return false;
        }
        let pid = record.pid;
        // Windows 채택 러너: 위 대조와 끝내기 사이에 pid 로 다시 열지 않는다 — 연 손잡이로 시작 시각을 한 번 더 맞추고
        // 그 손잡이로 끝낸다(security #3092 nit 1). 내 자식은 waiter 가 `Child` 를 쥔 채 표 잠금 안에서만 기록을 빼므로
        // 기록이 보이는 동안 번호가 재사용되지 않는다.
        #[cfg(windows)]
        let sent = if record.adopted {
            record
                .boot_time_sec
                .is_some_and(|b| harkroom_os::proctree::terminate_process_if_started(pid, b))
        } else {
            pid_kill(pid)
        };
        // 유닉스: 끄기 직전의 아래를 적는다 — 러너가 죽으면 종료 처리가 이것으로 남은 명령을 걷는다.
        #[cfg(unix)]
        let sent = {
            if let Some(tree) = Descendants::of(pid, &ProcTable::read()) {
                self.below().insert(
                    pid,
                    Below {
                        tree,
                        gone_ticks: 0,
                    },
                );
            }
            pid_kill(pid)
        };
        // 신호는 표 잠금 안에서 보내고, 기록은 잠금을 놓은 뒤 쓴다.
        drop(table);
        if sent {
            eprintln!("{}", force_kill_line(agent_id, pid));
        }
        sent
    }

    /// 채택한 러너가 아직 그 프로세스인가 — 신호 **직전**에 커널 시작 시각을 `ps` 로 다시 읽어 장부 값과 맞춘다.
    ///
    /// 채택한 러너는 내 자식이 아니라 wait 로 죽음을 알 수 없다. `poll_adopted`(2초 주기)가 표에서 빼기 전에 pid 가
    /// 재사용되면 `kill(pid, 0)` 은 참이고, 그 틈의 신호는 무관한 프로세스에 간다. 장부에 시각이 없거나 지금 못 읽으면
    /// **다르다고 본다** — 모르는 채로 보내는 쪽이 더 나쁘다(채택 판정 `judge_candidate` 와 같은 쪽으로 기운다).
    fn same_process(&self, record: &RunnerRecord) -> bool {
        self.same_boot(record.pid, record.boot_time_sec)
    }

    /// 재사용된(또는 확인 못 한) 채택 러너를 표에서만 뺀다 — 신호는 보내지 않는다. `poll_adopted` 가 죽음을 본 것과 같게 종료를
    /// 알리되(코드·시그널은 모른다), 끝난 것을 확인하지 못했으면 그렇다고 싣고 끝날 때까지 다시 묻는다.
    /// 그 사이 같은 자리에 다른 세대가 섰으면 건드리지 않는다.
    fn forget_reused(&self, agent_id: &str, incarnation_id: &str) {
        // 잠금 밖에서 한 번 더 잰다 — 이미 신호를 보내지 않기로 했으니 같은 프로세스로 읽혀도 「끝남」은 아니다.
        let facts = self
            .table()
            .get(agent_id)
            .filter(|r| r.incarnation_id == incarnation_id)
            .map(|r| (r.pid, r.boot_time_sec));
        let Some((pid, boot)) = facts else { return };
        let unconfirmed = self.identity(pid, boot) != Identity::Gone;
        let gone = {
            let mut table = self.table();
            let gone = table
                .get(agent_id)
                .is_some_and(|r| r.incarnation_id == incarnation_id)
                .then(|| table.remove(agent_id))
                .flatten();
            if let Some(r) = &gone {
                if unconfirmed {
                    self.push_unconfirmed(RunnerLedgerEntry {
                        agent_id: r.agent_id.clone(),
                        pid: r.pid,
                        incarnation_id: r.incarnation_id.clone(),
                        link_secret: r.link_secret.clone(),
                        started_at_ms: r.started_at_ms,
                        boot_time_sec: r.boot_time_sec,
                        spawned_by_nonce: String::new(),
                        spawned_by_app_version: None,
                        retiring: None,
                    });
                }
                self.save_locked(&table);
            }
            gone
        };
        if let Some(r) = gone {
            eprintln!(
                "채택 러너의 커널 시작 시각이 장부와 다르거나 읽히지 않는다 — 신호를 보내지 않고 표에서 뺀다: agent={} pid={} 끝남 확인={}",
                r.agent_id, r.pid, !unconfirmed
            );
            #[cfg(unix)]
            self.sweep_below(r.pid);
            (self.on_exit)(RunnerExit {
                agent_id: r.agent_id,
                pid: r.pid,
                incarnation_id: r.incarnation_id,
                code: None,
                signal: None,
                tail_lines: tail_of(r.log_path.as_deref()),
                unconfirmed,
            });
        }
    }

    /// `RunnerInfo[]`.
    pub fn list_runners(&self) -> Vec<Value> {
        let table = self.table();
        let mut rows: Vec<&RunnerRecord> = table.values().collect();
        rows.sort_by_key(|r| r.started_at_ms);
        rows.into_iter()
            .map(|r| {
                let mut row = json!({
                    "agentId": r.agent_id,
                    "pid": r.pid,
                    "incarnationId": r.incarnation_id,
                    "startedAtMs": r.started_at_ms,
                    "alive": pid_alive(r.pid),
                    "termSentAtMs": r.term_sent_at_ms,
                    "adopted": r.adopted,
                });
                // B4-5c: 구현·떨어뜨린 이유. 모르면(채택한 러너) 싣지 않는다(TS `RunnerInfo` 와 같다).
                if let Some(k) = r.runner_impl {
                    row["runnerImpl"] = json!(k.as_str());
                }
                if let Some(f) = r.runner_fallback {
                    row["runnerFallback"] = json!(f.as_str());
                }
                row
            })
            .collect()
    }

    /// 오퍼레이터 옆 Rust 러너가 실행할 수 있는 일반 파일로 있는가(B4-5c, TS `rustRunnerPresent`). 링크를 따라가지 않는다.
    pub fn rust_runner_present(&self) -> bool {
        let Some(path) = self.launch.as_ref().and_then(|l| l.rust_command.as_deref()) else {
            return false;
        };
        runnable_regular_file(path)
    }

    /// node 러너 프로그램(`--runner-command`)이 실행할 수 있는 일반 파일로 있는가. 앱 번들은 node 러너를 싣지 않는다 —
    /// 프로그램이 없는데 node 로 고르면 띄우는 족족 죽는다. 링크를 따라가지 않는다([`Self::rust_runner_present`] 와 같은 잣대).
    pub fn node_runner_present(&self) -> bool {
        let Some(path) = self.launch.as_ref().and_then(|l| l.command.as_deref()) else {
            return false;
        };
        runnable_regular_file(path)
    }

    /// 표의 기록 사본, 시작 순 — hello announce 가 쓴다.
    pub fn records(&self) -> Vec<RunnerRecord> {
        let mut rows: Vec<RunnerRecord> = self.table().values().cloned().collect();
        rows.sort_by_key(|r| r.started_at_ms);
        rows
    }

    pub fn current_incarnation(&self, agent_id: &str) -> Option<String> {
        self.table().get(agent_id).map(|r| r.incarnation_id.clone())
    }

    /// 앞 오퍼레이터가 남긴 고아를 표에 올린다(TS `RunnerRegistry.adopt`). 신원 확인은 하지 않는다 —
    /// `adopt::plan_adoption` 이 이미 했고, 판정을 두 곳에 두면 한쪽만 강화되는 날이 온다.
    ///
    /// - `incarnation_id` 는 **장부 것을 그대로** 쓴다 — 새로 만들면 앱이 아는 세대와 갈려 `kill_runner` 가 조용히 거절된다.
    /// - 그 에이전트에 살아 있는 표가 있으면 **채택하지 않는다**(None) — 지금 러너를 밀어내 고아를 만들지 않는다.
    /// - `term_sent_at_ms` 는 None — 이 오퍼레이터는 SIGTERM 을 보낸 적이 없다(추측으로 채우지 않는다).
    /// - 내 자식이 아니라 wait 할 수 없다 — 종료는 `poll_adopted` 가 `kill(pid, 0)` 으로 묻는다.
    pub fn adopt_runner(&self, entry: &RunnerLedgerEntry) -> Option<RunnerRecord> {
        let mut table = self.table();
        if let Some(existing) = table.get(&entry.agent_id)
            && pid_alive(existing.pid)
        {
            return None;
        }
        let record = RunnerRecord {
            agent_id: entry.agent_id.clone(),
            pid: entry.pid,
            incarnation_id: entry.incarnation_id.clone(),
            started_at_ms: entry.started_at_ms,
            term_sent_at_ms: None,
            boot_time_sec: entry.boot_time_sec,
            // secret 도 잇는다 — 다음 장부 쓰기가 빠뜨리면 두 번째 재시작에서 다시 잃는다.
            link_secret: entry.link_secret.clone().filter(|s| !s.is_empty()),
            adopted: true,
            runner_impl: None,
            runner_fallback: None,
            // 경로는 agentId 하나로 정해진다 — 채택한 러너의 꼬리도 읽는다(TS `logs.pathFor`).
            log_path: self
                .log_dir
                .get()
                .map(|d| crate::runner_log::runner_log_path(d, &entry.agent_id)),
        };
        table.insert(entry.agent_id.clone(), record.clone());
        self.save_locked(&table);
        Some(record)
    }

    /// 채택한 러너의 생사를 묻고 끝난 것을 표·장부에서 뺀 뒤 종료를 알린다(TS `pollAdopted`).
    /// 코드·시그널은 **모른다**(None) — 지어내지 않는다. 주기는 부르는 쪽이 정한다(여기엔 타이머가 없다).
    ///
    /// 돌려주는 값은 「아직 지켜볼 것이 남았나」다 — 채택한 러너·회수 중 세대·끝남을 확인하지 못한 러너가 하나라도
    /// 남았으면 true. 모두 기동 때의 고아 채택(`adopt_orphans`)에서만 생기므로, false 가 한 번 나오면 그 뒤로는 물을 것이 없다.
    pub fn poll_adopted(&self) -> bool {
        let mut gone = Vec::new();
        let adopted_left = {
            let mut table = self.table();
            let dead: Vec<String> = table
                .values()
                .filter(|r| r.adopted && !pid_alive(r.pid))
                .map(|r| r.agent_id.clone())
                .collect();
            for agent in dead {
                if let Some(r) = table.remove(&agent) {
                    gone.push(r);
                }
            }
            if !gone.is_empty() {
                self.save_locked(&table);
            }
            table.values().any(|r| r.adopted)
        };
        for r in gone {
            #[cfg(unix)]
            self.sweep_below(r.pid);
            (self.on_exit)(RunnerExit {
                tail_lines: tail_of(r.log_path.as_deref()),
                agent_id: r.agent_id,
                pid: r.pid,
                incarnation_id: r.incarnation_id,
                code: None,
                signal: None,
                unconfirmed: false,
            });
        }
        // 회수 중 세대도 같은 주기로 거둔다(TS `pollAdopted` 앞부분) — 생사는 시작 시각 대조까지 본다.
        let probe = self.probe_retiring();
        let (reaped, retiring_left) = {
            let mut set = self.retiring_set();
            let alive = probe.alive(set.boot_times());
            let reaped = set.reap_dead(alive);
            self.keep_unconfirmed(&probe, &reaped);
            (reaped, !set.is_empty())
        };
        self.finish_reaped(&probe, reaped);
        let unconfirmed_left = self.poll_unconfirmed();
        adopted_left || retiring_left || unconfirmed_left
    }
}

/// 잠금 밖에서 잰 회수 중 세대의 생사(security #1907 낮음). pid → (잴 때 장부의 시작 시각, 판정).
struct RetiringProbe {
    measured: HashMap<i32, (Option<i64>, Identity)>,
}

impl RetiringProbe {
    /// 잠금 안에서 쓰는 판정 — 지금 회수 중 표의 시작 시각(`now`)이 잴 때와 같은 줄만 잰 결과를 믿는다. 그 사이에 새로 들어왔거나
    /// 바뀐 줄은 **살아 있다고** 본다: 거두지 않고, 인박스를 쥔 것으로 보아 spawn 을 다음 회차로 미루고, announce 에 싣는다 —
    /// 모두 다음 주기에 다시 재면 풀리는 쪽이다. 죽었다고 보는 쪽으로 틀리면 살아 있는 앞 세대와 새 세대가 같은 인박스를 폴한다.
    fn alive(&self, now: HashMap<i32, Option<i64>>) -> impl Fn(i32) -> bool + '_ {
        move |pid| match (self.measured.get(&pid), now.get(&pid)) {
            (Some((boot, id)), Some(cur)) if boot == cur => *id == Identity::Same,
            _ => true,
        }
    }

    /// [`Self::alive`] 와 같되 확인하지 못한 줄도 살아 있을 수 있다고 본다 — 서버에 알릴 때 쓴다.
    fn maybe_alive(&self, now: HashMap<i32, Option<i64>>) -> impl Fn(i32) -> bool + '_ {
        let alive = self.alive(now);
        move |pid| alive(pid) || self.unknown(pid)
    }

    /// 잴 때 끝난 것도 산 것도 확인하지 못했다.
    fn unknown(&self, pid: i32) -> bool {
        self.measured
            .get(&pid)
            .is_some_and(|(_, id)| *id == Identity::Unknown)
    }
}

/// 링크가 아닌 일반 파일이고 실행할 수 있는가. 유닉스는 실행 비트를 본다. Windows 에는 실행 비트가 없어 일반 파일이면 된다
/// (실행 파일인지는 띄울 때 OS 가 가른다).
fn runnable_regular_file(path: &str) -> bool {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.file_type().is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        m.file_type().is_file()
    }
}

// 시험은 유닉스 프로세스(sh·시그널·mode)를 띄운다 — Windows 실측은 W7.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn table(script: &str) -> (Arc<RunnerTable>, mpsc::Receiver<RunnerExit>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let t = RunnerTable::new(
            Some(RunnerLaunch {
                command: Some("/bin/sh".into()),
                args: vec!["-c".into(), script.into()],
                rust_command: None,
            }),
            Arc::new(move |e| {
                let _ = tx.lock().unwrap().send(e);
            }),
        );
        (t, rx)
    }

    /// spawn 하는 동안만 잡는다(`crate::FORK_GUARD` 주석).
    fn spawn(t: &Arc<RunnerTable>, env: &[(String, String)]) -> SpawnOutcome {
        let _g = crate::fork_guard();
        t.spawn_runner("a1", env, None).unwrap()
    }

    #[test]
    fn incarnation_id_is_uuid_v4() {
        let id = new_incarnation_id().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(id, new_incarnation_id().unwrap());
    }

    #[test]
    fn spawn_is_one_per_agent_and_own_process_group() {
        let (t, _rx) = table("sleep 30");
        let a = spawn(&t, &[]);
        assert!(matches!(a, SpawnOutcome::Started(_)));
        let b = spawn(&t, &[]);
        assert_eq!(b, SpawnOutcome::Existing(a.record().clone()));
        let pid = a.record().pid;
        // SAFETY: getpgid 는 메모리를 건드리지 않는다.
        assert_eq!(unsafe { libc::getpgid(pid) }, pid);
        let rows = t.list_runners();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["alive"], json!(true));
        assert_eq!(rows[0]["termSentAtMs"], Value::Null);
        signal_sent(pid, libc::SIGKILL);
    }

    #[test]
    fn env_reaches_runner_and_exit_carries_code() {
        let (t, rx) = table("exit \"$HK_CODE\"");
        let r = spawn(&t, &[("HK_CODE".into(), "7".into())]);
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.code, Some(7));
        assert_eq!(e.signal, None);
        assert_eq!(e.incarnation_id, r.record().incarnation_id);
        assert_eq!(e.to_json()["tailLines"], json!([]));
        assert!(t.list_runners().is_empty());
    }

    /// TS `runnerLog.test.ts` 「러너가 쓴 것이 로그 파일에 남는다」·「꼬리를 읽고 나서 통지한다」의 대조.
    #[test]
    fn runner_output_goes_to_log_file_and_exit_carries_tail_and_reason() {
        let dir =
            std::env::temp_dir().join(format!("hk-runners-log-{}", new_incarnation_id().unwrap()));
        let (t, rx) = table(&format!(
            "echo out1; echo err1 >&2; echo '{}' >&2; exit 78",
            crate::runner_log::CREDENTIAL_REJECTED_LINE
        ));
        t.set_log_dir(dir.clone());
        let r = spawn(&t, &[]);
        let path = crate::runner_log::runner_log_path(&dir, "a1");
        assert_eq!(r.record().log_path.as_deref(), Some(path.as_path()));
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.code, Some(78));
        assert_eq!(
            e.tail_lines,
            vec!["out1", "err1", crate::runner_log::CREDENTIAL_REJECTED_LINE]
        );
        assert_eq!(
            e.to_json()["tailLines"][2],
            json!(crate::runner_log::CREDENTIAL_REJECTED_LINE)
        );
        assert_eq!(
            crate::runner_log::runner_exit_reason(&e.tail_lines),
            Some("credential-rejected")
        );
        assert!(std::fs::read_to_string(&path).unwrap().contains("err1"));
    }

    /// 로그 뿌리를 못 쓰면 출력만 버리고 러너는 뜬다(로그는 기동 조건이 아니다).
    #[test]
    fn unwritable_log_dir_still_spawns_with_empty_tail() {
        let dir = std::env::temp_dir().join(format!(
            "hk-runners-nolog-{}",
            new_incarnation_id().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("operator"), "file, not dir").unwrap();
        let (t, rx) = table("echo hi; exit 3");
        t.set_log_dir(dir);
        let r = spawn(&t, &[]);
        assert_eq!(r.record().log_path, None);
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.code, Some(3));
        assert!(e.tail_lines.is_empty());
    }

    #[test]
    fn kill_sends_sigterm_once_and_checks_incarnation() {
        let (t, rx) = table("sleep 30");
        let r = spawn(&t, &[]).record().clone();
        assert!(t.kill_runner("a1", Some("other")).is_none());
        assert!(t.kill_runner("nobody", None).is_none());
        let k = t.kill_runner("a1", Some(&r.incarnation_id)).unwrap();
        assert!(k.term_sent_at_ms.is_some());
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.signal.as_deref(), Some("SIGTERM"));
        assert_eq!(e.code, None);
    }

    #[test]
    fn kill_never_escalates_to_sigkill() {
        // SIGTERM 을 무시하는 러너는 아무리 기다려도 살아 있어야 한다.
        let (t, _rx) = table("trap '' TERM; sleep 30");
        let r = spawn(&t, &[]).record().clone();
        std::thread::sleep(Duration::from_millis(200));
        t.kill_runner("a1", None).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert!(signal_sent(r.pid, 0));
        assert_eq!(t.list_runners()[0]["alive"], json!(true));
        signal_sent(r.pid, libc::SIGKILL);
    }

    #[test]
    fn late_exit_does_not_clear_new_incarnation() {
        let (t, rx) = table("sleep 30");
        let old = spawn(&t, &[]).record().clone();
        // 옛 세대를 표에서 밀어내고 새 세대가 선 것처럼 만든다.
        t.table().get_mut("a1").unwrap().incarnation_id = "new".into();
        signal_sent(old.pid, libc::SIGKILL);
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.incarnation_id, old.incarnation_id);
        assert_eq!(t.current_incarnation("a1").as_deref(), Some("new"));
    }

    #[test]
    fn given_runner_id_becomes_incarnation_and_empty_is_refused() {
        let (t, rx) = table("exit 0");
        let r = {
            let _g = crate::fork_guard();
            t.spawn_runner("a1", &[], Some("rid-from-coordinator"))
                .unwrap()
        };
        assert_eq!(r.record().incarnation_id, "rid-from-coordinator");
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.incarnation_id, "rid-from-coordinator");
        assert!(t.spawn_runner("a2", &[], Some("")).is_err());
    }

    /// B4-5c: 고른 구현에 따라 고정 경로 둘 중 하나를 띄운다 — rust_command 가 없으면 rust 를 골라도 node.
    #[test]
    fn program_for_picks_rust_command_only_when_rust_and_present() {
        use crate::local_agents::RunnerKind;
        let with = RunnerLaunch {
            command: Some("/app/harkroom-runner".into()),
            args: vec![],
            rust_command: Some("/app/harkroom-runner".into()),
        };
        assert_eq!(
            program_for(&with, RunnerKind::Rust),
            Some("/app/harkroom-runner")
        );
        assert_eq!(
            program_for(&with, RunnerKind::Node),
            Some("/app/harkroom-runner")
        );
        let without = RunnerLaunch {
            rust_command: None,
            ..with.clone()
        };
        assert_eq!(
            program_for(&without, RunnerKind::Rust),
            Some("/app/harkroom-runner")
        );
        // 앱 번들 꼴: node 러너 프로그램이 없다 — rust 는 그대로, node 는 띄울 것이 없다.
        let rust_only = RunnerLaunch {
            command: None,
            ..with
        };
        assert_eq!(
            program_for(&rust_only, RunnerKind::Rust),
            Some("/app/harkroom-runner")
        );
        assert_eq!(program_for(&rust_only, RunnerKind::Node), None);
    }

    /// node 러너 프로그램이 없는 오퍼레이터는 node 로 고른 러너를 띄우지 않는다 — 실패로 돌리고 표에도 안 남긴다.
    #[test]
    fn node_pick_without_node_program_is_refused() {
        let t = RunnerTable::new(
            Some(RunnerLaunch {
                command: None,
                args: vec![],
                rust_command: Some("/bin/sh".into()),
            }),
            Arc::new(|_| {}),
        );
        assert!(!t.node_runner_present());
        let err = t
            .spawn_runner_with("a1", &[], None, crate::runner_pick::RunnerPick::NODE)
            .unwrap_err();
        assert!(err.contains("node 러너 프로그램이 없다"), "{err}");
        assert!(t.records().is_empty());
    }

    /// 실행 가능한 일반 파일만 「있다」 — 프로그램이 안 정해졌거나 없는 파일이면 없다.
    #[test]
    fn node_runner_present_needs_executable_regular_file() {
        let at = |c: Option<&str>| {
            RunnerTable::new(
                Some(RunnerLaunch {
                    command: c.map(str::to_string),
                    args: vec![],
                    rust_command: None,
                }),
                Arc::new(|_| {}),
            )
            .node_runner_present()
        };
        // `/bin/sh` 는 리눅스에서 링크라(dash) 「일반 파일」이 아니다 — 시험이 직접 만든 파일로 본다.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("op-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("harkroom-runner");
        let path = file.to_string_lossy().into_owned();
        assert!(!at(Some(&path)));
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!at(Some(&path)));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(at(Some(&path)));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!at(Some("/nonexistent/harkroom-runner")));
        assert!(!at(None));
        assert!(!RunnerTable::new(None, Arc::new(|_| {})).node_runner_present());
    }

    /// B4-5c: 실행 가능한 일반 파일만 「있다」 — 없는 파일·실행 비트 없음·링크는 없다.
    #[test]
    fn rust_runner_present_needs_executable_regular_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("op-rs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("harkroom-runner");
        let at = |p: &std::path::Path| {
            RunnerTable::new(
                Some(RunnerLaunch {
                    command: Some("/x".into()),
                    args: vec![],
                    rust_command: Some(p.to_string_lossy().into_owned()),
                }),
                Arc::new(|_| {}),
            )
            .rust_runner_present()
        };
        assert!(!at(&file));
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!at(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(at(&file));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(!at(&link));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn coordinator_owned_parent_env_is_removed_then_request_env_applies() {
        let launch = RunnerLaunch {
            command: Some("/bin/sh".into()),
            args: vec![],
            rust_command: None,
        };
        let cmd = runner_command(
            "/bin/sh",
            &launch,
            &[
                ("HARKROOM_CHROME_HOST".into(), "0".into()),
                ("X".into(), "1".into()),
            ],
            None,
        );
        let envs: HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        // 조정기가 이번에 안 준 이름은 지운다(None) — 부모 셸의 `HARKROOM_COMMAND_HOOK=1` 이 새지 않는다.
        assert_eq!(envs.get("HARKROOM_COMMAND_HOOK"), Some(&None));
        assert_eq!(envs.get("HARKROOM_WORKING_DIR"), Some(&None));
        // 준 이름은 요청 값이 이긴다.
        assert_eq!(envs.get("HARKROOM_CHROME_HOST"), Some(&Some("0".into())));
        assert_eq!(envs.get("X"), Some(&Some("1".into())));
        // 사람이 정한 손잡이는 건드리지 않는다(물려받는다).
        assert!(!envs.contains_key("HARKROOM_CLAUDE_ACCOUNTS_DIR"));
        assert!(!envs.contains_key("CODEX_HOME"));
    }

    #[test]
    fn coordinator_owned_list_covers_every_key_runner_env_writes() {
        let src = include_str!("assignments.rs");
        let i = src.find("fn runner_env(").unwrap();
        let body = &src[i..i + src[i..].find("\n    }\n").unwrap()];
        let mut n = 0;
        for part in body.split("put(\"").skip(1) {
            let k = &part[..part.find('"').unwrap()];
            // PATH·AGENT_VERSION 은 사람 셸 값이 있어도 되는 이름이다 — 조정기 몫은 HARKROOM_* 만.
            if !k.starts_with("HARKROOM_") {
                continue;
            }
            assert!(COORDINATOR_OWNED_ENV.contains(&k), "{k} 가 목록에 없다");
            n += 1;
        }
        assert!(n >= 9, "runner_env 의 put 을 못 찾았다: {n}");
        // 계정 풀 이름은 상수로 싣는다(위 훑기에 안 걸린다) — 새 이름·별칭 둘 다 조정기 몫이다(CR5).
        assert!(body.contains("put(harkroom_accounts::ACCOUNT_POOL_ENV,"));
        assert!(COORDINATOR_OWNED_ENV.contains(&harkroom_accounts::ACCOUNT_POOL_ENV));
        assert!(COORDINATOR_OWNED_ENV.contains(&harkroom_accounts::ACCOUNT_POOL_ENV_ALIAS));
        assert!(COORDINATOR_OWNED_ENV.contains(&crate::assignments::PROVIDER_LANE_ENV));
    }

    type Snapshots = Arc<Mutex<Vec<Vec<RunnerLedgerEntry>>>>;

    /// 장부를 건 표 — 쓰기는 디스크 대신 스냅샷 목록에 쌓는다.
    fn ledgered(
        script: &str,
        probe: BootProbe,
    ) -> (Arc<RunnerTable>, mpsc::Receiver<RunnerExit>, Snapshots) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let t = Arc::new(RunnerTable {
            launch: Some(RunnerLaunch {
                command: Some("/bin/sh".into()),
                args: vec!["-c".into(), script.into()],
                rust_command: None,
            }),
            by_agent: Mutex::new(HashMap::new()),
            retiring: Mutex::new(crate::retiring::RetiringSet::new()),
            unconfirmed: Mutex::new(Vec::new()),
            confirmed_gone: OnceLock::new(),
            release_handover: OnceLock::new(),
            request_shutdown: OnceLock::new(),
            on_exit: Arc::new(move |e| {
                let _ = tx.lock().unwrap().send(e);
            }),
            ledger: OnceLock::new(),
            boot_probe: probe,
            log_dir: OnceLock::new(),
            #[cfg(unix)]
            below: Mutex::new(HashMap::new()),
        });
        let snaps: Snapshots = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&snaps);
        t.set_ledger(LedgerBinding {
            writer: RunnerLedgerWriter::with_write(
                std::env::temp_dir(),
                Box::new(|_| {}),
                Box::new(move |_, entries, _| sink.lock().unwrap().push(entries.to_vec())),
            ),
            nonce: "nonce-1".into(),
            app_version: Some("0.4.498".into()),
        });
        (t, rx, snaps)
    }

    fn last(t: &RunnerTable, snaps: &Snapshots) -> Vec<RunnerLedgerEntry> {
        t.ledger.get().unwrap().writer.drain();
        snaps.lock().unwrap().last().cloned().unwrap()
    }

    #[test]
    fn spawn_and_exit_write_ledger_with_boot_time_secret_and_origin() {
        let (t, rx, snaps) = ledgered("read _ < /dev/null; sleep 0.3", |pid| {
            Some(i64::from(pid) + 7)
        });
        let r = spawn(&t, &[("HARKROOM_RUNNER_SECRET".into(), "s3cret".into())])
            .record()
            .clone();
        assert_eq!(r.boot_time_sec, Some(i64::from(r.pid) + 7));
        assert_eq!(r.link_secret.as_deref(), Some("s3cret"));
        let rows = last(&t, &snaps);
        assert_eq!(rows.len(), 1);
        let e = &rows[0];
        assert_eq!((e.agent_id.as_str(), e.pid), ("a1", r.pid));
        assert_eq!(e.incarnation_id, r.incarnation_id);
        assert_eq!(e.boot_time_sec, Some(i64::from(r.pid) + 7));
        assert_eq!(e.link_secret.as_deref(), Some("s3cret"));
        assert_eq!(e.spawned_by_nonce, "nonce-1");
        assert_eq!(e.spawned_by_app_version.as_deref(), Some("0.4.498"));
        assert_eq!(e.retiring, None);
        // 끝나면 장부에서도 빠진다 — 정상 종료한 러너가 다음 오퍼레이터의 후보로 남지 않는다.
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(last(&t, &snaps).is_empty());
    }

    #[test]
    fn missing_boot_time_and_empty_secret_are_written_as_absent() {
        let (t, _rx, snaps) = ledgered("sleep 30", |_| None);
        let r = spawn(&t, &[("HARKROOM_RUNNER_SECRET".into(), String::new())])
            .record()
            .clone();
        let rows = last(&t, &snaps);
        assert_eq!(rows[0].boot_time_sec, None);
        assert_eq!(rows[0].link_secret, None);
        signal_sent(r.pid, libc::SIGKILL);
    }

    #[test]
    fn boot_time_is_read_before_reaping_even_if_runner_exits_at_once() {
        // 러너가 곧바로 끝나도 waiter 가 거두기 전이라 좀비가 pid 를 쥐고 있다 — 실물 ps 로 그 pid 의 시작 시각이 읽힌다.
        let (t, rx, _snaps) = ledgered("exit 0", crate::adopt::ps_boot_time_sec);
        let r = spawn(&t, &[]).record().clone();
        let now = now_ms() / 1000;
        let b = r
            .boot_time_sec
            .expect("거두기 전에는 좀비라도 시작 시각이 읽혀야 한다");
        assert!((now - b).abs() <= 5, "boot={b} now={now}");
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    #[test]
    fn record_debug_hides_link_secret() {
        let (t, _rx, _snaps) = ledgered("sleep 30", |_| None);
        let r = spawn(&t, &[("HARKROOM_RUNNER_SECRET".into(), "s3cret".into())])
            .record()
            .clone();
        let d = format!("{r:?}");
        assert!(!d.contains("s3cret"), "{d}");
        assert!(d.contains("<redacted>"));
        signal_sent(r.pid, libc::SIGKILL);
    }

    fn orphan(agent: &str, pid: i32) -> RunnerLedgerEntry {
        RunnerLedgerEntry {
            agent_id: agent.into(),
            pid,
            incarnation_id: "inc-orphan".into(),
            link_secret: Some("orph-s".into()),
            started_at_ms: 42,
            boot_time_sec: Some(7),
            spawned_by_nonce: "old-nonce".into(),
            spawned_by_app_version: Some("0.4.498".into()),
            retiring: None,
        }
    }

    /// SIGTERM 을 무시하는 「회수 중 러너」 흉내 — 회수(SIGTERM)를 받아도 살아 있어야 인박스 판정을 볼 수 있다.
    fn stubborn() -> std::process::Child {
        let _g = crate::fork_guard();
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("trap '' TERM; sleep 30 & wait; sleep 30")
            .spawn()
            .unwrap()
    }

    fn exit_of(rx: &mpsc::Receiver<RunnerExit>, inc: &str) -> RunnerExit {
        loop {
            let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if e.incarnation_id == inc {
                return e;
            }
        }
    }

    /// retiring 2/2 — 회수 중 세대가 인박스를 쥐면 spawn 은 `retiring` 거절, **그 세대 자신의 id** 로 온 pollStopped 만
    /// 받고(security #1906 ③), 그 뒤 교체 러너에 이관 보류 env 를 심는다. 장부·announce 에도 회수 줄이 실린다.
    #[test]
    fn retiring_holds_inbox_until_own_poll_stopped_then_handover_env() {
        let (t, rx, snaps) = ledgered(
            "[ \"$HARKROOM_HANDOVER_HOLD\" = 11,12 ] && [ \"$HARKROOM_HANDOVER_DONE\" = 13 ] && exit 5; exit 9",
            |_| Some(7),
        );
        let mut old = stubborn();
        let pid = old.id() as i32;
        assert!(
            t.retire(&orphan("a1", pid)),
            "시작 시각이 같으면 SIGTERM 을 보낸다"
        );
        std::thread::sleep(Duration::from_millis(100));
        assert!(signal_sent(pid, 0), "TERM 을 무시하는 앞 세대는 산다");
        let refused = t.spawn_runner("a1", &[], None).unwrap_err();
        assert!(refused.starts_with(SPAWN_RETIRING), "{refused}");
        // 남의 id 로 온 pollStopped 는 받지 않는다.
        assert!(!t.note_poll_stopped("a1", "someone-else", &[1], &[]));
        assert!(
            t.spawn_runner("a1", &[], None)
                .unwrap_err()
                .starts_with(SPAWN_RETIRING)
        );
        // 장부의 회수 줄·announce.
        assert!(t.note_poll_stopped("a1", "inc-orphan", &[11, 12], &[12, 13]));
        let rows = last(&t, &snaps);
        let row = rows.iter().find(|r| r.pid == pid).expect("회수 줄");
        assert_eq!(
            row.retiring,
            Some(crate::runner_ledger::RetiringFacts {
                holding: vec![11, 12],
                done: vec![12, 13]
            })
        );
        assert_eq!(row.link_secret.as_deref(), Some("orph-s"));
        assert!(
            crate::hello::announce_of(&t)
                .iter()
                .any(|a| a.runner_id == "inc-orphan" && a.pid == i64::from(pid))
        );
        // 폴을 놓았으니 교체가 뜨고, 보류(11,12)와 끝남(13 — 보류에 든 12 는 뺌)을 env 로 받는다.
        let r = spawn(&t, &[]).record().clone();
        assert_eq!(exit_of(&rx, &r.incarnation_id).code, Some(5));
        old.kill().unwrap();
        old.wait().unwrap();
    }

    /// security #1906 ①② — 회수 중 세대의 생사·회수 신호는 `kill(pid,0)` 이 아니라 커널 시작 시각 대조를 거친다.
    #[test]
    fn retiring_alive_and_retire_signal_check_boot_time_not_just_pid() {
        use std::sync::atomic::{AtomicI64, Ordering};
        static BOOT: AtomicI64 = AtomicI64::new(7);
        fn probe(_: i32) -> Option<i64> {
            Some(BOOT.load(Ordering::SeqCst))
        }
        let (t, rx, _s) = ledgered("sleep 30", probe);
        // 시작 시각이 다르면 회수 줄에 적지도, SIGTERM 을 보내지도 않는다.
        BOOT.store(99, Ordering::SeqCst);
        let mut other = outside("30");
        let opid = other.id() as i32;
        assert!(!t.retire(&orphan("b1", opid)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            signal_sent(opid, 0),
            "무관한 프로세스에 SIGTERM 이 가지 않았다"
        );
        assert!(t.retiring_runners().is_empty());
        other.kill().unwrap();
        other.wait().unwrap();
        // 같으면 적고 막는다.
        BOOT.store(7, Ordering::SeqCst);
        let mut old = stubborn();
        let pid = old.id() as i32;
        assert!(t.retire(&orphan("a1", pid)));
        assert!(
            t.spawn_runner("a1", &[], None)
                .unwrap_err()
                .starts_with(SPAWN_RETIRING)
        );
        // pid 는 살아 있어도 시작 시각이 달라지면(재사용) 앞 세대는 없다 — 막지 않고 거두며 종료를 알린다.
        BOOT.store(99, Ordering::SeqCst);
        assert!(t.retiring_runners().is_empty());
        let r = spawn(&t, &[]).record().clone();
        let e = exit_of(&rx, "inc-orphan");
        assert_eq!((e.code, e.signal.as_deref()), (None, None));
        BOOT.store(7, Ordering::SeqCst);
        assert!(t.force_kill("a1") || !signal_sent(r.pid, 0));
        old.kill().unwrap();
        old.wait().unwrap();
    }

    /// security #1907 낮음 — 회수 중 세대의 생사(`ps` 로 시작 시각 읽기)는 표·회수 중 표 잠금을 **쥐지 않은 채** 잰다.
    /// spawn 거절·announce·주기 거두기 세 길 모두. 잴 때 잠금이 잡혀 있으면 기록해 두고 끝에 실패시킨다.
    #[test]
    fn retiring_liveness_is_probed_outside_both_locks() {
        use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
        static TABLE: OnceLock<Arc<RunnerTable>> = OnceLock::new();
        static RETIRED_PID: AtomicI32 = AtomicI32::new(-1);
        static PROBED: AtomicI32 = AtomicI32::new(0);
        static HELD: AtomicBool = AtomicBool::new(false);
        fn probe(pid: i32) -> Option<i64> {
            if pid == RETIRED_PID.load(Ordering::SeqCst)
                && let Some(t) = TABLE.get()
            {
                PROBED.fetch_add(1, Ordering::SeqCst);
                if t.retiring.try_lock().is_err() || t.by_agent.try_lock().is_err() {
                    HELD.store(true, Ordering::SeqCst);
                }
            }
            Some(7)
        }
        let (t, _rx, _s) = ledgered("sleep 30", probe);
        let _ = TABLE.set(Arc::clone(&t));
        let mut old = stubborn();
        let pid = old.id() as i32;
        RETIRED_PID.store(pid, Ordering::SeqCst);
        assert!(t.retire(&orphan("a1", pid)));
        let before = PROBED.load(Ordering::SeqCst);
        // 살아 있고 시작 시각이 같다 — spawn 은 거절, announce 에 실림, 거두지 않음.
        assert!(
            t.spawn_runner("a1", &[], None)
                .unwrap_err()
                .starts_with(SPAWN_RETIRING)
        );
        assert_eq!(t.retiring_runners().len(), 1);
        assert!(t.poll_adopted(), "회수 중 세대가 살아 있으면 더 지켜본다");
        assert_eq!(t.retiring_runners().len(), 1);
        assert!(
            PROBED.load(Ordering::SeqCst) >= before + 3,
            "세 길이 모두 생사를 쟀다"
        );
        assert!(!HELD.load(Ordering::SeqCst), "잠금을 쥔 채 ps 를 불렀다");
        old.kill().unwrap();
        old.wait().unwrap();
    }

    /// 잠금 밖에서 잰 뒤 그 줄이 바뀌었으면(시작 시각이 다르면) 잰 값을 믿지 않고 살아 있다고 본다 — 거두지 않는 쪽.
    #[test]
    fn probe_result_is_trusted_only_for_the_same_row() {
        let mut measured = HashMap::new();
        measured.insert(10, (Some(7), Identity::Gone));
        measured.insert(11, (Some(7), Identity::Same));
        let p = RetiringProbe { measured };
        let mut now = HashMap::new();
        now.insert(10, Some(7)); // 같은 줄 — 잰 값(죽음)을 쓴다
        now.insert(11, Some(7));
        now.insert(12, Some(7)); // 잰 뒤에 들어온 줄 — 살아 있다고 본다
        let alive = p.alive(now.clone());
        assert!(!alive(10));
        assert!(alive(11));
        assert!(alive(12));
        now.insert(10, Some(8)); // 같은 pid 지만 줄이 바뀌었다 — 살아 있다고 본다
        let alive = p.alive(now);
        assert!(alive(10));
    }

    /// 마지막 회수 중 세대가 물러나면 지금 세대 러너에 보류 풀기를 알린다(TS `reapRetiring` → `handover.released`).
    #[test]
    fn last_retiring_gone_releases_handover_to_current_runner() {
        let (t, rx, _s) = ledgered("sleep 30", |_| Some(7));
        let released: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let sink = Arc::clone(&released);
        t.set_release_handover(Box::new(move |a, r| {
            sink.lock().unwrap().push((a.to_string(), r.to_string()))
        }));
        let mut old = stubborn();
        assert!(t.retire(&orphan("a1", old.id() as i32)));
        assert!(t.note_poll_stopped("a1", "inc-orphan", &[3], &[]));
        let now = spawn(&t, &[]).record().clone();
        assert!(
            released.lock().unwrap().is_empty(),
            "앞 세대가 살아 있는 동안은 풀지 않는다"
        );
        old.kill().unwrap();
        old.wait().unwrap();
        assert!(
            !t.poll_adopted(),
            "회수 중 세대가 물러났고 지금 러너는 내 자식이다 — 물을 것이 없다"
        );
        assert_eq!(
            released.lock().unwrap().clone(),
            vec![("a1".to_string(), now.incarnation_id.clone())]
        );
        assert_eq!(exit_of(&rx, "inc-orphan").code, None);
        assert!(t.force_kill("a1"));
    }

    /// 남의 자식처럼 다룰 프로세스 — 이 시험이 띄우되 표 밖에서 거둔다.
    fn outside(secs: &str) -> std::process::Child {
        let _g = crate::fork_guard();
        std::process::Command::new("/bin/sleep")
            .arg(secs)
            .spawn()
            .unwrap()
    }

    #[test]
    fn adopt_keeps_ledger_incarnation_and_secret_then_poll_reports_unknown_exit() {
        let (t, rx, snaps) = ledgered("sleep 30", |_| None);
        let mut child = outside("30");
        let pid = child.id() as i32;
        let r = t
            .adopt_runner(&orphan("a1", pid))
            .expect("빈 자리면 채택한다");
        assert!(r.adopted);
        assert_eq!(r.incarnation_id, "inc-orphan");
        assert_eq!(r.term_sent_at_ms, None);
        assert_eq!(t.current_incarnation("a1").as_deref(), Some("inc-orphan"));
        let rows = last(&t, &snaps);
        assert_eq!(rows[0].link_secret.as_deref(), Some("orph-s"));
        assert_eq!(rows[0].boot_time_sec, Some(7));
        // 살아 있으면 poll 은 아무것도 안 한다.
        assert!(t.poll_adopted(), "채택한 러너가 살아 있으면 더 지켜본다");
        assert!(rx.try_recv().is_err());
        // 같은 에이전트의 spawn 은 채택한 세대를 그대로 돌려준다(둘이 되지 않는다).
        assert!(matches!(spawn(&t, &[]), SpawnOutcome::Existing(_)));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!t.poll_adopted(), "채택한 러너가 끝났다 — 물을 것이 없다");
        let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            (e.agent_id.as_str(), e.incarnation_id.as_str()),
            ("a1", "inc-orphan")
        );
        assert_eq!((e.code, e.signal), (None, None));
        assert!(last(&t, &snaps).is_empty());
        assert_eq!(t.current_incarnation("a1"), None);
    }

    #[test]
    fn adopt_refuses_when_live_runner_holds_the_seat() {
        let (t, _rx, _snaps) = ledgered("sleep 30", |_| None);
        let live = spawn(&t, &[]).record().clone();
        let mut child = outside("30");
        assert_eq!(t.adopt_runner(&orphan("a1", child.id() as i32)), None);
        assert_eq!(
            t.current_incarnation("a1").as_deref(),
            Some(live.incarnation_id.as_str())
        );
        child.kill().unwrap();
        child.wait().unwrap();
        signal_sent(live.pid, libc::SIGKILL);
    }

    /// security c2b-3(낮음) — 채택 러너에 신호를 보내기 직전에 커널 시작 시각을 다시 대조한다.
    #[test]
    fn adopted_signal_rechecks_boot_time_and_sends_when_same() {
        let (t, rx, _snaps) = ledgered("sleep 30", |_| Some(7));
        let mut child = outside("30");
        let pid = child.id() as i32;
        t.adopt_runner(&orphan("a1", pid)).unwrap();
        let r = t.kill_runner("a1", None).expect("같은 프로세스면 보낸다");
        assert!(r.term_sent_at_ms.is_some());
        let st = child.wait().unwrap();
        assert_eq!(st.signal(), Some(libc::SIGTERM));
        assert!(rx.try_recv().is_err(), "보낸 경우는 poll 이 죽음을 알린다");
        assert!(!t.poll_adopted(), "채택한 러너가 끝났다");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap().agent_id,
            "a1"
        );
    }

    #[test]
    fn adopted_signal_skipped_and_forgotten_when_boot_time_differs_or_unreadable() {
        // (지금 읽히는 시각, 끝난 것을 확인했나) — 한참 뒤에 뜬 프로세스면 재사용이고, 조금 어긋나거나 못 읽으면 모르는 것이다.
        let probes: [(BootProbe, bool); 3] = [
            (|_| Some(7 + 3600), true),
            (|_| Some(8), false),
            (|_| None, false),
        ];
        for (probe, confirmed) in probes {
            let (t, rx, snaps) = ledgered("sleep 30", probe);
            let mut child = outside("30");
            let pid = child.id() as i32;
            t.adopt_runner(&orphan("a1", pid)).unwrap();
            assert_eq!(
                t.kill_runner("a1", None),
                None,
                "다르면 SIGTERM 을 보내지 않는다"
            );
            // 표·장부에서 빠지고 종료를 알린다(코드 모름).
            let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!((e.agent_id.as_str(), e.code, e.signal), ("a1", None, None));
            assert_eq!(t.current_incarnation("a1"), None);
            assert_eq!(e.unconfirmed, !confirmed);
            // 모르면 hello·장부에 남아 다음 오퍼레이터도 다시 묻는다.
            let left = usize::from(!confirmed);
            assert_eq!(t.unconfirmed_runners().len(), left);
            assert_eq!(last(&t, &snaps).len(), left);
            // 프로세스는 그대로 산다 — 신호가 가지 않았다.
            assert!(signal_sent(pid, 0));
            assert_eq!(child.try_wait().unwrap(), None);

            t.adopt_runner(&orphan("a1", pid)).unwrap();
            assert!(!t.force_kill("a1"), "SIGKILL 도 같은 대조를 거친다");
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap().agent_id,
                "a1"
            );
            assert!(signal_sent(pid, 0));
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    /// 끝난 것을 확인하지 못한 채택 러너 — 새 러너가 떠도 잊지 않고, 정말 끝나면 서버에만 한 번 알린다.
    #[test]
    fn unconfirmed_runner_is_kept_until_it_is_really_gone() {
        let (t, rx, snaps) = ledgered("sleep 30", |_| None);
        let gone: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let sink = Arc::clone(&gone);
        t.set_confirmed_gone(Box::new(move |a, r| {
            sink.lock().unwrap().push((a.into(), r.into()))
        }));
        let mut child = outside("30");
        let pid = child.id() as i32;
        t.adopt_runner(&orphan("a1", pid)).unwrap();
        assert_eq!(t.kill_runner("a1", None), None);
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().unconfirmed);
        let now = spawn(&t, &[]).record().clone();
        assert!(t.poll_adopted(), "아직 모르면 더 지켜본다");
        assert_eq!(
            t.unconfirmed_runners(),
            [("a1".to_string(), pid, "inc-orphan".to_string())]
        );
        let row = last(&t, &snaps).into_iter().find(|r| r.pid == pid).unwrap();
        assert_eq!(row.link_secret.as_deref(), Some("orph-s"));
        assert!(gone.lock().unwrap().is_empty());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!t.poll_adopted());
        assert_eq!(
            *gone.lock().unwrap(),
            [("a1".to_string(), "inc-orphan".to_string())]
        );
        assert!(t.unconfirmed_runners().is_empty());
        assert!(
            rx.try_recv().is_err(),
            "종료 통지를 한 번 더 내지 않는다 — 지금 러너의 일을 건드린다"
        );
        assert_eq!(last(&t, &snaps).len(), 1);
        signal_sent(now.pid, libc::SIGKILL);
    }

    /// 회수 중 세대의 시작 시각이 읽히지 않게 됐다 — 자리는 비우되 「끝남」이라고 알리지 않는다. hello 에서도 빠지지 않는다.
    #[test]
    fn retiring_runner_that_turns_unreadable_is_unconfirmed_not_gone() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static READABLE: AtomicBool = AtomicBool::new(true);
        fn probe(_: i32) -> Option<i64> {
            READABLE.load(Ordering::SeqCst).then_some(7)
        }
        let (t, rx, snaps) = ledgered("sleep 30", probe);
        let mut old = stubborn();
        let pid = old.id() as i32;
        assert!(t.retire(&orphan("a1", pid)));
        READABLE.store(false, Ordering::SeqCst);
        assert_eq!(
            t.retiring_runners().len(),
            1,
            "거두기 전에는 도는 것으로 싣는다"
        );
        let now = spawn(&t, &[]).record().clone();
        assert!(exit_of(&rx, "inc-orphan").unconfirmed);
        assert!(t.retiring_runners().is_empty());
        assert_eq!(t.unconfirmed_runners().len(), 1);
        let row = last(&t, &snaps).into_iter().find(|r| r.pid == pid).unwrap();
        assert!(row.retiring.is_some(), "다음 오퍼레이터가 다시 회수한다");
        // 회수하려는데 처음부터 안 읽히는 것도 같다.
        let mut other = outside("30");
        let mut e = orphan("b1", other.id() as i32);
        e.incarnation_id = "inc-b".into();
        assert!(!t.retire(&e));
        assert_eq!(t.unconfirmed_runners().len(), 2);
        for c in [&mut old, &mut other] {
            c.kill().unwrap();
            c.wait().unwrap();
        }
        assert!(!t.poll_adopted());
        assert!(t.unconfirmed_runners().is_empty());
        signal_sent(now.pid, libc::SIGKILL);
    }

    /// ①b(s21c-2c-1b-2) — 배정에 없는 채택 러너만, 받음 표지가 있을 때만, 같은 프로세스일 때만 SIGTERM.
    #[test]
    fn reap_unassigned_adopted_only_when_synced_and_same_process() {
        use std::collections::HashSet;
        let knows = |_: &str| true;
        // 못 받았으면 아무것도 안 한다.
        let (t, _rx, _s) = ledgered("sleep 30", |_| Some(7));
        let mut child = outside("30");
        let pid = child.id() as i32;
        t.adopt_runner(&orphan("gone", pid)).unwrap();
        assert!(crate::community::reap_unassigned_adopted(&|| None, &t, &knows).is_empty());
        // 남길 것에 있으면 안 죽인다.
        let keep: HashSet<String> = ["gone".to_string()].into();
        assert!(
            crate::community::reap_unassigned_adopted(&|| Some(keep.clone()), &t, &knows)
                .is_empty()
        );
        // 로컬 설정에 없는 에이전트는 이 길로 안 건드린다.
        assert!(
            crate::community::reap_unassigned_adopted(&|| Some(HashSet::new()), &t, &|_| false)
                .is_empty()
        );
        assert!(signal_sent(pid, 0));
        // 받았고 없고 같은 프로세스면 SIGTERM.
        assert_eq!(
            crate::community::reap_unassigned_adopted(&|| Some(HashSet::new()), &t, &knows),
            vec!["gone".to_string()]
        );
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));

        // 시작 시각이 다르면 보내지 않는다.
        let (t2, _rx2, _s2) = ledgered("sleep 30", |_| Some(8));
        let mut child2 = outside("30");
        let pid2 = child2.id() as i32;
        t2.adopt_runner(&orphan("gone", pid2)).unwrap();
        assert!(
            crate::community::reap_unassigned_adopted(&|| Some(HashSet::new()), &t2, &knows)
                .is_empty()
        );
        assert!(signal_sent(pid2, 0));
        child2.kill().unwrap();
        child2.wait().unwrap();
    }

    /// security #1900 낮음 — 시작 시각 재대조(ps)가 도는 사이 배정이 오면 SIGTERM 을 보내지 않는다(kill 직전 `keep()` 재확인).
    #[test]
    fn reap_rechecks_keep_after_boot_probe() {
        use std::collections::HashSet;
        use std::sync::atomic::{AtomicBool, Ordering};
        // BootProbe 는 fn 포인터라 이 시험 전용 static 으로 「ps 가 도는 사이 assign 이 왔다」를 흉내 낸다.
        static ARMED: AtomicBool = AtomicBool::new(false);
        static ASSIGNED: AtomicBool = AtomicBool::new(false);
        fn probe(_: i32) -> Option<i64> {
            if ARMED.load(Ordering::SeqCst) {
                ASSIGNED.store(true, Ordering::SeqCst);
            }
            Some(7)
        }
        let (t, _rx, _s) = ledgered("sleep 30", probe);
        let mut child = outside("30");
        let pid = child.id() as i32;
        t.adopt_runner(&orphan("late", pid)).unwrap();
        ARMED.store(true, Ordering::SeqCst);
        let keep = || {
            Some(if ASSIGNED.load(Ordering::SeqCst) {
                HashSet::from(["late".to_string()])
            } else {
                HashSet::new()
            })
        };
        // 처음 볼 때는 배정에 없다 → kill_runner_if 안의 ps(probe) 동안 배정이 온다 → 신호 직전 재확인에서 멈춘다.
        assert!(crate::community::reap_unassigned_adopted(&keep, &t, &|_| true).is_empty());
        assert!(
            ASSIGNED.load(Ordering::SeqCst),
            "probe 가 불려 배정이 들어왔다"
        );
        assert!(signal_sent(pid, 0), "SIGTERM 이 가지 않아 프로세스가 산다");
        assert!(
            t.records().iter().any(|r| r.agent_id == "late"),
            "표에 그대로 남는다"
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// 기록 줄에는 pid·신호 이름이 남고 러너 로그 꼬리는 남지 않는다. 앱·서버로 가는 칸은 그대로다.
    #[test]
    fn log_lines_carry_pid_and_signal_but_not_the_tail() {
        let e = RunnerExit {
            agent_id: "a1".into(),
            pid: 4242,
            incarnation_id: "inc-1".into(),
            code: None,
            signal: Some("SIGKILL".into()),
            tail_lines: vec!["tail-text".into()],
            unconfirmed: true,
        };
        assert_eq!(
            e.log_line(),
            "러너 종료: agent=a1 pid=4242 code=None signal=Some(\"SIGKILL\")"
        );
        assert!(e.to_json().get("pid").is_none());
        assert!(e.to_json().get("unconfirmed").is_none());
        assert!(force_kill_line("a1", 4242).starts_with("강제 종료: agent=a1 pid=4242 "));
    }

    #[test]
    fn own_child_is_signalled_without_boot_recheck() {
        // 내 자식은 wait 로 죽음을 아니 pid 재사용 틈이 없다 — 대조 없이(못 읽어도) 보낸다.
        let (t, rx, _snaps) = ledgered("sleep 30", |_| None);
        let r = spawn(&t, &[]).record().clone();
        assert!(t.force_kill("a1"));
        let e = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(e.incarnation_id, r.incarnation_id);
        assert_eq!(e.signal.as_deref(), Some("SIGKILL"));
        assert_eq!(e.pid, r.pid);
    }

    #[test]
    fn zombie_keeps_boot_time_readable_until_reaped_order_fixed() {
        // security c2b-3 ③ — 순서를 고정한다: 러너가 표지 파일을 남기고 **끝난 것을 확인한 뒤**, 거두기(wait) 전에 읽는다.
        let mark = std::env::temp_dir().join(format!("hk-zombie-{}", std::process::id()));
        let _ = std::fs::remove_file(&mark);
        let mut child = {
            let _g = crate::fork_guard();
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("touch '{}'", mark.display()))
                .spawn()
                .unwrap()
        };
        let pid = child.id() as i32;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !mark.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "표지 파일이 안 생겼다"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // 파일이 생긴 뒤에도 셸이 끝날 때까지 기다린다 — waitpid(WNOHANG|WNOWAIT) 대신 ps 의 상태(Z)로 본다.
        loop {
            let st = std::process::Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            if String::from_utf8_lossy(&st.stdout)
                .trim_start()
                .starts_with('Z')
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "좀비가 안 됐다");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(signal_sent(pid, 0), "거두기 전 좀비는 kill(pid,0) 이 산다");
        let b = crate::adopt::ps_boot_time_sec(pid).expect("좀비라도 시작 시각이 읽혀야 한다");
        assert!((now_ms() / 1000 - b).abs() <= 5);
        child.wait().unwrap();
        let _ = std::fs::remove_file(&mark);
    }

    #[test]
    fn no_launch_means_refusal() {
        let t = RunnerTable::new(None, Arc::new(|_| {}));
        assert!(
            t.spawn_runner("a1", &[], None)
                .unwrap_err()
                .contains("--runner-command")
        );
        assert!(!signal_sent(0, 0));
        assert!(!signal_sent(-1, 0));
    }

    /// 러너 꼴 — 다른 그룹에서 명령을 돌리고 그 번호를 파일에 적는다.
    fn runner_with_command(tail: &str) -> (Arc<RunnerTable>, mpsc::Receiver<RunnerExit>, i32, i32) {
        let f = std::env::temp_dir().join(format!("hk-below-{}", new_incarnation_id().unwrap()));
        let (t, rx) = table(&format!(
            "set -m; /bin/sleep 62 & echo $! > \"$HK_F.t\"; mv \"$HK_F.t\" \"$HK_F\"; {tail}"
        ));
        let r = spawn(&t, &[("HK_F".into(), f.to_string_lossy().into_owned())]);
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !f.exists() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let cmd: i32 = std::fs::read_to_string(&f).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(&f);
        (t, rx, r.record().pid, cmd)
    }

    fn gone_within(pid: i32, limit: Duration) -> bool {
        let until = std::time::Instant::now() + limit;
        while std::time::Instant::now() < until {
            if !pid_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// [사용 중지] 유예 뒤 강제 종료 — 러너가 돌리던 명령까지 끝난다(주기가 한 번도 안 돌았어도).
    #[test]
    fn force_kill_takes_commands_along() {
        let (t, rx, _, cmd) = runner_with_command("wait");
        assert!(pid_alive(cmd));
        assert!(t.force_kill("a1"));
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(gone_within(cmd, Duration::from_secs(5)));
    }

    /// 러너가 밖에서 강제로 죽었다 — 앞 주기에 적어 둔 것으로 걷는다.
    #[test]
    fn runner_killed_outside_leaves_no_commands() {
        let (t, rx, pid, cmd) = runner_with_command("wait");
        t.note_below();
        signal_sent(pid, libc::SIGKILL);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(gone_within(cmd, Duration::from_secs(5)));
        assert!(t.below().is_empty());
    }

    /// 회수 중 러너의 시작 시각을 한 번 못 읽어 표에서 빠져도, 살아 있는 그 러너의 명령은 끄지 않는다(security #3306).
    /// 그 러너가 정말 끝나면 뒤 주기가 걷는다.
    #[test]
    fn unreadable_boot_time_never_sweeps_a_live_runner() {
        use std::io::BufRead;
        use std::sync::atomic::{AtomicBool, Ordering};
        static BLIND: AtomicBool = AtomicBool::new(false);
        let (t, _rx, _s) = ledgered("sleep 30", |_| (!BLIND.load(Ordering::SeqCst)).then_some(7));
        let mut old = {
            let _g = crate::fork_guard();
            Command::new("/bin/sh")
                .args([
                    "-c",
                    "trap '' TERM; set -m; /bin/sleep 63 >/dev/null & echo $!; while :; do wait; done",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut line = String::new();
        std::io::BufReader::new(old.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let cmd: i32 = line.trim().parse().unwrap();
        let pid = old.id() as i32;
        assert!(t.retire(&orphan("a1", pid)));
        t.note_below();
        assert!(t.below().contains_key(&pid));
        BLIND.store(true, Ordering::SeqCst);
        t.poll_adopted();
        assert!(t.retiring_set().is_empty(), "표에서는 빠졌다");
        assert!(pid_alive(pid));
        assert!(
            !gone_within(cmd, Duration::from_secs(3)),
            "살아 있는 러너의 명령은 둔다"
        );
        old.kill().unwrap();
        old.wait().unwrap();
        for _ in 0..BELOW_ORPHAN_TICKS {
            t.note_below();
        }
        assert!(gone_within(cmd, Duration::from_secs(5)));
        assert!(t.below().is_empty());
    }

    /// 스스로 끝낸 러너(코드 0)가 남긴 것은 건드리지 않는다.
    #[test]
    fn clean_exit_leaves_background_commands() {
        let (t, rx, _, cmd) = runner_with_command("/bin/sleep 1; exit 0");
        t.note_below();
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!gone_within(cmd, Duration::from_secs(2)));
        assert!(t.below().is_empty());
        signal_sent(cmd, libc::SIGKILL);
    }
}
