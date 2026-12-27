//! 허용 표를 읽지 못한 것은 「배정 없음」이 아니다 — 러너는 403 을 받으면 도는 턴째로 끝난다.
//! 문지기 풀의 하나뿐인 연결을 붙잡아 연결을 못 얻게 하고, 인증은 5xx·중계는 `Unreachable` 로 답하는지 본다. 연결이 돌아오면
//! 허용된 기기는 받고, 배정도 허용도 없는 기기는 그대로 403 이다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 문지기는 프로세스에 하나라 이 파일에는 시험이 하나뿐이다.
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use harkroom_server::auth::{self, AuthPools, RequireAccount, hash_token};
use harkroom_server::core::gate_shadow;
use harkroom_server::core::relay_link::{CheckErr, db_assign_check};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower_service::Service;

async fn id(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

#[tokio::test]
async fn an_unread_allow_table_is_a_server_error_not_a_missing_assignment() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let tag = format!("grf{}", std::process::id());
    const ACCOUNT: &str = "insert into account (kind, handle, display_name, login_id) \
         values ($1, $2, $2, case when $1 = 'human' then $2 end) returning id::text";
    const OPERATOR: &str = "insert into operator (owner_account_id, name, token_hash) \
         values ($1::uuid, $2, $3) returning id::text";
    let owner = id(&pool, ACCOUNT, &["human", &format!("{tag}_h")]).await;
    let agent = id(&pool, ACCOUNT, &["agent", &format!("{tag}_a")]).await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&agent, &owner],
    )
    .await;
    let token = |n: &str| format!("hkop_{tag}_{n}");
    let mut ops = Vec::new();
    for n in ["main", "extra", "none"] {
        let name = format!("{tag}-{n}");
        ops.push(id(&pool, OPERATOR, &[&owner, &name, &hash_token(&token(n))]).await);
    }
    run(
        &pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent, &ops[0], &owner],
    )
    .await;
    run(
        &pool,
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid) on conflict do nothing",
        &[&agent, &ops[1]],
    )
    .await;

    // 문지기 풀은 연결 하나 — 붙잡고 있으면 다음 읽기는 연결을 못 얻는다(운영에서 난 `pool_timeout`).
    let gate = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_millis(200))
        .connect(&url)
        .await
        .unwrap();
    gate_shadow::enable(gate.clone(), true);
    let app = axum::Router::new()
        .route(
            "/me",
            get(|RequireAccount(a, _): RequireAccount| async move { a.id }),
        )
        .layer(axum::middleware::from_fn_with_state(
            AuthPools {
                read: pool.clone(),
                write: None,
            },
            auth::layer,
        ));
    let call = |n: &str| {
        let req = Request::get("/me")
            .header("authorization", format!("Bearer {}", token(n)))
            .header("x-harkroom-agent", &agent)
            .body(Body::empty())
            .unwrap();
        let mut app = app.clone();
        async move {
            let r = app.call(req).await.unwrap();
            let st = r.status();
            let b = to_bytes(r.into_body(), 64 * 1024).await.unwrap();
            (st, String::from_utf8(b.to_vec()).unwrap())
        }
    };
    let check = db_assign_check(pool.clone());
    let relay = |i: usize| check(ops[i].clone(), agent.clone());

    let held = gate.acquire().await.unwrap();
    for n in ["extra", "none"] {
        let (st, body) = call(n).await;
        assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR, "{n}: {body}");
        assert!(body.contains(r#""code":"internal""#), "{n}: {body}");
    }
    assert_eq!(relay(1).await, Err(CheckErr::Unreachable));
    // 배정된 기기는 허용 표를 읽지 않으니 그대로 받는다.
    assert_eq!(call("main").await, (StatusCode::OK, agent.clone()));
    assert_eq!(relay(0).await, Ok(true));
    drop(held);

    assert_eq!(call("extra").await, (StatusCode::OK, agent.clone()));
    assert_eq!(relay(1).await, Ok(true));
    let (st, body) = call("none").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(body.contains(r#""code":"not_assigned""#), "{body}");
    assert_eq!(relay(2).await, Ok(false));

    // 기기를 빼면 바로 403 이다.
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&agent, &ops[1]],
    )
    .await;
    assert_eq!(call("extra").await.0, StatusCode::FORBIDDEN);
    assert_eq!(relay(1).await, Ok(false));

    run(
        &pool,
        "delete from agent_assignment where agent_id = $1::uuid",
        &[&agent],
    )
    .await;
    run(
        &pool,
        "delete from operator where owner_account_id = $1::uuid",
        &[&owner],
    )
    .await;
    run(
        &pool,
        "delete from agent_config where account_id = $1::uuid",
        &[&agent],
    )
    .await;
    for a in [&agent, &owner] {
        run(&pool, "delete from account where id = $1::uuid", &[a]).await;
    }
}
