//! 처음 요청한 스레드의 진행 읽기(`core/thread_progress.rs`)를 실제 Postgres 와 HTTP 로 본다: 다른 스레드의 도는 턴 · 도는 턴이 없을 때의 기다림 ·
//! 못 보는 채널의 가리기 · 지워진 것 · 꺼짐. 읽기 풀은 모듈이 적은 권한(`PRIVILEGES`)만 가진 역할이다 — 모자라면 500 으로 드러난다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::thread_progress;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Executor, PgPool, postgres::PgPoolOptions};
use std::sync::Arc;

struct T {
    pool: PgPool,
    base: String,
    role: String,
    human: String,
    lead: String,
    bot: String,
    epoch: String,
    /// 처음 요청한 스레드가 있는 공개 채널과 그 스레드.
    home: String,
    root: String,
}

/// 위임 하나와 그 작업 자리.
struct Job {
    id: String,
    channel: String,
    thread: String,
}

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe { std::env::set_var("HARKROOM_THREAD_PROGRESS", switch) };
        let pool = PgPool::connect(&url).await.unwrap();
        let role = format!("tp_role_{}", std::process::id());
        let mut sql = format!("create role {role};");
        for (what, privilege) in thread_progress::PRIVILEGES {
            sql += &match what.split_once('.') {
                Some((table, column)) => {
                    format!("grant {privilege} ({column}) on {table} to {role};")
                }
                None => format!("grant {privilege} on {what} to {role};"),
            };
        }
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&pool)
            .await
            .unwrap();
        let set = format!("set role {role}");
        let read = PgPoolOptions::new()
            .max_connections(2)
            .after_connect(move |c, _| {
                let set = set.clone();
                Box::pin(async move { c.execute(AssertSqlSafe(set)).await.map(|_| ()) })
            })
            .connect(&url)
            .await
            .unwrap();
        let auth = AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        };
        let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
        let app = thread_progress::routes(read, auth, cors).router;
        let base = format!("http://{}", common::serve(app).await);
        let mut t = T {
            pool,
            base,
            role,
            human: String::new(),
            lead: String::new(),
            bot: String::new(),
            epoch: String::new(),
            home: String::new(),
            root: String::new(),
        };
        t.human = t.person("tp-human").await;
        let agent = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
        t.lead = t.one(agent, &["tp-lead"]).await;
        t.bot = t.one(agent, &["tp-bot"]).await;
        t.epoch = t
            .one("insert into relay_hub(hub_epoch, impl) values (gen_random_uuid(), 'rust') returning hub_epoch::text", &[])
            .await;
        t.home = t.channel("tp-home", "public").await;
        t.root = t.post(&t.home, None, &t.human, "user", "ask").await;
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

    /// 로그인한 사람 — 토큰은 이름과 같다.
    async fn person(&self, handle: &str) -> String {
        let id = self
            .one("insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &[handle])
            .await;
        self.run(
            "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
            &[&hash_token(handle), &id],
        )
        .await;
        id
    }

    async fn channel(&self, name: &str, visibility: &str) -> String {
        self.one(
            "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text",
            &[name, visibility, &self.human],
        )
        .await
    }

    async fn post(
        &self,
        channel: &str,
        root: Option<&str>,
        author: &str,
        kind: &str,
        body: &str,
    ) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, kind, body) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, $5) returning id::text",
        )
        .bind(channel)
        .bind(root)
        .bind(author)
        .bind(kind)
        .bind(body)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `channel` 의 새 스레드에서 봇에게 넘긴 일. 처음 요청한 스레드는 `root` 이고 요청한 사람은 `human` 이다.
    async fn job(&self, channel: &str) -> Job {
        let thread = self
            .post(channel, None, &self.lead, "user", "work-body")
            .await;
        self.run(
            "insert into thread_title(thread_root_id, agent_title) values ($1::uuid, 'work-title')",
            &[&thread],
        )
        .await;
        let id = self
            .one(
                "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                     origin_channel_id, origin_root_id, origin_requester_id, origin_via) \
                 values ($1::uuid, $2::uuid, $3::uuid, $1::uuid, now() + interval '1 hour', $4::uuid, $5::uuid, $6::uuid, 'human') returning id::text",
                &[&thread, &self.lead, channel, &self.home, &self.root, &self.human],
            )
            .await;
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&id, &self.bot]).await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&id],
        )
        .await;
        Job {
            id,
            channel: channel.into(),
            thread,
        }
    }

    async fn finish(&self, j: &Job, outcome: &str) {
        self.run("update team_delegation_item set outcome = $2, closed_at = now() where delegation_id = $1::uuid", &[&j.id, outcome]).await;
    }

    async fn turn(&self, agent: &str, channel: &str, thread: &str) {
        self.run(
            "insert into agent_session_live(session_id, agent_account_id, channel_id, thread_root_id, harness, started_at, hub_epoch) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, 'claude-code', now() - interval '3 minutes', $4::uuid)",
            &[agent, channel, thread, &self.epoch],
        )
        .await;
    }

    async fn pr(&self, j: &Job, number: i32, state: &str) {
        sqlx::query(
            "insert into delegation_pr(delegation_id, scope, number, branch, agent_account_id, state, head_sha, checks, ended_at) \
             values ($1::uuid, 'repo:o/secret-repo', $2, 'b', $3::uuid, $4, repeat('a', 40), 'running', case when $4 = 'open' then null else now() end)",
        )
        .bind(&j.id)
        .bind(number)
        .bind(&self.bot)
        .bind(state)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn get(&self, who: &str) -> (StatusCode, Value, String) {
        let path = format!("/threads/{}/progress", self.root);
        let auth = format!("Bearer {who}");
        let (s, _, b) = common::send(
            &self.base,
            Method::GET,
            &path,
            &[("authorization", &auth)],
            "",
        )
        .await;
        (s, serde_json::from_str(&b).unwrap_or(Value::Null), b)
    }

    /// 채널 목록의 상태 — 이 스레드의 것.
    async fn state(&self) -> Value {
        let (s, v, raw) = self.channel_get(&self.home).await;
        assert_eq!(s, StatusCode::OK, "{raw}");
        v["threads"][&self.root].clone()
    }

    async fn channel_get(&self, channel: &str) -> (StatusCode, Value, String) {
        let path = format!("/channels/{channel}/progress");
        let auth = [("authorization", "Bearer tp-human")];
        let (s, _, b) = common::send(&self.base, Method::GET, &path, &auth, "").await;
        (s, serde_json::from_str(&b).unwrap_or(Value::Null), b)
    }

    async fn read(&self) -> Value {
        let (s, v, raw) = self.get("tp-human").await;
        assert_eq!(s, StatusCode::OK, "{raw}");
        v
    }

    async fn kinds(&self) -> Vec<String> {
        let v = self.read().await;
        let waits = v["waits"].as_array().unwrap();
        let mut k: Vec<String> = waits
            .iter()
            .map(|w| w["kind"].as_str().unwrap().into())
            .collect();
        k.sort();
        k
    }

    async fn over(&self) {
        let drop = format!("drop owned by {0}; drop role {0}", self.role);
        sqlx::raw_sql(AssertSqlSafe(drop))
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn empty() -> Value {
    json!({ "turns": [], "waits": [], "elsewhere": false })
}

/// 다른 스레드에서 도는 턴은 누가 무엇을 하는지까지 보이고, 턴이 없으면 맡은 담당을 기다린다고 보인다.
#[tokio::test]
async fn work_in_other_threads_is_seen_from_where_it_was_asked() {
    let Some(t) = T::new("on").await else { return };
    assert_eq!(t.read().await, empty());
    let work = t.channel("tp-work", "public").await;
    let j = t.job(&work).await;
    // 같은 담당의 상관없는 스레드의 턴은 이 스레드의 것이 아니다.
    let other = t.post(&work, None, &t.human, "user", "other").await;
    t.turn(&t.bot, &work, &other).await;
    let v = t.read().await;
    assert_eq!(v["turns"], json!([]));
    let w = &v["waits"][0];
    assert_eq!(
        (
            &w["kind"],
            &w["agentAccountId"],
            &w["title"],
            &w["threadRootId"],
            &w["blocked"]
        ),
        (
            &json!("agent"),
            &json!(t.bot),
            &json!("work-title"),
            &json!(j.thread),
            &Value::Null
        )
    );
    t.run("insert into delegation_block(delegation_id, place, stage, why) values ($1::uuid, 'agent:' || $2 || '@x', 'agent', 'quota')", &[&j.id, &t.bot]).await;
    let v = t.read().await;
    assert_eq!(v["waits"][0]["blocked"]["why"], "quota", "{v}");

    t.run("insert into message(channel_id, thread_root_id, author_id, kind, body, created_at) values ($1::uuid, $2::uuid, $3::uuid, 'progress', 'old turn', now() - interval '1 hour')", &[&work, &j.thread, &t.bot]).await;
    t.turn(&t.bot, &work, &j.thread).await;
    let v = t.read().await;
    assert_eq!(v["waits"], json!([]), "도는 동안은 기다림이 아니다");
    assert_eq!(v["turns"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["turns"][0]["agentAccountId"], json!(t.bot));
    assert_eq!(
        v["turns"][0]["doing"],
        Value::Null,
        "앞 턴의 글은 쓰지 않는다"
    );
    t.post(
        &work,
        Some(&j.thread),
        &t.bot,
        "progress",
        "writing tests\nmore",
    )
    .await;
    assert_eq!(t.read().await["turns"][0]["doing"], "writing tests");
    // 이 스레드 자체의 턴은 `turns` 길의 몫이다.
    t.turn(&t.lead, &t.home, &t.root).await;
    assert_eq!(t.read().await["turns"].as_array().unwrap().len(), 1);
    // 죽은 허브의 턴은 도는 것이 아니다.
    t.run(
        "update relay_hub set seen_at = now() - interval '1 day'",
        &[],
    )
    .await;
    assert_eq!(t.kinds().await, ["agent"]);
    t.finish(&j, "reported").await;
    t.run(
        "update delegation_block set cleared_at = now(), cleared_how = 'over'",
        &[],
    )
    .await;
    assert_eq!(t.read().await, empty());
    t.over().await;
}

/// 담당이 보고하고 도는 턴이 없어도 PR 이 무엇을 기다리는지 보인다: CI → 큐 → 머지 → 배포·새 버전.
#[tokio::test]
async fn waiting_is_seen_without_a_running_turn() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("tp-work", "public").await;
    let j = t.job(&work).await;
    t.pr(&j, 7, "open").await;
    t.finish(&j, "reported").await;
    let v = t.read().await;
    assert_eq!(v["turns"], json!([]));
    let w = &v["waits"][0];
    assert_eq!(
        (&w["kind"], &w["repo"], &w["number"], &w["checks"]),
        (
            &json!("checks"),
            &json!("o/secret-repo"),
            &json!(7),
            &json!("running")
        )
    );
    t.run("insert into pr_look(scope, number, checks, in_queue) values ('repo:o/secret-repo', 7, 'passed', true)", &[]).await;
    assert_eq!(t.kinds().await, ["queue"]);
    t.run("update pr_look set in_queue = false", &[]).await;
    assert_eq!(t.kinds().await, ["merge"]);
    t.run("update pr_look set checks = 'failed'", &[]).await;
    t.run("insert into delegation_block(delegation_id, place, stage) values ($1::uuid, 'pr:o/secret-repo#7:checks', 'checks')", &[&j.id]).await;
    let v = t.read().await;
    assert_eq!(v["waits"][0]["kind"], "checks");
    assert_eq!(v["waits"][0]["checks"], "failed");
    assert_eq!(v["waits"][0]["blocked"]["stage"], "checks", "{v}");
    // 검토의 막음은 지금 head 에 대한 것일 때만 막힘이다.
    t.run(
        "update delegation_block set place = 'pr:o/secret-repo#7:review', stage = 'review'",
        &[],
    )
    .await;
    t.run(
        "insert into review_verdict (repo, pr_number, head_sha, base_ref, base_sha, gate, verdict, reviewer_id) \
         values ('o/secret-repo', 7, repeat('a', 40), 'main', repeat('a', 40), 'security', 'block', $1::uuid)",
        &[&t.lead],
    )
    .await;
    let v = t.read().await;
    assert_eq!(v["waits"][0]["blocked"]["stage"], "review", "{v}");
    t.run("update delegation_pr set head_sha = repeat('b', 40)", &[])
        .await;
    assert_eq!(t.read().await["waits"][0]["blocked"], Value::Null);

    t.run(
        "update delegation_pr set state = 'merged', ended_at = now()",
        &[],
    )
    .await;
    assert_eq!(
        t.kinds().await,
        Vec::<String>::new(),
        "나가는 곳을 모르면 말하지 않는다"
    );
    t.run("insert into pr_usable(scope, number, targets_known, server_state, release_state) values ('repo:o/secret-repo', 7, true, 'waiting', 'unknown')", &[]).await;
    let v = t.read().await;
    let known: Vec<_> = v["waits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["kind"].as_str().unwrap(), w["known"].as_bool().unwrap()))
        .collect();
    assert_eq!(known.len(), 2, "{v}");
    assert!(known.contains(&("deploy", true)) && known.contains(&("release", false)));
    t.run("update pr_usable set server_state = 'usable'", &[])
        .await;
    assert_eq!(t.kinds().await, ["release"]);
    t.run("update pr_usable set release_state = 'usable'", &[])
        .await;
    assert_eq!(t.read().await, empty());
    t.over().await;
}

/// 작업 채널을 못 보는 사람에게는 「다른 곳에서 일하는 중」만 간다 — 처음 요청한 사람이어도 같다. 볼 수 있는지는 물을 때마다 다시 본다.
#[tokio::test]
async fn work_in_a_hidden_channel_is_only_a_yes() {
    let Some(t) = T::new("on").await else { return };
    let hidden = t.channel("tp-hidden", "private").await;
    let j = t.job(&hidden).await;
    t.pr(&j, 7, "open").await;
    let masked = json!({ "turns": [], "waits": [], "elsewhere": true });
    assert_eq!(t.read().await, masked, "턴 없이 기다릴 때");
    t.turn(&t.bot, &hidden, &j.thread).await;
    t.post(&hidden, Some(&j.thread), &t.bot, "progress", "secret-doing")
        .await;
    assert_eq!(t.read().await, masked, "턴이 돌 때");
    let secrets = [
        t.bot.as_str(),
        &t.lead,
        &j.channel,
        &j.thread,
        &j.id,
        "secret-doing",
        "secret-repo",
        "work-title",
    ];
    let (_, _, raw) = t.get("tp-human").await;
    assert!(secrets.iter().all(|s| !raw.contains(s)), "{raw}");

    let join = "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)";
    t.run(join, &[&hidden, &t.human]).await;
    let v = t.read().await;
    assert_eq!(v["elsewhere"], false);
    assert_eq!(v["turns"][0]["doing"], "secret-doing");
    assert_eq!(v["waits"][0]["kind"], "checks");
    // 두 채널의 위임이 한 PR 에 이어졌으면 주인이 보이는 쪽이어도 PR 은 새지 않는다.
    t.run("delete from agent_session_live", &[]).await;
    t.run("delete from channel_member", &[]).await;
    let near = t.channel("tp-near", "public").await;
    let both = t.job(&near).await;
    t.pr(&both, 7, "open").await;
    let (_, v, raw) = t.get("tp-human").await;
    assert_eq!(v["waits"].as_array().unwrap().len(), 1, "{raw}");
    assert_eq!(v["waits"][0]["kind"], "agent");
    assert!(v["elsewhere"] == true && !raw.contains("secret"), "{raw}");
    t.finish(&both, "canceled").await;
    // 보이는 일과 섞여도 안 보이는 것은 새지 않는다.
    let open = t.channel("tp-open", "public").await;
    let seen = t.job(&open).await;
    let (_, v, raw) = t.get("tp-human").await;
    assert_eq!(v["elsewhere"], true);
    assert_eq!(v["waits"].as_array().unwrap().len(), 1, "{raw}");
    assert_eq!(v["waits"][0]["threadRootId"], json!(seen.thread));
    assert!(!raw.contains(&j.thread) && !raw.contains("secret"), "{raw}");
    t.over().await;
}

/// 지워진 글과 계정의 것은 「다른 곳에서 일하는 중」으로도 남지 않는다. 스레드 자체는 `turns` 길과 같은 판정이다.
#[tokio::test]
async fn deleted_things_and_closed_doors() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("tp-work", "public").await;
    let hidden = t.channel("tp-hidden", "private").await;
    for channel in [&work, &hidden] {
        let j = t.job(channel).await;
        t.turn(&t.bot, channel, &j.thread).await;
        assert_ne!(t.read().await, empty());
        t.run("update account set deleted_at = now(), disabled_at = now(), handle = handle || '-x' where id = $1::uuid", &[&t.bot]).await;
        assert_eq!(t.read().await, empty(), "지워진 담당");
        t.run(
            "update account set deleted_at = null, disabled_at = null where id = $1::uuid",
            &[&t.bot],
        )
        .await;
        assert_ne!(t.read().await, empty());
        t.run(
            "update message set deleted_at = now() where id = $1::uuid",
            &[&j.thread],
        )
        .await;
        assert_eq!(t.read().await, empty(), "지워진 작업 스레드");
    }
    // 멈춘 일은 남지 않는다.
    let j = t.job(&work).await;
    t.pr(&j, 7, "open").await;
    t.finish(&j, "canceled").await;
    assert_eq!(t.read().await, empty());

    t.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&t.home],
    )
    .await;
    assert_eq!(t.get("tp-human").await.0, StatusCode::FORBIDDEN);
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&t.root],
    )
    .await;
    assert_eq!(t.get("tp-human").await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.get("nobody").await.0, StatusCode::UNAUTHORIZED);
    t.over().await;
}

/// `elsewhere` 는 이 스레드에서 시작한 일의 작업 채널을 못 볼 때만 참이다. 보이는 일의 PR 에 못 보는 채널의 다른 위임이 이어져 있으면 그 PR 만 빠진다.
#[tokio::test]
async fn elsewhere_is_only_work_that_started_here() {
    let Some(t) = T::new("on").await else { return };
    let near = t.channel("tp-near", "public").await;
    let hidden = t.channel("tp-hidden", "private").await;
    let mine = t.job(&near).await;
    t.pr(&mine, 7, "open").await;
    t.finish(&mine, "reported").await;
    assert_eq!(t.kinds().await, ["checks"]);
    // 다른 요청에서 시작한 일.
    let other = t.job(&hidden).await;
    t.pr(&other, 7, "open").await;
    let elsewhere_root = t.post(&t.home, None, &t.human, "user", "other ask").await;
    t.run(
        "update team_delegation set origin_root_id = $2::uuid, created_at = created_at - interval '1 minute' where id = $1::uuid",
        &[&other.id, &elsewhere_root],
    )
    .await;
    assert_eq!(t.read().await, empty(), "다른 요청의 일");
    // 이 스레드에서 시작했지만 멈춘 일.
    t.run(
        "update team_delegation set origin_root_id = $2::uuid where id = $1::uuid",
        &[&other.id, &t.root],
    )
    .await;
    t.finish(&other, "canceled").await;
    assert_eq!(t.read().await, empty(), "멈춘 일");
    // 작업 스레드가 지워진 일.
    t.run(
        "update team_delegation_item set outcome = null, closed_at = null where delegation_id = $1::uuid",
        &[&other.id],
    )
    .await;
    assert_eq!(
        t.read().await["elsewhere"],
        true,
        "여기서 시작해 도는 숨은 일"
    );
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&other.thread],
    )
    .await;
    assert_eq!(t.read().await, empty(), "지워진 스레드의 일");
    t.over().await;
}

/// 담당 계정이 지워지면 그 일의 PR 줄도 없다. 함께 맡은 다른 담당이 살아 있으면 남는다.
#[tokio::test]
async fn a_pr_leaves_with_its_deleted_agent() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("tp-work", "public").await;
    let hidden = t.channel("tp-hidden", "private").await;
    for (n, channel) in [(7, &work), (8, &hidden)] {
        let j = t.job(channel).await;
        t.pr(&j, n, "open").await;
        t.finish(&j, "reported").await;
        assert_ne!(t.read().await, empty());
        let gone = "update account set deleted_at = now(), disabled_at = now(), handle = handle || '-x' where id = $1::uuid";
        t.run(gone, &[&t.bot]).await;
        assert_eq!(t.read().await, empty());
        t.run("insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_at) values ($1::uuid, $2::uuid, 'canceled', now())", &[&j.id, &t.lead]).await;
        assert_eq!(t.read().await, empty(), "거둔 담당은 세지 않는다");
        t.run(
            "update team_delegation_item set outcome = 'reported' where delegation_id = $1::uuid",
            &[&j.id],
        )
        .await;
        assert_ne!(t.read().await, empty());
        t.run(
            "update account set deleted_at = null, disabled_at = null where id = $1::uuid",
            &[&t.bot],
        )
        .await;
        t.run(
            "update message set deleted_at = now() where id = $1::uuid",
            &[&j.thread],
        )
        .await;
        assert_eq!(t.read().await, empty());
    }
    t.over().await;
}

/// 꺼져 있으면 길이 없는 서버와 같다.
#[tokio::test]
async fn off_is_not_found() {
    let Some(t) = T::new("off").await else { return };
    let work = t.channel("tp-work", "public").await;
    t.job(&work).await;
    assert_eq!(t.get("tp-human").await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.channel_get(&t.home).await.0, StatusCode::NOT_FOUND);
    t.over().await;
}

/// 채널 목록의 상태는 스레드 하나의 답과 같은 것을 말한다 — 못 보는 채널의 일은 막혔든 돌든 「기다림」뿐이다.
#[tokio::test]
async fn the_channel_list_says_one_state_per_thread() {
    let Some(t) = T::new("on").await else { return };
    assert_eq!(t.channel_get(&t.home).await.1, json!({ "threads": {} }));
    let work = t.channel("tp-work", "public").await;
    let j = t.job(&work).await;
    assert_eq!(t.state().await, "waiting");
    t.turn(&t.bot, &work, &j.thread).await;
    assert_eq!(t.state().await, "working");
    // 다른 스레드에서 시작한 일은 그 스레드의 것이다. 같은 작업 스레드의 같은 턴이어도 스레드마다 센다.
    let other = t.post(&t.home, None, &t.human, "user", "other").await;
    let quiet = t.post(&t.home, None, &t.human, "user", "quiet").await;
    let k = t.job(&work).await;
    t.run(
        "update team_delegation set origin_root_id = $2::uuid, thread_root_id = $3::uuid where id = $1::uuid",
        &[&k.id, &other, &j.thread],
    )
    .await;
    let v = t.channel_get(&t.home).await.1;
    assert_eq!(v["threads"][&other], "working", "{v}");
    assert_eq!(v["threads"][&t.root], "working", "{v}");
    assert_eq!(v["threads"][&quiet], Value::Null, "{v}");
    let block = "insert into delegation_block(delegation_id, place, stage, why, blocked_since) \
         values ($1::uuid, 'agent:' || $2 || '@' || now()::text, 'agent', 'silent', now() - interval '1 hour')";
    t.run("delete from agent_session_live", &[]).await;
    t.run(block, &[&j.id, &t.bot]).await;
    assert_eq!(t.state().await, "stuck");
    assert!(t.read().await["waits"][0]["blocked"].is_object());

    // 작업 채널이 닫히면 같은 막힘이 「기다림」으로만 보인다.
    t.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&work],
    )
    .await;
    assert_eq!(t.state().await, "waiting");
    let (_, _, raw) = t.channel_get(&t.home).await;
    for secret in [&work, &j.thread, &j.id, &t.bot, &t.lead] {
        assert!(!raw.contains(secret.as_str()), "{raw}");
    }
    t.turn(&t.bot, &work, &j.thread).await;
    assert_eq!(t.state().await, "waiting", "못 보는 채널에서 도는 턴");
    t.finish(&j, "reported").await;
    assert_eq!(t.state().await, Value::Null);

    // 채널 자체를 못 보면 403, 없으면 404.
    assert_eq!(t.channel_get(&work).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.channel_get(&t.root).await.0, StatusCode::NOT_FOUND);
    assert_eq!(t.channel_get("x").await.0, StatusCode::NOT_FOUND);
    // 머리 글이 지워진 스레드는 싣지 않는다.
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&other],
    )
    .await;
    let v = t.channel_get(&t.home).await.1;
    assert_eq!(v["threads"][&other], Value::Null, "{v}");
    t.over().await;
}
