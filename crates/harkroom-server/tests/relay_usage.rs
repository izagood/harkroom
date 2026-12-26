//! 모델 중계의 사용량을 서버가 받는 길(`core::relay_usage`, migration 290)을 실제 Postgres 와 HTTP 로.
//!
//! - 소유자가 시키지 않은 턴에 키를 내주면 0 인 줄이 서고, 그 줄을 못 만들면 키도 안 나간다. 소유자 턴은 줄 없이 그대로다.
//! - 보고는 누적값이다: 다시 보내도 큰 값만 남고, 자정을 넘기면 앞날을 뺀 만큼만 오늘 줄에 선다. 내준 적 없는 줄은 받지 않는다.
//! - 하루 합은 보고가 있는 임대면 중계 값만, 없으면 러너 줄만 센다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::key_budget::{USAGE_SQL, USAGE_WITH_RELAY_SQL};
use harkroom_server::core::{agent_secret_reveal, relay_usage, secret_writes, switches};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const TOKEN: &str = "hkop_relay-usage";
const COUNTER: &str = "5b000000-0000-4000-8000-000000000001";
const AGAIN: &str = "5b000000-0000-4000-8000-000000000002";

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap().unwrap_or_default()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct Env {
    pool: PgPool,
    base: String,
    owner: String,
    other: String,
    bot: String,
    peer: String,
    op: String,
    channel: String,
    line: String,
    secret: String,
}

async fn setup() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("relay-usage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    let p = &pool;
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let owner = one(p, HUMAN, &["ru-owner"]).await;
    let other = one(p, HUMAN, &["ru-other"]).await;
    let bot = one(p, AGENT, &["ru-bot"]).await;
    let peer = one(p, AGENT, &["ru-peer"]).await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'ru', $2, now()) returning id::text",
        &[&owner, &hash_token(TOKEN)],
    )
    .await;
    for a in [&bot, &peer] {
        run(
            p,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[a, &owner],
        )
        .await;
        run(
            p,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[a, &op, &owner],
        )
        .await;
    }
    let channel = one(
        p,
        "insert into channel(name, kind) values ('ru', 'standard') returning id::text",
        &[],
    )
    .await;

    // 비밀은 진짜 길로 봉인한다.
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let writes = secret_writes::load_state(pool.clone(), pool.clone(), trust)
        .await
        .unwrap();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/secrets")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"name": "ru-key", "kind": "text", "value": "hunter2"}).to_string(),
        ))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 1))));
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: owner.clone(),
            handle: "ru-owner".into(),
            display_name: "ru-owner".into(),
            kind: "human".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        via: Some(Via::Session),
        ..Auth::default()
    });
    let made = secret_writes::create(State(Arc::new(writes)), req).await;
    assert!(made.status().is_success(), "{}", made.status());
    let secret = one(p, "select id::text from secret where name = 'ru-key'", &[]).await;
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&secret, &bot, &owner],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('ru', 'https://llm.example.com/v1', $1::uuid, 'ru-key', $2::uuid) returning id::text",
        &[&secret, &owner],
    )
    .await;
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('ru', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    run(
        p,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[&bot],
    )
    .await;
    run(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, true, 0, 1, $3::uuid)",
        &[&bot, &line, &owner],
    )
    .await;
    run(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_RELAY_OTHERS', 'all', 'on')",
        &[],
    )
    .await;
    switches::reload(p).await.unwrap();

    let app = agent_secret_reveal::routes(
        agent_secret_reveal::load_state(pool.clone())
            .await
            .unwrap()
            .with_credential(true),
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(app.router).await);
    Some(Env {
        pool,
        base,
        owner,
        other,
        bot,
        peer,
        op,
        channel,
        line,
        secret,
    })
}

impl Env {
    async fn call(&self, agent: &str, path: &str, body: Value) -> (u16, Value) {
        let bearer = format!("Bearer {TOKEN}");
        let (s, _, b) = common::send(
            &self.base,
            Method::POST,
            path,
            &[
                ("authorization", &bearer),
                ("x-harkroom-agent", agent),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    /// 시킨 사람을 정한 임대(빈 글자면 모름). 토큰은 `tok`.
    async fn lease(&self, tok: &str, who: &str) -> String {
        let root = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.channel, &self.owner],
        )
        .await;
        one(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, nullif($6, '')::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &self.bot, &self.op, &root, &self.channel, who],
        )
        .await
    }

    async fn credential(&self, lease: &str, tok: &str) -> (u16, Value) {
        self.call(
            &self.bot,
            "/agent/exec-combo/credential",
            json!({"leaseId": lease, "token": tok, "relayReady": true}),
        )
        .await
    }

    /// 보고 한 줄 — `counts` 는 요청·입력·출력.
    async fn report(&self, agent: &str, lease: &str, counts: [i64; 3]) -> Value {
        self.report_as(COUNTER, agent, lease, counts).await
    }

    async fn report_as(&self, counter: &str, agent: &str, lease: &str, counts: [i64; 3]) -> Value {
        let (s, b) = self
            .call(
                agent,
                relay_usage::PATH,
                json!({"rows": [{
                    "leaseId": lease, "secretId": self.secret, "counterId": counter, "requests": counts[0], "estimated": 0,
                    "input": counts[1], "output": counts[2], "cacheRead": 0, "cacheWrite": 0,
                }]}),
            )
            .await;
        assert_eq!(s, 200, "{b}");
        b["received"][0].clone()
    }

    /// 그 임대가 날마다 쓴 양 — `날짜 차이:요청/입력/출력`(셈 번호는 더한다).
    async fn rows(&self, lease: &str) -> String {
        one(
            &self.pool,
            "select string_agg(((now() at time zone 'Asia/Seoul')::date - day) || ':' || requests || '/' || input || '/' || output, ' ' order by day) \
               from (select day, sum(requests) requests, sum(input) input, sum(output) output \
                       from model_relay_usage where lease_id = $1::uuid group by day) t",
            &[lease],
        )
        .await
    }

    async fn used(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(&self.line)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// 러너가 알린 그 임대의 토큰 줄.
    async fn runner_line(&self, lease: &str, input: i64) {
        run(
            &self.pool,
            "insert into measure_event(kind, detail) \
             values ('turn.tokens', jsonb_build_object('credentialId', $1, 'turnLeaseId', $2, 'input', $3::int8))",
            &[&self.line, lease, &input.to_string()],
        )
        .await;
    }
}

#[tokio::test]
async fn only_turns_the_owner_did_not_ask_for_open_a_row() {
    let Some(e) = setup().await else { return };
    let mine = e.lease("t-mine", &e.owner).await;
    let theirs = e.lease("t-theirs", &e.other).await;
    let unknown = e.lease("t-unknown", "").await;

    let (s, b) = e.credential(&mine, "t-mine").await;
    assert_eq!((s, &b["kind"]), (200, &json!("key")), "{b}");
    assert!(b.get("relay").is_none());
    assert_eq!(e.rows(&mine).await, "");
    assert_eq!(e.report(&e.bot, &mine, [1, 10, 0]).await, false);

    for (l, tok, who) in [
        (&theirs, "t-theirs", json!(e.other)),
        (&unknown, "t-unknown", Value::Null),
    ] {
        let (s, b) = e.credential(l, tok).await;
        assert_eq!((s, &b["kind"]), (200, &json!("key")), "{b}");
        assert_eq!(b["relay"]["who"], who);
        assert_eq!(e.rows(l).await, "0:0/0/0");
    }

    // 줄을 못 만들면 남의 턴에는 키가 안 나가고, 소유자 턴은 그대로다.
    run(
        &e.pool,
        "alter table model_relay_usage rename to model_relay_usage_gone",
        &[],
    )
    .await;
    let l = e.lease("t-broken", &e.other).await;
    let (s, b) = e.credential(&l, "t-broken").await;
    assert_eq!(s, 500);
    assert!(b.get("kind").is_none(), "{b}");
    let l = e.lease("t-fine", &e.owner).await;
    assert_eq!(e.credential(&l, "t-fine").await.0, 200);
}

#[tokio::test]
async fn reports_are_cumulative_and_only_for_what_was_handed_out() {
    let Some(e) = setup().await else { return };
    let l = e.lease("t-1", &e.other).await;
    // 아직 내주지 않은 임대.
    assert_eq!(e.report(&e.bot, &l, [1, 10, 0]).await, false);
    assert_eq!(e.credential(&l, "t-1").await.0, 200);

    // 앞뒤가 바뀌거나 다시 와도 큰 값이다.
    for (c, want) in [
        ([2, 100, 20], "0:2/100/20"),
        ([2, 100, 20], "0:2/100/20"),
        ([1, 60, 5], "0:2/100/20"),
        ([3, 150, 30], "0:3/150/30"),
    ] {
        assert_eq!(e.report(&e.bot, &l, c).await, true);
        assert_eq!(e.rows(&l).await, want);
    }
    // 키를 다시 받아도 센 값은 남는다.
    assert_eq!(e.credential(&l, "t-1").await.0, 200);
    assert_eq!(e.rows(&l).await, "0:3/150/30");

    // 다른 에이전트 이름으로는 못 적는다.
    assert_eq!(e.report(&e.peer, &l, [9, 900, 90]).await, false);
    assert_eq!(e.rows(&l).await, "0:3/150/30");

    // 자정을 넘기면 앞날까지의 합을 뺀 만큼만 오늘 줄에 선다. 임대가 끝난 뒤의 보고도 받는다.
    run(&e.pool, "update model_relay_usage set day = day - 1", &[]).await;
    run(
        &e.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(e.report(&e.bot, &l, [5, 170, 31]).await, true);
    assert_eq!(e.rows(&l).await, "1:3/150/30 0:2/20/1");
    assert_eq!(e.report(&e.bot, &l, [5, 170, 31]).await, true);
    assert_eq!(e.rows(&l).await, "1:3/150/30 0:2/20/1");
    // 오늘 합은 오늘 줄뿐이다: 20 + 1*5.
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 25);

    // 0 부터 다시 센 값은 새 번호로 온다 — 앞 번호의 값에 더해지고, 그 번호 안에서는 큰 값만 남는다.
    for c in [[1, 4, 0], [2, 9, 0], [1, 4, 0]] {
        assert_eq!(e.report_as(AGAIN, &e.bot, &l, c).await, true);
    }
    assert_eq!(e.rows(&l).await, "1:3/150/30 0:4/29/1");
    assert_eq!(e.report(&e.bot, &l, [6, 171, 31]).await, true);
    assert_eq!(e.rows(&l).await, "1:3/150/30 0:5/30/1");
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 35);

    // 꼴이 틀리면 400, 사람·토큰 없는 요청은 이 길에 못 선다.
    let (s, _) = e.call(&e.bot, relay_usage::PATH, json!({"rows": []})).await;
    assert_eq!(s, 400);
    let (s, _, _) = common::send(
        &e.base,
        Method::POST,
        relay_usage::PATH,
        &[("content-type", "application/json")],
        "{\"rows\":[]}",
    )
    .await;
    assert_eq!(s.as_u16(), 401);
}

#[tokio::test]
async fn a_lease_is_counted_by_the_relay_or_by_the_runner_never_both() {
    let Some(e) = setup().await else { return };
    let mine = e.lease("t-mine", &e.owner).await;
    let relayed = e.lease("t-relayed", &e.other).await;
    let silent = e.lease("t-silent", &e.other).await;
    for (l, tok) in [(&relayed, "t-relayed"), (&silent, "t-silent")] {
        assert_eq!(e.credential(l, tok).await.0, 200);
    }
    e.runner_line(&mine, 1000).await;
    e.runner_line(&relayed, 7).await;
    e.runner_line(&silent, 300).await;
    // 보고가 없으면 러너 줄 그대로다. 요청이 0 인 보고는 보고로 치지 않는다.
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 1307);
    assert_eq!(e.report(&e.bot, &relayed, [0, 0, 0]).await, true);
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 1307);
    // 보고가 오면 그 임대는 중계 값만: 1000 + 300 + (40 + 12*5).
    assert_eq!(e.report(&e.bot, &relayed, [1, 40, 12]).await, true);
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 1400);
    assert_eq!(e.used(USAGE_SQL).await, 1307, "표를 못 읽는 서버의 합");
    // 어제만 보고가 있던 임대의 러너 줄도 다시 세지 않는다.
    run(&e.pool, "update model_relay_usage set day = day - 1", &[]).await;
    assert_eq!(e.used(USAGE_WITH_RELAY_SQL).await, 1300);
}
