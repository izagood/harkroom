//! 턴을 시킨 본인의 멈추기(`core/cancel_requester.rs`)를 라우트(`POST /agent-sessions/{id}/cancel`)로 실제 스키마에서 본다:
//! 시킨 본인은 되고, 다른 사람·시킨 사람이 빈 턴·섞인 스레드·사람이 연 터미널은 403, 소유자·admin 은 그대로 된다.
//! 시킨 본인이 멈추면 그 사람이 시킨 위임과 예약만 닫히고, 소유자가 시킨 것과 시킨 사람이 빈 것은 남는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use axum::extract::{Path, Request, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check};
use harkroom_server::core::relay_routes::{self, RelayCore};
use harkroom_server::core::turn_settle::settle_hook;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};

struct Env {
    admin: PgPool,
    core: Arc<RelayCore>,
    hub: RelayHub,
    channel: String,
    operator: String,
    agent: String,
    helper: String,
    frames: Arc<Mutex<Vec<Value>>>,
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role) values ($1, $1, 'human', $1, 'member') returning id::text",
        &[handle],
    )
    .await
}

async fn bot(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await
}

fn who(id: &str, admin: bool) -> Account {
    Account {
        id: id.into(),
        handle: "h".into(),
        display_name: "h".into(),
        kind: "human".into(),
        is_admin: admin,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

impl Env {
    /// 글 하나 — 시킨 사람 칸은 `by`(없으면 비운다).
    async fn post(&self, author: &str, root: Option<&str>, by: Option<&str>) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, principal_account_id) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::uuid) returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .bind(by)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    async fn lease(&self, root: &str, by: Option<&str>) -> String {
        let cause = self.post(&self.helper, Some(root), None).await;
        sqlx::query_scalar(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                           created_at, expires_at, principal_account_id) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                     now() - interval '1 minute', now() + interval '5 minutes', $6::uuid) returning id::text",
        )
        .bind(&self.agent)
        .bind(&self.operator)
        .bind(&cause)
        .bind(&self.channel)
        .bind(root)
        .bind(by)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// `lead` → `to` 의 열린 위임. 위임 글의 시킨 사람은 `by`.
    async fn given(&self, root: &str, lead: &str, to: &str, by: Option<&str>) -> String {
        let msg = self.post(lead, Some(root), by).await;
        let id = one(
            &self.admin,
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
            &[&msg, lead, &self.channel, root],
        )
        .await;
        sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
            .bind(&id)
            .bind(to)
            .execute(&self.admin)
            .await
            .unwrap();
        id
    }

    async fn wake(&self, root: &str, by: Option<&str>) -> String {
        let msg = self.post(&self.agent, Some(root), by).await;
        sqlx::query(
            "insert into agent_wake(account_id, message_id, channel_id, wake_at) \
             values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')",
        )
        .bind(&self.agent)
        .bind(&msg)
        .bind(&self.channel)
        .execute(&self.admin)
        .await
        .unwrap();
        msg
    }

    async fn open(&self, delegation: &str) -> bool {
        sqlx::query_scalar(
            "select outcome is null from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    async fn waiting(&self, wake: &str) -> bool {
        sqlx::query_scalar("select canceled_at is null from agent_wake where message_id = $1::uuid")
            .bind(wake)
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }

    /// 도는 세션을 알린다 — (세션 id, 스레드, mode).
    fn running(&self, sessions: &[(&str, &str, &str)]) {
        let list: Vec<Value> = sessions
            .iter()
            .map(|(sid, root, mode)| {
                json!({ "sessionId": sid, "agentAccountId": self.agent, "channelId": self.channel, "threadRootId": root,
                        "harness": "claude", "mode": mode, "startedAt": "2026-12-25T00:00:00Z", "acceptsInput": true })
            })
            .collect();
        self.hub.on_runner_frame(
            &self.agent,
            json!({ "type": "announce", "caps": ["cancel"], "sessions": list })
                .as_object()
                .unwrap(),
        );
    }

    fn req(me: &Account) -> Request {
        let mut r = Request::new(axum::body::Body::empty());
        r.extensions_mut().insert(Auth {
            account: Some(me.clone()),
            credential_hash: Some("x".into()),
            ..Default::default()
        });
        r
    }

    async fn cancel(&self, me: &Account, sid: &str) -> u16 {
        relay_routes::cancel(State(self.core.clone()), Path(sid.into()), Self::req(me))
            .await
            .status()
            .as_u16()
    }

    fn stops(&self) -> usize {
        let f = self.frames.lock().unwrap();
        f.iter().filter(|f| f["type"] == "session.cancel").count()
    }

    /// 끝낸 임대를 턴 끝 판정이 취소로 읽는가(사실 문장의 열째 칸).
    async fn judged_canceled(&self, lease: &str) -> bool {
        use sqlx::Row;
        sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
            .bind(lease)
            .execute(&self.admin)
            .await
            .unwrap();
        sqlx::query(harkroom_server::core::turn_end_judge::FACTS_SQL)
            .bind(lease)
            .bind(&self.agent)
            .fetch_one(&self.admin)
            .await
            .unwrap()
            .get(9)
    }
}

#[tokio::test]
async fn the_requester_stops_only_their_own_turn_and_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let tag = format!("cr{}", std::process::id());
    let owner = human(&admin, &format!("{tag}-owner")).await;
    let asker = human(&admin, &format!("{tag}-asker")).await;
    let other = human(&admin, &format!("{tag}-other")).await;
    let agent = bot(&admin, &format!("{tag}-agent")).await;
    let helper = bot(&admin, &format!("{tag}-helper")).await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let operator = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2) returning id::text",
        &[&owner, &tag],
    )
    .await;
    let channel = one(
        &admin,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'public') returning id::text",
        &[&tag],
    )
    .await;

    let hub = RelayHub::new(None);
    let link = RelayLink::spawn(
        hub.clone(),
        OperatorHub::new(),
        db_assign_check(admin.clone()),
        LinkHooks::default(),
    );
    let core = RelayCore::new(
        admin.clone(),
        write.clone(),
        Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        link,
        None,
        harkroom_server::core::ws::Timing::from_env(),
        settle_hook(write),
    );
    let frames: Arc<Mutex<Vec<Value>>> = Arc::default();
    let f2 = frames.clone();
    let _reg = hub.add_runner(
        &agent,
        Arc::new(move |f: &Value| {
            f2.lock().unwrap().push(f.clone());
            true
        }),
    );
    let e = Env {
        admin,
        core,
        hub,
        channel,
        operator,
        agent: agent.clone(),
        helper: helper.clone(),
        frames,
    };
    let (own, ask, oth, adm) = (
        who(&owner, false),
        who(&asker, false),
        who(&other, false),
        who(&other, true),
    );
    let mut roots = Vec::new();
    for _ in 0..5 {
        roots.push(e.post(&owner, None, None).await);
    }
    // s1 시킨 본인 · s2 시킨 사람이 빔 · s3 두 사람이 섞임 · s4 임대 하나에 터미널 하나 · s5 멘션 둘에 임대 하나
    e.running(&[
        ("s1", &roots[0], "mention"),
        ("s2", &roots[1], "mention"),
        ("s3", &roots[2], "mention"),
        ("s4", &roots[3], "interactive"),
        ("s5", &roots[4], "mention"),
        ("s5b", &roots[4], "mention"),
    ]);
    // 소유자가 먼저 시켰고 끝나지 않은 채 만료된 턴 — 시킨 본인의 멈춤이 이것까지 취소로 만들지 않는다.
    let owners_old = e.lease(&roots[0], Some(&owner)).await;
    sqlx::query(
        "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
    )
    .bind(&owners_old)
    .execute(&e.admin)
    .await
    .unwrap();
    let mine = e.lease(&roots[0], Some(&asker)).await;
    e.lease(&roots[1], None).await;
    e.lease(&roots[2], Some(&asker)).await;
    e.lease(&roots[2], Some(&owner)).await;
    e.lease(&roots[3], Some(&asker)).await;
    e.lease(&roots[4], Some(&asker)).await;

    // 이 에이전트가 넘긴 일·맡은 일·예약 — 시킨 사람이 나, 소유자, 모름.
    let r = roots[0].as_str();
    let led = [
        e.given(r, &agent, &helper, Some(&asker)).await,
        e.given(r, &agent, &helper, Some(&owner)).await,
        e.given(r, &agent, &helper, None).await,
    ];
    let held = [
        e.given(r, &helper, &agent, Some(&asker)).await,
        e.given(r, &helper, &agent, Some(&owner)).await,
        e.given(r, &helper, &agent, None).await,
    ];
    let wakes = [
        e.wake(r, Some(&asker)).await,
        e.wake(r, Some(&owner)).await,
        e.wake(r, None).await,
    ];

    // ── 거절 ──
    assert_eq!(e.cancel(&oth, "s1").await, 403, "다른 사람");
    assert_eq!(e.cancel(&ask, "s2").await, 403, "시킨 사람이 빈 턴");
    assert_eq!(e.cancel(&ask, "s3").await, 403, "소유자의 턴이 섞인 스레드");
    assert_eq!(e.cancel(&ask, "s4").await, 403, "사람이 연 터미널");
    assert_eq!(e.cancel(&ask, "s5").await, 403, "임대보다 세션이 많음");
    assert_eq!(e.cancel(&ask, "none").await, 404);
    assert_eq!(e.stops(), 0, "거절은 신호를 보내지 않는다");
    for d in led.iter().chain(&held) {
        assert!(e.open(d).await);
    }
    // 터미널 붙기는 시킨 본인에게 열리지 않는다.
    let st = relay_routes::attach(State(e.core.clone()), Path("s1".into()), Env::req(&ask))
        .await
        .status();
    assert_eq!(st.as_u16(), 403);

    // ── 시킨 본인 ──
    assert_eq!(e.cancel(&ask, "s1").await, 202);
    assert_eq!(e.stops(), 1);
    for set in [&led, &held] {
        assert!(!e.open(&set[0]).await, "내가 시킨 일은 닫힌다");
        assert!(e.open(&set[1]).await, "소유자가 시킨 일은 남는다");
        assert!(e.open(&set[2]).await, "모르는 일은 남는다");
    }
    assert!(!e.waiting(&wakes[0]).await);
    assert!(e.waiting(&wakes[1]).await);
    assert!(e.waiting(&wakes[2]).await);
    let via = one(
        &e.admin,
        "select detail->>'via' from audit_log where action = 'agent.turn.canceled' and actor_id = $1::uuid",
        &[&asker],
    )
    .await;
    assert_eq!(via, "requester");
    assert!(e.judged_canceled(&mine).await);
    assert!(!e.judged_canceled(&owners_old).await);

    // ── 소유자·admin 은 그대로 — 스레드에 남은 것까지 닫는다 ──
    assert_eq!(e.cancel(&adm, "s2").await, 202);
    assert_eq!(e.cancel(&own, "s4").await, 202);
    assert_eq!(e.cancel(&own, "s1").await, 202);
    for d in led.iter().chain(&held) {
        assert!(!e.open(d).await);
    }
    assert!(!e.waiting(&wakes[1]).await && !e.waiting(&wakes[2]).await);
    assert!(e.judged_canceled(&owners_old).await);
}
