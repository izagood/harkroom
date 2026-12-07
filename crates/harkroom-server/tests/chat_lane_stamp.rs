//! CL-9 N1 — 칸 판정 한 길을 실제 Postgres 로 본다(`chat_lane::lane_at_insert`).
//! 사람 부름·사람이 깨운 턴(사람 글·사람이 답한 카드)은 채팅, 열린 위임 담당의 그 밖 글은 로그, 창구(담당 아님)는 채팅,
//! 재료를 못 읽으면 채팅이고 tx 는 그대로 쓸 수 있다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::chat_lane::{self, Lane, Post};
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

/// 에이전트 글의 칸과 원점을 정한다(같은 tx, 커밋하지 않음).
async fn lane(
    db: &PgPool,
    root: &str,
    author: &str,
    kind: &str,
    meta: Value,
    mentioned: &[String],
    cause: Option<&str>,
) -> (Lane, Option<Value>) {
    let meta: Map<String, Value> = match meta {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let mut tx = db.begin().await.unwrap();
    let out = chat_lane::lane_at_insert(
        &mut tx,
        Post {
            kind,
            meta: &meta,
            author_human: false,
            author,
            root: Some(root),
            mentioned,
            cause,
        },
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    out
}

#[tokio::test]
async fn lane_is_decided_at_insert_by_the_four_rules() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "cln_person").await;
    let lead = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "cln_lead",
    )
    .await;
    let worker = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "cln_worker",
    )
    .await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "chat-lane-n1",
    )
    .await;

    // 사람 요청 → 관리자가 담당에게 위임(열린 위임).
    let root = say(&db, &ch, None, &person, "user", json!({})).await;
    let deleg = say(
        &db,
        &ch,
        Some(&root),
        &lead,
        "user",
        json!({"kind": "delegation", "laneOrigin": {"messageId": root}}),
    )
    .await;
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
    let origin = Some(json!({"messageId": root}));
    let none: &[String] = &[];

    // 담당의 보고(위임 글이 깬 턴) → 로그. 원점은 위임 글이 실어 온 사람 글.
    let r = lane(
        &db,
        &root,
        &worker,
        "user",
        json!({"kind": "report"}),
        none,
        Some(&deleg),
    )
    .await;
    assert_eq!(r, (Lane::Work, origin.clone()));
    // 담당이 사람을 부르면 → 채팅. 에이전트만 부르면 → 로그.
    let at = [person.clone()];
    let r = lane(&db, &root, &worker, "user", json!({}), &at, Some(&deleg)).await;
    assert_eq!(r.0, Lane::Human);
    let at = [lead.clone()];
    let r = lane(&db, &root, &worker, "user", json!({}), &at, Some(&deleg)).await;
    assert_eq!(r.0, Lane::Work);
    // 담당이어도 사람 글이 직접 깨운 턴 → 채팅(원점은 그 사람 글).
    let r = lane(&db, &root, &worker, "user", json!({}), none, Some(&root)).await;
    assert_eq!(r, (Lane::Human, origin.clone()));
    // 사람이 답한 카드가 깬 턴 → 채팅. 에이전트가 답한 카드는 아니다.
    let card = |by: &str| json!({"kind": "ask", "ask": {"options": [], "to": {"kind": "human"}, "answeredBy": by}});
    let answered = say(&db, &ch, Some(&root), &worker, "user", card(&person)).await;
    let by_agent = say(&db, &ch, Some(&root), &worker, "user", card(&lead)).await;
    let r = lane(
        &db,
        &root,
        &worker,
        "user",
        json!({}),
        none,
        Some(&answered),
    )
    .await;
    assert_eq!(r.0, Lane::Human);
    let r = lane(
        &db,
        &root,
        &worker,
        "user",
        json!({}),
        none,
        Some(&by_agent),
    )
    .await;
    assert_eq!(r.0, Lane::Work);
    // 예약 줄이 깬 담당의 턴 → 로그(사슬을 따라가지 않는다), 원점은 줄이 실어 온 것.
    let wake = say(
        &db,
        &ch,
        Some(&root),
        &worker,
        "wake",
        json!({"laneOrigin": {"messageId": root}}),
    )
    .await;
    let r = lane(&db, &root, &worker, "user", json!({}), none, Some(&wake)).await;
    assert_eq!(r, (Lane::Work, origin.clone()));

    // 관리자(창구) — 담당 보고가 깬 턴의 보통 글·보고 → 채팅. 진행 줄·위임 글·에이전트 카드·알림 줄은 로그.
    let report = say(
        &db,
        &ch,
        Some(&root),
        &worker,
        "user",
        json!({"kind": "report"}),
    )
    .await;
    for (kind, meta, want) in [
        ("user", json!({}), Lane::Human),
        ("user", json!({"kind": "report"}), Lane::Human),
        ("user", json!({"objective": "waiting"}), Lane::Human),
        ("progress", json!({}), Lane::Work),
        ("user", json!({"kind": "delegation"}), Lane::Work),
        (
            "user",
            json!({"kind": "ask", "ask": {"to": {"kind": "agent"}}}),
            Lane::Work,
        ),
        (
            "user",
            json!({"kind": "askBundle", "askBundle": {"items": []}}),
            Lane::Human,
        ),
        ("user", json!({"kind": "failure"}), Lane::Human),
        ("system", json!({"merge": {"result": "merged"}}), Lane::Work),
        ("system", json!({"skillSlug": "x"}), Lane::Human),
    ] {
        let r = lane(&db, &root, &lead, kind, meta.clone(), none, Some(&report)).await;
        assert_eq!(r.0, want, "{kind} {meta}");
    }
    // 원인 없는 글 — 창구면 채팅, 담당이면 로그. 원점 없음.
    let r = lane(&db, &root, &lead, "user", json!({}), none, None).await;
    assert_eq!(r, (Lane::Human, None));
    let r = lane(&db, &root, &worker, "user", json!({}), none, None).await;
    assert_eq!(r, (Lane::Work, None));

    // 위임이 닫히면 그 담당도 창구다 → 채팅.
    sqlx::query("update team_delegation_item set outcome = 'done', closed_at = now() where delegation_id = $1::uuid")
        .bind(&d)
        .execute(&db)
        .await
        .unwrap();
    let r = lane(&db, &root, &worker, "user", json!({}), none, Some(&deleg)).await;
    assert_eq!(r.0, Lane::Human);

    // 규칙 4 — 재료를 못 읽으면 채팅이고, tx 는 그대로 쓸 수 있다(세이브포인트로 되돌림).
    let mut tx = db.begin().await.unwrap();
    // 임시 표가 같은 이름의 표를 가린다(pg_temp 가 먼저) — 열린 담당 읽기가 칸 없음 오류로 실패한다.
    sqlx::query("create temp table team_delegation_item (x int) on commit drop")
        .execute(&mut *tx)
        .await
        .unwrap();
    let meta = Map::new();
    let out = chat_lane::lane_at_insert(
        &mut tx,
        Post {
            kind: "user",
            meta: &meta,
            author_human: false,
            author: &worker,
            root: Some(&root),
            mentioned: none,
            cause: Some(&deleg),
        },
    )
    .await
    .unwrap();
    assert_eq!(out, (Lane::Human, None));
    let n: i64 = sqlx::query_scalar("select count(*) from message where id = $1::uuid")
        .bind(&root)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 1);
    tx.rollback().await.unwrap();
    let mut m = String::new();
    chat_lane::render(&mut m);
    assert!(
        !m.contains("\nharkroom_chat_lane_fallbacks_total 0\n"),
        "{m}"
    );
}
