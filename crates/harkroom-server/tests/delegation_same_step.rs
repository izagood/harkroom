//! F3′ — 같은 담당을 다시 부를 때의 대체 문장(`delegate_supersede`)을 실제 스키마에서 본다.
//! - 켜짐(`$5 = true`, `HARKROOM_DELEGATION_QUEUE=on`): 같은 계획 단계(둘 다 단계 없음 포함)의 앞 의무만 대체한다. 단계가 다르거나
//!   한쪽만 단계가 있으면 앞 의무는 열린 채 남는다.
//! - 꺼짐(`$5 = false`): 지금처럼 단계와 상관없이 대체한다.
//! - r1: 이미 보고된(`reported`) 앞 의무는 어느 쪽이든 덮지 않는다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::delegation_queue::parse_same_step;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

fn supersede_sql() -> &'static str {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    Box::leak(
        golden["delegate_supersede"]
            .as_str()
            .unwrap()
            .to_owned()
            .into_boxed_str(),
    )
}

struct Env {
    pool: PgPool,
    ch: String,
    lead: String,
    agent: String,
}

impl Env {
    /// 새 스레드 하나.
    async fn root(&self, human: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.ch, human],
        )
        .await
    }

    /// 위임자 `lead` → 담당 `agent` 위임 하나(단계는 `step`). 돌려주는 것은 위임 id.
    async fn delegation(&self, root: &str, step: Option<&str>) -> String {
        let msg: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(&self.lead)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let id: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, plan_step_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate', $5) returning id::text",
        )
        .bind(&msg)
        .bind(&self.lead)
        .bind(&self.ch)
        .bind(root)
        .bind(step)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&id)
        .bind(&self.agent)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    async fn mark_reported(&self, delegation: &str) {
        sqlx::query(
            "update team_delegation_item set outcome = 'reported' where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// 새 위임 `fresh`(단계 `step`)를 세울 때의 대체 — 닫힌 앞 위임 id(정렬).
    async fn supersede(
        &self,
        root: &str,
        fresh: &str,
        same_step: bool,
        step: Option<&str>,
    ) -> Vec<String> {
        let mut v: Vec<String> = sqlx::query_scalar(supersede_sql())
            .bind(root)
            .bind(&self.agent)
            .bind(fresh)
            .bind(&self.lead)
            .bind(same_step)
            .bind(step)
            .fetch_all(&self.pool)
            .await
            .unwrap();
        v.sort_unstable();
        v
    }

    async fn state(&self, delegation: &str) -> (Option<String>, Option<String>) {
        sqlx::query_as(
            "select outcome, closed_reason from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    v.sort_unstable();
    v
}

const OPEN: (Option<String>, Option<String>) = (None, None);

fn superseded() -> (Option<String>, Option<String>) {
    (Some("closed".into()), Some("superseded".into()))
}

fn reported() -> (Option<String>, Option<String>) {
    (Some("reported".into()), None)
}

#[tokio::test]
async fn supersede_only_same_step_when_on_and_never_reported() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치 값 → `$5`.
    assert!(parse_same_step(Some("on")));
    assert!(!parse_same_step(Some("shadow")));
    assert!(!parse_same_step(None));

    let pool = PgPool::connect(&url).await.unwrap();
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('f3-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    const ACCOUNT: &str = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let human = one(&pool, ACCOUNT, &["f3_rs_human", "human"]).await;
    let lead = one(&pool, ACCOUNT, &["f3_rs_lead", "agent"]).await;
    let agent = one(&pool, ACCOUNT, &["f3_rs_agent", "agent"]).await;
    let e = Env {
        pool,
        ch,
        lead,
        agent,
    };

    // ① 켜짐 · 같은 단계 → 대체.
    let root = e.root(&human).await;
    let prev = e.delegation(&root, Some("s1")).await;
    let fresh = e.delegation(&root, Some("s1")).await;
    assert_eq!(
        e.supersede(&root, &fresh, true, Some("s1")).await,
        sorted(&[&prev])
    );
    assert_eq!(e.state(&prev).await, superseded());
    assert_eq!(e.state(&fresh).await, OPEN);

    // ② 켜짐 · 다른 단계 → 둘 다 열림.
    let root = e.root(&human).await;
    let prev = e.delegation(&root, Some("s1")).await;
    let fresh = e.delegation(&root, Some("s2")).await;
    assert!(
        e.supersede(&root, &fresh, true, Some("s2"))
            .await
            .is_empty()
    );
    assert_eq!(e.state(&prev).await, OPEN);
    assert_eq!(e.state(&fresh).await, OPEN);

    // ③ 켜짐 · 한쪽만 단계가 있음 → 둘 다 열림(어느 방향이든).
    let root = e.root(&human).await;
    let stepped = e.delegation(&root, Some("s3")).await;
    let bare = e.delegation(&root, None).await;
    assert!(e.supersede(&root, &bare, true, None).await.is_empty());
    let fresh = e.delegation(&root, Some("s4")).await;
    assert!(
        e.supersede(&root, &fresh, true, Some("s4"))
            .await
            .is_empty()
    );
    for d in [&stepped, &bare, &fresh] {
        assert_eq!(e.state(d).await, OPEN);
    }

    // ④ 켜짐 · 둘 다 단계 없음 → 대체(같은 단계로 본다).
    let root = e.root(&human).await;
    let prev = e.delegation(&root, None).await;
    let fresh = e.delegation(&root, None).await;
    assert_eq!(
        e.supersede(&root, &fresh, true, None).await,
        sorted(&[&prev])
    );
    assert_eq!(e.state(&prev).await, superseded());

    // ⑤ 꺼짐 · 다른 단계라도 지금처럼 대체.
    let root = e.root(&human).await;
    let a = e.delegation(&root, Some("s1")).await;
    let b = e.delegation(&root, None).await;
    let fresh = e.delegation(&root, Some("s2")).await;
    assert_eq!(
        e.supersede(&root, &fresh, false, Some("s2")).await,
        sorted(&[&a, &b])
    );
    assert_eq!(e.state(&a).await, superseded());
    assert_eq!(e.state(&b).await, superseded());

    // ⑥ r1 · 보고된 앞 의무는 켜짐(같은 단계)·꺼짐 어느 쪽이든 그대로 — 열린 것만 닫힌다.
    for on in [true, false] {
        let root = e.root(&human).await;
        let done = e.delegation(&root, Some("s5")).await;
        e.mark_reported(&done).await;
        let open = e.delegation(&root, Some("s5")).await;
        let fresh = e.delegation(&root, Some("s5")).await;
        assert_eq!(
            e.supersede(&root, &fresh, on, Some("s5")).await,
            sorted(&[&open]),
            "same_step={on}"
        );
        assert_eq!(e.state(&done).await, reported(), "same_step={on}");
        assert_eq!(e.state(&open).await, superseded(), "same_step={on}");
        assert_eq!(e.state(&fresh).await, OPEN, "same_step={on}");
    }
}
