//! 스레드 제목(마이그 250 `thread_title`)을 실제 Postgres 로 본다 — 에이전트는 한 번만 적고(고정), 사람이 고친 제목은
//! 덮어쓰고 비울 수 있으며, 바뀔 때마다 `thread.title.changed` 가 outbox 에 한 줄 선다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::thread_title::answer;
use harkroom_server::core::thread_title::{TitleRow, TitleWrite, write};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind],
    )
    .await;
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

fn payload(text: &str) -> Value {
    let v: Value = serde_json::from_str(text).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn events(pool: &PgPool, root: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from event_outbox where payload->>'type' = 'thread.title.changed' and payload->>'rootId' = $1",
    )
    .bind(root)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn agent_title_is_set_once_and_manual_overrides_and_clears() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 쓰기는 `THREAD_TITLE_PRIVILEGES` 만 가진 역할로(db-test-grants.sh 가 넘긴다 — 없으면 관리 연결).
    let wp = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let tag = &format!("{nanos:09}");
    let human = mk(&pool, &format!("tt_h_{tag}"), "human").await;
    let agent = mk(&pool, &format!("tt_a_{tag}"), "agent").await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'public') returning id::text",
        &[&format!("tt-{tag}")],
    )
    .await;
    for m in [&human.id, &agent.id] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(m)
        .execute(&pool)
        .await
        .unwrap();
    }
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[&ch, &human.id],
    )
    .await;

    // 사람 계정은 도구로 못 쓴다.
    let r = answer(
        &pool,
        Some(&wp),
        &human,
        &json!({ "threadRootId": root, "title": "x" }),
    )
    .await
    .unwrap();
    assert!(r.contains("agents_only"), "{r}");

    // 첫 적기 → 저장·이벤트 하나.
    let r = payload(
        &answer(
            &pool,
            Some(&wp),
            &agent,
            &json!({ "threadRootId": root, "title": " 창 제목\n구별 " }),
        )
        .await
        .unwrap(),
    );
    assert_eq!(r["already"], json!(false));
    assert_eq!(
        r["title"],
        json!({ "agent": "창 제목 구별", "manual": null })
    );
    assert_eq!(events(&pool, &root).await, 1);

    // 두 번째는 바꾸지 않는다(고정) — 이벤트도 없다.
    let r = payload(
        &answer(
            &pool,
            Some(&wp),
            &agent,
            &json!({ "threadRootId": root, "title": "다른 제목" }),
        )
        .await
        .unwrap(),
    );
    assert_eq!(r["already"], json!(true));
    assert_eq!(r["title"]["agent"], json!("창 제목 구별"));
    assert_eq!(events(&pool, &root).await, 1);

    // 사람이 고치면 manual 칸, 비우면 null 로 돌아가고 agent 칸은 남는다.
    let w = write(
        &wp,
        &human.id,
        &ch,
        &root,
        &TitleWrite::Manual(Some("내 제목".into())),
    )
    .await
    .unwrap();
    assert!(w.changed);
    assert_eq!(
        w.row,
        TitleRow {
            agent: Some("창 제목 구별".into()),
            manual: Some("내 제목".into())
        }
    );
    let same = write(
        &wp,
        &human.id,
        &ch,
        &root,
        &TitleWrite::Manual(Some("내 제목".into())),
    )
    .await
    .unwrap();
    assert!(!same.changed);
    let w = write(&wp, &human.id, &ch, &root, &TitleWrite::Manual(None))
        .await
        .unwrap();
    assert_eq!(
        w.row,
        TitleRow {
            agent: Some("창 제목 구별".into()),
            manual: None
        }
    );
    assert_eq!(events(&pool, &root).await, 3);

    // 답글에는 못 단다.
    let reply = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 're', 'user', $3::uuid) returning id::text",
        &[&ch, &human.id, &root],
    )
    .await;
    let r = answer(
        &pool,
        Some(&wp),
        &agent,
        &json!({ "threadRootId": reply, "title": "x" }),
    )
    .await
    .unwrap();
    assert!(r.contains("not_root"), "{r}");
}
