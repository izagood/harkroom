//! CL-9 N4 — 스레드 두 피드(`lane=human` 채팅 · `lane=work` 작업 로그)를 실제 Postgres 로 본다(`msg_list::thread_feed_rows`).
//! 채팅 피드: 머리 + `human` + 칸 빈 옛 글(규칙 4). 작업 로그 피드: 머리 + `work` 만, 글마다 어느 일의 글인지(`work`) —
//! N5 부터 글에 적힌 `message.work_id`(240)를 읽는다(추론하지 않는다).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::msg_list::{FeedLane, thread_feed_rows};
use serde_json::Value;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn say(
    pool: &PgPool,
    ch: &str,
    root: Option<&str>,
    author: &str,
    body: &str,
    lane: Option<&str>,
) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, lane) \
         values ($1::uuid, $2::uuid, $3::uuid, $4, 'user', '{}'::jsonb, $5) returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .bind(body)
    .bind(lane)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn bodies(rows: &[String]) -> Vec<(String, Value)> {
    rows.iter()
        .map(|r| {
            let v: Value = serde_json::from_str(r).unwrap();
            (
                v["body"].as_str().unwrap().to_string(),
                v.get("work").cloned().unwrap_or(Value::String("-".into())),
            )
        })
        .collect()
}

#[tokio::test]
async fn thread_splits_into_chat_and_work_feeds() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    // 읽기 SQL 은 칸 빈 글(null)을 아직 견딘다(`coalesce(lane, …)`·`unset`). 그 갈래를 보려고 N3(마이그레이션 242) 앞 스키마로 돌린다.
    sqlx::query(
        "alter table message alter column lane drop not null, alter column lane drop default",
    )
    .execute(&db)
    .await
    .unwrap();
    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "n4_person").await;
    let lead = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "n4_lead",
    )
    .await;
    let worker = one(
        &db,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        "n4_worker",
    )
    .await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "thread-feeds-n4",
    )
    .await;

    let root = say(&db, &ch, None, &person, "root", Some("human")).await;
    let _old = say(&db, &ch, Some(&root), &lead, "old-null", None).await;
    let deleg = say(&db, &ch, Some(&root), &lead, "delegation", Some("work")).await;
    let d: String = sqlx::query_scalar(
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, plan_step_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate', 's7') returning id::text",
    )
    .bind(&deleg)
    .bind(&lead)
    .bind(&ch)
    .bind(&root)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&d)
        .bind(&worker)
        .execute(&db)
        .await
        .unwrap();
    let progress = say(&db, &ch, Some(&root), &worker, "worker-log", Some("work")).await;
    let _ask = say(&db, &ch, Some(&root), &lead, "to-person", Some("human")).await;
    let _stray = say(&db, &ch, Some(&root), &lead, "stray-work", Some("work")).await;
    // N5 — 위임 하위 작업 한 줄과, 위임 글·담당 글에 적힌 `work_id`. 「stray-work」 는 일에 안 붙었다(null).
    let child: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         select n.id, n.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from n returning id::text",
    )
    .bind(&ch)
    .bind(&root)
    .bind(&worker)
    .bind(&d)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query("update message set work_id = $1::uuid where id = any($2::uuid[])")
        .bind(&child)
        .bind(vec![deleg.clone(), progress.clone()])
        .execute(&db)
        .await
        .unwrap();

    let chat = bodies(
        &thread_feed_rows(&db, &ch, &root, FeedLane::Chat)
            .await
            .unwrap(),
    );
    let chat_bodies: Vec<&str> = chat.iter().map(|(b, _)| b.as_str()).collect();
    assert_eq!(chat_bodies, ["root", "old-null", "to-person"]);
    // 채팅 피드는 `work` 칸을 붙이지 않는다.
    assert!(chat.iter().all(|(_, w)| w == "-"));

    let work = bodies(
        &thread_feed_rows(&db, &ch, &root, FeedLane::Work)
            .await
            .unwrap(),
    );
    let got: Vec<(&str, Value)> = work.iter().map(|(b, w)| (b.as_str(), w.clone())).collect();
    let step = serde_json::json!({"id": child, "delegationId": d, "planStepId": "s7"});
    assert_eq!(
        got,
        [
            ("root", Value::String("-".into())),
            ("delegation", step.clone()),
            ("worker-log", step),
            // 일에 안 붙은 work 글(`work_id` 빔) — null.
            ("stray-work", Value::Null),
        ]
    );
}
