//! 처음 요청한 스레드의 진행 읽기(`core/thread_progress.rs`)를 실제 Postgres 와 HTTP 로 본다: 다른 스레드의 도는 턴 · 도는 턴이 없을 때의 기다림 ·
//! 도는 턴의 위쪽 스레드 · 못 보는 채널의 가리기 · 지워진 것 · 꺼짐. 읽기 풀은 모듈이 적은 권한(`PRIVILEGES`)만 가진 역할이다 — 모자라면 500 으로 드러난다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::relay_live::{LiveOpts, SessionLive};
use harkroom_server::core::thread_progress;
use harkroom_server::core::thread_progress_signal::{Signal, Turn};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Executor, PgPool, postgres::PgPoolOptions};
use std::sync::Arc;
use std::time::Duration;

struct T {
    pool: PgPool,
    /// 모듈이 적은 권한만 가진 읽기 풀.
    read: PgPool,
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
        let app = thread_progress::routes(read.clone(), auth, cors).router;
        let base = format!("http://{}", common::serve(app).await);
        let mut t = T {
            pool,
            read,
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

    /// 권한용 일 — 부모가 없으면 사람이 그 스레드에서 시킨 뿌리 일, 있으면 `job` 이 세운 하위 일이다.
    async fn work(
        &self,
        who: &str,
        channel: &str,
        thread: &str,
        under: Option<(&str, &Job)>,
    ) -> String {
        sqlx::query_scalar(
            "insert into auth_work(id, root_id, parent_id, requester_account_id, source_message_id, channel_id, thread_root_id, \
                 assignee_account_id, delegation_id) \
             select n.id, coalesce((select p.root_id from auth_work p where p.id = $5::uuid), n.id), $5::uuid, $4::uuid, $3::uuid, $2::uuid, \
                 $3::uuid, $1::uuid, $6::uuid from (select gen_random_uuid() as id) n returning id::text",
        )
        .bind(who)
        .bind(channel)
        .bind(thread)
        .bind(&self.human)
        .bind(under.map(|u| u.0))
        .bind(under.map(|u| u.1.id.as_str()))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 그 일을 하는 턴 — 산 임대와 도는 세션.
    async fn working(&self, agent: &str, channel: &str, thread: &str, work: &str) {
        let operator = self
            .one("insert into operator(owner_account_id, name, token_hash) values ($1::uuid, gen_random_uuid()::text, gen_random_uuid()::text) returning id::text", &[&self.human])
            .await;
        self.run(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, auth_work_id) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $4::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5::uuid)",
            &[agent, &operator, channel, thread, work],
        )
        .await;
        self.turn(agent, channel, thread).await;
    }

    /// 도는 턴을 모두 끝낸다.
    async fn stop(&self) {
        self.run("delete from agent_session_live", &[]).await;
        self.run(
            "update secret_turn_lease set ended_at = now() where ended_at is null",
            &[],
        )
        .await;
    }

    /// 처음 스레드를 못 찾은 위임으로 바꾼다.
    async fn lose_origin(&self, j: &Job) {
        self.run(
            "update team_delegation set origin_channel_id = null, origin_root_id = null, origin_requester_id = null, origin_via = null where id = $1::uuid",
            &[&j.id],
        )
        .await;
    }

    async fn block(&self, j: &Job, place: &str, stage: &str) {
        self.run(
            "insert into delegation_block(delegation_id, place, stage) values ($1::uuid, $2, $3)",
            &[&j.id, place, stage],
        )
        .await;
    }

    /// 스레드 `root` 의 답과, 그 채널 목록에 선 상태.
    async fn at(&self, channel: &str, root: &str) -> (Value, Value) {
        let path = format!("/threads/{root}/progress");
        let auth = [("authorization", "Bearer tp-human")];
        let (s, _, b) = common::send(&self.base, Method::GET, &path, &auth, "").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let list = self.channel_get(channel).await.1["threads"][root].clone();
        (serde_json::from_str(&b).unwrap(), list)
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

/// 처음 → 중간 → 하위로 넘긴 일: 하위 턴이 도는 동안 처음과 중간 스레드에 다 보이고, 끝나면 처음에는 기다림이 남고 중간에서는 사라진다.
/// 위임이 처음 스레드를 못 찾았어도(예약·카드 답으로 깬 턴이 넘긴 일) 같다.
#[tokio::test]
async fn a_running_turn_is_seen_from_every_thread_above_it() {
    let Some(t) = T::new("on").await else { return };
    let (mid, low) = (
        t.channel("tp-mid", "public").await,
        t.channel("tp-low", "public").await,
    );
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&mid).await;
    let middle = t.work(&t.bot, &mid, &a.thread, Some((&top, &a))).await;
    let b = t.job(&low).await;
    t.lose_origin(&b).await;
    let helper = t.one("insert into account(handle, display_name, kind) values ('tp-helper', 'tp-helper', 'agent') returning id::text", &[]).await;
    t.run(
        "update team_delegation set lead_account_id = $2::uuid where id = $1::uuid",
        &[&b.id, &t.bot],
    )
    .await;
    t.run("update team_delegation_item set delegate_account_id = $2::uuid where delegation_id = $1::uuid", &[&b.id, &helper]).await;
    let bottom = t.work(&helper, &low, &b.thread, Some((&middle, &b))).await;
    assert_eq!(t.at(&mid, &a.thread).await, (empty(), Value::Null));

    t.working(&helper, &low, &b.thread, &bottom).await;
    for (channel, root) in [(&t.home, &t.root), (&mid, &a.thread)] {
        let (v, list) = t.at(channel, root).await;
        assert_eq!(v["turns"].as_array().unwrap().len(), 1, "{v}");
        assert_eq!(v["turns"][0]["agentAccountId"], json!(helper));
        assert_eq!(v["turns"][0]["threadRootId"], json!(b.thread));
        assert_eq!(list, "working");
    }
    // 도는 스레드 자신의 턴은 `turns` 길의 몫이다.
    assert_eq!(t.at(&low, &b.thread).await, (empty(), Value::Null));
    // 지워진 작업 스레드의 턴은 어디에도 없다.
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&b.thread],
    )
    .await;
    assert_eq!(t.at(&mid, &a.thread).await, (empty(), Value::Null));
    t.run(
        "update message set deleted_at = null where id = $1::uuid",
        &[&b.thread],
    )
    .await;

    t.stop().await;
    let (v, list) = t.at(&t.home, &t.root).await;
    assert_eq!(
        (&v["turns"], &v["waits"][0]["kind"]),
        (&json!([]), &json!("agent")),
        "{v}"
    );
    assert_eq!(list, "waiting");
    assert_eq!(t.at(&mid, &a.thread).await, (empty(), Value::Null));
    t.over().await;
}

/// 담당이 보고한 뒤 맡긴 쪽이 작업 스레드에서 정리하는 동안도 처음 스레드에 보인다.
#[tokio::test]
async fn tidying_up_after_the_report_is_seen() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("tp-work", "public").await;
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let j = t.job(&work).await;
    t.work(&t.bot, &work, &j.thread, Some((&top, &j))).await;
    t.finish(&j, "reported").await;
    assert_eq!(t.read().await, empty());
    t.working(&t.lead, &work, &j.thread, &top).await;
    let v = t.read().await;
    assert_eq!(v["turns"][0]["agentAccountId"], json!(t.lead), "{v}");
    assert_eq!(t.state().await, "working");
    t.stop().await;
    assert_eq!(t.read().await, empty());
    t.over().await;
}

/// 일의 턴이 돌면 그 일의 막힘은 빠지고, 멈추면 돌아온다. 같은 스레드의 다른 일은 그 턴 때문에 바뀌지 않는다.
#[tokio::test]
async fn a_block_steps_aside_only_for_its_own_turn() {
    let Some(t) = T::new("on").await else { return };
    let work = t.channel("tp-work", "public").await;
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&work).await;
    let fixing = t.work(&t.bot, &work, &a.thread, Some((&top, &a))).await;
    t.pr(&a, 7, "open").await;
    t.finish(&a, "reported").await;
    t.block(&a, "pr:o/secret-repo#7:checks", "checks").await;
    assert_eq!(t.read().await["waits"][0]["blocked"]["stage"], "checks");
    assert_eq!(t.state().await, "stuck");

    t.working(&t.bot, &work, &a.thread, &fixing).await;
    let v = t.read().await;
    assert_eq!(
        (&v["waits"][0]["kind"], &v["waits"][0]["blocked"]),
        (&json!("checks"), &Value::Null),
        "{v}"
    );
    assert_eq!(v["turns"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(t.state().await, "working");

    // 같은 작업 스레드에서 같은 담당이 맡은, 다른 요청의 일 — 그 일의 턴은 돌지 않는다.
    let other = t.post(&t.home, None, &t.human, "user", "other").await;
    let other_top = t.work(&t.lead, &t.home, &other, None).await;
    let b = t.job(&work).await;
    t.run("update team_delegation set origin_root_id = $2::uuid, thread_root_id = $3::uuid where id = $1::uuid", &[&b.id, &other, &a.thread]).await;
    t.work(&t.bot, &work, &a.thread, Some((&other_top, &b)))
        .await;
    let (v, list) = t.at(&t.home, &other).await;
    assert_eq!(
        (&v["turns"], &v["waits"][0]["kind"]),
        (&json!([]), &json!("agent")),
        "{v}"
    );
    assert_eq!(list, "waiting");
    t.block(&b, &format!("agent:{}@x", t.bot), "agent").await;
    assert_eq!(t.at(&t.home, &other).await.1, "stuck");
    assert_eq!(t.state().await, "working");

    t.stop().await;
    assert_eq!(t.read().await["waits"][0]["blocked"]["stage"], "checks");
    assert_eq!(t.state().await, "stuck");
    // 맡긴 쪽이 그 스레드에서 살피는 동안도 막힘이 아니다.
    t.working(&t.lead, &work, &a.thread, &top).await;
    assert_eq!(t.state().await, "working");
    assert_eq!(t.at(&t.home, &other).await.1, "stuck");
    t.over().await;
}

/// 못 보는 채널에서 턴이 돌고 멈추는 것은 처음 스레드에서도 중간 스레드에서도 드러나지 않는다.
#[tokio::test]
async fn a_hidden_turn_changes_nothing_above_it() {
    let Some(t) = T::new("on").await else { return };
    let (mid, hidden) = (
        t.channel("tp-mid", "public").await,
        t.channel("tp-hidden", "private").await,
    );
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&mid).await;
    let middle = t.work(&t.bot, &mid, &a.thread, Some((&top, &a))).await;
    let b = t.job(&hidden).await;
    let bottom = t
        .work(&t.bot, &hidden, &b.thread, Some((&middle, &b)))
        .await;
    t.block(&b, &format!("agent:{}@x", t.bot), "agent").await;
    for done in [false, true] {
        if done {
            t.finish(&a, "reported").await;
            t.finish(&b, "reported").await;
        }
        let still = (t.at(&t.home, &t.root).await, t.at(&mid, &a.thread).await);
        assert_eq!(still.1, (empty(), Value::Null));
        assert_eq!(still.0.0["elsewhere"], !done);
        t.working(&t.bot, &hidden, &b.thread, &bottom).await;
        let running = (t.at(&t.home, &t.root).await, t.at(&mid, &a.thread).await);
        assert_eq!(running, still, "끝난 일: {done}");
        t.stop().await;
    }
    // 볼 수 있게 되면 보인다.
    t.working(&t.bot, &hidden, &b.thread, &bottom).await;
    t.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&hidden, &t.human],
    )
    .await;
    assert_eq!(t.state().await, "working");
    assert_eq!(t.at(&mid, &a.thread).await.1, "working");
    t.over().await;
}

/// 채널 목록은 최근에 일을 넘긴 스레드 200개까지다. 그 밖의 스레드는 보이는 턴이 도는 동안만 더해진다.
#[tokio::test]
async fn the_channel_list_past_its_limit() {
    let Some(t) = T::new("on").await else { return };
    let (open, closed) = (
        t.channel("tp-open", "public").await,
        t.channel("tp-closed", "private").await,
    );
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&open).await;
    let in_open = t.work(&t.bot, &open, &a.thread, Some((&top, &a))).await;
    let b = t.job(&closed).await;
    let in_closed = t.work(&t.bot, &closed, &b.thread, Some((&top, &b))).await;
    t.run(
        "update team_delegation set created_at = now() - interval '1 day'",
        &[],
    )
    .await;
    // 더 최근에 일을 넘긴 스레드 200개. 저마다 기다리는 담당이 하나 있어 목록에 선다.
    t.run(
        "with head as (insert into message(channel_id, author_id, kind, body) \
                 select $1::uuid, $2::uuid, 'user', 'ask' from generate_series(1, 200) returning id), \
             work as (insert into message(channel_id, author_id, kind, body) \
                 select $3::uuid, $4::uuid, 'user', 'work' from generate_series(1, 200) returning id), \
             pair as (select h.id as head, w.id as work from (select id, row_number() over () as n from head) h \
                 join (select id, row_number() over () as n from work) w using (n)), \
             job as (insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                     origin_channel_id, origin_root_id, origin_requester_id, origin_via) \
                 select work, $4::uuid, $3::uuid, work, now() + interval '1 hour', $1::uuid, head, $2::uuid, 'human' from pair returning id) \
         insert into team_delegation_item(delegation_id, delegate_account_id) select id, $5::uuid from job",
        &[&t.home, &t.human, &open, &t.lead, &t.bot],
    )
    .await;
    let list = async || t.channel_get(&t.home).await.1;
    let before = list().await;
    assert_eq!(before["threads"].as_object().unwrap().len(), 200);
    assert_eq!(before["threads"][&t.root], Value::Null);

    t.working(&t.bot, &closed, &b.thread, &in_closed).await;
    assert_eq!(list().await, before);
    t.stop().await;
    assert_eq!(list().await, before);

    t.working(&t.bot, &open, &a.thread, &in_open).await;
    let running = list().await;
    assert_eq!(running["threads"].as_object().unwrap().len(), 201);
    assert_eq!(running["threads"][&t.root], "working");
    t.stop().await;
    assert_eq!(list().await, before);
    t.over().await;
}

/// 부모 줄이 없거나 서로 물려 있어도 답이 끝나고, 거기까지 찾은 스레드와 위임에 적힌 처음 스레드에는 보인다.
#[tokio::test]
async fn broken_and_looped_parents_end() {
    let Some(t) = T::new("on").await else { return };
    let (mid, low) = (
        t.channel("tp-mid", "public").await,
        t.channel("tp-low", "public").await,
    );
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&mid).await;
    let middle = t.work(&t.bot, &mid, &a.thread, Some((&top, &a))).await;
    let b = t.job(&low).await;
    let bottom = t.work(&t.bot, &low, &b.thread, Some((&middle, &b))).await;
    t.working(&t.bot, &low, &b.thread, &bottom).await;
    for parent in [&bottom, &t.root] {
        t.run(
            "update auth_work set parent_id = $2::uuid where id = $1::uuid",
            &[&middle, parent],
        )
        .await;
        let both = async { (t.state().await, t.at(&mid, &a.thread).await.1) };
        let got = tokio::time::timeout(std::time::Duration::from_secs(10), both).await;
        assert_eq!(
            got.expect("끝나지 않음"),
            (json!("working"), json!("working"))
        );
    }
    t.over().await;
}

/// 진행 신호를 보는 시험의 간격.
const TICK: Duration = Duration::from_millis(300);

impl T {
    fn signal(&self) -> Signal {
        let fail = Arc::new(|what: &str, e: &sqlx::Error| panic!("{what}: {e}"));
        Signal::start(self.read.clone(), self.pool.clone(), TICK, fail)
    }

    /// 지금까지 나간 진행 신호를 꺼낸다 — 스레드 머리와 받는 사람(전원이면 `None`).
    async fn sent(&self) -> Vec<(String, Option<Vec<String>>)> {
        tokio::time::sleep(TICK * 3).await;
        let rows: Vec<String> = sqlx::query_scalar(
            "with gone as (delete from event_outbox where event->>'type' = 'thread.progress.changed' returning id, event) \
             select event::text from gone order by id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        let mut out: Vec<_> = rows
            .iter()
            .map(|r| {
                let e: Value = serde_json::from_str(r).unwrap();
                let keys: Vec<&String> = e.as_object().unwrap().keys().collect();
                assert_eq!(keys, ["audience", "channelId", "rootId", "type"]);
                assert!(harkroom_server::core::events::to_workspace_event(&e));
                let to = (e["audience"] != "all")
                    .then(|| serde_json::from_value(e["audience"].clone()).unwrap());
                (e["rootId"].as_str().unwrap().to_owned(), to)
            })
            .collect();
        out.sort();
        out
    }

    async fn join(&self, channel: &str, who: &[&str]) {
        for w in who {
            self.run(
                "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
                &[channel, w],
            )
            .await;
        }
    }

    fn spot(&self, j: &Job) -> Turn {
        (self.bot.clone(), j.channel.clone(), j.thread.clone())
    }
}

fn sorted<X: Ord>(mut v: Vec<X>) -> Vec<X> {
    v.sort();
    v
}

/// 릴레이가 턴의 시작과 끝을 적으면 처음 스레드와 중간 스레드에 한 번씩 나간다. 끝날 때 임대가 먼저 끝나 있어도 같다.
#[tokio::test]
async fn a_turn_tells_every_thread_above_it() {
    let Some(t) = T::new("on").await else { return };
    let mid = t.channel("tp-mid", "public").await;
    let low = t.channel("tp-low", "public").await;
    let top = t.work(&t.lead, &t.home, &t.root, None).await;
    let a = t.job(&mid).await;
    let middle = t.work(&t.bot, &mid, &a.thread, Some((&top, &a))).await;
    let b = t.job(&low).await;
    t.lose_origin(&b).await;
    let bottom = t.work(&t.bot, &low, &b.thread, Some((&middle, &b))).await;
    t.working(&t.bot, &low, &b.thread, &bottom).await;
    t.run("delete from agent_session_live", &[]).await;
    let live = SessionLive::start(
        t.pool.clone(),
        LiveOpts {
            signal: true,
            upper: Some((t.read.clone(), TICK)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let operator = t.one("select id::text from operator limit 1", &[]).await;
    let both = sorted(vec![(t.root.clone(), None), (a.thread.clone(), None)]);
    let session = json!({ "sessionId": "s1", "channelId": low, "threadRootId": b.thread, "harness": "claude", "mode": "mention" });
    live.started(&operator, "r1", &t.bot, &session);
    live.flush().await;
    assert_eq!(t.sent().await, both, "시작");
    // 이미 있는 세션을 다시 알리면 바뀐 것이 없다.
    live.replaced(&operator, "r1", &t.bot, std::slice::from_ref(&session));
    live.flush().await;
    assert_eq!(t.sent().await, []);
    t.run("update secret_turn_lease set ended_at = now()", &[])
        .await;
    live.ended(&t.bot, "s1");
    live.flush().await;
    assert_eq!(t.sent().await, both, "끝");
    live.stop().await;
    t.over().await;
}

/// 위쪽 채널과 도는 채널을 둘 다 보는 사람만 받는다. 채널이 다르면 받는 사람 목록을 섞지 않는다.
#[tokio::test]
async fn a_signal_goes_only_to_those_who_see_both_ends() {
    let Some(t) = T::new("on").await else { return };
    let (one, two) = (t.person("tp-one").await, t.person("tp-two").await);
    let signal = t.signal();
    let (x, y) = (
        t.channel("tp-x", "private").await,
        t.channel("tp-y", "private").await,
    );
    let (a, b) = (t.job(&x).await, t.job(&y).await);
    // 아무도 못 보는 채널의 일은 신호가 없다.
    signal.changed([t.spot(&a), t.spot(&b)]);
    assert_eq!(t.sent().await, []);
    t.join(&x, &[&one, &t.bot]).await;
    t.join(&y, &[&two]).await;
    signal.changed([t.spot(&a), t.spot(&b)]);
    let apart = sorted(vec![
        (
            t.root.clone(),
            Some(sorted(vec![one.clone(), t.bot.clone()])),
        ),
        (t.root.clone(), Some(vec![two.clone()])),
    ]);
    assert_eq!(t.sent().await, apart);
    // 처음 스레드의 채널도 비공개면 두 채널에 다 든 사람만이다.
    t.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&t.home],
    )
    .await;
    t.join(&t.home, &[&one, &t.human]).await;
    signal.changed([t.spot(&a), t.spot(&b)]);
    assert_eq!(t.sent().await, [(t.root.clone(), Some(vec![one.clone()]))]);
    // 공개 채널의 일은 처음 스레드를 보는 사람 모두가 받는다.
    let c = t.job(&t.channel("tp-open", "public").await).await;
    signal.changed([t.spot(&c)]);
    assert_eq!(
        t.sent().await,
        [(t.root.clone(), Some(sorted(vec![one, t.human.clone()])))]
    );
    // 지워진 스레드에는 보내지 않는다.
    t.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&t.root],
    )
    .await;
    signal.changed([t.spot(&c)]);
    assert_eq!(t.sent().await, []);
    t.over().await;
}

/// 한꺼번에 바뀐 여러 턴은 스레드마다 신호 하나다. 위임과 무관한 에이전트의 턴과, 꺼진 동안의 턴은 나가지 않는다.
#[tokio::test]
async fn many_turns_at_once_are_one_signal() {
    let Some(t) = T::new("on").await else { return };
    let signal = t.signal();
    let low = t.channel("tp-low", "public").await;
    let mut turns = vec![];
    for _ in 0..20 {
        turns.push(t.spot(&t.job(&low).await));
    }
    t.sent().await;
    signal.changed(turns.clone());
    assert_eq!(t.sent().await, [(t.root.clone(), None)]);
    let stranger = t.person("tp-stranger").await;
    signal.changed([(stranger, turns[0].1.clone(), turns[0].2.clone())]);
    assert_eq!(t.sent().await, []);
    t.over().await;
}

#[tokio::test]
async fn off_sends_nothing() {
    let Some(t) = T::new("off").await else { return };
    let signal = t.signal();
    let j = t.job(&t.channel("tp-low", "public").await).await;
    signal.changed([t.spot(&j)]);
    assert_eq!(t.sent().await, []);
    t.over().await;
}
