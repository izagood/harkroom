//! AG4 — 기기 더하기가 실행 줄 상태로 판정하고, 기기와 줄을 한 tx 로 넣고, 풀 줄의 기기를 「배정 ∪ 더한 기기」로 보는 것을
//! 실제 Postgres 로 본다(`core::device_allow::add_judged`·`remove_with`, `core::exec_credential` 의 넓은 꼴).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 더하기·빼기는 그 역할(허용 표 + 실행 자격 표 권한만 가진 쓰기 역할)로 한다.
use harkroom_server::core::device_allow::{Judge, Refusal, add_judged, list, remove_with};
use harkroom_server::core::exec_credential as ec;
use sqlx::PgPool;

const LINES: Judge = Judge::Lines { device_gate: false };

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

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

/// 에이전트 하나 — 주인 `owner`, 기기 `base` 에 배정하고 허용 표에도 그 줄을 둔다(「배정 ⊂ 허용」).
async fn agent(pool: &PgPool, handle: &str, owner: &str, base: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&id, owner],
    )
    .await;
    run(
        pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&id, base, owner],
    )
    .await;
    run(
        pool,
        "insert into agent_operator_allow (agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&id, base, owner],
    )
    .await;
    id
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2 || '-hash') returning id::text",
        &[owner, name],
    )
    .await
}

/// 풀 줄 하나(허용 목록에는 넣지 않는다).
async fn pool_line(pool: &PgPool, op: &str, name: &str, harness: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ($1, 'pool', array[$3], $2::uuid, $3, 'main') returning id::text",
        &[name, op, harness],
    )
    .await
}

/// 그 에이전트의 허용 줄 — (줄 id, 기본인가) 를 목록 순서로.
async fn lines(pool: &PgPool, agent: &str) -> Vec<(String, bool)> {
    sqlx::query_as(
        "select credential_id::text, is_default from agent_exec_credential where agent_id = $1::uuid \
          order by position, added_at, credential_id",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn devices(pool: &PgPool, agent: &str) -> Vec<String> {
    let mut v: Vec<String> = list(pool, agent)
        .await
        .unwrap()
        .iter()
        .map(|r| r["operatorId"].as_str().unwrap().to_owned())
        .collect();
    v.sort();
    v
}

async fn marked(pool: &PgPool, agent: &str) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from agent_exec_credential_set where agent_id = $1::uuid)",
    )
    .bind(agent)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[tokio::test]
async fn a_device_and_its_line_stand_together_or_not_at_all() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();

    let owner = human(&admin, "dl-owner").await;
    let other = human(&admin, "dl-other").await;
    let base = operator(&admin, &owner, "dl-base").await;
    let extra = operator(&admin, &owner, "dl-extra").await;
    let foreign = operator(&admin, &other, "dl-foreign").await;
    let bot = agent(&admin, "dl-bot", &owner, &base).await;
    let local = one(
        &admin,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let extra_pool = pool_line(&admin, &extra, "dl-extra-pool", "claude-code").await;
    let extra_codex = pool_line(&admin, &extra, "dl-extra-codex", "codex").await;
    let foreign_pool = pool_line(&admin, &foreign, "dl-foreign-pool", "claude-code").await;

    // ── 1. 줄 없이 더하면 거절 — 로컬 줄은 세지 않는다. 아무것도 남지 않는다.
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, None, LINES)
            .await
            .unwrap(),
        Err(Refusal::NoCredential)
    );
    assert_eq!(devices(&w, &bot).await, vec![base.clone()]);
    assert!(lines(&admin, &bot).await.is_empty());

    // ── 2. 옛 판정(줄 상태 읽기가 안 될 때)에는 줄을 같이 받지 않는다.
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&extra_pool), Judge::Legacy)
            .await
            .unwrap(),
        Err(Refusal::NotFound)
    );

    // ── 3. 같이 넣는 줄이 거절되면 기기도 안 선다 — 심은 로컬 줄·「설정함」 표지도 남지 않는다.
    // 남의 기기의 풀 줄(넣는 사람이 그 기기 주인이 아님).
    assert_eq!(
        add_judged(&w, &bot, &foreign, &owner, Some(&foreign_pool), LINES)
            .await
            .unwrap(),
        Err(Refusal::LineRefused)
    );
    // 더하려는 기기가 아닌 기기의 풀 줄(배정·더한 기기 어디에도 없는 기기).
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&foreign_pool), LINES)
            .await
            .unwrap(),
        Err(Refusal::LineRefused)
    );
    // 에이전트 주인이 아닌 사람.
    assert_eq!(
        add_judged(&w, &bot, &extra, &other, Some(&extra_pool), LINES)
            .await
            .unwrap(),
        Err(Refusal::LineRefused)
    );
    // 줄은 들어가지만 그 기기에서 못 쓰는 줄(하네스가 다름) — 줄까지 되돌린다.
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&extra_codex), LINES)
            .await
            .unwrap(),
        Err(Refusal::NoCredential)
    );
    assert_eq!(devices(&w, &bot).await, vec![base.clone()]);
    assert!(lines(&admin, &bot).await.is_empty());
    assert!(!marked(&admin, &bot).await);

    // ── 4. 좁은 꼴(배정된 기기만)은 더한 기기의 풀 줄을 넣지 않는다 — 더하기·빼기가 꺼져 있을 때의 동작 그대로.
    run(
        &admin,
        "insert into agent_operator_allow (agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &extra, &owner],
    )
    .await;
    let mut tx = w.begin().await.unwrap();
    assert!(
        !ec::allow_add_in(&mut tx, &owner, &bot, &extra_pool, false)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();
    run(
        &admin,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&bot, &extra],
    )
    .await;

    // ── 5. 기기와 줄이 함께 선다. 한 번도 설정하지 않은 에이전트라 로컬 줄이 맨 앞에 심기고 기본이 된다.
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&extra_pool), LINES)
            .await
            .unwrap(),
        Ok(())
    );
    assert_eq!(
        devices(&w, &bot).await,
        sorted(vec![base.clone(), extra.clone()])
    );
    assert_eq!(
        lines(&admin, &bot).await,
        vec![(local.clone(), true), (extra_pool.clone(), false)]
    );
    assert!(marked(&admin, &bot).await);
    // 다시 불러도 같다(이미 있는 기기·이미 있는 줄).
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&extra_pool), LINES)
            .await
            .unwrap(),
        Ok(())
    );
    assert_eq!(lines(&admin, &bot).await.len(), 2);
    // 줄이 이미 있으면 본문 없이도 선다. 배정된 기기 자신은 줄을 묻지 않는다.
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, None, LINES)
            .await
            .unwrap(),
        Ok(())
    );
    assert_eq!(
        add_judged(&w, &bot, &base, &owner, None, LINES)
            .await
            .unwrap(),
        Ok(())
    );

    // ── 6. 목록 읽기 — 좁은 꼴은 더한 기기의 풀 줄을 못 쓰는 줄로, 넓은 꼴은 쓸 수 있는 줄로 읽는다.
    for (wide, unusable) in [(false, true), (true, false)] {
        let text: String = sqlx::query_scalar(ec::allow_list_sql(wide, false))
            .bind(&owner)
            .bind(false)
            .bind(&bot)
            .fetch_one(&w)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let row = v
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == extra_pool.as_str())
            .unwrap();
        assert_eq!(row["usable"] == false, unusable, "wide={wide}: {row}");
    }

    // ── 7. 기기를 빼면 그 기기의 풀 줄도 같이 빠진다. 기본이던 줄이 빠지면 맨 앞 줄이 기본이 된다.
    run(
        &admin,
        "update agent_exec_credential set is_default = false where agent_id = $1::uuid",
        &[&bot],
    )
    .await;
    run(
        &admin,
        "update agent_exec_credential set is_default = true where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &extra_pool],
    )
    .await;
    assert_eq!(
        remove_with(&w, &bot, &base, true).await.unwrap(),
        Err(Refusal::AssignedOperator)
    );
    assert_eq!(lines(&admin, &bot).await.len(), 2);
    assert_eq!(remove_with(&w, &bot, &extra, true).await.unwrap(), Ok(()));
    assert_eq!(devices(&w, &bot).await, vec![base.clone()]);
    assert_eq!(lines(&admin, &bot).await, vec![(local.clone(), true)]);
    // 없는 줄을 다시 빼도 된다.
    assert_eq!(remove_with(&w, &bot, &extra, true).await.unwrap(), Ok(()));

    // ── 8. AG4 가 꺼진 빼기는 줄을 건드리지 않는다(옛 동작).
    assert_eq!(
        add_judged(&w, &bot, &extra, &owner, Some(&extra_pool), LINES)
            .await
            .unwrap(),
        Ok(())
    );
    assert_eq!(remove_with(&w, &bot, &extra, false).await.unwrap(), Ok(()));
    assert_eq!(lines(&admin, &bot).await.len(), 2);

    // ── 9. 다른 에이전트의 줄은 건드리지 않는다.
    let bot2 = agent(&admin, "dl-bot2", &owner, &base).await;
    for b in [&bot, &bot2] {
        assert_eq!(
            add_judged(&w, b, &extra, &owner, Some(&extra_pool), LINES)
                .await
                .unwrap(),
            Ok(())
        );
    }
    assert_eq!(remove_with(&w, &bot, &extra, true).await.unwrap(), Ok(()));
    assert_eq!(lines(&admin, &bot).await, vec![(local.clone(), true)]);
    assert_eq!(lines(&admin, &bot2).await.len(), 2);
    assert_eq!(
        devices(&w, &bot2).await,
        sorted(vec![base.clone(), extra.clone()])
    );
}

/// 풀 줄 하나 — 풀 이름을 줄 이름으로(같은 주인 아래 풀 정체 (주인, 하네스, 이름) 가 겹치지 않게).
async fn pool_line_own(pool: &PgPool, op: &str, name: &str, harness: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ($1, 'pool', array[$3], $2::uuid, $3, $1) returning id::text",
        &[name, op, harness],
    )
    .await
}

/// 있음 줄 하나(풀 줄 `cred` 가 기기 `op` 에 있다).
async fn present(pool: &PgPool, cred: &str, op: &str) {
    run(
        pool,
        "insert into credential_presence (credential_id, operator_id) values ($1::uuid, $2::uuid)",
        &[cred, op],
    )
    .await;
}

/// 넣기 문장 하나만 tx 안에서 돌고 되돌린다 — 들어갔나.
async fn add_hits(w: &PgPool, actor: &str, agent: &str, cred: &str, tier: bool) -> bool {
    let mut tx = w.begin().await.unwrap();
    let hit = sqlx::query_scalar::<_, i32>(ec::allow_add_sql(false, tier))
        .bind(actor)
        .bind(agent)
        .bind(cred)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    hit.is_some()
}

/// 넣기가 거절된 까닭.
async fn refusal(
    w: &PgPool,
    actor: &str,
    agent: &str,
    cred: &str,
    wide: bool,
    tier: bool,
) -> String {
    sqlx::query_scalar(ec::allow_add_refusal_sql(wide, tier))
        .bind(actor)
        .bind(agent)
        .bind(cred)
        .fetch_one(w)
        .await
        .unwrap()
}

/// 도는 기기를 줄에서 정하면 책임자의 어느 기기에 있는 풀이든 넣어지고, 목록·[추가] 근거도 그 셈을 따른다.
#[tokio::test]
async fn turned_on_a_pool_on_any_device_of_the_owner_can_join() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();

    let owner = human(&admin, "ol-owner").await;
    let other = human(&admin, "ol-other").await;
    let base = operator(&admin, &owner, "ol-base").await;
    let spare = operator(&admin, &owner, "ol-spare").await;
    let gone = operator(&admin, &owner, "ol-gone").await;
    let foreign = operator(&admin, &other, "ol-foreign").await;
    let bot = agent(&admin, "ol-bot", &owner, &base).await;
    let on_spare = pool_line_own(&admin, &spare, "ol-spare-pool", "claude-code").await;
    present(&admin, &on_spare, &spare).await;
    let on_gone = pool_line_own(&admin, &gone, "ol-gone-pool", "claude-code").await;
    present(&admin, &on_gone, &gone).await;
    run(
        &admin,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&gone],
    )
    .await;
    // 내 풀이지만 남의 기기에만 있다고 적힌 것, 남의 풀.
    let strayed = pool_line_own(&admin, &spare, "ol-strayed", "claude-code").await;
    present(&admin, &strayed, &foreign).await;
    let foreign_pool = pool_line_own(&admin, &foreign, "ol-foreign-pool", "claude-code").await;
    present(&admin, &foreign_pool, &foreign).await;
    let codex = pool_line_own(&admin, &spare, "default", "codex").await;
    present(&admin, &codex, &spare).await;

    let usable = async || -> bool {
        let text: String = sqlx::query_scalar(ec::allow_list_sql(true, true))
            .bind(&owner)
            .bind(false)
            .bind(&bot)
            .fetch_one(&admin)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let rows = v.as_array().unwrap();
        rows.iter().find(|r| r["id"] == on_spare.as_str()).unwrap()["usable"] == true
    };
    let places = async |viewer: &str, manage: bool| {
        let m = harkroom_server::core::exec_line_status::material(&admin, &bot, viewer, manage)
            .await
            .unwrap()
            .unwrap();
        harkroom_server::core::exec_line_status::pool_devices(&m, true)
    };
    let not_here = "pool_not_on_device";

    // ── 꺼짐: 배정·허용 밖 기기의 풀은 넣지 못한다.
    assert!(!add_hits(&w, &owner, &bot, &on_spare, true).await);
    assert_eq!(
        refusal(&w, &owner, &bot, &on_spare, true, true).await,
        not_here
    );
    assert_eq!(places(&owner, false).await, serde_json::json!([base]));
    run(
        &admin,
        "insert into agent_exec_credential (agent_id, credential_id, added_by, position) values ($1::uuid, $2::uuid, $3::uuid, 0)",
        &[&bot, &on_spare, &owner],
    )
    .await;
    assert!(!usable().await);

    // ── 켬.
    harkroom_server::core::run_device::enable(admin.clone());
    assert!(usable().await);
    run(
        &admin,
        "delete from credential_presence where credential_id = $1::uuid",
        &[&on_spare],
    )
    .await;
    assert!(!usable().await);
    present(&admin, &on_spare, &spare).await;
    run(
        &admin,
        "delete from agent_exec_credential where agent_id = $1::uuid",
        &[&bot],
    )
    .await;
    assert!(add_hits(&w, &owner, &bot, &on_spare, true).await);
    // 폐기된 기기·남의 기기에만 있는 풀, 배정 기기에 없는 codex 기본 풀은 그대로 거절한다.
    for cred in [&on_gone, &strayed, &codex] {
        assert!(!add_hits(&w, &owner, &bot, cred, true).await);
        assert_eq!(refusal(&w, &owner, &bot, cred, true, true).await, not_here);
    }
    present(&admin, &codex, &base).await;
    assert!(add_hits(&w, &owner, &bot, &codex, true).await);
    // 주인 조건은 그대로다.
    for (actor, cred, want) in [
        (&owner, &foreign_pool, "not_credential_owner"),
        (&other, &on_spare, "not_agent_owner"),
        (&other, &foreign_pool, "not_agent_owner"),
    ] {
        assert!(!add_hits(&w, actor, &bot, cred, true).await);
        assert_eq!(refusal(&w, actor, &bot, cred, true, true).await, want);
    }
    // [추가] 근거 — 책임자에게는 폐기 안 된 자기 기기 전부, 관리자에게는 전처럼 배정 ∪ 더한 기기만.
    let mine = sorted(vec![base.clone(), spare.clone()]);
    assert_eq!(places(&owner, false).await, serde_json::json!(mine));
    assert_eq!(places(&other, true).await, serde_json::json!([base]));
}

/// 기기 빼기는 비밀 허락 주기·다시 승인과 줄을 선다 — 그쪽이 허용 줄을 확인하고 커밋하기 전에는 줄이 빠지지 않는다.
#[tokio::test]
async fn removing_a_device_waits_for_a_grant_being_given() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let owner = human(&admin, "rl-owner").await;
    let base = operator(&admin, &owner, "rl-base").await;
    let extra = operator(&admin, &owner, "rl-extra").await;
    let bot = agent(&admin, "rl-bot", &owner, &base).await;
    for lines in [false, true] {
        run(
            &admin,
            "insert into agent_operator_allow (agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&bot, &extra, &owner],
        )
        .await;
        let mut giving = admin.begin().await.unwrap();
        harkroom_server::core::grant_keep::lock(&mut giving, &bot)
            .await
            .unwrap();
        let mut removing = Box::pin(remove_with(&admin, &bot, &extra, lines));
        let wait = std::time::Duration::from_millis(300);
        assert!(tokio::time::timeout(wait, &mut removing).await.is_err());
        assert_eq!(devices(&admin, &bot).await.len(), 2);
        giving.commit().await.unwrap();
        assert_eq!(removing.await.unwrap(), Ok(()));
        assert_eq!(devices(&admin, &bot).await, vec![base.clone()]);
    }
}

/// X6a — 단계 고르기 판(`tier`)은 풀 줄의 기기를 「첫 기기」(`operator_id`)가 아니라 「있음」 줄로, 주인을 줄의 주인으로 본다.
/// 꺼짐 판은 그대로다. 문장을 직접 고르므로 스위치(프로세스 전역)를 켜지 않는다.
#[tokio::test]
async fn tier_variants_read_presence_and_line_owner_off_stays() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();

    let owner = human(&admin, "x6-owner").await;
    let other = human(&admin, "x6-other").await;
    let first = operator(&admin, &owner, "x6-first").await;
    let second = operator(&admin, &owner, "x6-second").await;
    let foreign = operator(&admin, &other, "x6-foreign").await;
    // 에이전트는 둘째 기기에만 배정. 풀 줄의 「첫 기기」는 첫 기기지만 둘째 기기에도 있다.
    let bot = agent(&admin, "x6-bot", &owner, &second).await;
    let shared = pool_line_own(&admin, &first, "x6-shared", "claude-code").await;
    present(&admin, &shared, &first).await;
    present(&admin, &shared, &second).await;
    // 첫 기기에만 있는 풀.
    let only_first = pool_line_own(&admin, &first, "x6-only-first", "claude-code").await;
    present(&admin, &only_first, &first).await;
    // 남의 풀.
    let foreign_pool = pool_line_own(&admin, &foreign, "x6-foreign-pool", "claude-code").await;
    present(&admin, &foreign_pool, &foreign).await;

    // ── 1. 넣기: 꺼짐 판은 첫 기기가 배정이 아니라 거절, 켬 판은 둘째 기기에 있으니 들어간다.
    assert!(!add_hits(&w, &owner, &bot, &shared, false).await);
    assert!(add_hits(&w, &owner, &bot, &shared, true).await);
    // 배정 기기에 없는 풀은 두 판 모두 거절.
    assert!(!add_hits(&w, &owner, &bot, &only_first, false).await);
    assert!(!add_hits(&w, &owner, &bot, &only_first, true).await);
    // 줄 주인이 아니면 켬 판도 거절(에이전트 주인도 아님). 남의 풀도 거절.
    assert!(!add_hits(&w, &other, &bot, &shared, true).await);
    assert!(!add_hits(&w, &owner, &bot, &foreign_pool, true).await);

    // 거절 까닭 — 「기기에 없음」은 에이전트와 풀이 둘 다 부른 사람 것일 때만. 남의 풀은 그 풀이 어디 있든 줄 주인에서 갈린다.
    let foreign_bot = agent(&admin, "x6-foreign-bot", &other, &first).await;
    let missing = "00000000-0000-4000-8000-000000000000".to_owned();
    for wide in [false, true] {
        for tier in [false, true] {
            for (actor, bot, cred, want) in [
                (&owner, &bot, &only_first, "pool_not_on_device"),
                (&owner, &bot, &foreign_pool, "not_credential_owner"),
                (&other, &bot, &only_first, "not_agent_owner"),
                (&other, &bot, &foreign_pool, "not_agent_owner"),
                (&other, &foreign_bot, &only_first, "not_credential_owner"),
                (&other, &foreign_bot, &shared, "not_credential_owner"),
                (&owner, &bot, &missing, "no_credential"),
            ] {
                assert!(!add_hits(&w, actor, bot, cred, tier).await);
                let got = refusal(&w, actor, bot, cred, wide, tier).await;
                assert_eq!(got, want, "wide={wide} tier={tier}");
            }
        }
    }

    // ── 2. 목록: 넣어 둔 줄을 꺼짐 판은 못 쓰는 줄로, 켬 판은 쓸 수 있는 줄 + 있음 기기 수 + 내 것으로 읽는다.
    run(
        &admin,
        "insert into agent_exec_credential (agent_id, credential_id, added_by, position) values ($1::uuid, $2::uuid, $3::uuid, 0)",
        &[&bot, &shared, &owner],
    )
    .await;
    for tier in [false, true] {
        let text: String = sqlx::query_scalar(ec::allow_list_sql(false, tier))
            .bind(&owner)
            .bind(false)
            .bind(&bot)
            .fetch_one(&w)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let row = v
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == shared.as_str())
            .unwrap()
            .clone();
        assert_eq!(row["usable"] == true, tier, "tier={tier}: {row}");
        if tier {
            assert_eq!(row["presenceDevices"], 2, "{row}");
            assert_eq!(row["mine"], true, "{row}");
        } else {
            assert!(row.get("presenceDevices").is_none(), "{row}");
        }
    }
    // 켬 판 워크스페이스 목록: 있음 기기 수는 줄 주인·관리자에게만(`operatorId` 처럼). 남에게는 null.
    for (actor, admin_flag, want) in [
        (&owner, false, serde_json::json!(2)),
        (&other, true, serde_json::json!(2)),
        (&other, false, serde_json::Value::Null),
    ] {
        let text: String = sqlx::query_scalar(ec::CREDENTIAL_LIST_TIER_SQL)
            .bind(actor)
            .bind(admin_flag)
            .fetch_one(&w)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let row = v
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == shared.as_str())
            .unwrap()
            .clone();
        assert_eq!(row["presenceDevices"], want, "admin={admin_flag}: {row}");
        if want.is_null() {
            assert!(
                row["operatorId"].is_null() && row["poolName"].is_null(),
                "{row}"
            );
        }
    }

    // ── 3. hello 풀 줄 상한: 둘째 기기는 「첫 기기」로 센 줄이 0개, 「있음」으로 센 줄이 1개다. 상한 1이면 켬 판만 막는다.
    for (tier, made) in [(false, true), (true, false)] {
        let mut tx = admin.begin().await.unwrap();
        let id: Option<String> = sqlx::query_scalar(if tier {
            harkroom_server::core::operator_pools::REPORT_INSERT_TIER_SQL
        } else {
            harkroom_server::core::operator_pools::REPORT_INSERT_SQL
        })
        .bind(&second)
        .bind("claude-code")
        .bind("x6-new")
        .bind(1_i64)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(id.is_some(), made, "tier={tier}");
    }
    // 있음 쓰기가 실패한 DB(있음 줄이 서지 않음)에서도 켬 판 상한이 선다 — 옛 셈(`operator_id`)이 같이 걸린다.
    // 셋째 기기가 hello 로 줄 하나를 세웠는데 있음 줄은 못 섰다고 둔다: 있음 셈 0 · 옛 셈 1. 상한 1이면 두 판 모두 막는다.
    let third = operator(&admin, &owner, "x6-third").await;
    let _orphan = pool_line_own(&admin, &third, "x6-no-presence", "claude-code").await;
    for tier in [false, true] {
        let mut tx = admin.begin().await.unwrap();
        let id: Option<String> = sqlx::query_scalar(if tier {
            harkroom_server::core::operator_pools::REPORT_INSERT_TIER_SQL
        } else {
            harkroom_server::core::operator_pools::REPORT_INSERT_SQL
        })
        .bind(&third)
        .bind("claude-code")
        .bind("x6-renamed-each-hello")
        .bind(1_i64)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        assert!(id.is_none(), "tier={tier}: 있음 줄 없이도 상한");
    }

    // ── 4. 이름 바꾸기·지우기: 켬 판은 줄의 주인 기준. 남은 못 바꾼다.
    for (actor, ok) in [(&owner, true), (&other, false)] {
        let mut tx = admin.begin().await.unwrap();
        let hit: Option<String> = sqlx::query_scalar(ec::CREDENTIAL_RENAME_TIER_SQL)
            .bind(actor)
            .bind(&shared)
            .bind("x6-renamed")
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(hit.is_some(), ok);
    }
}

/// X6a — 스위치 켬(`CRED_TIER=on`)에서 기기를 빼면, 그 기기에 있던 풀 줄 가운데 남은 배정·허용 기기에 있음 줄이 없는 것만 빠진다.
/// (nextest 는 시험마다 프로세스 하나라 이 스위치가 다른 시험에 새지 않는다.)
#[tokio::test]
async fn tier_on_remove_keeps_pool_lines_present_on_remaining_devices() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    harkroom_server::core::cred_tier::enable(harkroom_server::core::cred_tier::Mode::On);
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();

    let owner = human(&admin, "x6r-owner").await;
    let base = operator(&admin, &owner, "x6r-base").await;
    let extra = operator(&admin, &owner, "x6r-extra").await;
    let bot = agent(&admin, "x6r-bot", &owner, &base).await;
    run(
        &admin,
        "insert into agent_operator_allow (agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &extra, &owner],
    )
    .await;
    // 더한 기기에만 있는 풀(빠져야 함) · 두 기기에 다 있는 풀(첫 기기는 더한 기기지만 남아야 함) · 어디에도 없는 풀(상관없음, 남음).
    let gone = pool_line_own(&admin, &extra, "x6r-gone", "claude-code").await;
    present(&admin, &gone, &extra).await;
    let kept = pool_line_own(&admin, &extra, "x6r-kept", "claude-code").await;
    present(&admin, &kept, &extra).await;
    present(&admin, &kept, &base).await;
    let idle = pool_line_own(&admin, &base, "x6r-idle", "claude-code").await;
    for (i, c) in [&gone, &kept, &idle].into_iter().enumerate() {
        run(
            &admin,
            "insert into agent_exec_credential (agent_id, credential_id, added_by, position, is_default) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::int, $4::int = 0)",
            &[&bot, c, &owner, &i.to_string()],
        )
        .await;
    }

    assert_eq!(remove_with(&w, &bot, &extra, true).await.unwrap(), Ok(()));
    let left: Vec<String> = lines(&admin, &bot)
        .await
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert_eq!(sorted(left), sorted(vec![kept.clone(), idle.clone()]));
    // 기본이던 줄(gone)이 빠졌으니 맨 앞 줄이 기본이 된다.
    assert_eq!(
        lines(&admin, &bot).await.iter().filter(|(_, d)| *d).count(),
        1
    );
}
