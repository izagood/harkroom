//! 검색 표로 찾는 새 검색이 옛 검색과 같은 답을 내는가, 스위치·견주기·대조가 약속대로 도는가(`core::search_table`).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh`).
use harkroom_server::core::mcp::search::{Binds, Source, fetch_rows, fetch_rows_for, golden_sql};
use harkroom_server::core::search_table::{
    COMPARE_CASES, INDEXES, both, check, check_tool, compare, enable, not_ready, source, use_source,
};
use harkroom_server::loops::message_search::{copy_batch, sweep};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Executor, PgPool};
use std::time::Duration;

mod common;

const NOW: Duration = Duration::ZERO;
const LONG: Duration = Duration::from_secs(60);

struct Db {
    pool: PgPool,
    url: String,
    /// 공개 채널만 보는 사람.
    outsider: String,
    /// 비공개 채널도 보는 사람.
    insider: String,
    public: String,
    private: String,
}

async fn text(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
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

async fn db() -> Option<Db> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    common::old_search::restore(&pool).await;
    let account = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let outsider = text(&pool, account, &["sr_out"]).await;
    let insider = text(&pool, account, &["sr_in"]).await;
    let channel = "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text";
    let public = text(&pool, channel, &["sr-public", "public", &insider]).await;
    let private = text(&pool, channel, &["sr-private", "private", &insider]).await;
    exec(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&private, &insider],
    )
    .await;
    Some(Db {
        pool,
        url,
        outsider,
        insider,
        public,
        private,
    })
}

impl Db {
    async fn post(&self, channel: &str, body: &str) -> String {
        text(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3, 'user') returning id::text",
            &[channel, &self.insider, body],
        )
        .await
    }

    async fn edit(&self, id: &str, body: &str) {
        exec(
            &self.pool,
            "update message set body = $2, edited_at = now() where id = $1::uuid",
            &[id, body],
        )
        .await;
    }

    async fn delete(&self, id: &str) {
        exec(
            &self.pool,
            "update message set deleted_at = now() where id = $1::uuid",
            &[id],
        )
        .await;
    }

    async fn drain(&self) {
        sweep(&self.pool, NOW, LONG).await.unwrap();
    }

    /// 운영 절차대로: 복사 → 색인.
    async fn prepare(&self) {
        while copy_batch(&self.pool, 100).await.unwrap().is_some() {}
        self.drain().await;
        exec(&self.pool, "create index message_search_body_trgm_idx on message_search using gin (lower(body) gin_trgm_ops) with (fastupdate = off)", &[]).await;
        exec(&self.pool, "create index message_search_tsv_idx on message_search using gin (search) with (fastupdate = off)", &[]).await;
        assert_eq!(not_ready(&self.pool).await.unwrap(), Vec::<String>::new());
    }

    /// 두 검색이 같은 줄을 같은 차례로 내는지 보고 그 줄들을 돌려준다.
    async fn same(&self, b: &Binds<'_>, askers: &[String]) -> Vec<String> {
        let ((old, _), (new, _)) = both(&self.pool, b, askers, false).await.unwrap();
        let (old, new) = (old.expect("old timed out"), new.expect("new timed out"));
        assert_eq!(
            old, new,
            "query={} recent={} offset={}",
            b.query, b.recent, b.offset
        );
        new
    }

    async fn found(&self, me: &str, query: &str) -> Vec<String> {
        let mut out = vec![];
        for row in self.same(&binds(query, me), &[]).await {
            let v: serde_json::Value = serde_json::from_str(&row).unwrap();
            out.push(v["body"].as_str().unwrap().to_string());
        }
        out
    }
}

fn binds<'a>(query: &'a str, me: &'a str) -> Binds<'a> {
    Binds {
        query,
        me,
        channel: None,
        thread: None,
        offset: 0,
        authors: None,
        after: None,
        before: None,
        has_attachment: None,
        recent: false,
    }
}

/// 글 600개 — 두 채널·스레드·글쓴이 둘·첨부·한글과 영문·지운 글·진행 줄. 앞 300개는 색인되고, 그 뒤의 편집·삭제·새 글은 대기줄에 있다.
async fn seed(db: &Db) -> String {
    let insert = "insert into message(channel_id, author_id, body, kind, created_at) \
         select case when i % 3 = 0 then $2::uuid else $1::uuid end, case when i % 4 = 0 then $3::uuid else $4::uuid end, \
           (array['검색 색인을 고친다', '검색어 deploy plan', 'Deploy done 100%', 'under_score a\\b', '배포 끝 deploy deploy', '색인'])[1 + i % 6] || ' n' || i, \
           case when i % 29 = 0 then 'progress' else 'user' end, timestamptz '2026-01-01 00:00:00+00' + make_interval(mins => i / 2) \
         from generate_series($5::int, $6::int) i order by i";
    for (from, to) in [(1, 300), (301, 600)] {
        sqlx::query(insert)
            .bind(&db.public)
            .bind(&db.private)
            .bind(&db.outsider)
            .bind(&db.insider)
            .bind(from)
            .bind(to)
            .execute(&db.pool)
            .await
            .unwrap();
        if from == 1 {
            db.prepare().await;
        }
    }
    let root = text(
        &db.pool,
        "select id::text from message where channel_id = $1::uuid and kind = 'user' order by seq limit 1",
        &[&db.public],
    )
    .await;
    exec(&db.pool, "update message set thread_root_id = $1::uuid where channel_id = $2::uuid and seq % 5 = 0 and id <> $1::uuid", &[&root, &db.public]).await;
    exec(
        &db.pool,
        "update message set deleted_at = now() where seq % 17 = 0",
        &[],
    )
    .await;
    exec(
        &db.pool,
        "update message set body = '고친 배포 글 deploy ' || seq where seq % 13 = 0",
        &[],
    )
    .await;
    exec(&db.pool, "insert into attachment(id, message_id, uploader_id, filename, content_type, size_bytes, storage_key, attached_at) \
        select gen_random_uuid(), id, author_id, 'a.txt', 'text/plain', 1, 'k' || seq, now() from message where seq % 7 = 0", &[]).await;
    exec(&db.pool, "analyze", &[]).await;
    root
}

#[tokio::test]
async fn both_searches_return_the_same_rows() {
    let Some(db) = db().await else { return };
    let root = seed(&db).await;
    let queries = [
        "검색",
        "색인",
        "배포",
        "de",
        "deploy",
        "DEPLOY",
        "ploy",
        "검색 색인",
        "\"deploy plan\"",
        "deploy -plan",
        "100%",
        "under_score",
        "a\\b",
        "n5",
        "고친",
        "없는낱말",
        "!!",
        "e",
    ];
    let mut rows = 0;
    // 줄 수가 50 을 넘어 다음 쪽이 있는 물음이 실제로 있었는가.
    let mut paged = 0;
    for query in queries {
        for me in [&db.outsider, &db.insider] {
            for recent in [false, true] {
                for offset in [0, 50, 100] {
                    let b = Binds {
                        offset,
                        recent,
                        ..binds(query, me)
                    };
                    let n = db.same(&b, &[]).await.len();
                    rows += n;
                    paged += usize::from(offset > 0 && n > 0);
                }
                let authors = [db.outsider.clone()];
                for filter in 0..6 {
                    let b = Binds {
                        recent,
                        channel: (filter == 0).then_some(db.public.as_str()),
                        thread: (filter == 1).then_some(root.as_str()),
                        authors: (filter == 2).then_some(authors.as_slice()),
                        after: (filter == 3).then_some("2026-01-01T02:00:00Z"),
                        before: (filter == 4).then_some("2026-01-01T02:00:00Z"),
                        has_attachment: (filter == 5).then_some(true),
                        ..binds(query, me)
                    };
                    rows += db.same(&b, &[]).await.len();
                }
                // 시킨 사람 기준.
                let b = Binds {
                    recent,
                    ..binds(query, me)
                };
                for asker in [&db.outsider, &db.insider] {
                    rows += db.same(&b, std::slice::from_ref(asker)).await.len();
                }
            }
        }
    }
    assert!(rows > 1_000, "{rows}");
    assert!(paged > 10, "{paged}");
}

#[tokio::test]
async fn fresh_edited_and_deleted_messages_are_right_away() {
    let Some(db) = db().await else { return };
    let old = db.post(&db.public, "sunrise first").await;
    let gone = db.post(&db.public, "sunrise gone").await;
    db.prepare().await;
    let me = db.outsider.clone();

    // 방금 쓴 글 — 아직 대기줄에만 있다.
    db.post(&db.public, "sunrise fresh").await;
    assert_eq!(
        db.found(&me, "sunrise").await,
        ["sunrise fresh", "sunrise gone", "sunrise first"]
    );
    // 방금 고친 글과 지운 글 — 사본에는 옛 본문이 남아 있다.
    db.edit(&old, "moonlight now").await;
    db.delete(&gone).await;
    let stale: i64 = sqlx::query_scalar(
        "select count(*) from message_search where body in ('sunrise first', 'sunrise gone')",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(stale, 2);
    assert_eq!(db.found(&me, "sunrise").await, ["sunrise fresh"]);
    assert_eq!(db.found(&me, "moonlight").await, ["moonlight now"]);

    db.drain().await;
    assert_eq!(db.found(&me, "sunrise").await, ["sunrise fresh"]);
    assert_eq!(db.found(&me, "moonlight").await, ["moonlight now"]);
    // 같은 글이 표와 대기줄 양쪽에 여러 번 있어도 한 번만 나온다.
    for _ in 0..3 {
        db.edit(&old, "moonlight again").await;
        db.edit(&old, "moonlight now").await;
    }
    assert_eq!(db.found(&me, "moonlight").await, ["moonlight now"]);
}

#[tokio::test]
async fn a_message_is_found_while_it_is_being_indexed() {
    let Some(db) = db().await else { return };
    db.prepare().await;
    exec(&db.pool, "create function sr_slow() returns trigger language plpgsql as $$ begin perform pg_sleep(2); return new; end $$", &[]).await;
    exec(&db.pool, "create trigger sr_slow before insert or update on message_search for each row execute function sr_slow()", &[]).await;
    db.post(&db.public, "halfway there").await;
    let pool = db.pool.clone();
    let worker = tokio::spawn(async move { sweep(&pool, NOW, LONG).await });
    let mut during = 0;
    while !worker.is_finished() {
        assert_eq!(db.found(&db.outsider, "halfway").await, ["halfway there"]);
        let sleeping: i64 = sqlx::query_scalar("select count(*) from pg_stat_activity where datname = current_database() and wait_event = 'PgSleep'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        during += sleeping;
    }
    assert_eq!(worker.await.unwrap().unwrap(), 1);
    assert!(during > 0, "색인하는 동안 찾아 보지 못했다");
    assert_eq!(db.found(&db.outsider, "halfway").await, ["halfway there"]);
}

#[tokio::test]
async fn private_messages_stay_private() {
    let Some(db) = db().await else { return };
    db.post(&db.private, "secret garden indexed").await;
    db.prepare().await;
    db.post(&db.private, "secret garden queued").await;
    use_source(Source::Table);
    let both_rows = ["secret garden queued", "secret garden indexed"];
    assert_eq!(db.found(&db.insider, "garden").await, both_rows);
    assert!(db.found(&db.outsider, "garden").await.is_empty());
    // 시킨 사람 가운데 하나라도 못 보면 안 나온다.
    let b = binds("garden", &db.insider);
    let ids = [db.insider.clone(), db.outsider.clone()];
    assert_eq!(
        fetch_rows_for(&db.pool, &b, &ids[..1]).await.unwrap().len(),
        2
    );
    assert!(
        fetch_rows_for(&db.pool, &b, &ids[1..])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(fetch_rows_for(&db.pool, &b, &ids).await.unwrap().is_empty());
}

/// 스위치가 정말 길을 바꾸고, 되돌리면 옛 길로 돌아온다. 새 길은 `message` 의 옛 검색 색인을 타지 않는다.
#[tokio::test]
async fn the_switch_moves_search_and_moves_it_back() {
    let Some(db) = db().await else { return };
    db.post(&db.public, "compass").await;
    db.prepare().await;
    // 사본을 비우면 새 길은 못 찾고 옛 길은 찾는다 — 어느 길인지 이것으로 가린다.
    exec(&db.pool, "delete from message_search", &[]).await;
    let b = binds("compass", &db.outsider);
    assert_eq!(source(), Source::Message);
    assert_eq!(fetch_rows(&db.pool, &b).await.unwrap().len(), 1);
    enable(&db.pool, Some("table"), true, false).await;
    assert_eq!(source(), Source::Table);
    assert_eq!(fetch_rows(&db.pool, &b).await.unwrap().len(), 0);
    use_source(Source::Message);
    assert_eq!(fetch_rows(&db.pool, &b).await.unwrap().len(), 1);

    // 색인을 고를 만큼 글을 채운다.
    exec(&db.pool, "insert into message(channel_id, author_id, body, kind) select $1::uuid, $2::uuid, md5(g::text), 'user' from generate_series(1, 5000) g", &[&db.public, &db.insider]).await;
    exec(
        &db.pool,
        "insert into message_search select id, body, search from message",
        &[],
    )
    .await;
    exec(&db.pool, "delete from message_search_queue", &[]).await;
    exec(&db.pool, "analyze", &[]).await;
    let mut conn = db.pool.acquire().await.unwrap();
    conn.execute("set enable_seqscan = off").await.unwrap();
    for recent in [false, true] {
        let sql = format!("explain {}", golden_sql(recent, Source::Table));
        let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind("compass")
            .bind(51_i64)
            .bind(&db.outsider)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(0_i64)
            .bind(None::<Vec<String>>)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(None::<bool>)
            .fetch_all(&mut *conn)
            .await
            .unwrap();
        let plan = plan.join("\n");
        for index in ["message_search_idx", "message_body_trgm_idx"] {
            assert!(!plan.contains(index), "{plan}");
        }
        for index in INDEXES {
            assert!(plan.contains(index), "{plan}");
        }
    }
}

/// 준비가 덜 됐는데 스위치를 켜면 옛 검색에 남는다.
#[tokio::test]
async fn an_unready_table_keeps_the_old_search() {
    let Some(db) = db().await else { return };
    db.post(&db.public, "harbor").await;
    let stays = |why: &'static str| {
        let db = &db;
        async move {
            let reasons = not_ready(&db.pool).await.unwrap().join("; ");
            assert!(reasons.contains(why), "{why}: {reasons}");
            enable(&db.pool, Some("table"), true, false).await;
            assert_eq!(source(), Source::Message, "{why}");
            let b = binds("harbor", &db.outsider);
            assert_eq!(fetch_rows(&db.pool, &b).await.unwrap().len(), 1);
        }
    };
    stays("not copied").await;
    stays("message_search_tsv_idx").await;
    db.prepare().await;
    // 만들다 멈춘 색인.
    let valid = "update pg_index set indisvalid = $1::boolean where indexrelid = 'message_search_tsv_idx'::regclass";
    exec(&db.pool, "update pg_index set indisvalid = false where indexrelid = 'message_search_tsv_idx'::regclass", &[]).await;
    stays("message_search_tsv_idx").await;
    sqlx::query(valid)
        .bind(true)
        .execute(&db.pool)
        .await
        .unwrap();
    // 뒤쪽 작업이 꺼져 있거나 값이 틀렸다.
    for (switch, worker) in [
        (Some("table"), false),
        (Some("on"), true),
        (None, true),
        (Some(""), true),
        (Some("message"), true),
    ] {
        enable(&db.pool, switch, worker, false).await;
        assert_eq!(source(), Source::Message, "{switch:?} {worker}");
    }

    // 읽기 권한이 없는 역할 — `message` 만 읽는다.
    let name: String = sqlx::query_scalar("select current_database()::text")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let role = format!("ro_{name}");
    let run = |sql: String| {
        let pool = db.pool.clone();
        async move {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap()
        }
    };
    run(format!("create role \"{role}\" nologin")).await;
    run(format!("grant select on message, channel, channel_member, attachment, artifact, artifact_version to \"{role}\"")).await;
    let set = format!("set role \"{role}\"");
    let reader = PgPoolOptions::new()
        .max_connections(2)
        .after_connect(move |c, _| {
            let set = set.clone();
            Box::pin(async move {
                sqlx::query(sqlx::AssertSqlSafe(set))
                    .execute(c)
                    .await
                    .map(|_| ())
            })
        })
        .connect(&db.url)
        .await
        .unwrap();
    let b = binds("harbor", &db.outsider);
    enable(&reader, Some("table"), true, false).await;
    assert_eq!(source(), Source::Message);
    assert!(not_ready(&reader).await.unwrap()[0].contains("missing privileges"));
    assert_eq!(fetch_rows(&reader, &b).await.unwrap().len(), 1);
    // 운영 문서의 읽기 권한을 주면 켜진다.
    let doc = include_str!("../../../docs/operations.md");
    let grant = "grant select on message_search, message_search_queue, message_search_copy to";
    assert!(doc.contains(grant));
    run(format!("{grant} \"{role}\"")).await;
    enable(&reader, Some("table"), true, false).await;
    assert_eq!(source(), Source::Table);
    assert_eq!(fetch_rows(&reader, &b).await.unwrap().len(), 1);
    reader.close().await;
    run(format!("drop owned by \"{role}\"")).await;
    run(format!("drop role \"{role}\"")).await;
}

#[tokio::test]
async fn compare_passes_when_alike_and_fails_when_a_copy_is_missing() {
    let Some(db) = db().await else { return };
    seed(&db).await;
    let c = compare(&db.pool, COMPARE_CASES as usize, NOW)
        .await
        .unwrap();
    // 가장 큰 id 뒤를 짚은 물음은 건너뛴다 — 시험의 글 수에서는 드물게 있다.
    assert!(c.cases > 160, "{}", c.cases);
    assert!(c.passed(), "{c:?}");
    assert!(c.with_rows > 60, "{}", c.with_rows);

    db.drain().await;
    exec(&db.pool, "delete from message_search", &[]).await;
    let c = compare(&db.pool, COMPARE_CASES as usize, NOW)
        .await
        .unwrap();
    assert!(c.different > 0 && !c.passed());
}

#[tokio::test]
async fn check_counts_each_kind_of_difference() {
    let Some(db) = db().await else { return };
    let mut ids = vec![];
    for i in 0..6 {
        ids.push(db.post(&db.public, &format!("post {i}")).await);
    }
    db.prepare().await;
    let c = check(&db.pool).await.unwrap();
    assert_eq!((c.messages, c.waiting, c.clean()), (6, 0, true));
    check_tool(&db.pool).await.unwrap();

    exec(
        &db.pool,
        "delete from message_search where message_id = $1::uuid",
        &[&ids[0]],
    )
    .await;
    exec(
        &db.pool,
        "update message_search set body = 'other' where message_id = $1::uuid",
        &[&ids[1]],
    )
    .await;
    exec(&db.pool, "update message_search set search = to_tsvector('simple', 'other') where message_id = $1::uuid", &[&ids[2]]).await;
    exec(
        &db.pool,
        "insert into message_search values (gen_random_uuid(), 'x', '')",
        &[],
    )
    .await;
    db.delete(&ids[3]).await;
    let c = check(&db.pool).await.unwrap();
    assert_eq!((c.missing, c.extra, c.different, c.waiting), (1, 1, 2, 1));
    assert!(check_tool(&db.pool).await.is_err());
    // 작업이 놓친 삭제 — 줄이 사라졌는데 사본이 남았다.
    exec(&db.pool, "delete from message_search_queue", &[]).await;
    assert_eq!(check(&db.pool).await.unwrap().extra, 2);
}
