use super::*;
use std::io::{BufRead, BufReader};
use std::sync::atomic::AtomicU32;
use std::thread;
use std::time::Instant;

fn name(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "harkroom-os-test-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    )
}

#[test]
fn echo_roundtrip_and_both_sides_verify() {
    let n = name("echo");
    let l = Listener::bind(&n).unwrap();
    let srv = thread::spawn(move || {
        let s = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        (&s).write_all(line.as_bytes()).unwrap();
    });
    let mut c = Stream::connect(&n).unwrap();
    c.write_all(b"hello\n").unwrap();
    let mut got = String::new();
    BufReader::new(&c).read_line(&mut got).unwrap();
    assert_eq!(got, "hello\n");
    srv.join().unwrap();
}

#[test]
fn second_bind_of_same_name_fails() {
    let n = name("dup");
    let _l = Listener::bind(&n).unwrap();
    assert!(Listener::bind(&n).is_err());
}

#[test]
fn connect_to_missing_pipe_is_not_found() {
    let e = Stream::connect(&name("missing")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
}

#[test]
fn bad_names_rejected() {
    for n in ["", "a\\b", "a/b", "a\0b"] {
        assert!(pipe_path(n).is_err(), "{n:?}");
    }
}

#[test]
fn read_timeout_is_would_block_and_later_data_still_arrives() {
    let n = name("to");
    let l = Listener::bind(&n).unwrap();
    let srv = thread::spawn(move || {
        let s = l.accept().unwrap();
        thread::sleep(Duration::from_millis(400));
        (&s).write_all(b"late").unwrap();
        thread::sleep(Duration::from_millis(400));
    });
    let c = Stream::connect(&n).unwrap();
    assert!(c.set_read_timeout(Some(Duration::ZERO)).is_err());
    c.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut buf = [0u8; 8];
    let t = Instant::now();
    let e = (&c).read(&mut buf).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
    assert!(t.elapsed() < Duration::from_millis(350));
    c.set_read_timeout(None).unwrap();
    let k = (&c).read(&mut buf).unwrap();
    assert_eq!(&buf[..k], b"late");
    srv.join().unwrap();
}

#[test]
fn shutdown_from_other_thread_wakes_blocked_reader() {
    let n = name("sd");
    let l = Listener::bind(&n).unwrap();
    let _c = Stream::connect(&n).unwrap();
    let s = l.accept().unwrap();
    let s2 = s.try_clone().unwrap();
    let reader = thread::spawn(move || {
        let mut buf = [0u8; 4];
        (&s2).read(&mut buf)
    });
    thread::sleep(Duration::from_millis(200));
    s.shutdown(Shutdown::Both).unwrap();
    assert_eq!(reader.join().unwrap().unwrap(), 0);
    assert_eq!(
        (&s).write(b"x").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[test]
fn clone_reads_and_writes_in_parallel_without_deadlock() {
    let n = name("dup-rw");
    let l = Listener::bind(&n).unwrap();
    let c = Stream::connect(&n).unwrap();
    let s = l.accept().unwrap();
    // 서버가 막힌 읽기를 걸어 둔 채 같은 연결로 쓴다 — 동기 pipe 였다면 여기서 멈춘다.
    let sr = s.try_clone().unwrap();
    let reader = thread::spawn(move || {
        let mut buf = [0u8; 2];
        (&sr).read_exact(&mut buf).map(|_| buf)
    });
    thread::sleep(Duration::from_millis(100));
    (&s).write_all(b"to").unwrap();
    let mut buf = [0u8; 2];
    (&c).read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"to");
    (&c).write_all(b"ok").unwrap();
    assert_eq!(&reader.join().unwrap().unwrap(), b"ok");
}

#[test]
fn peer_close_is_eof_for_reader() {
    let n = name("eof");
    let l = Listener::bind(&n).unwrap();
    let c = Stream::connect(&n).unwrap();
    let s = l.accept().unwrap();
    drop(c);
    let mut buf = [0u8; 4];
    assert_eq!((&s).read(&mut buf).unwrap(), 0);
}
