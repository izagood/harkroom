//! 스킬 승인([`run_skill_op`])이 사람이 본 본문과 지금 본문이 같을 때만 되는지 실제 Postgres 에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 의 `scripts/db-tests.sh` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::writes_settings::{SKILL_CHANGED, SkillOp, run_skill_op};
use sqlx::PgPool;
use std::time::Duration;

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

/// 이 시험만의 이름(slug·handle 겸용)과 계정 하나.
async fn seed(db: &PgPool, name: &str) -> (String, String) {
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let slug = format!("{name}-{}-{}", std::process::id(), ns % 1_000_000_000);
    let id = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
    )
    .bind(&slug)
    .fetch_one(db)
    .await
    .unwrap();
    (slug, id)
}

/// 제안 — 서버가 쓰는 upsert 정본(골든) 그대로.
async fn propose<'e>(ex: impl sqlx::PgExecutor<'e>, slug: &str, body: &str, by: &str) {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    sqlx::query(sqlx::AssertSqlSafe(
        golden["skill_propose_upsert"].as_str().unwrap().to_owned(),
    ))
    .bind(slug)
    .bind(body)
    .bind(by)
    .bind(None::<String>)
    .execute(ex)
    .await
    .unwrap();
}

async fn approved(db: &PgPool, slug: &str) -> bool {
    sqlx::query_scalar("select approved_at is not null from workspace_skill where slug = $1")
        .bind(slug)
        .fetch_one(db)
        .await
        .unwrap()
}

/// 승인을 시도하고 거절 코드를 돌려준다(`None` = 승인됨).
async fn approve(db: &PgPool, slug: &str, by: &str, seen_body: &str) -> Option<&'static str> {
    run_skill_op(db, slug, by, SkillOp::Approve { seen_body })
        .await
        .unwrap()
        .err()
        .map(|e| e.1)
}

#[tokio::test]
async fn unchanged_skill_is_approved() {
    let Some(db) = pool().await else { return };
    let (slug, me) = seed(&db, "same").await;
    let body = "---\nname: x\n---\r\n본문  \n";
    propose(&db, &slug, body, &me).await;
    assert_eq!(approve(&db, &slug, &me, body).await, None);
    assert!(approved(&db, &slug).await);
    assert_eq!(
        approve(&db, &slug, &me, body).await,
        Some("already_approved")
    );
    assert_eq!(
        approve(&db, "no-such-skill", &me, body).await,
        Some("not_found")
    );
}

#[tokio::test]
async fn skill_proposed_again_after_reading_is_not_approved() {
    let Some(db) = pool().await else { return };
    let (slug, me) = seed(&db, "again").await;
    propose(&db, &slug, "첫 내용", &me).await;
    propose(&db, &slug, "바뀐 내용", &me).await;
    assert_eq!(
        approve(&db, &slug, &me, "첫 내용").await,
        Some(SKILL_CHANGED)
    );
    assert!(!approved(&db, &slug).await);
    // 새 내용을 읽고 다시 누르면 된다.
    assert_eq!(approve(&db, &slug, &me, "바뀐 내용").await, None);
}

/// 새 제안이 아직 커밋되지 않은 때 누른 승인 — 행 잠금에서 기다렸다가 새 본문으로 다시 견줘야 한다.
#[tokio::test]
async fn proposal_racing_with_approval_is_not_approved() {
    let Some(db) = pool().await else { return };
    let (slug, me) = seed(&db, "race").await;
    propose(&db, &slug, "첫 내용", &me).await;
    let mut tx = db.begin().await.unwrap();
    propose(&mut *tx, &slug, "바뀐 내용", &me).await;
    let task = {
        let (db, slug, me) = (db.clone(), slug.clone(), me.clone());
        tokio::spawn(async move { approve(&db, &slug, &me, "첫 내용").await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!task.is_finished(), "승인이 행 잠금을 기다리지 않았다");
    tx.commit().await.unwrap();
    assert_eq!(task.await.unwrap(), Some(SKILL_CHANGED));
    assert!(!approved(&db, &slug).await);
}
