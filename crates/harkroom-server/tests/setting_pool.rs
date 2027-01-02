//! 설정 변경 도구로 에이전트의 「쓰는 차례」를 바꾸는 길을 실제 스키마로 본다: 같은 쪽이면 바로, 갈리거나 모르면 카드. 만들며 고른 모델도 같은
//! 기준이다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::settings::{CHANGE, GET, enable, handle};
use harkroom_server::core::{cred_tier, setting_card};
use serde_json::{Value, json};
use setting_world::{World, build, give_again, grant, pause_records, paused_grant, paused_grants};
use std::time::Duration;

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

async fn call(x: &World, tool: &str, cause: &str, args: Value) -> Value {
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, None, &x.bot, tool, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn change(x: &World, cause: &str, change: Value) -> Value {
    call(x, CHANGE, cause, json!({ "changes": [change] })).await
}

fn pool(agent: &Account, groups: Value) -> Value {
    json!({ "op": "pool", "agentId": agent.id, "groups": groups })
}

/// `a` 의 기기에 있는 풀 줄. `side` 가 비면 표시 없음.
async fn line(x: &World, name: &str, side: &str) -> String {
    line_for(x, name, side, "claude-code").await
}

async fn line_for(x: &World, name: &str, side: &str, harness: &str) -> String {
    let id: String = sqlx::query_scalar(
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ($2, 'pool', array[$3::text], $1::uuid, $3, $2 || '-real') returning id::text",
    )
    .bind(&x.operator)
    .bind(name)
    .bind(harness)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into credential_presence(credential_id, operator_id) values ($1::uuid, $2::uuid)",
        &[&id, &x.operator],
    )
    .await;
    mark(x, &id, side).await;
    id
}

async fn mark(x: &World, line: &str, side: &str) {
    x.run(
        "update exec_credential set account_side = nullif($2, '') where id = $1::uuid",
        &[line, side],
    )
    .await;
}

/// `second` 를 그 기기에 배정하고 이 줄들을 쓰게 한다.
async fn uses(x: &World, agent: &Account, lines: &[&str]) {
    x.run(
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&agent.id, &x.operator, &x.a.0.id],
    )
    .await;
    for (i, l) in lines.iter().enumerate() {
        x.run(
            "insert into agent_exec_credential(agent_id, credential_id, position, tier, is_default) \
             values ($1::uuid, $2::uuid, $3::text::int, $3::text::int + 1, $3::text = '0')",
            &[&agent.id, l, &i.to_string()],
        )
        .await;
    }
}

/// (줄, 묶음, 기본인가) 를 차례대로.
async fn chain(x: &World, agent: &Account) -> Vec<(String, i16, bool)> {
    sqlx::query_as(
        "select credential_id::text, tier, is_default from agent_exec_credential where agent_id = $1::uuid order by position",
    )
    .bind(&agent.id)
    .fetch_all(&x.pool)
    .await
    .unwrap()
}

fn refused(v: &Value) -> (&str, Option<&str>) {
    let e = &v["error"];
    (
        e["code"].as_str().unwrap_or_else(|| panic!("applied: {v}")),
        e["why"].as_str(),
    )
}

async fn count(x: &World, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&x.pool).await.unwrap()
}

async fn changes_only_within_one_side(x: &World) {
    let m = x.ready().await;
    let (c1, c2) = (
        line(x, "one", "company").await,
        line(x, "two", "company").await,
    );
    let (p, bare) = (
        line(x, "three", "personal").await,
        line(x, "four", "").await,
    );
    uses(x, &x.second, &[&c1]).await;

    let got = change(x, &m, pool(&x.second, json!([[c2], [c1]]))).await;
    assert_eq!(got["ok"], true, "{got}");
    let want = vec![(c2.clone(), 1, true), (c1.clone(), 2, false)];
    assert_eq!(chain(x, &x.second).await, want);
    let f = &got["applied"][0]["fields"]["pool"];
    assert_eq!(f["before"][0]["id"], json!(c1));
    assert_eq!(
        f["after"][0],
        json!({ "id": c2, "name": "two", "kind": "pool", "pool": "two-real", "side": "company", "order": 1 })
    );
    assert_eq!(
        count(
            x,
            "select count(*) from setting_change where action = 'agent.updated' and fields ? 'pool'"
        )
        .await,
        1
    );
    // 같은 차례는 바꿀 것이 없다.
    let again = change(x, &m, pool(&x.second, json!([[c2], [c1]]))).await;
    assert_eq!(refused(&again).0, "no_change");

    // 갈리거나 표시가 없으면 카드이고, 그때까지 아무것도 바뀌지 않는다.
    for to in [&p, &bare] {
        let got = change(x, &m, pool(&x.second, json!([[c2], [to]]))).await;
        assert_eq!(refused(&got), ("needs_approval", Some("pool_crosses")));
        assert!(got["error"]["cardMessageId"].is_string(), "{got}");
        assert_eq!(chain(x, &x.second).await, want);
    }
}

#[tokio::test]
async fn a_chain_changes_directly_only_within_one_marked_side() {
    let Some(x) = world().await else { return };
    changes_only_within_one_side(&x).await;
}

#[tokio::test]
async fn a_mixed_chain_and_its_own_chain_are_asked() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let c1 = line(&x, "one", "company").await;
    let c2 = line(&x, "two", "company").await;
    let p = line(&x, "three", "personal").await;
    // 이미 섞여 쓰면 빼는 것도 묻는다.
    uses(&x, &x.third, &[&c1, &p]).await;
    let got = change(&x, &m, pool(&x.third, json!([[c1]]))).await;
    assert_eq!(refused(&got), ("needs_approval", Some("pool_crosses")));
    // 자기 차례는 같은 쪽이어도 묻는다.
    uses(&x, &x.bot, &[&c1]).await;
    let got = change(&x, &m, pool(&x.bot, json!([[c2]]))).await;
    assert_eq!(refused(&got), ("needs_approval", Some("self_change")));
}

/// 남이 주인인 키 줄이 이미 끼어 있으면, 그 주인이 같은 쪽으로 적어 두었어도 차례와 모델을 묻는다.
#[tokio::test]
async fn a_mark_on_a_line_the_person_does_not_own_is_not_trusted() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let c = line(&x, "one", "company").await;
    let theirs: String = sqlx::query_scalar(
        "with s as (insert into secret(name, kind, owner_account_id) values ('k', 'text', $1::uuid) returning id), \
              l as (insert into exec_key_link(name, base_url, secret_id, secret_name) select 'k', 'https://api.example.com/v1', id, 'k' from s returning id) \
         insert into exec_credential(name, kind, harnesses, key_link_id, account_side) select 'k', 'key', '{claude-code}', id, 'company' from l returning id::text",
    )
    .bind(&x.b.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    uses(&x, &x.second, &[&c, &theirs]).await;
    let got = change(&x, &m, pool(&x.second, json!([[theirs], [c]]))).await;
    assert_eq!(refused(&got), ("needs_approval", Some("pool_crosses")));
    let model = json!({ "op": "update", "agentId": x.second.id, "model": "claude-opus-4-8" });
    let got = change(&x, &m, model).await;
    assert_eq!(refused(&got), ("needs_approval", Some("model_crosses")));
    // 카드에도 표시를 싣지 않는다.
    let got = call(&x, GET, &m, json!({ "agentId": x.second.id })).await;
    assert_eq!(got["agents"][0]["pool"][1].get("side"), None);
}

/// 단계 고르기가 켜진 서버 — 주인과 기기를 다른 칸으로 본다.
#[tokio::test]
async fn the_same_holds_when_tiers_choose() {
    let Some(x) = world().await else { return };
    cred_tier::enable(cred_tier::Mode::On);
    changes_only_within_one_side(&x).await;
    // 한 묶음에 둘.
    let m = x.say(&x.a, None, "@sd-bot group them").await;
    x.turn(&x.bot, &m).await;
    let ids: Vec<String> = chain(&x, &x.second)
        .await
        .into_iter()
        .map(|l| l.0)
        .collect();
    let got = change(&x, &m, pool(&x.second, json!([ids]))).await;
    assert_eq!(got["ok"], true, "{got}");
    let tiers: Vec<i16> = chain(&x, &x.second).await.iter().map(|l| l.1).collect();
    assert_eq!(tiers, [1, 1]);
}

#[tokio::test]
async fn a_mark_that_changes_meanwhile_is_not_missed() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let (c1, c2) = (
        line(&x, "one", "company").await,
        line(&x, "two", "company").await,
    );
    uses(&x, &x.second, &[&c1]).await;
    // 표시를 고치는 중인 사람을 기다렸다가, 고친 값으로 판정한다.
    let mut other = x.pool.begin().await.unwrap();
    sqlx::query("update exec_credential set account_side = 'personal' where id = $1::uuid")
        .bind(&c2)
        .execute(&mut *other)
        .await
        .unwrap();
    let (got, ()) = tokio::join!(change(&x, &m, pool(&x.second, json!([[c2]]))), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        other.commit().await.unwrap();
    });
    assert_eq!(refused(&got), ("needs_approval", Some("pool_crosses")));
    assert_eq!(chain(&x, &x.second).await, [(c1, 1, true)]);
}

async fn approve(x: &World, card: &str, between: impl AsyncFnOnce()) -> (u16, Value) {
    let path = format!("/setting-approvals/{card}");
    let (s, v) = x.http(Method::GET, &path, &x.a.1, json!({})).await;
    assert_eq!(s, 200, "{v}");
    between().await;
    let body = json!({ "digest": v["digest"] });
    let path = format!("{path}/approve");
    let (s, b) = x.http(Method::POST, &path, &x.a.1, body).await;
    (s, if s == 200 { v } else { b })
}

#[tokio::test]
async fn an_approved_card_applies_what_it_showed() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let (c, p) = (
        line(&x, "one", "company").await,
        line(&x, "two", "personal").await,
    );
    uses(&x, &x.second, &[&c]).await;
    let ask = pool(&x.second, json!([[p]]));
    let got = change(&x, &m, ask.clone()).await;
    let card = got["error"]["cardMessageId"].as_str().unwrap();
    // 카드를 본 뒤 표시가 달라지면 적용하지 않는다.
    let (s, b) = approve(&x, card, async || mark(&x, &p, "").await).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("settings_changed")));
    assert_eq!(chain(&x, &x.second).await, [(c.clone(), 1, true)]);

    let got = change(&x, &m, ask).await;
    let card = got["error"]["cardMessageId"].as_str().unwrap();
    let (s, v) = approve(&x, card, async || {}).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["changes"][0]["fields"]["pool"]["after"][0]["side"],
        Value::Null
    );
    assert_eq!(chain(&x, &x.second).await, [(p, 1, true)]);
}

#[tokio::test]
async fn lines_the_person_could_not_add_and_entered_keys_are_refused() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let c = line(&x, "one", "company").await;
    uses(&x, &x.second, &[&c]).await;
    // 남의 기기의 풀, 이 에이전트가 돌지 않는 기기의 풀.
    let theirs = line(&x, "two", "company").await;
    x.run(
        "with o as (insert into operator(owner_account_id, name, token_hash) values ($2::uuid, 'o2', 'o2') returning id) \
         update exec_credential c set operator_id = o.id, owner_account_id = $2::uuid from o where c.id = $1::uuid",
        &[&theirs, &x.b.0.id],
    )
    .await;
    let away = line(&x, "three", "company").await;
    x.run(
        "with o as (insert into operator(owner_account_id, name, token_hash) values ($2::uuid, 'o3', 'o3') returning id) \
         update exec_credential c set operator_id = o.id from o where c.id = $1::uuid",
        &[&away, &x.a.0.id],
    )
    .await;
    // 앱에서 넣은 키 — 넣고 빼는 일에 비밀 허락과 키가 걸려 있다.
    let key: String = sqlx::query_scalar(
        "with s as (insert into secret(name, kind, owner_account_id, exec_entered) values ('k', 'text', $1::uuid, true) returning id), \
              l as (insert into exec_key_link(name, base_url, secret_id, secret_name) select 'k', 'https://api.example.com/v1', id, 'k' from s returning id) \
         insert into exec_credential(name, kind, harnesses, key_link_id, account_side) select 'k', 'key', '{claude-code}', id, 'company' from l returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for (to, code) in [
        (&theirs, "line_not_allowed"),
        (&away, "pool_not_on_device"),
        (&key, "key_needs_person"),
    ] {
        let got = change(&x, &m, pool(&x.second, json!([[c], [to]]))).await;
        assert_eq!(refused(&got).0, code, "{got}");
        assert_eq!(chain(&x, &x.second).await, [(c.clone(), 1, true)]);
    }
    // 이미 든 키는 순서만 바꿀 수 있다.
    uses(&x, &x.third, &[&c, &key]).await;
    let got = change(&x, &m, pool(&x.third, json!([[c]]))).await;
    assert_eq!(refused(&got).0, "key_needs_person");
    let got = change(&x, &m, pool(&x.third, json!([[key], [c]]))).await;
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(
        count(&x, "select count(*) from secret where exec_entered").await,
        1
    );
    assert_eq!(count(&x, "select count(*) from secret_grant").await, 0);

    // 읽기에는 넣을 수 있는 줄만 나온다.
    let got = call(&x, GET, &m, json!({ "agentId": x.second.id })).await;
    assert_eq!(got["agents"][0]["pool"][0]["name"], json!("one"));
    let names: Vec<&Value> = got["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| &l["name"])
        .collect();
    assert_eq!(names, ["local", "one", "three"]);
    // 기기를 정하지 않은 로그인 줄만 표지를 단다.
    assert_eq!(got["lines"][0]["anyDevice"], json!(true));
    assert_eq!(got["lines"][1].get("anyDevice"), None);
}

#[tokio::test]
async fn a_model_given_at_creation_is_judged_like_an_edit() {
    let Some(x) = world().await else { return };
    x.run(
        "insert into account_grant(account_id, capability, granted_by) values ($1::uuid, 'agent.create', $2::uuid)",
        &[&x.a.0.id, &x.admin.0.id],
    )
    .await;
    let m = x.ready().await;
    // 새 에이전트는 기기 로그인으로 시작한다 — 어느 계정인지 모른다.
    harkroom_server::core::exec_credential::enable_create_seed();
    let new = |model: Option<&str>| {
        let mut v = json!({ "op": "create", "handle": "sd-new", "displayName": "New" });
        if let Some(model) = model {
            v["model"] = json!(model);
        }
        v
    };
    let made = "select count(*) from account where handle = 'sd-new'";
    let got = change(&x, &m, new(Some("m2"))).await;
    assert_eq!(refused(&got), ("needs_approval", Some("model_crosses")));
    assert_eq!(count(&x, made).await, 0);
    let card = got["error"]["cardMessageId"].as_str().unwrap().to_owned();
    assert_eq!(approve(&x, &card, async || {}).await.0, 200);
    assert_eq!(count(&x, made).await, 1);
    let mut plain = new(None);
    plain["handle"] = json!("sd-plain");
    assert_eq!(change(&x, &m, plain).await["ok"], true);

    // 고칠 때: 줄이 여럿이어도 모두 같은 쪽이면 바로 바꾼다.
    let (c1, c2) = (
        line(&x, "one", "company").await,
        line(&x, "two", "company").await,
    );
    uses(&x, &x.second, &[&c1, &c2]).await;
    let edit = |to: &str| json!({ "op": "update", "agentId": x.second.id, "model": to });
    assert_eq!(change(&x, &m, edit("m3")).await["ok"], true);
    mark(&x, &c2, "personal").await;
    let got = change(&x, &m, edit("m4")).await;
    assert_eq!(refused(&got), ("needs_approval", Some("model_crosses")));
}

#[tokio::test]
async fn a_new_harness_in_the_chain_is_recorded_for_paused_grants() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = &x.second.id;
    let c1 = line(&x, "one", "company").await;
    let c2 = line(&x, "two", "company").await;
    let codex = line_for(&x, "three", "company", "codex").await;
    let codex2 = line_for(&x, "four", "company", "codex").await;
    let other = line_for(&x, "five", "company", "opencode").await;
    uses(&x, &x.second, &[&c1]).await;
    grant(&x, id).await;
    let base = paused_grants(&x).await;
    let put = async |groups: Value| {
        let got = change(&x, &m, pool(&x.second, groups)).await;
        assert_eq!(got["ok"], true, "{got}");
        got["pausedSecretGrants"].clone()
    };

    // 같은 하네스의 줄과 차례만으로는 멈추지도 적지도 않는다.
    assert_eq!(put(json!([[c1], [c2]])).await, json!(0));
    assert_eq!(put(json!([[c2], [c1]])).await, json!(0));
    assert_eq!(pause_records(&x, id).await, []);

    // 산 허락이 멈추면 적는다.
    let record = |n: u64| {
        let v = json!({ "reason": "definition_changed", "fields": ["harnesses"], "suspended": n });
        (x.bot.id.clone(), v)
    };
    assert_eq!(put(json!([[c2], [c1], [codex]])).await, json!(1));
    assert_eq!(pause_records(&x, id).await, [record(1)]);
    let first = paused_grant(&x, &base, id).await;
    assert_eq!(first["changes"].as_array().unwrap().len(), 1, "{first}");
    assert_eq!(first["changes"][0]["fields"], json!(["harnesses"]));

    // 이미 멈춰 있어도 새 하네스가 들 때마다 적고, 앞서 본 것으로는 다시 허락되지 않는다.
    let all = json!([[c2], [c1], [codex], [other]]);
    assert_eq!(put(all).await, json!(0));
    assert_eq!(pause_records(&x, id).await, [record(1), record(0)]);
    let (s, b) = give_again(&x, &base, id, &first["changes"][0]["at"]).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("changed_since")));

    // 멈춘 동안에도 이미 쓰던 하네스는 적지 않는다.
    put(json!([[other], [codex2], [c1]])).await;
    assert_eq!(pause_records(&x, id).await.len(), 2);

    // 새 하네스인지 읽지 못하면 이미 쓰던 하네스여도 적는다.
    let ask = "alter function agent_exec_line_new_harness(uuid, uuid) rename to hidden_new_harness";
    sqlx::query(ask).execute(&x.pool).await.unwrap();
    put(json!([[other], [codex2], [c1], [c2]])).await;
    assert_eq!(pause_records(&x, id).await.len(), 3);
    let now = paused_grant(&x, &base, id).await;
    let (s, b) = give_again(&x, &base, id, &now["changes"][0]["at"]).await;
    assert_eq!(s, 200, "{b}");
}

#[tokio::test]
async fn a_card_records_a_new_harness_only_when_it_is_applied() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let c = line(&x, "one", "company").await;
    let p = line_for(&x, "two", "personal", "codex").await;
    uses(&x, &x.second, &[&c]).await;
    uses(&x, &x.third, &[&c]).await;
    grant(&x, &x.second.id).await;
    for (agent, want) in [(&x.second, 1), (&x.third, 0)] {
        let got = change(&x, &m, pool(agent, json!([[c], [p]]))).await;
        assert_eq!(
            refused(&got),
            ("needs_approval", Some("pool_crosses")),
            "{got}"
        );
        let card = got["error"]["cardMessageId"].as_str().unwrap();
        // 카드에 보일 값을 얻으려 돌려 본 것은 남지 않는다.
        assert_eq!(pause_records(&x, &agent.id).await, []);
        let (s, v) = approve(&x, card, async || {}).await;
        assert_eq!(s, 200, "{v}");
        // 받은 허락이 없는 에이전트에는 적을 것이 없다.
        assert_eq!(pause_records(&x, &agent.id).await.len(), want);
    }
}
