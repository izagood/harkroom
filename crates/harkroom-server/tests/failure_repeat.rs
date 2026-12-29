//! 되풀이 실패 세기(315, `core/failure_repeat.rs`)를 실제 스키마에서 본다: 서버의 표지가 있는 글만 · 같은 1분은 한 번 · 다시 훑어도 한 번 ·
//! 지켜보는 채널만 · 주인이 못 보게 된 채널과 꺼진 자동화 · 닫힘과 다음 회차 · 문장을 옮기지 않음 · 꺼짐 · 문서의 GRANT.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 시험마다 프로세스가 따로라 env 를 다투지 않는다.
use harkroom_server::auth::Account;
use harkroom_server::core::failure_repeat::{self, sweep};
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

const SECRET: &str = "비밀 문장";

struct T {
    pool: PgPool,
    owner: String,
    bot: String,
    open: String,
    closed: String,
    automation: String,
}

/// (원인, 회차, 횟수, 열려 있나)
type Incident = (String, i32, i32, bool);

fn incident(cause: &str, round: i32, hits: i32, open: bool) -> Incident {
    (cause.into(), round, hits, open)
}

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe { std::env::set_var("HARKROOM_FAILURE_REPEAT", switch) };
        failure_repeat::enable();
        let mut t = T {
            pool: PgPool::connect(&url).await.unwrap(),
            owner: String::new(),
            bot: String::new(),
            open: String::new(),
            closed: String::new(),
            automation: String::new(),
        };
        t.owner = t.one("insert into account(handle, display_name, kind, login_id) values ('fr-owner', 'o', 'human', 'fr-owner') returning id::text", &[]).await;
        t.bot = t.one("insert into account(handle, display_name, kind) values ('fr-bot', 'b', 'agent') returning id::text", &[]).await;
        let channel = "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', $2, $3::uuid) returning id::text";
        t.open = t.one(channel, &["fr-open", "public", &t.owner]).await;
        t.closed = t.one(channel, &["fr-closed", "private", &t.owner]).await;
        t.exec(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&t.closed, &t.owner],
        )
        .await;
        let trigger = json!({"kind":"failure","channelIds":[t.open, t.closed]}).to_string();
        t.automation = t
            .one(
                "insert into automation(owner_id, channel_id, name, body, trigger, approved_at) \
             values ($1::uuid, $2::uuid, 'a', '@fr-bot', $3::jsonb, now()) returning id::text",
                &[&t.owner, &t.open, &trigger],
            )
            .await;
        Some(t)
    }

    async fn one(&self, sql: &'static str, binds: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sql);
        for b in binds {
            q = q.bind((*b).to_owned());
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn exec(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind((*b).to_owned());
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// `minutes` 분 전에 선 새 스레드의 실패 글(원인은 `harness_exited`).
    async fn fail(&self, channel: &str, minutes: i64, extra: Value) -> String {
        let mut meta = json!({"kind":"failure","failure":{"what":"멘션에 답하지 못하고 턴이 끝났다",
            "reason":format!("harness 종료 1: {SECRET}"),"retryable":true}});
        for (k, v) in extra.as_object().unwrap() {
            meta[k] = v.clone();
        }
        self.one(
            "insert into message(channel_id, author_id, body, kind, meta, created_at) \
             values ($1::uuid, $2::uuid, $3, 'user', $4::jsonb, now() - make_interval(mins => $5::int)) returning id::text",
            &[channel, &self.bot, SECRET, &meta.to_string(), &minutes.to_string()],
        ).await
    }

    async fn sweep(&self) {
        sweep(&self.pool).await.unwrap();
    }

    async fn incidents(&self) -> Vec<Incident> {
        sqlx::query_as(
            "select cause, round, hits, closed_at is null from failure_incident order by cause",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn hits(&self) -> i64 {
        sqlx::query_scalar("select count(*) from failure_hit")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// 지난 일을 `hours` 시간 더 옛일로 만든다.
    async fn age(&self, hours: i32) {
        for sql in [
            "update message set created_at = created_at - make_interval(hours => $1)",
            "update failure_hit set at = at - make_interval(hours => $1)",
            "update failure_incident set first_at = first_at - make_interval(hours => $1), last_at = last_at - make_interval(hours => $1)",
        ] {
            sqlx::query(sql)
                .bind(hours)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }
}

fn runner() -> Value {
    json!({"failureFrom":"runner"})
}

#[tokio::test]
async fn only_failures_the_server_marked_are_counted_once() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    // 표지가 없는 글과 턴이 쓴 글은 세지 않는다.
    for m in [0, 5, 10, 15] {
        t.fail(&t.open, m, json!({})).await;
        t.fail(&t.open, m, json!({"failureFrom":"runner","turnId":"t"}))
            .await;
        t.fail(&t.open, m, json!({"failureFrom":"other"})).await;
    }
    t.sweep().await;
    assert_eq!((t.hits().await, t.incidents().await), (0, vec![]));
    t.fail(&t.open, 1, runner()).await;
    t.fail(&t.closed, 6, json!({"failureFrom":"server"})).await;
    t.sweep().await;
    assert_eq!(
        (t.hits().await, t.incidents().await),
        (2, vec![]),
        "두 번은 되풀이가 아니다"
    );
    t.fail(&t.open, 11, runner()).await;
    // 훑기 둘이 겹쳐도 한 번만 센다.
    let (a, b) = tokio::join!(sweep(&t.pool), sweep(&t.pool));
    a.unwrap();
    b.unwrap();
    t.sweep().await;
    assert_eq!(
        (t.hits().await, t.incidents().await),
        (3, vec![incident("harness_exited", 1, 3, true)])
    );
    t.fail(&t.open, 0, runner()).await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 4, true)]
    );
    // 표 어디에도 실패 글의 문장이 없다.
    let copied: bool = sqlx::query_scalar(
        "select exists (select 1 from failure_hit h where h::text like '%' || $1 || '%') \
             or exists (select 1 from failure_incident i where i::text like '%' || $1 || '%')",
    )
    .bind(SECRET)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(!copied);
}

#[tokio::test]
async fn one_thread_in_one_minute_is_one_and_five_in_a_day_is_enough() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    let root = t.fail(&t.open, 0, json!({})).await;
    let burst = "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, created_at) \
         select m.channel_id, m.id, m.author_id, 'x', 'user', m.meta || '{\"failureFrom\":\"runner\"}', date_trunc('minute', now()) - interval '1 minute' \
           from message m, generate_series(1, 15) where m.id = $1::uuid";
    t.exec(burst, &[&root]).await;
    t.sweep().await;
    assert_eq!((t.hits().await, t.incidents().await), (15, vec![]));
    // 1시간에 3번은 안 되지만 하루에 5번이다.
    for hours in [5, 10, 15] {
        t.fail(&t.open, hours * 60, runner()).await;
    }
    t.sweep().await;
    assert_eq!(t.incidents().await, []);
    t.fail(&t.open, 20 * 60, runner()).await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 5, true)]
    );
}

#[tokio::test]
async fn each_sweep_looks_at_the_automation_and_the_channel_again() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    let other = t.one("insert into channel(name, kind, visibility, created_by) values ('fr-other', 'standard', 'public', $1::uuid) returning id::text", &[&t.owner]).await;
    for m in [1, 2, 3] {
        t.fail(&other, m, runner()).await;
        t.fail(&t.closed, m, runner()).await;
    }
    // 저장한 뒤에 나간 비공개 채널은 세지 않는다.
    t.exec(
        "delete from channel_member where channel_id = $1::uuid",
        &[&t.closed],
    )
    .await;
    t.sweep().await;
    assert_eq!((t.hits().await, t.incidents().await), (0, vec![]));
    t.exec(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&t.closed, &t.owner],
    )
    .await;
    for (off, on) in [
        (
            "update automation set enabled = false",
            "update automation set enabled = true",
        ),
        (
            "update automation set approved_at = null",
            "update automation set approved_at = now()",
        ),
        (
            "update automation set deleted_at = now()",
            "update automation set deleted_at = null",
        ),
        (
            "update account set disabled_at = now() where handle = 'fr-owner'",
            "update account set disabled_at = null where handle = 'fr-owner'",
        ),
    ] {
        t.exec(off, &[]).await;
        t.sweep().await;
        assert_eq!(t.hits().await, 0, "{off}");
        t.exec(on, &[]).await;
    }
    // 껐다 켠 뒤에도 채널을 다시 본다: 이미 센 실패가 있어도 못 보는 채널이면 문제를 열지 않는다.
    t.exec(
        "delete from channel_member where channel_id = $1::uuid",
        &[&t.closed],
    )
    .await;
    t.exec("insert into failure_hit select id, channel_id, id, 'harness_exited', true, created_at from message where channel_id = $1::uuid", &[&t.closed]).await;
    t.sweep().await;
    assert_eq!(t.incidents().await, []);
    t.exec(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&t.closed, &t.owner],
    )
    .await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 3, true)]
    );
}

#[tokio::test]
async fn a_quiet_day_closes_and_the_next_repeat_is_a_new_round() {
    let Some(t) = T::new("on").await else { return };
    for m in [1, 2, 3] {
        t.fail(&t.open, m, runner()).await;
    }
    t.sweep().await;
    t.age(23).await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 3, true)],
        "하루가 안 됐다"
    );
    t.age(2).await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 3, false)]
    );
    t.fail(&t.open, 0, runner()).await;
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 1, 3, false)],
        "한 번으로는 다시 열지 않는다"
    );
    for m in [1, 2] {
        t.fail(&t.open, m, runner()).await;
    }
    t.sweep().await;
    assert_eq!(
        t.incidents().await,
        [incident("harness_exited", 2, 3, true)]
    );
    // 문제 스레드 안에서 난 실패는 그 문제에 더하지 않는다.
    let root = t.fail(&t.open, 4, json!({})).await;
    t.exec(
        "update failure_incident set thread_root_id = $1::uuid",
        &[&root],
    )
    .await;
    t.exec(
        "update message set meta = meta || '{\"failureFrom\":\"runner\"}' where id = $1::uuid",
        &[&root],
    )
    .await;
    t.sweep().await;
    assert_eq!(
        (t.hits().await, t.incidents().await),
        (7, vec![incident("harness_exited", 2, 3, true)])
    );
    // 오래된 줄은 지운다.
    t.age(24 * 31).await;
    t.sweep().await;
    assert_eq!(t.hits().await, 0);
}

#[tokio::test]
async fn off_writes_nothing() {
    let Some(t) = T::new("off").await else { return };
    for m in [1, 2, 3] {
        t.fail(&t.open, m, runner()).await;
    }
    t.sweep().await;
    assert_eq!((t.hits().await, t.incidents().await), (0, vec![]));
}

/// `message.fail` 이 적는 표지: 러너의 통지에만 있고, 턴의 요청·오퍼레이터를 거치지 않은 요청·사람·인자로 넣은 값에는 없다.
#[tokio::test]
async fn only_the_runner_notice_gets_the_mark() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    let st = PostState {
        read: t.pool.clone(),
        write: t.pool.clone(),
        implicit_ok: true,
    };
    let account = |id: &str, kind: &str| Account {
        id: id.into(),
        handle: "fr".into(),
        display_name: "fr".into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let (bot, human) = (account(&t.bot, "agent"), account(&t.owner, "human"));
    let uuid = "11111111-1111-4111-8111-111111111111";
    for (me, cause, turn, operator, want) in [
        (&bot, None, None, true, Some("runner")),
        (&bot, None, Some(uuid), true, None),
        (&bot, Some(uuid), None, true, None),
        (&bot, None, None, false, None),
        (&human, None, None, true, None),
    ] {
        let args =
            json!({"channelId": t.open, "body": "x", "retryable": true, "failureFrom": "runner"});
        answer_fail(&st, me, &args, cause, turn, operator)
            .await
            .expect("posted");
        let got: Option<String> = sqlx::query_scalar(
            "select meta->>'failureFrom' from message order by seq desc limit 1",
        )
        .fetch_one(&t.pool)
        .await
        .unwrap();
        assert_eq!(
            got.as_deref(),
            want,
            "{} {cause:?} {turn:?} {operator}",
            me.kind
        );
    }
}

/// 마이그레이션 머리글의 GRANT 가 새 표와 `automation` 의 칸에 필요한 권한을 다 준다(나머지 표는 앞 묶음이 준다).
#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("shadow").await else {
        return;
    };
    let role = format!("fr_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/315_failure_repeat.sql")
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 3, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "create role {role}; {}",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (name, privilege) in failure_repeat::PRIVILEGES {
        let (sql, table, column) = match name.split_once('.') {
            Some((t, c)) => ("select has_column_privilege($1, $2, $4, $3)", t, c),
            None if name.starts_with("failure_") => (
                "select has_table_privilege($1, $2, $3) and $4 = ''",
                *name,
                "",
            ),
            None => continue,
        };
        let ok: bool = sqlx::query_scalar(sql)
            .bind(&role)
            .bind(table)
            .bind(privilege)
            .bind(column)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(ok, "{privilege} on {name}");
    }
    tx.rollback().await.unwrap();
}
