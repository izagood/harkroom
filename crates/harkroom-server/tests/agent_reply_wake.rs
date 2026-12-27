//! 에이전트 답글 깨움 걷기(`core::agent_reply_wake`, V8)의 두 읽기 문장을 실제 스키마에서 본다: 의무 읽기([`DUTY_SQL`])가 그
//! 스레드·그 머리 주인·그 작성자의 열린·보고된 의무만 세는지, 부름 읽기([`CALLED_SQL`])가 그 스레드에서 머리 주인이 그 작성자를
//! 의무 없이 부른 줄만 세는지(방향·스레드가 다르면 세지 않는다), 그리고 그 둘로 꼴이 갈리는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::agent_reply_wake::{CALLED_SQL, DUTY_SQL, Shape};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

struct Env {
    pool: PgPool,
    ch: String,
}

impl Env {
    async fn account(&self, handle: &str) -> String {
        one(
            &self.pool,
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            &[handle],
        )
        .await
    }

    async fn message(&self, author: &str, root: Option<&str>) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(author)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 위임 하나(담당 한 명)를 그 결말로 세운다.
    async fn delegation(&self, root: &str, lead: &str, to: &str, outcome: Option<&str>) {
        let msg = self.message(lead, Some(root)).await;
        let id = one(
            &self.pool,
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
            &[&msg, lead, &self.ch, root],
        )
        .await;
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_reason, closed_at) \
             values ($1::uuid, $2::uuid, $3, case when $3 = 'closed' then 'idle' end, case when $3 = 'closed' then now() end)",
        )
        .bind(&id)
        .bind(to)
        .bind(outcome)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// 의무 없는 부름 한 줄(암묵 위임 기록 — 서버가 적는 꼴 그대로 `shadow`).
    async fn call(&self, root: &str, from: &str, to: &str) {
        let msg = self.message(from, Some(root)).await;
        sqlx::query(
            "insert into delegation_implicit_log(message_id, channel_id, thread_root_id, delegator_account_id, \
                 delegate_account_id, verdict, mode, short_question, body_chars) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, 'open', 'shadow', false, 1)",
        )
        .bind(&msg)
        .bind(&self.ch)
        .bind(root)
        .bind(from)
        .bind(to)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn read(&self, sql: &'static str, root: &str, owner: &str, author: &str) -> bool {
        sqlx::query_scalar(sql)
            .bind(root)
            .bind(owner)
            .bind(author)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// 보통 글(결과 글 아님)의 꼴 — `decide` 와 같은 순서로 읽는다.
    async fn plain_shape(&self, root: &str, owner: &str, author: &str) -> Shape {
        let duty = self.read(DUTY_SQL, root, owner, author).await;
        let called = !duty && self.read(CALLED_SQL, root, owner, author).await;
        Shape::of(false, false, duty, called)
    }
}

#[tokio::test]
async fn the_two_reads_tell_the_reply_shapes_apart() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('arw-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    let e = Env { pool, ch };
    let owner = e.account("arw-owner").await;
    let worker = e.account("arw-worker").await;
    let reported = e.account("arw-reported").await;
    let closed = e.account("arw-closed").await;
    let called = e.account("arw-called").await;
    let stranger = e.account("arw-stranger").await;
    let root = e.message(&owner, None).await;
    let other_root = e.message(&owner, None).await;

    e.delegation(&root, &owner, &worker, None).await;
    e.delegation(&root, &owner, &reported, Some("reported"))
        .await;
    e.delegation(&root, &owner, &closed, Some("closed")).await;
    e.call(&root, &owner, &called).await;
    // 방향이 반대인 부름(그 작성자가 머리 주인을 불렀다)과 다른 스레드의 부름은 세지 않는다.
    e.call(&root, &stranger, &owner).await;
    e.call(&other_root, &owner, &stranger).await;
    // 다른 위임자가 그 스레드에서 준 의무도 세지 않는다.
    e.delegation(&root, &worker, &stranger, None).await;

    // 의무 읽기: 열림·보고됨만.
    assert!(e.read(DUTY_SQL, &root, &owner, &worker).await);
    assert!(e.read(DUTY_SQL, &root, &owner, &reported).await);
    assert!(!e.read(DUTY_SQL, &root, &owner, &closed).await);
    assert!(!e.read(DUTY_SQL, &root, &owner, &called).await);
    assert!(!e.read(DUTY_SQL, &root, &owner, &stranger).await);
    assert!(!e.read(DUTY_SQL, &other_root, &owner, &worker).await);

    // 부름 읽기: 그 스레드에서 머리 주인 → 그 작성자 줄만.
    assert!(e.read(CALLED_SQL, &root, &owner, &called).await);
    assert!(!e.read(CALLED_SQL, &root, &owner, &stranger).await);
    assert!(!e.read(CALLED_SQL, &root, &owner, &worker).await);
    assert!(!e.read(CALLED_SQL, &other_root, &owner, &called).await);
    assert!(e.read(CALLED_SQL, &other_root, &owner, &stranger).await);

    // 꼴: 담당의 보통 글 · 알리기 부름의 답글 · 무관한 글(닫힌 위임의 담당 포함).
    assert_eq!(e.plain_shape(&root, &owner, &worker).await, Shape::OpenDuty);
    assert_eq!(
        e.plain_shape(&root, &owner, &reported).await,
        Shape::OpenDuty
    );
    assert_eq!(
        e.plain_shape(&root, &owner, &called).await,
        Shape::CalledNoDuty
    );
    assert_eq!(e.plain_shape(&root, &owner, &stranger).await, Shape::NoDuty);
    assert_eq!(e.plain_shape(&root, &owner, &closed).await, Shape::NoDuty);
}
