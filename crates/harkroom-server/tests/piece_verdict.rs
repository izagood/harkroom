//! PX5 조각 판정 — 넘긴 쪽만·닫힌 조각에만·재시도 1번·수락/버림 뒤 재판정 불가를 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 스위치 읽기는 단위 시험이 본다 —
//! 여기서는 스위치 값을 인자로 넘긴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::piece_verdict::answer_with;
use harkroom_server::core::piece_verdict::{
    Decided, PIECE_VERDICT_PRIVILEGES, Refusal, Verdict, decide_with,
};
use serde_json::{Value, json};
use sqlx::PgPool;

/// (조각, 판정, 재시도 수, 판정한 계정, 판정한 작업)
type Row = (String, String, i32, Option<String>, Option<String>);

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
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

/// 리더 `lead` 가 `assignee` 에게 넘긴 조각 하나(위임 + 하위 작업 행). 돌려주는 것은 조각 작업 id.
async fn piece(
    pool: &PgPool,
    channel: &str,
    root_msg: &str,
    parent: &str,
    lead: &str,
    assignee: &str,
    state: &str,
) -> String {
    let delegation: String = sqlx::query_scalar(
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $1::uuid, now() + interval '1 hour', 'delegate') returning id::text",
    )
    .bind(root_msg)
    .bind(lead)
    .bind(channel)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar(
        "insert into work (channel_id, thread_root_id, parent_id, root_id, assignee_account_id, requester_account_id, \
                           delegation_id, state, closed_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7::text, \
                 case when $7::text in ('done', 'failed', 'canceled') then now() end) returning id::text",
    )
    .bind(channel)
    .bind(root_msg)
    .bind(parent)
    .bind(assignee)
    .bind(lead)
    .bind(&delegation)
    .bind(state)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn leader_judges_closed_pieces_within_limits() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = account(&pool, "pv-alice", "human").await;
    let me = account(&pool, "pv-me", "agent").await;
    let other = account(&pool, "pv-other", "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('pv-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    // 리더의 뿌리 작업(`root_id = id`).
    let parent: String = sqlx::query_scalar(
        "insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id, state) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, 'running' from (select gen_random_uuid() as id) g \
         returning id::text",
    )
    .bind(&channel)
    .bind(&root)
    .bind(&me)
    .fetch_one(&pool)
    .await
    .unwrap();
    let done = piece(&pool, &channel, &root, &parent, &me, &me, "done").await;
    let failed = piece(&pool, &channel, &root, &parent, &me, &me, "failed").await;
    let open = piece(&pool, &channel, &root, &parent, &me, &me, "running").await;
    let theirs = piece(&pool, &channel, &root, &parent, &other, &me, "done").await;
    let rows = || async {
        sqlx::query_scalar::<_, i64>("select count(*) from work_verdict")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let go = |work: &str, who: &str, v: Verdict, on: bool| {
        let (pool, work, who, parent) = (
            pool.clone(),
            work.to_string(),
            who.to_string(),
            parent.clone(),
        );
        async move {
            decide_with(&pool, on, &who, &work, v, Some(&parent))
                .await
                .unwrap()
        }
    };

    // 스위치가 꺼져 있으면 아무것도 적지 않는다.
    assert_eq!(
        go(&done, &me, Verdict::Accept, false).await,
        Err(Refusal::Disabled)
    );
    // 승격은 조합이 생기기 전까지 거절이다.
    assert_eq!(
        go(&done, &me, Verdict::Promote, true).await,
        Err(Refusal::ComboUnimplemented)
    );
    // 열린 조각·남이 넘긴 조각·없는 조각·위임이 낳지 않은 작업(뿌리).
    assert_eq!(
        go(&open, &me, Verdict::Accept, true).await,
        Err(Refusal::NotClosed)
    );
    assert_eq!(
        go(&theirs, &me, Verdict::Accept, true).await,
        Err(Refusal::NotLeader)
    );
    assert_eq!(
        go(&done, &other, Verdict::Discard, true).await,
        Err(Refusal::NotLeader)
    );
    assert_eq!(
        go(&done, &alice, Verdict::Accept, true).await,
        Err(Refusal::NotLeader)
    );
    assert_eq!(
        go(&channel, &me, Verdict::Accept, true).await,
        Err(Refusal::NotFound)
    );
    assert_eq!(
        go(&parent, &me, Verdict::Accept, true).await,
        Err(Refusal::NotFound)
    );
    assert_eq!(rows().await, 0);

    // 수락은 끝이다.
    assert_eq!(
        go(&done, &me, Verdict::Accept, true).await,
        Ok(Decided {
            verdict: Verdict::Accept,
            retry_count: 0
        })
    );
    for v in [Verdict::Retry, Verdict::Discard, Verdict::Accept] {
        assert_eq!(
            go(&done, &me, v, true).await,
            Err(Refusal::AlreadyDecided),
            "{v:?}"
        );
    }

    // 재시도는 한 번 — 그 뒤에는 수락·버림만.
    assert_eq!(
        go(&failed, &me, Verdict::Retry, true).await,
        Ok(Decided {
            verdict: Verdict::Retry,
            retry_count: 1
        })
    );
    assert_eq!(
        go(&failed, &me, Verdict::Retry, true).await,
        Err(Refusal::RetryLimit)
    );
    assert_eq!(
        go(&failed, &other, Verdict::Discard, true).await,
        Err(Refusal::NotLeader)
    );
    assert_eq!(
        go(&failed, &me, Verdict::Discard, true).await,
        Ok(Decided {
            verdict: Verdict::Discard,
            retry_count: 1
        })
    );
    assert_eq!(
        go(&failed, &me, Verdict::Accept, true).await,
        Err(Refusal::AlreadyDecided)
    );

    let got: Vec<Row> = sqlx::query_as(
        "select work_id::text, verdict, retry_count, decided_by_account_id::text, decided_by_work_id::text \
           from work_verdict order by created_at, work_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(got.len(), 2, "{got:?}");
    let of = |id: &str| got.iter().find(|r| r.0 == id).expect("row").clone();
    assert_eq!(of(&done).1, "accept");
    assert_eq!(of(&failed).1, "discard");
    assert_eq!(of(&failed).2, 1);
    assert!(got.iter().all(|r| r.3.as_deref() == Some(me.as_str())));
    assert!(got.iter().all(|r| r.4.as_deref() == Some(parent.as_str())));

    // ── MCP `piece.verdict` — 쓰기 역할 풀로(권한 표가 맞는지도 같이 본다).
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&w, PIECE_VERDICT_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let acct = |id: &str, kind: &str| Account {
        id: id.to_string(),
        handle: "pv".into(),
        display_name: "pv".into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let call = |who: Account, on: bool, args: Value| {
        let (pool, w) = (pool.clone(), w.clone());
        async move {
            let text = answer_with(&pool, on.then_some(&w), &who, &args)
                .await
                .expect("answered");
            let v: Value = serde_json::from_str(&text).unwrap();
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        }
    };
    let t_done = piece(&pool, &channel, &root, &parent, &me, &me, "done").await;
    let t_theirs = piece(&pool, &channel, &root, &parent, &other, &me, "done").await;
    let t_done_delegation: String =
        sqlx::query_scalar("select delegation_id::text from work where id = $1::uuid")
            .bind(&t_done)
            .fetch_one(&pool)
            .await
            .unwrap();
    let t_theirs_delegation: String =
        sqlx::query_scalar("select delegation_id::text from work where id = $1::uuid")
            .bind(&t_theirs)
            .fetch_one(&pool)
            .await
            .unwrap();
    // 꺼져 있으면(쓰기 풀 없음) 거절만 — 사람은 그 앞에서 걸린다. 아무것도 적지 않는다.
    let v = call(
        acct(&me, "agent"),
        false,
        json!({"workId": t_done, "verdict": "accept"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "piece_verdict_disabled");
    let v = call(
        acct(&alice, "human"),
        true,
        json!({"workId": t_done, "verdict": "accept"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "agent_only");
    // 가리키는 칸은 하나만.
    let v = call(acct(&me, "agent"), true, json!({"verdict": "accept"})).await;
    assert_eq!(v["error"]["code"], "bad_request");
    // 남의 조각은 없는 조각과 같은 답이다 — 작업 id 로든 위임 id 로든.
    for args in [
        json!({"workId": t_theirs, "verdict": "accept"}),
        json!({"delegationId": t_theirs_delegation, "verdict": "accept"}),
        json!({"workId": channel, "verdict": "accept"}),
        json!({"delegationId": channel, "verdict": "accept"}),
    ] {
        let v = call(acct(&me, "agent"), true, args.clone()).await;
        assert_eq!(v["error"]["code"], "piece_not_found", "{args}");
    }
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"workId": t_done, "verdict": "promote"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "combo_unimplemented");
    assert_eq!(rows().await, 2, "거절은 줄을 남기지 않는다");
    // 위임 id 로 재시도 → 작업 id 로 수락.
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"delegationId": t_done_delegation, "verdict": "retry"}),
    )
    .await;
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["workId"], t_done.as_str());
    assert_eq!(v["retryCount"], 1);
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"workId": t_done, "verdict": "retry"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "retry_limit");
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"workId": t_done, "verdict": "accept"}),
    )
    .await;
    assert_eq!(
        (v["ok"].clone(), v["verdict"].clone()),
        (json!(true), json!("accept"))
    );
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"workId": t_done, "verdict": "discard"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "already_decided");
    assert_eq!(rows().await, 3);
    // 한 위임이 조각을 둘 낳았으면 작업 id 로 가리켜야 한다.
    sqlx::query(
        "insert into work (channel_id, thread_root_id, parent_id, root_id, assignee_account_id, requester_account_id, \
                           delegation_id, state, closed_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, 'done', now())",
    )
    .bind(&channel)
    .bind(&root)
    .bind(&parent)
    .bind(&other)
    .bind(&me)
    .bind(&t_done_delegation)
    .execute(&pool)
    .await
    .unwrap();
    let v = call(
        acct(&me, "agent"),
        true,
        json!({"delegationId": t_done_delegation, "verdict": "accept"}),
    )
    .await;
    assert_eq!(v["error"]["code"], "piece_ambiguous");
}
