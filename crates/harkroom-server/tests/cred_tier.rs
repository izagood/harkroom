//! 단계 고르기(`core/cred_tier.rs`) 재료 SQL 을 실제 스키마에서 본다 — security #2976 판정의 켜기 전 조건 C3·C4·C5.
//! - 단계 거름: 1단계 줄이 모든 기기에서 한도에 걸려야 2단계로 넘는다 · 1단계가 다 바쁘면 기다린다(넘기지 않는다).
//! - C3: 기기 로그인 줄은 제 기기에서만 쓰고, 238 뒤 새로 만들어 있음 줄이 없어도 쓴다.
//! - C4: 다른 채널 부여만 있는 키는 `T*` 가 되지 않는다.
//! - 주인 다른 기기·폐기된 기기의 있음 줄은 세지 않는다 · 낡은 기기(`last_seen_at` 2분 밖)도 세지 않는다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::cred_tier::{self as ct, Tier, TierRow};
use harkroom_server::core::lease_pick as cf;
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

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
        &[handle, kind],
    )
    .await
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, $2, $2 || '-hash', now()) returning id::text",
        &[owner, name],
    )
    .await
}

/// 풀 줄 — 주인 `owner` 의 기기 `op` 에서 만든 줄. 있음 줄은 따로 세운다.
async fn pool_line(pool: &PgPool, owner: &str, op: &str, name: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('ct-' || $3, 'pool', array['claude-code'], $2::uuid, 'claude-code', $3, $1::uuid) returning id::text",
        &[owner, op, name],
    )
    .await
}

/// 기기 로그인 줄 — 238 뒤에 만든 것처럼 있음 줄 없이.
async fn login_line(pool: &PgPool, owner: &str, op: &str, name: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('ct-' || $3, 'local', array['claude-code'], $2::uuid, $1::uuid) returning id::text",
        &[owner, op, name],
    )
    .await
}

async fn presence(pool: &PgPool, credential: &str, op: &str, usable: &str, capacity: &str) {
    run(
        pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) \
         values ($1::uuid, $2::uuid, $3::int, $4::int) \
         on conflict (credential_id, operator_id) do update set usable = excluded.usable, capacity = excluded.capacity",
        &[credential, op, usable, capacity],
    )
    .await;
}

/// 허용 줄 — 넣은 이 `added_by`, 단계 `tier`.
async fn allow(
    pool: &PgPool,
    agent: &str,
    credential: &str,
    position: &str,
    tier: &str,
    added_by: &str,
) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by, devices_open) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $4::smallint, $5::uuid, true)",
        &[agent, credential, position, tier, added_by],
    )
    .await;
    // 전부터 있던 줄 — 335 뒤에 새로 준 줄과 달리 모델이 없어도 돈다.
    run(
        pool,
        "update agent_exec_credential set needs_model = false where agent_id = $1::uuid",
        &[agent],
    )
    .await;
}

/// 한도 표지 — 기기 `op` 에 적는다(비우려면 빈 글).
async fn limit(pool: &PgPool, credential: &str, op: &str) {
    run(
        pool,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, nullif($2, '')::uuid, 'quota', now() + interval '10 minutes', now())",
        &[credential, op],
    )
    .await;
}

async fn load(pool: &PgPool, agent: &str, root: &str, op: &str, ch: &str) -> Vec<TierRow> {
    let mut conn = pool.acquire().await.unwrap();
    ct::load(&mut conn, agent, root, op, ch)
        .await
        .unwrap()
        .expect("허용 줄이 있고 고정이 없으면 재료가 나온다")
}

fn line<'a>(rows: &'a [TierRow], id: &str) -> &'a TierRow {
    rows.iter()
        .find(|r| r.row.id.as_deref() == Some(id))
        .expect("그 줄이 재료에 있다")
}

fn picked(t: &Tier) -> Option<String> {
    match t {
        Tier::Use { chosen, .. } => chosen.id().map(str::to_owned),
        _ => None,
    }
}

struct Fx {
    pool: PgPool,
    owner: String,
    bot: String,
    ch: String,
    other_ch: String,
    root: String,
}

async fn fixture(pool: PgPool, tag: &str) -> Fx {
    let owner = account(&pool, &format!("ct-owner-{tag}"), "human").await;
    let bot = account(&pool, &format!("ct-bot-{tag}"), "agent").await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[&format!("ct-{tag}")],
    )
    .await;
    let other_ch = one(
        &pool,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[&format!("ct-{tag}-other")],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&ch, &owner],
    )
    .await;
    Fx {
        pool,
        owner,
        bot,
        ch,
        other_ch,
        root,
    }
}

async fn connect() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

/// 1단계 풀 둘(기기 A·B) · 2단계 풀 하나. 단계 거름·바쁨 기다림·주인 다른 있음 줄·폐기 기기·낡은 기기.
#[tokio::test]
async fn tiers_move_on_only_when_every_first_tier_line_is_unusable_everywhere() {
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "tier").await;
    let p = &fx.pool;
    let a = operator(p, &fx.owner, "ct-a").await;
    let b = operator(p, &fx.owner, "ct-b").await;
    let one1 = pool_line(p, &fx.owner, &a, "one").await;
    let two = pool_line(p, &fx.owner, &a, "two").await;
    presence(p, &one1, &a, "1", "1").await;
    presence(p, &one1, &b, "1", "1").await;
    presence(p, &two, &a, "1", "1").await;
    allow(p, &fx.bot, &one1, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &two, "1", "2", &fx.owner).await;

    // 표지 없음 — 1단계.
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let t = ct::pick(&rows, &a, Some(&fx.ch));
    assert_eq!(picked(&t).as_deref(), Some(one1.as_str()));

    // 기기 A 에만 표지 — B 에서는 1단계가 살아 있으니 T* = 1, A 에서는 기다림(다음 단계로 안 넘김).
    limit(p, &one1, &a).await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(line(&rows, &one1).anywhere);
    assert_eq!(ct::pick(&rows, &a, Some(&fx.ch)), Tier::Wait { t_star: 1 });

    // B 가 폐기되면 B 의 있음 줄은 세지 않는다 → 1단계 모두 못 씀 → 2단계로 넘김.
    run(
        p,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(
        !line(&rows, &one1).anywhere,
        "폐기 기기의 있음 줄은 세지 않는다"
    );
    let t = ct::pick(&rows, &a, Some(&fx.ch));
    assert_eq!(picked(&t).as_deref(), Some(two.as_str()));
    match &t {
        Tier::Use { t_star, over, .. } => {
            assert_eq!(*t_star, 2);
            assert!(over.is_some(), "1단계를 건너뛰면 넘김 표시가 붙는다");
        }
        other => panic!("2단계를 써야 한다: {other:?}"),
    }

    // 주인이 다른 기기 C 의 있음 줄은 1단계를 살리지 못한다.
    let stranger = account(p, "ct-stranger-tier", "human").await;
    let c = operator(p, &stranger, "ct-c").await;
    presence(p, &one1, &c, "1", "1").await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(
        !line(&rows, &one1).anywhere,
        "주인 다른 기기의 있음 줄은 세지 않는다"
    );

    // 낡은 기기(심장박동 2분 밖)도 세지 않는다 — B 를 되살리되 오래 조용했던 것으로.
    run(
        p,
        "update operator set revoked_at = null, last_seen_at = now() - interval '10 minutes' where id = $1::uuid",
        &[&b],
    )
    .await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(
        !line(&rows, &one1).anywhere,
        "낡은 기기의 있음 줄은 세지 않는다"
    );
    run(
        p,
        "update operator set last_seen_at = now() where id = $1::uuid",
        &[&b],
    )
    .await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(
        line(&rows, &one1).anywhere,
        "B 가 살아나면 1단계가 다시 산다"
    );

    // 1단계가 B 에서만 살아 있고 B 에서 다 바쁘면 B 에서도 기다린다(2단계로 안 넘김).
    run(
        p,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, credential_id) \
         values (encode(sha256(convert_to('ct-busy', 'UTF8')), 'hex'), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '5 minutes', $5::uuid)",
        &[&fx.bot, &b, &fx.root, &fx.ch, &one1],
    )
    .await;
    let rows = load(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    assert_eq!(line(&rows, &one1).leases, 1);
    assert_eq!(ct::pick(&rows, &b, Some(&fx.ch)), Tier::Wait { t_star: 1 });
}

/// C3 — 238 뒤 만든 기기 로그인 줄(있음 줄 없음)은 제 기기에서 쓰고, 다른 기기에서는 못 쓴다(기다림).
#[tokio::test]
async fn device_login_line_without_presence_is_usable_on_its_own_device_only() {
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "login").await;
    let p = &fx.pool;
    let a = operator(p, &fx.owner, "ct-la").await;
    let b = operator(p, &fx.owner, "ct-lb").await;
    let login = login_line(p, &fx.owner, &a, "login").await;
    allow(p, &fx.bot, &login, "0", "1", &fx.owner).await;

    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let r = line(&rows, &login);
    assert!(
        r.here && r.anywhere,
        "있음 줄이 없어도 제 기기 로그인 줄은 쓴다"
    );
    assert_eq!(
        picked(&ct::pick(&rows, &a, Some(&fx.ch))).as_deref(),
        Some(login.as_str())
    );

    let rows = load(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    let r = line(&rows, &login);
    assert!(!r.here, "다른 기기에서는 이 기기 것이 아니다");
    assert_eq!(ct::pick(&rows, &b, Some(&fx.ch)), Tier::Wait { t_star: 1 });

    // security B1 — B 에 2단계 풀이 있어도 A 의 1단계 로그인이 살아 있으면 B 는 기다린다(긴급용으로 안 넘김).
    let z = pool_line(p, &fx.owner, &b, "loginfb").await;
    presence(p, &z, &b, "1", "1").await;
    allow(p, &fx.bot, &z, "1", "2", &fx.owner).await;
    let rows = load(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    assert!(line(&rows, &z).here);
    assert_eq!(ct::pick(&rows, &b, Some(&fx.ch)), Tier::Wait { t_star: 1 });

    // 그 기기에 표지가 서면 어디서든 못 씀 → 그때만 2단계로 넘어간다.
    limit(p, &login, &a).await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(!line(&rows, &login).anywhere);
    let rows = load(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    match ct::pick(&rows, &b, Some(&fx.ch)) {
        Tier::Use { t_star, over, .. } => {
            assert_eq!(t_star, 2);
            assert!(over.is_some(), "1단계를 다 못 써서 넘어온 줄");
        }
        t => panic!("2단계 풀을 써야 한다: {t:?}"),
    }
}

/// C4 — 다른 채널 부여만 있는 키는 `T*` 가 되지 않아, 이 채널에서는 다음 단계 줄로 답한다.
#[tokio::test]
async fn key_granted_only_in_another_channel_does_not_become_t_star() {
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "key").await;
    let p = &fx.pool;
    let a = operator(p, &fx.owner, "ct-ka").await;
    let secret = one(
        p,
        "insert into secret(name, kind, owner_account_id) values ('ct-key', 'text', $1::uuid) returning id::text",
        &[&fx.owner],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('ct-link', 'https://llm.example.com/v1', $1::uuid, 'ct-key', $2::uuid) returning id::text",
        &[&secret, &fx.owner],
    )
    .await;
    let key = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('ct-key-line', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    let pl = pool_line(p, &fx.owner, &a, "keyfb").await;
    presence(p, &pl, &a, "1", "1").await;
    allow(p, &fx.bot, &key, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &pl, "1", "2", &fx.owner).await;
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &fx.bot, &fx.other_ch, &fx.owner],
    )
    .await;

    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let k = line(&rows, &key);
    assert!(
        !k.here && !k.anywhere,
        "다른 채널 부여는 이 채널에서 세지 않는다"
    );
    assert_eq!(
        picked(&ct::pick(&rows, &a, Some(&fx.ch))).as_deref(),
        Some(pl.as_str()),
        "키가 T* 가 돼 늘 기다리지 않고 다음 단계로 답한다"
    );

    // 이 채널 부여가 생기면 키가 1단계로 산다.
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &fx.bot, &fx.ch, &fx.owner],
    )
    .await;
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let k = line(&rows, &key);
    assert!(k.here && k.anywhere);
}

/// X4a·security C2 — 「기다림」이면 턴이 시작되지 않는다: 1단계 로그인 줄이 기기 A 에만 있으면 기기 B 는 그 일을 잡지 않고
/// (작업은 판에 열린 채 남는다) 문지기도 닫힌다. A 는 잡는다.
#[tokio::test]
async fn tier_wait_keeps_the_turn_from_starting_on_a_device_without_the_first_tier() {
    use harkroom_server::core::work_claim;
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "x4a").await;
    let p = &fx.pool;
    let a = operator(p, &fx.owner, "ct-x4a-a").await;
    let b = operator(p, &fx.owner, "ct-x4a-b").await;
    let login = login_line(p, &fx.owner, &a, "x4alogin").await;
    allow(p, &fx.bot, &login, "0", "1", &fx.owner).await;
    // B 에는 2단계 풀만 — B 가 2단계로 넘겨 돌면 안 된다.
    let z = pool_line(p, &fx.owner, &b, "x4afb").await;
    presence(p, &z, &b, "1", "1").await;
    allow(p, &fx.bot, &z, "1", "2", &fx.owner).await;
    for op in [&a, &b] {
        run(
            p,
            "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&fx.bot, op],
        )
        .await;
        run(
            p,
            "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid) \
             on conflict do nothing",
            &[&fx.bot, op],
        )
        .await;
    }
    let work = one(
        p,
        "insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' \
           from (select gen_random_uuid() as id) g returning id::text",
        &[&fx.ch, &fx.root, &fx.bot, &fx.owner],
    )
    .await;

    // 문지기 — 꺼짐·그림자는 늘 연다(동작 그대로), on 이면 B 는 기다림 · A 는 연다.
    let mut conn = p.acquire().await.unwrap();
    for mode in [None, Some(ct::Mode::Shadow)] {
        let g = ct::gate_with(&mut conn, mode, &fx.bot, &fx.root, &b, &fx.ch)
            .await
            .unwrap();
        assert_eq!(g, ct::Gate::Go, "{mode:?}");
    }
    let on = Some(ct::Mode::On);
    let g = ct::gate_with(&mut conn, on, &fx.bot, &fx.root, &b, &fx.ch)
        .await
        .unwrap();
    assert_eq!(g, ct::Gate::Wait { t_star: 1 });
    let g = ct::gate_with(&mut conn, on, &fx.bot, &fx.root, &a, &fx.ch)
        .await
        .unwrap();
    assert_eq!(g, ct::Gate::Go);
    drop(conn);

    // 잡기 — on 에서 B 는 못 잡고 작업은 열린 채(잡은 줄 없음), A 는 잡는다.
    ct::enable(ct::Mode::On);
    let got = work_claim::claim_narrowed_with(p, true, &b, 1, None, None, Some(&fx.root))
        .await
        .unwrap()
        .unwrap();
    assert!(got.is_none(), "기다림인 기기는 그 일을 잡지 않는다");
    let claims = one(
        p,
        "select count(*)::text from work_claim where work_id = $1::uuid",
        &[&work],
    )
    .await;
    assert_eq!(claims, "0", "잡은 줄이 서지 않는다 — 턴이 시작되지 않는다");
    let got = work_claim::claim_narrowed_with(p, true, &a, 1, None, None, Some(&fx.root))
        .await
        .unwrap()
        .unwrap()
        .expect("1단계 줄이 있는 기기는 잡는다");
    assert_eq!(got.work_id, work);
}

/// X4a-2 — 여러 기기 잡기: 1단계 줄이 기기 A·B 모두에 있으면 배정(A)이 아닌 B 도 잡고, 갱신도 이어진다.
/// 꺼짐(배정 판)이면 B 는 못 잡고 갱신도 끊긴다. 회수된 기기·주인 다른 기기(개인 자격증명)는 여러 기기 판에서도 후보가 아니다.
#[tokio::test]
async fn multi_device_claim_opens_only_to_entitled_devices_in_the_first_tier() {
    use harkroom_server::core::work_claim;
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "x4a2").await;
    let p = &fx.pool;
    run(
        p,
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
        &[&fx.bot],
    )
    .await;
    let stranger = account(p, "ct-x4a2-stranger", "human").await;
    let a = operator(p, &fx.owner, "ct-x4a2-a").await;
    let b = operator(p, &fx.owner, "ct-x4a2-b").await;
    let c = operator(p, &stranger, "ct-x4a2-c").await;
    let d = operator(p, &fx.owner, "ct-x4a2-d").await;
    run(
        p,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&d],
    )
    .await;
    for (i, op) in [&a, &b].into_iter().enumerate() {
        let l = login_line(p, &fx.owner, op, &format!("x4a2login{i}")).await;
        allow(p, &fx.bot, &l, &i.to_string(), "1", &fx.owner).await;
    }
    for op in [&a, &b, &c, &d] {
        run(
            p,
            "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&fx.bot, op],
        )
        .await;
    }
    // 배정은 A 하나(에이전트마다 한 줄).
    run(
        p,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
        &[&fx.bot, &a],
    )
    .await;
    let work = one(
        p,
        "insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' \
           from (select gen_random_uuid() as id) g returning id::text",
        &[&fx.ch, &fx.root, &fx.bot, &fx.owner],
    )
    .await;

    // 후보 문장 — 단계 문지기 앞에서 자격만 본다.
    let cand = |sql: &'static str, op: String| {
        let p = p.clone();
        let root = fx.root.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(sql)
                .bind(op)
                .bind(None::<Vec<String>>)
                .bind(None::<&str>)
                .bind(root)
                .fetch_optional(&p)
                .await
                .unwrap()
                .map(|r| r.0)
        }
    };
    let multi = work_claim::multi_sql(work_claim::CANDIDATE_SQL);
    assert_eq!(
        cand(work_claim::CANDIDATE_SQL, a.clone()).await.as_deref(),
        Some(work.as_str())
    );
    assert!(
        cand(work_claim::CANDIDATE_SQL, b.clone()).await.is_none(),
        "배정 판: B 는 후보 아님"
    );
    assert_eq!(
        cand(multi, b.clone()).await.as_deref(),
        Some(work.as_str()),
        "여러 기기 판: B 도 후보"
    );
    assert!(
        cand(multi, c.clone()).await.is_none(),
        "개인 자격증명 — 주인 다른 기기는 후보 아님"
    );
    assert!(
        cand(multi, d.clone()).await.is_none(),
        "회수된 기기는 후보 아님"
    );

    // 잡기 — 단계 on. 배정 판이면 B 는 못 잡고, 여러 기기 판이면 잡는다(1단계 로그인 줄이 B 에도 있다).
    ct::enable(ct::Mode::On);
    let got = work_claim::claim_narrowed_multi(p, false, &b, 1, None, None, Some(&fx.root))
        .await
        .unwrap();
    assert!(got.is_none(), "꺼짐: 배정 아닌 기기는 잡지 않는다");
    let got = work_claim::claim_narrowed_multi(p, true, &b, 1, None, None, Some(&fx.root))
        .await
        .unwrap()
        .expect("여러 기기 판: 1단계 줄이 있는 B 가 잡는다");
    assert_eq!(got.work_id, work);
    let held = [work_claim::Held {
        work_id: work.clone(),
        attempts: got.attempts,
    }];

    // 갱신 — 잡을 때와 같은 판이어야 이어진다.
    let r = work_claim::renew_multi(p, true, false, &b, None, &held)
        .await
        .unwrap()
        .unwrap();
    assert!(r.is_empty(), "배정 판 갱신은 B 의 줄을 잇지 못한다");
    let r = work_claim::renew_multi(p, true, true, &b, None, &held)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r, vec![work.clone()], "여러 기기 판 갱신은 잇는다");

    // 이미 B 가 쥐고 있으니 A 는 같은 일을 잡지 못한다(한 일 한 줄).
    let got = work_claim::claim_narrowed_multi(p, true, &a, 1, None, None, Some(&fx.root))
        .await
        .unwrap();
    assert!(got.is_none(), "살아 있는 줄이 있으면 다른 기기는 못 잡는다");
}

/// 풀이 B 에만 있으면 A 는 스레드 임대를 B 에 양보한다 — B 가 실제로 할 수 있을 때만. B 가 꺼졌거나·허용에서 빠졌거나·쓸 계정이
/// 없으면 A 가 잡아 지금처럼 실패를 알린다. 이미 쥔 임대의 하트비트는 양보하지 않는다.
#[tokio::test]
async fn a_device_without_the_line_yields_the_thread_only_to_one_that_can_run_it() {
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "yield").await;
    let p = &fx.pool;
    let a = operator(p, &fx.owner, "ct-yield-a").await;
    let b = operator(p, &fx.owner, "ct-yield-b").await;
    let line = pool_line(p, &fx.owner, &b, "yieldpool").await;
    presence(p, &line, &b, "1", "1").await;
    allow(p, &fx.bot, &line, "0", "1", &fx.owner).await;
    run(
        p,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
        &[&fx.bot, &a],
    )
    .await;
    let allow_device = "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid) \
         on conflict do nothing";
    run(p, allow_device, &[&fx.bot, &a]).await;

    let yields = |op: String| {
        let (p, bot, ch, root) = (p.clone(), fx.bot.clone(), fx.ch.clone(), fx.root.clone());
        async move {
            let mut conn = p.acquire().await.unwrap();
            let ask = ct::ClaimAsk {
                agent: &bot,
                channel: &ch,
                root: &root,
                holder: "ct-holder",
                work: "",
                operator: &op,
            };
            ct::yields_claim(&mut conn, ask).await.unwrap()
        }
    };
    assert!(!yields(a.clone()).await, "B 가 이 에이전트를 돌릴 수 없다");
    run(p, allow_device, &[&fx.bot, &b]).await;
    assert!(yields(a.clone()).await, "B 가 할 수 있다");
    assert!(!yields(b.clone()).await, "줄이 있는 기기는 잡는다");

    presence(p, &line, &b, "0", "1").await;
    assert!(!yields(a.clone()).await, "B 에 쓸 계정이 없다");
    presence(p, &line, &b, "1", "1").await;
    let seen = "update operator set last_seen_at = now() - $2::interval where id = $1::uuid";
    run(p, seen, &[&b, "10 minutes"]).await;
    assert!(!yields(a.clone()).await, "B 가 꺼졌다");
    run(p, seen, &[&b, "0 seconds"]).await;
    assert!(yields(a.clone()).await);

    // B 가 배정을 거절 중이면 서버는 모른다 — 상한까지 아무도 안 잡으면 A 가 잡아 실패를 알린다.
    let clock = std::sync::Mutex::new(ct::YieldClock::default());
    let t0 = std::time::Instant::now();
    let within = |secs: u64| {
        let (p, bot, ch, root, a) = (
            p.clone(),
            fx.bot.clone(),
            fx.ch.clone(),
            fx.root.clone(),
            a.clone(),
        );
        let clock = &clock;
        async move {
            let mut conn = p.acquire().await.unwrap();
            let ask = ct::ClaimAsk {
                agent: &bot,
                channel: &ch,
                root: &root,
                holder: "ct-holder",
                work: "",
                operator: &a,
            };
            let now = t0 + std::time::Duration::from_secs(secs);
            ct::yields_claim_within(&mut conn, ask, clock, now)
                .await
                .unwrap()
        }
    };
    assert!(within(0).await);
    assert!(within(119).await);
    assert!(!within(120).await, "상한이 지나면 A 가 잡는다");
    assert!(!within(720).await, "드물게 물어도 다시 세지 않는다");
    // B 가 도는 동안에는 세지 않는다 — 끝난 뒤 새로 2분이다.
    let other = "insert into agent_thread_claim (agent_id, channel_id, thread_root_id, holder, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'ct-other', now() + interval '90 seconds')";
    run(p, other, &[&fx.bot, &fx.ch, &fx.root]).await;
    assert!(within(730).await, "B 가 돌리는 중");
    run(
        p,
        "delete from agent_thread_claim where agent_id = $1::uuid",
        &[&fx.bot],
    )
    .await;
    assert!(within(1000).await, "B 가 끝난 뒤 새로 센다");
    assert!(!within(1120).await);
    clock.lock().unwrap().forget(&fx.bot, &fx.ch, &fx.root);
    assert!(within(1130).await, "누가 잡은 뒤에는 새로 센다");
    assert!(within(1130 + 901).await, "오래 안 물었으면 새로 센다");

    // 앞 요청이 아무도 안 잡은 채 사라지고 같은 스레드에 새 요청이 왔다 — 시계는 지났어도 새 요청은 제 2분을 받는다.
    assert!(!within(2200).await, "기다리는 요청이 없으면 시계만 본다");
    run(
        p,
        "insert into wake(account_id, message_id, reason, origin, created_at) \
         values ($1::uuid, $2::uuid, 'mention', 'human_reply', now() - interval '10 seconds')",
        &[&fx.bot, &fx.root],
    )
    .await;
    assert!(
        within(2201).await,
        "새 요청은 앞 요청의 시간을 이어받지 않는다"
    );
    let age = "update wake set created_at = now() - $2::interval where account_id = $1::uuid";
    run(p, age, &[&fx.bot, "3 minutes"]).await;
    assert!(!within(2202).await, "그 요청도 2분을 넘기면 A 가 잡는다");
    run(p, age, &[&fx.bot, "0 seconds"]).await;
    let close = "update wake set state = 'done', closed_at = now() where account_id = $1::uuid";
    run(p, close, &[&fx.bot]).await;
    assert!(!within(2203).await, "닫힌 요청은 보지 않는다");

    run(
        p,
        "insert into agent_thread_claim (agent_id, channel_id, thread_root_id, holder, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'ct-holder', now() + interval '90 seconds')",
        &[&fx.bot, &fx.ch, &fx.root],
    )
    .await;
    assert!(!yields(a.clone()).await, "이미 쥔 임대의 하트비트");
}

/// X4b — 반납 알림 받을 기기: 끝난 임대의 풀 줄을 **가진**(있음, 주인 같음, 쓸 수 있음) 살아 있는 기기 가운데 그 에이전트를
/// 잡을 **자격이 있는** 기기만. 배정 판이면 배정 기기만, 여러 기기 판이면 허용된 다른 기기도. 알림을 안 밝힌 기기·주인 다른 기기·
/// 계정 0 기기·회수된 기기·끝나지 않은 임대·열린 작업 없음은 알리지 않는다.
#[tokio::test]
async fn release_nudge_goes_to_holders_that_may_claim_the_agent() {
    use harkroom_server::core::release_nudge;
    let Some(pool) = connect().await else { return };
    let fx = fixture(pool, "x4b").await;
    let p = &fx.pool;
    let stranger = account(p, "ct-x4b-stranger", "human").await;
    let a = operator(p, &fx.owner, "ct-x4b-a").await;
    let b = operator(p, &fx.owner, "ct-x4b-b").await;
    let c = operator(p, &stranger, "ct-x4b-c").await;
    let d = operator(p, &fx.owner, "ct-x4b-d").await;
    let e = operator(p, &fx.owner, "ct-x4b-e").await;
    let n = operator(p, &fx.owner, "ct-x4b-n").await;
    run(
        p,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&e],
    )
    .await;
    let line = pool_line(p, &fx.owner, &a, "x4bpool").await;
    allow(p, &fx.bot, &line, "0", "1", &fx.owner).await;
    for (op, usable) in [(&a, "1"), (&b, "1"), (&c, "1"), (&d, "0"), (&e, "1")] {
        presence(p, &line, op, usable, "1").await;
    }
    for op in [&a, &b, &c, &d, &e, &n] {
        run(
            p,
            "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&fx.bot, op],
        )
        .await;
    }
    run(
        p,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
        &[&fx.bot, &a],
    )
    .await;
    let lease = one(
        p,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, credential_id) \
         values (encode(sha256(convert_to('ct-x4b', 'UTF8')), 'hex'), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '5 minutes', $5::uuid) \
         returning id::text",
        &[&fx.bot, &a, &fx.root, &fx.ch, &line],
    )
    .await;
    let all: Vec<String> = [&a, &b, &c, &d, &e, &n]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let ops = |v: Vec<(String, String)>| {
        let mut o: Vec<String> = v
            .into_iter()
            .inspect(|(_, ag)| assert_eq!(ag, &fx.bot, "알림은 그 에이전트 id 뿐"))
            .map(|(op, _)| op)
            .collect();
        o.sort();
        o
    };

    // 끝나지 않은 임대 — 아무 기기에도.
    let got = release_nudge::targets(p, &lease, &all, true).await.unwrap();
    assert!(got.is_empty(), "살아 있는 임대는 반납이 아니다");
    run(
        p,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&lease],
    )
    .await;
    // 열린 작업이 없으면 알리지 않는다.
    let got = release_nudge::targets(p, &lease, &all, true).await.unwrap();
    assert!(got.is_empty(), "잡을 일이 없으면 알리지 않는다");
    run(
        p,
        "insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id, requester_account_id, state) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid, 'open' from (select gen_random_uuid() as id) g",
        &[&fx.ch, &fx.root, &fx.bot, &fx.owner],
    )
    .await;

    // 배정 판 — 배정 기기 A 만.
    let got = ops(release_nudge::targets(p, &lease, &all, false)
        .await
        .unwrap());
    assert_eq!(got, vec![a.clone()]);
    // 여러 기기 판 — 있음·주인 같음·계정 있음·안 회수인 A·B. C(주인 다름)·D(계정 0)·E(회수)·N(있음 없음)은 아니다.
    let got = ops(release_nudge::targets(p, &lease, &all, true).await.unwrap());
    let mut want = vec![a.clone(), b.clone()];
    want.sort();
    assert_eq!(got, want);
    // 알림을 받겠다고 밝힌(붙어 있는) 기기 안에서만.
    let got = ops(
        release_nudge::targets(p, &lease, std::slice::from_ref(&b), true)
            .await
            .unwrap(),
    );
    assert_eq!(got, vec![b.clone()]);
    assert!(
        release_nudge::targets(p, &lease, &[], true)
            .await
            .unwrap()
            .is_empty()
    );
}

/// 기기 로그인 줄 — 받는 하네스 `harnesses`(쉼표).
async fn login_line_for(
    pool: &PgPool,
    owner: &str,
    op: &str,
    name: &str,
    harnesses: &str,
) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('ct-' || $3, 'local', string_to_array($4, ','), $2::uuid, $1::uuid) returning id::text",
        &[owner, op, name, harnesses],
    )
    .await
}

async fn load_multi(pool: &PgPool, agent: &str, root: &str, op: &str, ch: &str) -> Vec<TierRow> {
    let mut conn = pool.acquire().await.unwrap();
    ct::load_with(&mut conn, agent, root, op, ch, true)
        .await
        .unwrap()
        .expect("허용 줄이 있고 고정이 없으면 재료가 나온다")
}

/// X5b·H2 — 후보가 (자격, 줄 하네스)다: 집합 밖 하네스 줄은 허용 안 함이고, 자리 2 부터는 그 기기에 깔린 하네스만 이 기기 후보다.
/// 꺼짐 판(`load`)은 첫 하네스 하나로 지금 그대로 고른다. 임대 발급(`on` ∧ 권한)은 고른 하네스를 임대에 적고 답에 싣는다.
#[tokio::test]
async fn harness_set_picks_installed_harness_and_records_it_on_the_lease() {
    let Some(pool) = connect().await else {
        return;
    };
    let fx = fixture(pool, "x5b").await;
    let p = &fx.pool;
    // 하네스 집합: claude-code(첫) · codex · opencode. pi 는 집합 밖.
    run(
        p,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2), ($1::uuid, 'opencode', 3)",
        &[&fx.bot],
    )
    .await;
    let a = operator(p, &fx.owner, "ct-x5b-a").await;
    let b = operator(p, &fx.owner, "ct-x5b-b").await;
    // A 에만 codex 가 깔렸다. opencode 는 어디에도 없다.
    run(
        p,
        "insert into operator_capability(operator_id, body) values \
         ($1::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true},\"opencode\":{\"installed\":false}}}'::jsonb), \
         ($2::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":false}}}'::jsonb)",
        &[&a, &b],
    )
    .await;
    // 줄은 모두 기기 A 의 로그인 줄이다(기기 B 는 A 의 줄을 못 쓴다 — 1단계가 A 에서 살아 있으면 B 는 기다린다).
    // H2(D1) — 줄 하나 = (자격, 줄 하네스) 후보 하나. k1 은 codex·opencode 를 받지만 줄 하네스는 247 채우기 규칙으로
    // codex(기본 하네스 claude-code 가 목록 밖 → 첫 하네스) 하나다. opencode 후보는 따로 ko 줄로 둔다.
    let k1 = login_line_for(p, &fx.owner, &a, "x5b-k1", "codex,opencode").await;
    let kp = login_line_for(p, &fx.owner, &a, "x5b-kp", "pi").await;
    let k2 = login_line_for(p, &fx.owner, &a, "x5b-k2", "claude-code").await;
    let ko = login_line_for(p, &fx.owner, &a, "x5b-ko", "opencode").await;
    allow(p, &fx.bot, &k1, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &kp, "1", "1", &fx.owner).await;
    allow(p, &fx.bot, &k2, "2", "2", &fx.owner).await;
    allow(p, &fx.bot, &ko, "3", "1", &fx.owner).await;
    // H1(D3) — 줄을 넣으면 줄 하네스(pi)가 집합에 저절로 든다. 「집합 밖 하네스」를 보려고 주인이 집합에서 뺀 판을 만든다.
    assert_eq!(
        one(
            p,
            "select count(*)::text from agent_harness where agent_id = $1::uuid and harness = 'pi'",
            &[&fx.bot]
        )
        .await,
        "1",
        "줄 하네스는 집합에 저절로 든다"
    );
    run(
        p,
        "delete from agent_harness where agent_id = $1::uuid and harness = 'pi'",
        &[&fx.bot],
    )
    .await;

    // ── 꺼짐 판: 첫 하네스(claude-code) 하나 — 1단계 줄은 하네스가 안 맞아 2단계 k2 로(지금 그대로).
    let rows = load(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    assert!(rows.iter().all(|r| r.row.harness == "claude-code"));
    match ct::pick(&rows, &a, Some(&fx.ch)) {
        Tier::Use {
            chosen,
            harness,
            t_star,
            ..
        } => {
            assert_eq!(chosen.id(), Some(k2.as_str()));
            assert_eq!(harness, "claude-code");
            assert_eq!(t_star, 2);
        }
        other => panic!("{other:?}"),
    }

    // ── 집합 판, 기기 A(codex 깔림): (codex, k1) 이 1단계에서 골린다.
    let rows = load_multi(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    // H2 — 「집합 × 줄」 곱이 없다: 줄마다 후보 하나. k1 은 codex 하나뿐이다.
    let k1_rows: Vec<&str> = rows
        .iter()
        .filter(|r| r.row.id.as_deref() == Some(k1.as_str()))
        .map(|r| r.row.harness.as_str())
        .collect();
    assert_eq!(k1_rows, ["codex"], "줄 하나 = 후보 하나(줄 하네스)");
    // H2(security #3) — 집합 밖 하네스 줄은 후보 목록에 남되 허용 안 함(harness_ok 거짓)이라 고르기·T* 에 안 든다.
    let pi = rows
        .iter()
        .find(|r| r.row.id.as_deref() == Some(kp.as_str()))
        .expect("pi 줄");
    assert_eq!(pi.row.harness, "pi");
    assert!(!pi.row.harness_ok, "집합 밖 하네스 줄은 허용 안 함");
    let oc = rows
        .iter()
        .find(|r| r.row.id.as_deref() == Some(ko.as_str()) && r.row.harness == "opencode")
        .expect("opencode 후보 줄");
    assert!(
        !oc.here && !oc.anywhere,
        "어디에도 안 깔린 하네스는 이 기기·T* 후보가 아니다"
    );
    match ct::pick(&rows, &a, Some(&fx.ch)) {
        Tier::Use {
            chosen,
            harness,
            t_star,
            ..
        } => {
            assert_eq!(chosen.id(), Some(k1.as_str()));
            assert_eq!(harness, "codex");
            assert_eq!(t_star, 1);
        }
        other => panic!("{other:?}"),
    }

    // ── 집합 판, 기기 B: 1단계(codex, k1)는 A 에서 쓸 수 있으니 기다린다 — 2단계로 넘기지 않는다.
    let rows = load_multi(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    assert_eq!(ct::pick(&rows, &b, Some(&fx.ch)), Tier::Wait { t_star: 1 });

    // ── 임대 발급(on ∧ 권한): 고른 하네스를 임대에 적고 답(LeasePick)에 싣는다.
    ct::enable(ct::Mode::On);
    ct::enable_harness_pick();
    let lease = one(
        p,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ('x5b-h', $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '10 minutes') returning id::text",
        &[&fx.bot, &a, &fx.root, &fx.ch],
    )
    .await;
    let mut tx = p.begin().await.unwrap();
    let got = cf::pick_for_lease(
        &mut tx,
        &cf::Turn {
            lease_id: &lease,
            agent_id: &fx.bot,
            operator_id: &a,
            channel_id: &fx.ch,
            thread_root_id: &fx.root,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(cf::lease_harness(Some(&got)), Some("codex"));
    assert_eq!(
        one(
            p,
            "select coalesce(harness, '') || '/' || coalesce(credential_id::text, '') from secret_turn_lease where id = $1::uuid",
            &[&lease]
        )
        .await,
        format!("codex/{k1}")
    );
}

/// X5b security 막음 1 — 「어디서든」은 (하네스, 자격) 짝이다. 로그인 기기(A) ≠ 설치 기기(B)면 1단계 (codex, A 로그인)은
/// 어디서도 못 쓴다(anywhere 거짓) → T*=2 로 넘어간다. 다른 기기(남의 기기 포함)의 설치 보고가 넘김 판정을 바꾸지 않는다.
#[tokio::test]
async fn harness_anywhere_is_judged_on_the_credentials_own_device() {
    let Some(pool) = connect().await else {
        return;
    };
    let fx = fixture(pool, "x5b-pair").await;
    let p = &fx.pool;
    run(
        p,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2)",
        &[&fx.bot],
    )
    .await;
    let a = operator(p, &fx.owner, "ct-x5bp-a").await;
    let b = operator(p, &fx.owner, "ct-x5bp-b").await;
    // 남의 기기 X 에도 codex 가 깔렸다 — 예전 판은 이것만으로 anywhere=참이었다.
    let stranger = account(p, "ct-x5bp-stranger", "human").await;
    let x = operator(p, &stranger, "ct-x5bp-x").await;
    // codex 는 B·X 에만. 로그인 줄은 A 에(codex 만 받음). 2단계는 B 의 로그인 줄(claude-code).
    run(
        p,
        "insert into operator_capability(operator_id, body) values \
         ($1::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":false}}}'::jsonb), \
         ($2::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb), \
         ($3::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb)",
        &[&a, &b, &x],
    )
    .await;
    let k1 = login_line_for(p, &fx.owner, &a, "x5bp-k1", "codex").await;
    let k2 = login_line_for(p, &fx.owner, &b, "x5bp-k2", "claude-code").await;
    allow(p, &fx.bot, &k1, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &k2, "1", "2", &fx.owner).await;

    for op in [&a, &b] {
        let rows = load_multi(p, &fx.bot, &fx.root, op, &fx.ch).await;
        let r1 = rows
            .iter()
            .find(|r| r.row.id.as_deref() == Some(k1.as_str()) && r.row.harness == "codex")
            .expect("(codex, k1) 후보 줄");
        assert!(
            !r1.anywhere,
            "로그인 기기 A 에 codex 가 없으면 (codex, k1) 은 어디서도 못 쓴다"
        );
    }
    // 기기 B: 1단계가 어디서도 못 쓰니 기다리지 않고 2단계 (claude-code, k2) 로 넘어간다.
    let rows = load_multi(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    match ct::pick(&rows, &b, Some(&fx.ch)) {
        Tier::Use {
            chosen,
            harness,
            t_star,
            ..
        } => {
            assert_eq!(chosen.id(), Some(k2.as_str()));
            assert_eq!(harness, "claude-code");
            assert_eq!(t_star, 2);
        }
        other => panic!("{other:?}"),
    }

    // A 에 codex 를 깔면 그때는 1단계가 살아난다 — B 는 기다린다(넘기지 않는다).
    run(
        p,
        "update operator_capability set body = '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb where operator_id = $1::uuid",
        &[&a],
    )
    .await;
    let rows = load_multi(p, &fx.bot, &fx.root, &b, &fx.ch).await;
    assert_eq!(ct::pick(&rows, &b, Some(&fx.ch)), Tier::Wait { t_star: 1 });
}

/// X5b security 낮음 — 기기 안 적은 자격(키 — 기기 안 적은 부여 · 기기 없는 로컬도 같은 `h_run`)의 「어디서든」(`h_run`)은 잡기 `entitled!` 와 같은 기기 범위다.
/// codex 가 허용 표에만 있는 기기 B 에 깔렸고 배정은 A 다: 여러 기기 잡기가 꺼져 있으면 B 는 그 에이전트를 못 잡으니
/// 1단계 (codex, 로컬)은 anywhere=거짓 → 2단계로 넘어간다. 여러 기기 잡기가 켜지면 B 도 잡을 수 있으니 1단계가 살아 있다.
#[tokio::test]
async fn harness_on_allow_only_device_counts_only_when_multi_device_claim_is_on() {
    let Some(pool) = connect().await else {
        return;
    };
    let fx = fixture(pool, "x5b-hagent").await;
    let p = &fx.pool;
    run(
        p,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2)",
        &[&fx.bot],
    )
    .await;
    let a = operator(p, &fx.owner, "ct-x5bh-a").await;
    let b = operator(p, &fx.owner, "ct-x5bh-b").await;
    // codex 는 B 에만. A·B 둘 다 허용 표에 있고, 배정은 A 하나.
    run(
        p,
        "insert into operator_capability(operator_id, body) values \
         ($1::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":false}}}'::jsonb), \
         ($2::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb)",
        &[&a, &b],
    )
    .await;
    for op in [&a, &b] {
        run(
            p,
            "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&fx.bot, op],
        )
        .await;
    }
    run(
        p,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
        &[&fx.bot, &a],
    )
    .await;
    // 1단계: 키 줄(codex 만 받음) — 기기 안 적은 부여(이 채널). 2단계: A 의 로그인 줄(claude-code).
    let secret = one(
        p,
        "insert into secret(name, kind, owner_account_id) values ('ct-x5bh-key', 'text', $1::uuid) returning id::text",
        &[&fx.owner],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('ct-x5bh-link', 'https://llm.example.com/v1', $1::uuid, 'ct-x5bh-key', $2::uuid) returning id::text",
        &[&secret, &fx.owner],
    )
    .await;
    let k1 = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('ct-x5bh-k1', 'key', array['codex'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &fx.bot, &fx.ch, &fx.owner],
    )
    .await;
    let k2 = login_line_for(p, &fx.owner, &a, "x5bh-k2", "claude-code").await;
    allow(p, &fx.bot, &k1, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &k2, "1", "2", &fx.owner).await;

    let load_dev = |multi_device: bool| {
        let (bot, root, ch, a) = (fx.bot.clone(), fx.root.clone(), fx.ch.clone(), a.clone());
        async move {
            let mut conn = p.acquire().await.unwrap();
            ct::load_with_devices(&mut conn, &bot, &root, &a, &ch, true, multi_device)
                .await
                .unwrap()
                .expect("재료가 나온다")
        }
    };
    let codex_k1 = |rows: &[TierRow]| {
        rows.iter()
            .find(|r| r.row.id.as_deref() == Some(k1.as_str()) && r.row.harness == "codex")
            .expect("(codex, k1) 후보 줄")
            .anywhere
    };

    // 여러 기기 잡기 꺼짐 — B 는 배정이 아니라 못 잡는다 → 1단계는 어디서도 못 씀 → A 가 2단계 (claude-code, k2) 로 넘어간다.
    let rows = load_dev(false).await;
    assert!(
        !codex_k1(&rows),
        "허용 표에만 있는 기기의 설치는 여러 기기 잡기 꺼짐이면 세지 않는다"
    );
    match ct::pick(&rows, &a, Some(&fx.ch)) {
        Tier::Use {
            chosen,
            harness,
            t_star,
            ..
        } => {
            assert_eq!(chosen.id(), Some(k2.as_str()));
            assert_eq!(harness, "claude-code");
            assert_eq!(t_star, 2);
        }
        other => panic!("{other:?}"),
    }

    // 여러 기기 잡기 켬 — B 도 잡을 수 있다 → 1단계가 살아 있다 → A 는 기다린다(넘기지 않는다).
    let rows = load_dev(true).await;
    assert!(
        codex_k1(&rows),
        "여러 기기 잡기가 켜지면 허용 표 기기의 설치도 센다"
    );
    assert_eq!(ct::pick(&rows, &a, Some(&fx.ch)), Tier::Wait { t_star: 1 });

    // 배정 기기 A 에 codex 를 깔면 꺼짐 판에서도 1단계가 살아난다 — A 가 그 자리에서 쓴다.
    run(
        p,
        "update operator_capability set body = '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb where operator_id = $1::uuid",
        &[&a],
    )
    .await;
    let rows = load_dev(false).await;
    assert!(codex_k1(&rows));
    match ct::pick(&rows, &a, Some(&fx.ch)) {
        Tier::Use { chosen, t_star, .. } => {
            assert_eq!(chosen.id(), Some(k1.as_str()));
            assert_eq!(t_star, 1);
        }
        other => panic!("{other:?}"),
    }
}

/// P2 security ①(소유자 결정 a) — 스레드 모델의 하네스(하네스 선호)는 단계를 건너뛰지 못한다. 1단계(claude-code)가 한도가
/// 아니면 하네스 선호가 codex 라도 2단계 codex 줄로 넘어가지 않는다 — 고르기·문지기·임대 발급이 모두. 1단계가 한도가 되면
/// 그때 2단계에서 그 하네스 줄을 먼저 본다.
#[tokio::test]
async fn harness_preference_never_skips_first_tier() {
    let Some(pool) = connect().await else {
        return;
    };
    let fx = fixture(pool, "p2h").await;
    let p = &fx.pool;
    run(
        p,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2)",
        &[&fx.bot],
    )
    .await;
    let a = operator(p, &fx.owner, "ct-p2h-a").await;
    run(
        p,
        "insert into operator_capability(operator_id, body) values \
         ($1::uuid, '{\"harnesses\":{\"claude-code\":{\"installed\":true},\"codex\":{\"installed\":true}}}'::jsonb)",
        &[&a],
    )
    .await;
    let t1 = login_line_for(p, &fx.owner, &a, "p2h-t1", "claude-code").await;
    let t2 = login_line_for(p, &fx.owner, &a, "p2h-t2", "codex").await;
    allow(p, &fx.bot, &t1, "0", "1", &fx.owner).await;
    allow(p, &fx.bot, &t2, "1", "2", &fx.owner).await;
    // 채널 멤버가 모델을 고르면 그때의 하네스가 저절로 적힌다 — 주인이 아니어도.
    run(
        p,
        "insert into thread_agent_model(thread_root_id, agent_id, harness, model, set_by_kind) \
         values ($1::uuid, $2::uuid, 'codex', 'gpt-5', 'human')",
        &[&fx.root, &fx.bot],
    )
    .await;

    let mut conn = p.acquire().await.unwrap();
    let pref = ct::load_pref_or_none(&mut conn, &fx.bot, &fx.root, true)
        .await
        .unwrap();
    assert_eq!(pref.harness.as_deref(), Some("codex"));
    assert_eq!(pref.credential_id, None);
    let off = ct::load_pref_or_none(&mut conn, &fx.bot, &fx.root, false)
        .await
        .unwrap();
    assert_eq!(
        off.harness, None,
        "하네스 집합 판이 아니면 하네스 선호를 읽지 않는다"
    );
    drop(conn);

    let rows = load_multi(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let (t, out) = ct::pick_with(&rows, &pref, &a, Some(&fx.ch));
    match &t {
        Tier::Use {
            chosen,
            harness,
            t_star,
            ..
        } => {
            assert_eq!(
                chosen.id(),
                Some(t1.as_str()),
                "1단계에 남은 한도가 있으면 1단계"
            );
            assert_eq!((harness.as_str(), *t_star), ("claude-code", 1));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(out, ct::PrefOut::Miss(ct::Miss::NoHarness));

    // 임대 발급(on ∧ 권한)도 같은 답 — 2단계 codex 줄로 넘어가지 않는다.
    ct::enable(ct::Mode::On);
    ct::enable_harness_pick();
    let issue = |tag: &'static str| {
        let (bot, a, root, ch) = (fx.bot.clone(), a.clone(), fx.root.clone(), fx.ch.clone());
        async move {
            let lease = one(
                p,
                "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
                 values ($5, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '10 minutes') returning id::text",
                &[&bot, &a, &root, &ch, tag],
            )
            .await;
            let mut tx = p.begin().await.unwrap();
            let got = cf::pick_for_lease(
                &mut tx,
                &cf::Turn {
                    lease_id: &lease,
                    agent_id: &bot,
                    operator_id: &a,
                    channel_id: &ch,
                    thread_root_id: &root,
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            run(
                p,
                "update secret_turn_lease set ended_at = now() where id = $1::uuid",
                &[&lease],
            )
            .await;
            one(
                p,
                "select coalesce(harness, '') || '/' || coalesce(credential_id::text, '') from secret_turn_lease where id = $1::uuid",
                &[&lease],
            )
            .await
            .to_owned()
                + if matches!(got, cf::LeasePick::Noted { .. }) { "" } else { "!" }
        }
    };
    assert_eq!(issue("p2h-1").await, format!("claude-code/{t1}"));

    // 1단계가 한도가 되면 그때 2단계 — 거기서는 하네스 선호(codex) 줄.
    limit(p, &t1, &a).await;
    let rows = load_multi(p, &fx.bot, &fx.root, &a, &fx.ch).await;
    let (t, out) = ct::pick_with(&rows, &pref, &a, Some(&fx.ch));
    assert_eq!(out, ct::PrefOut::Hit);
    assert!(matches!(&t, Tier::Use { t_star: 2, harness, .. } if harness == "codex"));
    assert_eq!(issue("p2h-2").await, format!("codex/{t2}"));
}

/// 임대 표의 부분 색인 둘(348)은 고르기의 **답을 바꾸지 않고** 읽는 양만 줄인다 — 색인이 있을 때와 없을 때 재료 줄이 같고, 일반 계획이
/// 두 색인을 짚는다. 끝난 임대·만료된 임대·남의 기기·알린 지 오래된 표지·다른 에이전트가 알린 표지를 섞는다.
#[tokio::test]
async fn lease_indexes_change_the_plan_not_the_answer() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = account(&pool, "ctidx-owner", "human").await;
    let agent = account(&pool, "ctidx-agent", "agent").await;
    let other = account(&pool, "ctidx-other", "agent").await;
    let op = operator(&pool, &owner, "ctidx-op").await;
    let far = operator(&pool, &owner, "ctidx-far").await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('ctidx', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'r', 'user') returning id::text",
        &[&ch, &owner],
    )
    .await;
    let mut lines = vec![];
    for (i, name) in ["ctidx-1", "ctidx-2", "ctidx-3", "ctidx-4"]
        .iter()
        .enumerate()
    {
        let c = pool_line(&pool, &owner, &op, name).await;
        presence(&pool, &c, &op, "3", "4").await;
        presence(&pool, &c, &far, "3", "4").await;
        allow(&pool, &agent, &c, &i.to_string(), "1", &owner).await;
        run(
            &pool,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
             values ($1::uuid, $2::uuid, 'auth', now() + interval '10 minutes', now())",
            &[&c, &op],
        )
        .await;
        lines.push(c);
    }
    // 임대 — (에이전트, 자격 자리, 기기, 끝났나, 만료까지 분, 알린 지 분, 줄 수). 끝난 것이 거의 다다.
    type Lease<'a> = (&'a str, usize, &'a str, bool, i32, Option<i32>, i32);
    let leases: [Lease; 9] = [
        (&agent, 0, &op, false, 30, None, 3),    // 도는 임대 셋
        (&agent, 0, &op, false, -5, None, 2),    // 안 끝났지만 만료
        (&agent, 0, &far, false, 30, None, 2),   // 남의 기기
        (&other, 1, &op, false, 30, None, 1),    // 다른 에이전트의 임대도 센다
        (&agent, 1, &op, true, 30, Some(5), 1),  // 이 에이전트가 방금 알림 → 2번 줄은 막힌다
        (&agent, 2, &op, true, 30, Some(40), 1), // 알린 지 오래됨
        (&other, 3, &op, true, 30, Some(5), 1),  // 다른 에이전트가 알림
        (&agent, 0, &op, true, 30, None, 3000),
        (&other, 1, &op, true, 30, None, 3000),
    ];
    for (who, c, dev, ended, left, noted, n) in leases {
        sqlx::query(
            "with m as (insert into message(channel_id, thread_root_id, author_id, body, kind) \
                        select $1::uuid, $2::uuid, $3::uuid, 'x', 'user' from generate_series(1, $9::int) returning id) \
             insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                           credential_id, harness, expires_at, ended_at, limit_noted_at) \
             select m.id::text, $3::uuid, $4::uuid, m.id, $1::uuid, $2::uuid, $5::uuid, 'claude-code', \
                    now() + make_interval(mins => $6::int), case when $7::boolean then now() end, \
                    now() - make_interval(mins => $8::int) from m",
        )
        .bind(&ch)
        .bind(&root)
        .bind(who)
        .bind(dev)
        .bind(&lines[c])
        .bind(left)
        .bind(ended)
        .bind(noted)
        .bind(n)
        .execute(&pool)
        .await
        .unwrap();
    }
    run(&pool, "analyze secret_turn_lease", &[]).await;
    let mut conn = pool.acquire().await.unwrap();
    run(&pool, "select 1", &[]).await;
    sqlx::raw_sql("set plan_cache_mode = force_generic_plan")
        .execute(&mut *conn)
        .await
        .unwrap();
    let args = format!("'{agent}', '{root}', '{op}', '{ch}', false");
    let mut before = vec![];
    for round in ["with", "without"] {
        if round == "without" {
            sqlx::raw_sql(
                "drop index secret_turn_lease_limit_noted_idx; drop index secret_turn_lease_live_cred_idx",
            )
            .execute(&mut *conn)
            .await
            .unwrap();
        }
        let mut answers = vec![];
        for (i, base) in [ct::TIER_SQL, ct::TIER_SQL_KEY_RUN, ct::TIER_SQL_MULTI]
            .into_iter()
            .enumerate()
        {
            let sql = ct::with_login_missing(base);
            let name = format!("ctidx_{round}_{i}");
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!("prepare {name} as {sql}")))
                .execute(&mut *conn)
                .await
                .unwrap();
            let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "explain execute {name}({args})"
            )))
            .persistent(false)
            .fetch_all(&mut *conn)
            .await
            .unwrap();
            let plan = plan.join("\n");
            for idx in [
                "secret_turn_lease_limit_noted_idx",
                "secret_turn_lease_live_cred_idx",
            ] {
                assert_eq!(plan.contains(idx), round == "with", "{idx}: {plan}");
            }
            // 줄을 통째로 글자로 견준다(칸이 늘어도 빠뜨리지 않게).
            let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "with t as materialized ({}) select t::text from t",
                sql.replace("$1", &format!("'{agent}'"))
                    .replace("$2", &format!("'{root}'"))
                    .replace("$3", &format!("'{op}'"))
                    .replace("$4", &format!("'{ch}'"))
                    .replace("$5", "'false'")
            )))
            .persistent(false)
            .fetch_all(&mut *conn)
            .await
            .unwrap();
            assert_eq!(rows.len(), 4);
            answers.push(rows);
        }
        if round == "with" {
            before = answers;
        } else {
            assert_eq!(before, answers);
        }
    }
    // 답이 자료를 실제로 가른다 — 도는 임대 수는 이 기기의 살아 있는 것만.
    drop(conn);
    let rows = load(&pool, &agent, &root, &op, &ch).await;
    assert_eq!(line(&rows, &lines[0]).leases, 3);
    assert_eq!(line(&rows, &lines[1]).leases, 1);
    assert_eq!(line(&rows, &lines[2]).leases, 0);
}
