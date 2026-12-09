//! Windows 의 「그만두라는 신호」 — 콘솔의 Ctrl-C·Ctrl-Break·창 닫기(W2a-3). 유닉스의 INT·TERM·HUP 자리다.
//! 턴 Job·채택 신원(`GetProcessTimes`)은 W3a 에서 더한다.

use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{FALSE, TRUE};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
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
