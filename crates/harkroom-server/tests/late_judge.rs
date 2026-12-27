//! 늦은 판정(`core::turn_end_judge::late_sweep`, FX2b)을 실제 Postgres 로 본다 — 판정을 놓친 턴 끝·끝내기 없이 만료된 임대·
//! 판정 뒤에 뒤늦게 맞춰져 닫힌 아래 작업을 줍고, 판정한 뒤에는 다시 줍지 않는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::objective_loop::Switch;
use harkroom_server::core::turn_end_judge::{
    EVENT_TURN_JUDGED, Mode, TURN_JUDGE_PRIVILEGES, judge_late, judge_with, late_candidates,
    late_still,
};
use harkroom_server::core::turn_lease::{Issue, end, issue};
use harkroom_server::core::work_route::route_with;
use serde_json::Value;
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
    agent: String,
    op: String,
    ch: String,
}

struct Turn {
    thread: String,
    lease: String,
    token: String,
    work: String,
}

impl Env {
    /// 사람이 에이전트를 부른 글 + 그 글의 임대. `thread` 가 있으면 그 스레드 안의 글이다(같은 뿌리 작업으로 라우팅된다).
    async fn turn(&self, thread: Option<&str>) -> Turn {
        let cause = match thread {
            None => one(
                &self.admin,
                "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
                &[&self.ch, &self.human],
            )
            .await,
            Some(root) => one(
                &self.admin,
                "insert into message(channel_id, author_id, body, kind, thread_root_id) \
                 values ($1::uuid, $2::uuid, 'again', 'user', $3::uuid) returning id::text",
                &[&self.ch, &self.human, root],
            )
            .await,
        };
        sqlx::query("insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')")
            .bind(&self.agent)
            .bind(&cause)
            .execute(&self.admin)
            .await
            .unwrap();
        let made = route_with(&self.w, &cause, std::slice::from_ref(&self.agent))
            .await
            .unwrap();
        assert_eq!(made.len(), 1);
        let Issue::Ok(i) = issue(&self.w, &self.agent, &self.op, &cause, None)
            .await
            .unwrap()
        else {
            panic!("lease not issued");
        };
        Turn {
            thread: thread.map_or(cause, str::to_owned),
            lease: i.lease_id,
            token: i.token,
            work: made[0].0.clone(),
        }
    }

    async fn end(&self, t: &Turn) {
        assert!(end(&self.w, &t.lease, &t.token, &self.agent).await.unwrap());
    }

    /// 늦은 판정감 가운데 이 임대의 까닭(없으면 `None`). 다른 시험이 남긴 줄이 섞여도 되게 넉넉히 읽는다.
    async fn case(&self, t: &Turn, ended_sec: i32, expired_sec: i32) -> Option<String> {
        late_candidates(&self.w, ended_sec, expired_sec, 10_000)
            .await
            .unwrap()
            .into_iter()
            .find(|(lease, agent, _)| lease == &t.lease && agent == &self.agent)
            .map(|(_, _, case)| case)
    }

    async fn events(&self, work: &str) -> Vec<Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "select payload::text from work_event where work_id = $1::uuid and kind = $2 order by id",
        )
        .bind(work)
        .bind(EVENT_TURN_JUDGED)
        .fetch_all(&self.admin)
        .await
        .unwrap();
        rows.iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect()
    }
}

#[tokio::test]
async fn late_judge_picks_up_missed_turn_ends_once() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    // 늦은 판정이 읽는 것은 판정 권한 안이다 — 쓰기 역할로 그대로 돈다.
    let missing = harkroom_server::write::missing_in(
        &w,
        TURN_JUDGE_PRIVILEGES,
        harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES,
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["lj_rs_human"],
    )
    .await;
    let agent = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["lj_rs_agent"],
    )
    .await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "lj-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["lj-rs", &human],
    )
    .await;
    let e = Env {
        admin: admin.clone(),
        w,
        human,
        agent,
        op,
        ch,
    };
    let late = |t: &Turn, case: &'static str| {
        let (lease, agent, pool) = (t.lease.clone(), e.agent.clone(), e.w.clone());
        async move {
            judge_late(&pool, &lease, &agent, Mode::Shadow, Switch::Off, Some(case))
                .await
                .unwrap()
        }
    };

    // ① 끝났는데 판정이 없는 임대 — 기다림(초)을 넘겨야 줍고, 판정한 뒤에는 다시 줍지 않는다.
    let t = e.turn(None).await;
    assert_eq!(e.case(&t, 0, 0).await, None, "live lease");
    e.end(&t).await;
    assert_eq!(e.case(&t, 3600, 0).await, None, "inside the grace");
    assert_eq!(e.case(&t, 0, 0).await.as_deref(), Some("unjudged"));
    assert!(late_still(&e.w, &t.lease, &e.agent).await.unwrap());
    let j = late(&t, "unjudged").await.expect("judged");
    assert_eq!(
        j.target.as_ref().map(|x| x.work_id.as_str()),
        Some(t.work.as_str())
    );
    let ev = e.events(&t.work).await;
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(
        (&ev[0]["leaseId"], &ev[0]["late"]),
        (&Value::from(t.lease.as_str()), &Value::from("unjudged"))
    );
    assert_eq!(e.case(&t, 0, 0).await, None, "judged once");
    assert!(!late_still(&e.w, &t.lease, &e.agent).await.unwrap());

    // ② 보통의 판정이 적힌 임대는 줍지 않는다(사건에 `late` 도 없다).
    let t = e.turn(None).await;
    e.end(&t).await;
    judge_with(&e.w, &t.lease, &e.agent, Mode::Shadow)
        .await
        .unwrap()
        .expect("judged");
    assert_eq!(e.case(&t, 0, 0).await, None);
    assert!(e.events(&t.work).await[0].get("late").is_none());
    let judged = t;

    // ③ 끝내기 없이 만료된 임대 — 보통의 판정은 읽지 못하고(끝나지 않았다), 늦은 판정은 만료 뒤 기다림을 넘기면 줍는다.
    let t = e.turn(None).await;
    // 작업이 선 뒤에 만료된 임대여야 한다 — 작업을 그보다 앞으로 옮긴다.
    sqlx::query("update work set created_at = now() - interval '1 minute' where id = $1::uuid")
        .bind(&t.work)
        .execute(&e.admin)
        .await
        .unwrap();
    sqlx::query(
        "update secret_turn_lease set expires_at = now() - interval '10 seconds' where id = $1::uuid",
    )
    .bind(&t.lease)
    .execute(&e.admin)
    .await
    .unwrap();
    assert!(
        judge_with(&e.w, &t.lease, &e.agent, Mode::Shadow)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(e.case(&t, 0, 3600).await, None, "inside the grace");
    assert_eq!(e.case(&t, 0, 0).await.as_deref(), Some("expired"));
    let j = late(&t, "expired").await.expect("judged");
    assert!(!j.overlap);
    assert_eq!(e.events(&t.work).await[0]["late"], "expired");
    assert_eq!(e.case(&t, 0, 0).await, None, "judged once");

    // ④ 마지막 임대만 본다 — 앞 임대가 판정을 놓쳤어도 뒤 임대가 있으면 앞 것은 줍지 않는다.
    let first = e.turn(None).await;
    e.end(&first).await;
    assert_eq!(e.case(&first, 0, 0).await.as_deref(), Some("unjudged"));
    let second = e.turn(Some(&first.thread)).await;
    assert_eq!(second.work, first.work, "same root work");
    assert_eq!(e.case(&first, 0, 0).await, None, "a later lease is live");
    e.end(&second).await;
    assert_eq!(e.case(&first, 0, 0).await, None, "not the last lease");
    assert_eq!(e.case(&second, 0, 0).await.as_deref(), Some("unjudged"));

    // ⑤ 열린 작업이 없으면 줍지 않는다. 임대가 그 작업보다 먼저 끝났어도 줍지 않는다(그 작업의 턴이 아니다).
    sqlx::query("update work set created_at = now() + interval '1 hour' where id = $1::uuid")
        .bind(&second.work)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(
        e.case(&second, 0, 0).await,
        None,
        "lease ended before the work began"
    );
    sqlx::query("update work set created_at = now() - interval '1 hour', state = 'done', closed_at = now() where id = $1::uuid")
        .bind(&second.work)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(e.case(&second, 0, 0).await, None, "no open work");

    // ⑥ 판정 뒤에 아래 작업이 뒤늦게 맞춰져 닫혔다 — 한 번 더 줍고, 다시 판정하면 그친다. 보통의 닫힘 사건으로는 줍지 않는다.
    let child = one(
        &e.admin,
        "insert into work(channel_id, thread_root_id, parent_id, root_id, assignee_account_id, state, closed_at) \
         select channel_id, thread_root_id, id, id, null, 'done', now() from work where id = $1::uuid returning id::text",
        &[&judged.work],
    )
    .await;
    let closed = |payload: &'static str| {
        let (admin, child) = (e.admin.clone(), child.clone());
        async move {
            sqlx::query("insert into work_event(work_id, kind, payload) values ($1::uuid, 'delegation.closed', $2::jsonb)")
                .bind(&child)
                .bind(payload)
                .execute(&admin)
                .await
                .unwrap();
        }
    };
    closed(r#"{"outcome":"report"}"#).await;
    assert_eq!(e.case(&judged, 0, 0).await, None, "closed by the hook");
    closed(r#"{"outcome":"report","resync":true}"#).await;
    assert_eq!(e.case(&judged, 0, 0).await.as_deref(), Some("resync"));
    assert!(late_still(&e.w, &judged.lease, &e.agent).await.unwrap());
    late(&judged, "resync").await.expect("judged");
    let ev = e.events(&judged.work).await;
    assert_eq!(ev.len(), 2, "{ev:?}");
    assert_eq!(ev[1]["late"], "resync");
    assert_eq!(e.case(&judged, 0, 0).await, None, "judged again once");
    assert!(!late_still(&e.w, &judged.lease, &e.agent).await.unwrap());

    // 남의 임대는 읽지 않는다.
    assert!(!late_still(&e.w, &judged.lease, &e.human).await.unwrap());
}
