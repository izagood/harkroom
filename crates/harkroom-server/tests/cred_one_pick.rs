//! P1(s45) — 단계 고르기(`CRED_TIER=on`)에서 기동 답과 임대가 **같은 고르기** 하나를 쓰는지 실제 Postgres 로 본다.
//! s42: 스레드의 `turn` 고정(위치 0 의 줄)과 임대의 단계 고르기(1단계 풀)가 갈려 턴 답이 503 `unavailable` 이었다.
//! - 기동 답(러너 모드)은 단계 고르기 줄이다 — `turn` 고정·위치 순서를 따르지 않는다.
//! - 턴 답은 임대 줄로 답한다 — 스레드 고정과 견주지 않는다.
//! - `turn` 고정을 새로 적지 않는다(D3).
//! - 1단계가 한도면 기동 답·임대가 함께 2단계 줄로 바뀐다(자격 종류 pool → local).
//! - P2(s47): 사람이 고른 줄은 선호다 — 쓸 수 있으면 단계와 상관없이 그 줄, 한도면 지금 쓸 수 있는 줄로 돌고 바뀔 때만 ↪·↩ 줄.
//!
//! 단계 스위치·발급 때 고르기는 프로세스 전역이라 파일을 나눈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::cred_tier as ct;
use harkroom_server::core::lease_pick as lp;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use sqlx::PgPool;

const M262: &str = include_str!("../migrations/262_drop_turn_credential_pins.sql");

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

/// 사람이 쓴 뿌리 글 하나와, 그 글로 에이전트를 부른 깨움 행.
async fn called(pool: &PgPool, ch: &str, author: &str, agent: &str) -> String {
    let m = one(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[ch, author],
    )
    .await;
    woke(pool, agent, &m).await;
    m
}

/// P2 — 같은 스레드의 답글로 다시 부른다(같은 스레드의 다음 임대).
async fn called_in(pool: &PgPool, ch: &str, root: &str, author: &str, agent: &str) -> String {
    let m = one(
        pool,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'again', 'user', $3::uuid) returning id::text",
        &[ch, author, root],
    )
    .await;
    woke(pool, agent, &m).await;
    m
}

async fn woke(pool: &PgPool, agent: &str, m: &str) {
    run(
        pool,
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
        &[agent, m],
    )
    .await;
}

async fn allow(pool: &PgPool, agent: &str, credential: &str, position: &str, tier: &str, by: &str) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $4::smallint, $5::uuid)",
        &[agent, credential, position, tier, by],
    )
    .await;
}

async fn pinned(pool: &PgPool, root: &str, agent: &str) -> Option<String> {
    sqlx::query_scalar(
        "select credential_id::text || '/' || set_by_kind from thread_agent_credential \
          where thread_root_id = $1::uuid and agent_id = $2::uuid",
    )
    .bind(root)
    .bind(agent)
    .fetch_optional(pool)
    .await
    .unwrap()
}

async fn issued(pool: &PgPool, agent: &str, op: &str, cause: &str) -> Issued {
    match issue(pool, agent, op, cause, None).await.unwrap() {
        Issue::Ok(i) => i,
        other => panic!("lease not issued: {other:?}"),
    }
}

fn tag_chosen(c: &Chosen) -> String {
    match c {
        Chosen::Pool { id, .. } => format!("pool:{id}"),
        Chosen::Local { id } => format!("local:{}", id.as_deref().unwrap_or("-")),
        Chosen::Key { id, .. } => format!("key:{id}"),
    }
}

fn tag(a: &Answer) -> String {
    match a {
        Answer::Chosen(c) => tag_chosen(c),
        Answer::Refused(d) => d.code().into(),
        _ => "other".into(),
    }
}

async fn startup(st: &reveal::AgentSecretRevealState, bot: &str, op: &str, root: &str) -> String {
    match cc::startup_credential(st, bot, op, Some(root))
        .await
        .unwrap()
    {
        Startup::Chosen(Ok(c)) => tag_chosen(&c),
        Startup::Chosen(Err(d)) => d.code().into(),
    }
}

#[tokio::test]
async fn startup_and_lease_use_one_tier_pick_and_never_race() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let p = &pool;
    let owner = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('op1-owner', 'op1-owner', 'human', 'op1-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('op1-bot', 'op1-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('op1', 'standard') returning id::text",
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
         values ($1::uuid, 'op1', 'op1-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    // 1단계 풀(자리 1) · 2단계 로컬(자리 0, 기본) — s42 의 qa-cc-sub 처럼 위치와 단계가 엇갈린다.
    let pool_line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('op1-pool', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'op1pool', $2::uuid) returning id::text",
        &[&op, &owner],
    )
    .await;
    run(
        p,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 2)",
        &[&pool_line, &op],
    )
    .await;
    let local = one(
        p,
        // 기기 없는 로컬 줄은 하나뿐이다(`exec_credential_local_uniq`) — 마이그레이션이 이미 세웠다.
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    allow(p, &bot, &local, "0", "2", &owner).await;
    allow(p, &bot, &pool_line, "1", "1", &owner).await;

    // ── 1. s42 그대로: 스레드에 turn 고정(로컬, 위치 0)이 있다. 기동 답·임대·턴 답이 모두 1단계 풀이다.
    let r1 = called(p, &ch, &owner, &bot).await;
    run(
        p,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'turn')",
        &[&r1, &bot, &local],
    )
    .await;
    assert_eq!(
        startup(&st, &bot, &op, &r1).await,
        format!("pool:{pool_line}")
    );
    let i1 = issued(p, &bot, &op, &r1).await;
    let t1 = cc::turn_credential_as_owner(&st, &bot, &op, &i1.lease_id, &i1.token)
        .await
        .unwrap();
    assert_eq!(
        tag(&t1),
        format!("pool:{pool_line}"),
        "turn 고정과 갈려도 임대 줄이다"
    );
    assert_eq!(
        pinned(p, &r1, &bot).await,
        Some(format!("{local}/turn")),
        "있던 turn 줄은 그대로 둔다(지우기는 마이그레이션 몫)"
    );

    // ── 2. 고정 없는 새 스레드 — 기동 답·턴 답 뒤에도 turn 고정을 새로 적지 않는다(D3).
    let r2 = called(p, &ch, &owner, &bot).await;
    assert_eq!(
        startup(&st, &bot, &op, &r2).await,
        format!("pool:{pool_line}")
    );
    let i2 = issued(p, &bot, &op, &r2).await;
    let t2 = cc::turn_credential_as_owner(&st, &bot, &op, &i2.lease_id, &i2.token)
        .await
        .unwrap();
    assert_eq!(tag(&t2), format!("pool:{pool_line}"));
    assert_eq!(pinned(p, &r2, &bot).await, None, "turn 고정을 적지 않는다");
    run(
        p,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;

    // ── 3. 자격 종류가 바뀌는 길(pool → local): 1단계 풀이 한도면 기동 답과 임대가 **함께** 2단계 로컬이다 —
    //       러너는 기동 답으로 로컬 모드로 뜨고, 임대도 로컬이라 모드와 임대가 갈리지 않는다.
    run(
        p,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, $2::uuid, 'quota', now() + interval '10 minutes', now())",
        &[&pool_line, &op],
    )
    .await;
    let r3 = called(p, &ch, &owner, &bot).await;
    assert_eq!(startup(&st, &bot, &op, &r3).await, format!("local:{local}"));
    let i3 = issued(p, &bot, &op, &r3).await;
    let t3 = cc::turn_credential_as_owner(&st, &bot, &op, &i3.lease_id, &i3.token)
        .await
        .unwrap();
    assert_eq!(tag(&t3), format!("local:{local}"));
    assert_eq!(pinned(p, &r3, &bot).await, None);

    // ── 4. 한도가 풀리면 둘 다 1단계로 돌아온다(local → pool).
    run(
        p,
        "delete from exec_credential_limit where credential_id = $1::uuid",
        &[&pool_line],
    )
    .await;
    let r4 = called(p, &ch, &owner, &bot).await;
    assert_eq!(
        startup(&st, &bot, &op, &r4).await,
        format!("pool:{pool_line}")
    );
    let i4 = issued(p, &bot, &op, &r4).await;
    let t4 = cc::turn_credential_as_owner(&st, &bot, &op, &i4.lease_id, &i4.token)
        .await
        .unwrap();
    assert_eq!(tag(&t4), format!("pool:{pool_line}"));

    // ── 5. 사람이 고른 줄(선호)이 지금 쓸 수 있으면 단계와 상관없이 그 줄이다(P2 D4) — 기동 답·임대 모두.
    let r5 = called(p, &ch, &owner, &bot).await;
    run(
        p,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind, set_by) \
         values ($1::uuid, $2::uuid, $3::uuid, 'human', $4::uuid)",
        &[&r5, &bot, &local, &owner],
    )
    .await;
    assert_eq!(startup(&st, &bot, &op, &r5).await, format!("local:{local}"));
    let i5 = issued(p, &bot, &op, &r5).await;
    let t5 = cc::turn_credential_as_owner(&st, &bot, &op, &i5.lease_id, &i5.token)
        .await
        .unwrap();
    assert_eq!(tag(&t5), format!("local:{local}"));
    run(
        p,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;

    // ── 6. P2(s47) 선호: 사람이 고른 로컬이 한도면 막히지 않고 지금 쓸 수 있는 1단계 풀로 돈다(D4·D5) — 기동 답·임대·턴 답 모두.
    //       앞 임대(로컬)와 줄이 바뀌었으니 ↪ 줄 하나.
    run(
        p,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, $2::uuid, 'quota', now() + interval '10 minutes', now())",
        // 한도 표지는 `key_cap` 이 아니면 기기가 있어야 한다(migration 238 `exec_credential_limit_operator_check`).
        // 기기 없는 로컬 줄은 그 기기의 표지만 그 기기에서 한도로 읽는다(H12-A — 다른 기기의 로컬은 막지 않는다).
        &[&local, &op],
    )
    .await;
    let c6 = called_in(p, &ch, &r5, &owner, &bot).await;
    assert_eq!(
        startup(&st, &bot, &op, &r5).await,
        format!("pool:{pool_line}"),
        "선호가 한도면 지금 쓸 수 있는 것으로"
    );
    let i6 = issued(p, &bot, &op, &c6).await;
    let t6 = cc::turn_credential_as_owner(&st, &bot, &op, &i6.lease_id, &i6.token)
        .await
        .unwrap();
    assert_eq!(tag(&t6), format!("pool:{pool_line}"));
    match i6.pick.as_deref() {
        Some(lp::LeasePick::Noted { route, .. }) => assert_eq!(
            route.as_ref().map(|r| r.tag()),
            Some("pref_miss"),
            "선호 빗나감 줄"
        ),
        other => panic!("lease pick: {other:?}"),
    }
    assert_eq!(
        pinned(p, &r5, &bot).await,
        Some(format!("{local}/human")),
        "선호(사람 고정 줄)는 그대로 둔다"
    );
    run(
        p,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;

    // ── 7. 같은 빗나감이 이어지면 줄을 다시 세우지 않는다(D6).
    let c7 = called_in(p, &ch, &r5, &owner, &bot).await;
    let i7 = issued(p, &bot, &op, &c7).await;
    match i7.pick.as_deref() {
        Some(lp::LeasePick::Noted { id, route, .. }) => {
            assert_eq!(id, &pool_line);
            assert_eq!(route, &None, "바뀔 때만 한 줄");
        }
        other => panic!("lease pick: {other:?}"),
    }
    run(
        p,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;

    // ── 8. 한도가 풀리면 선호로 돌아오고 ↩ 줄 하나.
    run(
        p,
        "delete from exec_credential_limit where credential_id = $1::uuid",
        &[&local],
    )
    .await;
    let c8 = called_in(p, &ch, &r5, &owner, &bot).await;
    let i8 = issued(p, &bot, &op, &c8).await;
    match i8.pick.as_deref() {
        Some(lp::LeasePick::Noted { id, route, .. }) => {
            assert_eq!(id, &local);
            assert_eq!(route.as_ref().map(|r| r.tag()), Some("pref_back"));
        }
        other => panic!("lease pick: {other:?}"),
    }
    run(
        p,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;

    // ── 9. 어느 단계도 못 쓴다(둘 다 한도) — 막지도 다음 줄로 걷지도 않고 정한 줄(기본 = 로컬)을 그대로 준다.
    //       그 턴이 한도에 닿아 한도 대기 길이 받는다. 기동 답·임대·턴 답이 같고, 자격 줄도 고정도 생기지 않는다.
    for id in [&pool_line, &local] {
        run(
            p,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
             values ($1::uuid, $2::uuid, 'quota', now() + interval '10 minutes', now())",
            &[id, &op],
        )
        .await;
    }
    let r9 = called(p, &ch, &owner, &bot).await;
    assert_eq!(startup(&st, &bot, &op, &r9).await, format!("local:{local}"));
    let i9 = issued(p, &bot, &op, &r9).await;
    match i9.pick.as_deref() {
        Some(lp::LeasePick::Noted { id, route, .. }) => {
            assert_eq!(id, &local);
            assert_eq!(route, &None);
        }
        other => panic!("lease pick: {other:?}"),
    }
    let t9 = cc::turn_credential_as_owner(&st, &bot, &op, &i9.lease_id, &i9.token)
        .await
        .unwrap();
    assert_eq!(tag(&t9), format!("local:{local}"));
    assert_eq!(pinned(p, &r9, &bot).await, None);

    // ── 10. 같은 때 사람이 풀을 고른 스레드면 정한 줄은 그 풀이다.
    let r10 = called(p, &ch, &owner, &bot).await;
    run(
        p,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind, set_by) \
         values ($1::uuid, $2::uuid, $3::uuid, 'human', $4::uuid)",
        &[&r10, &bot, &pool_line, &owner],
    )
    .await;
    assert_eq!(
        startup(&st, &bot, &op, &r10).await,
        format!("pool:{pool_line}")
    );

    // ── 11. 262: 턴이 저절로 적은 옛 고정만 지운다. 둘 다 한도인 지금, 옛 고정이 있던 스레드는 정한 줄이
    //        고정(풀)에서 기본(로컬)으로, 자격이 지워져 빈 옛 고정은 막힘에서 기본으로 바뀐다. 고른 고정은 그대로다.
    let r11 = called(p, &ch, &owner, &bot).await;
    let r12 = called(p, &ch, &owner, &bot).await;
    let r13 = called(p, &ch, &owner, &bot).await;
    for (root, line, kind) in [
        (&r11, Some(&pool_line), "turn"),
        (&r12, None, "turn"),
        (&r13, Some(&pool_line), "agent"),
    ] {
        sqlx::query(
            "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4)",
        )
        .bind(root)
        .bind(&bot)
        .bind(line)
        .bind(kind)
        .execute(p)
        .await
        .unwrap();
    }
    let pool_tag = format!("pool:{pool_line}");
    let local_tag = format!("local:{local}");
    assert_eq!(startup(&st, &bot, &op, &r11).await, pool_tag);
    let blocked = startup(&st, &bot, &op, &r12).await;
    assert!(
        !blocked.starts_with("pool:") && !blocked.starts_with("local:"),
        "빈 고정은 막힌다: {blocked}"
    );
    // 두 번 돌아도 같다.
    for _ in 0..2 {
        sqlx::raw_sql(M262).execute(p).await.unwrap();
        let left = one(
            p,
            "select count(*)::text from thread_agent_credential where set_by_kind = 'turn'",
            &[],
        )
        .await;
        assert_eq!(left, "0");
        assert_eq!(startup(&st, &bot, &op, &r11).await, local_tag);
        assert_eq!(startup(&st, &bot, &op, &r12).await, local_tag);
        assert_eq!(startup(&st, &bot, &op, &r13).await, pool_tag);
        assert_eq!(
            pinned(p, &r5, &bot).await,
            Some(format!("{local}/human")),
            "사람 고정은 남는다"
        );
        assert_eq!(
            pinned(p, &r13, &bot).await,
            Some(format!("{pool_line}/agent")),
            "에이전트 고정은 남는다"
        );
    }
}
