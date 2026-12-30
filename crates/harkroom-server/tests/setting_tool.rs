//! MCP `settings.get`·`settings.change` 를 실제 Postgres 로 본다 — 부르는 길은 `/mcp` 가 부르는 함수 그대로다. `HARKROOM_TEST_DATABASE_URL` 이
//! 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::leak_guard::LeakGuard;
use harkroom_server::core::mcp::settings::{CHANGE, GET, enable, handle};
use harkroom_server::core::secret_writes;
use serde_json::{Value, json};
use setting_world::{World, build, uuid};
use std::sync::Arc;

mod common;
mod setting_world;

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    enable();
    Some(build(&url).await)
}

async fn ask(
    x: &World,
    guard: Option<Arc<LeakGuard>>,
    who: &Account,
    tool: &str,
    cause: &str,
    args: Value,
) -> Value {
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, guard, who, tool, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn change(x: &World, cause: &str, changes: Value) -> Value {
    ask(
        x,
        None,
        &x.bot,
        CHANGE,
        cause,
        json!({ "changes": changes }),
    )
    .await
}

fn code(v: &Value) -> (&str, Option<&str>) {
    let e = &v["error"];
    (
        e["code"]
            .as_str()
            .unwrap_or_else(|| panic!("not refused: {v}")),
        e["why"].as_str(),
    )
}

/// 설정에 걸린 모든 줄 — 거절된 뒤에 그대로인지 견준다.
async fn everything(x: &World) -> String {
    sqlx::query_scalar(
        "select concat_ws('|', (select string_agg(a::text, ' ' order by a.id) from account a), \
           (select string_agg(concat_ws(',', c.account_id, c.instructions, c.model, c.owner_account_id, c.updated_at), ' ' order by c.account_id) from agent_config c), \
           (select string_agg(m::text, ' ' order by m::text) from channel_member m), \
           (select string_agg(s::text, ' ' order by s.id) from setting_change s), \
           (select string_agg(g::text, ' ' order by g.id) from secret_grant g), \
           (select count(*)::text from message), (select count(*)::text from audit_log), (select count(*)::text from event_outbox))",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap()
}

/// 스레드에 선 기록 줄들.
async fn lines(x: &World, root: &str) -> Vec<(String, Value)> {
    sqlx::query_as(
        "select body, meta from message where thread_root_id = $1::uuid and kind = 'system' order by seq",
    )
    .bind(root)
    .fetch_all(&x.pool)
    .await
    .unwrap()
}

/// 구독 풀 하나만 쓰는 에이전트로 만든다.
async fn one_pool(x: &World, agent: &str) {
    x.run(
        "with c as (insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
           values ('p', 'pool', '{claude-code}', $1::uuid, 'claude-code', 'p') returning id) \
         insert into agent_exec_credential(agent_id, credential_id) select $2::uuid, id from c",
        &[&x.operator, agent],
    )
    .await;
}

/// 비밀 하나를 진짜 길로 봉인해 `agent` 에게 준다.
async fn secret(x: &World, name: &str, value: &str, agent: Option<&str>) {
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let st = secret_writes::load_state(x.pool.clone(), x.pool.clone(), trust)
        .await
        .unwrap();
    let body = json!({ "name": name, "kind": "text", "value": value }).to_string();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/secrets")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body))
        .unwrap();
    let from = std::net::SocketAddr::from(([127, 0, 0, 1], 1));
    req.extensions_mut().insert(ConnectInfo(from));
    req.extensions_mut().insert(Auth {
        account: Some(x.a.0.clone()),
        via: Some(Via::Session),
        ..Auth::default()
    });
    let made = secret_writes::create(State(Arc::new(st)), req).await;
    assert!(made.status().is_success(), "{}", made.status());
    if let Some(agent) = agent {
        x.run(
            "insert into secret_grant(secret_id, agent_id, granted_by) select id, $2::uuid, $3::uuid from secret where name = $1",
            &[name, agent, &x.a.0.id],
        )
        .await;
    }
}

fn keys() {
    let dir = std::env::temp_dir().join(format!("setting-tool-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
}

#[tokio::test]
async fn one_call_changes_everything_under_one_batch_and_one_line() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    one_pool(&x, &x.second.id).await;
    // 채널에서 빼는 일은 관리자만 한다.
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    x.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&x.ch, &x.third.id],
    )
    .await;
    let got = change(
        &x,
        &m,
        json!([
            { "op": "create", "handle": "sd-new", "displayName": "New", "instructions": "be brief", "channels": [x.ch] },
            { "op": "update", "agentId": x.second.id, "handle": "sd-renamed", "instructions": "new text", "model": "m2" },
            { "op": "leave", "agentId": x.third.id, "channelId": x.ch },
        ]),
    )
    .await;
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["applied"].as_array().unwrap().len(), 4, "{got}");

    // 새 에이전트의 소유자는 지정한 사람이다.
    let new: (String, String, bool) = sqlx::query_as(
        "select c.owner_account_id::text, c.instructions, exists (select 1 from channel_member m where m.account_id = a.id) \
           from account a join agent_config c on c.account_id = a.id where a.handle = 'sd-new'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(new, (x.a.0.id.clone(), "be brief".into(), true));
    let edited: (String, String, String, Option<String>) = sqlx::query_as(
        "select a.handle, a.display_name, c.instructions, c.model from account a join agent_config c on c.account_id = a.id where a.id = $1::uuid",
    )
    .bind(&x.second.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(
        edited,
        (
            "sd-renamed".into(),
            "sd-renamed".into(),
            "new text".into(),
            Some("m2".into())
        )
    );
    let left: i64 =
        sqlx::query_scalar("select count(*) from channel_member where account_id = $1::uuid")
            .bind(&x.third.id)
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(left, 0);

    let rows: Vec<(String, String, Value)> = sqlx::query_as(
        "select batch_id::text, action, fields from setting_change where cause_message_id = $1::uuid and granted_by = $2::uuid order by created_at, action",
    )
    .bind(&m)
    .bind(&x.a.0.id)
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| got["batchId"] == r.0));
    let edit = rows.iter().find(|r| r.1 == "agent.updated").unwrap();
    assert_eq!(
        edit.2["instructions"],
        json!({ "before": "", "after": "new text" })
    );
    assert_eq!(
        edit.2["displayName"],
        json!({ "before": "sd-second", "after": "sd-renamed" })
    );

    let said = lines(&x, &m).await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        said[0].0,
        "설정 4건을 바꿨습니다: sd-new, sd-renamed, sd-third"
    );
    assert_eq!(said[0].1["settingChange"]["batchId"], got["batchId"]);
    assert_eq!(said[0].1["i18n"]["key"], "system.setting.changed");

    // 같은 것을 다시 청하면 바뀔 것이 없다.
    let again = json!([{ "op": "update", "agentId": x.second.id, "instructions": "new text" }]);
    let before = everything(&x).await;
    assert_eq!(code(&change(&x, &m, again).await).0, "no_change");
    assert_eq!(everything(&x).await, before);
}

#[tokio::test]
async fn an_agent_nobody_chose_or_no_longer_chosen_is_refused() {
    let Some(x) = world().await else { return };
    let m = x.say(&x.a, None, "@sd-bot tidy up").await;
    x.turn(&x.bot, &m).await;
    let edit = json!([{ "op": "update", "agentId": x.second.id, "instructions": "x" }]);
    let before = everything(&x).await;
    assert_eq!(code(&change(&x, &m, edit.clone()).await).0, "not_delegate");
    let got = ask(&x, None, &x.bot, GET, &m, json!({})).await;
    assert_eq!(code(&got).0, "not_delegate");
    assert_eq!(everything(&x).await, before);

    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(change(&x, &m, edit).await["ok"], true);
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
    let before = everything(&x).await;
    let edit = json!([{ "op": "update", "agentId": x.second.id, "instructions": "y" }]);
    assert_eq!(code(&change(&x, &m, edit.clone()).await).0, "not_delegate");
    // 턴의 원인과 기기는 오퍼레이터가 붙인 것만 믿는다.
    let args = json!({ "changes": edit });
    let out = handle(&x.st, None, &x.bot, CHANGE, &args, None, Some(&m)).await;
    assert!(out.unwrap().contains("no_live_turn"));
    assert_eq!(everything(&x).await, before);
}

#[tokio::test]
async fn a_change_that_needs_approval_is_not_applied() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run(
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) values \
          ('p1', 'pool', '{claude-code}', $1::uuid, 'claude-code', 'p1'), ('p2', 'pool', '{claude-code}', $1::uuid, 'claude-code', 'p2')",
        &[&x.operator],
    )
    .await;
    // 줄이 둘이면 모델에 따라 다른 계정으로 돌 수 있다.
    x.run(
        "insert into agent_exec_credential(agent_id, credential_id) select $1::uuid, id from exec_credential where name in ('p1', 'p2')",
        &[&x.second.id],
    )
    .await;
    x.run(
        "insert into agent_exec_credential(agent_id, credential_id) select $1::uuid, id from exec_credential where name = 'local'",
        &[&x.third.id],
    )
    .await;
    let before = everything(&x).await;
    for (edit, why) in [
        (
            json!({ "op": "update", "agentId": x.bot.id, "instructions": "x" }),
            "self_change",
        ),
        (
            json!({ "op": "update", "agentId": x.second.id, "model": "m2" }),
            "model_crosses",
        ),
        (
            json!({ "op": "update", "agentId": x.third.id, "model": "m2" }),
            "model_crosses",
        ),
    ] {
        // 앞에 바로 적용될 변경이 있어도 함께 되돌아간다.
        let first = json!({ "op": "update", "agentId": x.second.id, "instructions": "first" });
        let got = change(&x, &m, json!([first, edit])).await;
        assert_eq!(code(&got), ("needs_approval", Some(why)));
        assert_eq!(got["error"]["change"], 1);
        assert_eq!(everything(&x).await, before);
    }
    // 다른 사람이 부른 턴은 바꾸지도 읽지도 못한다.
    let theirs = x.say(&x.b, None, "@sd-bot change it for me").await;
    x.turn(&x.bot, &theirs).await;
    let before = everything(&x).await;
    let edit = json!([{ "op": "update", "agentId": x.second.id, "instructions": "x" }]);
    let got = change(&x, &theirs, edit).await;
    assert_eq!(code(&got), ("needs_approval", Some("not_asked")));
    let got = ask(&x, None, &x.bot, GET, &theirs, json!({})).await;
    assert_eq!(code(&got), ("needs_approval", Some("not_asked")));
    assert_eq!(everything(&x).await, before);
}

#[tokio::test]
async fn a_failure_in_the_middle_leaves_nothing_behind() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run(
        "insert into account_grant(account_id, capability, granted_by) values ($1::uuid, 'agent.create', $2::uuid)",
        &[&x.a.0.id, &x.admin.0.id],
    )
    .await;
    let before = everything(&x).await;
    let first = [
        json!({ "op": "create", "handle": "sd-new", "displayName": "New", "channels": [x.ch] }),
        json!({ "op": "update", "agentId": x.second.id, "instructions": "first" }),
        json!({ "op": "join", "agentId": x.third.id, "channelId": x.ch }),
    ];
    let nobody = uuid(&x.pool).await;
    for (last, want) in [
        (
            json!({ "op": "create", "handle": "sd-foreign", "displayName": "n" }),
            "handle_taken",
        ),
        (
            json!({ "op": "update", "agentId": x.foreign.id, "displayName": "n" }),
            "grantor_cannot",
        ),
        (
            json!({ "op": "update", "agentId": nobody, "displayName": "n" }),
            "not_found",
        ),
        // 멤버가 아닌 사람을 빼는 권한은 관리자에게만 있다.
        (
            json!({ "op": "leave", "agentId": x.third.id, "channelId": x.ch }),
            "grantor_cannot",
        ),
        // 정해진 칸 밖.
        (
            json!({ "op": "update", "agentId": x.second.id, "ownerAccountId": x.b.0.id }),
            "bad_request",
        ),
    ] {
        let mut all = first.to_vec();
        all.push(last);
        let got = change(&x, &m, json!(all)).await;
        assert_eq!(code(&got).0, want);
        // 앞의 셋은 지나고 마지막에서 걸렸다.
        assert!(
            want == "bad_request" || got["error"]["change"] == 3,
            "{got}"
        );
        assert_eq!(everything(&x).await, before, "{want}");
    }
    // 기록을 적지 못하면 값도 바뀌지 않는다.
    x.run(
        "alter table setting_change add constraint t check (action <> 'agent.updated')",
        &[],
    )
    .await;
    let args = json!({ "changes": first });
    let op = Some(x.operator.as_str());
    let out = handle(&x.st, None, &x.bot, CHANGE, &args, op, Some(&m)).await;
    assert_eq!(out, None);
    assert_eq!(everything(&x).await, before);
}

#[tokio::test]
async fn a_stored_secret_never_reaches_the_record_or_the_line() {
    keys();
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    // 모양으로는 비밀인지 알 수 없는 값들. 하나는 아무에게도 주지 않았다.
    let (mine, spare) = ("plain-looking-value-1", "sd-quiet-harbor");
    secret(&x, "one", mine, Some(&x.second.id)).await;
    secret(&x, "two", spare, None).await;
    let guard = Arc::new(LeakGuard::load(x.pool.clone()).await.unwrap());
    let args = json!({ "changes": [
        { "op": "update", "agentId": x.second.id, "instructions": format!("log in with {mine}") },
        { "op": "update", "agentId": x.third.id, "handle": spare },
    ] });
    let got = ask(&x, Some(guard.clone()), &x.bot, CHANGE, &m, args).await;
    assert_eq!(got["ok"], true, "{got}");
    let f = &got["applied"][0]["fields"];
    assert_eq!(f, &json!({ "instructions": { "withheld": true } }));
    // 지시문이 바뀐 에이전트의 비밀은 다시 승인할 때까지 멈춘다.
    let paused: Option<String> = sqlx::query_scalar(
        "select suspend_reason from secret_grant where agent_id = $1::uuid and suspended_at is not null",
    )
    .bind(&x.second.id)
    .fetch_optional(&x.pool)
    .await
    .unwrap()
    .flatten();
    assert_eq!(paused.as_deref(), Some("definition_changed"));
    let read = ask(
        &x,
        Some(guard),
        &x.bot,
        GET,
        &m,
        json!({ "agentId": x.second.id }),
    )
    .await;
    assert_eq!(
        read["agents"][0]["instructions"],
        json!({ "withheld": true })
    );

    let said = lines(&x, &m).await;
    assert_eq!(said[0].0, "설정 2건을 바꿨습니다: sd-second, •••");
    let kept: String = sqlx::query_scalar(
        "select concat_ws(' ', (select string_agg(s::text, ' ') from setting_change s), (select string_agg(l::text, ' ') from audit_log l))",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for text in [kept, format!("{said:?}"), got.to_string(), read.to_string()] {
        assert!(!text.contains(mine) && !text.contains(spare), "{text}");
    }

    // 견줄 키가 없으면 모든 값을 가린다.
    let edit = json!([{ "op": "update", "agentId": x.third.id, "displayName": "Harbor" }]);
    let got = change(&x, &m, edit).await;
    assert_eq!(
        got["applied"][0]["fields"],
        json!({ "displayName": { "withheld": true } })
    );
}

#[tokio::test]
async fn the_agents_the_person_may_change_are_listed() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let got = ask(&x, None, &x.bot, GET, &m, json!({})).await;
    let names: Vec<&str> = got["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["handle"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["sd-bot", "sd-second", "sd-third"]);
    assert!(got["agents"][0].get("instructions").is_none());
    let args = json!({ "agentId": x.foreign.id });
    let got = ask(&x, None, &x.bot, GET, &m, args).await;
    assert_eq!(code(&got).0, "not_found");
}

/// 켜져 있으면 에이전트의 토큰으로는 설정 REST 가 닫힌다 — 지정된 에이전트도, 아닌 에이전트도.
#[tokio::test]
async fn agents_cannot_go_around_through_rest() {
    let Some(x) = world().await else { return };
    x.ready().await;
    let pools = AuthPools {
        read: x.pool.clone(),
        write: Some(x.pool.clone()),
    };
    let layer = axum::middleware::from_fn_with_state(pools, harkroom_server::auth::layer);
    let app = axum::Router::new()
        .fallback(|| async { "\"open\"" })
        .layer(layer);
    let base = common::serve(app).await;
    let base = format!("http://{base}");
    let call = async |token: &str, method: Method, path: &str| {
        let headers = [("authorization", token)];
        let (s, _, b) = common::send(&base, method, path, &headers, "").await;
        (s.as_u16(), serde_json::from_str::<Value>(&b).unwrap())
    };
    let post = async |token: &str| call(token, Method::POST, "/accounts/agents").await;
    for bot in [&x.bot, &x.second] {
        x.run(
            "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)",
            &[&bot.id, &hash_token(&bot.handle)],
        )
        .await;
        let (s, b) = post(&format!("Bearer {}", bot.handle)).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("use_settings_change"))
        );
    }
    let agent = format!("/accounts/agents/{}", x.third.id);
    for (method, path) in [
        (Method::PUT, format!("{agent}/assignment")),
        (Method::PUT, format!("{agent}/background")),
        (Method::PUT, format!("{agent}/memory-cleanup")),
        (Method::POST, "/operators/register-codes".to_owned()),
    ] {
        let (s, b) = call("Bearer sd-bot", method, &path).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("use_settings_change")),
            "{path}"
        );
    }
    // 러너가 턴마다 에이전트 계정으로 부르는 길과 기기가 스스로 쓰는 길은 열려 있다.
    for path in [
        "/mcp",
        "/uploads",
        "/agent/activity",
        "/skills/usage",
        "/operators/claim",
    ] {
        let got = call("Bearer sd-bot", Method::POST, path).await;
        assert_eq!(got, (200, json!("open")), "{path}");
    }
    // 사람은 그대로 쓴다.
    assert_eq!(post(&x.a.1).await, (200, json!("open")));
    // 꺼져 있으면 전과 같다.
    x.run("insert into switch_value (key, scope, value) values ('HARKROOM_SETTING_CHANGE', 'all', $1)", &["off"]).await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    assert_eq!(post("Bearer sd-bot").await, (200, json!("open")));
}
