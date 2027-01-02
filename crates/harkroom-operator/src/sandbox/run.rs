//! 상자 하나를 띄우고 끝까지 기다린다.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::filter;
use super::gate::{self, Gate};
use super::guard::{self, Guard, GuardError, Pin};
use super::inlet;
use super::limits::{self, Meter, Over};
use super::place::Place;
use super::plan::{HOME, Plan, PlanError};

/// 죽일 때 `bwrap` 이 안쪽의 번호를 말하기를 기다리는 시간. 보통 몇 ms 안에 온다.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// 상자 안이 준비됐다고 알리기를 기다리는 시간. 보통 몇 ms 안에 온다.
const READY_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum BoxError {
    /// `bwrap` 이 없거나 관리자 것이 아니다.
    NoBwrap,
    /// 이 CPU 의 거르개가 없다.
    NoFilter,
    Plan(PlanError),
    /// 보호 이름이 링크나 특수 파일이다.
    Unpinnable(String),
    /// `bwrap` 이 명령을 시작하지 못했다.
    NotStarted,
    /// 이 기기에서 메모리와 작업 수의 상한을 걸 수 없다.
    NoLimits,
    /// 상자 안에 문지기의 자리를 열지 못했다.
    NoGate,
    /// 상한을 넘어 끝냈다.
    Over(Over),
    Io(io::Error),
}

impl BoxError {
    /// 셸과 로그에 적는 낱말. 경로는 싣지 않는다.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoBwrap => "no_bwrap",
            Self::NoFilter => "unsupported_cpu",
            Self::Plan(_) => "bad_plan",
            Self::Unpinnable(_) => "protected_name_not_plain",
            Self::NotStarted => "box_not_started",
            Self::NoLimits => "no_limits",
            Self::NoGate => "no_gate",
            Self::Over(Over::Memory) => "over_memory",
            Self::Over(Over::Tasks) => "over_tasks",
            Self::Over(Over::Machine) => "machine_memory",
            Self::Over(Over::Sent) => "over_sent",
            Self::Io(_) => "box_io",
        }
    }
}

impl From<io::Error> for BoxError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<PlanError> for BoxError {
    fn from(e: PlanError) -> Self {
        Self::Plan(e)
    }
}
impl From<GuardError> for BoxError {
    fn from(e: GuardError) -> Self {
        match e {
            GuardError::Unpinnable(n) => Self::Unpinnable(n),
            GuardError::Io(e) => Self::Io(e),
        }
    }
}

/// 내용을 담은 이름 없는 파일. 자식이 처음부터 읽게 되감아 둔다.
pub(super) fn sealed(content: &[u8]) -> io::Result<OwnedFd> {
    let name = CString::new("box").expect("NUL 없음");
    // SAFETY: NUL 로 끝나는 이름이다.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 받은 fd 이고 다른 주인이 없다.
    let mut f = unsafe { File::from_raw_fd(fd) };
    f.write_all(content)?;
    f.rewind()?;
    Ok(f.into())
}

/// 도는 상자.
pub struct Running {
    pub child: Child,
    status: File,
    /// `status` 에서 이미 읽은 것.
    said: Vec<u8>,
    guard: Option<Guard>,
    meter: Option<Meter>,
    gate: Option<Gate>,
    /// 놓으면 [`LAUNCH`] 의 지킴이가 끝나고 scope 가 사라진다.
    hold: Option<io::PipeWriter>,
}

/// scope 안에서 `bwrap` 으로 넘어간다. 앞의 세 번호는 이 글, 인자 목록, 지킴이가 기다릴 관이다.
///
/// 명령과 경로는 인자 목록 파일로만 받는다 — `systemd-run` 의 명령줄에 두면 기기의 로그에 남거나 `$` 가 풀릴 수 있다.
///
/// 지킴이(괄호 안)가 하는 일은 둘이다.
/// - 상자가 끝난 뒤에도 사건 수를 읽을 수 있게 scope 를 붙들어 둔다. 메모리가 모자라면 상자 쪽이 먼저 죽게 점수를 올린다.
///   메모리가 넘치면 systemd 도 scope 에 종료 신호를 보내므로 그 신호는 무시한다.
/// - 띄운 쪽이 관을 놓거나 죽으면 scope 에 남은 것을 모두 끝낸다. 막 뜨던 `bwrap` 은 띄운 쪽이 죽어도 혼자 남을 수 있다.
///   `cgroup.kill` 이 없는 커널(5.14 전)에서는 지킴이만 남을 때까지 하나씩 죽인다. 번호 목록은 죽이기 전에 한 번에
///   다 읽는다.
pub(super) const LAUNCH: &str = r#"mapfile -d '' -t -u ARGS argv
( trap '' TERM HUP; for f in /proc/$BASHPID/fd/*; do f=${f##*/}; [ "$f" = HOLD ] || eval "exec $f>&-"; done; read -r -u HOLD
read -r c </proc/self/cgroup; c=/sys/fs/cgroup/${c#0::/}
case $c in */SLICE/*.scope) echo 1 >"$c/cgroup.kill"
for ((i = 0; i < 100; i++)); do left= ps=(); mapfile -t ps <"$c/cgroup.procs"; for p in "${ps[@]}"; do [ "$p" = "$BASHPID" ] || { kill -9 "$p"; left=1; }; done; [ "$left" ] || break; done;; esac ) &
echo 500 2>/dev/null >/proc/self/oom_score_adj
exec SELF<&- ARGS<&- HOLD<&-
exec -c "${argv[@]}"
"#;

/// 상자에서 돌 것.
pub enum What<'a> {
    Shell(&'a str),
    /// 셸을 거치지 않는 정해진 명령(하크룸이 스스로 띄우는 상자).
    Fixed(&'a [&'a str]),
}

/// 상자의 준비가 끝나기를 기다려 알리고, 띄운 쪽의 답을 받은 뒤에만 물려받은 fd 를 닫고 명령으로 넘어간다.
/// 답 없이 끊기거나 준비가 끝나지 않으면 끝낸다. 첫 인자는 띄운 쪽과 말하는 번호, 둘째는 묶음 목록(번호와 자리가 번갈아 든다)의 번호다.
///
/// 묶음마다 그 자리의 것이 띄운 쪽이 연 것과 같은지 보고, 하나라도 다르면 시작하지 않는다.
///
/// 준비가 끝난 것은 1번의 거르개 수가 이 글의 것과 같아진 것으로 안다 — 이 글은 거르개가 모두 걸린 뒤에 돌고, 물려받은 거르개가
/// 있으면 둘 다에 더해진다. 수를 알려 주지 않는 커널(5.9 전)에서는 시작하지 않는다. 10ms 씩 쉬며 [`READY_WAIT`] 보다 짧게 본다.
pub(super) const ENTER: &str = r#"mapfile -d '' -t -u "$2" pins || exit 125
fds=("$1" "$2")
for ((i = 0; i < ${#pins[@]}; i += 2)); do
[ "/proc/self/fd/${pins[i]}" -ef "${pins[i + 1]}" ] || exit 125
fds+=("${pins[i]}")
done
n=; while read -r k v; do [ "$k" = Seccomp_filters: ] && n=$v; done </proc/self/status
[ "${n:-0}" -gt 0 ] || exit 125
for ((i = 0; ; i++)); do
while read -r k v; do [ "$k" = Seccomp_filters: ] && break; done </proc/1/status
[ "$v" = "$n" ] && break
[ "$i" -lt 800 ] || exit 125
read -r -t 0.01 -u "$1" go; [ $? -gt 128 ] || exit 125
done
printf '\n' >&"$1" && read -r -u "$1" go && [ "$go" = go ] || exit 125
for f in "${fds[@]}"; do eval "exec $f<&-"; done; shift 2; exec "$@""#;

/// 상자를 띄운다. 표준 출력과 오류는 관으로 받는다.
///
/// **부른 스레드가 끝나면 상자도 죽는다**(`--die-with-parent` 는 띄운 스레드를 본다). 같은 스레드에서 [`Running::wait`] 까지 부른다.
pub fn start(
    plan: &Plan,
    place: &Arc<Place>,
    cwd: &Path,
    what: What<'_>,
    release: &[String],
) -> Result<Running, BoxError> {
    start_with(plan, place, cwd, what, release, Vec::new())
}

/// [`start`] 에 읽기로만 보일 것을 더한다.
pub(super) fn start_with(
    plan: &Plan,
    place: &Arc<Place>,
    cwd: &Path,
    what: What<'_>,
    release: &[String],
    more: Vec<Pin>,
) -> Result<Running, BoxError> {
    if more.iter().any(|p| !p.read_only) || place.workspace() != plan.workspace {
        return Err(PlanError::Workspace.into());
    }
    begin(plan, cwd, what, Some((place, release)), more, None)
}

/// 읽기 전용 상자를 띄운다. `binds` 는 미리 연 폴더들이고 `stdin` 은 명령이 읽을 것이다.
pub(super) fn start_reading(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    binds: Vec<Pin>,
    stdin: &[u8],
) -> Result<Running, BoxError> {
    if !plan.read_only || binds.iter().any(|b| !b.read_only) {
        return Err(PlanError::Workspace.into());
    }
    start_fixed(plan, cwd, what, binds, stdin)
}

/// 하크룸이 스스로 띄우는 상자. 쓸 수 있는 곳은 `binds` 가 정한다.
pub(super) fn start_fixed(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    binds: Vec<Pin>,
    stdin: &[u8],
) -> Result<Running, BoxError> {
    if !plan.read_only {
        return Err(PlanError::Workspace.into());
    }
    begin(plan, cwd, what, None, binds, Some(sealed(stdin)?))
}

/// `keep` 이 없으면 하크룸이 스스로 띄우는 상자만 띄운다.
fn begin(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    keep: Option<(&Arc<Place>, &[String])>,
    binds: Vec<Pin>,
    stdin: Option<OwnedFd>,
) -> Result<Running, BoxError> {
    plan.check_cwd(cwd)?;
    let bwrap = limits::find_tool("bwrap").ok_or(BoxError::NoBwrap)?;
    let seccomp = sealed(&filter::program().ok_or(BoxError::NoFilter)?)?;
    let (guard, pins, hidden) = if plan.read_only {
        (None, binds, Vec::new())
    } else {
        let (place, release) = keep.ok_or(PlanError::Workspace)?;
        let (g, mut p, h) = guard::prepare(place, release)?;
        p.extend(binds);
        (Some(g), p, h)
    };
    // 하크룸이 스스로 띄우는 명령에는 네트워크를 열지 않는다.
    let net = plan.net.as_ref().filter(|_| matches!(what, What::Shell(_)));
    let started = launch(plan, cwd, what, &bwrap, seccomp, &pins, &hidden, stdin);
    match started {
        Ok(Started {
            child,
            status,
            mut gate,
            hold,
        }) => {
            let mut r = Running {
                child,
                status,
                said: Vec::new(),
                guard,
                meter: None,
                gate: None,
                hold: Some(hold),
            };
            if !is_ready(&mut gate) {
                // 까닭은 `wait` 이 가린다.
                r.kill();
                return Ok(r);
            }
            // 명령을 시작하기 전에 본다.
            r.meter = plan.limits.check(r.child.id());
            if r.meter.is_none() {
                r.kill();
                let _ = r.wait();
                return Err(BoxError::NoLimits);
            }
            if let Some(turn) = net {
                match r.open_inside() {
                    Ok(l) => r.gate = Some(Gate::open(l, turn.clone())),
                    Err(_) => {
                        r.kill();
                        let _ = r.wait();
                        return Err(BoxError::NoGate);
                    }
                }
            }
            if gate.write_all(b"go\n").is_err() {
                r.kill();
            }
            Ok(r)
        }
        Err(e) => {
            if let Some(g) = guard {
                let _ = g.finish();
            }
            Err(e)
        }
    }
}

/// 상자 안이 준비됐다고 알리기를 기다린다. 알리지 않고 끝났거나 너무 늦으면 `false`.
///
/// 이 뒤에 명령을 시작하게 해야 [`Plan::base_args`] 의 `--die-with-parent` 가 안팎에 모두 걸린 뒤에 명령이 돈다.
fn is_ready(gate: &mut UnixStream) -> bool {
    let mut b = [0u8; 1];
    gate.set_read_timeout(Some(READY_WAIT)).is_ok() && gate.read_exact(&mut b).is_ok()
}

struct Started {
    child: Child,
    status: File,
    gate: UnixStream,
    hold: io::PipeWriter,
}

#[allow(clippy::too_many_arguments)]
fn launch(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    bwrap: &Path,
    seccomp: OwnedFd,
    pins: &[Pin],
    hidden: &[String],
    stdin: Option<OwnedFd>,
) -> Result<Started, BoxError> {
    let mut args = plan.base_args(cwd);
    let mut add = |items: &[&dyn AsRef<OsStr>]| {
        args.extend(items.iter().map(|i| i.as_ref().to_owned()));
    };
    // 상자에 넣는 작은 파일들. 이 기기의 사용자 이름과 호스트 이름은 넣지 않는다.
    // SAFETY: 실패가 없는 부름이다.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let ignore: String = hidden.iter().map(|n| format!("/{n}\n")).collect();
    let data = [
        (
            "/etc/passwd",
            format!("box:x:{uid}:{gid}::{HOME}:/bin/bash\n"),
        ),
        ("/etc/group", format!("box:x:{gid}:\n")),
        ("/etc/hosts", "127.0.0.1 localhost\n::1 localhost\n".into()),
        (
            "/etc/nsswitch.conf",
            "passwd: files\ngroup: files\nhosts: files\n".into(),
        ),
        // 막느라 만든 빈 파일이 `git add -A` 에 들지 않게 한다.
        ("/etc/box-gitignore", ignore),
        (
            "/etc/gitconfig",
            "[core]\n\texcludesFile = /etc/box-gitignore\n".into(),
        ),
    ];
    if plan.net.is_some() && matches!(what, What::Shell(_)) {
        for (k, v) in gate::env() {
            add(&[&"--setenv", &k, &v]);
        }
    }
    let mut keep: Vec<OwnedFd> = Vec::new();
    for (dest, content) in &data {
        let fd = sealed(content.as_bytes())?;
        add(&[&"--ro-bind-data", &fd.as_raw_fd().to_string(), dest]);
        keep.push(fd);
    }
    let mut binds = Vec::new();
    for p in pins {
        let n = p.source.as_raw_fd();
        binds.extend_from_slice(format!("{n}\0").as_bytes());
        binds.extend_from_slice(p.dest.as_os_str().as_bytes());
        binds.push(0);
        let flag = if p.read_only { "--ro-bind" } else { "--bind" };
        add(&[&flag, &format!("/proc/self/fd/{n}"), &p.dest]);
    }
    let binds = sealed(&binds)?;
    add(&[&"--remount-ro", &"/"]);
    let (status_r, status_w) = io::pipe()?;
    let status_w: OwnedFd = status_w.into();
    let (gate, inside) = UnixStream::pair()?;
    let inside: OwnedFd = inside.into();
    add(&[&"--seccomp", &seccomp.as_raw_fd().to_string()]);
    add(&[&"--json-status-fd", &status_w.as_raw_fd().to_string()]);
    // 인자는 fd 로 넘긴다 — 명령줄로 주면 상자 안에서 이 기기의 경로가 보인다.
    let mut packed = Vec::new();
    for a in &args {
        packed.extend_from_slice(a.as_bytes());
        packed.push(0);
    }
    let packed = sealed(&packed)?;

    let packed_no = packed.as_raw_fd().to_string();
    let inside_no = inside.as_raw_fd().to_string();
    let binds_no = binds.as_raw_fd().to_string();
    let bash = ["/bin/bash", "--noprofile", "--norc", "-c"];
    let mut argv: Vec<&[u8]> = vec![bwrap.as_os_str().as_bytes()];
    argv.extend(["--args", &packed_no, "--"].map(str::as_bytes));
    argv.extend(bash.map(str::as_bytes));
    argv.extend([ENTER, "box", &inside_no, &binds_no].map(str::as_bytes));
    match what {
        What::Shell(c) => {
            argv.extend(bash.map(str::as_bytes));
            argv.push(c.as_bytes());
        }
        What::Fixed(items) => argv.extend(items.iter().map(|i| i.as_bytes())),
    }
    let mut list = Vec::new();
    for a in argv {
        // 목록은 NUL 로 나눈다. 명령에 들어 있으면 인자가 늘어난다.
        if a.contains(&0) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        list.extend_from_slice(a);
        list.push(0);
    }
    let list = sealed(&list)?;
    let (held, hold) = io::pipe()?;
    let held: OwnedFd = held.into();
    // 글 안에 제 번호가 들어가므로 빈 파일을 먼저 만든다.
    let script = File::from(sealed(b"")?);
    let text = LAUNCH
        .replace("ARGS", &list.as_raw_fd().to_string())
        .replace("HOLD", &held.as_raw_fd().to_string())
        .replace("SLICE", limits::SLICE)
        .replace("SELF", &script.as_raw_fd().to_string());
    (&script).write_all(text.as_bytes())?;
    (&script).rewind()?;
    let script: OwnedFd = script.into();

    let mut cmd = limits::user_systemd("systemd-run").ok_or(BoxError::NoLimits)?;
    cmd.args(plan.limits.scope_args());
    cmd.args(["/bin/bash", "--noprofile", "--norc"]);
    cmd.arg(format!("/proc/self/fd/{}", script.as_raw_fd()));
    cmd.stdin(stdin.map_or_else(Stdio::null, Stdio::from))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let pass: Vec<RawFd> = keep
        .iter()
        .chain(pins.iter().map(|p| &p.source))
        .chain([
            &seccomp, &status_w, &packed, &inside, &binds, &list, &held, &script,
        ])
        .map(AsRawFd::as_raw_fd)
        .collect();
    let others = open_fds()?;
    // SAFETY: 자식에서 async-signal-safe 한 부름만 한다. fd 들은 spawn 이 돌아올 때까지 살아 있다.
    unsafe {
        cmd.pre_exec(move || {
            // 상자로 가는 것은 표준 셋과 `pass` 뿐이다. 그사이 닫힌 번호의 오류는 괜찮다.
            for fd in &others {
                libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            for fd in &pass {
                if libc::fcntl(*fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    Ok(Started {
        child,
        status: File::from(OwnedFd::from(status_r)),
        gate,
        hold,
    })
}

/// 이 프로세스에 열려 있는 번호 가운데 표준 셋을 뺀 것.
fn open_fds() -> io::Result<Vec<RawFd>> {
    let mut all = Vec::new();
    for e in std::fs::read_dir("/proc/self/fd")? {
        if let Some(n) = e?.file_name().to_str().and_then(|n| n.parse().ok()) {
            all.push(n);
        }
    }
    all.retain(|n| *n > 2);
    Ok(all)
}

fn is_child_of(parent: u32, pid: libc::pid_t) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        // 이름에 괄호와 빈칸이 들 수 있어 마지막 `)` 뒤에서 센다: 상태, 부모.
        s.rsplit(')')
            .next()
            .and_then(|t| t.split_whitespace().nth(1))
            == Some(&*parent.to_string())
    })
}

/// `pid` 가 아직 `parent` 의 자식이면 죽인다. 번호가 다시 쓰였어도 남의 프로세스는 건드리지 않는다.
fn kill_child_of(parent: u32, pid: libc::pid_t) {
    // SAFETY: 숫자 인자뿐이다.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return;
    }
    // SAFETY: 방금 받은 fd 이고 다른 주인이 없다.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
    if is_child_of(parent, pid) {
        // SAFETY: 살아 있는 fd 이고, 세 번째 인자는 비울 수 있다.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
    }
}

impl Running {
    /// 하위 저장소 가운데 묶지 못한 것이 있는가.
    pub fn partial(&self) -> bool {
        self.guard.as_ref().is_some_and(|g| g.partial)
    }

    /// 상한을 넘었으면 그 까닭.
    pub fn over(&self) -> Option<Over> {
        let sent = self.gate.as_ref().is_some_and(Gate::over);
        let sent = sent.then_some(Over::Sent);
        sent.or_else(|| self.meter.as_ref().and_then(Meter::over))
    }

    /// 상자를 죽인다. 거두기([`Running::wait`]) 전에만 부른다.
    ///
    /// 막 뜨는 `bwrap` 은 자신만 죽이면 안쪽 프로세스가 살아남을 수 있다. 안쪽의 번호를 받아 함께 죽인다.
    pub fn kill(&mut self) {
        if let Some(inner) = self.inner() {
            kill_child_of(self.child.id(), inner);
        }
        let _ = self.child.kill();
    }

    /// 상자의 네트워크 안에 문지기가 들을 자리를 연다. 명령을 시작하기 전에 부른다.
    fn open_inside(&mut self) -> io::Result<TcpListener> {
        let inner = self.inner().ok_or(io::ErrorKind::NotFound)?;
        let parent = self.child.id();
        inlet::listen(inner, gate::PORT, || is_child_of(parent, inner))
    }

    /// 상자의 첫 프로세스 번호. `bwrap` 이 말할 때까지 잠깐 기다린다.
    fn inner(&mut self) -> Option<libc::pid_t> {
        let end = Instant::now() + KILL_WAIT;
        while !self.said.contains(&b'\n') && Instant::now() < end {
            let mut p = libc::pollfd {
                fd: self.status.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: 살아 있는 지역 구조체 하나를 넘긴다.
            if unsafe { libc::poll(&mut p, 1, 50) } <= 0 {
                continue;
            }
            let mut buf = [0u8; 512];
            match self.status.read(&mut buf) {
                Ok(n) if n > 0 => self.said.extend_from_slice(&buf[..n]),
                // 안쪽을 만들지 못하고 끝났다.
                _ => break,
            }
        }
        let first = self.said.split(|b| *b == b'\n').next().unwrap_or_default();
        let v: serde_json::Value = serde_json::from_slice(first).ok()?;
        v["child-pid"].as_i64()?.try_into().ok()
    }

    /// 끝난 코드. 상자를 정리한 뒤 돌아온다. 명령이 시작도 못 했으면 [`BoxError::NotStarted`], 상한을 넘었으면 [`BoxError::Over`].
    pub fn wait(mut self) -> Result<i32, BoxError> {
        let waited = self.child.wait();
        // 쓰는 쪽은 `bwrap` 뿐이라 끝난 뒤에는 바로 끝까지 읽힌다.
        let _ = self.status.read_to_end(&mut self.said);
        let text = String::from_utf8_lossy(&self.said).into_owned();
        let over = self.over();
        drop((self.hold.take(), self.gate.take()));
        if let Some(g) = self.guard.take() {
            g.finish()?;
        }
        let status = waited?;
        if !text.contains("\"child-pid\"") {
            return Err(BoxError::NotStarted);
        }
        if let Some(over) = over {
            return Err(BoxError::Over(over));
        }
        use std::os::unix::process::ExitStatusExt;
        if !text.contains("\"exit-code\"") && status.code().is_some() {
            return Err(BoxError::NotStarted);
        }
        Ok(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(libc::SIGKILL)))
    }
}

/// 이 기기에서 상자가 상한을 걸고 실제로 뜨는가. `bwrap` 이 있어도 배포판 설정이 막으면 안 뜬다.
pub fn probe() -> Result<(), BoxError> {
    let mut raw = [0u8; 8];
    harkroom_os::rand::fill(&mut raw)?;
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::fs::canonicalize(std::env::temp_dir())?.join(format!("box-probe-{name}"));
    std::fs::create_dir(&dir)?;
    let run = || {
        // 도구를 열지 않으므로 홈은 이 폴더를 품지 않는 아무 곳이면 된다.
        let plan = Plan::new(&dir, Path::new("/usr"), true, &[], &[])?;
        if !plan.limits.set_all() {
            return Err(BoxError::NoLimits);
        }
        let mut r = begin(
            &plan,
            &dir,
            What::Fixed(&["/bin/true"]),
            None,
            Vec::new(),
            None,
        )?;
        drop((r.child.stdout.take(), r.child.stderr.take()));
        match r.wait()? {
            0 => Ok(()),
            _ => Err(BoxError::NotStarted),
        }
    };
    let out = run();
    let _ = std::fs::remove_dir(&dir);
    out
}

/// 대소문자만 다른 보호 이름을 옮긴다. 이번 턴에 새로 생긴 것(`known` 에 없는 것)만, 상자 안에서, 덮지 않고. 옮긴 이름을 돌려준다.
/// `stop` 이 서면 남은 것은 두고 돌아온다.
pub fn move_case_variants(
    plan: &Plan,
    place: &Arc<Place>,
    known: &std::collections::BTreeSet<String>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Vec<String>, BoxError> {
    if plan.read_only {
        return Ok(Vec::new());
    }
    let fresh: Vec<String> = guard::case_variants(&plan.workspace)?
        .difference(known)
        .cloned()
        .collect();
    let mut moved = Vec::new();
    for name in &fresh {
        let from = format!("./{name}");
        for n in 0..20 {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(moved);
            }
            let to = match n {
                0 => format!("./{name}.moved-by-harkroom"),
                n => format!("./{name}.moved-by-harkroom-{n}"),
            };
            let argv = ["/usr/bin/mv", "-nT", "--", from.as_str(), to.as_str()];
            let mut r = start(plan, place, &plan.workspace, What::Fixed(&argv), &fresh)?;
            drop((r.child.stdout.take(), r.child.stderr.take()));
            r.wait()?;
            if !guard::case_variants(&plan.workspace)?.contains(name) {
                moved.push(name.clone());
                break;
            }
        }
    }
    Ok(moved)
}
