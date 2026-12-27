//! A2UI 카탈로그 v8 Image — `message.post` 의 `ui` 가 가리키는 첨부가 **같은 채널의 살아 있는 글에 붙은 그림 첨부**일 때만
//! 글이 서는지 실제 스키마에서 본다. 남의 채널·없는 id·안 붙은 업로드·지운 글의 첨부·그림 아닌 형식(svg 포함)은
//! `ui_invalid`(bad_image)이고 글은 남지 않는다(롤백). 이 글의 `attachmentIds` 로 막 올린 그림은 같은 글에 붙으니 받는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::a2ui_check::CATALOG_ID;
use harkroom_server::core::mcp::msg_post::answer;
use harkroom_server::core::msg_post::PostState;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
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

async fn channel(pool: &PgPool, name: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
    )
    .bind(name)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn message(pool: &PgPool, ch: &str, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
    )
    .bind(ch)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 첨부 행 하나. `message` 가 없으면 아직 안 붙은 업로드다.
async fn attachment(
    pool: &PgPool,
    message: Option<&str>,
    uploader: &str,
    content_type: &str,
) -> String {
    sqlx::query_scalar(
        "insert into attachment(message_id, uploader_id, filename, content_type, size_bytes, storage_key, attached_at) \
         values ($1::uuid, $2::uuid, 'a.png', $3, 3, gen_random_uuid()::text, case when $1::uuid is null then null else now() end) \
         returning id::text",
    )
    .bind(message)
    .bind(uploader)
    .bind(content_type)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn ui(attachment_id: &str) -> Value {
    json!([
        {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID}},
        {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["t","i"]},
            {"id":"t","component":"Text","text":"chart"},
            {"id":"i","component":"Image","attachmentId":attachment_id,"description":"Build time chart"}
        ]}}
    ])
}

async fn count(pool: &PgPool, ch: &str, author: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from message where channel_id = $1::uuid and author_id = $2::uuid",
    )
    .bind(ch)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn image_must_be_an_image_attachment_of_the_same_channel() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let human = mk(&pool, "img-human", "human").await;
    let me = mk(&pool, "img-agent", "agent").await;
    let here = channel(&pool, "img-here", &human.id).await;
    let there = channel(&pool, "img-there", &human.id).await;
    let here_msg = message(&pool, &here, &human.id).await;
    let there_msg = message(&pool, &there, &human.id).await;

    let post = |extra: Value| {
        let mut args = json!({ "channelId": here, "body": "see the picture" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (st, me) = (&st, me.clone());
        async move {
            answer(st, &me, &args, None, None, false)
                .await
                .expect("answered")
        }
    };

    // 받는 것 ① 같은 채널 글에 이미 붙은 png(대소문자·인자 섞인 content_type 도 그림이다).
    let ok_png = attachment(
        &pool,
        Some(&here_msg),
        &human.id,
        "Image/PNG; charset=binary",
    )
    .await;
    let before = count(&pool, &here, &me.id).await;
    let r = post(json!({ "ui": ui(&ok_png) })).await;
    assert!(!r.contains("ui_invalid"), "{r}");
    assert_eq!(count(&pool, &here, &me.id).await, before + 1, "{r}");

    // 받는 것 ② 이 글의 attachmentIds 로 막 올린 webp — 같은 글에 붙는다.
    let fresh = attachment(&pool, None, &me.id, "image/webp").await;
    let r = post(json!({ "ui": ui(&fresh), "attachmentIds": [fresh] })).await;
    assert!(!r.contains("ui_invalid"), "{r}");
    let attached_to: Option<String> =
        sqlx::query_scalar("select m.channel_id::text from attachment a join message m on m.id = a.message_id where a.id = $1::uuid")
            .bind(&fresh)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(attached_to.as_deref(), Some(here.as_str()));

    // 거절하는 것 — 각각 글이 남지 않고, 붙이려던 업로드도 붙지 않는다(롤백).
    let other_channel = attachment(&pool, Some(&there_msg), &human.id, "image/png").await;
    let unattached = attachment(&pool, None, &me.id, "image/png").await;
    let not_image = attachment(&pool, Some(&here_msg), &human.id, "text/plain").await;
    let svg = attachment(&pool, Some(&here_msg), &human.id, "image/svg+xml").await;
    let deleted_msg = message(&pool, &here, &human.id).await;
    let on_deleted = attachment(&pool, Some(&deleted_msg), &human.id, "image/png").await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&deleted_msg)
        .execute(&pool)
        .await
        .unwrap();
    let missing = "0b6f8d2e-3c1a-4f5e-9a7b-1c2d3e4f5a6b".to_string();
    for (why, id) in [
        ("other channel", &other_channel),
        (
            "unattached upload of someone not in attachmentIds",
            &unattached,
        ),
        ("not an image", &not_image),
        ("svg is a document", &svg),
        ("attached to a deleted message", &on_deleted),
        ("no such attachment", &missing),
    ] {
        let before = count(&pool, &here, &me.id).await;
        let r = post(json!({ "ui": ui(id) })).await;
        assert!(
            r.contains("ui_invalid") && r.contains("bad_image"),
            "{why}: {r}"
        );
        assert_eq!(
            count(&pool, &here, &me.id).await,
            before,
            "{why}: nothing posted"
        );
    }

    // 이 글에 붙이려던 업로드가 있어도 그림 하나가 틀리면 전부 롤백 — 업로드는 안 붙은 채 남는다.
    let fresh2 = attachment(&pool, None, &me.id, "image/png").await;
    let r = post(json!({ "ui": ui(&other_channel), "attachmentIds": [fresh2] })).await;
    assert!(r.contains("bad_image"), "{r}");
    let still: Option<String> =
        sqlx::query_scalar("select message_id::text from attachment where id = $1::uuid")
            .bind(&fresh2)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(still, None, "rolled back: the upload stays unattached");
}
