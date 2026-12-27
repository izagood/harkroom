//! `message.read` 의 선택 거르기(TC2+CL-7, [`ListFilter`])가 실제 Postgres 에서 맞는 글만 남기는지 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 의 `scripts/db-tests.sh` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
//!
//! 한 스레드에 사람 글·에이전트 글·시스템 줄·진행 줄·목적 다시 알림 줄(kind user + meta.kind wake)·칸 표지(human·work·없음)·
//! 계획 단계에 묶인 글(계획 links 의 message·card, 그 단계로 넘긴 위임 글, 그 위임을 닫은 글)을 깔고 칸마다 걸러 본다.
use harkroom_server::core::msg_list::{ListFilter, rows_for_mcp};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let db = PgPool::connect(&url).await.unwrap();
    // 읽기 SQL 은 칸 빈 글(null)을 아직 견딘다(`coalesce(lane, …)`·`unset`). 그 갈래를 보려고 N3(마이그레이션 242) 앞 스키마로 돌린다.
    sqlx::query(
        "alter table message alter column lane drop not null, alter column lane drop default",
    )
    .execute(&db)
    .await
    .unwrap();
    Some(db)
}

fn tag() -> String {
    static N: AtomicUsize = AtomicUsize::new(0);
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}{}{}",
        std::process::id(),
        ns % 1_000_000_000,
        N.fetch_add(1, Ordering::SeqCst)
    )
}

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 글 한 줄 — `root` 가 없으면 스레드 머리.
#[allow(clippy::too_many_arguments)]
async fn msg(
    pool: &PgPool,
    channel: &str,
    root: Option<&str>,
    author: &str,
    body: &str,
    kind: &str,
    meta: Value,
    lane: Option<&str>,
) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, lane) \
         values ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7) returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(author)
    .bind(body)
    .bind(kind)
    .bind(meta)
    .bind(lane)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 거른 결과의 본문 모음(머리 글 포함 여부도 그대로 본다).
async fn bodies(
    pool: &PgPool,
    channel: &str,
    root: Option<&str>,
    f: ListFilter,
) -> BTreeSet<String> {
    rows_for_mcp(pool, channel, None, None, root.map(str::to_owned), None, &f)
        .await
        .unwrap()
        .into_iter()
        .map(|r| {
            let v: Value = serde_json::from_str(&r).unwrap();
            v["body"].as_str().unwrap().to_owned()
        })
        .collect()
}

fn set(xs: &[&str]) -> BTreeSet<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

#[tokio::test]
async fn list_filters_keep_only_matching_rows() {
    let Some(pool) = pool().await else { return };
    let t = tag();
    let human = account(&pool, &format!("lf-h-{t}"), "human").await;
    let agent = account(&pool, &format!("lf-a-{t}"), "agent").await;
    let other = account(&pool, &format!("lf-b-{t}"), "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("lf-c-{t}"))
    .fetch_one(&pool)
    .await
    .unwrap();

    let root = msg(
        &pool,
        &channel,
        None,
        &human,
        "root",
        "user",
        json!({}),
        Some("human"),
    )
    .await;
    let r = Some(root.as_str());
    msg(
        &pool,
        &channel,
        r,
        &human,
        "h-say",
        "user",
        json!({}),
        Some("human"),
    )
    .await;
    msg(&pool, &channel, r, &agent, "a-say", "user", json!({}), None).await;
    msg(
        &pool,
        &channel,
        r,
        &human,
        "sys",
        "system",
        json!({"kind": "merge"}),
        Some("work"),
    )
    .await;
    msg(
        &pool,
        &channel,
        r,
        &agent,
        "prog",
        "progress",
        json!({}),
        Some("work"),
    )
    .await;
    msg(
        &pool,
        &channel,
        r,
        &agent,
        "wake",
        "user",
        json!({"kind": "wake"}),
        None,
    )
    .await;
    let card = msg(
        &pool,
        &channel,
        r,
        &agent,
        "card",
        "user",
        json!({"kind": "ask"}),
        Some("human"),
    )
    .await;
    let linked = msg(
        &pool,
        &channel,
        r,
        &agent,
        "linked",
        "user",
        json!({}),
        Some("work"),
    )
    .await;
    let deleg = msg(
        &pool,
        &channel,
        r,
        &agent,
        "deleg",
        "user",
        json!({"kind": "delegation"}),
        Some("work"),
    )
    .await;
    let closed = msg(
        &pool,
        &channel,
        r,
        &other,
        "closed",
        "user",
        json!({"kind": "report"}),
        Some("work"),
    )
    .await;
    // 다른 단계로 넘긴 위임 — s7 거르기에 걸리면 안 된다.
    let deleg9 = msg(
        &pool,
        &channel,
        r,
        &agent,
        "deleg9",
        "user",
        json!({"kind": "delegation"}),
        Some("work"),
    )
    .await;
    // 다른 스레드 — 스레드 거르기 밖.
    let root2 = msg(
        &pool,
        &channel,
        None,
        &human,
        "root2",
        "user",
        json!({}),
        None,
    )
    .await;
    msg(
        &pool,
        &channel,
        Some(&root2),
        &human,
        "other-thread",
        "user",
        json!({}),
        None,
    )
    .await;

    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3)",
    )
    .bind(&root)
    .bind(&channel)
    .bind(json!({"goal": "g", "groups": [], "steps": [
        {"id": "s7", "title": "t", "links": [
            {"kind": "card", "messageId": card},
            {"kind": "message", "id": linked},
            {"kind": "pr", "repo": "o/r", "number": 1}
        ]},
        {"id": "s9", "title": "u", "links": []}
    ]}))
    .execute(&pool)
    .await
    .unwrap();
    for (m, step) in [(&deleg, "s7"), (&deleg9, "s9")] {
        let d: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5) returning id::text",
        )
        .bind(m)
        .bind(&agent)
        .bind(&channel)
        .bind(&root)
        .bind(step)
        .fetch_one(&pool)
        .await
        .unwrap();
        let by = if step == "s7" {
            Some(closed.clone())
        } else {
            None
        };
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_by_message_id, closed_at) \
             values ($1::uuid, $2::uuid, case when $3::uuid is null then null else 'done' end, $3::uuid, \
                     case when $3::uuid is null then null else now() end)",
        )
        .bind(&d)
        .bind(&other)
        .bind(by)
        .execute(&pool)
        .await
        .unwrap();
    }

    let all = set(&[
        "root", "h-say", "a-say", "sys", "prog", "wake", "card", "linked", "deleg", "closed",
        "deleg9",
    ]);
    // 거르기 없음 = 옛 갈래 그대로.
    assert_eq!(bodies(&pool, &channel, r, ListFilter::default()).await, all);

    // 작성자 종류 — 사람이 일으킨 시스템 줄도 걸린다(문서의 약속), kinds 를 더하면 사람이 쓴 글만.
    let human_only = ListFilter {
        author_kind: Some("human".into()),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, human_only.clone()).await,
        set(&["root", "h-say", "sys"])
    );
    let human_user = ListFilter {
        kinds: Some(vec!["user".into()]),
        ..human_only
    };
    assert_eq!(
        bodies(&pool, &channel, r, human_user).await,
        set(&["root", "h-say"])
    );
    let agents = ListFilter {
        author_kind: Some("agent".into()),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, agents).await,
        set(&[
            "a-say", "prog", "wake", "card", "linked", "deleg", "closed", "deleg9"
        ])
    );

    // kind · meta.kind · 목적 다시 알림 빼기.
    let prog = ListFilter {
        kinds: Some(vec!["progress".into(), "system".into()]),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, prog).await,
        set(&["sys", "prog"])
    );
    let meta = ListFilter {
        meta_kinds: Some(vec!["delegation".into()]),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, meta).await,
        set(&["deleg", "deleg9"])
    );
    let no_wake = ListFilter {
        exclude_meta_kinds: Some(vec!["wake".into()]),
        ..Default::default()
    };
    let mut want = all.clone();
    want.remove("wake");
    assert_eq!(bodies(&pool, &channel, r, no_wake).await, want);

    // 칸 표지 — 표지 없는 글은 `unset` 을 적을 때만.
    let lane_h = ListFilter {
        lanes: Some(vec!["human".into()]),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, lane_h).await,
        set(&["root", "h-say", "card"])
    );
    let lane_hu = ListFilter {
        lanes: Some(vec!["human".into(), "unset".into()]),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, lane_hu).await,
        set(&["root", "h-say", "card", "a-say", "wake"])
    );

    // 계획 단계 — links 의 card·message, 그 단계 위임 글, 그 위임을 닫은 글. 다른 단계 위임은 빠진다.
    let s7 = ListFilter {
        plan_step: Some("s7".into()),
        ..Default::default()
    };
    assert_eq!(
        bodies(&pool, &channel, r, s7.clone()).await,
        set(&["card", "linked", "deleg", "closed"])
    );
    let s9 = ListFilter {
        plan_step: Some("s9".into()),
        ..Default::default()
    };
    assert_eq!(bodies(&pool, &channel, r, s9).await, set(&["deleg9"]));
    let none = ListFilter {
        plan_step: Some("s8".into()),
        ..Default::default()
    };
    assert!(bodies(&pool, &channel, r, none).await.is_empty());
    // 같은 단계 id 라도 다른 스레드의 계획·위임은 안 걸린다.
    assert!(
        bodies(&pool, &channel, Some(&root2), s7.clone())
            .await
            .is_empty()
    );

    // 칸끼리는 「그리고」.
    let both = ListFilter {
        author_kind: Some("agent".into()),
        lanes: Some(vec!["human".into()]),
        ..s7
    };
    assert_eq!(bodies(&pool, &channel, r, both).await, set(&["card"]));

    // 채널 갈래(스레드 없음) — 옛 since 갈래에 조건만 더한다.
    let ch_h = ListFilter {
        author_kind: Some("human".into()),
        lanes: Some(vec!["unset".into()]),
        ..Default::default()
    };
    let got = bodies(&pool, &channel, None, ch_h).await;
    assert!(got.contains("root2"), "{got:?}");
    assert!(!got.contains("root"), "{got:?}");
}
