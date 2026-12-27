//! 검색 트랜잭션이 맞춤 계획(custom plan)을 강제하는지 본다(`core::mcp::search::SEARCH_TX_SETUP`).
//!
//! sqlx 는 검색 문장을 연결마다 prepared 로 재사용한다. PG 는 같은 문장을 다섯 번 돌린 뒤 generic plan 으로 바꿀 수 있고, 바뀌면
//! 그 연결에서 계속 쓴다 — generic plan 에선 `char_length($1) >= 3`·`$n is null or …` 술어가 값으로 접히지 않아 느려진다.
//! 그래서 연결이 이미 generic 으로 기운 상태(세션 `plan_cache_mode = force_generic_plan`)를 만들어 두고 실제 검색 길(`fetch_rows`)을
//! 다섯 번 넘게 돌린 뒤 `pg_prepared_statements` 의 계획 횟수를 센다. 설정을 빼면 generic 횟수가 늘어 여기서 빨개진다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::mcp::search::{Binds, Source, fetch_rows, sql};
use sqlx::Executor;
use sqlx::postgres::PgPoolOptions;

const RUNS: i64 = 8;

#[tokio::test]
async fn search_keeps_custom_plan_on_reused_prepared_statement() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 연결 하나 — prepared statement 와 그 계획 횟수는 세션마다 따로다.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|c, _| {
            Box::pin(async move {
                c.execute("set plan_cache_mode = force_generic_plan")
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();

    let me = "00000000-0000-4000-8000-000000000001";
    let ch = "00000000-0000-4000-8000-000000000002";
    // 2글자 낱말·채널 범위 — generic plan 에서 가장 손해 보는 모양.
    for _ in 0..RUNS {
        let b = Binds {
            query: "검색",
            me,
            channel: Some(ch),
            thread: None,
            offset: 0,
            authors: None,
            after: None,
            before: None,
            has_attachment: None,
            recent: false,
        };
        fetch_rows(&pool, &b).await.unwrap();
    }

    let (generic, custom): (i64, i64) = sqlx::query_as(
        "select generic_plans, custom_plans from pg_prepared_statements where statement = $1",
    )
    .bind(sql(false, Source::Message))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(generic, 0, "검색 문장이 generic plan 으로 돌았다");
    assert!(custom >= RUNS, "맞춤 계획 {custom}회 < {RUNS}");

    // 트랜잭션 범위 설정이라 풀로 돌아간 연결에는 남지 않는다.
    let (mode, timeout): (String, String) = sqlx::query_as(
        "select current_setting('plan_cache_mode'), current_setting('statement_timeout')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mode, "force_generic_plan");
    assert_ne!(timeout, "5s");
}
