//! 프로세스 신원·신호·그룹(러너 채택·턴 정리). 유닉스는 `kill`·`killpg`·`/proc`·`ps` 를 쓴다.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
pub mod leftover;
pub(crate) mod tree;
#[cfg(unix)]
pub use tree::exited_unreaped;
pub use tree::{TreeChild, spawn_tree};
