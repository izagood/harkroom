//! 상자 하나를 띄우고 끝까지 기다린다.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::filter;
use super::guard::{self, Guard, GuardError, Pin};
use super::place::Place;
use super::plan::{HOME, Plan, PlanError};

/// `bwrap` 을 찾는 자리. `PATH` 는 보지 않는다 — 턴이 바꿀 수 있는 값이다.
const BWRAP: &[&str] = &["/usr/bin/bwrap", "/usr/local/bin/bwrap", "/bin/bwrap"];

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

/// 관리자(root)만 바꿀 수 있는 `bwrap`.
pub fn find_bwrap() -> Option<PathBuf> {
    BWRAP.iter().map(PathBuf::from).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| {
            m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
        })
    })
}

/// 내용을 담은 이름 없는 파일. 자식이 처음부터 읽게 되감아 둔다.
fn sealed(content: &[u8]) -> io::Result<OwnedFd> {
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
}

/// 상자에서 돌 것.
pub enum What<'a> {
    Shell(&'a str),
    /// 셸을 거치지 않는 정해진 명령(하크룸이 스스로 띄우는 상자).
    Fixed(&'a [&'a str]),
}

/// 상자의 준비가 끝나기를 기다려 알리고, 띄운 쪽의 답을 받은 뒤에만 물려받은 fd 를 닫고 명령으로 넘어간다.
/// 답 없이 끊기거나 준비가 끝나지 않으면 끝낸다. 첫 인자는 띄운 쪽과 말하는 번호, 둘째는 그 밖에 닫을 번호들이다.
///
/// 준비가 끝난 것은 1번의 거르개로 안다. 10ms 씩 쉬며 [`READY_WAIT`] 보다 짧게 본다.
const ENTER: &str = r#"for ((i = 0; ; i++)); do
while read -r k v; do [ "$k" = Seccomp: ] && break; done </proc/1/status
[ "$v" = 2 ] && break
[ "$i" -lt 800 ] || exit 125
read -r -t 0.01 -u "$1" go; [ $? -gt 128 ] || exit 125
done
printf '\n' >&"$1" && read -r -u "$1" go && [ "$go" = go ] || exit 125
for f in $1 $2; do eval "exec $f<&-"; done; shift 2; exec "$@""#;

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
    if place.workspace() != plan.workspace {
        return Err(PlanError::Workspace.into());
    }
    begin(plan, cwd, what, Some((place, release)))
}

/// `keep` 이 없으면 읽기 전용 상자만 띄운다.
fn begin(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    keep: Option<(&Arc<Place>, &[String])>,
) -> Result<Running, BoxError> {
    plan.check_cwd(cwd)?;
    let bwrap = find_bwrap().ok_or(BoxError::NoBwrap)?;
    let seccomp = sealed(&filter::program().ok_or(BoxError::NoFilter)?)?;
    let (guard, pins, hidden) = if plan.read_only {
        (None, Vec::new(), Vec::new())
    } else {
        let (place, release) = keep.ok_or(PlanError::Workspace)?;
        let (g, p, h) = guard::prepare(place, release)?;
        (Some(g), p, h)
    };
    let started = launch(plan, cwd, what, &bwrap, seccomp, &pins, &hidden);
    match started {
        Ok((child, status, gate)) => {
            let mut r = Running {
                child,
                status,
                said: Vec::new(),
                guard,
            };
            if !let_in(gate) {
                // 까닭은 `wait` 이 가린다.
                r.kill();
            }
            Ok(r)
        }
        Err(e) => {
            if let Some(g) = guard {
                let _ = g.finish();
            }
            Err(e.into())
        }
    }
}

/// 상자 안이 준비됐다고 알리면 명령을 시작하게 한다. 알리지 않고 끝났거나 너무 늦으면 `false`.
///
/// 이 순서라야 [`Plan::base_args`] 의 `--die-with-parent` 가 안팎에 모두 걸린 뒤에 명령이 돈다.
fn let_in(mut gate: UnixStream) -> bool {
    let mut b = [0u8; 1];
    gate.set_read_timeout(Some(READY_WAIT)).is_ok()
        && gate.read_exact(&mut b).is_ok()
        && gate.write_all(b"go\n").is_ok()
}

fn launch(
    plan: &Plan,
    cwd: &Path,
    what: What<'_>,
    bwrap: &Path,
    seccomp: OwnedFd,
    pins: &[Pin],
    hidden: &[String],
) -> io::Result<(Child, File, UnixStream)> {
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
    let mut keep: Vec<OwnedFd> = Vec::new();
    for (dest, content) in &data {
        let fd = sealed(content.as_bytes())?;
        add(&[&"--ro-bind-data", &fd.as_raw_fd().to_string(), dest]);
        keep.push(fd);
    }
    let mut to_close = Vec::new();
    for p in pins {
        let n = p.source.as_raw_fd();
        to_close.push(n.to_string());
        let flag = if p.read_only { "--ro-bind" } else { "--bind" };
        add(&[&flag, &format!("/proc/self/fd/{n}"), &p.dest]);
    }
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

    let mut cmd = Command::new(bwrap);
    cmd.arg("--args").arg(packed.as_raw_fd().to_string());
    cmd.args([
        "--",
        "/bin/bash",
        "--noprofile",
        "--norc",
        "-c",
        ENTER,
        "box",
    ]);
    cmd.arg(inside.as_raw_fd().to_string());
    cmd.arg(to_close.join(" "));
    match what {
        What::Shell(c) => {
            cmd.args(["/bin/bash", "--noprofile", "--norc", "-c", c]);
        }
        What::Fixed(argv) => {
            cmd.args(argv);
        }
    }
    cmd.env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let pass: Vec<RawFd> = keep
        .iter()
        .chain(pins.iter().map(|p| &p.source))
        .chain([&seccomp, &status_w, &packed, &inside])
        .map(AsRawFd::as_raw_fd)
        .collect();
    // SAFETY: 자식에서 async-signal-safe 한 부름만 한다. fd 들은 spawn 이 돌아올 때까지 살아 있다.
    unsafe {
        cmd.pre_exec(move || {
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
    Ok((child, File::from(OwnedFd::from(status_r)), gate))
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
    let mine = std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        // 이름에 괄호와 빈칸이 들 수 있어 마지막 `)` 뒤에서 센다: 상태, 부모.
        s.rsplit(')')
            .next()
            .and_then(|t| t.split_whitespace().nth(1))
            == Some(&*parent.to_string())
    });
    if mine {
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

    /// 상자를 죽인다. 거두기([`Running::wait`]) 전에만 부른다.
    ///
    /// 막 뜨는 `bwrap` 은 자신만 죽이면 안쪽 프로세스가 살아남을 수 있다. 안쪽의 번호를 받아 함께 죽인다.
    pub fn kill(&mut self) {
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
        if let Some(inner) = serde_json::from_slice::<serde_json::Value>(first)
            .ok()
            .and_then(|v| v["child-pid"].as_i64())
        {
            kill_child_of(self.child.id(), inner as libc::pid_t);
        }
        let _ = self.child.kill();
    }

    /// 끝난 코드. 상자를 정리한 뒤 돌아온다. 명령이 시작도 못 했으면 [`BoxError::NotStarted`].
    pub fn wait(mut self) -> Result<i32, BoxError> {
        let waited = self.child.wait();
        // 쓰는 쪽은 `bwrap` 뿐이라 끝난 뒤에는 바로 끝까지 읽힌다.
        let _ = self.status.read_to_end(&mut self.said);
        let text = String::from_utf8_lossy(&self.said).into_owned();
        if let Some(g) = self.guard.take() {
            g.finish()?;
        }
        let status = waited?;
        if !text.contains("\"child-pid\"") {
            return Err(BoxError::NotStarted);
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

/// 이 기기에서 상자가 실제로 뜨는가. `bwrap` 이 있어도 배포판 설정이 막으면 안 뜬다.
pub fn probe() -> Result<(), BoxError> {
    let mut raw = [0u8; 8];
    harkroom_os::rand::fill(&mut raw)?;
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::fs::canonicalize(std::env::temp_dir())?.join(format!("box-probe-{name}"));
    std::fs::create_dir(&dir)?;
    let run = || {
        // 도구를 열지 않으므로 홈은 이 폴더를 품지 않는 아무 곳이면 된다.
        let plan = Plan::new(&dir, Path::new("/usr"), true, &[], &[])?;
        let mut r = begin(&plan, &dir, What::Fixed(&["/bin/true"]), None)?;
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
