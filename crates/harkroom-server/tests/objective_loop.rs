//! 목적 루프 본체(`core::objective_loop`, LP2)를 실제 Postgres 로 본다 — 끝 선언이 그 턴의 것일 때만 읽히는지, 보통 글로는 닫지 않고
//! 다시 부르는지(대기 줄 + 예약 행, inbox 는 쓰지 않는다), 회차 칸이 오르고 사람 글에 따라 움직이는지, `shadow` 는 아무것도 적지
//! 않는지. 회차 상한·헛돎 멈춤은 걷었다 — 회차가 쌓이고 진전이 없어도 카드 없이 계속 다시 부르는지도 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::mcp::objective::{Objective, declare};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::objective_loop::{
    LOOP_ON_PRIVILEGES, LOOP_PRIVILEGES, Step, Switch, WAKE_LOOP_SQL, peek, run,
};
use harkroom_server::core::objective_stall::STALL_PRIVILEGES;
use harkroom_server::core::turn_end_judge::{Judged, Mode, judge_as};
use harkroom_server::core::turn_lease::{Issue, end, issue};
use harkroom_server::core::work_route::route_with;
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn exec(admin: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(admin).await.unwrap();
}

async fn count(admin: &PgPool, sql: &'static str, binds: &[&str]) -> i64 {
    let mut q = sqlx::query_scalar::<_, i64>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

struct Env {
    admin: PgPool,
    human: String,
    agent: String,
    op: String,
    ch: String,
}

/// 한 턴: 사람이 에이전트를 부른 글(스레드 뿌리) + 뿌리 작업 + 그 글의 임대.
struct Turn {
    cause: String,
    lease: String,
    token: String,
    work: String,
}

impl Env {
    /// `capable` 이면 발급 줄에 러너 표지(`caps: ["objective"]`)를 싣는다 — 임대 라우트가 남기는 줄과 같은 꼴.
    async fn turn(&self, capable: bool) -> Turn {
        let cause = one(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
            &[&self.ch, &self.human],
        )
        .await;
        exec(
            &self.admin,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
            &[&self.agent, &cause],
        )
        .await;
        let made = route_with(&self.admin, &cause, std::slice::from_ref(&self.agent))
            .await
            .unwrap();
        assert_eq!(made.len(), 1);
        let Issue::Ok(i) = issue(&self.admin, &self.agent, &self.op, &cause, None)
            .await
            .unwrap()
        else {
            panic!("lease not issued");
        };
        // 실제 턴에서는 러너가 그 부름을 읽음 처리한다 — 안 읽힌 글이 남으면 닫기 전 확인이 닫기를 건너뛴다.
        exec(
            &self.admin,
            "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered')",
            &[&self.agent, &cause],
        )
        .await;
        let caps = if capable { "[\"objective\"]" } else { "[]" };
        exec(
            &self.admin,
            "insert into audit_log(action, target, detail) values ('secret.lease.issued', $1, \
               jsonb_build_object('leaseId', $2::text, 'caps', $3::jsonb))",
            &[&self.agent, &i.lease_id, caps],
        )
        .await;
        Turn {
            cause,
            lease: i.lease_id,
            token: i.token,
            work: made[0].0.clone(),
        }
    }

    /// 에이전트가 그 스레드에 쓴 보통 글(`meta`).
    async fn says(&self, t: &Turn, meta: &str) {
        exec(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', $3::jsonb, $4::uuid)",
            &[&self.ch, &self.agent, meta, &t.cause],
        )
        .await;
    }

    async fn finish(&self, t: &Turn, looping: Switch) -> Judged {
        assert!(
            end(&self.admin, &t.lease, &t.token, &self.agent)
                .await
                .unwrap()
        );
        judge_as(&self.admin, &t.lease, &self.agent, Mode::On, looping)
            .await
            .unwrap()
            .expect("judged")
    }

    /// 작업 행의 (상태, 닫힘, 회차, 진전 없는 회차 수).
    async fn work(&self, id: &str) -> (String, bool, i32, i32) {
        sqlx::query_as(
            "select state, closed_at is not null, loop_round, loop_idle from work where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }

    /// 그 스레드에 선 루프 대기 줄의 예약 행 수(안 뜬 것).
    async fn loop_wakes(&self, t: &Turn) -> i64 {
        count(
            &self.admin,
            "select count(*) from agent_wake k join message m on m.id = k.message_id \
              where k.account_id = $1::uuid and m.thread_root_id = $2::uuid and k.fired_at is null \
                and m.meta->'wake' ? 'loop'",
            &[&self.agent, &t.cause],
        )
        .await
    }
}

#[tokio::test]
async fn loop_recalls_until_the_turn_declares_and_reads_only_that_turns_declaration() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let needed = [LOOP_PRIVILEGES, LOOP_ON_PRIVILEGES, STALL_PRIVILEGES].concat();
    let missing = harkroom_server::write::missing_in(&admin, &needed, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["ol_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["ol_rs_agent"]).await;
    let other = one(&admin, AGENT, &["ol_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "ol-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ol-rs", &human],
    )
    .await;
    for member in [&human, &agent, &other] {
        exec(
            &admin,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, member],
        )
        .await;
    }
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    let e = Env {
        admin: admin.clone(),
        human,
        agent,
        op,
        ch,
    };

    // ① 꺼짐 — 선언을 읽지 않고 지금 규칙대로 보통 글로 닫는다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::Off).await;
    assert_eq!(
        (j.close.map(|c| c.by), j.closed, j.capable),
        (Some("answered"), true, false)
    );

    // ② shadow — 닫기는 그대로(보통 글로 닫힘), 「했을 일」만 돌려주고 회차 칸·예약은 그대로다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::Shadow).await;
    assert_eq!((j.close.map(|c| c.by), j.capable), (Some("answered"), true));
    let n = run(&admin, None, &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    // 이 턴이 방금 닫은 작업이다 — 다시 부를 것은 닫힌 작업이라 물러난다.
    assert_eq!(n.step, Step::Skip("closed"));
    assert_eq!(e.loop_wakes(&t).await, 0);
    assert_eq!(e.work(&t.work).await.2, 0);

    // ③ on — 보통 글로는 닫지 않고 다시 부른다: 회차 1, 대기 줄 + 예약 행 하나, inbox 는 쓰지 않는다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    assert_eq!((j.close, j.closed, j.declared), (None, false, None));
    let inbox_before = count(&admin, "select count(*) from inbox", &[]).await;
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Recall("answered"));
    assert_eq!(n.round.map(|r| (r.round, r.idle)), Some((1, 0)));
    assert_eq!(n.posted, Some(true));
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 1, 0));
    assert_eq!(e.loop_wakes(&t).await, 1);
    assert_eq!(
        count(&admin, "select count(*) from inbox", &[]).await,
        inbox_before
    );
    let (author, round, delay): (String, i64, f64) = sqlx::query_as(
        "select m.author_id::text, (m.meta->'wake'->'loop'->>'round')::int8, \
                extract(epoch from (k.wake_at - now()))::float8 \
           from agent_wake k join message m on m.id = k.message_id \
          where m.thread_root_id = $1::uuid and m.meta->'wake' ? 'loop'",
    )
    .bind(&t.cause)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((author.as_str(), round), (e.agent.as_str(), 1));
    assert!((60.0..=121.0).contains(&delay), "{delay}");
    // 다시 부른 줄에는 원인 사슬이 없다 — 대기 줄에 사람(principal)이, 예약 행에 위임장이 실리지 않는다.
    assert_eq!(
        count(
            &admin,
            "select count(*) from agent_wake k join message m on m.id = k.message_id \
              where m.thread_root_id = $1::uuid and m.meta->'wake' ? 'loop' \
                and m.principal_account_id is null and m.mandate_id is null and k.mandate_id is null",
            &[&t.cause],
        )
        .await,
        1
    );
    // 걸린 예약이 있는 동안에는 또 부르지 않는다(같은 턴 끝을 두 번 봐도).
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Wait("wake"));
    assert_eq!(e.loop_wakes(&t).await, 1);
    // 남의 작업은 읽히지 않는다.
    assert!(peek(&admin, &t.work, &other).await.unwrap().is_none());

    // 예약이 뜬 뒤 진전 없이 또 끝나면 회차 2·진전 없는 회차 1(간격 10분). 상한에서는 멈추고, 사람이 글을 쓰면 1 부터 다시.
    exec(
        &admin,
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
        &[&e.agent],
    )
    .await;
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        n.round.map(|r| (r.round, r.idle, r.changed)),
        Some((2, 1, false))
    );
    exec(
        &admin,
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
        &[&e.agent],
    )
    .await;
    sqlx::query("update work set loop_round = $2 where id = $1::uuid")
        .bind(&t.work)
        .bind(1_000)
        .execute(&admin)
        .await
        .unwrap();
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    // 회차 상한은 없다 — 회차가 아무리 쌓여도 멈춤 카드 없이 다시 부른다.
    assert!(matches!(n.step, Step::Recall(_)), "{:?}", n.step);
    assert_eq!(n.round.map(|r| r.round), Some(1_001));
    assert_eq!(e.loop_wakes(&t).await, 1);
    assert_eq!(
        count(
            &admin,
            "select count(*) from message where thread_root_id = $1::uuid and meta ? 'loopStall'",
            &[&t.cause],
        )
        .await,
        0
    );
    exec(
        &admin,
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
        &[&e.agent],
    )
    .await;
    exec(
        &admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'go on', 'user', $3::uuid)",
        &[&e.ch, &e.human, &t.cause],
    )
    .await;
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.round.map(|r| (r.round, r.idle)), Some((1, 0)));
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 1, 0));

    // ④ 그 턴의 `done` 선언(원인 글이 임대와 같다) → 닫는다. 다시 부르지 않는다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let hit = declare(
        &admin,
        &t.cause,
        &e.agent,
        Objective::Done,
        Some("00000000-0000-4000-8000-0000000000aa"),
        Some(&t.cause),
    )
    .await
    .unwrap();
    assert_eq!(hit.as_deref(), Some(t.work.as_str()));
    let j = e.finish(&t, Switch::On).await;
    assert_eq!(j.declared, Some(Objective::Done));
    assert_eq!((j.close.map(|c| c.by), j.closed), (Some("declared"), true));
    assert_eq!(e.work(&t.work).await.0, "done");
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Close("declared"));
    assert_eq!(e.loop_wakes(&t).await, 0);

    // ⑤ 다른 턴이 이 스레드 id 만 넣어 남긴 선언(원인 글이 없거나 다르다)은 읽히지 않는다 — 닫지 않고 다시 부른다.
    let t = e.turn(true).await;
    let elsewhere = e.turn(true).await;
    declare(&admin, &t.cause, &e.agent, Objective::Done, None, None)
        .await
        .unwrap();
    declare(
        &admin,
        &t.cause,
        &e.agent,
        Objective::Done,
        None,
        Some(&elsewhere.cause),
    )
    .await
    .unwrap();
    e.says(&t, "{\"objective\":\"done\"}").await;
    let meta = format!(
        "{{\"objective\":\"done\",\"objectiveCause\":\"{}\"}}",
        elsewhere.cause
    );
    e.says(&t, &meta).await;
    let j = e.finish(&t, Switch::On).await;
    assert_eq!((j.declared, j.close, j.closed), (None, None, false));
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Recall("answered"));
    assert_eq!(e.work(&t.work).await.0, "open");

    // ⑥ 글의 `waiting` 선언(원인 글이 맞다) → 기다린다. 닫지도 부르지도 않는다.
    let t = e.turn(true).await;
    let meta = format!(
        "{{\"objective\":\"waiting\",\"objectiveCause\":\"{}\"}}",
        t.cause
    );
    e.says(&t, &meta).await;
    let j = e.finish(&t, Switch::On).await;
    assert_eq!((j.declared, j.closed), (Some(Objective::Waiting), false));
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Wait("declared"));
    assert_eq!(e.loop_wakes(&t).await, 0);

    // ⑦ 끝 선언을 모르는 러너의 턴 — 닫지도 다시 부르지도 않는다(끝나지 않음으로 남는다).
    let t = e.turn(false).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    assert_eq!((j.capable, j.close, j.closed), (false, None, false));
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Skip("no_caps"));
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 0, 0));
    assert_eq!(e.loop_wakes(&t).await, 0);

    // ⑧ 보고로 끝난 턴은 켜져 있어도 그대로 닫힌다.
    let t = e.turn(true).await;
    e.says(&t, "{\"kind\":\"report\"}").await;
    let j = e.finish(&t, Switch::On).await;
    assert_eq!((j.close.map(|c| c.by), j.closed), (Some("report"), true));
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Close("report"));

    // ⑧-2 담당이 그 스레드에 새 글을 쓰면 진전이다(N8a). 루프가 담당 이름으로 세운 예약 대기 줄은 진전으로 치지 않는다 —
    // 2회차는 그 줄이 섰는데도 진전 없는 회차로 센다.
    {
        const FIRE: &str = "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null";
        let t = e.turn(true).await;
        e.says(&t, "{}").await;
        let j = e.finish(&t, Switch::On).await;
        for (says, want) in [
            (false, (1, 0)),
            (false, (2, 1)),
            (true, (3, 0)),
            (false, (4, 1)),
        ] {
            if says {
                e.says(&t, "{}").await;
            }
            let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                n.round.map(|r| (r.round, r.idle)),
                Some(want),
                "says={says}"
            );
            exec(&admin, FIRE, &[&e.agent]).await;
        }
    }

    // ⑨ 헛돎 멈춤은 걷었다 — 진전 없는 회차가 아무리 이어져도 카드 없이 다시 부른다.
    const FIRE: &str =
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null";
    const CARDS: &str =
        "select count(*) from message where thread_root_id = $1::uuid and meta ? 'loopStall'";
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    for want in [(1, 0), (2, 1), (3, 2), (4, 3), (5, 4), (6, 5)] {
        let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n.round.map(|r| (r.round, r.idle)), Some(want));
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 0);
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 6, 5));

    // ⑫ 위임받은 작업의 멈춤(FX1b) — 카드 없이 멈추고, 그 위임의 위임자에게 알림 한 줄을 넣는다. 작업 하나에 한 번뿐이다.
    use harkroom_server::core::objective_stall::{EVENT_LEAD_NOTIFIED, LEAD_NOTICE_PRIVILEGES};
    use harkroom_server::core::work_shadow::delegation_created_with;
    let missing = harkroom_server::write::missing_in(&admin, LEAD_NOTICE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[&e.ch, &e.human],
    )
    .await;
    let deleg_msg = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
        &[&e.ch, &other, &root],
    )
    .await;
    let team = one(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["ol rs", &e.human],
    )
    .await;
    let deleg = one(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &other, &e.ch, &root],
    )
    .await;
    exec(
        &admin,
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        &[&deleg, &e.agent],
    )
    .await;
    assert_eq!(delegation_created_with(&admin, &deleg).await.unwrap(), 1);
    let child = one(
        &admin,
        "select id::text from work where delegation_id = $1::uuid and assignee_account_id = $2::uuid",
        &[&deleg, &e.agent],
    )
    .await;
    exec(
        &admin,
        "insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
        &[&e.agent, &deleg_msg],
    )
    .await;
    let Issue::Ok(i) = issue(&admin, &e.agent, &e.op, &deleg_msg, None)
        .await
        .unwrap()
    else {
        panic!("lease not issued");
    };
    exec(
        &admin,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered')",
        &[&e.agent, &deleg_msg],
    )
    .await;
    exec(
        &admin,
        "insert into audit_log(action, target, detail) values ('secret.lease.issued', $1, \
           jsonb_build_object('leaseId', $2::text, 'caps', '[\"objective\"]'::jsonb))",
        &[&e.agent, &i.lease_id],
    )
    .await;
    exec(
        &admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid)",
        &[&e.ch, &e.agent, &root],
    )
    .await;
    assert!(end(&admin, &i.lease_id, &i.token, &e.agent).await.unwrap());
    let j = judge_as(&admin, &i.lease_id, &e.agent, Mode::On, Switch::On)
        .await
        .unwrap()
        .expect("judged");
    let target = j.target.clone().expect("delegated work");
    assert_eq!(
        (target.work_id.as_str(), target.root),
        (child.as_str(), false)
    );
    for want in [(1, 0), (2, 1), (3, 2)] {
        let n = run(&admin, Some(&st), &e.agent, &i.lease_id, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n.round.map(|r| (r.round, r.idle)), Some(want));
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    // 위임받은 작업도 진전 없이 멈추지 않는다 — 계속 다시 부르고, 위임자 멈춤 알림·카드는 서지 않는다.
    let n = run(&admin, Some(&st), &e.agent, &i.lease_id, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.round.map(|r| (r.round, r.idle)), Some((4, 3)));
    assert_eq!(
        count(
            &admin,
            "select count(*) from work_event where work_id = $1::uuid and kind = $2",
            &[&child, EVENT_LEAD_NOTIFIED],
        )
        .await,
        0
    );
    assert_eq!(count(&admin, CARDS, &[&root]).await, 0);
}

/// N1 — 일 단위 지문(`State::mark_work`)은 이 작업의 턴이 남긴 것만 본다: 옆 일의 글·같은 본문 되풀이·남의 계획 단계로는
/// 바뀌지 않고, 스레드 지문(`State::mark`)은 예전처럼 그 스레드의 움직임 전부로 바뀐다.
#[tokio::test]
async fn work_scoped_mark_moves_only_with_what_this_works_turns_left() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["ol_n1_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["ol_n1_agent"]).await;
    let other = one(&admin, AGENT, &["ol_n1_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "ol-n1-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ol-n1", &human],
    )
    .await;
    for member in [&human, &agent, &other] {
        exec(
            &admin,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, member],
        )
        .await;
    }
    let e = Env {
        admin: admin.clone(),
        human,
        agent,
        op,
        ch,
    };
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    // 켠 루프의 턴 끝 판정이 이 작업에 `turn.judged`(원인 글 포함)를 남긴다 — 그것이 「이 작업의 턴」이다.
    e.finish(&t, Switch::On).await;
    let marks = || async {
        let s = peek(&admin, &t.work, &e.agent).await.unwrap().unwrap();
        (s.mark, s.mark_work)
    };
    // 그 스레드에 담당이 쓴 글 — `$3` 본문, `$4` 그 글을 낸 턴의 원인 글.
    const POST: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, cause_message_id) \
         values ($1::uuid, $2::uuid, $3, 'user', $5::uuid, $4::uuid)";
    let (thread0, work0) = marks().await;

    // ① 옆 일의 턴(다른 원인 글)이 쓴 글 — 스레드 지문만 바뀐다.
    let elsewhere = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'other call', 'user') returning id::text",
        &[&e.ch, &e.human],
    )
    .await;
    exec(
        &admin,
        POST,
        &[&e.ch, &e.agent, "from another call", &elsewhere, &t.cause],
    )
    .await;
    let (thread1, work1) = marks().await;
    assert_ne!(thread1, thread0);
    assert_eq!(
        work1, work0,
        "a neighbour turn's post is not this work's progress"
    );

    // ② 이 작업의 턴이 쓴 새 글 — 일 단위 지문이 바뀐다.
    exec(
        &admin,
        POST,
        &[&e.ch, &e.agent, "step done", &t.cause, &t.cause],
    )
    .await;
    let (_, work2) = marks().await;
    assert_ne!(work2, work1);

    // ③ 같은 본문을 다시 올림 — 스레드 지문은 바뀌고 일 단위 지문은 그대로다.
    let (thread2, _) = marks().await;
    exec(
        &admin,
        POST,
        &[&e.ch, &e.agent, "step done", &t.cause, &t.cause],
    )
    .await;
    let (thread3, work3) = marks().await;
    assert_ne!(thread3, thread2);
    assert_eq!(work3, work2, "a repeated body is not progress");

    // ④ 계획판 — 단계 고침 기록(258)에서 담당이 이 작업의 턴(원인 글)으로 적은 줄만 센다. 판 내용·판 번호만 바뀌는 것
    //    (남이 고침·기록 없는 옛 고침)은 일 단위 지문을 바꾸지 않는다.
    exec(
        &admin,
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, jsonb_build_object('goal', 'g', 'steps', \
           jsonb_build_array(jsonb_build_object('id', 's1', 'title', 'mine', 'state', 'pending', 'assigneeId', $3::text), \
                             jsonb_build_object('id', 's2', 'title', 'theirs', 'state', 'pending', 'assigneeId', $4::text))))",
        &[&t.cause, &e.ch, &e.agent, &other],
    )
    .await;
    let (thread4, work4) = marks().await;
    assert_ne!(thread4, thread3);
    assert_eq!(work4, work3, "a plan with no edit rows starts at zero");
    const EDIT: &str = "insert into thread_plan_step_edit (root_id, step_id, account_id, cause_message_id, rev) \
         values ($1::uuid, 's1', $2::uuid, $3::uuid, $4::int8)";
    // 관리자(다른 계정)가 내 단계를 고침 — 그대로.
    exec(&admin, EDIT, &[&t.cause, &other, &t.cause, "2"]).await;
    assert_eq!(marks().await.1, work4, "someone else's edit of my step");
    // 같은 담당의 옆 일(다른 원인 글)이 고침 — 그대로.
    exec(&admin, EDIT, &[&t.cause, &e.agent, &elsewhere, "3"]).await;
    assert_eq!(marks().await.1, work4, "a neighbour turn's edit");
    // 이 작업의 턴이 고침 — 바뀐다.
    exec(&admin, EDIT, &[&t.cause, &e.agent, &t.cause, "4"]).await;
    assert_ne!(marks().await.1, work4);

    // 신호 C — 고리 재료 문장이 실제 스키마에서 읽힌다. 사람 글이 깨운 턴은 예약으로 깬 턴이 아니고, 지난 사건이 없으면 횟수·지문이 비어 있다.
    type WakeRow = (bool, bool, bool, Option<i32>, Option<String>, bool);
    let wake_row = || async {
        sqlx::query_as::<_, WakeRow>(WAKE_LOOP_SQL)
            .bind(&t.work)
            .bind(&e.agent)
            .bind(&t.cause)
            .fetch_one(&admin)
            .await
            .unwrap()
    };
    let first = wake_row().await;
    assert_eq!((first.0, first.1, first.2), (false, false, false));
    assert_eq!((first.3, first.4.as_deref()), (None, None));
    // 지난 사건이 있으면 그 횟수·지문을 읽고, 그 뒤 사람 글이 없으면 「사람 글 있음」은 거짓이다.
    exec(
        &admin,
        "insert into work_event (work_id, kind, payload) values ($1::uuid, 'loop.wake_only', jsonb_build_object('n', 3, 'mark', $2::text))",
        &[&t.work, "m"],
    )
    .await;
    let second = wake_row().await;
    assert_eq!((second.3, second.4.as_deref()), (Some(3), Some("m")));
    assert!(!second.5);
    // 남의 작업으로는 0줄이다.
    let none = sqlx::query_as::<_, WakeRow>(WAKE_LOOP_SQL)
        .bind(&t.work)
        .bind(&other)
        .bind(&t.cause)
        .fetch_optional(&admin)
        .await
        .unwrap();
    assert!(none.is_none());
}

/// V2 — 진전 없음 사다리(`HARKROOM_STALL_LADDER=on`): 위임자 알림은 진전 없는 구간마다 한 번, 그래도 그대로면 사람 카드 한 장을
/// 세우고 쉰다. 한도 대기로 끝난 턴은 실패로 닫지 않는다.
#[tokio::test]
async fn the_ladder_tells_the_lead_once_a_streak_then_asks_a_person() {
    use harkroom_server::core::objective_stall::{
        EVENT_LEAD_NOTIFIED, EVENT_STALLED, OPTION_WRAP_UP, on_answer,
    };
    use harkroom_server::core::quota_wait::{Wait, schedule};
    use harkroom_server::core::work_shadow::{Verdict, delegation_created_with};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치 env 는 프로세스에 한 번 읽힌다 — 시험마다 프로세스가 따로다(nextest).
    unsafe {
        std::env::set_var("HARKROOM_STALL_LADDER", "on");
    }
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["ol_v2_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["ol_v2_agent"]).await;
    let lead = one(&admin, AGENT, &["ol_v2_lead"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "ol-v2-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ol-v2", &human],
    )
    .await;
    for member in [&human, &agent, &lead] {
        exec(
            &admin,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, member],
        )
        .await;
    }
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    let e = Env {
        admin: admin.clone(),
        human,
        agent,
        op,
        ch,
    };
    const FIRE: &str =
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null";
    const CARDS: &str =
        "select count(*) from message where thread_root_id = $1::uuid and meta ? 'loopStall'";
    const EVENTS: &str = "select count(*) from work_event where work_id = $1::uuid and kind = $2";

    // ① 뿌리 작업 — 알릴 위임자가 없다. 간격이 끝까지 벌어질 회차에 카드 한 장을 세우고 다시 부르지 않는다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    for want in [(1, 0), (2, 1), (3, 2)] {
        let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n.round.map(|r| (r.round, r.idle)), Some(want));
        assert_eq!(n.ladder, None);
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (n.step, n.posted, n.ladder),
        (Step::Stall("card"), Some(true), Some("card"))
    );
    assert_eq!(e.loop_wakes(&t).await, 0);
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 1);
    assert_eq!(count(&admin, EVENTS, &[&t.work, EVENT_STALLED]).await, 1);
    // 카드가 열려 있는 동안에는 또 세우지도 부르지도 않는다.
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Wait("ask"));
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 1);

    // ② 넘겨받은 일 — 구간마다 위임자에게 한 번, 그다음 사람 카드.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let deleg_msg = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
        &[&e.ch, &lead, &t.cause],
    )
    .await;
    let team = one(
        &admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["ol v2", &e.human],
    )
    .await;
    let deleg = one(
        &admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &lead, &e.ch, &t.cause],
    )
    .await;
    exec(
        &admin,
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        &[&deleg, &e.agent],
    )
    .await;
    assert_eq!(delegation_created_with(&admin, &deleg).await.unwrap(), 1);
    let child = one(
        &admin,
        "select id::text from work where delegation_id = $1::uuid and assignee_account_id = $2::uuid",
        &[&deleg, &e.agent],
    )
    .await;
    let mut j = e.finish(&t, Switch::On).await;
    // 판정은 같은 턴의 것을 쓰고 맡은 작업만 넘겨받은 일로 바꾼다 — 여기서 보는 것은 루프의 회차다.
    let target = j.target.as_mut().expect("target");
    target.work_id = child.clone();
    target.root = false;
    const NOTICES: &str = "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid and reason = 'delegation_update'";
    const READ: &str = "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and state in ('pending', 'delivered')";
    // (새 글을 쓰는가, 진전 없는 회차 수, 사다리, 지금까지 알린 수)
    for (says, idle, ladder, told) in [
        (false, 0, None, 0),
        (false, 1, Some("lead"), 1),
        (false, 2, None, 1),
        (true, 0, None, 1),
        (false, 1, Some("lead_again"), 2),
        (false, 2, None, 2),
    ] {
        if says {
            e.says(&t, "{}").await;
        }
        let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (n.round.map(|r| r.idle), n.ladder),
            (Some(idle), ladder),
            "{:?}",
            n.step
        );
        assert_eq!(
            count(&admin, EVENTS, &[&child, EVENT_LEAD_NOTIFIED]).await,
            told
        );
        assert_eq!(count(&admin, NOTICES, &[&lead, &deleg_msg]).await, told);
        exec(&admin, FIRE, &[&e.agent]).await;
        exec(&admin, READ, &[&lead]).await;
    }
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (n.step, n.posted, n.ladder),
        (Step::Stall("delegated"), Some(true), Some("card"))
    );
    assert_eq!(e.loop_wakes(&t).await, 0);
    let (card, second): (String, String) = sqlx::query_as(
        "select id::text, meta->'ask'->'options'->1->>'id' from message \
          where thread_root_id = $1::uuid and meta->'loopStall'->>'workId' = $2",
    )
    .bind(&t.cause)
    .bind(&child)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(second, OPTION_WRAP_UP);
    // [그만두기] — 서버가 닫지 않는다. 담당을 깨우고(참) 회차를 처음으로 돌린다.
    let mut conn = admin.acquire().await.unwrap();
    assert!(
        on_answer(&mut conn, &card, &child, OPTION_WRAP_UP, &e.human)
            .await
            .unwrap()
    );
    let (_, closed, round, idle) = e.work(&child).await;
    assert_eq!((closed, round, idle), (false, 0, 0));

    // ③ 한도 대기 — 실패 글로 끝났어도 걸린 한도 대기 예약이 있으면 닫지 않고 기다린다. 예약이 없으면 지금처럼 닫는다.
    for waits in [true, false] {
        let t = e.turn(true).await;
        e.says(&t, "{\"kind\":\"failure\"}").await;
        if waits {
            assert!(
                schedule(&st, &e.ch, &t.cause, &e.agent, Wait::Until(0), None)
                    .await
                    .unwrap()
            );
        }
        let j = e.finish(&t, Switch::On).await;
        let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        if waits {
            assert_eq!((j.verdict, j.closed), (Verdict::WaitingOnWake, false));
            assert_eq!((n.step, n.ladder), (Step::Wait("quota"), Some("quota")));
            assert!(!e.work(&t.work).await.1);
        } else {
            assert_eq!((j.close.map(|c| c.by), j.closed), (Some("fail"), true));
            assert_eq!((n.step, n.ladder), (Step::Close("fail"), None));
        }
    }
}
