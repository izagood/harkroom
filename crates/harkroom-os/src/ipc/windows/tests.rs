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
fn pair_is_connected_both_ways() {
    let (a, b) = Stream::pair().unwrap();
    (&a).write_all(b"ping\n").unwrap();
    let mut got = String::new();
    BufReader::new(&b).read_line(&mut got).unwrap();
    assert_eq!(got, "ping\n");
    (&b).write_all(b"pong\n").unwrap();
    got.clear();
    BufReader::new(&a).read_line(&mut got).unwrap();
    assert_eq!(got, "pong\n");
    drop(b);
    let mut buf = [0u8; 1];
    assert_eq!((&a).read(&mut buf).unwrap(), 0);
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

/// W2a-3 왕복: 뿌리 → 이름 파일 → `connect_operator` → pipe. 오퍼레이터가 다시 떠 접미사가 바뀌어도 접속마다 이름 파일을
/// 다시 읽어 새 pipe 에 붙고, 이름 파일이 없거나 남의 앞부분이면 「오퍼레이터 없음」(NotFound)이다.
#[test]
fn connect_operator_follows_name_file_across_restart() {
    use harkroom_roots::{
        COMMUNITY_ROOT_HASH_LENGTH, PIPE_NAMESPACE, daemon_endpoint_paths,
        pipe_name_prefix_for_root,
    };
    let base = std::env::temp_dir().join(format!("hk-os-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join(&"0123456789abcdef"[..COMMUNITY_ROOT_HASH_LENGTH]);
    let root = root.to_string_lossy().into_owned();
    let paths = daemon_endpoint_paths(&root);
    std::fs::create_dir_all(&paths.dir).unwrap();
    let sid = crate::privfs::current_user_sid_string().unwrap();
    let prefix = pipe_name_prefix_for_root(&sid, &root).unwrap();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;

    // 이름 파일이 아직 없으면 오퍼레이터 없음.
    assert_eq!(
        crate::ipc::connect_operator(&root).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    let serve_once = |suffix: u64| {
        let n = format!("{prefix}-{suffix:016x}");
        let l = Listener::bind(&n).unwrap();
        std::fs::write(&paths.pipe_name_path, format!("{PIPE_NAMESPACE}{n}\n")).unwrap();
        let h = thread::spawn(move || {
            let s = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            (&s).write_all(line.as_bytes()).unwrap();
            // 접속이 끝날 때까지 l 을 쥐고 있다가 같이 놓는다(= 오퍼레이터가 내려감).
            let mut rest = Vec::new();
            let _ = r.read_to_end(&mut rest);
            drop(l);
        });
        (n, h)
    };
    let ask = |msg: &str| {
        let mut c = crate::ipc::connect_operator(&root).unwrap();
        c.write_all(msg.as_bytes()).unwrap();
        let mut got = String::new();
        BufReader::new(&c).read_line(&mut got).unwrap();
        drop(c);
        got
    };

    // 첫 오퍼레이터.
    let (first, h1) = serve_once(nanos);
    assert_eq!(ask("one\n"), "one\n");
    h1.join().unwrap();
    // 다시 뜬 오퍼레이터 — 접미사가 다르다. 같은 뿌리로 새 pipe 에 붙는다.
    let (second, h2) = serve_once(nanos.wrapping_add(1));
    assert_ne!(first, second);
    assert_eq!(ask("two\n"), "two\n");
    h2.join().unwrap();
    // 옛 이름은 이제 없다.
    assert_eq!(
        Stream::connect(&first).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    // 남의 앞부분(다른 커뮤니티 해시)이 적힌 이름 파일은 받지 않는다 — 접속을 시도하지도 않는다.
    let foreign = format!(
        "{PIPE_NAMESPACE}harkroom-op-00000000-ffffffff-{:016x}\n",
        nanos
    );
    std::fs::write(&paths.pipe_name_path, foreign).unwrap();
    assert_eq!(
        crate::ipc::connect_operator(&root).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let _ = std::fs::remove_dir_all(&base);
}
