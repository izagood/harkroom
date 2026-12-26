//! 에이전트 폴·판정 원천(`core::wake_source`·`core::wake_only`, E3-5)을 실제 Postgres 로 본다 — 깨움 행만 읽어 `wire_id` 를 내주는지,
//! 임대 거르기를 따르는지, 읽음이 깨움을 닫아 다시 나오지 않는지, 판정 문장(깨움 행 판)이 서버에서 준비되는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기는 그 역할(같이 쓰기 권한 + inbox 읽음 칸)로 돈다.
use harkroom_server::core::inbox_list::{InboxQuery, list_inbox};
use harkroom_server::core::wake_only::{alone, mark_read};
use harkroom_server::core::wake_origin::{Stamp, WakeOrigin};
use harkroom_server::core::wake_source::WAKE_SOURCE_PRIVILEGES;
use harkroom_server::core::wake_write::write_now;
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

async fn message(admin: &PgPool, ch: &str, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
    )
    .bind(ch)
    .bind(author)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn inbox(admin: &PgPool, who: &str, msg: &str) -> i64 {
    sqlx::query_scalar(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention') returning id",
    )
    .bind(who)
    .bind(msg)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn ids(pool: &PgPool, me: &str, q: InboxQuery) -> Vec<i64> {
    list_inbox(pool, me, q, false)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect()
}

const WAKE: InboxQuery = InboxQuery::WakeOnly { unleased: false };
const WAKE_UNLEASED: InboxQuery = InboxQuery::WakeOnly { unleased: true };

#[tokio::test]
async fn wake_source_serves_only_open_wake_rows() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&admin, WAKE_SOURCE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "read role lacks {missing:?}");

    let agent = account(&admin, "ws-agent", "agent").await;
    let other = account(&admin, "ws-other", "agent").await;
    let human = account(&admin, "ws-human", "human").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('ws-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let mut rows = Vec::new();
    for _ in 0..4 {
        let m = message(&admin, &ch, &human).await;
        rows.push((inbox(&admin, &agent, &m).await, m));
    }
    let theirs_msg = message(&admin, &ch, &human).await;
    let theirs = inbox(&admin, &other, &theirs_msg).await;
    let (open, no_wake, closed, leased) = (rows[0].0, rows[1].0, rows[2].0, rows[3].0);

    // 깨움 행이 하나도 없으면 비어 있다 — 에이전트 inbox 줄은 읽지 않는다.
    assert!(ids(&admin, &agent, WAKE).await.is_empty());

    // `no_wake` 만 빼고 깨움 행으로 옮긴다(같이 쓰기와 같은 문장 — 옮긴 inbox 줄은 지운다).
    for (id, m) in &rows {
        if *id == no_wake {
            continue;
        }
        let mut tx = w.begin().await.unwrap();
        write_now(
            &mut tx,
            m,
            std::slice::from_ref(&agent),
            &Stamp::unknown(WakeOrigin::HumanReply),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let mut tx = w.begin().await.unwrap();
    write_now(
        &mut tx,
        &theirs_msg,
        std::slice::from_ref(&other),
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let left: i64 = sqlx::query_scalar(
        "select count(*) from inbox where account_id = any(array[$1::uuid, $2::uuid])",
    )
    .bind(&agent)
    .bind(&other)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(left, 1, "only the row never moved stays in inbox");

    // 내주는 id 는 옮긴 inbox 줄의 id(= wire_id) 그대로다. 남의 줄은 섞이지 않는다.
    assert_eq!(ids(&admin, &agent, WAKE).await, vec![open, closed, leased]);
    assert_eq!(ids(&admin, &other, WAKE).await, vec![theirs]);

    // 닫힌 깨움(done·canceled)은 내주지 않는다.
    sqlx::query("update wake set state = 'canceled', closed_at = now() where wire_id = $1")
        .bind(closed)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(ids(&admin, &agent, WAKE).await, vec![open, leased]);

    // `delivered` 도 열린 깨움이다.
    sqlx::query("update wake set state = 'delivered' where wire_id = $1")
        .bind(open)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(ids(&admin, &agent, WAKE).await, vec![open, leased]);

    // 임대 거르기 — 살아 있는 임대가 걸린 깨움을 뺀다.
    sqlx::query("update wake set claimed_by = 'r1', claimed_until = now() + interval '2 minutes' where wire_id = $1")
        .bind(leased)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(ids(&admin, &agent, WAKE_UNLEASED).await, vec![open]);
    assert_eq!(ids(&admin, &agent, WAKE).await, vec![open, leased]);

    // 읽음(같은 번호)은 깨움을 닫는다 — 다시 나오지 않는다.
    assert_eq!(mark_read(&w, &agent, &[open]).await.unwrap(), 1);
    assert_eq!(ids(&admin, &agent, WAKE).await, vec![leased]);
    let state: String = sqlx::query_scalar("select state from wake where wire_id = $1")
        .bind(open)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(state, "done");
    // 남의 번호를 읽음으로 넘겨도 아무것도 바뀌지 않는다.
    assert_eq!(mark_read(&w, &agent, &[theirs]).await.unwrap(), 0);
    assert_eq!(ids(&admin, &other, WAKE).await, vec![theirs]);
}

/// 문장을 서버에 준비만 시켜 본다 — 글자·표·칸이 맞는지(값은 넣지 않는다).
async fn prepares(conn: &mut sqlx::PgConnection, name: &str, sql: &str) {
    let text: &'static str = Box::leak(format!("prepare ed_{name} as {sql}").into_boxed_str());
    sqlx::raw_sql(text)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let drop: &'static str = Box::leak(format!("deallocate ed_{name}").into_boxed_str());
    sqlx::raw_sql(drop).execute(&mut *conn).await.unwrap();
}

async fn truth(pool: &PgPool, sql: &str, a: &str, b: &str) -> bool {
    let text: &'static str = Box::leak(sql.to_owned().into_boxed_str());
    sqlx::query_scalar(text)
        .bind(a)
        .bind(b)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 나머지 읽는 곳(ED)의 깨움 행 판 문장을 실제 Postgres 로 본다 — 서버가 기동 때 같은 꼴로 바꿔 쓴다.
#[tokio::test]
async fn reader_wake_statements_prepare_and_follow_wake_rows() {
    use harkroom_server::core::wake_source::{
        BARE_FROM, FACTS_FROM, GATE_AWAITING_FROM, WAKE_READER_PRIVILEGES,
    };
    use harkroom_server::core::{ask, delegation_recall, turn_end_judge, work_claim};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&admin, WAKE_READER_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "read role lacks {missing:?}");

    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let g = |k: &str| golden[k].as_str().unwrap().to_owned();
    let notice = alone(
        delegation_recall::NOTICE_EXISTS_SQL,
        "from inbox where ",
        " ni where ",
        1,
    );
    let woken = alone(ask::WOKEN_SQL, BARE_FROM, " ei where ", 1);
    let mut conn = admin.acquire().await.unwrap();
    for (name, sql) in [
        (
            "pull_candidate",
            work_claim::PULL_CANDIDATE_WAKE_SQL.to_owned(),
        ),
        ("pull_claim", work_claim::PULL_CLAIM_WAKE_SQL.to_owned()),
        (
            "close_check",
            alone(
                turn_end_judge::CLOSE_CHECK_SQL,
                "join inbox i on",
                " i on",
                1,
            ),
        ),
        (
            "stale",
            alone(
                harkroom_server::loops::stale::CANDIDATES_SQL,
                "from inbox i ",
                " i ",
                1,
            ),
        ),
        (
            "oldest_unread",
            alone(
                harkroom_server::health::OLDEST_UNREAD,
                "from inbox i ",
                " i ",
                1,
            ),
        ),
        ("notice", notice.clone()),
        ("woken", woken.clone()),
        (
            "gate",
            alone(&g("gate_awaiting"), GATE_AWAITING_FROM, " i\n", 1),
        ),
        (
            "already",
            alone(&g("edit_inbox_already"), BARE_FROM, " ei where ", 1),
        ),
        (
            "facts",
            alone(&g("thread_status_facts"), FACTS_FROM, " i join t ", 2),
        ),
    ] {
        prepares(&mut conn, name, &sql).await;
    }
    drop(conn);

    let agent = account(&admin, "ed-agent", "agent").await;
    let human = account(&admin, "ed-human", "human").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('ed-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let put = |who: String, msg: String| {
        let admin = admin.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'delegation_update') returning id",
            )
            .bind(who)
            .bind(msg)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };
    let wake = |who: String, msg: String, state: &'static str| {
        let admin = admin.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
                 values ('delegation_update', $1::uuid, $2::uuid, 'delegation_update', nextval(pg_get_serial_sequence('inbox', 'id')), $3) returning wire_id",
            )
            .bind(who)
            .bind(msg)
            .bind(state)
            .fetch_one(&admin)
            .await
            .unwrap()
        }
    };

    // 알림 중복 검사: 에이전트는 열린 깨움이 있을 때만(에이전트 inbox 줄은 보지 않는다), 사람은 inbox 줄로 「이미 있다」.
    let m1 = message(&admin, &ch, &human).await;
    put(agent.clone(), m1.clone()).await;
    assert!(!truth(&admin, &notice, &agent, &m1).await);
    let wire = wake(agent.clone(), m1.clone(), "pending").await;
    assert!(truth(&admin, &notice, &agent, &m1).await);
    sqlx::query("update wake set state = 'done', closed_at = now() where wire_id = $1")
        .bind(wire)
        .execute(&admin)
        .await
        .unwrap();
    assert!(!truth(&admin, &notice, &agent, &m1).await);
    put(human.clone(), m1.clone()).await;
    assert!(truth(&admin, &notice, &human, &m1).await);

    // 「이미 불렸나」: 깨움 행이 있으면 불린 것이다. 갈음으로 닫힌(canceled) 깨움은 세지 않는다.
    let m2 = message(&admin, &ch, &human).await;
    assert!(!truth(&admin, &woken, &agent, &m2).await);
    wake(agent.clone(), m2.clone(), "canceled").await;
    assert!(!truth(&admin, &woken, &agent, &m2).await);
    let m3 = message(&admin, &ch, &human).await;
    wake(agent.clone(), m3.clone(), "done").await;
    assert!(truth(&admin, &woken, &agent, &m3).await);
    assert!(!truth(&admin, ask::WOKEN_SQL, &agent, &m3).await);
    put(human.clone(), m2.clone()).await;
    assert!(truth(&admin, &woken, &human, &m2).await);
    // 치우지 않는다 — 시험 DB 는 스크립트가 통째로 버리고, 옆 시험은 자기 계정 줄만 본다.
}
