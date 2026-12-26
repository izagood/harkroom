//! 직접 길로 나르는 요청 — 이 기계 안의 진짜 iroh 연결로. 다리를 끊으면 직접 길만 죽고 릴레이는 남는다.
use super::*;
use crate::direct_cli::tests::bridge;
use iroh::endpoint::{PortmapperConfig, presets};
use iroh::{EndpointAddr, SecretKey};
use serde_json::json;
use std::sync::Mutex;

/// 불린 (메서드, 경로) 를 적고 `https` 라고 답한다.
#[derive(Default)]
struct Https(Mutex<Vec<(String, String)>>);

impl Https {
    fn calls(&self) -> Vec<(String, String)> {
        self.0.lock().unwrap().clone()
    }
}

impl Transport for Https {
    fn send(
        &self,
        method: &str,
        url: &str,
        _: &[(String, String)],
        _: Option<Vec<u8>>,
    ) -> Result<HttpReply, String> {
        self.0.lock().unwrap().push((method.into(), url.into()));
        Ok(HttpReply {
            status: 200,
            content_type: String::new(),
            body: "https".into(),
        })
    }
}

pub(crate) type Served = Arc<Mutex<Vec<String>>>;

/// 요청 하나를 읽고 답한다. `/hang` 은 답하지 않고, `/flood` 는 큰 답을 보낸다.
async fn answer(mut tx: SendStream, mut rx: RecvStream, served: Served) {
    let mut raw = vec![];
    let (head, want) = loop {
        let mut b = [0u8; 16 * 1024];
        let Ok(Some(n)) = rx.read(&mut b).await else {
            return;
        };
        raw.extend_from_slice(&b[..n]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8(raw[..at].to_vec()).unwrap();
            let want = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .map_or(0, |v| v.parse::<usize>().unwrap());
            break (head, at + 4 + want);
        }
    };
    served.lock().unwrap().push(head.clone());
    while raw.len() < want {
        let mut b = [0u8; 16 * 1024];
        match rx.read(&mut b).await {
            Ok(Some(n)) => raw.extend_from_slice(&b[..n]),
            _ => return,
        }
    }
    let path = head.split(' ').nth(1).unwrap().to_owned();
    let out = match path.as_str() {
        "/hang" => return std::future::pending().await,
        "/flood" => {
            let n = 64 * 1024 * 1024;
            let _ = tx
                .write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {n}\r\n\r\n").as_bytes())
                .await;
            vec![b'x'; n]
        }
        "/chunked" => b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n4\r\ndata\r\n3\r\n: 1\r\n0\r\n\r\n".to_vec(),
        _ => b"HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}".to_vec(),
    };
    let _ = tx.write_all(&out).await;
    let _ = tx.finish();
    let _ = tx.stopped().await;
}

pub(crate) struct Rig {
    relay: iroh_relay::server::Server,
    pub(crate) wire: tokio::task::JoinHandle<()>,
    pub(crate) conn: Connection,
    pub(crate) served: Served,
    _ends: (Endpoint, Endpoint),
}

impl Rig {
    /// 릴레이가 받은 바이트 — 기기와 서버가 릴레이로 내보낸 모든 것.
    fn relayed(&self) -> u64 {
        self.relay.metrics().server.bytes_recv.get()
    }
}

pub(crate) async fn rig(seed: u8) -> Rig {
    let mut cfg = iroh_relay::server::ServerConfig::default();
    cfg.relay = Some(iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = iroh_relay::server::Server::spawn(cfg).await.unwrap();
    let url: RelayUrl = format!("http://{}", relay.http_addr().unwrap())
        .parse()
        .unwrap();
    // 서버는 IPv4, 기기는 IPv6 에만 붙인다 — 다리를 거치지 않는 직접 길이 서지 않게(`direct_cli` 의 같은 시험 참고).
    let alpn = vec![b"harkroom/http/1".to_vec()];
    let server = Endpoint::builder(presets::Minimal)
        .portmapper_config(PortmapperConfig::Disabled)
        .relay_mode(RelayMode::custom([url.clone()]))
        .secret_key(SecretKey::from_bytes(&[seed; 32]))
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .alpns(alpn.clone())
        .bind()
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), server.online())
        .await
        .unwrap();
    let (at, wire) = bridge(server.bound_sockets()[0]).await;
    server.add_external_addr(at).await;
    let served = Served::default();
    let (sv, log) = (server.clone(), served.clone());
    tokio::spawn(async move {
        let c = sv.accept().await.unwrap().await.unwrap();
        while let Ok((tx, rx)) = c.accept_bi().await {
            tokio::spawn(answer(tx, rx, log.clone()));
        }
    });
    let device = builder(
        SecretKey::from_bytes(&[seed + 1; 32]),
        RelayMode::custom([url.clone()]),
    )
    .clear_ip_transports()
    .bind_addr("[::1]:0")
    .unwrap()
    .bind()
    .await
    .unwrap();
    let to = EndpointAddr::new(server.id())
        .with_relay_url(url)
        .with_ip_addr(at);
    let conn = device.connect(to, &alpn[0]).await.unwrap();
    for _ in 0..100 {
        if is_direct(&conn) {
            break;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    assert!(is_direct(&conn), "직접 경로가 서지 않았다");
    Rig {
        relay,
        wire,
        conn,
        served,
        _ends: (server, device),
    }
}

const BASE: &str = "https://a.example.com";

fn over(c: &Connection) -> (Arc<DirectTransport>, Arc<Https>, watch::Receiver<State>) {
    let (tx, state) = watch::channel(State::Up(c.clone()));
    let rt = Arc::new(OnceLock::new());
    let _ = rt.set(Handle::current());
    let link = DirectLink {
        state: state.clone(),
        rt,
    };
    let c = c.clone();
    tokio::spawn(async move { hold(&c, &tx).await });
    let https = Arc::new(Https::default());
    let t = DirectTransport::new(link, https.clone(), &format!("{BASE}/"));
    (Arc::new(t), https, state)
}

type Sent = tokio::task::JoinHandle<Result<HttpReply, String>>;

fn send(t: &Arc<DirectTransport>, method: &'static str, path: &str, body: Option<Vec<u8>>) -> Sent {
    let (t, url) = (t.clone(), format!("{BASE}{path}"));
    let headers = vec![("authorization".to_owned(), "Bearer hkop_x".to_owned())];
    tokio::task::spawn_blocking(move || t.send(method, &url, &headers, body))
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_ride_the_direct_path() {
    let r = rig(81).await;
    let (t, https, _) = over(&r.conn);
    let ok = send(&t, "POST", "/mcp?x=1", Some(b"{}".to_vec()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (ok.status, ok.content_type.as_str(), ok.body.as_str()),
        (201, "application/json", "{}")
    );
    let ok = send(&t, "GET", "/chunked", None).await.unwrap().unwrap();
    assert_eq!(ok.body, "data: 1");
    let big = send(&t, "POST", "/big", Some(vec![b'y'; 3 << 20]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(big.status, 201);
    assert!(https.calls().is_empty(), "{:?}", https.calls());
    let served = r.served.lock().unwrap().clone();
    assert!(served[0].starts_with("POST /mcp?x=1 HTTP/1.1\r\nhost: a.example.com\r\n"));
    assert!(served[0].contains("authorization: Bearer hkop_x"));
    // 다른 주소로 가는 요청은 싣지 않는다.
    let other = tokio::task::spawn_blocking(move || {
        t.send("GET", "https://a.example.com.evil.example/x", &[], None)
    });
    assert_eq!(other.await.unwrap().unwrap().body, "https");
}

/// 끊긴 요청은 읽기만 https 로 다시 간다. 쓰기는 오류로 돌아오고 어느 길로도 다시 나가지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_retries_reads_only_and_new_requests_go_to_https() {
    let r = rig(83).await;
    let (t, https, mut state) = over(&r.conn);
    let read = send(&t, "GET", "/hang", None);
    let write = send(&t, "POST", "/hang", Some(b"{}".to_vec()));
    while r.served.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    r.wire.abort();
    let cut = Instant::now();
    state
        .wait_for(|s| !matches!(s, State::Up(_)))
        .await
        .unwrap();
    let doubt = cut.elapsed();
    assert_eq!(read.await.unwrap().unwrap().body, "https");
    assert_eq!(https.calls(), [("GET".into(), format!("{BASE}/hang"))]);
    // 조용해진 뒤의 새 쓰기는 기다리지 않고 https 로 간다.
    let fresh = send(&t, "POST", "/new", None).await.unwrap().unwrap();
    assert_eq!(fresh.body, "https");

    let e = write.await.unwrap().unwrap_err();
    let gone = cut.elapsed();
    eprintln!("doubt after {doubt:?}, closed after {gone:?}");
    assert!(e.contains("다시 보내지 않는다"), "{e}");
    assert!(r.conn.close_reason().is_some(), "연결을 닫지 않았다");
    assert!(doubt <= DOUBT_AFTER + Duration::from_secs(1), "{doubt:?}");
    assert!(gone <= CUT_AFTER + Duration::from_secs(1), "{gone:?}");
    let posts = https.calls().into_iter().filter(|(m, _)| m == "POST");
    assert_eq!(posts.count(), 1, "끊긴 쓰기를 다시 보냈다");
    assert_eq!(
        r.served.lock().unwrap().len(),
        2,
        "끊긴 뒤 서버에 새로 닿았다"
    );
}

/// 직접 길이 죽은 뒤 `secs` 초 동안 릴레이로 나간 바이트. `busy` 면 큰 요청과 큰 답이 오가는 중이다. `watched` 가 거짓이면 지켜보지
/// 않는다(iroh 기본 동작).
async fn leak(seed: u8, watched: bool, busy: bool, secs: u64) -> (u64, u64) {
    let r = rig(seed).await;
    let watch = watched.then(|| over(&r.conn).0);
    let _busy = if !busy {
        vec![]
    } else if let Some(t) = &watch {
        vec![
            send(t, "POST", "/up", Some(vec![b'y'; 64 << 20])),
            send(t, "GET", "/flood", None),
        ]
    } else {
        let mut v = vec![];
        for (m, p, n) in [("POST", "/up", 64usize << 20), ("GET", "/flood", 0)] {
            let c = r.conn.clone();
            v.push(tokio::spawn(async move {
                let (mut tx, mut rx) = c.open_bi().await.unwrap();
                let head = request_head(m, p, "a.example.com", &[], n).unwrap();
                tx.write_all(&head).await.map_err(|e| e.to_string())?;
                tx.write_all(&vec![b'y'; n])
                    .await
                    .map_err(|e| e.to_string())?;
                rx.read_to_end(128 << 20).await.map_err(|e| e.to_string())?;
                Err("done".to_owned())
            }));
        }
        v
    };
    while busy && r.served.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    r.wire.abort();
    let at = r.relayed();
    tokio::time::sleep(Duration::from_secs(8)).await;
    // 앞 8초는 어느 쪽이든 아직 닫지도 갈아타지도 않은 때다.
    let quiet = r.relayed() - at;
    tokio::time::sleep(Duration::from_secs(secs - 8)).await;
    (quiet, r.relayed() - at - quiet)
}

/// 지켜보면 직접 길이 버려지기 전에 닫혀 내용이 릴레이로 나가지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_dead_direct_path_does_not_spill_the_payload_to_the_relay() {
    let (before, after) = leak(85, true, true, 40).await;
    eprintln!("relay bytes with the watch: first 8s {before}, next 32s {after}");
    assert!(before + after < 32 * 1024, "{before} {after}");
}

/// 비교용 — 지켜보지 않으면 얼마나 나가나(내용이 있을 때와 없을 때). `cargo test -- --ignored --nocapture` 로 잰다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "재기 전용"]
async fn measure_the_spill_without_the_watch() {
    let (busy, idle) = tokio::join!(leak(87, false, true, 40), leak(89, false, false, 40));
    eprintln!("relay bytes without the watch (first 8s, next 32s): busy {busy:?}, idle {idle:?}");
}

#[test]
fn silence_is_counted_from_the_last_packet_on_any_direct_path() {
    let m = |v: &[(&str, u64)]| -> HashMap<String, u64> {
        v.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
    };
    let mut h = Heard::new();
    let old = Instant::now().checked_sub(Duration::from_secs(7)).unwrap();
    h.seen = m(&[("0", 5)]);
    h.at = old;
    assert!(h.note(m(&[("0", 5)])) >= Duration::from_secs(7));
    // 길이 닫혀 사라진 것은 들은 것이 아니다.
    assert!(h.note(m(&[])) >= Duration::from_secs(7));
    assert!(h.note(m(&[("1", 1)])) < Duration::from_secs(1));
}

#[test]
fn an_old_server_or_an_unregistered_device_keeps_https() {
    assert!(takes_requests(&json!({ "direct": { "requests": true } })).is_ok());
    for old in [
        json!({ "direct": { "relayUrl": "https://relay.example.com" } }),
        json!({ "direct": { "requests": "true" } }),
        json!({ "direct": null }),
    ] {
        assert!(takes_requests(&old).is_err(), "{old}");
    }
    let dir = std::env::temp_dir().join(format!("hk-direct-link-{}", std::process::id()));
    let https = Arc::new(Https::default());
    let link = DirectLink::start(Settings {
        base_url: BASE.into(),
        root: dir,
        token: SharedToken::new("hkop_x"),
        https: https.clone(),
        announce: None,
    });
    let rt = link.rt.clone();
    let t = DirectTransport::new(link, https.clone(), BASE);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.send("POST", BASE, &[], None).unwrap().body, "https");
    // 키가 없으면 서버에 묻지도, 런타임을 띄우지도 않는다. 등록은 더더욱 하지 않는다.
    assert_eq!(https.calls(), [("POST".into(), BASE.into())]);
    assert!(rt.get().is_none());
}

/// 폐기된 기기: 서버가 다른(또는 빈) 키를 말하면 멈추고, 등록 길은 부르지 않는다.
#[test]
fn a_revoked_key_is_never_registered_again() {
    struct Revoked(Mutex<Vec<String>>);
    impl Transport for Revoked {
        fn send(
            &self,
            method: &str,
            url: &str,
            _: &[(String, String)],
            _: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            self.0.lock().unwrap().push(format!("{method} {url}"));
            Ok(HttpReply {
                status: 200,
                content_type: String::new(),
                body: json!({ "publicKey": null, "direct": null }).to_string(),
            })
        }
    }
    let file = std::env::temp_dir().join(format!("hk-direct-revoked-{}", std::process::id()));
    std::fs::write(&file, "ab".repeat(32)).unwrap();
    let https = Arc::new(Revoked(Mutex::default()));
    let s = Settings {
        base_url: BASE.into(),
        root: std::env::temp_dir(),
        token: SharedToken::new("hkop_x"),
        https: https.clone(),
        announce: None,
    };
    for _ in 0..3 {
        assert_eq!(ask(&s, &file).unwrap_err().1, REFUSED_RECHECK);
    }
    let _ = std::fs::remove_file(&file);
    let calls = https.0.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![format!("GET {BASE}/operators/self/device-key"); 3]
    );
}

#[test]
fn a_request_head_cannot_be_split() {
    let h = |k: &str, v: &str| vec![(k.to_owned(), v.to_owned())];
    let ok = request_head("POST", "/a?b=c", "h", &h("x-a", "v"), 3).unwrap();
    assert_eq!(
        String::from_utf8(ok).unwrap(),
        "POST /a?b=c HTTP/1.1\r\nhost: h\r\nconnection: close\r\nx-a: v\r\ncontent-length: 3\r\n\r\n"
    );
    for (path, headers) in [
        ("/a b", vec![]),
        ("/a\r\nx: y", vec![]),
        ("/a", h("x-a", "v\r\nx: y")),
        ("/a", h("x a", "v")),
        ("/a", h("x:a", "v")),
    ] {
        assert!(request_head("GET", path, "h", &headers, 0).is_none());
    }
}

#[test]
fn a_cut_reply_is_not_a_reply() {
    let p = |s: &str| parse_reply(s.as_bytes(), false).map(|r| (r.status, r.body));
    let ok = |c, b: &str| Ok((c, b.to_owned()));
    assert_eq!(
        p("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi"),
        ok(200, "hi")
    );
    assert_eq!(p("HTTP/1.1 204 No Content\r\n\r\n"), ok(204, ""));
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n";
    assert_eq!(p(&format!("{chunked}0\r\n\r\n")), ok(200, "hi"));
    for cut in [
        "",
        "HTTP/1.1 200",
        "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhi",
        "HTTP/1.1 200 OK\r\n\r\nhi",
        chunked,
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi",
    ] {
        assert!(p(cut).is_err(), "{cut:?}");
    }
}

/// 첫 등록 — 앱이 띄운 오퍼레이터만, 서버가 `autoRegister` 로 허락할 때만 키를 만들고 `auto` 를 실어 등록한다.
#[test]
fn first_registration_needs_the_app_and_the_servers_word() {
    struct Server {
        allows: Option<bool>,
        key: Mutex<Option<String>>,
        puts: Mutex<Vec<Value>>,
    }
    impl Transport for Server {
        fn send(
            &self,
            method: &str,
            url: &str,
            _: &[(String, String)],
            body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            let path = url.strip_prefix(BASE).unwrap();
            let out = match (method, path) {
                ("GET", "/operators/self") => json!({ "id": "op-1" }),
                ("POST", _) => json!({ "nonce": "n" }),
                ("PUT", _) => {
                    let v: Value = serde_json::from_slice(&body.unwrap()).unwrap();
                    *self.key.lock().unwrap() = v["publicKey"].as_str().map(str::to_owned);
                    self.puts.lock().unwrap().push(v);
                    json!({})
                }
                _ => {
                    let key = self.key.lock().unwrap().clone();
                    let mut v = json!({ "publicKey": key, "direct": null });
                    if let Some(a) = self.allows {
                        v["autoRegister"] = json!(a && key.is_none());
                    }
                    v
                }
            };
            Ok(HttpReply {
                status: 200,
                content_type: String::new(),
                body: out.to_string(),
            })
        }
    }
    let dir = std::env::temp_dir().join(format!("hk-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, allows) in [None, Some(false), Some(true)].into_iter().enumerate() {
        let server = Arc::new(Server {
            allows,
            key: Mutex::default(),
            puts: Mutex::default(),
        });
        let mut s = Settings {
            base_url: BASE.into(),
            root: dir.clone(),
            token: SharedToken::new("hkop_x"),
            https: server.clone(),
            announce: Some(Arc::new(|_, _| {})),
        };
        let file = dir.join(format!("key{n}"));
        assert_eq!(first_key(&s, &file), Ok(allows == Some(true)));
        assert_eq!(file.exists(), allows == Some(true));
        if allows == Some(true) {
            // 앱이 띄우지 않았으면 허락이 있어도 하지 않는다.
            let tell = s.announce.take();
            assert!(ask(&s, &file).is_err());
            assert!(server.puts.lock().unwrap().is_empty());
            s.announce = tell;
            // 등록은 한 번. 직접 정보가 없으니 붙지는 않는다.
            assert!(ask(&s, &file).is_err());
            assert!(ask(&s, &file).is_err());
            let puts = server.puts.lock().unwrap();
            assert_eq!(puts.len(), 1);
            assert_eq!(puts[0]["auto"], true);
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
