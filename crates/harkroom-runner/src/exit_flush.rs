//! 물러날 때 「끝냈지만 읽음 처리를 못 한 entry」를 마저 넘긴다.
//!
//! 오퍼레이터가 바뀌는 사이(앱 업데이트) 링크가 잠깐 끊긴다. 그 틈에 턴이 끝나면 읽음 처리가 실패하고, 그 사실은 이
//! 프로세스의 장부([`Ledger::done_entries`])에만 남는다. 도는 턴이 없으면 러너는 곧바로 끝나므로 장부도 같이 사라지고,
//! 다음 세대 러너는 그 entry 를 새 멘션으로 보고 턴을 한 번 더 띄운다.
//!
//! 그래서 끝나기 전에 한 번: 남은 것이 있으면 폴 멈춤 통지를 지금 목록으로 다시 적고(끈끈하다 — 링크가 열리면 나간다),
//! 링크가 열리기를 시한까지 기다렸다가 읽음 처리를 다시 한다. 남은 것이 없으면 기다리지 않는다.
//! 시한 안에 링크가 안 열리면 그대로 물러난다 — 그때는 통지도 못 나갔으니 다음 세대가 다시 띄울 수 있다(전과 같다).
use crate::mention_ledger::Ledger;
use std::sync::Mutex;
use std::time::Duration;

/// 링크가 다시 열리기를 기다리는 시한. 오퍼레이터 교체 때 링크는 보통 1초 안에 다시 열린다.
pub const DONE_FLUSH_WAIT: Duration = Duration::from_secs(10);

/// 넘기기가 밖에 하는 일.
pub struct FlushDeps<'a> {
    /// 폴 멈춤 통지를 (쥔 것, 끝낸 것)으로 다시 적는다.
    pub notify: &'a dyn Fn(&[i64], &[i64]),
    /// 링크가 열릴 때까지 기다린다. 시한 안에 못 열리면 `false`.
    pub wait_link: &'a dyn Fn(Duration) -> bool,
    pub mark_read: &'a dyn Fn(&[i64]) -> Result<(), String>,
    pub now: &'a dyn Fn() -> u64,
    pub log: &'a dyn Fn(&str),
}

/// 넘기기의 결말.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flushed {
    /// 남은 것이 없었다 — 아무것도 하지 않았다.
    Nothing,
    /// 읽음 처리했다(개수).
    Read(usize),
    /// 못 했다(개수) — 링크가 안 열렸거나 읽음 처리가 또 실패했다.
    Left(usize),
}

/// 끝냈지만 읽음 처리를 못 한 entry 를 한 번 더 읽음 처리한다.
pub fn flush_done_unread(ledger: &Mutex<Ledger>, deps: &FlushDeps<'_>, limit: Duration) -> Flushed {
    let (holding, done) = {
        let l = ledger.lock().unwrap_or_else(|p| p.into_inner());
        (l.holding_entries(), l.done_entries())
    };
    if done.is_empty() {
        return Flushed::Nothing;
    }
    // 폴을 멈출 때 적은 통지는 그 뒤에 끝난 턴을 모른다 — 지금 목록으로 바꿔 적는다.
    (deps.notify)(&holding, &done);
    if !(deps.wait_link)(limit) {
        (deps.log)(&format!(
            "[shutdown] 읽음 처리가 남은 entry {}개 — 링크가 {}초 안에 열리지 않아 그대로 물러난다",
            done.len(),
            limit.as_secs()
        ));
        return Flushed::Left(done.len());
    }
    match (deps.mark_read)(&done) {
        Ok(()) => {
            let now = (deps.now)();
            ledger
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .mark_read_result(&done, true, now);
            (deps.log)(&format!(
                "[shutdown] 읽음 처리가 남았던 entry {}개를 읽음 처리했다",
                done.len()
            ));
            Flushed::Read(done.len())
        }
        Err(e) => {
            (deps.log)(&format!(
                "[shutdown] 읽음 처리가 남은 entry {}개 — 다시 해도 실패했다: {e}",
                done.len()
            ));
            Flushed::Left(done.len())
        }
    }
}

#[cfg(test)]
#[path = "exit_flush_tests.rs"]
mod tests;
