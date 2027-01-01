//! FX3b(C2) — 에이전트가 글자로 적은 집합(`@group`)·`@channel` 은 에이전트를 깨우지 않는다. 받는 사람을 펼치는 곳
//! (`core::mention_fanout::fan_out_mention`)에서 에이전트만 빠지고 사람은 그대로 받는지 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::invoke_gate::Via;
use harkroom_server::core::mention_fanout::{Post, fan_out_mention};
use sqlx::PgPool;
use std::collections::HashSet;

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

/// 글 하나를 놓고 펼친다 — 돌려주는 것은 그 글의 호출함을 받은 계정들.
async fn fan(
    pool: &PgPool,
    channel: &str,
    author: &str,
    candidates: Option<&[String]>,
    via: Via,
    skip_agents: bool,
) -> HashSet<String> {
    let msg: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
    )
    .bind(channel)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let mut notified = HashSet::new();
    fan_out_mention(
        &mut conn,
        &Post {
            channel_id: channel,
            author_id: author,
            calls_as: None,
            message_id: &msg,
            stamp: &harkroom_server::core::wake_origin::Stamp::unknown(
                harkroom_server::core::wake_origin::WakeOrigin::HumanPost,
            ),
            told: &[],
        },
        candidates,
        &mut notified,
        "mention",
        None,
        via,
        skip_agents,
    )
    .await
    .unwrap();
    let rows: Vec<String> =
        sqlx::query_scalar(
            "select account_id::text from inbox where message_id = $1::uuid \
             union select account_id::text from wake where message_id = $1::uuid and state <> 'canceled'",
        )
            .bind(&msg)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(rows.iter().cloned().collect::<HashSet<_>>(), notified);
    notified
}

#[tokio::test]
async fn agent_text_group_and_channel_skip_agents_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = account(&pool, "tf-alice", "human").await;
    let bob = account(&pool, "tf-bob", "human").await;
    let me = account(&pool, "tf-me", "agent").await;
    // 설정 행이 없는 에이전트는 호출 범위가 `community` 다 — 집합·`@channel` 로도 불리던 에이전트.
    let mate = account(&pool, "tf-mate", "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('tf-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    let group = vec![bob.clone(), mate.clone()];

    for (candidates, via) in [
        (None, Via::ChannelAll),
        (Some(group.as_slice()), Via::Group),
    ] {
        // 사람 글·도구 호출(빼지 않음) — 에이전트도 받는다.
        let got = fan(&pool, &channel, &me, candidates, via, false).await;
        assert!(got.contains(&bob) && got.contains(&mate), "{via:?}");
        // 에이전트가 글자로 적은 글 — 에이전트만 빠진다.
        let got = fan(&pool, &channel, &me, candidates, via, true).await;
        assert!(got.contains(&bob), "{via:?}");
        assert!(!got.contains(&mate), "{via:?}");
        assert!(!got.contains(&me), "{via:?}");
    }
}
