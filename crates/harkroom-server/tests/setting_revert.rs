//! 설정 변경 되돌리기와 스킬의 이전 판을 실제 스키마와 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::http::Method;
use harkroom_server::core::mcp::settings::{CHANGE, enable, handle};
use harkroom_server::core::{automation_speaker, grant_keep, setting_skill};
use serde_json::{Value, json};
use setting_world::{World, build, give_again, grant, pause_records, paused_grant, paused_grants};

mod common;
mod setting_world;

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    enable();
    setting_skill::enable();
    automation_speaker::enable();
    automation_speaker::enable_sweep();
    grant_keep::enable();
    Some(build(&url).await)
}

async fn admin(x: &World) {
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
}

/// 에이전트가 바로 바꾼 것 하나 — 그 기록의 id.
async fn applied(x: &World, cause: &str, change: Value) -> String {
    let (op, args) = (Some(x.operator.as_str()), json!({ "changes": [change] }));
    let out = handle(&x.st, None, &x.bot, CHANGE, &args, op, Some(cause))
        .await
        .expect("db error");
    let v: Value = serde_json::from_str(&out).unwrap();
    let v: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let log = x
        .http(Method::GET, "/setting-changes", &x.a.1, json!({}))
        .await
        .1;
    log["changes"][0]["id"].as_str().unwrap().to_owned()
}

async fn undo(x: &World, who: &str, id: &str, body: Value) -> (u16, Value) {
    let path = format!("/setting-changes/{id}/revert");
    x.http(Method::POST, &path, who, body).await
}

async fn look(x: &World, id: &str) -> Value {
    let (s, v) = undo(x, &x.a.1, id, json!({ "apply": false })).await;
    assert_eq!(s, 200, "{v}");
    v
}

async fn pick(x: &World, id: &str, shown: &Value, fields: &[&str]) -> (u16, Value) {
    let body = json!({ "apply": true, "fields": fields, "digest": shown["digest"] });
    undo(x, &x.a.1, id, body).await
}

async fn text(x: &World, sql: &'static str, id: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

const AGENT: &str = "select concat_ws('|', a.handle, a.display_name, c.instructions, c.model) from account a \
       join agent_config c on c.account_id = a.id where a.id = $1::uuid";

#[tokio::test]
async fn an_agent_goes_back_field_by_field_and_never_over_an_unseen_value() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = &x.second.id;
    x.run(
        "update agent_config set instructions = 'one', model = 'm1' where account_id = $1::uuid",
        &[id],
    )
    .await;
    let row = applied(
        &x,
        &m,
        json!({ "op": "update", "agentId": id, "instructions": "two", "handle": "sd-renamed" }),
    )
    .await;
    assert_eq!(text(&x, AGENT, id).await, "sd-renamed|sd-renamed|two|m1");

    // 기능을 꺼도 되돌릴 수 있다.
    // SAFETY: 시험 하나가 프로세스 하나다.
    unsafe { std::env::set_var("HARKROOM_SETTING_CHANGE", "off") };
    let shown = look(&x, &row).await;
    assert_eq!(
        shown["fields"]["instructions"],
        json!({ "state": "same", "before": "one", "after": "two" })
    );
    for (body, code) in [
        (
            json!({ "apply": true, "fields": ["instructions"], "digest": "x" }),
            "settings_changed",
        ),
        (
            json!({ "apply": true, "fields": ["model"], "digest": shown["digest"] }),
            "not_revertible",
        ),
    ] {
        let (s, b) = undo(&x, &x.a.1, &row, body).await;
        assert_eq!((s, &b["error"]["code"]), (409, &json!(code)));
    }
    let (s, b) = pick(&x, &row, &shown, &["handle"]).await;
    assert_eq!(s, 200, "{b}");
    // 표시 이름은 이름을 따라간다. 고르지 않은 지시문은 그대로다.
    assert_eq!(text(&x, AGENT, id).await, "sd-second|sd-second|two|m1");

    // 그 뒤 사람이 또 고쳤으면 본 것으로만 덮는다.
    x.run(
        "update agent_config set instructions = 'three' where account_id = $1::uuid",
        &[id],
    )
    .await;
    let (s, b) = pick(&x, &row, &shown, &["instructions"]).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("settings_changed")));
    let shown = look(&x, &row).await;
    let f = &shown["fields"];
    assert_eq!(
        (&f["instructions"]["state"], &f["instructions"]["now"]),
        (&json!("changed"), &json!("three"))
    );
    assert_eq!(f["instructions"]["nowBy"], Value::Null);
    assert_eq!(f["handle"]["state"], "reverted");
    let (s, b) = pick(&x, &row, &shown, &["instructions"]).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(text(&x, AGENT, id).await, "sd-second|sd-second|one|m1");

    // 기록과 원래 스레드의 한 줄이 남고, 아무도 깨우지 않는다.
    let log = x
        .http(Method::GET, "/setting-changes", &x.a.1, json!({}))
        .await
        .1;
    let top = &log["changes"][0];
    assert_eq!(
        (&top["how"], &top["reverts"], &top["fields"]),
        (
            &json!("reverted"),
            &json!(row),
            &json!({ "instructions": { "before": "three", "after": "one" } })
        )
    );
    assert_eq!(log["changes"][2]["revertedBy"], top["id"]);
    let line: Value = sqlx::query_scalar(
        "select jsonb_build_object('kind', kind, 'root', thread_root_id, 'by', author_id, 'batch', meta->'settingChange'->'batchId', 'key', meta->'i18n'->'key') \
           from message order by seq desc limit 1",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(
        line,
        json!({ "kind": "system", "root": m, "by": x.a.0.id, "batch": top["batchId"], "key": "system.setting.reverted" })
    );
    let woken: i64 = sqlx::query_scalar(
        "select count(*) from wake w join message m on m.id = w.message_id where m.kind = 'system'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(woken, 0);
}

#[tokio::test]
async fn only_the_person_who_can_change_it_now_can_undo_it() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = &x.second.id;
    let row = applied(
        &x,
        &m,
        json!({ "op": "update", "agentId": id, "instructions": "two" }),
    )
    .await;
    let shown = look(&x, &row).await;
    // 기록을 볼 수 없는 사람(관리자도)과 에이전트.
    x.run(
        "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)",
        &[&x.bot.id, &harkroom_server::auth::hash_token("pat-bot")],
    )
    .await;
    for (who, want) in [
        (x.b.1.as_str(), 404),
        (&x.admin.1, 404),
        ("Bearer pat-bot", 403),
    ] {
        for body in [
            json!({ "apply": false }),
            json!({ "apply": true, "fields": ["instructions"], "digest": shown["digest"] }),
        ] {
            assert_eq!(undo(&x, who, &row, body).await.0, want, "{who}");
        }
    }
    // 소유자가 바뀌면 지금 값도 보이지 않는다.
    x.run("update agent_config set owner_account_id = $2::uuid, instructions = 'private' where account_id = $1::uuid", &[id, &x.b.0.id]).await;
    let (s, b) = undo(&x, &x.a.1, &row, json!({ "apply": false })).await;
    assert_eq!(s, 403);
    assert!(!b.to_string().contains("private"), "{b}");
    assert_eq!(pick(&x, &row, &shown, &["instructions"]).await.0, 403);

    // 가린 칸과 만들기는 되돌릴 수 없다.
    admin(&x).await;
    let made = applied(
        &x,
        &m,
        json!({ "op": "create", "handle": "sd-new", "displayName": "n" }),
    )
    .await;
    let (s, b) = undo(&x, &x.a.1, &made, json!({ "apply": false })).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("not_revertible")));
    let token = format!("ghp_{}", "a1".repeat(20));
    let row = applied(
        &x,
        &m,
        json!({ "op": "update", "agentId": x.third.id, "instructions": token }),
    )
    .await;
    let shown = look(&x, &row).await;
    assert_eq!(
        shown["fields"],
        json!({ "instructions": { "state": "withheld" } })
    );
    let (s, b) = pick(&x, &row, &shown, &["instructions"]).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("not_revertible")));
}

#[tokio::test]
async fn a_channel_move_goes_back_only_for_who_may_remove_others() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = &x.second.id;
    let row = applied(
        &x,
        &m,
        json!({ "op": "join", "agentId": id, "channelId": x.ch }),
    )
    .await;
    let (s, _) = undo(&x, &x.a.1, &row, json!({ "apply": false })).await;
    assert_eq!(s, 403);
    admin(&x).await;
    let shown = look(&x, &row).await;
    let (s, b) = pick(&x, &row, &shown, &["channels"]).await;
    assert_eq!(s, 200, "{b}");
    let there = "select count(*)::text from channel_member where account_id = $1::uuid";
    assert_eq!(text(&x, there, id).await, "0");
    // 되돌린 것도 되돌릴 수 있다.
    let log = x
        .http(Method::GET, "/setting-changes", &x.a.1, json!({}))
        .await
        .1;
    let again = log["changes"][0]["id"].as_str().unwrap();
    let shown = look(&x, again).await;
    assert_eq!(pick(&x, again, &shown, &["channels"]).await.0, 200);
    assert_eq!(text(&x, there, id).await, "1");
}

#[tokio::test]
async fn a_pool_order_goes_back_with_its_lines() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run(
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&x.second.id, &x.operator, &x.a.0.id],
    )
    .await;
    let mut lines = Vec::new();
    for name in ["one", "two"] {
        let id: String = sqlx::query_scalar(
            "with c as (insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
               values ($2, 'pool', '{claude-code}', $1::uuid, 'claude-code', $2 || '-real') returning id) \
             select id::text from c",
        )
        .bind(&x.operator)
        .bind(name)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        x.run(
            "insert into credential_presence(credential_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&id, &x.operator],
        )
        .await;
        // 계정이 처음 보이면 표시가 지워지므로(330) 표시는 그 뒤에 한다.
        x.run(
            "update exec_credential set account_side = 'company' where id = $1::uuid",
            &[&id],
        )
        .await;
        lines.push(id);
    }
    x.run(
        "insert into agent_exec_credential(agent_id, credential_id, position, tier, is_default) values ($1::uuid, $2::uuid, 0, 1, true)",
        &[&x.second.id, &lines[0]],
    )
    .await;
    let chain = "select string_agg(credential_id::text, ',' order by position) from agent_exec_credential where agent_id = $1::uuid";
    let to = json!({ "op": "pool", "agentId": x.second.id, "groups": [[lines[1]], [lines[0]]] });
    let row = applied(&x, &m, to).await;
    let both = format!("{},{}", lines[1], lines[0]);
    assert_eq!(text(&x, chain, &x.second.id).await, both);
    // 줄의 이름과 표시가 바뀐 것은 차례가 바뀐 것이 아니다.
    x.run(
        "update exec_credential set account_side = null, name = 'renamed' where id = $1::uuid",
        &[&lines[1]],
    )
    .await;
    let shown = look(&x, &row).await;
    assert_eq!(shown["fields"]["pool"]["state"], "same", "{shown}");
    let (s, b) = pick(&x, &row, &shown, &["pool"]).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(text(&x, chain, &x.second.id).await, lines[0]);
}

#[tokio::test]
async fn an_automation_goes_back_as_the_owners_own_edit() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id: String = sqlx::query_scalar(
        "insert into automation(owner_id, channel_id, name, body, trigger, approved_at, mandate_session_at) \
         values ($1::uuid, $2::uuid, 'nightly', 'a', '{\"kind\":\"webhook\"}', now(), now()) returning id::text",
    )
    .bind(&x.a.0.id)
    .bind(&x.ch)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let edit = json!({ "op": "automation.update", "automationId": id, "body": "b", "enabled": false, "trigger": { "kind": "schedule", "freq": "daily", "time": "09:00", "tz": "UTC" } });
    let row = applied(&x, &m, edit).await;
    let shown = look(&x, &row).await;
    assert_eq!(shown["speaksAsOwner"], true, "{shown}");
    let (s, b) = pick(&x, &row, &shown, &["body", "enabled", "trigger"]).await;
    assert_eq!(s, 200, "{b}");
    let now = "select concat_ws('|', body, enabled, trigger->>'kind', speaker_id is null, mandate_session_at is not null) from automation where id = $1::uuid";
    assert_eq!(text(&x, now, &id).await, "a|t|webhook|t|t");
    let shown = look(&x, &row).await;
    for f in ["body", "enabled", "trigger"] {
        assert_eq!(shown["fields"][f]["state"], "reverted", "{shown}");
    }
}

#[tokio::test]
async fn a_skill_goes_back_and_stays_unconfirmed_until_read_whole() {
    let Some(x) = world().await else { return };
    admin(&x).await;
    let m = x.ready().await;
    x.run(
        "insert into workspace_skill(slug, body, proposed_by, approved_by, approved_at) values ('mine', 'one', $1::uuid, $2::uuid, now())",
        &[&x.second.id, &x.a.0.id],
    )
    .await;
    let edit = |b: &str| json!({ "op": "skill.update", "slug": "mine", "body": b });
    let first = applied(&x, &m, edit("two")).await;
    let second = applied(&x, &m, edit("three")).await;
    let state = "select concat_ws('|', body, unconfirmed_at is null, confirmed_body) from workspace_skill where slug = $1";
    assert_eq!(text(&x, state, "mine").await, "three|f|one");

    // 확인된 적 없는 본문으로 돌아가면 확인을 기다린다.
    let shown = look(&x, &second).await;
    assert_eq!(shown["confirmsSkill"], false);
    assert_eq!(pick(&x, &second, &shown, &["body"]).await.0, 200);
    assert_eq!(text(&x, state, "mine").await, "two|f|one");
    // 확인된 본문으로 돌아가면 확인된 것이다.
    let shown = look(&x, &first).await;
    assert_eq!(shown["confirmsSkill"], true);
    assert_eq!(pick(&x, &first, &shown, &["body"]).await.0, 200);
    assert_eq!(text(&x, state, "mine").await, "one|t");

    // 이전 판은 스킬을 정하는 사람만 읽고, 남은 판으로만 돌린다.
    let path = "/skills/mine/versions";
    let (s, v) = x.http(Method::GET, path, &x.admin.1, json!({})).await;
    assert_eq!(
        (s, &v["body"], &v["unconfirmed"]),
        (200, &json!("one"), &json!(false))
    );
    let kept: Vec<&str> = v["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["body"].as_str().unwrap())
        .collect();
    assert_eq!(kept, ["two", "three", "two", "one"]);
    assert_eq!(x.http(Method::GET, path, &x.b.1, json!({})).await.0, 403);
    let path = "/skills/mine/restore";
    for (who, seen, body, want) in [
        (&x.b.1, "one", "three", 403),
        (&x.admin.1, "two", "three", 409),
        (&x.admin.1, "one", "never", 409),
        (&x.admin.1, "one", "three", 200),
    ] {
        let sent = json!({ "seen": seen, "body": body });
        let (s, b) = x.http(Method::POST, path, who, sent).await;
        assert_eq!(s, want, "{seen} {body}: {b}");
    }
    assert_eq!(text(&x, state, "mine").await, "three|t");
}

#[tokio::test]
async fn a_harness_that_comes_back_is_recorded_for_paused_grants() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let id = &x.second.id;
    x.run(
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[id, &x.operator, &x.a.0.id],
    )
    .await;
    let mut lines = Vec::new();
    for (name, harness) in [("one", "claude-code"), ("two", "codex")] {
        let line: String = sqlx::query_scalar(
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
             values ($2, 'pool', array[$3::text], $1::uuid, $3, $2 || '-real') returning id::text",
        )
        .bind(&x.operator)
        .bind(name)
        .bind(harness)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        for sql in [
            "insert into credential_presence(credential_id, operator_id) values ($1::uuid, $2::uuid)",
            "update exec_credential set account_side = 'company' where id = $1::uuid and operator_id = $2::uuid",
        ] {
            x.run(sql, &[&line, &x.operator]).await;
        }
        lines.push(line);
    }
    x.run(
        "insert into agent_exec_credential(agent_id, credential_id, position, tier, is_default) values ($1::uuid, $2::uuid, 0, 1, true)",
        &[id, &lines[0]],
    )
    .await;
    grant(&x, id).await;
    let base = paused_grants(&x).await;

    let to = json!({ "op": "pool", "agentId": id, "groups": [[lines[1]]] });
    let row = applied(&x, &m, to).await;
    assert_eq!(pause_records(&x, id).await.len(), 1);
    let first = paused_grant(&x, &base, id).await;
    // 기본 하네스를 바꾸면 옛 기본은 이 에이전트의 하네스에서 빠진다 — 되돌리면 새로 든다.
    x.run(
        "update agent_config set harness = 'codex' where account_id = $1::uuid",
        &[id],
    )
    .await;
    let shown = look(&x, &row).await;
    let (s, b) = pick(&x, &row, &shown, &["pool"]).await;
    assert_eq!(s, 200, "{b}");
    let records = pause_records(&x, id).await;
    assert_eq!(records.len(), 2);
    let want = json!({ "reason": "definition_changed", "fields": ["harnesses"], "suspended": 0 });
    assert_eq!(records[1], (x.a.0.id.clone(), want));
    let (s, b) = give_again(&x, &base, id, &first["changes"][0]["at"]).await;
    assert_eq!((s, &b["error"]["code"]), (409, &json!("changed_since")));

    // 산 허락도 같다: 다시 허락한 뒤 또 새로 들면 멈추고 적는다.
    let now = paused_grant(&x, &base, id).await;
    assert_eq!(
        give_again(&x, &base, id, &now["changes"][0]["at"]).await.0,
        200
    );
    let to = json!({ "op": "pool", "agentId": id, "groups": [[lines[1]]] });
    let row = applied(&x, &m, to).await;
    assert_eq!(pause_records(&x, id).await.len(), 2);
    x.run(
        "delete from agent_harness where agent_id = $1::uuid and harness = 'claude-code'",
        &[id],
    )
    .await;
    let shown = look(&x, &row).await;
    let (s, b) = pick(&x, &row, &shown, &["pool"]).await;
    assert_eq!((s, &b["pausedNow"]), (200, &json!(1)), "{b}");
    let records = pause_records(&x, id).await;
    assert_eq!((records.len(), &records[2].1["suspended"]), (3, &json!(1)));
}
