//! 턴을 시킨 본인의 멈추기(`core/cancel_requester.rs`)를 라우트(`POST /agent-sessions/{id}/cancel`)로 실제 스키마에서 본다:
//! 시킨 본인은 되고, 다른 사람·시킨 사람이 빈 턴·섞인 스레드·사람이 연 터미널은 403, 소유자·admin 은 그대로 된다.
//! 시킨 본인이 멈추면 그 사람이 시킨 위임과 예약만 닫히고, 소유자가 시킨 것과 시킨 사람이 빈 것은 남는다.
//! 세션은 실제 러너처럼 임대보다 먼저 시작했고, 임대와는 원인 글 id 로 잇는다. 그 id 가 없거나 깨졌거나 산 임대의 것이 아니면 403.
//! 카드 답·예약·버튼으로 깬 턴은 실제 임대 발급(`turn_lease::issue`)으로 낸 값을 읽는다 — 시킨 사람 스위치를 켠 때와 끈 때 둘 다.
//! 아래로 전하는 멈춤(스위치 둘을 켠 채)은 시킨 본인의 멈춤이면 담당 쪽에서도 그 사람이 시킨 턴·예약·위임에만 닿는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use axum::extract::{Path, Request, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check};
use harkroom_server::core::relay_routes::{self, RelayCore};
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::turn_settle::settle_hook;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};

struct Handed {
    asked: String,
    top: String,
    below: String,
    delegation: String,
    lease: String,
    wakes: [String; 2],
}

struct Env {
    admin: PgPool,
    core: Arc<RelayCore>,
    hub: RelayHub,
    channel: String,
    operator: String,
    agent: String,
    helper: String,
    now: String,
    frames: Arc<Mutex<Vec<Value>>>,
    helper_frames: Arc<Mutex<Vec<Value>>>,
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

fn cancels(frames: &Mutex<Vec<Value>>) -> usize {
    let f = frames.lock().unwrap();
    f.iter().filter(|f| f["type"] == "session.cancel").count()
}

impl Env {
    /// 글 하나 — 시킨 사람 두 칸은 `by`(없으면 비운다).
    async fn post(&self, author: &str, root: Option<&str>, by: Option<&str>) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, principal_account_id, \
                                 shadow_principal_id, shadow_principal_branch) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::uuid, $4::uuid, 'same') returning id::text",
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
        self.lease_of(&self.agent, root, by).await
    }

    async fn lease_of(&self, agent: &str, root: &str, by: Option<&str>) -> String {
        let cause = self.post(&self.helper, Some(root), None).await;
        sqlx::query_scalar(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                           created_at, expires_at, principal_account_id, shadow_principal_id, shadow_principal_branch) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                     now(), now() + interval '5 minutes', $6::uuid, $6::uuid, 'same') returning id::text",
        )
        .bind(agent)
        .bind(&self.operator)
        .bind(&cause)
        .bind(&self.channel)
        .bind(root)
        .bind(by)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// 임대에 그 에이전트의 뿌리 일을 단다.
    async fn with_work(&self, lease: &str) -> String {
        one(
            &self.admin,
            "with n as (select gen_random_uuid() as id), \
                  l as (update secret_turn_lease set auth_work_id = n.id from n where secret_turn_lease.id = $1::uuid \
                        returning secret_turn_lease.*) \
             insert into auth_work (id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
             select auth_work_id, auth_work_id, coalesce(principal_account_id, agent_id), cause_message_id, channel_id, thread_root_id, agent_id \
               from l returning id::text",
            &[lease],
        )
        .await
    }

    /// 그 일을 취소한 사람(없으면 빈 글자).
    async fn canceled_by(&self, work: &str) -> String {
        one(
            &self.admin,
            "select coalesce(canceled_by_account_id::text, '') from auth_work where id = $1::uuid",
            &[work],
        )
        .await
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
        self.wake_of(&self.agent, root, by, "").await
    }

    async fn wake_of(&self, agent: &str, root: &str, by: Option<&str>, work: &str) -> String {
        let msg = self.post(agent, Some(root), by).await;
        self.wake_row(agent, &msg, work).await;
        msg
    }

    /// 스레드 `root` 의 글 하나로 에이전트를 깨우고 실제로 임대를 받는다. `noted` 는 글에 적힌 (지금 값, 계산한 값)이다.
    /// 그 스레드의 앞 임대는 끝낸다. 돌려주는 것은 임대 id 와 그 (지금 값, 계산한 값).
    async fn turn(
        &self,
        root: &str,
        author: &str,
        kind: &str,
        meta: Value,
        noted: (Option<&str>, Option<&str>),
        reason: &str,
    ) -> (String, Option<String>, Option<String>) {
        let m: String = sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, principal_account_id, \
                                 shadow_principal_id, shadow_principal_branch) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5, $6::uuid, $7::uuid, 'same') returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .bind(kind)
        .bind(meta)
        .bind(noted.0)
        .bind(noted.1)
        .fetch_one(&self.admin)
        .await
        .unwrap();
        sqlx::query(
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
             values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
        )
        .bind(&self.agent)
        .bind(&m)
        .bind(reason)
        .execute(&self.admin)
        .await
        .unwrap();
        sqlx::query("update secret_turn_lease set ended_at = now() where thread_root_id = $1::uuid and ended_at is null")
            .bind(root)
            .execute(&self.admin)
            .await
            .unwrap();
        let Issue::Ok(i) = issue(&self.admin, &self.agent, &self.operator, &m, None)
            .await
            .unwrap()
        else {
            panic!("lease not issued");
        };
        let (now, new) = sqlx::query_as(
            "select principal_account_id::text, shadow_principal_id::text from secret_turn_lease where id = $1::uuid",
        )
        .bind(&i.lease_id)
        .fetch_one(&self.admin)
        .await
        .unwrap();
        (i.lease_id, now, new)
    }

    async fn wake_row(&self, agent: &str, msg: &str, work: &str) {
        sqlx::query(
            "insert into agent_wake(account_id, message_id, channel_id, wake_at, work_key) \
             values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour', $4)",
        )
        .bind(agent)
        .bind(msg)
        .bind(&self.channel)
        .bind(work)
        .execute(&self.admin)
        .await
        .unwrap();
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

    /// 임대가 서기 전에 시작한 세션 하나(러너의 순서) — 원인 글은 [`Env::caused`] 로 싣는다.
    fn session(&self, sid: &str, agent: &str, root: &str, mode: &str) -> Value {
        json!({ "sessionId": sid, "agentAccountId": agent, "channelId": self.channel, "threadRootId": root,
                "harness": "claude", "mode": mode, "startedAt": self.now, "acceptsInput": true })
    }

    /// 세션에 이 임대의 원인 글 id 를 싣는다.
    async fn caused(&self, mut session: Value, lease: &str) -> Value {
        let cause = one(
            &self.admin,
            "select cause_message_id::text from secret_turn_lease where id = $1::uuid",
            &[lease],
        )
        .await;
        session["causeMessageId"] = json!(cause);
        session
    }

    /// 그 에이전트의 도는 세션을 알린다.
    fn running(&self, agent: &str, sessions: Vec<Value>) {
        self.hub.on_runner_frame(
            agent,
            json!({ "type": "announce", "caps": ["cancel"], "sessions": sessions })
                .as_object()
                .unwrap(),
        );
    }

    /// 작업 행 — `delegation` 이 있으면 그 위임이 낳은 것, `parent` 는 넘긴 쪽의 작업.
    async fn work(
        &self,
        root: &str,
        assignee: &str,
        delegation: Option<&str>,
        parent: Option<&str>,
    ) -> String {
        sqlx::query_scalar(
            "with x as (select gen_random_uuid() as id) \
             insert into work(id, root_id, parent_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
             select x.id, coalesce((select p.root_id from work p where p.id = $5::uuid), x.id), $5::uuid, \
                    $1::uuid, $2::uuid, $3::uuid, $4::uuid from x returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(assignee)
        .bind(delegation)
        .bind(parent)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// `asker` 가 시킨 턴이 담당에게 일을 넘겼고, 담당은 그 작업으로 `owner` 가 시킨 턴을 돌리며 예약도 걸어 둔 스레드.
    async fn handed(&self, root: &str, asker: &str, owner: Option<&str>) -> Handed {
        let asked = self.lease(root, Some(asker)).await;
        let top = self.work(root, &self.agent, None, None).await;
        let delegation = self
            .given(root, &self.agent, &self.helper, Some(asker))
            .await;
        let below = self
            .work(root, &self.helper, Some(&delegation), Some(&top))
            .await;
        let lease = self.lease_of(&self.helper, root, owner).await;
        let wake = self.wake_of(&self.helper, root, owner, &below).await;
        // 작업 없이 위임 글을 원인으로 건 예약 — 덧붙임 스위치가 닫는 꼴.
        let bare: String = sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, principal_account_id, \
                                 shadow_principal_id, cause_message_id) \
             select $1::uuid, $2::uuid, $3::uuid, 'x', 'wake', $4::uuid, $4::uuid, message_id \
               from team_delegation where id = $5::uuid returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(&self.helper)
        .bind(owner)
        .bind(&delegation)
        .fetch_one(&self.admin)
        .await
        .unwrap();
        self.wake_row(&self.helper, &bare, "").await;
        Handed {
            asked,
            top,
            below,
            delegation,
            lease,
            wakes: [wake, bare],
        }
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

    /// `GET /agent-sessions?scope=visible` 의 줄 — 이 시험의 에이전트 것만.
    async fn seen(&self, me: &Account) -> Vec<Value> {
        let mut r = Self::req(me);
        *r.uri_mut() = "/agent-sessions?scope=visible".parse().unwrap();
        let res = relay_routes::list(State(self.core.clone()), r).await;
        assert_eq!(res.status().as_u16(), 200);
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        let rows = v["sessions"].as_array().unwrap().iter();
        rows.filter(|x| x["agentAccountId"] == self.agent.as_str())
            .cloned()
            .collect()
    }

    fn stops(&self) -> usize {
        cancels(&self.frames)
    }

    /// 끝낸 임대를 턴 끝 판정이 취소로 읽는가(사실 문장의 열째 칸).
    async fn judged_canceled(&self, agent: &str, lease: &str) -> bool {
        use sqlx::Row;
        sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
            .bind(lease)
            .execute(&self.admin)
            .await
            .unwrap();
        sqlx::query(harkroom_server::core::turn_end_judge::FACTS_SQL)
            .bind(lease)
            .bind(agent)
            .fetch_one(&self.admin)
            .await
            .unwrap()
            .get(9)
    }
}

struct People {
    owner: String,
    asker: String,
    other: String,
}

/// 소유자가 있는 에이전트 하나와 담당 하나가 붙은 서버.
async fn setup(url: &str) -> (Env, People) {
    let admin = PgPool::connect(url).await.unwrap();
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
    let helper_frames: Arc<Mutex<Vec<Value>>> = Arc::default();
    let f3 = helper_frames.clone();
    let _reg_helper = hub.add_runner(
        &helper,
        Arc::new(move |f: &Value| {
            f3.lock().unwrap().push(f.clone());
            true
        }),
    );
    let now = one(
        &admin,
        "select to_char(now() at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
        &[],
    )
    .await;
    let env = Env {
        admin,
        core,
        hub,
        channel,
        operator,
        agent: agent.clone(),
        helper: helper.clone(),
        now,
        frames,
        helper_frames,
    };
    (
        env,
        People {
            owner,
            asker,
            other,
        },
    )
}

#[tokio::test]
async fn the_requester_stops_only_their_own_turn_and_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 시험마다 프로세스가 따로다(nextest).
    unsafe {
        std::env::set_var("HARKROOM_CANCEL_DOWN", "on");
        std::env::set_var("HARKROOM_CANCEL_DOWN_CAUSE_WAKES", "on");
    }
    let (
        e,
        People {
            owner,
            asker,
            other,
        },
    ) = setup(&url).await;
    let (agent, helper) = (e.agent.clone(), e.helper.clone());
    let (own, ask, oth, adm) = (
        who(&owner, false),
        who(&asker, false),
        who(&other, false),
        who(&other, true),
    );
    let mut roots = Vec::new();
    for _ in 0..10 {
        roots.push(e.post(&owner, None, None).await);
    }
    // s1 시킨 본인 · s2 시킨 사람이 빔 · s3 두 사람이 섞임 · s4 임대 하나에 터미널 하나 · s5 멘션 둘에 임대 하나
    // s6 끝난 임대의 원인 글 · s7 원인 글 없음(옛 러너) · s8 원인 글이 깨짐 · s9·s10 담당에게 일을 넘긴 턴
    let at = |sid: &str, i: usize, mode: &str| e.session(sid, &agent, &roots[i], mode);
    let by_asker = e.handed(&roots[8], &asker, Some(&owner)).await;
    let by_owner = e.handed(&roots[9], &asker, Some(&owner)).await;
    let mut below = [
        e.session("h9", &helper, &roots[8], "mention"),
        e.session("h10", &helper, &roots[9], "mention"),
    ];
    below[0]["workId"] = json!(by_asker.below);
    below[1]["workId"] = json!(by_owner.below);
    e.running(&helper, below.to_vec());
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
    let blank = e.lease(&roots[1], None).await;
    let mixed = e.lease(&roots[2], Some(&asker)).await;
    e.lease(&roots[2], Some(&owner)).await;
    let term = e.lease(&roots[3], Some(&asker)).await;
    let crowded = e.lease(&roots[4], Some(&asker)).await;
    let gone = e.lease(&roots[5], Some(&asker)).await;
    sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
        .bind(&gone)
        .execute(&e.admin)
        .await
        .unwrap();
    harkroom_server::core::wake_origin::enable();
    let [w1, w2, w4] = [
        e.with_work(&mine).await,
        e.with_work(&blank).await,
        e.with_work(&term).await,
    ];
    for root in &roots[5..8] {
        e.lease(root, Some(&asker)).await;
    }
    let mut broken = at("s8", 7, "mention");
    broken["causeMessageId"] = json!("x");
    let mut s9 = e.caused(at("s9", 8, "mention"), &by_asker.asked).await;
    let mut s10 = e.caused(at("s10", 9, "mention"), &by_owner.asked).await;
    s9["workId"] = json!(by_asker.top);
    s10["workId"] = json!(by_owner.top);
    e.running(
        &agent,
        vec![
            e.caused(at("s1", 0, "mention"), &mine).await,
            e.caused(at("s2", 1, "mention"), &blank).await,
            e.caused(at("s3", 2, "mention"), &mixed).await,
            e.caused(at("s4", 3, "interactive"), &term).await,
            e.caused(at("s5", 4, "mention"), &crowded).await,
            at("s5b", 4, "mention"),
            e.caused(at("s6", 5, "mention"), &gone).await,
            at("s7", 6, "mention"),
            broken,
            s9,
            s10,
        ],
    );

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

    // ── 목록 ── 내가 시킨 턴에만 표지가 서고, 문이 통과시킬 때만 세션 id 가 실린다.
    let rows = e.seen(&ask).await;
    assert_eq!(rows.len(), 11);
    let at_root = &roots;
    let in_root = |i: usize| {
        rows.iter()
            .filter(move |r| r["threadRootId"] == at_root[i].as_str())
    };
    for r in &rows {
        assert_eq!(r["owned"], json!(false));
        assert_eq!(r.get("sessionId").is_some(), r["canStop"] == json!(true));
        assert!(r.get("workId").is_none());
    }
    for (i, sid) in [(0, "s1"), (8, "s9"), (9, "s10")] {
        let r = in_root(i).next().unwrap();
        assert_eq!(
            (&r["requested"], &r["sessionId"]),
            (&json!(true), &json!(sid))
        );
    }
    // 섞인 자리(2)와 붐비는 자리(4) — 4 의 `s5b` 는 원인 글이 없어 어느 임대의 세션인지 모르므로 표지가 없다.
    for (i, unmarked) in [(2, 0), (4, 1)] {
        let (marked, bare): (Vec<_>, Vec<_>) =
            in_root(i).partition(|r| r.get("requested").is_some());
        assert_eq!((marked.len(), bare.len()), (1, unmarked));
        assert!(marked[0]["requested"] == json!(true) && marked[0]["canStop"] == json!(false));
        assert!(bare.iter().all(|r| r.get("canStop").is_none()));
    }
    for i in [1, 3, 5, 6, 7] {
        assert!(in_root(i).all(|r| r.get("requested").is_none() && r.get("canStop").is_none()));
    }
    for r in e.seen(&oth).await {
        assert!(r.get("requested").is_none() && r.get("sessionId").is_none());
    }
    // 소유자·admin 의 줄에는 표지가 서지 않는다.
    for me in [&own, &adm] {
        for r in e.seen(me).await {
            assert!(r["owned"] == json!(true) && r.get("requested").is_none());
            assert!(r.get("sessionId").is_some());
        }
    }

    // ── 거절 ──
    assert_eq!(e.cancel(&oth, "s1").await, 403, "다른 사람");
    assert_eq!(e.cancel(&ask, "s2").await, 403, "시킨 사람이 빈 턴");
    assert_eq!(e.cancel(&ask, "s3").await, 403, "소유자의 턴이 섞인 스레드");
    assert_eq!(e.cancel(&ask, "s4").await, 403, "사람이 연 터미널");
    assert_eq!(e.cancel(&ask, "s5").await, 403, "임대보다 세션이 많음");
    assert_eq!(e.cancel(&ask, "s6").await, 403, "끝난 임대의 원인 글");
    assert_eq!(e.cancel(&ask, "s7").await, 403, "원인 글이 없음");
    assert_eq!(e.cancel(&ask, "s8").await, 403, "원인 글이 깨짐");
    assert_eq!(e.cancel(&ask, "none").await, 404);
    assert_eq!(e.stops(), 0, "거절은 신호를 보내지 않는다");
    for d in led.iter().chain(&held) {
        assert!(e.open(d).await);
    }
    for w in [&w1, &w2, &w4] {
        assert_eq!(e.canceled_by(w).await, "", "거절은 일을 취소하지 않는다");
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
    assert_eq!(e.canceled_by(&w1).await, asker);
    assert!(e.judged_canceled(&agent, &mine).await);
    assert!(!e.judged_canceled(&agent, &owners_old).await);

    // ── 담당이 그 작업으로 돌리는 것이 소유자가 시킨 턴이면: 위임만 닫히고 담당의 턴·예약·판정은 그대로다 ──
    assert_eq!(e.cancel(&ask, "s9").await, 202);
    assert!(!e.open(&by_asker.delegation).await);
    assert_eq!(cancels(&e.helper_frames), 0);
    for w in &by_asker.wakes {
        assert!(e.waiting(w).await);
    }
    assert!(!e.judged_canceled(&helper, &by_asker.lease).await);
    // 대조군: 같은 꼴을 소유자가 멈추면 담당까지 간다.
    assert_eq!(e.cancel(&own, "s10").await, 202);
    assert!(!e.open(&by_owner.delegation).await);
    assert_eq!(cancels(&e.helper_frames), 1);
    assert!(!e.waiting(&by_owner.wakes[0]).await);
    assert!(!e.waiting(&by_owner.wakes[1]).await);
    assert!(e.judged_canceled(&helper, &by_owner.lease).await);

    // ── 소유자·admin 은 그대로 — 스레드에 남은 것까지 닫는다 ──
    assert_eq!(e.cancel(&adm, "s2").await, 202);
    assert_eq!(e.cancel(&own, "s4").await, 202);
    assert_eq!(e.cancel(&own, "s1").await, 202);
    assert_eq!(e.canceled_by(&w2).await, other, "admin 의 멈춤");
    assert_eq!(e.canceled_by(&w4).await, "", "터미널은 턴이 아니다");
    assert_eq!(e.canceled_by(&w1).await, asker, "처음 멈춘 사람이 남는다");
    for d in led.iter().chain(&held) {
        assert!(!e.open(d).await);
    }
    assert!(!e.waiting(&wakes[1]).await && !e.waiting(&wakes[2]).await);
    assert!(e.judged_canceled(&agent, &owners_old).await);

    // ── 취소를 못 적은 멈춤은 까닭이 측정에 남는다 — 터미널과 적힌 멈춤은 남지 않는다 ──
    harkroom_server::core::measure::enable(e.admin.clone());
    for sid in ["s2", "s4", "s7", "s8"] {
        assert_eq!(e.cancel(&own, sid).await, 202);
    }
    let unmarked = async || -> Vec<(String, String)> {
        sqlx::query_as(
            "select thread_root_id::text, detail->>'branch' from measure_event \
              where kind = $1 and account_id = $2::uuid order by 1",
        )
        .bind(harkroom_server::core::wake_origin::KIND_CANCEL_UNMARKED)
        .bind(&agent)
        .fetch_all(&e.admin)
        .await
        .unwrap()
    };
    let mut want = [roots[6].clone(), roots[7].clone()].map(|r| (r, "no_cause".to_owned()));
    want.sort();
    for _ in 0..50 {
        if unmarked().await.len() >= want.len() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(unmarked().await, want);
}

impl Env {
    /// 임대와 예약 줄의 계산한 시킨 사람을 바꾼다 — 지금 값은 그대로다.
    async fn computed(&self, h: &Handed, by: Option<&str>) {
        sqlx::query(
            "with l as (update secret_turn_lease set shadow_principal_id = $1::uuid where id = $2::uuid) \
             update message set shadow_principal_id = $1::uuid where id = any($3::uuid[])",
        )
        .bind(by)
        .bind(&h.lease)
        .bind(h.wakes.to_vec())
        .execute(&self.admin)
        .await
        .unwrap();
    }

    /// 담당이 그 위임을 하다가 다시 넘긴 위임 — 위임 글의 시킨 사람은 `by`.
    async fn passed_on(&self, root: &str, h: &Handed, by: &str) -> String {
        let d = self.given(root, &self.helper, &self.agent, Some(by)).await;
        sqlx::query(
            "update team_delegation set parent_delegation_id = $2::uuid where id = $1::uuid",
        )
        .bind(&d)
        .bind(&h.delegation)
        .execute(&self.admin)
        .await
        .unwrap();
        d
    }

    /// 담당의 멈춤 신호가 간 세션.
    fn helper_stops(&self) -> Vec<String> {
        let f = self.helper_frames.lock().unwrap();
        f.iter()
            .filter(|f| f["type"] == "session.cancel")
            .map(|f| f["sessionId"].as_str().unwrap().to_owned())
            .collect()
    }

    /// 감사 줄로만 읽는 멈춤 기록이 이 임대의 턴을 멈춘 것으로 보는가.
    async fn recorded(&self, agent: &str, root: &str, lease: &str) -> bool {
        sqlx::query_scalar(harkroom_server::core::stop_record::RECORDED_SQL)
            .bind(agent)
            .bind(&self.channel)
            .bind(root)
            .bind(0_i64)
            .bind(
                one(
                    &self.admin,
                    "select cause_message_id::text from secret_turn_lease where id = $1::uuid",
                    &[lease],
                )
                .await,
            )
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }
}

/// 시킨 본인이 멈추면 담당 쪽에서도 그 사람이 시킨 턴·예약·위임에만 닿는다. 소유자와 admin 의 멈춤은 시킨 사람과 상관없이 다 닿는다.
#[tokio::test]
async fn the_requesters_stop_reaches_only_their_own_work_below() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe {
        std::env::set_var("HARKROOM_CANCEL_DOWN", "on");
        std::env::set_var("HARKROOM_CANCEL_DOWN_CAUSE_WAKES", "on");
    }
    harkroom_server::core::wake_origin::enable();
    let (e, p) = setup(&url).await;
    let (a, b) = (p.owner.as_str(), p.asker.as_str());
    let (agent, helper) = (e.agent.as_str(), e.helper.as_str());
    let (own, ask, adm) = (who(a, false), who(b, false), who(&p.other, true));

    // (이름, 담당 임대의 지금 값, 계산한 값, 멈추는 사람, 담당까지 닿는가)
    let cases = [
        ("mine", Some(b), Some(b), &ask, true),
        ("owners", Some(a), Some(a), &ask, false),
        ("blank", None, None, &ask, false),
        ("not_computed", Some(b), None, &ask, false),
        ("differs", Some(b), Some(a), &ask, false),
        ("differs_now", Some(a), Some(b), &ask, false),
        ("by_owner", Some(a), Some(a), &own, true),
        ("by_admin", None, None, &adm, true),
    ];
    for (name, now, computed, me, reaches) in cases {
        let root = e.post(a, None, None).await;
        let h = e.handed(&root, b, now).await;
        e.computed(&h, computed).await;
        // 같은 스레드·같은 작업에 소유자가 시킨 것 — 이미 만료된 턴과 그 일, 예약, 담당이 다시 넘긴 위임.
        let old = e.lease_of(helper, &root, Some(a)).await;
        let old_work = e.with_work(&old).await;
        sqlx::query("update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid")
            .bind(&old)
            .execute(&e.admin)
            .await
            .unwrap();
        let old_wake = e.wake_of(helper, &root, Some(a), &h.below).await;
        let theirs = e.passed_on(&root, &h, a).await;
        let mine = e.passed_on(&root, &h, b).await;

        let mut top = e
            .caused(e.session(name, agent, &root, "mention"), &h.asked)
            .await;
        top["workId"] = json!(h.top);
        e.running(agent, vec![top]);
        let mut low = e
            .caused(
                e.session(&format!("h-{name}"), helper, &root, "mention"),
                &h.lease,
            )
            .await;
        low["workId"] = json!(h.below);
        e.running(helper, vec![low]);

        let before = e.helper_stops().len();
        assert_eq!(e.cancel(me, name).await, 202, "{name}");
        assert!(!e.open(&h.delegation).await, "{name}");
        assert_eq!(
            e.helper_stops().len() - before,
            usize::from(reaches),
            "{name}"
        );
        for w in &h.wakes {
            assert_eq!(e.waiting(w).await, !reaches, "{name}");
        }
        let all = me.id != b;
        assert!(!e.open(&mine).await, "{name}: 멈춘 사람이 시킨 아래 위임");
        assert_eq!(e.open(&theirs).await, !all, "{name}");
        assert_eq!(e.waiting(&old_wake).await, !all, "{name}");
        assert_eq!(e.canceled_by(&old_work).await, "", "{name}");
        assert_eq!(e.recorded(helper, &root, &h.lease).await, reaches, "{name}");
        assert_eq!(e.recorded(helper, &root, &old).await, all, "{name}");
        assert_eq!(e.judged_canceled(helper, &h.lease).await, reaches, "{name}");
        assert_eq!(e.judged_canceled(helper, &old).await, all, "{name}");
        if reaches {
            let mark = one(
                &e.admin,
                "select coalesce(detail->>'via', '') || ':' || coalesce(detail->>'stoppedBy', '') from audit_log \
                  where action = 'agent.turn.canceled' and target = $1 and detail->>'threadRootId' = $2",
                &[helper, &root],
            )
            .await;
            let want = if all {
                "cancel_down:"
            } else {
                "cancel_down:requester"
            };
            assert_eq!(mark, want, "{name}");
        }
    }

    // 한 스레드에서 담당이 두 사람의 턴을 같이 돌리면 가를 수 없어 둘 다 그대로 둔다(멈추기 문과 같은 판정).
    // 원인 글이 없는 세션과, 작업을 밝히지 않아 임대로 찾은 세션도 본다.
    for (name, second, cause, work, cut) in [
        ("mixed", true, true, true, false),
        ("no_cause", false, false, true, false),
        ("by_lease", false, true, false, true),
    ] {
        let root = e.post(a, None, None).await;
        let h = e.handed(&root, b, Some(b)).await;
        sqlx::query("update secret_turn_lease set delegation_id = $2::uuid where id = $1::uuid")
            .bind(&h.lease)
            .bind(&h.delegation)
            .execute(&e.admin)
            .await
            .unwrap();
        let mut top = e
            .caused(e.session(name, agent, &root, "mention"), &h.asked)
            .await;
        top["workId"] = json!(h.top);
        e.running(agent, vec![top]);
        let mut low = e.session(&format!("h-{name}"), helper, &root, "mention");
        if cause {
            low = e.caused(low, &h.lease).await;
        }
        if work {
            low["workId"] = json!(h.below);
        }
        let mut sessions = vec![low];
        if second {
            let l = e.lease_of(helper, &root, Some(a)).await;
            let mut s = e
                .caused(e.session("mixed_a", helper, &root, "mention"), &l)
                .await;
            s["workId"] = json!(h.below);
            sessions.push(s);
        }
        e.running(helper, sessions);
        let before = e.helper_stops().len();
        assert_eq!(e.cancel(&ask, name).await, 202, "{name}");
        assert_eq!(e.helper_stops().len() - before, usize::from(cut), "{name}");
    }

    // 멈춘 턴에 이어진 일을 다른 사람이 시켰으면 시킨 본인의 멈춤은 그 일을 취소로 적지 않는다.
    let root = e.post(a, None, None).await;
    let l = e.lease(&root, Some(b)).await;
    let work = e.with_work(&l).await;
    sqlx::query("update auth_work set requester_account_id = $2::uuid where id = $1::uuid")
        .bind(&work)
        .bind(a)
        .execute(&e.admin)
        .await
        .unwrap();
    e.running(
        agent,
        vec![e.caused(e.session("w", agent, &root, "mention"), &l).await],
    );
    assert_eq!(e.cancel(&ask, "w").await, 202);
    assert_eq!(e.canceled_by(&work).await, "");
    assert_eq!(e.cancel(&own, "w").await, 202);
    assert_eq!(e.canceled_by(&work).await, a);
}

/// 실제로 낸 임대에서: 문과 목록은 계산한 시킨 사람을 따른다. `on` 은 시킨 사람 스위치 둘.
async fn the_door_follows_the_computed_asker(on: bool) {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let value = if on { "on" } else { "off" };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe {
        std::env::set_var("HARKROOM_PRINCIPAL_ASK", value);
        std::env::set_var("HARKROOM_PRINCIPAL_WAKE", value);
    }
    harkroom_server::core::switches::force_all();
    harkroom_server::core::principal_shadow::enable();
    let (e, p) = setup(&url).await;
    let (a, b) = (p.owner.as_str(), p.asker.as_str());
    let me = who(b, false);
    let answered = |by: &str| json!({ "ask": { "answeredWith": "x", "answeredBy": by } });
    let both = |by| (Some(by), Some(by));
    let some = |v: &str| Some(v.to_owned());
    let agent = e.agent.as_str();

    // (이름, 글쓴이, 종류, meta, 글에 적힌 두 값, 깨운 사유, 켰을 때의 두 값, 껐을 때의 두 값)
    let cases = [
        (
            "b_asked",
            b,
            "user",
            json!({}),
            (None, None),
            "mention",
            (some(b), some(b)),
            (some(b), some(b)),
        ),
        (
            "a_asked_b_answered",
            agent,
            "user",
            answered(b),
            both(a),
            "ask_answered",
            (None, None),
            (some(b), None),
        ),
        (
            "b_asked_a_answered",
            agent,
            "user",
            answered(a),
            both(b),
            "ask_answered",
            (some(b), some(b)),
            (some(a), some(b)),
        ),
        (
            "b_asked_rewoken",
            agent,
            "wake",
            json!({ "kind": "wake", "wake": {} }),
            both(b),
            "wake",
            (some(b), some(b)),
            (None, some(b)),
        ),
        (
            "unknown_b_answered",
            agent,
            "user",
            answered(b),
            (Some(b), None),
            "ask_answered",
            (None, None),
            (some(b), None),
        ),
        (
            "a_asked_b_pressed",
            b,
            "system",
            json!({ "uiAction": {} }),
            (Some(b), None),
            "ui_action",
            (some(b), None),
            (some(b), None),
        ),
    ];
    for (name, author, kind, meta, noted, reason, when_on, when_off) in cases {
        let root = e.post(a, None, None).await;
        let (lease, now, new) = e.turn(&root, author, kind, meta, noted, reason).await;
        assert_eq!(
            (now, new),
            if on {
                when_on.clone()
            } else {
                when_off.clone()
            },
            "{name}"
        );
        let (now, new) = if on { when_on } else { when_off };
        let mine = now.as_deref() == Some(b) && new.as_deref() == Some(b);
        // 켜면 시킨 본인의 턴 셋이 다 열리고, 끄면 직접 부른 턴만 열린다. 꺼서 더 열리는 턴은 없다.
        let opens =
            name == "b_asked" || on && ["b_asked_a_answered", "b_asked_rewoken"].contains(&name);
        assert_eq!(mine, opens, "{name}");

        e.running(
            agent,
            vec![
                e.caused(e.session(name, agent, &root, "mention"), &lease)
                    .await,
            ],
        );
        let rows = e.seen(&me).await;
        assert_eq!(rows.len(), 1, "{name}");
        let want = opens.then_some(&json!(true)).cloned();
        assert_eq!(rows[0].get("requested").cloned(), want, "{name}");
        assert_eq!(rows[0].get("canStop").cloned(), want, "{name}");
        assert_eq!(rows[0].get("sessionId").is_some(), opens, "{name}");

        // 계산한 값이 비었거나 다른 줄 — 지금 값이 나여도 내 멈춤이 닫거나 취소로 만들지 않는다.
        let mut kept = Vec::new();
        for new in [None, Some(a)] {
            let d = e.given(&root, agent, &e.helper, Some(b)).await;
            let w = e.wake(&root, Some(b)).await;
            let old = e.lease(&root, Some(b)).await;
            sqlx::query(
                "with d as (select message_id from team_delegation where id = $2::uuid), \
                      l as (update secret_turn_lease set shadow_principal_id = $1::uuid, \
                                   expires_at = now() - interval '1 second' where id = $4::uuid) \
                 update message set shadow_principal_id = $1::uuid \
                  where id = $3::uuid or id in (select message_id from d)",
            )
            .bind(new)
            .bind(&d)
            .bind(&w)
            .bind(&old)
            .execute(&e.admin)
            .await
            .unwrap();
            kept.push((d, w, old));
        }
        let mine = e.given(&root, agent, &e.helper, Some(b)).await;
        let before = e.stops();
        let status = e.cancel(&me, name).await;
        assert_eq!(status, if opens { 202 } else { 403 }, "{name}");
        assert_eq!(e.stops() - before, usize::from(opens), "{name}");
        assert_eq!(e.open(&mine).await, !opens, "{name}");
        for (d, w, old) in &kept {
            assert!(e.open(d).await && e.waiting(w).await, "{name}");
            assert!(!e.judged_canceled(agent, old).await, "{name}");
        }
        // 터미널 붙기는 그대로 소유자만이고, 소유자와 admin 의 멈춤은 값과 상관없다.
        let st = relay_routes::attach(State(e.core.clone()), Path(name.into()), Env::req(&me))
            .await
            .status();
        assert_eq!(st.as_u16(), 403, "{name}");
        assert_eq!(e.cancel(&who(a, false), name).await, 202, "{name}");
        assert_eq!(e.cancel(&who(&p.other, true), name).await, 202, "{name}");
    }
}

#[tokio::test]
async fn the_door_opens_to_who_asked_not_who_answered() {
    the_door_follows_the_computed_asker(true).await;
}

#[tokio::test]
async fn turning_the_asker_switches_off_never_opens_the_door_wider() {
    the_door_follows_the_computed_asker(false).await;
}

/// 한 자리(에이전트, 스레드)에 서버가 건 것 하나씩 — 한도 대기, 목적 다시 알림, PR 감시, 울렸지만 턴이 안 뜬 깨움 둘.
struct Served {
    waits: [String; 2],
    watch: String,
    fired: [String; 2],
}

impl Env {
    /// `who` 가 시킨 `agent` 의 일. `delegation` 이 있으면 그 위임이 낳은 하위 일이다. `who` 가 없으면 적히지 않은 일의 id 다.
    async fn duty(
        &self,
        agent: &str,
        root: &str,
        who: Option<&str>,
        delegation: Option<&str>,
    ) -> String {
        let id = one(&self.admin, "select gen_random_uuid()::text", &[]).await;
        let Some(who) = who else { return id };
        sqlx::query(
            "insert into auth_work(id, root_id, parent_id, delegation_id, requester_account_id, source_message_id, channel_id, \
                                   thread_root_id, assignee_account_id) \
             select $1::uuid, coalesce(p.id, $1::uuid), p.id, $6::uuid, $2::uuid, gen_random_uuid(), $3::uuid, $4::uuid, $5::uuid \
               from (select case when $6::uuid is not null then gen_random_uuid() end as id) p",
        )
        .bind(&id)
        .bind(who)
        .bind(&self.channel)
        .bind(root)
        .bind(agent)
        .bind(delegation)
        .execute(&self.admin)
        .await
        .unwrap();
        id
    }

    /// 일 `work` 로 서버가 건 것 하나씩. `by` 는 줄·구독에 계산돼 있는 시킨 사람이다.
    async fn served(&self, agent: &str, root: &str, work: &str, by: Option<&str>) -> Served {
        let line = async |meta: Value, by: Option<&str>, kind: &str| -> String {
            sqlx::query_scalar(
                "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, shadow_principal_id) \
                 values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5, $6::uuid) returning id::text",
            )
            .bind(&self.channel)
            .bind(root)
            .bind(agent)
            .bind(kind)
            .bind(meta)
            .bind(by)
            .fetch_one(&self.admin)
            .await
            .unwrap()
        };
        let quota = line(json!({ "wake": { "quotaWait": {} } }), by, "wake").await;
        let again = line(json!({ "wake": { "loop": {} } }), None, "wake").await;
        for m in [&quota, &again] {
            self.wake_row(agent, m, "").await;
            sqlx::query(
                "update agent_wake set auth_work_id = $2::uuid where message_id = $1::uuid",
            )
            .bind(m)
            .bind(work)
            .execute(&self.admin)
            .await
            .unwrap();
        }
        let watch = one(
            &self.admin,
            "insert into pr_watch(repo, number, head, until, expires_at) \
             values ('o/' || gen_random_uuid()::text, 1, repeat('a', 40), 'merged', now() + interval '1 hour') returning id::text",
            &[],
        )
        .await;
        sqlx::query(
            "insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id, shadow_principal_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid)",
        )
        .bind(&watch)
        .bind(agent)
        .bind(&self.channel)
        .bind(root)
        .bind(by)
        .execute(&self.admin)
        .await
        .unwrap();
        sqlx::query(
            "insert into pr_watch_work(watch_id, account_id, thread_root_id, lane, auth_work_id) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', $4::uuid)",
        )
        .bind(&watch)
        .bind(agent)
        .bind(root)
        .bind(work)
        .execute(&self.admin)
        .await
        .unwrap();
        let mut fired = Vec::new();
        for origin in ["quota_wait", "pr_watch_lead"] {
            let m = line(json!({}), by, "system").await;
            sqlx::query(
                "insert into wake(origin, account_id, message_id, reason, wire_id, state, auth_work_id) \
                 values ($1, $2::uuid, $3::uuid, 'wake', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', $4::uuid)",
            )
            .bind(origin)
            .bind(agent)
            .bind(&m)
            .bind(work)
            .execute(&self.admin)
            .await
            .unwrap();
            fired.push(m);
        }
        Served {
            waits: [quota, again],
            watch,
            fired: fired.try_into().unwrap(),
        }
    }

    /// 아직 남아 있는가 — (한도 대기, 목적 다시 알림, 감시, 울린 깨움 둘).
    async fn standing(&self, s: &Served) -> [bool; 5] {
        let watch: bool = sqlx::query_scalar(
            "select exists(select 1 from pr_watch_subscriber where watch_id = $1::uuid)",
        )
        .bind(&s.watch)
        .fetch_one(&self.admin)
        .await
        .unwrap();
        let mut fired = [false; 2];
        for (i, m) in s.fired.iter().enumerate() {
            fired[i] = sqlx::query_scalar(
                "select state <> 'canceled' from wake where message_id = $1::uuid",
            )
            .bind(m)
            .fetch_one(&self.admin)
            .await
            .unwrap();
        }
        [
            self.waiting(&s.waits[0]).await,
            self.waiting(&s.waits[1]).await,
            watch,
            fired[0],
            fired[1],
        ]
    }
}

/// 서버가 건 예약과 PR 감시: 시킨 본인이 멈추면 멈춘 에이전트와 담당 양쪽에서 그 사람이 시킨 것만 닫힌다. 소유자·admin 이 멈추면 담당 쪽은
/// 같고, 멈춘 에이전트 쪽은 그 턴의 일을 모르면(여기서는 임대에 일이 없다) 예약만 모두 닫힌다.
#[tokio::test]
async fn the_requesters_stop_closes_what_the_server_set_for_them() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe {
        std::env::set_var("HARKROOM_CANCEL_DOWN", "on");
        std::env::set_var("HARKROOM_CANCEL_DOWN_CAUSE_WAKES", "on");
    }
    harkroom_server::core::wake_origin::enable();
    let (e, p) = setup(&url).await;
    if let Ok(w) = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        let pool = PgPool::connect(&w).await.unwrap();
        let need = harkroom_server::core::requester_wakes::WATCH_CLOSE_PRIVILEGES;
        let missing = harkroom_server::write::missing_in(&pool, need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    let (a, b) = (p.owner.as_str(), p.asker.as_str());
    let (agent, helper) = (e.agent.as_str(), e.helper.as_str());
    let (own, ask, adm) = (who(a, false), who(b, false), who(&p.other, true));
    const ALL: [bool; 5] = [true; 5];
    const NONE: [bool; 5] = [false; 5];

    // 권한이 없어 감시 닫기가 꺼져 있으면 감시만 남는다. 켠 뒤로는 감시도 닫힌다.
    for (name, me, watches) in [
        ("off", &ask, false),
        ("requester", &ask, true),
        ("owner", &own, true),
        ("admin", &adm, true),
    ] {
        if watches {
            harkroom_server::core::requester_wakes::enable_watch();
        }
        let root = e.post(a, None, None).await;
        let h = e.handed(&root, b, Some(b)).await;
        let d = Some(h.delegation.as_str());
        // 담당이 다른 위임으로 하는 B 의 일 — 이번에 닫힌 위임이 아니다.
        let other = e.given(&root, &p.other, helper, Some(a)).await;
        let mut sets = Vec::new();
        for (who_, from, by, top, low) in [
            ("mine", Some(b), Some(b), NONE, NONE),
            ("owners", Some(a), Some(a), ALL, ALL),
            ("unknown", None, Some(b), ALL, ALL),
            // 일은 B 의 것인데 줄에 계산된 사람이 다르다 — 그 칸이 안 적히는 다시 알림만 닫힌다.
            (
                "differs",
                Some(b),
                Some(a),
                [true, false, true, true, true],
                [true, false, true, true, true],
            ),
            // 줄이 비었다 — 한도 대기와, 다른 몫이 없는 감시는 남는다.
            (
                "blank",
                Some(b),
                None,
                [true, false, true, true, false],
                [true, false, true, true, false],
            ),
        ] {
            let w = e.duty(agent, &root, from, None).await;
            sets.push((
                format!("{who_} top"),
                e.served(agent, &root, &w, by).await,
                top,
                true,
            ));
            if from == Some(b) && who_ != "mine" {
                // 한 위임에 담당의 일은 하나뿐이다 — 같은 일에 얹는다.
                continue;
            }
            let w = e
                .duty(
                    helper,
                    &root,
                    from,
                    if from == Some(b) { d } else { Some(&other) },
                )
                .await;
            sets.push((
                format!("{who_} low"),
                e.served(helper, &root, &w, by).await,
                low,
                false,
            ));
            if who_ == "mine" {
                for (n, by, low) in [
                    ("differs", Some(a), [true, false, true, true, true]),
                    ("blank", None, [true, false, true, true, false]),
                ] {
                    sets.push((
                        format!("{n} low"),
                        e.served(helper, &root, &w, by).await,
                        low,
                        false,
                    ));
                }
                // B 의 일이지만 이번에 닫힌 위임의 것이 아니다.
                let far = one(&e.admin, "select gen_random_uuid()::text", &[]).await;
                let w = e.duty(helper, &root, Some(b), Some(&far)).await;
                sets.push((
                    "far low".into(),
                    e.served(helper, &root, &w, by).await,
                    ALL,
                    false,
                ));
            }
        }
        // 다른 스레드의 B 의 것은 남는다.
        let away = e.post(a, None, None).await;
        let w = e.duty(agent, &away, Some(b), None).await;
        let elsewhere = e.served(agent, &away, &w, Some(b)).await;

        let mut top = e
            .caused(e.session(name, agent, &root, "mention"), &h.asked)
            .await;
        top["workId"] = json!(h.top);
        e.running(agent, vec![top]);
        let mut low = e
            .caused(
                e.session(&format!("h-{name}"), helper, &root, "mention"),
                &h.lease,
            )
            .await;
        low["workId"] = json!(h.below);
        e.running(helper, vec![low]);
        assert_eq!(e.cancel(me, name).await, 202, "{name}");
        assert!(!e.open(&h.delegation).await, "{name}");

        for (what, s, want, at_top) in &sets {
            let want = if me.id != b {
                if *at_top {
                    // 멈춘 턴의 일을 모른다 — 멈춘 에이전트의 예약만 모두 닫힌다.
                    [false, false, true, true, true]
                } else {
                    // 담당 쪽은 닫힌 위임이 낳은 일을 시킨 사람(B)의 것이 닫힌다.
                    *want
                }
            } else if watches {
                *want
            } else {
                [want[0], want[1], true, want[3], want[4]]
            };
            assert_eq!(e.standing(s).await, want, "{name}: {what}");
        }
        assert_eq!(e.standing(&elsewhere).await, ALL, "{name}: 다른 스레드");
    }
}

/// 감시를 지우지 못해도(권한 없음) 앞서 닫은 위임·예약은 그대로 닫혀 있고 깨움도 닫힌다.
#[tokio::test]
async fn a_failed_watch_close_keeps_the_rest_closed() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    harkroom_server::core::wake_origin::enable();
    harkroom_server::core::requester_wakes::enable_watch();
    let (e, p) = setup(&url).await;
    let b = p.asker.as_str();
    let agent = e.agent.as_str();
    sqlx::raw_sql(
        "create function no_delete() returns trigger language plpgsql as $$ begin raise exception 'no'; end $$; \
         create trigger no_delete before delete on pr_watch_work for each row execute function no_delete();",
    )
    .execute(&e.admin)
    .await
    .unwrap();
    let root = e.post(&p.owner, None, None).await;
    let l = e.lease(&root, Some(b)).await;
    let d = e.given(&root, agent, &e.helper, Some(b)).await;
    let own = e.wake(&root, Some(b)).await;
    let w = e.duty(agent, &root, Some(b), None).await;
    let s = e.served(agent, &root, &w, Some(b)).await;
    e.running(
        agent,
        vec![e.caused(e.session("f", agent, &root, "mention"), &l).await],
    );
    assert_eq!(e.cancel(&who(b, false), "f").await, 202);
    assert!(!e.open(&d).await);
    assert!(!e.waiting(&own).await);
    assert_eq!(e.standing(&s).await, [false, false, true, false, false]);
}

/// 소유자·admin 의 멈추기 — 서버가 건 PR 감시와 울린 깨움은 **멈춘 턴을 시킨 사람의 것만** 닫힌다. 턴이 스스로 건 예약과 위임은 전처럼 누가 시켰든
/// 닫힌다. 시킨 사람을 모르는 턴, 사람이 연 터미널, 에이전트 끄기와 `turn.cancel` 의 정리는 감시를 건드리지 않는다.
#[tokio::test]
async fn the_owners_stop_closes_what_the_stopped_turns_asker_left() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    use harkroom_server::core::turn_settle::{settle_canceled_turn, settle_canceled_turn_before};
    harkroom_server::core::wake_origin::enable();
    harkroom_server::core::requester_wakes::enable_watch();
    let (e, p) = setup(&url).await;
    let (a, b, agent) = (p.owner.as_str(), p.asker.as_str(), e.agent.as_str());
    const KEPT: [bool; 5] = [false, false, true, true, true];
    const GONE: [bool; 5] = [false; 5];
    for (who_, me) in [("owner", who(a, false)), ("admin", who(&p.other, true))] {
        for (turn, by, known, mode) in [
            ("a", a, true, "mention"),
            ("b", b, true, "mention"),
            ("unknown", b, false, "mention"),
            ("terminal", b, true, "interactive"),
        ] {
            let name = format!("{who_}-{turn}");
            let root = e.post(a, None, None).await;
            let l = e.lease(&root, Some(by)).await;
            if known {
                e.with_work(&l).await;
            }
            let mut sets = Vec::new();
            for x in [a, b] {
                let w = e.duty(agent, &root, Some(x), None).await;
                sets.push((x, e.served(agent, &root, &w, Some(x)).await));
            }
            let calls = [
                e.given(&root, agent, &e.helper, Some(a)).await,
                e.given(&root, agent, &e.helper, Some(b)).await,
            ];
            e.running(
                agent,
                vec![e.caused(e.session(&name, agent, &root, mode), &l).await],
            );
            assert_eq!(e.cancel(&me, &name).await, 202, "{name}");
            for d in &calls {
                assert!(!e.open(d).await, "{name}: 위임은 누가 시켰든 닫힌다");
            }
            for (x, s) in &sets {
                let gone = known && mode == "mention" && *x == by;
                let want = if gone { GONE } else { KEPT };
                assert_eq!(e.standing(s).await, want, "{name}: {}", *x == a);
            }
        }
    }
    // 사람의 멈추기가 아닌 정리는 그대로다.
    for before in [false, true] {
        let root = e.post(a, None, None).await;
        let l = e.lease(&root, Some(a)).await;
        e.with_work(&l).await;
        let w = e.duty(agent, &root, Some(a), None).await;
        let s = e.served(agent, &root, &w, Some(a)).await;
        if before {
            settle_canceled_turn_before(&e.admin, &root, agent, "", Some("infinity")).await;
        } else {
            settle_canceled_turn(&e.admin, &root, agent, "").await;
        }
        assert_eq!(e.standing(&s).await, KEPT, "before {before}");
    }
}
