//! 신호 E — 아래로 전하는 멈춤(`core/cancel_down.rs`)의 읽기·닫기 문장을 실제 스키마에서 본다:
//! 정리 전에 읽는 미결 위임은 그 에이전트가 그 스레드에서 넘긴 것뿐이고, 정리 뒤 고르는 작업 행은 실제로 닫힌 위임의 것뿐이며,
//! 아래로 닫는 것은 부모 칸과 넘긴 이가 둘 다 맞는 미결 위임(손자까지)과 그 작업으로 건 예약뿐이다.
//! 도는 세션이 있으면: 멈춘 세션의 작업 아래 위임의 담당 턴(과 손자 담당의 턴)에만 신호가 가고, 같은 담당의 다른 작업 세션과
//! 다른 작업으로 넘긴 일의 담당 턴은 산다. 끊은 턴의 감사 줄은 담당 세션의 채널·스레드로 적혀 턴 끝 판정이 취소로 읽는다.
//! 덧붙임(`HARKROOM_CANCEL_DOWN_CAUSE_WAKES=on`): 작업 없는 예약은 원인 글이 그 닫힌 위임을 가리킬 때만 닫힌다 — 위임 글,
//! 그 작업으로 라우팅된 글, 그런 턴이 건 예약 줄. 원인 글이 없거나 다른 글·남의 위임·다른 스레드면 산다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::cancel_down::{self, Target};
use harkroom_server::core::relay::RelayHub;
use harkroom_server::core::turn_settle::settle_canceled_turn;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn post(pool: &PgPool, channel: &str, root: Option<&str>, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user') returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `lead` 가 `root` 스레드에서 `to` 에게 넘긴 열린 위임(부모 위임은 `parent`).
async fn given(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    to: &str,
    parent: Option<&str>,
) -> String {
    let msg = post(pool, channel, Some(root), lead).await;
    let id: String = sqlx::query_scalar(
        "insert into team_delegation \
           (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, parent_delegation_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate', $5::uuid) \
         returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .bind(parent)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&id)
    .bind(to)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// 작업 행 — `delegation` 이 있으면 그 위임이 낳은 것, `parent` 는 넘긴 쪽의 작업.
async fn work(
    pool: &PgPool,
    channel: &str,
    root: &str,
    assignee: &str,
    delegation: Option<&str>,
    parent: Option<&str>,
) -> String {
    sqlx::query_scalar(
        "with x as (select gen_random_uuid() as id) \
         insert into work(id, root_id, parent_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         select x.id, coalesce((select p.root_id from work p where p.id = $5::uuid), x.id), $5::uuid, \
                $1::uuid, $2::uuid, $3::uuid, $4::uuid from x returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(assignee)
    .bind(delegation)
    .bind(parent)
    .fetch_one(pool)
    .await
    .unwrap()
}

type Frames = Arc<Mutex<Vec<Value>>>;

/// 그 에이전트의 러너를 허브에 붙이고 도는 세션들을 알린다 — (세션 id, 스레드, 작업 id).
fn running(
    hub: &RelayHub,
    agent: &str,
    channel: &str,
    sessions: &[(&str, &str, &str)],
) -> (harkroom_server::core::relay::RunnerReg, Frames) {
    let sent: Frames = Arc::default();
    let s2 = sent.clone();
    let reg = hub.add_runner(
        agent,
        Arc::new(move |f: &Value| {
            s2.lock().unwrap().push(f.clone());
            true
        }),
    );
    let list: Vec<Value> = sessions
        .iter()
        .map(|(sid, thread, work)| {
            json!({ "sessionId": sid, "agentAccountId": agent, "channelId": channel, "threadRootId": thread,
                    "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": true, "workId": work })
        })
        .collect();
    hub.on_runner_frame(
        agent,
        json!({ "type": "announce", "caps": ["cancel"], "sessions": list })
            .as_object()
            .unwrap(),
    );
    (reg, sent)
}

fn stopped(frames: &Frames) -> Vec<String> {
    let mut v: Vec<String> = frames
        .lock()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "session.cancel")
        .map(|f| f["sessionId"].as_str().unwrap_or("").to_owned())
        .collect();
    v.sort();
    v
}

/// 끝난 턴 임대 하나를 세우고, 턴 끝 판정의 사실 문장이 그 턴을 취소로 읽는지.
async fn judged_canceled(
    pool: &PgPool,
    tok: &str,
    agent: &str,
    op: &str,
    channel: &str,
    root: &str,
) -> bool {
    let id: String = sqlx::query_scalar(
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                       created_at, expires_at, ended_at) \
         values ($1, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, now() - interval '10 minutes', \
                 now() + interval '5 minutes', now()) returning id::text",
    )
    .bind(tok)
    .bind(agent)
    .bind(op)
    .bind(root)
    .bind(channel)
    .fetch_one(pool)
    .await
    .unwrap();
    use sqlx::Row;
    // 사실 문장의 열째 칸(0부터 9)이 「취소된 턴인가」다.
    sqlx::query(harkroom_server::core::turn_end_judge::FACTS_SQL)
        .bind(&id)
        .bind(agent)
        .fetch_one(pool)
        .await
        .unwrap()
        .get::<bool, _>(9)
}

/// `agent` 가 `root` 스레드에 `work_key` 로 건 예약 — 예약 id.
async fn wake(pool: &PgPool, channel: &str, root: &str, agent: &str, work_key: &str) -> String {
    let msg = post(pool, channel, Some(root), agent).await;
    sqlx::query_scalar(
        "insert into agent_wake(account_id, channel_id, message_id, wake_at, work_key) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour', $4) returning id::text",
    )
    .bind(agent)
    .bind(channel)
    .bind(&msg)
    .bind(work_key)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `agent` 가 `root` 스레드에 건 **작업 없는** 예약 — 예약 줄의 원인 글이 `cause` 다. (예약 id, 예약 줄 글 id).
async fn caused_wake(
    pool: &PgPool,
    channel: &str,
    root: &str,
    agent: &str,
    cause: &str,
) -> (String, String) {
    let msg: String = sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, cause_message_id) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'wake', $4::uuid) returning id::text",
    )
    .bind(channel)
    .bind(root)
    .bind(agent)
    .bind(cause)
    .fetch_one(pool)
    .await
    .unwrap();
    let id = sqlx::query_scalar(
        "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(agent)
    .bind(channel)
    .bind(&msg)
    .fetch_one(pool)
    .await
    .unwrap();
    (id, msg)
}

/// 위임 글 id.
async fn call_of(pool: &PgPool, delegation: &str) -> String {
    sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
        .bind(delegation)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn canceled(pool: &PgPool, wake: &str) -> bool {
    sqlx::query_scalar("select canceled_at is not null from agent_wake where id = $1::uuid")
        .bind(wake)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn open_items(pool: &PgPool, delegation: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from team_delegation_item where delegation_id = $1::uuid and outcome is null",
    )
    .bind(delegation)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 살아 있는 턴 임대 — 원인 글 `cause`, 위임 칸 `delegation`.
async fn alive_lease(
    pool: &PgPool,
    agent: &str,
    op: &str,
    channel: &str,
    root: &str,
    cause: &str,
    delegation: Option<&str>,
) {
    sqlx::query(
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                       expires_at, delegation_id) \
         values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes', $6::uuid)",
    )
    .bind(agent)
    .bind(op)
    .bind(cause)
    .bind(channel)
    .bind(root)
    .bind(delegation)
    .execute(pool)
    .await
    .unwrap();
}

async fn targets(pool: &PgPool, ids: &[String]) -> Vec<Target> {
    sqlx::query_as(cancel_down::TARGETS_SQL)
        .bind(ids)
        .bind(cancel_down::MAX_ROWS)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn only_closed_delegations_their_children_and_their_own_wakes_are_touched() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_CANCEL_DOWN", "on");
        std::env::set_var("HARKROOM_CANCEL_DOWN_CAUSE_WAKES", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = mk(&pool, "cd-alice", "human").await;
    let lead = mk(&pool, "cd-lead", "agent").await;
    let other = mk(&pool, "cd-other", "agent").await;
    let a = mk(&pool, "cd-a", "agent").await;
    let b = mk(&pool, "cd-b", "agent").await;
    let c = mk(&pool, "cd-c", "agent").await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('cd-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root = post(&pool, &channel, None, &alice).await;
    let root2 = post(&pool, &channel, None, &alice).await;

    // 멈출 에이전트가 이 스레드에서 넘긴 둘, 다른 스레드에서 넘긴 하나, 다른 이가 같은 담당에게 넘긴 하나.
    // `d4` 는 같은 에이전트가 같은 스레드에서 **다른 작업으로** 넘긴 것이다.
    let w0 = work(&pool, &channel, &root, &lead, None, None).await;
    let w9 = work(&pool, &channel, &root, &lead, None, None).await;
    let d1 = given(&pool, &channel, &root, &lead, &a, None).await;
    let d2 = given(&pool, &channel, &root, &lead, &b, None).await;
    let d4 = given(&pool, &channel, &root, &lead, &c, None).await;
    let elsewhere = given(&pool, &channel, &root2, &lead, &a, None).await;
    let d3 = given(&pool, &channel, &root, &other, &a, None).await;
    let w1 = work(&pool, &channel, &root, &a, Some(&d1), Some(&w0)).await;
    let w2 = work(&pool, &channel, &root, &b, Some(&d2), Some(&w0)).await;
    let w4 = work(&pool, &channel, &root, &c, Some(&d4), Some(&w9)).await;
    work(&pool, &channel, &root2, &a, Some(&elsewhere), None).await;
    let w3 = work(&pool, &channel, &root, &a, Some(&d3), None).await;

    // 정리 전: 멈춘 세션의 작업 아래에서 이 에이전트가 이 스레드에서 넘긴 미결 위임만.
    let scoped = cancel_down::led_open(&pool, &lead, &channel, &root, &w0).await;
    assert!(scoped.scoped);
    let mut led = scoped.ids.clone();
    led.sort();
    let mut want = vec![d1.clone(), d2.clone()];
    want.sort();
    assert_eq!(led, want);
    // 작업을 밝히지 않은 멈춤은 스레드의 것을 다 읽되 세기용이다.
    let bare_led = cancel_down::led_open(&pool, &lead, &channel, &root, "").await;
    assert!(!bare_led.scoped);
    assert_eq!(bare_led.ids.len(), 3);
    // 아직 닫히지 않았으면 끊을 작업 행이 없다.
    assert!(targets(&pool, &led).await.is_empty());

    settle_canceled_turn(&pool, &root, &lead, "").await;
    assert_eq!(open_items(&pool, &d1).await, 0);
    // 다른 작업으로 넘긴 일의 의무가 닫히는 것은 뿌리 정리의 지금 동작 그대로다.
    assert_eq!(open_items(&pool, &d4).await, 0);
    assert_eq!(open_items(&pool, &d3).await, 1);
    assert_eq!(open_items(&pool, &elsewhere).await, 1);

    // 정리 뒤: 닫힌 위임의, 그 담당의 작업 행만 — 열린 위임을 섞어 물어도 안 나온다.
    let all = vec![d1.clone(), d2.clone(), d3.clone(), elsewhere.clone()];
    let mut got = targets(&pool, &all).await;
    got.sort();
    let mut want = vec![
        (w1.clone(), a.clone(), d1.clone(), root.clone()),
        (w2.clone(), b.clone(), d2.clone(), root.clone()),
    ];
    want.sort();
    assert_eq!(got, want);

    // 아래: 담당이 그 위임을 하다가 넘긴 것과 그 아래(손자), 그리고 닫히면 안 되는 것들.
    let child = given(&pool, &channel, &root, &a, &c, Some(&d1)).await;
    let wc = work(&pool, &channel, &root, &c, Some(&child), Some(&w1)).await;
    let grandchild = given(&pool, &channel, &root, &c, &b, Some(&child)).await;
    let no_parent = given(&pool, &channel, &root, &a, &c, None).await;
    let other_parent = given(&pool, &channel, &root, &a, &c, Some(&d3)).await;
    let other_lead = given(&pool, &channel, &root, &b, &c, Some(&d1)).await;
    let under_d4 = given(&pool, &channel, &root, &c, &b, Some(&d4)).await;
    // 예약: 그 작업으로 건 것만 닫힌다 — 작업 없는 것, 남의 위임의 작업으로 건 것, 다른 스레드의 것은 산다.
    let mine = wake(&pool, &channel, &root, &a, &w1).await;
    let bare = wake(&pool, &channel, &root, &a, "").await;
    let others = wake(&pool, &channel, &root, &a, &w3).await;
    let far = wake(&pool, &channel, &root2, &a, &w1).await;
    let below = wake(&pool, &channel, &root, &c, &wc).await;
    // 작업 없는 예약: 원인 글이 그 닫힌 위임을 가리키는 것만 닫힌다.
    let d1_call = call_of(&pool, &d1).await;
    let (by_call, by_call_line) = caused_wake(&pool, &channel, &root, &a, &d1_call).await;
    // 그 예약으로 깬 턴이 다시 건 예약(원인 글 = 앞 예약 줄), 그리고 한 번 더.
    let (rearmed, rearmed_line) = caused_wake(&pool, &channel, &root, &a, &by_call_line).await;
    let (rearmed2, _) = caused_wake(&pool, &channel, &root, &a, &rearmed_line).await;
    // 그 작업으로 라우팅된 글로 깬 턴이 건 예약.
    let follow = post(&pool, &channel, Some(&root), &lead).await;
    sqlx::query(
        "insert into work_event(work_id, kind, payload) values ($1::uuid, 'message.routed', jsonb_build_object('messageId', $2::text))",
    )
    .bind(&w1)
    .bind(&follow)
    .execute(&pool)
    .await
    .unwrap();
    let (by_routed, _) = caused_wake(&pool, &channel, &root, &a, &follow).await;
    // 사는 것: 남의 위임(`d3`, 열려 있다) 글로 깬 턴이 건 것, 아무 작업도 가리키지 않는 답글로 깬 턴이 건 것,
    // 다른 스레드에 건 것, `d1` 의 담당이 아닌 `b`(`d2` 의 담당)가 `d1` 글을 원인으로 건 것.
    let d3_call = call_of(&pool, &d3).await;
    let (by_other_call, _) = caused_wake(&pool, &channel, &root, &a, &d3_call).await;
    let reply = post(&pool, &channel, Some(&root), &lead).await;
    let (by_reply, _) = caused_wake(&pool, &channel, &root, &a, &reply).await;
    let (far_caused, _) = caused_wake(&pool, &channel, &root2, &a, &d1_call).await;
    let (cross, _) = caused_wake(&pool, &channel, &root, &b, &d1_call).await;
    // 다른 담당이 세운 예약 줄은 사슬을 잇지 못한다(`b` 의 줄을 원인으로 한 `a` 의 예약).
    let (_, cross_line) = caused_wake(&pool, &channel, &root, &b, &d1_call).await;
    let (via_cross, _) = caused_wake(&pool, &channel, &root, &a, &cross_line).await;

    let by = cancel_down::By {
        id: &alice,
        handle: "cd-alice",
        ip: None,
        requester: false,
        mention: true,
    };
    // 작업을 밝히지 않은 멈춤: 도는 담당 세션이 있어도 끊지 않고 아래도 닫지 않는다.
    let hub = RelayHub::new(None);
    let (_ra, to_a) = running(
        &hub,
        &a,
        &channel,
        &[("cd-s-a1", &root, &w1), ("cd-s-a3", &root, &w3)],
    );
    // c 는 손자 담당(`child` 의 작업)이면서, 다른 작업으로 넘긴 일(`d4`)의 담당이기도 하다.
    let (_rc, to_c) = running(
        &hub,
        &c,
        &channel,
        &[("cd-s-c", &root, &wc), ("cd-s-c4", &root, &w4)],
    );
    assert_eq!(
        cancel_down::run(&hub, &pool, by, &lead, &root, bare_led).await,
        0
    );
    assert!(stopped(&to_a).is_empty());
    assert_eq!(open_items(&pool, &child).await, 1);
    assert!(!canceled(&pool, &mine).await);
    assert!(!canceled(&pool, &by_call).await);

    // 작업을 밝힌 멈춤: 그 작업 아래 위임의 담당 턴과 손자 담당의 턴에만 신호가 간다(b 는 도는 세션이 없다).
    assert_eq!(
        cancel_down::run(&hub, &pool, by, &lead, &root, scoped).await,
        2
    );
    // 같은 담당이 남의 위임(`d3`)의 작업으로 도는 세션은 산다.
    assert_eq!(stopped(&to_a), vec!["cd-s-a1".to_owned()]);
    // 다른 작업으로 넘긴 일(`d4`)의 담당 턴은 산다 — 손자 담당의 턴만 끊긴다.
    assert_eq!(stopped(&to_c), vec!["cd-s-c".to_owned()]);
    // 감사 줄: 끊은 턴마다 한 줄, 행위자는 멈춘 사람, 자리는 담당 세션의 값.
    let lines: Vec<(String, Option<String>, Value)> = sqlx::query_as(
        "select target, actor_id::text, detail from audit_log \
          where action = 'agent.turn.canceled' and detail->>'via' = 'cancel_down' and target = any($1) order by id",
    )
    .bind(vec![a.clone(), b.clone(), c.clone()])
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].0, a);
    assert_eq!(lines[0].1.as_deref(), Some(alice.as_str()));
    assert_eq!(lines[0].2["sessionId"], "cd-s-a1");
    assert_eq!(lines[0].2["channelId"], channel.as_str());
    assert_eq!(lines[0].2["threadRootId"], root.as_str());
    assert_eq!(lines[0].2["delegationId"], d1.as_str());
    assert_eq!(lines[1].0, c);
    assert_eq!(lines[1].2["delegationId"], child.as_str());
    // 그 줄로 담당의 그 스레드 턴은 취소로 판정되고, 다른 스레드의 턴과 끊기지 않은 담당의 턴은 아니다.
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'cd', 'cd-op-hash') returning id::text",
    )
    .bind(&alice)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(judged_canceled(&pool, "cd-t1", &a, &op, &channel, &root).await);
    assert!(!judged_canceled(&pool, "cd-t2", &a, &op, &channel, &root2).await);
    assert!(!judged_canceled(&pool, "cd-t3", &b, &op, &channel, &root).await);
    assert_eq!(open_items(&pool, &child).await, 0);
    assert_eq!(open_items(&pool, &grandchild).await, 0);
    // `d4`(다른 작업으로 넘긴 일) 아래는 닫지 않는다.
    assert_eq!(open_items(&pool, &under_d4).await, 1);
    for d in [&no_parent, &other_parent, &other_lead, &d3, &elsewhere] {
        assert_eq!(open_items(&pool, d).await, 1);
    }
    assert!(canceled(&pool, &mine).await);
    assert!(canceled(&pool, &below).await);
    for w in [&bare, &others, &far] {
        assert!(!canceled(&pool, w).await);
    }
    for w in [&by_call, &rearmed, &rearmed2, &by_routed] {
        assert!(canceled(&pool, w).await);
    }
    for w in [&by_other_call, &by_reply, &far_caused, &cross, &via_cross] {
        assert!(!canceled(&pool, w).await);
    }

    // 두 번째는 닫을 것이 없다.
    let t = (w1.clone(), a.clone(), d1.clone(), root.clone());
    assert_eq!(
        cancel_down::close_below(&pool, &t, true, None, true)
            .await
            .unwrap(),
        (vec![], 0)
    );

    // 세션이 작업을 밝히지 않는 러너(작업 열쇠가 꺼진 보통의 경우) — 서버가 살아 있는 턴 임대로 작업을 찾는다.
    let lead2 = mk(&pool, "cd-lead2", "agent").await;
    let e = mk(&pool, "cd-e", "agent").await;
    let f = mk(&pool, "cd-f", "agent").await;
    let g = mk(&pool, "cd-g", "agent").await;
    let root3 = post(&pool, &channel, None, &alice).await;
    let call = post(&pool, &channel, Some(&root3), &alice).await;
    // 멈출 에이전트의 작업은 그 턴의 원인 글이 낳은 것이다.
    let lw = work(&pool, &channel, &root3, &lead2, None, None).await;
    sqlx::query("update work set source_message_id = $2::uuid where id = $1::uuid")
        .bind(&lw)
        .bind(&call)
        .execute(&pool)
        .await
        .unwrap();
    let de = given(&pool, &channel, &root3, &lead2, &e, None).await;
    let df = given(&pool, &channel, &root3, &lead2, &f, None).await;
    let dg = given(&pool, &channel, &root3, &lead2, &g, None).await;
    let we = work(&pool, &channel, &root3, &e, Some(&de), Some(&lw)).await;
    work(&pool, &channel, &root3, &f, Some(&df), Some(&lw)).await;
    work(&pool, &channel, &root3, &g, Some(&dg), Some(&lw)).await;
    // 임대가 없으면 못 찾는다 — 세기용으로 떨어진다.
    assert!(
        !cancel_down::led_open(&pool, &lead2, &channel, &root3, "")
            .await
            .scoped
    );
    alive_lease(&pool, &lead2, &op, &channel, &root3, &call, None).await;
    let led3 = cancel_down::led_open(&pool, &lead2, &channel, &root3, "").await;
    assert!(led3.scoped && led3.by_lease);
    assert_eq!(led3.ids.len(), 3);
    settle_canceled_turn(&pool, &root3, &lead2, "").await;
    // e: 임대 하나, 위임 칸이 그 위임 — 끊긴다. f: 임대가 둘 — 안 끊는다. g: 임대 하나지만 다른 일로 깬 턴 — 안 끊는다.
    let m1 = post(&pool, &channel, Some(&root3), &lead2).await;
    let m2 = post(&pool, &channel, Some(&root3), &lead2).await;
    let m3 = post(&pool, &channel, Some(&root3), &lead2).await;
    let m4 = post(&pool, &channel, Some(&root3), &lead2).await;
    alive_lease(&pool, &e, &op, &channel, &root3, &m1, Some(&de)).await;
    alive_lease(&pool, &f, &op, &channel, &root3, &m2, Some(&df)).await;
    alive_lease(&pool, &f, &op, &channel, &root3, &m3, None).await;
    alive_lease(&pool, &g, &op, &channel, &root3, &m4, None).await;
    let (_re, to_e) = running(&hub, &e, &channel, &[("cd-s-e", &root3, "")]);
    let (_rf, to_f) = running(&hub, &f, &channel, &[("cd-s-f", &root3, "")]);
    let (_rg, to_g) = running(&hub, &g, &channel, &[("cd-s-g", &root3, "")]);
    assert_eq!(
        cancel_down::run(&hub, &pool, by, &lead2, &root3, led3).await,
        1
    );
    assert_eq!(stopped(&to_e), vec!["cd-s-e".to_owned()]);
    assert!(stopped(&to_f).is_empty());
    assert!(stopped(&to_g).is_empty());

    // 덧붙임이 꺼진 길(`cause_wakes = false`): 원인 글이 그 위임을 가리켜도 작업 없는 예약은 지금처럼 산다. 켠 길은 닫고 수를 돌려준다.
    let de_call = call_of(&pool, &de).await;
    let (late, _) = caused_wake(&pool, &channel, &root3, &e, &de_call).await;
    let te = (we.clone(), e.clone(), de.clone(), root3.clone());
    assert_eq!(
        cancel_down::close_below(&pool, &te, false, None, true)
            .await
            .unwrap(),
        (vec![], 0)
    );
    assert!(!canceled(&pool, &late).await);
    // 작업 행이 그 위임의 것이 아니면(남의 작업 id 를 끼워도) 위임 글 씨앗만 남는다 — 담당이 다르면 아무것도 안 닫힌다.
    let wrong = (we.clone(), f.clone(), de.clone(), root3.clone());
    assert_eq!(
        cancel_down::close_below(&pool, &wrong, true, None, true)
            .await
            .unwrap(),
        (vec![], 0)
    );
    assert!(!canceled(&pool, &late).await);
    assert_eq!(
        cancel_down::close_below(&pool, &te, true, None, true)
            .await
            .unwrap(),
        (vec![], 1)
    );
    assert!(canceled(&pool, &late).await);
}
