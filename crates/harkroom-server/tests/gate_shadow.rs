//! 문지기 그림자(MO2a) — 「허용 표로 판정했다면」 갈리는 쌍을 실제 스키마에서 읽는다(`gate_shadow::judge_*`).
//! 기기 a 는 배정, b 는 허용만, c 는 아무것도 아님, d 는 허용됐지만 회수됨, e 는 남의 기기(허용됨).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::gate_shadow::{
    ACK_ON_SQL, BOUND_OFF_ASSIGNMENT_SQL, EXTRA_AGENTS_SQL, EXTRA_DEVICES_SQL,
    GATE_SHADOW_PRIVILEGES, PAIR_SQL, PENDING_ON_SQL, judge_pair, judge_resync, judge_wakes,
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
        "insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason) \
         values ('human_post', $1::uuid, $2::uuid, $3::uuid, $4::uuid, 'mention') returning id::text",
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

/// MO2b 켬 — 재전송이 더 보낼 에이전트·깨움 후보·ack 가 「배정 ∪ 허용 표에 유효」로 고르는지 실제 스키마에서 본다.
#[tokio::test]
async fn gate_on_sqls_pick_assigned_plus_effective_allowed_devices() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "gateon").await;
    // 재전송: 배정 기기(a)에는 더 보낼 것이 없고(이미 배정으로 감), 허용만 된 기기(b·e)에는 이 에이전트를 더 보낸다.
    let extra = |op: String| {
        let pool = pool.clone();
        let agent = w.agent.clone();
        async move {
            sqlx::query_scalar::<_, String>(EXTRA_AGENTS_SQL)
                .bind(&op)
                .fetch_all(&pool)
                .await
                .unwrap()
                .contains(&agent)
        }
    };
    assert!(!extra(w.a.clone()).await);
    assert!(extra(w.b.clone()).await);
    assert!(!extra(w.c.clone()).await);
    assert!(!extra(w.d.clone()).await, "회수된 기기는 받지 않는다");
    assert!(extra(w.e.clone()).await);

    let msg = id(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[&w.channel, &w.agent],
    )
    .await;
    let wake = id(
        &pool,
        "insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason) \
         values ('human_post', $1::uuid, $2::uuid, $3::uuid, $4::uuid, 'mention') returning id::text",
        &[&w.agent, &msg, &w.channel, &w.root],
    )
    .await;
    let all = vec![
        w.a.clone(),
        w.b.clone(),
        w.c.clone(),
        w.d.clone(),
        w.e.clone(),
    ];
    type Row = (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(PENDING_ON_SQL)
        .bind(&all)
        .fetch_all(&pool)
        .await
        .unwrap();
    let mut got: Vec<String> = rows
        .into_iter()
        .filter(|r| r.0 == wake)
        .map(|r| r.7)
        .collect();
    got.sort();
    let mut want = vec![w.a.clone(), w.b.clone(), w.e.clone()];
    want.sort();
    assert_eq!(got, want);

    // ack: 허용 밖 기기(c)는 못 닫고, 허용된 기기(b)는 닫는다.
    let ack = |op: String| {
        let pool = pool.clone();
        let wake = wake.clone();
        async move {
            sqlx::query(ACK_ON_SQL)
                .bind(&wake)
                .bind(&op)
                .execute(&pool)
                .await
                .unwrap()
                .rows_affected()
        }
    };
    assert_eq!(ack(w.c.clone()).await, 0);
    assert_eq!(ack(w.d.clone()).await, 0);
    assert_eq!(ack(w.b.clone()).await, 1);
    assert_eq!(ack(w.a.clone()).await, 0, "이미 닫혔다");

    // 부여 세기는 읽기만 하고 돈다.
    let n: i64 = sqlx::query_scalar(BOUND_OFF_ASSIGNMENT_SQL)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(n >= 0);
}

#[tokio::test]
async fn extra_devices_follow_the_allow_table_and_vanish_without_an_assignment() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "mo5").await;
    let extras = || {
        let (pool, agent) = (pool.clone(), w.agent.clone());
        async move {
            let mut v: Vec<String> = sqlx::query_scalar(EXTRA_DEVICES_SQL)
                .bind(&agent)
                .fetch_all(&pool)
                .await
                .unwrap();
            v.sort();
            v
        }
    };
    // 배정(a)은 빼고, 허용 표에 유효한 b·e 만. 아무것도 아닌 c·회수된 d 는 없다.
    let mut want = vec![w.b.clone(), w.e.clone()];
    want.sort();
    assert_eq!(extras().await, want);
    // 개인 자격증명이면 남의 기기(e)는 빠진다.
    personal(&pool, &w.agent).await;
    assert_eq!(extras().await, vec![w.b.clone()]);

    // MO5(security m1): 배정을 모두 풀면 허용 줄이 남아도 어디서도 유효하지 않다.
    run(
        &pool,
        "delete from agent_assignment where agent_id = $1::uuid",
        &[&w.agent],
    )
    .await;
    assert!(extras().await.is_empty());
    let (live, assigned, allowed): (bool, bool, bool) = sqlx::query_as(PAIR_SQL)
        .bind(&w.agent)
        .bind(&w.b)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(live && !assigned && !allowed);
    let n: Vec<String> = sqlx::query_scalar(EXTRA_AGENTS_SQL)
        .bind(&w.b)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!n.contains(&w.agent));
}

/// 정의의 `linePools` — 에이전트 주인 = 기기 주인 = 줄 주인 = 줄을 넣은 사람이고, 그 기기에 있는 풀만.
#[tokio::test]
async fn line_pools_name_only_the_device_owners_own_pools_on_that_device() {
    use harkroom_server::core::device_allow::line_pools_with;
    let Some(pool) = db().await else { return };
    let w = world(&pool, "lp").await;
    let pools = |op: String| {
        let (pool, agent) = (pool.clone(), w.agent.clone());
        async move { line_pools_with(&pool, &agent, &op).await.unwrap() }
    };
    const OWNER: &str = "select owner_account_id::text from operator where id = $1::uuid";
    let owner = id(&pool, OWNER, &[&w.a]).await;
    let other = id(&pool, OWNER, &[&w.e]).await;
    assert!(pools(w.b.clone()).await.is_empty(), "줄이 없다");
    // 기기 a 에서 처음 보고된 풀이 b 에도 있다(있음 표).
    let line = id(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('lp-team', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'team', $2::uuid) returning id::text",
        &[&w.a, &owner],
    )
    .await;
    run(
        &pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 2)",
        &[&line, &w.b],
    )
    .await;
    run(
        &pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[&w.agent],
    )
    .await;
    run(
        &pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, true, 0, 1, $3::uuid)",
        &[&w.agent, &line, &owner],
    )
    .await;
    let want = vec![("claude-code".to_string(), "team".to_string())];
    assert_eq!(pools(w.a.clone()).await, want);
    assert_eq!(pools(w.b.clone()).await, want);
    assert!(pools(w.c.clone()).await.is_empty(), "그 풀이 없는 기기");
    assert!(pools(w.d.clone()).await.is_empty(), "회수된 기기");
    assert!(pools(w.e.clone()).await.is_empty(), "남의 기기");
    // 다른 사람이 넣은 줄이면 동의가 아니다.
    run(
        &pool,
        "update agent_exec_credential set added_by = $2::uuid where agent_id = $1::uuid",
        &[&w.agent, &other],
    )
    .await;
    assert!(pools(w.b.clone()).await.is_empty());
}
