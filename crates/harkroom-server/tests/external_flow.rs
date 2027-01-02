//! 외부 실행 에이전트의 웹훅 보내기 — 관리 API 로 봇을 세우고, 사람이 부르고, 워커가 보낸다.
//! 운영 전송기의 주소 검사·TLS 는 `core/external_webhook.rs` 의 단위 시험이 본다.
// HARKROOM_TEST_DATABASE_URL 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;
#[path = "common/external.rs"]
mod external;

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use external::{channel, one, person, pool, run, switch};
use harkroom_server::auth::AuthPools;
use harkroom_server::core::agent_delete::remove_agent;
use harkroom_server::core::external_admin::{self, AdminState};
use harkroom_server::core::external_seal::WebhookBox;
use harkroom_server::core::external_webhook::Outcome;
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::loops::external_delivery::{Send1, Worker};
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
    );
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
    run(
        &x.p,
        "insert into external_delivery(event_id, agent_id, kind, caller_id) \
         values ('evt_' || md5(random()::text), $1::uuid, 'test', $2::uuid)",
        &[&bot, &x.owner],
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
