//! MCP `grant.delegate` 하루 상한(`DAILY_PER_PAIR` = 5, security 지적 L1)을 실제 Postgres 로 고정한다.
//! 같은 (위임한 에이전트, 받는 쪽) 쌍에 원인 없이 범위(경로)만 바꿔 6번 위임하면 다섯 번은 대기(`pending_approval`)로 쓰이고
//! 6번째는 `rate_limited` 로 거절된다 — `grant.delegate.pending` 감사 5개, 받는 쪽 대기 줄 1개(같은 범위라 upsert), 시스템 줄 0개.
//! 원인이 확인된 길(즉시 유효 판정·`grant.delegated` 감사·루트 사람을 부르는 시스템 줄 5개)은 Rust 로 아직 옮기지 않아서 이 시험에서 빠졌다.
//! 감사 기록은 append-only 라 지울 수 없으므로 이 시험만 쓰는 새 받는 쪽을 둔다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기는 그 역할(`GRANT_DELEGATE_PRIVILEGES` 만)로 돈다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::grant_delegate::{
    GRANT_DELEGATE_PRIVILEGES, GRANT_DELEGATE_SEQUENCE_PRIVILEGES, answer,
};
use serde_json::{Value, json};
use sqlx::PgPool;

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

async fn agent(admin: &PgPool, handle: &str, owner: &str) -> String {
    let id = account(admin, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&id)
    .bind(owner)
    .execute(admin)
    .await
    .unwrap();
    id
}

async fn count(admin: &PgPool, sql: &'static str, bind: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(admin)
        .await
        .unwrap()
}

async fn system_lines(admin: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from message where kind = 'system'")
        .fetch_one(admin)
        .await
        .unwrap()
}

/// 도구 답 — MCP 봉투(`content[0].text`)면 그 안의 JSON 을 꺼낸다.
fn body_of(out: &str) -> Value {
    let v: Value = serde_json::from_str(out).unwrap();
    match v.pointer("/content/0/text").and_then(Value::as_str) {
        Some(t) => serde_json::from_str(t).unwrap(),
        None => v,
    }
}

fn code_of(out: &str) -> Option<String> {
    let v = body_of(out);
    v.pointer("/error/code")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[tokio::test]
async fn sixth_delegation_to_the_same_pair_is_rate_limited() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(
        &w,
        GRANT_DELEGATE_PRIVILEGES,
        GRANT_DELEGATE_SEQUENCE_PRIVILEGES,
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "role lacks {missing:?}");

    // 루트 사람 → 위임하는 에이전트(다시 줄 수 있는 단계 1) → 이 시험만 쓰는 새 받는 쪽. 둘 다 루트 사람의 에이전트(E1).
    let root = account(&admin, "gdc-root", "human").await;
    let giver = agent(&admin, "gdc-giver", &root).await;
    let target = agent(&admin, "gdc-target", &root).await;
    let conn: String = sqlx::query_scalar(
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ('gdc-conn', $1::uuid, 'https://example.invalid', 'none', array['GET','POST']) returning id::text",
    )
    .bind(&root)
    .fetch_one(&admin)
    .await
    .unwrap();
    let scope = format!("connector:{conn}");
    sqlx::query(
        "insert into account_grant(account_id, capability, scope, granted_by, expires_at, limits, delegate_depth) \
         values ($1::uuid, 'api.call', $2, $3::uuid, now() + interval '30 days', \
                 '{\"methods\":[\"GET\"],\"pathPrefix\":\"/repos\"}'::jsonb, 1)",
    )
    .bind(&giver)
    .bind(&scope)
    .bind(&root)
    .execute(&admin)
    .await
    .unwrap();

    let me = Account {
        id: giver.clone(),
        handle: "gdc-giver".into(),
        display_name: "gdc-giver".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let system_before = system_lines(&admin).await;

    // 범위(경로)만 바꿔 6번 — 같은 위임 다시 오기(아무것도 안 함)에 걸리지 않게 매번 다르게 준다. 원인(`cause`) 없음.
    let mut outs = Vec::new();
    for i in 1..=6 {
        let args = json!({
            "to": "@gdc-target",
            "connector": "gdc-conn",
            "methods": ["GET"],
            "pathPrefix": format!("/repos/r{i}"),
            "days": 7,
        });
        let out = answer(&admin, &w, &me, &args, None)
            .await
            .unwrap_or_else(|| panic!("#{i}: Rust 가 답하지 않고 TS 로 넘겼다"));
        outs.push(out);
    }
    for (i, out) in outs.iter().take(5).enumerate() {
        let v = body_of(out);
        assert_eq!(v["pending"], json!(true), "#{}: {out}", i + 1);
        assert!(v["grantId"].is_string(), "#{}: {out}", i + 1);
    }
    assert_eq!(
        code_of(&outs[5]).as_deref(),
        Some("rate_limited"),
        "#6: {}",
        outs[5]
    );

    let pending_audits = count(
        &admin,
        "select count(*) from audit_log where action = 'grant.delegate.pending' and target = $1",
        &target,
    )
    .await;
    assert_eq!(pending_audits, 5);
    let denied: Vec<String> = sqlx::query_scalar(
        "select detail->>'code' from audit_log where action = 'grant.delegate.denied' and actor_id = $1::uuid",
    )
    .bind(&giver)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(denied, vec!["rate_limited".to_owned()]);
    // 같은 범위(연결)라 받는 쪽 줄은 하나를 덮어쓴다 — 마지막으로 쓰인 5번째 경로의 대기 줄.
    let rows: Vec<(Option<String>, String)> = sqlx::query_as(
        "select suspend_reason, limits->>'pathPrefix' from account_grant where account_id = $1::uuid and capability = 'api.call'",
    )
    .bind(&target)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![(Some("pending_approval".to_owned()), "/repos/r5".to_owned())]
    );
    let system_after = system_lines(&admin).await;
    assert_eq!(system_after - system_before, 0);
}
