//! 외부 실행 에이전트 관리 API — 로그인한 owner·admin 만, 비밀은 밖으로 나가지 않는다.
// HARKROOM_TEST_DATABASE_URL 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;
#[path = "common/external.rs"]
mod external;

use axum::http::{Method, StatusCode};
use external::{channel, one, person, pool, run, switch};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::agent_delete::remove_agent;
use harkroom_server::core::external_admin::{self, AdminState};
use harkroom_server::core::external_seal::{Sealed, WebhookBox};
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::trust_proxy::TrustProxy;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

struct X {
    p: PgPool,
    base: String,
    seal: Arc<WebhookBox>,
    channel: String,
}

const HOOK: &str = "https://hook.example.com/in";
const KEY: &str = "fake-webhook-key";

async fn world() -> Option<X> {
    let p = pool().await?;
    let dir = std::env::temp_dir().join(format!("external-flow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 시험 키 — 0 만 있는 32바이트.
    std::fs::write(dir.join("k1"), format!("{}=", "A".repeat(43))).unwrap();
    let seal = Arc::new(WebhookBox::load(dir.to_str().unwrap(), "k1").unwrap());
    let post = PostState {
        read: p.clone(),
        write: p.clone(),
        implicit_ok: true,
    };
    let auth = || AuthPools {
        read: p.clone(),
        write: Some(p.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(TrustProxy::None);
    let app = msg_post::routes(
        RestState {
            post: post.clone(),
            models: false,
            chat_decide: false,
            chat: None,
        },
        auth(),
        cors.clone(),
    )
    .router
    .merge(
        external_admin::routes(
            Arc::new(AdminState {
                post,
                seal: seal.clone(),
                trust: trust.clone(),
                public_url: Some("https://chat.example.com/".into()),
            }),
            auth(),
            cors,
        )
        .router,
    );
    let base = format!("http://{}", common::serve(app).await);
    person(&p, "ef-owner", "owner").await;
    let channel = channel(&p, "ef-lab").await;
    Some(X {
        p,
        base,
        seal,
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

    async fn ok(&self, m: Method, path: String, body: Value) -> Value {
        let (s, v) = self.api("ef-owner", m, &path, body).await;
        assert!(s.is_success(), "{path} {s} {v}");
        v
    }

    /// 켤 준비가 다 된 봇. `(id, 토큰)`.
    async fn bot(&self, handle: &str, channel: Option<&str>) -> (String, String) {
        let v = self
            .ok(
                Method::POST,
                "/external-agents".into(),
                json!({ "handle": handle, "displayName": handle }),
            )
            .await;
        let id = v["id"].as_str().unwrap().to_owned();
        let t = self
            .ok(
                Method::POST,
                format!("/external-agents/{id}/tokens"),
                Value::Null,
            )
            .await;
        self.ok(
            Method::PUT,
            format!("/external-agents/{id}/webhook"),
            json!({ "url": HOOK, "key": KEY }),
        )
        .await;
        if let Some(c) = channel {
            let name = one(
                &self.p,
                "select name from channel where id = $1::uuid",
                &[c],
            )
            .await;
            self.ok(
                Method::PUT,
                format!("/external-agents/{id}/channel"),
                json!({ "channelId": c, "confirmName": name }),
            )
            .await;
            self.ok(
                Method::POST,
                format!("/external-agents/{id}/on"),
                Value::Null,
            )
            .await;
        }
        (id, t["token"].as_str().unwrap().to_owned())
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
}

#[tokio::test]
async fn only_a_signed_in_admin_manages_a_bot_and_secrets_stay_in() {
    let Some(x) = world().await else { return };
    person(&x.p, "ef-admin", "admin").await;
    person(&x.p, "ef-member", "member").await;
    person(&x.p, "ef-guest", "guest").await;
    let (bot, token) = x.bot("ef-bot", Some(&x.channel)).await;
    let at = |s: &str| format!("/external-agents/{bot}{s}");
    for who in ["ef-member", "ef-guest"] {
        for (m, path) in [
            (Method::GET, "/external-agents".to_owned()),
            (Method::GET, at("")),
            (Method::POST, at("/on")),
            (Method::POST, at("/off")),
            (Method::POST, at("/tokens")),
            (Method::DELETE, at("/channel")),
        ] {
            let (s, _) = x.api(who, m, &path, Value::Null).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{who} {path}");
        }
    }
    // 에이전트의 토큰으로도 안 된다.
    let agent = one(&x.p, "insert into account(handle, display_name, kind, role, is_admin) values ('ef-agent', 'a', 'agent', 'member', false) returning id::text", &[]).await;
    run(
        &x.p,
        "insert into agent_config(account_id) values ($1::uuid)",
        &[&agent],
    )
    .await;
    run(
        &x.p,
        "insert into pat(account_id, token_hash, label) values ($1::uuid, $2, 'web')",
        &[&agent, &hash_token("web-ef-agent")],
    )
    .await;
    let (s, _) = x
        .api("ef-agent", Method::GET, "/external-agents", Value::Null)
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // 다른 admin 은 끄기·폐기·거두기만.
    for (m, path, body, want) in [
        (Method::POST, at("/on"), Value::Null, StatusCode::FORBIDDEN),
        (
            Method::POST,
            at("/tokens"),
            Value::Null,
            StatusCode::FORBIDDEN,
        ),
        (
            Method::POST,
            at("/test"),
            Value::Null,
            StatusCode::FORBIDDEN,
        ),
        (
            Method::PUT,
            at("/webhook"),
            json!({ "url": HOOK, "key": "k" }),
            StatusCode::FORBIDDEN,
        ),
        (Method::POST, at("/off"), Value::Null, StatusCode::OK),
        (Method::DELETE, at("/channel"), Value::Null, StatusCode::OK),
    ] {
        let (s, v) = x.api("ef-admin", m, &path, body).await;
        assert_eq!(s, want, "{path} {v}");
    }
    // 비밀은 응답·감사에 없다.
    let v = x.ok(Method::GET, at(""), Value::Null).await;
    let audit = one(
        &x.p,
        "select string_agg(detail::text, ' ') from audit_log where action like 'external_agent.%'",
        &[],
    )
    .await;
    for secret in [token.as_str(), KEY, HOOK, &hash_token(&token)] {
        assert!(!v.to_string().contains(secret) && !audit.contains(secret));
    }
    assert_eq!(v["webhookHost"], "hook.example.com");
    assert_eq!(v["botUrl"], "https://chat.example.com/bot/mcp");
    assert_eq!(v["tokens"].as_array().unwrap().len(), 1);
    // 봉인은 그 봇·그 판에서만 열린다.
    let (url, key, version): (String, String, i32) = sqlx::query_as(
        "select webhook_url_sealed, webhook_key_sealed, webhook_version from external_agent where account_id = $1::uuid",
    )
    .bind(&bot)
    .fetch_one(&x.p)
    .await
    .unwrap();
    let s = Sealed { url, key };
    assert_eq!(x.seal.open(&bot, version, &s).unwrap().url.as_str(), HOOK);
    assert!(x.seal.open(&agent, version, &s).is_none());
    assert!(x.seal.open(&bot, version + 1, &s).is_none());
    let swapped = Sealed {
        url: s.key.clone(),
        key: s.url.clone(),
    };
    assert!(x.seal.open(&bot, version, &swapped).is_none());
    // 토큰은 둘까지.
    x.ok(Method::POST, at("/tokens"), Value::Null).await;
    let (s, v) = x
        .api("ef-owner", Method::POST, &at("/tokens"), Value::Null)
        .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::CONFLICT, &json!("too_many_tokens"))
    );

    // 허용할 수 없는 채널.
    let mk = |sql: &'static str| one(&x.p, sql, &[]);
    let dm = mk("insert into channel(name, kind) values ('ef-dm', 'dm') returning id::text").await;
    let old = mk("insert into channel(name, kind, archived_at) values ('ef-old', 'standard', now()) returning id::text").await;
    let hidden = mk("insert into channel(name, kind, visibility) values ('ef-hidden', 'standard', 'private') returning id::text").await;
    let system = mk("insert into channel(name, kind, system_for) select 'ef-system', 'standard', id from account where handle = 'ef-owner' returning id::text").await;
    for (ch, name, want) in [
        (&dm, "ef-dm", StatusCode::NOT_FOUND),
        (&old, "ef-old", StatusCode::BAD_REQUEST),
        (&system, "ef-system", StatusCode::BAD_REQUEST),
        (&hidden, "ef-hidden", StatusCode::NOT_FOUND),
        (&x.channel, "틀린 이름", StatusCode::BAD_REQUEST),
        (&x.channel, "ef-lab", StatusCode::OK),
    ] {
        let (s, v) = x
            .api(
                "ef-owner",
                Method::PUT,
                &at("/channel"),
                json!({ "channelId": ch, "confirmName": name }),
            )
            .await;
        assert_eq!(s, want, "{name} {v}");
    }
    // 허용과 글쓰기가 겹쳐도, 시작 위치보다 앞선 글은 모두 그 이하의 번호다.
    let from: i64 = sqlx::query_scalar(
        "select from_seq from external_agent_channel where agent_id = $1::uuid and ended_at is null",
    )
    .bind(&bot)
    .fetch_one(&x.p)
    .await
    .unwrap();
    let m = x.say("ef-owner", &x.channel, "뒤의 글", None).await;
    assert!(m["seq"].as_i64().unwrap() > from);
    // 트리거 함수는 아무나 못 부르고, 인증이 쓰는 함수는 그대로다.
    let acl = one(
        &x.p,
        "select concat_ws(',', has_function_privilege('public', 'external_member_needs_allow()', 'execute'), \
            has_function_privilege('public', 'external_member_left()', 'execute'), \
            has_function_privilege('public', 'is_external_agent(uuid)', 'execute'))",
        &[],
    )
    .await;
    assert_eq!(acl, "f,f,t");

    // 지우면 토큰·웹훅 값·허용이 남지 않는다.
    remove_agent(&x.p, &bot, "ef-owner", None)
        .await
        .unwrap()
        .expect("deleted");
    let left = one(
        &x.p,
        "select (select count(*) from external_agent_token where agent_id = $1::uuid and revoked_at is null)::text \
             || (select count(*) from external_agent_channel where agent_id = $1::uuid and ended_at is null)::text \
             || (select count(*) from external_agent where account_id = $1::uuid and (state <> 'off' or webhook_url_sealed is not null \
                   or webhook_key_sealed is not null or webhook_host is not null))::text",
        &[&bot],
    )
    .await;
    assert_eq!(left, "000");
    switch(&x.p, "off").await;
    let (s, _) = x
        .api("ef-owner", Method::GET, "/external-agents", Value::Null)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// 허용 거두기와 봇 초대가 겹쳐도 허용 없는 멤버가 남지 않는다.
#[tokio::test]
async fn an_invite_never_outlives_the_allowance() {
    let Some(x) = world().await else { return };
    let (bot, _) = x.bot("ef-bot", Some(&x.channel)).await;
    for round in 0..12 {
        let invite = sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid) on conflict do nothing",
        )
        .bind(&x.channel)
        .bind(&bot)
        .execute(&x.p);
        let (_, _) = tokio::join!(
            invite,
            x.ok(
                Method::DELETE,
                format!("/external-agents/{bot}/channel"),
                Value::Null
            )
        );
        let n = one(
            &x.p,
            "select count(*)::text from channel_member where account_id = $1::uuid",
            &[&bot],
        )
        .await;
        assert_eq!(n, "0", "{round}");
        x.ok(
            Method::PUT,
            format!("/external-agents/{bot}/channel"),
            json!({ "channelId": x.channel, "confirmName": "ef-lab" }),
        )
        .await;
    }
}
