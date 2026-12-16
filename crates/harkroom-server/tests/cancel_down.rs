//! 신호 E — 아래로 전하는 멈춤(`core/cancel_down.rs`)의 읽기·닫기 문장을 실제 스키마에서 본다:
//! 정리 전에 읽는 미결 위임은 그 에이전트가 그 스레드에서 넘긴 것뿐이고, 정리 뒤 고르는 작업 행은 실제로 닫힌 위임의 것뿐이며,
//! 아래로 닫는 것은 부모 칸과 넘긴 이가 둘 다 맞는 미결 위임(손자까지)과 그 작업으로 건 예약뿐이다. 릴레이 세션이 없으면 신호는 가지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::cancel_down::{self, Target};
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::turn_settle::settle_canceled_turn;
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn post(pool: &PgPool, channel: &str, root: Option<&str>, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `lead` 가 `root` 스레드에서 `to` 에게 넘긴 열린 위임(부모 위임은 `parent`).
async fn given(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    to: &str,
    parent: Option<&str>,
) -> String {
    let msg = post(pool, channel, Some(root), lead).await;
    let id: String = sqlx::query_scalar(
        "insert into team_delegation \
           (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, parent_delegation_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate', $5::uuid) \
         returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .bind(parent)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&id)
    .bind(to)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// 그 위임이 낳은 작업 행.
async fn work(
    pool: &PgPool,
    channel: &str,
    root: &str,
    assignee: &str,
    delegation: &str,
) -> String {
    sqlx::query_scalar(
        "with x as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         select x.id, x.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from x returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(assignee)
    .bind(delegation)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `agent` 가 `root` 스레드에 `work_key` 로 건 예약 — 예약 id.
async fn wake(pool: &PgPool, channel: &str, root: &str, agent: &str, work_key: &str) -> String {
    let msg = post(pool, channel, Some(root), agent).await;
    sqlx::query_scalar(
        "insert into agent_wake(account_id, channel_id, message_id, wake_at, work_key) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour', $4) returning id::text",
    )
    .bind(agent)
    .bind(channel)
    .bind(&msg)
    .bind(work_key)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn canceled(pool: &PgPool, wake: &str) -> bool {
    sqlx::query_scalar("select canceled_at is not null from agent_wake where id = $1::uuid")
        .bind(wake)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn open_items(pool: &PgPool, delegation: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from team_delegation_item where delegation_id = $1::uuid and outcome is null",
    )
    .bind(delegation)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn targets(pool: &PgPool, ids: &[String]) -> Vec<Target> {
    sqlx::query_as(cancel_down::TARGETS_SQL)
        .bind(ids)
        .bind(cancel_down::MAX_ROWS)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn only_closed_delegations_their_children_and_their_own_wakes_are_touched() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_CANCEL_DOWN", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = mk(&pool, "cd-alice", "human").await;
    let lead = mk(&pool, "cd-lead", "agent").await;
    let other = mk(&pool, "cd-other", "agent").await;
    let a = mk(&pool, "cd-a", "agent").await;
    let b = mk(&pool, "cd-b", "agent").await;
    let c = mk(&pool, "cd-c", "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('cd-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root = post(&pool, &channel, None, &alice).await;
    let root2 = post(&pool, &channel, None, &alice).await;

    // 멈출 에이전트가 이 스레드에서 넘긴 둘, 다른 스레드에서 넘긴 하나, 다른 이가 같은 담당에게 넘긴 하나.
    let d1 = given(&pool, &channel, &root, &lead, &a, None).await;
    let d2 = given(&pool, &channel, &root, &lead, &b, None).await;
    let elsewhere = given(&pool, &channel, &root2, &lead, &a, None).await;
    let d3 = given(&pool, &channel, &root, &other, &a, None).await;
    let w1 = work(&pool, &channel, &root, &a, &d1).await;
    let w2 = work(&pool, &channel, &root, &b, &d2).await;
    work(&pool, &channel, &root2, &a, &elsewhere).await;
    let w3 = work(&pool, &channel, &root, &a, &d3).await;

    // 정리 전: 이 스레드에서 이 에이전트가 넘긴 미결 위임만.
    let mut led = cancel_down::led_open(&pool, &lead, &root).await;
    led.sort();
    let mut want = vec![d1.clone(), d2.clone()];
    want.sort();
    assert_eq!(led, want);
    // 아직 닫히지 않았으면 끊을 작업 행이 없다.
    assert!(targets(&pool, &led).await.is_empty());

    settle_canceled_turn(&pool, &root, &lead, "").await;
    assert_eq!(open_items(&pool, &d1).await, 0);
    assert_eq!(open_items(&pool, &d3).await, 1);
    assert_eq!(open_items(&pool, &elsewhere).await, 1);

    // 정리 뒤: 닫힌 위임의, 그 담당의 작업 행만 — 열린 위임을 섞어 물어도 안 나온다.
    let all = vec![d1.clone(), d2.clone(), d3.clone(), elsewhere.clone()];
    let mut got = targets(&pool, &all).await;
    got.sort();
    let mut want = vec![
        (w1.clone(), a.clone(), d1.clone(), root.clone()),
        (w2.clone(), b.clone(), d2.clone(), root.clone()),
    ];
    want.sort();
    assert_eq!(got, want);

    // 아래: 담당이 그 위임을 하다가 넘긴 것과 그 아래(손자), 그리고 닫히면 안 되는 것들.
    let child = given(&pool, &channel, &root, &a, &c, Some(&d1)).await;
    let wc = work(&pool, &channel, &root, &c, &child).await;
    let grandchild = given(&pool, &channel, &root, &c, &b, Some(&child)).await;
    let no_parent = given(&pool, &channel, &root, &a, &c, None).await;
    let other_parent = given(&pool, &channel, &root, &a, &c, Some(&d3)).await;
    let other_lead = given(&pool, &channel, &root, &b, &c, Some(&d1)).await;
    // 예약: 그 작업으로 건 것만 닫힌다 — 작업 없는 것, 남의 위임의 작업으로 건 것, 다른 스레드의 것은 산다.
    let mine = wake(&pool, &channel, &root, &a, &w1).await;
    let bare = wake(&pool, &channel, &root, &a, "").await;
    let others = wake(&pool, &channel, &root, &a, &w3).await;
    let far = wake(&pool, &channel, &root2, &a, &w1).await;
    let below = wake(&pool, &channel, &root, &c, &wc).await;

    // 도는 세션이 없어도(신호 0) 아래로 닫는다.
    let hub = RelayHub::new(None);
    assert_eq!(
        cancel_down::run(&hub, &pool, "cd-alice", &lead, &root, led).await,
        0
    );
    assert_eq!(open_items(&pool, &child).await, 0);
    assert_eq!(open_items(&pool, &grandchild).await, 0);
    for d in [&no_parent, &other_parent, &other_lead, &d3, &elsewhere] {
        assert_eq!(open_items(&pool, d).await, 1);
    }
    assert!(canceled(&pool, &mine).await);
    assert!(canceled(&pool, &below).await);
    for w in [&bare, &others, &far] {
        assert!(!canceled(&pool, w).await);
    }

    // 두 번째는 닫을 것이 없다.
    let t = (w1.clone(), a.clone(), d1.clone(), root.clone());
    assert!(
        cancel_down::close_below(&pool, &t)
            .await
            .unwrap()
            .is_empty()
    );
}
