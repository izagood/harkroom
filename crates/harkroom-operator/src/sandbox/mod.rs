//! 셸 명령을 가두어 돌리는 상자(리눅스는 `bwrap`, 맥은 [`mac`]). **아직 어느 턴도 이것을 쓰지 않는다** — 표를 만드는 쪽이 연결돼 있지 않다. 하크룸이 부르는 git 은
//! 이 기기에서 샌드박스를 쓴 적이 있을 때만 여기서 돈다([`harkroom_os::boxes::used`]).
//!
//! ```text
//! 하네스의 셸 ── 표 번호만 ──▶ 도우미(턴마다 하나) ──▶ bwrap ──▶ 명령
//!                                │ 번호 → 명령
//!                                ▼
//!                       러너 ──▶ 오퍼레이터의 표 장부(tickets)
//! ```
//!
//! | 파일 | 하는 일 |
//! |---|---|
//! | `tickets.rs` | 한 번만 쓰는 표. 명령은 오퍼레이터의 메모리에만 있다 |
//! | `helper.rs` | `box-helper` — 표 번호를 받아 상자를 띄운다. 러너가 턴마다 띄운다 |
//! | `host.rs` | 도우미가 이 OS 의 상자를 부르는 자리 |
//! | `client.rs` | `box-run <번호>` — 하네스의 셸에서 도는 쪽 |
//! | `plan.rs` | 상자에 무엇이 보이나 |
//! | `guard.rs` | 작업 폴더의 보호 이름과 git 설정을 쓰기 금지로 묶고, 막느라 만든 빈 자리를 치운다 |
//! | `place.rs` | 그 장부를 두는 곳. OS 사용자마다 하나 |
//! | `git.rs` | 에이전트가 쓰는 저장소를 읽는 git. 네트워크 없이, 읽기로만 |
//! | `git_remove.rs` | 그 저장소의 worktree 와 브랜치를 지우는 git. 지울 것에만 쓴다 |
//! | `limits.rs` | 상자 하나와 상자 전체가 쓰는 메모리·작업 수의 상한(systemd scope) |
//! | `gate.rs` | 문지기. 목적지마다 판정을 물어 네트워크를 열고, 보낸 양을 센다 |
//! | `inlet.rs` | 문지기가 듣는 소켓을 상자의 네트워크 안에 연다 |
//! | `routes.rs` | 이름을 푼 주소 가운데 이어도 되는 것을 고른다 |
//! | `filter.rs` | 시스템 콜 거르기(유닉스 소켓, 커널 열쇠 묶음 등) |
//!
//! ## 지키는 것
//! - 도우미가 없거나 상자가 안 뜨면 명령은 **실패**한다. 상자 없이 대신 돌리지 않는다.
//! - 상자에 보이는 것은 적은 것뿐이다. 홈은 통째로 안 보이고, 네트워크는 없다. 러너가 켠 턴에서만 문지기 하나로 나간다.
//! - 상한을 걸지 못하는 기기에서는 상자를 띄우지 않는다.
//! - 셸이 정할 수 있는 것은 표 번호 하나뿐이다. 폴더·도구·환경은 도우미를 띄운 쪽이 정한다.

pub mod tickets;

#[cfg(target_os = "macos")]
pub mod mac;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod client;
#[cfg(target_os = "linux")]
mod filter;
#[cfg(target_os = "linux")]
mod gate;
#[cfg(target_os = "linux")]
pub mod git;
#[cfg(target_os = "linux")]
mod guard;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod helper;
#[cfg(target_os = "linux")]
mod host;
#[cfg(target_os = "linux")]
mod inlet;
#[cfg(target_os = "linux")]
pub mod limits;
#[cfg(target_os = "linux")]
mod place;
#[cfg(target_os = "linux")]
pub mod plan;
#[cfg(target_os = "linux")]
mod routes;
#[cfg(target_os = "linux")]
pub mod run;

/// 이 기기의 홈과 장부 폴더를 찾는다. 도우미([`place::books_dir`])와 같은 차례로 찾고, 그래도 없으면 `HOME` 을 본다. 읽고 표시만 하는
/// 쪽이 쓴다.
#[cfg(target_os = "linux")]
pub fn home_and_books() -> Option<crate::turn_mix::Homes> {
    let (home, sure) = harkroom_os::boxes::find_home()?;
    let books = harkroom_os::boxes::books_in(&home);
    Some(crate::turn_mix::Homes { home, books, sure })
}

#[cfg(all(test, target_os = "linux"))]
mod gate_tests;
#[cfg(all(test, target_os = "linux"))]
mod git_remove_tests;
#[cfg(all(test, target_os = "linux"))]
mod git_tests;
#[cfg(all(test, target_os = "linux"))]
mod tests;
