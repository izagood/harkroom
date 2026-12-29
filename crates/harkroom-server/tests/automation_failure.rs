//! 「같은 실패가 되풀이되면」 저장 판정(`automation_failure::refuse`)을 실제 Postgres 로 본다 — 주인이 못 보는 채널은 셀 수 없다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::automation_failure::{available, calls, refuse};
use serde_json::json;
use sqlx::PgPool;

async fn id(pool: &PgPool, sql: &'static str) -> String {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn watches_only_channels_the_owner_can_see() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 이 파일의 시험은 하나라 다른 시험과 env 를 다투지 않는다.
    unsafe { std::env::set_var("HARKROOM_FAILURE_REPEAT", "shadow") };
    assert!(available() && !calls(), "shadow 는 세기만 한다");
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = id(&pool, "insert into account(handle, display_name, kind, login_id) values ('af_owner', 'af_owner', 'human', 'af_owner') returning id::text").await;
    let open = id(
        &pool,
        "insert into channel(name, kind, visibility) values ('af-open', 'standard', 'public') returning id::text",
    )
    .await;
    let closed = id(&pool, "insert into channel(name, kind, visibility) values ('af-closed', 'standard', 'private') returning id::text").await;
    let dm = id(
        &pool,
        "insert into channel(name, kind) values (null, 'dm') returning id::text",
    )
    .await;
    let status = async |ids: &[&str]| {
        refuse(&pool, &owner, &json!({"kind":"failure","channelIds":ids}))
            .await
            .map(|r| r.status().as_u16())
    };
    assert_eq!(status(&[&open]).await, None);
    assert_eq!(status(&[&open, &closed]).await, Some(403), "비공개 채널");
    assert_eq!(
        status(&["99999999-9999-4999-8999-999999999999"]).await,
        Some(403),
        "없는 채널"
    );
    for ch in [&closed, &dm] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(ch)
        .bind(&owner)
        .execute(&pool)
        .await
        .unwrap();
    }
    assert_eq!(status(&[&closed]).await, None, "들어간 비공개 채널");
    assert_eq!(status(&[&dm]).await, Some(403), "DM 은 받지 않는다");
    // 다른 시작 조건은 보지 않는다.
    assert!(
        refuse(&pool, &owner, &json!({"kind":"webhook"}))
            .await
            .is_none()
    );
}
