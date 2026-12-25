//! 손자까지 한 번에 걷는 자식(W3a). 러너가 잠깐 띄우는 도우미(codex `app-server`·opencode 명령·백그라운드 fork)가 남긴
//! 손자가 파이프를 쥐고 남지 않게 한다.
//!
//! - 유닉스: 자식을 제 프로세스 그룹(`process_group(0)`)으로 띄우고 `killpg(SIGKILL)` 로 걷는다. 끝났는지는 회수하지 않고
//!   (`waitid … WNOWAIT`) 본다 — 그룹을 걷기 전에 우두머리를 회수하면 같은 번호가 다른 그룹에 다시 쓰일 틈이 생긴다.
//!   예전 러너 코드(`pi_home`·`bg_tick`·`codex_rules`)를 **그대로** 옮겼다.
//! - Windows: 띄운 직후 자식을 새 Job(`KILL_ON_JOB_CLOSE`)에 넣고 `TerminateJobObject` 로 걷는다. 손잡이(프로세스 HANDLE)를
//!   쥐고 있는 동안 번호가 재사용되지 않으므로 끝남은 `WaitForSingleObject(0)` 으로 본다. Job 에 넣지 못하면 자식을 죽이고
//!   오류로 닫는다. 이 값이 사라지면(Drop) Job 손잡이가 닫혀 남은 손자도 OS 가 끝낸다.
//!   · 띄운 순간과 Job 에 넣는 순간 사이(수 µs)에 자식이 띄운 손자는 Job 밖에 남을 수 있다 — `CREATE_SUSPENDED` 로 막으려면
//!   std 가 주지 않는 주 스레드 손잡이가 필요해, 지금은 이 틈을 받아들인다(W7 실물에서 본다).

use std::io;
use std::process::{Child, Command, ExitStatus};

/// 손자까지 한 번에 걷는 자식. [`spawn_tree`] 로 띄운다.
pub struct TreeChild {
    child: Child,
    #[cfg(windows)]
    job: win::Job,
}

/// `cmd` 를 「통째로 걷을 수 있는」 자식으로 띄운다. stdio·env·cwd 는 부른 쪽이 `cmd` 에 정해 둔다.
pub fn spawn_tree(cmd: &mut Command) -> io::Result<TreeChild> {
    #[cfg(unix)]
    {
        std::os::unix::process::CommandExt::process_group(cmd, 0);
        Ok(TreeChild {
            child: cmd.spawn()?,
        })
    }
    #[cfg(windows)]
    {
        let job = win::Job::new()?;
        let mut child = cmd.spawn()?;
        if let Err(e) = job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(TreeChild { child, job })
    }
}

impl TreeChild {
    /// 안의 std 자식 — stdin·stdout 을 꺼낼 때 쓴다. 이것으로 `wait`·`try_wait` 를 부르지 않는다(회수 순서가 깨진다).
    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// 끝났는가 — **회수하지 않는다**. 끝났으면 [`Self::kill_tree`] 로 남은 손자를 걷은 뒤 [`Self::wait`] 로 회수한다.
    pub fn exited_unreaped(&self) -> io::Result<bool> {
        #[cfg(unix)]
        {
            unix::exited_unreaped(self.child.id() as libc::pid_t)
        }
        #[cfg(windows)]
        {
            win::exited(&self.child)
        }
    }

    /// 자식과 손자 모두에 강제 종료를 보낸다. 그룹·Job 을 못 쓰면 자식만 죽인다.
    pub fn kill_tree(&mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            // 다른 그룹에서 도는 하위 명령은 그룹 신호가 닿지 않는다 — 끄기 전에 적고, 끈 뒤 남은 것을 걷는다.
            let below = super::leftover::Descendants::of(pid, &super::leftover::ProcTable::read());
            // SAFETY: killpg 는 신호만 보낸다. 우리가 띄운 자식이 우두머리인 그룹이고, 아직 회수 전이라 번호가 살아 있다.
            if pid <= 0 || unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                let _ = self.child.kill();
            }
            if let Some(mut d) = below.filter(|d| !d.is_empty())
                && let Some(l) = d
                    .sweep(super::leftover::LEFTOVER_TERM_GRACE)
                    .log_line("도우미가 끝난 뒤")
            {
                eprintln!("{l}");
            }
        }
        #[cfg(windows)]
        {
            if !self.job.terminate() {
                let _ = self.child.kill();
            }
        }
    }

    /// 회수한다(끝날 때까지 기다린다).
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

#[cfg(unix)]
mod unix {
    use std::io;

    /// 자식이 끝났는가 — 회수하지 않는다(`waitid(P_PID, WEXITED|WNOHANG|WNOWAIT)`).
    pub fn exited_unreaped(pid: libc::pid_t) -> io::Result<bool> {
        // SAFETY: siginfo 는 0 으로 채운 지역 값이고, waitid 는 그 주소에만 쓴다.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if r == 0 {
                break;
            }
            let e = io::Error::last_os_error();
            // 신호에 끊긴 것은 다시 본다.
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        // WNOHANG 이고 아직 안 끝났으면 si_pid 가 0 으로 남는다.
        // SAFETY: 위에서 0 으로 채웠고 waitid 가 성공했다.
        Ok(unsafe { info.si_pid() } != 0)
    }
}

#[cfg(unix)]
pub use unix::exited_unreaped;

#[cfg(windows)]
pub(crate) mod win {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    /// 강제로 걷은 자식의 종료 코드 — 유닉스 SIGKILL(128+9)과 같은 수로 둔다.
    pub(crate) const KILLED_EXIT: u32 = 137;

    pub struct Job(HANDLE);

    // SAFETY: Job 손잡이는 어느 스레드에서 써도 되는 커널 객체 손잡이다.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        /// 이름 없는 Job — 손잡이가 닫히면 안의 프로세스를 모두 끝낸다(`KILL_ON_JOB_CLOSE`).
        pub fn new() -> io::Result<Job> {
            // SAFETY: 보안 속성·이름 모두 null 인 표준 호출이다.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Job(h);
            // SAFETY: 0 으로 채운 지역 구조체의 주소와 크기를 넘긴다.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign(&self, child: &Child) -> io::Result<()> {
            // SAFETY: 두 손잡이 모두 살아 있다(자식은 아직 회수 전이고 std 가 손잡이를 쥐고 있다).
            if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn terminate(&self) -> bool {
            self.terminate_with(KILLED_EXIT)
        }

        /// 안의 프로세스(손자까지)를 모두 `code` 로 끝낸다. 협조 종료의 유예가 지난 PTY 턴은 143(유닉스 SIGTERM 회수와
        /// 같은 수)을 준다 — 러너의 「정상 회수」 판정이 그 수를 본다.
        pub fn terminate_with(&self, code: u32) -> bool {
            // SAFETY: 살아 있는 Job 손잡이다.
            unsafe { TerminateJobObject(self.0, code) != 0 }
        }

        /// 날 프로세스 손잡이를 Job 에 넣는다(ConPTY 처럼 `Child` 없이 `CreateProcessW` 로 띄운 자식).
        pub fn assign_raw(&self, process: HANDLE) -> io::Result<()> {
            // SAFETY: 부른 쪽이 살아 있는 프로세스 손잡이를 넘긴다.
            if unsafe { AssignProcessToJobObject(self.0, process) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: new 에서 받은 손잡이를 한 번만 닫는다. KILL_ON_JOB_CLOSE 라 남은 프로세스는 OS 가 끝낸다.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// 끝났는가 — 회수와 상관없이 프로세스 손잡이가 신호 상태인지만 본다.
    pub fn exited(child: &Child) -> io::Result<bool> {
        // SAFETY: std 가 쥔 살아 있는 프로세스 손잡이다. 시한 0 이라 막지 않는다.
        match unsafe { WaitForSingleObject(child.as_raw_handle() as HANDLE, 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "tree_tests.rs"]
mod tests;
