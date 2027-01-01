//! 서버가 맡는 MCP 로그인의 토큰 주기(305)를 실제 스키마·라우트와 **가짜 공급자**로 본다. 진짜 공급자에는 보내지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 거절 조건마다 하나씩 어긋내 보고, 그때마다 봉투를 열지 않았고 「줬다」도 적히지 않았는지 본다.
//! - 기기 회수·책임자 변경·연결 끊기와 겹치면 기다렸다가 거절한다.
//! - 기기를 거두는 세 길(회수·교체·계정 삭제)마다 준 토큰이 취소 목록에 든다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::exec_credential::allow_add_harness;
use harkroom_server::core::mcp_login_hand::{self as hand, Ask, Denial, Handed};
use harkroom_server::core::mcp_login_refresh::Ctx;
use harkroom_server::core::mcp_login_routes::{McpLoginState, Mode, routes};
use harkroom_server::core::mcp_login_store::{self as store, Issued, LoginBox, Token};
use harkroom_server::core::mcp_login_wire::{Call, Reply, Wire};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::{OpOut, OperatorHub};
use harkroom_server::core::relay::{RelayHub, RunnerReg, set_process_relay};
use harkroom_server::core::{account_delete, agent_create, mcp_login_revoke as revoke};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OWNER: &str = "00000000-0000-4000-8000-0000000000a1";
const ADMIN: &str = "00000000-0000-4000-8000-0000000000a2";
const AGENT: &str = "00000000-0000-4000-8000-0000000000b1";
const DEVICE: &str = "00000000-0000-4000-8000-0000000000d1";
const LEASE: &str = "00000000-0000-4000-8000-0000000000e1";
const CHANNEL: &str = "00000000-0000-4000-8000-0000000000c1";
const CAUSE: &str = "00000000-0000-4000-8000-0000000000f1";

type Log = Arc<Mutex<Vec<String>>>;

/// 갱신에는 번호가 오르는 토큰을(`down` 이면 답 없음), 취소에는 됐다고 답한다. 보낸 경로를 적는다.
fn provider(log: &Log, down: bool) -> Wire {
    let (log, n) = (log.clone(), Arc::new(Mutex::new(1)));
    Arc::new(
        move |c: Call| -> Pin<Box<dyn Future<Output = Reply> + Send>> {
            log.lock().unwrap().push(c.url.path().to_owned());
            let body = if c.url.path().contains("revoke") {
                Some("{\"ok\":true,\"revoked\":true}".to_owned())
            } else if down {
                None
            } else {
                let mut n = n.lock().unwrap();
                *n += 1;
                Some(format!(
                    "{{\"ok\":true,\"access_token\":\"A{n}\",\"refresh_token\":\"R{n}\",\"expires_in\":43200}}"
                ))
            };
            Box::pin(async move { body.map(|b| (200, b.into_bytes().into())) })
        },
    )
}

struct World {
    ctx: Ctx,
    base: String,
    log: Log,
    events: Hub,
    ops: OperatorHub,
}

async fn run(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {}", &sql[..sql.len().min(120)]));
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from {sql}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

impl World {
    async fn give(&self) -> Result<Handed, Denial> {
        give(&self.ctx).await
    }

    async fn req(&self, m: Method, path: &str, tok: &str, body: Value) -> (StatusCode, Value) {
        let bearer = format!("Bearer {tok}");
        let h = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let h = if body.is_empty() { &h[..1] } else { &h[..] };
        let (s, _, b) = common::send(&self.base, m, path, h, &body).await;
        (s, serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn patch(&self, tok: &str, body: Value) {
        let path = format!("/accounts/agents/{AGENT}");
        let (s, b) = self.req(Method::PATCH, &path, tok, body.clone()).await;
        assert_eq!(s, StatusCode::OK, "{body} → {b}");
    }
}

async fn give(ctx: &Ctx) -> Result<Handed, Denial> {
    let hash = hash_token("lt");
    let ask = Ask {
        agent_id: AGENT,
        operator_id: DEVICE,
        lease_id: LEASE,
        lease_token_hash: &hash,
        name: "slack",
    };
    hand::give(ctx, ask).await.unwrap()
}

/// 책임자·관리자·개인 자격 에이전트·배정 기기·책임자가 시킨 턴·slack 연결까지 다 갖춘 자리.
async fn world(down: bool) -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("harkroom-mcp-hand-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    let b = Arc::new(LoginBox::from_env(&pool).await.unwrap().expect("box"));
    std::fs::remove_dir_all(&dir).unwrap();
    revoke::activate();
    let (s_owner, s_admin, op) = (hash_token("so"), hash_token("sa"), hash_token("hkop_t"));
    let lease = hash_token("lt");
    run(&pool, &format!(
        "insert into account(id, handle, display_name, kind, login_id, role, is_admin) values \
           ('{OWNER}', 'o', 'O', 'human', 'o', 'admin', true), ('{ADMIN}', 'a', 'A', 'human', 'a', 'admin', true); \
         insert into account(id, handle, display_name, kind) values ('{AGENT}', 'b', 'B', 'agent'); \
         insert into agent_config(account_id, owner_account_id, invoke_scope, credential_scope) values ('{AGENT}', '{OWNER}', 'owner', 'personal'); \
         insert into session(token_hash, account_id, expires_at) values \
           ('{s_owner}', '{OWNER}', now() + interval '1 day'), ('{s_admin}', '{ADMIN}', now() + interval '1 day'); \
         insert into operator(id, owner_account_id, name, token_hash) values ('{DEVICE}', '{OWNER}', 'd', '{op}'); \
         insert into agent_assignment(agent_id, operator_id, assigned_by) values ('{AGENT}', '{DEVICE}', '{OWNER}'); \
         insert into channel(id, name, kind, visibility) values ('{CHANNEL}', 'c', 'standard', 'public'); \
         insert into message(id, channel_id, author_id, body, kind) values ('{CAUSE}', '{CHANNEL}', '{OWNER}', 'hi', 'user'); \
         insert into secret_turn_lease(id, token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, principal_account_id) \
           values ('{LEASE}', '{lease}', '{AGENT}', '{DEVICE}', '{CAUSE}', '{CHANNEL}', '{CAUSE}', now() + interval '1 hour', '{OWNER}'); \
         insert into mcp_server(name, credential_kind) values ('slack', 'personal'), ('wiki', 'community'); \
         insert into mcp_login_use(owner_account_id, provider) values ('{OWNER}', 'slack'); \
         insert into agent_mcp_server(agent_id, name, enabled_by) values ('{AGENT}', 'slack', '{OWNER}')"
    )).await;
    let log = Log::default();
    let ctx = Ctx {
        pool: pool.clone(),
        b,
        wire: provider(&log, down),
    };
    connect(&ctx).await;
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let (events, ops) = (Hub::new(), OperatorHub::new());
    let core = OperatorCore::new(
        pool.clone(),
        pool.clone(),
        trust.clone(),
        events.clone(),
        ops.clone(),
        OpTiming::default(),
    );
    let logins = McpLoginState {
        ctx: ctx.clone(),
        mode: Mode::On,
        trust: trust.clone(),
        slack_client_id: None,
        limiter: Default::default(),
    };
    let app = router(core, auth(), cors.clone())
        .merge(
            agent_create::routes(
                agent_create::AgentCreateState {
                    pool: pool.clone(),
                    write: Some(pool.clone()),
                    patch_write: Some(pool.clone()),
                    patch_rename: false,
                    patch_disable: true,
                    patch_codex_sandbox: false,
                    trust,
                },
                auth(),
                cors.clone(),
            )
            .router,
        )
        .merge(routes(Arc::new(logins), auth(), cors).router);
    let base = format!("http://{}", common::serve(app).await);
    Some(World {
        ctx,
        base,
        log,
        events,
        ops,
    })
}

async fn connect(ctx: &Ctx) {
    let t = |s: &str| Token::new(s.to_owned()).unwrap();
    let issued = Issued {
        access: t("A1"),
        access_life_sec: Some(43_200),
        refresh: Some(t("R1")),
        refresh_life_sec: None,
    };
    let mut c = ctx.pool.acquire().await.unwrap();
    store::connect(&mut c, &ctx.b, OWNER, "slack", ("cid", None), &issued)
        .await
        .unwrap();
}

/// 봉투를 열 수 없게 해 두면, 거절이 봉투를 열기 전에 나왔는지 알 수 있다(열었으면 거절이 아니라 오류다).
const SPOIL: &str = "update mcp_login_token set sealed = replace(sealed, 'm1.k1.', 'm1.k0.')";

#[tokio::test]
async fn every_condition_refuses_before_the_token_is_opened() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    let h = w.give().await.unwrap();
    assert_eq!((h.token.expose(), h.token_no), ("A1", 1));
    assert_eq!(h.url, "https://mcp.slack.com/mcp");
    assert_eq!(count(pool, "mcp_login_handed").await, 1);
    run(pool, "delete from mcp_login_handed").await;
    run(pool, SPOIL).await;

    use Denial::*;
    let lease = "update secret_turn_lease set";
    let cases: &[(&str, &str, Denial)] = &[
        (
            &format!("{lease} ended_at = now()"),
            &format!("{lease} ended_at = null"),
            LeaseInvalid,
        ),
        (
            &format!("{lease} expires_at = now() - interval '1 second'"),
            &format!("{lease} expires_at = now() + interval '1 hour'"),
            LeaseInvalid,
        ),
        (
            &format!("{lease} token_hash = 'x'"),
            &format!("{lease} token_hash = '{}'", hash_token("lt")),
            LeaseInvalid,
        ),
        // 시킨 사람: 빈 값, 남, 책임자로 적혔지만 글은 남이 쓴 것.
        (
            &format!("{lease} principal_account_id = null"),
            &format!("{lease} principal_account_id = '{OWNER}'"),
            NotOwnersWork,
        ),
        (
            &format!("{lease} principal_account_id = '{ADMIN}'"),
            &format!("{lease} principal_account_id = '{OWNER}'"),
            NotOwnersWork,
        ),
        (
            &format!("update message set author_id = '{ADMIN}'"),
            &format!("update message set author_id = '{OWNER}'"),
            NotOwnersWork,
        ),
        // 기기: 회수, 남의 기기, 배정도 허용도 없음.
        (
            "update operator set revoked_at = now()",
            "update operator set revoked_at = null",
            Device,
        ),
        (
            &format!("update operator set owner_account_id = '{ADMIN}'"),
            &format!("update operator set owner_account_id = '{OWNER}'"),
            Device,
        ),
        (
            "delete from agent_assignment; delete from agent_operator_allow",
            &format!(
                "insert into agent_assignment(agent_id, operator_id, assigned_by) values ('{AGENT}', '{DEVICE}', '{OWNER}')"
            ),
            Device,
        ),
        // 에이전트와 책임자.
        (
            &format!("update account set disabled_at = now() where id = '{OWNER}'"),
            "update account set disabled_at = null",
            Inactive,
        ),
        (
            &format!("update account set disabled_at = now() where id = '{AGENT}'"),
            "update account set disabled_at = null",
            Inactive,
        ),
        (
            "update agent_config set credential_scope = 'community'",
            "update agent_config set credential_scope = 'personal'",
            AgentScope,
        ),
        (
            "update agent_config set credential_scope = 'community', invoke_scope = 'community'",
            "update agent_config set credential_scope = 'personal', invoke_scope = 'owner'",
            AgentScope,
        ),
        // 도구: 켠 사람 없음, 남이 켬, 멈춤, 꺼짐.
        (
            "update agent_mcp_server set enabled_by = null",
            &format!("update agent_mcp_server set enabled_by = '{OWNER}'"),
            NotEnabled,
        ),
        (
            &format!("update agent_mcp_server set enabled_by = '{ADMIN}'"),
            &format!("update agent_mcp_server set enabled_by = '{OWNER}'"),
            NotEnabled,
        ),
        (
            "update agent_mcp_server set halted_at = now()",
            "update agent_mcp_server set halted_at = null",
            NotEnabled,
        ),
        (
            "delete from agent_mcp_server",
            &format!(
                "insert into agent_mcp_server(agent_id, name, enabled_by) values ('{AGENT}', 'slack', '{OWNER}')"
            ),
            NotEnabled,
        ),
        // 연결.
        (
            "update mcp_login set state = 'relogin'",
            "update mcp_login set state = 'ok'",
            Relogin,
        ),
        (
            "update mcp_login set state = 'ended', ended_at = now()",
            "update mcp_login set state = 'ok', ended_at = null",
            Relogin,
        ),
        (
            "delete from mcp_login_use",
            &format!(
                "insert into mcp_login_use(owner_account_id, provider) values ('{OWNER}', 'slack')"
            ),
            NotServerLogin,
        ),
    ];
    for (breaks, restores, want) in cases {
        run(pool, breaks).await;
        assert_eq!(w.give().await.unwrap_err(), *want, "{breaks}");
        run(pool, restores).await;
        assert_eq!(count(pool, "mcp_login_handed").await, 0, "{breaks}");
    }
    // 되돌린 자리에서는 여기까지 온다 — 위 거절들이 저마다의 조건 때문이었다.
    let hash = hash_token("lt");
    let ask = Ask {
        agent_id: AGENT,
        operator_id: DEVICE,
        lease_id: LEASE,
        lease_token_hash: &hash,
        name: "slack",
    };
    assert!(hand::give(&w.ctx, ask).await.is_err());
    assert_eq!(count(pool, "mcp_login_handed").await, 0);
    let other = Ask {
        operator_id: ADMIN,
        ..ask
    };
    assert_eq!(
        hand::give(&w.ctx, other).await.unwrap().unwrap_err(),
        LeaseInvalid
    );
    assert!(w.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_token_that_ends_before_the_turn_is_refreshed_first() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    run(pool, "update mcp_login_token set issued_at = now() - interval '11 hours', expires_at = now() + interval '1 hour'").await;
    let h = w.give().await.unwrap();
    assert_eq!((h.token.expose(), h.token_no), ("A2", 2));
    // 취소 목록에 오른 번호는 갱신해서 새것을 준다.
    run(pool, "insert into mcp_login_revoke(login_id, token_no, what, owner_account_id, provider, client_id, sealed, reason, expires_at) \
               select login_id, no, 'access', owner_account_id, provider, 'cid', sealed, 'device', expires_at from mcp_login_token where no = 2").await;
    assert_eq!(w.give().await.unwrap().token_no, 3);
    assert_eq!(w.log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn when_refreshing_fails_a_live_token_is_given_but_a_revoked_one_is_not() {
    let Some(w) = world(true).await else { return };
    let pool = &w.ctx.pool;
    run(pool, "update mcp_login_token set issued_at = now() - interval '11 hours', expires_at = now() + interval '1 hour'").await;
    assert_eq!(w.give().await.unwrap().token.expose(), "A1");
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(revoke::queue_device(&mut tx, DEVICE).await.unwrap(), 1);
    tx.commit().await.unwrap();
    assert_eq!(w.give().await.unwrap_err(), Denial::Unavailable);
    run(pool, "delete from mcp_login_revoke; update mcp_login_token set expires_at = now() - interval '1 second'").await;
    assert_eq!(w.give().await.unwrap_err(), Denial::Unavailable);
}

/// 거두는 트랜잭션이 열려 있는 동안 청하면 기다렸다가, 커밋되면 거절한다.
async fn waits_then_refuses(w: &World, sql: &str, want: Denial) {
    let mut tx = w.ctx.pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&mut *tx)
        .await
        .unwrap();
    let ctx = w.ctx.clone();
    let asked = tokio::spawn(async move { give(&ctx).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!asked.is_finished(), "{sql}");
    tx.commit().await.unwrap();
    assert_eq!(asked.await.unwrap().unwrap_err(), want, "{sql}");
    assert_eq!(count(&w.ctx.pool, "mcp_login_handed").await, 0, "{sql}");
}

#[tokio::test]
async fn giving_waits_for_a_device_revoke() {
    let Some(w) = world(false).await else { return };
    waits_then_refuses(&w, "update operator set revoked_at = now()", Denial::Device).await;
}

#[tokio::test]
async fn giving_waits_for_an_owner_change() {
    let Some(w) = world(false).await else { return };
    let sql = format!("update agent_config set owner_account_id = '{ADMIN}'");
    waits_then_refuses(&w, &sql, Denial::AgentScope).await;
}

#[tokio::test]
async fn giving_waits_for_a_disconnect() {
    let Some(w) = world(false).await else { return };
    let sql = "update mcp_login set state = 'ended', ended_at = now()";
    waits_then_refuses(&w, sql, Denial::Relogin).await;
}

/// 토큰 하나를 준 뒤 — 취소 목록이 `이유/상태` 로 이렇게 된다.
async fn queued(w: &World) -> Vec<String> {
    sqlx::query_scalar(
        "select reason || '/' || what || '/' || token_no from mcp_login_revoke order by 1",
    )
    .fetch_all(&w.ctx.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn revoking_the_device_queues_what_it_was_given_and_shows_it_to_its_owner_only() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let view = format!("/mcp-logins/devices/{DEVICE}");
    let (_, b) = w.req(Method::GET, &view, "so", Value::Null).await;
    assert_eq!(b["held"][0]["provider"], "slack", "{b}");
    assert_eq!(
        (b["held"][0]["endsLogin"].clone(), b["revokes"].clone()),
        (json!(false), json!([]))
    );

    let path = format!("/operators/{DEVICE}");
    let (s, _) = w.req(Method::DELETE, &path, "sa", Value::Null).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(queued(&w).await, ["device/access/1"]);
    let (_, b) = w.req(Method::GET, &view, "so", Value::Null).await;
    assert_eq!(b["held"], json!([]));
    let r = &b["revokes"][0];
    assert_eq!(
        (
            &r["provider"],
            &r["state"],
            &r["retrying"],
            &r["loginEnded"]
        ),
        (&json!("slack"), &json!("wait"), &json!(true), &json!(false)),
        "{b}"
    );
    // 내 목록에는 지운 기기의 이름과 도구까지, 관리자의 목록에는 아무것도 없다.
    let list = async |tok: &'static str| {
        w.req(Method::GET, "/mcp-logins", tok, Value::Null).await.1["removed"].clone()
    };
    let d = list("so").await;
    assert_eq!(
        (&d[0]["operatorId"], &d[0]["name"]),
        (&json!(DEVICE), &json!("d"))
    );
    let t = &d[0]["tools"][0];
    assert_eq!(
        (&t["provider"], &t["state"], &t["tries"]),
        (&json!("slack"), &json!("wait"), &json!(0)),
        "{d}"
    );
    assert_eq!(list("sa").await, json!([]));
    // 관리자의 답에는 도구 이름도 시각도 없다.
    let (_, b) = w.req(Method::GET, &view, "sa", Value::Null).await;
    assert_eq!(b, json!({ "unrevoked": true }));
    revoke::run_due(&w.ctx).await.unwrap();
    let (_, b) = w.req(Method::GET, &view, "sa", Value::Null).await;
    assert_eq!(b, json!({ "unrevoked": false }));
    let (_, b) = w.req(Method::GET, &view, "so", Value::Null).await;
    assert_eq!(b["revokes"][0]["state"], "done");
    // 다 끝난 것은 하루 동안만 보인다.
    assert_eq!(list("so").await[0]["tools"][0]["state"], "done");
    run(
        &w.ctx.pool,
        "update mcp_login_revoke set ended_at = now() - interval '25 hours'",
    )
    .await;
    assert_eq!(list("so").await, json!([]));
}

/// 같은 토큰을 받은 기기 둘 — 줄이 기기마다 따로라 둘 다 남은 취소가 보인다.
#[tokio::test]
async fn a_token_given_to_two_devices_shows_on_both_until_it_is_revoked() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let pool = &w.ctx.pool;
    run(pool, &format!(
        "insert into operator(id, owner_account_id, name, token_hash) values ('{ADMIN}', '{OWNER}', 'd2', 'x'); \
         insert into mcp_login_handed(login_id, token_no, operator_id, lease_id, agent_id, expires_at) \
           select login_id, token_no, '{ADMIN}', gen_random_uuid(), agent_id, expires_at from mcp_login_handed"
    )).await;
    for d in [DEVICE, ADMIN] {
        let path = format!("/operators/{d}");
        let (s, _) = w.req(Method::DELETE, &path, "so", Value::Null).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
    }
    assert_eq!(queued(&w).await, ["device/access/1", "device/access/1"]);
    for (state, left) in [("wait", true), ("done", false)] {
        for d in [DEVICE, ADMIN] {
            let view = format!("/mcp-logins/devices/{d}");
            let (_, b) = w.req(Method::GET, &view, "sa", Value::Null).await;
            assert_eq!(b, json!({ "unrevoked": left }), "{d}");
            let (_, b) = w.req(Method::GET, &view, "so", Value::Null).await;
            assert_eq!(b["revokes"][0]["state"], state, "{d} {b}");
        }
        revoke::run_due(&w.ctx).await.unwrap();
    }
}

#[tokio::test]
async fn a_device_removed_after_the_login_was_ended_still_shows_the_pending_revoke() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let (s, _) = w
        .req(Method::DELETE, "/mcp-logins/slack", "so", Value::Null)
        .await;
    assert!(s.is_success());
    let path = format!("/operators/{DEVICE}");
    w.req(Method::DELETE, &path, "so", Value::Null).await;
    let view = format!("/mcp-logins/devices/{DEVICE}");
    let (_, b) = w.req(Method::GET, &view, "sa", Value::Null).await;
    assert_eq!(b, json!({ "unrevoked": true }));
    let (_, b) = w.req(Method::GET, &view, "so", Value::Null).await;
    assert_eq!(b["revokes"][0]["loginEnded"], true, "{b}");
}

/// 꺼진 서버가 거둔 기기와 지운 계정 — 켜진 서버의 첫 바퀴가 메운다.
#[tokio::test]
async fn what_was_revoked_while_off_is_queued_when_it_is_on_again() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let pool = &w.ctx.pool;
    assert_eq!(revoke::catch_up(pool).await.unwrap(), 0);
    run(pool, "update operator set revoked_at = now()").await;
    assert_eq!(revoke::catch_up(pool).await.unwrap(), 1);
    assert_eq!(queued(&w).await, ["device/access/1"]);
    assert_eq!(revoke::catch_up(pool).await.unwrap(), 0);
    run(
        pool,
        &format!("update account set deleted_at = now() where id = '{OWNER}'"),
    )
    .await;
    assert_eq!(revoke::catch_up(pool).await.unwrap(), 1);
    assert_eq!(count(pool, "mcp_login where ended_at is null").await, 0);
    assert_eq!(
        queued(&w).await,
        ["account/access/1", "account/refresh/1", "device/access/1"]
    );
    assert_eq!(revoke::catch_up(pool).await.unwrap(), 0);
}

/// 스위치가 꺼졌을 때도, 켰는데 키를 못 읽을 때도 켠 사람이 비워진다.
#[tokio::test]
async fn starting_without_it_makes_owners_turn_tools_on_again() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    for switch in ["off", "on"] {
        run(
            pool,
            &format!("update agent_mcp_server set enabled_by = '{OWNER}'"),
        )
        .await;
        w.give().await.unwrap();
        // SAFETY: 시험마다 프로세스가 따로이고, 이 이름은 `load` 만 읽는다.
        unsafe { std::env::set_var("HARKROOM_MCP_LOGIN", switch) };
        let st = harkroom_server::core::mcp_login_routes::load(Some(pool), &trust).await;
        assert!(st.is_none(), "{switch}");
        for _ in 0..100 {
            if count(pool, "agent_mcp_server where enabled_by is not null").await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled, "{switch}");
    }
}

#[tokio::test]
async fn registering_again_in_place_of_a_device_queues_its_tokens() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let (s, b) = w
        .req(Method::POST, "/operators/register-codes", "so", json!({}))
        .await;
    assert!(s.is_success(), "{b}");
    let body = json!({ "code": b["code"], "name": "new", "replaces": DEVICE });
    let (s, b) = w.req(Method::POST, "/operators/claim", "none", body).await;
    assert!(s.is_success(), "{s} {b}");
    assert_eq!(b["replaced"]["operatorId"], DEVICE);
    assert_eq!(queued(&w).await, ["device/access/1"]);
}

#[tokio::test]
async fn deleting_the_account_queues_everything_and_forgets_the_choice() {
    let Some(w) = world(false).await else { return };
    w.give().await.unwrap();
    let pool = &w.ctx.pool;
    run(
        pool,
        &format!("update agent_config set owner_account_id = '{ADMIN}'"),
    )
    .await;
    account_delete::delete_human_account(pool, OWNER)
        .await
        .unwrap();
    assert_eq!(queued(&w).await, ["account/access/1", "account/refresh/1"]);
    assert_eq!(count(pool, "mcp_login_use").await, 0);
    // 이 줄들에는 기기가 없다 — 토큰을 받은 기기를 보는 관리자에게는 남은 취소가 보여야 한다.
    let view = format!("/mcp-logins/devices/{DEVICE}");
    let (_, b) = w.req(Method::GET, &view, "sa", Value::Null).await;
    assert_eq!(b, json!({ "unrevoked": true }));
    assert_eq!(count(pool, "mcp_login where ended_at is null").await, 0);
}

#[tokio::test]
async fn only_the_owner_turning_a_tool_on_counts_and_others_changing_the_definition_halt_it() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    run(pool, "update agent_mcp_server set enabled_by = null").await;
    // 화면은 못 쓰는 에이전트를 책임자에게만 알린다 — 토큰을 주는 판정과 같아야 한다.
    let told = |tok: &'static str| {
        let w = &w;
        async move { w.req(Method::GET, "/mcp-logins", tok, Value::Null).await.1["reenable"].clone() }
    };
    let must = json!([{ "provider": "slack", "agentId": AGENT }]);
    // 있던 목록을 다시 저장하는 것만으로는 켜지지 않는다.
    w.patch("so", json!({ "mcpServers": ["slack"] })).await;
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    assert_eq!(
        (told("so").await, told("sa").await),
        (must.clone(), json!([]))
    );
    let toggle = |tok: &'static str| {
        let w = &w;
        async move {
            w.patch(tok, json!({ "mcpServers": [] })).await;
            w.patch(tok, json!({ "mcpServers": ["slack"] })).await;
        }
    };
    toggle("sa").await;
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    toggle("so").await;
    w.give().await.unwrap();
    assert_eq!(told("so").await, json!([]));
    // 책임자가 고친 정의는 멈추지 않는다. 남이 같은 값을 저장해도 멈추지 않는다.
    w.patch("so", json!({ "instructions": "mine" })).await;
    w.patch("sa", json!({ "instructions": "mine", "model": "m" }))
        .await;
    w.give().await.unwrap();
    for body in [
        json!({ "instructions": "theirs" }),
        json!({ "workingDir": "/tmp/x" }),
        json!({ "mcpServers": ["slack", "wiki"] }),
    ] {
        w.patch("sa", body.clone()).await;
        assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled, "{body}");
        assert_eq!(told("so").await, must, "{body}");
        // 책임자가 글을 고친다고 풀리지 않는다 — 다시 켜야 한다.
        w.patch("so", json!({ "instructions": "again" })).await;
        assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled, "{body}");
        toggle("so").await;
        w.give().await.unwrap();
    }
}

#[tokio::test]
async fn changing_the_owner_ends_the_turn_and_coming_back_does_not_turn_the_tool_on() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    w.patch("so", json!({ "ownerAccountId": OWNER })).await;
    assert_eq!(
        count(pool, "secret_turn_lease where ended_at is null").await,
        1
    );
    w.give().await.unwrap();
    w.patch("so", json!({ "ownerAccountId": ADMIN })).await;
    assert_eq!(
        count(pool, "secret_turn_lease where ended_at is null").await,
        0
    );
    assert_eq!(w.give().await.unwrap_err(), Denial::LeaseInvalid);
    w.patch("sa", json!({ "ownerAccountId": OWNER })).await;
    run(pool, "update secret_turn_lease set ended_at = null").await;
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    // 취소하지 않는다 — 토큰은 옛 책임자의 기기에만 있다.
    assert!(queued(&w).await.is_empty());
}

#[tokio::test]
async fn the_route_takes_only_an_agent_through_its_device() {
    let Some(w) = world(false).await else { return };
    let path = "/agent/mcp-tokens";
    let body = json!({ "leaseId": LEASE, "token": "lt", "name": "slack" });
    let (s, b) = w.req(Method::POST, path, "so", body.clone()).await;
    assert_eq!(
        (s, &b["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("forbidden"))
    );
    let send = |path: &'static str, body: Value| {
        let base = w.base.clone();
        async move {
            let h = [
                ("authorization", "Bearer hkop_t"),
                ("x-harkroom-agent", AGENT),
                ("content-type", "application/json"),
            ];
            common::send(&base, Method::POST, path, &h, &body.to_string()).await
        }
    };
    let (s, head, b) = send(path, body).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(head["cache-control"], "no-store");
    let b: Value = serde_json::from_str(&b).unwrap();
    assert_eq!((&b["token"], &b["tokenNo"]), (&json!("A1"), &json!(1)));
    let wiki = json!({ "leaseId": LEASE, "token": "lt", "name": "wiki" });
    let (s, _, t) = send(path, wiki).await;
    assert!(
        s == StatusCode::NOT_FOUND && t.contains("not_server_login"),
        "{t}"
    );
    // 거절 보고는 언제나 204 이고, 막 받은 토큰이면 갱신하지 않는다.
    let report = json!({ "loginId": b["loginId"], "tokenNo": 1 });
    let (s, _, _) = send("/agent/mcp-tokens/rejected", report.clone()).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(w.log.lock().unwrap().is_empty());
    run(
        &w.ctx.pool,
        "update mcp_login set refreshed_at = now() - interval '1 hour'",
    )
    .await;
    send("/agent/mcp-tokens/rejected", report).await;
    assert_eq!(w.log.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn choosing_the_server_login_and_draining_ends_everything() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    let path = "/mcp-logins/slack/use";
    for (on, changed, left) in [
        (true, false, 1),
        (false, true, 0),
        (false, false, 0),
        (true, true, 1),
    ] {
        let r = w.req(Method::PUT, path, "so", json!({ "on": on })).await;
        assert_eq!(r, (StatusCode::OK, json!({ "changed": changed })));
        assert_eq!(count(pool, "mcp_login_use").await, left);
    }
    // 연결보다 먼저 켤 수 있다. 연결이 없는 동안은 기기 로그인으로 돌아가지 않고 거절된다.
    let mut tx = pool.begin().await.unwrap();
    revoke::end_login(&mut tx, OWNER, "slack", "disconnect")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(w.give().await.unwrap_err(), Denial::Relogin);
    assert_eq!(hand::drain(&w.ctx).await.unwrap(), 2);
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    revoke::run_due(&w.ctx).await.unwrap();
    assert_eq!(hand::drain(&w.ctx).await.unwrap(), 0);
}

/// 기기는 자기 주인이 옮긴 도구만 듣고, 지웠다고 알리면 다시 묻지 않는다. 새로 켜면 처음부터 다시 묻는다.
#[tokio::test]
async fn a_device_is_asked_until_it_says_the_old_login_is_gone() {
    let Some(w) = world(false).await else { return };
    let (ask, done) = ("/operator/mcp-logins", "/operator/mcp-logins/cleared");
    let asked = || async { w.req(Method::GET, ask, "hkop_t", Value::Null).await };
    let list = || async { w.req(Method::GET, "/mcp-logins", "so", Value::Null).await.1 };
    let (s, _) = w.req(Method::GET, ask, "so", Value::Null).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(
        asked().await.1,
        json!({ "moved": ["slack"], "ask": ["slack"] })
    );
    for (body, accepted) in [
        (
            json!({ "provider": "slack", "accepted": true }),
            json!(true),
        ),
        (
            json!({ "provider": "slack", "accepted": null }),
            json!(true),
        ),
    ] {
        let (s, _) = w.req(Method::POST, done, "hkop_t", body).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let c = list().await["cleared"].clone();
        assert_eq!(c.as_array().unwrap().len(), 1, "{c}");
        assert_eq!(
            (&c[0]["operatorId"], &c[0]["accepted"]),
            (&json!(DEVICE), &accepted)
        );
    }
    let (s, _) = w
        .req(Method::POST, done, "hkop_t", json!({ "provider": "wiki" }))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(asked().await.1, json!({ "moved": ["slack"], "ask": [] }));
    let path = "/mcp-logins/slack/use";
    w.req(Method::PUT, path, "so", json!({ "on": true })).await;
    assert_eq!(asked().await.1["ask"], json!([]));
    w.req(Method::PUT, path, "so", json!({ "on": false })).await;
    assert_eq!(asked().await.1, json!({ "moved": [], "ask": [] }));
    w.req(Method::PUT, path, "so", json!({ "on": true })).await;
    assert_eq!(asked().await.1["ask"], json!(["slack"]));
    // 기기가 물은 뒤 지우는 사이에 끄면 — 뒤늦은 알림도 적고, 다시 켜면 비운다.
    assert_eq!(list().await["cleared"], json!([]));
    w.req(Method::PUT, path, "so", json!({ "on": false })).await;
    let late = json!({ "provider": "slack", "accepted": true });
    assert_eq!(
        w.req(Method::POST, done, "hkop_t", late).await.0,
        StatusCode::NO_CONTENT
    );
    let v = list().await;
    assert_eq!(v["uses"], json!([]));
    assert_eq!(v["cleared"][0]["operatorId"], json!(DEVICE));
    w.req(Method::PUT, path, "so", json!({ "on": true })).await;
    assert_eq!(list().await["cleared"], json!([]));
    assert_eq!(asked().await.1["ask"], json!(["slack"]));
}

/// 켤 때 보는 권한 목록만 가진 역할로 — 목록이 모자라면 서버는 켜졌다고 하고 토큰은 못 준다.
#[tokio::test]
async fn the_listed_privileges_are_enough() {
    let Some(mut w) = world(false).await else {
        return;
    };
    let admin = w.ctx.pool.clone();
    let role = format!("mh_{}", std::process::id());
    let mut sql = format!(
        "create role {role} login password '{role}' nosuperuser nobypassrls connection limit 8;"
    );
    for (target, p) in harkroom_server::core::mcp_login_routes::privileges() {
        sql += &match target.split_once('.') {
            Some((t, c)) => format!("grant {p} ({c}) on {t} to {role};"),
            None => format!("grant {p} on {target} to {role};"),
        };
    }
    run(&admin, &sql).await;
    let options = std::env::var("HARKROOM_TEST_DATABASE_URL")
        .unwrap()
        .parse::<sqlx::postgres::PgConnectOptions>()
        .unwrap()
        .username(&role)
        .password(&role);
    w.ctx.pool = PgPool::connect_with(options).await.unwrap();
    let pool = &w.ctx.pool;
    run(&admin, "update mcp_login_token set issued_at = now() - interval '11 hours', expires_at = now() + interval '1 hour'").await;
    assert_eq!(w.give().await.unwrap().token_no, 2);
    // 시킨 사람이 비어 있는 임대는 자동화 표까지 읽는다.
    run(
        &admin,
        "update secret_turn_lease set principal_account_id = null",
    )
    .await;
    assert_eq!(w.give().await.unwrap_err(), Denial::NotOwnersWork);
    let mut tx = pool.begin().await.unwrap();
    hand::halt(&mut tx, AGENT, ADMIN, true).await.unwrap();
    hand::note_enabled(&mut tx, AGENT, &["slack".to_owned()], OWNER, true)
        .await
        .unwrap();
    hand::owner_changed(&mut tx, AGENT).await.unwrap();
    hand::set_use(&mut tx, OWNER, "slack", true).await.unwrap();
    hand::device_view(&mut tx, DEVICE, true).await.unwrap();
    hand::device_cleared(pool, DEVICE, "slack", None)
        .await
        .unwrap();
    hand::moved_for(pool, DEVICE).await.unwrap();
    assert_eq!(revoke::queue_device(&mut tx, DEVICE).await.unwrap(), 1);
    tx.commit().await.unwrap();
    hand::drain(&w.ctx).await.unwrap();
    revoke::catch_up(pool).await.unwrap();
    revoke::run_due(&w.ctx).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    revoke::end_account(&mut tx, OWNER).await.unwrap();
    tx.commit().await.unwrap();
    // 역할은 시험 DB 와 함께 지워지지 않는다.
    pool.close().await;
    run(&admin, &format!("drop owned by {role}; drop role {role}")).await;
}

/// `DEVICE` 와 다른 기기에서 도는 세션 하나씩. 멈춤 신호가 간 세션 이름이 쌓인다.
fn running() -> (RelayHub, Vec<RunnerReg>, Log) {
    let relay = RelayHub::new(None);
    set_process_relay(relay.clone());
    let stopped = Log::default();
    let regs = [DEVICE, ADMIN]
        .iter()
        .map(|op| announce(&relay, &stopped, op, op))
        .collect();
    (relay, regs, stopped)
}

fn announce(relay: &RelayHub, stopped: &Log, op: &str, sid: &str) -> RunnerReg {
    let (log, name) = (stopped.clone(), sid.to_owned());
    let reg = relay.add_runner_as(
        AGENT,
        &format!("{op}/r-{sid}"),
        Arc::new(move |f: &Value| {
            if f["type"] == "session.cancel" {
                log.lock().unwrap().push(name.clone());
            }
            true
        }),
    );
    let frame = json!({ "type": "announce", "caps": ["cancel"], "sessions": [{
        "sessionId": sid, "agentAccountId": AGENT, "channelId": CHANNEL, "threadRootId": CAUSE,
        "harness": "claude", "startedAt": "2026-12-25T00:00:00Z", "acceptsInput": true }] });
    relay.on_runner_frame_of(&reg, frame.as_object().unwrap());
    reg
}

#[tokio::test]
async fn revoking_a_device_stops_only_the_turns_running_on_it() {
    let Some(w) = world(false).await else { return };
    let (_relay, _regs, stopped) = running();
    let path = format!("/operators/{DEVICE}");
    let (s, _) = w.req(Method::DELETE, &path, "so", Value::Null).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(*stopped.lock().unwrap(), [DEVICE]);
}

#[tokio::test]
async fn replacing_a_device_stops_the_turns_running_on_it() {
    let Some(w) = world(false).await else { return };
    let (_relay, _regs, stopped) = running();
    let (_, b) = w
        .req(Method::POST, "/operators/register-codes", "so", json!({}))
        .await;
    let body = json!({ "code": b["code"], "name": "new", "replaces": DEVICE });
    let (s, b) = w.req(Method::POST, "/operators/claim", "none", body).await;
    assert!(s.is_success(), "{s} {b}");
    assert_eq!(*stopped.lock().unwrap(), [DEVICE]);
}

/// 다른 서버 프로세스가 거둔 기기가 여기에 붙어 있다 — 연결을 끊기 전에 그 기기의 턴만 멈춘다.
#[tokio::test]
async fn a_device_revoked_by_another_server_stops_its_turns_before_it_is_cut() {
    let Some(w) = world(false).await else { return };
    let (_relay, _regs, stopped) = running();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _link = w.ops.add_operator(DEVICE, tx);
    let changed = json!({ "type": "operator.changed", "operatorId": DEVICE, "audience": "all" });
    let cut = async |rx: &mut tokio::sync::mpsc::UnboundedReceiver<OpOut>| {
        tokio::time::timeout(Duration::from_millis(500), async {
            while let Some(o) = rx.recv().await {
                if matches!(o, OpOut::Close(4401, _)) {
                    return;
                }
            }
        })
        .await
        .is_ok()
    };
    // 이름만 바뀐 기기는 그대로 둔다.
    w.events.emit(changed.clone());
    assert!(!cut(&mut rx).await);
    assert!(stopped.lock().unwrap().is_empty());
    run(&w.ctx.pool, "update operator set revoked_at = now()").await;
    w.events.emit(changed);
    assert!(cut(&mut rx).await);
    assert_eq!(*stopped.lock().unwrap(), [DEVICE]);
}

/// 칸을 못 읽는 동안에도 멈추지 않고, 읽히면 켠 사람을 비운다.
#[tokio::test]
async fn forgetting_goes_on_after_it_was_denied() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    run(
        pool,
        "alter table agent_mcp_server rename column enabled_by to hidden",
    )
    .await;
    let every = Duration::from_millis(50);
    let task = hand::spawn_forget_every(pool.clone(), every, every);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!task.is_finished());
    run(
        pool,
        "alter table agent_mcp_server rename column hidden to enabled_by",
    )
    .await;
    for _ in 0..100 {
        if count(pool, "agent_mcp_server where enabled_by is not null").await == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    task.abort();
}

/// 새 하네스는 정의가 바뀐 것과 같다 — 책임자가 로그인해서 더하면 남고, API 토큰으로 더하면 멈춘다.
#[tokio::test]
async fn a_new_harness_halts_the_tools_unless_the_owner_signed_in() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    let owner = Account {
        id: OWNER.into(),
        handle: "o".into(),
        display_name: "O".into(),
        kind: "human".into(),
        is_admin: true,
        role: "admin".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let add = async |via: Via, name: &str, harness: &str| -> Option<String> {
        let line: String = sqlx::query_scalar(
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
             values ($1, 'pool', array[$2], $3::uuid, $2, $1) returning id::text",
        )
        .bind(name)
        .bind(harness)
        .bind(DEVICE)
        .fetch_one(pool)
        .await
        .unwrap();
        let auth = Auth {
            account: Some(owner.clone()),
            operator: None,
            credential_hash: None,
            via: Some(via),
        };
        allow_add_harness(pool, &owner, &auth, AGENT, &line)
            .await
            .unwrap()
            .new_harness
    };
    assert_eq!(
        add(Via::Session, "p1", "codex").await.as_deref(),
        Some("codex")
    );
    w.give().await.unwrap();
    // 있던 하네스의 줄이 하나 느는 것은 정의를 바꾸지 않는다.
    assert_eq!(add(Via::Pat, "p2", "codex").await, None);
    w.give().await.unwrap();
    // 새 하네스인지 답을 못 들으면 든 것으로 본다 — 책임자가 로그인해서 더한 것은 그래도 남는다.
    let ask = "function agent_exec_line_new_harness(uuid, uuid)";
    run(pool, &format!("alter {ask} rename to hidden_new_harness")).await;
    assert_eq!(add(Via::Session, "p3", "codex").await, None);
    w.give().await.unwrap();
    assert_eq!(add(Via::Pat, "p4", "codex").await, None);
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
    run(
        pool,
        "alter function hidden_new_harness(uuid, uuid) rename to agent_exec_line_new_harness",
    )
    .await;
    run(pool, "update agent_mcp_server set halted_at = null").await;
    w.give().await.unwrap();
    assert!(add(Via::Pat, "p5", "opencode").await.is_some());
    assert_eq!(w.give().await.unwrap_err(), Denial::NotEnabled);
}

/// 커밋이 도는 사이 요청이 끊겨도 멈춤까지 간다.
#[tokio::test]
async fn a_dropped_revoke_request_still_stops_the_turns() {
    let Some(w) = world(false).await else { return };
    let (_relay, _regs, stopped) = running();
    let pool = &w.ctx.pool;
    for sql in [
        "create function slow() returns trigger language plpgsql as $$ begin perform pg_sleep(1.5); return null; end $$",
        "create constraint trigger slow after update on operator deferrable initially deferred for each row execute function slow()",
    ] {
        run(pool, sql).await;
    }
    let path = format!("/operators/{DEVICE}");
    let cut = tokio::time::timeout(
        Duration::from_millis(700),
        w.req(Method::DELETE, &path, "so", Value::Null),
    )
    .await;
    assert!(cut.is_err(), "the commit was not slow");
    for _ in 0..100 {
        if !stopped.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(*stopped.lock().unwrap(), [DEVICE]);
    assert_eq!(
        count(pool, "operator where revoked_at is not null").await,
        1
    );
}

/// 도는 기기를 「쓰는 차례」의 줄에서 정하면 배정·허용이 아니라 그 셈이 토큰을 주는 기기를 정한다.
#[tokio::test]
async fn turned_on_the_lines_decide_the_device() {
    let Some(w) = world(false).await else { return };
    let pool = &w.ctx.pool;
    run(
        pool,
        &format!(
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
               values ('mh', 'pool', '{{claude-code}}', '{DEVICE}', 'claude-code', 'mh'); \
             insert into credential_presence(credential_id, operator_id, usable, capacity) \
               select id, '{DEVICE}', 1, 1 from exec_credential where name = 'mh'; \
             insert into agent_exec_credential_set(agent_id, set_by) values ('{AGENT}', '{OWNER}') on conflict do nothing"
        ),
    )
    .await;
    let line = format!(
        "insert into agent_exec_credential(agent_id, credential_id, added_by) \
           select '{AGENT}', id, '{OWNER}' from exec_credential where name = 'mh'"
    );
    // 꺼짐 — 배정 기기면 줄이 없어도 준다.
    assert!(w.give().await.is_ok());
    harkroom_server::core::run_device::enable(pool.clone());
    assert_eq!(w.give().await.unwrap_err(), Denial::Device);
    run(pool, &line).await;
    run(
        pool,
        "delete from agent_assignment; delete from agent_operator_allow",
    )
    .await;
    assert!(w.give().await.is_ok());
    // 줄에 맞아도 회수된 기기와 남의 기기는 닫힌다.
    for (off, on) in [
        (
            "update operator set revoked_at = now()".to_owned(),
            "update operator set revoked_at = null".to_owned(),
        ),
        (
            format!("update operator set owner_account_id = '{ADMIN}'"),
            format!("update operator set owner_account_id = '{OWNER}'"),
        ),
    ] {
        run(pool, &off).await;
        assert_eq!(w.give().await.unwrap_err(), Denial::Device);
        run(pool, &on).await;
    }
    run(pool, "update credential_presence set usable = 0").await;
    assert_eq!(w.give().await.unwrap_err(), Denial::Device);
}

#[tokio::test]
async fn changing_the_owner_stops_the_old_turns_and_not_one_started_after() {
    let Some(w) = world(false).await else { return };
    let (relay, _regs, stopped) = running();
    // 같은 책임자로 저장하면 아무것도 멈추지 않는다.
    w.patch("so", json!({ "ownerAccountId": OWNER })).await;
    assert!(stopped.lock().unwrap().is_empty());
    let mut tx = w.ctx.pool.begin().await.unwrap();
    let old = hand::owner_changed(&mut tx, AGENT).await.unwrap();
    // 커밋과 멈춤 사이에 시작한 새 책임자의 턴.
    let _new = announce(&relay, &stopped, DEVICE, "new");
    tx.commit().await.unwrap();
    hand::stop(&old, "o");
    let mut got = stopped.lock().unwrap().clone();
    got.sort();
    assert_eq!(got, [ADMIN, DEVICE]);
    stopped.lock().unwrap().clear();
    // 길로 바꿔도 멈춘다.
    w.patch("so", json!({ "ownerAccountId": ADMIN })).await;
    assert!(stopped.lock().unwrap().contains(&"new".to_owned()));
}
