//! 매일 기억 정리(`loops::memory_daily`) — 넣기·건너뛰기·끄기·집기·닫기를 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mcp::bg_claim::claim;
use harkroom_server::loops::memory_daily::{
    DAILY_STALE_MIN_ITEMS, DAILY_WRITES, MEMORY_DAILY_PRIVILEGES, SPREAD_SECS, produce, produce_for,
};
use sqlx::PgPool;

async fn agent(p: &PgPool, handle: &str, harness: &str, on: bool) -> String {
    agent_with(p, handle, harness, on, DAILY_STALE_MIN_ITEMS).await
}

/// 기억 `items` 개(첫째가 `mem/a/b`)를 가진 에이전트.
async fn agent_with(p: &PgPool, handle: &str, harness: &str, on: bool, items: i32) -> String {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(handle)
    .fetch_one(p)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_config (account_id, harness, memory_cleanup_on) values ($1::uuid, $2, $3) \
         on conflict (account_id) do update set harness = excluded.harness, memory_cleanup_on = excluded.memory_cleanup_on",
    )
    .bind(&id)
    .bind(harness)
    .bind(on)
    .execute(p)
    .await
    .unwrap();
    for i in 0..items {
        let slug = if i == 0 {
            "mem/a/b".to_owned()
        } else {
            format!("mem/a/b{i}")
        };
        sqlx::query("insert into agent_memory (account_id, slug, value, description, kind) values ($1::uuid, $2, 'v', 'd', 'topic')")
            .bind(&id)
            .bind(slug)
            .execute(p)
            .await
            .unwrap();
    }
    id
}

async fn jobs(p: &PgPool, id: &str) -> i64 {
    sqlx::query_scalar("select count(*) from bg_job where account_id = $1::uuid")
        .bind(id)
        .fetch_one(p)
        .await
        .unwrap()
}

#[tokio::test]
async fn daily_cleanup_runs_once_and_skips_idle() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let p = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, MEMORY_DAILY_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    // 켜짐·하네스·끄기.
    let on = agent(&p, "md_on", "claude-code", true).await;
    let off = agent(&p, "md_off", "claude-code", false).await;
    let codex = agent(&p, "md_codex", "codex", true).await;
    // 한 번도 정리하지 않았어도 기억이 몇 개뿐이면 오래됨만으로는 넣지 않는다.
    let small = agent_with(
        &p,
        "md_small",
        "claude-code",
        true,
        DAILY_STALE_MIN_ITEMS - 1,
    )
    .await;
    // 보관한 기억은 쓴 기억으로 세지 않는다 — 한 번도 정리하지 않은 계정이 core 하나와 보관한 것만 가졌으면 넣지 않는다.
    let archived = agent_with(&p, "md_archived", "claude-code", true, 0).await;
    for i in 0..10 {
        sqlx::query("insert into agent_memory (account_id, slug, value, description, kind, archived_at) values ($1::uuid, $2, 'v', 'd', 'topic', now())")
            .bind(&archived)
            .bind(format!("mem/t/r{i}"))
            .execute(&p)
            .await
            .unwrap();
    }
    sqlx::query(
        "insert into agent_memory (account_id, slug, value) values ($1::uuid, 'core', 'c')",
    )
    .bind(&archived)
    .execute(&p)
    .await
    .unwrap();
    let now: f64 = sqlx::query_scalar("select extract(epoch from now())::float8")
        .fetch_one(&p)
        .await
        .unwrap();
    let (d1, d2, d3) = ("2026-01-01", "2026-01-02", "2026-01-03");
    assert_eq!(produce_for(&w, d1, now).await.unwrap(), 1);
    assert_eq!(produce_for(&w, d1, now).await.unwrap(), 0); // 하루 한 번
    assert_eq!(
        (
            jobs(&p, &on).await,
            jobs(&p, &off).await,
            jobs(&p, &codex).await,
            jobs(&p, &small).await,
            jobs(&p, &archived).await
        ),
        (1, 0, 0, 0, 0)
    );
    // 흩기 — 시각부터 SPREAD 안.
    let late: f64 = sqlx::query_scalar(
        "select extract(epoch from not_before)::float8 - $2 from bg_job where account_id = $1::uuid",
    )
    .bind(&on)
    .bind(now)
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        (-1.0..f64::from(SPREAD_SECS) + 1.0).contains(&late),
        "{late}"
    );

    // 집기 — 아직 때가 아니면 없고, 때가 되면 전역 스위치가 꺼져 있어도 낮에도 집힌다.
    let noon = 1_794_754_800_000 + 12 * 3_600_000;
    sqlx::query("update bg_job set not_before = now() + interval '1 hour'")
        .execute(&p)
        .await
        .unwrap();
    assert!(
        claim(&p, &p, &on, noon, false, None)
            .await
            .unwrap()
            .contains("none")
    );
    sqlx::query("update bg_job set not_before = now() - interval '1 hour'")
        .execute(&p)
        .await
        .unwrap();
    let got = claim(&p, &p, &on, noon, false, None).await.unwrap();
    assert!(got.contains("cleanup") && got.contains("daily"), "{got}");
    assert!(
        claim(&p, &p, &on, noon, false, None)
            .await
            .unwrap()
            .contains("none")
    );

    // 건너뛰기 — 끝난 정리 뒤 쓴 기억이 문턱보다 적으면 넣지 않고, 문턱에 닿으면 넣는다.
    sqlx::query("update bg_job set status = 'done', finished_at = now()")
        .execute(&p)
        .await
        .unwrap();
    assert_eq!(produce_for(&w, d2, now).await.unwrap(), 0);
    // 한 기억을 여러 번 고쳐도 하나로 센다(판 기록 + 지금 행). core 는 세지 않는다.
    for _ in 0..3 {
        sqlx::query("update agent_memory set updated_at = now() + interval '1 second' where account_id = $1::uuid and slug = 'mem/a/b'")
            .bind(&on)
            .execute(&p)
            .await
            .unwrap();
        sqlx::query("insert into agent_memory_revision (account_id, slug, value, updated_at, replaced_at) values ($1::uuid, 'mem/a/b', 'old', now(), now() + interval '1 second')")
            .bind(&on)
            .execute(&p)
            .await
            .unwrap();
    }
    sqlx::query("insert into agent_memory (account_id, slug, value, updated_at) values ($1::uuid, 'core', 'c', now() + interval '1 second')")
        .bind(&on)
        .execute(&p)
        .await
        .unwrap();
    assert_eq!(produce_for(&w, d2, now).await.unwrap(), 0);
    for i in 1..DAILY_WRITES {
        sqlx::query("insert into agent_memory (account_id, slug, value, description, kind, updated_at) values ($1::uuid, $2, 'v', 'd', 'topic', now() + interval '1 second')")
            .bind(&on)
            .bind(format!("mem/n/x{i}"))
            .execute(&p)
            .await
            .unwrap();
    }
    assert_eq!(produce_for(&w, d3, now).await.unwrap(), 1);

    // 24시간 넘게 안 집힌 것은 닫힌다.
    sqlx::query(
        "update bg_job set not_before = now() - interval '25 hours' where status = 'queued'",
    )
    .execute(&p)
    .await
    .unwrap();
    assert!(
        claim(&p, &p, &on, noon, true, None)
            .await
            .unwrap()
            .contains("none")
    );
    assert_eq!(harkroom_server::loops::bg::close(&p).await.unwrap().1, 1);

    // 워크스페이스 설정 — 지금 시각이면 오늘 것이 서고, 끄면 아무것도 안 한다.
    sqlx::query("delete from bg_job").execute(&p).await.unwrap();
    sqlx::query("update workspace_profile set memory_cleanup_tz = 'UTC', memory_cleanup_time = ((now() at time zone 'UTC') - interval '1 minute')::time")
        .execute(&p)
        .await
        .unwrap();
    assert_eq!(produce(&w).await.unwrap(), 1);
    sqlx::query("delete from bg_job").execute(&p).await.unwrap();
    sqlx::query("update workspace_profile set memory_cleanup_time = ((now() at time zone 'UTC') - interval '5 hours')::time")
        .execute(&p)
        .await
        .unwrap();
    assert_eq!(produce(&w).await.unwrap(), 0);
    sqlx::query("update workspace_profile set memory_cleanup_on = false, memory_cleanup_time = ((now() at time zone 'UTC') - interval '1 minute')::time")
        .execute(&p)
        .await
        .unwrap();
    assert_eq!(produce(&w).await.unwrap(), 0);

    // 설정 저장 — 어느 칸이 틀렸는지 코드로 가른다.
    use harkroom_server::core::agent_memory_write::schedule_error;
    for (time, tz, want) in [
        ("03:00", "Asia/Seoul", None),
        ("3:00", "Asia/Seoul", Some("bad_time")),
        ("03:00", "Asia/Seol", Some("bad_tz")),
        ("24:00", "Asia/Seol", Some("bad_time")),
    ] {
        assert_eq!(
            schedule_error(&p, time, tz).await.unwrap(),
            want,
            "{time} {tz}"
        );
    }
}

/// 깨진 `[[링크]]` 가 merge 로 보관된 기억을 가리키면 audit 이 merge 기록에서 살아 있는 후속(`movedTo`)을 찾아 준다.
#[tokio::test]
async fn audit_broken_link_follows_merge_record() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let p = PgPool::connect(&url).await.unwrap();
    let id = agent(&p, "md_moved", "codex", false).await;
    sqlx::query(
        "insert into agent_memory (account_id, slug, value, kind, archived_at) values \
           ($1::uuid, 'mem/old', 'o', 'topic', now()), ($1::uuid, 'mem/mid', 'm', 'topic', now()), \
           ($1::uuid, 'mem/solo', 's', 'topic', now()), ($1::uuid, 'mem/new', 'n', 'topic', null), \
           ($1::uuid, 'mem/linker', '[[old]] [[mem/solo]] [[:space:]]', 'topic', null)",
    )
    .bind(&id)
    .execute(&p)
    .await
    .unwrap();
    // old → mid, 그 뒤 mid → new. detail 꼴은 memory.merge 가 남기는 그대로.
    sqlx::query(
        "insert into agent_memory_revision (account_id, slug, value, updated_at, replaced_at, reason, detail) values \
           ($1::uuid, 'mem/mid', 'x', now(), now() - interval '2 hours', 'merge', '{\"from\":[\"mem/old\"],\"created\":true}'), \
           ($1::uuid, 'mem/new', 'x', now(), now() - interval '1 hour', 'merge', '{\"from\":[\"mem/mid\"],\"created\":false}'), \
           ($1::uuid, 'mem/new', 'x', now(), now(), 'restore', '{\"from\":[\"mem/solo\"]}')",
    )
    .bind(&id)
    .execute(&p)
    .await
    .unwrap();
    let text = harkroom_server::core::mcp::mem_audit::audit_for(&p, &id, &[], 30)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["brokenLinks"],
        serde_json::json!([
            { "slug": "mem/linker", "target": "old", "archived": true, "movedTo": "mem/new" },
            { "slug": "mem/linker", "target": "mem/solo", "archived": true },
        ])
    );
}

/// 본문 임베딩이 가까운 짝(검수 표 228)을 audit 이 `nearDuplicates` 로 준다 — 문턱 넘는 것만, 둘 다 살아 있는 것만, 짝마다 최고값.
#[tokio::test]
async fn audit_lists_near_duplicates_from_redup_table() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let p = PgPool::connect(&url).await.unwrap();
    let id = agent(&p, "md_near", "codex", false).await;
    sqlx::query(
        "insert into agent_memory (account_id, slug, value, kind, archived_at) values \
           ($1::uuid, 'mem/a', 'a', 'topic', null), ($1::uuid, 'mem/b', 'b', 'topic', null), \
           ($1::uuid, 'mem/c', 'c', 'topic', null), ($1::uuid, 'mem/gone', 'g', 'topic', now())",
    )
    .bind(&id)
    .execute(&p)
    .await
    .unwrap();
    sqlx::query(
        "insert into memory_new_nearest (account_id, slug, nearest_slug, similarity, model) values \
           ($1::uuid, 'mem/b', 'mem/a', 0.83, 'm'), ($1::uuid, 'mem/b', 'mem/a', 0.91, 'm'), \
           ($1::uuid, 'mem/c', 'mem/a', 0.79, 'm'), ($1::uuid, 'mem/c', 'mem/gone', 0.99, 'm')",
    )
    .bind(&id)
    .execute(&p)
    .await
    .unwrap();
    let text = harkroom_server::core::mcp::mem_audit::audit_for(&p, &id, &[], 30)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["nearDuplicates"],
        serde_json::json!([{ "pair": ["mem/b", "mem/a"], "similarity": 0.91 }])
    );
}
