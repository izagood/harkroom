//! `work.*` 프레임의 오퍼레이터별 처리 상한 — 속도(토큰 버킷)와 동시 수(받았지만 아직 처리하지 않은 프레임 수).
//!
//! 잡기 프레임([`super::work_claim_frames`])은 프로세스에 하나뿐인 일꾼이 온 순서대로 처리한다. 상한이 없으면 한 연결이 보낸
//! 프레임이 그 줄을 채워 다른 오퍼레이터의 잡기·갱신 답이 늦어진다. 그래서 허브가 프레임을 일꾼 줄에 넣기 **전에** 여기서 가른다.
//! 일꾼 줄은 `work.*` 만 다니는 크기가 정해진 줄([`QUEUE`])이다 — 다른 프레임이 아무리 몰려도 이 줄을 밀어내지 못한다.
//!
//! - 장부는 **오퍼레이터 id** 로 쥔다(허브). 소켓을 다시 걸어도 버킷이 새로 차지 않는다.
//! - 넘친 프레임은 일꾼에 닿지 않는다. 답할 곳(`requestId`)이 있으면 이름 있는 코드로 답한다 — 속도는 [`RATE_LIMITED`],
//!   동시 수는 [`BUSY`]. 놓기(`work.release`)는 답이 없는 프레임이라 버리기만 한다(놓친 놓기는 임대 만료가 대신한다).
//!   오퍼레이터는 모르는 코드를 「서버가 하지 못했다」로 읽고 러너를 그대로 둔다.
//! - 거절이 [`STRIKE_WINDOW`] 안에 [`STRIKES_MAX`] 번을 넘으면 연결을 [`CLOSE_CODE`] 로 끊는다(거절 답 자체도 쌓이지 않게).
//! - 정상 빈도는 한참 아래다: pull 15초·갱신 40초에 한 번, 잡기는 깨움마다, 놓기는 턴이 끝날 때 한 번.
//! - 지표는 숫자만 싣는다(`/metrics`): 라벨은 고정 낱말 둘이고 오퍼레이터 id 는 싣지 않는다.
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// 한꺼번에 받는 프레임 수(버킷 크기).
pub const BURST: u32 = 60;
/// 초당 다시 차는 수.
pub const REFILL_PER_SEC: u32 = 20;
/// 받았지만 아직 처리하지 않은 프레임 수의 상한.
pub const PENDING_MAX: u32 = 32;
/// 일꾼 줄의 크기. 한 오퍼레이터가 채울 수 있는 것은 [`PENDING_MAX`] 까지라 혼자서는 줄을 채우지 못한다. 그래도 차면
/// 넣지 못한 프레임에 [`BUSY`] 로 답한다.
pub const QUEUE: usize = 1024;
/// 이 창 안의 거절이 [`STRIKES_MAX`] 를 넘으면 끊는다.
pub const STRIKE_WINDOW: Duration = Duration::from_secs(60);
pub const STRIKES_MAX: u32 = 600;
/// 속도 상한을 넘었다.
pub const RATE_LIMITED: &str = "rate_limited";
/// 처리 중인 프레임이 상한만큼 쌓여 있다.
pub const BUSY: &str = "busy";
/// 넘치기를 그치지 않는 연결을 끊는 닫기 코드. 오퍼레이터는 보통 끊김으로 읽고 물러났다가 다시 건다.
pub const CLOSE_CODE: u16 = 4429;
pub const CLOSE_REASON: &str = "work frame flood";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 일꾼에 넘긴다.
    Pass,
    /// 버린다 — 답할 곳이 있으면 이 코드로 답한다.
    Reject(&'static str),
    /// 버리고 연결을 끊는다.
    Close,
}

/// 오퍼레이터 하나의 장부.
#[derive(Debug)]
pub struct WorkFrameCap {
    tokens: f64,
    at: Instant,
    pending: u32,
    strikes: u32,
    strikes_from: Instant,
}

impl WorkFrameCap {
    pub fn new(now: Instant) -> Self {
        Self {
            tokens: f64::from(BURST),
            at: now,
            pending: 0,
            strikes: 0,
            strikes_from: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let gained =
            now.saturating_duration_since(self.at).as_secs_f64() * f64::from(REFILL_PER_SEC);
        self.tokens = (self.tokens + gained).min(f64::from(BURST));
        self.at = now;
        if now.saturating_duration_since(self.strikes_from) >= STRIKE_WINDOW {
            self.strikes = 0;
            self.strikes_from = now;
        }
    }

    fn strike(&mut self, code: &'static str) -> Verdict {
        self.strikes = self.strikes.saturating_add(1);
        if self.strikes > STRIKES_MAX {
            // 끊기 한 번에 한 번만 센다 — 소켓이 닫히기 전에 더 들어온 프레임은 세지 않는다.
            if self.strikes == STRIKES_MAX + 1 {
                CLOSES.fetch_add(1, Ordering::Relaxed);
            }
            return Verdict::Close;
        }
        let n = if code == BUSY {
            &REJECTED_BUSY
        } else {
            &REJECTED_RATE
        };
        n.fetch_add(1, Ordering::Relaxed);
        Verdict::Reject(code)
    }

    /// `work.*` 프레임 하나를 받을지 가른다. 받은 것은 일꾼이 [`done`](Self::done) 으로 내려 준다.
    pub fn admit(&mut self, now: Instant) -> Verdict {
        self.refill(now);
        if self.tokens < 1.0 {
            return self.strike(RATE_LIMITED);
        }
        self.tokens -= 1.0;
        if self.pending >= PENDING_MAX {
            return self.strike(BUSY);
        }
        self.pending += 1;
        Verdict::Pass
    }

    /// 일꾼이 프레임 하나를 처리했다.
    pub fn done(&mut self) {
        self.pending = self.pending.saturating_sub(1);
    }

    /// 받기로 했지만 일꾼 줄이 차서 넣지 못했다 — 올린 동시 수를 되돌리고 [`BUSY`] 거절로 센다.
    pub fn overflow(&mut self) -> Verdict {
        self.done();
        self.strike(BUSY)
    }

    /// 쥐고 있을 까닭이 없다 — 버킷이 가득 차 있고, 처리 중인 것도 거절 기록도 없다.
    pub fn idle(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= f64::from(BURST) && self.pending == 0 && self.strikes == 0
    }
}

static REJECTED_RATE: AtomicU64 = AtomicU64::new(0);
static REJECTED_BUSY: AtomicU64 = AtomicU64::new(0);
static CLOSES: AtomicU64 = AtomicU64::new(0);

/// `/metrics` 에 싣는다 — 계열은 처음부터 0 이다.
pub fn render(out: &mut String) {
    let n = "harkroom_operator_work_frames_rejected_total";
    let _ = writeln!(
        out,
        "# HELP {n} work.* frames dropped by the per-operator cap\n# TYPE {n} counter"
    );
    for (reason, v) in [(RATE_LIMITED, &REJECTED_RATE), (BUSY, &REJECTED_BUSY)] {
        let _ = writeln!(
            out,
            "{n}{{reason=\"{reason}\"}} {}",
            v.load(Ordering::Relaxed)
        );
    }
    let n = "harkroom_operator_work_frame_closes_total";
    let _ = writeln!(
        out,
        "# HELP {n} operator connections closed for flooding work.* frames\n# TYPE {n} counter\n{n} {}",
        CLOSES.load(Ordering::Relaxed)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_refill_at_the_stated_rate() {
        let t0 = Instant::now();
        let mut cap = WorkFrameCap::new(t0);
        let pass = |cap: &mut WorkFrameCap, at| {
            assert_eq!(cap.admit(at), Verdict::Pass);
            cap.done();
        };
        for _ in 0..BURST {
            pass(&mut cap, t0);
        }
        assert_eq!(cap.admit(t0), Verdict::Reject(RATE_LIMITED));
        // 1초 뒤에는 REFILL_PER_SEC 만큼만 다시 받는다.
        let t1 = t0 + Duration::from_secs(1);
        for _ in 0..REFILL_PER_SEC {
            pass(&mut cap, t1);
        }
        assert_eq!(cap.admit(t1), Verdict::Reject(RATE_LIMITED));
        // 오래 쉬어도 버킷 크기를 넘지 않는다.
        let t2 = t1 + Duration::from_secs(3600);
        for _ in 0..BURST {
            pass(&mut cap, t2);
        }
        assert_eq!(cap.admit(t2), Verdict::Reject(RATE_LIMITED));
    }

    #[test]
    fn pending_is_capped_and_released_by_done() {
        let t0 = Instant::now();
        let mut cap = WorkFrameCap::new(t0);
        for _ in 0..PENDING_MAX {
            assert_eq!(cap.admit(t0), Verdict::Pass);
        }
        assert_eq!(cap.admit(t0), Verdict::Reject(BUSY));
        cap.done();
        assert_eq!(cap.admit(t0), Verdict::Pass);
        assert_eq!(cap.admit(t0), Verdict::Reject(BUSY));
        // 줄이 차서 넣지 못한 것은 동시 수에서 빼고 busy 로 답한다.
        cap.done();
        assert_eq!(cap.admit(t0), Verdict::Pass);
        assert_eq!(cap.overflow(), Verdict::Reject(BUSY));
        assert_eq!(cap.admit(t0), Verdict::Pass);
        assert_eq!(cap.admit(t0), Verdict::Reject(BUSY));
        // done 은 0 아래로 내려가지 않는다.
        let mut free = WorkFrameCap::new(t0);
        free.done();
        for _ in 0..PENDING_MAX {
            assert_eq!(free.admit(t0), Verdict::Pass);
        }
        assert_eq!(free.admit(t0), Verdict::Reject(BUSY));
    }

    #[test]
    fn keeps_refusing_then_closes_and_the_window_forgets() {
        let t0 = Instant::now();
        let mut cap = WorkFrameCap::new(t0);
        for _ in 0..BURST {
            cap.admit(t0);
            cap.done();
        }
        for _ in 0..STRIKES_MAX {
            assert_eq!(cap.admit(t0), Verdict::Reject(RATE_LIMITED));
        }
        assert_eq!(cap.admit(t0), Verdict::Close);
        assert_eq!(cap.admit(t0), Verdict::Close);
        assert!(!cap.idle(t0));
        // 창이 지나면 거절 기록을 잊는다.
        let t1 = t0 + STRIKE_WINDOW;
        assert!(cap.idle(t1));
        assert_eq!(cap.admit(t1), Verdict::Pass);
    }

    #[test]
    fn metrics_carry_fixed_labels_only() {
        let mut out = String::new();
        render(&mut out);
        assert!(
            out.contains("harkroom_operator_work_frames_rejected_total{reason=\"rate_limited\"} ")
        );
        assert!(out.contains("harkroom_operator_work_frames_rejected_total{reason=\"busy\"} "));
        assert!(out.contains("\nharkroom_operator_work_frame_closes_total "));
    }
}
