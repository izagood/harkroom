//! 뿌리 예산 그림자(`core::root_budget`, F1c-2a)를 실제 Postgres 로 본다 — 나무의 열린 작업 수·사람 신호 뒤 턴 수·
//! 다른 스레드에 세운 뿌리 수가 나무 안에서만 세어지는지. 읽기뿐이라 관리 연결로 한다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::root_budget::{
    Call, KIND_ROOT_TURNS, OPEN_CAP, Turn, counts, observe, observe_turn,
};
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
    human: String,
    ch: String,
}

impl Env {
    async fn msg(&self, author: &str, root: Option<&str>) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'hi', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(author)
        .bind(root)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// 뿌리 작업 — `source` 는 그 작업을 낳은 글.
    async fn root(&self, thread: &str, assignee: &str, source: &str) -> String {
        one(
            &self.admin,
            "insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, source_message_id) \
             select g, g, $1::uuid, $2::uuid, $3::uuid, $4::uuid from gen_random_uuid() g returning id::text",
            &[&self.ch, thread, assignee, source],
        )
        .await
    }

    async fn child(&self, root: &str, thread: &str, assignee: &str) -> String {
        one(
            &self.admin,
            "insert into work(parent_id, root_id, channel_id, thread_root_id, assignee_account_id) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $4::uuid) returning id::text",
            &[root, &self.ch, thread, assignee],
        )
        .await
    }

    async fn judged(&self, work: &str) {
        sqlx::query("insert into work_event (work_id, kind, payload) values ($1::uuid, 'turn.judged', '{}'::jsonb)")
            .bind(work)
            .execute(&self.admin)
            .await
            .unwrap();
    }

    async fn close(&self, work: &str) {
        sqlx::query("update work set state = 'done', closed_at = now() where id = $1::uuid")
            .bind(work)
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn root_budget_counts_stay_inside_one_tree() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["rb_rs_human"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["rb-rs", &human],
    )
    .await;
    let agent = |h: &'static str| {
        let admin = admin.clone();
        async move {
            one(
                &admin,
                "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
                &[h],
            )
            .await
        }
    };
    let (a, b) = (agent("rb_rs_a").await, agent("rb_rs_b").await);
    let e = Env { admin, human, ch };

    // 스레드 t1 — 에이전트 a 의 뿌리와 하위 둘(b 담당). 스레드 t2 — a 의 글이 b 에게 세운 다른 나무.
    let t1 = e.msg(&e.human, None).await;
    let r1 = e.root(&t1, &a, &t1).await;
    let (c1, c2) = (e.child(&r1, &t1, &b).await, e.child(&r1, &t1, &b).await);
    let t2 = e.msg(&a, None).await;
    let r2 = e.root(&t2, &b, &t2).await;
    e.child(&r2, &t2, &a).await;

    let call = |thread: &'static str, agent: &'static str| Call {
        delegation_id: Some("00000000-0000-4000-8000-000000000001"),
        agent_id: agent,
        channel_id: "",
        thread_root_id: thread,
        cause_message_id: None,
        self_piece: false,
    };
    let (t1s, as_, bs): (&'static str, &'static str, &'static str) = (
        Box::leak(t1.clone().into_boxed_str()),
        Box::leak(a.clone().into_boxed_str()),
        Box::leak(b.clone().into_boxed_str()),
    );

    // 열린 작업은 그 나무 것만(뿌리 + 하위 둘). 다른 스레드의 나무는 안 세고, a 의 글이 세운 열린 뿌리로 따로 잡힌다.
    let (via, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(via, "thread");
    assert_eq!(n.root_id, r1);
    assert_eq!((n.open, n.turns, n.foreign_roots), (3, 0, 1));

    // 하위 담당(b)이 불러도 같은 나무다.
    let (_, nb) = counts(&e.admin, call(t1s, bs)).await.unwrap().unwrap();
    assert_eq!((nb.root_id.as_str(), nb.open), (r1.as_str(), 3));

    // 닫힌 작업은 빠진다.
    e.close(&c2).await;
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.open, 2);

    // 턴 수 — 나무 전체(뿌리·하위)의 판정 사건을 세고, 다른 나무의 것은 안 센다.
    e.judged(&r1).await;
    e.judged(&c1).await;
    e.judged(&r2).await;
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.turns, 2);

    // 사람의 새 글이 오면 그 뒤부터 다시 센다. 에이전트 글은 신호가 아니다.
    e.msg(&a, Some(&t1)).await;
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.turns, 2);
    sqlx::query("select pg_sleep(0.02)")
        .execute(&e.admin)
        .await
        .unwrap();
    e.msg(&e.human, Some(&t1)).await;
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.turns, 0);
    sqlx::query("select pg_sleep(0.02)")
        .execute(&e.admin)
        .await
        .unwrap();
    e.judged(&c1).await;
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.turns, 1);

    // 방금 선 위임의 작업은 세지 않는다 — 그 행이 이미 적혔든 아니든 같은 수다.
    let team = one(
        &e.admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["rb rs", &e.human],
    )
    .await;
    let dm = e.msg(&a, Some(&t1)).await;
    let deleg = one(
        &e.admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&dm, &team, &a, &e.ch, &t1],
    )
    .await;
    let fresh = e.child(&r1, &t1, &b).await;
    sqlx::query("update work set delegation_id = $2::uuid where id = $1::uuid")
        .bind(&fresh)
        .bind(&deleg)
        .execute(&e.admin)
        .await
        .unwrap();
    let ds: &'static str = Box::leak(deleg.into_boxed_str());
    let mut with = call(t1s, as_);
    with.delegation_id = Some(ds);
    let (_, n) = counts(&e.admin, with).await.unwrap().unwrap();
    assert_eq!(n.open, 2);
    let (_, n) = counts(&e.admin, call(t1s, as_)).await.unwrap().unwrap();
    assert_eq!(n.open, 3);

    // 상한에 닿으면 「거절했을 것」 한 줄.
    for _ in 0..OPEN_CAP {
        e.child(&r1, &t1, &b).await;
    }
    let ev = observe(&e.admin, with).await.unwrap();
    let d = ev.detail.unwrap();
    assert_eq!(ev.value, Some(1));
    assert_eq!(d["branch"], "would_refuse");
    assert_eq!(d["open"].as_i64(), Some(2 + OPEN_CAP));
    assert_eq!(ev.ref_id.as_deref(), Some(ds));

    // 작업이 없는 스레드 — 통과로 적는다.
    let t3: &'static str = Box::leak(e.msg(&e.human, None).await.into_boxed_str());
    let ev = observe(&e.admin, call(t3, as_)).await.unwrap();
    assert_eq!(ev.value, Some(0));
    assert_eq!(ev.detail.unwrap()["branch"], "no_work");
}

/// KB2 — 턴이 시작되는 자리의 턴 수 판정. 깨운 글의 저자(사람·에이전트)와 상한에 따라 갈래가 갈린다.
#[tokio::test]
async fn root_turn_shadow_judges_at_turn_start() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["rt_rs_human"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["rt-rs", &human],
    )
    .await;
    let a = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["rt_rs_a"],
    )
    .await;
    let b = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["rt_rs_b"],
    )
    .await;
    let e = Env { admin, human, ch };

    // 사람 글 t 가 a 를 불러 뿌리가 섰고, a 의 글 am 이 b 를 불러 하위가 섰다.
    let t = e.msg(&e.human, None).await;
    let r = e.root(&t, &a, &t).await;
    let am = e.msg(&a, Some(&t)).await;
    let c = e.child(&r, &t, &b).await;
    const LEASE: &str = "00000000-0000-4000-8000-0000000000aa";
    let turn = |agent: &'static str, cause: &'static str| Turn {
        lease_id: LEASE,
        agent_id: agent,
        channel_id: "",
        thread_root_id: "",
        cause_message_id: cause,
        reissue: false,
    };
    let leak = |s: &String| -> &'static str { Box::leak(s.clone().into_boxed_str()) };
    let (ts, ams, as_, bs) = (leak(&t), leak(&am), leak(&a), leak(&b));
    let at = |agent: &'static str, cause: &'static str| Turn {
        thread_root_id: ts,
        ..turn(agent, cause)
    };

    // 상한이 없으면 수만 적는다.
    for _ in 0..3 {
        e.judged(&c).await;
    }
    let ev = observe_turn(&e.admin, at(bs, ams), None).await.unwrap();
    assert_eq!(ev.kind, KIND_ROOT_TURNS);
    assert_eq!((ev.value, ev.ref_id.as_deref()), (Some(0), Some(LEASE)));
    let d = ev.detail.unwrap();
    assert_eq!(d["branch"], "uncapped");
    assert_eq!(d["turns"].as_i64(), Some(3));
    assert_eq!(d["humanCaused"], false);
    assert_eq!(d["rootId"], r);

    // 상한 아래 — 통과. 상한에 닿으면 에이전트가 낳은 턴은 「거절했을 것」.
    let ev = observe_turn(&e.admin, at(bs, ams), Some(4)).await.unwrap();
    assert_eq!(ev.detail.unwrap()["branch"], "pass");
    let ev = observe_turn(&e.admin, at(bs, ams), Some(3)).await.unwrap();
    assert_eq!(ev.value, Some(1));
    assert_eq!(ev.detail.unwrap()["branch"], "would_refuse");

    // 같은 수라도 사람 글이 깨운 턴은 막지 않는다.
    let ev = observe_turn(&e.admin, at(as_, ts), Some(3)).await.unwrap();
    assert_eq!(ev.value, Some(0));
    let d = ev.detail.unwrap();
    assert_eq!(d["branch"], "human_pass");
    assert_eq!(d["humanCaused"], true);

    // 사람의 새 글이 오면 다시 센다.
    sqlx::query("select pg_sleep(0.02)")
        .execute(&e.admin)
        .await
        .unwrap();
    e.msg(&e.human, Some(&t)).await;
    let ev = observe_turn(&e.admin, at(bs, ams), Some(3)).await.unwrap();
    let d = ev.detail.unwrap();
    assert_eq!(
        (d["branch"].as_str(), d["turns"].as_i64()),
        (Some("pass"), Some(0))
    );

    // 작업이 없는 스레드의 턴 — `no_work`.
    let t2 = leak(&e.msg(&e.human, None).await);
    let ev = observe_turn(
        &e.admin,
        Turn {
            thread_root_id: t2,
            ..turn(as_, t2)
        },
        Some(3),
    )
    .await
    .unwrap();
    assert_eq!(ev.value, Some(0));
    let d = ev.detail.unwrap();
    assert_eq!(d["branch"], "no_work");
    assert_eq!(d["humanCaused"], true);
}
