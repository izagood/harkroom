//! 정리 회차를 보통 턴으로(마이그 233) — 회차 글 세우기·cause 로 회차 찾기·트리거가 옮기는 상태를 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 쓰기 역할은 `BG_ROUND_GRANTS`(sweep·임대·글 쓰기) 만 가진다 — bg_job 에 새 GRANT 없이 회차가 옮겨지는지가 요점이다.
use harkroom_server::core::mcp::route::round_job_of;
use harkroom_server::loops::bg::close;
use sqlx::PgPool;

async fn job_state(p: &PgPool, job: &str) -> (String, Option<String>, Option<String>) {
    sqlx::query_as("select status, error, summary from bg_job where id = $1::uuid")
        .bind(job)
        .fetch_one(p)
        .await
        .unwrap()
}

async fn inbox_read(p: &PgPool, msg: &str) -> bool {
    sqlx::query_scalar(
        "select read_at is not null from inbox where message_id = $1::uuid and reason = 'bg_round'",
    )
    .bind(msg)
    .fetch_one(p)
    .await
    .unwrap()
}

async fn new_job(p: &PgPool, agent: &str, day_offset: i32) -> String {
    sqlx::query_scalar(
        "insert into bg_job (account_id, kind, day, not_before, input) values ($1::uuid, 'cleanup', current_date - $2, now(), '{\"reasons\":[\"writes\"]}') returning id::text",
    )
    .bind(agent)
    .bind(day_offset)
    .fetch_one(p)
    .await
    .unwrap()
}

/// 생산자(R4)가 부를 함수 — PUBLIC EXECUTE 를 거뒀으므로 관리 연결로 부른다(아래 시험이 쓰기 역할로는 막히는 것도 본다).
async fn open(p: &PgPool, job: &str) -> Option<String> {
    sqlx::query_scalar("select bg_round_open($1::uuid)::text")
        .bind(job)
        .fetch_one(p)
        .await
        .unwrap()
}

async fn lease(w: &PgPool, agent: &str, op: &str, msg: &str) -> String {
    sqlx::query_scalar(
        "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         select md5(random()::text), $1::uuid, $2::uuid, m.id, m.channel_id, m.id, now() + interval '15 minutes' \
           from message m where m.id = $3::uuid returning id::text",
    )
    .bind(agent)
    .bind(op)
    .bind(msg)
    .fetch_one(w)
    .await
    .unwrap()
}

#[tokio::test]
async fn bg_round_moves_by_lease_report_and_sweep() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let p = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let acct = |h: &'static str, k: &'static str| {
        let p = p.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
            )
            .bind(h)
            .bind(k)
            .fetch_one(&p)
            .await
            .unwrap()
        }
    };
    let agent = acct("bgr", "agent").await;
    let other = acct("bgr2", "agent").await;
    let owner = acct("bgr-owner", "human").await;
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&p)
    .await
    .unwrap();
    let op: String = sqlx::query_scalar(
        "insert into operator (owner_account_id, name, token_hash) values ($1::uuid, 'op', 'h-bgr') returning id::text",
    )
    .bind(&owner)
    .fetch_one(&p)
    .await
    .unwrap();

    // 1. 회차 글: 숨은 시스템 채널(에이전트·소유자) · kind system 뿌리 · inbox bg_round. 두 번 불러도 같은 글.
    let j1 = new_job(&p, &agent, 0).await;
    let m1 = open(&p, &j1).await.expect("round message");
    assert_eq!(open(&p, &j1).await.as_deref(), Some(m1.as_str()));
    let (kind, lane, root, sys): (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "select m.kind, m.lane, m.thread_root_id::text, c.system_for::text from message m join channel c on c.id = m.channel_id where m.id = $1::uuid",
    )
    .bind(&m1)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        (kind.as_str(), lane.as_deref(), root, sys.as_deref()),
        ("system", Some("work"), None, Some(agent.as_str()))
    );
    let meta: serde_json::Value =
        sqlx::query_scalar("select meta->'bgRound' from message where id = $1::uuid")
            .bind(&m1)
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(meta["jobId"], serde_json::json!(j1));
    assert_eq!(meta["kind"], "cleanup");
    assert_eq!(meta["input"]["reasons"], serde_json::json!(["writes"]));
    let members: Vec<String> = sqlx::query_scalar(
        "select cm.account_id::text from channel_member cm join message m on m.channel_id = cm.channel_id where m.id = $1::uuid order by 1",
    )
    .bind(&m1)
    .fetch_all(&p)
    .await
    .unwrap();
    let mut want = vec![agent.clone(), owner.clone()];
    want.sort();
    assert_eq!(members, want);
    assert!(!inbox_read(&p, &m1).await);

    // 회차 글 세우기는 생산자 몫 — PUBLIC 에서 거뒀으니 쓰기 역할은 못 부른다(관리 연결과 같은 역할이면 건너뛴다).
    if write_url != url {
        let denied = sqlx::query("select bg_round_open($1::uuid)")
            .bind(&j1)
            .execute(&w)
            .await;
        assert!(denied.is_err(), "write role must not open rounds");
    }

    // 2. cause 로 회차 찾기 — 그 에이전트만.
    assert_eq!(
        round_job_of(&w, &agent, &m1).await.unwrap().as_deref(),
        Some(j1.as_str())
    );
    assert_eq!(round_job_of(&w, &other, &m1).await.unwrap(), None);

    // 3. 임대 발급 → running, 회차 스레드의 report → done(summary), inbox 읽음.
    let l1 = lease(&w, &agent, &op, &m1).await;
    assert_eq!(job_state(&p, &j1).await.0, "running");
    // 다른 계정의 report 는 닫지 않는다.
    let post = |author: String, body: &'static str| {
        let (w, m1) = (w.clone(), m1.clone());
        async move {
            sqlx::query(
                "insert into message (channel_id, thread_root_id, author_id, body, kind, meta) \
                 select channel_id, id, $2::uuid, $3, 'user', '{\"kind\":\"report\"}'::jsonb from message where id = $1::uuid",
            )
            .bind(&m1)
            .bind(&author)
            .bind(body)
            .execute(&w)
            .await
            .unwrap();
        }
    };
    post(owner.clone(), "not mine").await;
    assert_eq!(job_state(&p, &j1).await.0, "running");
    post(agent.clone(), "정리: 합침 2 · 보관 1").await;
    assert_eq!(
        job_state(&p, &j1).await,
        ("done".into(), None, Some("정리: 합침 2 · 보관 1".into()))
    );
    assert!(inbox_read(&p, &m1).await);
    // 보고 뒤 임대 끝은 done 을 덮지 않는다.
    sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
        .bind(&l1)
        .execute(&w)
        .await
        .unwrap();
    assert_eq!(job_state(&p, &j1).await.0, "done");
    // 닫힌 회차는 다시 세우지 않는다.
    assert_eq!(open(&p, &j1).await, None);

    // 4. 같은 채널에 다음 회차(매일 새 뿌리) · 보고 없이 임대 끝 → failed no_result.
    let j2 = new_job(&p, &agent, 1).await;
    let m2 = open(&p, &j2).await.expect("round message");
    assert_ne!(m1, m2);
    let ch: i64 = sqlx::query_scalar("select count(*) from channel where system_for = $1::uuid")
        .bind(&agent)
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(ch, 1);
    let l2 = lease(&w, &agent, &op, &m2).await;
    sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
        .bind(&l2)
        .execute(&w)
        .await
        .unwrap();
    assert_eq!(
        job_state(&p, &j2).await,
        ("failed".into(), Some("no_result".into()), None)
    );
    assert!(inbox_read(&p, &m2).await);

    // 5. 집히지 않고 24시간 지난 회차 → sweep 이 skipped(expired) 로 닫고 inbox 도 읽음.
    let j3 = new_job(&p, &agent, 2).await;
    let m3 = open(&p, &j3).await.expect("round message");
    sqlx::query("update bg_job set not_before = now() - interval '25 hours' where id = $1::uuid")
        .bind(&j3)
        .execute(&p)
        .await
        .unwrap();
    close(&w).await.unwrap();
    assert_eq!(
        job_state(&p, &j3).await,
        ("skipped".into(), Some("expired".into()), None)
    );
    assert!(inbox_read(&p, &m3).await);
}
