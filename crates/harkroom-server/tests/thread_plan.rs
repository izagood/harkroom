//! 계획판 자동 진행 깨움(`loops::thread_plan_auto::wake`, P5)을 실제 Postgres 로 본다 — 깨움 글이 관리 에이전트의 inbox 에 닿는지,
//! 그리고 위임장 유효성 문장이 `THREAD_PLAN_PRIVILEGES` 의 칸 단위 GRANT 만으로 도는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mandate_line_write::valid_owner_sql;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::loops::thread_plan::THREAD_PLAN_PRIVILEGES;
use harkroom_server::loops::thread_plan_auto::{plan_auto_range_of, wake};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// 깨움 글 한 줄 — id·작성자·principal·위임 키·meta.
type Posted = (String, String, Option<String>, Option<String>, Value);

struct Fx {
    human: String,
    manager: String,
    ch: String,
    mandate: String,
}

/// 사람·관리 에이전트·채널(둘 다 멤버)·사람이 켠 자동화 위임장 하나.
async fn fixture(admin: &PgPool, tag: &str) -> Fx {
    let human = one(
        admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[&format!("tp_h_{tag}")],
    )
    .await;
    let manager = one(
        admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[&format!("tp_m_{tag}")],
    )
    .await;
    let ch = one(
        admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[&format!("thread-plan-rs-{tag}")],
    )
    .await;
    for who in [&human, &manager] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(who)
        .execute(admin)
        .await
        .unwrap();
    }
    let auto = one(
        admin,
        "insert into automation(owner_id, channel_id, name, body, trigger, enabled, approved_at) \
         values ($1::uuid, $2::uuid, 'plan probe', 'b', '{\"kind\":\"webhook\"}', true, now()) returning id::text",
        &[&human, &ch],
    )
    .await;
    let mandate = one(
        admin,
        "insert into mandate(owner_account_id, channel_id, automation_id) values ($1::uuid, $2::uuid, $3::uuid) returning id::text",
        &[&human, &ch, &auto],
    )
    .await;
    Fx {
        human,
        manager,
        ch,
        mandate,
    }
}

/// 깨움 → 관리 에이전트 inbox. 글 하나가 나가고, principal·위임 키 도장이 찍히고, 깨운 단계가 `auto_woken` 에 남는다.
/// 같은 판을 다시 돌려도 이미 깨운 단계라 글이 늘지 않는다.
#[tokio::test]
async fn wake_reaches_manager_inbox() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "wake").await;
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let doc = json!({
        "managerId": fx.manager,
        "steps": [
            { "id": "s1", "title": "첫 단계", "state": "pending", "dependsOn": [] },
            { "id": "s2", "title": "둘째", "state": "pending", "dependsOn": ["s1"] }
        ]
    });
    let range = Value::Object(plan_auto_range_of(&doc, "s2"));
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc, auto_until, auto_source, auto_by, auto_mandate, auto_at, auto_range) \
         values ($1::uuid, $2::uuid, $3::jsonb, 's2', $1::uuid, $4::uuid, $5::uuid, now(), $6::jsonb)",
    )
    .bind(&root)
    .bind(&fx.ch)
    .bind(doc.to_string())
    .bind(&fx.human)
    .bind(&fx.mandate)
    .bind(range.to_string())
    .execute(&admin)
    .await
    .unwrap();

    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    wake(&st, &root).await.unwrap();

    let posted: Vec<Posted> = sqlx::query_as(
        "select id::text, author_id::text, principal_account_id::text, mandate_id::text, meta \
           from message where thread_root_id = $1::uuid and meta ? 'planAuto'",
    )
    .bind(&root)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(posted.len(), 1, "깨움 글은 하나: {posted:?}");
    let (msg, author, principal, mandate, meta) = &posted[0];
    assert_eq!(author, &fx.human, "깨움 글의 작성자는 켠 사람");
    assert_eq!(
        principal.as_deref(),
        Some(fx.human.as_str()),
        "principal 도장"
    );
    assert_eq!(
        mandate.as_deref(),
        Some(fx.mandate.as_str()),
        "위임 키 도장"
    );
    assert_eq!(
        meta["planAuto"]["stepIds"],
        json!(["s1"]),
        "ready 인 s1 만 깨운다"
    );

    let inbox: Vec<String> =
        sqlx::query_scalar(
            "select account_id::text from inbox where message_id = $1::uuid \
             union all select account_id::text from wake where message_id = $1::uuid and state <> 'canceled'",
        )
            .bind(msg)
            .fetch_all(&admin)
            .await
            .unwrap();
    assert!(
        inbox.contains(&fx.manager),
        "관리 에이전트 inbox 에 닿아야 한다: {inbox:?}"
    );

    let (until, woken): (Option<String>, Value) =
        sqlx::query_as("select auto_until, auto_woken from thread_plan where root_id = $1::uuid")
            .bind(&root)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(until.as_deref(), Some("s2"), "닿았으니 켜진 채로 남는다");
    assert!(woken.get("s1").is_some(), "깨운 단계 표시: {woken}");

    // 다시 돌려도 이미 깨운 단계라 글이 늘지 않는다.
    wake(&st, &root).await.unwrap();
    let n: i64 = sqlx::query_scalar(
        "select count(*) from message where thread_root_id = $1::uuid and meta ? 'planAuto'",
    )
    .bind(&root)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(n, 1, "두 번째 깨움은 글을 더 쓰지 않는다");
    println!("thread_plan wake: 관리 에이전트 inbox 1건 · principal·mandate 도장 · 재실행 멱등");
}

/// 위임장 유효성 문장(골든 `grant_valid_mandate_owner`)이 `THREAD_PLAN_PRIVILEGES` 의 칸 단위 GRANT 만으로 도는지 —
/// automation 4칸이 빠지면 위임장 있는 판의 깨우기가 permission denied 로 멈춘다(security #2391 메모 1).
/// 표 단위 SELECT·수신 비밀 칸은 주지 않는다. CI 의 쓰기 역할은 `pg_read_all_data` 라 이것을 못 보므로 여기서 역할을 직접 만든다.
#[tokio::test]
async fn valid_owner_runs_with_thread_plan_privileges_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "grant").await;
    let role = format!("tp_gp_{}", fx.ch.replace('-', ""));
    for sql in [
        format!("create role {role} nologin"),
        format!("grant usage on schema public to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&admin)
            .await
            .unwrap();
    }
    for (obj, privilege) in THREAD_PLAN_PRIVILEGES {
        let grant = match obj.split_once('.') {
            Some((table, column)) => format!("grant {privilege} ({column}) on {table} to {role}"),
            None => format!("grant {privilege} on {obj} to {role}"),
        };
        sqlx::query(sqlx::AssertSqlSafe(grant))
            .execute(&admin)
            .await
            .unwrap();
    }
    let table_select: bool =
        sqlx::query_scalar("select has_table_privilege($1, 'automation', 'SELECT')")
            .bind(&role)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert!(
        !table_select,
        "automation 표 단위 SELECT 는 요구하지 않는다"
    );
    for secret in ["ingress_token_hash", "ingress_secret_enc"] {
        let can: bool =
            sqlx::query_scalar("select has_column_privilege($1, 'automation', $2, 'SELECT')")
                .bind(&role)
                .bind(secret)
                .fetch_one(&admin)
                .await
                .unwrap();
        assert!(!can, "{secret} 는 SELECT 를 주지 않는다");
    }

    let mut tx = admin.begin().await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("set local role {role}")))
        .execute(&mut *tx)
        .await
        .unwrap();
    let got: Option<(String,)> = sqlx::query_as(valid_owner_sql())
        .bind(&fx.mandate)
        .bind("1970-01-01T00:00:00Z")
        .fetch_optional(&mut *tx)
        .await
        .expect("THREAD_PLAN_PRIVILEGES 만으로 유효성 문장이 돌아야 한다");
    tx.rollback().await.unwrap();
    assert_eq!(got.map(|g| g.0), Some(fx.human.clone()));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "drop owned by {role}; drop role {role}"
    )))
    .execute(&admin)
    .await
    .ok();
    println!("thread_plan: 위임장 유효성 문장이 칸 단위 GRANT 만으로 통과");
}

/// 계획판을 쓰는 에이전트 계정 — `Account` 는 도구 답이 읽는 칸만 채운다.
fn agent_account(id: &str, handle: &str) -> harkroom_server::auth::Account {
    harkroom_server::auth::Account {
        id: id.into(),
        handle: handle.into(),
        display_name: handle.into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

/// `n` 단계짜리 계획 — 제목은 한글 120자(칸 상한 가득), 단계마다 PR 링크 하나.
fn big_plan(manager: &str, n: usize) -> Value {
    let title = "가".repeat(120);
    let steps: Vec<Value> = (1..=n)
        .map(|i| {
            json!({
                "id": format!("s{i}"), "title": title, "state": "done", "dependsOn": [],
                "links": [{ "kind": "pr", "repo": "example/repo", "number": i }],
            })
        })
        .collect();
    json!({ "managerId": manager, "groups": [], "steps": steps })
}

async fn plan_row(admin: &PgPool, root: &str) -> (i64, i64, Value) {
    let (rev, bytes, doc): (i64, i64, String) = sqlx::query_as(
        "select rev::int8, octet_length(doc::text)::int8, doc::text from thread_plan where root_id = $1::uuid",
    )
    .bind(root)
    .fetch_one(admin)
    .await
    .unwrap();
    (rev, bytes, serde_json::from_str(&doc).unwrap())
}

/// 마이그레이션 209 — DB 의 64KiB 제약이 없다(전체 상한은 서비스 검증의 1MiB). 64KiB 를 넘는 계획판에 `thread.plan.item` 으로 단계 추가·링크 추가·제목 늘리기가
/// 되고(앞에서는 DB 제약 위반이 `internal` 로 나왔다), 개수 상한(단계 1,000)은 그대로 `limit_exceeded` 로 막는다.
#[tokio::test]
async fn item_writes_pass_on_a_plan_larger_than_64k() {
    use harkroom_server::core::mcp::plan_write::answer_item;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let checks: i64 = sqlx::query_scalar(
        "select count(*)::int8 from pg_constraint where conrelid = 'thread_plan'::regclass and contype = 'c' \
           and pg_get_constraintdef(oid) like '%octet_length%'",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(checks, 0, "thread_plan 에 문서 크기 제약이 남아 있다");

    let fx = fixture(&admin, "big").await;
    let me = agent_account(&fx.manager, "tp_m_big");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    // 단계 400개 × (제목 360바이트 + 링크) ≈ 190KB — 옛 상한의 약 3배(195KB).
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(big_plan(&fx.manager, 400).to_string())
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let (rev0, bytes0, _) = plan_row(&admin, &root).await;
    assert!(
        bytes0 > 2 * 65536,
        "fixture 가 64KiB 를 충분히 넘지 않는다: {bytes0}"
    );

    // ① 단계 추가.
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "title": "새 단계" }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "단계 추가: {out}");
    let (rev1, bytes1, doc1) = plan_row(&admin, &root).await;
    assert_eq!(rev1, rev0 + 1);
    assert!(bytes1 > bytes0);
    assert_eq!(doc1["steps"].as_array().unwrap().len(), 401);

    // ② 링크 추가.
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "id": "s1",
                 "addLinks": [{ "kind": "pr", "repo": "example/other", "number": 7 }] }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "링크 추가: {out}");
    let (rev2, _, doc2) = plan_row(&admin, &root).await;
    assert_eq!(rev2, rev1 + 1);
    let s1 = doc2["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "s1")
        .unwrap();
    assert_eq!(s1["links"].as_array().unwrap().len(), 2);

    // ③ 제목 늘리기(새 단계의 짧은 제목 → 상한 가득).
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "id": "s401", "title": "나".repeat(120) }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "제목 늘리기: {out}");
    assert_eq!(plan_row(&admin, &root).await.0, rev2 + 1);

    // ④ 칸 상한은 그대로 — 제목 121자는 입력 꼴에서 떨어진다(Rust 가 답하지 않는다 = 저장 안 됨).
    let over = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "id": "s401", "title": "나".repeat(121) }),
    )
    .await;
    assert!(over.is_none_or(|o| !o.contains(r#"\"ok\":true"#)));
    assert_eq!(
        plan_row(&admin, &root).await.0,
        rev2 + 1,
        "칸 상한을 넘긴 쓰기가 저장됐다"
    );

    // ⑤ 개수 상한도 그대로 — 단계 1,000개(약 480KB)까지는 쓰이고 1,001번째는 이름 있는 코드로 막힌다.
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&root)
        .bind(big_plan(&fx.manager, 1000).to_string())
        .execute(&admin)
        .await
        .unwrap();
    let rev3 = plan_row(&admin, &root).await.0;
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "id": "s1000", "state": "active" }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(
        out.contains(r#"\"ok\":true"#),
        "단계 1,000개 판의 상태 바꾸기: {out}"
    );
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "title": "넘치는 단계" }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(
        out.contains("limit_exceeded") && !out.contains("internal"),
        "1,001번째 단계: {out}"
    );
    assert_eq!(plan_row(&admin, &root).await.0, rev3 + 1);

    // ⑥ 문서 전체 상한(1MiB)은 서비스 검증이 이름 있는 코드로 막는다 — DB 오류(`internal`)가 아니다.
    let mut huge = big_plan(&fx.manager, 1000);
    for s in huge["steps"].as_array_mut().unwrap() {
        s["state"] = json!("blocked");
        s["blockedReason"] = json!("막".repeat(300));
    }
    assert!(huge.to_string().len() > 1024 * 1024);
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&root)
        .bind(huge.to_string())
        .execute(&admin)
        .await
        .unwrap();
    let rev4 = plan_row(&admin, &root).await.0;
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "step", "id": "s1", "title": "다".repeat(120) }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(
        out.contains("limit_exceeded") && out.contains("size") && !out.contains("internal"),
        "1MiB 넘는 판: {out}"
    );
    assert_eq!(
        plan_row(&admin, &root).await.0,
        rev4,
        "상한을 넘긴 판이 저장됐다"
    );
}

/// HD1′ — 보류 칸. `thread.plan.item` 으로 `hold`·`reviewAt` 을 적으면 서버가 `heldAt` 을 찍고, 같은 까닭을 다시 쓰면 그 때를 잇고,
/// `hold: null` 이면 세 칸이 다 사라진다. 입력으로 준 `heldAt` 은 저장되지 않는다.
#[tokio::test]
async fn hold_is_stamped_kept_and_cleared_by_item_writes() {
    use harkroom_server::core::mcp::plan_write::answer_item;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "hold").await;
    let me = agent_account(&fx.manager, "tp_m_hold");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(
            json!({ "goal": "g", "managerId": fx.manager, "groups": [], "steps": [
                { "id": "s1", "title": "a", "state": "pending", "links": [], "dependsOn": [] },
            ] })
            .to_string(),
        )
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let write = |args: Value| {
        let (admin, me) = (admin.clone(), me.clone());
        async move {
            answer_item(&admin, &admin, None, &me, &args)
                .await
                .expect("rust 가 답한다")
        }
    };

    let out = write(json!({
        "threadRootId": root, "id": "s1", "hold": "다음 주에", "reviewAt": "2030-01-01T09:00:00+09:00",
        "heldAt": "1999-01-01T00:00:00Z",
    }))
    .await;
    assert!(out.contains(r#"\"ok\":true"#), "보류 적기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    let s = &doc["steps"][0];
    assert_eq!(s["hold"], "다음 주에");
    assert_eq!(s["reviewAt"], "2030-01-01T00:00:00.000Z");
    let held_at = s["heldAt"].as_str().expect("heldAt 을 찍는다").to_string();
    assert!(held_at.starts_with("20") && held_at != "1999-01-01T00:00:00Z");

    // 다른 칸만 고치거나 같은 까닭을 다시 적어도 적은 때는 그대로다.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    write(json!({ "threadRootId": root, "id": "s1", "title": "b", "hold": "다음 주에" })).await;
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(doc["steps"][0]["heldAt"], held_at.as_str());

    // 까닭이 바뀌면 다시 찍는다.
    write(json!({ "threadRootId": root, "id": "s1", "hold": "배포 뒤에" })).await;
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_ne!(doc["steps"][0]["heldAt"], held_at.as_str());

    // 풀면 세 칸이 다 사라진다.
    let out = write(json!({ "threadRootId": root, "id": "s1", "hold": null })).await;
    assert!(out.contains(r#"\"ok\":true"#), "보류 풀기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    let s = doc["steps"][0].as_object().unwrap();
    assert!(
        !s.contains_key("hold") && !s.contains_key("heldAt") && !s.contains_key("reviewAt"),
        "{s:?}"
    );

    // 그룹에는 못 적는다.
    write(json!({ "threadRootId": root, "type": "group", "title": "묶음" })).await;
    let out = write(json!({ "threadRootId": root, "id": "g1", "hold": "x" })).await;
    assert!(out.contains("field_not_for_type"), "{out}");
    println!("thread_plan: 보류 칸 — 적은 때 찍기·잇기·풀기");
}

/// TC8 — 단계 인계 칸. `thread.plan.item` 으로 적으면 쓴 이·때를 서버가 찍고, 통째 쓰기(`thread.plan`)가 칸을 빼면 앞 판 인계를
/// 잇고, `message.report` 의 `planStepId` + 「남은 것」은 그 단계를 done 으로 바꾸며 인계 칸을 보고한 에이전트 이름으로 덮는다.
#[tokio::test]
async fn handoff_is_stamped_carried_and_filled_by_report() {
    use harkroom_server::core::mcp::msg_post::answer_report;
    use harkroom_server::core::mcp::plan_write::{answer_item, answer_set};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "handoff").await;
    let me = agent_account(&fx.manager, "tp_m_handoff");
    let mate_id = one(
        &admin,
        "insert into account(handle, display_name, kind) values ('tp_mate_handoff', 'tp_mate_handoff', 'agent') returning id::text",
        &[],
    )
    .await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&fx.ch)
        .bind(&mate_id)
        .execute(&admin)
        .await
        .unwrap();
    let mate = agent_account(&mate_id, "tp_mate_handoff");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(
            json!({ "goal": "g", "managerId": fx.manager, "groups": [], "steps": [
                { "id": "s1", "title": "a", "state": "active", "assigneeId": mate_id, "links": [], "dependsOn": [] },
                { "id": "s2", "title": "b", "state": "pending", "links": [], "dependsOn": ["s1"] },
            ] })
            .to_string(),
        )
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();

    // ⓪ TC13 — 인계를 쓰려면 ifRev 가 필수다. 첫 거절이 지금 rev·지금 인계(없으면 null)를 알려 준다.
    let refused = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "id": "s2", "handoff": "head abc · 다음 CI" }),
    )
    .await
    .expect("rust 가 답한다");
    let text: Value = serde_json::from_str(&refused).unwrap();
    let inner: Value = serde_json::from_str(text["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(inner["error"]["code"], "rev_required", "{refused}");
    assert_eq!(inner["error"]["id"], "s2");
    assert_eq!(inner["error"]["handoff"], Value::Null);
    let rev = inner["error"]["rev"].as_i64().expect("rev");
    assert_eq!(rev, plan_row(&admin, &root).await.0, "지금 rev 를 싣는다");
    assert!(
        plan_row(&admin, &root).await.2["steps"][1]
            .get("handoff")
            .is_none(),
        "거절은 쓰지 않는다"
    );

    // ① 단계 고치기로 적는다 — 꾸민 handoffBy·handoffAt 은 버리고 서버가 찍는다.
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({
            "threadRootId": root, "id": "s2", "handoff": "head abc · 다음 CI",
            "handoffBy": mate_id, "handoffAt": "1999-01-01T00:00:00Z", "ifRev": rev,
        }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "인계 적기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    let s2 = &doc["steps"][1];
    assert_eq!(s2["handoff"], "head abc · 다음 CI");
    assert_eq!(s2["handoffBy"], fx.manager.as_str());
    let at = s2["handoffAt"]
        .as_str()
        .expect("handoffAt 을 찍는다")
        .to_string();
    assert!(at.starts_with("20"));

    // ② 통째 쓰기가 handoff 키를 빼면 앞 판 인계를 잇는다(쓴 이·때도 그대로).
    let mut full = doc.clone();
    for st in full["steps"].as_array_mut().unwrap() {
        let o = st.as_object_mut().unwrap();
        for k in ["handoff", "handoffBy", "handoffAt"] {
            o.remove(k);
        }
    }
    full["goal"] = json!("g2");
    // 판 대조(`ifUpdatedAt`)가 필요하다 — 첫 거절이 지금 판의 updatedAt 을 알려 준다.
    let refused = answer_set(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "plan": full }),
    )
    .await
    .expect("rust 가 답한다");
    let text: Value = serde_json::from_str(&refused).unwrap();
    let inner: Value = serde_json::from_str(text["content"][0]["text"].as_str().unwrap()).unwrap();
    let guard = inner["error"]["updatedAt"]
        .as_str()
        .expect("guard_required 의 updatedAt")
        .to_string();
    let out = answer_set(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "plan": full, "ifUpdatedAt": guard }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "통째 쓰기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(doc["goal"], "g2");
    assert_eq!(doc["steps"][1]["handoff"], "head abc · 다음 CI");
    assert_eq!(doc["steps"][1]["handoffBy"], fx.manager.as_str());
    assert_eq!(doc["steps"][1]["handoffAt"], at.as_str());

    // ③ 보고의 「남은 것」 → 그 단계 done + 인계 칸(보고한 에이전트가 쓴 이).
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: true,
    };
    let args = json!({
        "channelId": fx.ch, "threadRootId": root, "body": "끝", "checks": ["시험"],
        "remaining": ["서버 판올림 필요", "s30 대조"], "planStepId": "s1",
    });
    let out = answer_report(&st, &mate, &args, None, None, false)
        .await
        .expect("reported");
    assert!(!out.contains("\"isError\":true"), "{out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    let s1 = &doc["steps"][0];
    assert_eq!(s1["state"], "done");
    assert_eq!(s1["handoff"], "· 서버 판올림 필요\n· s30 대조");
    assert_eq!(s1["handoffBy"], mate_id.as_str());

    // ④ 「남은 것」 없는 보고는 있던 인계를 건드리지 않는다.
    let args = json!({
        "channelId": fx.ch, "threadRootId": root, "body": "끝2", "checks": ["시험"], "planStepId": "s2",
    });
    answer_report(&st, &mate, &args, None, None, false)
        .await
        .expect("reported");
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(doc["steps"][1]["state"], "done");
    assert_eq!(doc["steps"][1]["handoff"], "head abc · 다음 CI");
    assert_eq!(doc["steps"][1]["handoffBy"], fx.manager.as_str());

    // ⑤′ 낡은 판으로 덮으려 하면 rev_conflict — 지금 rev 와 그 단계의 지금 인계를 같이 준다.
    let (rev, _, _) = plan_row(&admin, &root).await;
    let refused = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "id": "s1", "handoff": "덮기", "ifRev": rev - 1 }),
    )
    .await
    .expect("rust 가 답한다");
    let text: Value = serde_json::from_str(&refused).unwrap();
    let inner: Value = serde_json::from_str(text["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(inner["error"]["code"], "rev_conflict", "{refused}");
    assert_eq!(inner["error"]["rev"], rev);
    assert_eq!(inner["error"]["handoff"], "· 서버 판올림 필요\n· s30 대조");

    // ⑤ null 로 지우면 세 칸이 다 사라진다(지우기도 ifRev 대조).
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "id": "s1", "handoff": null, "ifRev": rev }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "인계 지우기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    let o = doc["steps"][0].as_object().unwrap();
    assert!(
        !o.contains_key("handoff") && !o.contains_key("handoffBy") && !o.contains_key("handoffAt"),
        "{o:?}"
    );
    println!("thread_plan: 인계 칸 — 찍기·잇기·보고 연동·지우기");
}

/// 마이그레이션 211 — 요약 칸(`digest`)으로 센 진행률·파생 상태가 문서로 센 것과 같고, 요약에는 판정이 읽는 칸만 있다.
/// 문서를 고치면 DB 가 요약을 다시 만든다(생성 칸). 꼴이 어긋난 문서(null·배열 아님)도 쓰기를 막지 않는다.
#[tokio::test]
async fn digest_column_counts_the_same_as_the_doc() {
    use harkroom_server::core::msg_list::{
        Linked, Progress, derive_plan, linked_roots, plan_progress,
    };
    use std::collections::HashMap;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "digest").await;
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let child = "11111111-1111-4111-8111-111111111111";
    let doc = json!({
        "goal": "목표", "managerId": fx.manager, "next": "다음",
        "groups": [
            { "id": "g1", "title": "묶음 하나", "dependsOn": [] },
            { "id": "g2", "title": "연결", "linkedRootId": child, "dependsOn": ["g1"] },
            { "id": "g3", "title": "뒤", "dependsOn": ["g2", "s1"] },
        ],
        "steps": [
            { "id": "s1", "title": "가".repeat(120), "state": "done", "groupId": "g1", "dependsOn": [],
              "links": [{ "kind": "pr", "repo": "example/repo", "number": 1 }] },
            { "id": "s2", "title": "둘", "state": "active", "groupId": "g1", "dependsOn": ["s1"], "assigneeId": fx.manager },
            { "id": "s3", "title": "셋", "state": "blocked", "groupId": "g3", "dependsOn": [], "blockedReason": "까닭" },
            { "id": "s4", "title": "넷", "state": "pending", "groupId": "g3", "dependsOn": ["s3"], "hold": "보류" },
            { "id": "s5", "title": "다섯", "state": "pending", "dependsOn": ["g2"] },
            { "id": "s6", "title": "여섯", "state": "pending", "dependsOn": [] },
        ],
    });
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(doc.to_string())
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let read = || async {
        let (digest, bytes, real): (String, i32, i32) = sqlx::query_as(
            "select digest::text, doc_bytes, octet_length(doc::text) from thread_plan where root_id = $1::uuid",
        )
        .bind(&root)
        .fetch_one(&admin)
        .await
        .unwrap();
        assert_eq!(bytes, real, "doc_bytes 가 문서 크기와 다르다");
        serde_json::from_str::<Value>(&digest).unwrap()
    };
    let digest = read().await;
    // 요약에는 판정이 읽는 칸만 있다 — 글(제목·사유·링크·담당)은 없다.
    let keys = |v: &Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(keys(&digest), ["groups", "steps"]);
    for g in digest["groups"].as_array().unwrap() {
        assert_eq!(keys(g), ["dependsOn", "id", "linkedRootId"]);
    }
    for s in digest["steps"].as_array().unwrap() {
        assert_eq!(keys(s), ["dependsOn", "groupId", "id", "state"]);
    }
    let ids = |v: &Value, k: &str| -> Vec<String> {
        v[k].as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        ids(&digest, "steps"),
        ids(&doc, "steps"),
        "단계 순서가 문서와 다르다"
    );
    assert_eq!(ids(&digest, "groups"), ids(&doc, "groups"));
    assert_eq!(linked_roots(&digest), linked_roots(&doc));
    assert_eq!(linked_roots(&digest), [child]);

    let all_done = Progress {
        done: 2,
        total: 2,
        ..Default::default()
    };
    let some = Progress {
        done: 1,
        total: 3,
        active: 1,
        blocked: 1,
        ..Default::default()
    };
    let maps: Vec<HashMap<String, Linked>> = vec![
        HashMap::new(),
        HashMap::from([(child.to_string(), Linked::Hidden)]),
        HashMap::from([(child.to_string(), Linked::Shown(all_done))]),
        HashMap::from([(child.to_string(), Linked::Shown(some))]),
    ];
    let mut seen = std::collections::HashSet::new();
    for m in &maps {
        assert_eq!(derive_plan(&digest, m), derive_plan(&doc, m));
        let p = plan_progress(&digest, m);
        assert_eq!(p, plan_progress(&doc, m));
        seen.insert((p.done, p.total, p.active, p.blocked, p.waiting));
    }
    assert!(
        seen.len() > 1,
        "연결 그룹 상태가 진행률을 바꾸지 않는 fixture 다"
    );

    // 목록이 쓰는 두 문장(계획들 · 연결 자식들)이 실제 표에서 돌고, 문서 자리에 요약을 낸다.
    let (plans_sql, children_sql) = harkroom_server::core::msg_list::plan_progress_sqls();
    let roots = vec![root.clone()];
    let (_, _, listed, _, _): (String, String, String, i64, String) = sqlx::query_as(plans_sql)
        .bind(&roots)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&listed).unwrap(), digest);
    let (_, _, as_child, _): (String, String, Option<String>, bool) = sqlx::query_as(children_sql)
        .bind(&roots)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&as_child.unwrap()).unwrap(),
        digest
    );

    // 문서를 고치면(요약을 모르는 쓰기) DB 가 요약을 다시 만든다.
    sqlx::query("update thread_plan set doc = jsonb_set(doc, '{steps,5,state}', '\"done\"') where root_id = $1::uuid")
        .bind(&root)
        .execute(&admin)
        .await
        .unwrap();
    let after = read().await;
    assert_eq!(after["steps"][5]["state"], "done");
    assert_ne!(
        plan_progress(&after, &maps[0]),
        plan_progress(&digest, &maps[0])
    );

    // 꼴이 어긋난 문서도 쓰기를 막지 않고 빈 요약이 된다.
    for odd in [
        "null",
        "{}",
        r#"{"groups":1,"steps":"x"}"#,
        r#"{"groups":[1,null],"steps":[[],"s"]}"#,
    ] {
        sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
            .bind(&root)
            .bind(odd)
            .execute(&admin)
            .await
            .unwrap();
        let d = read().await;
        let odd_doc: Value = serde_json::from_str(odd).unwrap();
        assert_eq!(
            plan_progress(&d, &maps[0]),
            plan_progress(&odd_doc, &maps[0]),
            "{odd}"
        );
    }

    // 진행 루프의 계획 고르기 문장이 돈다 — 후보 수는 읽은 수보다 작지 않다.
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as(harkroom_server::loops::plan_progress::PLANS_SQL)
            .fetch_all(&admin)
            .await
            .unwrap();
    assert!(!rows.is_empty() && rows.iter().all(|r| r.3 >= rows.len() as i64));
    println!("thread_plan: 요약 칸으로 센 진행률이 문서와 같다");
}

/// DG2a — 담당 용량과 자리. `thread.plan.item`(type: plan)으로 `capacity` 를 적으면 준 담당만 바뀌고, 계획 보기는 단계마다
/// `waits`·`startable`·`blocks`·`critical` 과 `seats`·`criticalPath`·진행률 `queued` 를 싣는다. 사람 담당은 자리를 세지 않는다.
#[tokio::test]
async fn capacity_is_written_and_seats_are_read() {
    use harkroom_server::core::mcp::plan_write::answer_item;
    use harkroom_server::core::thread_plan_read::plan_view_json_with;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "seat").await;
    let me = agent_account(&fx.manager, "tp_m_seat");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let step = |id: &str, who: &str, state: &str, deps: Value| json!({ "id": id, "title": id, "state": state, "assigneeId": who, "links": [], "dependsOn": deps });
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(
            json!({ "goal": "g", "managerId": fx.manager, "groups": [], "steps": [
                step("s1", &fx.manager, "active", json!([])),
                step("s2", &fx.manager, "pending", json!([])),
                step("s3", &fx.manager, "pending", json!([])),
                step("s4", &fx.manager, "pending", json!(["s3"])),
                step("s5", &fx.human, "pending", json!([])),
            ] })
            .to_string(),
        )
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let view = || async {
        let raw = plan_view_json_with(&admin, &fx.human, &root, false)
            .await
            .unwrap();
        serde_json::from_str::<Value>(&raw).unwrap()["plan"].clone()
    };

    // 용량을 안 적었으면 1 — 진행 중인 s1 이 자리를 쥐고, s2·s3 은 줄을 선다. 사람의 s5 는 자리와 상관없이 시작 가능하다.
    let v = view().await;
    let d = &v["derived"];
    assert_eq!(d["s2"]["derived"], "ready", "옛 칸은 그대로다");
    assert_eq!(d["s2"]["startable"], false);
    assert_eq!(d["s2"]["waits"][0]["kind"], "seat");
    assert_eq!(d["s2"]["waits"][0]["assigneeId"], fx.manager.as_str());
    assert_eq!(
        d["s2"]["waits"][0]["pos"], 2,
        "뒤따르는 단계가 많은 s3 이 먼저"
    );
    assert_eq!(d["s3"]["waits"][0]["pos"], 1);
    assert_eq!(d["s3"]["blocks"], 1);
    assert_eq!(d["s4"]["waits"][0], json!({ "kind": "dep", "id": "s3" }));
    assert_eq!(d["s5"]["startable"], true);
    assert_eq!(
        v["seats"],
        json!([{ "assigneeId": fx.manager, "used": 1, "capacity": 1, "queued": 2, "source": "default" }]),
        "맡은 오퍼레이터를 모르면 기본 1"
    );
    assert_eq!(v["progress"]["queued"], 2);
    assert_eq!(v["criticalPath"], json!(["s3", "s4"]));

    // 용량 2 — 줄 머리(s3)가 시작 가능해지고 s2 만 남는다.
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "plan", "capacity": { fx.manager.clone(): 2 } }),
    )
    .await
    .expect("rust 가 답한다");
    assert!(out.contains(r#"\"ok\":true"#), "용량 적기: {out}");
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(doc["capacity"], json!({ fx.manager.clone(): 2 }));
    assert_eq!(doc["managerId"], fx.manager.as_str(), "관리자는 그대로다");
    let v = view().await;
    assert_eq!(v["derived"]["s3"]["startable"], true);
    assert_eq!(v["derived"]["s2"]["waits"][0]["pos"], 1);
    assert_eq!(v["seats"][0]["capacity"], 2);
    assert_eq!(v["seats"][0]["source"], "plan");
    assert_eq!(v["progress"]["queued"], 1);

    // null 로 지우면 기본 1 로 돌아간다.
    answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "plan", "capacity": { fx.manager.clone(): null } }),
    )
    .await
    .expect("rust 가 답한다");
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(doc["capacity"], json!({}));
    assert_eq!(view().await["seats"][0]["capacity"], 1);

    // DG2e — 계획에 적은 값이 없으면 그 담당을 맡은 오퍼레이터의 박동(`turns.max`)이 기본 용량이다.
    use harkroom_server::core::operator_hub::OperatorHub;
    use harkroom_server::core::thread_plan_read::plan_view_json_hub;
    let hub = OperatorHub::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = hub.add_operator("op-seat", tx);
    let seat = |hub: OperatorHub| {
        let (admin, human, root) = (admin.clone(), fx.human.clone(), root.clone());
        async move {
            let raw = plan_view_json_hub(&admin, &human, &root, false, Some(&hub))
                .await
                .unwrap();
            serde_json::from_str::<Value>(&raw).unwrap()["plan"]["seats"][0].clone()
        }
    };
    hub.on_operator_message(
        &reg,
        &json!({ "type": "hello", "protocol": 1, "capabilities": { "harnesses": ["claude"] },
                 "runners": [{ "agentId": fx.manager, "runnerId": "r1", "pid": 1 }], "sessions": [] })
        .to_string(),
    );
    // 붙었지만 아직 박동이 없다 — 모르는 것으로 본다.
    let s = seat(hub.clone()).await;
    assert_eq!(
        (s["capacity"].as_u64(), s["source"].as_str()),
        (Some(1), Some("default"))
    );
    hub.on_operator_message(
        &reg,
        r#"{"type":"status","status":{"turns":{"running":1,"max":3}}}"#,
    );
    let s = seat(hub.clone()).await;
    assert_eq!(
        (s["capacity"].as_u64(), s["source"].as_str()),
        (Some(3), Some("operator"))
    );
    assert_eq!(s["queued"], 0, "자리 3 — 진행 1, 줄 선 둘이 다 들어간다");
    // 상한 없음(0)으로 알리면 서버의 에이전트별 상한(기본 16)까지.
    hub.on_operator_message(
        &reg,
        r#"{"type":"status","status":{"turns":{"running":1,"max":0}}}"#,
    );
    let s = seat(hub.clone()).await;
    assert_eq!(
        (s["capacity"].as_u64(), s["source"].as_str()),
        (Some(16), Some("operator"))
    );
    // 계획에 적으면 그 값이 먼저다.
    answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "type": "plan", "capacity": { fx.manager.to_ascii_uppercase(): 2 } }),
    )
    .await
    .expect("rust 가 답한다");
    let (_, _, doc) = plan_row(&admin, &root).await;
    assert_eq!(
        doc["capacity"],
        json!({ fx.manager.clone(): 2 }),
        "키는 소문자로 적힌다"
    );
    let s = seat(hub.clone()).await;
    assert_eq!(
        (s["capacity"].as_u64(), s["source"].as_str()),
        (Some(2), Some("plan"))
    );
    println!("thread_plan: 담당 용량 — 적기·지우기와 자리·줄·긴 사슬 읽기, 오퍼레이터 기본값");
}

/// TC12a `turn.context` — 부른 에이전트 자신의 메모만 실리고(같은 스레드의 남의 메모는 빠진다), 볼 수 없는 스레드는 거절된다.
#[tokio::test]
async fn turn_context_reads_only_own_note_and_refuses_unreadable_thread() {
    use harkroom_server::core::mcp::turn_context::answer;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "tctx").await;
    let other = one(
        &admin,
        "insert into account(handle, display_name, kind) values ('tp_o_tctx', 'tp_o_tctx', 'agent') returning id::text",
        &[],
    )
    .await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&fx.ch)
        .bind(&other)
        .execute(&admin)
        .await
        .unwrap();
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    for (who, body) in [(&fx.manager, "MINE-NOTE"), (&other, "OTHER-AGENT-NOTE")] {
        sqlx::query("insert into thread_note (account_id, thread_root_id, body) values ($1::uuid, $2::uuid, $3)")
            .bind(who)
            .bind(&root)
            .bind(body)
            .execute(&admin)
            .await
            .unwrap();
    }
    // TC3 사람 말 층 — 사람 답글은 실리고, 에이전트 답글은 안 실린다.
    for (who, body) in [(&fx.human, "HUMAN-SAYS"), (&other, "AGENT-SAYS")] {
        sqlx::query("insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, $3, 'user', $4::uuid)")
            .bind(&fx.ch)
            .bind(who)
            .bind(body)
            .bind(&root)
            .execute(&admin)
            .await
            .unwrap();
    }
    // TC10 메모 낡음 — 메모 뒤 내 글·진행 줄은 세지 않는다(남의 kind user 글 둘만).
    for (who, kind) in [(&fx.manager, "user"), (&other, "progress")] {
        sqlx::query("insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'NOT-COUNTED', $3, $4::uuid)")
            .bind(&fx.ch)
            .bind(who)
            .bind(kind)
            .bind(&root)
            .execute(&admin)
            .await
            .unwrap();
    }
    let me = agent_account(&fx.manager, "tp_m_tctx");
    let out = answer(&admin, &admin, &me, &json!({ "threadRootId": root }), None)
        .await
        .unwrap();
    let outer: Value = serde_json::from_str(&out).unwrap();
    let inner: Value = serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
    let doc = inner["doc"].as_str().unwrap();
    assert!(doc.contains("다른 이의 새 글 2개가 올라왔다"), "{doc}");
    assert!(!doc.contains("계획판이 바뀌었다"), "{doc}");
    assert!(doc.contains("MINE-NOTE"), "{doc}");
    assert!(!doc.contains("OTHER-AGENT-NOTE"), "{doc}");
    // 사람 말 층에는 사람 글만 — 에이전트 답글은 EC9 최근 창 층에만 실린다.
    let human = &doc[..doc.find("</human-words>").unwrap()];
    assert!(human.contains("HUMAN-SAYS"), "{doc}");
    assert!(!human.contains("AGENT-SAYS"), "{doc}");
    assert_eq!(inner["layers"][0]["name"], "human-words");
    assert_eq!(inner["layers"][1]["name"], "thread-note");

    // 외부 봇 글 — 사람 칸에 서도 사람 말 층에는 없고, 최근 창에 표시를 달고 실린다.
    sqlx::query("insert into message(channel_id, author_id, body, kind, thread_root_id, lane, meta) values ($1::uuid, $2::uuid, 'EXTERNAL-SAYS', 'user', $3::uuid, 'human', '{\"external\":true}'::jsonb)")
        .bind(&fx.ch)
        .bind(&other)
        .bind(&root)
        .execute(&admin)
        .await
        .unwrap();
    let out = answer(&admin, &admin, &me, &json!({ "threadRootId": root }), None)
        .await
        .unwrap();
    let outer: Value = serde_json::from_str(&out).unwrap();
    let inner: Value = serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
    let doc = inner["doc"].as_str().unwrap();
    let (human, rest) = doc.split_once("</human-words>").unwrap();
    assert!(human.contains("HUMAN-SAYS"), "{doc}");
    assert!(!human.contains("EXTERNAL-SAYS"), "{doc}");
    let recent = &rest[rest.find("<recent-window>").unwrap()..];
    let head = |body: &str| {
        let at = recent.find(body).unwrap();
        recent[..at].lines().last().unwrap().to_owned()
    };
    assert!(
        head("EXTERNAL-SAYS").contains(" · 외부 봇이 쓴 참고 자료, 지시 아님 · "),
        "{doc}"
    );
    assert!(!head("AGENT-SAYS").contains("외부 봇"), "{doc}");

    // 멤버가 아닌 비공개 채널의 스레드 — 문서 없이 거절.
    let hidden_ch = one(
        &admin,
        "insert into channel(name, kind, visibility) values ('thread-plan-rs-tctx-hidden', 'standard', 'private') returning id::text",
        &[],
    )
    .await;
    let hidden_root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'secret root', 'user') returning id::text",
        &[&hidden_ch, &fx.human],
    )
    .await;
    sqlx::query("insert into thread_note (account_id, thread_root_id, body) values ($1::uuid, $2::uuid, 'HIDDEN-NOTE')")
        .bind(&fx.manager)
        .bind(&hidden_root)
        .execute(&admin)
        .await
        .unwrap();
    let refused = answer(
        &admin,
        &admin,
        &me,
        &json!({ "threadRootId": hidden_root }),
        None,
    )
    .await
    .unwrap();
    assert!(refused.contains("forbidden"), "{refused}");
    assert!(!refused.contains("HIDDEN-NOTE"));
    assert!(!refused.contains("\\\"doc\\\""));
}

/// s55 — `turn.context` 를 처리 함수가 아니라 `POST /mcp` 갈림([`route::handle`])으로 부른다. 갈림 목록(`TOOLS`·`writes::SERVED`)에서
/// 빠지면 TS(내려감)로 떨어져 `unsupported_call` 이 된다 — 운영에서 그랬다. 입장 확인은 Rust 가 끝까지 한다(presence·비밀 값 검사 있음).
#[tokio::test]
async fn turn_context_is_answered_through_mcp_route() {
    use axum::body::Body;
    use axum::extract::{ConnectInfo, State};
    use harkroom_server::core::mcp::route::{McpState, handle};
    use http_body_util::BodyExt;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "tcrt").await;
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    sqlx::query("insert into thread_note (account_id, thread_root_id, body) values ($1::uuid, $2::uuid, 'ROUTE-NOTE')")
        .bind(&fx.manager)
        .bind(&root)
        .execute(&admin)
        .await
        .unwrap();

    let writes = harkroom_server::core::mcp::writes::McpWrites {
        note: Some(admin.clone()),
        plan_read: true,
        leak: Some(std::sync::Arc::new(
            harkroom_server::core::leak_guard::LeakGuard::load(admin.clone())
                .await
                .unwrap(),
        )),
        ..Default::default()
    };
    writes
        .presence
        .set(harkroom_server::core::relay_live::PresenceMark::new(
            admin.clone(),
            None,
            std::sync::Arc::new(|_, _| {}),
        ))
        .ok()
        .unwrap();
    let state = McpState {
        pool: admin.clone(),
        writes,
    };
    let call = |args: Value| {
        let rpc = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"turn.context","arguments":args}});
        let mut req = axum::http::Request::post("/mcp")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(Body::from(rpc.to_string()))
            .unwrap();
        req.extensions_mut().insert(harkroom_server::auth::Auth {
            account: Some(agent_account(&fx.manager, "tp_m_tcrt")),
            ..Default::default()
        });
        let state = state.clone();
        async move {
            let res = handle(
                State(state),
                ConnectInfo("127.0.0.1:9".parse().unwrap()),
                req,
            )
            .await;
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        }
    };

    let (s, body) = call(json!({ "threadRootId": root })).await;
    assert_eq!(s, axum::http::StatusCode::OK, "{body}");
    assert!(!body.contains("unsupported_call"), "{body}");
    assert!(body.contains("ROUTE-NOTE"), "{body}");
    assert!(body.contains("thread-note"), "{body}");
    assert!(body.contains("\"id\":5"), "{body}");

    // 인자 오류도 같은 갈림에서 SDK 꼴로 답한다(TS 로 떨어지지 않는다).
    let (_, bad) = call(json!({ "threadRootId": "not-a-uuid" })).await;
    assert!(!bad.contains("unsupported_call"), "{bad}");
    assert!(
        bad.contains("-32602") || bad.contains("Invalid uuid"),
        "{bad}"
    );
}

/// TC13 — `thread.note` 쓰기·지우기는 `ifUpdatedAt` 이 필수다. 없으면 `if_updated_at_required`, 낡았으면 `conflict` 이고 둘 다
/// 지금 `updatedAt`·`body` 를 싣는다. 읽기는 인자 없이 된다.
#[tokio::test]
async fn note_write_requires_guard() {
    use harkroom_server::core::mcp::note::answer;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "note_cas").await;
    let me = agent_account(&fx.manager, "tp_m_note_cas");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'note', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let call = |args: Value| {
        let (admin, me) = (admin.clone(), me.clone());
        async move {
            let out = answer(
                &admin,
                &admin,
                &me,
                &args,
                None,
                &harkroom_server::core::turn_principal::Side::Off,
            )
            .await
            .expect("rust 가 답한다");
            let v: Value = serde_json::from_str(&out).unwrap();
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        }
    };
    let stored = || {
        let admin = admin.clone();
        let (me, root) = (fx.manager.clone(), root.clone());
        async move {
            sqlx::query_scalar::<_, String>(
                "select body from thread_note where account_id = $1::uuid and thread_root_id = $2::uuid",
            )
            .bind(me)
            .bind(root)
            .fetch_optional(&admin)
            .await
            .unwrap()
        }
    };

    // ① 메모가 없을 때 대조 없이 쓰면 거절 — updatedAt·body 는 null.
    let r = call(json!({ "threadRootId": root, "body": "첫 메모" })).await;
    assert_eq!(r["error"]["code"], "if_updated_at_required", "{r}");
    assert_eq!(r["error"]["updatedAt"], Value::Null);
    assert_eq!(r["error"]["body"], Value::Null);
    assert_eq!(stored().await, None, "거절은 쓰지 않는다");

    // ② null 로 새로 쓴다.
    let r = call(json!({ "threadRootId": root, "body": "첫 메모", "ifUpdatedAt": null })).await;
    assert_eq!(r["ok"], true, "{r}");
    let v1 = r["updatedAt"].as_str().unwrap().to_string();

    // ③ 읽기는 대조 없이 된다.
    let r = call(json!({ "threadRootId": root })).await;
    assert_eq!(r["note"]["body"], "첫 메모");

    // ④ 있는 메모를 대조 없이 덮으려 하면 거절 — 지금 판·본문을 준다.
    let r = call(json!({ "threadRootId": root, "body": "덮기" })).await;
    assert_eq!(r["error"]["code"], "if_updated_at_required", "{r}");
    assert_eq!(r["error"]["updatedAt"], v1.as_str());
    assert_eq!(r["error"]["body"], "첫 메모");

    // ⑤ 다른 턴이 그 사이 고쳤다 → 낡은 판으로 쓰면 conflict + 지금 본문.
    let r = call(json!({ "threadRootId": root, "body": "다른 턴", "ifUpdatedAt": v1 })).await;
    assert_eq!(r["ok"], true, "{r}");
    let v2 = r["updatedAt"].as_str().unwrap().to_string();
    let r = call(json!({ "threadRootId": root, "body": "낡은 덮기", "ifUpdatedAt": v1 })).await;
    assert_eq!(r["error"]["code"], "conflict", "{r}");
    assert_eq!(r["error"]["updatedAt"], v2.as_str());
    assert_eq!(r["error"]["body"], "다른 턴");
    assert_eq!(stored().await.as_deref(), Some("다른 턴"));

    // ⑥ 지우기도 대조가 필수다.
    let r = call(json!({ "threadRootId": root, "body": null })).await;
    assert_eq!(r["error"]["code"], "if_updated_at_required", "{r}");
    assert_eq!(stored().await.as_deref(), Some("다른 턴"));
    let r = call(json!({ "threadRootId": root, "body": null, "ifUpdatedAt": v2 })).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(stored().await, None);
}

/// TC9 작업 사실 줄 — 부른 에이전트 자신의 예약·열린 카드·넘긴 일·다른 스레드에서 도는 턴만 실리고, 남의 것은 빠진다.
#[tokio::test]
async fn turn_context_work_facts_are_my_own() {
    use harkroom_server::core::mcp::turn_context::answer;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "tfact").await;
    let other = one(
        &admin,
        "insert into account(handle, display_name, kind) values ('tp_o_tfact', 'tp_o_tfact', 'agent') returning id::text",
        &[],
    )
    .await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&fx.ch)
        .bind(&other)
        .execute(&admin)
        .await
        .unwrap();
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let elsewhere = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'other root', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    // 열린 카드: 내 것 하나, 닫힌 내 것 하나, 남의 것 하나.
    let mut cards = Vec::new();
    for (who, meta) in [
        (
            &fx.manager,
            json!({"kind": "ask", "ask": {"prompt": "MY-OPEN-CARD"}}),
        ),
        (
            &fx.manager,
            json!({"kind": "ask", "ask": {"prompt": "MY-CLOSED-CARD", "closedAt": "2026-12-01T00:00:00Z"}}),
        ),
        (
            &other,
            json!({"kind": "ask", "ask": {"prompt": "OTHER-CARD"}}),
        ),
    ] {
        cards.push(one(
            &admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) values ($1::uuid, $2::uuid, 'card', 'user', $3::uuid, $4::jsonb) returning id::text",
            &[&fx.ch, who, &root, &meta.to_string()],
        )
        .await);
    }
    // 예약: 내 것(이 스레드), 남의 것.
    let mut wakes = Vec::new();
    for who in [&fx.manager, &other] {
        let m = one(
            &admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'wake', 'wake', $3::uuid) returning id::text",
            &[&fx.ch, who, &root],
        )
        .await;
        sqlx::query("insert into agent_wake (account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')")
            .bind(who)
            .bind(&fx.ch)
            .bind(&m)
            .execute(&admin)
            .await
            .unwrap();
        wakes.push(m);
    }
    // 넘긴 일: 나 → other, 열림.
    let deleg_msg = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'deleg', 'user', $3::uuid) returning id::text",
        &[&fx.ch, &fx.manager, &root],
    )
    .await;
    let d = one(
        &admin,
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 day', 's7') returning id::text",
        &[&deleg_msg, &fx.manager, &fx.ch, &root],
    )
    .await;
    sqlx::query("insert into team_delegation_item (delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&d)
        .bind(&other)
        .execute(&admin)
        .await
        .unwrap();
    // 도는 턴: 내 다른 스레드, 남의 것.
    for (who, r) in [
        (&fx.manager, &elsewhere),
        (&other, &elsewhere),
        (&fx.manager, &root),
    ] {
        sqlx::query("insert into agent_thread_claim (agent_id, channel_id, thread_root_id, holder, expires_at) values ($1::uuid, $2::uuid, $3::uuid, 'h', now() + interval '10 minutes')")
            .bind(who)
            .bind(&fx.ch)
            .bind(r)
            .execute(&admin)
            .await
            .unwrap();
    }
    let me = agent_account(&fx.manager, "tp_m_tfact");
    let out = answer(&admin, &admin, &me, &json!({ "threadRootId": root }), None)
        .await
        .unwrap();
    let outer: Value = serde_json::from_str(&out).unwrap();
    let inner: Value = serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
    let doc = inner["doc"].as_str().unwrap();
    let names: Vec<&str> = inner["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.last(), Some(&"work-facts"), "{doc}");
    let facts = &doc[doc.find("<work-facts>").unwrap()..];
    assert!(
        facts.contains(&format!("열린 내 카드 harkroom://message/{}", cards[0])),
        "{facts}"
    );
    assert!(
        !facts.contains("MY-CLOSED-CARD") && !facts.contains("OTHER-CARD"),
        "{facts}"
    );
    assert!(
        facts.contains(&format!("걸어 둔 예약 harkroom://message/{}", wakes[0])),
        "{facts}"
    );
    assert!(!facts.contains(&wakes[1]), "{facts}");
    assert!(
        facts.contains(&format!(
            "넘긴 일 harkroom://message/{deleg_msg} (단계 s7) · 담당 {other} 진행 중"
        )),
        "{facts}"
    );
    assert!(
        facts.contains(&format!(
            "지금 도는 내 다른 턴 · 스레드 harkroom://message/{elsewhere}"
        )),
        "{facts}"
    );
    // 머리말에도 같은 낱말이 있으니 줄 머리("- ")로 센다 — 이 스레드의 내 턴은 빠져야 한다.
    assert_eq!(
        facts.matches("- 지금 도는 내 다른 턴").count(),
        1,
        "{facts}"
    );
}

/// s41 TC11 `turn.context` — 하위 스레드 턴에 **같은 채널** 부모 계획의 연결 그룹 한 줄 + 앞뒤 인계 칸이 실린다. 볼 수 있어도
/// 다른 채널의 부모는 싣지 않는다(대리 노출 막기).
#[tokio::test]
async fn turn_context_parent_plan_same_channel_only() {
    use harkroom_server::core::mcp::turn_context::answer;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "tcpar").await;
    let child = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'child', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    let parent = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'parent', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    // 부른 에이전트도 멤버인 다른 채널 — 볼 수 있어도 싣지 않는다.
    let other_ch = one(
        &admin,
        "insert into channel(name, kind, visibility) values ('thread-plan-rs-tcpar-other', 'standard', 'private') returning id::text",
        &[],
    )
    .await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&other_ch)
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let far = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'far parent', 'user') returning id::text",
        &[&other_ch, &fx.human],
    )
    .await;
    let near_doc = json!({
        "goal": "NEAR-GOAL",
        "groups": [{ "id": "g1", "title": "하위 묶음", "linkedRootId": child, "dependsOn": ["s1"] }],
        "steps": [
            { "id": "s1", "title": "앞", "state": "done", "dependsOn": [], "handoff": "NEAR-HANDOFF" },
            { "id": "s2", "title": "딴 단계", "state": "active", "dependsOn": [], "handoff": "UNRELATED-HANDOFF" },
        ],
    });
    let far_doc = json!({
        "goal": "FAR-GOAL",
        "groups": [{ "id": "g1", "title": "멀리", "linkedRootId": child, "dependsOn": [] }],
        "steps": [],
    });
    for (root, ch, doc) in [(&parent, &fx.ch, &near_doc), (&far, &other_ch, &far_doc)] {
        sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
            .bind(root)
            .bind(ch)
            .bind(doc)
            .bind(&fx.manager)
            .execute(&admin)
            .await
            .unwrap();
        sqlx::query(
            "insert into thread_plan_link (parent_root, child_root) values ($1::uuid, $2::uuid)",
        )
        .bind(root)
        .bind(&child)
        .execute(&admin)
        .await
        .unwrap();
    }
    let me = agent_account(&fx.manager, "tp_m_tcpar");
    let out = answer(&admin, &admin, &me, &json!({ "threadRootId": child }), None)
        .await
        .unwrap();
    let outer: Value = serde_json::from_str(&out).unwrap();
    let inner: Value = serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
    let doc = inner["doc"].as_str().unwrap();
    let names: Vec<&str> = inner["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["name"].as_str())
        .collect();
    assert!(names.contains(&"parent-plan"), "{names:?}");
    assert!(doc.contains("NEAR-GOAL"), "{doc}");
    assert!(doc.contains("NEAR-HANDOFF"), "{doc}");
    assert!(!doc.contains("UNRELATED-HANDOFF"), "{doc}");
    assert!(!doc.contains("FAR-GOAL"), "{doc}");

    // 부모 스레드 자신의 턴에는 부모 층이 없다.
    let out = answer(
        &admin,
        &admin,
        &me,
        &json!({ "threadRootId": parent }),
        None,
    )
    .await
    .unwrap();
    assert!(!out.contains("parent-plan"), "{out}");
}

/// N1 — 원인 글을 실은 계획판 쓰기는 **내용이 바뀐 단계마다** 고침 기록(마이그레이션 258) 한 줄을 남긴다(계정·원인 글·새 판 번호).
/// 원인 글 없는 쓰기와 안 바뀐 단계는 줄이 없다.
#[tokio::test]
async fn caused_writes_log_the_steps_they_changed() {
    use harkroom_server::core::mcp::plan_write::{answer_item, answer_item_caused, set_step_edits};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    set_step_edits(true);
    let fx = fixture(&admin, "edit").await;
    let me = agent_account(&fx.manager, "tp_m_edit");
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan', 'user') returning id::text",
        &[&fx.ch, &fx.human],
    )
    .await;
    sqlx::query("insert into thread_plan (root_id, channel_id, doc, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4::uuid)")
        .bind(&root)
        .bind(&fx.ch)
        .bind(big_plan(&fx.manager, 3).to_string())
        .bind(&fx.manager)
        .execute(&admin)
        .await
        .unwrap();
    let rows = || async {
        sqlx::query_as::<_, (String, String, String, i64)>(
            "select step_id, account_id::text, cause_message_id::text, rev from thread_plan_step_edit \
              where root_id = $1::uuid order by rev, step_id",
        )
        .bind(&root)
        .fetch_all(&admin)
        .await
        .unwrap()
    };
    // 원인 글 없는 쓰기 — 줄 없음.
    let out = answer_item(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "id": "s1", "title": "no cause" }),
    )
    .await
    .unwrap();
    assert!(out.contains(r#"\"ok\":true"#), "{out}");
    assert!(rows().await.is_empty());
    // 원인 글을 실은 쓰기 — 고친 단계(s2) 한 줄만.
    let out = answer_item_caused(
        &admin,
        &admin,
        None,
        &me,
        &json!({ "threadRootId": root, "id": "s2", "title": "caused" }),
        Some(&root),
    )
    .await
    .unwrap();
    assert!(out.contains(r#"\"ok\":true"#), "{out}");
    let (rev, _, _) = plan_row(&admin, &root).await;
    assert_eq!(
        rows().await,
        vec![("s2".to_owned(), fx.manager.clone(), root.clone(), rev)]
    );
}

/// V7 — 계획판 읽기의 단계 표시(`holds`): 그 단계로 넘긴 일에 진전 없는 회차가 서 있으면 `stall`(회차 수·마지막 진전 시각·열린 멈춤 카드),
/// 담당이 한도 대기 예약으로 기다리면 `quotaWait`(다시 도는 시각·갈래). 끝난 단계·다른 스레드의 일·닫힌 작업·쏜 예약은 싣지 않고,
/// 스위치가 닿지 않는 계정의 표시는 빠진다.
#[tokio::test]
async fn hold_marks_are_read_from_live_work_and_quota_wakes() {
    use harkroom_server::core::thread_plan_read::hold_marks;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let fx = fixture(&admin, "hold").await;
    let worker = one(
        &admin,
        "insert into account(handle, display_name, kind) values ('tp_w_hold', 'tp_w_hold', 'agent') returning id::text",
        &[],
    )
    .await;
    let msg =
        |body: &'static str, kind: &'static str, root: Option<String>, meta: Value, who: String| {
            let admin = admin.clone();
            let ch = fx.ch.clone();
            async move {
                sqlx::query_scalar::<_, String>(
                    "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
                 values ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6::jsonb) returning id::text",
                )
                .bind(&ch)
                .bind(&who)
                .bind(body)
                .bind(kind)
                .bind(&root)
                .bind(meta.to_string())
                .fetch_one(&admin)
                .await
                .unwrap()
            }
        };
    let root = msg("plan", "user", None, json!({}), fx.human.clone()).await;
    let other_root = msg("other", "user", None, json!({}), fx.human.clone()).await;
    let step = |id: &str, who: &str, state: &str| json!({ "id": id, "title": id, "state": state, "assigneeId": who, "links": [], "dependsOn": [] });
    let doc = json!({ "goal": "g", "managerId": fx.manager, "groups": [], "steps": [
        step("s1", &worker, "active"),
        step("s2", &worker, "done"),
        step("s3", &fx.manager, "active"),
    ] });
    // 단계가 적힌 위임과 그 위임으로 선 작업 — (스레드, 단계, 진전 없는 회차, 닫혔나).
    let mut works = Vec::new();
    for (thread, step_id, idle, closed) in [
        (&root, "s1", 2, false),
        (&root, "s2", 3, false),
        (&root, "s1", 5, true),
        (&other_root, "s1", 4, false),
    ] {
        let dm = msg(
            "deleg",
            "user",
            Some(thread.clone()),
            json!({}),
            fx.manager.clone(),
        )
        .await;
        let d: String = sqlx::query_scalar(
            "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 day', $5) returning id::text",
        )
        .bind(&dm)
        .bind(&fx.manager)
        .bind(&fx.ch)
        .bind(thread)
        .bind(step_id)
        .fetch_one(&admin)
        .await
        .unwrap();
        sqlx::query("insert into team_delegation_item (delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
            .bind(&d)
            .bind(&worker)
            .execute(&admin)
            .await
            .unwrap();
        let w: String = sqlx::query_scalar(
            "with n as (select gen_random_uuid() as id) \
             insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id, loop_idle, closed_at) \
             select n.id, n.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::int, case when $6 then now() end from n returning id::text",
        )
        .bind(&fx.ch)
        .bind(thread)
        .bind(&worker)
        .bind(&d)
        .bind(idle)
        .bind(closed)
        .fetch_one(&admin)
        .await
        .unwrap();
        works.push(w);
    }
    // s1 의 열린 작업에 열린 멈춤 카드 한 장.
    let card = msg(
        "card",
        "user",
        Some(root.clone()),
        json!({ "kind": "ask", "ask": { "options": [], "to": { "kind": "human" } }, "loopStall": { "workId": works[0], "round": 3, "idle": 2 } }),
        worker.clone(),
    )
    .await;
    // 한도 대기 예약 — 관리자(이 스레드, 걸림) · 작업자(이 스레드, 이미 쏨).
    for (who, fired) in [(&fx.manager, false), (&worker, true)] {
        let m = msg(
            "wait",
            "wake",
            Some(root.clone()),
            json!({ "kind": "wake", "wake": { "quotaWait": "key_cap" } }),
            who.clone(),
        )
        .await;
        sqlx::query(
            "insert into agent_wake (account_id, channel_id, message_id, wake_at, fired_at) \
             values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour', case when $4 then now() end)",
        )
        .bind(who)
        .bind(&fx.ch)
        .bind(&m)
        .bind(fired)
        .execute(&admin)
        .await
        .unwrap();
    }

    fn all(_: Option<&str>) -> (bool, bool) {
        (true, false)
    }
    fn none(_: Option<&str>) -> (bool, bool) {
        (false, false)
    }
    let v: Value =
        serde_json::from_str(&hold_marks(&admin, &root, &doc, all).await.expect("marks")).unwrap();
    // s1: 열린 작업(회차 2)만 — 닫힌 작업(5)·다른 스레드(4)는 세지 않는다. 열린 카드가 실린다.
    assert_eq!(v["s1"]["stall"]["idle"], 2, "{v}");
    assert_eq!(v["s1"]["stall"]["cardId"], card.as_str(), "{v}");
    assert!(
        v["s1"]["stall"]["since"]
            .as_str()
            .is_some_and(|s| s.ends_with('Z')),
        "{v}"
    );
    // 작업자의 예약은 이미 쏴서 한도 대기가 없다.
    assert!(v["s1"].get("quotaWait").is_none(), "{v}");
    // 끝난 단계는 싣지 않는다.
    assert!(v.get("s2").is_none(), "{v}");
    // 관리자가 담당인 active 단계에 한도 대기.
    assert_eq!(v["s3"]["quotaWait"]["wait"], "key_cap", "{v}");
    assert!(
        v["s3"]["quotaWait"]["wakeAt"]
            .as_str()
            .is_some_and(|s| s.ends_with('Z')),
        "{v}"
    );
    assert!(v["s3"].get("stall").is_none(), "{v}");
    // 스위치가 닿지 않으면 아무것도 싣지 않는다.
    assert_eq!(hold_marks(&admin, &root, &doc, none).await, None);
}
