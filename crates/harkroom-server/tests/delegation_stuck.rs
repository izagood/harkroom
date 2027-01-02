//! 막힘·오래 걸림·기다림 기록(310, `core/delegation_stuck.rs`)을 실제 스키마에서 본다: 다시 돌림과 새 커밋에 시계가 안 돌아감 · 실패 없이 오래 도는 CI ·
//! 풀림과 다시 막힘 · 같은 자리는 한 줄 · 담당의 멈춤 · 검토의 막음 · 브랜치가 안 맞는 위임 · 하루 카드 수 조회문 · 꺼짐과 실패.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::delegation_stuck::{self, ItemRow, sweep};
use harkroom_server::core::pr_link;
use harkroom_server::core::pr_watch_status::{Check, Status};
use sqlx::{AssertSqlSafe, PgPool};

const SCOPE: &str = "repo:o/r";
const CARDS: &str = include_str!("../scripts/stuck-cards-per-day.sql");

struct T {
    pool: PgPool,
    channel: String,
    human: String,
    lead: String,
    bot: String,
    operator: String,
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn status(state: &str, head: char, check: &str) -> Status {
    Status {
        state: state.into(),
        head: sha(head),
        checks: vec![Check {
            name: "c".into(),
            conclusion: check.into(),
        }],
        ..Status::default()
    }
}

/// (단계, 막힌 분, 풀린 길)
type Block = (String, i32, Option<String>);

fn block(stage: &str, minutes: i32, how: Option<&str>) -> Block {
    (stage.into(), minutes, how.map(str::to_owned))
}

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_PR_LINK", "on");
            std::env::set_var("HARKROOM_DELEGATION_STUCK", switch);
        }
        let pool = PgPool::connect(&url).await.unwrap();
        pr_link::enable();
        delegation_stuck::enable();
        let mut t = T {
            pool,
            channel: String::new(),
            human: String::new(),
            lead: String::new(),
            bot: String::new(),
            operator: String::new(),
        };
        let account = "insert into account(handle, display_name, kind) values ($1, $1, $2) returning id::text";
        t.human = t.one("insert into account(handle, display_name, kind, login_id) values ('ds-human', 'h', 'human', 'ds-human') returning id::text", &[]).await;
        t.lead = t.one(account, &["ds-lead", "agent"]).await;
        t.bot = t.one(account, &["ds-bot", "agent"]).await;
        t.channel = t.one("insert into channel(name, kind, visibility, created_by) values ('ds', 'standard', 'public', $1::uuid) returning id::text", &[&t.human]).await;
        t.operator = t.one("insert into operator(name, owner_account_id, token_hash) values ('ds-op', $1::uuid, 'x') returning id::text", &[&t.human]).await;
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

    async fn post(&self, root: Option<&str>, author: &str, meta: &str) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb) returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .bind(meta)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 새 스레드에서 넘긴 일. (스레드, 위임)
    async fn call(&self) -> (String, String) {
        let root = self.post(None, &self.human, "{}").await;
        let d = self.call_in(&root).await;
        (root, d)
    }

    async fn call_in(&self, root: &str) -> String {
        let m = self.post(Some(root), &self.lead, "{}").await;
        let d = self
            .one(
                "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
                &[&m, &self.lead, &self.channel, root],
            )
            .await;
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, &self.bot]).await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        d
    }

    async fn finish(&self, d: &str, outcome: &str) {
        self.run("update team_delegation_item set outcome = $2, closed_at = now() where delegation_id = $1::uuid", &[d, outcome]).await;
    }

    /// 담당의 턴 하나(임대 id). `head` 를 주면 그 턴에서 `branch` 에 올리고 위임에 잇는다.
    async fn turn(&self, root: &str, d: &str, push: Option<(&str, char)>) -> String {
        let cause = self.post(Some(root), &self.lead, "{}").await;
        let lease = self
            .one(
                "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
                 values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 day') returning id::text",
                &[&self.bot, &self.operator, &cause, &self.channel, root],
            )
            .await;
        if let Some((branch, head)) = push {
            self.run(
                "with p as (insert into work_push (lease_id, agent_account_id, scope, branch, head_sha) \
                   values ($1::uuid, $2::uuid, 'repo:o/r', $3, $4) returning id) \
                 insert into delegation_push (push_id, delegation_id, via) select id, $5::uuid, 'lease' from p",
                &[&lease, &self.bot, branch, &sha(head), d],
            )
            .await;
        }
        lease
    }

    async fn end(&self, lease: &str) {
        self.run(
            "update secret_turn_lease set ended_at = now() where id = $1::uuid",
            &[lease],
        )
        .await;
    }

    async fn see(&self, s: Status) {
        pr_link::seen(&self.pool, "o/r", 7, &s).await;
    }

    /// `minutes` 분이 지난 것으로 만든다 — 적힌 때를 모두 뒤로 민다.
    async fn pass(&self, minutes: i32) {
        let by = format!("make_interval(mins => {minutes})");
        for sql in [
            format!(
                "update delegation_block set first_at = first_at - {by}, blocked_since = blocked_since - {by}, cleared_at = cleared_at - {by}"
            ),
            format!(
                "update delegation_state set since = since - {by}, run_since = run_since - {by}, until_at = until_at - {by}"
            ),
        ] {
            sqlx::query(AssertSqlSafe(sql))
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn blocks(&self) -> Vec<Block> {
        sqlx::query_as(
            "select stage, round(extract(epoch from coalesce(cleared_at, now()) - blocked_since) / 60)::int4, cleared_how \
               from delegation_block order by first_at, stage",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// 훑고 나서 그 위임의 지금 상태.
    async fn state(&self, d: &str) -> String {
        sweep(&self.pool).await.unwrap();
        sqlx::query_scalar("select state || '.' || why from delegation_state where delegation_id = $1::uuid and until_at is null")
            .bind(d)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
            .unwrap_or_default()
    }

    async fn cards(&self) -> Vec<(String, i64)> {
        let sql = format!(
            "select stage, sum(cards)::int8 from ({}) x group by 1 order by 1",
            CARDS.trim().trim_end_matches(';')
        );
        sqlx::query_as(AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

/// 다시 돌림·도는 중·새 커밋은 시계를 0 으로 돌리지 않는다. 통과해야 풀리고, 곧 또 막히면 풀려 있던 시간을 빼고 이어서 잰다.
#[tokio::test]
async fn only_success_stops_the_clock_of_a_failed_check() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.call().await;
    let l = t.turn(&root, &d, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "FAILURE")).await;
    assert_eq!(t.blocks().await, vec![block("checks", 0, None)]);
    t.pass(10).await;
    t.see(status("OPEN", 'a', "IN_PROGRESS")).await;
    t.pass(10).await;
    t.turn(&root, &d, Some(("feat/x", 'b'))).await;
    t.see(status("OPEN", 'b', "QUEUED")).await;
    t.see(status("OPEN", 'b', "FAILURE")).await;
    t.see(status("OPEN", 'b', "FAILURE")).await;
    assert_eq!(t.state(&d).await, "blocked.checks", "턴이 돌아도 막힘이다");
    t.pass(15).await;
    assert_eq!(t.blocks().await, vec![block("checks", 35, None)]);
    assert_eq!(t.cards().await, vec![("checks".into(), 1)]);

    t.see(status("OPEN", 'b', "SUCCESS")).await;
    assert_eq!(t.blocks().await, vec![block("checks", 35, Some("passed"))]);
    assert_eq!(t.state(&d).await, "working.turn");
    // 20분 뒤 같은 자리 — 이어서 잰다.
    t.pass(20).await;
    t.see(status("OPEN", 'b', "FAILURE")).await;
    assert_eq!(t.blocks().await, vec![block("checks", 35, None)]);
    t.see(status("OPEN", 'b', "SUCCESS")).await;
    // 30분이 넘은 뒤 — 새로 잰다.
    t.pass(31).await;
    t.see(status("OPEN", 'b', "FAILURE")).await;
    assert_eq!(
        t.blocks().await,
        vec![
            block("checks", 35, Some("passed")),
            block("checks", 0, None)
        ]
    );
    t.see(status("MERGED", 'b', "FAILURE")).await;
    assert_eq!(t.blocks().await[1].2.as_deref(), Some("passed"));
    t.finish(&d, "reported").await;
    t.end(&l).await;
    assert_eq!(t.state(&d).await, "", "끝난 일은 더 보지 않는다");
}

/// 실패 없이 40분 도는 CI 는 막힘이 아니라 오래 걸림이다. 충돌과 큐는 따로 잰다.
#[tokio::test]
async fn a_long_run_without_failure_is_not_a_block() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.call().await;
    let l = t.turn(&root, &d, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "IN_PROGRESS")).await;
    assert_eq!(t.state(&d).await, "working.turn");
    t.end(&l).await;
    t.finish(&d, "reported").await;
    t.pass(20).await;
    assert_eq!(t.state(&d).await, "working.ci");
    t.pass(20).await;
    t.see(status("OPEN", 'a', "IN_PROGRESS")).await;
    assert_eq!(t.state(&d).await, "long.ci");
    assert_eq!(t.state(&d).await, "long.ci");
    assert_eq!(t.blocks().await, vec![]);

    let with = |merge: &str, queued: bool| Status {
        merge_state: Some(merge.into()),
        in_queue: Some(queued),
        ..status("OPEN", 'a', "SUCCESS")
    };
    t.see(with("DIRTY", false)).await;
    assert_eq!(t.state(&d).await, "blocked.conflict");
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    assert_eq!(
        t.state(&d).await,
        "blocked.conflict",
        "계산 중은 풀림이 아니다"
    );
    t.see(with("CLEAN", true)).await;
    assert_eq!(t.state(&d).await, "waiting.queue");
    t.see(with("CLEAN", false)).await;
    assert_eq!(t.state(&d).await, "blocked.queue");
    t.see(with("CLEAN", true)).await;
    t.see(status("MERGED", 'a', "SUCCESS")).await;
    let open = t.blocks().await.into_iter().filter(|b| b.2.is_none());
    assert_eq!(open.count(), 0);
}

/// 도는 턴도 기다릴 것도 없으면 담당이 멈춘 것이다. 다시 넘겨도 같은 자리이고, 사람 앞 카드가 있으면 새로 재지 않는다.
#[tokio::test]
async fn a_silent_agent_is_a_block_and_a_card_is_a_wait() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.call().await;
    let l = t.turn(&root, &d, None).await;
    assert_eq!(t.state(&d).await, "working.turn");
    let card = t.post(Some(&root), &t.bot, r#"{"ask":{}}"#).await;
    t.end(&l).await;
    assert_eq!(t.state(&d).await, "waiting.card");
    assert_eq!(t.blocks().await, vec![]);
    t.run(
        r#"update message set meta = '{"ask":{"answeredWith":"x"}}' where id = $1::uuid"#,
        &[&card],
    )
    .await;
    assert_eq!(t.state(&d).await, "blocked.agent");

    // 목적 루프의 예약과 한도 대기는 기다림이 아니고, 스스로 건 예약은 기다림이다.
    let book = async |meta: &str| {
        let m = t.post(Some(&root), &t.bot, meta).await;
        t.run("insert into agent_wake (account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')", &[&t.bot, &t.channel, &m]).await;
    };
    book(r#"{"wake":{"loop":{}}}"#).await;
    book(r#"{"wake":{"quotaWait":"quota"}}"#).await;
    t.pass(20).await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    assert_eq!(
        t.one("select why from delegation_block", &[]).await,
        "quota"
    );
    book(r#"{"wake":{}}"#).await;
    assert_eq!(t.state(&d).await, "waiting.booked");
    assert_eq!(t.blocks().await, vec![block("agent", 20, Some("moving"))]);
    t.run("update agent_wake set canceled_at = now()", &[])
        .await;

    // 못 했다고 끝난 뒤 같은 담당에게 다시 넘겼는데 또 말이 없다 — 시계가 이어진다.
    t.finish(&d, "failed").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    let d2 = t.call_in(&root).await;
    t.pass(15).await;
    assert_eq!(t.state(&d2).await, "blocked.agent");
    assert_eq!(t.state(&d).await, "");
    assert_eq!(t.blocks().await, vec![block("agent", 35, None)]);
    assert_eq!(t.cards().await, vec![("agent".into(), 1)]);
    t.finish(&d2, "canceled").await;
    t.state(&d2).await;
    assert_eq!(t.blocks().await, vec![block("agent", 35, Some("over"))]);
}

impl T {
    /// 위임 `d` 를 낳은 맡긴 쪽의 일과, 그 아래 담당의 일(운영에서 `work_shadow` 가 세우는 꼴). 맡긴 쪽의 일 id 를 돌려준다.
    async fn work(&self, root: &str, d: &str) -> String {
        let p = self
            .one(
                "insert into work (id, root_id, channel_id, thread_root_id, assignee_account_id) \
             select x, x, $1::uuid, $2::uuid, $3::uuid from gen_random_uuid() x returning id::text",
                &[&self.channel, root, &self.lead],
            )
            .await;
        self.run("insert into work (parent_id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id, state) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, 'running')", &[&p, &self.channel, root, &self.bot, d]).await;
        p
    }

    async fn close_work(&self, w: &str, state: &str, ago: &str) {
        self.run("update work set state = $2, closed_at = now() - $3::text::interval where id = $1::uuid", &[w, state, ago]).await;
    }

    async fn on_step(&self, d: &str, step: &str) {
        self.run(
            "update team_delegation set plan_step_id = $2 where id = $1::uuid",
            &[d, step],
        )
        .await;
    }

    /// 계획 한 장 — 단계 s1 하나. `step` 의 `<-5m>` 같은 자리는 지금에서 그만큼 옮긴 때가 된다.
    async fn plan(&self, root: &str, step: &str) {
        let mut doc = format!(
            r#"{{"goal":"g","steps":[{{"id":"s2","state":"active"}},{{"id":"s1",{step}}}]}}"#
        );
        for m in [-90, -45, -5, 60] {
            let at: String = sqlx::query_scalar("select to_char((now() + make_interval(mins => $1)) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')")
                .bind(m)
                .fetch_one(&self.pool)
                .await
                .unwrap();
            doc = doc.replace(&format!("<{m}m>"), &at);
        }
        self.run("insert into thread_plan (root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::text::jsonb) \
             on conflict (root_id) do update set doc = excluded.doc", &[root, &self.channel, &doc]).await;
    }

    /// 한 시간 전에 넘긴 일.
    async fn old_call(&self) -> (String, String) {
        let (root, d) = self.call().await;
        self.run(
            "update team_delegation set created_at = now() - interval '1 hour' where id = $1::uuid",
            &[&d],
        )
        .await;
        (root, d)
    }

    /// 한 시간 전에 넘겼고 30분 전에 못 했다고 끝난 일.
    async fn failed_call(&self) -> (String, String, String) {
        let (root, d) = self.old_call().await;
        let w = self.work(&root, &d).await;
        self.run("update team_delegation_item set outcome = 'failed', closed_at = now() - interval '30 minutes' where delegation_id = $1::uuid", &[&d]).await;
        (root, d, w)
    }

    /// 같은 스레드에서 다른 담당에게 넘긴 일.
    async fn call_other(&self, root: &str) -> String {
        let d = self.call_in(root).await;
        self.run("update team_delegation_item set delegate_account_id = $2::uuid where delegation_id = $1::uuid", &[&d, &self.human]).await;
        d
    }
}

/// 못 했다고 끝난 일은 이어받은 기록이 있을 때만 놓는다 — 맡긴 쪽이 그 일을 낳은 목적을 끝냈거나, 같은 계획 단계를 다시 넘겼거나.
#[tokio::test]
async fn failed_work_is_over_when_someone_else_took_it() {
    let Some(t) = T::new("on").await else { return };
    // 맡긴 쪽이 직접 끝냈다.
    let (_, d, w) = t.failed_call().await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    t.close_work(&w, "done", "0").await;
    assert_eq!(t.state(&d).await, "");
    assert_eq!(t.blocks().await, vec![block("agent", 0, Some("over"))]);

    // 다른 담당이 같은 단계를 받았다. 그 담당이 일하는 동안에도 앞 실패는 막힘이 아니다.
    let (root, d, _) = t.failed_call().await;
    t.on_step(&d, "s1").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    let n = t.call_other(&root).await;
    assert_eq!(
        t.state(&d).await,
        "blocked.agent",
        "단계를 안 적은 위임은 다른 일일 수 있다"
    );
    t.on_step(&n, "s2").await;
    assert_eq!(t.state(&d).await, "blocked.agent", "다른 단계");
    t.on_step(&n, "s1").await;
    assert_eq!(t.state(&d).await, "");

    // 다시 넘긴 기록은 없지만 실패한 뒤에 그 단계가 끝났다. 실패하기 전에 적힌 끝과 다른 단계의 끝은 근거가 아니다.
    let (root, d, _) = t.failed_call().await;
    t.on_step(&d, "s1").await;
    for (step, want) in [
        (r#""state":"active""#, "blocked.agent"),
        (
            r#""state":"done","result":{"kind":"done","at":"<-45m>"}"#,
            "blocked.agent",
        ),
        (
            r#""state":"done","result":{"kind":"done","at":"<-5m>"}"#,
            "waiting.held",
        ),
    ] {
        t.plan(&root, step).await;
        assert_eq!(t.state(&d).await, want, "{step}");
    }
    t.on_step(&d, "s2").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
}

/// 관계없는 글·보고·다른 일의 끝으로는 풀리지 않는다.
#[tokio::test]
async fn failed_work_stays_blocked_without_a_record_of_a_takeover() {
    let Some(t) = T::new("on").await else { return };
    let (root, d, w) = t.failed_call().await;
    for (who, meta) in [
        (&t.lead, "{}"),
        (&t.lead, r#"{"objective":"waiting"}"#),
        (&t.lead, r#"{"kind":"report"}"#),
        (&t.human, r#"{"kind":"report"}"#),
        (&t.human, "{}"),
    ] {
        t.post(Some(&root), who, meta).await;
        assert_eq!(t.state(&d).await, "blocked.agent", "{meta}");
    }
    // 같은 스레드의 다른 일이 맡기고 끝났고, 그 일을 낳은 목적도 끝났다.
    let n = t.call_other(&root).await;
    let other = t.work(&root, &n).await;
    t.finish(&n, "reported").await;
    t.close_work(&other, "done", "0").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    // 목적이 멈춰서 닫혔거나, 실패하기 전에 닫혔다.
    t.close_work(&w, "canceled", "0").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    t.close_work(&w, "done", "40 minutes").await;
    assert_eq!(t.state(&d).await, "blocked.agent");
}

/// 한도에 걸린 담당의 일은 그 계획 단계를 보류했거나 끝냈을 때만 막힘이 아니다.
#[tokio::test]
async fn a_quota_wait_is_not_a_block_while_its_step_is_set_aside() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.old_call().await;
    let m = t
        .post(Some(&root), &t.bot, r#"{"wake":{"quotaWait":"quota"}}"#)
        .await;
    t.run("insert into agent_wake (account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 day')", &[&t.bot, &t.channel, &m]).await;
    assert_eq!(t.state(&d).await, "blocked.agent");
    // 맡긴 쪽이 제 예약을 걸거나 「내가 이어서 한다」고 글로만 적은 것은 근거가 아니다.
    let m = t.post(Some(&root), &t.lead, r#"{"wake":{}}"#).await;
    t.run("insert into agent_wake (account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')", &[&t.lead, &t.channel, &m]).await;
    assert_eq!(t.state(&d).await, "blocked.agent");

    let held = r#""state":"active","hold":"h","heldAt":"<-5m>","reviewAt":"<60m>""#;
    t.plan(&root, held).await;
    assert_eq!(t.state(&d).await, "blocked.agent", "위임에 단계가 없다");
    t.on_step(&d, "s1").await;
    assert_eq!(t.state(&d).await, "waiting.held");
    assert_eq!(t.blocks().await, vec![block("agent", 0, Some("moving"))]);
    for (step, want) in [
        (r#""state":"active""#, "blocked.agent"),
        (
            r#""state":"active","hold":"h","heldAt":"<-90m>","reviewAt":"<60m>""#,
            "blocked.agent",
        ),
        (
            r#""state":"active","hold":"h","heldAt":"<-5m>","reviewAt":"<-5m>""#,
            "blocked.agent",
        ),
        (
            r#""state":"done","result":{"kind":"done","at":"<-90m>"}"#,
            "blocked.agent",
        ),
        (
            r#""state":"done","result":{"kind":"done","at":"<-5m>"}"#,
            "waiting.held",
        ),
    ] {
        t.plan(&root, step).await;
        assert_eq!(t.state(&d).await, want, "{step}");
    }
}

/// 검토의 막음은 고치는 사람이 있으면 일이고 없으면 막힘이다. 새 커밋을 올리면 그 막음은 지난 것이다. 머지 거절은 머지돼야 풀린다.
#[tokio::test]
async fn a_review_block_waits_for_nobody() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.call().await;
    let l = t.turn(&root, &d, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    t.finish(&d, "reported").await;
    t.run(
        "insert into review_verdict (repo, pr_number, head_sha, base_ref, base_sha, gate, verdict, reviewer_id) \
         values ('o/r', 7, $1, 'main', $1, 'security', 'block', $2::uuid)",
        &[&sha('a'), &t.lead],
    )
    .await;
    assert_eq!(t.state(&d).await, "working.turn");
    t.end(&l).await;
    assert_eq!(t.state(&d).await, "blocked.review");
    let l = t.turn(&root, &d, Some(("feat/x", 'b'))).await;
    t.end(&l).await;
    t.see(status("OPEN", 'b', "SUCCESS")).await;
    assert_eq!(t.state(&d).await, "waiting.merge");
    t.run(
        "insert into merge_denial (agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at) \
         values ($1::uuid, 'repo:o/r', 7, $2, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 day')",
        &[&t.lead, &sha('b'), &t.channel, &root, &l],
    )
    .await;
    assert_eq!(t.state(&d).await, "blocked.merge");
    pr_link::merged(&t.pool, SCOPE, 7, &sha('b')).await;
    assert!(t.blocks().await.iter().all(|b| b.2.is_some()));
}

/// 같은 커밋을 다른 브랜치에도 올렸으면 어느 위임의 PR 인지 모르니 자리를 열지 않는다. 한 PR 에 위임이 둘이면 가장 새 것 하나에만 적는다.
#[tokio::test]
async fn a_pull_request_belongs_to_one_delegation_on_its_branch() {
    let Some(t) = T::new("on").await else { return };
    let (r1, d1) = t.call().await;
    let (r2, d2) = t.call().await;
    t.turn(&r1, &d1, Some(("feat/x", 'a'))).await;
    t.turn(&r2, &d2, Some(("feat/y", 'a'))).await;
    t.see(status("OPEN", 'a', "FAILURE")).await;
    assert_eq!(t.blocks().await, vec![]);
    // PR 의 브랜치가 앞으로 가면 주인이 드러난다.
    t.turn(&r1, &d1, Some(("feat/x", 'b'))).await;
    t.see(status("OPEN", 'b', "FAILURE")).await;
    let owner = "select delegation_id::text from delegation_block";
    assert_eq!(t.one(owner, &[]).await, d1);
    let d3 = t.call_in(&r1).await;
    t.turn(&r1, &d3, Some(("feat/x", 'c'))).await;
    t.see(status("OPEN", 'c', "FAILURE")).await;
    assert_eq!(t.blocks().await.len(), 1);
    assert_eq!(t.one(owner, &[]).await, d3);
}

/// 두 브랜치의 위임이 한 PR 에 이어진 뒤 push 기록에 없는 head 가 오면(사람의 push·GitHub 의 「Update branch」) 어느 쪽 PR 인지 모른다 —
/// 주인을 정하지 않는다. 브랜치가 하나뿐이면 기록에 없는 head 여도 그 위임의 것이다.
#[tokio::test]
async fn an_unrecorded_head_has_no_owner_when_branches_differ() {
    let Some(t) = T::new("on").await else { return };
    let (r1, d1) = t.call().await;
    let (r2, d2) = t.call().await;
    t.turn(&r1, &d1, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    t.see(status("OPEN", 'e', "FAILURE")).await;
    let owner = "select delegation_id::text from delegation_block";
    assert_eq!(t.one(owner, &[]).await, d1);
    t.see(status("OPEN", 'e', "SUCCESS")).await;
    t.pass(31).await;

    t.turn(&r1, &d1, Some(("feat/x", 'b'))).await;
    t.turn(&r2, &d2, Some(("feat/y", 'b'))).await;
    t.see(status("OPEN", 'b', "SUCCESS")).await;
    assert_eq!(
        t.one("select count(*)::text from delegation_pr", &[]).await,
        "2"
    );
    t.see(status("OPEN", 'f', "FAILURE")).await;
    assert_eq!(t.blocks().await.len(), 1, "새 자리를 열지 않는다");
    // 다시 기록에 있는 head 가 오면 주인이 드러난다.
    t.turn(&r1, &d1, Some(("feat/x", 'c'))).await;
    t.see(status("OPEN", 'c', "FAILURE")).await;
    let open = "select delegation_id::text from delegation_block where cleared_at is null";
    assert_eq!(t.one(open, &[]).await, d1);
}

/// 한 스레드에서 같은 담당에게 넘긴 일이 둘이면 따로 잰다 — 하나는 CI 가 돌고 하나는 말없이 멈췄다.
#[tokio::test]
async fn two_jobs_of_one_agent_in_a_thread_have_their_own_clocks() {
    let Some(t) = T::new("on").await else { return };
    let (root, d1) = t.call().await;
    let d2 = t.call_in(&root).await;
    for d in [&d1, &d2] {
        let other = if *d == d1 { &d2 } else { &d1 };
        t.run("delete from delegation_pr", &[]).await;
        t.run("delete from delegation_block", &[]).await;
        t.run("delete from work_push", &[]).await;
        let l = t.turn(&root, d, Some(("feat/x", 'a'))).await;
        t.see(status("OPEN", 'a', "IN_PROGRESS")).await;
        t.end(&l).await;
        for _ in 0..4 {
            assert_eq!(t.state(other).await, "blocked.agent");
            t.pass(10).await;
        }
        assert_eq!(t.blocks().await, vec![block("agent", 40, None)]);
        let of = "select delegation_id::text from delegation_block";
        assert_eq!(&t.one(of, &[]).await, other);
    }
    // 앞 일이 끝나도 나란히 있던 다른 일이 그 시계를 물려받지 않는다.
    t.finish(&d1, "reported").await;
    t.state(&d1).await;
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    assert_eq!(t.state(&d2).await, "blocked.agent");
    assert_eq!(
        t.blocks().await,
        vec![block("agent", 40, Some("over")), block("agent", 0, None)]
    );
}

/// (칸 이름, 그 칸의 값)
type Column = (&'static str, fn(&ItemRow) -> bool);

/// 나눠 읽는 지금 길은, 한 문장으로 위임·담당마다 다시 찾던 앞 문장과 같은 줄을 같은 차례로 낸다.
#[tokio::test]
async fn reading_in_parts_finds_the_same_rows() {
    let Some(t) = T::new("on").await else { return };
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(include_str!("delegation_stuck_items/mixed.sql"))
        .execute(&mut *tx)
        .await
        .unwrap();
    // 두 문장이 같은 트랜잭션(같은 now())에서 같은 표를 본다.
    let before: Vec<ItemRow> = sqlx::query_as(include_str!("delegation_stuck_items/before.sql"))
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    let now = delegation_stuck::items(&mut tx).await.unwrap();
    assert!(before.len() > 100, "{}", before.len());
    let columns: [Column; 8] = [
        ("open", |r| r.2),
        ("failed", |r| r.3),
        ("live", |r| r.4),
        ("fresh", |r| r.5),
        ("quota", |r| r.6),
        ("booked", |r| r.7),
        ("child", |r| r.8),
        ("card", |r| r.9),
    ];
    for (name, of) in columns {
        let yes = before.iter().filter(|r| of(r)).count();
        assert!(yes > 0 && yes < before.len(), "{name}: {yes}");
    }
    assert!(before.iter().any(|r| !r.2 && !r.3), "PR 만으로 보는 줄");
    assert_eq!(before, now);
}

/// 나눠 읽는 사이에 카드가 답을 받고 의무가 끝나도, 한 번의 훑기는 처음 본 시점의 값만 본다.
#[tokio::test]
async fn one_sweep_reads_one_moment() {
    let Some(t) = T::new("on").await else { return };
    let (root, d) = t.call().await;
    let card = t.post(Some(&root), &t.bot, r#"{"ask":{}}"#).await;
    let mut tx = t
        .pool
        .begin_with(delegation_stuck::LOAD_BEGIN)
        .await
        .unwrap();
    let first = delegation_stuck::items(&mut tx).await.unwrap();
    assert_eq!(first.len(), 1);
    assert!(first[0].2 && first[0].9, "{first:?}");
    t.run(
        "update message set meta = '{\"ask\":{\"answeredWith\":\"x\"}}' where id = $1::uuid",
        &[&card],
    )
    .await;
    let after = delegation_stuck::items(&mut t.pool.acquire().await.unwrap())
        .await
        .unwrap();
    assert!(after[0].2 && !after[0].9, "{after:?}");
    t.run(
        "update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid",
        &[&d],
    )
    .await;
    assert_eq!(delegation_stuck::items(&mut tx).await.unwrap(), first);
}

/// 꺼져 있으면 아무것도 적지 않고, 표가 없어도 PR 기록은 그대로 된다.
#[tokio::test]
async fn off_or_broken_leaves_the_rest_alone() {
    let Some(t) = T::new("off").await else { return };
    let (root, d) = t.call().await;
    t.turn(&root, &d, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "FAILURE")).await;
    assert_eq!(t.state(&d).await, "");
    assert_eq!(t.blocks().await, vec![]);
    assert_eq!(t.one("select count(*)::text from pr_look", &[]).await, "0");
}

#[tokio::test]
async fn a_failed_record_does_not_fail_the_link() {
    let Some(t) = T::new("on").await else { return };
    t.run("drop table pr_look", &[]).await;
    let (root, d) = t.call().await;
    t.turn(&root, &d, Some(("feat/x", 'a'))).await;
    t.see(status("OPEN", 'a', "FAILURE")).await;
    assert_eq!(
        t.one("select checks from delegation_pr", &[]).await,
        "failed"
    );
}

/// 마이그레이션 머리글의 GRANT 가 310 의 표와 `review_verdict` 에 필요한 권한을 다 준다(나머지 표는 앞 묶음이 준다).
#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("on").await else { return };
    let role = format!("ds_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/310_delegation_stuck.sql")
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 2, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "create role {role}; {}",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (table, privilege) in delegation_stuck::PRIVILEGES {
        if ![
            "delegation_block",
            "delegation_state",
            "pr_look",
            "review_verdict",
        ]
        .contains(table)
        {
            continue;
        }
        let ok: bool = sqlx::query_scalar("select has_table_privilege($1, $2, $3)")
            .bind(&role)
            .bind(table)
            .bind(privilege)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(ok, "{privilege} on {table}");
    }
    tx.rollback().await.unwrap();
}
