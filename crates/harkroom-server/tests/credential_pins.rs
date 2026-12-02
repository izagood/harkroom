//! CR7 — 자격 줄 하나가 어느 스레드·에이전트에 고정됐나(`thread_credential::PINS_SQL`)를 실제 스키마에서 본다.
//! 보는 사람이 볼 수 없는 채널(남의 비공개 채널)의 고정은 싣지 않는다. 지워진 뿌리 글도 뺀다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::thread_credential::PINS_SQL;
use serde_json::Value;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn root(pool: &PgPool, channel: &str, author: &str) -> String {
    one(
        pool,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[channel, author],
    )
    .await
}

async fn pin(pool: &PgPool, root: &str, agent: &str, credential: &str) {
    one(
        pool,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id) \
         values ($1::uuid, $2::uuid, $3::uuid) returning thread_root_id::text",
        &[root, agent, credential],
    )
    .await;
}

async fn pins(pool: &PgPool, credential: &str, viewer: &str) -> Vec<Value> {
    let text: String = sqlx::query_scalar(PINS_SQL)
        .bind(credential)
        .bind(viewer)
        .fetch_one(pool)
        .await
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn credential_pins_list_only_visible_channels() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();

    let owner = human(&pool, "cp-owner").await;
    let outsider = human(&pool, "cp-outsider").await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('cp-bot', 'cp-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    let public = one(
        &pool,
        "insert into channel(name, kind) values ('cp-public', 'standard') returning id::text",
        &[],
    )
    .await;
    let private = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('cp-private', 'standard', 'private') returning id::text",
        &[],
    )
    .await;
    one(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[&private, &owner],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'cp', 'cp-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let cred = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('cp-pool', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'cp') returning id::text",
        &[&op],
    )
    .await;

    let r_pub = root(&pool, &public, &owner).await;
    let r_priv = root(&pool, &private, &owner).await;
    let r_gone = root(&pool, &public, &owner).await;
    pin(&pool, &r_pub, &bot, &cred).await;
    pin(&pool, &r_priv, &bot, &cred).await;
    pin(&pool, &r_gone, &bot, &cred).await;
    one(
        &pool,
        "update message set deleted_at = now() where id = $1::uuid returning id::text",
        &[&r_gone],
    )
    .await;

    // 멤버는 공개·비공개 둘 다 본다(지운 뿌리 글은 빠진다).
    let mine = pins(&pool, &cred, &owner).await;
    let mut roots: Vec<&str> = mine
        .iter()
        .map(|p| p["threadRootId"].as_str().unwrap())
        .collect();
    roots.sort();
    let mut want = vec![r_pub.as_str(), r_priv.as_str()];
    want.sort();
    assert_eq!(roots, want);
    let first = &mine[0];
    assert_eq!(first["agentId"], bot.as_str());
    assert_eq!(first["agentHandle"], "cp-bot");
    assert_eq!(first["setByKind"], "turn");
    assert!(first["channelId"].is_string() && first["setAt"].is_string());

    // 비공개 채널 멤버가 아니면 그 고정은 없다.
    let theirs = pins(&pool, &cred, &outsider).await;
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0]["threadRootId"], r_pub.as_str());
    assert_eq!(theirs[0]["channelId"], public.as_str());

    // 고정이 없는 줄은 빈 목록이다.
    let none = pins(&pool, &op, &owner).await;
    assert!(none.is_empty());
}
