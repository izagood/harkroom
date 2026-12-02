//! 비밀 꺼내기 기기 판정(MO4) — 실제 스키마에서 `secret_device::read` 가 읽는 칸과, 기기를 골라 주는 부여 쓰기
//! (`GIVE_ON_DEVICE_SQL`)·허용 표 빼기의 부여 세우기(`device_allow::remove`)를 본다.
//! 기기: a 배정(소유자 것), b 허용만(소유자 것), c 허용만(남의 것), d 아무것도 아님(소유자 것), r 허용됐지만 회수(소유자 것).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::device_allow::remove;
use harkroom_server::core::secret_device::{
    Device, GIVE_ON_DEVICE_SQL, SECRET_DEVICE_PRIVILEGES, allows, read,
};
use sqlx::PgPool;

async fn db() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, SECRET_DEVICE_PRIVILEGES, &[])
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
    owner: String,
    agent: String,
    secret: String,
    a: String,
    b: String,
    c: String,
    d: String,
    r: String,
}

async fn world(pool: &PgPool, tag: &str) -> World {
    const ACCOUNT: &str = "insert into account (kind, handle, display_name, login_id) \
         values ($1, $2, $2, case when $1 = 'human' then $2 end) returning id::text";
    const OPERATOR: &str = "insert into operator (owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, $2, $2, now()) returning id::text";
    const ALLOW: &str =
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)";
    let owner = id(pool, ACCOUNT, &["human", &format!("sd_h_{tag}")]).await;
    let other = id(pool, ACCOUNT, &["human", &format!("sd_x_{tag}")]).await;
    let agent = id(pool, ACCOUNT, &["agent", &format!("sd_a_{tag}")]).await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&agent, &owner],
    )
    .await;
    let secret = id(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[&format!("SD_{tag}"), &owner],
    )
    .await;
    let op = |n: &str| format!("sd-op-{n}-{tag}");
    let a = id(pool, OPERATOR, &[&owner, &op("a")]).await;
    let b = id(pool, OPERATOR, &[&owner, &op("b")]).await;
    let c = id(pool, OPERATOR, &[&other, &op("c")]).await;
    let d = id(pool, OPERATOR, &[&owner, &op("d")]).await;
    let r = id(pool, OPERATOR, &[&owner, &op("r")]).await;
    run(
        pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent, &a, &owner],
    )
    .await;
    for o in [&a, &b, &c, &r] {
        run(pool, ALLOW, &[&agent, o]).await;
    }
    run(
        pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&r],
    )
    .await;
    World {
        owner,
        agent,
        secret,
        a,
        b,
        c,
        d,
        r,
    }
}

async fn dev(pool: &PgPool, w: &World, op: &str) -> Device {
    read(pool, &w.agent, op, &w.secret).await.unwrap()
}

#[tokio::test]
async fn reveal_device_rule_on_real_rows() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "read").await;
    // (기기, 묶인 부여면 열리나, 안 묶인 부여면 열리나)
    let cases = [
        (&w.a, true, true),
        (&w.b, true, true),
        // 남의 기기: 소유자가 콕 집어 묶었을 때만.
        (&w.c, true, false),
        (&w.d, false, false),
        (&w.r, false, false),
    ];
    for (op, bound, unbound) in cases {
        let d = dev(&pool, &w, op).await;
        assert_eq!(allows(true, false, d), bound, "bound {op} {d:?}");
        assert_eq!(allows(false, true, d), unbound, "unbound {op} {d:?}");
    }
    // 허용 표 맞추기가 늦어 배정 기기 줄이 없어도 배정 기기는 열린다.
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&w.agent, &w.a],
    )
    .await;
    let d = dev(&pool, &w, &w.a).await;
    assert!(allows(false, true, d) && allows(true, false, d), "{d:?}");
    // 없는 기기는 아무것도 열지 않는다.
    let ghost = "00000000-0000-4000-8000-000000000002";
    assert_eq!(dev(&pool, &w, ghost).await, Device::default());
    // 개인 자격증명 에이전트는 남의 기기에서 묶인 부여도 닫힌다.
    run(
        &pool,
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
        &[&w.agent],
    )
    .await;
    assert!(!allows(true, true, dev(&pool, &w, &w.c).await));
    assert!(allows(true, true, dev(&pool, &w, &w.b).await));
}

#[tokio::test]
async fn give_on_device_writes_only_for_a_device_that_can_run_the_agent() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "give").await;
    let give = |op: String| {
        let (pool, secret, agent, owner) = (
            pool.clone(),
            w.secret.clone(),
            w.agent.clone(),
            w.owner.clone(),
        );
        async move {
            sqlx::query_scalar::<_, String>(GIVE_ON_DEVICE_SQL)
                .bind(&secret)
                .bind(&agent)
                .bind(None::<String>)
                .bind(&op)
                .bind(&owner)
                .fetch_optional(&pool)
                .await
                .unwrap()
        }
    };
    for op in [&w.d, &w.r, "00000000-0000-4000-8000-000000000003"] {
        assert_eq!(give(op.to_string()).await, None, "{op}");
    }
    let first = give(w.c.clone()).await.expect("allowed device");
    // 같은 (비밀, 에이전트, 채널)은 한 줄 — 기기만 바뀐다.
    let again = give(w.b.clone()).await.expect("allowed device");
    assert_eq!(first, again);
    let bound: Option<String> =
        sqlx::query_scalar("select operator_id::text from secret_grant where id = $1::uuid")
            .bind(&again)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(bound.as_deref(), Some(w.b.as_str()));
}

#[tokio::test]
async fn removing_a_device_suspends_grants_bound_to_it() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "remove").await;
    harkroom_server::core::device_allow::enable_suspend();
    const GRANT: &str = "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
         values ($1::uuid, $2::uuid, null, $3::uuid, $4::uuid) returning id::text";
    let on_b = id(&pool, GRANT, &[&w.secret, &w.agent, &w.b, &w.owner]).await;
    let other = id(
        &pool,
        "insert into secret(name, kind, owner_account_id) values ('SD_remove_2', 'text', $1::uuid) returning id::text",
        &[&w.owner],
    )
    .await;
    let on_a = id(&pool, GRANT, &[&other, &w.agent, &w.a, &w.owner]).await;
    assert_eq!(remove(&pool, &w.agent, &w.b).await.unwrap(), Ok(()));
    let state = |g: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (bool, Option<String>)>(
                "select suspended_at is not null, suspend_reason from secret_grant where id = $1::uuid",
            )
            .bind(&g)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        state(on_b.clone()).await,
        (true, Some("allow_removed".into()))
    );
    assert_eq!(state(on_a.clone()).await, (false, None));
    // 배정 기기는 뺄 수 없고 그 부여도 그대로다.
    assert!(remove(&pool, &w.agent, &w.a).await.unwrap().is_err());
    assert_eq!(state(on_a).await, (false, None));
}
