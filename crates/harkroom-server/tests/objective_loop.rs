//! 목적 루프 본체(`core::objective_loop`, LP2)를 실제 Postgres 로 본다 — 끝 선언이 그 턴의 것일 때만 읽히는지, 보통 글로는 닫지 않고
//! 다시 부르는지(대기 줄 + 예약 행, inbox 는 쓰지 않는다), 회차 칸이 오르고 상한·사람 글에 따라 움직이는지, `shadow` 는 아무것도 적지
//! 않는지. 헛돎 멈춤(LP3) — 진전 없는 회차 3번 뒤 사람 앞 카드가 서고, 그 답이 작업을 닫거나 회차를 처음으로 돌리는지도 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ask::answer_with_option;
use harkroom_server::core::mcp::objective::{Objective, declare};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::objective_loop::{
    LOOP_ON_PRIVILEGES, LOOP_PRIVILEGES, ROUND_MAX, Step, Switch, peek, run, run_with,
};
use harkroom_server::core::objective_stall::{OPTION_CLOSE, OPTION_CONTINUE, STALL_PRIVILEGES};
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
            "insert into wake(account_id, message_id, reason, wire_id, state) values ($1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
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
        .bind(ROUND_MAX)
        .execute(&admin)
        .await
        .unwrap();
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    // 회차 상한 — 조용히 건너뛰지 않고 멈춤 카드를 세운다(표지에 `cap`). 예약은 서지 않고 회차 칸은 그대로다.
    assert_eq!((n.step, n.posted), (Step::Stall("cap_card"), Some(true)));
    assert_eq!(e.loop_wakes(&t).await, 0);
    let cap_card: (String, bool, bool) = sqlx::query_as(
        "select meta->'ask'->'to'->>'kind', (meta->'loopStall'->>'cap')::bool, body like '%20번 다시 불러%' \
           from message where thread_root_id = $1::uuid and meta ? 'loopStall'",
    )
    .bind(&t.cause)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(cap_card, (String::from("human"), true, true));
    assert_eq!(
        count(
            &admin,
            "select count(*) from work_event where work_id = $1::uuid and kind = 'loop.stalled' \
                and (payload->>'cap')::bool and (payload->>'card')::bool",
            &[&t.work],
        )
        .await,
        1
    );
    // 멈춤을 하지 않으면(권한 없음) 예전대로 건너뛴다. 읽기만이면 「멈췄을 것」을 돌려준다.
    let n = run_with(&admin, Some(&st), false, &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Skip("round_cap"));
    let n = run(&admin, None, &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("cap_card"), None));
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

    // ⑨ 헛돎 멈춤 — 진전 없는 회차가 3번 이어지면 다시 부르지 않고, 담당 이름으로 사람 앞 카드 한 장을 세운다.
    const FIRE: &str =
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null";
    const CARDS: &str =
        "select count(*) from message where thread_root_id = $1::uuid and meta ? 'loopStall'";
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    for want in [(1, 0), (2, 1), (3, 2)] {
        let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n.round.map(|r| (r.round, r.idle)), Some(want));
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    let inbox_agent =
        "select count(*) from wake where account_id = $1::uuid and state <> 'canceled'";
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("card"), Some(true)));
    // 회차는 그대로(부르지 않았다), 진전 없는 회차만 3. 상태 칸도 그대로다. 예약은 서지 않는다.
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 3, 3));
    assert_eq!(e.loop_wakes(&t).await, 0);
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 1);
    let (card, author, to, marked, clean): (String, String, String, String, bool) = sqlx::query_as(
        "select id::text, author_id::text, meta->'ask'->'to'->>'kind', meta->'loopStall'->>'workId', \
                principal_account_id is null and mandate_id is null and meta->'ask'->>'answeredWith' is null \
           from message where thread_root_id = $1::uuid and meta ? 'loopStall'",
    )
    .bind(&t.cause)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        (author.as_str(), to.as_str(), marked.as_str(), clean),
        (e.agent.as_str(), "human", t.work.as_str(), true)
    );
    assert_eq!(
        count(
            &admin,
            "select count(*) from work_event where work_id = $1::uuid and kind = 'loop.stalled' \
                and payload->>'card' = 'true' and actor_account_id is null",
            &[&t.work],
        )
        .await,
        1
    );
    // 에이전트는 이 카드에 답할 수 없다(사람 앞 카드). 남의 작업 id 를 표지에 넣어도 닿지 않는다(작성자·스레드로 묶인다).
    let mut conn = admin.acquire().await.unwrap();
    assert!(
        !answer_with_option(&admin, &mut conn, &card, &e.agent, OPTION_CLOSE)
            .await
            .unwrap()
    );
    assert!(!e.work(&t.work).await.1);
    // 사람이 [계속] → 회차 칸이 처음으로 돌아가고, 담당이 보통 카드처럼 깬다. 작업은 열려 있다.
    let before = count(&admin, inbox_agent, &[&e.agent]).await;
    assert!(
        answer_with_option(&admin, &mut conn, &card, &e.human, OPTION_CONTINUE)
            .await
            .unwrap()
    );
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 0, 0));
    assert_eq!(count(&admin, inbox_agent, &[&e.agent]).await, before + 1);
    assert_eq!(
        count(
            &admin,
            "select count(*) from work_event where work_id = $1::uuid and kind = 'loop.resumed' \
                and actor_account_id = $2::uuid and payload->>'by' = 'continue'",
            &[&t.work, &e.human],
        )
        .await,
        1
    );
    // 다음 턴 끝은 회차 1 부터 다시 부른다.
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.round.map(|r| (r.round, r.idle)), Some((1, 0)));
    exec(&admin, FIRE, &[&e.agent]).await;

    // ⑩ 다시 멈춘 뒤 사람이 [목적 닫기] → 뿌리 작업이 `canceled` 로 닫히고, 담당은 깨우지 않는다.
    for _ in 0..2 {
        run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    let n = run(&admin, Some(&st), &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n.step, Step::Stall("card"));
    let card2: String = sqlx::query_scalar(
        "select id::text from message where thread_root_id = $1::uuid and meta ? 'loopStall' \
            and meta->'ask'->>'answeredWith' is null",
    )
    .bind(&t.cause)
    .fetch_one(&admin)
    .await
    .unwrap();
    // 표지가 남의 작업을 가리키는 카드는 그 작업에 닿지 않는다 — 다른 스레드의 열린 작업 id 로 바꿔 답해 본다.
    let elsewhere = e.turn(true).await;
    sqlx::query("update message set meta = jsonb_set(meta, '{loopStall,workId}', to_jsonb($2::text)) where id = $1::uuid")
        .bind(&card2)
        .bind(&elsewhere.work)
        .execute(&admin)
        .await
        .unwrap();
    let before = count(&admin, inbox_agent, &[&e.agent]).await;
    assert!(
        answer_with_option(&admin, &mut conn, &card2, &e.human, OPTION_CLOSE)
            .await
            .unwrap()
    );
    assert!(!e.work(&elsewhere.work).await.1);
    assert!(!e.work(&t.work).await.1);
    assert_eq!(count(&admin, inbox_agent, &[&e.agent]).await, before);
    // 제 작업을 가리키는 카드의 [목적 닫기] 는 닫는다.
    sqlx::query(
        "update message set meta = jsonb_set(meta #- '{ask,answeredWith}', '{loopStall,workId}', to_jsonb($2::text)) \
          where id = $1::uuid",
    )
    .bind(&card2)
    .bind(&t.work)
    .execute(&admin)
    .await
    .unwrap();
    assert!(
        answer_with_option(&admin, &mut conn, &card2, &e.human, OPTION_CLOSE)
            .await
            .unwrap()
    );
    let w = e.work(&t.work).await;
    assert_eq!((w.0.as_str(), w.1), ("canceled", true));
    assert_eq!(count(&admin, inbox_agent, &[&e.agent]).await, before);
    assert_eq!(
        count(
            &admin,
            "select count(*) from work_event where work_id = $1::uuid and kind = 'state' \
                and actor_account_id = $2::uuid and payload->>'by' = 'stall_card' and payload->>'to' = 'canceled'",
            &[&t.work, &e.human],
        )
        .await,
        1
    );
    // 닫힌 작업은 루프에 다시 들어오지 않는다.
    assert!(
        run(&admin, Some(&st), &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .is_none()
    );

    // ⑪ 멈춤이 꺼져 있으면(권한 없음) 진전이 없어도 회차 상한까지 그대로 다시 부른다 — 카드는 서지 않는다.
    let t = e.turn(true).await;
    e.says(&t, "{}").await;
    let j = e.finish(&t, Switch::On).await;
    for want in [(1, 0), (2, 1), (3, 2), (4, 3)] {
        let n = run_with(&admin, Some(&st), false, &e.agent, &t.lease, &j)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n.round.map(|r| (r.round, r.idle)), Some(want));
        exec(&admin, FIRE, &[&e.agent]).await;
    }
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 0);
    // 읽기만(shadow)이면 「멈췄을 것」만 돌려주고 아무것도 적지 않는다.
    let n = run(&admin, None, &e.agent, &t.lease, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("card"), None));
    assert_eq!(e.work(&t.work).await, ("open".into(), false, 4, 3));
    assert_eq!(count(&admin, CARDS, &[&t.cause]).await, 0);

    // ⑫ 위임받은 작업의 멈춤(FX1b) — 카드 없이 멈추고, 그 위임의 위임자에게 알림 한 줄을 넣는다. 작업 하나에 한 번뿐이다.
    use harkroom_server::core::objective_loop::run_opts;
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
        "insert into wake(account_id, message_id, reason, wire_id, state) values ($1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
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
    const NOTICES: &str = "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid \
         and state <> 'canceled' and reason = 'delegation_update'";
    const NOTED: &str = "select count(*) from work_event where work_id = $1::uuid and kind = $2";
    // 알림이 꺼져 있으면(권한 없음) 예전대로 카드도 알림도 없이 멈춘다.
    let n = run_opts(&admin, Some(&st), true, false, &e.agent, &i.lease_id, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("delegated"), None));
    assert_eq!(count(&admin, NOTICES, &[&other, &deleg_msg]).await, 0);
    // 켜져 있으면 위임자에게 알림 한 줄 — 위임 글을 가리킨다. 카드는 서지 않고, 담당에게는 아무것도 가지 않는다.
    let agent_inbox = count(&admin, inbox_agent, &[&e.agent]).await;
    let n = run(&admin, Some(&st), &e.agent, &i.lease_id, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("delegated"), Some(true)));
    assert_eq!(count(&admin, NOTICES, &[&other, &deleg_msg]).await, 1);
    assert_eq!(
        count(&admin, NOTED, &[&child, EVENT_LEAD_NOTIFIED]).await,
        1
    );
    assert_eq!(count(&admin, CARDS, &[&root]).await, 0);
    assert_eq!(count(&admin, inbox_agent, &[&e.agent]).await, agent_inbox);
    // 위임은 닫지 않는다 — 의무도 작업도 열린 채다.
    assert_eq!(
        count(
            &admin,
            "select count(*) from team_delegation_item where delegation_id = $1::uuid and outcome is null",
            &[&deleg],
        )
        .await,
        1
    );
    assert!(!e.work(&child).await.1);
    // 같은 작업이 또 멈춰도 다시 알리지 않는다 — 위임자가 알림을 읽은 뒤에도.
    exec(
        &admin,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered')",
        &[&other, &deleg_msg],
    )
    .await;
    let n = run(&admin, Some(&st), &e.agent, &i.lease_id, &j)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((n.step, n.posted), (Step::Stall("delegated"), Some(false)));
    assert_eq!(count(&admin, NOTICES, &[&other, &deleg_msg]).await, 1);
    assert_eq!(
        count(&admin, NOTED, &[&child, EVENT_LEAD_NOTIFIED]).await,
        1
    );
}
