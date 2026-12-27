//! AG2 — 한 번도 설정하지 않은 에이전트를 「기기 로그인」 1번 줄 + 「설정함」 표지로 옮기는 것(migration 235)과
//! 새 에이전트에 같은 꼴을 심는 문장(`exec_credential::CREATE_SEED_SQL`)을 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! 마이그레이션 문장은 DB 의 모든 미설정 에이전트를 옮기므로 이 파일은 시험 하나만 둔다(시험 파일마다 DB 가 따로다).
use harkroom_server::core::agent_exec_credential::{self as xc, Chosen, Denial, Source};
use harkroom_server::core::exec_credential as k;
use sqlx::PgPool;

const MIGRATION: &str = include_str!("../migrations/235_unset_agent_local_line.sql");
const OP: &str = "00000000-0000-4000-8000-0000000000aa";

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn config(pool: &PgPool, agent: &str, owner: &str) {
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(agent)
    .bind(owner)
    .execute(pool)
    .await
    .unwrap();
}

/// (자격 줄 id, 기본, 자리, 넣은 사람) — 목록 순서.
async fn lines(pool: &PgPool, agent: &str) -> Vec<(String, bool, i32, Option<String>)> {
    sqlx::query_as(
        "select credential_id::text, is_default, position, added_by::text from agent_exec_credential \
          where agent_id = $1::uuid order by position, credential_id",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn mark(pool: &PgPool, agent: &str) -> Option<Option<String>> {
    sqlx::query_scalar(
        "select set_by::text from agent_exec_credential_set where agent_id = $1::uuid",
    )
    .bind(agent)
    .fetch_optional(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn unset_agents_move_to_local_first_line_and_behave_the_same() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let local: String =
        sqlx::query_scalar("select id::text from exec_credential where kind = 'local'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let owner = account(&pool, "ul-owner", "human").await;
    // ① 미설정(설정 줄 있음) ② 미설정(agent_config 없음) ③ 설정했는데 비었음 ④ 사람.
    let unset = account(&pool, "ul-unset", "agent").await;
    config(&pool, &unset, &owner).await;
    let bare = account(&pool, "ul-bare", "agent").await;
    let emptied = account(&pool, "ul-emptied", "agent").await;
    config(&pool, &emptied, &owner).await;
    sqlx::query(
        "insert into agent_exec_credential_set (agent_id, set_by) values ($1::uuid, $2::uuid)",
    )
    .bind(&emptied)
    .bind(&owner)
    .execute(&pool)
    .await
    .unwrap();

    // 옮기기 전: 미설정 갈래로 로컬이 풀린다.
    let before = xc::resolve(&pool, &unset, None, OP).await.unwrap();
    assert_eq!(before.source, Some(Source::Unset));
    assert!(!before.configured);
    let before = xc::judge(&before, OP, None).unwrap();
    assert!(matches!(&before, Chosen::Local { id: Some(id) } if *id == local));

    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();

    // 옮긴 뒤: 로컬 줄 하나(맨 앞·기본·넣은 사람 = 소유자) + 표지. 고르기 답은 같다 — 이번에는 기본 줄로 풀린다.
    assert_eq!(
        lines(&pool, &unset).await,
        vec![(local.clone(), true, 0, Some(owner.clone()))]
    );
    assert_eq!(mark(&pool, &unset).await, Some(Some(owner.clone())));
    let after = xc::resolve(&pool, &unset, None, OP).await.unwrap();
    assert_eq!(after.source, Some(Source::Default));
    assert!(after.configured && after.allowed && after.harness_ok);
    assert_eq!(xc::judge(&after, OP, None).unwrap(), before);

    // agent_config 가 없는 에이전트도 옮긴다 — 넣은 사람은 비운다.
    assert_eq!(
        lines(&pool, &bare).await,
        vec![(local.clone(), true, 0, None)]
    );
    assert_eq!(mark(&pool, &bare).await, Some(None));

    // 설정했는데 빈 에이전트는 그대로 막힌다(로컬로 되살리지 않는다). 사람 계정에는 줄이 서지 않는다.
    assert!(lines(&pool, &emptied).await.is_empty());
    let row = xc::resolve(&pool, &emptied, None, OP).await.unwrap();
    assert_eq!(xc::judge(&row, OP, None), Err(Denial::Blocked));
    assert!(lines(&pool, &owner).await.is_empty());
    assert_eq!(mark(&pool, &owner).await, None);

    // 사람이 로컬 줄을 뺀 뒤 다시 돌려도 되살아나지 않는다(표지가 있어 대상이 아니다).
    sqlx::query("delete from agent_exec_credential where agent_id = $1::uuid")
        .bind(&bare)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    assert!(lines(&pool, &bare).await.is_empty());
    assert_eq!(lines(&pool, &unset).await.len(), 1);

    // 새 에이전트에 심는 문장 — 같은 꼴이고, 두 번 불러도 한 줄이다. tx 를 버리면 남지 않는다.
    let fresh = account(&pool, "ul-fresh", "agent").await;
    config(&pool, &fresh, &owner).await;
    let mut tx = pool.begin().await.unwrap();
    k::seed_created_in(&mut tx, &fresh, &owner).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(lines(&pool, &fresh).await.is_empty());
    assert_eq!(mark(&pool, &fresh).await, None);
    let mut tx = pool.begin().await.unwrap();
    k::seed_created_in(&mut tx, &fresh, &owner).await.unwrap();
    k::seed_created_in(&mut tx, &fresh, &owner).await.unwrap();
    // 스위치가 꺼져 있으면 `seed_created` 는 아무것도 안 한다(이 프로세스는 켠 적이 없다).
    k::seed_created(&mut tx, &bare, &owner).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        lines(&pool, &fresh).await,
        vec![(local.clone(), true, 0, Some(owner.clone()))]
    );
    assert_eq!(mark(&pool, &fresh).await, Some(Some(owner.clone())));
    assert!(lines(&pool, &bare).await.is_empty());
    let row = xc::resolve(&pool, &fresh, None, OP).await.unwrap();
    assert_eq!(xc::judge(&row, OP, None).unwrap(), before);
}
