//! outbox 리스너는 읽기 풀의 연결을 쥐지 않는다(전용 연결) — 풀이 연결 1개뿐이어도 요청이 그 연결을 쓰고, 리스너는 이벤트를 받는다.
//! `HARKROOM_TEST_DATABASE_URL`(TS 마이그레이션이 적용된 DB)이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};

const ACCOUNT: &str = "00000000-0000-4000-8000-0000000000aa";

/// 리스너가 이벤트를 받을 때까지 `pool` 로 이벤트를 써 넣는다.
async fn heard(pool: &sqlx::PgPool, rx: &mut broadcast::Receiver<Arc<Value>>) -> bool {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let mut conn = pool.acquire().await.unwrap();
            harkroom_server::write::emit_event(
                &mut conn,
                &json!({ "type": "inbox.updated", "accountId": ACCOUNT }),
            )
            .await
            .unwrap();
            drop(conn);
            if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                return;
            }
        }
    })
    .await
    .is_ok()
}

/// DB 앞의 중계. `up` 이 false 면 있던 연결을 끊고, 새 연결은 받자마자 닫는다(거절이 아니라 끊김). 받은 연결 수를 센다.
async fn relay(db: String, up: watch::Receiver<bool>, accepted: Arc<AtomicUsize>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut a, _) = l.accept().await.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            let (db, mut up) = (db.clone(), up.clone());
            if !*up.borrow() {
                continue;
            }
            tokio::spawn(async move {
                let mut b = TcpStream::connect(db).await.unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
                    _ = up.wait_for(|up| !up) => {}
                }
            });
        }
    });
    port
}

/// DB 로 가는 길이 끊긴 동안 리스너는 쉬어 가며 다시 붙고(쉬지 않고 두드리지 않는다), 길이 돌아오면 다시 이벤트를 받는다.
#[tokio::test]
async fn listener_backs_off_while_db_is_cut_and_recovers() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let (head, rest) = url.split_once('@').unwrap();
    let (db, name) = rest.split_once('/').unwrap();
    let (up, up_rx) = watch::channel(true);
    let accepted = Arc::new(AtomicUsize::new(0));
    let port = relay(db.to_string(), up_rx, accepted.clone()).await;
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    spawn_outbox_listener(
        pool.clone(),
        format!("{head}@127.0.0.1:{port}/{name}"),
        hub.clone(),
    );
    assert!(heard(&pool, &mut rx).await, "hears events before the cut");

    let before = accepted.load(Ordering::SeqCst);
    up.send(false).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let tries = accepted.load(Ordering::SeqCst) - before;
    up.send(true).unwrap();
    while rx.try_recv().is_ok() {}
    assert!(heard(&pool, &mut rx).await, "hears events after the cut");
    // 2초마다 한 번씩이면 3초에 두세 번이다.
    assert!(
        (1..=5).contains(&tries),
        "reconnected {tries} times in 3 s while the DB was cut"
    );
}

#[tokio::test]
async fn listener_does_not_hold_a_pool_connection() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&url)
        .await
        .unwrap();
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    spawn_outbox_listener(pool.clone(), url.clone(), hub.clone());
    // 리스너가 붙을 때까지 몇 번 보낸다 — 매번 풀의 하나뿐인 연결을 빌려 넣고 돌려준다(리스너가 쥐고 있으면 여기서 시한 초과).
    let got = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            {
                let mut conn = pool
                    .acquire()
                    .await
                    .expect("풀의 연결을 리스너가 쥐고 있다");
                harkroom_server::write::emit_event(
                    &mut conn,
                    &json!({ "type": "inbox.updated", "accountId": ACCOUNT }),
                )
                .await
                .unwrap();
            }
            if let Ok(Ok(e)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                return e;
            }
        }
    })
    .await
    .expect("리스너가 이벤트를 받지 못했다");
    assert_eq!(got["type"], "inbox.updated");
    // 리스너가 붙은 뒤에도 풀의 연결은 요청 몫이다.
    let held = pool.acquire().await;
    assert!(held.is_ok(), "리스너가 풀의 연결을 쥐고 있다");
}
