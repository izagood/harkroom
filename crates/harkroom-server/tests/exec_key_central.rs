//! 키를 한곳에서 넣고 다루기(`core/exec_key_central.rs`)를 실제 스키마에서 본다: 에이전트 없이 저장, 마지막 목록에서 빠져도 남기,
//! 나중에 주기·값 바꾸기·지우기, 줄 때 멈출 비밀 허락 수(실제로 준 결과와 견준다), 비밀 목록의 연결 이름, 풀의 전체 계정 수.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::cred_tier;
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_credential as xc;
use harkroom_server::core::exec_key_central as kc;
use harkroom_server::core::exec_key_enter as ke;
use harkroom_server::core::exec_key_remove as rm;
use harkroom_server::core::exec_key_replace as rp;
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
    let g = kc::give(&pool, &me, &s, id, &bot).await.unwrap();
    assert!(!g.already && g.new_harness.is_none() && g.suspended == 0);
    assert!(kc::give(&pool, &me, &s, id, &bot).await.unwrap().already);
    assert_eq!(count(&pool, GRANT_OF, &[&secret, &bot]).await, 1);

    // 남의 키·남의 에이전트는 못 다룬다(관리자도).
    for (who, agent_id) in [(&them, &theirs), (&them, &bot), (&me, &theirs)] {
        assert!(matches!(
            kc::give(&pool, who, &s, id, agent_id).await,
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
    kc::give(&pool, &me, &s, id, &bot).await.unwrap();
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
            let g = kc::give(&pool, &me, &s, &e.credential_id, bot)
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
