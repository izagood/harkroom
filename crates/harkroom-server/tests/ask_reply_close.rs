//! 사람 글이 열린 선택 카드를 `replied` 로 닫는 길(`core::ask_reply_close`)을 실제 Postgres 로 본다 — **그 글이 카드 링크로 가리킨 카드만**
//! 닫고, 링크 없는 글(다른 일을 묻는 글)은 어느 카드도 닫지 않는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ask_reply_close::close_by_reply;
use serde_json::json;
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// 스레드 `root` 안의 사람 앞 선택 카드 하나.
async fn card(admin: &PgPool, ch: &str, agent: &str, root: &str) -> String {
    let meta = json!({
        "kind": "ask",
        "ask": {
            "to": { "kind": "human" },
            "prompt": "which",
            "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }],
        },
    })
    .to_string();
    one(
        admin,
        "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) values ($1::uuid, $2::uuid, 'q', 'user', $3::jsonb, $4::uuid) returning id::text",
        &[ch, agent, &meta, root],
    )
    .await
}

/// 사람 글 하나 — (id, seq).
async fn reply(admin: &PgPool, ch: &str, human: &str, root: &str, body: &str) -> (String, i64) {
    sqlx::query_as::<_, (String, i64)>(
        "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, $3, 'user', $4::uuid) returning id::text, seq::bigint",
    )
    .bind(ch)
    .bind(human)
    .bind(body)
    .bind(root)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn closed(admin: &PgPool, id: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as(
        "select meta->'ask'->>'closedReason', meta->'ask'->>'replyMessageId' from message where id = $1::uuid",
    )
    .bind(id)
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn only_a_reply_that_links_the_card_closes_it() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["arc_rs_human"],
    )
    .await;
    let agent = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["arc_rs_agent"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["arc-rs", &human],
    )
    .await;
    for member in [&human, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(member)
        .execute(&admin)
        .await
        .unwrap();
    }
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    let first = card(&admin, &ch, &agent, &root).await;
    let second = card(&admin, &ch, &agent, &root).await;

    // 1) 다른 일을 묻는 글(링크 없음) — 어느 카드도 닫지 않는다.
    let (q_id, q_seq) = reply(&admin, &ch, &human, &root, "@someone 이건 왜 필요해?").await;
    let mut conn = admin.acquire().await.unwrap();
    close_by_reply(
        &mut conn,
        &root,
        &ch,
        q_seq,
        &human,
        &q_id,
        "@someone 이건 왜 필요해?",
    )
    .await
    .unwrap();
    assert_eq!(closed(&admin, &first).await, (None, None));
    assert_eq!(closed(&admin, &second).await, (None, None));

    // 2) 첫 카드를 링크로 가리킨 글 — 그 카드만 `replied` 로 닫는다.
    let body = format!("harkroom://message/{first} 둘 다 아니고 C 로 해 줘");
    let (r_id, r_seq) = reply(&admin, &ch, &human, &root, &body).await;
    close_by_reply(&mut conn, &root, &ch, r_seq, &human, &r_id, &body)
        .await
        .unwrap();
    assert_eq!(
        closed(&admin, &first).await,
        (Some("replied".into()), Some(r_id.clone()))
    );
    assert_eq!(closed(&admin, &second).await, (None, None));

    // 3) 인용 안의 링크는 가리킨 것으로 치지 않는다.
    let quoted = format!("> harkroom://message/{second}\n위 글 말인데 왜 그래?");
    let (u_id, u_seq) = reply(&admin, &ch, &human, &root, &quoted).await;
    close_by_reply(&mut conn, &root, &ch, u_seq, &human, &u_id, &quoted)
        .await
        .unwrap();
    assert_eq!(closed(&admin, &second).await, (None, None));
}
