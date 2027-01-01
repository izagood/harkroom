//! 서버가 맡는 MCP 로그인의 돌아올 자리 — 브라우저가 `http://localhost:<port>/callback` 으로 가져온 코드를 받는다.
//!
//! - 이 기기 안에서만 듣는다(127.0.0.1, 되면 ::1). `/callback` 하나만 받는다.
//! - **state 가 맞는 요청만** 흐름을 끝낸다. 다른 요청은 거절하고 계속 기다린다 — 다른 페이지가 흐름을 끊거나 코드를 바꿔 넣지 못한다.
//! - 코드는 부른 화면에만 준다. 로그·오류 글·답 페이지에 적지 않는다.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 브라우저 로그인을 기다리는 한도. 서버의 흐름(10분)보다 짧다.
pub const WAIT: Duration = Duration::from_secs(8 * 60);
/// 그만두게 한 앞 흐름이 포트를 놓기를 기다리는 한도. 읽던 요청 하나(3초)까지.
const RELEASE: Duration = Duration::from_secs(4);
const MAX_HEAD: usize = 16 * 1024;

type Sockets = Arc<Vec<TcpListener>>;

/// 듣고 있는 포트. 빠지면(취소) 기다리던 쪽이 끝난다.
#[derive(Default)]
pub struct Callbacks(Mutex<HashMap<u16, Sockets>>);

impl Callbacks {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<u16, Sockets>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 듣기 시작하고 포트를 준다. slack 은 등록된 포트 하나만 받는다.
    pub fn listen(&self, provider: &str) -> Result<u16, String> {
        let want = match provider {
            "slack" => 3118,
            "jira" => 0,
            _ => return Err("unknown_provider".into()),
        };
        self.relisten(want)
    }

    /// 앞 흐름이 같은 포트를 쥐고 있으면 놓게 하고 듣는다. 기다리던 쪽이 놓기까지 잠깐 걸린다.
    fn relisten(&self, want: u16) -> Result<u16, String> {
        let until = Instant::now() + if self.cancel(want) { RELEASE } else { Duration::ZERO };
        loop {
            match self.listen_on(want) {
                Err(e) if e == "port_in_use" && Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
                r => return r,
            }
        }
    }

    fn listen_on(&self, want: u16) -> Result<u16, String> {
        let v4 = TcpListener::bind(("127.0.0.1", want)).map_err(|_| "port_in_use".to_string())?;
        let port = v4.local_addr().map_err(|e| e.to_string())?.port();
        let mut all = vec![v4];
        match TcpListener::bind(("::1", port)) {
            Ok(v6) => all.push(v6),
            // `localhost` 를 ::1 로 먼저 여는 브라우저가 남의 프로그램에 코드를 준다.
            Err(e) if e.kind() == ErrorKind::AddrInUse => return Err("port_in_use".into()),
            Err(_) => {}
        }
        for l in &all {
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        self.map().insert(port, Arc::new(all));
        Ok(port)
    }

    /// 듣고 있었으면 참.
    pub fn cancel(&self, port: u16) -> bool {
        self.map().remove(&port).is_some()
    }

    /// `state` 가 맞는 콜백을 기다려 코드를 준다. 끝나면 포트를 놓는다.
    pub fn wait(&self, port: u16, state: &str, limit: Duration) -> Result<String, String> {
        let Some(sockets) = self.map().get(&port).cloned() else {
            return Err("cancelled".into());
        };
        let until = Instant::now() + limit;
        let out = loop {
            if !self.map().get(&port).is_some_and(|s| Arc::ptr_eq(s, &sockets)) {
                return Err("cancelled".into());
            }
            if Instant::now() >= until {
                break Err("timeout".into());
            }
            let got = sockets.iter().filter_map(|l| l.accept().ok()).find_map(|(s, _)| serve(s, state));
            if let Some(r) = got {
                break r;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        self.cancel(port);
        out
    }
}

/// 요청 하나. 흐름을 끝내는 것이면 그 결과.
fn serve(mut s: TcpStream, state: &str) -> Option<Result<String, String>> {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let until = Instant::now() + Duration::from_secs(3);
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > MAX_HEAD || Instant::now() > until {
            return None;
        }
        match s.read(&mut buf) {
            Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&head);
    let r = outcome(head.lines().next().unwrap_or_default(), state);
    let (status, text) = match &r {
        Some(Ok(_)) => ("200 OK", "로그인을 받았다. 하크룸으로 돌아가면 된다.<br>Sign-in received. You can go back to Harkroom."),
        Some(Err(_)) => ("200 OK", "로그인을 마치지 못했다. 하크룸에서 다시 해 본다.<br>Sign-in did not finish. Try again in Harkroom."),
        None => ("404 Not Found", "Not found"),
    };
    let page = format!("<!doctype html><meta charset=\"utf-8\"><title>Harkroom</title><body style=\"font:16px system-ui;margin:4rem auto;max-width:28rem\"><p>{text}</p>");
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncache-control: no-store\r\nreferrer-policy: no-referrer\r\ncontent-security-policy: default-src 'none'; style-src 'unsafe-inline'\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
        page.len()
    );
    r
}

fn outcome(line: &str, state: &str) -> Option<Result<String, String>> {
    let mut parts = line.split(' ');
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return None;
    };
    let query = target.strip_prefix("/callback?")?;
    let mut got: HashMap<&str, String> = HashMap::new();
    for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
        // 같은 이름이 두 번이면 어느 것인지 고르지 않는다.
        if got.insert(k, decode(v)?).is_some() {
            return None;
        }
    }
    if state.is_empty() || got.get("state").map(String::as_str) != Some(state) {
        return None;
    }
    match got.remove("code").filter(|c| !c.is_empty()) {
        Some(c) if !got.contains_key("error") => Some(Ok(c)),
        _ => Some(Err("denied".into())),
    }
}

fn decode(v: &str) -> Option<String> {
    let mut out = Vec::with_capacity(v.len());
    let mut b = v.bytes();
    while let Some(c) = b.next() {
        out.push(match c {
            b'+' => b' ',
            b'%' => {
                let hex = |c: u8| (c as char).to_digit(16);
                (hex(b.next()?)? * 16 + hex(b.next()?)?) as u8
            }
            c => c,
        });
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nhost: localhost\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn waiting(c: &Arc<Callbacks>, port: u16, limit: Duration) -> std::thread::JoinHandle<Result<String, String>> {
        let c = Arc::clone(c);
        std::thread::spawn(move || c.wait(port, "st", limit))
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn only_the_matching_state_ends_the_flow_and_the_page_has_no_code() {
        let c = Arc::new(Callbacks::default());
        let port = c.listen_on(0).unwrap();
        let h = waiting(&c, port, LONG);
        for bad in ["/callback?code=X&state=no", "/callback?code=X", "/other?code=X&state=st", "/callback?code=X&code=Y&state=st", "/callback?error=e&state=no"] {
            assert!(get(port, bad).starts_with("HTTP/1.1 404"), "{bad}");
        }
        assert!(!h.is_finished());
        let page = get(port, "/callback?state=st&code=a%2Fb");
        assert!(page.starts_with("HTTP/1.1 200") && !page.contains("a/b") && !page.contains("a%2Fb"));
        assert_eq!(h.join().unwrap(), Ok("a/b".to_string()));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn denial_timeout_and_cancel_are_told_apart() {
        let c = Arc::new(Callbacks::default());
        let port = c.listen_on(0).unwrap();
        let h = waiting(&c, port, LONG);
        get(port, "/callback?error=access_denied&state=st");
        assert_eq!(h.join().unwrap(), Err("denied".to_string()));
        let port = c.listen_on(0).unwrap();
        assert_eq!(c.wait(port, "st", Duration::from_millis(120)), Err("timeout".to_string()));
        let port = c.listen_on(0).unwrap();
        let h = waiting(&c, port, LONG);
        std::thread::sleep(Duration::from_millis(120));
        c.cancel(port);
        assert_eq!(h.join().unwrap(), Err("cancelled".to_string()));
        assert_eq!(c.listen("wiki"), Err("unknown_provider".to_string()));
    }

    #[test]
    fn starting_again_takes_the_port_from_the_waiting_flow() {
        let c = Arc::new(Callbacks::default());
        let port = c.listen_on(0).unwrap();
        for _ in 0..5 {
            let h = waiting(&c, port, LONG);
            std::thread::sleep(Duration::from_millis(60));
            assert_eq!(c.relisten(port), Ok(port));
            assert_eq!(h.join().unwrap(), Err("cancelled".to_string()));
        }
        let h = waiting(&c, port, LONG);
        get(port, "/callback?state=st&code=new");
        assert_eq!(h.join().unwrap(), Ok("new".to_string()));
    }

    #[test]
    fn a_taken_port_is_reported() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(Callbacks::default().listen_on(port), Err("port_in_use".to_string()));
    }
}
