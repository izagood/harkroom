//! 앱·CLI·러너 ↔ 오퍼레이터 연결(로컬 IPC). 유닉스는 유닉스 도메인 소켓과 상대 uid(`SO_PEERCRED`·`getpeereid`)를 쓴다.
//!
//! W1.5: 지금 쓰던 소켓 타입과 상대 확인을 **그대로** 이 자리로 옮겼다 — 이름 짓기·잔해 판정·프레이밍은 호출부에 남는다.
//! Windows 는 named pipe(`Stream`·`Listener`, 양쪽 신원 확인)다 — 설계: internal#8 §2.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// 오퍼레이터 주소(`HARKROOM_OPERATOR_SOCKET`·앱·CLI 가 쥔 값)로 오퍼레이터에 붙는다 — 러너·mcp-bridge·merge·CLI 공통.
///
/// - 유닉스: `addr` 는 소켓 경로다. 오퍼레이터가 바뀌어도 경로가 같으므로 그대로 붙는다.
/// - Windows: `addr` 는 **커뮤니티 뿌리 경로**다. pipe 이름의 끝 16hex 는 오퍼레이터가 뜰 때마다 새로 뽑으므로
///   (선점 막기, internal#8 §2.1) 이름을 쥐고 있으면 오퍼레이터 재시작 뒤 다시 붙지 못한다(러너 채택이 끊긴다).
///   그래서 **접속할 때마다** 뿌리 아래 이름 파일을 다시 읽어 내 앞부분(SID 해시 + 커뮤니티 해시)과 맞는 이름만 쓴다.
///   이름 파일은 길잡이일 뿐 신원이 아니다 — 서버가 나인지는 `Stream::connect` 가 hello 전에 확인한다.
#[cfg(unix)]
pub fn connect_operator(addr: &str) -> std::io::Result<Stream> {
    Stream::connect(addr)
}

#[cfg(windows)]
pub fn connect_operator(root: &str) -> std::io::Result<Stream> {
    Stream::connect(&operator_pipe_name(root)?)
}

/// 이름 파일 상한(전체 이름은 100바이트 남짓이다).
#[cfg(windows)]
const MAX_PIPE_NAME_FILE_BYTES: u64 = 512;

/// 뿌리 `root` 의 이름 파일을 지금 읽어 `Stream::connect` 에 넘길 pipe 이름(네임스페이스를 뺀 한 칸)을 돌려준다.
/// 없거나 꼴이 틀리거나 내 앞부분이 아니면 `NotFound`(= 오퍼레이터 없음).
#[cfg(windows)]
pub fn operator_pipe_name(root: &str) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let none = || Error::new(ErrorKind::NotFound, "operator pipe name not found");
    let sid = crate::privfs::current_user_sid_string()?;
    let prefix = harkroom_roots::pipe_name_prefix_for_root(&sid, root).ok_or_else(none)?;
    let paths = harkroom_roots::daemon_endpoint_paths(root);
    let f = crate::privfs::open_read_nofollow(std::path::Path::new(&paths.pipe_name_path))?;
    let mut s = String::new();
    f.take(MAX_PIPE_NAME_FILE_BYTES).read_to_string(&mut s)?;
    let full = harkroom_roots::parse_pipe_name_file(&s, &prefix).ok_or_else(none)?;
    full.strip_prefix(harkroom_roots::PIPE_NAMESPACE)
        .map(str::to_string)
        .ok_or_else(none)
}
