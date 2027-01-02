//! 문지기를 진짜 상자에서 본다. 밖의 서버는 시험이 이 기기에 띄우고, 이름을 푸는 자리만 그리로 바꾼다.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::client;
use super::gate::{TURN_SENDS, Turn, full_name};
use super::limits::Over;
use super::run::BoxError;
use super::tests::{GOOD, Room, Shared, help_with, room, sh_in};

/// 머리와 본문이 다 왔는가. 먼저 답하면 `curl` 이 나머지를 보내지 않는다.
fn whole(got: &[u8]) -> bool {
    let Some(head) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let text = String::from_utf8_lossy(&got[..head]).to_ascii_lowercase();
    let body = text
        .lines()
        .find_map(|l| l.strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    got.len() >= head + 4 + body
}

/// 받은 것을 모두 읽어 길이를 세고 `hi` 로 답하는 서버. 연결 수도 센다.
fn server() -> (SocketAddr, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    let (seen, bytes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (n, b) = (seen.clone(), bytes.clone());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            n.fetch_add(1, Ordering::SeqCst);
            let b = b.clone();
            std::thread::spawn(move || {
                let (mut buf, mut got) = ([0u8; 65536], Vec::new());
                while let Ok(k) = s.read(&mut buf) {
                    if k == 0 {
                        return;
                    }
                    b.fetch_add(k, Ordering::SeqCst);
                    got.extend_from_slice(&buf[..k]);
                    if whole(&got) {
                        got.clear();
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nhi\n",
                        );
                    }
                }
            });
        }
    });
    (at, seen, bytes)
}

fn run(r: &Room, turn: &Arc<Turn>, c: &str) -> Result<(i32, String), BoxError> {
    sh_in(&r.plan().with_net(turn.clone()), &r.place(), &r.ws, c)
}

#[test]
fn a_place_is_asked_about_every_time_before_its_name_is_looked_up() {
    let Some(r) = room() else { return };
    let (at, conns, _) = server();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let looked = Arc::new(Mutex::new(Vec::new()));
    let (a, l) = (asked.clone(), looked.clone());
    let turn = Arc::new(
        Turn::new(move |h| {
            a.lock().unwrap().push(format!("{}:{}", h.name(), h.port()));
            h.name() == "yes.example.com"
        })
        .finding(move |h| {
            l.lock().unwrap().push(h.name().to_owned());
            Ok(vec![at])
        }),
    );
    let (_, out) = run(
        &r,
        &turn,
        "get() { curl -s -o - -w '%{http_code} %{http_connect}\\n' \"$@\"; }
         get http://yes.example.com/a; get http://yes.example.com/a
         get -p http://yes.example.com:81/b
         get http://no.example.com/; get -p http://no.example.com/
         get http://10.0.0.1/; get http://router.lan/; get http://169.254.169.254/
         (: </dev/tcp/1.1.1.1/443) 2>/dev/null && echo AROUND; true",
    )
    .unwrap();
    let hit = "hi\n200 000\n";
    assert!(
        out.starts_with(&format!("{hit}{hit}hi\n200 200\n")),
        "{out}"
    );
    assert_eq!(out.matches("not_opened\n403 000").count(), 1, "{out}");
    assert_eq!(out.matches("000 403").count(), 1, "{out}");
    assert_eq!(out.matches("closed_host\n403 000").count(), 3, "{out}");
    assert!(!out.contains("AROUND"), "{out}");
    let yes = "yes.example.com:80";
    let no = "no.example.com:80";
    assert_eq!(
        *asked.lock().unwrap(),
        [yes, yes, "yes.example.com:81", no, no],
        "내부 이름과 주소는 묻지도 않는다"
    );
    assert_eq!(*looked.lock().unwrap(), ["yes.example.com"; 3]);
    assert_eq!(conns.load(Ordering::SeqCst), 3);
}

#[test]
fn a_name_is_looked_up_in_full() {
    assert_eq!(full_name("a.example.com"), "a.example.com.");
    for ip in ["1.1.1.1", "2606:4700::1111"] {
        assert_eq!(full_name(ip), ip);
    }
}

#[test]
fn a_name_that_leads_inside_is_not_connected() {
    let Some(r) = room() else { return };
    let (at, conns, _) = server();
    let turn = Arc::new(Turn::new(|_| true).finding(move |_| super::routes::open_only(vec![at])));
    let (_, out) = run(&r, &turn, "curl -s http://inside.example.com/").unwrap();
    assert!(out.contains("closed_host"), "{out}");
    assert_eq!(conns.load(Ordering::SeqCst), 0);
}

#[test]
fn what_all_boxes_of_a_turn_send_is_added_up_and_the_command_ends() {
    let Some(r) = room() else { return };
    let (at, _, bytes) = server();
    let turn = Arc::new(Turn::new(|_| true).finding(move |_| Ok(vec![at])));
    let send = "head -c 600000 /dev/zero | curl -s -p --data-binary @- http://a.example.com/";
    let (code, out) = run(&r, &turn, send).unwrap();
    assert_eq!((code, out.as_str()), (0, "hi\n"));
    // 둘째 상자에서 넘는다. 연결이 끊긴 뒤에도 남는 명령이 함께 끝나야 한다.
    let began = Instant::now();
    let mut b = super::run::start(
        &r.plan().with_net(turn.clone()),
        &r.place(),
        &r.ws,
        super::run::What::Shell(&format!("{send}; sleep 60")),
        &[],
    )
    .unwrap();
    while b.over().is_none() && began.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(b.over(), Some(Over::Sent));
    b.kill();
    assert!(matches!(b.wait(), Err(BoxError::Over(Over::Sent))));
    assert!(began.elapsed() < Duration::from_secs(20));
    let sent = bytes.load(Ordering::SeqCst) as u64;
    assert!((600_000..=TURN_SENDS.0.get()).contains(&sent), "{sent}");
}

#[test]
fn servers_inside_the_box_are_reached_directly() {
    let Some(r) = room() else { return };
    let turn = Arc::new(Turn::new(|_| false));
    let (_, out) = run(
        &r,
        &turn,
        "/usr/bin/python3 -m http.server 8000 --bind 127.0.0.1 >/dev/null 2>&1 & \
         for i in $(seq 50); do curl -s -o /dev/null -w '%{http_code}' http://localhost:8000/ && break; sleep 0.1; done",
    )
    .unwrap();
    assert!(out.ends_with("200"), "{out}");
}

#[test]
fn a_box_without_a_gate_has_no_trace_of_one() {
    let Some(r) = room() else { return };
    let (_, out) = sh_in(
        &r.plan(),
        &r.place(),
        &r.ws,
        "env | grep -i proxy; (: </dev/tcp/127.0.0.1/3128) 2>/dev/null && echo OPEN; true",
    )
    .unwrap();
    assert_eq!(out, "");
}

#[test]
fn the_helper_asks_the_runner_and_only_when_the_turn_has_a_network() {
    let get = |n: &str| format!("curl -s -m 30 http://{n}/;");
    let c = get("yes.invalid") + &get("no.invalid") + "echo end";
    for (open, want) in [
        (Some("yes.invalid"), "no_such_host|not_opened|end"),
        (None, "end"),
    ] {
        let Some(r) = room() else { return };
        let h = help_with(&r, &c, open);
        let (mut out, mut err) = (Shared::default(), Shared::default());
        assert_eq!(client::run(GOOD, &h.socket, &mut out, &mut err), 0);
        let text = out.text().replace("harkroom sandbox: ", "");
        assert_eq!(text.trim_end().replace('\n', "|"), want);
        h.input.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(h.done.join().unwrap(), Ok(()));
    }
}

/// 진짜 인터넷으로 본다. CI 에서는 돌리지 않는다.
#[test]
#[ignore = "인터넷이 있어야 한다"]
fn real_tools_go_through() {
    let Some(r) = room() else { return };
    let turn = Arc::new(Turn::new(|h| {
        eprintln!("asked {}:{} {:?}", h.name(), h.port(), h.seen());
        true
    }));
    let c = std::env::var("BOX_TRY").unwrap();
    let out = run(&r, &turn, &c);
    eprintln!("{out:?}\n{turn:?}");
}
