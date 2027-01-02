//! 설정을 맡은 에이전트의 자동화 만들기·고치기·켜고 끄기를 실제 Postgres 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::auth::{Account, AuthPools};
use harkroom_server::core::automation_patch::{self, PatchState};
use harkroom_server::core::mcp::settings::{CHANGE, GET, enable, handle};
use harkroom_server::core::{automation_speaker, automation_work, setting_card};
use harkroom_server::loops::automation::{Delivered, deliver_one};
use serde_json::{Value, json};
use setting_world::{World, build};
use std::sync::Arc;

mod common;
mod setting_world;

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    enable();
    setting_card::enable();
    automation_speaker::enable();
    automation_speaker::enable_sweep();
    automation_work::enable();
    Some(build(&url).await)
}

async fn tool(x: &World, who: &Account, name: &str, cause: &str, args: Value) -> Value {
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, None, who, name, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn change(x: &World, cause: &str, one: Value) -> Value {
    tool(x, &x.bot, CHANGE, cause, json!({ "changes": [one] })).await
}

fn code(v: &Value) -> &str {
    v["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("not refused: {v}"))
}

async fn text(x: &World, sql: &'static str, id: &str) -> Option<String> {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

/// 자동화 한 줄의 전부 — 거절된 뒤에 그대로인지 견준다.
async fn row(x: &World, id: &str) -> String {
    text(
        x,
        "select a::text from automation a where id = $1::uuid",
        id,
    )
    .await
    .unwrap()
}

/// 사람이 앱에서 만든, 켜진 자동화와 그 자동화의 살아 있는 위임장.
async fn own(x: &World, owner: &Account, body: &str) -> String {
    let id: String = sqlx::query_scalar(
        "insert into automation(owner_id, channel_id, name, body, trigger, mandate_session_at, ingress_enabled_at) \
         values ($1::uuid, $2::uuid, 'nightly', $3, '{\"kind\":\"webhook\"}', now(), now()) returning id::text",
    )
    .bind(&owner.id)
    .bind(&x.ch)
    .bind(body)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into mandate(owner_account_id, delegator_account_id, automation_id, channel_id, created_at, last_activity_at) \
         values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, now(), now())",
        &[&owner.id, &id, &x.ch],
    )
    .await;
    id
}

async fn edit(x: &World, id: &str) -> String {
    sqlx::query_scalar(
        "insert into automation_edit(automation_id, proposed_by, name) values ($1::uuid, $2::uuid, 'proposed') returning id::text",
    )
    .bind(id)
    .bind(&x.second.id)
    .fetch_one(&x.pool)
    .await
    .unwrap()
}

/// 회차 하나를 넣고 보낸다 — 선 글.
async fn fire(x: &World, id: &str) -> Delivered {
    x.run(
        "insert into automation_run(automation_id, event_key, trigger_kind, payload) \
         values ($1::uuid, gen_random_uuid()::text, 'schedule', '{\"vars\":{}}')",
        &[id],
    )
    .await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    deliver_one(&x.pool, &x.st, &mut vec![], now).await.unwrap()
}

async fn sent(x: &World, id: &str) -> String {
    match fire(x, id).await {
        Delivered::Sent(m) => m,
        other => panic!("not sent: {other:?}"),
    }
}

/// 글쓴이와, 그 글이 깨운 에이전트들.
async fn woke(x: &World, message: &str) -> (String, Vec<String>) {
    let author = text(
        x,
        "select author_id::text from message where id = $1::uuid",
        message,
    )
    .await
    .unwrap();
    let mut who: Vec<String> = sqlx::query_scalar(
        "select account_id::text from wake where message_id = $1::uuid and origin = 'automation'",
    )
    .bind(message)
    .fetch_all(&x.pool)
    .await
    .unwrap();
    who.sort();
    (author, who)
}

/// 사람의 고치기·제안 승인 줄.
async fn patches(x: &World) -> String {
    let app = automation_patch::routes(
        PatchState {
            read: x.pool.clone(),
            write: x.pool.clone(),
        },
        AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    format!("http://{}", common::serve(app.router).await)
}

async fn send(base: &str, m: Method, path: &str, token: &str, body: Value) -> u16 {
    let headers = [
        ("authorization", token),
        ("content-type", "application/json"),
    ];
    let (s, _, _) = common::send(base, m, path, &headers, &body.to_string()).await;
    s.as_u16()
}

fn create(x: &World, body: &str) -> Value {
    json!({ "op": "automation.create", "name": "morning", "body": body, "channelId": x.ch,
            "trigger": { "kind": "schedule", "freq": "daily", "time": "09:00", "tz": "UTC" } })
}

const SPEAKER: &str = "select speaker_id::text from automation where id = $1::uuid";
const VOUCHED: &str = "select mandate_session_at::text from automation where id = $1::uuid";
const MANDATE: &str = "select string_agg(coalesce(end_reason, 'live'), ',') from mandate where automation_id = $1::uuid";

#[tokio::test]
async fn a_created_automation_speaks_as_the_agent_and_wakes_others() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let got = change(&x, &m, create(&x, "@sd-second and @sd-bot look")).await;
    assert_eq!(got["ok"], true, "{got}");
    let id = got["applied"][0]["automationId"].as_str().unwrap();
    let owner = text(
        &x,
        "select owner_id::text from automation where id = $1::uuid and enabled and next_at is not null",
        id,
    )
    .await;
    assert_eq!(owner.as_ref(), Some(&x.a.0.id));
    assert_eq!(text(&x, SPEAKER, id).await.as_ref(), Some(&x.bot.id));
    assert_eq!(text(&x, VOUCHED, id).await, None);
    let said = text(
        &x,
        "select body from message where thread_root_id = $1::uuid and kind = 'system'",
        &m,
    )
    .await;
    assert_eq!(said.unwrap(), "설정 1건을 바꿨습니다: morning");

    // 다른 에이전트도, 글쓴이 자신도 깨운다. 부르는 권한은 주인의 것이다.
    x.run(
        "update agent_config set invoke_scope = 'owner' where owner_account_id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    let post = sent(&x, id).await;
    let (author, who) = woke(&x, &post).await;
    let mut both = vec![x.bot.id.clone(), x.second.id.clone()];
    both.sort();
    assert_eq!((author, who), (x.bot.id.clone(), both));
    let quiet = text(
        &x,
        "select (select count(*) from team_delegation d where d.message_id = $1::uuid)::text || '/' || \
           (select count(*) from automation_work w where w.source_message_id = $1::uuid and w.requester_account_id <> w.assignee_account_id)::text",
        &post,
    )
    .await;
    assert_eq!(quiet.unwrap(), "0/2");

    // 그 글로 깬 턴에는 위임장이 없고, 설정을 바로 바꾸지 못한다.
    x.turn(&x.bot, &post).await;
    x.turn(&x.second, &post).await;
    assert_eq!(text(&x, MANDATE, id).await, None);
    let got = change(
        &x,
        &post,
        json!({ "op": "automation.update", "automationId": id, "enabled": false }),
    )
    .await;
    assert_eq!(
        (code(&got), &got["error"]["why"]),
        ("needs_approval", &json!("not_asked"))
    );
    assert!(got["error"]["cardMessageId"].is_string(), "{got}");
    let work = text(
        &x,
        "select string_agg(coalesce(auth_work_id::text, '-'), ',') from wake where message_id = $1::uuid",
        &post,
    )
    .await;
    assert_eq!(work.unwrap(), "-,-");
}

#[tokio::test]
async fn the_owners_rights_decide_whom_the_post_may_call() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run(
        "update agent_config set invoke_scope = 'owner' where account_id = $1::uuid",
        &[&x.foreign.id],
    )
    .await;
    let got = change(&x, &m, create(&x, "@sd-foreign @sd-second look")).await;
    let id = got["applied"][0]["automationId"].as_str().unwrap();
    let post = sent(&x, id).await;
    assert_eq!(woke(&x, &post).await.1, std::slice::from_ref(&x.second.id));
}

#[tokio::test]
async fn a_direct_edit_is_not_the_owners_approval() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = own(&x, &x.a.0, "@sd-second old").await;
    let proposal = edit(&x, &id).await;
    let got = change(
        &x,
        &m,
        json!({ "op": "automation.update", "automationId": id, "body": "@sd-second new" }),
    )
    .await;
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(
        got["applied"][0]["fields"],
        json!({ "body": { "before": "@sd-second old", "after": "@sd-second new" } })
    );
    assert_eq!(text(&x, SPEAKER, &id).await.as_ref(), Some(&x.bot.id));
    assert_eq!(text(&x, VOUCHED, &id).await, None);
    let print = "select approved_print from automation where id = $1::uuid";
    assert_eq!(text(&x, print, &id).await, None);
    assert_eq!(text(&x, MANDATE, &id).await.unwrap(), "automation_changed");
    // 기다리던 제안은 사라졌고, 옛 화면의 승인은 듣지 않는다.
    let base = patches(&x).await;
    let path = format!("/automations/{id}/edits/{proposal}/approve");
    let before = row(&x, &id).await;
    assert_eq!(
        send(&base, Method::POST, &path, &x.a.1, json!({})).await,
        409
    );
    assert_eq!(row(&x, &id).await, before);

    // 시각만 고친 저장은 본문을 승인한 것이 아니다.
    let path = format!("/automations/{id}");
    let trigger =
        json!({ "trigger": { "kind": "schedule", "freq": "daily", "time": "10:00", "tz": "UTC" } });
    assert_eq!(
        send(&base, Method::PATCH, &path, &x.a.1, trigger).await,
        200
    );
    assert_eq!(text(&x, SPEAKER, &id).await.as_ref(), Some(&x.bot.id));
    assert_eq!(text(&x, VOUCHED, &id).await, None);
    // 본문을 저장하면 주인의 글이 된다.
    let whole = json!({ "body": "@sd-second mine" });
    assert_eq!(send(&base, Method::PATCH, &path, &x.a.1, whole).await, 200);
    assert_eq!(text(&x, SPEAKER, &id).await, None);
    assert!(text(&x, VOUCHED, &id).await.is_some());
    let post = sent(&x, &id).await;
    assert_eq!(
        woke(&x, &post).await,
        (x.a.0.id.clone(), vec![x.second.id.clone()])
    );
}

#[tokio::test]
async fn switching_off_and_on_ends_the_mandate_and_keeps_the_text_its_owners() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = own(&x, &x.a.0, "@sd-second old").await;
    let flip = |on: bool| json!({ "op": "automation.update", "automationId": id, "enabled": on });
    assert_eq!(change(&x, &m, flip(false)).await["ok"], true);
    assert_eq!(text(&x, MANDATE, &id).await.unwrap(), "automation_off");
    assert_eq!(code(&change(&x, &m, flip(false)).await), "no_change");
    assert_eq!(change(&x, &m, flip(true)).await["ok"], true);
    assert_eq!(text(&x, SPEAKER, &id).await, None);
    assert_eq!(text(&x, VOUCHED, &id).await, None);
    // 다시 켜졌어도 그 글로 깬 턴에 새 위임장이 서지 않는다.
    let post = sent(&x, &id).await;
    x.turn(&x.second, &post).await;
    assert_eq!(text(&x, MANDATE, &id).await.unwrap(), "automation_off");
}

#[tokio::test]
async fn who_may_not_change_an_automation() {
    let Some(x) = world().await else { return };
    let mine = own(&x, &x.a.0, "hi").await;
    let theirs = own(&x, &x.b.0, "hi").await;
    let edit = |id: &str| json!({ "op": "automation.update", "automationId": id, "body": "x" });
    let (one, two) = (row(&x, &mine).await, row(&x, &theirs).await);
    // 지정 전.
    let m = x.say(&x.a, None, "@sd-bot tidy up").await;
    x.turn(&x.bot, &m).await;
    assert_eq!(code(&change(&x, &m, edit(&mine)).await), "not_delegate");
    assert_eq!(code(&change(&x, &m, create(&x, "x")).await), "not_delegate");
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(code(&change(&x, &m, edit(&theirs)).await), "grantor_cannot");
    // 승인을 기다리는 제안을 켜서 승인을 건너뛰지 못한다.
    x.run(
        "update automation set approved_at = null, enabled = false where id = $1::uuid",
        &[&mine],
    )
    .await;
    let on = json!({ "op": "automation.update", "automationId": mine, "enabled": true });
    assert_eq!(code(&change(&x, &m, on).await), "not_approved");
    x.run(
        "update automation set approved_at = created_at, enabled = true where id = $1::uuid",
        &[&mine],
    )
    .await;
    // 예약으로 깬 턴은 카드.
    let later = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &later).await;
    assert_eq!(
        code(&change(&x, &later, edit(&mine)).await),
        "needs_approval"
    );
    // 스위치가 꺼지면 아무것도 바뀌지 않는다.
    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_SETTING_CHANGE', 'all', $1)",
        &["off"],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    assert_eq!(
        code(&change(&x, &m, edit(&mine)).await),
        "setting_change_off"
    );
    x.run(
        "delete from switch_value where key = $1",
        &["HARKROOM_SETTING_CHANGE"],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    // 거둔 뒤.
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(code(&change(&x, &m, edit(&mine)).await), "not_delegate");
    assert_eq!(row(&x, &theirs).await, two);
    let body = |s: &str| s.contains(",hi,");
    assert!(body(&one) && body(&row(&x, &mine).await));
}

#[tokio::test]
async fn a_delete_waits_for_a_card_and_the_card_covers_the_whole_automation() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = own(&x, &x.a.0, "@sd-second old").await;
    edit(&x, &id).await;
    let del = json!({ "op": "automation.delete", "automationId": id });
    let raise = |v: Value| {
        assert_eq!(code(&v), "needs_approval", "{v}");
        v["error"]["cardMessageId"].as_str().unwrap().to_owned()
    };
    let card = raise(change(&x, &m, del.clone()).await);
    let path = format!("/setting-approvals/{card}");
    let (s, view) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(view["changes"][0]["action"], "automation.deleted");
    assert_eq!(view["changes"][0]["automationId"], json!(id));
    // 카드가 선 뒤 다른 칸이 바뀌면 그 카드는 듣지 않는다.
    x.run(
        "update automation set body = 'other' where id = $1::uuid",
        &[&id],
    )
    .await;
    let approve = format!("{path}/approve");
    let digest = json!({ "digest": view["digest"] });
    let (s, got) = x.http(Method::POST, &approve, &x.a.1, digest).await;
    assert_eq!(
        (s, &got["error"]["code"]),
        (409, &json!("settings_changed")),
        "{got}"
    );

    let card = raise(change(&x, &m, del).await);
    let path = format!("/setting-approvals/{card}");
    let (_, view) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    let digest = json!({ "digest": view["digest"] });
    let (s, got) = x
        .http(Method::POST, &format!("{path}/approve"), &x.a.1, digest)
        .await;
    assert_eq!(s, 200, "{got}");
    let gone =
        "select (deleted_at is not null and not enabled)::text from automation where id = $1::uuid";
    assert_eq!(text(&x, gone, &id).await.unwrap(), "true");
    assert_eq!(text(&x, MANDATE, &id).await.unwrap(), "automation_off");
    let said = text(
        &x,
        "select body from message where thread_root_id = $1::uuid and kind = 'system' and meta ? 'settingChange'",
        &m,
    )
    .await;
    assert_eq!(said.unwrap(), "자동화를 지웠습니다: nightly");
}

#[tokio::test]
async fn an_approved_body_speaks_as_the_owner_without_opening_a_mandate() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let later = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &later).await;
    let got = change(&x, &later, create(&x, "@sd-second look")).await;
    let card = got["error"]["cardMessageId"].as_str().unwrap();
    let path = format!("/setting-approvals/{card}");
    let (_, view) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    let digest = json!({ "digest": view["digest"] });
    let (s, got) = x
        .http(Method::POST, &format!("{path}/approve"), &x.a.1, digest)
        .await;
    assert_eq!(s, 200, "{got}");
    let id = text(
        &x,
        "select id::text from automation where owner_id = $1::uuid",
        &x.a.0.id,
    )
    .await
    .unwrap();
    assert_eq!(text(&x, SPEAKER, &id).await, None);
    assert_eq!(text(&x, VOUCHED, &id).await, None);
}

#[tokio::test]
async fn a_post_the_agent_wrote_opens_no_mandate_after_the_owner_saves() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let got = change(&x, &m, create(&x, "@sd-second look")).await;
    let id = got["applied"][0]["automationId"].as_str().unwrap();
    let early = sent(&x, id).await;
    // 그 글로 턴이 뜨기 전에 주인이 앱에서 본문을 저장한다.
    let base = patches(&x).await;
    let path = format!("/automations/{id}");
    let whole = json!({ "body": "@sd-second mine" });
    assert_eq!(send(&base, Method::PATCH, &path, &x.a.1, whole).await, 200);
    assert!(text(&x, VOUCHED, id).await.is_some());
    x.turn(&x.second, &early).await;
    assert_eq!(text(&x, MANDATE, id).await, None);
}

#[tokio::test]
async fn approving_a_folded_edit_keeps_the_agents_name_on_the_agents_text() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let written = change(&x, &m, create(&x, "@sd-second one\ntwo\nthree")).await;
    let agents = written["applied"][0]["automationId"].as_str().unwrap();
    let owners = own(&x, &x.a.0, "@sd-second one\ntwo\nthree").await;
    let later = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &later).await;
    for (id, says_mine, speaker) in [
        (agents, Value::Null, Some(&x.bot.id)),
        (owners.as_str(), json!(true), None),
    ] {
        let ask = json!({ "op": "automation.update", "automationId": id, "body": "@sd-second one\n2\nthree" });
        let got = change(&x, &later, ask).await;
        assert_eq!(code(&got), "needs_approval", "{got}");
        let card = got["error"]["cardMessageId"].as_str().unwrap();
        let path = format!("/setting-approvals/{card}");
        let (_, view) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
        assert_eq!(view["changes"][0]["speaksAsOwner"], says_mine, "{view}");
        let digest = json!({ "digest": view["digest"] });
        let (s, got) = x
            .http(Method::POST, &format!("{path}/approve"), &x.a.1, digest)
            .await;
        assert_eq!(s, 200, "{got}");
        assert_eq!(text(&x, SPEAKER, id).await.as_ref(), speaker);
        assert_eq!(text(&x, VOUCHED, id).await, None);
    }
}

#[tokio::test]
async fn a_speaker_that_is_gone_stops_the_automation() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let got = change(&x, &m, create(&x, "hello")).await;
    let id = got["applied"][0]["automationId"].as_str().unwrap();
    x.run(
        "update agent_config set owner_account_id = $1::uuid where account_id = $2::uuid",
        &[&x.b.0.id, &x.bot.id],
    )
    .await;
    assert_eq!(
        fire(&x, id).await,
        Delivered::Failed("speaker_not_yours".into())
    );
    let why = "select paused_reason from automation where id = $1::uuid and not enabled";
    assert_eq!(
        text(&x, why, id).await.unwrap(),
        "post_refused:speaker_not_yours"
    );
}

#[tokio::test]
async fn the_list_shows_only_the_grantors_automations() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = own(&x, &x.a.0, "hi").await;
    let theirs = own(&x, &x.b.0, "hi").await;
    let got = tool(&x, &x.bot, GET, &m, json!({ "automations": true })).await;
    let list = got["automations"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{got}");
    assert_eq!(list[0]["automationId"], json!(id));
    assert!(list[0].get("body").is_none());
    let one = tool(&x, &x.bot, GET, &m, json!({ "automationId": id })).await;
    assert_eq!(one["automations"][0]["body"], "hi");
    let none = tool(&x, &x.bot, GET, &m, json!({ "automationId": theirs })).await;
    assert_eq!(code(&none), "not_found");
}

/// 되풀이된 실패로 부르는 자동화까지 켠 [`world`].
async fn repeating() -> Option<World> {
    // 시험 하나가 프로세스 하나다(nextest) — env 를 나눠 쓰지 않는다.
    unsafe { std::env::set_var("HARKROOM_FAILURE_REPEAT", "on") };
    harkroom_server::core::failure_call::enable();
    world().await
}

/// `owner` 의 자동화를 에이전트 `speaker` 의 이름으로 내보낸다 — 선 글. `root` 가 있으면 그 스레드에 이어 쓴다.
async fn spoken(
    x: &World,
    owner: &Account,
    speaker: &Account,
    body: &str,
    root: Option<&str>,
) -> String {
    let id = own(x, owner, body).await;
    x.run(
        "update automation set speaker_id = $2::uuid, enabled = true, approved_at = now(), \
                trigger = jsonb_build_object('kind', 'failure', 'channelIds', jsonb_build_array(channel_id::text)) \
          where id = $1::uuid",
        &[&id, &speaker.id],
    )
    .await;
    let Some(root) = root else {
        return sent(x, &id).await;
    };
    x.run(
        "insert into failure_incident(automation_id, cause, calls, first_at, last_at, reached_at, hits, thread_root_id) \
         values ($1::uuid, 'again', true, now(), now(), now(), 3, $2::uuid)",
        &[&id, root],
    )
    .await;
    x.run(
        "with m as (insert into message(channel_id, author_id, kind, body) values ($1::uuid, $2::uuid, 'user', 'failed') returning id) \
         insert into failure_hit(message_id, channel_id, thread_root_id, cause, calls, at) \
         select m.id, $1::uuid, m.id, 'again', true, now() from m",
        &[&x.ch, &speaker.id],
    )
    .await;
    x.run(
        "insert into automation_run(automation_id, event_key, trigger_kind, payload) \
         values ($1::uuid, 'again', 'failure', '{\"vars\":{},\"failure\":{\"cause\":\"again\",\"round\":1}}')",
        &[&id],
    )
    .await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let m = match deliver_one(&x.pool, &x.st, &mut vec![], now).await.unwrap() {
        Delivered::Sent(m) => m,
        other => panic!(
            "not sent: {other:?} {:?}",
            text(
                x,
                "select error from automation_run where automation_id = $1::uuid",
                &id
            )
            .await
        ),
    };
    let at =
        "select author_id::text || ' ' || thread_root_id::text from message where id = $1::uuid";
    assert_eq!(
        text(x, at, &m).await.unwrap(),
        format!("{} {root}", speaker.id)
    );
    m
}

/// 대기 중인 소식을 지금 보낸다.
async fn flush(x: &World) {
    x.run(
        "update team_delegation_item set update_pending_at = now() - interval '2 minutes' \
          where update_pending_message_id is not null",
        &[],
    )
    .await;
    harkroom_server::loops::delegation_deadline::sweep(&x.pool, true)
        .await
        .unwrap();
}

/// 글 `$1` 이 낸 깨움 — `<받는 이>:<사유>:<일>`.
async fn wakes(x: &World, message: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select account_id::text || ':' || reason || ':' || coalesce(auth_work_id::text, '-') \
           from wake where message_id = $1::uuid order by 1",
    )
    .bind(message)
    .fetch_all(&x.pool)
    .await
    .unwrap()
}

/// 자동화의 글은 담당의 이름으로 서도 맡긴 일의 소식이나 답이 아니다. 담당이 스스로 쓴 글은 그대로 위임자에게 간다.
#[tokio::test]
async fn an_automation_post_is_not_the_delegates_answer() {
    let Some(x) = repeating().await else { return };
    let mut wrong = Vec::new();
    for (owner, speaker) in [(&x.b.0, &x.foreign), (&x.a.0, &x.second)] {
        for expect in ["report", "reply"] {
            let name = format!("{} {expect}", owner.handle);
            let head = x.say(&x.a, None, "@sd-bot hand it over").await;
            x.turn(&x.bot, &head).await;
            let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "please", "to": [speaker.handle], "expect": expect });
            let out = harkroom_server::core::mcp::msg_post::answer_call(
                &x.st,
                &x.bot,
                &args,
                Some(&head),
                None,
                true,
                true,
            )
            .await
            .unwrap();
            assert!(!out.contains("isError\":true"), "{out}");
            let call = "select d.message_id::text from team_delegation d where d.thread_root_id = $1::uuid";
            let call = text(&x, call, &head).await.unwrap();
            let work = "select k.id::text from auth_work k where k.source_message_id = $1::uuid and k.parent_id is null";
            let work = text(&x, work, &head).await.unwrap();
            let state = "select coalesce(i.outcome, 'open') || ':' || (i.update_pending_message_id is not null)::text \
                           from team_delegation d join team_delegation_item i on i.delegation_id = d.id where d.thread_root_id = $1::uuid";

            let auto = spoken(&x, owner, speaker, "look again", Some(&head)).await;
            let got = text(&x, state, &head).await.unwrap();
            flush(&x).await;
            let woke = wakes(&x, &auto).await;
            if got != "open:false" || !woke.is_empty() {
                wrong.push(format!("{name}: {got} {woke:?} (asked: {work})"));
                continue;
            }

            // 담당이 그 일을 하는 턴에서 쓴 글.
            x.turn(speaker, &call).await;
            let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "half way" });
            let out = harkroom_server::core::mcp::msg_post::answer(
                &x.st,
                speaker,
                &args,
                Some(&call),
                None,
                true,
            )
            .await
            .unwrap();
            assert!(!out.contains("isError\":true"), "{out}");
            flush(&x).await;
            let told = "select count(*)::text from wake w where w.reason in ('delegation_update', 'delegation_done') \
                          and w.auth_work_id = $1::uuid";
            assert_eq!(text(&x, told, &work).await.unwrap(), "1", "{name}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// 목적 다시 알림은 그 스레드에서 에이전트를 깨운 자동화를 그 주인이 깨운 것으로 센다.
#[tokio::test]
async fn a_reminder_counts_an_automation_as_its_owner() {
    use harkroom_server::core::wake_origin::{Reminder, recalled};
    let Some(x) = world().await else { return };
    let mut got = Vec::new();
    for (owner, speaker) in [
        (&x.a.0, Some(&x.second)),
        (&x.b.0, Some(&x.foreign)),
        (&x.a.0, None),
        (&x.b.0, None),
    ] {
        let top = match speaker {
            Some(s) => spoken(&x, owner, s, "@sd-bot look", None).await,
            None => sent(&x, &own(&x, owner, "@sd-bot look").await).await,
        };
        assert_eq!(wakes(&x, &top).await, [format!("{}:mention:-", x.bot.id)]);
        let goal = x.say(&x.a, Some(&top), "@sd-bot go on").await;
        x.turn(&x.bot, &goal).await;
        let mut c = x.pool.acquire().await.unwrap();
        let work = recalled(&mut c, &x.bot.id, &top, Reminder::Sweep, Some(&goal), None).await;
        got.push((owner.handle.clone(), speaker.is_some(), work.is_some()));
    }
    let want = [
        ("sd-a", true, true),
        ("sd-b", true, false),
        ("sd-a", false, true),
        ("sd-b", false, false),
    ];
    assert_eq!(got, want.map(|(o, s, w)| (o.to_owned(), s, w)));
}

/// 도는 턴의 스레드에 선 자동화의 글은 그 주인의 말로 센다.
#[tokio::test]
async fn a_running_turn_counts_an_automation_as_its_owner() {
    let Some(x) = repeating().await else { return };
    let mut got = Vec::new();
    for (owner, speaker) in [(&x.a.0, &x.second), (&x.b.0, &x.foreign)] {
        let m = x.ready().await;
        assert_eq!(setting_world::card(&x.plain(&m).await), None);
        spoken(&x, owner, speaker, "look again", Some(&m)).await;
        got.push(setting_world::card(&x.plain(&m).await));
    }
    use harkroom_server::core::setting_judge::CardWhy;
    assert_eq!(got, [None, Some(CardWhy::OthersSpoke)]);
}
