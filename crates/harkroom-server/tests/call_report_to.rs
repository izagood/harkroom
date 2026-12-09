//! P1 — `agent.call` 의 보고처가 위임 행(`team_delegation.report_to_*`)과 위임 글 `meta.delegation.reportTo` 에 적히는지를 실제 스키마에서 본다:
//! 인자(검사·앵커와 같으면 뺌·알리기 거절·칸 없는 서버 거절)와, 인자가 없을 때 원인 한 단계로 정하는 자동 결정
//! (다른 스레드의 사람 글 → 그 스레드 · 같은 스레드 → 없음 · 내 위임 글의 결말 → 물려받기 · 담당의 보고 → 그 보고가 닫은 부름의 값,
//! 보고처가 비었어도 그대로 · 아무것도 안 닫은 글 → 없음).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::call_report_to;
use harkroom_server::core::mcp::msg_post::answer_call;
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

async fn agent(pool: &PgPool, handle: &str, owner: &Account, online: bool) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    if online {
        sqlx::query(
            "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
        )
        .bind(&a.id)
        .execute(pool)
        .await
        .unwrap();
    }
    a
}

/// 도구 결과(`content[0].text`)의 안쪽 JSON.
fn inner(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// 위임 id → (보고처 채널, 보고처 스레드).
async fn report_to(pool: &PgPool, delegation: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as(
        "select report_to_channel_id::text, report_to_root_id::text from team_delegation where id = $1::uuid",
    )
    .bind(delegation)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 위임 id → 그 위임 글의 `meta.delegation.reportTo`.
async fn meta_report_to(pool: &PgPool, delegation: &str) -> Value {
    sqlx::query_scalar(
        "select coalesce(m.meta -> 'delegation' -> 'reportTo', 'null'::jsonb) from team_delegation d \
           join message m on m.id = d.message_id where d.id = $1::uuid",
    )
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

#[tokio::test]
async fn report_to_is_recorded_from_argument_or_cause() {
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
    let alice = mk(&pool, "rt-alice", "human").await;
    let me = agent(&pool, "rt-me", &alice, true).await;
    let _a = agent(&pool, "rt-a", &alice, true).await;
    let _b = agent(&pool, "rt-b", &alice, true).await;
    let _c = agent(&pool, "rt-c", &alice, true).await;
    let d_agent = agent(&pool, "rt-d", &alice, true).await;
    let e_agent = agent(&pool, "rt-e", &alice, true).await;
    let _f = agent(&pool, "rt-f", &alice, true).await;
    let _g = agent(&pool, "rt-g", &alice, true).await;
    let _h = agent(&pool, "rt-h", &alice, true).await;
    let i_agent = agent(&pool, "rt-i", &alice, true).await;
    let _j = agent(&pool, "rt-j", &alice, true).await;
    let k_agent = agent(&pool, "rt-k", &alice, true).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('rt-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // 작업 스레드(앵커)와 사람이 부른 다른 스레드(보고처 후보).
    let work = post(&pool, &channel, None, &alice.id).await;
    let task = post(&pool, &channel, None, &alice.id).await;
    let task_reply = post(&pool, &channel, Some(&task), &alice.id).await;
    let work_reply = post(&pool, &channel, Some(&work), &alice.id).await;
    let task2 = post(&pool, &channel, None, &alice.id).await;
    let side = post(&pool, &channel, None, &alice.id).await;
    let call_at = |root: String, extra: Value, cause: Option<String>| {
        let mut args = json!({ "channelId": channel, "threadRootId": root, "body": "해 줘" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (st, who) = (&st, me.clone());
        async move {
            answer_call(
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
            .expect("answered")
        }
    };
    let call = |extra: Value, cause: Option<String>| call_at(work.clone(), extra, cause);
    let rt = |root: &str| json!({ "channelId": channel, "threadRootId": root });

    // 칸을 쓸 수 있는지 확인되기 전 — 인자를 준 부름만 거절하고, 원인으로 정하는 자동 결정은 건너뛴다.
    assert!(!call_report_to::write_ready());
    let early = call(json!({ "to": ["rt-a"], "reportTo": rt(&task) }), None).await;
    assert!(early.contains("report_to_unavailable"), "{early}");
    let quiet = inner(&call(json!({ "to": ["rt-a"] }), Some(task_reply.clone())).await);
    let d = quiet["delegationId"].as_str().expect("delegation");
    assert_eq!(report_to(&pool, d).await, (None, None));

    call_report_to::enable_write();

    // 알리기에는 싣지 않는다 · 스레드 머리가 아니면 거절 · 자기 조각에는 싣지 않는다.
    let none = call(
        json!({ "to": ["rt-a"], "expect": "none", "reportTo": rt(&task) }),
        None,
    )
    .await;
    assert!(
        none.contains("bad_request") && none.contains("reportTo"),
        "{none}"
    );
    let not_head = call(json!({ "to": ["rt-a"], "reportTo": rt(&task_reply) }), None).await;
    assert!(not_head.contains("bad_report_to"), "{not_head}");
    let own = call(json!({ "to": ["rt-me"], "reportTo": rt(&task) }), None).await;
    assert!(
        own.contains("bad_request") && own.contains("reportTo"),
        "{own}"
    );

    // 인자 — 위임 행과 위임 글 meta 둘 다에 적힌다.
    let ok = inner(&call(json!({ "to": ["rt-a"], "reportTo": rt(&task) }), None).await);
    let d1 = ok["delegationId"].as_str().expect("delegation").to_owned();
    assert_eq!(
        report_to(&pool, &d1).await,
        (Some(channel.clone()), Some(task.clone()))
    );
    assert_eq!(meta_report_to(&pool, &d1).await, rt(&task));
    // 앵커와 같은 보고처는 싣지 않는다.
    let same = inner(&call(json!({ "to": ["rt-b"], "reportTo": rt(&work) }), None).await);
    let d = same["delegationId"].as_str().expect("delegation");
    assert_eq!(report_to(&pool, d).await, (None, None));
    assert_eq!(meta_report_to(&pool, d).await, Value::Null);

    // 자동 — 다른 스레드의 사람 글이 원인이면 그 스레드.
    let auto = inner(&call(json!({ "to": ["rt-c"] }), Some(task_reply.clone())).await);
    let d = auto["delegationId"].as_str().expect("delegation");
    assert_eq!(
        report_to(&pool, d).await,
        (Some(channel.clone()), Some(task.clone()))
    );
    // 같은 스레드의 사람 글이면 없음.
    let local = inner(&call(json!({ "to": ["rt-b"] }), Some(work_reply.clone())).await);
    let d = local["delegationId"].as_str().expect("delegation");
    assert_eq!(report_to(&pool, d).await, (None, None));
    // 내 위임 글의 결말로 깬 턴(원인 = 그 위임 글) — 그 부름의 보고처를 물려받는다.
    let d1_msg: String =
        sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
            .bind(&d1)
            .fetch_one(&pool)
            .await
            .unwrap();
    let inherit = inner(&call(json!({ "to": ["rt-b"] }), Some(d1_msg)).await);
    let d = inherit["delegationId"].as_str().expect("delegation");
    assert_eq!(
        report_to(&pool, d).await,
        (Some(channel.clone()), Some(task.clone()))
    );

    // 담당의 보고로 깬 턴 — 그 보고가 **닫은** 부름의 값을 쓴다. 같은 담당(rt-d)에게 보고처 없는 A 를 넘기고 그 보고가 A 를 닫은 뒤,
    // 다른 스레드 보고처를 단 B(열림, 더 최근)를 넘긴다. 예전에는 「보고처가 있는 가장 최근 부름」B 를 집었다.
    // (B 를 A 보다 먼저 닫지 않고 세우면 A 가 대체되므로, 실제 순서대로 A 가 닫힌 뒤 B 를 세운다.)
    let close_as = |delegation: String, delegate: String, by: String, outcome: &'static str| {
        let pool = pool.clone();
        async move {
            let n = sqlx::query(
                "update team_delegation_item set outcome = $4, closed_by_message_id = $3::uuid, closed_at = now() \
                  where delegation_id = $1::uuid and delegate_account_id = $2::uuid and outcome is null",
            )
            .bind(&delegation)
            .bind(&delegate)
            .bind(&by)
            .bind(outcome)
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected();
            assert_eq!(n, 1, "close {delegation}");
        }
    };
    let close =
        |delegation: String, by: String| close_as(delegation, d_agent.id.clone(), by, "reported");
    let id_of = |v: String| {
        inner(&v)["delegationId"]
            .as_str()
            .expect("delegation")
            .to_owned()
    };
    let msg_of = |delegation: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "select message_id::text from team_delegation where id = $1::uuid",
            )
            .bind(&delegation)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let a = inner(&call(json!({ "to": ["rt-d"] }), None).await);
    let a = a["delegationId"].as_str().expect("delegation").to_owned();
    assert_eq!(report_to(&pool, &a).await, (None, None));
    let report_a = post(&pool, &channel, Some(&work), &d_agent.id).await;
    close(a.clone(), report_a.clone()).await;
    let b = inner(&call(json!({ "to": ["rt-d"], "reportTo": rt(&task) }), None).await);
    let b = b["delegationId"].as_str().expect("delegation").to_owned();
    assert_eq!(
        report_to(&pool, &b).await,
        (Some(channel.clone()), Some(task.clone()))
    );
    let after_a = inner(&call(json!({ "to": ["rt-b"] }), Some(report_a)).await);
    let next_a = after_a["delegationId"]
        .as_str()
        .expect("delegation")
        .to_owned();
    assert_eq!(report_to(&pool, &next_a).await, (None, None));
    assert_eq!(meta_report_to(&pool, &next_a).await, Value::Null);
    // 번짐 — 그 부름의 결말로 깬 턴(원인 = 그 위임 글, ⓐ)도 비어 있는 값을 물려받는다.
    let next_a_msg: String =
        sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
            .bind(&next_a)
            .fetch_one(&pool)
            .await
            .unwrap();
    let spread = inner(&call(json!({ "to": ["rt-c"] }), Some(next_a_msg)).await);
    let d = spread["delegationId"].as_str().expect("delegation");
    assert_eq!(report_to(&pool, d).await, (None, None));
    // 담당이 아무것도 닫지 않은 글(진행 글 등)로 깬 턴 — 같은 담당의 열린 B 로 대신하지 않는다.
    let chatter = post(&pool, &channel, Some(&work), &d_agent.id).await;
    let loose = inner(&call(json!({ "to": ["rt-b"] }), Some(chatter)).await);
    let d = loose["delegationId"].as_str().expect("delegation");
    assert_eq!(report_to(&pool, d).await, (None, None));
    // B 를 닫은 보고로 깬 턴은 B 의 보고처를 물려받는다.
    let report_b = post(&pool, &channel, Some(&work), &d_agent.id).await;
    close(b.clone(), report_b.clone()).await;
    let after_b = inner(&call(json!({ "to": ["rt-b"] }), Some(report_b)).await);
    let d = after_b["delegationId"].as_str().expect("delegation");
    assert_eq!(
        report_to(&pool, d).await,
        (Some(channel.clone()), Some(task.clone()))
    );

    // ① 한 글이 여러 의무를 닫음 — 보고처가 갈리면 임의로 고르지 않고 비운다.
    let e = id_of(call(json!({ "to": ["rt-e"], "reportTo": rt(&task) }), None).await);
    let f = id_of(call(json!({ "to": ["rt-f"], "reportTo": rt(&task2) }), None).await);
    let both = post(&pool, &channel, Some(&work), &e_agent.id).await;
    let f_id: String = sqlx::query_scalar("select id::text from account where handle = 'rt-f'")
        .fetch_one(&pool)
        .await
        .unwrap();
    close_as(e, e_agent.id.clone(), both.clone(), "reported").await;
    close_as(f, f_id, both.clone(), "reported").await;
    let d = id_of(call(json!({ "to": ["rt-b"] }), Some(both)).await);
    assert_eq!(
        report_to(&pool, &d).await,
        (None, None),
        "split targets → none"
    );
    // 보고처가 같으면 그 값.
    let g = id_of(call(json!({ "to": ["rt-g"], "reportTo": rt(&task2) }), None).await);
    let h = id_of(call(json!({ "to": ["rt-h"], "reportTo": rt(&task2) }), None).await);
    let both2 = post(&pool, &channel, Some(&work), &e_agent.id).await;
    for (del, handle) in [(g, "rt-g"), (h, "rt-h")] {
        let who: String = sqlx::query_scalar("select id::text from account where handle = $1")
            .bind(handle)
            .fetch_one(&pool)
            .await
            .unwrap();
        close_as(del, who, both2.clone(), "reported").await;
    }
    let d = id_of(call(json!({ "to": ["rt-b"] }), Some(both2)).await);
    assert_eq!(
        report_to(&pool, &d).await,
        (Some(channel.clone()), Some(task2.clone())),
        "same target → that target"
    );

    // ② `expect: reply` 를 보통 답글이 닫은 의무 — 글 종류로 가르지 않고 그 보고처를 물려받는다.
    let r = id_of(
        call(
            json!({ "to": ["rt-i"], "expect": "reply", "reportTo": rt(&task) }),
            None,
        )
        .await,
    );
    let answer = post(&pool, &channel, Some(&work), &i_agent.id).await;
    close_as(r, i_agent.id.clone(), answer.clone(), "done").await;
    let d = id_of(call(json!({ "to": ["rt-b"] }), Some(answer)).await);
    assert_eq!(
        report_to(&pool, &d).await,
        (Some(channel.clone()), Some(task.clone())),
        "reply-closed obligation"
    );

    // ③ ⓐ(원인 = 위임 글) — 위임 글 id 일치만. 같은 담당에게 더 최근에 넘긴(다른 스레드, 보고처 있음) 위임이 있어도
    // 원인 위임의 빈 보고처를 그대로 쓴다.
    let x = id_of(call(json!({ "to": ["rt-j"] }), None).await);
    let _y = id_of(
        call_at(
            side.clone(),
            json!({ "to": ["rt-j"], "reportTo": rt(&task) }),
            None,
        )
        .await,
    );
    let x_msg = msg_of(x).await;
    let d = id_of(call(json!({ "to": ["rt-b"] }), Some(x_msg)).await);
    assert_eq!(
        report_to(&pool, &d).await,
        (None, None),
        "ⓐ matches the delegation message only"
    );

    // 대체된 의무의 보고 — 대체된 의무는 그 글로 닫히지 않으므로 비움이 기대값이다(진짜 보고처는 다음 판 B 안이 잇는다).
    let _k1 = id_of(call(json!({ "to": ["rt-k"], "reportTo": rt(&task) }), None).await);
    let _k2 = id_of(call(json!({ "to": ["rt-k"], "reportTo": rt(&task2) }), None).await);
    let late = post(&pool, &channel, Some(&work), &k_agent.id).await;
    let d = id_of(call(json!({ "to": ["rt-b"] }), Some(late)).await);
    assert_eq!(
        report_to(&pool, &d).await,
        (None, None),
        "superseded obligation's report → none"
    );
}
