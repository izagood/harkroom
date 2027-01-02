//! 외부 실행 에이전트의 전 과정을 실제 스키마와 로컬 HTTP 로 본다: 관리 API → 멘션 → 웹훅 → `/bot/mcp` 로 읽기 → 답.
//! 웹훅은 이 시험이 띄운 로컬 서버가 받는다(운영 전송기의 주소 검사·TLS 는 `core/external_webhook.rs` 의 단위 시험이 본다).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;
#[path = "common/external.rs"]
mod external;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use external::{channel, one, person, pool, rpc, run, switch, wakes};
use harkroom_server::auth::AuthPools;
use harkroom_server::core::agent_delete::remove_agent;
use harkroom_server::core::external_admin::{self, AdminState};
use harkroom_server::core::external_bot::{self, BotState, HttpsCheck};
use harkroom_server::core::external_seal::WebhookBox;
use harkroom_server::core::external_webhook::Outcome;
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::loops::external_delivery::{Send1, Worker, prune};
use harkroom_server::trust_proxy::TrustProxy;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// 정해 둔 결과를 차례로 돌려주는 가짜 전송. 비면 200.
#[derive(Default)]
struct Script {
    next: Mutex<Vec<Outcome>>,
    seen: Mutex<Vec<(String, String, String)>>,
}

impl Script {
    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
    fn plan(&self, o: &[Outcome]) {
        *self.next.lock().unwrap() = o.iter().rev().copied().collect();
    }
}

impl Send1 for Script {
    fn send<'a>(
        &'a self,
        url: &'a str,
        key: &'a str,
        body: Bytes,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        self.seen.lock().unwrap().push((
            url.to_owned(),
            key.to_owned(),
            String::from_utf8(body.to_vec()).unwrap(),
        ));
        let out = self.next.lock().unwrap().pop();
        Box::pin(async move {
            tokio::task::yield_now().await;
            out.unwrap_or(Outcome::Status(200))
        })
    }
}

/// 실제 HTTP 로 로컬 서버에 보낸다.
struct Local(String);

impl Send1 for Local {
    fn send<'a>(
        &'a self,
        _url: &'a str,
        key: &'a str,
        body: Bytes,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        Box::pin(async move {
            let auth = format!("Bearer {key}");
            let body = String::from_utf8(body.to_vec()).unwrap();
            let (s, _, _) = common::send(
                &self.0,
                Method::POST,
                "/hook",
                &[("authorization", auth.as_str())],
                &body,
            )
            .await;
            Outcome::Status(s.as_u16())
        })
    }
}

struct X {
    p: PgPool,
    base: String,
    seal: Arc<WebhookBox>,
    script: Arc<Script>,
    worker: Arc<Worker>,
    owner: String,
    channel: String,
}

const HOOK: &str = "https://hook.example.com/in";
const KEY: &str = "fake-webhook-key";

async fn world() -> Option<X> {
    let p = pool().await?;
    harkroom_server::core::external_live::set_ready(true);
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
    )
    .merge(external_bot::routes(bot_state(&p)).router);
    let base = format!("http://{}", common::serve(app).await);
    let owner = person(&p, "ef-owner", "owner").await;
    let channel = channel(&p, "ef-lab").await;
    let script = Arc::new(Script::default());
    let worker = Arc::new(Worker::new(p.clone(), seal.clone(), script.clone()));
    Some(X {
        p,
        base,
        seal,
        script,
        worker,
        owner,
        channel,
    })
}

fn bot_state(p: &PgPool) -> Arc<BotState> {
    Arc::new(BotState {
        pool: p.clone(),
        trust: Arc::new(TrustProxy::None),
        https: HttpsCheck::Off,
        limiter: Default::default(),
        reads: Default::default(),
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

    async fn rpc(&self, token: &str, method: &str, params: Value) -> (StatusCode, Value) {
        rpc(&self.base, token, &[], method, params).await
    }

    /// 도구를 부르고 답(JSON)만.
    async fn tool(&self, token: &str, name: &str, args: Value) -> Value {
        let (s, v) = self
            .rpc(
                token,
                "tools/call",
                json!({ "name": name, "arguments": args }),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn code(&self, token: &str, name: &str, args: Value) -> String {
        let v = self.tool(token, name, args).await;
        v["error"]["code"]
            .as_str()
            .map_or_else(|| "ok".to_owned(), str::to_owned)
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

    /// 가장 새 이벤트의 `(event_id, 상태, 까닭)`.
    async fn last(&self, bot: &str) -> (String, String, String) {
        sqlx::query_as(
            "select event_id, status, coalesce(reason, '') from external_delivery where agent_id = $1::uuid \
              order by created_at desc, id limit 1",
        )
        .bind(bot)
        .fetch_one(&self.p)
        .await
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

    async fn sweep(&self) -> usize {
        self.worker.sweep().await.unwrap()
    }
}

#[tokio::test]
async fn a_mention_goes_out_is_read_and_answered_once() {
    let Some(x) = world().await else { return };
    // 웹훅을 받는 로컬 서버.
    let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let sink = got.clone();
    let hook = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |h: axum::http::HeaderMap, b: String| {
            let sink = sink.clone();
            async move {
                let a = h["authorization"].to_str().unwrap().to_owned();
                sink.lock().unwrap().push((a, b));
                StatusCode::NO_CONTENT
            }
        }),
    );
    let local = Local(format!("http://{}", common::serve(hook).await));
    let worker = Worker::new(x.p.clone(), x.seal.clone(), Arc::new(local));
    let event = |i: usize| {
        let (a, b) = got.lock().unwrap()[i].clone();
        assert_eq!(a, format!("Bearer {KEY}"));
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 1, "{b}");
        v["event_id"].as_str().unwrap().to_owned()
    };

    let (bot, token) = x.bot("ef-bot", None).await;
    // 연결 확인 — 봇이 꺼져 있어도 된다. 채널에는 아무 글도 남지 않는다.
    x.ok(
        Method::POST,
        format!("/external-agents/{bot}/test"),
        Value::Null,
    )
    .await;
    assert_eq!(worker.sweep().await.unwrap(), 1);
    let e = event(0);
    let v = x.tool(&token, "get_event", json!({ "event_id": e })).await;
    assert_eq!(v["question"], "m1");
    let r = x
        .tool(&token, "reply", json!({ "event_id": e, "body": "연결됨" }))
        .await;
    assert_eq!(r["status"], "recorded");
    let v = x
        .ok(Method::GET, format!("/external-agents/{bot}"), Value::Null)
        .await;
    assert_eq!(v["test"]["status"], "answered");
    assert_eq!(v["state"], "off");
    assert_eq!(
        one(&x.p, "select count(*)::text from message", &[]).await,
        "0"
    );

    // 초대 전 글 → 허용 → 부르기.
    let root = x
        .say("ef-owner", &x.channel, "초대 전 비밀 이야기", None)
        .await;
    let root = root["id"].as_str().unwrap().to_owned();
    x.ok(
        Method::PUT,
        format!("/external-agents/{bot}/channel"),
        json!({ "channelId": x.channel, "confirmName": "ef-lab" }),
    )
    .await;
    x.ok(
        Method::POST,
        format!("/external-agents/{bot}/on"),
        Value::Null,
    )
    .await;
    let mate = one(
        &x.p,
        "insert into account(handle, display_name, kind) values ('ef-mate', 'ef-mate', 'agent') returning id::text",
        &[],
    )
    .await;
    run(
        &x.p,
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')",
        &[&mate, &x.owner],
    )
    .await;
    x.say(
        "ef-owner",
        &x.channel,
        "키는 ghp_0123456789abcdefghijklmnopqrstuvwxyz 야",
        Some(&root),
    )
    .await;
    // 카드·부름 표지·처음 보는 종류·지운 글은 나가지 않는다.
    for (meta, body) in [
        (r#"{"callExpect":"none"}"#, "숨김1"),
        (r#"{"ask":{"x":1}}"#, "숨김2"),
        (r#"{"kind":"someday"}"#, "숨김3"),
        (r#"{"kind":"failure"}"#, "숨김4"),
        (r#"{"kind":"report"}"#, "보고 글"),
    ] {
        run(
            &x.p,
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, 'user', $5::jsonb)",
            &[&x.channel, &root, &mate, body, meta],
        )
        .await;
    }
    let asked = x
        .say("ef-owner", &x.channel, "@ef-bot 요약해 줘", Some(&root))
        .await;
    assert!(asked["meta"]["mentionDenied"].is_null(), "{asked}");
    x.say("ef-owner", &x.channel, "부른 뒤의 글", Some(&root))
        .await;
    assert_eq!(x.events(&bot).await, 2);
    assert_eq!(worker.sweep().await.unwrap(), 1);
    let e = event(1);
    let v = x.tool(&token, "get_event", json!({ "event_id": e })).await;
    let all = v.to_string();
    for gone in [
        "초대 전",
        "숨김",
        "부른 뒤의 글",
        "ghp_0123456789",
        "meta",
        &root,
    ] {
        assert!(!all.contains(gone), "{gone}: {all}");
    }
    let m = v["messages"].as_array().unwrap();
    assert_eq!(m.len(), 3, "{all}");
    assert_eq!(m[1]["text"], "보고 글");
    assert_eq!(m[2]["text"], "@ef-bot 요약해 줘");
    assert_eq!(
        (&v["question"], &v["asked_by"]),
        (&json!("m3"), &json!("ef-owner"))
    );
    let keys: Vec<&String> = m[0].as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 5, "{keys:?}");

    let before = wakes(&x.p, &mate).await;
    let body = format!("요약이다 @ef-mate @channel <@{mate}>");
    let r = x
        .tool(&token, "reply", json!({ "event_id": e, "body": body }))
        .await;
    assert_eq!(r["status"], "recorded");
    assert_eq!(wakes(&x.p, &mate).await, before);
    assert_eq!(wakes(&x.p, &x.owner).await, "1");
    let (text, external, lane): (String, String, String) = sqlx::query_as(
        "select body, meta->>'external', lane from message where author_id = $1::uuid",
    )
    .bind(&bot)
    .fetch_one(&x.p)
    .await
    .unwrap();
    assert!(
        text.ends_with("＠ef-mate") && !text.contains("<@"),
        "{text}"
    );
    assert_eq!((external.as_str(), lane.as_str()), ("true", "human"));
    // 답하면 바로 닫힌다.
    assert_eq!(
        x.code(&token, "reply", json!({ "event_id": e, "body": "또" }))
            .await,
        "already_replied"
    );
    assert_eq!(
        x.code(&token, "get_event", json!({ "event_id": e })).await,
        "event_closed"
    );
    let lines = one(
        &x.p,
        "select string_agg(body, '|') from message where kind = 'system' and meta ? 'externalCall'",
        &[],
    )
    .await;
    assert!(
        lines.starts_with("ef-bot이 답함 · ") && !lines.contains('|'),
        "{lines}"
    );
}

/// 봇의 답은 에이전트를 깨우지 않는다 — 스레드를 연 에이전트, 거기서 말하던 에이전트, 이름·id·채널 전체로 부른 에이전트 모두.
#[tokio::test]
async fn a_bot_answer_wakes_no_agent() {
    let Some(x) = world().await else { return };
    let (bot, token) = x.bot("ef-quiet", Some(&x.channel)).await;
    let mut agents = Vec::new();
    for handle in ["ef-opener", "ef-talker"] {
        let id: String = sqlx::query_scalar(
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        )
        .bind(handle)
        .fetch_one(&x.p)
        .await
        .unwrap();
        run(
            &x.p,
            "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')",
            &[&id, &x.owner],
        )
        .await;
        run(
            &x.p,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid) on conflict do nothing",
            &[&x.channel, &id],
        )
        .await;
        agents.push(id);
    }
    let root = one(
        &x.p,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, '연 글', 'user') returning id::text",
        &[&x.channel, &agents[0]],
    )
    .await;
    run(
        &x.p,
        "insert into message(channel_id, thread_root_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3::uuid, '말', 'user')",
        &[&x.channel, &root, &agents[1]],
    )
    .await;
    let calls = format!(
        "@ef-opener @ef-talker @channel <@{}> <@{}>",
        agents[0], agents[1]
    );
    let all = async || {
        let mut n = Vec::new();
        for a in &agents {
            // 에이전트의 깨움은 `wake` 줄이다. 알림 칸도 같이 본다.
            n.push(
                one(
                    &x.p,
                    "select concat_ws('/', (select count(*) from wake where account_id = $1::uuid), (select count(*) from inbox where account_id = $1::uuid))",
                    &[a],
                )
                .await,
            );
        }
        // 예약·깨움·위임 줄도 생기지 않는다.
        n.push(
            one(
                &x.p,
                "select concat_ws('/', (select count(*) from agent_wake), (select count(*) from wake), (select count(*) from team_delegation))",
                &[],
            )
            .await,
        );
        n
    };
    x.say("ef-owner", &x.channel, "@ef-quiet 봐 줘", Some(&root))
        .await;
    assert_eq!(x.sweep().await, 1);
    let (event, ..) = x.last(&bot).await;
    let before = all().await;
    let r = x
        .tool(&token, "reply", json!({ "event_id": event, "body": calls }))
        .await;
    assert_eq!(r["status"], "recorded", "{r}");
    assert_eq!(all().await, before);
    // 같은 글을 사람이 쓰면 둘 다 깨어난다 — 위 단언이 빈 것이 아님을 본다.
    x.say("ef-owner", &x.channel, &calls, Some(&root)).await;
    let after = all().await;
    for (b, a) in before.iter().zip(&after).take(agents.len()) {
        assert_ne!(b, a, "{before:?} {after:?}");
    }
}

#[tokio::test]
async fn retries_follow_the_table_and_stale_events_never_leave() {
    let Some(x) = world().await else { return };
    let (bot, _) = x.bot("ef-bot", Some(&x.channel)).await;
    let c = x.channel.clone();
    let on = || async {
        x.ok(
            Method::POST,
            format!("/external-agents/{bot}/on"),
            Value::Null,
        )
        .await;
    };
    // 한 번 부르고 끝까지 훑은 뒤 (보낸 수, 상태, 까닭, 봇 상태).
    let go = |plan: Vec<Outcome>| {
        let (x, c, bot) = (&x, &c, &bot);
        async move {
            let before = x.script.count();
            x.script.plan(&plan);
            x.say("ef-owner", c, "@ef-bot 해 줘", None).await;
            for _ in 0..6 {
                run(
                    &x.p,
                    "update external_delivery set next_attempt_at = now() where status = 'queued'",
                    &[],
                )
                .await;
                x.sweep().await;
            }
            let (_, s, r) = x.last(bot).await;
            let state = one(
                &x.p,
                "select state || coalesce(':' || paused_reason, '') from external_agent where account_id = $1::uuid",
                &[bot],
            )
            .await;
            (x.script.count() - before, format!("{s}:{r}"), state)
        }
    };
    use Outcome::*;
    let t = |n, s: &str, b: &str| (n, s.to_owned(), b.to_owned());
    assert_eq!(go(vec![Status(200)]).await, t(1, "accepted:", "on"));
    assert_eq!(
        go(vec![Uncertain("timeout")]).await,
        t(1, "uncertain:", "on")
    );
    assert_eq!(
        go(vec![NotSent("dns"), Status(503), Status(204)]).await,
        t(3, "accepted:", "on")
    );
    assert_eq!(
        go(vec![Status(429); 4]).await,
        t(4, "failed:http_error", "on")
    );
    assert_eq!(go(vec![Status(302)]).await, t(1, "failed:http_error", "on"));
    assert_eq!(
        go(vec![Rejected("blocked_address")]).await,
        t(1, "failed:blocked_address", "on")
    );
    assert_eq!(
        go(vec![Status(401)]).await,
        t(1, "failed:key_rejected", "paused:key_rejected")
    );
    on().await;
    for i in 1..=5 {
        let want = if i == 5 {
            "paused:repeated_failure"
        } else {
            "on"
        };
        assert_eq!(go(vec![Status(404)]).await, t(1, "failed:http_error", want));
    }
    on().await;
    let sent = x.script.count();
    run(
        &x.p,
        "update external_delivery set created_at = created_at - interval '1 hour'",
        &[],
    )
    .await;

    // 다시 보내기 전에 바뀐 것 — 한 건도 나가지 않는다.
    for (why, change, undo) in [
        (
            "message_deleted",
            "update message set deleted_at = now() where id = (select message_id from external_delivery order by created_at desc limit 1)",
            "",
        ),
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
            "too_old",
            "update external_delivery set created_at = created_at - interval '11 minutes' where status = 'queued'",
            "",
        ),
    ] {
        x.script.plan(&[NotSent("connect")]);
        x.say("ef-owner", &c, "@ef-bot 해 줘", None).await;
        x.sweep().await;
        run(
            &x.p,
            "update external_delivery set next_attempt_at = now() where status = 'queued'",
            &[],
        )
        .await;
        sqlx::query(change).execute(&x.p).await.unwrap();
        assert_eq!(x.sweep().await, 0, "{why}");
        let got = one(&x.p, "select string_agg(reason, ',') from external_delivery where status = 'canceled' and created_at > now() - interval '30 minutes' and reason = $1", &[why]).await;
        assert_eq!(got, why);
        if !undo.is_empty() {
            sqlx::query(undo).execute(&x.p).await.unwrap();
        }
    }
    assert_eq!(x.script.count(), sent + 4);

    // 전체 스위치를 끄고 11분 뒤 켜기 — 멘션과 연결 확인 모두 0건.
    x.say("ef-owner", &c, "@ef-bot 꺼지기 전", None).await;
    x.ok(
        Method::POST,
        format!("/external-agents/{bot}/test"),
        Value::Null,
    )
    .await;
    switch(&x.p, "off").await;
    assert_eq!(x.sweep().await, 0);
    x.age(11).await;
    switch(&x.p, "on").await;
    assert_eq!(x.sweep().await, 0);
    assert_eq!(x.script.count(), sent + 4);
    let n = one(
        &x.p,
        "select count(distinct kind)::text from external_delivery where reason = 'too_old' and created_at > now() - interval '13 minutes' and attempts = 0",
        &[],
    )
    .await;
    assert_eq!(n, "2");

    // 워커 둘이 같은 줄을 한 번만 보낸다. 보내다 죽은 줄은 다시 보내지 않는다.
    for _ in 0..8 {
        x.say("ef-owner", &c, "@ef-bot 여럿", None).await;
    }
    let sent = x.script.count();
    let other = Worker::new(x.p.clone(), x.seal.clone(), x.script.clone());
    let (a, b) = tokio::join!(x.worker.sweep(), other.sweep());
    assert_eq!(a.unwrap() + b.unwrap(), 8);
    assert_eq!(x.script.count(), sent + 8);
    run(&x.p, "update external_delivery set status = 'sending', locked_until = now() - interval '1 second' where status = 'accepted'", &[]).await;
    x.sweep().await;
    assert_eq!(x.script.count(), sent + 8);
    assert_eq!(x.last(&bot).await.1, "uncertain");
}

#[tokio::test]
async fn replies_and_withdrawals_never_cross() {
    let Some(x) = world().await else { return };
    let (bot, token) = x.bot("ef-bot", Some(&x.channel)).await;
    let c = x.channel.clone();
    let ask = || async {
        x.say("ef-owner", &c, "@ef-bot 해 줘", None).await;
        x.sweep().await;
        x.last(&bot).await.0
    };
    // 답 둘이 겹치면 글 하나. 읽기 10개를 겹쳐도 성공은 5번.
    let e = ask().await;
    let args = json!({ "event_id": e, "body": "답" });
    let read = json!({ "event_id": e });
    let reads =
        futures_util::future::join_all((0..10).map(|_| x.code(&token, "get_event", read.clone())))
            .await;
    assert_eq!(reads.iter().filter(|c| *c == "ok").count(), 5, "{reads:?}");
    let (a, b) = tokio::join!(
        x.code(&token, "reply", args.clone()),
        x.code(&token, "reply", args.clone())
    );
    let mut two = [a, b];
    two.sort();
    assert_eq!(two, ["already_replied", "ok"]);

    // 답과 끄기·허용 거두기를 겹친다. 거둔 일이 끝난 뒤에 저장된 답이 없어야 하고, 교착(40P01)이 없어야 한다.
    let replies = || async {
        one(
            &x.p,
            "select count(*)::text from message m join account a on a.id = m.author_id where a.handle like 'ef-%' and m.meta->>'external' = 'true'",
            &[],
        )
        .await
    };
    for round in 0..12 {
        let e = ask().await;
        let args = json!({ "event_id": e, "body": "답" });
        let path = if round % 2 == 0 { "off" } else { "channel" };
        let (m, url) = match path {
            "off" => (Method::POST, format!("/external-agents/{bot}/off")),
            _ => (Method::DELETE, format!("/external-agents/{bot}/channel")),
        };
        let (got, _, after) = tokio::join!(
            x.code(&token, "reply", args.clone()),
            tokio::time::sleep(std::time::Duration::from_millis(1)),
            async {
                x.ok(m, url, Value::Null).await;
                replies().await
            }
        );
        assert!(got == "ok" || got == "not_allowed", "{round} {got}");
        assert_eq!(
            replies().await,
            after,
            "{round}: a reply landed after the withdrawal"
        );
        assert_ne!(x.code(&token, "reply", args).await, "ok");
        if path == "channel" {
            x.ok(
                Method::PUT,
                format!("/external-agents/{bot}/channel"),
                json!({ "channelId": c, "confirmName": "ef-lab" }),
            )
            .await;
        }
        x.ok(
            Method::POST,
            format!("/external-agents/{bot}/on"),
            Value::Null,
        )
        .await;
        run(
            &x.p,
            "update external_delivery set created_at = created_at - interval '2 hours'",
            &[],
        )
        .await;
    }

    // 답과 봇 지우기를 겹친다.
    for round in 0..8 {
        let handle = format!("ef-gone{round}");
        let room = channel(&x.p, &format!("ef-room{round}")).await;
        let (bot, token) = x.bot(&handle, Some(&room)).await;
        x.say("ef-owner", &room, &format!("@{handle} 해 줘"), None)
            .await;
        x.sweep().await;
        let e = x.last(&bot).await.0;
        let args = json!({ "name": "reply", "arguments": { "event_id": e, "body": "답" } });
        let (got, after) = tokio::join!(x.rpc(&token, "tools/call", args), async {
            if round % 2 == 1 {
                tokio::time::sleep(std::time::Duration::from_millis(3)).await;
            }
            remove_agent(&x.p, &bot, "ef-owner", Some(&x.owner))
                .await
                .expect("delete does not deadlock")
                .expect("deleted");
            replies_of(&x.p, &bot).await
        });
        assert!(
            got.0 == StatusCode::OK || got.0 == StatusCode::UNAUTHORIZED,
            "{got:?}"
        );
        assert_eq!(replies_of(&x.p, &bot).await, after, "{round}");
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
        assert_eq!(
            x.rpc(&token, "tools/list", Value::Null).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
}

async fn replies_of(p: &PgPool, bot: &str) -> String {
    one(
        p,
        "select count(*)::text from message where author_id = $1::uuid",
        &[bot],
    )
    .await
}

#[tokio::test]
async fn silence_is_told_once_and_old_rows_are_removed() {
    let Some(x) = world().await else { return };
    let (bot, token) = x.bot("ef-bot", Some(&x.channel)).await;
    let c = x.channel.clone();
    let ask = || async {
        x.say("ef-owner", &c, "@ef-bot 해 줘", None).await;
        x.sweep().await;
        x.last(&bot).await.0
    };
    let e = ask().await;
    x.sweep().await;
    assert_eq!(wakes(&x.p, &x.owner).await, "0");
    x.age(4).await;
    for _ in 0..3 {
        x.sweep().await;
    }
    assert_eq!(x.last(&bot).await.1, "no_answer");
    assert_eq!(wakes(&x.p, &x.owner).await, "1");
    // 늦은 답이 같은 줄을 고친다. 읽기는 10분, 답은 40분까지.
    x.age(8).await;
    assert_eq!(
        x.code(&token, "get_event", json!({ "event_id": e })).await,
        "event_closed"
    );
    assert_eq!(
        x.code(&token, "reply", json!({ "event_id": e, "body": "늦은 답" }))
            .await,
        "ok"
    );
    let lines = one(
        &x.p,
        "select string_agg(meta->'externalCall'->>'state', ',') from message where kind = 'system' and meta ? 'externalCall'",
        &[],
    )
    .await;
    assert_eq!(lines, "answered");
    let e = ask().await;
    x.age(41).await;
    assert_eq!(
        x.code(
            &token,
            "reply",
            json!({ "event_id": e, "body": "너무 늦음" })
        )
        .await,
        "event_closed"
    );
    // 답과 기한이 겹치면 한쪽만 이긴다.
    for _ in 0..6 {
        let e = ask().await;
        run(
            &x.p,
            "update external_delivery set answer_due_at = now() where status = 'accepted'",
            &[],
        )
        .await;
        let before: i64 = wakes(&x.p, &x.owner).await.parse().unwrap();
        let (got, _) = tokio::join!(
            x.code(&token, "reply", json!({ "event_id": e, "body": "답" })),
            x.worker.expire()
        );
        assert_eq!(got, "ok");
        assert_eq!(x.last(&bot).await.1, "answered");
        let after: i64 = wakes(&x.p, &x.owner).await.parse().unwrap();
        assert!((1..=2).contains(&(after - before)), "{before} {after}");
        run(
            &x.p,
            "update external_delivery set created_at = created_at - interval '2 hours'",
            &[],
        )
        .await;
    }
    // 꺼진 봇의 실제 이벤트는 거절, 모르는 이벤트와 남의 이벤트는 같은 답.
    let e = ask().await;
    x.ok(
        Method::POST,
        format!("/external-agents/{bot}/off"),
        Value::Null,
    )
    .await;
    for tool in ["get_event", "reply"] {
        assert_eq!(
            x.code(&token, tool, json!({ "event_id": e, "body": "답" }))
                .await,
            "not_allowed"
        );
    }
    let (_, other) = x.bot("ef-two", None).await;
    for (t, e) in [
        (&other, e.as_str()),
        (&token, "evt_00000000000000000000000000000000"),
    ] {
        assert_eq!(
            x.code(t, "get_event", json!({ "event_id": e })).await,
            "unknown_event"
        );
    }
    // 7일 정리는 전체 스위치가 꺼져 있어도 돈다.
    switch(&x.p, "off").await;
    let all = x.events(&bot).await;
    assert_eq!(prune(&x.p).await.unwrap(), 0);
    x.age(8 * 24 * 60).await;
    assert_eq!(prune(&x.p).await.unwrap() as i64, all);
}
