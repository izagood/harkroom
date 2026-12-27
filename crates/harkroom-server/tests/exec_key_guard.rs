//! K3 — 「키 넣기」 비밀의 지킴(`core/exec_key_guard.rs`)을 실제 스키마에서 본다: 그 줄을 목록에 넣는 사람은 비밀 주인뿐이고,
//! 지운 에이전트의 목록에는 남의 「키 넣기」 줄도 남지 않으며(그래야 주인이 빼면 키가 지워진다), 정의 변경 정지는 고친 사람이
//! 주인인 「키 넣기」 부여만 남긴다. 꺼져 있으면 옛 동작이다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_credential as xc;
use harkroom_server::core::exec_key_central as kc;
use harkroom_server::core::exec_key_enter as ke;
use harkroom_server::core::exec_key_guard as kg;
use harkroom_server::core::exec_key_remove as kr;
use harkroom_server::core::secret_device as sd;
use serde_json::json;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn count(pool: &PgPool, sql: &str, args: &[&str]) -> i64 {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

fn person(id: &str, role: &str) -> Account {
    Account {
        id: id.to_owned(),
        handle: "h".into(),
        display_name: "H".into(),
        kind: "human".into(),
        is_admin: matches!(role, "owner" | "admin"),
        role: role.into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

fn session() -> Auth {
    Auth {
        via: Some(Via::Session),
        ..Auth::default()
    }
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str, harness: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id, harness) values ($1::uuid, $2::uuid, $3)",
        &[&id, owner, harness],
    )
    .await;
    id
}

/// 한 번 넣는다 — 봉인 글은 시험용 표식이다(봉인 자체는 길이 키링으로 한다).
async fn enter(
    pool: &PgPool,
    who: &Account,
    agent_id: &str,
    body: serde_json::Value,
) -> Result<(ke::Entered, String), ke::EnterError> {
    let secret_id = one(pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret_id,
        sealed: "kg-sealed-marker",
        size_bytes: 6,
    };
    ke::enter(pool, who, &session(), agent_id, &body, s)
        .await
        .map(|e| (e, secret_id))
}

const LISTED: &str = "select count(*) from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid";
const LIVE_GRANTS: &str =
    "select count(*) from secret_grant where secret_id = $1::uuid and suspended_at is null";

#[tokio::test]
async fn entered_keys_are_listed_only_by_their_owner_and_survive_the_owners_own_edits() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL not set");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let owner = human(&pool, "kg-owner").await;
    let me = person(&owner, "member");
    let other = human(&pool, "kg-other").await;
    let them = person(&other, "member");
    let bot = agent(&pool, "kg-bot", &owner, "claude-code").await;
    let theirs = agent(&pool, "kg-theirs", &other, "claude-code").await;
    let body = json!({"provider": "anthropic", "value": "sk-test"});
    kr::enable();
    kr::enable_agent_drop();

    kc::enable();
    sd::enable(sd::Mode::On);

    // ── 1. 지킴이 꺼져 있어도 남의 「키 넣기」 줄은 못 넣는다(부여를 세울 수 없다). 전에 들어간 줄이 있는 상태에서 본다.
    assert!(!kg::enabled());
    let (a, sa) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    assert!(
        xc::allow_add(&pool, &them, &s, &theirs, &a.credential_id)
            .await
            .is_err()
    );
    assert_eq!(count(&pool, LISTED, &[&theirs, &a.credential_id]).await, 0);
    run(
        &pool,
        "insert into agent_exec_credential(agent_id, credential_id, position) values ($1::uuid, $2::uuid, 0)",
        &[&theirs, &a.credential_id],
    )
    .await;
    assert_eq!(count(&pool, LISTED, &[&theirs, &a.credential_id]).await, 1);

    // ── 2. 그 에이전트를 지우면 남의 줄도 목록에서는 빠진다(비밀은 남는다) — 주인이 빼면 그때 키가 지워진다.
    use harkroom_server::core::agent_delete::remove_agent;
    let gone = remove_agent(&pool, &theirs, "boss", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gone.keys_deleted(), 0);
    assert_eq!(count(&pool, LISTED, &[&theirs, &a.credential_id]).await, 0);
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret where id = $1::uuid",
            &[&sa]
        )
        .await,
        1
    );
    assert!(
        xc::allow_remove_drop(&pool, &me, &s, &bot, &a.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from secret where id = $1::uuid",
            &[&sa]
        )
        .await,
        0
    );

    kg::enable();

    // ── 3. 켜진 뒤 — 「키 넣기」 줄은 비밀 주인만 넣는다. 주인은 자기 다른 에이전트에 넣을 수 있고, 옛 키 줄은 그대로다.
    let theirs2 = agent(&pool, "kg-theirs2", &other, "claude-code").await;
    let bot2 = agent(&pool, "kg-bot2", &owner, "claude-code").await;
    let (b, sb) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    assert!(
        xc::allow_add(&pool, &them, &s, &theirs2, &b.credential_id)
            .await
            .is_err()
    );
    assert_eq!(count(&pool, LISTED, &[&theirs2, &b.credential_id]).await, 0);
    // 거절된 넣기는 표지·로컬 줄도 남기지 않는다(한 tx).
    assert_eq!(
        count(
            &pool,
            "select count(*) from agent_exec_credential where agent_id = $1::uuid",
            &[&theirs2]
        )
        .await,
        0
    );
    xc::allow_add(&pool, &me, &s, &bot2, &b.credential_id)
        .await
        .unwrap();
    // 두 에이전트가 같은 키를 쓴다 — 아래 부여 수는 bot 하나만 보려고 bot2 는 다시 뺀다.
    xc::allow_remove(&pool, &me, &s, &bot2, &b.credential_id)
        .await
        .unwrap();
    let (c, sc) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    run(
        &pool,
        "update secret set exec_entered = false where id = $1::uuid",
        &[&sc],
    )
    .await;
    xc::allow_add(&pool, &them, &s, &theirs2, &c.credential_id)
        .await
        .unwrap();

    // ── 4. 이름 길의 판정 문장 — 「키 넣기」 비밀만 참이다.
    let entered = |id: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(kg::ENTERED_SQL)
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert!(entered(sb.clone()).await);
    assert!(!entered(sc.clone()).await);

    // ── 5. 정의 변경 정지 — 고친 사람이 주인이면 「키 넣기」 부여만 남고, 보통 비밀의 부여는 정지한다.
    assert_eq!(count(&pool, LIVE_GRANTS, &[&sb]).await, 1);
    assert_eq!(count(&pool, LIVE_GRANTS, &[&sc]).await, 1);
    run(
        &pool,
        kg::SUSPEND_KEEP_ENTERED_SQL,
        &[&bot, "definition_changed", &owner],
    )
    .await;
    assert_eq!(count(&pool, LIVE_GRANTS, &[&sb]).await, 1);
    assert_eq!(count(&pool, LIVE_GRANTS, &[&sc]).await, 0);
    // 남(관리자 등)이 고치면 「키 넣기」 부여도 정지한다.
    run(
        &pool,
        kg::SUSPEND_KEEP_ENTERED_SQL,
        &[&bot, "definition_changed", &other],
    )
    .await;
    assert_eq!(count(&pool, LIVE_GRANTS, &[&sb]).await, 0);
    assert_eq!(
        one(
            &pool,
            "select suspend_reason from secret_grant where secret_id = $1::uuid",
            &[&sb]
        )
        .await,
        "definition_changed"
    );
}
