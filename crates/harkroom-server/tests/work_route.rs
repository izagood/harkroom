//! 글 → 작업 라우팅(`core::work_route`, B2 그림자)을 실제 Postgres 로 본다 — 새 작업 → 기존 작업 → 되풀이해도 그대로.
//! 쓰기는 `WORK_GRANTS` 만 가진 역할로 한다(`scripts/db-tests.sh` 가 넘긴다 — 없으면 관리 연결).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::work::set_state;
use harkroom_server::core::work_route::{Decision, EVENT_ROUTED, route_with};
use sqlx::PgPool;

async fn id(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// (작업 수, 라우팅 사건 수) — 그 스레드 전체.
async fn counts(admin: &PgPool, thread: &str) -> (i64, i64) {
    sqlx::query_as(
        "select (select count(*) from work where thread_root_id = $1::uuid), \
                (select count(*) from work_event e join work w on w.id = e.work_id \
                  where w.thread_root_id = $1::uuid and e.kind = $2)",
    )
    .bind(thread)
    .bind(EVENT_ROUTED)
    .fetch_one(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn routes_new_then_existing_and_is_idempotent() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["route_rs_human"]).await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = id(&admin, AGENT, &["route_rs_agent"]).await;
    let other = id(&admin, AGENT, &["route_rs_other"]).await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["route-rs", &human],
    )
    .await;
    const ROOT: &str = "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'secret body text', 'user', $3::jsonb) returning id::text";
    const REPLY: &str = "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'secret body text', 'user', '{}', $3::uuid) returning id::text";
    let root_msg = id(&admin, ROOT, &[&ch, &human, "{}"]).await;
    // 받은 계정에 사람이 섞여 있어도 에이전트만 라우팅한다.
    let both = vec![human.clone(), agent.clone()];

    // 1. 뿌리 글 — 열린 작업이 없어 새 뿌리 작업. 뿌리 글은 자기 자신이 스레드 뿌리다.
    let made = route_with(&w, &root_msg, &both).await.unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, Decision::New);
    let first = made[0].0.clone();
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        String,
        String,
        bool,
    );
    let row: Row = sqlx::query_as(
        "select thread_root_id::text, source_message_id::text, assignee_account_id::text, requester_account_id::text, \
                state, title, body, channel_id::text, parent_id is null and root_id = id from work where id = $1::uuid",
    )
    .bind(&first)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(row.0, root_msg);
    assert_eq!(row.1.as_deref(), Some(root_msg.as_str()));
    assert_eq!(row.2.as_deref(), Some(agent.as_str()));
    assert_eq!(row.3.as_deref(), Some(human.as_str()));
    assert_eq!(row.4, "open");
    // 본문을 작업 행에 베끼지 않는다.
    assert_eq!((row.5.as_str(), row.6.as_str()), ("", ""));
    assert_eq!(row.7, ch);
    assert!(row.8);
    let (actor, payload): (Option<String>, String) = sqlx::query_as(
        "select actor_account_id::text, payload::text from work_event where work_id = $1::uuid and kind = $2",
    )
    .bind(&first)
    .bind(EVENT_ROUTED)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(actor.as_deref(), Some(human.as_str()));
    let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        payload,
        serde_json::json!({ "messageId": root_msg, "decision": "new" })
    );
    assert_eq!(counts(&admin, &root_msg).await, (1, 1));

    // 2. 같은 글로 다시 — 아무것도 늘지 않는다.
    assert!(route_with(&w, &root_msg, &both).await.unwrap().is_empty());
    assert_eq!(counts(&admin, &root_msg).await, (1, 1));

    // 3. 답글 — 열린 작업으로 간다. 그 작업의 상태·고친 때는 그대로다.
    let before: (String, String) =
        sqlx::query_as("select state, updated_at::text from work where id = $1::uuid")
            .bind(&first)
            .fetch_one(&admin)
            .await
            .unwrap();
    let reply = id(&admin, REPLY, &[&ch, &human, &root_msg]).await;
    let made = route_with(&w, &reply, &both).await.unwrap();
    assert_eq!(
        made,
        vec![(first.clone(), Decision::Existing(first.clone()))]
    );
    assert_eq!(counts(&admin, &root_msg).await, (1, 2));
    let after: (String, String) =
        sqlx::query_as("select state, updated_at::text from work where id = $1::uuid")
            .bind(&first)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(before, after);

    // 4. 되풀이 — 그대로.
    assert!(route_with(&w, &reply, &both).await.unwrap().is_empty());
    assert_eq!(counts(&admin, &root_msg).await, (1, 2));

    // 5. 다른 에이전트는 자기 작업이 따로 생긴다(같은 스레드여도 남의 작업으로 가지 않는다).
    let made = route_with(&w, &reply, std::slice::from_ref(&other))
        .await
        .unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, Decision::New);
    assert_ne!(made[0].0, first);
    assert_eq!(counts(&admin, &root_msg).await, (2, 3));

    // 6. 작업이 끝난 뒤의 글은 새 작업이다.
    assert!(set_state(&w, &first, "done", None).await.unwrap());
    let reply2 = id(&admin, REPLY, &[&ch, &human, &root_msg]).await;
    let made = route_with(&w, &reply2, &both).await.unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, Decision::New);
    assert_ne!(made[0].0, first);
    assert_eq!(counts(&admin, &root_msg).await, (3, 4));

    // 7. 위임 글·사람만 받은 글·없는 글은 건너뛴다.
    let deleg = id(&admin, ROOT, &[&ch, &human, r#"{"kind":"delegation"}"#]).await;
    assert!(route_with(&w, &deleg, &both).await.unwrap().is_empty());
    assert_eq!(counts(&admin, &deleg).await, (0, 0));
    let reply3 = id(&admin, REPLY, &[&ch, &human, &root_msg]).await;
    assert!(
        route_with(&w, &reply3, std::slice::from_ref(&human))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(route_with(&w, &reply3, &[]).await.unwrap().is_empty());
    let gone = "00000000-0000-4000-8000-0000000000ff";
    assert!(route_with(&w, gone, &both).await.unwrap().is_empty());
    assert_eq!(counts(&admin, &root_msg).await, (3, 4));
}

/// 라우팅 사건을 못 쓰면 새 작업 행도 남지 않는다 — 작업·사건이 한 트랜잭션이다(사건 없는 뿌리 작업이 남으면 그 글은
/// 턴 끝 판정·목적 루프에서 근삿값으로 떨어지고, 다음 글이 그 작업을 「기존」으로 잡는다).
#[tokio::test]
async fn a_failed_routed_event_leaves_no_work_row() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["route_tx_human"]).await;
    let agent = id(
        &admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["route_tx_agent"],
    )
    .await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["route-tx", &human],
    )
    .await;
    let msg = id(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[&ch, &human],
    )
    .await;
    // 이 글의 라우팅 사건만 막는다(같은 DB 에서 같이 도는 다른 시험은 건드리지 않는다).
    for sql in [
        "create table if not exists route_tx_block (message_id text primary key)",
        "grant select on route_tx_block to public",
        "create or replace function route_tx_block_fn() returns trigger language plpgsql as $$ \
         begin \
           if new.kind = 'message.routed' and exists \
              (select 1 from route_tx_block b where b.message_id = new.payload->>'messageId') then \
             raise exception 'route_tx_block'; \
           end if; \
           return new; \
         end $$",
        "create or replace trigger route_tx_block_trg before insert on work_event \
         for each row execute function route_tx_block_fn()",
    ] {
        sqlx::query(sql).execute(&admin).await.unwrap();
    }
    sqlx::query("insert into route_tx_block values ($1)")
        .bind(&msg)
        .execute(&admin)
        .await
        .unwrap();

    let agents = vec![agent.clone()];
    assert!(route_with(&w, &msg, &agents).await.is_err());
    assert_eq!(counts(&admin, &msg).await, (0, 0));

    // 막힘이 풀리면 같은 글이 그대로 새 작업으로 간다(앞 시도가 남긴 것이 없다).
    sqlx::query("delete from route_tx_block where message_id = $1")
        .bind(&msg)
        .execute(&admin)
        .await
        .unwrap();
    let made = route_with(&w, &msg, &agents).await.unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, Decision::New);
    assert_eq!(counts(&admin, &msg).await, (1, 1));
}

/// P2a 쪼개기 — `shadow` 는 판정을 바꾸지 않고 사람이 새로 부른 맨글에만 `wouldBe: "new"` 를 적는다. `on` 은 그 글만 새 작업으로
/// 보내고 `splitFrom` 을 적는다. 인용·카드 링크·버튼 누름·에이전트 글은 어느 모드든 예전처럼 열린 작업으로 간다.
#[tokio::test]
async fn split_shadow_marks_fresh_human_posts_and_on_moves_only_them() {
    use harkroom_server::core::work_route::{Split, route_with_split};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = id(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["split_rs_human"]).await;
    let agent = id(&admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &["split_rs_agent"]).await;
    let ch = id(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["split-rs", &human],
    )
    .await;
    let root = id(
        &admin,
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'first ask', 'user', '{}') returning id::text",
        &[&ch, &human],
    )
    .await;
    const REPLY: &str = "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, $3, 'user', $4::jsonb, $5::uuid) returning id::text";
    let reply = |author: String, body: &'static str, meta: &'static str| {
        let (admin, ch, root) = (admin.clone(), ch.clone(), root.clone());
        async move { id(&admin, REPLY, &[&ch, &author, body, meta, &root]).await }
    };
    let agents = vec![agent.clone()];
    let payload_of = |work: String, msg: String| {
        let admin = admin.clone();
        async move {
            let p: String = sqlx::query_scalar(
                "select payload::text from work_event where work_id = $1::uuid and kind = $2 and payload->>'messageId' = $3",
            )
            .bind(&work)
            .bind(EVENT_ROUTED)
            .bind(&msg)
            .fetch_one(&admin)
            .await
            .unwrap();
            serde_json::from_str::<serde_json::Value>(&p).unwrap()
        }
    };

    // 뿌리 — 열린 작업이 없어 새 작업(쪼개기와 무관).
    let made = route_with_split(&w, &root, &agents, false, Split::Shadow)
        .await
        .unwrap();
    assert_eq!(made[0].1, Decision::New);
    let first = made[0].0.clone();
    assert!(
        payload_of(first.clone(), root.clone())
            .await
            .get("wouldBe")
            .is_none()
    );

    // shadow: 사람 맨글 — 판정은 그대로, wouldBe 만.
    let fresh = reply(human.clone(), "another thing please", "{}").await;
    let made = route_with_split(&w, &fresh, &agents, false, Split::Shadow)
        .await
        .unwrap();
    assert_eq!(
        made,
        vec![(first.clone(), Decision::Existing(first.clone()))]
    );
    assert_eq!(
        payload_of(first.clone(), fresh.clone()).await,
        serde_json::json!({ "messageId": fresh, "decision": "existing", "wouldBe": "new" })
    );

    // shadow: 쪼개기 후보가 아닌 글 — wouldBe 없음.
    let not_fresh = [
        reply(
            human.clone(),
            "see harkroom://message/00000000-0000-4000-8000-000000000001",
            "{}",
        )
        .await,
        reply(human.clone(), "> quoted line\nyes that", "{}").await,
        reply(human.clone(), "pressed", r#"{"uiAction":{"value":"a"}}"#).await,
        reply(agent.clone(), "agent note", "{}").await,
    ];
    for m in &not_fresh {
        let made = route_with_split(&w, m, &agents, false, Split::Shadow)
            .await
            .unwrap();
        assert_eq!(
            made,
            vec![(first.clone(), Decision::Existing(first.clone()))],
            "{m}"
        );
        assert!(
            payload_of(first.clone(), m.clone())
                .await
                .get("wouldBe")
                .is_none(),
            "{m}"
        );
    }
    assert_eq!(counts(&admin, &root).await, (1, 6));

    // off: 사람 맨글도 예전 그대로(표지 없음).
    let off = reply(human.clone(), "plain again", "{}").await;
    let made = route_with_split(&w, &off, &agents, false, Split::Off)
        .await
        .unwrap();
    assert_eq!(
        made,
        vec![(first.clone(), Decision::Existing(first.clone()))]
    );
    assert!(
        payload_of(first.clone(), off.clone())
            .await
            .get("wouldBe")
            .is_none()
    );

    // on: 사람 맨글은 새 뿌리 작업, splitFrom 은 붙었을 작업.
    let moved = reply(human.clone(), "a new job", "{}").await;
    let made = route_with_split(&w, &moved, &agents, false, Split::On)
        .await
        .unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, Decision::New);
    let second = made[0].0.clone();
    assert_ne!(second, first);
    assert_eq!(
        payload_of(second.clone(), moved.clone()).await,
        serde_json::json!({ "messageId": moved, "decision": "new", "splitFrom": first })
    );
    // on: 인용 글은 열린 작업으로 간다(새 작업이 생기지 않는다).
    let quoted = reply(human.clone(), "> a new job\nmore on that", "{}").await;
    let made = route_with_split(&w, &quoted, &agents, false, Split::On)
        .await
        .unwrap();
    assert_eq!(made.len(), 1);
    assert!(matches!(made[0].1, Decision::Existing(_)));
    assert_eq!(counts(&admin, &root).await, (2, 9));
    // 되풀이해도 그대로.
    assert!(
        route_with_split(&w, &moved, &agents, false, Split::On)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(counts(&admin, &root).await, (2, 9));
}
