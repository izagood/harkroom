use std::fs::Metadata;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::io::AsRawFd;

pub use std::os::unix::net::{UnixListener, UnixStream};

/// 붙은 상대의 uid. 못 읽으면 `None`.
pub fn peer_uid(sock: &UnixStream) -> Option<u32> {
    let fd = sock.as_raw_fd();
    #[cfg(target_os = "linux")]
    {
        // SAFETY: 0 으로 채운 `ucred` 와 그 크기를 넘기는 표준 호출이다.
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &raw mut len,
            )
        };
        (rc == 0).then_some(cred.uid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
        // SAFETY: 열린 소켓 fd 와 받을 자리 둘을 넘기는 표준 호출이다.
        let rc = unsafe { libc::getpeereid(fd, &raw mut uid, &raw mut gid) };
        (rc == 0).then_some(uid)
    }
}

/// 붙은 상대가 이 프로세스와 같은 사용자인가(유닉스: 상대 uid == euid). 두 OS 공통 이름 — Windows 는 `connect` 가
/// 이미 pipe 소유자·서버 프로세스 사용자·무결성을 확인했으므로 늘 참이다.
pub fn peer_is_me(sock: &UnixStream) -> bool {
    // SAFETY: 인자 없는 조회.
    peer_uid(sock) == Some(unsafe { libc::geteuid() })
}

/// 이 메타데이터가 소켓 파일인가(`lstat` 결과에 쓴다 — 링크는 소켓이 아니다).
pub fn is_socket_file(m: &Metadata) -> bool {
    m.file_type().is_socket()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_uid_of_pair_is_me() {
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: 인자 없는 조회.
        let me = unsafe { libc::geteuid() };
        assert_eq!(peer_uid(&a), Some(me));
        assert!(peer_is_me(&a));
    }

    #[test]
    fn socket_file_vs_regular_file() {
        let dir = std::env::temp_dir().join(format!("hk-os-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s.sock");
        let _l = UnixListener::bind(&sock).unwrap();
        let file = dir.join("f");
        std::fs::write(&file, b"x").unwrap();
        assert!(is_socket_file(&std::fs::symlink_metadata(&sock).unwrap()));
        assert!(!is_socket_file(&std::fs::symlink_metadata(&file).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 두 OS 공통 이름 — 유닉스에서는 표준 소켓 타입 그대로다(Windows 는 named pipe `Stream`·`Listener`).
pub type Stream = UnixStream;
pub type Listener = UnixListener;
