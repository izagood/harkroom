//! 서버가 대신 쓰는 끝 글과 조용할 때 한 줄(317, `core/report_post.rs`)을 실제 스키마에서 본다: 넘긴 에이전트가 알리지 않은 소식에 한 번만 ·
//! 처음 요청한 스레드에 · 쓰기 직전의 확인 · 못 보는 채널의 글은 싣지 않음 · 조용하고 도는 일에만 한 줄.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다 프로세스를 따로 띄운다.
use harkroom_server::auth::Account;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{delegation_stuck, mcp, report_fields, report_post, wake_origin};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

struct T {
    pool: PgPool,
    channel: String,
    root: String,
    work: String,
    human: String,
    lead: String,
    bot: String,
}

impl T {
    async fn new(end: &str, quiet: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_END_NOTE", end);
            std::env::set_var("HARKROOM_QUIET_LINE", quiet);
            std::env::set_var("HARKROOM_DELEGATION_STUCK", "on");
            std::env::set_var("HARKROOM_REPORT_FIELDS", "on");
            std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
        }
        let pool = PgPool::connect(&url).await.unwrap();
        delegation_stuck::enable();
        report_fields::enable();
        report_post::enable(pool.clone());
        wake_origin::enable();
        let mut t = T {
            pool,
            channel: String::new(),
            root: String::new(),
            work: String::new(),
            human: String::new(),
            lead: String::new(),
            bot: String::new(),
        };
        let person = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
        let agent = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
        t.human = t.one(person, &["rp-human"]).await;
        t.lead = t.one(agent, &["rp-lead"]).await;
        t.bot = t.one(agent, &["rp-bot"]).await;
        t.run(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&t.bot, &t.human],
        )
        .await;
        t.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at) \
             values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '1 day')",
            &[&t.bot, &t.human],
        )
        .await;
        t.run("insert into session(token_hash, account_id, expires_at) values ('rp-sess', $1::uuid, now() + interval '1 day')", &[&t.human]).await;
        t.run("insert into push_device(account_id, session_token_hash, platform, apns_env, token, prefs) \
               values ($1::uuid, 'rp-sess', 'ios', 'sandbox', repeat('a', 64), '{}')", &[&t.human]).await;
        let channel = "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text";
        t.channel = t.one(channel, &["rp-ask", &t.human]).await;
        t.work = t.one(channel, &["rp-work", &t.human]).await;
        t.root = t.post(&t.channel, None, &t.human, "부탁", json!({})).await;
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

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn post(
        &self,
        channel: &str,
        root: Option<&str>,
        who: &str,
        body: &str,
        meta: Value,
    ) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, lane) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, 'user', $5::jsonb, 'human') returning id::text",
        )
        .bind(channel)
        .bind(root)
        .bind(who)
        .bind(body)
        .bind(meta.to_string())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 작업 채널의 새 스레드에서 `from` 이 `to` 에게 넘긴 일. (작업 스레드, 위임)
    async fn hand(&self, from: &str, to: &str, parent: Option<&str>) -> (String, String) {
        let thread = self.post(&self.work, None, from, "일", json!({})).await;
        let d = self.hand_in(&thread, from, to, parent).await;
        (thread, d)
    }

    async fn hand_in(&self, thread: &str, from: &str, to: &str, parent: Option<&str>) -> String {
        let m = self
            .post(&self.work, Some(thread), from, "일", json!({}))
            .await;
        let d: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, origin_channel_id, origin_root_id, origin_requester_id, parent_delegation_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7::uuid, $8::uuid) returning id::text")
            .bind(&m).bind(from).bind(&self.work).bind(thread).bind(&self.channel).bind(&self.root).bind(&self.human).bind(parent)
            .fetch_one(&self.pool).await.unwrap();
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, to]).await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        d
    }

    async fn pr(&self, d: &str, number: i32, state: &str) {
        sqlx::query("insert into delegation_pr(delegation_id, agent_account_id, scope, number, branch, head_sha, state, checks, ended_at) \
                     values ($1::uuid, $2::uuid, 'repo:o/r', $3, 'b' || $3, repeat('a', 40), $4, 'passed', case when $4 <> 'open' then now() end)")
            .bind(d).bind(&self.bot).bind(number).bind(state).execute(&self.pool).await.unwrap();
    }

    /// `minutes` 분 전에 난 소식.
    async fn news(&self, d: &str, kind: &str, subject: &str, minutes: i32) -> String {
        sqlx::query_scalar("insert into report_news(delegation_id, kind, subject, created_at) \
                            values ($1::uuid, $2, $3, now() - make_interval(mins => $4)) returning id::text")
            .bind(d).bind(kind).bind(subject).bind(minutes).fetch_one(&self.pool).await.unwrap()
    }

    async fn merged(&self, d: &str, number: i32, minutes: i32) -> String {
        self.pr(d, number, "merged").await;
        self.news(d, "pr_merged", &format!("o/r#{number}"), minutes)
            .await
    }

    /// 담당의 보고 — 그 스레드의 열린 의무를 닫는다.
    async fn report(&self, thread: &str, body: &str, report: Value) {
        let m = self
            .post(
                &self.work,
                Some(thread),
                &self.bot,
                body,
                json!({ "kind": "report", "report": report }),
            )
            .await;
        self.run(
            "update team_delegation_item i set outcome = 'reported', closed_at = now(), closed_by_message_id = $1::uuid \
               from team_delegation d where d.id = i.delegation_id and d.thread_root_id = $2::uuid and i.outcome is null",
            &[&m, thread],
        )
        .await;
    }

    /// `who` 의 턴이 `thread` 에서 돈다.
    async fn turn(&self, who: &str, thread: &str) {
        let op = self.one("insert into operator(name, owner_account_id, token_hash) values ('rp-op', $1::uuid, 'x') returning id::text", &[&self.human]).await;
        self.run(
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
             select 'h', $1::uuid, $2::uuid, m.id, m.channel_id, m.id, now() + interval '1 hour' from message m where m.id = $3::uuid",
            &[who, &op, thread],
        )
        .await;
    }

    async fn tell(&self, news: &str, message: &str) {
        self.run(
            "update report_news set told_message_id = $2::uuid, told_at = now() where id = $1::uuid",
            &[news, message],
        )
        .await;
    }

    async fn once(&self) {
        report_post::sweep(&self.pool).await.unwrap();
    }

    /// 넘긴 에이전트를 깨운 지 6분이 지났다.
    async fn waited(&self) {
        self.run(
            "update report_nudge set created_at = created_at - interval '6 minutes'",
            &[],
        )
        .await;
    }

    /// 먼저 깨우고, 알리지 않은 채 기다릴 시간이 지나 다시 훑는다.
    async fn sweep(&self) {
        self.once().await;
        self.waited().await;
        self.once().await;
    }

    /// 선 글들 — (단계, 본문).
    async fn notes(&self) -> Vec<(String, String)> {
        self.sweep().await;
        self.sweep().await;
        sqlx::query_as(
            "select meta->'endNote'->>'stage', body from message where meta ? 'endNote' \
                and thread_root_id = $1::uuid and author_id = $2::uuid order by seq",
        )
        .bind(&self.root)
        .bind(&self.lead)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn outcomes(&self) -> Vec<(String, String, bool)> {
        sqlx::query_as("select stage, outcome, untagged from report_post order by created_at")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

/// (b) 작업 스레드에만 알렸거나 아무 말도 없으면 10분 뒤 한 번. 담당의 보고가 칸으로 옮겨지고 폰이 한 번 울린다.
#[tokio::test]
async fn an_untold_merge_gets_one_note_after_ten_minutes() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(&thread, "고쳤습니다\n둘째 줄", json!({ "checks": ["시험 3개", "a", "b", "c", "d"], "result": "로그인 오류를 고침", "unverified": ["실기기"], "remaining": ["문서"], "process": "까닭은 이렇다" })).await;
    let n = t.merged(&d, 7, 9).await;
    assert!(t.notes().await.is_empty(), "10분 전");
    t.run(
        "update report_news set created_at = now() - interval '11 minutes'",
        &[],
    )
    .await;
    let m = t
        .post(&t.work, Some(&thread), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;

    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "merged");
    for part in [
        "**결과**\n- 로그인 오류를 고침\n",
        "PR [o/r#7](https://github.com/o/r/pull/7) 머지됨",
        "- 외 1개",
        "CI 통과",
        "시험 3개",
        "**확인하지 못한 것**\n- 실기기",
        "- 문서",
        "까닭은 이렇다",
    ] {
        assert!(notes[0].1.contains(part), "{part}: {}", notes[0].1);
    }
    assert!(!notes[0].1.contains("둘째 줄") && !notes[0].1.contains("적지 않은 것"));
    assert_eq!(t.count("select count(*) from push_job").await, 1);
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "posted".into(), false)]
    );
}

/// (a)(c)(d) 처음 요청한 스레드의 글에 번호를 달았으면 쓰지 않고, 그 판단을 적어 두지도 않는다 — 그 글을 지우면 쓴다.
#[tokio::test]
async fn a_told_merge_gets_no_note_until_the_post_is_deleted() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    assert!(t.notes().await.is_empty());
    assert!(t.outcomes().await.is_empty());
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(t.notes().await.len(), 1);
}

/// 머지를 알렸어도 쓸 수 있게 된 소식은 따로다.
#[tokio::test]
async fn a_told_merge_still_gets_the_second_note() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    t.news(&d, "pr_usable", "o/r#7", 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "usable");
}

/// 다른 사람이 쓴 글·다른 사람이 시킨 턴의 글·작업 칸의 글·일을 넘기기 전의 글이면 생략하지 않는다.
#[tokio::test]
async fn a_post_that_is_no_answer_to_the_person_does_not_count() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let other = t.one("insert into account(handle, display_name, kind, login_id) values ('rp-other', 'o', 'human', 'rp-other') returning id::text", &[]).await;
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    for column in [
        "principal_account_id = $2::uuid",
        "shadow_principal_id = $2::uuid",
        "author_id = $2::uuid",
        "lane = 'work', author_id = (select id from account where handle = 'rp-lead' and $2 <> '')",
        "created_at = now() - interval '1 day', author_id = (select id from account where handle = 'rp-lead' and $2 <> '')",
    ] {
        // 시킨 사람이 처음 요청한 사람이면 알린 글이다.
        t.run("update message set principal_account_id = $2::uuid, shadow_principal_id = $2::uuid where id = $1::uuid", &[&m, &t.human]).await;
        assert!(t.notes().await.is_empty(), "{column}");
        sqlx::query(AssertSqlSafe(format!(
            "update message set {column} where id = $1::uuid"
        )))
        .bind(&m)
        .bind(&other)
        .execute(&t.pool)
        .await
        .unwrap();
        assert_eq!(t.notes().await.len(), 1, "{column}");
        t.run("delete from report_post", &[]).await;
        t.run("delete from push_job", &[]).await;
        t.run(
            "update message set deleted_at = now(), meta = '{}' where meta ? 'endNote'",
            &[],
        )
        .await;
        t.run("update message set author_id = $2::uuid, lane = 'human', created_at = now() where id = $1::uuid", &[&m, &t.lead]).await;
    }
}

/// 에이전트의 글이 소식 줄을 쥔 채 커밋 전이면 서버는 기다렸다가 다시 보고, 쓰지 않는다.
#[tokio::test]
async fn the_server_waits_for_a_post_in_flight() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::query(
        "update report_news set told_message_id = $2::uuid, told_at = now() where id = $1::uuid",
    )
    .bind(&n)
    .bind(&m)
    .execute(&mut *tx)
    .await
    .unwrap();
    let pool = t.pool.clone();
    let sweep = tokio::spawn(async move { report_post::sweep(&pool).await.unwrap() });
    // 서버의 글이 소식 줄에서 기다릴 때까지.
    for _ in 0..100 {
        if t.count("select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'").await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(!sweep.is_finished());
    tx.commit().await.unwrap();
    sweep.await.unwrap();
    assert!(t.notes().await.is_empty());
}

/// 에이전트의 글과 서버의 끝 글이 겹쳐도 교착이 없고, 에이전트가 먼저 알린 소식을 서버가 또 쓰지 않는다.
#[tokio::test]
async fn a_post_and_a_note_at_once_neither_deadlock_nor_repeat() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let st = PostState {
        read: t.pool.clone(),
        write: t.pool.clone(),
        implicit_ok: true,
    };
    let lead = Account {
        id: t.lead.clone(),
        handle: "rp-lead".into(),
        display_name: "rp-lead".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    for number in 1..=12 {
        let (_, d) = t.hand(&t.lead, &t.bot, None).await;
        let n = t.merged(&d, number, 11).await;
        let args = json!({ "channelId": t.channel, "threadRootId": t.root, "body": "머지됨", "news": [n] });
        let post = async {
            tokio::time::sleep(std::time::Duration::from_millis(number as u64 * 2)).await;
            mcp::msg_post::answer(&st, &lead, &args, None, None, false).await
        };
        let (out, ()) = tokio::join!(post, t.sweep());
        assert!(!out.unwrap().contains("\\\"error\\\""), "{number}");
    }
    t.sweep().await;
    assert_eq!(t.count("select count(*) from report_news n where not exists (select 1 from report_post_news x where x.news_id = n.id) and n.told_message_id is null").await, 0);
    let after = "select count(*) from report_news n join report_post_news x on x.news_id = n.id join report_post p on p.id = x.post_id \
        join message s on s.id = p.message_id join message a on a.id = n.told_message_id where s.seq > a.seq";
    assert_eq!(
        t.count(after).await,
        0,
        "에이전트가 알린 뒤에 서버가 또 썼다"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert_eq!(
        t.count("select deadlocks from pg_stat_database where datname = current_database()")
            .await,
        0
    );
}

/// 번호 없이 알린 글은 알린 것으로 치지 않고, 건수로 남는다.
#[tokio::test]
async fn an_untagged_post_is_counted_and_the_note_still_goes_up() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    t.post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    assert_eq!(t.notes().await.len(), 1);
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "posted".into(), true)]
    );
}

/// PR 이 여럿이면(다시 넘긴 일의 것까지) 모두 머지됐을 때 한 번, 모두 쓸 수 있게 됐을 때 한 번.
#[tokio::test]
async fn several_pull_requests_make_one_note_each_time() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, top) = t.hand(&t.lead, &t.bot, None).await;
    let (_, down) = t.hand(&t.bot, &t.lead, Some(&top)).await;
    t.merged(&top, 7, 30).await;
    t.pr(&down, 8, "open").await;
    assert!(t.notes().await.is_empty(), "하나가 열려 있다");
    t.run(
        "update delegation_pr set state = 'merged', ended_at = now() where number = 8",
        &[],
    )
    .await;
    t.news(&down, "pr_merged", "o/r#8", 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert!(notes[0].1.contains("o/r#7") && notes[0].1.contains("o/r#8"));

    t.news(&top, "pr_usable", "o/r#7", 11).await;
    assert_eq!(t.notes().await.len(), 1, "하나는 아직 못 쓴다");
    t.news(&down, "pr_usable", "o/r#8", 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[1].0, "usable");
}

/// 머지와 함께 쓸 수 있게 된 일은 한 번만.
#[tokio::test]
async fn merged_and_usable_at_once_is_one_note() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    t.news(&d, "pr_usable", "o/r#7", 1).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "merged_usable");
    t.run(
        "update report_news set created_at = now() - interval '20 minutes'",
        &[],
    )
    .await;
    assert_eq!(t.notes().await.len(), 1);
}

/// PR 이 없는 일은 결과가 나왔을 때 한 번. 못 했다는 보고는 그렇게 적는다.
#[tokio::test]
async fn work_without_a_pull_request_gets_its_result() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(
        &thread,
        "## 결론\n\n**요약**\n- 조사 결과\n끝",
        json!({ "checks": ["코드"] }),
    )
    .await;
    t.news(&d, "reported", &t.bot, 11).await;
    assert!(t.notes().await.is_empty(), "아직 닫히지 않은 의무");
    t.run("update report_duty set settled_at = now()", &[])
        .await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "result");
    assert!(notes[0].1.contains("**결과**\n- 조사 결과\n"));
    assert!(
        notes[0]
            .1
            .contains("담당이 적지 않은 것: 확인하지 못한 것, 남은 일, 원인과 과정")
    );

    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.news(&d, "failed", &t.bot, 11).await;
    t.run("update report_duty set settled_at = now()", &[])
        .await;
    assert!(
        t.notes().await[1]
            .1
            .starts_with("⚠️ 맡긴 일을 끝내지 못했습니다")
    );
}

/// 담당 둘 가운데 하나만 못 했으면 일부라고 적고, 폰에는 실패로 울린다.
#[tokio::test]
async fn a_partly_failed_result_says_so() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.news(&d, "reported", &t.bot, 11).await;
    t.news(&d, "failed", &t.human, 11).await;
    t.run("update report_duty set settled_at = now()", &[])
        .await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0]
            .1
            .starts_with("⚠️ 맡긴 일의 일부를 끝내지 못했습니다")
    );
    assert_eq!(
        t.count("select count(*) from message where meta->>'kind' = 'endNoteFailed'")
            .await,
        1
    );
}

/// PR 이 모두 머지 없이 닫혔으면 PR 이 없는 일처럼 결과를 쓴다. 방금 닫혔거나 다른 PR 이 있으면 쓰지 않는다.
#[tokio::test]
async fn a_closed_pull_request_still_gets_the_result() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(&thread, "하지 않기로 함", json!({ "checks": ["코드"] }))
        .await;
    t.news(&d, "reported", &t.bot, 11).await;
    t.run("update report_duty set settled_at = now()", &[])
        .await;
    t.pr(&d, 7, "closed").await;
    assert!(t.notes().await.is_empty(), "방금 닫혔다");
    t.run(
        "update delegation_pr set ended_at = now() - interval '11 minutes'",
        &[],
    )
    .await;
    t.pr(&d, 8, "open").await;
    assert!(t.notes().await.is_empty(), "다른 PR 이 열려 있다");
    t.run("delete from delegation_pr where number = 8", &[])
        .await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "result");
    assert!(
        notes[0].1.contains("- 하지 않기로 함\n")
            && notes[0]
                .1
                .contains("PR [o/r#7](https://github.com/o/r/pull/7) 머지하지 않고 닫힘"),
        "{}",
        notes[0].1
    );
}

/// 한 스레드에서 같은 담당이 일을 여러 번 받아도 그 일을 닫은 보고만 싣는다.
#[tokio::test]
async fn a_note_carries_only_the_report_that_closed_its_work() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, first) = t.hand(&t.lead, &t.bot, None).await;
    t.report(
        &thread,
        "첫째 일의 결과",
        json!({ "checks": ["첫째 시험"] }),
    )
    .await;
    t.hand_in(&thread, &t.lead, &t.bot, None).await;
    t.report(
        &thread,
        "둘째 일의 결과",
        json!({ "checks": ["둘째 시험"] }),
    )
    .await;
    let third = t.hand_in(&thread, &t.lead, &t.bot, None).await;
    t.merged(&first, 7, 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert!(notes[0].1.contains("첫째 일의 결과") && notes[0].1.contains("첫째 시험"));
    assert!(!notes[0].1.contains("둘째"), "{}", notes[0].1);

    t.merged(&third, 8, 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 2);
    assert!(!notes[1].1.contains("둘째") && !notes[1].1.contains("첫째"));
}

/// 넘긴 에이전트의 턴이 돌고 있으면 소식이 난 때부터 30분까지 기다린다. 다른 스레드의 턴은 기다리지 않는다.
#[tokio::test]
async fn a_running_turn_of_the_lead_holds_the_note_for_thirty_minutes() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 11).await;
    t.turn(&t.lead, &t.root).await;
    for at in [&t.root, &thread] {
        t.run(
            "update secret_turn_lease set thread_root_id = $1::uuid",
            &[at],
        )
        .await;
        assert!(t.notes().await.is_empty());
    }
    for free in [
        "update secret_turn_lease set thread_root_id = gen_random_uuid()",
        "update secret_turn_lease set ended_at = now(), thread_root_id = (select origin_root_id from team_delegation)",
        "update secret_turn_lease set ended_at = null, expires_at = now() - interval '1 minute'",
        "update report_news set created_at = now() - interval '31 minutes'",
    ] {
        t.run(free, &[]).await;
        if free.contains("31 minutes") {
            t.run(
                "update secret_turn_lease set expires_at = now() + interval '1 hour'",
                &[],
            )
            .await;
        }
        assert_eq!(t.notes().await.len(), 1, "{free}");
        t.run("delete from report_post", &[]).await;
        t.run(
            "update message set deleted_at = now(), meta = '{}' where meta ? 'endNote'",
            &[],
        )
        .await;
        t.run(
            "update report_news set told_message_id = null where id = $1::uuid",
            &[&n],
        )
        .await;
    }
}

/// 아직 쓸 때가 아닌 일이 아무리 많아도 뒤의 일이 밀리지 않는다.
#[tokio::test]
async fn work_that_is_not_ready_does_not_crowd_out_the_rest() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    // 소식은 있지만 의무가 닫히지 않은 일 250개 — id 가 앞선다.
    t.run(
        "with x as (insert into team_delegation(id, message_id, lead_account_id, channel_id, thread_root_id, origin_channel_id, origin_root_id, origin_requester_id) \
             select ('00000000-0000-4000-8000-' || lpad(g::text, 12, '0'))::uuid, d.message_id, d.lead_account_id, d.channel_id, d.thread_root_id, \
                    d.origin_channel_id, d.origin_root_id, d.origin_requester_id from team_delegation d, generate_series(1, 250) g where d.id = $1::uuid returning id), \
           y as (insert into report_duty(delegation_id) select id from x returning delegation_id) \
         insert into report_news(delegation_id, kind, subject, created_at) select delegation_id, 'reported', 'x', now() - interval '11 minutes' from y",
        &[&d],
    )
    .await;
    t.merged(&d, 7, 11).await;
    t.sweep().await;
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "posted".into(), false)]
    );
}

/// 작업 채널을 못 보는 사람이 있을 수 있거나 저장소 허가가 끝났으면 담당의 글과 PR 을 싣지 않는다.
#[tokio::test]
async fn hidden_work_shows_only_that_it_ended() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(&thread, "비밀 결과", json!({ "checks": ["비밀 시험"] }))
        .await;
    t.merged(&d, 7, 11).await;
    t.run(
        "update channel set visibility = 'private' where name = 'rp-work'",
        &[],
    )
    .await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert!(!notes[0].1.contains("비밀") && !notes[0].1.contains("o/r"));

    t.run("update channel set visibility = 'public'", &[]).await;
    t.run(
        "update account_grant set expires_at = now() - interval '1 hour'",
        &[],
    )
    .await;
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 8, 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 2);
    assert!(!notes[1].1.contains("o/r"));
    assert_eq!(t.count("select count(*) from message where meta->'endNote'->>'hidden' = 'true' and meta->'endNote'->'prs' = '[]'").await, 2);
}

/// 쓰기 직전의 확인 — 하나라도 어긋나면 서지 않고, 되돌리면 선다.
#[tokio::test]
async fn nothing_goes_up_when_the_last_look_fails() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    for (what, off, back) in [
        (
            "지워진 스레드",
            "update message set deleted_at = now() where thread_root_id is null",
            "update message set deleted_at = null",
        ),
        (
            "보관된 채널",
            "update channel set archived_at = now()",
            "update channel set archived_at = null",
        ),
        (
            "못 보는 사람",
            "update channel set visibility = 'private'",
            "update channel set visibility = 'public'",
        ),
        (
            "지워진 사람",
            "update account set deleted_at = now() where handle = 'rp-human'",
            "update account set deleted_at = null",
        ),
        (
            "오래된 소식",
            "update report_news set created_at = now() - interval '2 days'",
            "update report_news set created_at = now() - interval '11 minutes'",
        ),
    ] {
        t.run(off, &[]).await;
        assert!(t.notes().await.is_empty(), "{what}");
        t.run(back, &[]).await;
    }
    assert_eq!(t.notes().await.len(), 1);
}

/// 동시에 훑어도 하나다.
#[tokio::test]
async fn two_sweeps_at_once_write_one_note() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    tokio::join!(t.sweep(), t.sweep(), t.sweep());
    assert_eq!(t.notes().await.len(), 1);
}

#[tokio::test]
async fn shadow_only_counts() {
    let Some(t) = T::new("shadow", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    assert!(t.notes().await.is_empty());
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "counted".into(), false)]
    );
    assert_eq!(t.count("select count(*) from push_job").await, 0);
}

#[tokio::test]
async fn off_writes_nothing() {
    let Some(t) = T::new("off", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    assert!(t.notes().await.is_empty());
    assert!(t.outcomes().await.is_empty());
}

/// 30분 넘게 조용하고 도는 일이 있을 때만 한 줄, 계속 조용하면 30분마다. 알림도 깨움도 없다.
#[tokio::test]
async fn a_quiet_thread_gets_a_line_every_thirty_minutes() {
    let Some(t) = T::new("off", "on").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.run("insert into delegation_state(delegation_id, state, why, run_since) values ($1::uuid, 'working', 'turn', now() - interval '40 minutes')", &[&d]).await;
    t.run("insert into message(channel_id, thread_root_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, $3::uuid, '시험을 돌리는 중', 'progress', '{}')", &[&t.work, &thread, &t.bot]).await;
    let lines = "select count(*) from message where meta ? 'quietLine' and kind = 'progress'";
    let older = "update message set created_at = created_at - interval '31 minutes'";
    t.sweep().await;
    assert_eq!(t.count(lines).await, 0, "방금 넘긴 일");
    t.run(
        "update team_delegation set created_at = now() - interval '50 minutes'",
        &[],
    )
    .await;
    t.sweep().await;
    assert_eq!(t.count(lines).await, 0, "방금 쓴 스레드");
    t.run(older, &[]).await;
    // 기다릴 것이 정해져 있거나 막혔으면 쓰지 않는다.
    for state in ["waiting", "blocked"] {
        sqlx::query("update delegation_state set state = $1")
            .bind(state)
            .execute(&t.pool)
            .await
            .unwrap();
        t.sweep().await;
        assert_eq!(t.count(lines).await, 0, "{state}");
    }
    t.run("update delegation_state set state = 'long'", &[])
        .await;
    t.run(
        "update team_delegation set created_at = now() - interval '5 hours'",
        &[],
    )
    .await;
    t.sweep().await;
    t.sweep().await;
    assert_eq!(t.count(lines).await, 1);
    let body = t
        .one("select body from message where meta ? 'quietLine'", &[])
        .await;
    assert!(
        body.contains(
            "⏱ rp-bot · 40분째 작업 중 · 막힌 곳 없음 · 마지막 진행(31분 전): 시험을 돌리는 중"
        ),
        "{body}"
    );
    let mark = "select (meta->'quietLine')::text from message where meta ? 'quietLine' order by seq desc limit 1";
    let v: serde_json::Value = serde_json::from_str(&t.one(mark, &[]).await).unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "minutes": 40, "hidden": false, "agentId": t.bot, "why": "turn",
            "last": { "text": "시험을 돌리는 중", "minutes": 31 } })
    );
    // 같은 담당이 그 스레드에서 맡은 다른 일이 열려 있으면 누구의 진행 글인지 모른다.
    let other = t.hand_in(&thread, &t.lead, &t.bot, None).await;
    t.run(
        "update team_delegation set created_at = now() - interval '5 hours' where id = $1::uuid",
        &[&other],
    )
    .await;
    t.run(older, &[]).await;
    t.sweep().await;
    let last = t
        .one(
            "select body from message where meta ? 'quietLine' order by seq desc limit 1",
            &[],
        )
        .await;
    assert!(last.ends_with("막힌 곳 없음"), "{last}");
    assert!(!t.one(mark, &[]).await.contains("last"));
    // 작업 채널을 못 보는 사람이 있을 수 있으면 표지에도 도는 분만 남는다.
    t.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&t.work],
    )
    .await;
    t.run(older, &[]).await;
    t.sweep().await;
    assert_eq!(t.count(lines).await, 3);
    let v: serde_json::Value = serde_json::from_str(&t.one(mark, &[]).await).unwrap();
    assert_eq!(v, serde_json::json!({ "minutes": 40, "hidden": true }));
    assert_eq!(t.count("select (select count(*) from push_job) + (select count(*) from inbox) + (select count(*) from wake)").await, 0);
}

/// 기동 때 확인하는 권한만 받은 쓰기 역할로도 두 글이 선다.
#[tokio::test]
async fn the_checked_privileges_are_enough() {
    use harkroom_server::core as c;
    let Some(t) = T::new("on", "on").await else {
        return;
    };
    let role = format!("rp_rw_{}", t.lead.replace('-', ""));
    let mut sql = format!(
        "create role {role} nosuperuser login password 'x'; grant usage on schema public to {role}; grant pg_read_all_data to {role}; grant usage on all sequences in schema public to {role};"
    );
    for (at, privilege) in [
        report_post::PRIVILEGES,
        c::msg_post::MESSAGE_POST_PRIVILEGES,
        c::permission_card::LINK_PUSH_PRIVILEGES,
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
        .execute(&t.pool)
        .await
        .unwrap();
    let options = (*t.pool.connect_options())
        .clone()
        .username(&role)
        .password("x");
    let narrow = PgPool::connect_with(options).await.unwrap();

    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    t.run(
        "update team_delegation set created_at = now() - interval '50 minutes'",
        &[],
    )
    .await;
    t.run(
        "update message set created_at = created_at - interval '31 minutes'",
        &[],
    )
    .await;
    t.run("insert into delegation_state(delegation_id, state, why, run_since) values ($1::uuid, 'long', 'turn', now() - interval '40 minutes')", &[&d]).await;
    report_post::sweep(&narrow).await.unwrap();
    assert_eq!(t.count("select count(*) from wake").await, 1);
    t.waited().await;
    report_post::sweep(&narrow).await.unwrap();
    assert_eq!(
        t.count("select count(*) from report_post where stage = 'merged' and outcome = 'posted'")
            .await,
        1
    );
    assert_eq!(t.count("select count(*) from push_job").await, 1);
    t.run(
        "update message set created_at = created_at - interval '31 minutes'",
        &[],
    )
    .await;
    report_post::sweep(&narrow).await.unwrap();
    assert_eq!(
        t.count("select count(*) from report_post where stage = 'quiet'")
            .await,
        2,
        "위임자를 깨우고 기다리는 사이에 한 줄, 끝 글 뒤 다시 조용해져 한 줄"
    );
}

const WAKES: &str = "select count(*) from wake where reason = 'delegation_update' and origin = 'delegation_update' and state = 'pending'";

/// 글을 쓰기 전에 넘긴 에이전트를 맨 처음 위임 글로 한 번 깨운다. 5분 안에 알리면 쓰지 않고, 알리지 않으면 쓴다.
#[tokio::test]
async fn the_lead_is_woken_once_before_the_note() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 7, 9).await;
    t.once().await;
    assert_eq!(t.count(WAKES).await, 0, "먼저 알릴 10분 안이다");
    t.run(
        "update report_news set created_at = now() - interval '11 minutes'",
        &[],
    )
    .await;
    t.once().await;
    t.once().await;
    assert_eq!(t.count(WAKES).await, 1);
    let who = "select account_id::text || ' ' || message_id from wake";
    let handed = t
        .one("select message_id::text from team_delegation", &[])
        .await;
    assert_eq!(t.one(who, &[]).await, format!("{} {handed}", t.lead));
    assert!(t.outcomes().await.is_empty(), "알릴 시간을 준다");

    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    t.waited().await;
    t.once().await;
    assert!(t.outcomes().await.is_empty(), "알렸다");
    t.run(
        "update report_news set told_message_id = null, told_at = null",
        &[],
    )
    .await;
    t.once().await;
    assert_eq!(t.outcomes().await.len(), 1);
    assert_eq!(
        t.count("select count(*) from wake").await,
        1,
        "소식마다 한 번"
    );
}

/// 앞 깨움이 이미 닫힌 위임 글로도 깨어난다. 기다리는 깨움이나 도는 턴이 있으면 새로 깨우지 않는다.
#[tokio::test]
async fn a_lead_already_on_the_way_is_not_woken_again() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    t.turn(&t.lead, &thread).await;
    t.once().await;
    assert_eq!(t.count("select count(*) from wake").await, 0, "도는 턴");
    assert_eq!(t.count("select count(*) from report_nudge").await, 0);
    t.run("update secret_turn_lease set ended_at = now()", &[])
        .await;
    t.once().await;
    assert_eq!(t.count(WAKES).await, 1, "턴이 알리지 않고 끝났다");

    t.run("delete from report_nudge", &[]).await;
    t.once().await;
    assert_eq!(
        t.count("select count(*) from wake").await,
        1,
        "기다리는 깨움"
    );
    assert_eq!(t.count("select count(*) from report_nudge").await, 1);

    t.run("delete from report_nudge", &[]).await;
    t.run("update wake set state = 'done', closed_at = now()", &[])
        .await;
    t.once().await;
    assert_eq!(t.count(WAKES).await, 1, "닫힌 깨움에 합쳐지지 않는다");
}

/// 두 서버가 함께 훑어도 깨움은 하나다.
#[tokio::test]
async fn two_sweeps_at_once_wake_once() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 11).await;
    tokio::join!(t.once(), t.once(), t.once());
    assert_eq!(t.count("select count(*) from wake").await, 1);
    assert!(t.outcomes().await.is_empty());
}

/// 깨울 길이 없거나(작업 채널을 못 봄) 30분이 지났거나 세기만 할 때는 깨우지 않는다.
#[tokio::test]
async fn the_note_goes_up_without_a_wake_when_waking_is_no_use() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 7, 31).await;
    t.once().await;
    assert_eq!(t.outcomes().await.len(), 1);
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.merged(&d, 8, 11).await;
    t.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&t.work],
    )
    .await;
    t.once().await;
    assert_eq!(t.outcomes().await.len(), 2);
    assert_eq!(t.count("select count(*) from wake").await, 0);
}

/// 머지된 일에 못 끝낸 것이 섞였으면 첫 줄과 결과에 적고 「실패」로 알린다. 다시 넘긴 아래 일도 친다.
#[tokio::test]
async fn a_merge_with_a_failed_part_says_so() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    let helper = t.one("insert into account(handle, display_name, kind) values ('rp-helper', 'h', 'agent') returning id::text", &[]).await;
    let (below, child) = t.hand(&t.bot, &helper, Some(&d)).await;
    let m = t
        .post(
            &t.work,
            Some(&below),
            &helper,
            "폰 화면은 못 고쳤습니다",
            json!({}),
        )
        .await;
    t.run("update team_delegation_item set outcome = 'failed', closed_at = now() - interval '20 minutes', closed_by_message_id = $1::uuid where delegation_id = $2::uuid", &[&m, &child]).await;
    t.report(&thread, "서버를 고쳤습니다", json!({ "checks": ["시험"] }))
        .await;
    t.merged(&d, 7, 11).await;
    let again = |t: &T| {
        let pool = t.pool.clone();
        async move {
            for sql in [
                "delete from report_post",
                "update message set deleted_at = now(), meta = '{}' where meta ? 'endNote'",
            ] {
                sqlx::query(sql).execute(&pool).await.unwrap();
            }
        }
    };
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "merged");
    assert!(
        notes[0].1.starts_with(
            "⚠️ 머지됐지만, 맡긴 일의 일부는 끝내지 못했습니다\n\n**결과**\n- 끝내지 못함(rp-helper) — 폰 화면은 못 고쳤습니다\n- 서버를 고쳤습니다\n- PR "
        ),
        "{}",
        notes[0].1
    );
    assert_eq!(
        t.count("select count(*) from message where meta->>'kind' = 'endNoteFailed'")
            .await,
        1
    );
    // 다른 사람이 시킨 턴의 글이면 옮기지 않지만, 못 끝냈다는 것은 남는다.
    again(&t).await;
    let other = t.one("insert into account(handle, display_name, kind, login_id) values ('rp-other', 'o', 'human', 'rp-other') returning id::text", &[]).await;
    t.run(
        "update message set principal_account_id = $2::uuid where id = $1::uuid",
        &[&m, &other],
    )
    .await;
    let notes = t.notes().await;
    assert!(notes[0].1.starts_with("⚠️ 머지됐지만"));
    assert!(!notes[0].1.contains("폰 화면"), "{}", notes[0].1);
    assert!(
        notes[0]
            .1
            .contains("- 끝내지 못함(rp-helper) — 여기에 옮길 담당의 글이 없습니다\n"),
        "{}",
        notes[0].1
    );
    // 같은 스레드의 다른 사람이나 다른 스레드의 요청으로 맡긴 일은 다시 맡긴 것이 아니다.
    let later = t.hand_in(&below, &t.bot, &helper, None).await;
    for (what, sql) in [
        (
            "다른 사람",
            "update team_delegation set origin_requester_id = $2::uuid where id = $1::uuid",
        ),
        (
            "다른 요청",
            "update team_delegation set origin_requester_id = (select id from account where handle = 'rp-human' and $2 <> ''), \
                    origin_root_id = thread_root_id where id = $1::uuid",
        ),
    ] {
        again(&t).await;
        t.run(sql, &[&later, &other]).await;
        let notes = t.notes().await;
        assert!(
            notes[0].1.starts_with("⚠️ 머지됐지만"),
            "{what}: {}",
            notes[0].1
        );
    }
    // 못 한 뒤 같은 요청으로 다시 맡겼으면 못 끝낸 것이 아니다.
    again(&t).await;
    t.hand_in(&below, &t.bot, &helper, Some(&d)).await;
    let notes = t.notes().await;
    assert!(
        notes[0].1.starts_with("✅ 맡긴 일이 머지됐습니다"),
        "{}",
        notes[0].1
    );
}

impl T {
    /// `who` 가 새 스레드에서 맡아 `minutes` 분 전에 못 끝낸, `parent` 아래의 일.
    async fn fail(&self, parent: &str, who: &str, body: &str, minutes: i32) {
        let who = self.one("insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[who]).await;
        let (thread, d) = self.hand(&self.bot, &who, Some(parent)).await;
        let m = match body {
            "" => None,
            _ => Some(
                self.post(&self.work, Some(&thread), &who, body, json!({}))
                    .await,
            ),
        };
        sqlx::query("update team_delegation_item set outcome = 'failed', closed_at = now() - make_interval(mins => $1), closed_by_message_id = $2::uuid where delegation_id = $3::uuid")
            .bind(minutes).bind(&m).bind(&d).execute(&self.pool).await.unwrap();
    }

    async fn kinds(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select meta->>'kind' from message where meta ? 'endNote' and deleted_at is null order by seq",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

/// 머지 글이 알린 실패는 쓸 수 있게 됐을 때 다시 「실패」로 울리지 않고 결과의 뒤에만 남는다. 그 뒤 새로 실패했거나 알린 글이 없으면 울린다.
#[tokio::test]
async fn the_same_failure_rings_once() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(&thread, "서버를 고쳤습니다", json!({ "checks": ["시험"] }))
        .await;
    t.fail(&d, "rp-one", "폰 화면은 못 고쳤습니다", 20).await;
    t.merged(&d, 7, 11).await;
    assert_eq!(t.notes().await.len(), 1);
    t.news(&d, "pr_usable", "o/r#7", 11).await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 2);
    assert!(
        notes[1].1.starts_with(
            "🚀 맡긴 일을 이제 쓸 수 있습니다\n\n**결과**\n- 서버를 고쳤습니다\n- PR "
        ) && notes[1]
            .1
            .contains("머지됨\n- 끝내지 못함(rp-one) — 폰 화면은 못 고쳤습니다\n\n"),
        "{}",
        notes[1].1
    );
    assert_eq!(t.kinds().await, ["endNoteFailed", "endNote"]);

    let forget = "with x as (delete from report_post where stage = 'usable' returning message_id) \
        update message set deleted_at = now(), meta = '{}' where id in (select message_id from x)";
    // 앞선 글 뒤에 새로 실패한 것이 있다 — 새 실패가 앞, 알린 실패가 뒤.
    t.run(forget, &[]).await;
    t.fail(&d, "rp-two", "문서는 못 썼습니다", 0).await;
    let notes = t.notes().await;
    assert!(
        notes[1].1.starts_with(
            "⚠️ 이제 쓸 수 있지만, 맡긴 일의 일부는 끝내지 못했습니다\n\n**결과**\n- 끝내지 못함(rp-two) — 문서는 못 썼습니다\n- 서버를"
        ) && notes[1].1.contains("머지됨\n- 끝내지 못함(rp-one)"),
        "{}",
        notes[1].1
    );
    assert_eq!(t.kinds().await, ["endNoteFailed", "endNoteFailed"]);

    // 알린 글이 지워졌으면 알리지 않은 것이다.
    t.run(forget, &[]).await;
    t.run("delete from team_delegation_item i using account a where a.id = i.delegate_account_id and a.handle = 'rp-two'", &[]).await;
    t.run(
        "update message set deleted_at = now() where meta ? 'endNote'",
        &[],
    )
    .await;
    t.sweep().await;
    assert_eq!(t.kinds().await, ["endNoteFailed"]);
}

/// 까닭이 있는 실패가 먼저, 옮길 줄이 없는 글, 글이 없는 실패의 차례다. 보고가 많아도 PR 줄은 숨지 않는다.
#[tokio::test]
async fn failures_come_in_order_and_never_hide_the_pull_request() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    t.fail(&d, "rp-silent", "", 60).await;
    t.fail(&d, "rp-table", "## 결과\n| a | b |\n|---|---|", 50)
        .await;
    for (n, who) in ["rp-a", "rp-b", "rp-c"].into_iter().enumerate() {
        t.fail(&d, who, "까닭", 40 - n as i32).await;
    }
    t.merged(&d, 7, 11).await;
    let notes = t.notes().await;
    assert!(
        notes[0].1.contains(
            "**결과**\n- 끝내지 못함(rp-a) — 까닭\n- 끝내지 못함(rp-b) — 까닭\n- 끝내지 못함(rp-c) — 까닭\n\
             - 끝내지 못함(rp-table) — 자세한 내용은 아래 담당 보고에 있습니다\n\
             - 끝내지 못함(rp-silent) — 여기에 옮길 담당의 글이 없습니다\n- PR [o/r#7]"
        ),
        "{}",
        notes[0].1
    );
    let table = t
        .one(
            "select m.id::text from message m join account a on a.id = m.author_id where a.handle = 'rp-table'",
            &[],
        )
        .await;
    assert!(
        notes[0].1.contains(&format!("harkroom://message/{table}")),
        "{}",
        notes[0].1
    );

    t.fail(&d, "rp-d", "까닭", 30).await;
    t.run("delete from report_post", &[]).await;
    t.run(
        "update message set deleted_at = now(), meta = '{}' where meta ? 'endNote'",
        &[],
    )
    .await;
    let notes = t.notes().await;
    assert!(
        notes[0].1.contains("- 외 1개\n- PR [o/r#7]"),
        "{}",
        notes[0].1
    );
}

/// 사람이 멈춘 일로는 위임자를 깨우지 않고 바로 쓴다. 담당이 모두 멈춘 위임의 PR 은 주인이 없어 글도 서지 않는다. 담당의 글로 닫혔거나 다른
/// 스레드에서 멈춘 것이면 깨운다.
#[tokio::test]
async fn stopped_work_does_not_wake_the_lead() {
    let Some(t) = T::new("on", "off").await else {
        return;
    };
    let mut number = 0;
    for (what, sql, wakes, notes) in [
        (
            "담당을 멈췄다",
            "update team_delegation_item i set outcome = 'canceled', closed_at = now() from team_delegation d \
              where d.id = i.delegation_id and d.id = $1::uuid and $2 <> ''",
            0,
            0,
        ),
        (
            "담당 둘 가운데 하나를 멈췄다",
            "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_at) \
              select $1::uuid, id, 'canceled', now() from account where handle = 'rp-human' and $2 <> ''",
            0,
            1,
        ),
        (
            "멈췄다고 알린 글로 닫혔다",
            "with m as (insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
                select d.channel_id, d.thread_root_id, i.delegate_account_id, '멈춤', 'user', '{\"failure\":{\"code\":\"canceled\"}}' \
                  from team_delegation d join team_delegation_item i on i.delegation_id = d.id where d.id = $1::uuid and $2 <> '' returning id) \
              update team_delegation_item i set outcome = 'failed', closed_at = now(), closed_by_message_id = m.id from m where delegation_id = $1::uuid",
            0,
            1,
        ),
        (
            "기한이 지났다",
            "update team_delegation_item i set outcome = 'timeout', closed_at = now() where delegation_id = $1::uuid and $2 <> ''",
            0,
            1,
        ),
        (
            "글 없이 닫혔다",
            "update team_delegation_item i set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now() where delegation_id = $1::uuid and $2 <> ''",
            0,
            0,
        ),
        (
            "일이 빈 위임자의 턴을 작업 스레드에서 멈췄다",
            "insert into audit_log(action, target, detail) select 'agent.turn.canceled', $2, \
                jsonb_build_object('channelId', channel_id, 'threadRootId', thread_root_id) from team_delegation where id = $1::uuid",
            0,
            1,
        ),
        (
            "일이 빈 위임자의 턴을 처음 요청한 스레드에서 멈췄다",
            "insert into audit_log(action, target, detail) select 'agent.turn.canceled', $2, \
                jsonb_build_object('channelId', origin_channel_id, 'threadRootId', origin_root_id) from team_delegation where id = $1::uuid",
            0,
            1,
        ),
        (
            "다른 스레드에서 멈췄다",
            "insert into audit_log(action, target, detail) select 'agent.turn.canceled', $2, \
                jsonb_build_object('channelId', channel_id, 'threadRootId', gen_random_uuid()) from team_delegation where id = $1::uuid",
            1,
            0,
        ),
    ] {
        number += 1;
        let (_, d) = t.hand(&t.lead, &t.bot, None).await;
        t.run(sql, &[&d, &t.lead]).await;
        t.merged(&d, number, 11).await;
        t.once().await;
        let woken: i64 = sqlx::query_scalar("select count(*) from wake w join team_delegation d on d.message_id = w.message_id where d.id = $1::uuid")
            .bind(&d).fetch_one(&t.pool).await.unwrap();
        assert_eq!(woken, wakes, "{what}");
        let posted: i64 =
            sqlx::query_scalar("select count(*) from report_post where delegation_id = $1::uuid")
                .bind(&d)
                .fetch_one(&t.pool)
                .await
                .unwrap();
        assert_eq!(posted, notes, "{what}");
    }

    // 담당이 자기 글로 닫은 일이면 깨운다.
    t.run("delete from wake", &[]).await;
    let (thread, d) = t.hand(&t.lead, &t.bot, None).await;
    t.report(&thread, "끝", json!({ "checks": ["시험"] })).await;
    t.merged(&d, 99, 11).await;
    t.once().await;
    assert_eq!(t.count(WAKES).await, 1);
}
