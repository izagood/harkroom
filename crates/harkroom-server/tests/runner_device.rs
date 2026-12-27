//! 기기마다의 러너 버전(migration 292)을 실제 스키마에서 본다: 러너의 `inbox.poll` 이 **폴이 온 오퍼레이터** 줄에 적히고, 두 기기의
//! 러너가 서로 덮지 않고, `GET /accounts/agents` 의 `runnerDevices` 가 지금 도는 기기만 싣는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
mod common;

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{Method, StatusCode};
use harkroom_server::auth::{Account, Auth, AuthPools, Operator, Via, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::mcp::route::{McpState, handle};
use harkroom_server::core::mcp::writes::McpWrites;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::core::runner_device::RUNNER_DEVICE_PRIVILEGES;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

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

struct Env {
    pool: PgPool,
    state: McpState,
    base: String,
    owner: String,
    agent: String,
}

impl Env {
    /// 그 오퍼레이터를 거친 `inbox.poll` 하나. `turn` 이면 러너가 아니라 턴이 부른 것이다.
    async fn poll(&self, op: &str, version: &str, turn: bool) {
        let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"inbox.poll","arguments":{"version":version}}});
        let mut req = axum::http::Request::post("/mcp")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json");
        if turn {
            req = req.header("x-harkroom-turn-id", "00000000-0000-4000-8000-000000000001");
        }
        let mut req = req.body(Body::from(rpc.to_string())).unwrap();
        req.extensions_mut().insert(Auth {
            account: Some(Account {
                id: self.agent.clone(),
                handle: "rd_agent".into(),
                display_name: "a".into(),
                kind: "agent".into(),
                is_admin: false,
                role: "member".into(),
                status: "available".into(),
                status_text: None,
                avatar_attachment_id: None,
            }),
            operator: Some(Operator {
                id: op.into(),
                owner_account_id: self.owner.clone(),
                name: "op".into(),
            }),
            credential_hash: None,
            via: Some(Via::Operator),
        });
        let res = handle(
            State(self.state.clone()),
            ConnectInfo("127.0.0.1:9".parse().unwrap()),
            req,
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        let b = res.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&b).into_owned();
        assert!(text.contains("entries"), "{text}");
    }

    async fn agent_row(&self) -> Value {
        let (s, _, raw) = common::send(
            &self.base,
            Method::GET,
            "/accounts/agents",
            &[("authorization", "Bearer rd-owner")],
            "",
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        v["agents"][0].clone()
    }

    async fn devices(&self) -> Value {
        self.agent_row().await["runnerDevices"].clone()
    }

    async fn age(&self, op: &str, minutes: &str) {
        exec(
            &self.pool,
            "update agent_runner_device set seen_at = now() - make_interval(mins => $2::int) where operator_id = $1::uuid",
            &[op, minutes],
        )
        .await;
    }
}

async fn setup(url: &str) -> (Env, String, String) {
    let pool = PgPool::connect(url).await.unwrap();
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.to_owned());
    let narrow = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&narrow, RUNNER_DEVICE_PRIVILEGES, &[]).await;
    assert_eq!(missing.unwrap(), Vec::<String>::new());

    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ('rd_owner', 'o', 'human', 'rd_owner') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 hour')",
        &[&hash_token("rd-owner"), &owner],
    )
    .await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('rd_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, instructions, owner_account_id) values ($1::uuid, '', $2::uuid)",
        &[&agent, &owner],
    )
    .await;
    const OP: &str = "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text";
    let assigned = one(&pool, OP, &[&owner, "rd-assigned"]).await;
    let extra = one(&pool, OP, &[&owner, "rd-extra"]).await;
    exec(
        &pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent, &assigned, &owner],
    )
    .await;

    let writes = McpWrites {
        runner_version: Some(pool.clone()),
        runner_device: Some(narrow.clone()),
        leak: Some(Arc::new(
            harkroom_server::core::leak_guard::LeakGuard::load(pool.clone())
                .await
                .unwrap(),
        )),
        ..Default::default()
    };
    writes
        .presence
        .set(harkroom_server::core::relay_live::PresenceMark::new(
            pool.clone(),
            None,
            Arc::new(|_, _| {}),
        ))
        .ok()
        .unwrap();
    let core = OperatorCore::new(
        pool.clone(),
        narrow,
        Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
        Hub::new(),
        OperatorHub::new(),
        OpTiming::default(),
    );
    let app = router(
        core,
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let env = Env {
        state: McpState {
            pool: pool.clone(),
            writes,
        },
        base: format!("http://{}", common::serve(app).await),
        pool,
        owner,
        agent,
    };
    (env, assigned, extra)
}

#[tokio::test]
async fn poll_records_the_device_it_came_from() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (env, assigned, extra) = setup(&url).await;
    assert_eq!(env.devices().await, json!([]), "폴이 없으면 모른다");

    // 배정은 `assigned` 인데 러너는 허용된 다른 기기에서 돈다.
    env.poll(&extra, "0.5.2", false).await;
    let row = env.agent_row().await;
    assert_eq!(
        row["runnerDevices"],
        json!([{"operatorId": extra, "version": "0.5.2"}])
    );
    assert_eq!(row["assignment"]["operatorId"], json!(assigned));
    assert_eq!(row["runnerVersion"], "0.5.2", "옛 앱이 읽는 칸은 그대로");

    // 두 기기에서 함께 돌면 줄도 둘 — 서로 덮지 않는다.
    env.poll(&assigned, "0.5.1", false).await;
    env.poll(&extra, "0.5.2", false).await;
    assert_eq!(
        env.devices().await,
        json!([{"operatorId": assigned, "version": "0.5.1"}, {"operatorId": extra, "version": "0.5.2"}])
    );

    // 턴이 부른 폴의 버전은 적지 않는다.
    env.poll(&extra, "9.9.9", true).await;
    assert!(!env.devices().await.to_string().contains("9.9.9"));

    // 이제 그 기기에서 돌지 않는 러너의 옛 줄은 빠진다.
    env.age(&assigned, "30").await;
    assert_eq!(
        env.devices().await,
        json!([{"operatorId": extra, "version": "0.5.2"}])
    );
    // 둘 다 꺼지면 마지막으로 돈 기기 하나.
    env.age(&extra, "20").await;
    assert_eq!(
        env.devices().await,
        json!([{"operatorId": extra, "version": "0.5.2"}])
    );
    // 폐기된 기기는 빼고 본다.
    exec(
        &env.pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&extra],
    )
    .await;
    assert_eq!(
        env.devices().await,
        json!([{"operatorId": assigned, "version": "0.5.1"}])
    );
}
