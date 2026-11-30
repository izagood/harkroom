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

/// 줄 하나 + 그 줄로 에이전트를 부른 inbox 한 줄.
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
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, $3)",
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
    // ③ api_checks 의 쓰기(사람 원인 요구)는 같은 `cause_by_human` 과 `cause_ui_action` 을 읽는다 — 둘 다 막는 쪽이다.
    // ④ 1회 승인 대조(APPROVAL_EXISTS)도 같은 임대 행의 사람 원인을 본다 — 거짓이다.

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
        up: harkroom_server::proxy::Upstream::new("http://127.0.0.1:0"),
        pool: admin.clone(),
        write: Some(write),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let app = harkroom_server::routes::router(
        state,
        &[],
        &harkroom_server::routes::TsOverrides::default(),
    );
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
        "select count(*) from inbox i join message m on m.id = i.message_id \
          where i.account_id = $1::uuid and i.reason = 'ui_action' and m.meta->'uiAction'->>'messageId' = $2",
    )
    .bind(&agent)
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(inbox, 1);
    let others: i64 = sqlx::query_scalar(
        "select count(*) from inbox i join message m on m.id = i.message_id \
          where i.account_id <> $1::uuid and m.meta->'uiAction'->>'messageId' = $2",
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
