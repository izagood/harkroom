//! PTY 띄우기·조작(러너의 하네스 실행). 유닉스는 `openpty`·`setsid`·`TIOCSCTTY` 를, Windows 는 ConPTY 를 직접 쓴다.

mod common;
pub use common::*;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
