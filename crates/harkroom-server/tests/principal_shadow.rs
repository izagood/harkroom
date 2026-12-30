//! 시킨 사람 잇기 그림자 — 임대와 에이전트 글의 그림자 칸에 새 값이 적히는지, 지금 값은 그대로인지 실제 스키마에서 본다:
//! 켜기 전에는 적지 않음 · 사람이 직접 부른 턴은 `same` · 그 턴이 쓴 글에 옮겨 적힘 · 내 카드의 답으로 깬 턴은 카드를 세운 턴의 값 ·
//! 내가 건 예약 줄로 깬 턴은 건 턴의 값 · 넘긴 일의 결말로 깬 턴은 그 위임 글을 쓴 턴의 값 · 목적 다시 알림 줄은 그 작업에서 ·
//! 에이전트가 부른 턴은 부른 글에 적힌 값이고 그 아래 턴까지 이어짐 ·
//! 쓰지 못하게 된 계정은 비움 · 다른 수 세기.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::principal_shadow::{
    COUNT_SQL, Decided, SHADOW_PRIVILEGES, decide, enable, read_post, stamp_lease,
};
use harkroom_server::core::turn_lease::{Issue, issue};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

/// 임대의 (지금 값, 그림자 값, 갈래).
async fn lease(pool: &PgPool, id: &str) -> (Option<String>, Option<String>, Option<String>) {
    sqlx::query_as(
        "select principal_account_id::text, shadow_principal_id::text, shadow_principal_branch \
           from secret_turn_lease where id = $1::uuid",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn post_shadow(pool: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("select shadow_principal_id::text from message where id = $1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
     values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')";
const AGENT_POST: &str = "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
     values ($1::uuid, $2::uuid, 'x', $3, $4::jsonb, $5::uuid) returning id::text";
const NOW: &str = "select to_char(now() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

struct Env {
    pool: PgPool,
    ch: String,
    root: String,
    op: String,
    agent: String,
}

impl Env {
    /// 에이전트 글 한 줄(종류·meta)을 넣고, `reason` 이 있으면 그 글로 에이전트를 깨운다.
    async fn agent_line(&self, kind: &'static str, meta: String, reason: &'static str) -> String {
        let reason = Some(reason).filter(|r| !r.is_empty());
        let m = sqlx::query_scalar::<_, String>(AGENT_POST)
            .bind(&self.ch)
            .bind(&self.agent)
            .bind(kind)
            .bind(meta)
            .bind(&self.root)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        if let Some(r) = reason {
            exec(&self.pool, WAKE, &[&self.agent, &m, r]).await;
        }
        m
    }

    /// 그 글로 임대를 받는다.
    async fn lease_for(&self, cause: &str) -> String {
        let Issue::Ok(i) = issue(&self.pool, &self.agent, &self.op, cause, None)
            .await
            .unwrap()
        else {
            panic!("lease not issued");
        };
        i.lease_id
    }

    /// 살아 있는 임대의 턴이 쓴 글에 그림자 값을 옮겨 적는다(글 쓰기 길은 INSERT 에 싣는다).
    async fn stamp(&self, message: &str, cause: &str) {
        let now = one(&self.pool, NOW, &[]).await;
        let mut conn = self.pool.acquire().await.unwrap();
        let Some((value, branch)) = read_post(&mut conn, &self.agent, cause, &now).await else {
            return;
        };
        sqlx::query("update message set shadow_principal_id = $2::uuid, shadow_principal_branch = $3 where id = $1::uuid")
            .bind(message)
            .bind(value)
            .bind(branch)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn shadow_value_is_written_beside_the_current_one() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, SHADOW_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["ps_rs_alice"]).await;
    let bob = one(&pool, HUMAN, &["ps_rs_bob"]).await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&pool, AGENT, &["ps_rs_agent"]).await;
    let helper = one(&pool, AGENT, &["ps_rs_helper"]).await;
    let third = one(&pool, AGENT, &["ps_rs_third"]).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&alice, "ps-rs-op"],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ps-rs", &alice],
    )
    .await;
    for m in [&alice, &bob, &agent, &helper, &third] {
        exec(
            &pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, m],
        )
        .await;
    }
    const HUMAN_POST: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    // 스레드를 연 글 — alice 가 에이전트를 직접 불렀다.
    let root = one(&pool, HUMAN_POST, &[&ch, &alice]).await;
    exec(&pool, WAKE, &[&agent, &root, "mention"]).await;
    let env = Env {
        pool: pool.clone(),
        ch: ch.clone(),
        root: root.clone(),
        op,
        agent: agent.clone(),
    };

    // ① 켜기 전에는 적지 않는다 — 임대는 지금처럼 나간다.
    let l0 = env.lease_for(&root).await;
    assert_eq!(lease(&pool, &l0).await, (Some(alice.clone()), None, None));
    let before = env.agent_line("user", "{}".into(), "").await;
    env.stamp(&before, &root).await;
    assert_eq!(post_shadow(&pool, &before).await, None);
    exec(
        &pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&l0],
    )
    .await;

    // ② 켜면: 사람이 직접 부른 턴은 지금 값 그대로(`same`)다.
    enable();
    let mut conn = pool.acquire().await.unwrap();
    let Decided::Known(d) = decide(&mut conn, &agent, &root, Some(&alice)).await else {
        panic!("not decided");
    };
    assert_eq!((d.branch, d.value.as_deref()), ("same", Some(&*alice)));
    assert!(stamp_lease(&mut conn, &l0, &d).await);
    assert_eq!(
        lease(&pool, &l0).await,
        (
            Some(alice.clone()),
            Some(alice.clone()),
            Some("same".into())
        )
    );
    exec(
        &pool,
        "update secret_turn_lease set ended_at = null where id = $1::uuid",
        &[&l0],
    )
    .await;

    // ③ 그 턴이 세운 카드에 그림자 값이 옮겨 적힌다. 카드에 bob 이 답하면: 지금 값은 답한 사람, 새 값은 비어 있다(시킨 사람이 아니다).
    let card = env
        .agent_line(
            "user",
            format!("{{\"ask\":{{\"answeredBy\":\"{bob}\"}}}}"),
            "ask_answered",
        )
        .await;
    env.stamp(&card, &root).await;
    assert_eq!(post_shadow(&pool, &card).await, Some(alice.clone()));
    let l1 = env.lease_for(&card).await;
    assert_eq!(
        lease(&pool, &l1).await,
        (Some(bob.clone()), None, Some("ask".into()))
    );

    // ④ 그 턴이 건 예약 줄로 깬 턴: 지금 값은 비고, 새 값은 예약을 건 턴의 사람.
    let line = env
        .agent_line("wake", "{\"kind\":\"wake\",\"wake\":{}}".into(), "wake")
        .await;
    env.stamp(&line, &root).await;
    let l2 = env.lease_for(&line).await;
    assert_eq!(
        lease(&pool, &l2).await,
        (None, Some(alice.clone()), Some("wake".into()))
    );
    // 예약으로 깬 턴이 쓴 글에도 이어진다(지금 값이 빈 턴에서도).
    let from_wake = env.agent_line("user", "{}".into(), "").await;
    env.stamp(&from_wake, &line).await;
    assert_eq!(post_shadow(&pool, &from_wake).await, Some(alice.clone()));

    // ④-2 예약으로 깬 턴이 다른 에이전트를 부르면: 지금 값은 비고, 새 값은 부른 글에 적힌 사람. 불린 턴이 쓴 글과 그 글로
    // 부른 아래 턴까지 이어진다.
    exec(&pool, WAKE, &[&helper, &from_wake, "mention"]).await;
    let called = Env {
        pool: pool.clone(),
        ch: ch.clone(),
        root: root.clone(),
        op: env.op.clone(),
        agent: helper.clone(),
    };
    let c1 = called.lease_for(&from_wake).await;
    assert_eq!(
        lease(&pool, &c1).await,
        (None, Some(alice.clone()), Some("call".into()))
    );
    let from_helper = called.agent_line("user", "{}".into(), "").await;
    called.stamp(&from_helper, &from_wake).await;
    assert_eq!(post_shadow(&pool, &from_helper).await, Some(alice.clone()));
    exec(&pool, WAKE, &[&third, &from_helper, "mention"]).await;
    let below = Env {
        pool: pool.clone(),
        ch: ch.clone(),
        root: root.clone(),
        op: env.op.clone(),
        agent: third.clone(),
    };
    let c2 = below.lease_for(&from_helper).await;
    assert_eq!(
        lease(&pool, &c2).await,
        (None, Some(alice.clone()), Some("call".into()))
    );
    // 그림자 칸이 빈 부른 글(이 판 전의 글)은 지금 칸을 읽는다 — 두 값이 같다.
    let old_call = env.agent_line("user", "{}".into(), "").await;
    exec(
        &pool,
        "update message set principal_account_id = $2::uuid where id = $1::uuid",
        &[&old_call, &alice],
    )
    .await;
    exec(&pool, WAKE, &[&helper, &old_call, "mention"]).await;
    let c3 = called.lease_for(&old_call).await;
    assert_eq!(
        lease(&pool, &c3).await,
        (
            Some(alice.clone()),
            Some(alice.clone()),
            Some("call".into())
        )
    );

    // ⑤ 넘긴 일의 결말로 깬 턴: 같은 스레드에 bob 이 시킨 열린 작업이 있어도, 결말이 난 그 위임 글을 쓴 턴의 사람(alice)이다.
    let ask = sqlx::query_scalar::<_, String>(
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
    )
    .bind(&ch)
    .bind(&bob)
    .bind(&root)
    .fetch_one(&pool)
    .await
    .unwrap();
    let work = one(
        &pool,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
         select g.id, g.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from g returning id::text",
        &[&ch, &root, &agent, &ask],
    )
    .await;
    let report = env.agent_line("user", "{}".into(), "delegation_done").await;
    env.stamp(&report, &root).await;
    let l3 = env.lease_for(&report).await;
    assert_eq!(
        lease(&pool, &l3).await,
        (None, Some(alice.clone()), Some("followup".into()))
    );

    // ⑥ 목적 다시 알림 줄: 그 줄이 가리키는 작업의 목적 글에서 읽는다. 앞의 턴들은 작업보다 앞선 것으로 둔다.
    exec(
        &pool,
        "update work set created_at = now() where id = $1::uuid",
        &[&work],
    )
    .await;
    let nudge = env
        .agent_line(
            "wake",
            format!("{{\"kind\":\"wake\",\"wake\":{{\"loop\":{{\"workId\":\"{work}\"}}}}}}"),
            "wake",
        )
        .await;
    let l4 = env.lease_for(&nudge).await;
    assert_eq!(
        lease(&pool, &l4).await,
        (None, Some(bob.clone()), Some("loop".into()))
    );

    // ⑦ 쓰지 못하게 된 계정은 새 값에서도 비운다.
    exec(
        &pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&bob],
    )
    .await;
    let nudge2 = env
        .agent_line(
            "wake",
            format!("{{\"kind\":\"wake\",\"wake\":{{\"loop\":{{\"workId\":\"{work}\"}}}}}}"),
            "wake",
        )
        .await;
    let l5 = env.lease_for(&nudge2).await;
    assert_eq!(lease(&pool, &l5).await, (None, None, Some("loop".into())));

    // ⑧ 다른 수 — 갈래별로 그림자 칸이 찬 임대만 센다. 이 에이전트의 줄만 추려 본다.
    let count: &'static str = Box::leak(
        format!(
            "select c.branch, c.leases, c.differ from ({}) c",
            COUNT_SQL.replace(
                "where shadow_principal_branch is not null",
                "where agent_id = $2::uuid and shadow_principal_branch is not null"
            )
        )
        .into_boxed_str(),
    );
    assert!(count.contains("agent_id = $2::uuid"));
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(count)
        .bind("2000-01-01T00:00:00Z")
        .bind(&agent)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        rows,
        [
            ("ask".to_owned(), 1, 1),
            ("followup".to_owned(), 1, 1),
            ("loop".to_owned(), 2, 1),
            ("same".to_owned(), 1, 0),
            ("wake".to_owned(), 1, 1),
        ]
    );
}

/// 시험 하나의 채널·사람·에이전트 — `agent` 의 소유자 alice 가 `agent` 를 부른 스레드.
async fn env(pool: &PgPool, tag: &str) -> (Env, String, String) {
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let alice = one(pool, HUMAN, &[&format!("{tag}_alice")]).await;
    let bob = one(pool, HUMAN, &[&format!("{tag}_bob")]).await;
    let agent = one(pool, AGENT, &[&format!("{tag}_agent")]).await;
    let op = one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&alice, tag],
    )
    .await;
    let ch = one(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &[tag, &alice],
    )
    .await;
    for m in [&alice, &bob, &agent] {
        exec(
            pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, m],
        )
        .await;
    }
    let root = one(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &alice],
    )
    .await;
    exec(pool, WAKE, &[&agent, &root, "mention"]).await;
    exec(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&agent, &alice],
    )
    .await;
    let env = Env {
        pool: pool.clone(),
        ch,
        root,
        op,
        agent,
    };
    (env, alice, bob)
}

/// 채널에 사람 하나를 더한다.
async fn human(pool: &PgPool, env: &Env, handle: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await;
    exec(
        pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&env.ch, &id],
    )
    .await;
    id
}

/// 같은 채널에 `by` 가 에이전트를 부른 새 스레드. 첫 턴의 임대까지 낸다.
async fn thread(env: &Env, by: &str) -> Env {
    let root = one(
        &env.pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&env.ch, by],
    )
    .await;
    exec(&env.pool, WAKE, &[&env.agent, &root, "mention"]).await;
    let e = Env {
        pool: env.pool.clone(),
        ch: env.ch.clone(),
        root: root.clone(),
        op: env.op.clone(),
        agent: env.agent.clone(),
    };
    e.lease_for(&root).await;
    e
}

/// 스레드 머리 글이 목적인 열린 작업.
async fn work_in(env: &Env) -> String {
    one(
        &env.pool,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
         select g.id, g.id, $1::uuid, $2::uuid, $3::uuid, $2::uuid from g returning id::text",
        &[&env.ch, &env.root, &env.agent],
    )
    .await
}

/// 스위치를 켜면 카드 답으로 깬 턴의 임대에 카드를 세운 턴의 사람이 적힌다 — 직접 답·거울·일괄·닫힘 모두. 답한 이가 그 사람도 소유자도
/// 아니면 비운다.
/// 계산했는데 빈 카드는 답한 사람으로도 옛 칸으로도 떨어지지 않는다. 다른 갈래는 켜도 지금 값이다.
#[tokio::test]
async fn an_answered_card_keeps_who_asked_for_the_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_PRINCIPAL_ASK", "on") };
    harkroom_server::core::switches::force_all();
    enable();
    let pool = PgPool::connect(&url).await.unwrap();
    let (env, alice, bob) = env(&pool, "pc_ask").await;
    let some = |s: &str| Some(s.to_owned());

    // 사람이 직접 부른 턴은 그대로다.
    let l0 = env.lease_for(&env.root).await;
    assert_eq!(
        lease(&pool, &l0).await,
        (some(&alice), some(&alice), some("same"))
    );

    // 카드를 세운 턴의 사람(`cause` 의 임대)과 답한 이(`ask` 칸)마다 — 답한 이가 그 사람이거나 소유자일 때만 잇는다.
    let carol = human(&pool, &env, "pc_ask_carol").await;
    let by_bob = human_line(&env, &bob).await;
    env.lease_for(&by_bob).await;
    let by =
        |who: &str, extra: &str| format!("\"answeredWith\":\"a\",\"answeredBy\":\"{who}\"{extra}");
    let mirror = ",\"mirrorOf\":\"11111111-1111-1111-1111-111111111111\"";
    let bulk = ",\"answeredVia\":\"bundle_bulk\"";
    let closed = |who: &str, why: &str| {
        format!(
            "\"closedAt\":\"2026-01-01T00:00:00Z\",\"closedBy\":\"{who}\",\"closedReason\":\"{why}\""
        )
    };
    // 글로 답한 뒤 새 카드로 대체된 카드 — 닫은 이는 에이전트이고 답한 이는 `repliedBy` 다.
    let superseded = |who: &str| {
        format!(
            "{},\"repliedBy\":\"{who}\"",
            closed(&env.agent, "superseded")
        )
    };
    // 답한 이를 남기기 전에 대체된 카드 — 답 글은 있는데 누구의 것인지 안 적혀 있다.
    let unnoted = |who: &str| {
        format!(
            "{},\"replyMessageId\":\"{by_bob}\"",
            closed(who, "superseded")
        )
    };
    let (root, bobs) = (env.root.as_str(), by_bob.as_str());
    for (cause, ask, want) in [
        (root, by(&alice, ""), Some(&alice)),
        (root, by(&alice, mirror), Some(&alice)),
        (root, by(&bob, ""), None),
        (root, by(&bob, mirror), None),
        (root, by(&bob, bulk), None),
        (root, closed(&bob, "replied"), None),
        (root, closed(&alice, "replied"), Some(&alice)),
        (root, superseded(&bob), None),
        (root, superseded(""), None),
        (root, superseded(&alice), Some(&alice)),
        (root, unnoted(&env.agent), None),
        (root, unnoted(&alice), None),
        (root, closed(&env.agent, "superseded"), Some(&alice)),
        (root, closed(&bob, "declined"), Some(&alice)),
        (root, "\"answeredWith\":\"a\"".to_owned(), None),
        (bobs, by(&alice, ""), Some(&bob)),
        (bobs, by(&alice, bulk), Some(&bob)),
        (bobs, by(&bob, ""), Some(&bob)),
        (bobs, by(&carol, ""), None),
    ] {
        let card = env
            .agent_line("user", format!("{{\"ask\":{{{ask}}}}}"), "ask_answered")
            .await;
        env.stamp(&card, cause).await;
        let l = env.lease_for(&card).await;
        assert_eq!(
            lease(&pool, &l).await,
            (want.cloned(), want.cloned(), some("ask")),
            "{ask}"
        );
        // 그 턴이 쓴 글에도 같은 값이 이어진다.
        let after = env.agent_line("user", "{}".into(), "").await;
        env.stamp(&after, &card).await;
        assert_eq!(post_shadow(&pool, &after).await, want.cloned(), "{ask}");
    }

    // 다른 에이전트가 세운 카드로 깬 턴도 답한 이를 본다 — 임대의 값과 옆 칸이 같이 빈다. 답이 없는 카드와 카드가 아닌 글은 그대로다.
    let helper = one(
        &pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["pc_ask_helper"],
    )
    .await;
    for (meta, want) in [
        (format!("{{\"ask\":{{{}}}}}", by(&alice, "")), some(&alice)),
        (format!("{{\"ask\":{{{}}}}}", by(&bob, "")), None),
        (format!("{{\"ask\":{{{}}}}}", closed(&bob, "replied")), None),
        (format!("{{\"ask\":{{{}}}}}", superseded(&bob)), None),
        (format!("{{\"ask\":{{{}}}}}", unnoted(&env.agent)), None),
        ("{\"ask\":{}}".to_owned(), some(&alice)),
        ("{}".to_owned(), some(&alice)),
    ] {
        let card = env.agent_line("user", meta.clone(), "mention").await;
        env.stamp(&card, &env.root).await;
        exec(
            &pool,
            "update message set author_id = $2::uuid, principal_account_id = $3::uuid where id = $1::uuid",
            &[&card, &helper, &alice],
        )
        .await;
        // 일 배정의 값과 임대의 값이 같다.
        let read = harkroom_server::core::assign_principal::principal_of(&pool, &env.agent, &card)
            .await
            .unwrap();
        assert_eq!(read, want, "{meta}");
        let l = env.lease_for(&card).await;
        assert_eq!(
            lease(&pool, &l).await,
            (want.clone(), want, some("call")),
            "{meta}"
        );
    }

    // 에이전트가 부른 글의 두 값이 다르면 임대를 비운다 — 카드든 아니든 같다. 옆 칸의 값은 그대로 이어진다.
    for (meta, noted, now, want) in [
        ("{}".to_owned(), &bob, &alice, None),
        ("{}".to_owned(), &alice, &bob, None),
        ("{}".to_owned(), &bob, &bob, Some(&bob)),
        (
            format!("{{\"ask\":{{{}}}}}", by(&bob, "")),
            &bob,
            &alice,
            None,
        ),
    ] {
        let m = env.agent_line("user", meta.clone(), "mention").await;
        exec(
            &pool,
            "update message set author_id = $2::uuid, principal_account_id = $3::uuid, \
               shadow_principal_id = $4::uuid, shadow_principal_branch = 'ask' where id = $1::uuid",
            &[&m, &helper, now, noted],
        )
        .await;
        let read = harkroom_server::core::assign_principal::principal_of(&pool, &env.agent, &m)
            .await
            .unwrap();
        assert_eq!(read.as_ref(), want, "{meta}");
        let l = env.lease_for(&m).await;
        assert_eq!(
            lease(&pool, &l).await,
            (want.cloned(), some(noted), some("call")),
            "{meta}"
        );
    }

    // 「계산했는데 모름」인 카드 — 옛 칸에 값이 있어도, 답한 사람이 있어도 비운다. 그 턴이 쓴 글에도 표지가 이어진다.
    let unknown = env
        .agent_line(
            "user",
            format!("{{\"ask\":{{\"answeredBy\":\"{bob}\"}}}}"),
            "ask_answered",
        )
        .await;
    exec(
        &pool,
        "update message set shadow_principal_branch = 'wake', principal_account_id = $2::uuid where id = $1::uuid",
        &[&unknown, &bob],
    )
    .await;
    let l = env.lease_for(&unknown).await;
    assert_eq!(lease(&pool, &l).await, (None, None, some("ask")));
    let after = env.agent_line("user", "{}".into(), "").await;
    env.stamp(&after, &unknown).await;
    let mark: (Option<String>, Option<String>) = sqlx::query_as(
        "select shadow_principal_id::text, shadow_principal_branch from message where id = $1::uuid",
    )
    .bind(&after)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mark, (None, some("ask")));

    // 표지가 없는 옛 카드는 카드에 적힌 지금 칸을 읽는다.
    let old = env
        .agent_line(
            "user",
            format!("{{\"ask\":{{\"answeredBy\":\"{alice}\"}}}}"),
            "ask_answered",
        )
        .await;
    exec(
        &pool,
        "update message set principal_account_id = $2::uuid where id = $1::uuid",
        &[&old, &alice],
    )
    .await;
    let l = env.lease_for(&old).await;
    assert_eq!(lease(&pool, &l).await.0, some(&alice));

    // 서버가 세운 멈춤 카드 — 쓴 턴이 없다. 가리키는 열린 작업의 목적 글에서 읽고, 다른 이가 답했거나 작업이 닫혔으면 비운다.
    let calm = thread(&env, &alice).await;
    let work = work_in(&calm).await;
    let stall = |who: &str| {
        format!(
            "{{\"ask\":{{{}}},\"loopStall\":{{\"workId\":\"{work}\"}}}}",
            by(who, "")
        )
    };
    let card = calm.agent_line("user", stall(&alice), "ask_answered").await;
    carried(&calm, &card, Some(&alice), "ask").await;
    let card = calm.agent_line("user", stall(&bob), "ask_answered").await;
    carried(&calm, &card, None, "ask").await;
    let calm = thread(&env, &alice).await;
    let work = work_in(&calm).await;
    exec(
        &pool,
        "update work set state = 'done', closed_at = now() where id = $1::uuid",
        &[&work],
    )
    .await;
    let card = calm
        .agent_line(
            "user",
            format!(
                "{{\"ask\":{{{}}},\"loopStall\":{{\"workId\":\"{work}\"}}}}",
                by(&alice, "")
            ),
            "ask_answered",
        )
        .await;
    carried(&calm, &card, None, "ask").await;

    // 예약으로 깬 턴은 이 스위치로 바뀌지 않는다 — 새 값은 옆 칸에만 적힌다.
    let line = env
        .agent_line("wake", "{\"kind\":\"wake\",\"wake\":{}}".into(), "wake")
        .await;
    env.stamp(&line, &env.root).await;
    let l = env.lease_for(&line).await;
    assert_eq!(lease(&pool, &l).await, (None, some(&alice), some("wake")));
}

/// 임대의 (임대 값, 그림자 값, 갈래)가 켜진 갈래에서 같은 값인지.
async fn carried(env: &Env, cause: &str, want: Option<&str>, branch: &str) {
    let l = env.lease_for(cause).await;
    let w = want.map(str::to_owned);
    assert_eq!(
        lease(&env.pool, &l).await,
        (w.clone(), w, Some(branch.to_owned())),
        "{branch}"
    );
}

async fn human_line(env: &Env, by: &str) -> String {
    let m = sqlx::query_scalar::<_, String>(AGENT_POST)
        .bind(&env.ch)
        .bind(by)
        .bind("user")
        .bind("{}")
        .bind(&env.root)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    exec(&env.pool, WAKE, &[&env.agent, &m, "mention"]).await;
    m
}

/// 스위치를 켜면 예약·한도 대기·PR 감시·목적 다시 알림·넘긴 일의 결말로 깬 턴에도 처음 시킨 사람이 임대에 적힌다.
/// 남이 쓴 줄, 닫힌 작업, 다른 스레드의 작업, 두 사람의 턴이 건 감시는 비운다.
#[tokio::test]
async fn a_rewoken_turn_keeps_who_asked_for_the_work() {
    use harkroom_server::core::mcp::pr_watch::auto_watch_on_queued;
    use harkroom_server::core::msg_post::PostState;
    use harkroom_server::core::pr_watch_status::{Status, report_status};
    use harkroom_server::core::principal_shadow::{WATCH_PRIVILEGES, enable_watch};
    use harkroom_server::core::quota_wait::{Scheduled, Wait, schedule_line};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_PRINCIPAL_WAKE", "on") };
    harkroom_server::core::switches::force_all();
    enable();
    enable_watch();
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, WATCH_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let (env, alice, bob) = env(&pool, "pc_wake").await;
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let (a, b) = (Some(alice.as_str()), Some(bob.as_str()));
    let l0 = env.lease_for(&env.root).await;
    let by_bob = human_line(&env, &bob).await;
    let l_bob = env.lease_for(&by_bob).await;

    // 내가 건 예약 줄 — 건 턴의 사람. 다시 깬 턴이 또 걸어도 이어진다.
    let wake_meta = || "{\"kind\":\"wake\",\"wake\":{}}".to_owned();
    let w1 = env.agent_line("wake", wake_meta(), "wake").await;
    env.stamp(&w1, &env.root).await;
    carried(&env, &w1, a, "wake").await;
    let w2 = env.agent_line("wake", wake_meta(), "wake").await;
    env.stamp(&w2, &w1).await;
    carried(&env, &w2, a, "wake").await;
    // 남이 쓴 줄로 깬 턴은 그 줄에 값이 있어도 비운다.
    let other = sqlx::query_scalar::<_, String>(AGENT_POST)
        .bind(&env.ch)
        .bind(&bob)
        .bind("system")
        .bind("{}")
        .bind(&env.root)
        .fetch_one(&pool)
        .await
        .unwrap();
    exec(
        &pool,
        "update message set shadow_principal_id = $2::uuid, shadow_principal_branch = 'same' where id = $1::uuid",
        &[&other, &alice],
    )
    .await;
    exec(&pool, WAKE, &[&env.agent, &other, "wake"]).await;
    carried(&env, &other, None, "wake").await;

    // 넘긴 일의 결말·소식 — 시킨 사람이 다른 위임 둘이 한 스레드에 있어도 각각 그 위임의 사람이다.
    for (cause, want, reason) in [
        (&env.root, a, "delegation_done"),
        (&by_bob, b, "delegation_done"),
        (&env.root, a, "delegation_update"),
    ] {
        let d = env.agent_line("user", "{}".into(), reason).await;
        env.stamp(&d, cause).await;
        carried(&env, &d, want, "followup").await;
    }

    // 목적 다시 알림 — 열린 내 작업, 같은 스레드만.
    let work = one(
        &pool,
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
         select g.id, g.id, $1::uuid, $2::uuid, $3::uuid, $2::uuid from g returning id::text",
        &[&env.ch, &env.root, &env.agent],
    )
    .await;
    let far = one(
        &pool,
        "with r as (insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id), \
              g as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
         select g.id, g.id, $1::uuid, r.id, $3::uuid, r.id from g, r returning id::text",
        &[&env.ch, &bob, &env.agent],
    )
    .await;
    let nudge =
        |w: &str| format!("{{\"kind\":\"wake\",\"wake\":{{\"loop\":{{\"workId\":\"{w}\"}}}}}}");
    let n = env.agent_line("wake", nudge(&work), "wake").await;
    carried(&env, &n, a, "loop").await;
    let n = env.agent_line("wake", nudge(&far), "wake").await;
    carried(&env, &n, None, "loop").await;
    exec(
        &pool,
        "update work set state = 'done', closed_at = now() where id = $1::uuid",
        &[&work],
    )
    .await;
    let n = env.agent_line("wake", nudge(&work), "wake").await;
    carried(&env, &n, None, "loop").await;

    // 사용 한도 대기 줄 — 한도에 걸린 턴의 사람. 그 턴을 모르면 비운다.
    for (cause, want) in [(Some(by_bob.as_str()), b), (None, None)] {
        let Scheduled::Posted(row) =
            schedule_line(&st, &env.ch, &env.root, &env.agent, Wait::Until(0), cause)
                .await
                .unwrap()
        else {
            panic!("no wait line");
        };
        let row: serde_json::Value = serde_json::from_str(&row).unwrap();
        let line = row["id"].as_str().unwrap();
        exec(&pool, WAKE, &[&env.agent, line, "wake"]).await;
        carried(&env, line, want, "wake").await;
        exec(
            &pool,
            "update agent_wake set fired_at = now() where message_id = $1::uuid",
            &[line],
        )
        .await;
    }

    // PR 감시 줄 — 감시를 건 턴의 사람. 두 사람의 턴이 같은 감시를 걸었으면 비운다.
    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    for (number, leases, want) in [
        (1, vec![&l0], a),
        (2, vec![&l_bob, &l_bob], b),
        (3, vec![&l0, &l_bob], None),
        (4, vec![], None),
    ] {
        let mut watch = String::new();
        let turns: Vec<Option<&str>> = if leases.is_empty() {
            vec![None]
        } else {
            leases.iter().map(|l| Some(l.as_str())).collect()
        };
        for t in turns {
            watch = auto_watch_on_queued(
                &pool, &env.agent, "o/r", number, HEAD, &env.ch, &env.root, t,
            )
            .await
            .unwrap()
            .expect("감시가 걸린다");
        }
        let status = Status {
            state: "MERGED".into(),
            head: HEAD.into(),
            ..Status::default()
        };
        report_status(&st, &env.agent, &watch, &status)
            .await
            .unwrap()
            .unwrap();
        let line = one(
            &pool,
            "select id::text from message where thread_root_id = $1::uuid and kind = 'system' \
                and author_id = $2::uuid order by seq desc limit 1",
            &[&env.root, &env.agent],
        )
        .await;
        carried(&env, &line, want, "wake").await;
    }

    // 카드 답 갈래는 이 스위치로 바뀌지 않는다 — 새 값(답한 이가 시킨 사람이 아니라 빔)은 옆 칸에만 적힌다.
    let card = env
        .agent_line(
            "user",
            format!("{{\"ask\":{{\"answeredBy\":\"{bob}\"}}}}"),
            "ask_answered",
        )
        .await;
    env.stamp(&card, &env.root).await;
    let l = env.lease_for(&card).await;
    assert_eq!(
        lease(&pool, &l).await,
        (Some(bob.clone()), None, Some("ask".to_owned()))
    );
}

/// 한 줄·한 작업·한 감시에 시킨 사람이 다른 두 일이 섞이면, 어느 쪽 순서로 섞여도 비운다.
#[tokio::test]
async fn a_line_or_work_shared_by_two_askers_names_neither() {
    use harkroom_server::core::mcp::pr_watch::auto_watch_on_queued;
    use harkroom_server::core::msg_post::PostState;
    use harkroom_server::core::principal_shadow::enable_watch;
    use harkroom_server::core::quota_wait::{Scheduled, Wait, schedule_line};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_PRINCIPAL_WAKE", "on") };
    harkroom_server::core::switches::force_all();
    enable();
    enable_watch();
    let pool = PgPool::connect(&url).await.unwrap();
    let (env, alice, bob) = env(&pool, "pc_mix").await;
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };

    // 사용 한도 대기 줄 — 먼저 건 턴과 나중에 기댄 턴. 같은 사람이면 남고, 다르거나 모르면 비운다.
    for (first, then, want) in [
        (&alice, Some(&alice), Some(&alice)),
        (&alice, Some(&bob), None),
        (&bob, Some(&alice), None),
        (&bob, None, None),
    ] {
        let t = thread(&env, first).await;
        let Scheduled::Posted(row) =
            schedule_line(&st, &t.ch, &t.root, &t.agent, Wait::Until(0), Some(&t.root))
                .await
                .unwrap()
        else {
            panic!("no wait line");
        };
        let row: serde_json::Value = serde_json::from_str(&row).unwrap();
        let line = row["id"].as_str().unwrap();
        let cause = match then {
            Some(who) => {
                let m = human_line(&t, who).await;
                t.lease_for(&m).await;
                Some(m)
            }
            None => None,
        };
        let again = schedule_line(
            &st,
            &t.ch,
            &t.root,
            &t.agent,
            Wait::Until(0),
            cause.as_deref(),
        )
        .await
        .unwrap();
        assert!(matches!(again, Scheduled::AlreadyWaiting));
        exec(&pool, WAKE, &[&t.agent, line, "wake"]).await;
        carried(&t, line, want.map(String::as_str), "wake").await;
    }

    // 목적 다시 알림 — 작업에 붙은 글마다. 서버가 쓴 내 줄에는 값이 없어서 세지 않는다.
    const ROUTED: &str = "insert into work_event(work_id, kind, payload) \
         values ($1::uuid, 'message.routed', jsonb_build_object('messageId', $2::text))";
    let nudge =
        |w: &str| format!("{{\"kind\":\"wake\",\"wake\":{{\"loop\":{{\"workId\":\"{w}\"}}}}}}");
    for (first, then) in [(&alice, &bob), (&bob, &alice)] {
        let t = thread(&env, first).await;
        let work = work_in(&t).await;
        let own = t.agent_line("wake", nudge(&work), "").await;
        let same = human_line(&t, first).await;
        for m in [&t.root, &own, &same] {
            exec(&pool, ROUTED, &[&work, m]).await;
        }
        let n = t.agent_line("wake", nudge(&work), "wake").await;
        carried(&t, &n, Some(first), "loop").await;
        let other = human_line(&t, then).await;
        exec(&pool, ROUTED, &[&work, &other]).await;
        let n = t.agent_line("wake", nudge(&work), "wake").await;
        carried(&t, &n, None, "loop").await;
    }
    // 시킨 사람을 모르는 글이 붙어도, 작업이 선 뒤 내 카드에 다른 이가 답해도 비운다. 작업보다 앞선 답은 세지 않는다.
    let t = thread(&env, &alice).await;
    let work = work_in(&t).await;
    let card = |at: &str| {
        format!(
            "{{\"ask\":{{\"answeredWith\":\"a\",\"answeredBy\":\"{bob}\",\"answeredAt\":\"{at}\"}}}}"
        )
    };
    t.agent_line("user", card("2020-01-01T00:00:00Z"), "").await;
    let n = t.agent_line("wake", nudge(&work), "wake").await;
    carried(&t, &n, Some(&alice), "loop").await;
    t.agent_line("user", card("2999-01-01T00:00:00Z"), "").await;
    let n = t.agent_line("wake", nudge(&work), "wake").await;
    carried(&t, &n, None, "loop").await;
    let t = thread(&env, &alice).await;
    let work = work_in(&t).await;
    let unknown = t.agent_line("user", "{}".into(), "").await;
    exec(
        &pool,
        "update message set shadow_principal_branch = 'ask' where id = $1::uuid",
        &[&unknown],
    )
    .await;
    exec(&pool, ROUTED, &[&work, &unknown]).await;
    let n = t.agent_line("wake", nudge(&work), "wake").await;
    carried(&t, &n, None, "loop").await;

    // 작업이 선 뒤 같은 스레드에서 돈 내 턴 — 작업에 붙은 기록이 없어도 시킨 사람이 다르거나 모르면 비운다. 같은 사람의 턴, 작업보다 앞선
    // 턴, 다른 스레드의 턴은 세지 않는다.
    for (who, early, want) in [
        (Some(&alice), false, Some(&alice)),
        (Some(&bob), false, None),
        (Some(&bob), true, Some(&alice)),
        (None, false, None),
    ] {
        let t = thread(&env, &alice).await;
        let work = work_in(&t).await;
        let far = thread(&env, &bob).await;
        far.lease_for(&human_line(&far, &bob).await).await;
        let l = match who {
            Some(w) => t.lease_for(&human_line(&t, w).await).await,
            None => {
                let line = t.agent_line("wake", "{\"kind\":\"wake\",\"wake\":{}}".into(), "wake");
                t.lease_for(&line.await).await
            }
        };
        if early {
            exec(
                &pool,
                "update secret_turn_lease set created_at = now() - interval '1 day' where id = $1::uuid",
                &[&l],
            )
            .await;
        }
        let n = t.agent_line("wake", nudge(&work), "wake").await;
        carried(&t, &n, want.map(String::as_str), "loop").await;
    }

    // 일 배정의 시킨 사람도 임대와 같은 계산이다 — 켜진 갈래(예약·목적 다시 알림)는 새 값, 꺼진 갈래(카드 답)는 지금 값.
    let t = thread(&env, &alice).await;
    let work = work_in(&t).await;
    let mut lines = vec![];
    for (meta, reason) in [
        ("{\"kind\":\"wake\",\"wake\":{}}".to_owned(), "wake"),
        (nudge(&work), "wake"),
        (card("2999-01-01T00:00:00Z"), "ask_answered"),
    ] {
        let kind = if reason == "wake" { "wake" } else { "user" };
        let m = t.agent_line(kind, meta, reason).await;
        t.stamp(&m, &t.root).await;
        lines.push(m);
    }
    let read = harkroom_server::core::assign_principal::principals(&pool, &t.agent, &lines)
        .await
        .unwrap();
    let mut got = vec![];
    for m in &lines {
        let l = t.lease_for(m).await;
        got.push(lease(&pool, &l).await.0);
        assert_eq!(read[m], *got.last().unwrap(), "{m}");
    }
    // 카드 답이 작업에 섞여 목적 다시 알림은 비고, 예약은 건 사람을 잇는다.
    assert_eq!(got, [Some(alice.clone()), None, Some(bob.clone())]);

    // PR 감시 구독 — 다시 건 턴을 모르면 비우고, 모르는 턴이 먼저 건 것도 나중 턴의 값으로 채우지 않는다.
    const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let t = thread(&env, &alice).await;
    let known = one(
        &pool,
        "select id::text from secret_turn_lease where cause_message_id = $1::uuid",
        &[&t.root],
    )
    .await;
    for (number, turns, want) in [
        (
            11,
            [Some(known.as_str()), Some(known.as_str())],
            Some(&alice),
        ),
        (12, [Some(known.as_str()), None], None),
        (13, [None, Some(known.as_str())], None),
    ] {
        let mut watch = String::new();
        for lease in turns {
            watch =
                auto_watch_on_queued(&pool, &t.agent, "o/r", number, HEAD, &t.ch, &t.root, lease)
                    .await
                    .unwrap()
                    .expect("감시가 걸린다");
        }
        let got: (Option<String>, Option<String>) = sqlx::query_as(
            "select shadow_principal_id::text, shadow_principal_branch from pr_watch_subscriber where watch_id = $1::uuid",
        )
        .bind(&watch)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(got.0, want.cloned(), "{number}");
        assert!(got.1.is_some(), "{number}");
    }
}

/// 살아 있는 임대의 턴이 쓴 글 — 임대의 두 값을 글에 싣고(글 쓰기 길과 같게) `to` 를 `reason` 으로 깨운다.
async fn call(from: &Env, cause: &str, meta: String, to: &Env, reason: &'static str) -> String {
    let m = from.agent_line("user", meta, "").await;
    from.stamp(&m, cause).await;
    exec(
        &from.pool,
        "update message set principal_account_id = (select l.principal_account_id from secret_turn_lease l \
            where l.agent_id = $2::uuid and l.cause_message_id = $3::uuid order by l.created_at desc limit 1) \
          where id = $1::uuid",
        &[&m, &from.agent, cause],
    )
    .await;
    exec(&from.pool, WAKE, &[&to.agent, &m, reason]).await;
    m
}

/// 시험은 에이전트 하나에만 닿는다 — 시험 계정과 켜지 않은 에이전트가 서로 부르고 예약·카드로 다시 깨도, 임대에는 처음 시킨 사람이거나
/// 빈 값만 적힌다. 시험 줄을 걷으면 재시작 없이 다음 임대부터 지금 값이다.
#[tokio::test]
async fn a_trial_on_one_agent_never_names_the_wrong_asker_on_either_side() {
    use harkroom_server::core::switches::{account_scope, reload};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 장치 설정을 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_SWITCH_TRIAL", "on") };
    harkroom_server::core::switches::force_all();
    enable();
    let pool = PgPool::connect(&url).await.unwrap();
    let (on, alice, bob) = env(&pool, "pc_trial").await;
    let other = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('pc_trial_off', 'x', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&on.ch, &other],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&other, &alice],
    )
    .await;
    let off = Env {
        pool: pool.clone(),
        ch: on.ch.clone(),
        root: on.root.clone(),
        op: on.op.clone(),
        agent: other,
    };
    let a = Some(alice.clone());
    let b = Some(bob.clone());
    let wake_meta = || "{\"kind\":\"wake\",\"wake\":{}}".to_owned();
    let answered =
        |who: &str| format!("{{\"ask\":{{\"answeredWith\":\"a\",\"answeredBy\":\"{who}\"}}}}");
    const SCOPED: &str = "insert into switch_value (key, scope, value) values ($1, $2, 'on')";
    let scope = account_scope(&on.agent);
    on.lease_for(&on.root).await;
    exec(&pool, WAKE, &[&off.agent, &off.root, "mention"]).await;
    off.lease_for(&off.root).await;

    exec(&pool, SCOPED, &["HARKROOM_PRINCIPAL_WAKE", &scope]).await;
    reload(&pool).await.unwrap();
    // 같은 꼴의 예약 — 시험 계정만 새 값이고 켜지 않은 에이전트는 지금 값(빔)이다.
    let w_on = on.agent_line("wake", wake_meta(), "wake").await;
    on.stamp(&w_on, &on.root).await;
    let l = on.lease_for(&w_on).await;
    assert_eq!(lease(&pool, &l).await.0, a);
    let w_off = off.agent_line("wake", wake_meta(), "wake").await;
    off.stamp(&w_off, &off.root).await;
    let l = off.lease_for(&w_off).await;
    assert_eq!(lease(&pool, &l).await.0, None);

    // 시험 계정 → 켜지 않은 에이전트 → 시험 계정: 처음 시킨 사람 그대로다.
    let m1 = call(&on, &w_on, "{}".into(), &off, "mention").await;
    let l = off.lease_for(&m1).await;
    assert_eq!(
        lease(&pool, &l).await,
        (a.clone(), a.clone(), Some("call".into()))
    );
    let m2 = call(&off, &m1, "{}".into(), &on, "mention").await;
    let l = on.lease_for(&m2).await;
    assert_eq!(lease(&pool, &l).await.0, a);
    // 켜지 않은 에이전트의 빈 임대에서 온 부름은 비어 있다 — 옆 칸의 값으로 채우지 않는다.
    let m3 = call(&off, &w_off, "{}".into(), &on, "mention").await;
    let l = on.lease_for(&m3).await;
    assert_eq!(lease(&pool, &l).await.0, None);
    // 시험 계정이 세운 카드에 다른 이가 답했으면 켜지 않은 에이전트도 비운다(시험과 상관없는 규칙). 일 배정의 값도 같다.
    for (who, want) in [(&alice, a.clone()), (&bob, None)] {
        let card = call(&on, &w_on, answered(who), &off, "mention").await;
        let read = harkroom_server::core::assign_principal::principal_of(&pool, &off.agent, &card)
            .await
            .unwrap();
        assert_eq!(read, want);
        let l = off.lease_for(&card).await;
        assert_eq!(lease(&pool, &l).await.0, want);
    }
    // 켜지 않은 에이전트의 카드 답은 지금 값(답한 이)이고, 거기서 온 부름을 받은 시험 계정이 예약으로 다시 깨면 답한 이로 적히지 않는다.
    let card = off.agent_line("user", answered(&bob), "ask_answered").await;
    off.stamp(&card, &off.root).await;
    let l = off.lease_for(&card).await;
    assert_eq!(lease(&pool, &l).await.0, b);
    let m4 = call(&off, &card, "{}".into(), &on, "mention").await;
    on.lease_for(&m4).await;
    let w = on.agent_line("wake", wake_meta(), "wake").await;
    on.stamp(&w, &m4).await;
    let l = on.lease_for(&w).await;
    assert_eq!(lease(&pool, &l).await.0, None);
    // 카드 답 스위치까지 시험하면 두 값이 갈린 그 부름도 비운다.
    exec(&pool, SCOPED, &["HARKROOM_PRINCIPAL_ASK", &scope]).await;
    reload(&pool).await.unwrap();
    let m5 = call(&off, &card, "{}".into(), &on, "mention").await;
    let l = on.lease_for(&m5).await;
    assert_eq!(lease(&pool, &l).await.0, None);

    // 시험 줄을 걷으면 다음 임대부터 지금 값이다.
    exec(
        &pool,
        "delete from switch_value where scope = $1",
        &[&scope],
    )
    .await;
    reload(&pool).await.unwrap();
    let w = on.agent_line("wake", wake_meta(), "wake").await;
    on.stamp(&w, &on.root).await;
    let l = on.lease_for(&w).await;
    assert_eq!(lease(&pool, &l).await, (None, a, Some("wake".into())));
}

/// 글을 `author` 가 `asker` 의 일로 쓴 것으로 바꾼다. `asker` 가 없으면 계산했는데 모름이다.
async fn said_by(pool: &PgPool, message: &str, author: &str, asker: Option<&str>) {
    sqlx::query(
        "update message set author_id = $2::uuid, principal_account_id = $3::uuid, shadow_principal_id = $3::uuid, \
           shadow_principal_branch = 'call' where id = $1::uuid",
    )
    .bind(message)
    .bind(author)
    .bind(asker)
    .execute(pool)
    .await
    .unwrap();
}

/// 담당이 쓴 소식 글로 깬 턴 — 깨움 행에 찍힌 내 위임의 글과 담당의 글에 적힌 사람이 같을 때만 잇는다. 다른 사람이거나, 담당의 글이
/// 모름이거나, 찍힌 것이 없거나, 남이 넘겼거나, 다른 스레드의 위임이면 비운다.
#[tokio::test]
async fn news_of_handed_work_reads_the_delegation_that_woke_me() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_PRINCIPAL_WAKE", "on") };
    harkroom_server::core::switches::force_all();
    enable();
    let pool = PgPool::connect(&url).await.unwrap();
    let (env, alice, bob) = env(&pool, "pc_news").await;
    let helper = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('pc_news_helper', 'x', 'agent') returning id::text",
        &[],
    )
    .await;
    env.lease_for(&env.root).await;
    let far = thread(&env, &alice).await;
    const DELEGATION: &str = "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text";
    let post = env.agent_line("user", "{}".into(), "").await;
    env.stamp(&post, &env.root).await;
    let mine = one(&pool, DELEGATION, &[&post, &env.agent, &env.ch, &env.root]).await;
    let others = one(&pool, DELEGATION, &[&post, &helper, &env.ch, &env.root]).await;
    let away = one(&pool, DELEGATION, &[&post, &env.agent, &env.ch, &far.root]).await;
    let a = Some(alice.as_str());
    for (stamped, said, want) in [
        (Some(&mine), a, a),
        (Some(&mine), Some(bob.as_str()), None),
        (Some(&mine), None, None),
        (None, a, None),
        (Some(&others), a, None),
        (Some(&away), a, None),
    ] {
        let news = env.agent_line("user", "{}".into(), "").await;
        said_by(&pool, &news, &helper, said).await;
        exec(&pool, WAKE, &[&env.agent, &news, "delegation_update"]).await;
        if let Some(d) = stamped {
            exec(
                &pool,
                "update wake set delegation_id = $2::uuid where message_id = $1::uuid",
                &[&news, d],
            )
            .await;
        }
        carried(&env, &news, want, "followup").await;
    }

    // 담당의 글 하나가 두 위임(alice 의 일·bob 의 일)의 소식이다 — 깨움 행은 하나로 합쳐져 나중 위임만 찍힌다. 글을 쓴 턴의 사람과
    // 찍힌 위임의 사람이 같을 때만 잇고, 어느 쪽이 나중이든 다른 사람의 이름은 적히지 않는다.
    harkroom_server::core::delegation_thread::enable();
    let by_bob = human_line(&env, &bob).await;
    env.lease_for(&by_bob).await;
    let bobs_post = env.agent_line("user", "{}".into(), "").await;
    env.stamp(&bobs_post, &by_bob).await;
    let bobs = one(
        &pool,
        DELEGATION,
        &[&bobs_post, &env.agent, &env.ch, &env.root],
    )
    .await;
    for d in [&mine, &bobs] {
        exec(
            &pool,
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
            &[d, &helper],
        )
        .await;
    }
    const PENDING: &str = "update team_delegation_item set update_pending_message_id = $2::uuid, \
         update_pending_at = now() - $3::interval where delegation_id = $1::uuid";
    let b = Some(bob.as_str());
    for (first, last, said, want) in [
        (&mine, &bobs, a, None),
        (&bobs, &mine, a, a),
        (&mine, &bobs, b, b),
        (&bobs, &mine, b, None),
    ] {
        let news = env.agent_line("user", "{}".into(), "").await;
        said_by(&pool, &news, &helper, said).await;
        exec(&pool, PENDING, &[first, &news, "3 minutes"]).await;
        exec(&pool, PENDING, &[last, &news, "2 minutes"]).await;
        let mut tx = pool.begin().await.unwrap();
        let mut out = harkroom_server::core::wake_preempt::Preempted::default();
        harkroom_server::loops::delegation_deadline::flush_updates_with(&mut tx, &mut out, |_| {
            (false, false)
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let stamped: Vec<Option<String>> = sqlx::query_scalar(
            "select delegation_id::text from wake where message_id = $1::uuid and account_id = $2::uuid and state <> 'canceled'",
        )
        .bind(&news)
        .bind(&env.agent)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(stamped, vec![Some(last.clone())]);
        carried(&env, &news, want, "followup").await;
    }
}
