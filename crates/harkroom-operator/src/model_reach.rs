//! 키 턴을 띄우기 전에 이 기기에서 모델 서버까지 TCP 로 닿는지 짧게 본다.
//!
//! 닿지 못하는 기기에서 키 턴을 띄우면 하네스가 제 안에서 10분 넘게 다시 붙어 보다 실패한다. 여기서 먼저 보고
//! [`CODE`] 로 막는다. 연결만 열어 보고 닫는다 — 아무것도 보내지 않고, 주소는 로그·답에 싣지 않는다.
//!
//! 프록시 환경 변수가 있으면 보지 않는다(닿는다고 친다) — 하네스는 프록시로 나가므로 직접 연결의 결과가 답이 아니다.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// 러너에 주는 코드 — `provider_lane_failure_codes.in` 에 있다.
pub const CODE: &str = "model_unreachable";
/// 한 번 보는 시간(이름 풀이 포함). 두 번 다 실패해야 닿지 못한다고 본다 — 가장 길어도 6초다.
const TRY_FOR: Duration = Duration::from_secs(3);
const TRIES: u32 = 2;
/// 한 번에 붙어 볼 주소 수.
const MAX_ADDRS: usize = 4;
const PROXY_VARS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// `https://host[:port]/…` → (host, port). 정규화된 주소([`crate::local_agents::normalize_provider_base_url`])만 온다.
fn target(base_url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = base_url.split_once("://")?;
    let default = match scheme {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let authority = rest.split('/').next()?;
    if let Some(v6) = authority.strip_prefix('[') {
        let (host, tail) = v6.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default,
        };
        return Some((host.to_string(), port));
    }
    match authority.split_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None => Some((authority.to_string(), default)),
    }
    .filter(|(h, _)| !h.is_empty())
}

/// 이름을 풀고 나온 주소들에 **함께** 붙어 본다 — 앞 주소 하나가 막혀 있어도 다른 주소로 닿으면 닿는 것이다.
fn connects(host: &str, port: u16, within: Duration) -> bool {
    let (tx, rx) = mpsc::channel::<bool>();
    let host = host.to_string();
    // 이름 풀이에는 시간 상한이 없다 — 곁 스레드에 맡기고 여기서 상한을 건다.
    let spawned = std::thread::Builder::new()
        .name("model-reach".into())
        .spawn(move || {
            let Ok(addrs) = (host.as_str(), port).to_socket_addrs() else {
                return;
            };
            for a in addrs.take(MAX_ADDRS) {
                let tx = tx.clone();
                let _ = std::thread::Builder::new()
                    .name("model-reach-addr".into())
                    .spawn(move || {
                        if TcpStream::connect_timeout(&a, within).is_ok() {
                            let _ = tx.send(true);
                        }
                    });
            }
        });
    // 스레드를 못 띄웠으면 모른다 — 막지 않는다. 보내는 쪽이 모두 사라지면(전부 실패) 상한 전에 바로 돌아온다.
    spawned.is_err() || rx.recv_timeout(within).unwrap_or(false)
}

fn reachable_with(
    base_url: &str,
    proxied: bool,
    connect: &mut dyn FnMut(&str, u16) -> bool,
) -> bool {
    if proxied {
        return true;
    }
    // 주소를 못 읽으면 여기서 판단하지 않는다 — 주소 검사는 마운트가 한다.
    let Some((host, port)) = target(base_url) else {
        return true;
    };
    (0..TRIES).any(|_| connect(&host, port))
}

/// 이 기기에서 `base_url` 의 서버까지 연결이 열리나. `env` 는 그 키 줄의 추가 환경 변수(프록시를 줄 수 있다).
pub fn reachable(base_url: &str, env: &[(String, String)]) -> bool {
    let proxied = PROXY_VARS.iter().any(|k| {
        std::env::var_os(k).is_some_and(|v| !v.is_empty())
            || env.iter().any(|(n, v)| n == k && !v.is_empty())
    });
    let from = Instant::now();
    let ok = reachable_with(base_url, proxied, &mut |h, p| connects(h, p, TRY_FOR));
    if !ok {
        eprintln!(
            "provider-lane: 이 기기에서 모델 서버에 닿지 못했다({}ms) — 키 턴을 띄우지 않는다",
            from.elapsed().as_millis()
        );
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn target_reads_host_and_port() {
        for (url, want) in [
            ("https://g.example.com/v1", Some(("g.example.com", 443))),
            ("https://g.example.com:8443", Some(("g.example.com", 8443))),
            ("http://127.0.0.1:9/x", Some(("127.0.0.1", 9))),
            ("http://localhost", Some(("localhost", 80))),
            ("http://[::1]:7/x", Some(("::1", 7))),
            ("ftp://g.example.com", None),
            ("g.example.com", None),
            ("https://g.example.com:x", None),
        ] {
            assert_eq!(target(url), want.map(|(h, p)| (h.to_string(), p)), "{url}");
        }
    }

    #[test]
    fn an_open_port_is_reachable_and_a_closed_one_is_not() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(connects("127.0.0.1", port, TRY_FOR));
        drop(l);
        let from = Instant::now();
        assert!(!connects("127.0.0.1", port, TRY_FOR));
        assert!(from.elapsed() < TRY_FOR, "거절은 상한까지 기다리지 않는다");
    }

    #[test]
    fn one_failure_is_looked_at_again_and_a_proxy_skips_the_look() {
        let url = "https://g.example.com/v1";
        let run = |proxied: bool, answers: &[bool]| {
            let mut n = 0;
            let ok = reachable_with(url, proxied, &mut |h, p| {
                assert_eq!((h, p), ("g.example.com", 443));
                n += 1;
                answers[n - 1]
            });
            (ok, n)
        };
        assert_eq!(run(false, &[true]), (true, 1));
        assert_eq!(run(false, &[false, true]), (true, 2));
        assert_eq!(run(false, &[false, false]), (false, 2));
        assert_eq!(run(true, &[]), (true, 0));
    }
}
