//! 얇은 작업 행(`core::light_work`, s58)을 실제 Postgres 로 본다 — 열린 작업이 없을 때만 뿌리 작업 한 줄이 서고,
//! 같은 글로는 한 번만 서며, 다른 글이 라우팅되면 더는 얇지 않고, 기다릴 것 없이 끝난 턴은 그 행을 닫는다(`by: light`).
//! 쓰기는 `WORK_GRANTS` 만 가진 역할로 한다(`scripts/db-tests.sh` 가 넘긴다 — 없으면 관리 연결).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::light_work::{EVENT_LIGHT, VIA_CALL, VIA_WAKE, ensure_on, still_light};
use harkroom_server::core::turn_end_judge::{Mode, Verdict, judge_with};
use harkroom_server::core::turn_lease::{Issue, end, issue};
use harkroom_server::core::work_route::{EVENT_ROUTED, route_with};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

/// 그 스레드에서 그 에이전트의 (작업 수, 열린 작업 수).
async fn rows(admin: &PgPool, thread: &str, agent: &str) -> (i64, i64) {
    sqlx::query_as(
        "select count(*), count(*) filter (where closed_at is null) from work \
          where thread_root_id = $1::uuid and assignee_account_id = $2::uuid",
    )
    .bind(thread)
    .bind(agent)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 자기 트랜잭션으로 한 번 세워 본다.
async fn make(w: &PgPool, message: &str, agent: &str, via: &'static str) -> Option<String> {
    let mut tx = w.begin().await.unwrap();
    let made = ensure_on(&mut tx, message, agent, via).await.unwrap();
    tx.commit().await.unwrap();
    made.map(|m| m.work_id)
}

const ROOT: &str = "insert into message(channel_id, author_id, body, kind) \
     values ($1::uuid, $2::uuid, 'secret body text', 'user') returning id::text";
const REPLY: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id) \
     values ($1::uuid, $2::uuid, 'secret body text', 'user', $3::uuid) returning id::text";
const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
     values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending') returning id::text";

#[tokio::test]
async fn light_row_is_made_once_and_closed_by_a_turn_with_nothing_to_wait_for() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => admin.clone(),
    };
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["light_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let agent = one(&admin, AGENT, &["light_rs_agent"]).await;
    let other = one(&admin, AGENT, &["light_rs_other"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "light-rs-op"],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["light-rs", &human],
    )
    .await;

    // ① 열린 작업이 없는 스레드 — 뿌리 작업 한 줄, 본문은 베끼지 않고, 표지 사건과 라우팅 사건이 선다.
    let call = one(&admin, ROOT, &[&ch, &other]).await;
    let first = make(&w, &call, &agent, VIA_CALL).await.expect("made");
    type Row = (
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        String,
        bool,
        bool,
    );
    let row: Row = sqlx::query_as(
        "select thread_root_id::text, source_message_id::text, requester_account_id::text, state, title, body, \
                parent_id is null and root_id = id, cause_account_id is null and mandate_id is null \
           from work where id = $1::uuid",
    )
    .bind(&first)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(row.0, call);
    assert_eq!(row.1.as_deref(), Some(call.as_str()));
    assert_eq!(row.2.as_deref(), Some(other.as_str()));
    assert_eq!(row.3, "open");
    assert_eq!((row.4.as_str(), row.5.as_str()), ("", ""));
    // 뿌리 작업이고, 원인 사람·위임장 칸은 비어 있다 — 권한의 근거가 아니다.
    assert!(row.6 && row.7);
    let events: Vec<(String, String)> = sqlx::query_as(
        "select kind, payload::text from work_event where work_id = $1::uuid and kind in ($2, $3) order by id",
    )
    .bind(&first)
    .bind(EVENT_LIGHT)
    .bind(EVENT_ROUTED)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    let payload = |i: usize| serde_json::from_str::<serde_json::Value>(&events[i].1).unwrap();
    assert_eq!(events[0].0, EVENT_LIGHT);
    assert_eq!(payload(0), serde_json::json!({ "via": "call" }));
    assert_eq!(events[1].0, EVENT_ROUTED);
    assert_eq!(
        payload(1),
        serde_json::json!({ "messageId": call, "decision": "new", "light": true })
    );
    assert!(still_light(&w, &first).await.unwrap());

    // ② 열린 작업이 있으면 아무것도 하지 않는다 — 같은 글이든 다른 글(예약 줄)이든. 다른 에이전트는 제 줄을 따로 갖는다.
    assert!(make(&w, &call, &agent, VIA_CALL).await.is_none());
    let line = one(&admin, REPLY, &[&ch, &agent, &call]).await;
    assert!(make(&w, &line, &agent, VIA_WAKE).await.is_none());
    assert_eq!(rows(&admin, &call, &agent).await, (1, 1));
    assert!(make(&w, &call, &other, VIA_CALL).await.is_some());
    assert_eq!(rows(&admin, &call, &agent).await, (1, 1));
    // 없는 글이면 세우지 않는다.
    assert!(
        make(&w, "00000000-0000-4000-8000-000000000000", &agent, VIA_WAKE)
            .await
            .is_none()
    );

    // ③ 그 글로 뜬 턴이 글 없이, 기다릴 것 없이 끝났다 — 판정이 그 행을 찾고(routed) 닫는다(`by: light`).
    one(&admin, WAKE, &[&agent, &call]).await;
    let Issue::Ok(i) = issue(&w, &agent, &op, &call, None).await.unwrap() else {
        panic!("lease not issued");
    };
    assert!(end(&w, &i.lease_id, &i.token, &agent).await.unwrap());
    // 러너가 턴을 끝내며 그 글의 깨움 행을 읽음으로 닫는다 — 안 읽힌 글이 남은 행은 닫지 않는다.
    sqlx::query(
        "update wake set state = 'done', closed_at = now() \
          where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered')",
    )
    .bind(&agent)
    .bind(&call)
    .execute(&admin)
    .await
    .unwrap();
    let j = judge_with(&w, &i.lease_id, &agent, Mode::On)
        .await
        .unwrap()
        .expect("judged");
    assert_eq!(j.verdict, Verdict::Silent);
    assert!(!j.facts.posted_any);
    let target = j.target.clone().unwrap();
    assert_eq!(
        (target.work_id.as_str(), target.root, target.via.as_str()),
        (first.as_str(), true, "routed")
    );
    assert_eq!(j.close.map(|c| (c.by, c.state)), Some(("light", "done")));
    assert!(j.closed, "{:?}", j.skip);
    assert_eq!(rows(&admin, &call, &agent).await, (1, 0));
    let by: String = sqlx::query_scalar(
        "select payload->>'by' from work_event where work_id = $1::uuid and kind = 'state' order by id desc limit 1",
    )
    .bind(&first)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(by, "light");

    // ④ 닫힌 뒤: 같은 글로는 다시 서지 않고(한 번만), 새 글(울린 예약 줄)로는 새 줄이 선다.
    assert!(make(&w, &call, &agent, VIA_CALL).await.is_none());
    let second = make(&w, &line, &agent, VIA_WAKE).await.expect("made");
    assert_ne!(second, first);
    assert_eq!(rows(&admin, &call, &agent).await, (2, 1));

    // ⑤ 다른 글이 그 행으로 라우팅되면(사람이 그 스레드에 일을 시켰다) 더는 얇지 않다 — 글 없이 끝난 턴이 닫지 않는다.
    let ask = one(&admin, REPLY, &[&ch, &human, &call]).await;
    let made = route_with(&w, &ask, std::slice::from_ref(&agent))
        .await
        .unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].0, second);
    assert!(!still_light(&w, &second).await.unwrap());
    one(&admin, WAKE, &[&agent, &ask]).await;
    let Issue::Ok(i) = issue(&w, &agent, &op, &ask, None).await.unwrap() else {
        panic!("lease not issued");
    };
    assert!(end(&w, &i.lease_id, &i.token, &agent).await.unwrap());
    let j = judge_with(&w, &i.lease_id, &agent, Mode::On)
        .await
        .unwrap()
        .expect("judged");
    assert_eq!(j.verdict, Verdict::Silent);
    assert_eq!(j.target.as_ref().unwrap().work_id, second);
    assert_eq!(j.close, None);
    assert_eq!(rows(&admin, &call, &agent).await, (2, 1));
}
