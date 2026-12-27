//! 앱 입구 — 진짜 iroh 연결(`testkit` 의 다리)과 진짜 TCP 로.
use super::*;
use crate::testkit::{Rig, rig};
use iroh::endpoint::Connection;
use std::sync::Mutex;

type Said = Arc<Mutex<Vec<bool>>>;

const APP_ORIGIN: &str = "tauri://localhost";
const HERE: &str = "127.0.0.1:50001";
const KEY: &str = "0123456789abcdef0123456789abcdef";

fn follow(c: &Connection, steady: Duration) -> (Arc<Entry>, Said) {
    let (tx, state) = watch::channel(State::Up(c.clone()));
    let said = Said::default();
    let log = said.clone();
    let entry = Entry::new(state, "a.example.com".into(), Origin::Exactly(APP_ORIGIN));
    let tell: Announce = Arc::new(move |_, up| log.lock().unwrap().push(up));
    tokio::spawn(run(entry.clone(), steady, tell));
    let c = c.clone();
    tokio::spawn(async move { crate::hold(&c, &tx).await });
    (entry, said)
}

async fn said(s: &Said, n: usize) -> bool {
    for _ in 0..1500 {
        if let Some(v) = s.lock().unwrap().get(n - 1) {
            return *v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("알리지 않았다: {n}번째");
}

/// 요청 하나. 답이 잘렸으면(소켓을 통째로 닫았으면) `Err` — 앱이 가리는 법과 같다.
async fn ask(entry: &Arc<Entry>, text: String) -> Result<String, String> {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    entry.serve(theirs, HERE, KEY);
    ours.set_nonblocking(true).unwrap();
    let mut c = tokio::net::UnixStream::from_std(ours).unwrap();
    c.write_all(text.as_bytes()).await.unwrap();
    let mut out = vec![];
    let _ = c.read_to_end(&mut out).await;
    let out = String::from_utf8(out).unwrap();
    match c.write_all(&[0]).await {
        Ok(()) => Ok(out),
        Err(_) => Err(out),
    }
}

fn text(method: &str, path: &str, more: &str) -> String {
    format!("{method} /{KEY}{path} HTTP/1.1\r\nHost: {HERE}\r\nOrigin: {APP_ORIGIN}\r\n{more}\r\n")
}

async fn opened(seed: u8) -> (Rig, Arc<Entry>, Said) {
    let r = rig(seed).await;
    let (e, s) = follow(&r.conn, Duration::from_millis(50));
    assert!(said(&s, 1).await);
    (r, e, s)
}

/// 앱의 요청은 서버에 닿고, 앱이 실은 로그인만 간다. 오퍼레이터는 아무 신원도 더하지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn app_requests_ride_the_direct_path_with_their_own_login_only() {
    let (r, e, _) = opened(101).await;
    let more = "Authorization: Bearer app-session\r\nX-Harkroom-Agent: someone\r\nX-Forwarded-For: 203.0.113.9\r\n\
                Idempotency-Key: k1\r\nContent-Length: 2\r\n";
    let out = ask(&e, text("POST", "/channels/1?x=1", more) + "{}")
        .await
        .unwrap();
    assert!(out.starts_with("HTTP/1.1 201 Created"), "{out}");
    assert!(out.ends_with("{}"));
    let seen = r.served.lock().unwrap()[0].clone();
    assert!(
        seen.starts_with("POST /channels/1?x=1 HTTP/1.1\r\nhost: a.example.com\r\n"),
        "{seen}"
    );
    assert!(seen.contains("Authorization: Bearer app-session"));
    assert!(seen.contains("Idempotency-Key: k1"));
    let low = seen.to_ascii_lowercase();
    assert_eq!(low.matches("authorization").count(), 1);
    for no in ["hkop_", "x-harkroom-agent", "x-forwarded-for", KEY] {
        assert!(!low.contains(no), "{no}: {seen}");
    }

    let more = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: a\r\n";
    let _ = ask(&e, text("GET", "/ws?ticket=t", more)).await;
    let seen = r.served.lock().unwrap()[1].clone();
    assert!(
        seen.contains("connection: Upgrade\r\nupgrade: websocket"),
        "{seen}"
    );
}

/// 열쇠·Host·Origin 가운데 하나라도 다르면 서버에 닿지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_turned_away() {
    let (r, e, _) = opened(103).await;
    let get = |host: &str, origin: &str, key: &str| {
        format!("GET /{key}/x HTTP/1.1\r\nHost: {host}\r\n{origin}\r\n")
    };
    let app = format!("Origin: {APP_ORIGIN}\r\n");
    let port = HERE.split(':').nth(1).unwrap();
    let wrong = "0".repeat(KEY.len());
    for bad in [
        get(HERE, &app, &wrong),
        get(HERE, &app, ""),
        get(HERE, "", KEY),
        get(HERE, "Origin: https://evil.example\r\n", KEY),
        get(HERE, "Origin: null\r\n", KEY),
        get(HERE, &app.repeat(2), KEY),
        get(&format!("localhost:{port}"), &app, KEY),
        get("evil.example", &app, KEY),
        get("127.0.0.1", &app, KEY),
        get(HERE, "Origin: https://evil.example\r\n", KEY).replace("GET", "OPTIONS"),
    ] {
        let out = ask(&e, bad.clone()).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 403 "), "{bad}\n{out}");
        assert!(!out.contains("access-control-allow-origin"));
    }
    let more = "Transfer-Encoding: chunked\r\n";
    let out = ask(&e, text("POST", "/x", more)).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 400 "), "{out}");
    // 프리플라이트는 앱에게만, 여기서 답한다.
    let more = "Access-Control-Request-Headers: authorization,content-type\r\n";
    let out = ask(&e, text("OPTIONS", "/x", more)).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 204 "), "{out}");
    assert!(out.contains("access-control-allow-origin: tauri://localhost\r\n"));
    assert!(out.contains("access-control-allow-headers: authorization,content-type\r\n"));
    assert!(r.served.lock().unwrap().is_empty(), "서버에 닿았다");
}

/// 웹뷰가 아닌 앱의 입구는 `Origin` 이 실린 요청을 모두 거절하고, 열쇠와 `Host` 는 똑같이 본다.
#[test]
fn an_entry_without_a_webview_refuses_any_origin() {
    let door = Door {
        key: KEY.into(),
        here: HERE.into(),
    };
    let ask = |rule: Origin, host: &str, origin: &str, key: &str| {
        let raw = format!("GET /{key}/x HTTP/1.1\r\nHost: {host}\r\n{origin}\r\n");
        judge(raw.as_bytes(), "a.example.com", rule, &door).map(|a| a.head)
    };
    let app = format!("Origin: {APP_ORIGIN}\r\n");
    assert!(ask(Origin::Absent, HERE, "", KEY).is_ok());
    for (host, origin, key) in [
        (HERE, app.as_str(), KEY),
        (HERE, "Origin: null\r\n", KEY),
        (HERE, "Origin:\r\n", KEY),
        (HERE, "", "0"),
        ("evil.example", "", KEY),
    ] {
        assert_eq!(ask(Origin::Absent, host, origin, key), Err(No::Stranger));
    }
    // 같은 요청이라도 웹뷰의 입구는 `Origin` 이 없으면 거절한다.
    assert_eq!(
        ask(Origin::Exactly(APP_ORIGIN), HERE, "", KEY),
        Err(No::Stranger)
    );
    assert!(ask(Origin::Exactly(APP_ORIGIN), HERE, &app, KEY).is_ok());
    assert!(Origin::Absent.cors().is_empty());
}

/// 망이 끊긴 때(Wi-Fi → 핫스팟): 기다리던 읽기는 끊기고, 새 요청은 보내지 않았다고 답하고, 쓰기는 두 번 나가지 않고, 주소를 거둔다.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_network_withdraws_the_address_and_never_sends_twice() {
    let (r, e, s) = opened(105).await;
    let hang = |m: &str, more: &str| {
        let (h, t) = (e.clone(), text(m, "/hang", more));
        tokio::spawn(async move { ask(&h, t).await })
    };
    let read = hang("GET", "");
    let write = hang("POST", "Content-Length: 0\r\n");
    while r.served.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut state = e.state.clone();
    r.wire.abort();
    state
        .wait_for(|s| !matches!(s, State::Up(_)))
        .await
        .unwrap();
    assert!(
        read.await.unwrap().is_err(),
        "잘린 답이 온전한 답으로 끝났다"
    );
    let more = "Content-Length: 0\r\n";
    let fresh = ask(&e, text("POST", "/new", more)).await.unwrap();
    assert!(fresh.contains("x-harkroom-not-sent: 1\r\n"), "{fresh}");
    assert!(write.await.unwrap().is_err());
    assert!(!said(&s, 2).await);
    let after = ask(&e, text("GET", "/new", "")).await.unwrap();
    assert!(after.contains("x-harkroom-not-sent: 1\r\n"), "{after}");
    assert_eq!(r.served.lock().unwrap().len(), 2, "서버에 더 닿았다");
}

/// 붙자마자 끊긴 길은 알리지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_short_lived_path_is_not_announced() {
    let r = rig(107).await;
    let (e, s) = follow(&r.conn, Duration::from_secs(3));
    let mut state = e.state.clone();
    r.conn.close(0u32.into(), b"");
    state.wait_for(|s| matches!(s, State::Off)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(s.lock().unwrap().is_empty());
}
