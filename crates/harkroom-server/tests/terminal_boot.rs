//! 러너가 내려간 에이전트의 터미널 열기(`POST /agent-sessions/interactive`)를 실제 스키마에서 본다 — 소유자가 아니면 기기에 아무것도
//! 보내지 않는지, 꺼 둔 에이전트는 띄우지 않는지, 기다리는 사이 소유자가 바뀌면 열지 않는지.
//! 러너가 막 물러난 순간의 열기가 러너를 띄워 한 번만 더 여는지도 여기서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use axum::extract::{Request, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::operator_hub::{OpOut, OperatorHub};
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check};
use harkroom_server::core::relay_routes::{self, RelayCore};
use harkroom_server::core::turn_settle::settle_hook;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

async fn press(core: &Arc<RelayCore>, me: &str, admin: bool, agent: &str) -> (u16, Value) {
    let id = "7b000000-0000-4000-8000-000000000001";
    let body = json!({ "agentAccountId": agent, "channelId": id, "threadRootId": id });
    let mut req = Request::builder()
        .method("POST")
        .uri("/agent-sessions/interactive")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: me.into(),
            handle: "x".into(),
            display_name: "x".into(),
            kind: "human".into(),
            is_admin: admin,
            role: if admin { "admin" } else { "member" }.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        credential_hash: Some("h".into()),
        ..Auth::default()
    });
    let r = relay_routes::interactive(State(core.clone()), req).await;
    let st = r.status().as_u16();
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn wakes(rx: &mut UnboundedReceiver<OpOut>) -> usize {
    let mut n = 0;
    while let Ok(o) = rx.try_recv() {
        if let OpOut::Text(t) = o {
            let f: Value = serde_json::from_str(&t).unwrap();
            n += usize::from(f["type"] == "wake");
        }
    }
    n
}

#[tokio::test]
async fn only_the_owner_of_an_enabled_agent_boots_its_runner() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let owner = one(&pool, HUMAN, &["tb-owner"]).await;
    let other = one(&pool, HUMAN, &["tb-other"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('tb-bot', 'tb-bot', 'agent') returning id::text",
        &[],
    )
    .await;
    one(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[&agent, &owner],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'tb', 'tb') returning id::text",
        &[&owner],
    )
    .await;
    one(
        &pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning agent_id::text",
        &[&agent, &op, &owner],
    )
    .await;

    let (hub, ops) = (RelayHub::new(None), OperatorHub::new());
    let link = RelayLink::spawn(
        hub.clone(),
        ops.clone(),
        db_assign_check(pool.clone()),
        LinkHooks::default(),
    );
    let core = RelayCore::new(
        pool.clone(),
        pool.clone(),
        Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        link,
        None,
        harkroom_server::core::ws::Timing::from_env(),
        settle_hook(pool.clone()),
    );
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = ops.add_operator(&op, tx);
    ops.on_operator_message(
        &reg,
        &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
            "wakeFrames": true, "poolAgents": [agent] })
        .to_string(),
    );

    // 소유자가 아니면(admin 이어도) 기기에 아무것도 가지 않는다.
    for admin in [false, true] {
        assert_eq!(press(&core, &other, admin, &agent).await.0, 403);
    }
    assert_eq!(wakes(&mut rx), 0);

    // 꺼 둔 에이전트는 소유자가 눌러도 띄우지 않는다.
    const DISABLE: &str =
        "update account set disabled_at = now() where id = $1::uuid returning id::text";
    const ENABLE: &str =
        "update account set disabled_at = null where id = $1::uuid returning id::text";
    one(&pool, DISABLE, &[&agent]).await;
    let (st, b) = press(&core, &owner, false, &agent).await;
    assert_eq!((st, wakes(&mut rx)), (404, 0), "{b}");
    one(&pool, ENABLE, &[&agent]).await;

    // 소유자가 누르면 간다. 러너가 뜨는 사이 소유자가 바뀌면 그 러너에 열기를 보내지 않는다.
    let (core2, owner2, agent2) = (core.clone(), owner.clone(), agent.clone());
    let t = tokio::spawn(async move { press(&core2, &owner2, false, &agent2).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(wakes(&mut rx), 1);
    one(
        &pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid returning account_id::text",
        &[&agent, &other],
    )
    .await;
    let frames: Arc<Mutex<Vec<Value>>> = Arc::default();
    let f2 = frames.clone();
    let _runner = hub.add_runner(
        &agent,
        Arc::new(move |f: &Value| {
            f2.lock().unwrap().push(f.clone());
            true
        }),
    );
    let f = json!({ "type": "announce", "sessions": [], "caps": ["interactive"] });
    hub.on_runner_frame(&agent, f.as_object().unwrap());
    let (st, b) = t.await.unwrap();
    assert_eq!(st, 403, "{b}");
    assert!(
        !frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f["type"] == "interactive.open")
    );
}

/// 기기 하나의 흉내 — 떠 있는 러너 하나(`r1`)로 시작해, `wake` 를 받으면 다음 러너를 띄우고 열기에 답한다.
#[derive(Default)]
struct Seen {
    /// 열기를 받은 러너들, 온 차례대로.
    opens: Vec<String>,
    wakes: usize,
}

#[derive(Clone, Copy)]
struct Plan {
    /// 앞에서부터 몇째 러너까지 이미 물러났나 — 그 러너로 온 열기는 버리고, 조금 뒤 종료를 알린다(오퍼레이터가 하는 그대로).
    gone: usize,
    exit_after: Duration,
    /// 살아 있는 러너가 열기를 거절하는가.
    rejects: bool,
}

struct Rig {
    pool: PgPool,
    core: Arc<RelayCore>,
    ops: OperatorHub,
    reg: Arc<harkroom_server::core::operator_hub::Registration>,
    seen: Arc<Mutex<Seen>>,
    owner: String,
    other: String,
    agent: String,
}

impl Rig {
    async fn new(url: &str, tag: &str, plan: Plan) -> Self {
        let pool = PgPool::connect(url).await.unwrap();
        const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
        let owner = one(&pool, HUMAN, &[&format!("{tag}-owner")]).await;
        let other = one(&pool, HUMAN, &[&format!("{tag}-other")]).await;
        let agent = one(
            &pool,
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            &[&format!("{tag}-bot")],
        )
        .await;
        one(
            &pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
            &[&agent, &owner],
        )
        .await;
        let op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2) returning id::text",
            &[&owner, tag],
        )
        .await;
        one(
            &pool,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning agent_id::text",
            &[&agent, &op, &owner],
        )
        .await;
        let (hub, ops) = (RelayHub::new(None), OperatorHub::new());
        let link = RelayLink::spawn(
            hub.clone(),
            ops.clone(),
            db_assign_check(pool.clone()),
            LinkHooks::default(),
        );
        let core = RelayCore::new(
            pool.clone(),
            pool.clone(),
            Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
            link,
            None,
            harkroom_server::core::ws::Timing::from_env(),
            settle_hook(pool.clone()),
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reg = ops.add_operator(&op, tx);
        let reg = Arc::new(reg);
        let seen: Arc<Mutex<Seen>> = Arc::default();
        ops.on_operator_message(
            &reg,
            &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "sessions": [], "wakeFrames": true,
                "runners": [{ "agentId": agent, "runnerId": "r1", "pid": 1 }], "poolAgents": [agent] })
            .to_string(),
        );
        let announce = |r: &str| {
            json!({ "type": "runner.announce", "runnerId": r, "sessions": [], "caps": ["interactive"] }).to_string()
        };
        ops.on_operator_message(&reg, &announce("r1"));
        let (ops2, reg2, seen2, agent2) = (ops.clone(), reg.clone(), seen.clone(), agent.clone());
        tokio::spawn(async move {
            let (ops, reg, seen, agent) = (ops2, reg2, seen2, agent2);
            let mut last = 1;
            let mut exited = 0;
            let mut session: Option<String> = None;
            while let Some(out) = rx.recv().await {
                let OpOut::Text(t) = out else { continue };
                let f: Value = serde_json::from_str(&t).unwrap();
                let say = |v: Value| ops.on_operator_message(&reg, &v.to_string());
                if f["type"] == "wake" {
                    seen.lock().unwrap().wakes += 1;
                    last += 1;
                    let r = format!("r{last}");
                    say(
                        json!({ "type": "runner.started", "runnerId": r, "agentId": agent, "pid": last }),
                    );
                    ops.on_operator_message(&reg, &announce(&r));
                    continue;
                }
                if f["type"] != "interactive.open" {
                    continue;
                }
                let r = f["runnerId"].as_str().unwrap().to_owned();
                seen.lock().unwrap().opens.push(r.clone());
                let n: usize = r[1..].parse().unwrap();
                if n <= plan.gone {
                    if exited < n {
                        exited = n;
                        let (ops, reg, agent) = (ops.clone(), reg.clone(), agent.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(plan.exit_after).await;
                            for v in [
                                json!({ "type": "runner.exited", "runnerId": r, "code": 0 }),
                                json!({ "type": "runner.parked", "agentId": agent }),
                            ] {
                                ops.on_operator_message(&reg, &v.to_string());
                            }
                        });
                    }
                } else if plan.rejects {
                    say(
                        json!({ "type": "interactive.error", "runnerId": r, "requestId": f["requestId"], "message": "no" }),
                    );
                } else {
                    let created = session.is_none();
                    let sid = session.get_or_insert_with(|| format!("s-{r}")).clone();
                    if created {
                        say(
                            json!({ "type": "session.started", "runnerId": r, "session": {
                            "sessionId": sid, "agentAccountId": agent, "channelId": f["channelId"],
                            "threadRootId": f["threadRootId"], "kind": "interactive" } }),
                        );
                    }
                    say(
                        json!({ "type": "interactive.opened", "runnerId": r, "requestId": f["requestId"],
                        "sessionId": sid, "created": created }),
                    );
                }
            }
        });
        // 첫 러너의 등록(배정 확인)이 끝날 때까지.
        for _ in 0..200 {
            if hub.interactive_known(&agent) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(hub.interactive_known(&agent));
        Self {
            pool,
            core,
            ops,
            reg,
            seen,
            owner,
            other,
            agent,
        }
    }

    async fn press(&self) -> (u16, Value) {
        press(&self.core, &self.owner, false, &self.agent).await
    }

    fn seen(&self) -> (Vec<String>, usize) {
        let s = self.seen.lock().unwrap();
        (s.opens.clone(), s.wakes)
    }

    async fn until_opened_once(&self) {
        for _ in 0..200 {
            if !self.seen().0.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("열기가 가지 않았다");
    }
}

const GONE: Plan = Plan {
    gone: 1,
    exit_after: Duration::from_millis(100),
    rejects: false,
};

fn db_url() -> Option<String> {
    let url = std::env::var("HARKROOM_TEST_DATABASE_URL").ok();
    if url.is_none() {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
    }
    url
}

#[tokio::test]
async fn opening_on_a_runner_that_just_left_boots_one_and_opens_once_more() {
    let Some(url) = db_url() else { return };
    let rig = Rig::new(&url, "tg-one", GONE).await;
    let (st, b) = rig.press().await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["session"]["sessionId"], "s-r2");
    assert_eq!(rig.seen(), (vec!["r1".into(), "r2".into()], 1));

    // 나란히 눌러도 러너도 터미널도 하나다.
    let rig = Rig::new(&url, "tg-many", GONE).await;
    let all = tokio::join!(rig.press(), rig.press(), rig.press());
    for (st, b) in [all.0, all.1, all.2] {
        assert_eq!(st, 200, "{b}");
        assert_eq!(b["session"]["sessionId"], "s-r2");
    }
    assert_eq!(rig.seen().1, 1);
}

#[tokio::test]
async fn a_second_leave_a_reject_and_a_lost_device_are_not_repeated() {
    let Some(url) = db_url() else { return };
    // 새로 띄운 러너도 바로 떨어지면 거기서 끝난다.
    let rig = Rig::new(&url, "tg-twice", Plan { gone: 9, ..GONE }).await;
    let (st, b) = rig.press().await;
    assert_eq!((st, &b["error"]["code"]), (404, &json!("no_runner")), "{b}");
    assert_eq!(rig.seen(), (vec!["r1".into(), "r2".into()], 1));

    // 러너가 거절하면 그 까닭이 그대로 나간다.
    let plan = Plan {
        gone: 0,
        rejects: true,
        ..GONE
    };
    let rig = Rig::new(&url, "tg-no", plan).await;
    let (st, b) = rig.press().await;
    assert_eq!(
        (st, &b["error"]["code"]),
        (409, &json!("interactive_rejected")),
        "{b}"
    );
    assert_eq!(rig.seen(), (vec!["r1".into()], 0));

    // 기기가 끊기면 띄울 곳이 없다.
    let plan = Plan {
        exit_after: Duration::from_secs(60),
        ..GONE
    };
    let rig = Rig::new(&url, "tg-off", plan).await;
    let ((st, b), ()) = tokio::join!(rig.press(), async {
        rig.until_opened_once().await;
        rig.ops.detach(&rig.reg);
    });
    assert_eq!((st, &b["error"]["code"]), (404, &json!("no_runner")), "{b}");
    assert_eq!(rig.seen(), (vec!["r1".into()], 0));
}

#[tokio::test]
async fn the_owner_is_checked_again_before_the_second_open() {
    let Some(url) = db_url() else { return };
    let plan = Plan {
        exit_after: Duration::from_millis(800),
        ..GONE
    };
    let rig = Rig::new(&url, "tg-owner", plan).await;
    let ((st, b), _) = tokio::join!(rig.press(), async {
        rig.until_opened_once().await;
        one(
            &rig.pool,
            "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid returning account_id::text",
            &[&rig.agent, &rig.other],
        )
        .await
    });
    assert_eq!(st, 403, "{b}");
    assert_eq!(rig.seen(), (vec!["r1".into()], 0));
}
