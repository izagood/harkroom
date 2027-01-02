//! 「쓰는 차례」의 줄에서 셈한 도는 기기(`core/run_device_shadow.rs`)를 실제 스키마에서 본다: 줄 종류마다 어느 기기가 나오고,
//! 지금 문지기와 어떻게 갈리는지. 셈은 읽기뿐이다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
mod common;

use axum::http::Method;
use harkroom_server::auth::AuthPools;
use harkroom_server::core::events::Hub;
use harkroom_server::core::mcp::msg_post::answer_call;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OperatorHub, set_process_hub};
use harkroom_server::core::run_device;
use harkroom_server::core::run_device_shadow::{Verdict, pairs, verdict};
use harkroom_server::core::work_claim::{self, Held};
use harkroom_server::core::{cred_tier, exec_line_status, secret_device, wake_deliver};
use harkroom_server::{
    auth::{Account, Resolved, hash_token, resolve},
    core::relay_link::db_assign_check,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id, harness) values ($1::uuid, $2::uuid, 'claude-code')",
        &[&id, owner],
    )
    .await;
    id
}

async fn device(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5($2)) returning id::text",
        &[owner, name],
    )
    .await
}

async fn assign(pool: &PgPool, agent: &str, device: &str, by: &str) {
    run(
        pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) \
         on conflict (agent_id) do update set operator_id = excluded.operator_id",
        &[agent, device, by],
    )
    .await;
}

/// 풀 자격 — 첫 기기의 줄로 세우고 「있음」을 적는다.
async fn pool_line(pool: &PgPool, first: &str, harness: &str, name: &str) -> String {
    let id = one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('rds-' || gen_random_uuid(), 'pool', array[$2::text], $1::uuid, $2, $3) returning id::text",
        &[first, harness, name],
    )
    .await;
    present(pool, &id, first, "1").await;
    id
}

async fn present(pool: &PgPool, cred: &str, device: &str, usable: &str) {
    run(
        pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) \
         values ($1::uuid, $2::uuid, $3::text::int, 1) \
         on conflict (credential_id, operator_id) do update set usable = excluded.usable",
        &[cred, device, usable],
    )
    .await;
}

async fn put_line(pool: &PgPool, agent: &str, cred: &str, by: &str) {
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[agent, cred, by],
    )
    .await;
}

async fn added_by(pool: &PgPool, agent: &str, cred: &str, by: Option<&str>) {
    sqlx::query(
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
    )
    .bind(agent)
    .bind(cred)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
}

async fn drop_line(pool: &PgPool, agent: &str, cred: &str) {
    run(
        pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[agent, cred],
    )
    .await;
}

async fn key_line(pool: &PgPool, tag: &str, owner: &str) -> String {
    let secret = one(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[tag, owner],
    )
    .await;
    let link = one(
        pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name) \
         values ($1, 'https://llm.example.com/v1', $2::uuid, $1) returning id::text",
        &[tag, &secret],
    )
    .await;
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ($1, 'key', '{claude-code}', $2::uuid) returning id::text",
        &[tag, &link],
    )
    .await
}

/// 그 에이전트가 그 기기에서 턴을 돈 기록.
async fn ran(pool: &PgPool, agent: &str, device: &str, owner: &str, tag: &str) {
    let channel = one(
        pool,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[tag],
    )
    .await;
    let msg = one(
        pool,
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&channel, owner],
    )
    .await;
    run(
        pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values (md5($1), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, now())",
        &[tag, agent, device, &msg, &channel],
    )
    .await;
}

/// 그 에이전트의 (기기, 판정) — 준 기기 순서로.
async fn got(pool: &PgPool, agent: &str, allow: bool, devices: &[&str]) -> Vec<Option<Verdict>> {
    let rows = pairs(pool, allow, Some(agent)).await.unwrap();
    // 켰을 때의 판정은 견주는 기록의 「돈다」와 늘 같다.
    let runs: Vec<_> = rows
        .iter()
        .filter(|p| p.runs)
        .map(|p| (p.agent.clone(), p.device.clone()))
        .collect();
    let on = run_device::devices_for(pool, &[agent.to_owned()]).await;
    assert_eq!(on.unwrap(), runs);
    for d in devices {
        let want = runs.iter().any(|(_, x)| x == d);
        assert_eq!(run_device::admits(pool, agent, d).await.unwrap(), want);
    }
    devices
        .iter()
        .map(|d| rows.iter().find(|p| p.device == *d).map(verdict))
        .collect()
}

#[tokio::test]
async fn each_line_kind_names_its_devices() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rds-me").await;
    let other = human(&pool, "rds-other").await;
    let a = device(&pool, &me, "rds-a").await;
    let b = device(&pool, &me, "rds-b").await;
    let theirs = device(&pool, &other, "rds-theirs").await;
    let ag = agent(&pool, "rds-agent", &me).await;
    let all = [a.as_str(), b.as_str(), theirs.as_str()];
    use Verdict::*;

    // 한 번도 설정하지 않은 에이전트: 옛 로그인 줄과 같다 — 어디서 돌았든 배정 기기다.
    let fresh = agent(&pool, "rds-fresh", &me).await;
    assert_eq!(got(&pool, &fresh, false, &all).await, [None, None, None]);
    assign(&pool, &fresh, &a, &me).await;
    assert_eq!(
        got(&pool, &fresh, false, &all).await,
        [Some(Same), None, None]
    );
    ran(&pool, &fresh, &b, &me, "rds-ran-fresh-b").await;
    assert_eq!(
        got(&pool, &fresh, false, &all).await,
        [Some(Same), None, None]
    );

    // 설정했는데 줄이 없으면 배정 기기는 근거가 없다.
    run(
        &pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&ag],
    )
    .await;
    assign(&pool, &ag, &a, &me).await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(WouldStop), None, None]
    );

    // 풀: 있는 기기 전부. 남의 기기에 「있음」이 있어도 나오지 않는다.
    let p = pool_line(&pool, &a, "claude-code", "rds-work").await;
    put_line(&pool, &ag, &p, &me).await;
    present(&pool, &p, &b, "2").await;
    present(&pool, &p, &theirs, "2").await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(Same), Some(WouldRun), None]
    );
    // 더한 기기는 문지기가 그 표를 볼 때만 「지금 도는 기기」다.
    run(
        &pool,
        "insert into agent_operator_allow(agent_id, operator_id) values ($1::uuid, $2::uuid)",
        &[&ag, &b],
    )
    .await;
    assert_eq!(
        got(&pool, &ag, true, &all).await,
        [Some(Same), Some(Same), None]
    );
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(Same), Some(WouldRun), None]
    );
    // 로그인이 모두 풀리면 쉰다. 크기를 모르면(null) 돈다.
    present(&pool, &p, &a, "0").await;
    assert_eq!(got(&pool, &ag, false, &[&a]).await, [Some(WouldRest)]);
    run(
        &pool,
        "update credential_presence set usable = null where credential_id = $1::uuid and operator_id = $2::uuid",
        &[&p, &a],
    )
    .await;
    assert_eq!(got(&pool, &ag, false, &[&a]).await, [Some(Same)]);
    // 폐기된 기기는 어느 쪽에도 없다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    assert_eq!(got(&pool, &ag, true, &[&b]).await, [None]);
    run(
        &pool,
        "update operator set revoked_at = null where id = $1::uuid",
        &[&b],
    )
    .await;
    // 주인이 아닌 사람이 넣은 줄은 근거가 아니다.
    run(
        &pool,
        "update agent_exec_credential set added_by = $2::uuid where agent_id = $1::uuid",
        &[&ag, &other],
    )
    .await;
    assert_eq!(got(&pool, &ag, false, &[&a]).await, [Some(WouldStop)]);
    drop_line(&pool, &ag, &p).await;

    // 키: 적은 기기가 없으면 모름, 있으면 그 기기만.
    let k = key_line(&pool, "rds-key", &me).await;
    put_line(&pool, &ag, &k, &me).await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(Unknown), None, None]
    );
    run(
        &pool,
        "insert into agent_exec_credential_device(agent_id, credential_id, operator_id) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&ag, &k, &b],
    )
    .await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(WouldStop), Some(WouldRun), None]
    );
    // 적힌 기기가 폐기되면 다시 모름이다 — 다시 등록한 기기의 새 id 는 표에 없다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(Unknown), None, None]
    );
    run(
        &pool,
        "update operator set revoked_at = null where id = $1::uuid",
        &[&b],
    )
    .await;
    // 주인이 넣지 않은 키 줄(넣은 이가 빈 것도)은 까닭을 따로 센다.
    for by in [Some(other.as_str()), None] {
        added_by(&pool, &ag, &k, by).await;
        assert_eq!(
            got(&pool, &ag, false, &all).await,
            [Some(WouldStopNotOwner), None, None]
        );
    }
    drop_line(&pool, &ag, &k).await;

    // 남의 기기에 배정돼 있으면 모르는 줄이 있어도 멈춘다.
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    put_line(&pool, &ag, &local, &me).await;
    assign(&pool, &ag, &theirs, &me).await;
    ran(&pool, &ag, &theirs, &me, "rds-ran-theirs").await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [None, None, Some(WouldStopForeign)]
    );
    // 기기 없는 옛 로그인 줄: 거기서 돈 기록이 없어도 배정 기기다.
    assign(&pool, &ag, &a, &me).await;
    assert_eq!(got(&pool, &ag, false, &all).await, [Some(Same), None, None]);
    added_by(&pool, &ag, &local, None).await;
    assert_eq!(
        got(&pool, &ag, false, &[&a]).await,
        [Some(WouldStopNotOwner)]
    );
    drop_line(&pool, &ag, &local).await;

    // codex 의 `default` 는 두 기기에 있어도 돌던 배정 기기 하나다. 다른 기기에서만 돌았으면 모름이다.
    let d = pool_line(&pool, &a, "codex", "default").await;
    present(&pool, &d, &b, "1").await;
    put_line(&pool, &ag, &d, &me).await;
    assert_eq!(
        got(&pool, &ag, false, &all).await,
        [Some(Unknown), None, None]
    );
    ran(&pool, &ag, &a, &me, "rds-ran-a").await;
    assert_eq!(got(&pool, &ag, false, &all).await, [Some(Same), None, None]);

    // 끈 에이전트는 나오지 않는다.
    run(
        &pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&ag],
    )
    .await;
    assert!(pairs(&pool, true, Some(&ag)).await.unwrap().is_empty());
}

/// 인증과 중계가 그 짝을 받는가 — 둘은 늘 같아야 한다.
async fn passes(pool: &PgPool, agent: &str, device: &str, token: &str) -> bool {
    let mut h = axum::http::HeaderMap::new();
    h.insert("authorization", format!("Bearer {token}").parse().unwrap());
    h.insert("x-harkroom-agent", agent.parse().unwrap());
    let auth = match resolve(pool, &h).await.unwrap() {
        Resolved::Ok(a) => a.account.is_some_and(|a| a.id == agent),
        _ => false,
    };
    let relay = db_assign_check(pool.clone())(device.to_owned(), agent.to_owned()).await;
    assert_eq!(relay.ok(), Some(auth), "auth and relay disagree");
    auth
}

/// 꺼져 있으면 배정이 정하고, 켜면 줄만 본다 — 배정은 있어도 없어도 답을 바꾸지 않는다.
#[tokio::test]
async fn turned_on_the_lines_alone_open_auth_and_relay() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdg-me").await;
    let (a, b) = (
        device(&pool, &me, "rdg-a").await,
        device(&pool, &me, "rdg-b").await,
    );
    for (d, t) in [(&a, "hkop_rdg-a"), (&b, "hkop_rdg-b")] {
        let sql = "update operator set token_hash = $2 where id = $1::uuid";
        run(&pool, sql, &[d, &hash_token(t)]).await;
    }
    let ag = agent(&pool, "rdg-agent", &me).await;
    let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
    run(&pool, set, &[&ag]).await;
    // 배정은 a, 풀은 b 에만 있다.
    assign(&pool, &ag, &a, &me).await;
    let p = pool_line(&pool, &b, "claude-code", "rdg-work").await;
    put_line(&pool, &ag, &p, &me).await;
    let both = async || {
        (
            passes(&pool, &ag, &a, "hkop_rdg-a").await,
            passes(&pool, &ag, &b, "hkop_rdg-b").await,
        )
    };
    assert_eq!(both().await, (true, false));

    run_device::enable(pool.clone());
    assert_eq!(both().await, (false, true));
    // 풀이 a 에도 생기면 둘 다, 로그인이 풀리거나 줄을 빼면 바로 닫힌다.
    present(&pool, &p, &a, "1").await;
    assert_eq!(both().await, (true, true));
    present(&pool, &p, &b, "0").await;
    assert_eq!(both().await, (true, false));
    drop_line(&pool, &ag, &p).await;
    assert_eq!(both().await, (false, false));
}

/// 새 에이전트는 돈 기록이 없다 — 켠 뒤에도 배정된 기기가 첫 일을 잡아야 한다(못 잡으면 기록도 영영 서지 않는다).
#[tokio::test]
async fn turned_on_a_new_agent_claims_its_first_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdn-me").await;
    let (a, b) = (
        device(&pool, &me, "rdn-a").await,
        device(&pool, &me, "rdn-b").await,
    );
    // 만들 때 심는 줄(기기가 안 적힌 로그인)이 있는 에이전트와, 심기가 꺼진 서버가 만든 줄 없는 에이전트.
    let seeded = agent(&pool, "rdn-seeded", &me).await;
    let mut conn = pool.acquire().await.unwrap();
    harkroom_server::core::exec_credential::seed_created_in(&mut conn, &seeded, &me)
        .await
        .unwrap();
    drop(conn);
    let lines = "select count(*)::text from agent_exec_credential where agent_id = $1::uuid";
    assert_eq!(one(&pool, lines, &[&seeded]).await, "1");
    let bare = agent(&pool, "rdn-bare", &me).await;
    let channel = one(
        &pool,
        "insert into channel(name, kind) values ('rdn', 'standard') returning id::text",
        &[],
    )
    .await;
    for ag in [&seeded, &bare] {
        assign(&pool, ag, &a, &me).await;
        let root = one(
            &pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&channel, &me],
        )
        .await;
        run(
            &pool,
            "insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
             select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' from (select gen_random_uuid() as id) g",
            &[&channel, &root, ag, &me],
        )
        .await;
    }
    run_device::enable(pool.clone());
    let claim = async |d: &str| {
        work_claim::claim_next_with(&pool, true, d, 0, None, None)
            .await
            .unwrap()
            .unwrap()
    };
    assert!(claim(&b).await.is_none());
    assert!(claim(&a).await.is_some(), "the first of two new agents");
    assert!(claim(&a).await.is_some(), "the second of two new agents");
}

/// 기기 `old` 를 실제 등록 길(등록 코드 → claim 의 `replaces`)로 다시 등록한다. 새 기기 id. `tag` 는 `owner` 의 로그인 토큰으로 쓴다.
async fn register_again(pool: &PgPool, owner: &str, old: &str, tag: &str) -> String {
    run(
        pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(tag), owner],
    )
    .await;
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let core = OperatorCore::new(
        pool.clone(),
        write.clone(),
        Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        Hub::new(),
        OperatorHub::new(),
        OpTiming::default(),
    );
    let auth = AuthPools {
        read: pool.clone(),
        write: Some(write),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let base = format!("http://{}", common::serve(router(core, auth, cors)).await);
    let bearer = format!("Bearer {tag}");
    let post = async |path: &str, body: Value| {
        let head = [
            ("content-type", "application/json"),
            ("authorization", bearer.as_str()),
        ];
        let (s, _, b) = common::send(&base, Method::POST, path, &head, &body.to_string()).await;
        assert!(s.is_success(), "{path}: {s} {b}");
        serde_json::from_str::<Value>(&b).unwrap()
    };
    let code = post("/operators/register-codes", json!({})).await["code"].clone();
    let body = json!({ "code": code, "name": tag, "replaces": old });
    let made = post("/operators/claim", body).await;
    assert_eq!(made["replaced"]["operatorId"], old);
    made["operator"]["id"].as_str().unwrap().to_owned()
}

/// 돈 기록은 옛 기기에만 있다 — 배정을 옮기거나 기기를 다시 등록해도 에이전트는 새 기기에서 시작해야 한다.
/// 이름이 `default` 인 codex 풀만 다르다: 옮긴 기기에서는 닫혀 있고, 다시 등록한 같은 기기에서는 이어진다.
#[tokio::test]
async fn an_agent_follows_its_assignment_to_a_new_or_registered_again_device() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdm-me").await;
    let other = human(&pool, "rdm-other").await;
    let (a, b) = (
        device(&pool, &me, "rdm-a").await,
        device(&pool, &me, "rdm-b").await,
    );
    let theirs = device(&pool, &other, "rdm-theirs").await;
    // 줄을 정하지 않은 에이전트 · 기기가 안 적힌 로그인 줄 · codex `default` 풀.
    let bare = agent(&pool, "rdm-bare", &me).await;
    let login = agent(&pool, "rdm-login", &me).await;
    let codex = agent(&pool, "rdm-codex", &me).await;
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    let d = pool_line(&pool, &a, "codex", "default").await;
    present(&pool, &d, &b, "1").await;
    present(&pool, &d, &theirs, "1").await;
    for (ag, line) in [(&login, &local), (&codex, &d)] {
        let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
        run(&pool, set, &[ag]).await;
        put_line(&pool, ag, line, &me).await;
    }
    let agents = [&bare, &login, &codex];
    let runs = async |d: &str| {
        let mut out = vec![];
        for ag in agents {
            // 견주는 기록과 켰을 때의 판정이 같은 답을 내는지도 `got` 이 본다.
            got(&pool, ag, false, &[d]).await;
            out.push(run_device::admits(&pool, ag, d).await.unwrap());
        }
        (out[0], out[1], out[2])
    };
    for (i, ag) in agents.into_iter().enumerate() {
        assign(&pool, ag, &a, &me).await;
        ran(&pool, ag, &a, &me, &format!("rdm-ran-{i}")).await;
    }
    assert_eq!(runs(&a).await, (true, true, true));
    assert_eq!(runs(&b).await, (false, false, false));

    // 배정을 다른 내 기기로 옮긴다.
    for ag in agents {
        assign(&pool, ag, &b, &me).await;
    }
    assert_eq!(runs(&a).await, (false, false, false));
    assert_eq!(runs(&b).await, (true, true, false), "moved");
    // 남의 기기로 옮기면 어느 것도 서지 않는다.
    for ag in agents {
        assign(&pool, ag, &theirs, &me).await;
    }
    assert_eq!(runs(&theirs).await, (false, false, false));

    // 돌던 기기를 두 번 잇달아 다시 등록한다 — 사이에 돈 기록은 없다.
    for ag in agents {
        assign(&pool, ag, &a, &me).await;
    }
    let a2 = register_again(&pool, &me, &a, "rdm-again-1").await;
    let a3 = register_again(&pool, &me, &a2, "rdm-again-2").await;
    // 다시 등록한 기기가 그 풀을 알리기 전에는 근거가 없다.
    assert_eq!(runs(&a3).await, (true, true, false));
    present(&pool, &d, &a3, "1").await;
    assert_eq!(runs(&a3).await, (true, true, true), "registered again");
    assert_eq!(runs(&a2).await, (false, false, false));
    assert_eq!(runs(&a).await, (false, false, false));

    // 돈 적 없는 기기를 다시 등록해도 `default` 풀은 열리지 않는다.
    for ag in agents {
        assign(&pool, ag, &b, &me).await;
    }
    let b2 = register_again(&pool, &me, &b, "rdm-again-3").await;
    present(&pool, &d, &b2, "1").await;
    assert_eq!(runs(&b2).await, (true, true, false));
}

/// 그 기기에 갈 깨움이 있나.
async fn wakes(pool: &PgPool, device: &str, agent: &str) -> usize {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(run_device::PENDING_SQL)
        .bind([device])
        .fetch_all(pool)
        .await
        .unwrap();
    rows.iter()
        .filter(|r| r.1 == agent && r.7 == device)
        .count()
}

/// 켜면 일 잡기·갱신·깨움도 줄만 본다: 배정 기기에 풀이 없으면 그 기기는 못 잡고, 풀이 있는 기기가 잡는다.
#[tokio::test]
async fn turned_on_claims_and_wakes_follow_the_lines() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdc-me").await;
    let (a, b) = (
        device(&pool, &me, "rdc-a").await,
        device(&pool, &me, "rdc-b").await,
    );
    let ag = agent(&pool, "rdc-agent", &me).await;
    let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
    run(&pool, set, &[&ag]).await;
    // 배정·허용은 a, 풀은 b 에만 있다.
    assign(&pool, &ag, &a, &me).await;
    let allow =
        "insert into agent_operator_allow(agent_id, operator_id) values ($1::uuid, $2::uuid)";
    run(&pool, allow, &[&ag, &a]).await;
    let p = pool_line(&pool, &b, "claude-code", "rdc-work").await;
    put_line(&pool, &ag, &p, &me).await;
    let channel = one(
        &pool,
        "insert into channel(name, kind) values ('rdc', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&channel, &me],
    )
    .await;
    run(
        &pool,
        "insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' from (select gen_random_uuid() as id) g",
        &[&channel, &root, &ag, &me],
    )
    .await;
    let wake = one(
        &pool,
        "insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason) \
         values ('human_post', $1::uuid, $2::uuid, $3::uuid, $2::uuid, 'mention') returning id::text",
        &[&ag, &root, &channel],
    )
    .await;
    let claim = async |d: &str| {
        work_claim::claim_next_with(&pool, true, d, 0, None, None)
            .await
            .unwrap()
            .unwrap()
    };
    let renew = async |d: &str, h: &Held| {
        let held = std::slice::from_ref(h);
        let got = work_claim::renew_with(&pool, true, d, None, held).await;
        got.unwrap().unwrap().len()
    };
    let hold = |c: &work_claim::Claimed| Held {
        work_id: c.work_id.clone(),
        attempts: c.attempts,
    };

    // 꺼져 있으면 배정 기기만 잡는다.
    assert!(claim(&b).await.is_none());
    let first = hold(&claim(&a).await.expect("the assigned device claims"));
    assert_eq!(renew(&a, &first).await, 1);

    run_device::enable(pool.clone());
    // a 는 쥔 임대를 더 밀지 못하고, 놓은 뒤에도 다시 잡지 못한다.
    assert_eq!(renew(&a, &first).await, 0);
    let done = work_claim::ReleaseReason::Released;
    let freed = work_claim::release_with(&pool, true, &a, &first, done).await;
    assert!(freed.unwrap().unwrap());
    assert!(claim(&a).await.is_none());
    let second = hold(&claim(&b).await.expect("the device with the pool claims"));
    assert_eq!(renew(&b, &second).await, 1);

    assert_eq!(wakes(&pool, &a, &ag).await, 0);
    assert_eq!(wakes(&pool, &b, &ag).await, 1);
    assert_eq!(wake_deliver::ack(&pool, &a, &wake).await.unwrap(), 0);
    assert_eq!(wake_deliver::ack(&pool, &b, &wake).await.unwrap(), 1);

    // 양보·반납 알림·단계 고르기도 같은 바꿈을 쓴다 — 실제 스키마에서 도는 문장인지 본다.
    let others = async |not: &str| -> Vec<String> {
        sqlx::query_scalar(work_claim::multi_sql(work_claim::OTHER_DEVICES_SQL))
            .bind(&ag)
            .bind(not)
            .bind(120)
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let seen = "update operator set last_seen_at = now() where id = any(array[$1, $2]::uuid[])";
    run(&pool, seen, &[&a, &b]).await;
    assert_eq!(others(&a).await, std::slice::from_ref(&b));
    assert!(others(&b).await.is_empty());
    let nudged: Vec<(String, String)> = sqlx::query_as(work_claim::nudge_targets_sql(true))
        .bind(&ag)
        .bind([&b])
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(nudged.is_empty());
    let mut conn = pool.acquire().await.unwrap();
    let tier = cred_tier::load_with(&mut conn, &ag, &root, &b, &channel, true).await;
    assert_eq!(tier.unwrap().map(|r| r.len()), Some(1));

    // 줄을 빼면 갱신도 끊긴다.
    drop_line(&pool, &ag, &p).await;
    assert_eq!(renew(&b, &second).await, 0);
}

/// 켜면 배정 기기가 꺼져 있어도 풀이 있는 기기로 부를 수 있다: 부름이 의무를 세우고 깨움이 그 기기에만 간다.
#[tokio::test]
async fn turned_on_a_call_reaches_the_device_with_the_pool() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdw-me").await;
    let (a, b) = (
        device(&pool, &me, "rdw-a").await,
        device(&pool, &me, "rdw-b").await,
    );
    let (lead, ag) = (
        agent(&pool, "rdw-lead", &me).await,
        agent(&pool, "rdw-agent", &me).await,
    );
    let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
    run(&pool, set, &[&ag]).await;
    // 배정은 a, 풀은 b 에만 있다.
    assign(&pool, &ag, &a, &me).await;
    let p = pool_line(&pool, &b, "claude-code", "rdw-work").await;
    put_line(&pool, &ag, &p, &me).await;
    let channel = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('rdw', 'standard', 'public', $1::uuid) returning id::text",
        &[&me],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&channel, &me],
    )
    .await;
    // 읽기 연결이 하나뿐이다 — 부르는 길이 연결을 쥔 채 기기를 읽으면 시한까지 기다리다 「닿지 않음」이 된다.
    let narrow = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect(&url)
        .await
        .unwrap();
    let st = PostState {
        read: narrow.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let who = Account {
        id: lead.clone(),
        handle: "rdw-lead".into(),
        display_name: "rdw-lead".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let call = async || {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": "해 줘",
            "to": ["rdw-agent"], "expect": "report" });
        answer_call(&st, &who, &args, None, None, false, true)
            .await
            .expect("answered")
    };
    let open = async || {
        one(
            &pool,
            "select count(*)::text from team_delegation_item where delegate_account_id = $1::uuid",
            &[&ag],
        )
        .await
    };

    // a 는 꺼져 있고, b 는 붙어서 러너를 반납한 풀 에이전트로 알렸다. 에이전트의 접속 줄은 없다.
    let hub = OperatorHub::new();
    set_process_hub(hub.clone());
    let hello = |agents: Value| {
        json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
            "wakeFrames": true, "poolAgents": agents })
        .to_string()
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let on_b = hub.add_operator(&b, tx);
    hub.on_operator_message(&on_b, &hello(json!([ag])));

    // 꺼져 있으면 전과 같다 — 배정 기기만 보고, 글도 의무도 없다.
    let got = call().await;
    assert!(got.contains("not connected"), "{got}");
    assert_eq!(open().await, "0");

    run_device::enable(narrow);
    let got = call().await;
    assert!(!got.contains("not connected"), "{got}");
    assert_eq!(open().await, "1");
    while rx.try_recv().is_ok() {}
    let mut sent = wake_deliver::Sent::default();
    let now = std::time::Instant::now();
    let n = wake_deliver::deliver(&pool, &hub, &mut sent, now, wake_deliver::Sweep::Full).await;
    assert_eq!(n.unwrap(), 1);
    assert!(rx.try_recv().is_ok(), "b 가 깨움을 받는다");

    // b 가 이 에이전트를 알리지 않으면 깨울 수 없다.
    hub.on_operator_message(&on_b, &hello(json!([])));
    assert!(call().await.contains("not connected"));
    // 풀이 없는 배정 기기는 붙어서 알려도 부를 근거가 아니다.
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let on_a = hub.add_operator(&a, tx);
    hub.on_operator_message(&on_a, &hello(json!([ag])));
    assert!(call().await.contains("not connected"));
    // 줄을 빼면 풀이 있던 기기로도 부를 수 없다.
    hub.on_operator_message(&on_b, &hello(json!([ag])));
    assert!(!call().await.contains("not connected"));
    drop_line(&pool, &ag, &p).await;
    assert!(call().await.contains("not connected"));
}

/// 켜면 허용 줄은 도는 기기를 정하지 않는다: 줄이 그 기기에 있으면 빼기는 그 줄을 말하고 아무것도 바꾸지 않는다. 뺄 때도 다른 기기에서
/// 쓰는 풀 줄은 남는다.
#[tokio::test]
async fn turned_on_a_device_held_by_a_line_is_not_removed() {
    use harkroom_server::core::device_allow::{Refusal, Removed, remove_by};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdr-me").await;
    let (a, b, c) = (
        device(&pool, &me, "rdr-a").await,
        device(&pool, &me, "rdr-b").await,
        device(&pool, &me, "rdr-c").await,
    );
    let ag = agent(&pool, "rdr-ag", &me).await;
    assign(&pool, &ag, &a, &me).await;
    let allow = "insert into agent_operator_allow(agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid) \
                 on conflict do nothing";
    let rows = "select count(*)::text from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid";
    let lines = "select count(*)::text from agent_exec_credential where agent_id = $1::uuid";
    let held = |ids: &[&String]| {
        let mut ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        ids.sort();
        Ok(Removed::HeldBy(ids))
    };
    let gone = || Ok(Removed::Done(vec![]));

    // 풀이 배정 기기에도 있고, 키 줄이 그 기기를 골랐다.
    let p = pool_line(&pool, &a, "claude", "rdr-pool").await;
    present(&pool, &p, &b, "1").await;
    put_line(&pool, &ag, &p, &me).await;
    let k = key_line(&pool, "rdr-key", &me).await;
    put_line(&pool, &ag, &k, &me).await;
    let pick = "insert into agent_exec_credential_device(agent_id, credential_id, operator_id) values ($1::uuid, $2::uuid, $3::uuid)";
    run(&pool, pick, &[&ag, &k, &b]).await;
    run(&pool, allow, &[&ag, &b, &me]).await;

    // 꺼진 서버의 빼기는 전과 같다 — 줄은 그대로라, 줄에서 셈하면 그 기기에서 계속 돈다.
    let off = remove_by(&pool, &ag, &b, true, false, None).await.unwrap();
    assert_eq!(off, gone());
    assert!(run_device::admits(&pool, &ag, &b).await.unwrap());

    // 켠 서버는 빼지 않고 두 줄을 말한다. 허용 줄이 없던 기기여도 같다.
    let on = async |dev: &str| remove_by(&pool, &ag, dev, true, true, None).await.unwrap();
    assert_eq!(on(&b).await, held(&[&p, &k]));
    run(&pool, allow, &[&ag, &b, &me]).await;
    assert_eq!(on(&b).await, held(&[&p, &k]));
    assert_eq!(one(&pool, rows, &[&ag, &b]).await, "1");
    // 배정된 기기는 전과 같은 까닭으로 거절한다.
    assert_eq!(on(&a).await, Err(Refusal::AssignedOperator));

    // 로그인이 풀린 풀도 아직 그 기기의 줄이다. 줄을 모두 빼면 빠지고, 더는 돌지 않는다.
    run(
        &pool,
        "delete from agent_exec_credential_device where agent_id = $1::uuid",
        &[&ag],
    )
    .await;
    present(&pool, &p, &b, "0").await;
    assert_eq!(on(&b).await, held(&[&p]));
    drop_line(&pool, &ag, &p).await;
    assert_eq!(on(&b).await, gone());
    assert_eq!(one(&pool, rows, &[&ag, &b]).await, "0");
    assert!(!run_device::admits(&pool, &ag, &b).await.unwrap());

    // 로그인 줄도 그 기기를 붙든다.
    let login = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('rdr-login', 'local', '{claude-code}', $1::uuid, $2::uuid) returning id::text",
        &[&b, &me],
    )
    .await;
    put_line(&pool, &ag, &login, &me).await;
    run(&pool, allow, &[&ag, &b, &me]).await;
    assert_eq!(on(&b).await, held(&[&login]));
    drop_line(&pool, &ag, &login).await;

    // 꺼 둔 에이전트도 줄이 있으면 빼지 않는다 — 다시 켜면 그 기기에서 돈다.
    let sleep = "update account set disabled_at = now() where id = $1::uuid";
    let wake = "update account set disabled_at = null where id = $1::uuid";
    put_line(&pool, &ag, &login, &me).await;
    run(&pool, sleep, &[&ag]).await;
    assert!(!run_device::admits(&pool, &ag, &b).await.unwrap());
    assert_eq!(on(&b).await, held(&[&login]));
    run(&pool, wake, &[&ag]).await;
    assert!(run_device::admits(&pool, &ag, &b).await.unwrap());
    drop_line(&pool, &ag, &login).await;

    // 허용 줄 없이 줄만으로 돌던 기기도, 줄을 뺀 뒤 빼면 그 기기의 비밀 허락이 멈춘다. 배정된 기기의 허락과 거절된 빼기는 그대로다.
    harkroom_server::core::device_allow::enable_suspend();
    let give = async |name: &str, dev: &str| {
        let s = one(
            &pool,
            "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
            &[name, &me],
        )
        .await;
        one(
            &pool,
            "insert into secret_grant(secret_id, agent_id, operator_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid) returning id::text",
            &[&s, &ag, dev, &me],
        )
        .await
    };
    let why = "select coalesce(suspend_reason, 'live') from secret_grant where id = $1::uuid";
    let (on_b, on_a) = (give("rdr-s-b", &b).await, give("rdr-s-a", &a).await);
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid",
        &[&ag],
    )
    .await;
    put_line(&pool, &ag, &login, &me).await;
    assert_eq!(on(&b).await, held(&[&login]));
    assert_eq!(one(&pool, why, &[&on_b]).await, "live");
    drop_line(&pool, &ag, &login).await;
    let off = remove_by(&pool, &ag, &b, true, false, None).await.unwrap();
    assert_eq!(off, gone());
    assert_eq!(one(&pool, why, &[&on_b]).await, "live");
    assert_eq!(on(&b).await, gone());
    assert_eq!(one(&pool, why, &[&on_b]).await, "allow_removed");
    assert_eq!(on(&a).await, Err(Refusal::AssignedOperator));
    assert_eq!(one(&pool, why, &[&on_a]).await, "live");

    // 주인이 다른 기기는 줄이 세우지 않는다 — 빠지고, 허용 표에 없는 내 기기에서 도는 풀 줄은 남는다.
    let other = human(&pool, "rdr-other").await;
    let far = device(&pool, &other, "rdr-far").await;
    let q = pool_line(&pool, &c, "claude", "rdr-only-c").await;
    present(&pool, &q, &far, "1").await;
    put_line(&pool, &ag, &q, &me).await;
    run(&pool, allow, &[&ag, &far, &me]).await;
    let before = one(&pool, lines, &[&ag]).await;
    assert_eq!(on(&far).await, gone());
    assert_eq!(one(&pool, rows, &[&ag, &far]).await, "0");
    assert_eq!(one(&pool, lines, &[&ag]).await, before);
    assert!(run_device::admits(&pool, &ag, &c).await.unwrap());
}

/// 켜면 비밀도 도는 기기에서만 열린다: 배정 기기라는 것만으로는 열리지 않고, 기기를 안 고른 부여는 비밀 주인의 기기에서만 열린다.
#[tokio::test]
async fn turned_on_secrets_follow_the_lines() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rds-me").await;
    let other = human(&pool, "rds-other").await;
    let (a, b, d) = (
        device(&pool, &me, "rds-a").await,
        device(&pool, &me, "rds-b").await,
        device(&pool, &me, "rds-d").await,
    );
    let ag = agent(&pool, "rds-agent", &me).await;
    let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
    run(&pool, set, &[&ag]).await;
    // 배정은 a, 풀은 b 에만 있다. d 는 허용 줄만 있다.
    assign(&pool, &ag, &a, &me).await;
    let allow =
        "insert into agent_operator_allow(agent_id, operator_id) values ($1::uuid, $2::uuid)";
    run(&pool, allow, &[&ag, &d]).await;
    let p = pool_line(&pool, &b, "claude-code", "rds-work").await;
    put_line(&pool, &ag, &p, &me).await;
    let new_secret = "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text";
    let mine = one(&pool, new_secret, &["rds-mine", &me]).await;
    let theirs = one(&pool, new_secret, &["rds-theirs", &other]).await;
    // (기기에 묶은 부여, 안 묶은 부여)가 열리나.
    let opens = async |secret: &str, on: &str| {
        let d = secret_device::read(&pool, &ag, on, secret).await.unwrap();
        (
            secret_device::allows(true, false, d),
            secret_device::allows(false, true, d),
        )
    };
    let give = async |secret: &str, on: &str| -> Option<String> {
        sqlx::query_scalar(secret_device::GIVE_ON_DEVICE_LINES_SQL)
            .bind(secret)
            .bind(&ag)
            .bind(None::<String>)
            .bind(on)
            .bind(&me)
            .fetch_optional(&pool)
            .await
            .unwrap()
    };
    assert_eq!(opens(&mine, &a).await, (true, true));
    assert_eq!(opens(&mine, &b).await, (false, false));
    assert_eq!(opens(&mine, &d).await, (true, true));

    run_device::enable(pool.clone());
    assert_eq!(opens(&mine, &a).await, (false, false));
    assert_eq!(opens(&mine, &b).await, (true, true));
    assert_eq!(opens(&mine, &d).await, (false, false));
    assert_eq!(opens(&theirs, &b).await, (true, false));
    let ghost = "00000000-0000-4000-8000-000000000002";
    assert_eq!(opens(&mine, ghost).await, (false, false));
    // 화면의 판정도 같은 기기를 말한다.
    let m = exec_line_status::material(&pool, &ag, &me, false)
        .await
        .unwrap()
        .unwrap();
    let mut runs: Vec<_> = m.devices.iter().map(|x| (x.id.clone(), x.runs)).collect();
    runs.sort();
    let mut want = vec![
        (a.clone(), Some(false)),
        (b.clone(), Some(true)),
        (d.clone(), Some(false)),
    ];
    want.sort();
    assert_eq!(runs, want);

    // 기기를 골라 주기는 도는 기기에만 된다.
    assert_eq!(give(&mine, &a).await, None);
    assert_eq!(give(&mine, &d).await, None);
    let on_b = give(&mine, &b).await.expect("the device with the pool");
    let on_d = one(
        &pool,
        "insert into secret_grant(secret_id, agent_id, operator_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid) returning id::text",
        &[&theirs, &ag, &d, &me],
    )
    .await;

    // 로그인이 풀리면 바로 닫힌다. 배정이 바뀌어도 줄에 근거가 있는 기기의 부여는 서지 않고, 근거가 없는 기기의 것만 선다.
    present(&pool, &p, &b, "0").await;
    assert_eq!(opens(&mine, &b).await, (false, false));
    let mut tx = pool.begin().await.unwrap();
    secret_device::suspend_on_move(&mut tx, &ag, &a)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let stopped = "select coalesce(suspend_reason, 'live') from secret_grant where id = $1::uuid";
    assert_eq!(one(&pool, stopped, &[&on_b]).await, "live");
    assert_eq!(one(&pool, stopped, &[&on_d]).await, "assignment_changed");
    present(&pool, &p, &b, "1").await;
    assert_eq!(opens(&mine, &b).await, (true, true));
}

/// 켠 상태의 정의 보내기 차례 안 읽기도 5초에 끊긴다 — 멈춘 표가 다음 보내기를 붙잡지 않고, 「없음」이 아니라 오류로 끝난다.
#[tokio::test]
async fn turned_on_reads_in_a_turn_have_a_deadline() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "rdt-me").await;
    let a = device(&pool, &me, "rdt-a").await;
    run_device::enable(pool.clone());
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("lock table credential_presence in access exclusive mode")
        .execute(&mut *hold)
        .await
        .unwrap();
    let from = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(9);
    let got = tokio::time::timeout(limit, run_device::agents_now(&a)).await;
    assert!(got.expect("the read gave up on its own").is_err());
    assert!(from.elapsed() >= std::time::Duration::from_secs(4));
    hold.rollback().await.unwrap();
    assert_eq!(run_device::agents_now(&a).await.unwrap(), Some(vec![]));
}

/// 켜면 새로 돌 수 있게 된 기기를 책임자에게 알린다: 풀·키·로그인 줄 모두, 뺐다 다시 들어온 기기도. 그 기기에서 열리는 비밀 이름을 함께 적는다.
#[tokio::test]
async fn the_owner_hears_about_each_new_device_and_what_opens_there() {
    use harkroom_server::core::decide_owner_notice::OWNER_NOTICE_PRIVILEGES;
    use harkroom_server::core::msg_post::PostState;
    use harkroom_server::core::run_device_notice::{NOTICE_PRIVILEGES, SEED_SQL, check, sweep};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    for need in [OWNER_NOTICE_PRIVILEGES, NOTICE_PRIVILEGES] {
        let missing = harkroom_server::write::missing_in(&pool, need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    let me = human(&pool, "rdn-me").await;
    let other = human(&pool, "rdn-other").await;
    let (a, b, d, e) = (
        device(&pool, &me, "rdn-a").await,
        device(&pool, &me, "rdn-b").await,
        device(&pool, &me, "rdn-d").await,
        device(&pool, &me, "rdn-e").await,
    );
    let ag = agent(&pool, "rdn-agent", &me).await;
    let set = "insert into agent_exec_credential_set(agent_id) values ($1::uuid)";
    run(&pool, set, &[&ag]).await;
    let p = pool_line(&pool, &a, "claude-code", "rdn-work").await;
    put_line(&pool, &ag, &p, &me).await;
    let new_secret = "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text";
    let grant = "insert into secret_grant(secret_id, agent_id, operator_id, granted_by, suspended_at) \
         values ($1::uuid, $2::uuid, nullif($3, '')::uuid, $4::uuid, case when $5 = 'stopped' then now() end)";
    for (name, owner, on, state) in [
        ("rdn-any", &me, "", "live"),
        ("rdn-b-only", &me, b.as_str(), "live"),
        ("rdn-a-only", &me, a.as_str(), "live"),
        ("rdn-stopped", &me, b.as_str(), "stopped"),
        // 남이 준 것: 기기를 고른 것은 수로만 세고, 안 고른 것은 내 기기에서 열리지 않는다.
        ("rdn-theirs-b", &other, b.as_str(), "live"),
        ("rdn-theirs-any", &other, "", "live"),
    ] {
        let s = one(&pool, new_secret, &[name, owner]).await;
        run(&pool, grant, &[&s, &ag, on, owner, state]).await;
    }
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    // 책임자와의 DM 에 선 알림 (기기 id, 본문) — 오래된 것부터.
    let heard = async || -> Vec<(String, String)> {
        sqlx::query_as(
            "select m.meta->'runDevice'->>'operatorId', m.body from message m join channel c on c.id = m.channel_id \
              where c.kind = 'dm' and m.kind = 'system' and m.author_id = $1::uuid and m.meta ? 'runDevice' \
                and exists (select 1 from channel_member x where x.channel_id = c.id and x.account_id = $2::uuid) \
              order by m.seq",
        )
        .bind(&ag)
        .bind(&me)
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    // 처음 적을 때 꺼져 있던 에이전트.
    let resting = agent(&pool, "rdn-resting", &me).await;
    run(&pool, set, &[&resting]).await;
    put_line(&pool, &resting, &p, &me).await;
    let switch = async |who: &str, off: &str| {
        let sql = format!("update account set disabled_at = {off} where id = $1::uuid");
        run(&pool, &sql, &[who]).await;
    };
    switch(&resting, "now()").await;

    // 켤 때 있던 기기는 알리지 않는다.
    sqlx::query(SEED_SQL).execute(&pool).await.unwrap();
    check(&st, &ag).await.unwrap();
    assert!(heard().await.is_empty());

    // 풀이 다른 기기에도 생겼다 — 한 번만 알리고, 거기서 열리는 것만 적는다. 한꺼번에 봐도 한 줄이다.
    present(&pool, &p, &b, "1").await;
    let (r1, r2) = tokio::join!(check(&st, &ag), sweep(&st));
    r1.unwrap();
    r2.unwrap();
    let got = heard().await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, b);
    assert!(
        got[0].1.contains("rdn-b")
            && got[0]
                .1
                .contains("rdn-any, rdn-b-only, 다른 사람이 허락한 것 1개")
    );
    assert!(got[0].1.contains("돌게 만든 연결: 구독 "), "{}", got[0].1);
    for no in ["rdn-a-only", "rdn-stopped", "rdn-theirs"] {
        assert!(!got[0].1.contains(no), "{no}");
    }

    // 로그인이 풀렸다 돌아온 것은 새 기기가 아니다.
    for usable in ["0", "1"] {
        present(&pool, &p, &b, usable).await;
        check(&st, &ag).await.unwrap();
    }
    assert_eq!(heard().await.len(), 1);

    // 풀이 빠졌다가 다시 들어오면 또 알린다. 빠진 것은 정기 확인도 줍는다.
    let gone =
        "delete from credential_presence where credential_id = $1::uuid and operator_id = $2::uuid";
    run(&pool, gone, &[&p, &b]).await;
    sweep(&st).await.unwrap();
    assert_eq!(heard().await.len(), 1);
    present(&pool, &p, &b, "1").await;
    sweep(&st).await.unwrap();
    let got = heard().await;
    assert_eq!(got.len(), 2);
    assert_eq!(got[1], got[0]);

    // 키 줄과 기기 로그인 줄로 새로 도는 기기도 같다.
    let key = key_line(&pool, "rdn", &me).await;
    put_line(&pool, &ag, &key, &me).await;
    let key_device = "insert into agent_exec_credential_device(agent_id, credential_id, operator_id) values ($1::uuid, $2::uuid, $3::uuid)";
    run(&pool, key_device, &[&ag, &key, &d]).await;
    check(&st, &ag).await.unwrap();
    let login = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id) \
         values ('rdn-login', 'local', array['claude-code'], $1::uuid) returning id::text",
        &[&e],
    )
    .await;
    put_line(&pool, &ag, &login, &me).await;
    check(&st, &ag).await.unwrap();
    let on: Vec<String> = heard().await.into_iter().map(|x| x.0).collect();
    assert_eq!(on, [&b, &b, &d, &e].map(String::clone));
    // 기기마다 거기서 돌게 만든 연결만 적는다.
    let through = "select string_agg(c->>'kind', ',') from message m, jsonb_array_elements(m.meta->'runDevice'->'connections') c \
          where m.author_id = $1::uuid and m.meta->'runDevice'->>'operatorId' = $2";
    for (device, kinds) in [(&b, "pool,pool"), (&d, "key"), (&e, "local")] {
        assert_eq!(one(&pool, through, &[&ag, device]).await, kinds);
    }

    // 꺼 둔 사이에는 적은 것을 지우지 않는다 — 다시 켜도 있던 기기는 새것이 아니다.
    for off in ["now()", "null"] {
        switch(&ag, off).await;
        check(&st, &ag).await.unwrap();
    }
    assert_eq!(heard().await.len(), 4);

    // 처음 적을 때 꺼져 있던 에이전트는 켜면 돌 수 있는 기기를 모두 알린다. 서버가 다시 떠도 그대로다.
    let told = "select coalesce(string_agg(meta->'runDevice'->>'operatorId', ',' order by meta->'runDevice'->>'operatorId'), '') \
                  from message where author_id = $1::uuid and meta ? 'runDevice'";
    sqlx::query(SEED_SQL).execute(&pool).await.unwrap();
    check(&st, &resting).await.unwrap();
    assert_eq!(one(&pool, told, &[&resting]).await, "");
    switch(&resting, "null").await;
    sweep(&st).await.unwrap();
    let mut both = [a.clone(), b.clone()];
    both.sort();
    assert_eq!(one(&pool, told, &[&resting]).await, both.join(","));

    // 새로 만든 에이전트의 처음 기기는 알리지 않는다.
    let fresh = agent(&pool, "rdn-fresh", &me).await;
    run(&pool, set, &[&fresh]).await;
    put_line(&pool, &fresh, &p, &me).await;
    check(&st, &fresh).await.unwrap();
    let n = "select count(*)::text from message where author_id = $1::uuid";
    assert_eq!(one(&pool, n, &[&fresh]).await, "0");
}

/// 일이 섞이기 시작한 기기는 주인에게 한 번만 알린다 — 멱등 열쇠가 지워진 뒤에도, 기기를 다시 등록해도.
#[tokio::test]
async fn the_owner_hears_once_about_a_mixed_device() {
    use harkroom_server::core::decide_owner_notice::OWNER_NOTICE_PRIVILEGES;
    use harkroom_server::core::mixed_device_notice::{I18N_KEY, NOTICE_PRIVILEGES, check};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    for need in [OWNER_NOTICE_PRIVILEGES, NOTICE_PRIVILEGES] {
        let missing = harkroom_server::write::missing_in(&pool, need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    let me = human(&pool, "mdn-me").await;
    let other = human(&pool, "mdn-other").await;
    let box_ = device(&pool, &me, "mdn-box").await;
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    // (받는 사람, 글쓴이, 본문, 번역 열쇠)
    let told = async || -> Vec<(String, String, String, String)> {
        sqlx::query_as(
            "select x.account_id::text, m.author_id::text, m.body, m.meta->'i18n'->>'key' \
               from message m join channel c on c.id = m.channel_id and c.kind = 'dm' \
               join channel_member x on x.channel_id = c.id and x.account_id <> m.author_id \
              where m.kind = 'system' and m.meta ? 'operatorMixed' order by m.seq",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    // 주인의 켜진 에이전트가 없으면 미룬다 — 남의 에이전트나 꺼진 에이전트로 말하지 않는다.
    let theirs = agent(&pool, "mdn-theirs", &other).await;
    assign(&pool, &theirs, &box_, &me).await;
    let off = agent(&pool, "mdn-off", &me).await;
    assign(&pool, &off, &box_, &me).await;
    let disable = "update account set disabled_at = now() where id = $1::uuid";
    run(&pool, disable, &[&off]).await;
    assert!(!check(&st, &box_).await.unwrap());
    assert!(told().await.is_empty());

    // 생기면 알린다. 한꺼번에 봐도 한 줄이다.
    let mine = agent(&pool, "mdn-mine", &me).await;
    assign(&pool, &mine, &box_, &me).await;
    let (r1, r2) = tokio::join!(check(&st, &box_), check(&st, &box_));
    assert!(r1.unwrap() && r2.unwrap());
    let got = told().await;
    assert_eq!(got.len(), 1);
    assert_eq!((&got[0].0, &got[0].1), (&me, &mine));
    assert!(got[0].2.contains("mdn-box"));
    assert_eq!(got[0].3, I18N_KEY);

    // 멱등 열쇠가 보존 기간이 지나 지워져도, 같은 기기를 다시 등록해도 또 알리지 않는다.
    run(&pool, "delete from idempotency_key", &[]).await;
    assert!(check(&st, &box_).await.unwrap());
    let again = device(&pool, &me, "mdn-again").await;
    let first = "update operator set first_operator_id = $2::uuid where id = $1::uuid";
    run(&pool, first, &[&again, &box_]).await;
    assign(&pool, &mine, &again, &me).await;
    assert!(check(&st, &again).await.unwrap());
    assert_eq!(told().await.len(), 1);

    // 다른 기기는 따로 한 번. 폐기된 기기는 알리지 않는다.
    let (next, gone) = (
        device(&pool, &me, "mdn-next").await,
        device(&pool, &me, "mdn-gone").await,
    );
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&gone],
    )
    .await;
    assign(&pool, &mine, &gone, &me).await;
    assert!(check(&st, &gone).await.unwrap());
    assign(&pool, &mine, &next, &me).await;
    assert!(check(&st, &next).await.unwrap());
    let got = told().await;
    assert_eq!(got.len(), 2);
    assert!(got[1].2.contains("mdn-next"));
}

/// 박동이 잇달아 와도 확인은 하나만 돈다. 미룬 기기는 간격을 두고 다시 본다.
#[tokio::test]
async fn beats_do_not_pile_up_checks_of_a_mixed_device() {
    use harkroom_server::core::mixed_device_notice::{check, enable, heard};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = human(&pool, "mdq-me").await;
    let (a, b) = (
        device(&pool, &me, "mdq-a").await,
        device(&pool, &me, "mdq-b").await,
    );
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    // 처음 한 번에만 생기는 것(연결 등)을 먼저 만들어 둔다.
    assert!(!check(&st, &a).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    enable(st);
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let before = tasks();
    for _ in 0..500 {
        heard(&a);
        heard(&b);
    }
    assert_eq!(tasks(), before + 1);
    let idle = async || {
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            if tasks() == before {
                return;
            }
        }
        panic!("확인이 끝나지 않는다: {before} -> {}", tasks());
    };
    idle().await;
    // 방금 본 기기는 간격이 지나야 다시 보고, 그 사이 밀린 다른 기기는 본다.
    heard(&a);
    assert_eq!(tasks(), before);
    heard(&b);
    assert_eq!(tasks(), before + 1);
    idle().await;
}
