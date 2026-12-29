//! 실린 사건 표(191): `memory.recalled` 가 턴 id 를 받으면 턴·기억·계기·순위를 적고, 없으면 수만 센다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::{mem_body, mem_writes};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn agent(pool: &PgPool, handle: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

/// 도구 답의 본문(JSON).
fn body(r: Option<Option<String>>) -> Value {
    let t: Value = serde_json::from_str(&r.unwrap().unwrap()).unwrap();
    serde_json::from_str(t["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// 이 시험은 판(ifUpdatedAt)을 보지 않는다 — 안 준 호출에 지금 판을 채운다(판 규칙은 `memory_guard.rs`).
async fn at(pool: &PgPool, me: &Account, slug: &str) -> Value {
    let v: Option<String> = sqlx::query_scalar(
        "select to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
         from agent_memory where account_id = $1::uuid and slug = $2",
    )
    .bind(&me.id)
    .bind(slug)
    .fetch_optional(pool)
    .await
    .unwrap();
    v.map_or(Value::Null, Value::from)
}

async fn set(pool: &PgPool, me: &Account, mut args: Value) -> Value {
    if args.get("ifUpdatedAt").is_none() {
        args["ifUpdatedAt"] = at(pool, me, args["slug"].as_str().unwrap()).await;
    }
    body(mem_body::answer(pool, Some(pool), me, None.into(), "memory.set", &args).await)
}

async fn call(pool: &PgPool, me: &Account, tool: &str, args: Value) -> Value {
    body(mem_writes::answer(pool, Some(pool), me, tool, &args).await)
}

#[tokio::test]
async fn recalled_records_events_per_turn() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = agent(&pool, "mre").await;
    for s in ["mem/aa", "mem/bb"] {
        let r = set(
            &pool,
            &me,
            json!({ "slug": s, "value": "v", "kind": "topic", "confirmNew": true }),
        )
        .await;
        assert_eq!(r["ok"], true, "{r}");
    }
    let turn = "00000000-0000-4000-8000-0000000000aa";
    // 없는 기억은 사건으로 적지 않고, 되풀이 보고는 한 줄이다. 키의 판(@시각)은 떼고 적는다.
    for _ in 0..2 {
        let r = call(
            &pool,
            &me,
            "memory.recalled",
            json!({ "slugs": ["mem/bb@2026-01-01T00:00:00.000Z", "mem/gone", "mem/aa"], "turnId": turn, "trigger": "turn_start" }),
        )
        .await;
        assert_eq!(r["ok"], true);
    }
    let got: Vec<(String, String, String, i16)> = sqlx::query_as(
        "select turn_id::text, slug, trigger, rank from memory_recall_event where account_id = $1::uuid order by rank",
    )
    .bind(&me.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        got,
        vec![
            (turn.into(), "mem/bb".into(), "turn_start".into(), 1),
            (turn.into(), "mem/aa".into(), "turn_start".into(), 3),
        ]
    );
    // 옛 러너(턴 id 없음) — 수만 센다.
    call(
        &pool,
        &me,
        "memory.recalled",
        json!({ "slugs": ["mem/aa"] }),
    )
    .await;
    let n: (i32, i64) = sqlx::query_as(
        "select recall_count, (select count(*) from memory_recall_event where account_id = $1::uuid) \
         from agent_memory where account_id = $1::uuid and slug = 'mem/aa'",
    )
    .bind(&me.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, (3, 2));
    // 90일 지난 사건은 다음에 적을 때 지워지고, 기억을 지우면 그 사건도 지워진다.
    sqlx::query("update memory_recall_event set created_at = now() - interval '91 days' where account_id = $1::uuid and slug = 'mem/bb'")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    call(
        &pool,
        &me,
        "memory.recalled",
        json!({ "slugs": ["mem/aa"], "turnId": "00000000-0000-4000-8000-0000000000ab" }),
    )
    .await;
    set(&pool, &me, json!({ "slug": "mem/aa", "value": null })).await;
    let left: i64 = sqlx::query_scalar("select count(*) from memory_recall_event")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// 읽은 사건 표(229): `memory.get` 이 성공할 때마다 계정·기억·시각 한 줄. 없는 기억은 적지 않고, 기억을 지우면 같이 지워진다.
#[tokio::test]
async fn get_records_read_events() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = agent(&pool, "mre_get").await;
    let r = set(
        &pool,
        &me,
        json!({ "slug": "mem/rd", "value": "v", "kind": "topic", "confirmNew": true }),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..2 {
        let r = call(&pool, &me, "memory.get", json!({ "slug": "mem/rd" })).await;
        assert_eq!(r["slug"], "mem/rd", "{r}");
    }
    let r = call(&pool, &me, "memory.get", json!({ "slug": "mem/none" })).await;
    assert_ne!(r["slug"], "mem/none");
    let count = |pool: PgPool, id: String| async move {
        sqlx::query_scalar::<_, i64>(
            "select count(*) from memory_read_event where account_id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(count(pool.clone(), me.id.clone()).await, 2);
    // 90일 지난 사건은 다음에 적을 때 지운다.
    sqlx::query("update memory_read_event set created_at = now() - interval '91 days' where account_id = $1::uuid")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    call(&pool, &me, "memory.get", json!({ "slug": "mem/rd" })).await;
    assert_eq!(count(pool.clone(), me.id.clone()).await, 1);
    set(&pool, &me, json!({ "slug": "mem/rd", "value": null })).await;
    assert_eq!(count(pool.clone(), me.id.clone()).await, 0);
}
