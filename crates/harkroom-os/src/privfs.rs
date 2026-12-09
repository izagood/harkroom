//! 비공개 파일·폴더(0600 파일 · 0700 폴더 · 링크 따라가지 않기 · 내 것인지). 유닉스는 mode 비트·`O_NOFOLLOW`·uid 를 쓴다.
//! Windows 는 **만드는 순간** 보호 DACL(내 SID + SYSTEM)을 싣고, 링크는 reparse point 로 막고, 소유자는 토큰 `TokenUser` 로 본다.
//!
//! 오퍼레이터·러너 곳곳의 비공개 쓰기 헬퍼에서 **OS 에 기대는 몸통만** 옮겼다 — 임시 파일 이름 짓기·오류 꼴은 호출부에
//! 그대로 남는다(헬퍼마다 조금씩 다른 동작을 하나로 합치지 않는다). 두 OS 는 같은 이름·같은 시그니처를 낸다.
//! 설계: internal#8 §5.

mod name;
pub use name::is_safe_component;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub use windows::*;
