//! 사용 중지·다시 켜기의 뒷일(`core/agent_disable.rs`)을 실제 Postgres 와 가짜 기기 둘로 본다.
//! 기기 하나는 배정, 하나는 허용 줄로만 이 에이전트를 돌린다(문지기 켬). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 끄면 두 기기가 모두 `unassign{drain:false}` 를 받고, 도는 세션은 멈춤 신호를 받고, 임대·넘겨받은 일·예약·안 읽은 부름이 닫힌다.
//!   두 기기를 통한 접속은 거절된다. 이웃 에이전트의 것은 하나도 바뀌지 않는다.
//! - 꺼진 동안 다시 붙은 기기는 그 에이전트의 정의 대신 `unassign` 을 받는다. 다시 띄우기는 409.
//! - 켜면 두 기기가 정의를 받고, 꺼진 동안 쌓인 부름은 닫힌다.
//! - 지우면 끊겨 있던 기기도 다시 붙을 때 `unassign` 을 받는다. 다른 에이전트의 일은 그대로다.
//! - 비밀 부여는 끄는 트랜잭션에서 함께 정지하고, 정의를 보내는 사이 꺼지면 곧바로 거둔다.
//! - 요청이 끊겨도 끄기·지우기의 정리와 감사는 끝까지 간다.
//! - 쉬게 해 둔 에이전트는 껐다 켜도 쉰다. 꺼진 동안 쉬게 하기를 풀어도 정의는 가지 않는다.
mod common;

use axum::http::{HeaderMap, Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{self, AuthPools, Resolved, hash_token};
use harkroom_server::core::attachment_store::LocalStorage;
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, set_process_hub};
use harkroom_server::core::relay::{RelayHub, set_process_relay};
use harkroom_server::core::{agent_create, agent_delete, gate_shadow};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn id(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.execute(pool).await.unwrap();
}

async fn req(
    base: &str,
    m: Method,
    path: &str,
    tok: Option<&str>,
    body: &str,
) -> (StatusCode, Value) {
    let bearer = tok.map(|t| format!("Bearer {t}"));
    let mut h = vec![];
    if !body.is_empty() {
        h.push(("content-type", "application/json"));
    }
    if let Some(b) = &bearer {
        h.push(("authorization", b.as_str()));
    }
    let (s, _, b) = common::send(base, m, path, &h, body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

async fn connect(base: &str, token: &str) -> Ws {
    let mut r = format!("{}/operator", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::connect_async(r).await.unwrap().0
}

/// 붙어서 hello 를 보내고 `assign.synced` 까지 받은 프레임(그것 포함)을 돌려준다.
async fn hello(base: &str, token: &str) -> (Ws, Vec<Value>) {
    hello_with(base, token, json!({ "type": "hello" })).await
}

async fn hello_with(base: &str, token: &str, frame: Value) -> (Ws, Vec<Value>) {
    let mut ws = connect(base, token).await;
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
    let got = until(&mut ws, "assign.synced").await;
    (ws, got)
}

async fn until(ws: &mut Ws, ty: &str) -> Vec<Value> {
    until_in(ws, ty, Duration::from_secs(10)).await
}

async fn until_in(ws: &mut Ws, ty: &str, within: Duration) -> Vec<Value> {
    tokio::time::timeout(within, async {
        let mut seen = Vec::new();
        while let Some(m) = ws.next().await {
            if let Ok(Message::Text(t)) = m {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                let hit = v["type"] == ty;
                seen.push(v);
                if hit {
                    return seen;
                }
            }
        }
        panic!("socket ended before {ty}");
    })
    .await
    .unwrap_or_else(|_| panic!("no {ty} within {within:?}"))
}

/// 잠깐 듣고 그동안 온 `assign`·`unassign` 만 돌려준다.
async fn quiet(ws: &mut Ws) -> Vec<Value> {
    let mut seen = Vec::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(400), ws.next()).await {
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if v["type"] == "assign" || v["type"] == "unassign" {
                seen.push(v);
            }
        }
    }
    seen
}

fn ids(frames: &[Value], ty: &str) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f["type"] == ty)
        .map(|f| f["agentId"].as_str().unwrap().to_owned())
        .collect()
}

async fn admitted(pool: &PgPool, token: &str, agent: &str) -> bool {
    let mut h = HeaderMap::new();
    h.insert("authorization", format!("Bearer {token}").parse().unwrap());
    h.insert("x-harkroom-agent", agent.parse().unwrap());
    match auth::resolve(pool, &h).await.unwrap() {
        Resolved::Ok(a) => a.account.is_some_and(|x| x.id == agent),
        Resolved::NotAssigned => false,
    }
}

const POST: &str = "insert into message(channel_id, thread_root_id, author_id, body, kind) \
     values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text";

/// 부름 하나 — inbox 줄과, inbox 없이 선 깨움 행 하나씩.
async fn call(pool: &PgPool, ch: &str, root: &str, from: &str, to: &str) {
    let m = id(pool, POST, &[ch, root, from]).await;
    run(
        pool,
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention')",
        &[to, &m],
    )
    .await;
    let m = id(pool, POST, &[ch, root, from]).await;
    run(
        pool,
        "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
        &[to, &m],
    )
    .await;
}

/// `to` 가 이 스레드에서 턴 하나를 돌리고, 넘겨받은 일과 예약이 하나씩 있다. 돌려주는 것은 위임 id.
async fn busy(pool: &PgPool, ch: &str, root: &str, lead: &str, to: &str, op: &str) -> String {
    let m = id(pool, POST, &[ch, root, lead]).await;
    let d = id(
        pool,
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
        &[&m, lead, ch, root],
    )
    .await;
    run(
        pool,
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        &[&d, to],
    )
    .await;
    run(
        pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '15 minutes')",
        &[to, op, &m, ch, root],
    )
    .await;
    let w = id(
        pool,
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'later', 'wake', '{\"kind\":\"wake\",\"wake\":{}}') returning id::text",
        &[ch, root, to],
    )
    .await;
    run(
        pool,
        "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')",
        &[to, ch, &w],
    )
    .await;
    call(pool, ch, root, lead, to).await;
    d
}

/// (살아 있는 임대, 열린 의무, 남은 예약, 안 읽은 inbox, 열린 깨움)
async fn open(pool: &PgPool, a: &str) -> (i64, i64, i64, i64, i64) {
    sqlx::query_as(
        "select (select count(*) from secret_turn_lease where agent_id = $1::uuid and ended_at is null), \
                (select count(*) from team_delegation_item where delegate_account_id = $1::uuid and outcome is null), \
                (select count(*) from agent_wake where account_id = $1::uuid and canceled_at is null and fired_at is null), \
                (select count(*) from inbox where account_id = $1::uuid and read_at is null), \
                (select count(*) from wake where account_id = $1::uuid and state in ('pending', 'delivered'))",
    )
    .bind(a)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 시험마다 새로 세우는 판 — 기기 둘, 에이전트 셋(bot·peer·lead), 스레드 하나.
struct World {
    pool: PgPool,
    base: String,
    relay: RelayHub,
    human: String,
    sess: String,
    agents: Vec<String>,
    ops: Vec<(String, String)>,
    ch: String,
    root: String,
}

fn db_url() -> Option<String> {
    let url = std::env::var("HARKROOM_TEST_DATABASE_URL").ok();
    if url.is_none() {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
    }
    url
}

async fn world(url: &str) -> World {
    let pool = PgPool::connect(url).await.unwrap();
    let tag = format!("ad{}", std::process::id());
    let human = id(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) values ($1, $1, 'human', $1, 'admin', true) returning id::text",
        &[&format!("{tag}-human")],
    )
    .await;
    let mut agents = Vec::new();
    for n in ["bot", "peer", "lead"] {
        let a = id(
            &pool,
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            &[&format!("{tag}-{n}")],
        )
        .await;
        run(
            &pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&a, &human],
        )
        .await;
        agents.push(a);
    }
    let (bot, peer) = (&agents[0], &agents[1]);
    let sess = format!("{tag}-sess");
    run(
        &pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&sess), &human],
    )
    .await;

    // 허용 줄로 도는 기기까지 보게 문지기를 켠다(프로세스에 하나 — nextest 는 시험마다 프로세스를 따로 띄운다).
    gate_shadow::enable(pool.clone(), true);
    set_process_hub(OperatorHub::new());
    let relay = RelayHub::new(None);
    set_process_relay(relay.clone());
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let hour = Duration::from_secs(3600);
    let core = OperatorCore::new(
        pool.clone(),
        pool.clone(),
        trust.clone(),
        Hub::new(),
        harkroom_server::core::operator_hub::process_hub().unwrap(),
        OpTiming {
            heartbeat: hour,
            last_seen_write: hour,
            revalidate: hour,
            cap_touch: hour,
            ..OpTiming::default()
        },
    );
    let app = router(core, auth(), cors.clone()).merge(
        agent_create::routes(
            agent_create::AgentCreateState {
                pool: pool.clone(),
                write: Some(pool.clone()),
                patch_write: Some(pool.clone()),
                patch_rename: false,
                patch_disable: true,
                patch_codex_sandbox: false,
                trust: trust.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router,
    );
    let app = app.merge(
        agent_delete::routes(
            agent_delete::AgentDeleteState {
                write: pool.clone(),
                storage: LocalStorage::new(std::env::temp_dir()).unwrap(),
                trust,
            },
            auth(),
            cors,
        )
        .router,
    );
    let base = format!("http://{}", common::serve(app).await);

    // 기기 둘: 첫째는 bot·peer 를 배정받고, 둘째는 bot 을 허용 줄로만 돌린다.
    let mut ops = Vec::new();
    for n in ["one", "two"] {
        let (s, rc) = req(
            &base,
            Method::POST,
            "/operators/register-codes",
            Some(&sess),
            "{}",
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{rc}");
        let body = json!({ "code": rc["code"], "name": format!("{tag}-{n}") }).to_string();
        let (s, c) = req(&base, Method::POST, "/operators/claim", None, &body).await;
        assert_eq!(s, StatusCode::OK, "{c}");
        ops.push((
            c["operator"]["id"].as_str().unwrap().to_owned(),
            c["token"].as_str().unwrap().to_owned(),
        ));
    }
    let (op1, op2) = (&ops[0].0, &ops[1].0);
    for a in [bot, peer] {
        run(
            &pool,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[a, op1, &human],
        )
        .await;
    }
    run(
        &pool,
        "insert into agent_operator_allow(agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[bot, op2, &human],
    )
    .await;

    let ch = id(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
        &[&tag, &human],
    )
    .await;
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'r', 'user') returning id::text",
    )
    .bind(&ch)
    .bind(&human)
    .fetch_one(&pool)
    .await
    .unwrap();
    World {
        pool,
        base,
        relay,
        human,
        sess,
        agents,
        ops,
        ch,
        root,
    }
}

#[tokio::test]
async fn disable_and_enable_follow_halt() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let World {
        pool,
        base,
        relay,
        sess,
        agents,
        ops,
        ch,
        root,
        ..
    } = w;
    let (bot, peer, lead) = (&agents[0], &agents[1], &agents[2]);
    let ((op1, tok1), (_, tok2)) = (&ops[0], &ops[1]);
    let d_bot = busy(&pool, &ch, &root, lead, bot, op1).await;
    busy(&pool, &ch, &root, lead, peer, op1).await;
    assert_eq!(open(&pool, bot).await, (1, 1, 1, 1, 1));
    assert_eq!(open(&pool, peer).await, (1, 1, 1, 1, 1));

    // 두 에이전트의 도는 세션.
    let mut stops = Vec::new();
    let mut regs = Vec::new();
    for a in [bot, peer] {
        let got: Arc<Mutex<Vec<Value>>> = Arc::default();
        let g = got.clone();
        regs.push(relay.add_runner(
            a,
            Arc::new(move |f: &Value| {
                g.lock().unwrap().push(f.clone());
                true
            }),
        ));
        relay.on_runner_frame(
            a,
            json!({ "type": "announce", "caps": ["cancel"], "sessions": [{
                "sessionId": a, "agentAccountId": a, "channelId": ch, "threadRootId": root,
                "harness": "claude", "startedAt": "2026-12-25T00:00:00Z", "acceptsInput": true }] })
            .as_object()
            .unwrap(),
        );
        stops.push(got);
    }
    let canceled = |i: usize| {
        stops[i]
            .lock()
            .unwrap()
            .iter()
            .any(|f| f["type"] == "session.cancel")
    };

    let (mut w1, got) = hello(&base, tok1).await;
    assert_eq!(ids(&got, "assign").len(), 2, "{got:?}");
    let (mut w2, got) = hello(&base, tok2).await;
    assert_eq!(ids(&got, "assign"), vec![bot.clone()], "{got:?}");
    assert!(admitted(&pool, tok1, bot).await && admitted(&pool, tok2, bot).await);

    let path = format!("/accounts/agents/{bot}");
    let set = |off: bool| json!({ "disabled": off }).to_string();

    // ── 일하는 중에 사용 중지 ──
    let (s, v) = req(&base, Method::PATCH, &path, Some(&sess), &set(true)).await;
    assert_eq!((s, &v["disabled"]), (StatusCode::OK, &json!(true)), "{v}");
    let off = off_since(&pool, bot, "-infinity").await;
    for w in [&mut w1, &mut w2] {
        let f = quiet(w).await;
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(
            (&f[0]["type"], &f[0]["agentId"]),
            (&json!("unassign"), &json!(bot))
        );
        assert_eq!(f[0]["drain"], json!(false), "{f:?}");
    }
    assert!(canceled(0), "도는 세션에 멈춤 신호");
    assert_eq!(open(&pool, bot).await, (0, 0, 0, 0, 0));
    let outcome = id(
        &pool,
        "select outcome from team_delegation_item where delegation_id = $1::uuid",
        &[&d_bot],
    )
    .await;
    assert_eq!(outcome, "canceled");
    // 넘긴 쪽은 결말로 깨어난다.
    let told: i64 = sqlx::query_scalar(
        "select count(*) from wake where account_id = $1::uuid and reason = 'delegation_done'",
    )
    .bind(lead)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(told, 1);
    assert!(!admitted(&pool, tok1, bot).await && !admitted(&pool, tok2, bot).await);
    // 이웃은 그대로.
    assert_eq!(open(&pool, peer).await, (1, 1, 1, 1, 1));
    assert!(!canceled(1) && admitted(&pool, tok1, peer).await);

    // ── 꺼진 동안 다시 붙은 기기 ──
    drop((w1, w2));
    let (mut w1, got) = hello(&base, tok1).await;
    assert_eq!(ids(&got, "assign"), vec![peer.clone()], "{got:?}");
    assert_eq!(ids(&got, "unassign"), vec![bot.clone()], "{got:?}");
    assert_eq!(got.last().unwrap()["agentIds"], json!([peer]));
    let (mut w2, got) = hello(&base, tok2).await;
    assert!(ids(&got, "assign").is_empty(), "{got:?}");
    assert_eq!(ids(&got, "unassign"), vec![bot.clone()], "{got:?}");
    let (s, v) = req(
        &base,
        Method::POST,
        &format!("{path}/restart"),
        Some(&sess),
        "{}",
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::CONFLICT, &json!("disabled"))
    );

    // ── 다시 켜기: 꺼진 동안 쌓인 부름은 닫히고 새 부름부터 ──
    call(&pool, &ch, &root, lead, bot).await;
    let (s, v) = req(&base, Method::PATCH, &path, Some(&sess), &set(false)).await;
    assert_eq!((s, &v["disabled"]), (StatusCode::OK, &json!(false)), "{v}");
    assert_eq!(open(&pool, bot).await, (0, 0, 0, 0, 0));
    let (f1, f2) = (quiet(&mut w1).await, quiet(&mut w2).await);
    assert_eq!(ids(&f1, "assign"), vec![bot.clone()], "{f1:?}");
    assert_eq!(ids(&f2, "assign"), vec![bot.clone()], "{f2:?}");
    assert!(f1[0]["definition"].get("runnerPool").is_none());
    assert_eq!(f2[0]["definition"]["runnerPool"], json!(true));
    assert!(admitted(&pool, tok1, bot).await && admitted(&pool, tok2, bot).await);
    call(&pool, &ch, &root, lead, bot).await;
    assert_eq!(open(&pool, bot).await, (0, 0, 0, 1, 1));
    // 켠 때도 적혔다.
    off_since(&pool, bot, &off).await;

    // ── 이미 쉬는 에이전트: 껐다 켜도 쉰다 ──
    let (s, _) = req(
        &base,
        Method::POST,
        &format!("{path}/stop"),
        Some(&sess),
        "{}",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let f = quiet(&mut w1).await;
    assert_eq!(
        f[0]["drain"],
        json!(true),
        "쉬게 하기는 도는 턴을 기다린다: {f:?}"
    );
    quiet(&mut w2).await;
    for off in [true, false] {
        let (s, v) = req(&base, Method::PATCH, &path, Some(&sess), &set(off)).await;
        assert_eq!(s, StatusCode::OK);
        assert!(v["stopRequestedAt"].is_string(), "{v}");
        let (f1, f2) = (quiet(&mut w1).await, quiet(&mut w2).await);
        assert!(
            ids(&f1, "assign").is_empty() && ids(&f2, "assign").is_empty(),
            "{f1:?} {f2:?}"
        );
    }
    // 꺼진 동안 쉬게 하기를 풀어도 정의는 가지 않고, 켤 때 간다.
    req(&base, Method::PATCH, &path, Some(&sess), &set(true)).await;
    quiet(&mut w1).await;
    let (s, v) = req(
        &base,
        Method::POST,
        &format!("{path}/stop/undo"),
        Some(&sess),
        "{}",
    )
    .await;
    assert_eq!(
        (s, &v["stopRequestedAt"]),
        (StatusCode::OK, &Value::Null),
        "{v}"
    );
    assert!(quiet(&mut w1).await.is_empty());
    req(&base, Method::PATCH, &path, Some(&sess), &set(false)).await;
    assert_eq!(ids(&quiet(&mut w1).await, "assign"), vec![bot.clone()]);
    assert_eq!(open(&pool, peer).await, (1, 1, 1, 1, 1));
}

#[tokio::test]
async fn delete_follows_disable() {
    use harkroom_server::core::agent_delete::remove_agent;
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let (bot, peer, lead) = (&w.agents[0], &w.agents[1], &w.agents[2]);
    let ((op1, tok1), (op2, tok2)) = (&w.ops[0], &w.ops[1]);
    for a in [bot, peer] {
        busy(pool, &w.ch, &w.root, lead, a, op1).await;
    }
    // 셋째 에이전트는 두 기기에서 모두 돈다 — 둘 다 붙어 있을 때 지운다.
    run(
        pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[lead, op1, &w.human],
    )
    .await;
    run(
        pool,
        "insert into agent_operator_allow(agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[lead, op2, &w.human],
    )
    .await;

    // ── 두 기기가 끊긴 사이 bot 을 지운다 ──
    let (w1, _) = hello(&w.base, tok1).await;
    let (w2, got) = hello(&w.base, tok2).await;
    assert!(ids(&got, "assign").contains(bot), "{got:?}");
    drop((w1, w2));
    assert!(
        remove_agent(pool, bot, "boss", None)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(open(pool, bot).await, (0, 0, 0, 0, 0));
    off_since(pool, bot, "-infinity").await;
    assert_eq!(open(pool, peer).await, (1, 1, 1, 1, 1));
    // 지우면 배정·허용 줄이 없다.
    run(
        pool,
        "delete from agent_operator_allow where agent_id = $1::uuid",
        &[bot],
    )
    .await;
    // 기기가 알리는 세 자리(떠 있는 러너 · 풀 · 로컬 설정) 어느 것으로도 거둔다. 살아 있는 에이전트·모르는 값은 건드리지 않는다.
    let none = "00000000-0000-4000-8000-00000000dead";
    for frame in [
        json!({ "type": "hello", "runners": [{ "runnerId": "r1", "agentId": bot }, { "runnerId": "r2", "agentId": peer }] }),
        json!({ "type": "hello", "poolAgents": [bot, peer] }),
        json!({ "type": "hello", "capabilities": { "agentIds": [bot, peer, none, "x"], "harnesses": {} } }),
    ] {
        let (_ws, got) = hello_with(&w.base, tok1, frame).await;
        assert_eq!(ids(&got, "unassign"), vec![bot.clone()], "{got:?}");
        assert!(!ids(&got, "assign").contains(bot), "{got:?}");
        assert!(ids(&got, "assign").contains(peer), "{got:?}");
        let f = got.iter().find(|f| f["type"] == "unassign").unwrap();
        assert_eq!(f["drain"], json!(false));
    }

    // ── 기기 여럿이 붙어 있을 때 지운다 ──
    let (mut w1, _) = hello(&w.base, tok1).await;
    let (mut w2, _) = hello(&w.base, tok2).await;
    assert!(
        remove_agent(pool, lead, "boss", None)
            .await
            .unwrap()
            .is_some()
    );
    for ws in [&mut w1, &mut w2] {
        let f = quiet(ws).await;
        assert_eq!(ids(&f, "unassign"), vec![lead.clone()], "{f:?}");
        assert_eq!(f[0]["drain"], json!(false));
    }
    assert!(admitted(pool, tok1, peer).await);
}

#[tokio::test]
async fn disable_suspends_grants_in_its_own_transaction() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let (bot, peer, lead) = (&w.agents[0], &w.agents[1], &w.agents[2]);
    for a in [bot, peer] {
        busy(pool, &w.ch, &w.root, lead, a, &w.ops[0].0).await;
    }
    let secret = id(
        pool,
        "insert into secret(owner_account_id, name, kind) values ($1::uuid, 'k', 'text') returning id::text",
        &[&w.human],
    )
    .await;
    for a in [bot, peer] {
        run(
            pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&secret, a, &w.human],
        )
        .await;
    }
    let reason = async |a: &str| -> Option<String> {
        sqlx::query_scalar(
            "select suspend_reason from secret_grant where agent_id = $1::uuid and (suspended_at is not null or suspend_reason is null)",
        )
        .bind(a)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let path = format!("/accounts/agents/{bot}");
    let off = json!({ "disabled": true }).to_string();

    // 끈 것이 보이는 그 순간 정지도 보인다: 감사 줄 쓰기를 붙잡아 요청을 커밋 직후에 세워 두고, 요청을 버린다.
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("lock table audit_log in share mode")
        .execute(&mut *hold)
        .await
        .unwrap();
    let (base, sess, p) = (w.base.clone(), w.sess.clone(), path.clone());
    let call = tokio::spawn(async move { req(&base, Method::PATCH, &p, Some(&sess), &off).await });
    wait_true(
        pool,
        "select disabled_at is not null from account where id = $1::uuid",
        bot,
    )
    .await;
    assert_eq!(reason(bot).await.as_deref(), Some("agent_disabled"));
    call.abort();
    let _ = call.await;
    // 버린 요청의 정리는 끝까지 가고, 감사도 남는다.
    for _ in 0..200 {
        if open(pool, bot).await == (0, 0, 0, 0, 0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(open(pool, bot).await, (0, 0, 0, 0, 0));
    assert_eq!(open(pool, peer).await, (1, 1, 1, 1, 1));
    hold.rollback().await.unwrap();
    wait_true(
        pool,
        "select exists (select 1 from audit_log where action = 'agent.disabled' and target = $1)",
        bot,
    )
    .await;

    // 다시 켜도 정지는 풀리지 않는다. 다른 에이전트의 부여는 그대로다.
    let on = json!({ "disabled": false }).to_string();
    let (s, v) = req(&w.base, Method::PATCH, &path, Some(&w.sess), &on).await;
    assert_eq!((s, &v["disabled"]), (StatusCode::OK, &json!(false)), "{v}");
    assert_eq!(reason(bot).await.as_deref(), Some("agent_disabled"));
    assert_eq!(reason(peer).await, None);
}

#[tokio::test]
async fn delete_finishes_after_the_request_is_dropped() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let (bot, peer, lead) = (&w.agents[0], &w.agents[1], &w.agents[2]);
    for a in [bot, peer] {
        busy(pool, &w.ch, &w.root, lead, a, &w.ops[0].0).await;
    }
    // 정리가 쓰는 표를 붙잡아 커밋과 감사 사이에 세우고, 요청을 버린다.
    let hold = lock(pool, "lock table secret_turn_lease in share mode").await;
    let (base, sess, p) = (
        w.base.clone(),
        w.sess.clone(),
        format!("/accounts/agents/{bot}"),
    );
    let call = tokio::spawn(async move { req(&base, Method::DELETE, &p, Some(&sess), "").await });
    wait_true(pool, WAITING, "secret_turn_lease").await;
    wait_true(
        pool,
        "select deleted_at is not null from account where id = $1::uuid",
        bot,
    )
    .await;
    call.abort();
    let _ = call.await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    hold.rollback().await.unwrap();
    wait_true(
        pool,
        "select exists (select 1 from audit_log where action = 'agent.deleted' and target = $1)",
        bot,
    )
    .await;
    assert_eq!(open(pool, bot).await, (0, 0, 0, 0, 0));
    assert_eq!(open(pool, peer).await, (1, 1, 1, 1, 1));
}

/// 마지막으로 꺼져 있던 때(287)가 `after` 뒤로 적혔나. 적힌 때를 돌려준다.
async fn off_since(pool: &PgPool, agent: &str, after: &str) -> String {
    id(
        pool,
        "select last_off_at::text from account where id = $1::uuid and last_off_at > $2::timestamptz",
        &[agent, after],
    )
    .await
}

async fn wait_true(pool: &PgPool, sql: &'static str, bind: &str) {
    for _ in 0..200 {
        let ok: bool = sqlx::query_scalar(sql)
            .bind(bind)
            .fetch_one(pool)
            .await
            .unwrap();
        if ok {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {sql}");
}

/// `$1` 표의 잠금을 기다리는 세션이 이 DB 에 있나.
const WAITING: &str = "select exists (select 1 from pg_locks l join pg_class c on c.oid = l.relation \
      where not l.granted and c.relname = $1 \
        and l.database = (select oid from pg_database where datname = current_database()))";

async fn lock(pool: &PgPool, sql: &'static str) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(sql).execute(&mut *tx).await.unwrap();
    tx
}

#[tokio::test]
async fn definition_push_rechecks_disabled() {
    use harkroom_server::core::agent_disable;
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let ((op1, tok1), (_, tok2)) = (&w.ops[0], &w.ops[1]);
    let caps = json!({ "type": "hello", "capabilities": { "agentIds": [bot], "harnesses": {} } });
    let (mut w1, _) = hello_with(&w.base, tok1, caps).await;
    let (mut w2, _) = hello(&w.base, tok2).await;
    let set = async |off: bool| {
        sqlx::query(
            "update account set disabled_at = case when $2 then now() end where id = $1::uuid",
        )
        .bind(bot)
        .bind(off)
        .execute(pool)
        .await
        .unwrap();
    };
    // 정의 읽기는 이 표를 본다 — 잠그면 「꺼졌나」를 본 뒤, 정의를 보내기 전에 선다.
    const DEF: &str = "lock table agent_mcp_server in access exclusive mode";
    let path = format!("/accounts/agents/{bot}");

    for case in ["enable", "restart", "undo", "assign"] {
        set(false).await;
        let (base, sess, p, pl, a) = (
            w.base.clone(),
            w.sess.clone(),
            path.clone(),
            pool.clone(),
            bot.clone(),
        );
        // 앞에서 정의를 한 번 더 읽는 두 길은 그 뒤의 쓰기에서 먼저 세운다.
        let first = match case {
            "undo" => {
                run(
                    pool,
                    "update agent_config set stop_requested_at = now() where account_id = $1::uuid",
                    &[bot],
                )
                .await;
                Some((
                    lock(pool, "lock table audit_log in share mode").await,
                    "audit_log",
                ))
            }
            "assign" => Some((
                lock(pool, "lock table agent_assignment in share mode").await,
                "agent_assignment",
            )),
            _ => None,
        };
        let mut def = None;
        if first.is_none() {
            def = Some(lock(pool, DEF).await);
        }
        let op = op1.clone();
        let job = tokio::spawn(async move {
            match case {
                "enable" => {
                    agent_disable::enabled(&pl, &a).await;
                    StatusCode::OK
                }
                "restart" => {
                    req(
                        &base,
                        Method::POST,
                        &format!("{p}/restart"),
                        Some(&sess),
                        "{}",
                    )
                    .await
                    .0
                }
                "undo" => {
                    req(
                        &base,
                        Method::POST,
                        &format!("{p}/stop/undo"),
                        Some(&sess),
                        "{}",
                    )
                    .await
                    .0
                }
                _ => {
                    let b = json!({ "operatorId": op }).to_string();
                    req(
                        &base,
                        Method::PUT,
                        &format!("{p}/assignment"),
                        Some(&sess),
                        &b,
                    )
                    .await
                    .0
                }
            }
        });
        if let Some((tx, table)) = first {
            wait_true(pool, WAITING, table).await;
            def = Some(lock(pool, DEF).await);
            tx.rollback().await.unwrap();
        }
        wait_true(pool, WAITING, "agent_mcp_server").await;
        set(true).await;
        def.unwrap().rollback().await.unwrap();
        let want = if case == "restart" {
            StatusCode::CONFLICT
        } else {
            StatusCode::OK
        };
        assert_eq!(job.await.unwrap(), want, "{case}");
        let (f1, f2) = (quiet(&mut w1).await, quiet(&mut w2).await);
        // 배정 바꾸기는 배정 기기에만 민다.
        let all: Vec<&Vec<Value>> = if case == "assign" {
            vec![&f1]
        } else {
            vec![&f1, &f2]
        };
        for f in all {
            let kinds: Vec<_> = f.iter().map(|x| x["type"].as_str().unwrap()).collect();
            assert_eq!(kinds, ["assign", "unassign"], "{case}: {f:?}");
            assert_eq!(f[1]["drain"], json!(false), "{case}");
        }
    }
}

/// 정의를 밀 대상을 읽은 뒤 보내기 전에 기기가 빠지면, 빼는 쪽의 `unassign` 이 우리 `assign` 보다 먼저 나갈 수 있다 — 보낸 뒤 다시 거둔다.
#[tokio::test]
async fn definition_push_withdraws_from_a_device_removed_meanwhile() {
    use harkroom_server::core::agent_disable;
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let ((_, tok1), (op2, tok2)) = (&w.ops[0], &w.ops[1]);
    let (mut w1, _) = hello(&w.base, tok1).await;
    let (mut w2, _) = hello(&w.base, tok2).await;

    // 정의 읽기를 세워 대상을 읽은 뒤에 머물게 한다.
    let def = lock(pool, "lock table agent_mcp_server in access exclusive mode").await;
    let (pl, a) = (pool.clone(), bot.clone());
    let job = tokio::spawn(async move {
        let hub = harkroom_server::core::operator_hub::process_hub().unwrap();
        agent_disable::push_lines(&pl, &hub, &a, None)
            .await
            .unwrap();
    });
    wait_true(pool, WAITING, "agent_mcp_server").await;
    run(
        pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[bot, op2],
    )
    .await;
    def.rollback().await.unwrap();
    job.await.unwrap();

    let kinds = |f: &[Value]| -> Vec<String> {
        f.iter()
            .map(|x| x["type"].as_str().unwrap().to_owned())
            .collect()
    };
    let f2 = quiet(&mut w2).await;
    assert_eq!(kinds(&f2), ["assign", "unassign"], "빠진 기기: {f2:?}");
    assert_eq!(f2[1]["agentId"], json!(bot));
    assert_eq!(f2[1]["drain"], json!(true), "도는 턴은 마친다");
    let f1 = quiet(&mut w1).await;
    assert_eq!(kinds(&f1), ["assign"], "남은 기기는 그대로: {f1:?}");
}

/// [다시 시작]도 정의를 보낸다 — 그 사이 빠진 기기에서는 다시 거두고, 다시 띄운 기기로 답하거나 감사에 적지 않는다.
#[tokio::test]
async fn restart_withdraws_from_a_device_removed_meanwhile() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let ((op1, tok1), (op2, tok2)) = (&w.ops[0], &w.ops[1]);
    let (mut w1, _) = hello(&w.base, tok1).await;
    let (mut w2, _) = hello(&w.base, tok2).await;
    let kinds = |f: &[Value]| -> Vec<String> {
        f.iter()
            .map(|x| x["type"].as_str().unwrap().to_owned())
            .collect()
    };

    for (query, status) in [
        (String::new(), StatusCode::ACCEPTED),
        (format!("?operatorId={op2}"), StatusCode::CONFLICT),
    ] {
        run(
            pool,
            "insert into agent_operator_allow(agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid) \
             on conflict do nothing",
            &[bot, op2, &w.human],
        )
        .await;
        // 정의 읽기를 세워 대상을 읽은 뒤에 머물게 한다.
        let def = lock(pool, "lock table agent_mcp_server in access exclusive mode").await;
        let (base, sess) = (w.base.clone(), w.sess.clone());
        let path = format!("/accounts/agents/{bot}/restart{query}");
        let job =
            tokio::spawn(async move { req(&base, Method::POST, &path, Some(&sess), "{}").await });
        wait_true(pool, WAITING, "agent_mcp_server").await;
        run(
            pool,
            "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
            &[bot, op2],
        )
        .await;
        def.rollback().await.unwrap();
        let (got, body) = job.await.unwrap();

        let f2 = quiet(&mut w2).await;
        assert_eq!(
            kinds(&f2),
            ["assign", "unassign"],
            "빠진 기기 {query}: {f2:?}"
        );
        assert_eq!(f2[1]["agentId"], json!(bot));
        assert_eq!(f2[1]["drain"], json!(true), "도는 턴은 마친다");
        let f1 = quiet(&mut w1).await;
        assert_eq!(got, status, "{query}: {body}");
        if query.is_empty() {
            assert_eq!(kinds(&f1), ["assign"], "남은 기기: {f1:?}");
            assert_eq!(body["operatorIds"], json!([op1]));
        } else {
            assert!(f1.is_empty(), "고르지 않은 기기: {f1:?}");
            assert_eq!(body["error"]["code"], json!("not_allowed_device"), "{body}");
        }
    }
}

/// 계정 풀 줄 읽기(`linePools`)를 켠다 — 프로세스에 하나라 이것을 쓰는 시험에서만 부른다.
fn enable_lines(pool: &PgPool) {
    use harkroom_server::core::device_allow;
    device_allow::enable(pool.clone());
    device_allow::enable_lines();
}

/// 다시 붙을 때 배정을 읽고 보내는 사이 빠진 에이전트는 거두고, 묶음 끝 목록에도 싣지 않는다.
#[tokio::test]
async fn resync_withdraws_agents_removed_meanwhile() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    enable_lines(pool);
    let (bot, peer) = (&w.agents[0], &w.agents[1]);

    // 허용 줄로만 도는 기기, 배정된 기기 차례로. 둘째는 이웃 에이전트(peer)가 남는다.
    for (op, sql, left) in [
        (
            &w.ops[1],
            "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
            vec![],
        ),
        (
            &w.ops[0],
            "delete from agent_assignment where agent_id = $1::uuid and operator_id = $2::uuid",
            vec![peer.clone()],
        ),
    ] {
        // 정의에 다는 풀 읽기를 세워 배정을 읽은 뒤에 머물게 한다.
        let hold = lock(
            pool,
            "lock table agent_exec_credential in access exclusive mode",
        )
        .await;
        let (base, tok) = (w.base.clone(), op.1.clone());
        let job = tokio::spawn(async move { hello(&base, &tok).await });
        wait_true(pool, WAITING, "agent_exec_credential").await;
        run(pool, sql, &[bot, &op.0]).await;
        hold.rollback().await.unwrap();
        let (_ws, f) = job.await.unwrap();
        assert!(ids(&f, "assign").contains(bot), "읽은 뒤에 빠졌다: {f:?}");
        assert_eq!(ids(&f, "unassign"), vec![bot.clone()], "{f:?}");
        let off = f.iter().find(|x| x["type"] == "unassign").unwrap();
        assert_eq!(off["drain"], json!(true), "도는 턴은 마친다");
        assert_eq!(f.last().unwrap()["agentIds"], json!(left), "{f:?}");
    }
}

/// 정의를 읽고 보내는 사이 사람이 쉬게 하면(쉬기 신호가 정의보다 먼저 나간다) 정의를 보낸 길이 다시 거둔다 — 세 길 모두.
#[tokio::test]
async fn resting_meanwhile_wins_over_a_definition_push() {
    use harkroom_server::core::{agent_disable, operator_hub::process_hub};
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    enable_lines(pool);
    let bot = &w.agents[0];
    let (op, tok) = &w.ops[0];
    let (mut ws, _) = hello(&w.base, tok).await;
    let last = |f: &[Value]| {
        let mine = f.iter().rev().find(|x| x["agentId"] == json!(bot));
        mine.map(|x| (x["type"].as_str().unwrap().to_owned(), x["drain"].clone()))
    };
    let rested = Some(("unassign".to_owned(), json!(true)));
    // 쉬게 하기(`operator_stop::stop`)와 같은 순서 — 표지를 커밋하고 거두는 신호를 보낸다.
    let rest = async || {
        let sql = "update agent_config set stop_requested_at = now(), stop_acked_at = null where account_id = $1::uuid";
        run(pool, sql, &[bot]).await;
        let off = json!({ "type": "unassign", "agentId": bot, "drain": true });
        process_hub().unwrap().send(op, &off);
    };
    let wake = async || {
        let sql = "update agent_config set stop_requested_at = null where account_id = $1::uuid";
        run(pool, sql, &[bot]).await;
    };
    const MCP: &str = "lock table agent_mcp_server in access exclusive mode";
    const LINES: &str = "lock table agent_exec_credential in access exclusive mode";
    let mut got = Vec::new();

    let hold = lock(pool, MCP).await;
    let (pl, a) = (pool.clone(), bot.clone());
    let job = tokio::spawn(async move {
        let hub = process_hub().unwrap();
        agent_disable::push_lines(&pl, &hub, &a, None).await
    });
    wait_true(pool, WAITING, "agent_mcp_server").await;
    rest().await;
    hold.rollback().await.unwrap();
    job.await.unwrap().unwrap();
    got.push(("push", last(&quiet(&mut ws).await)));

    wake().await;
    let hold = lock(pool, MCP).await;
    let (base, sess) = (w.base.clone(), w.sess.clone());
    let path = format!("/accounts/agents/{bot}/restart");
    let job = tokio::spawn(async move { req(&base, Method::POST, &path, Some(&sess), "{}").await });
    wait_true(pool, WAITING, "agent_mcp_server").await;
    rest().await;
    hold.rollback().await.unwrap();
    let (status, body) = job.await.unwrap();
    got.push(("restart", last(&quiet(&mut ws).await)));

    wake().await;
    let hold = lock(pool, LINES).await;
    ws.send(Message::Text(json!({ "type": "hello" }).to_string().into()))
        .await
        .unwrap();
    wait_true(pool, WAITING, "agent_exec_credential").await;
    rest().await;
    hold.rollback().await.unwrap();
    let f = until(&mut ws, "assign.synced").await;
    got.push(("resync", last(&f)));

    let want: Vec<_> = ["push", "restart", "resync"]
        .into_iter()
        .map(|p| (p, rested.clone()))
        .collect();
    assert_eq!(got, want);
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], json!("stopped"), "{body}");
    let synced = f.iter().find(|x| x["type"] == "assign.synced").unwrap();
    assert!(!synced["agentIds"].as_array().unwrap().contains(&json!(bot)));
}

/// 쉬게 하기가 표지를 커밋하고 신호를 보내기 전에 사람이 되돌리면 기기에 마지막으로 닿는 것은 정의다. 되돌리지 않으면 거둔다.
#[tokio::test]
async fn undo_meanwhile_wins_over_a_rest() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let (mut w1, _) = hello(&w.base, &w.ops[0].1).await;
    let (mut w2, _) = hello(&w.base, &w.ops[1].1).await;
    // 쉬게 하기의 감사만 세운다 — 표지를 커밋한 뒤, 신호를 보내기 전이다.
    for sql in [
        "create function hold_rest() returns trigger language plpgsql as \
         $$ begin perform pg_advisory_xact_lock(4343); return new; end $$",
        "create trigger hold_rest before insert on audit_log for each row \
         when (new.action = 'agent.stop.requested') execute function hold_rest()",
    ] {
        run(pool, sql, &[]).await;
    }
    const HELD: &str = "select exists (select 1 from pg_locks where not granted and locktype = $1 \
          and database = (select oid from pg_database where datname = current_database()))";

    for (undo, want) in [(true, "assign"), (false, "unassign")] {
        let hold = lock(pool, "select pg_advisory_xact_lock(4343)").await;
        let (base, sess) = (w.base.clone(), w.sess.clone());
        let path = format!("/accounts/agents/{bot}/stop");
        let rest =
            tokio::spawn(async move { req(&base, Method::POST, &path, Some(&sess), "").await });
        wait_true(pool, HELD, "advisory").await;
        if undo {
            let path = format!("/accounts/agents/{bot}/stop/undo");
            let (s, b) = req(&w.base, Method::POST, &path, Some(&w.sess), "").await;
            assert_eq!(s, StatusCode::OK, "{b}");
            assert_eq!(b["stopRequestedAt"], Value::Null, "{b}");
        }
        hold.rollback().await.unwrap();
        let (s, b) = rest.await.unwrap();
        assert_eq!(s, StatusCode::OK, "{b}");
        for (name, ws) in [("배정된 기기", &mut w1), ("더한 기기", &mut w2)] {
            let f = quiet(ws).await;
            let last = f.iter().rev().find(|x| x["agentId"] == json!(bot));
            let last = last.unwrap_or_else(|| panic!("{name}: 아무것도 안 옴"));
            assert_eq!(last["type"], json!(want), "{name}, 되돌림 {undo}: {f:?}");
            if !undo {
                assert_eq!(last["drain"], json!(true), "도는 턴은 마친다");
            }
        }
    }
}

/// 쉬게 하기·되돌리기 요청이 저장한 뒤에 끊겨도 기기에 보내는 데까지 간다.
#[tokio::test]
async fn rest_and_undo_finish_after_the_request_is_dropped() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let (mut w1, _) = hello(&w.base, &w.ops[0].1).await;
    let (mut w2, _) = hello(&w.base, &w.ops[1].1).await;

    for (path, want) in [("stop", "unassign"), ("stop/undo", "assign")] {
        // 저장과 감사는 지나가고, 받을 기기를 읽는 자리에서 선다.
        let hold = lock(
            pool,
            "lock table agent_operator_allow in access exclusive mode",
        )
        .await;
        let (base, sess) = (w.base.clone(), w.sess.clone());
        let path = format!("/accounts/agents/{bot}/{path}");
        let call =
            tokio::spawn(async move { req(&base, Method::POST, &path, Some(&sess), "").await });
        wait_true(pool, WAITING, "agent_operator_allow").await;
        call.abort();
        let _ = call.await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        hold.rollback().await.unwrap();
        for (name, ws) in [("배정된 기기", &mut w1), ("더한 기기", &mut w2)] {
            let f = quiet(ws).await;
            let last = f.iter().rev().find(|x| x["agentId"] == json!(bot));
            let last = last.unwrap_or_else(|| panic!("{name}, {want}: 아무것도 안 옴"));
            assert_eq!(last["type"], json!(want), "{name}: {f:?}");
        }
    }
}

/// 정의를 보낸 뒤의 읽기가 한 번 실패해도 묶음 끝은 나간다. 다시 해 보는 사이 기기가 다시 붙었으면 옛 묶음을 새 연결에 보내지 않는다.
#[tokio::test]
async fn resync_retries_reads_after_the_definitions() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    enable_lines(pool);
    let (bot, (_, tok)) = (&w.agents[0], &w.ops[1]);

    // 꺼진 에이전트 읽기, 빠진 에이전트 읽기 차례로 — 그 읽기만 보는 표를 잠깐 치운다.
    for (broken, back) in [
        (
            "alter table agent_assignment rename to away",
            "alter table away rename to agent_assignment",
        ),
        (
            "alter table operator rename to away",
            "alter table away rename to operator",
        ),
    ] {
        for reconnect in [false, true] {
            let hold = lock(
                pool,
                "lock table agent_exec_credential in access exclusive mode",
            )
            .await;
            let mut ws = connect(&w.base, tok).await;
            ws.send(Message::Text(json!({ "type": "hello" }).to_string().into()))
                .await
                .unwrap();
            wait_true(pool, WAITING, "agent_exec_credential").await;
            run(pool, broken, &[]).await;
            hold.rollback().await.unwrap();
            assert_eq!(
                ids(&until(&mut ws, "assign").await, "assign"),
                std::slice::from_ref(bot)
            );
            // 첫 읽기가 실패할 틈 — 그동안은 묶음 끝이 오지 않는다.
            let early = tokio::time::timeout(Duration::from_millis(700), ws.next()).await;
            assert!(early.is_err(), "{broken}: {early:?}");
            run(pool, back, &[]).await;
            if reconnect {
                // hello 를 아직 안 보낸 새 연결 — 여기로 오는 것은 옛 묶음뿐이다.
                let mut next = connect(&w.base, tok).await;
                let stale = tokio::time::timeout(Duration::from_secs(4), next.next()).await;
                assert!(stale.is_err(), "{broken}: {stale:?}");
            } else {
                let f = until(&mut ws, "assign.synced").await;
                assert_eq!(f.last().unwrap()["agentIds"], json!([bot]), "{broken}");
                assert!(ids(&f, "assign").is_empty(), "정의는 다시 안 보낸다: {f:?}");
            }
        }
    }
}

/// 배정을 여러 번 못 읽어도 같은 연결에서 계속 다시 해 보고, 읽히면 그때의 정의와 묶음 끝을 보낸다.
#[tokio::test]
async fn resync_keeps_trying_until_the_assignments_are_read() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let (bot, (_, tok)) = (&w.agents[0], &w.ops[0]);
    run(pool, "alter table agent_assignment rename to away", &[]).await;
    let mut ws = connect(&w.base, tok).await;
    ws.send(Message::Text(json!({ "type": "hello" }).to_string().into()))
        .await
        .unwrap();
    // 2초·10초 뒤 두 번만 더 해 보면 모두 실패하는 동안.
    let early = tokio::time::timeout(Duration::from_secs(14), ws.next()).await;
    assert!(early.is_err(), "{early:?}");
    run(
        pool,
        "update agent_config set instructions = 'newer' where account_id = $1::uuid",
        &[bot],
    )
    .await;
    run(pool, "alter table away rename to agent_assignment", &[]).await;
    let f = until_in(&mut ws, "assign.synced", Duration::from_secs(20)).await;
    let got: Vec<_> = f
        .iter()
        .filter(|x| x["type"] == "assign" && x["agentId"] == json!(bot))
        .collect();
    assert_eq!(got.len(), 1, "{f:?}");
    assert_eq!(got[0]["definition"]["instructions"], json!("newer"));
    let synced = f.last().unwrap()["agentIds"].as_array().unwrap();
    assert!(synced.contains(&json!(bot)), "{f:?}");
}

/// 풀 목록이 바뀌는 중에 [다시 시작]하거나 다시 붙어도 기기에 마지막으로 닿는 것은 새 목록이다.
#[tokio::test]
async fn newest_line_pools_arrive_last() {
    use harkroom_server::core::{agent_disable, operator_hub::process_hub};
    const ADVISORY_WAIT: &str = "select exists (select 1 from pg_locks l \
          where not l.granted and l.locktype = $1 \
            and l.database = (select oid from pg_database where datname = current_database()))";
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    enable_lines(pool);
    let bot = &w.agents[0];
    let (op1, tok1) = &w.ops[0];
    let line = id(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('team', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'team', $2::uuid) returning id::text",
        &[op1, &w.human],
    )
    .await;
    // 줄을 읽는 첫 질의를 옛 스냅숏을 쥔 채 세운다(둘째부터는 그냥 지난다).
    for sql in [
        "alter table agent_exec_credential rename to aec_base",
        "create sequence hold_n",
        "create function hold_first() returns boolean language plpgsql volatile as $$ begin \
           if nextval('hold_n') = 1 then perform pg_advisory_xact_lock_shared(77); end if; return true; end $$",
        "create view agent_exec_credential as select * from aec_base where hold_first()",
    ] {
        run(pool, sql, &[]).await;
    }
    run(pool, "select setval('hold_n', 1)", &[]).await;
    let (mut w1, _) = hello(&w.base, tok1).await;

    for case in ["restart", "hello"] {
        quiet(&mut w1).await;
        run(
            pool,
            "insert into aec_base(agent_id, credential_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[bot, &line, &w.human],
        )
        .await;
        run(pool, "alter sequence hold_n restart", &[]).await;
        let hold = lock(pool, "select pg_advisory_xact_lock(77)").await;
        let (base, sess, tok) = (w.base.clone(), w.sess.clone(), tok1.clone());
        let path = format!("/accounts/agents/{bot}/restart?operatorId={op1}");
        let job = tokio::spawn(async move {
            if case == "hello" {
                return Some(hello(&base, &tok).await);
            }
            let (s, b) = req(&base, Method::POST, &path, Some(&sess), "{}").await;
            assert_eq!(s, StatusCode::ACCEPTED, "{b}");
            None
        });
        wait_true(pool, ADVISORY_WAIT, "advisory").await;
        // 풀을 빼고 새 정의를 보낸다. 먼저 읽은 쪽을 기다릴 수 있으니 끝까지 기다리지 않고 푼다.
        run(
            pool,
            "delete from aec_base where agent_id = $1::uuid",
            &[bot],
        )
        .await;
        let (pl, a, op) = (pool.clone(), bot.clone(), op1.clone());
        let mut push = tokio::spawn(async move {
            let hub = process_hub().unwrap();
            agent_disable::push_lines(&pl, &hub, &a, Some(&op))
                .await
                .unwrap();
        });
        let early = tokio::time::timeout(Duration::from_secs(1), &mut push).await;
        hold.rollback().await.unwrap();
        if early.is_err() {
            push.await.unwrap();
        }
        let mut f = Vec::new();
        if let Some((ws, got)) = job.await.unwrap() {
            w1 = ws;
            f = got;
        }
        f.extend(quiet(&mut w1).await);
        let lines: Vec<bool> = f
            .iter()
            .filter(|x| x["type"] == "assign" && x["agentId"] == json!(bot))
            .map(|x| !x["definition"]["linePools"].is_null())
            .collect();
        assert_eq!(lines, [true, false], "{case}: {f:?}");
    }
}

/// [다시 시작] 요청이 정의를 보낸 뒤에 끊겨도 뒷일(빠진 기기 거두기·감사)은 끝까지 간다.
#[tokio::test]
async fn restart_finishes_after_the_request_is_dropped() {
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    let bot = &w.agents[0];
    let ((op1, tok1), (op2, tok2)) = (&w.ops[0], &w.ops[1]);
    let (mut w1, _) = hello(&w.base, tok1).await;
    let (mut w2, _) = hello(&w.base, tok2).await;

    let def = lock(pool, "lock table agent_mcp_server in access exclusive mode").await;
    let (base, sess) = (w.base.clone(), w.sess.clone());
    let path = format!("/accounts/agents/{bot}/restart");
    let call =
        tokio::spawn(async move { req(&base, Method::POST, &path, Some(&sess), "{}").await });
    wait_true(pool, WAITING, "agent_mcp_server").await;
    // 기기를 빼는 트랜잭션을 연 채로 정의를 보내게 하고, 기기를 다시 읽는 자리에서 요청을 버린다.
    let mut gone = lock(
        pool,
        "lock table agent_operator_allow in access exclusive mode",
    )
    .await;
    sqlx::query(
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
    )
    .bind(bot)
    .bind(op2)
    .execute(&mut *gone)
    .await
    .unwrap();
    def.rollback().await.unwrap();
    wait_true(pool, WAITING, "agent_operator_allow").await;
    call.abort();
    let _ = call.await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    gone.commit().await.unwrap();

    let f2 = until(&mut w2, "unassign").await;
    assert_eq!(ids(&f2, "assign"), vec![bot.clone()], "{f2:?}");
    assert_eq!(ids(&quiet(&mut w1).await, "assign"), vec![bot.clone()]);
    wait_true(
        pool,
        "select exists (select 1 from audit_log where action = 'agent.restart.requested' and target = $1)",
        bot,
    )
    .await;
    let to: Value = sqlx::query_scalar(
        "select detail->'operatorIds' from audit_log where action = 'agent.restart.requested' and target = $1",
    )
    .bind(bot)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(to, json!([op1]));
}

/// 다시 붙기·다시 시작·정의 밀기가 겹쳐도 보내기 차례를 서로 물고 멈추지 않는다. 차례의 시간 상한(10초)에 기대지 않고 끝나야 한다.
#[tokio::test]
async fn resync_and_restart_do_not_block_each_other() {
    use harkroom_server::core::{agent_disable, operator_hub::process_hub};
    let Some(url) = db_url() else { return };
    let w = world(&url).await;
    let pool = &w.pool;
    enable_lines(pool);
    let bot = &w.agents[0];
    let ((op1, tok1), (op2, tok2)) = (&w.ops[0], &w.ops[1]);
    let path = format!("/accounts/agents/{bot}/restart");
    let hub = process_hub().unwrap();

    tokio::time::timeout(Duration::from_secs(8), async {
        // 하나씩: 자기 안에서 멈추지 않는다.
        let (_w1, f) = hello(&w.base, tok1).await;
        assert!(ids(&f, "assign").contains(bot), "{f:?}");
        let (_w2, f) = hello(&w.base, tok2).await;
        assert_eq!(ids(&f, "assign"), vec![bot.clone()], "{f:?}");
        let (s, b) = req(&w.base, Method::POST, &path, Some(&w.sess), "{}").await;
        assert_eq!(s, StatusCode::ACCEPTED, "{b}");
        assert_eq!(b["operatorIds"], json!([op1, op2]));

        // 한꺼번에: 서로 물지 않는다. 다시 붙는 기기는 소켓이 바뀌는 중일 수 있어 다시 시작은 붙어 있는 op1 로만 한다.
        let one = format!("{path}?operatorId={op1}");
        for _ in 0..3 {
            let (again, restarted, pushed) = tokio::join!(
                hello(&w.base, tok2),
                req(&w.base, Method::POST, &one, Some(&w.sess), "{}"),
                agent_disable::push_lines(pool, &hub, bot, None),
            );
            assert_eq!(again.1.last().unwrap()["agentIds"], json!([bot]));
            assert_eq!(restarted.0, StatusCode::ACCEPTED, "{}", restarted.1);
            pushed.unwrap();
        }
    })
    .await
    .expect("보내기 차례에서 멈췄다");
}
