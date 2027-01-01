//! 공통 지시문이 에이전트에게 닿는 쪽(`core/shared_instructions_apply.rs`, 마이그레이션 267)을 실제 Postgres 와 라우트로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! - 비어 있으면 러너가 받는 답이 글자까지 그대로다. 있으면 `/agent/config` 에만 합쳐지고 화면이 읽는 뷰에는 섞이지 않는다.
//! - 남이 주인인 에이전트는 처음에 받지 않고, 켜는 것은 주인만 한다(끄기는 관리자도). 주인이 바뀌면 받기는 「아직 안 정함」으로 돌아간다.
//! - 받기와 지시문은 한 요청으로 저장된다.
//! - 허락은 바꾼 사람이 비밀 주인인 것만 남는다. 지시문이 함께 바뀌면 정의 저장의 규칙이다(`grant_keep.rs` — 여기서는 꺼 둔다). 이미 멈춘 허락만 있어도 감사가 남는다.
//! - 미리보기 뒤에 받는 이·허락이 바뀌면 저장이 거절되고, 감사를 못 적으면 글·받기·정지가 모두 되돌아간다.
mod common;

use axum::http::Method;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::{
    agent_config_read, agent_create, shared_instructions as si, shared_instructions_apply as ap,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn human(pool: &PgPool, handle: &str, role: &str) -> (String, String) {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner', 'admin')) returning id::text",
        &[handle, role],
    )
    .await;
    let token = format!("{handle}-s");
    one(
        pool,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day') returning 'ok'",
        &[&hash_token(&token), &id],
    )
    .await;
    (id, format!("Bearer {token}"))
}

async fn agent(pool: &PgPool, handle: &str, owner: &str, text: &str) -> (String, String) {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role) values ($1, $1, 'agent', 'member') returning id::text",
        &[handle],
    )
    .await;
    one(
        pool,
        "insert into agent_config(account_id, owner_account_id, instructions) values ($1::uuid, $2::uuid, $3) returning 'ok'",
        &[&id, owner, text],
    )
    .await;
    let token = format!("{handle}-p");
    one(
        pool,
        "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't') returning 'ok'",
        &[&hash_token(&token), &id],
    )
    .await;
    (id, format!("Bearer {token}"))
}

/// 비밀 하나와 그 허락 하나 — 허락 id.
async fn grant(pool: &PgPool, name: &str, owner: &str, agent: &str) -> String {
    let s = one(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[name, owner],
    )
    .await;
    one(
        pool,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid) returning id::text",
        &[&s, agent, owner],
    )
    .await
}

async fn live(pool: &PgPool, grant: &str) -> bool {
    one(
        pool,
        "select (suspended_at is null)::text from secret_grant where id = $1::uuid",
        &[grant],
    )
    .await
        == "true"
}

/// 주인에게 간 알림(본문, `meta.i18n`) — 커밋 뒤에 서므로 `want` 줄이 될 때까지 5초쯤 기다린다.
async fn owner_notices(pool: &PgPool, owner: &str, want: usize) -> Vec<(String, Value)> {
    let mut lines = vec![];
    for _ in 0..100 {
        lines = sqlx::query_as(
            "select m.body, m.meta->'i18n' from message m join channel c on c.id = m.channel_id and c.kind = 'dm' \
               join channel_member me on me.channel_id = c.id and me.account_id = $1::uuid \
              where m.meta ? 'sharedInstructions' order by m.seq",
        )
        .bind(owner)
        .fetch_all(pool)
        .await
        .unwrap();
        if lines.len() >= want {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    lines
}

async fn suspended_audits(pool: &PgPool, agent: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from audit_log where action = 'secret.grant.suspended' and target = $1",
    )
    .bind(agent)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn raw(base: &str, m: Method, path: &str, bearer: &str, body: &Value) -> (u16, String) {
    let mut h = vec![("authorization", bearer)];
    let text = if body.is_null() {
        String::new()
    } else {
        h.push(("content-type", "application/json"));
        body.to_string()
    };
    let (s, _, b) = common::send(base, m, path, &h, &text).await;
    (s.as_u16(), b)
}

async fn call(base: &str, m: Method, path: &str, bearer: &str, body: Value) -> (u16, Value) {
    let (s, b) = raw(base, m, path, bearer, &body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

const ROOT: &str = "/shared-instructions";

/// 미리보기 → 저장. 미리보기 답도 돌려준다.
async fn confirmed(base: &str, path: &str, bearer: &str, mut body: Value) -> (u16, Value, Value) {
    let (_, p) = call(
        base,
        Method::POST,
        &format!("{ROOT}/preview"),
        bearer,
        body.clone(),
    )
    .await;
    body["token"] = p["token"].clone();
    let (s, v) = call(base, Method::PUT, path, bearer, body).await;
    (s, v, p)
}

async fn told(base: &str, bearer: &str) -> String {
    let (s, v) = call(base, Method::GET, "/agent/config", bearer, Value::Null).await;
    assert_eq!(s, 200);
    v["instructions"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn shared_text_reaches_turns_and_only_the_savers_grants_survive() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 저장·받기 줄은 운영 GRANT 만 가진 쓰기 역할로 돈다.
    let wp = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let need = [si::SHARED_INSTRUCTIONS_PRIVILEGES, ap::APPLY_PRIVILEGES].concat();
    assert_eq!(
        harkroom_server::write::missing_in(&wp, &need, &[])
            .await
            .unwrap(),
        Vec::<String>::new()
    );
    let auth = || AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let router = si::routes(
        si::SharedInstructionsState {
            write: wp.clone(),
            trust: trust.clone(),
        },
        auth(),
        cors.clone(),
    )
    .router
    .merge(
        agent_config_read::routes(
            agent_config_read::AgentConfigState {
                read: pool.clone(),
                write: pool.clone(),
                shared: pool.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router,
    )
    .merge(
        agent_create::routes(
            agent_create::AgentCreateState {
                pool: pool.clone(),
                write: None,
                patch_write: Some(pool.clone()),
                patch_rename: false,
                patch_disable: false,
                patch_codex_sandbox: true,
                trust,
            },
            auth(),
            cors,
        )
        .router,
    );
    let base = format!("http://{}", common::serve(router).await);
    let b = base.as_str();

    let (owner, owner_s) = human(&pool, "sa-owner", "owner").await;
    let (other, other_s) = human(&pool, "sa-other", "member").await;
    let (mine, mine_t) = agent(&pool, "sa-mine", &owner, "Write docs.").await;
    let (theirs, theirs_t) = agent(&pool, "sa-theirs", &other, "Review code.").await;
    let g_mine = grant(&pool, "sa-one", &owner, &mine).await;
    let g_foreign = grant(&pool, "sa-two", &other, &mine).await;
    let g_theirs = grant(&pool, "sa-three", &other, &theirs).await;
    let patch_path = |id: &str| format!("/accounts/agents/{id}");

    // ── 비어 있으면 러너가 받는 답이 싣기를 켜기 전과 글자까지 같다.
    let (_, before) = raw(b, Method::GET, "/agent/config", &mine_t, &Value::Null).await;
    ap::enable_delivery();
    si::enable_writes();
    let (_, after) = raw(b, Method::GET, "/agent/config", &mine_t, &Value::Null).await;
    assert_eq!(before, after);
    assert!(before.contains("Write docs."));

    ap::enable_notices(harkroom_server::core::msg_post::PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    });

    // ── 저장 — 토큰이 없으면 거절하고 미리보기를 준다. 남의 에이전트는 처음에 받지 않는다.
    let first = json!({ "body": "Be brief.", "baseRevision": 0 });
    let (s, v) = call(b, Method::PUT, ROOT, &owner_s, first.clone()).await;
    assert_eq!((s, code(&v)), (409, "preview_stale"));
    let (s, _, p) = confirmed(b, ROOT, &owner_s, first).await;
    assert_eq!(s, 200);
    assert_eq!(
        (
            &p["receivers"],
            &p["agents"],
            &p["grantsKept"],
            &p["grantsSuspended"]
        ),
        (&json!(1), &json!(2), &json!(1), &json!(1))
    );
    let t = told(b, &mine_t).await;
    assert!(t.find("Be brief.").unwrap() < t.find("Write docs.").unwrap());
    assert_eq!(told(b, &theirs_t).await, "Review code.");
    // 저장한 사람의 비밀 허락은 남고, 다른 사람의 것은 멈춘다. 받지 않는 에이전트의 허락은 그대로다.
    assert!(
        live(&pool, &g_mine).await
            && !live(&pool, &g_foreign).await
            && live(&pool, &g_theirs).await
    );
    assert_eq!(
        (
            suspended_audits(&pool, &mine).await,
            suspended_audits(&pool, &theirs).await
        ),
        (1, 0)
    );

    // ── 화면이 읽는 뷰에는 섞이지 않는다 — 이름만 고쳐 저장해도 지시문은 그대로다.
    let (s, v) = call(
        b,
        Method::PATCH,
        &patch_path(&mine),
        &owner_s,
        json!({ "displayName": "Docs" }),
    )
    .await;
    assert_eq!(
        (s, &v["instructions"], &v["sharedInstructions"]),
        (200, &json!("Write docs."), &json!(true))
    );

    // ── 새로 멈춘 것이 0 이어도, 멈춘 허락이 있으면 감사가 는다.
    let (s, _, _) = confirmed(
        b,
        ROOT,
        &owner_s,
        json!({ "body": "Be kind.", "baseRevision": 1 }),
    )
    .await;
    assert_eq!((s, suspended_audits(&pool, &mine).await), (200, 2));

    // ── 미리보기 뒤에 허락이 늘면 그 저장은 거절된다.
    let body = json!({ "body": "Be exact.", "baseRevision": 2 });
    let (_, p) = call(
        b,
        Method::POST,
        "/shared-instructions/preview",
        &owner_s,
        body.clone(),
    )
    .await;
    let g_late = grant(&pool, "sa-late", &other, &mine).await;
    let mut late = body.clone();
    late["token"] = p["token"].clone();
    let (s, v) = call(b, Method::PUT, ROOT, &owner_s, late).await;
    assert_eq!(
        (s, code(&v), &v["preview"]["grantsSuspended"]),
        (409, "preview_stale", &json!(1))
    );
    assert!(live(&pool, &g_late).await);

    // ── 받기 — 주인은 자기 에이전트만 바꾼다. 켜면 전문이 실리고, 주인이 켰으니 그 사람의 허락은 남는다.
    let (_, v) = call(
        b,
        Method::GET,
        "/shared-instructions/receivers",
        &other_s,
        Value::Null,
    )
    .await;
    assert_eq!(v["agents"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&v["agents"][0]["setting"], &v["agents"][0]["receives"]),
        (&Value::Null, &json!(false))
    );
    let turn = |id: &str, on: bool| json!({ "receivers": [{ "agentId": id, "receive": on }], "baseRevision": 2 });
    let path = "/shared-instructions/receivers";
    let (s, _, _) = confirmed(b, path, &other_s, turn(&mine, false)).await;
    assert_eq!(s, 404);
    // 켜기는 주인만 — 관리자는 미리보기도, 두 저장 길도 거절된다. 함께 실은 다른 칸도 바뀌지 않는다.
    let (s, v, p) = confirmed(b, path, &owner_s, turn(&theirs, true)).await;
    assert_eq!(
        (s, code(&v), code(&p)),
        (403, "owner_required", "owner_required")
    );
    let mixed = json!({ "receivers": [{ "agentId": mine, "receive": false }, { "agentId": theirs, "receive": true }], "baseRevision": 2 });
    let (s, v, _) = confirmed(b, path, &owner_s, mixed).await;
    assert_eq!((s, code(&v)), (403, "owner_required"));
    let on = json!({ "displayName": "Taken", "instructions": "Taken.", "sharedInstructions": true, "sharedInstructionsRevision": 2 });
    let (s, v) = call(b, Method::PATCH, &patch_path(&theirs), &owner_s, on).await;
    assert_eq!((s, code(&v)), (403, "owner_required"));
    assert_eq!(told(b, &theirs_t).await, "Review code.");
    assert!(told(b, &mine_t).await.contains("Be kind.") && live(&pool, &g_theirs).await);
    assert_eq!(
        one(
            &pool,
            "select display_name from account where id = $1::uuid",
            &[&theirs]
        )
        .await,
        "sa-theirs"
    );
    let (s, _, _) = confirmed(b, path, &other_s, turn(&theirs, true)).await;
    assert_eq!(s, 200);
    assert!(told(b, &theirs_t).await.contains("Be kind.") && live(&pool, &g_theirs).await);
    // 남(소유자)이 끄면 그 에이전트 주인의 허락은 멈춘다 — 끄기도 지시문 변경이다.
    let (s, _, _) = confirmed(b, path, &owner_s, turn(&theirs, false)).await;
    assert_eq!(s, 200);
    assert_eq!(told(b, &theirs_t).await, "Review code.");
    assert!(!live(&pool, &g_theirs).await);

    // 그 변경은 주인에게 DM 한 줄로 간다(커밋 뒤, 기다리지 않는다). 주인이 스스로 켠 것과 남의 에이전트가 빠진 저장은 알리지 않는다.
    let lines = owner_notices(&pool, &other, 1).await;
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].0.contains("sa-owner") && lines[0].0.contains("비밀 허락 1개"),
        "{lines:?}"
    );
    // 앱은 이 표지로 제 언어의 문장을 그린다 — 누가, 몇, 멈춘 허락 몇.
    assert_eq!(
        lines[0].1,
        json!({ "key": "system.sharedInstructions.receiveOff",
            "args": { "actorId": owner, "agents": 1, "suspended": 1 } })
    );

    // ── 받기와 지시문을 한 요청으로 — 지시문이 바뀌므로 정의 저장의 규칙이다(남기기가 꺼져 있어 전부 멈춘다).
    let both = |rev: i64| json!({ "instructions": "Docs only.", "sharedInstructions": false, "sharedInstructionsRevision": rev });
    let (s, v) = call(b, Method::PATCH, &patch_path(&mine), &owner_s, both(1)).await;
    assert_eq!((s, code(&v)), (409, "revision_conflict"));
    assert!(told(b, &mine_t).await.contains("Write docs."));
    let (s, v) = call(b, Method::PATCH, &patch_path(&mine), &mine_t, both(2)).await;
    assert_eq!((s, code(&v)), (403, "human_session_required"));
    assert!(live(&pool, &g_mine).await);
    let n = suspended_audits(&pool, &mine).await;
    let (s, v) = call(b, Method::PATCH, &patch_path(&mine), &owner_s, both(2)).await;
    assert_eq!((s, &v["sharedInstructions"]), (200, &json!(false)));
    assert_eq!(told(b, &mine_t).await, "Docs only.");
    assert!(!live(&pool, &g_mine).await && !live(&pool, &g_late).await);
    assert_eq!(suspended_audits(&pool, &mine).await, n + 1);
    // 받기만 바꾸는 PATCH 는 완화 규칙이다.
    let g_again = grant(&pool, "sa-again", &owner, &mine).await;
    let on = json!({ "sharedInstructions": true, "sharedInstructionsRevision": 2 });
    assert_eq!(
        call(b, Method::PATCH, &patch_path(&mine), &owner_s, on)
            .await
            .0,
        200
    );
    assert!(live(&pool, &g_again).await && told(b, &mine_t).await.contains("Be kind."));

    // ── 주인과 받기는 한 요청에서 함께 바꿀 수 없다. 주인이 바뀌면 받기는 「아직 안 정함」으로 돌아간다.
    let (hand, hand_t) = agent(&pool, "sa-hand", &owner, "Hand over.").await;
    let to = |who: &Value| json!({ "ownerAccountId": who });
    let mut both = to(&json!(other));
    both["sharedInstructions"] = json!(true);
    both["sharedInstructionsRevision"] = json!(2);
    let (s, v) = call(b, Method::PATCH, &patch_path(&hand), &owner_s, both).await;
    assert_eq!((s, code(&v)), (400, "invalid_request"));
    let on = || json!({ "sharedInstructions": true, "sharedInstructionsRevision": 2 });
    let (s, v) = call(b, Method::PATCH, &patch_path(&hand), &owner_s, on()).await;
    assert_eq!(
        (s, &v["sharedInstructions"], &v["ownerAccountId"]),
        (200, &json!(true), &json!(owner))
    );
    // 같은 주인을 다시 보내면 그대로다.
    let (s, v) = call(
        b,
        Method::PATCH,
        &patch_path(&hand),
        &owner_s,
        to(&json!(owner)),
    )
    .await;
    assert_eq!((s, &v["sharedInstructions"]), (200, &json!(true)));
    let (s, v) = call(
        b,
        Method::PATCH,
        &patch_path(&hand),
        &owner_s,
        to(&json!(other)),
    )
    .await;
    assert_eq!((s, &v["sharedInstructions"]), (200, &Value::Null));
    assert_eq!(told(b, &hand_t).await, "Hand over.");
    // 이제 남의 에이전트라 관리자는 못 켜고, 새 주인은 켠다. 관리자가 끄는 것은 된다.
    let (s, v) = call(b, Method::PATCH, &patch_path(&hand), &owner_s, on()).await;
    assert_eq!((s, code(&v)), (403, "owner_required"));
    let (s, _) = call(b, Method::PATCH, &patch_path(&hand), &other_s, on()).await;
    assert_eq!(s, 200);
    assert!(told(b, &hand_t).await.contains("Be kind."));
    // 지시문까지 함께 바꾸면 끈 사람이 준 허락도 멈춘다 — 주인 알림에는 실제로 멈춘 수(둘)가 적힌다.
    grant(&pool, "sa-hand-one", &owner, &hand).await;
    grant(&pool, "sa-hand-two", &other, &hand).await;
    let off = json!({ "instructions": "Hand it over.", "sharedInstructions": false, "sharedInstructionsRevision": 2 });
    let (s, v) = call(b, Method::PATCH, &patch_path(&hand), &owner_s, off).await;
    assert_eq!((s, &v["sharedInstructions"]), (200, &json!(false)));
    let lines = owner_notices(&pool, &other, 2).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[1].1["args"],
        json!({ "actorId": owner, "agents": 1, "suspended": 2 })
    );
    // 주인 칸은 지금 주인만 바꾼다 — 관리자가 비우려 하면 거절되고 받기도 그대로다.
    let (s, v) = call(
        b,
        Method::PATCH,
        &patch_path(&hand),
        &owner_s,
        to(&Value::Null),
    )
    .await;
    assert_eq!((s, code(&v)), (403, "forbidden"));
    let kept = "select owner_account_id::text || ' ' || shared_instructions::text from agent_config where account_id = $1::uuid";
    assert_eq!(one(&pool, kept, &[&hand]).await, format!("{other} false"));
    // 주인이 스스로 비우면 받기는 「아직 안 정함」이 되어 실리지 않는다. 읽고 켤 주인이 없으니 관리자가 켠다.
    let (free, free_t) = agent(&pool, "sa-free", &owner, "No owner.").await;
    let (s, v) = call(b, Method::PATCH, &patch_path(&free), &owner_s, on()).await;
    assert_eq!((s, &v["sharedInstructions"]), (200, &json!(true)));
    let (s, v) = call(
        b,
        Method::PATCH,
        &patch_path(&free),
        &owner_s,
        to(&Value::Null),
    )
    .await;
    assert_eq!(
        (s, &v["sharedInstructions"], &v["ownerAccountId"]),
        (200, &Value::Null, &Value::Null)
    );
    assert_eq!(told(b, &free_t).await, "No owner.");
    let (s, _, _) = confirmed(b, path, &owner_s, turn(&free, true)).await;
    assert_eq!(s, 200);
    assert!(told(b, &free_t).await.contains("Be kind."));

    // ── 감사 시각은 적는 순간이다 — 트랜잭션 시작 시각이 아니다(마이그레이션 269).
    let mut tx = pool.begin().await.unwrap();
    let later: bool = sqlx::query_scalar(
        "with w as (select pg_sleep(0.02)) insert into audit_log(action) select 'sa.clock' from w returning at > now()",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert!(later);

    // ── 감사를 못 적으면 글도 정지도 되돌아간다(한 트랜잭션).
    let g_last = grant(&pool, "sa-last", &other, &mine).await;
    sqlx::query("alter table audit_log add constraint sa_block check (action <> 'secret.grant.suspended') not valid")
        .execute(&pool)
        .await
        .unwrap();
    let (s, _, _) = confirmed(
        b,
        ROOT,
        &owner_s,
        json!({ "body": "Lost.", "baseRevision": 2 }),
    )
    .await;
    assert_eq!(s, 500);
    assert!(live(&pool, &g_last).await && told(b, &mine_t).await.contains("Be kind."));
    let off = json!({ "instructions": "Gone.", "sharedInstructions": false, "sharedInstructionsRevision": 2 });
    assert_eq!(
        call(b, Method::PATCH, &patch_path(&mine), &owner_s, off)
            .await
            .0,
        500
    );
    let t = told(b, &mine_t).await;
    assert!(t.contains("Docs only.") && t.contains("Be kind.") && live(&pool, &g_last).await);

    // ── 공통 지시문을 못 읽으면 규칙 없이 도는 대신 실패한다.
    sqlx::query("alter table shared_instructions_revision rename to sa_moved")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(b, Method::GET, "/agent/config", &mine_t, Value::Null)
            .await
            .0,
        500
    );
}

/// 쓰기 풀이 다 차 있어도 러너는 설정(공통 지시문 포함)을 받는다 — 턴이 시작될 때 필요한 값이다.
/// 설정을 바꾼 바로 뒤에는 바뀐 값을 받는다(읽기 풀도 같은 DB 를 본다).
#[tokio::test]
async fn config_is_served_while_the_write_pool_is_full() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(300))
        .connect(&url)
        .await
        .unwrap();
    let shared = agent_config_read::shared_pool(&pool, &write).await;
    let router = agent_config_read::routes(
        agent_config_read::AgentConfigState {
            read: pool.clone(),
            write: write.clone(),
            shared,
        },
        AuthPools {
            read: pool.clone(),
            write: Some(write.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    )
    .router;
    let base = format!("http://{}", common::serve(router).await);
    let (owner, _) = human(&pool, "cw-owner", "owner").await;
    let (_, bearer) = agent(&pool, "cw-agent", &owner, "Write docs.").await;
    let save = async |rev: &str, body: &str| {
        one(
            &pool,
            "insert into shared_instructions_revision(revision, body, author_id) values ($1::int, $2, $3::uuid) returning 'ok'",
            &[rev, body, &owner],
        )
        .await
    };
    ap::enable_delivery();
    save("1", "Be brief.").await;

    let held = write.acquire().await.unwrap();
    assert!(told(&base, &bearer).await.contains("Be brief."));
    save("2", "Be kind.").await;
    let now = told(&base, &bearer).await;
    assert!(now.contains("Be kind.") && !now.contains("Be brief."));
    drop(held);
}

/// 읽기 역할이 공통 지시문 표를 못 읽으면 전처럼 쓰기 풀에서 읽는다.
#[tokio::test]
async fn config_falls_back_to_the_write_role_without_the_grant() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write = PgPool::connect(&url).await.unwrap();
    let role = format!("cfg_ro_{}", std::process::id());
    for sql in [
        format!("create role {role} nologin"),
        format!("grant select on account, agent_config to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&write)
            .await
            .unwrap();
    }
    let read = |r: String| {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(move |c, _| {
                let sql = format!("set role {r}");
                Box::pin(async move {
                    sqlx::query(sqlx::AssertSqlSafe(sql))
                        .execute(c)
                        .await
                        .map(|_| ())
                })
            })
            .connect_lazy(&url)
            .unwrap()
    };
    // 고른 풀은 연결 상한으로 알아본다(읽기 1 · 쓰기 기본값).
    let max = async |r: String| {
        agent_config_read::shared_pool(&read(r), &write)
            .await
            .options()
            .get_max_connections()
    };
    let before = max(role.clone()).await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "grant select on shared_instructions_revision to {role}"
    )))
    .execute(&write)
    .await
    .unwrap();
    let after = max(role.clone()).await;
    sqlx::query(sqlx::AssertSqlSafe(format!("drop owned by {role}")))
        .execute(&write)
        .await
        .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("drop role {role}")))
        .execute(&write)
        .await
        .unwrap();
    assert_eq!((before, after), (write.options().get_max_connections(), 1));
}
