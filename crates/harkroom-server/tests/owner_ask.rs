//! 소유자 확인(`HARKROOM_OWNER_ASK`)을 실제 스키마와 라우트로 본다: 누가 시킨 일인가에 따른 네 갈래 · 카드에 싣지 않는 것 ·
//! 승인의 범위와 한 번 · 허락할 수 있는 사람과 길 · 카드 상한. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::http::Method;
use axum::routing::{get, patch, post};
use harkroom_server::auth::{Account, Auth, Operator, Via};
use harkroom_server::core::ask::{AskState, answer};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use harkroom_server::core::{
    agent_secret_reveal, api_checks, api_results, connectors_upsert, decide_routes, owner_ask,
    principal_shadow, secret_writes, switches,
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
        self.switch_key("HARKROOM_OWNER_ASK", value).await;
    }

    async fn switch_key(&self, key: &str, value: &str) {
        run(
            &self.pool,
            "insert into switch_value (key, scope, value) values ($1, 'all', $2) \
             on conflict (key, scope) do update set value = excluded.value",
            &[key, value],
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

    /// 글 하나를 두고 에이전트를 깨운 뒤, 서버가 정한 시킨 사람 그대로 임대를 낸다.
    async fn turn(
        &self,
        thread: &str,
        author: &str,
        kind: &str,
        meta: &str,
        reason: &str,
    ) -> Issued {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5::jsonb) returning id::text",
            &[&self.channel, author, thread, kind, meta],
        )
        .await;
        self.wake_on(&m, reason).await;
        self.issued(&m).await
    }

    /// 임대의 원인 글을 `by` 의 켜진 자동화가 `trigger` 로 연 회차로 적는다. 자동화 id 를 준다.
    async fn run_of(&self, l: &Issued, by: &str, trigger: &str, initiated_by: &str) -> String {
        let a = one(
            &self.pool,
            "insert into automation(owner_id, channel_id, name, body, trigger, approved_at, enabled, mandate_session_at) \
             values ($1::uuid, $2::uuid, 'n', 'b', '{}'::jsonb, now(), true, now()) returning id::text",
            &[by, &self.channel],
        )
        .await;
        run(
            &self.pool,
            "insert into automation_run(automation_id, event_key, trigger_kind, status, message_id, initiated_by) \
             select $1::uuid, 'k', $2, 'sent', l.cause_message_id, nullif($3, '')::uuid \
               from secret_turn_lease l where l.id = $4::uuid",
            &[&a, trigger, initiated_by, &l.lease_id],
        )
        .await;
        a
    }

    /// `who` 가 버튼을 누른 줄로 깬 턴 — 서버가 줄에 누른 사람을 적는다.
    async fn pressed(&self, thread: &str, who: &str, meta: &str) -> Issued {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta, principal_account_id) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'system', $4::jsonb, $2::uuid) returning id::text",
            &[&self.channel, who, thread, meta],
        )
        .await;
        self.wake_on(&m, "ui_action").await;
        let l = self.issued(&m).await;
        let asker = one(
            &self.pool,
            "select principal_account_id::text from secret_turn_lease where id = $1::uuid",
            &[&l.lease_id],
        )
        .await;
        assert_eq!(asker, who);
        l
    }

    async fn wake_on(&self, message: &str, reason: &str) {
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
             select case when $3::text = 'wake' then 'scheduled' \
                         when $3::text = 'delegation_followup' then 'delegation_update' \
                         when a.kind = 'agent' then 'agent_call' \
                         else 'human_reply' end, \
                    $1::uuid, m.id, $3::text, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending' \
               from message m join account a on a.id = m.author_id where m.id = $2::uuid",
            &[&self.agent, message, reason],
        )
        .await;
    }

    async fn issued(&self, cause: &str) -> Issued {
        match issue(&self.pool, &self.agent, &self.op, cause, None)
            .await
            .unwrap()
        {
            Issue::Ok(l) => l,
            o => panic!("expected a lease, got {o:?}"),
        }
    }

    /// 그 임대의 턴이 쓴 글(시킨 사람이 옮겨 적힌다)로 다시 깬 턴.
    async fn next_turn(&self, thread: &str, from: &Issued, reason: &str) -> Issued {
        let cause = one(
            &self.pool,
            "select cause_message_id::text from secret_turn_lease where id = $1::uuid",
            &[&from.lease_id],
        )
        .await;
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta, principal_account_id) \
             select $1::uuid, $2::uuid, $3::uuid, 'x', $4, $5::jsonb, l.principal_account_id \
               from secret_turn_lease l where l.id = $6::uuid returning id::text",
            &[
                &self.channel,
                &self.agent,
                thread,
                if reason == "wake" { "wake" } else { "user" },
                if reason == "wake" { r#"{"kind":"wake","wake":{}}"# } else { "{}" },
                &from.lease_id,
            ],
        )
        .await;
        let mut c = self.pool.acquire().await.unwrap();
        let now = one(&self.pool, "select now()::text", &[]).await;
        if let Some((value, branch)) =
            principal_shadow::read_post(&mut c, &self.agent, &cause, &now).await
        {
            sqlx::query("update message set shadow_principal_id = $2::uuid, shadow_principal_branch = $3 where id = $1::uuid")
                .bind(&m)
                .bind(value)
                .bind(branch)
                .execute(&mut *c)
                .await
                .unwrap();
        }
        self.wake_on(&m, reason).await;
        self.issued(&m).await
    }

    async fn deny(&self, card: &str) {
        let path = format!("/channels/{}/messages/{card}/ask-answer", self.channel);
        let (s, b) = self
            .call(
                &self.owner,
                Method::POST,
                &path,
                json!({"optionId": "deny"}),
            )
            .await;
        assert_eq!(s, 200, "{b}");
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

type Privileges<'a> = &'a [(&'static str, &'static str)];

/// 적힌 권한만 가진 역할로 붙은 풀.
async fn narrow(pool: &PgPool, url: &str, tag: &str, lists: &[Privileges<'_>]) -> PgPool {
    use std::fmt::Write as _;
    let role = format!("oa_{tag}_{}", std::process::id());
    let mut sql = format!(
        "create role {role} login password '{role}' nosuperuser nobypassrls connection limit 8;"
    );
    for (target, privilege) in lists.iter().copied().flatten() {
        let _ = match target.split_once('.') {
            Some((table, column)) => {
                write!(sql, "grant {privilege} ({column}) on {table} to {role};")
            }
            None if target.ends_with("_seq") => {
                write!(sql, "grant {privilege} on sequence {target} to {role};")
            }
            None => write!(sql, "grant {privilege} on {target} to {role};"),
        };
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(pool)
        .await
        .unwrap();
    let options = url
        .parse::<sqlx::postgres::PgConnectOptions>()
        .unwrap()
        .username(&role)
        .password(&role);
    PgPool::connect_with(options).await.unwrap()
}

async fn setup() -> Option<Env> {
    setup_with(false).await
}

/// `limited` 면 쓰기 길과 내용 읽기를 기동 때 확인하는 권한만 가진 역할로 돌린다.
async fn setup_with(limited: bool) -> Option<Env> {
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
    let (write, detail_read) = if limited {
        use harkroom_server::core::{ask, decide_approve as da, decide_core as dc, msg_post as mp};
        let write = narrow(
            &pool,
            &url,
            "w",
            &[
                mp::MESSAGE_POST_PRIVILEGES,
                mp::MCP_POST_EXTRA_PRIVILEGES,
                harkroom_server::core::permission_card::REQUEST_WRITE_PRIVILEGES,
                mp::MESSAGE_POST_SEQUENCE_PRIVILEGES,
                ask::ASK_PRIVILEGES,
                dc::DENY_PRIVILEGES,
                da::APPROVE_PRIVILEGES,
                &agent_secret_reveal::privileges(),
                agent_secret_reveal::AGENT_SECRET_REVEAL_SEQUENCES,
                api_checks::API_CHECKS_DENY_PRIVILEGES,
                api_checks::API_CHECKS_ALLOW_PRIVILEGES,
                principal_shadow::SHADOW_PRIVILEGES,
                owner_ask::PRIVILEGES,
                owner_ask::READ_PRIVILEGES,
            ],
        )
        .await;
        // 글·깨움 쓰기가 드나드는 다른 표는 열어 둔다(그 권한은 그 시험들이 좁혀 본다). 비밀·연결·승인 표는 위에 적힌 칸만이다.
        run(
            &pool,
            "do $$ declare t text; r text := (select rolname from pg_roles where rolname like 'oa\\_w\\_%' \
               and has_table_privilege(oid, 'owner_use_approval', 'INSERT') and not rolsuper order by oid desc limit 1); \
             begin for t in select tablename from pg_tables where schemaname = 'public' and tablename not like 'secret%' \
               and tablename not in ('owner_use_approval', 'api_connector', 'account_grant', 'permission_request') \
             loop execute format('grant select, insert, update, delete on %I to %I', t, r); end loop; \
             execute format('grant usage on all sequences in schema public to %I', r); \
             execute format('grant execute on function permission_decide_lock(uuid, uuid, uuid) to %I', r); end $$",
            &[],
        )
        .await;
        let read = narrow(&pool, &url, "r", &[owner_ask::READ_PRIVILEGES]).await;
        assert_eq!(owner_ask::missing(&write, &read).await.unwrap(), [""; 0]);
        (write, read)
    } else {
        (pool.clone(), pool.clone())
    };
    let post_state = PostState {
        read: pool.clone(),
        write: write.clone(),
        implicit_ok: true,
    };
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let checks = Arc::new(api_checks::ChecksState {
        deny: Some(write.clone()),
        allow: true,
        card: Some(post_state.clone()),
        bump: true,
        secret: api_checks::load_secret_opener(&pool).await.unwrap(),
    });
    let results = Arc::new(api_results::ApiResultsState {
        post: post_state.clone(),
    });
    let reveal = Arc::new(
        agent_secret_reveal::load_state(write.clone())
            .await
            .unwrap()
            .with_post(post_state),
    );
    let connectors = Arc::new(connectors_upsert::ConnectorsUpsertState {
        write: pool.clone(),
        trust: trust.clone(),
    });
    let writes = Arc::new(
        secret_writes::load_state(pool.clone(), pool.clone(), trust)
            .await
            .unwrap(),
    );
    let ask = Arc::new(AskState {
        read: pool.clone(),
        write: write.clone(),
        deny: Some(write.clone()),
        approve: Some(write),
        owner_notice: None,
    });
    let detail = Arc::new(AskState {
        read: detail_read,
        ..AskState::clone(&ask)
    });
    let asks = Router::new()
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
                .route("/owner-approvals/{messageId}", get(owner_ask::detail_route))
                .with_state(detail),
        )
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
        .merge(
            Router::new()
                .route("/connectors", post(connectors_upsert::create))
                .route("/connectors/{id}", patch(connectors_upsert::patch))
                .with_state(connectors),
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

const AUTOMATION: &str = r#"{"automation":{"id":"a"}}"#;
const PRESS: &str = r#"{"uiAction":{"messageId":"00000000-0000-4000-8000-000000000000","componentId":"b","label":"Go","value":"go","uiRev":0}}"#;
const CHECKED: &str = r#"{"uiCheck":{"messageId":"00000000-0000-4000-8000-000000000000","componentId":"c","total":2}}"#;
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
        // 시킨 사람을 모른다 — 소유자의 자동화가 연 턴만 그대로다.
        ("", "{}", &unknown),
        ("", AUTOMATION, &ok),
        // 버튼을 누른 것은 시킨 말이 아니다 — 누른 이가 소유자여도 막는다.
        (e.owner.as_str(), PRESS, &unknown),
        (e.owner.as_str(), CHECKED, &unknown),
        ("", ASK_META, &unknown),
        (e.other.as_str(), "{}", &required),
    ] {
        let t = e.root().await;
        let l = e.lease(&t, asker, meta).await;
        if meta == AUTOMATION {
            e.run_of(&l, &e.owner, "schedule", "").await;
        }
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

/// 좁힌 역할 둘로: 세우기 → 내용 보기 → 허락 → 카드 답으로 깬 턴에서 열기 → 거절. 임대의 시킨 사람은 서버가 정한 그대로다.
#[tokio::test]
async fn an_allowed_card_opens_the_secret_in_the_turn_it_wakes() {
    let Some(e) = setup_with(true).await else {
        return;
    };
    principal_shadow::enable();
    e.switch_key("HARKROOM_PRINCIPAL_ASK", "on").await;
    let ok = (200, String::new());
    let l = e.turn(&e.thread, &e.other, "user", "{}", "mention").await;
    assert_eq!(e.secret(&l).await.1, owner_ask::REQUIRED);
    assert_eq!(e.api(&l, "GET", PATH).await.1, owner_ask::REQUIRED);
    let cards = e.cards(&e.thread).await;
    assert_eq!(cards.len(), 2);
    for card in &cards {
        e.grant(card).await;
    }
    let by_card = e.issued(&cards[0]).await;
    assert_eq!(e.secret(&by_card).await, ok);
    assert_eq!(e.api(&by_card, "GET", PATH).await, ok);
    // 거절한 카드로 깬 턴과 그 턴이 부른 턴은 여전히 다른 사람의 일이다.
    let t = e.root().await;
    let l = e.turn(&t, &e.other, "user", "{}", "mention").await;
    e.secret(&l).await;
    let card = e.cards(&t).await.remove(0);
    e.deny(&card).await;
    let by_card = e.issued(&card).await;
    assert_eq!(e.secret(&by_card).await.1, owner_ask::DENIED);
    let called = e.next_turn(&t, &by_card, "mention").await;
    assert_eq!(e.secret(&called).await.1, owner_ask::DENIED);
    assert_eq!(e.api(&called, "GET", PATH).await.1, owner_ask::REQUIRED);
}

/// 시킨 사람 잇기 스위치가 꺼져 있어도 소유자의 답·예약·다음 턴으로 열리지 않는다.
#[tokio::test]
async fn later_turns_stay_closed_when_the_asker_is_not_confirmed() {
    let Some(e) = setup().await else { return };
    principal_shadow::enable();
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    let l = e.turn(&e.thread, &e.other, "user", "{}", "mention").await;
    e.secret(&l).await;
    let card = e.cards(&e.thread).await.remove(0);
    e.deny(&card).await;
    let by_card = e.issued(&card).await;
    let called = e.next_turn(&e.thread, &by_card, "mention").await;
    let woken = e.next_turn(&e.thread, &by_card, "wake").await;
    let followed = e.next_turn(&e.thread, &l, "delegation_followup").await;
    for (name, l) in [
        ("card", &by_card),
        ("called", &called),
        ("woken", &woken),
        ("followed", &followed),
    ] {
        assert_eq!(e.secret(l).await, unknown, "secret {name}");
        assert_eq!(e.api(l, "GET", PATH).await, unknown, "api {name}");
    }
    assert!(e.cards(&e.thread).await.is_empty());
    // 소유자가 직접 시킨 턴과, 그 턴이 부른 턴은 그대로다. 예약은 잇기 스위치를 켜야 소유자의 일로 남는다.
    let t = e.root().await;
    let mine = e.turn(&t, &e.owner, "user", "{}", "mention").await;
    assert_eq!(e.secret(&mine).await.0, 200);
    let called = e.next_turn(&t, &mine, "mention").await;
    assert_eq!(e.secret(&called).await.0, 200);
    let woken = e.next_turn(&t, &mine, "wake").await;
    assert_eq!(e.secret(&woken).await, unknown);
    e.switch_key("HARKROOM_PRINCIPAL_WAKE", "on").await;
    let woken = e.next_turn(&t, &mine, "wake").await;
    assert_eq!(e.secret(&woken).await.0, 200);
}

/// 다른 사람이 글이나 단추로 답한 카드는 그 사람의 말로 이어지지 않는다.
#[tokio::test]
async fn a_card_someone_else_answered_does_not_open_anything() {
    let Some(e) = setup().await else { return };
    principal_shadow::enable();
    e.switch_key("HARKROOM_PRINCIPAL_ASK", "on").await;
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    for answer in [
        json!({"closedAt": "2026-01-01T00:00:00Z", "closedReason": "replied", "closedBy": e.other}),
        json!({"answeredWith": "a", "answeredBy": e.other}),
        // 답한 이를 남기기 전에 새 카드로 대체된 카드.
        json!({"closedAt": "2026-01-01T00:00:00Z", "closedReason": "superseded", "closedBy": e.agent, "replyMessageId": e.other}),
    ] {
        let t = e.root().await;
        let mine = e.turn(&t, &e.owner, "user", "{}", "mention").await;
        let mut ask = json!({"options": [{"id": "a", "label": "a"}], "to": {"kind": "human"}});
        for (k, v) in answer.as_object().unwrap() {
            ask[k] = v.clone();
        }
        let m = one(
            &e.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta, principal_account_id, \
               shadow_principal_id, shadow_principal_branch) \
             select $1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb, l.principal_account_id, \
                    l.shadow_principal_id, l.shadow_principal_branch \
               from secret_turn_lease l where l.id = $5::uuid returning id::text",
            &[
                &e.channel,
                &e.agent,
                &t,
                &json!({"kind": "ask", "ask": ask}).to_string(),
                &mine.lease_id,
            ],
        )
        .await;
        e.wake_on(&m, "mention").await;
        let l = e.issued(&m).await;
        assert_eq!(e.secret(&l).await, unknown, "{answer}");
    }
}

/// 소유자의 자동화가 연 턴도, 그 스레드에 다른 사람이 시킨 자취가 있으면 막는다.
#[tokio::test]
async fn an_automation_in_a_shared_thread_is_not_the_owners_work() {
    let Some(e) = setup().await else { return };
    principal_shadow::enable();
    let routine = e
        .turn(&e.thread, &e.owner, "user", AUTOMATION, "mention")
        .await;
    e.run_of(&routine, &e.owner, "schedule", "").await;
    assert_eq!(e.secret(&routine).await.0, 200);
    e.turn(&e.thread, &e.other, "user", "{}", "mention").await;
    let routine = e
        .turn(&e.thread, &e.owner, "user", AUTOMATION, "mention")
        .await;
    e.run_of(&routine, &e.owner, "schedule", "").await;
    assert_eq!(
        e.secret(&routine).await,
        (403, owner_ask::ASKER_UNKNOWN.to_owned())
    );
}

/// 자동화 회차는 정한 때에 열렸거나 소유자가 직접 돌린 것만 소유자의 일이다.
#[tokio::test]
async fn only_scheduled_or_owner_started_runs_are_the_owners_work() {
    let Some(e) = setup().await else { return };
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    let ok = (200, String::new());
    let start = async || {
        let t = e.root().await;
        e.turn(&t, &e.owner, "user", AUTOMATION, "mention").await
    };
    for (by, trigger, initiated_by, want) in [
        (&e.owner, "schedule", "", &ok),
        (&e.owner, "manual", e.owner.as_str(), &ok),
        (&e.owner, "manual", e.other.as_str(), &unknown),
        (&e.owner, "github", "", &unknown),
        (&e.owner, "hook", "", &unknown),
        (&e.other, "schedule", "", &unknown),
    ] {
        let l = start().await;
        e.run_of(&l, by, trigger, initiated_by).await;
        assert_eq!(&e.secret(&l).await, want, "secret {trigger} {initiated_by}");
        assert_eq!(
            &e.api(&l, "GET", PATH).await,
            want,
            "api {trigger} {initiated_by}"
        );
    }
    // 회차 기록이 없거나, 꺼졌거나, 승인·사람 세션이 없는 자동화는 아니다.
    let l = start().await;
    assert_eq!(e.secret(&l).await, unknown);
    for off in [
        "update automation set enabled = false where id = $1::uuid",
        "update automation set approved_at = null where id = $1::uuid",
        "update automation set mandate_session_at = null where id = $1::uuid",
        "update automation set deleted_at = now() where id = $1::uuid",
    ] {
        let l = start().await;
        let a = e.run_of(&l, &e.owner, "schedule", "").await;
        assert_eq!(e.secret(&l).await, ok);
        run(&e.pool, off, &[&a]).await;
        assert_eq!(e.secret(&l).await, unknown, "{off}");
    }
}

/// 소유자가 버튼을 눌러 깬 턴도, 그 턴이 부르거나 예약한 턴도 소유자의 일로 읽지 않는다.
#[tokio::test]
async fn a_pressed_button_is_not_the_owners_word() {
    let Some(e) = setup().await else { return };
    principal_shadow::enable();
    e.switch_key("HARKROOM_PRINCIPAL_ASK", "on").await;
    e.switch_key("HARKROOM_PRINCIPAL_WAKE", "on").await;
    let unknown = (403, owner_ask::ASKER_UNKNOWN.to_owned());
    for meta in [PRESS, CHECKED] {
        let t = e.root().await;
        let pressed = e.pressed(&t, &e.owner, meta).await;
        let called = e.next_turn(&t, &pressed, "mention").await;
        let woken = e.next_turn(&t, &pressed, "wake").await;
        for (name, l) in [
            ("pressed", &pressed),
            ("called", &called),
            ("woken", &woken),
        ] {
            assert_eq!(e.secret(l).await, unknown, "secret {name} {meta}");
            assert_eq!(e.api(l, "GET", PATH).await, unknown, "api {name} {meta}");
        }
        assert!(e.cards(&t).await.is_empty());
    }
    // 다른 사람이 누르면 그 사람이 시킨 일이다.
    let t = e.root().await;
    let l = e.pressed(&t, &e.other, PRESS).await;
    assert_eq!(e.secret(&l).await, (403, owner_ask::REQUIRED.to_owned()));
}

/// 소유자 확인 카드의 거울은 원본을 볼 수 있는 채널에서도 안내와 원본 링크뿐이다.
#[tokio::test]
async fn a_mirror_of_the_owner_card_shows_no_details() {
    use harkroom_server::core::mcp::message_ask::answer_plain;
    let Some(e) = setup().await else { return };
    let l = e.turn(&e.thread, &e.other, "user", "{}", "mention").await;
    e.api(&l, "GET", PATH).await;
    let card = e.cards(&e.thread).await.remove(0);
    let elsewhere = one(
        &e.pool,
        "insert into channel(name, kind, visibility) values ('oa2', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    let options = e.meta(&card).await["ask"]["options"].clone();
    let me = Account {
        id: e.agent.clone(),
        handle: "oa_agent".into(),
        display_name: "builder".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let st = PostState {
        read: e.pool.clone(),
        write: e.pool.clone(),
        implicit_ok: true,
    };
    for channel in [&e.channel, &elsewhere] {
        let args = json!({"channelId": channel, "body": "b", "options": options, "mirrorOf": card});
        let out = answer_plain(&e.pool, Some(&st), &me, &args, None, None, true)
            .await
            .expect("mirror not posted");
        assert!(!out.contains("isError\":true"), "{out}");
        let row = one(
            &e.pool,
            "select m::text from message m where m.meta->'ask'->>'mirrorOf' = $1 and m.channel_id = $2::uuid",
            &[&card, channel],
        )
        .await;
        let mirror = one(
            &e.pool,
            "select id::text from message where meta->'ask'->>'mirrorOf' = $1 and channel_id = $2::uuid",
            &[&card, channel],
        )
        .await;
        assert_eq!(
            e.meta(&mirror).await["permissionMirror"],
            json!({"rootId": card, "neutral": true})
        );
        for hidden in [
            CONN,
            "example.com",
            "/v1/invoices",
            "s3cr3t",
            "민호",
            "Alice",
        ] {
            assert!(!row.contains(hidden), "{hidden}: {row}");
        }
        assert_eq!(
            e.meta(&mirror).await["ask"]["prompt"],
            owner_ask::MIRROR_PROMPT
        );
    }
    // 묶음 카드의 줄 — 같은 채널이면 원본의 물음, 다른 채널이면 거울과 같은 고정 글.
    let asked = e.meta(&card).await["ask"]["prompt"].clone();
    assert!(asked.as_str().unwrap().contains("민호"));
    for (channel, want) in [
        (&e.channel, asked),
        (&elsewhere, json!(owner_ask::MIRROR_PROMPT)),
    ] {
        use harkroom_server::core::ask_bundle_add::{parse_args, prepare_new};
        let args = json!({"channelId": channel, "threadRootId": e.thread, "body": "b", "items": [{"mirrorOf": card}]});
        let Ok(items) = prepare_new(&e.pool, &e.agent, &parse_args(&args).unwrap())
            .await
            .unwrap()
        else {
            panic!("bundle refused")
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["prompt"], want);
    }
}

/// 「AI 연결」에서 넣은 키는 API 연결에 쓰지 않는다 — 만들기·고치기·호출 모두. 일반 비밀은 그대로다.
#[tokio::test]
async fn entered_keys_stay_out_of_connectors() {
    let Some(e) = setup().await else { return };
    let id_of = "select id::text from secret where name = $1";
    let plain = one(&e.pool, id_of, &[SECRET]).await;
    e.add_secret("entered-key").await;
    let entered = one(&e.pool, id_of, &["entered-key"]).await;
    run(
        &e.pool,
        "update secret set exec_entered = true where id = $1::uuid",
        &[&entered],
    )
    .await;
    let send = |method: Method, path: String, body: Value| {
        let e = &e;
        async move {
            let (s, b) = e.call(&e.owner, method, &path, body).await;
            (
                s,
                b["error"]["code"].as_str().unwrap_or_default().to_owned(),
            )
        }
    };
    let refused = (400, "exec_entered".to_owned());
    let make = |name: &str, secret: &str| json!({"name": name, "baseUrl": "https://api.example.com", "authKind": "bearer", "secretId": secret, "methods": ["GET"]});
    let r = send(Method::POST, "/connectors".into(), make("made-a", &entered)).await;
    assert_eq!(r, refused);
    let none = one(
        &e.pool,
        "select count(*)::text from api_connector where name = 'made-a'",
        &[],
    )
    .await;
    assert_eq!(none, "0");
    let r = send(Method::POST, "/connectors".into(), make("made-b", &plain)).await;
    assert_eq!(r, (201, String::new()));

    // 고치기 — 새로 가리키는 것도, 이미 가리키는 연결의 다른 칸도 안 된다. 다른 비밀로 바꾸는 것은 된다.
    let conn = one(
        &e.pool,
        "select id::text from api_connector where name = $1",
        &[CONN],
    )
    .await;
    let path = format!("/connectors/{conn}");
    let bearer = |secret: &str| json!({"authKind": "bearer", "secretId": secret});
    let r = send(Method::PATCH, path.clone(), bearer(&entered)).await;
    assert_eq!(r, refused);
    let kept = "select auth_kind from api_connector where id = $1::uuid";
    assert_eq!(one(&e.pool, kept, &[&conn]).await, "none");
    run(
        &e.pool,
        "update api_connector set auth_kind = 'bearer', secret_id = $2::uuid where id = $1::uuid",
        &[&conn, &entered],
    )
    .await;
    let moved = json!({"baseUrl": "https://other.example.com"});
    let r = send(Method::PATCH, path.clone(), moved).await;
    assert_eq!(r, refused);

    // 호출 — 값을 열지 않고 접근 기록에 거절이 남는다.
    let t = e.root().await;
    let l = e.lease(&t, &e.owner, "{}").await;
    assert_eq!(
        e.api(&l, "GET", "/v1/x").await,
        (403, "exec_entered".to_owned())
    );
    let logged = "select string_agg(result || ':' || reason, ',') from secret_access_log where secret_id = $1::uuid";
    assert_eq!(
        one(&e.pool, logged, &[&entered]).await,
        "denied:exec_entered"
    );

    let r = send(Method::PATCH, path, bearer(&plain)).await;
    assert_eq!(r, (200, String::new()));
    run(
        &e.pool,
        "update account_grant set suspended_at = null, suspend_reason = null where scope = 'connector:' || $1",
        &[&conn],
    )
    .await;
    assert_eq!(e.api(&l, "GET", "/v1/x").await, (200, String::new()));
}
