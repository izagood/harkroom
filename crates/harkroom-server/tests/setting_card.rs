//! 설정 변경의 승인 카드(328)를 실제 스키마와 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::auth::Account;
use harkroom_server::core::leak_guard::LeakGuard;
use harkroom_server::core::mcp::settings::{CHANGE, enable, handle};
use harkroom_server::core::setting_card;
use serde_json::{Value, json};
use setting_world::{World, agent_edits, build, hand_over, keys, secret};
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
    Some(build(&url).await)
}

async fn change(x: &World, cause: &str, changes: Value) -> Value {
    guarded(x, None, cause, changes).await
}

async fn guarded(x: &World, guard: Option<Arc<LeakGuard>>, cause: &str, changes: Value) -> Value {
    let (op, args) = (Some(x.operator.as_str()), json!({ "changes": changes }));
    let out = handle(&x.st, guard, &x.bot, CHANGE, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// 카드를 세우고 그 글 id 를 준다.
async fn raise(x: &World, cause: &str, change_: Value) -> String {
    let got = change(x, cause, json!([change_])).await;
    assert_eq!(got["error"]["code"], "needs_approval", "{got}");
    got["error"]["cardMessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("no card: {got}"))
        .to_owned()
}

/// 자기 지시문 — 언제나 카드로 간다.
fn own(x: &World, text: &str) -> Value {
    json!({ "op": "update", "agentId": x.bot.id, "instructions": text })
}

fn delete(agent: &Account) -> Value {
    json!({ "op": "delete", "agentId": agent.id })
}

async fn show(x: &World, who: &str, card: &str) -> (u16, Value) {
    let path = format!("/setting-approvals/{card}");
    x.http(Method::GET, &path, who, json!({})).await
}

async fn press(x: &World, who: &str, card: &str, digest: &str) -> (u16, String) {
    let path = format!("/setting-approvals/{card}/approve");
    let (s, b) = x
        .http(Method::POST, &path, who, json!({ "digest": digest }))
        .await;
    let code = b["error"]["code"].as_str().unwrap_or_default().to_owned();
    (s, code)
}

/// 지정한 사람이 카드를 열어 보고 승인한다.
async fn approve(x: &World, card: &str) -> (u16, String) {
    let (s, v) = show(x, &x.a.1, card).await;
    assert_eq!(s, 200, "{v}");
    press(x, &x.a.1, card, v["digest"].as_str().unwrap()).await
}

async fn answer(x: &World, who: &str, card: &str, option: &str) -> u16 {
    let path = format!("/channels/{}/messages/{card}/ask-answer", x.ch);
    x.http(Method::POST, &path, who, json!({ "optionId": option }))
        .await
        .0
}

async fn one(x: &World, sql: &'static str, arg: &str) -> String {
    sqlx::query_scalar::<_, Option<String>>(sql)
        .bind(arg)
        .fetch_one(&x.pool)
        .await
        .unwrap()
        .unwrap_or_default()
}

async fn text(x: &World, agent: &Account) -> String {
    let sql = "select instructions from agent_config where account_id = $1::uuid";
    one(x, sql, &agent.id).await
}

async fn status(x: &World, card: &str) -> String {
    let sql = "select status from permission_request where card_message_id = $1::uuid";
    one(x, sql, card).await
}

async fn records(x: &World) -> i64 {
    sqlx::query_scalar("select count(*) from setting_change")
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn approving_applies_once_and_says_so() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "be brief")).await;
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
    // 같은 부름은 같은 카드를 가리킨다.
    assert_eq!(raise(&x, &m, own(&x, "be brief")).await, card);

    let (s, v) = show(&x, &x.a.1, &card).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["why"], json!(["self_change"]));
    assert_eq!(v["changes"][0]["name"], "sd-bot");
    assert_eq!(
        v["changes"][0]["fields"]["instructions"],
        json!({ "before": "", "after": "be brief" })
    );
    // 가리지 않은 값으로 만든 해시는 요청 줄 밖에 남기지 않는다.
    let left = "select (select string_agg(p::text, ' ') from permission_request p) || (select string_agg(a::text, ' ') from audit_log a) \
                where $1 <> ''";
    assert!(
        !one(&x, left, &card)
            .await
            .contains(v["digest"].as_str().unwrap())
    );
    // 채널의 누구나 읽는 글에는 값이 없다.
    let seen = one(
        &x,
        "select body || meta::text from message where id = $1::uuid",
        &card,
    )
    .await;
    assert!(!seen.contains("be brief"), "{seen}");

    // 나란히 눌러도 한 번만 적용된다.
    let digest = v["digest"].as_str().unwrap();
    let (p, q) = tokio::join!(
        press(&x, &x.a.1, &card, digest),
        press(&x, &x.a.1, &card, digest)
    );
    let mut codes = [p.0, q.0];
    codes.sort_unstable();
    assert_eq!(codes, [200, 409], "{p:?} {q:?}");
    assert_eq!(press(&x, &x.a.1, &card, digest).await.0, 409);
    assert_eq!(text(&x, &x.bot).await, "be brief");
    assert_eq!(status(&x, &card).await, "granted");
    let rows: Vec<(String, Option<String>, String)> =
        sqlx::query_as("select how, decided_by::text, cause_message_id::text from setting_change")
            .fetch_all(&x.pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [("approved".into(), Some(x.a.0.id.clone()), m.clone())]
    );
    let said = one(
        &x,
        "select string_agg(body, '|') from message where thread_root_id = $1::uuid and kind = 'system' and meta ? 'settingChange'",
        &m,
    )
    .await;
    assert_eq!(said, "설정 1건을 바꿨습니다: sd-bot");
    // 카드의 답이 에이전트를 깨운다.
    let meta = one(
        &x,
        "select meta::text from message where id = $1::uuid",
        &card,
    )
    .await;
    let meta: Value = serde_json::from_str(&meta).unwrap();
    assert_eq!(meta["ask"]["answeredWith"], "approve_once", "{meta}");
}

#[tokio::test]
async fn denying_changes_nothing() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "no")).await;
    assert_eq!(answer(&x, &x.a.1, &card, "deny").await, 200);
    assert_eq!(status(&x, &card).await, "denied");
    let (_, v) = show(&x, &x.a.1, &card).await;
    let digest = v["digest"].as_str().unwrap();
    assert_eq!(press(&x, &x.a.1, &card, digest).await.0, 409);
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
    // 방금 거절한 것을 다시 묻지 않는다.
    let again = change(&x, &m, json!([own(&x, "no")])).await;
    assert_eq!(again["error"]["code"], "denied", "{again}");
}

#[tokio::test]
async fn only_the_person_who_chose_the_agent_can_approve_and_only_here() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "mine")).await;
    let (_, v) = show(&x, &x.a.1, &card).await;
    let digest = v["digest"].as_str().unwrap();
    // 에이전트의 토큰, 그리고 지정한 사람 자신의 토큰(로그인 세션이 아니다).
    let mut tokens = vec![x.b.1.clone(), x.admin.1.clone()];
    for (t, who) in [
        ("sd-pat-bot", &x.bot),
        ("sd-pat-second", &x.second),
        ("sd-pat-a", &x.a.0),
    ] {
        sqlx::query("insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)")
            .bind(&who.id)
            .bind(harkroom_server::auth::hash_token(t))
            .execute(&x.pool)
            .await
            .unwrap();
        tokens.push(format!("Bearer {t}"));
    }
    for t in &tokens {
        // 턴 밖의 에이전트 토큰은 문 앞에서(401), 나머지는 이 길이(403) 막는다.
        assert!([401, 403].contains(&show(&x, t, &card).await.0));
        assert!([401, 403].contains(&press(&x, t, &card, digest).await.0));
    }
    // 버튼 답 길은 누구의 것도 승인이 아니다.
    tokens.push(x.a.1.clone());
    for t in &tokens {
        assert_ne!(answer(&x, t, &card, "approve_once").await, 200);
    }
    // 보지 않은 내용은 승인하지 못한다.
    assert_eq!(
        press(&x, &x.a.1, &card, "other").await,
        (409, "content_changed".into())
    );
    assert_eq!(status(&x, &card).await, "pending");
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
    assert_eq!(approve(&x, &card).await.0, 200);
}

#[tokio::test]
async fn taking_the_delegation_back_closes_its_cards() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "late")).await;
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(status(&x, &card).await, "obsolete");
    // 다시 맡겨도 옛 카드는 살아나지 않는다.
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(approve(&x, &card).await.0, 409);
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
}

#[tokio::test]
async fn a_new_owner_closes_the_cards_of_the_old_choice() {
    let Some(x) = world().await else { return };
    for who in [&x.a.0.id, &x.b.0.id] {
        let sql = "update account set role = 'admin', is_admin = true where id = $1::uuid";
        x.run(sql, &[who]).await;
    }
    let base = agent_edits(&x).await;
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "late")).await;
    // 같은 소유자를 다시 보내는 것은 바꾸기가 아니다.
    assert_eq!(hand_over(&x, &base, &x.a.1, &x.a.0.id).await, 200);
    assert_eq!(status(&x, &card).await, "pending");
    assert_eq!(hand_over(&x, &base, &x.a.1, &x.b.0.id).await, 200);
    assert_eq!(status(&x, &card).await, "obsolete");
    let shown = "select meta->'permissionRequest'->>'status' from message where id = $1::uuid";
    assert_eq!(one(&x, shown, &card).await, "obsolete");
    // 소유자가 돌아와 다시 맡겨도 옛 카드는 살아나지 않는다.
    assert_eq!(hand_over(&x, &base, &x.b.1, &x.a.0.id).await, 200);
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(approve(&x, &card).await.0, 409);
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
}

#[tokio::test]
async fn what_changed_after_the_card_is_not_overwritten() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    // 값이 바뀌었다.
    let card = raise(&x, &m, own(&x, "from the card")).await;
    let set = "update agent_config set instructions = $2 where account_id = $1::uuid";
    x.run(set, &[&x.bot.id, "by hand"]).await;
    assert_eq!(
        approve(&x, &card).await,
        (409, "settings_changed".to_owned())
    );
    assert_eq!(text(&x, &x.bot).await, "by hand");
    assert_eq!(status(&x, &card).await, "obsolete");

    // 대상이 사라졌다.
    let card = raise(&x, &m, delete(&x.third)).await;
    x.run(
        "update account set deleted_at = now() where id = $1::uuid",
        &[&x.third.id],
    )
    .await;
    assert_eq!(approve(&x, &card).await.0, 409);
    assert_eq!(status(&x, &card).await, "obsolete");

    // 지정한 사람이 더는 그 에이전트의 주인이 아니다.
    let card = raise(&x, &m, delete(&x.second)).await;
    let own_sql = "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid";
    x.run(own_sql, &[&x.second.id, &x.b.0.id]).await;
    assert_eq!(approve(&x, &card).await.0, 409);
    let alive = "select (deleted_at is null)::text from account where id = $1::uuid";
    assert_eq!(one(&x, alive, &x.second.id).await, "true");
    assert_eq!(records(&x).await, 0);
}

async fn switch(x: &World, value: &str) {
    let sql = "insert into switch_value (key, scope, value) values ('HARKROOM_SETTING_CHANGE', 'all', $1) \
               on conflict (key, scope) do update set value = excluded.value";
    x.run(sql, &[value]).await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_expired_card_and_a_closed_switch_apply_nothing() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "x")).await;
    switch(&x, "off").await;
    assert_eq!(
        approve(&x, &card).await,
        (409, "setting_change_off".to_owned())
    );
    assert_eq!(status(&x, &card).await, "pending");
    switch(&x, "on").await;
    x.run(
        "update permission_request set expires_at = now() - interval '1 second' where card_message_id = $1::uuid",
        &[&card],
    )
    .await;
    assert_eq!(
        approve(&x, &card).await,
        (409, "request_expired".to_owned())
    );
    assert_eq!(
        (text(&x, &x.bot).await.as_str(), records(&x).await),
        ("", 0)
    );
}

#[tokio::test]
async fn deleting_always_asks_and_tells_what_goes_with_it() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run(
        "insert into agent_memory(account_id, slug, value, kind) values ($1::uuid, 'mem/a', 'v', 'topic'), ($1::uuid, 'mem/b', 'v', 'topic')",
        &[&x.second.id],
    )
    .await;
    x.run(
        "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', 'h')",
        &[&x.second.id],
    )
    .await;
    // 부르는 자동화 — 지정한 사람의 것은 이름으로, 남의 것은 수로만.
    for (owner, name, body) in [
        (&x.a.0.id, "weekly", format!("<@{}> tidy up", x.second.id)),
        (&x.b.0.id, "private plan", "@sd-second report".to_owned()),
        (&x.a.0.id, "other", "@sd-third hello".to_owned()),
    ] {
        x.run(
            "insert into automation(owner_id, name, channel_id, body, trigger) values ($1::uuid, $2, $3::uuid, $4, '{\"kind\":\"daily\",\"time\":\"09:00\"}')",
            &[owner, name, &x.ch, &body],
        )
        .await;
    }
    let card = raise(&x, &m, delete(&x.second)).await;
    let (_, v) = show(&x, &x.a.1, &card).await;
    assert_eq!(v["why"], json!(["delete"]));
    assert_eq!(v["changes"][0]["action"], "agent.deleted");
    assert_eq!(v["changes"][0]["name"], "sd-second");
    assert_eq!(
        v["losses"],
        json!({
            "memories": 2, "tokens": 1, "secretGrants": 0, "reservations": 0,
            "automations": { "names": ["weekly"], "others": 1 },
        })
    );
    let alive = "select (deleted_at is null)::text from account where id = $1::uuid";
    assert_eq!(one(&x, alive, &x.second.id).await, "true");
    assert_eq!(approve(&x, &card).await.0, 200);
    assert_eq!(one(&x, alive, &x.second.id).await, "false");
    let gone = "select count(*)::text from agent_memory where account_id = $1::uuid";
    assert_eq!(one(&x, gone, &x.second.id).await, "0");
    let said =
        "select body from message where thread_root_id = $1::uuid and meta ? 'settingChange'";
    assert_eq!(one(&x, said, &m).await, "에이전트를 지웠습니다: sd-second");
    let key = "select meta->'i18n'->>'key' from message where thread_root_id = $1::uuid and meta ? 'settingChange'";
    assert_eq!(one(&x, key, &m).await, "system.setting.deleted");
    let audit =
        "select count(*)::text from audit_log where action = 'agent.deleted' and target = $1";
    assert_eq!(one(&x, audit, &x.second.id).await, "1");

    // 자기를 지우거나, 다른 변경에 섞어 지우거나, 남의 에이전트를 지우지 못한다.
    let own = change(&x, &m, json!([delete(&x.bot)])).await;
    assert_eq!(own["error"]["code"], "cannot_delete_self", "{own}");
    let mixed =
        json!([delete(&x.third), { "op": "update", "agentId": x.third.id, "instructions": "x" }]);
    assert_eq!(change(&x, &m, mixed).await["error"]["code"], "bad_request");
    let foreign = change(&x, &m, json!([delete(&x.foreign)])).await;
    assert!(foreign["error"]["cardMessageId"].is_null(), "{foreign}");
}

#[tokio::test]
async fn what_cannot_be_counted_is_not_zero() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run("alter table automation rename to automation_away", &[])
        .await;
    let card = raise(&x, &m, delete(&x.second)).await;
    let (_, v) = show(&x, &x.a.1, &card).await;
    assert_eq!(v["losses"]["automations"], Value::Null, "{v}");
    assert_eq!(v["losses"]["memories"], 0);
}

#[tokio::test]
async fn someone_elses_request_asks_the_person_who_chose_the_agent() {
    let Some(x) = world().await else { return };
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    let m = x.say(&x.b, None, "@sd-bot change it for me").await;
    x.turn(&x.bot, &m).await;
    let edit = json!({ "op": "update", "agentId": x.second.id, "instructions": "asked" });
    let card = raise(&x, &m, edit).await;
    assert_eq!(show(&x, &x.b.1, &card).await.0, 403);
    let (_, v) = show(&x, &x.a.1, &card).await;
    assert_eq!(v["why"], json!(["not_asked"]));
    // 부른 턴 때문에 간 카드는 턴이 끝난 뒤에도 승인된다.
    x.run(
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&x.bot.id],
    )
    .await;
    assert_eq!(approve(&x, &card).await.0, 200);
    assert_eq!(text(&x, &x.second).await, "asked");
}

#[tokio::test]
async fn a_change_that_always_asks_still_says_who_asked_for_it() {
    let Some(x) = world().await else { return };
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    let m = x.say(&x.b, None, "@sd-bot delete it for me").await;
    x.turn(&x.bot, &m).await;
    for (what, why) in [(delete(&x.second), "delete"), (own(&x, "z"), "self_change")] {
        let card = raise(&x, &m, what).await;
        let (_, v) = show(&x, &x.a.1, &card).await;
        assert_eq!(v["why"], json!([why, "not_asked"]));
        // 부른 턴 때문인 까닭은 해시에 들지 않는다 — 승인은 된다.
        assert_eq!(approve(&x, &card).await.0, 200);
    }
}

#[tokio::test]
async fn a_former_owner_no_longer_reads_the_card() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let card = raise(&x, &m, own(&x, "x")).await;
    assert_eq!(show(&x, &x.a.1, &card).await.0, 200);
    let own_sql = "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid";
    x.run(own_sql, &[&x.bot.id, &x.b.0.id]).await;
    assert_eq!(show(&x, &x.a.1, &card).await.0, 403);
    assert_eq!(show(&x, &x.b.1, &card).await.0, 403);
}

#[tokio::test]
async fn no_card_stands_when_the_name_of_the_agent_is_hidden() {
    keys();
    let Some(x) = world().await else { return };
    // 채널에서 빼기는 관리자가 지정한 에이전트만 한다.
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    let m = x.say(&x.b, None, "@sd-bot tidy up").await;
    x.turn(&x.bot, &m).await;
    x.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid) on conflict do nothing",
        &[&x.ch, &x.second.id],
    )
    .await;
    let leave = json!({ "op": "leave", "agentId": x.second.id, "channelId": x.ch });
    // 가릴 것이 없으면 둘 다 카드가 선다.
    raise(&x, &m, delete(&x.second)).await;
    raise(&x, &m, leave.clone()).await;
    let cards = "select count(*)::text from permission_request where agent_id = $1::uuid";
    assert_eq!(one(&x, cards, &x.bot.id).await, "2");
    // 저장된 비밀을 열지 못하면 모든 글자를 가린다 — 무엇을 지우는지 보이지 않는다.
    secret(&x, "login", "correct-horse-battery-staple-9471", None).await;
    x.run("update secret_version set sealed = 'x'", &[]).await;
    let guard = Arc::new(LeakGuard::load(x.pool.clone()).await.unwrap());
    for what in [delete(&x.second), leave] {
        let got = guarded(&x, Some(guard.clone()), &m, json!([what])).await;
        assert_eq!(got["error"]["code"], "secret_in_value", "{got}");
    }
    assert_eq!(one(&x, cards, &x.bot.id).await, "2");
}

#[tokio::test]
async fn cards_waiting_in_one_thread_are_limited() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    for t in ["1", "2", "3"] {
        raise(&x, &m, own(&x, t)).await;
    }
    let got = change(&x, &m, json!([own(&x, "4")])).await;
    assert_eq!(got["error"]["code"], "too_many_cards", "{got}");
}

#[tokio::test]
async fn a_stored_secret_is_never_kept_in_a_card() {
    keys();
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let mine = "correct-horse-battery-staple-9471";
    secret(&x, "login", mine, None).await;
    let guard = Arc::new(LeakGuard::load(x.pool.clone()).await.unwrap());
    let kept = || async {
        let sql = "select concat_ws('|', (select string_agg(s::text, ' ') from setting_request s), \
                   (select string_agg(p::text, ' ') from permission_request p), \
                   (select string_agg(m.body || m.meta::text, ' ') from message m where m.author_id = $1::uuid), \
                   (select string_agg(a::text, ' ') from audit_log a), (select string_agg(c::text, ' ') from setting_change c))";
        one(&x, sql, &x.bot.id).await
    };
    // 새 값에 비밀이 있으면 카드를 세우지 않는다.
    let put = own(&x, &format!("log in with {mine}"));
    let got = guarded(&x, Some(guard.clone()), &m, json!([put])).await;
    assert_eq!(got["error"]["code"], "secret_in_value", "{got}");
    assert!(!got.to_string().contains(mine));
    let before = kept().await;
    assert!(!before.contains(mine) && !before.contains("log in with"));

    // 바꾸기 전 값에 있으면 카드에는 가렸다고만 남는다.
    let set = "update agent_config set instructions = $2 where account_id = $1::uuid";
    x.run(set, &[&x.bot.id, mine]).await;
    let got = guarded(&x, Some(guard), &m, json!([own(&x, "clean")])).await;
    let card = got["error"]["cardMessageId"].as_str().unwrap();
    let (_, v) = show(&x, &x.a.1, card).await;
    assert_eq!(
        v["changes"][0]["fields"]["instructions"],
        json!({ "beforeWithheld": true, "after": "clean" })
    );
    let kept = kept().await;
    assert!(kept.contains("clean") && !kept.contains(mine), "{kept}");
}
