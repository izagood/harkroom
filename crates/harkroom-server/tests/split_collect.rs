//! F1b 하위 결과 모으기 — 자기 조각 둘이 **넘긴 쪽의 닫기로** 닫힐 때 조각마다가 아니라 마지막에 한 번만 깨어나는지
//! 실제 스키마에서 본다(깨우지 않고 닫는 길이 결과 글과 같은 판정을 지나는지 고정). 시간으로 닫던 자동 닫힘은 걷었다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//! 스위치 꺼짐·판정 표는 단위 시험이 본다(env 는 프로세스에서 한 번만 읽힌다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::delegate_gate::answer;
use harkroom_server::core::msg_post::PostState;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
    )
    .bind(&a.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

async fn done_wakes(pool: &PgPool, who: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from wake where account_id = $1::uuid and reason = 'delegation_done' and state <> 'canceled'",
    )
    .bind(who)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn quietly_closed_pieces_wake_the_parent_once() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 모두 같은 값을 쓴다.
    unsafe {
        std::env::set_var("HARKROOM_SPLIT_COLLECT", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: false,
    };
    let alice = mk(&pool, "sc-alice", "human").await;
    let me = agent(&pool, "sc-me", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('sc-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for _ in 0..2 {
        let args =
            json!({ "channelId": channel, "threadRootId": root, "body": "조각", "to": ["sc-me"] });
        let a = answer(&pool, Some(&st), &me, &args, None, None, false)
            .await
            .expect("answered");
        assert!(a.contains("delegationId"), "{a}");
    }
    let ids: Vec<(String, String)> = sqlx::query_as(
        "select id::text, message_id::text from team_delegation where thread_root_id = $1::uuid order by created_at, id",
    )
    .bind(&root)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);
    let before = done_wakes(&pool, &me.id).await;

    // 자동 닫힘은 없다 — 만든 지 25시간이 지나도 기한 스윕은 조각을 닫지 않고 깨우지도 않는다.
    sqlx::query(
        "update team_delegation set created_at = now() - interval '25 hours' where thread_root_id = $1::uuid",
    )
    .bind(&root)
    .execute(&pool)
    .await
    .unwrap();
    harkroom_server::loops::delegation_deadline::sweep(&pool, true)
        .await
        .unwrap();
    let outcome = |d: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "select outcome from team_delegation_item where delegation_id = $1::uuid",
            )
            .bind(d)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(outcome(ids[0].0.clone()).await, None);
    assert_eq!(outcome(ids[1].0.clone()).await, None);
    assert_eq!(done_wakes(&pool, &me.id).await, before);

    // 깨우지 않고 닫는 길은 넘긴 쪽이 스스로 닫기(`delegation.close`)다. 첫 조각만 닫으면 형제가 열려 있어 깨우지 않는다.
    let writes = harkroom_server::core::mcp::writes::McpWrites {
        delegation: Some(pool.clone()),
        ..Default::default()
    };
    let close = |d: String| {
        let (pool, writes, me, root) = (pool.clone(), &writes, me.clone(), root.clone());
        async move {
            let args = json!({ "threadRootId": root, "delegationId": d });
            harkroom_server::core::mcp::writes::answer(
                &pool,
                writes,
                &me,
                "delegation.close",
                &args,
                false,
                None,
                None,
            )
            .await
            .flatten()
            .expect("closed")
        }
    };
    let r = close(ids[0].0.clone()).await;
    assert_eq!(closed_count(&r), Some(1), "{r}");
    assert_eq!(outcome(ids[0].0.clone()).await.as_deref(), Some("closed"));
    assert_eq!(
        done_wakes(&pool, &me.id).await,
        before,
        "형제가 열려 있으면 깨우지 않는다"
    );

    // 마지막 조각도 닫는다 — 이때 한 번 깨우고, 그 위임 글에 두 조각의 표가 실린다.
    let r = close(ids[1].0.clone()).await;
    assert_eq!(closed_count(&r), Some(1), "{r}");
    assert_eq!(
        done_wakes(&pool, &me.id).await,
        before + 1,
        "마지막 조각에서 한 번"
    );
    let meta: Value = sqlx::query_scalar("select meta::jsonb from message where id = $1::uuid")
        .bind(&ids[1].1)
        .fetch_one(&pool)
        .await
        .unwrap();
    let c = &meta["splitCollect"];
    assert_eq!(c["state"], "collected", "{meta}");
    assert_eq!(c["pieces"].as_array().map(Vec::len), Some(2), "{meta}");
    let body = c["body"].as_str().unwrap();
    assert!(
        body.contains(&format!("harkroom://message/{}", ids[0].1)),
        "{body}"
    );
    assert!(body.contains("닫힘(delegator_close)"), "{body}");

    // 기한 스윕을 다시 돌려도 더 깨우지 않는다.
    harkroom_server::loops::delegation_deadline::sweep(&pool, true)
        .await
        .unwrap();
    assert_eq!(done_wakes(&pool, &me.id).await, before + 1);
}

/// N10c — 조각 둘이 **보고(message.report)로** 닫히는 길. 첫 보고는 깨우지 않고, 마지막 보고에서 한 번 깨우며,
/// 그 깨움 줄의 인박스 결말(`delegation`)에 조각별 표(`splitCollect`)가 실린다(N10a·N10b).
#[tokio::test]
async fn reported_pieces_wake_once_with_the_table_in_the_inbox() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 위 시험과 같은 값 — 어느 쪽이 먼저 읽어도 같다.
    unsafe {
        std::env::set_var("HARKROOM_SPLIT_COLLECT", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: false,
    };
    let alice = mk(&pool, "scr-alice", "human").await;
    let me = agent(&pool, "scr-me", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('scr-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for _ in 0..2 {
        let args =
            json!({ "channelId": channel, "threadRootId": root, "body": "조각", "to": ["scr-me"] });
        let a = answer(&pool, Some(&st), &me, &args, None, None, false)
            .await
            .expect("answered");
        assert!(a.contains("delegationId"), "{a}");
    }
    let ids: Vec<(String, String)> = sqlx::query_as(
        "select id::text, message_id::text from team_delegation where thread_root_id = $1::uuid order by created_at, id",
    )
    .bind(&root)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);
    let before = done_wakes(&pool, &me.id).await;
    let report = |cause: String, body: &'static str| {
        let args =
            json!({ "channelId": channel, "threadRootId": root, "body": body, "checks": ["봤다"] });
        let (st, me) = (&st, me.clone());
        async move {
            let out = harkroom_server::core::mcp::msg_post::answer_report(
                st,
                &me,
                &args,
                Some(&cause),
                None,
                // 원인(`cause`)은 오퍼레이터를 거친 요청에서만 쓰인다(`chain_cause`) — 그래야 그 조각만 닫힌다(F1a).
                true,
            )
            .await
            .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
        }
    };
    let outcome = |d: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "select outcome from team_delegation_item where delegation_id = $1::uuid",
            )
            .bind(&d)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    // 첫 조각 보고 — 그 조각만 닫히고 형제가 열려 있어 깨우지 않는다.
    report(ids[0].1.clone(), "첫 조각 끝").await;
    assert_eq!(outcome(ids[0].0.clone()).await.as_deref(), Some("reported"));
    assert_eq!(outcome(ids[1].0.clone()).await, None, "다른 조각은 그대로");
    assert_eq!(
        done_wakes(&pool, &me.id).await,
        before,
        "형제가 열려 있으면 깨우지 않는다"
    );

    // 마지막 조각 보고 — 한 번 깨우고, 그 깨움의 인박스 결말에 두 조각 표가 실린다.
    report(ids[1].1.clone(), "둘째 조각 끝").await;
    assert_eq!(
        done_wakes(&pool, &me.id).await,
        before + 1,
        "마지막 조각에서 한 번"
    );
    let rows = harkroom_server::core::inbox_list::list_inbox(
        &pool,
        &me.id,
        // 에이전트 깨움은 깨움 행에서 읽는다(E3-5 — 옮긴 inbox 줄은 지워진다).
        harkroom_server::core::inbox_list::InboxQuery::WakeOnly { unleased: false },
        false,
    )
    .await
    .unwrap();
    let wake: Value = rows
        .iter()
        .map(|r| serde_json::from_str::<Value>(&r.body).unwrap())
        .find(|v| v["reason"] == "delegation_done")
        .expect("delegation_done row");
    let c = &wake["delegation"]["splitCollect"];
    assert_eq!(c["state"], "collected", "{wake}");
    assert_eq!(c["pieces"].as_array().map(Vec::len), Some(2), "{wake}");
    let body = c["body"].as_str().unwrap();
    assert!(
        body.contains(&format!("harkroom://message/{}", ids[0].1)),
        "{body}"
    );
    assert_eq!(body.matches("| report |").count(), 2, "{body}");
}

/// MCP 답(`{"content":[{"type":"text","text":"{\"closed\":1}"}]}`)에서 안쪽 `closed` 수를 꺼낸다.
fn closed_count(r: &str) -> Option<i64> {
    let outer: Value = serde_json::from_str(r).ok()?;
    let text = outer["content"][0]["text"].as_str()?;
    let inner: Value = serde_json::from_str(text).ok()?;
    inner["closed"].as_i64()
}
