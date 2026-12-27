//! 근거 없는 기다림 선언(V1, `core::mcp::objective`)을 실제 Postgres 로 본다 — 기다릴 대상 다섯(열린 카드·걸린 예약·넘긴 열린
//! 위임·아래 안 끝난 작업·열린 PR 감시)에 목적 루프의 두 근거(그 스레드에서 도는 다른 턴·안 읽힌 글)까지 하나라도 있으면 `waiting` 을 받고, 하나도 없으면 스위치가 켜졌을 때만 거절한다.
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
    let off = refusal_with(admin, root, agent, Objective::Waiting, None, false)
        .await
        .unwrap();
    assert!(off.is_none(), "꺼져 있으면 늘 받는다");
    match refusal_with(admin, root, agent, Objective::Waiting, None, true)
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
        wait_basis(&admin, &root, &agent, None).await.unwrap(),
        WaitBasis::default()
    );
    assert!(refused(&admin, &root, &agent).await);
    // `done` 은 이 스위치와 무관하다.
    assert!(
        refusal_with(&admin, &root, &agent, Objective::Done, None, true)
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
    let b = wait_basis(&admin, &root, &agent, None).await.unwrap();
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
    assert!(wait_basis(&admin, &root, &agent, None).await.unwrap().wake);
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
        wait_basis(&admin, &root, &agent, None)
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
    assert!(
        wait_basis(&admin, &root, &agent, None)
            .await
            .unwrap()
            .pr_watch
    );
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
    let child = mk(Some(mine.clone()), third.clone()).await;
    assert!(
        wait_basis(&admin, &root, &agent, None)
            .await
            .unwrap()
            .child_work
    );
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

    // ⑦ 글로만 물은 것은 근거가 아니다 — 물음이 담긴 글에 `waiting` 을 붙여 올렸어도 사람의 답을 기다리는 근거는 열린 카드뿐이다.
    one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, 'which one do you want?', 'user', $3::uuid, '{\"objective\":\"waiting\"}'::jsonb) returning id::text",
        &[&ch, &agent, &root],
    )
    .await;
    assert_eq!(
        wait_basis(&admin, &root, &agent, None).await.unwrap(),
        WaitBasis::default()
    );
    assert!(refused(&admin, &root, &agent).await);

    // ⑧ 그 스레드에서 도는 내 다른 턴 — 선언하는 턴 자신의 임대(원인 글이 같은 것)는 근거가 아니다. 끝나면 근거가 사라진다.
    let operator = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'wb', 'wb-token-hash') returning id::text",
        &[&human],
    )
    .await;
    const LEASE: &str = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ($6, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes') returning id::text";
    let cause_a = one(&admin, REPLY, &[&ch, &human, &root, "user", "{}"]).await;
    let cause_b = one(&admin, REPLY, &[&ch, &human, &root, "user", "{}"]).await;
    let lease_a = one(
        &admin,
        LEASE,
        &[&agent, &operator, &cause_a, &ch, &root, "wb-lease-a"],
    )
    .await;
    let on = |cause: Option<String>| {
        let (admin, root, agent) = (admin.clone(), root.clone(), agent.clone());
        async move {
            wait_basis(&admin, &root, &agent, cause.as_deref())
                .await
                .unwrap()
        }
    };
    // 내 턴 하나뿐 — 그 턴이 선언하면 근거 없음. 대문자 헤더도 같은 글이다.
    assert_eq!(on(Some(cause_a.clone())).await, WaitBasis::default());
    assert_eq!(on(Some(cause_a.to_uppercase())).await, WaitBasis::default());
    match refusal_with(
        &admin,
        &root,
        &agent,
        Objective::Waiting,
        Some(&cause_a),
        true,
    )
    .await
    .unwrap()
    {
        Some(text) => assert!(text.contains(CODE_NO_BASIS)),
        None => panic!("내 턴 하나뿐이면 거절"),
    }
    // 다른 턴(원인 글이 다르다)이 돌고 있으면 근거다.
    let lease_b = one(
        &admin,
        LEASE,
        &[&agent, &operator, &cause_b, &ch, &root, "wb-lease-b"],
    )
    .await;
    let b = on(Some(cause_a.clone())).await;
    assert!(b.live_turn && !b.unread, "{b:?}");
    assert!(
        refusal_with(
            &admin,
            &root,
            &agent,
            Objective::Waiting,
            Some(&cause_a),
            true
        )
        .await
        .unwrap()
        .is_none()
    );
    // 남의 턴·다른 스레드의 내 턴은 근거가 아니다.
    assert!(
        !wait_basis(&admin, &root, &third, None)
            .await
            .unwrap()
            .live_turn
    );
    assert!(
        !wait_basis(&admin, &elsewhere, &agent, None)
            .await
            .unwrap()
            .live_turn
    );
    run(
        &admin,
        "update secret_turn_lease set ended_at = now() where id = any($1::uuid[])",
        &[&format!("{{{lease_b}}}")],
    )
    .await;
    assert_eq!(on(Some(cause_a.clone())).await, WaitBasis::default());
    // 원인 글을 모르는 선언(오퍼레이터를 거치지 않았다)은 살아 있는 임대를 빼지 않는다.
    assert!(on(None).await.live_turn);
    run(
        &admin,
        "update secret_turn_lease set ended_at = now() where id = any($1::uuid[])",
        &[&format!("{{{lease_a}}}")],
    )
    .await;
    assert_eq!(on(None).await, WaitBasis::default());

    // ⑨ 내 열린 작업으로 라우팅됐는데 아직 안 읽힌 글 — 턴이 곧 뜬다. 선언하는 턴을 부른 글은 뺀다. 읽히면 근거가 사라진다.
    const ROUTED: &str = "insert into work_event(work_id, kind, payload) \
         values ($1::uuid, 'message.routed', jsonb_build_object('messageId', $2::text))";
    const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')";
    for m in [&cause_a, &cause_b] {
        run(&admin, ROUTED, &[&mine, m]).await;
    }
    run(&admin, WAKE, &[&agent, &cause_a]).await;
    // 안 읽힌 글이 이 턴을 부른 글 하나뿐이면 근거가 아니다.
    assert_eq!(on(Some(cause_a.clone())).await, WaitBasis::default());
    run(&admin, WAKE, &[&agent, &cause_b]).await;
    let b = on(Some(cause_a.clone())).await;
    assert!(b.unread && !b.live_turn, "{b:?}");
    assert!(
        refusal_with(
            &admin,
            &root,
            &agent,
            Objective::Waiting,
            Some(&cause_a),
            true
        )
        .await
        .unwrap()
        .is_none()
    );
    run(
        &admin,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid",
        &[&agent, &cause_b],
    )
    .await;
    assert_eq!(on(Some(cause_a.clone())).await, WaitBasis::default());
}
