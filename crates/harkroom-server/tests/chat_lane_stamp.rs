//! CL-4b — 칸 물려받기 고침을 실제 Postgres 로 본다(`chat_lane::stamp_post`).
//! 위임 결과(작업 로그 칸 보고)·예약 줄로 깬 턴에서 사람에게 하는 말은 `human`, 같은 턴의 다른 글은 물려받은 `work`.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::chat_lane;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn say(
    pool: &PgPool,
    ch: &str,
    root: Option<&str>,
    author: &str,
    kind: &str,
    meta: Value,
) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .bind(kind)
    .bind(meta.to_string())
    .fetch_one(pool)
    .await
    .unwrap()
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

struct Post<'a> {
    author: &'a str,
    kind: &'a str,
    meta: Value,
    mentioned: Vec<String>,
    cause: &'a str,
}

/// 글을 넣고 같은 tx 에서 찍은 뒤 칸을 돌려준다.
async fn stamped(db: &PgPool, ch: &str, root: &str, p: Post<'_>) -> Option<String> {
    let id = say(db, ch, Some(root), p.author, p.kind, p.meta.clone()).await;
    let mut tx = db.begin().await.unwrap();
    chat_lane::stamp_post(
        &mut tx,
        &id,
        p.kind,
        &obj(p.meta),
        false,
        p.author,
        Some(root),
        &p.mentioned,
        Some(p.cause),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query_scalar("select lane from message where id = $1::uuid")
        .bind(&id)
        .fetch_one(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn post_addressing_a_human_is_human_whatever_woke_the_turn() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 프로세스에서 처음 읽을 때 정해진다 — 이 파일의 시험은 하나뿐이다.
    unsafe { std::env::set_var("HARKROOM_CHAT_LANE", "on") };
    chat_lane::enable_write();
    assert!(chat_lane::active());

    let db = PgPool::connect(&url).await.unwrap();
    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "cls_person").await;
    let lead = one(&db, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", "cls_lead").await;
    let worker = one(&db, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", "cls_worker").await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "chat-lane-stamp",
    )
    .await;

    // 사람 「켜」 → 관리자가 담당에게 위임(열린 위임) → 담당의 결과 보고(work, 원점 = 사람 글).
    let root = say(&db, &ch, None, &person, "user", json!({})).await;
    let deleg = say(
        &db,
        &ch,
        Some(&root),
        &lead,
        "user",
        json!({"kind": "delegation", "laneOrigin": {"lane": "human", "messageId": root}}),
    )
    .await;
    sqlx::query("update message set lane = 'work' where id = $1::uuid")
        .bind(&deleg)
        .execute(&db)
        .await
        .unwrap();
    let d: String = sqlx::query_scalar(
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
    )
    .bind(&deleg)
    .bind(&lead)
    .bind(&ch)
    .bind(&root)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&d)
        .bind(&worker)
        .execute(&db)
        .await
        .unwrap();

    // 담당의 끝 보고 — 위임자에게 가는 말이라 work(열린 담당).
    let worker_report = Post {
        author: &worker,
        kind: "user",
        meta: json!({"kind": "report"}),
        mentioned: vec![],
        cause: &deleg,
    };
    assert_eq!(
        stamped(&db, &ch, &root, worker_report).await.as_deref(),
        Some("work")
    );
    let report: String = sqlx::query_scalar(
        "select id::text from message where thread_root_id = $1::uuid and author_id = $2::uuid order by created_at desc limit 1",
    )
    .bind(&root)
    .bind(&worker)
    .fetch_one(&db)
    .await
    .unwrap();

    // 담당 보고(work)로 깬 관리자 턴.
    let cases = [
        // @사람 글 → human.
        ("user", json!({}), vec![person.clone()], "human"),
        // 같은 턴의 @ 없는 글 → 물려받은 work.
        ("user", json!({}), vec![], "work"),
        // 에이전트만 부른 글 → work.
        ("user", json!({}), vec![worker.clone()], "work"),
        // 사람 요청 사슬의 끝 보고(관리자) → human.
        ("user", json!({"kind": "report"}), vec![], "human"),
        ("user", json!({"objective": "done"}), vec![], "human"),
        // 기다림 선언은 끝 보고가 아니다 → work.
        ("user", json!({"objective": "waiting"}), vec![], "work"),
        // 진행 줄은 사람을 불러도 work.
        ("progress", json!({}), vec![person.clone()], "work"),
    ];
    for (kind, meta, mentioned, want) in cases {
        let got = stamped(
            &db,
            &ch,
            &root,
            Post {
                author: &lead,
                kind,
                meta: meta.clone(),
                mentioned: mentioned.clone(),
                cause: &report,
            },
        )
        .await;
        assert_eq!(got.as_deref(), Some(want), "{kind} {meta} {mentioned:?}");
    }

    // 예약 줄로 깬 턴 — 줄을 건 턴의 칸(work)을 잇지만 @사람 글은 human.
    let wake = say(
        &db,
        &ch,
        Some(&root),
        &worker,
        "wake",
        json!({"laneOrigin": {"lane": "work", "messageId": root}}),
    )
    .await;
    let at_person = Post {
        author: &worker,
        kind: "user",
        meta: json!({}),
        mentioned: vec![person.clone()],
        cause: &wake,
    };
    assert_eq!(
        stamped(&db, &ch, &root, at_person).await.as_deref(),
        Some("human")
    );
    let plain = Post {
        author: &worker,
        kind: "user",
        meta: json!({}),
        mentioned: vec![],
        cause: &wake,
    };
    assert_eq!(
        stamped(&db, &ch, &root, plain).await.as_deref(),
        Some("work")
    );
    // 열린 담당의 끝 보고는 예약으로 깬 턴에서도 work.
    let wreport = Post {
        author: &worker,
        kind: "user",
        meta: json!({"kind": "report"}),
        mentioned: vec![],
        cause: &wake,
    };
    assert_eq!(
        stamped(&db, &ch, &root, wreport).await.as_deref(),
        Some("work")
    );
}
