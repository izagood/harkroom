//! 앱·CLI·러너 ↔ 오퍼레이터 연결(로컬 IPC). 유닉스는 유닉스 도메인 소켓과 상대 uid(`SO_PEERCRED`·`getpeereid`)를 쓴다.
//!
//! W1.5: 지금 쓰던 소켓 타입과 상대 확인을 **그대로** 이 자리로 옮겼다 — 이름 짓기·잔해 판정·프레이밍은 호출부에 남는다.
//! Windows 는 named pipe(`Stream`·`Listener`, 양쪽 신원 확인)다 — 설계: internal#8 §2.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
