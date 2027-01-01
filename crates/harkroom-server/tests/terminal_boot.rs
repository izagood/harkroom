//! 러너가 내려간 에이전트의 터미널 열기(`POST /agent-sessions/interactive`)를 실제 스키마에서 본다 — 소유자가 아니면 기기에 아무것도
//! 보내지 않는지, 꺼 둔 에이전트는 띄우지 않는지, 기다리는 사이 소유자가 바뀌면 열지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use axum::extract::{Request, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::operator_hub::{OpOut, OperatorHub};
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check};
use harkroom_server::core::relay_routes::{self, RelayCore};
use harkroom_server::core::turn_settle::settle_hook;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

async fn press(core: &Arc<RelayCore>, me: &str, admin: bool, agent: &str) -> (u16, Value) {
    let id = "7b000000-0000-4000-8000-000000000001";
    let body = json!({ "agentAccountId": agent, "channelId": id, "threadRootId": id });
    let mut req = Request::builder()
        .method("POST")
        .uri("/agent-sessions/interactive")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: me.into(),
            handle: "x".into(),
            display_name: "x".into(),
            kind: "human".into(),
            is_admin: admin,
            role: if admin { "admin" } else { "member" }.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        credential_hash: Some("h".into()),
        ..Auth::default()
    });
    let r = relay_routes::interactive(State(core.clone()), req).await;
    let st = r.status().as_u16();
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn wakes(rx: &mut UnboundedReceiver<OpOut>) -> usize {
    let mut n = 0;
    while let Ok(o) = rx.try_recv() {
        if let OpOut::Text(t) = o {
            let f: Value = serde_json::from_str(&t).unwrap();
            n += usize::from(f["type"] == "wake");
        }
    }
    n
}

#[tokio::test]
async fn only_the_owner_of_an_enabled_agent_boots_its_runner() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let owner = one(&pool, HUMAN, &["tb-owner"]).await;
    let other = one(&pool, HUMAN, &["tb-other"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('tb-bot', 'tb-bot', 'agent') returning id::text",
        &[],
    )
    .await;
    one(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[&agent, &owner],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'tb', 'tb') returning id::text",
        &[&owner],
    )
    .await;
    one(
        &pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning agent_id::text",
        &[&agent, &op, &owner],
    )
    .await;

    let (hub, ops) = (RelayHub::new(None), OperatorHub::new());
    let link = RelayLink::spawn(
        hub.clone(),
        ops.clone(),
        db_assign_check(pool.clone()),
        LinkHooks::default(),
    );
    let core = RelayCore::new(
        pool.clone(),
        pool.clone(),
        Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        link,
        None,
        harkroom_server::core::ws::Timing::from_env(),
        settle_hook(pool.clone()),
    );
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = ops.add_operator(&op, tx);
    ops.on_operator_message(
        &reg,
        &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
            "wakeFrames": true, "poolAgents": [agent] })
        .to_string(),
    );

    // 소유자가 아니면(admin 이어도) 기기에 아무것도 가지 않는다.
    for admin in [false, true] {
        assert_eq!(press(&core, &other, admin, &agent).await.0, 403);
    }
    assert_eq!(wakes(&mut rx), 0);

    // 꺼 둔 에이전트는 소유자가 눌러도 띄우지 않는다.
    const DISABLE: &str =
        "update account set disabled_at = now() where id = $1::uuid returning id::text";
    const ENABLE: &str =
        "update account set disabled_at = null where id = $1::uuid returning id::text";
    one(&pool, DISABLE, &[&agent]).await;
    let (st, b) = press(&core, &owner, false, &agent).await;
    assert_eq!((st, wakes(&mut rx)), (404, 0), "{b}");
    one(&pool, ENABLE, &[&agent]).await;

    // 소유자가 누르면 간다. 러너가 뜨는 사이 소유자가 바뀌면 그 러너에 열기를 보내지 않는다.
    let (core2, owner2, agent2) = (core.clone(), owner.clone(), agent.clone());
    let t = tokio::spawn(async move { press(&core2, &owner2, false, &agent2).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(wakes(&mut rx), 1);
    one(
        &pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid returning account_id::text",
        &[&agent, &other],
    )
    .await;
    let frames: Arc<Mutex<Vec<Value>>> = Arc::default();
    let f2 = frames.clone();
    let _runner = hub.add_runner(
        &agent,
        Arc::new(move |f: &Value| {
            f2.lock().unwrap().push(f.clone());
            true
        }),
    );
    let f = json!({ "type": "announce", "sessions": [], "caps": ["interactive"] });
    hub.on_runner_frame(&agent, f.as_object().unwrap());
    let (st, b) = t.await.unwrap();
    assert_eq!(st, 403, "{b}");
    assert!(
        !frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f["type"] == "interactive.open")
    );
}
