//! 깨움 행 정본 쓰기 중단(`core::wake_only`, E3-4)을 실제 Postgres 로 본다 — 같이 쓰기가 에이전트 inbox 줄을 깨움 행으로 옮긴 뒤 지우는지
//! (사람 줄은 그대로), 바꿔 적기가 깨움을 둘로 만들지 않는지, 되채움이 같은 번호·같은 계정으로 inbox 를 되살리는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기는 그 역할(`WAKE_ONLY_ON_GRANTS`)로 돈다.
use harkroom_server::core::wake_only::{self, BACKFILL_PRIVILEGES, WAKE_ONLY_ON_PRIVILEGES};
use harkroom_server::core::wake_write::write_mode;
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

/// 쓰는 자리 흉내 — inbox 줄을 넣고(옛 문장 그대로) 같은 트랜잭션에서 같이 쓰기(쓰기 중단). 돌려주는 값은 넣은 줄의 id 들.
async fn write_site(w: &PgPool, msg: &str, rows: &[(&str, &str)]) -> Vec<i64> {
    let mut tx = w.begin().await.unwrap();
    let mut ids = vec![];
    for (who, reason) in rows {
        let id: i64 = sqlx::query_scalar(
            "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, $3) returning id",
        )
        .bind(who)
        .bind(msg)
        .bind(reason)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        ids.push(id);
    }
    let accounts: Vec<String> = rows.iter().map(|(a, _)| (*a).to_owned()).collect();
    write_mode(&mut tx, msg, &accounts, true).await;
    tx.commit().await.unwrap();
    ids
}

async fn inbox_rows(admin: &PgPool, who: &str, msg: &str) -> Vec<(i64, String, bool)> {
    sqlx::query_as(
        "select id, reason, read_at is not null from inbox where account_id = $1::uuid and message_id = $2::uuid order by id",
    )
    .bind(who)
    .bind(msg)
    .fetch_all(admin)
    .await
    .unwrap()
}

async fn wake_rows(
    admin: &PgPool,
    who: &str,
    msg: &str,
) -> Vec<(i64, Option<i64>, String, String)> {
    sqlx::query_as(
        "select wire_id, inbox_id, reason, state from wake where account_id = $1::uuid and message_id = $2::uuid order by wire_id",
    )
    .bind(who)
    .bind(msg)
    .fetch_all(admin)
    .await
    .unwrap()
}

#[tokio::test]
async fn on_writes_wake_rows_only_and_backfills_back() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let want: Vec<(&str, &str)> = WAKE_ONLY_ON_PRIVILEGES
        .iter()
        .chain(BACKFILL_PRIVILEGES)
        .copied()
        .collect();
    let missing = harkroom_server::write::missing_in(&w, &want, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    let a = account(&admin, "won-a", "agent").await;
    let b = account(&admin, "won-b", "agent").await;
    let h = account(&admin, "won-h", "human").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ('won', 'standard', 'public') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let m1 = message(&admin, &ch, &h).await;
    let m2 = message(&admin, &ch, &h).await;
    let m3 = message(&admin, &ch, &h).await;

    // 1) 멘션 — 에이전트 줄은 깨움 행만 남고(번호 = 넣었던 inbox id), 사람 줄은 inbox 그대로.
    let ids = write_site(
        &w,
        &m1,
        &[(&a, "mention"), (&h, "mention"), (&b, "mention")],
    )
    .await;
    assert!(inbox_rows(&admin, &a, &m1).await.is_empty());
    assert!(inbox_rows(&admin, &b, &m1).await.is_empty());
    assert_eq!(inbox_rows(&admin, &h, &m1).await.len(), 1);
    assert_eq!(
        wake_rows(&admin, &a, &m1).await,
        vec![(ids[0], None, "mention".to_owned(), "pending".to_owned())]
    );
    assert_eq!(wake_rows(&admin, &b, &m1).await[0].0, ids[2]);
    assert!(wake_rows(&admin, &h, &m1).await.is_empty());

    // 2) 바꿔 적기 — 본문 멘션 뒤 위임 줄(`delegate_inbox_convert` 가 0줄이라 새로 넣는다) → 깨움은 하나, 사유만 바뀐다.
    let first = write_site(&w, &m2, &[(&a, "mention")]).await;
    let converted = sqlx::query(
        "update inbox set reason = 'team_delegated' where account_id = $1::uuid and message_id = $2::uuid and reason = 'mention'",
    )
    .bind(&a)
    .bind(&m2)
    .execute(&w)
    .await
    .unwrap();
    assert_eq!(converted.rows_affected(), 0);
    write_site(&w, &m2, &[(&a, "team_delegated")]).await;
    assert!(inbox_rows(&admin, &a, &m2).await.is_empty());
    assert_eq!(
        wake_rows(&admin, &a, &m2).await,
        vec![(
            first[0],
            None,
            "team_delegated".to_owned(),
            "pending".to_owned()
        )]
    );
    // 바꿔 적지 않는 짝(thread_reply → mention)은 옛 길처럼 줄이 하나 더 생긴다.
    write_site(&w, &m3, &[(&a, "thread_reply")]).await;
    write_site(&w, &m3, &[(&a, "mention")]).await;
    assert_eq!(wake_rows(&admin, &a, &m3).await.len(), 2);

    // 3) 읽음 — 깨움 행에서 닫힌다(inbox 줄은 없다).
    assert_eq!(wake_only::mark_read(&w, &a, &[ids[0]]).await.unwrap(), 1);
    // 갈음으로 닫힌 깨움은 되채우지 않는다.
    sqlx::query("update wake set state = 'canceled', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid and reason = 'thread_reply'")
        .bind(&a)
        .bind(&m3)
        .execute(&admin)
        .await
        .unwrap();

    // 4) 되채움 — 같은 번호·같은 계정. 열린 깨움은 안 읽은 줄, 닫힌(done) 깨움은 읽은 줄. 두 번째는 0.
    let n = wake_only::backfill(&w).await.unwrap();
    assert_eq!(n, 4, "m1·a(done) m1·b m2·a m3·a(mention)");
    assert_eq!(
        inbox_rows(&admin, &a, &m1).await,
        vec![(ids[0], "mention".to_owned(), true)]
    );
    assert_eq!(
        inbox_rows(&admin, &a, &m2).await,
        vec![(first[0], "team_delegated".to_owned(), false)]
    );
    assert_eq!(inbox_rows(&admin, &a, &m3).await.len(), 1);
    assert_eq!(wake_rows(&admin, &a, &m2).await[0].1, Some(first[0]));
    assert_eq!(inbox_rows(&admin, &h, &m1).await.len(), 1);
    assert_eq!(wake_only::backfill(&w).await.unwrap(), 0);
    // 되채운 뒤 새 inbox 줄은 같은 수열에서 번호를 받아 겹치지 않는다.
    let next = write_site(&w, &m1, &[(&h, "thread_reply")]).await;
    assert!(next[0] > ids[2]);
}
