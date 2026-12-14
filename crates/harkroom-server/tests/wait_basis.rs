//! 근거 없는 기다림 선언(V1, `core::mcp::objective`)을 실제 Postgres 로 본다 — 기다릴 대상 다섯(열린 카드·걸린 예약·넘긴 열린
//! 위임·아래 안 끝난 작업·열린 PR 감시)이 하나라도 있으면 `waiting` 을 받고, 하나도 없으면 스위치가 켜졌을 때만 거절한다.
//! 근거가 사라지면(카드 답·예약 발화·위임 결말·작업 닫힘·감시 끝) 다시 거절로 돌아온다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::mcp::objective::{
    CODE_NO_BASIS, Objective, WaitBasis, refusal_with, wait_basis,
};
use harkroom_server::core::work::{NewWork, create};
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

/// 스위치가 켜졌을 때 `waiting` 이 거절되는가.
async fn refused(admin: &PgPool, root: &str, agent: &str) -> bool {
    let off = refusal_with(admin, root, agent, Objective::Waiting, false)
        .await
        .unwrap();
    assert!(off.is_none(), "꺼져 있으면 늘 받는다");
    match refusal_with(admin, root, agent, Objective::Waiting, true)
        .await
        .unwrap()
    {
        Some(text) => {
            assert!(text.contains(CODE_NO_BASIS));
            true
        }
        None => false,
    }
}

#[tokio::test]
async fn waiting_needs_something_to_wait_on() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["wb_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["wb_rs_agent"]).await;
    let other = one(&admin, AGENT, &["wb_rs_other"]).await;
    // 아무 근거도 가진 적 없는 계정 — `other` 는 ② 에서 열린 카드를 세워 둔다.
    let third = one(&admin, AGENT, &["wb_rs_third"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["wb-rs", &human],
    )
    .await;
    const ROOT: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text";
    let root = one(&admin, ROOT, &[&ch, &human]).await;
    let elsewhere = one(&admin, ROOT, &[&ch, &human]).await;
    const REPLY: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, 'x', $4, $3::uuid, $5::jsonb) returning id::text";

    // ① 아무것도 없다 — 근거 없음, 켜졌으면 거절.
    assert_eq!(
        wait_basis(&admin, &root, &agent).await.unwrap(),
        WaitBasis::default()
    );
    assert!(refused(&admin, &root, &agent).await);
    // `done` 은 이 스위치와 무관하다.
    assert!(
        refusal_with(&admin, &root, &agent, Objective::Done, true)
            .await
            .unwrap()
            .is_none()
    );

    // ② 열린 카드 — 남의 카드·다른 스레드의 카드·권한 카드는 근거가 아니다. 답이 오면 근거가 사라진다.
    const ASK: &str = r#"{"kind":"ask","ask":{"options":[]}}"#;
    one(&admin, REPLY, &[&ch, &other, &root, "user", ASK]).await;
    one(&admin, REPLY, &[&ch, &agent, &elsewhere, "user", ASK]).await;
    one(
        &admin,
        REPLY,
        &[
            &ch,
            &agent,
            &root,
            "user",
            r#"{"kind":"ask","ask":{"options":[]},"permissionRequest":{}}"#,
        ],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);
    let card = one(&admin, REPLY, &[&ch, &agent, &root, "user", ASK]).await;
    let b = wait_basis(&admin, &root, &agent).await.unwrap();
    assert_eq!(
        b,
        WaitBasis {
            ask: true,
            ..Default::default()
        }
    );
    assert!(!refused(&admin, &root, &agent).await);
    run(
        &admin,
        "update message set meta = jsonb_set(meta, '{ask,answeredWith}', '\"a\"') where id = $1::uuid",
        &[&card],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);

    // ③ 걸린 예약 — 발화하면 근거가 사라진다.
    let line = one(&admin, REPLY, &[&ch, &agent, &root, "wake", "{}"]).await;
    run(
        &admin,
        "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '10 minutes')",
        &[&agent, &ch, &line],
    )
    .await;
    assert!(wait_basis(&admin, &root, &agent).await.unwrap().wake);
    assert!(!refused(&admin, &root, &agent).await);
    run(
        &admin,
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
        &[&agent],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);

    // ④ 넘긴 열린 위임 — 자기 조각은 근거가 아니다. 결말이 나면 근거가 사라진다.
    let team = one(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["wb rs", &human],
    )
    .await;
    let deleg_msg = one(&admin, REPLY, &[&ch, &agent, &root, "user", "{}"]).await;
    let deleg = one(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &agent, &ch, &root],
    )
    .await;
    const ITEM: &str = "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)";
    run(&admin, ITEM, &[&deleg, &agent]).await;
    assert!(refused(&admin, &root, &agent).await);
    run(&admin, ITEM, &[&deleg, &other]).await;
    assert!(
        wait_basis(&admin, &root, &agent)
            .await
            .unwrap()
            .sub_delegation
    );
    assert!(!refused(&admin, &root, &agent).await);
    run(
        &admin,
        "update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid",
        &[&deleg],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);

    // ⑤ 열린 PR 감시 — 남이 건 감시는 근거가 아니다. 감시가 끝나면 근거가 사라진다.
    let watch = one(
        &admin,
        "insert into pr_watch(repo, number, head, until, expires_at) \
         values ('o/wb-rs', 7, repeat('a', 40), 'merged', now() + interval '1 hour') returning id::text",
        &[],
    )
    .await;
    const SUB: &str = "insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)";
    run(&admin, SUB, &[&watch, &other, &ch, &root]).await;
    assert!(refused(&admin, &root, &agent).await);
    run(&admin, SUB, &[&watch, &agent, &ch, &root]).await;
    assert!(wait_basis(&admin, &root, &agent).await.unwrap().pr_watch);
    assert!(!refused(&admin, &root, &agent).await);
    run(
        &admin,
        "update pr_watch set state = 'done', ended_at = now() where id = $1::uuid",
        &[&watch],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);

    // ⑥ 내 열린 작업 아래 안 끝난 작업 — 닫히면 근거가 사라진다. 내 작업 하나만으로는 근거가 아니다.
    let mk = |parent: Option<String>, who: String| {
        let (admin, ch, root) = (admin.clone(), ch.clone(), root.clone());
        async move {
            create(
                &admin,
                &NewWork {
                    channel_id: &ch,
                    thread_root_id: &root,
                    parent_id: parent.as_deref(),
                    assignee_account_id: Some(&who),
                    title: "t",
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap()
            .expect("work")
        }
    };
    let mine = mk(None, agent.clone()).await;
    assert!(refused(&admin, &root, &agent).await);
    let child = mk(Some(mine), third.clone()).await;
    assert!(wait_basis(&admin, &root, &agent).await.unwrap().child_work);
    assert!(!refused(&admin, &root, &agent).await);
    // 아래 작업의 담당에게는 위 작업이 근거가 아니다.
    assert!(refused(&admin, &root, &third).await);
    run(
        &admin,
        "update work set state = 'done', closed_at = now() where id = $1::uuid",
        &[&child],
    )
    .await;
    assert!(refused(&admin, &root, &agent).await);
}
