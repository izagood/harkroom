//! 앱 입구의 문 — 웹뷰가 직접 연결을 쓸 때 붙는 `127.0.0.1` 포트를 **앱이 쥔다.**
//!
//! 포트는 커뮤니티마다 하나, 처음 쓸 때 열어 앱이 끝날 때까지 놓지 않는다. 오퍼레이터가 죽어도 그 번호를 다른 프로그램이 잡아 로그인
//! 토큰이 든 요청을 받을 수 없다. 받은 접속은 오퍼레이터 소켓(0600·토큰)으로 바이트만 넘긴다. 요청 검사(`Host`·`Origin`·열쇠)는 오퍼레이터
//! `crates/harkroom-direct` 의 `entry.rs` 가 서버로 보내기 전에 한다. 오퍼레이터에 닿지 못하면 여기서 「보내지 않았다」고 답해 앱이 https 로 다시 보내게 한다.
//!
//! 열쇠는 앱이 뜰 때마다 새로 만든다. 로그·파일에 적지 않는다.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNS_MAX: usize = 64;
/// 자리가 다 찼을 때 「보내지 않았다」고 답해 줄 접속의 수. 이것도 넘으면 그냥 끊는다.
const REFUSALS_MAX: usize = 64;
/// 답이 끝난 뒤 상대가 닫기를 기다리는 시한.
const LINGER: Duration = Duration::from_secs(5);
const HEAD_MAX: usize = 64 * 1024;
const WAIT: Duration = Duration::from_secs(10);
const ORIGIN: &str = "tauri://localhost";

/// 커뮤니티 → 연 주소.
static DOORS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// 오퍼레이터 소켓과 토큰 파일. 오퍼레이터가 다시 뜨면 토큰이 바뀌므로 접속마다 읽는다.
#[derive(Clone)]
pub struct Operator {
    pub socket: PathBuf,
    pub token: PathBuf,
}

/// 이 커뮤니티의 주소(`http://127.0.0.1:<포트>/<열쇠>`). 처음이면 연다.
pub fn open(community: &str, to: &Operator) -> std::io::Result<String> {
    let mut doors = DOORS.lock().unwrap_or_else(|e| e.into_inner());
    let doors = doors.get_or_insert_with(HashMap::new);
    if let Some(url) = doors.get(community) {
        return Ok(url.clone());
    }
    let url = listen(to.clone())?;
    doors.insert(community.to_string(), url.clone());
    Ok(url)
}

fn listen(to: Operator) -> std::io::Result<String> {
    let mut raw = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let here = listener.local_addr()?.to_string();
    let url = format!("http://{here}/{key}");
    std::thread::spawn(move || {
        let live = Arc::new(AtomicUsize::new(0));
        loop {
            let Ok((tcp, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let before = live.fetch_add(1, Ordering::SeqCst);
            if before >= CONNS_MAX + REFUSALS_MAX {
                live.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (to, here, key, seat) = (to.clone(), here.clone(), key.clone(), live.clone());
            std::thread::spawn(move || {
                let op = (before < CONNS_MAX).then(|| dial(&to, &here, &key));
                match op.flatten() {
                    Some(op) => carry(tcp, op),
                    None => not_sent(tcp),
                }
                seat.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(url)
}

/// 오퍼레이터에 이 접속을 맡긴다. 받겠다고 하면 그 뒤로는 날바이트다.
fn dial(to: &Operator, here: &str, key: &str) -> Option<UnixStream> {
    let token = std::fs::read_to_string(&to.token).ok()?;
    let mut op = UnixStream::connect(&to.socket).ok()?;
    op.set_read_timeout(Some(WAIT)).ok()?;
    let hello = json!({
        "type": "hello", "version": crate::daemon_client::DAEMON_PROTOCOL_VERSION,
        "token": token.trim(), "role": "local", "host": here, "key": key,
    });
    writeln!(op, "{hello}").ok()?;
    let mut line = Vec::new();
    let mut one = [0u8; 1];
    while line.len() < 4096 {
        if op.read(&mut one).ok()? == 0 {
            return None;
        }
        if one[0] == b'\n' {
            let v: Value = serde_json::from_slice(&line).ok()?;
            op.set_read_timeout(None).ok()?;
            return (v["ok"] == true).then_some(op);
        }
        line.push(one[0]);
    }
    None
}

/// 양쪽으로 옮긴다. 오퍼레이터가 소켓을 통째로 닫았으면(답이 잘렸으면) 웹뷰 접속을 RST 로 끊는다.
fn carry(tcp: TcpStream, op: UnixStream) {
    let (Ok(mut from_app), Ok(mut to_op)) = (tcp.try_clone(), op.try_clone()) else {
        return;
    };
    let (ended, closed) = std::sync::mpsc::channel::<()>();
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_app, &mut to_op);
        let _ = to_op.shutdown(Shutdown::Write);
        drop(ended);
    });
    let (mut to_app, mut from_op) = (&tcp, &op);
    let copied = std::io::copy(&mut from_op, &mut to_app).is_ok();
    // 온전히 끝났으면 오퍼레이터는 읽는 쪽을 열어 두고 기다린다 — 그때만 쓸 수 있다.
    let _ = op.set_write_timeout(Some(WAIT));
    let whole = copied && (&op).write_all(&[0]).is_ok();
    if whole {
        let _ = tcp.shutdown(Shutdown::Write);
        // 상대가 닫지 않아도 자리를 놓는다 — 이쪽의 읽기를 깨워 끝낸다.
        let _ = closed.recv_timeout(LINGER);
        let _ = op.shutdown(Shutdown::Both);
        let _ = tcp.shutdown(Shutdown::Read);
    } else {
        reset_on_close(&tcp);
        let _ = op.shutdown(Shutdown::Both);
        // 이쪽의 읽기만 깨운다. 상대에게는 아무것도 가지 않는다.
        let _ = tcp.shutdown(Shutdown::Read);
    }
    let _ = up.join();
}

fn reset_on_close(tcp: &TcpStream) {
    let l = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: fd 는 살아 있는 소켓이고, 넘기는 값과 길이는 `linger` 하나다.
    unsafe {
        libc::setsockopt(
            tcp.as_raw_fd(),
            libc::SOL_SOCKET,
            #[cfg(target_os = "macos")]
            libc::SO_LINGER_SEC,
            #[cfg(not(target_os = "macos"))]
            libc::SO_LINGER,
            (&raw const l).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        );
    }
}

/// 오퍼레이터에 닿지 못했다. 아무것도 보내지 않았다고 답한다 — 프리플라이트면 통과시켜 본 요청이 그 답을 읽게 한다.
fn not_sent(mut tcp: TcpStream) {
    let _ = tcp.set_read_timeout(Some(WAIT));
    let mut buf = Vec::new();
    let mut part = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match tcp.read(&mut part) {
            Ok(n) if n > 0 && buf.len() < HEAD_MAX => buf.extend_from_slice(&part[..n]),
            _ => return,
        }
    }
    let cors = format!("access-control-allow-origin: {ORIGIN}\r\nvary: origin\r\n");
    let (status, more) = if buf.starts_with(b"OPTIONS ") {
        let head = String::from_utf8_lossy(&buf);
        let names = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("access-control-request-headers"))
            .map_or("", |(_, v)| v.trim());
        (
            "204 No Content",
            format!(
                "access-control-allow-methods: GET, HEAD, POST, PUT, PATCH, DELETE\r\n\
                 access-control-allow-headers: {names}\r\n"
            ),
        )
    } else {
        (
            "503 Service Unavailable",
            "access-control-expose-headers: x-harkroom-not-sent\r\nx-harkroom-not-sent: 1\r\n"
                .into(),
        )
    };
    let out =
        format!("HTTP/1.1 {status}\r\n{cors}{more}content-length: 0\r\nconnection: close\r\n\r\n");
    let _ = tcp.write_all(out.as_bytes());
    let _ = tcp.shutdown(Shutdown::Write);
    // 안 읽은 본문이 남은 채 닫으면 RST 가 답을 지울 수 있다.
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = std::io::copy(&mut tcp, &mut std::io::sink());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    fn operator(name: &str) -> (PathBuf, Operator) {
        let dir = std::env::temp_dir().join(format!("hk-door-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t"), "secret\n").unwrap();
        let to = Operator {
            socket: dir.join("s"),
            token: dir.join("t"),
        };
        (dir, to)
    }

    fn ask(url: &str, method: &str) -> std::io::Result<String> {
        let here = url
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        let mut c = TcpStream::connect(here)?;
        write!(c, "{method} /k/x HTTP/1.1\r\nHost: {here}\r\nAccess-Control-Request-Headers: authorization\r\n\r\n")?;
        let mut out = String::new();
        c.read_to_string(&mut out)?;
        Ok(out)
    }

    /// 오퍼레이터가 죽어도 포트는 앱이 쥐고 있고, 요청은 보내지 않았다는 답을 받는다.
    #[test]
    fn a_dead_operator_leaves_the_port_with_the_app() {
        let (dir, to) = operator("dead");
        let url = open("https://dead.example.com", &to).unwrap();
        assert_eq!(open("https://dead.example.com", &to).unwrap(), url);
        assert_ne!(open("https://other.example.com", &to).unwrap(), url);
        let here = url
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        assert!(TcpListener::bind(here).is_err(), "포트를 놓았다");
        let out = ask(&url, "POST").unwrap();
        assert!(out.starts_with("HTTP/1.1 503 "), "{out}");
        assert!(out.contains("x-harkroom-not-sent: 1\r\n"));
        let out = ask(&url, "OPTIONS").unwrap();
        assert!(out.starts_with("HTTP/1.1 204 "), "{out}");
        assert!(out.contains("access-control-allow-headers: authorization\r\n"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 바이트를 그대로 넘기고, 답이 잘렸으면 접속을 RST 로 끊는다.
    #[test]
    fn bytes_pass_through_and_a_cut_answer_is_an_error() {
        let (dir, to) = operator("cut");
        let l = UnixListener::bind(&to.socket).unwrap();
        std::thread::spawn(move || {
            for whole in [true, false] {
                let (mut s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let v: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(v["role"], "local");
                assert_eq!(v["token"], "secret");
                assert_eq!(v["key"].as_str().unwrap().len(), 64);
                s.write_all(b"{\"type\":\"hello\",\"ok\":true}\n").unwrap();
                loop {
                    line.clear();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                }
                s.write_all(b"HTTP/1.1 200 OK\r\n\r\npart").unwrap();
                if whole {
                    s.shutdown(Shutdown::Write).unwrap();
                    let _ = std::io::copy(&mut r, &mut std::io::sink());
                }
            }
        });
        let url = listen(to).unwrap();
        assert!(ask(&url, "GET").unwrap().ends_with("part"));
        assert!(ask(&url, "GET").is_err(), "잘린 답이 온전한 답으로 끝났다");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 자리가 다 차면 끊지 않고, 보내지 않았다고 답한다 — 그래야 앱이 https 로 다시 보낸다.
    #[test]
    fn a_full_door_says_nothing_was_sent() {
        let (dir, to) = operator("full");
        let op = UnixListener::bind(&to.socket).unwrap();
        let url = listen(to).unwrap();
        let here = url
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        // 오퍼레이터가 받기만 하고 답하지 않아 자리가 모두 묶인다.
        let held: Vec<_> = (0..CONNS_MAX)
            .map(|_| (TcpStream::connect(here).unwrap(), op.accept().unwrap()))
            .collect();
        let out = ask(&url, "POST").unwrap();
        assert!(out.starts_with("HTTP/1.1 503 "), "{out}");
        assert!(out.contains("x-harkroom-not-sent: 1\r\n"));
        op.set_nonblocking(true).unwrap();
        assert!(op.accept().is_err(), "오퍼레이터로 넘어갔다");
        drop(held);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 답을 받고도 닫지 않는 접속이 자리를 붙들지 못한다.
    #[test]
    fn a_peer_that_never_closes_gives_the_seat_back() {
        let (tcp, op) = {
            let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let peer = TcpStream::connect(l.local_addr().unwrap()).unwrap();
            let (tcp, _) = l.accept().unwrap();
            let (op, mut far) = UnixStream::pair().unwrap();
            std::thread::spawn(move || {
                far.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").unwrap();
                far.shutdown(Shutdown::Write).unwrap();
                let _ = std::io::copy(&mut far, &mut std::io::sink());
            });
            // 상대는 끝까지 닫지 않는다.
            std::mem::forget(peer);
            (tcp, op)
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            carry(tcp, op);
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(LINGER * 3).is_ok(), "자리를 놓지 않았다");
    }
}
