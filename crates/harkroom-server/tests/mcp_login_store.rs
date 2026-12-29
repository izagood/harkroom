//! 서버가 맡는 MCP 로그인의 보관소(303)를 실제 스키마에서 본다: 값은 봉투로만 남고, 갱신해도 앞 토큰이 만료까지 남고, 「줬다」 기록은
//! 임대·글·기기가 지워져도 남는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::mcp_login_store::{
    self as store, HandedTo, Issued, LoginBox, StoreError, Token,
};
use sqlx::{PgConnection, PgPool};

const OPERATOR: &str = "00000000-0000-4000-8000-0000000000d1";
const LEASE: &str = "00000000-0000-4000-8000-0000000000e1";
const OWNER: &str = "00000000-0000-4000-8000-0000000000a1";
const OTHER: &str = "00000000-0000-4000-8000-0000000000a2";
const AGENT: &str = "00000000-0000-4000-8000-0000000000b1";

fn tok(s: &str) -> Token {
    Token::new(s.to_owned()).unwrap()
}

fn issued(n: u32, refresh: bool) -> Issued {
    Issued {
        access: tok(&format!("ACCESS-VALUE-{n}")),
        access_life_sec: Some(3600),
        refresh: refresh.then(|| tok(&format!("REFRESH-VALUE-{n}"))),
        refresh_life_sec: Some(30 * 86400),
    }
}

async fn setup(tag: &str) -> Option<(PgPool, LoginBox)> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("harkroom-mcp-login-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    let b = LoginBox::from_env(&pool).await.unwrap().expect("box");
    std::fs::remove_dir_all(&dir).unwrap();
    Some((pool, b))
}

async fn run(c: &mut PgConnection, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(c)
        .await
        .unwrap();
}

async fn count(c: &mut PgConnection, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from {table}")))
        .fetch_one(c)
        .await
        .unwrap()
}

#[tokio::test]
async fn values_are_stored_sealed_and_bound_to_their_owner() {
    let Some((pool, b)) = setup("sealed").await else {
        return;
    };
    let mut c = pool.acquire().await.unwrap();
    let secret = tok("SECRET-VALUE");
    let l = store::connect(
        &mut c,
        &b,
        OWNER,
        "slack",
        ("cid", Some(&secret)),
        &issued(1, true),
    )
    .await
    .unwrap();
    let dump: String = sqlx::query_scalar(
        "select (select json_agg(l) from mcp_login l)::text || (select json_agg(t) from mcp_login_token t)::text",
    )
    .fetch_one(&mut *c)
    .await
    .unwrap();
    assert!(!dump.contains("VALUE"), "{dump}");
    let access = store::open_token(&mut c, &b, &l.id, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(access.expose(), "ACCESS-VALUE-1");
    let with = store::open_refresh(&mut c, &b, &l.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(with.refresh.expose(), "REFRESH-VALUE-1");
    assert_eq!(with.client_secret.unwrap().expose(), "SECRET-VALUE");

    // 주인 칸만 바꾸면 둘 다 열리지 않는다.
    run(
        &mut c,
        &format!("update mcp_login set owner_account_id = '{OTHER}'; update mcp_login_token set owner_account_id = '{OTHER}'"),
    )
    .await;
    assert!(matches!(
        store::open_token(&mut c, &b, &l.id, 1).await,
        Err(StoreError::Unreadable)
    ));
    assert!(matches!(
        store::open_refresh(&mut c, &b, &l.id).await,
        Err(StoreError::Unreadable)
    ));
}

#[tokio::test]
async fn one_live_login_per_person_and_provider() {
    let Some((pool, b)) = setup("one").await else {
        return;
    };
    let mut c = pool.acquire().await.unwrap();
    let first = store::connect(&mut c, &b, OWNER, "slack", ("cid", None), &issued(1, true))
        .await
        .unwrap();
    assert!(matches!(
        store::connect(&mut c, &b, OWNER, "slack", ("cid", None), &issued(2, true)).await,
        Err(StoreError::AlreadyConnected)
    ));
    assert!(matches!(
        store::connect(&mut c, &b, OWNER, "rcms", ("cid", None), &issued(2, true)).await,
        Err(StoreError::UnknownProvider)
    ));
    assert_eq!(count(&mut c, "mcp_login_token").await, 1);
    store::connect(&mut c, &b, OWNER, "jira", ("cid", None), &issued(3, true))
        .await
        .unwrap();
    store::connect(&mut c, &b, OTHER, "slack", ("cid", None), &issued(4, true))
        .await
        .unwrap();
    assert_eq!(
        store::live(&mut c, OWNER, "slack", true).await.unwrap(),
        Some(first)
    );
}

#[tokio::test]
async fn rotating_keeps_the_previous_access_token_until_it_expires() {
    let Some((pool, b)) = setup("rotate").await else {
        return;
    };
    let mut c = pool.acquire().await.unwrap();
    let l = store::connect(&mut c, &b, OWNER, "slack", ("cid", None), &issued(1, true))
        .await
        .unwrap();
    assert_eq!(
        store::rotate(&mut c, &b, &l.id, 1, &issued(2, true))
            .await
            .unwrap(),
        Some(2)
    );
    // 이미 바뀐 번호로는 먹지 않고, 받은 토큰을 적지도 않는다.
    assert_eq!(
        store::rotate(&mut c, &b, &l.id, 1, &issued(9, true))
            .await
            .unwrap(),
        None
    );
    assert_eq!(store::unexpired(&mut c, &l.id).await.unwrap(), [1, 2]);
    let old = store::open_token(&mut c, &b, &l.id, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.expose(), "ACCESS-VALUE-1");
    // 답에 갱신용이 없으면 앞 것을 그대로 쓴다.
    assert_eq!(
        store::rotate(&mut c, &b, &l.id, 2, &issued(3, false))
            .await
            .unwrap(),
        Some(3)
    );
    let with = store::open_refresh(&mut c, &b, &l.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(with.refresh.expose(), "REFRESH-VALUE-2");

    // 만료된 것만 지운다.
    run(
        &mut c,
        "update mcp_login_token set expires_at = now() - interval '1 hour' where no = 1",
    )
    .await;
    assert!(
        store::open_token(&mut c, &b, &l.id, 1)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(store::prune(&mut c).await.unwrap(), 1);
    assert_eq!(store::unexpired(&mut c, &l.id).await.unwrap(), [2, 3]);
    // 끝난 연결은 갱신되지 않지만, 남은 토큰은 취소할 수 있게 열린다.
    run(
        &mut c,
        "update mcp_login set state = 'ended', ended_at = now()",
    )
    .await;
    assert_eq!(
        store::rotate(&mut c, &b, &l.id, 3, &issued(4, true))
            .await
            .unwrap(),
        None
    );
    assert!(
        store::open_refresh(&mut c, &b, &l.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store::open_token(&mut c, &b, &l.id, 3)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn the_handed_record_outlives_the_lease_the_message_and_the_channel() {
    let Some((pool, b)) = setup("handed").await else {
        return;
    };
    let mut c = pool.acquire().await.unwrap();
    // 실제 임대 한 줄: 사람·에이전트·기기·채널·글.
    run(
        &mut c,
        &format!(
            "insert into account(id, handle, display_name, kind, login_id) values ('{OWNER}', 'o', 'O', 'human', 'o'); \
             insert into account(id, handle, display_name, kind) values ('{AGENT}', 'a', 'A', 'agent'); \
             insert into operator(id, owner_account_id, name, token_hash) values ('{OPERATOR}', '{OWNER}', 'dev', 'h'); \
             insert into channel(id, name, kind) values ('00000000-0000-4000-8000-0000000000c1', 'c', 'standard'); \
             insert into message(id, channel_id, author_id, body, kind) values \
               ('00000000-0000-4000-8000-0000000000f1', '00000000-0000-4000-8000-0000000000c1', '{OWNER}', 'x', 'user'); \
             insert into secret_turn_lease(id, token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
               values ('{LEASE}', 'h', '{AGENT}', '{OPERATOR}', '00000000-0000-4000-8000-0000000000f1', \
                       '00000000-0000-4000-8000-0000000000c1', '00000000-0000-4000-8000-0000000000f1', now() + interval '1 hour')"
        ),
    )
    .await;
    let l = store::connect(&mut c, &b, OWNER, "slack", ("cid", None), &issued(1, true))
        .await
        .unwrap();
    let to = HandedTo {
        operator_id: OPERATOR,
        lease_id: LEASE,
        agent_id: AGENT,
    };
    assert!(store::note_handed(&mut c, &l.id, 1, to).await.unwrap());
    assert!(store::note_handed(&mut c, &l.id, 1, to).await.unwrap());
    // 같은 임대라도 다른 기기면 적히지 않는다. 없는 토큰도 같다.
    let elsewhere = HandedTo {
        operator_id: OTHER,
        ..to
    };
    assert!(
        !store::note_handed(&mut c, &l.id, 1, elsewhere)
            .await
            .unwrap()
    );
    assert!(!store::note_handed(&mut c, &l.id, 2, to).await.unwrap());
    assert_eq!(count(&mut c, "mcp_login_handed").await, 1);

    run(
        &mut c,
        "delete from message; delete from channel; delete from operator",
    )
    .await;
    assert_eq!(count(&mut c, "secret_turn_lease").await, 0);
    store::prune(&mut c).await.unwrap();
    assert_eq!(
        store::handed_to_device(&mut c, OPERATOR).await.unwrap(),
        [(l.id.clone(), 1)]
    );

    run(
        &mut c,
        "update mcp_login_token set expires_at = now() - interval '1 hour'; update mcp_login_handed set expires_at = now() - interval '1 hour'",
    )
    .await;
    assert!(!store::note_handed(&mut c, &l.id, 1, to).await.unwrap());
    store::prune(&mut c).await.unwrap();
    assert_eq!(count(&mut c, "mcp_login_handed").await, 0);
}
