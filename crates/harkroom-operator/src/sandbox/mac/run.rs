//! 상자 하나를 띄우고 끝까지 지켜본다.

use std::io::{self, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::limits::{EVERY, Limits, Over};
use super::profile::{Profile, ProfileError, is_real_dir, is_system_tool};
use super::seat::Seat;

/// 상자의 프로세스를 모두 끝내는 데 쓰는 시간.
pub(super) const END_WAIT: Duration = Duration::from_secs(5);
/// 규칙이 걸리기를 기다리는 시간. 보통 몇 ms 안에 걸린다.
const READY_WAIT: Duration = Duration::from_secs(10);
/// 명령이 끝났는지 보는 간격.
const TICK: Duration = Duration::from_millis(4);

/// 상자에 넘길 수 있는 환경 변수.
const ENV: &[&str] = &[
    "LANG",
    "LC_ALL",
    "TZ",
    "TERM",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
];

/// 상자 안에서 처음 도는 글. 띄운 쪽이 상한을 걸고 지켜보기 시작한 뒤에만 명령으로 넘어간다.
const ENTER: &str = r#"read -r go && [ "$go" = go ] || exit 125; exec "$@" </dev/null"#;

#[derive(Debug)]
pub enum BoxError {
    Workspace,
    Cwd,
    Env(String),
    Profile(ProfileError),
    /// 규칙이 걸리지 않았다.
    NotStarted,
    /// 메모리와 프로세스 수의 상한을 걸 수 없다.
    NoLimits,
    /// 상한을 넘어 끝냈다.
    Over(Over),
    /// 지켜볼 수 없게 되어 끝냈다.
    Lost,
    /// 상자의 프로세스를 다 끝내지 못했다.
    Left,
    Io(io::Error),
}

impl BoxError {
    /// 셸과 로그에 적는 낱말. 경로는 싣지 않는다.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Workspace | Self::Cwd | Self::Env(_) | Self::Profile(_) => "bad_plan",
            Self::NotStarted => "box_not_started",
            Self::NoLimits => "no_limits",
            Self::Over(Over::Memory) => "over_memory",
            Self::Over(Over::Tasks) => "over_tasks",
            Self::Over(Over::Machine) => "machine_memory",
            Self::Lost => "box_lost",
            Self::Left => "box_left",
            Self::Io(_) => "box_io",
        }
    }
}

impl From<io::Error> for BoxError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 이 기기의 개발 도구. `/usr/bin` 의 `git`·`cc` 는 이것을 찾아 부르는 껍데기이고, 상자 안에서는 찾지 못한다.
#[derive(Debug, Clone)]
struct Developer {
    root: PathBuf,
    sdk: Option<PathBuf>,
}

impl Developer {
    /// 한 번만 찾는다. 없으면 상자에서 `git` 과 `cc` 가 돌지 않는다.
    fn here() -> Option<&'static Self> {
        static FOUND: OnceLock<Option<Developer>> = OnceLock::new();
        let ask = |program: &str, args: &[&str]| {
            let out = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let text = String::from_utf8(out.stdout).ok()?;
            std::fs::canonicalize(text.trim_end_matches('\n')).ok()
        };
        FOUND
            .get_or_init(|| {
                let root = ask("/usr/bin/xcode-select", &["-p"]).filter(|r| is_system_tool(r))?;
                let sdk = ask("/usr/bin/xcrun", &["--sdk", "macosx", "--show-sdk-path"])
                    .filter(|s| s.starts_with(&root));
                Some(Self { root, sdk })
            })
            .as_ref()
    }

    fn bins(&self) -> Vec<PathBuf> {
        ["Toolchains/XcodeDefault.xctoolchain/usr/bin", "usr/bin"]
            .iter()
            .map(|d| self.root.join(d))
            .filter(|d| d.is_dir())
            .collect()
    }
}

/// 도우미가 뜰 때 정해지는 것. 셸은 이 값을 바꾸지 못한다.
#[derive(Debug, Clone)]
pub struct Plan {
    workspace: PathBuf,
    home: PathBuf,
    read_only: bool,
    /// 도구 폴더. 개발 도구가 끝에 붙는다.
    tools: Vec<PathBuf>,
    path: std::ffi::OsString,
    env: Vec<(String, String)>,
    pub limits: Limits,
    /// 상자의 폴더들을 두는 곳.
    pub(super) under: PathBuf,
}

impl Plan {
    /// `home` 은 이 사용자의 실제 홈이다.
    pub fn new(
        workspace: &Path,
        home: &Path,
        read_only: bool,
        tools: &[PathBuf],
        env: &[(String, String)],
    ) -> Result<Self, BoxError> {
        for (k, v) in env {
            if !ENV.contains(&k.as_str()) || v.contains('\0') {
                return Err(BoxError::Env(k.clone()));
            }
        }
        let mut env = env.to_vec();
        let (mut tools, mut dirs) = (tools.to_vec(), tools.to_vec());
        if let Some(d) = Developer::here() {
            dirs.extend(d.bins());
            if !tools.contains(&d.root) {
                tools.push(d.root.clone());
            }
            if let Some(sdk) = d.sdk.as_ref().and_then(|s| s.to_str()) {
                env.push(("SDKROOT".into(), sdk.into()));
            }
        }
        dirs.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
        let plan = Self {
            workspace: workspace.to_path_buf(),
            home: std::fs::canonicalize(home).map_err(|_| BoxError::Workspace)?,
            read_only,
            tools,
            path: std::env::join_paths(dirs).map_err(|_| BoxError::Workspace)?,
            env,
            limits: Limits::here().ok_or(BoxError::NoLimits)?,
            under: std::fs::canonicalize(std::env::temp_dir())?,
        };
        // 값이 맞는지 미리 본다.
        plan.profile(&Seat::new(&plan.under)?)?;
        Ok(plan)
    }

    fn profile(&self, seat: &Seat) -> Result<String, BoxError> {
        Profile {
            workspace: &self.workspace,
            scratch: &seat.scratch,
            home: &self.home,
            read_only: self.read_only,
            tools: &self.tools,
            mark: seat.mark(),
        }
        .text()
        .map_err(BoxError::Profile)
    }

    /// 명령이 시작할 폴더. 작업 폴더 안이어야 한다.
    fn check_cwd(&self, cwd: &Path) -> Result<(), BoxError> {
        let plain = cwd
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir));
        if plain && cwd.starts_with(&self.workspace) && is_real_dir(cwd) {
            Ok(())
        } else {
            Err(BoxError::Cwd)
        }
    }
}

#[derive(Default)]
struct Shared {
    /// 밖에서 끝내라고 했다.
    stop: AtomicBool,
    why: OnceLock<BoxError>,
}

/// 도는 상자. 떨어지면 끝낸다.
pub struct Running {
    pub child: Child,
    shared: Arc<Shared>,
    watcher: Option<JoinHandle<()>>,
}

/// 상자를 띄운다. 표준 출력과 오류는 관으로 받는다.
pub fn start(plan: &Plan, cwd: &Path, command: &str) -> Result<Running, BoxError> {
    plan.check_cwd(cwd)?;
    let seat = Seat::new(&plan.under)?;
    let rules = plan.profile(&seat)?;
    let procs = plan.limits.user_procs().ok_or(BoxError::NoLimits)?;
    let bash = ["/bin/bash", "--noprofile", "--norc", "-c"];
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args(["-p", &rules])
        .args(bash)
        .args([ENTER, "box"])
        .args(bash)
        .arg(command)
        .env_clear()
        .envs(plan.env.iter().map(|(k, v)| (k, v)))
        .env("PATH", &plan.path)
        .env("HOME", seat.scratch.join("home"))
        .env("TMPDIR", &seat.scratch)
        .envs([("USER", "box"), ("LOGNAME", "box"), ("SHELL", "/bin/bash")])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let others = open_fds()?;
    // SAFETY: 자식에서 async-signal-safe 한 부름만 한다.
    unsafe {
        cmd.pre_exec(move || {
            // 상자로 가는 것은 표준 셋뿐이다. 그사이 닫힌 번호의 오류는 괜찮다.
            for fd in &others {
                libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            // 띄운 쪽의 터미널을 놓는다.
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            for (what, n) in [(libc::RLIMIT_CORE, 0), (libc::RLIMIT_NPROC, procs)] {
                let limit = libc::rlimit {
                    rlim_cur: n,
                    rlim_max: n,
                };
                if libc::setrlimit(what, &limit) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let mut gate = child.stdin.take();
    let pid = child.id() as i32;
    // 규칙이 걸렸는지 커널에 묻는다. 걸리기 전에는 명령을 시작하지 않는다.
    let end = Instant::now() + READY_WAIT;
    while !seat.mark().has(pid) {
        if exited(pid) || Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(BoxError::NotStarted);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut r = Running {
        child,
        shared: Arc::default(),
        watcher: None,
    };
    let (shared, limits) = (r.shared.clone(), plan.limits);
    // 실패하면 `r` 이 떨어지며 끝낸다.
    r.watcher = Some(
        std::thread::Builder::new()
            .name("box-watch".into())
            .spawn(move || watch(pid, seat, limits, &shared))?,
    );
    if let Some(g) = &mut gate
        && g.write_all(b"go\n").is_err()
    {
        r.kill();
    }
    Ok(r)
}

/// 명령이 끝나거나, 상한을 넘거나, 끝내라고 할 때까지 본다. 그 뒤 상자에 남은 것을 모두 끝내고 폴더를 지운다.
fn watch(pid: i32, seat: Seat, limits: Limits, shared: &Shared) {
    let mut next = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) && !exited(pid) {
        if Instant::now() >= next {
            let why = match limits.over(seat.mark()) {
                Ok(None) => None,
                Ok(Some(o)) => Some(BoxError::Over(o)),
                Err(_) => Some(BoxError::Lost),
            };
            if let Some(why) = why {
                let _ = shared.why.set(why);
                break;
            }
            next = Instant::now() + EVERY;
        }
        std::thread::sleep(TICK);
    }
    if !seat.mark().end(END_WAIT) {
        let _ = shared.why.set(BoxError::Left);
    }
}

/// 자식이 끝났는가. 거두지는 않으므로 번호가 다시 쓰이지 않는다.
fn exited(pid: i32) -> bool {
    // SAFETY: 0 으로 채운 지역 구조체에 커널이 채운다.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, how) != 0 || info.si_pid != 0
    }
}

/// 이 프로세스에 열려 있는 번호 가운데 표준 셋을 뺀 것.
fn open_fds() -> io::Result<Vec<i32>> {
    let mut all = Vec::new();
    for e in std::fs::read_dir("/dev/fd")? {
        if let Some(n) = e?.file_name().to_str().and_then(|n| n.parse().ok()) {
            all.push(n);
        }
    }
    all.retain(|n| *n > 2);
    Ok(all)
}

impl Running {
    /// 맥에서는 이름의 규칙이 하위 저장소까지 막으므로 늘 다 묶은 것이다.
    pub fn partial(&self) -> bool {
        false
    }

    /// 지켜보는 쪽이 끝내기로 한 까닭.
    pub fn over(&self) -> Option<&BoxError> {
        self.shared.why.get()
    }

    /// 상자를 끝내게 한다. 기다리지 않는다.
    pub fn kill(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }

    /// 끝난 코드. 상자가 남긴 프로세스와 폴더를 치운 뒤 돌아온다. 상한을 넘었으면 [`BoxError::Over`].
    pub fn wait(mut self) -> Result<i32, BoxError> {
        self.settle();
        let status = self.child.wait()?;
        if let Some(why) = Arc::get_mut(&mut self.shared).and_then(|s| s.why.take()) {
            return Err(why);
        }
        Ok(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(libc::SIGKILL)))
    }

    /// 지켜보는 쪽이 끝나기를 기다린다. 그것이 없거나 도중에 죽었으면 여기서 끝낸다.
    fn settle(&mut self) {
        let ok = self.watcher.take().map(JoinHandle::join);
        if !matches!(ok, Some(Ok(()))) {
            let _ = self.shared.why.set(BoxError::Lost);
        }
        // 이미 끝났으면 아무 일도 없다.
        let _ = self.child.kill();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.watcher.is_some() {
            self.kill();
            self.settle();
        }
        let _ = self.child.wait();
    }
}
