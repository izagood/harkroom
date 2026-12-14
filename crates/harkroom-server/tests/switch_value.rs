//! 스위치 표(`switch_value`)의 사본을 실제 Postgres 로 본다(SW2) — 표의 줄이 env·기본값을 이기고, 등록부에 없는 키와 받는 값이
//! 아닌 글자는 버려지고, 줄을 지우면 되돌아가고, 표가 바뀌면 알림이 나가는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 사본은 프로세스에 하나라 한 시험 안에서 차례로 본다. 이 시험이 쓰는 스위치는 env 로 주지 않는다(기본값에서 시작한다).
use harkroom_server::core::switches::{
    CRED_NO_BUSY, PROGRESS_SCOPE, SWITCH_CHANNEL, SWITCH_READ_PRIVILEGES, WAIT_BASIS,
    WORKDIR_PROGRESS, read, reload,
};
use harkroom_server::core::{cred_tier, workdir_note};
use sqlx::PgPool;

async fn put(pool: &PgPool, key: &str, value: &str) {
    sqlx::query(
        "insert into switch_value (key, value) values ($1, $2) \
         on conflict (key, scope) do update set value = excluded.value, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn the_table_copy_wins_and_falls_back() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, SWITCH_READ_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    sqlx::query("delete from switch_value")
        .execute(&pool)
        .await
        .unwrap();

    // 빈 표 — env 만 읽던 때와 같다(이 시험에서는 기본값).
    assert_eq!(reload(&pool).await.unwrap(), 0);
    assert_eq!(read(&WAIT_BASIS), "off");
    assert_eq!(read(&PROGRESS_SCOPE), "thread");
    assert_eq!(read(&WORKDIR_PROGRESS), "off");
    assert!(!workdir_note::marks() && !workdir_note::on());
    assert!(!cred_tier::no_busy());

    // 알림 — 줄이 들어가면 키가 실려 나간다.
    let mut listener = sqlx::postgres::PgListener::connect(&url).await.unwrap();
    listener.listen(SWITCH_CHANNEL).await.unwrap();
    put(&pool, WAIT_BASIS.key, "on").await;
    let n = tokio::time::timeout(std::time::Duration::from_secs(10), listener.recv())
        .await
        .expect("notify within 10s")
        .unwrap();
    assert_eq!(n.payload(), WAIT_BASIS.key);

    // 표의 줄이 이긴다. 다시 읽기 전에는 사본이 그대로다.
    assert_eq!(read(&WAIT_BASIS), "off");
    put(&pool, PROGRESS_SCOPE.key, " Work ").await;
    put(&pool, WORKDIR_PROGRESS.key, "mark").await;
    put(&pool, CRED_NO_BUSY.key, "on").await;
    // 등록부에 없는 키 · 받는 값이 아닌 글자는 버린다.
    put(&pool, "HARKROOM_OBJECTIVE_LOOP", "on").await;
    assert_eq!(reload(&pool).await.unwrap(), 4);
    assert_eq!(read(&WAIT_BASIS), "on");
    assert_eq!(read(&PROGRESS_SCOPE), "work");
    assert_eq!(read(&WORKDIR_PROGRESS), "mark");
    // N2 — `mark` 는 지문만 뜨고 진전에는 치지 않는다.
    assert!(workdir_note::marks() && !workdir_note::on());
    assert!(cred_tier::no_busy());

    put(&pool, WAIT_BASIS.key, "shadow").await;
    put(&pool, WORKDIR_PROGRESS.key, "on").await;
    assert_eq!(reload(&pool).await.unwrap(), 3);
    assert_eq!(read(&WAIT_BASIS), "off");
    assert!(workdir_note::marks() && workdir_note::on());

    // 표가 받지 않는 꼴 — 키 모양·전체 밖 범위.
    assert!(
        sqlx::query("insert into switch_value (key, value) values ('wait_basis', 'on')")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query(
            "insert into switch_value (key, scope, value) values ('HARKROOM_WAIT_BASIS', 'trial', 'on')"
        )
        .execute(&pool)
        .await
        .is_err()
    );

    // 되돌리기 = 줄 지우기.
    sqlx::query("delete from switch_value")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(reload(&pool).await.unwrap(), 0);
    assert_eq!(read(&PROGRESS_SCOPE), "thread");
    assert_eq!(read(&WORKDIR_PROGRESS), "off");
    assert!(!cred_tier::no_busy());
}
