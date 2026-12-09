//! PTY 띄우기·조작(러너의 하네스 실행). 유닉스는 `openpty`·`setsid`·`TIOCSCTTY` 를 직접 쓴다.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
