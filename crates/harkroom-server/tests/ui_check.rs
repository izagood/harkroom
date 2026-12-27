//! 체크 목록 ✓(`core/ui_check.rs`) — 라우트를 끝까지, 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//!
//! - ✓ 는 항목마다 한 행이고 줄·깨움이 없다. ✓ 한 사람은 계정 id 로만 남는다(이벤트에 라벨 없음).
//! - `notify = all_done` 은 (글, 컴포넌트)당 한 번만 깨운다 — 토글을 되풀이해도, 동시에 마지막 ✓ 가 와도.
//! - 그 깨움 줄(`meta.uiCheck`)은 사람 원인이 아니다 — 머지·비밀 만들기·권한 청하기 근거에서 빠진다.
use harkroom_server::core::agent_secret_create::cause_by_owner;
use harkroom_server::core::lease_read::{read_create_lease, read_lease};
use harkroom_server::core::merge_checks::early_denial;
use harkroom_server::core::turn_lease::{Issue, issue};
use serde_json::{Value, json};
use sqlx::PgPool;

mod common;

/// 이 시험 바이너리는 스위치를 켜고 돈다. 꺼진 쪽은 `tests/ui_check_off.rs` 가 본다.
fn switch_on() {
    // SAFETY: 이 바이너리의 모든 시험이 같은 값을 쓰고, 서버 코드는 처음 읽은 값을 그대로 쥔다.
    unsafe { std::env::set_var("HARKROOM_UI_CHECKLIST", "on") };
}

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

async fn tick(base: &str, msg: &str, bearer: &str, body: &str) -> (u16, Value) {
    let h = [
        ("authorization", bearer),
        ("content-type", "application/json"),
    ];
    let (s, _, b) = common::send(
        base,
        axum::http::Method::POST,
        &format!("/messages/{msg}/ui-check"),
        &h,
        body,
    )
    .await;
    (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
}

fn picture() -> Value {
    json!([
        {"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":"x"}},
        {"version":"v0.9","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["c","q"]},
            {"id":"c","component":"Checklist","notify":"all_done","items":[
                {"id":"tests","label":"Tests pass"},{"id":"docs","label":"Merge approved"}]},
            {"id":"q","component":"Checklist","items":[{"id":"one","label":"Quiet"}]}
        ]}}
    ])
}

async fn post_picture(admin: &PgPool, ch: &str, author: &str, meta: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, ui, meta) values ($1::uuid, $2::uuid, 'pic', 'user', $3, $4::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(author)
    .bind(picture())
    .bind(meta)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn lines(admin: &PgPool, pic: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from message where meta ? 'uiCheck' and meta->'uiCheck'->>'messageId' = $1",
    )
    .bind(pic)
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn check_route_end_to_end() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    switch_on();
    let admin = PgPool::connect(&url).await.unwrap();
    let write_url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or(url.clone());
    let write = PgPool::connect(&write_url).await.unwrap();
    let t = format!("uc{}", std::process::id());
    let owner = account(&admin, &format!("{t}-owner"), "human").await;
    let stranger = account(&admin, &format!("{t}-stranger"), "human").await;
    let outsider = account(&admin, &format!("{t}-outsider"), "human").await;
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
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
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
    let pic = post_picture(&admin, &ch, &agent, "{}").await;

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

    // ✓ → 200. 행 하나, 줄·깨움 없음. 응답·이벤트에는 계정 id 만, 라벨 없음.
    let (s, b) = tick(
        &base,
        &pic,
        &me,
        r#"{"componentId":"c","itemId":"tests","checked":true}"#,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["actorId"], owner.as_str());
    assert_eq!(b["checked"], true);
    assert!(b["updatedAt"].as_str().is_some_and(|x| x.ends_with('Z')));
    let (checked, actor): (bool, String) = sqlx::query_as(
        "select checked, actor_id::text from message_ui_check where message_id = $1::uuid and component_id = 'c' and item_id = 'tests'",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(checked);
    assert_eq!(actor, owner);
    assert_eq!(lines(&admin, &pic).await, 0, "✓ 하나는 줄을 세우지 않는다");
    let ev: Value = sqlx::query_scalar(
        "select event from event_outbox where event->>'type' = 'message.ui_state' and event->>'messageId' = $1 order by id desc limit 1",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(ev["actorId"], owner.as_str());
    assert_eq!(ev["itemId"], "tests");
    assert!(ev["audience"].is_array(), "{ev}");
    let text = ev.to_string();
    assert!(
        !text.contains("Tests pass") && !text.contains(&format!("{t}-owner")),
        "{text}"
    );
    // 조건 6 — 채널 밖 사람은 그 이벤트를 받지 못한다(받는 사람 판정은 골든 표 + audience).
    assert!(harkroom_server::core::events::visible_to(&ev, &owner));
    assert!(!harkroom_server::core::events::visible_to(&ev, &outsider));

    // 저장된 그림에 없는 컴포넌트·항목 404, 모르는 키 400.
    for body in [
        r#"{"componentId":"nope","itemId":"tests","checked":true}"#,
        r#"{"componentId":"c","itemId":"nope","checked":true}"#,
        r#"{"componentId":"root","itemId":"tests","checked":true}"#,
    ] {
        let (s, _) = tick(&base, &pic, &me, body).await;
        assert_eq!(s, 404, "{body}");
    }
    let (s, _) = tick(
        &base,
        &pic,
        &me,
        r#"{"componentId":"c","itemId":"tests","checked":true,"label":"Merge approved"}"#,
    )
    .await;
    assert_eq!(s, 400);

    // 부를 수 없는 사람 403 · 채널 밖 사람 404 · 에이전트 토큰 403.
    let other = session(&admin, &stranger, &format!("{t}-str-sess")).await;
    let (s, b) = tick(
        &base,
        &pic,
        &other,
        r#"{"componentId":"c","itemId":"docs","checked":true}"#,
    )
    .await;
    assert_eq!(
        (s, b["error"]["code"].as_str()),
        (403, Some("not_invokable")),
        "{b}"
    );
    let out = session(&admin, &outsider, &format!("{t}-out-sess")).await;
    let (s, _) = tick(
        &base,
        &pic,
        &out,
        r#"{"componentId":"c","itemId":"docs","checked":true}"#,
    )
    .await;
    assert_eq!(s, 404);
    let bot = session(&admin, &agent, &format!("{t}-bot-sess")).await;
    let (s, _) = tick(
        &base,
        &pic,
        &bot,
        r#"{"componentId":"c","itemId":"docs","checked":true}"#,
    )
    .await;
    assert_eq!(s, 403);

    // 알림 없는 목록은 다 차도 깨우지 않는다.
    let (s, _) = tick(
        &base,
        &pic,
        &me,
        r#"{"componentId":"q","itemId":"one","checked":true}"#,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(lines(&admin, &pic).await, 0);

    // 마지막 ✓ → 깨움 줄 하나. 줄은 system·글쓴이 = ✓ 한 사람·principal = 그 사람·위임 키 없음, 그린 에이전트만 깨운다.
    let (s, b) = tick(
        &base,
        &pic,
        &me,
        r#"{"componentId":"c","itemId":"docs","checked":true}"#,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(lines(&admin, &pic).await, 1);
    let (kind, author, principal, mandate, meta, body): (
        String,
        String,
        Option<String>,
        Option<String>,
        Value,
        String,
    ) = sqlx::query_as(
        "select kind, author_id::text, principal_account_id::text, mandate_id::text, meta, body from message \
         where meta ? 'uiCheck' and meta->'uiCheck'->>'messageId' = $1",
    )
    .bind(&pic)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(kind, "system");
    assert_eq!(author, owner);
    assert_eq!(principal.as_deref(), Some(owner.as_str()));
    assert!(mandate.is_none());
    assert_eq!(meta["uiCheck"]["componentId"], "c");
    // 시스템 줄 키는 `system.` 머리다 — 앱의 기록 줄 판정과 사전이 그 머리를 본다.
    assert_eq!(meta["i18n"]["key"], "system.uiCheck.allDone");
    assert_eq!(meta["i18n"]["args"]["total"], 2);
    let line_text = format!("{meta}{body}");
    assert!(
        !line_text.contains("Merge approved"),
        "깨움 줄에 라벨을 싣지 않는다: {line_text}"
    );
    let woken: Vec<(String, String)> = sqlx::query_as(
        "select i.account_id::text, i.reason from wake i join message m on m.id = i.message_id \
          where i.state <> 'canceled' and m.meta->'uiCheck'->>'messageId' = $1",
    )
    .bind(&pic)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(woken, vec![(agent.clone(), "ui_action".to_string())]);

    // 조건 4 — 해제했다 다시 ✓ 를 되풀이해도 깨움은 한 번이다.
    for _ in 0..3 {
        let (s, _) = tick(
            &base,
            &pic,
            &me,
            r#"{"componentId":"c","itemId":"docs","checked":false}"#,
        )
        .await;
        assert_eq!(s, 200);
        let (s, _) = tick(
            &base,
            &pic,
            &me,
            r#"{"componentId":"c","itemId":"docs","checked":true}"#,
        )
        .await;
        assert_eq!(s, 200);
    }
    assert_eq!(lines(&admin, &pic).await, 1, "토글 되풀이 → 깨움 1번");
    let rows: i64 =
        sqlx::query_scalar("select count(*) from message_ui_check where message_id = $1::uuid")
            .bind(&pic)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(rows, 3, "항목마다 한 행");

    // 조건 4 — 동시에 온 마지막 ✓ 둘 → 깨움 한 번.
    let pic2 = post_picture(&admin, &ch, &agent, "{}").await;
    let (a, b) = tokio::join!(
        tick(
            &base,
            &pic2,
            &me,
            r#"{"componentId":"c","itemId":"tests","checked":true}"#
        ),
        tick(
            &base,
            &pic2,
            &me,
            r#"{"componentId":"c","itemId":"docs","checked":true}"#
        ),
    );
    assert_eq!((a.0, b.0), (200, 200));
    let (s, _) = tick(
        &base,
        &pic2,
        &me,
        r#"{"componentId":"c","itemId":"docs","checked":true}"#,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        lines(&admin, &pic2).await,
        1,
        "동시 마지막 ✓ 2개 → 깨움 1번"
    );

    // 읽는 쪽 — `uiState` 는 계정 id 만. 라벨이 바뀐 항목의 ✓ 는 보이지 않는다(조건 7).
    let mut conn = admin.acquire().await.unwrap();
    let mut row = json!({ "id": pic, "kind": "user", "ui": picture() }).to_string();
    harkroom_server::core::ui_check::attach(&mut conn, &mut row).await;
    let v: Value = serde_json::from_str(&row).unwrap();
    assert_eq!(v["uiState"]["c"]["tests"]["checked"], true);
    assert_eq!(v["uiState"]["c"]["tests"]["actorId"], owner.as_str());
    assert!(!v["uiState"].to_string().contains(&format!("{t}-owner")));
    let mut changed = picture();
    changed[1]["updateComponents"]["components"][1]["items"][1]["label"] = json!("Deploy approved");
    let mut row = json!({ "id": pic, "kind": "user", "ui": changed }).to_string();
    harkroom_server::core::ui_check::attach(&mut conn, &mut row).await;
    let v: Value = serde_json::from_str(&row).unwrap();
    assert!(v["uiState"]["c"]["docs"].is_null(), "{v}");
    assert_eq!(v["uiState"]["c"]["tests"]["checked"], true);

    // 조건 1 — 카드 글·사람이 쓴 글·지운 글·보관 채널은 404.
    let card = post_picture(
        &admin,
        &ch,
        &agent,
        r#"{"kind":"ask","ask":{"prompt":"p","options":[]}}"#,
    )
    .await;
    let human = post_picture(&admin, &ch, &owner, "{}").await;
    let gone = post_picture(&admin, &ch, &agent, "{}").await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&gone)
        .execute(&admin)
        .await
        .unwrap();
    for m in [&card, &human, &gone] {
        let (s, _) = tick(
            &base,
            m,
            &me,
            r#"{"componentId":"c","itemId":"tests","checked":true}"#,
        )
        .await;
        assert_eq!(s, 404, "{m}");
    }
    sqlx::query("update channel set archived_at = now() where id = $1::uuid")
        .bind(&ch)
        .execute(&admin)
        .await
        .unwrap();
    let (s, _) = tick(
        &base,
        &pic,
        &me,
        r#"{"componentId":"c","itemId":"tests","checked":false}"#,
    )
    .await;
    assert_eq!(s, 404);
    println!(
        "ui_check route: 200·줄 없음·404·400·403·all_done 1번(토글·동시)·uiState id 만·카드/사람/지운 글/보관 404"
    );
}

/// 조건 5 — `all_done` 깨움 줄로 깬 턴은 사람 원인이 아니다: 머지 `ui_action_not_authority`, 비밀 만들기 근거 아님,
/// 권한 청하기 판정(`cause_is_ui_action`)도 참. 위임 키도 잇지 않는다.
#[tokio::test]
async fn all_done_line_is_not_a_human_cause() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    switch_on();
    let admin = PgPool::connect(&url).await.unwrap();
    let t = format!("un{}", std::process::id());
    let owner = account(&admin, &format!("{t}-owner"), "human").await;
    let agent = account(&admin, &format!("{t}-bot"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
    )
    .bind(&owner)
    .bind(format!("{t}-op"))
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("{t}-ch"))
    .fetch_one(&admin)
    .await
    .unwrap();
    let line: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta, principal_account_id) \
         values ($1::uuid, $2::uuid, 'x', 'system', $3::jsonb, $2::uuid) returning id::text",
    )
    .bind(&ch)
    .bind(&owner)
    .bind(r#"{"uiCheck":{"messageId":"00000000-0000-4000-8000-000000000000","componentId":"c","total":2}}"#)
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query("insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('ui_action', $1::uuid, $2::uuid, 'ui_action', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')")
        .bind(&agent)
        .bind(&line)
        .execute(&admin)
        .await
        .unwrap();
    let l = match issue(&admin, &agent, &op, &line, None).await.unwrap() {
        Issue::Ok(x) => x,
        other => panic!("expected a lease, got {other:?}"),
    };
    let (principal, mandate): (Option<String>, Option<String>) = sqlx::query_as(
        "select principal_account_id::text, mandate_id::text from secret_turn_lease where id = $1::uuid",
    )
    .bind(&l.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(principal.as_deref(), Some(owner.as_str()));
    assert_eq!(mandate, None, "깨움 줄은 위임을 잇지 않는다");
    let now: String = sqlx::query_scalar(
        "select to_char(now() at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let lease = read_lease(&admin, &l.lease_id, &l.token, &now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease.cause_kind.as_deref(), Some("ui_action"));
    assert!(!lease.cause_by_human());
    assert!(lease.cause_ui_action);
    assert_eq!(
        early_denial(Some(&lease), &agent, &op, "o/r"),
        Some("ui_action_not_authority")
    );
    let create = read_create_lease(&admin, &l.lease_id, &l.token, &now)
        .await
        .unwrap()
        .unwrap();
    assert!(create.cause_ui_action);
    assert!(
        !cause_by_owner(&create.cause()),
        "소유자가 ✓ 해도 비밀 만들기 근거가 아니다"
    );
    assert!(
        harkroom_server::core::ui_action::cause_is_ui_action(&admin, Some(&line)).await,
        "permission.request·grant.delegate 가 보는 판정"
    );
    println!("ui_check: all_done 줄 → principal ✓ 한 사람 · 위임 없음 · 머지/비밀/권한 근거 아님");
}
