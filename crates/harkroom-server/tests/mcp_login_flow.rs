//! 서버가 맡는 MCP 로그인의 시작·끝·갱신·취소(304)를 실제 스키마와 **가짜 공급자**로 본다. 진짜 공급자에는 보내지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::mcp_login_flow::{self as flow, FlowError, Person};
use harkroom_server::core::mcp_login_refresh::{self as refresh, Ctx, Refreshed};
use harkroom_server::core::mcp_login_revoke as revoke;
use harkroom_server::core::mcp_login_store::{
    self as store, HandedTo, Issued, Login, LoginBox, Token,
};
use harkroom_server::core::mcp_login_wire::{Call, Reply, Wire};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

const DEVICE: &str = "00000000-0000-4000-8000-0000000000d1";
const OTHER_DEVICE: &str = "00000000-0000-4000-8000-0000000000d2";
const LEASE: &str = "00000000-0000-4000-8000-0000000000e1";
const OWNER: &str = "00000000-0000-4000-8000-0000000000a1";
const AGENT: &str = "00000000-0000-4000-8000-0000000000b1";

type Answer = Pin<Box<dyn Future<Output = Reply> + Send>>;

/// 보낸 순서대로 `경로 값` 한 줄씩.
type Log = Arc<Mutex<Vec<String>>>;

fn tok(s: &str) -> Token {
    Token::new(s.to_owned()).unwrap()
}

fn reply(status: u16, body: &str) -> Reply {
    Some((status, body.as_bytes().to_vec().into()))
}

/// 갱신·로그인에는 번호가 오르는 토큰을, 취소에는 `revoke` 답을 주는 공급자.
fn provider(log: &Log, token: &'static str, revoke: &'static str) -> Wire {
    let (log, n) = (log.clone(), Arc::new(Mutex::new(1)));
    Arc::new(move |c: Call| -> Answer {
        let what = c
            .bearer
            .as_ref()
            .map(|t| t.expose().to_owned())
            .unwrap_or(c.body.to_string());
        log.lock().unwrap().push(format!("{} {what}", c.url.path()));
        let r = if c.url.path().contains("revoke") {
            reply(200, revoke)
        } else if token.is_empty() {
            let mut n = n.lock().unwrap();
            *n += 1;
            reply(
                200,
                &format!(
                    "{{\"ok\":true,\"access_token\":\"A{n}\",\"refresh_token\":\"R{n}\",\"expires_in\":43200}}"
                ),
            )
        } else if token == "down" {
            None
        } else {
            reply(200, token)
        };
        Box::pin(async move { r })
    })
}

const REVOKED: &str = "{\"ok\":true,\"revoked\":true}";

async fn setup(wire: Wire) -> Option<Ctx> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("harkroom-mcp-flow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    let b = Arc::new(LoginBox::from_env(&pool).await.unwrap().expect("box"));
    std::fs::remove_dir_all(&dir).unwrap();
    run(&pool, &format!(
        "insert into account(id, handle, display_name, kind, login_id) values ('{OWNER}', 'o', 'O', 'human', 'o'); \
         insert into session(token_hash, account_id, expires_at) values ('s1', '{OWNER}', now() + interval '1 day'), \
                                                                      ('s2', '{OWNER}', now() + interval '1 day')"
    )).await;
    Some(Ctx { pool, b, wire })
}

async fn run(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .unwrap();
}

/// 목록 요약 — `이유/무엇/상태` 를 정렬해서.
async fn queue(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "select reason || '/' || what || '/' || state from mcp_login_revoke order by 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn connected(ctx: &Ctx) -> Login {
    let issued = Issued {
        access: tok("A1"),
        access_life_sec: Some(43_200),
        refresh: Some(tok("R1")),
        refresh_life_sec: None,
    };
    let mut c = ctx.pool.acquire().await.unwrap();
    store::connect(&mut c, &ctx.b, OWNER, "slack", ("cid", None), &issued)
        .await
        .unwrap()
}

async fn hand(ctx: &Ctx, l: &Login, no: i64, device: &str) {
    let to = HandedTo {
        operator_id: device,
        lease_id: LEASE,
        agent_id: AGENT,
    };
    let mut c = ctx.pool.acquire().await.unwrap();
    assert!(store::note_handed(&mut c, &l.id, no, to).await.unwrap());
}

async fn revoke_device(ctx: &Ctx, device: &str) -> u64 {
    let mut c = ctx.pool.acquire().await.unwrap();
    revoke::queue_device(&mut c, device).await.unwrap()
}

fn who(session: &str) -> Person {
    Person {
        account_id: OWNER.into(),
        session_hash: session.into(),
    }
}

#[tokio::test]
async fn login_is_bound_to_the_session_and_used_once() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let s = flow::start(&ctx, &who("s1"), "slack", 3118, Some("cid"))
        .await
        .unwrap();
    let q: std::collections::HashMap<_, _> = url::Url::parse(&s.auth_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert!(
        s.auth_url
            .starts_with("https://slack.com/oauth/v2_user/authorize?")
    );
    assert_eq!(q["redirect_uri"], "http://localhost:3118/callback");
    assert_eq!(q["state"], s.state.expose());
    assert!(log.lock().unwrap().is_empty());

    let done = |w: Person, st: Token| {
        let ctx = ctx.clone();
        async move { flow::finish(&ctx, &w, "slack", st, tok("CODE")).await }
    };
    // 다른 세션·모르는 state 로는 요청도 나가지 않고, 시작한 로그인도 쓰이지 않는다.
    assert!(matches!(
        done(who("s2"), s.state.clone()).await,
        Err(FlowError::BadState)
    ));
    assert!(matches!(
        done(who("s1"), tok("nope")).await,
        Err(FlowError::BadState)
    ));
    assert!(log.lock().unwrap().is_empty());
    let (a, b) = tokio::join!(
        done(who("s1"), s.state.clone()),
        done(who("s1"), s.state.clone())
    );
    assert_eq!([&a, &b].iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(log.lock().unwrap().len(), 1);
    let sent = log.lock().unwrap()[0].clone();
    assert!(
        sent.starts_with("/api/oauth.v2.user.access ")
            && sent.contains("code=CODE")
            && sent.contains("code_verifier=")
    );

    // 다시 로그인하면 앞 연결의 토큰이 취소 목록으로 간다.
    let s = flow::start(&ctx, &who("s1"), "slack", 3118, Some("cid"))
        .await
        .unwrap();
    done(who("s1"), s.state).await.unwrap();
    assert_eq!(
        queue(&ctx.pool).await,
        ["disconnect/access/wait", "disconnect/refresh/wait"]
    );

    assert!(matches!(
        flow::start(&ctx, &who("s1"), "slack", 80, Some("cid")).await,
        Err(FlowError::BadPort)
    ));
    assert!(matches!(
        flow::start(&ctx, &who("s1"), "slack", 3118, None).await,
        Err(FlowError::NoClient)
    ));
    assert!(matches!(
        flow::start(&ctx, &who("s1"), "rcms", 3118, None).await,
        Err(FlowError::UnknownProvider)
    ));
}

#[tokio::test]
async fn logging_out_during_the_exchange_keeps_no_login_and_revokes_the_token() {
    let slot: Arc<Mutex<Option<PgPool>>> = Arc::default();
    let s2 = slot.clone();
    let wire: Wire = Arc::new(move |_c: Call| -> Answer {
        let pool = s2.lock().unwrap().clone().unwrap();
        Box::pin(async move {
            run(&pool, "delete from session where token_hash = 's1'").await;
            reply(
                200,
                "{\"access_token\":\"A2\",\"refresh_token\":\"R2\",\"expires_in\":60}",
            )
        })
    });
    let Some(ctx) = setup(wire).await else { return };
    *slot.lock().unwrap() = Some(ctx.pool.clone());
    let s = flow::start(&ctx, &who("s1"), "slack", 3118, Some("cid"))
        .await
        .unwrap();
    let r = flow::finish(&ctx, &who("s1"), "slack", s.state, tok("CODE")).await;
    assert!(matches!(r, Err(FlowError::BadState)));
    let mut c = ctx.pool.acquire().await.unwrap();
    assert!(
        store::live(&mut c, OWNER, "slack", false)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        queue(&ctx.pool).await,
        ["late/access/wait", "late/refresh/wait"]
    );
}

#[tokio::test]
async fn many_refreshes_of_one_number_send_one_request() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    let r = tokio::join!(
        refresh::refresh(&ctx, &l.id, 1),
        refresh::refresh(&ctx, &l.id, 1),
        refresh::refresh(&ctx, &l.id, 1)
    );
    let all = [r.0.unwrap(), r.1.unwrap(), r.2.unwrap()];
    assert_eq!(
        all.iter().filter(|r| **r == Refreshed::New(2)).count(),
        1,
        "{all:?}"
    );
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Already(2)
    );
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn unsure_keeps_the_login_and_a_refusal_asks_to_log_in_again() {
    let log = Log::default();
    let Some(mut ctx) = setup(provider(&log, "down", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Unsure
    );
    // 쉬는 동안에는 보내지 않는다.
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Unsure
    );
    assert_eq!(log.lock().unwrap().len(), 1);
    let mut c = ctx.pool.acquire().await.unwrap();
    assert_eq!(
        store::live(&mut c, OWNER, "slack", false)
            .await
            .unwrap()
            .unwrap()
            .state,
        "ok"
    );
    run(&ctx.pool, "update mcp_login set refresh_not_before = null").await;
    ctx.wire = provider(
        &log,
        "{\"ok\":false,\"error\":\"invalid_refresh_token\"}",
        REVOKED,
    );
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Relogin
    );
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Relogin
    );
    assert_eq!(log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_interrupted_refresh_is_retried_once_only() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    let dangling = "update mcp_login set refresh_claim = gen_random_uuid(), refresh_claim_until = now() - interval '1 second'";
    run(&ctx.pool, &format!("{dangling}, refresh_retried = true")).await;
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Relogin
    );
    assert!(log.lock().unwrap().is_empty());
    run(
        &ctx.pool,
        &format!("{dangling}, refresh_retried = false, state = 'ok'"),
    )
    .await;
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::New(2)
    );
}

#[tokio::test]
async fn a_refresh_that_lands_after_disconnecting_is_revoked_not_kept() {
    let slot: Arc<Mutex<Option<PgPool>>> = Arc::default();
    let (s2, log) = (slot.clone(), Log::default());
    let after = provider(&log, "", REVOKED);
    let wire: Wire = Arc::new(move |c: Call| -> Answer {
        let (pool, next) = (s2.lock().unwrap().take(), after(c));
        Box::pin(async move {
            // 첫 요청(갱신)이 나가 있는 동안 끊는다.
            if let Some(pool) = pool {
                let mut tx = pool.begin().await.unwrap();
                assert!(
                    revoke::end_login(&mut tx, OWNER, "slack", "disconnect")
                        .await
                        .unwrap()
                );
                tx.commit().await.unwrap();
            }
            next.await
        })
    });
    let Some(ctx) = setup(wire).await else { return };
    let l = connected(&ctx).await;
    *slot.lock().unwrap() = Some(ctx.pool.clone());
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::Gone
    );
    assert_eq!(
        queue(&ctx.pool).await,
        [
            "disconnect/access/wait",
            "disconnect/refresh/wait",
            "late/access/wait",
            "late/refresh/wait"
        ]
    );
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 4);
    let mut sent: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.contains("revoke"))
        .cloned()
        .collect();
    sent.sort();
    assert_eq!(
        sent,
        ["A1", "A2", "R1", "R2"].map(|t| format!("/api/auth.revoke {t}"))
    );
    let left: i64 =
        sqlx::query_scalar("select count(*) from mcp_login_revoke where sealed is not null")
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn revoking_a_device_refreshes_first_and_revokes_only_what_it_held() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    hand(&ctx, &l, 1, DEVICE).await;
    assert_eq!(revoke_device(&ctx, OTHER_DEVICE).await, 0);
    assert_eq!(revoke_device(&ctx, DEVICE).await, 1);
    let mut c = ctx.pool.acquire().await.unwrap();
    assert!(revoke::listed(&mut c, &l.id, 1).await.unwrap());
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 1);
    let sent = log.lock().unwrap().clone();
    assert!(
        sent[0].starts_with("/api/oauth.v2.user.access "),
        "{sent:?}"
    );
    assert_eq!(sent[1..], ["/api/auth.revoke A1"]);
    let now = store::live(&mut c, OWNER, "slack", false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((now.token_no, now.state.as_str()), (2, "ok"));
    assert!(!revoke::listed(&mut c, &l.id, 2).await.unwrap());
}

#[tokio::test]
async fn a_token_that_already_changed_is_revoked_without_another_refresh() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    hand(&ctx, &l, 1, DEVICE).await;
    assert_eq!(
        refresh::refresh(&ctx, &l.id, 1).await.unwrap(),
        Refreshed::New(2)
    );
    log.lock().unwrap().clear();
    assert_eq!(revoke_device(&ctx, DEVICE).await, 1);
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 1);
    assert_eq!(*log.lock().unwrap(), ["/api/auth.revoke A1"]);
}

#[tokio::test]
async fn a_failed_refresh_does_not_stop_the_revoke_and_a_failed_revoke_is_retried_until_expiry() {
    let log = Log::default();
    let Some(ctx) = setup(provider(
        &log,
        "down",
        "{\"ok\":false,\"error\":\"ratelimited\"}",
    ))
    .await
    else {
        return;
    };
    let l = connected(&ctx).await;
    hand(&ctx, &l, 1, DEVICE).await;
    revoke_device(&ctx, DEVICE).await;
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 0);
    assert_eq!(log.lock().unwrap().last().unwrap(), "/api/auth.revoke A1");
    // 다음 시각 전에는 보내지 않고, 되면 다시 보낸다.
    let n = log.lock().unwrap().len();
    revoke::run_due(&ctx).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), n);
    run(&ctx.pool, "update mcp_login_revoke set next_try_at = now()").await;
    revoke::run_due(&ctx).await.unwrap();
    assert!(log.lock().unwrap().len() > n);
    assert_eq!(queue(&ctx.pool).await, ["device/access/wait"]);
    run(
        &ctx.pool,
        "update mcp_login_revoke set next_try_at = now(), expires_at = now() - interval '1 hour'",
    )
    .await;
    let n = log.lock().unwrap().len();
    revoke::run_due(&ctx).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), n);
    assert_eq!(queue(&ctx.pool).await, ["device/access/expired"]);
}

#[tokio::test]
async fn deleting_the_account_ends_everything_and_a_refused_refresh_token_is_dropped() {
    let log = Log::default();
    let Some(ctx) = setup(provider(
        &log,
        "",
        "{\"ok\":false,\"error\":\"not_allowed_token_type\"}",
    ))
    .await
    else {
        return;
    };
    let l = connected(&ctx).await;
    refresh::refresh(&ctx, &l.id, 1).await.unwrap();
    // 쓰는 값의 키가 없으면 알 수 있다.
    let mut c = ctx.pool.acquire().await.unwrap();
    assert!(ctx.b.missing_keys(&mut c).await.unwrap().is_empty());
    run(
        &ctx.pool,
        "update mcp_login_token set sealed = replace(sealed, 'm1.k1.', 'm1.k0.') where no = 1",
    )
    .await;
    assert_eq!(ctx.b.missing_keys(&mut c).await.unwrap(), ["k0"]);
    run(
        &ctx.pool,
        "update mcp_login_token set sealed = replace(sealed, 'm1.k0.', 'm1.k1.') where no = 1",
    )
    .await;
    flow::start(&ctx, &who("s1"), "slack", 3118, Some("cid"))
        .await
        .unwrap();
    let mut tx = ctx.pool.begin().await.unwrap();
    revoke::end_account(&mut tx, OWNER).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        queue(&ctx.pool).await,
        [
            "account/access/wait",
            "account/access/wait",
            "account/refresh/wait"
        ]
    );
    let left: i64 = sqlx::query_scalar(
        "select (select count(*) from mcp_login_pending) + (select count(*) from mcp_login where refresh_sealed is not null)",
    )
    .fetch_one(&ctx.pool).await.unwrap();
    assert_eq!(left, 0);
    revoke::run_due(&ctx).await.unwrap();
    // 갱신용은 받아 주지 않으면 바로 지우고, 호출용은 만료까지 다시 해 본다.
    assert_eq!(
        queue(&ctx.pool).await,
        [
            "account/access/wait",
            "account/access/wait",
            "account/refresh/refused"
        ]
    );
    let kept: bool = sqlx::query_scalar(
        "select bool_and(r.expires_at <= (select max(expires_at) from mcp_login_token)) from mcp_login_revoke r where what = 'refresh'",
    )
    .fetch_one(&ctx.pool).await.unwrap();
    assert!(kept);
}

#[tokio::test]
async fn a_rejection_report_refreshes_only_the_current_token_that_device_holds() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    hand(&ctx, &l, 1, DEVICE).await;
    // 막 받은 토큰이면 갱신하지 않는다.
    assert_eq!(
        refresh::on_rejected(&ctx, &l.id, 1, DEVICE).await.unwrap(),
        None
    );
    run(
        &ctx.pool,
        "update mcp_login set refreshed_at = now() - interval '1 hour'",
    )
    .await;
    assert_eq!(
        refresh::on_rejected(&ctx, &l.id, 1, OTHER_DEVICE)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        refresh::on_rejected(&ctx, &l.id, 2, DEVICE).await.unwrap(),
        None
    );
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(
        refresh::on_rejected(&ctx, &l.id, 1, DEVICE).await.unwrap(),
        Some(Refreshed::New(2))
    );
    assert_eq!(
        refresh::on_rejected(&ctx, &l.id, 1, DEVICE).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn a_refresh_that_errors_does_not_stop_the_revoke_or_the_other_logins() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", REVOKED)).await else {
        return;
    };
    let l = connected(&ctx).await;
    hand(&ctx, &l, 1, DEVICE).await;
    revoke_device(&ctx, DEVICE).await;
    // 갱신용 봉투가 열리지 않는 연결.
    let spoil = "update mcp_login set refresh_sealed = replace(refresh_sealed, 'm1.k1.', 'm1.k0.')";
    run(&ctx.pool, spoil).await;
    assert!(refresh::refresh(&ctx, &l.id, 1).await.is_err());
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 1);
    assert_eq!(*log.lock().unwrap(), ["/api/auth.revoke A1"]);
    // 오래 안 쓴 연결 둘 — 앞의 것이 오류여도 뒤의 것은 갱신하고, 오류 난 것은 미룬다.
    let other = "00000000-0000-4000-8000-0000000000a9";
    let issued = Issued {
        access: tok("B1"),
        access_life_sec: Some(43_200),
        refresh: Some(tok("S1")),
        refresh_life_sec: None,
    };
    let mut c = ctx.pool.acquire().await.unwrap();
    store::connect(&mut c, &ctx.b, other, "slack", ("cid", None), &issued)
        .await
        .unwrap();
    run(
        &ctx.pool,
        &format!(
            "update mcp_login set refreshed_at = now() - interval '9 days'; \
             update mcp_login set refreshed_at = now() - interval '8 days' where owner_account_id = '{other}'"
        ),
    )
    .await;
    assert_eq!(refresh::run_idle(&ctx).await.unwrap(), 1);
    assert_eq!(refresh::run_idle(&ctx).await.unwrap(), 0);
}

#[tokio::test]
async fn a_login_that_cannot_be_stored_is_retried_and_the_client_secret_goes_with_the_revoke() {
    let log = Log::default();
    let Some(ctx) = setup(provider(&log, "", "")).await else {
        return;
    };
    let s = flow::start(&ctx, &who("s1"), "slack", 3118, Some("cid"))
        .await
        .unwrap();
    // 잠깐 저장이 안 된다 — 풀리면 그 토큰이 저장된다.
    run(
        &ctx.pool,
        "alter table mcp_login add constraint t_no check (client_id <> 'cid')",
    )
    .await;
    let pool = ctx.pool.clone();
    let heal = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        run(&pool, "alter table mcp_login drop constraint t_no").await;
    });
    flow::finish(&ctx, &who("s1"), "slack", s.state, tok("CODE"))
        .await
        .unwrap();
    heal.await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 1);

    // jira 는 취소에 client secret 을 싣고, 끝나면 목록에서 지운다.
    let issued = Issued {
        access: tok("J1"),
        access_life_sec: Some(3_600),
        refresh: None,
        refresh_life_sec: None,
    };
    let mut c = ctx.pool.acquire().await.unwrap();
    let secret = tok("SHH");
    store::connect(
        &mut c,
        &ctx.b,
        OWNER,
        "jira",
        ("jc", Some(&secret)),
        &issued,
    )
    .await
    .unwrap();
    revoke::end_login(&mut c, OWNER, "jira", "disconnect")
        .await
        .unwrap();
    assert_eq!(revoke::run_due(&ctx).await.unwrap(), 1);
    let sent = log.lock().unwrap().last().unwrap().clone();
    assert!(
        sent.contains("token=J1") && sent.contains("client_secret=SHH"),
        "{sent}"
    );
    let left: i64 = sqlx::query_scalar(
        "select count(*) from mcp_login_revoke where client_secret_sealed is not null",
    )
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}
