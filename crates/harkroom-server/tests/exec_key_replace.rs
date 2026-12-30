//! K2b — 키 바꾸기(`core/exec_key_replace.rs`)를 실제 스키마에서 본다: 같은 비밀에 새 판이 서고 옛 판은 봉투가 지워지며,
//! 줄·키 연결·부여·허용 목록은 그대로다. 대상이 아니면(주인 아님·PAT·다른 에이전트·옛 키 줄·로컬 줄 등) 아무것도 바뀌지 않고
//! 봉인도 불리지 않는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_key_enter as ke;
use harkroom_server::core::exec_key_replace as kr;
use serde_json::json;
use sqlx::PgPool;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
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

/// 키 줄 하나를 세운다 — (자격 줄 id, 비밀 id).
async fn enter(pool: &PgPool, who: &Account, agent_id: &str, provider: &str) -> (String, String) {
    let secret_id = one(pool, ke::NEW_ID_SQL, &[]).await;
    let s = ke::Sealed {
        secret_id: &secret_id,
        sealed: "kr-v1",
        size_bytes: 6,
        env: None,
    };
    let body = json!({"provider": provider, "value": "sk-test"});
    let done = ke::enter(pool, who, &session(), agent_id, &body, s)
        .await
        .unwrap();
    (done.credential_id, secret_id)
}

/// 봉인 닫힘 — 불린 횟수를 세고, 받은 비밀 id·판을 봉인 글에 적는다(시험용 표식).
fn sealer(calls: &AtomicUsize) -> impl FnOnce(&str, i32) -> kr::SealedVersion + Send + '_ {
    move |secret_id, version| {
        calls.fetch_add(1, Ordering::SeqCst);
        kr::SealedVersion {
            sealed: format!("kr-sealed:{secret_id}:{version}"),
            size_bytes: 9,
        }
    }
}

/// 그 비밀의 판 전부 — `판:봉인 글(없으면 -):폐기됨` 을 판 순서로.
async fn versions(pool: &PgPool, secret_id: &str) -> String {
    one(
        pool,
        "select coalesce(string_agg(version::text || ':' || coalesce(sealed, '-') || ':' || (revoked_at is not null)::text,                 ' ' order by version), '') from secret_version where secret_id = $1::uuid",
        &[secret_id],
    )
    .await
}

/// 줄 둘레에 선 것 — 바꾸기가 건드리면 안 되는 것들의 지문.
async fn shape(pool: &PgPool, credential_id: &str, agent_id: &str) -> String {
    one(
        pool,
        "select json_build_object('link', c.key_link_id, 'secret', k.secret_id, 'name', c.name, 'url', k.base_url,                 'position', a.position, 'isDefault', a.is_default, 'entered', s.exec_entered, 'owner', s.owner_account_id,                 'grants', (select count(*) from secret_grant g where g.secret_id = s.id and g.agent_id = a.agent_id                              and g.channel_id is null and g.operator_id is null and g.suspended_at is null))::text            from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id            join agent_exec_credential a on a.credential_id = c.id and a.agent_id = $2::uuid           where c.id = $1::uuid",
        &[credential_id, agent_id],
    )
    .await
}

#[tokio::test]
async fn key_replace_adds_a_version_and_leaves_the_line_alone() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = human(&pool, "kr-owner").await;
    let other = human(&pool, "kr-other").await;
    let bot = agent(&pool, "kr-bot", &owner, "claude-code").await;
    let bot2 = agent(&pool, "kr-bot2", &owner, "codex").await;
    let me = person(&owner, "member");
    let (line, secret_id) = enter(&pool, &me, &bot, "anthropic").await;
    let before = shape(&pool, &line, &bot).await;
    assert_eq!(versions(&pool, &secret_id).await, "1:kr-v1:false");

    // ── 1. 주인이 바꾼다 — 2판이 서고 1판은 봉투가 지워진 채 폐기된다. 봉인은 정해진 판 번호로 한 번 불린다.
    let calls = AtomicUsize::new(0);
    let done = kr::replace(&pool, &me, &session(), &bot, &line, sealer(&calls))
        .await
        .unwrap();
    assert_eq!(done.version, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        versions(&pool, &secret_id).await,
        format!("1:-:true 2:kr-sealed:{secret_id}:2:false")
    );
    assert_eq!(
        one(
            &pool,
            "select size_bytes::text || ':' || created_by::text from secret_version where secret_id = $1::uuid and version = 2",
            &[&secret_id],
        )
        .await,
        format!("9:{owner}")
    );
    // 줄·키 연결·부여·목록 자리는 그대로다.
    assert_eq!(shape(&pool, &line, &bot).await, before);
    // 한 번 더 — 폐기된 판 번호를 다시 쓰지 않는다.
    let done = kr::replace(&pool, &me, &session(), &bot, &line, sealer(&calls))
        .await
        .unwrap();
    assert_eq!(done.version, 3);
    assert_eq!(
        versions(&pool, &secret_id).await,
        format!("1:-:true 2:-:true 3:kr-sealed:{secret_id}:3:false")
    );
    // 바꾼 뒤에도 줄 상태 읽기에서 값이 있는 키 줄로 읽힌다.
    let status = harkroom_server::core::exec_line_status::read(&pool, &me, &session(), &bot, false)
        .await
        .unwrap();
    let row = status["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == line.as_str())
        .unwrap();
    assert_eq!(row["kind"], "key");
    assert!(!status.to_string().contains("kr-sealed"));

    // ── 2. 대상이 아니면 전부 같은 거절 — 판이 늘지 않고 봉인도 불리지 않는다.
    let settled = versions(&pool, &secret_id).await;
    let calls = AtomicUsize::new(0);
    let pat = Auth {
        via: Some(Via::Pat),
        ..Auth::default()
    };
    let mut as_agent = person(&owner, "member");
    as_agent.kind = "agent".into();
    let local = one(
        &pool,
        "select a.credential_id::text from agent_exec_credential a join exec_credential c on c.id = a.credential_id           where a.agent_id = $1::uuid and c.kind = 'local'",
        &[&bot],
    )
    .await;
    let missing = "00000000-0000-4000-8000-0000000000aa";
    // (누가, 어떤 인증으로, 어느 에이전트, 어느 줄)
    let cases: Vec<(&str, Account, Auth, &str, &str)> = vec![
        (
            "남의 에이전트(관리자여도)",
            person(&other, "admin"),
            session(),
            &bot,
            &line,
        ),
        ("주인의 PAT", person(&owner, "member"), pat, &bot, &line),
        ("에이전트 계정", as_agent, session(), &bot, &line),
        (
            "그 줄이 목록에 없는 내 다른 에이전트",
            person(&owner, "member"),
            session(),
            &bot2,
            &line,
        ),
        (
            "없는 에이전트",
            person(&owner, "member"),
            session(),
            missing,
            &line,
        ),
        (
            "없는 줄",
            person(&owner, "member"),
            session(),
            &bot,
            missing,
        ),
        ("로컬 줄", person(&owner, "member"), session(), &bot, &local),
    ];
    for (what, who, auth, agent_id, credential_id) in &cases {
        assert!(
            matches!(
                kr::replace(&pool, who, auth, agent_id, credential_id, sealer(&calls)).await,
                Err(ComboError::Forbidden)
            ),
            "{what}"
        );
    }
    assert!(matches!(
        kr::replace(&pool, &me, &session(), &bot, "not-a-uuid", sealer(&calls)).await,
        Err(ComboError::Invalid("credentialId"))
    ));

    // ── 3. 옛 키 줄(표지 없음)·비밀 주인이 다른 줄 — 거절. 표지와 주인은 대상 읽기 한 문장 안에서 본다.
    let (legacy, legacy_secret) = enter(&pool, &me, &bot, "anthropic").await;
    run(
        &pool,
        "update secret set exec_entered = false where id = $1::uuid",
        &[&legacy_secret],
    )
    .await;
    let (foreign, foreign_secret) = enter(&pool, &me, &bot, "anthropic").await;
    run(
        &pool,
        "update secret set owner_account_id = $2::uuid where id = $1::uuid",
        &[&foreign_secret, &other],
    )
    .await;
    for (what, credential_id) in [("옛 키 줄", &legacy), ("남의 비밀", &foreign)] {
        assert!(
            matches!(
                kr::replace(&pool, &me, &session(), &bot, credential_id, sealer(&calls)).await,
                Err(ComboError::Forbidden)
            ),
            "{what}"
        );
    }
    // 비밀의 새 주인도 에이전트 주인이 아니라 못 바꾼다.
    assert!(matches!(
        kr::replace(
            &pool,
            &person(&other, "member"),
            &session(),
            &bot,
            &foreign,
            sealer(&calls)
        )
        .await,
        Err(ComboError::Forbidden)
    ));

    // ── 4. 지워진 에이전트의 줄 — 거절.
    let gone = agent(&pool, "kr-gone", &owner, "claude-code").await;
    let (gone_line, gone_secret) = enter(&pool, &me, &gone, "anthropic").await;
    run(
        &pool,
        "update account set deleted_at = now() where id = $1::uuid",
        &[&gone],
    )
    .await;
    assert!(matches!(
        kr::replace(&pool, &me, &session(), &gone, &gone_line, sealer(&calls)).await,
        Err(ComboError::Forbidden)
    ));

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(versions(&pool, &secret_id).await, settled);
    for id in [&legacy_secret, &foreign_secret, &gone_secret] {
        assert_eq!(versions(&pool, id).await, "1:kr-v1:false");
    }
    assert_eq!(shape(&pool, &line, &bot).await, before);
}
