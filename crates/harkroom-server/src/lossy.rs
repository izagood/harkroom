//! 잃어도 되는 쓰기 전용 연결 — 측정, 접속 상태, 기기·허브의 마지막 시각, 토큰 사용 시각, 이벤트 정리.
//!
//! 이 쓰기가 글·턴과 같은 쓰기 풀을 쓰면, 디스크 저장이 느릴 때 풀을 함께 채워 요청이 연결을 못 얻는다. 그래서 작은 풀로 떼고,
//! 그 풀의 연결에만 `synchronous_commit=off` 를 건다 — 커밋이 디스크 저장을 기다리지 않는다. DB 가 비정상 종료되면 마지막 1초 안팎의
//! 이 쓰기를 잃을 수 있지만 데이터가 깨지지는 않는다. 뒤에 온 보통 커밋은 앞의 이 쓰기까지 함께 저장한다(WAL 은 순서대로 저장된다).
//!
//! **여기로 보내도 되는 것**: 잃으면 다음 회차가 다시 쓰거나(접속 상태·시각·정리), 없어도 동작이 같은 것(측정). 글·받은함·임대·위임·
//! 감사·스레드 잡기·세션 사본·검색 표는 보내지 않는다. 부르는 쪽은 요청을 붙잡지 않는 자리(`tokio::spawn`·루프)여야 한다.
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::OnceLock;
use std::time::Duration;

/// 풀 크기(파드당). 커밋이 저장을 기다리지 않아 하나로도 돈다 — 한 문장이 행 잠금에 걸렸을 때 나머지가 지나갈 몫으로 하나 더 둔다.
pub const CONNECTIONS: u32 = 2;

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 쓰기 역할 주소로 풀을 연다. 평소 0 개로 시작하고, 차 있으면 쓰기 풀과 같이 3초까지 기다린다(기다리는 것은 요청이 아니다).
pub async fn open(url: &str) -> Result<PgPool, sqlx::Error> {
    let options =
        crate::db_trace::options(url, "hk-lossy")?.options([("synchronous_commit", "off")]);
    crate::db_trace::with_work(
        PgPoolOptions::new()
            .max_connections(CONNECTIONS)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(3)),
        "hk-lossy",
    )
    .connect_with(options)
    .await
}

/// 이 풀을 쓰기 시작한다(프로세스에 한 번).
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 잃어도 되는 쓰기가 쓸 풀. 켜지지 않았으면(못 열었거나 시험·도구) 부르는 쪽의 풀 그대로다.
pub fn pool_or(write: &PgPool) -> &PgPool {
    POOL.get().unwrap_or(write)
}
