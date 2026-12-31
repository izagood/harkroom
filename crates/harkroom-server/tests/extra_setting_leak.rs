//! 키의 추가 설정 값이 에이전트의 글·푸시 미리보기·설정 기록에서 키 값처럼 막히는지 실제 Postgres 로 본다. 무엇을 비밀로 보는지는
//! `harkroom_proto::exec_key_env_secret` 의 단위 시험이, 봉인된 줄을 여는 것은 `core/leak_guard.rs` 의 단위 시험이 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use harkroom_server::auth::Auth;
use harkroom_server::core::leak_guard::LeakGuard;
use harkroom_server::core::mcp::route::{McpState, handle};
use harkroom_server::core::mcp::settings::{CHANGE, enable, handle as settings};
use harkroom_server::loops::push::{self, PushSender, PushSweeper};
use harkroom_server::push::apns::{ApnsResult, ApnsSendInput};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use setting_world::{World, build};
use std::sync::{Arc, Mutex};

mod common;
mod setting_world;

const TOKEN: &str = "opaque-value-1";
const PLAIN: &str = "region us-east-1 debug true level 1";

/// 키 하나와 그 추가 설정을 둘째 에이전트에게 준다. 키 값의 봉투는 일부러 열리지 않는 글이다 — 걸리면 추가 설정 때문이다.
async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = keys_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    enable();
    let x = build(&url).await;
    let env =
        json!({ "MY_TOKEN": TOKEN, "AWS_REGION": "us-east-1", "DEBUG": "true", "LEVEL": "1" })
            .to_string();
    x.run(
        "with s as (insert into secret(name, kind, owner_account_id) \
             values ('gateway', 'text', $1::uuid) returning id, name), \
           g as (insert into secret_grant(secret_id, agent_id, granted_by) select id, $2::uuid, $1::uuid from s) \
         insert into exec_key_link(name, base_url, secret_id, secret_name, created_by, env) \
         select 'gateway', 'https://gw.example.com', id, name, $1::uuid, $3::jsonb from s",
        &[&x.a.0.id, &x.second.id, &env],
    )
    .await;
    Some(x)
}

fn keys_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("extra-setting-leak-{}", std::process::id()))
}

#[tokio::test]
async fn an_agent_cannot_write_the_value_through_mcp() {
    let Some(x) = world().await else { return };
    let guard = Arc::new(LeakGuard::load(x.pool.clone()).await.unwrap());
    assert!(guard.is_on());
    assert!(guard.has_needles(&x.second.id).await.unwrap());
    assert!(!guard.has_needles(&x.third.id).await.unwrap());
    let writes = harkroom_server::core::mcp::writes::McpWrites {
        leak: Some(guard),
        ..Default::default()
    };
    let mark = harkroom_server::core::relay_live::PresenceMark::new(
        x.pool.clone(),
        None,
        Arc::new(|_, _| {}),
    );
    writes.presence.set(mark).ok().unwrap();
    let state = McpState {
        pool: x.pool.clone(),
        writes,
    };
    let refused = async |who: &harkroom_server::auth::Account, text: &str| {
        let rpc = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "message.post", "arguments": {"channelId": x.ch, "body": text}}});
        let mut req = axum::http::Request::post("/mcp")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(Body::from(rpc.to_string()))
            .unwrap();
        req.extensions_mut().insert(Auth {
            account: Some(who.clone()),
            ..Auth::default()
        });
        let from = ConnectInfo("127.0.0.1:9".parse().unwrap());
        let res = handle(State(state.clone()), from, req).await;
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!text.contains(TOKEN), "{text}");
        text.contains("secret_in_body")
    };
    assert!(refused(&x.second, &format!("it printed {TOKEN}")).await);
    assert!(!refused(&x.second, PLAIN).await);
    // 이 키를 받지 않은 에이전트에게는 알리지 않는다.
    assert!(!refused(&x.third, &format!("it printed {TOKEN}")).await);
    let logged: Vec<String> = sqlx::query_scalar(
        "select secret_name from secret_access_log where reason = 'leak_blocked' and agent_id = $1::uuid",
    )
    .bind(&x.second.id)
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(logged, ["gateway"]);
}

#[tokio::test]
async fn the_value_is_withheld_from_the_setting_record() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let guard = Arc::new(LeakGuard::load(x.pool.clone()).await.unwrap());
    let args = json!({ "changes": [
        { "op": "update", "agentId": x.second.id, "instructions": format!("log in with {TOKEN}") },
        { "op": "update", "agentId": x.third.id, "instructions": PLAIN },
    ] });
    let op = Some(x.operator.as_str());
    let out = settings(&x.st, Some(guard), &x.bot, CHANGE, &args, op, Some(&m))
        .await
        .expect("db error");
    assert!(!out.contains(TOKEN), "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    let got: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        got["applied"][0]["fields"],
        json!({ "instructions": { "withheld": true } }),
        "{got}"
    );
    assert_ne!(
        got["applied"][1]["fields"],
        json!({ "instructions": { "withheld": true } }),
        "{got}"
    );
}

#[derive(Clone, Default)]
struct Sent(Arc<Mutex<Vec<String>>>);

impl PushSender for Sent {
    async fn send<'a>(&'a self, input: ApnsSendInput<'a>) -> ApnsResult {
        self.0
            .lock()
            .unwrap()
            .push(json!(input.payload).to_string());
        ApnsResult {
            status: 200,
            reason: None,
        }
    }
}

#[tokio::test]
async fn the_value_is_left_out_of_the_push_preview() {
    let Some(x) = world().await else { return };
    let owner = &x.a.0.id;
    x.run(
        "with s as (insert into session(token_hash, account_id, expires_at) \
             values ('extra-setting-leak', $1::uuid, now() + interval '1 day') returning token_hash) \
         insert into push_device(account_id, session_token_hash, platform, apns_env, token, prefs) \
         select $1::uuid, token_hash, 'ios', 'sandbox', repeat('ab', 32), '{\"preview\": true}'::jsonb from s",
        &[owner],
    )
    .await;
    let dir = keys_dir();
    let guard = push::LeakGuard::load(dir.to_str(), None).unwrap();
    assert!(guard.is_on());
    let sent = Sent::default();
    let sweeper = PushSweeper::new(x.pool.clone(), sent.clone(), guard);
    let preview = async |text: &str| {
        x.run("delete from push_job", &[]).await;
        x.run(
            "with m as (insert into message(channel_id, author_id, body, kind) \
                 values ($1::uuid, $2::uuid, $3, 'user') returning id) \
             insert into push_job(account_id, message_id, reason, not_before) \
             select $4::uuid, id, 'mention', now() - interval '1 second' from m",
            &[&x.ch, &x.second.id, text, owner],
        )
        .await;
        assert_eq!(sweeper.sweep().await.unwrap(), 1);
        sent.0.lock().unwrap().pop().expect("one push")
    };
    let hidden = preview(&format!("it printed {TOKEN}")).await;
    assert!(
        !hidden.contains(TOKEN) && !hidden.contains("it printed"),
        "{hidden}"
    );
    let shown = preview(PLAIN).await;
    assert!(shown.contains(PLAIN), "{shown}");
}
