//! 에이전트 설정에서 MCP 를 켜고 끄면 기기가 [다시 시작]·재접속 없이 새 정의(`mcpServers`)를 받는지 실제 Postgres 와 가짜 기기 셋으로 본다.
//! 기기 하나는 배정, 하나는 허용 줄로만 이 에이전트를 돌리고, 셋째는 같은 주인이지만 상관없는 기기다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 켬·끔은 돌릴 수 있는 기기 전부에 `assign` 한 장으로만 간다 — 도는 턴을 건드리는 프레임(`agent.restart`·`unassign`)은 없다.
//! - 목록이 그대로거나 MCP 와 무관한 저장이면 아무것도 가지 않는다. 쉬게 해 둔 에이전트에도 가지 않는다.
//! - 끊겨 있던 기기는 다시 붙을 때 새 정의를 받는다.
//! - 자격 범위를 함께 바꾸면 둘 다 쓴 뒤의 정의가 간다. 정의를 받은 때에는 정지할 비밀 부여가 이미 정지돼 있다.
//! - 커밋 앞에서 요청이 끊기면 아무것도 바뀌지 않고 가지도 않는다. 커밋된 켬은 요청이 끊겨도 간다.
//! - 커밋의 답을 기다리는 중에 끊겨도, 저장됐으면 간다.
//! - 정의 읽기 하나가 멈춰도 다른 보내기는 상한 뒤에 나간다. 차례를 기다리는 사이 빠진 기기에는 아무것도 가지 않는다.
//! - 멈춘 정의 읽기는 DB 에서도 끊긴다 — 버려진 읽기가 연결을 쥐고 남지 않는다.
//! - 정의를 보낸 뒤 빠진 기기를 다시 읽지 못하면 조금 뒤 다시 읽어 거둔다.
//! - 도는 기기를 줄에서 정하면, 책임자를 바꿀 때 옛 책임자의 기기에서 바로 거두고 중계도 끊는다. 읽지 못하면 그때의 책임자로 다시 판정한다.
//! - 배정·허용 기기·실행 줄을 바꾸는 요청이 저장 도중 끊겨도, 저장됐으면 기기에 가고 감사가 남는다.
//! - 저장 뒤의 보내기가 실패해도 답은 성공이고 감사가 남는다. 기기에는 조금 뒤 다시 보낸다.
//! - 배정을 옮기면 이전 기기는 감사 쓰기가 멈춰 있어도 바로 놓는다.
//! - 기기를 더하거나 줄을 바꾼 뒤의 읽기도 멈추면 DB 에서 끊긴다 — 답이 오고, 보내기는 뒤에서 다시 한다.
//! - 재접속 묶음을 닫는 읽기(`still_on`)도 멈추면 DB 에서 끊긴다.
//! - 잇단 켬·끔에서 마지막에 받은 정의가 DB 와 같다.
mod common;

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, process_hub, set_process_hub};
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check, set_process_link};
use harkroom_server::core::{
    agent_create, agent_disable, device_allow, exec_combo_routes::ExecComboState,
    exec_credential_routes, gate_shadow, run_device,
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

async fn hello(base: &str, token: &str) -> Ws {
    hello_with(base, token, json!({ "type": "hello" })).await
}

async fn hello_with(base: &str, token: &str, frame: Value) -> Ws {
    let mut r = format!("{}/operator", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(r).await.unwrap().0;
    say(&mut ws, frame).await;
    ws
}

/// 조용해질 때까지 온 프레임 가운데 정의·러너를 움직이는 것 — `assign` 은 켠 MCP 이름까지. 붙을 때의 묶음 끝(`assign.synced`)은 뺀다.
async fn moves(ws: &mut Ws) -> Vec<String> {
    let mut seen = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(1200), ws.next()).await {
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        match v["type"].as_str().unwrap() {
            "assign" => seen.push(format!(
                "assign {} {}",
                v["definition"]["credentialScope"].as_str().unwrap(),
                v["definition"]["mcpServers"]
            )),
            "assign.synced" => {}
            other => seen.push(other.to_owned()),
        }
    }
    seen
}

/// 다음 `assign` 이 올 때까지만 읽는다 — 받은 **그 순간**의 DB 를 보려고.
async fn next_assign(ws: &mut Ws) {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("assign 이 오지 않았다");
        let Message::Text(t) = m.unwrap().unwrap() else {
            continue;
        };
        if serde_json::from_str::<Value>(t.as_str()).unwrap()["type"] == "assign" {
            return;
        }
    }
}

const OFF: &str = "assign none []";
const JIRA: &str = r#"assign none ["jira"]"#;

struct World {
    pool: PgPool,
    base: String,
    sess: String,
    bot: String,
    ops: Vec<(String, String)>,
}

impl World {
    /// 다른 사람이 주인인 비밀 하나를 만들어 이 에이전트에게 준다 — 에이전트 주인이 MCP 를 고쳐도 남의 비밀은 정지된다.
    async fn grant(&self, name: &str) {
        run(
            &self.pool,
            "with o as (insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id), \
             s as (insert into secret(name, kind, owner_account_id) select $1, 'text', id from o returning id, owner_account_id) \
             insert into secret_grant(secret_id, agent_id, granted_by) select id, $2::uuid, owner_account_id from s",
            &[name, &self.bot],
        )
        .await;
    }

    /// 아직 살아 있는(정지되지 않은) 부여 수.
    async fn live_grants(&self) -> i64 {
        sqlx::query_scalar(
            "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is null",
        )
        .bind(&self.bot)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 답을 기다리지 않는 저장 — 버리면 요청이 끊긴다.
    fn patch_later(&self, body: Value) -> tokio::task::JoinHandle<(StatusCode, Value)> {
        let (base, sess) = (self.base.clone(), self.sess.clone());
        let path = format!("/accounts/agents/{}", self.bot);
        tokio::spawn(
            async move { req(&base, Method::PATCH, &path, &sess, &body.to_string()).await },
        )
    }

    async fn patch(&self, body: Value) {
        let path = format!("/accounts/agents/{}", self.bot);
        let (s, b) = req(
            &self.base,
            Method::PATCH,
            &path,
            &self.sess,
            &body.to_string(),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body} → {b}");
    }
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let tag = format!("mcp{}", std::process::id());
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
    run(
        &pool,
        "insert into mcp_server(name, credential_kind) values ('jira', 'community'), ('wiki', 'community'), ('mine', 'personal')",
        &[],
    )
    .await;
    let sess = format!("{tag}-sess");
    run(
        &pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&sess), &human],
    )
    .await;

    // 허용 줄로 도는 기기까지 보게 문지기를 켠다(프로세스에 하나 — nextest 는 시험마다 프로세스를 따로 띄운다).
    gate_shadow::enable(pool.clone(), true);
    set_process_hub(OperatorHub::new());
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let hour = Duration::from_secs(3600);
    let core = OperatorCore::new(
        pool.clone(),
        pool.clone(),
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
        agent_create::routes(
            agent_create::AgentCreateState {
                pool: pool.clone(),
                write: Some(pool.clone()),
                patch_write: Some(pool.clone()),
                patch_rename: false,
                patch_disable: true,
                patch_codex_sandbox: false,
                trust: trust.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router,
    );
    let app = app.merge(
        exec_credential_routes::routes(
            ExecComboState {
                write: pool.clone(),
                trust,
            },
            auth(),
            cors,
            false,
            false,
            false,
        )
        .router,
    );
    let app = app.merge(
        axum::Router::new()
            .route(
                "/accounts/agents/{id}/allowed-operators/{operatorId}",
                axum::routing::put(device_allow::add_route).delete(device_allow::remove_route),
            )
            .route_layer(axum::middleware::from_fn_with_state(
                auth(),
                harkroom_server::auth::layer,
            )),
    );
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
        sess,
        bot,
        ops,
    })
}

#[tokio::test]
async fn devices_learn_mcp_toggles_without_a_restart() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    let mut three = hello(&w.base, &w.ops[2].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    assert_eq!(moves(&mut two).await, [OFF]);
    assert!(moves(&mut three).await.is_empty());

    // 켬 → 돌릴 수 있는 두 기기에 정의 한 장씩만. 셋째에는 가지 않는다.
    w.patch(json!({ "mcpServers": ["jira"] })).await;
    assert_eq!(moves(&mut one).await, [JIRA]);
    assert_eq!(moves(&mut two).await, [JIRA]);
    assert!(moves(&mut three).await.is_empty());

    // 같은 목록을 다시 저장하거나 MCP 와 무관한 칸만 바꾸면 아무것도 가지 않는다.
    for body in [
        json!({ "mcpServers": ["jira"] }),
        json!({ "instructions": "new words" }),
        json!({ "displayName": "New name", "model": "m", "effort": "high" }),
        json!({ "mcpServers": ["jira"], "instructions": "more words" }),
    ] {
        w.patch(body.clone()).await;
        assert!(moves(&mut one).await.is_empty(), "{body}");
        assert!(moves(&mut two).await.is_empty(), "{body}");
    }

    // 끔.
    w.patch(json!({ "mcpServers": [] })).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    assert_eq!(moves(&mut two).await, [OFF]);

    // 끊긴 사이 켠다 → 붙어 있는 기기는 바로, 끊겼던 기기는 다시 붙을 때 안다.
    two.close(None).await.unwrap();
    drop(two);
    w.patch(json!({ "mcpServers": ["jira"] })).await;
    assert_eq!(moves(&mut one).await, [JIRA]);
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut two).await, [JIRA]);

    // 자격 범위와 함께 바꾸면 둘 다 쓴 뒤의 정의다 — 새 MCP 가 옛 범위와 함께 나가지 않는다.
    w.patch(
        json!({ "mcpServers": ["mine"], "credentialScope": "personal", "invokeScope": "owner" }),
    )
    .await;
    let both = [r#"assign personal ["mine"]"#];
    assert_eq!(moves(&mut one).await, both);
    assert_eq!(moves(&mut two).await, both);

    // 쉬게 해 둔 에이전트는 깨우지 않는다.
    run(
        &w.pool,
        "update agent_config set stop_requested_at = now() where account_id = $1::uuid",
        &[&w.bot],
    )
    .await;
    w.patch(json!({ "mcpServers": [] })).await;
    assert!(moves(&mut one).await.is_empty());
    assert!(moves(&mut two).await.is_empty());
}

/// 허용 표를 잠시 치운다 — 옛 책임자의 기기를 찾는 읽기가 바로 실패한다.
struct Hidden(PgPool);

async fn hide_allow(pool: &PgPool) -> Hidden {
    let sql = "alter table agent_operator_allow rename to agent_operator_allow_away";
    run(pool, sql, &[]).await;
    Hidden(pool.clone())
}

impl Hidden {
    async fn back(self) {
        let sql = "alter table agent_operator_allow_away rename to agent_operator_allow";
        run(&self.0, sql, &[]).await;
    }
}

/// 2.5초 조용해질 때까지 온 `unassign` 의 `drain` — 첫 다시 하기(2초)를 넘겨 기다린다.
async fn drains(ws: &mut Ws) -> Vec<Value> {
    unassigned(ws).await.into_iter().map(|(_, d)| d).collect()
}

/// [`drains`] 와 같되 어느 에이전트의 것인지도.
async fn unassigned(ws: &mut Ws) -> Vec<(String, Value)> {
    let mut seen = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(2500), ws.next()).await {
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        if v["type"] == "unassign" {
            seen.push((
                v["agentId"].as_str().unwrap().to_owned(),
                v["drain"].clone(),
            ));
        }
    }
    seen
}

/// 줄에서 정하면: 책임자가 바뀌면 옛 책임자의 기기에서 거두고, 이미 붙은 중계도 끊는다.
#[tokio::test]
async fn a_new_owner_takes_the_agent_off_the_former_devices() {
    let Some(w) = world().await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let relay = RelayHub::new(None);
    let link = RelayLink::spawn(
        relay.clone(),
        process_hub().unwrap(),
        db_assign_check(w.pool.clone()),
        LinkHooks::default(),
    );
    set_process_link(link);
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let started = json!({ "type": "runner.started", "runnerId": "r1", "agentId": w.bot, "pid": 1 });
    let session = |sid: &str| {
        json!({ "type": "session.started", "runnerId": "r1", "session": {
            "sessionId": sid, "agentAccountId": w.bot, "channelId": "c1", "threadRootId": "t1",
            "harness": "claude", "startedAt": "2026-12-31T00:00:00Z", "acceptsInput": true } })
    };
    say(&mut one, started.clone()).await;
    say(&mut one, session("s1")).await;
    // 중계가 러너에게 보내는 프레임은 뺀다.
    let defs = |seen: Vec<String>| -> Vec<String> {
        let mine = |f: &String| f.starts_with("assign") || f == "unassign";
        seen.into_iter().filter(mine).collect()
    };
    assert_eq!(defs(moves(&mut one).await), [OFF]);
    assert!(relay.get_session("s1").is_some());

    let next = id(
        &w.pool,
        "insert into account(handle, display_name, kind, login_id) values ('next-owner', 'n', 'human', 'next-owner') returning id::text",
        &[],
    )
    .await;
    // 책임자는 관리자만 바꾼다.
    run(
        &w.pool,
        "update account set role = 'admin', is_admin = true where id = (select owner_account_id from agent_config where account_id = $1::uuid)",
        &[&w.bot],
    )
    .await;
    // 첫 읽기가 실패해도 다시 해서 거둔다.
    let away = hide_allow(&w.pool).await;
    w.patch(json!({ "ownerAccountId": next })).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    away.back().await;
    // 도는 턴을 기다리지 않는다. 뒤이은 정의 보내기가 한 번 더 거둘 수 있다.
    let seen = drains(&mut one).await;
    assert_eq!(seen.first(), Some(&json!(false)), "{seen:?}");
    // 끊긴 러너의 프레임도, 다시 알려 온 러너의 프레임도 받지 않는다.
    say(&mut one, session("s2")).await;
    say(&mut one, started).await;
    say(&mut one, session("s3")).await;
    moves(&mut one).await;
    assert!(relay.get_session("s2").is_none());
    assert!(relay.get_session("s3").is_none());
}

/// 책임자가 바뀔 때 붙어 있지 않던 기기 — 다시 붙으며 알린 러너를 바로 거둔다. 지금 책임자의 기기와 모르는 에이전트는 건드리지 않는다.
#[tokio::test]
async fn a_device_that_was_away_drops_the_agent_when_it_returns() {
    let Some(w) = world().await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let next = id(
        &w.pool,
        "insert into account(handle, display_name, kind, login_id) values ('next-owner', 'n', 'human', 'next-owner') returning id::text",
        &[],
    )
    .await;
    run(
        &w.pool,
        "update account set role = 'admin', is_admin = true where id = (select owner_account_id from agent_config where account_id = $1::uuid)",
        &[&w.bot],
    )
    .await;
    let stranger = "00000000-0000-4000-8000-0000000000aa";
    let back = json!({ "type": "hello", "runners": [
        { "runnerId": "r1", "agentId": w.bot, "pid": 1 },
        { "runnerId": "r2", "agentId": stranger, "pid": 2 },
    ] });

    // 책임자가 그대로면 다시 붙어도 거두지 않는다.
    let mut one = hello_with(&w.base, &w.ops[0].1, back.clone()).await;
    assert!(unassigned(&mut one).await.is_empty());
    one.close(None).await.unwrap();
    while one.next().await.is_some() {}

    w.patch(json!({ "ownerAccountId": next })).await;
    // 바뀐 뒤의 일이 끝나고서 붙는다 — 겹치면 그쪽이 거둔 것과 가릴 수 없다.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut one = hello_with(&w.base, &w.ops[0].1, back.clone()).await;
    assert_eq!(unassigned(&mut one).await, [(w.bot.clone(), json!(false))]);
    one.close(None).await.unwrap();
    while one.next().await.is_some() {}

    // 읽지 못하는 동안 붙어도, 읽히면 거둔다.
    let away = "alter table agent_config rename to agent_config_away";
    run(&w.pool, away, &[]).await;
    let mut one = hello_with(&w.base, &w.ops[0].1, back).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let back = "alter table agent_config_away rename to agent_config";
    run(&w.pool, back, &[]).await;
    assert_eq!(unassigned(&mut one).await, [(w.bot.clone(), json!(false))]);
}

/// 다시 해 보는 사이 책임자가 되돌아오면 그때의 책임자로 판정한다 — 도는 기기는 그대로 두고, 바로 내리지 않는다.
#[tokio::test]
async fn an_owner_who_comes_back_keeps_the_running_device() {
    let Some(w) = world().await else {
        return;
    };
    run_device::enable(w.pool.clone());
    let first = id(
        &w.pool,
        "select owner_account_id::text from agent_config where account_id = $1::uuid",
        &[&w.bot],
    )
    .await;
    let next = id(
        &w.pool,
        "insert into account(handle, display_name, kind, login_id) values ('next-owner', 'n', 'human', 'next-owner') returning id::text",
        &[],
    )
    .await;
    run(
        &w.pool,
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&first],
    )
    .await;
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    moves(&mut one).await;
    moves(&mut two).await;
    let away = hide_allow(&w.pool).await;
    w.patch(json!({ "ownerAccountId": next })).await;
    run(
        &w.pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&w.bot, &first],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    away.back().await;
    let (a, b) = tokio::join!(drains(&mut one), drains(&mut two));
    assert!(a.is_empty(), "도는 기기: {a:?}");
    // 거둘 것이 있어도 같은 책임자의 기기라 도는 턴을 마친다.
    assert!(!b.is_empty() && b.iter().all(|d| d == true), "{b:?}");
}

#[tokio::test]
async fn the_last_definition_wins_when_toggles_overlap() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    moves(&mut one).await;
    for _ in 0..5 {
        futures_util::future::join_all(
            [
                json!(["jira"]),
                json!([]),
                json!(["jira", "wiki"]),
                json!(["wiki"]),
            ]
            .map(|l| w.patch(json!({ "mcpServers": l }))),
        )
        .await;
        let now = id(
            &w.pool,
            "select coalesce(json_agg(name order by name), '[]')::text from agent_mcp_server where agent_id = $1::uuid",
            &[&w.bot],
        )
        .await;
        let now: Value = serde_json::from_str(&now).unwrap();
        if let Some(last) = moves(&mut one).await.last() {
            assert_eq!(*last, format!("assign none {now}"));
        }
    }
}

#[tokio::test]
async fn a_request_dropped_before_the_commit_changes_and_sends_nothing() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    w.grant("mcp-push-dropped").await;
    // 설정 칸 쓰기를 세워 둔다 — 요청은 MCP 목록을 쓴 뒤, 커밋 앞에서 멈춘다.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("lock table agent_config in share mode")
        .execute(&mut *tx)
        .await
        .unwrap();
    let job = w.patch_later(
        json!({ "mcpServers": ["mine"], "credentialScope": "personal", "invokeScope": "owner" }),
    );
    assert!(moves(&mut one).await.is_empty());
    job.abort();
    assert!(moves(&mut one).await.is_empty());
    tx.rollback().await.unwrap();
    assert!(moves(&mut one).await.is_empty());
    let on: i64 =
        sqlx::query_scalar("select count(*) from agent_mcp_server where agent_id = $1::uuid")
            .bind(&w.bot)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    assert_eq!(on, 0, "목록만 남지 않는다");
    assert_eq!(w.live_grants().await, 1);
}

#[tokio::test]
async fn a_committed_toggle_is_sent_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    // 커밋 뒤의 감사 쓰기(지시문 칸)를 세워 둔다 — 정지할 부여가 없어 저장 트랜잭션은 감사 표를 쓰지 않는다.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("lock table audit_log in share mode")
        .execute(&mut *tx)
        .await
        .unwrap();
    let job = w.patch_later(
        json!({ "mcpServers": ["mine"], "credentialScope": "personal", "invokeScope": "owner", "instructions": "x" }),
    );
    next_assign(&mut one).await;
    assert!(!job.is_finished(), "답하기 전에 이미 보냈다");
    job.abort();
    tx.rollback().await.unwrap();
    // 끊긴 뒤 다시 붙어도 같은 정의다.
    one.close(None).await.unwrap();
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [r#"assign personal ["mine"]"#]);
}

#[tokio::test]
async fn grants_are_suspended_before_a_device_learns_the_new_mcp() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    w.grant("mcp-push-order").await;
    // 정지 쓰기를 세워 둔다 — 정지보다 먼저 보내면 이 사이에 정의가 온다.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("lock table secret_grant in share mode")
        .execute(&mut *tx)
        .await
        .unwrap();
    let save = w.patch(json!({ "mcpServers": ["jira"] }));
    let look = async {
        assert!(
            moves(&mut one).await.is_empty(),
            "부여가 살아 있는데 정의가 왔다"
        );
        assert_eq!(w.live_grants().await, 1);
        tx.rollback().await.unwrap();
        next_assign(&mut one).await;
        assert_eq!(w.live_grants().await, 0);
    };
    tokio::join!(save, look);
    // 감사에는 멈춘 수가 그대로 남는다.
    let n = id(
        &w.pool,
        "select detail->>'suspended' from audit_log where action = 'secret.grant.suspended' and target = $1",
        &[&w.bot],
    )
    .await;
    assert_eq!(n, "1");
}

const ADVISORY_WAIT: &str = "select exists (select 1 from pg_locks where not granted and locktype = 'advisory' \
      and database = (select oid from pg_database where datname = current_database()))";

async fn wait_true(pool: &PgPool, sql: &'static str) {
    for _ in 0..200 {
        if sqlx::query_scalar::<_, bool>(sql)
            .fetch_one(pool)
            .await
            .unwrap()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {sql}");
}

/// 잠금 77 을 쥔다 — 아래 두 시험이 커밋이나 정의 읽기를 세우는 데 쓴다.
async fn hold(pool: &PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(77)")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

/// `trigger`(커밋할 때 `hold_commit()` 을 부르는 것)를 단다 — 그 표를 쓴 커밋이 잠금 77 을 기다린다.
async fn hold_commits(pool: &PgPool, trigger: &'static str) {
    run(
        pool,
        "create function hold_commit() returns trigger language plpgsql as $$ begin \
           perform pg_advisory_xact_lock_shared(77); return null; end $$",
        &[],
    )
    .await;
    run(pool, trigger, &[]).await;
}

#[tokio::test]
async fn a_toggle_is_sent_even_if_the_request_is_dropped_during_the_commit() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    // 커밋할 때 도는 트리거로 커밋을 세운다.
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert on agent_mcp_server \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    let tx = hold(&w.pool).await;
    let job = w.patch_later(json!({ "mcpServers": ["jira"] }));
    wait_true(&w.pool, ADVISORY_WAIT).await;
    job.abort();
    assert!(moves(&mut one).await.is_empty());
    tx.rollback().await.unwrap();
    assert_eq!(moves(&mut one).await, [JIRA]);
}

/// 정의를 읽는 첫 질의만 잠금 77 을 기다리게 한다(둘째부터는 그냥 지난다).
async fn stall_first_read(pool: &PgPool) {
    for sql in [
        "alter table agent_mcp_server rename to ams_base",
        "create sequence hold_n",
        "create function hold_first() returns boolean language plpgsql volatile as $$ begin \
           if nextval('hold_n') = 1 then perform pg_advisory_xact_lock_shared(77); end if; return true; end $$",
        "create view agent_mcp_server as select b.* from (select hold_first() as go) h, ams_base b where h.go",
    ] {
        run(pool, sql, &[]).await;
    }
}

fn push(w: &World, only: Option<&str>) -> tokio::task::JoinHandle<sqlx::Result<()>> {
    let (pool, bot, only) = (w.pool.clone(), w.bot.clone(), only.map(str::to_owned));
    tokio::spawn(async move {
        let hub = process_hub().unwrap();
        agent_disable::push_lines(&pool, &hub, &bot, only.as_deref()).await
    })
}

#[tokio::test]
async fn a_stuck_read_does_not_hold_back_other_pushes() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    w.patch(json!({ "mcpServers": ["jira"] })).await;
    assert_eq!(moves(&mut one).await, [JIRA]);
    stall_first_read(&w.pool).await;
    let tx = hold(&w.pool).await;
    let stuck = push(&w, None);
    wait_true(&w.pool, ADVISORY_WAIT).await;
    let next = push(&w, None);
    // 앞 읽기는 끝까지 멈춰 있다 — 상한이 지나면 그것을 버리고 다음 보내기가 나간다.
    let done = tokio::time::timeout(Duration::from_secs(20), next).await;
    done.expect("앞 보내기가 놓지 않는다").unwrap().unwrap();
    assert!(stuck.await.unwrap().is_err());
    assert_eq!(moves(&mut one).await, [JIRA]);
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn a_device_removed_while_waiting_for_its_turn_gets_nothing() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    assert_eq!(moves(&mut two).await, [OFF]);
    stall_first_read(&w.pool).await;
    let tx = hold(&w.pool).await;
    let first = push(&w, Some(&w.ops[0].0));
    wait_true(&w.pool, ADVISORY_WAIT).await;
    let second = push(&w, None);
    tokio::time::sleep(Duration::from_millis(500)).await;
    run(
        &w.pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&w.bot, &w.ops[1].0],
    )
    .await;
    tx.rollback().await.unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(moves(&mut one).await, [OFF, OFF]);
    assert!(moves(&mut two).await.is_empty(), "빠진 기기에 갔다");
}

/// 표 하나를 통째로 잠근다 — 그 표를 읽는 문장은 풀 때까지 멈춘다.
async fn lock_table(
    pool: &PgPool,
    lock: &'static str,
) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(lock).execute(&mut *tx).await.unwrap();
    tx
}

const LOCK_WAIT: &str = "select exists (select 1 from pg_locks where not granted \
      and database = (select oid from pg_database where datname = current_database()))";

#[tokio::test]
async fn a_stuck_read_is_ended_in_the_database_too() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    // 배정·허용·정의를 읽는 자리 하나씩.
    for lock in [
        "lock table agent_assignment in access exclusive mode",
        "lock table agent_operator_allow in access exclusive mode",
        "lock table agent_mcp_server in access exclusive mode",
    ] {
        let tx = lock_table(&w.pool, lock).await;
        let stuck = push(&w, None);
        wait_true(&w.pool, LOCK_WAIT).await;
        assert!(stuck.await.unwrap().is_err(), "{lock}");
        let left: bool = sqlx::query_scalar(LOCK_WAIT)
            .fetch_one(&w.pool)
            .await
            .unwrap();
        assert!(!left, "버려진 읽기가 DB 에 남았다: {lock}");
        tx.rollback().await.unwrap();
    }
    assert!(moves(&mut one).await.is_empty());
    // 시한은 그 읽기에만 걸린다 — 풀에 돌아온 연결에 남지 않는다.
    let mut all = Vec::new();
    while let Some(c) = w.pool.try_acquire() {
        all.push(c);
    }
    assert!(!all.is_empty());
    for c in &mut all {
        let t: String = sqlx::query_scalar("select current_setting('statement_timeout')")
            .fetch_one(&mut **c)
            .await
            .unwrap();
        assert_eq!(t, "0");
    }
}

#[tokio::test]
async fn a_removed_device_is_withdrawn_even_if_the_first_re_read_is_stuck() {
    let Some(w) = world().await else { return };
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut two).await, [OFF]);
    // 받을 기기를 읽은 뒤, 정의를 읽는 자리에 세운다.
    let def = lock_table(
        &w.pool,
        "lock table agent_mcp_server in access exclusive mode",
    )
    .await;
    let job = push(&w, None);
    wait_true(&w.pool, LOCK_WAIT).await;
    // 그 사이 기기를 빼는 커밋이 오래 걸린다 — 정의는 나가고, 기기를 다시 읽는 일은 시한까지 멈춘다.
    let mut gone = lock_table(
        &w.pool,
        "lock table agent_operator_allow in access exclusive mode",
    )
    .await;
    sqlx::query(
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
    )
    .bind(&w.bot)
    .bind(&w.ops[1].0)
    .execute(&mut *gone)
    .await
    .unwrap();
    def.rollback().await.unwrap();
    next_assign(&mut two).await;
    job.await.unwrap().unwrap();
    gone.commit().await.unwrap();
    let m = tokio::time::timeout(Duration::from_secs(10), two.next())
        .await
        .expect("거두지 않았다");
    let v: Value = serde_json::from_str(m.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(v["type"], "unassign", "{v}");
    assert_eq!(v["agentId"], json!(w.bot));
    assert_eq!(v["drain"], json!(true), "도는 턴은 마친다");
}

#[tokio::test]
async fn an_assignment_change_reaches_devices_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    dropped_assignment_change(&w).await;
}

/// 도는 기기를 줄에서 정해도 같다.
#[tokio::test]
async fn an_assignment_change_reaches_devices_by_lines_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    run_device::enable(w.pool.clone());
    dropped_assignment_change(&w).await;
}

async fn dropped_assignment_change(w: &World) {
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    say(
        &mut two,
        json!({ "type": "hello", "capabilities": { "agentIds": [w.bot] } }),
    )
    .await;
    assert_eq!(moves(&mut one).await, [OFF]);
    moves(&mut two).await;
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert or update or delete on agent_assignment \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    let path = format!("/accounts/agents/{}/assignment", w.bot);
    let to_two = json!({ "operatorId": w.ops[1].0 }).to_string();
    // 첫째에서 둘째로 옮긴다 → 첫째는 놓고 둘째가 받는다. 이어서 배정을 지운다 → 둘째가 놓는다.
    for (m, body, first, second) in [
        (Method::PUT, to_two.as_str(), vec!["unassign"], vec![OFF]),
        (Method::DELETE, "", vec![], vec!["unassign"]),
    ] {
        let tx = hold(&w.pool).await;
        let (base, sess, path, body) = (
            w.base.clone(),
            w.sess.clone(),
            path.clone(),
            body.to_owned(),
        );
        let how = m.clone();
        let job = tokio::spawn(async move { req(&base, how, &path, &sess, &body).await });
        wait_true(&w.pool, ADVISORY_WAIT).await;
        job.abort();
        let _ = job.await;
        assert!(moves(&mut one).await.is_empty());
        assert!(moves(&mut two).await.is_empty());
        tx.rollback().await.unwrap();
        for (at, ws, want) in [(0, &mut one, first), (1, &mut two, second)] {
            let mut got = moves(ws).await;
            // 줄에서 정하면 이미 놓은 기기에도 놓으라는 말이 또 갈 수 있다 — 기기는 거듭된 말을 무시한다.
            if run_device::on() {
                got.dedup();
                if at == 0 && m == Method::DELETE {
                    got.retain(|f| f != "unassign");
                }
            }
            assert_eq!(got, want, "{m}");
        }
    }
    // 끊긴 요청도 감사가 남는다.
    let n: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where target = $1 and action in ('agent.assigned', 'agent.unassigned')",
    )
    .bind(&w.bot)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(n, 2);
}

/// 저장을 커밋에서 세워 두고 요청을 끊은 뒤 놓아준다.
async fn drop_during_commit(w: &World, m: Method, path: &str, body: &str) {
    let tx = hold(&w.pool).await;
    let (base, sess, path, body) = (
        w.base.clone(),
        w.sess.clone(),
        path.to_owned(),
        body.to_owned(),
    );
    let job = tokio::spawn(async move { req(&base, m, &path, &sess, &body).await });
    wait_true(&w.pool, ADVISORY_WAIT).await;
    job.abort();
    let _ = job.await;
    tx.rollback().await.unwrap();
}

async fn audits(w: &World, action: &str) -> i64 {
    sqlx::query_scalar("select count(*) from audit_log where target = $1 and action = $2")
        .bind(&w.bot)
        .bind(action)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// 허용 기기를 더하고 뺄 수 있게 켠다 — 주인을 관리자로 두고, 더하기가 보는 실행 줄(둘째 기기의 풀)을 넣는다.
async fn manage_devices(w: &World) -> String {
    device_allow::enable(w.pool.clone());
    device_allow::enable_manage();
    run(
        &w.pool,
        "update account set is_admin = true, role = 'admin' where id = (select owner_account_id from agent_config where account_id = $1::uuid)",
        &[&w.bot],
    )
    .await;
    run(
        &w.pool,
        "with c as (insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
           values ('spare', 'pool', array['claude-code'], $2::uuid, 'claude-code', 'spare') returning id) \
         insert into agent_exec_credential(agent_id, credential_id, is_default) select $1::uuid, id, true from c",
        &[&w.bot, &w.ops[1].0],
    )
    .await;
    format!(
        "/accounts/agents/{}/allowed-operators/{}",
        w.bot, w.ops[1].0
    )
}

/// 첫 기기의 풀 줄 하나 — 이 에이전트의 목록에 넣고 빼는 경로.
async fn pool_line(w: &World) -> String {
    device_allow::enable(w.pool.clone());
    device_allow::enable_lines();
    let line = id(
        &w.pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('team', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'team') returning id::text",
        &[&w.ops[0].0],
    )
    .await;
    format!("/exec/agents/{}/credentials/{line}", w.bot)
}

#[tokio::test]
async fn an_allowed_device_change_reaches_it_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    let path = manage_devices(&w).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut two).await, [OFF]);
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert or delete on agent_operator_allow \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    drop_during_commit(&w, Method::DELETE, &path, "").await;
    assert_eq!(
        moves(&mut two).await,
        ["unassign"],
        "뺀 기기에 정의가 남았다"
    );
    drop_during_commit(&w, Method::PUT, &path, "").await;
    assert_eq!(moves(&mut two).await, [OFF], "더한 기기가 모른다");
}

/// 도는 기기를 줄에서 정하면 — 허용 기기를 빼는 요청이 끊겨도, 빠졌으면 다시 셈해 도는 기기에 보낸다.
#[tokio::test]
async fn a_removed_device_by_lines_is_recounted_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    run_device::enable(w.pool.clone());
    let path = manage_devices(&w).await;
    // 둘째 기기에 줄이 있으면 뺄 수 없다.
    run(
        &w.pool,
        "delete from agent_exec_credential where agent_id = $1::uuid",
        &[&w.bot],
    )
    .await;
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after delete on agent_operator_allow \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    drop_during_commit(&w, Method::DELETE, &path, "").await;
    assert_eq!(moves(&mut one).await, [OFF]);
    let left: i64 = sqlx::query_scalar(
        "select count(*) from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
    )
    .bind(&w.bot)
    .bind(&w.ops[1].0)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_line_change_is_sent_and_audited_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    dropped_line_change(&w).await;
}

/// 도는 기기를 줄에서 정해도 같다.
#[tokio::test]
async fn a_line_change_by_lines_is_sent_and_audited_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    run_device::enable(w.pool.clone());
    dropped_line_change(&w).await;
}

async fn dropped_line_change(w: &World) {
    let path = pool_line(w).await;
    if run_device::on() {
        // 줄에서 정하면 제 주인의 풀이고 그 기기에 있어야 돈다.
        let line = path.rsplit('/').next().unwrap().to_owned();
        run(
            &w.pool,
            "with c as (update exec_credential set owner_account_id = \
               (select owner_account_id from agent_config where account_id = $1::uuid) where id = $2::uuid returning id, operator_id) \
             insert into credential_presence(credential_id, operator_id) select id, operator_id from c",
            &[&w.bot, &line],
        )
        .await;
    }
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert or delete on agent_exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    for (m, action) in [
        (Method::PUT, "exec.credential.allow_added"),
        (Method::DELETE, "exec.credential.allow_removed"),
    ] {
        drop_during_commit(w, m, &path, "").await;
        assert_eq!(moves(&mut one).await, [OFF], "{action}");
        assert_eq!(audits(w, action).await, 1, "{action}");
    }
}

/// `lock` 을 쥔 채 요청한다 — 저장은 되고 보내기만 시한에 걸린다. 답이 온 뒤 놓는다.
async fn send_fails_once(w: &World, m: Method, path: &str, body: &str, lock: &'static str) {
    let tx = lock_table(&w.pool, lock).await;
    let (s, b) = req(&w.base, m, path, &w.sess, body).await;
    assert!(s.is_success(), "{s} {b}");
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn an_assignment_is_audited_and_sent_again_when_the_first_send_fails() {
    let Some(w) = world().await else { return };
    let mut two = hello(&w.base, &w.ops[1].1).await;
    say(
        &mut two,
        json!({ "type": "hello", "capabilities": { "agentIds": [w.bot] } }),
    )
    .await;
    moves(&mut two).await;
    let path = format!("/accounts/agents/{}/assignment", w.bot);
    let body = json!({ "operatorId": w.ops[1].0 }).to_string();
    let lock = "lock table agent_operator_allow in access exclusive mode";
    send_fails_once(&w, Method::PUT, &path, &body, lock).await;
    assert_eq!(audits(&w, "agent.assigned").await, 1);
    next_assign(&mut two).await;
}

#[tokio::test]
async fn an_added_device_is_sent_again_when_the_first_send_fails() {
    let Some(w) = world().await else { return };
    let path = manage_devices(&w).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut two).await, [OFF]);
    let (s, b) = req(&w.base, Method::DELETE, &path, &w.sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(moves(&mut two).await, ["unassign"]);
    let lock = "lock table agent_mcp_server in access exclusive mode";
    send_fails_once(&w, Method::PUT, &path, "", lock).await;
    next_assign(&mut two).await;
}

/// 커밋에서 세워 둔 요청 뒤에 `lock` 으로 표를 잠글 줄을 서 두고 커밋을 놓아준다 — 커밋 **바로 뒤의** 그 표 읽기나 쓰기가 멈춘다.
async fn lock_after_commit(
    w: &World,
    (m, path, body): (Method, &str, String),
    lock: &'static str,
    queued: &'static str,
) -> (
    tokio::task::JoinHandle<(StatusCode, Value)>,
    sqlx::Transaction<'static, sqlx::Postgres>,
) {
    let tx = hold(&w.pool).await;
    let (base, sess, path) = (w.base.clone(), w.sess.clone(), path.to_owned());
    let job = tokio::spawn(async move { req(&base, m, &path, &sess, &body).await });
    wait_true(&w.pool, ADVISORY_WAIT).await;
    let pool = w.pool.clone();
    let locked = tokio::spawn(async move { lock_table(&pool, lock).await });
    wait_true(&w.pool, queued).await;
    tx.rollback().await.unwrap();
    (job, locked.await.unwrap())
}

/// `reading`(그 표를 읽으려고 기다리는 문장이 있나)이 참이 됐다가, 잠금을 쥔 채로도 거짓이 될 때까지 — DB 가 시한에 끊었다.
async fn ended_by_the_database(pool: &PgPool, reading: &'static str) {
    wait_true(pool, reading).await;
    let gone = async {
        while sqlx::query_scalar::<_, bool>(reading)
            .fetch_one(pool)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(9), gone)
        .await
        .expect("시한이 없다");
}

#[tokio::test]
async fn a_line_change_is_sent_again_when_reading_the_line_is_stuck() {
    let Some(w) = world().await else { return };
    let path = pool_line(&w).await;
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert on agent_exec_credential \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    // 풀 줄인지 읽는 문장이 멈춘다.
    let (job, lock) = lock_after_commit(
        &w,
        (Method::PUT, &path, String::new()),
        "lock table exec_credential in access exclusive mode",
        "select exists (select 1 from pg_locks where not granted and mode = 'AccessExclusiveLock' \
           and relation = 'exec_credential'::regclass)",
    )
    .await;
    assert_eq!(job.await.unwrap().0, StatusCode::NO_CONTENT);
    ended_by_the_database(
        &w.pool,
        "select exists (select 1 from pg_locks where not granted and mode = 'AccessShareLock' \
           and relation = 'exec_credential'::regclass)",
    )
    .await;
    lock.rollback().await.unwrap();
    next_assign(&mut one).await;
}

#[tokio::test]
async fn adding_a_device_answers_even_if_reading_the_devices_is_stuck() {
    let Some(w) = world().await else { return };
    let path = manage_devices(&w).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    assert_eq!(moves(&mut two).await, [OFF]);
    let (s, b) = req(&w.base, Method::DELETE, &path, &w.sess, "").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(moves(&mut two).await, ["unassign"]);
    hold_commits(
        &w.pool,
        "create constraint trigger hold_commit after insert on agent_operator_allow \
           deferrable initially deferred for each row execute function hold_commit()",
    )
    .await;
    // 더한 기기가 유효한지 읽는 문장이 멈춘다.
    let (job, lock) = lock_after_commit(
        &w,
        (Method::PUT, &path, String::new()),
        "lock table agent_operator_allow in access exclusive mode",
        "select exists (select 1 from pg_locks where not granted and mode = 'AccessExclusiveLock' \
           and relation = 'agent_operator_allow'::regclass)",
    )
    .await;
    // 잠금을 쥔 채로 답이 온다 — 보내기는 뒤에서 다시 한다.
    let answer = tokio::time::timeout(Duration::from_secs(9), job).await;
    let (s, b) = answer.expect("시한이 없다").unwrap();
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    lock.rollback().await.unwrap();
    next_assign(&mut two).await;
}

#[tokio::test]
async fn the_former_device_lets_go_even_if_the_audit_is_stuck() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    let mut two = hello(&w.base, &w.ops[1].1).await;
    say(
        &mut two,
        json!({ "type": "hello", "capabilities": { "agentIds": [w.bot] } }),
    )
    .await;
    assert_eq!(moves(&mut one).await, [OFF]);
    moves(&mut two).await;
    let path = format!("/accounts/agents/{}/assignment", w.bot);
    let to_two = json!({ "operatorId": w.ops[1].0 }).to_string();
    // 감사 쓰기만 멈춘다 — 멈출 비밀 부여가 없어 배정 저장은 이 표를 쓰지 않는다.
    let lock = lock_table(&w.pool, "lock table audit_log in share mode").await;
    let (base, sess) = (w.base.clone(), w.sess.clone());
    let job = tokio::spawn(async move { req(&base, Method::PUT, &path, &sess, &to_two).await });
    // 이전 기기는 감사를 기다리지 않고 놓는다. 새 기기는 감사가 남은 뒤에 받는다.
    assert_eq!(moves(&mut one).await, ["unassign"]);
    assert!(moves(&mut two).await.is_empty());
    lock.rollback().await.unwrap();
    assert_eq!(job.await.unwrap().0, StatusCode::OK);
    assert_eq!(audits(&w, "agent.assigned").await, 1);
    assert_eq!(moves(&mut two).await, [OFF]);
}

#[tokio::test]
async fn the_reads_that_close_a_reconnect_are_ended_in_the_database_too() {
    let Some(w) = world().await else { return };
    let bots = [w.bot.clone()];
    for lock in [
        "lock table agent_assignment in access exclusive mode",
        "lock table agent_operator_allow in access exclusive mode",
    ] {
        let tx = lock_table(&w.pool, lock).await;
        let read = gate_shadow::still_on(&w.pool, &w.ops[0].0, &bots);
        let out = tokio::time::timeout(Duration::from_secs(9), read).await;
        assert!(out.expect("시한이 없다").is_err(), "{lock}");
        tx.rollback().await.unwrap();
    }
    let now = gate_shadow::still_on(&w.pool, &w.ops[0].0, &bots).await;
    assert_eq!(now.unwrap(), bots);
}
