//! 상자 도우미(`harkroom-operator box-helper`)를 턴마다 하나 띄우고 지켜본다. **아직 부르는 곳이 없다.**
//!
//! - 도우미는 하네스의 키 격리 밖, 러너의 자식으로 뜬다. 환경 변수는 하나도 물려주지 않는다.
//! - 죽으면 **한 번만** 다시 띄운다([`Event::Restarted`]). 또 죽으면 [`Event::Dead`] — 부르는 쪽이 턴을 실패로 끝내고 알린다.
//!   도우미 없이 명령이 도는 길은 없다.
//! - 끝낼 때는 입력을 닫고 도우미가 정리를 마치기를 기다린다. [`STOP_WAIT`] 를 넘기면 강제로 끝낸다.
//! - 앞 도우미가 남긴 것은 새 도우미가 뜨면서 치운다. 그래서 작업 폴더 검사(`lane_guard`)보다 **먼저** 띄워야 한다.
//!
//! 주고받는 줄의 꼴은 오퍼레이터의 `sandbox/helper.rs` 에 적혀 있다.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const READY_WAIT: Duration = Duration::from_secs(15);
/// 입력을 닫은 뒤 스스로 끝나기를 기다리는 시간. 도우미가 기다리는 시간(`sandbox/helper.rs` 의 `STOP_WAIT`)보다 길다.
const STOP_WAIT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Restarted,
    Dead,
    /// 대소문자만 다른 보호 이름을 옮겼다.
    Moved(Vec<String>),
    /// 하위 저장소의 설정과 hook 을 다 묶지 못했다.
    Partial,
    /// 명령이 같은 까닭으로 두 번 막혔다. 값은 `message.notice` 의 `key` 다. 키마다 턴에 한 번뿐이다(도우미를 다시 띄워도).
    /// 옛 서버는 이 키를 거절한다 — 부르는 쪽은 줄을 못 올려도 턴을 그대로 둔다.
    Blocked(&'static str),
}

/// 도우미가 알린 까닭 → 스레드에 설 알림 줄. 모르는 까닭에는 줄을 세우지 않는다.
fn blocked_key(why: &str) -> Option<&'static str> {
    Some(match why {
        "not_opened" | "closed_host" => "box_network",
        "outside_workspace" | "read_only" => "box_files",
        "not_permitted" | "no_docker" => "box_tools",
        _ => return None,
    })
}

/// 표 번호 → `{"command", "cwd"}`. 오퍼레이터의 장부에 묻는다.
pub type Redeem = dyn Fn(&str) -> Option<Value> + Send + Sync;
pub type OnEvent = dyn Fn(Event) + Send + Sync;

struct Live {
    child: Child,
    input: Option<ChildStdin>,
}

struct Shared {
    program: PathBuf,
    setup: String,
    redeem: Box<Redeem>,
    on_event: Box<OnEvent>,
    live: Mutex<Option<Live>>,
    /// 이미 알린 [`Event::Blocked`].
    blocked: Mutex<Vec<&'static str>>,
    stopping: std::sync::atomic::AtomicBool,
}

/// 떨어지면 도우미도 끝난다.
pub struct BoxHelper {
    shared: Arc<Shared>,
    keeper: Option<std::thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

type Lines = std::sync::mpsc::Receiver<Value>;

impl Shared {
    fn stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 띄우고 준비됐다는 말까지 기다린다.
    fn launch(&self) -> Result<Lines, String> {
        let mut child = Command::new(&self.program)
            .arg("box-helper")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "spawn".to_string())?;
        let (tx, lines) = channel::<Value>();
        let out = child.stdout.take().ok_or("spawn")?;
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&line)
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        });
        let mut input = child.stdin.take().ok_or("spawn")?;
        let sent = writeln!(input, "{}", self.setup);
        let first = lines.recv_timeout(READY_WAIT);
        let why = match &first {
            Ok(v) if v["ready"] == true && sent.is_ok() => {
                let mut live = lock(&self.live);
                if !self.stopping() {
                    *live = Some(Live {
                        child,
                        input: Some(input),
                    });
                    return Ok(lines);
                }
                "stopped"
            }
            Ok(v) => v["failed"].as_str().unwrap_or("bad_reply"),
            Err(RecvTimeoutError::Timeout) => "timeout",
            Err(RecvTimeoutError::Disconnected) => "died",
        }
        .to_string();
        let _ = child.kill();
        let _ = child.wait();
        Err(why)
    }

    /// 도우미가 말을 그칠 때까지 답한다.
    fn answer(&self, lines: &Lines) {
        for v in lines {
            if let Some(no) = v["ticket"].as_str() {
                let reply = json!({ "id": v["id"], "job": (self.redeem)(no) });
                if let Some(input) = lock(&self.live).as_mut().and_then(|l| l.input.as_mut()) {
                    let _ = writeln!(input, "{reply}");
                }
            } else if let Some(names) = v["moved"].as_array() {
                let names = names
                    .iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect();
                (self.on_event)(Event::Moved(names));
            } else if v["partial"] == true {
                (self.on_event)(Event::Partial);
            } else if let Some(key) = v["blocked"].as_str().and_then(blocked_key) {
                let mut told = lock(&self.blocked);
                if !told.contains(&key) {
                    told.push(key);
                    drop(told);
                    (self.on_event)(Event::Blocked(key));
                }
            }
        }
    }

    fn reap(&self) {
        // 기다리는 동안 잠금을 쥐지 않는다 — 답하는 스레드가 같은 잠금을 쓴다.
        let live = lock(&self.live).take();
        if let Some(mut l) = live {
            drop(l.input.take());
            let end = Instant::now() + STOP_WAIT;
            while matches!(l.child.try_wait(), Ok(None)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = l.child.kill();
            let _ = l.child.wait();
        }
    }
}

impl BoxHelper {
    /// `program` 은 오퍼레이터의 실행 파일, `setup` 은 도우미의 첫 줄이다. 못 뜨면 까닭의 낱말을 돌려준다.
    pub fn start(
        program: &Path,
        setup: &Value,
        redeem: Box<Redeem>,
        on_event: Box<OnEvent>,
    ) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            program: program.to_path_buf(),
            setup: setup.to_string(),
            redeem,
            on_event,
            live: Mutex::new(None),
            blocked: Mutex::default(),
            stopping: false.into(),
        });
        let mut lines = shared.launch()?;
        let s = shared.clone();
        let keeper = std::thread::spawn(move || {
            let mut again = true;
            loop {
                s.answer(&lines);
                s.reap();
                if s.stopping() {
                    return;
                }
                match again.then(|| s.launch()) {
                    Some(Ok(l)) => {
                        again = false;
                        lines = l;
                        (s.on_event)(Event::Restarted);
                    }
                    _ if s.stopping() => return,
                    _ => return (s.on_event)(Event::Dead),
                }
            }
        });
        Ok(Self {
            shared,
            keeper: Some(keeper),
        })
    }
}

impl Drop for BoxHelper {
    fn drop(&mut self) {
        self.shared
            .stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.shared.reap();
        if let Some(k) = self.keeper.take() {
            let _ = k.join();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::Receiver;

    struct Fake(PathBuf);
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 도우미 노릇을 하는 셸 스크립트.
    fn fake(name: &str, body: &str) -> Fake {
        let dir = std::env::temp_dir().join(format!("box-helper-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("op");
        std::fs::write(&p, format!("#!/bin/sh\nread -r setup\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        Fake(dir)
    }

    fn start(f: &Fake) -> (Result<BoxHelper, String>, Receiver<Event>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let h = BoxHelper::start(
            &f.0.join("op"),
            &json!({}),
            Box::new(|no| (no == "good").then(|| json!({"command": "ls", "cwd": "/w"}))),
            Box::new(move |e| drop(lock(&tx).send(e))),
        );
        (h, rx)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_dead_helper_is_started_once_more_and_then_reported() {
        let f = fake("dies", "echo '{\"ready\":true}'; sleep 0.1");
        let (h, events) = start(&f);
        let _h = h.unwrap();
        assert_eq!(events.recv_timeout(WAIT), Ok(Event::Restarted));
        assert_eq!(events.recv_timeout(WAIT), Ok(Event::Dead));
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn tickets_are_answered_and_stopping_is_not_a_death() {
        let f = fake(
            "asks",
            r#"echo '{"ready":true}'; echo '{"id":1,"ticket":"good"}'; read -r a; echo '{"id":2,"ticket":"no"}'; read -r b
case "$a$b" in *'"id":1'*'"command":"ls"'*'"id":2'*'"job":null'*) echo '{"moved":["agents.md"]}';; esac
env | grep -q ^HOME= && echo '{"moved":["env"]}'; read -r end"#,
        );
        let (h, events) = start(&f);
        assert_eq!(
            events.recv_timeout(WAIT),
            Ok(Event::Moved(vec!["agents.md".into()]))
        );
        drop(h.unwrap());
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn each_kind_of_block_is_told_once_even_after_a_restart() {
        let f = fake(
            "blocked",
            r#"echo '{"ready":true}'
for w in not_opened closed_host no_such_host read_only outside_workspace no_docker; do echo "{\"blocked\":\"$w\"}"; done"#,
        );
        let (h, events) = start(&f);
        let _h = h.unwrap();
        for want in [
            Event::Blocked("box_network"),
            Event::Blocked("box_files"),
            Event::Blocked("box_tools"),
            Event::Restarted,
            Event::Dead,
        ] {
            assert_eq!(events.recv_timeout(WAIT), Ok(want));
        }
    }

    #[test]
    fn a_stopping_helper_gets_time_to_finish() {
        let f = fake(
            "tidies",
            r#"echo '{"ready":true}'; while read -r x; do :; done; sleep 0.5; echo done > "$(dirname "$0")/tidy""#,
        );
        let (h, _events) = start(&f);
        drop(h.unwrap());
        assert!(f.0.join("tidy").exists());
    }

    #[test]
    fn a_helper_that_cannot_start_says_why() {
        let f = fake("fails", "echo '{\"failed\":\"no_bwrap\"}'");
        assert_eq!(start(&f).0.err().as_deref(), Some("no_bwrap"));
        let f = fake("silent", "exit 0");
        assert_eq!(start(&f).0.err().as_deref(), Some("died"));
    }
}
