//! 구독 풀이 바뀌면 기기가 [다시 시작]·재접속 없이 새 정의(`linePools`)를 받는지 실제 Postgres 와 가짜 기기 셋으로 본다.
//! 도는 기기를 「쓰는 차례」의 줄에서 정할 때(`run_device`) 정의가 가고 거둬지는 기기도 같은 판에서 본다.
//! 기기 하나는 배정, 하나는 허용 줄로만 이 에이전트를 돌리고, 셋째는 같은 주인이지만 상관없는 기기다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::cred_tier;
use harkroom_server::core::events::Hub;
use harkroom_server::core::exec_combo_routes::{self, ExecComboState};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, process_hub, set_process_hub};
use harkroom_server::core::{
    agent_disable, device_allow, exec_credential_routes, exec_key_central, exec_key_edit,
    exec_key_enter, exec_key_replace, exec_line_device, gate_shadow, msg_post::PostState,
    run_device, run_device_notice, secret_device,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn id(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.execute(pool).await.unwrap();
}

async fn req(base: &str, m: Method, path: &str, tok: &str, body: &str) -> (StatusCode, Value) {
    let bearer = format!("Bearer {tok}");
    let mut h = vec![("authorization", bearer.as_str())];
    if !body.is_empty() {
        h.push(("content-type", "application/json"));
    }
    let (s, _, b) = common::send(base, m, path, &h, body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

async fn say(ws: &mut Ws, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

/// 붙어서 hello(풀 이름 목록)를 보낸다.
async fn hello(base: &str, token: &str, pools: Value) -> Ws {
    let mut r = format!("{}/operator", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(r).await.unwrap().0;
    say(
        &mut ws,
        json!({ "type": "hello", "accountPools": { "claude-code": pools } }),
    )
    .await;
    ws
}

/// 조용해질 때까지 온 `assign` 의 (에이전트, 풀 이름들).
async fn assigns(ws: &mut Ws) -> Vec<(String, Vec<String>)> {
    let mut seen = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(1500), ws.next()).await {
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        if v["type"] == "assign" {
            let pools = v["definition"]["linePools"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| p["name"].as_str().unwrap().to_owned())
                .collect();
            seen.push((v["agentId"].as_str().unwrap().to_owned(), pools));
        }
    }
    seen
}

async fn lock(pool: &PgPool, sql: &'static str) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(sql).execute(&mut *tx).await.unwrap();
    tx
}

/// 이 DB 에 잠금을 기다리는 문장이 있나.
async fn lock_wait(pool: &PgPool) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from pg_locks where not granted \
           and database = (select oid from pg_database where datname = current_database()))",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn waiting(pool: &PgPool) {
    for _ in 0..200 {
        if lock_wait(pool).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("잠금을 기다리지 않는다");
}

/// 시험마다 새로 세우는 판 — 사람 하나, 에이전트 하나, 기기 셋(배정 · 허용 줄만 · 상관없음).
struct World {
    pool: PgPool,
    base: String,
    human: String,
    sess: String,
    bot: String,
    ops: Vec<(String, String)>,
}

/// 키 넣기·기기 고르기·고치기·지우기와 키 연결 길. 키 파일은 시험용이다.
async fn key_routes(write: &PgPool, auth: AuthPools) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("pool-change-push-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 이 이름은 바로 아래에서만 읽는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    secret_device::enable(secret_device::Mode::On);
    exec_line_device::enable();
    exec_line_device::enable_set();
    exec_key_central::enable();
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let store = async || {
        exec_key_enter::load_state(write.clone(), trust.clone())
            .await
            .unwrap()
            .expect("the test key opens the store")
    };
    let auth = || AuthPools {
        read: auth.read.clone(),
        write: auth.write.clone(),
    };
    let links = ExecComboState {
        write: write.clone(),
        trust: trust.clone(),
    };
    exec_key_enter::routes(store().await, auth(), cors.clone())
        .router
        .merge(exec_key_central::routes(store().await, auth(), cors.clone()).router)
        .merge(exec_key_edit::routes(store().await, auth(), cors.clone()).router)
        .merge(exec_key_replace::routes(store().await, auth(), cors.clone()).router)
        .merge(exec_combo_routes::routes(links, auth(), cors).router)
}

async fn world() -> Option<World> {
    world_with(false).await
}

async fn world_with(with_keys: bool) -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let tag = format!("pcp{}", std::process::id());
    let human = id(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[&format!("{tag}-human")],
    )
    .await;
    let bot = id(
        &pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[&format!("{tag}-bot")],
    )
    .await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &human],
    )
    .await;
    let sess = format!("{tag}-sess");
    run(
        &pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&sess), &human],
    )
    .await;

    // 운영과 같은 스위치 — 프로세스에 하나다(nextest 는 시험마다 프로세스를 따로 띄운다).
    cred_tier::enable(cred_tier::Mode::On);
    gate_shadow::enable(write.clone(), true);
    device_allow::enable(write.clone());
    device_allow::enable_manage();
    device_allow::enable_lines();
    set_process_hub(OperatorHub::new());
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(write.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let hour = Duration::from_secs(3600);
    let core = OperatorCore::new(
        pool.clone(),
        write.clone(),
        trust.clone(),
        Hub::new(),
        process_hub().unwrap(),
        OpTiming {
            heartbeat: hour,
            last_seen_write: hour,
            revalidate: hour,
            cap_touch: hour,
            ..OpTiming::default()
        },
    );
    let app = router(core, auth(), cors.clone()).merge(
        exec_credential_routes::routes(
            ExecComboState {
                write: write.clone(),
                trust,
            },
            auth(),
            cors,
            with_keys,
            false,
            with_keys,
        )
        .router,
    );
    let app = match with_keys {
        false => app,
        true => app.merge(key_routes(&write, auth()).await).merge(
            axum::Router::new()
                .route(
                    "/accounts/agents/{id}/allowed-operators/{operatorId}",
                    axum::routing::put(device_allow::add_route),
                )
                .route_layer(axum::middleware::from_fn_with_state(
                    auth(),
                    harkroom_server::auth::layer,
                )),
        ),
    };
    let base = format!("http://{}", common::serve(app).await);

    let mut ops = Vec::new();
    for n in ["one", "two", "three"] {
        let (s, rc) = req(
            &base,
            Method::POST,
            "/operators/register-codes",
            &sess,
            "{}",
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{rc}");
        let body = json!({ "code": rc["code"], "name": format!("{tag}-{n}") }).to_string();
        let (s, c) = req(&base, Method::POST, "/operators/claim", &sess, &body).await;
        assert_eq!(s, StatusCode::OK, "{c}");
        ops.push((
            c["operator"]["id"].as_str().unwrap().to_owned(),
            c["token"].as_str().unwrap().to_owned(),
        ));
    }
    run(
        &pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &ops[0].0, &human],
    )
    .await;
    run(
        &pool,
        "insert into agent_operator_allow(agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &ops[1].0, &human],
    )
    .await;
    Some(World {
        pool,
        base,
        human,
        sess,
        bot,
        ops,
    })
}

#[tokio::test]
async fn devices_learn_pool_changes_without_a_restart() {
    let Some(World {
        pool,
        base,
        human,
        sess,
        bot,
        ops,
    }) = world().await
    else {
        return;
    };
    // 둘째·셋째 기기에만 풀이 있다. 아직 아무 줄에도 안 넣었으니 정의에 풀이 없다.
    let mut one = hello(&base, &ops[0].1, json!([])).await;
    let mut two = hello(&base, &ops[1].1, json!(["team"])).await;
    let mut three = hello(&base, &ops[2].1, json!(["team"])).await;
    let plain = vec![(bot.clone(), vec![])];
    let with = vec![(bot.clone(), vec!["team".to_owned()])];
    assert_eq!(assigns(&mut one).await, plain);
    assert_eq!(assigns(&mut two).await, plain);
    assert!(assigns(&mut three).await.is_empty());
    let line = id(
        &pool,
        "select id::text from exec_credential where kind = 'pool' and pool_name = 'team' and owner_account_id = $1::uuid",
        &[&human],
    )
    .await;

    // 풀을 넣는다 → 풀이 있는 기기가 바로 안다. 돌릴 수 없는 셋째 기기에는 아무것도 가지 않는다.
    let path = format!("/exec/agents/{bot}/credentials/{line}");
    let (s, b) = req(&base, Method::PUT, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(assigns(&mut two).await, with);
    assert_eq!(assigns(&mut one).await, plain, "이 기기에는 그 풀이 없다");
    assert!(assigns(&mut three).await.is_empty());

    // 첫 기기에 그 풀이 생긴다(붙어 있는 채로) → 그 기기에만 간다.
    say(
        &mut one,
        json!({ "type": "account.pools", "accountPools": { "claude-code": ["team"] } }),
    )
    .await;
    assert_eq!(assigns(&mut one).await, with);
    assert!(assigns(&mut two).await.is_empty());

    // 풀이 아닌 줄(하나뿐인 「이 기기 로그인」)은 기기에 알릴 것이 없다.
    let key = id(
        &pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    let other = format!("/exec/agents/{bot}/credentials/{key}");
    let (s, b) = req(&base, Method::PUT, &other, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert!(assigns(&mut two).await.is_empty());

    // 끊긴 사이 풀을 뺀다 → 붙어 있는 기기는 바로, 끊겼던 기기는 다시 붙을 때 안다.
    two.close(None).await.unwrap();
    drop(two);
    let (s, b) = req(&base, Method::DELETE, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(assigns(&mut one).await, plain);
    let mut two = hello(&base, &ops[1].1, json!(["team"])).await;
    assert_eq!(assigns(&mut two).await, plain);

    // 줄을 통째로 지워도 그 줄을 쓰던 에이전트의 기기가 안다.
    let (s, _) = req(&base, Method::PUT, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(assigns(&mut one).await, with);
    let gone = format!("/exec/credentials/{line}");
    let (s, b) = req(&base, Method::DELETE, &gone, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(assigns(&mut one).await, plain);

    // 줄을 지우는 커밋의 답을 기다리다 요청이 끊겨도, 지워졌으면 기기가 안다.
    one.close(None).await.unwrap();
    let mut one = hello(&base, &ops[0].1, json!(["team"])).await;
    assert_eq!(assigns(&mut one).await, plain);
    let line = id(
        &pool,
        "select id::text from exec_credential where kind = 'pool' and pool_name = 'team' and owner_account_id = $1::uuid",
        &[&human],
    )
    .await;
    let path = format!("/exec/agents/{bot}/credentials/{line}");
    let (s, b) = req(&base, Method::PUT, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(assigns(&mut one).await, with);
    for sql in [
        "create function hold_commit() returns trigger language plpgsql as $$ begin \
           perform pg_advisory_xact_lock_shared(77); return null; end $$",
        "create constraint trigger hold_commit after delete on exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
    ] {
        run(&pool, sql, &[]).await;
    }
    let tx = lock(&pool, "select pg_advisory_xact_lock(77)").await;
    let (b2, s2) = (base.clone(), sess.clone());
    let gone = format!("/exec/credentials/{line}");
    let job = tokio::spawn(async move { req(&b2, Method::DELETE, &gone, &s2, "").await });
    waiting(&pool).await;
    job.abort();
    let _ = job.await;
    assert!(assigns(&mut one).await.is_empty());
    tx.rollback().await.unwrap();
    assert_eq!(assigns(&mut one).await, plain);

    // 풀 목록 읽기가 멈추면 목록이 빠진 정의를 보내지 않고 오류로 끝난다 — 버려진 읽기도 DB 에 남지 않는다.
    let tx = lock(
        &pool,
        "lock table agent_exec_credential in access exclusive mode",
    )
    .await;
    let hub = process_hub().unwrap();
    let push = agent_disable::push_lines(&pool, &hub, &bot, None);
    let (sent, ()) = tokio::join!(push, waiting(&pool));
    assert!(sent.is_err());
    assert!(!lock_wait(&pool).await, "버려진 읽기가 DB 에 남았다");
    tx.rollback().await.unwrap();
    assert!(assigns(&mut one).await.is_empty());
}

/// 조용해질 때까지 온 정의 프레임 — `assign` 은 풀 표지까지(`assign`·`assign+pool`), `synced` 는 이 에이전트가 들었을 때만.
async fn told(ws: &mut Ws, bot: &str) -> Vec<&'static str> {
    let mut seen = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(1500), ws.next()).await {
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        let mine = v["agentId"] == bot;
        match v["type"].as_str().unwrap() {
            "assign" if mine && v["definition"]["runnerPool"] == true => seen.push("assign+pool"),
            "assign" if mine => seen.push("assign"),
            "unassign" if mine => seen.push("unassign"),
            "assign.synced" if v["agentIds"].as_array().unwrap().contains(&json!(bot)) => {
                seen.push("synced")
            }
            _ => {}
        }
    }
    seen
}

/// 줄에서 정하면: 풀이 있는 기기 전부가 정의를 받고, 풀·로그인·줄이 빠진 기기는 바로 거둬진다. 배정은 어느 쪽도 바꾸지 않는다.
#[tokio::test]
async fn turned_on_definitions_follow_the_lines() {
    let Some(World {
        pool,
        base,
        human,
        sess,
        bot,
        ops,
    }) = world().await
    else {
        return;
    };
    run_device::enable(pool.clone());
    run_device_notice::enable(PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    })
    .await
    .unwrap();
    // 새로 돌 수 있게 된 기기의 알림 수 — 줄을 바꾸는 요청과 기기의 보고가 저마다 부른다.
    let heard = async || {
        id(
            &pool,
            "select count(*)::text from message where author_id = $1::uuid and meta ? 'runDevice'",
            &[&bot],
        )
        .await
    };
    let mut one = hello(&base, &ops[0].1, json!([])).await;
    let mut two = hello(&base, &ops[1].1, json!(["team"])).await;
    let mut three = hello(&base, &ops[2].1, json!(["team"])).await;
    macro_rules! all {
        () => {
            tokio::join!(
                told(&mut one, &bot),
                told(&mut two, &bot),
                told(&mut three, &bot)
            )
        };
    }
    // 돈 적이 없고 줄도 정하지 않은 새 에이전트 — 배정 기기만 받는다.
    assert_eq!(all!(), (vec!["assign", "synced"], vec![], vec![]));
    // 이제 줄을 정한 에이전트로 본다 — 목록이 비어 있어 배정은 근거가 아니다.
    run(
        &pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&bot],
    )
    .await;

    let line = id(
        &pool,
        "select id::text from exec_credential where kind = 'pool' and pool_name = 'team' and owner_account_id = $1::uuid",
        &[&human],
    )
    .await;
    let path = format!("/exec/agents/{bot}/credentials/{line}");
    let (s, b) = req(&base, Method::PUT, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let pushed = vec!["assign+pool"];
    // 배정됐지만 풀이 없는 기기는 받지 않는다(남아 있던 것이 있으면 거둔다).
    assert_eq!(all!(), (vec!["unassign"], pushed.clone(), pushed.clone()));
    assert_eq!(heard().await, "2");

    // 배정 기기에 풀이 생기고, 둘째 기기의 로그인이 모두 풀린다 — 각각 그 기기에만 간다.
    say(
        &mut one,
        json!({ "type": "account.pools", "accountPools": { "claude-code": ["team"] } }),
    )
    .await;
    say(
        &mut two,
        json!({ "type": "account.pools", "accountPools": { "claude-code": ["team"] },
            "accountPoolSizes": { "claude-code": { "team": { "accounts": 1, "usable": 0 } } } }),
    )
    .await;
    assert_eq!(all!(), (vec!["assign"], vec!["unassign"], vec![]));
    assert_eq!(heard().await, "3");

    // 배정을 풀어도 풀이 있는 기기는 계속 돈다.
    let assignment = format!("/accounts/agents/{bot}/assignment");
    let (s, b) = req(&base, Method::DELETE, &assignment, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(all!(), (vec![], vec!["unassign"], vec![]));

    // 다시 붙으면 셈에 든 것만 묶음에 실린다.
    one.close(None).await.unwrap();
    let mut one = hello(&base, &ops[0].1, json!(["team"])).await;
    assert_eq!(told(&mut one, &bot).await, ["assign+pool", "synced"]);

    // [다시 시작]도 셈에 든 기기로만 간다.
    let restart = format!("/accounts/agents/{bot}/restart");
    let (s, b) = req(&base, Method::POST, &restart, &sess, "{}").await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let (a, b, c) = tokio::join!(
        told(&mut one, &bot),
        told(&mut two, &bot),
        told(&mut three, &bot)
    );
    assert_eq!((a, b, c), (pushed.clone(), vec![], pushed));

    // 줄을 빼면 모두 거둔다.
    let (s, b) = req(&base, Method::DELETE, &path, &sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let gone = vec!["unassign"];
    let (a, b, c) = tokio::join!(
        told(&mut one, &bot),
        told(&mut two, &bot),
        told(&mut three, &bot)
    );
    assert_eq!((a, b, c), (gone.clone(), gone.clone(), gone));
}

/// 줄에서 정하면: 끝까지 읽은 보고에서 빠진 풀은 그 기기에서만 거두고, 다시 올라오면 되살린다. 쓰는 차례와 있음 줄은 지우지 않는다.
#[tokio::test]
async fn turned_on_a_missing_pool_rests_and_comes_back() {
    let Some(w) = world().await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let report = |ty: &str, names: Value, complete: Value| json!({ "type": ty, "accountPools": { "claude-code": names }, "accountPoolsComplete": complete });
    let read = json!(["claude-code"]);
    let mut one = hello(&w.base, &w.ops[0].1, json!(["team", "side"])).await;
    let mut two = hello(&w.base, &w.ops[1].1, json!(["team"])).await;
    told(&mut one, &w.bot).await;
    told(&mut two, &w.bot).await;
    run(
        &w.pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&w.bot],
    )
    .await;
    let line = id(
        &w.pool,
        "select id::text from exec_credential where kind = 'pool' and pool_name = 'team' and owner_account_id = $1::uuid",
        &[&w.human],
    )
    .await;
    let path = format!("/exec/agents/{}/credentials/{line}", w.bot);
    let (s, b) = req(&w.base, Method::PUT, &path, &w.sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(told(&mut one, &w.bot).await, ["assign"]);
    assert_eq!(told(&mut two, &w.bot).await, ["assign+pool"]);

    // 끝까지 읽지 못한 보고에서 빠진 것은 모름이다 — 그대로 둔다.
    say(&mut one, report("hello", json!(["side"]), json!([]))).await;
    assert_eq!(told(&mut one, &w.bot).await, ["assign", "synced"]);
    // 하나만 빠져도, 하나도 없어도 「지금 없음」이다.
    say(
        &mut one,
        report("account.pools", json!(["side"]), read.clone()),
    )
    .await;
    assert_eq!(told(&mut one, &w.bot).await, ["unassign"]);
    say(&mut two, report("account.pools", json!([]), read.clone())).await;
    assert_eq!(told(&mut two, &w.bot).await, ["unassign"]);
    let kept = "select (select count(*) from agent_exec_credential where agent_id = $1::uuid)::text || ' ' || \
                       (select count(*) from credential_presence where credential_id = $2::uuid)::text";
    assert_eq!(id(&w.pool, kept, &[&w.bot, &line]).await, "1 2");

    // 간격 안에 돌아온 보고도 버리지 않는다.
    say(
        &mut one,
        report("account.pools", json!(["side", "team"]), read.clone()),
    )
    .await;
    say(&mut two, report("account.pools", json!(["team"]), read)).await;
    let back = |ws| async {
        let ws: &mut Ws = ws;
        for _ in 0..10 {
            let seen = told(ws, &w.bot).await;
            if !seen.is_empty() {
                return seen;
            }
        }
        vec![]
    };
    let (a, b) = tokio::join!(back(&mut one), back(&mut two));
    assert_eq!((a, b), (vec!["assign"], vec!["assign+pool"]));
}

/// 줄에서 정하면: 배정을 풀 때 거둘 후보를 읽지 못해도 이전 배정 기기에서는 거둔다.
#[tokio::test]
async fn turned_on_an_unreadable_reach_still_withdraws_the_assigned_device() {
    let Some(w) = world().await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let mut one = hello(&w.base, &w.ops[0].1, json!([])).await;
    assert_eq!(told(&mut one, &w.bot).await, ["assign", "synced"]);
    // 후보를 찾는 문장만 이 표를 읽는다.
    run(
        &w.pool,
        "alter table agent_operator_allow rename to agent_operator_allow_away",
        &[],
    )
    .await;
    assert!(run_device::reach_now(&w.bot).await.is_err());
    let path = format!("/accounts/agents/{}/assignment", w.bot);
    let (s, b) = req(&w.base, Method::DELETE, &path, &w.sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(told(&mut one, &w.bot).await, ["unassign"]);
}

/// 줄에서 정하면: 키 줄의 쓸 기기를 고르거나 바꾸거나 키를 지운 직후, 바뀐 기기에 정의가 가고 빠진 기기에서 거둬진다.
#[tokio::test]
async fn turned_on_key_device_changes_reach_the_devices() {
    let Some(World {
        pool,
        base,
        human,
        sess,
        bot,
        ops,
    }) = world_with(true).await
    else {
        return;
    };
    run_device::enable(pool.clone());
    let secret = id(
        &pool,
        "insert into secret(name, kind, owner_account_id, exec_entered) values ('pcp-key', 'text', $1::uuid, true) returning id::text",
        &[&human],
    )
    .await;
    let link = id(
        &pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('pcp-key', 'https://llm.example.com/v1', $1::uuid, 'pcp-key', $2::uuid) returning id::text",
        &[&secret, &human],
    )
    .await;
    let key = id(
        &pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('pcp-key', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    let mut one = hello(&base, &ops[0].1, json!([])).await;
    let mut two = hello(&base, &ops[1].1, json!([])).await;
    macro_rules! both {
        () => {
            tokio::join!(told(&mut one, &bot), told(&mut two, &bot))
        };
    }
    // 돈 적이 없고 줄도 정하지 않은 새 에이전트 — 배정 기기만 받는다.
    assert_eq!(both!(), (vec!["assign", "synced"], vec![]));
    run(
        &pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&bot],
    )
    .await;

    // 저장된 키를 둘째 기기에서 쓰라고 준다.
    let give = format!("/exec/keys/{key}/agents/{bot}");
    let body = json!({ "operatorId": ops[1].0 }).to_string();
    let (s, b) = req(&base, Method::PUT, &give, &sess, &body).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    // 배정되지 않은 기기라 정의에 풀 표지(`runnerPool`)가 붙는다.
    assert_eq!(both!(), (vec!["unassign"], vec!["assign+pool"]));

    // 쓸 기기를 첫째로 바꾼다.
    let devices = format!("{give}/devices");
    let body = json!({ "operatorIds": [ops[0].0] }).to_string();
    let (s, b) = req(&base, Method::PUT, &devices, &sess, &body).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(both!(), (vec!["assign"], vec!["unassign"]));

    // 키를 지운다.
    let (s, b) = req(
        &base,
        Method::DELETE,
        &format!("/exec/keys/{key}"),
        &sess,
        "",
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(both!(), (vec!["unassign"], vec!["unassign"]));
}

/// 키를 바꾸는 여섯 요청과 키 줄을 함께 넣는 허용 기기 더하기는 저장됐으면 감사가 남고 기기에도 간다 — 답을 받을 쪽이 먼저 떠나도 같다.
#[tokio::test]
async fn saved_key_changes_are_always_recorded_and_sent() {
    let Some(w) = world_with(true).await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let mut one = hello(&w.base, &w.ops[0].1, json!([])).await;
    let mut two = hello(&w.base, &w.ops[1].1, json!([])).await;
    let mut three = hello(&w.base, &w.ops[2].1, json!([])).await;
    let mut quiet = async || {
        let (a, b, c) = tokio::join!(
            told(&mut one, &w.bot),
            told(&mut two, &w.bot),
            told(&mut three, &w.bot)
        );
        a.is_empty() && b.is_empty() && c.is_empty()
    };
    // 허용 기기는 관리자만 더한다.
    let admin = "update account set is_admin = true, role = 'admin' where id = $1::uuid";
    run(&w.pool, admin, &[&w.human]).await;
    let stored = json!({ "provider": "anthropic", "value": "test-value" }).to_string();
    let (s, b) = req(&w.base, Method::POST, "/exec/keys", &w.sess, &stored).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let key = b["id"].as_str().unwrap().to_owned();
    let (s, b) = req(&w.base, Method::POST, "/exec/keys", &w.sess, &stored).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let other = b["id"].as_str().unwrap().to_owned();
    quiet().await;

    // 커밋이 잠금 77 을 기다리게 한다.
    run(
        &w.pool,
        "create function hold_commit() returns trigger language plpgsql as $$ begin \
           perform pg_advisory_xact_lock_shared(77); return null; end $$",
        &[],
    )
    .await;
    for sql in [
        "create constraint trigger hold_commit after insert or delete on exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after insert on agent_exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after insert or delete on agent_exec_credential_device \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after insert on secret_version \
           deferrable initially deferred for each row execute function hold_commit()",
    ] {
        run(&w.pool, sql, &[]).await;
    }

    let (first, second) = (&w.ops[0].0, &w.ops[1].0);
    let saved = format!("/exec/keys/{key}");
    let give = format!("{saved}/agents/{}", w.bot);
    let with_agent = json!({ "provider": "anthropic", "value": "test-value",
        "agentIds": [w.bot], "operatorId": first });
    let on_agent = json!({ "provider": "anthropic", "value": "test-value", "operatorId": first });
    // (감사 이름, 요청, 기기에 갈 것이 있나) — 값만 바꾸는 것은 정의가 그대로라 보내지 않는다.
    let cases = [
        (
            "exec.credential.allow_added",
            Method::PUT,
            give.clone(),
            json!({ "operatorId": first }),
            true,
        ),
        (
            "exec.credential.devices_changed",
            Method::PUT,
            format!("{give}/devices"),
            json!({ "operatorIds": [second] }),
            true,
        ),
        (
            "exec.key.replaced",
            Method::PUT,
            format!("{saved}/value"),
            json!({ "value": "test-value-2" }),
            false,
        ),
        ("exec.key.deleted", Method::DELETE, saved, Value::Null, true),
        (
            "exec.key.entered",
            Method::POST,
            "/exec/keys".to_owned(),
            with_agent,
            true,
        ),
        (
            "exec.key.entered",
            Method::POST,
            format!("/exec/agents/{}/keys", w.bot),
            on_agent,
            true,
        ),
        (
            "exec.credential.devices_changed",
            Method::PUT,
            format!(
                "/accounts/agents/{}/allowed-operators/{}",
                w.bot, w.ops[2].0
            ),
            json!({ "credentialId": other }),
            true,
        ),
    ];
    let audits = async |action: &str| {
        let sql = "select count(*)::text from audit_log where action = $1";
        id(&w.pool, sql, &[action]).await.parse::<i64>().unwrap()
    };
    let mut missed = Vec::new();
    for (action, method, path, body, sends) in cases {
        let before = audits(action).await;
        let tx = lock(&w.pool, "select pg_advisory_xact_lock(77)").await;
        let (base, sess, at) = (w.base.clone(), w.sess.clone(), path.clone());
        let body = match body {
            Value::Null => String::new(),
            v => v.to_string(),
        };
        let mut job = tokio::spawn(async move { req(&base, method, &at, &sess, &body).await });
        tokio::select! {
            () = common::someone_waits(&w.pool) => {}
            got = &mut job => panic!("{path}: 저장하지 않고 답했다 {got:?}"),
        }
        job.abort();
        let _ = job.await;
        assert!(quiet().await, "{path}: 커밋 전에 나갔다");
        assert_eq!(audits(action).await, before, "{path}: 커밋 전에 적혔다");
        tx.rollback().await.unwrap();
        let silent = quiet().await;
        if audits(action).await != before + 1 {
            missed.push(format!("{path}: 감사"));
        }
        if silent == sends {
            missed.push(format!("{path}: 보내기"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// 키 설정·키 연결·쓰는 차례를 바꾸는 요청은 저장됐으면 감사가 남는다 — 답을 받을 쪽이 먼저 떠나도 같다.
#[tokio::test]
async fn saved_setting_changes_are_always_recorded() {
    let Some(w) = world_with(true).await else {
        return;
    };
    let admin = "update account set is_admin = true, role = 'admin' where id = $1::uuid";
    run(&w.pool, admin, &[&w.human]).await;
    // 풀 줄 하나와 직접 정한 주소의 키 줄 하나를 에이전트에 준다.
    let mut one = hello(&w.base, &w.ops[0].1, json!(["team"])).await;
    told(&mut one, &w.bot).await;
    let team = id(
        &w.pool,
        "select id::text from exec_credential where kind = 'pool' and pool_name = 'team' and owner_account_id = $1::uuid",
        &[&w.human],
    )
    .await;
    let ok = async |m: Method, path: &str, body: Value| {
        let body = match body {
            Value::Null => String::new(),
            v => v.to_string(),
        };
        let (s, b) = req(&w.base, m, path, &w.sess, &body).await;
        assert!(s.is_success(), "{path}: {s} {b}");
        b["id"].as_str().unwrap_or_default().to_owned()
    };
    let lines = format!("/exec/agents/{}/credentials", w.bot);
    ok(Method::PUT, &format!("{lines}/{team}"), Value::Null).await;
    let custom = json!({ "baseUrl": "https://llm.example.com/v1", "model": "m-1", "value": "test-value",
        "agentIds": [w.bot], "operatorId": w.ops[0].0 });
    let key = ok(Method::POST, "/exec/keys", custom).await;
    // 처음 줄을 정할 때 함께 들어온 줄까지, 지금 차례의 줄 전부.
    let all: Vec<String> = sqlx::query_scalar(
        "select credential_id::text from agent_exec_credential where agent_id = $1::uuid order by position",
    )
    .bind(&w.bot)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    let turned: Vec<&String> = all.iter().rev().collect();
    let tiers: Vec<Value> = (1..)
        .zip(&all)
        .map(|(tier, id)| json!({ "credentialId": id, "tier": tier }))
        .collect();
    let secret = id(
        &w.pool,
        "insert into secret(name, kind, owner_account_id) values ('pcp-link', 'text', $1::uuid) returning id::text",
        &[&w.human],
    )
    .await;
    let link = |name: &str| json!({ "name": name, "baseUrl": "https://llm.example.com/v1", "secretId": secret });
    let used = ok(Method::POST, "/exec/key-links", link("pcp-used")).await;
    let spare = ok(Method::POST, "/exec/key-links", link("pcp-spare")).await;

    // 커밋이 잠금 77 을 기다리게 한다.
    run(
        &w.pool,
        "create function hold_commit() returns trigger language plpgsql as $$ begin \
           perform pg_advisory_xact_lock_shared(77); return null; end $$",
        &[],
    )
    .await;
    for sql in [
        "create constraint trigger hold_commit after insert or update or delete on exec_key_link \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after insert or update on exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after update on agent_exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
        "create constraint trigger hold_commit after insert on secret_version \
           deferrable initially deferred for each row execute function hold_commit()",
    ] {
        run(&w.pool, sql, &[]).await;
    }

    let (put, post) = (Method::PUT, Method::POST);
    let cases = [
        (
            "exec.key.edited",
            put.clone(),
            format!("/exec/keys/{key}/settings"),
            json!({ "model": "m-2" }),
        ),
        (
            "exec.key.replaced",
            put.clone(),
            format!("/exec/agents/{}/keys/{key}/value", w.bot),
            json!({ "value": "test-value-2" }),
        ),
        (
            "exec.key_link.created",
            post.clone(),
            "/exec/key-links".to_owned(),
            link("pcp-new"),
        ),
        (
            "exec.key_link.updated",
            put.clone(),
            format!("/exec/key-links/{used}"),
            link("pcp-used-2"),
        ),
        (
            "exec.key_link.deleted",
            Method::DELETE,
            format!("/exec/key-links/{spare}"),
            Value::Null,
        ),
        (
            "exec.credential.created",
            post,
            "/exec/credentials".to_owned(),
            json!({ "name": "pcp-line", "kind": "key", "keyLinkId": used, "harnesses": ["claude-code"] }),
        ),
        (
            "exec.credential.renamed",
            Method::PATCH,
            format!("/exec/credentials/{team}"),
            json!({ "name": "pcp-team" }),
        ),
        (
            "exec.credential.side_set",
            put.clone(),
            format!("/exec/credentials/{team}/account-side"),
            json!({ "accountSide": "company" }),
        ),
        (
            "exec.credential.default_set",
            put.clone(),
            format!("{lines}/{key}/default"),
            Value::Null,
        ),
        (
            "exec.credential.model_set",
            put.clone(),
            format!("{lines}/{key}/model"),
            json!({ "model": "m-3" }),
        ),
        (
            "exec.credential.order_set",
            put.clone(),
            format!("{lines}/order"),
            json!({ "credentialIds": turned }),
        ),
        (
            "exec.credential.tiers_set",
            put.clone(),
            format!("{lines}/tiers"),
            json!({ "tiers": tiers }),
        ),
        (
            "exec.credential.tier_groups_set",
            put,
            format!("/exec/agents/{}/credential-tiers", w.bot),
            json!({ "groups": [turned] }),
        ),
    ];
    let audits = async |action: &str| {
        let sql = "select count(*)::text from audit_log where action = $1";
        id(&w.pool, sql, &[action]).await.parse::<i64>().unwrap()
    };
    let mut asked = Vec::new();
    for (action, method, path, body) in cases {
        let before = audits(action).await;
        // 앞 요청의 커밋이 끝나야 잡힌다.
        let tx = lock(&w.pool, "select pg_advisory_xact_lock(77)").await;
        let (base, sess, at) = (w.base.clone(), w.sess.clone(), path.clone());
        let body = match body {
            Value::Null => String::new(),
            v => v.to_string(),
        };
        let mut job = tokio::spawn(async move { req(&base, method, &at, &sess, &body).await });
        tokio::select! {
            () = common::someone_waits(&w.pool) => {}
            got = &mut job => panic!("{path}: 저장하지 않고 답했다 {got:?}"),
        }
        job.abort();
        let _ = job.await;
        // 서버가 연결이 닫힌 것을 볼 틈을 준다.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(audits(action).await, before, "{path}: 커밋 전에 적혔다");
        tx.rollback().await.unwrap();
        asked.push((action, path, before + 1));
    }
    let mut missed = Vec::new();
    for _ in 0..100 {
        missed.clear();
        for (action, path, want) in &asked {
            if audits(action).await != *want {
                missed.push(path);
            }
        }
        if missed.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(missed.is_empty(), "감사가 없다: {missed:#?}");
}
