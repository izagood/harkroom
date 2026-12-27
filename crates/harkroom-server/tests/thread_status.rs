//! 스레드 상태 이모지 감시(`loops::thread_status`, P5)를 실제 Postgres 로 본다 — TS `refreshThreadStatus` 와 같은 행·이벤트인지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::loops::thread_status::refresh;
use serde_json::json;
use sqlx::PgPool;

async fn id(admin: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(admin)
        .await
        .unwrap()
}

async fn say(admin: &PgPool, ch: &str, root: Option<&str>, author: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, '{}') returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn row(admin: &PgPool, root: &str) -> Option<(String, String, Option<String>)> {
    sqlx::query_as(
        "select status, emoji, account_id::text from thread_status where root_id = $1::uuid",
    )
    .bind(root)
    .fetch_optional(admin)
    .await
    .unwrap()
}

async fn status_reactions(admin: &PgPool, root: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "select account_id::text, emoji from message_reaction where message_id = $1::uuid and source = 'status' order by emoji",
    )
    .bind(root)
    .fetch_all(admin)
    .await
    .unwrap()
}

async fn status_events(admin: &PgPool, root: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from event_outbox where event->>'type' = 'thread.status' and event->>'rootId' = $1",
    )
    .bind(root)
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn thread_status_like_ts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    // 감시는 `THREAD_STATUS_PRIVILEGES` 만 가진 역할로 쓴다(rustFrontDb.test.ts 가 넘긴다 — 없으면 관리 연결).
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "ts_rs_human").await;
    let agent = id(&admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", "ts_rs_agent").await;
    let ch = id(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "thread-status-rs",
    )
    .await;

    // 에이전트가 끼지 않은 스레드 — 상태가 없다(행·리액션·이벤트 없음).
    let quiet = say(&admin, &ch, None, &human, "user").await;
    assert_eq!(refresh(&w, &quiet).await.unwrap(), None);
    assert_eq!(row(&admin, &quiet).await, None);

    // 사람이 에이전트를 불렀다 → 👀(그 에이전트 이름).
    let root = say(&admin, &ch, None, &human, "user").await;
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
    )
    .bind(&agent)
    .bind(&root)
    .execute(&admin)
    .await
    .unwrap();
    let got = refresh(&w, &root)
        .await
        .unwrap()
        .expect("changed")
        .expect("set");
    assert_eq!(got["status"], "received");
    assert_eq!(got["emoji"], "👀");
    assert!(got["updatedAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        row(&admin, &root).await,
        Some(("received".into(), "👀".into(), Some(agent.clone())))
    );
    assert_eq!(
        status_reactions(&admin, &root).await,
        vec![(agent.clone(), "👀".to_string())]
    );
    assert_eq!(status_events(&admin, &root).await, 1);

    // 같은 사실로 다시 → 안 바뀜, 이벤트도 없다.
    assert_eq!(refresh(&w, &root).await.unwrap(), None);
    assert_eq!(status_events(&admin, &root).await, 1);

    // 살아 있는 에이전트의 진행 → 💬, 리액션은 갈아 끼운다.
    sqlx::query("insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '30 seconds')")
        .bind(&agent).execute(&admin).await.unwrap();
    say(&admin, &ch, Some(&root), &agent, "progress").await;
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "running");
    assert_eq!(
        status_reactions(&admin, &root).await,
        vec![(agent.clone(), "💬".to_string())]
    );

    // 러너가 죽었다(presence 만료) → 🚨.
    sqlx::query("update agent_presence set expires_at = now() - interval '1 second' where account_id = $1::uuid")
        .bind(&agent).execute(&admin).await.unwrap();
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "stuck");

    // 사람이 손으로 ✅ 를 먼저 달아 둔 뒤 에이전트가 답했다 → ✅ 상태, 손 리액션은 그대로 두고 상태 행은 새로 생기지 않는다(on conflict).
    sqlx::query("insert into message_reaction(message_id, account_id, emoji, source) values ($1::uuid, $2::uuid, '✅', 'user')")
        .bind(&root).bind(&agent).execute(&admin).await.unwrap();
    say(&admin, &ch, Some(&root), &agent, "user").await;
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "done");
    assert!(status_reactions(&admin, &root).await.is_empty());
    let user_rx: i64 = sqlx::query_scalar(
        "select count(*) from message_reaction where message_id = $1::uuid and source = 'user'",
    )
    .bind(&root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(user_rx, 1);

    // 다른 에이전트의 안 풀린 실패가 있으면 뒤에 선 멈춤이 그것을 가리지 않는다 → 🚨.
    let other = id(&admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", "ts_rs_other").await;
    let fail = say(&admin, &ch, Some(&root), &other, "user").await;
    mark_failure(&admin, &fail, None).await;
    let stop = say(&admin, &ch, Some(&root), &agent, "user").await;
    mark_failure(&admin, &stop, Some("canceled")).await;
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "stuck");
    // 그 실패가 풀리면 멈춤만 남는다 → `done` + 사유 `stopped`, 이모지 ⏹️.
    say(&admin, &ch, Some(&root), &other, "user").await;
    let got = refresh(&w, &root)
        .await
        .unwrap()
        .expect("changed")
        .expect("set");
    assert_eq!(
        (&got["status"], &got["emoji"], &got["reason"]),
        (&json!("done"), &json!("⏹️"), &json!("stopped"))
    );
    assert_eq!(
        status_reactions(&admin, &root).await,
        vec![(agent.clone(), "⏹️".to_string())]
    );
    // 멈춘 에이전트가 다시 말하면 보통의 끝남이다.
    say(&admin, &ch, Some(&root), &agent, "user").await;
    let got = refresh(&w, &root)
        .await
        .unwrap()
        .expect("changed")
        .expect("set");
    assert_eq!(
        (&got["status"], &got["emoji"]),
        (&json!("done"), &json!("✅"))
    );
}

async fn mark_failure(admin: &PgPool, id: &str, code: Option<&str>) {
    sqlx::query(
        "update message set meta = jsonb_build_object('kind', 'failure', 'failure', \
           jsonb_strip_nulls(jsonb_build_object('retryable', true, 'code', $2::text))) where id = $1::uuid",
    )
    .bind(id)
    .bind(code)
    .execute(admin)
    .await
    .unwrap();
}

/// 다른 채널의 스레드로 넘기고 보고처만 이 스레드로 둔 위임 — 넘긴 턴이 끝나도(마지막 말이 에이전트 답) ⏳ 이고,
/// 위임이 닫혀 위임 글의 `message.updated` 가 나가면 보고처도 다시 판정돼 ⏳ 가 풀린다. 보고처 없는 위임은 지금과 같다(✅).
#[tokio::test]
async fn report_to_delegation_waits_then_clears() {
    use harkroom_server::loops::thread_status::{Trigger, trigger_of};
    use serde_json::{Value, json};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(
        &w,
        harkroom_server::loops::thread_status::THREAD_STATUS_PRIVILEGES,
        harkroom_server::loops::thread_status::THREAD_STATUS_SEQUENCE_PRIVILEGES,
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");
    let agent_sql = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "rd_human").await;
    let lead = id(&admin, agent_sql, "rd_lead").await;
    let worker = id(&admin, agent_sql, "rd_worker").await;
    let ch_sql = "insert into channel(name, kind) values ($1, 'standard') returning id::text";
    let home = id(&admin, ch_sql, "rd-home").await;
    let away = id(&admin, ch_sql, "rd-away").await;

    // 위임 하나를 만든다 — 위임 글은 `away` 의 스레드 X 에, 보고처는 `report`(없으면 같은 스레드에서 끝남). (위임 id, 글 id, X).
    async fn delegate(
        admin: &PgPool,
        ch: &str,
        lead: &str,
        worker: &str,
        report: Option<(&str, &str)>,
    ) -> (String, String, String) {
        let x = say(admin, ch, None, lead, "user").await;
        let mut d = json!({ "to": ["rd_worker"], "open": [worker], "closeOn": "report" });
        if let Some((rc, rt)) = report {
            d["reportTo"] = json!({ "channelId": rc, "threadRootId": rt });
        }
        let msg: String = sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb) returning id::text",
        )
        .bind(ch)
        .bind(&x)
        .bind(lead)
        .bind(json!({ "kind": "delegation", "delegation": d }).to_string())
        .fetch_one(admin)
        .await
        .unwrap();
        let del: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                                         report_to_channel_id, report_to_root_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5::uuid, $6::uuid) returning id::text",
        )
        .bind(&msg)
        .bind(lead)
        .bind(ch)
        .bind(&x)
        .bind(report.map(|r| r.0))
        .bind(report.map(|r| r.1))
        .fetch_one(admin)
        .await
        .unwrap();
        sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
            .bind(&del)
            .bind(worker)
            .execute(admin)
            .await
            .unwrap();
        (del, msg, x)
    }

    // 사람이 `home` 에서 위임자를 불렀고, 위임자는 다른 채널로 넘긴 뒤 여기 답하고 턴을 끝냈다.
    let root = say(&admin, &home, None, &human, "user").await;
    say(&admin, &home, Some(&root), &lead, "user").await;
    let (del, msg, x) = delegate(&admin, &away, &lead, &worker, Some((&home, &root))).await;
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(
        row(&admin, &root).await,
        Some(("waiting".into(), "⏳".into(), Some(lead.clone())))
    );
    let reason: Option<String> =
        sqlx::query_scalar("select reason from thread_status where root_id = $1::uuid")
            .bind(&root)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(reason.as_deref(), Some(worker.as_str()));

    // 지운 위임 글은 열린 것으로 치지 않는다.
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&msg)
        .execute(&admin)
        .await
        .unwrap();
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "done");
    sqlx::query("update message set deleted_at = null where id = $1::uuid")
        .bind(&msg)
        .execute(&admin)
        .await
        .unwrap();
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root).await.unwrap().0, "waiting");

    // 담당이 보고해 의무가 닫혔다 — 닫는 길은 결말을 적고 위임 글의 열린 목록을 다시 써서 `message.updated` 를 낸다
    // (`turn_settle::sync_open`). 그 이벤트가 보고처 R 을 다시 판정하게 하고, R 은 열린 것이 없어 ✅ 다.
    sqlx::query(
        "update team_delegation_item set outcome = 'done', closed_at = now() where delegation_id = $1::uuid",
    )
    .bind(&del)
    .execute(&admin)
    .await
    .unwrap();
    let meta: Value = sqlx::query_scalar::<_, String>(
        "update message set meta = jsonb_set(meta, '{delegation,open}', '[]'::jsonb) where id = $1::uuid returning meta::text",
    )
    .bind(&msg)
    .fetch_one(&admin)
    .await
    .map(|t| serde_json::from_str(&t).unwrap())
    .unwrap();
    let ev = json!({ "type": "message.updated", "message": { "id": msg, "threadRootId": x, "meta": meta } });
    assert_eq!(
        trigger_of(&ev),
        Trigger::Roots(vec![x.clone(), root.clone()])
    );
    refresh(&w, &root).await.unwrap().expect("changed");
    assert_eq!(
        row(&admin, &root).await,
        Some(("done".into(), "✅".into(), Some(lead.clone())))
    );

    // 보고처 없는 위임(다른 스레드에서 끝남)은 이 스레드를 붙잡지 않는다 — 지금과 같다.
    let root2 = say(&admin, &home, None, &human, "user").await;
    say(&admin, &home, Some(&root2), &lead, "user").await;
    delegate(&admin, &away, &lead, &worker, None).await;
    refresh(&w, &root2).await.unwrap().expect("changed");
    assert_eq!(row(&admin, &root2).await.unwrap().0, "done");
}
