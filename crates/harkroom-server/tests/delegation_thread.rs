//! W1 — 위임 id 가 깨움 행(`wake.delegation_id`)에 찍히고 임대(`secret_turn_lease.delegation_id`)로 옮겨지는지 실제 스키마에서 본다:
//! 켜기 전에는 찍지 않음 · 위임 글 깨움에 찍힘 · 임대로 옮김 · 한 (에이전트, 글)에 위임이 둘이면 임대는 비움 ·
//! 예약 줄의 `meta.wake.delegationId`·목적 루프 줄의 작업 위임 · 위임 행이 아닌 값은 찍지 않고 오류도 내지 않음.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::delegation_thread::{
    STAMP_PRIVILEGES, copy_to_lease, enable, stamp_wake, stamp_wake_line,
};
use harkroom_server::core::turn_lease::{Issue, issue};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

async fn opt(pool: &PgPool, sql: &'static str, binds: &[&str]) -> Option<String> {
    let mut q = sqlx::query_scalar::<_, Option<String>>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
     values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')";
const WAKE_D: &str = "select delegation_id::text from wake where account_id = $1::uuid and message_id = $2::uuid \
     order by created_at desc limit 1";
const LEASE_D: &str = "select delegation_id::text from secret_turn_lease where id = $1::uuid";

#[tokio::test]
async fn delegation_id_is_stamped_on_wake_and_copied_to_lease() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, STAMP_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["dt_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead = one(&pool, AGENT, &["dt_rs_lead"]).await;
    let worker = one(&pool, AGENT, &["dt_rs_worker"]).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "dt-rs-op"],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["dt-rs", &human],
    )
    .await;
    for m in [&human, &lead, &worker] {
        exec(
            &pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, m],
        )
        .await;
    }
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    let team = one(
        &pool,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["dt rs", &human],
    )
    .await;
    // 위임자가 담당에게 넘긴 위임 글 + 위임 행.
    let call = || async {
        let msg = one(
            &pool,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
            &[&ch, &lead, &root],
        )
        .await;
        let d = one(
            &pool,
            "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
            &[&msg, &team, &lead, &ch, &root],
        )
        .await;
        exec(
            &pool,
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
            &[&d, &worker],
        )
        .await;
        (msg, d)
    };
    let (msg1, d1) = call().await;
    exec(&pool, WAKE, &[&worker, &msg1, "delegation"]).await;

    // ① 켜기 전에는 찍지 않는다.
    let mut conn = pool.acquire().await.unwrap();
    stamp_wake(&mut conn, &msg1, &worker, &d1).await;
    assert_eq!(opt(&pool, WAKE_D, &[&worker, &msg1]).await, None);

    // ② 켜면 그 글·그 계정의 열린 깨움 행에 찍힌다.
    enable();
    stamp_wake(&mut conn, &msg1, &worker, &d1).await;
    assert_eq!(
        opt(&pool, WAKE_D, &[&worker, &msg1]).await,
        Some(d1.clone())
    );

    // ③ 임대 발급이 같은 tx 에서 그 위임 id 를 옮긴다.
    let Issue::Ok(i) = issue(&pool, &worker, &op, &msg1, None).await.unwrap() else {
        panic!("lease not issued");
    };
    assert_eq!(opt(&pool, LEASE_D, &[&i.lease_id]).await, Some(d1.clone()));

    // ④ 위임 행이 아닌 값은 찍지 않고 오류도 내지 않는다(부른 쪽 tx 는 산다).
    let (msg2, d2) = call().await;
    exec(&pool, WAKE, &[&worker, &msg2, "delegation"]).await;
    let mut tx = pool.begin().await.unwrap();
    stamp_wake(
        &mut tx,
        &msg2,
        &worker,
        "00000000-0000-4000-8000-00000000dead",
    )
    .await;
    stamp_wake(&mut tx, &msg2, &worker, "not-a-uuid").await;
    sqlx::query("select 1").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(opt(&pool, WAKE_D, &[&worker, &msg2]).await, None);

    // ⑤ 한 (에이전트, 글)의 깨움 행에 위임이 둘이면 임대로 옮기지 않는다 — 앞 깨움은 읽혀 닫혔고 새 깨움에 다른 위임이 찍힌 꼴.
    // 찍기는 열린 행만 고치므로 닫힌 앞 행의 값은 남는다.
    stamp_wake(&mut conn, &msg2, &worker, &d2).await;
    exec(
        &pool,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid",
        &[&worker, &msg2],
    )
    .await;
    exec(&pool, WAKE, &[&worker, &msg2, "delegation_update"]).await;
    stamp_wake(&mut conn, &msg2, &worker, &d1).await;
    let lease2 = one(
        &pool,
        "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                        created_at, expires_at, last_renewed_at) \
         values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now(), now() + interval '1 hour', now()) \
         returning id::text",
        &[&worker, &op, &msg2, &ch, &root],
    )
    .await;
    copy_to_lease(&mut conn, &lease2, &worker, &msg2).await;
    assert_eq!(opt(&pool, LEASE_D, &[&lease2]).await, None);

    // ⑥ 예약 줄 — `meta.wake.delegationId` 가 먼저, 없으면 목적 루프 줄의 작업 위임. 엉뚱한 값은 찍지 않는다.
    let line = |meta: &'static str| {
        let pool = pool.clone();
        let (ch, lead, root) = (ch.clone(), lead.clone(), root.clone());
        async move {
            let m = sqlx::query_scalar::<_, String>(
                "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
                 values ($1::uuid, $2::uuid, 'w', 'wake', $3::jsonb, $4::uuid) returning id::text",
            )
            .bind(&ch)
            .bind(&lead)
            .bind(meta)
            .bind(&root)
            .fetch_one(&pool)
            .await
            .unwrap();
            exec(&pool, WAKE, &[&lead, &m, "wake"]).await;
            m
        }
    };
    let by_arg = line(Box::leak(
        format!("{{\"kind\":\"wake\",\"wake\":{{\"delegationId\":\"{d2}\"}}}}").into_boxed_str(),
    ))
    .await;
    stamp_wake_line(&mut conn, &by_arg, &lead).await;
    assert_eq!(
        opt(&pool, WAKE_D, &[&lead, &by_arg]).await,
        Some(d2.clone())
    );

    let work = one(
        &pool,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         select g.id, g.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from g returning id::text",
        &[&ch, &root, &worker, &d1],
    )
    .await;
    let by_loop = line(Box::leak(
        format!("{{\"kind\":\"wake\",\"wake\":{{\"loop\":{{\"workId\":\"{work}\"}}}}}}")
            .into_boxed_str(),
    ))
    .await;
    stamp_wake_line(&mut conn, &by_loop, &lead).await;
    assert_eq!(
        opt(&pool, WAKE_D, &[&lead, &by_loop]).await,
        Some(d1.clone())
    );

    let junk =
        line("{\"kind\":\"wake\",\"wake\":{\"delegationId\":\"x\",\"loop\":{\"workId\":\"y\"}}}")
            .await;
    stamp_wake_line(&mut conn, &junk, &lead).await;
    assert_eq!(opt(&pool, WAKE_D, &[&lead, &junk]).await, None);
}
