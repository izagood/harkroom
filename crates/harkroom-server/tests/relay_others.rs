//! 중계로만 보낼 임대를 가르는 읽기(`core::relay_others`) — 임대에 적힌 시킨 사람과 지금 소유자로. DB 가 없으면 건너뛴다.
use harkroom_server::core::relay_others::{Gate, gate};
use serde_json::json;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[Option<&str>]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn the_lease_says_whose_work_it_is() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let p = &pool;
    let human = async |h: &str| {
        one(
            p,
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ($1, $1, 'human', $1, 'member', false) returning id::text",
            &[Some(h)],
        )
        .await
    };
    let owner = human("ro-owner").await;
    let other = human("ro-other").await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('ro-bot', 'ro-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    one(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[Some(&bot), Some(&owner)],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('ro', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'ro', 'ro-hash', now()) returning id::text",
        &[Some(&owner)],
    )
    .await;
    let lease = async |who: Option<&str>| {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[Some(&ch), Some(&owner)],
        )
        .await;
        one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, expires_at) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, $5::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[Some(&bot), Some(&op), Some(&root), Some(&ch), who],
        )
        .await
    };
    let (mine, theirs, unknown) = (
        lease(Some(&owner)).await,
        lease(Some(&other)).await,
        lease(None).await,
    );
    let ready = json!({"relayReady": true});
    let ask = async |l: &str, b: &serde_json::Value| gate(p, &bot, &op, l, b).await.unwrap();
    assert_eq!(ask(&mine, &ready).await, Gate::Plain);
    assert_eq!(ask(&mine, &json!({})).await, Gate::Plain);
    assert_eq!(ask(&theirs, &ready).await, Gate::Ask(Some(other.clone())));
    assert_eq!(ask(&unknown, &ready).await, Gate::Ask(None));
    for l in [&theirs, &unknown] {
        for b in [
            json!({}),
            json!({"relayReady": "true"}),
            json!({"relayReady": 1}),
        ] {
            assert_eq!(ask(l, &b).await, Gate::Refuse, "{b}");
        }
    }
    // 다른 에이전트·오퍼레이터의 임대는 여기서 가르지 않는다(뒤에서 lease_invalid).
    assert_eq!(
        gate(p, &other, &op, &theirs, &ready).await.unwrap(),
        Gate::Plain
    );
}
