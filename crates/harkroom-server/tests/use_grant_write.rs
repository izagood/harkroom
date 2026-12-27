//! 사용 허용 쓰기(`core/use_grant_write.rs`)와 정리(`core/use_grant_revoke.rs`)가 같은 잠금으로 줄 서는지 실제 Postgres 의 두 연결로 본다.
//! 경합 시험은 먼저 잡은 쪽이 커밋하기 전에 뒤쪽이 **기다리는 것**을 확인한 뒤에 커밋한다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::account_delete::{Outcome, delete_human_account};
use harkroom_server::core::use_grant_revoke as revoke;
use harkroom_server::core::use_grant_write::{self as write, Put, Refused, Subject};
use sqlx::PgPool;
use std::time::Duration;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role) \
         values ($1, $1, 'human', $1, 'member') returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&id, owner],
    )
    .await;
    id
}

/// 비밀 하나와 그 에이전트에게 준 부여 — (비밀, 부여).
async fn secret(pool: &PgPool, name: &str, owner: &str, agent: &str) -> (String, String) {
    let s = one(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[name, owner],
    )
    .await;
    let g = one(
        pool,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid) returning id::text",
        &[&s, agent, owner],
    )
    .await;
    (s, g)
}

async fn connector(pool: &PgPool, name: &str, owner: &str) -> String {
    one(
        pool,
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ($1, $2::uuid, 'https://example.invalid', 'none', array['GET']) returning id::text",
        &[name, owner],
    )
    .await
}

const API_GRANT: &str = "insert into account_grant(account_id, capability, scope, granted_by, parent_grant_id) \
     values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid, nullif($4, '')::uuid) returning id::text";

/// `단계|비밀|연결|MCP|기억|만료 있음|준 사람|상태`.
async fn row(pool: &PgPool, id: &str) -> String {
    one(
        pool,
        "select concat_ws('|', stage, array_to_string(secret_ids, ','), array_to_string(api_connector_ids, ','), \
           array_to_string(mcp_servers, ','), memory, expires_at is not null, granted_by, \
           case when revoked_at is null then 'live' else 'revoked' end) from agent_use_grant where id = $1::uuid",
        &[id],
    )
    .await
}

struct World {
    pool: PgPool,
    alice: String,
    bob: String,
    bot: String,
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = human(&pool, "uw_alice").await;
    let bob = human(&pool, "uw_bob").await;
    let bot = agent(&pool, "uw_bot", &alice).await;
    Some(World {
        pool,
        alice,
        bob,
        bot,
    })
}

fn person<'a>(w: &'a World, secrets: &'a [String]) -> Put<'a> {
    Put {
        agent: &w.bot,
        by: &w.alice,
        subject: Subject::Person(&w.bob),
        channel: None,
        stage: 2,
        secrets,
        connectors: &[],
        mcp_servers: &[],
        memory: false,
        expires_at: None,
    }
}

async fn put(pool: &PgPool, p: &Put<'_>) -> Result<String, Refused> {
    let mut tx = pool.begin().await.unwrap();
    let r = write::put(&mut tx, p).await.unwrap();
    tx.commit().await.unwrap();
    r
}

/// 누군가 이 DB 에서 advisory 잠금을 기다릴 때까지 기다린다.
async fn someone_waits(pool: &PgPool) {
    for _ in 0..200 {
        let n: i64 = sqlx::query_scalar(
            "select count(*) from pg_locks l join pg_database d on d.oid = l.database \
              where l.locktype = 'advisory' and not l.granted and d.datname = current_database()",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if n > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nobody is waiting on the lock");
}

/// 정리 권한까지 있어야 켜지고, 꺼져 있으면 쓰지 않는다. 쓰기 역할은 표에 적힌 권한만으로 쓴다.
#[tokio::test]
async fn writes_only_when_every_privilege_is_there() {
    let Some(w) = world().await else { return };
    let url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").expect("write role");
    let rw = PgPool::connect(&url).await.unwrap();
    assert_eq!(write::missing(&rw).await.unwrap(), Vec::<String>::new());
    assert_eq!(put(&rw, &person(&w, &[])).await, Err(Refused::Off));
    write::enable();
    let (s, _) = secret(&w.pool, "uw-s", &w.alice, &w.bot).await;
    let c = connector(&w.pool, "uw-c", &w.alice).await;
    let g = one(&w.pool, API_GRANT, &[&w.bot, &c, &w.alice, ""]).await;
    let (secrets, apis) = ([s.clone()], [c.clone()]);
    let mut p = person(&w, &secrets);
    p.connectors = &apis;
    let id = put(&rw, &p).await.unwrap();
    // 거둘 부여를 잠그는 것도 이 역할로 된다.
    let mut tx = rw.begin().await.unwrap();
    revoke::drop_api_grant(&mut tx, &g).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        row(&w.pool, &id).await,
        format!("2|{s}|||f|f|{}|live", w.alice)
    );

    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&rw)
        .await
        .unwrap();
    let sql = format!("revoke update (revoked_at) on agent_use_grant from \"{role}\"");
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(
        write::missing(&rw).await.unwrap().len(),
        1,
        "a missing clean-up privilege keeps writing off"
    );
}

#[tokio::test]
async fn rewriting_replaces_every_value() {
    let Some(w) = world().await else { return };
    write::enable();
    let (s1, _) = secret(&w.pool, "uw-s1", &w.alice, &w.bot).await;
    let (s2, _) = secret(&w.pool, "uw-s2", &w.alice, &w.bot).await;
    let first = [s1.clone(), s1.clone()];
    let mut p = person(&w, &first);
    p.memory = true;
    p.expires_at = Some("2999-01-01T00:00:00+09:00");
    let id = put(&w.pool, &p).await.unwrap();
    assert_eq!(
        row(&w.pool, &id).await,
        format!("2|{s1}|||t|t|{}|live", w.alice)
    );
    // 만료된 줄도 같은 줄을 고쳐 쓴다 — 옛 항목·기억·만료가 남지 않는다.
    run(
        &w.pool,
        "update agent_use_grant set expires_at = now() - interval '1 day' where id = $1::uuid",
        &[&id],
    )
    .await;
    let second = [s2.clone()];
    let mut p = person(&w, &second);
    p.stage = 1;
    assert_eq!(put(&w.pool, &p).await.unwrap(), id);
    assert_eq!(
        row(&w.pool, &id).await,
        format!("1|{s2}|||f|f|{}|live", w.alice)
    );
    // 채널에 한정된 줄은 다른 줄이다.
    let ch = one(
        &w.pool,
        "insert into channel(name, kind, visibility, created_by) values ('uw-ch', 'standard', 'public', $1::uuid) returning id::text",
        &[&w.alice],
    )
    .await;
    let mut p = person(&w, &[]);
    p.channel = Some(&ch);
    assert_ne!(put(&w.pool, &p).await.unwrap(), id);
}

#[tokio::test]
async fn refuses_what_is_not_true_right_now() {
    let Some(w) = world().await else { return };
    write::enable();
    let none: [String; 0] = [];
    let nobody = "00000000-0000-4000-8000-000000000001";
    let (held, _) = secret(&w.pool, "uw-held", &w.alice, &w.bot).await;
    let (paused, g) = secret(&w.pool, "uw-paused", &w.alice, &w.bot).await;
    run(
        &w.pool,
        "update secret_grant set suspended_at = now(), suspend_reason = 'x' where id = $1::uuid",
        &[&g],
    )
    .await;
    let other = agent(&w.pool, "uw_other", &w.alice).await;
    let (elsewhere, _) = secret(&w.pool, "uw-else", &w.alice, &other).await;

    let base = || person(&w, &none);
    let mut p = base();
    p.by = &w.bob;
    assert_eq!(put(&w.pool, &p).await, Err(Refused::NotOwner));
    let mut p = base();
    p.agent = &w.bob;
    assert_eq!(put(&w.pool, &p).await, Err(Refused::NoAgent));
    for s in [
        Subject::Person(nobody),
        Subject::Person(&other),
        Subject::Group(nobody),
    ] {
        let mut p = base();
        p.subject = s;
        assert_eq!(put(&w.pool, &p).await, Err(Refused::NoTarget), "{s:?}");
    }
    let mut p = base();
    p.channel = Some(nobody);
    assert_eq!(put(&w.pool, &p).await, Err(Refused::NoTarget));
    let mut p = base();
    p.expires_at = Some("2020-01-01T00:00:00Z");
    assert_eq!(put(&w.pool, &p).await, Err(Refused::Expired));
    let mut p = base();
    p.subject = Subject::Anyone;
    assert_eq!(put(&w.pool, &p).await, Err(Refused::BadShape));
    p.stage = 1;
    put(&w.pool, &p).await.unwrap();
    for bad in [&paused, &elsewhere] {
        let ask = [held.clone(), bad.clone()];
        assert_eq!(put(&w.pool, &person(&w, &ask)).await, Err(Refused::NotHeld));
    }
    let names = ["uw-unknown".to_owned()];
    let mut p = base();
    p.mcp_servers = &names;
    assert_eq!(put(&w.pool, &p).await, Err(Refused::NotHeld));
    let ask = [held];
    put(&w.pool, &person(&w, &ask)).await.unwrap();
    // 꺼진 에이전트.
    run(
        &w.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&w.bot],
    )
    .await;
    assert_eq!(put(&w.pool, &base()).await, Err(Refused::NoAgent));
}

/// 쓰기가 먼저 — 뒤에 온 계정 지우기는 기다렸다가 방금 쓴 줄까지 거둔다.
#[tokio::test]
async fn a_clean_up_that_waits_sees_the_new_row() {
    let Some(w) = world().await else { return };
    write::enable();
    let mut tx = w.pool.begin().await.unwrap();
    let id = write::put(&mut tx, &person(&w, &[]))
        .await
        .unwrap()
        .unwrap();
    let (pool, bob) = (w.pool.clone(), w.bob.clone());
    let deleting = tokio::spawn(async move { delete_human_account(&pool, &bob).await.unwrap() });
    someone_waits(&w.pool).await;
    tx.commit().await.unwrap();
    assert!(matches!(deleting.await.unwrap(), Outcome::Deleted { .. }));
    assert!(row(&w.pool, &id).await.ends_with("|revoked"));
}

/// 소유자 바꾸기가 먼저 — 뒤에 온 앞 소유자의 쓰기는 기다렸다가 거절된다.
#[tokio::test]
async fn a_write_that_waits_sees_the_new_owner() {
    let Some(w) = world().await else { return };
    write::enable();
    let old = put(&w.pool, &person(&w, &[])).await.unwrap();
    let mut tx = w.pool.begin().await.unwrap();
    revoke::lock(&mut tx).await.unwrap();
    sqlx::query("update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid")
        .bind(&w.bot)
        .bind(&w.bob)
        .execute(&mut *tx)
        .await
        .unwrap();
    revoke::revoke_on_new_owner(&mut tx, &w.bot, Some(&w.alice), Some(&w.alice))
        .await
        .unwrap();
    let (pool, bot, alice, bob) = (
        w.pool.clone(),
        w.bot.clone(),
        w.alice.clone(),
        w.bob.clone(),
    );
    let writing = tokio::spawn(async move {
        let p = Put {
            agent: &bot,
            by: &alice,
            subject: Subject::Person(&bob),
            channel: None,
            stage: 3,
            secrets: &[],
            connectors: &[],
            mcp_servers: &[],
            memory: true,
            expires_at: None,
        };
        put(&pool, &p).await
    });
    someone_waits(&w.pool).await;
    tx.commit().await.unwrap();
    assert_eq!(writing.await.unwrap(), Err(Refused::NotOwner));
    assert!(row(&w.pool, &old).await.ends_with("|revoked"));
}

/// 비밀 부여 거두기가 먼저 — 뒤에 온 쓰기는 이제 없는 항목으로 거절된다.
#[tokio::test]
async fn a_write_that_waits_sees_the_revoked_item() {
    let Some(w) = world().await else { return };
    write::enable();
    let (s, g) = secret(&w.pool, "uw-s", &w.alice, &w.bot).await;
    let mut tx = w.pool.begin().await.unwrap();
    revoke::drop_secret_grant(&mut tx, &g, &s).await.unwrap();
    sqlx::query("delete from secret_grant where id = $1::uuid")
        .bind(&g)
        .execute(&mut *tx)
        .await
        .unwrap();
    let (pool, bot, alice, bob) = (
        w.pool.clone(),
        w.bot.clone(),
        w.alice.clone(),
        w.bob.clone(),
    );
    let writing = tokio::spawn(async move {
        let ask = [s];
        let p = Put {
            agent: &bot,
            by: &alice,
            subject: Subject::Person(&bob),
            channel: None,
            stage: 2,
            secrets: &ask,
            connectors: &[],
            mcp_servers: &[],
            memory: false,
            expires_at: None,
        };
        put(&pool, &p).await
    });
    someone_waits(&w.pool).await;
    tx.commit().await.unwrap();
    assert_eq!(writing.await.unwrap(), Err(Refused::NotHeld));
}

/// 앞쪽이 잠금을 오래 쥐면 뒤쪽은 2초쯤 뒤 55P03 으로 끝나고 아무것도 안 바뀐다. 잡은 뒤에는 기다림 상한이 남지 않는다.
#[tokio::test]
async fn waiting_for_the_lock_gives_up() {
    let Some(w) = world().await else { return };
    let mut tx = w.pool.begin().await.unwrap();
    revoke::lock(&mut tx).await.unwrap();
    let left: String = sqlx::query_scalar("select current_setting('lock_timeout')")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(left, "0");
    let t = std::time::Instant::now();
    let e = delete_human_account(&w.pool, &w.bob).await.err().unwrap();
    assert_eq!(
        e.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("55P03")
    );
    let took = t.elapsed();
    assert!(
        took >= Duration::from_millis(1900) && took < Duration::from_secs(10),
        "{took:?}"
    );
    tx.commit().await.unwrap();
    // 물러난 쪽은 다시 하면 된다.
    assert!(matches!(
        delete_human_account(&w.pool, &w.bob).await.unwrap(),
        Outcome::Deleted { .. }
    ));
}

/// 정지된 부여만 남으면 항목을 뺀다.
#[tokio::test]
async fn a_suspended_grant_does_not_keep_the_item() {
    let Some(w) = world().await else { return };
    write::enable();
    let (s, g) = secret(&w.pool, "uw-s", &w.alice, &w.bot).await;
    let ch = one(
        &w.pool,
        "insert into channel(name, kind, visibility, created_by) values ('uw-ch', 'standard', 'public', $1::uuid) returning id::text",
        &[&w.alice],
    )
    .await;
    let in_channel = "insert into secret_grant(secret_id, agent_id, channel_id, granted_by, suspended_at, suspend_reason) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, case when $5 = 'x' then now() end, nullif($5, '')) returning id::text";
    let g2 = one(&w.pool, in_channel, &[&s, &w.bot, &ch, &w.alice, "x"]).await;
    let ask = [s.clone()];
    let id = put(&w.pool, &person(&w, &ask)).await.unwrap();
    // 거두는 것이 정지된 쪽이면 살아 있는 부여가 남아 그대로다.
    let mut tx = w.pool.begin().await.unwrap();
    revoke::drop_secret_grant(&mut tx, &g2, &s).await.unwrap();
    tx.commit().await.unwrap();
    assert!(row(&w.pool, &id).await.contains(&s));
    let mut tx = w.pool.begin().await.unwrap();
    revoke::drop_secret_grant(&mut tx, &g, &s).await.unwrap();
    tx.commit().await.unwrap();
    assert!(!row(&w.pool, &id).await.contains(&s));

    // 채널 지우기도 같은 규칙 — 채널 부여가 살아 있고 전체 부여가 정지돼 있으면 뺀다.
    run(
        &w.pool,
        "update secret_grant set suspended_at = null, suspend_reason = null where id = $1::uuid",
        &[&g2],
    )
    .await;
    put(&w.pool, &person(&w, &ask)).await.unwrap();
    run(
        &w.pool,
        "update secret_grant set suspended_at = now(), suspend_reason = 'x' where id = $1::uuid",
        &[&g],
    )
    .await;
    let mut tx = w.pool.begin().await.unwrap();
    revoke::drop_channel_secret_grants(&mut tx, &ch)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(!row(&w.pool, &id).await.contains(&s));
}

/// API 부여를 거두는 동안 그 아래로 새로 줄 수 없다 — 이미 있던 손자 줄까지.
#[tokio::test]
async fn revoking_an_api_grant_holds_the_whole_branch() {
    let Some(w) = world().await else { return };
    write::enable();
    let (kid, late) = (
        agent(&w.pool, "uw_kid", &w.alice).await,
        agent(&w.pool, "uw_late", &w.alice).await,
    );
    let c = connector(&w.pool, "uw-c", &w.alice).await;
    let root = one(&w.pool, API_GRANT, &[&w.bot, &c, &w.alice, ""]).await;
    let child = one(&w.pool, API_GRANT, &[&kid, &c, &w.bot, &root]).await;
    let ask = [c.clone()];
    let mut p = person(&w, &[]);
    p.connectors = &ask;
    let mine = put(&w.pool, &p).await.unwrap();
    p.agent = &kid;
    let kids = put(&w.pool, &p).await.unwrap();

    let mut tx = w.pool.begin().await.unwrap();
    revoke::drop_api_grant(&mut tx, &root).await.unwrap();
    for parent in [&root, &child] {
        let mut other = w.pool.begin().await.unwrap();
        sqlx::query("set local lock_timeout = '300ms'")
            .execute(&mut *other)
            .await
            .unwrap();
        let r = sqlx::query_scalar::<_, String>(API_GRANT)
            .bind(&late)
            .bind(&c)
            .bind(&w.bot)
            .bind(parent)
            .fetch_one(&mut *other)
            .await;
        let e = r.expect_err("the parent grant is locked");
        assert_eq!(
            e.as_database_error().and_then(|d| d.code()).as_deref(),
            Some("55P03"),
            "{e}"
        );
        other.rollback().await.unwrap();
    }
    sqlx::query("delete from account_grant where id = $1::uuid")
        .bind(&root)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for id in [&mine, &kids] {
        assert!(!row(&w.pool, id).await.contains(&c));
    }
}
