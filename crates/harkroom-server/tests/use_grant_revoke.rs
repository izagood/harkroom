//! 계정·소유자·MCP 서버·비밀·API 연결이 바뀔 때 사용 허용(`agent_use_grant`)이 같이 정리되는지 실제 Postgres 와 라우트로 본다.
//! 자리마다 정리된 줄과 그대로 남아야 하는 줄을 함께 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{Account, AuthPools, MetricsToken, hash_token};
use harkroom_server::core::account_delete::{Outcome, delete_human_account};
use harkroom_server::core::attachment_store::LocalStorage;
use harkroom_server::core::mcp::grant_writes;
use harkroom_server::core::{
    account_grant_revoke, agent_create, agent_delete, channel_delete, connectors_write,
    decide_stage, exec_key_remove, grant_decide, secrets_read, use_grant_revoke,
};
use harkroom_server::routes::{AppState, MOVED, router};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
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

async fn human(pool: &PgPool, handle: &str, role: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner','admin')) returning id::text",
        &[handle, role],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&id, owner],
    )
    .await;
    id
}

async fn secret(pool: &PgPool, name: &str, owner: &str) -> String {
    one(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[name, owner],
    )
    .await
}

async fn secret_grant(pool: &PgPool, secret: &str, agent: &str, channel: &str, by: &str) -> String {
    one(
        pool,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) \
         values ($1::uuid, $2::uuid, nullif($3, '')::uuid, $4::uuid) returning id::text",
        &[secret, agent, channel, by],
    )
    .await
}

async fn channel(pool: &PgPool, name: &str, by: &str) -> String {
    one(
        pool,
        "insert into channel(name, kind, visibility, created_by, archived_at) \
         values ($1, 'standard', 'public', $2::uuid, now()) returning id::text",
        &[name, by],
    )
    .await
}

async fn connector(pool: &PgPool, name: &str, owner: &str) -> String {
    one(
        pool,
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ($1, $2::uuid, 'https://example.invalid', 'none', array['GET']) returning id::text",
        &[name, owner],
    )
    .await
}

/// `api.call` 부여 — `parent` 가 있으면 거기서 다시 준 줄.
async fn api_grant(
    pool: &PgPool,
    agent: &str,
    connector: &str,
    by: &str,
    parent: &str,
    reason: &str,
) -> String {
    one(
        pool,
        "insert into account_grant(account_id, capability, scope, granted_by, parent_grant_id, suspended_at, suspend_reason) \
         values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid, nullif($4, '')::uuid, \
                 case when $5 <> '' then now() end, nullif($5, '')) returning id::text",
        &[agent, connector, by, parent, reason],
    )
    .await
}

/// 사람 줄 하나 — 항목은 쉼표로 이은 글.
async fn allow(
    pool: &PgPool,
    agent: &str,
    person: &str,
    secrets: &str,
    apis: &str,
    mcp: &str,
) -> String {
    one(
        pool,
        "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids, api_connector_ids, mcp_servers) \
         values ($1::uuid, 'person', $2::uuid, 2, string_to_array($3, ',')::uuid[], string_to_array($4, ',')::uuid[], \
                 string_to_array($5, ',')) returning id::text",
        &[agent, person, secrets, apis, mcp],
    )
    .await
}

/// `비밀;연결;MCP`.
async fn items(pool: &PgPool, id: &str) -> String {
    one(
        pool,
        "select concat_ws(';', array_to_string(secret_ids, ','), array_to_string(api_connector_ids, ','), array_to_string(mcp_servers, ',')) \
           from agent_use_grant where id = $1::uuid",
        &[id],
    )
    .await
}

/// 살아 있으면 `live`, 거뒀으면 거둔 사람(없으면 `-`).
async fn state(pool: &PgPool, id: &str) -> String {
    one(
        pool,
        "select case when revoked_at is null then 'live' else coalesce(revoked_by::text, '-') end \
           from agent_use_grant where id = $1::uuid",
        &[id],
    )
    .await
}

struct World {
    pool: PgPool,
    base: String,
    /// 소유자 역할 — 모든 라우트를 부른다.
    alice: String,
    bob: String,
}

impl World {
    async fn new() -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        let alice = human(&pool, "ug_alice", "owner").await;
        let bob = human(&pool, "ug_bob", "member").await;
        run(
            &pool,
            "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
            &[&hash_token("ug-alice-sess"), &alice],
        )
        .await;
        let auth = || AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        };
        let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
        let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
        let store = LocalStorage::new(std::env::temp_dir()).unwrap();
        let st = AppState {
            pool: pool.clone(),
            write: Some(pool.clone()),
            trust: trust.clone(),
            cors: cors.clone(),
            metrics_token: MetricsToken::from_env_value(None),
        };
        let app = router(st, MOVED)
            .merge(
                agent_create::routes(
                    agent_create::AgentCreateState {
                        pool: pool.clone(),
                        write: Some(pool.clone()),
                        patch_write: Some(pool.clone()),
                        patch_rename: false,
                        patch_disable: false,
                        patch_codex_sandbox: false,
                        trust: trust.clone(),
                    },
                    auth(),
                    cors.clone(),
                )
                .router,
            )
            .merge(
                agent_delete::routes(
                    agent_delete::AgentDeleteState {
                        write: pool.clone(),
                        storage: store.clone(),
                        trust: trust.clone(),
                    },
                    auth(),
                    cors.clone(),
                )
                .router,
            )
            .merge(
                secrets_read::routes(
                    secrets_read::SecretsReadState {
                        read: pool.clone(),
                        write: pool.clone(),
                        trust: trust.clone(),
                    },
                    auth(),
                    cors.clone(),
                )
                .router,
            )
            .merge(
                connectors_write::routes(
                    connectors_write::ConnectorsWriteState {
                        write: pool.clone(),
                        trust: trust.clone(),
                    },
                    auth(),
                    cors.clone(),
                )
                .router,
            )
            .merge(
                account_grant_revoke::routes(
                    account_grant_revoke::AccountGrantRevokeState {
                        write: pool.clone(),
                        trust: trust.clone(),
                        clear_expired: false,
                        by_id: true,
                    },
                    auth(),
                    cors.clone(),
                )
                .router,
            )
            .merge(grant_decide::routes(pool.clone(), auth(), cors.clone()).router)
            .merge(
                channel_delete::routes(
                    channel_delete::DeleteState {
                        read: pool.clone(),
                        write: pool.clone(),
                        trust: harkroom_server::trust_proxy::TrustProxy::None,
                        storage: store,
                    },
                    auth(),
                    cors,
                )
                .router,
            );
        let base = format!("http://{}", common::serve(app).await);
        Some(World {
            pool,
            base,
            alice,
            bob,
        })
    }

    async fn call(&self, m: Method, path: &str, body: &str) -> (StatusCode, String) {
        let mut h = vec![("authorization", "Bearer ug-alice-sess")];
        if !body.is_empty() {
            h.push(("content-type", "application/json"));
        }
        let (s, _, b) = common::send(&self.base, m, path, &h, body).await;
        (s, b)
    }

    async fn delete(&self, path: &str) {
        let (s, b) = self.call(Method::DELETE, path, "").await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{path}: {b}");
    }
}

#[tokio::test]
async fn deleting_accounts_revokes_their_rows() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bot = agent(p, "ug_bot", a).await;
    let bot2 = agent(p, "ug_bot2", a).await;
    let carol = human(p, "ug_carol", "member").await;

    // 에이전트 지우기 — 그 에이전트의 줄 전부, 다른 에이전트의 줄은 그대로.
    let gone = [
        allow(p, &bot, a, "", "", "").await,
        allow(p, &bot, b, "", "", "").await,
    ];
    let kept = allow(p, &bot2, a, "", "", "").await;
    w.delete(&format!("/accounts/agents/{bot}")).await;
    for id in &gone {
        assert_eq!(state(p, id).await, a);
    }
    assert_eq!(state(p, &kept).await, "live");

    // 사람 지우기 — 그 사람이 대상인 줄은 거두고, 그 사람의 비밀·연결은 남의 줄에서도 빠진다.
    let (sb, sa) = (secret(p, "ug-bob", b).await, secret(p, "ug-alice", a).await);
    let (cb, ca) = (
        connector(p, "ug-bob", b).await,
        connector(p, "ug-alice", a).await,
    );
    let of_bob = allow(p, &bot2, b, "", "", "").await;
    let of_carol = allow(
        p,
        &bot2,
        &carol,
        &format!("{sb},{sa}"),
        &format!("{ca},{cb}"),
        "example",
    )
    .await;
    // 소유한 에이전트가 있으면 지워지지 않고 아무것도 거두지 않는다.
    let owned = agent(p, "ug_owned", b).await;
    assert!(matches!(
        delete_human_account(p, b).await.unwrap(),
        Outcome::OwnsAgents(_)
    ));
    assert_eq!(state(p, &of_bob).await, "live");
    w.delete(&format!("/accounts/agents/{owned}")).await;
    assert!(matches!(
        delete_human_account(p, b).await.unwrap(),
        Outcome::Deleted { .. }
    ));
    assert_eq!(state(p, &of_bob).await, b);
    assert_eq!(state(p, &of_carol).await, "live");
    assert_eq!(items(p, &of_carol).await, format!("{sa};{ca};example"));
}

#[tokio::test]
async fn changing_the_owner_revokes_rows_only_when_it_changes() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bot = agent(p, "ug_bot", a).await;
    let bot2 = agent(p, "ug_bot2", a).await;
    let row = allow(p, &bot, b, "", "", "").await;
    let other = allow(p, &bot2, b, "", "", "").await;
    let path = format!("/accounts/agents/{bot}");
    for body in [
        json!({ "ownerAccountId": a }),
        json!({ "instructions": "hello" }),
    ] {
        let (s, t) = w.call(Method::PATCH, &path, &body.to_string()).await;
        assert_eq!(s, StatusCode::OK, "{t}");
        assert_eq!(state(p, &row).await, "live");
    }
    let body = json!({ "ownerAccountId": b }).to_string();
    let (s, t) = w.call(Method::PATCH, &path, &body).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(state(p, &row).await, a);
    assert_eq!(state(p, &other).await, "live");
    // 소유자를 비우는 것도 바뀐 것이다.
    let (s, t) = w
        .call(
            Method::PATCH,
            &format!("/accounts/agents/{bot2}"),
            r#"{"ownerAccountId":null}"#,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(state(p, &other).await, a);
}

#[tokio::test]
async fn removing_mcp_servers_drops_their_names() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bot = agent(p, "ug_bot", a).await;
    let bot2 = agent(p, "ug_bot2", a).await;
    for n in ["ug-one", "ug-two", "ug-three"] {
        run(
            p,
            "insert into mcp_server(name, credential_kind) values ($1, 'community')",
            &[n],
        )
        .await;
        for x in [&bot, &bot2] {
            run(
                p,
                "insert into agent_mcp_server(agent_id, name) values ($1::uuid, $2)",
                &[x, n],
            )
            .await;
        }
    }
    let row = allow(p, &bot, b, "", "", "ug-one,ug-two,ug-three").await;
    let row2 = allow(p, &bot2, b, "", "", "ug-one,ug-two,ug-three").await;
    // 목록 덮어쓰기로 빠진 이름은 그 에이전트의 줄에서만 빠진다.
    let (s, t) = w
        .call(
            Method::PATCH,
            &format!("/accounts/agents/{bot}"),
            r#"{"mcpServers":["ug-two","ug-three"]}"#,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(items(p, &row).await, ";;ug-two,ug-three");
    assert_eq!(items(p, &row2).await, ";;ug-one,ug-two,ug-three");
    // 레지스트리에서 지우면 모든 줄에서 빠진다.
    w.delete("/mcp-servers/ug-two").await;
    assert_eq!(items(p, &row).await, ";;ug-three");
    assert_eq!(items(p, &row2).await, ";;ug-one,ug-three");
    assert_eq!(state(p, &row).await, "live");
}

#[tokio::test]
async fn removing_secret_grants_drops_the_secret() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bot = agent(p, "ug_bot", a).await;
    let bot2 = agent(p, "ug_bot2", a).await;
    let ch = channel(p, "ug-one", a).await;
    let ch2 = channel(p, "ug-two", a).await;
    let (s1, s2) = (secret(p, "ug-s1", a).await, secret(p, "ug-s2", a).await);
    let both = format!("{s1},{s2}");
    let g_any = secret_grant(p, &s1, &bot, "", a).await;
    secret_grant(p, &s1, &bot, &ch, a).await;
    secret_grant(p, &s2, &bot, &ch, a).await;
    secret_grant(p, &s2, &bot, &ch2, a).await;
    secret_grant(p, &s1, &bot2, "", a).await;
    let row = allow(p, &bot, b, &both, "", "").await;
    let row2 = allow(p, &bot2, b, &both, "", "").await;

    // 다른 부여(채널 것)가 남아 있으면 그대로.
    w.delete(&format!("/secrets/{s1}/grants/{g_any}")).await;
    assert_eq!(items(p, &row).await, format!("{both};;"));
    // 다른 비밀의 부여 id 로는 아무것도 안 바뀐다.
    let g2 = secret_grant(p, &s2, &bot2, "", a).await;
    let (s, _) = w
        .call(Method::DELETE, &format!("/secrets/{s1}/grants/{g2}"), "")
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(items(p, &row2).await, format!("{both};;"));
    // 채널을 지우면 그 채널에만 부여가 있던 비밀이 빠진다.
    w.delete(&format!("/channels/{ch}")).await;
    assert_eq!(items(p, &row).await, format!("{s2};;"));
    assert_eq!(items(p, &row2).await, format!("{both};;"));
    // 마지막 부여를 거두면 빠진다.
    w.delete(&format!("/secrets/{s2}/grants/{g2}")).await;
    assert_eq!(items(p, &row2).await, format!("{s1};;"));
    assert_eq!(items(p, &row).await, format!("{s2};;"));
    // 비밀을 지우면 모든 줄에서 빠진다.
    w.delete(&format!("/secrets/{s2}")).await;
    assert_eq!(items(p, &row).await, ";;");
    assert_eq!(items(p, &row2).await, format!("{s1};;"));
}

#[tokio::test]
async fn removing_an_entered_key_drops_its_secret() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bot = agent(p, "ug_bot", a).await;
    let (key, other) = (secret(p, "ug-key", a).await, secret(p, "ug-other", a).await);
    run(
        p,
        "update secret set exec_entered = true where id = $1::uuid",
        &[&key],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_name, secret_id) values ('ug-link', 'https://example.invalid', 'ug-key', $1::uuid) returning id::text",
        &[&key],
    )
    .await;
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) values ('ug-line', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    let row = allow(p, &bot, b, &format!("{key},{other}"), "", "").await;
    exec_key_remove::enable();
    let mut tx = p.begin().await.unwrap();
    assert!(
        exec_key_remove::drop_if_orphan(&mut tx, a, &line)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert_eq!(items(p, &row).await, format!("{other};;"));
}

#[tokio::test]
async fn removing_api_grants_drops_the_connector() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let bots = [
        agent(p, "ug_bot", a).await,
        agent(p, "ug_bot2", a).await,
        agent(p, "ug_bot3", a).await,
        agent(p, "ug_bot4", a).await,
    ];
    let (c1, c2) = (
        connector(p, "ug-c1", a).await,
        connector(p, "ug-c2", a).await,
    );
    let both = format!("{c1},{c2}");
    let mut rows = vec![];
    for x in &bots {
        rows.push(allow(p, x, b, "", &both, "").await);
    }
    let all = |want: [String; 4]| {
        let (p, rows) = (p.clone(), rows.clone());
        async move {
            for (r, want) in rows.iter().zip(want) {
                assert_eq!(items(&p, r).await, format!(";{want};"));
            }
        }
    };
    // bot → bot2(다시 줌), bot → bot3(대기), bot4 는 따로 받았다.
    let root = api_grant(p, &bots[0], &c1, a, "", "").await;
    let child = api_grant(p, &bots[1], &c1, &bots[0], &root, "").await;
    let pending = api_grant(p, &bots[2], &c1, &bots[0], &root, "pending_approval").await;
    api_grant(p, &bots[3], &c1, a, "", "").await;

    // 대기 줄 거절.
    let (s, t) = w
        .call(Method::POST, &format!("/grants/{pending}/decline"), "")
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{t}");
    all([both.clone(), both.clone(), c2.clone(), both.clone()]).await;

    // MCP `grant.revoke` — 다시 준 쪽만 거둔다.
    let who = |id: &str| Account {
        id: id.into(),
        handle: "ug_bot".into(),
        display_name: "ug_bot".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let args = json!({ "grantId": child });
    let r = grant_writes::answer(p, Some(p), &who(&bots[3]), "grant.revoke", &args).await;
    assert!(r.flatten().unwrap().contains("not_found"));
    all([both.clone(), both.clone(), c2.clone(), both.clone()]).await;
    let r = grant_writes::answer(p, Some(p), &who(&bots[0]), "grant.revoke", &args).await;
    assert!(r.flatten().unwrap().contains("revoked"));
    all([both.clone(), c2.clone(), c2.clone(), both.clone()]).await;

    // 소유자 REST — 아래로 준 줄의 에이전트까지 빠지고, 따로 받은 에이전트는 그대로.
    run(
        p,
        "update agent_use_grant set api_connector_ids = array[$1::uuid, $2::uuid] where id = $3::uuid",
        &[&c1, &c2, &rows[1]],
    )
    .await;
    api_grant(p, &bots[1], &c1, &bots[0], &root, "").await;
    w.delete(&format!(
        "/accounts/{}/grants/api.call?scope=connector:{c1}",
        bots[0]
    ))
    .await;
    all([c2.clone(), c2.clone(), c2.clone(), both.clone()]).await;

    // 줄 id 로 거둬도 같다 — 항목이 빠지고, 다시 거두면 404.
    let again = api_grant(p, &bots[0], &c1, a, "", "").await;
    run(
        p,
        "update agent_use_grant set api_connector_ids = array[$1::uuid, $2::uuid] where id = $3::uuid",
        &[&c1, &c2, &rows[0]],
    )
    .await;
    let by_id = format!("/accounts/{}/grants/by-id/{again}", bots[0]);
    w.delete(&by_id).await;
    all([c2.clone(), c2.clone(), c2.clone(), both.clone()]).await;
    let (s, t) = w.call(Method::DELETE, &by_id, "").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{t}");

    // 연결 지우기 — 모든 줄에서.
    w.delete(&format!("/connectors/{c2}")).await;
    all([String::new(), String::new(), String::new(), c1.clone()]).await;
}

/// 쓰기 역할로 — 권한 표만큼으로 되고, 권한이 없을 때는 고칠 줄이 있는 일만 오류다.
#[tokio::test]
async fn runs_with_the_listed_privileges() {
    let Some(w) = World::new().await else { return };
    let (p, a, b) = (&w.pool, w.alice.as_str(), w.bob.as_str());
    let url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").expect("write role");
    let rw = PgPool::connect(&url).await.unwrap();
    let need = use_grant_revoke::USE_GRANT_REVOKE_PRIVILEGES;
    let missing = harkroom_server::write::missing_in(&rw, need, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let bot = agent(p, "ug_bot", a).await;
    let bot2 = agent(p, "ug_bot2", a).await;
    let bare = agent(p, "ug_bare", a).await;
    let s1 = secret(p, "ug-s1", a).await;
    let c1 = connector(p, "ug-c1", a).await;
    let row = allow(p, &bot, b, &s1, &c1, "ug-one").await;
    let row2 = allow(p, &bot2, b, &s1, "", "").await;
    let mut conn = rw.acquire().await.unwrap();
    use_grant_revoke::drop_secret(&mut conn, &s1).await.unwrap();
    use_grant_revoke::drop_connector(&mut conn, &c1)
        .await
        .unwrap();
    use_grant_revoke::drop_mcp_server(&mut conn, "ug-one")
        .await
        .unwrap();
    assert_eq!(items(p, &row).await, ";;");
    use_grant_revoke::revoke_agent(&mut conn, &bot, Some(a))
        .await
        .unwrap();
    assert_eq!(state(p, &row).await, a);

    // 권한이 빠진 역할.
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    let sql = format!("revoke all on agent_use_grant from \"{role}\"");
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(p)
        .await
        .unwrap();
    use_grant_revoke::revoke_agent(&mut conn, &bare, Some(a))
        .await
        .unwrap();
    assert!(
        use_grant_revoke::revoke_agent(&mut conn, &bot2, Some(a))
            .await
            .is_err()
    );
    assert_eq!(state(p, &row2).await, "live");
}

/// 묶음으로 받은 단계가 없어지는 두 길(사람 빼기·묶음 지우기)은 카드를 정하는 쪽의 잠금이 끝나기를 기다린다.
#[tokio::test]
async fn taking_people_out_of_a_group_waits_for_a_decision() {
    let Some(w) = World::new().await else { return };
    let p = &w.pool;
    let group = one(
        p,
        "insert into handle_group(handle, display_name) values ('ug-crew', 'c') returning id::text",
        &[],
    )
    .await;
    run(
        p,
        "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid)",
        &[&group, &w.bob],
    )
    .await;
    const LEFT: &str = "select count(*)::text from handle_group_member where group_id = $1::uuid";
    let members = format!("/handle-groups/{group}/members");
    let whole = format!("/handle-groups/{group}");
    let body = json!({ "accountIds": [w.bob] }).to_string();
    for (path, body, want) in [
        (&members, body.as_str(), StatusCode::OK),
        (&whole, "", StatusCode::NO_CONTENT),
    ] {
        run(
            p,
            "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid) on conflict do nothing",
            &[&group, &w.bob],
        )
        .await;
        let mut deciding = p.begin().await.unwrap();
        decide_stage::lock_shared(&mut deciding).await.unwrap();
        let ((status, text), left) = tokio::join!(w.call(Method::DELETE, path, body), async {
            common::someone_waits(p).await;
            let left = one(p, LEFT, &[&group]).await;
            deciding.commit().await.unwrap();
            left
        });
        assert_eq!(left, "1", "{path} did not wait");
        assert_eq!(status, want, "{path}: {text}");
        assert_eq!(one(p, LEFT, &[&group]).await, "0", "{path}");
    }
}
