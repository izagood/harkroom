//! K2 — 「키 넣기」 줄 빼기(`core/exec_key_remove.rs`)를 실제 스키마에서 본다: 목록에서 빼면 줄·연결·비밀(판·부여)이 한 tx 로
//! 지워지고, 다른 에이전트 목록이 쓰는 줄·옛 키 줄(표지 없음)은 목록에서만 빠진다. 꺼져 있으면 옛 동작이다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_credential as xc;
use harkroom_server::core::exec_key_central as kc;
use harkroom_server::core::exec_key_enter as ke;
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
        sealed: "kr-sealed-marker",
        size_bytes: 6,
        env: None,
    };
    ke::enter(pool, who, &session(), agent_id, &body, s)
        .await
        .map(|e| (e, secret_id))
}

/// (비밀, 판, 부여, 키 연결, 키 줄) 수 — 그 비밀 id 에 딸린 것.
const LEFT: &str = "select (select count(*) from secret where id = $1::uuid) \
     || ',' || (select count(*) from secret_version where secret_id = $1::uuid) \
     || ',' || (select count(*) from secret_grant where secret_id = $1::uuid) \
     || ',' || (select count(*) from exec_key_link where name = 'exec:' || replace($1, '-', '')) \
     || ',' || (select count(*) from exec_credential where id = $2::uuid)";

#[tokio::test]
async fn removing_an_entered_line_deletes_its_key_when_no_list_uses_it() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "kr-owner").await;
    let bot = agent(&pool, "kr-bot", &owner, "claude-code").await;
    let bot2 = agent(&pool, "kr-bot2", &owner, "claude-code").await;
    let me = person(&owner, "member");
    let s = session();
    let body = json!({"provider": "anthropic", "value": "sk-test"});

    // ── 1. 꺼져 있으면 옛 동작 — 목록에서만 빠지고 줄·비밀은 남는다.
    assert!(!kr::enabled());
    let (a, sa) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    assert!(
        !xc::allow_remove_drop(&pool, &me, &s, &bot, &a.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&sa, &a.credential_id]).await,
        "1,1,1,1,1"
    );

    kr::enable();

    // ── 2. 켜진 뒤 — 빼면 줄·연결·비밀·판·부여가 전부 사라진다.
    let (b, sb) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    assert!(
        xc::allow_remove_drop(&pool, &me, &s, &bot, &b.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&sb, &b.credential_id]).await,
        "0,0,0,0,0"
    );
    // 로컬 줄은 그대로 남는다(첫 넣기 때 같이 선 줄).
    assert_eq!(
        count(
            &pool,
            "select count(*) from agent_exec_credential where agent_id = $1::uuid",
            &[&bot]
        )
        .await,
        1
    );

    // 「키 넣기」 줄을 다른 목록에 넣으려면 부여를 세울 수 있어야 한다.
    kc::enable();
    sd::enable(sd::Mode::On);

    // ── 3. 다른 에이전트 목록도 쓰는 줄 — 목록에서만 빠지고, 마지막 목록에서 뺄 때 지워진다.
    let (c, sc) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    xc::allow_add(&pool, &me, &s, &bot2, &c.credential_id)
        .await
        .unwrap();
    assert!(
        !xc::allow_remove_drop(&pool, &me, &s, &bot, &c.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&sc, &c.credential_id]).await,
        "1,1,1,1,1"
    );
    assert!(
        xc::allow_remove_drop(&pool, &me, &s, &bot2, &c.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&sc, &c.credential_id]).await,
        "0,0,0,0,0"
    );

    // ── 4. 옛 키 줄(표지 없음) — 목록에서만 빠진다.
    let (d, sd) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    run(
        &pool,
        "update secret set exec_entered = false where id = $1::uuid",
        &[&sd],
    )
    .await;
    assert!(
        !xc::allow_remove_drop(&pool, &me, &s, &bot, &d.credential_id)
            .await
            .unwrap()
    );
    assert_eq!(
        one(&pool, LEFT, &[&sd, &d.credential_id]).await,
        "1,1,1,1,1"
    );

    // ── 5. 주인이 아닌 사람은 못 뺀다 — 아무것도 안 바뀐다.
    let (e, se) = enter(&pool, &me, &bot, body.clone()).await.unwrap();
    let other = human(&pool, "kr-other").await;
    let them = person(&other, "owner");
    assert!(
        xc::allow_remove_drop(&pool, &them, &s, &bot, &e.credential_id)
            .await
            .is_err()
    );
    assert_eq!(
        one(&pool, LEFT, &[&se, &e.credential_id]).await,
        "1,1,1,1,1"
    );

    // ── 6. 에이전트 지우기(K2c) — 꺼져 있으면 키는 남는다.
    use harkroom_server::core::agent_delete::remove_agent;
    assert!(!kr::agent_drop_enabled());
    let bot3 = agent(&pool, "kr-bot3", &owner, "claude-code").await;
    let (f, sf) = enter(&pool, &me, &bot3, body.clone()).await.unwrap();
    let gone = remove_agent(&pool, &bot3, "boss", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gone.keys_deleted(), 0);
    assert_eq!(
        one(&pool, LEFT, &[&sf, &f.credential_id]).await,
        "1,1,1,1,1"
    );

    kr::enable_agent_drop();

    // ── 7. 켜진 뒤 — 그 에이전트만 쓰던 키는 전부 사라지고, 다른 목록이 쓰는 줄·옛 키 줄은 남는다.
    let bot4 = agent(&pool, "kr-bot4", &owner, "claude-code").await;
    let (g, sg) = enter(&pool, &me, &bot4, body.clone()).await.unwrap();
    let (h, sh) = enter(&pool, &me, &bot4, body.clone()).await.unwrap();
    xc::allow_add(&pool, &me, &s, &bot2, &h.credential_id)
        .await
        .unwrap();
    let (i, si) = enter(&pool, &me, &bot4, body.clone()).await.unwrap();
    run(
        &pool,
        "update secret set exec_entered = false where id = $1::uuid",
        &[&si],
    )
    .await;
    let gone = remove_agent(&pool, &bot4, "boss", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gone.keys_deleted(), 1);
    assert_eq!(
        one(&pool, LEFT, &[&sg, &g.credential_id]).await,
        "0,0,0,0,0"
    );
    // 부여 둘 = 지운 에이전트에 남은 것 + 아직 쓰는 bot2 의 것.
    assert_eq!(
        one(&pool, LEFT, &[&sh, &h.credential_id]).await,
        "1,1,2,1,1"
    );
    assert_eq!(
        one(&pool, LEFT, &[&si, &i.credential_id]).await,
        "1,1,1,1,1"
    );
    // 다른 목록이 쓰는 줄은 지운 에이전트 목록에서만 빠졌다 — 남은 목록에서 빼면 그때 지워진다.
    assert_eq!(
        count(
            &pool,
            "select count(*) from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
            &[&bot4, &h.credential_id]
        )
        .await,
        0
    );
    assert!(
        xc::allow_remove_drop(&pool, &me, &s, &bot2, &h.credential_id)
            .await
            .unwrap()
    );
}
