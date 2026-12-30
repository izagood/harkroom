//! 시험 도구 — 이 기계 안의 진짜 iroh 연결. 다리를 끊으면 직접 길만 죽고 릴레이는 남는다. 배포물에는 들어가지 않는다(`testkit` 기능).
use crate::*;
use iroh::endpoint::{RecvStream, SendStream};
use std::sync::{Arc, Mutex};

/// 기기(`[::1]`)와 서버(`127.0.0.1`)를 잇는 UDP 다리. 멈추면 직접 길만 죽고 릴레이는 남는다.
pub async fn bridge(
    to: std::net::SocketAddr,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let front = tokio::net::UdpSocket::bind("[::1]:0").await.unwrap();
    let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = front.local_addr().unwrap();
    let h = tokio::spawn(async move {
        let (mut a, mut b) = (vec![0u8; 65536], vec![0u8; 65536]);
        let mut client = None;
        loop {
            tokio::select! {
                Ok((n, from)) = front.recv_from(&mut a) => {
                    client = Some(from);
                    let _ = back.send_to(&a[..n], to).await;
                }
                Ok((n, _)) = back.recv_from(&mut b) => {
                    if let Some(c) = client { let _ = front.send_to(&b[..n], c).await; }
                }
            }
        }
    });
    (at, h)
}

pub type Served = Arc<Mutex<Vec<String>>>;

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

pub struct Rig {
    relay: iroh_relay::server::Server,
    pub wire: tokio::task::JoinHandle<()>,
    pub conn: Connection,
    pub served: Served,
    _ends: (Endpoint, Endpoint),
}

impl Rig {
    /// 릴레이가 받은 바이트 — 기기와 서버가 릴레이로 내보낸 모든 것.
    pub fn relayed(&self) -> u64 {
        self.relay.metrics().server.bytes_recv.get()
    }
}

pub async fn rig(seed: u8) -> Rig {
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
    // 제품의 `dial` 처럼 릴레이 주소만 준다 — 릴레이로 먼저 붙고, 직접 길은 서버가 알려 온 다리 주소로 그 뒤에 선다.
    let to = EndpointAddr::new(server.id()).with_relay_url(url);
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
