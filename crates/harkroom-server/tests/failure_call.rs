//! 되풀이된 실패로 부르기(318, `core/failure_call.rs`)를 실제 스키마에서 본다: 한 회차에 한 번(훑기 둘·끊김) · 전체 상한과 알림 ·
//! 보내기 직전의 판정 · 「다시 남」 · 부른 턴이 뜨지 못한 때의 알림 · 문장을 옮기지 않음 · `shadow` 는 아무것도 하지 않음 · 위임장 없음 · 문서의 GRANT.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 시험마다 프로세스가 따로라 env 를 다투지 않는다.
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{failure_call, failure_repeat};
use harkroom_server::loops::automation;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

const SECRET: &str = "비밀 문장";

struct T {
    pool: PgPool,
    st: PostState,
    owner: String,
    bot: String,
    ch: String,
    closed: String,
    automation: String,
}

impl T {
    async fn new(value: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe { std::env::set_var("HARKROOM_FAILURE_REPEAT", value) };
        failure_repeat::enable();
        failure_call::enable();
        let pool = PgPool::connect(&url).await.unwrap();
        let st = PostState {
            read: pool.clone(),
            write: pool.clone(),
            implicit_ok: false,
        };
        let mut t = T {
            pool,
            st,
            owner: String::new(),
            bot: String::new(),
            ch: String::new(),
            closed: String::new(),
            automation: String::new(),
        };
        t.owner = t.one("insert into account(handle, display_name, kind, login_id) values ('fc-owner', 'o', 'human', 'fc-owner') returning id::text", &[]).await;
        t.bot = t.one("insert into account(handle, display_name, kind) values ('fc-bot', 'b', 'agent') returning id::text", &[]).await;
        t.exec(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&t.bot, &t.owner],
        )
        .await;
        let channel = "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text";
        t.ch = t.one(channel, &["fc-open", "public", &t.owner]).await;
        t.closed = t.one(channel, &["fc-closed", "private", &t.owner]).await;
        t.exec(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&t.closed, &t.owner],
        )
        .await;
        t.automation = t.automation("a").await;
        Some(t)
    }

    async fn automation(&self, name: &str) -> String {
        let trigger = json!({"kind":"failure","channelIds":[self.ch, self.closed]}).to_string();
        self.one(
            "insert into automation(owner_id, channel_id, name, body, trigger, approved_at, mandate_session_at) \
             values ($1::uuid, $2::uuid, $3, '@fc-bot 봐 줘', $4::jsonb, now(), now()) returning id::text",
            &[&self.owner, &self.ch, name, &trigger],
        )
        .await
    }

    async fn one(&self, sql: &'static str, binds: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sql);
        for b in binds {
            q = q.bind((*b).to_owned());
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn exec(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind((*b).to_owned());
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// `minutes` 분 전에 선 새 스레드의 실패 글. `exit` 가 다르면 원인도 다르다.
    async fn fail(&self, channel: &str, minutes: i64, reason: &str) -> String {
        let meta = json!({"kind":"failure","failureFrom":"runner","failure":{"what":"멘션에 답하지 못하고 턴이 끝났다",
            "reason":format!("{reason} {SECRET}"),"retryable":true}});
        self.one(
            "insert into message(channel_id, author_id, body, kind, meta, created_at) \
             values ($1::uuid, $2::uuid, $3, 'user', $4::jsonb, now() - make_interval(mins => $5::int)) returning id::text",
            &[channel, &self.bot, SECRET, &meta.to_string(), &minutes.to_string()],
        )
        .await
    }

    async fn repeat(&self, reason: &str) {
        for m in [1, 2, 3] {
            self.fail(&self.ch, m, reason).await;
        }
    }

    /// 도는 서버의 스위치를 바꾼다.
    async fn switch(&self, value: &str) {
        self.exec(
            "insert into switch_value (key, scope, value) values ('HARKROOM_FAILURE_REPEAT', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[value],
        )
        .await;
        harkroom_server::core::switches::reload(&self.pool)
            .await
            .unwrap();
    }

    async fn sweep(&self) {
        failure_repeat::sweep(&self.pool).await.unwrap();
    }

    async fn deliver(&self) {
        automation::sweep(&self.pool, &self.st).await.unwrap();
    }

    /// (원인, 회차 상태) — 넣은 차례.
    async fn runs(&self) -> Vec<(String, String)> {
        sqlx::query_as("select payload->'failure'->>'cause', status || coalesce(':' || error, '') from automation_run order by created_at, event_key")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// 자동화 글 — (id, 스레드 머리, 본문).
    async fn posts(&self) -> Vec<(String, Option<String>, String)> {
        sqlx::query_as("select id::text, thread_root_id::text, body from message where meta ? 'automation' order by seq")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// 서버의 알림 줄 — (스레드 머리, 본문).
    async fn lines(&self) -> Vec<(Option<String>, String)> {
        sqlx::query_as("select thread_root_id::text, body from message where meta ?| array['failureAlert','failureNote'] order by seq")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// 하루 상한에 걸렸다는 줄만.
    async fn held(&self) -> Vec<(Option<String>, String)> {
        let mut lines = self.lines().await;
        lines.retain(|(_, body)| body.starts_with('⏸'));
        lines
    }

    /// 부름의 시각을 옛일로 — 상한이 다시 열린다.
    async fn age_calls(&self, minutes: i32) {
        sqlx::query("update failure_call set at = at - make_interval(mins => $1)")
            .bind(minutes)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

fn run(cause: &str, status: &str) -> (String, String) {
    (cause.into(), status.into())
}

const EXITED: &str = "harness 종료 1:";
const SILENT: &str = "harness 무발화 9";
const STALLED: &str = "harness 정지 9";
const DISK: &str = "디스크가 가득 차 9";

#[tokio::test]
async fn shadow_calls_nobody_and_writes_no_post() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    t.repeat(EXITED).await;
    let before = t.count("select count(*) from message").await;
    t.sweep().await;
    t.deliver().await;
    assert_eq!(t.count("select count(*) from failure_incident").await, 1);
    assert_eq!(t.runs().await, []);
    assert_eq!(t.count("select count(*) from failure_call").await, 0);
    assert_eq!(t.count("select count(*) from message").await, before);
}

#[tokio::test]
async fn two_servers_sweeping_together_call_once() {
    let Some(t) = T::new("on").await else { return };
    let ids = [
        t.fail(&t.ch, 1, EXITED).await,
        t.fail(&t.ch, 2, EXITED).await,
        t.fail(&t.closed, 3, EXITED).await,
    ];
    let (a, b, c) = tokio::join!(
        failure_repeat::sweep(&t.pool),
        failure_repeat::sweep(&t.pool),
        failure_repeat::sweep(&t.pool)
    );
    a.unwrap();
    b.unwrap();
    c.unwrap();
    assert_eq!(t.runs().await, [run("harness_exited", "pending")]);
    let (a, b) = tokio::join!(
        automation::sweep(&t.pool, &t.st),
        automation::sweep(&t.pool, &t.st)
    );
    a.unwrap();
    b.unwrap();
    t.sweep().await;
    t.deliver().await;
    assert_eq!(t.runs().await, [run("harness_exited", "sent")]);
    let posts = t.posts().await;
    assert_eq!(posts.len(), 1);
    let (id, root, body) = &posts[0];
    assert_eq!(root, &None);
    assert!(
        body.contains("봐 줘\n\n**같은 실패가 되풀이됐다**\n- 원인: `harness_exited`\n- 횟수: 3번\n- 시각(UTC): "),
        "{body}"
    );
    for id in &ids {
        assert!(body.contains(&format!("harkroom://message/{id}")), "{body}");
    }
    assert!(!body.contains(SECRET));
    let place = t
        .one("select thread_root_id::text from failure_incident", &[])
        .await;
    assert_eq!(&place, id);
    // 에이전트는 자동화 글로 깨어난다.
    assert_eq!(
        t.count("select count(*) from wake where origin = 'automation'")
            .await,
        1
    );
}

#[tokio::test]
async fn a_cut_before_or_after_the_call_still_calls_once() {
    let Some(t) = T::new("on").await else { return };
    t.repeat(EXITED).await;
    // 부름을 적는 순간에 끊긴다 — 문제를 연 것도 함께 되돌아간다.
    t.exec("create function fc_cut() returns trigger language plpgsql as $$ begin raise exception 'cut'; end $$", &[]).await;
    t.exec("create trigger fc_cut before insert on failure_call for each row execute function fc_cut()", &[]).await;
    assert!(failure_repeat::sweep(&t.pool).await.is_err());
    assert_eq!(t.count("select count(*) from failure_incident").await, 0);
    assert_eq!(t.runs().await, []);
    t.exec("drop trigger fc_cut on failure_call", &[]).await;
    // 넣은 뒤 보내기 전에 끊겼다가 다시 뜬다.
    t.sweep().await;
    t.sweep().await;
    t.deliver().await;
    // 글이 선 뒤 회차를 닫기 전에 끊긴 꼴.
    t.exec(
        "update automation_run set status = 'pending', message_id = null, finished_at = null",
        &[],
    )
    .await;
    t.exec("update failure_incident set thread_root_id = null", &[])
        .await;
    t.sweep().await;
    t.deliver().await;
    assert_eq!(t.runs().await, [run("harness_exited", "sent")]);
    let posts = t.posts().await;
    assert_eq!(posts.len(), 1);
    assert_eq!(
        t.one("select thread_root_id::text from failure_incident", &[])
            .await,
        posts[0].0
    );
}

#[tokio::test]
async fn the_whole_server_calls_every_ten_minutes_and_six_times_a_day() {
    let Some(t) = T::new("on").await else { return };
    t.repeat(EXITED).await;
    t.repeat(SILENT).await;
    // 자동화가 둘이어도 상한은 하나다.
    t.automation("b").await;
    // 다른 서버가 방금 부르고 아직 커밋하지 않았다 — 기다렸다가 그 부름까지 센다.
    let mut other = t.pool.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('failure.repeat.call', 0))")
        .execute(&mut *other)
        .await
        .unwrap();
    sqlx::query(
        "insert into failure_call(automation_id, cause, round) values (gen_random_uuid(), 'x', 1)",
    )
    .execute(&mut *other)
    .await
    .unwrap();
    let pool = t.pool.clone();
    let waiting = tokio::spawn(async move { failure_repeat::sweep(&pool).await });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    other.commit().await.unwrap();
    waiting.await.unwrap().unwrap();
    assert_eq!(t.runs().await, [], "다른 서버의 부름도 상한에 든다");
    t.exec("delete from failure_call", &[]).await;
    t.sweep().await;
    t.sweep().await;
    assert_eq!(t.runs().await.len(), 1);
    t.age_calls(9).await;
    t.sweep().await;
    assert_eq!(t.runs().await.len(), 1, "10분이 안 됐다");
    for n in 2..=4 {
        t.age_calls(10).await;
        t.sweep().await;
        assert_eq!(t.runs().await.len(), n);
    }
    assert_eq!(t.held().await, [], "간격에 걸린 것은 알리지 않는다");
    // 자동화를 지워도 쓴 횟수는 남는다.
    t.exec("delete from automation where name = 'b'", &[]).await;
    assert_eq!(t.count("select count(*) from failure_call").await, 4);
    t.exec("insert into failure_call(automation_id, cause, round) select gen_random_uuid(), 'x', g from generate_series(1, 2) g", &[]).await;
    t.age_calls(60).await;
    t.repeat(STALLED).await;
    t.repeat(DISK).await;
    let before = t.runs().await.len();
    for _ in 0..3 {
        t.sweep().await;
    }
    assert_eq!(t.runs().await.len(), before, "하루 여섯 번이 찼다");
    let lines = t.held().await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    let (root, body) = &lines[0];
    assert_eq!(root, &None);
    assert!(
        body.contains("원인 2개: `")
            && body.contains("`harness_stalled` 3번")
            && body.contains("`disk_full` 3번")
            && body.contains(&t.owner),
        "{body}"
    );
    // 주인에게는 닿고 에이전트는 깨우지 않는다.
    let told: i64 = sqlx::query_scalar("select count(*) from inbox i join message m on m.id = i.message_id where i.account_id = $1::uuid and m.body like '⏸%'")
        .bind(&t.owner)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(told, 1);
    assert_eq!(t.count("select count(*) from wake w join message m on m.id = w.message_id where m.meta ? 'failureAlert'").await, 0);
    // 자리가 나면 이어서 부른다.
    t.age_calls(24 * 60).await;
    t.sweep().await;
    assert_eq!(t.runs().await.len(), before + 1);
}

#[tokio::test]
async fn it_looks_again_right_before_posting() {
    let Some(t) = T::new("on").await else { return };
    let reset = || async {
        t.exec("delete from failure_call", &[]).await;
        t.exec("delete from failure_incident", &[]).await;
        t.exec("delete from automation_run", &[]).await;
        t.sweep().await;
        assert_eq!(t.runs().await, [run("harness_exited", "pending")]);
    };
    for m in [1, 2, 3] {
        t.fail(&t.closed, m, EXITED).await;
    }
    reset().await;
    t.switch("shadow").await;
    t.deliver().await;
    assert_eq!(
        t.runs().await,
        [run("harness_exited", "skipped:failure_switch_off")]
    );
    t.switch("on").await;
    for (off, back) in [
        (
            "update automation set enabled = false",
            "update automation set enabled = true",
        ),
        (
            "update automation set approved_at = null",
            "update automation set approved_at = now()",
        ),
        (
            "update automation set trigger = jsonb_set(trigger, '{kind}', '\"webhook\"')",
            "update automation set trigger = jsonb_set(trigger, '{kind}', '\"failure\"')",
        ),
    ] {
        reset().await;
        t.exec(off, &[]).await;
        t.deliver().await;
        assert_eq!(
            t.runs().await,
            [run("harness_exited", "skipped:failure_automation_off")],
            "{off}"
        );
        t.exec(back, &[]).await;
    }
    // 그 사이 주인이 비공개 채널에서 나갔다 — 링크도 횟수도 싣지 않는다.
    reset().await;
    t.exec(
        "delete from channel_member where channel_id = $1::uuid",
        &[&t.closed],
    )
    .await;
    t.deliver().await;
    assert_eq!(
        t.runs().await,
        [run("harness_exited", "skipped:failure_nothing_to_show")]
    );
    assert_eq!(t.posts().await, []);
    // 자동화는 멈추지 않는다.
    assert_eq!(
        t.count("select count(*) from automation where enabled")
            .await,
        1
    );
}

#[tokio::test]
async fn a_new_round_goes_into_the_same_thread() {
    let Some(t) = T::new("on").await else { return };
    t.repeat(EXITED).await;
    t.sweep().await;
    t.deliver().await;
    // 하루 넘게 이어지면 횟수 한 줄 — 하루에 한 번이고 아무도 깨우지 않는다.
    t.age_calls(25 * 60).await;
    t.sweep().await;
    t.sweep().await;
    let root = t.posts().await[0].0.clone();
    assert_eq!(
        t.lines().await,
        [(
            Some(root.clone()),
            "아직 이어지고 있다: `harness_exited`, 이 회차에 모두 3번".to_owned()
        )]
    );
    assert_eq!(t.count("select count(*) from wake").await, 1);
    // 하루 조용하면 닫히고, 다시 되풀이되면 같은 스레드에 잇는다.
    t.exec("update message set created_at = created_at - interval '2 days' where meta->>'kind' = 'failure'", &[]).await;
    t.exec("update failure_hit set at = at - interval '2 days'", &[])
        .await;
    t.exec("update failure_incident set first_at = first_at - interval '2 days', last_at = last_at - interval '2 days'", &[]).await;
    t.sweep().await;
    assert_eq!(t.runs().await.len(), 1);
    t.repeat(EXITED).await;
    t.sweep().await;
    t.deliver().await;
    let posts = t.posts().await;
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[1].1.as_ref(), Some(&root));
    assert!(posts[1].2.contains("**다시 남 (2회차)**"), "{}", posts[1].2);
    // 문제 스레드 안의 실패는 새 부름을 낳지 않는다.
    for m in [1, 2, 3] {
        let id = t.fail(&t.ch, m, SILENT).await;
        t.exec(
            "update message set thread_root_id = $2::uuid where id = $1::uuid",
            &[&id, &root],
        )
        .await;
    }
    t.age_calls(60).await;
    t.sweep().await;
    assert_eq!(t.runs().await.len(), 2);
}

#[tokio::test]
async fn the_owner_is_told_once_when_the_called_turn_does_not_run() {
    let Some(t) = T::new("on").await else { return };
    let op = t.one("insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'o', 'fc') returning id::text", &[&t.owner]).await;
    let start = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         select md5(m.id::text), $1::uuid, $2::uuid, m.id, m.channel_id, coalesce(m.thread_root_id, m.id), now() + interval '1 hour' from message m where m.id = $3::uuid";
    let reply = "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, created_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', $4::jsonb, now() - interval '2 minutes')";
    let failure = json!({"kind":"failure","failure":{"what":"w","reason":"r"}}).to_string();
    // 문제 하나를 새로 열어 부르고, 그 글을 준다. 앞 문제는 치운다.
    let call = || async {
        for sql in [
            "delete from failure_call",
            "delete from failure_incident",
            "delete from failure_hit",
            "delete from automation_run",
            "delete from idempotency_key",
            "update message set meta = '{}' where meta ? 'failureAlert'",
        ] {
            t.exec(sql, &[]).await;
        }
        t.sweep().await;
        t.deliver().await;
        t.posts().await.pop().unwrap().0
    };
    t.repeat(EXITED).await;
    // 1. 시작하지 못했다 — 10분이 지나야 알리고, 한 번만 알린다.
    let root = call().await;
    t.age_calls(9).await;
    t.sweep().await;
    assert_eq!(t.lines().await, []);
    t.age_calls(1).await;
    let (a, b) = tokio::join!(
        failure_repeat::sweep(&t.pool),
        failure_repeat::sweep(&t.pool)
    );
    a.unwrap();
    b.unwrap();
    t.age_calls(60).await;
    t.sweep().await;
    let lines = t.lines().await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].0.as_ref(), Some(&root));
    assert!(
        lines[0].1.contains("`harness_exited`")
            && lines[0].1.contains("10분 안에 시작하지 못했다")
            && lines[0].1.contains(&t.owner),
        "{}",
        lines[0].1
    );
    assert_eq!(t.count("select count(*) from inbox i join message m on m.id = i.message_id join account a on a.id = i.account_id where m.meta ? 'failureAlert' and a.handle = 'fc-owner'").await, 1);
    // 2. 시작한 턴은 오래 걸려도 알리지 않고, 다시 시도하는 동안(허가가 살아 있다)에도 알리지 않는다. 끝나면 알린다.
    let root = call().await;
    t.exec(start, &[&t.bot, &op, &root]).await;
    t.age_calls(60).await;
    t.sweep().await;
    t.exec(reply, &[&t.ch, &root, &t.bot, &failure]).await;
    t.sweep().await;
    assert_eq!(t.lines().await, []);
    t.exec("update secret_turn_lease set ended_at = now()", &[])
        .await;
    t.sweep().await;
    t.sweep().await;
    let lines = t.lines().await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].1.contains("부른 턴이 실패로 끝났다"),
        "{}",
        lines[0].1
    );
    // 3. 실패한 뒤 답했거나 사람이 멈췄으면 알리지 않는다.
    let canceled = json!({"kind":"failure","failure":{"what":"w","code":"canceled"}}).to_string();
    for last in ["{}", canceled.as_str()] {
        let root = call().await;
        t.exec(start, &[&t.bot, &op, &root]).await;
        t.exec("update secret_turn_lease set ended_at = now()", &[])
            .await;
        t.exec(reply, &[&t.ch, &root, &t.bot, &failure]).await;
        t.exec(reply, &[&t.ch, &root, &t.bot, last]).await;
        t.age_calls(60).await;
        t.sweep().await;
        assert_eq!(t.lines().await, [], "{last}");
    }
    // 4. 글이 서지 못한 회차는 채널에 알리고, 주인이 끈 것은 알리지 않는다.
    for (status, told) in [("failed", 1), ("skipped", 0)] {
        call().await;
        sqlx::query("update automation_run set status = $1, message_id = null")
            .bind(status)
            .execute(&t.pool)
            .await
            .unwrap();
        t.age_calls(11).await;
        t.sweep().await;
        let lines = t.lines().await;
        assert_eq!(lines.len(), told, "{status} {lines:?}");
        assert!(lines.iter().all(|(root, _)| root.is_none()));
    }
}

/// 마이그레이션 머리글의 GRANT 가 새 표에 필요한 권한을 다 준다.
#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("on").await else { return };
    let role = format!("fc_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/318_failure_call.sql")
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
    let new = failure_call::PRIVILEGES
        .iter()
        .filter(|(table, _)| table.starts_with("failure_"));
    for (table, privilege) in new {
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

#[test]
fn a_failure_run_gets_no_mandate() {
    let all: Value = serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let sql = all["turn_lease_automation_run"].as_str().unwrap();
    let kinds: Vec<&str> = sql
        .split("r.trigger_kind = '")
        .skip(1)
        .map(|s| s.split('\'').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["schedule", "manual"],
        "위임장을 받는 회차의 종류가 늘었다"
    );
    assert!(!kinds.contains(&failure_call::KIND));
}
