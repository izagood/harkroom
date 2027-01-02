//! 사람 카드로 스위치를 바꾸는 길(353)을 실제 스키마와 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//! 시험 하나가 프로세스 하나다(스위치 사본과 env 가 프로세스에 하나다).
use axum::http::Method;
use harkroom_server::core::mcp::switch_change::handle;
use harkroom_server::core::switch_card;
use harkroom_server::core::switches::{
    OWNER_ASK, PRINCIPAL_ASK, PRINCIPAL_WAKE, canary_read, read, read_for, reload,
};
use serde_json::{Value, json};
use setting_world::{World, build};

mod common;
mod setting_world;

/// 소유자가 워크스페이스 소유자이고, 앞 스위치 둘이 전체로 켜진 곳. 도는 턴의 원인 글도 준다.
async fn world() -> Option<(World, String)> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    // 시험을 여는 목록은 계정 id 라 계정이 선 뒤에 정한다. 장치는 처음 읽을 때 굳는다.
    unsafe { std::env::set_var("HARKROOM_SWITCH_CARD", "on") };
    let x = build(&url).await;
    unsafe { std::env::set_var("HARKROOM_SWITCH_TRIAL_OPENERS", &x.bot.id) };
    x.run(
        "update account set role = 'owner', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    for key in [PRINCIPAL_ASK.key, PRINCIPAL_WAKE.key] {
        set(&x, key, "on").await;
    }
    switch_card::enable();
    reload(&x.pool).await.unwrap();
    assert!(switch_card::open());
    let m = x.say(&x.a, None, "@sd-bot switch it").await;
    x.turn(&x.bot, &m).await;
    Some((x, m))
}

async fn set(x: &World, key: &str, value: &str) {
    x.run(
        "insert into switch_value(key, scope, value) values ($1, 'all', $2) \
         on conflict (key, scope) do update set value = excluded.value",
        &[key, value],
    )
    .await;
}

async fn call(x: &World, cause: &str, args: Value) -> Value {
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, &x.bot, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn raise(x: &World, cause: &str, args: Value) -> String {
    let v = call(x, cause, args).await;
    assert_eq!(v["changed"], false, "{v}");
    v["cardMessageId"].as_str().unwrap().to_owned()
}

async fn code(x: &World, cause: &str, args: Value) -> String {
    let v = call(x, cause, args).await;
    v["error"]["code"].as_str().unwrap_or_default().to_owned()
}

fn on(key: &str) -> Value {
    json!({ "op": "on", "key": key, "value": "on" })
}

fn canary(x: &World, key: &str, hours: i64) -> Value {
    json!({ "op": "canary", "key": key, "value": "on", "accountIds": [x.second.id], "hours": hours })
}

async fn press(x: &World, token: &str, card: &str, option: &str) -> (u16, String) {
    let path = format!("/channels/{}/messages/{card}/ask-answer", x.ch);
    let (s, b) = x
        .http(Method::POST, &path, token, json!({ "optionId": option }))
        .await;
    let code = b["error"]["code"].as_str().unwrap_or_default().to_owned();
    (s, code)
}

async fn count(x: &World, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&x.pool).await.unwrap()
}

async fn status(x: &World, card: &str) -> String {
    sqlx::query_scalar("select status from permission_request where card_message_id = $1::uuid")
        .bind(card)
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

/// 아무 값도 바뀌지 않았다 — 시작할 때의 전체 줄 둘뿐이다.
async fn untouched(x: &World) {
    assert_eq!(count(x, "select count(*) from switch_canary").await, 0);
    assert_eq!(count(x, "select count(*) from switch_value").await, 2);
    let done = "select count(*) from audit_log where action = 'switch.changed'";
    assert_eq!(count(x, done).await, 0);
}

#[tokio::test]
async fn a_canary_applies_to_its_agent_until_it_ends() {
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, canary(&x, OWNER_ASK.key, 2)).await;
    // 같은 부름은 같은 카드를 가리킨다.
    let again = call(&x, &m, canary(&x, OWNER_ASK.key, 2)).await;
    assert_eq!(
        (&again["cardMessageId"], &again["alreadyWaiting"]),
        (&json!(card), &json!(true))
    );
    untouched(&x).await;
    let body: String = sqlx::query_scalar("select body from message where id = $1::uuid")
        .bind(&card)
        .fetch_one(&x.pool)
        .await
        .unwrap();
    for part in ["sd-second", OWNER_ASK.key, "최대 30초"] {
        assert!(body.contains(part), "{body}");
    }

    assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);
    assert_eq!(status(&x, &card).await, "granted");
    assert_eq!(read_for(&OWNER_ASK, Some(&x.second.id)), "on");
    assert_eq!(read_for(&OWNER_ASK, Some(&x.third.id)), "off");
    assert_eq!(read(&OWNER_ASK), "off");
    let (actor, detail): (String, Value) = sqlx::query_as(
        "select actor_id::text, detail from audit_log where action = 'switch.changed'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(actor, x.a.0.id);
    assert_eq!(detail["cardMessageId"], card.as_str());
    assert_eq!(detail["causeMessageId"], m.as_str());
    assert_eq!(
        detail["change"]["canaries"][0]["accountId"],
        x.second.id.as_str()
    );
    assert_eq!(detail["before"]["all"][PRINCIPAL_ASK.key]["from"], "table");
    // 두 번 눌러도 한 번이다.
    assert_ne!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);

    // 시험 장치의 청소는 예행 줄을 지우지 않는다.
    harkroom_server::core::switch_trial::tick(&x.st, &[])
        .await
        .unwrap();
    assert_eq!(count(&x, "select count(*) from switch_canary").await, 1);
    x.run(
        "update switch_canary set expires_at = now() - interval '1 second'",
        &[],
    )
    .await;
    reload(&x.pool).await.unwrap();
    assert_eq!(read_for(&OWNER_ASK, Some(&x.second.id)), "off");
}

#[tokio::test]
async fn turning_on_and_off_follows_the_order() {
    let Some((x, m)) = world().await else { return };
    let stage = "HARKROOM_DECIDE_STAGE";
    assert_eq!(code(&x, &m, on(stage)).await, "needs_earlier_switch");
    assert_eq!(code(&x, &m, on("HARKROOM_WAIT_BASIS")).await, "not_listed");
    let memory = canary(&x, "HARKROOM_OWNER_MEMORY", 1);
    assert_eq!(code(&x, &m, memory).await, "canary_not_supported");

    let c = raise(&x, &m, canary(&x, OWNER_ASK.key, 2)).await;
    assert_eq!(press(&x, &x.a.1, &c, "approve_once").await.0, 200);
    let c = raise(&x, &m, on(OWNER_ASK.key)).await;
    assert_eq!(press(&x, &x.a.1, &c, "approve_once").await.0, 200);
    assert_eq!(read(&OWNER_ASK), "on");
    // 전체로 켜면 그 스위치의 예행 줄은 걷힌다.
    assert_eq!(count(&x, "select count(*) from switch_canary").await, 0);

    let off = json!({ "op": "off", "key": PRINCIPAL_ASK.key });
    assert_eq!(code(&x, &m, off).await, "dependents_on");
    let off = json!({ "op": "off", "key": PRINCIPAL_ASK.key, "withDependents": true });
    let c = raise(&x, &m, off).await;
    assert_eq!(press(&x, &x.a.1, &c, "approve_once").await.0, 200);
    assert_eq!((read(&OWNER_ASK), read(&PRINCIPAL_ASK)), ("off", "off"));
    // 줄을 지우지 않고 기본값을 적는다 — env 로 돌아가지 않는다.
    let kept = "select count(*) from switch_value where value = 'off' and scope = 'all'";
    assert_eq!(count(&x, kept).await, 2);
}

#[tokio::test]
async fn only_the_signed_in_workspace_owner_of_the_agent_can_press() {
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    // 에이전트 자신의 토큰. 사람의 토큰은 세션이 아니면 인증부터 안 된다.
    for (token, who) in [("sd-bot-pat", &x.bot.id), ("sd-pat", &x.a.0.id)] {
        x.run(
            "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')",
            &[&harkroom_server::auth::hash_token(token), who],
        )
        .await;
    }
    for who in [&x.b.1, &x.admin.1, &"Bearer sd-bot-pat".to_owned()] {
        assert_eq!(press(&x, who, &card, "approve_once").await.0, 403);
    }
    let by_pat = press(&x, "Bearer sd-pat", &card, "approve_once").await;
    assert_eq!(by_pat.0, 401);
    let role = "update account set role = $2 where id = $1::uuid";
    x.run(role, &[&x.a.0.id, "admin"]).await;
    assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 403);
    assert_eq!(code(&x, &m, on(OWNER_ASK.key)).await, "no_owner_to_ask");
    untouched(&x).await;
    // 역할이 돌아오면 같은 카드를 누를 수 있다.
    x.run(role, &[&x.a.0.id, "owner"]).await;
    assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);
}

#[tokio::test]
async fn an_agent_outside_the_list_cannot_ask() {
    let Some((x, _)) = world().await else { return };
    let m = x.say(&x.a, None, "@sd-second switch it").await;
    x.turn(&x.second, &m).await;
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, &x.second, &on(OWNER_ASK.key), op, Some(&m))
        .await
        .unwrap();
    assert!(out.contains("not_opener"), "{out}");
    // 도는 턴이 아니면 세우지 않는다.
    let out = handle(&x.st, &x.bot, &on(OWNER_ASK.key), op, Some(&m))
        .await
        .unwrap();
    assert!(out.contains("no_live_turn"), "{out}");
    untouched(&x).await;
}

#[tokio::test]
async fn a_change_after_the_card_closes_it() {
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    // 이어진 스위치 하나가 그 사이 켜졌다.
    set(&x, "HARKROOM_GRANT_PRINCIPAL", "on").await;
    let got = press(&x, &x.a.1, &card, "approve_once").await;
    assert_eq!(got, (409, "switch_changed".into()));
    assert_eq!(status(&x, &card).await, "obsolete");
    let refused = "select count(*) from audit_log where action = 'switch.refused' and detail->>'code' = 'switch_changed'";
    assert_eq!(count(&x, refused).await, 1);
    x.run(
        "delete from switch_value where key = $1",
        &["HARKROOM_GRANT_PRINCIPAL"],
    )
    .await;
    untouched(&x).await;
}

#[tokio::test]
async fn an_edited_card_changes_nothing() {
    for sql in [
        "update message set body = body || ' ' where id = $1::uuid",
        "update message set edited_at = now() where id = $1::uuid",
        "update message set meta = jsonb_set(meta::jsonb, '{ask,prompt}', '\"x\"') where id = $1::uuid",
    ] {
        let Some((x, m)) = world_once(sql).await else {
            return;
        };
        let card = raise(&x, &m, on(OWNER_ASK.key)).await;
        x.run(sql, &[&card]).await;
        let got = press(&x, &x.a.1, &card, "approve_once").await;
        assert_eq!(got, (409, "card_edited".into()), "{sql}");
        untouched(&x).await;
        ROOM.set(Some((x, m)));
    }
}

thread_local! {
    static ROOM: std::cell::Cell<Option<(World, String)>> = const { std::cell::Cell::new(None) };
}

/// 처음에는 새로 짓고, 그 뒤로는 앞의 것을 다시 쓴다.
async fn world_once(_: &str) -> Option<(World, String)> {
    match ROOM.take() {
        Some(w) => Some(w),
        None => world().await,
    }
}

/// 답하기 라우트 말고는 켤 길이 없다. 거절은 언제나 된다.
#[tokio::test]
async fn no_other_path_approves_the_card() {
    use harkroom_server::core::mcp::message_ask::SUPERSEDE_ASK_SQL;
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    // 거울: 원본을 켜지 못한다.
    let meta = json!({ "kind": "ask", "ask": { "options": [{ "id": "approve_once", "label": "x" }, { "id": "deny", "label": "y" }],
        "to": { "kind": "human" }, "mirrorOf": card } });
    let mirror: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'm', $3::jsonb, $4::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&x.bot.id)
    .bind(meta.to_string())
    .bind(&m)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let got = press(&x, &x.a.1, &mirror, "approve_once").await;
    assert_eq!(got.0, 409, "{got:?}");
    // 글 답과 보류.
    for (path, body) in [
        ("ask-answer", json!({ "text": "approve_once" })),
        ("ask-close", json!({ "reason": "held" })),
    ] {
        let path = format!("/channels/{}/messages/{card}/{path}", x.ch);
        let (s, b) = x.http(Method::POST, &path, &x.a.1, body).await;
        assert!(s >= 400, "{path} {s} {b}");
    }
    // 에이전트의 새 카드가 대신하지 못한다.
    let gone: Option<String> = sqlx::query_scalar(SUPERSEDE_ASK_SQL)
        .bind(&card)
        .bind(&mirror)
        .bind(&x.bot.id)
        .fetch_optional(&x.pool)
        .await
        .unwrap();
    assert_eq!(gone, None);
    untouched(&x).await;
    assert_eq!(status(&x, &card).await, "pending");

    assert_eq!(press(&x, &x.a.1, &card, "deny").await.0, 200);
    assert_eq!(status(&x, &card).await, "denied");
    untouched(&x).await;
    // 방금 거절한 같은 변경은 다시 세우지 않는다.
    assert_eq!(code(&x, &m, on(OWNER_ASK.key)).await, "denied");
}

#[tokio::test]
async fn an_open_trial_and_a_card_exclude_each_other() {
    let Some((x, m)) = world().await else { return };
    let mut conn = x.pool.acquire().await.unwrap();
    assert!(
        switch_card::manages(&mut conn, OWNER_ASK.key)
            .await
            .unwrap()
    );
    assert!(
        !switch_card::manages(&mut conn, "HARKROOM_WAIT_BASIS")
            .await
            .unwrap()
    );
    drop(conn);
    x.run(
        "insert into switch_trial(key, target, account_id, opened_by, channel_id, thread_root_id, deadline_at) \
         values ($1, 'on', $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour')",
        &[PRINCIPAL_ASK.key, &x.third.id, &x.bot.id, &x.ch, &m],
    )
    .await;
    assert_eq!(code(&x, &m, on(OWNER_ASK.key)).await, "trial_open");
}

/// 묶음·거울·글 승인이 함께 쓰는 승인 입구는 이 종류를 받지 않는다.
#[tokio::test]
async fn the_shared_approval_entry_refuses_this_kind() {
    use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
    use harkroom_server::core::decide_routes::{Taken, answer_bundle_approve};
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    let request: String = sqlx::query_scalar(
        "select id::text from permission_request where card_message_id = $1::uuid",
    )
    .bind(&card)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for option in ["approve", "approve_once"] {
        for (bundle, mirror) in [(None, None), (Some(&m), None), (None, Some(&m))] {
            let args = ApproveArgs {
                agent_id: &x.bot.id,
                request_id: &request,
                actor_id: &x.a.0.id,
                option,
                has_once: false,
                once: None,
                bundle_message_id: bundle.map(String::as_str),
                mirror_message_id: mirror.map(String::as_str),
                chat: None,
            };
            let out = decide_approve(&x.pool, args).await;
            assert!(
                matches!(
                    out,
                    Ok(ApproveOutcome::Refused {
                        code: "app_update_required",
                        ..
                    })
                ),
                "{out:?}"
            );
        }
    }
    let (st, auth) = (asks(&x, &x.pool), session(&x));
    let got = answer_bundle_approve(&st, &x.a.0, &auth, &m, &card, "approve_once", None).await;
    match got {
        Taken::Done(r) => assert_eq!(r.status(), 409),
        Taken::Hand => {}
    }
    untouched(&x).await;
    assert_eq!(status(&x, &card).await, "pending");
}

fn asks(x: &World, approve: &sqlx::PgPool) -> harkroom_server::core::ask::AskState {
    harkroom_server::core::ask::AskState {
        read: x.pool.clone(),
        write: x.pool.clone(),
        deny: Some(approve.clone()),
        approve: Some(approve.clone()),
        owner_notice: None,
    }
}

fn session(x: &World) -> harkroom_server::auth::Auth {
    harkroom_server::auth::Auth {
        account: Some(x.a.0.clone()),
        via: Some(harkroom_server::auth::Via::Session),
        ..Default::default()
    }
}

/// 읽기와 기동 때 보는 쓰기 권한만 가진 역할로 눌러도, 청한 에이전트를 깨우는 데까지 된다.
#[tokio::test]
async fn the_checked_privileges_are_enough_to_press() {
    use harkroom_server::core::decide_routes::Taken;
    let Some((x, m)) = world().await else { return };
    let first = raise(&x, &m, canary(&x, OWNER_ASK.key, 2)).await;
    let role = format!("sp_{}", std::process::id());
    let mut sql = vec![
        format!("create role {role} login password '{role}'"),
        format!("grant pg_read_all_data to {role}"),
    ];
    let (tables, sequences) = switch_card::needed();
    for (target, what) in tables {
        sql.push(match target.split_once('.') {
            Some((t, c)) => format!("grant {what} ({c}) on {t} to {role}"),
            None => format!("grant {what} on {target} to {role}"),
        });
    }
    for (seq, what) in sequences {
        sql.push(format!("grant {what} on sequence {seq} to {role}"));
    }
    for s in sql {
        sqlx::query(sqlx::AssertSqlSafe(s))
            .execute(&x.pool)
            .await
            .unwrap();
    }
    let opts = (*x.pool.connect_options()).clone();
    let narrow = sqlx::PgPool::connect_with(opts.username(&role).password(&role))
        .await
        .unwrap();
    let (st, auth) = (asks(&x, &narrow), session(&x));
    let press = async |card: &str| match switch_card::answer(
        &st,
        &x.a.0,
        &auth,
        card,
        "approve_once",
    )
    .await
    {
        Taken::Done(r) => r.status().as_u16(),
        Taken::Hand => 0,
    };
    assert_eq!(press(&first).await, 200);
    let woken = "select count(*) from wake where reason = 'ask_answered'";
    assert_eq!(count(&x, woken).await, 1);
    let second = raise(&x, &m, on(OWNER_ASK.key)).await;
    assert_eq!(press(&second).await, 200);
    assert_eq!(read(&OWNER_ASK), "on");
    // 낡은 카드를 닫는 길도.
    let stale = raise(&x, &m, on("HARKROOM_GRANT_PRINCIPAL")).await;
    set(&x, OWNER_ASK.key, "off").await;
    assert_eq!(press(&stale).await, 409);
    assert_eq!(status(&x, &stale).await, "obsolete");
    narrow.close().await;
    for s in [format!("drop owned by {role}"), format!("drop role {role}")] {
        sqlx::query(sqlx::AssertSqlSafe(s))
            .execute(&x.pool)
            .await
            .unwrap();
    }
}

/// 새 표를 읽을 권한이 없어도 있던 전체 줄은 전처럼 읽힌다.
#[tokio::test]
async fn a_role_without_the_new_table_reads_the_old_one() {
    let Some((x, _)) = world().await else { return };
    let role = format!("sw_{}", std::process::id());
    for sql in [
        format!("create role {role} login password '{role}'"),
        format!("grant select on switch_value to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&x.pool)
            .await
            .unwrap();
    }
    let opts = (*x.pool.connect_options()).clone();
    let narrow = sqlx::PgPool::connect_with(opts.username(&role).password(&role))
        .await
        .unwrap();
    assert!(canary_read());
    assert_eq!(reload(&narrow).await.unwrap(), 2);
    assert!(!canary_read() && !switch_card::open());
    assert_eq!((read(&PRINCIPAL_ASK), read(&OWNER_ASK)), ("on", "off"));
    narrow.close().await;
    for sql in [format!("drop owned by {role}"), format!("drop role {role}")] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&x.pool)
            .await
            .unwrap();
    }
}

/// 묶음에 담겨도 묶음의 승인 입구는 켜지 못한다. 카드에서 직접 누르는 길은 그대로다.
#[tokio::test]
async fn a_bundled_card_is_not_approved_from_the_bundle() {
    use harkroom_server::core::ask_bundle_add::{Added, Args, add};
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    let bundle: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) values ($1::uuid, $2::uuid, 'user', 'b', \
            '{\"kind\":\"askBundle\",\"askBundle\":{\"items\":[]}}', $3::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&x.bot.id)
    .bind(&m)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let args = Args {
        channel: &x.ch,
        thread_root: &m,
        bundle: Some(&bundle),
        roots: vec![&card],
    };
    let got = add(&x.pool, &x.pool, &x.bot, &args, None).await.unwrap();
    assert!(matches!(got, Added::Bundle(_)), "{got:?}");
    let base = format!("/channels/{}/messages/{bundle}/ask-bundle", x.ch);
    let answer = format!("{base}/answer");
    for option in ["approve_once", "approve", "__text__"] {
        let body = json!({ "rootId": card, "optionId": option });
        let (s, b) = x.http(Method::POST, &answer, &x.a.1, body).await;
        assert!(s >= 400, "{option} {s} {b}");
    }
    let all = format!("{base}/accept-recommended");
    x.http(Method::POST, &all, &x.a.1, json!({})).await;
    untouched(&x).await;
    assert_eq!(status(&x, &card).await, "pending");
    assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);
    assert_eq!(read(&OWNER_ASK), "on");
}

#[tokio::test]
async fn a_card_past_its_time_changes_nothing() {
    let Some((x, m)) = world().await else { return };
    let card = raise(&x, &m, on(OWNER_ASK.key)).await;
    x.run(
        "update permission_request set expires_at = now() - interval '1 second' where card_message_id = $1::uuid",
        &[&card],
    )
    .await;
    let got = press(&x, &x.a.1, &card, "approve_once").await;
    assert_eq!(got, (409, "request_expired".into()));
    untouched(&x).await;
    // 카드는 살아 있어도 예행의 끝이 지났으면 켜지 않고 카드를 닫는다.
    let card = raise(&x, &m, canary(&x, OWNER_ASK.key, 1)).await;
    x.run(
        "update switch_request set op = jsonb_set(op, '{until}', '1') \
          where request_id = (select id from permission_request where card_message_id = $1::uuid)",
        &[&card],
    )
    .await;
    let got = press(&x, &x.a.1, &card, "approve_once").await;
    assert_eq!(got, (409, "canary_over".into()));
    assert_eq!(status(&x, &card).await, "obsolete");
    untouched(&x).await;
}

#[tokio::test]
async fn waiting_cards_are_limited_but_turning_off_is_not() {
    let Some((x, m)) = world().await else { return };
    for key in [
        OWNER_ASK.key,
        "HARKROOM_OWNER_MEMORY",
        "HARKROOM_PRINCIPAL_READ",
        "HARKROOM_RELAY_OTHERS",
        "HARKROOM_GRANT_PRINCIPAL",
    ] {
        raise(&x, &m, on(key)).await;
    }
    let one_more = canary(&x, OWNER_ASK.key, 1);
    assert_eq!(code(&x, &m, one_more).await, "too_many_cards");
    let off = json!({ "op": "off", "key": PRINCIPAL_ASK.key });
    let card = raise(&x, &m, off).await;
    assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);
    assert_eq!(read(&PRINCIPAL_ASK), "off");
}

/// 순서로 묶인 스위치와 예행 중인 스위치는 시험을 열 수 없고, 아무 줄도 쓰지 않는다.
#[tokio::test]
async fn a_trial_cannot_open_on_a_switch_that_cards_manage() {
    use harkroom_server::core::switch_trial::{Refusal, SPECS, open};
    use harkroom_server::core::switches::find;
    let Some((x, m)) = world().await else { return };
    let free = "HARKROOM_WAIT_BASIS";
    let trial = async |key: &str| {
        let sw = find(key).unwrap();
        let (who, by) = (&x.third.id, &x.bot.id);
        open(&x.pool, sw, "on", &SPECS[0], who, by, &x.ch, &m, None)
            .await
            .unwrap()
            .map(|_| ())
    };
    assert_eq!(trial(OWNER_ASK.key).await, Err(Refusal::CardManaged));
    x.run(
        "insert into switch_canary(key, account_id, value, expires_at) values ($1, $2::uuid, 'on', now() + interval '1 hour')",
        &[free, &x.second.id],
    )
    .await;
    assert_eq!(trial(free).await, Err(Refusal::CardManaged));
    assert_eq!(count(&x, "select count(*) from switch_trial").await, 0);
    x.run("delete from switch_canary", &[]).await;
    assert_eq!(trial(free).await, Ok(()));
}

/// 장치가 꺼져 있으면 새 표를 아예 건드리지 않는다 — 표가 없어도 읽기·시험·답하기가 전과 같다.
#[tokio::test]
async fn with_the_device_off_the_new_tables_are_never_touched() {
    use harkroom_server::core::switch_trial::{SPECS, open};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    unsafe { std::env::remove_var("HARKROOM_SWITCH_CARD") };
    let x = build(&url).await;
    unsafe { std::env::set_var("HARKROOM_SWITCH_TRIAL_OPENERS", &x.bot.id) };
    switch_card::enable();
    set(&x, PRINCIPAL_ASK.key, "on").await;
    x.run("drop table switch_canary, switch_request", &[]).await;
    assert_eq!(reload(&x.pool).await.unwrap(), 1);
    assert!(!canary_read() && !switch_card::open());
    assert_eq!(read_for(&PRINCIPAL_ASK, Some(&x.second.id)), "on");
    assert_eq!(read(&PRINCIPAL_WAKE), "off");
    let m = x.say(&x.a, None, "@sd-bot switch it").await;
    x.turn(&x.bot, &m).await;
    assert_eq!(code(&x, &m, on(OWNER_ASK.key)).await, "switch_card_off");
    let (who, by) = (&x.third.id, &x.bot.id);
    let opened = open(
        &x.pool, &OWNER_ASK, "on", &SPECS[0], who, by, &x.ch, &m, None,
    );
    assert!(opened.await.unwrap().is_ok());
    // 보통 선택 카드의 답도 전처럼 된다.
    let meta = json!({ "kind": "ask", "ask": { "to": { "kind": "human" },
        "options": [{ "id": "approve_once", "label": "x" }, { "id": "b", "label": "y" }] } });
    let plain: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'm', $3::jsonb, $4::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&x.bot.id)
    .bind(meta.to_string())
    .bind(&m)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(press(&x, &x.a.1, &plain, "approve_once").await.0, 200);
}

/// 전용 길로만 허락하는 종류의 SQL 목록과 `is_kind` 가 같다 — 표가 받는 종류 전부로 견준다.
#[tokio::test]
async fn the_sql_list_matches_is_kind() {
    let Some((x, _)) = world().await else { return };
    let kinds: Vec<(String, bool)> = sqlx::query_as(concat!(
        "select k, k in ",
        harkroom_server::owner_card_kinds!(),
        " from (select (regexp_matches(pg_get_constraintdef(oid), '''([a-z_]+)''', 'g'))[1] as k \
            from pg_constraint where conname = 'permission_request_kind_check') s"
    ))
    .fetch_all(&x.pool)
    .await
    .unwrap();
    for want in ["tool", "merge", "setting", "switch"] {
        assert!(kinds.iter().any(|(k, _)| k == want), "{want} {kinds:?}");
    }
    for (kind, listed) in kinds {
        let is = harkroom_server::core::owner_ask::is_kind(&kind);
        assert_eq!(listed, is, "{kind}");
    }
}

/// 사람 A 가 스레드 `root` 에 글을 쓰고, 그 글로 카드를 정하는 데까지 간다. 글은 카드보다 뒤에 선다.
async fn said(x: &World, root: &str, body: &str) {
    use harkroom_server::core::chat_approval_apply::apply;
    use harkroom_server::core::chat_approval_pick::PostedMsg;
    let (id, seq, created_ms): (String, i64, i64) = sqlx::query_as(
        "insert into message(channel_id, author_id, kind, body, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', $3, $4::uuid) \
         returning id::text, seq, floor(extract(epoch from created_at) * 1000)::bigint",
    )
    .bind(&x.ch)
    .bind(&x.a.0.id)
    .bind(body)
    .bind(root)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let msg = PostedMsg {
        id,
        channel_id: x.ch.clone(),
        thread_root_id: Some(root.to_owned()),
        seq,
        created_ms,
    };
    apply(&asks(x, &x.pool), &x.st, &msg, body, &x.a.0.id).await;
}

/// 다른 권한 카드와 함께 열려 있으면 「승인」 글은 그 다른 카드만 정한다.
#[tokio::test]
async fn a_written_approval_picks_the_other_card() {
    let Some((x, m)) = world().await else { return };
    let ours = raise(&x, &m, on(OWNER_ASK.key)).await;
    let other: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'p', $3::jsonb, $4::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&x.bot.id)
    .bind(
        json!({ "kind": "ask", "permissionRequest": { "kind": "command" }, "ask": { "prompt": "p",
            "to": { "kind": "account", "accountId": x.a.0.id },
            "options": [{ "id": "approve_once", "label": "a" }, { "id": "deny", "label": "d" }] } })
        .to_string(),
    )
    .bind(&m)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at) \
         values ($1::uuid, 'command', 'kubectl --kubeconfig /k/config --context c1 get pods', 'r', $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour')",
        &[&x.bot.id, &x.ch, &m, &other],
    )
    .await;
    said(&x, &m, "승인").await;
    assert_eq!(status(&x, &other).await, "granted");
    assert_eq!(status(&x, &ours).await, "pending");
    // 스위치 카드만 남았으면 글로는 아무것도 정해지지 않는다.
    said(&x, &m, "승인").await;
    assert_eq!(status(&x, &ours).await, "pending");
    untouched(&x).await;
}

/// 카드 글을 지웠거나 카드가 닫혔으면 같은 변경을 다시 청할 때 새 카드가 선다. 켜기와 끄기 둘 다 그렇다.
#[tokio::test]
async fn a_deleted_or_closed_card_no_longer_waits() {
    let Some((x, m)) = world().await else { return };
    let off = json!({ "op": "off", "key": PRINCIPAL_ASK.key });
    for change in [on(OWNER_ASK.key), off] {
        let mut card = raise(&x, &m, change.clone()).await;
        for gone in [
            "update message set deleted_at = now() where id = $1::uuid",
            "update message set meta = jsonb_set(meta::jsonb, '{ask,closedAt}', '\"2027-01-01T00:00:00.000Z\"') where id = $1::uuid",
        ] {
            let again = call(&x, &m, change.clone()).await;
            assert_eq!(again["alreadyWaiting"], true, "{again}");
            x.run(gone, &[&card]).await;
            let next = call(&x, &m, change.clone()).await;
            assert_ne!(next["alreadyWaiting"], true, "{next}");
            let new = next["cardMessageId"].as_str().unwrap().to_owned();
            assert_ne!(new, card);
            card = new;
        }
        assert_eq!(
            count(&x, "select count(*) from switch_value where value = 'on'").await,
            2
        );
        assert_eq!(press(&x, &x.a.1, &card, "approve_once").await.0, 200);
        x.run("delete from switch_value where key = $1", &[OWNER_ASK.key])
            .await;
    }
}

/// 스레드 `root` 에 선 권한 카드 하나 — 머지가 거절된 카드이거나 도구 카드다.
async fn permission(x: &World, root: &str, kind: &str) -> String {
    let head = "a".repeat(40);
    let merge = kind == "merge";
    let (target, options, once) = if merge {
        (
            "repo:o/r",
            json!([{ "id": "deny", "label": "d" }]),
            json!({ "number": 7, "headSha": head, "reason": "not_granted" }),
        )
    } else {
        (
            "Bash(git log:*)",
            json!([{ "id": "approve_new_mandate", "label": "w" }, { "id": "deny", "label": "d" }]),
            Value::Null,
        )
    };
    let meta = json!({ "kind": "ask", "permissionRequest": { "kind": kind, "once": once },
        "ask": { "prompt": "p", "to": { "kind": "account", "accountId": x.a.0.id }, "options": options } });
    let card: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'p', $3::jsonb, $4::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&x.bot.id)
    .bind(meta.to_string())
    .bind(root)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let denial: Option<String> = if merge {
        sqlx::query_scalar(
            "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
             values ($1::uuid, $2, 7, $3, $4::uuid, $5::uuid, gen_random_uuid(), now() + interval '1 hour', 'not_granted') returning id::text",
        )
        .bind(&x.bot.id)
        .bind(target)
        .bind(&head)
        .bind(&x.ch)
        .bind(root)
        .fetch_optional(&x.pool)
        .await
        .unwrap()
    } else {
        None
    };
    assert_eq!(denial.is_some(), merge);
    x.run(
        "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, denial_id, expires_at) \
         values ($1::uuid, $2, $3, 'r', $4::uuid, $5::uuid, $6::uuid, nullif($7, '')::uuid, now() + interval '1 hour')",
        &[&x.bot.id, kind, target, &x.ch, root, &card, &denial.unwrap_or_default()],
    )
    .await;
    card
}

/// 머지 카드와 도구 카드를 함께 링크한 글은 쓴 말이 닿는 카드만 정하고, 나머지는 기다리게 둔다.
#[tokio::test]
async fn a_written_answer_to_mixed_cards_decides_what_it_names() {
    let Some((x, m)) = world().await else { return };
    {
        use harkroom_server::core::{decide_approve, decide_merge_once};
        assert!(decide_merge_once::check_merge_once_core(&x.pool).await);
        assert!(decide_approve::check_mandate_core(&x.pool).await);
        assert!(decide_approve::approve_pool(&x.pool).await.is_some());
    }
    const WAITS: &str = "pending";
    for (body, merge_want, tool_want) in [
        ("{m} {t} 둘 다 승인", "approved_once", "granted"),
        ("{t} {m} 이번만 승인", "approved_once", WAITS),
        ("{m} {t} 머지해", "approved_once", WAITS),
        ("{t} {m} 머지만 승인", "approved_once", WAITS),
        ("{m} {t} 이 PR 승인", WAITS, WAITS),
        ("{m} {t} 커밋만 승인", WAITS, WAITS),
        ("{m} {t} 커밋만 배포하고 승인", WAITS, WAITS),
        ("{m} {t} 카드는 건너뛰고 첫 거 승인", WAITS, WAITS),
        ("{m} {t} 하나만 승인", WAITS, WAITS),
        ("{m}는 됐고 {t} 승인", WAITS, WAITS),
        ("{m} {t} 둘 다 거절", "denied", "denied"),
    ] {
        let merge = permission(&x, &m, "merge").await;
        let tool = permission(&x, &m, "tool").await;
        let link = |id: &str| format!("harkroom://message/{id}");
        let text = body
            .replace("{m}", &link(&merge))
            .replace("{t}", &link(&tool));
        said(&x, &m, &text).await;
        let got = (status(&x, &merge).await, status(&x, &tool).await);
        assert_eq!(
            (got.0.as_str(), got.1.as_str()),
            (merge_want, tool_want),
            "{body}"
        );
        // 같은 규칙의 카드가 다음 글에 섞이지 않게 닫는다.
        x.run(
            "update permission_request set status = 'denied' where status = 'pending' and agent_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
        x.run("update merge_denial set obsoleted_at = now() where used_at is null and agent_id = $1::uuid", &[&x.bot.id])
            .await;
    }
}
