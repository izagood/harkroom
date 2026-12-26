//! 직접 연결(iroh 시험판)의 망 진단 — 서버와 오퍼레이터가 같은 꼴로 남긴다. **IP 값은 싣지 않는다**: 유무와 개수뿐이다.
//!
//! 바깥 주소는 릴레이의 UDP 포트(7842)에 물어 알아낸다. 릴레이에 https 로 붙어도 이 포트가 막히면 바깥 주소를 모르고, 그러면 직접 길이
//! 서지 않는다. 무엇이 빠졌는지 이 기록으로 가른다.
use serde_json::{Value, json};
use std::net::IpAddr;

/// 주소 후보의 종류별 개수.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Candidates {
    pub v4_public: u32,
    pub v4_private: u32,
    pub v6_global: u32,
    pub v6_local: u32,
}

impl Candidates {
    pub fn of(ips: impl IntoIterator<Item = IpAddr>) -> Self {
        let mut n = Self::default();
        for ip in ips {
            let slot = match ip.to_canonical() {
                IpAddr::V4(a) => {
                    let [x, y, ..] = a.octets();
                    // 100.64/10 은 통신사 공유기 안쪽 주소다.
                    let inside = a.is_private()
                        || a.is_loopback()
                        || a.is_link_local()
                        || a.is_unspecified()
                        || (x == 100 && (64..128).contains(&y));
                    if inside {
                        &mut n.v4_private
                    } else {
                        &mut n.v4_public
                    }
                }
                IpAddr::V6(a) if a.segments()[0] & 0xe000 == 0x2000 => &mut n.v6_global,
                IpAddr::V6(_) => &mut n.v6_local,
            };
            *slot += 1;
        }
        n
    }

    pub fn to_json(self) -> Value {
        json!({ "v4Public": self.v4_public, "v4Private": self.v4_private,
            "v6Global": self.v6_global, "v6Local": self.v6_local })
    }
}

/// 릴레이 하나가 답한 길. 한 번이라도 답했으면 참이다.
/// 거짓은 「답을 못 봤다」이지 막혔다는 확정이 아니다 — 다른 릴레이가 먼저 답하면 iroh 가 남은 물음을 거둔다.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RelaySeen {
    pub name: String,
    pub udp_v4: bool,
    pub udp_v6: bool,
    pub https: bool,
}

/// 이 끝점이 자기 망에 대해 알아낸 것.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NetSeen {
    /// 첫 점검이 끝났나. 거짓이면 아래 값은 아직 모른다는 뜻이다.
    pub checked: bool,
    pub public_v4: bool,
    pub public_v6: bool,
    /// 상대마다 바깥 포트가 달라지나(직접 연결이 어려운 NAT). 릴레이 둘 이상이 답해야 안다.
    pub v4_port_varies: Option<bool>,
    pub relays: Vec<RelaySeen>,
}

impl NetSeen {
    /// `hosts` 는 설정한 순서의 릴레이 이름. IP 로 적은 릴레이(`None`)는 이름 대신 순번을 쓴다.
    pub fn new<'a>(hosts: impl IntoIterator<Item = Option<&'a str>>) -> Self {
        let relays = hosts.into_iter().enumerate().map(|(i, h)| RelaySeen {
            name: h.map_or_else(
                || format!("relay-{}", i + 1),
                |h| h.trim_end_matches('.').to_owned(),
            ),
            ..RelaySeen::default()
        });
        Self {
            relays: relays.collect(),
            ..Self::default()
        }
    }

    pub fn to_json(&self, mine: Candidates) -> Value {
        let relays: Vec<Value> = self
            .relays
            .iter()
            .map(|r| json!({ "relay": r.name, "udpV4": r.udp_v4, "udpV6": r.udp_v6, "https": r.https }))
            .collect();
        json!({ "checked": self.checked, "publicV4": self.public_v4, "publicV6": self.public_v6,
            "v4PortVaries": self.v4_port_varies, "relays": relays, "candidates": mine.to_json() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_counted_by_kind_without_addresses() {
        let ips = [
            "198.51.100.7",
            "::ffff:198.51.100.8",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.0.1",
            "2001:db8::1",
            "fe80::1",
            "fd00::1",
            "::1",
        ];
        let n = Candidates::of(ips.iter().map(|i| i.parse().unwrap()));
        let want = json!({ "v4Public": 2, "v4Private": 4, "v6Global": 1, "v6Local": 3 });
        assert_eq!(n.to_json(), want);
        // 100.64/10 의 바로 바깥은 바깥 주소다.
        let edge = Candidates::of(["100.63.0.1", "100.128.0.1"].map(|i| i.parse().unwrap()));
        assert_eq!((edge.v4_public, edge.v4_private), (2, 0));
    }

    #[test]
    fn a_relay_written_as_an_ip_is_named_by_its_place() {
        let s = NetSeen::new([Some("relay.example.com."), None]);
        let v = s.to_json(Candidates::default());
        assert_eq!(v["relays"][0]["relay"], "relay.example.com");
        assert_eq!(v["relays"][1]["relay"], "relay-2");
        assert_eq!(v["checked"], false);
        assert_eq!(v["v4PortVaries"], Value::Null);
    }
}
