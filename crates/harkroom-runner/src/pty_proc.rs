//! PTY 실행의 프로세스 절반 — 구현은 OS 층 `harkroom_os::pty` 로 옮겼다(W1.5, 동작 변화 없음). 이 모듈은 기존 경로를 잇는다.

pub use harkroom_os::pty::*;
