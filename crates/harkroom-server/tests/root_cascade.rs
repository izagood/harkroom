//! F1c-3 목적 닫기 연쇄 그림자 셈(`core::root_cascade`)을 실제 Postgres 로 본다 — 같은 뿌리·같은 뿌리 스레드의 열린 의무만, 그 위임 글로 선
//! 깨움만, 그 위임 글을 원인으로 선 임대만 세고, 원인을 판별할 수 없는 임대는 `skipped` 수로만 남는지. 주체(원인 사람·관리자)가 아니면
//! 거절로 읽는지. 셈은 아무것도 고치지 않는지. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::objective_stall::{OPTION_CLOSE, on_answer};
use harkroom_server::core::root_cascade::tally;
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn exec(admin: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(admin).await.unwrap();
}

const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
const AGENT: &str =
    "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
const MSG: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id) \
     values ($1::uuid, $2::uuid, 'x', 'user', nullif($3, '')::uuid) returning id::text";
const DELEGATION: &str = "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text";
const ITEM: &str = "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_at) \
     values ($1::uuid, $2::uuid, nullif($3, ''), case when $3 = '' then null else now() end)";
const CHILD: &str = "insert into work(channel_id, thread_root_id, parent_id, root_id, assignee_account_id, delegation_id) \
     values ($1::uuid, $2::uuid, $3::uuid, $3::uuid, $4::uuid, $5::uuid) returning id::text";
const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state, closed_at) \
     values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), \
             case when $3 = 'read' then 'done' else 'pending' end, case when $3 = 'read' then now() else null end)";
const LEASE: &str = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
     values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text";

#[tokio::test]
async fn shadow_tally_counts_only_the_roots_tree_and_changes_nothing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let p = one(&admin, HUMAN, &["rc_rs_principal"]).await;
    let x = one(&admin, HUMAN, &["rc_rs_bystander"]).await;
    let y = one(&admin, HUMAN, &["rc_rs_wsadmin"]).await;
    exec(
        &admin,
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&y],
    )
    .await;
    let a = one(&admin, AGENT, &["rc_rs_lead"]).await;
    let b = one(&admin, AGENT, &["rc_rs_b"]).await;
    let c = one(&admin, AGENT, &["rc_rs_c"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'rc_rs_op', md5(random()::text)) returning id::text",
        &[&p],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ('rc_rs_ch', 'standard', 'private', $1::uuid) returning id::text",
        &[&p],
    )
    .await;

    // 뿌리: 사람 P 가 A 를 부른 글(스레드 뿌리) + 뿌리 작업(원인 P).
    let root_msg = one(&admin, MSG, &[&ch, &p, ""]).await;
    let root = one(
        &admin,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id, cause_account_id, source_message_id) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, $2::uuid from g returning id::text",
        &[&ch, &root_msg, &a, &p],
    )
    .await;

    // D1 — 뿌리 스레드에서 A → B, 열린 의무. 셀 것.
    let m1 = one(&admin, MSG, &[&ch, &a, &root_msg]).await;
    let d1 = one(&admin, DELEGATION, &[&m1, &a, &ch, &root_msg]).await;
    exec(&admin, ITEM, &[&d1, &b, ""]).await;
    let child = one(&admin, CHILD, &[&ch, &root_msg, &root, &b, &d1]).await;
    // D2 — 같은 뿌리지만 다른 스레드의 위임. 세지 않는다.
    let other_thread = one(&admin, MSG, &[&ch, &p, ""]).await;
    let m2 = one(&admin, MSG, &[&ch, &a, &other_thread]).await;
    let d2 = one(&admin, DELEGATION, &[&m2, &a, &ch, &other_thread]).await;
    exec(&admin, ITEM, &[&d2, &c, ""]).await;
    one(&admin, CHILD, &[&ch, &root_msg, &root, &c, &d2]).await;
    // D3 — 뿌리 스레드지만 이미 닫힌 의무. 세지 않는다.
    let m3 = one(&admin, MSG, &[&ch, &a, &root_msg]).await;
    let d3 = one(&admin, DELEGATION, &[&m3, &a, &ch, &root_msg]).await;
    exec(&admin, ITEM, &[&d3, &c, "done"]).await;
    one(&admin, CHILD, &[&ch, &root_msg, &root, &c, &d3]).await;

    // 깨움 행: B 의 m1 열린 깨움(셈) · B 를 사람이 직접 부른 글(셈 밖) · C 의 m2 줄(다른 스레드 위임, 셈 밖).
    exec(&admin, WAKE, &[&b, &m1, ""]).await;
    let direct = one(&admin, MSG, &[&ch, &p, &root_msg]).await;
    exec(&admin, WAKE, &[&b, &direct, ""]).await;
    exec(&admin, WAKE, &[&c, &m2, ""]).await;
    // 임대: B 의 m1 원인(끊을 것) · B 의 사람 글 원인(판별 못 함 → skipped) · C 의 m2 원인(다른 스레드, 셈 밖).
    let l1 = one(&admin, LEASE, &[&b, &op, &m1, &ch, &root_msg]).await;
    one(&admin, LEASE, &[&b, &op, &direct, &ch, &root_msg]).await;
    one(&admin, LEASE, &[&c, &op, &m2, &ch, &other_thread]).await;

    let wire_b_m1: i64 = sqlx::query_scalar(
        "select wire_id from wake where account_id = $1::uuid and message_id = $2::uuid",
    )
    .bind(&b)
    .bind(&m1)
    .fetch_one(&admin)
    .await
    .unwrap();

    let mut conn = admin.acquire().await.unwrap();
    let t = tally(&mut conn, &root, &p)
        .await
        .unwrap()
        .expect("root row");
    assert!(t.allowed);
    assert_eq!(t.channel_id, ch);
    assert_eq!(t.thread_root_id, root_msg);
    assert_eq!(t.obligations, vec![format!("{d1}:{b}")]);
    assert_eq!(t.wakes, vec![wire_b_m1.to_string()]);
    assert_eq!(t.turns, vec![l1.clone()]);
    assert_eq!(t.skipped, 1);

    // 주체: 관리자는 된다, 지나가던 사람·에이전트는 거절로 읽는다(목록은 같다).
    assert!(tally(&mut conn, &root, &y).await.unwrap().unwrap().allowed);
    let denied = tally(&mut conn, &root, &x).await.unwrap().unwrap();
    assert!(!denied.allowed);
    assert_eq!(denied.obligations, t.obligations);
    assert!(!tally(&mut conn, &root, &a).await.unwrap().unwrap().allowed);
    // 하위 작업은 뿌리가 아니다.
    assert!(tally(&mut conn, &child, &p).await.unwrap().is_none());

    // 카드 [목적 닫기] — 뿌리만 닫히고 셈은 아무것도 고치지 않는다. 두 번째는 무동작.
    let card = one(&admin, MSG, &[&ch, &a, &root_msg]).await;
    assert!(
        !on_answer(&mut conn, &card, &root, OPTION_CLOSE, &p)
            .await
            .unwrap()
    );
    assert!(
        !on_answer(&mut conn, &card, &root, OPTION_CLOSE, &p)
            .await
            .unwrap()
    );
    let state: String = sqlx::query_scalar("select state from work where id = $1::uuid")
        .bind(&root)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(state, "canceled");
    let events: i64 = sqlx::query_scalar(
        "select count(*) from work_event where work_id = $1::uuid and kind = 'state' and payload->>'by' = 'stall_card'",
    )
    .bind(&root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(events, 1);
    let (open_items, child_open, unread, live): (i64, bool, i64, i64) = sqlx::query_as(
        "select (select count(*) from team_delegation_item where delegation_id = $1::uuid and outcome is null), \
                (select closed_at is null from work where id = $2::uuid), \
                (select count(*) from wake where account_id = $3::uuid and state in ('pending', 'delivered')), \
                (select count(*) from secret_turn_lease where agent_id = $3::uuid and ended_at is null)",
    )
    .bind(&d1)
    .bind(&child)
    .bind(&b)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((open_items, child_open, unread, live), (1, true, 2, 2));
    // 닫힌 뒤에도 셈은 같은 나무를 본다(on PR 이 같은 문장을 쓸 수 있게).
    let after = tally(&mut conn, &root, &p).await.unwrap().unwrap();
    assert_eq!(after.turns, vec![l1]);
}
