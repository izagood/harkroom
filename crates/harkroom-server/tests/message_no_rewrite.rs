//! 글을 저장한 뒤 그 글 행을 다시 고치지 않는지, 다른 칸을 고쳐도 검색 칸이 다시 계산되지 않는지를 실제 스키마에서 본다.
//! ① 에이전트 글·위임 글은 위임 키·시킨 사람·그림자 값을 INSERT 에 싣고 UPDATE 가 0번이다 ② `message` 에 BEFORE UPDATE 행 트리거가
//! 없고, 긴 글의 다른 칸을 고칠 때 검색 값이 새로 저장되지 않는다(118 모양으로 되돌리면 저장된다) ③ 원인 칸(118)은 그대로 지켜진다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer_call, answer_report};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{message_work, principal_shadow, work_shadow};
use serde_json::json;
use sqlx::PgPool;

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind],
    )
    .await
}

const CHANNEL: &str = "insert into channel(name, kind, visibility, created_by) \
     values ($1, 'standard', 'public', $2::uuid) returning id::text";
const POST: &str = "insert into message(channel_id, author_id, body, kind) \
     values ($1::uuid, $2::uuid, $3, 'user') returning id::text";

/// 글 행의 (위임 키, 시킨 사람, 사유, 그림자 값, 그림자 갈래).
type Stamps = (
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    Option<String>,
);

#[tokio::test]
async fn an_agent_post_is_written_once() {
    let Some(pool) = pool().await else { return };
    principal_shadow::enable();
    work_shadow::enable(pool.clone());
    message_work::enable_write();

    let owner = account(&pool, "nr-owner", "human").await;
    let bot = account(&pool, "nr-bot", "agent").await;
    let worker = account(&pool, "nr-worker", "agent").await;
    for a in [&bot, &worker] {
        exec(&pool, "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)", &[a, &owner]).await;
        exec(&pool, "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')", &[a]).await;
    }
    let operator = one(&pool, "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'nr', md5(random()::text)) returning id::text", &[&owner]).await;
    let ch = one(&pool, CHANNEL, &["nr", &owner]).await;
    let root = one(&pool, POST, &[&ch, &owner, "root"]).await;
    let mandate = one(
        &pool,
        "insert into mandate(owner_account_id, channel_id, root_message_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $3::uuid) returning id::text",
        &[&owner, &ch, &root],
    )
    .await;
    exec(&pool, "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')", &[&bot, &root]).await;
    // 그 글로 도는 턴의 임대 — 글에 옮겨질 값이 모두 차 있다.
    exec(&pool, "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, \
              mandate_id, principal_account_id, shadow_principal_id, shadow_principal_branch) \
         values ('nr', $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '30 minutes', $5::uuid, $6::uuid, $6::uuid, 'same')",
        &[&bot, &operator, &root, &ch, &mandate, &owner]).await;

    // 글 행의 UPDATE 를 모두 세는 시험용 트리거.
    for sql in [
        "create table nr_update(message_id uuid not null)",
        "create function nr_count() returns trigger language plpgsql as $$ begin insert into nr_update values (new.id); return null; end $$",
        "create trigger nr_count after update on message for each row execute function nr_count()",
    ] {
        exec(&pool, sql, &[]).await;
    }

    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let who = Account {
        id: bot.clone(),
        handle: "nr-bot".into(),
        display_name: "nr-bot".into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let args =
        json!({ "channelId": ch, "threadRootId": root, "body": "please", "to": ["nr-worker"] });
    let called = answer_call(&st, &who, &args, Some(&root), None, true, true)
        .await
        .expect("answered");
    let args = json!({ "channelId": ch, "threadRootId": root, "body": "done", "checks": ["ran"] });
    let reported = answer_report(&st, &who, &args, Some(&root), None, true)
        .await
        .expect("answered");

    let posts: Vec<(String, String)> = sqlx::query_as(
        "select id::text, body from message where author_id = $1::uuid and kind = 'user' order by seq",
    )
    .bind(&bot)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(posts.len(), 2, "{called}\n{reported}");
    for (id, body) in &posts {
        let got: Stamps = sqlx::query_as(
            "select mandate_id::text, principal_account_id::text, principal_cause_reasons, \
                    shadow_principal_id::text, shadow_principal_branch from message where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            got,
            (
                Some(mandate.clone()),
                Some(owner.clone()),
                Some(vec!["mention".to_owned()]),
                Some(owner.clone()),
                Some("same".to_owned()),
            ),
            "{body}"
        );
        let updates: i64 =
            sqlx::query_scalar("select count(*) from nr_update where message_id = $1::uuid")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(updates, 0, "{body}");
    }
    // 위임 글의 하위 작업은 같은 트랜잭션에서 섰다 — 위 0번이 「작업이 안 서서」가 아니다.
    let works: i64 = sqlx::query_scalar(
        "select count(*) from work where source_message_id = $1::uuid and delegation_id is not null",
    )
    .bind(&posts[0].0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(works, 1, "{called}");
}

/// 한 트랜잭션에서 긴 글의 `meta` 를 고칠 때 따로 저장된 값(TOAST) 줄이 몇 개 늘었나. 본문은 그대로라 늘면 검색 값이다.
async fn stored_again(tx: &mut sqlx::PgConnection, id: &str) -> i64 {
    const N: &str = "select pg_stat_get_xact_tuples_inserted(reltoastrelid) from pg_class where oid = 'message'::regclass";
    let before: i64 = sqlx::query_scalar(N).fetch_one(&mut *tx).await.unwrap();
    sqlx::query("update message set meta = '{\"k\":1}'::jsonb where id = $1::uuid")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let after: i64 = sqlx::query_scalar(N).fetch_one(&mut *tx).await.unwrap();
    after - before
}

#[tokio::test]
async fn editing_another_column_keeps_the_search_value() {
    let Some(pool) = pool().await else { return };
    // BEFORE(2) · UPDATE(16) · 행(1) 트리거가 하나라도 있으면 어떤 칸을 고쳐도 `search` 를 다시 계산한다.
    let bad: Vec<String> = sqlx::query_scalar(
        "select tgname::text from pg_trigger where tgrelid = 'message'::regclass and (tgtype & 19) = 19",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        bad.is_empty(),
        "BEFORE UPDATE row trigger on message: {bad:?}"
    );

    let owner = account(&pool, "nr-search", "human").await;
    let ch = one(&pool, CHANNEL, &["nr-search", &owner]).await;
    let long = one(
        &pool,
        "select string_agg(md5(i::text), ' ') from generate_series(1, 230) i",
        &[],
    )
    .await;
    let id = one(&pool, POST, &[&ch, &owner, &long]).await;

    let mut tx = pool.begin().await.unwrap();
    assert_eq!(stored_again(&mut tx, &id).await, 0);
    tx.rollback().await.unwrap();

    // 대조 — 118 모양으로 되돌리면 검색 값이 다시 저장된다(위 0 이 재는 법 탓이 아니다).
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "create or replace trigger message_cause_insert_only before update of cause_message_id on message \
           for each row execute function message_cause_insert_only()",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(stored_again(&mut tx, &id).await > 0);
    tx.rollback().await.unwrap();

    // 본문을 고치면 검색 값은 따라간다.
    exec(
        &pool,
        "update message set body = 'zebra' where id = $1::uuid",
        &[&id],
    )
    .await;
    let hit: bool = sqlx::query_scalar(
        "select search @@ to_tsquery('simple', 'zebra') from message where id = $1::uuid",
    )
    .bind(&id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(hit);
}

#[tokio::test]
async fn the_cause_column_is_still_set_only_on_insert() {
    let Some(pool) = pool().await else { return };
    let owner = account(&pool, "nr-cause", "human").await;
    let ch = one(&pool, CHANNEL, &["nr-cause", &owner]).await;
    let a = one(&pool, POST, &[&ch, &owner, "a"]).await;
    let b = one(&pool, POST, &[&ch, &owner, "b"]).await;
    let with = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind, cause_message_id) \
         values ($1::uuid, $2::uuid, 'caused', 'user', $3::uuid) returning id::text",
        &[&ch, &owner, &a],
    )
    .await;
    let without = one(&pool, POST, &[&ch, &owner, "plain"]).await;

    const SET: &str =
        "update message set cause_message_id = $2::uuid, body = 'changed' where id = $1::uuid";
    for id in [&with, &without] {
        let err = sqlx::query(SET)
            .bind(id)
            .bind(&b)
            .execute(&pool)
            .await
            .expect_err("the cause was changed");
        assert!(err.to_string().contains("set only on insert"), "{err}");
        // 문장 전체가 되돌아간다.
        let body = one(&pool, "select body from message where id = $1::uuid", &[id]).await;
        assert_ne!(body, "changed");
    }
    // 같은 값은 지나가고, 가리키던 글이 지워지면 빈다.
    exec(
        &pool,
        "update message set cause_message_id = $2::uuid where id = $1::uuid",
        &[&with, &a],
    )
    .await;
    exec(&pool, "delete from message where id = $1::uuid", &[&a]).await;
    let cause: Option<String> =
        sqlx::query_scalar("select cause_message_id::text from message where id = $1::uuid")
            .bind(&with)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(cause, None);
    // 비운 뒤에도 다시 채울 수 없다.
    assert!(
        sqlx::query(SET)
            .bind(&with)
            .bind(&b)
            .execute(&pool)
            .await
            .is_err()
    );
}
