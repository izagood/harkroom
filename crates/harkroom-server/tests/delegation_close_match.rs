//! s333 — 결과 글(`message.report`)이 **어느** 열린 의무를 닫는지 실제 스키마에서 본다(`core/msg_post.rs` 의 `pick_closing`).
//! 한 스레드에 같은 담당의 의무가 둘일 때 한쪽 단계의 보고가 다른 쪽을 닫지 않고, 보통 글은 아무것도 닫지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer, answer_fail, answer_report};
use harkroom_server::core::msg_post::PostState;
use serde_json::json;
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
    a
}

/// 새 스레드 머리.
async fn thread(pool: &PgPool, channel: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(channel)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 열린 위임 하나(위임 글 + 의무 한 줄)를 세운다 — `step` 은 걸린 계획 단계.
async fn deleg(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    mate: &str,
    step: Option<&str>,
) -> String {
    let msg: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, '해 줘', 'user', $4::jsonb) returning id::text",
    )
    .bind(channel)
    .bind(lead)
    .bind(root)
    .bind(json!({ "kind": "delegation", "delegation": { "open": [] } }).to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let d: String = sqlx::query_scalar(
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5) returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .bind(step)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&d)
    .bind(mate)
    .execute(pool)
    .await
    .unwrap();
    d
}

async fn deleg_msg(pool: &PgPool, d: &str) -> String {
    sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
        .bind(d)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// (결말, 닫은 글 id, 대기 중 update 글 id).
async fn item(pool: &PgPool, d: &str) -> (Option<String>, Option<String>, Option<String>) {
    sqlx::query_as(
        "select outcome, closed_by_message_id::text, update_pending_message_id::text \
           from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(d)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn last_by(pool: &PgPool, root: &str, author: &str) -> String {
    sqlx::query_scalar(
        "select id::text from message where thread_root_id = $1::uuid and author_id = $2::uuid order by seq desc limit 1",
    )
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_result_post_closes_only_the_duty_it_answers() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_V2", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "dcm-alice", "human").await;
    let lead = agent(&pool, "dcm-lead", &alice).await;
    let mate = agent(&pool, "dcm-mate", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('dcm-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = channel.as_str();
    let (l, m) = (lead.id.as_str(), mate.id.as_str());
    // 담당의 결과 글 — `step` 은 `planStepId`, `cause` 는 이 턴을 깨운 글(오퍼레이터를 거친 요청의 원인 헤더).
    let report = |root: &str, step: Option<&str>, cause: Option<&str>| {
        let mut args = json!({ "channelId": channel, "threadRootId": root, "body": "끝냈다", "checks": ["봤다"] });
        if let Some(s) = step {
            args["planStepId"] = json!(s);
        }
        let (st, mate, pool, root, cause) = (
            &st,
            mate.clone(),
            &pool,
            root.to_owned(),
            cause.map(str::to_owned),
        );
        async move {
            let out = answer_report(st, &mate, &args, cause.as_deref(), None, cause.is_some())
                .await
                .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
            last_by(pool, &root, &mate.id).await
        }
    };
    let planned = |root: &str| {
        let (pool, root, channel, mate) =
            (&pool, root.to_owned(), channel.clone(), mate.id.clone());
        async move {
            sqlx::query(
                "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
            )
            .bind(&root)
            .bind(&channel)
            .bind(json!({ "goal": "g", "groups": [], "steps": [
                { "id": "s1", "title": "one", "state": "active", "assigneeId": mate },
                { "id": "s2", "title": "two", "state": "active", "assigneeId": mate },
                { "id": "s3", "title": "three", "state": "active", "assigneeId": mate },
            ]}))
            .execute(pool)
            .await
            .unwrap();
        }
    };

    // ① 한 스레드에 같은 담당의 의무 둘(s1·s2). s2 보고는 s2 의무만 닫는다.
    let r1 = thread(&pool, ch, &alice.id).await;
    planned(&r1).await;
    let d1 = deleg(&pool, ch, &r1, l, m, Some("s1")).await;
    let d2 = deleg(&pool, ch, &r1, l, m, Some("s2")).await;
    let m2 = report(&r1, Some("s2"), None).await;
    let i2 = item(&pool, &d2).await;
    assert_eq!((i2.0.as_deref(), i2.1), (Some("reported"), Some(m2)));
    assert_eq!(
        item(&pool, &d1).await.0,
        None,
        "다른 단계의 보고는 닫지 않는다"
    );
    // 보통 글은 아무것도 닫지 않는다.
    let args = json!({ "channelId": channel, "threadRootId": r1, "body": "하는 중이다" });
    let out = answer(&st, &mate, &args, None, None, false)
        .await
        .expect("posted");
    assert!(!out.contains("\"isError\":true"), "{out}");
    assert_eq!(item(&pool, &d1).await.0, None, "보통 글은 닫지 않는다");
    // 어느 의무의 단계도 아닌 보고(s3) — 열린 의무는 하나뿐이지만 닫지 않고, 넘긴 쪽에 갈 update 로만 적는다.
    let m3 = report(&r1, Some("s3"), None).await;
    let i1 = item(&pool, &d1).await;
    assert_eq!((i1.0, i1.2), (None, Some(m3)));
    // 그 단계의 보고가 오면 닫힌다.
    let m1 = report(&r1, Some("s1"), None).await;
    let i1 = item(&pool, &d1).await;
    assert_eq!((i1.0.as_deref(), i1.1), (Some("reported"), Some(m1)));

    // ② 단계에 안 걸린 의무 둘 — 단계도 위임 글도 못 대는 보고는 아무것도 닫지 않고, 위임 글에 단 답은 그 의무만 닫는다.
    let r2 = thread(&pool, ch, &alice.id).await;
    let da = deleg(&pool, ch, &r2, l, m, None).await;
    let db = deleg(&pool, ch, &r2, l, m, None).await;
    report(&r2, None, None).await;
    assert_eq!(item(&pool, &da).await.0, None);
    assert_eq!(item(&pool, &db).await.0, None);
    let cause = deleg_msg(&pool, &db).await;
    let mb = report(&r2, None, Some(&cause)).await;
    let ib = item(&pool, &db).await;
    assert_eq!((ib.0.as_deref(), ib.1), (Some("reported"), Some(mb)));
    assert_eq!(item(&pool, &da).await.0, None, "남은 의무는 열린 채다");
    // 열린 의무가 하나뿐이고 글이 단계를 가리키지 않으면 그것을 닫는다(예전 그대로).
    let ma = report(&r2, None, None).await;
    let ia = item(&pool, &da).await;
    assert_eq!((ia.0.as_deref(), ia.1), (Some("reported"), Some(ma)));

    // ③ s362 — 닫힌 다른 의무의 위임 글로 깬 턴. 닫힌 의무는 결말만 찍어 둔다(대체·보고 뒤).
    let close = |d: &str| {
        let (pool, d) = (&pool, d.to_owned());
        async move {
            sqlx::query(
                "update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid",
            )
            .bind(&d)
            .execute(pool)
            .await
            .unwrap();
        }
    };
    // 대체된 옛 위임(남이 넘긴 것)으로 깬 턴의 보고는 하나뿐인 새 의무를 닫지 않고 update 로만 간다.
    let r3 = thread(&pool, ch, &alice.id).await;
    let old = deleg(&pool, ch, &r3, l, m, None).await;
    close(&old).await;
    let new = deleg(&pool, ch, &r3, l, m, None).await;
    let old_msg = deleg_msg(&pool, &old).await;
    let mo = report(&r3, None, Some(&old_msg)).await;
    let inew = item(&pool, &new).await;
    assert_eq!(
        (inew.0, inew.2),
        (None, Some(mo)),
        "옛 위임의 보고는 새 의무를 닫지 않는다"
    );
    // 그 새 위임 글로 깬 턴의 보고는 닫는다.
    let new_msg = deleg_msg(&pool, &new).await;
    report(&r3, None, Some(&new_msg)).await;
    assert_eq!(item(&pool, &new).await.0.as_deref(), Some("reported"));

    // 자기 조각(넘긴 쪽 = 담당)이 닫힌 뒤 그 결말로 깬 턴: 러너의 실패 글(원인 헤더 없이 mentionId 만)은 위의 의무를 닫지 않는다.
    let r4 = thread(&pool, ch, &alice.id).await;
    let up = deleg(&pool, ch, &r4, l, m, None).await;
    let piece = deleg(&pool, ch, &r4, m, m, None).await;
    close(&piece).await;
    let piece_msg = deleg_msg(&pool, &piece).await;
    let fail = json!({ "channelId": channel, "threadRootId": r4, "body": "임대를 못 받았다", "retryable": true, "mentionId": piece_msg });
    let out = answer_fail(&st, &mate, &fail, None, None, true)
        .await
        .expect("failed post");
    assert!(!out.contains("\"isError\":true"), "{out}");
    assert_eq!(
        item(&pool, &up).await.0,
        None,
        "시작 못 한 턴의 실패가 위의 의무를 닫지 않는다"
    );
    // 같은 턴의 보고는 위의 의무의 정상 결말이다.
    let mu = report(&r4, None, Some(&piece_msg)).await;
    let iup = item(&pool, &up).await;
    assert_eq!((iup.0.as_deref(), iup.1), (Some("reported"), Some(mu)));

    // 내가 **넘긴** 일(담당이 남)의 위임 글로 깬 턴의 실패·보고는 예전처럼 하나뿐인 내 의무를 닫는다.
    let r5 = thread(&pool, ch, &alice.id).await;
    let mine = deleg(&pool, ch, &r5, l, m, None).await;
    let given = deleg(&pool, ch, &r5, m, l, None).await;
    close(&given).await;
    let given_msg = deleg_msg(&pool, &given).await;
    let fail = json!({ "channelId": channel, "threadRootId": r5, "body": "한도", "retryable": true, "mentionId": given_msg });
    answer_fail(&st, &mate, &fail, None, None, true)
        .await
        .expect("failed post");
    assert_eq!(item(&pool, &mine).await.0.as_deref(), Some("failed"));

    // s367 — 닫힌 자기 조각의 결말로 깬 턴인데 열린 조각이 남았다: 그 턴의 보고는 위의 의무도 남은 조각도 닫지 않는다
    // (단계가 같아도). 남은 조각은 자기 위임 글로 깬 턴이 닫고, 마지막 조각 뒤의 보고가 위의 의무를 닫는다.
    let r7 = thread(&pool, ch, &alice.id).await;
    planned(&r7).await;
    let up7 = deleg(&pool, ch, &r7, l, m, Some("s1")).await;
    let q1 = deleg(&pool, ch, &r7, m, m, Some("s1")).await;
    let q2 = deleg(&pool, ch, &r7, m, m, Some("s1")).await;
    close(&q1).await;
    let q1_msg = deleg_msg(&pool, &q1).await;
    for step in [None, Some("s1")] {
        let early = report(&r7, step, Some(&q1_msg)).await;
        let iup = item(&pool, &up7).await;
        assert_eq!(
            (iup.0, iup.2),
            (None, Some(early)),
            "조각이 남았는데 위의 의무가 닫혔다({step:?})"
        );
        assert_eq!(
            item(&pool, &q2).await.0,
            None,
            "남은 조각이 닫혔다({step:?})"
        );
    }
    // 남은 조각의 위임 글로 깬 턴의 보고는 그 조각만 닫는다(F1a 그대로).
    let q2_msg = deleg_msg(&pool, &q2).await;
    report(&r7, None, Some(&q2_msg)).await;
    assert_eq!(item(&pool, &q2).await.0.as_deref(), Some("reported"));
    assert_eq!(item(&pool, &up7).await.0, None);
    // 마지막 조각의 결말로 깬 턴의 보고 — 열린 조각이 없으니 위의 의무를 닫는다.
    let last = report(&r7, Some("s1"), Some(&q2_msg)).await;
    let iup = item(&pool, &up7).await;
    assert_eq!((iup.0.as_deref(), iup.1), (Some("reported"), Some(last)));

    // s245 W-B — 한도 대기 스위치(`HARKROOM_QUOTA_WAIT`)가 꺼져 있으면 키 상한·풀리는 때를 실은 실패도 지금처럼 닫고
    // 대기 줄·예약을 세우지 않는다(켜진 길은 `quota_wait.rs`).
    for extra in [
        json!({ "code": "provider_lane", "laneCode": "key_cap" }),
        json!({ "waitUntil": "2099-01-01T00:00:00+09:00" }),
    ] {
        let r6 = thread(&pool, ch, &alice.id).await;
        let d6 = deleg(&pool, ch, &r6, l, m, None).await;
        let mut fail =
            json!({ "channelId": channel, "threadRootId": r6, "body": "한도", "retryable": true });
        for (k, v) in extra.as_object().unwrap() {
            fail[k] = v.clone();
        }
        let out = answer_fail(&st, &mate, &fail, None, None, true)
            .await
            .expect("failed post");
        assert!(!out.contains("\"isError\":true"), "{out}");
        assert_eq!(
            item(&pool, &d6).await.0.as_deref(),
            Some("failed"),
            "{extra}"
        );
        let wakes: i64 = sqlx::query_scalar(
            "select count(*) from agent_wake k join message m on m.id = k.message_id where m.thread_root_id = $1::uuid",
        )
        .bind(&r6)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(wakes, 0, "{extra}");
    }
}
