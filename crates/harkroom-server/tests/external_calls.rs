//! 외부 실행 에이전트 부르기를 적는 조건 — 소유자가 허용한 채널에서 직접 멘션한 글만 한 줄이 된다.
// HARKROOM_TEST_DATABASE_URL 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;
#[path = "common/external.rs"]
mod external;

use axum::http::{Method, StatusCode};
use external::{channel, one, person, pool, run, seed_bot, wakes};
use harkroom_server::auth::AuthPools;
use harkroom_server::core::external_live::{Purpose, live, set_ready};
use harkroom_server::core::msg_post::{self, PostState, RestState};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

struct X {
    p: PgPool,
    base: String,
    owner: String,
    channel: String,
}

async fn world() -> Option<X> {
    let p = pool().await?;
    set_ready(true);
    let app = msg_post::routes(
        RestState {
            post: PostState {
                read: p.clone(),
                write: p.clone(),
                implicit_ok: true,
            },
            models: false,
            chat_decide: false,
            chat: None,
        },
        AuthPools {
            read: p.clone(),
            write: Some(p.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    )
    .router;
    let base = format!("http://{}", common::serve(app).await);
    let owner = person(&p, "ef-owner", "owner").await;
    let channel = channel(&p, "ef-lab").await;
    Some(X {
        p,
        base,
        owner,
        channel,
    })
}

impl X {
    async fn api(&self, who: &str, m: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let auth = format!("Bearer web-{who}");
        let text = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let h = [
            ("authorization", auth.as_str()),
            ("content-type", "application/json"),
        ];
        let h = if text.is_empty() { &h[..1] } else { &h[..] };
        let (s, _, b) = common::send(&self.base, m, path, h, &text).await;
        (s, serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn say(&self, who: &str, channel: &str, body: &str, root: Option<&str>) -> Value {
        let mut b = json!({ "body": body });
        if let Some(r) = root {
            b["threadRootId"] = json!(r);
        }
        let (s, v) = self
            .api(
                who,
                Method::POST,
                &format!("/channels/{channel}/messages"),
                b,
            )
            .await;
        assert!(s.is_success(), "{s} {v}");
        v
    }

    async fn events(&self, bot: &str) -> i64 {
        one(
            &self.p,
            "select count(*)::text from external_delivery where agent_id = $1::uuid",
            &[bot],
        )
        .await
        .parse()
        .unwrap()
    }

    /// 모든 줄의 시각을 `minutes` 만큼 옛것으로.
    async fn age(&self, minutes: i32) {
        sqlx::query(
            "update external_delivery set created_at = created_at - make_interval(mins => $1), \
                next_attempt_at = next_attempt_at - make_interval(mins => $1), \
                locked_until = locked_until - make_interval(mins => $1), \
                first_sent_at = first_sent_at - make_interval(mins => $1), \
                answer_due_at = answer_due_at - make_interval(mins => $1)",
        )
        .bind(minutes)
        .execute(&self.p)
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn only_the_owners_direct_mention_becomes_an_event() {
    let Some(x) = world().await else { return };
    let (bot, _) = seed_bot(&x.p, "ef-bot", &x.owner, Some(&x.channel)).await;
    let c = x.channel.clone();
    person(&x.p, "ef-admin", "admin").await;
    person(&x.p, "ef-member", "member").await;
    let elsewhere = channel(&x.p, "ef-other").await;
    for (who, at, body) in [
        ("ef-admin", &c, "@ef-bot 안녕"),
        ("ef-member", &c, "@ef-bot 안녕"),
        ("ef-owner", &elsewhere, "@ef-bot 안녕"),
        ("ef-owner", &c, "@channel 안녕"),
        ("ef-owner", &c, "`@ef-bot` 은 봇이다"),
        ("ef-owner", &c, "> @ef-bot 인용"),
    ] {
        x.say(who, at, body, None).await;
        assert_eq!(x.events(&bot).await, 0, "{who} {body}");
    }
    // 같은 멱등 키로 두 번 보내도 한 줄. 받은함 줄은 없다.
    for _ in 0..2 {
        let (s, _, b) = common::send(
            &x.base,
            Method::POST,
            &format!("/channels/{c}/messages"),
            &[
                ("authorization", "Bearer web-ef-owner"),
                ("content-type", "application/json"),
                ("idempotency-key", "same"),
            ],
            &json!({ "body": "@ef-bot 한 번" }).to_string(),
        )
        .await;
        assert!(s.is_success(), "{s} {b}");
    }
    assert_eq!(x.events(&bot).await, 1);
    assert_eq!(wakes(&x.p, &bot).await, "0");
    // 스레드 상한 10.
    let root = x.say("ef-owner", &c, "머리", None).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..12 {
        x.say("ef-owner", &c, "@ef-bot 또", Some(&root)).await;
    }
    assert_eq!(x.events(&bot).await, 11);

    // `live`: 보내기만 10분을 본다. 부른 사람의 지금 역할을 본다.
    let id = one(
        &x.p,
        "select id::text from external_delivery where agent_id = $1::uuid order by created_at limit 1",
        &[&bot],
    )
    .await;
    let mut conn = x.p.acquire().await.unwrap();
    let mut is = async |w| live(&mut conn, &id, w).await.unwrap();
    x.age(9).await;
    assert_eq!(is(Purpose::Send).await, Ok(()));
    x.age(2).await;
    assert_eq!(is(Purpose::Send).await, Err("too_old"));
    assert_eq!(is(Purpose::ReadOrReply).await, Ok(()));
    // 계정이 꺼지거나 봇이 꺼지거나 허용이 끝나거나 글이 지워지면 유효하지 않다.
    for (why, change, undo) in [
        (
            "bot_disabled",
            "update account set disabled_at = now() where handle = 'ef-bot'",
            "update account set disabled_at = null where handle = 'ef-bot'",
        ),
        (
            "bot_off",
            "update external_agent set state = 'off'",
            "update external_agent set state = 'on'",
        ),
        (
            "message_deleted",
            "update message set deleted_at = now() where id = (select message_id from external_delivery order by created_at limit 1)",
            "update message set deleted_at = null where deleted_at is not null",
        ),
    ] {
        sqlx::query(change).execute(&x.p).await.unwrap();
        assert_eq!(is(Purpose::ReadOrReply).await, Err(why));
        sqlx::query(undo).execute(&x.p).await.unwrap();
        assert_eq!(is(Purpose::ReadOrReply).await, Ok(()));
    }
    run(
        &x.p,
        "update account set role = 'member', is_admin = false where id = $1::uuid",
        &[&x.owner],
    )
    .await;
    assert_eq!(is(Purpose::ReadOrReply).await, Err("caller_not_allowed"));
    let n = x.events(&bot).await;
    x.say("ef-owner", &c, "@ef-bot 내려간 뒤", None).await;
    assert_eq!(x.events(&bot).await, n);
}
