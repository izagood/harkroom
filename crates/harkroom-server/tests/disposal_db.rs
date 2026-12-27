//! EC7 처분 유도(`disposal`)를 실제 Postgres 로 본다 — 처분 안 된 사람 말 셈(장부 근거·「결정 없음」 meta·사람 글만),
//! 글 뒤 장부 줄 쓰기(한 줄이 거절돼도 나머지는 쓴다)와 결과 칸, 뒤집기는 새 근거가 옛 근거보다 늦을 때만(security C2).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::disposal::{self, Disposal};
use harkroom_server::core::mcp::thread_decision::answer;
use harkroom_server::core::turn_principal::Side;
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

async fn channel(pool: &PgPool, name: &str, private: bool, members: &[&str]) -> String {
    let vis = if private { "private" } else { "public" };
    let ch = one(
        pool,
        "insert into channel(name, kind, visibility) values ($1, 'standard', $2) returning id::text",
        &[name, vis],
    )
    .await;
    for m in members {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(*m)
        .execute(pool)
        .await
        .unwrap();
    }
    ch
}

async fn say(
    pool: &PgPool,
    ch: &str,
    root: Option<&str>,
    by: &str,
    body: &str,
    meta: Value,
) -> String {
    sqlx::query_scalar::<_, String>(
        "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, $3, 'user', $4::uuid, $5::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(by)
    .bind(body)
    .bind(root)
    .bind(meta.to_string())
    .fetch_one(pool)
    .await
    .unwrap()
}

fn inner(text: &str) -> Value {
    let v: Value = serde_json::from_str(text).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn ok_resp() -> String {
    json!({ "content": [{ "type": "text", "text": json!({ "message": { "id": "x" } }).to_string() }] }).to_string()
}

#[tokio::test]
async fn disposal_counts_and_writes_after_post() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "ec7_h", "human").await;
    let a = mk(&read, "ec7_a", "agent").await;
    let ch = channel(&read, "ec7-pub", false, &[]).await;
    let root = say(&read, &ch, None, &h.id, "root", json!({})).await;
    let m1 = say(&read, &ch, Some(&root), &h.id, "push 금지", json!({})).await;
    let m2 = say(&read, &ch, Some(&root), &h.id, "고마워", json!({})).await;
    // 에이전트 글·자동화 글은 셈에 들지 않는다.
    say(&read, &ch, Some(&root), &a.id, "작업 중", json!({})).await;
    say(
        &read,
        &ch,
        Some(&root),
        &h.id,
        "자동",
        json!({ "automation": { "id": "x" } }),
    )
    .await;

    let (n, ids) = disposal::undisposed(&read, &root).await.unwrap();
    assert_eq!(n, 3, "root·m1·m2");
    assert_eq!(ids[0], m2, "새 것부터");

    // 「결정 없음」 meta 가 있는 글이 서면 그 id 는 처분된 것이다.
    say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        "답",
        json!({ "disposal": { "noDecision": [m2, root] } }),
    )
    .await;
    let (n, ids) = disposal::undisposed(&read, &root).await.unwrap();
    assert_eq!((n, ids.clone()), (1, vec![m1.clone()]));

    // 글 뒤 훅: 장부 줄 둘 중 하나는 거절(없는 근거) — 나머지는 쓰이고 결과에 줄마다 id·error 가 실린다.
    let args = json!({ "channelId": ch, "body": "x", "threadRootId": root, "decisions": [
        { "kind": "directive", "sourceMessageId": m1, "label": "push 금지" },
        { "kind": "decision", "sourceMessageId": "00000000-0000-4000-8000-00000000ffff", "label": "없음" },
    ]});
    let d: Disposal = disposal::parse(&args).unwrap();
    let out = disposal::after(&read, Some(&w), &a, Some(&root), &d, &Side::Off, ok_resp()).await;
    let v = inner(&out);
    assert!(v["decisions"][0]["id"].is_string(), "{v}");
    assert!(v["decisions"][1]["error"]["code"].is_string(), "{v}");
    assert!(v.get("undisposed").is_none(), "다 처분됐다: {v}");
    assert!(v.get("hints").is_none(), "{v}");

    // 새 사람 말이 오면 다음 답 결과에 수와 힌트가 실린다.
    let m3 = say(&read, &ch, Some(&root), &h.id, "머지는 관리자가", json!({})).await;
    let out = disposal::after(
        &read,
        Some(&w),
        &a,
        Some(&root),
        &Disposal::default(),
        &Side::Off,
        ok_resp(),
    )
    .await;
    let v = inner(&out);
    assert_eq!(v["undisposed"]["count"], 1);
    assert_eq!(v["undisposed"]["ids"][0], m3.as_str());
    assert!(
        v["hints"][0]
            .as_str()
            .unwrap()
            .contains("처분 안 된 사람 말 1개")
    );

    // 사람 계정의 글·거절 답에는 손대지 않는다.
    assert_eq!(
        disposal::after(&read, Some(&w), &h, Some(&root), &d, &Side::Off, ok_resp()).await,
        ok_resp()
    );

    // security C2 — 옛 근거(m3)로 새 근거(m1 보다 늦은 m3)의 줄을 뒤집지 못한다.
    let new_row = inner(
        &answer(
            &read,
            Some(&w),
            &a,
            &json!({ "threadRootId": root,
            "add": { "kind": "decision", "sourceMessageId": m3, "label": "관리자 머지" } }),
            &Side::Off,
        )
        .await
        .unwrap(),
    );
    let new_id = new_row["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{new_row}"))
        .to_owned();
    let back = inner(
        &answer(&read, Some(&w), &a, &json!({ "threadRootId": root,
            "add": { "kind": "decision", "sourceMessageId": m1, "label": "되돌림", "supersedes": [new_id] } }), &Side::Off)
        .await
        .unwrap(),
    );
    assert_eq!(back["error"]["code"], "supersede_not_newer", "{back}");
}
