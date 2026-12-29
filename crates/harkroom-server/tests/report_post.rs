//! 서버가 대신 쓰는 끝 글과 조용할 때 한 줄(317, `core/report_post.rs`)을 실제 스키마에서 본다: 넘긴 에이전트가 알리지 않은 소식에 한 번만 ·
//! 처음 요청한 스레드에 · 쓰기 직전의 확인 · 못 보는 채널의 글은 싣지 않음 · 조용하고 도는 일에만 한 줄.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다 프로세스를 따로 띄운다.
use harkroom_server::core::{delegation_stuck, report_post};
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
        }
        let pool = PgPool::connect(&url).await.unwrap();
        delegation_stuck::enable();
        report_post::enable(pool.clone());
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
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, 'user', $5::jsonb) returning id::text",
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
        let m = self
            .post(&self.work, Some(&thread), from, "일", json!({}))
            .await;
        let d: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, origin_channel_id, origin_root_id, origin_requester_id, parent_delegation_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7::uuid, $8::uuid) returning id::text")
            .bind(&m).bind(from).bind(&self.work).bind(&thread).bind(&self.channel).bind(&self.root).bind(&self.human).bind(parent)
            .fetch_one(&self.pool).await.unwrap();
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, to]).await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        (thread, d)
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

    async fn report(&self, thread: &str, body: &str, report: Value) {
        self.post(
            &self.work,
            Some(thread),
            &self.bot,
            body,
            json!({ "kind": "report", "report": report }),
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

    async fn sweep(&self) {
        report_post::sweep(&self.pool).await.unwrap();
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
    t.report(&thread, "고쳤습니다\n둘째 줄", json!({ "checks": ["시험 3개"], "unverified": ["실기기"], "remaining": ["문서"], "process": "까닭은 이렇다" })).await;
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
        "고쳤습니다",
        "PR o/r#7 머지됨",
        "CI 통과",
        "시험 3개",
        "**확인하지 못한 것**\n- 실기기",
        "- 문서",
        "까닭은 이렇다",
    ] {
        assert!(notes[0].1.contains(part), "{part}: {}", notes[0].1);
    }
    assert!(!notes[0].1.contains("둘째 줄"));
    assert_eq!(t.count("select count(*) from push_job").await, 1);
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "posted".into(), false)]
    );
}

/// (a)(c)(d) 처음 요청한 스레드의 글에 번호를 달았으면 쓰지 않는다. 그 글을 지웠으면 쓴다. 다른 사람의 글은 알린 것이 아니다.
#[tokio::test]
async fn a_told_merge_gets_no_note() {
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
    assert_eq!(
        t.outcomes().await,
        [("merged".into(), "told".into(), false)]
    );

    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 8, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.lead, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(t.notes().await.len(), 1, "지운 글");

    let (_, d) = t.hand(&t.lead, &t.bot, None).await;
    let n = t.merged(&d, 9, 11).await;
    let m = t
        .post(&t.channel, Some(&t.root), &t.human, "머지됨", json!({}))
        .await;
    t.tell(&n, &m).await;
    assert_eq!(t.notes().await.len(), 2, "다른 사람의 글");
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
    t.report(&thread, "조사 결과", json!({ "checks": ["코드"] }))
        .await;
    t.news(&d, "reported", &t.bot, 11).await;
    assert!(t.notes().await.is_empty(), "아직 닫히지 않은 의무");
    t.run("update report_duty set settled_at = now()", &[])
        .await;
    let notes = t.notes().await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "result");
    assert!(notes[0].1.contains("조사 결과"));
    assert!(
        notes[0]
            .1
            .contains("**원인과 과정**\n- 담당이 적지 않았습니다")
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
        body.contains("rp-bot") && body.contains("시험을 돌리는 중"),
        "{body}"
    );
    t.run(older, &[]).await;
    t.sweep().await;
    assert_eq!(t.count(lines).await, 2);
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
        1
    );
}
