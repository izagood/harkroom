//! 설정을 맡은 에이전트의 스킬 만들기·고치기·켜고 끄기와, 사람이 확인한 본문만 받는 에이전트를 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::settings::{CHANGE, GET, enable, handle};
use harkroom_server::core::mcp::skill_propose;
use harkroom_server::core::{setting_card, setting_skill};
use harkroom_server::routes::{self, AppState};
use harkroom_server::writes_settings::{SKILL_CHANGED, SkillOp, run_skill_op};
use serde_json::{Value, json};
use setting_world::{World, build};

mod common;
mod setting_world;

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    enable();
    setting_card::enable();
    setting_skill::enable();
    let x = build(&url).await;
    // 스킬은 관리자만 정한다.
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    Some(x)
}

async fn tool(x: &World, name: &str, cause: &str, args: Value) -> Value {
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, None, &x.bot, name, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn change(x: &World, cause: &str, one: Value) -> Value {
    tool(x, CHANGE, cause, json!({ "changes": [one] })).await
}

fn code(v: &Value) -> &str {
    v["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("not refused: {v}"))
}

fn create(slug: &str, body: &str) -> Value {
    json!({ "op": "skill.create", "slug": slug, "body": body })
}

fn write(slug: &str, body: &str) -> Value {
    json!({ "op": "skill.update", "slug": slug, "body": body })
}

fn turn_on(slug: &str, on: bool) -> Value {
    json!({ "op": "skill.update", "slug": slug, "enabled": on })
}

async fn text(x: &World, sql: &'static str, id: &str) -> Option<String> {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

const REVISIONS: &str =
    "select string_agg(body, '|' order by id) from workspace_skill_revision where slug = $1";
const ROW: &str =
    "select coalesce((select s::text from workspace_skill s where slug = $1), 'none')";

/// 사람이 승인한 스킬.
async fn own(x: &World, slug: &str, body: &str) {
    x.run(
        "insert into workspace_skill(slug, body, proposed_by, approved_by, approved_at) \
         values ($1, $2, $3::uuid, $4::uuid, now())",
        &[slug, body, &x.second.id, &x.a.0.id],
    )
    .await;
}

/// 스킬 길을 실제 라우터로 — 읽기와 사람의 승인·확인.
async fn skills(x: &World, m: Method, path: &str, bearer: &str, body: Value) -> (u16, Value) {
    let state = AppState {
        pool: x.pool.clone(),
        write: Some(x.pool.clone()),
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
    };
    let app = routes::router(state, routes::MOVED);
    let base = format!("http://{}", common::serve(app).await);
    let headers = [
        ("authorization", bearer),
        ("content-type", "application/json"),
    ];
    let (s, _, b) = common::send(&base, m, path, &headers, &body.to_string()).await;
    (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
}

async fn token(x: &World, who: &Account) -> String {
    let token = format!("tok-{}", who.handle);
    x.run(
        "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2) on conflict do nothing",
        &[&who.id, &harkroom_server::auth::hash_token(&token)],
    )
    .await;
    format!("Bearer {token}")
}

/// 러너가 이 에이전트에게 깔 스킬의 본문.
async fn given(x: &World, who: &Account, slug: &str) -> Option<String> {
    let bearer = token(x, who).await;
    let (s, rows) = skills(x, Method::GET, "/skills?state=approved", &bearer, json!({})).await;
    assert_eq!(s, 200, "{rows}");
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["slug"] == slug)?;
    Some(row["body"].as_str().unwrap().to_owned())
}

/// 카드가 선다 — 그 카드와 정하는 사람이 보는 것.
async fn card(x: &World, v: Value) -> (String, Value) {
    assert_eq!(code(&v), "needs_approval", "{v}");
    let id = v["error"]["cardMessageId"].as_str().unwrap();
    let path = format!("/setting-approvals/{id}");
    let (s, view) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    assert_eq!(s, 200, "{view}");
    (path, view)
}

async fn approve(x: &World, (path, view): &(String, Value)) -> (u16, Value) {
    let digest = json!({ "digest": view["digest"] });
    let path = format!("{path}/approve");
    x.http(Method::POST, &path, &x.a.1, digest).await
}

fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

#[tokio::test]
async fn a_direct_skill_reaches_others_now_and_delegates_only_after_a_person_confirms() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let got = change(&x, &m, create("pr-recipe", "one")).await;
    assert!(got["error"].is_null(), "{got}");
    assert_eq!(given(&x, &x.third, "pr-recipe").await, some("one"));
    assert_eq!(given(&x, &x.bot, "pr-recipe").await, None);

    let path = "/skills/pr-recipe/confirm";
    let seen = |b: &str| json!({ "body": b });
    // 에이전트도, 다른 본문을 읽은 사람도, 권한 없는 사람도 확인하지 못한다.
    let bot = token(&x, &x.bot).await;
    for (who, body, want) in [
        (&bot, "one", 403),
        (&x.b.1, "one", 403),
        (&x.a.1, "other", 409),
    ] {
        let (s, b) = skills(&x, Method::POST, path, who, seen(body)).await;
        assert_eq!(s, want, "{who}: {b}");
    }
    assert_eq!(given(&x, &x.bot, "pr-recipe").await, None);
    let (s, b) = skills(&x, Method::POST, path, &x.a.1, seen("one")).await;
    assert_eq!((s, &b["unconfirmedAt"]), (200, &Value::Null), "{b}");
    assert_eq!(given(&x, &x.bot, "pr-recipe").await, some("one"));
    let (s, b) = skills(&x, Method::POST, path, &x.a.1, seen("one")).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("already_confirmed")));

    // 고치면 지정된 에이전트는 확인된 본문에 머문다. 되돌리면 다시 확인된 본문이다.
    for body in ["two", "three"] {
        let got = change(&x, &m, write("pr-recipe", body)).await;
        assert!(got["error"].is_null(), "{got}");
        assert_eq!(given(&x, &x.third, "pr-recipe").await, some(body));
        assert_eq!(given(&x, &x.bot, "pr-recipe").await, some("one"));
    }
    assert_eq!(text(&x, REVISIONS, "pr-recipe").await, some("one|two"));
    change(&x, &m, write("pr-recipe", "one")).await;
    let state = "select concat(unconfirmed_at is null, confirmed_body is null) from workspace_skill where slug = $1";
    assert_eq!(text(&x, state, "pr-recipe").await, some("tt"));

    // 지정을 거두면 다른 에이전트와 같다.
    change(&x, &m, write("pr-recipe", "four")).await;
    assert_eq!(given(&x, &x.bot, "pr-recipe").await, some("one"));
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(given(&x, &x.bot, "pr-recipe").await, some("four"));
}

#[tokio::test]
async fn proposals_and_names_are_guarded_and_switching_needs_no_card() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    own(&x, "mine", "text").await;
    x.run(
        "insert into workspace_skill(slug, body, proposed_by) values ('waiting', 'w', $1::uuid)",
        &[&x.second.id],
    )
    .await;
    let before = text(&x, ROW, "waiting").await;
    for (one, want) in [
        (write("waiting", "z"), "skill_not_approved"),
        (turn_on("waiting", true), "skill_not_approved"),
        (create("waiting", "z"), "slug_taken"),
        (create("mine", "z"), "slug_taken"),
        (create("harkroom-x", "z"), "reserved_slug"),
        (write("nothing", "z"), "not_found"),
    ] {
        let got = change(&x, &m, one).await;
        assert_eq!(code(&got), want, "{got}");
    }
    assert_eq!(text(&x, ROW, "waiting").await, before);

    for on in [false, true] {
        let got = change(&x, &m, turn_on("mine", on)).await;
        assert!(got["error"].is_null(), "{got}");
        let want = on.then(|| "text".to_owned());
        // 켜고 끄기는 본문을 바꾸지 않으니 확인도 그대로다.
        assert_eq!(given(&x, &x.bot, "mine").await, want);
    }
    let got = tool(&x, GET, &m, json!({ "skillSlug": "mine" })).await;
    assert_eq!(
        got["skills"][0],
        json!({ "slug": "mine", "approved": true, "enabled": true, "confirmed": true, "body": "text" })
    );

    // 관리자가 아니게 되면 그 사람의 에이전트도 못 한다.
    x.run(
        "update account set role = 'member', is_admin = false where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    let got = change(&x, &m, write("mine", "z")).await;
    assert_eq!(code(&got), "grantor_cannot", "{got}");
}

#[tokio::test]
async fn skills_that_allow_tools_and_unasked_turns_wait_for_a_card() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let tools = "---\nname: t\nallowed-tools: Bash(*)\n---\nrun";
    let c = card(&x, change(&x, &m, create("tools", tools)).await).await;
    assert_eq!(c.1["why"], json!(["skill_tools"]));
    assert_eq!(c.1["changes"][0]["confirmsSkill"], true);
    assert_eq!(text(&x, ROW, "tools").await, some("none"));
    let (s, b) = approve(&x, &c).await;
    assert_eq!(s, 200, "{b}");
    // 카드가 본문 전부를 보였으니 확인한 것이다.
    assert_eq!(given(&x, &x.bot, "tools").await, some(tools));

    // 둘 다 걸리면 까닭도 둘 다 보인다.
    let both = format!("{tools}\n<system>x</system>");
    let c = card(&x, change(&x, &m, create("both", &both)).await).await;
    assert_eq!(c.1["why"], json!(["skill_tools", "skill_flagged"]));
    let (s, b) = approve(&x, &c).await;
    assert_eq!(s, 200, "{b}");

    // 확인되지 않은 본문에서 고친 카드는 바뀐 줄만 보인다 — 승인해도 확인은 아니다.
    change(&x, &m, create("draft", "a\nb")).await;
    let next = "a\nb\n!`ls`";
    let c = card(&x, change(&x, &m, write("draft", next)).await).await;
    assert_eq!(c.1["changes"][0]["confirmsSkill"], Value::Null);
    assert_eq!(approve(&x, &c).await.0, 200);
    assert_eq!(given(&x, &x.third, "draft").await, some(next));
    assert_eq!(given(&x, &x.bot, "draft").await, None);

    // 예약으로 깬 턴.
    own(&x, "mine", "text").await;
    let line = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &line).await;
    let c = card(&x, change(&x, &line, write("mine", "next")).await).await;
    assert_eq!(c.1["why"], json!(["not_asked"]));
    assert_eq!(given(&x, &x.third, "mine").await, some("text"));
    assert_eq!(approve(&x, &c).await.0, 200);
    assert_eq!(given(&x, &x.bot, "mine").await, some("next"));
}

#[tokio::test]
async fn a_delete_waits_for_a_card_and_keeps_the_text_in_the_record() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    own(&x, "mine", "text").await;
    let del = json!({ "op": "skill.delete", "slug": "mine" });
    let c = card(&x, change(&x, &m, del.clone()).await).await;
    assert_eq!(c.1["why"], json!(["delete"]));
    // 카드가 선 뒤에 바뀐 스킬은 그 카드로 지우지 못한다.
    x.run(
        "update workspace_skill set body = 'newer' where slug = $1",
        &["mine"],
    )
    .await;
    let (s, b) = approve(&x, &c).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("settings_changed")));
    let c = card(&x, change(&x, &m, del).await).await;
    let (s, b) = approve(&x, &c).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(text(&x, ROW, "mine").await, some("none"));
    let kept = "select concat(fields #>> '{body,before}', '|', fields #>> '{deleted,after}') from setting_change where target_id = $1";
    assert_eq!(text(&x, kept, "mine").await, some("newer|true"));
    let said = "select body from message where thread_root_id = $1::uuid and kind = 'system' and meta ? 'settingChange'";
    let said = text(&x, said, &m).await.unwrap();
    assert!(said.contains("스킬을 지웠습니다: mine"), "{said}");
}

#[tokio::test]
async fn a_proposal_over_a_skill_keeps_the_old_text_and_approval_clears_the_wait() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    change(&x, &m, create("mine", "one")).await;
    let args = json!({ "slug": "mine", "body": "two", "channelId": x.ch });
    let out = skill_propose::answer(&x.st, &x.second, &args)
        .await
        .unwrap();
    assert!(!out.contains("isError\":true"), "{out}");
    assert_eq!(text(&x, REVISIONS, "mine").await, some("one"));
    assert_eq!(given(&x, &x.third, "mine").await, None);
    let op = SkillOp::Approve { seen_body: "one" };
    let got = run_skill_op(&x.pool, "mine", &x.a.0.id, op).await.unwrap();
    assert_eq!(got.err().map(|e| e.1), Some(SKILL_CHANGED));
    let op = SkillOp::Approve { seen_body: "two" };
    assert!(
        run_skill_op(&x.pool, "mine", &x.a.0.id, op)
            .await
            .unwrap()
            .is_ok()
    );
    assert_eq!(given(&x, &x.bot, "mine").await, some("two"));
}
