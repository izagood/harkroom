//! 소유자 확인(`HARKROOM_OWNER_ASK`)을 실제 스키마와 라우트로 본다: 누가 시킨 일인가에 따른 네 갈래 · 카드에 싣지 않는 것 ·
//! 승인의 범위와 한 번 · 허락할 수 있는 사람과 길 · 카드 상한. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::http::Method;
use axum::routing::{get, post};
use harkroom_server::auth::{Account, Auth, Operator, Via};
use harkroom_server::core::ask::{AskState, answer};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use harkroom_server::core::{
    agent_secret_reveal, api_checks, api_results, decide_routes, owner_ask, principal_shadow,
    secret_writes, switches,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, Option<String>>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap().unwrap_or_default()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

/// 요청 머리의 `x-as`(계정) · `x-via` 로 인증 결과를 끼운다.
async fn inject(
    pool: PgPool,
    op: String,
    mut req: Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (id, via) = {
        let h = |k: &str| {
            req.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        (h("x-as"), h("x-via"))
    };
    let kind = one(
        &pool,
        "select kind from account where id = $1::uuid",
        &[&id],
    )
    .await;
    let agent = kind == "agent";
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id,
            handle: "h".into(),
            display_name: "h".into(),
            kind,
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        operator: agent.then(|| Operator {
            id: op,
            owner_account_id: String::new(),
            name: "op".into(),
        }),
        credential_hash: None,
        via: Some(if agent {
            Via::Operator
        } else if via == "pat" {
            Via::Pat
        } else {
            Via::Session
        }),
    });
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:9".parse::<std::net::SocketAddr>().unwrap(),
    ));
    next.run(req).await
}

struct Env {
    pool: PgPool,
    base: String,
    owner: String,
    other: String,
    agent: String,
    op: String,
    channel: String,
    thread: String,
}

const SECRET: &str = "prod-db-password";
const CONN: &str = "billing-api";
const PATH: &str = "/v1/invoices?customer=acme&token=s3cr3t";

impl Env {
    async fn call(&self, who: &str, method: Method, path: &str, body: Value) -> (u16, Value) {
        self.call_via(who, "session", method, path, body).await
    }

    async fn call_via(
        &self,
        who: &str,
        via: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let h = [
            ("x-as", who),
            ("x-via", via),
            ("content-type", "application/json"),
        ];
        let text = if method == Method::GET {
            String::new()
        } else {
            body.to_string()
        };
        let (s, _, b) = common::send(&self.base, method, path, &h, &text).await;
        (
            s.as_u16(),
            serde_json::from_str(&b).unwrap_or(Value::String(b)),
        )
    }

    async fn switch(&self, value: &str) {
        run(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_OWNER_ASK', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[value],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn root(&self) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
            &[&self.channel, &self.owner],
        )
        .await
    }

    /// 스레드에 원인 글을 두고 임대를 낸 뒤 시킨 사람을 정한다(빈 글자면 모름).
    async fn lease(&self, thread: &str, asker: &str, meta: &str) -> Issued {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb) returning id::text",
            &[&self.channel, &self.owner, thread, meta],
        )
        .await;
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
            &[&self.agent, &m],
        )
        .await;
        let l = match issue(&self.pool, &self.agent, &self.op, &m, None)
            .await
            .unwrap()
        {
            Issue::Ok(l) => l,
            o => panic!("expected a lease, got {o:?}"),
        };
        run(
            &self.pool,
            "update secret_turn_lease set principal_account_id = nullif($2, '')::uuid where id = $1::uuid",
            &[&l.lease_id, asker],
        )
        .await;
        l
    }

    /// (상태, 코드) — 열렸으면 코드가 비어 있다.
    async fn secret(&self, l: &Issued) -> (u16, String) {
        self.secret_named(l, SECRET).await
    }

    async fn secret_named(&self, l: &Issued, name: &str) -> (u16, String) {
        let (s, b) = self
            .call(
                &self.agent,
                Method::POST,
                "/agent/secrets/reveal",
                json!({"leaseId": l.lease_id, "token": l.token, "name": name}),
            )
            .await;
        if s == 200 {
            assert_eq!(b["valueBase64"], "aHVudGVyMg==");
        }
        (
            s,
            b["error"]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    async fn api(&self, l: &Issued, method: &str, path: &str) -> (u16, String) {
        let (s, b) = self
            .call(
                &self.agent,
                Method::POST,
                "/agent/api-checks",
                json!({"leaseId": l.lease_id, "token": l.token, "connector": CONN, "method": method, "path": path}),
            )
            .await;
        (
            s,
            b["error"]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    /// 이 스레드에서 기다리는 카드.
    async fn cards(&self, thread: &str) -> Vec<String> {
        sqlx::query_scalar(
            "select card_message_id::text from permission_request where thread_root_id = $1::uuid and status = 'pending' order by created_at",
        )
        .bind(thread)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn show(&self, who: &str, card: &str) -> (u16, Value) {
        self.call(
            who,
            Method::GET,
            &format!("/owner-approvals/{card}"),
            Value::Null,
        )
        .await
    }

    async fn allow(&self, who: &str, via: &str, card: &str, digest: &str) -> (u16, String) {
        let (s, b) = self
            .call_via(
                who,
                via,
                Method::POST,
                &format!("/owner-approvals/{card}/approve"),
                json!({"digest": digest}),
            )
            .await;
        (
            s,
            b["error"]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    /// 소유자가 카드를 열어 보고 허락한다.
    async fn grant(&self, card: &str) {
        let (s, v) = self.show(&self.owner, card).await;
        assert_eq!(s, 200, "{v}");
        let r = self
            .allow(&self.owner, "session", card, v["digest"].as_str().unwrap())
            .await;
        assert_eq!(r, (200, String::new()));
    }

    async fn meta(&self, card: &str) -> Value {
        serde_json::from_str(
            &one(
                &self.pool,
                "select meta::text from message where id = $1::uuid",
                &[card],
            )
            .await,
        )
        .unwrap()
    }
}

async fn setup() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("owner-ask-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $2, 'human', $1) returning id::text";
    let owner = one(&pool, HUMAN, &["oa_owner", "Alice"]).await;
    let other = one(&pool, HUMAN, &["oa_other", "민호"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('oa_agent', 'builder', 'agent') returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')",
        &[&agent, &owner],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op', 'h') returning id::text",
        &[&owner],
    )
    .await;
    run(
        &pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent, &op, &owner],
    )
    .await;
    let channel = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('oa', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    let conn = one(
        &pool,
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ($1, $2::uuid, 'https://billing.example.com', 'none', array['GET','POST']) returning id::text",
        &[CONN, &owner],
    )
    .await;
    run(
        &pool,
        "insert into account_grant(account_id, capability, scope, granted_by, limits, write_needs_human_cause, expires_at) \
         values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid, '{\"methods\":[\"GET\",\"POST\"],\"pathPrefix\":\"/v1\"}', false, now() + interval '1 day')",
        &[&agent, &conn, &owner],
    )
    .await;
    let post_state = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let checks = Arc::new(api_checks::ChecksState {
        deny: Some(pool.clone()),
        allow: true,
        card: Some(post_state.clone()),
        bump: true,
        secret: None,
    });
    let results = Arc::new(api_results::ApiResultsState {
        post: post_state.clone(),
    });
    let reveal = Arc::new(
        agent_secret_reveal::load_state(pool.clone())
            .await
            .unwrap()
            .with_post(post_state),
    );
    let writes = Arc::new(
        secret_writes::load_state(pool.clone(), pool.clone(), trust)
            .await
            .unwrap(),
    );
    let ask = Arc::new(AskState {
        read: pool.clone(),
        write: pool.clone(),
        deny: Some(pool.clone()),
        approve: Some(pool.clone()),
        owner_notice: None,
    });
    let asks = Router::new()
        .route("/owner-approvals/{messageId}", get(owner_ask::detail_route))
        .route(
            "/owner-approvals/{messageId}/approve",
            post(owner_ask::approve_route),
        )
        .route(
            "/channels/{id}/messages/{messageId}/ask-answer",
            post(answer),
        )
        .route(
            "/agents/{id}/permission-requests/{requestId}/approve",
            post(decide_routes::approve_route),
        )
        .with_state(ask);
    let (p, o) = (pool.clone(), op.clone());
    let app = asks
        .merge(
            Router::new()
                .route("/agent/api-checks", post(api_checks::checks_route))
                .with_state(checks),
        )
        .merge(
            Router::new()
                .route("/agent/api-results", post(api_results::results_route))
                .with_state(results),
        )
        .merge(
            Router::new()
                .route("/agent/secrets/reveal", post(agent_secret_reveal::reveal))
                .with_state(reveal),
        )
        .merge(
            Router::new()
                .route("/secrets", post(secret_writes::create))
                .with_state(writes),
        )
        .layer(axum::middleware::from_fn(
            move |req: Request, next: axum::middleware::Next| {
                inject(p.clone(), o.clone(), req, next)
            },
        ));
    let base = format!("http://{}", common::serve(app).await);
    let mut env = Env {
        pool,
        base,
        owner,
        other,
        agent,
        op,
        channel,
        thread: String::new(),
    };
    env.thread = env.root().await;
    env.add_secret(SECRET).await;
    env.switch("on").await;
    Some(env)
}

impl Env {
    async fn add_secret(&self, name: &str) {
        let (s, b) = self
            .call(
                &self.owner,
                Method::POST,
                "/secrets",
                json!({"name": name, "kind": "text", "value": "hunter2"}),
            )
            .await;
        assert!((200..300).contains(&s), "{s} {b}");
        run(
            &self.pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) select id, $2::uuid, $3::uuid from secret where name = $1",
            &[name, &self.agent, &self.owner],
        )
        .await;
    }
}

const ASK_META: &str =
    r#"{"kind":"ask","ask":{"options":[{"id":"a","label":"a"}],"to":{"kind":"human"}}}"#;

#[tokio::test]
async fn only_work_from_others_is_asked() {
    let Some(e) = setup().await else { return };
    let ok = (200, String::new());
    let required = (403, owner_ask::REQUIRED.to_owned());
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    // (시킨 사람, 원인 글, 답)
    for (asker, meta, want) in [
        (e.owner.as_str(), "{}", &ok),
        // 카드 답으로 깼는데 시킨 사람 잇기가 돌지 않는다 — 소유자가 답했을 뿐일 수 있다.
        (e.owner.as_str(), ASK_META, &unknown),
        ("", "{}", &ok),
        ("", ASK_META, &unknown),
        (e.other.as_str(), "{}", &required),
    ] {
        let t = e.root().await;
        let l = e.lease(&t, asker, meta).await;
        assert_eq!(&e.secret(&l).await, want, "secret {asker} {meta}");
        assert_eq!(&e.api(&l, "GET", PATH).await, want, "api {asker} {meta}");
        let cards = if *want == required { 2 } else { 0 };
        assert_eq!(e.cards(&t).await.len(), cards, "cards {asker} {meta}");
    }
    // 쓰기 호출은 카드 없이 거절한다. 소유자의 일은 그대로다.
    let t = e.root().await;
    let l = e.lease(&t, &e.other, "{}").await;
    assert_eq!(
        e.api(&l, "POST", "/v1/x").await,
        (403, owner_ask::WRITE_CLOSED.to_owned())
    );
    assert!(e.cards(&t).await.is_empty());
    let mine = e.lease(&t, &e.owner, "{}").await;
    assert_eq!(e.api(&mine, "POST", "/v1/x").await, ok);
    // 끄면 예전 그대로다.
    e.switch("off").await;
    assert_eq!(e.secret(&l).await, ok);
    assert_eq!(e.api(&l, "POST", "/v1/x").await, ok);
    assert!(e.cards(&t).await.is_empty());
}

#[tokio::test]
async fn a_card_answer_is_the_owners_work_only_when_traced() {
    let Some(e) = setup().await else { return };
    principal_shadow::enable();
    let ok = (200, String::new());
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    // (이은 갈래, 이은 값, 답) — 임대에는 언제나 답한 소유자가 적혀 있다.
    for (branch, traced, want) in [
        ("ask", e.owner.as_str(), &ok),
        ("ask", e.other.as_str(), &unknown),
        ("ask", "", &unknown),
        ("same", e.owner.as_str(), &unknown),
        ("", "", &unknown),
    ] {
        let t = e.root().await;
        let l = e.lease(&t, &e.owner, ASK_META).await;
        run(
            &e.pool,
            "update secret_turn_lease set shadow_principal_branch = nullif($2, ''), shadow_principal_id = nullif($3, '')::uuid \
              where id = $1::uuid",
            &[&l.lease_id, branch, traced],
        )
        .await;
        assert_eq!(&e.secret(&l).await, want, "secret {branch} {traced}");
        assert_eq!(&e.api(&l, "GET", PATH).await, want, "api {branch} {traced}");
        assert!(e.cards(&t).await.is_empty());
    }
}

/// 끝난 호출 줄 — 남이 시킨 일이면 오류 글에 든 서버 이름도 싣지 않는다. 원문은 감사에만 남는다.
#[tokio::test]
async fn finished_calls_for_others_do_not_carry_the_error_text() {
    let Some(e) = setup().await else { return };
    let raw = "invalid peer certificate: certificate not valid for name \"billing.example.com\"; \
               certificate is only valid for DnsName(\"internal.example.com\")";
    for (asker, sent, shown) in [
        (&e.other, raw, "unreachable"),
        (&e.other, "token_exchange_failed", "token_exchange_failed"),
        (&e.owner, raw, raw),
    ] {
        let t = e.root().await;
        let l = e.lease(&t, asker, "{}").await;
        if *asker == e.other {
            e.api(&l, "GET", PATH).await;
            e.grant(&e.cards(&t).await[0]).await;
        }
        assert_eq!(e.api(&l, "GET", PATH).await, (200, String::new()));
        let (s, b) = e
            .call(
                &e.agent,
                Method::POST,
                "/agent/api-results",
                json!({"leaseId": l.lease_id, "token": l.token, "connector": CONN, "method": "GET", "path": PATH,
                       "status": 0, "durationMs": 1, "bytes": 0, "error": sent}),
            )
            .await;
        assert_eq!(s, 201, "{b}");
        let id = b["messageId"].as_str().unwrap();
        assert_eq!(e.meta(id).await["apiCall"]["error"], json!(shown));
        let said = one(
            &e.pool,
            "select m::text || coalesce((select string_agg(o::text, ' ') from event_outbox o \
                where o::text like '%' || $1 || '%'), '') from message m where m.id = $1::uuid",
            &[id],
        )
        .await;
        assert_eq!(said.contains("example.com"), *asker == e.owner, "{said}");
        let audit = one(
            &e.pool,
            "select detail->>'error' from audit_log where action = 'api.call.done' and detail->>'messageId' = $1",
            &[id],
        )
        .await;
        assert_eq!(audit, if *asker == e.other { sent } else { "" });
    }
}

#[tokio::test]
async fn card_hides_the_details_and_the_owner_sees_them() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    e.secret(&l).await;
    e.api(&l, "GET", PATH).await;
    let cards = e.cards(&e.thread).await;
    assert_eq!(cards.len(), 2);
    // 스레드에 남은 글과 데이터, 내보낸 이벤트, 푸시 어디에도 내용이 없다.
    let seen = one(
        &e.pool,
        "select coalesce((select string_agg(m::text, ' ') from message m where m.thread_root_id = $1::uuid), '') \
             || coalesce((select string_agg(o::text, ' ') from event_outbox o), '') \
             || coalesce((select string_agg(p::text, ' ') from permission_request p), '')",
        &[&e.thread],
    )
    .await;
    assert!(seen.contains("민호가 시킨 일이 Alice의 비밀 하나를 읽으려 한다"));
    // 「내 차례」 목록은 빈 칸이 아니라 카드 첫 줄을 싣는다.
    let mine = harkroom_server::inbox_today::open_body(&e.pool, &e.owner, true, false)
        .await
        .unwrap()
        .to_string();
    assert!(
        mine.contains("민호가 시킨 일이 Alice의 비밀 하나를 읽으려 한다"),
        "{mine}"
    );
    assert!(!mine.contains(SECRET) && !mine.contains(CONN));
    for word in [
        SECRET, CONN, "billing", "invoices", "customer", "acme", "s3cr3t",
    ] {
        assert!(!seen.contains(word), "{word}");
    }
    let meta = e.meta(&cards[0]).await;
    assert_eq!(meta["permissionRequest"]["askerAccountId"], json!(e.other));
    assert_eq!(
        meta["ask"]["prompt"],
        "민호가 시킨 일이 Alice의 비밀 하나를 읽으려 한다"
    );
    assert!(
        meta["permissionRequest"]["requestId"]
            .as_str()
            .unwrap()
            .len()
            == 36
    );
    // 소유자만 내용을 읽는다.
    let (s, v) = e.show(&e.owner, &cards[0]).await;
    assert_eq!((s, v["name"].as_str()), (200, Some(SECRET)));
    let (s, v) = e.show(&e.owner, &cards[1]).await;
    assert_eq!(s, 200);
    assert_eq!(v["name"], CONN);
    assert_eq!(v["url"], "https://billing.example.com/v1/invoices");
    assert_eq!(v["query"], json!(["customer", "token"]));
    assert!(!v.to_string().contains("s3cr3t"));
    for (who, via) in [
        (&e.other, "session"),
        (&e.owner, "pat"),
        (&e.agent, "session"),
    ] {
        let (s, v) = e
            .call_via(
                who,
                via,
                Method::GET,
                &format!("/owner-approvals/{}", cards[0]),
                Value::Null,
            )
            .await;
        assert_eq!((s, v["error"]["code"].as_str()), (403, Some("forbidden")));
    }
}

#[tokio::test]
async fn one_approval_is_one_use_of_the_same_request() {
    let Some(e) = setup().await else { return };
    let ok = (200, String::new());
    let l = e.lease(&e.thread, &e.other, "{}").await;
    e.api(&l, "GET", PATH).await;
    e.grant(&e.cards(&e.thread).await[0]).await;
    // 다른 주소·다른 스레드·다른 사람의 일은 이 승인으로 열리지 않는다.
    assert_eq!(
        e.api(&l, "GET", "/v1/invoices?customer=acme&token=other")
            .await
            .1,
        owner_ask::REQUIRED
    );
    let t2 = e.root().await;
    let l2 = e.lease(&t2, &e.other, "{}").await;
    assert_eq!(e.api(&l2, "GET", PATH).await.1, owner_ask::REQUIRED);
    let third = one(
        &e.pool,
        "insert into account(handle, display_name, kind, login_id) values ('oa_third', 't', 'human', 'oa_third') returning id::text",
        &[],
    )
    .await;
    let l3 = e.lease(&e.thread, &third, "{}").await;
    assert_eq!(e.api(&l3, "GET", PATH).await.1, owner_ask::REQUIRED);
    // 다음 턴에서 한 번만 열린다.
    let next = e.lease(&e.thread, &e.other, "{}").await;
    assert_eq!(e.api(&next, "GET", PATH).await, ok);
    assert_eq!(e.api(&next, "GET", PATH).await.1, owner_ask::REQUIRED);

    // 비밀은 처음 연 턴이 다시 열 수 있고, 다른 턴은 못 연다.
    let t = e.root().await;
    let a = e.lease(&t, &e.other, "{}").await;
    e.secret(&a).await;
    let card = e.cards(&t).await.remove(0);
    e.grant(&card).await;
    assert!(e.meta(&card).await["permissionRequest"]["usedAt"].is_null());
    let b = e.lease(&t, &e.other, "{}").await;
    assert_eq!(e.secret(&b).await, ok);
    assert_eq!(e.secret(&b).await, ok);
    assert!(e.meta(&card).await["permissionRequest"]["usedAt"].is_string());
    assert_eq!(e.secret(&a).await.1, owner_ask::REQUIRED);
    // 1시간이 지나면 같은 턴도 못 연다.
    run(
        &e.pool,
        "update owner_use_approval set expires_at = now() - interval '1 second'",
        &[],
    )
    .await;
    assert_eq!(e.secret(&b).await.1, owner_ask::REQUIRED);
}

#[tokio::test]
async fn two_calls_at_once_spend_one_approval_once() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    e.api(&l, "GET", PATH).await;
    e.grant(&e.cards(&e.thread).await[0]).await;
    let (a, b, c) = tokio::join!(
        e.api(&l, "GET", PATH),
        e.api(&l, "GET", PATH),
        e.api(&l, "GET", PATH)
    );
    assert_eq!([a, b, c].iter().filter(|r| r.0 == 200).count(), 1);
}

#[tokio::test]
async fn only_the_owner_on_this_card_can_allow() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    e.secret(&l).await;
    let card = e.cards(&e.thread).await.remove(0);
    let digest = e.show(&e.owner, &card).await.1["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    // 결정권을 나눠 받은 사람·개인 토큰은 안 된다.
    assert_eq!(e.allow(&e.other, "session", &card, &digest).await.0, 403);
    assert_eq!(e.allow(&e.owner, "pat", &card, &digest).await.0, 403);
    assert_eq!(
        e.allow(&e.owner, "session", &card, "x").await,
        (409, "content_changed".into())
    );
    // 옛 앱의 카드 답과 요청 길은 허락하지 못한다.
    let answer = format!("/channels/{}/messages/{card}/ask-answer", e.channel);
    let (s, b) = e
        .call(
            &e.owner,
            Method::POST,
            &answer,
            json!({"optionId": "approve_once"}),
        )
        .await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (409, Some(owner_ask::UPDATE_REQUIRED)),
        "{b}"
    );
    let request = e.meta(&card).await["permissionRequest"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (s, b) = e
        .call(
            &e.owner,
            Method::POST,
            &format!("/agents/{}/permission-requests/{request}/approve", e.agent),
            json!({}),
        )
        .await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (409, Some(owner_ask::UPDATE_REQUIRED)),
        "{b}"
    );
    // 남의 거절도 안 받는다.
    let (s, b) = e
        .call(&e.other, Method::POST, &answer, json!({"optionId": "deny"}))
        .await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(e.cards(&e.thread).await.len(), 1);
    // 이름이 바뀌면 다시 보게 한다. 권한을 거두면 허락할 수 없다.
    run(
        &e.pool,
        "update secret set name = 'renamed' where name = $1",
        &[SECRET],
    )
    .await;
    assert_eq!(
        e.allow(&e.owner, "session", &card, &digest).await,
        (409, "content_changed".into())
    );
    run(&e.pool, "update secret_grant set suspended_at = now()", &[]).await;
    assert_eq!(
        e.allow(&e.owner, "session", &card, &digest).await,
        (409, "owner_changed".into())
    );
    // 소유자의 거절은 옛 길로 되고, 1시간 동안 같은 요청은 카드 없이 거절된다.
    run(&e.pool, "update secret_grant set suspended_at = null", &[]).await;
    let (s, b) = e
        .call(&e.owner, Method::POST, &answer, json!({"optionId": "deny"}))
        .await;
    assert_eq!(s, 200, "{b}");
    let l = e.lease(&e.thread, &e.other, "{}").await;
    assert_eq!(
        e.secret_named(&l, "renamed").await,
        (403, owner_ask::DENIED.into())
    );
    assert!(e.cards(&e.thread).await.is_empty());
}

#[tokio::test]
async fn approval_ends_when_the_agent_changes_hands() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    e.api(&l, "GET", PATH).await;
    e.grant(&e.cards(&e.thread).await[0]).await;
    run(
        &e.pool,
        "update owner_use_approval set owner_account_id = $1::uuid",
        &[&e.other],
    )
    .await;
    assert_eq!(e.api(&l, "GET", PATH).await.1, owner_ask::REQUIRED);
}

#[tokio::test]
async fn waiting_cards_are_limited() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    // 같은 요청이 한꺼번에 와도 카드는 하나다.
    let _ = tokio::join!(
        e.api(&l, "GET", "/v1/0"),
        e.api(&l, "GET", "/v1/0"),
        e.api(&l, "GET", "/v1/0")
    );
    assert_eq!(e.cards(&e.thread).await.len(), 1);
    let _ = tokio::join!(
        e.api(&l, "GET", "/v1/1"),
        e.api(&l, "GET", "/v1/2"),
        e.api(&l, "GET", "/v1/3"),
        e.api(&l, "GET", "/v1/4")
    );
    assert_eq!(e.cards(&e.thread).await.len(), 3);
    assert_eq!(e.api(&l, "GET", "/v1/9").await.1, owner_ask::TOO_MANY);
    // 스레드를 새로 열어도 모두 열 장까지다.
    for n in 0..4 {
        let t = e.root().await;
        let l = e.lease(&t, &e.other, "{}").await;
        for i in 0..3 {
            e.api(&l, "GET", &format!("/v1/{n}/{i}")).await;
        }
    }
    let open = one(
        &e.pool,
        "select count(*)::text from permission_request where status = 'pending'",
        &[],
    )
    .await;
    assert_eq!(open, "10");
}

#[tokio::test]
async fn refusals_for_others_do_not_name_the_connection() {
    let Some(e) = setup().await else { return };
    let l = e.lease(&e.thread, &e.other, "{}").await;
    assert_eq!(
        e.api(&l, "GET", "/private/plan").await.1,
        "path_not_allowed"
    );
    assert_eq!(
        e.api(&l, "GET", "/private/plan").await.1,
        "path_not_allowed"
    );
    let said = one(
        &e.pool,
        "select string_agg(body || meta::text, ' ') from message where thread_root_id = $1::uuid and meta ? 'blocked'",
        &[&e.thread],
    )
    .await;
    assert!(!said.is_empty());
    assert!(!said.contains(CONN) && !said.contains("private"), "{said}");
    let mine = e.lease(&e.thread, &e.owner, "{}").await;
    e.api(&mine, "GET", "/private/plan").await;
    let said = one(
        &e.pool,
        "select string_agg(body, ' ') from message where thread_root_id = $1::uuid and meta ? 'blocked'",
        &[&e.thread],
    )
    .await;
    assert!(said.contains(CONN));
}
