//! 에이전트 설정 화면의 상태 값(`core/agent_activity.rs`)과 만료 허락 지우기(`core/account_grants_expired.rs`)를 실제 Postgres 로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 보는 사람이 없는 비공개 채널의 스레드는 제목도 채널 이름도 나오지 않는다. 소유자든 관리자든 같다.
//! - 소유자나 관리자가 아니면 없는 에이전트와 같은 404.
//! - 만료된 `tool.allow` 만 지운다. 살아 있는 것·기한 없는 것·다른 능력은 남는다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::account_grant_revoke::{self, AccountGrantRevokeState};
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn human(pool: &PgPool, handle: &str, admin: bool) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await;
    if admin {
        sqlx::query("update account set is_admin = true, role = 'admin' where id = $1::uuid")
            .bind(&id)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')")
        .bind(hash_token(handle))
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
    id
}

/// 채널 하나 + 제목 붙은 스레드 하나 + 그 에이전트의 답글 + 살아 있는 턴.
async fn thread(
    pool: &PgPool,
    name: &str,
    visibility: &str,
    by: &str,
    agent: &str,
    epoch: &str,
) -> String {
    let ch = one(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text",
        &[name, visibility, by],
    )
    .await;
    let root = one(
        pool,
        "insert into message(channel_id, author_id, kind, body) values ($1::uuid, $2::uuid, 'user', $3 || '-body') returning id::text",
        &[&ch, by, name],
    )
    .await;
    one(
        pool,
        "insert into message(channel_id, author_id, kind, body, thread_root_id) values ($1::uuid, $2::uuid, 'user', 'done', $3::uuid) returning id::text",
        &[&ch, agent, &root],
    )
    .await;
    one(
        pool,
        "insert into thread_title(thread_root_id, agent_title) values ($1::uuid, $2 || '-title') returning thread_root_id::text",
        &[&root, name],
    )
    .await;
    one(
        pool,
        "insert into agent_session_live(session_id, agent_account_id, channel_id, thread_root_id, harness, started_at, hub_epoch) \
         values ($1, $2::uuid, $3::uuid, $4::uuid, 'claude-code', now() - interval '3 minutes', $5::uuid) returning session_id",
        &[name, agent, &ch, &root, epoch],
    )
    .await;
    ch
}

async fn call(base: &str, m: Method, path: &str, token: &str) -> (StatusCode, Value, String) {
    let auth = format!("Bearer {token}");
    let (s, _, b) = common::send(base, m, path, &[("authorization", &auth)], "").await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null), b)
}

#[tokio::test]
async fn states_activity_and_expired_grants() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = human(&pool, "aa-alice", false).await;
    let bob = human(&pool, "aa-bob", false).await;
    human(&pool, "aa-admin", true).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('aa-agent', 'aa-agent', 'agent') returning id::text",
        &[],
    )
    .await;
    one(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[&agent, &alice],
    )
    .await;
    let epoch = one(
        &pool,
        "insert into relay_hub(hub_epoch, impl) values (gen_random_uuid(), 'rust') returning hub_epoch::text",
        &[],
    )
    .await;
    thread(&pool, "aa-open", "public", &alice, &agent, &epoch).await;
    let hidden = thread(&pool, "aa-hidden", "private", &bob, &agent, &epoch).await;

    let auth = AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::parse(None).unwrap());
    let core = OperatorCore::new(
        pool.clone(),
        pool.clone(),
        trust.clone(),
        Hub::new(),
        OperatorHub::new(),
        OpTiming::default(),
    );
    let grants = account_grant_revoke::routes(
        AccountGrantRevokeState {
            write: pool.clone(),
            trust,
            clear_expired: true,
            by_id: true,
        },
        auth.clone(),
        cors.clone(),
    );
    let app = router(core, auth, cors).merge(grants.router);
    let base = format!("http://{}", common::serve(app).await);

    // ---- 상태 목록: 소유자·관리자만 본다 ----
    let (s, v, raw) = call(&base, Method::GET, "/accounts/agent-states", "aa-alice").await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    assert_eq!(v["agents"].as_array().unwrap().len(), 1, "{raw}");
    assert_eq!(v["agents"][0]["agentId"], json!(agent));
    assert_eq!(v["agents"][0]["state"], "working");
    assert_eq!(v["agents"][0]["liveTurns"], 2);
    let (_, v, _) = call(&base, Method::GET, "/accounts/agent-states", "aa-bob").await;
    assert_eq!(v["agents"], json!([]));
    let (s, _, raw) = call(
        &base,
        Method::GET,
        "/accounts/agent-states?connections=1",
        "aa-admin",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{raw}");

    // ---- 상세: 안 보이는 채널의 제목·이름·id 가 새지 않는다 ----
    let path = format!("/accounts/agents/{agent}/activity");
    for who in ["aa-alice", "aa-admin"] {
        let (s, v, raw) = call(&base, Method::GET, &path, who).await;
        assert_eq!(s, StatusCode::OK, "{raw}");
        assert!(!raw.contains("aa-hidden"), "{who}: {raw}");
        assert!(!raw.contains(&hidden), "{who}: {raw}");
        let working = v["working"].as_array().unwrap();
        assert_eq!(working.len(), 2, "{raw}");
        assert_eq!(working.iter().filter(|w| w["thread"].is_null()).count(), 1);
        assert!(working.iter().all(|w| w["startedAt"].is_string()));
        let recent = v["recentThreads"].as_array().unwrap();
        assert_eq!(recent.len(), 1, "{raw}");
        assert_eq!(recent[0]["thread"]["title"], "aa-open-title");
        assert_eq!(recent[0]["thread"]["channelName"], "aa-open");
    }
    let (s, _, raw) = call(&base, Method::GET, &path, "aa-bob").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{raw}");
    let none = "/accounts/agents/00000000-0000-4000-8000-000000000999/activity";
    let (s, _, missing) = call(&base, Method::GET, none, "aa-bob").await;
    assert_eq!((s, missing), (StatusCode::NOT_FOUND, raw));

    // 채널에 들어가면 보인다.
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&hidden)
        .bind(&alice)
        .execute(&pool)
        .await
        .unwrap();
    let (_, v, raw) = call(&base, Method::GET, &path, "aa-alice").await;
    assert_eq!(v["recentThreads"].as_array().unwrap().len(), 2, "{raw}");
    assert!(raw.contains("aa-hidden-title"), "{raw}");

    // ---- 첫 글이 지워진 스레드: 지금 하는 일의 줄은 남고 제목·발췌만 빠진다 ----
    let titles = |v: &Value| {
        let mut t: Vec<(String, Value, Value)> = v["working"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| &w["thread"])
            .map(|t| {
                (
                    t["channelName"].as_str().unwrap().to_string(),
                    t["title"].clone(),
                    t["excerpt"].clone(),
                )
            })
            .collect();
        t.sort_by(|a, b| a.0.cmp(&b.0));
        t
    };
    let row = |n: &str, t: Value, e: Value| (n.to_string(), t, e);
    let open_row = row("aa-open", json!("aa-open-title"), json!("aa-open-body"));
    assert_eq!(
        titles(&v),
        [
            row(
                "aa-hidden",
                json!("aa-hidden-title"),
                json!("aa-hidden-body")
            ),
            open_row.clone(),
        ]
    );
    sqlx::query("update message set deleted_at = now() where channel_id = $1::uuid and thread_root_id is null")
        .bind(&hidden)
        .execute(&pool)
        .await
        .unwrap();
    let (_, v, raw) = call(&base, Method::GET, &path, "aa-alice").await;
    assert_eq!(
        titles(&v),
        [row("aa-hidden", Value::Null, Value::Null), open_row],
        "{raw}"
    );
    assert_eq!(v["recentThreads"].as_array().unwrap().len(), 1, "{raw}");

    // ---- 만료된 허락 지우기 ----
    for (cap, scope, expires) in [
        ("tool.allow", "old-1", "now() - interval '1 day'"),
        ("tool.allow", "old-2", "now() - interval '1 minute'"),
        ("tool.allow", "live", "now() + interval '1 day'"),
        ("tool.allow", "forever", "null"),
        ("merge", "other-cap", "now() - interval '1 day'"),
    ] {
        let sql = format!(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at) \
             values ($1::uuid, $2, $3, $4::uuid, {expires})"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&agent)
            .bind(cap)
            .bind(scope)
            .bind(&alice)
            .execute(&pool)
            .await
            .unwrap();
    }
    let path = format!("/accounts/{agent}/expired-grants?capability=tool.allow");
    let (s, _, _) = call(&base, Method::DELETE, &path, "aa-bob").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let other = format!("/accounts/{agent}/expired-grants?capability=merge");
    let (s, _, _) = call(&base, Method::DELETE, &other, "aa-alice").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v, raw) = call(&base, Method::DELETE, &path, "aa-alice").await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    assert_eq!(v, json!({ "removed": 2 }));
    let left: Vec<String> = sqlx::query_scalar(
        "select scope from account_grant where account_id = $1::uuid order by scope",
    )
    .bind(&agent)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, ["forever", "live", "other-cap"]);
    let (_, v, _) = call(&base, Method::DELETE, &path, "aa-alice").await;
    assert_eq!(v, json!({ "removed": 0 }));
    let audits: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'grant.expired_cleared' and target = $1",
    )
    .bind(&agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audits, 1, "지운 것이 없으면 감사도 없다");
}
