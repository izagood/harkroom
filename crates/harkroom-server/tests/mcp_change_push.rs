//! 에이전트 설정에서 MCP 를 켜고 끄면 기기가 [다시 시작]·재접속 없이 새 정의(`mcpServers`)를 받는지 실제 Postgres 와 가짜 기기 셋으로 본다.
//! 기기 하나는 배정, 하나는 허용 줄로만 이 에이전트를 돌리고, 셋째는 같은 주인이지만 상관없는 기기다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 켬·끔은 돌릴 수 있는 기기 전부에 `assign` 한 장으로만 간다 — 도는 턴을 건드리는 프레임(`agent.restart`·`unassign`)은 없다.
//! - 목록이 그대로거나 MCP 와 무관한 저장이면 아무것도 가지 않는다. 쉬게 해 둔 에이전트에도 가지 않는다.
//! - 끊겨 있던 기기는 다시 붙을 때 새 정의를 받는다.
//! - 자격 범위를 함께 바꾸면 둘 다 쓴 뒤의 정의가 간다. 저장 도중 요청이 끊겨도 커밋된 켬은 간다.
//! - 정의를 받은 때에는 비밀 부여가 이미 정지돼 있고, 요청이 끊겨도 부여 정지와 자격 범위는 켬과 함께 남는다.
//! - 잇단 켬·끔에서 마지막에 받은 정의가 DB 와 같다.
mod common;

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, process_hub, set_process_hub};
use harkroom_server::core::{agent_create, gate_shadow};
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
    let mut r = format!("{}/operator", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(r).await.unwrap().0;
    say(&mut ws, json!({ "type": "hello" })).await;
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
    /// 비밀 하나를 만들어 이 에이전트에게 준다.
    async fn grant(&self, name: &str) {
        run(
            &self.pool,
            "with s as (insert into secret(name, kind, owner_account_id) \
               select $1, 'text', owner_account_id from agent_config where account_id = $2::uuid returning id, owner_account_id) \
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
                trust,
            },
            auth(),
            cors,
        )
        .router,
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
async fn a_committed_toggle_is_sent_even_if_the_request_is_dropped() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    w.grant("mcp-push-dropped").await;
    // 설정 칸 쓰기를 세워 둔다 — 요청은 MCP 를 커밋한 뒤 여기서 멈춘다.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("lock table agent_config in share mode")
        .execute(&mut *tx)
        .await
        .unwrap();
    let (base, sess) = (w.base.clone(), w.sess.clone());
    let path = format!("/accounts/agents/{}", w.bot);
    let job = tokio::spawn(async move {
        let body = json!({ "mcpServers": ["jira"], "instructions": "x" }).to_string();
        req(&base, Method::PATCH, &path, &sess, &body).await
    });
    // 아직 다 쓰지 않았으니 보내지 않는다. 요청이 끊기면 보낸다.
    assert!(moves(&mut one).await.is_empty());
    let on: i64 =
        sqlx::query_scalar("select count(*) from agent_mcp_server where agent_id = $1::uuid")
            .bind(&w.bot)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    assert_eq!(on, 1, "MCP 는 이미 커밋됐다");
    assert_eq!(w.live_grants().await, 0, "부여 정지도 함께 커밋됐다");
    job.abort();
    assert_eq!(moves(&mut one).await, [JIRA]);
    assert_eq!(w.live_grants().await, 0);
    tx.rollback().await.unwrap();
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

#[tokio::test]
async fn the_credential_scope_is_committed_with_the_mcp_list() {
    let Some(w) = world().await else { return };
    let mut one = hello(&w.base, &w.ops[0].1).await;
    assert_eq!(moves(&mut one).await, [OFF]);
    // 표시 이름 쓰기를 세워 둔다 — 요청은 MCP 를 커밋한 뒤, 설정 칸을 쓰기 앞에서 멈춘다(외래 키 확인은 막지 않는 잠금).
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("select 1 from account where id = $1::uuid for no key update")
        .bind(&w.bot)
        .execute(&mut *tx)
        .await
        .unwrap();
    let (base, sess) = (w.base.clone(), w.sess.clone());
    let path = format!("/accounts/agents/{}", w.bot);
    let job = tokio::spawn(async move {
        let body = json!({
            "mcpServers": ["mine"], "credentialScope": "personal", "invokeScope": "owner", "displayName": "Other"
        })
        .to_string();
        req(&base, Method::PATCH, &path, &sess, &body).await
    });
    assert!(moves(&mut one).await.is_empty());
    job.abort();
    assert_eq!(moves(&mut one).await, [r#"assign personal ["mine"]"#]);
    tx.rollback().await.unwrap();
}
