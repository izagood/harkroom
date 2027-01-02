//! Rust 릴레이의 세션 사본·presence 쓰기(C6c-3, `core/relay_live.rs`)를 실제 Postgres 로 — security C6c r1a·r1b·r2·r3.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 `scripts/db-tests.sh` 로 DB 를 넘긴다).
//! 쓰기 풀은 `HARKROOM_TEST_WRITE_DATABASE_URL`(있으면 `OPERATOR_PRIVILEGES` 만 가진 역할)이다 — 표가 모자라면 여기서 빨개진다(r3).
use harkroom_server::core::relay_live::{LiveOpts, PresenceMark, SessionLive};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// 진단(#2275 bus-e2e r2 `left: []`): 같은 바이너리의 세 시험이 병렬로 돈다 — 언제 시작·끝났고
// revoke 창이 언제였는지, on_error 가 무엇을 받았는지를 한 줄 시간표로 남겨 실패 메시지에 싣는다.
fn timeline() -> &'static Mutex<Vec<String>> {
    static T: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(vec![]))
}
fn mark(ev: impl AsRef<str>) {
    static T0: OnceLock<Instant> = OnceLock::new();
    let ms = T0.get_or_init(Instant::now).elapsed().as_millis();
    timeline()
        .lock()
        .unwrap()
        .push(format!("+{ms}ms {}", ev.as_ref()));
}
fn timeline_dump() -> String {
    timeline().lock().unwrap().join("\n  ")
}
/// 지금 DB 연결 수(역할별)와 상한 — 연결 한도에 걸렸는지 가른다.
async fn conn_report(admin: &PgPool) -> String {
    let by_role: Vec<(Option<String>, i64)> = sqlx::query_as(
        "select usename::text, count(*) from pg_stat_activity where datname = current_database() group by 1 order by 1",
    )
    .fetch_all(admin)
    .await
    .unwrap_or_default();
    let max: Option<String> = sqlx::query_scalar("show max_connections")
        .fetch_one(admin)
        .await
        .ok();
    format!("max_connections={max:?} by_role={by_role:?}")
}

async fn account(admin: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, 'Some Person', $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn rows(admin: &PgPool, agent: &str) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "select session_id, hub_epoch::text, operator_id::text from agent_session_live
          where agent_account_id = $1::uuid order by session_id",
    )
    .bind(agent)
    .fetch_all(admin)
    .await
    .unwrap()
}

fn session(id: &str, ch: &str, thread: Option<&str>) -> Value {
    json!({
        "sessionId": id, "channelId": ch, "threadRootId": thread, "harness": "claude", "mode": "mention",
        "startedAt": "2026-11-16T04:00:00.000Z", "claudePoolName": "Some Person", "viewKey": "secret-key",
    })
}

fn opts(epoch: Option<String>, errors: Arc<Mutex<Vec<String>>>) -> LiveOpts {
    LiveOpts {
        beat: Duration::from_secs(3600),
        ttl_sec: 90,
        epoch,
        on_error: Arc::new(move |what, e| {
            mark(format!("on_error {what}: {e}"));
            errors.lock().unwrap().push(what.to_owned())
        }),
        signal: false,
        upper: None,
    }
}

#[tokio::test]
async fn session_live_and_presence_against_real_schema() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    mark("live: start");
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => {
            let w = PgPool::connect(&w).await.unwrap();
            let missing = harkroom_server::write::missing_operator_privileges(&w)
                .await
                .unwrap();
            assert!(missing.is_empty(), "write role missing {missing:?}");
            w
        }
        Err(_) => admin.clone(),
    };
    let tag = format!("rl{}", std::process::id());
    let human = account(&admin, &format!("{tag}-h"), "human").await;
    let agent = account(&admin, &format!("{tag}-a"), "agent").await;
    let other = account(&admin, &format!("{tag}-b"), "agent").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let op2: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op2', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch = |name: String| {
        let admin = admin.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into channel(name, kind, visibility) values ($1, 'standard', 'private') returning id::text",
            )
            .bind(name)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    let joined = ch(format!("{tag}-in")).await;
    let foreign = ch(format!("{tag}-out")).await;
    for (c, a) in [(&joined, &agent), (&joined, &other), (&foreign, &human)] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(c)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let msg = |c: String| {
        let admin = admin.clone();
        let human = human.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
            )
            .bind(c)
            .bind(human)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    let root_in = msg(joined.clone()).await;
    let root_out = msg(foreign.clone()).await;

    let errors = Arc::new(Mutex::new(vec![]));
    let live = SessionLive::start(write.clone(), opts(None, errors.clone()))
        .await
        .unwrap();
    let epoch = live.epoch().to_owned();
    let hub_impl: String =
        sqlx::query_scalar("select impl from relay_hub where hub_epoch = $1::uuid")
            .bind(&epoch)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(hub_impl, "rust");

    // ---- r2: 멤버인 채널·그 채널의 스레드만 쓴다 ----
    live.started(&op, "r1", &agent, &session("s-ok", &joined, Some(&root_in)));
    live.started(&op, "r1", &agent, &session("s-foreign-ch", &foreign, None));
    live.started(
        &op,
        "r1",
        &agent,
        &session("s-foreign-thread", &joined, Some(&root_out)),
    );
    mark("live: r2 started x3");
    live.flush().await;
    mark("live: r2 flushed");
    let r = rows(&admin, &agent).await;
    if r != vec![("s-ok".into(), epoch.clone(), op.clone())] {
        let write_role: String = sqlx::query_scalar("select current_user::text")
            .fetch_one(&write)
            .await
            .unwrap_or_else(|e| format!("<{e}>"));
        let can_insert: Option<bool> =
            sqlx::query_scalar("select has_table_privilege($1, 'agent_session_live', 'INSERT')")
                .bind(&write_role)
                .fetch_one(&admin)
                .await
                .ok();
        let hub_alive: Option<bool> = sqlx::query_scalar(
            "select exists (select 1 from relay_hub where hub_epoch = $1::uuid)",
        )
        .bind(&epoch)
        .fetch_one(&admin)
        .await
        .ok();
        let conns = conn_report(&admin).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let later = rows(&admin, &agent).await;
        mark("live: r2 FAILED");
        panic!(
            "r2 membership: rows={r:?} rows_after_500ms={later:?}\n errors(what)={:?}\n write_role={write_role} insert_now={can_insert:?} hub_alive={hub_alive:?}\n conns: {conns}\n timeline:\n  {}",
            errors.lock().unwrap(),
            timeline_dump()
        );
    }
    // ① 이름·키 문자열이 행 어디에도 없다.
    let dump: String = sqlx::query_scalar(
        "select row_to_json(l)::text from agent_session_live l where session_id = 's-ok'",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(
        !dump.contains("Some Person") && !dump.contains("secret-key"),
        "{dump}"
    );

    // ---- ①′: 남의 에이전트가 같은 세션 id 를 보내도 주인이 안 바뀐다 ----
    live.started(&op, "r1", &other, &session("s-ok", &joined, None));
    live.ended(&other, "s-ok");
    live.flush().await;
    assert_eq!(rows(&admin, &agent).await.len(), 1);
    assert!(rows(&admin, &other).await.is_empty());

    // ---- r1a: 쓸린 뒤 되살릴 때 다른 허브로 옮겨 간 행은 덮지 않는다 ----
    live.started(&op, "r1", &agent, &session("s-moved", &joined, None));
    live.flush().await;
    sqlx::query("delete from relay_hub where hub_epoch = $1::uuid")
        .bind(&epoch)
        .execute(&admin)
        .await
        .unwrap();
    assert!(rows(&admin, &agent).await.is_empty(), "cascade");
    // 멈춘 사이 러너가 다른 허브(op2)로 옮겨 가 그 허브가 s-moved 를 썼다.
    let other_hub: String = sqlx::query_scalar(
        "insert into relay_hub (hub_epoch, impl) values (gen_random_uuid(), 'ts') returning hub_epoch::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_session_live (session_id, agent_account_id, operator_id, channel_id, harness, hub_epoch)
         values ('s-moved', $1::uuid, $2::uuid, $3::uuid, 'claude', $4::uuid)",
    )
    .bind(&agent)
    .bind(&op2)
    .bind(&joined)
    .bind(&other_hub)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(live.beat_once().await, Ok(true), "revived");
    assert_eq!(
        rows(&admin, &agent).await,
        vec![
            ("s-moved".into(), other_hub.clone(), op2.clone()),
            ("s-ok".into(), epoch.clone(), op.clone()),
        ],
        "r1a: s-ok 은 다시 쓰고 s-moved 는 덮지 않는다"
    );
    assert_eq!(
        live.beat_once().await,
        Ok(false),
        "살아 있을 때 박동은 새로 넣지 않는다"
    );

    // r1b 는 아래 `failed_rewrite_is_retried_next_beat` 가 권한을 잠시 거둬 본다.

    // ---- presence: 프레임이 오면 agent_presence 에 쓰고, 처음이면 online ----
    let online = Arc::new(Mutex::new(vec![]));
    let o = online.clone();
    let p = PresenceMark::with_timing(
        write.clone(),
        Duration::from_secs(30),
        Duration::from_secs(10),
        Some(Arc::new(move |a: &str, on: bool| {
            o.lock()
                .unwrap()
                .push(format!("{}{a}", if on { "+" } else { "-" }))
        })),
        Arc::new(|_, e| panic!("presence write failed: {e}")),
    );
    assert!(p.write(&agent).await.unwrap(), "처음은 online");
    assert!(
        !p.write(&agent).await.unwrap(),
        "살아 있으면 online 이 아니다"
    );
    sqlx::query("update agent_presence set expires_at = now() - interval '1 second' where account_id = $1::uuid")
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    assert!(p.write(&agent).await.unwrap(), "만료 뒤는 다시 online");
    p.mark(&other);
    p.mark(&other); // 10초 묶음 — 두 번째는 쓰지 않는다
    for _ in 0..50 {
        if !online.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(*online.lock().unwrap(), vec![format!("+{other}")]);
    let alive: bool = sqlx::query_scalar(
        "select expires_at > now() from agent_presence where account_id = $1::uuid",
    )
    .bind(&other)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(alive);

    // ---- ⓖ 스윕: DB 에서 만료된 것만 offline, 한 번만 ----
    online.lock().unwrap().clear();
    assert!(p.sweep_once().await.unwrap().is_empty(), "둘 다 살아 있다");
    sqlx::query("update agent_presence set expires_at = now() - interval '1 second' where account_id = $1::uuid")
        .bind(&other)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(p.sweep_once().await.unwrap(), vec![other.clone()]);
    assert_eq!(*online.lock().unwrap(), vec![format!("-{other}")]);
    assert!(
        p.sweep_once().await.unwrap().is_empty(),
        "같은 만료를 두 번 내지 않는다"
    );
    // 다른 서버(TS 폴)가 늘려 놓은 에이전트는 만료가 아니다 — 판정은 DB 시계다.
    sqlx::query("update agent_presence set expires_at = now() + interval '30 seconds' where account_id = $1::uuid")
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    assert!(p.sweep_once().await.unwrap().is_empty());
    // 만료 뒤 다음 프레임은 묶음 표시 없이 곧바로 쓰고 online 을 다시 낸다.
    online.lock().unwrap().clear();
    p.mark(&other);
    for _ in 0..50 {
        if !online.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(*online.lock().unwrap(), vec![format!("+{other}")]);

    // ---- runnerGone·announce ----
    live.beat_once().await.unwrap();
    live.replaced(
        &op,
        "r1",
        &agent,
        &[
            session("s-a", &joined, None),
            session("s-ok", &joined, None),
        ],
    );
    live.flush().await;
    let ids: Vec<String> = rows(&admin, &agent)
        .await
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(
        ids,
        vec!["s-a", "s-moved", "s-ok"],
        "r3: announce 는 그 러너의 목록이다 — 다른 기기(op2)가 든 s-moved 는 지우지 않는다"
    );

    // ---- r3: 같은 에이전트의 다른 러너가 붙었다 나가도 남의 세션 행은 남는다 ----
    let ids_now = || {
        let admin = admin.clone();
        let agent = agent.clone();
        async move {
            rows(&admin, &agent)
                .await
                .into_iter()
                .map(|r| r.0)
                .collect::<Vec<String>>()
        }
    };
    // 같은 기기의 일 없는 둘째 러너(r2)가 빈 announce 로 붙었다가 나간다.
    live.replaced(&op, "r2", &agent, &[]);
    live.flush().await;
    assert_eq!(
        ids_now().await,
        vec!["s-a", "s-moved", "s-ok"],
        "빈 announce"
    );
    live.runner_gone(&op, "r2", &agent);
    live.flush().await;
    assert_eq!(
        ids_now().await,
        vec!["s-a", "s-moved", "s-ok"],
        "둘째 러너 나감"
    );
    // 다른 기기(op2)의 러너가 이 허브에 붙어 자기 세션을 알리고, 일 없는 러너도 붙었다 나간다.
    // op2 가 이 허브에 붙었으니 다른 허브에 남은 op2 의 행(s-moved)은 옛 연결의 찌꺼기다 — op2 의 announce 가 지운다.
    live.started(
        &op2,
        "r1",
        &agent,
        &session("s-dev2", &joined, Some(&root_in)),
    );
    live.replaced(&op2, "r7", &agent, &[]);
    live.runner_gone(&op2, "r7", &agent);
    // 다른 러너가 남의 세션 id 를 알려도 주인(먼저 알린 러너)은 안 바뀐다 — 그 러너가 나가도 행이 남는다.
    live.started(&op, "r2", &agent, &session("s-dev2", &joined, None));
    live.runner_gone(&op, "r2", &agent);
    live.flush().await;
    assert_eq!(
        ids_now().await,
        vec!["s-a", "s-dev2", "s-ok"],
        "다른 기기 턴은 남는다"
    );
    // 그 스레드에서 도는 턴(thread_turns 가 읽는 조건)으로도 다른 기기의 세션이 그대로 읽힌다.
    let in_thread: Vec<String> = sqlx::query_scalar(
        "select l.session_id from agent_session_live l join relay_hub h on h.hub_epoch = l.hub_epoch
          where l.thread_root_id = $1::uuid and l.channel_id = $2::uuid
            and h.seen_at > now() - make_interval(secs => 90) order by l.session_id",
    )
    .bind(&root_in)
    .bind(&joined)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(in_thread, vec!["s-dev2"]);
    // 주인 러너가 나가면 그 러너의 것만 사라진다.
    live.runner_gone(&op2, "r1", &agent);
    live.flush().await;
    assert_eq!(ids_now().await, vec!["s-a", "s-ok"]);

    live.runner_gone(&op, "r1", &agent);
    live.flush().await;
    assert!(ids_now().await.is_empty(), "runnerGone");
    live.beat_once().await.unwrap();
    assert!(
        ids_now().await.is_empty(),
        "runnerGone 뒤는 되살리지 않는다"
    );

    // ---- 쓸기: TTL 넘긴 다른 허브만 ----
    sqlx::query(
        "update relay_hub set seen_at = now() - interval '10 minutes' where hub_epoch = $1::uuid",
    )
    .bind(&other_hub)
    .execute(&admin)
    .await
    .unwrap();
    live.beat_once().await.unwrap();
    let gone: bool = sqlx::query_scalar(
        "select not exists (select 1 from relay_hub where hub_epoch = $1::uuid)",
    )
    .bind(&other_hub)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(gone);

    live.stop().await;
    let left: bool =
        sqlx::query_scalar("select exists (select 1 from relay_hub where hub_epoch = $1::uuid)")
            .bind(&epoch)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert!(!left, "stop 은 자기 허브 줄을 지운다");
    mark("live: end");
}

/// r1b — 다시 쓰기가 실패한 세션은 표시가 남아 다음 박동에 다시 쓰인다. 실패는 채널 멤버 조회 권한을 잠시 빼서 만든다
/// (관리자 풀에서만 — 쓰기 역할이 따로 있을 때 그 역할의 권한을 거뒀다 돌려준다).
#[tokio::test]
async fn failed_rewrite_is_retried_next_beat() {
    let (Ok(url), Ok(wurl)) = (
        std::env::var("HARKROOM_TEST_DATABASE_URL"),
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL"),
    ) else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL / HARKROOM_TEST_WRITE_DATABASE_URL unset");
        return;
    };
    mark("rewrite: start");
    let admin = PgPool::connect(&url).await.unwrap();
    let write = PgPool::connect(&wurl).await.unwrap();
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&write)
        .await
        .unwrap();
    let tag = format!("rr{}", std::process::id());
    let human = account(&admin, &format!("{tag}-h"), "human").await;
    let agent = account(&admin, &format!("{tag}-a"), "agent").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'private') returning id::text",
    )
    .bind(format!("{tag}-c"))
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&ch)
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();

    let errors = Arc::new(Mutex::new(vec![]));
    let live = SessionLive::start(write.clone(), opts(None, errors.clone()))
        .await
        .unwrap();
    let epoch = live.epoch().to_owned();
    live.started(&op, "r1", &agent, &session("s1", &ch, None));
    live.flush().await;
    assert_eq!(rows(&admin, &agent).await.len(), 1);

    // 허브 줄이 쓸리고, 되살리는 박동에서 쓰기가 실패한다(INSERT 권한을 잠시 거둔다).
    sqlx::query("delete from relay_hub where hub_epoch = $1::uuid")
        .bind(&epoch)
        .execute(&admin)
        .await
        .unwrap();
    mark(format!("rewrite: revoke insert from {role}"));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "revoke insert on agent_session_live from {role}"
    )))
    .execute(&admin)
    .await
    .unwrap();
    // pg_read_all_data 로는 INSERT 가 안 된다 — 이 박동의 다시 쓰기는 실패한다.
    assert_eq!(live.beat_once().await, Ok(true));
    assert!(rows(&admin, &agent).await.is_empty());
    assert!(errors.lock().unwrap().iter().any(|w| w == "session_write"));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "grant insert on agent_session_live to {role}"
    )))
    .execute(&admin)
    .await
    .unwrap();
    mark(format!("rewrite: grant insert to {role}"));
    // 다음 박동: 줄은 이미 있다(inserted=false) — 그래도 실패 표시가 남아 다시 쓴다.
    assert_eq!(live.beat_once().await, Ok(false));
    assert_eq!(
        rows(&admin, &agent).await,
        vec![("s1".into(), epoch.clone(), op.clone())]
    );

    // 박동 밖의 쓰기(session.started)가 실패해도 같다 — 다음 박동이 다시 쓴다.
    mark(format!("rewrite: revoke insert from {role}"));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "revoke insert on agent_session_live from {role}"
    )))
    .execute(&admin)
    .await
    .unwrap();
    live.started(&op, "r1", &agent, &session("s2", &ch, None));
    live.flush().await;
    assert_eq!(rows(&admin, &agent).await.len(), 1, "s2 는 아직 없다");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "grant insert on agent_session_live to {role}"
    )))
    .execute(&admin)
    .await
    .unwrap();
    mark(format!("rewrite: grant insert to {role}"));
    assert_eq!(live.beat_once().await, Ok(false));
    let ids: Vec<String> = rows(&admin, &agent)
        .await
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(ids, vec!["s1", "s2"]);
    live.stop().await;
    mark("rewrite: end");
}

/// ⓓ 관문 알림 — 소유자에게만, 소유자를 모르면 내지 않는다(TS `onAttention`·`onAttentionCleared`).
#[tokio::test]
async fn attention_goes_to_owner_only() {
    use harkroom_server::core::relay::Attention;
    use harkroom_server::core::relay_attention::emit_attention;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    mark("attention: start");
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let tag = format!("ra{}", std::process::id());
    let owner = account(&admin, &format!("{tag}-h"), "human").await;
    let agent = account(&admin, &format!("{tag}-a"), "agent").await;
    let stray = account(&admin, &format!("{tag}-s"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let top: i64 = sqlx::query_scalar("select coalesce(max(id), 0) from event_outbox")
        .fetch_one(&admin)
        .await
        .unwrap();
    let raised = |a: &str| Attention::Raised {
        session_id: "s1".into(),
        channel_id: "c".into(),
        thread_root_id: None,
        agent_account_id: a.into(),
        claude_pool_rank: None,
        claude_account_rank: None,
    };
    assert!(
        emit_attention(&admin, &write, &raised(&agent))
            .await
            .unwrap()
    );
    let cleared = Attention::Cleared {
        session_id: "s1".into(),
        channel_id: "c".into(),
        thread_root_id: None,
        agent_account_id: agent.clone(),
    };
    assert!(emit_attention(&admin, &write, &cleared).await.unwrap());
    // 설정 없는 에이전트·uuid 아닌 id 는 내지 않는다.
    assert!(
        !emit_attention(&admin, &write, &raised(&stray))
            .await
            .unwrap()
    );
    assert!(
        !emit_attention(&admin, &write, &raised("nope"))
            .await
            .unwrap()
    );
    let ev: Vec<String> =
        sqlx::query_scalar("select event::text from event_outbox where id > $1 order by id")
            .bind(top)
            .fetch_all(&admin)
            .await
            .unwrap();
    let ev: Vec<Value> = ev
        .iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0]["type"], "agent.attention");
    assert_eq!(ev[0]["agentHandle"], format!("{tag}-a"));
    assert_eq!(ev[0]["audience"], json!([owner]));
    assert_eq!(ev[1]["type"], "agent.attention.cleared");
    assert_eq!(ev[1]["audience"], json!([owner]));
    mark("attention: end");
}

/// R1 — 세션 행이 생기거나 사라지면 그 스레드에 `thread.turns.changed` 가 한 줄씩 나간다. 값은 싣지 않는다.
#[tokio::test]
async fn turn_signal_follows_session_rows() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    mark("signal: start");
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => {
            let w = PgPool::connect(&w).await.unwrap();
            use harkroom_server::core::thread_turns as t;
            let missing = harkroom_server::write::missing_in(
                &w,
                t::THREAD_TURNS_SIGNAL_PRIVILEGES,
                t::THREAD_TURNS_SIGNAL_SEQUENCE_PRIVILEGES,
            )
            .await
            .unwrap();
            assert!(missing.is_empty(), "write role missing {missing:?}");
            w
        }
        Err(_) => admin.clone(),
    };
    let tag = format!("rs{}", std::process::id());
    let human = account(&admin, &format!("{tag}-h"), "human").await;
    let agent = account(&admin, &format!("{tag}-a"), "agent").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'private') returning id::text",
    )
    .bind(format!("{tag}-c"))
    .fetch_one(&admin)
    .await
    .unwrap();
    for a in [&agent, &human] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
    )
    .bind(&ch)
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let top: i64 = sqlx::query_scalar("select coalesce(max(id), 0) from event_outbox")
        .fetch_one(&admin)
        .await
        .unwrap();
    let signals = || {
        let admin = admin.clone();
        let root = root.clone();
        async move {
            let ev: Vec<String> = sqlx::query_scalar(
                "select event::text from event_outbox
                  where id > $1 and event->>'type' = 'thread.turns.changed' and event->>'rootId' = $2 order by id",
            )
            .bind(top)
            .bind(&root)
            .fetch_all(&admin)
            .await
            .unwrap();
            ev.iter()
                .map(|s| serde_json::from_str::<Value>(s).unwrap())
                .collect::<Vec<_>>()
        }
    };

    let errors = Arc::new(Mutex::new(vec![]));
    let live = SessionLive::start(
        write.clone(),
        LiveOpts {
            signal: true,
            ..opts(None, errors.clone())
        },
    )
    .await
    .unwrap();

    // 시작 → 한 줄. 받는 사람은 비공개 채널의 멤버이고, 값(에이전트·세션)은 싣지 않는다.
    live.started(&op, "r1", &agent, &session("s1", &ch, Some(&root)));
    live.flush().await;
    let ev = signals().await;
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0]["channelId"], json!(ch));
    let mut aud: Vec<String> = serde_json::from_value(ev[0]["audience"].clone()).unwrap();
    aud.sort();
    let mut want = vec![agent.clone(), human.clone()];
    want.sort();
    assert_eq!(aud, want);
    let mut keys: Vec<&String> = ev[0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["audience", "channelId", "rootId", "type"]);

    // 같은 세션을 다시 알려도(announce) 행이 새로 생기지 않으면 줄이 없다.
    live.replaced(&op, "r1", &agent, &[session("s1", &ch, Some(&root))]);
    live.flush().await;
    assert_eq!(signals().await.len(), 1);

    // 뿌리가 없는 세션(채널 최상위)은 신호를 내지 않는다.
    live.started(&op, "r1", &agent, &session("s0", &ch, None));
    live.flush().await;
    assert_eq!(signals().await.len(), 1);

    // 끝 → 한 줄 더.
    live.ended(&agent, "s1");
    live.flush().await;
    assert_eq!(signals().await.len(), 2);

    // 러너가 끊겨 지워질 때도 한 줄(같은 스레드의 두 세션은 한 줄로).
    live.started(&op, "r1", &agent, &session("s2", &ch, Some(&root)));
    live.started(&op, "r1", &agent, &session("s3", &ch, Some(&root)));
    live.flush().await;
    assert_eq!(signals().await.len(), 4);
    live.runner_gone(&op, "r1", &agent);
    live.flush().await;
    assert_eq!(signals().await.len(), 5);
    assert!(rows(&admin, &agent).await.is_empty());

    live.stop().await;
    assert!(errors.lock().unwrap().is_empty(), "{}", timeline_dump());
    mark("signal: end");
}

/// r2 — 공개 채널에서는 멤버가 아닌 에이전트의 턴도 남는다. 비공개 채널과 DM 은 멤버일 때만이고, 스레드 뿌리는 늘 그 채널의 글이어야 한다.
#[tokio::test]
async fn public_channel_records_non_member_turns() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let tag = format!("rp{}", std::process::id());
    let human = account(&admin, &format!("{tag}-h"), "human").await;
    let agent = account(&admin, &format!("{tag}-a"), "agent").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    // (채널, 그 채널의 글) — 에이전트는 어디에도 멤버가 아니다.
    let mut spots = vec![];
    for (name, kind, visibility) in [
        ("pub", "standard", "public"),
        ("pub2", "standard", "public"),
        ("priv", "standard", "private"),
        ("dm", "dm", "private"),
        // 종류가 DM 이면 공개로 적혀 있어도 공개 채널이 아니다.
        ("dm2", "dm", "public"),
    ] {
        let c: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility) values ($1, $2, $3) returning id::text",
        )
        .bind(format!("{tag}-{name}"))
        .bind(kind)
        .bind(visibility)
        .fetch_one(&admin)
        .await
        .unwrap();
        let m: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        )
        .bind(&c)
        .bind(&human)
        .fetch_one(&admin)
        .await
        .unwrap();
        spots.push((c, m));
    }
    let [public, public2, private, dm, dm2] = &spots[..] else {
        unreachable!()
    };
    let errors = Arc::new(Mutex::new(vec![]));
    let live = SessionLive::start(write, opts(None, errors.clone()))
        .await
        .unwrap();
    let missing = "00000000-0000-4000-8000-000000000998".to_string();
    for (id, channel, thread) in [
        ("p-thread", &public.0, Some(&public.1)),
        ("p-top", &public.0, None),
        ("x-other-public-thread", &public.0, Some(&public2.1)),
        ("x-private-thread", &public.0, Some(&private.1)),
        ("x-private", &private.0, Some(&private.1)),
        ("x-dm", &dm.0, Some(&dm.1)),
        ("x-dm-public", &dm2.0, Some(&dm2.1)),
        ("x-no-channel", &missing, None),
    ] {
        live.started(
            &op,
            "r1",
            &agent,
            &session(id, channel, thread.map(String::as_str)),
        );
    }
    live.flush().await;
    let ids = |r: Vec<(String, String, String)>| r.into_iter().map(|x| x.0).collect::<Vec<_>>();
    assert_eq!(ids(rows(&admin, &agent).await), ["p-thread", "p-top"]);

    // 비공개 채널도 멤버가 되면 남는다.
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&private.0)
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    live.started(
        &op,
        "r1",
        &agent,
        &session("p-joined", &private.0, Some(&private.1)),
    );
    live.flush().await;
    assert_eq!(
        ids(rows(&admin, &agent).await),
        ["p-joined", "p-thread", "p-top"]
    );
    assert!(errors.lock().unwrap().is_empty());
}
