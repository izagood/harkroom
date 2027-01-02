//! 턴이 쓸 연결 고르기(migration 336)를 실제 Postgres 로 본다 — 지정은 다음 부름 하나에만, 선호 종류는 단계보다 먼저, 「꼭 이 연결로」 는 멈춤.
//! 스위치·단계 고르기는 프로세스 전역이다 — 시험마다 프로세스와 DB 가 따로라야 한다(`scripts/db-tests.sh`).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::auth::{Account, AuthPools, hash_token};
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::exec_combo_routes::ExecComboState;
use harkroom_server::core::mcp::{msg_post::answer_fail, turn_credential};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use harkroom_server::core::{
    cred_tier as ct, exec_credential_routes, lease_pick as lp, run_pick, switches,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

#[path = "common/mod.rs"]
mod common;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct X {
    pool: PgPool,
    write: PgPool,
    st: reveal::AgentSecretRevealState,
    owner: String,
    other: String,
    bot: String,
    ch: String,
    op: String,
}

impl X {
    /// `by` 가 `root` 스레드(없으면 새 글)에서 에이전트를 부른다. 앞 부름은 모두 끝난 것으로 닫는다.
    async fn call(&self, root: Option<&str>, by: &str) -> String {
        run(
            &self.pool,
            "update wake set state = 'done' where account_id = $1::uuid",
            &[&self.bot],
        )
        .await;
        run(
            &self.pool,
            "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid and ended_at is null",
            &[&self.bot],
        )
        .await;
        let m: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'hi', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(by)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        self.wake(&m).await;
        m
    }

    async fn wake(&self, m: &str) {
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[&self.bot, m],
        )
        .await;
    }

    /// 같은 글로 다시 깨운다 — 오류로 끝난 부름을 다시 띄울 때.
    async fn again(&self, m: &str) {
        run(&self.pool, "update secret_turn_lease set ended_at = now(), created_at = now() - interval '5 minutes' where agent_id = $1::uuid and ended_at is null", &[&self.bot]).await;
        run(
            &self.pool,
            "delete from wake where message_id = $1::uuid",
            &[m],
        )
        .await;
        self.wake(m).await;
    }

    async fn issued(&self, cause: &str) -> Issued {
        match issue(&self.pool, &self.bot, &self.op, cause, None)
            .await
            .unwrap()
        {
            Issue::Ok(i) => i,
            other => panic!("lease not issued: {other:?}"),
        }
    }

    /// 기동 답과 턴 답 — 둘이 같은 줄이어야 한다. (줄 id 또는 거절 코드, 스레드 줄)
    async fn turn(&self, root: &str, cause: &str) -> (String, Option<&'static str>) {
        let start = match cc::startup_credential(&self.st, &self.bot, &self.op, Some(root))
            .await
            .unwrap()
        {
            Startup::Chosen(Ok(c)) => id_of(&c),
            Startup::Chosen(Err(d)) => d.code().into(),
        };
        let i = self.issued(cause).await;
        let answer = match cc::turn_credential_as_owner(
            &self.st,
            &self.bot,
            &self.op,
            &i.lease_id,
            &i.token,
        )
        .await
        .unwrap()
        {
            Answer::Chosen(c) => id_of(&c),
            Answer::Refused(d) => d.code().into(),
            _ => "other".into(),
        };
        assert_eq!(start, answer, "기동 답과 턴 답이 갈렸다");
        let route = match i.pick.as_deref() {
            Some(lp::LeasePick::Noted { route, .. }) => route.as_ref().map(|r| r.tag()),
            _ => None,
        };
        (answer, route)
    }

    fn me(&self) -> Account {
        Account {
            id: self.bot.clone(),
            handle: "rp-bot".into(),
            display_name: "rp-bot".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    async fn tool(&self, args: Value, cause: &str) -> String {
        turn_credential::answer(&self.pool, &self.write, &self.me(), &args, Some(cause))
            .await
            .expect("tool answer")
    }

    async fn switch(&self, value: &str) {
        run(&self.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_RUN_PICK', 'all', $1) on conflict (key, scope) do update set value = excluded.value", &[value]).await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn limit(&self, line: &str) {
        run(
            &self.pool,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
             values ($1::uuid, $2::uuid, 'quota', now() + interval '10 minutes', now())",
            &[line, &self.op],
        )
        .await;
    }

    async fn unlimit(&self) {
        run(&self.pool, "delete from exec_credential_limit", &[]).await;
    }

    async fn picks(&self) -> String {
        one(
            &self.pool,
            "select count(*)::text from turn_run_pick where agent_id = $1::uuid",
            &[&self.bot],
        )
        .await
    }

    /// 러너가 부름 `call` 의 실패로 올리는 글 — 선 글의 본문.
    async fn fail(&self, root: &str, call: &str) -> String {
        self.fail_from(root, Some(call), None, None).await
    }

    async fn fail_from(
        &self,
        root: &str,
        mention: Option<&str>,
        cause: Option<&str>,
        turn: Option<&str>,
    ) -> String {
        let post = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let mut args = json!({ "channelId": self.ch, "threadRootId": root, "body": "러너 글", "retryable": false,
                           "waitUntil": "2999-01-01T00:00:00+09:00", "code": "provider_lane", "laneCode": "combo_unusable" });
        if let Some(m) = mention {
            args["mentionId"] = json!(m);
        }
        let out = answer_fail(&post, &self.me(), &args, cause, turn, true)
            .await
            .expect("failure post");
        assert!(!out.contains("\"isError\":true"), "{out}");
        one(
            &self.pool,
            "select body from message where thread_root_id = $1::uuid and author_id = $2::uuid and meta->>'kind' = 'failure' order by seq desc limit 1",
            &[root, &self.bot],
        )
        .await
    }
}

impl X {
    /// 이 스레드의 마지막 실패 글에 실린 멈춤 재료.
    async fn stop_meta(&self, root: &str) -> Value {
        sqlx::query_scalar(
            "select coalesce(meta->'failure'->'turnPick', 'null'::jsonb) from message \
              where thread_root_id = $1::uuid and author_id = $2::uuid and meta->>'kind' = 'failure' order by seq desc limit 1",
        )
        .bind(root)
        .bind(&self.bot)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn waits(&self) -> String {
        one(
            &self.pool,
            "select count(*)::text from agent_wake where account_id = $1::uuid and canceled_at is null",
            &[&self.bot],
        )
        .await
    }
}

fn id_of(c: &Chosen) -> String {
    match c {
        Chosen::Pool { id, .. } | Chosen::Key { id, .. } => id.clone(),
        Chosen::Local { id } => id.clone().unwrap_or_default(),
    }
}

async fn human(p: &PgPool, handle: &str, role: &str) -> String {
    let id = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 = 'admin') returning id::text",
        &[handle, role],
    )
    .await;
    run(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token(handle), &id],
    )
    .await;
    id
}

async fn setup() -> Option<X> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 도구와 선호 쓰기는 운영 역할로 돌린다 — 권한이 빠지면 여기서 걸린다.
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&write, run_pick::RUN_PICK_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    run_pick::enable();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let p = &pool;
    let owner = human(p, "rp-owner", "member").await;
    let other = human(p, "rp-other", "member").await;
    human(p, "rp-admin", "admin").await;
    let bot = one(p, "insert into account(handle, display_name, kind) values ('rp-bot', 'rp-bot', 'agent') returning id::text", &[]).await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('rp', 'standard') returning id::text",
        &[],
    )
    .await;
    for who in [&bot, &owner, &other] {
        run(
            p,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, who],
        )
        .await;
    }
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'rp', 'rp-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    Some(X {
        pool,
        write,
        st,
        owner,
        other,
        bot,
        ch,
        op,
    })
}

impl X {
    async fn pool_line(&self, name: &str, tier: &str, position: &str) -> String {
        let p = &self.pool;
        let id = one(
            p,
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
             values ($1, 'pool', array['claude-code'], $2::uuid, 'claude-code', $1, $3::uuid) returning id::text",
            &[name, &self.op, &self.owner],
        )
        .await;
        run(
            p,
            "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 4, 4)",
            &[&id, &self.op],
        )
        .await;
        run(
            p,
            "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
            &[&self.bot],
        )
        .await;
        run(
            p,
            "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
             values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $4::smallint, $5::uuid)",
            &[&self.bot, &id, position, tier, &self.owner],
        )
        .await;
        id
    }
}

impl X {
    /// 그 줄을 다음 턴에 지정한다.
    async fn pick(&self, root: &str, line: &str, required: bool, cause: &str) -> String {
        let args = json!({ "threadRootId": root, "credentialId": line, "required": required });
        self.tool(args, cause).await
    }

    /// 러너가 시작한 턴을 한도로 접는다. `code` 가 `rate_limited` 면 429 다.
    async fn hit_limit(&self, root: &str, cause: &str, code: Option<&str>) -> String {
        let post = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let mut args = json!({ "channelId": self.ch, "threadRootId": root, "body": "러너 글", "retryable": true, "mentionId": cause });
        match code {
            Some(c) => args["code"] = json!(c),
            None => args["waitUntil"] = json!("2999-01-01T00:00:00+09:00"),
        }
        answer_fail(&post, &self.me(), &args, None, None, true)
            .await
            .expect("answer")
    }

    /// 걸려 있는 대기 줄.
    async fn line(&self) -> String {
        one(
            &self.pool,
            "select message_id::text from agent_wake where account_id = $1::uuid and fired_at is null and canceled_at is null",
            &[&self.bot],
        )
        .await
    }

    /// 한도가 풀려 대기 줄이 울린다 — 앞 부름은 모두 끝났다.
    async fn fire(&self, line: &str) {
        for sql in [
            "update wake set state = 'done' where account_id = $1::uuid",
            "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid and ended_at is null",
            "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
        ] {
            run(&self.pool, sql, &[&self.bot]).await;
        }
        self.wake(line).await;
    }
}

/// 한도에 닿은 턴을 대기 줄이 이어도 지정은 그대로다 — 구독 한도와 429 둘 다.
#[tokio::test]
async fn a_pick_follows_its_call_through_a_limit() {
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    for code in [None, Some("rate_limited")] {
        let root = x.call(None, &x.owner).await;
        x.pick(&root, &last, true, &root).await;
        let c = x.call(Some(&root), &x.owner).await;
        assert_eq!(x.turn(&root, &c).await.0, last);
        x.hit_limit(&root, &c, code).await;
        let line = x.line().await;
        assert_eq!(x.picks().await, "1", "{code:?}");

        // 기다리는 동안 온 새 부름은 평소 차례로 돌고, 지정은 남는다. 다른 사람이 시킨 턴은 그 지정을 덮지 못한다.
        let guest = x.call(Some(&root), &x.other).await;
        assert_eq!(x.turn(&root, &guest).await.0, first);
        assert!(
            x.pick(&root, &first, false, &guest)
                .await
                .contains("owner_pick")
        );
        assert_eq!(x.picks().await, "1");

        // 한도가 풀리면 지정한 줄로 잇는다. 또 한도에 닿으면 다음 줄로 다시 옮긴다.
        x.fire(&line).await;
        assert_eq!(x.turn(&root, &line).await.0, last, "{code:?}");
        x.hit_limit(&root, &line, code).await;
        let again = x.line().await;
        assert_ne!(again, line);

        // 이어진 턴이 그 줄을 못 쓰면 다른 줄로 넘기지 않고 멈춘다.
        x.limit(&last).await;
        x.fire(&again).await;
        assert_eq!(x.turn(&root, &again).await.0, "combo_unusable");
        assert!(x.fail(&root, &again).await.contains("「rp-last」"));
        assert_eq!(x.picks().await, "0");
        x.unlimit().await;
    }

    // 표시가 없는 지정도 같이 옮긴다.
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, false, &root).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
    x.hit_limit(&root, &c, None).await;
    let line = x.line().await;

    // 이미 걸린 대기 줄에 기댄 턴의 지정도 그 줄로 간다. 주인이 시킨 턴은 쥔 지정을 덮을 수 있다.
    let c = x.call(Some(&root), &x.owner).await;
    x.pick(&root, &last, true, &c).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
    x.hit_limit(&root, &c, None).await;
    assert_eq!(x.line().await, line, "대기 줄은 하나다");
    x.limit(&last).await;
    x.fire(&line).await;
    assert_eq!(x.turn(&root, &line).await.0, "combo_unusable");
    x.unlimit().await;
}

/// 대기 줄이 울린 뒤 그 턴이 임대를 받기 전에 다른 부름이 실패하거나 지정해도, 이어질 턴의 지정은 그대로다.
#[tokio::test]
async fn a_rung_line_keeps_its_pick_from_other_calls() {
    // SAFETY: 위와 같다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    // 다른 부름의 실패 — 보통 실패, 한도, 429.
    for other in [None, Some("quota"), Some("rate_limited")] {
        let root = x.call(None, &x.owner).await;
        x.pick(&root, &last, true, &root).await;
        let c = x.call(Some(&root), &x.owner).await;
        assert_eq!(x.turn(&root, &c).await.0, last);
        x.hit_limit(&root, &c, None).await;
        let line = x.line().await;
        let guest = x.call(Some(&root), &x.other).await;
        x.fire(&line).await;

        match other {
            None => assert_eq!(x.fail(&root, &guest).await, "러너 글"),
            Some("quota") => {
                x.hit_limit(&root, &guest, None).await;
            }
            code => {
                x.hit_limit(&root, &guest, code).await;
            }
        }
        assert_eq!(x.stop_meta(&root).await, Value::Null, "{other:?}");
        let held = "select coalesce(max(used_cause_id::text), '') from turn_run_pick where thread_root_id = $1::uuid";
        assert_eq!(one(&x.pool, held, &[&root]).await, line, "{other:?}");

        // 다른 사람이 시킨 턴은 이 틈에도 주인 쪽 지정을 덮지 못한다.
        let out = x.pick(&root, &first, false, &guest).await;
        assert!(out.contains("owner_pick"), "{out}");
        assert_eq!(x.turn(&root, &line).await.0, last, "{other:?}");

        // 이어진 턴이 임대를 받았으면 그 지정은 쓰였다 — 다음 턴을 지정할 수 있다.
        let out = x.pick(&root, &first, false, &guest).await;
        assert!(!out.contains("\"isError\":true"), "{out}");
        run(
            &x.pool,
            "update agent_wake set canceled_at = now() where fired_at is null",
            &[],
        )
        .await;
    }
}

/// 부름을 싣지 않은 거절 글(옛 러너)은 아직 안 쓴 지정만 끝낸다 — 다음 부름은 평소 차례로 돈다.
#[tokio::test]
async fn a_refusal_without_its_call_ends_only_an_unused_pick() {
    // SAFETY: 위와 같다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, true, &root).await;
    x.limit(&last).await;
    x.call(Some(&root), &x.owner).await;
    // 턴 표지만 있는 글은 거절된 부름의 글이 아니다.
    let turn = "00000000-0000-4000-8000-000000000001";
    assert_eq!(x.fail_from(&root, None, None, Some(turn)).await, "러너 글");
    assert_eq!(x.picks().await, "1");
    let body = x.fail_from(&root, None, None, None).await;
    assert!(body.contains("꼭 「rp-last」"), "{body}");
    assert_eq!(
        x.stop_meta(&root).await,
        json!({ "name": "rp-last", "miss": "limited" })
    );
    assert_eq!(x.picks().await, "0");
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, first);
    x.unlimit().await;

    // 대기 줄이 울린 뒤의, 이미 쓴 지정은 같은 글에도 남는다.
    x.pick(&root, &last, true, &c).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
    x.hit_limit(&root, &c, None).await;
    let line = x.line().await;
    x.fire(&line).await;
    assert_eq!(x.fail_from(&root, None, None, None).await, "러너 글");
    assert_eq!(x.picks().await, "1");
    assert_eq!(x.turn(&root, &line).await.0, last);
}

/// 시작 관문 통지는 턴의 끝이 아니다 — 같은 부름이 다시 떠도 지정한 연결로 돈다.
#[tokio::test]
async fn a_start_notice_does_not_end_the_pick() {
    let Some(x) = setup().await else { return };
    x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, true, &root).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
    let post = PostState {
        read: x.pool.clone(),
        write: x.pool.clone(),
        implicit_ok: true,
    };
    for code in [
        "account_gate",
        "folder_trust",
        "slow_start",
        "inject_unconfirmed",
    ] {
        let args = json!({ "channelId": x.ch, "threadRootId": root, "body": "러너 글", "retryable": false,
                           "code": code, "mentionId": c });
        let out = answer_fail(&post, &x.me(), &args, None, None, true)
            .await
            .expect("notice");
        assert!(!out.contains("\"isError\":true"), "{out}");
        assert_eq!(x.picks().await, "1", "{code}");
        x.again(&c).await;
        assert_eq!(x.turn(&root, &c).await.0, last, "{code}");
    }
    // 그 부름이 정말 실패하면 끝난다.
    x.fail(&root, &c).await;
    assert_eq!(x.picks().await, "0");
}

/// 이어질 턴이 없으면 지정은 실패와 함께 끝난다. 멈춘 글에는 429 표지가 있어도 대기 줄이 없다.
#[tokio::test]
async fn a_pick_ends_when_nothing_will_resume_the_call() {
    // SAFETY: 위와 같다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "off") };
    let Some(x) = setup().await else { return };
    x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, true, &root).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
    x.hit_limit(&root, &c, None).await;
    assert_eq!((x.picks().await, x.waits().await), ("0".into(), "0".into()));

    // 시작하지 못한 「꼭 이 연결로」 턴.
    run(&x.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_QUOTA_WAIT', 'all', 'on') on conflict (key, scope) do update set value = excluded.value", &[]).await;
    switches::reload(&x.pool).await.unwrap();
    x.pick(&root, &last, true, &c).await;
    x.limit(&last).await;
    let c = x.call(Some(&root), &x.owner).await;
    let out = x.hit_limit(&root, &c, Some("rate_limited")).await;
    assert!(!out.contains("waiting"), "{out}");
    assert_eq!(
        x.stop_meta(&root).await,
        json!({ "name": "rp-last", "miss": "limited" })
    );
    assert_eq!((x.picks().await, x.waits().await), ("0".into(), "0".into()));
}

/// 자동 전환에서 뺀 하네스의 줄을 지정했으면 「꼭 이 연결로」가 아니어도, 임대가 나간 뒤 그 줄의 기기가 켜졌을 때 정한 줄로 돌지 않는다.
#[tokio::test]
async fn a_pick_that_never_switches_does_not_fall_back_after_the_lease() {
    let Some(x) = setup().await else { return };
    x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    let away = one(
        &x.pool,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'rp-away', 'rp-away-hash', now() - interval '1 hour') returning id::text",
        &[&x.owner],
    )
    .await;
    for sql in [
        "update agent_config set harness = 'grok' where account_id = $1::uuid",
        "update exec_credential set harnesses = array['grok'], pool_harness = 'grok' where kind = 'pool' and $1::uuid is not null",
    ] {
        run(&x.pool, sql, &[&x.bot]).await;
    }
    for sql in [
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        "update credential_presence set operator_id = $2::uuid where credential_id = $1::uuid",
    ] {
        run(&x.pool, sql, &[&last, &away]).await;
    }
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    run_pick::set_turn(&x.pool, &x.bot, &root, &last, false, None, true)
        .await
        .unwrap();
    let c = x.call(Some(&root), &x.owner).await;
    let i = x.issued(&c).await;
    let answer = async || {
        let a = cc::turn_credential_as_owner(&x.st, &x.bot, &x.op, &i.lease_id, &i.token).await;
        match a.unwrap() {
            Answer::Refused(d) => d.reason().to_owned(),
            Answer::Chosen(c) => id_of(&c),
            _ => "other".into(),
        }
    };
    assert_eq!(answer().await, "turn_pick");
    run(
        &x.pool,
        "update operator set last_seen_at = now() where id = $1::uuid",
        &[&away],
    )
    .await;
    assert_eq!(answer().await, "turn_pick");
}

/// 표시 없는 지정이 거절되면, 자동 전환에서 뺀 하네스의 줄일 때만 지정 때문에 멈췄다는 글이 선다.
#[tokio::test]
async fn only_a_pick_that_never_switches_explains_an_unmarked_refusal() {
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    let set = async || {
        run_pick::set_turn(&x.pool, &x.bot, &root, &last, false, None, true)
            .await
            .unwrap()
    };

    // 다른 연결로 넘길 수 있는 지정이면 거절돼도 러너 글 그대로다.
    assert!(set().await);
    x.limit(&last).await;
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, first);
    assert_eq!(x.fail(&root, &c).await, "러너 글");
    assert_eq!(x.stop_meta(&root).await, Value::Null);
    run(&x.pool, "delete from turn_run_pick", &[]).await;
    run(&x.pool, "delete from agent_wake", &[]).await;

    for sql in [
        "update agent_config set harness = 'grok' where account_id = $1::uuid",
        "update exec_credential set harnesses = array['grok'], pool_harness = 'grok' where kind = 'pool' and $1::uuid is not null",
    ] {
        run(&x.pool, sql, &[&x.bot]).await;
    }

    // 넘기지 않는 지정이면 까닭이 서고, 지정은 끝나며 기다렸다 다시 뜨지 않는다.
    assert!(set().await);
    let c = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c).await.0, "combo_unusable");
    let body = x.fail(&root, &c).await;
    assert!(
        body.contains("「rp-last」") && body.contains("사용 한도") && !body.contains('꼭'),
        "{body}"
    );
    assert_eq!(
        x.stop_meta(&root).await,
        json!({ "name": "rp-last", "miss": "limited", "required": false })
    );
    assert_eq!((x.picks().await, x.waits().await), ("0".into(), "0".into()));

    // 자격 거절이 아닌 실패는 지정과 상관없다 — 시작하기 전이든 뒤든 러너 글 그대로다.
    x.unlimit().await;
    for started in [false, true] {
        assert!(set().await);
        let c = x.call(Some(&root), &x.owner).await;
        if started {
            assert_eq!(x.turn(&root, &c).await.0, last);
        }
        let post = PostState {
            read: x.pool.clone(),
            write: x.pool.clone(),
            implicit_ok: true,
        };
        let args = json!({ "channelId": x.ch, "threadRootId": root, "body": "다른 실패", "retryable": false, "mentionId": c });
        let out = answer_fail(&post, &x.me(), &args, None, None, true)
            .await
            .expect("failure post");
        assert!(!out.contains("\"isError\":true"), "{out}");
        let body = one(
            &x.pool,
            "select body from message where thread_root_id = $1::uuid and meta->>'kind' = 'failure' order by seq desc limit 1",
            &[&root],
        )
        .await;
        assert_eq!(body, "다른 실패", "started={started}");
        assert_eq!(x.stop_meta(&root).await, Value::Null, "started={started}");
        assert_eq!(x.picks().await, "0", "started={started}");
    }
}

/// 지정을 못 읽으면 없는 것으로 보지 않는다 — 임대를 내지 않고, 읽히면 지정대로 돈다.
#[tokio::test]
async fn an_unreadable_pick_does_not_start_the_turn() {
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, true, &root).await;
    let c = x.call(Some(&root), &x.owner).await;
    let hide = "alter table turn_run_pick rename to turn_run_pick_hidden";
    let show = "alter table turn_run_pick_hidden rename to turn_run_pick";
    let try_issue = || issue(&x.pool, &x.bot, &x.op, &c, None);
    run(&x.pool, hide, &[]).await;
    let got = try_issue().await.unwrap();
    assert!(matches!(got, Issue::TierWait { .. }), "{got:?}");
    // 스위치가 꺼져 있으면 읽지 않으므로 그대로 돈다.
    x.switch("off").await;
    let free = x.call(None, &x.owner).await;
    assert_eq!(x.turn(&free, &free).await.0, first);
    x.switch("on").await;
    // 사람이 스레드에 고른 연결은 지정보다 앞이라, 그 줄로 돌 수 있으면 지정을 몰라도 된다.
    let chip = x.call(None, &x.owner).await;
    run(&x.pool, "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) values ($1::uuid, $2::uuid, $3::uuid, 'human')", &[&chip, &x.bot, &last]).await;
    assert_eq!(x.turn(&chip, &chip).await.0, last);

    // 임대가 나간 뒤 턴 답에서 못 읽어도 다른 줄로 돌지 않는다.
    let c = x.call(Some(&root), &x.owner).await;
    run(&x.pool, show, &[]).await;
    x.limit(&last).await;
    let i = x.issued(&c).await;
    x.unlimit().await;
    run(&x.pool, hide, &[]).await;
    let a = cc::turn_credential_as_owner(&x.st, &x.bot, &x.op, &i.lease_id, &i.token).await;
    assert!(matches!(a.unwrap(), Answer::Refused(d) if d.reason() == "turn_pick"));
    run(&x.pool, show, &[]).await;
    x.again(&c).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
}

/// 「쓰는 차례」의 줄을 못 읽어도 기본 줄로 시작하지 않는다. 스위치가 꺼져 있으면 기본 줄로 돈다.
#[tokio::test]
async fn unreadable_lines_do_not_start_the_turn() {
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, true, &root).await;
    let c = x.call(Some(&root), &x.owner).await;
    run(
        &x.pool,
        "alter table credential_presence rename to credential_presence_hidden",
        &[],
    )
    .await;
    let got = issue(&x.pool, &x.bot, &x.op, &c, None).await.unwrap();
    assert!(matches!(got, Issue::TierWait { .. }), "{got:?}");
    x.switch("off").await;
    let free = x.call(None, &x.owner).await;
    let i = x.issued(&free).await;
    assert!(
        matches!(i.pick.as_deref(), Some(lp::LeasePick::Noted { id, .. }) if *id == first),
        "{:?}",
        i.pick
    );
    x.switch("on").await;
    run(
        &x.pool,
        "alter table credential_presence_hidden rename to credential_presence",
        &[],
    )
    .await;
    x.again(&c).await;
    assert_eq!(x.turn(&root, &c).await.0, last);
}

/// 지정을 비켜 간 줄은 임대 답보다 먼저 선다.
#[tokio::test]
async fn the_handover_line_stands_before_the_lease_is_answered() {
    let Some(x) = setup().await else { return };
    harkroom_server::core::cred_line::enable_line(PostState {
        read: x.pool.clone(),
        write: x.pool.clone(),
        implicit_ok: true,
    });
    x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;
    x.switch("on").await;
    let root = x.call(None, &x.owner).await;
    x.pick(&root, &last, false, &root).await;
    x.limit(&last).await;
    let c = x.call(Some(&root), &x.owner).await;
    let i = x.issued(&c).await;
    let turn = lp::Turn {
        lease_id: &i.lease_id,
        agent_id: &x.bot,
        operator_id: &x.op,
        channel_id: &i.channel_id,
        thread_root_id: &i.thread_root_id,
    };
    lp::after_commit(&turn, *i.pick.clone().unwrap()).await;
    let body = one(
        &x.pool,
        "select coalesce(max(body), '') from message where thread_root_id = $1::uuid and meta->'credRoute'->>'route' = 'turn_miss'",
        &[&root],
    )
    .await;
    assert!(body.contains("「rp-last」 대신 「rp-first」"), "{body}");
    assert!(!body.contains("넘어감"), "둘 다 구독이다: {body}");
}

#[tokio::test]
async fn a_turn_pick_is_used_once_and_a_required_one_stops() {
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — nextest 는 시험마다 프로세스가 따로다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = setup().await else { return };
    let first = x.pool_line("rp-first", "1", "0").await;
    let last = x.pool_line("rp-last", "2", "1").await;

    // ── 0. 꺼져 있으면 도구는 거절하고, 표에 줄이 있어도 고르기는 예전 그대로다.
    let root = x.call(None, &x.owner).await;
    let set = |line: &str, required: bool| json!({ "threadRootId": root, "credentialId": line, "required": required });
    assert!(
        x.tool(set(&last, false), &root)
            .await
            .contains("run_pick_off")
    );
    run_pick::set_turn(&x.pool, &x.bot, &root, &last, true, None, true)
        .await
        .unwrap();
    assert_eq!(x.turn(&root, &root).await.0, first);
    run(&x.pool, "delete from turn_run_pick", &[]).await;
    x.switch("on").await;

    // ── 1. 지정한 턴 자신은 바뀌지 않고, 다음 부름이 그 줄로 돈다. 같은 부름을 다시 띄워도 같다.
    let c0 = x.call(Some(&root), &x.owner).await;
    let out = x.tool(set(&last, false), &c0).await;
    assert!(!out.contains("\"isError\":true"), "{out}");
    assert!(!out.contains("rp-hash"), "{out}");
    assert_eq!(x.turn(&root, &c0).await.0, first, "지정한 턴 자신");
    let c1 = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c1).await, (last.clone(), None));
    x.again(&c1).await;
    assert_eq!(x.turn(&root, &c1).await.0, last, "같은 부름을 다시 띄움");
    // 그다음 부름은 평소 차례다 — 지정은 사라진다.
    let c2 = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c2).await.0, first);
    assert_eq!(x.picks().await, "0");

    // ── 2. 주인이 아닌 사람이 시킨 턴은 첫 단계 밖의 줄을 지정하지 못한다. 첫 단계의 줄은 된다.
    let c3 = x.call(Some(&root), &x.other).await;
    assert!(
        x.tool(set(&last, false), &c3)
            .await
            .contains("credential_tier_owner_only")
    );
    assert_eq!(x.picks().await, "0");
    let ok = x.tool(set(&first, false), &c3).await;
    assert!(!ok.contains("\"isError\":true"), "{ok}");
    // 거두기.
    x.tool(json!({ "threadRootId": root, "credentialId": null }), &c3)
        .await;
    assert_eq!(x.picks().await, "0");
    // 허용 목록에 없는 줄.
    let stranger = one(&x.pool, "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) values ('rp-x', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'rp-x', $2::uuid) returning id::text", &[&x.op, &x.owner]).await;
    let c4 = x.call(Some(&root), &x.owner).await;
    assert!(
        x.tool(set(&stranger, false), &c4)
            .await
            .contains("credential_not_allowed")
    );

    // ── 3. 표시가 없으면 다른 줄로 넘기고 한 줄을 남긴다.
    x.tool(set(&last, false), &c4).await;
    x.limit(&last).await;
    let c5 = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c5).await, (first.clone(), Some("turn_miss")));

    // ── 4. 「꼭 이 연결로」 면 멈추고 까닭이 선다. 그 실패로 지정도 끝난다.
    x.tool(set(&last, true), &c5).await;
    let c6 = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &c6).await.0, "combo_unusable");
    let body = x.fail(&root, &c6).await;
    assert!(
        body.contains("「rp-last」") && body.contains("사용 한도"),
        "{body}"
    );
    assert_eq!(x.picks().await, "0");
    assert_eq!(
        x.stop_meta(&root).await,
        json!({ "name": "rp-last", "miss": "limited" })
    );
    assert_eq!(
        x.waits().await,
        "0",
        "멈춘 부름은 기다렸다 다시 뜨지 않는다"
    );
    assert_eq!(
        x.fail(&root, &c6).await,
        "러너 글",
        "지정이 없으면 러너 글 그대로"
    );
    assert_eq!(x.stop_meta(&root).await, Value::Null);
    assert_eq!(x.waits().await, "1", "지정이 없는 한도 실패는 기다린다");
    x.unlimit().await;

    // ── 4-1. 다른 스레드에서 불린 턴과 불린 글을 모르는 턴은 지정도 거두기도 못 하고, 실패 글로도 지정을 끝내지 못한다.
    let clear = json!({ "threadRootId": root, "credentialId": null });
    let c = x.call(Some(&root), &x.owner).await;
    x.tool(set(&last, true), &c).await;
    let far = x.call(None, &x.owner).await;
    for args in [set(&first, false), clear.clone()] {
        assert!(x.tool(args.clone(), &far).await.contains("other_thread"));
        let none = turn_credential::answer(&x.pool, &x.write, &x.me(), &args, None).await;
        assert!(none.unwrap().contains("other_thread"));
    }
    assert_eq!(x.fail_from(&root, None, Some(&far), None).await, "러너 글");
    let turn = Some("00000000-0000-4000-8000-000000000003");
    assert_eq!(x.fail_from(&root, Some(&c), None, turn).await, "러너 글");
    // 자격 거절이 아니면서 부름을 모르는 러너 글과, 지정을 적은 턴 자신의 실패도 마찬가지다.
    let post = PostState {
        read: x.pool.clone(),
        write: x.pool.clone(),
        implicit_ok: true,
    };
    let args =
        json!({ "channelId": x.ch, "threadRootId": root, "body": "러너 글", "retryable": false });
    let out = answer_fail(&post, &x.me(), &args, None, None, true).await;
    assert!(!out.expect("failure post").contains("\"isError\":true"));
    assert_eq!(x.picks().await, "1");
    assert_eq!(x.fail(&root, &c).await, "러너 글");
    assert_eq!(x.picks().await, "1");

    // ── 4-2. 주인이 시킨 턴의 지정은 다른 사람이 시킨 턴이 덮거나 거두지 못한다. 주인이 시킨 턴은 된다.
    let guest = x.call(Some(&root), &x.other).await;
    for args in [set(&first, false), clear.clone()] {
        assert!(x.tool(args, &guest).await.contains("owner_pick"));
    }
    let kept = run_pick::next_turn(&x.pool, &x.bot, &root).await.unwrap();
    assert_eq!(
        kept.map(|p| (p.credential_id, p.required)),
        Some((Some(last.clone()), true))
    );
    // 그 턴이 지정을 쓰고 나면 자기 다음 턴을 지정할 수 있다.
    assert_eq!(x.turn(&root, &guest).await.0, last);
    let ok = x.tool(set(&first, false), &guest).await;
    assert!(!ok.contains("\"isError\":true"), "{ok}");
    let c = x.call(Some(&root), &x.owner).await;
    let ok = x.tool(clear, &c).await;
    assert!(!ok.contains("\"isError\":true"), "{ok}");
    assert_eq!(x.picks().await, "0");

    // ── 4-3. 7일 안에 쓰이지 않은 지정은 「꼭 이 연결로」 여도 없는 것이다. 쓴 지정은 오래돼도 같은 부름을 따른다.
    let age = "update turn_run_pick set set_at = now() - interval '8 days'";
    x.tool(set(&last, true), &c).await;
    run(&x.pool, age, &[]).await;
    let next = run_pick::next_turn(&x.pool, &x.bot, &root).await.unwrap();
    assert_eq!(next, None);
    let late = x.call(Some(&root), &x.other).await;
    assert_eq!(x.turn(&root, &late).await.0, first);
    assert_eq!(x.picks().await, "0", "기한이 지난 지정은 임대가 지운다");
    let c = x.call(Some(&root), &x.owner).await;
    x.tool(set(&last, true), &c).await;
    run(&x.pool, age, &[]).await;
    let guest = x.call(Some(&root), &x.other).await;
    let ok = x.tool(set(&first, false), &guest).await;
    assert!(!ok.contains("\"isError\":true"), "{ok}");
    let c = x.call(Some(&root), &x.owner).await;
    x.tool(set(&last, false), &c).await;
    let used = x.call(Some(&root), &x.owner).await;
    assert_eq!(x.turn(&root, &used).await.0, last);
    run(&x.pool, age, &[]).await;
    x.again(&used).await;
    assert_eq!(x.turn(&root, &used).await.0, last);

    // ── 5. 연결이 지워져도 「꼭 이 연결로」 는 다른 줄로 넘어가지 않는다.
    let gone = x.pool_line("rp-gone", "1", "2").await;
    x.tool(set(&gone, true), &c6).await;
    let c7 = x.call(Some(&root), &x.owner).await;
    run(
        &x.pool,
        "delete from exec_credential where id = $1::uuid",
        &[&gone],
    )
    .await;
    assert_eq!(x.turn(&root, &c7).await.0, "combo_unusable");
    assert!(x.fail(&root, &c7).await.contains("지정한 연결"));

    // ── 6. 사람이 스레드의 연결을 골라 두었으면 지정하지 않는다.
    run(&x.pool, "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) values ($1::uuid, $2::uuid, $3::uuid, 'human')", &[&root, &x.bot, &first]).await;
    assert!(
        x.tool(set(&first, false), &c7)
            .await
            .contains("thread_pinned")
    );

    preference(&x).await;
}

/// 선호 종류 — 주인만 바꾸고, 꺼지면 409, 에이전트의 자격으로는 못 바꾼다.
async fn preference(x: &X) {
    run(
        &x.pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token("rp-bot-token"), &x.bot],
    )
    .await;
    let app = exec_credential_routes::routes(
        ExecComboState {
            write: x.write.clone(),
            trust: Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        },
        AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        false,
        false,
        true,
    )
    .router;
    let base = format!("http://{}", common::serve(app).await);
    let path = format!("/exec/agents/{}/credential-preference", x.bot);
    let send = |who: &'static str, method: Method, body: String| {
        let (base, path) = (base.clone(), path.clone());
        async move {
            let bearer = format!("Bearer {who}");
            let headers = [
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ];
            let (s, _, b) = common::send(&base, method, &path, &headers, &body).await;
            (s.as_u16(), b)
        }
    };
    let put = |who: &'static str, kind: Value| {
        let r = send(who, Method::PUT, json!({ "kind": kind }).to_string());
        async move { r.await.0 }
    };
    let get = |who: &'static str| send(who, Method::GET, String::new());
    for who in ["rp-other", "rp-admin", "rp-bot-token"] {
        assert_eq!(put(who, json!("api_key")).await, 403, "{who}");
    }
    assert_eq!(put("rp-owner", json!("key")).await, 400);
    assert_eq!(put("rp-owner", json!("api_key")).await, 204);
    for (who, code) in [("rp-owner", 200), ("rp-admin", 200), ("rp-other", 403)] {
        assert_eq!(get(who).await.0, code, "{who}");
    }
    let v: Value = serde_json::from_str(&get("rp-owner").await.1).unwrap();
    assert_eq!(
        v,
        json!({ "kind": "api_key", "allowed": { "subscription": 2, "api_key": 0 } })
    );
    // 그 종류의 줄이 없으면 단계 차례로 돌고 한 줄을 남긴다.
    let root = x.call(None, &x.owner).await;
    assert_eq!(x.turn(&root, &root).await.1, Some("kind_miss"));
    assert_eq!(put("rp-owner", Value::Null).await, 204);
    assert!(get("rp-owner").await.1.contains("\"kind\":null"));
    x.switch("off").await;
    assert_eq!(get("rp-owner").await.0, 409);
    assert_eq!(put("rp-owner", json!("api_key")).await, 409);
}

/// 스레드에 연결을 고른 사람과 턴에 지정한 쪽이 에이전트 주인인지 읽는다.
#[tokio::test]
async fn reads_whether_the_owner_made_the_pick() {
    let Some(x) = setup().await else { return };
    let line = x.pool_line("rp-first", "1", "0").await;
    let root = x.call(None, &x.owner).await;
    let mut c = x.pool.acquire().await.unwrap();
    for (by, owner) in [(&x.other, false), (&x.owner, true)] {
        run(
            &x.pool,
            "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by, set_by_kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 'human') \
             on conflict (thread_root_id, agent_id) do update set set_by = excluded.set_by",
            &[&root, &x.bot, &line, by],
        )
        .await;
        let p = ct::load_pref(&mut c, &x.bot, &root, true).await.unwrap();
        assert_eq!(
            (p.credential_id.as_deref(), p.by_owner),
            (Some(line.as_str()), owner)
        );
        run_pick::set_turn(&x.pool, &x.bot, &root, &line, false, None, owner)
            .await
            .unwrap();
        let t = run_pick::load_live(&mut c, &x.bot, &root).await.unwrap();
        assert_eq!(t.unwrap().by_owner, owner);
    }
    run(
        &x.pool,
        "update thread_agent_credential set set_by = null where thread_root_id = $1::uuid",
        &[&root],
    )
    .await;
    let p = ct::load_pref(&mut c, &x.bot, &root, true).await.unwrap();
    assert!(!p.by_owner, "누가 골랐는지 모르면 주인으로 보지 않는다");
}
