//! V8 — `HARKROOM_DELEGATION_THREAD=on` 의 update 자리(`delegation_shadow::plan_update`·좁힌 표시)가 실제 스키마에서 바르게 도는지 본다:
//! 찍힌 값이 담당의 의무 하나를 주면 그 의무에만 표시 · 찍힌 의무가 옛 집합 밖이면 좁힌 표시가 0줄이라 옛 문장으로 돌아감 ·
//! 자기 조각이면 좁히지 않음 · 찍힌 값이 없으면 좁히지 않음. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::delegation_shadow::{
    Mode, NARROW_SUFFIX, READ_PRIVILEGES, enable, plan_update, record_update,
};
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

const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state, delegation_id) \
     values ('delegation', $1::uuid, $2::uuid, 'delegation', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', \
             nullif($3, '')::uuid)";
const MARKED: &str = "select coalesce(string_agg(delegation_id::text, ',' order by delegation_id::text), '') \
       from team_delegation_item where update_pending_message_id = $1::uuid";
const CLEAR: &str = "update team_delegation_item set update_pending_message_id = null, update_pending_at = null \
      where update_pending_message_id = $1::uuid";

#[tokio::test]
async fn on_marks_only_the_stamped_duty_and_falls_back_otherwise() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 한 번만 읽힌다 — 처음 읽기 전에 정한다(이 시험은 프로세스 하나에서 홀로 돈다).
    unsafe { std::env::set_var("HARKROOM_DELEGATION_THREAD", "on") };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, READ_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    enable();
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let old_sql = golden["delegation_v2_update_pending"]
        .as_str()
        .unwrap()
        .to_owned();
    let one_sql = format!("{old_sql}{NARROW_SUFFIX}");

    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["don_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead_a = one(&pool, AGENT, &["don_rs_lead_a"]).await;
    let lead_b = one(&pool, AGENT, &["don_rs_lead_b"]).await;
    let worker = one(&pool, AGENT, &["don_rs_worker"]).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["don-rs", &human],
    )
    .await;
    let root_sql = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let root = one(&pool, root_sql, &[&ch, &human]).await;
    let other_root = one(&pool, root_sql, &[&ch, &human]).await;
    let post = one(&pool, root_sql, &[&ch, &worker]).await;
    let team = one(
        &pool,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["don rs", &human],
    )
    .await;
    // 위임자 → worker 부름(스레드 `at`) + 담당 항목.
    let call = |lead: String, at: String| {
        let (pool, ch, team, worker) = (pool.clone(), ch.clone(), team.clone(), worker.clone());
        async move {
            let msg = one(
                &pool,
                "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
                 values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
                &[&ch, &lead, &at],
            )
            .await;
            let d = one(
                &pool,
                "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
                &[&msg, &team, &lead, &ch, &at],
            )
            .await;
            exec(
                &pool,
                "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
                &[&d, &worker],
            )
            .await;
            (msg, d)
        }
    };
    // 같은 스레드에 worker 의 열린 의무 둘(위임자가 다르다) — 옛 추론은 둘 다 표시한다.
    let (msg_a, d_a) = call(lead_a.clone(), root.clone()).await;
    let (_msg_b, d_b) = call(lead_b.clone(), root.clone()).await;
    exec(&pool, WAKE, &[&worker, &msg_a, &d_a]).await;
    let mut both = [d_a.clone(), d_b.clone()];
    both.sort();
    let both = both.join(",");

    // ① 찍힌 값이 의무 하나를 준다 → 그 의무에만 표시된다. 측정 판정은 「다르다」(옛 추론은 둘).
    let mut tx = pool.begin().await.unwrap();
    let plan = plan_update(&mut tx, &worker, Some(&msg_a), false, None)
        .await
        .unwrap();
    assert_eq!(plan.mode, Mode::On);
    assert_eq!(plan.narrow_to(), Some(d_a.as_str()));
    let n = sqlx::query(sqlx::AssertSqlSafe(one_sql.clone()))
        .bind(&worker)
        .bind(&root)
        .bind(&post)
        .bind(&d_a)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n.rows_affected(), 1);
    assert_eq!(
        record_update(
            &mut tx,
            &plan,
            &worker,
            Some(&msg_a),
            &ch,
            &root,
            true,
            false
        )
        .await,
        Some("differ")
    );
    tx.commit().await.unwrap();
    assert_eq!(one(&pool, MARKED, &[&post]).await, d_a);
    exec(&pool, CLEAR, &[&post]).await;

    // ② 찍힌 의무가 옛 집합 밖(다른 스레드의 위임) → 좁힌 표시는 0줄이고, 옛 문장이 둘 다 표시한다.
    let (msg_c, d_c) = call(lead_a.clone(), other_root.clone()).await;
    exec(&pool, WAKE, &[&worker, &msg_c, &d_c]).await;
    let mut tx = pool.begin().await.unwrap();
    let plan = plan_update(&mut tx, &worker, Some(&msg_c), false, None)
        .await
        .unwrap();
    let duty = plan.narrow_to().unwrap().to_owned();
    assert_eq!(duty, d_c);
    let n = sqlx::query(sqlx::AssertSqlSafe(one_sql.clone()))
        .bind(&worker)
        .bind(&root)
        .bind(&post)
        .bind(&duty)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n.rows_affected(), 0);
    let n = sqlx::query(sqlx::AssertSqlSafe(old_sql.clone()))
        .bind(&worker)
        .bind(&root)
        .bind(&post)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n.rows_affected(), 2);
    record_update(
        &mut tx,
        &plan,
        &worker,
        Some(&msg_c),
        &ch,
        &root,
        false,
        false,
    )
    .await;
    tx.commit().await.unwrap();
    assert_eq!(one(&pool, MARKED, &[&post]).await, both);
    exec(&pool, CLEAR, &[&post]).await;

    // ③ 자기 조각(위임자 = 담당 = 작성자) · 찍힌 값 없음 · 결과 글의 단계 어긋남 → 좁히지 않는다.
    let (msg_own, d_own) = call(worker.clone(), root.clone()).await;
    exec(&pool, WAKE, &[&worker, &msg_own, &d_own]).await;
    let mut conn = pool.acquire().await.unwrap();
    let plan = plan_update(&mut conn, &worker, Some(&msg_own), false, None)
        .await
        .unwrap();
    assert_eq!(plan.pick, Err("own_piece"));
    assert_eq!(plan.narrow_to(), None);
    let plan = plan_update(&mut conn, &worker, Some(&post), false, None)
        .await
        .unwrap();
    assert_eq!(plan.pick, Err("null"));
    let plan = plan_update(&mut conn, &worker, Some(&msg_a), true, Some("s2"))
        .await
        .unwrap();
    assert_eq!(plan.pick, Err("step"));
    let plan = plan_update(&mut conn, &worker, None, false, None)
        .await
        .unwrap();
    assert_eq!(plan.pick, Err("no_cause"));
}
