//! 외부 실행 에이전트 시험이 함께 쓰는 준비물.
#![allow(dead_code)]
use super::common;
use axum::http::{Method, StatusCode};
use harkroom_server::auth::hash_token;
use harkroom_server::core::{external_agent::new_token, switches};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 시험 DB. 환경 변수가 없으면 건너뛴다. 전체 스위치를 켜 둔다.
pub async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let p = sqlx::postgres::PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await
        .unwrap();
    switch(&p, "on").await;
    Some(p)
}

pub async fn one(p: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(p).await.unwrap()
}

pub async fn run(p: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.execute(p).await.unwrap();
}

pub async fn switch(p: &PgPool, v: &str) {
    run(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_EXTERNAL_AGENTS', 'all', $1) \
         on conflict (key, scope) do update set value = excluded.value",
        &[v],
    )
    .await;
    switches::reload(p).await.unwrap();
}

pub async fn person(p: &PgPool, handle: &str, role: &str) -> String {
    let id = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner', 'admin')) returning id::text",
        &[handle, role],
    )
    .await;
    run(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&format!("web-{handle}")), &id],
    )
    .await;
    id
}

pub async fn channel(p: &PgPool, name: &str) -> String {
    one(
        p,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'public') returning id::text",
        &[name],
    )
    .await
}

pub async fn rpc(
    base: &str,
    token: &str,
    extra: &[(&str, &str)],
    method: &str,
    params: Value,
) -> (StatusCode, Value) {
    let auth = format!("Bearer {token}");
    let mut h = vec![
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    h.extend_from_slice(extra);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (s, _, b) = common::send(base, Method::POST, "/bot/mcp", &h, &body.to_string()).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

pub async fn wakes(p: &PgPool, who: &str) -> String {
    one(
        p,
        "select count(*)::text from inbox where account_id = $1::uuid",
        &[who],
    )
    .await
}

/// 표에 바로 넣은 봇과 토큰. `channel` 을 주면 허용하고 넣고 켠다. `(id, 토큰)`.
pub async fn seed_bot(
    p: &PgPool,
    handle: &str,
    owner: &str,
    channel: Option<&str>,
) -> (String, String) {
    let id = one(
        p,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id, execution, invoke_scope, credential_scope, trust_siblings) \
         values ($1::uuid, $2::uuid, 'external', 'owner', 'none', false)",
        &[&id, owner],
    )
    .await;
    run(
        p,
        "insert into external_agent(account_id, created_by, webhook_url_sealed, webhook_key_sealed, webhook_host) \
         values ($1::uuid, $2::uuid, 'x', 'x', 'hook.example.com')",
        &[&id, owner],
    )
    .await;
    let token = new_token().to_string();
    run(
        p,
        "insert into external_agent_token(agent_id, token_hash, created_by, expires_at) \
         values ($1::uuid, $2, $3::uuid, now() + interval '90 days')",
        &[&id, &hash_token(&token), owner],
    )
    .await;
    if let Some(c) = channel {
        run(
            p,
            "insert into external_agent_channel(agent_id, channel_id, from_seq, allowed_by) \
             values ($1::uuid, $2::uuid, 0, $3::uuid)",
            &[&id, c, owner],
        )
        .await;
        run(
            p,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[c, &id],
        )
        .await;
        run(
            p,
            "update external_agent set state = 'on' where account_id = $1::uuid",
            &[&id],
        )
        .await;
    }
    (id, token)
}
