//! 에이전트별 동시 턴 상한(`core::turn_cap`)을 실제 Postgres 로 본다 — 스레드 임대를 잡는 자리에서 세고, 하트비트는 세지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 잡기는 그 역할로 한다.
use harkroom_server::core::turn_cap::{Outcome, Want, claim, work_for_cause};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

struct Env {
    admin: PgPool,
    w: PgPool,
    human: String,
    ch: String,
}

impl Env {
    async fn agent(&self, handle: &str) -> String {
        one(
            &self.admin,
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            &[handle],
        )
        .await
    }

    /// 스레드 뿌리 글 하나.
    async fn thread(&self) -> String {
        one(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
            &[&self.ch, &self.human],
        )
        .await
    }

    /// 그 에이전트가 그 스레드에서 맡은 열린 뿌리 작업 하나(`source` 가 있으면 그 글이 낳은 작업).
    async fn work(&self, agent: &str, root: &str, source: Option<&str>) -> String {
        sqlx::query_scalar(
            "with i as (select gen_random_uuid() as id) \
             insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
             select id, id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from i returning id::text",
        )
        .bind(&self.ch)
        .bind(root)
        .bind(agent)
        .bind(source)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    async fn take(&self, agent: &str, root: &str, holder: &str, cap: Option<i64>) -> Outcome {
        self.take_work(agent, root, "", holder, cap).await
    }

    async fn take_work(
        &self,
        agent: &str,
        root: &str,
        work: &str,
        holder: &str,
        cap: Option<i64>,
    ) -> Outcome {
        let want = Want {
            agent,
            channel: &self.ch,
            root,
            holder,
            ttl_secs: 90,
            work,
            operator: None,
        };
        claim(&self.w, want, cap).await.unwrap()
    }

    async fn live(&self, agent: &str) -> i64 {
        sqlx::query_scalar(
            "select count(*)::int8 from agent_thread_claim where agent_id = $1::uuid and expires_at > now()",
        )
        .bind(agent)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    async fn expire(&self, agent: &str, root: &str) {
        sqlx::query(
            "update agent_thread_claim set expires_at = now() - interval '1 second' \
              where agent_id = $1::uuid and thread_root_id = $2::uuid",
        )
        .bind(agent)
        .bind(root)
        .execute(&self.admin)
        .await
        .unwrap();
    }

    async fn release(&self, agent: &str, root: &str) {
        sqlx::query(
            "delete from agent_thread_claim where agent_id = $1::uuid and thread_root_id = $2::uuid",
        )
        .bind(agent)
        .bind(root)
        .execute(&self.admin)
        .await
        .unwrap();
    }
}

fn held(o: &Outcome) -> bool {
    matches!(o, Outcome::Held(_))
}

#[tokio::test]
async fn agent_turn_cap_counts_live_claims_and_spares_heartbeats() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tcap_rs_human"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tcap-rs", &human],
    )
    .await;
    let env = Env {
        admin,
        w,
        human,
        ch,
    };
    let a = env.agent("tcap_rs_a").await;
    let b = env.agent("tcap_rs_b").await;
    let (t1, t2, t3) = (env.thread().await, env.thread().await, env.thread().await);

    // 상한 2 — 두 스레드까지 잡고 세 번째는 막힌다. 막힌 잡기는 줄을 남기지 않는다.
    assert!(held(&env.take(&a, &t1, "r1", Some(2)).await));
    assert!(held(&env.take(&a, &t2, "r1", Some(2)).await));
    assert_eq!(
        env.take(&a, &t3, "r1", Some(2)).await,
        Outcome::Capped { live: 2, cap: 2 }
    );
    assert_eq!(env.live(&a).await, 2);

    // 하트비트(같은 holder 가 쥔 스레드를 다시 잡기)는 상한이 찼어도 늘린다 — 상한을 1 로 낮춰도 도는 턴은 끊기지 않는다.
    assert!(held(&env.take(&a, &t1, "r1", Some(2)).await));
    assert!(held(&env.take(&a, &t2, "r1", Some(1)).await));
    // 만료된 내 줄의 늦은 하트비트도 늘린다.
    env.expire(&a, &t2).await;
    assert!(held(&env.take(&a, &t2, "r1", Some(1)).await));
    assert_eq!(env.live(&a).await, 2);

    // 같은 에이전트의 다른 러너가 쥔 스레드 — 상한이 찼으면 상한이 먼저 답하고, 자리가 있으면 예전처럼 「남이 쥠」이다.
    assert_eq!(
        env.take(&a, &t1, "r2", Some(1)).await,
        Outcome::Capped { live: 1, cap: 1 }
    );
    assert!(matches!(
        env.take(&a, &t1, "r2", Some(3)).await,
        Outcome::Taken(Some(_))
    ));

    // 다른 에이전트는 따로 센다.
    assert!(held(&env.take(&b, &t3, "r1", Some(1)).await));
    assert_eq!(
        env.take(&b, &t1, "r1", Some(1)).await,
        Outcome::Capped { live: 1, cap: 1 }
    );

    // 놓으면 자리가 난다. 만료된 줄은 세지 않는다.
    env.release(&a, &t1).await;
    assert!(held(&env.take(&a, &t3, "r1", Some(2)).await));
    env.expire(&a, &t2).await;
    assert!(held(&env.take(&a, &t1, "r2", Some(2)).await));
    assert_eq!(env.live(&a).await, 2);

    // 상한 없음 — 세지 않는다(예전 문장 하나).
    let t4 = env.thread().await;
    assert!(held(&env.take(&a, &t4, "r1", None).await));
    assert!(matches!(
        env.take(&a, &t4, "r2", None).await,
        Outcome::Taken(Some(_))
    ));
    assert_eq!(env.live(&a).await, 3);
}

/// 같은 에이전트의 잡기가 한꺼번에 몰려도 상한을 넘지 않는다(에이전트마다 줄을 세운다).
#[tokio::test]
async fn concurrent_claims_never_exceed_the_cap() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tcap_rs_human2"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tcap-rs-2", &human],
    )
    .await;
    let env = std::sync::Arc::new(Env {
        admin,
        w,
        human,
        ch,
    });
    let a = env.agent("tcap_rs_many").await;
    let mut threads = Vec::new();
    for _ in 0..6 {
        threads.push(env.thread().await);
    }
    let mut tasks = Vec::new();
    for t in threads {
        let (env, a) = (env.clone(), a.clone());
        tasks.push(tokio::spawn(async move {
            env.take(&a, &t, "r1", Some(3)).await
        }));
    }
    let mut got = 0;
    for t in tasks {
        match t.await.unwrap() {
            Outcome::Held(_) => got += 1,
            Outcome::Capped { cap: 3, .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(got, 3);
    assert_eq!(env.live(&a).await, 3);
}

/// P2a(마이그레이션 249) — 작업 칸. 옛 러너(작업 칸 '')는 예전과 똑같이 스레드 하나에 임대 하나이고, 작업을 밝힌 잡기끼리만
/// 같은 스레드에서 동시에 잡힌다. '' 와 작업 잡기는 남의 것이면 서로를 막는다.
#[tokio::test]
async fn work_key_splits_a_thread_only_for_runners_that_name_the_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tcap_rs_human3"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tcap-rs-3", &human],
    )
    .await;
    let env = Env {
        admin,
        w,
        human,
        ch,
    };
    let a = env.agent("tcap_rs_work").await;

    for cap in [None, Some(16)] {
        // 옛 러너끼리 — 예전 그대로: 같은 스레드는 하나만, 하트비트는 늘린다.
        let t = env.thread().await;
        let w1 = &env.work(&a, &t, None).await;
        assert!(held(&env.take(&a, &t, "old-1", cap).await));
        assert!(held(&env.take(&a, &t, "old-1", cap).await), "하트비트");
        assert!(matches!(
            env.take(&a, &t, "old-2", cap).await,
            Outcome::Taken(Some(_))
        ));
        // 옛 러너가 쥔 스레드에는 새 러너의 작업 잡기도 못 들어간다(#866 겹침 방지).
        assert!(matches!(
            env.take_work(&a, &t, w1, "new-1", cap).await,
            Outcome::Taken(Some(_))
        ));
        env.release(&a, &t).await;

        // 작업을 밝힌 잡기끼리 — 같은 스레드라도 작업이 다르면 둘 다 잡힌다. 같은 작업은 하나만.
        let t = env.thread().await;
        let (w1, w2) = (&env.work(&a, &t, None).await, &env.work(&a, &t, None).await);
        assert!(held(&env.take_work(&a, &t, w1, "new-1", cap).await));
        assert!(held(&env.take_work(&a, &t, w2, "new-2", cap).await));
        assert!(
            held(&env.take_work(&a, &t, w2, "new-2", cap).await),
            "하트비트"
        );
        assert!(matches!(
            env.take_work(&a, &t, w1, "new-2", cap).await,
            Outcome::Taken(Some(_))
        ));
        // 작업 턴이 도는 스레드에 옛 러너의 '' 잡기는 못 들어간다.
        assert!(matches!(
            env.take(&a, &t, "old-1", cap).await,
            Outcome::Taken(Some(_))
        ));
        // 남의 작업 줄이 만료되면 '' 잡기가 넘겨받는다.
        env.release(&a, &t).await;
        assert!(held(&env.take_work(&a, &t, w1, "new-1", cap).await));
        env.expire(&a, &t).await;
        assert!(held(&env.take(&a, &t, "old-1", cap).await));
        env.release(&a, &t).await;
    }

    // 상한은 (스레드, 작업) 줄마다 센다 — 같은 스레드의 두 작업은 두 칸이다.
    let t = env.thread().await;
    let (w1, w2) = (&env.work(&a, &t, None).await, &env.work(&a, &t, None).await);
    assert!(held(&env.take_work(&a, &t, w1, "r", Some(2)).await));
    assert!(held(&env.take_work(&a, &t, w2, "r", Some(2)).await));
    let t2 = env.thread().await;
    let w3 = &env.work(&a, &t2, None).await;
    assert_eq!(
        env.take_work(&a, &t2, w3, "r", Some(2)).await,
        Outcome::Capped { live: 2, cap: 2 }
    );

    // P2a D2 · security ① — 러너가 밝힌 작업은 서버가 확인한다: 남의 스레드·남의 에이전트·닫힌 작업·없는 작업이면 BadWork.
    let b = env.agent("tcap_rs_work_b").await;
    let t3 = env.thread().await;
    let other_thread = env.work(&a, &t2, None).await;
    let others = env.work(&b, &t3, None).await;
    let closed = env.work(&a, &t3, None).await;
    sqlx::query("update work set closed_at = now(), state = 'done' where id = $1::uuid")
        .bind(&closed)
        .execute(&env.admin)
        .await
        .unwrap();
    for bad in [
        other_thread.as_str(),
        others.as_str(),
        closed.as_str(),
        "00000000-0000-4000-8000-0000000000ff",
    ] {
        assert_eq!(
            env.take_work(&a, &t3, bad, "chk", None).await,
            Outcome::BadWork,
            "{bad}"
        );
    }
    // 이미 쥔 줄의 하트비트는 작업이 닫혀도 끊지 않는다.
    let w4 = env.work(&a, &t3, None).await;
    assert!(held(&env.take_work(&a, &t3, &w4, "chk", None).await));
    sqlx::query("update work set closed_at = now(), state = 'done' where id = $1::uuid")
        .bind(&w4)
        .execute(&env.admin)
        .await
        .unwrap();
    assert!(
        held(&env.take_work(&a, &t3, &w4, "chk", None).await),
        "하트비트"
    );
    assert_eq!(
        env.take_work(&a, &t3, &w4, "chk-2", None).await,
        Outcome::BadWork,
        "다른 holder 의 새 잡기는 확인한다"
    );
}

/// P2a D2 — 원인 글로 작업을 정한다: 라우팅된 작업이 먼저, 없으면 그 글이 낳은 작업. 「스레드의 아무 열린 작업」으로는 정하지 않는다.
#[tokio::test]
async fn cause_message_picks_the_routed_or_sourced_open_work_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tcap_rs_human4"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tcap-rs-4", &human],
    )
    .await;
    let env = Env {
        admin,
        w,
        human,
        ch,
    };
    let a = env.agent("tcap_rs_cause").await;
    let t = env.thread().await;
    let resolve = |cause: String| {
        let (pool, a, ch, t) = (env.w.clone(), a.clone(), env.ch.clone(), t.clone());
        async move { work_for_cause(&pool, &a, &ch, &t, &cause).await.unwrap() }
    };
    // 스레드에 열린 작업이 있어도, 그 글과 이어지지 않으면 정하지 않는다.
    let unrelated = env.work(&a, &t, None).await;
    let reply = env.thread().await;
    assert_eq!(resolve(reply.clone()).await, None);
    // 그 글이 낳은 작업.
    let sourced = env.work(&a, &t, Some(&reply)).await;
    assert_eq!(
        resolve(reply.clone()).await.as_deref(),
        Some(sourced.as_str())
    );
    // 라우팅된 작업이 낳은 작업보다 먼저다.
    sqlx::query(
        "insert into work_event(work_id, kind, payload) values ($1::uuid, 'message.routed', jsonb_build_object('messageId', $2::text))",
    )
    .bind(&unrelated)
    .bind(&reply)
    .execute(&env.admin)
    .await
    .unwrap();
    assert_eq!(
        resolve(reply.clone()).await.as_deref(),
        Some(unrelated.as_str())
    );
    // 닫힌 작업으로는 정하지 않는다 — 다음 갈래로 간다.
    sqlx::query("update work set closed_at = now(), state = 'done' where id = $1::uuid")
        .bind(&unrelated)
        .execute(&env.admin)
        .await
        .unwrap();
    assert_eq!(
        resolve(reply.clone()).await.as_deref(),
        Some(sourced.as_str())
    );
    // 다른 에이전트의 작업은 정하지 않는다.
    let b = env.agent("tcap_rs_cause_b").await;
    let reply2 = env.thread().await;
    env.work(&b, &t, Some(&reply2)).await;
    assert_eq!(resolve(reply2).await, None);
}

/// C1 — 스레드 임대 줄의 오퍼레이터는 잡을 때 적히고, 살아 있는 동안 다른 오퍼레이터가 같은 holder 글자를 대도 안 바뀐다.
#[tokio::test]
async fn claim_row_keeps_the_operator_that_took_it() {
    use harkroom_server::core::turn_cap::RELEASE_SQL;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tcap_op_human"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tcap-op", &human],
    )
    .await;
    let f = Env {
        admin,
        w,
        human,
        ch,
    };
    let (agent, root) = (f.agent("tcap_op_a").await, f.thread().await);
    let (a, b) = (
        "00000000-0000-4000-8000-00000000000a",
        "00000000-0000-4000-8000-00000000000b",
    );
    let take = |holder: &'static str, op: Option<&'static str>| {
        let (w, agent, ch, root) = (f.w.clone(), agent.clone(), f.ch.clone(), root.clone());
        async move {
            let want = Want {
                agent: &agent,
                channel: &ch,
                root: &root,
                holder,
                ttl_secs: 90,
                work: "",
                operator: op,
            };
            matches!(claim(&w, want, None).await.unwrap(), Outcome::Held(_))
        }
    };
    let owner = || async {
        sqlx::query_scalar::<_, Option<String>>(
            "select operator_id::text from agent_thread_claim where agent_id = $1::uuid and thread_root_id = $2::uuid",
        )
        .bind(&agent)
        .bind(&root)
        .fetch_optional(&f.admin)
        .await
        .unwrap()
        .flatten()
    };
    let release = |holder: &'static str, op: &'static str| {
        let (w, agent, ch, root) = (f.w.clone(), agent.clone(), f.ch.clone(), root.clone());
        async move {
            sqlx::query(RELEASE_SQL)
                .bind(&agent)
                .bind(&ch)
                .bind(&root)
                .bind(holder)
                .bind("")
                .bind(op)
                .execute(&w)
                .await
                .unwrap()
                .rows_affected()
        }
    };
    assert!(take("h1", Some(a)).await);
    assert_eq!(owner().await.as_deref(), Some(a));
    // 다른 오퍼레이터가 같은 holder 로 하트비트 — 받되 주인은 그대로다. 놓기는 안 된다.
    assert!(take("h1", Some(b)).await);
    assert_eq!(owner().await.as_deref(), Some(a));
    assert_eq!(release("h1", b).await, 0);
    assert!(!take("h2", Some(b)).await, "다른 holder 는 지금처럼 거절");
    // 만료된 뒤 잡으면 새 주인이다 — 같은 holder 글자여도.
    f.expire(&agent, &root).await;
    assert!(take("h1", Some(b)).await);
    assert_eq!(owner().await.as_deref(), Some(b));
    assert_eq!(release("h1", b).await, 1);
    // 오퍼레이터를 모르는 줄은 모르는 채로 남는다(만료 전 하트비트가 채우지 않는다).
    assert!(take("h1", None).await);
    assert!(take("h1", Some(a)).await);
    assert_eq!(owner().await, None);
}
