//! 이름을 푼 주소 가운데 이어도 되는 것을 고른다.
//!
//! [`closed_address`] 는 주소의 꼴만 본다. 공인 주소 꼴이어도 이 기기나 내부망일 수 있어, 이 기기의 네트워크 설정과도 견준다.

use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{FromRawFd, OwnedFd};

use harkroom_proto::judge::closed_address;

/// 이 기기의 네트워크 장치에 붙은 주소 하나.
struct Own {
    at: IpAddr,
    /// 이 장치에 바로 붙은 망의 크기.
    mask: u128,
}

/// 열어도 되는 것만 남긴다. 이 기기의 설정을 읽지 못하면 오류다.
pub(super) fn open_only(found: Vec<SocketAddr>) -> io::Result<Vec<SocketAddr>> {
    let own = own()?;
    let mut ways = Ways::open()?;
    Ok(found
        .into_iter()
        .filter(|a| !closed_address(a.ip()) && !near(a.ip(), &own) && ways.ordinary(*a))
        .collect())
}

/// 이 기기이거나, 공유기를 거치지 않고 닿는 이웃인가.
fn near(ip: IpAddr, own: &[Own]) -> bool {
    own.iter()
        .any(|o| ip.is_ipv4() == o.at.is_ipv4() && number(ip) & o.mask == number(o.at) & o.mask)
}

fn number(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v) => u32::from(v).into(),
        IpAddr::V6(v) => v.into(),
    }
}

/// 나가는 길. 커널이 답한 것 가운데 어디로 나가는지를 정하는 칸만 글자 그대로 담는다.
#[derive(Debug, PartialEq, Eq)]
struct Way(Vec<(u16, Vec<u8>)>);

/// 길을 정하는 칸: 장치, 게이트웨이, 다른 종류의 주소로 적힌 게이트웨이, 겉을 싸는 방식.
const WAY_PARTS: [u16; 5] = [
    libc::RTA_OIF,
    libc::RTA_GATEWAY,
    RTA_VIA,
    RTA_ENCAP_TYPE,
    RTA_ENCAP,
];
// `linux/rtnetlink.h` 의 값. `libc` 에 없다.
const RTA_VIA: u16 = 18;
const RTA_ENCAP_TYPE: u16 = 21;
const RTA_ENCAP: u16 = 22;
const RTA_IP_PROTO: u16 = 27;
const RTA_DPORT: u16 = 29;
/// 칸 번호 위에 얹히는 표지(`NLA_F_NESTED`, `NLA_F_NET_BYTEORDER`)를 뺀다.
const PART_MASK: u16 = 0x3fff;
/// `nlmsghdr` 와 `rtmsg` 의 크기.
const HEAD: usize = 16;
const ROUTE: usize = 12;

/// 커널에 길을 묻는 소켓(rtnetlink). 묻기만 하고 아무것도 밖으로 보내지 않는다.
struct Ways {
    kernel: File,
    asked: u32,
}

impl Ways {
    fn open() -> io::Result<Self> {
        // 커널은 물음을 받는 자리에서 답을 넣어 둔다. 답이 없으면 기다리지 않고 오류로 본다.
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        // SAFETY: 새로 연 번호이고, 여기서만 갖는다.
        let kernel = unsafe {
            let fd = libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_ROUTE);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        Ok(Self {
            kernel: kernel.into(),
            asked: 0,
        })
    }

    /// 보통의 인터넷과 같은 길로 나가는가. 다르면 VPN 이나 따로 이은 내부망이다. 길을 모르면 거짓이다.
    fn ordinary(&mut self, to: SocketAddr) -> bool {
        let usual: IpAddr = match to {
            SocketAddr::V4(_) => Ipv4Addr::new(1, 1, 1, 1).into(),
            SocketAddr::V6(_) => Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111).into(),
        };
        let way = self.to(to);
        way.is_some() && way == self.to(SocketAddr::new(usual, 443))
    }

    /// 이 OS 사용자가 TCP 로 이 주소에 이을 때의 길.
    fn to(&mut self, to: SocketAddr) -> Option<Way> {
        self.asked += 1;
        self.kernel.write_all(&question(to, self.asked)).ok()?;
        let mut buf = [0u8; 8192];
        let n = self.kernel.read(&mut buf).ok()?;
        way_in(&buf[..n], self.asked)
    }
}

fn question(to: SocketAddr, no: u32) -> Vec<u8> {
    let (family, ip) = match to.ip() {
        IpAddr::V4(v) => (libc::AF_INET, v.octets().to_vec()),
        IpAddr::V6(v) => (libc::AF_INET6, v.octets().to_vec()),
    };
    // `rtmsg`: 종류, 받는 주소의 길이(비트), 나머지는 비운다.
    let mut body = vec![0u8; ROUTE];
    body[0] = family as u8;
    body[1] = (ip.len() * 8) as u8;
    for (part, value) in [
        (libc::RTA_DST, &ip[..]),
        // 포트나 프로토콜로 길을 가르는 기기도 있다.
        (RTA_IP_PROTO, &[libc::IPPROTO_TCP as u8]),
        (RTA_DPORT, &to.port().to_be_bytes()),
    ] {
        body.extend((4 + value.len() as u16).to_ne_bytes());
        body.extend(part.to_ne_bytes());
        body.extend(value);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut all = ((HEAD + body.len()) as u32).to_ne_bytes().to_vec();
    all.extend(libc::RTM_GETROUTE.to_ne_bytes());
    all.extend((libc::NLM_F_REQUEST as u16).to_ne_bytes());
    all.extend(no.to_ne_bytes());
    all.extend(0u32.to_ne_bytes());
    all.extend(body);
    all
}

/// 커널의 답에서 길을 읽는다. 밖으로 나가는 길이 아니거나 읽지 못하면 `None`.
fn way_in(answer: &[u8], no: u32) -> Option<Way> {
    let two = |b: &[u8], i: usize| Some(u16::from_ne_bytes(b.get(i..i + 2)?.try_into().ok()?));
    let four = |b: &[u8], i: usize| Some(u32::from_ne_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let answer = answer.get(..four(answer, 0)? as usize)?;
    let ours = two(answer, 4)? == libc::RTM_NEWROUTE && four(answer, 8)? == no;
    // `rtmsg` 의 `rtm_type`.
    if !ours || *answer.get(HEAD + 7)? != libc::RTN_UNICAST {
        return None;
    }
    let mut rest = answer.get(HEAD + ROUTE..)?;
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let len = usize::from(two(rest, 0)?);
        let part = two(rest, 2)? & PART_MASK;
        let value = rest.get(4..len)?;
        if WAY_PARTS.contains(&part) {
            parts.push((part, value.to_vec()));
        }
        rest = rest.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    parts.sort();
    parts
        .iter()
        .any(|(p, _)| *p == libc::RTA_OIF)
        .then_some(Way(parts))
}

fn own() -> io::Result<Vec<Own>> {
    let mut list = std::ptr::null_mut();
    let mut all = Vec::new();
    // SAFETY: 커널이 준 목록을 놓기 전까지만 읽는다. 빈 칸은 건너뛴다.
    unsafe {
        if libc::getifaddrs(&mut list) < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut next = list;
        while let Some(i) = next.as_ref() {
            next = i.ifa_next;
            let Some(at) = address(i.ifa_addr) else {
                continue;
            };
            let full = if at.is_ipv4() {
                u32::MAX.into()
            } else {
                u128::MAX
            };
            all.push(Own {
                at,
                // 크기가 0 이면 모든 주소가 이웃이 된다.
                mask: address(i.ifa_netmask)
                    .map(number)
                    .filter(|m| *m != 0)
                    .unwrap_or(full),
            });
        }
        libc::freeifaddrs(list);
    }
    Ok(all)
}

/// `at` 은 비었거나, 적힌 종류의 구조체를 가리켜야 한다.
unsafe fn address(at: *const libc::sockaddr) -> Option<IpAddr> {
    // SAFETY: 위의 약속대로다.
    unsafe {
        match libc::c_int::from(at.as_ref()?.sa_family) {
            libc::AF_INET => {
                let a = at.cast::<libc::sockaddr_in>().read_unaligned();
                Some(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)).into())
            }
            libc::AF_INET6 => {
                let a = at.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(Ipv6Addr::from(a.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(at: &str, mask: &str) -> Own {
        Own {
            at: at.parse().unwrap(),
            mask: number(mask.parse().unwrap()),
        }
    }

    #[test]
    fn this_machine_and_its_neighbours_are_near_even_with_public_addresses() {
        let own = [
            on("8.8.4.10", "255.255.255.0"),
            on("2600:1::5", "ffff:ffff:ffff:ffff::"),
        ];
        for (ip, want) in [
            ("8.8.4.10", true),
            ("8.8.4.200", true),
            ("8.8.5.1", false),
            ("2600:1::99", true),
            ("2600:2::99", false),
        ] {
            assert_eq!(near(ip.parse().unwrap(), &own), want, "{ip}");
        }
    }

    #[test]
    fn inside_addresses_are_dropped_whatever_else_the_name_gives() {
        let at = |s: &str| SocketAddr::new(s.parse().unwrap(), 443);
        let inside = [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "::1",
            "fd00::1",
        ];
        assert!(open_only(inside.map(at).to_vec()).unwrap().is_empty());
        let mine = own().unwrap();
        assert!(mine.iter().any(|o| o.at.is_loopback()));
        let mine = mine.iter().map(|o| SocketAddr::new(o.at, 443)).collect();
        assert!(open_only(mine).unwrap().is_empty());
    }

    /// 빈 네트워크 이름공간에 길을 깔고 본다. 이름공간은 시험 실행 파일을 다시 불러 그 안에서 만든다.
    #[test]
    fn only_the_usual_way_out_is_open() {
        const INSIDE: &str = "HARKROOM_TEST_ROUTES";
        if std::env::var_os(INSIDE).is_none() {
            if super::super::tests::room().is_none() {
                return;
            }
            let me = "sandbox::routes::tests::only_the_usual_way_out_is_open";
            let out = std::process::Command::new("unshare")
                .args(["--user", "--map-root-user", "--net"])
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", me, "--nocapture"])
                .env(INSIDE, "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && text.contains("1 passed"),
                "{text}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let set = "set -e
            ip link add out type veth peer name out2; ip link add vpn type veth peer name vpn2
            for d in lo out out2 vpn vpn2; do ip link set $d up; done
            ip addr add 192.0.2.2/24 dev out
            ip route add default via 192.0.2.1
            ip route add 8.8.1.0/24 dev vpn src 192.0.2.2
            ip route add 8.8.2.0/24 via 192.0.2.9
            ip route add 8.8.3.0/24 dev out
            ip route add blackhole 8.8.4.0/24
            ip route add 8.8.5.0/24 via 192.0.2.1
            ip route add default dev vpn table 7; ip rule add ipproto tcp dport 22 table 7
            ip addr add 2001:db8::2/64 dev out nodad
            ip -6 route add default via 2001:db8::1
            ip -6 route add 2600:1::/32 dev vpn src 2001:db8::2
            ip -6 route add 2600:2::/32 via 2001:db8::9";
        let done = std::process::Command::new("sh")
            .args(["-c", set])
            .status()
            .unwrap();
        assert!(done.success());
        for (to, want) in [
            ("8.8.8.8:443", true),
            ("8.8.5.1:443", true),
            ("8.8.1.1:443", false),
            ("8.8.2.1:443", false),
            ("8.8.3.1:443", false),
            ("8.8.4.1:443", false),
            ("8.8.8.8:22", false),
            ("[2600:9::1]:443", true),
            ("[2600:1::1]:443", false),
            ("[2600:2::1]:443", false),
        ] {
            let to: SocketAddr = to.parse().unwrap();
            assert_eq!(!open_only(vec![to]).unwrap().is_empty(), want, "{to}");
        }
        // 인터넷으로 가는 길이 없으면 모두 닫는다.
        let done = std::process::Command::new("ip")
            .args(["route", "del", "default"])
            .status()
            .unwrap();
        assert!(done.success());
        let to = "8.8.5.1:443".parse().unwrap();
        assert!(open_only(vec![to]).unwrap().is_empty());
    }

    #[test]
    fn a_broken_answer_is_no_way() {
        let mut ways = Ways::open().unwrap();
        ways.kernel
            .write_all(&question("127.0.0.1:1".parse().unwrap(), 5))
            .unwrap();
        let mut buf = [0u8; 8192];
        let n = ways.kernel.read(&mut buf).unwrap();
        // 이 기기로 가는 길은 나가는 길이 아니다. 종류만 바꿔 읽히는 꼴로 만든다.
        assert_eq!(way_in(&buf[..n], 5), None);
        buf[HEAD + 7] = libc::RTN_UNICAST;
        assert!(way_in(&buf[..n], 5).is_some());
        assert_eq!(way_in(&buf[..n], 6), None, "다른 물음의 답");
        for cut in 0..n {
            assert_eq!(way_in(&buf[..cut], 5), None, "{cut}");
        }
        // 칸의 길이가 0 이어도 멈추지 않는다.
        buf[HEAD + ROUTE..HEAD + ROUTE + 2].fill(0);
        assert_eq!(way_in(&buf[..n], 5), None);
    }
}
