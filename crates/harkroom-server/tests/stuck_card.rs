//! 30분 막히면 서버가 세우는 카드(313, `core/stuck_card.rs`)를 실제 스키마에서 본다: 30분에 한 장 · 겹치지 않음 · 세우기 직전의 확인 · 받는 사람만
//! 답함 · 「더 기다리기」 한 시간 · 「멈추기」의 권리 · 답 전에 풀림 · 남의 채널에 새지 않음 · 꺼짐.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::pr_watch_status::{Check, Status};
use harkroom_server::core::{ask, delegation_stuck, pr_link, stuck_card};
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgPool};

struct T {
    pool: PgPool,
    /// 처음 요청한 채널과 스레드.
    channel: String,
    root: String,
    human: String,
    other: String,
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

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_PR_LINK", "on");
            std::env::set_var("HARKROOM_DELEGATION_STUCK", "on");
            std::env::set_var("HARKROOM_STUCK_CARD", switch);
        }
        let pool = PgPool::connect(&url).await.unwrap();
        pr_link::enable();
        delegation_stuck::enable();
        stuck_card::enable(pool.clone());
        let mut t = T {
            pool,
            channel: String::new(),
            root: String::new(),
            human: String::new(),
            other: String::new(),
            lead: String::new(),
            bot: String::new(),
            operator: String::new(),
        };
        let person = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
        let agent = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
        t.human = t.one(person, &["sc-human"]).await;
        t.other = t.one(person, &["sc-other"]).await;
        t.lead = t.one(agent, &["sc-lead"]).await;
        t.bot = t.one(agent, &["sc-bot"]).await;
        t.channel = t.channel("sc", "public").await;
        t.operator = t.one("insert into operator(name, owner_account_id, token_hash) values ('sc-op', $1::uuid, 'x') returning id::text", &[&t.human]).await;
        // 저장소 허가는 담당의 소유자가 준다 — 요청한 사람도 다른 사람도 아닌 이라, 멈출 권리와 섞이지 않는다.
        let owner = t.one(person, &["sc-owner"]).await;
        t.run(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&t.bot, &owner],
        )
        .await;
        t.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at) \
             values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '1 day')",
            &[&t.bot, &owner],
        )
        .await;
        t.root = t.post(&t.channel, None, &t.human, "{}").await;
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

    async fn channel(&self, name: &str, visibility: &str) -> String {
        self.one("insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text", &[name, visibility, &self.human]).await
    }

    async fn join(&self, channel: &str, who: &str) {
        self.run(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[channel, who],
        )
        .await;
    }

    async fn post(&self, channel: &str, root: Option<&str>, author: &str, meta: &str) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb) returning id::text",
        )
        .bind(channel)
        .bind(root)
        .bind(author)
        .bind(meta)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `channel` 의 새 작업 스레드에서 lead 가 bot 에게 넘긴 일. 요청은 `self.root` 에서 `human` 이 했다. (작업 스레드, 위임)
    async fn call(&self, channel: &str) -> (String, String) {
        let thread = self.post(channel, None, &self.lead, "{}").await;
        let m = self.post(channel, Some(&thread), &self.lead, "{}").await;
        let d = self
            .one(
                "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                   origin_channel_id, origin_root_id, origin_requester_id) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5::uuid, $6::uuid, $7::uuid) returning id::text",
                &[&m, &self.lead, channel, &thread, &self.channel, &self.root, &self.human],
            )
            .await;
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, &self.bot]).await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        (thread, d)
    }

    /// 담당의 턴 하나 — `feat/x` 에 올려 위임에 잇는다. 턴은 도는 채로 둔다.
    async fn push(&self, channel: &str, thread: &str, d: &str, head: char) -> String {
        let cause = self.post(channel, Some(thread), &self.lead, "{}").await;
        let lease = self
            .one(
                "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
                 values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 day') returning id::text",
                &[&self.bot, &self.operator, &cause, channel, thread],
            )
            .await;
        self.run(
            "with p as (insert into work_push (lease_id, agent_account_id, scope, branch, head_sha) \
               values ($1::uuid, $2::uuid, 'repo:o/r', 'feat/x', $3) returning id) \
             insert into delegation_push (push_id, delegation_id, via) select id, $4::uuid, 'lease' from p",
            &[&lease, &self.bot, &sha(head), d],
        )
        .await;
        lease
    }

    /// 체크가 실패한 PR 이 달린 일. (작업 스레드, 위임)
    async fn failing(&self, channel: &str) -> (String, String) {
        let (thread, d) = self.call(channel).await;
        self.push(channel, &thread, &d, 'a').await;
        self.see(status("OPEN", 'a', "FAILURE")).await;
        (thread, d)
    }

    async fn see(&self, s: Status) {
        pr_link::seen(&self.pool, "o/r", 7, &s).await;
    }

    /// `minutes` 분이 지난 것으로 만든다.
    async fn pass(&self, minutes: i32) {
        let by = format!("make_interval(mins => {minutes})");
        for sql in [
            format!(
                "update delegation_block set first_at = first_at - {by}, blocked_since = blocked_since - {by}, cleared_at = cleared_at - {by}"
            ),
            format!(
                "update delegation_state set since = since - {by}, run_since = run_since - {by}, until_at = until_at - {by}"
            ),
            format!(
                "update delegation_card set ask_again_at = ask_again_at - {by}, raised_at = raised_at - {by}"
            ),
        ] {
            sqlx::query(AssertSqlSafe(sql))
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn sweep(&self) {
        delegation_stuck::sweep(&self.pool).await.unwrap();
        stuck_card::sweep(&self.pool).await.unwrap();
    }

    /// 선 카드들 — (글 id, meta), 선 순서.
    async fn cards(&self) -> Vec<(String, Value)> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "select id::text, meta::text from message where meta ? 'stuckCard' order by created_at",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(id, m)| (id, serde_json::from_str(&m).unwrap()))
            .collect()
    }

    async fn cards_closed(&self, id: &str) -> bool {
        sqlx::query_scalar(
            "select meta->'ask'->>'closedAt' is not null from message where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn count(&self) -> usize {
        self.sweep().await;
        self.cards().await.len()
    }

    async fn answer(&self, card: &str, who: &str, option: &str) -> bool {
        let mut tx = self.pool.begin().await.unwrap();
        let ok = ask::answer_with_option(&self.pool, &mut tx, card, who, option)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        ok
    }

    async fn close(&self, card: &str, who: &str) -> bool {
        let mut tx = self.pool.begin().await.unwrap();
        let ok = ask::decline_card(&self.pool, &mut tx, card, who)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        ok
    }

    /// 받은 알림과 깨움 — 에이전트의 깨움은 `wake` 에만 남는다.
    async fn inbox(&self, who: &str) -> i64 {
        sqlx::query_scalar(
            "select (select count(*) from inbox where account_id = $1::uuid) \
               + (select count(*) from wake where account_id = $1::uuid and state <> 'canceled')",
        )
        .bind(who)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn outcome(&self, d: &str) -> Option<String> {
        sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(d)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 이 위임을 `who` 가 시킨 것으로 적는다.
    async fn asked_by(&self, d: &str, who: &str) {
        self.run(
            "update message set principal_account_id = $2::uuid, shadow_principal_id = $2::uuid \
              where id = (select message_id from team_delegation where id = $1::uuid)",
            &[d, who],
        )
        .await;
    }
}

fn options(meta: &Value) -> Vec<&str> {
    meta["ask"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect()
}

/// 30분에 처음 요청한 스레드에 한 장. 담당까지 멈춰 막힌 곳이 둘이 돼도, 여러 번 훑어도 한 장이다.
#[tokio::test]
async fn one_card_at_thirty_minutes_where_the_person_asked() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("sc-work", "public").await;
    let (thread, _) = t.failing(&work).await;
    t.pass(29).await;
    assert_eq!(t.count().await, 0);
    t.pass(2).await;
    assert_eq!(t.count().await, 1);
    let (id, meta) = t.cards().await.remove(0);
    let at = t.one("select channel_id::text || ' ' || thread_root_id::text || ' ' || author_id::text from message where id = $1::uuid", &[&id]).await;
    assert_eq!(at, format!("{} {} {}", t.channel, t.root, t.lead));
    assert_eq!(
        meta["ask"]["to"],
        serde_json::json!({ "kind": "account", "accountId": t.human }),
        "요청한 사람 한 명 앞으로 선다"
    );
    let lane = t
        .one("select lane from message where id = $1::uuid", &[&id])
        .await;
    assert_eq!(lane, "human");
    let mark = &meta["stuckCard"];
    assert_eq!(
        (mark["stage"].as_str(), mark["minutes"].as_i64()),
        (Some("checks"), Some(31))
    );
    assert_eq!(
        (mark["pr"]["number"].as_i64(), mark["threadId"].as_str()),
        (Some(7), Some(thread.as_str()))
    );
    assert_eq!(
        options(&meta),
        ["wait", "detour"],
        "멈출 권리가 없으면 단추도 없다"
    );

    t.run("update secret_turn_lease set ended_at = now()", &[])
        .await;
    t.sweep().await;
    t.pass(40).await;
    assert_eq!(t.count().await, 1);
    assert_eq!(t.count().await, 1);
    let blocked = t
        .one(
            "select state from delegation_state where until_at is null",
            &[],
        )
        .await;
    assert_eq!(blocked, "blocked", "이 카드는 막힘 기록을 바꾸지 않는다");
}

/// 「더 기다리기」는 아무도 깨우지 않고 한 시간 뒤 다시 묻는다. 「돌아가는 방법」은 카드의 에이전트를 깨운다. 받는 사람만 답한다.
#[tokio::test]
async fn waiting_asks_again_after_an_hour() {
    let Some(t) = T::new("on").await else { return };
    let (_, d) = t.failing(&t.channel).await;
    t.asked_by(&d, &t.other).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 1);
    let (first, _) = t.cards().await.remove(0);
    let before = t.inbox(&t.lead).await;
    assert!(!t.answer(&first, &t.other, "wait").await, "다른 사람의 답");
    assert!(
        !t.answer(&first, &t.human, "stop").await,
        "권리 없는 멈추기"
    );
    assert!(t.answer(&first, &t.human, "wait").await);
    assert_eq!(t.inbox(&t.lead).await, before);
    t.pass(59).await;
    assert_eq!(t.count().await, 1);
    t.pass(2).await;
    assert_eq!(t.count().await, 2);
    let (second, meta) = t.cards().await.remove(1);
    assert_eq!(meta["stuckCard"]["again"], true);

    assert!(t.answer(&second, &t.human, "detour").await);
    assert_eq!(t.inbox(&t.lead).await, before + 1);
    t.pass(29).await;
    assert_eq!(t.count().await, 2);
    t.pass(2).await;
    assert_eq!(t.count().await, 3);
    // 「답하지 않기」 — 같은 막힘으로는 더 묻지 않는다.
    let (third, _) = t.cards().await.remove(2);
    let woken = t.inbox(&t.lead).await;
    assert!(!t.close(&third, &t.other).await, "다른 사람의 닫기");
    assert!(t.close(&third, &t.human).await);
    assert_eq!(t.inbox(&t.lead).await, woken);
    t.sweep().await;
    t.pass(600).await;
    assert_eq!(t.count().await, 3);
}

/// 세우기 직전의 확인 — 하나라도 어긋나면 서지 않고, 되돌리면 선다.
#[tokio::test]
async fn nothing_is_raised_when_the_last_look_fails() {
    let Some(t) = T::new("on").await else { return };
    t.failing(&t.channel).await;
    t.pass(31).await;
    for (what, off, back) in [
        (
            "요청한 사람을 모름",
            "update team_delegation set origin_requester_id = null",
            "update team_delegation set origin_requester_id = (select id from account where handle = 'sc-human')",
        ),
        (
            "지워진 스레드",
            "update message set deleted_at = now() where thread_root_id is null and author_id = (select id from account where handle = 'sc-human')",
            "update message set deleted_at = null",
        ),
        (
            "보관된 채널",
            "update channel set archived_at = now()",
            "update channel set archived_at = null",
        ),
        (
            "나간 사람",
            "update channel set visibility = 'private'",
            "update channel set visibility = 'public'",
        ),
        (
            "지워진 사람",
            "update account set deleted_at = now() where handle = 'sc-human'",
            "update account set deleted_at = null",
        ),
        (
            "저장소 허가",
            "update account_grant set expires_at = now() - interval '1 hour'",
            "update account_grant set expires_at = now() + interval '1 hour'",
        ),
        (
            "사람 앞 다른 카드",
            "update message set meta = '{\"ask\":{}}' where thread_root_id is not null and author_id = (select id from account where handle = 'sc-lead')",
            "update message set meta = '{}' where meta ? 'ask'",
        ),
    ] {
        t.run(off, &[]).await;
        assert_eq!(t.count().await, 0, "{what}");
        t.run(back, &[]).await;
    }
    assert_eq!(t.count().await, 1);
}

/// 막음 판정의 head 가 지금 head 와 다르면 「검토에서 막힘」 카드는 서지 않는다.
#[tokio::test]
async fn a_verdict_on_an_old_head_raises_no_card() {
    let Some(t) = T::new("on").await else { return };
    let (_, d) = t.failing(&t.channel).await;
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    // 검토의 자리가 열린 채 남아 있지만 막음 판정은 없다(주인이 비었던 동안 남은 줄과 같다).
    t.run(
        "insert into delegation_block (delegation_id, place, stage, why, blocked_since) \
         values ($1::uuid, 'pr:o/r#7:review', 'review', null, now() - interval '40 minutes')",
        &[&d],
    )
    .await;
    stuck_card::sweep(&t.pool).await.unwrap();
    assert_eq!(t.cards().await.len(), 0);
}

/// 답하기 전에 풀리면 카드가 닫히고 한 줄이 선다. 아무도 깨우지 않는다.
#[tokio::test]
async fn a_cleared_block_closes_the_card_with_one_line() {
    let Some(t) = T::new("on").await else { return };
    t.failing(&t.channel).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 1);
    let before = (t.inbox(&t.human).await, t.inbox(&t.lead).await);
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    t.sweep().await;
    t.sweep().await;
    let (card, meta) = t.cards().await.remove(0);
    assert_eq!(meta["ask"]["closedReason"], "expired");
    assert_eq!(meta["stuckCard"]["ended"], "resolved");
    let lines = t
        .one(
            "select count(*)::text from message where meta->'stuckResolved'->>'cardId' = $1",
            &[&card],
        )
        .await;
    assert_eq!(lines, "1");
    assert_eq!((t.inbox(&t.human).await, t.inbox(&t.lead).await), before);
    assert!(!t.answer(&card, &t.human, "wait").await, "닫힌 카드");
}

/// PR 이 닫히면 줄 없이 조용히 닫힌다.
#[tokio::test]
async fn a_finished_pull_request_closes_the_card_quietly() {
    let Some(t) = T::new("on").await else { return };
    t.failing(&t.channel).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 1);
    t.see(status("CLOSED", 'a', "FAILURE")).await;
    t.sweep().await;
    assert_eq!(t.cards().await[0].1["stuckCard"]["ended"], "over");
    let lines = t
        .one(
            "select count(*)::text from message where meta ? 'stuckResolved'",
            &[],
        )
        .await;
    assert_eq!(lines, "0");
}

/// 그 사람이 시킨 일이면 「멈추기」가 실리고, 누르면 위임이 닫히고 다시 묻지 않는다. 누르기 전에 권리가 사라지면 거절된다.
#[tokio::test]
async fn stop_needs_the_right_both_times_and_closes_the_work() {
    let Some(t) = T::new("on").await else { return };
    let (_, d) = t.failing(&t.channel).await;
    t.asked_by(&d, &t.human).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 1);
    let (card, meta) = t.cards().await.remove(0);
    assert_eq!(options(&meta), ["wait", "detour", "stop"]);
    t.asked_by(&d, &t.other).await;
    assert!(!t.answer(&card, &t.human, "stop").await);
    assert_eq!(t.outcome(&d).await, None);
    t.asked_by(&d, &t.human).await;
    assert!(t.answer(&card, &t.human, "stop").await);
    stuck_card::run_stops(&t.pool).await.unwrap();
    assert_eq!(t.outcome(&d).await.as_deref(), Some("canceled"));
    t.pass(600).await;
    assert_eq!(t.count().await, 1);
}

/// 작업 채널을 못 보는 사람이 있을 수 있는 채널에는 PR 과 작업 스레드를 싣지 않는다. 그 사람 자신이 못 보면 세우지 않는다.
#[tokio::test]
async fn a_private_work_channel_does_not_leak() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("sc-private", "private").await;
    for who in [&t.lead, &t.bot] {
        t.join(&work, who).await;
    }
    let (thread, _) = t.failing(&work).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 0);
    t.join(&work, &t.human).await;
    assert_eq!(t.count().await, 1);
    let all = t
        .one(
            "select body || meta::text from message where meta ? 'stuckCard'",
            &[],
        )
        .await;
    assert!(!all.contains("o/r") && !all.contains(&thread), "{all}");
}

/// 이 카드는 받는 사람의 답이나 닫기로만 끝난다 — 카드 세운 에이전트의 새 카드·카드 링크를 적은 글·묶음 줄 닫기로는 닫히지 않고, 에이전트가
/// 새 카드를 세우는 것도 막지 않는다. 표지를 떼면 같은 부름이 닫는다.
#[tokio::test]
async fn only_the_person_ends_the_card() {
    use harkroom_server::core::ask_bundle_resolve::{Resolved, resolve};
    use harkroom_server::core::ask_reply_close::close_by_reply;
    use harkroom_server::core::mcp::message_ask::{OPEN_CARD_SQL, SUPERSEDE_ASK_SQL};
    let Some(t) = T::new("on").await else { return };
    t.failing(&t.channel).await;
    t.pass(31).await;
    assert_eq!(t.count().await, 1);
    let (card, meta) = t.cards().await.remove(0);
    let bundle_meta = serde_json::json!({ "kind": "askBundle",
        "askBundle": { "items": [{ "rootId": card, "options": [] }] } })
    .to_string();
    let bundle = t
        .post(&t.channel, Some(&t.root), &t.lead, &bundle_meta)
        .await;
    let link = format!("harkroom://message/{card} 봤어요");
    let woken = t.inbox(&t.lead).await;

    // 길 하나씩 — 카드가 닫혔나.
    let replaced = async || {
        let id: Option<String> = sqlx::query_scalar(SUPERSEDE_ASK_SQL)
            .bind(&card)
            .bind(&bundle)
            .bind(&t.lead)
            .fetch_optional(&t.pool)
            .await
            .unwrap();
        id.is_some()
    };
    let linked = async |who: &str| {
        let reply = t.post(&t.channel, Some(&t.root), who, "{}").await;
        let seq: i64 = sqlx::query_scalar("select seq::bigint from message where id = $1::uuid")
            .bind(&reply)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        let mut conn = t.pool.acquire().await.unwrap();
        close_by_reply(&mut conn, &t.root, &t.channel, seq, who, &reply, &link)
            .await
            .unwrap();
        t.cards_closed(&card).await
    };
    let bundled = async |who: &str| {
        let reply = t.post(&t.channel, Some(&t.root), who, "{}").await;
        resolve(&t.pool, &t.pool, &t.lead, &bundle, &card, &reply, None)
            .await
            .unwrap()
    };
    let open = async || -> Vec<String> {
        sqlx::query_scalar(OPEN_CARD_SQL)
            .bind(&t.lead)
            .bind(&t.channel)
            .bind(&t.root)
            .fetch_all(&t.pool)
            .await
            .unwrap()
    };
    let set = async |m: &Value| {
        t.run(
            "update message set meta = $2::jsonb where id = $1::uuid",
            &[&card, &m.to_string()],
        )
        .await;
    };

    // 받는 사람 칸이 「사람 누구나」여도 같다.
    let mut anyone = meta.clone();
    anyone["ask"]["to"] = serde_json::json!({ "kind": "human" });
    for m in [&meta, &anyone] {
        set(m).await;
        assert!(!replaced().await, "새 카드로 대신하기");
        for who in [&t.other, &t.human] {
            assert!(!linked(who).await, "카드 링크를 적은 글");
            assert!(
                matches!(bundled(who).await, Resolved::Refused("bundle_item_stuck")),
                "묶음 줄 닫기"
            );
        }
        assert_eq!(open().await, Vec::<String>::new(), "열린 카드 세기");
        assert!(!t.cards_closed(&card).await);
    }
    assert_eq!(t.inbox(&t.lead).await, woken);

    // 표지가 없는 보통 카드라면 네 길이 모두 닿는다.
    let mut plain = anyone.clone();
    plain.as_object_mut().unwrap().remove("stuckCard");
    set(&plain).await;
    assert_eq!(open().await, vec![card.clone()]);
    assert!(replaced().await);
    set(&plain).await;
    assert!(linked(&t.other).await);
    set(&plain).await;
    assert!(matches!(bundled(&t.other).await, Resolved::Bundle(_)));

    set(&meta).await;
    assert!(t.close(&card, &t.human).await, "받는 사람의 닫기");
}

/// 꺼져 있으면 아무것도 서지 않는다.
#[tokio::test]
async fn off_raises_nothing() {
    let Some(t) = T::new("off").await else { return };
    t.failing(&t.channel).await;
    t.pass(600).await;
    assert_eq!(t.count().await, 0);
}

/// 쓰기 권한은 `main.rs` 가 켜기 전에 보는 것만 가진 역할로도(읽기는 `db-test-runner.sh` 의 쓰기 역할과 같이 전부) 세우기·풀림·멈추기가 다 된다.
#[tokio::test]
async fn the_checked_privileges_are_enough() {
    use harkroom_server::core as c;
    let Some(mut t) = T::new("on").await else {
        return;
    };
    let owner = t.pool.clone();
    let role = format!("sc_rw_{}", t.lead.replace('-', ""));
    let mut sql = format!(
        "create role {role} nosuperuser login password 'x'; grant usage on schema public to {role}; grant pg_read_all_data to {role}; grant usage on all sequences in schema public to {role};"
    );
    for (at, privilege) in [
        c::stuck_card::PRIVILEGES,
        c::delegation_stuck::PRIVILEGES,
        c::msg_post::MESSAGE_POST_PRIVILEGES,
        c::permission_card::LINK_PUSH_PRIVILEGES,
        c::ask::ASK_PRIVILEGES,
        c::turn_settle::SETTLE_CANCEL_PRIVILEGES,
        c::cancel_down::CANCEL_DOWN_PRIVILEGES,
        // 서버가 뜨려면 늘 있어야 하는 것.
        c::wake_write::WAKE_WRITE_PRIVILEGES,
        c::wake_only::WAKE_ONLY_WRITE_PRIVILEGES,
        c::wake_only::WAKE_ONLY_ON_PRIVILEGES,
    ]
    .concat()
    {
        sql += &match at.split_once('.') {
            Some((table, column)) => format!("grant {privilege} ({column}) on {table} to {role};"),
            None => format!("grant {privilege} on {at} to {role};"),
        };
    }
    sqlx::raw_sql(AssertSqlSafe(sql))
        .execute(&owner)
        .await
        .unwrap();
    let options = (*owner.connect_options())
        .clone()
        .username(&role)
        .password("x");
    let narrow = PgPool::connect_with(options).await.unwrap();

    let (_, d) = t.failing(&t.channel).await;
    t.asked_by(&d, &t.human).await;
    t.pass(31).await;
    delegation_stuck::sweep(&owner).await.unwrap();
    stuck_card::sweep(&narrow).await.unwrap();
    assert_eq!(t.cards().await.len(), 1);
    t.see(status("OPEN", 'a', "SUCCESS")).await;
    stuck_card::sweep(&narrow).await.unwrap();
    assert_eq!(t.cards().await[0].1["stuckCard"]["ended"], "resolved");

    t.pass(60).await;
    t.see(status("OPEN", 'a', "FAILURE")).await;
    t.pass(31).await;
    stuck_card::sweep(&narrow).await.unwrap();
    let (card, _) = t.cards().await.remove(1);
    t.pool = narrow.clone();
    assert!(t.answer(&card, &t.human, "stop").await);
    stuck_card::run_stops(&narrow).await.unwrap();
    t.pool = owner;
    assert_eq!(t.outcome(&d).await.as_deref(), Some("canceled"));
}
