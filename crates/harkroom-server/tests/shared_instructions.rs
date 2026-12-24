//! 공통 지시문의 저장·판 기록·읽기 API(`core/shared_instructions.rs`, 마이그레이션 266)를 실제 Postgres 와 라우트로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! - 쓰는 사람은 로그인한 소유자·관리자뿐이다 — 관리자 역할을 가진 에이전트·API 토큰도 막힌다.
//! - 저장·되돌리기는 켜기 전까지 503 이고, 본 판이 낡았으면 409 다. 되돌리면 새 판이 된다.
//! - 판의 본문은 소유자만 지우고, 지금 판은 지우지 못한다. 감사를 못 적으면 판도 남지 않는다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::shared_instructions as si;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn account(pool: &PgPool, handle: &str, kind: &str, role: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, $3 in ('owner', 'admin')) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn session(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query(
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
    )
    .bind(hash_token(token))
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    format!("Bearer {token}")
}

async fn pat(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query("insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')")
        .bind(hash_token(token))
        .bind(account)
        .execute(pool)
        .await
        .unwrap();
    format!("Bearer {token}")
}

async fn call(base: &str, m: Method, path: &str, bearer: &str, body: Value) -> (u16, Value) {
    let mut h = vec![("authorization", bearer)];
    let text = if body.is_null() {
        String::new()
    } else {
        h.push(("content-type", "application/json"));
        body.to_string()
    };
    let (s, _, b): (StatusCode, _, _) = common::send(base, m, path, &h, &text).await;
    (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
}

/// 화면처럼 미리보기를 먼저 받고 그 `token` 을 실어 저장한다.
async fn write(base: &str, m: Method, path: &str, bearer: &str, mut body: Value) -> (u16, Value) {
    let (_, p) = call(
        base,
        Method::POST,
        "/shared-instructions/preview",
        bearer,
        body.clone(),
    )
    .await;
    if p["token"].is_string() {
        body["token"] = p["token"].clone();
    }
    call(base, m, path, bearer, body).await
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

const ROOT: &str = "/shared-instructions";

#[tokio::test]
async fn revisions_are_saved_reverted_and_redacted_by_signed_in_humans_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 라우트는 운영과 같은 GRANT 만 가진 쓰기 역할로 돈다(실행기가 넘긴다).
    let wp = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    assert_eq!(
        harkroom_server::write::missing_in(&wp, si::SHARED_INSTRUCTIONS_PRIVILEGES, &[])
            .await
            .unwrap(),
        Vec::<String>::new()
    );
    let r = si::routes(
        si::SharedInstructionsState {
            write: wp,
            trust: Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        },
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(r.router).await);
    let b = base.as_str();

    let owner = account(&pool, "si-owner", "human", "owner").await;
    let admin = account(&pool, "si-admin", "human", "admin").await;
    let member = account(&pool, "si-member", "human", "member").await;
    let bot = account(&pool, "si-bot", "agent", "admin").await;
    let owner_s = session(&pool, &owner, "si-owner-s").await;
    let admin_s = session(&pool, &admin, "si-admin-s").await;
    let member_s = session(&pool, &member, "si-member-s").await;
    let bot_s = session(&pool, &bot, "si-bot-s").await;
    let bot_pat = pat(&pool, &bot, "si-bot-p").await;
    let owner_pat = pat(&pool, &owner, "si-owner-p").await;
    let save =
        |base_revision: i64, text: &str| json!({ "body": text, "baseRevision": base_revision });
    let get = |path: String, who: String| async move {
        call(b, Method::GET, &path, &who, Value::Null).await
    };

    // ── 비어 있을 때 — 앱은 아무 글도 넣지 않는다.
    let (s, v) = get(ROOT.into(), member_s.clone()).await;
    assert_eq!(s, 200);
    assert_eq!(
        (
            v["current"]["revision"].as_i64(),
            v["current"]["body"].as_str()
        ),
        (Some(0), Some(""))
    );
    assert_eq!(
        (&v["canEdit"], &v["canRedact"], &v["writable"]),
        (&json!(false), &json!(false), &json!(false))
    );
    assert_eq!(v["maxLength"], 4000);

    // ── 켜기 전에는 저장되지 않는다.
    let (s, v) = write(b, Method::PUT, ROOT, &owner_s, save(0, "early")).await;
    assert_eq!((s, code(&v)), (503, "shared_instructions_unavailable"));
    si::enable_writes();

    // ── 사람 로그인만 — 관리자 역할의 에이전트(세션이든 토큰이든)는 읽기도 쓰기도 막힌다.
    //    사람 계정의 API 토큰은 인증 층이 아예 받지 않는다(401).
    for (who, refused) in [
        (&bot_s, (403, "human_session_required")),
        (&bot_pat, (403, "human_session_required")),
        (&owner_pat, (401, "unauthorized")),
    ] {
        for (m, path, body) in [
            (Method::GET, ROOT.to_owned(), Value::Null),
            (Method::GET, format!("{ROOT}/revisions"), Value::Null),
            (Method::GET, format!("{ROOT}/revisions/1"), Value::Null),
            (Method::PUT, ROOT.to_owned(), save(0, "x")),
            (Method::POST, format!("{ROOT}/preview"), save(0, "x")),
            (Method::GET, format!("{ROOT}/receivers"), Value::Null),
            (
                Method::PUT,
                format!("{ROOT}/receivers"),
                json!({ "receivers": [], "baseRevision": 0 }),
            ),
            (
                Method::POST,
                format!("{ROOT}/revert"),
                json!({ "revision": 1, "baseRevision": 0 }),
            ),
            (
                Method::DELETE,
                format!("{ROOT}/revisions/1/body"),
                Value::Null,
            ),
        ] {
            let (s, v) = call(b, m.clone(), &path, who, body).await;
            assert_eq!((s, code(&v)), refused, "{m} {path}");
        }
    }
    let (s, v) = write(b, Method::PUT, ROOT, &member_s, save(0, "x")).await;
    assert_eq!((s, code(&v)), (403, "forbidden"));
    assert_eq!(
        call(b, Method::GET, ROOT, "Bearer nope", Value::Null)
            .await
            .0,
        401
    );

    // ── 저장 — 판 1·2. 같은 글은 판을 늘리지 않고, 낡은 판에서 온 저장은 덮지 않는다.
    let (s, v) = write(b, Method::PUT, ROOT, &owner_s, save(0, "Rule one.")).await;
    assert_eq!(
        (s, &v["saved"], &v["current"]["revision"]),
        (200, &json!(true), &json!(1))
    );
    assert_eq!(v["current"]["authorHandle"], "si-owner");
    let (_, v) = write(b, Method::PUT, ROOT, &owner_s, save(1, "Rule one.")).await;
    assert_eq!(
        (&v["saved"], &v["current"]["revision"]),
        (&json!(false), &json!(1))
    );
    let (s, v) = write(b, Method::PUT, ROOT, &admin_s, save(0, "Mine.")).await;
    assert_eq!((s, code(&v)), (409, "revision_conflict"));
    assert_eq!(v["current"]["body"], "Rule one.");
    let (s, _) = write(b, Method::PUT, ROOT, &admin_s, save(1, "Rule two.")).await;
    assert_eq!(s, 200);
    // 상한 — 4,000 은 되고 4,001 은 안 된다. 모양이 틀린 본문은 400.
    for bad in [
        save(2, &"a".repeat(4001)),
        json!({ "body": "x" }),
        json!({ "body": 1, "baseRevision": 2 }),
        json!({ "body": "x", "baseRevision": -1 }),
    ] {
        assert_eq!(write(b, Method::PUT, ROOT, &owner_s, bad).await.0, 400);
    }
    assert_eq!(
        write(b, Method::PUT, ROOT, &owner_s, save(2, &"가".repeat(4000)))
            .await
            .0,
        200
    );

    // ── 되돌리기 — 옛 글이 새 판이 되고, 저장한 사람은 되돌린 사람이다.
    let revert = |n: i64, base: i64| json!({ "revision": n, "baseRevision": base });
    let path = format!("{ROOT}/revert");
    assert_eq!(
        code(
            &write(b, Method::POST, &path, &admin_s, revert(1, 2))
                .await
                .1
        ),
        "revision_conflict"
    );
    assert_eq!(
        write(b, Method::POST, &path, &admin_s, revert(9, 3))
            .await
            .0,
        404
    );
    let (s, v) = write(b, Method::POST, &path, &admin_s, revert(1, 3)).await;
    assert_eq!(s, 200);
    assert_eq!(
        (
            &v["current"]["revision"],
            &v["current"]["body"],
            &v["current"]["revertedFrom"],
            &v["current"]["authorHandle"]
        ),
        (
            &json!(4),
            &json!("Rule one."),
            &json!(1),
            &json!("si-admin")
        )
    );

    // ── 판 목록(새것부터, 본문 없음)과 한 판.
    let (_, v) = get(format!("{ROOT}/revisions?limit=3"), member_s.clone()).await;
    let ns: Vec<i64> = v["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["revision"].as_i64().unwrap())
        .collect();
    assert_eq!((ns, &v["nextBefore"]), (vec![4, 3, 2], &json!(2)));
    assert!(v["revisions"][0].get("body").is_none());
    assert_eq!(v["revisions"][1]["length"], 4000);
    let (_, v) = get(
        format!("{ROOT}/revisions?limit=3&before=2"),
        member_s.clone(),
    )
    .await;
    assert_eq!(
        (v["revisions"].as_array().unwrap().len(), &v["nextBefore"]),
        (1, &Value::Null)
    );
    let (_, v) = get(format!("{ROOT}/revisions/2"), member_s.clone()).await;
    assert_eq!(v["revision"]["body"], "Rule two.");

    // ── 본문 지우기 — 소유자만, 지금 판은 안 된다. 지운 판으로는 되돌릴 수 없다.
    let body_of = |n: i64| format!("{ROOT}/revisions/{n}/body");
    assert_eq!(
        code(
            &call(b, Method::DELETE, &body_of(2), &admin_s, Value::Null)
                .await
                .1
        ),
        "forbidden"
    );
    assert_eq!(
        code(
            &call(b, Method::DELETE, &body_of(4), &owner_s, Value::Null)
                .await
                .1
        ),
        "current_revision"
    );
    assert_eq!(
        call(b, Method::DELETE, &body_of(9), &owner_s, Value::Null)
            .await
            .0,
        404
    );
    let (s, v) = call(b, Method::DELETE, &body_of(2), &owner_s, Value::Null).await;
    assert_eq!((s, &v["revision"]["body"]), (200, &json!("")));
    assert!(v["revision"]["redactedAt"].is_string());
    assert_eq!(
        call(b, Method::DELETE, &body_of(2), &owner_s, Value::Null)
            .await
            .0,
        200
    );
    assert_eq!(
        code(
            &write(b, Method::POST, &path, &owner_s, revert(2, 4))
                .await
                .1
        ),
        "revision_redacted"
    );

    // ── 감사 — 저장 4번, 지우기 1번. 본문은 감사에 없다.
    let audits: Vec<(String, String)> = sqlx::query_as(
        "select action, detail::text from audit_log where action like 'shared_instructions.%' order by id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let names: Vec<&str> = audits.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        names,
        [
            vec!["shared_instructions.saved"; 4],
            vec!["shared_instructions.redacted"]
        ]
        .concat()
    );
    assert!(audits.iter().all(|a| !a.1.contains("Rule")));

    // ── 감사를 못 적으면 판도 남지 않는다(한 트랜잭션).
    sqlx::query("alter table audit_log add constraint si_block check (action <> 'shared_instructions.saved') not valid")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        write(b, Method::PUT, ROOT, &owner_s, save(4, "Lost."))
            .await
            .0,
        500
    );
    let (_, v) = get(ROOT.into(), owner_s.clone()).await;
    assert_eq!(v["current"]["revision"], 4);
}
