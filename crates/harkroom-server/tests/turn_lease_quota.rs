//! H12-B″ — 한도 표지 뒤 같은 부름에 새 임대를 주는 발급 규칙(`turn_lease::issue` 의 [`QUOTA_REWAKE_SQL`] 길)을 실제 Postgres 로 본다.
//!
//! - 끝난 앞 임대가 **살아 있는 동안** 그 임대 줄·그 임대 기기에 한도 표지가 적혔으면 새 깨움 행 없이도 새 임대를 준다.
//!   새 임대의 자격은 발급 때 고르기가 표지를 보고 다른 줄로 고른다.
//! - 표지가 없으면 지금처럼 409(`LeaseUsed`)다.
//! - 표지 하나로 받는 새 임대는 하나다 — 새 임대가 표지 없이 끝나면 다시 409(두 번째 한도는 새 임대에 새로 적혀야 한다.
//!   러너 장부는 그것도 1회로 막아 두 번째 한도를 실패 글로 닫는다 — `harkroom-runner` `mention_settle_tests`).
//! - 앞 임대의 창 밖(시작 전·끝난 뒤)에 적힌 표지는 근거가 아니다.
//!
//! 넘김·한도 알림·발급 때 고르기 스위치는 프로세스 전역이라 파일을 나눈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::cred_failover as cf;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

/// 사람이 쓴 뿌리 글 하나와, 그 글로 에이전트를 부른 깨움 행(1분 전).
async fn called(pool: &PgPool, ch: &str, author: &str, agent: &str) -> String {
    let m = one(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[ch, author],
    )
    .await;
    run(
        pool,
        "insert into wake(account_id, message_id, reason, wire_id, state, created_at) \
         values ($1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
        &[agent, &m],
    )
    .await;
    m
}

async fn pool_line(pool: &PgPool, op: &str, owner: &str, name: &str) -> String {
    let id = one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('qr-' || $3, 'pool', array['claude-code'], $1::uuid, 'claude-code', $3, $2::uuid) returning id::text",
        &[op, owner, name],
    )
    .await;
    run(
        pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 2)",
        &[&id, op],
    )
    .await;
    id
}

async fn allow(pool: &PgPool, agent: &str, credential: &str, position: &str, by: &str) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, 1, $4::uuid)",
        &[agent, credential, position, by],
    )
    .await;
}

async fn issued(pool: &PgPool, agent: &str, op: &str, cause: &str) -> Issued {
    match issue(pool, agent, op, cause, None).await.unwrap() {
        Issue::Ok(i) => i,
        other => panic!("lease not issued: {other:?}"),
    }
}

async fn lease_cred(pool: &PgPool, lease: &str) -> Option<String> {
    sqlx::query_scalar("select credential_id::text from secret_turn_lease where id = $1::uuid")
        .bind(lease)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn end(pool: &PgPool, lease: &str) {
    run(
        pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[lease],
    )
    .await;
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// 한도 알림(오퍼레이터 → 서버)이 그 임대 줄에 표지를 적는다 — 운영과 같은 길(`cf::report_quota`).
async fn report(pool: &PgPool, i: &Issued, agent: &str, pool_name: &str) -> bool {
    let l = cf::ReportLease {
        id: &i.lease_id,
        agent_id: agent,
        channel_id: &i.channel_id,
        thread_root_id: &i.thread_root_id,
    };
    cf::report_quota(
        pool,
        &l,
        cf::RanOn::Pool(pool_name),
        now_ms(),
        now_ms() + 3_600_000,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn quota_mark_on_the_ended_lease_opens_exactly_one_new_lease() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable(cf::Mode::On);
    cf::enable_limit_report();
    cf::enable_lease_pick();
    let p = &pool;
    let owner = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('qr-owner', 'qr-owner', 'human', 'qr-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('qr-bot', 'qr-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('qr', 'standard') returning id::text",
        &[],
    )
    .await;
    run(
        p,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&ch, &bot],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'qr', 'qr-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let alpha = pool_line(p, &op, &owner, "qralpha").await;
    let beta = pool_line(p, &op, &owner, "qrbeta").await;
    allow(p, &bot, &alpha, "0", &owner).await;
    allow(p, &bot, &beta, "1", &owner).await;

    // ── 1. 표지 없음 → 409. 끝난 임대 뒤 새 깨움 행도 표지도 없으면 같은 부름에 임대를 다시 주지 않는다(지금 규칙 그대로).
    let r1 = called(p, &ch, &owner, &bot).await;
    let i1 = issued(p, &bot, &op, &r1).await;
    assert_eq!(lease_cred(p, &i1.lease_id).await, Some(alpha.clone()));
    end(p, &i1.lease_id).await;
    assert_eq!(
        issue(p, &bot, &op, &r1, None).await.unwrap(),
        Issue::LeaseUsed,
        "표지 없는 끝난 임대 뒤는 409"
    );

    // ── 2. 창 밖 표지 → 409. 앞 임대가 시작하기 전에 적힌 표지는 그 임대의 한도가 아니다.
    let r2 = called(p, &ch, &owner, &bot).await;
    let i2 = issued(p, &bot, &op, &r2).await;
    assert_eq!(lease_cred(p, &i2.lease_id).await, Some(alpha.clone()));
    assert!(report(p, &i2, &bot, "qralpha").await);
    run(
        p,
        "update exec_credential_limit set noted_at = now() - interval '1 hour' where credential_id = $1::uuid",
        &[&alpha],
    )
    .await;
    end(p, &i2.lease_id).await;
    assert_eq!(
        issue(p, &bot, &op, &r2, None).await.unwrap(),
        Issue::LeaseUsed,
        "앞 임대 창 밖의 표지는 근거가 아니다"
    );
    run(
        p,
        "delete from exec_credential_limit where credential_id = $1::uuid",
        &[&alpha],
    )
    .await;

    // ── 3. 표지 있음 → 새 임대·새 자격. 살아 있는 임대(alpha)에 한도 알림 → 표지 → 러너가 임대를 놓음 → 같은 부름에 새 임대(beta).
    let r3 = called(p, &ch, &owner, &bot).await;
    let i3 = issued(p, &bot, &op, &r3).await;
    assert_eq!(lease_cred(p, &i3.lease_id).await, Some(alpha.clone()));
    assert!(report(p, &i3, &bot, "qralpha").await, "표지가 적힌다");
    // 임대를 놓기 전에는 다시 주기 조건(박동 멎음·스레드 임대 옮겨짐)이 아니라 409 — 표지만으로 살아 있는 임대를 가로채지 않는다.
    assert_eq!(
        issue(p, &bot, &op, &r3, None).await.unwrap(),
        Issue::LeaseUsed,
        "살아 있는 임대는 표지가 있어도 그대로"
    );
    end(p, &i3.lease_id).await;
    let i3b = issued(p, &bot, &op, &r3).await;
    assert_ne!(i3b.lease_id, i3.lease_id);
    assert!(i3b.reissue.is_none(), "다시 주기가 아니라 새 임대다");
    assert_eq!(
        lease_cred(p, &i3b.lease_id).await,
        Some(beta.clone()),
        "새 임대는 표지 없는 다음 줄"
    );

    // ── 4. 표지 하나로 새 임대 하나. 새 임대(beta)가 자기 표지 없이 끝나면 앞 임대(alpha)의 표지로 또 받지 못한다.
    end(p, &i3b.lease_id).await;
    assert_eq!(
        issue(p, &bot, &op, &r3, None).await.unwrap(),
        Issue::LeaseUsed,
        "앞 임대의 표지는 한 번만 쓴다"
    );
    let n: i64 = sqlx::query_scalar(
        "select count(*) from secret_turn_lease where agent_id = $1::uuid and cause_message_id = $2::uuid",
    )
    .bind(&bot)
    .bind(&r3)
    .fetch_one(p)
    .await
    .unwrap();
    assert_eq!(n, 2);

    // ── 5. 다른 기기의 표지는 이 임대의 근거가 아니다 — (줄, 그 임대 기기)만 본다.
    let other_op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'qr2', 'qr2-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let r5 = called(p, &ch, &owner, &bot).await;
    let i5 = issued(p, &bot, &op, &r5).await;
    let c5 = lease_cred(p, &i5.lease_id).await.expect("자격이 적힌다");
    run(
        p,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, $2::uuid, 'quota', now() + interval '1 hour', now())",
        &[&c5, &other_op],
    )
    .await;
    end(p, &i5.lease_id).await;
    assert_eq!(
        issue(p, &bot, &op, &r5, None).await.unwrap(),
        Issue::LeaseUsed,
        "다른 기기 표지는 근거가 아니다"
    );
}
