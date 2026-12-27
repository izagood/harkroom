use super::*;
use harkroom_direct::testkit::rig;
use serde_json::json;
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DOOR: &str = "0123456789abcdef0123456789abcdef";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hkp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn want() -> Value {
    let (secret, public) = new_key();
    json!({ "secret": secret, "host": "a.example.com", "dir": "/tmp/x", "door": DOOR,
        "view": { "publicKey": public, "direct": { "requests": true, "serverPublicKey": new_key().1,
            "relayUrls": ["https://a.example.com", "https://b.example.com"] } } })
}

#[test]
fn opens_only_when_the_server_takes_this_key() {
    let err = |change: &dyn Fn(&mut Value)| {
        let mut v = want();
        change(&mut v);
        Want::parse(&v.to_string()).err()
    };
    assert_eq!(err(&|_| {}), None);
    let other = new_key().1;
    assert_eq!(
        err(&|v| v["view"]["publicKey"] = json!(other)),
        Some("not_registered")
    );
    assert_eq!(
        err(&|v| v["view"]["direct"] = Value::Null),
        Some("not_accepted")
    );
    assert_eq!(
        err(&|v| v["view"]["direct"]["requests"] = json!(false)),
        Some("not_accepted")
    );
    for bad in ["http://a.example.com", "https://u@a.example.com", ""] {
        assert_eq!(
            err(&|v| v["view"]["direct"]["relayUrls"][1] = json!(bad)),
            Some("bad_relay")
        );
    }
    assert_eq!(err(&|v| v["door"] = json!("short")), Some("bad_place"));
    assert_eq!(err(&|v| v["host"] = json!("a\r\nx: y")), Some("bad_place"));
    assert_eq!(err(&|v| v["dir"] = json!("tmp")), Some("bad_place"));
}

#[test]
fn signs_only_the_registration_text() {
    let (secret, public) = new_key();
    let sig = prove(&secret, "acc", "n1").unwrap();
    assert_eq!(sig.len(), 128);
    let bytes: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&sig[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    let sig = iroh::Signature::from_bytes(&bytes.try_into().unwrap());
    let text = format!("harkroom-session-device-key/v1\nacc\nn1\n{public}");
    let id: EndpointId = public.parse().unwrap();
    id.verify(text.as_bytes(), &sig).unwrap();
    assert!(prove(&secret, "acc\nx", "n1").is_none());
    assert!(prove("zz", "acc", "n1").is_none());
}

/// 폴더 0700·소켓 0600, 남은 소켓은 지우고, 놓으면 파일이 사라진다. 긴 폴더는 상대 경로로 연다.
/// 자리(cwd)를 옮기는 시험이라 한 시험에 둔다.
#[test]
fn the_socket_is_private_and_opens_even_in_a_long_folder() {
    let was = std::env::current_dir().unwrap();
    let base = dir("p");
    std::fs::create_dir(&base).unwrap();
    for long in [false, true] {
        let d = if long {
            base.join("x".repeat(110))
        } else {
            base.join("s")
        };
        let old = Place::open(&d).unwrap();
        let left = old.file.clone();
        std::mem::forget(old);
        let p = Place::open(&d).unwrap();
        assert!(!left.exists());
        assert_eq!(p.reach.starts_with('/'), !long);
        assert_eq!((mode(&d), mode(&p.file)), (0o700, 0o600));
        std::os::unix::net::UnixStream::connect(&p.reach).unwrap();
        let file = p.file.clone();
        drop(p);
        assert!(!file.exists());
    }
    std::env::set_current_dir(was).unwrap();
    std::os::unix::fs::symlink("/tmp", base.join("l")).unwrap();
    assert_eq!(Place::open(&base.join("l")).err(), Some("socket_dir"));
    let _ = std::fs::remove_dir_all(&base);
}

async fn ask(reach: &str, head: &str) -> String {
    let mut c = tokio::net::UnixStream::connect(reach).await.unwrap();
    c.write_all(head.as_bytes()).await.unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out).await;
    out
}

/// 진짜 iroh 연결 위에서: 열쇠와 `Host` 가 맞고 `Origin` 이 없는 요청만 서버에 닿고, 길이 끝나면 거둔다.
#[tokio::test(flavor = "multi_thread")]
async fn carries_only_the_apps_requests_and_tells_when_it_ends() {
    let r = rig(61).await;
    let d = dir("c");
    let place = Place::open(&d).unwrap();
    let reach = place.reach.clone();
    let said = Arc::new(Mutex::new(vec![]));
    let log = said.clone();
    let say: Say = Arc::new(move |s| log.lock().unwrap().push(s));
    let c = r.conn.clone();
    let task = tokio::spawn(async move {
        let (tx, _keep) = watch::channel(State::Off);
        let steady = Duration::from_millis(50);
        carry(
            &c,
            &tx,
            &place,
            "a.example.com".into(),
            DOOR.into(),
            steady,
            say,
        )
        .await;
    });
    while said.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*said.lock().unwrap(), [Said::Up]);
    let req = |door: &str, host: &str, more: &str| {
        format!(
            "POST /{door}/channels/1 HTTP/1.1\r\nHost: {host}\r\n{more}Content-Length: 0\r\n\r\n"
        )
    };
    for bad in [
        req(&"f".repeat(32), HERE, ""),
        req(DOOR, "a.example.com", ""),
        req(DOOR, HERE, "Origin: tauri://localhost\r\n"),
    ] {
        assert!(ask(&reach, &bad).await.starts_with("HTTP/1.1 403"));
    }
    assert!(r.served.lock().unwrap().is_empty());
    let ok = ask(&reach, &req(DOOR, HERE, "Idempotency-Key: k1\r\n")).await;
    assert!(ok.starts_with("HTTP/1.1 201"), "{ok}");
    let seen = r.served.lock().unwrap()[0].clone();
    assert!(seen.starts_with("POST /channels/1 HTTP/1.1\r\nhost: a.example.com\r\n"));
    assert!(seen.contains("Idempotency-Key: k1") && !seen.contains(DOOR));
    r.conn.close(0u32.into(), b"x");
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// 멈추면 곧바로 끝을 알리고 소켓 파일이 사라진다. 서버에 닿지 못해도 같다.
#[test]
fn stopping_ends_it_and_removes_the_socket() {
    let mut v = want();
    let d = dir("e");
    v["dir"] = json!(d);
    let (tx, rx) = std::sync::mpsc::channel();
    let say: Say = Arc::new(move |s| tx.send(s).unwrap());
    let (stop, reach) = start(Want::parse(&v.to_string()).unwrap(), say).unwrap();
    assert!(Path::new(&reach).exists());
    stop.send_replace(true);
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(Said::Ended));
    assert!(!Path::new(&reach).exists());
    let _ = std::fs::remove_dir_all(&d);
}
