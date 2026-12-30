//! 무거운 읽기의 자리 — 스레드 글 목록·받은함·검색이 읽기 풀을 다 쥐지 못하게 동시에 도는 수를 묶는다.
//!
//! 읽기 풀(`READ_POOL_CONNECTIONS`)은 로그인·기기 확인도 함께 쓴다. 무거운 조회가 풀을 다 쥐면 뒤에 온 확인까지 연결을 못 얻어
//! `pool timed out` 으로 실패한다. 자리는 **연결을 빌리기 전에** 잡는다 — 차례를 기다리는 조회는 DB 연결을 쥐지 않는다.
//!
//! | 자리 | 수 | 누가 |
//! |---|---|---|
//! | [`LIST_CONCURRENCY`] | 2 | 스레드 글 목록 + 받은함([`enter`]) |
//! | `search::SEARCH_CONCURRENCY` | 2 | 검색 |
//! | [`HEAVY_CONCURRENCY`] | 3 | 위 둘의 합([`enter_total`]) — 풀 크기보다 작다(`main.rs` 의 컴파일 검사) |
//!
//! - 자리 하나는 연결을 한 번에 하나만 쓴다. 자리를 쥔 채 [`enter`] 를 또 부르지 않는다(서로 기다린다) — 그래서 여러 조회를 잇는
//!   라우트가 아니라 조회 함수마다 잡는다. 순서는 늘 「갈래 자리 → 합 자리」다.
//! - [`WAIT`] 안에 자리가 안 나면 [`busy`] 오류로 끝난다. REST 는 503(`retry-after`)으로 답한다(`directory::internal`).
use std::time::Duration;
use tokio::sync::{Semaphore, SemaphorePermit};

/// 스레드 글 목록과 받은함이 동시에 도는 수(파드당).
pub const LIST_CONCURRENCY: usize = 2;
/// 검색까지 더한 무거운 읽기 전체가 동시에 도는 수(파드당). 읽기 풀에서 이만큼을 뺀 연결은 인증 등 가벼운 읽기의 몫이다.
pub const HEAVY_CONCURRENCY: usize = 3;
/// 자리를 기다리는 시한 — 앱의 읽기 시한(데스크톱 20초)보다 짧게 두어, 앱이 먼저 끊고 다시 보내 줄이 불어나지 않게 한다.
pub const WAIT: Duration = Duration::from_secs(8);

static LIST: Semaphore = Semaphore::const_new(LIST_CONCURRENCY);
static HEAVY: Semaphore = Semaphore::const_new(HEAVY_CONCURRENCY);

/// 쥐고 있는 동안 자리를 차지한다. 버리면 돌려준다.
#[must_use]
pub struct Seat {
    _total: SemaphorePermit<'static>,
    _list: SemaphorePermit<'static>,
}

#[derive(Debug)]
struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("too many heavy reads running")
    }
}

impl std::error::Error for Busy {}

/// 자리가 나지 않았다는 오류 — 조회 함수들이 `sqlx::Error` 를 돌려주므로 그 꼴로 낸다.
fn busy() -> sqlx::Error {
    sqlx::Error::Io(std::io::Error::other(Busy))
}

/// 자리를 못 얻어 끝난 조회인가.
pub fn is_busy(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Io(io) if io.get_ref().is_some_and(|i| i.is::<Busy>()))
}

/// 합 자리만 — 자기 갈래 자리를 이미 쥔 검색이 쓴다.
pub(crate) async fn enter_total() -> Option<SemaphorePermit<'static>> {
    HEAVY.acquire().await.ok()
}

/// 스레드 글 목록·받은함 조회 하나의 자리. [`WAIT`] 까지 기다린다.
pub async fn enter() -> Result<Seat, sqlx::Error> {
    enter_within(WAIT).await
}

async fn enter_within(wait: Duration) -> Result<Seat, sqlx::Error> {
    let both = async {
        let list = LIST.acquire().await.ok()?;
        let total = enter_total().await?;
        Some(Seat {
            _total: total,
            _list: list,
        })
    };
    match tokio::time::timeout(wait, both).await {
        Ok(Some(s)) => Ok(s),
        _ => Err(busy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 자리가 차면 시한 뒤 `busy` 로 끝나고, 기다리다 끝난 조회는 자리를 남기지 않는다. 503 으로 답한다.
    #[tokio::test]
    async fn full_gate_ends_busy_and_frees_up() {
        let short = Duration::from_millis(50);
        let mut held = vec![];
        for _ in 0..LIST_CONCURRENCY {
            held.push(enter().await.unwrap());
        }
        // 목록이 제 몫을 다 써도 합 자리는 남는다 — 검색 하나는 돈다.
        assert_eq!(
            HEAVY.available_permits(),
            HEAVY_CONCURRENCY - LIST_CONCURRENCY
        );
        let e = enter_within(short).await.err().expect("busy");
        assert!(is_busy(&e));
        assert!(!is_busy(&sqlx::Error::PoolTimedOut));
        assert_eq!(crate::db_trace::kind(&e), "read_gate");
        let r = crate::directory::internal(e);
        assert_eq!(r.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert!(r.headers().contains_key("retry-after"));
        drop(held);
        assert!(enter_within(short).await.is_ok());
        assert_eq!(LIST.available_permits(), LIST_CONCURRENCY);
        assert_eq!(HEAVY.available_permits(), HEAVY_CONCURRENCY);
    }
}
