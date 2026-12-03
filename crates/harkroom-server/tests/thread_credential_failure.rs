//! s307 ④: 스레드 머리 줄의 `credentialFailureCount`(안 풀린 자격 계열 실패 수)를 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! `thread_stat.rs` 와 파일을 나눈 까닭: 한 파일의 시험들은 한 DB 에서 동시에 돈다. 저 파일의 색인 고르기 시험은
//! `analyze message` 뒤 플래너가 kind 부분 색인을 고르는지 보는데, 여기서 넣는 실패 줄이 같은 표의 통계를 바꿔
//! 그 판정을 흔든다.
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// s307 ④: 머리 줄의 `credentialFailureCount` 가 **안 풀린 자격 계열 실패**만 세는지 본다 — provider_lane 이고
/// laneCode 가 자격 계열이어야 하고, 해소 규칙(뒤에 에이전트의 말)은 `unresolvedFailureCount` 와 같다.
#[tokio::test]
async fn credential_failure_count_counts_only_unresolved_credential_lanes() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let sql = golden["list_messages_latest"].as_str().unwrap().to_string();

    let alice = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "cf_alice").await;
    let bot = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "cf_bot",
    )
    .await;
    // 해소 규칙 (c)「실패를 낸 계정 자신의 뒷말」 때문에, 같은 계정이 연달아 낸 실패는 앞의 것이 풀린다.
    // 안 풀린 실패를 여럿 두려면 실패마다 다른 에이전트가 내야 한다.
    let bot2 = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "cf_bot2",
    )
    .await;
    let bot3 = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "cf_bot3",
    )
    .await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "cred-fail-rs",
    )
    .await;
    let mut at = 0;
    let mut put = |root: Option<String>, author: String, kind: &'static str, meta: String| {
        at += 1;
        let db = db.clone();
        let ch = ch.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, created_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5::jsonb, timestamptz '2026-01-01 00:00:00+00' + make_interval(secs => $6)) \
                 returning id::text",
            )
            .bind(&ch)
            .bind(root)
            .bind(author)
            .bind(kind)
            .bind(meta)
            .bind(at as f64)
            .fetch_one(&db)
            .await
            .unwrap()
        }
    };
    let lane = |code: &str, lane: &str| {
        format!(r#"{{"kind":"failure","failure":{{"code":"{code}","laneCode":"{lane}"}}}}"#)
    };

    // 안 풀린 자격 실패 둘(사람이 되물어도 풀리지 않는다) + 자격이 아닌 provider_lane 하나 — 세 계정이 하나씩 낸다.
    let stuck = put(None, alice.clone(), "user", "{}".into()).await;
    put(
        Some(stuck.clone()),
        bot.clone(),
        "user",
        lane("provider_lane", "credential_blocked"),
    )
    .await;
    put(
        Some(stuck.clone()),
        bot2.clone(),
        "user",
        lane("provider_lane", "combo_bad_url"),
    )
    .await;
    put(
        Some(stuck.clone()),
        bot3.clone(),
        "user",
        lane("provider_lane", "lane_unset"),
    )
    .await;
    put(Some(stuck.clone()), alice.clone(), "user", "{}".into()).await;
    // 자격 실패 뒤 에이전트가 다시 움직였다 → 풀림.
    let moved = put(None, alice.clone(), "user", "{}".into()).await;
    put(
        Some(moved.clone()),
        bot.clone(),
        "user",
        lane("provider_lane", "wrong_channel"),
    )
    .await;
    put(Some(moved.clone()), bot.clone(), "progress", "{}".into()).await;
    // 표지가 provider_lane 이 아니면 laneCode 가 자격 계열이어도 세지 않는다.
    let gate = put(None, alice.clone(), "user", "{}".into()).await;
    put(
        Some(gate.clone()),
        bot.clone(),
        "user",
        lane("account_gate", "credential_blocked"),
    )
    .await;

    let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select row_to_json(x)::text from ({sql}) x order by x.seq"
    )))
    .bind(&ch)
    .bind(100_i64)
    .fetch_all(&db)
    .await
    .unwrap();
    let row = |id: &str| {
        rows.iter()
            .find(|r| r.contains(&format!(r#""id":"{id}""#)))
            .unwrap()
            .clone()
    };
    let has = |r: &str, frag: &str| assert!(r.contains(frag), "{frag} 없음: {r}");

    let s = row(&stuck);
    has(&s, r#""unresolvedFailureCount":3"#);
    has(&s, r#""credentialFailureCount":2"#);
    let m = row(&moved);
    has(&m, r#""unresolvedFailureCount":0"#);
    has(&m, r#""credentialFailureCount":0"#);
    let g = row(&gate);
    has(&g, r#""unresolvedFailureCount":1"#);
    has(&g, r#""credentialFailureCount":0"#);
    // 답글 줄은 요약할 자리가 아니다.
    let reply = rows
        .iter()
        .find(|r| r.contains(&format!(r#""threadRootId":"{stuck}""#)))
        .unwrap();
    has(reply, r#""credentialFailureCount":null"#);
}
