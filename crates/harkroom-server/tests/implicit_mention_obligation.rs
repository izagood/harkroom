//! FX3b — 암묵 위임 판정은 **기록만** 한다. 에이전트가 의무 없이 에이전트를 부른 글마다 판정 한 줄(`mode = 'shadow'`)이 서고
//! 의무 행(`team_delegation`)은 서지 않는다 — 답할 의무는 `agent.call` 에만 있다. 판정(open·reply·existing)은 그대로다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::implicit_delegation::{Post, record};
use sqlx::PgPool;

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn message(pool: &PgPool, channel: &str, author: &str, root: Option<&str>) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
    )
    .bind(channel)
    .bind(author)
    .bind(root)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 이 스레드의 의무 행 수.
async fn obligations(pool: &PgPool, root: &str) -> i64 {
    sqlx::query_scalar("select count(*) from team_delegation where thread_root_id = $1::uuid")
        .bind(root)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 이 스레드의 판정 기록 — (판정, 모드, 의무를 세웠나).
async fn verdicts(pool: &PgPool, root: &str) -> Vec<(String, String, bool)> {
    sqlx::query_as(
        "select verdict, mode, delegation_id is not null from delegation_implicit_log \
          where thread_root_id = $1::uuid order by created_at, id",
    )
    .bind(root)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn agent_call_without_obligation_is_only_logged() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = account(&pool, "im-alice", "human").await;
    let me = account(&pool, "im-me", "agent").await;
    let mate = account(&pool, "im-mate", "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('im-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    let body = format!("<@{mate}> 이거 봐 줄래?");
    // 한 번의 부름 — `from` 이 `to` 를 부른 글 하나를 놓고 판정을 돌린다. 돌려주는 것은 스레드.
    let run = |from: String, to: Vec<String>, root: Option<String>| {
        let (pool, alice, channel, body) = (&pool, &alice, &channel, &body);
        async move {
            let root = match root {
                Some(r) => r,
                None => message(pool, channel, alice, None).await,
            };
            let msg = message(pool, channel, &from, Some(&root)).await;
            let called: Vec<&String> = to.iter().collect();
            let mut conn = pool.acquire().await.unwrap();
            record(
                &mut conn,
                &Post {
                    message_id: &msg,
                    channel_id: channel,
                    thread_root_id: &root,
                    author_id: &from,
                    normalized_body: body,
                },
                &called,
            )
            .await
            .unwrap();
            root
        }
    };

    // 사람만 부른 글 — 판정할 에이전트가 없다.
    let root = run(me.clone(), vec![alice.clone()], None).await;
    assert!(verdicts(&pool, &root).await.is_empty());
    assert_eq!(obligations(&pool, &root).await, 0);

    // 에이전트를 부른 글 — 판정 기록 한 줄뿐. 사람 몫은 적지 않고 의무는 서지 않는다.
    let root = run(me.clone(), vec![mate.clone(), alice.clone()], None).await;
    assert_eq!(
        verdicts(&pool, &root).await,
        [("open".to_owned(), "shadow".to_owned(), false)]
    );
    assert_eq!(obligations(&pool, &root).await, 0);

    // 판정은 그대로다 — 답 방향(담당이 넘긴 쪽을 부름)은 reply, 같은 방향으로 다시 부르면 existing.
    run(mate.clone(), vec![me.clone()], Some(root.clone())).await;
    run(me.clone(), vec![mate.clone()], Some(root.clone())).await;
    let v = verdicts(&pool, &root).await;
    assert_eq!(v.len(), 3);
    assert_eq!((v[1].0.as_str(), v[2].0.as_str()), ("reply", "existing"));
    assert!(v.iter().all(|r| r.1 == "shadow" && !r.2));
    assert_eq!(obligations(&pool, &root).await, 0);
}
