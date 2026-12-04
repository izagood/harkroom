//! 원장 위임장 판정(`HARKROOM_LEDGER_MANDATE=on`, G1)이 머지 판정 길을 **끝까지** 지나는지 실제 스키마에서 본다 —
//! 임대 읽기 → 1회 승인 확인 → 관문(`resolve_for_merge`) → 줄 소모 → 감사·카드 기록·응답.
//! 판정 갈래는 프로세스 전역이라 한 시험 안에서 차례로 본다: 꺼짐 → 켜짐 + 남이 깨운 턴 → 켜짐 + 소유자가 깨운 턴.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 위임 스위치(`HARKROOM_MANDATE_ENFORCE=on`)는 `.config/nextest.toml` 의 시험별 설정이 넣는다.
use harkroom_server::core::lease_read::mandate_enforced_env;
use harkroom_server::core::ledger_mandate;
use harkroom_server::core::merge_checks::decide_with_all_pools;
use harkroom_server::core::work::{NewWork, create};
use serde_json::{Value, json};
use sqlx::PgPool;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// 판정 한 번 — 상태 코드와 응답 몸.
async fn decide(admin: &PgPool, agent: &str, operator: &str, o: &Value) -> (u16, Value) {
    let r = decide_with_all_pools(admin, agent, operator, o)
        .await
        .unwrap()
        .expect("rust answers when the switch is on");
    let status = r.status().as_u16();
    let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// 가장 새 감사 줄의 detail.
async fn last_audit(admin: &PgPool, action: &'static str, agent: &str) -> Value {
    let s: String = sqlx::query_scalar(
        "select detail::text from audit_log where action = $1 and actor_id = $2::uuid order by id desc limit 1",
    )
    .bind(action)
    .bind(agent)
    .fetch_one(admin)
    .await
    .unwrap();
    serde_json::from_str(&s).unwrap()
}

async fn count(admin: &PgPool, sql: &'static str, bind: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(admin)
        .await
        .unwrap()
}

#[tokio::test]
async fn merge_judgement_uses_the_thread_mandate_only_for_owner_woken_turns() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    assert_eq!(
        mandate_enforced_env(),
        Some(true),
        "run with HARKROOM_MANDATE_ENFORCE=on (.config/nextest.toml sets it)"
    );
    let admin = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let owner = one(&admin, HUMAN, &["lmm_owner"]).await;
    let stranger = one(&admin, HUMAN, &["lmm_stranger"]).await;
    let agent = one(&admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &["lmm_agent"]).await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let ch = one(&admin, "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text", &["lmm", &owner]).await;
    let operator = one(&admin, "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lmm', 'lmm-token-hash') returning id::text", &[&owner]).await;

    // 스레드 머리(소유자 글)와 그 머리에서 선 위임장, 그 글이 낳은 작업, 이 PR·이 머리(head) 한 번짜리 머지 줄.
    let head = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&ch, &owner],
    )
    .await;
    let mandate = one(
        &admin,
        "insert into mandate(owner_account_id, root_message_id, channel_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
        &[&owner, &head, &ch],
    )
    .await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&head)
        .bind(&mandate)
        .execute(&admin)
        .await
        .unwrap();
    create(
        &admin,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &head,
            source_message_id: Some(&head),
            assignee_account_id: Some(&agent),
            requester_account_id: Some(&owner),
            cause_account_id: Some(&owner),
            title: "root",
            ..Default::default()
        },
        Some(&owner),
    )
    .await
    .unwrap()
    .unwrap();
    let line = one(
        &admin,
        "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
         values ($1::uuid, 'merge', 'repo:acme/widgets', jsonb_build_object('pr', 7, 'head', $3::text, 'uses', 1), $2::uuid, 'button') returning id::text",
        &[&mandate, &owner, HEAD],
    )
    .await;

    // 임대 — 위임장이 실리지 않았다(원장 길이 채울 자리). 깨운 사람은 단계마다 바꾼다.
    let lease = one(
        &admin,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, principal_account_id) \
         values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, now() + interval '5 minutes', $6::uuid) returning id::text",
        &["lmm-token", &agent, &operator, &head, &ch, &owner],
    )
    .await;
    let woke_by = |who: &str| {
        let (admin, lease, who) = (admin.clone(), lease.clone(), who.to_string());
        async move {
            sqlx::query(
                "update secret_turn_lease set principal_account_id = $2::uuid where id = $1::uuid",
            )
            .bind(&lease)
            .bind(&who)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let o = json!({
        "leaseId": lease, "token": "lmm-token", "repo": "acme/widgets", "number": 7, "headSha": HEAD,
    });
    const USED: &str = "select used_count::bigint from mandate_line where id = $1::uuid";
    const CARDS: &str = "select count(*) from merge_denial where lease_id = $1::uuid and reason = 'no_mandate_line'";

    // 0. 판정 갈래가 꺼져 있으면(기본·shadow) 소유자가 깨운 턴도 지금 길 그대로 — 줄 없음 카드, 까닭 칸 없음.
    assert!(!ledger_mandate::judge_enabled());
    let (status, body) = decide(&admin, &agent, &operator, &o).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (403, Some("no_mandate_line")),
        "{body}"
    );
    let d = last_audit(&admin, "repo.merge.denied", &agent).await;
    assert_eq!(d["code"], "no_mandate_line");
    assert_eq!(d.get("ledgerWhy"), None);
    assert_eq!(count(&admin, USED, &line).await, 0);

    ledger_mandate::enable_judge();

    // 1. 켜짐 + 소유자도 맡긴 사람도 아닌 사람이 깨운 턴 — 관문에서 닫히고 `no_mandate_line` 카드로 간다. 줄은 쓰이지 않는다.
    woke_by(&stranger).await;
    let (status, body) = decide(&admin, &agent, &operator, &o).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (403, Some("no_mandate_line")),
        "{body}"
    );
    let denial = body["error"]["denialId"]
        .as_str()
        .expect("card denial id")
        .to_string();
    assert!(count(&admin, CARDS, &lease).await >= 1);
    let reason: String = sqlx::query_scalar("select reason from merge_denial where id = $1::uuid")
        .bind(&denial)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(reason, "no_mandate_line");
    let d = last_audit(&admin, "repo.merge.denied", &agent).await;
    assert_eq!(
        (&d["code"], &d["ledgerWhy"]),
        (&json!("no_mandate_line"), &json!("gate"))
    );
    assert_eq!(count(&admin, USED, &line).await, 0);
    assert_eq!(
        count(
            &admin,
            "select count(*) from audit_log where action = 'repo.merge.checked' and actor_id = $1::uuid",
            &agent
        )
        .await,
        0
    );

    // 2. 켜짐 + 소유자가 깨운 턴 — 스레드 위임장의 줄로 허락하고 감사에 `viaLedger` 를 남긴다. 줄은 한 번 쓰였다.
    woke_by(&owner).await;
    let (status, body) = decide(&admin, &agent, &operator, &o).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["allowed"], true);
    assert_eq!(body["repo"], "acme/widgets");
    assert_eq!(body["grantedBy"], json!(owner));
    assert_eq!(body["mandateLine"]["id"], json!(line));
    let d = last_audit(&admin, "repo.merge.checked", &agent).await;
    assert_eq!(d["viaLedger"], true);
    assert_eq!(d["mandateId"], json!(mandate));
    assert_eq!(d["lineId"], json!(line));
    assert_eq!(d["leaseId"], json!(lease));
    assert_eq!(d["ledgerWhy"], "ledger");
    assert_eq!(count(&admin, USED, &line).await, 1);

    // 3. 한 번짜리 줄은 다시 쓰이지 않는다 — 같은 요청을 또 보내면 관문은 지나도(`ledger`) 줄이 없어 닫힌다.
    let (status, body) = decide(&admin, &agent, &operator, &o).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (403, Some("no_mandate_line")),
        "{body}"
    );
    let d = last_audit(&admin, "repo.merge.denied", &agent).await;
    assert_eq!(d["ledgerWhy"], "ledger");
    assert_eq!(count(&admin, USED, &line).await, 1);
}
