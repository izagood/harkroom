//! 7일 허가의 열쇠 칸(마이그레이션 278)·넓은 기본 키(293)와 시킨 사람별 도구 허가(`HARKROOM_GRANT_PRINCIPAL`)를 실제 스키마에서 본다:
//! 옛 서버의 저장 문장 · 좁은·넓은 기본 키에서 새 저장 문장 · 켜면 시킨 사람의 줄만 · 끄면 두 줄 다 · 읽기·목록·거두기·만료 ·
//! 머지·API·사람 권한 줄은 한 줄 그대로. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::extract::{ConnectInfo, Path, RawQuery, State};
use axum::response::Response;
use harkroom_server::auth::{Account, Auth, Operator, RequireAccount, Via};
use harkroom_server::core::account_grant_give::{AccountGrantGiveState, GIVE_SQL, put_grants};
use harkroom_server::core::account_grant_revoke::{AccountGrantRevokeState, revoke};
use harkroom_server::core::account_grants_read::list_grants;
use harkroom_server::core::decide_approve::{
    ApproveArgs, ApproveOutcome, KEPT_GRANT_EXPIRES, UPSERT_MERGE_GRANT,
    UPSERT_MERGE_GRANT_BY_USER, UPSERT_TOOL_GRANT, UPSERT_TOOL_GRANT_BY_USER, decide_approve,
};
use harkroom_server::core::grant_reads::tool_allows;
use harkroom_server::core::readiness::Gate;
use harkroom_server::core::{account_grants_expired, grant_key, switches};
use harkroom_server::trust_proxy::TrustProxy;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 293 앞의 기본 키 — 제약 이름은 같다.
const NARROW_PKEY: [&str; 2] = [
    "alter table account_grant drop constraint account_grant_pkey",
    "alter table account_grant add constraint account_grant_pkey primary key (account_id, capability, scope)",
];
const WIDE_PKEY: [&str; 2] = [
    "alter table account_grant drop constraint account_grant_pkey",
    "alter table account_grant add constraint account_grant_pkey \
     primary key (account_id, capability, scope, principal_id, repo, repo_path)",
];
/// 앞 릴리스 서버의 저장 문장 꼴.
const OLD_UPSERT: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '7 days', false) \
     on conflict (account_id, capability, scope) do update set granted_by = excluded.granted_by, expires_at = excluded.expires_at";

/// 위치 없는 7일 허가.
const OLD_UPSERT_WIDE: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '7 days', false)";

const RULE: &str = "Bash(git status:*)";

struct Env {
    pool: PgPool,
    alice: String,
    bob: String,
    agent: String,
    ch: String,
    op: String,
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) -> sqlx::Result<u64> {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.map(|r| r.rows_affected())
}

async fn json_of(r: Response) -> Value {
    let b = r.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&b).unwrap_or(Value::Null)
}

fn account(id: &str, kind: &str) -> Account {
    Account {
        id: id.into(),
        handle: "gk".into(),
        display_name: "gk".into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

impl Env {
    fn scope(&self) -> String {
        format!("tool:{}:{RULE}", self.ch)
    }
    fn as_alice(&self) -> RequireAccount {
        let a = account(&self.alice, "human");
        let auth = Auth {
            account: Some(a.clone()),
            via: Some(Via::Session),
            ..Default::default()
        };
        RequireAccount(a, auth)
    }
    async fn switch(&self, v: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_GRANT_PRINCIPAL', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[v],
        )
        .await
        .unwrap();
        switches::reload(&self.pool).await.unwrap();
    }
    /// 명령 판정 스위치.
    async fn judge(&self, v: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[v],
        )
        .await
        .unwrap();
        switches::reload(&self.pool).await.unwrap();
    }
    /// 마이그레이션이 만든 기본 키로 켤 수 있다.
    async fn ready(&self) {
        assert_eq!(
            grant_key::check(&self.pool, &self.pool).await.unwrap(),
            Vec::<String>::new()
        );
    }
    /// 살아 있는 턴 하나 → 원인 글.
    async fn turn(&self, principal: &str) -> String {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.ch, &self.alice],
        )
        .await;
        exec(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, principal_account_id) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '1 hour', nullif($5, '')::uuid)",
            &[&self.agent, &self.op, &m, &self.ch, principal],
        )
        .await
        .unwrap();
        m
    }
    /// `principal` 이 시킨 턴이 요청을 내고(시킨 사람은 임대에서 적는다) 소유자가 7일 승인한다.
    async fn approve(&self, principal: &str) {
        let out = self.press(principal).await;
        assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    }
    /// [`Self::approve`] 의 누름과 그 답.
    async fn press(&self, principal: &str) -> ApproveOutcome {
        let cause = self.turn(principal).await;
        let card = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'card', 'user', \
             '{\"ask\":{\"options\":[{\"id\":\"approve_new_mandate\"},{\"id\":\"deny\"}]}}') returning id::text",
            &[&self.ch, &self.agent],
        )
        .await;
        let req = one(
            &self.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at) \
             values ($1::uuid, 'tool', $2, 'r', $3::uuid, gen_random_uuid(), $4::uuid, now() + interval '1 hour') returning id::text",
            &[&self.agent, RULE, &self.ch, &card],
        )
        .await;
        exec(
            &self.pool,
            grant_key::stamp_request_sql(grant_key::Kind::Tool),
            &[&req, &self.agent, &cause, &self.op],
        )
        .await
        .unwrap();
        decide_approve(
            &self.pool,
            ApproveArgs {
                agent_id: &self.agent,
                request_id: &req,
                actor_id: &self.alice,
                option: "approve",
                has_once: false,
                once: None,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap()
    }
    /// 소유자가 설정 화면에서 허가를 준다 — 답의 상태.
    async fn give(&self, cap: &str, scope: &str, days: &str) -> u16 {
        let until = one(
            &self.pool,
            "select to_char((now() + $1::interval) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\".000Z\"')",
            &[days],
        )
        .await;
        let body = json!({ "capability": cap, "scope": scope, "expiresAt": until });
        put_grants(
            State(Arc::new(AccountGrantGiveState {
                write: self.pool.clone(),
                trust: Arc::new(TrustProxy::None),
            })),
            self.as_alice(),
            Path(self.agent.clone()),
            ConnectInfo("127.0.0.1:9".parse().unwrap()),
            axum::http::Request::put("/")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .status()
        .as_u16()
    }
    /// (이 턴에 싣는 규칙, 모든 채널의 합).
    async fn rules(&self, cause: &str) -> (Value, Value) {
        let me = account(&self.agent, "agent");
        let auth = Auth {
            account: Some(me.clone()),
            operator: Some(Operator {
                id: self.op.clone(),
                owner_account_id: self.alice.clone(),
                name: "gk-op".into(),
            }),
            ..Default::default()
        };
        let v = json_of(
            tool_allows(
                State(Arc::new(self.pool.clone())),
                RequireAccount(me, auth),
                RawQuery(Some(format!("channelId={}&cause={cause}", self.ch))),
            )
            .await,
        )
        .await;
        (v["rules"].clone(), v["reach"].clone())
    }
    /// 도구 허가 줄들의 시킨 사람(정렬).
    async fn owners(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select principal_id::text from account_grant where account_id = $1::uuid and capability = 'tool.allow' order by 1",
        )
        .bind(&self.agent)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
    async fn both(&self) -> Vec<String> {
        let mut v = vec![self.alice.clone(), self.bob.clone()];
        v.sort();
        v
    }
}

async fn env() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["gk_alice"]).await;
    let bob = one(&pool, HUMAN, &["gk_bob"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('gk_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')",
        &[&agent, &alice],
    )
    .await
    .unwrap();
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('gk-c', 'standard') returning id::text",
        &[],
    )
    .await;
    for a in [&alice, &bob, &agent] {
        exec(
            &pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, a],
        )
        .await
        .unwrap();
    }
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'gk-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    Some(Env {
        pool,
        alice,
        bob,
        agent,
        ch,
        op,
    })
}

/// 293 앞의 스키마: 꺼져 있으면 옛 문장도 새 문장도 돈다. 켜면 기본 키를 확인할 때까지 7일을 주지도 싣지도 않고, 확인되면 갈린다.
#[tokio::test]
async fn seven_day_grants_wait_for_the_wide_key() {
    let Some(e) = env().await else { return };
    let scope = e.scope();
    for q in NARROW_PKEY {
        exec(&e.pool, q, &[]).await.unwrap();
    }
    exec(&e.pool, OLD_UPSERT, &[&e.agent, &scope, &e.alice])
        .await
        .unwrap();
    let every = std::time::Duration::from_millis(100);
    let missing = grant_key::check(&e.pool, &e.pool).await.unwrap();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].starts_with("account_grant_pkey"));
    grant_key::watch(e.pool.clone(), e.pool.clone(), every).await;
    let (yes, no) = ((json!([RULE]), json!([RULE])), (json!([]), json!([])));
    let turns = [
        e.turn(&e.alice).await,
        e.turn(&e.bob).await,
        e.turn("").await,
    ];
    assert_eq!(grant_key::gate(&e.agent), Gate::Off);
    e.approve(&e.bob).await;
    assert_eq!(e.owners().await, vec![grant_key::UNSET.to_owned()]);
    for t in &turns {
        assert_eq!(e.rules(t).await, yes);
    }

    e.switch("on").await;
    assert_eq!(grant_key::gate(&e.agent), Gate::Waiting);
    for t in &turns {
        assert_eq!(e.rules(t).await, no);
    }
    exec(
        &e.pool,
        "delete from account_grant where account_id = $1::uuid",
        &[&e.agent],
    )
    .await
    .unwrap();
    let out = e.press(&e.bob).await;
    assert!(
        matches!(
            out,
            ApproveOutcome::Refused {
                code: "not_grantable",
                ..
            }
        ),
        "{out:?}"
    );
    for (cap, scope) in [
        ("tool.allow", scope.as_str()),
        ("repo.merge", "repo:acme/x"),
    ] {
        assert_eq!(e.give(cap, scope, "7 days").await, 409, "{cap}");
    }
    assert!(e.owners().await.is_empty());
    // 다른 허가는 그대로 준다.
    assert_eq!(e.give("repo.read", "repo:acme/x", "7 days").await, 200);

    for q in WIDE_PKEY {
        exec(&e.pool, q, &[]).await.unwrap();
    }
    for _ in 0..100 {
        if grant_key::gate(&e.agent) == Gate::Open {
            break;
        }
        tokio::time::sleep(every).await;
    }
    assert_eq!(grant_key::gate(&e.agent), Gate::Open);
    e.approve(&e.bob).await;
    assert_eq!(e.owners().await, vec![e.bob.clone()]);
    assert_eq!(e.rules(&turns[1]).await, yes);
    assert_eq!(e.rules(&turns[0]).await, no);
}

/// 위치·시킨 사람이 다르면 다른 줄이고, 칸은 정한 허가에 정한 꼴·길이로만 적힌다.
#[tokio::test]
async fn wide_key_shape_and_limits() {
    let Some(e) = env().await else { return };
    e.ready().await;
    let put = async |cap: &str, scope: &str, who: &str, repo: &str, path: &str| -> Option<String> {
        sqlx::query(
            "insert into account_grant (account_id, capability, scope, granted_by, principal_id, repo, repo_path) \
             values ($1::uuid, $2, $3, $4::uuid, $5::uuid, $6, $7)",
        )
        .bind(&e.agent)
        .bind(cap)
        .bind(scope)
        .bind(&e.alice)
        .bind(who)
        .bind(repo)
        .bind(path)
        .execute(&e.pool)
        .await
        .err()
        .map(|x| x.as_database_error().and_then(|d| d.code()).map_or(x.to_string(), |c| c.into_owned()))
    };
    let (none, bob) = (grant_key::UNSET, e.bob.as_str());
    let scope = e.scope();
    // 색인이 줄여 담지 못하게 고르지 않은 글자로 채운다.
    let noise = |n: usize| -> String {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                char::from(
                    b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_-"
                        [(x >> 33) as usize % 64],
                )
            })
            .collect()
    };
    let wide_rule: String = noise(300)
        .bytes()
        .map(|b| char::from_u32(0x1F000 + u32::from(b) * 7).unwrap())
        .collect();
    let longest = format!("tool:{}:{wide_rule}", e.ch);
    for (cap, sc, who, repo, path) in [
        ("tool.allow", scope.as_str(), none, "", ""),
        ("tool.allow", &scope, bob, "", ""),
        ("tool.allow", &scope, bob, "acme/x", "."),
        ("tool.allow", &scope, bob, "acme/x", "a/b"),
        ("tool.allow", &scope, bob, "acme/y", "a/b"),
        ("tool.allow", &scope, bob, "", "/w/a"),
        ("tool.allow", &longest, bob, &noise(201), &noise(1024)),
        ("repo.merge", "repo:acme/x", none, "", ""),
        ("repo.merge", "repo:acme/x", bob, "", ""),
    ] {
        assert_eq!(
            put(cap, sc, who, repo, path).await,
            None,
            "{cap} {repo} {path}"
        );
    }
    assert_eq!(
        put("tool.allow", &scope, bob, "acme/x", ".")
            .await
            .as_deref(),
        Some("23505")
    );
    for (cap, who, repo, path) in [
        ("api.call", bob, "", ""),
        ("repo.read", bob, "", ""),
        ("agent.manage", bob, "", ""),
        ("repo.merge", none, "acme/x", "."),
        ("repo.merge", none, "", "/w/a"),
        ("tool.allow", none, "", "a/b"),
        ("tool.allow", none, "acme/x", ""),
        ("tool.allow", none, "acme/x", "/a"),
        ("tool.allow", none, "acme/x", &noise(1025)),
        ("tool.allow", none, &noise(202), "."),
    ] {
        assert_eq!(
            put(cap, "s", who, repo, path).await.as_deref(),
            Some("23514"),
            "{cap} {repo} {path}"
        );
    }
}

/// 위치가 적힌 줄은 스위치가 꺼져 있어도 턴의 규칙·이미 가진 것·남은 기한에 나오지 않고, 위치 없는 승인을 막지도 않는다.
#[tokio::test]
async fn located_grant_never_applies_elsewhere_while_off() {
    use harkroom_server::core::self_serve::read_held;
    let Some(e) = env().await else { return };
    e.ready().await;
    e.switch("off").await;
    exec(
        &e.pool,
        "insert into account_grant (account_id, capability, scope, granted_by, principal_id, repo, repo_path) \
         values ($1::uuid, 'tool.allow', $2, $3::uuid, $4::uuid, 'acme/x', '.'), ($1::uuid, 'tool.allow', $2, $3::uuid, $4::uuid, '', '/w/a')",
        &[&e.agent, &e.scope(), &e.alice, &e.bob],
    )
    .await
    .unwrap();
    let t = e.turn(&e.bob).await;
    assert_eq!(e.rules(&t).await, (json!([]), json!([])));
    let held = async || {
        read_held(&e.pool, &e.agent, &e.ch)
            .await
            .unwrap()
            .tool_rules
    };
    assert!(held().await.is_empty());
    let kept: Option<(Option<String>, Option<String>)> = sqlx::query_as(KEPT_GRANT_EXPIRES)
        .bind(&e.agent)
        .bind("tool.allow")
        .bind(e.scope())
        .fetch_optional(&e.pool)
        .await
        .unwrap();
    assert!(kept.is_none(), "{kept:?}");
    let wrote: Option<i32> = sqlx::query_scalar(UPSERT_TOOL_GRANT_BY_USER)
        .bind(&e.agent)
        .bind(e.scope())
        .bind(&e.alice)
        .bind("2999-01-01T00:00:00Z")
        .bind("2000-01-01T00:00:00Z")
        .fetch_optional(&e.pool)
        .await
        .unwrap();
    assert_eq!(wrote, Some(1), "위치가 적힌 줄이 위치 없는 승인을 막았다");
    assert_eq!(e.rules(&t).await, (json!([RULE]), json!([RULE])));
    assert_eq!(held().await, vec![RULE.to_owned()]);
}

/// 넓은 기본 키: 옛 서버의 저장 문장은 실패한다 — 그래서 278 다음 릴리스에서 바꿨다. 다른 허가는 여전히 한 줄이다.
#[tokio::test]
async fn wide_key_breaks_only_the_old_statement() {
    let Some(e) = env().await else { return };
    e.ready().await;
    let r = exec(&e.pool, OLD_UPSERT, &[&e.agent, &e.scope(), &e.alice]).await;
    let code = r
        .unwrap_err()
        .as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()));
    assert_eq!(code.as_deref(), Some("42P10"));

    let week = "2999-01-01T00:00:00Z";
    for q in [UPSERT_TOOL_GRANT, UPSERT_TOOL_GRANT] {
        exec(&e.pool, q, &[&e.agent, &e.scope(), &e.alice, week])
            .await
            .unwrap();
    }
    for by in [&e.alice, &e.bob] {
        exec(
            &e.pool,
            UPSERT_MERGE_GRANT,
            &[&e.agent, "repo:acme/x", by, week],
        )
        .await
        .unwrap();
    }
    let now = "2998-01-01T00:00:00Z";
    let kept = sqlx::query(UPSERT_MERGE_GRANT_BY_USER)
        .bind(&e.agent)
        .bind("repo:acme/x")
        .bind(&e.alice)
        .bind(week)
        .bind(now)
        .fetch_optional(&e.pool)
        .await
        .unwrap();
    assert!(kept.is_none(), "살아 있는 머지 허가를 덮었다");
    for (cap, scope) in [
        ("agent.manage", ""),
        ("api.call", "connector:x"),
        ("repo.read", "repo:acme/x"),
    ] {
        for by in [&e.alice, &e.bob] {
            sqlx::query(GIVE_SQL)
                .bind(&e.agent)
                .bind(cap)
                .bind(scope)
                .bind(by)
                .bind(week)
                .bind(false)
                .bind(None::<String>)
                .bind(0i32)
                .bind(false)
                .execute(&e.pool)
                .await
                .unwrap();
        }
    }
    let rows: Vec<(String, i64, bool)> = sqlx::query_as(
        "select capability, count(*), bool_and(granted_by = $2::uuid) from account_grant where account_id = $1::uuid \
         and capability <> 'tool.allow' group by 1 order by 1",
    )
    .bind(&e.agent)
    .bind(&e.bob)
    .fetch_all(&e.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        ["agent.manage", "api.call", "repo.merge", "repo.read"]
            .map(|c| (c.to_owned(), 1, true))
            .to_vec()
    );
    assert_eq!(e.owners().await.len(), 1);
}

/// 켜면 시킨 사람의 줄만, 끄면 두 줄 다. 목록·만료·거두기는 두 줄을 함께 본다.
#[tokio::test]
async fn two_people_hold_the_same_rule() {
    let Some(e) = env().await else { return };
    e.ready().await;
    // 켜기 전의 줄은 표지 값이다 — 켜면 아무 턴에도 맞지 않는다.
    e.approve(&e.alice).await;
    e.switch("on").await;
    assert_eq!(grant_key::gate(&e.agent), Gate::Open);
    let (ta, tb, tx) = (
        e.turn(&e.alice).await,
        e.turn(&e.bob).await,
        e.turn("").await,
    );
    let (yes, no) = ((json!([RULE]), json!([RULE])), (json!([]), json!([])));
    assert_eq!(e.rules(&ta).await, no);
    exec(
        &e.pool,
        "delete from account_grant where account_id = $1::uuid",
        &[&e.agent],
    )
    .await
    .unwrap();

    e.approve(&e.bob).await;
    assert_eq!(e.rules(&tb).await, yes);
    assert_eq!(e.rules(&ta).await, no, "남이 시킨 일의 허가가 통했다");
    assert_eq!(e.rules(&tx).await, no, "시킨 사람을 모르는 턴에 통했다");
    e.approve(&e.alice).await;
    assert_eq!(e.owners().await, e.both().await);
    assert_eq!(e.rules(&ta).await, yes);
    // 시킨 사람을 모르는 요청을 승인해도 그 줄은 아무 턴에도 맞지 않는다.
    e.approve("").await;
    assert_eq!(e.rules(&tx).await, no);
    // 위치가 적힌 줄은 위치를 아는 판정 전까지 맞지 않는다.
    exec(
        &e.pool,
        "update account_grant set repo = 'acme/x', repo_path = '.' where account_id = $1::uuid and principal_id = $2::uuid",
        &[&e.agent, &e.bob],
    )
    .await
    .unwrap();
    assert_eq!(e.rules(&tb).await, no);

    // 끄면 예전 그대로 — 어느 줄로든 통한다.
    exec(
        &e.pool,
        "delete from account_grant where account_id = $1::uuid and principal_id = $2::uuid",
        &[&e.agent, grant_key::UNSET],
    )
    .await
    .unwrap();
    e.switch("off").await;
    for t in [&ta, &tb, &tx] {
        assert_eq!(e.rules(t).await, yes);
    }
    // 소유자가 아닌 사람의 재승인은 살아 있는 줄이 있으면 쓰지 않고, 가장 늦은 기한을 돌려준다.
    let wrote: Option<i32> = sqlx::query_scalar(UPSERT_TOOL_GRANT_BY_USER)
        .bind(&e.agent)
        .bind(e.scope())
        .bind(&e.bob)
        .bind("2999-01-01T00:00:00Z")
        .bind("2000-01-01T00:00:00Z")
        .fetch_optional(&e.pool)
        .await
        .unwrap();
    assert_eq!(wrote, None);
    exec(
        &e.pool,
        "update account_grant set expires_at = '2990-01-01T00:00:00Z' where account_id = $1::uuid and principal_id = $2::uuid",
        &[&e.agent, &e.alice],
    )
    .await
    .unwrap();
    let kept: (Option<String>, Option<String>) = sqlx::query_as(KEPT_GRANT_EXPIRES)
        .bind(&e.agent)
        .bind("tool.allow")
        .bind(e.scope())
        .fetch_one(&e.pool)
        .await
        .unwrap();
    assert_eq!(kept.1.as_deref(), Some("2990-01-01T00:00:00.000Z"));
    let listed = json_of(
        list_grants(
            State(Arc::new(e.pool.clone())),
            e.as_alice(),
            Path(e.agent.clone()),
        )
        .await,
    )
    .await;
    assert_eq!(listed["grants"].as_array().unwrap().len(), 2, "{listed}");

    let trust = Arc::new(TrustProxy::None);
    // 화면에서 기한을 줄이면 두 줄에 다 닿는다.
    let soon = one(
        &e.pool,
        "select to_char((now() + interval '2 days') at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\".000Z\"')",
        &[],
    )
    .await;
    let give = Arc::new(AccountGrantGiveState {
        write: e.pool.clone(),
        trust: trust.clone(),
    });
    let put = || async {
        let body = json!({ "capability": "tool.allow", "scope": e.scope(), "expiresAt": soon });
        let r = put_grants(
            State(give.clone()),
            e.as_alice(),
            Path(e.agent.clone()),
            ConnectInfo("127.0.0.1:9".parse().unwrap()),
            axum::http::Request::put("/")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(r.status(), 200);
    };
    exec(
        &e.pool,
        "update account_grant set granted_by = $2::uuid where account_id = $1::uuid and principal_id = $2::uuid",
        &[&e.agent, &e.bob],
    )
    .await
    .unwrap();
    put().await;
    let far: i64 = sqlx::query_scalar(
        "select count(*) from account_grant where account_id = $1::uuid and expires_at > now() + interval '3 days'",
    )
    .bind(&e.agent)
    .fetch_one(&e.pool)
    .await
    .unwrap();
    assert_eq!(far, 0, "남은 줄이 고친 기한보다 오래 산다");

    // 만료 치우기는 만료된 줄만, 거두기는 같은 규칙의 줄 전부.
    exec(
        &e.pool,
        "update account_grant set expires_at = now() - interval '1 day' where account_id = $1::uuid and principal_id = $2::uuid",
        &[&e.agent, &e.bob],
    )
    .await
    .unwrap();
    assert_eq!(e.rules(&tb).await, yes);
    // 다시 주어도 만료된 남의 줄은 살아나지 않고 준 사람도 그대로다 — 다시 켜면 그 사람의 턴에 통하지 않는다.
    put().await;
    let (dead, by): (bool, String) = sqlx::query_as(
        "select expires_at < now(), granted_by::text from account_grant where account_id = $1::uuid and principal_id = $2::uuid",
    )
    .bind(&e.agent)
    .bind(&e.bob)
    .fetch_one(&e.pool)
    .await
    .unwrap();
    assert!(dead, "만료된 줄이 되살아났다");
    assert_eq!(by, e.bob);
    e.switch("on").await;
    assert_eq!(e.rules(&tb).await, no);
    assert_eq!(e.rules(&ta).await, yes);
    e.switch("off").await;
    let st = Arc::new(AccountGrantRevokeState {
        write: e.pool.clone(),
        trust,
        clear_expired: true,
        by_id: true,
    });
    let req = |uri: String| {
        axum::http::Request::delete(uri)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let cleared = json_of(
        account_grants_expired::clear(
            State(st.clone()),
            e.as_alice(),
            Path(e.agent.clone()),
            req("/x?capability=tool.allow".into()),
        )
        .await,
    )
    .await;
    assert_eq!(cleared["removed"], 1);
    exec(
        &e.pool,
        "insert into account_grant (account_id, capability, scope, granted_by, principal_id) \
         values ($1::uuid, 'tool.allow', $2, $3::uuid, $4::uuid)",
        &[&e.agent, &e.scope(), &e.alice, &e.bob],
    )
    .await
    .unwrap();
    assert!(e.owners().await.len() >= 2);
    let q: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("scope", &e.scope())
        .finish();
    let r = revoke(
        State(st),
        e.as_alice(),
        Path((e.agent.clone(), "tool.allow".into())),
        req(format!("/x?{q}")),
    )
    .await;
    assert_eq!(r.status(), 204);
    assert!(e.owners().await.is_empty());
    assert_eq!(e.rules(&ta).await, no);
}

/// 기다리는 요청은 같은 사람의 것만 같은 요청이다 — 다른 사람의 카드를 가리키지 않는다.
#[tokio::test]
async fn pending_request_is_split_by_principal() {
    use harkroom_server::core::mcp::permission_request::PENDING_SQL;
    let Some(e) = env().await else { return };
    let thread = one(&e.pool, "select gen_random_uuid()::text", &[]).await;
    let mut made = Vec::new();
    for who in [e.bob.as_str(), ""] {
        let cause = e.turn(who).await;
        let req = one(
            &e.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at) \
             values ($1::uuid, 'tool', $2, 'r', $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
            &[&e.agent, RULE, &e.ch, &thread],
        )
        .await;
        exec(
            &e.pool,
            grant_key::stamp_request_sql(grant_key::Kind::Tool),
            &[&req, &e.agent, &cause, &e.op],
        )
        .await
        .unwrap();
        made.push(req);
    }
    let split = grant_key::pending_of_principal(PENDING_SQL, 7);
    let find = async |who: Option<&str>| -> Option<String> {
        sqlx::query_as::<_, (String, Option<String>)>(sqlx::AssertSqlSafe(split.clone()))
            .bind(&e.agent)
            .bind("tool")
            .bind(RULE)
            .bind(&thread)
            .bind(&e.ch)
            .bind("2000-01-01T00:00:00Z")
            .bind(who)
            .fetch_optional(&e.pool)
            .await
            .unwrap()
            .map(|r| r.0)
    };
    assert_eq!(find(Some(&e.bob)).await.as_ref(), Some(&made[0]));
    assert_eq!(find(Some(&e.alice)).await, None);
    assert_eq!(find(None).await.as_ref(), Some(&made[1]));
}

/// 새 요청은 같은 사람이 시킨 지난 요청만 대체한다. 가르지 않으면 앞 그대로 모두 대체한다.
#[tokio::test]
async fn new_request_supersedes_only_the_same_askers() {
    use harkroom_server::core::permission_card::{NewRequest, open_request};
    let Some(e) = env().await else { return };
    for split in [true, false] {
        let thread = one(&e.pool, "select gen_random_uuid()::text", &[]).await;
        let mut old = Vec::new();
        for who in [Some(e.alice.as_str()), Some(e.bob.as_str()), None] {
            let id: String = sqlx::query_scalar(
                "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, principal_account_id) \
                 values ($1::uuid, 'command', 'make x', 'r', $2::uuid, $3::uuid, now() - interval '1 hour', $4::uuid) returning id::text",
            )
            .bind(&e.agent)
            .bind(&e.ch)
            .bind(&thread)
            .bind(who)
            .fetch_one(&e.pool)
            .await
            .unwrap();
            old.push(id);
        }
        let mut tx = e.pool.begin().await.unwrap();
        open_request(
            &mut tx,
            &NewRequest {
                kind: "command",
                agent: &e.agent,
                target: "make x",
                reason: "again",
                warnings: &[],
                channel: &e.ch,
                thread: &thread,
                denial: None,
                mandate: None,
                asker: split.then_some(Some(e.bob.as_str())),
                now: "2098-01-01T00:00:00Z",
                expires: "2098-01-02T00:00:00Z",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let mut replaced = Vec::new();
        for id in &old {
            let s = one(
                &e.pool,
                "select status from permission_request where id = $1::uuid",
                &[id],
            )
            .await;
            replaced.push(s == "superseded");
        }
        assert_eq!(replaced, [!split, true, !split], "split {split}");
    }
}

/// 파일이 달라져 다시 청하면 기다리던 요청을 대체한다. 가르면 같은 사람의 것만이고, 같은 파일로 기다리는 요청은 남는다.
#[tokio::test]
async fn changed_files_supersede_only_the_same_askers() {
    use harkroom_server::core::mcp::permission_request::supersede_changed_sql;
    let Some(e) = env().await else { return };
    for split in [true, false] {
        let thread = one(&e.pool, "select gen_random_uuid()::text", &[]).await;
        let add = async |who: Option<&str>, files: &str| -> String {
            sqlx::query_scalar(
                "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, \
                    principal_account_id, file_digests) \
                 values ($1::uuid, 'command', 'make y', 'r', $2::uuid, $3::uuid, now() + interval '1 hour', $4::uuid, $5::jsonb) \
                 returning id::text",
            )
            .bind(&e.agent)
            .bind(&e.ch)
            .bind(&thread)
            .bind(who)
            .bind(files)
            .fetch_one(&e.pool)
            .await
            .unwrap()
        };
        let (was, now) = (
            r#"[{"path":"/a","sha256":"1"}]"#,
            r#"[{"path":"/a","sha256":"2"}]"#,
        );
        let bob = Some(e.bob.as_str());
        let old = [
            add(Some(&e.alice), was).await,
            add(bob, was).await,
            add(None, was).await,
            add(bob, now).await,
        ];
        let new = add(bob, now).await;
        sqlx::query(supersede_changed_sql(split, false))
            .bind(&new)
            .bind(now)
            .bind("2026-01-01T00:00:00Z")
            .execute(&e.pool)
            .await
            .unwrap();
        let mut replaced = Vec::new();
        for id in old.iter().chain([&new]) {
            let s = one(
                &e.pool,
                "select status from permission_request where id = $1::uuid",
                &[id],
            )
            .await;
            replaced.push(s == "superseded");
        }
        assert_eq!(
            replaced,
            [!split, true, !split, false, false],
            "split {split}"
        );
    }
}

/// 명령 카드의 [이번 실행만]·[7일](`HARKROOM_JUDGE=on`): 이번 실행은 카드의 답으로 깨어난 턴에만 맞고, 7일은 정확 꼴 한 줄이다.
/// 꺼져 있으면 두 단추는 쓰기 없이 거절된다.
#[tokio::test]
async fn command_card_turn_and_week() {
    use harkroom_server::core::approval_line;
    let Some(e) = env().await else { return };
    let thread = one(&e.pool, "select gen_random_uuid()::text", &[]).await;
    let decide = async |command: &str, option: &str| -> (String, String, ApproveOutcome) {
        let card = one(
            &e.pool,
            "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'card', 'user', \
             '{\"ask\":{\"options\":[{\"id\":\"approve_once\"},{\"id\":\"approve_turn\"},{\"id\":\"approve_exact_7d\"},{\"id\":\"deny\"}]}}') returning id::text",
            &[&e.ch, &e.agent],
        )
        .await;
        let req = one(
            &e.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, file_digests, expires_at) \
             values ($1::uuid, 'command', $2, 'r', $3::uuid, $4::uuid, $5::uuid, '[]'::jsonb, now() + interval '1 hour') returning id::text",
            &[&e.agent, command, &e.ch, &thread, &card],
        )
        .await;
        let out = decide_approve(
            &e.pool,
            ApproveArgs {
                agent_id: &e.agent,
                request_id: &req,
                actor_id: &e.alice,
                option,
                has_once: false,
                once: None,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        (req, card, out)
    };
    let week = approval_line::OPTION_WEEK;
    for o in ["approve_turn", week] {
        let (_, _, out) = decide("npm run build", o).await;
        assert!(!matches!(out, ApproveOutcome::Granted { .. }), "off {o}");
    }
    exec(
        &e.pool,
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await
    .unwrap();
    switches::reload(&e.pool).await.unwrap();

    let (_, _, out) = decide("git status", week).await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    let scope = one(
        &e.pool,
        "select scope from account_grant where account_id = $1::uuid and capability = 'tool.allow'",
        &[&e.agent],
    )
    .await;
    assert_eq!(scope, format!("tool:{}:Bash(git status)", e.ch));
    let (_, _, out) = decide("a; b", week).await;
    assert!(!matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");

    let (req, card, out) = decide("make test | tail -5", "approve_turn").await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    let lease = one(
        &e.pool,
        "select lease_id::text from command_grant where request_id = $1::uuid and not single_use",
        &[&req],
    )
    .await;
    assert_eq!(lease, grant_key::UNSET);

    // 다른 턴에도 맞추는 문장은 권한을 확인한 뒤에만 쓴다 — 임대 표를 못 읽는 역할이면 앞 문장으로 남는다.
    assert!(!approval_line::turn_on(&e.agent));
    assert!(approval_line::check_turn(&e.pool).await.unwrap().is_empty());
    assert!(approval_line::turn_on(&e.agent));
    let role = format!("turn_ro_{}", std::process::id());
    for q in [
        format!("create role {role} login password 'x'"),
        format!("grant select on permission_request, command_grant to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&e.pool)
            .await
            .unwrap();
    }
    let opts = e.pool.connect_options().as_ref().clone();
    let narrow = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    let missing = approval_line::check_turn(&narrow).await.unwrap();
    assert_eq!(missing.len(), 3, "{missing:?}");
    assert!(!approval_line::turn_on(&e.agent));
    narrow.close().await;
    for q in [format!("drop owned by {role}"), format!("drop role {role}")] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&e.pool)
            .await
            .unwrap();
    }

    let fragments: Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    // 찾는 문장: 카드가 원인인 임대만 맞는다.
    let find = approval_line::with_turn_grants(fragments["grant_match_command"].as_str().unwrap());
    let find = format!("with t as ({find}) select t.id::text, t.\"singleUse\" from t");
    let hit = async |cause: &str| -> bool {
        let lease = one(
            &e.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
            &[&e.agent, &e.op, cause, &e.ch, &thread],
        )
        .await;
        let now = one(
            &e.pool,
            "select to_char(now() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            &[],
        )
        .await;
        sqlx::query_as::<_, (String, bool)>(sqlx::AssertSqlSafe(find.clone()))
            .bind(&e.agent)
            .bind(&e.ch)
            .bind(&thread)
            .bind("make test | tail -5")
            .bind(now)
            .bind("[]")
            .bind("/w")
            .bind(lease)
            .bind(Vec::<String>::new())
            .fetch_optional(&e.pool)
            .await
            .unwrap()
            .is_some()
    };
    let other = one(
        &e.pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&e.ch, &e.alice],
    )
    .await;
    assert!(!hit(&other).await);
    assert!(hit(&card).await);
}

/// 위치에 묶는 7일의 저장: 꺼져 있으면 위치 없는 요청은 지금처럼 위치 없는 줄이고, 위치가 적힌 요청은 그 위치째로 적는다. 켰는데 확인 전이면
/// 위치에 묶는 명령은 저장하지 않는다. 확인되면 위치가 없거나 다른 폴더를 가리키는 명령은
/// 저장하지 않고, 위치마다 줄이 갈리며, 그 줄은 턴에 실리지 않는다. 소유자가 아닌 사람은 같은 위치의 살아 있는 줄을 덮지 않는다.
#[tokio::test]
async fn placed_week_is_stored_only_with_a_place() {
    use harkroom_server::core::approval_line::OPTION_WEEK;
    use harkroom_server::core::grant_place::{self, Place};
    let Some(e) = env().await else { return };
    // 명령 카드의 7일과 도구 카드의 승인.
    let press = async |kind: &str, target: &str, option: &str, repo: &str, path: &str| {
        let meta =
            json!({ "ask": { "options": [{ "id": option }, { "id": "deny" }] } }).to_string();
        let card = one(
            &e.pool,
            "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'card', 'user', $3::jsonb) \
             returning id::text",
            &[&e.ch, &e.agent, &meta],
        )
        .await;
        let req = one(
            &e.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, file_digests, expires_at, repo, repo_path) \
             values ($1::uuid, $6, $2, 'r', $3::uuid, gen_random_uuid(), $7::uuid, '[]'::jsonb, now() + interval '1 hour', \
                     case when $5 <> '' then $4 end, nullif($5, '')) returning id::text",
            &[&e.agent, target, &e.ch, repo, path, kind, &card],
        )
        .await;
        decide_approve(
            &e.pool,
            ApproveArgs {
                agent_id: &e.agent,
                request_id: &req,
                actor_id: &e.alice,
                option,
                has_once: false,
                once: None,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap()
    };
    let week = async |c: &str, r: &str, p: &str| press("command", c, OPTION_WEEK, r, p).await;
    let tool = async |c: &str, r: &str, p: &str| {
        press("tool", &format!("Bash({c})"), "approve", r, p).await
    };
    let refused = |out: &ApproveOutcome| {
        matches!(
            out,
            ApproveOutcome::Refused {
                code: "not_grantable",
                ..
            }
        )
    };
    let rows = async || -> Vec<(String, String, String)> {
        sqlx::query_as(
            "select split_part(scope, ':', 3), repo, repo_path from account_grant where account_id = $1::uuid order by 1, 2, 3",
        )
        .bind(&e.agent)
        .fetch_all(&e.pool)
        .await
        .unwrap()
    };
    let row = |c: &str, r: &str, p: &str| (format!("Bash({c})"), r.to_owned(), p.to_owned());

    for (c, r, p) in [
        ("make a", "", ""),
        ("make b", "acme/app", "."),
        ("make -C x c", "", ""),
    ] {
        let out = tool(c, r, p).await;
        assert!(matches!(out, ApproveOutcome::Granted { .. }), "{c} {out:?}");
    }
    let before = vec![
        row("make -C x c", "", ""),
        row("make a", "", ""),
        row("make b", "acme/app", "."),
    ];
    let sorted = |mut v: Vec<(String, String, String)>| {
        v.sort();
        v
    };
    assert_eq!(sorted(rows().await), sorted(before));
    exec(&e.pool, "delete from account_grant", &[])
        .await
        .unwrap();

    e.judge("on").await;
    assert!(!grant_place::ready());
    for (r, p) in [("", ""), ("acme/app", ".")] {
        for out in [week("make a", r, p).await, tool("make a", r, p).await] {
            assert!(refused(&out), "{r} {out:?}");
        }
    }
    assert!(rows().await.is_empty());
    let out = press("command", "make a", "approve_once", "", "").await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    let out = week("git log", "", "").await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    assert_eq!(rows().await, [row("git log", "", "")]);
    exec(&e.pool, "delete from account_grant", &[])
        .await
        .unwrap();

    assert!(
        grant_place::prepare(&e.pool, &e.pool)
            .await
            .unwrap()
            .is_empty()
    );
    for (c, r, p) in [("make a", "", ""), ("make -C x a", "acme/app", ".")] {
        let out = week(c, r, p).await;
        assert!(refused(&out), "{c} {out:?}");
    }
    assert!(rows().await.is_empty());
    for (r, p) in [("acme/app", "."), ("acme/app", "sub"), ("", "/w")] {
        let out = week("make a", r, p).await;
        assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    }
    assert_eq!(
        sorted(rows().await),
        sorted(vec![
            row("make a", "", "/w"),
            row("make a", "acme/app", "."),
            row("make a", "acme/app", "sub"),
        ])
    );
    let turn = e.turn(&e.alice).await;
    assert_eq!(e.rules(&turn).await, (json!([]), json!([])));
    let audited = one(
        &e.pool,
        "select string_agg(concat_ws(' ', detail->>'repo', detail->>'repoPath'), ',' order by id) from audit_log \
          where action = 'grant.given' and detail->>'scope' like '%(make a)' and detail ? 'repo'",
        &[],
    )
    .await;
    assert_eq!(audited, "acme/app .,acme/app sub, /w");
    // 어디서나 같은 명령은 위치 없는 줄 그대로이고 턴에 실린다.
    let out = week("git status", "", "").await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    assert_eq!(e.rules(&turn).await.0, json!(["Bash(git status)"]));

    let scope = format!("tool:{}:Bash(make a)", e.ch);
    let mut conn = e.pool.acquire().await.unwrap();
    let by_bob = grant_place::Row {
        agent: &e.agent,
        scope: &scope,
        actor: &e.bob,
        as_owner: false,
        principal: None,
        expires: Some("2999-01-01T00:00:00Z"),
        now: "2026-01-01T00:00:00Z",
    };
    let at = Place::new("acme/app", ".").unwrap();
    let kept = grant_place::write(&mut conn, by_bob, &at).await.unwrap();
    assert!(kept.is_some_and(|k| !k.0.starts_with("2999")));
    let other = Place::new("acme/app", "other").unwrap();
    let kept = grant_place::write(&mut conn, by_bob, &other).await.unwrap();
    assert_eq!(kept, None);
}

/// 실행 직전에 찾기: 저장소와 위치와 명령과 채널이 모두 같을 때만 맞고, 시킨 사람별로 가르면 그 사람의 줄만 맞는다. 끄면 찾지 않는다.
#[tokio::test]
async fn a_placed_grant_is_found_only_at_its_place() {
    use harkroom_server::core::grant_place::{self, Ask, Place};
    let Some(e) = env().await else { return };
    e.ready().await;
    e.judge("on").await;
    let here = Place::new("acme/app", "sub").unwrap();
    let scope = format!("tool:{}:Bash(make a)", e.ch);
    let write = async |principal: Option<&str>, expires: &str| {
        let mut conn = e.pool.acquire().await.unwrap();
        let row = grant_place::Row {
            agent: &e.agent,
            scope: &scope,
            actor: &e.alice,
            as_owner: true,
            principal,
            expires: Some(expires),
            now: "2026-01-01T00:00:00Z",
        };
        grant_place::write(&mut conn, row, &here).await.unwrap();
    };
    let ask = Ask {
        agent: &e.agent,
        channel: &e.ch,
        principal: Some(&e.bob),
        command: "make a",
        place: Some(&here),
    };
    let hit = async |a: Ask<'_>| grant_place::find(&e.pool, a).await.unwrap().is_some();
    write(None, "2999-01-01T00:00:00Z").await;
    assert!(!hit(ask).await, "not prepared");
    assert!(
        grant_place::prepare(&e.pool, &e.pool)
            .await
            .unwrap()
            .is_empty()
    );
    let found = grant_place::find(&e.pool, ask).await.unwrap().unwrap();
    let id = one(&e.pool, "select id::text from account_grant", &[]).await;
    assert_eq!((found.id, found.expires_ms), (id, 32_472_144_000_000));

    let places = [
        Place::new("acme/app", ".").unwrap(),
        Place::new("acme/app", "sub/x").unwrap(),
        Place::new("acme/other", "sub").unwrap(),
        Place::new("", "/sub").unwrap(),
    ];
    for p in &places {
        assert!(
            !hit(Ask {
                place: Some(p),
                ..ask
            })
            .await,
            "{p:?}"
        );
    }
    assert!(!hit(Ask { place: None, ..ask }).await);
    for command in ["make b", "make a b", "make -C x a", "git status"] {
        assert!(!hit(Ask { command, ..ask }).await, "{command}");
    }
    assert!(
        !hit(Ask {
            channel: &e.op,
            ..ask
        })
        .await
    );
    assert!(
        !hit(Ask {
            agent: &e.bob,
            ..ask
        })
        .await
    );

    // 시킨 사람별로 가른다.
    e.switch("on").await;
    assert!(!hit(ask).await);
    write(Some(&e.bob), "2999-01-01T00:00:00Z").await;
    assert!(hit(ask).await);
    assert!(
        !hit(Ask {
            principal: Some(&e.alice),
            ..ask
        })
        .await
    );
    assert!(
        !hit(Ask {
            principal: None,
            ..ask
        })
        .await
    );
    e.switch("off").await;

    // 위치 없는 줄은 이 읽기에 맞지 않고, 지난 줄과 정할 수 없게 된 사람이 준 줄도 맞지 않는다.
    exec(
        &e.pool,
        "update account_grant set granted_by = $1::uuid",
        &[&e.bob],
    )
    .await
    .unwrap();
    exec(
        &e.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&e.bob],
    )
    .await
    .unwrap();
    assert!(!hit(ask).await);
    exec(
        &e.pool,
        "update account_grant set granted_by = $1::uuid",
        &[&e.alice],
    )
    .await
    .unwrap();
    assert!(hit(ask).await);
    exec(&e.pool, "update account_grant set expires_at = now()", &[])
        .await
        .unwrap();
    assert!(!hit(ask).await);
    exec(&e.pool, "delete from account_grant", &[])
        .await
        .unwrap();
    exec(&e.pool, OLD_UPSERT_WIDE, &[&e.agent, &scope, &e.alice])
        .await
        .unwrap();
    assert!(!hit(ask).await);
    exec(&e.pool, "delete from account_grant", &[])
        .await
        .unwrap();
    write(None, "2999-01-01T00:00:00Z").await;
    assert!(hit(ask).await);
    e.judge("off").await;
    assert!(!hit(ask).await);
}

/// 위치 없이 이미 준 것: 켰는데 확인 전이면 위치에 묶는 규칙은 하나도 실리지 않는다. 확인되면 앞부분 꼴은 실리지 않고, 정확 꼴은 7일 안으로 줄인 뒤에 실린다. 껐다가 다시 켜도 기한이 늘지 않는다.
/// 설정 화면은 켜져 있을 때만 위치에 묶는 규칙을 받지 않는다.
#[tokio::test]
async fn approvals_given_before_places_end_within_a_week() {
    use harkroom_server::core::grant_place;
    let Some(e) = env().await else { return };
    let give = Arc::new(AccountGrantGiveState {
        write: e.pool.clone(),
        trust: Arc::new(TrustProxy::None),
    });
    let put = async |rule: &str, days: &'static str| {
        let until = one(
            &e.pool,
            "select to_char((now() + $1::interval) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\".000Z\"')",
            &[days],
        )
        .await;
        let body = json!({ "capability": "tool.allow", "scope": format!("tool:{}:{rule}", e.ch), "expiresAt": until });
        put_grants(
            State(give.clone()),
            e.as_alice(),
            Path(e.agent.clone()),
            ConnectInfo("127.0.0.1:9".parse().unwrap()),
            axum::http::Request::put("/")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .status()
        .as_u16()
    };
    let (far, near) = ("Bash(make far)", "Bash(make near)");
    let all = [far, near, "Bash(make pre:*)", "Bash(git status:*)"];
    for (rule, days) in all.iter().zip(["20 days", "3 days", "3 days", "20 days"]) {
        assert_eq!(put(rule, days).await, 200, "{rule}");
    }
    let turn = e.turn(&e.alice).await;
    let sorted = |mut v: Vec<&str>| {
        v.sort_unstable();
        json!(v)
    };
    let every = sorted(all.to_vec());
    assert_eq!(e.rules(&turn).await, (every.clone(), every.clone()));
    e.judge("on").await;
    let anywhere = json!(["Bash(git status:*)"]);
    assert_eq!(e.rules(&turn).await, (anywhere.clone(), anywhere));
    assert_eq!(put("Bash(make x)", "3 days").await, 400);
    e.judge("off").await;
    // 꺼져 있으면 아무것도 줄이지 않는다.
    assert!(
        grant_place::prepare(&e.pool, &e.pool)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(grant_place::cap_leftovers(&e.pool).await.unwrap(), 0);
    assert_eq!(e.rules(&turn).await.0, every);

    e.judge("on").await;
    let short = sorted(vec![near, "Bash(git status:*)"]);
    assert_eq!(e.rules(&turn).await, (short.clone(), short));
    assert_eq!(grant_place::cap_leftovers(&e.pool).await.unwrap(), 1);
    let kept = sorted(vec![far, near, "Bash(git status:*)"]);
    assert_eq!(e.rules(&turn).await, (kept.clone(), kept));
    let left = async |rule: &str| -> f64 {
        sqlx::query_scalar(
            "select (extract(epoch from expires_at - now()) / 86400)::float8 from account_grant where scope like '%:' || $1",
        )
        .bind(rule)
        .fetch_one(&e.pool)
        .await
        .unwrap()
    };
    assert!((6.9..=7.0).contains(&left(far).await));
    assert!((2.9..=3.0).contains(&left(near).await));
    assert!(left("Bash(git status:*)").await > 19.0);
    let audited = one(
        &e.pool,
        "select count(*)::text from audit_log where action = 'grant.updated' and detail->>'via' = 'grant_place'",
        &[],
    )
    .await;
    assert_eq!(audited, "1");

    exec(
        &e.pool,
        "update account_grant set expires_at = expires_at - interval '2 days' where scope like '%(make far)'",
        &[],
    )
    .await
    .unwrap();
    e.judge("off").await;
    e.judge("on").await;
    assert_eq!(grant_place::cap_leftovers(&e.pool).await.unwrap(), 0);
    assert!(left(far).await < 5.0);

    for rule in [
        "Bash(make x)",
        "Bash(make x:*)",
        "Bash(npm run:*)",
        "Bash(./x.sh a:*)",
    ] {
        assert_eq!(put(rule, "3 days").await, 400, "{rule}");
    }
    assert_eq!(put("Bash(git log:*)", "3 days").await, 200);
    e.judge("off").await;
    assert_eq!(put("Bash(make x)", "3 days").await, 200);
}

/// 설정 화면에서 준 머지 허가: 켜면 준 사람의 줄, 끄면 시킨 사람 없는 줄이고 남은 줄의 기한도 넘지 않는다. 소유자가 아닌 승인은 살아 있는
/// 다른 줄이 있으면 쓰지 않는다. 같은 저장소가 여러 줄이어도 목록에는 한 번 나온다.
#[tokio::test]
async fn merge_grants_from_settings_and_leftover_rows() {
    let Some(e) = env().await else { return };
    e.ready().await;
    const REPO: &str = "repo:acme/x";
    let rows = async || -> Vec<(String, String, bool)> {
        sqlx::query_as(
            "select principal_id::text, granted_by::text, expires_at > now() + interval '3 days' from account_grant \
              where account_id = $1::uuid and capability = 'repo.merge' order by granted_at",
        )
        .bind(&e.agent)
        .fetch_all(&e.pool)
        .await
        .unwrap()
    };
    let put = async |days: &str| assert_eq!(e.give("repo.merge", REPO, days).await, 200);
    e.switch("on").await;
    put("7 days").await;
    assert_eq!(rows().await, [(e.alice.clone(), e.alice.clone(), true)]);

    e.switch("off").await;
    // 켰을 때의 줄이 살아 있으면 소유자가 아닌 승인은 새 줄을 더하지 않는다.
    let by_user = async || -> Option<i32> {
        sqlx::query_scalar(UPSERT_MERGE_GRANT_BY_USER)
            .bind(&e.agent)
            .bind(REPO)
            .bind(&e.bob)
            .bind("2999-01-01T00:00:00Z")
            .bind(one(&e.pool, "select now()::text", &[]).await)
            .fetch_optional(&e.pool)
            .await
            .unwrap()
    };
    assert_eq!(by_user().await, None);
    put("2 days").await;
    assert_eq!(
        rows().await,
        [
            (e.alice.clone(), e.alice.clone(), false),
            (grant_key::UNSET.to_owned(), e.alice.clone(), false),
        ]
    );
    let me = account(&e.agent, "agent");
    let auth = Auth {
        account: Some(me.clone()),
        operator: Some(Operator {
            id: e.op.clone(),
            owner_account_id: e.alice.clone(),
            name: "gk-op".into(),
        }),
        ..Default::default()
    };
    let listed = json_of(
        harkroom_server::core::agent_grants_read::merge_grants(
            State(Arc::new(e.pool.clone())),
            RequireAccount(me, auth),
        )
        .await,
    )
    .await;
    assert_eq!(listed["repos"], json!(["acme/x"]));

    exec(
        &e.pool,
        "update account_grant set expires_at = now() - interval '1 day' where account_id = $1::uuid",
        &[&e.agent],
    )
    .await
    .unwrap();
    assert_eq!(by_user().await, Some(1));
}

/// 목록은 줄마다 저장소·위치·상태를 싣고, 줄 id 로 거두면 그 줄만 없어진다. 능력과 scope 로 거두는 길은 전처럼 같은 규칙을 모두 거둔다.
#[tokio::test]
async fn the_list_shows_places_and_one_row_is_revoked_by_id() {
    use harkroom_server::core::account_grant_revoke::revoke_one;
    use harkroom_server::core::grant_place;
    let Some(e) = env().await else { return };
    let other = one(
        &e.pool,
        "insert into account(handle, display_name, kind) values ('gk_other', 'o', 'agent') returning id::text",
        &[],
    )
    .await;
    let scope = |rule: &str| format!("tool:{}:{rule}", e.ch);
    let add = async |agent: &str, cap: &str, scope: &str, repo: &str, path: &str| {
        one(
            &e.pool,
            "insert into account_grant (account_id, capability, scope, granted_by, repo, repo_path, expires_at) \
             values ($1::uuid, $2, $3, $4::uuid, $5, $6, now() + interval '3 days') returning id::text",
            &[agent, cap, scope, &e.alice, repo, path],
        )
        .await
    };
    let make = scope("Bash(make a)");
    let root = add(&e.agent, "tool.allow", &make, "acme/app", ".").await;
    let sub = add(&e.agent, "tool.allow", &make, "acme/app", "sub").await;
    let dir = add(&e.agent, "tool.allow", &make, "", "/w").await;
    let any = add(&e.agent, "tool.allow", &make, "", "").await;
    let npm = scope("Bash(npm run:*)");
    let prefix = add(&e.agent, "tool.allow", &npm, "", "").await;
    let git = scope("Bash(git status:*)");
    let free = add(&e.agent, "tool.allow", &git, "", "").await;
    let merge = add(&e.agent, "repo.merge", "repo:acme/app", "", "").await;
    let admin_only = add(&e.agent, "channel.create", "", "", "").await;
    let foreign = add(&other, "tool.allow", &make, "acme/app", ".").await;

    let list = async || {
        let v = json_of(
            list_grants(
                State(Arc::new(e.pool.clone())),
                e.as_alice(),
                Path(e.agent.clone()),
            )
            .await,
        )
        .await;
        v["grants"].as_array().unwrap().clone()
    };
    let states = async |want: &[(&String, &str, &str, &str)]| {
        let rows = list().await;
        for (id, repo, path, state) in want {
            let r = rows.iter().find(|r| r["id"] == json!(id)).unwrap();
            assert_eq!(
                (&r["repo"], &r["repoPath"], &r["placeState"]),
                (&json!(repo), &json!(path), &json!(state)),
                "{r}"
            );
        }
    };
    states(&[
        (&root, "acme/app", ".", "closed"),
        (&any, "", "", "anywhere"),
        (&prefix, "", "", "anywhere"),
        (&free, "", "", "none"),
        (&merge, "", "", "none"),
    ])
    .await;
    e.judge("on").await;
    states(&[
        (&root, "acme/app", ".", "closed"),
        (&any, "", "", "closed"),
        (&prefix, "", "", "closed"),
        (&free, "", "", "none"),
    ])
    .await;
    assert!(
        grant_place::prepare(&e.pool, &e.pool)
            .await
            .unwrap()
            .is_empty()
    );
    states(&[
        (&root, "acme/app", ".", "bound"),
        (&sub, "acme/app", "sub", "bound"),
        (&dir, "", "/w", "bound"),
        (&any, "", "", "anywhere"),
        (&prefix, "", "", "closed"),
        (&free, "", "", "none"),
        (&merge, "", "", "none"),
        (&admin_only, "", "", "none"),
    ])
    .await;

    let st = Arc::new(AccountGrantRevokeState {
        write: e.pool.clone(),
        trust: Arc::new(TrustProxy::None),
        clear_expired: false,
        by_id: true,
    });
    let req = |uri: String| {
        axum::http::Request::delete(uri)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let drop_one = async |who: &str, admin: bool, agent: &str, id: &str| {
        let mut a = account(who, "human");
        a.is_admin = admin;
        let auth = Auth {
            account: Some(a.clone()),
            via: Some(Via::Session),
            ..Default::default()
        };
        revoke_one(
            State(st.clone()),
            RequireAccount(a, auth),
            Path((agent.to_owned(), id.to_owned())),
            req("/x".into()),
        )
        .await
        .status()
        .as_u16()
    };
    let ids = async || -> Vec<String> {
        let mut v: Vec<String> = list()
            .await
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        v.sort();
        v
    };
    let without = |gone: &[&String]| {
        let mut v: Vec<String> = [&root, &sub, &dir, &any, &prefix, &free, &merge, &admin_only]
            .into_iter()
            .filter(|i| !gone.contains(i))
            .cloned()
            .collect();
        v.sort();
        v
    };
    // 소유자가 아니면 줄이 있든 없든 같은 답이다.
    let none = "00000000-0000-4000-8000-000000000999";
    assert_eq!(drop_one(&e.bob, false, &e.agent, &root).await, 403);
    assert_eq!(drop_one(&e.bob, false, &e.agent, none).await, 403);
    assert_eq!(drop_one(&e.alice, false, &e.agent, none).await, 404);
    assert_eq!(drop_one(&e.alice, false, &e.agent, "x").await, 400);
    // 다른 에이전트의 줄은 그 에이전트의 주소로만 거둔다.
    assert_eq!(drop_one(&e.alice, false, &e.agent, &foreign).await, 404);
    assert_eq!(drop_one(&e.alice, false, &other, &foreign).await, 403);
    assert_eq!(drop_one(&e.alice, false, &e.agent, &admin_only).await, 403);
    assert_eq!(ids().await, without(&[]));

    let said = e.turn(&e.alice).await;
    let mandate = one(
        &e.pool,
        "insert into mandate(owner_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
        &[&e.alice, &said, &e.ch],
    )
    .await;
    for rule in ["Bash(make a)", "Bash(git status:*)"] {
        exec(
            &e.pool,
            "insert into mandate_line(mandate_id, cap, scope, agent_ids, granted_by, via) \
             values ($1::uuid, 'tool', $2, array[$3::uuid], $4::uuid, 'button')",
            &[&mandate, rule, &e.agent, &e.alice],
        )
        .await
        .unwrap();
    }
    assert_eq!(drop_one(&e.alice, false, &e.agent, &sub).await, 204);
    assert_eq!(ids().await, without(&[&sub]));
    // 위임장의 같은 규칙 줄도 거둔다. 다른 규칙의 줄은 남는다.
    let live = one(
        &e.pool,
        "select string_agg(scope, ',') from mandate_line where revoked_at is null",
        &[],
    )
    .await;
    assert_eq!(live, "Bash(git status:*)");
    assert_eq!(drop_one(&e.alice, false, &e.agent, &sub).await, 404);
    let audited = one(
        &e.pool,
        "select concat_ws(' ', detail->>'grantId', detail->>'repo', detail->>'repoPath', actor_id::text) from audit_log \
          where action = 'grant.revoked'",
        &[],
    )
    .await;
    assert_eq!(audited, format!("{sub} acme/app sub {}", e.alice));
    assert_eq!(drop_one(&e.bob, true, &e.agent, &admin_only).await, 204);
    assert_eq!(drop_one(&e.alice, false, &e.agent, &merge).await, 204);
    assert_eq!(ids().await, without(&[&sub, &admin_only, &merge]));

    let q: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("scope", &make)
        .finish();
    let r = revoke(
        State(st.clone()),
        e.as_alice(),
        Path((e.agent.clone(), "tool.allow".into())),
        req(format!("/x?{q}")),
    )
    .await;
    assert_eq!(r.status(), 204);
    let mut left = vec![prefix.clone(), free.clone()];
    left.sort();
    assert_eq!(ids().await, left);
}
