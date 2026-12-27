//! P0 — 보고처 목적 다시 부르기(`objective_loop::REPORT_TO_DUE_SQL`)가 **대체로만 닫힌 부름**을 줍지 않는지 실제 스키마에서 본다.
//! 같은 위임자·같은 보고처의 닫힌 부름 셋: 담당 전부가 대체(`superseded`)로 닫힌 것은 빠지고, 위임자가 닫은 것·대체와 다른 결말이
//! 섞인 것은 그대로 잡힌다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::objective_loop::REPORT_TO_DUE_SQL;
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

const ITEM: &str = "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_reason, closed_at) \
     values ($1::uuid, $2::uuid, $3, nullif($4, ''), now() - interval '5 minutes')";

#[tokio::test]
async fn report_to_sweep_skips_calls_closed_only_by_supersede() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["p0_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead = one(&pool, AGENT, &["p0_rs_lead"]).await;
    let worker = one(&pool, AGENT, &["p0_rs_worker"]).await;
    let other = one(&pool, AGENT, &["p0_rs_other"]).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["p0-rs", &human],
    )
    .await;
    const ROOT: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    // 보고처 스레드(사람이 연 것) + 위임이 선 다른 스레드.
    let report_root = one(&pool, ROOT, &[&ch, &human]).await;
    let call_root = one(&pool, ROOT, &[&ch, &human]).await;
    // 보고처 스레드에서 위임자가 맡은 열린 뿌리 작업.
    exec(
        &pool,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id) \
         select g.id, g.id, $1::uuid, $2::uuid, $3::uuid from g",
        &[&ch, &report_root, &lead],
    )
    .await;
    let team = one(
        &pool,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["p0 rs", &human],
    )
    .await;
    // 위임자가 보고처를 report_root 로 적고 call_root 에서 넘긴 부름 — 5분 전에 닫혔다(유예 3분은 지났다).
    let call = || async {
        let msg = one(
            &pool,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
            &[&ch, &lead, &call_root],
        )
        .await;
        one(
            &pool,
            "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                                         report_to_channel_id, report_to_root_id, notified_at) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour', $4::uuid, $6::uuid, \
                     now() - interval '5 minutes') returning id::text",
            &[&msg, &team, &lead, &ch, &call_root, &report_root],
        )
        .await
    };
    // ① 담당 전부가 대체로 닫힘 → 빠진다.
    let superseded = call().await;
    exec(&pool, ITEM, &[&superseded, &worker, "closed", "superseded"]).await;
    // ② 위임자가 닫음 → 잡힌다.
    let closed = call().await;
    exec(
        &pool,
        ITEM,
        &[&closed, &worker, "closed", "delegator_close"],
    )
    .await;
    // ③ 담당 둘 중 하나만 대체, 하나는 보고함 → 잡힌다(대체 밖의 결말이 있다).
    let mixed = call().await;
    exec(&pool, ITEM, &[&mixed, &worker, "closed", "superseded"]).await;
    exec(&pool, ITEM, &[&mixed, &other, "reported", ""]).await;

    let due: Vec<(String, String, String, String, String)> = sqlx::query_as(REPORT_TO_DUE_SQL)
        .bind(180i32)
        .bind(3600i32)
        .bind(500i64)
        .fetch_all(&pool)
        .await
        .unwrap();
    let ids: Vec<&str> = due.iter().map(|r| r.0.as_str()).collect();
    assert!(!ids.contains(&superseded.as_str()), "{ids:?}");
    assert!(ids.contains(&closed.as_str()), "{ids:?}");
    assert!(ids.contains(&mixed.as_str()), "{ids:?}");
}
