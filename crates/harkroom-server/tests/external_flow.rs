//! 외부 실행 에이전트의 전 과정을 실제 스키마와 로컬 HTTP 로 본다: 관리 API → 멘션 → 웹훅 → `/bot/mcp` 로 읽기 → 답.
//! 웹훅은 이 시험이 띄운 로컬 서버가 받는다(운영 전송기의 주소 검사·TLS 는 `core/external_webhook.rs` 의 단위 시험이 본다).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::agent_delete::remove_agent;
use harkroom_server::core::external_admin::{self, AdminState};
use harkroom_server::core::external_bot::{self, BotState, HttpsCheck};
use harkroom_server::core::external_live::{Purpose, live};
use harkroom_server::core::external_seal::{Sealed, WebhookBox};
use harkroom_server::core::external_webhook::Outcome;
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::core::switches;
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

async fn one(p: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(p).await.unwrap()
}

async fn run(p: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.execute(p).await.unwrap();
}

async fn switch(p: &PgPool, v: &str) {
    run(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_EXTERNAL_AGENTS', 'all', $1) \
         on conflict (key, scope) do update set value = excluded.value",
        &[v],
    )
    .await;
    switches::reload(p).await.unwrap();
}

async fn person(p: &PgPool, handle: &str, role: &str) -> String {
    let id = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner', 'admin')) returning id::text",
        &[handle, role],
    )
    .await;
    run(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&format!("web-{handle}")), &id],
    )
    .await;
    id
}

async fn channel(p: &PgPool, name: &str) -> String {
    one(
        p,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'public') returning id::text",
        &[name],
    )
    .await
}

async fn world() -> Option<X> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let p = sqlx::postgres::PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await
        .unwrap();
    switch(&p, "on").await;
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
    .merge(external_bot::routes(bot_state(&p, HttpsCheck::Off, TrustProxy::None)).router);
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

fn bot_state(p: &PgPool, https: HttpsCheck, trust: TrustProxy) -> Arc<BotState> {
    Arc::new(BotState {
        pool: p.clone(),
        trust: Arc::new(trust),
        https,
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

async fn rpc(
    base: &str,
    token: &str,
    extra: &[(&str, &str)],
    method: &str,
    params: Value,
) -> (StatusCode, Value) {
    let auth = format!("Bearer {token}");
    let mut h = vec![
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    h.extend_from_slice(extra);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (s, _, b) = common::send(base, Method::POST, "/bot/mcp", &h, &body.to_string()).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

async fn wakes(p: &PgPool, who: &str) -> String {
    one(
        p,
        "select count(*)::text from inbox where account_id = $1::uuid",
        &[who],
    )
    .await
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

#[tokio::test]
async fn only_the_owners_direct_mention_becomes_an_event() {
    let Some(x) = world().await else { return };
    let (bot, _) = x.bot("ef-bot", Some(&x.channel)).await;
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
    assert!(x.seal.open(&x.owner, version, &s).is_none());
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
}

#[tokio::test]
async fn the_entry_takes_only_live_bot_tokens() {
    let Some(x) = world().await else { return };
    let (bot, token) = x.bot("ef-bot", None).await;
    let list = async |t: &str| x.rpc(t, "tools/list", Value::Null).await;
    let (s, v) = list(&token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 2);
    let (_, v) = x
        .rpc(
            &token,
            "initialize",
            json!({ "protocolVersion": "2025-03-26" }),
        )
        .await;
    assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
    // 봇의 켬·끔은 인증이 보지 않는다.
    run(
        &x.p,
        "update external_agent set state = 'paused', paused_reason = 'key_rejected'",
        &[],
    )
    .await;
    assert_eq!(list(&token).await.0, StatusCode::OK);
    run(
        &x.p,
        "update external_agent set state = 'off', paused_reason = null",
        &[],
    )
    .await;
    // 봇 토큰은 다른 길에서 통하지 않고, 다른 토큰은 여기서 통하지 않는다.
    let auth = format!("Bearer {token}");
    let h = [("authorization", auth.as_str())];
    for (m, path) in [
        (Method::GET, "/external-agents".to_owned()),
        (Method::POST, format!("/external-agents/{bot}/on")),
        (Method::POST, format!("/channels/{}/messages", x.channel)),
    ] {
        let (s, _, b) = common::send(&x.base, m, &path, &h, "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{path} {b}");
    }
    for bad in ["web-ef-owner", "hkbot_nope", ""] {
        assert_eq!(list(bad).await.0, StatusCode::UNAUTHORIZED, "{bad}");
    }
    let (s, _, _) = common::send(&x.base, Method::GET, "/bot/mcp", &h, "").await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    let big = "x".repeat(65 * 1024);
    let (s, _, _) = common::send(&x.base, Method::POST, "/bot/mcp", &h, &big).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    // 같은 주소에서 틀린 토큰이 넘쳐도 맞는 토큰은 통과한다.
    for _ in 0..20 {
        list("hkbot_wrong").await;
    }
    assert_eq!(list("hkbot_wrong").await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(list(&token).await.0, StatusCode::OK);

    // 계정 꺼짐·만료·폐기 401, 전체 스위치 404. 새 앱으로 나눠 세어 위의 429 와 섞이지 않게 한다.
    for (change, undo, want) in [
        (
            "update account set disabled_at = now() where handle = 'ef-bot'",
            "update account set disabled_at = null where handle = 'ef-bot'",
            401,
        ),
        (
            "update external_agent_token set created_at = now() - interval '91 days', expires_at = now() - interval '1 day'",
            "update external_agent_token set created_at = now(), expires_at = now() + interval '1 day'",
            401,
        ),
        (
            "update external_agent_token set revoked_at = now()",
            "update external_agent_token set revoked_at = null",
            401,
        ),
    ] {
        let app = external_bot::routes(bot_state(&x.p, HttpsCheck::Off, TrustProxy::None)).router;
        let base = format!("http://{}", common::serve(app).await);
        sqlx::query(change).execute(&x.p).await.unwrap();
        let (s, _) = rpc(&base, &token, &[], "tools/list", Value::Null).await;
        assert_eq!(s.as_u16(), want, "{change}");
        sqlx::query(undo).execute(&x.p).await.unwrap();
        let (s, _) = rpc(&base, &token, &[], "tools/list", Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{undo}");
    }
    // 평문 거절 — 켰을 때만, 믿는 프록시가 적은 머리만.
    for (check, trust, header, want) in [
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::All,
            ("x-forwarded-proto", "http"),
            403,
        ),
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::All,
            ("x-forwarded-proto", "https"),
            200,
        ),
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::None,
            ("x-forwarded-proto", "http"),
            200,
        ),
        (
            HttpsCheck::CfVisitor,
            TrustProxy::All,
            ("cf-visitor", r#"{"scheme":"http"}"#),
            403,
        ),
        (
            HttpsCheck::Off,
            TrustProxy::All,
            ("x-forwarded-proto", "http"),
            200,
        ),
    ] {
        let app = external_bot::routes(bot_state(&x.p, check, trust)).router;
        let base = format!("http://{}", common::serve(app).await);
        let (s, _) = rpc(&base, &token, &[header], "tools/list", Value::Null).await;
        assert_eq!(s.as_u16(), want, "{check:?} {header:?}");
    }
    switch(&x.p, "off").await;
    assert_eq!(list(&token).await.0, StatusCode::NOT_FOUND);
    assert_eq!(list("hkbot_wrong").await.0, StatusCode::NOT_FOUND);
    let (s, _) = x
        .api("ef-owner", Method::GET, "/external-agents", Value::Null)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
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
