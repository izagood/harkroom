//! 모델 회사의 429 로 접은 부름(`message.fail` 의 `rate_limited`)이 대기 줄과 예약으로 이어지는지 실제 스키마에서 본다:
//! 간격은 서버가 벌린다 · 구독 한도 표지는 적지 않는다 · 예약을 못 세우면 실패로 닫는다 · 두 사람의 일은 섞이지 않는다 ·
//! 시킨 사람과 소유자의 멈추기. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::relay::{CancelOutcome, RelayHub, set_process_relay};
use harkroom_server::core::turn_settle::{settle_canceled_turn, settle_canceled_turn_of};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

struct Env {
    pool: PgPool,
    st: PostState,
    alice: String,
    bob: String,
    mate: Account,
    op: String,
    ch: String,
    root: String,
}

async fn env(url: &str, mode: &str) -> Env {
    // SAFETY: 시험마다 프로세스가 하나이고, 스위치를 읽기 전에 적는다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", mode) };
    let pool = PgPool::connect(url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["rl-alice"]).await;
    let bob = one(&pool, HUMAN, &["rl-bob"]).await;
    let id = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('rl-mate', 'rl-mate', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
        &[&id, &alice],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'rl-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('rl-ch', 'standard', 'public', $1::uuid) returning id::text",
        &[&alice],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&ch, &alice],
    )
    .await;
    Env {
        st: PostState {
            read: pool.clone(),
            write: pool.clone(),
            implicit_ok: true,
        },
        pool,
        alice,
        bob,
        mate: Account {
            id,
            handle: "rl-mate".into(),
            display_name: "rl-mate".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        },
        op,
        ch,
        root,
    }
}

impl Env {
    /// 러너가 429 로 접는다 — 도구 답의 JSON.
    async fn fold(&self, cause: Option<&str>) -> Value {
        let mut args = json!({ "channelId": self.ch, "threadRootId": self.root, "body": "429", "retryable": true,
            "code": "rate_limited", "what": "AI 서비스가 요청을 받지 않아(429) 답하지 못했다" });
        if let Some(c) = cause {
            args["mentionId"] = json!(c);
        }
        let out = answer_fail(&self.st, &self.mate, &args, None, None, true)
            .await
            .expect("answer");
        let v: Value = serde_json::from_str(&out).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// 대기 줄 — (번째, 깨울 때까지 초), 선 차례로.
    async fn lines(&self) -> Vec<(i64, i64)> {
        sqlx::query_as(
            "select (m.meta->'wake'->>'quotaRetry')::int8, \
                    round(extract(epoch from ((m.meta->'wake'->>'wakeAt')::timestamptz - m.created_at)))::int8 \
               from message m where m.thread_root_id = $1::uuid and m.meta->'wake'->>'quotaWait' = 'rate_limit' order by m.seq",
        )
        .bind(&self.root)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(&self.root)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// 실패 글 수.
    async fn failures(&self) -> i64 {
        self.count("select count(*) from message where thread_root_id = $1::uuid and meta->>'kind' = 'failure'")
            .await
    }

    /// 걸려 있는 예약 수.
    async fn pending(&self) -> i64 {
        self.count(
            "select count(*) from agent_wake k join message m on m.id = k.message_id \
              where m.thread_root_id = $1::uuid and k.fired_at is null and k.canceled_at is null",
        )
        .await
    }

    async fn fire(&self) {
        exec(
            &self.pool,
            "update agent_wake set fired_at = now() where account_id = $1::uuid and fired_at is null",
            &[&self.mate.id],
        )
        .await;
    }

    /// 넘겨받은 일 하나.
    async fn handed(&self) -> String {
        let m = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{\"kind\":\"delegation\",\"delegation\":{\"open\":[]}}') returning id::text",
            &[&self.ch, &self.alice, &self.root],
        )
        .await;
        let d = one(
            &self.pool,
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
            &[&m, &self.alice, &self.ch, &self.root],
        )
        .await;
        exec(
            &self.pool,
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
            &[&d, &self.mate.id],
        )
        .await;
        d
    }

    async fn outcome(&self, d: &str) -> Option<String> {
        sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(d)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 가 시킨 턴 하나 — 그 원인 글. 임대에 일과 시킨 사람을 적는다.
    async fn turn(&self, who: &str) -> (String, String) {
        let cause = one(
            &self.pool,
            "insert into message(channel_id, author_id, thread_root_id, body, kind) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text",
            &[&self.ch, who, &self.root],
        )
        .await;
        let work = one(
            &self.pool,
            "with g as (select gen_random_uuid() as id) \
             insert into auth_work(id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
             select g.id, g.id, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid from g returning id::text",
            &[who, &cause, &self.ch, &self.root, &self.mate.id],
        )
        .await;
        exec(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, \
                                           auth_work_id, shadow_principal_id, shadow_principal_branch) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '10 minutes', $6::uuid, $7::uuid, 'same')",
            &[&self.mate.id, &self.op, &cause, &self.ch, &self.root, &work, who],
        )
        .await;
        (cause, work)
    }
}

macro_rules! url {
    () => {
        match std::env::var("HARKROOM_TEST_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
                return;
            }
        }
    };
}

/// 접을 때마다 1분 → 2분 → … → 한 시간으로 벌어지고, 넘겨받은 일은 열린 채이며 실패 글은 서지 않는다. 한 시간을 넘긴 뒤 머리 주인에게 알림 글이 한 번 간다.
#[tokio::test]
async fn each_fold_waits_longer_and_tells_a_person_once() {
    let e = env(&url!(), "on").await;
    let d = e.handed().await;
    let (cause, _) = e.turn(&e.alice).await;
    for n in 1..=9 {
        assert_eq!(
            e.fold(Some(&cause)).await,
            json!({ "waiting": true, "already": false }),
            "{n}"
        );
        // 이미 걸려 있으면 하나 더 세우지 않는다.
        assert_eq!(e.fold(Some(&cause)).await["already"], true, "{n}");
        assert_eq!(e.pending().await, 1, "{n}");
        assert_eq!(e.failures().await, 0, "{n}");
        // 담당의 일이 열려 있어도 알림은 사람 칸에 서고, 머리 주인의 알림함에 들어간다.
        assert_eq!(
            e.count(
                "select count(*) from message m join inbox i on i.message_id = m.id \
                   join message r on r.id = m.thread_root_id and r.author_id = i.account_id \
                  where m.thread_root_id = $1::uuid and m.meta->>'kind' = 'waitNote' and m.lane = 'human'"
            )
            .await,
            i64::from(n >= 7),
            "{n}"
        );
        assert_eq!(e.outcome(&d).await, None, "{n}");
        e.fire().await;
    }
    let want = [60, 120, 240, 480, 960, 1920, 3600, 3600, 3600];
    let got = e.lines().await;
    assert_eq!(got.len(), want.len());
    for (i, (n, secs)) in got.iter().enumerate() {
        assert_eq!(*n, i as i64 + 1);
        assert!((secs - want[i]).abs() <= 2, "{got:?}");
    }
    // 같은 글로 새 허가를 한 번 더 받게 하는 구독 한도 표지는 서지 않는다.
    assert_eq!(
        e.count("select count(*) from secret_turn_lease where thread_root_id = $1::uuid and limit_noted_at is not null").await,
        0
    );
    // 앞 줄이 깨운 지 오래면(깨어난 턴이 그동안 일했다) 다시 1분부터다.
    exec(
        &e.pool,
        "update agent_wake set wake_at = now() - interval '31 minutes' where account_id = $1::uuid",
        &[&e.mate.id],
    )
    .await;
    e.fold(Some(&cause)).await;
    assert_eq!(e.lines().await.last().unwrap().0, 1);
}

/// 예약을 못 세우면 대기 줄도 없고, 실패 글이 서서 넘겨받은 일을 닫는다 — 조용히 사라지지 않는다.
#[tokio::test]
async fn a_failed_reservation_closes_loudly() {
    let e = env(&url!(), "on").await;
    let d = e.handed().await;
    exec(
        &e.pool,
        "create function rl_no() returns trigger language plpgsql as $$ begin raise exception 'no'; end $$",
        &[],
    )
    .await;
    exec(
        &e.pool,
        "create trigger rl_no before insert on agent_wake for each row execute function rl_no()",
        &[],
    )
    .await;
    let out = e.fold(None).await;
    assert!(out["message"]["id"].is_string(), "{out}");
    assert!(e.lines().await.is_empty());
    assert_eq!((e.pending().await, e.failures().await), (0, 1));
    assert_eq!(e.outcome(&d).await.as_deref(), Some("failed"));
}

/// 한도 대기가 꺼져 있으면 아무 글도 세우지 않고 거절한다 — 러너가 스스로 다시 한다.
#[tokio::test]
async fn switched_off_it_refuses_without_a_post() {
    let e = env(&url!(), "off").await;
    let d = e.handed().await;
    assert_eq!(e.fold(None).await["error"]["code"], "wait_off");
    assert!(e.lines().await.is_empty());
    assert_eq!((e.pending().await, e.failures().await), (0, 0));
    assert_eq!(e.outcome(&d).await, None);
}

/// 한 스레드에서 두 사람의 일이 함께 429 에 걸리면 줄이 따로 서고, 서로의 간격을 벌리지 않는다. 시킨 사람이 멈추면 그 사람의 것만 닫힌다.
#[tokio::test]
async fn two_peoples_waits_stay_apart_and_each_stops_their_own() {
    let url = url!();
    harkroom_server::core::wake_origin::enable();
    harkroom_server::core::principal_shadow::enable();
    let e = env(&url, "on").await;
    let (a, a_work) = e.turn(&e.alice).await;
    let (b, b_work) = e.turn(&e.bob).await;
    for _ in 0..2 {
        assert_eq!(e.fold(Some(&a)).await["already"], false);
        assert_eq!(e.fold(Some(&b)).await["already"], false);
        assert_eq!(e.pending().await, 2);
        if e.lines().await.len() == 2 {
            e.fire().await;
        }
    }
    let n: Vec<_> = e.lines().await.iter().map(|l| l.0).collect();
    assert_eq!(n, [1, 1, 2, 2]);
    settle_canceled_turn_of(&e.pool, &e.root, &e.mate.id, "", &e.bob).await;
    let left: Vec<(String, String)> = sqlx::query_as(
        "select k.auth_work_id::text, m.shadow_principal_id::text from agent_wake k join message m on m.id = k.message_id \
          where k.fired_at is null and k.canceled_at is null",
    )
    .fetch_all(&e.pool)
    .await
    .unwrap();
    assert_eq!(left, [(a_work, e.alice.clone())]);
    assert_ne!(left[0].0, b_work);
}

/// 시킨 사람이 빈 줄은 시킨 사람의 멈추기로 닫지 않는다(다른 사람의 일일 수 있다). 소유자의 멈추기는 닫는다.
#[tokio::test]
async fn a_line_with_no_known_asker_is_closed_by_the_owner_only() {
    let url = url!();
    harkroom_server::core::wake_origin::enable();
    harkroom_server::core::principal_shadow::enable();
    let e = env(&url, "on").await;
    let (b, _) = e.turn(&e.bob).await;
    e.fold(Some(&b)).await;
    exec(
        &e.pool,
        "update message set shadow_principal_id = null where thread_root_id = $1::uuid and meta->'wake' ? 'quotaWait'",
        &[&e.root],
    )
    .await;
    settle_canceled_turn_of(&e.pool, &e.root, &e.mate.id, "", &e.bob).await;
    assert_eq!(e.pending().await, 1);
    settle_canceled_turn(&e.pool, &e.root, &e.mate.id, "").await;
    assert_eq!(e.pending().await, 0);
}

/// 멈춘 부름이 뒤늦게 접으면 예약이 서지 않고 「멈춤」으로 닫힌다. 그 턴이 뜨기 전의 멈춤은 지난 턴의 것이라 그대로 기다린다.
#[tokio::test]
async fn a_stopped_call_is_not_woken_again() {
    let e = env(&url!(), "on").await;
    let (cause, _) = e.turn(&e.alice).await;
    for (ago, stopped) in [("1 minute", false), ("0", true)] {
        exec(
            &e.pool,
            "insert into audit_log(actor_id, action, target, detail, at) values ($1::uuid, 'agent.turn.canceled', $2, \
               jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text), now() - $5::text::interval)",
            &[&e.alice, &e.mate.id, &e.ch, &e.root, ago],
        )
        .await;
        let out = e.fold(Some(&cause)).await;
        assert_eq!(out["waiting"] == true, !stopped, "{out}");
        assert_eq!(
            out["message"]["meta"]["failure"]["code"] == "canceled",
            stopped,
            "{out}"
        );
        if stopped {
            // 카드에 [다시 부르기]가 남는다 — 글이 「이어서 하려면 다시 불러 주세요」라고 한다.
            assert_eq!(
                out["message"]["meta"]["failure"]["retryable"], true,
                "{out}"
            );
        }
        assert_eq!(e.pending().await, i64::from(!stopped));
        e.fire().await;
    }
    assert_eq!(e.lines().await.len(), 1);
}

/// 멈춘 직후(2초 안) 다시 부른 턴은 앞 턴의 멈춤을 제 것으로 읽지 않는다 — 429 면 예약이 선다. 정말 멈춘 턴은 DB 시계가 서버보다
/// 앞서거나 뒤처져도 「멈춤」으로 닫힌다. 멈춤은 허브가 보낸 신호의 기억으로만 안다(감사 줄은 아직 없다).
#[tokio::test]
async fn a_call_made_right_after_a_stop_is_not_closed_by_it() {
    let e = env(&url!(), "on").await;
    let hub = RelayHub::new(None);
    set_process_relay(hub.clone());
    let _runner = hub.add_runner_as(&e.mate.id, "op/r", Arc::new(|_: &Value| true));
    let shift = async |cause: &str, by: &str| {
        exec(
            &e.pool,
            "update secret_turn_lease set created_at = now() + $2::text::interval where cause_message_id = $1::uuid",
            &[cause, by],
        )
        .await;
    };
    let (old, _) = e.turn(&e.alice).await;
    let frame = json!({ "type": "announce", "caps": ["cancel"], "sessions": [{
        "sessionId": "s1", "agentAccountId": e.mate.id, "channelId": e.ch, "threadRootId": e.root,
        "mode": "mention", "causeMessageId": old,
        "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": true }] });
    hub.on_runner_frame(&e.mate.id, frame.as_object().unwrap());
    assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);

    // 새 턴의 임대 — 멈춘 지 1.5초 뒤, 그리고 DB 시계가 뒤처져 멈춤보다 앞선 것처럼 적힌 때.
    let (new, _) = e.turn(&e.alice).await;
    for by in ["1.5 seconds", "-1 seconds"] {
        shift(&new, by).await;
        let out = e.fold(Some(&new)).await;
        assert_eq!(out["waiting"], true, "{by}: {out}");
        assert_eq!((e.pending().await, e.failures().await), (1, 0), "{by}");
        e.fire().await;
    }

    // 멈춘 턴 — 임대가 멈춤보다 앞선 보통 때, 그리고 DB 시계가 앞서 멈춤보다 늦은 것처럼 적힌 때.
    for by in ["-1 minute", "1.5 seconds", "5 seconds"] {
        shift(&old, by).await;
        let out = e.fold(Some(&old)).await;
        assert_eq!(
            out["message"]["meta"]["failure"]["code"], "canceled",
            "{by}: {out}"
        );
        assert_eq!(e.pending().await, 0, "{by}");
    }
}

/// 앞 턴의 감사 줄이 새 턴의 임대보다 늦게 적혀도(위임자의 멈추기는 확인을 기다린 뒤에 적는다) 원인 글이 다르면 새 턴의 멈춤이 아니다.
#[tokio::test]
async fn a_late_audit_row_of_the_last_turn_does_not_close_the_next() {
    let e = env(&url!(), "on").await;
    let (old, _) = e.turn(&e.alice).await;
    let (new, _) = e.turn(&e.alice).await;
    exec(
        &e.pool,
        "insert into audit_log(actor_id, action, target, detail) values ($1::uuid, 'agent.turn.canceled', $2, \
           jsonb_build_object('channelId', $3::text, 'threadRootId', $4::text, 'via', 'delegator', 'causeMessageId', $5::text))",
        &[&e.alice, &e.mate.id, &e.ch, &e.root, &old],
    )
    .await;
    assert_eq!(e.fold(Some(&new)).await["waiting"], true);
    e.fire().await;
    let out = e.fold(Some(&old)).await;
    assert_eq!(
        out["message"]["meta"]["failure"]["code"], "canceled",
        "{out}"
    );
    assert_eq!(e.pending().await, 0);
}
