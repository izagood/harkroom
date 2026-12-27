//! P2a D1 — 작업 범위 스레드 메모(마이그 250 `thread_work_note`)를 실제 Postgres 로 본다. 쪼개기 `on`·작업 메모 켬은 이 시험
//! 바이너리에만 건다(정적 스위치). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mcp::note::{answer, enable_work_note};
use harkroom_server::core::work_route::{Split, set_split};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

fn agent(id: &str) -> harkroom_server::auth::Account {
    harkroom_server::auth::Account {
        id: id.into(),
        handle: "tnw".into(),
        display_name: "tnw".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

#[tokio::test]
async fn work_note_is_per_work_and_falls_back_to_thread() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let tag = format!("tnw{}", std::process::id());
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[&format!("{tag}-h")],
    )
    .await;
    let bot = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[&format!("{tag}-a")],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[&format!("{tag}-ch")],
    )
    .await;
    for who in [&human, &bot] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(who)
        .execute(&admin)
        .await
        .unwrap();
    }
    let msg = |root: Option<String>| {
        let (admin, ch, human) = (admin.clone(), ch.clone(), human.clone());
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into message(channel_id, author_id, body, kind, thread_root_id) \
                 values ($1::uuid, $2::uuid, 'm', 'user', $3::uuid) returning id::text",
            )
            .bind(ch)
            .bind(human)
            .bind(root)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    let root = msg(None).await;
    let (cause1, cause2) = (msg(Some(root.clone())).await, msg(Some(root.clone())).await);
    // 같은 스레드의 두 작업 — 각 원인 글이 그 작업으로 라우팅됐다.
    let mut works = Vec::new();
    for cause in [&cause1, &cause2] {
        let w = one(
            &admin,
            "insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
             select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' \
               from (select gen_random_uuid() as id) g returning id::text",
            &[&ch, &root, &bot, &human],
        )
        .await;
        sqlx::query(
            "insert into work_event(work_id, kind, payload) values ($1::uuid, 'message.routed', jsonb_build_object('messageId', $2::text))",
        )
        .bind(&w)
        .bind(cause)
        .execute(&admin)
        .await
        .unwrap();
        works.push(w);
    }
    let me = agent(&bot);
    let call = |args: Value, cause: Option<String>| {
        let (admin, me) = (admin.clone(), me.clone());
        async move {
            let out = answer(
                &admin,
                &admin,
                &me,
                &args,
                cause.as_deref(),
                &harkroom_server::core::turn_principal::Side::Off,
            )
            .await
            .expect("rust 가 답한다");
            let v: Value = serde_json::from_str(&out).unwrap();
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        }
    };

    // ① 스위치 꺼짐 — 원인 글이 있어도 스레드 메모 하나(옛 동작). 답에 scope 칸이 없다.
    let r = call(
        json!({ "threadRootId": root, "body": "스레드", "ifUpdatedAt": null }),
        Some(cause1.clone()),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let r = call(json!({ "threadRootId": root }), Some(cause2.clone())).await;
    assert_eq!(r["note"]["body"], "스레드");
    assert!(r["note"].get("scope").is_none(), "{r}");

    set_split(Split::On);
    enable_work_note();

    // ② 켬 — 작업 메모가 없으면 스레드 메모로 떨어지고 scope=thread.
    let r = call(json!({ "threadRootId": root }), Some(cause1.clone())).await;
    assert_eq!(r["note"]["body"], "스레드");
    assert_eq!(r["note"]["scope"], "thread");
    let thread_at = r["note"]["updatedAt"].as_str().unwrap().to_string();

    // ③ 작업 1 이 쓴다 — 대조는 보여 준 판(스레드 메모)과. 스레드 메모는 그대로다.
    let r = call(
        json!({ "threadRootId": root, "body": "작업1", "ifUpdatedAt": thread_at }),
        Some(cause1.clone()),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let w1_at = r["updatedAt"].as_str().unwrap().to_string();
    let r = call(json!({ "threadRootId": root }), Some(cause1.clone())).await;
    assert_eq!(
        (r["note"]["body"].as_str(), r["note"]["scope"].as_str()),
        (Some("작업1"), Some("work"))
    );
    let r = call(json!({ "threadRootId": root }), Some(cause2.clone())).await;
    assert_eq!(
        (r["note"]["body"].as_str(), r["note"]["scope"].as_str()),
        (Some("스레드"), Some("thread"))
    );
    let kept: String = sqlx::query_scalar(
        "select body from thread_note where account_id = $1::uuid and thread_root_id = $2::uuid",
    )
    .bind(&bot)
    .bind(&root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(kept, "스레드");

    // ④ 낡은 판(스레드 메모 판)으로 다시 쓰면 conflict — 지금 판은 작업 메모다.
    let r = call(
        json!({ "threadRootId": root, "body": "x", "ifUpdatedAt": thread_at }),
        Some(cause1.clone()),
    )
    .await;
    assert_eq!(r["error"]["code"], "conflict", "{r}");
    assert_eq!(r["error"]["body"], "작업1");

    // ⑤ 작업 메모 지우기 — 스레드 메모가 다시 보인다.
    let r = call(
        json!({ "threadRootId": root, "body": null, "ifUpdatedAt": w1_at }),
        Some(cause1.clone()),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let r = call(json!({ "threadRootId": root }), Some(cause1.clone())).await;
    assert_eq!(
        (r["note"]["body"].as_str(), r["note"]["scope"].as_str()),
        (Some("스레드"), Some("thread"))
    );

    // ⑥ 원인 글이 없거나 라우팅 안 된 글이면 스레드 메모(scope 칸 없음).
    let r = call(json!({ "threadRootId": root }), None).await;
    assert!(r["note"].get("scope").is_none(), "{r}");
    let r = call(json!({ "threadRootId": root }), Some(root.clone())).await;
    assert!(r["note"].get("scope").is_none(), "{r}");

    // ⑦ 작업이 지워지면 그 작업 메모도 같이 간다(cascade).
    let r = call(
        json!({ "threadRootId": root, "body": "작업2", "ifUpdatedAt": thread_at }),
        Some(cause2.clone()),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    sqlx::query("delete from work where id = $1::uuid")
        .bind(&works[1])
        .execute(&admin)
        .await
        .unwrap();
    let n: i64 =
        sqlx::query_scalar("select count(*) from thread_work_note where work_id = $1::uuid")
            .bind(&works[1])
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(n, 0);
}
