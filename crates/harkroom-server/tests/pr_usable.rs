//! 머지된 PR 이 나갔는지의 기록(311, `core/pr_usable.rs`)을 실제 스키마에서 본다: 옛 서버·확인 실패·다른 서버 커밋은 「쓸 수 있음」이 아니고,
//! 나가는 곳 모두에 들어야 끝난다 · 허가가 없으면 묻지도 적지도 않는다 · 꺼져 있거나 표가 없으면 비어 있다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 스위치·규칙은 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다 프로세스를 따로 띄운다.
use harkroom_server::core::pr_usable::{self, Answer, answer, due};
use sqlx::{AssertSqlSafe, PgPool};

struct T {
    pool: PgPool,
    bot: String,
    other: String,
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

type Row = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
);

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_PR_USABLE", switch);
            std::env::set_var("HARKROOM_COMMIT", sha('c'));
            std::env::set_var(
                pr_usable::RULES_ENV,
                r#"{"o/r":{"server":["srv/"],"release":["app/"]}}"#,
            );
        }
        pr_usable::enable();
        let pool = PgPool::connect(&url).await.unwrap();
        let mut t = T {
            pool,
            bot: String::new(),
            other: String::new(),
        };
        let human = t
            .one("insert into account(handle, display_name, kind, login_id) values ('pu-human', 'h', 'human', 'pu-human') returning id::text", &[])
            .await;
        t.bot = t.agent("pu-bot").await;
        t.other = t.agent("pu-other").await;
        let channel = t
            .one("insert into channel(name, kind, visibility, created_by) values ('pu-ch', 'standard', 'public', $1::uuid) returning id::text", &[&human])
            .await;
        for a in [&t.bot, &t.other] {
            t.run("insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)", &[a, &human]).await;
        }
        t.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at) \
               values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '1 day')",
            &[&t.bot, &human],
        )
        .await;
        let msg = t
            .one("insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text", &[&channel, &human])
            .await;
        let d = t
            .one("insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, $1::uuid, now() + interval '1 hour') returning id::text", &[&msg, &t.other, &channel])
            .await;
        t.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        for (n, scope) in [(7, "repo:o/r"), (8, "repo:o/none")] {
            sqlx::query("insert into delegation_pr(delegation_id, agent_account_id, requester_account_id, scope, number, branch, head_sha, state, ended_at) \
                         values ($1::uuid, $2::uuid, $3::uuid, $4, $5, 'feat/x', repeat('a', 40), 'merged', now())")
                .bind(&d).bind(&t.bot).bind(&human).bind(scope).bind(n)
                .execute(&t.pool).await.unwrap();
        }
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

    async fn agent(&self, handle: &str) -> String {
        self.one("insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle])
            .await
    }

    async fn id(&self) -> String {
        let list = due(&self.pool, &self.bot).await;
        assert_eq!(list.len(), 1, "{list:?}");
        list[0]["id"].as_str().unwrap().to_owned()
    }

    async fn say(&self, id: &str, a: Answer) {
        answer(&self.pool, &self.bot, id, &a, Some(&sha('c')))
            .await
            .unwrap()
            .unwrap();
    }

    async fn row(&self) -> Row {
        sqlx::query_as("select server_state, release_state, server_commit, release_tag, usable_at is not null from pr_usable")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn states(&self) -> (Option<String>, Option<String>, bool) {
        let r = self.row().await;
        (r.0, r.1, r.4)
    }
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

fn to(server: bool, release: bool) -> Answer {
    Answer {
        merged: Some((sha('a'), server, release)),
        ..Answer::default()
    }
}

#[tokio::test]
async fn usable_only_when_every_place_has_the_merge() {
    let Some(t) = T::new("on").await else { return };
    let list = due(&t.pool, &t.bot).await;
    assert_eq!(list.len(), 1, "규칙 없는 저장소는 안 묻는다: {list:?}");
    assert_eq!(list[0]["repo"], "o/r");
    assert_eq!(list[0]["serverCommit"], sha('c'));
    assert_eq!(list[0]["paths"]["server"][0], "srv/");
    let id = list[0]["id"].as_str().unwrap().to_owned();
    // 방금 물었으면 다시 묻지 않는다.
    assert!(due(&t.pool, &t.bot).await.is_empty());

    // GitHub 을 하나도 못 읽음 → 모름.
    t.say(&id, Answer::default()).await;
    assert_eq!(t.states().await, (s("unknown"), s("unknown"), false));
    // 옛 서버(머지가 없음)·릴리스는 못 읽음.
    let mut a = to(true, true);
    a.server = Some((sha('c'), false));
    t.say(&id, a).await;
    assert_eq!(t.states().await, (s("waiting"), s("unknown"), false));
    // 이 서버가 아닌 커밋과 견준 답은 쓰지 않는다.
    t.say(
        &id,
        Answer {
            server: Some((sha('d'), true)),
            ..Answer::default()
        },
    )
    .await;
    assert_eq!(t.states().await, (s("unknown"), s("unknown"), false));
    // 서버만 됨 → 아직 끝이 아니다.
    t.say(
        &id,
        Answer {
            server: Some((sha('c'), true)),
            release: Some(("v1".into(), false)),
            ..Answer::default()
        },
    )
    .await;
    assert_eq!(t.states().await, (s("usable"), s("waiting"), false));
    let none = "select count(*)::text from report_news";
    assert_eq!(t.one(none, &[]).await, "0", "한 곳만 되면 소식이 없다");
    // 다음 확인이 실패해도 된 것은 남고, 릴리스는 모름이다.
    t.say(&id, Answer::default()).await;
    assert_eq!(t.states().await, (s("usable"), s("unknown"), false));
    t.run(
        "update pr_usable set polled_at = now() - interval '1 hour'",
        &[],
    )
    .await;
    let again = due(&t.pool, &t.bot).await;
    assert_eq!(again[0]["mergeSha"], sha('a'));
    assert!(again[0].get("serverCommit").is_none() && again[0].get("paths").is_none());
    t.say(
        &id,
        Answer {
            release: Some(("v2".into(), true)),
            ..Answer::default()
        },
    )
    .await;
    assert_eq!(
        t.row().await,
        (s("usable"), s("usable"), Some(sha('c')), s("v2"), true)
    );
    let news = "select string_agg(kind || ' ' || subject, ',') from report_news";
    assert_eq!(t.one(news, &[]).await, "pr_usable o/r#7");
    t.run("update pr_usable set polled_at = null", &[]).await;
    assert!(due(&t.pool, &t.bot).await.is_empty(), "끝난 것은 안 묻는다");
}

#[tokio::test]
async fn a_pull_request_that_ships_nowhere_is_not_usable() {
    let Some(t) = T::new("on").await else { return };
    let id = t.id().await;
    t.say(&id, to(false, false)).await;
    assert_eq!(t.states().await, (None, None, false));
    t.run("update pr_usable set polled_at = null", &[]).await;
    assert!(due(&t.pool, &t.bot).await.is_empty());
}

#[tokio::test]
async fn only_the_agent_with_the_grant_asks_and_answers() {
    let Some(t) = T::new("on").await else { return };
    let id = t.id().await;
    let a = to(true, false);
    assert_eq!(
        answer(&t.pool, &t.other, &id, &a, None).await.unwrap(),
        Err("not_found")
    );
    t.run("delete from account_grant", &[]).await;
    assert_eq!(
        answer(&t.pool, &t.bot, &id, &a, None).await.unwrap(),
        Err("not_granted")
    );
    t.run("update pr_usable set polled_at = null", &[]).await;
    assert!(due(&t.pool, &t.bot).await.is_empty());
    assert_eq!(t.states().await, (s("unknown"), s("unknown"), false));
}

/// 답 하나가 연결을 둘 쥐면, 풀 크기만큼 겹칠 때 서로 기다리다 모두 실패한다.
#[tokio::test]
async fn an_answer_needs_only_one_connection() {
    let Some(t) = T::new("on").await else { return };
    let id = t.id().await;
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(2))
        .connect(&std::env::var("HARKROOM_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    answer(&one, &t.bot, &id, &to(true, false), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.states().await, (s("unknown"), None, false));
}

#[tokio::test]
async fn off_writes_nothing() {
    let Some(t) = T::new("off").await else { return };
    assert!(due(&t.pool, &t.bot).await.is_empty());
    assert_eq!(
        t.one("select count(*)::text from pr_usable", &[]).await,
        "0"
    );
}

#[tokio::test]
async fn a_failed_record_is_swallowed() {
    let Some(t) = T::new("on").await else { return };
    t.run("alter table pr_usable rename to pr_usable_gone", &[])
        .await;
    assert!(due(&t.pool, &t.bot).await.is_empty());
}

#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("on").await else { return };
    let role = format!("pu_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/311_pr_usable.sql")
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 1, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "create role {role}; {}",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (table, privilege) in pr_usable::PRIVILEGES
        .iter()
        .filter(|(t, _)| *t == "pr_usable")
    {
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
