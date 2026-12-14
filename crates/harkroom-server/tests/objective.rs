//! 끝 선언(`core::mcp::objective`, LP1)을 실제 Postgres 로 본다 — `done` 을 막는 것(안 끝난 하위 작업·열린 위임·관리자인 계획의
//! 안 끝난 단계)과 `objective.set` 이 남기는 작업 사건 한 줄. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::mcp::objective::{
    EVENT_DECLARED, OBJECTIVE_PRIVILEGES, Objective, OpenUnder, declare, open_under, refusal,
};
use harkroom_server::core::work::{NewWork, WORK_SEQUENCE_PRIVILEGES, create};
use harkroom_server::core::work_route::route_with;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

#[tokio::test]
async fn done_is_refused_while_something_is_open_and_set_leaves_one_event() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing =
        harkroom_server::write::missing_in(&w, OBJECTIVE_PRIVILEGES, WORK_SEQUENCE_PRIVILEGES)
            .await
            .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["obj_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["obj_rs_agent"]).await;
    let other = one(&admin, AGENT, &["obj_rs_other"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["obj-rs", &human],
    )
    .await;
    const ROOT: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text";
    let root = one(&admin, ROOT, &[&ch, &human]).await;

    // ① 맡은 작업이 없는 스레드 — 막는 것은 없고, 글 없는 선언은 남길 곳이 없다.
    assert_eq!(
        open_under(&w, &root, &agent).await.unwrap(),
        OpenUnder::default()
    );
    assert_eq!(
        declare(&w, &root, &agent, Objective::Done, None, None)
            .await
            .unwrap(),
        None
    );

    // ② 뿌리 작업이 서면 선언이 그 작업의 사건 한 줄로 남는다(상태는 그대로).
    let made = route_with(&w, &root, std::slice::from_ref(&agent))
        .await
        .unwrap();
    let work = made[0].0.clone();
    assert!(
        refusal(&w, &root, &agent, Objective::Done, None)
            .await
            .unwrap()
            .is_none()
    );
    let hit = declare(&w, &root, &agent, Objective::Waiting, None, None)
        .await
        .unwrap();
    assert_eq!(hit.as_deref(), Some(work.as_str()));
    let rows: Vec<String> = sqlx::query_scalar(
        "select payload::text from work_event where work_id = $1::uuid and kind = $2 order by id",
    )
    .bind(&work)
    .bind(EVENT_DECLARED)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    let p: Value = serde_json::from_str(&rows[0]).unwrap();
    assert_eq!(p["objective"], "waiting");
    let (state, closed): (String, bool) =
        sqlx::query_as("select state, closed_at is not null from work where id = $1::uuid")
            .bind(&work)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!((state.as_str(), closed), ("open", false));
    // 남의 선언은 이 작업에 닿지 않는다.
    assert_eq!(
        declare(&w, &root, &other, Objective::Done, None, None)
            .await
            .unwrap(),
        None
    );

    // ③ 아래에 안 끝난 작업 — `done` 거절, `waiting` 은 받는다. 닫히면 풀린다.
    let child = create(
        &w,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &root,
            parent_id: Some(&work),
            assignee_account_id: Some(&other),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap()
    .expect("child work");
    let o = open_under(&w, &root, &agent).await.unwrap();
    assert!(o.child_work && !o.sub_delegation && o.plan_steps == 0);
    let text = refusal(&w, &root, &agent, Objective::Done, None)
        .await
        .unwrap()
        .expect("refused");
    assert!(text.contains("objective_open"));
    assert!(
        refusal(&w, &root, &agent, Objective::Waiting, None)
            .await
            .unwrap()
            .is_none()
    );
    // 담당(하위 작업의 주인)에게는 위가 열려 있어도 막는 것이 아니다.
    assert_eq!(
        open_under(&w, &root, &other).await.unwrap(),
        OpenUnder::default()
    );
    sqlx::query("update work set state = 'done', closed_at = now() where id = $1::uuid")
        .bind(&child)
        .execute(&admin)
        .await
        .unwrap();
    assert!(!open_under(&w, &root, &agent).await.unwrap().any());

    // ④ 내가 넘긴 열린 위임 — 거절. 자기 조각(담당 = 위임자)과 결말이 난 줄은 세지 않는다.
    let team = one(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["obj rs", &human],
    )
    .await;
    let deleg_msg = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
        &[&ch, &agent, &root],
    )
    .await;
    let deleg = one(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &agent, &ch, &root],
    )
    .await;
    const ITEM: &str = "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)";
    sqlx::query(ITEM)
        .bind(&deleg)
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    assert!(!open_under(&w, &root, &agent).await.unwrap().sub_delegation);
    sqlx::query(ITEM)
        .bind(&deleg)
        .bind(&other)
        .execute(&admin)
        .await
        .unwrap();
    assert!(open_under(&w, &root, &agent).await.unwrap().sub_delegation);
    sqlx::query(
        "update team_delegation_item set outcome = 'reported', closed_at = now() \
          where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
    )
    .bind(&deleg)
    .bind(&other)
    .execute(&admin)
    .await
    .unwrap();
    assert!(!open_under(&w, &root, &agent).await.unwrap().sub_delegation);

    // ⑤ 내가 관리자인 계획의 안 끝난 단계 — 거절. 관리자가 남이면 세지 않는다.
    let doc = |manager: &str| {
        json!({ "goal": "g", "managerId": manager, "groups": [], "steps": [
            { "id": "s1", "title": "a", "state": "done" },
            { "id": "s2", "title": "b", "state": "active" },
            { "id": "s3", "title": "c", "state": "pending" },
        ]})
        .to_string()
    };
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&root)
    .bind(&ch)
    .bind(doc(&other))
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(open_under(&w, &root, &agent).await.unwrap().plan_steps, 0);
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&root)
        .bind(doc(&agent.to_uppercase()))
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(open_under(&w, &root, &agent).await.unwrap().plan_steps, 2);
    let text = refusal(&w, &root, &agent, Objective::Done, None)
        .await
        .unwrap()
        .expect("refused");
    assert!(text.contains("planSteps"));
}
