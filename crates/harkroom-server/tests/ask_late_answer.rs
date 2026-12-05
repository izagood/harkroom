//! 닫힌 선택 카드에 늦게 온 답(`core::ask`)을 실제 Postgres 로 본다 — 「글로 답해 닫힌」(`replied`)·「보류한」(`held`) 카드만 늦은 답을 받고
//! (화면의 「그래도 고르기」), 그 밖의 닫힘(답하지 않기 `declined`·대체 `superseded`·만료 `expired`·사유 없는 옛 닫힘)은
//! 답을 적지 않고 물어본 쪽도 깨우지 않는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ask::{answer_with_option, hold_card};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// 사람 앞 선택 카드 하나 — `close` 는 `meta.ask` 에 얹을 닫힘 칸.
async fn card(admin: &PgPool, ch: &str, agent: &str, close: Value) -> String {
    let mut ask = json!({
        "to": { "kind": "human" },
        "prompt": "which",
        "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }],
    });
    for (k, v) in close.as_object().unwrap() {
        ask[k] = v.clone();
    }
    let meta = json!({ "kind": "ask", "ask": ask }).to_string();
    one(
        admin,
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'q', 'user', $3::jsonb) returning id::text",
        &[ch, agent, &meta],
    )
    .await
}

async fn answered_with(admin: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("select meta->'ask'->>'answeredWith' from message where id = $1::uuid")
        .bind(id)
        .fetch_one(admin)
        .await
        .unwrap()
}

async fn wakes(admin: &PgPool, agent: &str, id: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid and state <> 'canceled'",
    )
    .bind(agent)
    .bind(id)
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn only_a_card_closed_by_a_reply_takes_a_late_answer() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["la_rs_human"],
    )
    .await;
    let agent = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["la_rs_agent"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["la-rs", &human],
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

    // (이름, 닫힘 칸, 늦은 답을 받는가)
    let cases = [
        ("open", json!({}), true),
        (
            "replied",
            json!({ "closedAt": "2026-01-01T00:00:00Z", "closedBy": human, "closedReason": "replied" }),
            true,
        ),
        (
            "held",
            json!({ "closedAt": "2026-01-01T00:00:00Z", "closedBy": human, "closedReason": "held" }),
            true,
        ),
        (
            "declined",
            json!({ "closedAt": "2026-01-01T00:00:00Z", "closedBy": human, "closedReason": "declined" }),
            false,
        ),
        (
            "superseded",
            json!({ "closedAt": "2026-01-01T00:00:00Z", "closedReason": "superseded" }),
            false,
        ),
        (
            "expired",
            json!({ "closedAt": "2026-01-01T00:00:00Z", "closedReason": "expired" }),
            false,
        ),
        // 사유 칸이 생기기 전에 닫힌 옛 카드 — 화면은 「답하지 않기」로 읽는다.
        (
            "closed_no_reason",
            json!({ "closedAt": "2026-01-01T00:00:00Z" }),
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, close, takes) in cases {
        let id = card(&admin, &ch, &agent, close).await;
        let mut conn = admin.acquire().await.unwrap();
        let wrote = answer_with_option(&admin, &mut conn, &id, &human, "a")
            .await
            .unwrap();
        let answer = answered_with(&admin, &id).await;
        let woke = wakes(&admin, &agent, &id).await;
        eprintln!("late answer: {name} wrote={wrote} answeredWith={answer:?} wakes={woke}");
        if wrote != takes || answer.is_some() != takes || (woke > 0) != takes {
            wrong.push(format!(
                "{name}: wrote={wrote} answeredWith={answer:?} wakes={woke} (expected takes={takes})"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // 보류로 닫기 — 사람만, 사람 앞 보통 카드에만. 닫히면 물어본 쪽이 한 번 깨고, 그 뒤 늦은 답도 받는다.
    let reason = |id: String| {
        let admin = admin.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "select meta->'ask'->>'closedReason' from message where id = $1::uuid",
            )
            .bind(id)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    let mut conn = admin.acquire().await.unwrap();
    let id = card(&admin, &ch, &agent, json!({})).await;
    assert!(!hold_card(&admin, &mut conn, &id, &agent).await.unwrap());
    assert_eq!(reason(id.clone()).await, None);
    assert!(hold_card(&admin, &mut conn, &id, &human).await.unwrap());
    assert_eq!(reason(id.clone()).await.as_deref(), Some("held"));
    assert_eq!(wakes(&admin, &agent, &id).await, 1);
    // 이미 보류한 카드를 다시 보류하면 닫기 길이 늘 그렇듯 지금 글을 그대로 돌려준다 — 다시 쓰지도 다시 깨우지도 않는다.
    assert!(hold_card(&admin, &mut conn, &id, &human).await.unwrap());
    assert_eq!(reason(id.clone()).await.as_deref(), Some("held"));
    assert_eq!(wakes(&admin, &agent, &id).await, 1);
    assert!(
        answer_with_option(&admin, &mut conn, &id, &human, "b")
            .await
            .unwrap()
    );
    assert_eq!(answered_with(&admin, &id).await.as_deref(), Some("b"));

    // 에이전트 앞 카드는 보류할 수 없다.
    let to_agent = card(
        &admin,
        &ch,
        &agent,
        json!({ "to": { "kind": "account", "accountId": agent } }),
    )
    .await;
    assert!(
        !hold_card(&admin, &mut conn, &to_agent, &human)
            .await
            .unwrap()
    );
    assert!(
        !hold_card(&admin, &mut conn, &to_agent, &agent)
            .await
            .unwrap()
    );
    assert_eq!(reason(to_agent).await, None);
}
