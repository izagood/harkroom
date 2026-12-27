//! PTY 실행의 **프로세스 절반**(S3 B3b-2a). 정본은 `packages/agent/src/pty.ts` 의 `resolveExecutable`·`runPtyTurn` 의
//! spawn/exit/kill/write/resize 부분이다. 프롬프트 주입 상태 기계(준비·관문·제출 확인)는 B3b-2b 다.
//!
//! node-pty 대신 libc(`openpty`·`setsid`·`TIOCSCTTY`·`TIOCSWINSZ`·`kill`·`waitid`)를 직접 쓴다 — 오퍼레이터 lock 에
//! 이미 있는 판이고, 새 PTY crate 를 들이지 않는다(= 고정·14일 규칙). 정본과 달라진 점은 그 자리마다 적는다.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::proctree::leftover::{Descendants, LEFTOVER_TERM_GRACE, ProcTable};

use super::{ExecutableNotFound, PtyExit, SpawnError, SpawnSpec, pty_env_defaults};

fn is_executable(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: c 는 NUL 로 끝나는 유효한 C 문자열이다.
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

/// `command` 를 `path` 로 풀어 실행 가능한 절대 경로를 돌려준다(정본 `resolveExecutable`). execvp 규칙:
/// 이름에 `/` 가 있으면 그 경로만 보고, 빈 PATH 는 아무 데도 안 뒤진다. 왜 spawn 전에 재는지는 정본 주석.
pub fn resolve_executable(command: &str, path: Option<&str>) -> Option<PathBuf> {
    if command.contains('/') {
        let p = PathBuf::from(command);
        return is_executable(&p).then_some(p);
    }
    path.unwrap_or("")
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(command))
        .find(|c| is_executable(c))
}

struct State {
    /// waitid(WNOWAIT) 로 끝남을 본 뒤에 선다 — 이 뒤로는 kill 을 쏘지 않는다(회수 뒤 pid 재사용 방지).
    exited: bool,
    kill_escalation_armed: bool,
    /// 끄기로 한 뒤 하네스 아래에서 본 프로세스들 — 하네스가 끝나면 남은 것을 걷는다. 끄지 않은 턴은 `None`(건드리지 않는다).
    below: Option<Descendants>,
}

/// 끄는 동안 하위 프로세스를 다시 적는 간격 — 종료 신호 뒤 새로 뜬 명령까지 잡는다.
const BELOW_POLL: Duration = Duration::from_millis(200);

/// PTY 조작 손잡이(정본 `PtyControls`). 복제해 여러 곳(사람 입력·회수·시간 한도)이 쥔다. **전부 끝난 뒤엔 no-op 이고
/// 던지지 않는다** — 정본 `PtyWriter` 주석의 규율.
#[derive(Clone)]
pub struct PtyHandle {
    master: Arc<File>,
    pid: libc::pid_t,
    state: Arc<Mutex<State>>,
    kill_grace: Duration,
}

impl PtyHandle {
    pub fn pid(&self) -> u32 {
        self.pid as u32
    }

    pub fn write(&self, chunk: &[u8]) {
        if self.state.lock().map(|s| s.exited).unwrap_or(true) {
            return;
        }
        let _ = (&*self.master).write_all(chunk);
    }

    /// 살아 있는 PTY 에 TIOCSWINSZ — 커널이 전경 프로세스 그룹에 SIGWINCH 를 보낸다(새 프로세스 없음, #335).
    pub fn resize(&self, cols: u16, rows: u16) {
        if self.state.lock().map(|s| s.exited).unwrap_or(true) {
            return;
        }
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: master 는 열린 PTY master fd 이고 ws 는 유효한 winsize 다.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    /// 지금 하네스 아래의 프로세스를 적는다(앞서 적은 것에 더한다). 끝났으면 `false`.
    fn note_below(&self) -> bool {
        let table = ProcTable::read();
        let Ok(mut s) = self.state.lock() else {
            return false;
        };
        if s.exited {
            return false;
        }
        match s.below.as_mut() {
            Some(d) => d.extend(&table),
            // 자식은 아직 회수 전이라 이 번호는 우리 하네스다.
            None => s.below = Descendants::of(self.pid, &table),
        }
        true
    }

    fn signal(&self, sig: libc::c_int) -> bool {
        let Ok(s) = self.state.lock() else {
            return false;
        };
        if s.exited {
            return false;
        }
        // 잠금을 쥔 채로 쏜다 — waiter 는 이 잠금을 잡고 exited 를 세운 **뒤에야** 회수하므로 pid 가 아직 우리 것이다.
        // SAFETY: pid 는 회수되지 않은 우리 자식이다.
        unsafe { libc::kill(self.pid, sig) };
        true
    }

    /// 물러나기 유예 뒤의 강제 종료 — 이 PTY 의 **프로세스 그룹**에 SIGKILL 한다(러너 자신의 그룹이면 안 보낸다).
    /// 보냈으면 `true`. Windows 는 같은 자리에서 그 턴의 Job 을 끝낸다(pid 로 다시 열지 않는다).
    pub fn kill_group(&self) -> bool {
        self.note_below();
        crate::proctree::kill_process_group(self.pid as u32) == crate::proctree::KillGroup::Sent
    }

    /// 정본 `terminate`: SIGTERM 은 부탁이라 유예(`kill_grace`) 뒤 SIGKILL 로 승격한다. 승격 타이머는 한 번만 세운다.
    ///
    /// 하네스가 다른 그룹에서 돌리던 명령은 이 신호가 닿지 않는다 — 보내기 전에 적어 두고 [`PtyProcess::wait`] 이 걷는다.
    pub fn kill(&self, sigkill: bool) {
        self.note_below();
        if sigkill {
            self.signal(libc::SIGKILL);
            return;
        }
        if !self.signal(libc::SIGTERM) {
            return;
        }
        {
            let Ok(mut s) = self.state.lock() else { return };
            if s.kill_escalation_armed {
                return;
            }
            s.kill_escalation_armed = true;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let until = std::time::Instant::now() + me.kill_grace;
            loop {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(BELOW_POLL));
                if !me.note_below() {
                    return;
                }
            }
            me.signal(libc::SIGKILL);
        });
    }
}

/// 띄운 PTY 하나. `reader` 는 master 의 읽기 끝(호출자의 읽기 스레드가 가져간다), `wait` 은 끝을 기다린다.
pub struct PtyProcess {
    pub handle: PtyHandle,
    pub reader: File,
    child: Child,
}

impl PtyProcess {
    /// 자식이 끝날 때까지 막는다. 회수 전에 `exited` 를 세워 그 뒤의 kill·write·resize 를 막는다.
    /// 러너가 끈 하네스면 남은 하위 명령까지 걷고 돌아온다(남은 것이 있을 때만 최대 1.3초).
    pub fn wait(mut self) -> io::Result<PtyExit> {
        let pid = self.handle.pid;
        loop {
            // SAFETY: 0 으로 채운 siginfo_t 는 유효하다. WNOWAIT 라 회수하지 않는다.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if r == 0 {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        let below = self.handle.state.lock().ok().and_then(|mut s| {
            s.exited = true;
            s.below.take()
        });
        if let Some(mut d) = below
            && let Some(l) = d.sweep(LEFTOVER_TERM_GRACE).log_line("하네스가 끝난 뒤")
        {
            eprintln!("{l}");
        }
        let status = self.child.wait()?;
        use std::os::unix::process::ExitStatusExt;
        Ok(PtyExit {
            code: status.code(),
            signal: status.signal(),
        })
    }
}

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// PTY spawn 줄 세우기(security B3b-2a 낮음). `openpty` 가 연 두 fd 에 `FD_CLOEXEC` 를 세우기 **전** 틈에 다른 스레드가
/// 동시에 fork 하면(턴 둘이 함께 spawn) 그 자식이 이 턴의 master·slave 를 물려받는다 — master 가 새면 엉뚱한 하네스가
/// 남의 PTY 를 읽고 쓸 수 있고, 이 턴의 EOF 도 오지 않는다. openpty 부터 spawn(fork·exec)까지를 이 잠금 하나로 줄 세워
/// 러너 안의 PTY spawn 끼리는 틈이 겹치지 않게 한다. 러너의 다른 자식 띄우기도 fd 를 막 열고 띄운다면 같은 잠금을 쓴다.
pub fn spawn_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// PTY 를 열고 자식을 띄운다(정본 `nodePty().spawn`). 하네스 부재는 spawn **전에** 잰다(정본 순서·이유).
pub fn spawn_pty(spec: &SpawnSpec<'_>, kill_grace: Duration) -> Result<PtyProcess, SpawnError> {
    let path = spec
        .env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_str());
    let not_found = || {
        SpawnError::NotFound(ExecutableNotFound {
            command: spec.harness.to_string(),
            path: path.map(str::to_string),
        })
    };
    if resolve_executable(spec.harness, path).is_none() {
        return Err(not_found());
    }
    // execvp 와 같게 PATH 로 푼다 — Command 는 부모 PATH 로 찾으므로 자식 env 의 PATH 로 직접 푼 절대 경로를 준다.
    let program = resolve_executable(spec.command, path).ok_or_else(not_found)?;

    let spawn_guard = spawn_lock();
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let mut ws = libc::winsize {
        ws_row: spec.rows,
        ws_col: spec.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: 출력 포인터는 유효하고, termios 는 null(기본), winsize 는 유효하다.
    cvt(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            // Linux libc 는 *const winsize, macOS 는 *mut — 날 포인터로 넘겨 둘 다 맞춘다.
            std::ptr::addr_of_mut!(ws),
        )
    })
    .map_err(SpawnError::Io)?;
    // SAFETY: openpty 가 막 연 fd 다 — 소유권을 여기서 넘겨받는다.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // master 는 자식에게 새면 안 된다(자식이 쥐고 있으면 EOF 가 오지 않는다).
    for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
        // SAFETY: 열린 fd 에 FD_CLOEXEC 를 세운다.
        cvt(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }).map_err(SpawnError::Io)?;
    }

    let mut cmd = Command::new(&program);
    cmd.arg0(OsString::from(spec.command))
        .args(spec.args)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .envs(pty_env_defaults(
            spec.env,
            std::env::var("LANG").ok().as_deref(),
        ))
        .current_dir(spec.cwd)
        .stdin(Stdio::from(slave.try_clone().map_err(SpawnError::Io)?))
        .stdout(Stdio::from(slave.try_clone().map_err(SpawnError::Io)?))
        .stderr(Stdio::from(slave.try_clone().map_err(SpawnError::Io)?));
    // SAFETY: pre_exec 안에서는 async-signal-safe 호출(setsid·ioctl)만 한다.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            // stdin(=slave)을 제어 터미널로 — 하네스의 Ctrl-C·SIGWINCH 가 여기서 산다.
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|e| {
        // 사전 검사와 spawn 사이의 경쟁 등 — 결론이 같으니 같은 타입으로 올린다(정본 ENOENT 승격).
        if e.kind() == io::ErrorKind::NotFound {
            not_found()
        } else {
            SpawnError::Io(e)
        }
    })?;
    drop(spawn_guard);
    drop(slave);
    let master = File::from(master);
    let reader = master.try_clone().map_err(SpawnError::Io)?;
    let handle = PtyHandle {
        master: Arc::new(master),
        pid: child.id() as libc::pid_t,
        state: Arc::new(Mutex::new(State {
            exited: false,
            kill_escalation_armed: false,
            below: None,
        })),
        kill_grace,
    };
    Ok(PtyProcess {
        handle,
        reader,
        child,
    })
}

/// master 를 끝까지 읽는다 — 자식 쪽이 모두 닫히면 macOS·Linux 모두 EIO(또는 0)로 끝난다. 그것은 오류가 아니라 끝이다.
pub fn read_until_closed(reader: File, on_chunk: impl FnMut(&[u8])) {
    read_until_closed_or_stopped(reader, &AtomicBool::new(false), on_chunk);
}

/// 읽기 끝을 기다리는 사이 `stop` 을 볼 간격.
const READ_STOP_POLL_MS: libc::c_int = 100;

/// `read_until_closed` 에 멈춤 깃발을 더했다. 손자가 slave 를 쥐고 있으면 읽기 끝이 영영 안 닫힌다 — 그때 루프가
/// 상한(`DRAIN_AFTER_EXIT_MS`)을 넘겨 먼저 돌아가도, 깃발을 세우면 이 스레드가 `READ_STOP_POLL_MS` 안에 끝나고
/// master 복제본을 놓는다(B3b-2b security 낮음: 상한 뒤 남는 읽기 스레드).
pub fn read_until_closed_or_stopped(
    mut reader: File,
    stop: &AtomicBool,
    mut on_chunk: impl FnMut(&[u8]),
) {
    let mut buf = vec![0u8; 64 * 1024];
    let fd = reader.as_raw_fd();
    loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd 는 열린 fd 하나를 가리키는 유효한 pollfd 다.
        let r = unsafe { libc::poll(&mut pfd, 1, READ_STOP_POLL_MS) };
        if r == 0 {
            continue;
        }
        if r < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        // POLLIN·POLLHUP·POLLERR 어느 것이든 read 가 막히지 않고 데이터·0·EIO 를 돌려준다.
        match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => on_chunk(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests;
