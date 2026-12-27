//! 계획 닫기(EC8, `thread.plan.item` 의 `closed`)를 실제 Postgres 로 본다 — 근거 글이 턴 원인일 때만 닫히고, 닫힌 판은 다른 쓰기가
//! 닫힘 칸을 잇고, 처분 훑기·목적 다시 알림 상태가 닫힘을 읽고, 다시 열면 칸이 빠진다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::msg_post::PostState;
use harkroom_server::loops::plan_dispose::{DisposeState, sweep};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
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

fn agent_account(id: &str, handle: &str) -> harkroom_server::auth::Account {
    harkroom_server::auth::Account {
        id: id.into(),
        handle: handle.into(),
        display_name: handle.into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

/// 도구 결과(`content[0].text`)의 안쪽 JSON.
fn inner(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn code(result: &str) -> String {
    let v = inner(result);
    v["error"]["code"].as_str().unwrap_or_default().to_owned()
}

async fn doc_of(admin: &PgPool, root: &str) -> (i64, Value) {
    let (rev, doc): (i64, String) =
        sqlx::query_as("select rev::int8, doc::text from thread_plan where root_id = $1::uuid")
            .bind(root)
            .fetch_one(admin)
            .await
            .unwrap();
    (rev, serde_json::from_str(&doc).unwrap())
}

async fn closed_lines(admin: &PgPool, root: &str) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(
        "select (meta->'planClosedState')::text from message \
         where thread_root_id = $1::uuid and meta ? 'planClosedState' order by seq",
    )
    .bind(root)
    .fetch_all(admin)
    .await
    .unwrap();
    rows.iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[tokio::test]
async fn close_needs_the_turn_cause_and_carries_through_other_writes() {
    use harkroom_server::core::mcp::plan_close::answer;
    use harkroom_server::core::mcp::plan_write::answer_item;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let post = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: true,
    };
    let account = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let human = one(&admin, account, &["pc_h", "human"]).await;
    let manager = one(&admin, account, &["pc_m", "agent"]).await;
    let other = one(&admin, account, &["pc_o", "agent"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('plan-close-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    for who in [&human, &manager, &other] {
        run(
            &admin,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, who],
        )
        .await;
    }
    let msg = "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, $3, 'user', nullif($4, '')::uuid) returning id::text";
    let root = one(&admin, msg, &[&ch, &human, "plan", ""]).await;
    let cause = one(&admin, msg, &[&ch, &human, "이 계획 끝", &root]).await;
    let stray = one(&admin, msg, &[&ch, &human, "다른 말", &root]).await;
    let by_agent = one(&admin, msg, &[&ch, &manager, "에이전트 글", &root]).await;
    run(
        &admin,
        "insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)",
        &[
            &root,
            &ch,
            &json!({ "goal": "g", "managerId": manager, "groups": [], "steps": [
                { "id": "s1", "title": "a", "state": "pending", "assigneeId": manager, "links": [], "dependsOn": [] },
                { "id": "s2", "title": "b", "state": "done", "links": [], "dependsOn": [] },
            ] })
            .to_string(),
            &manager,
        ],
    )
    .await;
    let me = agent_account(&manager, "pc_m");
    let close = |who: harkroom_server::auth::Account, closed: Value| {
        let (admin, post, root) = (admin.clone(), post.clone(), root.clone());
        async move {
            answer(
                &admin,
                &post,
                &who,
                &json!({ "threadRootId": root, "type": "plan", "closed": closed }),
            )
            .await
            .expect("closed 갈래가 답한다")
        }
    };

    // 처분 훑기 — 닫기 전에는 s1 이 미처분이다.
    let undisposed = |admin: PgPool, root: String| async move {
        sweep(&admin, &mut DisposeState::new(true))
            .await
            .unwrap()
            .into_iter()
            .any(|e| e.thread_root_id.as_deref() == Some(root.as_str()))
    };
    assert!(
        undisposed(admin.clone(), root.clone()).await,
        "닫기 전 s1 은 미처분"
    );

    // 턴 임대가 없으면 근거가 원인이 아니다.
    let out = close(me.clone(), json!({ "sourceMessageId": cause })).await;
    assert_eq!(code(&out), "source_not_cause", "{out}");

    let operator = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'pc', 'pc-token-hash') returning id::text",
        &[&human],
    )
    .await;
    let lease = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ($6, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes') returning id::text";
    one(
        &admin,
        lease,
        &[&manager, &operator, &cause, &ch, &root, "pc-lease-1"],
    )
    .await;
    one(
        &admin,
        lease,
        &[&manager, &operator, &by_agent, &ch, &root, "pc-lease-2"],
    )
    .await;

    // 원인 아닌 사람 글 · 에이전트 글 · 관리자 아닌 에이전트 · 다른 칸 섞기 · 자동 진행 켜짐.
    let out = close(me.clone(), json!({ "sourceMessageId": stray })).await;
    assert_eq!(code(&out), "source_not_cause", "{out}");
    let out = close(me.clone(), json!({ "sourceMessageId": by_agent })).await;
    assert_eq!(code(&out), "invalid_source", "{out}");
    let out = close(
        agent_account(&other, "pc_o"),
        json!({ "sourceMessageId": cause }),
    )
    .await;
    assert_eq!(code(&out), "not_manager", "{out}");
    let out = answer(
        &admin,
        &post,
        &me,
        &json!({ "threadRootId": root, "type": "plan", "closed": { "sourceMessageId": cause }, "managerId": null }),
    )
    .await
    .unwrap();
    assert!(out.contains("closed_alone"), "{out}");
    run(
        &admin,
        "update thread_plan set auto_until = 's1' where root_id = $1::uuid",
        &[&root],
    )
    .await;
    let out = close(me.clone(), json!({ "sourceMessageId": cause })).await;
    assert_eq!(code(&out), "auto_on", "{out}");
    run(
        &admin,
        "update thread_plan set auto_until = null where root_id = $1::uuid",
        &[&root],
    )
    .await;
    let (rev0, doc) = doc_of(&admin, &root).await;
    assert!(doc.get("closed").is_none(), "거절은 아무것도 쓰지 않는다");

    // 닫기 — 칸·rev·시스템 줄.
    let out = close(me.clone(), json!({ "sourceMessageId": cause })).await;
    let v = inner(&out);
    assert_eq!(v["ok"], true, "{out}");
    assert_eq!(v["changed"], true);
    let (rev1, doc) = doc_of(&admin, &root).await;
    assert_eq!(rev1, rev0 + 1);
    assert_eq!(doc["closed"]["sourceMessageId"], cause.as_str());
    assert_eq!(doc["closed"]["by"], human.as_str());
    assert_eq!(doc["closed"]["closedBy"], manager.as_str());
    assert!(
        doc["closed"]["at"]
            .as_str()
            .is_some_and(|t| t.ends_with('Z'))
    );
    let lines = closed_lines(&admin, &root).await;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["closed"], true);
    assert_eq!(lines[0]["sourceMessageId"], cause.as_str());

    // 다시 닫아도 바뀌지 않는다.
    let v = inner(&close(me.clone(), json!({ "sourceMessageId": cause })).await);
    assert_eq!(v["changed"], false);
    assert_eq!(doc_of(&admin, &root).await.0, rev1);

    // 처분 훑기 — 닫힌 판에는 미처분이 없다.
    assert!(
        !undisposed(admin.clone(), root.clone()).await,
        "닫힌 판은 처분 대상이 아니다"
    );

    // 목적 다시 알림 상태 — 그 스레드 작업은 계획이 닫혔다고 읽는다.
    let work = one(
        &admin,
        "with n as (select gen_random_uuid() as id) \
         insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
        &[&ch, &root, &manager],
    )
    .await;
    let st = harkroom_server::core::objective_loop::peek(&admin, &work, &manager)
        .await
        .unwrap()
        .unwrap();
    assert!(st.plan_closed);
    assert_eq!(
        harkroom_server::core::objective_loop::plan(&st),
        Err(harkroom_server::core::objective_loop::Step::Skip(
            "plan_closed"
        ))
    );

    // 닫힌 판에서 자동 진행은 켜지지 않는다.
    let out = harkroom_server::core::mcp::plan_auto::answer(
        &admin,
        &post,
        &me,
        &json!({ "threadRootId": root, "type": "plan", "auto": { "until": "s1", "sourceMessageId": cause } }),
    )
    .await
    .unwrap();
    assert_eq!(code(&out), "plan_closed", "{out}");

    // 다른 쓰기(단계 고치기·입력에 섞은 closed)는 닫힘 칸을 앞 판 그대로 잇는다.
    let out = answer_item(
        &admin,
        &admin,
        Some(&post),
        &me,
        &json!({ "threadRootId": root, "id": "s1", "title": "a2" }),
    )
    .await
    .unwrap();
    assert!(out.contains(r#"\"ok\":true"#), "{out}");
    let (_, after) = doc_of(&admin, &root).await;
    assert_eq!(after["steps"][0]["title"], "a2");
    assert_eq!(after["closed"], doc["closed"], "item 쓰기가 닫힘을 잇는다");

    // 다시 열기 — 관리자 아닌 에이전트는 못 연다. 관리자는 근거 없이 연다.
    let out = close(agent_account(&other, "pc_o"), Value::Null).await;
    assert_eq!(code(&out), "not_manager", "{out}");
    let v = inner(&close(me.clone(), Value::Null).await);
    assert_eq!(v["ok"], true);
    assert_eq!(v["changed"], true);
    assert_eq!(v["closed"], Value::Null);
    let (_, doc) = doc_of(&admin, &root).await;
    assert!(doc.get("closed").is_none());
    let lines = closed_lines(&admin, &root).await;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["closed"], false);
    let v = inner(&close(me.clone(), Value::Null).await);
    assert_eq!(v["changed"], false, "열린 판을 다시 열면 그대로");
    assert!(
        undisposed(admin.clone(), root.clone()).await,
        "다시 열면 s1 이 다시 미처분"
    );
    let st = harkroom_server::core::objective_loop::peek(&admin, &work, &manager)
        .await
        .unwrap()
        .unwrap();
    assert!(!st.plan_closed);
    println!("plan_close: 닫기 근거·거절 코드·잇기·처분·목적 루프·다시 열기");
}
