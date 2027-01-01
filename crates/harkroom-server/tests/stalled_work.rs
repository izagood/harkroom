//! 멈춘 일 기록(344, `core/stalled_work.rs`)을 실제 스키마에서 본다: 상황마다의 사실 읽기 · 열고 닫기 · 상한 · 꺼짐 · 다른 표를 고치지 않음 · 수치 조회문.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::stalled_work::{self, Swept, sweep};
use sqlx::PgPool;

const NUMBERS: &str = include_str!("../scripts/stalled-work.sql");

struct T {
    pool: PgPool,
    channel: String,
    human: String,
    lead: String,
    bot: String,
    operator: String,
}

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe { std::env::set_var("HARKROOM_STALLED_WORK", switch) };
        stalled_work::enable();
        let mut t = T {
            pool: PgPool::connect(&url).await.unwrap(),
            channel: String::new(),
            human: String::new(),
            lead: String::new(),
            bot: String::new(),
            operator: String::new(),
        };
        let agent = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
        t.human = t.one("insert into account(handle, display_name, kind, login_id) values ('sw-human', 'h', 'human', 'sw-human') returning id::text", &[]).await;
        t.lead = t.one(agent, &["sw-lead"]).await;
        t.bot = t.one(agent, &["sw-bot"]).await;
        t.channel = t.one("insert into channel(name, kind, visibility, created_by) values ('sw', 'standard', 'public', $1::uuid) returning id::text", &[&t.human]).await;
        t.operator = t.one("insert into operator(name, owner_account_id, token_hash) values ('sw-op', $1::uuid, 'x') returning id::text", &[&t.human]).await;
        Some(t)
    }

    async fn one(&self, sql: &'static str, binds: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn run(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// `ago` 분 전에 쓴 글.
    async fn post(&self, root: Option<&str>, author: &str, meta: &str, ago: i32) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, created_at) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb, now() - make_interval(mins => $5)) returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .bind(meta)
        .bind(ago)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 사람이 두 시간 전에 `who` 에게 바로 시킨 일 — (스레드, 작업).
    async fn asked(&self, who: &str) -> (String, String) {
        let root = self.post(None, &self.human, "{}", 120).await;
        let w = self
            .one(
                "with n as (select gen_random_uuid() as id) insert into work (id, root_id, channel_id, thread_root_id, assignee_account_id, \
                   requester_account_id, cause_account_id, created_at) \
                 select id, id, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $4::uuid, now() - interval '2 hours' from n returning id::text",
                &[&self.channel, &root, who, &self.human],
            )
            .await;
        (root, w)
    }

    /// `lead` 가 `root` 에서 `bot` 에게 넘긴 일.
    async fn hand(&self, root: &str, step: Option<&str>) -> String {
        let m = self.post(Some(root), &self.lead, "{}", 100).await;
        let d: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5) returning id::text",
        )
        .bind(&m)
        .bind(&self.lead)
        .bind(&self.channel)
        .bind(root)
        .bind(step)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, &self.bot]).await;
        self.one(
            "with n as (select gen_random_uuid() as id) insert into work (id, root_id, channel_id, thread_root_id, assignee_account_id, \
               requester_account_id, cause_account_id, delegation_id, created_at) \
             select id, id, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, now() - interval '100 minutes' from n returning id::text",
            &[&self.channel, root, &self.bot, &self.lead, &self.human, &d],
        )
        .await
    }

    /// `who` 의 턴 — `from` 분 전에 떠서 `to` 분 전에 끝났다(`None` 이면 아직 돈다).
    async fn turn(&self, root: &str, who: &str, from: i32, to: Option<i32>) {
        let cause = self.post(Some(root), &self.human, "{}", from).await;
        sqlx::query(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, created_at, expires_at, ended_at) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() - make_interval(mins => $6), now() + interval '1 day', \
                     now() - make_interval(mins => $7))",
        )
        .bind(who)
        .bind(&self.operator)
        .bind(&cause)
        .bind(&self.channel)
        .bind(root)
        .bind(from)
        .bind(to)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// `who` 가 건 예약 — `at` 분 뒤(음수면 지났다).
    async fn wake(&self, root: &str, who: &str, meta: &str, ago: i32, at: i32) {
        let m = self.post(Some(root), who, meta, ago).await;
        sqlx::query(
            "insert into agent_wake(account_id, channel_id, message_id, wake_at, created_at) \
             values ($1::uuid, $2::uuid, $3::uuid, now() + make_interval(mins => $4), now() - make_interval(mins => $5))",
        )
        .bind(who)
        .bind(&self.channel)
        .bind(&m)
        .bind(at)
        .bind(ago)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn plan(&self, root: &str, steps: &str) {
        let doc = format!(
            r#"{{"goal":"g","managerId":"{}","groups":[],"steps":[{}]}}"#,
            self.lead, steps
        );
        self.run(
            "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
            &[root, &self.channel, &doc],
        )
        .await;
    }

    async fn sweep(&self) {
        assert_eq!(sweep(&self.pool).await.unwrap(), Swept::Done);
    }

    /// 훑고 나서 `subject` 의 열린 멈춤의 까닭. 없으면 빈 글자.
    async fn why(&self, subject: &str) -> String {
        self.sweep().await;
        sqlx::query_scalar("select why from stalled_span where subject = $1 and cleared_at is null")
            .bind(subject)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
            .unwrap_or_default()
    }

    /// 마지막 훑기의 수.
    async fn counts(&self) -> String {
        self.one(
            "select counts::text from stalled_sweep order by id desc limit 1",
            &[],
        )
        .await
    }
}

const CARD: &str = r#"{"kind":"ask","ask":{"options":[],"to":{"kind":"human"}}}"#;

#[tokio::test]
async fn direct_work_opens_a_span_when_nothing_moves_it_and_closes_it_when_something_does() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    let s = format!("work:{w}");
    assert_eq!(t.why(&s).await, "");
    assert_eq!(t.counts().await, r#"{"work.unknown.no_turn": 1}"#);
    t.turn(&root, &t.bot, 60, Some(50)).await;
    assert_eq!(t.why(&s).await, "silent");
    let kept: (bool, bool, bool) = sqlx::query_as(
        "select person_id = $1::uuid, since between now() - interval '51 minutes' and now() - interval '49 minutes', card from stalled_span",
    )
    .bind(&t.human)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(kept, (true, true, false), "받을 사람과 마지막 움직임 때");

    // 다시 훑어도 한 줄이고, 서버가 세운 멈춤 카드는 기다림이 아니라 겹침이다.
    let stuck = CARD.replacen('{', r#"{"stuckCard":{},"#, 1);
    t.post(Some(&root), &t.bot, &stuck, 51).await;
    assert_eq!(t.why(&s).await, "");
    assert_eq!(t.counts().await, r#"{"work.quiet.answered": 1}"#);
    t.run(
        "update message set created_at = now() - interval '3 hours' where meta ? 'stuckCard'",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "silent");
    assert_eq!(t.one("select count(*)::text || (bool_or(card))::text from stalled_span where cleared_at is null", &[]).await, "1true");

    t.turn(&root, &t.bot, 1, None).await;
    assert_eq!(t.why(&s).await, "");
    assert_eq!(
        t.one(
            "select string_agg(cleared_how, ',' order by first_at) from stalled_span",
            &[]
        )
        .await,
        "quiet,moving"
    );
    t.run(
        "update secret_turn_lease set ended_at = now() where ended_at is null",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "silent");
    t.run("update work set state = 'done', closed_at = now()", &[])
        .await;
    assert_eq!(t.why(&s).await, "");
    assert_eq!(
        t.one(
            "select count(*)::text from stalled_span where cleared_how = 'over'",
            &[]
        )
        .await,
        "1"
    );
}

#[tokio::test]
async fn a_card_is_a_wait_only_while_someone_can_answer_it() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    let s = format!("work:{w}");
    t.turn(&root, &t.bot, 60, Some(50)).await;
    let c = t.post(Some(&root), &t.bot, CARD, 55).await;
    assert_eq!(t.why(&s).await, "");
    assert_eq!(t.counts().await, r#"{"work.waiting.card": 1}"#);
    // 사람이 없는 비공개 채널.
    t.run("update channel set visibility = 'private'", &[])
        .await;
    assert_eq!(t.why(&s).await, "card_dead");
    t.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&t.channel, &t.human],
    )
    .await;
    assert_eq!(t.why(&s).await, "");
    // 지워진 계정 앞.
    let gone = t.one("insert into account(handle, display_name, kind, deleted_at) values ('sw-gone', 'g', 'agent', now()) returning id::text", &[]).await;
    t.run("update message set meta = jsonb_set(meta, '{ask,to}', jsonb_build_object('kind', 'account', 'accountId', $2)) where id = $1::uuid", &[&c, &gone]).await;
    assert_eq!(t.why(&s).await, "card_dead");
    // 시한이 지난 권한 카드.
    t.run("update message set meta = jsonb_set(meta, '{ask,to}', '{\"kind\":\"human\"}') || '{\"permissionRequest\":{\"expiresAt\":\"2020-01-01T00:00:00Z\"}}' where id = $1::uuid", &[&c]).await;
    assert_eq!(t.why(&s).await, "card_dead");

    // 만료로 닫힌 카드 — 그 뒤에 턴이 돌지 않았을 때만 까닭이다.
    t.run("update message set meta = jsonb_set(meta, '{ask}', meta->'ask' || jsonb_build_object('closedAt', now(), 'closedReason', 'expired')) where id = $1::uuid", &[&c]).await;
    assert_eq!(t.why(&s).await, "card_dead");
    t.run("update message set meta = jsonb_set(meta, '{ask,closedAt}', to_jsonb(now() - interval '2 hours')) where id = $1::uuid", &[&c]).await;
    assert_eq!(t.why(&s).await, "");
    assert!(t.counts().await.contains("work.quiet.answered"));

    // 마지막 턴 동안 다른 스레드에 세운 카드. 그 턴 밖의 것은 아니다.
    t.run("delete from message where id = $1::uuid", &[&c])
        .await;
    assert_eq!(t.why(&s).await, "silent");
    let (other, _) = t.asked(&t.lead).await;
    let far = t.post(Some(&other), &t.bot, CARD, 55).await;
    assert_eq!(t.why(&s).await, "");
    assert!(t.counts().await.contains("work.waiting.card_elsewhere"));
    t.run(
        "update message set created_at = now() - interval '90 minutes' where id = $1::uuid",
        &[&far],
    )
    .await;
    assert_eq!(t.why(&s).await, "silent");
}

#[tokio::test]
async fn bookings_calls_limits_and_watches_are_read() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    let s = format!("work:{w}");
    t.turn(&root, &t.bot, 60, Some(50)).await;
    t.wake(&root, &t.bot, r#"{"wake":{}}"#, 55, 10).await;
    assert_eq!(t.why(&s).await, "");
    assert_eq!(t.counts().await, r#"{"work.waiting.booked": 1}"#);
    t.run(
        "update agent_wake set wake_at = now() - interval '1 minute'",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "", "막 지난 예약");
    t.run(
        "update agent_wake set wake_at = now() - interval '6 minutes'",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "overdue");
    t.run("update agent_wake set canceled_at = now()", &[])
        .await;

    t.wake(&root, &t.bot, r#"{"wake":{"quotaWait":{}}}"#, 20, 60)
        .await;
    assert_eq!(t.why(&s).await, "");
    assert!(t.counts().await.contains("work.waiting.quota"));
    // 한도에 다시 걸려 새로 선 대기는 처음 선 때부터 센다.
    t.post(Some(&root), &t.bot, r#"{"wake":{"quotaWait":{}}}"#, 40)
        .await;
    assert_eq!(t.why(&s).await, "");
    t.run(
        "update message set kind = 'wake' where meta->'wake' ? 'quotaWait'",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "quota");
    assert_eq!(t.one("select (until_at > now() + interval '50 minutes')::text from stalled_span where cleared_at is null", &[]).await, "true");
    t.run("update agent_wake set canceled_at = now()", &[])
        .await;

    let call = t.post(Some(&root), &t.human, "{}", 10).await;
    t.run("insert into wake(account_id, message_id, reason, origin, created_at) values ($1::uuid, $2::uuid, 'mention', 'agent_call', now() - interval '10 minutes')", &[&t.bot, &call]).await;
    assert_eq!(t.why(&s).await, "not_started");
    t.run("update wake set created_at = now()", &[]).await;
    assert_eq!(t.why(&s).await, "");
    t.run("update wake set state = 'done', closed_at = now()", &[])
        .await;

    let p = t.one("insert into pr_watch(repo, number, head, until, expires_at) values ('o/r', 1, repeat('a', 40), 'checks', now() + interval '1 hour') returning id::text", &[]).await;
    t.run("insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)", &[&p, &t.bot, &t.channel, &root]).await;
    t.sweep().await;
    assert_eq!(t.counts().await, r#"{"work.waiting.pr": 1}"#);
    // 아무도 훑지 않아 열린 채 시한이 지난 감시도, 닫힌 감시도 만료다.
    t.run(
        "update pr_watch set expires_at = now() - interval '1 minute'",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "watch_dead");
    t.run(
        "update pr_watch set state = 'expired', ended_at = now()",
        &[],
    )
    .await;
    assert_eq!(t.why(&s).await, "watch_dead");
    // 그 뒤에 턴이 돌았으면 만료는 까닭이 아니다.
    t.run(
        "update pr_watch set ended_at = now() - interval '2 hours'",
        &[],
    )
    .await;
    assert_ne!(t.why(&s).await, "watch_dead");
}

#[tokio::test]
async fn failures_and_handed_work_are_followed() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.lead).await;
    let top = format!("work:{w}");
    t.turn(&root, &t.lead, 60, Some(50)).await;
    t.post(Some(&root), &t.lead, r#"{"kind":"failure"}"#, 51)
        .await;
    assert_eq!(t.why(&top).await, "");
    assert_eq!(
        t.counts().await,
        r#"{"work.quiet.failed": 1}"#,
        "남은 일이 없다"
    );
    let low = format!("work:{}", t.hand(&root, None).await);
    t.turn(&root, &t.bot, 40, None).await;
    t.sweep().await;
    assert_eq!(
        t.counts().await,
        r#"{"work.moving": 1, "work.waiting.child": 1}"#
    );
    t.run("update secret_turn_lease set ended_at = now() - interval '30 minutes' where ended_at is null", &[]).await;
    assert_eq!(t.why(&low).await, "silent");
    assert_eq!(t.why(&top).await, "child");
    t.post(Some(&root), &t.bot, r#"{"kind":"failure"}"#, 35)
        .await;
    assert_eq!(t.why(&low).await, "failed");
    t.post(Some(&root), &t.human, "{}", 5).await;
    assert_eq!(t.why(&low).await, "");
}

#[tokio::test]
async fn plan_steps_are_open_work_too() {
    let Some(t) = T::new("on").await else { return };
    let root = t.post(None, &t.human, "{}", 120).await;
    let step = |id: &str, state: &str, more: &str| {
        format!(
            r#"{{"id":"{id}","title":"x","state":"{state}","assigneeId":"{}"{more}}}"#,
            t.bot
        )
    };
    let dead = t.post(Some(&root), &t.bot, r#"{"kind":"ask","ask":{"options":[],"to":{"kind":"account","accountId":"00000000-0000-4000-8000-000000000000"}}}"#, 100).await;
    t.plan(
        &root,
        &[
            step("s1", "done", ""),
            step("s2", "pending", r#","dependsOn":["s1"]"#),
            step("s3", "pending", r#","dependsOn":["s2"]"#),
            step(
                "s4",
                "pending",
                r#","hold":"later","reviewAt":"2099-01-01T00:00:00Z""#,
            ),
            step(
                "s5",
                "pending",
                r#","hold":"later","reviewAt":"2020-01-01T00:00:00Z""#,
            ),
            step(
                "s6",
                "pending",
                &format!(r#","links":[{{"kind":"card","messageId":"{dead}"}}]"#),
            ),
        ]
        .join(","),
    )
    .await;
    // 앞 단계의 보고로 부른 관리자의 턴이 뜨지 못하고 실패 글만 남았다.
    t.post(Some(&root), &t.lead, r#"{"kind":"failure"}"#, 60)
        .await;
    let of = |s: &str| format!("step:{root}:{s}");
    assert_eq!(t.why(&of("s2")).await, "startable");
    assert_eq!(t.why(&of("s6")).await, "card_dead");
    assert_eq!(
        t.counts().await,
        r#"{"step.waiting.held": 1, "step.waiting.step": 1, "step.stalled.card_dead": 1, "step.stalled.startable": 1, "step.unknown.review_not_called": 1}"#
    );
    // 관리자를 불렀는데도 그대로다.
    let snap = r#"{"at":1,"steps":{"s5":{"shape":"review_due","state":"pending","since":1,"wokenAt":1700000000,"sig":{}}}}"#;
    t.run("update thread_plan set dispose = $1::jsonb", &[snap])
        .await;
    assert_eq!(t.why(&of("s5")).await, "review_due");
    // 시작할 단계를 넘기면 넘긴 일을 따라간다.
    t.hand(&root, Some("s2")).await;
    t.turn(&root, &t.bot, 50, Some(45)).await;
    assert_eq!(t.why(&of("s2")).await, "child");
    t.turn(&root, &t.bot, 1, None).await;
    assert_eq!(t.why(&of("s2")).await, "");
}

#[tokio::test]
async fn off_does_nothing() {
    let Some(t) = T::new("off").await else { return };
    t.asked(&t.lead).await;
    assert_eq!(sweep(&t.pool).await.unwrap(), Swept::Off);
    assert_eq!(
        t.one("select count(*)::text from stalled_sweep", &[]).await,
        "0"
    );
}

/// 멈춤을 찾는 동안 이 기록 말고는 한 줄도 바뀌지 않는다.
#[tokio::test]
async fn nothing_but_the_record_changes() {
    let Some(t) = T::new("on").await else { return };
    let (root, _) = t.asked(&t.lead).await;
    t.turn(&root, &t.lead, 60, Some(50)).await;
    t.hand(&root, Some("s1")).await;
    t.turn(&root, &t.bot, 40, Some(30)).await;
    t.plan(
        &root,
        &format!(
            r#"{{"id":"s1","title":"x","state":"active","assigneeId":"{}"}}"#,
            t.bot
        ),
    )
    .await;
    let all = "select md5(string_agg(x, '|' order by x)) from ( \
        select w::text as x from work w union all select e::text from work_event e union all select m::text from message m \
        union all select a::text from agent_wake a union all select k::text from wake k union all select i::text from inbox i \
        union all select p::text from thread_plan p union all select d::text from team_delegation_item d \
        union all select v::text from measure_event v union all select j::text from push_job j) y";
    let before = t.one(all, &[]).await;
    t.sweep().await;
    t.sweep().await;
    assert_eq!(
        t.one(
            "select count(*)::text from stalled_span where cleared_at is null",
            &[]
        )
        .await,
        "3"
    );
    assert_eq!(t.one(all, &[]).await, before);
}

/// 표가 잠겨 문장이 상한에 걸리면 판정을 적지 않고 걸렸다고만 적는다.
#[tokio::test]
async fn a_look_that_takes_too_long_stops_and_says_so() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    t.turn(&root, &t.bot, 60, Some(50)).await;
    assert_eq!(t.why(&format!("work:{w}")).await, "silent");
    let mut hold = t.pool.begin().await.unwrap();
    sqlx::query("lock table pr_watch in access exclusive mode")
        .execute(&mut *hold)
        .await
        .unwrap();
    assert_eq!(sweep(&t.pool).await.unwrap(), Swept::Cut);
    hold.rollback().await.unwrap();
    assert_eq!(t.one("select cut::text || (ms >= 5000 and ms < 21000)::text || counts::text from stalled_sweep order by id desc limit 1", &[]).await, "truetrue{}");
    assert_eq!(
        t.one(
            "select count(*)::text from stalled_span where cleared_at is null",
            &[]
        )
        .await,
        "1"
    );
}

/// 글을 지우는 트랜잭션과 겹치면 훑기가 먼저 물러나고, 지우기는 끝난다.
#[tokio::test]
async fn deleting_messages_wins_over_the_record() {
    let Some(t) = T::new("on").await else { return };
    let (first, w) = t.asked(&t.bot).await;
    t.turn(&first, &t.bot, 60, Some(50)).await;
    assert_eq!(t.why(&format!("work:{w}")).await, "silent");
    // 다음 훑기는 첫 스레드의 멈춤을 닫고 둘째 스레드의 멈춤을 연다.
    t.run("update work set state = 'done', closed_at = now()", &[])
        .await;
    let (second, _) = t.asked(&t.lead).await;
    t.turn(&second, &t.lead, 60, Some(50)).await;

    let gone = "delete from message where id = $1::uuid or thread_root_id = $1::uuid";
    let mut del = t.pool.begin().await.unwrap();
    // 훑기가 물러나지 않으면 이 트랜잭션이 교착으로 끊기게 한다(서로 기다린 지 1초가 되기 전에 이쪽이 먼저 검사한다).
    sqlx::query("set local deadlock_timeout = '600ms'")
        .execute(&mut *del)
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *del)
        .await
        .unwrap();
    sqlx::query(gone)
        .bind(&second)
        .execute(&mut *del)
        .await
        .unwrap();
    let pool = t.pool.clone();
    let look = tokio::spawn(async move { sweep(&pool).await });
    let blocked =
        "select exists (select 1 from pg_stat_activity where $1 = any(pg_blocking_pids(pid)))";
    let mut waited = false;
    for _ in 0..1000 {
        waited = sqlx::query_scalar(blocked)
            .bind(pid)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        if waited || look.is_finished() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(waited, "훑기가 지우는 글을 기다려야 겹친 것이다");
    sqlx::query(gone)
        .bind(&first)
        .execute(&mut *del)
        .await
        .expect("지우기가 끊기지 않는다");
    del.commit().await.unwrap();
    assert_eq!(look.await.unwrap().unwrap(), Swept::Cut);
    assert_eq!(
        t.one(
            "select cut::text || counts::text from stalled_sweep order by id desc limit 1",
            &[]
        )
        .await,
        "true{}"
    );
    t.sweep().await;
    assert_eq!(
        t.one("select count(*)::text from stalled_span", &[]).await,
        "0"
    );
}

/// 열린 일이 많아도 가장 오래 멈춘 일이 기록된다 — 500개를 넘을 때와 상한까지 넘을 때 모두.
#[tokio::test]
async fn the_oldest_work_is_recorded_however_many_are_open() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    t.turn(&root, &t.bot, 60, Some(50)).await;
    let s = format!("work:{w}");
    for (more, missed) in [(600, "0"), (stalled_work::MAX_WORKS, "601")] {
        t.run(
            "insert into work (id, root_id, channel_id, thread_root_id, assignee_account_id) \
             select g, g, $1::uuid, $2::uuid, $3::uuid from (select gen_random_uuid() as g from generate_series(1, $4::text::int)) x",
            &[&t.channel, &root, &t.lead, &more.to_string()],
        )
        .await;
        t.run("delete from stalled_span", &[]).await;
        assert_eq!(t.why(&s).await, "silent", "{more}");
        assert_eq!(
            t.one(
                "select missed::text from stalled_sweep order by id desc limit 1",
                &[]
            )
            .await,
            missed
        );
    }
}

/// 상한 밖의 일은 끝난 것이 아니다 — 열린 멈춤을 닫지 않고 못 본 수를 적는다.
#[tokio::test]
async fn work_beyond_the_limit_is_counted_not_closed() {
    let Some(t) = T::new("on").await else { return };
    let (root, w) = t.asked(&t.bot).await;
    t.turn(&root, &t.bot, 60, Some(50)).await;
    let s = format!("work:{w}");
    assert_eq!(t.why(&s).await, "silent");
    t.run(
        "insert into work (id, root_id, channel_id, thread_root_id, assignee_account_id, created_at) \
         select g, g, $1::uuid, $2::uuid, $3::uuid, now() - interval '3 hours' \
           from (select gen_random_uuid() as g from generate_series(1, $4::text::int)) x",
        &[&t.channel, &root, &t.lead, &stalled_work::MAX_WORKS.to_string()],
    )
    .await;
    assert_eq!(t.why(&s).await, "silent");
    assert_eq!(
        t.one(
            "select missed::text from stalled_sweep order by id desc limit 1",
            &[]
        )
        .await,
        "1"
    );
    t.run(
        "update work set state = 'done', closed_at = now() where id = $1::uuid",
        &[&w],
    )
    .await;
    assert_eq!(t.why(&s).await, "");
}

#[tokio::test]
async fn the_numbers_can_be_read() {
    let Some(t) = T::new("on").await else { return };
    let (root, _) = t.asked(&t.bot).await;
    t.sweep().await;
    t.run(
        "update stalled_sweep set at = now() - interval '3 hours'",
        &[],
    )
    .await;
    let span = "insert into stalled_span(subject, step_id, thread_root_id, person_id, why, since, first_at, cleared_at, cleared_how, card) \
         values ($1, 's1', $2::uuid, $3::uuid, $4, now() - make_interval(mins => $5::text::int), now() - make_interval(mins => $5::text::int), \
                 now() - make_interval(mins => $6::text::int), case when $6 is null then null else 'moving' end, $7::text::bool)";
    for (n, person, why, from, to, card) in [
        ("a", Some(&t.human), "silent", "60", None, "true"),
        ("b", Some(&t.human), "idle", "60", Some("25"), "false"),
        ("c", None, "silent", "60", Some("40"), "false"),
        ("d", None, "failed", "60", None, "false"),
        ("e", Some(&t.human), "child", "60", None, "false"),
    ] {
        sqlx::query(span)
            .bind(n)
            .bind(&root)
            .bind(person)
            .bind(why)
            .bind(from)
            .bind(to)
            .bind(card)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    t.post(Some(&root), &t.human, "{}", 5).await;
    let rows: Vec<(String, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select metric, detail, sum(n)::int8 from ({}) x group by 1, 2",
        NUMBERS.trim().trim_end_matches(';')
    )))
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let n = |m: &str, d: &str| rows.iter().find(|r| r.0 == m && r.1 == d).map(|r| r.2);
    assert_eq!(n("alert", "silent"), Some(1));
    assert_eq!(n("alert", "idle"), Some(1));
    assert_eq!(n("alert", "child"), None);
    assert_eq!(n("spans", ""), Some(4));
    assert_eq!(n("cleared_early", "moving"), Some(1));
    assert_eq!(n("false_alarm", "moving"), Some(1));
    assert_eq!(n("no_person", ""), Some(1));
    assert_eq!(n("had_card", ""), Some(1));
    assert_eq!(n("at_once", ""), Some(2));
    assert_eq!(n("asked_first", ""), Some(1));
    assert_eq!(n("asked_unseen", ""), None);
    assert_eq!(n("unknown", "work.no_turn"), Some(1));
    assert_eq!(n("sweeps", ""), Some(1));
    assert_eq!(n("cut", ""), Some(0));
    assert!(n("ms_max", "").is_some());
}
