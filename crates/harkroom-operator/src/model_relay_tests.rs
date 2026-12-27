//! 모델 중계(R1a) 시험 — 가짜 모델 서버와 가짜 키로만 돈다.
use super::*;
use std::sync::mpsc;

const REAL_A: &str = "sk-fake-real-key-AAAA";
const REAL_B: &str = "sk-fake-real-key-BBBB";

/// 요청 하나를 본문까지 읽는다(가짜 서버용).
fn read_whole(c: &mut TcpStream) -> Option<Request> {
    let until = Instant::now() + Duration::from_secs(5);
    let (req, early) = read_head(c, until)?;
    if let BodyLen::Is(n) = req.body_len() {
        read_body(c, &req, early, n, until)?;
    }
    Some(req)
}

/// 가짜 모델 서버 — 받은 요청 머리를 통째로 채널에 넣고, SSE 두 조각을 사이를 두고 흘린다.
fn fake_upstream() -> (u16, mpsc::Receiver<String>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Some(req) = read_whole(&mut c) else {
                    return;
                };
                let head = req
                    .headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let _ = tx.send(format!("{} {}\n{head}", req.method, req.target));
                let first = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}\n\n";
                let second = "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n";
                let _ = c.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
                );
                for part in [first, second] {
                    let _ = c.write_all(format!("{:x}\r\n{part}\r\n", part.len()).as_bytes());
                    let _ = c.flush();
                    std::thread::sleep(Duration::from_millis(150));
                }
                let _ = c.write_all(b"0\r\n\r\n");
            });
        }
    });
    (port, rx)
}

/// 중계에 요청 하나를 보내고 (상태, 응답 전문)을 받는다. `on_first` 는 첫 조각을 받은 때 불린다.
fn call(port: u16, method: &str, target: &str, auth: &str) -> (u16, String) {
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let body = r#"{"model":"m","stream":true}"#;
    c.write_all(
        format!(
            "{method} {target} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{auth}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    let status = out
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, out)
}

fn bearer(k: &str) -> String {
    format!("authorization: Bearer {k}")
}

#[test]
fn off_by_default_opens_nothing() {
    assert!(!enabled(None));
    for v in ["", "0", "true", "on", " 1"] {
        assert!(!enabled(Some(v)), "{v:?}");
    }
    assert!(enabled(Some("1")));
    // 이 시험 프로세스는 환경 값을 켜지 않았다 — 띄우기를 불러도 중계는 없다.
    if std::env::var(ENV_SWITCH).is_err() {
        start_process_if_enabled();
        assert!(process().for_lease(Some("l1")).is_off());
        assert!(process().for_lease(None).is_off());
        // 꺼져 있을 때 지우기는 아무 일도 하지 않는다.
        process().revoke_leases(&["l1".to_string()]);
    }
}

#[test]
fn streams_one_turn_with_the_real_key_only_upstream() {
    let (up, seen) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    let issued = relay
        .issue(
            "lease-a",
            &format!("http://127.0.0.1:{up}"),
            REAL_A.as_bytes().to_vec(),
        )
        .unwrap();
    assert!(issued.key.starts_with(KEY_PREFIX) && !issued.key.contains(REAL_A));
    assert_eq!(
        issued.base_url,
        format!("http://127.0.0.1:{}", relay.port())
    );

    // 첫 조각이 둘째 조각보다 먼저 도착한다(모아서 한 번에 주지 않는다).
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, relay.port())).unwrap();
    let body = "{}";
    c.write_all(
        format!(
            "POST /v1/messages?beta=true HTTP/1.1\r\nhost: 127.0.0.1:{}\r\n{}\r\nanthropic-version: 2023-06-01\r\ncontent-length: {}\r\n\r\n{body}",
            relay.port(),
            bearer(&issued.key),
            body.len()
        )
        .as_bytes(),
    )
    .unwrap();
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    let started = std::time::Instant::now();
    let mut first_at = None;
    loop {
        let n = c.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&got);
        if first_at.is_none() && text.contains("message_start") {
            assert!(!text.contains("message_delta"), "조각이 모여서 왔다");
            first_at = Some(started.elapsed());
        }
    }
    let text = String::from_utf8_lossy(&got);
    assert!(text.starts_with("HTTP/1.1 200"));
    assert!(text.contains("content-type: text/event-stream"));
    assert!(text.contains("message_delta") && text.ends_with("0\r\n\r\n"));
    assert!(first_at.is_some());

    // 모델 서버에는 진짜 키만 갔다. 임시 열쇠는 가지 않았다.
    let up_req = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(up_req.starts_with("POST /v1/messages?beta=true"));
    assert!(up_req.contains(&format!("authorization: Bearer {REAL_A}")));
    assert!(up_req.contains("anthropic-version: 2023-06-01"));
    assert!(!up_req.contains(KEY_PREFIX));
    // 응답에도 진짜 키는 없다.
    assert!(!text.contains(REAL_A));

    // 사용량은 중계가 센다.
    assert_eq!(
        relay.usage_of("lease-a"),
        Usage {
            requests: 1,
            input_tokens: 11,
            output_tokens: 7,
            ..Usage::default()
        }
    );
    relay.shutdown();
}

#[test]
fn x_api_key_style_is_kept() {
    let (up, seen) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    // 경로가 있는 위쪽 주소(OpenAI 꼴) — 이 기기 주소도 같은 경로를 갖는다.
    let issued = relay
        .issue(
            "l",
            &format!("http://127.0.0.1:{up}/v1/"),
            b"sk-fake-x\n".to_vec(),
        )
        .unwrap();
    assert_eq!(
        issued.base_url,
        format!("http://127.0.0.1:{}/v1", relay.port())
    );
    let (s, _) = call(
        relay.port(),
        "POST",
        "/v1/responses",
        &format!("x-api-key: {}", issued.key),
    );
    assert_eq!(s, 200);
    let up_req = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(up_req.starts_with("POST /v1/responses\n"));
    assert!(up_req.contains("x-api-key: sk-fake-x") && !up_req.contains("authorization"));
    relay.shutdown();
}

#[test]
fn unknown_and_revoked_keys_get_401_and_never_reach_upstream() {
    let (up, seen) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    let upstream = format!("http://127.0.0.1:{up}");
    let a = relay.issue("lease-a", &upstream, REAL_A.into()).unwrap();
    let p = relay.port();

    // 모르는 열쇠 · 열쇠 없음 · 진짜 키를 그대로 들고 온 것 — 전부 401.
    for auth in [
        bearer("hkr_0000"),
        bearer(REAL_A),
        "x-other: 1".to_string(),
        format!("x-api-key: {REAL_A}"),
    ] {
        let (s, text) = call(p, "POST", "/v1/messages", &auth);
        assert_eq!(s, 401, "{auth}");
        assert!(text.contains("relay_key_invalid") && !text.contains(REAL_A));
    }
    // 모르는 열쇠에게는 길이 있는지도 알려 주지 않는다.
    assert_eq!(call(p, "GET", "/v1/models", &bearer("hkr_x")).0, 401);

    // 지운 열쇠는 다음 요청부터 401.
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&a.key)).0, 200);
    seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(relay.revoke_lease("lease-a"), 1);
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&a.key)).0, 401);
    assert_eq!(relay.revoke_lease("lease-a"), 0);
    assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    relay.shutdown();
}

#[test]
fn only_model_call_paths_pass() {
    let (up, seen) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    let a = relay
        .issue("l", &format!("http://127.0.0.1:{up}"), REAL_A.into())
        .unwrap();
    let p = relay.port();
    let auth = bearer(&a.key);
    for t in [
        "/",
        "/v1/models",
        "/v1/files",
        "/v1/messages/batches",
        "/v1/messagesx",
        "/v1/organizations/usage",
        "/healthz",
    ] {
        assert_eq!(call(p, "POST", t, &auth).0, 404, "{t}");
    }
    // 돌아가는 경로 꼴은 읽지도 않고 거절한다.
    for t in ["/v1/messages/../files", "//v1/messages", "/v1/%6dessages"] {
        assert_eq!(call(p, "POST", t, &auth).0, 400, "{t}");
    }
    assert_eq!(call(p, "GET", "/v1/messages", &auth).0, 405);
    // 다른 이름으로 온 요청(Host 가 이 포트가 아님)은 열쇠가 맞아도 401.
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
    c.write_all(
        format!("POST /v1/messages HTTP/1.1\r\nhost: evil.example\r\n{auth}\r\ncontent-length: 0\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    assert!(out.starts_with("HTTP/1.1 401"));
    assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    relay.shutdown();
}

#[test]
fn a_key_belongs_to_one_lease() {
    let (up_a, seen_a) = fake_upstream();
    let (up_b, seen_b) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    let a = relay
        .issue(
            "lease-a",
            &format!("http://127.0.0.1:{up_a}"),
            REAL_A.into(),
        )
        .unwrap();
    let b = relay
        .issue(
            "lease-b",
            &format!("http://127.0.0.1:{up_b}"),
            REAL_B.into(),
        )
        .unwrap();
    assert_ne!(a.key, b.key);
    let p = relay.port();
    // A 의 열쇠는 A 의 서버·A 의 키로만 간다.
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&a.key)).0, 200);
    let ra = seen_a.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(ra.contains(REAL_A) && !ra.contains(REAL_B));
    assert!(seen_b.recv_timeout(Duration::from_millis(200)).is_err());
    // A 임대가 끝나도 B 는 산다. A 의 열쇠로는 B 의 것을 못 쓴다.
    relay.revoke_lease("lease-a");
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&a.key)).0, 401);
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&b.key)).0, 200);
    assert!(
        seen_b
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .contains(REAL_B)
    );
    assert_eq!(relay.usage_of("lease-b").requests, 1);
    // 끝난 임대가 쓴 것은 받았다고 할 때까지 남는다.
    assert_eq!(relay.usage_of("lease-a").requests, 1);
    for c in relay.usage_counted() {
        relay.usage_received(&c, true, None);
    }
    assert_eq!(relay.usage_of("lease-a").requests, 0);
    assert_eq!(relay.usage_of("lease-b").requests, 1);
    relay.shutdown();
}

#[test]
fn restart_kills_every_old_key() {
    let (up, seen) = fake_upstream();
    let upstream = format!("http://127.0.0.1:{up}");
    let old = ModelRelay::start().unwrap();
    let k1 = old.issue("l1", &upstream, REAL_A.into()).unwrap();
    let k2 = old.issue("l2", &upstream, REAL_B.into()).unwrap();
    old.shutdown();
    assert!(old.issue("l3", &upstream, REAL_A.into()).is_none());
    drop(old);
    // 다시 뜬 중계는 옛 열쇠를 하나도 모른다.
    let new = ModelRelay::start().unwrap();
    for k in [&k1.key, &k2.key] {
        assert_eq!(call(new.port(), "POST", "/v1/messages", &bearer(k)).0, 401);
    }
    assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    new.shutdown();
}

#[test]
fn bad_values_are_not_issued() {
    let relay = ModelRelay::start().unwrap();
    for v in ["", "\n", "a\nb", "a\0b"] {
        assert!(
            relay.issue("l", "https://h.example", v.into()).is_none(),
            "{v:?}"
        );
    }
    assert!(
        relay
            .issue("", "https://h.example", b"k".to_vec())
            .is_none()
    );
    assert!(relay.issue("l", "no-scheme", b"k".to_vec()).is_none());
    relay.shutdown();
}

#[test]
fn swap_answer_replaces_the_value_and_leaves_other_answers_alone() {
    let relay = ModelRelay::start().unwrap();
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
    let up = |_: &Value| Some("https://api.example/v1".to_string());

    // 값이 든 답 — 진짜 값은 사라지고 임시 열쇠가 들어간다. 다른 칸은 그대로다.
    let text = format!(
        r#"{{"secret":{{"id":"s1","name":"n"}},"valueBase64":"{}"}}"#,
        b64(REAL_A)
    );
    let out = swap_answer(&relay, "lease-a", 200, &text, &up)
        .unwrap()
        .unwrap();
    assert!(!out.contains(&b64(REAL_A)) && !out.contains(REAL_A));
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["secret"]["id"], "s1");
    let key = base64::engine::general_purpose::STANDARD
        .decode(v["valueBase64"].as_str().unwrap())
        .unwrap();
    let key = String::from_utf8(key).unwrap();
    assert!(key.starts_with(KEY_PREFIX));
    assert!(relay.find(&key).is_some_and(|e| e.lease_id == "lease-a"));
    assert_eq!(
        relay.local_base("https://api.example/v1").unwrap(),
        format!("http://127.0.0.1:{}/v1", relay.port())
    );
    // 러너와 같은 주소 규칙이 이 기기 주소를 받는다.
    assert!(
        crate::local_agents::normalize_provider_base_url(
            &relay.local_base("https://api.example/v1").unwrap()
        )
        .is_some()
    );

    // 값이 없는 답(거절·조합 없음·풀 조합·옛 서버 404)은 건드리지 않는다.
    for (s, t) in [
        (404, ""),
        (403, r#"{"error":{"code":"not_granted"}}"#),
        (200, r#"{"kind":"none"}"#),
        (200, r#"{"kind":"pool"}"#),
        (200, "not json"),
    ] {
        assert_eq!(swap_answer(&relay, "l", s, t, &up), Ok(None), "{t}");
    }
    // 바꾸지 못하면 실패다 — 진짜 값을 그대로 넘기지 않는다.
    let none = |_: &Value| None;
    assert_eq!(swap_answer(&relay, "l", 200, &text, &none), Err(SwapFailed));
    assert_eq!(
        swap_answer(&relay, "l", 200, r#"{"valueBase64":"!!"}"#, &up),
        Err(SwapFailed)
    );
    let empty = format!(r#"{{"valueBase64":"{}"}}"#, b64("a\nb"));
    assert_eq!(swap_answer(&relay, "l", 200, &empty, &up), Err(SwapFailed));
    relay.shutdown();
}

#[test]
fn failing_to_open_the_port_is_not_the_same_as_off() {
    let fail = || Err(std::io::Error::from(std::io::ErrorKind::AddrInUse));
    assert!(mode_from(false, || panic!("꺼짐이면 열지 않는다")).is_off());
    let failed = mode_from(true, fail);
    assert!(matches!(failed, RelayMode::Failed));
    // 값이 든 답은 닫히고, 값이 없는 답은 그대로다.
    let run = |mode: &RelayMode, status: u16, text: &str| {
        relay_answer(
            mode,
            &std::cell::Cell::new(false),
            "l",
            (status, text.to_string()),
            &|_| Some("https://api.example".into()),
            &|| true,
        )
    };
    let text = r#"{"secret":{"id":"s1"},"valueBase64":"c2stZmFrZQ=="}"#;
    assert_eq!(run(&failed, 200, text), (502, SWAP_FAILED_BODY.to_string()));
    let none = r#"{"kind":"none"}"#;
    assert_eq!(run(&failed, 200, none), (200, none.to_string()));
    assert_eq!(run(&RelayMode::Off, 200, text), (200, text.to_string()));
}

fn quick() -> Limits {
    Limits {
        head: Duration::from_millis(400),
        body: Duration::from_millis(400),
    }
}

fn send(port: u16, text: &str) -> TcpStream {
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c.write_all(text.as_bytes()).unwrap();
    c
}

fn status_line(c: &mut TcpStream) -> String {
    let mut buf = [0u8; 12];
    match c.read_exact(&mut buf) {
        Ok(()) => String::from_utf8_lossy(&buf).into_owned(),
        Err(e) => format!("{:?}", e.kind()),
    }
}

#[test]
fn refusals_do_not_wait_for_the_body() {
    let relay = ModelRelay::start().unwrap();
    let p = relay.port();
    let a = relay
        .issue("l", "https://api.example", REAL_A.into())
        .unwrap();
    let head = |method: &str, path: &str, key: &str| {
        format!(
            "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\ncontent-length: 1000000\r\n\r\n",
            bearer(key)
        )
    };
    // 본문을 한 글자도 보내지 않아도 곧바로 거절 답이 온다.
    for (text, want) in [
        (head("POST", "/v1/messages", "hkr_x"), "HTTP/1.1 401"),
        (head("POST", "/v1/files", &a.key), "HTTP/1.1 404"),
        (head("GET", "/v1/messages", &a.key), "HTTP/1.1 405"),
    ] {
        let started = Instant::now();
        assert_eq!(status_line(&mut send(p, &text)), want);
        assert!(started.elapsed() < Duration::from_secs(2), "{want}");
    }
    // 본문을 다 보내는 쪽도 거절 답을 읽는다.
    let mut c = send(p, &head("POST", "/v1/messages", "hkr_x"));
    c.write_all(&vec![b'a'; 1_000_000]).unwrap();
    assert_eq!(status_line(&mut c), "HTTP/1.1 401");
    relay.shutdown();
}

#[test]
fn slow_requests_hit_a_total_deadline() {
    let relay = ModelRelay::start_with(quick(), None).unwrap();
    let p = relay.port();
    let a = relay
        .issue("l", "https://api.example", REAL_A.into())
        .unwrap();
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\ncontent-length: 1000\r\n\r\n",
        bearer(&a.key)
    );
    // 100ms 마다 한 글자씩 — 읽기 한 번은 늘 짧지만 전체는 한도를 넘는다.
    for first in ["POST /v1/messages HTTP/1.1\r\nx: ", head.as_str()] {
        let mut c = send(p, first);
        let mut w = c.try_clone().unwrap();
        let drip = std::thread::spawn(move || {
            for _ in 0..30 {
                if w.write_all(b"a").is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let started = Instant::now();
        assert_eq!(status_line(&mut c), "HTTP/1.1 400");
        assert!(started.elapsed() < Duration::from_millis(2000));
        drop(c);
        drip.join().unwrap();
    }
    relay.shutdown();
}

#[test]
fn one_lease_cannot_take_every_connection() {
    let relay = ModelRelay::start().unwrap();
    let p = relay.port();
    let up = "https://api.example";
    let a = relay.issue("lease-a", up, REAL_A.into()).unwrap();
    // 같은 임대의 다른 열쇠도 같은 수에 든다.
    let a2 = relay.issue("lease-a", up, REAL_A.into()).unwrap();
    let b = relay.issue("lease-b", up, REAL_B.into()).unwrap();
    let head = |key: &str| {
        format!(
            "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\nexpect: 100-continue\r\ncontent-length: 5\r\n\r\n",
            bearer(key)
        )
    };
    // 자리를 쥔 연결은 100 을 받고 본문을 기다린다.
    let mut held = Vec::new();
    for _ in 0..LEASE_CONN_MAX {
        let mut c = send(p, &head(&a.key));
        assert_eq!(status_line(&mut c), "HTTP/1.1 100");
        held.push(c);
    }
    let mut over = send(p, &head(&a2.key));
    assert_eq!(status_line(&mut over), "HTTP/1.1 429");
    // 거절하는 동안에도 확인한 자리는 제 몫만 쥔다.
    assert_eq!(relay.conns.load(Ordering::SeqCst), LEASE_CONN_MAX);
    assert_eq!(status_line(&mut send(p, &head(&b.key))), "HTTP/1.1 100");
    // 놓으면 다시 받는다.
    drop(held);
    let ok = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        status_line(&mut send(p, &head(&a.key))) == "HTTP/1.1 100"
    });
    assert!(ok);
    relay.shutdown();
}

/// 받은 첫 줄을 적고 502 로 답하는 가짜 프록시.
fn fake_proxy() -> (ureq::Proxy, mpsc::Receiver<String>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let mut got = Vec::new();
            let mut buf = [0u8; 8192];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf) {
                    Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
            let _ = c.write_all(b"HTTP/1.1 502 no\r\ncontent-length: 0\r\n\r\n");
        }
    });
    (
        ureq::Proxy::new(&format!("http://127.0.0.1:{port}")).unwrap(),
        rx,
    )
}

#[test]
fn a_local_upstream_never_goes_through_a_proxy() {
    let (up, seen) = fake_upstream();
    let (proxy, proxied) = fake_proxy();
    let relay = ModelRelay::start_with(Limits::default(), Some(proxy)).unwrap();
    let p = relay.port();
    let a = relay
        .issue("l", &format!("http://127.0.0.1:{up}"), REAL_A.into())
        .unwrap();
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&a.key)).0, 200);
    assert!(seen.recv_timeout(Duration::from_secs(5)).is_ok());
    assert!(proxied.recv_timeout(Duration::from_millis(300)).is_err());
    // https 위쪽은 프록시를 따르되 터널만 청한다 — 프록시가 보는 글에 키가 없다.
    let b = relay
        .issue("l", "https://api.example", REAL_B.into())
        .unwrap();
    assert_eq!(call(p, "POST", "/v1/messages", &bearer(&b.key)).0, 502);
    let got = proxied.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(got.starts_with("CONNECT api.example:443"), "{got}");
    assert!(!got.contains(REAL_B) && !got.contains(KEY_PREFIX));
    relay.shutdown();
}

#[test]
fn a_cut_upstream_stream_is_not_closed_as_complete() {
    for head in [
        "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n",
        "HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nhello",
    ] {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let up = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            read_whole(&mut c);
            c.write_all(head.as_bytes()).unwrap();
        });
        let relay = ModelRelay::start().unwrap();
        let a = relay
            .issue("l", &format!("http://127.0.0.1:{up}"), REAL_A.into())
            .unwrap();
        let (s, text) = call(relay.port(), "POST", "/v1/messages", &bearer(&a.key));
        assert_eq!(s, 200);
        assert!(text.contains("hello"));
        assert!(!text.ends_with("0\r\n\r\n"), "{text:?}");
        relay.shutdown();
    }
}

#[test]
fn a_connection_that_never_got_a_thread_gives_its_place_back() {
    let relay = ModelRelay::start().unwrap();
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    for _ in 0..WAIT_MAX + 1 {
        let _c = TcpStream::connect(addr).unwrap();
        let (conn, _) = l.accept().unwrap();
        relay.accept(conn, &|_| {
            Err(std::io::Error::from(std::io::ErrorKind::WouldBlock))
        });
    }
    assert!(lock(&relay.waiting).is_empty());
    // 자리가 남아 있어 판정까지 간다.
    let s = call(relay.port(), "POST", "/v1/messages", &bearer("hkr_x")).0;
    assert_eq!(s, 401);
    relay.shutdown();
}

#[test]
fn unverified_and_verified_connections_use_separate_places() {
    let relay = ModelRelay::start().unwrap();
    let p = relay.port();
    let up = "https://api.example";
    let head = |key: &str| {
        format!(
            "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\nexpect: 100-continue\r\ncontent-length: 5\r\n\r\n",
            bearer(key)
        )
    };
    // 열쇠 없이 머리도 다 안 보내는 연결로 확인 전 자리를 다 채운다.
    let mut idle: Vec<_> = (0..WAIT_MAX).map(|_| send(p, "POST ")).collect();
    let full = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        lock(&relay.waiting).len() == WAIT_MAX
    });
    assert!(full);
    // 그래도 열쇠가 맞는 연결은 확인한 자리를 끝까지 채울 수 있다.
    let mut held = Vec::new();
    for i in 0..CONN_MAX {
        let lease = format!("lease-{}", i / LEASE_CONN_MAX);
        let k = relay.issue(&lease, up, REAL_A.into()).unwrap().key;
        let mut c = send(p, &head(&k));
        assert_eq!(status_line(&mut c), "HTTP/1.1 100", "{i}");
        held.push(c);
    }
    // 자리를 내준 것은 가장 오래된, 확인 전 연결이다.
    assert_eq!(status_line(&mut idle[0]), "UnexpectedEof");
    // 확인한 자리가 다 차면 열쇠가 맞아도 503, 확인 전 판정(401)은 그대로 돈다.
    let k = relay.issue("lease-more", up, REAL_B.into()).unwrap().key;
    assert_eq!(status_line(&mut send(p, &head(&k))), "HTTP/1.1 503");
    assert_eq!(status_line(&mut send(p, &head("hkr_x"))), "HTTP/1.1 401");
    // 놓으면 다시 받는다.
    drop(held);
    let ok = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        status_line(&mut send(p, &head(&k))) == "HTTP/1.1 100"
    });
    assert!(ok);
    relay.shutdown();
}

fn json_call(p: u16, key: &str, target: &str, extra: &str, body: &str) -> (u16, String) {
    let mut c = send(
        p,
        &format!(
            "POST {target} HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            bearer(key),
            body.len()
        ),
    );
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    (out[9..12].parse().unwrap(), out)
}

#[test]
fn asked_leases_go_through_the_header_and_body_rules_and_others_do_not() {
    let (up, seen) = fake_upstream();
    let relay = ModelRelay::start().unwrap();
    let p = relay.port();
    let base = format!("http://127.0.0.1:{up}");
    relay.ask("theirs", Some("b"));
    let theirs = relay.issue("theirs", &base, REAL_A.into()).unwrap().key;
    let mine = relay.issue("mine", &base, REAL_A.into()).unwrap().key;
    let extra = "openai-organization: org-x\r\nanthropic-version: 2023-06-01\r\n";
    let stored = r#"{"previous_response_id":"r"}"#;

    let (s, out) = json_call(p, &theirs, "/v1/messages", extra, stored);
    assert_eq!(s, 400);
    assert!(out.contains("relay_body_not_allowed"));
    assert!(seen.try_recv().is_err(), "위쪽으로 안 갔다");
    json_call(
        p,
        &theirs,
        "/v1/messages?beta=true&x=1",
        extra,
        r#"{"model":"m"}"#,
    );
    let got = seen
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .to_lowercase();
    assert!(got.contains("anthropic-version: 2023-06-01"), "{got}");
    assert!(!got.contains("org-x") && !got.contains("x=1"), "{got}");

    json_call(p, &mine, "/v1/messages?x=1", extra, stored);
    let got = seen
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .to_lowercase();
    assert!(got.contains("org-x") && got.contains("x=1"), "{got}");

    // 크기는 본문을 받기 전에 본다.
    let big = crate::relay_rules::BODY_MAX + 1;
    let head = |key: &str| {
        format!(
            "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\nexpect: 100-continue\r\ncontent-length: {big}\r\n\r\n",
            bearer(key)
        )
    };
    assert_eq!(status_line(&mut send(p, &head(&theirs))), "HTTP/1.1 413");
    assert_eq!(status_line(&mut send(p, &head(&mine))), "HTTP/1.1 100");
    relay.shutdown();
}

#[test]
fn one_person_cannot_take_every_connection() {
    let relay = ModelRelay::start().unwrap();
    let p = relay.port();
    let key = |lease: &str, who: Option<&str>| {
        relay.ask(lease, who);
        relay
            .issue(lease, "https://api.example", REAL_A.into())
            .unwrap()
            .key
    };
    let head = |key: &str| {
        format!(
            "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\nexpect: 100-continue\r\ncontent-length: 5\r\n\r\n",
            bearer(key)
        )
    };
    let mut held = Vec::new();
    // 두 사람이 제 몫을 다 채워도 임대 하나 몫은 남는다.
    for who in ["b", "c"] {
        for i in 0..PERSON_CONN_MAX {
            let k = key(&format!("{who}{}", i / LEASE_CONN_MAX), Some(who));
            let mut c = send(p, &head(&k));
            assert_eq!(status_line(&mut c), "HTTP/1.1 100", "{who}{i}");
            held.push(c);
        }
        let more = key(&format!("{who}-more"), Some(who));
        assert_eq!(status_line(&mut send(p, &head(&more))), "HTTP/1.1 429");
    }
    let unknown = key("u", None);
    for i in 0..LEASE_CONN_MAX {
        let mut c = send(p, &head(&unknown));
        assert_eq!(status_line(&mut c), "HTTP/1.1 100", "{i}");
        held.push(c);
    }
    relay.shutdown();
}

#[test]
fn a_key_moves_to_the_credential_the_server_chose_last() {
    let relay = ModelRelay::start().unwrap();
    let up = "https://api.example";
    let issue = |lease: &str, secret: &str, real: &str| {
        relay
            .issue_for(lease, Some(secret), up, real.into())
            .unwrap()
            .key
    };
    let first = issue("l", "s1", REAL_A);
    let again = issue("l", "s1", REAL_A);
    let other = issue("m", "s1", REAL_A);
    assert!(relay.find(&first).is_some() && relay.find(&again).is_some());
    let next = issue("l", "s2", REAL_B);
    assert_eq!(relay.find(&next).unwrap().real, REAL_B.as_bytes());
    assert!(relay.find(&first).is_none() && relay.find(&again).is_none());
    assert!(relay.find(&other).is_some(), "다른 임대는 그대로다");
    relay.shutdown();
}

#[test]
fn a_waiting_connection_uses_one_socket() {
    let relay = ModelRelay::start().unwrap();
    let _c = send(relay.port(), "POST ");
    let shared = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        lock(&relay.waiting)
            .values()
            .next()
            .is_some_and(|c| Arc::strong_count(c) == 2)
    });
    assert!(shared, "장부와 스레드가 같은 소켓을 나눠 쥔다");
    relay.shutdown();
}

/// 요청을 다 읽고 정해 둔 글만 보낸 뒤 끊는 모델 서버.
fn canned_upstream(answer: &'static str) -> u16 {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            if read_whole(&mut c).is_some() {
                let _ = c.write_all(answer.as_bytes());
            }
        }
    });
    port
}

fn wait_for(done: impl Fn() -> bool) {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !done() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 머리와 첫 조각을 보내고, 신호가 오면 나머지를 보내는 모델 서버.
fn two_part_upstream(first: String, rest: String) -> (u16, mpsc::Sender<()>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (go, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        read_whole(&mut c);
        c.write_all(first.as_bytes()).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(10));
        for part in rest.as_bytes().chunks(4096) {
            if c.write_all(part).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    (port, go)
}

#[test]
fn an_answer_already_made_is_read_to_its_usage_after_the_caller_leaves() {
    let pad = "x".repeat(200_000);
    let whole =
        format!(r#"{{"content":"{pad}","usage":{{"input_tokens":3,"output_tokens":100000}}}}"#);
    // 받는 쪽이 끊거나, 도는 사이 열쇠가 죽거나.
    for revoke in [false, true] {
        let (up, go) = two_part_upstream(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
                whole.len(),
                &whole[..100]
            ),
            whole[100..].to_string(),
        );
        let relay = ModelRelay::start().unwrap();
        let p = relay.port();
        let k = relay
            .issue("l", &format!("http://127.0.0.1:{up}"), REAL_A.into())
            .unwrap();
        let mut c = send(
            p,
            &format!(
                "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\n{}\r\ncontent-length: 2\r\n\r\n{{}}",
                bearer(&k.key)
            ),
        );
        let mut buf = [0u8; 64];
        assert!(c.read(&mut buf).unwrap() > 0);
        if revoke {
            relay.revoke_lease("l");
        } else {
            c.shutdown(std::net::Shutdown::Both).unwrap();
            drop(c);
        }
        go.send(()).unwrap();
        let want = Usage {
            requests: 1,
            input_tokens: 3,
            output_tokens: 100_000,
            ..Usage::default()
        };
        wait_for(|| relay.usage_of("l") == want);
        assert_eq!(relay.usage_of("l"), want, "revoke={revoke}");
        relay.shutdown();
    }
}

#[test]
fn what_an_unfinished_or_refused_answer_costs() {
    // `call` 이 보내는 본문은 27 바이트다.
    let guessed = |output_tokens| Usage {
        requests: 1,
        estimated: 1,
        input_tokens: 14,
        output_tokens,
        ..Usage::default()
    };
    let free = Usage {
        requests: 1,
        ..Usage::default()
    };
    const CUT: &str = "HTTP/1.1 200 OK\r\ncontent-length: 900\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"0123456789\"}}]}\n\n";
    const REFUSED: &str = "HTTP/1.1 429 No\r\ncontent-length: 2\r\n\r\n{}";
    const TOKENS: &str = "HTTP/1.1 200 OK\r\ncontent-length: 19\r\n\r\n{\"input_tokens\":50}";
    let closed = {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let relay = ModelRelay::start().unwrap();
    for (lease, up, path, want) in [
        (
            "cut",
            canned_upstream(CUT),
            "/v1/chat/completions",
            guessed(5),
        ),
        ("silent", canned_upstream(""), "/v1/messages", guessed(0)),
        ("refused", canned_upstream(REFUSED), "/v1/messages", free),
        (
            "count",
            canned_upstream(TOKENS),
            "/v1/messages/count_tokens",
            free,
        ),
        ("closed", closed, "/v1/messages", free),
    ] {
        let k = relay
            .issue(lease, &format!("http://127.0.0.1:{up}"), REAL_A.into())
            .unwrap();
        call(relay.port(), "POST", path, &bearer(&k.key));
        // 셈은 답을 다 보낸 뒤에 적힌다. 어림한 출력은 걸린 시간만큼 더 클 수 있다.
        let same = |got: Usage| {
            got.output_tokens >= want.output_tokens
                && (want.estimated == 1 || got.output_tokens == want.output_tokens)
                && Usage {
                    output_tokens: want.output_tokens,
                    ..got
                } == want
        };
        wait_for(|| same(relay.usage_of(lease)));
        assert!(
            same(relay.usage_of(lease)),
            "{lease} {:?}",
            relay.usage_of(lease)
        );
    }
    relay.shutdown();
}

#[test]
fn a_request_without_an_answer_costs_the_time_it_took() {
    const WAIT: Duration = Duration::from_millis(400);
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let up = l.local_addr().unwrap().port();
    // 요청을 다 읽고 한참 뒤 아무 답 없이 끊는 모델 서버.
    std::thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        assert!(read_whole(&mut c).is_some());
        std::thread::sleep(WAIT);
    });
    let relay = ModelRelay::start().unwrap();
    let k = relay
        .issue("l", &format!("http://127.0.0.1:{up}"), REAL_A.into())
        .unwrap();
    let began = std::time::Instant::now();
    let (status, _) = call(relay.port(), "POST", "/v1/messages", &bearer(&k.key));
    let took = began.elapsed();
    assert_eq!(status, 502);
    let got = relay.usage_of("l");
    assert_eq!((got.requests, got.estimated, got.input_tokens), (1, 1, 14));
    // 1초에 300 토큰 — 끊길 때까지 기다린 만큼이고, 부른 쪽이 잰 시간보다 많지 않다.
    let tokens = |t: Duration| u64::try_from(t.as_millis()).unwrap() * 300 / 1000;
    assert!(
        (tokens(WAIT)..=tokens(took)).contains(&got.output_tokens),
        "{got:?} {took:?}"
    );
    relay.shutdown();
}
