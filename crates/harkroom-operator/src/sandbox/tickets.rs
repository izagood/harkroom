//! 한 번만 쓰는 표. 판정한 쪽이 명령을 여기 맡기고 번호를 받는다. 셸은 번호만 나르고, 도우미가 번호로 명령을 찾는다.
//!
//! 번호를 꺼내는 순간 지운다 — 맞는 턴이 아니거나 시한이 지났어도 지운다. 디스크에 적지 않으므로 오퍼레이터가 다시 뜨면 모두 무효다.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// 표의 수명.
pub const TTL: Duration = Duration::from_secs(30);
/// 한 턴이 한꺼번에 들고 있을 수 있는 표.
pub const PER_TURN: usize = 64;

/// 상자에서 돌 명령 하나.
#[derive(Clone, PartialEq, Eq)]
pub struct Job {
    pub command: String,
    pub cwd: PathBuf,
}

/// 명령 글자는 로그에 찍지 않는다.
impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Job(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintError {
    TooMany,
    NoRandom,
}

struct Entry {
    turn: String,
    job: Job,
    made: Instant,
}

#[derive(Default)]
pub struct Tickets {
    open: HashMap<String, Entry>,
}

impl Tickets {
    /// `turn` 은 턴 임대의 id 다.
    pub fn mint(&mut self, turn: &str, job: Job, now: Instant) -> Result<String, MintError> {
        self.open.retain(|_, e| fresh(e, now));
        if self.open.values().filter(|e| e.turn == turn).count() >= PER_TURN {
            return Err(MintError::TooMany);
        }
        let mut raw = [0u8; 16];
        harkroom_os::rand::fill(&mut raw).map_err(|_| MintError::NoRandom)?;
        let no: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let entry = Entry {
            turn: turn.to_string(),
            job,
            made: now,
        };
        self.open.insert(no.clone(), entry);
        Ok(no)
    }

    pub fn take(&mut self, turn: &str, no: &str, now: Instant) -> Option<Job> {
        let e = self.open.remove(no)?;
        (e.turn == turn && fresh(&e, now)).then_some(e.job)
    }

    /// 턴이 끝나면 남은 표를 버린다.
    pub fn end(&mut self, turn: &str) {
        self.open.retain(|_, e| e.turn != turn);
    }
}

fn fresh(e: &Entry, now: Instant) -> bool {
    now.saturating_duration_since(e.made) < TTL
}

/// 표 번호의 꼴(소문자 16진수 32자).
pub fn is_ticket_no(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(c: &str) -> Job {
        Job {
            command: c.into(),
            cwd: "/w".into(),
        }
    }

    #[test]
    fn a_ticket_works_once_for_its_own_turn_within_its_time() {
        let mut t = Tickets::default();
        let now = Instant::now();
        let a = t.mint("t1", job("ls"), now).unwrap();
        assert!(is_ticket_no(&a));
        assert_eq!(t.take("t1", &a, now), Some(job("ls")));
        assert_eq!(t.take("t1", &a, now), None, "두 번째");

        let b = t.mint("t1", job("ls"), now).unwrap();
        assert_ne!(a, b);
        assert_eq!(t.take("t2", &b, now), None, "다른 턴");
        assert_eq!(t.take("t1", &b, now), None, "다른 턴이 꺼내 본 표는 끝났다");

        let c = t.mint("t1", job("ls"), now).unwrap();
        assert_eq!(t.take("t1", &c, now + TTL), None, "시한");

        let d = t.mint("t1", job("ls"), now).unwrap();
        t.end("t1");
        assert_eq!(t.take("t1", &d, now), None, "끝난 턴");
    }

    #[test]
    fn open_tickets_are_capped_per_turn_and_expired_ones_free_their_place() {
        let mut t = Tickets::default();
        let now = Instant::now();
        for _ in 0..PER_TURN {
            t.mint("t1", job("x"), now).unwrap();
        }
        assert_eq!(t.mint("t1", job("x"), now), Err(MintError::TooMany));
        assert!(t.mint("t2", job("x"), now).is_ok());
        assert!(t.mint("t1", job("x"), now + TTL).is_ok());
    }

    #[test]
    fn the_command_does_not_reach_debug_output() {
        assert!(!format!("{:?}", job("echo secret-value")).contains("secret-value"));
    }
}
