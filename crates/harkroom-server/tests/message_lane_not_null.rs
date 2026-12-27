//! CL-9 N3 — 글의 칸(`message.lane`)이 NOT NULL·기본값 `human` 인지(마이그레이션 242) 실제 스키마에서 본다.
//! - 칸을 적지 않은 INSERT 는 실패하지 않고 `human` 으로 들어간다(칸을 싣지 않는 길이 생겨도 글 쓰기가 깨지지 않는다).
//! - 칸을 null 로 넣거나 고치면 거절된다.
//! - DB 안에서 글을 넣는 함수(233·234 `bg_round_*` 등)는 모두 칸을 싣는다.
//! - 242 는 칸이 빈 글이 남아 있으면 바꾸지 않고 분명한 오류로 멈추고, 채운 뒤 다시 돌리면 된다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use sqlx::PgPool;

const M242: &str = include_str!("../migrations/242_message_lane_not_null.sql");

async fn one(pool: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 칸을 적지 않고 글을 넣는다(칸을 싣지 않는 길).
async fn say(pool: &PgPool, ch: &str, author: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', $3) returning id::text",
    )
    .bind(ch)
    .bind(author)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn lane_of(pool: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("select lane from message where id = $1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn nullable(pool: &PgPool) -> (bool, Option<String>) {
    sqlx::query_as(
        "select is_nullable = 'YES', column_default from information_schema.columns \
         where table_schema = current_schema() and table_name = 'message' and column_name = 'lane'",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

fn sqlstate(e: &sqlx::Error) -> String {
    e.as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()))
        .unwrap_or_default()
}

#[tokio::test]
async fn lane_is_never_null_and_defaults_to_human() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    let (is_null, default) = nullable(&db).await;
    assert!(!is_null, "lane 은 NOT NULL 이어야 한다");
    assert!(
        default.as_deref().is_some_and(|d| d.contains("'human'")),
        "lane 기본값: {default:?}"
    );

    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "nn_person").await;
    let agent = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "nn_agent",
    )
    .await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "lane-not-null",
    )
    .await;

    // 칸을 싣지 않는 INSERT 는 글 쓰기 실패가 아니라 사람 칸(숨기지 않는 쪽)이다 — 사람 글·에이전트 글·시스템 줄 모두.
    for (who, kind) in [(&person, "user"), (&agent, "user"), (&agent, "system")] {
        let id = say(&db, &ch, who, kind).await;
        assert_eq!(lane_of(&db, &id).await.as_deref(), Some("human"), "{kind}");
    }

    // 칸을 null 로 넣거나 고치면 거절된다(23502 not_null_violation).
    let e = sqlx::query(
        "insert into message(channel_id, author_id, body, kind, lane) values ($1::uuid, $2::uuid, 'x', 'user', null)",
    )
    .bind(&ch)
    .bind(&person)
    .execute(&db)
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&e), "23502", "{e}");
    let id = say(&db, &ch, &person, "user").await;
    let e = sqlx::query("update message set lane = null where id = $1::uuid")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&e), "23502", "{e}");

    // DB 안에서 글을 넣는 함수는 모두 칸을 싣는다 — 칸 없는 INSERT 를 새로 들이면 기본값 `human` 으로 조용히 들어가니 여기서 막는다.
    let bare: Vec<String> = sqlx::query_scalar(
        "select p.proname::text from pg_proc p join pg_namespace n on n.oid = p.pronamespace \
         where n.nspname = current_schema() \
           and p.prosrc ~* 'insert\\s+into\\s+(public\\.)?message\\s*\\(' \
           and not exists (select 1 from regexp_matches(p.prosrc, 'insert\\s+into\\s+(?:public\\.)?message\\s*\\(([^)]*)\\)', 'gi') r \
                           where r[1] ~* '\\mlane\\M') \
         order by 1",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert!(bare.is_empty(), "칸 없이 글을 넣는 DB 함수: {bare:?}");
    let with_lane: i64 = sqlx::query_scalar(
        "select count(*) from pg_proc p join pg_namespace n on n.oid = p.pronamespace \
         where n.nspname = current_schema() and p.prosrc ~* 'insert\\s+into\\s+(public\\.)?message\\s*\\('",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(
        with_lane >= 1,
        "bg_round 함수가 안 보인다 — 위 검사가 헛돈다"
    );
}

/// 242 를 다시 돌려 본다 — 칸이 빈 글이 남아 있으면 아무것도 바꾸지 않고 분명한 오류(23514)로 멈추고, 채운 뒤에는 통과한다.
#[tokio::test]
async fn migration_stops_while_posts_without_lane_remain() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    // 242 앞의 스키마(224~241)로 되돌린다.
    sqlx::query(
        "alter table message alter column lane drop not null, alter column lane drop default",
    )
    .execute(&db)
    .await
    .unwrap();
    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "nn_old").await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "lane-not-null-old",
    )
    .await;
    let a = say(&db, &ch, &person, "user").await;
    let b = say(&db, &ch, &person, "user").await;
    assert_eq!(lane_of(&db, &a).await, None);

    // 실행기처럼 한 트랜잭션으로 돌린다.
    let mut tx = db.begin().await.unwrap();
    let e = sqlx::raw_sql(sqlx::AssertSqlSafe(M242))
        .execute(&mut *tx)
        .await
        .unwrap_err();
    tx.rollback().await.unwrap();
    assert_eq!(sqlstate(&e), "23514", "{e}");
    let msg = e.to_string();
    assert!(msg.contains("2 message rows still have no lane"), "{msg}");
    assert!(msg.contains("message_lane_backfill"), "{msg}");
    // 멈췄으니 아무것도 바뀌지 않았다.
    assert_eq!(nullable(&db).await, (true, None));

    // 241 로 채운 뒤에는 통과한다.
    let n: i32 = sqlx::query_scalar("select message_lane_backfill()")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(n >= 2, "241 이 고친 글: {n}");
    let left: i64 = sqlx::query_scalar("select count(*) from message where lane is null")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(left, 0, "241 이 칸을 다 채우지 못했다");
    assert_eq!(lane_of(&db, &b).await.as_deref(), Some("human"));
    let mut tx = db.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(M242))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (is_null, default) = nullable(&db).await;
    assert!(!is_null);
    assert!(default.as_deref().is_some_and(|d| d.contains("'human'")));
}
