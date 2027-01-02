//! 바깥 웹훅으로 작은 JSON 하나를 `POST` 하는 전송기. 아직 부르는 곳이 없다.
//!
//! - https 만. 보낼 때마다 이름을 풀어 나온 주소를 **모두** 검사하고([`super::net_guard`]) 검사한 주소로만 접속한다.
//! - 리다이렉트는 따라가지 않는다 — 3xx 도 그대로 상태 코드로 돌려준다(성공인지는 부르는 쪽이 2xx 로 본다).
//! - 이름 풀기부터 응답까지 통틀어 [`TIMEOUT`]. 응답 본문은 [`MAX_RESPONSE_BYTES`] 까지만 읽고 버린다.
//! - 실패를 「요청을 쓰기 전」([`Outcome::NotSent`])과 「쓰기 시작한 뒤」([`Outcome::Uncertain`])로 가른다. 뒤엣것은 상대가
//!   이미 받았을 수 있어 다시 보내면 안 된다.
//! - 주소와 키는 로그·오류·[`Outcome`] 에 싣지 않는다. 결과는 고정 코드뿐이다.
use super::net_guard::{Unreachable, clean_host, lookup, resolve_public, tls};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue, USER_AGENT};
use hyper_util::rt::TokioIo;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 이름 풀기부터 응답까지의 총 시한.
pub const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 4 * 1024;
/// 응답 머리말의 상한. 넘으면 hyper 가 끊는다.
const MAX_HEAD_BYTES: usize = 16 * 1024;
const AGENT: &str = "harkroom-webhook";

/// 한 번 보낸 결과. 글자는 고정 코드다 — 상대가 준 글자는 들어가지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 상대가 상태 코드로 답했다(3xx·4xx·5xx 포함).
    Status(u16),
    /// 주소나 키가 잘못됐거나 막힌 주소다. 보내지 않았고, 다시 해도 같다.
    Rejected(&'static str),
    /// 요청을 한 바이트도 쓰기 전에 실패했다. 다시 보내도 된다.
    NotSent(&'static str),
    /// 요청을 쓰기 시작한 뒤 답을 받지 못했다. 상대가 받았을 수 있으니 다시 보내지 않는다.
    Uncertain(&'static str),
}

/// `body`(JSON)를 `url` 로 보낸다. `key` 는 `Authorization: Bearer` 로 간다.
pub async fn post_json(url: &str, key: &str, body: Bytes) -> Outcome {
    post_with(url, key, body, lookup, Route::Checked, TIMEOUT).await
}

/// 검사한 주소로 가는 길. 시험만 이 기계의 가짜 서버로 돌린다 — 이름·주소 검사는 그대로 거친다.
#[derive(Clone)]
enum Route {
    Checked,
    #[cfg(test)]
    Test {
        to: std::net::SocketAddr,
        tls: Option<std::sync::Arc<rustls::ClientConfig>>,
    },
}

struct Target {
    host: String,
    authority: String,
    path: String,
    port: u16,
}

fn parse_target(raw: &str) -> Option<Target> {
    let u = url::Url::parse(raw).ok()?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let host = clean_host(&u);
    if host.is_empty() {
        return None;
    }
    let authority = match u.port() {
        Some(p) => format!("{}:{p}", u.host_str()?),
        None => u.host_str()?.to_owned(),
    };
    let path = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_owned(),
    };
    Some(Target {
        host,
        authority,
        path,
        port: u.port().unwrap_or(443),
    })
}

fn bearer(key: &str) -> Option<HeaderValue> {
    if key.is_empty() || key.chars().any(|c| !c.is_ascii_graphic()) {
        return None;
    }
    let mut v = HeaderValue::from_str(&format!("Bearer {key}")).ok()?;
    v.set_sensitive(true);
    Some(v)
}

async fn post_with<F, Fut>(
    url: &str,
    key: &str,
    body: Bytes,
    lookup: F,
    route: Route,
    limit: Duration,
) -> Outcome
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = std::io::Result<Vec<IpAddr>>>,
{
    let Some(t) = parse_target(url) else {
        return Outcome::Rejected("bad_url");
    };
    let Some(auth) = bearer(key) else {
        return Outcome::Rejected("bad_key");
    };
    let Ok(req) = hyper::Request::post(&t.path)
        .header(HOST, &t.authority)
        .header(AUTHORIZATION, auth)
        .header(CONTENT_TYPE, "application/json")
        .header(USER_AGENT, AGENT)
        .body(Full::new(body))
    else {
        return Outcome::Rejected("bad_url");
    };
    let sent = AtomicBool::new(false);
    let work = async {
        let addrs = match resolve_public(&t.host, lookup).await {
            Ok(a) => a,
            Err(Unreachable::Blocked) => return Outcome::Rejected("blocked_address"),
            Err(Unreachable::Dns) => return Outcome::NotSent("dns"),
        };
        let Some(tcp) = connect(&addrs, t.port, &route).await else {
            return Outcome::NotSent("connect");
        };
        let config = match &route {
            Route::Checked => tls(),
            #[cfg(test)]
            Route::Test { tls: Some(c), .. } => c.clone(),
            #[cfg(test)]
            Route::Test { tls: None, .. } => tls(),
        };
        let Ok(name) = rustls::pki_types::ServerName::try_from(t.host.clone()) else {
            return Outcome::Rejected("bad_url");
        };
        let Ok(io) = tokio_rustls::TlsConnector::from(config)
            .connect(name, tcp)
            .await
        else {
            return Outcome::NotSent("tls");
        };
        exchange(TokioIo::new(io), req, &sent).await
    };
    match tokio::time::timeout(limit, work).await {
        Ok(o) => o,
        Err(_) if sent.load(Ordering::Relaxed) => Outcome::Uncertain("timeout"),
        Err(_) => Outcome::NotSent("timeout"),
    }
}

/// 검사한 주소를 차례로 두드려 처음 붙는 것을 쓴다. 이름은 다시 풀지 않는다.
async fn connect(addrs: &[IpAddr], port: u16, route: &Route) -> Option<tokio::net::TcpStream> {
    for ip in addrs {
        let to = match route {
            Route::Checked => std::net::SocketAddr::new(*ip, port),
            #[cfg(test)]
            Route::Test { to, .. } => *to,
        };
        if let Ok(s) = tokio::net::TcpStream::connect(to).await {
            return Some(s);
        }
    }
    None
}

async fn exchange<I>(io: I, req: hyper::Request<Full<Bytes>>, sent: &AtomicBool) -> Outcome
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let Ok((mut tx, conn)) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(MAX_HEAD_BYTES)
        .handshake(io)
        .await
    else {
        return Outcome::NotSent("connect");
    };
    // 함수를 벗어나면(시한 포함) 연결도 같이 끊는다.
    let _conn = AbortOnDrop(tokio::spawn(async move {
        let _ = conn.await;
    }));
    sent.store(true, Ordering::Relaxed);
    let Ok(res) = tx.send_request(req).await else {
        return Outcome::Uncertain("closed");
    };
    // 답은 상태 코드로 정해졌다. 본문은 조금만 읽어 버리고, 읽다 끊기거나 느려도 결과를 바꾸지 않는다.
    let status = res.status().as_u16();
    let mut body = res.into_body();
    let drain = async {
        let mut left = MAX_RESPONSE_BYTES;
        while let Some(Ok(f)) = body.frame().await {
            let n = f.data_ref().map_or(0, Bytes::len);
            if n >= left {
                break;
            }
            left -= n;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), drain).await;
    Outcome::Status(status)
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const URL: &str = "https://hook.example.com/in?a=1";
    const KEY: &str = "fake-key";
    const PUBLIC: &str = "8.8.8.8";

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    struct Fake {
        addr: SocketAddr,
        tls: Arc<rustls::ClientConfig>,
        hits: Arc<AtomicUsize>,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
    }

    /// 요청을 다 읽은 뒤 `reply` 를 쓰는 https 서버. `reply` 가 `None` 이면 답 없이 들고 있고, 빈 글자면 바로 끊는다.
    async fn fake(reply: Option<Vec<u8>>) -> Fake {
        let cert = rcgen::generate_simple_self_signed(vec!["hook.example.com".to_owned()]).unwrap();
        let der = cert.cert.der().clone();
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into());
        let provider = || Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(der).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(vec![]));
        let (h, s) = (hits.clone(), seen.clone());
        tokio::spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
            while let Ok((tcp, _)) = l.accept().await {
                h.fetch_add(1, Ordering::SeqCst);
                let Ok(mut io) = acceptor.accept(tcp).await else {
                    continue;
                };
                let mut got = vec![];
                let mut buf = [0u8; 1024];
                while !got.ends_with(b"}") {
                    match io.read(&mut buf).await {
                        Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                s.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&got).into_owned());
                match &reply {
                    Some(r) => {
                        let _ = io.write_all(r).await;
                        let _ = io.shutdown().await;
                    }
                    None => tokio::time::sleep(Duration::from_secs(60)).await,
                }
            }
        });
        Fake {
            addr,
            tls: Arc::new(client),
            hits,
            seen,
        }
    }

    async fn post_to(f: &Fake, addrs: &[&str], limit: Duration) -> Outcome {
        let addrs: Vec<IpAddr> = addrs.iter().map(|s| ip(s)).collect();
        post_with(
            URL,
            KEY,
            Bytes::from_static(b"{\"event_id\":\"evt_1\"}"),
            |_| async { Ok(addrs) },
            Route::Test {
                to: f.addr,
                tls: Some(f.tls.clone()),
            },
            limit,
        )
        .await
    }

    fn reply(head: &str) -> Option<Vec<u8>> {
        Some(format!("HTTP/1.1 {head}\r\n\r\n").into_bytes())
    }

    #[tokio::test]
    async fn sends_one_post() {
        let f = fake(reply("200 OK\r\ncontent-length: 0")).await;
        assert_eq!(post_to(&f, &[PUBLIC], TIMEOUT).await, Outcome::Status(200));
        let seen = f.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        let r = seen[0].to_lowercase();
        assert!(r.starts_with("post /in?a=1 http/1.1\r\n"), "{r}");
        assert!(r.contains("host: hook.example.com\r\n"), "{r}");
        assert!(r.contains("authorization: bearer fake-key\r\n"), "{r}");
        assert!(r.contains("content-type: application/json\r\n"), "{r}");
        assert!(r.ends_with("\r\n\r\n{\"event_id\":\"evt_1\"}"), "{r}");
    }

    #[tokio::test]
    async fn redirect_is_not_followed() {
        let f = fake(reply(
            "302 Found\r\nlocation: https://hook.example.com/other\r\ncontent-length: 0",
        ))
        .await;
        assert_eq!(post_to(&f, &[PUBLIC], TIMEOUT).await, Outcome::Status(302));
        assert_eq!(f.hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn private_or_mixed_addresses_never_connect() {
        let f = fake(reply("200 OK\r\ncontent-length: 0")).await;
        for addrs in [
            &["10.0.0.1"][..],
            &["127.0.0.1"],
            &["169.254.169.254"],
            &["::1"],
            &["fd00::1"],
            &["64:ff9b:1::808:808"],
            &["fec0::1"],
            &["::ffff:0:8.8.8.8"],
            &[PUBLIC, "10.0.0.1"],
            &[PUBLIC, "fe80::1"],
        ] {
            assert_eq!(
                post_to(&f, addrs, TIMEOUT).await,
                Outcome::Rejected("blocked_address"),
                "{addrs:?}"
            );
        }
        assert_eq!(f.hits.load(Ordering::SeqCst), 0);
    }

    /// 재바인딩: 한 번 보낼 때 이름은 한 번만 풀고, 다음 전송은 다시 풀어 다시 검사한다.
    #[tokio::test]
    async fn rebinding_is_checked_every_send() {
        let f = fake(reply("200 OK\r\ncontent-length: 0")).await;
        let asked = AtomicUsize::new(0);
        let send = || {
            post_with(
                URL,
                KEY,
                Bytes::from_static(b"{}"),
                |_| async {
                    let first = asked.fetch_add(1, Ordering::SeqCst) == 0;
                    Ok(vec![ip(if first { PUBLIC } else { "127.0.0.1" })])
                },
                Route::Test {
                    to: f.addr,
                    tls: Some(f.tls.clone()),
                },
                TIMEOUT,
            )
        };
        assert_eq!(send().await, Outcome::Status(200));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(send().await, Outcome::Rejected("blocked_address"));
        assert_eq!(f.hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failures_before_sending_are_not_sent() {
        let body = || Bytes::from_static(b"{}");
        // 이름이 안 풀린다.
        let dns = post_with(
            URL,
            KEY,
            body(),
            |_| async { Err(std::io::Error::other("x")) },
            Route::Checked,
            TIMEOUT,
        )
        .await;
        assert_eq!(dns, Outcome::NotSent("dns"));
        // 이름 풀기가 시한을 넘긴다.
        let slow = post_with(
            URL,
            KEY,
            body(),
            |_| std::future::pending(),
            Route::Checked,
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(slow, Outcome::NotSent("timeout"));
        // 닫힌 포트.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = l.local_addr().unwrap();
        drop(l);
        let refused = post_with(
            URL,
            KEY,
            body(),
            |_| async { Ok(vec![ip(PUBLIC)]) },
            Route::Test { to, tls: None },
            TIMEOUT,
        )
        .await;
        assert_eq!(refused, Outcome::NotSent("connect"));
        // 공인 목록에 없는 인증서.
        let f = fake(reply("200 OK\r\ncontent-length: 0")).await;
        let bad_cert = post_with(
            URL,
            KEY,
            body(),
            |_| async { Ok(vec![ip(PUBLIC)]) },
            Route::Test {
                to: f.addr,
                tls: None,
            },
            TIMEOUT,
        )
        .await;
        assert_eq!(bad_cert, Outcome::NotSent("tls"));
        assert!(f.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failures_after_sending_are_uncertain() {
        let silent = fake(None).await;
        assert_eq!(
            post_to(&silent, &[PUBLIC], Duration::from_millis(500)).await,
            Outcome::Uncertain("timeout")
        );
        assert_eq!(silent.seen.lock().unwrap().len(), 1);
        let cut = fake(Some(vec![])).await;
        assert_eq!(
            post_to(&cut, &[PUBLIC], TIMEOUT).await,
            Outcome::Uncertain("closed")
        );
        // 머리말이 상한을 넘으면 끊는다.
        let huge = fake(reply(&format!("200 OK\r\nx-a: {}", "a".repeat(64 * 1024)))).await;
        assert_eq!(
            post_to(&huge, &[PUBLIC], TIMEOUT).await,
            Outcome::Uncertain("closed")
        );
    }

    #[tokio::test]
    async fn large_or_unfinished_body_does_not_change_the_status() {
        let mut big = reply("200 OK\r\ncontent-length: 8388608").unwrap();
        big.resize(big.len() + 8 * 1024 * 1024, b'a');
        let big = fake(Some(big)).await;
        assert_eq!(
            post_to(&big, &[PUBLIC], TIMEOUT).await,
            Outcome::Status(200)
        );
        let short = fake(reply("503 Busy\r\ncontent-length: 100")).await;
        assert_eq!(
            post_to(&short, &[PUBLIC], TIMEOUT).await,
            Outcome::Status(503)
        );
    }

    #[tokio::test]
    async fn bad_url_or_key_is_rejected() {
        for url in [
            "http://hook.example.com/",
            "ftp://hook.example.com/",
            "https://user:pw@hook.example.com/",
            "https://user@hook.example.com/",
            "not a url",
        ] {
            assert_eq!(
                post_json(url, KEY, Bytes::new()).await,
                Outcome::Rejected("bad_url"),
                "{url}"
            );
        }
        for url in [
            "https://localhost/",
            "https://a.internal/",
            "https://127.0.0.1/",
            "https://0x7f.1/",
            "https://2130706433/",
            "https://[::1]/",
            "https://[fec0::1]/",
        ] {
            assert_eq!(
                post_json(url, KEY, Bytes::new()).await,
                Outcome::Rejected("blocked_address"),
                "{url}"
            );
        }
        for key in ["", "a b", "a\r\nx: y", "키"] {
            assert_eq!(
                post_json(URL, key, Bytes::new()).await,
                Outcome::Rejected("bad_key")
            );
        }
    }
}
