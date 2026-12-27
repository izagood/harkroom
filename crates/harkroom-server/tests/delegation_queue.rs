//! 줄 세우기 그림자(`core::delegation_queue`, DQ1)를 실제 스키마에서 본다: 직전 읽기가 대체 문장(`delegate_supersede`)이 닫을 수
//! 있는 행의 윗집합을 고르고 실제로 닫힌 것만 세는지, 열림·보고됨과 「턴이 돌고 있었다」 표지가 맞는지, 아무것도 고치지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::delegation_queue::{
    DELEGATION_QUEUE_PRIVILEGES, KIND_DELEGATION_QUEUE, event, peek_with, replaced,
};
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
    async fn account(&self, handle: &str, kind: &str) -> String {
        one(
            &self.pool,
            "insert into account(handle, display_name, kind, login_id) \
             values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
            &[handle, kind],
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

    /// 위임 하나(담당 한 명). 돌려주는 것: (위임 id, 위임 글 id).
    async fn delegation(&self, root: &str, lead: &str, to: &str) -> (String, String) {
        let msg = self.message(lead, Some(root)).await;
        let id = one(
            &self.pool,
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
            &[&msg, lead, &self.ch, root],
        )
        .await;
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&id)
        .bind(to)
        .execute(&self.pool)
        .await
        .unwrap();
        (id, msg)
    }

    async fn outcome(&self, delegation: &str) -> Option<String> {
        sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn peek_matches_what_the_supersede_closes_and_changes_nothing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, DELEGATION_QUEUE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "role lacks {missing:?}");

    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('dq-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    let e = Env { pool, ch };
    let human = e.account("dq-human", "human").await;
    let lead = e.account("dq-lead", "agent").await;
    let other_lead = e.account("dq-lead2", "agent").await;
    let agent = e.account("dq-agent", "agent").await;
    let op = one(
        &e.pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'dq', 'dq-op-hash') returning id::text",
        &[&human],
    )
    .await;
    let root = e.message(&human, None).await;
    let other_root = e.message(&human, None).await;

    // 0 열림 + 그 글의 턴이 돌고 있음 · 1 보고됨 · 2 이미 닫힘(안 고른다) · 3 다른 위임자(안 고른다) · 4 다른 스레드(안 고른다)
    let (open, open_msg) = e.delegation(&root, &lead, &agent).await;
    let (reported, _) = e.delegation(&root, &lead, &agent).await;
    let (closed, _) = e.delegation(&root, &lead, &agent).await;
    let (foreign, _) = e.delegation(&root, &other_lead, &agent).await;
    let (elsewhere, _) = e.delegation(&other_root, &lead, &agent).await;
    sqlx::query(
        "update team_delegation_item set outcome = 'reported' where delegation_id = $1::uuid",
    )
    .bind(&reported)
    .execute(&e.pool)
    .await
    .unwrap();
    sqlx::query(
        "update team_delegation_item set outcome = 'closed', closed_reason = 'idle', closed_at = now() \
          where delegation_id = $1::uuid",
    )
    .bind(&closed)
    .execute(&e.pool)
    .await
    .unwrap();
    one(
        &e.pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ('dq-t1', $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes') returning id::text",
        &[&agent, &op, &open_msg, &e.ch, &root],
    )
    .await;

    let peeked = peek_with(&e.pool, &root, &agent, &lead).await.unwrap();
    let mut ids: Vec<&str> = peeked.iter().map(|p| p.delegation_id.as_str()).collect();
    ids.sort_unstable();
    let mut want = [open.as_str(), reported.as_str()];
    want.sort_unstable();
    assert_eq!(ids, want);
    let p_open = peeked.iter().find(|p| p.delegation_id == open).unwrap();
    assert!(p_open.open && p_open.turn_live && !p_open.thread_busy);
    assert_eq!(p_open.channel_id, e.ch);
    assert!(p_open.age_secs >= 0);
    let p_rep = peeked.iter().find(|p| p.delegation_id == reported).unwrap();
    assert!(!p_rep.open && !p_rep.turn_live);

    // 스레드 임대가 살아 있으면 표지가 선다(원인 글이 달라도).
    sqlx::query(
        "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, holder, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'h', now() + interval '90 seconds')",
    )
    .bind(&agent)
    .bind(&e.ch)
    .bind(&root)
    .execute(&e.pool)
    .await
    .unwrap();
    let busy = peek_with(&e.pool, &root, &agent, &lead).await.unwrap();
    assert!(busy.iter().all(|p| p.thread_busy));

    // 읽기는 아무것도 고치지 않는다.
    assert_eq!(e.outcome(&open).await, None);
    assert_eq!(e.outcome(&reported).await.as_deref(), Some("reported"));

    // 진짜 대체 문장(골든)은 직전에 읽은 행 가운데 **열린 것만** 닫는다(r1 — 보고된 것은 덮지 않는다). 새 위임은 대체에서 빠진다.
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let supersede: &'static str = Box::leak(
        golden["delegate_supersede"]
            .as_str()
            .unwrap()
            .to_owned()
            .into_boxed_str(),
    );
    let (fresh, _) = e.delegation(&root, &lead, &agent).await;
    let mut closed_now: Vec<String> = sqlx::query_scalar(supersede)
        .bind(&root)
        .bind(&agent)
        .bind(&fresh)
        .bind(&lead)
        .bind(false)
        .bind(None::<&str>)
        .fetch_all(&e.pool)
        .await
        .unwrap();
    closed_now.sort_unstable();
    assert_eq!(closed_now, vec![open.clone()]);
    let counted = replaced(&peeked, &closed_now);
    assert_eq!(counted.len(), 1);
    assert_eq!(e.outcome(&reported).await.as_deref(), Some("reported"));
    let ev = event(p_open, &agent, &root);
    assert_eq!(ev.kind, KIND_DELEGATION_QUEUE);
    assert_eq!(ev.detail.unwrap()["prev"], "open");

    // 남의 위임·다른 스레드·이미 닫힌 것·새 위임은 그대로다.
    assert_eq!(e.outcome(&foreign).await, None);
    assert_eq!(e.outcome(&elsewhere).await, None);
    assert_eq!(e.outcome(&fresh).await, None);
    assert_eq!(e.outcome(&closed).await.as_deref(), Some("closed"));
    // 대체 뒤에 읽히는 것은 보고된 앞 의무와 새 위임 둘이다.
    let after = peek_with(&e.pool, &root, &agent, &lead).await.unwrap();
    let mut left: Vec<&str> = after.iter().map(|p| p.delegation_id.as_str()).collect();
    left.sort_unstable();
    let mut want_left = [reported.as_str(), fresh.as_str()];
    want_left.sort_unstable();
    assert_eq!(left, want_left);
}
