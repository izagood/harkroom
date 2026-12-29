//! 정리 회차 재시도(마이그 320) — 기기·로그인·한도 실패만 그날 한 번 다시 서고, 실패한 기기가 곧바로 집지 않고, 늦게 끝난
//! 첫 시도가 재시도에 섞이지 않는지 실제 Postgres 로 본다. 쓰기 역할은 집기·닫기·회차 쓰기 GRANT 만 가진다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mcp::bg_claim::{BG_CLAIM_PRIVILEGES, claim};
use harkroom_server::core::mcp::bg_complete::{BG_COMPLETE_PRIVILEGES, complete};
use harkroom_server::core::mcp::bg_write::reserve;
use harkroom_server::loops::bg::close;
use harkroom_server::loops::bg_produce::{Enqueue, enqueue};
use harkroom_server::write::missing_in;
use serde_json::{Value, json};
use sqlx::PgPool;

/// 2026-11-16 KST 자정(유닉스 밀리초).
const KST_MIDNIGHT: i64 = 1_794_754_800_000;
const HOUR: i64 = 3_600_000;
const OP_A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const OP_B: &str = "bbbbbbbb-0000-4000-8000-000000000002";

struct Env {
    p: PgPool,
    w: PgPool,
}

async fn env() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let (p, w) = (
        PgPool::connect(&url).await.unwrap(),
        PgPool::connect(&write_url).await.unwrap(),
    );
    for need in [BG_CLAIM_PRIVILEGES, BG_COMPLETE_PRIVILEGES] {
        let missing = missing_in(&w, need, &[]).await.unwrap();
        assert!(missing.is_empty(), "write role lacks {missing:?}");
    }
    Some(Env { p, w })
}

impl Env {
    async fn agent(&self, handle: &str) -> String {
        let id: String = sqlx::query_scalar(
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        )
        .bind(handle)
        .fetch_one(&self.p)
        .await
        .unwrap();
        sqlx::query("insert into agent_config (account_id, harness, bg_enabled) values ($1::uuid, 'claude-code', true) on conflict (account_id) do update set bg_enabled = true")
            .bind(&id)
            .execute(&self.p)
            .await
            .unwrap();
        id
    }

    /// 매일 정리 회차 하나(지금 집을 수 있다).
    async fn job(&self, agent: &str) -> String {
        sqlx::query_scalar(
            "insert into bg_job (account_id, kind, day, input, not_before) \
             values ($1::uuid, 'cleanup', '2026-11-16', '{\"reasons\":[\"daily\"]}', now() - interval '1 hour') returning id::text",
        )
        .bind(agent)
        .fetch_one(&self.p)
        .await
        .unwrap()
    }

    async fn claim_at(&self, agent: &str, op: &str, now_ms: i64) -> Option<Value> {
        let r = claim(&self.p, &self.w, agent, now_ms, true, Some(op))
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        let t: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        Some(t["job"].clone()).filter(|j| !j.is_null())
    }

    /// 매일 정리는 낮에도 집힌다.
    async fn claim(&self, agent: &str, op: &str) -> Option<String> {
        self.claim_at(agent, op, KST_MIDNIGHT + 12 * HOUR)
            .await
            .map(|j| j["id"].as_str().unwrap().to_owned())
    }

    async fn finish(&self, agent: &str, job: &str, status: &str, error: Option<&str>) -> String {
        let mut a = json!({ "jobId": job, "status": status });
        if let Some(e) = error {
            a["error"] = json!(e);
        }
        complete(&self.w, agent, &a).await.unwrap()
    }

    /// (상태, 까닭)
    async fn state(&self, job: &str) -> (String, Option<String>) {
        sqlx::query_as("select status, error from bg_job where id = $1::uuid")
            .bind(job)
            .fetch_one(&self.p)
            .await
            .unwrap()
    }

    async fn retry_of(&self, job: &str) -> Option<String> {
        sqlx::query_scalar("select id::text from bg_job where retry_of = $1::uuid")
            .bind(job)
            .fetch_optional(&self.p)
            .await
            .unwrap()
    }

    /// 재시도의 시계를 앞으로 민다(분).
    async fn pass(&self, job: &str, minutes: i32) {
        sqlx::query(
            "update bg_job set retry_at = retry_at - make_interval(mins => $2), \
               avoid_until = avoid_until - make_interval(mins => $2) where id = $1::uuid",
        )
        .bind(job)
        .bind(minutes)
        .execute(&self.p)
        .await
        .unwrap();
    }

    async fn stale(&self, job: &str) {
        sqlx::query(
            "update bg_job set claimed_at = now() - interval '16 minutes' where id = $1::uuid",
        )
        .bind(job)
        .execute(&self.p)
        .await
        .unwrap();
    }
}

/// 어느 까닭이 다시 서고 어느 까닭이 그대로 끝나는가.
#[tokio::test]
async fn only_transient_failures_retry() {
    let Some(e) = env().await else { return };
    let cases = [
        ("failed", "timeout", true),
        ("failed", "stopped", true),
        ("failed", "runner", true),
        ("skipped", "quota", true),
        ("failed", "exit 1 (limit)", true),
        ("failed", "exit 1 (login)", true),
        ("failed", "exit 1 (overloaded)", true),
        ("failed", "exit spawn (network)", true),
        ("failed", "max_turns", false),
        ("failed", "exit 1 (model)", false),
        ("failed", "exit 1 (usage)", false),
        ("failed", "exit 1 (session_conflict)", false),
        ("failed", "exit 1 (no_output)", false),
        ("failed", "exit 1 (unknown)", false),
        ("skipped", "unknown_kind", false),
        ("skipped", "bad_job", false),
        ("failed", "something new", false),
    ];
    for (i, (status, error, want)) in cases.iter().enumerate() {
        let a = e.agent(&format!("rt_code{i}")).await;
        let j = e.job(&a).await;
        assert_eq!(e.claim(&a, OP_A).await.as_deref(), Some(j.as_str()));
        e.finish(&a, &j, status, Some(error)).await;
        assert_eq!(e.state(&j).await, ((*status).into(), Some((*error).into())));
        assert_eq!(e.retry_of(&j).await.is_some(), *want, "{error}");
    }
    // 끝난 회차와 까닭 없는 실패.
    for (i, status) in ["done", "failed"].iter().enumerate() {
        let a = e.agent(&format!("rt_plain{i}")).await;
        let j = e.job(&a).await;
        e.claim(&a, OP_A).await.unwrap();
        e.finish(&a, &j, status, None).await;
        assert_eq!(e.retry_of(&j).await, None, "{status}");
    }
    // 아무도 안 집어 만료된 것은 다시 서지 않는다.
    let a = e.agent("rt_expired").await;
    let j = e.job(&a).await;
    sqlx::query("update bg_job set not_before = now() - interval '25 hours' where id = $1::uuid")
        .bind(&j)
        .execute(&e.p)
        .await
        .unwrap();
    close(&e.w).await.unwrap();
    assert_eq!(
        e.state(&j).await,
        ("skipped".into(), Some("expired".into()))
    );
    assert_eq!(e.retry_of(&j).await, None);
}

/// 집은 기기가 꺼짐 → 다른 기기가 잇는다. 실패한 기기는 물러나 있고, 두 번째 실패로 끝난다.
#[tokio::test]
async fn dead_device_hands_over_once() {
    let Some(e) = env().await else { return };
    let a = e.agent("rt_dead").await;
    let j = e.job(&a).await;
    e.claim(&a, OP_A).await.unwrap();
    e.stale(&j).await;
    assert_eq!(close(&e.w).await.unwrap().0, 1);
    let r = e.retry_of(&j).await.expect("retry");
    // 첫 시도의 임대가 풀릴 때까지는 아무도 못 집는다.
    assert_eq!(e.claim(&a, OP_B).await, None);
    e.pass(&r, 16).await;
    assert_eq!(e.claim(&a, OP_A).await, None, "failed device must wait");
    let got = e
        .claim_at(&a, OP_B, KST_MIDNIGHT + 12 * HOUR)
        .await
        .expect("other device");
    assert_eq!(got["id"], json!(r));
    assert_eq!(got["kind"], "cleanup");
    assert_eq!(got["day"], "2026-11-16");
    assert_eq!(got["input"], json!({"reasons": ["daily"]}));
    // 두 번째도 시한을 넘기면 끝이다.
    e.stale(&r).await;
    close(&e.w).await.unwrap();
    assert_eq!(e.state(&r).await, ("failed".into(), Some("timeout".into())));
    assert_eq!(e.retry_of(&r).await, None);
    let n: i64 = sqlx::query_scalar("select count(*) from bg_job where account_id = $1::uuid")
        .bind(&a)
        .fetch_one(&e.p)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

/// 기기가 하나뿐이면 물러나는 시간이 지난 뒤 그 기기가 집는다. 한도는 더 오래 물러난다.
#[tokio::test]
async fn single_device_retries_later() {
    let Some(e) = env().await else { return };
    for (h, error, wait) in [
        ("rt_login", "exit 1 (login)", 61),
        ("rt_limit", "exit 1 (limit)", 301),
        ("rt_quota", "quota", 301),
    ] {
        let a = e.agent(h).await;
        let j = e.job(&a).await;
        e.claim(&a, OP_A).await.unwrap();
        e.finish(&a, &j, "failed", Some(error)).await;
        let r = e.retry_of(&j).await.unwrap();
        e.pass(&r, wait - 2).await;
        assert_eq!(e.claim(&a, OP_A).await, None, "{error}");
        e.pass(&r, 2).await;
        assert_eq!(e.claim(&a, OP_A).await, Some(r), "{error}");
    }
}

/// 첫 시도가 늦게 끝난다 — 재시도가 도는 중이든 끝난 뒤든, 첫 id 로 온 보고와 기억 쓰기는 거절되고 재시도의 결과는 그대로다.
#[tokio::test]
async fn late_first_attempt_cannot_touch_the_retry() {
    let Some(e) = env().await else { return };
    for (h, late, late_error) in [
        ("rt_late1", "done", None),
        ("rt_late2", "failed", Some("timeout")),
    ] {
        let a = e.agent(h).await;
        let j = e.job(&a).await;
        e.claim(&a, OP_A).await.unwrap();
        assert!(reserve(&e.w, &a, &j, 1).await.unwrap());
        e.stale(&j).await;
        close(&e.w).await.unwrap();
        let r = e.retry_of(&j).await.unwrap();
        assert!(!reserve(&e.w, &a, &j, 1).await.unwrap());
        e.pass(&r, 16).await;
        assert_eq!(e.claim(&a, OP_B).await.as_deref(), Some(r.as_str()));
        // 재시도가 도는 중.
        let ans = e.finish(&a, &j, late, late_error).await;
        assert!(ans.contains("not_running"), "{ans}");
        assert!(!reserve(&e.w, &a, &j, 1).await.unwrap());
        assert!(reserve(&e.w, &a, &r, 1).await.unwrap());
        assert_eq!(e.state(&r).await.0, "running");
        e.finish(&a, &r, "done", None).await;
        // 재시도가 끝난 뒤.
        let ans = e.finish(&a, &j, late, late_error).await;
        assert!(ans.contains("not_running"), "{ans}");
        assert_eq!(e.state(&j).await, ("failed".into(), Some("timeout".into())));
        assert_eq!(e.state(&r).await, ("done".into(), None));
        let writes: Vec<i32> = sqlx::query_scalar(
            "select writes from bg_job where account_id = $1::uuid order by retry_of nulls first",
        )
        .bind(&a)
        .fetch_all(&e.p)
        .await
        .unwrap();
        assert_eq!(writes, [1, 1]);
    }
}

/// 증류·구조 정리에도 같은 규칙이 걸린다 — 밤 창 안에서만. 재시도까지 실패한 하루는 멈춤 셈에서 한 번이다.
#[tokio::test]
async fn windowed_kinds_retry_and_pause_counts_days() {
    let Some(e) = env().await else { return };
    let a = e.agent("rt_window").await;
    let night = KST_MIDNIGHT + 4 * HOUR;
    let Enqueue::Queued(j) = enqueue(
        &e.p,
        &a,
        "organize",
        &json!({"changes": 60}),
        "2026-11-16",
        None,
    )
    .await
    .unwrap() else {
        panic!("not queued")
    };
    e.claim_at(&a, OP_A, night).await.unwrap();
    e.finish(&a, &j, "failed", Some("stopped")).await;
    let r = e.retry_of(&j).await.unwrap();
    // 재시도 줄은 하루 상한에 안 든다 — 상한 2 에서 다른 종류가 하나 더 들어간다. 같은 종류는 하루 하나 그대로다.
    assert_eq!(
        enqueue(&e.p, &a, "organize", &json!({}), "2026-11-16", None)
            .await
            .unwrap(),
        Enqueue::Refused("exists")
    );
    let used: i64 = sqlx::query_scalar(
        "select count(*) from bg_job where day = '2026-11-16' and retry_of is null",
    )
    .fetch_one(&e.p)
    .await
    .unwrap();
    assert!(matches!(
        enqueue(
            &e.p,
            &a,
            "distill",
            &json!({}),
            "2026-11-16",
            Some(used + 1)
        )
        .await
        .unwrap(),
        Enqueue::Queued(_)
    ));
    sqlx::query("delete from bg_job where kind = 'distill'")
        .execute(&e.p)
        .await
        .unwrap();
    e.pass(&r, 16).await;
    assert_eq!(e.claim_at(&a, OP_B, KST_MIDNIGHT + 8 * HOUR).await, None);
    let got = e.claim_at(&a, OP_B, night).await.expect("in window");
    assert_eq!(got["id"], json!(r));
    e.finish(&a, &r, "failed", Some("stopped")).await;
    // 하루치가 실패 두 줄이어도 하루다 — 이틀 실패(네 줄)로는 멈추지 않고, 사흘이면 멈춘다.
    for (day, want) in [
        ("2026-11-17", true),
        ("2026-11-18", true),
        ("2026-11-19", false),
    ] {
        let q = enqueue(&e.p, &a, "organize", &json!({}), day, None)
            .await
            .unwrap();
        let Enqueue::Queued(j) = q else {
            assert!(!want, "{day}: {q:?}");
            assert_eq!(q, Enqueue::Refused("paused"));
            continue;
        };
        assert!(want, "{day}");
        let ms = night + HOUR * 24 * (day[8..].parse::<i64>().unwrap() - 16);
        e.claim_at(&a, OP_A, ms).await.unwrap();
        e.finish(&a, &j, "failed", Some("stopped")).await;
        let r = e.retry_of(&j).await.unwrap();
        e.pass(&r, 16).await;
        e.claim_at(&a, OP_B, ms).await.unwrap();
        e.finish(&a, &r, "failed", Some("stopped")).await;
    }
}
