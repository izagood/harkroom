//! 검색 표(298)와 뒤쪽 작업·복사 도구. 글은 SQL 로 바로 쓴다 — 대기줄을 모르는 옛 판 서버가 쓴 것과 같다.
//! 작업은 운영과 같은 권한만 가진 쓰기 역할로 돈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh`).
use harkroom_server::loops::message_search::{
    COPY_PRIVILEGES, COPY_READ_SQL, MAX_ATTEMPTS, PRIVILEGES, Step, backlog, copy_batch, step,
    sweep,
};
use harkroom_server::write::missing_in;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::time::{Duration, Instant};

mod common;

const NOW: Duration = Duration::ZERO;
const LONG: Duration = Duration::from_secs(60);

struct Db {
    admin: PgPool,
    write: PgPool,
    author: String,
    channel: String,
}

async fn db() -> Option<Db> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    common::old_search::restore(&admin).await;
    let write = PgPoolOptions::new()
        .max_connections(6)
        .connect(&std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").expect("write url"))
        .await
        .unwrap();
    let author = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ('ms', 'ms', 'human', 'ms') returning id::text",
        &[],
    )
    .await;
    let channel = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ('ms', 'standard', 'public', $1::uuid) returning id::text",
        &[&author],
    )
    .await;
    Some(Db {
        admin,
        write,
        author,
        channel,
    })
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

impl Db {
    async fn post(&self, body: &str, kind: &str) -> String {
        one(
            &self.write,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3, $4) returning id::text",
            &[&self.channel, &self.author, body, kind],
        )
        .await
    }

    async fn edit(&self, id: &str, body: &str) {
        exec(
            &self.write,
            "update message set body = $2 where id = $1::uuid",
            &[id, body],
        )
        .await;
    }

    async fn indexed(&self, id: &str) -> Option<String> {
        sqlx::query_scalar("select body from message_search where message_id = $1::uuid")
            .bind(id)
            .fetch_optional(&self.admin)
            .await
            .unwrap()
    }

    async fn waiting(&self) -> i64 {
        backlog(&self.write).await.unwrap().0
    }

    async fn drain(&self) {
        sweep(&self.write, NOW, LONG).await.unwrap();
        assert_eq!(self.waiting().await, 0);
    }

    /// 검색 대상인 글과 검색 표가 줄마다 같은가 — 빠진 글·남은 글·옛 본문·다른 검색 값이 0이다.
    async fn assert_same(&self) {
        let wrong: i64 = sqlx::query_scalar(
            "select count(*) from (select id, body, search from message \
                where deleted_at is null and kind not in ('progress', 'wake')) m \
             full join message_search s on s.message_id = m.id \
             where m.id is null or s.message_id is null or m.body <> s.body or m.search <> s.search",
        )
        .fetch_one(&self.admin)
        .await
        .unwrap();
        assert_eq!(wrong, 0);
    }

    /// 검색 표에 쓸 때마다 도는 시험용 트리거 — 느린 색인과 실패를 흉내 낸다.
    async fn on_index(&self, function: &'static str) {
        exec(&self.admin, function, &[]).await;
        exec(
            &self.admin,
            "create trigger ms_test before insert or update on message_search for each row execute function ms_test()",
            &[],
        )
        .await;
    }
}

const SLOW: &str = "create function ms_test() returns trigger language plpgsql as \
    $$ begin if new.body like 'slow%' then perform pg_sleep(3); end if; return new; end $$";
const POISON: &str = "create function ms_test() returns trigger language plpgsql as \
    $$ begin if new.body like 'poison%' then raise exception 'no'; end if; return new; end $$";

/// 색인 중인 트랜잭션이 잠금을 쥘 때까지 기다린다.
async fn until_indexing(db: &Db) {
    for _ in 0..100 {
        let sleeping: i64 = sqlx::query_scalar(
            "select count(*) from pg_stat_activity where datname = current_database() and wait_event = 'PgSleep'",
        )
        .fetch_one(&db.admin)
        .await
        .unwrap();
        if sleeping > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("indexing did not start");
}

#[tokio::test]
async fn posts_edits_and_deletes_reach_the_search_table() {
    let Some(db) = db().await else { return };
    assert!(
        missing_in(&db.write, &[PRIVILEGES, COPY_PRIVILEGES].concat(), &[])
            .await
            .unwrap()
            .is_empty()
    );
    // 글을 쓰는 역할에 대기줄 넣기 권한이 없어도 글 저장은 된다(트리거가 SECURITY DEFINER).
    assert_eq!(
        missing_in(&db.write, &[("message_search_queue", "INSERT")], &[])
            .await
            .unwrap()
            .len(),
        1
    );
    let a = db.post("hello world", "user").await;
    let b = db.post("second", "system").await;
    let c = db.post("third", "user").await;
    for kind in ["progress", "wake"] {
        db.post("not searched", kind).await;
    }
    assert_eq!(db.waiting().await, 3);
    db.drain().await;
    db.assert_same().await;

    // 검색과 상관없는 칸을 고치면 줄이 서지 않는다.
    exec(
        &db.admin,
        "update message set meta = '{\"x\":1}' where id = $1::uuid",
        &[&a],
    )
    .await;
    assert_eq!(db.waiting().await, 0);

    db.edit(&a, "hello again").await;
    db.edit(&a, "hello finally").await;
    exec(
        &db.admin,
        "update message set deleted_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    // 채널 지우기는 글 줄을 실제로 지운다 — 사본은 작업이 꺼져 있어도 바로 없어진다.
    exec(&db.admin, "delete from message where id = $1::uuid", &[&c]).await;
    assert_eq!(db.indexed(&c).await, None);
    db.drain().await;
    assert_eq!(db.indexed(&a).await.as_deref(), Some("hello finally"));
    assert_eq!(db.indexed(&b).await, None);
    db.assert_same().await;
}

#[tokio::test]
async fn an_edit_does_not_wait_for_indexing() {
    let Some(db) = db().await else { return };
    db.on_index(SLOW).await;
    let id = db.post("slow one", "user").await;
    let pool = db.write.clone();
    let worker = tokio::spawn(async move { step(&pool).await });
    until_indexing(&db).await;

    // 서버의 편집과 같은 잠금(`edit_find` 의 `for update`)을 잡고 고친다.
    let mut tx = db.write.begin().await.unwrap();
    sqlx::query("set local lock_timeout = '1s'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("select 1 from message where id = $1::uuid for update")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .expect("edit waited for indexing");
    sqlx::query("update message set body = 'edited' where id = $1::uuid")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .expect("edit waited for indexing");
    tx.commit().await.unwrap();
    assert!(
        !worker.is_finished(),
        "the edit must land while indexing runs"
    );
    // 그동안 다른 파드의 작업은 물러난다.
    assert_eq!(step(&db.write).await.unwrap(), Step::Busy);

    assert_eq!(worker.await.unwrap().unwrap(), Step::Done);
    assert_eq!(db.indexed(&id).await.as_deref(), Some("slow one"));
    assert_eq!(db.waiting().await, 1);
    db.drain().await;
    assert_eq!(db.indexed(&id).await.as_deref(), Some("edited"));
}

#[tokio::test]
async fn a_killed_worker_loses_nothing() {
    let Some(db) = db().await else { return };
    db.on_index(SLOW).await;
    let id = db.post("slow one", "user").await;
    let pool = db.write.clone();
    let worker = tokio::spawn(async move { step(&pool).await });
    until_indexing(&db).await;
    exec(
        &db.admin,
        "select pg_terminate_backend(pid) from pg_stat_activity where datname = current_database() and wait_event = 'PgSleep'",
        &[],
    )
    .await;
    assert!(worker.await.unwrap().is_err());
    assert_eq!(db.indexed(&id).await, None);
    // 죽은 것은 글 탓이 아니다 — 횟수를 세지 않고 바로 다시 한다.
    assert_eq!(step(&db.write).await.unwrap(), Step::Done);
    db.assert_same().await;
}

#[tokio::test]
async fn many_workers_miss_nothing() {
    let Some(db) = db().await else { return };
    let db = std::sync::Arc::new(db);
    let stop = Instant::now() + Duration::from_secs(4);
    let workers: Vec<_> = (0..3)
        .map(|_| {
            let pool = db.write.clone();
            tokio::spawn(async move {
                while Instant::now() < stop {
                    sweep(&pool, NOW, Duration::from_secs(1)).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
        })
        .collect();
    let writer = {
        let db = db.clone();
        tokio::spawn(async move {
            for i in 0..60 {
                let id = db.post(&format!("post {i}"), "user").await;
                db.edit(&id, &format!("edited {i}")).await;
                if i % 5 == 0 {
                    exec(
                        &db.admin,
                        "update message set deleted_at = now() where id = $1::uuid",
                        &[&id],
                    )
                    .await;
                }
            }
        })
    };
    writer.await.unwrap();
    for w in workers {
        w.await.unwrap();
    }
    db.drain().await;
    db.assert_same().await;
}

#[tokio::test]
async fn a_failing_message_is_skipped_and_the_rest_go_on() {
    let Some(db) = db().await else { return };
    db.on_index(POISON).await;
    let bad = db.post("poison", "user").await;
    let good = db.post("fine", "user").await;
    for n in 1..=MAX_ATTEMPTS {
        let skipped = n == MAX_ATTEMPTS;
        assert_eq!(
            step(&db.write).await.unwrap(),
            Step::Failed { skipped },
            "{n}"
        );
        if n == 1 {
            // 실패한 글은 쉬고, 뒤의 글이 먼저 된다.
            assert_eq!(step(&db.write).await.unwrap(), Step::Done);
            assert_eq!(db.indexed(&good).await.as_deref(), Some("fine"));
        }
        assert_eq!(step(&db.write).await.unwrap(), Step::Idle);
        exec(
            &db.admin,
            "update message_search_queue set retry_at = now()",
            &[],
        )
        .await;
    }
    let (waiting, skipped, _) = backlog(&db.write).await.unwrap();
    assert_eq!((waiting, skipped), (0, 1));
    assert_eq!(db.indexed(&bad).await, None);

    // 그 글을 고치면 다시 하고, 건너뛴 줄도 함께 치운다.
    db.edit(&bad, "cured").await;
    assert_eq!(step(&db.write).await.unwrap(), Step::Done);
    assert_eq!(backlog(&db.write).await.unwrap(), (0, 0, 0));
    db.assert_same().await;
}

#[tokio::test]
async fn old_messages_are_copied_and_the_copy_resumes() {
    let Some(db) = db().await else { return };
    // 트리거가 서기 전에 쓰인 글.
    exec(
        &db.admin,
        "alter table message disable trigger message_search_on_insert",
        &[],
    )
    .await;
    let mut old = vec![];
    for i in 0..7 {
        old.push(db.post(&format!("old {i}"), "user").await);
    }
    db.post("not searched", "progress").await;
    exec(
        &db.admin,
        "update message set deleted_at = now() where id = $1::uuid",
        &[&old[6]],
    )
    .await;
    exec(
        &db.admin,
        "alter table message enable trigger message_search_on_insert",
        &[],
    )
    .await;

    let first = copy_batch(&db.write, 3).await.unwrap().unwrap();
    assert_eq!(first.copied, 3);
    // 복사 도중의 편집(복사한 글·아직인 글)·새 글.
    db.edit(&old[0], "old 0 edited").await;
    db.edit(&old[5], "old 5 edited").await;
    db.post("new", "user").await;
    // 작업이 먼저 넣은 더 새 본문을 복사가 덮지 않는다.
    db.drain().await;
    // 진행 위치는 DB 에 있다 — 다시 부르면 이어서 한다.
    let mut last = first;
    while let Some(c) = copy_batch(&db.write, 3).await.unwrap() {
        assert!(c.scanned >= last.scanned);
        last = c;
    }
    // 옛 글 8개와 새 글 1개를 한 번씩만 봤다.
    assert_eq!(last.scanned, 9);
    assert_eq!(copy_batch(&db.write, 3).await.unwrap(), None);
    db.drain().await;
    assert_eq!(db.indexed(&old[5]).await.as_deref(), Some("old 5 edited"));
    db.assert_same().await;
}

/// 묶음마다 `message` 를 통째로 훑거나 정렬하면 큰 표에서 복사가 디스크를 다 쓴다.
#[tokio::test]
async fn the_copy_walks_an_index() {
    let Some(db) = db().await else { return };
    exec(
        &db.admin,
        "insert into message(channel_id, author_id, body, kind) \
         select $1::uuid, $2::uuid, 'post ' || g, 'user' from generate_series(1, 5000) g",
        &[&db.channel, &db.author],
    )
    .await;
    exec(&db.admin, "analyze message", &[]).await;
    let plan: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("explain {COPY_READ_SQL}")))
            .bind(&db.channel)
            .bind(100_i64)
            .bind(200_i64)
            .fetch_all(&db.admin)
            .await
            .unwrap();
    let plan = plan.join("\n");
    assert!(plan.contains("message_channel_seq"), "{plan}");
    assert!(
        !plan.contains("Seq Scan") && !plan.contains("Sort"),
        "{plan}"
    );
}

/// 운영 절차(docs/operations.md 14절)의 두 색인이 이 표에 그대로 선다. 청소 속도 설정도 본다.
#[tokio::test]
async fn the_documented_indexes_build() {
    let Some(db) = db().await else { return };
    exec(&db.admin, "create extension if not exists pg_trgm", &[]).await;
    let doc = include_str!("../../../docs/operations.md");
    for sql in [
        "create index concurrently message_search_body_trgm_idx on message_search using gin (lower(body) gin_trgm_ops) with (fastupdate = off)",
        "create index concurrently message_search_tsv_idx on message_search using gin (search) with (fastupdate = off)",
    ] {
        assert!(doc.contains(sql), "{sql}");
        exec(&db.admin, sql, &[]).await;
    }
    let valid: i64 = sqlx::query_scalar(
        "select count(*) from pg_index where indrelid = 'message_search'::regclass and indisvalid",
    )
    .fetch_one(&db.admin)
    .await
    .unwrap();
    assert_eq!(valid, 3);
    let options: Vec<String> = sqlx::query_scalar(
        "select unnest(reloptions) from pg_class where oid = 'message_search'::regclass",
    )
    .fetch_all(&db.admin)
    .await
    .unwrap();
    for o in [
        "autovacuum_vacuum_cost_limit=20",
        "autovacuum_vacuum_cost_delay=100",
    ] {
        assert!(options.iter().any(|x| x == o), "{options:?}");
    }
}
