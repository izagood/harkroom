//! 턴이 서지 않은 위임(N4-2)을 실제 Postgres 로 본다 — 담당의 턴이 한 번도 서지 않으면
//! 못 잡힌 위임 감시가 위임자에게 알림 한 줄을 넣는다(작업 하나에 한 번). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! 프로세스 전역 설정(다시 부르기·목적 루프)을 켜므로 시험은 이 파일에 하나만 둔다.
use harkroom_server::core::delegation_recall as dr;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::objective_loop as ol;
use harkroom_server::core::objective_stall as os;
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn run(admin: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(admin).await.unwrap();
}

async fn count(admin: &PgPool, sql: &'static str, binds: &[&str]) -> i64 {
    let mut q = sqlx::query_scalar::<_, i64>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

const NOTICES: &str = "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid \
                       and reason = 'delegation_update' and state <> 'canceled'";
const EVENTS: &str = "select count(*) from work_event e join work w on w.id = e.work_id \
                      where w.delegation_id = $1::uuid and e.kind = 'loop.lead_notified'";

#[tokio::test]
async fn lead_is_told_once_when_no_turn_ever_starts_for_the_delegate() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let needed = [
        dr::RECALL_PRIVILEGES,
        dr::UNJUDGED_PRIVILEGES,
        os::LEAD_NOTICE_PRIVILEGES,
    ]
    .concat();
    let missing =
        harkroom_server::write::missing_in(&admin, &needed, os::LEAD_NOTICE_SEQUENCE_PRIVILEGES)
            .await
            .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["nt_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead = one(&admin, AGENT, &["nt_rs_lead"]).await;
    let delegate = one(&admin, AGENT, &["nt_rs_delegate"]).await;
    let busy = one(&admin, AGENT, &["nt_rs_busy"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["nt-rs", &human],
    )
    .await;
    for member in [&human, &lead, &delegate, &busy] {
        run(
            &admin,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, member],
        )
        .await;
    }
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    const CALL: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'do it', 'user', $3::uuid) returning id::text";
    const DELEGATION: &str = "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text";
    const ITEM: &str = "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)";
    // 위임 둘 — 하나는 담당의 턴이 서지 않고, 하나는 담당의 턴이 돌고 있다(살아 있는 임대).
    let call = one(&admin, CALL, &[&ch, &lead, &root]).await;
    let delegation = one(&admin, DELEGATION, &[&call, &lead, &ch, &root]).await;
    run(&admin, ITEM, &[&delegation, &delegate]).await;
    let call2 = one(&admin, CALL, &[&ch, &lead, &root]).await;
    let delegation2 = one(&admin, DELEGATION, &[&call2, &lead, &ch, &root]).await;
    run(&admin, ITEM, &[&delegation2, &busy]).await;
    let operator = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'nt', 'nt-rs-op') returning id::text",
        &[&human],
    )
    .await;
    run(
        &admin,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ('nt-rs-lease', $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes')",
        &[&busy, &operator, &call2, &ch, &root],
    )
    .await;
    // 위임이 설 때 작업 판이 세우는 하위 작업.
    for d in [&delegation, &delegation2] {
        let made = harkroom_server::core::work_shadow::delegation_created_with(&admin, d)
            .await
            .unwrap();
        assert_eq!(made, 1);
    }

    // 운영과 같은 꼴 — 감시 켬, 목적 루프는 on + 멈춤 + 위임자 알림.
    dr::enable(admin.clone());
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    ol::enable(admin.clone(), Some(st), true, true);

    // ① 갓 넘긴 위임 — 아직 기다린다.
    dr::sweep_unjudged().await;
    assert_eq!(count(&admin, NOTICES, &[&lead, &call]).await, 0);

    // ② 넘긴 지 11분이 지나도록 담당의 턴이 서지 않았다 → 위임자에게 알림 한 줄 + 알린 사건. 위임은 닫히지 않는다.
    const AGE: &str =
        "update team_delegation set created_at = now() - interval '11 minutes' where id = $1::uuid";
    run(&admin, AGE, &[&delegation]).await;
    run(&admin, AGE, &[&delegation2]).await;
    dr::sweep_unjudged().await;
    assert_eq!(count(&admin, NOTICES, &[&lead, &call]).await, 1);
    assert_eq!(count(&admin, EVENTS, &[&delegation]).await, 1);
    let payload: serde_json::Value = sqlx::query_scalar(
        "select e.payload from work_event e join work w on w.id = e.work_id \
          where w.delegation_id = $1::uuid and e.kind = 'loop.lead_notified'",
    )
    .bind(&delegation)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(payload["noTurn"], true);
    assert_eq!(payload["sent"], true);
    assert_eq!(payload["leadId"], lead.as_str());
    let (open, recalls, blocked): (bool, i32, bool) = sqlx::query_as(
        "select outcome is null, recall_count, recall_blocked_at is not null from team_delegation_item \
          where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
    )
    .bind(&delegation)
    .bind(&delegate)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(open && recalls == 0 && !blocked);
    // 담당의 턴이 돌고 있는 위임은 알리지 않는다.
    assert_eq!(count(&admin, NOTICES, &[&lead, &call2]).await, 0);
    assert_eq!(count(&admin, EVENTS, &[&delegation2]).await, 0);

    // ③ 다시 훑어도, 위임자가 알림을 읽은 뒤에도, 프로세스가 다시 떠도(사건이 정본) 한 번뿐이다.
    dr::sweep_unjudged().await;
    run(
        &admin,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid \
          and state in ('pending', 'delivered')",
        &[&lead, &call],
    )
    .await;
    dr::sweep_unjudged().await;
    assert_eq!(
        os::notify_lead_no_turn(&admin, &delegation, &delegate)
            .await
            .unwrap(),
        Some(false)
    );
    assert_eq!(count(&admin, NOTICES, &[&lead, &call]).await, 1);
    assert_eq!(count(&admin, EVENTS, &[&delegation]).await, 1);

    // ④ 남의 담당 이름으로는 닿지 않는다 — 그 위임에 그 담당의 열린 작업이 없으면 아무것도 하지 않는다.
    assert_eq!(
        os::notify_lead_no_turn(&admin, &delegation, &busy)
            .await
            .unwrap(),
        None
    );
}
