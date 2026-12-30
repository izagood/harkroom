//! 무거운 읽기의 자리 — 스레드 글 목록·받은함·검색이 읽기 풀을 다 쥐지 못하게 동시에 도는 수를 묶는다.
//!
//! 읽기 풀(`READ_POOL_CONNECTIONS`)은 로그인·기기 확인도 함께 쓴다. 무거운 조회가 풀을 다 쥐면 뒤에 온 확인까지 연결을 못 얻어
//! `pool timed out` 으로 실패한다. 자리는 **연결을 빌리기 전에** 잡는다 — 차례를 기다리는 조회는 DB 연결을 쥐지 않는다.
//!
//! | 자리 | 수 | 누가 |
//! |---|---|---|
//! | [`LIST_CONCURRENCY`] | 2 | 스레드 글 목록 + 받은함([`conn`]) |
//! | `search::SEARCH_CONCURRENCY` | 2 | 검색([`seat_with`]) |
//! | [`HEAVY_CONCURRENCY`] | 2 | 위 둘의 합 |
//! | [`POLL_CONCURRENCY`] | 1 | 에이전트의 `inbox.poll` 만([`poll_conn`]) — 비어 있으면 위의 자리도 쓴다 |
//! | [`SEATED_MAX`] | 3 | 전부 — 풀 크기보다 작다(`main.rs` 의 컴파일 검사) |
//!
//! - 자리 하나는 연결 하나다. 둘은 [`SeatedConn`] 으로 묶여 있고, 자리는 연결이 풀에 돌아간 **뒤에** 난다.
//! - 자리를 쥔 채 또 잡지 않는다(서로 기다린다) — 그래서 여러 조회를 잇는 라우트가 아니라 조회 함수마다 잡는다.
//!   순서는 늘 「갈래 자리 → 합 자리」다.
//! - 갈래 자리는 합과 수가 같아도 둔다 — 합 자리의 줄에 한 갈래가 그 수만큼만 서서, 다른 갈래가 긴 줄 뒤에 서지 않는다.
//! - [`WAIT`] 안에 자리가 안 나면 [`busy`] 오류로 끝난다. REST 는 503(`retry-after`)으로 답한다(`directory::internal`).
use sqlx::pool::PoolConnection;
use sqlx::{PgConnection, PgPool, Postgres};
use std::ops::{Deref, DerefMut};
use std::time::Duration;
use tokio::sync::{Semaphore, SemaphorePermit};

/// 스레드 글 목록과 받은함이 동시에 도는 수(파드당).
pub const LIST_CONCURRENCY: usize = 2;
/// 검색까지 더한 무거운 읽기 전체가 동시에 도는 수(파드당).
pub const HEAVY_CONCURRENCY: usize = 2;
/// 에이전트의 폴만 쓰는 자리(파드당) — 목록·검색이 제 자리를 다 써도 폴은 돈다.
pub const POLL_CONCURRENCY: usize = 1;
/// 자리를 잡고 도는 읽기가 쥐는 연결의 최대(파드당). 읽기 풀에서 이만큼을 뺀 연결은 인증 등 가벼운 읽기의 몫이다.
pub const SEATED_MAX: usize = HEAVY_CONCURRENCY + POLL_CONCURRENCY;
/// 자리를 기다리는 시한 — 앱의 읽기 시한(데스크톱 20초)보다 짧게 두어, 앱이 먼저 끊고 다시 보내 줄이 불어나지 않게 한다.
pub const WAIT: Duration = Duration::from_secs(8);

static LIST: Semaphore = Semaphore::const_new(LIST_CONCURRENCY);
static HEAVY: Semaphore = Semaphore::const_new(HEAVY_CONCURRENCY);
static POLL: Semaphore = Semaphore::const_new(POLL_CONCURRENCY);

/// 연결을 빌릴 차례. [`Seat::conn`] 으로 연결과 묶는다.
#[must_use]
pub struct Seat {
    _first: SemaphorePermit<'static>,
    _second: Option<SemaphorePermit<'static>>,
}

impl Seat {
    /// 이 자리로 연결을 빌린다.
    pub async fn conn(self, pool: &PgPool) -> Result<SeatedConn, sqlx::Error> {
        let conn = pool.acquire().await?;
        Ok(SeatedConn {
            conn,
            seat: Some(self),
        })
    }
}

/// 자리와 그 자리로 빌린 연결. 버리면 연결을 풀에 돌려주고, 다 돌아간 뒤에 자리를 낸다.
#[must_use]
pub struct SeatedConn {
    conn: PoolConnection<Postgres>,
    seat: Option<Seat>,
}

impl Deref for SeatedConn {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        &self.conn
    }
}

impl DerefMut for SeatedConn {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.conn
    }
}

impl Drop for SeatedConn {
    fn drop(&mut self) {
        let seat = self.seat.take();
        let back = self.conn.return_to_pool();
        tokio::spawn(async move {
            back.await;
            drop(seat);
        });
    }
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

/// 검색의 자리 — 자기 갈래 자리(`own`)에 합 자리를 더한다. 시한은 부르는 쪽이 건다.
pub(crate) async fn seat_with(own: SemaphorePermit<'static>) -> Option<Seat> {
    let total = HEAVY.acquire().await.ok()?;
    Some(Seat {
        _first: total,
        _second: Some(own),
    })
}

async fn list_seat() -> Option<Seat> {
    seat_with(LIST.acquire().await.ok()?).await
}

/// 폴 자리를 먼저 보고, 차 있으면 목록 자리와 함께 기다려 먼저 나는 쪽을 쓴다.
async fn poll_seat() -> Option<Seat> {
    tokio::select! {
        biased;
        p = POLL.acquire() => Some(Seat { _first: p.ok()?, _second: None }),
        s = list_seat() => s,
    }
}

async fn within(
    wait: Duration,
    seat: impl Future<Output = Option<Seat>>,
) -> Result<Seat, sqlx::Error> {
    match tokio::time::timeout(wait, seat).await {
        Ok(Some(s)) => Ok(s),
        _ => Err(busy()),
    }
}

/// 스레드 글 목록·받은함 조회 하나의 자리와 연결. 자리는 [`WAIT`] 까지 기다린다.
pub async fn conn(pool: &PgPool) -> Result<SeatedConn, sqlx::Error> {
    within(WAIT, list_seat()).await?.conn(pool).await
}

/// 에이전트의 `inbox.poll` 조회 하나의 자리와 연결.
pub async fn poll_conn(pool: &PgPool) -> Result<SeatedConn, sqlx::Error> {
    within(WAIT, poll_seat()).await?.conn(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 자리가 차면 시한 뒤 `busy` 로 끝나고, 기다리다 끝난 조회는 자리를 남기지 않는다. 503 으로 답한다.
    /// 목록이 자리를 다 써도 폴은 제 자리로 돌고, 폴이 더 오면 빈 목록 자리를 쓴다.
    #[tokio::test]
    async fn full_gate_ends_busy_and_frees_up() {
        let short = Duration::from_millis(50);
        let mut held = vec![];
        for _ in 0..LIST_CONCURRENCY {
            held.push(within(short, list_seat()).await.unwrap());
        }
        let e = within(short, list_seat()).await.err().expect("busy");
        assert!(is_busy(&e));
        assert!(!is_busy(&sqlx::Error::PoolTimedOut));
        assert_eq!(crate::db_trace::kind(&e), "read_gate");
        let r = crate::directory::internal(e);
        assert_eq!(r.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert!(r.headers().contains_key("retry-after"));

        let poll = within(short, poll_seat()).await.unwrap();
        assert!(within(short, poll_seat()).await.is_err());
        held.pop();
        let second = within(short, poll_seat()).await.unwrap();
        assert_eq!(HEAVY.available_permits(), 0);

        drop((held, poll, second));
        assert!(within(short, list_seat()).await.is_ok());
        assert_eq!(LIST.available_permits(), LIST_CONCURRENCY);
        assert_eq!(HEAVY.available_permits(), HEAVY_CONCURRENCY);
        assert_eq!(POLL.available_permits(), POLL_CONCURRENCY);
    }
}
