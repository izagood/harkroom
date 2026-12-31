//! 에이전트별 codex 샌드박스 칸(`codexSandbox`, migration 257)을 실제 Postgres 와 Rust 라우트로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! - 소유자(사람)가 PATCH 로 넣으면 저장·감사(`agent.updated`)되고, 러너가 읽는 `GET /agent/config` 에 같은 값이 실린다.
//! - 에이전트 토큰은 여는 값을 넣지 못한다(403 `human_required`) — 닫기(null)는 막지 않는다.
//! - 소유자가 아닌 member 는 403, 규칙에 안 맞는 쓰기 폴더는 400, 아무것도 열지 않는 값은 null 로 접힌다.
//! - 칸 권한이 없는 서버는 그 칸을 담은 PATCH 만 503 이다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::{agent_config_read, agent_create};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn account(pool: &PgPool, handle: &str, kind: &str, role: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn session(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query(
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
    )
    .bind(hash_token(token))
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    format!("Bearer {token}")
}

async fn app(pool: &PgPool, codex_sandbox: bool) -> String {
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let r = agent_create::routes(
        agent_create::AgentCreateState {
            pool: pool.clone(),
            write: Some(pool.clone()),
            patch_write: Some(pool.clone()),
            patch_rename: false,
            patch_disable: false,
            patch_codex_sandbox: codex_sandbox,
            trust,
        },
        auth(),
        cors.clone(),
    )
    .router
    .merge(
        agent_config_read::routes(
            agent_config_read::AgentConfigState {
                read: pool.clone(),
                write: pool.clone(),
                shared: pool.clone(),
            },
            auth(),
            cors,
        )
        .router,
    );
    format!("http://{}", common::serve(r).await)
}

async fn call(base: &str, m: Method, path: &str, bearer: &str, body: &str) -> (StatusCode, Value) {
    let mut h = vec![("authorization", bearer)];
    if !body.is_empty() {
        h.push(("content-type", "application/json"));
    }
    let (s, _, b) = common::send(base, m, path, &h, body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn codex_sandbox_owner_writes_runner_reads() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let tag = format!("cs{}", std::process::id());
    let base = app(&pool, true).await;

    let owner = account(&pool, &format!("{tag}-owner"), "human", "member").await;
    let other = account(&pool, &format!("{tag}-other"), "human", "member").await;
    let agent = account(&pool, &format!("{tag}-bot"), "agent", "member").await;
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&pool)
    .await
    .unwrap();
    let owner_tok = session(&pool, &owner, &format!("{tag}-owner-sess")).await;
    let other_tok = session(&pool, &other, &format!("{tag}-other-sess")).await;
    let agent_tok = session(&pool, &agent, &format!("{tag}-bot-sess")).await;
    let path = format!("/accounts/agents/{agent}");

    // 기본: 칸 없음 = null — 러너는 지금 그대로 돈다.
    let (s, v) = call(&base, Method::GET, "/agent/config", &agent_tok, "").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["codexSandbox"], Value::Null, "{v}");

    let open = r#"{"codexSandbox":{"networkAccess":true,"writableRoots":["/srv/repo"]}}"#;
    // 에이전트 토큰은 여는 값을 넣지 못한다.
    let (s, v) = call(&base, Method::PATCH, &path, &agent_tok, open).await;
    assert_eq!(
        (s, code(&v)),
        (StatusCode::FORBIDDEN, "human_required"),
        "{v}"
    );
    // 소유자가 아닌 사람도 못 넣는다.
    let (s, v) = call(&base, Method::PATCH, &path, &other_tok, open).await;
    assert_eq!((s, code(&v)), (StatusCode::FORBIDDEN, "forbidden"), "{v}");
    // 규칙에 안 맞는 쓰기 폴더는 400.
    for bad in [
        r#"{"codexSandbox":{"writableRoots":["~/x"]}}"#,
        r#"{"codexSandbox":{"writableRoots":["/a/../etc"]}}"#,
        r#"{"codexSandbox":{"networkAccess":true,"sandboxMode":"danger-full-access"}}"#,
    ] {
        let (s, v) = call(&base, Method::PATCH, &path, &owner_tok, bad).await;
        assert_eq!(
            (s, code(&v)),
            (StatusCode::BAD_REQUEST, "invalid_request"),
            "{bad} {v}"
        );
    }
    let stored: Option<String> = sqlx::query_scalar(
        "select codex_sandbox::text from agent_config where account_id = $1::uuid",
    )
    .bind(&agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, None, "refused PATCHes leave the column empty");

    // 소유자가 넣으면 뷰와 /agent/config 에 같은 값.
    let want = json!({ "networkAccess": true, "writableRoots": ["/srv/repo"] });
    let (s, v) = call(&base, Method::PATCH, &path, &owner_tok, open).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["codexSandbox"], want, "{v}");
    let (s, v) = call(&base, Method::GET, "/agent/config", &agent_tok, "").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["codexSandbox"], want, "{v}");
    let detail: Value = sqlx::query_scalar(
        "select detail from audit_log where action = 'agent.updated' and target = $1 order by id desc limit 1",
    )
    .bind(&agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(detail["codexSandbox"]["after"], want, "{detail}");

    // 닫기는 에이전트 토큰도 된다 — 아무것도 열지 않는 값은 null 로 접힌다.
    let (s, v) = call(
        &base,
        Method::PATCH,
        &path,
        &agent_tok,
        r#"{"codexSandbox":{"networkAccess":false,"writableRoots":[]}}"#,
    )
    .await;
    // 에이전트는 소유자가 아니라 성공 길에서 403 이다 — 여는 값 판정(human_required)에는 걸리지 않는다.
    assert_eq!((s, code(&v)), (StatusCode::FORBIDDEN, "forbidden"), "{v}");
    let (s, v) = call(
        &base,
        Method::PATCH,
        &path,
        &owner_tok,
        r#"{"codexSandbox":null}"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["codexSandbox"], Value::Null, "{v}");

    // 칸 권한이 없는 서버: 그 칸을 담은 PATCH 만 503, 다른 PATCH 는 그대로.
    let off = app(&pool, false).await;
    let (s, v) = call(&off, Method::PATCH, &path, &owner_tok, open).await;
    assert_eq!(
        (s, code(&v)),
        (StatusCode::SERVICE_UNAVAILABLE, "codex_sandbox_unavailable"),
        "{v}"
    );
    let (s, v) = call(
        &off,
        Method::PATCH,
        &path,
        &owner_tok,
        r#"{"chromeEnabled":false}"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}
