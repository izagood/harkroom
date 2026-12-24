//! 사용 중지·다시 켜기의 뒷일(`core/agent_disable.rs`)을 실제 Postgres 와 가짜 기기 둘로 본다.
//! 기기 하나는 배정, 하나는 허용 줄로만 이 에이전트를 돌린다(문지기 켬). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 끄면 두 기기가 모두 `unassign{drain:false}` 를 받고, 도는 세션은 멈춤 신호를 받고, 임대·넘겨받은 일·예약·안 읽은 부름이 닫힌다.
//!   두 기기를 통한 접속은 거절된다. 이웃 에이전트의 것은 하나도 바뀌지 않는다.
//! - 꺼진 동안 다시 붙은 기기는 그 에이전트의 정의 대신 `unassign` 을 받는다. 다시 띄우기는 409.
//! - 켜면 두 기기가 정의를 받고, 꺼진 동안 쌓인 부름은 닫힌다.
//! - 쉬게 해 둔 에이전트는 껐다 켜도 쉰다. 꺼진 동안 쉬게 하기를 풀어도 정의는 가지 않는다.
mod common;

use axum::http::{HeaderMap, Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{self, AuthPools, Resolved, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, set_process_hub};
use harkroom_server::core::relay::{RelayHub, set_process_relay};
use harkroom_server::core::{agent_create, gate_shadow};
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

/// 붙어서 hello 를 보내고 `assign.synced` 까지 받은 프레임(그것 포함)을 돌려준다.
async fn hello(base: &str, token: &str) -> (Ws, Vec<Value>) {
    let mut r = format!("{}/operator", base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(r).await.unwrap().0;
    ws.send(Message::Text(json!({ "type": "hello" }).to_string().into()))
        .await
        .unwrap();
    let got = until(&mut ws, "assign.synced").await;
    (ws, got)
}

async fn until(ws: &mut Ws, ty: &str) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(10), async {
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
    .unwrap_or_else(|_| panic!("no {ty} within 10s"))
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
        "insert into wake(account_id, message_id, reason, wire_id, state) \
         values ($1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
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

#[tokio::test]
async fn disable_and_enable_follow_halt() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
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
    let (bot, peer, lead) = (&agents[0], &agents[1], &agents[2]);
    let sess = format!("{tag}-sess");
    run(
        &pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(&sess), &human],
    )
    .await;

    // 허용 줄로 도는 기기까지 보게 문지기를 켠다(프로세스에 하나 — 이 파일은 시험이 하나다).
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
    let ((op1, tok1), (op2, tok2)) = (&ops[0], &ops[1]);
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
