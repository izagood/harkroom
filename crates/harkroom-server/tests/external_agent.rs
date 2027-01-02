//! 외부 실행 에이전트(`agent_config.execution = 'external'`)의 기본 막음을 실제 스키마에서 본다: DB 제약·트리거, 호출 판정, 인증,
//! 글쓰기, 설정 라우트. 스위치는 어디에서도 켜지 않는다 — 막음은 스위치와 상관없이 선다.
//! 보통 에이전트를 같은 길로 나란히 보내, 시험이 「원래 안 되는 것」을 막힘으로 읽지 않게 한다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
mod common;

use axum::http::{HeaderMap, Method, StatusCode};
use harkroom_server::auth::{Account, AuthPools, Resolved, Via as AuthVia, hash_token, resolve};
use harkroom_server::core::agent_invokers::{self, AgentInvokersState};
use harkroom_server::core::invoke_gate::{Ctx, Via, invoke_facts, may_invoke};
use harkroom_server::core::mcp::msg_post::{answer, answer_call};
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::core::{agent_create, external_agent, switches, ws};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::sync::Arc;

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_one(pool).await.unwrap()
}

/// 실행하고, 실패하면 DB 가 준 (제약 이름 또는 문구)를 준다.
async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) -> Result<(), String> {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    match q.execute(pool).await {
        Ok(_) => Ok(()),
        Err(e) => {
            let d = e.as_database_error().expect("database error");
            Err(d.constraint().unwrap_or(d.message()).to_string())
        }
    }
}

/// 트리거를 끄고 넣는다 — 막음이 서기 전에 들어와 있던 줄을 흉내 낸다.
async fn force(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("set local session_replication_role = replica")
        .execute(&mut *tx)
        .await
        .unwrap();
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn human(pool: &PgPool, handle: &str, admin: bool) -> Account {
    let role = if admin { "owner" } else { "member" };
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 = 'owner') returning id::text",
        &[handle, role],
    )
    .await;
    account(id, handle, "human", role)
}

fn account(id: String, handle: &str, kind: &str, role: &str) -> Account {
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: role == "owner",
        role: role.into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

/// 소유자만 부르는 에이전트. `execution` 만 다르고 나머지는 같다.
async fn agent(pool: &PgPool, handle: &str, owner: &str, execution: &str) -> Account {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id, invoke_scope, credential_scope, trust_siblings, execution) \
         values ($1::uuid, $2::uuid, 'owner', 'none', $3 = 'operator', $3)",
        &[&id, owner, execution],
    )
    .await
    .unwrap();
    run(
        pool,
        "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
        &[&id],
    )
    .await
    .unwrap();
    account(id, handle, "agent", "member")
}

async fn channel(pool: &PgPool, name: &str) -> String {
    one(
        pool,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'public') returning id::text",
        &[name],
    )
    .await
}

struct World {
    pool: PgPool,
    owner: Account,
    bot: Account,
    mate: Account,
}

async fn world() -> Option<World> {
    let pool = pool().await?;
    let owner = human(&pool, "xa-owner", true).await;
    let bot = agent(&pool, "xa-bot", &owner.id, "external").await;
    let mate = agent(&pool, "xa-mate", &owner.id, "operator").await;
    Some(World {
        pool,
        owner,
        bot,
        mate,
    })
}

const MARK: &str = "external_agent_unsupported";

#[tokio::test]
async fn the_database_refuses_what_an_external_agent_must_not_have() {
    let Some(w) = world().await else { return };
    let p = &w.pool;
    assert_eq!(
        switches::EXTERNAL_AGENTS.default,
        switches::read(&switches::EXTERNAL_AGENTS)
    );

    // 범위·자격·형제 신뢰를 넓히지 못하고, 실행 방식과 소유자는 바뀌지 않는다.
    for sql in [
        "update agent_config set invoke_scope = 'community' where account_id = $1::uuid",
        "update agent_config set invoke_scope = 'list' where account_id = $1::uuid",
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
        "update agent_config set trust_siblings = true where account_id = $1::uuid",
    ] {
        assert_eq!(
            run(p, sql, &[&w.bot.id]).await,
            Err("agent_config_external_closed".into()),
            "{sql}"
        );
    }
    let other = human(p, "xa-other", false).await;
    for (sql, who) in [
        (
            "update agent_config set execution = 'operator' where account_id = $1::uuid",
            &w.bot.id,
        ),
        (
            "update agent_config set owner_account_id = null where account_id = $1::uuid",
            &w.bot.id,
        ),
        (
            "update agent_config set execution = 'external', invoke_scope = 'owner', credential_scope = 'none', \
                trust_siblings = false where account_id = $1::uuid",
            &w.mate.id,
        ),
    ] {
        assert_eq!(
            run(p, sql, &[who]).await,
            Err("external_agent_fixed".into()),
            "{sql}"
        );
    }
    // 보통 에이전트의 소유자·범위는 전처럼 바뀐다.
    run(
        p,
        "update agent_config set owner_account_id = $2::uuid, invoke_scope = 'community' where account_id = $1::uuid",
        &[&w.mate.id, &other.id],
    )
    .await
    .unwrap();

    // 표마다: 봇은 이 막음에 걸리고, 보통 에이전트는 이 막음에는 걸리지 않는다(다른 칸이 비어 나는 오류는 상관없다).
    for sql in [
        "insert into agent_assignment(agent_id) values ($1::uuid)",
        "insert into agent_operator_allow(agent_id) values ($1::uuid)",
        "insert into agent_exec_credential(agent_id) values ($1::uuid)",
        "insert into agent_team_member(agent_account_id) values ($1::uuid)",
        "insert into agent_invoker(agent_id) values ($1::uuid)",
        "insert into agent_use_grant(agent_id) values ($1::uuid)",
        "insert into agent_owner_delegate(agent_id) values ($1::uuid)",
        "insert into agent_owner_delegate(delegate_id) values ($1::uuid)",
        "insert into agent_mcp_server(agent_id) values ($1::uuid)",
        "insert into agent_role(agent_id) values ($1::uuid)",
        "insert into secret_grant(agent_id) values ($1::uuid)",
        "insert into account_grant(account_id) values ($1::uuid)",
        "insert into pat(account_id) values ($1::uuid)",
    ] {
        assert_eq!(run(p, sql, &[&w.bot.id]).await, Err(MARK.into()), "{sql}");
        assert_ne!(run(p, sql, &[&w.mate.id]).await, Err(MARK.into()), "{sql}");
    }
}

#[tokio::test]
async fn a_channel_needs_an_allow_row_that_ends_with_membership() {
    let Some(w) = world().await else { return };
    let p = &w.pool;
    let (a, b) = (channel(p, "xa-a").await, channel(p, "xa-b").await);
    run(
        p,
        "insert into external_agent(account_id) values ($1::uuid)",
        &[&w.bot.id],
    )
    .await
    .unwrap();
    const JOIN: &str =
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)";
    const ALLOW: &str = "insert into external_agent_channel(channel_id, agent_id, from_seq) values ($1::uuid, $2::uuid, 0)";
    let refused = Err("external_agent_channel_not_allowed".to_string());
    assert_eq!(run(p, JOIN, &[&a, &w.bot.id]).await, refused);
    run(p, ALLOW, &[&a, &w.bot.id]).await.unwrap();
    assert_eq!(run(p, JOIN, &[&b, &w.bot.id]).await, refused);
    run(p, JOIN, &[&a, &w.bot.id]).await.unwrap();
    // 봇 하나에 살아 있는 채널 하나.
    assert_eq!(
        run(p, ALLOW, &[&b, &w.bot.id]).await,
        Err("external_agent_channel_one".into())
    );
    run(
        p,
        "delete from channel_member where channel_id = $1::uuid and account_id = $2::uuid",
        &[&a, &w.bot.id],
    )
    .await
    .unwrap();
    assert_eq!(
        one(
            p,
            "select count(*)::text from external_agent_channel where agent_id = $1::uuid and ended_at is null",
            &[&w.bot.id]
        )
        .await,
        "0"
    );
    assert_eq!(run(p, JOIN, &[&a, &w.bot.id]).await, refused);

    // 새 표에 아무 권한이 없는 역할도 보통 멤버는 전처럼 넣고 뺀다.
    let mut tx = p.begin().await.unwrap();
    let role = format!("xa_low_{}", std::process::id());
    for sql in [
        format!("create role {role}"),
        format!("grant select, insert, delete on channel_member to {role}"),
        format!("set local role {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let blind: bool =
        sqlx::query_scalar("select not has_table_privilege('external_agent_channel', 'SELECT')")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(blind);
    for sql in [
        JOIN,
        "delete from channel_member where channel_id = $1::uuid and account_id = $2::uuid",
    ] {
        for who in [&w.owner.id, &w.mate.id] {
            sqlx::query(sql)
                .bind(&b)
                .bind(who)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
    }
    // 같은 역할이 허용 없는 봇을 넣으면 권한 오류가 아니라 막음에 걸린다.
    let e = sqlx::query(JOIN)
        .bind(&b)
        .bind(&w.bot.id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(
        e.as_database_error().unwrap().message(),
        "external_agent_channel_not_allowed"
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn token_and_delivery_shapes_are_enforced() {
    let Some(w) = world().await else { return };
    let p = &w.pool;
    let ch = channel(p, "xa-shape").await;
    let msg = one(
        p,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &w.owner.id],
    )
    .await;
    run(
        p,
        "insert into external_agent(account_id) values ($1::uuid)",
        &[&w.bot.id],
    )
    .await
    .unwrap();
    // 웹훅 주소 없이 켜지 못한다.
    assert_eq!(
        run(
            p,
            "update external_agent set state = 'on' where account_id = $1::uuid",
            &[&w.bot.id]
        )
        .await,
        Err("external_agent_on_needs_webhook".into())
    );
    const TOKEN: &str = "insert into external_agent_token(agent_id, token_hash, expires_at) \
         values ($1::uuid, $2, now() + $3::interval)";
    run(p, TOKEN, &[&w.bot.id, "h1", "90 days"]).await.unwrap();
    assert_eq!(
        run(p, TOKEN, &[&w.bot.id, "h2", "91 days"]).await,
        Err("external_agent_token_ttl".into())
    );
    let allow = one(
        p,
        "insert into external_agent_channel(channel_id, agent_id, from_seq) values ($1::uuid, $2::uuid, 0) returning id::text",
        &[&ch, &w.bot.id],
    )
    .await;

    const DELIVERY: &str = "insert into external_delivery \
         (event_id, agent_id, caller_id, kind, allow_id, channel_id, thread_root_id, message_id, message_seq) \
         values ('evt_' || md5(random()::text), $1::uuid, $2::uuid, $3, nullif($4, '')::uuid, nullif($5, '')::uuid, \
                 nullif($6, '')::uuid, nullif($7, '')::uuid, nullif($8, '')::bigint)";
    let (bot, owner) = (w.bot.id.as_str(), w.owner.id.as_str());
    let full = [allow.as_str(), &ch, &msg, &msg, "1"];
    let row = |kind: &'static str, cols: [&str; 5]| {
        let cols = cols.map(str::to_owned);
        async move {
            let [a, c, r, m, s] = &cols;
            run(p, DELIVERY, &[bot, owner, kind, a, c, r, m, s]).await
        }
    };
    // 부름은 다섯 칸이 모두 있어야 하고, 연결 확인은 모두 비어 있어야 한다.
    for i in 0..5 {
        let mut missing = full;
        missing[i] = "";
        assert_eq!(
            row("mention", missing).await,
            Err("external_delivery_mention_shape".into()),
            "{i}"
        );
        let mut extra = [""; 5];
        extra[i] = full[i];
        assert_eq!(
            row("test", extra).await,
            Err("external_delivery_test_shape".into()),
            "{i}"
        );
    }
    row("test", [""; 5]).await.unwrap();
    for sql in [
        "update external_delivery set line_message_id = $1::uuid where kind = 'test'",
        "update external_delivery set reply_message_id = $1::uuid where kind = 'test'",
    ] {
        assert_eq!(
            run(p, sql, &[&msg]).await,
            Err("external_delivery_test_shape".into())
        );
    }
    row("mention", full).await.unwrap();
    // 글 하나에 이벤트 하나.
    assert_eq!(
        row("mention", full).await,
        Err("external_delivery_once".into())
    );
}

#[tokio::test]
async fn nobody_may_invoke_an_external_agent() {
    let Some(w) = world().await else { return };
    let ch = channel(&w.pool, "xa-gate").await;
    let mut c = w.pool.acquire().await.unwrap();
    let ids = [w.bot.id.clone(), w.mate.id.clone()];
    let facts = invoke_facts(&mut c, &ids).await.unwrap();
    // 조회에서 빠지면 부르는 쪽이 사람으로 읽는다 — 빠지지 않고 표시만 달린다.
    assert!(facts[&w.bot.id].external && !facts[&w.mate.id].external);
    let sibling = agent(&w.pool, "xa-sibling", &w.owner.id, "operator").await;
    for via in [
        Via::Mention,
        Via::Team,
        Via::Group,
        Via::ChannelAll,
        Via::AutoMention,
    ] {
        for caller in [&w.owner.id, &sibling.id] {
            let ctx = Ctx {
                caller_id: caller,
                channel_id: &ch,
                via,
                reply_grant_thread_id: None,
            };
            assert!(!may_invoke(&mut c, &facts[&w.bot.id], &ctx).await.unwrap());
            if via == Via::Mention {
                assert!(may_invoke(&mut c, &facts[&w.mate.id], &ctx).await.unwrap());
            }
        }
    }
}

#[tokio::test]
async fn no_shared_credential_stands_as_an_external_agent() {
    let Some(w) = world().await else { return };
    let p = &w.pool;
    let bearer = |t: &str, agent: Option<&str>| {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {t}").parse().unwrap());
        if let Some(a) = agent {
            h.insert("x-harkroom-agent", a.parse().unwrap());
        }
        h
    };
    let who = |r: Resolved| match r {
        Resolved::Ok(a) => a.account.map(|a| a.id),
        Resolved::NotAssigned => Some("not_assigned".into()),
    };
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'xa-op', $2) returning id::text",
        &[&w.owner.id, &hash_token("hkop_xa")],
    )
    .await;
    for (a, tok) in [(&w.bot, "xa-pat-bot"), (&w.mate, "xa-pat-mate")] {
        force(
            p,
            "insert into pat(account_id, label, token_hash) values ($1::uuid, 'x', $2)",
            &[&a.id, &hash_token(tok)],
        )
        .await;
        force(
            p,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&a.id, &op, &w.owner.id],
        )
        .await;
    }
    let mate = Some(w.mate.id.clone());
    let pat = |t: &'static str| async move { who(resolve(p, &bearer(t, None)).await.unwrap()) };
    assert_eq!(pat("xa-pat-mate").await, mate);
    assert_eq!(pat("xa-pat-bot").await, None);
    let via_op =
        |a: String| async move { who(resolve(p, &bearer("hkop_xa", Some(&a))).await.unwrap()) };
    assert_eq!(via_op(w.mate.id.clone()).await, mate);
    assert_eq!(
        via_op(w.bot.id.clone()).await,
        Some("not_assigned".to_string())
    );
    // 이미 열린 소켓의 재확인도 같은 답이다.
    let hashes = [hash_token("xa-pat-bot"), hash_token("xa-pat-mate")];
    assert_eq!(
        ws::valid_credentials(p, &hashes).await.unwrap(),
        vec![hash_token("xa-pat-mate")]
    );

    // 봇 토큰 꼴은 어느 표에 같은 해시가 있어도 익명이다.
    force(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token("hkbot_xa"), &w.owner.id],
    )
    .await;
    let got = resolve(p, &bearer("hkbot_xa", Some(&w.mate.id)))
        .await
        .unwrap();
    assert_eq!(got, Resolved::Ok(Box::default()));
    force(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token("xa-session"), &w.owner.id],
    )
    .await;
    let Resolved::Ok(s) = resolve(p, &bearer("xa-session", None)).await.unwrap() else {
        panic!("session");
    };
    assert_eq!(s.via, Some(AuthVia::Session));
}

/// `account` 를 깨우는 줄의 수(받은함 + 깨움 표).
async fn wakes(p: &PgPool, account: &str) -> i64 {
    sqlx::query(
        "select (select count(*) from inbox where account_id = $1::uuid) + (select count(*) from wake where account_id = $1::uuid) as n",
    )
    .bind(account)
    .fetch_one(p)
    .await
    .unwrap()
    .get::<i64, _>("n")
}

#[tokio::test]
async fn no_post_or_call_wakes_an_external_agent() {
    let Some(w) = world().await else { return };
    let p = &w.pool;
    let st = || PostState {
        read: p.clone(),
        write: p.clone(),
        implicit_ok: true,
    };
    let auth = || AuthPools {
        read: p.clone(),
        write: Some(p.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let app = msg_post::routes(
        RestState {
            post: st(),
            models: false,
            chat_decide: false,
            chat: None,
        },
        auth(),
        cors.clone(),
    )
    .router
    .merge(
        agent_create::routes(
            agent_create::AgentCreateState {
                pool: p.clone(),
                write: Some(p.clone()),
                patch_write: Some(p.clone()),
                patch_rename: true,
                patch_disable: true,
                patch_codex_sandbox: false,
                trust: trust.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router,
    )
    .merge(
        agent_invokers::routes(
            AgentInvokersState {
                write: p.clone(),
                trust,
            },
            auth(),
            cors,
        )
        .router,
    );
    let base = format!("http://{}", common::serve(app).await);
    force(
        p,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        &[&hash_token("xa-web"), &w.owner.id],
    )
    .await;
    let req = |m: Method, path: String, body: Value| {
        let base = base.clone();
        async move {
            let h = [
                ("authorization", "Bearer xa-web"),
                ("content-type", "application/json"),
            ];
            let body = if body.is_null() {
                String::new()
            } else {
                body.to_string()
            };
            let h = if body.is_empty() { &h[..1] } else { &h[..] };
            let (s, _, b) = common::send(&base, m, &path, h, &body).await;
            (s, serde_json::from_str::<Value>(&b).unwrap_or(Value::Null))
        }
    };
    let ch = channel(p, "xa-talk").await;

    // 소유자의 직접 멘션 · 그 에이전트가 연 스레드의 답글 · DM. 보통 에이전트는 셋 다 깨고, 외부 실행 에이전트는 하나도 깨지 않는다.
    for (a, wakes_up) in [(&w.mate, true), (&w.bot, false)] {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'r', 'user') returning id::text",
            &[&ch, &a.id],
        )
        .await;
        let dm = one(
            p,
            "insert into channel(name, kind) values ($1, 'dm') returning id::text",
            &[&format!("xa-dm-{}", a.handle)],
        )
        .await;
        for who in [&a.id, &w.owner.id] {
            force(
                p,
                "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
                &[&dm, who],
            )
            .await;
        }
        for (channel, body) in [
            (&ch, json!({ "body": format!("@{} 봐 줘", a.handle) })),
            (&ch, json!({ "body": "답글", "threadRootId": root })),
            (&dm, json!({ "body": "안녕" })),
        ] {
            let before = wakes(p, &a.id).await;
            let (s, r) = req(
                Method::POST,
                format!("/channels/{channel}/messages"),
                body.clone(),
            )
            .await;
            assert!(s.is_success(), "{s} {r}");
            assert_eq!(
                wakes(p, &a.id).await > before,
                wakes_up,
                "{} {body}",
                a.handle
            );
        }
    }
    let denied = one(
        p,
        "select coalesce((select meta->>'mentionDenied' from message where channel_id = $1::uuid and meta ? 'mentionDenied'), '')",
        &[&ch],
    )
    .await;
    assert_eq!(denied, r#"["xa-bot"]"#);

    // `agent.call` — 같은 소유자의 에이전트가 불러도, 소유자가 시킨 턴이어도 거절. 닫는 조건 셋 모두.
    let caller = agent(p, "xa-caller", &w.owner.id, "operator").await;
    let root = one(
        p,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, '@xa-caller', 'user') returning id::text",
        &[&ch, &w.owner.id],
    )
    .await;
    for expect in ["report", "reply", "none"] {
        for cause in [None, Some(root.as_str())] {
            let call = |to: &'static str| {
                let args = json!({ "channelId": ch, "threadRootId": root, "body": "해 줘", "to": [to], "expect": expect });
                let (st, caller) = (st(), caller.clone());
                async move {
                    answer_call(&st, &caller, &args, None, cause, false, true)
                        .await
                        .expect("answered")
                }
            };
            let r = call("xa-bot").await;
            assert!(
                !r.contains("\\\"messageId\\\"") && !r.contains("\\\"delegationId\\\""),
                "{expect} {cause:?} {r}"
            );
            assert_eq!(wakes(p, &w.bot.id).await, 0, "{expect} {cause:?}");
        }
    }
    let before = wakes(p, &w.mate.id).await;
    let args = json!({ "channelId": ch, "threadRootId": root, "body": "해 줘", "to": ["xa-mate"], "expect": "report" });
    answer_call(&st(), &caller, &args, None, None, false, true)
        .await
        .expect("answered");
    assert!(wakes(p, &w.mate.id).await > before);
    let duties = one(
        p,
        "select count(*)::text from team_delegation_item where delegate_account_id = $1::uuid",
        &[&w.bot.id],
    )
    .await;
    assert_eq!(duties, "0");

    // 그 계정으로 글을 쓰려 해도 서지 않는다.
    let args = json!({ "channelId": ch, "threadRootId": root, "body": "@xa-mate 안녕" });
    let r = answer(&st(), &w.bot, &args, None, None, false)
        .await
        .expect("answered");
    assert!(r.contains(external_agent::UNSUPPORTED), "{r}");
    let posted = one(
        p,
        "select count(*)::text from message where author_id = $1::uuid and thread_root_id is not null",
        &[&w.bot.id],
    )
    .await;
    assert_eq!(posted, "0");

    // 설정 라우트 — 뜻이 없는 칸은 409, 이름과 켜고 끄기는 된다. 표의 막음에 걸린 쓰기도 500 이 아니라 409 다.
    let path = |id: &str| format!("/accounts/agents/{id}");
    for body in [
        json!({ "invokeScope": "community" }),
        json!({ "instructions": "x" }),
        json!({ "disabled": false, "model": "m" }),
    ] {
        let (s, r) = req(Method::PATCH, path(&w.bot.id), body.clone()).await;
        assert_eq!(
            (s, &r["error"]["code"]),
            (StatusCode::CONFLICT, &json!(MARK)),
            "{body}"
        );
    }
    let (s, r) = req(
        Method::PATCH,
        path(&w.mate.id),
        json!({ "instructions": "x" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let invoker = |id: &str| format!("/accounts/agents/{id}/invokers/{}", w.owner.id);
    let (s, r) = req(Method::PUT, invoker(&w.bot.id), Value::Null).await;
    assert_eq!(
        (s, &r["error"]["code"]),
        (StatusCode::CONFLICT, &json!(MARK))
    );
    let (s, r) = req(Method::PUT, invoker(&w.mate.id), Value::Null).await;
    assert!(s.is_success(), "{s} {r}");
    let (s, r) = req(Method::PATCH, path(&w.bot.id), json!({ "disabled": true })).await;
    assert_eq!(s, StatusCode::OK, "{r}");
}
