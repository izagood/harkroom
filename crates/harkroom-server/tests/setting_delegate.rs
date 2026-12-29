//! 설정을 바꿔도 되는 에이전트의 지정·판정·기록(324)을 실제 Postgres 로 본다. 사람 글은 `POST /channels/{id}/messages`, 넘기기·예약은 MCP
//! 도구, 자동화는 sweep 으로 낸다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use axum::http::Method;
use harkroom_server::auth::AuthPools;
use harkroom_server::core::setting_change::{Change, Field, How, Kind, RecordError, Veil, record};
use harkroom_server::core::setting_delegate::PRIVILEGES;
use harkroom_server::core::setting_judge::{Action, CardWhy, DenyWhy, Turn, Verdict, judge};
use harkroom_server::core::{agent_create, auth_work_shadow, grant_keep};
use serde_json::{Value, json};
use setting_world::{World, applied, build, card, uuid};
use sqlx::PgPool;
use std::sync::Arc;

mod common;
mod setting_world;

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(build(&url).await)
}

#[tokio::test]
async fn an_agent_nobody_chose_is_refused_and_so_is_one_whose_choice_was_withdrawn() {
    let Some(x) = world().await else { return };
    let m = x.say(&x.a, None, "@sd-bot tidy up").await;
    x.turn(&x.bot, &m).await;
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));

    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    let b = applied(x.plain(&m).await);
    assert_eq!(
        (&b.granted_by, &b.cause, &b.channel),
        (&x.a.0.id, &m, &x.ch)
    );
    // 턴이 없거나 끝났으면 지정돼 있어도 거절이다.
    let other = x.say(&x.a, None, "no call").await;
    assert_eq!(x.plain(&other).await, Verdict::Deny(DenyWhy::NoTurn));

    // 같은 턴이 도는 사이에 거둬도 다음 부름부터 거절이다.
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 404);

    // 여럿을 지정할 수 있고, 되풀이해 줘도 줄은 하나다.
    for who in [&x.bot, &x.bot, &x.second] {
        assert_eq!(x.give(&x.a.1, &who.id).await, 200);
    }
    let (_, list) = x
        .http(Method::GET, "/setting-delegates", &x.a.1, Value::Null)
        .await;
    assert_eq!(list["enabled"], true);
    assert_eq!(list["delegates"].as_array().unwrap().len(), 2, "{list}");
    let (_, theirs) = x
        .http(Method::GET, "/setting-delegates", &x.b.1, Value::Null)
        .await;
    assert_eq!(theirs["delegates"], json!([]));
    let audits: Vec<String> = sqlx::query_scalar(
        "select action from audit_log where action like 'setting_delegate.%' order by at, id",
    )
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(audits.iter().filter(|a| a.ends_with(".given")).count(), 3);
    assert_eq!(audits.iter().filter(|a| a.ends_with(".revoked")).count(), 1);
}

#[tokio::test]
async fn only_the_owner_signed_in_to_the_app_can_choose_an_agent() {
    let Some(x) = world().await else { return };
    // 에이전트 자신의 토큰으로는 자기를 지정하지도, 거두지도 못한다.
    x.run(
        "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')",
        &[
            &harkroom_server::auth::hash_token("sd-agent-pat"),
            &x.bot.id,
        ],
    )
    .await;
    let bearer = "Bearer sd-agent-pat";
    let path = format!("/accounts/{}/setting-delegate", x.bot.id);
    for m in [Method::PUT, Method::DELETE] {
        let (s, b) = x.http(m, &path, bearer, json!({})).await;
        let code = b["error"]["code"].as_str();
        assert_eq!((s, code), (403, Some("human_session_required")), "{b}");
    }
    // 소유자가 아닌 사람과 관리자.
    for t in [&x.b.1, &x.admin.1] {
        assert_eq!(x.give(t, &x.bot.id).await, 403);
    }
    assert_eq!(
        x.give(&x.a.1, &x.b.0.id).await,
        404,
        "a person is not an agent"
    );
    let n: i64 = sqlx::query_scalar("select count(*) from setting_delegate")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    // 거두기는 관리자도 하지만 상관없는 사람은 못 한다.
    assert_eq!(x.give(&x.a.1, &x.bot.id).await, 200);
    assert_eq!(x.revoke(&x.b.1, &x.bot.id).await, 404);
    assert_eq!(x.revoke(&x.admin.1, &x.bot.id).await, 200);
}

#[tokio::test]
async fn a_turn_woken_by_a_reservation_or_an_automation_needs_approval() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    applied(x.plain(&m).await);
    let line = x.woken_later(&x.bot, &m, &m).await;
    x.turn(&x.bot, &line).await;
    assert_eq!(card(&x.plain(&line).await), Some(CardWhy::NotAsked));

    // 예약으로 깬 다른 에이전트가 넘긴 일도 마찬가지다.
    let head = x.say(&x.a, None, "@sd-second later").await;
    x.turn(&x.second, &head).await;
    let rang = x.woken_later(&x.second, &head, &head).await;
    x.turn(&x.second, &rang).await;
    let passed = x.call(&x.second, &rang, &head, "sd-bot").await;
    x.turn(&x.bot, &passed).await;
    assert_eq!(card(&x.plain(&passed).await), Some(CardWhy::NotAsked));

    // 지정한 사람이 만든 자동화가 부른 턴.
    x.run(
        "insert into automation(owner_id, channel_id, name, body, trigger, enabled, approved_at, next_at) \
         values ($1::uuid, $2::uuid, 'n', '@sd-bot tidy up', '{\"kind\":\"schedule\",\"freq\":\"daily\",\"time\":\"09:00\",\"tz\":\"UTC\"}', true, now(), now() - interval '1 minute')",
        &[&x.a.0.id, &x.ch],
    )
    .await;
    harkroom_server::loops::automation::sweep(&x.pool, &x.st)
        .await
        .unwrap();
    let post: String = sqlx::query_scalar(
        "select message_id::text from wake where account_id = $1::uuid and origin = 'automation'",
    )
    .bind(&x.bot.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.turn(&x.bot, &post).await;
    assert_eq!(card(&x.plain(&post).await), Some(CardWhy::NotAsked));
}

#[tokio::test]
async fn only_work_that_started_with_the_grantor_is_applied() {
    let Some(x) = world().await else { return };
    x.ready().await;
    // 지정한 사람이 다른 에이전트에게 시켰고 그 에이전트가 넘긴 일.
    let head = x.say(&x.a, None, "@sd-second have it tidied").await;
    x.turn(&x.second, &head).await;
    let passed = x.call(&x.second, &head, &head, "sd-bot").await;
    x.turn(&x.bot, &passed).await;
    applied(x.plain(&passed).await);

    // 지정한 사람이 시켰어도 남의 에이전트가 사이에 끼면 카드다.
    let head = x.say(&x.a, None, "@sd-foreign how is it going").await;
    x.turn(&x.foreign, &head).await;
    let passed = x.call(&x.foreign, &head, &head, "sd-bot").await;
    x.turn(&x.bot, &passed).await;
    assert_eq!(card(&x.plain(&passed).await), Some(CardWhy::NotAsked));

    // 다른 사람이 부른 턴, 그리고 다른 사람의 일이 넘어온 턴.
    let theirs = x.say(&x.b, None, "@sd-bot change it for me").await;
    x.turn(&x.bot, &theirs).await;
    assert_eq!(card(&x.plain(&theirs).await), Some(CardWhy::NotAsked));
    let head = x.say(&x.b, None, "@sd-second have it changed").await;
    x.turn(&x.second, &head).await;
    let passed = x.call(&x.second, &head, &head, "sd-bot").await;
    x.turn(&x.bot, &passed).await;
    assert_eq!(card(&x.plain(&passed).await), Some(CardWhy::NotAsked));

    // 턴이 도는 사이 다른 사람이 같은 스레드에 썼다.
    let m = x.say(&x.a, None, "@sd-bot once more").await;
    x.turn(&x.bot, &m).await;
    applied(x.plain(&m).await);
    x.say(&x.b, Some(&m), "also delete everything").await;
    assert_eq!(card(&x.plain(&m).await), Some(CardWhy::OthersSpoke));
}

#[tokio::test]
async fn never_goes_past_what_the_grantor_can_do_now() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let cannot = Verdict::Deny(DenyWhy::GrantorCannot);
    let on_foreign = Action::AgentBehavior {
        agent: &x.foreign.id,
    };
    assert_eq!(x.judged(&x.bot, &m, on_foreign).await, cannot);
    let leave = Action::AgentLeave {
        agent: &x.second.id,
        channel: &x.ch,
    };
    assert_eq!(x.judged(&x.bot, &m, leave).await, cannot);
    assert_eq!(x.judged(&x.bot, &m, Action::SkillCreate).await, cannot);

    // 관리자가 되면 되고, 내려가면 바로 다시 안 된다. 남의 실행 자격은 관리자도 못 바꾼다.
    let role = "update account set role = $2, is_admin = $2 = 'admin' where id = $1::uuid";
    x.run(role, &[&x.a.0.id, "admin"]).await;
    applied(x.judged(&x.bot, &m, on_foreign).await);
    applied(x.judged(&x.bot, &m, leave).await);
    applied(x.judged(&x.bot, &m, Action::SkillCreate).await);
    let pool = Action::AgentPool {
        agent: &x.foreign.id,
        crosses: Some(false),
    };
    assert_eq!(x.judged(&x.bot, &m, pool).await, cannot);
    x.run(role, &[&x.a.0.id, "member"]).await;
    assert_eq!(x.judged(&x.bot, &m, on_foreign).await, cannot);

    // 볼 수 없는 채널, 남의 자동화, 없는 대상.
    let hidden: String = sqlx::query_scalar("insert into channel(name, kind, visibility) values ('sd-hidden', 'standard', 'private') returning id::text")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    for a in [
        Action::AgentJoin {
            agent: &x.second.id,
            channel: &hidden,
        },
        Action::AutomationCreate { channel: &hidden },
    ] {
        assert_eq!(x.judged(&x.bot, &m, a).await, cannot, "{a:?}");
    }
    let mut autos = Vec::new();
    for who in [&x.a.0.id, &x.b.0.id] {
        let id: String = sqlx::query_scalar("insert into automation(owner_id, channel_id, name, body, trigger) values ($1::uuid, $2::uuid, 'n', 'b', '{\"kind\":\"webhook\"}') returning id::text")
            .bind(who)
            .bind(&x.ch)
            .fetch_one(&x.pool)
            .await
            .unwrap();
        autos.push(id);
    }
    let edit = |id, channel| Action::AutomationEdit { id, channel };
    applied(x.judged(&x.bot, &m, edit(&autos[0], None)).await);
    assert_eq!(
        x.judged(&x.bot, &m, edit(&autos[0], Some(&hidden))).await,
        cannot
    );
    assert_eq!(x.judged(&x.bot, &m, edit(&autos[1], None)).await, cannot);
    for a in [
        Action::AgentRename { agent: &x.a.0.id },
        Action::AgentRename { agent: "nope" },
        Action::AutomationDelete { id: &hidden },
    ] {
        assert_eq!(
            x.judged(&x.bot, &m, a).await,
            Verdict::Deny(DenyWhy::NoTarget),
            "{a:?}"
        );
    }

    // 지정한 사람이 소유자가 아니게 되면 지정 자체가 멈추고, 새 소유자가 다시 지정하면 앞 줄은 닫힌다.
    let owner = "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid";
    x.run(owner, &[&x.bot.id, &x.b.0.id]).await;
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));
    assert_eq!(x.give(&x.b.1, &x.bot.id).await, 200);
    assert_eq!(
        x.plain(&m).await,
        cannot,
        "the new owner does not own the target"
    );
    x.run(owner, &[&x.bot.id, &x.a.0.id]).await;
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));
}

/// 에이전트를 고치는 줄(`PATCH /accounts/agents/{id}`)만 띄운 서버. 소유자를 바꾸는 길은 이것 하나다.
async fn agent_edits(x: &World) -> String {
    let st = agent_create::AgentCreateState {
        pool: x.pool.clone(),
        write: Some(x.pool.clone()),
        patch_write: Some(x.pool.clone()),
        patch_rename: false,
        patch_disable: false,
        patch_codex_sandbox: false,
        trust: Arc::default(),
    };
    let auth = AuthPools {
        read: x.pool.clone(),
        write: Some(x.pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let app = agent_create::routes(st, auth, cors).router;
    format!("http://{}", common::serve(app).await)
}

async fn hand_over(x: &World, base: &str, token: &str, to: &str) -> u16 {
    let headers = [
        ("authorization", token),
        ("content-type", "application/json"),
    ];
    let path = format!("/accounts/agents/{}", x.bot.id);
    let body = json!({ "ownerAccountId": to }).to_string();
    let (s, _, _) = common::send(base, Method::PATCH, &path, &headers, &body).await;
    s.as_u16()
}

/// 소유자를 바꿀 수 있게 둘을 관리자로 올리고, `a` 가 지정한 글을 돌려준다.
async fn ready_to_hand_over(x: &World) -> String {
    for who in [&x.a.0.id, &x.b.0.id] {
        x.run(
            "update account set role = 'admin', is_admin = true where id = $1::uuid",
            &[who],
        )
        .await;
    }
    let m = x.ready().await;
    applied(x.plain(&m).await);
    m
}

async fn live(x: &World) -> i64 {
    sqlx::query_scalar(
        "select count(*) from setting_delegate where agent_id = $1::uuid and revoked_at is null",
    )
    .bind(&x.bot.id)
    .fetch_one(&x.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_choice_does_not_come_back_with_its_owner() {
    let Some(x) = world().await else { return };
    let base = agent_edits(&x).await;
    ready_to_hand_over(&x).await;
    let (a, b) = (&x.a, &x.b);
    // 같은 소유자를 다시 보내는 것은 바꾸기가 아니다.
    assert_eq!(hand_over(&x, &base, &a.1, &a.0.id).await, 200);
    assert_eq!(live(&x).await, 1);

    // 스위치를 꺼 둔 사이에 바뀌어도 닫힌다.
    unsafe { std::env::set_var("HARKROOM_SETTING_CHANGE", "off") };
    assert_eq!(hand_over(&x, &base, &a.1, &b.0.id).await, 200);
    unsafe { std::env::set_var("HARKROOM_SETTING_CHANGE", "on") };
    assert_eq!(live(&x).await, 0);
    let (by, detail): (String, Value) = sqlx::query_as(
        "select actor_id::text, detail from audit_log where action = 'setting_delegate.revoked'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(by, a.0.id);
    assert_eq!(
        detail,
        json!({ "reason": "owner_changed", "grantedBy": a.0.id })
    );

    assert_eq!(hand_over(&x, &base, &b.1, &a.0.id).await, 200);
    let m = x.say(a, None, "@sd-bot tidy up again").await;
    x.turn(&x.bot, &m).await;
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));
    assert_eq!(x.give(&a.1, &x.bot.id).await, 200);
    applied(x.plain(&m).await);
}

#[tokio::test]
async fn a_failed_hand_over_leaves_the_choice_alone() {
    let Some(x) = world().await else { return };
    let base = agent_edits(&x).await;
    let m = ready_to_hand_over(&x).await;
    // 커밋할 때 터진다 — 그 앞의 쓰기는 모두 끝난 뒤다.
    for sql in [
        "create function sd_refuse() returns trigger language plpgsql as $$ begin raise exception 'refused'; end $$",
        "create constraint trigger sd_refuse after update of owner_account_id on agent_config \
         deferrable initially deferred for each row execute function sd_refuse()",
    ] {
        x.run(sql, &[]).await;
    }
    assert_eq!(hand_over(&x, &base, &x.a.1, &x.b.0.id).await, 500);
    assert_eq!(live(&x).await, 1);
    applied(x.plain(&m).await);
    let audits: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'setting_delegate.revoked'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(audits, 0);
}

#[tokio::test]
async fn an_owner_who_is_being_replaced_cannot_choose_the_agent() {
    let Some(x) = world().await else { return };
    // 소유자를 바꾸는 저장이 잠금을 쥔 채 아직 커밋하지 않았다.
    let mut tx = x.pool.begin().await.unwrap();
    grant_keep::lock(&mut tx, &x.bot.id).await.unwrap();
    sqlx::query("update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid")
        .bind(&x.bot.id)
        .bind(&x.b.0.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let commit = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    };
    let (given, ()) = tokio::join!(x.give(&x.a.1, &x.bot.id), commit);
    assert_eq!(given, 403);
    assert_eq!(live(&x).await, 0);
}

#[tokio::test]
async fn deleting_and_touching_a_chosen_agent_need_approval() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let (me, plain) = (x.bot.id.as_str(), x.second.id.as_str());
    assert_eq!(x.give(&x.a.1, &x.third.id).await, 200);
    let chosen = x.third.id.as_str();
    for (a, want) in [
        (Action::AgentDelete { agent: plain }, Some(CardWhy::Delete)),
        (Action::AgentRename { agent: me }, Some(CardWhy::SelfChange)),
        (
            Action::AgentBehavior { agent: me },
            Some(CardWhy::SelfChange),
        ),
        (
            Action::AgentJoin {
                agent: me,
                channel: &x.ch,
            },
            Some(CardWhy::SelfChange),
        ),
        (
            Action::AgentBehavior { agent: chosen },
            Some(CardWhy::OtherDelegate),
        ),
        (
            Action::AgentPool {
                agent: chosen,
                crosses: Some(false),
            },
            Some(CardWhy::OtherDelegate),
        ),
        (Action::AgentRename { agent: chosen }, None),
        (
            Action::AgentPool {
                agent: plain,
                crosses: Some(false),
            },
            None,
        ),
        (
            Action::AgentPool {
                agent: plain,
                crosses: Some(true),
            },
            Some(CardWhy::PoolCrosses),
        ),
        (
            Action::AgentPool {
                agent: plain,
                crosses: None,
            },
            Some(CardWhy::PoolCrosses),
        ),
        (
            Action::AgentJoin {
                agent: plain,
                channel: &x.ch,
            },
            None,
        ),
        (Action::AutomationCreate { channel: &x.ch }, None),
    ] {
        let v = x.judged(&x.bot, &m, a).await;
        assert_eq!(card(&v), want, "{a:?}: {v:?}");
        assert!(!matches!(v, Verdict::Deny(_)), "{a:?}");
    }
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[plain],
    )
    .await;
    assert_eq!(card(&x.plain(&m).await), Some(CardWhy::AdminAgent));
}

#[tokio::test]
async fn a_change_is_recorded_with_both_values_and_without_secrets() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let token = format!("ghp_{}", "a1".repeat(20));
    let mut tx = x.pool.begin().await.unwrap();
    let turn = Turn {
        agent: &x.bot.id,
        operator: &x.operator,
        cause: &m,
    };
    let basis = applied(
        judge(
            &mut tx,
            &turn,
            &Action::AgentBehavior {
                agent: &x.second.id,
            },
        )
        .await
        .unwrap(),
    );
    let (one, two) = (uuid(&x.pool).await, uuid(&x.pool).await);
    let change = |batch, name, before, after| Change {
        batch,
        action: "agent.update",
        kind: Kind::Agent,
        target: &x.second.id,
        fields: vec![
            Field {
                name,
                before,
                after,
            },
            Field {
                name: "model",
                before: json!("m1"),
                after: json!("m2"),
            },
        ],
    };
    let veil = Veil::load(&mut tx, None).await.unwrap();
    let id = record(
        &mut tx,
        &veil,
        How::Direct(&basis),
        change(
            &one,
            "instructions",
            json!("old"),
            json!(format!("use {token}")),
        ),
    )
    .await
    .unwrap()
    .id;
    record(
        &mut tx,
        &veil,
        How::Approved(&basis, &x.a.0.id),
        change(&one, "handle", json!("x"), json!("y")),
    )
    .await
    .unwrap();
    record(
        &mut tx,
        &veil,
        How::Reverted {
            by: &x.a.0.id,
            change: &id,
        },
        change(&two, "handle", json!("y"), json!("x")),
    )
    .await
    .unwrap();
    assert!(matches!(
        record(
            &mut tx,
            &veil,
            How::Direct(&basis),
            change(&two, "env", json!(1), json!(2))
        )
        .await,
        Err(RecordError::Field(_))
    ));
    tx.commit().await.unwrap();

    let rows: Vec<(String, Value, Option<String>, Option<String>)> = sqlx::query_as(
        "select how, fields, decided_by::text, cause_message_id::text from setting_change order by (how = 'direct') desc, how",
    )
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0],
        (
            "direct".into(),
            json!({ "instructions": { "withheld": true }, "model": { "before": "m1", "after": "m2" } }),
            None,
            Some(m.clone())
        )
    );
    assert_eq!(
        (rows[1].0.as_str(), rows[1].2.as_ref()),
        ("approved", Some(&x.a.0.id))
    );
    assert_eq!((rows[2].0.as_str(), rows[2].3.as_ref()), ("reverted", None));
    let whole: String = sqlx::query_scalar("select string_agg(c::text, ' ') from setting_change c")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert!(!whole.contains(&token));
    // 한 부름에서 바꾼 줄은 같은 묶음이다.
    let batches: Vec<(String, i64)> = sqlx::query_as(
        "select batch_id::text, count(*) from setting_change group by 1 order by 2 desc",
    )
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(batches, [(one, 2), (two, 1)]);
}

/// 거두기는 도는 판정·쓰기가 끝난 뒤에 선다.
#[tokio::test]
async fn withdrawing_waits_for_a_change_in_progress() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    let mut tx = x.pool.begin().await.unwrap();
    let turn = Turn {
        agent: &x.bot.id,
        operator: &x.operator,
        cause: &m,
    };
    let edit = Action::AgentBehavior {
        agent: &x.second.id,
    };
    applied(judge(&mut tx, &turn, &edit).await.unwrap());
    let revoke = x.revoke(&x.a.1, &x.bot.id);
    tokio::pin!(revoke);
    let early = tokio::time::timeout(std::time::Duration::from_millis(400), &mut revoke).await;
    assert!(early.is_err(), "revoked under a running change");
    tx.commit().await.unwrap();
    assert_eq!(revoke.await, 200);
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::NotDelegate));
}

#[tokio::test]
async fn off_refuses_everything_but_withdrawing() {
    let Some(x) = world().await else { return };
    let m = x.ready().await;
    x.run("insert into switch_value (key, scope, value) values ('HARKROOM_SETTING_CHANGE', 'all', $1)", &["off"]).await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    assert_eq!(x.plain(&m).await, Verdict::Deny(DenyWhy::Off));
    assert_eq!(x.give(&x.a.1, &x.second.id).await, 409);
    assert_eq!(x.revoke(&x.a.1, &x.bot.id).await, 200);
}

/// 쓰기 역할에 준 GRANT 로 지정·판정·기록이 된다.
#[tokio::test]
async fn the_write_role_grants_are_enough() {
    let Some(x) = world().await else { return };
    let Ok(url) = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") else {
        panic!("no write role url");
    };
    let w = PgPool::connect(&url).await.unwrap();
    let needed = [PRIVILEGES, auth_work_shadow::SHADOW_PRIVILEGES].concat();
    let missing = harkroom_server::write::missing_in(&w, &needed, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let m = x.ready().await;
    let mut tx = w.begin().await.unwrap();
    let turn = Turn {
        agent: &x.bot.id,
        operator: &x.operator,
        cause: &m,
    };
    let b = applied(
        judge(
            &mut tx,
            &turn,
            &Action::AgentBehavior {
                agent: &x.second.id,
            },
        )
        .await
        .unwrap(),
    );
    let batch = uuid(&x.pool).await;
    let c = Change {
        batch: &batch,
        action: "agent.update",
        kind: Kind::Agent,
        target: &x.second.id,
        fields: vec![Field {
            name: "model",
            before: json!("a"),
            after: json!("b"),
        }],
    };
    let veil = Veil::load(&mut tx, None).await.unwrap();
    record(&mut tx, &veil, How::Direct(&b), c).await.unwrap();
    tx.commit().await.unwrap();
}
