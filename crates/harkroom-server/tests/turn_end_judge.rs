//! 턴 끝 판정 그림자(`core::turn_end_judge`, I2c-a)를 실제 Postgres 로 본다 — 끝난 임대 → 사실 → 판정 → 작업 사건 한 줄.
//! 작업 행은 그대로다(닫지 않는다). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::turn_end_judge::{
    EVENT_TURN_JUDGED, Judged, Mode, TURN_JUDGE_PRIVILEGES, Verdict, judge_with, open_roots,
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
    mode: Mode,
}

/// 한 턴: 사람이 에이전트를 부른 글(스레드 뿌리) + 그 글의 임대. 라우팅 그림자도 돌려 뿌리 작업을 세운다.
struct Turn {
    cause: String,
    lease: String,
    token: String,
    work: String,
}

impl Env {
    async fn turn(&self) -> Turn {
        let cause = one(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
            &[&self.ch, &self.human],
        )
        .await;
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
            cause,
            lease: i.lease_id,
            token: i.token,
            work: made[0].0.clone(),
        }
    }

    /// 에이전트가 그 스레드에 쓴 글(`kind`, `meta`).
    async fn says(&self, t: &Turn, kind: &str, meta: &str) -> String {
        one(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', $3, $4::jsonb, $5::uuid) returning id::text",
            &[&self.ch, &self.agent, kind, meta, &t.cause],
        )
        .await
    }

    async fn finish(&self, t: &Turn) -> Judged {
        assert!(end(&self.w, &t.lease, &t.token, &self.agent).await.unwrap());
        judge_with(&self.w, &t.lease, &self.agent, self.mode)
            .await
            .unwrap()
            .expect("judged")
    }

    /// 그 작업의 판정 사건 payload 들.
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

    /// 작업 행은 그대로다 — 상태 `open`, 닫힘 없음.
    async fn untouched(&self, work: &str) {
        let (state, closed): (String, bool) =
            sqlx::query_as("select state, closed_at is not null from work where id = $1::uuid")
                .bind(work)
                .fetch_one(&self.admin)
                .await
                .unwrap();
        assert_eq!((state.as_str(), closed), ("open", false));
    }
}

#[tokio::test]
async fn ended_lease_is_judged_and_recorded_without_closing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(
        &admin,
        TURN_JUDGE_PRIVILEGES,
        harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES,
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tej_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["tej_rs_agent"]).await;
    let other = one(&admin, AGENT, &["tej_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tej-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tej-rs", &human],
    )
    .await;
    let e = Env {
        admin: admin.clone(),
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::Shadow,
    };
    let (roots_before, _, _) = open_roots(&e.w).await.unwrap();

    // ① 아직 안 끝난 임대·남의 임대는 판정하지 않는다.
    let t = e.turn().await;
    assert!(
        judge_with(&e.w, &t.lease, &e.agent, Mode::Shadow)
            .await
            .unwrap()
            .is_none()
    );
    // 보통의 답 하나로 끝난 턴 — 매듭은 없지만(silent) 글을 냈으니 뿌리 작업을 닫았을 것(answered).
    e.says(&t, "user", "{}").await;
    let j = e.finish(&t).await;
    assert!(
        judge_with(&e.w, &t.lease, &other, Mode::Shadow)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(j.verdict, Verdict::Silent);
    assert!(j.facts.posted_any && !j.facts.posted_report);
    let target = j.target.clone().unwrap();
    assert_eq!(
        (target.work_id.as_str(), target.root, target.via.as_str()),
        (t.work.as_str(), true, "routed")
    );
    assert_eq!(j.close.map(|c| (c.by, c.state)), Some(("answered", "done")));
    // 위 두 번의 `None` 은 사건을 남기지 않았다 — 한 줄뿐이다.
    let ev = e.events(&t.work).await;
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0]["leaseId"], t.lease.as_str());
    assert_eq!(ev[0]["causeMessageId"], t.cause.as_str());
    assert_eq!(ev[0]["verdict"], "silent");
    assert_eq!(ev[0]["wouldClose"], "done");
    assert_eq!(ev[0]["closeBy"], "answered");
    assert_eq!(ev[0]["facts"]["posted"], true);
    e.untouched(&t.work).await;
    // LP0 — 루프였다면 다시 불렀을 턴이고(보통 글뿐, 기다릴 근거 없음), 지금은 이 글로 닫힐 턴이다. 읽기만 한다.
    {
        use harkroom_server::core::loop_shadow::{
            KIND_ANSWERED_CLOSE, KIND_LOOP_SHADOW, LOOP_SHADOW_PRIVILEGES, holds, observe,
        };
        let missing = harkroom_server::write::missing_in(&e.w, LOOP_SHADOW_PRIVILEGES, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        let evs = observe(&e.w, &e.agent, &t.lease, &j).await.unwrap();
        assert_eq!(evs.len(), 2, "{evs:?}");
        assert_eq!((evs[0].kind, evs[0].value), (KIND_LOOP_SHADOW, Some(1)));
        assert_eq!(evs[0].detail.as_ref().unwrap()["branch"], "recall.answered");
        assert_eq!((evs[1].kind, evs[1].value), (KIND_ANSWERED_CLOSE, Some(0)));
        assert_eq!(evs[1].detail.as_ref().unwrap()["branch"], "shadow");
        assert_eq!(evs[0].ref_id.as_deref(), Some(t.lease.as_str()));
        // 남의 작업은 읽지 않는다.
        assert!(holds(&e.w, &t.work, &other).await.unwrap().is_none());
        // 열린 PR 감시가 있으면 기다린다.
        let watch = one(
            &e.admin,
            "insert into pr_watch(repo, number, head, until, expires_at) \
             values ('o/r', 1, repeat('a', 40), 'checks', now() + interval '1 hour') returning id::text",
            &[],
        )
        .await;
        sqlx::query(
            "insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        )
        .bind(&watch)
        .bind(&e.agent)
        .bind(&e.ch)
        .bind(&t.cause)
        .execute(&e.admin)
        .await
        .unwrap();
        let evs = observe(&e.w, &e.agent, &t.lease, &j).await.unwrap();
        assert_eq!(evs[0].value, Some(0));
        assert_eq!(evs[0].detail.as_ref().unwrap()["branch"], "wait.pr_watch");
        sqlx::query("delete from pr_watch where id = $1::uuid")
            .bind(&watch)
            .execute(&e.admin)
            .await
            .unwrap();
        // 아래에 안 끝난 작업이 있으면 기다린다.
        let child = harkroom_server::core::work::create(
            &e.w,
            &harkroom_server::core::work::NewWork {
                channel_id: &e.ch,
                thread_root_id: &t.cause,
                parent_id: Some(&t.work),
                assignee_account_id: Some(&other),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap()
        .expect("child work");
        let evs = observe(&e.w, &e.agent, &t.lease, &j).await.unwrap();
        assert_eq!(evs[0].detail.as_ref().unwrap()["branch"], "wait.open_child");
        sqlx::query("delete from work where id = $1::uuid")
            .bind(&child)
            .execute(&e.admin)
            .await
            .unwrap();
        e.untouched(&t.work).await;
    }

    // ② 글도 없이 끝났다 — silent, 닫지 않는다. 진행 줄(`progress`)은 글로 세지 않는다.
    let t = e.turn().await;
    e.says(&t, "progress", "{}").await;
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::Silent);
    assert!(!j.facts.posted_any);
    assert_eq!(j.close, None);
    assert!(e.events(&t.work).await[0]["wouldClose"].is_null());

    // ③ 보고 → settled, done.
    let t = e.turn().await;
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::Settled);
    assert_eq!(j.close.map(|c| (c.by, c.state)), Some(("report", "done")));

    // ④ 실패 → settled, failed.
    let t = e.turn().await;
    e.says(
        &t,
        "user",
        r#"{"kind":"failure","failure":{"retryable":true}}"#,
    )
    .await;
    let j = e.finish(&t).await;
    assert_eq!(j.close.map(|c| (c.by, c.state)), Some(("fail", "failed")));

    // ⑤ 열린 카드 → 사람을 기다린다, 닫지 않는다. 답이 달리면 더는 열린 카드가 아니다.
    let t = e.turn().await;
    let card = e
        .says(&t, "user", r#"{"kind":"ask","ask":{"options":[]}}"#)
        .await;
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::WaitingOnHuman);
    assert_eq!(j.close, None);
    e.untouched(&t.work).await;
    sqlx::query("update message set meta = jsonb_set(meta, '{ask,answeredWith}', '\"a\"') where id = $1::uuid")
        .bind(&card)
        .execute(&e.admin)
        .await
        .unwrap();
    let again = judge_with(&e.w, &t.lease, &e.agent, Mode::Shadow)
        .await
        .unwrap()
        .unwrap();
    assert!(!again.facts.open_ask);

    // ⑥ 걸어 둔 예약 → 예약을 기다린다.
    let t = e.turn().await;
    let wake = e.says(&t, "wake", "{}").await;
    sqlx::query(
        "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '10 minutes')",
    )
    .bind(&e.agent)
    .bind(&e.ch)
    .bind(&wake)
    .execute(&e.admin)
    .await
    .unwrap();
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::WaitingOnWake);
    assert!(!j.facts.posted_any, "예약 줄은 글이 아니다");
    assert_eq!(j.close, None);

    // ⑥′ 실패 글 없이 한도 대기 줄만 선 턴(「대기 줄만」) — 실패로 끝난 턴으로 읽는다. 그 턴 끝은 보고 「받음」을 칠 자리가 아니다.
    let t = e.turn().await;
    let line = e
        .says(
            &t,
            "wake",
            r#"{"kind":"wake","wake":{"wakeAt":"2099-01-01T00:00:00.000Z","quotaWait":"quota"}}"#,
        )
        .await;
    sqlx::query(
        "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '10 minutes')",
    )
    .bind(&e.agent)
    .bind(&e.ch)
    .bind(&line)
    .execute(&e.admin)
    .await
    .unwrap();
    let j = e.finish(&t).await;
    assert!(
        j.facts.posted_fail,
        "한도 대기 줄만 선 턴도 실패로 끝난 턴이다"
    );
    assert!(!j.facts.posted_any && !j.facts.posted_report);
    assert!(!harkroom_server::core::report_ack::eligible(&j, None));
    e.untouched(&t.work).await;

    // ⑦ 라우팅 사건이 없는 원인 글 — 그 스레드의 열린 작업으로 떨어진다(thread). 작업이 하나도 없으면 사건을 남기지 않는다.
    let t = e.turn().await;
    sqlx::query("delete from work_event where work_id = $1::uuid and kind = 'message.routed'")
        .bind(&t.work)
        .execute(&e.admin)
        .await
        .unwrap();
    sqlx::query("update work set source_message_id = null where id = $1::uuid")
        .bind(&t.work)
        .execute(&e.admin)
        .await
        .unwrap();
    let j = e.finish(&t).await;
    assert_eq!(j.target.as_ref().map(|x| x.via.as_str()), Some("thread"));
    sqlx::query("delete from work where id = $1::uuid")
        .bind(&t.work)
        .execute(&e.admin)
        .await
        .unwrap();
    let none = judge_with(&e.w, &t.lease, &e.agent, Mode::Shadow)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((none.target, none.close), (None, None));

    // ⑧ 취소(감사 줄) → settled, canceled. 맨 끝에 둔다 — 감사 줄은 에이전트·채널까지만 가른다.
    let t = e.turn().await;
    sqlx::query(
        "insert into audit_log(action, actor_id, actor_handle, target, detail) \
         values ('agent.turn.canceled', $1::uuid, 'tej_rs_human', $2, jsonb_build_object('channelId', $3::text))",
    )
    .bind(&e.human)
    .bind(&e.agent)
    .bind(&e.ch)
    .execute(&e.admin)
    .await
    .unwrap();
    let j = e.finish(&t).await;
    assert!(j.facts.turn_canceled);
    assert_eq!(
        j.close.map(|c| (c.by, c.state)),
        Some(("canceled", "canceled"))
    );
    e.untouched(&t.work).await;

    // 옛 뿌리 세기 — 이 시험이 세운 뿌리(8개 남음)는 하나도 닫히지 않았고, 수는 서로 어긋나지 않는다.
    let (all, old, idle) = open_roots(&e.w).await.unwrap();
    assert!(all >= roots_before + 8, "{all} {roots_before}");
    assert!(old <= all && idle <= all);
    let mine: i64 = sqlx::query_scalar(
        "select count(*) from work where channel_id = $1::uuid and closed_at is null and state = 'open'",
    )
    .bind(&e.ch)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(mine, 8);
}

impl Env {
    /// 그 글의 인박스 행을 읽음으로 — 러너가 턴을 끝내며 하는 일이다.
    async fn read(&self, account: &str, message: &str) {
        sqlx::query("update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered')")
            .bind(account)
            .bind(message)
            .execute(&self.admin)
            .await
            .unwrap();
    }

    /// 스레드 안의 글 하나(`author` 가 쓴 것) + `to` 의 인박스 행.
    async fn reply(&self, thread: &str, author: &str, meta: &str, to: &str) -> String {
        let id = one(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', $3::jsonb, $4::uuid) returning id::text",
            &[&self.ch, author, meta, thread],
        )
        .await;
        sqlx::query("insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')")
            .bind(to)
            .bind(&id)
            .execute(&self.admin)
            .await
            .unwrap();
        id
    }

    async fn lease(&self, agent: &str, cause: &str) -> (String, String) {
        let Issue::Ok(i) = issue(&self.w, agent, &self.op, cause, None).await.unwrap() else {
            panic!("lease not issued");
        };
        (i.lease_id, i.token)
    }

    /// 작업 행의 (상태, 닫혔는가).
    async fn state(&self, work: &str) -> (String, bool) {
        sqlx::query_as("select state, closed_at is not null from work where id = $1::uuid")
            .bind(work)
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }

    async fn rejudge(&self, t: &Turn) -> Judged {
        judge_with(&self.w, &t.lease, &self.agent, self.mode)
            .await
            .unwrap()
            .expect("judged")
    }
}

fn st(s: (String, bool)) -> (String, bool) {
    s
}

/// 켬(`Mode::On`) — 판정대로 **뿌리 작업만** 닫는다. 하위(위임) 작업은 닫지 않고, 뿌리도 열린 하위·도는 턴·안 읽힌 글이 있으면
/// 닫지 않는다. 옛 뿌리 훑기는 움직임 없는 오래된 뿌리를 적기만 하고 열어 둔다.
#[tokio::test]
async fn on_mode_closes_only_settled_roots() {
    use harkroom_server::core::turn_end_judge::{
        EVENT_ROOT_KEPT, Skip, TURN_CLOSE_PRIVILEGES, sweep,
    };
    use harkroom_server::core::work_route::route_with_mode;
    use harkroom_server::core::work_shadow::{delegation_closed_with, delegation_created_with};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(&w, TURN_CLOSE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tejon_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["tejon_rs_agent"]).await;
    let other = one(&admin, AGENT, &["tejon_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tejon-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tejon-rs", &human],
    )
    .await;
    let e = Env {
        admin: admin.clone(),
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::On,
    };
    let done = |b: bool| (String::from("done"), b);
    let open = || (String::from("open"), false);

    // ① 보통의 답으로 끝난 턴. 원인 글이 아직 안 읽혔으면(턴이 다시 뜬다) 닫지 않는다 → 읽힌 뒤에는 닫는다.
    let t = e.turn().await;
    e.says(&t, "user", "{}").await;
    let j = e.finish(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::PendingMessage)));
    assert_eq!(st(e.state(&t.work).await), open());
    e.read(&e.agent, &t.cause).await;
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip, j.overlap), (true, None, false));
    assert_eq!(st(e.state(&t.work).await), done(true));
    let ev = e.events(&t.work).await;
    assert_eq!(ev[0]["closeSkipped"], "pending_message");
    assert_eq!(
        (&ev[1]["closed"], &ev[1]["closeBy"]),
        (&Value::Bool(true), &Value::from("answered"))
    );
    let by: String = sqlx::query_scalar(
        "select payload->>'by' from work_event where work_id = $1::uuid and kind = 'state' order by id desc limit 1",
    )
    .bind(&t.work)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(by, "answered");
    // 이미 닫힌 뿌리는 다시 닫지 않는다(상태도 그대로).
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::Closed)));
    assert_eq!(st(e.state(&t.work).await), done(true));

    // ② 실패 → failed. 글도 없이 끝난 턴·열린 카드는 닫지 않는다.
    let t = e.turn().await;
    e.says(
        &t,
        "user",
        r#"{"kind":"failure","failure":{"retryable":true}}"#,
    )
    .await;
    e.read(&e.agent, &t.cause).await;
    assert!(e.finish(&t).await.closed);
    assert_eq!(st(e.state(&t.work).await), (String::from("failed"), true));
    let t = e.turn().await;
    e.read(&e.agent, &t.cause).await;
    let j = e.finish(&t).await;
    assert_eq!((j.close, j.closed, j.skip), (None, false, None));
    assert_eq!(st(e.state(&t.work).await), open());
    let t = e.turn().await;
    e.says(&t, "user", r#"{"kind":"ask","ask":{"options":[]}}"#)
        .await;
    e.read(&e.agent, &t.cause).await;
    let j = e.finish(&t).await;
    assert_eq!((j.verdict, j.closed), (Verdict::WaitingOnHuman, false));
    assert_eq!(st(e.state(&t.work).await), open());

    // ②′ N9c — 보고를 냈지만 그 에이전트가 관리자인 이 스레드 계획에 안 끝난 단계가 남았다 → 보고는 받되 뿌리는 닫지 않는다
    // (`open_under`). 단계가 끝나면 같은 보고로 닫힌다. 실패는 열린 것이 있어도 그대로 닫힌다(위 ②).
    let t = e.turn().await;
    let plan = |state: &str| {
        format!(
            r#"{{"goal":"g","managerId":"{}","groups":[],"steps":[{{"id":"s1","title":"a","state":"{state}"}}]}}"#,
            e.agent
        )
    };
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&t.cause)
    .bind(&e.ch)
    .bind(plan("active"))
    .execute(&e.admin)
    .await
    .unwrap();
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    e.read(&e.agent, &t.cause).await;
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::Settled);
    assert_eq!((j.closed, j.skip), (false, Some(Skip::OpenUnder)));
    assert_eq!(st(e.state(&t.work).await), open());
    assert_eq!(e.events(&t.work).await[0]["closeSkipped"], "open_under");
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&t.cause)
        .bind(plan("done"))
        .execute(&e.admin)
        .await
        .unwrap();
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (true, None));
    assert_eq!(st(e.state(&t.work).await), done(true));

    // ③ 위임 — 하위 작업은 이 판정이 닫지 않는다. 뿌리는 열린 하위 위임·안 끝난 하위 작업이 있는 동안 닫히지 않는다.
    let t = e.turn().await;
    let deleg_msg = e
        .reply(&t.cause, &e.agent, r#"{"kind":"delegation"}"#, &other)
        .await;
    let team = one(
        &e.admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["tejon rs", &e.human],
    )
    .await;
    let deleg = one(
        &e.admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &e.agent, &e.ch, &t.cause],
    )
    .await;
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&deleg)
        .bind(&other)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(delegation_created_with(&e.w, &deleg).await.unwrap(), 1);
    let child = one(
        &e.admin,
        "select id::text from work where delegation_id = $1::uuid",
        &[&deleg],
    )
    .await;
    // 위임자의 턴이 글을 내고 끝났다 — 열린 하위 위임을 기다린다(닫지 않는다).
    e.read(&e.agent, &t.cause).await;
    let j = e.finish(&t).await;
    assert_eq!(
        (j.verdict, j.close, j.closed),
        (Verdict::WaitingOnChild, None, false)
    );
    assert_eq!(st(e.state(&t.work).await), open());
    // 담당의 턴이 보고로 끝났다 — 그 턴의 작업은 하위 작업이다: 닫을 것도 아니고 닫지도 않는다.
    let (lease_o, token_o) = e.lease(&other, &deleg_msg).await;
    one(
        &e.admin,
        "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"report\"}'::jsonb, $3::uuid) returning id::text",
        &[&e.ch, &other, &t.cause],
    )
    .await;
    e.read(&other, &deleg_msg).await;
    assert!(end(&e.w, &lease_o, &token_o, &other).await.unwrap());
    let jo = judge_with(&e.w, &lease_o, &other, Mode::On)
        .await
        .unwrap()
        .unwrap();
    let target = jo.target.clone().unwrap();
    assert_eq!(
        (target.work_id.as_str(), target.root, target.via.as_str()),
        (child.as_str(), false, "source")
    );
    assert_eq!(
        (jo.verdict, jo.close, jo.closed, jo.skip),
        (Verdict::Settled, None, false, None)
    );
    assert_eq!(st(e.state(&child).await), (String::from("running"), false));
    assert_eq!(st(e.state(&t.work).await), open());
    // 위임 의무는 닫혔는데 하위 작업 행이 아직 열려 있다 — 뿌리는 닫을 판정이어도 닫지 않는다.
    sqlx::query("update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid")
        .bind(&deleg)
        .execute(&e.admin)
        .await
        .unwrap();
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::OpenChild)));
    assert_eq!(st(e.state(&t.work).await), open());
    // 하위 작업이 (위임 쪽 길로) 닫힌 뒤에야 뿌리가 닫힌다.
    assert_eq!(
        delegation_closed_with(&e.w, &deleg, None, "reported", None)
            .await
            .unwrap(),
        1
    );
    assert_eq!(st(e.state(&child).await), done(true));
    assert!(e.rejudge(&t).await.closed);
    assert_eq!(st(e.state(&t.work).await), done(true));

    // ④ 같은 작업으로 온 뒤 글이 안 읽혔거나, 그 글의 턴이 돌고 있으면 닫지 않는다. 뒤 턴이 끝나면 그 판정이 닫는다.
    let t = e.turn().await;
    e.says(&t, "user", "{}").await;
    e.read(&e.agent, &t.cause).await;
    let next = e.reply(&t.cause, &e.human, "{}", &e.agent).await;
    let routed = route_with_mode(&e.w, &next, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    assert_eq!(routed[0].0, t.work, "뒤 글은 열린 뿌리로 간다");
    let j = e.finish(&t).await;
    assert_eq!(
        (j.closed, j.skip, j.overlap),
        (false, Some(Skip::PendingMessage), false)
    );
    // 임대는 안 읽힌 글에만 선다 — 러너는 턴을 띄운 뒤에 읽음으로 바꾼다.
    let (lease2, token2) = e.lease(&e.agent, &next).await;
    e.read(&e.agent, &next).await;
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::LiveTurn)));
    assert_eq!(st(e.state(&t.work).await), open());
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    assert!(end(&e.w, &lease2, &token2, &e.agent).await.unwrap());
    let j2 = judge_with(&e.w, &lease2, &e.agent, Mode::On)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        j2.target.as_ref().map(|x| x.work_id.as_str()),
        Some(t.work.as_str())
    );
    assert!(j2.closed);
    assert_eq!(st(e.state(&t.work).await), done(true));
    // 닫힌 뒤에 온 글은 새 뿌리로 간다.
    let later = e.reply(&t.cause, &e.human, "{}", &e.agent).await;
    let routed = route_with_mode(&e.w, &later, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    assert_ne!(routed[0].0, t.work);
    e.read(&e.agent, &later).await;

    // ⑤ 겹친 턴 — 같은 스레드에서 두 임대의 창이 겹치면 판정에 적는다.
    let t = e.turn().await;
    let next = e.reply(&t.cause, &e.human, "{}", &e.agent).await;
    route_with_mode(&e.w, &next, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    e.read(&e.agent, &t.cause).await;
    let (lease2, token2) = e.lease(&e.agent, &next).await;
    e.read(&e.agent, &next).await;
    e.says(&t, "user", "{}").await;
    let j = e.finish(&t).await;
    assert_eq!(
        (j.overlap, j.closed, j.skip),
        (true, false, Some(Skip::LiveTurn))
    );
    assert!(end(&e.w, &lease2, &token2, &e.agent).await.unwrap());
    let j2 = judge_with(&e.w, &lease2, &e.agent, Mode::On)
        .await
        .unwrap()
        .unwrap();
    assert!(j2.overlap && j2.closed);

    // ⑥ 취소 — 스레드가 적힌 감사 줄은 그 스레드의 턴만 취소로 읽는다.
    let (ta, tb) = (e.turn().await, e.turn().await);
    sqlx::query(
        "insert into audit_log(action, actor_id, actor_handle, target, detail) \
         values ('agent.turn.canceled', $1::uuid, 'tejon_rs_human', $2, \
                 jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text))",
    )
    .bind(&e.human)
    .bind(&e.agent)
    .bind(&e.ch)
    .bind(&ta.cause)
    .execute(&e.admin)
    .await
    .unwrap();
    e.read(&e.agent, &ta.cause).await;
    e.read(&e.agent, &tb.cause).await;
    let jb = e.finish(&tb).await;
    assert!(!jb.facts.turn_canceled, "다른 스레드의 취소는 읽지 않는다");
    assert_eq!(st(e.state(&tb.work).await), open());
    let ja = e.finish(&ta).await;
    assert!(ja.facts.turn_canceled && ja.closed);
    assert_eq!(
        st(e.state(&ta.work).await),
        (String::from("canceled"), true)
    );

    // ⑦ 옛 뿌리 훑기 — 오래 고쳐지지 않았고 움직임이 없는 뿌리만 적는다. 닫지 않는다.
    let age = std::time::Duration::from_secs(24 * 60 * 60);
    let old = |work: String| {
        let admin = e.admin.clone();
        async move {
            sqlx::query(
                "update work set updated_at = now() - interval '2 days' where id = $1::uuid",
            )
            .bind(&work)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let stale = e.turn().await; // 임대가 끝난 오래된 뿌리 → 적고, 열어 둔다
    let live = e.turn().await; // 임대가 살아 있는 오래된 뿌리 → 그대로
    let asking = e.turn().await; // 열린 카드가 있는 오래된 뿌리 → 그대로
    let parent = e.turn().await; // 안 끝난 하위 작업이 있는 오래된 뿌리 → 그대로
    let touched = e.turn().await; // 오래됐지만 방금 글이 온 뿌리(라우팅 on 이 시각을 고친다) → 그대로
    let unread = e.turn().await; // 부른 글이 아직 안 읽힌 오래된 뿌리(턴이 곧 뜬다) → 하루로는 그대로
    for t in [&stale, &asking, &parent, &touched, &unread] {
        assert!(end(&e.w, &t.lease, &t.token, &e.agent).await.unwrap());
    }
    // 러너는 턴을 끝내며 부른 글을 읽음으로 바꾼다 — `unread` 만 안 읽힌 채 둔다.
    for t in [&stale, &asking, &parent, &touched] {
        e.read(&e.agent, &t.cause).await;
    }
    e.says(&asking, "user", r#"{"kind":"ask","ask":{"options":[]}}"#)
        .await;
    let kid = harkroom_server::core::work::create(
        &e.w,
        &harkroom_server::core::work::NewWork {
            channel_id: &e.ch,
            thread_root_id: &parent.cause,
            parent_id: Some(&parent.work),
            assignee_account_id: Some(&other),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap()
    .expect("child");
    for t in [&stale, &live, &asking, &parent, &touched, &unread] {
        old(t.work.clone()).await;
    }
    old(kid.clone()).await;
    let more = e.reply(&touched.cause, &e.human, "{}", &e.agent).await;
    route_with_mode(&e.w, &more, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    let fresh_before: i64 = sqlx::query_scalar(
        "select count(*) from work where channel_id = $1::uuid and closed_at is null",
    )
    .bind(&e.ch)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 1);
    assert_eq!(st(e.state(&stale.work).await), open());
    for t in [&live, &asking, &parent, &touched, &unread] {
        assert_eq!(st(e.state(&t.work).await), open(), "{}", t.work);
    }
    assert_eq!(st(e.state(&kid).await), open(), "하위 작업은 그대로다");
    let kept: (String, String) = sqlx::query_as(
        "select payload->>'state', payload->>'reason' from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&stale.work)
    .bind(EVENT_ROOT_KEPT)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(kept, (String::from("open"), String::from("stale")));
    let fresh_after: i64 = sqlx::query_scalar(
        "select count(*) from work where channel_id = $1::uuid and closed_at is null",
    )
    .bind(&e.ch)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(fresh_after, fresh_before, "아무것도 닫지 않는다");
    // 되풀이해도 한 번만 적는다. 다시 고쳐졌다가 또 오래되면 새로 적는다.
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 0);
    // 라우팅된 글이 안 읽힌 뿌리 — 닫기의 `pending_message` 와 같은 확인이다. 하루로는 적지 않고, 기다리는 뿌리의 나이(7일)를
    // 넘기면 까닭을 `unread` 로 적는다.
    let aged = |work: String| {
        let admin = e.admin.clone();
        async move {
            sqlx::query(
                "update work set updated_at = now() - interval '8 days' where id = $1::uuid",
            )
            .bind(&work)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let reason = |work: String| {
        let admin = e.admin.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "select payload->>'reason' from work_event where work_id = $1::uuid and kind = $2",
            )
            .bind(&work)
            .bind(EVENT_ROOT_KEPT)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    aged(unread.work.clone()).await;
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 1);
    assert_eq!(st(e.state(&unread.work).await), open());
    assert_eq!(reason(unread.work.clone()).await, "unread");
    // 읽히면 보통 뿌리다 — 하루 나이로 적고 까닭은 `stale`. 남의 안 읽힌 줄(같은 글, 다른 계정)은 막지 않는다.
    let seen = e.turn().await;
    assert!(end(&e.w, &seen.lease, &seen.token, &e.agent).await.unwrap());
    sqlx::query(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention')",
    )
    .bind(&e.human)
    .bind(&seen.cause)
    .execute(&e.admin)
    .await
    .unwrap();
    old(seen.work.clone()).await;
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 0, "아직 안 읽혔다");
    e.read(&e.agent, &seen.cause).await;
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 1);
    assert_eq!(reason(seen.work.clone()).await, "stale");

    // ⑧ 닫힌 뿌리는 다시 열리지 않는다 — 뒤에 온 글도 새 위임도 **새 뿌리**를 세운다. 뒤 턴은 새 뿌리만 닫는다.
    let roots = |thread: String| {
        let admin = e.admin.clone();
        let agent = e.agent.clone();
        async move {
            sqlx::query_as::<_, (String, bool)>(
                "select id::text, closed_at is not null from work \
                  where thread_root_id = $1::uuid and assignee_account_id = $2::uuid \
                    and parent_id is null and delegation_id is null order by created_at, id",
            )
            .bind(&thread)
            .bind(&agent)
            .fetch_all(&admin)
            .await
            .unwrap()
        }
    };
    let t = e.turn().await;
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    e.read(&e.agent, &t.cause).await;
    assert!(e.finish(&t).await.closed);
    assert_eq!(roots(t.cause.clone()).await, vec![(t.work.clone(), true)]);
    // 뒤 글 → 새 뿌리(판정 `new`). 그 글의 턴이 답하고 끝나면 새 뿌리가 닫히고, 옛 뿌리는 닫힌 그대로다(닫힘 사건 한 줄).
    let later = e.reply(&t.cause, &e.human, "{}", &e.agent).await;
    let routed = route_with_mode(&e.w, &later, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    let second = routed[0].0.clone();
    assert_ne!(second, t.work);
    assert_eq!(routed[0].1.as_str(), "new");
    let (lease2, token2) = e.lease(&e.agent, &later).await;
    e.read(&e.agent, &later).await;
    e.says(&t, "user", "{}").await;
    assert!(end(&e.w, &lease2, &token2, &e.agent).await.unwrap());
    let j2 = judge_with(&e.w, &lease2, &e.agent, Mode::On)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        j2.target.as_ref().map(|x| (x.work_id.as_str(), x.root)),
        Some((second.as_str(), true))
    );
    assert!(j2.closed);
    assert_eq!(
        roots(t.cause.clone()).await,
        vec![(t.work.clone(), true), (second.clone(), true)]
    );
    let closes: i64 = sqlx::query_scalar(
        "select count(*) from work_event where work_id = $1::uuid and kind = 'state'",
    )
    .bind(&t.work)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(closes, 1, "옛 뿌리는 한 번만 닫힌다");
    // 새 위임 → 닫힌 뿌리 밑에 서지 않는다. 위임 쪽이 새 뿌리를 세우고 하위 작업을 그 밑에 둔다.
    let deleg_msg = e
        .reply(&t.cause, &e.agent, r#"{"kind":"delegation"}"#, &other)
        .await;
    let deleg = one(
        &e.admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &e.agent, &e.ch, &t.cause],
    )
    .await;
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&deleg)
        .bind(&other)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(delegation_created_with(&e.w, &deleg).await.unwrap(), 1);
    let parent_of_child = one(
        &e.admin,
        "select parent_id::text from work where delegation_id = $1::uuid",
        &[&deleg],
    )
    .await;
    let all = roots(t.cause.clone()).await;
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(all[2], (parent_of_child.clone(), false));
    assert!(all[0].1 && all[1].1, "닫힌 뿌리 둘은 그대로다");
    // 옛 턴을 다시 판정해도 닫힌 뿌리는 그대로이고(`closed`), 뒤에 선 새 뿌리를 대신 닫지 않는다 — 새 뿌리는 그 뿌리로 온 턴이 닫는다.
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::Closed)));
    assert_eq!(st(e.state(&parent_of_child).await), open());
    assert_eq!(
        delegation_closed_with(&e.w, &deleg, None, "reported", None)
            .await
            .unwrap(),
        1
    );

    // ⑨ 작업을 못 찾은 판정(`work=none`) — 닫을 것이 없다. 사건도 작업 행도 만들지 않는다.
    let t = e.turn().await;
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    e.read(&e.agent, &t.cause).await;
    sqlx::query("delete from work where id = $1::uuid")
        .bind(&t.work)
        .execute(&e.admin)
        .await
        .unwrap();
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::Settled);
    assert_eq!(
        (j.target, j.close, j.closed, j.skip),
        (None, None, false, None)
    );
    assert!(roots(t.cause.clone()).await.is_empty());

    // ⑩ 끝내기 없이 만료된 임대 — 판정 자리를 지나지 않는다(판정 없음, 뿌리는 열린 채). 오래되면 훑기가 적는다.
    let t = e.turn().await;
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    e.read(&e.agent, &t.cause).await;
    sqlx::query(
        "update secret_turn_lease set expires_at = now() - interval '1 minute' where id = $1::uuid",
    )
    .bind(&t.lease)
    .execute(&e.admin)
    .await
    .unwrap();
    assert!(
        judge_with(&e.w, &t.lease, &e.agent, Mode::On)
            .await
            .unwrap()
            .is_none()
    );
    assert!(e.events(&t.work).await.is_empty());
    assert_eq!(st(e.state(&t.work).await), open());
    assert_eq!(
        sweep(&e.w, age, 500).await.unwrap(),
        0,
        "아직 하루가 안 됐다"
    );
    old(t.work.clone()).await;
    assert_eq!(sweep(&e.w, age, 500).await.unwrap(), 1);
    assert_eq!(st(e.state(&t.work).await), open());

    // ⑪ 기다리는 뿌리는 하루 만에 적지 않는다(FX2c) — 열린 PR 감시가 붙은 뿌리는 빼고, 마지막 턴이 `waiting` 을 선언한 뿌리는
    //    7일을 넘겨야 적는다(까닭 `waiting`). 감시가 끝나면 보통 뿌리처럼 적는다.
    use harkroom_server::core::turn_end_judge::sweep_with;
    let week = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    let watched = e.turn().await;
    let waiting = e.turn().await;
    let undeclared = e.turn().await; // 선언이 `waiting` 이었다가 뒤 턴이 선언 없이 끝난 뿌리 → 보통 나이로 적는다
    for t in [&watched, &waiting, &undeclared] {
        assert!(end(&e.w, &t.lease, &t.token, &e.agent).await.unwrap());
        e.read(&e.agent, &t.cause).await;
        old(t.work.clone()).await;
    }
    let watch = one(
        &e.admin,
        "insert into pr_watch(repo, number, head, until, expires_at) \
         values ('o/r', 7, repeat('b', 40), 'merged', now() + interval '1 hour') returning id::text",
        &[],
    )
    .await;
    sqlx::query(
        "insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
    )
    .bind(&watch)
    .bind(&e.agent)
    .bind(&e.ch)
    .bind(&watched.cause)
    .execute(&e.admin)
    .await
    .unwrap();
    const JUDGED: &str = "insert into work_event (work_id, kind, payload) \
         values ($1::uuid, 'turn.judged', jsonb_build_object('declared', $2::text))";
    for (work, declared) in [
        (&waiting.work, Some("waiting")),
        (&undeclared.work, Some("waiting")),
        (&undeclared.work, None),
    ] {
        sqlx::query(JUDGED)
            .bind(work)
            .bind(declared)
            .execute(&e.admin)
            .await
            .unwrap();
    }
    // 이틀 된 셋 가운데 적히는 것은 선언이 지워진 뿌리 하나뿐이다.
    assert_eq!(sweep_with(&e.w, age, week, 500, true).await.unwrap(), 1);
    assert_eq!(st(e.state(&undeclared.work).await), open());
    for t in [&watched, &waiting] {
        assert_eq!(st(e.state(&t.work).await), open(), "{}", t.work);
    }
    // `waiting` 뿌리 — 7일을 넘기면 까닭을 적는다. 글·카드는 세우지 않는다(작업 사건만).
    let msgs = "select count(*) from message where thread_root_id = $1::uuid";
    let before: i64 = sqlx::query_scalar(msgs)
        .bind(&waiting.cause)
        .fetch_one(&e.admin)
        .await
        .unwrap();
    sqlx::query(
        "update work set updated_at = now() - interval '8 days' where id = any($1::uuid[])",
    )
    .bind(vec![waiting.work.clone(), watched.work.clone()])
    .execute(&e.admin)
    .await
    .unwrap();
    assert_eq!(sweep_with(&e.w, age, week, 500, true).await.unwrap(), 1);
    assert_eq!(st(e.state(&waiting.work).await), open());
    let kept: (String, String) = sqlx::query_as(
        "select payload->>'state', payload->>'reason' from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&waiting.work)
    .bind(EVENT_ROOT_KEPT)
    .fetch_one(&e.admin)
    .await
    .unwrap();
    assert_eq!(kept, (String::from("open"), String::from("waiting")));
    let after: i64 = sqlx::query_scalar(msgs)
        .bind(&waiting.cause)
        .fetch_one(&e.admin)
        .await
        .unwrap();
    assert_eq!(after, before);
    // 열린 PR 감시가 붙은 뿌리는 여드레가 지나도 그대로 — 감시를 안 보는 문장이면 적힌다(권한이 없을 때의 옛 동작).
    assert_eq!(st(e.state(&watched.work).await), open());
    sqlx::query("update pr_watch set state = 'done', ended_at = now() where id = $1::uuid")
        .bind(&watch)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(sweep_with(&e.w, age, week, 500, true).await.unwrap(), 1);
    assert_eq!(st(e.state(&watched.work).await), open());
}

/// 보고를 낸 턴이 **자기 뿌리**를 닫으려 할 때, 그 뿌리 아래 안 끝난 작업이 있으면 닫히지 않는다. 지키는 자리는 둘이다 —
/// 판정의 앞 확인(`open_under`)과, 잠금 아래의 닫기 전 확인(`open_child`). 뒤쪽은 앞 확인을 지나쳐도(읽기 실패·경합) 남는
/// 마지막 문이라 [`close_root`] 를 직접 불러 본다. 손자 작업(뿌리 칸으로만 이어진 행)도 같이 막는다.
#[tokio::test]
async fn report_does_not_close_own_root_over_open_child() {
    use harkroom_server::core::turn_end_judge::{Close, Skip, TURN_CLOSE_PRIVILEGES, close_root};
    use harkroom_server::core::work::{NewWork, create, set_state};
    use harkroom_server::core::work_shadow::{delegation_closed_with, delegation_created_with};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(&w, TURN_CLOSE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["tejoc_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["tejoc_rs_agent"]).await;
    let other = one(&admin, AGENT, &["tejoc_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tejoc-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tejoc-rs", &human],
    )
    .await;
    let e = Env {
        admin: admin.clone(),
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::On,
    };
    let open = || (String::from("open"), false);
    let report = Close {
        by: "report",
        state: "done",
    };
    let closes = |work: String| {
        let admin = e.admin.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from work_event where work_id = $1::uuid and kind = 'state'",
            )
            .bind(&work)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };

    // 위임자의 턴 — 일을 넘기고(하위 작업이 선다) 같은 턴에 보고까지 낸다.
    let t = e.turn().await;
    let deleg_msg = e
        .reply(&t.cause, &e.agent, r#"{"kind":"delegation"}"#, &other)
        .await;
    let team = one(
        &e.admin,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["tejoc rs", &e.human],
    )
    .await;
    let deleg = one(
        &e.admin,
        "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
        &[&deleg_msg, &team, &e.agent, &e.ch, &t.cause],
    )
    .await;
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&deleg)
        .bind(&other)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(delegation_created_with(&e.w, &deleg).await.unwrap(), 1);
    let child = one(
        &e.admin,
        "select id::text from work where delegation_id = $1::uuid",
        &[&deleg],
    )
    .await;
    let parent = one(
        &e.admin,
        "select parent_id::text from work where id = $1::uuid",
        &[&child],
    )
    .await;
    assert_eq!(parent, t.work, "하위 작업은 이 턴의 뿌리 밑에 선다");
    e.says(&t, "user", r#"{"kind":"report"}"#).await;
    e.read(&e.agent, &t.cause).await;

    // ① 판정 — 보고라 닫을 판정(`report`)이지만 닫지 않는다. 하위 작업도 그대로다.
    let j = e.finish(&t).await;
    assert_eq!(j.verdict, Verdict::Settled);
    assert_eq!(j.close, Some(report));
    assert_eq!(
        j.target.as_ref().map(|x| (x.work_id.as_str(), x.root)),
        Some((t.work.as_str(), true))
    );
    assert_eq!((j.closed, j.skip), (false, Some(Skip::OpenUnder)));
    assert_eq!(st(e.state(&t.work).await), open());
    assert!(!e.state(&child).await.1);
    assert_eq!(e.events(&t.work).await[0]["closeSkipped"], "open_under");

    // ② 닫기 전 확인 — 앞 확인을 지나쳐 닫기에 닿아도 잠금 아래에서 `open_child` 로 막힌다. 상태도 사건도 그대로다.
    let skip = close_root(&e.w, &t.work, &e.agent, &t.cause, &t.lease, report)
        .await
        .unwrap();
    assert_eq!(skip, Some(Skip::OpenChild));
    assert_eq!(st(e.state(&t.work).await), open());
    assert_eq!(closes(t.work.clone()).await, 0);

    // ③ 손자 — 하위 작업 밑에 선 작업은 뿌리 칸으로 이어진다. 하위 작업과 위임 의무가 닫힌 뒤에도 손자가 열려 있으면 뿌리는 안 닫힌다.
    let grand = create(
        &e.w,
        &NewWork {
            channel_id: &e.ch,
            thread_root_id: &t.cause,
            parent_id: Some(&child),
            assignee_account_id: Some(&other),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap()
    .expect("grandchild work");
    let grand_root = one(
        &e.admin,
        "select root_id::text from work where id = $1::uuid",
        &[&grand],
    )
    .await;
    assert_eq!(grand_root, t.work);
    sqlx::query("update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid")
        .bind(&deleg)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(
        delegation_closed_with(&e.w, &deleg, None, "reported", None)
            .await
            .unwrap(),
        1
    );
    assert!(e.state(&child).await.1);
    assert!(!e.state(&grand).await.1, "위임 닫기는 손자를 닫지 않는다");
    let skip = close_root(&e.w, &t.work, &e.agent, &t.cause, &t.lease, report)
        .await
        .unwrap();
    assert_eq!(skip, Some(Skip::OpenChild));
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::OpenUnder)));
    assert_eq!(st(e.state(&t.work).await), open());
    assert_eq!(closes(t.work.clone()).await, 0);

    // ④ 아래가 다 끝나면 같은 보고로 닫힌다 — 닫힘 사건은 한 줄, 까닭은 `report`.
    assert!(set_state(&e.w, &grand, "done", None).await.unwrap());
    let j = e.rejudge(&t).await;
    assert_eq!((j.closed, j.skip), (true, None));
    assert_eq!(st(e.state(&t.work).await), (String::from("done"), true));
    assert_eq!(closes(t.work.clone()).await, 1);
    let by = one(
        &e.admin,
        "select payload->>'by' from work_event where work_id = $1::uuid and kind = 'state'",
        &[&t.work],
    )
    .await;
    assert_eq!(by, "report");
    let skip = close_root(&e.w, &t.work, &e.agent, &t.cause, &t.lease, report)
        .await
        .unwrap();
    assert_eq!(skip, Some(Skip::Closed));
}

/// 도는 턴에 선 다른 사람의 글만 센다 — 시킨 사람·에이전트의 글과 턴 앞뒤의 글은 빼고, 지운 글은 넣는다.
#[tokio::test]
async fn posts_by_other_people_during_a_turn_are_counted_once() {
    use harkroom_server::core::others_spoke::{IDS_MAX, PRIVILEGES, read};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(&w, PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let human = one(&admin, HUMAN, &["tejos_rs_human"]).await;
    let guest = one(&admin, HUMAN, &["tejos_rs_guest"]).await;
    let agent = one(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["tejos_rs_agent"],
    )
    .await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tejos-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tejos-rs", &human],
    )
    .await;
    let e = Env {
        admin: admin.clone(),
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::Shadow,
    };
    let post = async |t: &Turn, who: &str| {
        one(
            &e.admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
            &[&e.ch, who, &t.cause],
        )
        .await
    };
    let asked_by = async |t: &Turn, who: Option<&str>| {
        sqlx::query(
            "update secret_turn_lease set shadow_principal_id = $2::uuid where id = $1::uuid",
        )
        .bind(&t.lease)
        .bind(who)
        .execute(&e.admin)
        .await
        .unwrap();
    };

    // 다른 사람의 글이 없으면 0 이다. 도는 중에는 읽지 않는다.
    let t = e.turn().await;
    asked_by(&t, Some(&e.human)).await;
    post(&t, &e.human).await;
    post(&t, &e.agent).await;
    assert_eq!(read(&e.w, &t.lease, &e.agent).await.unwrap(), None);
    e.finish(&t).await;
    let s = read(&e.w, &t.lease, &e.agent).await.unwrap().unwrap();
    assert_eq!((s.asker.as_str(), s.posts, s.ids.len()), ("asker", 0, 0));
    // 남의 임대로는 읽히지 않는다.
    assert_eq!(read(&e.w, &t.lease, &guest).await.unwrap(), None);

    // 도는 사이의 글은 지운 것까지 세고, 끝난 뒤의 글은 세지 않는다.
    let t = e.turn().await;
    asked_by(&t, Some(&e.human)).await;
    let a = post(&t, &guest).await;
    let b = post(&t, &guest).await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&b)
        .execute(&e.admin)
        .await
        .unwrap();
    e.finish(&t).await;
    post(&t, &guest).await;
    let s = read(&e.w, &t.lease, &e.agent).await.unwrap().unwrap();
    assert_eq!((s.posts, s.authors, s.ids.clone()), (2, 1, vec![a, b]));

    // 같은 원인으로 다시 받은 임대는 앞 임대가 끝난 뒤의 글만 센다 — 사이에 선 글(위의 하나)도 여기 든다.
    let again = one(
        &e.admin,
        "insert into secret_turn_lease select (jsonb_populate_record(l, jsonb_build_object( \
             'id', gen_random_uuid(), 'created_at', clock_timestamp(), 'ended_at', null, 'token_hash', md5(random()::text)))).* \
           from secret_turn_lease l where l.id = $1::uuid returning id::text",
        &[&t.lease],
    )
    .await;
    let t = Turn { lease: again, ..t };
    post(&t, &guest).await;
    sqlx::query("update secret_turn_lease set ended_at = clock_timestamp() where id = $1::uuid")
        .bind(&t.lease)
        .execute(&e.admin)
        .await
        .unwrap();
    let s = read(&e.w, &t.lease, &e.agent).await.unwrap().unwrap();
    assert_eq!((s.posts, s.authors), (2, 1));

    // 권한용 일이 있으면 그 일을 시킨 사람이 먼저다.
    let t = e.turn().await;
    asked_by(&t, Some(&guest)).await;
    let work = one(
        &e.admin,
        "with n as (select gen_random_uuid() as id) \
         insert into auth_work(id, root_id, requester_account_id, assignee_account_id, channel_id, thread_root_id, source_message_id) \
         select n.id, n.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $4::uuid from n returning id::text",
        &[&e.human, &e.agent, &e.ch, &t.cause],
    )
    .await;
    sqlx::query("update secret_turn_lease set auth_work_id = $2::uuid where id = $1::uuid")
        .bind(&t.lease)
        .bind(&work)
        .execute(&e.admin)
        .await
        .unwrap();
    post(&t, &e.human).await;
    post(&t, &guest).await;
    e.finish(&t).await;
    let s = read(&e.w, &t.lease, &e.agent).await.unwrap().unwrap();
    assert_eq!((s.asker.as_str(), s.posts), ("work", 1));

    // 시킨 사람을 모르면 사람의 글을 모두 센다. id 는 상한까지만 싣는다.
    let t = e.turn().await;
    asked_by(&t, None).await;
    for _ in 0..=IDS_MAX {
        post(&t, &e.human).await;
    }
    e.finish(&t).await;
    let s = read(&e.w, &t.lease, &e.agent).await.unwrap().unwrap();
    assert_eq!(
        (s.asker.as_str(), s.posts, s.ids.len()),
        ("unknown", i64::from(IDS_MAX) + 1, IDS_MAX as usize)
    );
}

/// 멈춘 턴의 뿌리가 턴 끝에서 못 닫혔으면, 막던 것이 사라진 뒤 `canceled` 로 닫는다. 그 뒤 새 글·새 턴이 있거나 멈춘 턴이 아니면 열어 둔다.
#[tokio::test]
async fn roots_of_stopped_turns_are_settled_once_nothing_is_left() {
    use harkroom_server::core::turn_end_judge::{
        STOPPED_PRIVILEGES, Skip, TURN_CLOSE_PRIVILEGES, settle_stopped,
    };
    use harkroom_server::core::work_route::route_with_mode;
    use std::time::Duration;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    for p in [STOPPED_PRIVILEGES, TURN_CLOSE_PRIVILEGES] {
        let missing = harkroom_server::write::missing_in(&w, p, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let human = one(&admin, HUMAN, &["tejst_rs_human"]).await;
    let agent = one(&admin, AGENT, &["tejst_rs_agent"]).await;
    let other = one(&admin, AGENT, &["tejst_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tejst-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tejst-rs", &human],
    )
    .await;
    let e = Env {
        admin,
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::On,
    };
    let stop = |t: &Turn, extra: &'static str| {
        let (admin, human, agent) = (e.admin.clone(), e.human.clone(), e.agent.clone());
        let (ch, thread) = (e.ch.clone(), t.cause.clone());
        async move {
            sqlx::query(
                "insert into audit_log(action, actor_id, actor_handle, target, detail) \
                 values ('agent.turn.canceled', $1::uuid, 'tejst_rs_human', $2, \
                         jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text, 'causeMessageId', $4::text) || $5::jsonb)",
            )
            .bind(&human)
            .bind(&agent)
            .bind(&ch)
            .bind(&thread)
            .bind(extra)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let settle = || async { settle_stopped(&e.w, Duration::ZERO, 50).await.unwrap() };
    let open = || (String::from("open"), false);
    let canceled = || (String::from("canceled"), true);
    let finish = async |t: &Turn| {
        assert!(end(&e.w, &t.lease, &t.token, &e.agent).await.unwrap());
    };
    let child = async |t: &Turn| {
        harkroom_server::core::work::create(
            &e.w,
            &harkroom_server::core::work::NewWork {
                channel_id: &e.ch,
                thread_root_id: &t.cause,
                parent_id: Some(&t.work),
                assignee_account_id: Some(&other),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap()
        .expect("child")
    };

    // ① 안 끝난 아래 작업이 막았다 → 그것이 닫힌 뒤에 닫는다.
    let t = e.turn().await;
    e.read(&e.agent, &t.cause).await;
    let kid = child(&t).await;
    stop(&t, "{}").await;
    let j = e.finish(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::OpenChild)));
    assert_eq!(settle().await, 0);
    assert_eq!(st(e.state(&t.work).await), open());
    sqlx::query("update work set state = 'canceled', closed_at = now() where id = $1::uuid")
        .bind(&kid)
        .execute(&e.admin)
        .await
        .unwrap();
    // 방금 멈춘 턴은 보통의 판정이 먼저다.
    assert_eq!(
        settle_stopped(&e.w, Duration::from_secs(60), 50)
            .await
            .unwrap(),
        0
    );
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());
    let by = one(
        &e.admin,
        "select payload->>'by' from work_event where work_id = $1::uuid and kind = 'state' order by id desc limit 1",
        &[&t.work],
    )
    .await;
    assert_eq!(by, "stopped");
    assert_eq!(settle().await, 0, "한 번만");

    // ② 부른 글이 아직 안 읽혔다 → 읽힌 뒤에 닫는다.
    let t = e.turn().await;
    stop(&t, "{}").await;
    let j = e.finish(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::PendingMessage)));
    assert_eq!(settle().await, 0);
    e.read(&e.agent, &t.cause).await;
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());

    // ③ 같은 작업의 다른 턴이 돌고 있었다 → 그 턴이 말없이 끝난 뒤에 닫는다.
    let t = e.turn().await;
    e.read(&e.agent, &t.cause).await;
    let next = e.reply(&t.cause, &e.human, "{}", &e.agent).await;
    let routed = route_with_mode(&e.w, &next, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    assert_eq!(routed[0].0, t.work);
    let (lease2, token2) = e.lease(&e.agent, &next).await;
    e.read(&e.agent, &next).await;
    stop(&t, "{}").await;
    let j = e.finish(&t).await;
    assert_eq!((j.closed, j.skip), (false, Some(Skip::LiveTurn)));
    assert_eq!(settle().await, 0);
    assert!(end(&e.w, &lease2, &token2, &e.agent).await.unwrap());
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());

    // ④ 턴 끝 판정이 없었다 — 끝난 턴과 끝내기 없이 만료된 턴. 실패 글은 막지 않는다.
    let t = e.turn().await;
    e.read(&e.agent, &t.cause).await;
    stop(&t, "{}").await;
    e.says(&t, "user", r#"{"kind":"failure"}"#).await;
    finish(&t).await;
    assert!(e.events(&t.work).await.is_empty());
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());
    let t = e.turn().await;
    e.read(&e.agent, &t.cause).await;
    stop(&t, "{}").await;
    assert_eq!(settle().await, 0, "아직 돈다");
    sqlx::query("update secret_turn_lease set expires_at = now() where id = $1::uuid")
        .bind(&t.lease)
        .execute(&e.admin)
        .await
        .unwrap();
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());

    // ⑤ 닫지 않는 것들.
    let ready = async |extra: Option<&'static str>| {
        let t = e.turn().await;
        e.read(&e.agent, &t.cause).await;
        if let Some(x) = extra {
            stop(&t, x).await;
        }
        t
    };
    let mut kept = Vec::new();
    // 멈추지 않은 턴 · 에이전트가 멈춘 턴 · 사람이 연 터미널 · 다른 글로 뜬 턴의 멈춤 · 시킨 사람을 모르는 본인 멈춤.
    for extra in [
        None,
        Some(r#"{"via":"delegator"}"#),
        Some(r#"{"mode":"interactive"}"#),
        Some(r#"{"causeMessageId":"00000000-0000-4000-8000-000000000001"}"#),
        Some(r#"{"via":"requester"}"#),
    ] {
        let t = ready(extra).await;
        if extra.is_some_and(|x| x.contains("requester")) {
            sqlx::query(
                "update secret_turn_lease set shadow_principal_id = null where id = $1::uuid",
            )
            .bind(&t.lease)
            .execute(&e.admin)
            .await
            .unwrap();
        }
        finish(&t).await;
        kept.push((t.work, format!("{extra:?}")));
    }
    // 멈춘 뒤 사람이 글을 썼다(누구도 안 부른 글).
    let t = ready(Some("{}")).await;
    finish(&t).await;
    one(
        &e.admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
        &[&e.ch, &e.human, &t.cause],
    )
    .await;
    kept.push((t.work, "human".into()));
    // 멈춘 뒤 다른 에이전트의 글로 새 턴이 떴다가 말없이 끝났다.
    let t = ready(Some("{}")).await;
    finish(&t).await;
    // 임대의 시작 시각은 밀리초까지, 멈춤 시각은 마이크로초까지 남는다 — 같은 밀리초에 뜨면 앞뒤가 뒤집힌다.
    tokio::time::sleep(Duration::from_millis(3)).await;
    let more = e.reply(&t.cause, &other, "{}", &e.agent).await;
    let (l, k) = e.lease(&e.agent, &more).await;
    e.read(&e.agent, &more).await;
    assert!(end(&e.w, &l, &k, &e.agent).await.unwrap());
    kept.push((t.work, "turn".into()));
    // 멈춘 뒤 이 작업으로 온 글이 턴 없이 읽혔다.
    let t = ready(Some("{}")).await;
    finish(&t).await;
    let more = e.reply(&t.cause, &other, "{}", &e.agent).await;
    let routed = route_with_mode(&e.w, &more, std::slice::from_ref(&e.agent), true)
        .await
        .unwrap();
    assert_eq!(routed[0].0, t.work);
    e.read(&e.agent, &more).await;
    kept.push((t.work, "routed".into()));
    // 그 턴이 보고를 냈다 · 열린 카드가 있다.
    for meta in [
        r#"{"kind":"report"}"#,
        r#"{"kind":"ask","ask":{"options":[]}}"#,
    ] {
        let t = ready(None).await;
        e.says(&t, "user", meta).await;
        stop(&t, "{}").await;
        finish(&t).await;
        kept.push((t.work, meta.into()));
    }
    assert_eq!(settle().await, 0);
    for (work, why) in &kept {
        assert_eq!(st(e.state(work).await), open(), "{why}");
    }

    // ⑥ 시킨 본인의 멈춤 — 그 사람만의 작업이면 닫는다.
    const REQ: &str = r#"{"via":"requester"}"#;
    // 서버가 발급 때 임대에 적는 「시킨 사람」 두 칸.
    let asked = async |lease: &str, who: &str| {
        sqlx::query("update secret_turn_lease set principal_account_id = $2::uuid, shadow_principal_id = $2::uuid where id = $1::uuid")
            .bind(lease)
            .bind(who)
            .execute(&e.admin)
            .await
            .unwrap();
    };
    let t = ready(Some(REQ)).await;
    asked(&t.lease, &e.human).await;
    finish(&t).await;
    assert_eq!(settle().await, 1);
    assert_eq!(st(e.state(&t.work).await), canceled());
    // 다른 사람이 같은 작업에 있으면 열어 둔다. `(앞 턴이 먼저 끝나는가, 감사 줄, 닫는가)`
    let guest = one(&e.admin, HUMAN, &["tejst_rs_guest"]).await;
    let stop_by = async |who: &str, t: &Turn, cause: &str, extra: &str| {
        sqlx::query(
            "insert into audit_log(action, actor_id, actor_handle, target, detail) \
             values ('agent.turn.canceled', $1::uuid, 'x', $2, \
                     jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text, 'causeMessageId', $5::text) || $6::jsonb)",
        )
        .bind(who)
        .bind(&e.agent)
        .bind(&e.ch)
        .bind(&t.cause)
        .bind(cause)
        .bind(extra)
        .execute(&e.admin)
        .await
        .unwrap();
    };
    let joined = async |t: &Turn, who: &str| {
        let m = e.reply(&t.cause, who, "{}", &e.agent).await;
        let routed = route_with_mode(&e.w, &m, std::slice::from_ref(&e.agent), true)
            .await
            .unwrap();
        assert_eq!(routed[0].0, t.work);
        m
    };
    for (first_ends_early, extra, closes) in [
        (false, REQ, false),
        (true, REQ, false),
        (false, r#"{"stoppedBy":"requester"}"#, false),
        // 소유자·관리자의 멈춤은 가리지 않는다.
        (false, "{}", true),
    ] {
        let t = ready(None).await;
        asked(&t.lease, &e.human).await;
        e.says(&t, "user", "{}").await;
        if first_ends_early {
            finish(&t).await;
        }
        let m = joined(&t, &guest).await;
        let (l, k) = e.lease(&e.agent, &m).await;
        e.read(&e.agent, &m).await;
        asked(&l, &guest).await;
        stop_by(&guest, &t, &m, extra).await;
        assert!(end(&e.w, &l, &k, &e.agent).await.unwrap());
        if !first_ends_early {
            finish(&t).await;
        }
        let why = format!("{first_ends_early} {extra}");
        assert_eq!(settle().await, usize::from(closes), "{why}");
        let want = if closes { canceled() } else { open() };
        assert_eq!(st(e.state(&t.work).await), want, "{why}");
    }
    // 옆에서 돈 턴을 누가 시켰는지 모른다.
    let t = ready(None).await;
    asked(&t.lease, &e.human).await;
    let m = joined(&t, &e.human).await;
    let (l, k) = e.lease(&e.agent, &m).await;
    e.read(&e.agent, &m).await;
    sqlx::query("update secret_turn_lease set shadow_principal_id = null where id = $1::uuid")
        .bind(&l)
        .execute(&e.admin)
        .await
        .unwrap();
    stop(&t, REQ).await;
    finish(&t).await;
    assert!(end(&e.w, &l, &k, &e.agent).await.unwrap());
    assert_eq!(settle().await, 0);
    assert_eq!(st(e.state(&t.work).await), open());
    // 다른 사람의 글이 새 턴 없이 도는 턴에 읽혔다.
    let t = ready(None).await;
    asked(&t.lease, &e.human).await;
    let m = joined(&t, &guest).await;
    e.read(&e.agent, &m).await;
    stop(&t, REQ).await;
    finish(&t).await;
    assert_eq!(settle().await, 0);
    assert_eq!(st(e.state(&t.work).await), open());
    // 에이전트가 쓴 글이 턴 없이 읽혔다 — 글에 적힌 시킨 사람으로 가른다.
    for (by, closes) in [(Some(&e.human), true), (Some(&guest), false), (None, false)] {
        let t = ready(None).await;
        asked(&t.lease, &e.human).await;
        let m = joined(&t, &other).await;
        e.noted(&m, by).await;
        e.read(&e.agent, &m).await;
        stop(&t, REQ).await;
        finish(&t).await;
        assert_eq!(settle().await, usize::from(closes), "{by:?}");
        let want = if closes { canceled() } else { open() };
        assert_eq!(st(e.state(&t.work).await), want, "{by:?}");
    }

    // ⑦ 아직 턴이 되지 않은 깨움 — 라우팅 사건이 없어도 기다리고, 처리되면 닫는다.
    let far = e.turn().await;
    let report_to = |t: &Turn| {
        format!(
            r#"{{"kind":"wake","wake":{{"reportTo":{{"threadRootId":"{}"}}}}}}"#,
            t.cause
        )
    };
    for (reason, state) in [
        ("ask_answered", "pending"),
        ("wake", "delivered"),
        ("pr_watch", "pending"),
        ("delegation_update", "pending"),
        ("report_to", "pending"),
    ] {
        let t = ready(Some("{}")).await;
        let line = match reason {
            "ask_answered" => {
                let meta = r#"{"kind":"ask","ask":{"options":[],"answeredWith":"a"}}"#;
                e.says(&t, "user", meta).await
            }
            "report_to" => e.says(&far, "wake", &report_to(&t)).await,
            "wake" => e.says(&t, "wake", "{}").await,
            _ => e.says(&t, "system", "{}").await,
        };
        sqlx::query("insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), $4)")
            .bind(&e.agent)
            .bind(&line)
            .bind(if reason == "report_to" { "wake" } else { reason })
            .bind(state)
            .execute(&e.admin)
            .await
            .unwrap();
        finish(&t).await;
        assert_eq!(settle().await, 0, "{reason}");
        assert_eq!(st(e.state(&t.work).await), open(), "{reason}");
        // 후보를 고른 뒤에 선 깨움도 닫기 직전에 걸린다.
        let late = harkroom_server::core::turn_end_judge::Close {
            by: "stopped",
            state: "canceled",
        };
        let skip = harkroom_server::core::turn_end_judge::close_root(
            &e.w, &t.work, &e.agent, &t.cause, &t.lease, late,
        )
        .await
        .unwrap();
        assert_eq!(skip, Some(Skip::PendingMessage), "{reason}");
        e.read(&e.agent, &line).await;
        assert_eq!(settle().await, 1, "{reason}");
        assert_eq!(st(e.state(&t.work).await), canceled(), "{reason}");
    }
}

impl Env {
    /// 글에 적힌 시킨 사람 두 칸.
    async fn noted(&self, message: &str, by: Option<&String>) {
        sqlx::query(
            "update message set principal_account_id = $2::uuid, shadow_principal_id = $2::uuid, \
                    shadow_principal_branch = 'same' where id = $1::uuid",
        )
        .bind(message)
        .bind(by)
        .execute(&self.admin)
        .await
        .unwrap();
    }
}

/// 멈춘 턴의 끝에서 뿌리를 닫는 때 — 시킨 본인의 멈춤은 그 사람만의 작업을, 소유자·admin 의 멈춤은 가리지 않고 닫는다.
#[tokio::test]
async fn a_stopped_turn_closes_its_root_at_turn_end() {
    use harkroom_server::core::turn_end_judge::{Skip, TURN_CLOSE_PRIVILEGES};
    use harkroom_server::core::work_route::route_with_mode;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let missing = harkroom_server::write::missing_in(&w, TURN_CLOSE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let human = one(&admin, HUMAN, &["tejst_te_human"]).await;
    let guest = one(&admin, HUMAN, &["tejst_te_guest"]).await;
    let agent = one(&admin, AGENT, &["tejst_te_agent"]).await;
    let other = one(&admin, AGENT, &["tejst_te_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "tejst-te-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["tejst-te", &human],
    )
    .await;
    let e = Env {
        admin,
        w,
        human,
        agent,
        op,
        ch,
        mode: Mode::On,
    };
    // 임대의 시킨 사람 — 두 칸이 다 있어야 안다.
    let asked = async |lease: &str, who: Option<&String>| {
        sqlx::query("update secret_turn_lease set principal_account_id = coalesce($2::uuid, principal_account_id), shadow_principal_id = $2::uuid where id = $1::uuid")
            .bind(lease)
            .bind(who)
            .execute(&e.admin)
            .await
            .unwrap();
    };
    let stop = async |who: &str, t: &Turn, extra: &str| {
        sqlx::query(
            "insert into audit_log(action, actor_id, actor_handle, target, detail) \
             values ('agent.turn.canceled', $1::uuid, 'x', $2, \
                     jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text) || $5::jsonb)",
        )
        .bind(who)
        .bind(&e.agent)
        .bind(&e.ch)
        .bind(&t.cause)
        .bind(extra)
        .execute(&e.admin)
        .await
        .unwrap();
    };
    // 첫 사람의 턴이 있는 작업에 글을 하나 더 보낸다.
    let joined = async |t: &Turn, who: &str| {
        let m = e.reply(&t.cause, who, "{}", &e.agent).await;
        let routed = route_with_mode(&e.w, &m, std::slice::from_ref(&e.agent), true)
            .await
            .unwrap();
        assert_eq!(routed[0].0, t.work);
        m
    };
    let first = async || {
        let t = e.turn().await;
        e.read(&e.agent, &t.cause).await;
        asked(&t.lease, Some(&e.human)).await;
        t
    };
    // 턴이 남긴 글과 그때 닫는 까닭·상태.
    let posts = [
        (None, ("canceled", "canceled")),
        (
            Some(r#"{"kind":"failure","failure":{"code":"canceled","retryable":true}}"#),
            ("fail", "failed"),
        ),
        (
            Some(r#"{"kind":"failure","failure":{"retryable":true}}"#),
            ("fail", "failed"),
        ),
    ];
    let check = async |t: &Turn, j: Judged, end: (&str, &str), closes: bool, why: &str| {
        assert_eq!(j.close.map(|c| (c.by, c.state)), Some(end), "{why}");
        let skip = (!closes).then_some(Skip::Shared);
        assert_eq!((j.closed, j.skip), (closes, skip), "{why}");
        let want = if closes { end.1 } else { "open" };
        assert_eq!(e.state(&t.work).await, (want.to_owned(), closes), "{why}");
    };
    const REQ: &str = r#"{"via":"requester"}"#;
    const PASSED: &str = r#"{"stoppedBy":"requester"}"#;

    // ① 그 사람만의 작업.
    for extra in [REQ, PASSED, "{}"] {
        for (post, ends) in posts {
            let t = first().await;
            stop(&e.human, &t, extra).await;
            if let Some(meta) = post {
                e.says(&t, "user", meta).await;
            }
            let why = format!("{extra} {post:?}");
            check(&t, e.finish(&t).await, ends, true, &why).await;
        }
    }

    // ② 같은 작업에서 두 사람의 턴이 돌았고, 뒤의 턴이 멈췄다. `(뒤 턴을 시킨 사람, 앞 턴을 시킨 사람을 아는가, 감사 줄, 닫는가)`
    for (who, known, extra, closes) in [
        (&guest, true, REQ, false),
        (&guest, true, PASSED, false),
        (&e.human, true, REQ, true),
        (&e.human, false, REQ, false),
        // 소유자·admin 의 멈춤.
        (&guest, true, "{}", true),
        (&e.human, false, "{}", true),
    ] {
        for (post, ends) in posts {
            let t = first().await;
            if !known {
                asked(&t.lease, None).await;
            }
            assert!(end(&e.w, &t.lease, &t.token, &e.agent).await.unwrap());
            let m = joined(&t, who).await;
            let (l, k) = e.lease(&e.agent, &m).await;
            e.read(&e.agent, &m).await;
            asked(&l, Some(who)).await;
            stop(who, &t, extra).await;
            if let Some(meta) = post {
                e.says(&t, "user", meta).await;
            }
            assert!(end(&e.w, &l, &k, &e.agent).await.unwrap());
            let j = judge_with(&e.w, &l, &e.agent, e.mode)
                .await
                .unwrap()
                .expect("judged");
            let why = format!("{} {known} {extra} {post:?}", who == &guest);
            check(&t, j, ends, closes, &why).await;
        }
    }

    // ③ 도는 턴에 글이 턴 없이 읽혔다. `(쓴 계정, 글에 적힌 시킨 사람, 감사 줄, 닫는가)`
    for (author, by, extra, closes) in [
        (&e.human, None, REQ, true),
        (&guest, None, REQ, false),
        (&guest, None, "{}", true),
        (&other, Some(&e.human), REQ, true),
        (&other, Some(&guest), REQ, false),
        (&other, None, REQ, false),
        (&other, Some(&guest), "{}", true),
    ] {
        let t = first().await;
        let m = joined(&t, author).await;
        e.read(&e.agent, &m).await;
        if author == &other {
            e.noted(&m, by).await;
        }
        stop(&e.human, &t, extra).await;
        let why = format!("{author} {by:?} {extra}");
        check(&t, e.finish(&t).await, posts[0].1, closes, &why).await;
    }

    // ④ 멈춘 적 없는 턴의 실패는 다른 사람의 몫이 있어도 닫는다.
    let t = first().await;
    let m = joined(&t, &guest).await;
    e.read(&e.agent, &m).await;
    e.says(&t, "user", posts[2].0.unwrap()).await;
    check(&t, e.finish(&t).await, posts[2].1, true, "not stopped").await;
}

/// 안 읽힌 줄만 펼친 문장들이 다 펼친 옛 문장과 같은 답을 내는지 — 옛 뿌리 적기(정리)는 적은 줄과 까닭까지, 닫기 전 확인과 기다릴 근거는
/// 작업마다 견준다. 깨움의 네 상태·번호 없는 깨움·사람 담당의 줄·열린 카드·답한 카드·닫힌 카드·지운 카드·권한 카드를 섞는다.
#[tokio::test]
async fn unread_checks_match_the_statements_that_read_closed_wakes() {
    use harkroom_server::core::turn_end_judge as tj;
    use harkroom_server::core::wake_only::alone;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    sqlx::raw_sql(
        "select setseed(0.31);
         insert into account(handle, display_name, kind, login_id) values ('tj9-h', 'h', 'human', 'tj9-h');
         insert into account(handle, display_name, kind) values ('tj9-a', 'a', 'agent'), ('tj9-b', 'b', 'agent');
         insert into channel(name, kind) values ('tj9', 'standard');
         create table tj9 as
           select g, gen_random_uuid() as root, gen_random_uuid() as work, (select id from channel where name = 'tj9') as ch,
                  (select id from account where handle = (array['tj9-a', 'tj9-b', 'tj9-h'])[1 + g % 3]) as who, random() as card, random() as age
             from generate_series(1, 240) g;
         insert into message(id, channel_id, author_id, body, kind)
           select root, ch, (select id from account where handle = 'tj9-h'), 'r', 'user' from tj9;
         insert into message(channel_id, thread_root_id, author_id, body, kind) select ch, root, who, 'x', 'user' from tj9, generate_series(1, 40);
         insert into message(channel_id, thread_root_id, author_id, body, kind, meta, deleted_at)
           select ch, root, who, 'c', 'user',
                  case when card < 0.12 then '{\"kind\":\"ask\",\"ask\":{}}'::jsonb when card < 0.24 then '{\"kind\":\"ask\",\"ask\":{\"answeredWith\":\"y\"}}'
                       when card < 0.36 then '{\"kind\":\"ask\",\"ask\":{\"closedAt\":\"2026-01-01\"}}' when card < 0.42 then '{\"ask\":{},\"permissionRequest\":{}}'
                       when card < 0.48 then '{\"ask\":{},\"stuckCard\":{}}' else '{\"kind\":\"ask\",\"ask\":{}}' end,
                  case when card >= 0.48 then now() end
             from tj9 where card < 0.6;
         insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id, state, created_at, updated_at)
           select work, ch, root, work, who, 'open', now() - interval '20 days',
                  now() - case when age < 0.2 then interval '1 hour' when age < 0.6 then interval '2 days' else interval '9 days' end from tj9;
         create table tj9e as
           select t.work, t.who, m.id as msg, random() as r, random() as wired from tj9 t join message m on m.thread_root_id = t.root where random() < 0.05;
         insert into work_event(work_id, kind, payload) select work, 'message.routed', jsonb_build_object('messageId', msg) from tj9e;
         insert into wake(origin, account_id, message_id, reason, wire_id, state, closed_at)
           select 'human_post', who, msg, 'mention', case when wired < 0.8 then nextval(pg_get_serial_sequence('inbox', 'id')) end, st,
                  case when st in ('done', 'canceled') then now() end
             from (select *, case when r < 0.5 then 'done' when r < 0.7 then 'canceled' when r < 0.85 then 'pending' else 'delivered' end as st from tj9e) s
             join account a on a.id = s.who and a.kind = 'agent';
         insert into inbox(account_id, message_id, reason, read_at)
           select who, msg, 'mention', case when r < 0.7 then now() end from tj9e join account a on a.id = tj9e.who and a.kind = 'human';
         analyze;",
    )
    .execute(&db)
    .await
    .unwrap();
    let from = "join inbox i on";

    // 정리 — 적은 (작업, 까닭)이 같다. 되돌리며 견준다.
    for (base, watch) in [(tj::SWEEP_SQL, false), (tj::SWEEP_WATCH_SQL, true)] {
        let old = alone(base, from, " i on", 1);
        let mut kept: Vec<Vec<(String, String)>> = vec![];
        for sql in [old.as_str(), tj::sweep_sql_run(watch)] {
            let mut tx = db.begin().await.unwrap();
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(86_400i32)
                .bind(500i64)
                .bind(604_800i32)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            let rows: Vec<(String, String)> = sqlx::query_as(
                "select work_id::text, payload->>'reason' from work_event where kind = 'root.kept' order by 1",
            )
            .fetch_all(&mut *tx)
            .await
            .unwrap();
            assert_eq!(rows.len() as i64, n);
            tx.rollback().await.unwrap();
            kept.push(rows);
        }
        assert_eq!(kept[0], kept[1]);
        let count = |why: &str| kept[1].iter().filter(|r| r.1 == why).count();
        assert!(count("stale") > 20 && count("unread") > 5, "{:?}", kept[1]);
        // 열린 카드가 있는 뿌리는 적지 않는다.
        let asking: Vec<String> =
            sqlx::query_scalar("select work::text from tj9 where card < 0.12")
                .fetch_all(&db)
                .await
                .unwrap();
        assert!(asking.len() > 10);
        assert!(!kept[1].iter().any(|r| asking.contains(&r.0)));
    }

    // 닫기 전 확인·기다릴 근거 — 작업마다 모든 칸이 같다.
    let works: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "select t.work::text, t.who::text, t.root::text, (select min(e.msg::text) from tj9e e where e.work = t.work) from tj9 t",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    let close_old = alone(tj::CLOSE_CHECK_SQL, from, " i on", 1);
    let wait_old = alone(tj::WAIT_BASIS_SQL, from, " i on", 1);
    let mut unread = 0;
    for (work, who, root, msg) in &works {
        let mut close: Vec<(String, bool, bool, bool, bool)> = vec![];
        for sql in [close_old.as_str(), tj::close_check_sql()] {
            close.push(
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(work)
                    .bind(who)
                    .fetch_one(&db)
                    .await
                    .unwrap(),
            );
        }
        assert_eq!(close[0], close[1], "{work}");
        unread += usize::from(close[1].4);
        for skip in [None, msg.as_deref()] {
            let mut wait: Vec<(bool, bool, bool, bool, bool, bool, bool)> = vec![];
            for sql in [wait_old.as_str(), tj::wait_basis_sql()] {
                wait.push(
                    sqlx::query_as(sqlx::AssertSqlSafe(sql))
                        .bind(root)
                        .bind(who)
                        .bind(skip)
                        .fetch_one(&db)
                        .await
                        .unwrap(),
                );
            }
            assert_eq!(wait[0], wait[1], "{work} {skip:?}");
        }
    }
    assert!((20..works.len() - 20).contains(&unread), "{unread}");

    // 카드는 카드만 든 부분 색인(347)으로 찾는다 — 스레드의 글을 다 읽지 않는다. 일반 계획으로 본다.
    let mut c = db.acquire().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "set plan_cache_mode = force_generic_plan; prepare tj9s as {}",
        tj::sweep_sql_run(false)
    )))
    .execute(&mut *c)
    .await
    .unwrap();
    let plan: Vec<String> = sqlx::query_scalar("explain execute tj9s(86400, 500, 604800)")
        .persistent(false)
        .fetch_all(&mut *c)
        .await
        .unwrap();
    let plan = plan.join("\n");
    assert!(plan.contains("message_ask_card_idx"), "{plan}");
}
