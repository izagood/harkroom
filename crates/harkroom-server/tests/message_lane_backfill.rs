//! CL-9 N2 — 옛 글 이관(마이그레이션 241 `message_lane_backfill()`)을 실제 스키마에서 본다.
//! 칸이 빈 글이 N1 과 같은 4줄 규칙으로 갈리고(열린 위임은 그 글을 쓴 때로 본다), 작업 로그 칸 에이전트 글에 그 스레드의 일이 붙고,
//! 사람 칸 답글 수가 다시 세어지고, 다른 스레드의 위임·일은 섞이지 않고, 칸이 있던 글은 건드리지 않고, 되풀이하면 0 이고,
//! 기록 표로 원래 값(null)으로 되돌릴 수 있는지. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, bind: &str) -> String {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 칸 없이(옛 글처럼) 글을 넣는다.
#[allow(clippy::too_many_arguments)]
async fn say(
    pool: &PgPool,
    ch: &str,
    root: Option<&str>,
    author: &str,
    kind: &str,
    body: &str,
    meta: Value,
    cause: Option<&str>,
) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, cause_message_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6::jsonb, $7::uuid) returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .bind(body)
    .bind(kind)
    .bind(meta.to_string())
    .bind(cause)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn lane_of(pool: &PgPool, id: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as("select lane, work_id::text from message where id = $1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn rule_of(pool: &PgPool, id: &str) -> Option<String> {
    sqlx::query_scalar("select rule from message_lane_backfill where message_id = $1::uuid")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
        .flatten()
}

async fn work(pool: &PgPool, ch: &str, root: &str, who: &str, deleg: Option<&str>) -> String {
    sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work(id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         select n.id, n.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid from n returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(who)
    .bind(deleg)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn old_posts_get_the_four_rule_lane_their_work_and_a_recount() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    // N3(마이그레이션 242) 앞의 스키마로 돌린다 — 칸이 빈 옛 글을 만들고 null 로 되돌려 보려면 NOT NULL·기본값이 없어야 한다.
    sqlx::query(
        "alter table message alter column lane drop not null, alter column lane drop default",
    )
    .execute(&db)
    .await
    .unwrap();
    let person = one(&db, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", "bf_person").await;
    let agent = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead = one(&db, agent, "bf_lead").await;
    let worker = one(&db, agent, "bf_worker").await;
    let ch = one(
        &db,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        "lane-backfill",
    )
    .await;

    // 스레드 A: 사람 요청 → 관리자가 담당에게 위임(열림) → 담당의 일.
    let root = say(&db, &ch, None, &person, "user", "do it", json!({}), None).await;
    let deleg = say(
        &db,
        &ch,
        Some(&root),
        &lead,
        "user",
        "go",
        json!({"kind": "delegation"}),
        Some(&root),
    )
    .await;
    let d: String = sqlx::query_scalar(
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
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
    let child = work(&db, &ch, &root, &worker, Some(&d)).await;
    let lead_work = work(&db, &ch, &root, &lead, None).await;
    // 담당의 더 새 자기 일 — 위임 하위 작업이 먼저라 담당 글은 이것에 붙지 않는다.
    let _worker_own = work(&db, &ch, &root, &worker, None).await;

    // 스레드 B(같은 채널): 담당에게 열린 위임이 없다. A 의 위임·일이 넘어오면 안 된다.
    let root_b = say(&db, &ch, None, &person, "user", "other", json!({}), None).await;

    let card = |to: &str, by: Option<&str>| json!({"kind": "ask", "ask": {"options": [], "to": {"kind": to}, "answeredBy": by}});
    let s = |root: &str, who: &str, kind: &str, body: &str, meta: Value, cause: Option<&str>| {
        let (db, ch, root, who, kind, body) = (
            db.clone(),
            ch.clone(),
            root.to_string(),
            who.to_string(),
            kind.to_string(),
            body.to_string(),
        );
        let cause = cause.map(str::to_string);
        async move {
            say(
                &db,
                &ch,
                Some(&root),
                &who,
                &kind,
                &body,
                meta,
                cause.as_deref(),
            )
            .await
        }
    };

    // (글, 기대 칸, 기대 규칙)
    let mut want: Vec<(String, &str, &str)> = vec![
        (root.clone(), "human", "human:person"),
        (deleg.clone(), "work", "work:delegation"),
        (root_b.clone(), "human", "human:person"),
    ];
    let progress = s(
        &root,
        &worker,
        "progress",
        "working",
        json!({}),
        Some(&deleg),
    )
    .await;
    want.push((progress.clone(), "work", "work:progress"));
    let wake = s(&root, &worker, "wake", "later", json!({}), Some(&deleg)).await;
    want.push((wake, "work", "work:progress"));
    let failure = s(
        &root,
        &worker,
        "user",
        "stuck",
        json!({"kind": "failure"}),
        Some(&deleg),
    )
    .await;
    want.push((failure, "human", "human:failure"));
    let to_agent = s(
        &root,
        &worker,
        "user",
        "q",
        card("agent", None),
        Some(&deleg),
    )
    .await;
    want.push((to_agent, "work", "work:agent_card"));
    let answered = s(
        &root,
        &worker,
        "user",
        "q",
        card("human", Some(&person)),
        Some(&deleg),
    )
    .await;
    want.push((answered.clone(), "human", "human:card"));
    let bundle = s(
        &root,
        &lead,
        "user",
        "b",
        json!({"kind": "askBundle"}),
        None,
    )
    .await;
    want.push((bundle, "human", "human:card"));
    let merged = s(
        &root,
        &lead,
        "system",
        "merged",
        json!({"merge": {"pr": 1}}),
        None,
    )
    .await;
    want.push((merged, "work", "work:system"));
    let skill = s(
        &root,
        &lead,
        "system",
        "skill",
        json!({"skillSlug": "x"}),
        None,
    )
    .await;
    want.push((skill, "human", "human:actionable_system"));
    // 담당의 보고(위임 글이 깬 턴, 위임 열림) → 로그, 일은 위임 하위 작업.
    let report = s(
        &root,
        &worker,
        "user",
        "done",
        json!({"kind": "report"}),
        Some(&deleg),
    )
    .await;
    want.push((report.clone(), "work", "work:open_delegate"));
    // 담당이어도 사람을 부르면 · 사람 글이 깬 턴 · 사람이 답한 카드가 깬 턴 → 채팅.
    let calls = s(
        &root,
        &worker,
        "user",
        &format!("<@{person}> look"),
        json!({}),
        Some(&deleg),
    )
    .await;
    want.push((calls, "human", "human:mentions_person"));
    let calls_agent = s(
        &root,
        &worker,
        "user",
        &format!("<@{lead}> look"),
        json!({}),
        Some(&deleg),
    )
    .await;
    want.push((calls_agent.clone(), "work", "work:open_delegate"));
    let woken = s(&root, &worker, "user", "ok", json!({}), Some(&root)).await;
    want.push((woken, "human", "human:woken_by_person"));
    let by_card = s(&root, &worker, "user", "ok", json!({}), Some(&answered)).await;
    want.push((by_card, "human", "human:woken_by_person"));
    // 창구(담당 아님) → 채팅.
    let front = s(
        &root,
        &lead,
        "user",
        "summary",
        json!({"kind": "report"}),
        Some(&report),
    )
    .await;
    want.push((front, "human", "human:front"));
    // 다른 스레드의 담당 글 → 채팅(A 의 위임은 B 에서 열려 있지 않다).
    let in_b = s(&root_b, &worker, "user", "hi", json!({}), None).await;
    want.push((in_b.clone(), "human", "human:front"));
    // 이미 칸이 있던 작업 로그 글(N1 뒤, N5 앞) — 칸은 그대로, 일만 붙는다.
    let stamped = s(&root, &lead, "user", "note", json!({}), None).await;
    sqlx::query("update message set lane = 'work' where id = $1::uuid")
        .bind(&stamped)
        .execute(&db)
        .await
        .unwrap();
    let stamped_human = s(&root, &worker, "user", "hello", json!({}), Some(&deleg)).await;
    sqlx::query("update message set lane = 'human' where id = $1::uuid")
        .bind(&stamped_human)
        .execute(&db)
        .await
        .unwrap();
    // 위임이 닫힌 뒤 담당 글 → 창구와 같다(채팅).
    sqlx::query("update team_delegation_item set outcome = 'done', closed_at = now() where delegation_id = $1::uuid")
        .bind(&d)
        .execute(&db)
        .await
        .unwrap();
    let after_close = s(&root, &worker, "user", "by the way", json!({}), None).await;
    want.push((after_close, "human", "human:front"));

    // 옛 찍기(N1 앞)가 work 로 찍은 글 — 다시 판정한다. 원래 칸·일은 기록 표에 남아 되돌릴 수 있다.
    // (1) N1 머지 앞 시각, 사람 글이 깬 담당 글인데 work·일이 붙어 있던 것 → human, 일 비움.
    let old_wrong = s(
        &root,
        &worker,
        "user",
        "please approve",
        json!({}),
        Some(&root),
    )
    .await;
    sqlx::query("update message set lane = 'work', work_id = $2::uuid, created_at = timestamptz '2026-12-07 09:00:00+00' where id = $1::uuid")
        .bind(&old_wrong)
        .bind(&child)
        .execute(&db)
        .await
        .unwrap();
    // (2) 머지 뒤 시각이지만 옛 찍기 표지(laneOrigin.lane)가 있는 글(머지와 운영 반영 사이) → 사람을 불러 human.
    let old_marked = s(
        &root,
        &lead,
        "user",
        &format!("<@{person}> your turn"),
        json!({"laneOrigin": {"lane": "work"}}),
        None,
    )
    .await;
    sqlx::query("update message set lane = 'work' where id = $1::uuid")
        .bind(&old_marked)
        .execute(&db)
        .await
        .unwrap();
    // (3) 옛 찍기 글인데 다시 판정해도 work(진행 줄) → 칸 그대로, 기록에 칸 없음.
    let old_right = s(&root, &worker, "progress", "still", json!({}), None).await;
    sqlx::query("update message set lane = 'work', created_at = timestamptz '2026-12-07 09:00:00+00' where id = $1::uuid")
        .bind(&old_right)
        .execute(&db)
        .await
        .unwrap();
    let relabeled: Vec<(String, &str)> = vec![
        (old_wrong.clone(), "human:woken_by_person"),
        (old_marked.clone(), "human:mentions_person"),
    ];

    let n: i32 = sqlx::query_scalar("select message_lane_backfill()")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n as usize, want.len() + relabeled.len(), "lanes written");
    for (id, rule) in &relabeled {
        assert_eq!(
            lane_of(&db, id).await,
            (Some("human".into()), None),
            "{rule}"
        );
        assert_eq!(rule_of(&db, id).await.as_deref(), Some(*rule));
    }
    let prior: (Option<String>, Option<String>, bool) = sqlx::query_as(
        "select prior_lane, prior_work_id::text, work_touched from message_lane_backfill where message_id = $1::uuid",
    )
    .bind(&old_wrong)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(prior, (Some("work".into()), Some(child.clone()), true));
    // 다시 판정해도 work 인 옛 글은 칸 그대로(기록에 칸 없음) — 일만 붙을 수 있다.
    assert_eq!(lane_of(&db, &old_right).await.0.as_deref(), Some("work"));
    assert_eq!(
        sqlx::query_scalar::<_, Option<String>>(
            "select lane from message_lane_backfill where message_id = $1::uuid"
        )
        .bind(&old_right)
        .fetch_optional(&db)
        .await
        .unwrap()
        .flatten(),
        None
    );
    for (id, lane, rule) in &want {
        assert_eq!(
            lane_of(&db, id).await.0.as_deref(),
            Some(*lane),
            "lane of {rule}"
        );
        assert_eq!(
            rule_of(&db, id).await.as_deref(),
            Some(*rule),
            "rule for {lane}"
        );
    }

    // 일: 위임 글·담당의 로그 글은 위임 하위 작업, 관리자의 칸 있던 로그 글은 관리자의 일. 채팅 칸·사람 글·다른 스레드는 비운다.
    assert_eq!(
        lane_of(&db, &deleg).await.1.as_deref(),
        Some(child.as_str())
    );
    assert_eq!(
        lane_of(&db, &report).await.1.as_deref(),
        Some(child.as_str())
    );
    assert_eq!(
        lane_of(&db, &progress).await.1.as_deref(),
        Some(child.as_str())
    );
    assert_eq!(
        lane_of(&db, &calls_agent).await.1.as_deref(),
        Some(child.as_str())
    );
    assert_eq!(
        lane_of(&db, &stamped).await,
        (Some("work".into()), Some(lead_work.clone()))
    );
    assert_eq!(lane_of(&db, &root).await.1, None);
    assert_eq!(lane_of(&db, &in_b).await.1, None);
    // 칸이 있던 글은 칸을 건드리지 않는다(기록에 칸 없음), 사람 칸 글은 기록에도 없다.
    let logged: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select lane, work_id::text from message_lane_backfill where message_id = $1::uuid",
    )
    .bind(&stamped)
    .fetch_optional(&db)
    .await
    .unwrap();
    assert_eq!(logged, Some((None, Some(lead_work.clone()))));
    assert_eq!(rule_of(&db, &stamped_human).await, None);
    assert_eq!(
        lane_of(&db, &stamped_human).await,
        (Some("human".into()), None)
    );

    // 답글 수: 사람 칸 답글 수가 지금 칸으로 센 값과 같다.
    for r in [&root, &root_b] {
        let (stat, counted): (i32, i64) = sqlx::query_as(
            "select (select human_reply_count from thread_stat where root_id = $1::uuid), \
                    (select count(*) from message where thread_root_id = $1::uuid and deleted_at is null \
                       and kind not in ('progress', 'wake') and coalesce(lane, 'human') <> 'work')",
        )
        .bind(r)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(stat as i64, counted);
    }

    // 되풀이하면 고칠 것이 없다.
    let again: i32 = sqlx::query_scalar("select message_lane_backfill()")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(again, 0);

    // 되돌리기(마이그레이션 머리말의 두 줄) — 이관이 넣은 칸·일만 원래 값으로, 칸이 있던 글의 칸은 그대로.
    sqlx::query(
        "update message m set lane = b.prior_lane from message_lane_backfill b \
          where b.message_id = m.id and b.lane is not null and m.lane = b.lane",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "update message m set work_id = b.prior_work_id from message_lane_backfill b \
          where b.message_id = m.id and b.work_touched and m.work_id is not distinct from b.work_id",
    )
    .execute(&db)
    .await
    .unwrap();
    for (id, _, _) in &want {
        assert_eq!(lane_of(&db, id).await, (None, None));
    }
    assert_eq!(lane_of(&db, &stamped).await, (Some("work".into()), None));
    // 옛 찍기 글은 원래 칸·일(work·위임 하위 작업)로 돌아간다.
    assert_eq!(
        lane_of(&db, &old_wrong).await,
        (Some("work".into()), Some(child.clone()))
    );
    assert_eq!(lane_of(&db, &old_marked).await, (Some("work".into()), None));
    assert_eq!(lane_of(&db, &old_right).await.0.as_deref(), Some("work"));
    assert_eq!(
        lane_of(&db, &stamped_human).await,
        (Some("human".into()), None)
    );
    let (stat, all): (i32, i64) = sqlx::query_as(
        "select (select human_reply_count from thread_stat where root_id = $1::uuid), \
                (select count(*) from message where thread_root_id = $1::uuid and deleted_at is null \
                   and kind not in ('progress', 'wake') and coalesce(lane, 'human') <> 'work')",
    )
    .bind(&root)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(stat as i64, all);
}
