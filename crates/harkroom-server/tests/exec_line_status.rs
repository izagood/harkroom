//! AG1 — 줄 상태 읽기(`core/exec_line_status.rs`)를 실제 스키마에서 본다: `STATUS_SQL` 이 풀리고, 보는 사람 조건이 지켜지고,
//! 줄·기기별 판정이 고르기·값 사슬과 같은 조건으로 나온다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::exec_line_status as ls;
use serde_json::Value;
use sqlx::PgPool;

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
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2 || '-hash') returning id::text",
        &[owner, name],
    )
    .await
}

/// 허용 목록에 줄을 넣는다(「설정함」 표지도 같이). `by` = 넣은 사람.
async fn allow(
    pool: &PgPool,
    agent: &str,
    credential: &str,
    position: &str,
    default: bool,
    by: &str,
) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, position, is_default, added_by, devices_open) \
         values ($1::uuid, $2::uuid, $3::int, $4::boolean, $5::uuid, true)",
        &[agent, credential, position, if default { "true" } else { "false" }, by],
    )
    .await;
}

fn line<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == id)
        .unwrap()
}

/// 그 줄의 그 기기 판정 — `ok` 또는 까닭 코드.
fn on(v: &Value, line_id: &str, device: &str) -> String {
    let d = line(v, line_id)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["operatorId"] == device)
        .unwrap();
    if d["usable"] == true {
        "ok".into()
    } else {
        d["why"].as_str().unwrap().to_owned()
    }
}

fn device<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["operatorId"] == id)
        .unwrap()
}

#[tokio::test]
async fn line_status_reads_the_real_schema_and_judges_like_the_turn_does() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "ls-owner").await;
    let other = human(&pool, "ls-other").await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('ls-bot', 'ls-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    // 기기 셋: a = 배정(주인 것) · b = 더한 기기(남의 것) · c = 이 에이전트와 무관(답에 없어야 한다).
    let a = operator(&pool, &owner, "ls-op-a").await;
    let b = operator(&pool, &other, "ls-op-b").await;
    let c = operator(&pool, &owner, "ls-op-c").await;
    run(
        &pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &a, &owner],
    )
    .await;
    run(
        &pool,
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
        &[&bot, &b],
    )
    .await;

    // ── 1. 한 번도 설정하지 않은 에이전트 — 줄 없음, 기기마다 「로컬」.
    let m = ls::material(&pool, &bot, &owner, false)
        .await
        .unwrap()
        .unwrap();
    let v = ls::answer(&m, true);
    assert_eq!(v["configured"], false);
    assert_eq!(v["lines"].as_array().unwrap().len(), 0);
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);
    assert_eq!(device(&v, &a)["newThread"]["local"], true);
    assert_eq!(device(&v, &a)["assigned"], true);
    assert_eq!(device(&v, &b)["assigned"], false);
    assert!(!v.to_string().contains(&c));

    // ── 2. 보는 사람 — 주인이 아니면 없음(관리자는 본다). 없는 에이전트도 같은 「없음」.
    assert!(
        ls::material(&pool, &bot, &other, false)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        ls::material(&pool, &bot, &other, true)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        ls::material(&pool, &owner, &owner, true)
            .await
            .unwrap()
            .is_none()
    );

    // ── 3. 줄 셋: 로컬 · a 의 풀 줄(주인이 넣음, 기본) · 키 줄.
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let pool_line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('ls-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'ls-pool-name') returning id::text",
        &[&a],
    )
    .await;
    let secret = one(
        &pool,
        "insert into secret(name, kind, owner_account_id) values ('ls-key-name', 'text', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let link = one(
        &pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('ls-link', 'https://llm.example.com/v1', $1::uuid, 'ls-key-name', $2::uuid) returning id::text",
        &[&secret, &owner],
    )
    .await;
    let key_line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('ls-key-line', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    allow(&pool, &bot, &pool_line, "0", true, &owner).await;
    allow(&pool, &bot, &local, "1", false, &owner).await;
    allow(&pool, &bot, &key_line, "2", false, &owner).await;

    let read = |gate: bool| {
        let (pool, bot, owner) = (pool.clone(), bot.clone(), owner.clone());
        async move {
            let m = ls::material(&pool, &bot, &owner, false)
                .await
                .unwrap()
                .unwrap();
            ls::answer(&m, gate)
        }
    };
    let v = read(true).await;
    assert_eq!(v["configured"], true);
    let order: Vec<&str> = v["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        [pool_line.as_str(), local.as_str(), key_line.as_str()]
    );
    // 풀 줄은 제 기기에서만, 로컬은 어디서든, 부여 없는 키 줄은 아무 데서도.
    assert_eq!(on(&v, &pool_line, &a), "ok");
    assert_eq!(on(&v, &pool_line, &b), "other_device");
    assert_eq!(on(&v, &local, &a), "ok");
    assert_eq!(on(&v, &local, &b), "ok");
    assert_eq!(on(&v, &key_line, &a), "not_granted");
    assert_eq!(line(&v, &key_line)["grant"]["scope"], "none");
    assert!(line(&v, &local).get("grant").is_none());
    // 새 스레드는 기본 줄 하나 — a 는 풀 줄, b 는 막힘(다음 줄로 넘어가지 않는다).
    assert_eq!(
        device(&v, &a)["newThread"]["credentialId"],
        pool_line.as_str()
    );
    assert_eq!(device(&v, &b)["newThread"]["blocked"], "other_device");
    // 답에 풀 이름·비밀 이름·주소는 없다.
    let text = v.to_string();
    for hidden in ["ls-pool-name", "ls-key-name", "llm.example.com", "ls-link"] {
        assert!(!text.contains(hidden), "답에 {hidden} 이 실렸다");
    }

    // ── 4. 풀 줄을 기기 주인이 아닌 사람이 넣었으면 그 기기에서도 못 쓴다(고르기의 `allowed` 와 같다).
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &pool_line, &other],
    )
    .await;
    assert_eq!(on(&read(true).await, &pool_line, &a), "not_owner_added");
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &pool_line, &owner],
    )
    .await;

    // ── 5. 키 줄 — 기기에 안 묶인 부여: 내 기기(a)에서는 열리고, 남의 더한 기기(b)는 기기 판정이 켜져 있을 때만 막힌다.
    let grant = one(
        &pool,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) \
         values ($1::uuid, $2::uuid, null, $3::uuid) returning id::text",
        &[&secret, &bot, &owner],
    )
    .await;
    // 지금 판이 없으면 부여가 있어도 못 쓴다(값 사슬의 `no_value`). 회수된 판·값이 지워진 판은 판으로 안 친다.
    assert_eq!(on(&read(true).await, &key_line, &a), "no_value");
    run(
        &pool,
        "insert into secret_version(secret_id, version, sealed, size_bytes, revoked_at) \
         values ($1::uuid, 1, 'ls-sealed-1', 1, now()), ($1::uuid, 2, null, 0, null)",
        &[&secret],
    )
    .await;
    assert_eq!(on(&read(true).await, &key_line, &a), "no_value");
    run(
        &pool,
        "insert into secret_version(secret_id, version, sealed, size_bytes) values ($1::uuid, 3, 'ls-sealed-3', 1)",
        &[&secret],
    )
    .await;
    let v = read(true).await;
    assert!(!v.to_string().contains("ls-sealed"));
    assert_eq!(on(&v, &key_line, &a), "ok");
    assert_eq!(on(&v, &key_line, &b), "device_not_allowed");
    assert_eq!(line(&v, &key_line)["grant"]["scope"], "all");
    assert_eq!(on(&read(false).await, &key_line, &b), "ok");

    // ── 6. 부여가 정지되면 어디서도 안 열리고 까닭이 실린다.
    run(
        &pool,
        "update secret_grant set suspended_at = now(), suspend_reason = 'definition_changed' where id = $1::uuid",
        &[&grant],
    )
    .await;
    let v = read(true).await;
    assert_eq!(on(&v, &key_line, &a), "grant_suspended");
    assert_eq!(line(&v, &key_line)["grant"]["scope"], "suspended");
    assert_eq!(
        line(&v, &key_line)["grant"]["suspendReason"],
        "definition_changed"
    );
    run(
        &pool,
        "update secret_grant set suspended_at = null, suspend_reason = null where id = $1::uuid",
        &[&grant],
    )
    .await;

    // ── 7. 기기에 묶인 부여만 있으면 그 기기에서만 — b 에 묶으면 a 는 「다른 기기에 묶임」, b(더한 기기)는 열린다.
    run(
        &pool,
        "update secret_grant set operator_id = $2::uuid where id = $1::uuid",
        &[&grant, &b],
    )
    .await;
    let v = read(true).await;
    assert_eq!(on(&v, &key_line, &a), "grant_other_device");
    assert_eq!(on(&v, &key_line, &b), "ok");

    // ── 7b. 비밀이 만료됐거나 비밀 주인 계정이 꺼졌으면 못 쓴다(값 사슬의 `secret_expired`·`owner_inactive`).
    run(
        &pool,
        "update secret set expires_at = now() - interval '1 minute' where id = $1::uuid",
        &[&secret],
    )
    .await;
    assert_eq!(on(&read(true).await, &key_line, &b), "secret_expired");
    run(
        &pool,
        "update secret set expires_at = null where id = $1::uuid",
        &[&secret],
    )
    .await;
    run(
        &pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&owner],
    )
    .await;
    assert_eq!(on(&read(true).await, &key_line, &b), "owner_inactive");
    run(
        &pool,
        "update account set disabled_at = null where id = $1::uuid",
        &[&owner],
    )
    .await;
    assert_eq!(on(&read(true).await, &key_line, &b), "ok");

    // ── 8. 사람이 고정한 스레드 수 — 턴이 적은 고정은 세지 않는다.
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('ls-one', 'standard') returning id::text",
        &[],
    )
    .await;
    for kind in ["human", "turn"] {
        let root = one(
            &pool,
            "insert into message(channel_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
            &[&ch, &owner],
        )
        .await;
        run(
            &pool,
            "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4)",
            &[&root, &bot, &local, kind],
        )
        .await;
    }
    let v = read(true).await;
    assert_eq!(line(&v, &local)["humanPins"], 1);
    assert_eq!(line(&v, &pool_line)["humanPins"], 0);

    // ── 9. 회수된 기기는 어느 줄도 못 쓴다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    let v = read(true).await;
    assert_eq!(on(&v, &local, &b), "device_unusable");
    assert_eq!(device(&v, &b)["usable"], false);

    // ── 10. 한도 표지(R5c) — 살아 있는 표지만, 이 에이전트의 허용 줄 것만 실린다. 판정 칸은 그대로다.
    assert!(ls::limits(&pool, &bot).await.unwrap().is_empty());
    let stray = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('ls-stray-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'ls-stray') returning id::text",
        &[&c],
    )
    .await;
    run(
        &pool,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         select v.id, case when v.reason = 'key_cap' then null else c.operator_id end, v.reason, v.until, v.noted \
           from (values \
             ($1::uuid, 'quota', now() + interval '2 hours', now()), \
             ($2::uuid, 'key_cap', now() + interval '2 hours', now()), \
             ($3::uuid, 'quota', now() + interval '2 hours', now())) v(id, reason, until, noted) \
           join exec_credential c on c.id = v.id",
        &[&pool_line, &key_line, &stray],
    )
    .await;
    let marks = ls::limits(&pool, &bot).await.unwrap();
    assert_eq!(
        marks.len(),
        1,
        "옛 서버의 key_cap 표지·목록 밖 줄의 표지는 안 읽는다"
    );
    assert_eq!(marks[0].credential_id, pool_line);
    assert_eq!(marks[0].reason, "quota");
    let plain = read(true).await;
    let v = ls::with_limits(plain.clone(), Some(&marks));
    assert_eq!(v["limits"], true);
    assert_eq!(line(&v, &pool_line)["limit"]["reason"], "quota");
    let until = line(&v, &pool_line)["limit"]["until"].as_str().unwrap();
    assert!(until.ends_with('Z') && until.len() == 24, "{until}");
    assert!(line(&v, &key_line).get("limit").is_none());
    assert!(line(&v, &local).get("limit").is_none());
    assert!(!v.to_string().contains(&stray));
    // 표지는 표시뿐 — 줄·기기 판정과 새 스레드 줄은 표지가 없을 때와 같다.
    assert_eq!(
        line(&v, &pool_line)["devices"],
        line(&plain, &pool_line)["devices"]
    );
    assert_eq!(v["devices"], plain["devices"]);
    // 그 풀을 쓸 수 있는 기기가 하나도 없으면 표지가 살아 있어도 답에 안 실린다. 다시 쓸 수 있으면 돌아온다.
    let revoke_a = "update operator set revoked_at = now() where id = $1::uuid";
    run(&pool, revoke_a, &[&a]).await;
    assert_eq!(ls::limits(&pool, &bot).await.unwrap().len(), 1);
    let hidden = ls::with_limits(read(true).await, Some(&marks));
    assert_eq!(hidden["limits"], true);
    assert!(line(&hidden, &pool_line).get("limit").is_none());
    let restore_a = "update operator set revoked_at = null where id = $1::uuid";
    run(&pool, restore_a, &[&a]).await;
    let shown = ls::with_limits(read(true).await, Some(&marks));
    assert_eq!(line(&shown, &pool_line)["limit"]["reason"], "quota");
    // 로컬 줄은 쓸 수 있는 기기에 걸리는 표지만 실린다 — 회수된 b 의 표지는 안 실리고, a 의 표지는 실린다.
    for (op, shown) in [(&b, false), (&a, true)] {
        run(
            &pool,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
             values ($1::uuid, $2::uuid, 'quota', now() + interval '1 hour', now())",
            &[&local, op],
        )
        .await;
        let marks = ls::limits(&pool, &bot).await.unwrap();
        assert!(
            marks
                .iter()
                .any(|m| m.credential_id == local && m.operator_id.as_ref() == Some(op))
        );
        let v = ls::with_limits(read(true).await, Some(&marks));
        assert_eq!(line(&v, &local).get("limit").is_some(), shown);
    }
    run(
        &pool,
        "delete from exec_credential_limit where credential_id = $1::uuid",
        &[&local],
    )
    .await;
    // 다른 에이전트의 눈에는 안 보인다(그 에이전트의 목록에 없는 줄).
    assert!(ls::limits(&pool, &owner).await.unwrap().is_empty());
    // 표지가 풀리면(지난 때) 다음 읽기에서 사라진다.
    run(
        &pool,
        "update exec_credential_limit set until = now() - interval '1 second', noted_at = now() - interval '1 hour' \
         where credential_id = $1::uuid",
        &[&pool_line],
    )
    .await;
    assert!(ls::limits(&pool, &bot).await.unwrap().is_empty());
}

/// 있음 판(단계 고르기 `on`) — 풀 줄의 기기 판정이 첫 기기가 아니라 `credential_presence` 를 따른다.
#[tokio::test]
async fn presence_status_judges_pool_by_reporting_devices() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "lp-owner").await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('lp-bot', 'lp-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    // 기기 셋(모두 주인 것): first = 풀 줄이 처음 생긴 기기 · second = 나중에 같은 풀을 보고한 기기 · third = 보고 없음.
    let first = operator(&pool, &owner, "lp-op-first").await;
    let second = operator(&pool, &owner, "lp-op-second").await;
    let third = operator(&pool, &owner, "lp-op-third").await;
    // 보고했다가 다음 보고에서 풀이 빠진 기기.
    let away = operator(&pool, &owner, "lp-op-away").await;
    for d in [&first, &second, &third, &away] {
        run(
            &pool,
            "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&bot, d],
        )
        .await;
    }
    let pool_line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('lp-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'lp-pool-name') returning id::text",
        &[&first],
    )
    .await;
    allow(&pool, &bot, &pool_line, "0", true, &owner).await;
    run(
        &pool,
        "insert into credential_presence (credential_id, operator_id, usable) values \
         ($1::uuid, $2::uuid, 0), ($1::uuid, $3::uuid, 2)",
        &[&pool_line, &first, &second],
    )
    .await;
    run(
        &pool,
        "insert into credential_presence (credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 2, 2)",
        &[&pool_line, &away],
    )
    .await;
    let still_there: Vec<String> = vec![];
    sqlx::query(harkroom_server::core::operator_pools::PRESENCE_ABSENT_SQL)
        .bind(&away)
        .bind("claude-code")
        .bind(&still_there)
        .execute(&pool)
        .await
        .unwrap();

    let text = one(
        &pool,
        ls::status_sql_of(false, true),
        &[&bot, &owner, "false"],
    )
    .await;
    let m: ls::Material = serde_json::from_str(&text).unwrap();
    assert!(m.presence);
    let v = ls::answer(&m, true);
    let state = |d: &str| {
        line(&v, &pool_line)["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["operatorId"] == d)
            .unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // 처음 생긴 기기라도 계정이 0 이면 로그아웃 · 나중에 보고한 기기는 쓸 수 있음 · 보고 없는 기기는 없음.
    assert_eq!(state(&first), "loggedOut");
    assert_eq!(on(&v, &pool_line, &first), "logged_out");
    assert_eq!(state(&second), "present");
    assert_eq!(on(&v, &pool_line, &second), "ok");
    assert_eq!(state(&third), "absent");
    assert_eq!(on(&v, &pool_line, &third), "no_pool");
    // 보고에서 빠진 풀은 로그아웃이 아니라 없음이다.
    assert_eq!(state(&away), "absent");
    assert_eq!(on(&v, &pool_line, &away), "no_pool");

    // 줄 주인이 아닌 사람이 넣은 줄은 있음 보고가 있어도 못 쓴다(고르기 `cred_tier` 의 `allowed` 와 같다).
    let other = human(&pool, "lp-other").await;
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &pool_line, &other],
    )
    .await;
    let text = one(
        &pool,
        ls::status_sql_of(false, true),
        &[&bot, &owner, "false"],
    )
    .await;
    let m: ls::Material = serde_json::from_str(&text).unwrap();
    let v2 = ls::answer(&m, true);
    let second_state = line(&v2, &pool_line)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["operatorId"] == second.as_str())
        .unwrap()["state"]
        .clone();
    assert_eq!(second_state, "error");
    assert_eq!(on(&v2, &pool_line, &second), "not_owner_added");
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &pool_line, &owner],
    )
    .await;

    // 옛 판(단계 고르기 꺼짐)은 지금 그대로 — 첫 기기만.
    let text = one(
        &pool,
        ls::status_sql_of(false, false),
        &[&bot, &owner, "false"],
    )
    .await;
    let m: ls::Material = serde_json::from_str(&text).unwrap();
    assert!(!m.presence);
    let v = ls::answer(&m, true);
    assert_eq!(on(&v, &pool_line, &first), "ok");
    assert_eq!(on(&v, &pool_line, &second), "other_device");

    // 줄 하네스 판 위의 있음 판도 실제 스키마에서 풀린다.
    let text = one(
        &pool,
        ls::status_sql_of(true, true),
        &[&bot, &owner, "false"],
    )
    .await;
    let m: ls::Material = serde_json::from_str(&text).unwrap();
    assert!(m.presence && m.multi);
}
