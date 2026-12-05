//! 범위 줄(MG3)을 실제 Postgres 로 본다 — 누가 눌러야 줄이 서는지, 무엇이 줄에 고정되는지, 자동 진행이 꺼지면 회수되는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome};
use harkroom_server::core::decide_core::{Decision, lock_request};
use harkroom_server::core::decide_scope::write_with;
use harkroom_server::core::mcp::permission_scope as ps;
use harkroom_server::core::mcp::plan_auto::clear_with;
use harkroom_server::core::merge_scope::{Mode, Owners, revoke_now};
use serde_json::{Value, json};
use sqlx::PgPool;

const SCOPE: &str = "repo:acme/web";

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

struct Fix {
    owner: String,
    other: String,
    agent: String,
    channel: String,
    root: String,
    mandate: String,
}

async fn fixture(admin: &PgPool, tag: &str) -> Fix {
    let owner = account(admin, &format!("ms_owner_{tag}"), "human").await;
    let other = account(admin, &format!("ms_other_{tag}"), "human").await;
    let agent = account(admin, &format!("ms_agent_{tag}"), "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(admin)
    .await
    .unwrap();
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("ms-{tag}"))
    .fetch_one(admin)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, principal_account_id) \
         values ($1::uuid, $2::uuid, 'go', 'user', $2::uuid) returning id::text",
    )
    .bind(&channel)
    .bind(&owner)
    .fetch_one(admin)
    .await
    .unwrap();
    let mandate: String = sqlx::query_scalar(
        "insert into mandate(owner_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
    )
    .bind(&owner)
    .bind(&root)
    .bind(&channel)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&root)
    .bind(&channel)
    .bind(json!({ "managerId": agent }).to_string())
    .execute(admin)
    .await
    .unwrap();
    Fix {
        owner,
        other,
        agent,
        channel,
        root,
        mandate,
    }
}

/// 자동 진행을 켠다(범위 단계 2개) — 켠 시각(ms)을 돌려준다.
async fn auto_on(admin: &PgPool, f: &Fix) -> i64 {
    sqlx::query_scalar(
        "update thread_plan set auto_until = 's2', auto_by = $2::uuid, auto_mandate = $3::uuid, \
           auto_at = date_trunc('milliseconds', clock_timestamp()), auto_range = '{\"s1\":\"a\",\"s2\":\"b\"}'::jsonb \
         where root_id = $1::uuid returning (extract(epoch from auto_at) * 1000)::bigint",
    )
    .bind(&f.root)
    .bind(&f.owner)
    .bind(&f.mandate)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn auto_off(admin: &PgPool, f: &Fix) -> usize {
    let mut tx = admin.begin().await.unwrap();
    sqlx::query(
        "update thread_plan set auto_until = null, auto_by = null, auto_mandate = null, auto_at = null \
         where root_id = $1::uuid",
    )
    .bind(&f.root)
    .execute(&mut *tx)
    .await
    .unwrap();
    let n = revoke_now(&mut tx, &f.root, Some(&f.owner), "human")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

fn owners() -> Owners {
    Owners::parse(Some("acme"))
}

/// 청할 때 서버가 세우는 것과 같은 카드·요청 줄 — 값은 계획판 줄에서 지은 것이다.
async fn card(admin: &PgPool, f: &Fix, auto_at_ms: i64) -> (String, String, Value) {
    let doc = json!({ "managerId": f.agent });
    let row = ps::PlanRow {
        doc: &doc,
        auto_until: Some("s2"),
        auto_at_ms: Some(auto_at_ms),
        range_steps: 2,
    };
    let ready = ps::decide(
        Mode::Shadow,
        &owners(),
        "acme/web",
        &f.agent,
        Some(&row),
        auto_at_ms + 1,
    )
    .unwrap();
    let limits = ps::limits_json(&ready, &f.root);
    let meta = Value::Object(ps::card_meta(ps::request_meta(
        &f.agent,
        Some(&f.owner),
        &ready,
        &f.root,
        "r",
        "t0",
        "t1",
    )));
    let card: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, 'card', 'user', $3::uuid, $4::jsonb) returning id::text",
    )
    .bind(&f.channel)
    .bind(&f.agent)
    .bind(&f.root)
    .bind(meta.to_string())
    .fetch_one(admin)
    .await
    .unwrap();
    let req: String = sqlx::query_scalar(
        "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at) \
         values ($1::uuid, 'scope', $2, 'r', $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(&f.agent)
    .bind(SCOPE)
    .bind(&f.channel)
    .bind(&f.root)
    .bind(&card)
    .fetch_one(admin)
    .await
    .unwrap();
    (req, card, limits)
}

struct Press<'a> {
    actor: &'a str,
    option: &'a str,
    decision: Decision,
    as_owner: bool,
    mirror: Option<&'a str>,
}

async fn press(admin: &PgPool, f: &Fix, req: &str, p: Press<'_>) -> ApproveOutcome {
    let mut tx = admin.begin().await.unwrap();
    let locked = lock_request(&mut tx, req).await.unwrap().unwrap();
    let args = ApproveArgs {
        agent_id: &f.agent,
        request_id: req,
        actor_id: p.actor,
        option: p.option,
        has_once: false,
        once: None,
        bundle_message_id: None,
        mirror_message_id: p.mirror,
        chat: None,
    };
    let out = write_with(
        &mut tx,
        &locked,
        args,
        p.decision,
        p.as_owner,
        Mode::Shadow,
        &owners(),
        true,
    )
    .await
    .unwrap();
    if matches!(out, ApproveOutcome::Granted { .. }) {
        tx.commit().await.unwrap();
    }
    out
}

fn owner_press(f: &Fix) -> Press<'_> {
    Press {
        actor: &f.owner,
        option: ps::APPROVE,
        decision: Decision::ApproveScope,
        as_owner: true,
        mirror: None,
    }
}

fn code(out: &ApproveOutcome) -> &'static str {
    match out {
        ApproveOutcome::Refused { code, .. } => code,
        ApproveOutcome::Granted { .. } => "granted",
        ApproveOutcome::HandToTs => "hand",
    }
}

async fn live_lines(admin: &PgPool, f: &Fix) -> Vec<(String, String, String, Vec<String>, String)> {
    sqlx::query_as(
        "select cap, scope, via, agent_ids::text[], limits::text from mandate_line \
         where mandate_id = $1::uuid and revoked_at is null order by created_at, id",
    )
    .bind(&f.mandate)
    .fetch_all(admin)
    .await
    .unwrap()
}

async fn status(admin: &PgPool, req: &str) -> String {
    sqlx::query_scalar("select status from permission_request where id = $1::uuid")
        .bind(req)
        .fetch_one(admin)
        .await
        .unwrap()
}

#[tokio::test]
async fn only_the_owner_button_writes_one_pinned_line() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let f = fixture(&admin, "a").await;
    let at = auto_on(&admin, &f).await;
    let (req, card_id, limits) = card(&admin, &f, at).await;

    // 소유자가 아닌 사람(호출 범위가 있어도) · 다른 선택지 · 거울에서 온 누름 — 모두 쓰기 없이 거절.
    let out = press(
        &admin,
        &f,
        &req,
        Press {
            actor: &f.other,
            as_owner: false,
            ..owner_press(&f)
        },
    )
    .await;
    assert_eq!(code(&out), "forbidden");
    for (option, decision) in [
        ("approve", Decision::Approve),
        ("approve_mandate", Decision::ApproveMandate),
        ("approve_new_mandate", Decision::ApproveNewMandate),
        ("approve_once", Decision::ApproveOnce),
    ] {
        let out = press(
            &admin,
            &f,
            &req,
            Press {
                option,
                decision,
                ..owner_press(&f)
            },
        )
        .await;
        assert_eq!(code(&out), "bad_decision", "{option}");
    }
    let out = press(
        &admin,
        &f,
        &req,
        Press {
            mirror: Some(&card_id),
            ..owner_press(&f)
        },
    )
    .await;
    assert_eq!(code(&out), "bad_decision");
    assert!(live_lines(&admin, &f).await.is_empty());
    assert_eq!(status(&admin, &req).await, "pending");

    // 소유자가 카드 버튼을 누르면 줄 하나 — grant 는 없다.
    let out = press(&admin, &f, &req, owner_press(&f)).await;
    assert_eq!(code(&out), "granted");
    let lines = live_lines(&admin, &f).await;
    assert_eq!(lines.len(), 1);
    let (cap, scope, via, agents, stored) = &lines[0];
    assert_eq!(
        (cap.as_str(), scope.as_str(), via.as_str()),
        ("merge", SCOPE, "scope")
    );
    assert_eq!(agents, &vec![f.agent.clone()]);
    let stored: Value = serde_json::from_str(stored).unwrap();
    assert_eq!(stored, limits);
    assert_eq!(stored["thread"], json!(f.root));
    assert_eq!(stored["uses"], json!(4));
    assert!(stored.get("ciOverride").is_none());
    assert_eq!(status(&admin, &req).await, "granted");
    let grants: i64 =
        sqlx::query_scalar("select count(*) from account_grant where account_id = $1::uuid")
            .bind(&f.agent)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(grants, 0);
    let line_id: Option<String> = sqlx::query_scalar(
        "select meta->'permissionRequest'->>'lineId' from message where id = $1::uuid",
    )
    .bind(&card_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(line_id.is_some());
    // 이미 정해진 요청은 다시 눌러도 줄이 늘지 않는다(승인 쓰기 앞의 끝난 상태 거절은 호출자 몫 — 여기서는 줄 수만 본다).

    // 같은 회차에 다시 청해 승인하면 옛 줄은 회수되고 살아 있는 줄은 하나다.
    let (req2, _, _) = card(&admin, &f, at).await;
    let out = press(&admin, &f, &req2, owner_press(&f)).await;
    assert_eq!(code(&out), "granted");
    assert_eq!(live_lines(&admin, &f).await.len(), 1);
    let all: i64 =
        sqlx::query_scalar("select count(*) from mandate_line where mandate_id = $1::uuid")
            .bind(&f.mandate)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(all, 2);
    let audits: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'mandate.line.revoked' and detail->>'reason' = 'replaced' and detail->>'thread' = $1",
    )
    .bind(&f.root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(audits, 1);
}

#[tokio::test]
async fn auto_off_revokes_and_an_old_card_no_longer_writes() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let f = fixture(&admin, "b").await;
    let at = auto_on(&admin, &f).await;
    let (req, _, _) = card(&admin, &f, at).await;
    let (old_req, _, _) = card(&admin, &f, at).await;
    assert_eq!(
        code(&press(&admin, &f, &req, owner_press(&f)).await),
        "granted"
    );
    assert_eq!(live_lines(&admin, &f).await.len(), 1);

    // 자동 진행이 꺼지면 같은 tx 에서 회수된다.
    assert_eq!(auto_off(&admin, &f).await, 1);
    assert!(live_lines(&admin, &f).await.is_empty());
    // 꺼진 동안 옛 카드를 눌러도 줄이 서지 않는다.
    assert_eq!(
        code(&press(&admin, &f, &old_req, owner_press(&f)).await),
        "auto_off"
    );

    // 다시 켠 자동 진행은 다른 회차다 — 옛 카드는 그 회차의 값이 아니라서 거절된다.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let at2 = auto_on(&admin, &f).await;
    assert_ne!(at, at2);
    assert_eq!(
        code(&press(&admin, &f, &old_req, owner_press(&f)).await),
        "scope_changed"
    );
    assert!(live_lines(&admin, &f).await.is_empty());

    // 관리자가 바뀌면 새 회차의 카드도 서지 않는다.
    let (req3, _, _) = card(&admin, &f, at2).await;
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&f.root)
        .bind(json!({ "managerId": f.other }).to_string())
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        code(&press(&admin, &f, &req3, owner_press(&f)).await),
        "not_manager"
    );
    // 위임장 없이 켠 자동 진행에는 줄을 세울 곳이 없다.
    sqlx::query(
        "update thread_plan set doc = $2::jsonb, auto_mandate = null where root_id = $1::uuid",
    )
    .bind(&f.root)
    .bind(json!({ "managerId": f.agent }).to_string())
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(
        code(&press(&admin, &f, &req3, owner_press(&f)).await),
        "mandate_unavailable"
    );
    assert!(live_lines(&admin, &f).await.is_empty());
    assert_eq!(status(&admin, &req3).await, "pending");
}

/// 관리 에이전트가 `auto: null` 로 끄는 길 — 끄기와 같은 tx 에서 줄이 회수되고 감사가 한 줄 남는다.
#[tokio::test]
async fn manager_off_revokes_in_the_same_tx() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let f = fixture(&admin, "c").await;
    let at = auto_on(&admin, &f).await;
    let (req, _, _) = card(&admin, &f, at).await;
    assert_eq!(
        code(&press(&admin, &f, &req, owner_press(&f)).await),
        "granted"
    );
    assert_eq!(live_lines(&admin, &f).await.len(), 1);

    // 관리자가 아닌 계정은 끄지 못하고 줄도 그대로다.
    assert_eq!(
        clear_with(&admin, &f.root, &f.other, true).await.unwrap(),
        Err("not_manager")
    );
    assert_eq!(live_lines(&admin, &f).await.len(), 1);

    assert_eq!(
        clear_with(&admin, &f.root, &f.agent, true).await.unwrap(),
        Ok(true)
    );
    assert!(live_lines(&admin, &f).await.is_empty());
    let on: bool = sqlx::query_scalar(
        "select auto_until is not null from thread_plan where root_id = $1::uuid",
    )
    .bind(&f.root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(!on);
    let audits: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'mandate.line.revoked' \
           and detail->>'reason' = 'manager_off' and detail->>'thread' = $1 and actor_id = $2::uuid",
    )
    .bind(&f.root)
    .bind(&f.agent)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(audits, 1);

    // 이미 꺼져 있으면 아무것도 바꾸지 않는다.
    assert_eq!(
        clear_with(&admin, &f.root, &f.agent, true).await.unwrap(),
        Ok(false)
    );
}
