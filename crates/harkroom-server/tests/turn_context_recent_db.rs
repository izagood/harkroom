//! EC9 최근 창(`turn_context_recent::read_window`)을 실제 Postgres 로 본다 — 채팅 줄기는 사람 칸의 에이전트 일반 글만,
//! 내 일 로그는 작업 칸의 내 일반 글만 세고, 진행·예약·시스템 줄·사람 글·남의 작업 로그는 창도 생략 수도 차지하지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::core::turn_context_recent::{RECENT_CHAT_N, read_window};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

const POST: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, lane) \
     values ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6) returning id::text";

#[tokio::test]
async fn window_counts_plain_posts_per_stream() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ('ec9_h', 'ec9_h', 'human', 'ec9_h') returning id::text",
        &[],
    )
    .await;
    let me = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('ec9_me', 'ec9_me', 'agent') returning id::text",
        &[],
    )
    .await;
    let other = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('ec9_lead', 'ec9_lead', 'agent') returning id::text",
        &[],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('ec9-recent', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    // 채팅 줄기: 에이전트 일반 글 N+3개(창은 N, 생략 3).
    let extra = 3;
    for i in 0..(RECENT_CHAT_N + extra) {
        let who = if i % 2 == 0 { &other } else { &me };
        let body = format!("chat {i}");
        one(&pool, POST, &[&ch, who, &body, "user", &root, "human"]).await;
    }
    // 세지 않는 것: 사람 글 · 진행·예약·시스템 줄 · 남의 작업 로그.
    one(
        &pool,
        POST,
        &[&ch, &human, "사람 글", "user", &root, "human"],
    )
    .await;
    for kind in ["progress", "wake", "system"] {
        one(&pool, POST, &[&ch, &me, "noise", kind, &root, "work"]).await;
        one(&pool, POST, &[&ch, &other, "noise", kind, &root, "human"]).await;
    }
    one(
        &pool,
        POST,
        &[&ch, &other, "남의 로그", "user", &root, "work"],
    )
    .await;
    // 내 일 로그 2개.
    let w1 = one(&pool, POST, &[&ch, &me, "log 1", "user", &root, "work"]).await;
    let w2 = one(&pool, POST, &[&ch, &me, "log 2", "user", &root, "work"]).await;

    let w = read_window(&pool, &me, &root).await.unwrap();
    assert_eq!(w.chat_total, RECENT_CHAT_N + extra);
    assert_eq!(w.chat.len() as i64, RECENT_CHAT_N);
    // 오래된 것부터 차례로, 가장 최근 글이 끝.
    assert_eq!(
        w.chat.last().unwrap().body,
        format!("chat {}", RECENT_CHAT_N + extra - 1)
    );
    assert!(w.chat.windows(2).all(|p| p[0].seq < p[1].seq));
    assert!(w.chat.iter().all(|r| r.body.starts_with("chat ")));
    assert_eq!(w.work_total, 2);
    let ids: Vec<&str> = w.work.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec![w1.as_str(), w2.as_str()]);
    assert_eq!(w.work[0].handle, "ec9_me");
    assert_eq!((w.fail_total, w.chat_dups), (0, 0));
    assert!(w.fail_last.is_none());

    // C1 — 실패 줄은 채팅 칸·생략 수를 차지하지 않고, 되풀이된 같은 글은 가장 새 것만 남는다.
    const FAIL: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, lane, meta) \
         values ($1::uuid, $2::uuid, $3, 'user', $4::uuid, 'human', '{\"kind\":\"failure\"}'::jsonb) returning id::text";
    one(&pool, FAIL, &[&ch, &other, "막힘 1", &root]).await;
    for _ in 0..3 {
        one(
            &pool,
            POST,
            &[&ch, &other, "같은 보고", "user", &root, "human"],
        )
        .await;
    }
    let w = read_window(&pool, &me, &root).await.unwrap();
    assert_eq!(w.chat_total, RECENT_CHAT_N + extra + 3);
    assert_eq!(w.chat.len() as i64, RECENT_CHAT_N);
    assert_eq!(w.chat_dups, 2);
    assert_eq!(w.chat.iter().filter(|r| r.body == "같은 보고").count(), 1);
    assert!(w.chat.iter().all(|r| !r.body.starts_with("막힘")));
    assert_eq!(w.fail_total, 1);
    // 실패 뒤에 답이 섰으니 실패 줄은 싣지 않는다.
    assert!(w.fail_last.is_none());
    let last = one(&pool, FAIL, &[&ch, &me, "막힘 2", &root]).await;
    let w = read_window(&pool, &me, &root).await.unwrap();
    assert_eq!(w.fail_total, 2);
    assert_eq!(w.fail_last.map(|r| r.id), Some(last));

    // 외부 봇 글 표지는 `meta.external` 이 참(`true`)인 글에만 선다.
    const META: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, lane, meta) \
         values ($1::uuid, $2::uuid, $3, 'user', $4::uuid, 'human', $5::jsonb) returning id::text";
    for (body, meta) in [
        ("ext true", r#"{"external":true}"#),
        ("ext false", r#"{"external":false}"#),
        ("ext string", r#"{"external":"true"}"#),
        ("ext null", r#"{"external":null}"#),
        ("ext none", "{}"),
    ] {
        one(&pool, META, &[&ch, &other, body, &root, meta]).await;
    }
    let w = read_window(&pool, &me, &root).await.unwrap();
    let marked: Vec<&str> = w
        .chat
        .iter()
        .chain(&w.work)
        .filter(|r| r.external)
        .map(|r| r.body.as_str())
        .collect();
    assert_eq!(marked, vec!["ext true"]);
    assert_eq!(
        w.chat.iter().filter(|r| r.body.starts_with("ext ")).count(),
        5
    );
}
