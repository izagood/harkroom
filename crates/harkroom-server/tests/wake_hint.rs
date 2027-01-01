//! 깨움을 바로 보내기(`core::wake_deliver`)를 실제 Postgres 로 본다 — 풀 에이전트의 `inbox.updated` 가 오면 주기를 기다리지 않고 보내는지,
//! 커밋 전에는 보내지 않는지, 몰려도 깨움마다 한 번만 보내는지, 이벤트를 놓친 깨움은 주기 훑기가 줍는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use harkroom_server::core::operator_hub::{OpOut, OperatorHub};
use harkroom_server::core::wake_deliver;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

async fn one(c: &mut PgConnection, sql: &'static str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for a in args {
        q = q.bind(a.to_string());
    }
    q.fetch_one(c).await.unwrap()
}

/// 글 하나와 그 깨움 행, 그리고 제품과 같은 트랜잭션 안의 `inbox.updated`(`tell` 일 때만).
async fn call(c: &mut PgConnection, ch: &str, by: &str, agent: &str, tell: bool) -> String {
    let m = one(
        c,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[ch, by],
    )
    .await;
    let w = one(
        c,
        "insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason) \
         values ('human_post', $1::uuid, $2::uuid, $3::uuid, $2::uuid, 'mention') returning id::text",
        &[agent, &m, ch],
    )
    .await;
    if tell {
        let e = json!({ "type": "inbox.updated", "accountId": agent });
        harkroom_server::write::emit_event(c, &e).await.unwrap();
    }
    w
}

/// `within` 안에 온 `wake` 프레임들의 깨움 id. `want` 개가 모이면 바로 돌아온다.
async fn wakes(rx: &mut UnboundedReceiver<OpOut>, want: usize, within: Duration) -> Vec<String> {
    let mut got = vec![];
    let _ = tokio::time::timeout(within, async {
        while got.len() < want {
            let Some(OpOut::Text(t)) = rx.recv().await else {
                continue;
            };
            let f: Value = serde_json::from_str(&t).unwrap();
            if f["type"] == "wake" {
                got.push(f["wakeId"].as_str().unwrap().to_owned());
            }
        }
    })
    .await;
    got
}

#[tokio::test]
async fn a_committed_wake_goes_out_without_waiting_for_the_sweep() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    let acct = "insert into account(handle, display_name, kind, login_id) \
                values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let me = one(&mut c, acct, &["wh-me", "human"]).await;
    let agent = one(&mut c, acct, &["wh-agent", "agent"]).await;
    let op = one(
        &mut c,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'wh', 'wh-hash') returning id::text",
        &[&me],
    )
    .await;
    one(
        &mut c,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning agent_id::text",
        &[&agent, &op, &me],
    )
    .await;
    let ch = one(
        &mut c,
        "insert into channel(name, kind) values ('wh', 'standard') returning id::text",
        &[],
    )
    .await;

    let (events, hub) = (Hub::new(), OperatorHub::new());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = hub.add_operator(&op, tx);
    hub.on_operator_message(
        &reg,
        &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
            "wakeFrames": true, "poolAgents": [agent] })
        .to_string(),
    );
    spawn_outbox_listener(pool.clone(), url, events.clone());
    // 주기는 6초 — 그보다 훨씬 빨리 오면 이벤트가 보낸 것이다.
    let every = Duration::from_secs(6);
    wake_deliver::spawn(pool.clone(), hub.clone(), events, every);
    tokio::time::sleep(Duration::from_millis(1_500)).await;

    // 커밋 전에는 아무것도 가지 않고, 커밋하면 곧 간다.
    let mut tx = pool.begin().await.unwrap();
    let w = call(&mut tx, &ch, &me, &agent, true).await;
    assert!(
        wakes(&mut rx, 1, Duration::from_millis(400))
            .await
            .is_empty()
    );
    tx.commit().await.unwrap();
    assert_eq!(wakes(&mut rx, 1, Duration::from_secs(2)).await, [w]);

    // 한꺼번에 서른 — 저마다 커밋해도 깨움마다 한 번씩만 간다.
    let mut want = HashSet::new();
    for _ in 0..30 {
        want.insert(call(&mut c, &ch, &me, &agent, true).await);
    }
    let got = wakes(&mut rx, 31, Duration::from_millis(2_500)).await;
    assert_eq!(got.len(), 30);
    assert_eq!(got.into_iter().collect::<HashSet<_>>(), want);

    // 이벤트 없이 선 깨움은 주기 훑기가 줍는다.
    let quiet = call(&mut c, &ch, &me, &agent, false).await;
    assert_eq!(
        wakes(&mut rx, 1, every + Duration::from_secs(2)).await,
        [quiet]
    );
}
