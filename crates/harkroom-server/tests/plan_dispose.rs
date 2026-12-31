//! 단계 처분 판정의 그림자 훑기(`loops::plan_dispose`)가 실제 스키마에서 근거(단계가 적힌 열린 위임·담당의 턴 임대·단계에 단
//! 카드·PR 감시·멈춤 카드·뿌리 작업)를 읽고, 그림자에서는 아무것도 쓰지 않는지, 스냅숏이 켜지면 `dispose` 칸만 고치고 읽기 답이
//! 그것을 싣는지 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::loops::plan_dispose::{
    DisposeState, KIND_PLAN_DISPOSE, PLAN_DISPOSE_PRIVILEGES, PLAN_DISPOSE_ROOT_PRIVILEGES,
    STALL_CARDS_SQL, WAKE_GATE_PRIVILEGES, sweep, take_wakes,
};
use harkroom_server::loops::plan_progress::PLAN_PROGRESS_PRIVILEGES;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn run(admin: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(admin).await.unwrap();
}

/// 그 계획의 줄 — 새 기록으로 한 번 훑는다(같은 요약을 두 번 남기지 않는 규칙에 가리지 않게). 미처분이 없으면 `None`.
async fn seen(pool: &PgPool, root: &str, roots: bool) -> Option<(i64, Value)> {
    let events = sweep(pool, &mut DisposeState::new(roots)).await.unwrap();
    events
        .into_iter()
        .find(|e| e.thread_root_id.as_deref() == Some(root))
        .map(|e| {
            assert_eq!(e.kind, KIND_PLAN_DISPOSE);
            (e.value.unwrap(), e.detail.unwrap())
        })
}

/// 미처분 단계 → 꼴.
fn shapes(detail: &Value) -> Vec<(String, String)> {
    detail["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["id"].as_str().unwrap().to_owned(),
                s["shape"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[tokio::test]
async fn dispose_reads_each_ground_and_writes_nothing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let needed = [
        PLAN_PROGRESS_PRIVILEGES,
        PLAN_DISPOSE_PRIVILEGES,
        PLAN_DISPOSE_ROOT_PRIVILEGES,
    ]
    .concat();
    let missing = harkroom_server::write::missing_in(&admin, &needed, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let account = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let lead = one(&admin, account, &["pd_lead", "agent"]).await;
    let agent = one(&admin, account, &["pd_agent", "agent"]).await;
    let other = one(&admin, account, &["pd_other", "agent"]).await;
    let human = one(&admin, account, &["pd_human", "human"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('pd-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    let post = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let root = one(&admin, post, &[&ch, &lead]).await;
    let reply = "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid, $4::jsonb) returning id::text";
    let card = one(
        &admin,
        reply,
        &[&ch, &lead, &root, r#"{"ask": {"question": "q"}}"#],
    )
    .await;
    // s1 진행(에이전트) · s2 시작 가능(에이전트) · s3 사람 담당 + 카드 · s4 진행 + PR · s5 앞 단계 기다림 · s6 보류 · s7 끝.
    let doc = json!({"goal": "", "managerId": lead, "managerBy": lead, "groups": [], "steps": [
        {"id": "s1", "title": "a", "state": "active", "assigneeId": agent, "links": [], "dependsOn": []},
        {"id": "s2", "title": "b", "state": "pending", "assigneeId": agent, "links": [], "dependsOn": []},
        {"id": "s3", "title": "c", "state": "pending", "assigneeId": human, "dependsOn": [],
         "links": [{"kind": "card", "messageId": card}]},
        {"id": "s4", "title": "d", "state": "active", "assigneeId": lead, "dependsOn": [],
         "links": [{"kind": "pr", "repo": "O/pd-rs", "number": 7}]},
        {"id": "s5", "title": "e", "state": "pending", "assigneeId": agent, "links": [], "dependsOn": ["s1"]},
        {"id": "s6", "title": "f", "state": "blocked", "assigneeId": agent, "links": [], "dependsOn": [],
         "blockedReason": "값 기다림"},
        {"id": "s7", "title": "g", "state": "done", "assigneeId": agent, "links": [], "dependsOn": []}
    ]})
    .to_string();
    run(
        &admin,
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
        &[&root, &ch, &doc],
    )
    .await;
    let stamp = "select rev::text || ' ' || updated_at::text || ' ' || dispose::text from thread_plan where root_id = $1::uuid";
    let before = one(&admin, stamp, &[&root]).await;

    // 근거가 하나도 없을 때 — 카드가 열린 s3 와 앞 단계를 기다리는 s5 는 기다림, s6 은 시각 없는 보류.
    let (n, d) = seen(&admin, &root, true).await.unwrap();
    assert_eq!(n, 3, "{d}");
    assert_eq!(
        shapes(&d),
        pairs(&[("s1", "idle"), ("s2", "startable"), ("s4", "idle")])
    );
    assert_eq!(
        (&d["moving"], &d["waiting"], &d["held"], &d["heldUntimed"]),
        (&json!(0), &json!(2), &json!(1), &json!(1))
    );
    assert_eq!(d["recall"], "would");
    // 관리자의 뿌리 작업이 없으면 모름. 읽을 권한이 없다고 한 훑기도 모름으로 남긴다.
    assert_eq!(d["rootClosed"], Value::Null);
    assert!(d["sweepMs"].as_i64().unwrap() >= 0);

    // 단계가 적힌 열린 위임 — 누구에게 갔든 그 단계만 움직임이다. 단계가 안 적힌 위임은 근거가 아니다.
    let call = one(&admin, reply, &[&ch, &lead, &root, "{}"]).await;
    let delegation = one(
        &admin,
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', null) returning id::text",
        &[&call, &lead, &ch, &root],
    )
    .await;
    run(
        &admin,
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        &[&delegation, &agent],
    )
    .await;
    assert_eq!(seen(&admin, &root, true).await.unwrap().0, 3);
    run(
        &admin,
        "update team_delegation set plan_step_id = 's2' where id = $1::uuid",
        &[&delegation],
    )
    .await;
    run(
        &admin,
        "update team_delegation_item set delegate_account_id = $2::uuid where delegation_id = $1::uuid",
        &[&delegation, &other],
    )
    .await;
    let (_, d) = seen(&admin, &root, true).await.unwrap();
    assert_eq!(shapes(&d), pairs(&[("s1", "idle"), ("s4", "idle")]));
    assert_eq!(d["moving"], 1);
    // 닫히면 근거가 사라진다.
    run(
        &admin,
        "update team_delegation_item set outcome = 'done', closed_at = now() where delegation_id = $1::uuid",
        &[&delegation],
    )
    .await;
    assert_eq!(seen(&admin, &root, true).await.unwrap().0, 3);

    // 담당의 살아 있는 턴 임대 — 그 담당의 단계가 움직임이다(s1·s2). 관리자의 턴은 근거가 아니다(s4).
    let operator = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'pd', 'pd-token-hash') returning id::text",
        &[&human],
    )
    .await;
    let lease = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ($6, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes') returning id::text";
    let mine = one(
        &admin,
        lease,
        &[&agent, &operator, &call, &ch, &root, "pd-lease-a"],
    )
    .await;
    one(
        &admin,
        lease,
        &[&lead, &operator, &call, &ch, &root, "pd-lease-l"],
    )
    .await;
    let (_, d) = seen(&admin, &root, true).await.unwrap();
    assert_eq!(shapes(&d), pairs(&[("s4", "idle")]));
    run(
        &admin,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&mine],
    )
    .await;
    assert_eq!(seen(&admin, &root, true).await.unwrap().0, 3);

    // 단계에 단 PR — 이 스레드에 그 PR 의 감시가 열려 있을 때만 기다림이다(저장소 대소문자 무시).
    let watch = one(
        &admin,
        "insert into pr_watch(repo, number, head, until, expires_at) \
         values ('o/pd-rs', 7, repeat('a', 40), 'merged', now() + interval '1 hour') returning id::text",
        &[],
    )
    .await;
    run(
        &admin,
        "insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&watch, &other, &ch, &root],
    )
    .await;
    let (_, d) = seen(&admin, &root, true).await.unwrap();
    assert_eq!(shapes(&d), pairs(&[("s1", "idle"), ("s2", "startable")]));
    run(
        &admin,
        "update pr_watch set state = 'done', ended_at = now() where id = $1::uuid",
        &[&watch],
    )
    .await;
    assert_eq!(seen(&admin, &root, true).await.unwrap().0, 3);

    // 카드가 답으로 닫히면 사람 담당 단계는 미처분이다(카드를 다시 세우거나 보류해야 한다).
    run(
        &admin,
        "update message set meta = '{\"ask\": {\"question\": \"q\", \"answeredWith\": \"yes\"}}'::jsonb where id = $1::uuid",
        &[&card],
    )
    .await;
    let (n, d) = seen(&admin, &root, true).await.unwrap();
    assert_eq!(n, 4);
    assert!(shapes(&d).contains(&("s3".to_owned(), "human_no_card".to_owned())));

    // 열린 멈춤 카드가 있으면 부르지 않는다 — 닫히면 다시 「불렀을 것」.
    let stall = one(
        &admin,
        reply,
        &[
            &ch,
            &lead,
            &root,
            r#"{"ask": {"question": "q"}, "loopStall": {"workId": "w"}}"#,
        ],
    )
    .await;
    assert_eq!(
        seen(&admin, &root, true).await.unwrap().1["recall"],
        "stall_card"
    );
    run(
        &admin,
        "update message set meta = jsonb_set(meta, '{ask,closedAt}', to_jsonb(now()::text)) where id = $1::uuid",
        &[&stall],
    )
    .await;
    assert_eq!(
        seen(&admin, &root, true).await.unwrap().1["recall"],
        "would"
    );

    // 관리자의 뿌리 작업 — 열려 있으면 false, 다 닫혔으면 true. 권한이 없다고 한 훑기는 읽지 않는다.
    let work = one(
        &admin,
        "with n as (select gen_random_uuid() as id) \
         insert into work(id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
        &[&ch, &root, &lead],
    )
    .await;
    assert_eq!(
        seen(&admin, &root, true).await.unwrap().1["rootClosed"],
        false
    );
    run(
        &admin,
        "update work set state = 'done', closed_at = now() where id = $1::uuid",
        &[&work],
    )
    .await;
    assert_eq!(
        seen(&admin, &root, true).await.unwrap().1["rootClosed"],
        true
    );
    assert_eq!(
        seen(&admin, &root, false).await.unwrap().1["rootClosed"],
        Value::Null
    );

    // 여기까지의 훑기는 계획을 쓰지 않았다(판 번호·고친 시각·스냅숏 칸 그대로 — 그림자는 스냅숏도 쓰지 않는다).
    assert_eq!(one(&admin, stamp, &[&root]).await, before);

    // 관리자가 사람이면 부르지 않고 수만 센다.
    run(
        &admin,
        "update thread_plan set doc = jsonb_set(doc, '{managerId}', to_jsonb($2::text)) where root_id = $1::uuid",
        &[&root, &human],
    )
    .await;
    let after_edit = one(&admin, stamp, &[&root]).await;
    let (n, d) = seen(&admin, &root, true).await.unwrap();
    // s4 의 담당은 이제 관리자가 아니다 — 그 담당의 살아 있는 턴이 근거가 된다.
    assert_eq!((n, d["recall"].as_str()), (3, Some("no_agent_manager")));
    assert!(!shapes(&d).iter().any(|(id, _)| id == "s4"), "{d}");

    // 같은 기록으로 두 번 훑으면 두 번째는 조용하다.
    let mut state = DisposeState::new(true);
    let of_root = |events: Vec<harkroom_server::core::measure::Event>| {
        events
            .into_iter()
            .filter(|e| e.thread_root_id.as_deref() == Some(root.as_str()))
            .count()
    };
    assert_eq!(of_root(sweep(&admin, &mut state).await.unwrap()), 1);
    assert_eq!(of_root(sweep(&admin, &mut state).await.unwrap()), 0);
    assert_eq!(one(&admin, stamp, &[&root]).await, after_edit);
}

/// 훑기 깨움(HD3′)은 관리자를 적은 계정(`managerBy`)이 관리자를 부를 수 있을 때만 깨운다 — 부를 권한 없는 계정이 남의 에이전트를
/// `managerId` 로 적으면 줄이 서지 않는다. 관리자 본인·관리자의 소유자가 적었으면 깨우고, `managerBy` 가 없으면 깨우지 않는다.
#[tokio::test]
async fn dispose_wake_needs_manager_by_to_invoke_manager() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&admin, WAKE_GATE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let account = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let owner = one(&admin, account, &["pdw_owner", "human"]).await;
    let lead = one(&admin, account, &["pdw_lead", "agent"]).await;
    let writer = one(&admin, account, &["pdw_writer", "agent"]).await;
    run(
        &admin,
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
        &[&lead, &owner],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('pdw-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &owner],
    )
    .await;
    let doc = |by: Option<&str>, n: usize| {
        let steps: Vec<Value> = (1..=n)
            .map(|i| {
                json!({"id": format!("s{i}"), "title": "t", "state": "pending", "assigneeId": lead,
                "links": [], "dependsOn": []})
            })
            .collect();
        let mut d = json!({"goal": "", "managerId": lead, "groups": [], "steps": steps});
        if let Some(by) = by {
            d["managerBy"] = json!(by);
        }
        d.to_string()
    };
    run(
        &admin,
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
        &[&root, &ch, &doc(Some(&writer), 1)],
    )
    .await;
    let set = "update thread_plan set doc = $2::jsonb where root_id = $1::uuid";
    let mut state = DisposeState::waking(true);
    let wakes = async |state: &mut DisposeState| {
        sweep(&admin, state).await.unwrap();
        take_wakes(state)
            .into_iter()
            .filter(|w| w.root == root)
            .collect::<Vec<_>>()
    };
    // 첫 훑기는 기준만.
    assert!(wakes(&mut state).await.is_empty());
    // 부를 권한 없는 계정이 적은 관리자 — 새 미처분이 생겨도 깨우지 않는다.
    run(&admin, set, &[&root, &doc(Some(&writer), 2)]).await;
    assert!(wakes(&mut state).await.is_empty());
    // 관리자 본인이 적었으면 깨운다.
    run(&admin, set, &[&root, &doc(Some(&lead), 3)]).await;
    let w = wakes(&mut state).await;
    assert_eq!(w.len(), 1);
    assert_eq!(
        (w[0].manager.as_str(), w[0].manager_by.as_str()),
        (lead.as_str(), lead.as_str())
    );
    // 관리자의 소유자(호출 범위 owner)가 적었으면 깨운다.
    run(&admin, set, &[&root, &doc(Some(&owner), 4)]).await;
    assert_eq!(wakes(&mut state).await.len(), 1);
    // 적은 계정이 없으면 깨우지 않는다.
    run(&admin, set, &[&root, &doc(None, 5)]).await;
    assert!(wakes(&mut state).await.is_empty());
}

/// 스냅숏(스위치 `turn` 부터) — 훑기가 미처분 단계를 `dispose` 칸에 적고(판·고친 때는 그대로), 읽기 답과 목록 행이 그것을 싣는다.
/// 문서에서 끝난 단계는 다음 훑기 전에도 바로 빠진다.
#[tokio::test]
async fn dispose_snapshot_is_written_and_shown() {
    use harkroom_server::core::msg_list::latest_rows_with;
    use harkroom_server::core::thread_plan_read::plan_view_json_with;
    use harkroom_server::loops::plan_dispose::{
        PLAN_DISPOSE_SNAPSHOT_PRIVILEGES, enable_snapshot, note_woken,
    };
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&admin, PLAN_DISPOSE_SNAPSHOT_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let account = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let lead = one(&admin, account, &["ps_lead", "agent"]).await;
    let agent = one(&admin, account, &["ps_agent", "agent"]).await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('ps-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    run(
        &admin,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&ch, &lead],
    )
    .await;
    let post = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let root = one(&admin, post, &[&ch, &lead]).await;
    // s1 진행(멈춤) · s2 시작 가능 · s3 다시 볼 때 지난 보류 · s4 앞 단계 기다림(미처분 아님).
    let doc = json!({"goal": "", "managerId": lead, "managerBy": lead, "groups": [], "steps": [
        {"id": "s1", "title": "a", "state": "active", "assigneeId": agent, "links": [], "dependsOn": []},
        {"id": "s2", "title": "b", "state": "pending", "assigneeId": agent, "links": [], "dependsOn": []},
        {"id": "s3", "title": "c", "state": "pending", "assigneeId": agent, "links": [], "dependsOn": [],
         "hold": "나중에", "reviewAt": "2025-01-01T00:00:00.000Z"},
        {"id": "s4", "title": "d", "state": "pending", "assigneeId": agent, "links": [], "dependsOn": ["s1"]}
    ]})
    .to_string();
    run(
        &admin,
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
        &[&root, &ch, &doc],
    )
    .await;
    let stamp =
        "select rev::text || ' ' || updated_at::text from thread_plan where root_id = $1::uuid";
    let snap = "select dispose::text from thread_plan where root_id = $1::uuid";
    let before = one(&admin, stamp, &[&root]).await;
    let read = async |sql: &'static str| -> Value {
        serde_json::from_str(&one(&admin, sql, &[&root]).await).unwrap()
    };

    // 스냅숏이 꺼진 훑기는 칸을 건드리지 않는다.
    sweep(&admin, &mut DisposeState::new(true)).await.unwrap();
    assert_eq!(read(snap).await, json!({}));

    let mut state = DisposeState::new(true).with_snapshot(true);
    sweep(&admin, &mut state).await.unwrap();
    let first = read(snap).await;
    let steps = first["steps"].as_object().unwrap();
    assert_eq!(
        steps.keys().collect::<Vec<_>>(),
        ["s1", "s2", "s3"],
        "{first}"
    );
    assert_eq!(
        (
            &steps["s1"]["shape"],
            &steps["s2"]["shape"],
            &steps["s3"]["shape"]
        ),
        (&json!("idle"), &json!("startable"), &json!("review_due"))
    );
    assert_eq!(steps["s1"]["state"], "active");
    assert_eq!(steps["s1"]["since"], first["at"]);
    assert!(steps["s1"].get("wokenAt").is_none());
    assert_eq!(steps["s3"]["reviewAt"], 1_735_689_600);
    assert_eq!(steps["s1"]["sig"]["delegation"], false);
    // 판 번호·고친 때는 그대로다.
    assert_eq!(one(&admin, stamp, &[&root]).await, before);
    // 바뀐 것이 없으면 다시 쓰지 않는다.
    sweep(&admin, &mut state).await.unwrap();
    assert_eq!(read(snap).await, first);

    // 관리자를 부른 때 — 스냅숏에 있는 단계에만 적힌다(없는 단계는 생기지 않는다).
    enable_snapshot();
    let called = [
        (
            "s2".to_string(),
            harkroom_server::core::plan_dispose::Shape::Startable,
        ),
        (
            "s9".to_string(),
            harkroom_server::core::plan_dispose::Shape::Idle,
        ),
    ];
    note_woken(&admin, &root, &called).await;
    let woken = read(snap).await;
    assert!(woken["steps"]["s2"]["wokenAt"].as_i64().unwrap() >= first["at"].as_i64().unwrap());
    assert!(woken["steps"]["s1"].get("wokenAt").is_none());
    assert!(woken["steps"].get("s9").is_none());
    assert_eq!(one(&admin, stamp, &[&root]).await, before);
    // 다음 훑기는 부른 때와 처음 본 때를 이어 간다.
    sweep(&admin, &mut state).await.unwrap();
    assert_eq!(read(snap).await, woken);

    // 읽기 답 — 켜져 있을 때만 미처분 단계가 실린다.
    let view = |on: bool| {
        let (admin, lead, root) = (admin.clone(), lead.clone(), root.clone());
        async move {
            let body = plan_view_json_with(&admin, &lead, &root, on).await.unwrap();
            serde_json::from_str::<Value>(&body).unwrap()["plan"].clone()
        }
    };
    assert!(view(false).await.get("undisposed").is_none());
    let shown = view(true).await;
    assert!(shown.get("stalled").is_none());
    let un = shown["undisposed"].as_object().unwrap();
    assert_eq!(un.len(), 3, "{shown}");
    assert_eq!(un["s1"]["shape"], "idle");
    assert!(un["s1"]["since"].as_str().unwrap().ends_with(".000Z"));
    assert!(un["s1"]["wokenAt"].is_null());
    assert!(un["s2"]["wokenAt"].as_str().unwrap().ends_with(".000Z"));
    assert_eq!(un["s3"]["reviewAt"], "2025-01-01T00:00:00.000Z");
    assert_eq!(un["s1"]["signals"]["turn"], false);

    // 목록 행 — 켜져 있을 때만 머리 행의 planProgress 에 미처분 수가 실린다.
    let listed = |on: bool| {
        let (admin, ch, root) = (admin.clone(), ch.clone(), root.clone());
        async move {
            let rows = latest_rows_with(&admin, &ch, on).await.unwrap();
            rows.iter()
                .map(|r| serde_json::from_str::<Value>(r).unwrap())
                .find(|r| r["id"] == root.as_str())
                .unwrap()["planProgress"]
                .clone()
        }
    };
    let quiet = listed(false).await;
    assert!(
        quiet.is_object() && quiet.get("undisposed").is_none(),
        "{quiet}"
    );
    assert_eq!(listed(true).await["undisposed"], 3);

    // 실시간 이벤트(`thread.plan.changed`)에 싣는 수 — 쓰는 트랜잭션 안에서 **새 판 문서**로 센다(목록 행과 같은 셈).
    {
        use harkroom_server::core::mcp::plan_write::{EVENT_DISPOSE_SQL, undisposed_with};
        let stored: Value = serde_json::from_str(&doc).unwrap();
        let mut ended = stored.clone();
        ended["steps"][0]["state"] = json!("done");
        let mut tx = admin.begin().await.unwrap();
        assert_eq!(
            undisposed_with(&mut tx, EVENT_DISPOSE_SQL, &root, &stored).await,
            Some(3)
        );
        // 아직 저장되지 않은 새 판에서 끝난 단계는 바로 빠진다.
        assert_eq!(
            undisposed_with(&mut tx, EVENT_DISPOSE_SQL, &root, &ended).await,
            Some(2)
        );
        // 읽기가 실패해도(그 칸을 못 읽는 풀) 수만 빠지고 바깥 트랜잭션은 산다.
        let broken =
            "select no_such_column::text, 0::int8 from thread_plan where root_id = $1::uuid";
        assert_eq!(undisposed_with(&mut tx, broken, &root, &stored).await, None);
        let alive: i32 = sqlx::query_scalar("select 1")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(alive, 1);
        // 계획 행이 없으면 모른다.
        let nobody = "00000000-0000-0000-0000-000000000000";
        assert_eq!(
            undisposed_with(&mut tx, EVENT_DISPOSE_SQL, nobody, &stored).await,
            None
        );
        tx.rollback().await.unwrap();
    }

    // 문서에서 끝난 단계는 다음 훑기 전에도 바로 빠진다. s1 이 끝나면 s4 는 다음 훑기에서 새 미처분이 된다.
    run(
        &admin,
        "update thread_plan set doc = jsonb_set(doc, '{steps,0,state}', '\"done\"') where root_id = $1::uuid",
        &[&root],
    )
    .await;
    assert_eq!(view(true).await["undisposed"].as_object().unwrap().len(), 2);
    assert_eq!(listed(true).await["undisposed"], 2);
    sweep(&admin, &mut state).await.unwrap();
    let next = read(snap).await;
    assert_eq!(
        next["steps"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["s2", "s3", "s4"],
        "{next}"
    );
    assert_eq!(
        next["steps"]["s2"]["wokenAt"],
        woken["steps"]["s2"]["wokenAt"]
    );

    // 미처분이 다 없어지면 빈 스냅숏을 적고 키도 사라진다.
    run(
        &admin,
        "update thread_plan set doc = jsonb_set(doc, '{steps}', \
           (select jsonb_agg(s || '{\"state\": \"done\"}') from jsonb_array_elements(doc->'steps') s)) where root_id = $1::uuid",
        &[&root],
    )
    .await;
    sweep(&admin, &mut state).await.unwrap();
    assert_eq!(read(snap).await["steps"], json!({}));
    assert!(view(true).await.get("undisposed").is_none());
    assert_eq!(listed(true).await["undisposed"], 0);
}

/// 멈춤 카드 조회는 스레드의 글을 다 읽지 않는다 — 카드만 든 부분 색인(271)을 짚고, 열린 카드가 있는 스레드만 낸다.
#[tokio::test]
async fn stall_card_lookup_reads_only_the_cards() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let agent = one(
        &admin,
        "insert into account(handle, display_name, kind) values ('pd_stall', 'x', 'agent') returning id::text",
        &[],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('pd-stall', 'standard') returning id::text",
        &[],
    )
    .await;
    let post = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let reply = "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid, $4::jsonb) returning id::text";
    let mut roots = vec![];
    // 열린 카드 · 답한 카드 · 닫힌 카드 · 멈춤 카드가 아닌 카드.
    for meta in [
        r#"{"ask": {}, "loopStall": {"workId": "w"}}"#,
        r#"{"ask": {"answeredWith": "continue"}, "loopStall": {"workId": "w"}}"#,
        r#"{"ask": {"closedAt": "2026-01-01"}, "loopStall": {"workId": "w"}}"#,
        r#"{"ask": {}}"#,
    ] {
        let root = one(&admin, post, &[&ch, &agent]).await;
        one(&admin, reply, &[&ch, &agent, &root, meta]).await;
        run(
            &admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             select $1::uuid, $2::uuid, 'x', 'user', $3::uuid from generate_series(1, 200)",
            &[&ch, &agent, &root],
        )
        .await;
        // 보통 카드도 섞는다 — 카드 전부를 담는 색인(347)보다 멈춤 카드만 담는 색인(271)이 싸다는 것이 자료에 드러나야 한다.
        run(
            &admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
             select $1::uuid, $2::uuid, 'x', 'user', $3::uuid, '{\"ask\": {}}'::jsonb from generate_series(1, 40)",
            &[&ch, &agent, &root],
        )
        .await;
        roots.push(root);
    }
    run(&admin, "analyze message", &[]).await;
    let found: Vec<String> = sqlx::query_scalar(STALL_CARDS_SQL)
        .bind(&roots)
        .fetch_all(&admin)
        .await
        .unwrap();
    assert_eq!(found, roots[..1]);
    let explain = format!("explain {STALL_CARDS_SQL}");
    let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(explain))
        .bind(&roots)
        .fetch_all(&admin)
        .await
        .unwrap();
    let plan = plan.join("\n");
    assert!(plan.contains("message_loop_stall_idx"), "{plan}");
}
