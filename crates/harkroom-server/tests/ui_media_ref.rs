//! A2UI 카탈로그 v9 Video·AudioPlayer — `message.post` 의 `ui` 가 가리키는 영상·소리 첨부(와 Video 포스터 그림)가
//! **같은 채널의 살아 있는 글에 붙은, 형식이 맞는 첨부**일 때만 글이 서는지 실제 스키마에서 본다. 형식이 다르거나
//! 남의 채널이면 `ui_invalid`(영상·소리는 bad_media, 포스터는 bad_image)이고 글은 남지 않는다(롤백).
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

fn ui(comp: Value) -> Value {
    json!([
        {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID}},
        {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["t","m"]},
            {"id":"t","component":"Text","text":"media"},
            comp
        ]}}
    ])
}

fn video(id: &str, poster: Option<&str>) -> Value {
    let mut v = json!({"id":"m","component":"Video","attachmentId":id,"description":"Demo"});
    if let Some(p) = poster {
        v["posterAttachmentId"] = json!(p);
    }
    ui(v)
}

fn audio(id: &str) -> Value {
    ui(json!({"id":"m","component":"AudioPlayer","attachmentId":id,"description":"Notes"}))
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
async fn video_and_audio_must_be_media_attachments_of_the_same_channel() {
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
    let human = mk(&pool, "media-human", "human").await;
    let me = mk(&pool, "media-agent", "agent").await;
    let here = channel(&pool, "media-here", &human.id).await;
    let there = channel(&pool, "media-there", &human.id).await;
    let here_msg = message(&pool, &here, &human.id).await;
    let there_msg = message(&pool, &there, &human.id).await;

    let post = |extra: Value| {
        let mut args = json!({ "channelId": here, "body": "play this" });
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

    // 받는 것: 같은 채널의 mp4(+ png 포스터), 이 글로 막 올린 webm, 같은 채널의 mpeg 소리.
    let mp4 = attachment(&pool, Some(&here_msg), &human.id, "video/mp4").await;
    let poster = attachment(&pool, Some(&here_msg), &human.id, "image/png").await;
    let mpeg = attachment(&pool, Some(&here_msg), &human.id, "audio/mpeg").await;
    let fresh = attachment(&pool, None, &me.id, "video/webm").await;
    for (why, args) in [
        (
            "video with poster",
            json!({ "ui": video(&mp4, Some(&poster)) }),
        ),
        (
            "fresh upload in this post",
            json!({ "ui": video(&fresh, None), "attachmentIds": [fresh] }),
        ),
        ("audio", json!({ "ui": audio(&mpeg) })),
    ] {
        let before = count(&pool, &here, &me.id).await;
        let r = post(args).await;
        assert!(!r.contains("ui_invalid"), "{why}: {r}");
        assert_eq!(count(&pool, &here, &me.id).await, before + 1, "{why}: {r}");
    }

    // 거절하는 것 — 글이 남지 않는다.
    let other_channel = attachment(&pool, Some(&there_msg), &human.id, "video/mp4").await;
    let png = attachment(&pool, Some(&here_msg), &human.id, "image/png").await;
    let html = attachment(&pool, Some(&here_msg), &human.id, "text/html").await;
    let missing = "0b6f8d2e-3c1a-4f5e-9a7b-1c2d3e4f5a6b".to_string();
    for (why, ui, reason) in [
        (
            "video from another channel",
            video(&other_channel, None),
            "bad_media",
        ),
        ("an image is not a video", video(&png, None), "bad_media"),
        ("audio that is a video", audio(&mp4), "bad_media"),
        ("html is not audio", audio(&html), "bad_media"),
        ("no such attachment", audio(&missing), "bad_media"),
        (
            "poster that is a video",
            video(&mp4, Some(&mp4)),
            "bad_image",
        ),
    ] {
        let before = count(&pool, &here, &me.id).await;
        let r = post(json!({ "ui": ui })).await;
        assert!(r.contains("ui_invalid") && r.contains(reason), "{why}: {r}");
        assert_eq!(
            count(&pool, &here, &me.id).await,
            before,
            "{why}: nothing posted"
        );
    }
}
