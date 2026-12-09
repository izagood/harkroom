//! F1c-pw2 — `agent.call` 의 부모 위임이 위임 행(`team_delegation.parent_delegation_id`)에 적히는지를 실제 스키마에서 본다:
//! 이 턴을 깨운 글 한 단계로 정한다(내가 열린 담당인 위임 글 → 그 위임 · 내가 넘긴 일의 결말(위임 글·그 부름을 닫은 보고)
//! → 그 부름의 부모 물려받기 ·
//! 그 밖 → 없음), 같은 스레드만, 칸을 쓸 수 있는지 확인되기 전에는 비운다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::answer_call;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{call_parent, call_report_to};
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

/// 도구 결과(`content[0].text`)의 안쪽 JSON 에서 위임 id.
fn delegation(result: &str) -> String {
    let v: Value = serde_json::from_str(result).unwrap();
    let inner: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
    inner["delegationId"]
        .as_str()
        .unwrap_or_else(|| panic!("no delegation: {result}"))
        .to_owned()
}

/// 위임 id → 부모 위임.
async fn parent(pool: &PgPool, delegation: &str) -> Option<String> {
    sqlx::query_scalar("select parent_delegation_id::text from team_delegation where id = $1::uuid")
        .bind(delegation)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn message_of(pool: &PgPool, delegation: &str) -> String {
    sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
        .bind(delegation)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn post(pool: &PgPool, channel: &str, root: Option<&str>, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `lead` 가 `root` 스레드에서 `to` 에게 넘긴 열린 위임 — (위임 글, 위임 id).
async fn given(pool: &PgPool, channel: &str, root: &str, lead: &str, to: &str) -> (String, String) {
    let msg = post(pool, channel, Some(root), lead).await;
    let id: String = sqlx::query_scalar(
        "insert into team_delegation \
           (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&id)
    .bind(to)
    .execute(pool)
    .await
    .unwrap();
    (msg, id)
}

#[tokio::test]
async fn parent_is_recorded_from_one_step_of_cause() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "cp-alice", "human").await;
    let me = agent(&pool, "cp-me", &alice).await;
    let a = agent(&pool, "cp-a", &alice).await;
    let _b = agent(&pool, "cp-b", &alice).await;
    let _a2 = agent(&pool, "cp-a2", &alice).await;
    let d = agent(&pool, "cp-d", &alice).await;
    let e = agent(&pool, "cp-e", &alice).await;
    let f = agent(&pool, "cp-f", &alice).await;
    let g = agent(&pool, "cp-g", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('cp-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // 작업 스레드(앵커)와 다른 스레드.
    let work = post(&pool, &channel, None, &alice.id).await;
    let other = post(&pool, &channel, None, &alice.id).await;
    // 내가 받은 일 — 작업 스레드의 것과 다른 스레드의 것.
    let (taken_msg, taken) = given(&pool, &channel, &work, &alice.id, &me.id).await;
    let (other_msg, _other_duty) = given(&pool, &channel, &other, &alice.id, &me.id).await;
    let human_reply = post(&pool, &channel, Some(&work), &alice.id).await;

    let call = |to: &'static str, cause: Option<String>| {
        let args =
            json!({ "channelId": channel, "threadRootId": work, "body": "해 줘", "to": [to] });
        let (st, who) = (&st, me.clone());
        async move {
            let out = answer_call(
                st,
                &who,
                &args,
                cause.as_deref(),
                None,
                cause.is_some(),
                true,
                false,
            )
            .await
            .expect("answered");
            delegation(&out)
        }
    };

    // 칸을 쓸 수 있는지 확인되기 전 — 받은 일이 원인이어도 비운다.
    assert!(!call_parent::write_ready());
    let early = call("cp-a", Some(taken_msg.clone())).await;
    assert_eq!(parent(&pool, &early).await, None);

    call_parent::enable_write();
    call_report_to::enable_write();

    // ① 원인이 내가 열린 담당인 위임 글 → 그 위임.
    let c1 = call("cp-a", Some(taken_msg.clone())).await;
    assert_eq!(parent(&pool, &c1).await, Some(taken.clone()));

    // ② 원인이 내가 넘긴 부름의 위임 글(결말 inbox 가 가리키는 글) → 그 부름의 부모를 물려받는다.
    let c1_msg = message_of(&pool, &c1).await;
    let c2 = call("cp-b", Some(c1_msg)).await;
    assert_eq!(parent(&pool, &c2).await, Some(taken.clone()));
    // ② 원인이 담당이 이 스레드에 쓴 답글이지만 아무것도 닫지 않았다 → 물려받지 않는다(예전에는 그 담당의 가장 최근 부름 c1 의 taken).
    let a_reply = post(&pool, &channel, Some(&work), &a.id).await;
    let c3 = call("cp-a2", Some(a_reply)).await;
    assert_eq!(parent(&pool, &c3).await, None);
    // ② 원인이 담당의 보고 → 그 보고가 **닫은** 부름의 부모. 같은 담당(cp-d)에게 부모 없는 d_early 를 넘기고 그 보고가 닫은 뒤,
    // 부모가 taken 인 d_late(열림, 더 최근)를 넘긴다 — 예전에는 담당이 같은 가장 최근 부름 d_late 를 집었다.
    let close_as = |delegation: String, delegate: String, by: String| {
        let pool = pool.clone();
        async move {
            let n = sqlx::query(
                "update team_delegation_item set outcome = 'reported', closed_by_message_id = $3::uuid, closed_at = now() \
                  where delegation_id = $1::uuid and delegate_account_id = $2::uuid and outcome is null",
            )
            .bind(&delegation)
            .bind(&delegate)
            .bind(&by)
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected();
            assert_eq!(n, 1, "close {delegation}");
        }
    };
    let close = |delegation: String, by: String| close_as(delegation, d.id.clone(), by);
    let d_early = call("cp-d", None).await;
    assert_eq!(parent(&pool, &d_early).await, None);
    let report_early = post(&pool, &channel, Some(&work), &d.id).await;
    close(d_early.clone(), report_early.clone()).await;
    let d_late = call("cp-d", Some(taken_msg.clone())).await;
    assert_eq!(parent(&pool, &d_late).await, Some(taken.clone()));
    let c3b = call("cp-a2", Some(report_early)).await;
    assert_eq!(parent(&pool, &c3b).await, None);
    // d_late 를 닫은 보고 → d_late 의 부모(taken).
    let report_late = post(&pool, &channel, Some(&work), &d.id).await;
    close(d_late.clone(), report_late.clone()).await;
    let c3c = call("cp-a2", Some(report_late)).await;
    assert_eq!(parent(&pool, &c3c).await, Some(taken.clone()));
    // ② 부모가 빈 부름을 물려받으면 빈 채다.
    let early_msg = message_of(&pool, &early).await;
    let c4 = call("cp-b", Some(early_msg)).await;
    assert_eq!(parent(&pool, &c4).await, None);

    // ③ 그 밖 — 같은 스레드의 사람 글 · 원인 없음 → 없음.
    let c5 = call("cp-b", Some(human_reply)).await;
    assert_eq!(parent(&pool, &c5).await, None);
    let c6 = call("cp-b", None).await;
    assert_eq!(parent(&pool, &c6).await, None);

    // 다른 스레드에서 받은 일은 부모로 적지 않는다(보고처가 함께 적히는 부름이어도).
    let c7 = call("cp-b", Some(other_msg)).await;
    assert_eq!(parent(&pool, &c7).await, None);

    // 한 글이 여러 부름을 닫음 — 부모가 갈리면(taken·없음) 비우고, 같으면(taken·taken) 그 값.
    let e1 = call("cp-e", Some(taken_msg.clone())).await;
    let f1 = call("cp-f", None).await;
    let g1 = call("cp-g", Some(taken_msg.clone())).await;
    assert_eq!(parent(&pool, &e1).await, Some(taken.clone()));
    assert_eq!(parent(&pool, &f1).await, None);
    let split = post(&pool, &channel, Some(&work), &e.id).await;
    close_as(e1.clone(), e.id.clone(), split.clone()).await;
    close_as(f1, f.id.clone(), split.clone()).await;
    let c9 = call("cp-a2", Some(split)).await;
    assert_eq!(parent(&pool, &c9).await, None, "split parents → none");
    let e2 = call("cp-e", Some(taken_msg.clone())).await;
    let same = post(&pool, &channel, Some(&work), &e.id).await;
    close_as(e2, e.id.clone(), same.clone()).await;
    close_as(g1, g.id.clone(), same.clone()).await;
    let c10 = call("cp-a2", Some(same)).await;
    assert_eq!(
        parent(&pool, &c10).await,
        Some(taken.clone()),
        "same parent → that parent"
    );

    // 받은 일이 닫히면 더는 부모가 아니다.
    sqlx::query(
        "update team_delegation_item set outcome = 'reported' where delegation_id = $1::uuid",
    )
    .bind(&taken)
    .execute(&pool)
    .await
    .unwrap();
    let c8 = call("cp-b", Some(taken_msg)).await;
    assert_eq!(parent(&pool, &c8).await, None);
    // 이미 적힌 부모는 그대로 남는다.
    assert_eq!(parent(&pool, &c1).await, Some(taken));
}
