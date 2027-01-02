//! 맥의 상자. `sandbox-exec` 로 명령을 가둔다. **아직 어느 턴도 이것을 쓰지 않는다.**
//!
//! | 파일 | 하는 일 |
//! |---|---|
//! | `profile.rs` | 상자에 무엇을 여는가. 아무것도 없는 데서 시작해 하나씩 더하고, 보호 이름과 git 설정은 끝에서 다시 닫는다 |
//! | `procs.rs` | 이 상자의 프로세스를 찾고, 메모리를 세고, 모두 끝낸다 |
//! | `seat.rs` | 상자 하나의 폴더. 띄운 쪽이 먼저 죽은 상자를 찾아 치운다 |
//! | `limits.rs` | 메모리와 프로세스 수의 상한 |
//! | `host.rs` | 도우미가 맥의 상자를 부르는 자리 |
//! | `keeper.rs` | 도우미가 갑자기 죽었을 때 남은 상자를 끝낸다 |
//! | `check.rs` | 도우미가 뜰 때, 막을 것을 정말 막는지 해 본다 |
//! | `run.rs` | 상자를 띄우고, 지켜보고, 남긴 것까지 끝낸다 |
//!
//! 리눅스와 다른 점: 메모리의 합에는 커널이 거는 상한이 없어 지켜보다 넘으면 끝낸다. 임시 폴더의 크기에는 상한이 없다.

mod check;
pub mod host;
pub mod keeper;
pub mod limits;
pub mod procs;
pub mod profile;
pub mod run;
pub mod seat;

#[cfg(test)]
mod procs_tests;
#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod run_tests;
