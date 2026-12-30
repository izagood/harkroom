//! 남은 턴 임대가 새 턴을 막지 않는가(실제 Postgres). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! - 옛 기기의 러너가 끝난 것을 확인했으면, 묻는 기기가 잡은 줄이 없어도 임대를 넘긴다. 확인하지 못하면 넘기지 않는다.
//! - 물러나는 러너가 되돌린 부름은 다음 러너가 새 임대로 이어받는다. 닫힌 부름은 되살아나지 않고, 되풀이에는 상한이 있다.
//!
//! 프로세스 허브·되돌리기 켬은 프로세스 전역이라 파일을 나눈다.
use harkroom_server::core::operator_hub::{OperatorHub, set_process_hub};
use harkroom_server::core::turn_lease::{
    HANDBACK_MAX, Issue, Issued, enable_handback, end, hand_back, issue_with,
};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct World {
    pool: PgPool,
    human: String,
    agent: String,
    op1: String,
    op2: String,
    channel: String,
}

async fn world(tag: &str) -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let account = "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let human = one(&pool, account, &[&format!("{tag}_human"), "human"]).await;
    let agent = one(&pool, account, &[&format!("{tag}_agent"), "agent"]).await;
    let op = "insert into operator(owner_account_id, name, token_hash) \
         values ($1::uuid, $2, md5(random()::text)) returning id::text";
    let op1 = one(&pool, op, &[&human, &format!("{tag}-1")]).await;
    let op2 = one(&pool, op, &[&human, &format!("{tag}-2")]).await;
    let channel = one(
        &pool,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &[tag],
    )
    .await;
    Some(World {
        pool,
        human,
        agent,
        op1,
        op2,
        channel,
    })
}

impl World {
    /// 사람이 쓴 뿌리 글 하나와, 그 글로 에이전트를 부른 깨움 행(1분 전).
    async fn called(&self) -> String {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) \
             values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
            &[&self.channel, &self.human],
        )
        .await;
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[&self.agent, &m],
        )
        .await;
        m
    }

    async fn beat(&self, lease: &str, ago: &str) {
        run(
            &self.pool,
            "update secret_turn_lease set last_renewed_at = now() - $2::interval where id = $1::uuid",
            &[lease, ago],
        )
        .await;
    }

    async fn holds_thread(&self, root: &str, holder: &str, op: &str) {
        run(
            &self.pool,
            "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, work_key, holder, expires_at, operator_id) \
             values ($1::uuid, $2::uuid, $3::uuid, '', $4, now() + interval '90 seconds', $5::uuid) \
             on conflict (agent_id, channel_id, thread_root_id, work_key) do update \
               set holder = excluded.holder, expires_at = excluded.expires_at, operator_id = excluded.operator_id",
            &[&self.agent, &self.channel, root, holder, op],
        )
        .await;
    }

    async fn ask(&self, op: &str, cause: &str, holder: &str, handover: bool) -> Issue {
        issue_with(&self.pool, &self.agent, op, cause, Some(holder), handover)
            .await
            .unwrap()
    }
}

fn ok(i: Issue) -> Issued {
    match i {
        Issue::Ok(x) => x,
        other => panic!("expected a lease, got {other:?}"),
    }
}

/// 옛 기기가 배정에서 빠져 임대를 못 끝낸 부름 — 묻는 기기에 잡은 줄이 없다.
#[tokio::test]
async fn a_lease_left_on_another_device_moves_only_once_its_runner_is_known_gone() {
    let Some(w) = world("left").await else {
        return;
    };
    let hub = OperatorHub::new();
    set_process_hub(hub.clone());
    let m = w.called().await;
    let a = ok(w.ask(&w.op1, &m, "h1", true).await);
    w.beat(&a.lease_id, "6 minutes 1 second").await;
    // 만료까지 지났다 — 만료는 턴이 멈췄다는 뜻이 아니다(긴 턴은 임대보다 오래 돈다).
    run(
        &w.pool,
        "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
        &[&a.lease_id],
    )
    .await;
    w.holds_thread(&m, "h2", &w.op2).await;

    let refused = |why: &'static str| {
        let (w, m) = (&w, m.clone());
        async move {
            assert_eq!(
                w.ask(&w.op2, &m, "h2", true).await,
                Issue::LeaseUsed,
                "{why}"
            );
        }
    };
    refused("옛 기기가 꺼져 있다 — 멈췄는지 모른다").await;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = hub.add_operator(&w.op1, tx);
    refused("붙었지만 떠 있는 러너를 아직 알리지 않았다").await;
    hub.on_operator_message(
        &reg,
        &format!(
            r#"{{"type":"hello","protocol":1,"capabilities":{{}},"runners":[{{"agentId":"{}","runnerId":"r1","pid":1}}],"sessions":[]}}"#,
            w.agent
        ),
    );
    refused("옛 러너가 아직 돈다").await;
    hub.on_operator_message(
        &reg,
        &format!(
            r#"{{"type":"runner.exited","runnerId":"r1","code":null,"agentId":"{}","unconfirmed":true}}"#,
            w.agent
        ),
    );
    refused("옛 러너가 끝났는지 기기도 모른다").await;
    hub.on_operator_message(&reg, r#"{"type":"runner.exited","runnerId":"r1","code":0}"#);

    // 끝난 것을 알아도 나머지 조건은 그대로다.
    assert_eq!(
        w.ask(&w.op2, &m, "h2", false).await,
        Issue::LeaseUsed,
        "스위치 꺼짐"
    );
    assert_eq!(
        w.ask(&w.op2, &m, "h9", true).await,
        Issue::LeaseUsed,
        "스레드를 쥔 러너가 아니다"
    );
    w.beat(&a.lease_id, "5 minutes 50 seconds").await;
    refused("박동이 신선하다").await;
    w.beat(&a.lease_id, "6 minutes 1 second").await;

    let b = ok(w.ask(&w.op2, &m, "h2", true).await);
    let r = b.reissue.expect("reissue");
    assert_eq!(
        (r.old_lease_id.as_str(), r.via),
        (a.lease_id.as_str(), "device_handover")
    );
    let live = one(
        &w.pool,
        "select count(*)::text from secret_turn_lease where cause_message_id = $1::uuid and ended_at is null",
        &[&m],
    )
    .await;
    assert_eq!(live, "1");
}

/// 재시도를 기다리던 부름 — 러너가 물러나며 되돌리면 다음 러너가 이어받는다.
#[tokio::test]
async fn a_handed_back_call_is_picked_up_by_the_next_runner_but_never_revived() {
    let Some(w) = world("back").await else {
        return;
    };
    // 되돌리기가 꺼진 서버(칸의 권한이 없다)에서는 보통 끝내기다.
    let off = w.called().await;
    let a = ok(w.ask(&w.op1, &off, "h1", true).await);
    assert!(
        hand_back(&w.pool, &a.lease_id, &a.token, &w.agent)
            .await
            .unwrap()
    );
    assert_eq!(w.ask(&w.op1, &off, "h2", true).await, Issue::LeaseUsed);
    enable_handback();

    // 보통 끝난 턴은 다시 주지 않는다.
    let done = w.called().await;
    let a = ok(w.ask(&w.op1, &done, "h1", true).await);
    assert!(end(&w.pool, &a.lease_id, &a.token, &w.agent).await.unwrap());
    assert_eq!(w.ask(&w.op1, &done, "h2", true).await, Issue::LeaseUsed);

    // 되돌린 부름은 다른 기기도 바로 이어받는다. 앞 임대에 묶인 승인은 잇지 않는다(`reissue` 없음).
    let m = w.called().await;
    let a = ok(w.ask(&w.op1, &m, "h1", true).await);
    assert!(
        !hand_back(&w.pool, &a.lease_id, "wrong", &w.agent)
            .await
            .unwrap(),
        "남의 토큰"
    );
    assert!(
        hand_back(&w.pool, &a.lease_id, &a.token, &w.agent)
            .await
            .unwrap()
    );
    let b = ok(w.ask(&w.op2, &m, "h2", true).await);
    assert!(b.reissue.is_none());
    assert_eq!(
        w.ask(&w.op1, &m, "h1", true).await,
        Issue::LeaseUsed,
        "되돌리기 하나에 새 임대 하나"
    );
    assert!(end(&w.pool, &b.lease_id, &b.token, &w.agent).await.unwrap());
    assert_eq!(w.ask(&w.op1, &m, "h1", true).await, Issue::LeaseUsed);

    // 그 사이 사람이 멈췄거나 처리돼 부름이 닫혔으면 되살아나지 않는다.
    let stopped = w.called().await;
    let a = ok(w.ask(&w.op1, &stopped, "h1", true).await);
    assert!(
        hand_back(&w.pool, &a.lease_id, &a.token, &w.agent)
            .await
            .unwrap()
    );
    run(
        &w.pool,
        "update wake set state = 'done' where message_id = $1::uuid",
        &[&stopped],
    )
    .await;
    assert_eq!(w.ask(&w.op1, &stopped, "h2", true).await, Issue::NotInvoked);

    // 되돌리기만 되풀이하면 상한에서 멎는다.
    let looped = w.called().await;
    for _ in 0..=HANDBACK_MAX {
        let a = ok(w.ask(&w.op1, &looped, "h1", true).await);
        assert!(
            hand_back(&w.pool, &a.lease_id, &a.token, &w.agent)
                .await
                .unwrap()
        );
    }
    assert_eq!(w.ask(&w.op1, &looped, "h1", true).await, Issue::LeaseUsed);
}
