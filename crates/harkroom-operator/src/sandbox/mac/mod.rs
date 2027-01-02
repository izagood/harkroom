//! 맥의 상자. `sandbox-exec` 로 명령을 가둔다. **아직 어느 턴도 이것을 쓰지 않는다.**
//!
//! | 파일 | 하는 일 |
//! |---|---|
//! | `profile.rs` | 상자에 무엇을 여는가. 아무것도 없는 데서 시작해 하나씩 더하고, 보호 이름과 git 설정은 끝에서 다시 닫는다 |
//! | `procs.rs` | 이 상자의 프로세스를 찾고, 메모리를 세고, 모두 끝낸다 |

pub mod procs;
pub mod profile;

#[cfg(test)]
mod procs_tests;
#[cfg(test)]
mod profile_tests;
