//! 설정 변경 기록 읽기와 적힌 값 가리기를 실제 스키마와 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::core::mcp::settings::{CHANGE, enable, handle};
use harkroom_server::core::{automation_speaker, setting_card, setting_log, setting_skill};
use serde_json::{Value, json};
use setting_world::{World, build};

mod common;
mod setting_world;

const VALUE: &str = "plain-looking-value-1";

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    enable();
    setting_card::enable();
    setting_skill::enable();
    setting_log::enable();
    let x = build(&url).await;
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    Some(x)
}

async fn change(x: &World, cause: &str, changes: Value) -> Value {
    let (op, args) = (Some(x.operator.as_str()), json!({ "changes": changes }));
    let out = handle(&x.st, None, &x.bot, CHANGE, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn applied(x: &World, cause: &str, changes: Value) {
    let got = change(x, cause, changes).await;
    assert_eq!(got["ok"], true, "{got}");
}

async fn waiting(x: &World, cause: &str, changes: Value) -> String {
    let got = change(x, cause, changes).await;
    let card = got["error"]["cardMessageId"].as_str();
    card.unwrap_or_else(|| panic!("no card: {got}")).to_owned()
}

async fn log(x: &World, who: &str, query: &str) -> Value {
    let path = format!("/setting-changes{query}");
    let (s, v) = x.http(Method::GET, &path, who, json!({})).await;
    assert_eq!(s, 200, "{v}");
    v
}

async fn withhold(x: &World, who: &str, value: &str, apply: bool) -> (u16, Value) {
    let body = json!({ "value": value, "apply": apply });
    x.http(Method::POST, "/setting-changes/withhold", who, body)
        .await
}

async fn show(x: &World, card: &str) -> Value {
    let path = format!("/setting-approvals/{card}");
    let (s, v) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    assert_eq!(s, 200, "{v}");
    v
}

async fn approve(x: &World, card: &str) -> (u16, Value) {
    let digest = json!({ "digest": show(x, card).await["digest"] });
    let path = format!("/setting-approvals/{card}/approve");
    x.http(Method::POST, &path, &x.a.1, digest).await
}

/// 기록·카드·스킬의 이전 판과 확인된 본문·감사에 남은 글 전부.
async fn kept(x: &World) -> String {
    sqlx::query_scalar(
        "select concat_ws(' ', (select string_agg(s::text, ' ') from setting_change s), (select string_agg(r::text, ' ') from setting_request r), \
            (select string_agg(v::text, ' ') from workspace_skill_revision v), (select string_agg(k.confirmed_body, ' ') from workspace_skill k), \
            (select string_agg(l::text, ' ') from audit_log l))",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn only_the_person_who_let_the_agent_sees_the_record() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    for i in 0..31 {
        applied(
            &x,
            &m,
            json!([{ "op": "update", "agentId": x.second.id, "instructions": format!("v{i}") }]),
        )
        .await;
    }
    applied(
        &x,
        &m,
        json!([{ "op": "skill.create", "slug": "mine", "body": "one" }]),
    )
    .await;
    let first = log(&x, &x.a.1, "").await;
    assert_eq!(first["changes"].as_array().unwrap().len(), 30);
    let top = &first["changes"][0];
    assert_eq!(
        (&top["kind"], &top["targetName"], &top["how"]),
        (&json!("skill"), &json!("mine"), &json!("direct"))
    );
    assert_eq!(top["threadRootId"], json!(m));
    assert_eq!(first["counts"], json!({ "agent": 31, "skill": 1 }));
    assert_eq!(first["agents"][&x.bot.id]["last7Days"], 32);
    let next = first["next"].as_str().unwrap();
    let rest = log(&x, &x.a.1, &format!("?before={next}")).await;
    assert_eq!(rest["next"], Value::Null);
    let last = rest["changes"].as_array().unwrap();
    assert_eq!(last.len(), 2);
    assert_eq!(last[1]["fields"]["instructions"]["after"], "v0");
    assert_eq!(last[1]["targetName"], "sd-second");

    let batch = top["batchId"].as_str().unwrap();
    for (q, n) in [
        (format!("?batchId={batch}"), 1),
        ("?kind=skill".into(), 1),
        ("?kind=automation".into(), 0),
        (format!("?agentId={}", x.second.id), 0),
    ] {
        let got = log(&x, &x.a.1, &q).await;
        assert_eq!(got["changes"].as_array().unwrap().len(), n, "{q}");
    }
    // 관리자에게도 남의 기록은 없다.
    for who in [&x.b.1, &x.admin.1] {
        let got = log(&x, who, "").await;
        assert_eq!((&got["changes"], &got["counts"]), (&json!([]), &json!({})));
        let got = log(&x, who, &format!("?batchId={batch}")).await;
        assert_eq!(got["changes"], json!([]));
    }
    x.run(
        "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)",
        &[&x.bot.id, &harkroom_server::auth::hash_token("pat-bot")],
    )
    .await;
    for (path, method) in [
        ("/setting-changes", Method::GET),
        ("/setting-changes/withhold", Method::POST),
    ] {
        let body = json!({ "value": VALUE, "apply": true });
        let (s, b) = x.http(method, path, "Bearer pat-bot", body).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("human_session_required"))
        );
    }
    let (s, _) = x
        .http(Method::GET, "/setting-changes?kind=x", &x.a.1, json!({}))
        .await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn a_written_value_is_withheld_everywhere_the_person_can_see() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let with = format!("log in with {VALUE}");
    let edit = |t: &str| json!([{ "op": "update", "agentId": x.second.id, "instructions": t, "displayName": "Second" }]);
    applied(&x, &m, edit(&with)).await;
    x.run(
        "insert into workspace_skill(slug, body, proposed_by, approved_by, approved_at) values ('mine', $1, $2::uuid, $3::uuid, now())",
        &[&with, &x.second.id, &x.a.0.id],
    )
    .await;
    applied(
        &x,
        &m,
        json!([{ "op": "skill.update", "slug": "mine", "body": "clean" }]),
    )
    .await;
    let own = |t: &str| json!([{ "op": "update", "agentId": x.bot.id, "instructions": t }]);
    let done = waiting(&x, &m, own(&with)).await;
    assert_eq!(approve(&x, &done).await.0, 200);
    let open = waiting(&x, &m, own(&format!("{VALUE} again"))).await;
    let clean = waiting(&x, &m, json!([{ "op": "delete", "agentId": x.third.id }])).await;

    // 찾기만 하면 아무것도 바뀌지 않는다.
    let before = kept(&x).await;
    let want = json!({ "applied": false, "changes": 3, "cards": 2, "waitingCards": 1, "skillVersions": 1, "confirmedSkills": 1 });
    assert_eq!(
        withhold(&x, &x.a.1, VALUE, false).await,
        (200, want.clone())
    );
    assert_eq!(kept(&x).await, before);
    let (s, b) = withhold(&x, &x.a.1, "short", true).await;
    assert_eq!((s, &b["error"]["code"]), (400, &json!("value_too_short")));
    // 볼 수 없는 사람에게는 찾아지지 않고 가려지지도 않는다.
    let (_, got) = withhold(&x, &x.b.1, VALUE, true).await;
    assert_eq!(
        (&got["changes"], &got["applied"]),
        (&json!(0), &json!(false))
    );
    assert_eq!(kept(&x).await, before);

    let (s, got) = withhold(&x, &x.a.1, VALUE, true).await;
    let mut all = want;
    all["applied"] = json!(true);
    assert_eq!((s, got), (200, all));
    let left = kept(&x).await;
    assert!(!left.contains(VALUE), "{left}");
    assert!(left.contains("setting_record.withheld") && left.contains("Second"));
    let rows = log(&x, &x.a.1, "?kind=agent").await;
    let gone = json!({ "withheld": true, "by": x.a.0.id });
    assert_eq!(rows["changes"][1]["fields"]["instructions"], gone);

    // 가린 카드는 닫혔고 다른 카드는 그대로 승인된다.
    let (s, b) = approve(&x, &open).await;
    assert_eq!(s, 409, "{b}");
    assert_eq!(approve(&x, &clean).await.0, 200);
    let (_, again) = withhold(&x, &x.a.1, VALUE, false).await;
    assert_eq!((&again["changes"], &again["cards"]), (&json!(0), &json!(0)));
}

#[tokio::test]
async fn a_card_that_edits_the_same_thing_twice_can_be_approved() {
    let Some(x) = world().await else { return };
    automation_speaker::enable();
    automation_speaker::enable_sweep();
    let m = x.ready().await;
    x.run(
        "insert into workspace_skill(slug, body, proposed_by, approved_by, approved_at) values ('mine', 'one', $1::uuid, $2::uuid, now())",
        &[&x.second.id, &x.a.0.id],
    )
    .await;
    let line = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &line).await;
    let two = |b: &str| json!({ "op": "skill.update", "slug": "mine", "body": b });
    let card = waiting(&x, &line, json!([two("two"), two("three")])).await;
    let (s, b) = approve(&x, &card).await;
    assert_eq!(s, 200, "{b}");
    let made =
        "select concat(body, unconfirmed_at is null) from workspace_skill where slug = 'mine'";
    let got: String = sqlx::query_scalar(made).fetch_one(&x.pool).await.unwrap();
    assert_eq!(got, "threet");

    let id: String = sqlx::query_scalar(
        "insert into automation(owner_id, channel_id, name, body, trigger, mandate_session_at) \
         values ($1::uuid, $2::uuid, 'nightly', 'a', '{\"kind\":\"webhook\"}', now()) returning id::text",
    )
    .bind(&x.a.0.id)
    .bind(&x.ch)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let edit = |b: &str| json!({ "op": "automation.update", "automationId": id, "body": b });
    let card = waiting(&x, &line, json!([edit("b"), edit("c")])).await;
    let (s, b) = approve(&x, &card).await;
    assert_eq!(s, 200, "{b}");
    let sql = "select body from automation where id = $1::uuid";
    let got: String = sqlx::query_scalar(sql)
        .bind(&id)
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(got, "c");
}
