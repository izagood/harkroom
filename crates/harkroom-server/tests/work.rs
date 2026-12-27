//! 작업 판(`core::work`, B1)을 실제 Postgres 로 본다 — 뿌리·하위 작업 행, 사건 이력, 나무 조회와 채널 가시성.
//! 쓰기는 `WORK_PRIVILEGES` 만 가진 역할로 한다(`scripts/db-tests.sh` 가 넘긴다 — 없으면 관리 연결).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::work::{
    NewWork, Tree, append_event, create, set_state, tree, tree_filtered,
};
use serde_json::json;
use sqlx::PgPool;

async fn id(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

#[tokio::test]
async fn work_rows_events_and_tree() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["work_rs_human"]).await;
    let outsider = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["work_rs_outsider"]).await;
    let agent = id(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["work_rs_agent"],
    )
    .await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["work-rs", &human],
    )
    .await;
    for who in [&human, &agent] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(who)
        .execute(&admin)
        .await
        .unwrap();
    }
    let root_msg = id(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&ch, &human],
    )
    .await;

    // 뿌리 작업 — root_id = id, created 사건 한 줄.
    let root = create(
        &w,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &root_msg,
            source_message_id: Some(&root_msg),
            assignee_account_id: Some(&agent),
            requester_account_id: Some(&human),
            cause_account_id: Some(&human),
            title: "root",
            ..Default::default()
        },
        Some(&human),
    )
    .await
    .unwrap()
    .unwrap();
    let (root_of, parent): (String, Option<String>) =
        sqlx::query_as("select root_id::text, parent_id::text from work where id = $1::uuid")
            .bind(&root)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(root_of, root);
    assert_eq!(parent, None);

    // 하위 작업 — 채널·스레드·뿌리·원인 사람은 부모 행에서 온다(넘긴 값은 무시된다). 담당이 비면 열린 과제.
    let paths = vec!["src/a".to_string()];
    let child = create(
        &w,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &root_msg,
            parent_id: Some(&root),
            created_by_work_id: Some(&root),
            cause_account_id: Some(&outsider),
            title: "child",
            paths: &paths,
            ..Default::default()
        },
        Some(&agent),
    )
    .await
    .unwrap()
    .unwrap();
    let (c_root, c_cause, c_assignee): (String, Option<String>, Option<String>) = sqlx::query_as(
        "select root_id::text, cause_account_id::text, assignee_account_id::text from work where id = $1::uuid",
    )
    .bind(&child)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(c_root, root);
    assert_eq!(c_cause.as_deref(), Some(human.as_str()));
    assert_eq!(c_assignee, None);

    // 없는 부모 — 행을 만들지 않는다.
    let none = create(
        &w,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &root_msg,
            parent_id: Some("00000000-0000-4000-8000-000000000000"),
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(none, None);

    // 상태 바꾸기 — 같은 상태·모르는 상태는 아무것도 하지 않는다. 끝난 상태면 closed_at 이 찬다.
    assert!(set_state(&w, &child, "done", Some(&agent)).await.unwrap());
    assert!(!set_state(&w, &child, "done", Some(&agent)).await.unwrap());
    assert!(!set_state(&w, &child, "nope", Some(&agent)).await.unwrap());
    let closed: bool =
        sqlx::query_scalar("select closed_at is not null from work where id = $1::uuid")
            .bind(&child)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert!(closed);
    append_event(&w, &root, "note", Some(&agent), &json!({ "n": 1 }))
        .await
        .unwrap();
    let kinds: Vec<String> =
        sqlx::query_scalar("select kind from work_event where work_id = $1::uuid order by id")
            .bind(&child)
            .fetch_all(&admin)
            .await
            .unwrap();
    assert_eq!(kinds, ["created", "state"]);

    // 나무 — 뿌리 아래 하위 하나, 마지막 사건·열린 하위 수.
    let Tree::Ok(t) = tree(&w, &human, &root_msg).await.unwrap() else {
        panic!("member must see the tree");
    };
    assert_eq!(t["channelId"], ch.as_str());
    let works = t["works"].as_array().unwrap();
    assert_eq!(works.len(), 1);
    assert_eq!(works[0]["id"], root.as_str());
    assert_eq!(works[0]["assigneeId"], agent.as_str());
    assert_eq!(works[0]["openChildren"], 0);
    assert_eq!(works[0]["eventCount"], 2);
    assert_eq!(works[0]["lastEvent"]["kind"], "note");
    assert_eq!(works[0]["lastEvent"]["payload"]["n"], 1);
    let kid = &works[0]["children"][0];
    assert_eq!(kid["id"], child.as_str());
    assert_eq!(kid["state"], "done");
    assert_eq!(kid["paths"], json!(["src/a"]));
    assert_eq!(kid["lastEvent"]["payload"]["to"], "done");

    // 가시성 — 비공개 채널의 멤버가 아니면 막힌다. 뿌리가 아닌 글·없는 글은 NotFound.
    assert!(matches!(
        tree(&w, &outsider, &root_msg).await.unwrap(),
        Tree::Forbidden
    ));
    assert!(matches!(
        tree(&w, &human, "00000000-0000-4000-8000-000000000000")
            .await
            .unwrap(),
        Tree::NotFound
    ));

    // 상태 거르개 — 끝난 것만 고르면 뿌리(open)는 빠지고 하위가 뿌리 자리로 올라온다. 읽기는 읽기 권한만으로 된다(관리 연결이 아닌 `w`).
    let Tree::Ok(t) = tree_filtered(&w, &human, &root_msg, Some(&["done"]))
        .await
        .unwrap()
    else {
        panic!("member must see the filtered tree");
    };
    let works = t["works"].as_array().unwrap();
    assert_eq!(works.len(), 1);
    assert_eq!(works[0]["id"], child.as_str());
    assert_eq!(works[0]["children"], json!([]));
    let Tree::Ok(t) = tree_filtered(&w, &human, &root_msg, Some(&["open", "running"]))
        .await
        .unwrap()
    else {
        panic!("member must see the filtered tree");
    };
    let works = t["works"].as_array().unwrap();
    assert_eq!(works.len(), 1);
    assert_eq!(works[0]["id"], root.as_str());
    assert_eq!(works[0]["children"], json!([]));
    assert_eq!(works[0]["openChildren"], 0);
    let Tree::Ok(t) = tree_filtered(&w, &human, &root_msg, Some(&["failed"]))
        .await
        .unwrap()
    else {
        panic!("member must see the filtered tree");
    };
    assert_eq!(t["works"], json!([]));
    assert!(matches!(
        tree_filtered(&w, &outsider, &root_msg, Some(&["done"]))
            .await
            .unwrap(),
        Tree::Forbidden
    ));

    // V9a — 작업별 비용. 턴 끝 판정 사건의 임대 id 로 토큰 줄을 잇고, 임대 하나에 한 줄만 센다.
    let lease_a = "11111111-1111-4111-8111-111111111111";
    let lease_b = "22222222-2222-4222-8222-222222222222";
    for l in [lease_a, lease_b, lease_a] {
        // 같은 임대의 사건이 두 번 적혀도 한 번만 센다.
        append_event(
            &w,
            &root,
            "turn.judged",
            Some(&agent),
            &json!({ "leaseId": l }),
        )
        .await
        .unwrap();
    }
    let token_line = "insert into measure_event (kind, account_id, thread_root_id, value, detail) \
                      values ('turn.tokens', $1::uuid, $2::uuid, 0, $3::jsonb)";
    for (thread, detail) in [
        // 임대 a 의 첫 줄 — 센다.
        (
            Some(&root_msg),
            json!({ "turnLeaseId": lease_a, "input": 100, "output": 20, "cacheRead": 1000, "cacheWrite": 8, "durationMs": 1200 }),
        ),
        // 임대 b — 수가 아닌 칸은 0 으로.
        (
            Some(&root_msg),
            json!({ "turnLeaseId": lease_b, "input": 10, "output": "x", "durationMs": 300 }),
        ),
        // 스레드 꼬리표가 없는 줄(임대가 그 계정 것이 아니었다) — 세지 않는다.
        (None, json!({ "turnLeaseId": lease_b, "input": 999_999 })),
        // 이 스레드의 어느 작업과도 이어지지 않은 임대 — 세지 않는다.
        (
            Some(&root_msg),
            json!({ "turnLeaseId": "33333333-3333-4333-8333-333333333333", "input": 999_999 }),
        ),
    ] {
        sqlx::query(token_line)
            .bind(&agent)
            .bind(thread)
            .bind(detail.to_string())
            .execute(&admin)
            .await
            .unwrap();
    }
    // 임대 a 의 둘째 줄(나중에 적힘) — 세지 않는다.
    sqlx::query(
        "insert into measure_event (kind, account_id, thread_root_id, value, detail, created_at) \
         values ('turn.tokens', $1::uuid, $2::uuid, 0, $3::jsonb, now() + interval '1 second')",
    )
    .bind(&agent)
    .bind(&root_msg)
    .bind(json!({ "turnLeaseId": lease_a, "input": 999_999 }).to_string())
    .execute(&admin)
    .await
    .unwrap();
    use harkroom_server::core::work_cost;
    let read = || async {
        let costs = harkroom_server::core::work::costs(&admin, &root_msg)
            .await
            .unwrap();
        assert_eq!(costs.len(), 1);
        let c = costs[&root];
        (
            c.turns,
            c.input,
            c.output,
            c.cache_read,
            c.cache_write,
            c.duration_ms,
        )
    };
    // 합계 표는 아직 비어 있다 — 읽기는 원본 표를 훑지 않는다.
    assert!(
        harkroom_server::core::work::costs(&admin, &root_msg)
            .await
            .unwrap()
            .is_empty()
    );
    // 따라잡기(첫 기동의 되채움)가 옛 줄을 합계에 더한다. 쓰기 역할 권한만으로 돈다.
    let c = work_cost::catch_up(&w).await.unwrap();
    assert_eq!((c.judged, c.settled), (2, 2));
    assert_eq!(read().await, (2, 110, 20, 1000, 8, 1500));
    // 되풀이해도 두 번 더해지지 않는다.
    let c = work_cost::catch_up(&w).await.unwrap();
    assert_eq!((c.judged, c.tokens, c.settled), (0, 0, 0));
    assert_eq!(read().await, (2, 110, 20, 1000, 8, 1500));

    // 쓰는 때 합산 — 토큰 줄이 먼저 오고 판정이 뒤에 온다. 둘 다 와야 더해지고, 같은 줄이 다시 와도 한 번만 센다.
    let lease_c = "44444444-4444-4444-8444-444444444444";
    let line =
        |lease: &str, thread: Option<&String>, input: i64| harkroom_server::core::measure::Event {
            kind: harkroom_server::core::measure::KIND_TURN_TOKENS,
            account_id: Some(agent.clone()),
            thread_root_id: thread.cloned(),
            detail: Some(json!({ "turnLeaseId": lease, "input": input, "durationMs": 50 })),
            ..Default::default()
        };
    assert!(
        !work_cost::tokens_with(&w, &line(lease_c, Some(&root_msg), 7))
            .await
            .unwrap()
    );
    assert_eq!(read().await, (2, 110, 20, 1000, 8, 1500));
    let ev = append_event(
        &w,
        &root,
        "turn.judged",
        Some(&agent),
        &json!({ "leaseId": lease_c }),
    )
    .await
    .unwrap();
    assert!(
        work_cost::judged_with(&w, lease_c, &root, ev)
            .await
            .unwrap()
    );
    assert_eq!(read().await, (3, 117, 20, 1000, 8, 1550));
    assert!(
        !work_cost::judged_with(&w, lease_c, &root, ev)
            .await
            .unwrap()
    );
    assert!(
        !work_cost::tokens_with(&w, &line(lease_c, Some(&root_msg), 999_999))
            .await
            .unwrap()
    );
    // 판정이 먼저 오고 토큰 줄이 뒤에 온다.
    let lease_d = "55555555-5555-4555-8555-555555555555";
    assert!(
        !work_cost::judged_with(&w, lease_d, &root, ev + 1)
            .await
            .unwrap()
    );
    assert!(
        work_cost::tokens_with(&w, &line(lease_d, Some(&root_msg), 3))
            .await
            .unwrap()
    );
    // 스레드 꼬리표가 없는 줄·다른 스레드의 줄은 세지 않는다.
    let lease_e = "66666666-6666-4666-8666-666666666666";
    let elsewhere = "77777777-7777-4777-8777-777777777777".to_string();
    assert!(
        !work_cost::judged_with(&w, lease_e, &root, ev + 2)
            .await
            .unwrap()
    );
    assert!(
        !work_cost::tokens_with(&w, &line(lease_e, None, 999_999))
            .await
            .unwrap()
    );
    assert!(
        !work_cost::tokens_with(&w, &line(lease_e, Some(&elsewhere), 999_999))
            .await
            .unwrap()
    );
    assert_eq!(read().await, (4, 120, 20, 1000, 8, 1600));
    // 따라잡기가 쓰는 때 적은 줄을 다시 더하지 않는다.
    assert_eq!(work_cost::catch_up(&w).await.unwrap().settled, 0);
    assert_eq!(read().await, (4, 120, 20, 1000, 8, 1600));
    sqlx::query("delete from measure_event where kind = 'turn.tokens' and account_id = $1::uuid")
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();

    // 채널을 지우면 작업·사건도 같이 지워진다(FK cascade). `channel_member`·`message` 는 cascade 가 아니라 먼저 지운다
    // (운영의 채널 삭제와 같은 순서) — 글을 지울 때 `work.thread_root_id` cascade 로 작업·사건이 따라 지워진다.
    for sql in [
        "delete from channel_member where channel_id = $1::uuid",
        "delete from message where channel_id = $1::uuid",
        "delete from channel where id = $1::uuid",
    ] {
        sqlx::query(sql).bind(&ch).execute(&admin).await.unwrap();
    }
    let left: i64 = sqlx::query_scalar("select count(*) from work")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
    for sql in [
        "select count(*) from work_cost",
        "select count(*) from work_cost_turn where work_id is not null",
    ] {
        let left: i64 = sqlx::query_scalar(sql).fetch_one(&admin).await.unwrap();
        assert_eq!(left, 0, "{sql}");
    }
    let left: i64 = sqlx::query_scalar("select count(*) from work_event")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
