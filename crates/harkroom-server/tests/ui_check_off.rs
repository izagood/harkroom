//! 체크 목록 스위치(`HARKROOM_UI_CHECKLIST`)가 꺼져 있을 때 — ✓ 라우트는 404 이고 행이 생기지 않는다. 읽는 쪽은 `uiState` 를 붙이지 않는다.
//! 이 바이너리는 스위치를 건드리지 않는다(기본 = 꺼짐). 켠 쪽은 `tests/ui_check.rs`.
use serde_json::{Value, json};
use sqlx::PgPool;

mod common;

#[tokio::test]
async fn off_means_no_route_and_no_rows() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    assert!(
        std::env::var("HARKROOM_UI_CHECKLIST").is_err(),
        "이 시험은 스위치 없이 돈다"
    );
    let admin = PgPool::connect(&url).await.unwrap();
    let t = format!("uo{}", std::process::id());
    let owner: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
    )
    .bind(format!("{t}-owner"))
    .fetch_one(&admin)
    .await
    .unwrap();
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(format!("{t}-bot"))
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query("insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)")
        .bind(&agent)
        .bind(&owner)
        .execute(&admin)
        .await
        .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
    )
    .bind(format!("{t}-ch"))
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    for a in [&owner, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ui = json!([
        {"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":"x"}},
        {"version":"v0.9","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["c"]},
            {"id":"c","component":"Checklist","notify":"all_done","items":[{"id":"one","label":"One"}]}
        ]}}
    ]);
    let pic: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, ui) values ($1::uuid, $2::uuid, 'pic', 'user', $3) returning id::text",
    )
    .bind(&ch)
    .bind(&agent)
    .bind(&ui)
    .fetch_one(&admin)
    .await
    .unwrap();
    let token = format!("{t}-sess");
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '10 days')")
        .bind(harkroom_server::auth::hash_token(&token))
        .bind(&owner)
        .execute(&admin)
        .await
        .unwrap();
    let state = harkroom_server::routes::AppState {
        pool: admin.clone(),
        write: Some(admin.clone()),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let app = harkroom_server::routes::router(state, &[]);
    let base = format!("http://{}", common::serve(app).await);
    let bearer = format!("Bearer {token}");
    let h = [
        ("authorization", bearer.as_str()),
        ("content-type", "application/json"),
    ];
    let (s, _, _) = common::send(
        &base,
        axum::http::Method::POST,
        &format!("/messages/{pic}/ui-check"),
        &h,
        r#"{"componentId":"c","itemId":"one","checked":true}"#,
    )
    .await;
    assert_eq!(s.as_u16(), 404);
    let rows: i64 =
        sqlx::query_scalar("select count(*) from message_ui_check where message_id = $1::uuid")
            .bind(&pic)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(rows, 0);
    let lines: i64 = sqlx::query_scalar("select count(*) from message where meta ? 'uiCheck'")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(lines, 0);
    // 읽는 쪽 — 꺼져 있으면 칸 자체가 없다(앱은 읽기 전용으로 그린다).
    let mut conn = admin.acquire().await.unwrap();
    let mut row = json!({ "id": pic, "kind": "user", "ui": ui }).to_string();
    let before = row.clone();
    harkroom_server::core::ui_check::attach(&mut conn, &mut row).await;
    assert_eq!(row, before);
    let v: Value = serde_json::from_str(&row).unwrap();
    assert!(v.get("uiState").is_none());
    println!("ui_check off: 라우트 404 · 행 0 · uiState 칸 없음");
}
