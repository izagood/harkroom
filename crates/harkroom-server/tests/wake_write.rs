//! 깨움 행 같이 쓰기(`core::wake_write`)를 실제 Postgres 로 본다 — 같은 트랜잭션에서 쓰이고 옮긴 에이전트 inbox 줄은 지우는지,
//! 다시 불러도 한 줄인지, 작업을 채우는지, 읽음이 닫는지, 실패가 부른 쪽으로 올라오는지(E3-5).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기는 그 역할(`WAKE_WRITE_PRIVILEGES` + inbox 읽음 칸)로 돈다.
use harkroom_server::core::wake_only::mark_read;
use harkroom_server::core::wake_origin::{Stamp, WakeOrigin};
use harkroom_server::core::wake_write::{
    WAKE_ALONE_SEQUENCES, WAKE_WRITE_PRIVILEGES, write_alone, write_now,
};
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

async fn message(admin: &PgPool, ch: &str, author: &str, root: Option<&str>) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, thread_root_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text",
    )
    .bind(ch)
    .bind(author)
    .bind(root)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn inbox(admin: &PgPool, who: &str, msg: &str, reason: &str) -> i64 {
    sqlx::query_scalar(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, $3) returning id",
    )
    .bind(who)
    .bind(msg)
    .bind(reason)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// (사유, 상태, 스레드 뿌리, 작업, 닫혔나) — 번호(`wire_id` = 옮긴 inbox 줄 id)로 찾는다.
type Row = (String, String, Option<String>, Option<String>, bool);
async fn wakes(admin: &PgPool, wire_id: i64) -> Vec<Row> {
    sqlx::query_as(
        "select w.reason, w.state, w.thread_root_id::text, w.work_id::text, w.closed_at is not null \
           from wake w where w.wire_id = $1",
    )
    .bind(wire_id)
    .fetch_all(admin)
    .await
    .unwrap()
}

/// 칸 넷 — (wire_id, 팀, 수정으로 생김, stale 알림 시각이 찍혔나). 번호로 찾는다.
async fn cols(admin: &PgPool, wire_id: i64) -> (Option<i64>, Option<String>, bool, bool) {
    sqlx::query_as(
        "select w.wire_id, w.team_id::text, w.via_edit, w.stale_notified_at is not null \
           from wake w where w.wire_id = $1",
    )
    .bind(wire_id)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// inbox 줄 없이 깨움 행 하나 — 번호는 inbox PK 수열에서 나오고, inbox 줄 번호와 겹치지 않는다.
#[tokio::test]
async fn writes_alone_without_an_inbox_row() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing =
        harkroom_server::write::missing_in(&w, WAKE_WRITE_PRIVILEGES, WAKE_ALONE_SEQUENCES)
            .await
            .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    let agent = account(&admin, "wa-agent", "agent").await;
    let human = account(&admin, "wa-human", "human").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('wa-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let root = message(&admin, &ch, &human, None).await;
    let reply = message(&admin, &ch, &human, Some(&root)).await;
    let team: String = sqlx::query_scalar(
        "insert into agent_team(name, created_by) values ('wa-team', $1::uuid) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let work: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
    )
    .bind(&ch)
    .bind(&root)
    .bind(&agent)
    .fetch_one(&admin)
    .await
    .unwrap();

    let before = inbox(&admin, &human, &reply, "mention").await;

    // 1) 한 행 — inbox 줄은 생기지 않고, 번호는 앞 inbox 줄보다 크다(같은 수열. 옆 시험도 같은 수열을 써서 「바로 다음」은 못 본다).
    let mut tx = w.begin().await.unwrap();
    let wire = write_alone(
        &mut tx,
        &agent,
        &reply,
        "mention",
        Some(&team),
        true,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap()
    .expect("agent row");
    tx.commit().await.unwrap();
    assert!(wire > before, "{wire} {before}");
    type Alone = (
        Option<i64>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
        bool,
    );
    let row: Alone = sqlx::query_as(
        "select inbox_id, reason, state, channel_id::text, thread_root_id::text, work_id::text, team_id::text, \
                via_edit, stale_notified_at is null \
           from wake where wire_id = $1",
    )
    .bind(wire)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            None,
            "mention".to_owned(),
            "pending".to_owned(),
            Some(ch.clone()),
            Some(root.clone()),
            Some(work.clone()),
            Some(team.clone()),
            true,
            true
        )
    );
    let agent_inbox: i64 =
        sqlx::query_scalar("select count(*) from inbox where account_id = $1::uuid")
            .bind(&agent)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(agent_inbox, 0);

    // 2) 그 뒤 inbox 줄은 그 번호를 건너뛴다 — 같이 쓴 깨움의 `wire_id`(= inbox id)와 겹치지 않는다.
    let after = inbox(&admin, &agent, &reply, "mention").await;
    assert!(after > wire);
    let mut tx = w.begin().await.unwrap();
    write_now(
        &mut tx,
        &reply,
        std::slice::from_ref(&agent),
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(cols(&admin, after).await.0, Some(after));
    // 단독 행과 같이 쓴 행, 둘 다 열려 있다.
    let (n, open): (i64, i64) = sqlx::query_as(
        "select count(*), count(*) filter (where state = 'pending') from wake where account_id = $1::uuid",
    )
    .bind(&agent)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((n, open), (2, 2));

    // 3) 에이전트가 아니거나 글이 없으면 쓰지 않는다.
    let mut tx = w.begin().await.unwrap();
    let none = write_alone(
        &mut tx,
        &human,
        &reply,
        "mention",
        None,
        false,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    assert_eq!(none, None);
    let gone = write_alone(
        &mut tx,
        &agent,
        "00000000-0000-0000-0000-000000000000",
        "mention",
        None,
        false,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    assert_eq!(gone, None);
    tx.commit().await.unwrap();
    let clash: i64 = sqlx::query_scalar(
        "select count(*) from wake w join inbox i on i.id = w.wire_id where w.inbox_id is null",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(clash, 0);

    // 4) 되돌린 트랜잭션에서는 행이 남지 않는다(번호만 건너뛴다 — 수열은 되돌지 않는다).
    let mut tx = w.begin().await.unwrap();
    let lost = write_alone(
        &mut tx,
        &agent,
        &root,
        "wake",
        None,
        false,
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap()
    .unwrap();
    tx.rollback().await.unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from wake where wire_id = $1")
        .bind(lost)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn writes_along_inbox_rows_in_the_same_transaction() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, WAKE_WRITE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    let agent = account(&admin, "ww-agent", "agent").await;
    let other = account(&admin, "ww-other", "agent").await;
    let human = account(&admin, "ww-human", "human").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('ww-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let root = message(&admin, &ch, &human, None).await;
    let reply = message(&admin, &ch, &human, Some(&root)).await;
    // 그 스레드에서 에이전트가 맡은 열린 작업 — 깨움의 `work_id` 로 들어가야 한다.
    let work: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
    )
    .bind(&ch)
    .bind(&root)
    .bind(&agent)
    .fetch_one(&admin)
    .await
    .unwrap();

    let mine = inbox(&admin, &agent, &reply, "mention").await;
    let team: String = sqlx::query_scalar(
        "insert into agent_team(name, created_by) values ('ww-team', $1::uuid) returning id::text",
    )
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query(
        "update inbox set team_id = $2::uuid, via_edit = true, stale_notified_at = now() where id = $1",
    )
    .bind(mine)
    .bind(&team)
    .execute(&admin)
    .await
    .unwrap();
    let theirs = inbox(&admin, &other, &reply, "mention").await;
    let for_human = inbox(&admin, &human, &reply, "mention").await;

    // 1) 되돌린 트랜잭션에서는 깨움도 남지 않는다 — 같은 트랜잭션이다.
    let mut tx = w.begin().await.unwrap();
    write_now(
        &mut tx,
        &reply,
        std::slice::from_ref(&agent),
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert!(wakes(&admin, mine).await.is_empty());

    // 2) 커밋하면 그 계정 것만 한 줄 — 스레드 뿌리와 작업이 찬다. 다른 계정·사람 줄은 건드리지 않는다.
    let mut tx = w.begin().await.unwrap();
    write_now(
        &mut tx,
        &reply,
        &[agent.clone(), human.clone()],
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        wakes(&admin, mine).await,
        vec![(
            "mention".to_owned(),
            "pending".to_owned(),
            Some(root.clone()),
            Some(work.clone()),
            false
        )]
    );
    assert!(wakes(&admin, theirs).await.is_empty());
    assert!(wakes(&admin, for_human).await.is_empty());
    // 칸 넷은 inbox 줄에서 온다 — `wire_id` 는 그 줄의 id 그대로. 옮긴 에이전트 줄은 지웠고 남·사람 줄은 남는다.
    assert_eq!(
        cols(&admin, mine).await,
        (Some(mine), Some(team.clone()), true, true)
    );
    let kept: Vec<i64> =
        sqlx::query_scalar("select id from inbox where id = any($1::bigint[]) order by id")
            .bind(vec![mine, theirs, for_human])
            .fetch_all(&admin)
            .await
            .unwrap();
    assert_eq!(kept, vec![theirs, for_human]);

    // 3) 다시 불러도 한 줄이다(옮긴 inbox 줄이 없으니 더 쓸 것이 없다). 부르지 않은 계정(theirs)은 깨움이 생기지 않는다 —
    //    빠진 줄을 채우던 거울은 없다.
    let mut tx = w.begin().await.unwrap();
    write_now(
        &mut tx,
        &reply,
        std::slice::from_ref(&agent),
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(wakes(&admin, mine).await.len(), 1);
    assert_eq!(wakes(&admin, mine).await[0].3, Some(work.clone()));
    assert!(wakes(&admin, theirs).await.is_empty());
    assert!(wakes(&admin, for_human).await.is_empty());

    // 4) 읽음(깨움 행) — 남의 번호를 섞어도 자기 것만 닫힌다. 두 번째는 0.
    let n = mark_read(&w, &agent, &[mine, theirs]).await.unwrap();
    assert_eq!(n, 1);
    let a = wakes(&admin, mine).await;
    assert_eq!((a[0].1.as_str(), a[0].4), ("done", true));
    let theirs_unread: bool = sqlx::query_scalar("select read_at is null from inbox where id = $1")
        .bind(theirs)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert!(theirs_unread);
    assert_eq!(mark_read(&w, &agent, &[mine]).await.unwrap(), 0);

    // 5) 실패는 부른 쪽으로 올라온다(E3-5) — 글 id 가 틀린 꼴이면 오류를 돌려주고, 자기 savepoint 만 되돌려 트랜잭션은 쓸 수 있다.
    let mut tx = w.begin().await.unwrap();
    assert!(
        write_now(
            &mut tx,
            "not-a-uuid",
            std::slice::from_ref(&agent),
            &Stamp::unknown(WakeOrigin::HumanReply)
        )
        .await
        .is_err()
    );
    let alive: i32 = sqlx::query_scalar("select 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(alive, 1);
    tx.commit().await.unwrap();

    // 6) 트랜잭션 밖에서 불리면 자기 트랜잭션으로 한 묶음을 쓴다(E3-5 — 빠뜨리면 채울 거울이 없다).
    let late = inbox(&admin, &agent, &root, "wake").await;
    let mut c = w.acquire().await.unwrap();
    write_now(
        &mut c,
        &root,
        std::slice::from_ref(&agent),
        &Stamp::unknown(WakeOrigin::HumanReply),
    )
    .await
    .unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from wake where wire_id = $1")
        .bind(late)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(n, 1);
}
