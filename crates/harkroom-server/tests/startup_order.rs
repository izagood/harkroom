//! 진짜 바이너리를 띄워, 서버가 뜨자마자 도는 첫 예약 깨움에도 예약의 일과 위임이 적히는지 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use sqlx::PgPool;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 시험이 어떻게 끝나든 띄운 서버를 멈춘다.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn id(db: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind((*b).to_owned());
    }
    q.fetch_one(db).await.unwrap()
}

#[tokio::test]
async fn the_first_wake_after_start_carries_its_work_and_delegation() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let db = PgPool::connect(&url).await.unwrap();
    let agent = id(
        &db,
        "insert into account(handle, display_name, kind) values ('so-agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    let ch = id(
        &db,
        "insert into channel(name, kind) values ('so', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = id(
        &db,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &agent],
    )
    .await;
    let work = id(
        &db,
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
        &[&ch, &root, &agent],
    )
    .await;
    let delegation = id(
        &db,
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $1::uuid, now() + interval '1 hour') returning id::text",
        &[&root, &agent, &ch],
    )
    .await;
    // 서버가 뜨기 전에 이미 때가 된 예약.
    let line = id(
        &db,
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', \
                 jsonb_build_object('wake', jsonb_build_object('reason', 'x', 'delegationId', $4::text))) returning id::text",
        &[&ch, &agent, &root, &delegation],
    )
    .await;
    id(
        &db,
        "insert into agent_wake(account_id, channel_id, message_id, wake_at, auth_work_id) \
         values ($1::uuid, $2::uuid, $3::uuid, now() - interval '1 minute', $4::uuid) returning id::text",
        &[&agent, &ch, &line, &work],
    )
    .await;

    let log = std::env::temp_dir().join(format!("startup-order-{line}.log"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_harkroom-server"));
    for (k, _) in std::env::vars() {
        if k.starts_with("HARKROOM_") || k == "CLAIM_TOKEN_HASH" || k == "DATABASE_MIGRATE_URL" {
            cmd.env_remove(k);
        }
    }
    let mut server = Server(
        cmd.env("DATABASE_URL", &url)
            .env("DATABASE_WRITE_URL", &url)
            .env("PORT", "0")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );

    let until = Instant::now() + Duration::from_secs(40);
    let got: (Option<String>, Option<String>) = loop {
        let row = sqlx::query_as(
            "select auth_work_id::text, delegation_id::text from wake where message_id = $1::uuid and account_id = $2::uuid",
        )
        .bind(&line)
        .bind(&agent)
        .fetch_optional(&db)
        .await
        .unwrap();
        if let Some(row) = row {
            break row;
        }
        let exited = server.0.try_wait().unwrap();
        assert!(
            exited.is_none() && Instant::now() < until,
            "no wake (exit {exited:?}): {}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    drop(server);
    let _ = std::fs::remove_file(&log);
    assert_eq!(got, (Some(work), Some(delegation)));
}
