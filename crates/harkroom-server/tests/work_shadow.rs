//! 위임 그림자(`core::work_shadow`, D1)를 실제 Postgres 로 본다 — 위임 → 부모·하위 작업 행(되풀이해도 한 번), 닫힘 → 상태·사건.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 쓰기는 `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 그 역할로 한다.
use harkroom_server::core::work_shadow::{
    EVENT_DELEGATION_CLOSED, RESYNC_SQL, delegation_closed_with, delegation_created_with,
    resync_closed_with,
};
use sqlx::PgPool;

/// 작업 행에서 시험이 읽는 칸.
type WorkRow = (Option<String>, Option<String>, String, bool, Option<String>);

async fn id(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

#[tokio::test]
async fn delegation_becomes_child_work_and_closes() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["work_shadow_rs_human"]).await;
    let lead = id(&admin, AGENT, &["work_shadow_rs_lead"]).await;
    let a = id(&admin, AGENT, &["work_shadow_rs_a"]).await;
    let b = id(&admin, AGENT, &["work_shadow_rs_b"]).await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["work-shadow-rs", &human],
    )
    .await;
    const MSG: &str = "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text";
    let root_msg = id(&admin, MSG, &[&ch, &human]).await;
    let deleg_msg = id(&admin, MSG, &[&ch, &lead]).await;
    let team = id(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["work shadow rs", &human],
    )
    .await;
    let deleg = id(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &lead, &ch, &root_msg],
    )
    .await;
    for d in [&a, &b] {
        sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
            .bind(&deleg)
            .bind(d)
            .execute(&admin)
            .await
            .unwrap();
    }

    // 위임 글에 원인 사람이 적혀 있다(서버가 글 tx 에서 찍는 칸).
    sqlx::query("update message set principal_account_id = $2::uuid where id = $1::uuid")
        .bind(&deleg_msg)
        .bind(&human)
        .execute(&admin)
        .await
        .unwrap();

    // 위임 → 위임자의 뿌리 작업 하나 + 담당마다 하위 작업(running). 되풀이해도 늘지 않는다.
    assert_eq!(delegation_created_with(&w, &deleg).await.unwrap(), 2);
    assert_eq!(delegation_created_with(&w, &deleg).await.unwrap(), 0);
    let rows: Vec<WorkRow> = sqlx::query_as(
        "select parent_id::text, assignee_account_id::text, state, due_at is not null, source_message_id::text \
           from work where thread_root_id = $1::uuid order by created_at, id",
    )
    .bind(&root_msg)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    let parents: Vec<_> = rows.iter().filter(|r| r.0.is_none()).collect();
    assert_eq!(parents.len(), 1);
    assert_eq!(parents[0].1.as_deref(), Some(lead.as_str()));
    assert_eq!(parents[0].4.as_deref(), Some(root_msg.as_str()));
    let kids: Vec<_> = rows.iter().filter(|r| r.0.is_some()).collect();
    assert_eq!(kids.len(), 2);
    for k in &kids {
        assert_eq!(k.2, "running");
        assert!(!k.3, "위임 기한은 걷었다(N9f) — 하위 작업에 기한이 없다");
        assert_eq!(k.4.as_deref(), Some(deleg_msg.as_str()));
    }
    // 하위 작업의 원인 사람은 부모 작업(여기서는 비어 있다)이 아니라 위임 글의 행에서 온다.
    let causes: Vec<(bool, Option<String>)> = sqlx::query_as(
        "select parent_id is null, cause_account_id::text from work where thread_root_id = $1::uuid",
    )
    .bind(&root_msg)
    .fetch_all(&admin)
    .await
    .unwrap();
    for (is_root, cause) in &causes {
        let want = if *is_root { None } else { Some(human.as_str()) };
        assert_eq!(cause.as_deref(), want, "{causes:?}");
    }
    let child_of = |who: String| {
        let admin = admin.clone();
        let deleg = deleg.clone();
        async move {
            sqlx::query_as::<_, (String, String, Option<String>)>(
                "select id::text, state, requester_account_id::text from work \
                  where delegation_id = $1::uuid and assignee_account_id = $2::uuid",
            )
            .bind(deleg)
            .bind(who)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    assert_eq!(child_of(a.clone()).await.2.as_deref(), Some(lead.as_str()));

    // 한 담당이 보고 → 그 하위 작업만 done + `delegation.closed` 사건. 되풀이는 아무것도 하지 않는다.
    assert_eq!(
        delegation_closed_with(&w, &deleg, Some(&a), "reported", None)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        delegation_closed_with(&w, &deleg, Some(&a), "reported", None)
            .await
            .unwrap(),
        0
    );
    let (a_work, a_state, _) = child_of(a.clone()).await;
    assert_eq!(a_state, "done");
    assert_eq!(child_of(b.clone()).await.1, "running");
    let ev: Vec<String> = sqlx::query_scalar(
        "select payload::text from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&a_work)
    .bind(EVENT_DELEGATION_CLOSED)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(ev.len(), 1);
    let p: serde_json::Value = serde_json::from_str(&ev[0]).unwrap();
    assert_eq!(p["outcome"], "reported");
    assert!(p["reason"].is_null());

    // 나머지는 자동 닫힘(담당 모름) → 아직 안 끝난 것만 canceled. 끝난 작업은 그대로.
    assert_eq!(
        delegation_closed_with(&w, &deleg, None, "closed", Some("max_age"))
            .await
            .unwrap(),
        1
    );
    assert_eq!(child_of(b.clone()).await.1, "canceled");
    assert_eq!(child_of(a.clone()).await.1, "done");
    // 모르는 결말은 아무것도 하지 않는다.
    assert_eq!(
        delegation_closed_with(&w, &deleg, None, "nope", None)
            .await
            .unwrap(),
        0
    );
}

/// FX2a — 닫힘 훅을 놓친 하위 작업: 의무는 닫혔는데 작업이 열려 있으면 맞춤이 그 결말대로 닫는다. 열린 의무·틈 안의 의무는 그대로.
#[tokio::test]
async fn resync_closes_children_whose_item_already_closed() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["work_resync_rs_human"]).await;
    let lead = id(&admin, AGENT, &["work_resync_rs_lead"]).await;
    let a = id(&admin, AGENT, &["work_resync_rs_a"]).await;
    let b = id(&admin, AGENT, &["work_resync_rs_b"]).await;
    let c = id(&admin, AGENT, &["work_resync_rs_c"]).await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["work-resync-rs", &human],
    )
    .await;
    const MSG: &str = "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text";
    let root_msg = id(&admin, MSG, &[&ch, &human]).await;
    let deleg_msg = id(&admin, MSG, &[&ch, &lead]).await;
    let team = id(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["work resync rs", &human],
    )
    .await;
    let deleg = id(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &lead, &ch, &root_msg],
    )
    .await;
    for d in [&a, &b, &c] {
        sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
            .bind(&deleg)
            .bind(d)
            .execute(&admin)
            .await
            .unwrap();
    }
    assert_eq!(delegation_created_with(&w, &deleg).await.unwrap(), 3);
    let state_of = |who: String| {
        let admin = admin.clone();
        let deleg = deleg.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(
                "select id::text, state from work where delegation_id = $1::uuid and assignee_account_id = $2::uuid",
            )
            .bind(deleg)
            .bind(who)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    // 의무가 다 열려 있으면 맞출 것이 없다. (다른 시험의 행이 섞일 수 있어 이 위임의 작업 상태로 본다.)
    resync_closed_with(&w, 60, 100).await.unwrap();
    for who in [&a, &b, &c] {
        assert_eq!(state_of(who.clone()).await.1, "running");
    }
    // a: 5분 전에 보고로 닫힘(훅을 놓쳤다) · b: 방금 무응답으로 닫힘(틈 안 — 훅이 돌 차례) · c: 열린 채.
    const CLOSE: &str = "update team_delegation_item set outcome = $3, closed_at = now() - make_interval(secs => $4::int) \
         where delegation_id = $1::uuid and delegate_account_id = $2::uuid";
    for (who, outcome, ago) in [(&a, "reported", 300), (&b, "timeout", 0)] {
        sqlx::query(CLOSE)
            .bind(&deleg)
            .bind(who)
            .bind(outcome)
            .bind(ago)
            .execute(&admin)
            .await
            .unwrap();
    }
    resync_closed_with(&w, 60, 100).await.unwrap();
    let (a_work, a_state) = state_of(a.clone()).await;
    assert_eq!(a_state, "done");
    assert_eq!(state_of(b.clone()).await.1, "running");
    assert_eq!(state_of(c.clone()).await.1, "running");
    // 사건에는 결말과 「뒤늦게 맞췄다」 표시가 실린다. 되풀이해도 한 번뿐이다.
    resync_closed_with(&w, 60, 100).await.unwrap();
    let ev: Vec<String> = sqlx::query_scalar(
        "select payload::text from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&a_work)
    .bind(EVENT_DELEGATION_CLOSED)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(ev.len(), 1);
    let p: serde_json::Value = serde_json::from_str(&ev[0]).unwrap();
    assert_eq!(
        (&p["outcome"], &p["resync"]),
        (&serde_json::json!("reported"), &serde_json::json!(true))
    );
    // 틈이 지나면 b 도 닫힌다(무응답 → failed). c 는 의무가 열려 있어 그대로.
    resync_closed_with(&w, 0, 100).await.unwrap();
    assert_eq!(state_of(b.clone()).await.1, "failed");
    assert_eq!(state_of(c.clone()).await.1, "running");
    // 훅이 닫은 작업의 사건에는 표시가 없다.
    assert_eq!(
        delegation_closed_with(&w, &deleg, Some(&c), "closed", Some("max_age"))
            .await
            .unwrap(),
        1
    );
    let (c_work, _) = state_of(c.clone()).await;
    let ev: String = sqlx::query_scalar(
        "select payload::text from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&c_work)
    .bind(EVENT_DELEGATION_CLOSED)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(
        serde_json::from_str::<serde_json::Value>(&ev)
            .unwrap()
            .get("resync")
            .is_none()
    );
    // N8g — 이미 끝난 상태인데 closed_at 만 빈 행(a 를 그렇게 만든다)은 맞춤 후보에 들지 않는다.
    // 들면 set_state 가 같은 상태라 아무것도 안 해 상한(100칸)을 영영 차지한다.
    sqlx::query("update work set closed_at = null where id = $1::uuid")
        .bind(&a_work)
        .execute(&admin)
        .await
        .unwrap();
    let picked: Vec<(String, String, String, Option<String>)> = sqlx::query_as(RESYNC_SQL)
        .bind(0)
        .bind(i64::MAX)
        .fetch_all(&w)
        .await
        .unwrap();
    assert!(!picked.iter().any(|(d, who, _, _)| *d == deleg && *who == a));
    resync_closed_with(&w, 0, 100).await.unwrap();
    assert_eq!(state_of(a.clone()).await.1, "done");
}
