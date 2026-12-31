//! 312 — 새 DB 는 처음부터 검색 표로 찾고 옛 색인이 없다. 글이 있는 DB 는 색인도 검색 길도 그대로다.
//! 시험마다 빈 DB 를 만들어 진짜 마이그레이션 파일을 돌린다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh`).
use harkroom_server::core::mcp::search::{Binds, Source, fetch_rows};
use harkroom_server::core::search_table::{
    enable, not_ready, source, table_by_default, use_source,
};
use harkroom_server::loops::message_search::{copy_batch, sweep, worker_enabled};
use harkroom_server::migrate::{self, MIGRATION_FILES};
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, PgPool};
use std::str::FromStr;
use std::time::{Duration, Instant};

const FILE: &str = "312_message_search_fresh.sql";
const OLD: [&str; 2] = ["message_body_trgm_idx", "message_search_idx"];
const NEW: [&str; 2] = ["message_search_body_trgm_idx", "message_search_tsv_idx"];

struct Db {
    admin: PgPool,
    pool: PgPool,
    opts: PgConnectOptions,
    name: String,
}

/// 빈 DB 에 `FILE` 만 빼고 전부 돌린다 — 뒤 번호가 먼저 적용된 DB 에서도 `FILE` 이 돌아야 한다.
async fn before() -> Option<Db> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let name = format!(
        "msf_{}",
        hex::encode(getrandom::u64().unwrap().to_be_bytes())
    );
    sqlx::query(sqlx::AssertSqlSafe(format!("create database {name}")))
        .execute(&admin)
        .await
        .unwrap();
    let opts = PgConnectOptions::from_str(&url).unwrap().database(&name);
    let pool = PgPool::connect_with(opts.clone()).await.unwrap();
    let db = Db {
        admin,
        pool,
        opts,
        name,
    };
    db.migrate(|n| n != FILE).await;
    Some(db)
}

impl Db {
    async fn migrate(&self, pick: impl Fn(&str) -> bool) -> Vec<String> {
        let files: Vec<_> = MIGRATION_FILES
            .iter()
            .copied()
            .filter(|(n, _)| pick(n))
            .collect();
        let mut c = self.opts.connect().await.unwrap();
        migrate::run(&mut c, &files, Duration::from_secs(30), &|_| {})
            .await
            .unwrap()
    }

    async fn exec(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }

    /// 계정·채널 하나와 글 하나.
    async fn first_message(&self) {
        self.exec(
            "insert into account(handle, display_name, kind, login_id) values ('msf', 'msf', 'human', 'msf'); \
             insert into channel(name, kind, visibility, created_by) select 'msf', 'standard', 'public', id from account where handle = 'msf'; \
             insert into message(channel_id, author_id, body, kind) select c.id, c.created_by, 'compass one', 'user' from channel c where c.name = 'msf'",
        )
        .await;
    }

    /// 쓸 수 있는 검색 색인들의 (이름, oid) — oid 가 같으면 다시 만들지 않은 것이다.
    async fn indexes(&self) -> Vec<(String, i64)> {
        sqlx::query_as(
            "select c.relname::text, c.oid::bigint from pg_index i join pg_class c on c.oid = i.indexrelid \
              where c.relname = any($1) and i.indisvalid order by 1",
        )
        .bind([OLD, NEW].concat())
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn names(&self) -> Vec<String> {
        self.indexes().await.into_iter().map(|(n, _)| n).collect()
    }

    /// 서버의 기동과 같은 차례로 스위치를 푼다. 뒤쪽 작업을 띄우는지도 돌려준다.
    async fn boot(&self, read: Option<&str>, worker: Option<&str>) -> (Source, bool) {
        use_source(Source::Message);
        let by_default = table_by_default(&self.pool).await;
        let worker = worker_enabled(worker, by_default);
        enable(&self.pool, read, worker, by_default).await;
        (source(), worker)
    }

    async fn found(&self, query: &str) -> usize {
        let me: String = sqlx::query_scalar("select id::text from account where handle = 'msf'")
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let b = Binds {
            query,
            me: &me,
            channel: None,
            thread: None,
            offset: 0,
            authors: None,
            after: None,
            before: None,
            has_attachment: None,
            recent: false,
        };
        fetch_rows(&self.pool, &b).await.unwrap().len()
    }

    async fn drop(self) {
        self.pool.close().await;
        let sql = format!("drop database {} with (force)", self.name);
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_new_database_searches_the_table_from_the_start() {
    let Some(db) = before().await else { return };
    assert_eq!(db.names().await, OLD);
    assert_eq!(db.migrate(|n| n == FILE).await, [FILE]);
    assert_eq!(db.names().await, NEW);
    assert_eq!(not_ready(&db.pool).await.unwrap(), Vec::<String>::new());
    assert_eq!(db.boot(None, None).await, (Source::Table, true));
    assert_eq!(db.boot(Some(""), Some("")).await, (Source::Table, true));

    // 색인되기 전에도(대기줄), 색인된 뒤에도 찾는다.
    db.first_message().await;
    assert_eq!(db.found("compass").await, 1);
    let done = sweep(&db.pool, Duration::ZERO, Duration::from_secs(60)).await;
    assert_eq!(done.unwrap(), 1);
    assert_eq!(db.found("compass").await, 1);
    assert_eq!(db.found("ompas").await, 1);

    // 스위치에 적은 값이 이긴다 — 옛 검색은 색인이 없어도 같은 답을 낸다.
    assert_eq!(db.boot(Some("message"), None).await.0, Source::Message);
    assert_eq!(db.found("compass").await, 1);
    // 작업을 끄면 새 표로 찾지 않는다.
    assert_eq!(db.boot(None, Some("off")).await, (Source::Message, false));
    db.drop().await;
}

/// 옛 색인으로 찾는 DB. 다른 연결이 글을 쓰는 중이어도 마이그레이션이 기다리지 않는다(`message` 를 막는 잠금이 없다).
#[tokio::test]
async fn a_database_on_the_old_search_keeps_its_indexes() {
    let Some(db) = before().await else { return };
    db.first_message().await;
    let old = db.indexes().await;
    let mut writing = db.pool.begin().await.unwrap();
    sqlx::query("update message set body = 'compass two'")
        .execute(&mut *writing)
        .await
        .unwrap();
    let started = Instant::now();
    assert_eq!(db.migrate(|n| n == FILE).await, [FILE]);
    // 잠금 시한이 5초다 — 그보다 빨리 끝났으면 기다리지 않은 것이다.
    assert!(started.elapsed() < Duration::from_secs(4));
    writing.commit().await.unwrap();

    assert_eq!(db.indexes().await, old);
    assert_eq!(db.names().await, OLD);
    assert_eq!(db.boot(None, None).await, (Source::Message, false));
    assert_eq!(db.found("compass").await, 1);
    db.drop().await;
}

/// 손으로 옮기고 옛 색인을 지운 DB(`docs/operations.md` 14절).
#[tokio::test]
async fn a_database_that_already_dropped_them_is_left_alone() {
    let Some(db) = before().await else { return };
    db.first_message().await;
    while copy_batch(&db.pool, 100).await.unwrap().is_some() {}
    db.exec(
        "create index message_search_body_trgm_idx on message_search using gin (lower(body) gin_trgm_ops) with (fastupdate = off); \
         create index message_search_tsv_idx on message_search using gin (search) with (fastupdate = off); \
         drop index message_body_trgm_idx; drop index message_search_idx",
    )
    .await;
    let moved = db.indexes().await;
    assert_eq!(db.migrate(|n| n == FILE).await, [FILE]);
    assert_eq!(db.indexes().await, moved);
    assert_eq!(db.names().await, NEW);
    assert_eq!(
        db.boot(Some("table"), Some("on")).await,
        (Source::Table, true)
    );
    assert_eq!(db.found("compass").await, 1);
    // 스위치를 빼면 옛 검색으로 돌아간다.
    assert_eq!(db.boot(None, Some("on")).await, (Source::Message, true));
    assert_eq!(db.found("compass").await, 1);
    db.drop().await;
}

/// 마이그레이션이 도는 순간 옛 판 서버가 첫 글을 쓰고 있었다 — 커밋을 기다렸다가 다시 보고 그대로 둔다.
#[tokio::test]
async fn a_first_message_in_flight_keeps_the_old_indexes() {
    let Some(db) = before().await else { return };
    db.first_message().await;
    db.exec("create table held as select channel_id, author_id from message; delete from message")
        .await;
    let mut writing = db.pool.begin().await.unwrap();
    sqlx::query("insert into message(channel_id, author_id, body, kind) select channel_id, author_id, 'compass', 'user' from held")
        .execute(&mut *writing)
        .await
        .unwrap();
    let commit = async {
        let waiting =
            "select count(*) from pg_locks where relation = 'message'::regclass and not granted";
        for _ in 0..200 {
            let n: i64 = sqlx::query_scalar(waiting)
                .fetch_one(&db.pool)
                .await
                .unwrap();
            if n > 0 {
                writing.commit().await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the migration did not wait for the writer");
    };
    let (ran, ()) = tokio::join!(db.migrate(|n| n == FILE), commit);
    assert_eq!(ran, [FILE]);
    assert_eq!(db.names().await, OLD);
    assert_eq!(db.boot(None, None).await, (Source::Message, false));
    assert_eq!(db.found("compass").await, 1);
    db.drop().await;
}
