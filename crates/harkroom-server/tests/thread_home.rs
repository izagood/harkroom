//! 기기 두 대가 같은 스레드를 잡을 때 — 스레드 임대는 한 대만 쥐고(`turn_cap::claim`), 스레드 집 판정(`thread_home::judge`)은
//! 마지막 턴 임대 기기·붙어 있음·허용 표를 실제 스키마에서 읽는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::thread_home::{Home, THREAD_HOME_PRIVILEGES, judge};
use harkroom_server::core::turn_cap::{Outcome, Want, claim};
use sqlx::PgPool;

async fn db() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, THREAD_HOME_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    Some(pool)
}

async fn id(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

struct World {
    agent: String,
    channel: String,
    root: String,
    /// 붙어 있는 기기 둘.
    a: String,
    b: String,
}

/// 사람·에이전트·채널·뿌리 글과, 방금 본(붙어 있는) 오퍼레이터 둘. `tag` 는 시험마다 달라야 한다.
async fn world(pool: &PgPool, tag: &str) -> World {
    const ACCOUNT: &str = "insert into account (kind, handle, display_name, login_id) \
         values ($1, $2, $2, case when $1 = 'human' then $2 end) returning id::text";
    const OPERATOR: &str = "insert into operator (owner_account_id, name, token_hash, last_seen_at, version) \
         values ($1::uuid, $2, $2, now(), '0.5.200') returning id::text";
    let human = id(pool, ACCOUNT, &["human", &format!("th_h_{tag}")]).await;
    let agent = id(pool, ACCOUNT, &["agent", &format!("th_a_{tag}")]).await;
    let channel = id(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
        &[&format!("th-{tag}"), &human],
    )
    .await;
    let root = id(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&channel, &human],
    )
    .await;
    let a = id(pool, OPERATOR, &[&human, &format!("th-op-a-{tag}")]).await;
    let b = id(pool, OPERATOR, &[&human, &format!("th-op-b-{tag}")]).await;
    World {
        agent,
        channel,
        root,
        a,
        b,
    }
}

async fn allow(pool: &PgPool, agent: &str, op: &str) {
    run(
        pool,
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
        &[agent, op],
    )
    .await;
}

async fn home(pool: &PgPool, w: &World, asker: &str) -> Home {
    judge(pool, &w.agent, &w.channel, &w.root, asker)
        .await
        .unwrap()
        .expect("operator row")
        .home
}

#[tokio::test]
async fn two_devices_cannot_hold_one_thread_at_once() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "race").await;
    // 기기마다 러너가 다르니 holder 도 다르다. 동시에 여럿이 잡아도 쥐는 것은 하나다.
    let mut tasks = vec![];
    for n in 0..8 {
        let (pool, agent, channel, root) = (
            pool.clone(),
            w.agent.clone(),
            w.channel.clone(),
            w.root.clone(),
        );
        tasks.push(tokio::spawn(async move {
            let holder = format!("device-{n}");
            let want = Want {
                agent: &agent,
                channel: &channel,
                root: &root,
                holder: &holder,
                ttl_secs: 90,
                work: "",
                operator: None,
            };
            // 상한이 켜진 갈래와 꺼진 갈래를 섞는다.
            let cap = if n % 2 == 0 { Some(16) } else { None };
            claim(&pool, want, cap).await.unwrap()
        }));
    }
    let mut held = 0;
    for t in tasks {
        match t.await.unwrap() {
            Outcome::Held(_) => held += 1,
            Outcome::Taken(at) => assert!(at.is_some()),
            Outcome::Capped { .. } => panic!("cap 16 is not reached by one thread"),
            Outcome::BadWork => panic!("no work was named"),
        }
    }
    assert_eq!(held, 1);
}

#[tokio::test]
async fn home_is_the_device_of_the_last_turn() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "home").await;
    allow(&pool, &w.agent, &w.a).await;
    allow(&pool, &w.agent, &w.b).await;
    // 돈 턴이 없는 스레드에는 집이 없다.
    assert_eq!(home(&pool, &w, &w.b).await, Home::None);

    lease_at(&pool, &w, &w.a, 10).await;
    assert_eq!(home(&pool, &w, &w.a).await, Home::Same);
    // 집이 붙어 있고 허용돼 있으면 다른 기기의 잡기는 막았을 잡기다.
    assert_eq!(home(&pool, &w, &w.b).await, Home::WouldBlock);

    // 집을 60초 넘게 못 봤으면 넘겨받는다.
    run(
        &pool,
        "update operator set last_seen_at = now() - interval '61 seconds' where id = $1::uuid",
        &[&w.a],
    )
    .await;
    assert_eq!(home(&pool, &w, &w.b).await, Home::Takeover("home_away"));
    run(
        &pool,
        "update operator set last_seen_at = now() where id = $1::uuid",
        &[&w.a],
    )
    .await;
    assert_eq!(home(&pool, &w, &w.b).await, Home::WouldBlock);

    // 회수된 기기는 붙어 있지 않은 것이다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&w.a],
    )
    .await;
    assert_eq!(home(&pool, &w, &w.b).await, Home::Takeover("home_away"));
    run(
        &pool,
        "update operator set revoked_at = null where id = $1::uuid",
        &[&w.a],
    )
    .await;

    // 허용에서 빠진 집은 집이 아니다.
    run(
        &pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&w.agent, &w.a],
    )
    .await;
    assert_eq!(
        home(&pool, &w, &w.b).await,
        Home::Takeover("home_not_allowed")
    );
    allow(&pool, &w.agent, &w.a).await;

    // 더 새 턴이 다른 기기에서 돌면 집이 옮겨 간다.
    lease_at(&pool, &w, &w.b, 1).await;
    assert_eq!(home(&pool, &w, &w.b).await, Home::Same);
    assert_eq!(home(&pool, &w, &w.a).await, Home::WouldBlock);
}

#[tokio::test]
async fn other_threads_and_agents_do_not_make_a_home() {
    let Some(pool) = db().await else { return };
    let w = world(&pool, "scope").await;
    let other = world(&pool, "scope2").await;
    allow(&pool, &w.agent, &w.a).await;
    // 다른 스레드·다른 에이전트의 턴은 이 스레드의 집이 아니다.
    lease_at(&pool, &other, &w.a, 5).await;
    assert_eq!(home(&pool, &w, &w.b).await, Home::None);
    // 묻는 오퍼레이터의 판도 같이 읽힌다. 모르는 오퍼레이터는 줄이 없다.
    let j = judge(&pool, &w.agent, &w.channel, &w.root, &w.b)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(j.version.as_deref(), Some("0.5.200"));
    assert!(
        judge(
            &pool,
            &w.agent,
            &w.channel,
            &w.root,
            "00000000-0000-4000-8000-000000000001"
        )
        .await
        .unwrap()
        .is_none()
    );
}

/// 그 스레드에서 `op` 기기가 `age_min` 분 전에 돈(이미 끝난) 턴 임대 하나 — 원인 글도 함께 깐다.
async fn lease_at(pool: &PgPool, w: &World, op: &str, age_min: i32) {
    let cause = id(
        pool,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'cause', 'user', $3::uuid) returning id::text",
        &[&w.channel, &w.agent, &w.root],
    )
    .await;
    sqlx::query(
        "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
           created_at, expires_at, ended_at) \
         values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
           now() - make_interval(mins => $6), now() + interval '1 hour', now())",
    )
    .bind(&w.agent)
    .bind(op)
    .bind(&cause)
    .bind(&w.channel)
    .bind(&w.root)
    .bind(age_min)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn gate_refuses_an_outdated_device_but_not_its_running_turn() {
    use harkroom_server::core::thread_home::{Ask, gate_read};
    let Some(pool) = db().await else { return };
    let w = world(&pool, "gate").await;
    // 오퍼레이터는 0.5.200 으로 선다(`world`).
    let read = |holder: &str, operator: &str, min: [u64; 3]| {
        let (pool, w_agent, w_channel, w_root, holder, operator) = (
            pool.clone(),
            w.agent.clone(),
            w.channel.clone(),
            w.root.clone(),
            holder.to_owned(),
            operator.to_owned(),
        );
        async move {
            gate_read(
                &pool,
                Ask {
                    agent: &w_agent,
                    channel: &w_channel,
                    root: &w_root,
                    holder: &holder,
                    operator: &operator,
                    work: "",
                },
                min,
            )
            .await
            .unwrap()
        }
    };
    // 최소 판 이상이면 통과.
    assert_eq!(read("runner-a", &w.a, [0, 5, 200]).await, None);
    // 낮으면 새 잡기는 거절 — 본문에 실을 판과 최소 판이 온다.
    let refused = read("runner-a", &w.a, [0, 5, 201]).await.expect("refused");
    assert_eq!(refused.reason, "below");
    assert_eq!(refused.version.as_deref(), Some("0.5.200"));
    assert_eq!(refused.min, "0.5.201");

    // 이미 쥔 임대의 하트비트는 통과한다 — 만료된 줄이어도.
    let want = Want {
        agent: &w.agent,
        channel: &w.channel,
        root: &w.root,
        holder: "runner-a",
        ttl_secs: 90,
        work: "",
        operator: None,
    };
    assert!(matches!(
        claim(&pool, want, None).await.unwrap(),
        Outcome::Held(_)
    ));
    assert_eq!(read("runner-a", &w.a, [0, 5, 201]).await, None);
    run(
        &pool,
        "update agent_thread_claim set expires_at = now() - interval '5 minutes' where agent_id = $1::uuid",
        &[&w.agent],
    )
    .await;
    assert_eq!(read("runner-a", &w.a, [0, 5, 201]).await, None);
    // 같은 스레드라도 다른 holder 의 새 잡기는 거절.
    assert!(read("runner-b", &w.b, [0, 5, 201]).await.is_some());

    // 판을 모르는 기기도 거절(`unknown`).
    run(
        &pool,
        "update operator set version = null where id = $1::uuid",
        &[&w.b],
    )
    .await;
    let unknown = read("runner-b", &w.b, [0, 5, 1]).await.expect("refused");
    assert_eq!(unknown.reason, "unknown");
    assert_eq!(unknown.version, None);

    // 없는 오퍼레이터 줄은 판정하지 않는다(인증이 이미 걸렀다).
    assert_eq!(
        read(
            "runner-x",
            "00000000-0000-4000-8000-000000000000",
            [9, 9, 9]
        )
        .await,
        None
    );
}

/// 거절된 기기의 소유자 알림 — 에이전트↔소유자 DM 에 시스템 줄 (알림 줄 수, 마지막 줄의 (kind, 본문, i18n 키)).
async fn notices(
    pool: &PgPool,
    agent: &str,
    owner: &str,
) -> (i64, Option<(String, String, String)>) {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from message m join channel c on c.id = m.channel_id \
          where c.kind = 'dm' and m.author_id = $1::uuid and m.meta ? 'operatorOutdated' \
            and exists (select 1 from channel_member cm where cm.channel_id = c.id and cm.account_id = $2::uuid)",
    )
    .bind(agent)
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    let last = sqlx::query_as(
        "select m.kind, m.body, m.meta->'i18n'->>'key' from message m join channel c on c.id = m.channel_id \
          where c.kind = 'dm' and m.author_id = $1::uuid and m.meta ? 'operatorOutdated' \
          order by m.seq desc limit 1",
    )
    .bind(agent)
    .fetch_optional(pool)
    .await
    .unwrap();
    (n, last)
}

#[tokio::test]
async fn refused_device_owner_gets_one_dm_line_per_device_and_min() {
    use harkroom_server::core::decide_owner_notice::OWNER_NOTICE_PRIVILEGES;
    use harkroom_server::core::msg_post::PostState;
    use harkroom_server::core::operator_outdated_notice::{NOTICE_PRIVILEGES, send};
    use harkroom_server::core::thread_home::Refused;
    let Some(pool) = db().await else { return };
    for need in [OWNER_NOTICE_PRIVILEGES, NOTICE_PRIVILEGES] {
        let missing = harkroom_server::write::missing_in(&pool, need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    let w = world(&pool, "notice").await;
    let owner = id(
        &pool,
        "select owner_account_id::text from operator where id = $1::uuid",
        &[&w.a],
    )
    .await;
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let refused = |min: &str| Refused {
        reason: "below",
        version: Some("0.5.200".into()),
        min: min.into(),
    };
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, 0);

    // 첫 거절 — DM 이 없으면 만들고 시스템 줄 하나. Rust 가 끝까지 쓴다(TS 로 넘기지 않는다).
    send(&st, &w.agent, &w.a, &refused("0.5.201"))
        .await
        .unwrap();
    let (n, last) = notices(&pool, &w.agent, &owner).await;
    assert_eq!(n, 1);
    let (kind, body, key) = last.expect("notice line");
    assert_eq!(kind, "system");
    assert!(
        body.contains("th-op-a-notice") && body.contains("0.5.200") && body.contains("0.5.201")
    );
    assert_eq!(key, "system.operator.outdated");

    // 같은 기기·같은 최소 판은 몇 번을 거절돼도 한 줄이다.
    for _ in 0..3 {
        send(&st, &w.agent, &w.a, &refused("0.5.201"))
            .await
            .unwrap();
    }
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, 1);

    // 다른 기기는 따로 한 줄, 최소 판이 오르면 새 줄.
    send(&st, &w.agent, &w.b, &refused("0.5.201"))
        .await
        .unwrap();
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, 2);
    send(&st, &w.agent, &w.a, &refused("0.5.202"))
        .await
        .unwrap();
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, 3);

    // 에이전트 둘·같은 기기 — 같은 (소유자, 기기, 최소 판)은 에이전트가 몇이든 한 줄이다. 둘째 에이전트의 DM 도 서지 않는다.
    let agent2: String = sqlx::query_scalar(
        "insert into account (kind, handle, display_name) values ('agent', 'th_a2_notice', 'th_a2_notice') returning id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (op, min) in [(&w.a, "0.5.201"), (&w.b, "0.5.201"), (&w.a, "0.5.202")] {
        send(&st, &agent2, op, &refused(min)).await.unwrap();
    }
    assert_eq!(notices(&pool, &agent2, &owner).await.0, 0);
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, 3);
    let dms: i64 = sqlx::query_scalar(
        "select count(*) from channel c join channel_member cm on cm.channel_id = c.id \
          where c.kind = 'dm' and cm.account_id = $1::uuid",
    )
    .bind(&agent2)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(dms, 0);
    // 최소 판이 바뀌면 새 줄 — 먼저 거절된 에이전트의 DM 에 서고, 다른 에이전트는 다시 모인다. 한꺼번에 와도 한 줄이다.
    send(&st, &agent2, &w.a, &refused("0.5.210")).await.unwrap();
    let (old, new) = (refused("0.5.210"), refused("0.5.211"));
    let (r1, r2, r3) = tokio::join!(
        send(&st, &w.agent, &w.a, &old),
        send(&st, &w.agent, &w.a, &new),
        send(&st, &agent2, &w.a, &new),
    );
    r1.unwrap();
    r2.unwrap();
    r3.unwrap();
    let (mine, theirs) = (
        notices(&pool, &w.agent, &owner).await.0,
        notices(&pool, &agent2, &owner).await.0,
    );
    // 0.5.210 은 둘째 에이전트의 DM 에 한 줄, 0.5.211 은 둘 가운데 먼저 닿은 쪽에 한 줄.
    assert!(theirs >= 1, "{theirs}");
    assert_eq!(mine + theirs, 5);
    let before = mine;

    // 판을 모르는 기기는 제 문구로.
    let unknown = Refused {
        reason: "unknown",
        version: None,
        min: "0.5.203".into(),
    };
    send(&st, &w.agent, &w.b, &unknown).await.unwrap();
    let (n, last) = notices(&pool, &w.agent, &owner).await;
    assert_eq!(n, before + 1);
    assert_eq!(last.unwrap().2, "system.operator.outdatedUnknown");

    // 폐기된 기기·없는 기기는 알리지 않는다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&w.a],
    )
    .await;
    send(&st, &w.agent, &w.a, &refused("0.5.204"))
        .await
        .unwrap();
    send(
        &st,
        &w.agent,
        "00000000-0000-4000-8000-000000000002",
        &refused("0.5.204"),
    )
    .await
    .unwrap();
    assert_eq!(notices(&pool, &w.agent, &owner).await.0, before + 1);

    // 알림은 부름이 아니다 — 그 줄로 깨움 행이 서지 않는다.
    let woke: i64 = sqlx::query_scalar(
        "select count(*) from agent_wake k join message m on m.id = k.message_id \
          where m.author_id = $1::uuid and m.meta ? 'operatorOutdated'",
    )
    .bind(&w.agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(woke, 0);
}
