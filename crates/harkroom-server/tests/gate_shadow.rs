//! 문지기 그림자(MO2a) — 「허용 표로 판정했다면」 갈리는 쌍을 실제 스키마에서 읽는다(`gate_shadow::judge_*`).
//! 기기 a 는 배정, b 는 허용만, c 는 아무것도 아님, d 는 허용됐지만 회수됨, e 는 남의 기기(허용됨).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::gate_shadow::{
    GATE_SHADOW_PRIVILEGES, judge_pair, judge_resync, judge_wakes,
};
use sqlx::PgPool;

async fn db() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, GATE_SHADOW_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    Some(pool)
}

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

struct World {
    agent: String,
    channel: String,
    root: String,
    a: String,
    b: String,
    c: String,
    d: String,
    e: String,
}

async fn world(pool: &PgPool, tag: &str) -> World {
    const ACCOUNT: &str = "insert into account (kind, handle, display_name, login_id) \
         values ($1, $2, $2, case when $1 = 'human' then $2 end) returning id::text";
    const OPERATOR: &str = "insert into operator (owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, $2, $2, now()) returning id::text";
    const ALLOW: &str =
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)";
    let owner = id(pool, ACCOUNT, &["human", &format!("gs_h_{tag}")]).await;
    let other = id(pool, ACCOUNT, &["human", &format!("gs_x_{tag}")]).await;
    let agent = id(pool, ACCOUNT, &["agent", &format!("gs_a_{tag}")]).await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&agent, &owner],
    )
    .await;
    let channel = id(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
        &[&format!("gs-{tag}"), &owner],
    )
    .await;
    let root = id(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&channel, &owner],
    )
    .await;
    let op = |n: &str| format!("gs-op-{n}-{tag}");
    let a = id(pool, OPERATOR, &[&owner, &op("a")]).await;
    let b = id(pool, OPERATOR, &[&owner, &op("b")]).await;
    let c = id(pool, OPERATOR, &[&owner, &op("c")]).await;
    let d = id(pool, OPERATOR, &[&owner, &op("d")]).await;
    let e = id(pool, OPERATOR, &[&other, &op("e")]).await;
    run(
        pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent, &a, &owner],
    )
    .await;
    for o in [&a, &b, &d, &e] {
        run(pool, ALLOW, &[&agent, o]).await;
    }
    run(
        pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&d],
    )
    .await;
    World {
        agent,
        channel,
        root,
        a,
        b,
        c,
        d,
        e,
    }
}

async fn personal(pool: &PgPool, agent: &str) {
    run(
        pool,
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
        &[agent],
    )
    .await;
}

#[tokio::test]
async fn auth_and_relay_would_admit_only_an_effective_allowed_device() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "pair").await;
    let v = |op: String| {
        let (pool, agent) = (pool.clone(), w.agent.clone());
        async move { judge_pair(&pool, &agent, &op).await.unwrap() }
    };
    // 배정 기기는 두 표가 같다.
    assert_eq!(v(w.a.clone()).await, None);
    // 허용만 된 기기 — 지금은 거절, 허용 표면 받는다.
    assert_eq!(v(w.b.clone()).await, Some("would_allow"));
    // 아무것도 아닌 기기·회수된 기기는 둘 다 거절.
    assert_eq!(v(w.c.clone()).await, None);
    assert_eq!(v(w.d.clone()).await, None);
    // 남의 기기 — 키 자격 에이전트면 허용 표가 받는다.
    assert_eq!(v(w.e.clone()).await, Some("would_allow"));
    // 개인 자격증명 에이전트는 소유자 기기만 유효하다.
    personal(&pool, &w.agent).await;
    assert_eq!(v(w.e.clone()).await, None);
    assert_eq!(v(w.b.clone()).await, Some("would_allow"));
    // 없는 에이전트는 적지 않는다.
    let ghost = "00000000-0000-4000-8000-000000000001";
    assert_eq!(judge_pair(&pool, ghost, &w.b).await.unwrap(), None);
}

#[tokio::test]
async fn resync_would_send_to_allowed_devices_and_withhold_unallowed_ones() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "resync").await;
    let mine = |rows: Vec<(String, String)>| {
        rows.into_iter()
            .filter(|(a, _)| *a == w.agent)
            .map(|(_, v)| v)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        mine(judge_resync(&pool, &w.a).await.unwrap()),
        Vec::<String>::new()
    );
    assert_eq!(
        mine(judge_resync(&pool, &w.b).await.unwrap()),
        vec!["would_allow"]
    );
    assert!(mine(judge_resync(&pool, &w.c).await.unwrap()).is_empty());
    assert!(mine(judge_resync(&pool, &w.d).await.unwrap()).is_empty());
    // 멈춰 둔 에이전트는 지금처럼 어느 쪽에도 안 보낸다.
    run(
        &pool,
        "update agent_config set stop_requested_at = now() where account_id = $1::uuid",
        &[&w.agent],
    )
    .await;
    assert!(mine(judge_resync(&pool, &w.b).await.unwrap()).is_empty());
    run(
        &pool,
        "update agent_config set stop_requested_at = null where account_id = $1::uuid",
        &[&w.agent],
    )
    .await;
    // 맞추기가 늦어 배정 기기 줄이 허용 표에 없으면 — 허용 표였다면 안 보냈다.
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&w.agent, &w.a],
    )
    .await;
    assert_eq!(
        mine(judge_resync(&pool, &w.a).await.unwrap()),
        vec!["would_deny"]
    );
}

#[tokio::test]
async fn wakes_would_go_to_every_allowed_capable_device() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "wake").await;
    let msg = id(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[&w.channel, &w.agent],
    )
    .await;
    let wake = id(
        &pool,
        "insert into wake(account_id, message_id, channel_id, thread_root_id, reason) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 'mention') returning id::text",
        &[&w.agent, &msg, &w.channel, &w.root],
    )
    .await;
    let mine = |rows: Vec<(String, String, String, String)>| {
        let mut v: Vec<_> = rows
            .into_iter()
            .filter(|r| r.0 == wake)
            .map(|r| {
                assert_eq!(r.1, w.agent);
                (r.2, r.3)
            })
            .collect();
        v.sort();
        v
    };
    let all = vec![
        w.a.clone(),
        w.b.clone(),
        w.c.clone(),
        w.d.clone(),
        w.e.clone(),
    ];
    let mut want = vec![
        (w.b.clone(), "would_allow".to_owned()),
        (w.e.clone(), "would_allow".to_owned()),
    ];
    want.sort();
    assert_eq!(mine(judge_wakes(&pool, &all).await.unwrap()), want);
    // 받겠다고 밝히지 않은(붙어 있지 않은) 기기는 후보가 아니다.
    assert!(
        mine(
            judge_wakes(&pool, std::slice::from_ref(&w.a))
                .await
                .unwrap()
        )
        .is_empty()
    );
    assert!(judge_wakes(&pool, &[]).await.unwrap().is_empty());
    // 배정 기기 줄이 허용 표에 없으면 그 기기로는 안 보냈다.
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&w.agent, &w.a],
    )
    .await;
    assert_eq!(
        mine(
            judge_wakes(&pool, std::slice::from_ref(&w.a))
                .await
                .unwrap()
        ),
        vec![(w.a.clone(), "would_deny".to_owned())]
    );
    // 닫힌 깨움은 보지 않는다.
    run(
        &pool,
        "update wake set state = 'delivered' where id = $1::uuid",
        &[&wake],
    )
    .await;
    assert!(mine(judge_wakes(&pool, &all).await.unwrap()).is_empty());
}
