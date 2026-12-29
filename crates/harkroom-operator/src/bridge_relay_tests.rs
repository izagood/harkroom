//! 모델 중계(R1a)를 켠 브릿지의 사슬 시험 — 가짜 서버·가짜 키로만 돈다.
use super::*;
use crate::model_relay::ModelRelay;
use base64::Engine;
use serde_json::json;
use std::io::{Read, Write};
use std::path::PathBuf;

const REAL: &str = "sk-fake-lane-value";
const OTHER: &str = "fake-other-value";

type Hook = Box<dyn Fn() + Send + Sync>;

/// 비밀 이름마다 다른 값을 주는 가짜 서버. `combo` 면 그 스레드는 키 조합이다. `on_value` 는 값을 내주기 직전에 불린다.
#[derive(Default)]
struct Server {
    urls: Mutex<Vec<String>>,
    combo: bool,
    /// 자격 답에 싣는 「중계로만」의 시킨 사람.
    ask: Option<Value>,
    /// 자격 답에 모델 목록 청함을 싣고, 키 주소를 이것으로 준다.
    models_at: Option<String>,
    /// 모델 목록 알림의 몸.
    models: Mutex<Vec<Value>>,
    on_value: OnceLock<Hook>,
}

impl Transport for Server {
    fn send(
        &self,
        _method: &str,
        url: &str,
        _headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<crate::forward::HttpReply, String> {
        lock(&self.urls).push(url.into());
        if url.ends_with(crate::key_models::REPORT_PATH) {
            let v = serde_json::from_slice(body.as_deref().unwrap_or_default()).unwrap();
            lock(&self.models).push(v);
        }
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let hook = || {
            if let Some(f) = self.on_value.get() {
                f();
            }
        };
        let credential = url.ends_with(crate::turn_secrets::COMBO_CREDENTIAL_PATH);
        let mut body = if url.ends_with(crate::turn_secrets::REVEAL_PATH) {
            hook();
            let v: Value = serde_json::from_slice(&body.unwrap_or_default()).unwrap();
            match v["name"].as_str().unwrap() {
                "lane-key" => {
                    json!({"secret":{"id":"sec-lane","name":"lane-key"},"valueBase64":b64(REAL)})
                }
                // 이름은 다르지만 서버가 같은 비밀로 푸는 것.
                "alias" => {
                    json!({"secret":{"id":"sec-lane","name":"alias"},"valueBase64":b64(REAL)})
                }
                "combo-key" => {
                    json!({"secret":{"id":"sec-combo","name":"combo-key"},"valueBase64":b64(REAL)})
                }
                n => json!({"secret":{"id":"sec-other","name":n},"valueBase64":b64(OTHER)}),
            }
        } else if url.ends_with(crate::turn_secrets::COMBO_CREDENTIAL_PATH) && self.combo {
            hook();
            json!({"kind":"key","baseUrl":"https://combo.example.com/v1",
                "secret":{"id":"sec-combo","name":"combo-key"},"valueBase64":b64(REAL)})
        } else {
            json!({"kind":"none"})
        };
        if let (true, Some(at)) = (credential, &self.models_at) {
            body["modelsAsk"] = json!("ask-1");
            body["baseUrl"] = json!(at);
        }
        if let (true, Some(who)) = (credential, &self.ask) {
            body["relay"] = json!({ "who": who, "left": 0 });
        }
        Ok(crate::forward::HttpReply {
            status: 200,
            content_type: "application/json".into(),
            body: body.to_string(),
        })
    }
}

struct Lane;
impl LanePorts for Lane {
    fn mismatch(&self, _: &str, _: &str) -> bool {
        false
    }
    fn note_mode(&self, _: &str, _: bool) {}
    fn lane_of(&self, _: &str) -> Option<crate::local_agents::ProviderLane> {
        Some(crate::local_agents::ProviderLane {
            base_url: "https://g.example.com/anthropic".into(),
            secret_name: "lane-key".into(),
        })
    }
}

struct NoServer;
impl ServerSend for NoServer {
    fn send(&self, _: &OperatorToServerFrame) -> bool {
        true
    }
}

fn handler(tag: &str, server: &Arc<Server>, relay: RelayMode) -> (Arc<LinkHandler>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("hk-relay-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let b = build_bridge(
        Arc::new(NoServer),
        server.clone(),
        "https://h.example".into(),
        "op".into(),
        Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
        Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
        None,
        None,
    );
    let lane: Arc<OnceLock<Arc<dyn LanePorts>>> = Arc::new(OnceLock::new());
    let _ = lane.set(Arc::new(Lane));
    let h = Arc::new(LinkHandler {
        mux: Arc::clone(&b.mux),
        hub: Arc::clone(&b.hub),
        transport: server.clone(),
        base_url: "https://h.example".into(),
        token: "op".into(),
        turn_keys: Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {}))),
        slots: Arc::new(Mutex::new(TurnSlots::new(Some(1), || 0, |_| {}))),
        leases: Arc::new(Mutex::new(TurnLeases::new(|| 0))),
        secrets: Some(crate::turn_secrets::SecretsRoot { root: dir.clone() }),
        peek: Arc::new(TurnPeek::new(|| 0)),
        merge: None,
        poll_stopped: Arc::new(OnceLock::new()),
        cleanup_owners: Arc::new(OnceLock::new()),
        mcp_rejected: Arc::new(OnceLock::new()),
        turn_mcp: Arc::new(OnceLock::new()),
        lane,
        work_claims: Arc::new(OnceLock::new()),
        lane_gate_log: GateLog::default(),
        relay,
    });
    h.on_notice(
        "r1",
        "a1",
        json!({"type":"secret.lease","cause":"c1","leaseId":"L1","token":"tk","expiresAt":"2099-01-01T00:00:00.000Z"}),
    );
    (h, dir)
}

fn mount(h: &LinkHandler) -> (u16, Value) {
    let req = RunnerLinkRequest::HttpForward {
        id: "q".into(),
        method: "POST".into(),
        path: crate::provider_lane_mount::PROVIDER_LANE_MOUNT_PATH.into(),
        body: Some(r#"{"cause":"c1"}"#.into()),
        body_base64: None,
        content_type: None,
    };
    match h.on_request("r1", "a1", req, RunnerLinkKind::Relay) {
        Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => {
            (status, serde_json::from_str(&body).unwrap())
        }
        other => panic!("{other:?}"),
    }
}

/// `secret.mount` 의 결과 글.
fn secret_mount(h: &LinkHandler, name: &str) -> Value {
    let req = RunnerLinkRequest::McpRequest {
        id: "m".into(),
        payload: json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"secret.mount","arguments":{"name":name}}}),
        cause: Some("c1".into()),
        cwd: None,
        turn_id: None,
        command_files: None,
    };
    match h.on_request("r1", "a1", req, RunnerLinkKind::Bridge) {
        Some(RunnerLinkResponse::McpResponse { messages, .. }) => serde_json::from_str(
            messages[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
        other => panic!("{other:?}"),
    }
}

/// 그 열쇠로 허용 밖 주소를 부른다 — 살아 있으면 404, 죽었으면 401.
fn probe(port: u16, key: &str) -> String {
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.write_all(
        format!("POST /x HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-api-key: {key}\r\ncontent-length: 0\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut buf = [0u8; 12];
    c.read_exact(&mut buf).unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn a_relayed_turn_gets_a_temporary_key_and_the_lane_secret_stays_closed() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ..Default::default()
        });
        let relay = ModelRelay::start().unwrap();
        let (h, dir) = handler(
            if combo { "combo" } else { "lane" },
            &server,
            RelayMode::On(relay.clone()),
        );
        let (s, v) = mount(&h);
        assert_eq!(s, 200);
        let base = v["lane"]["baseUrl"].as_str().unwrap();
        assert!(base.starts_with(&format!("http://127.0.0.1:{}/", relay.port())));
        let path = PathBuf::from(v["lane"]["path"].as_str().unwrap());
        let key = std::fs::read_to_string(&path).unwrap();
        assert!(key.starts_with(crate::model_relay::KEY_PREFIX));

        let closed: &[&str] = if combo {
            &["combo-key", "lane-key"]
        } else {
            &["lane-key", "alias"]
        };
        let asked = || {
            let urls = lock(&server.urls);
            urls.iter()
                .filter(|u| u.ends_with(crate::turn_secrets::REVEAL_PATH))
                .count()
        };
        for name in closed {
            let before = asked();
            let r = secret_mount(&h, name);
            assert_eq!(r["error"]["code"], "lane_secret", "{name}: {r}");
            // 아는 이름이면 서버에 묻지 않는다. 다른 이름은 답을 보고 안다.
            assert_eq!(asked() - before, usize::from(*name == "alias"), "{name}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), key, "{name}");
        }
        // 다른 비밀은 전처럼 꺼낸다.
        let r = secret_mount(&h, "db");
        assert_eq!(
            std::fs::read_to_string(r["path"].as_str().unwrap()).unwrap(),
            OTHER
        );

        // 임대가 끝나면 열쇠도 죽는다.
        assert_eq!(probe(relay.port(), &key), "HTTP/1.1 404");
        h.on_notice("r1", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
        assert_eq!(probe(relay.port(), &key), "HTTP/1.1 401");
        relay.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 서버가 청하면 오퍼레이터가 턴과 따로 부르고 결과만 알린다 — 러너의 답에는 청함도 결과도 없다. 중계로 도는 턴도 같다.
#[test]
fn a_model_list_ask_is_answered_to_the_server_only() {
    // 닫힌 포트 — 바깥으로 나가지 않고 「안 닿음」이 된다.
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let at = format!("https://{}", l.local_addr().unwrap());
    drop(l);
    for relayed in [false, true] {
        let server = Arc::new(Server {
            combo: true,
            models_at: Some(at.clone()),
            ..Default::default()
        });
        let relay = relayed.then(|| ModelRelay::start().unwrap());
        let mode = relay.clone().map_or(RelayMode::Off, RelayMode::On);
        let tag = if relayed { "list-relay" } else { "list" };
        let (h, dir) = handler(tag, &server, mode);
        let (s, v) = mount(&h);
        assert_eq!(s, 200);
        let told = v.to_string();
        assert!(
            !told.contains("ask-1") && !told.contains("models"),
            "{told}"
        );
        for _ in 0..200 {
            if !lock(&server.models).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            *lock(&server.models),
            [json!({"leaseId": "L1", "token": "tk", "askId": "ask-1", "failed": "unreachable"})]
        );
        if let Some(r) = relay {
            r.shutdown();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn with_the_relay_off_the_same_names_mount_as_before() {
    let server = Arc::new(Server::default());
    let (h, dir) = handler("off", &server, RelayMode::Off);
    let (s, v) = mount(&h);
    assert_eq!(s, 200);
    assert_eq!(v["lane"]["baseUrl"], "https://g.example.com/anthropic");
    let r = secret_mount(&h, "lane-key");
    assert_eq!(
        std::fs::read_to_string(r["path"].as_str().unwrap()).unwrap(),
        REAL
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_relay_that_failed_to_start_closes_key_lanes() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ..Default::default()
        });
        let (h, dir) = handler(
            if combo { "failed-combo" } else { "failed" },
            &server,
            RelayMode::Failed,
        );
        let (s, v) = mount(&h);
        assert_eq!((s, &v["error"]["code"]), (502, &json!("relay_unavailable")));
        assert!(!dir.join("L1").exists(), "아무것도 쓰지 않는다");
        // 로컬 설정 줄은 값을 청하지도 않는다.
        let asked = lock(&server.urls)
            .iter()
            .any(|u| u.ends_with(crate::turn_secrets::REVEAL_PATH));
        assert!(!asked);
        assert_eq!(secret_mount(&h, "lane-key")["error"]["code"], "lane_secret");
    }
}

#[test]
fn a_lease_that_ends_while_the_server_answers_leaves_no_key() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ..Default::default()
        });
        let relay = ModelRelay::start().unwrap();
        let (h, dir) = handler(
            if combo { "race-combo" } else { "race" },
            &server,
            RelayMode::On(relay.clone()),
        );
        let weak = Arc::downgrade(&h);
        let _ = server.on_value.set(Box::new(move || {
            if let Some(h) = weak.upgrade() {
                h.on_notice("r1", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
            }
        }));
        let (s, v) = mount(&h);
        assert_eq!((s, &v["error"]["code"]), (502, &json!("lease_invalid")));
        assert_eq!(relay.revoke_all(), 0, "끝난 임대의 열쇠가 남았다");
        assert!(!dir.join("L1").exists());
        relay.shutdown();
    }
}

/// 서버가 청할 때만 도는 상태 — 띄운 횟수를 센다.
fn on_ask(fail: bool) -> (RelayMode, Arc<std::sync::atomic::AtomicUsize>) {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = Arc::clone(&n);
    let start = move || {
        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if fail {
            return Err(std::io::Error::from(std::io::ErrorKind::AddrInUse));
        }
        ModelRelay::start()
    };
    (
        RelayMode::Asked(crate::model_relay::OnAsk::new(Box::new(start))),
        n,
    )
}

fn started(n: &std::sync::atomic::AtomicUsize) -> usize {
    n.load(std::sync::atomic::Ordering::SeqCst)
}

#[test]
fn a_turn_the_server_did_not_ask_for_is_the_same_as_off() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ..Default::default()
        });
        let (mode, n) = on_ask(false);
        let (h, dir) = handler(if combo { "plain-c" } else { "plain" }, &server, mode);
        let (s, v) = mount(&h);
        assert_eq!(s, 200);
        let base = v["lane"]["baseUrl"].as_str().unwrap();
        assert!(!base.contains("127.0.0.1"), "{base}");
        let path = PathBuf::from(v["lane"]["path"].as_str().unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), REAL);
        let r = secret_mount(&h, "lane-key");
        assert!(r["path"].is_string(), "{r}");
        assert_eq!(started(&n), 0, "포트를 열지 않는다");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_turn_the_server_asked_for_only_gets_a_temporary_key() {
    for combo in [false, true] {
        for who in [json!("person-b"), Value::Null] {
            let server = Arc::new(Server {
                combo,
                ask: Some(who.clone()),
                ..Default::default()
            });
            let (mode, n) = on_ask(false);
            let tag = format!("ask-{combo}-{}", who.is_null());
            let (h, dir) = handler(&tag, &server, mode);
            let (s, v) = mount(&h);
            assert_eq!((s, started(&n)), (200, 1));
            let base = v["lane"]["baseUrl"].as_str().unwrap();
            assert!(base.starts_with("http://127.0.0.1:"), "{base}");
            let path = PathBuf::from(v["lane"]["path"].as_str().unwrap());
            let key = std::fs::read_to_string(&path).unwrap();
            assert!(key.starts_with(crate::model_relay::KEY_PREFIX));
            let name = if combo { "combo-key" } else { "lane-key" };
            assert_eq!(secret_mount(&h, name)["error"]["code"], "lane_secret");
            let RelayMode::On(relay) = h.relay.for_lease(Some("L1")) else {
                panic!("청한 임대는 켜져 있다");
            };
            assert!(h.relay.for_lease(Some("L2")).is_off());
            assert_eq!(probe(relay.port(), &key), "HTTP/1.1 404");
            // 서버가 고른 키의 사용량만 그 에이전트 이름으로 이 서버에 알린다.
            relay.count_for_test("L1");
            let rows = relay.usage_pending(&h.base_url);
            assert_eq!(rows.contains_key("a1"), combo);
            h.report_usage(true);
            let told = lock(&server.urls)
                .iter()
                .any(|u| u.ends_with(crate::relay_report::PATH));
            assert_eq!(told, combo);
            h.on_notice("r1", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
            assert_eq!(probe(relay.port(), &key), "HTTP/1.1 401");
            assert!(h.relay.for_lease(Some("L1")).is_off());
            relay.shutdown();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[test]
fn an_asked_turn_closes_when_the_relay_cannot_start() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ask: Some(Value::Null),
            ..Default::default()
        });
        let (mode, _) = on_ask(true);
        let tag = if combo { "ask-fail-c" } else { "ask-fail" };
        let (h, dir) = handler(tag, &server, mode);
        let (s, v) = mount(&h);
        assert_eq!((s, &v["error"]["code"]), (502, &json!("relay_unavailable")));
        assert!(!dir.join("L1").exists(), "아무것도 쓰지 않는다");
        assert_eq!(secret_mount(&h, "lane-key")["error"]["code"], "lane_secret");
    }
}

#[test]
fn an_asked_lease_that_ends_meanwhile_leaves_nothing() {
    let server = Arc::new(Server {
        combo: true,
        ask: Some(Value::Null),
        ..Default::default()
    });
    let (mode, _) = on_ask(false);
    let (h, dir) = handler("ask-race", &server, mode);
    let weak = Arc::downgrade(&h);
    let _ = server.on_value.set(Box::new(move || {
        if let Some(h) = weak.upgrade() {
            h.on_notice("r1", "a1", json!({"type":"secret.leaseEnded","cause":"c1"}));
        }
    }));
    let (s, v) = mount(&h);
    assert_eq!((s, &v["error"]["code"]), (502, &json!("lease_invalid")));
    assert!(h.relay.for_lease(Some("L1")).is_off());
    assert!(!dir.join("L1").exists());
}

#[test]
fn an_asked_answer_is_never_handled_as_off() {
    for combo in [false, true] {
        let server = Arc::new(Server {
            combo,
            ask: Some(Value::Null),
            ..Default::default()
        });
        // 중계를 띄우는 사이(적은 뒤, 상태를 읽기 전) 다른 스레드가 그 임대를 장부에서 뺀다.
        let slot: Arc<OnceLock<RelayMode>> = Arc::default();
        let at = Arc::clone(&slot);
        let start = move || {
            let mode = at.get().unwrap().clone();
            let RelayMode::Asked(book) = &mode else {
                panic!("청할 때만 도는 상태다");
            };
            assert!(book.lists("L1"));
            let m = mode.clone();
            std::thread::spawn(move || m.revoke_leases(&["L1".to_string()]));
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while book.lists("L1") {
                assert!(std::time::Instant::now() < until, "장부에서 안 빠졌다");
                std::thread::yield_now();
            }
            ModelRelay::start()
        };
        let mode = RelayMode::Asked(crate::model_relay::OnAsk::new(Box::new(start)));
        let _ = slot.set(mode.clone());
        let tag = if combo { "ask-gone-c" } else { "ask-gone" };
        let (h, dir) = handler(tag, &server, mode);
        let (s, v) = mount(&h);
        assert_eq!((s, &v["error"]["code"]), (502, &json!("relay_unavailable")));
        assert!(!dir.join("L1").exists(), "아무것도 쓰지 않는다");
    }
}
