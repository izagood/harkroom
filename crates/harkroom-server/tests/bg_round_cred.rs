//! 정리 회차 자격(R2, 마이그 234 — security s22 판정 C1·C3·C4·C6)을 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//!
//! 회차 글은 에이전트의 숨은 시스템 채널에 서고 그 채널에는 grant 가 없다. 실행 자격 길만 **회차 임대일 때** 채널 거르개를
//! 푼다 — 아래는 그 예외가 회차 임대 밖으로 새지 않는지(C6 다섯 경우)와, 회차 임대 자신도 이름 길(`secret.mount`)은 못 여는지다.
//! 시험 DB 에는 비밀 키가 없다 — 실행 자격 사슬을 다 지난 것은 값 자리에서 막힌다(`secret:no_value`·`unreadable`).
use harkroom_server::core::agent_combo_credential::{self as cc, Answer};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_create as create;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::merge_checks::decide_with_all_pools;
use harkroom_server::core::pr_status_checks;
use harkroom_server::core::review_verdict::{self, Gates, Input};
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

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&id, owner],
    )
    .await;
    id
}

/// 회차 하나 — bg_job 을 넣고 생산자 함수로 회차 글을 세운다. (job, 회차 글, 시스템 채널).
async fn round(pool: &PgPool, agent: &str, day_offset: &str) -> (String, String, String) {
    let job = one(
        pool,
        "insert into bg_job (account_id, kind, day, not_before, input) \
         values ($1::uuid, 'cleanup', current_date - $2::int, now(), '{}') returning id::text",
        &[agent, day_offset],
    )
    .await;
    let msg = one(pool, "select bg_round_open($1::uuid)::text", &[&job]).await;
    let ch = one(
        pool,
        "select channel_id::text from message where id = $1::uuid",
        &[&msg],
    )
    .await;
    (job, msg, ch)
}

/// 원인 글이 `cause` 인 살아 있는 임대. 채널·뿌리는 원인 글에서 읽는다(답글이면 그 뿌리).
async fn lease(pool: &PgPool, tok: &str, agent: &str, operator: &str, cause: &str) -> String {
    one(
        pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         select encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, m.id, m.channel_id, \
                coalesce(m.thread_root_id, m.id), now() + interval '5 minutes' \
           from message m where m.id = $4::uuid returning id::text",
        &[tok, agent, operator, cause],
    )
    .await
}

fn tag(a: &Answer) -> String {
    match a {
        Answer::LeaseInvalid => "lease_invalid".into(),
        Answer::Secret(d) => format!("secret:{}", d.code()),
        Answer::Chosen(Chosen::Local { .. }) => "local".into(),
        Answer::Chosen(Chosen::Pool { name, .. }) => format!("pool:{name}"),
        Answer::Chosen(Chosen::Key { .. }) => "key-without-value".into(),
        Answer::Refused(d) => d.code().into(),
        Answer::KeyOwnerOnly => "key_owner_only".into(),
        Answer::CredentialKey { .. } => "key".into(),
    }
}

async fn is_round(pool: &PgPool, lease: &str) -> bool {
    sqlx::query_scalar("select bg_round_lease($1::uuid)")
        .bind(lease)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn round_lease_alone_opens_channel_bound_grant_on_exec_path() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);

    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('brc-owner', 'brc-owner', 'human', 'brc-owner', 'admin', true) returning id::text",
        &[],
    )
    .await;
    let bot = agent(&pool, "brc-bot", &owner).await;
    let other = agent(&pool, "brc-other", &owner).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'brc', 'brc-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    // lane 채널 하나 — grant 는 이 채널에만 묶인다(회차의 시스템 채널이 아니다).
    let lane = one(
        &pool,
        "insert into channel(name, kind) values ('brc-lane', 'standard') returning id::text",
        &[],
    )
    .await;
    let secret = one(
        &pool,
        "insert into secret(name, kind, owner_account_id) values ('brc-key', 'text', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    for a in [&bot, &other] {
        run(
            &pool,
            "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
            &[&secret, a, &lane, &owner],
        )
        .await;
    }
    let link = one(
        &pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('brc-link', 'https://llm.example.com/v1', $1::uuid, 'brc-key', $2::uuid) returning id::text",
        &[&secret, &owner],
    )
    .await;
    let key = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('brc-key-line', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    for a in [&bot, &other] {
        run(
            &pool,
            "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
            &[a],
        )
        .await;
        run(
            &pool,
            "insert into agent_exec_credential(agent_id, credential_id, is_default, added_by, devices_open) values ($1::uuid, $2::uuid, true, $3::uuid, true)",
            &[a, &key, &owner],
        )
        .await;
    }

    let mut n = 0;
    let mut exec = async |agent: &str, cause: &str| {
        n += 1;
        let tok = format!("brc-tok-{n}");
        let l = lease(&pool, &tok, agent, &op, cause).await;
        let a = tag(&cc::turn_credential_as_owner(&st, agent, &op, &l, &tok)
            .await
            .unwrap());
        (l, tok, a)
    };

    // ── 0. 보통 턴의 기준: lane 채널 밖(다른 채널)의 턴은 채널에 묶인 grant 로 못 연다.
    let elsewhere = one(
        &pool,
        "insert into channel(name, kind) values ('brc-elsewhere', 'standard') returning id::text",
        &[],
    )
    .await;
    let plain = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&elsewhere, &owner],
    )
    .await;
    assert_eq!(exec(&bot, &plain).await.2, "secret:wrong_channel");

    // ── 회차 임대: 실행 자격 길은 채널 거르개만 풀려 값 자리까지 간다(키가 없어 no_value).
    let (_j1, m1, sys) = round(&pool, &bot, "0").await;
    let (l1, t1, a1) = exec(&bot, &m1).await;
    assert!(is_round(&pool, &l1).await);
    assert_eq!(
        a1, "secret:no_value",
        "round lease passes the channel filter"
    );

    // ── C6-2. 회차 임대로 이름 길(`secret.mount`) → bg_round_not_allowed. 없는 이름도 같은 답(이름 탐색 막기).
    for name in ["brc-key", "no-such-secret"] {
        let d = reveal::name_path_denial(&st, &bot, &op, &l1, &t1, name)
            .await
            .unwrap();
        assert_eq!(d.map(|d| d.code()), Some("bg_round_not_allowed"), "{name}");
    }

    // ── C3 나머지. 회차 임대로는 오퍼레이터 도구를 서버가 모두 거절한다(security #2911 보탤 시험).
    // 비밀 만들기·회전 — 만들기 grant 가 있어도 회차 임대면 bg_round_not_allowed.
    run(
        &pool,
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'secret.create', '', $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let cst = create::load_state(pool.clone()).await.unwrap();
    for rotate in [false, true] {
        let d = create::gate_denial(&cst, &bot, &op, &l1, &t1, rotate)
            .await
            .unwrap();
        assert_eq!(d, Some("bg_round_not_allowed"), "create rotate={rotate}");
    }
    // pr.status
    let d = pr_status_checks::check(&pool, &bot, &op, &l1, &t1, "izagood/harkroom", 1)
        .await
        .unwrap();
    assert_eq!(d.err(), Some("bg_round_not_allowed"), "pr.status");
    // review.record — 검토자 게이트에 올라 있어도.
    let gates = Gates::parse(Some(&format!("security={bot}")));
    let inp = Input {
        repo: "izagood/harkroom".into(),
        number: 1,
        gate: "security".into(),
        verdict: "ok".into(),
        head: "0123456789abcdef0123456789abcdef01234567".into(),
        diff_id: "d".into(),
        base_ref: "main".into(),
        base_sha: "fedcba9876543210fedcba9876543210fedcba98".into(),
    };
    let d = review_verdict::record(&pool, &gates, &bot, &op, &l1, &t1, &inp)
        .await
        .unwrap();
    assert_eq!(d.err(), Some("bg_round_not_allowed"), "review.record");
    // merge — 이른 거절, 카드(denialId) 없이 닫는다.
    let o = serde_json::json!({
        "leaseId": l1, "token": t1, "repo": "izagood/harkroom", "number": 1,
        "head": "0123456789abcdef0123456789abcdef01234567",
    });
    let r = decide_with_all_pools(&pool, &bot, &op, &o)
        .await
        .unwrap()
        .expect("rust answers when the mandate switch is on (.config/nextest.toml)");
    assert_eq!(r.status().as_u16(), 403, "merge");
    let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains("bg_round_not_allowed"), "merge: {body}");
    assert!(!body.contains("denialId"), "merge has no card: {body}");

    // ── C4. 시스템 채널의 뿌리 글은 생산자 함수만 — 소유자·에이전트가 직접 쓰면 거절.
    for author in [&owner, &bot] {
        let denied = sqlx::query(
            "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}')",
        )
        .bind(&sys)
        .bind(author)
        .execute(&pool)
        .await;
        assert!(denied.is_err(), "member root post in system channel");
    }

    // ── C6-1. 소유자가 회차 스레드에 쓴 글(답글)로 뜬 턴 → 회차 임대가 아니다 → wrong_channel.
    let reply = one(
        &pool,
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{}') returning id::text",
        &[&sys, &m1, &owner],
    )
    .await;
    let (l, _, a) = exec(&bot, &reply).await;
    assert!(!is_round(&pool, &l).await);
    assert_eq!(a, "secret:wrong_channel");

    // ── C6-4. 다른 에이전트의 회차 글로 뜬 임대 → 회차 임대가 아니다 → wrong_channel.
    let (l, _, a) = exec(&other, &m1).await;
    assert!(!is_round(&pool, &l).await);
    assert_eq!(a, "secret:wrong_channel");

    // ── C6-3. 닫힌 회차의 임대 → wrong_channel (done·failed·skipped 모두).
    for (i, status) in ["done", "failed", "skipped"].iter().enumerate() {
        let (j, m, _) = round(&pool, &bot, &(i + 1).to_string()).await;
        let tok = format!("brc-closed-{i}");
        let l = lease(&pool, &tok, &bot, &op, &m).await;
        assert!(is_round(&pool, &l).await, "open round before close");
        run(
            &pool,
            "update bg_job set status = $2 where id = $1::uuid",
            &[&j, status],
        )
        .await;
        assert!(!is_round(&pool, &l).await, "{status}");
        let a = tag(&cc::turn_credential_as_owner(&st, &bot, &op, &l, &tok)
            .await
            .unwrap());
        assert_eq!(a, "secret:wrong_channel", "{status}");
    }

    // ── C6-5. 정지된 grant → 회차 임대여도 grant_suspended(채널 거르개 말고는 그대로다).
    run(
        &pool,
        "update secret_grant set suspended_at = now() where agent_id = $1::uuid",
        &[&bot],
    )
    .await;
    let (_, m6, _) = round(&pool, &bot, "9").await;
    let (l, _, a) = exec(&bot, &m6).await;
    assert!(is_round(&pool, &l).await);
    assert_eq!(a, "secret:grant_suspended");
}
