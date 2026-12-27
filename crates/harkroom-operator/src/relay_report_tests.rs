use super::*;
use crate::model_relay::Grant;
use crate::relay_usage::To;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 요청마다 입력 10·출력 2(가중 20)를 쓰는 가짜 모델 서버와 받은 수.
fn upstream() -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let n = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&n);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.ends_with(b"\r\n\r\n{}") {
                match c.read(&mut buf) {
                    Ok(k) if k > 0 => got.extend_from_slice(&buf[..k]),
                    _ => break,
                }
            }
            hits.fetch_add(1, Ordering::SeqCst);
            let body = r#"{"usage":{"input_tokens":10,"output_tokens":2}}"#;
            let _ = c.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    (url, n)
}

fn call(port: u16, key: &str, path: &str) -> String {
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    c.write_all(
        format!("POST {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-api-key: {key}\r\ncontent-length: 2\r\n\r\n{{}}").as_bytes(),
    )
    .unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    out
}

fn to() -> To {
    To {
        server: "h".into(),
        agent_id: "ag".into(),
    }
}

/// 중계가 마지막 요청의 셈을 적을 때까지 기다린다(답을 다 보낸 뒤에 적는다).
fn settle(relay: &ModelRelay, input: u64) {
    for _ in 0..200 {
        if relay.usage_of("L").input_tokens >= input {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("셈이 오지 않았다");
}

#[test]
fn a_turn_stops_when_the_key_runs_out_and_goes_on_when_there_is_more() {
    let (up, hits) = upstream();
    let relay = ModelRelay::start().unwrap();
    let key = relay
        .issue_for("L", Some("S"), &up, b"real".to_vec())
        .unwrap()
        .key;
    let g = Grant::read(r#"{"relay":{"who":null,"left":30},"secret":{"id":"S"}}"#).unwrap();
    assert_eq!(g.left, Some(30));
    relay.granted("L", &g, to());
    let p = relay.port();
    for n in 1..=2 {
        assert!(call(p, &key, "/v1/messages").starts_with("HTTP/1.1 200"));
        settle(&relay, n * 10);
    }
    // 40 을 썼다 — 다음 요청부터 막히고 위쪽으로 안 간다.
    let out = call(p, &key, "/v1/messages");
    assert!(out.starts_with("HTTP/1.1 403"), "{out}");
    assert!(out.contains("relay_key_cap"), "{out}");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    // 토큰만 세는 길은 막지 않는다.
    assert!(call(p, &key, "/v1/messages/count_tokens").starts_with("HTTP/1.1 200"));

    // 못 보냈으면 그대로 막힌 채 다시 보낸다.
    assert!(!send(&relay, "h", true, &|_, _| Err("down".into())));
    assert!(!send(&relay, "h", true, &|_, _| Ok((500, String::new()))));
    let sent = RefCell::new(Vec::<Value>::new());
    let answer = |left: &'static str| {
        let sent = &sent;
        move |agent: &str, body: String| {
            assert_eq!(agent, "ag");
            let v: Value = serde_json::from_str(&body).unwrap();
            sent.borrow_mut().push(v["rows"][0].clone());
            Ok((200, format!(r#"{{"received":[true],"left":[{left}]}}"#)))
        }
    };
    assert!(send(&relay, "h", true, &answer("0")));
    assert!(call(p, &key, "/v1/messages").starts_with("HTTP/1.1 403"));
    assert!(send(&relay, "h", true, &answer("100")));
    assert!(call(p, &key, "/v1/messages").starts_with("HTTP/1.1 200"));
    settle(&relay, 30);

    // 도는 임대의 줄은 차례가 와야, 끝난 임대의 줄은 바로 간다.
    assert!(send(&relay, "h", false, &answer("1")));
    assert_eq!(sent.borrow().len(), 2);
    relay.revoke_lease("L");
    assert!(send(&relay, "h", false, &answer("1")));
    let sent = sent.into_inner();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["counterId"], sent[2]["counterId"]);
    assert_eq!(
        (
            &sent[2]["leaseId"],
            &sent[2]["secretId"],
            &sent[2]["input"],
            &sent[2]["output"]
        ),
        (&json!("L"), &json!("S"), &json!(30), &json!(6))
    );
    relay.shutdown();
}

#[test]
fn an_answer_must_match_the_rows_sent() {
    assert_eq!(
        read(200, r#"{"received":[true,false],"left":[5,null]}"#, 2),
        Some(vec![(true, Some(5)), (false, None)])
    );
    assert_eq!(
        read(200, r#"{"received":[true]}"#, 1),
        Some(vec![(true, None)])
    );
    for (s, t) in [
        (200, r#"{"received":[]}"#),
        (200, "x"),
        (404, r#"{"received":[true]}"#),
    ] {
        assert_eq!(read(s, t, 1), None, "{s} {t}");
    }
}
