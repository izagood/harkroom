//! H12-B″ — 한도 표지 뒤 같은 부름에 새 임대를 주는 발급 규칙(`turn_lease::issue` 의 [`QUOTA_REWAKE_SQL`] 길)을 실제 Postgres 로 본다.
//!
//! - 끝난 앞 임대가 **살아 있는 동안** 그 임대의 한도 알림이 왔으면(`limit_noted_at`) 새 깨움 행 없이도 새 임대를 준다.
//!   새 임대의 자격은 발급 때 고르기가 표지를 보고 다른 줄로 고른다.
//! - 표지가 없으면 지금처럼 409(`LeaseUsed`)다.
//! - 표지 하나로 받는 새 임대는 하나다 — 새 임대가 표지 없이 끝나면 다시 409(두 번째 한도는 새 임대에 새로 적혀야 한다.
//!   러너 장부는 그것도 1회로 막아 두 번째 한도를 실패 글로 닫는다 — `harkroom-runner` `mention_settle_tests`).
//! - 자격 줄의 표지는 근거가 아니다 — 이웃 턴의 한도가 덮거나 세운 것일 수 있다. 끝난 임대에 늦게 온 알림도 근거가 아니다.
//!
//! 단계 고르기·한도 표지·발급 때 고르기 스위치는 프로세스 전역이라 파일을 나눈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use harkroom_server::core::{cred_limit as cl, cred_tier as ct, lease_pick as lp};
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
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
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

/// 한도 알림(오퍼레이터 → 서버)이 그 임대 줄에 표지를 적는다 — 운영과 같은 길(`cl::report_quota`).
async fn report(pool: &PgPool, i: &Issued, pool_name: &str) -> bool {
    cl::report_quota(
        pool,
        &i.lease_id,
        cl::RanOn::Pool(pool_name),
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
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    cl::enable_limit_report();
    cl::enable_lease_limit();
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

    // ── 2. 임대가 끝난 뒤에 온 알림 → 409. 살아 있는 동안 온 알림만 그 임대의 한도다.
    let r2 = called(p, &ch, &owner, &bot).await;
    let i2 = issued(p, &bot, &op, &r2).await;
    assert_eq!(lease_cred(p, &i2.lease_id).await, Some(alpha.clone()));
    end(p, &i2.lease_id).await;
    assert!(report(p, &i2, "qralpha").await);
    assert_eq!(
        issue(p, &bot, &op, &r2, None).await.unwrap(),
        Issue::LeaseUsed,
        "끝난 임대에 늦게 온 알림은 근거가 아니다"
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
    assert!(report(p, &i3, "qralpha").await, "표지가 적힌다");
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

struct World {
    owner: String,
    bot: String,
    ch: String,
    op: String,
    alpha: String,
    beta: String,
}

/// 에이전트 하나·채널 하나·기기 하나와 풀 둘. 에이전트는 `alpha` 만 쓸 수 있다 — `beta` 는 시험이 나중에 더한다.
async fn world(p: &PgPool) -> World {
    let owner = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('qn-owner', 'qn-owner', 'human', 'qn-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('qn-bot', 'qn-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('qn', 'standard') returning id::text",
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
         values ($1::uuid, 'qn', 'qn-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let alpha = pool_line(p, &op, &owner, "qnalpha").await;
    let beta = pool_line(p, &op, &owner, "qnbeta").await;
    run(
        p,
        "update credential_presence set capacity = 9 where operator_id = $1::uuid",
        &[&op],
    )
    .await;
    allow(p, &bot, &alpha, "0", &owner).await;
    World {
        owner,
        bot,
        ch,
        op,
        alpha,
        beta,
    }
}

/// 두 턴이 같은 풀에서 잇따라 한도에 걸림 — 표지는 (풀, 기기)마다 한 줄이라 뒤의 한도가 앞 표지의 시각을 덮는다. 그래도 한도에
/// 걸린 부름은 **저마다** 새 임대를 하나씩 받고, 같은 때 같은 풀에서 돌았어도 한도에 안 걸린 부름은 이웃의 표지로 받지 못한다.
#[tokio::test]
async fn each_lease_keeps_its_own_limit_when_a_neighbour_hits_the_same_pool() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    cl::enable_limit_report();
    cl::enable_lease_limit();
    let p = &pool;
    let World {
        owner,
        bot,
        ch,
        op,
        alpha,
        beta,
    } = world(p).await;

    let (ra, rb, rc) = (
        called(p, &ch, &owner, &bot).await,
        called(p, &ch, &owner, &bot).await,
        called(p, &ch, &owner, &bot).await,
    );
    let ia = issued(p, &bot, &op, &ra).await;
    let ib = issued(p, &bot, &op, &rb).await;
    let ic = issued(p, &bot, &op, &rc).await;
    for i in [&ia, &ib, &ic] {
        assert_eq!(lease_cred(p, &i.lease_id).await, Some(alpha.clone()));
    }

    // 갈 곳은 셋이 다 시작한 뒤에 더한다 — 처음부터 있으면 고르기가 덜 쓰인 줄로 나눠 준다.
    allow(p, &bot, &beta, "1", &owner).await;

    // 앞 턴: 한도 → 임대를 놓음. 이어서 뒤 턴이 같은 풀에서 한도 — 표지의 시각이 앞 임대가 끝난 뒤로 밀린다.
    assert!(report(p, &ia, "qnalpha").await);
    end(p, &ia.lease_id).await;
    assert!(report(p, &ib, "qnalpha").await);
    let pushed = one(
        p,
        "select (lm.noted_at > l.ended_at)::text from exec_credential_limit lm, secret_turn_lease l \
          where lm.credential_id = $1::uuid and l.id = $2::uuid",
        &[&alpha, &ia.lease_id],
    )
    .await;
    assert_eq!(pushed, "true", "뒤 한도가 앞 임대의 창 밖으로 표지를 민다");
    end(p, &ib.lease_id).await;
    end(p, &ic.lease_id).await;

    for (who, first, call) in [("앞", &ia, &ra), ("뒤", &ib, &rb)] {
        match issue(p, &bot, &op, call, None).await.unwrap() {
            Issue::Ok(i) => {
                assert_ne!(i.lease_id, first.lease_id);
                assert_eq!(lease_cred(p, &i.lease_id).await, Some(beta.clone()));
                end(p, &i.lease_id).await;
            }
            other => panic!("{who} 턴은 한도에 걸렸으니 새 임대를 받는다: {other:?}"),
        }
        assert_eq!(
            issue(p, &bot, &op, call, None).await.unwrap(),
            Issue::LeaseUsed,
            "{who} 턴의 한도 하나로 받는 새 임대는 하나다"
        );
    }
    // 같은 풀에서 같은 때 돌았지만 자기 한도 알림이 없는 턴 — 이웃의 표지는 근거가 아니다.
    assert_eq!(
        issue(p, &bot, &op, &rc, None).await.unwrap(),
        Issue::LeaseUsed,
        "한도에 안 걸린 부름은 남의 표지로 받지 못한다"
    );
}

/// 임대 줄에 적을 권한(323)이 아직 없는 서버 — 앞 판의 규칙(표지의 시각)으로 그대로 돈다. 임대 줄에는 아무것도 적지 않는다.
#[tokio::test]
async fn without_the_lease_column_grant_the_mark_time_still_decides() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    cl::enable_limit_report();
    let p = &pool;
    let w = world(p).await;
    let r = called(p, &w.ch, &w.owner, &w.bot).await;
    let i = issued(p, &w.bot, &w.op, &r).await;
    allow(p, &w.bot, &w.beta, "1", &w.owner).await;
    assert!(report(p, &i, "qnalpha").await);
    end(p, &i.lease_id).await;
    let noted = one(
        p,
        "select (limit_noted_at is not null)::text from secret_turn_lease where id = $1::uuid",
        &[&i.lease_id],
    )
    .await;
    assert_eq!(noted, "false");
    let again = issued(p, &w.bot, &w.op, &r).await;
    assert_eq!(lease_cred(p, &again.lease_id).await, Some(w.beta.clone()));
}
