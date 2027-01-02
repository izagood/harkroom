//! 서버가 바깥 주소로 직접 접속하기 전에 보는 공용 검사 — 링크 미리보기([`super::link_preview_fetch`])와 웹훅 전송기
//! ([`super::external_webhook`])가 같은 표를 쓴다. 이름 차단 → 해석된 **모든** 주소 검사 → 부르는 쪽은 검사한 주소로만
//! 접속한다(이름을 다시 해석하지 않으므로 DNS 재바인딩이 끼어들 틈이 없다).
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, OnceLock};

const BLOCKED_HOST_SUFFIXES: &[&str] = &[
    "localhost",
    "localdomain",
    "local",
    "internal",
    "metadata.google.internal",
    "kubernetes.default.svc",
];

pub(crate) fn blocked_host_name(host: &str) -> bool {
    BLOCKED_HOST_SUFFIXES
        .iter()
        .any(|s| host == *s || host.ends_with(&format!(".{s}")))
}

fn blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51)
        || (a == 203 && b == 0)
        || a >= 224
}

fn blocked_v6(ip: Ipv6Addr) -> bool {
    let g = ip.segments();
    let embedded = || Ipv4Addr::new((g[6] >> 8) as u8, g[6] as u8, (g[7] >> 8) as u8, g[7] as u8);
    if g[..5].iter().all(|x| *x == 0) && (g[5] == 0xffff || g[5] == 0) {
        if g[6] == 0 && (g[7] == 0 || g[7] == 1) {
            return true;
        }
        return blocked_v4(embedded());
    }
    if g[0] == 0x64 && g[1] == 0xff9b && g[2..6].iter().all(|x| *x == 0) {
        return blocked_v4(embedded());
    }
    let f = g[0];
    // 지역 NAT64(`64:ff9b:1::/48`, RFC 8215)·IPv4 변환(`::ffff:0:a.b.c.d/96`, RFC 2765)·옛 사이트 로컬(`fec0::/10`)은
    // 안쪽 망으로 이어질 수 있어 안에 든 IPv4 를 보지 않고 통째로 막는다.
    (f == 0x64 && g[1] == 0xff9b && g[2] == 1)
        || (g[..4].iter().all(|x| *x == 0) && g[4] == 0xffff && g[5] == 0)
        || (f & 0xffc0) == 0xfec0
        || (f & 0xfe00) == 0xfc00
        || (f & 0xffc0) == 0xfe80
        || (f & 0xff00) == 0xff00
        || (f == 0x2001 && g[1] == 0x0db8)
        || f == 0x2002
        || (f == 0x0100 && g[1] == 0 && g[2] == 0 && g[3] == 0)
}

/// 접속하면 안 되는 주소인가(사설·루프백·링크 로컬·CGNAT·문서용·멀티캐스트와 IPv4 를 품은 IPv6).
pub(crate) fn blocked_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => blocked_v4(v),
        IpAddr::V6(v) => blocked_v6(v),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreachable {
    /// 이름이나 주소가 막힌 대역이다. 하나라도 걸리면 전체를 막는다.
    Blocked,
    /// 이름이 풀리지 않는다.
    Dns,
}

/// URL 의 host 를 비교·접속용으로 정리한다(대괄호·끝 점 제거, 소문자).
pub(crate) fn clean_host(u: &url::Url) -> String {
    u.host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_lowercase()
}

/// 이름을 푼다. IPv4 먼저(TS `resolve4` 다음 `resolve6` 순서).
pub(crate) async fn lookup(host: String) -> std::io::Result<Vec<IpAddr>> {
    let all: Vec<IpAddr> = tokio::net::lookup_host((host.as_str(), 0))
        .await?
        .map(|s| s.ip())
        .collect();
    let mut v: Vec<IpAddr> = all.iter().copied().filter(IpAddr::is_ipv4).collect();
    v.extend(all.iter().copied().filter(IpAddr::is_ipv6));
    v.dedup();
    Ok(v)
}

/// 풀린 주소를 **모두** 검사한다. 공인·사설이 섞여 있으면 막는다.
pub(crate) fn check_addresses(addrs: Vec<IpAddr>) -> Result<Vec<IpAddr>, Unreachable> {
    if addrs.is_empty() {
        return Err(Unreachable::Dns);
    }
    if addrs.iter().any(|ip| blocked_address(*ip)) {
        return Err(Unreachable::Blocked);
    }
    Ok(addrs)
}

/// 정리한 host([`clean_host`])를 풀고 검사해 접속해도 되는 주소를 준다(비지 않는다).
pub(crate) async fn resolve_public<F, Fut>(
    host: &str,
    lookup: F,
) -> Result<Vec<IpAddr>, Unreachable>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = std::io::Result<Vec<IpAddr>>>,
{
    if host.is_empty() || blocked_host_name(host) {
        return Err(Unreachable::Blocked);
    }
    let addrs = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => lookup(host.to_owned())
            .await
            .map_err(|_| Unreachable::Dns)?,
    };
    check_addresses(addrs)
}

/// 공인 인증서 목록으로 검증하는 TLS 설정.
pub(crate) fn tls() -> Arc<rustls::ClientConfig> {
    static T: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    T.get_or_init(|| {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
        )
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_like_ts() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "127.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
            "fd00::1",
            "fe90::1",
            "ff02::1",
            "2001:db8::1",
            "2002::1",
            "100::1",
            "64:ff9b:1::808:808",
            "64:ff9b:1:ffff::1",
            "::ffff:0:8.8.8.8",
            "::ffff:0:a00:1",
            "fec0::1",
            "feff::1",
        ] {
            assert!(blocked_address(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "172.32.0.1",
            "64:ff9b::808:808",
            "64:ff9b:2::1",
        ] {
            assert!(!blocked_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(blocked_host_name("localhost"));
        assert!(blocked_host_name("a.internal"));
        assert!(!blocked_host_name("notlocalhost"));
    }

    #[tokio::test]
    async fn every_address_is_checked() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mixed = vec![ip("8.8.8.8"), ip("10.0.0.1")];
        assert_eq!(
            resolve_public("a.example.com", |_| async { Ok(mixed) }).await,
            Err(Unreachable::Blocked)
        );
        assert_eq!(
            resolve_public("a.example.com", |_| async { Ok(vec![]) }).await,
            Err(Unreachable::Dns)
        );
        assert_eq!(
            resolve_public("a.example.com", |_| async {
                Err(std::io::Error::other("x"))
            })
            .await,
            Err(Unreachable::Dns)
        );
        // 막힌 이름은 풀지도 않는다.
        assert_eq!(
            resolve_public("a.internal", |_| async { panic!("looked up") }).await,
            Err(Unreachable::Blocked)
        );
        assert_eq!(
            resolve_public("8.8.8.8", |_| async { panic!("looked up") }).await,
            Ok(vec![ip("8.8.8.8")])
        );
    }
}
