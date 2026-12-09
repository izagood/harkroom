//! 뿌리 하나의 오퍼레이터에 **붙을 주소**를 OS 마다 고른다(W2a-2). 설계: internal#8 §2.1 참고.
//!
//! - 유닉스: 뿌리 아래 소켓 경로(`operator/operator-v1.sock`) 그대로.
//! - Windows: 이름 파일(`operator/operator-v1.pipe`)을 **접속할 때마다 다시 읽어** 내 앞부분(사용자 SID 해시 + 커뮤니티
//!   해시)과 맞는지 검사한 pipe 이름. 맞지 않거나 없으면 `NotFound`(= 오퍼레이터 없음). 서버가 누구인지는 이름이 아니라
//!   `Stream::connect` 의 소유자·서버 프로세스·무결성 확인이 맡는다.
use harkroom_roots::EndpointPaths;
use std::io;

/// 뿌리 `root`(그 엔드포인트 자리 `paths`)의 오퍼레이터에 붙을 주소 — `harkroom_os::ipc::Stream::connect` 에 그대로 넘긴다.
#[cfg(unix)]
pub fn connect_address(_root: &str, paths: &EndpointPaths) -> io::Result<String> {
    Ok(paths.socket_path.clone())
}

/// 이름 파일 상한(전체 이름은 100바이트 남짓이다).
#[cfg(windows)]
const MAX_PIPE_NAME_FILE_BYTES: u64 = 512;

#[cfg(windows)]
pub fn connect_address(root: &str, paths: &EndpointPaths) -> io::Result<String> {
    use std::io::Read;
    let none = || io::Error::new(io::ErrorKind::NotFound, "operator pipe name not found");
    let sid = harkroom_os::privfs::current_user_sid_string()?;
    let prefix = harkroom_roots::pipe_name_prefix_for_root(&sid, root).ok_or_else(none)?;
    // 이름 파일은 **신원이 아니라 길잡이**다 — 소유자를 보지 않는다. 남이 쓴 이름이 끼어도 내 앞부분과 맞아야 하고,
    // 붙을 때 `Stream::connect` 가 pipe 소유자·서버 프로세스 사용자·무결성을 확인해 거절한다.
    let f = harkroom_os::privfs::open_read_nofollow(std::path::Path::new(&paths.pipe_name_path))?;
    let mut s = String::new();
    f.take(MAX_PIPE_NAME_FILE_BYTES).read_to_string(&mut s)?;
    let full = harkroom_roots::parse_pipe_name_file(&s, &prefix).ok_or_else(none)?;
    // `Stream::connect` 는 네임스페이스를 뺀 이름 한 칸을 받는다.
    full.strip_prefix(harkroom_roots::PIPE_NAMESPACE)
        .map(str::to_string)
        .ok_or_else(none)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn unix_address_is_socket_path() {
        let paths = harkroom_roots::daemon_endpoint_paths("/r/c/0123abcd");
        assert_eq!(
            connect_address("/r/c/0123abcd", &paths).unwrap(),
            paths.socket_path
        );
    }
}
