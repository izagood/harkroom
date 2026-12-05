//! 그림 버튼 누름(R5) 줄이 권한 근거로 새지 않는지 실제 Postgres 로 본다(security 조건 2′·11·12).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//!
//! 누름 줄 = `kind = 'system'`, `meta.uiAction`, 글쓴이 = 누른 사람(여기서는 에이전트의 소유자 — 가장 위험한 경우),
//! principal = 누른 사람, 위임 키 없음. 그 줄로 에이전트를 깨운 inbox 사유는 `ui_action`.
use harkroom_server::core::agent_secret_create::cause_by_owner;
use harkroom_server::core::lease_read::{read_create_lease, read_lease};
use harkroom_server::core::merge_checks::early_denial;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use sqlx::PgPool;

async fn account(admin: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 줄 하나 + 그 줄로 에이전트를 부른 깨움 행 하나(E3-5: 에이전트는 inbox 줄 대신 깨움 행).
#[allow(clippy::too_many_arguments)]
async fn line(
    admin: &PgPool,
    ch: &str,
    author: &str,
    agent: &str,
    kind: &str,
    meta: &str,
    reason: &str,
    principal: Option<&str>,
) -> String {
    let m: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta, principal_account_id) \
         values ($1::uuid, $2::uuid, 'x', $3, $4::jsonb, $5::uuid) returning id::text",
    )
    .bind(ch)
    .bind(author)
    .bind(kind)
    .bind(meta)
    .bind(principal)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(account_id, message_id, reason, wire_id, state) \
         values ($1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
    )
    .bind(agent)
    .bind(&m)
    .bind(reason)
    .execute(admin)
    .await
    .unwrap();
    m
}

fn ok(i: Issue) -> Issued {
    match i {
        Issue::Ok(x) => x,
        other => panic!("expected a lease, got {other:?}"),
    }
}

async fn now(admin: &PgPool) -> String {
    sqlx::query_scalar(
        "select to_char(now() at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn ui_action_line_is_not_a_human_cause() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let owner = account(&admin, "ua_owner", "human").await;
    let agent = account(&admin, "ua_agent", "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op-ua', md5(random()::text)) returning id::text",
    )
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('ua-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // 소유자가 버튼을 누른 줄.
    let ui_meta = r#"{"uiAction":{"messageId":"00000000-0000-4000-8000-000000000000","componentId":"b","label":"Show log","value":"show_log","uiRev":0}}"#;
    let pressed = line(
        &admin,
        &ch,
        &owner,
        &agent,
        "system",
        ui_meta,
        "ui_action",
        Some(&owner),
    )
    .await;
    let l = ok(issue(&admin, &agent, &op, &pressed, None).await.unwrap());

    // 조건 12 — principal 은 누른 사람, 위임 키는 없다(wake 갈래 null 로 빠지지 않는다).
    let (principal, mandate): (Option<String>, Option<String>) = sqlx::query_as(
        "select principal_account_id::text, mandate_id::text from secret_turn_lease where id = $1::uuid",
    )
    .bind(&l.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        principal.as_deref(),
        Some(owner.as_str()),
        "principal = 누른 사람"
    );
    assert_eq!(mandate, None, "누름 줄은 위임을 잇지 않는다");

    // 조건 11 ① 머지 by_human 거짓(→ 래퍼 cause_not_human) + 누름 턴 표지로 ui_action_not_authority.
    let t = now(&admin).await;
    let lease = read_lease(&admin, &l.lease_id, &l.token, &t)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.cause_kind.as_deref(), Some("ui_action"));
    assert!(!lease.cause_by_human(), "누름 줄은 사람 원인이 아니다");
    assert!(lease.cause_ui_action);
    assert_eq!(
        early_denial(Some(&lease), &agent, &op, "o/r"),
        Some("ui_action_not_authority")
    );
    // ③ api_checks 쓰기 거절·④ 1회 승인 대조는 라우트를 끝까지 도는 `ui_action_lease_cannot_write_or_merge` 가 본다.

    // ② 비밀 만들기 cause_by_owner 거짓(글쓴이 = 소유자여도).
    let create = read_create_lease(&admin, &l.lease_id, &l.token, &t)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(create.cause_author_id.as_deref(), Some(owner.as_str()));
    assert!(create.cause_ui_action);
    assert!(
        !cause_by_owner(&create.cause()),
        "소유자가 눌러도 비밀 만들기 근거가 아니다"
    );

    // 대조군 — 계획판 자동 진행 줄(system, 글쓴이 = 켠 사람)은 그대로 사람 원인이다(일괄 `m.kind = 'user'` 금지).
    let plan = line(
        &admin,
        &ch,
        &owner,
        &agent,
        "system",
        r#"{"planAuto":{"stepIds":["s1"],"until":"s1"}}"#,
        "mention",
        Some(&owner),
    )
    .await;
    let p = ok(issue(&admin, &agent, &op, &plan, None).await.unwrap());
    let pl = read_lease(&admin, &p.lease_id, &p.token, &t)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pl.cause_kind.as_deref(), Some("human"));
    assert!(pl.cause_by_human());
    assert!(!pl.cause_ui_action);
    let pc = read_create_lease(&admin, &p.lease_id, &p.token, &t)
        .await
        .unwrap()
        .unwrap();
    assert!(cause_by_owner(&pc.cause()));

    // 대조군 — 소유자의 보통 글은 사람 원인이다.
    let plain = line(&admin, &ch, &owner, &agent, "user", "{}", "mention", None).await;
    let q = ok(issue(&admin, &agent, &op, &plain, None).await.unwrap());
    let ql = read_lease(&admin, &q.lease_id, &q.token, &t)
        .await
        .unwrap()
        .unwrap();
    assert!(ql.cause_by_human() && !ql.cause_ui_action);
    println!(
        "ui_action: 누름 줄 → principal 누른 사람 · 위임 없음 · by_human/cause_by_owner 거짓 · planAuto 보존"
    );
}

mod common;

async fn session(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query(
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '10 days')",
    )
    .bind(harkroom_server::auth::hash_token(token))
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    format!("Bearer {token}")
}

async fn press(base: &str, msg: &str, bearer: &str, body: &str) -> (u16, serde_json::Value) {
    let h = [
        ("authorization", bearer),
        ("content-type", "application/json"),
    ];
    let (s, _, b) = common::send(
        base,
        axum::http::Method::POST,
        &format!("/messages/{msg}/ui-action"),
        &h,
        body,
    )
    .await;
    (
        s.as_u16(),
        serde_json::from_str(&b).unwrap_or(serde_json::Value::Null),
    )
}

/// 라우트를 끝까지 — 사람 세션으로 누르면 누름 행·시스템 줄·그린 에이전트 inbox `ui_action` 이 생기고, 같은 누름은 409,
/// 옛 세대는 409 `stale`, 부를 수 없는 사람은 403 `not_invokable`, 에이전트 토큰은 403. 쓰기 풀은 좁은 역할(`UI_ACTION_GRANTS`)이다.
#[tokio::test]
async fn press_route_end_to_end() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write_url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or(url.clone());
    let write = PgPool::connect(&write_url).await.unwrap();
    let t = format!("ue{}", std::process::id());
    let owner = account(&admin, &format!("{t}-owner"), "human").await;
    let stranger = account(&admin, &format!("{t}-stranger"), "human").await;
    let agent = account(&admin, &format!("{t}-bot"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
    )
    .bind(format!("{t}-ch"))
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    for a in [&owner, &stranger, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ui = serde_json::json!([
        {"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":"x"}},
        {"version":"v0.9","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["ok","pick"]},
            {"id":"ok","component":"Button","label":"승인 @here","value":"ok"},
            {"id":"pick","component":"ChoicePicker","options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}
        ]}}
    ]);
    let pic: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, ui) values ($1::uuid, $2::uuid, 'pic', 'user', $3) returning id::text",
    )
    .bind(&ch)
    .bind(&agent)
    .bind(&ui)
    .fetch_one(&admin)
    .await
    .unwrap();

    let state = harkroom_server::routes::AppState {
        pool: admin.clone(),
        write: Some(write),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let app = harkroom_server::routes::router(state, &[]);
    let base = format!("http://{}", common::serve(app).await);
    let me = session(&admin, &owner, &format!("{t}-own-sess")).await;

    // 누름 → 201, 줄·누름 행·inbox.
    let (s, b) = press(&base, &pic, &me, r#"{"componentId":"ok","uiRev":0}"#).await;
    assert_eq!(s, 201, "{b}");
    let (kind, author, principal, mandate, meta, body): (
        String,
        String,
        Option<String>,
        Option<String>,
        serde_json::Value,
        String,
    ) = sqlx::query_as(
        "select kind, author_id::text, principal_account_id::text, mandate_id::text, meta, body from message \
         where meta ? 'uiAction' and meta->'uiAction'->>'messageId' = $1",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(kind, "system");
    assert_eq!(author, owner);
    assert_eq!(principal.as_deref(), Some(owner.as_str()));
    assert!(mandate.is_none());
    // 라벨은 저장된 ui 에서 — 클라이언트 값이 아니다. 본문에서 멘션으로 풀리지 않는다.
    assert_eq!(meta["uiAction"]["label"], "승인 @here");
    assert_eq!(meta["uiAction"]["value"], "ok");
    assert!(!body.contains('@'), "{body}");
    let inbox: i64 = sqlx::query_scalar(
        "select count(*) from wake i join message m on m.id = i.message_id \
          where i.state <> 'canceled' and i.account_id = $1::uuid and i.reason = 'ui_action' and m.meta->'uiAction'->>'messageId' = $2",
    )
    .bind(&agent)
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(inbox, 1);
    let others: i64 = sqlx::query_scalar(
        "select count(*) from wake i join message m on m.id = i.message_id \
          where i.state <> 'canceled' and i.account_id <> $1::uuid and m.meta->'uiAction'->>'messageId' = $2",
    )
    .bind(&agent)
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(others, 0, "누름 줄은 그린 에이전트 하나만 깨운다");

    // 같은 누름 → 409, 행은 그대로 하나.
    let (s, b) = press(&base, &pic, &me, r#"{"componentId":"ok","uiRev":0}"#).await;
    assert_eq!(s, 409, "{b}");
    let n: i64 =
        sqlx::query_scalar("select count(*) from message_ui_action where message_id = $1::uuid")
            .bind(&pic)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(n, 1);

    // ChoicePicker — 옵션 밖 값 400, 옵션 값은 그 옵션 라벨로.
    let (s, _) = press(
        &base,
        &pic,
        &me,
        r#"{"componentId":"pick","value":"zz","uiRev":0}"#,
    )
    .await;
    assert_eq!(s, 400);
    let (s, b) = press(
        &base,
        &pic,
        &me,
        r#"{"componentId":"pick","value":"b","uiRev":0}"#,
    )
    .await;
    assert_eq!(s, 201, "{b}");
    let lbl: String = sqlx::query_scalar(
        "select label from message_ui_action where message_id = $1::uuid and component_id = 'pick'",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(lbl, "B");

    // 없는 컴포넌트 404 · 모르는 키 400.
    let (s, _) = press(&base, &pic, &me, r#"{"componentId":"nope","uiRev":0}"#).await;
    assert_eq!(s, 404);
    let (s, _) = press(
        &base,
        &pic,
        &me,
        r#"{"componentId":"ok","uiRev":0,"label":"x"}"#,
    )
    .await;
    assert_eq!(s, 400);

    // 부를 수 없는 사람(owner 범위 에이전트의 남) → 403 not_invokable.
    let other = session(&admin, &stranger, &format!("{t}-str-sess")).await;
    let (s, b) = press(&base, &pic, &other, r#"{"componentId":"ok","uiRev":0}"#).await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (403, Some("not_invokable")),
        "{b}"
    );

    // 에이전트 토큰 → 403.
    let bot = session(&admin, &agent, &format!("{t}-bot-sess")).await;
    let (s, _) = press(&base, &pic, &bot, r#"{"componentId":"ok","uiRev":0}"#).await;
    assert_eq!(s, 403);

    // 글을 고치면 세대가 바뀐다 → 옛 uiRev 409 stale.
    sqlx::query("update message set edited_at = now() where id = $1::uuid")
        .bind(&pic)
        .execute(&admin)
        .await
        .unwrap();
    let (s, b) = press(&base, &pic, &me, r#"{"componentId":"ok","uiRev":0}"#).await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (409, Some("stale")),
        "{b}"
    );
    println!(
        "ui_action route: 201·409 재누름·400 옵션 밖·404·403 not_invokable·403 에이전트·409 stale"
    );
}

/// 누름 줄 + 같은 줄에 깨움 행을 더 단다(조건 12 순서 시험용).
async fn extra_inbox(admin: &PgPool, agent: &str, msg: &str, reason: &str) {
    sqlx::query(
        "insert into wake(account_id, message_id, reason, wire_id, state) \
         values ($1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
    )
    .bind(agent)
    .bind(msg)
    .bind(reason)
    .execute(admin)
    .await
    .unwrap();
}

/// 에이전트·소유자·오퍼레이터(토큰을 아는)·배정·채널. (owner, agent, op, op_token, ch)
async fn rig(admin: &PgPool, t: &str) -> (String, String, String, String, String) {
    let owner = account(admin, &format!("{t}-owner"), "human").await;
    let agent = account(admin, &format!("{t}-bot"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(admin)
    .await
    .unwrap();
    let op_token = format!("hkop_{t}-op");
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $3) returning id::text",
    )
    .bind(&owner)
    .bind(format!("{t}-op"))
    .bind(harkroom_server::auth::hash_token(&op_token))
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
    )
    .bind(&agent)
    .bind(&op)
    .bind(&owner)
    .execute(admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("{t}-ch"))
    .fetch_one(admin)
    .await
    .unwrap();
    (owner, agent, op, op_token, ch)
}

const UI_META: &str = r#"{"uiAction":{"messageId":"00000000-0000-4000-8000-000000000000","componentId":"b","label":"Merge it","value":"merge","uiRev":0}}"#;

/// 조건 12 순서 — 누름 줄에 inbox `wake` 행이 하나 더 있어도 principal = 누른 사람이다(ui 갈래가 wake 갈래보다 위).
/// 대조군: 계획판 자동 진행 줄에 같은 `wake` 행을 달면 wake 갈래가 먼저 잡혀 principal 이 null 이 된다 — 그래서 위 결과는
/// wake 갈래가 꺼져 있어서가 아니라 ui 갈래가 앞서기 때문이다.
#[tokio::test]
async fn ui_branch_outranks_wake_branch() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let t = format!("uw{}", std::process::id());
    let (owner, agent, op, _, ch) = rig(&admin, &t).await;
    let principal_of = |lease_id: String| {
        let admin = admin.clone();
        async move {
            let p: Option<String> = sqlx::query_scalar(
                "select principal_account_id::text from secret_turn_lease where id = $1::uuid",
            )
            .bind(&lease_id)
            .fetch_one(&admin)
            .await
            .unwrap();
            p
        }
    };

    let pressed = line(
        &admin,
        &ch,
        &owner,
        &agent,
        "system",
        UI_META,
        "ui_action",
        Some(&owner),
    )
    .await;
    extra_inbox(&admin, &agent, &pressed, "wake").await;
    let n: i64 = sqlx::query_scalar(
        "select count(*) from wake where state <> 'canceled' and account_id = $1::uuid and message_id = $2::uuid and reason in ('ui_action', 'wake')",
    )
    .bind(&agent)
    .bind(&pressed)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(n, 2, "같은 줄에 ui_action·wake 두 행");
    let l = ok(issue(&admin, &agent, &op, &pressed, None).await.unwrap());
    assert_eq!(
        principal_of(l.lease_id.clone()).await.as_deref(),
        Some(owner.as_str()),
        "wake 행이 있어도 principal = 누른 사람"
    );
    let t0 = now(&admin).await;
    let lease = read_lease(&admin, &l.lease_id, &l.token, &t0)
        .await
        .unwrap()
        .unwrap();
    assert!(lease.cause_ui_action && !lease.cause_by_human());

    // 대조군 — planAuto 줄 + wake 행 → wake 갈래(null)가 먼저다.
    let plan = line(
        &admin,
        &ch,
        &owner,
        &agent,
        "system",
        r#"{"planAuto":{"stepIds":["s1"],"until":"s1"}}"#,
        "mention",
        Some(&owner),
    )
    .await;
    extra_inbox(&admin, &agent, &plan, "wake").await;
    let p = ok(issue(&admin, &agent, &op, &plan, None).await.unwrap());
    assert_eq!(
        principal_of(p.lease_id.clone()).await,
        None,
        "대조군: wake 갈래가 살아 있다"
    );
    println!("ui_action: ui 갈래 > wake 갈래 (planAuto+wake 대조군 null)");
}

/// 조건 11 ③·④ — 누름 임대로 바깥 API 쓰기(`/agent/api-checks` POST)와 머지(`/agent/merge-checks`)를 라우트 끝까지 보낸다.
/// - ③ 쓰기 POST → 403 `ui_action_not_authority`(GET 은 이 거절로 막히지 않는다)
/// - ④ 같은 PR·head·스레드에 쓰지 않은 1회 승인(`merge_approval`)이 있어도 머지는 403 `ui_action_not_authority`, 승인 행 `used_at` 그대로
#[tokio::test]
async fn ui_action_lease_cannot_write_or_merge() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 머지 이른 판정은 위임 스위치를 알아야 Rust 가 답한다(모르면 통째로 TS). 이 파일에서 이 값을 읽는 것은 이 시험뿐이다.
    // SAFETY: 이 시험 바이너리에서 이 변수를 읽고 쓰는 곳은 여기와 그 뒤의 라우트뿐이다.
    unsafe { std::env::set_var("HARKROOM_MANDATE_ENFORCE", "off") };
    let admin = PgPool::connect(&url).await.unwrap();
    let t = format!("uk{}", std::process::id());
    let (owner, agent, op, op_token, ch) = rig(&admin, &t).await;
    let conn = format!("{t}-conn");
    sqlx::query(
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ($1, $2::uuid, 'https://example.invalid', 'none', array['GET','POST'])",
    )
    .bind(&conn)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();

    let pressed = line(
        &admin,
        &ch,
        &owner,
        &agent,
        "system",
        UI_META,
        "ui_action",
        Some(&owner),
    )
    .await;
    let l = ok(issue(&admin, &agent, &op, &pressed, None).await.unwrap());

    // 같은 PR·head·스레드의 쓰지 않은 1회 승인(소유자가 승인, CI 무시 아님).
    let head = "a".repeat(40);
    let denial: String = sqlx::query_scalar(
        "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at) \
         values ($1::uuid, 'repo:o/r', 7, $2, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(&agent)
    .bind(&head)
    .bind(&ch)
    .bind(&pressed)
    .bind(&l.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    let approval: String = sqlx::query_scalar(
        "insert into merge_approval(denial_id, agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, approved_by, expires_at) \
         values ($1::uuid, $2::uuid, 'repo:o/r', 7, $3, $4::uuid, $5::uuid, $6::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(&denial)
    .bind(&agent)
    .bind(&head)
    .bind(&ch)
    .bind(&pressed)
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    // 그 승인이 살아 있는 짝임을 먼저 본다(merge_checks APPROVAL_EXISTS 와 같은 조건, CI 무시 아님).
    let live: bool = sqlx::query_scalar(
        "select exists (select 1 from merge_approval where id = $1::uuid and agent_id = $2::uuid and scope = 'repo:o/r' \
           and pr_number = 7 and head_sha = $3 and channel_id = $4::uuid and thread_root_id = $5::uuid \
           and used_at is null and expires_at > now() and not ci_override)",
    )
    .bind(&approval)
    .bind(&agent)
    .bind(&head)
    .bind(&ch)
    .bind(&pressed)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(
        live,
        "시험 승인 행이 이 임대의 PR·head·스레드와 맞아야 한다"
    );

    let auth = harkroom_server::auth::AuthPools {
        read: admin.clone(),
        write: Some(admin.clone()),
    };
    let cors = std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let api = harkroom_server::core::api_checks::routes(
        Some(admin.clone()),
        true,
        None,
        false,
        None,
        auth.clone(),
        cors.clone(),
    );
    // 승인 소모 풀까지 준다 — 거절이 빠지면 이 라우트는 실제로 1회 승인을 쓴다(그래서 `used_at` 대조가 뜻을 갖는다).
    let approve = harkroom_server::core::msg_post::PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: true,
    };
    let merge = harkroom_server::core::merge_checks::routes(
        Some(admin.clone()),
        Some(admin.clone()),
        None,
        Some(approve),
        false,
        false,
        None,
        None,
        None,
        auth,
        cors,
    );
    let base = format!(
        "http://{}",
        common::serve(api.router.merge(merge.router)).await
    );
    let bearer = format!("Bearer {op_token}");
    let h = [
        ("authorization", bearer.as_str()),
        ("x-harkroom-agent", agent.as_str()),
        ("content-type", "application/json"),
    ];
    let post = |path: &'static str, body: serde_json::Value| {
        let base = base.clone();
        async move {
            let (s, _, b) =
                common::send(&base, axum::http::Method::POST, path, &h, &body.to_string()).await;
            (
                s.as_u16(),
                serde_json::from_str::<serde_json::Value>(&b).unwrap_or(serde_json::Value::Null),
            )
        }
    };

    // ③ 바깥 API 쓰기 → 거절. 감사에 같은 코드가 남는다.
    let (s, b) = post(
        "/agent/api-checks",
        serde_json::json!({"leaseId": l.lease_id, "token": l.token, "connector": conn, "method": "POST", "path": "/v1/things"}),
    )
    .await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (403, Some("ui_action_not_authority")),
        "{b}"
    );
    let audited: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where actor_id = $1::uuid and action = 'api.call.denied' and detail->>'code' = 'ui_action_not_authority'",
    )
    .bind(&agent)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(audited, 1, "쓰기 거절 감사 1건");
    // 읽기(GET)는 이 거절에 걸리지 않는다(뒤 판정·TS 로 간다).
    let (_, b) = post(
        "/agent/api-checks",
        serde_json::json!({"leaseId": l.lease_id, "token": l.token, "connector": conn, "method": "GET", "path": "/v1/things"}),
    )
    .await;
    assert_ne!(
        b["error"]["code"].as_str(),
        Some("ui_action_not_authority"),
        "{b}"
    );

    // ④ 1회 승인이 있어도 누름 임대 머지는 거절, 승인은 쓰이지 않는다.
    let (s, b) = post(
        "/agent/merge-checks",
        serde_json::json!({"leaseId": l.lease_id, "token": l.token, "repo": "o/r", "number": 7, "headSha": head}),
    )
    .await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (403, Some("ui_action_not_authority")),
        "{b}"
    );
    assert!(b["denialId"].is_null(), "카드(denialId)로 풀지 않는다: {b}");
    let (used_at, used_lease): (Option<String>, Option<String>) = sqlx::query_as(
        "select used_at::text, used_lease_id::text from merge_approval where id = $1::uuid",
    )
    .bind(&approval)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        (used_at, used_lease),
        (None, None),
        "1회 승인은 그대로 남는다"
    );
    println!(
        "ui_action: 누름 임대 → api POST 403·GET 통과 · 1회 승인 있어도 머지 403·used_at 그대로"
    );
}

fn find_by_id<'a>(v: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    match v {
        serde_json::Value::Object(o) if o.get("id").and_then(|x| x.as_str()) == Some(id) => Some(v),
        serde_json::Value::Object(o) => o.values().find_map(|x| find_by_id(x, id)),
        serde_json::Value::Array(a) => a.iter().find_map(|x| find_by_id(x, id)),
        _ => None,
    }
}

/// R5 카드 B, Q4 — ask 카드 글은 목록·읽기에서 서버 투영(`uiOrigin`·`cardUi`)을 싣지만 DB 의 `message.ui` 는 NULL 그대로다.
/// 그 투영 트리를 보고 ui-action 으로 누르면(낡은 cardUi 누름) 카드 글이라 404 다 — 카드의 답 길은 ask 답 라우트뿐이다.
#[tokio::test]
async fn card_projection_is_read_only_and_not_pressable() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write_url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or(url.clone());
    let write = PgPool::connect(&write_url).await.unwrap();
    let t = format!("uc{}", std::process::id());
    let owner = account(&admin, &format!("{t}-owner"), "human").await;
    let agent = account(&admin, &format!("{t}-bot"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
    )
    .bind(format!("{t}-ch"))
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    for a in [&owner, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let meta = serde_json::json!({
        "kind": "ask",
        "ask": {
            "prompt": "which one?",
            "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }],
            "to": { "kind": "human" }
        }
    });
    let card: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'ask', 'user', $3) returning id::text",
    )
    .bind(&ch)
    .bind(&agent)
    .bind(&meta)
    .fetch_one(&admin)
    .await
    .unwrap();

    let state = harkroom_server::routes::AppState {
        pool: admin.clone(),
        write: Some(write.clone()),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let cors = state.cors.clone();
    let auth = harkroom_server::auth::AuthPools {
        read: admin.clone(),
        write: Some(write),
    };
    let app = harkroom_server::routes::router(state, &[])
        .merge(
            harkroom_server::core::msg_read::routes(admin.clone(), auth.clone(), cors.clone())
                .router,
        )
        .merge(harkroom_server::core::msg_list::routes(admin.clone(), auth, cors).router);
    let base = format!("http://{}", common::serve(app).await);
    let me = session(&admin, &owner, &format!("{t}-own-sess")).await;
    let h = [("authorization", me.as_str())];

    // 읽기 · 목록 둘 다 같은 투영.
    let (s, _, b) = common::send(
        &base,
        axum::http::Method::GET,
        &format!("/messages/{card}"),
        &h,
        "",
    )
    .await;
    assert_eq!(s.as_u16(), 200, "{b}");
    let read: serde_json::Value = serde_json::from_str(&b).unwrap();
    let read = find_by_id(&read, &card).expect("read row");
    assert_eq!(read["uiOrigin"], "server_choice");
    assert!(read["cardUi"].is_array(), "{read}");
    assert!(read["ui"].is_null());
    let (s, _, b) = common::send(
        &base,
        axum::http::Method::GET,
        &format!("/channels/{ch}/messages"),
        &h,
        "",
    )
    .await;
    assert_eq!(s.as_u16(), 200, "{b}");
    let list: serde_json::Value = serde_json::from_str(&b).unwrap();
    let row = find_by_id(&list, &card).expect("list row");
    assert_eq!(row["uiOrigin"], read["uiOrigin"]);
    assert_eq!(row["cardUi"], read["cardUi"]);

    // DB 에는 아무것도 쓰지 않았다.
    let ui: Option<serde_json::Value> =
        sqlx::query_scalar("select ui from message where id = $1::uuid")
            .bind(&card)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert!(ui.is_none(), "message.ui stays NULL");

    // 투영 트리의 컴포넌트로 ui-action 을 눌러도 404 — 누름 줄은 생기지 않는다.
    for comp in ["choice", "text"] {
        let (s, b) = press(
            &base,
            &card,
            &me,
            &format!(r#"{{"componentId":"{comp}","uiRev":0}}"#),
        )
        .await;
        assert_eq!(s, 404, "{b}");
    }

    // B5② — 카드 글에 `ui` 가 실제로 있어도(admin 이 투영과 같은 id `choice` 의 Button 을 넣음) 그림 버튼 길은 없다.
    // `ui` 가 NULL 이면 `is_card_meta` 판정 없이도 404 라서, 여기서 그 판정 하나만으로 막히는지 본다.
    let ui = serde_json::json!([
        {"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":"x"}},
        {"version":"v0.9","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["choice"]},
            {"id":"choice","component":"Button","label":"A","value":"a"}
        ]}}
    ]);
    sqlx::query("update message set ui = $2 where id = $1::uuid")
        .bind(&card)
        .bind(&ui)
        .execute(&admin)
        .await
        .unwrap();
    let (s, b) = press(&base, &card, &me, r#"{"componentId":"choice","uiRev":0}"#).await;
    assert_eq!(s, 404, "card message with ui is still not pressable: {b}");

    let pressed: i64 = sqlx::query_scalar(
        "select count(*) from message where meta ? 'uiAction' and meta->'uiAction'->>'messageId' = $1",
    )
    .bind(&card)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(pressed, 0);
    let clicks: i64 =
        sqlx::query_scalar("select count(*) from message_ui_action where message_id = $1::uuid")
            .bind(&card)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(clicks, 0, "no press row for a card message");
}

/// v10 입력 값 — Button `context` 가 묶은 입력 값을 `values` 로 누르면 저장된 `ui` 로 다시 재서 받고(누름 행 `values`·
/// `meta.uiAction.values`), 남는 키·범위 밖·너무 긴 글·틀린 형은 400, 링크 Button(`action`)은 404 다.
#[tokio::test]
async fn press_values_end_to_end() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write_url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or(url.clone());
    let write = PgPool::connect(&write_url).await.unwrap();
    let t = format!("uv{}", std::process::id());
    let owner = account(&admin, &format!("{t}-owner"), "human").await;
    let agent = account(&admin, &format!("{t}-bot"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
    )
    .bind(format!("{t}-ch"))
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    for a in [&owner, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(a)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ui = serde_json::json!([
        {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":harkroom_server::core::a2ui_check::CATALOG_ID}},
        {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["name","agree","n","go","link"]},
            {"id":"name","component":"TextField","label":"Name","value":{"path":"/f/name"},"maxLength":10},
            {"id":"agree","component":"CheckBox","label":"Agree","value":{"path":"/f/agree"}},
            {"id":"n","component":"Slider","label":"N","value":{"path":"/f/n"},"min":0,"max":10,"step":1},
            {"id":"go","component":"Button","label":"Send","value":"send","context":{
                "name":{"path":"/f/name"},"agree":{"path":"/f/agree"},"n":{"path":"/f/n"}}},
            {"id":"link","component":"Button","label":"Docs","action":{"functionCall":{"call":"openUrl","args":{"url":"https://example.com"}}}}
        ]}},
        {"version":"1.0","updateDataModel":{"surfaceId":"s","path":"/","value":{"f":{"name":"","agree":false,"n":5}}}}
    ]);
    assert_eq!(harkroom_server::core::a2ui_check::check_ui(&ui), Ok(()));
    let pic: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, ui) values ($1::uuid, $2::uuid, 'form', 'user', $3) returning id::text",
    )
    .bind(&ch)
    .bind(&agent)
    .bind(&ui)
    .fetch_one(&admin)
    .await
    .unwrap();
    let state = harkroom_server::routes::AppState {
        pool: admin.clone(),
        write: Some(write),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let app = harkroom_server::routes::router(state, &[]);
    let base = format!("http://{}", common::serve(app).await);
    let me = session(&admin, &owner, &format!("{t}-own-sess")).await;

    // 거절 — 남는 키 · 범위 밖 · 너무 긴 글 · 틀린 형 · 제어 글자. 행은 생기지 않는다.
    for bad in [
        r#"{"componentId":"go","uiRev":0,"values":{"name":"Kim","admin":true}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"n":11}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"n":2.5}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"name":"abcdefghijk"}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"agree":"yes"}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"n":"5"}}"#,
        r#"{"componentId":"go","uiRev":0,"values":{"name":"a\u0000b"}}"#,
    ] {
        let (s, b) = press(&base, &pic, &me, bad).await;
        assert_eq!(
            (s, b["error"]["code"].as_str()),
            (400, Some("invalid_request")),
            "{bad}: {b}"
        );
    }
    // 링크 Button 은 서버로 누르지 않는다.
    let (s, _) = press(&base, &pic, &me, r#"{"componentId":"link","uiRev":0}"#).await;
    assert_eq!(s, 404);
    let n: i64 =
        sqlx::query_scalar("select count(*) from message_ui_action where message_id = $1::uuid")
            .bind(&pic)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(n, 0);

    // 맞는 값 → 201. 빠진 키는 null. 누름 행·meta 에 같은 값.
    let (s, b) = press(
        &base,
        &pic,
        &me,
        r#"{"componentId":"go","uiRev":0,"values":{"name":"Kim\nLee","n":7}}"#,
    )
    .await;
    assert_eq!(s, 201, "{b}");
    let want = serde_json::json!({"name":"Kim\nLee","agree":null,"n":7});
    let stored: serde_json::Value = sqlx::query_scalar(
        "select values from message_ui_action where message_id = $1::uuid and component_id = 'go'",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(stored, want);
    let meta: serde_json::Value = sqlx::query_scalar(
        "select meta from message where meta ? 'uiAction' and meta->'uiAction'->>'messageId' = $1",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(meta["uiAction"]["values"], want);
    assert_eq!(meta["uiAction"]["value"], "send");
    println!(
        "ui_action values: 201 저장·meta · 400 남는 키·범위·눈금·길이·형·제어 글자 · 404 링크"
    );
}
