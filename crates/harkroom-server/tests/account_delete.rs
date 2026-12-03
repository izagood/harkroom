//! 사람 계정 지우기(`core::account_delete::delete_human_account`)가 남기지 말아야 할 줄을 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - 내 API 연결의 `api.call` 부여는 연결과 같이 지워진다(`DELETE /connectors/{id}` 와 같은 정리). 남의 연결 부여는 남는다.
//! - 계정은 soft delete 라 FK cascade 가 돌지 않는다 — 내가 건 차단은 지우고, 남이 나를 차단한 행은 남긴다.
use harkroom_server::core::account_delete::{Outcome, delete_human_account};
use sqlx::PgPool;

fn tag() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{n:x}{:x}", std::process::id())
        .chars()
        .rev()
        .take(8)
        .collect()
}

async fn human(admin: &PgPool, name: &str) -> String {
    sqlx::query_scalar(
        "insert into account (kind, handle, display_name, login_id) values ('human', $1, $1, $1) returning id::text",
    )
    .bind(format!("ad-{name}-{}", tag()))
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn agent(admin: &PgPool, name: &str, owner: &str) -> String {
    let id: String = sqlx::query_scalar(
        "insert into account (kind, handle, display_name) values ('agent', $1, $1) returning id::text",
    )
    .bind(format!("ad-{name}-{}", tag()))
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&id)
    .bind(owner)
    .execute(admin)
    .await
    .unwrap();
    id
}

async fn connector(admin: &PgPool, owner: &str, name: &str) -> String {
    sqlx::query_scalar(
        "insert into api_connector (name, owner_account_id, base_url, auth_kind, methods) \
         values ($1, $2::uuid, 'https://example.invalid', 'none', array['GET']) returning id::text",
    )
    .bind(format!("ad-{name}-{}", tag()))
    .bind(owner)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn grant(admin: &PgPool, to: &str, connector: &str, by: &str) {
    sqlx::query(
        "insert into account_grant (account_id, capability, scope, granted_by) values ($1::uuid, 'api.call', $2, $3::uuid)",
    )
    .bind(to)
    .bind(format!("connector:{connector}"))
    .bind(by)
    .execute(admin)
    .await
    .unwrap();
}

async fn count(admin: &PgPool, sql: &'static str, a: &str, b: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(a)
        .bind(b)
        .fetch_one(admin)
        .await
        .unwrap()
}

#[tokio::test]
async fn removes_my_connector_grants_and_the_blocks_i_made() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();

    let me = human(&admin, "me").await;
    let other = human(&admin, "other").await;
    // 남의 에이전트가 내 연결과 남의 연결 둘 다에서 부여를 받았다.
    let bot = agent(&admin, "bot", &other).await;
    let mine = connector(&admin, &me, "mine").await;
    let theirs = connector(&admin, &other, "theirs").await;
    grant(&admin, &bot, &mine, &me).await;
    grant(&admin, &bot, &theirs, &other).await;
    // 내가 건 차단 하나, 남이 나를 건 차단 하나.
    for (blocker, blocked) in [(&me, &other), (&other, &me)] {
        sqlx::query(
            "insert into account_block (blocker_id, blocked_id) values ($1::uuid, $2::uuid)",
        )
        .bind(blocker)
        .bind(blocked)
        .execute(&admin)
        .await
        .unwrap();
    }

    let out = delete_human_account(&admin, &me).await.unwrap();
    let Outcome::Deleted {
        grant_changed_accounts,
        ..
    } = out
    else {
        panic!("not deleted: {out:?}");
    };
    assert_eq!(grant_changed_accounts, vec![bot.clone()]);

    let grants = "select count(*) from account_grant where account_id = $1::uuid and capability = 'api.call' and scope = 'connector:' || $2";
    assert_eq!(
        count(&admin, grants, &bot, &mine).await,
        0,
        "내 연결 부여가 남았다"
    );
    assert_eq!(
        count(&admin, grants, &bot, &theirs).await,
        1,
        "남의 연결 부여까지 지웠다"
    );
    let blocks =
        "select count(*) from account_block where blocker_id = $1::uuid and blocked_id = $2::uuid";
    assert_eq!(
        count(&admin, blocks, &me, &other).await,
        0,
        "내가 건 차단이 남았다"
    );
    assert_eq!(
        count(&admin, blocks, &other, &me).await,
        1,
        "남이 건 차단까지 지웠다"
    );
    let gone: i64 =
        sqlx::query_scalar("select count(*) from api_connector where owner_account_id = $1::uuid")
            .bind(&me)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(gone, 0);
}
