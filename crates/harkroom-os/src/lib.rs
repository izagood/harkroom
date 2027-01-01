//! 오퍼레이터·러너의 OS 층(clock · ipc · pty · proctree · privfs · rand). 업무 코드는 OS 호출을 직접 하지 않고 이 크레이트를 거친다.
//!
//! W1.5: 지금 있던 유닉스 코드를 **그대로** 옮긴다 — 동작 변화 없음. Windows 구현은 뒤 PR 몫이다(설계: internal#8 §1·§8).

#[cfg(target_os = "linux")]
pub mod boxes;
pub mod clock;
pub mod exe;
pub mod home;
pub mod ipc;
pub mod load;
pub mod privfs;
pub mod proctree;
pub mod pty;
pub mod rand;
