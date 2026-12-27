//! `db_trace::watch` — 읽기 풀이 쓰기 풀과 **다른 계정**일 때. PostgreSQL 은 다른 역할의 연결 상태를 가리므로, 읽기 역할로 쥔 감시 연결이
//! 있어야 `pool busy` 의 상태와 읽기의 `lock wait` 가 남는다. 역할 둘을 만들어 실제 DB 로 본다.
//! `HARKROOM_TEST_DATABASE_URL`(슈퍼유저) 이 없으면 건너뛴다. 줄 모으기(`tap`)가 프로세스에 하나라 시험 하나에서 차례로 본다.
use harkroom_server::db_trace::{self, Pace};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgPool};
use std::time::{Duration, Instant};

const SECRET: &str = "hunter2-do-not-log";

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// 접속 주소의 계정만 바꾼다.
fn with_role(url: &str, role: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap();
    let host = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    format!("{scheme}://{role}:{role}@{host}")
}

async fn named_pool(url: &str, name: &'static str, max: u32) -> PgPool {
    db_trace::with_work(PgPoolOptions::new().max_connections(max), name)
        .connect_with(db_trace::options(url, name).unwrap())
        .await
        .unwrap()
}

/// 그 역할이 쥔 감시 연결 수.
async fn watchers(admin: &PgPool, role: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from pg_stat_activity where usename = $1 and application_name like 'hk-watch%'",
    )
    .bind(role)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 줄인 간격(운영 기본은 2초·10초·10초). `every` 는 읽기 감시가 붙는 시간보다 넉넉해야 한다 — 첫 `pool busy` 는 두 번째 훑기에 나온다.
const PACE: Pace = Pace {
    every: Duration::from_millis(500),
    retry: Duration::from_millis(1_500),
    busy: Duration::from_secs(10),
};

type Watch = tokio::task::JoinHandle<()>;

fn start(url: &str, read_url: Option<&str>, pool: &PgPool, pace: Pace) -> Watch {
    db_trace::tap();
    tokio::spawn(db_trace::watch_paced(
        url.to_owned(),
        read_url.map(str::to_owned),
        vec![("read_pool_full", pool.clone())],
        pace,
    ))
}

async fn stop(w: Watch) -> Vec<String> {
    w.abort();
    let _ = w.await;
    db_trace::tapped()
}

/// `ok` 인 줄이 모일 때까지 기다린다.
async fn until(what: &str, ok: impl Fn(&[String]) -> bool) {
    let end = Instant::now() + secs(30);
    while !ok(&db_trace::tapped()) {
        assert!(Instant::now() < end, "{what}: {:#?}", db_trace::tapped());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 그 역할의 감시 연결이 `n` 개가 될 때까지 기다린다.
async fn until_watchers(admin: &PgPool, role: &str, n: i64) {
    let end = Instant::now() + secs(30);
    loop {
        let now = watchers(admin, role).await;
        if now == n {
            return;
        }
        assert!(Instant::now() < end, "감시 연결이 {n}개가 아니라 {now}개다");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn has(lines: &[String], kind: &str, all: &[&str]) -> bool {
    lines
        .iter()
        .any(|l| l.starts_with(&format!("db-trace: {kind} ")) && all.iter().all(|h| l.contains(h)))
}

#[tokio::test(flavor = "multi_thread")]
async fn read_role_is_seen_by_its_own_watch() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let tag = std::process::id();
    let (ro, rw) = (format!("dtr_ro_{tag}"), format!("dtr_rw_{tag}"));
    sqlx::raw_sql(AssertSqlSafe(format!(
        "create table dtr_t(v text); create role {ro} login password '{ro}'; create role {rw} login password '{rw}'; \
         grant select on dtr_t to {ro}; grant all on dtr_t to {rw}"
    )))
    .execute(&admin)
    .await
    .unwrap();
    let (ro_url, rw_url) = (with_role(&url, &ro), with_role(&url, &rw));

    // 쓰기 연결이 표를 잠그고, 읽기 풀 둘은 하나가 그 잠금을, 하나가 pg_sleep 을 기다린다.
    let read = named_pool(&ro_url, "hk-read", 2).await;
    let write = named_pool(&rw_url, "hk-write", 1).await;
    let mut holder = write.begin().await.unwrap();
    sqlx::query("lock table dtr_t in access exclusive mode")
        .execute(&mut *holder)
        .await
        .unwrap();
    let (r1, r2) = (read.clone(), read.clone());
    let blocked = tokio::spawn(db_trace::scope("GET /blocked/:id".into(), async move {
        sqlx::query("select count(*) from dtr_t where v = $1")
            .bind(SECRET)
            .execute(&r1)
            .await
    }));
    let sleeping = tokio::spawn(db_trace::scope("GET /sleeping/:id".into(), async move {
        sqlx::query("select pg_sleep(300), $1::text")
            .bind(SECRET)
            .execute(&r2)
            .await
    }));

    // ① 쓰기 역할 하나로만 보면 읽기 연결은 `hidden` 이고 잠금 대기가 안 남는다.
    let w = start(&rw_url, None, &read, PACE);
    until("쓰기 감시의 pool busy", |l| {
        has(l, "pool busy", &["/blocked/"])
    })
    .await;
    // 잠금 대기는 1초를 넘겨야 적힌다 — 안 남는 것을 보려면 그보다 오래 더 훑는다.
    tokio::time::sleep(secs(2)).await;
    let one = stop(w).await;
    assert!(
        has(&one, "pool busy", &["/blocked/", "state=\"hidden\""]),
        "{one:#?}"
    );
    assert!(!has(&one, "lock wait", &["/blocked/"]), "{one:#?}");

    // ② 읽기 역할로 하나 더 보면 실제 상태와 잠금 대기가 남고, 같은 연결을 두 번 적지 않는다.
    let w = start(&rw_url, Some(&ro_url), &read, PACE);
    until("읽기 감시의 줄", |l| {
        has(l, "pool busy", &["/blocked/"])
            && has(l, "pool busy", &["/sleeping/"])
            && has(l, "lock wait", &["/blocked/"])
    })
    .await;
    // 두 번 적는지 보려고 몇 번 더 훑는다.
    tokio::time::sleep(secs(2)).await;
    let two = stop(w).await;
    let blocked_busy: Vec<_> = two
        .iter()
        .filter(|l| l.starts_with("db-trace: pool busy ") && l.contains("/blocked/"))
        .collect();
    assert_eq!(blocked_busy.len(), 1, "{two:#?}");
    assert!(
        blocked_busy[0].contains("state=\"active\" wait=Lock:relation"),
        "{two:#?}"
    );
    assert!(
        has(
            &two,
            "pool busy",
            &["/sleeping/", "state=\"active\" wait=Timeout:PgSleep"]
        ),
        "{two:#?}"
    );
    assert!(
        has(
            &two,
            "lock wait",
            &[
                "work=\"hk-read GET /blocked/:id\"",
                "lock=relation:dtr_t",
                " | by ",
                "work=\"hk-write"
            ]
        ),
        "{two:#?}"
    );
    assert!(!two.iter().any(|l| l.contains("hidden")), "{two:#?}");

    // ③ 읽기 감시가 끊기고 다시 못 붙어도 쓰기 감시는 돌고, 읽기 연결은 예전처럼 `hidden` 으로 남는다. 풀리면 다시 붙는다.
    let pace = Pace {
        busy: secs(2),
        ..PACE
    };
    let w = start(&rw_url, Some(&ro_url), &read, pace);
    until_watchers(&admin, &ro, 1).await;
    until_watchers(&admin, &rw, 1).await;
    until("끊기 전 읽기 감시", |l| {
        has(l, "lock wait", &["/blocked/"])
    })
    .await;
    let before = db_trace::tapped();
    db_trace::tap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "alter role {ro} nologin; select pg_terminate_backend(pid) from pg_stat_activity \
         where usename = '{ro}' and application_name like 'hk-watch%'"
    )))
    .execute(&admin)
    .await
    .unwrap();
    until("끊긴 뒤의 줄", |l| {
        has(l, "watch", &["read off cause="])
            && has(l, "pool busy", &["/blocked/", "state=\"hidden\""])
    })
    .await;
    // 다시 붙기를 적어도 한 번 실패한다.
    tokio::time::sleep(pace.retry + secs(1)).await;
    let cut = db_trace::tapped();
    assert!(!has(&cut, "watch", &["read on again"]), "{cut:#?}");
    assert!(has(&cut, "watch", &["read off cause="]), "{cut:#?}");
    assert!(!has(&cut, "watch off", &[]), "{cut:#?}");
    assert!(
        has(&cut, "pool busy", &["/blocked/", "state=\"hidden\""]),
        "{cut:#?}"
    );
    assert_eq!(watchers(&admin, &rw).await, 1);
    sqlx::raw_sql(AssertSqlSafe(format!("alter role {ro} login")))
        .execute(&admin)
        .await
        .unwrap();
    until("다시 붙은 줄", |l| has(l, "watch", &["read on again"])).await;
    assert_eq!(watchers(&admin, &ro).await, 1);
    let back = stop(w).await;

    // ④ 두 주소의 역할이 같으면 감시 연결은 하나뿐이고, 그 하나로 다 보인다.
    until_watchers(&admin, &ro, 0).await;
    until_watchers(&admin, &rw, 0).await;
    let w = start(&ro_url, Some(&ro_url), &read, PACE);
    until("한 역할 감시의 줄", |l| {
        has(l, "lock wait", &["/blocked/"]) && has(l, "pool busy", &["/blocked/"])
    })
    .await;
    // 연결을 하나 더 쥔다면 이 사이에 붙는다.
    tokio::time::sleep(secs(1)).await;
    assert_eq!(watchers(&admin, &ro).await, 1);
    let same = stop(w).await;
    assert!(has(&same, "lock wait", &["/blocked/"]), "{same:#?}");
    assert!(
        !has(&same, "pool busy", &["work=\"hk-read", "hidden"]),
        "{same:#?}"
    );

    for l in one
        .iter()
        .chain(&two)
        .chain(&before)
        .chain(&back)
        .chain(&same)
    {
        println!("{l}");
        assert!(!l.contains("hunter2"), "값이 남았다: {l}");
        assert!(
            !l.contains("$1") && !l.contains("pg_sleep("),
            "SQL 원문이 남았다: {l}"
        );
        assert!(
            !l.contains(&ro) && !l.contains(&rw),
            "계정 이름이 남았다: {l}"
        );
    }

    blocked.abort();
    sleeping.abort();
    drop(holder);
    sqlx::raw_sql(AssertSqlSafe(format!(
        "select pg_terminate_backend(pid) from pg_stat_activity where usename in ('{ro}', '{rw}'); \
         drop owned by {ro}, {rw}; drop role {ro}, {rw}"
    )))
    .execute(&admin)
    .await
    .unwrap();
}
