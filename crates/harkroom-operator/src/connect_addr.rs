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

/// Windows: 이름 파일을 지금 읽어 pipe 이름을 고른다 — 풀이는 러너·mcp-bridge 와 같은 `harkroom_os::ipc::operator_pipe_name` 하나다.
/// 이름 파일은 **신원이 아니라 길잡이**다 — 소유자를 보지 않는다. 남이 쓴 이름이 끼어도 내 앞부분과 맞아야 하고,
/// 붙을 때 `Stream::connect` 가 pipe 소유자·서버 프로세스 사용자·무결성을 확인해 거절한다.
#[cfg(windows)]
pub fn connect_address(root: &str, _paths: &EndpointPaths) -> io::Result<String> {
    harkroom_os::ipc::operator_pipe_name(root)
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
