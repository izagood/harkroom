//! CR1 — 실행 자격 줄·에이전트 허용 목록·「설정함」 표지의 쓰기 권한과 표 제약을 실제 스키마에서 본다
//! (`core/exec_credential.rs`, migration 205). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_combo::{self as ec, ComboError, KeyLinkInput};
use harkroom_server::core::exec_credential::{self as xc, CredentialInput};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str, role: &str) -> Account {
    let is_admin = matches!(role, "owner" | "admin");
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, $4) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .bind(is_admin)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin,
        role: role.into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent", "member").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

async fn secret(pool: &PgPool, name: &str, owner: &Account) -> String {
    sqlx::query_scalar(
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
    )
    .bind(name)
    .bind(&owner.id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn operator(pool: &PgPool, name: &str, owner: &Account) -> String {
    sqlx::query_scalar(
        "insert into operator (owner_account_id, name, token_hash) values ($1::uuid, $2, $2) returning id::text",
    )
    .bind(&owner.id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 그 에이전트를 그 기기에 배정한다(에이전트당 한 줄 — 있으면 옮긴다).
async fn assign(pool: &PgPool, agent: &Account, operator_id: &str, by: &Account) {
    sqlx::query("delete from agent_assignment where agent_id = $1::uuid")
        .bind(&agent.id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
    )
    .bind(&agent.id)
    .bind(operator_id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
}

fn session() -> Auth {
    Auth {
        via: Some(Via::Session),
        ..Auth::default()
    }
}

fn key_input(name: &str, link: &str) -> CredentialInput {
    CredentialInput::parse(&json!({
        "name": name, "kind": "key", "keyLinkId": link, "harnesses": ["claude-code", "codex"]
    }))
    .unwrap()
}

fn pool_input(name: &str, operator_id: &str, harness: &str, pool_name: &str) -> CredentialInput {
    CredentialInput::parse(&json!({
        "name": name, "kind": "pool", "operatorId": operator_id, "harness": harness, "poolName": pool_name
    }))
    .unwrap()
}

fn by_name<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    rows.iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no row {name}"))
}

async fn local_id(pool: &PgPool) -> String {
    sqlx::query_scalar("select id::text from exec_credential where kind = 'local'")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn exec_credential_writes_and_permissions() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let admin = mk(&pool, "xr-admin", "human", "admin").await;
    let admin2 = mk(&pool, "xr-admin2", "human", "admin").await;
    let member = mk(&pool, "xr-member", "human", "member").await;
    let bot = agent(&pool, "xr-bot", &member).await;
    let admin_key = secret(&pool, "xr-admin-key", &admin).await;
    let link = ec::create_key_link(
        &pool,
        &admin,
        &s,
        &KeyLinkInput::parse(&json!({
            "name": "xr-link", "baseUrl": "https://api.example.com/v1", "secretId": admin_key
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let member_op = operator(&pool, "xr-member-op", &member).await;
    let admin_op = operator(&pool, "xr-admin-op", &admin).await;

    // ① 심어 둔 로컬 줄은 하나뿐이고, 더 만들 수 없다(표 제약).
    let local = local_id(&pool).await;
    assert!(
        sqlx::query("insert into exec_credential(name, kind) values ('xr-local-2', 'local')")
            .execute(&pool)
            .await
            .is_err()
    );

    // ② 키 줄 — 그 비밀의 소유자인 관리자만 만든다. 다른 관리자·일반 사람·에이전트·오퍼레이터 토큰은 거절.
    assert!(matches!(
        xc::create_credential(&pool, &admin2, &s, &key_input("xr-key", &link)).await,
        Err(ComboError::Forbidden)
    ));
    assert!(matches!(
        xc::create_credential(&pool, &member, &s, &key_input("xr-key", &link)).await,
        Err(ComboError::Forbidden)
    ));
    assert!(matches!(
        xc::create_credential(&pool, &bot, &s, &key_input("xr-key", &link)).await,
        Err(ComboError::Forbidden)
    ));
    let via_operator = Auth {
        via: Some(Via::Operator),
        ..Auth::default()
    };
    assert!(matches!(
        xc::create_credential(&pool, &admin, &via_operator, &key_input("xr-key", &link)).await,
        Err(ComboError::Forbidden)
    ));
    let key = xc::create_credential(&pool, &admin, &s, &key_input("xr-key", &link))
        .await
        .unwrap();
    // 같은 키 연결로 줄을 하나 더 만들 수 없다.
    assert!(matches!(
        xc::create_credential(&pool, &admin, &s, &key_input("xr-key-2", &link)).await,
        Err(ComboError::Conflict)
    ));
    // 자격 줄이 쓰는 키 연결은 지울 수 없다.
    assert!(matches!(
        ec::delete_key_link(&pool, &admin, &s, &link).await,
        Err(ComboError::Conflict)
    ));

    // ③ 풀 줄 — 그 오퍼레이터의 소유자만 만든다. 관리자라도 남의 기기 풀은 못 만든다.
    assert!(matches!(
        xc::create_credential(
            &pool,
            &admin,
            &s,
            &pool_input("xr-pool", &member_op, "claude-code", "main")
        )
        .await,
        Err(ComboError::Forbidden)
    ));
    let pool_cred = xc::create_credential(
        &pool,
        &member,
        &s,
        &pool_input("xr-pool", &member_op, "claude-code", "main"),
    )
    .await
    .unwrap();
    // 같은 이름의 풀이라도 기기가 다르면 다른 줄이다. 같은 (기기, 하네스, 이름)은 겹친다.
    let admin_pool = xc::create_credential(
        &pool,
        &admin,
        &s,
        &pool_input("xr-pool-admin", &admin_op, "claude-code", "main"),
    )
    .await
    .unwrap();
    assert_ne!(pool_cred, admin_pool);
    assert!(matches!(
        xc::create_credential(
            &pool,
            &member,
            &s,
            &pool_input("xr-pool-dup", &member_op, "claude-code", "main")
        )
        .await,
        Err(ComboError::Conflict)
    ));
    // 폐기된 오퍼레이터에는 못 만든다.
    let dead_op = operator(&pool, "xr-dead-op", &member).await;
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&dead_op)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        xc::create_credential(
            &pool,
            &member,
            &s,
            &pool_input("xr-pool-dead", &dead_op, "claude-code", "main")
        )
        .await,
        Err(ComboError::Forbidden)
    ));

    // ④ 목록 — 풀 이름·오퍼레이터 id 는 그 기기 소유자와 관리자에게만 실린다.
    let outsider = mk(&pool, "xr-outsider", "human", "member").await;
    let seen = xc::list_credentials(&pool, &outsider, &s).await.unwrap();
    let row = by_name(&seen, "xr-pool");
    assert_eq!(row["kind"], "pool");
    assert_eq!(row["poolName"], Value::Null);
    assert_eq!(row["operatorId"], Value::Null);
    let seen = xc::list_credentials(&pool, &member, &s).await.unwrap();
    assert_eq!(by_name(&seen, "xr-pool")["poolName"], "main");
    assert_eq!(by_name(&seen, "xr-pool-admin")["poolName"], Value::Null);
    let seen = xc::list_credentials(&pool, &admin, &s).await.unwrap();
    assert_eq!(by_name(&seen, "xr-pool")["poolName"], "main");
    assert_eq!(by_name(&seen, "xr-key")["usable"], true);
    assert_eq!(by_name(&seen, "local")["kind"], "local");
    assert!(xc::list_credentials(&pool, &bot, &s).await.is_err());

    // ⑤ 허용 목록 — 에이전트 소유자만. 처음에는 「설정 안 함」이다.
    let (configured, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert!(!configured && rows.is_empty());
    assert_eq!(xc::empty_list(configured), xc::EmptyList::Local);
    assert!(matches!(
        xc::allow_add(&pool, &admin, &s, &bot.id, &key).await,
        Err(ComboError::Forbidden)
    ));
    // 거절된 넣기는 표지를 세우지 않는다.
    let (configured, _) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert!(!configured);
    xc::allow_add(&pool, &member, &s, &bot.id, &key)
        .await
        .unwrap();
    // 한 번도 설정하지 않은 에이전트의 첫 넣기 — 그때까지 돌던 로컬 줄이 맨 앞(기본)에 같이 들어가고 새 줄은 그 뒤에 선다.
    let (configured, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert!(configured);
    let seeded: Vec<(String, i64, bool)> = rows
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_owned(),
                r["position"].as_i64().unwrap(),
                r["isDefault"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seeded,
        vec![(local.clone(), 0, true), (key.clone(), 1, false)]
    );
    // 기본 줄을 빼면 남은 맨 앞 줄이 기본이 된다. 로컬은 다시 안 들어온다.
    xc::allow_remove(&pool, &member, &s, &bot.id, &local)
        .await
        .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["isDefault"], true);
    // 풀 줄은 그 에이전트가 배정된 기기의 것만 넣는다 — 배정 전이거나 다른 기기에 배정돼 있으면
    // 둘 다 내 것이라 PoolNotOnDevice. 에이전트 주인이 아닌 사람에게는 같은 상황도 Forbidden 이다.
    assert!(matches!(
        xc::allow_add(&pool, &member, &s, &bot.id, &pool_cred).await,
        Err(ComboError::PoolNotOnDevice)
    ));
    assert!(matches!(
        xc::allow_add(&pool, &admin, &s, &bot.id, &pool_cred).await,
        Err(ComboError::Forbidden)
    ));
    let spare_op = operator(&pool, "xr-spare-op", &member).await;
    assign(&pool, &bot, &spare_op, &member).await;
    assert!(matches!(
        xc::allow_add(&pool, &member, &s, &bot.id, &pool_cred).await,
        Err(ComboError::PoolNotOnDevice)
    ));
    assign(&pool, &bot, &member_op, &member).await;
    xc::allow_add(&pool, &member, &s, &bot.id, &pool_cred)
        .await
        .unwrap();
    xc::allow_add(&pool, &member, &s, &bot.id, &pool_cred)
        .await
        .unwrap();
    let (configured, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert!(configured);
    assert_eq!(rows.len(), 2);
    assert_eq!(by_name(&rows, "xr-pool")["usable"], true);
    // 기본이 비어 있던 목록 — 넣은 줄이 아니라 맨 앞 줄(키)이 기본이 됐다. 거절된 넣기들은 아무것도 바꾸지 않았다.
    assert_eq!(by_name(&rows, "xr-key")["isDefault"], true);
    assert_eq!(by_name(&rows, "xr-pool")["isDefault"], false);
    // 배정이 다른 기기로 옮겨 가면 남은 풀 줄은 못 쓰는 줄로 보인다(줄은 남는다). 돌아오면 다시 쓸 수 있다.
    assign(&pool, &bot, &spare_op, &member).await;
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(by_name(&rows, "xr-pool")["usable"], false);
    assert_eq!(by_name(&rows, "xr-key")["usable"], true);
    assign(&pool, &bot, &member_op, &member).await;

    // ⑥ 기본 — 허용 목록에 있는 줄만, 에이전트당 하나.
    assert!(matches!(
        xc::set_default(&pool, &member, &s, &bot.id, &local).await,
        Err(ComboError::Forbidden)
    ));
    xc::set_default(&pool, &member, &s, &bot.id, &key)
        .await
        .unwrap();
    xc::set_default(&pool, &member, &s, &bot.id, &pool_cred)
        .await
        .unwrap();
    let defaults: Vec<String> = sqlx::query_scalar(
        "select credential_id::text from agent_exec_credential where agent_id = $1::uuid and is_default",
    )
    .bind(&bot.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(defaults, vec![pool_cred.clone()]);
    assert!(matches!(
        xc::set_default(&pool, &admin, &s, &bot.id, &key).await,
        Err(ComboError::Forbidden)
    ));

    // ⑥′ 순서 — 넣은 줄은 맨 뒤에 서고, 기본으로 정한 줄이 맨 앞(0)이다. 목록은 그 순서로 나온다.
    let order = |rows: &[Value]| -> Vec<(String, i64, bool)> {
        rows.iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["position"].as_i64().unwrap(),
                    r["isDefault"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![(pool_cred.clone(), 0, true), (key.clone(), 1, false)]
    );
    // 순서를 통째로 바꾸면 맨 앞 줄이 기본이 된다(기본은 여전히 하나).
    xc::set_order(
        &pool,
        &member,
        &s,
        &bot.id,
        &[key.clone(), pool_cred.clone()],
    )
    .await
    .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![(key.clone(), 0, true), (pool_cred.clone(), 1, false)]
    );
    // 목록의 줄 전부가 아니면(빠짐·목록 밖 줄) 거절하고 아무것도 바꾸지 않는다.
    for bad in [vec![key.clone()], vec![key.clone(), local.clone()]] {
        assert!(matches!(
            xc::set_order(&pool, &member, &s, &bot.id, &bad).await,
            Err(ComboError::Invalid("credentialIds"))
        ));
    }
    // 소유자가 아닌 사람(관리자여도)은 못 바꾼다.
    assert!(matches!(
        xc::set_order(
            &pool,
            &admin,
            &s,
            &bot.id,
            &[pool_cred.clone(), key.clone()]
        )
        .await,
        Err(ComboError::Forbidden)
    ));
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![(key.clone(), 0, true), (pool_cred.clone(), 1, false)]
    );
    // 기본 정하기는 그 줄을 맨 앞으로 옮긴다 — 뒤 시험이 기대는 상태(풀 줄이 기본)로 되돌린다.
    xc::set_default(&pool, &member, &s, &bot.id, &pool_cred)
        .await
        .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![(pool_cred.clone(), 0, true), (key.clone(), 1, false)]
    );

    // ⑦ 못 쓰는 줄은 목록에 남고 `usable: false` 다 — 비밀이 지워진 키 줄, 폐기된 오퍼레이터의 풀 줄.
    sqlx::query("delete from secret where id = $1::uuid")
        .bind(&admin_key)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&member_op)
        .execute(&pool)
        .await
        .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(by_name(&rows, "xr-key")["usable"], false);
    assert_eq!(by_name(&rows, "xr-pool")["usable"], false);

    // ⑧ 지우기 — 로컬은 아무도 못 지운다. 풀 줄은 남이 못 지운다. 줄이 지워져 목록이 비어도 표지는 남는다(막음).
    assert!(matches!(
        xc::delete_credential(&pool, &admin, &s, &local).await,
        Err(ComboError::Forbidden)
    ));
    assert!(matches!(
        xc::delete_credential(&pool, &outsider, &s, &pool_cred).await,
        Err(ComboError::Forbidden)
    ));
    assert!(matches!(
        xc::delete_credential(&pool, &member, &s, &key).await,
        Err(ComboError::Forbidden)
    ));
    // 비밀이 지워진 키 줄은 관리자 누구나 치운다. 지운 줄이 기본이었으면 남은 맨 앞 줄이 기본이 된다.
    xc::set_default(&pool, &member, &s, &bot.id, &key)
        .await
        .unwrap();
    xc::delete_credential(&pool, &admin2, &s, &key)
        .await
        .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], pool_cred.as_str());
    assert_eq!(rows[0]["isDefault"], true);
    xc::delete_credential(&pool, &member, &s, &pool_cred)
        .await
        .unwrap();
    let (configured, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert!(rows.is_empty());
    assert!(configured, "cascade 로 비어도 「설정함」은 남는다");
    assert_eq!(xc::empty_list(configured), xc::EmptyList::Blocked);

    // ⑨ 로컬을 명시해 넣으면 다시 돌 수 있는 줄이 생긴다.
    xc::allow_add(&pool, &member, &s, &bot.id, &local)
        .await
        .unwrap();
    let (_, rows) = xc::list_allowed(&pool, &member, &s, &bot.id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["kind"], "local");
    assert_eq!(rows[0]["usable"], true);
    // 설정했다가 비운 목록에 넣는 첫 줄도 기본이 된다.
    assert_eq!(rows[0]["isDefault"], true);
    xc::allow_remove(&pool, &member, &s, &bot.id, &local)
        .await
        .unwrap();
    assert!(matches!(
        xc::allow_remove(&pool, &member, &s, &bot.id, &local).await,
        Err(ComboError::Forbidden)
    ));

    // ⑩ 오퍼레이터 줄이 지워지면 풀 줄도 같이 지워진다(cascade).
    sqlx::query("delete from operator where id = $1::uuid")
        .bind(&admin_op)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        xc::delete_credential(&pool, &admin, &s, &admin_pool).await,
        Err(ComboError::NotFound)
    ));
}

/// CR4 — 오퍼레이터가 올린 풀 이름이 `pool` 줄로 선다(`core/operator_pools.rs`).
#[tokio::test]
async fn operator_reported_pools_become_pool_rows() {
    use harkroom_server::core::operator_pools as op;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let owner = mk(&pool, "xp-owner", "human", "member").await;
    let other = mk(&pool, "xp-other", "human", "member").await;
    let admin = mk(&pool, "xp-admin", "human", "admin").await;
    let dev = operator(&pool, "xp-dev", &owner).await;
    let pair = |n: &str| ("claude-code".to_string(), n.to_string());

    // 손으로 만든 줄이 이미 있는 풀은 다시 세우지 않는다.
    xc::create_credential(
        &pool,
        &owner,
        &s,
        &pool_input("xp-hand", &dev, "claude-code", "work"),
    )
    .await
    .unwrap();
    let made = op::record(
        &pool,
        &dev,
        &[pair("work"), pair("team"), pair("side")],
        op::MAX_OPERATOR_POOL_ROWS,
    )
    .await
    .unwrap();
    assert_eq!(made.len(), 2);
    // 다시 올려도 늘지 않는다.
    let again = op::record(
        &pool,
        &dev,
        &[pair("team"), pair("side")],
        op::MAX_OPERATOR_POOL_ROWS,
    )
    .await
    .unwrap();
    assert!(again.is_empty());

    // 주인·관리자에게만 풀 이름이 보이고, 줄 이름에는 풀 이름이 없다.
    let mine = |rows: Vec<Value>| -> Vec<Value> {
        rows.into_iter()
            .filter(|r| made.iter().any(|id| r["id"] == id.as_str()))
            .collect()
    };
    let seen_owner = mine(xc::list_credentials(&pool, &owner, &s).await.unwrap());
    assert_eq!(seen_owner.len(), 2);
    let mut names: Vec<&str> = seen_owner
        .iter()
        .filter_map(|r| r["poolName"].as_str())
        .collect();
    names.sort();
    assert_eq!(names, vec!["side", "team"]);
    for r in &seen_owner {
        assert_eq!(r["kind"], "pool");
        assert_eq!(r["usable"], true);
        assert_eq!(r["operatorId"], dev.as_str());
        assert_eq!(r["harnesses"], json!(["claude-code"]));
        let row_name = r["name"].as_str().unwrap();
        assert!(row_name.starts_with("claude-code pool "), "{row_name}");
        assert!(!row_name.contains("team") && !row_name.contains("side"));
    }
    for r in mine(xc::list_credentials(&pool, &other, &s).await.unwrap()) {
        assert!(r["poolName"].is_null() && r["operatorId"].is_null());
    }
    assert!(
        mine(xc::list_credentials(&pool, &admin, &s).await.unwrap())
            .iter()
            .all(|r| r["poolName"].is_string())
    );
    let by: Vec<String> = sqlx::query_scalar(
        "select created_by::text from exec_credential where id = any($1::uuid[])",
    )
    .bind(&made)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(by.iter().all(|b| b == &owner.id));

    // 올라와 선 풀 줄은 그 오퍼레이터의 주인만 허용 목록에 넣는다 — 줄이 보인다고 남의 에이전트가 쓰지 못한다.
    let own_bot = agent(&pool, "xp-own-bot", &owner).await;
    let other_bot = agent(&pool, "xp-other-bot", &other).await;
    let admin_bot = agent(&pool, "xp-admin-bot", &admin).await;
    assert!(matches!(
        xc::allow_add(&pool, &other, &s, &other_bot.id, &made[0]).await,
        Err(ComboError::Forbidden)
    ));
    assert!(matches!(
        xc::allow_add(&pool, &admin, &s, &admin_bot.id, &made[0]).await,
        Err(ComboError::Forbidden)
    ));
    // 거절된 쪽에는 「설정함」 표지도 서지 않는다(로컬로 도는 상태 그대로).
    let (configured, rows) = xc::list_allowed(&pool, &other, &s, &other_bot.id)
        .await
        .unwrap();
    assert!(!configured && rows.is_empty());
    assign(&pool, &own_bot, &dev, &owner).await;
    xc::allow_add(&pool, &owner, &s, &own_bot.id, &made[0])
        .await
        .unwrap();
    let (configured, rows) = xc::list_allowed(&pool, &owner, &s, &own_bot.id)
        .await
        .unwrap();
    // 첫 넣기라 로컬 줄이 맨 앞(기본)에 같이 들어갔다.
    assert!(configured && rows.len() == 2);
    assert_eq!(rows[0]["kind"], "local");
    assert_eq!(rows[0]["isDefault"], true);
    // 로컬 줄은 지금처럼 에이전트 주인이면 넣는다.
    xc::allow_add(&pool, &other, &s, &other_bot.id, &local_id(&pool).await)
        .await
        .unwrap();

    // 답하지 못하는 하네스·틀린 이름은 줄이 되지 않는다.
    let none = op::record(
        &pool,
        &dev,
        &[
            ("gemini".into(), "g".into()),
            ("claude-code".into(), "Bad Name".into()),
        ],
        op::MAX_OPERATOR_POOL_ROWS,
    )
    .await
    .unwrap();
    assert!(none.is_empty());

    // 상한 — 이미 가진 줄 수가 상한이면 더 세우지 않는다(손으로 만든 1 + 올린 2 = 3).
    assert!(
        op::record(&pool, &dev, &[pair("more")], 3)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        op::record(&pool, &dev, &[pair("more")], 4)
            .await
            .unwrap()
            .len(),
        1
    );

    // 폐기된 오퍼레이터·없는 오퍼레이터·uuid 가 아닌 id 에는 세우지 않는다.
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&dev)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        op::record(&pool, &dev, &[pair("late")], op::MAX_OPERATOR_POOL_ROWS)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        op::record(
            &pool,
            "00000000-0000-4000-8000-000000000000",
            &[pair("ghost")],
            op::MAX_OPERATOR_POOL_ROWS
        )
        .await
        .unwrap()
        .is_empty()
    );
    assert!(
        op::record(
            &pool,
            "not-a-uuid",
            &[pair("ghost")],
            op::MAX_OPERATOR_POOL_ROWS
        )
        .await
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn pool_row_rename_is_operator_owner_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let owner = mk(&pool, "xn-owner", "human", "member").await;
    let other = mk(&pool, "xn-other", "human", "member").await;
    let admin = mk(&pool, "xn-admin", "human", "admin").await;
    let bot = agent(&pool, "xn-bot", &owner).await;
    let dev = operator(&pool, "xn-dev", &owner).await;
    let row = xc::create_credential(
        &pool,
        &owner,
        &s,
        &pool_input("xn-auto", &dev, "claude-code", "team"),
    )
    .await
    .unwrap();
    xc::create_credential(
        &pool,
        &owner,
        &s,
        &pool_input("xn-taken", &dev, "claude-code", "side"),
    )
    .await
    .unwrap();
    assign(&pool, &bot, &dev, &owner).await;
    xc::allow_add(&pool, &owner, &s, &bot.id, &row)
        .await
        .unwrap();

    // 남·관리자·에이전트는 못 바꾼다 — 줄이 있으면 Forbidden.
    for who in [&other, &admin] {
        assert!(matches!(
            xc::rename_credential(&pool, who, &s, &row, "xn-stolen").await,
            Err(ComboError::Forbidden)
        ));
    }
    assert!(matches!(
        xc::rename_credential(&pool, &bot, &s, &row, "xn-stolen").await,
        Err(ComboError::Forbidden)
    ));
    // 로컬 줄은 주인도 못 바꾼다.
    assert!(matches!(
        xc::rename_credential(&pool, &owner, &s, &local_id(&pool).await, "xn-local").await,
        Err(ComboError::Forbidden)
    ));
    // 없는 줄 · uuid 아님.
    assert!(matches!(
        xc::rename_credential(
            &pool,
            &owner,
            &s,
            "00000000-0000-4000-8000-000000000000",
            "x"
        )
        .await,
        Err(ComboError::NotFound)
    ));
    assert!(matches!(
        xc::rename_credential(&pool, &owner, &s, "nope", "x").await,
        Err(ComboError::Invalid(_))
    ));
    // 겹치는 이름은 Conflict.
    assert!(matches!(
        xc::rename_credential(&pool, &owner, &s, &row, "xn-taken").await,
        Err(ComboError::Conflict)
    ));

    // 주인은 바꾼다 — 이름만 바뀌고 풀·허용 목록은 그대로다.
    xc::rename_credential(&pool, &owner, &s, &row, "xn-회사 풀")
        .await
        .unwrap();
    let rows = xc::list_credentials(&pool, &owner, &s).await.unwrap();
    let r = by_name(&rows, "xn-회사 풀");
    assert_eq!(r["id"], row.as_str());
    assert_eq!(r["poolName"], "team");
    assert_eq!(r["operatorId"], dev.as_str());
    let (_, allowed) = xc::list_allowed(&pool, &owner, &s, &bot.id).await.unwrap();
    assert!(allowed.iter().any(|a| a["id"] == row.as_str()));
    // 바꾼 이름이 남은 오퍼레이터가 다시 올려도 새 줄이 서지 않는다((오퍼레이터, 하네스, 풀)로 묶인다).
    let again = harkroom_server::core::operator_pools::record(
        &pool,
        &dev,
        &[("claude-code".into(), "team".into())],
        harkroom_server::core::operator_pools::MAX_OPERATOR_POOL_ROWS,
    )
    .await
    .unwrap();
    assert!(again.is_empty());
}

/// X7 — 단계(tier) 쓰기: 그 에이전트의 소유자인 사람만(관리자·남·에이전트 계정 아님) · 목록 줄 전부만 ·
/// 단계와 함께 순서(`position`)·기본을 다시 적는다(목록 순서 = 단계 순서, 맨 앞 = 기본).
#[tokio::test]
async fn tier_write_is_agent_owner_only_and_reorders() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let owner = mk(&pool, "xt-owner", "human", "member").await;
    let other = mk(&pool, "xt-other", "human", "member").await;
    let admin = mk(&pool, "xt-admin", "human", "admin").await;
    let bot = agent(&pool, "xt-bot", &owner).await;
    let dev = operator(&pool, "xt-dev", &owner).await;
    assign(&pool, &bot, &dev, &owner).await;
    let a = xc::create_credential(
        &pool,
        &owner,
        &s,
        &pool_input("xt-a", &dev, "claude-code", "a"),
    )
    .await
    .unwrap();
    let b = xc::create_credential(
        &pool,
        &owner,
        &s,
        &pool_input("xt-b", &dev, "claude-code", "b"),
    )
    .await
    .unwrap();
    // 첫 넣기는 로컬 줄을 맨 앞(0)에 같이 심는다 → [local, a, b].
    xc::allow_add_wide(&pool, &owner, &s, &bot.id, &a, false)
        .await
        .unwrap();
    xc::allow_add_wide(&pool, &owner, &s, &bot.id, &b, false)
        .await
        .unwrap();
    let local = local_id(&pool).await;

    let order = |rows: &[Value]| -> Vec<(String, i64, bool)> {
        rows.iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["position"].as_i64().unwrap(),
                    r["isDefault"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let tiers = |rows: &[Value]| -> Vec<(String, i64)> {
        rows.iter()
            .map(|r| {
                (
                    r["credentialId"].as_str().unwrap().to_owned(),
                    r["tier"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let (_, rows) = xc::list_allowed(&pool, &owner, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![
            (local.clone(), 0, true),
            (a.clone(), 1, false),
            (b.clone(), 2, false)
        ]
    );

    // ① 같은 단계에 풀 둘(1단계), 로컬은 긴급용 2단계 — 새 순서는 단계 먼저, 같은 단계 안은 지금 순서.
    let order1 = xc::set_tiers(
        &pool,
        &owner,
        &s,
        &bot.id,
        &[local.clone(), b.clone(), a.clone()],
        &[2, 1, 1],
    )
    .await
    .unwrap();
    assert_eq!(order1, vec![a.clone(), b.clone(), local.clone()]);
    let (_, rows) = xc::list_allowed(&pool, &owner, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![
            (a.clone(), 0, true),
            (b.clone(), 1, false),
            (local.clone(), 2, false)
        ]
    );
    let t = xc::list_tiers(&pool, &owner, &s, &bot.id).await.unwrap();
    assert_eq!(
        tiers(&t),
        vec![(a.clone(), 1), (b.clone(), 1), (local.clone(), 2)]
    );
    // 읽기는 그 에이전트의 소유자·관리자만(줄 상태 읽기와 같은 문, P4) — 남의 사람은 단계 배치를 못 읽는다.
    assert!(matches!(
        xc::list_tiers(&pool, &other, &s, &bot.id).await,
        Err(ComboError::Forbidden)
    ));
    assert_eq!(
        xc::list_tiers(&pool, &admin, &s, &bot.id)
            .await
            .unwrap()
            .len(),
        3
    );
    assert!(matches!(
        xc::list_tiers(&pool, &bot, &s, &bot.id).await,
        Err(ComboError::Forbidden)
    ));

    // ② 소유자가 아닌 사람(관리자여도)·에이전트 계정은 못 쓴다 — 아무것도 바뀌지 않는다.
    for who in [&admin, &other, &bot] {
        assert!(
            matches!(
                xc::set_tiers(
                    &pool,
                    who,
                    &s,
                    &bot.id,
                    &[local.clone(), a.clone(), b.clone()],
                    &[1, 2, 3]
                )
                .await,
                Err(ComboError::Forbidden)
            ),
            "{}",
            who.handle
        );
    }
    // ③ 목록 줄 전부가 아니면(빠짐·목록 밖 줄) 거절 — 그 사이 목록이 바뀐 것이다.
    for bad in [
        vec![a.clone(), b.clone()],
        vec![a.clone(), b.clone(), dev.clone()],
    ] {
        let n = bad.len();
        assert!(matches!(
            xc::set_tiers(&pool, &owner, &s, &bot.id, &bad, &vec![1; n]).await,
            Err(ComboError::Invalid("tiers"))
        ));
    }
    let (_, rows) = xc::list_allowed(&pool, &owner, &s, &bot.id).await.unwrap();
    assert_eq!(
        order(&rows),
        vec![
            (a.clone(), 0, true),
            (b.clone(), 1, false),
            (local.clone(), 2, false)
        ]
    );

    // ④ 로컬을 1단계로 올리면 맨 앞·기본이 되고(기본은 여전히 하나), 다시 써도 같다(멱등).
    for _ in 0..2 {
        xc::set_tiers(
            &pool,
            &owner,
            &s,
            &bot.id,
            &[a.clone(), b.clone(), local.clone()],
            &[3, 2, 1],
        )
        .await
        .unwrap();
        let (_, rows) = xc::list_allowed(&pool, &owner, &s, &bot.id).await.unwrap();
        assert_eq!(
            order(&rows),
            vec![
                (local.clone(), 0, true),
                (b.clone(), 1, false),
                (a.clone(), 2, false)
            ]
        );
    }
    let defaults: i64 = sqlx::query_scalar(
        "select count(*) from agent_exec_credential where agent_id = $1::uuid and is_default",
    )
    .bind(&bot.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(defaults, 1);
}
