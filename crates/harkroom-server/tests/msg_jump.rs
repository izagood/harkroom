//! 점프 조회 `GET /messages/{id}/jump`(S4)를 실제 Postgres 와 Rust 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다
//! (CI 는 `db-tests` 잡이 `scripts/db-tests.sh` 로 Rust 마이그레이션을 건 새 DB 를 넘긴다).
//!
//! - 대상이 본문 글: 채널 본문 줄(feed) around 창(위쪽은 대상 포함 `limit`, 아래쪽 `limit`)과 hasOlder·hasNewer, thread 는 null.
//! - 경계: 채널 처음·끝 가까이에서 hasOlder·hasNewer 가 false. 답글(본문에 안 서는 줄)은 창에도 hasNewer 에도 들지 않는다.
//! - 대상이 답글: 채널 창의 기준은 뿌리 글, 스레드 around 창과 `threadRootId` 를 함께.
//! - 권한: 비공개 채널 비멤버 403, 지운 글 404, 쿼리·id 가 틀리면 400.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::msg_list;
use serde_json::Value;
use sqlx::PgPool;
use std::sync::Arc;

async fn human(pool: &PgPool, handle: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn session(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query(
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '10 days')",
    )
    .bind(hash_token(token))
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    format!("Bearer {token}")
}

async fn channel(pool: &PgPool, name: &str, visibility: &str, creator: &str) -> String {
    let id: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) \
         values ($1, 'standard', $2, $3::uuid) returning id::text",
    )
    .bind(name)
    .bind(visibility)
    .bind(creator)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&id)
        .bind(creator)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn post(pool: &PgPool, ch: &str, root: Option<&str>, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{}') returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn get(base: &str, path: &str, bearer: &str) -> (StatusCode, Value) {
    let (s, _, b) = common::send(base, Method::GET, path, &[("authorization", bearer)], "").await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

fn ids(v: &Value) -> Vec<String> {
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn jump_returns_target_with_feed_and_thread_windows() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let tag = format!("mj{}", std::process::id());
    let auth = AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let base = format!(
        "http://{}",
        common::serve(msg_list::routes(pool.clone(), auth, cors).router).await
    );
    let me = human(&pool, &format!("{tag}-me")).await;
    let outsider = human(&pool, &format!("{tag}-out")).await;
    let me_tok = session(&pool, &me, &format!("{tag}-m")).await;
    let out_tok = session(&pool, &outsider, &format!("{tag}-o")).await;
    let ch = channel(&pool, &format!("{tag}-pub"), "public", &me).await;

    // 본문 글 130개(r0..r129), 그 뒤에 r60 의 답글 5개 — 답글 seq 는 모든 뿌리보다 크다.
    let mut roots = Vec::new();
    for _ in 0..130 {
        roots.push(post(&pool, &ch, None, &me).await);
    }
    let mut replies = Vec::new();
    for _ in 0..5 {
        replies.push(post(&pool, &ch, Some(&roots[60]), &me).await);
    }

    // ── 대상 본문 글, 기본 limit(위·아래 각 50): r11..r110, 양쪽 더 있음, 답글 없음.
    let (s, v) = get(&base, &format!("/messages/{}/jump", roots[60]), &me_tok).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["message"]["id"], roots[60].as_str());
    assert_eq!(v["channelId"], ch.as_str());
    assert!(v["threadRootId"].is_null());
    assert!(v["thread"].is_null());
    assert_eq!(ids(&v["feed"]), roots[11..111].to_vec());
    assert_eq!(v["feed"]["hasOlder"], true);
    assert_eq!(v["feed"]["hasNewer"], true);

    // ── 처음 가까이: r0..r15, hasOlder false.
    let (s, v) = get(
        &base,
        &format!("/messages/{}/jump?limit=10", roots[5]),
        &me_tok,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(ids(&v["feed"]), roots[0..16].to_vec());
    assert_eq!(v["feed"]["hasOlder"], false);
    assert_eq!(v["feed"]["hasNewer"], true);

    // ── 끝 가까이: r115..r129. 뒤의 답글(본문에 안 서는 줄)은 창에도 hasNewer 에도 들지 않는다.
    let (s, v) = get(
        &base,
        &format!("/messages/{}/jump?limit=10", roots[125]),
        &me_tok,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(ids(&v["feed"]), roots[116..130].to_vec());
    assert_eq!(v["feed"]["hasOlder"], true);
    assert_eq!(v["feed"]["hasNewer"], false);

    // ── 상한: limit=500 은 한쪽 100 으로 — r60 위로 61줄·아래로 69줄이 다 들어 양쪽 false.
    let (s, v) = get(
        &base,
        &format!("/messages/{}/jump?limit=500", roots[60]),
        &me_tok,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(ids(&v["feed"]), roots.clone());
    assert_eq!(v["feed"]["hasOlder"], false);
    assert_eq!(v["feed"]["hasNewer"], false);

    // ── 대상 답글: 채널 창의 기준은 뿌리 r60, 스레드 창에 대상 답글.
    let (s, v) = get(
        &base,
        &format!("/messages/{}/jump?limit=2", replies[2]),
        &me_tok,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["message"]["id"], replies[2].as_str());
    assert_eq!(v["threadRootId"], roots[60].as_str());
    assert_eq!(ids(&v["feed"]), roots[59..63].to_vec());
    assert_eq!(v["feed"]["hasOlder"], true);
    assert_eq!(v["feed"]["hasNewer"], true);
    let thread = ids(&v["thread"]);
    assert!(thread.contains(&replies[2]), "{thread:?}");
    assert!(
        thread
            .iter()
            .all(|id| *id == roots[60] || replies.contains(id)),
        "{thread:?}"
    );
    assert_eq!(v["thread"]["hasMore"], false);

    // ── 권한·잘못된 요청.
    let private = channel(&pool, &format!("{tag}-priv"), "private", &me).await;
    let secret = post(&pool, &private, None, &me).await;
    let (s, v) = get(&base, &format!("/messages/{secret}/jump"), &out_tok).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert!(v["feed"].is_null());
    let (s, _) = get(&base, &format!("/messages/{secret}/jump"), &me_tok).await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&roots[1])
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = get(&base, &format!("/messages/{}/jump", roots[1]), &me_tok).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = get(
        &base,
        &format!("/messages/{}/jump?limit=0", roots[2]),
        &me_tok,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = get(&base, "/messages/nope/jump", &me_tok).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
