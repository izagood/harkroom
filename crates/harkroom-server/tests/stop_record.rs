//! `message.fail` 의 `canceled` 표지는 서버가 아는 멈춤이 있을 때만 남는다(실제 스키마). 없으면 표지만 빠진 보통 실패로 선다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::relay::{CancelOutcome, RelayHub, set_process_relay};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

/// 새 스레드 머리.
async fn thread(pool: &PgPool, channel: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(channel)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

struct Env {
    st: PostState,
    pool: PgPool,
    alice: Account,
    bot: Account,
    ch: String,
    op: String,
}

impl Env {
    async fn new() -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        let tag = uuid();
        let alice = mk(&pool, &format!("sr-alice-{tag}"), "human").await;
        let bot = agent(&pool, &format!("sr-bot-{tag}"), &alice).await;
        let ch = sqlx::query_scalar(
            "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
        )
        .bind(format!("sr-{tag}"))
        .bind(&alice.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let op = sqlx::query_scalar(
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'sr', md5(random()::text)) returning id::text",
        )
        .bind(&alice.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        Some(Self {
            st: PostState {
                read: pool.clone(),
                write: pool.clone(),
                implicit_ok: true,
            },
            pool,
            alice,
            bot,
            ch,
            op,
        })
    }

    /// 새 스레드 — 머리 글이 턴을 띄운 글이다.
    async fn root(&self) -> String {
        thread(&self.pool, &self.ch, &self.alice.id).await
    }

    /// `ago` 초 전에 시작한 턴의 임대.
    async fn lease(&self, root: &str, cause: &str, ago: i32) {
        sqlx::query(
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, created_at, expires_at) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() - make_interval(secs => $6), now() + interval '1 hour')",
        )
        .bind(&self.bot.id)
        .bind(&self.op)
        .bind(cause)
        .bind(&self.ch)
        .bind(root)
        .bind(f64::from(ago))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// `ago` 초 전에 적힌 멈춤 감사 줄.
    async fn stop(&self, ago: i32, detail: Value) {
        sqlx::query(
            "insert into audit_log (action, target, detail, at) \
             values ('agent.turn.canceled', $1, $2::jsonb, now() - make_interval(secs => $3))",
        )
        .bind(&self.bot.id)
        .bind(detail.to_string())
        .bind(f64::from(ago))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// `canceled` 를 실은 실패 글을 세우고, 선 글의 `failure` 칸을 읽는다.
    async fn fail(&self, root: &str, mention: &str) -> Value {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "body": "멈췄습니다", "retryable": true,
                           "what": "w", "reason": "r", "code": "canceled", "mentionId": mention });
        answer_fail(&self.st, &self.bot, &args, None, None, true)
            .await
            .expect("failure post");
        let meta: String = sqlx::query_scalar(
            "select meta::text from message where thread_root_id = $1::uuid and author_id = $2::uuid \
                and meta->>'kind' = 'failure' order by seq desc limit 1",
        )
        .bind(root)
        .bind(&self.bot.id)
        .fetch_one(&self.pool)
        .await
        .expect("the post always stands");
        serde_json::from_str::<Value>(&meta).unwrap()["failure"].clone()
    }
}

fn uuid() -> String {
    format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

/// 감사 줄로 맞춰 본다 — 이 턴의 줄만 근거다.
#[tokio::test]
async fn the_code_stays_only_with_a_stop_on_record() {
    let Some(e) = Env::new().await else { return };

    // 기록이 없다 — 표지만 빠지고 나머지 칸과 글은 그대로다.
    let r = e.root().await;
    e.lease(&r, &r, 60).await;
    let f = e.fail(&r, &r).await;
    assert_eq!(f, json!({ "retryable": true, "what": "w", "reason": "r" }));

    // 이 턴의 멈춤이 적혀 있다.
    let here = |root: &str| json!({ "channelId": e.ch, "threadRootId": root });
    e.stop(10, here(&r)).await;
    assert_eq!(e.fail(&r, &r).await["code"], "canceled");

    // 지난 턴·다른 스레드·다른 채널의 멈춤은 근거가 아니다.
    let r = e.root().await;
    e.lease(&r, &r, 60).await;
    e.stop(120, here(&r)).await;
    e.stop(10, here(&e.root().await)).await;
    e.stop(10, json!({ "channelId": e.alice.id, "threadRootId": r }))
        .await;
    assert!(e.fail(&r, &r).await.get("code").is_none());

    // 같은 글로 임대를 다시 받아도 처음 임대부터 본다.
    let r = e.root().await;
    e.lease(&r, &r, 60).await;
    e.stop(30, here(&r)).await;
    sqlx::query("update secret_turn_lease set ended_at = now() where cause_message_id = $1::uuid")
        .bind(&r)
        .execute(&e.pool)
        .await
        .unwrap();
    e.lease(&r, &r, 10).await;
    assert_eq!(e.fail(&r, &r).await["code"], "canceled");

    // 임대가 없으면 최근 것만 본다.
    let r = e.root().await;
    e.stop(3600, here(&r)).await;
    assert!(e.fail(&r, &r).await.get("code").is_none());
    e.stop(10, here(&r)).await;
    assert_eq!(e.fail(&r, &r).await["code"], "canceled");
}

/// 시킨 본인이 멈춘 줄은 그 글로 뜬 턴에만 듣는다.
#[tokio::test]
async fn a_requester_stop_counts_only_for_its_own_turn() {
    let Some(e) = Env::new().await else { return };
    let r = e.root().await;
    let other = e.root().await;
    e.lease(&r, &r, 60).await;
    let by = |cause: &str| json!({ "channelId": e.ch, "threadRootId": r, "via": "requester", "causeMessageId": cause });
    e.stop(10, by(&other)).await;
    assert!(e.fail(&r, &r).await.get("code").is_none());
    e.stop(10, by(&r)).await;
    assert_eq!(e.fail(&r, &r).await["code"], "canceled");
}

/// 감사 줄이 아직 없어도 허브가 멈춤 신호를 보냈으면 남는다 — `turn.cancel` 은 확인을 기다린 뒤에 감사 줄을 적는다.
#[tokio::test]
async fn a_sent_stop_counts_before_the_audit_row() {
    let Some(e) = Env::new().await else { return };
    let hub = RelayHub::new(None);
    set_process_relay(hub.clone());
    let _runner = hub.add_runner_as(&e.bot.id, "op/r", Arc::new(|_: &Value| true));
    let (r, quiet) = (e.root().await, e.root().await);
    e.lease(&r, &r, 60).await;
    e.lease(&quiet, &quiet, 60).await;
    let frame = json!({ "type": "announce", "caps": ["cancel"], "sessions": [{
        "sessionId": "s1", "agentAccountId": e.bot.id, "channelId": e.ch, "threadRootId": r,
        "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": true }] });
    hub.on_runner_frame(&e.bot.id, frame.as_object().unwrap());
    assert!(e.fail(&r, &r).await.get("code").is_none());
    assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
    assert_eq!(e.fail(&r, &r).await["code"], "canceled");
    assert!(e.fail(&quiet, &quiet).await.get("code").is_none());
}
