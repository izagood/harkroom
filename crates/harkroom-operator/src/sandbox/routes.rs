//! 이름을 푼 주소 가운데 이어도 되는 것을 고른다.
//!
//! [`closed_address`] 는 주소의 꼴만 본다. 공인 주소 꼴이어도 이 기기나 내부망일 수 있어, 이 기기의 네트워크 설정과도 견준다.

use std::ffi::CStr;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use harkroom_proto::judge::closed_address;

/// 이 기기의 네트워크 장치에 붙은 주소 하나.
struct Own {
    device: String,
    at: IpAddr,
    /// 이 장치에 바로 붙은 망의 크기.
    mask: u128,
}

/// 열어도 되는 것만 남긴다. 이 기기의 설정을 읽지 못하면 오류다.
pub(super) fn open_only(found: Vec<SocketAddr>) -> io::Result<Vec<SocketAddr>> {
    let own = own()?;
    Ok(found
        .into_iter()
        .filter(|a| !closed_address(a.ip()) && !near(a.ip(), &own) && ordinary_way(*a, &own))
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

/// 보통의 인터넷과 같은 장치로 나가는가. 다른 장치면 VPN 이나 따로 이은 내부망이다.
fn ordinary_way(to: SocketAddr, own: &[Own]) -> bool {
    // 길만 찾고 아무것도 보내지 않는다.
    let usual: IpAddr = match to {
        SocketAddr::V4(_) => Ipv4Addr::new(1, 1, 1, 1).into(),
        SocketAddr::V6(_) => Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111).into(),
    };
    let way = device_to(to, own);
    way.is_some() && way == device_to(SocketAddr::new(usual, 443), own)
}

/// 이 주소로 나가는 장치.
fn device_to(to: SocketAddr, own: &[Own]) -> Option<&str> {
    let any: IpAddr = match to {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let s = UdpSocket::bind((any, 0)).ok()?;
    s.connect(to).ok()?;
    let from = s.local_addr().ok()?.ip();
    own.iter().find(|o| o.at == from).map(|o| &*o.device)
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
                device: CStr::from_ptr(i.ifa_name).to_string_lossy().into_owned(),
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

    fn on(device: &str, at: &str, mask: &str) -> Own {
        Own {
            device: device.into(),
            at: at.parse().unwrap(),
            mask: number(mask.parse().unwrap()),
        }
    }

    #[test]
    fn this_machine_and_its_neighbours_are_near_even_with_public_addresses() {
        let own = [
            on("eth0", "8.8.4.10", "255.255.255.0"),
            on("eth0", "2600:1::5", "ffff:ffff:ffff:ffff::"),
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
        assert!(mine.iter().any(|o| o.device == "lo"));
        let mine = mine.iter().map(|o| SocketAddr::new(o.at, 443)).collect();
        assert!(open_only(mine).unwrap().is_empty());
    }
}
