//! 앱 안 링크 미리보기 요약(`core/ref_previews.rs`)을 실제 Postgres 로 본다.
//! - 못 보는 채널의 글·첨부는 **지웠든 아니든 locked** 이고 `id`·`state` 말고는 아무 칸도 없다.
//! - 공개 standard 채널 글은 멤버가 아니어도 ok, 비공개·DM 은 멤버만 ok.
//! - 이 서버에 없는 id(다른 커뮤니티 = 다른 서버의 글)는 missing.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::core::ref_previews::{attachment_meta, message_previews};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn account(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await
}

async fn channel(pool: &PgPool, name: &str, vis: &str, by: &str) -> String {
    one(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text",
        &[name, vis, by],
    )
    .await
}

async fn member(pool: &PgPool, ch: &str, who: &str) {
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(ch)
        .bind(who)
        .execute(pool)
        .await
        .unwrap();
}

async fn msg(pool: &PgPool, ch: &str, by: &str, body: &str) -> String {
    one(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3, 'user') returning id::text",
        &[ch, by, body],
    )
    .await
}

async fn delete(pool: &PgPool, id: &str) {
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn attach(pool: &PgPool, msg: Option<&str>, by: &str, name: &str) -> String {
    let mut q = sqlx::query_scalar::<_, String>(
        "insert into attachment(message_id, uploader_id, filename, content_type, size_bytes, storage_key, attached_at) \
         values ($1::uuid, $2::uuid, $3, 'text/plain', 7, gen_random_uuid()::text, case when $1::uuid is null then null else now() end) \
         returning id::text",
    );
    q = q.bind(msg).bind(by).bind(name);
    q.fetch_one(pool).await.unwrap()
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
    k.sort();
    k
}

fn state(v: &Value) -> &str {
    v["state"].as_str().unwrap()
}

#[tokio::test]
async fn previews_hide_everything_the_viewer_cannot_see() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = account(&pool, "rp-owner").await;
    let viewer = account(&pool, "rp-viewer").await;

    let public = channel(&pool, "rp-public", "public", &owner).await; // viewer 는 멤버가 아니다
    let private = channel(&pool, "rp-private", "private", &owner).await;
    member(&pool, &private, &owner).await;
    let shared = channel(&pool, "rp-shared", "private", &owner).await;
    member(&pool, &shared, &owner).await;
    member(&pool, &shared, &viewer).await;

    let long = "가".repeat(200);
    let ok_public = msg(&pool, &public, &owner, &long).await;
    let ok_shared = msg(&pool, &shared, &owner, "shared line").await;
    let hidden = msg(&pool, &private, &owner, "secret body").await;
    let hidden_deleted = msg(&pool, &private, &owner, "secret gone").await;
    delete(&pool, &hidden_deleted).await;
    let gone = msg(&pool, &shared, &owner, "gone body").await;
    delete(&pool, &gone).await;
    // 다른 커뮤니티 = 다른 서버라 그 글 id 는 이 DB 에 없다.
    let elsewhere = "7d4d1b0e-3f0b-4c3e-9a51-2b7f0c1d2e3f".to_string();
    attach(&pool, Some(&ok_shared), &owner, "notes.txt").await;

    let ids = vec![
        ok_public.clone(),
        ok_shared.clone(),
        hidden.clone(),
        hidden_deleted.clone(),
        gone.clone(),
        elsewhere.clone(),
    ];
    let rows = message_previews(&pool, &viewer, &ids).await.unwrap();
    let got: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r["id"].as_str().unwrap(), state(r)))
        .collect();
    assert_eq!(
        got,
        vec![
            (ok_public.as_str(), "ok"),
            (ok_shared.as_str(), "ok"),
            (hidden.as_str(), "locked"),
            // 못 보는 채널의 지운 글도 locked — deleted 로 내면 지웠다는 사실이 샌다.
            (hidden_deleted.as_str(), "locked"),
            (gone.as_str(), "deleted"),
            (elsewhere.as_str(), "missing"),
        ]
    );
    // ok 가 아닌 줄에는 id·state 말고 아무것도 없다.
    for r in &rows[2..] {
        assert_eq!(keys(r), vec!["id", "state"], "{r}");
    }
    let p = &rows[0];
    assert_eq!(p["channelId"], json!(public));
    assert_eq!(p["authorId"], json!(owner));
    assert_eq!(p["kind"], json!("user"));
    assert_eq!(p["excerpt"].as_str().unwrap().chars().count(), 120);
    assert!(p["createdAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(rows[1]["attachmentCount"], json!(1));
    assert_eq!(rows[1]["excerpt"], json!("shared line"));

    // 채널 주인은 자기 비공개 채널의 글을 본다 — 지운 것은 deleted.
    let mine = message_previews(&pool, &owner, &[hidden.clone(), hidden_deleted.clone()])
        .await
        .unwrap();
    assert_eq!(state(&mine[0]), "ok");
    assert_eq!(state(&mine[1]), "deleted");
    assert_eq!(keys(&mine[1]), vec!["id", "state"]);
}

#[tokio::test]
async fn attachment_meta_follows_download_visibility() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = account(&pool, "am-owner").await;
    let viewer = account(&pool, "am-viewer").await;
    let public = channel(&pool, "am-public", "public", &owner).await;
    let private = channel(&pool, "am-private", "private", &owner).await;
    member(&pool, &private, &owner).await;

    let m_pub = msg(&pool, &public, &owner, "pub").await;
    let m_priv = msg(&pool, &private, &owner, "priv").await;
    let m_priv_gone = msg(&pool, &private, &owner, "priv gone").await;
    let m_pub_gone = msg(&pool, &public, &owner, "pub gone").await;
    let a_pub = attach(&pool, Some(&m_pub), &owner, "report.pdf").await;
    let a_priv = attach(&pool, Some(&m_priv), &owner, "secret.txt").await;
    let a_priv_gone = attach(&pool, Some(&m_priv_gone), &owner, "secret2.txt").await;
    let a_pub_gone = attach(&pool, Some(&m_pub_gone), &owner, "old.txt").await;
    delete(&pool, &m_priv_gone).await;
    delete(&pool, &m_pub_gone).await;
    let a_loose_mine = attach(&pool, None, &viewer, "draft.txt").await;
    let a_loose_theirs = attach(&pool, None, &owner, "their-draft.txt").await;
    let none = "3b2a1c0d-9e8f-4a7b-8c6d-5e4f3a2b1c0d".to_string();

    let ids = vec![
        a_pub.clone(),
        a_priv.clone(),
        a_priv_gone.clone(),
        a_pub_gone.clone(),
        a_loose_mine.clone(),
        a_loose_theirs.clone(),
        none.clone(),
    ];
    let rows = attachment_meta(&pool, &viewer, &ids).await.unwrap();
    let got: Vec<&str> = rows.iter().map(state).collect();
    assert_eq!(
        got,
        vec![
            "ok", "locked", "locked", "deleted", "ok", "locked", "missing"
        ]
    );
    for r in &rows[1..4] {
        assert_eq!(keys(r), vec!["id", "state"], "{r}");
    }
    for r in &rows[5..] {
        assert_eq!(keys(r), vec!["id", "state"], "{r}");
    }
    assert_eq!(rows[0]["filename"], json!("report.pdf"));
    assert_eq!(rows[0]["contentType"], json!("text/plain"));
    assert_eq!(rows[0]["sizeBytes"], json!(7));
    assert_eq!(rows[0]["messageId"], json!(m_pub));
    assert_eq!(rows[4]["filename"], json!("draft.txt"));
    assert_eq!(rows[4]["messageId"], Value::Null);
}
