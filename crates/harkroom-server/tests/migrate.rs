//! 마이그레이션 실행기(`migrate.rs`, S5.4 M1)가 TS `migrate.ts` 와 같이 도는지 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 시험마다 새 스키마를 만들어 `search_path` 로 가둔다 — 진짜 `schema_migrations` 는 건드리지 않는다.
//! advisory 잠금은 DB 단위다 — 시험마다 DB 가 따로라(`scripts/db-test-runner.sh`) 이웃 시험의 잠금을 보지 않는다.
use harkroom_server::migrate::{self, MIGRATION_LOCK_KEY};
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, PgConnection};
use std::str::FromStr;
use std::time::Duration;

async fn fresh(url: &str) -> (PgConnectOptions, String) {
    let schema = format!(
        "mig_{}",
        hex::encode(getrandom::u64().unwrap().to_be_bytes())
    );
    let mut admin = PgConnectOptions::from_str(url)
        .unwrap()
        .connect()
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("create schema {schema}")))
        .execute(&mut admin)
        .await
        .unwrap();
    let opts = PgConnectOptions::from_str(url)
        .unwrap()
        .options([("search_path", schema.as_str())]);
    (opts, schema)
}

async fn names(c: &mut PgConnection) -> Vec<String> {
    sqlx::query_scalar("select name from schema_migrations order by name")
        .fetch_all(c)
        .await
        .unwrap()
}

fn quiet(_: &str) {}

macro_rules! db_url {
    () => {
        match std::env::var("HARKROOM_TEST_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
                return;
            }
        }
    };
}

#[tokio::test]
async fn applies_pending_in_order_and_records_rows() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    // 일부러 뒤섞어 넘긴다 — 이름 순으로 돌아야 002 가 001 의 표에 넣을 수 있다.
    let files = [
        (
            "002_b.sql",
            "insert into seq (n) values (2);\ncreate table lt as select current_setting('lock_timeout') as v;",
        ),
        (
            "001_a.sql",
            "create table seq (n int, at timestamptz default clock_timestamp());\ninsert into seq (n) values (1);",
        ),
    ];
    let applied = migrate::run(&mut c, &files, Duration::from_secs(30), &quiet)
        .await
        .unwrap();
    assert_eq!(applied, vec!["001_a.sql", "002_b.sql"]);
    assert_eq!(names(&mut c).await, vec!["001_a.sql", "002_b.sql"]);
    let order: Vec<i32> = sqlx::query_scalar("select n from seq order by at")
        .fetch_all(&mut c)
        .await
        .unwrap();
    assert_eq!(order, vec![1, 2]);
    // 트랜잭션 파일은 `set local lock_timeout = '5s'` 안에서 돈다(TS 와 같다) — 끝나면 풀린다.
    let lt: String = sqlx::query_scalar("select v from lt")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!(lt, "5s");
    let after: String = sqlx::query_scalar("select current_setting('lock_timeout')")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!(after, "0");
    // 세션 잠금은 끝나면 풀려 있다 — 이 연결이 쥔 advisory 잠금이 없다.
    // (`pg_try_advisory_lock` 으로 보면 같은 DB 에서 병렬로 도는 다른 시험이 쥔 잠금에 걸려 흔들린다.)
    let held: bool = sqlx::query_scalar(
        "select exists(select 1 from pg_locks where locktype = 'advisory' and pid = pg_backend_pid() \
         and objid = ($1::bigint & x'ffffffff'::bigint)::oid)",
    )
    .bind(MIGRATION_LOCK_KEY)
    .fetch_one(&mut c)
    .await
    .unwrap();
    assert!(!held);
}

#[tokio::test]
async fn skips_already_applied_and_rolls_back_failures() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    let first = [("001_a.sql", "create table t (x int);")];
    migrate::run(&mut c, &first, Duration::from_secs(30), &quiet)
        .await
        .unwrap();
    // 001 을 다시 돌리면 `create table` 이 깨진다 — 건너뛰어야 한다.
    let second = [
        ("001_a.sql", "create table t (x int);"),
        ("002_b.sql", "insert into t values (7);"),
    ];
    let applied = migrate::run(&mut c, &second, Duration::from_secs(30), &quiet)
        .await
        .unwrap();
    assert_eq!(applied, vec!["002_b.sql"]);
    // 깨진 트랜잭션 파일은 통째로 되돌리고 기록하지 않는다.
    let third = [(
        "003_c.sql",
        "insert into t values (8);\nselect * from no_such_table;",
    )];
    assert!(
        migrate::run(&mut c, &third, Duration::from_secs(30), &quiet)
            .await
            .is_err()
    );
    assert_eq!(names(&mut c).await, vec!["001_a.sql", "002_b.sql"]);
    let xs: Vec<i32> = sqlx::query_scalar("select x from t")
        .fetch_all(&mut c)
        .await
        .unwrap();
    assert_eq!(xs, vec![7]);
}

#[tokio::test]
async fn no_transaction_file_runs_outside_a_transaction() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    // `create index concurrently` 는 트랜잭션 블록 안(여러 문장 한 질의 포함)에서 거절된다 — 통과하면 밖에서 돈 것이다.
    let files = [
        ("001_a.sql", "create table t (x int);"),
        (
            "002_idx.sql",
            "-- migrate: no-transaction\ndrop index concurrently if exists t_x;\ncreate index concurrently if not exists t_x\n  on t (x);",
        ),
    ];
    let applied = migrate::run(&mut c, &files, Duration::from_secs(30), &quiet)
        .await
        .unwrap();
    assert_eq!(applied, vec!["001_a.sql", "002_idx.sql"]);
    let valid: bool = sqlx::query_scalar(
        "select i.indisvalid from pg_index i join pg_class c on c.oid = i.indexrelid \
         where c.relname = 't_x' and c.relnamespace = current_schema()::regnamespace",
    )
    .fetch_one(&mut c)
    .await
    .unwrap();
    assert!(valid);
    // 표지를 빼면 같은 파일은 거절된다(대조).
    let bad = [("003_idx.sql", "create index concurrently t_y on t (x);")];
    assert!(
        migrate::run(&mut c, &bad, Duration::from_secs(30), &quiet)
            .await
            .is_err()
    );
}

/// TS 실행기가 잠금을 쥐고 있는 것을 흉내 낸다 — 같은 키(0x6d726d72)를 다른 연결이 쥐면 Rust 실행기는 기다렸다가,
/// 놓인 **뒤에야** 표를 만들고 적용한다(롤링 업데이트에서 두 실행기가 한쪽씩 돈다).
#[tokio::test]
async fn waits_for_ts_runner_lock_then_runs_serially() {
    let url = db_url!();
    let (opts, schema) = fresh(&url).await;
    let mut holder = opts.connect().await.unwrap();
    sqlx::query("select pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut holder)
        .await
        .unwrap();

    let logs = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let logs2 = logs.clone();
    let runner_opts = opts.clone();
    let task = tokio::spawn(async move {
        let mut c = runner_opts.connect().await.unwrap();
        let files = [(
            "001_a.sql",
            "create table ran (at timestamptz default clock_timestamp());\ninsert into ran default values;",
        )];
        let log = move |m: &str| logs2.lock().unwrap().push(m.to_string());
        migrate::run(&mut c, &files, Duration::from_millis(300), &log).await
    });

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !task.is_finished(),
        "runner must wait while the lock is held"
    );
    let table: Option<String> = sqlx::query_scalar("select to_regclass($1)::text")
        .bind(format!("{schema}.schema_migrations"))
        .fetch_one(&mut holder)
        .await
        .unwrap();
    assert_eq!(table, None, "nothing may run before the lock is released");
    assert!(
        logs.lock()
            .unwrap()
            .iter()
            .any(|m| m.contains("waiting for the migration lock"))
    );

    let released_at: f64 =
        sqlx::query_scalar("select extract(epoch from clock_timestamp())::float8")
            .fetch_one(&mut holder)
            .await
            .unwrap();
    sqlx::query("select pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut holder)
        .await
        .unwrap();

    let applied = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(applied, vec!["001_a.sql"]);
    let ran_at: f64 = sqlx::query_scalar("select extract(epoch from at)::float8 from ran")
        .fetch_one(&mut holder)
        .await
        .unwrap();
    assert!(
        ran_at >= released_at,
        "applied at {ran_at}, lock released at {released_at}"
    );
}

// ─── 시간 한도 · 끊긴 시도(exit 3) · 잠금 재시도 · 감시 연결 · 취소 ───

use harkroom_server::migrate::{MigrateError, RunOptions};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

fn short(opts: &PgConnectOptions) -> RunOptions {
    RunOptions {
        lock_wait_log: Duration::from_secs(30),
        monitor: Some(opts.clone()),
        monitor_every: Duration::from_millis(200),
        lock_timeout: Duration::from_millis(200),
        statement_timeout: Duration::from_millis(500),
        idle_in_transaction_timeout: Duration::from_secs(60),
        lock_retry_backoff: vec![Duration::from_millis(100); 3],
        ..RunOptions::default()
    }
}

fn collect() -> (Arc<Mutex<Vec<String>>>, impl Fn(&str) + Sync) {
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let l2 = logs.clone();
    (logs, move |m: &str| l2.lock().unwrap().push(m.to_string()))
}

async fn outcomes(c: &mut PgConnection, name: &str) -> Vec<String> {
    sqlx::query_scalar("select outcome from schema_migration_run where name = $1 order by id")
        .bind(name)
        .fetch_all(c)
        .await
        .unwrap()
}

/// 기본 statement_timeout 을 넘는 파일은 끊기고(`canceled`) 기록되지 않는다. 다음 실행은 그 파일을 스스로 다시 돌리지 않고
/// exit 3(`Interrupted`)으로 멈춘다. `retry_file` 을 주면 다시 돈다. 머리줄로 늘린 파일은 같은 길이를 견딘다.
#[tokio::test]
async fn statement_timeout_cancels_then_stops_with_exit_3_until_retry() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    let o = short(&opts);
    let slow = [("001_slow.sql", "select pg_sleep(2);")];
    let err = migrate::run_with(&mut c, &slow, &o, &quiet)
        .await
        .unwrap_err();
    assert_eq!(err.sqlstate().as_deref(), Some("57014"), "{err}");
    assert_eq!(err.exit_code(), 1);
    assert!(names(&mut c).await.is_empty());
    assert_eq!(outcomes(&mut c, "001_slow.sql").await, vec!["canceled"]);
    // 시도 기록의 길이로 잰다(같은 DB 의 이웃 시험과 advisory 잠금을 기다린 시간은 빠진다).
    let took: f64 = sqlx::query_scalar(
        "select extract(epoch from ended_at - started_at)::float8 from schema_migration_run where name = '001_slow.sql'",
    )
    .fetch_one(&mut c)
    .await
    .unwrap();
    assert!(took < 1.5, "must be cut by the 500ms default, took {took}s");
    let why: String =
        sqlx::query_scalar("select error from schema_migration_run where name = '001_slow.sql'")
            .fetch_one(&mut c)
            .await
            .unwrap();
    assert!(why.contains("statement timeout"), "{why}");

    // 다시: 같은 파일은 손대지 않고 3 으로 멈춘다(본문이 이제 빨라도).
    let fast = [("001_slow.sql", "create table ok_now (x int);")];
    let err = migrate::run_with(&mut c, &fast, &o, &quiet)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, MigrateError::Interrupted { outcome, .. } if outcome == "canceled"),
        "{err}"
    );
    assert_eq!(err.exit_code(), 3);
    assert!(
        err.to_string()
            .contains("HARKROOM_MIGRATE_RETRY=001_slow.sql")
    );
    let t: Option<String> = sqlx::query_scalar("select to_regclass('ok_now')::text")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!(t, None, "an interrupted file must not run again on its own");

    // 다른 파일 이름을 준 재시도는 열지 않는다.
    let other = RunOptions {
        retry_file: Some("002_other.sql".into()),
        ..short(&opts)
    };
    assert_eq!(
        migrate::run_with(&mut c, &fast, &other, &quiet)
            .await
            .unwrap_err()
            .exit_code(),
        3
    );
    // 그 파일 이름이면 다시 돈다.
    let retry = RunOptions {
        retry_file: Some("001_slow.sql".into()),
        ..short(&opts)
    };
    let (logs, log) = collect();
    let applied = migrate::run_with(&mut c, &fast, &retry, &log)
        .await
        .unwrap();
    assert_eq!(applied, vec!["001_slow.sql"]);
    assert_eq!(
        outcomes(&mut c, "001_slow.sql").await,
        vec!["canceled", "applied"]
    );
    let logs = logs.lock().unwrap().clone();
    assert!(
        logs.iter()
            .any(|m| m.contains("retrying because HARKROOM_MIGRATE_RETRY")),
        "{logs:?}"
    );
    assert!(
        logs.iter()
            .any(|m| m.starts_with("migrations: start 001_slow.sql")),
        "{logs:?}"
    );
    assert!(
        logs.iter()
            .any(|m| m.starts_with("migrations: done 001_slow.sql")),
        "{logs:?}"
    );

    // 머리줄로 늘린 파일은 기본 500ms 를 넘어도 끝난다. no-transaction 파일에도 한도가 걸린다.
    let long = [(
        "002_long.sql",
        "-- migrate: statement-timeout=5s\nselect pg_sleep(1);",
    )];
    assert_eq!(
        migrate::run_with(&mut c, &long, &short(&opts), &quiet)
            .await
            .unwrap(),
        vec!["002_long.sql"]
    );
    let notx = [(
        "003_notx.sql",
        "-- migrate: no-transaction\nselect pg_sleep(2);",
    )];
    let err = migrate::run_with(&mut c, &notx, &short(&opts), &quiet)
        .await
        .unwrap_err();
    assert_eq!(err.sqlstate().as_deref(), Some("57014"), "{err}");
    // 끝나면 세션 설정은 되돌려져 있다.
    let st: String = sqlx::query_scalar("select current_setting('statement_timeout')")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!(st, "0");
}

/// 연결이 끊겨 `running` 으로 남은 시도는 다음 실행이 `terminated` 로 고치고 exit 3 으로 멈춘다.
#[tokio::test]
async fn left_running_attempt_is_terminated_and_stops_with_exit_3() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    let o = short(&opts);
    // 표를 만들기 위해 한 번 돈다.
    migrate::run_with(&mut c, &[("001_a.sql", "select 1;")], &o, &quiet)
        .await
        .unwrap();
    sqlx::query("insert into schema_migration_run (name, pid) values ('002_b.sql', 1)")
        .execute(&mut c)
        .await
        .unwrap();
    let files = [
        ("001_a.sql", "select 1;"),
        ("002_b.sql", "create table b (x int);"),
    ];
    let err = migrate::run_with(&mut c, &files, &o, &quiet)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, MigrateError::Interrupted { outcome, .. } if outcome == "terminated"),
        "{err}"
    );
    assert_eq!(err.exit_code(), 3);
    assert_eq!(outcomes(&mut c, "002_b.sql").await, vec!["terminated"]);
}

/// 잠금 실패(55P03)는 롤백하고 backoff 뒤 다시 시도한다 — 상대가 놓으면 붙고, 끝내 못 얻으면 재시도 횟수 뒤 실패한다(exit 1, 끊긴 것 아님).
#[tokio::test]
async fn lock_timeout_retries_then_applies_or_gives_up() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    migrate::run_with(
        &mut c,
        &[("001_t.sql", "create table t (x int);")],
        &short(&opts),
        &quiet,
    )
    .await
    .unwrap();

    // 1) 상대는 첫 시도가 잠금 실패로 끝난 것을 보고 놓는다 → 한 번 이상 실패한 뒤 붙는다.
    // (정한 시간만 쥐면 안 된다 — DB 가 느려 첫 시도가 늦게 시작하면 `lock_timeout` 전에 풀려 실패 없이 붙는다.)
    let mut holder = opts.connect().await.unwrap();
    sqlx::raw_sql("begin; lock table t in access exclusive mode;")
        .execute(&mut holder)
        .await
        .unwrap();
    let first_retry = Arc::new(Notify::new());
    let seen = first_retry.clone();
    let release = tokio::spawn(async move {
        seen.notified().await;
        sqlx::raw_sql("commit").execute(&mut holder).await.unwrap();
        holder
    });
    let files = [
        ("001_t.sql", "create table t (x int);"),
        ("002_ins.sql", "insert into t values (1);"),
    ];
    let (logs, collect_log) = collect();
    let log = |m: &str| {
        collect_log(m);
        if m.contains("lock retry 1/3") {
            first_retry.notify_one();
        }
    };
    let applied = migrate::run_with(&mut c, &files, &short(&opts), &log)
        .await
        .unwrap();
    assert_eq!(applied, vec!["002_ins.sql"]);
    let o = outcomes(&mut c, "002_ins.sql").await;
    assert!(
        o.len() >= 2 && o[..o.len() - 1].iter().all(|x| x == "lock_timeout"),
        "{o:?}"
    );
    assert_eq!(o.last().unwrap(), "applied");
    assert!(
        logs.lock()
            .unwrap()
            .iter()
            .any(|m| m.contains("lock retry 1/3"))
    );
    let mut holder = release.await.unwrap();

    // 2) 끝내 쥐고 있으면 1 + 3 번 시도 뒤 55P03 으로 실패한다. 다음 실행을 막지는 않는다(끊긴 것이 아니다).
    sqlx::raw_sql("begin; lock table t in access exclusive mode;")
        .execute(&mut holder)
        .await
        .unwrap();
    let files = [("003_ins.sql", "insert into t values (2);")];
    let err = migrate::run_with(&mut c, &files, &short(&opts), &quiet)
        .await
        .unwrap_err();
    assert_eq!(err.sqlstate().as_deref(), Some("55P03"), "{err}");
    assert_eq!(err.exit_code(), 1);
    assert_eq!(
        outcomes(&mut c, "003_ins.sql").await,
        vec!["lock_timeout"; 4]
    );
    sqlx::raw_sql("commit").execute(&mut holder).await.unwrap();
    assert_eq!(
        migrate::run_with(&mut c, &files, &short(&opts), &quiet)
            .await
            .unwrap(),
        vec!["003_ins.sql"]
    );
}

/// 감시 연결은 파일이 도는 동안 그 pid 의 상태와 막는 pid 를 찍고, 도는 연결은 `harkroom-migrate:<파일>` 로 보인다.
/// 취소(SIGTERM 의 길)는 감시 연결의 `pg_cancel_backend` 로 도는 질의를 바로 끊는다 — 기록은 `canceled`, 다음 실행은 exit 3.
#[tokio::test]
async fn monitor_reports_blocker_and_cancel_stops_the_statement() {
    let url = db_url!();
    let (opts, _) = fresh(&url).await;
    let mut c = opts.connect().await.unwrap();
    migrate::run_with(
        &mut c,
        &[("001_t.sql", "create table t (x int);")],
        &short(&opts),
        &quiet,
    )
    .await
    .unwrap();

    // 막힌 채 기다리는 모습: 상대가 t 를 쥐고, 파일은 lock_timeout 을 넉넉히 받아 기다린다.
    let mut holder = opts.connect().await.unwrap();
    let holder_pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut holder)
        .await
        .unwrap();
    sqlx::raw_sql("begin; lock table t in access exclusive mode;")
        .execute(&mut holder)
        .await
        .unwrap();
    let o = RunOptions {
        lock_timeout: Duration::from_secs(20),
        statement_timeout: Duration::from_secs(20),
        ..short(&opts)
    };
    let cancel = o.cancel.clone();
    let (logs, log) = collect();
    let logs2 = logs.clone();
    let runner_opts = opts.clone();
    let task = tokio::spawn(async move {
        let mut c = runner_opts.connect().await.unwrap();
        let files = [
            ("001_t.sql", "create table t (x int);"),
            ("002_wait.sql", "insert into t values (1);"),
        ];
        migrate::run_with(&mut c, &files, &o, &log).await
    });
    tokio::time::sleep(Duration::from_millis(900)).await;
    let app: Vec<String> = sqlx::query_scalar(
        "select application_name from pg_stat_activity where application_name like 'harkroom-migrate%' and datname = current_database()",
    )
    .fetch_all(&mut holder)
    .await
    .unwrap();
    assert!(
        app.iter().any(|a| a == "harkroom-migrate:002_wait.sql"),
        "{app:?}"
    );
    {
        let l = logs2.lock().unwrap();
        let probe = l
            .iter()
            .find(|m| m.starts_with("migrations: 002_wait.sql running"))
            .unwrap_or_else(|| panic!("no monitor line: {l:?}"));
        assert!(probe.contains("wait=Lock:relation"), "{probe}");
        assert!(
            probe.contains(&format!("blocked_by=[{holder_pid}]")),
            "{probe}"
        );
    }
    cancel.notify_one();
    // lock_timeout·statement_timeout 은 20초 — 그 전에 끝나면 취소가 끊은 것이다.
    let err = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.sqlstate().as_deref(), Some("57014"), "{err}");
    sqlx::raw_sql("rollback")
        .execute(&mut holder)
        .await
        .unwrap();
    assert_eq!(outcomes(&mut c, "002_wait.sql").await, vec!["canceled"]);
    assert!(
        logs.lock()
            .unwrap()
            .iter()
            .any(|m| m.contains("cancelling the running statement"))
    );
    let files = [
        ("001_t.sql", "create table t (x int);"),
        ("002_wait.sql", "insert into t values (1);"),
    ];
    assert_eq!(
        migrate::run_with(&mut c, &files, &short(&opts), &quiet)
            .await
            .unwrap_err()
            .exit_code(),
        3
    );
}
