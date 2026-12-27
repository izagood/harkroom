//! 한도 대기의 지난 시각 물러서기(`HARKROOM_QUOTA_WAIT_BACKOFF=on`, `HARKROOM_QUOTA_WAIT=on` 위에서)를 실제 스키마에서 본다.
//! 풀리는 때가 이미 지난 실패는 그 스레드의 최근 같은 줄 수만큼 벌려 깨운다(1분 → 2분). 앞날의 시각은 닿지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use serde_json::json;
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

/// 새 스레드 머리.
async fn thread(pool: &PgPool, channel: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(channel)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 그 스레드에서 그 에이전트가 세운 한도 대기 줄 — (몇 번째 지난 시각 줄인가, 줄이 선 때부터 깨울 때까지 초), 선 차례로.
async fn lines(pool: &PgPool, root: &str, agent: &str) -> Vec<(Option<i64>, f64)> {
    sqlx::query_as(
        "select (m.meta->'wake'->>'quotaRetry')::bigint, \
                extract(epoch from ((m.meta->'wake'->>'wakeAt')::timestamptz - m.created_at))::float8 \
           from message m where m.thread_root_id = $1::uuid and m.author_id = $2::uuid \
            and m.meta->'wake' ? 'quotaWait' order by m.seq",
    )
    .bind(root)
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// 걸린 예약을 터진 것으로 — 깨어난 턴이 다시 실패하는 자리를 만든다.
async fn fire(pool: &PgPool, agent: &str) {
    sqlx::query(
        "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
    )
    .bind(agent)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_past_release_time_waits_longer_each_time() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_QUOTA_WAIT", "on");
        std::env::set_var("HARKROOM_QUOTA_WAIT_BACKOFF", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "qwb-alice", "human").await;
    let mate = agent(&pool, "qwb-mate", &alice).await;
    let open: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('qwb-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let m = mate.id.as_str();
    let fail = |root: &str, until: &str| json!({ "channelId": open, "threadRootId": root, "body": "한도", "retryable": true, "waitUntil": until });
    let near = |got: f64, want: f64| (got - want).abs() < 5.0;

    // ① 지난 시각을 실은 실패 세 번(사이에 예약이 터진다) — 1분, 2분, 4분 뒤로 벌어진다.
    let r1 = thread(&pool, &open, &alice.id).await;
    for _ in 0..3 {
        answer_fail(
            &st,
            &mate,
            &fail(&r1, "2020-01-01T00:00:00+09:00"),
            None,
            None,
            true,
        )
        .await
        .expect("failure post");
        fire(&pool, m).await;
    }
    let got = lines(&pool, &r1, m).await;
    assert_eq!(
        got.iter().map(|l| l.0).collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3)]
    );
    for (line, want) in got.iter().zip([60.0, 120.0, 240.0]) {
        assert!(near(line.1, want), "{got:?}");
    }

    // ② 앞날의 시각은 닿지 않는다 — 표지가 없고 그 시각에 깨운다. 다른 스레드의 줄 수는 이 스레드와 섞이지 않는다.
    let r2 = thread(&pool, &open, &alice.id).await;
    answer_fail(
        &st,
        &mate,
        &fail(&r2, "2999-01-01T00:00:00+09:00"),
        None,
        None,
        true,
    )
    .await
    .expect("failure post");
    fire(&pool, m).await;
    answer_fail(
        &st,
        &mate,
        &fail(&r2, "2020-01-01T00:00:00+09:00"),
        None,
        None,
        true,
    )
    .await
    .expect("failure post");
    let got = lines(&pool, &r2, m).await;
    assert_eq!(got[0].0, None);
    // 너무 먼 시각은 하루로 잘린다(지금 길 그대로).
    assert!(near(got[0].1, 86_400.0), "{got:?}");
    assert_eq!(got[1].0, Some(1));
    assert!(near(got[1].1, 60.0), "{got:?}");
}
