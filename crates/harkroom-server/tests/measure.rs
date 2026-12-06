//! 기준선 측정 기록(`core::measure`)을 실제 Postgres 로 본다 — 쓰기 역할의 권한만으로 한 줄이 들어가고 집계가 읽히는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 기록은 그 역할(`MEASURE_PRIVILEGES` 만 가진 쓰기 역할)로 한다.
use harkroom_server::core::measure::{
    Event, KIND_DELEGATION_OUTCOME, KIND_MERGE_DENIED, KIND_QUEUE_WAIT, KIND_TURN_HARNESS,
    KIND_TURN_TOKENS, MEASURE_PRIVILEGES, kind_counts, record_with, summary, summary_between,
    turn_harness_event,
};
use serde_json::json;
use sqlx::PgPool;

#[tokio::test]
async fn records_and_summarizes() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, MEASURE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    for sec in [2_i64, 4, 60] {
        record_with(
            &w,
            Event {
                kind: KIND_QUEUE_WAIT,
                account_id: Some("00000000-0000-4000-8000-000000000001".into()),
                ref_id: Some("m".into()),
                value: Some(sec),
                detail: Some(json!({ "reissue": false })),
                ..Event::default()
            },
        )
        .await;
    }
    record_with(
        &w,
        Event {
            kind: KIND_MERGE_DENIED,
            detail: Some(json!({ "code": "not_granted", "branch": "grant" })),
            ..Event::default()
        },
    )
    .await;
    // uuid 가 아닌 id — 그 줄만 버려지고 부른 쪽은 그대로 간다.
    record_with(
        &w,
        Event {
            kind: KIND_QUEUE_WAIT,
            account_id: Some("not-a-uuid".into()),
            value: Some(999),
            ..Event::default()
        },
    )
    .await;

    let rows = summary(&w, 3600).await.unwrap();
    let wait = rows
        .iter()
        .find(|r| r["kind"] == KIND_QUEUE_WAIT)
        .expect("queue.wait row");
    assert_eq!(wait["count"], 3);
    assert_eq!(wait["sum"], 66);
    assert_eq!(wait["max"], 60);
    assert_eq!(wait["p50"], 4.0);
    let denied = rows
        .iter()
        .find(|r| r["kind"] == KIND_MERGE_DENIED)
        .expect("merge.denied row");
    assert_eq!(denied["branch"], "grant");
    assert_eq!(denied["count"], 1);

    // 위임 결말 — 보고·실패·대체. 갈래는 `reason` 이 있으면 그것, 없으면(null) `outcome`.
    for (outcome, reason) in [
        ("reported", None),
        ("reported", None),
        ("failed", None),
        ("closed", Some("superseded")),
    ] {
        record_with(
            &w,
            Event {
                kind: KIND_DELEGATION_OUTCOME,
                ref_id: Some("d".into()),
                detail: Some(json!({ "outcome": outcome, "reason": reason })),
                ..Event::default()
            },
        )
        .await;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let rows = summary_between(&w, now_ms - 3_600_000, now_ms + 3_600_000)
        .await
        .unwrap();
    let branch = |b: &str| {
        rows.iter()
            .find(|r| r["kind"] == KIND_DELEGATION_OUTCOME && r["branch"] == b)
            .unwrap_or_else(|| panic!("delegation.outcome/{b} row"))["count"]
            .clone()
    };
    assert_eq!(branch("reported"), 2);
    assert_eq!(branch("failed"), 1);
    assert_eq!(branch("superseded"), 1);
    // 값이 없는 갈래의 통계는 0 이다.
    let failed = rows
        .iter()
        .find(|r| r["kind"] == KIND_DELEGATION_OUTCOME && r["branch"] == "failed")
        .unwrap();
    assert_eq!(failed["sum"], 0);
    assert_eq!(failed["p95"], 0.0);
    let wait = rows
        .iter()
        .find(|r| r["kind"] == KIND_QUEUE_WAIT)
        .expect("queue.wait row in window");
    assert_eq!(wait["count"], 3);
    assert_eq!(wait["p50"], 4.0);
    let kinds = kind_counts(&rows);
    let total = |k: &str| {
        kinds
            .iter()
            .find(|r| r["kind"] == k)
            .unwrap_or_else(|| panic!("{k} total"))["count"]
            .clone()
    };
    assert_eq!(total(KIND_DELEGATION_OUTCOME), 4);
    assert_eq!(total(KIND_QUEUE_WAIT), 3);

    // TC0b — 임대마다 하네스 한 줄(값 없음). 쓰기 역할 권한만으로 들어가고, 토큰 줄(`turn.tokens`)은 생기지 않는다.
    let lease = "00000000-0000-4000-8000-0000000000aa";
    let e = turn_harness_event(
        "00000000-0000-4000-8000-000000000001",
        lease,
        "00000000-0000-4000-8000-0000000000c1",
        "00000000-0000-4000-8000-0000000000e1",
        Some(&json!("claude-code")),
        false,
    )
    .unwrap();
    record_with(&w, e).await;
    let (harness, leased): (String, String) = sqlx::query_as(
        "select detail->>'harness', detail->>'turnLeaseId' from measure_event where kind = $1 and ref_id = $2",
    )
    .bind(KIND_TURN_HARNESS)
    .bind(lease)
    .fetch_one(&w)
    .await
    .unwrap();
    assert_eq!((harness.as_str(), leased.as_str()), ("claude-code", lease));
    let rows = summary(&w, 3600).await.unwrap();
    let h = rows
        .iter()
        .find(|r| r["kind"] == KIND_TURN_HARNESS)
        .expect("turn.harness row");
    assert_eq!((h["count"].clone(), h["sum"].clone()), (json!(1), json!(0)));
    assert!(!rows.iter().any(|r| r["kind"] == KIND_TURN_TOKENS));
    // 구간 밖(끝은 열린 구간)이면 줄이 없다.
    assert!(summary_between(&w, 0, 1000).await.unwrap().is_empty());
    assert!(
        summary_between(&w, now_ms + 3_600_000, now_ms + 7_200_000)
            .await
            .unwrap()
            .is_empty()
    );
}
