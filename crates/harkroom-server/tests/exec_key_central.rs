//! 키를 한곳에서 넣고 다루기(`core/exec_key_central.rs`)를 실제 스키마에서 본다: 에이전트 없이 저장, 마지막 목록에서 빠져도 남기,
//! 나중에 주기·값 바꾸기·지우기, 줄 때 멈출 비밀 허락 수(실제로 준 결과와 견준다), 비밀 목록의 연결 이름, 풀의 전체 계정 수.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::cred_tier;
use harkroom_server::core::device_allow as da;
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_credential as xc;
use harkroom_server::core::exec_key_central as kc;
use harkroom_server::core::exec_key_edit as ed;
use harkroom_server::core::exec_key_enter as ke;
use harkroom_server::core::exec_key_remove as rm;
use harkroom_server::core::exec_key_replace as rp;
use harkroom_server::core::exec_line_device::Recorded;
use harkroom_server::core::exec_line_status as ls;
use harkroom_server::core::secret_device as sd;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn count(pool: &PgPool, sql: &str, args: &[&str]) -> i64 {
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

fn person(id: &str, role: &str) -> Account {
    Account {
        id: id.to_owned(),
        handle: "h".into(),
        display_name: "H".into(),
        kind: "human".into(),
        is_admin: matches!(role, "owner" | "admin"),
        role: role.into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

fn session() -> Auth {
    Auth {
        via: Some(Via::Session),
        ..Auth::default()
    }
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str, harness: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id, harness) values ($1::uuid, $2::uuid, $3)",
        &[&id, owner, harness],
    )
    .await;
    id
}

async fn db() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

/// 한곳에서 넣는다 — 봉인 글은 시험용 표식이다.
async fn enter(
    pool: &PgPool,
    who: &Account,
    mut body: Value,
) -> Result<(kc::Entered, String), kc::CentralError> {
    let secret_id = one(pool, ke::NEW_ID_SQL, &[]).await;
    let (input, agents) = kc::parse(&mut body, who, &session())?;
    let s = ke::Sealed {
        secret_id: &secret_id,
        sealed: "kc-sealed-marker",
        size_bytes: 6,
        env: None,
    };
    kc::enter(pool, who, &session(), &input, &agents, s)
        .await
        .map(|e| (e, secret_id))
}

/// 다른 비밀 하나를 만들어 그 에이전트에게 허락한다.
async fn other_grant(pool: &PgPool, owner: &str, agent_id: &str, name: &str) {
    run(
        pool,
        "with s as (insert into secret (name, kind, owner_account_id) values ($3, 'text', $1::uuid) returning id) \
         insert into secret_grant (secret_id, agent_id, granted_by) select id, $2::uuid, $1::uuid from s",
        &[owner, agent_id, name],
    )
    .await;
}

const ACTIVE: &str =
    "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is null";
const GRANT_OF: &str = "select count(*) from secret_grant where secret_id = $1::uuid and agent_id = $2::uuid and suspended_at is null";
/// 그 비밀이 적힌 살아 있는 사용 허용 줄.
const ALLOWED: &str = "select count(*) from agent_use_grant where $1::uuid = any(secret_ids) and agent_id = $2::uuid and revoked_at is null";
const LISTED: &str = "select count(*) from agent_exec_credential where credential_id = $1::uuid";
/// (비밀, 판, 부여, 연결, 줄) 수.
const LEFT: &str = "select (select count(*) from secret where id = $1::uuid) \
     || ',' || (select count(*) from secret_version where secret_id = $1::uuid) \
     || ',' || (select count(*) from secret_grant where secret_id = $1::uuid) \
     || ',' || (select count(*) from exec_key_link where name = 'exec:' || replace($1, '-', '')) \
     || ',' || (select count(*) from exec_credential where id = $2::uuid)";

/// 줄 하네스 판(운영과 같은 꼴)을 켠다.
fn harness_on() {
    cred_tier::enable(cred_tier::Mode::On);
    cred_tier::enable_harness_pick();
    assert!(xc::line_harness_on());
}

#[tokio::test]
async fn a_key_saved_without_an_agent_outlives_every_list() {
    let Some(pool) = db().await else { return };
    harness_on();
    rm::enable();
    kc::enable();
    let owner = human(&pool, "kc-owner").await;
    let other = human(&pool, "kc-other").await;
    let bot = agent(&pool, "kc-bot", &owner, "claude-code").await;
    let theirs = agent(&pool, "kc-theirs", &other, "claude-code").await;
    let (me, them, s) = (person(&owner, "member"), person(&other, "admin"), session());

    // 저장만 — 부여·목록 줄은 없다.
    let (e, secret) = enter(
        &pool,
        &me,
        json!({"provider": "anthropic", "value": "sk-x"}),
    )
    .await
    .unwrap();
    let id = e.credential_id.as_str();
    assert!(e.given.is_empty());
    assert_eq!(one(&pool, LEFT, &[&secret, id]).await, "1,1,0,1,1");
    assert_eq!(count(&pool, LISTED, &[id]).await, 0);

    // 주기 — 줄과 부여가 같이 선다. 두 번 주면 그대로다.
    let g = kc::give(&pool, &me, &s, id, &bot, None).await.unwrap();
    assert!(!g.already && g.new_harness.is_none() && g.suspended == 0);
    assert!(
        kc::give(&pool, &me, &s, id, &bot, None)
            .await
            .unwrap()
            .already
    );
    assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 1);

    // 남의 키·남의 에이전트는 못 다룬다(관리자도).
    for (who, agent_id) in [(&them, &theirs), (&them, &bot), (&me, &theirs)] {
        assert!(matches!(
            kc::give(&pool, who, &s, id, agent_id, None).await,
            Err(kc::CentralError::Combo(ComboError::Forbidden))
        ));
    }
    assert!(matches!(
        kc::delete(&pool, &them, &s, id).await,
        Err(ComboError::Forbidden)
    ));
    let seal = |_: &str, _: i32| rp::SealedVersion {
        sealed: "no".into(),
        size_bytes: 1,
    };
    assert!(matches!(
        kc::replace(&pool, &them, &s, id, seal).await,
        Err(ComboError::Forbidden)
    ));
    assert_eq!(kc::list(&pool, &them, &s).await.unwrap(), json!([]));

    // 사용 허용 줄 — 이 에이전트의 것과, 같은 비밀이 적힌 다른 에이전트의 것.
    for (x, by) in [(&bot, &owner), (&theirs, &other)] {
        run(
            &pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids) \
             values ($1::uuid, 'person', $2::uuid, 2, array[$3::uuid])",
            &[x, by, &secret],
        )
        .await;
    }

    // 마지막 목록에서 빼도 키는 남고, 그 에이전트의 부여만 거둔다.
    assert!(
        !xc::allow_remove_drop(&pool, &me, &s, &bot, id)
            .await
            .unwrap()
    );
    assert_eq!(count(&pool, LISTED, &[id]).await, 0);
    assert_eq!(one(&pool, LEFT, &[&secret, id]).await, "1,1,0,1,1");
    assert_eq!(count(&pool, ALLOWED, &[&secret, &bot]).await, 0);
    assert_eq!(count(&pool, ALLOWED, &[&secret, &theirs]).await, 1);

    // 쓰는 에이전트가 없어도 값은 바꿀 수 있다.
    let seal = |sid: &str, v: i32| rp::SealedVersion {
        sealed: format!("kc2:{sid}:{v}"),
        size_bytes: 9,
    };
    assert_eq!(
        kc::replace(&pool, &me, &s, id, seal).await.unwrap().version,
        2
    );

    // 다시 줄 수 있고, 목록에 쓰는 에이전트가 보인다. 값·봉인 글은 없다.
    kc::give(&pool, &me, &s, id, &bot, None).await.unwrap();
    let l = kc::list(&pool, &me, &s).await.unwrap();
    assert_eq!(l[0]["provider"], "anthropic");
    assert_eq!(l[0]["kept"], true);
    assert_eq!(l[0]["agentIds"], json!([bot]));
    assert!(!l.to_string().contains("kc2:"));

    // 지우기 — 목록·부여·판·연결까지 사라진다.
    assert_eq!(
        kc::delete(&pool, &me, &s, id).await.unwrap(),
        std::slice::from_ref(&bot)
    );
    assert_eq!(one(&pool, LEFT, &[&secret, id]).await, "0,0,0,0,0");
    assert_eq!(count(&pool, ALLOWED, &[&secret, &theirs]).await, 0);
    assert_eq!(count(&pool, LISTED, &[id]).await, 0);
    assert!(matches!(
        kc::delete(&pool, &me, &s, id).await,
        Err(ComboError::Forbidden)
    ));
}

/// 에이전트마다 넣은 키(옛 길)는 지금처럼 마지막 목록에서 빠질 때 지워진다.
#[tokio::test]
async fn a_key_entered_on_an_agent_still_goes_with_its_last_list() {
    let Some(pool) = db().await else { return };
    rm::enable();
    kc::enable();
    let owner = human(&pool, "kc-owner").await;
    let bot = agent(&pool, "kc-bot", &owner, "claude-code").await;
    let me = person(&owner, "member");
    let secret = one(&pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret,
        sealed: "m",
        size_bytes: 1,
        env: None,
    };
    let body = json!({"provider": "anthropic", "value": "sk-x"});
    let e = ke::enter(&pool, &me, &session(), &bot, &body, s)
        .await
        .unwrap();
    assert!(
        xc::allow_remove_drop(&pool, &me, &session(), &bot, &e.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&secret, &e.credential_id]).await,
        "0,0,0,0,0"
    );
}

#[tokio::test]
async fn saving_with_agents_is_all_or_nothing() {
    let Some(pool) = db().await else { return };
    harness_on();
    let owner = human(&pool, "kc-owner").await;
    let other = human(&pool, "kc-other").await;
    let a = agent(&pool, "kc-a", &owner, "claude-code").await;
    let b = agent(&pool, "kc-b", &owner, "codex").await;
    let theirs = agent(&pool, "kc-theirs", &other, "claude-code").await;
    let me = person(&owner, "member");
    let body = |ids: Value| json!({"provider": "anthropic", "value": "sk-x", "agentIds": ids});

    assert!(matches!(
        enter(&pool, &me, body(json!([a, theirs]))).await,
        Err(kc::CentralError::Combo(ComboError::Forbidden))
    ));
    assert_eq!(count(&pool, "select count(*) from secret", &[]).await, 0);
    assert_eq!(
        count(
            &pool,
            "select count(*) from exec_credential where kind = 'key'",
            &[]
        )
        .await,
        0
    );

    let (e, secret) = enter(&pool, &me, body(json!([a, b]))).await.unwrap();
    assert_eq!(e.given.len(), 2);
    for id in [&a, &b] {
        assert_eq!(count(&pool, GRANT_OF, &[&secret, id]).await, 1);
    }
    // codex 에이전트는 이 키의 첫 하네스로 돈다.
    let h = "select harness from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid";
    assert_eq!(one(&pool, h, &[&b, &e.credential_id]).await, "claude-code");

    // 직접 주소 — 관리자만, claude-code 로 선다.
    let gw = json!({"baseUrl": "https://gw.example.com", "value": "k"});
    assert!(matches!(
        enter(&pool, &me, gw.clone()).await,
        Err(kc::CentralError::Combo(ComboError::Forbidden))
    ));
    let (e, _) = enter(&pool, &person(&owner, "admin"), gw).await.unwrap();
    let hs = "select array_to_string(harnesses, ',') from exec_credential where id = $1::uuid";
    assert_eq!(one(&pool, hs, &[&e.credential_id]).await, "claude-code");
}

#[tokio::test]
async fn a_person_can_keep_only_so_many_keys() {
    let Some(pool) = db().await else { return };
    let owner = human(&pool, "kc-owner").await;
    let me = person(&owner, "member");
    let body = json!({"provider": "openai", "value": "k"});
    for _ in 0..kc::KEPT_PER_OWNER_MAX {
        enter(&pool, &me, body.clone()).await.unwrap();
    }
    assert!(matches!(
        enter(&pool, &me, body).await,
        Err(kc::CentralError::OwnerFull)
    ));
}

/// 미리 알린 수와 실제로 멈춘 수가 같다 — 규칙이 트리거(247)와 어긋나면 여기서 깨진다.
#[tokio::test]
async fn the_told_impact_is_what_really_happens() {
    let Some(pool) = db().await else { return };
    harness_on();
    let owner = human(&pool, "kc-owner").await;
    let other = human(&pool, "kc-other").await;
    let me = person(&owner, "member");
    let s = session();
    agent(&pool, "kc-theirs", &other, "codex").await;
    let mut bots = Vec::new();
    for h in ["claude-code", "codex", "pi", "opencode"] {
        let id = agent(&pool, &format!("kc-{h}"), &owner, h).await;
        for n in 0..3 {
            other_grant(&pool, &owner, &id, &format!("s-{h}-{n}")).await;
        }
        run(
            &pool,
            "update secret_grant set suspended_at = now(), suspend_reason = 'x' \
              where agent_id = $1::uuid and secret_id = (select id from secret where name = $2)",
            &[&id, &format!("s-{h}-0")],
        )
        .await;
        bots.push(id);
    }
    // 집합 표에 줄이 없는 에이전트(기본 하네스만 있는 것으로 본다).
    run(
        &pool,
        "delete from agent_harness where agent_id = $1::uuid",
        &[&bots[0]],
    )
    .await;

    let mut fresh_seen = 0;
    for (provider, body) in [
        ("anthropic", json!({"provider": "anthropic", "value": "k"})),
        ("openai", json!({"provider": "openai", "value": "k"})),
        (
            "custom",
            json!({"baseUrl": "https://gw.example.com", "value": "k"}),
        ),
    ] {
        let (e, secret) = enter(&pool, &person(&owner, "admin"), body).await.unwrap();
        let of_new =
            kc::parse_impact(&[("provider".to_owned(), provider.to_owned())].into()).unwrap();
        let of_key = kc::ImpactOf::Key(e.credential_id.clone());
        for bot in &bots {
            let told = kc::impact(&pool, &me, &s, &of_new).await.unwrap();
            assert_eq!(
                told,
                kc::impact(&pool, &me, &s, &of_key)
                    .await
                    .unwrap_or_default()
            );
            assert_eq!(
                told.as_array().unwrap().len(),
                bots.len(),
                "남의 에이전트는 없다"
            );
            let row = told
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["agentId"] == bot.as_str())
                .unwrap()
                .clone();
            let before = count(&pool, ACTIVE, &[bot]).await;
            let g = kc::give(&pool, &me, &s, &e.credential_id, bot, None)
                .await
                .unwrap();
            let stopped = before + 1 - count(&pool, ACTIVE, &[bot]).await;
            assert_eq!(row["grantsToSuspend"], stopped, "{provider} {row}");
            assert_eq!(g.suspended, stopped);
            assert_eq!(row["newHarness"], json!(g.new_harness), "{provider}");
            assert_eq!(count(&pool, GRANT_OF, &[&secret, bot]).await, 1);
            fresh_seen += usize::from(g.new_harness.is_some());
            // 이미 가진 키는 「준 것」으로 나온다. 다음 바퀴를 위해 목록에서 뺀다(하네스 집합은 남는다).
            let after = kc::impact(&pool, &me, &s, &of_key).await.unwrap();
            let mine = after
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["agentId"] == bot.as_str());
            assert_eq!(mine.unwrap()["has"], true);
            run(
                &pool,
                "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
                &[bot, &e.credential_id],
            )
            .await;
        }
    }
    assert!(
        fresh_seen >= 3,
        "새 하네스가 드는 경우를 봤다: {fresh_seen}"
    );
}

#[tokio::test]
async fn secrets_name_their_connections_and_pools_tell_all_accounts() {
    let Some(pool) = db().await else { return };
    let owner = human(&pool, "kc-owner").await;
    let me = person(&owner, "member");
    let (e, secret) = enter(&pool, &me, json!({"provider": "openai", "value": "k"}))
        .await
        .unwrap();
    let one_sql = harkroom_server::core::secrets_read::SECRET_SQL;
    let (text, _, _): (String, String, String) = sqlx::query_as(one_sql)
        .bind(&secret)
        .fetch_one(&pool)
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let c = &v["connections"][0];
    assert_eq!(c["credentialId"], e.credential_id.as_str());
    assert_eq!(c["provider"], "openai");
    assert_eq!(c["baseUrl"], "https://api.openai.com");
    let rows: Vec<String> = sqlx::query_scalar(harkroom_server::core::secret_writes::LIST_SQL)
        .bind(false)
        .bind(&owner)
        .fetch_all(&pool)
        .await
        .unwrap();
    let l: Value = serde_json::from_str(&rows[0]).unwrap();
    assert_eq!(l["connections"], v["connections"]);
    // 연결에 안 쓰는 비밀은 빈 배열이다.
    let plain = one(
        &pool,
        "insert into secret (name, kind, owner_account_id) values ('plain', 'text', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let (text, _, _): (String, String, String) = sqlx::query_as(one_sql)
        .bind(&plain)
        .fetch_one(&pool)
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["connections"], json!([]));

    // 풀 줄 — 기기마다 쓸 수 있는 수와 전체 수가 따로 온다.
    run(
        &pool,
        "with o as (insert into operator (owner_account_id, name, token_hash) values ($1::uuid, 'kc-op', 'kc-hash') returning id), \
              c as (insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name, created_by) \
                    select 'kc-pool', 'pool', array['claude-code'], o.id, 'claude-code', 'max', $1::uuid from o returning id) \
         insert into credential_presence (credential_id, operator_id, usable, capacity) select c.id, o.id, 2, 5 from c, o \
         on conflict (credential_id, operator_id) do update set usable = 2, capacity = 5",
        &[&owner],
    )
    .await;
    let text: String = sqlx::query_scalar(xc::CREDENTIAL_LIST_TIER_SQL)
        .bind(&owner)
        .bind(false)
        .fetch_one(&pool)
        .await
        .unwrap();
    let l: Value = serde_json::from_str(&text).unwrap();
    let row = l
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "pool")
        .unwrap();
    assert_eq!(row["presence"][0]["usable"], 2);
    assert_eq!(row["presence"][0]["accounts"], 5);
}

/// 에이전트 목록의 「키 넣기」로 넣는다(남기지 않는 키). (줄 id, 비밀 id).
async fn enter_on(pool: &PgPool, who: &Account, bot: &str) -> (String, String) {
    let secret = one(pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret,
        sealed: "m",
        size_bytes: 1,
        env: None,
    };
    let body = json!({"provider": "anthropic", "value": "sk-x"});
    let e = ke::enter(pool, who, &session(), bot, &body, s)
        .await
        .unwrap();
    (e.credential_id, secret)
}

async fn device(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2 || '-hash') returning id::text",
        &[owner, name],
    )
    .await
}

async fn assign(pool: &PgPool, bot: &str, op: &str, by: &str) {
    run(
        pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[bot, op, by],
    )
    .await;
}

/// 그 줄이 그 에이전트의 첫 기기에서 쓸 수 있나 — `ok` 또는 까닭 코드(화면이 읽는 답 그대로).
async fn judged(pool: &PgPool, bot: &str, owner: &str, line: &str) -> String {
    let m = ls::material(pool, bot, owner, false)
        .await
        .unwrap()
        .unwrap();
    let v = ls::answer(&m, true);
    let l = v["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == line);
    let d = &l.unwrap()["devices"][0];
    if d["usable"] == true {
        "ok".into()
    } else {
        d["why"].as_str().unwrap().to_owned()
    }
}

/// 정지된 것까지 센 부여 수.
const GRANTS: &str =
    "select count(*) from secret_grant where secret_id = $1::uuid and agent_id = $2::uuid";
const LISTED_ON: &str = "select count(*) from agent_exec_credential where credential_id = $1::uuid and agent_id = $2::uuid";

#[tokio::test]
async fn adding_a_stored_key_to_another_agent_grants_it_and_removing_takes_it_back() {
    let Some(pool) = db().await else { return };
    rm::enable();
    kc::enable();
    sd::enable(sd::Mode::On);
    let owner = human(&pool, "kc-owner").await;
    let (me, s) = (person(&owner, "member"), session());
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let second = agent(&pool, "kc-second", &owner, "claude-code").await;
    let op = device(&pool, &owner, "kc-op").await;
    for bot in [&first, &second] {
        assign(&pool, bot, &op, &owner).await;
    }
    let (id, secret) = enter_on(&pool, &me, &first).await;
    assert_eq!(judged(&pool, &first, &owner, &id).await, "ok");

    // 고치기 전의 모양 — 줄만 있고 부여가 없다. 목록에 있는 줄을 다시 넣어도 부여는 서지 않고, 뺐다가 넣으면 풀린다.
    run(
        &pool,
        "insert into agent_exec_credential(agent_id, credential_id, position, added_by) values ($1::uuid, $2::uuid, 5, $3::uuid)",
        &[&second, &id, &owner],
    )
    .await;
    assert_eq!(judged(&pool, &second, &owner, &id).await, "not_granted");
    let again = xc::allow_add_harness(&pool, &me, &s, &second, &id).await;
    assert!(!again.unwrap().key_granted);
    assert_eq!(count(&pool, GRANTS, &[&secret, &second]).await, 0);
    let gone = xc::allow_remove_full(&pool, &me, &s, &second, &id).await;
    let gone = gone.unwrap();
    assert!(!gone.key_deleted && !gone.grant_revoked);

    // 넣기 → 부여 하나·쓸 수 있음, 한 번 더 넣어도 하나, 빼기 → 0, 다시 넣기 → 하나.
    for _ in 0..2 {
        let added = xc::allow_add_harness(&pool, &me, &s, &second, &id).await;
        assert!(added.unwrap().key_granted);
        assert_eq!(count(&pool, GRANTS, &[&secret, &second]).await, 1);
        assert_eq!(judged(&pool, &second, &owner, &id).await, "ok");
        let twice = xc::allow_add_harness(&pool, &me, &s, &second, &id).await;
        assert!(!twice.unwrap().key_granted);
        assert_eq!(count(&pool, GRANTS, &[&secret, &second]).await, 1);

        run(
            &pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids) \
             select x, 'person', $3::uuid, 2, array[$4::uuid] from unnest(array[$1::uuid, $2::uuid]) x \
              where not exists (select 1 from agent_use_grant g where g.agent_id = x and $4::uuid = any(g.secret_ids))",
            &[&first, &second, &owner, &secret],
        )
        .await;
        let gone = xc::allow_remove_full(&pool, &me, &s, &second, &id).await;
        let gone = gone.unwrap();
        assert!(!gone.key_deleted && gone.grant_revoked);
        assert_eq!(count(&pool, GRANTS, &[&secret, &second]).await, 0);
        assert_eq!(count(&pool, ALLOWED, &[&secret, &second]).await, 0);
        run(
            &pool,
            "delete from agent_use_grant where agent_id = $1::uuid",
            &[&second],
        )
        .await;
        // 같은 키를 쓰는 다른 에이전트는 줄·부여·사용 허용·비밀이 그대로다.
        assert_eq!(one(&pool, LEFT, &[&secret, &id]).await, "1,1,1,1,1");
        assert_eq!(count(&pool, LISTED_ON, &[&id, &first]).await, 1);
        assert_eq!(count(&pool, ALLOWED, &[&secret, &first]).await, 1);
        assert_eq!(judged(&pool, &first, &owner, &id).await, "ok");
    }
}

/// 사람이 채널·기기를 골라 따로 준 부여는 목록에서 빼도 남는다.
#[tokio::test]
async fn removing_a_key_keeps_grants_a_person_scoped_by_hand() {
    let Some(pool) = db().await else { return };
    rm::enable();
    kc::enable();
    sd::enable(sd::Mode::On);
    let owner = human(&pool, "kc-owner").await;
    let (me, s) = (person(&owner, "member"), session());
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let (by_channel, by_device) = (
        agent(&pool, "kc-ch", &owner, "claude-code").await,
        agent(&pool, "kc-dev", &owner, "claude-code").await,
    );
    let op = device(&pool, &owner, "kc-op").await;
    let (id, secret) = enter_on(&pool, &me, &first).await;
    let channel = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('kc-room', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &by_channel, &channel, &owner],
    )
    .await;
    run(
        &pool,
        "insert into secret_grant(secret_id, agent_id, operator_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &by_device, &op, &owner],
    )
    .await;
    // (넣은 뒤 부여 수, 뺄 때 거두었나). 기기를 고른 부여는 넣어도 넓히지 않고 그대로 쓴다.
    for (bot, held, revoked) in [(&by_channel, 2, true), (&by_device, 1, false)] {
        run(
            &pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids) \
             values ($1::uuid, 'person', $2::uuid, 2, array[$3::uuid])",
            &[bot, &owner, &secret],
        )
        .await;
        xc::allow_add(&pool, &me, &s, bot, &id).await.unwrap();
        assert_eq!(count(&pool, GRANTS, &[&secret, bot]).await, held);
        let gone = xc::allow_remove_full(&pool, &me, &s, bot, &id).await;
        assert_eq!(gone.unwrap().grant_revoked, revoked);
        assert_eq!(count(&pool, GRANTS, &[&secret, bot]).await, 1);
        assert_eq!(count(&pool, ALLOWED, &[&secret, bot]).await, 1);
    }
    let scoped = "select count(*) from secret_grant where secret_id = $1::uuid and (channel_id is not null or operator_id is not null)";
    assert_eq!(count(&pool, scoped, &[&secret]).await, 2);
}

/// 부여를 세울 수 없는 요청은 줄도 남기지 않는다.
#[tokio::test]
async fn a_key_line_never_lands_without_its_grant() {
    let Some(pool) = db().await else { return };
    rm::enable();
    kc::enable();
    let owner = human(&pool, "kc-owner").await;
    let other = human(&pool, "kc-other").await;
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let second = agent(&pool, "kc-second", &owner, "claude-code").await;
    let theirs = agent(&pool, "kc-theirs", &other, "claude-code").await;
    let (me, them, s) = (person(&owner, "member"), person(&other, "admin"), session());
    let (id, secret) = enter_on(&pool, &me, &first).await;
    let nothing = async |bot: &str| {
        assert_eq!(count(&pool, GRANTS, &[&secret, bot]).await, 0);
        let lines = "select count(*) from agent_exec_credential where agent_id = $1::uuid";
        assert_eq!(count(&pool, lines, &[bot]).await, 0);
        let marks = "select count(*) from agent_exec_credential_set where agent_id = $1::uuid";
        assert_eq!(count(&pool, marks, &[bot]).await, 0);
    };

    // 기기 판정이 꺼져 있다.
    assert!(matches!(
        xc::allow_add(&pool, &me, &s, &second, &id).await,
        Err(ComboError::DeviceGateOff)
    ));
    nothing(&second).await;
    sd::enable(sd::Mode::On);

    // 로그인 세션이 아님(PAT) · 손님 · 비밀 주인이 아님 · 에이전트 주인이 아님.
    let pat = Auth {
        via: Some(Via::Pat),
        ..Auth::default()
    };
    let guest = person(&owner, "guest");
    for (who, auth, bot) in [
        (&me, &pat, &second),
        (&guest, &s, &second),
        (&them, &s, &theirs),
        (&them, &s, &second),
        (&me, &s, &theirs),
    ] {
        assert!(matches!(
            xc::allow_add(&pool, who, auth, bot, &id).await,
            Err(ComboError::Forbidden)
        ));
        nothing(bot).await;
    }

    // 기기 더하기로 줄을 같이 넣는 길도 같다 — 부여를 세울 수 있으면 기기·줄·부여가 함께, 아니면 아무것도 안 선다.
    let (base, extra) = (
        device(&pool, &owner, "kc-base").await,
        device(&pool, &owner, "kc-extra").await,
    );
    assign(&pool, &second, &base, &owner).await;
    let judge = da::Judge::Lines { device_gate: true };
    let on_extra = "select count(*) from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid";
    for (grant, refused) in [
        (kc::KeyGrant::Denied, da::Refusal::LineRefused),
        (kc::KeyGrant::GateOff, da::Refusal::KeyGateOff),
    ] {
        let out =
            da::add_judged_harness(&pool, &second, &extra, &owner, Some(&id), judge, grant).await;
        assert_eq!(out.unwrap(), Err(refused));
        nothing(&second).await;
        assert_eq!(count(&pool, on_extra, &[&second, &extra]).await, 0);
    }
    let out = da::add_judged_harness(
        &pool,
        &second,
        &extra,
        &owner,
        Some(&id),
        judge,
        kc::key_grant(&me, &s),
    )
    .await;
    assert!(out.unwrap().unwrap().key_granted);
    assert_eq!(count(&pool, GRANTS, &[&secret, &second]).await, 1);
    assert_eq!(count(&pool, on_extra, &[&second, &extra]).await, 1);
}

/// 한곳에서 넣거나 나중에 줄 때도 그 요청을 보낸 컴퓨터가 에이전트마다 적힌다. 이미 가진 에이전트에게 다시 주면
/// 적힌 기기는 그대로고, 산 기기가 안 적힌 줄만 채워진다.
#[tokio::test]
async fn the_giving_device_is_recorded_for_each_agent() {
    let Some(pool) = db().await else { return };
    harness_on();
    kc::enable();
    harkroom_server::core::exec_line_device::enable();
    let owner = human(&pool, "kv-owner").await;
    let other = human(&pool, "kv-other").await;
    let first = agent(&pool, "kv-first", &owner, "claude-code").await;
    let later = agent(&pool, "kv-later", &owner, "claude-code").await;
    let (me, s) = (person(&owner, "member"), session());
    let mut ids = Vec::new();
    for (name, who) in [("kv-a", &owner), ("kv-b", &owner), ("kv-theirs", &other)] {
        ids.push(
            one(
                &pool,
                "insert into operator (name, token_hash, owner_account_id) values ($1, $1, $2::uuid) returning id::text",
                &[name, who],
            )
            .await,
        );
    }
    let [a, b, theirs] = [ids[0].as_str(), ids[1].as_str(), ids[2].as_str()];
    const DEVICES: &str = "select coalesce(string_agg(operator_id::text, ','), '') from agent_exec_credential_device \
          where agent_id = $1::uuid and credential_id = $2::uuid";

    let body = |device: &str| json!({"provider": "anthropic", "value": "k", "agentIds": [first], "operatorId": device});
    let (e, secret) = enter(&pool, &me, body(a)).await.unwrap();
    let id = e.credential_id.as_str();
    assert_eq!(one(&pool, DEVICES, &[&first, id]).await, a);

    // 남의 기기면 주기 전체가 되돌아간다.
    assert!(matches!(
        kc::give(&pool, &me, &s, id, &later, Some(theirs)).await,
        Err(kc::CentralError::Combo(ComboError::Invalid("operatorId")))
    ));
    assert_eq!(count(&pool, LISTED, &[id]).await, 1);

    kc::give(&pool, &me, &s, id, &later, Some(b)).await.unwrap();
    assert_eq!(one(&pool, DEVICES, &[&later, id]).await, b);
    let again = kc::give(&pool, &me, &s, id, &first, Some(b)).await.unwrap();
    assert!(again.already && again.device == Recorded::No);
    assert_eq!(one(&pool, DEVICES, &[&first, id]).await, a);
    let same = kc::give(&pool, &me, &s, id, &first, Some(a)).await.unwrap();
    assert_eq!(same.device, Recorded::Before);

    // 이미 가진 에이전트여도, 에이전트를 고르지 않아도 남의 기기는 거절한다.
    assert!(matches!(
        kc::give(&pool, &me, &s, id, &first, Some(theirs)).await,
        Err(kc::CentralError::Combo(ComboError::Invalid("operatorId")))
    ));
    let alone = |device: &str| json!({"provider": "anthropic", "value": "k", "operatorId": device});
    assert!(matches!(
        enter(&pool, &me, alone(theirs)).await,
        Err(kc::CentralError::Combo(ComboError::Invalid("operatorId")))
    ));
    assert!(
        enter(&pool, &me, alone(a))
            .await
            .unwrap()
            .0
            .given
            .is_empty()
    );

    // 적힌 기기가 모두 폐기됐으면 모름이라 새 기기로 채운다. 그 뒤에는 바뀌지 않는다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[a],
    )
    .await;
    // 아직 안 고른 옛 줄은 키를 다시 줘도 좁혀지지 않는다.
    const OPEN: &str =
        "update agent_exec_credential set devices_open = $2::boolean where agent_id = $1::uuid";
    run(&pool, OPEN, &[&first, "true"]).await;
    let old = kc::give(&pool, &me, &s, id, &first, Some(b)).await.unwrap();
    assert!(old.already && old.device == Recorded::No);
    run(&pool, OPEN, &[&first, "false"]).await;
    let filled = kc::give(&pool, &me, &s, id, &first, Some(b)).await.unwrap();
    assert!(filled.already && filled.device == Recorded::Now);
    const HAS: &str = "select count(*) from agent_exec_credential_device \
          where agent_id = $1::uuid and credential_id = $2::uuid and operator_id = $3::uuid";
    assert_eq!(count(&pool, HAS, &[&first, id, b]).await, 1);

    // 기기 없이 준 줄(모름)도 다시 주면 채운다.
    let plain = agent(&pool, "kv-plain", &owner, "claude-code").await;
    let g = kc::give(&pool, &me, &s, id, &plain, None).await.unwrap();
    assert_eq!(g.device, Recorded::No);
    let g = kc::give(&pool, &me, &s, id, &plain, Some(b)).await.unwrap();
    assert!(g.already && g.device == Recorded::Now);
    assert_eq!(one(&pool, DEVICES, &[&plain, id]).await, b);
    assert_eq!(count(&pool, GRANT_OF, &[&secret, &plain]).await, 1);
}

/// 멈춘 허락이 있는 비밀의 키는 새 목록에 들지 않는다 — 허락은 멈춘 채이고 줄·기기·표지도 남지 않는다. 다시 허락하면 넣을 수 있다.
#[tokio::test]
async fn a_key_with_a_paused_grant_is_not_added() {
    let Some(pool) = db().await else { return };
    rm::enable();
    kc::enable();
    sd::enable(sd::Mode::On);
    let owner = human(&pool, "kc-owner").await;
    let (me, s) = (person(&owner, "member"), session());
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let (id, secret) = enter_on(&pool, &me, &first).await;
    let room = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('kc-room', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    let (base, extra) = (
        device(&pool, &owner, "kc-base").await,
        device(&pool, &owner, "kc-extra").await,
    );
    // 멈춘 허락이 모든 채널의 것이든 한 채널의 것이든 같다.
    for (n, channel) in [("all", ""), ("room", room.as_str())] {
        let bot = agent(&pool, &format!("kc-{n}"), &owner, "claude-code").await;
        assign(&pool, &bot, &base, &owner).await;
        run(
            &pool,
            "insert into secret_grant(secret_id, agent_id, channel_id, granted_by, suspended_at, suspend_reason) \
             values ($1::uuid, $2::uuid, nullif($3, '')::uuid, $4::uuid, now(), 'definition_changed')",
            &[&secret, &bot, channel, &owner],
        )
        .await;
        let untouched = async || {
            assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 0);
            assert_eq!(count(&pool, GRANTS, &[&secret, &bot]).await, 1);
            for t in [
                "agent_exec_credential",
                "agent_exec_credential_set",
                "agent_operator_allow",
            ] {
                let sql = format!(
                    "select count(*) from {t} where agent_id = $1::uuid and $2::text <> ''"
                );
                assert_eq!(count(&pool, &sql, &[&bot, &extra]).await, 0, "{n} {t}");
            }
        };
        assert!(matches!(
            xc::allow_add(&pool, &me, &s, &bot, &id).await,
            Err(ComboError::GrantSuspended)
        ));
        untouched().await;
        assert!(matches!(
            kc::give(&pool, &me, &s, &id, &bot, None).await,
            Err(kc::CentralError::Combo(ComboError::GrantSuspended))
        ));
        untouched().await;
        let judge = da::Judge::Lines { device_gate: true };
        let grant = kc::key_grant(&me, &s);
        let out =
            da::add_judged_harness(&pool, &bot, &extra, &owner, Some(&id), judge, grant).await;
        assert_eq!(out.unwrap(), Err(da::Refusal::GrantSuspended));
        untouched().await;

        run(
            &pool,
            "update secret_grant set suspended_at = null, suspend_reason = null where agent_id = $1::uuid",
            &[&bot],
        )
        .await;
        xc::allow_add(&pool, &me, &s, &bot, &id).await.unwrap();
        assert_eq!(count(&pool, LISTED_ON, &[&id, &bot]).await, 1);
    }
}

/// 살아 있던 허락은 키를 넣으며 새 하네스가 들어도 산다 — 같은 일이 멈춘 것이라 다시 켠다. 다른 비밀의 허락은 멈춘다.
#[tokio::test]
async fn a_live_grant_survives_the_new_harness_of_its_own_key() {
    let Some(pool) = db().await else { return };
    harness_on();
    rm::enable();
    kc::enable();
    sd::enable(sd::Mode::On);
    let owner = human(&pool, "kc-owner").await;
    let (me, s) = (person(&owner, "member"), session());
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let (id, secret) = enter_on(&pool, &me, &first).await;
    for by_give in [true, false] {
        let bot = agent(&pool, &format!("kc-codex-{by_give}"), &owner, "codex").await;
        run(
            &pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&secret, &bot, &owner],
        )
        .await;
        other_grant(&pool, &owner, &bot, &format!("kc-else-{by_give}")).await;
        let new = if by_give {
            let g = kc::give(&pool, &me, &s, &id, &bot, None).await;
            g.unwrap().new_harness
        } else {
            let a = xc::allow_add_harness(&pool, &me, &s, &bot, &id).await;
            a.unwrap().new_harness
        };
        assert_eq!(new.as_deref(), Some("claude-code"));
        assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 1);
        assert_eq!(count(&pool, ACTIVE, &[&bot]).await, 1);
    }
}

/// 키로 허락을 주는 네 길 모두 그 에이전트의 정의 저장과 줄을 선다. 기다리는 사이 멈춘 허락은 풀지 않는다.
#[tokio::test]
async fn giving_a_key_lines_up_with_definition_saves() {
    use harkroom_server::core::grant_keep;
    let Some(pool) = db().await else { return };
    harness_on();
    rm::enable();
    kc::enable();
    sd::enable(sd::Mode::On);
    let owner = human(&pool, "kc-owner").await;
    let (me, s) = (person(&owner, "member"), session());
    let first = agent(&pool, "kc-first", &owner, "claude-code").await;
    let (id, secret) = enter_on(&pool, &me, &first).await;
    for way in ["give", "add", "enter", "central"] {
        let bot = agent(&pool, &format!("kc-{way}"), &owner, "claude-code").await;
        run(
            &pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&secret, &bot, &owner],
        )
        .await;
        let mut held = pool.begin().await.unwrap();
        grant_keep::lock(&mut held, &bot).await.unwrap();
        let act = async {
            match way {
                "give" => matches!(
                    kc::give(&pool, &me, &s, &id, &bot, None).await,
                    Err(kc::CentralError::Combo(ComboError::GrantSuspended))
                ),
                "add" => matches!(
                    xc::allow_add(&pool, &me, &s, &bot, &id).await,
                    Err(ComboError::GrantSuspended)
                ),
                // 새 비밀이라 멈춘 허락이 없다 — 줄만 선다.
                "enter" => !enter_on(&pool, &me, &bot).await.0.is_empty(),
                _ => {
                    let body = json!({"provider": "anthropic", "value": "sk-x", "agentIds": [bot]});
                    enter(&pool, &me, body).await.is_ok()
                }
            }
        };
        let release = async {
            let waiters = "select count(*) from pg_locks where locktype = 'advisory' and not granted \
                 and database = (select oid from pg_database where datname = current_database())";
            let mut seen = 0;
            for _ in 0..200 {
                seen = count(&pool, waiters, &[]).await;
                if seen > 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            assert_eq!(seen, 1, "{way}");
            sqlx::query("update secret_grant set suspended_at = now(), suspend_reason = 'x' where agent_id = $1::uuid")
                .bind(&bot)
                .execute(&mut *held)
                .await
                .unwrap();
            held.commit().await.unwrap();
        };
        let (as_expected, ()) = tokio::join!(act, release);
        assert!(as_expected, "{way}");
        assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 0, "{way}");
    }
}

/// 시험용 키 파일로 여는 봉인 상태.
async fn edit_state(pool: &PgPool) -> ke::KeyEnterState {
    let dir = std::env::temp_dir().join(format!("exec-key-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let trust = std::sync::Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    ke::load_state(pool.clone(), trust).await.unwrap().unwrap()
}

/// 그 에이전트의 연결 순서.
const ORDER: &str = "select string_agg(credential_id::text, ',' order by position) from agent_exec_credential where agent_id = $1::uuid";
const LINK_ENV: &str = "select k.env::text from exec_credential c join exec_key_link k on k.id = c.key_link_id where c.id = $1::uuid";

/// 그 에이전트의 턴 하나 — 임대를 만들고 실제 턴 답을 받는다.
struct Turns {
    pool: PgPool,
    st: harkroom_server::core::agent_secret_reveal::AgentSecretRevealState,
    bot: String,
    op: String,
    channel: String,
}

impl Turns {
    async fn new(pool: &PgPool, owner: &str, bot: &str, tag: &str) -> Self {
        // 임대에 적힌 줄로 답하는 길을 켜고, 키 줄만 남긴다(맨 앞 로컬 줄이 먼저 골리지 않게).
        harkroom_server::core::lease_pick::enable_lease_pick();
        let keys_only = "delete from agent_exec_credential a using exec_credential c where a.agent_id = $1::uuid and c.id = a.credential_id and c.kind <> 'key'";
        run(pool, keys_only, &[bot]).await;
        // 기본 표지가 로컬 줄과 함께 지워졌다 — 순서를 바꿀 때처럼 맨 앞 줄이 기본이 된다(없으면 고르기가 막힌다).
        let first = "update agent_exec_credential a set is_default = true where a.agent_id = $1::uuid \
            and a.position = (select min(position) from agent_exec_credential where agent_id = $1::uuid)";
        run(pool, first, &[bot]).await;
        let op = "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, $2, $2, now()) returning id::text";
        let ch = "insert into channel(name, kind) values ($1, 'standard') returning id::text";
        Self {
            pool: pool.clone(),
            st: harkroom_server::core::agent_secret_reveal::load_state(pool.clone())
                .await
                .unwrap()
                .with_credential(true),
            bot: bot.into(),
            op: one(pool, op, &[owner, tag]).await,
            channel: one(pool, ch, &[tag]).await,
        }
    }

    /// `leased` 가 비면 턴 답이 줄을 고르고, 있으면 임대에 적힌 그 줄로 답한다.
    async fn answer(
        &self,
        tok: &str,
        leased: &str,
    ) -> harkroom_server::core::agent_combo_credential::Answer {
        use harkroom_server::core::agent_combo_credential as cc;
        let root = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.channel, &self.bot],
        )
        .await;
        let lease = one(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, credential_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, nullif($6, '')::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &self.bot, &self.op, &root, &self.channel, leased],
        )
        .await;
        cc::turn_credential_as_owner(&self.st, &self.bot, &self.op, &lease, tok)
            .await
            .unwrap()
    }

    /// 그 턴이 받은 claude 명령. 고치지 않았으면 null.
    async fn command(&self, tok: &str, leased: &str) -> Value {
        use harkroom_server::core::agent_combo_credential::Answer;
        match self.answer(tok, leased).await {
            Answer::CredentialKey { command, .. } if command.is_default() => Value::Null,
            Answer::CredentialKey { command, .. } => command.to_json(),
            Answer::Refused(d) => panic!("refused: {}", d.code()),
            _ => panic!("not a key answer"),
        }
    }

    /// (주소, 모델, env, 꺼낸 키 값).
    async fn run(&self, tok: &str, leased: &str) -> (String, Option<String>, Value, String) {
        use harkroom_server::core::agent_combo_credential::Answer;
        match self.answer(tok, leased).await {
            Answer::CredentialKey {
                base_url,
                model,
                env,
                reveal,
                ..
            } => {
                use base64::Engine as _;
                let body: Value = serde_json::from_str(&reveal).unwrap();
                let key = base64::engine::general_purpose::STANDARD
                    .decode(body["valueBase64"].as_str().unwrap())
                    .unwrap();
                (
                    base_url,
                    model,
                    env.to_json(),
                    String::from_utf8(key).unwrap(),
                )
            }
            Answer::Refused(d) => panic!("refused: {}", d.code()),
            Answer::Secret(d) => panic!("secret: {}", d.code()),
            Answer::Chosen(c) => panic!("chose another line: {:?}", c.id()),
            _ => panic!("not a key answer"),
        }
    }
}

#[tokio::test]
async fn settings_of_a_saved_key_can_be_edited_in_place() {
    let Some(pool) = db().await else { return };
    harness_on();
    kc::enable();
    let st = edit_state(&pool).await;
    let owner = human(&pool, "ed-owner").await;
    let other = human(&pool, "ed-other").await;
    let bot = agent(&pool, "ed-bot", &owner, "claude-code").await;
    let (me, them, s) = (person(&owner, "admin"), person(&other, "admin"), session());
    let custom = json!({"baseUrl": "https://old.example.com", "value": "k", "model": "m-1", "agentIds": [bot.clone()]});
    let (e, secret) = enter(&pool, &me, custom).await.unwrap();
    let id = e.credential_id.as_str();
    // 뒤에 줄 하나를 더 둔다 — 고친 줄이 맨 뒤로 밀리지 않는지 본다.
    enter(
        &pool,
        &me,
        json!({"provider": "anthropic", "value": "k", "agentIds": [bot.clone()]}),
    )
    .await
    .unwrap();
    let turns = Turns::new(&pool, &owner, &bot, "ed-turn").await;
    let order = one(&pool, ORDER, &[&bot]).await;
    let edit = |b: Value| ed::parse(&b).unwrap();

    // 모르는 이름의 env 는 키를 같이 넣어야 더해진다. 거절되면 아무것도 바뀌지 않는다.
    let b = json!({"env": {"MAX_THINKING_TOKENS": "1000", "MY_SETTING": "hidden-value"}});
    assert!(matches!(
        ed::edit(&st, &me, &s, id, &edit(b.clone()), None).await,
        Err(ed::EditError::ValueRequired)
    ));
    assert_eq!(one(&pool, LINK_ENV, &[id]).await, "{}");
    let done = ed::edit(&st, &me, &s, id, &edit(b), Some(b"key-one"))
        .await
        .unwrap();
    assert_eq!((done.fields, done.version), (vec!["env", "value"], Some(2)));
    // DB 에는 봉인 글만, 읽기에는 이름만.
    let stored = one(&pool, LINK_ENV, &[id]).await;
    assert!(
        stored.contains("$sealed")
            && !stored.contains("hidden-value")
            && !stored.contains("MY_SETTING"),
        "{stored}"
    );
    let mut got = ed::read(&st, &me, &s, id).await.unwrap();
    assert!(got["commandRules"].take().is_object());
    assert_eq!(
        got,
        json!({"provider": "custom", "custom": true, "baseUrl": "https://old.example.com",
               "model": "m-1", "envNames": ["MAX_THINKING_TOKENS", "MY_SETTING"],
               "lineModels": true, "command": null, "commandProblem": null, "keyIsolation": true,
               "commandRules": null})
    );

    // 모델과 아는 이름만 — 키를 안 보내면 지금 키 그대로다. null 은 저장된 값을 지킨다. 다음 턴이 새 값을 받는다.
    let b = json!({"model": "m-2", "env": {"MAX_THINKING_TOKENS": "2000", "MY_SETTING": null}});
    let done = ed::edit(&st, &me, &s, id, &edit(b), None).await.unwrap();
    assert_eq!((done.fields, done.version), (vec!["model", "env"], None));
    let env = json!({"MAX_THINKING_TOKENS": "2000", "MY_SETTING": "hidden-value"});
    for (tok, leased) in [("ed-t1", id), ("ed-t2", "")] {
        let (url, model, got, key) = turns.run(tok, leased).await;
        assert_eq!(url, "https://old.example.com");
        assert_eq!((model.as_deref(), got), (Some("m-2"), env.clone()));
        assert_eq!(key, "key-one", "{tok}");
    }

    // 주소는 키를 같이 넣어야 바뀌고(경로만 달라도), 모르는 이름의 옛 값은 따라가지 않는다. 거절되면 다른 칸도 그대로다.
    for (b, key) in [
        (
            json!({"baseUrl": "https://new.example.com", "model": "m-3"}),
            None,
        ),
        (
            json!({"baseUrl": "https://old.example.com/v2", "env": {}}),
            None,
        ),
        (
            json!({"baseUrl": "https://new.example.com", "model": "m-3"}),
            Some(&b"key-two"[..]),
        ),
    ] {
        let got = ed::edit(&st, &me, &s, id, &edit(b), key).await;
        match key {
            None => assert!(matches!(got, Err(ed::EditError::ValueRequired))),
            Some(_) => assert!(matches!(got, Err(ed::EditError::EnvValueRequired))),
        }
    }
    let (url, model, got, key) = turns.run("ed-t3", id).await;
    assert_eq!(
        (url.as_str(), model.as_deref()),
        ("https://old.example.com", Some("m-2"))
    );
    assert!(got == env && key == "key-one");
    // 옛 주소에서 모델 목록을 못 받은 까닭은 주소를 바꿀 때만 지운다.
    harkroom_server::core::exec_key_models::enable();
    run(
        &pool,
        "insert into exec_key_models (credential_id, failed_code, failed_at) values ($1::uuid, 'timeout', now())",
        &[id],
    )
    .await;
    let failed = "select count(*) from exec_key_models where credential_id = $1::uuid and failed_code is not null and failed_at is not null";
    ed::edit(&st, &me, &s, id, &edit(json!({"model": "m-2b"})), None)
        .await
        .unwrap();
    assert_eq!(count(&pool, failed, &[id]).await, 1);
    let b = json!({"baseUrl": "https://new.example.com", "model": null, "env": {"MAX_THINKING_TOKENS": null}});
    ed::edit(&st, &me, &s, id, &edit(b), Some(b"key-two"))
        .await
        .unwrap();
    assert_eq!(count(&pool, failed, &[id]).await, 0);
    for (tok, leased) in [("ed-t4", id), ("ed-t4b", "")] {
        let (url, model, got, key) = turns.run(tok, leased).await;
        assert_eq!((url.as_str(), model), ("https://new.example.com", None));
        assert_eq!(got, json!({"MAX_THINKING_TOKENS": "2000"}));
        assert_eq!(key, "key-two", "{tok}");
    }
    let name = one(
        &pool,
        "select name from exec_credential where id = $1::uuid",
        &[id],
    )
    .await;
    assert!(name.contains("new.example.com"), "{name}");

    // 공식 주소로는 못 바꾼다 — 종류가 달라진다.
    let b = json!({"baseUrl": "https://api.anthropic.com"});
    assert!(matches!(
        ed::edit(&st, &me, &s, id, &edit(b), Some(b"k")).await,
        Err(ed::EditError::Combo(ComboError::Invalid("baseUrl")))
    ));

    // 남의 키는 관리자도 못 읽고 못 고친다. 관리자가 아니게 된 주인은 설정을 못 고친다. PAT 도 안 된다.
    let pat = Auth {
        via: Some(Via::Pat),
        ..Auth::default()
    };
    let member = person(&owner, "member");
    assert!(matches!(
        ed::read(&st, &them, &s, id).await,
        Err(ComboError::Forbidden)
    ));
    for (who, auth) in [(&them, &s), (&member, &s), (&me, &pat)] {
        for b in [
            json!({"model": "x"}),
            json!({"baseUrl": "https://x.example.com"}),
            json!({"env": {"DISABLE_TELEMETRY": "1"}}),
        ] {
            assert!(matches!(
                ed::edit(&st, who, auth, id, &edit(b), Some(b"k")).await,
                Err(ed::EditError::Combo(ComboError::Forbidden))
            ));
        }
    }
    assert_eq!(turns.run("ed-t5", id).await.3, "key-two");

    // 넣은 키의 연결은 이 길로만 고친다 — 키 연결 길은 만들지도 고치지도 못한다.
    use harkroom_server::core::exec_combo as ec;
    let link = one(
        &pool,
        "select key_link_id::text from exec_credential where id = $1::uuid",
        &[id],
    )
    .await;
    let plain = one(
        &pool,
        "insert into secret(name, kind, owner_account_id) values ('ed-plain', 'text', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let input = |sid: &str| {
        ec::KeyLinkInput::parse(
            &json!({"name": "ed-l", "baseUrl": "https://x.example.com", "secretId": sid}),
        )
        .unwrap()
    };
    assert!(matches!(
        ec::create_key_link(&pool, &me, &s, &input(&secret)).await,
        Err(ComboError::Forbidden)
    ));
    let own = ec::create_key_link(&pool, &me, &s, &input(&plain))
        .await
        .unwrap();
    for (link, sid) in [(&link, &secret), (&link, &plain), (&own, &secret)] {
        assert!(matches!(
            ec::update_key_link(&pool, &me, &s, link, &input(sid)).await,
            Err(ComboError::Forbidden)
        ));
    }
    ec::update_key_link(&pool, &me, &s, &own, &input(&plain))
        .await
        .unwrap();

    // 연결·순서·부여는 처음 그대로다.
    assert_eq!(one(&pool, ORDER, &[&bot]).await, order);
    assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 1);
}

/// 키마다 claude 명령을 고치고 되돌린다 — auto 를 켤 때만 키를 다시 받고, 되돌려도 추가 env 는 남는다. 두 턴 길이 같은 명령을 받는다.
#[tokio::test]
async fn the_command_of_a_key_can_be_edited_and_reset() {
    let Some(pool) = db().await else { return };
    harness_on();
    kc::enable();
    let st = edit_state(&pool).await;
    let owner = human(&pool, "ec-owner").await;
    let other = human(&pool, "ec-other").await;
    let bot = agent(&pool, "ec-bot", &owner, "claude-code").await;
    let (me, them, s) = (person(&owner, "admin"), person(&other, "admin"), session());
    let custom = json!({"baseUrl": "https://a.example.com", "value": "k", "model": "m-1", "agentIds": [bot.clone()]});
    let (e, _) = enter(&pool, &me, custom).await.unwrap();
    let id = e.credential_id.as_str();
    // 넣을 때 쓴 키는 시험용 봉인이라 턴이 열지 못한다 — 진짜 봉인으로 바꾼다.
    let b = ed::parse(&json!({"env": {"MAX_THINKING_TOKENS": "1000"}})).unwrap();
    ed::edit(&st, &me, &s, id, &b, Some(b"k1")).await.unwrap();
    let turns = Turns::new(&pool, &owner, &bot, "ec-turn").await;
    const COMMAND: &str = "select coalesce(k.command::text, '-') from exec_credential c join exec_key_link k on k.id = c.key_link_id where c.id = $1::uuid";
    let edit = |b: Value| ed::parse(&b).unwrap();
    let code = |r: Result<ed::Edited, ed::EditError>| match r {
        Ok(_) => "ok",
        Err(ed::EditError::Command(e)) => e.code(),
        Err(ed::EditError::ValueRequired) => "key_required",
        Err(ed::EditError::Combo(ComboError::Forbidden)) => "forbidden",
        Err(e) => panic!("{e:?}"),
    };

    // 고치지 않은 키의 턴에는 명령이 없다.
    assert_eq!(turns.command("ec-t0", id).await, Value::Null);

    // 추가 인자만이면 키 없이 된다. auto 는 키를 다시 받고, 거절되면 그대로다.
    let args = json!({"command": {"args": ["--verbose"]}});
    let done = ed::edit(&st, &me, &s, id, &edit(args), None).await.unwrap();
    assert_eq!((done.fields, done.version), (vec!["command"], None));
    let auto = json!({"command": {"permissionMode": "auto", "args": ["--tools", "Read,Bash"]}});
    let before = one(&pool, COMMAND, &[id]).await;
    let r = ed::edit(&st, &me, &s, id, &edit(auto.clone()), None).await;
    assert_eq!(code(r), "key_required");
    assert_eq!(one(&pool, COMMAND, &[id]).await, before);
    let r = ed::edit(&st, &me, &s, id, &edit(auto.clone()), Some(b"k2")).await;
    assert_eq!(r.unwrap().fields, ["command", "value"]);
    let want = json!({"permissionMode": "auto", "args": ["--tools=Read,Bash"]});
    for (tok, leased) in [("ec-t1", id), ("ec-t1b", "")] {
        assert_eq!(turns.command(tok, leased).await, want, "{tok}");
    }
    let got = ed::read(&st, &me, &s, id).await.unwrap();
    assert_eq!(
        (&got["command"], &got["keyIsolation"]),
        (&want, &json!(false))
    );
    // 이미 auto 인 키의 다른 칸은 키 없이 고친다. 모델을 비우면 명령이 막히므로 거절한다.
    let b = json!({"env": {"MAX_THINKING_TOKENS": "2000"}});
    assert_eq!(code(ed::edit(&st, &me, &s, id, &edit(b), None).await), "ok");
    let b = json!({"model": null});
    let r = ed::edit(&st, &me, &s, id, &edit(b), None).await;
    assert_eq!(code(r), "command_auto_model");
    let b = json!({"env": {"CLAUDE_CODE_SUBPROCESS_ENV_SCRUB": "1"}});
    let r = ed::edit(&st, &me, &s, id, &edit(b), Some(b"k2")).await;
    assert_eq!(code(r), "command_auto_isolation");
    let b = json!({"env": {"CLAUDE_CODE_PERMISSION_MODE": "x"}});
    let r = ed::edit(&st, &me, &s, id, &edit(b), Some(b"k2")).await;
    assert_eq!(code(r), "command_bypass_refused");

    // 남·관리자가 아닌 주인·PAT 는 못 고친다.
    let pat = Auth {
        via: Some(Via::Pat),
        ..Auth::default()
    };
    let member = person(&owner, "member");
    for (who, auth) in [(&them, &s), (&member, &s), (&me, &pat)] {
        for b in [auto.clone(), json!({"command": null})] {
            let r = ed::edit(&st, who, auth, id, &edit(b), Some(b"k")).await;
            assert_eq!(code(r), "forbidden");
        }
    }
    assert_eq!(turns.command("ec-t2", id).await, want);

    // 되돌리면 명령만 지워지고 추가 env 는 남는다.
    let r = ed::edit(&st, &me, &s, id, &edit(json!({"command": null})), None).await;
    assert_eq!(r.unwrap().fields, ["command"]);
    assert_eq!(one(&pool, COMMAND, &[id]).await, "-");
    assert_eq!(turns.command("ec-t3", id).await, Value::Null);
    let got = ed::read(&st, &me, &s, id).await.unwrap();
    assert_eq!(got["envNames"], json!(["MAX_THINKING_TOKENS"]));
    assert_eq!(got["keyIsolation"], true);

    // 규칙에 어긋난 글이 저장돼 있으면 까닭이 보이고 되돌릴 수 있다.
    run(
        &pool,
        "update exec_key_link k set command = '{\"permissionMode\":\"plan\"}'::jsonb from exec_credential c where c.key_link_id = k.id and c.id = $1::uuid",
        &[id],
    )
    .await;
    let got = ed::read(&st, &me, &s, id).await.unwrap();
    assert_eq!(got["commandProblem"]["code"], "command_mode_unsupported");
    let r = ed::edit(&st, &me, &s, id, &edit(json!({"command": null})), None).await;
    assert_eq!(code(r), "ok");

    // 공급자 표의 키에는 명령 칸이 없다.
    let official = json!({"provider": "anthropic", "value": "k", "agentIds": [bot.clone()]});
    let (e, _) = enter(&pool, &me, official).await.unwrap();
    let id = e.credential_id.as_str();
    assert!(matches!(
        ed::edit(&st, &me, &s, id, &edit(auto), Some(b"k")).await,
        Err(ed::EditError::Combo(ComboError::Invalid("provider")))
    ));
    let got = ed::read(&st, &me, &s, id).await.unwrap();
    assert_eq!(got["commandRules"], Value::Null);
}

/// 턴이 주소를 읽은 뒤 키를 꺼내기 전에 둘이 함께 바뀌어도, 새 키가 옛 주소와 짝지어 나가지 않는다 — 두 턴 길 모두.
#[tokio::test]
async fn a_turn_never_pairs_a_new_key_with_the_old_address() {
    let Some(pool) = db().await else { return };
    harness_on();
    kc::enable();
    let st = edit_state(&pool).await;
    let owner = human(&pool, "er-owner").await;
    let bot = agent(&pool, "er-bot", &owner, "claude-code").await;
    let (me, s) = (person(&owner, "admin"), session());
    let custom = json!({"baseUrl": "https://a.example.com", "value": "k", "model": "m", "agentIds": [bot.clone()]});
    let (e, secret) = enter(&pool, &me, custom).await.unwrap();
    let id = e.credential_id.as_str();
    let turns = std::sync::Arc::new(Turns::new(&pool, &owner, &bot, "er-turn").await);
    const SEAL_OF: &str =
        "select sealed from secret_version where secret_id = $1::uuid and version = $2::int";
    let to = |url: &str| ed::parse(&json!({ "baseUrl": url })).unwrap();
    for (n, leased) in [("chosen", ""), ("leased", id)] {
        // 두 상태를 진짜로 만들어 둔다: (a, 키 하나) → (b, 키 둘). 그 뒤 앞 상태로 되돌려 놓고 턴 도중에 뒤 상태로 넘긴다.
        ed::edit(
            &st,
            &me,
            &s,
            id,
            &to("https://a.example.com/x"),
            Some(b"key-a"),
        )
        .await
        .unwrap();
        let a = ed::edit(
            &st,
            &me,
            &s,
            id,
            &to("https://a.example.com"),
            Some(b"key-a"),
        )
        .await
        .unwrap()
        .version
        .unwrap()
        .to_string();
        let seal_a = one(&pool, SEAL_OF, &[&secret, &a]).await;
        let b = ed::edit(
            &st,
            &me,
            &s,
            id,
            &to("https://b.example.com"),
            Some(b"key-b"),
        )
        .await
        .unwrap()
        .version
        .unwrap()
        .to_string();
        let set = "update exec_key_link set base_url = $2 where secret_id = $1::uuid";
        let live = "update secret_version set sealed = $3, revoked_at = null where secret_id = $1::uuid and version = $2::int";
        let off = "update secret_version set revoked_at = now() where secret_id = $1::uuid and version = $2::int";
        let on = "update secret_version set revoked_at = null where secret_id = $1::uuid and version = $2::int";
        run(&pool, set, &[&secret, "https://a.example.com"]).await;
        run(&pool, off, &[&secret, &b]).await;
        run(&pool, live, &[&secret, &a, &seal_a]).await;

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("lock table secret_version in access exclusive mode")
            .execute(&mut *tx)
            .await
            .unwrap();
        let (t, tok, line) = (turns.clone(), format!("er-{n}"), leased.to_owned());
        let turn = tokio::spawn(async move { t.run(&tok, &line).await });
        // 턴이 주소를 읽고 키를 꺼내려고 기다릴 때까지.
        let waiting = "select count(*) from pg_locks where relation = 'secret_version'::regclass and not granted";
        for i in 0.. {
            let w: i64 = sqlx::query_scalar(waiting).fetch_one(&pool).await.unwrap();
            if w > 0 {
                break;
            }
            assert!(i < 200, "{n}: the turn never reached the key");
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        for (sql, arg) in [
            (set, "https://b.example.com"),
            (off, a.as_str()),
            (on, b.as_str()),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(&secret)
                .bind(arg)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let (url, _, _, key) = turn.await.unwrap();
        assert_eq!(url, "https://b.example.com", "{n}");
        assert_eq!(key, "key-b", "{n}");
    }
}

/// HTTP 답(성공·거절)과 감사 줄에 키·env 값이 없다. 감사에는 바뀐 칸 이름과 판 번호만 남는다.
#[tokio::test]
async fn answers_and_audit_of_an_edit_carry_no_values() {
    use axum::extract::{Path, State};
    use harkroom_server::auth::RequireAccount;
    let Some(pool) = db().await else { return };
    let st = std::sync::Arc::new(edit_state(&pool).await);
    let owner = human(&pool, "ea-owner").await;
    let me = person(&owner, "admin");
    let custom = json!({"baseUrl": "https://old.example.com", "value": "k"});
    let (e, _) = enter(&pool, &me, custom).await.unwrap();
    let id = e.credential_id;
    let who = || RequireAccount(me.clone(), session());
    async fn answer(r: axum::response::Response) -> (u16, String) {
        let code = r.status().as_u16();
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (code, String::from_utf8(body.to_vec()).unwrap())
    }
    let env = json!({"MY_SETTING": "hidden-env"});
    for (body, code, want) in [
        (json!({"env": env}), 400, "key_required"),
        (json!({"env": env, "value": "hidden-key"}), 200, &id),
        (
            json!({"baseUrl": "https://new.example.com", "value": "hidden-key"}),
            400,
            "env_required",
        ),
        (
            json!({"env": {"MY=SETTING": "hidden-env"}, "value": "hidden-key"}),
            400,
            "env",
        ),
        (json!({"value": "hidden-key\nhidden-key"}), 400, "value"),
    ] {
        let (parts, ()) = axum::http::Request::new(()).into_parts();
        let raw = axum::body::Bytes::from(body.to_string());
        let r = ed::edit_route(State(st.clone()), who(), Path(id.clone()), parts, raw).await;
        let (got, text) = answer(r).await;
        assert_eq!(got, code, "{text}");
        assert!(text.contains(want) && !text.contains("hidden"), "{text}");
    }
    let r = ed::read_route(State(st.clone()), who(), Path(id.clone())).await;
    let (code, text) = answer(r).await;
    assert_eq!(code, 200, "{text}");
    assert!(
        text.contains("MY_SETTING") && !text.contains("hidden"),
        "{text}"
    );
    let audit = one(
        &pool,
        "select string_agg(detail::text, '|') from audit_log where action = 'exec.key.edited' and target = $1",
        &[&id],
    )
    .await;
    let detail: Value = serde_json::from_str(&audit).unwrap();
    assert_eq!(
        detail,
        json!({"credentialId": id, "fields": ["env", "value"], "version": 2})
    );
}

#[tokio::test]
async fn a_provider_key_has_only_its_value_to_change() {
    let Some(pool) = db().await else { return };
    let st = edit_state(&pool).await;
    let owner = human(&pool, "ed-prov").await;
    let (me, s) = (person(&owner, "admin"), session());
    let (e, _) = enter(&pool, &me, json!({"provider": "openai", "value": "k"}))
        .await
        .unwrap();
    let id = e.credential_id.as_str();
    assert_eq!(
        ed::read(&st, &me, &s, id).await.unwrap()["custom"],
        json!(false)
    );
    for b in [
        json!({"model": "m"}),
        json!({"baseUrl": "https://x.example.com"}),
    ] {
        assert!(matches!(
            ed::edit(&st, &me, &s, id, &ed::parse(&b).unwrap(), Some(b"k")).await,
            Err(ed::EditError::Combo(ComboError::Invalid("provider")))
        ));
    }
    let done = ed::edit(&st, &me, &s, id, &ed::Edit::default(), Some(b"k2"))
        .await
        .unwrap();
    assert_eq!((done.fields, done.version), (vec!["value"], Some(2)));
}
