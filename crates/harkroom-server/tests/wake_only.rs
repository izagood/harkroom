//! 깨움 행 정본(`core::wake_only`, E3-2·E3-3)을 실제 Postgres 로 본다 — 폴이 열린 깨움 행만 내주는지(볼 수 없는 채널은 빼고),
//! 읽음·임대가 내 계정 깨움에만 걸리는지, 판정 문장(E3-3)이 깨움 행 모양에서 돌고 에이전트 inbox 줄을 읽지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기는 그 역할(`WAKE_ONLY_WRITE_PRIVILEGES`)로 돈다.
use harkroom_server::core::inbox_list::{InboxQuery, list_inbox};
use harkroom_server::core::wake_only::{
    self, INBOX_SHAPE, NOTIFIED_ORDER_SQL, WAKE_ONLY_READ_PRIVILEGES, WAKE_ONLY_WRITE_PRIVILEGES,
    alone,
};
use harkroom_server::core::wake_origin::{Stamp, WakeOrigin};
use harkroom_server::core::wake_write::{write_alone, write_now};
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

async fn channel(admin: &PgPool, name: &str, visibility: &str) -> String {
    sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ($1, 'standard', $2) returning id::text",
    )
    .bind(name)
    .bind(visibility)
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

/// inbox 줄 하나 + 같은 트랜잭션의 깨움 행(같이 쓰기 — 옮긴 에이전트 inbox 줄은 지운다). 돌려주는 값은 그 줄 id(= wire_id).
async fn called(admin: &PgPool, who: &str, msg: &str, reason: &str) -> i64 {
    let mut tx = admin.begin().await.unwrap();
    let id: i64 = sqlx::query_scalar(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, $3) returning id",
    )
    .bind(who)
    .bind(msg)
    .bind(reason)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    write_now(
        &mut tx,
        msg,
        &[who.to_owned()],
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn wake_state(admin: &PgPool, wire: i64) -> (String, Option<String>) {
    sqlx::query_as("select state, claimed_by from wake where wire_id = $1")
        .bind(wire)
        .fetch_one(admin)
        .await
        .unwrap()
}

fn ids(rows: &[harkroom_server::core::inbox_list::InboxRow]) -> Vec<i64> {
    rows.iter().map(|r| r.id).collect()
}

/// 폴·임대·읽음 — 깨움 행에서, 내 계정 것만.
#[tokio::test]
async fn poll_lease_and_read_come_from_wake_rows() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let want: Vec<(&str, &str)> = WAKE_ONLY_READ_PRIVILEGES
        .iter()
        .chain(WAKE_ONLY_WRITE_PRIVILEGES)
        .copied()
        .collect();
    let missing = harkroom_server::write::missing_in(&w, &want, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    let a = account(&admin, "wo-a", "agent").await;
    let b = account(&admin, "wo-b", "agent").await;
    let h = account(&admin, "wo-h", "human").await;
    let open = channel(&admin, "wo-open", "public").await;
    let hidden = channel(&admin, "wo-hidden", "private").await;
    let m1 = message(&admin, &open, &h).await;
    let m2 = message(&admin, &open, &h).await;
    let m3 = message(&admin, &hidden, &h).await;

    let i1 = called(&admin, &a, &m1, "mention").await;
    let i2 = called(&admin, &a, &m2, "mention").await;
    // 볼 수 없는 채널의 부름 — 깨움 행이 열려 있어도 내주지 않는다(#1018 F1 거르기가 남아 있다).
    let i3 = called(&admin, &a, &m3, "mention").await;
    // 닫힌 깨움 — 내주지 않는다.
    sqlx::query("update wake set state = 'done', closed_at = now() where wire_id = $1")
        .bind(i2)
        .execute(&admin)
        .await
        .unwrap();
    // inbox 줄 없이 쓴 깨움 행(단독 쓰기)도 같이 내준다.
    let mut tx = admin.begin().await.unwrap();
    let lone = write_alone(
        &mut tx,
        &a,
        &m2,
        "thread_reply",
        None,
        true,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap()
    .expect("agent row");
    tx.commit().await.unwrap();
    // 다른 에이전트의 부름.
    let ib = called(&admin, &b, &m1, "mention").await;

    let rows = list_inbox(&admin, &a, InboxQuery::WakeOnly { unleased: false }, false)
        .await
        .unwrap();
    assert_eq!(ids(&rows), vec![i1, lone]);
    assert!(!ids(&rows).contains(&i3));
    let body: serde_json::Value = serde_json::from_str(&rows[1].body).unwrap();
    assert_eq!(body["id"], serde_json::json!(lone));
    assert_eq!(body["reason"], "thread_reply");
    assert_eq!(body["viaEdit"], true);
    assert!(body["readAt"].is_null());
    let first: serde_json::Value = serde_json::from_str(&rows[0].body).unwrap();
    // 거짓 viaEdit 은 키째 빠진다(inbox 길과 같은 모양).
    assert!(first.get("viaEdit").is_none());

    // 에이전트 inbox 줄은 남지 않는다 — 깨움 행으로 옮기고 지웠다.
    let left: i64 = sqlx::query_scalar("select count(*) from inbox where account_id = $1::uuid")
        .bind(&a)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // 임대 — 쥔 깨움은 임대 폴에서 빠지고, 놓으면 돌아온다.
    wake_only::lease(&w, &a, "runner-1", &[i1], 120_000)
        .await
        .unwrap();
    assert_eq!(wake_state(&admin, i1).await.1.as_deref(), Some("runner-1"));
    let leased = list_inbox(&admin, &a, InboxQuery::WakeOnly { unleased: true }, false)
        .await
        .unwrap();
    assert_eq!(ids(&leased), vec![lone]);
    // 남의 계정 번호로는 임대·읽음이 걸리지 않는다.
    wake_only::lease(&w, &b, "runner-1", &[i1, lone], 120_000)
        .await
        .unwrap();
    assert_eq!(wake_state(&admin, lone).await, ("pending".to_owned(), None));
    assert_eq!(wake_only::mark_read(&w, &b, &[i1, lone]).await.unwrap(), 0);
    assert_eq!(wake_state(&admin, i1).await.0, "pending");
    wake_only::lease(&w, &a, "runner-1", &[], 120_000)
        .await
        .unwrap();
    assert_eq!(wake_state(&admin, i1).await.1, None);

    // 읽음 — 깨움을 닫는다. 수는 번호 수(같은 번호는 한 번).
    assert_eq!(wake_only::mark_read(&w, &a, &[i1, lone]).await.unwrap(), 2);
    assert_eq!(wake_state(&admin, i1).await.0, "done");
    assert_eq!(wake_state(&admin, lone).await.0, "done");
    // 두 번째는 0 — 수렴한다.
    assert_eq!(wake_only::mark_read(&w, &a, &[i1, lone]).await.unwrap(), 0);
    assert!(
        list_inbox(&admin, &a, InboxQuery::WakeOnly { unleased: false }, false)
            .await
            .unwrap()
            .is_empty()
    );
    // B 의 것은 그대로다.
    assert_eq!(wake_state(&admin, ib).await.0, "pending");
}

/// E3-3 판정 문장 — 깨움 행 모양에서 돌고(문장 준비), 모양은 사람 줄은 inbox 에서·에이전트 줄은 깨움 행에서만 읽는다.
#[tokio::test]
async fn judge_statements_read_the_wake_shape() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    use harkroom_server::core::{ask, delegation_recall, turn_end_judge, work_claim};
    let statements = [
        alone(
            harkroom_server::health::OLDEST_UNREAD,
            "from inbox i ",
            " i ",
            1,
        ),
        alone(
            harkroom_server::loops::stale::CANDIDATES_SQL,
            "from inbox i ",
            " i ",
            1,
        ),
        alone(
            turn_end_judge::CLOSE_CHECK_SQL,
            "join inbox i on",
            " i on",
            1,
        ),
        alone(
            delegation_recall::NOTICE_EXISTS_SQL,
            "from inbox where ",
            " ni where ",
            1,
        ),
        alone(work_claim::PULL_CANDIDATE_SQL, "from inbox ib ", " ib ", 1),
        alone(work_claim::PULL_CLAIM_SQL, "from inbox ib ", " ib ", 1),
        alone(
            ask::WOKEN_SQL,
            harkroom_server::core::wake_source::BARE_FROM,
            " ei where ",
            1,
        ),
        NOTIFIED_ORDER_SQL.to_owned(),
        wake_only::READ_SQL.to_owned(),
        wake_only::LEASE_SQL.to_owned(),
        wake_only::UNLEASE_SQL.to_owned(),
        wake_only::STALE_MARK_SQL.to_owned(),
    ];
    let mut conn = admin.acquire().await.unwrap();
    for (i, sql) in statements.iter().enumerate() {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("prepare wo_{i} as {sql}")))
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{sql}"));
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("deallocate wo_{i}")))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    drop(conn);

    let a = account(&admin, "ws-a", "agent").await;
    let h = account(&admin, "ws-h", "human").await;
    let ch = channel(&admin, "ws-open", "public").await;
    let m1 = message(&admin, &ch, &h).await;
    let m2 = message(&admin, &ch, &h).await;
    let m3 = message(&admin, &ch, &h).await;
    // 갈음 깨움은 따로 글 m4 에 둔다 — m2 에 두면 그 `write_now` 가 같은 글의 깨움 없는 줄(bare)까지 깨움으로 옮긴다.
    let m4 = message(&admin, &ch, &h).await;
    // 사람 줄(깨움 행 없음) · 에이전트 줄 + 깨움 · 에이전트 inbox 줄만(깨움 없음) · 닫힌 깨움 · 갈음으로 닫힌 깨움.
    let ih = called(&admin, &h, &m1, "mention").await;
    let ia = called(&admin, &a, &m1, "mention").await;
    let bare: i64 = sqlx::query_scalar(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention') returning id",
    )
    .bind(&a)
    .bind(&m2)
    .fetch_one(&admin)
    .await
    .unwrap();
    let done = called(&admin, &a, &m3, "thread_reply").await;
    sqlx::query("update wake set state = 'done', closed_at = now() where wire_id = $1")
        .bind(done)
        .execute(&admin)
        .await
        .unwrap();
    let canceled = called(&admin, &a, &m4, "dm").await;
    sqlx::query("update wake set state = 'canceled', closed_at = now() where wire_id = $1")
        .bind(canceled)
        .execute(&admin)
        .await
        .unwrap();

    let shape: Vec<(i64, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select s.id, s.read_at is null from {INBOX_SHAPE} s \
          where s.account_id = any($1::uuid[]) order by s.id"
    )))
    .bind(vec![a.clone(), h.clone()])
    .fetch_all(&admin)
    .await
    .unwrap();
    // 에이전트의 깨움 없는 inbox 줄·갈음으로 닫힌 깨움은 없다. 닫힌 깨움은 읽힌 줄로 보인다.
    assert_eq!(shape, vec![(ih, true), (ia, true), (done, false)]);
    assert!(!shape.iter().any(|(id, _)| *id == bare || *id == canceled));

    // 「이 계정이 이 글로 불렸나」 — 사람은 inbox, 에이전트는 깨움 행.
    let woken = alone(
        ask::WOKEN_SQL,
        harkroom_server::core::wake_source::BARE_FROM,
        " ei where ",
        1,
    );
    for (who, msg, want) in [(&h, &m1, true), (&a, &m1, true), (&a, &m2, false)] {
        let got: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(woken.clone()))
            .bind(who)
            .bind(msg)
            .fetch_one(&admin)
            .await
            .unwrap();
        assert_eq!(got, want, "{who} {msg}");
    }

    // 부른 순서 — inbox 줄과 깨움 행을 합쳐 번호 순, 같은 번호는 한 번.
    let order: Vec<String> = sqlx::query_scalar(NOTIFIED_ORDER_SQL)
        .bind(&m1)
        .fetch_all(&admin)
        .await
        .unwrap();
    assert_eq!(order, vec![h.clone(), a.clone()]);
}

/// 그 (에이전트, 글)의 임대 하나를 지금부터 `ago` 초 앞에 만든 것으로 넣는다.
async fn leased(admin: &PgPool, op: &str, who: &str, msg: &str, ago: f64) {
    sqlx::query(
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                       created_at, expires_at, ended_at) \
         select 'h', $1::uuid, $2::uuid, m.id, m.channel_id, m.id, now() - make_interval(secs => $4), now() + interval '5 minutes', now() \
           from message m where m.id = $3::uuid",
    )
    .bind(who)
    .bind(op)
    .bind(msg)
    .bind(ago)
    .execute(admin)
    .await
    .unwrap();
}

/// 깨움 행 하나를 지금부터 `ago` 초 앞에 선 것으로 넣는다(inbox 줄 없이).
async fn woken(admin: &PgPool, who: &str, msg: &str, reason: &str, ago: f64) -> i64 {
    let mut tx = admin.begin().await.unwrap();
    let wire = write_alone(
        &mut tx,
        who,
        msg,
        reason,
        None,
        false,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap()
    .expect("agent row");
    tx.commit().await.unwrap();
    sqlx::query(
        "update wake set created_at = now() - make_interval(secs => $2) where wire_id = $1",
    )
    .bind(wire)
    .bind(ago)
    .execute(admin)
    .await
    .unwrap();
    wire
}

/// 한 글에 깨움이 여럿 — 처리하고 닫으면 그 턴의 임대보다 먼저 선 깨움도 닫히고, 처리하는 중에 새로 선 깨움은 남는다.
#[tokio::test]
async fn reading_a_handled_wake_closes_the_wakes_its_lease_already_spent() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let a = account(&admin, "ws-a", "agent").await;
    let b = account(&admin, "ws-b", "agent").await;
    let h = account(&admin, "ws-h", "human").await;
    let ch = channel(&admin, "ws-open", "public").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'ws', 'ws-hash') returning id::text",
    )
    .bind(&h)
    .fetch_one(&admin)
    .await
    .unwrap();

    // ── 1. 깨움 둘이 임대보다 먼저 섰다 → 하나를 처리해 닫으면 남은 하나도 닫힌다.
    let m1 = message(&admin, &ch, &h).await;
    let first = woken(&admin, &a, &m1, "delegation_update", 60.0).await;
    let second = woken(&admin, &a, &m1, "delegation_done", 40.0).await;
    // 같은 글로 부른 다른 에이전트의 깨움과, 같은 에이전트의 다른 글 깨움.
    let other_agent = woken(&admin, &b, &m1, "mention", 60.0).await;
    let m_other = message(&admin, &ch, &h).await;
    let other_message = woken(&admin, &a, &m_other, "mention", 60.0).await;
    leased(&admin, &op, &a, &m1, 30.0).await;
    // 처리하는 중에 새로 선 깨움.
    let during = woken(&admin, &a, &m1, "delegation_done", 10.0).await;
    // 접기(처리하지 않은 읽음)는 준 번호만 닫는다.
    let folded = woken(&admin, &a, &m1, "delegation_update", 50.0).await;
    assert_eq!(
        wake_only::mark_read_only(&w, &a, &[folded]).await.unwrap(),
        1
    );
    assert_eq!(wake_state(&admin, second).await.0, "pending");

    // 읽음 수는 준 번호만 센다.
    assert_eq!(wake_only::mark_read(&w, &a, &[first]).await.unwrap(), 1);
    assert_eq!(wake_state(&admin, first).await.0, "done");
    assert_eq!(
        wake_state(&admin, second).await.0,
        "done",
        "임대보다 먼저 선 같은 부름의 깨움은 같이 닫힌다"
    );
    assert_eq!(
        wake_state(&admin, during).await.0,
        "pending",
        "처리하는 중에 새로 선 깨움은 남는다"
    );
    assert_eq!(wake_state(&admin, other_agent).await.0, "pending");
    assert_eq!(wake_state(&admin, other_message).await.0, "pending");

    // ── 2. 임대가 없던 부름 — 견줄 것이 없으니 준 번호만 닫는다.
    let m2 = message(&admin, &ch, &h).await;
    let x = woken(&admin, &a, &m2, "mention", 60.0).await;
    let y = woken(&admin, &a, &m2, "delegation_done", 40.0).await;
    assert_eq!(wake_only::mark_read(&w, &a, &[x]).await.unwrap(), 1);
    assert_eq!(wake_state(&admin, y).await.0, "pending");

    // ── 3. 남의 계정 번호로는 아무것도 닫히지 않는다.
    let m3 = message(&admin, &ch, &h).await;
    let p = woken(&admin, &a, &m3, "mention", 60.0).await;
    let q = woken(&admin, &a, &m3, "delegation_done", 40.0).await;
    leased(&admin, &op, &a, &m3, 30.0).await;
    assert_eq!(wake_only::mark_read(&w, &b, &[p]).await.unwrap(), 0);
    assert_eq!(wake_state(&admin, p).await.0, "pending");
    assert_eq!(wake_state(&admin, q).await.0, "pending");
}
