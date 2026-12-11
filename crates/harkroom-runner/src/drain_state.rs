//! 러너가 물러나는 중인가(s141 ①) — 프로세스 하나에 하나뿐인 표지.
//!
//! `main.rs` 의 시그널 감시가 종료 시그널·오퍼레이터의 「물러나라」를 본 순간 세운다(폴을 멈추기 직전). 도는 턴은 그대로
//! 끝까지 가지만, **사람 손을 기다리는 턴**은 기다려도 사람이 닿을 수 없다 — 새 러너가 붙으면 서버가 이 러너의 터미널 중계를
//! 지우기 때문이다(에이전트당 러너 하나). 관문 길·감시 루프가 이 표지를 보고 그 턴을 넘긴다.
//!
//! 내려가지 않는다 — 한 번 물러나기 시작한 러너는 다시 받지 않는다.

use std::sync::atomic::{AtomicBool, Ordering};

static DRAINING: AtomicBool = AtomicBool::new(false);

/// 물러나기 시작 — `main.rs` 의 시그널 감시만 부른다.
pub fn begin() {
    DRAINING.store(true, Ordering::SeqCst);
}

/// 러너가 물러나는 중인가.
pub fn draining() -> bool {
    DRAINING.load(Ordering::SeqCst)
}
