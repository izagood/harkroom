//! 설정 지정·도구 시험이 함께 쓰는 작은 워크스페이스 — 사람 셋, 에이전트 넷, 기기 하나, 채널 하나.
#![allow(dead_code)]
use crate::common;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use harkroom_server::auth::{Account, Auth, AuthPools, Via};
use harkroom_server::core::ask::AskState;
use harkroom_server::core::attachment_store::LocalStorage;
use harkroom_server::core::leak_guard::LeakGuard;
use harkroom_server::core::mcp::msg_post::answer_call;
use harkroom_server::core::msg_post::{PostState, RestState, routes};
use harkroom_server::core::setting_card;
use harkroom_server::core::setting_delegate::{self, DelegateState};
use harkroom_server::core::setting_judge::{Action, Basis, CardWhy, Turn, Verdict, judge};
use harkroom_server::core::setting_log;
use harkroom_server::core::setting_revert;
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::{agent_create, secret_writes, wake_origin};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

pub async fn mk(pool: &PgPool, handle: &str, kind: &str, role: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, $3 in ('owner','admin')) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: role == "admin",
        role: role.into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

pub struct World {
    pub pool: PgPool,
    pub st: PostState,
    pub base: String,
    pub operator: String,
    pub ch: String,
    /// 지정할 에이전트와, 같은 소유자의 다른 둘.
    pub bot: Account,
    pub second: Account,
    pub third: Account,
    /// `b` 의 에이전트.
    pub foreign: Account,
    pub a: (Account, String),
    pub b: (Account, String),
    pub admin: (Account, String),
}

pub async fn build(url: &str) -> World {
    build_with(url, None).await
}

pub async fn build_with(url: &str, guard: Option<Arc<LeakGuard>>) -> World {
    // 시험 하나가 프로세스 하나다(nextest) — env 를 나눠 쓰지 않는다.
    unsafe { std::env::set_var("HARKROOM_SETTING_CHANGE", "on") };
    let pool = PgPool::connect(url).await.unwrap();
    wake_origin::enable();
    setting_delegate::enable();
    sqlx::query("update schema_migration_run set ended_at = ended_at - interval '1 day' where name = '287_auth_work_cancel_reach.sql'")
        .execute(&pool)
        .await
        .unwrap();
    let mut people = Vec::new();
    for (h, role) in [
        ("sd-a", "member"),
        ("sd-b", "member"),
        ("sd-admin", "admin"),
    ] {
        let who = mk(&pool, h, "human", role).await;
        sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '10 days')")
            .bind(harkroom_server::auth::hash_token(h))
            .bind(&who.id)
            .execute(&pool)
            .await
            .unwrap();
        people.push((who, format!("Bearer {h}")));
    }
    let [a, b, admin]: [_; 3] = people.try_into().ok().unwrap();
    let mut bots = Vec::new();
    for (h, owner) in [
        ("sd-bot", &a),
        ("sd-second", &a),
        ("sd-third", &a),
        ("sd-foreign", &b),
    ] {
        let bot = mk(&pool, h, "agent", "member").await;
        for sql in [
            "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'community', $2::uuid)",
            "insert into agent_presence(account_id, expires_at) select $1::uuid, now() + interval '5 minutes' where $2::uuid is not null",
        ] {
            sqlx::query(sql)
                .bind(&bot.id)
                .bind(&owner.0.id)
                .execute(&pool)
                .await
                .unwrap();
        }
        bots.push(bot);
    }
    let [bot, second, third, foreign]: [_; 4] = bots.try_into().ok().unwrap();
    let operator = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'sd', md5(random()::text)) returning id::text",
    )
    .bind(&a.0.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('sd', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&a.0.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = || PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = || Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let posts = routes(
        RestState {
            post: state(),
            models: false,
            chat_decide: false,
            chat: None,
        },
        auth(),
        cors(),
    );
    let ours = setting_delegate::routes(
        DelegateState {
            write: pool.clone(),
            trust: Arc::default(),
        },
        auth(),
        cors(),
    );
    let asks = AskState {
        read: pool.clone(),
        write: pool.clone(),
        deny: Some(pool.clone()),
        approve: Some(pool.clone()),
        owner_notice: None,
    };
    let cards = setting_card::routes(
        setting_card::CardState {
            ask: asks.clone(),
            post: state(),
            storage: LocalStorage::new(std::env::temp_dir()).unwrap(),
            guard: guard.clone(),
        },
        auth(),
        cors(),
    );
    let log = setting_log::routes(
        setting_log::LogState {
            write: pool.clone(),
            trust: Arc::default(),
        },
        auth(),
        cors(),
    );
    let back = setting_revert::routes(
        setting_revert::RevertState {
            post: state(),
            guard: guard.clone(),
            trust: Arc::default(),
        },
        auth(),
        cors(),
    );
    let answers = harkroom_server::core::ask::routes(asks, auth(), cors());
    let app = posts
        .router
        .merge(ours.router)
        .merge(cards.router)
        .merge(log.router)
        .merge(back.router)
        .merge(answers.router);
    let base = format!("http://{}", common::serve(app).await);
    let st = state();
    World {
        pool,
        st,
        base,
        operator,
        ch,
        bot,
        second,
        third,
        foreign,
        a,
        b,
        admin,
    }
}

impl World {
    pub async fn http(&self, m: Method, path: &str, token: &str, body: Value) -> (u16, Value) {
        let headers = [
            ("authorization", token),
            ("content-type", "application/json"),
        ];
        let (s, _, b) = common::send(&self.base, m, path, &headers, &body.to_string()).await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    pub async fn give(&self, who: &str, agent: &str) -> u16 {
        let path = format!("/accounts/{agent}/setting-delegate");
        self.http(Method::PUT, &path, who, json!({})).await.0
    }

    pub async fn revoke(&self, who: &str, agent: &str) -> u16 {
        let path = format!("/accounts/{agent}/setting-delegate");
        self.http(Method::DELETE, &path, who, json!({})).await.0
    }

    pub async fn say(&self, who: &(Account, String), root: Option<&str>, body: &str) -> String {
        let mut v = json!({ "body": body });
        if let Some(r) = root {
            v["threadRootId"] = json!(r);
        }
        let path = format!("/channels/{}/messages", self.ch);
        let (s, b) = self.http(Method::POST, &path, &who.1, v).await;
        assert_eq!(s, 201, "{b}");
        b["id"].as_str().unwrap().to_owned()
    }

    pub async fn run(&self, sql: &'static str, args: &[&str]) {
        let mut q = sqlx::query(sql);
        for a in args {
            q = q.bind(*a);
        }
        q.execute(&self.pool).await.unwrap();
    }

    pub async fn turn(&self, agent: &Account, cause: &str) {
        match issue(&self.pool, &agent.id, &self.operator, cause, None)
            .await
            .unwrap()
        {
            Issue::Ok(_) => {}
            other => panic!("no lease: {other:?}"),
        }
    }

    pub async fn judged(&self, agent: &Account, cause: &str, action: Action<'_>) -> Verdict {
        let mut tx = self.pool.begin().await.unwrap();
        let turn = Turn {
            agent: &agent.id,
            operator: &self.operator,
            cause,
        };
        judge(&mut tx, &turn, &action).await.unwrap()
    }

    /// 다른 에이전트의 지시문을 바꾸는 일 — 지정한 사람의 요청이면 바로 적용되는 일이다.
    pub async fn plain(&self, cause: &str) -> Verdict {
        self.judged(
            &self.bot,
            cause,
            Action::AgentBehavior {
                agent: &self.second.id,
            },
        )
        .await
    }

    /// `a` 가 지정하고 `a` 의 글로 도는 턴 — 그 글.
    pub async fn ready(&self) -> String {
        assert_eq!(self.give(&self.a.1, &self.bot.id).await, 200);
        let m = self.say(&self.a, None, "@sd-bot tidy up the agents").await;
        self.turn(&self.bot, &m).await;
        m
    }

    pub async fn call(&self, from: &Account, cause: &str, root: &str, to: &str) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "body": "please", "to": [to], "expect": "report" });
        let out = answer_call(&self.st, from, &args, Some(cause), None, true, true)
            .await
            .unwrap();
        assert!(!out.contains("isError\":true"), "{out}");
        sqlx::query_scalar(
            "select id::text from message where author_id = $1::uuid order by seq desc limit 1",
        )
        .bind(&from.id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `agent` 가 `cause` 로 도는 턴에서 예약을 걸고 그 예약이 울린다 — 울린 줄.
    pub async fn woken_later(&self, agent: &Account, cause: &str, root: &str) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "notBeforeSec": 60, "reason": "later" });
        let out = harkroom_server::core::mcp::turn_wake::answer(
            &self.st,
            agent,
            &args,
            Some(cause),
            None,
            true,
        )
        .await
        .expect("no reservation");
        assert!(!out.contains("isError\":true"), "{out}");
        let line = sqlx::query_scalar(
            "update agent_wake set wake_at = now() - interval '1 second' \
              where account_id = $1::uuid and fired_at is null and canceled_at is null returning message_id::text",
        )
        .bind(&agent.id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        harkroom_server::loops::wake::sweep(&self.pool)
            .await
            .unwrap();
        line
    }
}

pub async fn uuid(pool: &PgPool) -> String {
    sqlx::query_scalar("select gen_random_uuid()::text")
        .fetch_one(pool)
        .await
        .unwrap()
}

pub fn card(v: &Verdict) -> Option<CardWhy> {
    match v {
        Verdict::Card(_, w) => w.first().copied(),
        _ => None,
    }
}

pub fn applied(v: Verdict) -> Basis {
    match v {
        Verdict::Apply(b) => b,
        other => panic!("not applied: {other:?}"),
    }
}

/// 비밀 하나를 진짜 길로 봉인해 `agent` 에게 준다.
pub async fn secret(x: &World, name: &str, value: &str, agent: Option<&str>) {
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let st = secret_writes::load_state(x.pool.clone(), x.pool.clone(), trust)
        .await
        .unwrap();
    let body = json!({ "name": name, "kind": "text", "value": value }).to_string();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/secrets")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body))
        .unwrap();
    let from = std::net::SocketAddr::from(([127, 0, 0, 1], 1));
    req.extensions_mut().insert(ConnectInfo(from));
    req.extensions_mut().insert(Auth {
        account: Some(x.a.0.clone()),
        via: Some(Via::Session),
        ..Auth::default()
    });
    let made = secret_writes::create(State(Arc::new(st)), req).await;
    assert!(made.status().is_success(), "{}", made.status());
    if let Some(agent) = agent {
        x.run(
            "insert into secret_grant(secret_id, agent_id, granted_by) select id, $2::uuid, $3::uuid from secret where name = $1",
            &[name, agent, &x.a.0.id],
        )
        .await;
    }
}

pub fn keys() {
    let dir = std::env::temp_dir().join(format!("setting-tool-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
}

/// 에이전트를 고치는 줄(`PATCH /accounts/agents/{id}`)만 띄운 서버. 소유자를 바꾸는 길은 이것 하나다.
pub async fn agent_edits(x: &World) -> String {
    let st = agent_create::AgentCreateState {
        pool: x.pool.clone(),
        write: Some(x.pool.clone()),
        patch_write: Some(x.pool.clone()),
        patch_rename: false,
        patch_disable: false,
        patch_codex_sandbox: false,
        trust: Arc::default(),
    };
    let auth = AuthPools {
        read: x.pool.clone(),
        write: Some(x.pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let app = agent_create::routes(st, auth, cors).router;
    format!("http://{}", common::serve(app).await)
}

pub async fn hand_over(x: &World, base: &str, token: &str, to: &str) -> u16 {
    let headers = [
        ("authorization", token),
        ("content-type", "application/json"),
    ];
    let path = format!("/accounts/agents/{}", x.bot.id);
    let body = json!({ "ownerAccountId": to }).to_string();
    let (s, _, _) = common::send(base, Method::PATCH, &path, &headers, &body).await;
    s.as_u16()
}

/// 값 없는 `a` 의 비밀 하나를 `agent` 에게 준다.
pub async fn grant(x: &World, agent: &str) {
    x.run(
        "with s as (insert into secret(name, kind, owner_account_id) values ('g', 'text', $2::uuid) returning id) \
         insert into secret_grant(secret_id, agent_id, granted_by) select id, $1::uuid, $2::uuid from s",
        &[agent, &x.a.0.id],
    )
    .await;
}

/// 멈춘 허락을 읽고 다시 허락하는 줄만 띄운 서버.
pub async fn paused_grants(x: &World) -> String {
    use harkroom_server::core::{grant_pause_read, secret_grant_give, secrets_read};
    let auth = || AuthPools {
        read: x.pool.clone(),
        write: Some(x.pool.clone()),
    };
    let cors = || Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let st = secrets_read::SecretsReadState {
        read: x.pool.clone(),
        write: x.pool.clone(),
        trust: Arc::default(),
    };
    let read = grant_pause_read::PausedState {
        read: x.pool.clone(),
    };
    let app = secret_grant_give::routes(st, auth(), cors())
        .router
        .merge(grant_pause_read::routes(read, auth(), cors()).router);
    format!("http://{}", common::serve(app).await)
}

/// `a` 가 확인 창에서 보는 `agent` 의 멈춘 허락(하나뿐이다).
pub async fn paused_grant(x: &World, base: &str, agent: &str) -> Value {
    let headers = [("authorization", x.a.1.as_str())];
    let path = format!("/accounts/agents/{agent}/paused-grants");
    let (s, _, b) = common::send(base, Method::GET, &path, &headers, "").await;
    assert_eq!(s.as_u16(), 200, "{b}");
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["grants"].as_array().unwrap().len(), 1, "{v}");
    v["grants"][0].clone()
}

/// 확인 창에서 `seen` 까지 본 `a` 가 다시 허락한다.
pub async fn give_again(x: &World, base: &str, agent: &str, seen: &Value) -> (u16, Value) {
    let ids: (String, String) = sqlx::query_as(
        "select secret_id::text, id::text from secret_grant where agent_id = $1::uuid",
    )
    .bind(agent)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let headers = [
        ("authorization", x.a.1.as_str()),
        ("content-type", "application/json"),
    ];
    let path = format!("/secrets/{}/grants/{}/reapprove", ids.0, ids.1);
    let body = json!({ "seenChangedAt": seen }).to_string();
    let (s, _, b) = common::send(base, Method::POST, &path, &headers, &body).await;
    (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
}

/// `agent` 에게 남은 정지 기록 — (고친 이, 내용) 을 차례대로.
pub async fn pause_records(x: &World, agent: &str) -> Vec<(String, Value)> {
    sqlx::query_as(
        "select actor_id::text, detail from audit_log \
          where action = 'secret.grant.suspended' and target = $1 order by id",
    )
    .bind(agent)
    .fetch_all(&x.pool)
    .await
    .unwrap()
}
