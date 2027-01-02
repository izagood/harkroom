//! 밖의 프로세스가 상자의 네트워크 안에 듣는 소켓 하나를 연다.
//!
//! 상자의 네트워크에는 밖으로 가는 길이 없고 유닉스 소켓도 못 만든다. 그래서 자식 하나가 상자의 이름공간에 들어가 상자의 `127.0.0.1` 에
//! 소켓을 열고, 그 번호만 밖으로 돌려준 뒤 끝난다. 받은 연결은 밖에서 읽는다. 상자의 네트워크에 길이 더 생기지는 않는다.

use std::fs::File;
use std::io;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

/// `ioctl_ns(2)`: 이 이름공간의 주인인 사용자 이름공간.
const NS_GET_USERNS: libc::c_ulong = 0xb701;
const BACKLOG: libc::c_int = 64;

/// 번호 하나를 싣는 보조 자료. 커널이 `cmsghdr` 의 정렬을 바란다.
#[repr(C, align(8))]
struct Control([u8; 64]);

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// `pid` 의 네트워크 안 `127.0.0.1:port` 에 연다. `still` 은 이름공간을 연 뒤에 `pid` 가 아직 그 프로세스인지 본다.
pub(super) fn listen(
    pid: libc::pid_t,
    port: u16,
    still: impl Fn() -> bool,
) -> io::Result<TcpListener> {
    let net = File::open(format!("/proc/{pid}/ns/net"))?;
    if !still() {
        return Err(io::ErrorKind::NotFound.into());
    }
    // SAFETY: 살아 있는 번호이고 인자가 없다. 새 번호는 바로 주인을 갖는다.
    let user = unsafe {
        let fd = cvt(libc::ioctl(net.as_raw_fd(), NS_GET_USERNS as _))?;
        OwnedFd::from_raw_fd(fd)
    };
    let (ours, theirs) = UnixStream::pair()?;
    let (net, user, to) = (net.as_raw_fd(), user.as_raw_fd(), theirs.as_raw_fd());
    // 사용자 이름공간에는 스레드가 하나인 프로세스만 들어간다.
    // SAFETY: 자식은 async-signal-safe 한 부름만 하고 `_exit` 으로 끝난다.
    let child = unsafe { cvt(libc::fork())? };
    if child == 0 {
        // SAFETY: 위와 같다.
        unsafe {
            libc::_exit(if open_and_send(net, user, to, port) {
                0
            } else {
                1
            })
        }
    }
    let mut status = 0;
    // SAFETY: 방금 만든 자식이고 아직 거두지 않았다.
    while unsafe { libc::waitpid(child, &mut status, 0) } < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    if status != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    receive(ours.as_raw_fd())
}

/// 자식에서만 부른다. 할당하지 않는다.
unsafe fn open_and_send(net: RawFd, user: RawFd, to: RawFd, port: u16) -> bool {
    // SAFETY: 숫자와 지역 구조체만 넘긴다.
    unsafe {
        if libc::setns(user, libc::CLONE_NEWUSER) < 0 || libc::setns(net, libc::CLONE_NEWNET) < 0 {
            return false;
        }
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        let mut at: libc::sockaddr_in = std::mem::zeroed();
        at.sin_family = libc::AF_INET as libc::sa_family_t;
        at.sin_port = port.to_be();
        at.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        let len = std::mem::size_of_val(&at) as libc::socklen_t;
        if fd < 0
            || libc::bind(fd, (&raw const at).cast(), len) < 0
            || libc::listen(fd, BACKLOG) < 0
        {
            return false;
        }
        let mut byte = [1u8];
        let mut iov = libc::iovec {
            iov_base: byte.as_mut_ptr().cast(),
            iov_len: 1,
        };
        let mut control = Control([0; 64]);
        let mut msg = message(&mut iov, &mut control);
        msg.msg_controllen = libc::CMSG_SPACE(4) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(c).cast::<RawFd>().write_unaligned(fd);
        libc::sendmsg(to, &msg, libc::MSG_NOSIGNAL) == 1
    }
}

/// `iov` 와 `control` 은 돌려받은 값을 쓰는 동안 살아 있어야 한다.
unsafe fn message(iov: *mut libc::iovec, control: *mut Control) -> libc::msghdr {
    // SAFETY: 모두 0 이어도 되는 구조체다.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.cast();
    msg.msg_controllen = std::mem::size_of::<Control>() as _;
    msg
}

fn receive(from: RawFd) -> io::Result<TcpListener> {
    let mut byte = [0u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = Control([0; 64]);
    // SAFETY: 살아 있는 지역 자리만 넘기고, 받은 번호는 바로 주인을 갖는다.
    unsafe {
        let mut msg = message(&mut iov, &mut control);
        let n = libc::recvmsg(from, &mut msg, libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT);
        let c = libc::CMSG_FIRSTHDR(&msg);
        if n != 1 || c.is_null() || (*c).cmsg_type != libc::SCM_RIGHTS {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let fd = libc::CMSG_DATA(c).cast::<RawFd>().read_unaligned();
        Ok(TcpListener::from_raw_fd(fd))
    }
}
