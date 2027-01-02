//! K1 — 키 넣기 한 동작(`core/exec_key_enter.rs`)을 실제 스키마에서 본다: 한 tx 로 비밀·판·키 연결·키 줄·부여·허용 목록이 서고,
//! 주인이 아니면 아무것도 남지 않고, 줄 상한을 지키고, 선 줄이 줄 상태 읽기(AG1)에서 「쓸 수 있음」으로 읽힌다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_key_enter as ke;
use serde_json::json;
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

/// 한 번 넣는다 — 봉인 글은 시험용 표식이다(봉인 자체는 길이 키링으로 한다).
async fn enter(
    pool: &PgPool,
    who: &Account,
    agent_id: &str,
    body: serde_json::Value,
) -> Result<(ke::Entered, String), ke::EnterError> {
    let secret_id = one(pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret_id,
        sealed: "ke-sealed-marker",
        size_bytes: 6,
        env: None,
    };
    ke::enter(pool, who, &session(), agent_id, &body, s)
        .await
        .map(|e| (e, secret_id))
}

const TOTALS: &str = "select (select count(*) from secret where name like 'exec-%') \
     + (select count(*) from exec_key_link where name like 'exec:%') \
     + (select count(*) from exec_credential where name like 'API key · %') \
     + (select count(*) from secret_grant g join secret s on s.id = g.secret_id where s.name like 'exec-%')";

#[tokio::test]
async fn key_entry_builds_the_whole_line_in_one_transaction() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "ke-owner").await;
    let other = human(&pool, "ke-other").await;
    let bot = agent(&pool, "ke-bot", &owner, "claude-code").await;
    let me = person(&owner, "member");
    let body = json!({"provider": "anthropic", "value": "sk-test"});

    // ── 1. 첫 넣기 — 로컬 줄이 맨 앞(기본)으로 같이 서고, 키 줄이 그 뒤에 선다.
    let (done, secret_id) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    assert_eq!(done.provider, Some("anthropic"));
    assert_eq!(done.harness, "claude-code");
    let row = one(
        &pool,
        "select json_build_object('owner', s.owner_account_id, 'entered', s.exec_entered, 'kind', s.kind, \
                'url', k.base_url, 'harnesses', c.harnesses, 'ckind', c.kind, \
                'sealed', (select v.sealed from secret_version v where v.secret_id = s.id and v.version = 1), \
                'position', a.position, 'isDefault', a.is_default)::text \
           from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
           join agent_exec_credential a on a.credential_id = c.id and a.agent_id = $2::uuid \
          where c.id = $1::uuid",
        &[&done.credential_id, &bot],
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&row).unwrap();
    assert_eq!(v["owner"], owner.as_str());
    assert_eq!(v["entered"], true);
    assert_eq!(v["kind"], "text");
    assert_eq!(v["url"], "https://api.anthropic.com");
    assert_eq!(v["harnesses"], json!(["claude-code"]));
    assert_eq!(v["ckind"], "key");
    assert_eq!(v["sealed"], "ke-sealed-marker");
    assert_eq!(v["position"], 1);
    assert_eq!(v["isDefault"], false);
    // 비밀 목록·한 줄 읽기(K2 표지): 키 넣기로 만든 비밀만 `execEntered: true`, 손으로 만든 비밀은 false.
    let plain = one(
        &pool,
        "insert into secret (id, name, kind, description, owner_account_id) \
         values (gen_random_uuid(), 'ke-plain', 'text', '', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let listed: Vec<(String, Option<String>)> =
        sqlx::query_as(harkroom_server::core::secret_writes::LIST_SQL)
            .bind(false)
            .bind(&owner)
            .fetch_all(&pool)
            .await
            .unwrap();
    let listed: Vec<serde_json::Value> = listed
        .iter()
        .map(|(j, _)| serde_json::from_str(j).unwrap())
        .collect();
    let mark = |id: &str| {
        listed
            .iter()
            .find(|s| s["id"] == id)
            .map(|s| s["execEntered"].clone())
    };
    assert_eq!(mark(&secret_id), Some(json!(true)));
    assert_eq!(mark(&plain), Some(json!(false)));
    for (id, want) in [(&secret_id, true), (&plain, false)] {
        let (j, _, _): (String, String, String) =
            sqlx::query_as(harkroom_server::core::secrets_read::SECRET_SQL)
                .bind(id.as_str())
                .fetch_one(&pool)
                .await
                .unwrap();
        let one_row: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(one_row["execEntered"], want);
    }
    // 부여: 이 에이전트·모든 채널·기기 안 고름, 넣은 사람 이름으로.
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret_grant where secret_id = $1::uuid and agent_id = $2::uuid \
               and channel_id is null and operator_id is null and granted_by = $3::uuid and suspended_at is null",
            &[&secret_id, &bot, &owner],
        )
        .await,
        1
    );
    // 로컬 줄이 0번·기본, 「설정함」 표지가 섰다.
    assert_eq!(
        count(
            &pool,
            "select count(*) from agent_exec_credential a join exec_credential c on c.id = a.credential_id \
              where a.agent_id = $1::uuid and c.kind = 'local' and a.position = 0 and a.is_default",
            &[&bot],
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from agent_exec_credential_set where agent_id = $1::uuid",
            &[&bot],
        )
        .await,
        1
    );

    // ── 2. 선 줄은 줄 상태 읽기에서 쓸 수 있는 키 줄로 읽힌다(기기 판정 꺼 놓고 — 기기 없이도 줄 모양을 본다).
    let status = harkroom_server::core::exec_line_status::read(&pool, &me, &session(), &bot, false)
        .await
        .unwrap();
    let line = status["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == done.credential_id.as_str())
        .unwrap();
    assert_eq!(line["kind"], "key");
    assert_eq!(line["grant"]["scope"], "all");
    assert!(!status.to_string().contains("ke-sealed-marker"));

    // ── 3. 주인이 아니면 아무것도 남지 않는다 — 남의 에이전트·없는 에이전트·지워진 에이전트가 같은 거절이다.
    let before = count(&pool, TOTALS, &[]).await;
    let stranger = person(&other, "admin");
    for target in [bot.as_str(), "00000000-0000-4000-8000-0000000000aa"] {
        assert!(matches!(
            enter(&pool, &stranger, target, body.clone()).await,
            Err(ke::EnterError::Combo(ComboError::Forbidden))
        ));
    }
    let gone = agent(&pool, "ke-gone", &owner, "claude-code").await;
    run(
        &pool,
        "update account set deleted_at = now() where id = $1::uuid",
        &[&gone],
    )
    .await;
    assert!(matches!(
        enter(&pool, &me, &gone, body.clone()).await,
        Err(ke::EnterError::Combo(ComboError::Forbidden))
    ));
    // 에이전트 계정·오퍼레이터 토큰으로 선 요청도 거절.
    let mut as_agent = person(&owner, "member");
    as_agent.kind = "agent".into();
    assert!(matches!(
        enter(&pool, &as_agent, &bot, body.clone()).await,
        Err(ke::EnterError::Combo(ComboError::Forbidden))
    ));
    // 주인인 사람이라도 PAT 로 선 요청은 거절 — 이 길은 로그인 세션만 받는다.
    {
        let secret_id = one(&pool, ke::NEW_ID_SQL, &[]).await;
        let pat = Auth {
            via: Some(Via::Pat),
            ..Auth::default()
        };
        let s = ke::Sealed {
            secret_id: &secret_id,
            sealed: "ke-sealed-marker",
            size_bytes: 6,
            env: None,
        };
        assert!(matches!(
            ke::enter(&pool, &me, &pat, &bot, &body, s).await,
            Err(ke::EnterError::Combo(ComboError::Forbidden))
        ));
    }
    // 공급자가 하네스와 안 맞음 · 주인이지만 관리자가 아닌 사람의 직접 주소 — 거절이고 남는 것이 없다.
    assert!(matches!(
        enter(
            &pool,
            &me,
            &bot,
            json!({"provider": "openai", "value": "k"})
        )
        .await,
        Err(ke::EnterError::Combo(ComboError::Invalid("provider")))
    ));
    assert!(matches!(
        enter(
            &pool,
            &me,
            &bot,
            json!({"baseUrl": "https://gw.example.com", "value": "k"})
        )
        .await,
        Err(ke::EnterError::Combo(ComboError::Forbidden))
    ));
    assert_eq!(count(&pool, TOTALS, &[]).await, before);

    // ── 4. 뒤 단계가 실패하면 앞 단계도 남지 않는다 — 키 연결 이름이 이미 있으면(비밀·판을 넣은 뒤 실패) 통째로 되돌아간다.
    let clash = one(&pool, ke::NEW_ID_SQL, &[]).await;
    let (_, link_name, _) = ke::names(&clash, "Anthropic");
    run(
        &pool,
        "insert into exec_key_link (name, base_url, secret_name) values ($1, 'https://gw.example.com', 'ke-clash')",
        &[&link_name],
    )
    .await;
    let dup = ke::Sealed {
        secret_id: &clash,
        sealed: "ke-sealed-marker",
        size_bytes: 6,
        env: None,
    };
    assert!(matches!(
        ke::enter(&pool, &me, &session(), &bot, &body, dup).await,
        Err(ke::EnterError::Combo(ComboError::Conflict))
    ));
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret where id = $1::uuid",
            &[&clash]
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret_version where secret_id = $1::uuid",
            &[&clash]
        )
        .await,
        0
    );
    run(
        &pool,
        "delete from exec_key_link where name = $1",
        &[&link_name],
    )
    .await;
    assert_eq!(count(&pool, TOTALS, &[]).await, before);

    // ── 5. 주인이면서 관리자면 직접 주소를 넣을 수 있다. 두 번째 줄은 목록 끝에 선다.
    let boss = person(&owner, "admin");
    let (custom, _) = enter(
        &pool,
        &boss,
        &bot,
        json!({"baseUrl": "https://gw.example.com", "value": "k"}),
    )
    .await
    .unwrap();
    assert_eq!(custom.provider, None);
    assert_eq!(
        one(
            &pool,
            "select position::text from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
            &[&bot, &custom.credential_id],
        )
        .await,
        "2"
    );

    // ── 6. 줄 상한 — 여덟 줄까지. 아홉 번째는 거절이고 남는 것이 없다.
    for _ in 2..ke::KEYS_PER_AGENT_MAX {
        enter(&pool, &me, &bot, body.clone()).await.unwrap();
    }
    let full = count(&pool, TOTALS, &[]).await;
    assert!(matches!(
        enter(&pool, &me, &bot, body.clone()).await,
        Err(ke::EnterError::TooMany)
    ));
    assert_eq!(count(&pool, TOTALS, &[]).await, full);
    // 상한은 에이전트마다다 — 같은 주인의 다른 에이전트는 넣을 수 있다(하네스가 다르면 그 공급자로).
    let bot2 = agent(&pool, "ke-bot2", &owner, "codex").await;
    let (second, _) = enter(
        &pool,
        &me,
        &bot2,
        json!({"provider": "openai", "value": "k"}),
    )
    .await
    .unwrap();
    assert_eq!(second.harness, "codex");
}

async fn device(pool: &PgPool, name: &str, owner: &str, revoked: bool) -> String {
    one(
        pool,
        "insert into operator (name, token_hash, owner_account_id, revoked_at) \
         values ($1, 'hash-' || $1, $2::uuid, case when $3 = 'yes' then now() end) returning id::text",
        &[name, owner, if revoked { "yes" } else { "no" }],
    )
    .await
}

const DEVICES: &str = "select coalesce(string_agg(operator_id::text, ',' order by operator_id::text), '') \
      from agent_exec_credential_device where agent_id = $1::uuid and credential_id = $2::uuid";

/// 키를 넣은 컴퓨터가 줄과 함께 적히고, 부여는 전과 같다. 내 산 기기가 아니면 키도 남지 않는다.
#[tokio::test]
async fn the_entering_device_is_recorded_with_the_line() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "kd-owner").await;
    let other = human(&pool, "kd-other").await;
    let bot = agent(&pool, "kd-bot", &owner, "claude-code").await;
    let me = person(&owner, "member");
    let mine = device(&pool, "kd-mine", &owner, false).await;
    let revoked = device(&pool, "kd-revoked", &owner, true).await;
    let theirs = device(&pool, "kd-theirs", &other, false).await;
    let body = |id: &str| json!({"provider": "anthropic", "value": "k", "operatorId": id});

    // 꺼져 있으면(권한 없음) 기기를 실어도 키는 들어가고 기록만 없다.
    let (off, _) = enter(&pool, &me, &bot, body(&mine)).await.unwrap();
    assert_eq!(one(&pool, DEVICES, &[&bot, &off.credential_id]).await, "");
    assert_eq!(off.device, None);

    harkroom_server::core::exec_line_device::enable();
    let (done, secret_id) = enter(&pool, &me, &bot, body(&mine)).await.unwrap();
    assert_eq!(
        one(&pool, DEVICES, &[&bot, &done.credential_id]).await,
        mine
    );
    assert_eq!(done.device.as_deref(), Some(mine.as_str()));
    // 부여는 기기를 고르지 않은 그대로다 — 이 기록은 키가 쓰이는 기기를 바꾸지 않는다.
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret_grant where secret_id = $1::uuid and agent_id = $2::uuid \
               and operator_id is null and suspended_at is null",
            &[&secret_id, &bot],
        )
        .await,
        1
    );
    // 기기를 싣지 않으면 모름으로 남는다.
    let (plain, _) = enter(
        &pool,
        &me,
        &bot,
        json!({"provider": "anthropic", "value": "k"}),
    )
    .await
    .unwrap();
    assert_eq!(one(&pool, DEVICES, &[&bot, &plain.credential_id]).await, "");
    assert_eq!(plain.device, None);

    let before = count(&pool, TOTALS, &[]).await;
    for id in [
        revoked.as_str(),
        theirs.as_str(),
        "00000000-0000-4000-8000-0000000000aa",
        "not-an-id",
    ] {
        assert!(matches!(
            enter(&pool, &me, &bot, body(id)).await,
            Err(ke::EnterError::Combo(ComboError::Invalid("operatorId")))
        ));
    }
    assert_eq!(count(&pool, TOTALS, &[]).await, before);

    // 목록에서 줄을 빼면 기기 기록도 없어진다.
    run(
        &pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &done.credential_id],
    )
    .await;
    assert_eq!(one(&pool, DEVICES, &[&bot, &done.credential_id]).await, "");
}

/// 추가 env 는 이름과 상관없이 등록되고, DB 에는 봉인 글만 남는다. 봉인 글이 없으면 아무것도 저장되지 않는다.
#[tokio::test]
async fn extra_env_of_any_name_is_stored_sealed_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "ke-env-owner").await;
    let bot = agent(&pool, "ke-env-bot", &owner, "claude-code").await;
    let me = person(&owner, "admin");
    let body = json!({"baseUrl": "https://gw.example.com", "value": "k",
        "env": {"API_TIMEOUT_MS": "600000", "https_proxy": "http://proxy.example.com", "MY_CUSTOM_KEY": "hidden-value"}});
    // 봉인 글 없이는 값을 그대로 적지 않고 거절한다.
    assert!(matches!(
        enter(&pool, &me, &bot, body.clone()).await,
        Err(ke::EnterError::Combo(ComboError::Invalid("env")))
    ));
    let secret_id = one(&pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret_id,
        sealed: "ke-sealed-marker",
        size_bytes: 6,
        env: Some("ke-env-sealed-marker"),
    };
    ke::enter(&pool, &me, &session(), &bot, &body, s)
        .await
        .unwrap();
    let stored = one(
        &pool,
        "select env::text from exec_key_link where secret_id = $1::uuid",
        &[&secret_id],
    )
    .await;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
        json!({"$sealed": "ke-env-sealed-marker"})
    );
    assert!(matches!(
        ke::StoredEnv::read(Some(&stored)),
        Some(ke::StoredEnv::Sealed(_))
    ));
}
