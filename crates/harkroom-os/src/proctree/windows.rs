//! Windows 의 「그만두라는 신호」 — 콘솔의 Ctrl-C·Ctrl-Break·창 닫기(W2a-3). 유닉스의 INT·TERM·HUP 자리다.
//! W3a: 채택 신원(`GetProcessTimes` 시작 시각)·생사·PTY 자식 끝내기.

use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, FILETIME, HANDLE, STILL_ACTIVE, TRUE};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
};

type Hook = Box<dyn Fn() + Send>;

static HOOK: OnceLock<Mutex<Hook>> = OnceLock::new();

unsafe extern "system" fn on_ctrl(kind: u32) -> windows_sys::core::BOOL {
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT => {
            if let Some(h) = HOOK.get() {
                (h.lock().unwrap_or_else(|e| e.into_inner()))();
            }
            // 받았다 — 기본 처리(곧바로 프로세스 끝)를 막고 부른 쪽이 정리하게 한다. 창 닫기는 이 함수가 돌아가면
            // OS 가 프로세스를 끝내므로, 정리는 `hook` 안에서 알린 쪽이 짧게 끝내야 한다.
            TRUE
        }
        _ => FALSE,
    }
}

/// 이 프로세스가 콘솔에서 Ctrl-C·Ctrl-Break·창 닫기를 받으면 `hook` 을 부른다(프로세스당 한 번만 건다 —
/// 두 번째부터는 `AlreadyExists`). `hook` 은 OS 가 띄운 스레드에서 불리니 막지 말고 알리기만 한다.
pub fn on_console_interrupt(hook: Hook) -> std::io::Result<()> {
    if HOOK.set(Mutex::new(hook)).is_err() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "콘솔 신호 처리는 이미 걸려 있다",
        ));
    }
    // SAFETY: 'static 함수 포인터를 등록하는 표준 호출이다.
    if unsafe { SetConsoleCtrlHandler(Some(on_ctrl), TRUE) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// 연 프로세스 손잡이 — 떨어지면 닫는다.
struct Proc(HANDLE);

impl Proc {
    fn open(pid: i32, access: u32) -> Option<Proc> {
        let pid = u32::try_from(pid).ok().filter(|p| *p > 4)?;
        // SAFETY: 표준 호출 — 실패하면 null.
        let h = unsafe { OpenProcess(access, FALSE, pid) };
        (!h.is_null()).then_some(Proc(h))
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        // SAFETY: open 이 받은 유효한 손잡이를 한 번만 닫는다.
        unsafe { CloseHandle(self.0) };
    }
}

/// FILETIME(1601-01-01 부터 100ns) → 유닉스 초.
fn filetime_unix_sec(ft: FILETIME) -> Option<i64> {
    let t = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let secs = t.checked_sub(EPOCH_DIFF_100NS)? / 10_000_000;
    i64::try_from(secs).ok()
}

/// 그 pid 의 커널 시작 시각(초 epoch) — `GetProcessTimes` 의 생성 시각. 유닉스 `ps_boot_time_sec` 자리다.
/// 장부에 적는 쪽과 대조하는 쪽이 같은 길로 읽는다. pid 를 못 열면(없음·권한) None.
pub fn ps_boot_time_sec(pid: i32) -> Option<i64> {
    let p = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    created_sec(&p)
}

/// 연 손잡이의 생성 시각(초 epoch).
fn created_sec(p: &Proc) -> Option<i64> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: 손잡이는 유효하고 네 포인터는 모두 지역 값이다.
    let ok = unsafe { GetProcessTimes(p.0, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    filetime_unix_sec(created)
}

/// 시작 시각을 어디서 읽는지 — `doctor` 가 사람에게 보인다.
pub const BOOT_TIME_SOURCE: &str = "GetProcessTimes";

/// 그 pid 가 아직 살아 있는가(유닉스 `kill(pid, 0)` 자리). 열리는데 끝난 프로세스(손잡이만 남음)는 죽은 것으로 본다.
/// 권한이 없어 못 여는 것은 유닉스 EPERM 처럼 산 것으로 본다 — 남의 잠금을 걷지 않는 닫힌 쪽이다.
pub fn process_alive(pid: i32) -> bool {
    if pid <= 4 {
        return false;
    }
    let Some(p) = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        // ERROR_ACCESS_DENIED(5) 면 있다. 그 밖(ERROR_INVALID_PARAMETER 등)은 없다.
        return std::io::Error::last_os_error().raw_os_error() == Some(5);
    };
    let mut code = 0u32;
    // SAFETY: 손잡이는 유효하고 code 는 지역 값이다.
    let ok = unsafe { GetExitCodeProcess(p.0, &mut code) };
    ok != 0 && code == STILL_ACTIVE as u32
}

/// PTY 자식 끝내기 결과(유닉스와 같은 꼴).
#[derive(Debug, PartialEq, Eq)]
pub enum KillGroup {
    Sent,
    /// pid 가 0·시스템 번호거나 열지 못했다.
    Invalid,
    /// 러너 자신이다 — 끝내면 러너가 같이 죽는다.
    OwnGroup,
}

/// pid 로 그 프로세스 하나만 `TerminateProcess` 한다(유닉스는 프로세스 그룹 SIGKILL). 러너의 PTY 턴은 이것을 쓰지 않는다 —
/// W3b 부터 `pty::PtyHandle::kill_group` 이 쥔 턴 Job 으로 끝내고 pid 로 다시 열지 않는다. 겉을 맞추려고 남긴다.
pub fn kill_process_group(pid: u32) -> KillGroup {
    let Ok(pid) = i32::try_from(pid) else {
        return KillGroup::Invalid;
    };
    // SAFETY: 인자 없는 읽기 호출.
    if pid as u32 == unsafe { GetCurrentProcessId() } {
        eprintln!("[shutdown] PTY 자식 번호가 러너 자신과 같다 — 끝내지 않는다");
        return KillGroup::OwnGroup;
    }
    let Some(p) = Proc::open(pid, PROCESS_TERMINATE) else {
        return KillGroup::Invalid;
    };
    // SAFETY: PROCESS_TERMINATE 로 연 유효한 손잡이. 종료 코드는 다른 강제 종료와 같은 137 이다(security #3091 nit 1).
    if unsafe { TerminateProcess(p.0, KILLED_EXIT_CODE) } == 0 {
        return KillGroup::Invalid;
    }
    KillGroup::Sent
}

/// 강제 종료 코드 — 유닉스 SIGKILL 의 `128+9` 와 같은 수를 쓴다(보통의 실패 1 과 가른다).
pub const KILLED_EXIT_CODE: u32 = 137;

/// 오퍼레이터가 회수하는 러너를 끝낸다(유닉스 SIGKILL 자리). 그 프로세스 하나만 `TerminateProcess` 한다 —
/// 러너의 턴 자식은 러너가 쥔 Job 이 러너와 함께 닫히며 끝난다(W3b). 자기 자신·시스템 번호는 거절한다.
/// 끝냈으면 `true`. 신원 대조(채택 러너의 시작 시각)는 부르는 쪽이 **직전에** 한다.
pub fn terminate_process(pid: i32) -> bool {
    // SAFETY: 인자 없는 읽기 호출.
    if u32::try_from(pid).ok() == Some(unsafe { GetCurrentProcessId() }) {
        return false;
    }
    let Some(p) = Proc::open(pid, PROCESS_TERMINATE) else {
        return false;
    };
    // SAFETY: PROCESS_TERMINATE 로 연 유효한 손잡이.
    unsafe { TerminateProcess(p.0, KILLED_EXIT_CODE) != 0 }
}

/// 채택한 러너를 끝낸다 — 손잡이를 **먼저** 열고, **그 손잡이로** 생성 시각을 `boot_sec` 와 대조한 뒤, 같은 손잡이로
/// `TerminateProcess`(137) 한다. 손잡이를 쥔 동안 번호가 재사용되지 않으므로 「대조 → pid 로 다시 열기」 사이의 틈이 없다
/// (security #3092 nit 1). 시각이 다르거나 못 읽으면 끝내지 않는다. 자기 자신·시스템 번호는 거절한다. 끝냈으면 `true`.
pub fn terminate_process_if_started(pid: i32, boot_sec: i64) -> bool {
    // SAFETY: 인자 없는 읽기 호출.
    if u32::try_from(pid).ok() == Some(unsafe { GetCurrentProcessId() }) {
        return false;
    }
    let Some(p) = Proc::open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    if created_sec(&p) != Some(boot_sec) {
        return false;
    }
    // SAFETY: PROCESS_TERMINATE 로 연, 위에서 대조한 바로 그 손잡이다.
    unsafe { TerminateProcess(p.0, KILLED_EXIT_CODE) != 0 }
}

/// 아직 거두지 않은 내 자식을 끝낸다(로그인 자식 등). Windows 에는 콘솔을 따로 쓰는 자식에게 보낼 「부드러운
/// 그만두기」가 없어 `force` 와 상관없이 `TerminateProcess`(종료 코드 137)다. pid 로 다시 열지 않고 `Child` 가 쥔
/// 손잡이를 쓴다 — 손잡이가 살아 있는 동안 번호가 재사용되지 않으니 남의 프로세스를 끝낼 일이 없다.
/// 이미 끝난 자식이면 실패하고 조용히 지나간다.
pub fn stop_child(child: &std::process::Child, _force: bool) {
    use std::os::windows::io::AsRawHandle;
    // SAFETY: `child` 가 살아 있는 동안 유효한 프로세스 손잡이(std 가 모든 권한으로 연다).
    unsafe {
        TerminateProcess(child.as_raw_handle() as HANDLE, KILLED_EXIT_CODE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_epoch() {
        let ft = |t: u64| FILETIME {
            dwLowDateTime: t as u32,
            dwHighDateTime: (t >> 32) as u32,
        };
        assert_eq!(filetime_unix_sec(ft(116_444_736_000_000_000)), Some(0));
        assert_eq!(
            filetime_unix_sec(ft(116_444_736_000_000_000 + 10_000_000)),
            Some(1)
        );
        assert_eq!(filetime_unix_sec(ft(0)), None);
    }

    #[test]
    fn self_is_alive_and_has_start_time() {
        let me = std::process::id() as i32;
        assert!(process_alive(me));
        assert!(ps_boot_time_sec(me).is_some());
        assert_eq!(kill_process_group(std::process::id()), KillGroup::OwnGroup);
        let boot = ps_boot_time_sec(me).unwrap();
        assert!(!terminate_process_if_started(me, boot), "자기 자신은 거절");
    }

    #[test]
    fn exited_child_is_dead() {
        let mut c = std::process::Command::new("cmd")
            .args(["/C", "exit 0"])
            .spawn()
            .unwrap();
        let pid = c.id() as i32;
        c.wait().unwrap();
        // 손잡이(c)가 살아 있는 동안 번호는 재사용되지 않는다 — 끝난 프로세스로 읽혀야 한다.
        assert!(!process_alive(pid));
    }

    #[test]
    fn terminate_process_ends_child_with_137_and_refuses_self() {
        assert!(!terminate_process(std::process::id() as i32));
        assert!(!terminate_process(0));
        let mut c = std::process::Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
            .spawn()
            .unwrap();
        assert!(terminate_process(c.id() as i32));
        assert_eq!(c.wait().unwrap().code(), Some(KILLED_EXIT_CODE as i32));
    }

    #[test]
    fn stop_child_ends_child_with_137_and_tolerates_exited() {
        let mut c = std::process::Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
            .spawn()
            .unwrap();
        stop_child(&c, false);
        assert_eq!(c.wait().unwrap().code(), Some(KILLED_EXIT_CODE as i32));
        // 거둔 뒤에도 손잡이는 c 가 쥐고 있다 — 다시 불러도 아무것도 안 한다.
        stop_child(&c, true);
    }
}
