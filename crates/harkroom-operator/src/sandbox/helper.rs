//! `box-helper` — 턴마다 하나 뜨는 도우미. 하네스의 키 격리 **밖**에서 돌며 상자를 띄운다.
//!
//! 띄운 쪽(러너)과는 표준 입출력으로, 하네스의 셸과는 소켓으로 말한다. 한 줄에 JSON 하나다.
//!
//! | 방향 | 줄 |
//! |---|---|
//! | 러너 → | 첫 줄 [`Setup`], 그 뒤 `{"id", "job": {"command", "cwd"} \| null}` 또는 `{"id", "open": true \| false}` |
//! | → 러너 | `{"ready": true}`, `{"id", "ticket"}`(이 번호의 명령을 달라), `{"id", "host": {"name", "port", "seen"}}`(여기에 이어도 되나, `net` 을 켠 턴만), `{"moved": [이름]}`, `{"partial": true}`(하위 저장소를 다 못 묶음, 턴에 한 번), `{"blocked": 까닭}`(명령 둘이 같은 까닭으로 막힘, 까닭마다 한 번) |
//! | 셸 → | `{"ticket"}` 하나. 다른 칸이 있으면 거절 |
//! | → 셸 | `{"out"}`·`{"err"}`(base64, 막힌 것이 있으면 마지막 `err` 는 [`notice`] 의 글), 끝에 `{"exit"}` 또는 `{"refused"}` |
//!
//! 러너의 입력이 닫히면 도는 상자를 죽이고, 그 상자들이 남긴 것을 치운 뒤 끝낸다([`STOP_WAIT`] 까지 기다린다).

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};

use super::gate;
use super::limits::wait_for_memory;
use super::notice::{self, Clues, Counts};
use super::place::{Place, PlaceError, books_dir};
use super::plan::Plan;
use super::run::{self, BoxError, Running, What};
use super::tickets::is_ticket_no;

/// 표를 물은 답을 기다리는 시간.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// 한 턴에서 한꺼번에 도는 상자.
const BOXES_MAX: usize = 8;
const REQUEST_MAX: u64 = 256;
/// 안내를 셸 쪽이 받기를 기다리는 시간.
const NOTICE_WAIT: Duration = Duration::from_secs(2);
/// 상자 하나가 도는 시간의 상한.
const RUN_MAX: Duration = Duration::from_secs(2 * 3600);
/// 끝낼 때 상자들의 정리를 기다리는 시간. 러너는 이보다 오래 기다린다(`box_helper.rs` 의 `STOP_WAIT`).
const STOP_WAIT: Duration = Duration::from_secs(5);

/// 러너가 정한다. 셸은 못 바꾼다.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Setup {
    pub workspace: PathBuf,
    /// 이 OS 사용자의 이름. 계정을 찾을 때의 귀띔일 뿐이다([`books_dir`]).
    pub user: String,
    pub home: PathBuf,
    /// 이 턴의 소켓. 이 사용자만 여는 폴더 안의, 아직 없는 경로여야 한다.
    pub socket: PathBuf,
    pub read_only: bool,
    pub tools: Vec<PathBuf>,
    pub env: Vec<(String, String)>,
    /// 문지기로 네트워크를 여는가. 적지 않으면 네트워크가 없다.
    #[serde(default)]
    pub net: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    ticket: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    command: String,
    cwd: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    id: u64,
    #[serde(default)]
    job: Option<Job>,
    #[serde(default)]
    open: bool,
}

type Out = Box<dyn Write + Send>;

/// 러너에게 묻고 답을 받는 길.
struct Talk {
    runner: Mutex<Out>,
    waiting: Mutex<HashMap<u64, Sender<Answer>>>,
    next: AtomicU64,
    /// 끝내는 중이다. 새 상자를 띄우지 않고, 도는 상자는 죽인다.
    stopping: AtomicBool,
}

impl Talk {
    /// `ask` 에 번호를 붙여 묻는다. 답이 없으면 `None`.
    fn ask(&self, mut ask: Value) -> Option<Answer> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        ask["id"] = id.into();
        let (tx, rx) = channel();
        lock(&self.waiting).insert(id, tx);
        let asked =
            !self.stopping.load(Ordering::SeqCst) && say(&mut *lock(&self.runner), &ask).is_ok();
        let answer = asked
            .then_some(())
            .and_then(|()| rx.recv_timeout(ANSWER_WAIT).ok());
        lock(&self.waiting).remove(&id);
        answer
    }
}

struct Helper {
    plan: Plan,
    place: Arc<Place>,
    /// 턴이 시작할 때 이미 있던, 대소문자만 다른 보호 이름.
    known: BTreeSet<String>,
    talk: Arc<Talk>,
    boxes: AtomicUsize,
    told_partial: AtomicBool,
    blocked: Mutex<Counts>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn say(to: &mut dyn Write, v: &Value) -> std::io::Result<()> {
    to.write_all(format!("{v}\n").as_bytes())?;
    to.flush()
}

/// 이 OS 사용자의 연결인가. 소켓 폴더의 권한에 더한 보조 확인이다.
fn same_user(s: &UnixStream) -> bool {
    // SAFETY: 크기를 함께 넘기는 지역 구조체에 커널이 채운다.
    unsafe {
        let mut c: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut c).cast(),
            &mut len,
        ) == 0
            && c.uid == libc::getuid()
    }
}

/// 돌아오면 도우미를 끝낸다. 준비에 실패하면 까닭의 낱말을 돌려준다.
///
/// `books` 는 장부 폴더를 찾는다. 실제로는 늘 [`books_dir`] 이다.
pub fn serve(
    input: impl Read,
    output: Out,
    books: impl Fn(&str) -> Result<PathBuf, PlaceError>,
) -> Result<(), &'static str> {
    let mut input = BufReader::new(input);
    let mut line = String::new();
    input.read_line(&mut line).map_err(|_| "bad_setup")?;
    let setup: Setup = serde_json::from_str(&line).map_err(|_| "bad_setup")?;
    let plan = Plan::new(
        &setup.workspace,
        &setup.home,
        setup.read_only,
        &setup.tools,
        &setup.env,
    )
    .map_err(|_| "bad_plan")?;
    // 작업 폴더 안에 두면 상자가 소켓을 만진다.
    if !setup.socket.is_absolute() || setup.socket.starts_with(&setup.workspace) {
        return Err("bad_setup");
    }
    let place = books(&setup.user)
        .and_then(|dir| Place::open(&setup.workspace, &dir))
        .map_err(|e| e.code())?;
    let place = Arc::new(place);
    super::guard::clean_leftovers(&place).map_err(|_| "bad_state")?;
    run::probe().map_err(|e| e.code())?;
    let listener = UnixListener::bind(&setup.socket).map_err(|_| "bad_socket")?;
    let _unlink = Unlink(setup.socket.clone());
    std::fs::set_permissions(&setup.socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|_| "bad_socket")?;
    let known = super::guard::case_variants(&setup.workspace).map_err(|_| "bad_plan")?;
    let talk = Arc::new(Talk {
        runner: Mutex::new(output),
        waiting: Mutex::default(),
        next: AtomicU64::new(1),
        stopping: AtomicBool::new(false),
    });
    let plan = if setup.net {
        let talk = talk.clone();
        plan.with_net(Arc::new(gate::Turn::new(move |h| {
            let host = json!({ "name": h.name(), "port": h.port(), "seen": h.seen() });
            talk.ask(json!({ "host": host })).is_some_and(|a| a.open)
        })))
    } else {
        plan
    };
    let h = Arc::new(Helper {
        plan,
        place,
        known,
        talk,
        boxes: AtomicUsize::new(0),
        told_partial: AtomicBool::new(false),
        blocked: Mutex::default(),
    });
    // 적지 못해도 턴은 그대로 돈다 — 기기의 표시가 「모름」이 된다([`crate::turn_mix`]).
    let _ = h.place.mark_boxed();
    say(&mut *lock(&h.talk.runner), &json!({ "ready": true })).map_err(|_| "runner_gone")?;
    {
        let h = h.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let h = h.clone();
                std::thread::spawn(move || h.connection(s));
            }
        });
    }
    for line in input.lines() {
        let Ok(line) = line else { break };
        if let Ok(a) = serde_json::from_str::<Answer>(&line)
            && let Some(tx) = lock(&h.talk.waiting).remove(&a.id)
        {
            let _ = tx.send(a);
        }
    }
    h.stop();
    Ok(())
}

struct Unlink(PathBuf);
impl Drop for Unlink {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Slot<'a>(&'a AtomicUsize);
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Helper {
    /// 도는 상자를 죽이고 정리가 끝나기를 기다린다. 못 끝낸 것은 장부에 남아 다음 도우미가 치운다.
    fn stop(&self) {
        self.talk.stopping.store(true, Ordering::SeqCst);
        // 답을 기다리는 쪽을 깨운다.
        lock(&self.talk.waiting).clear();
        let end = Instant::now() + STOP_WAIT;
        while self.boxes.load(Ordering::SeqCst) > 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = super::guard::clean_leftovers(&self.place);
        // 소켓을 받는 스레드가 이 값을 끝까지 들고 있어, 떨어지기를 기다리지 않고 놓는다. 아직 도는 상자가 있으면 프로세스가 끝날 때 풀린다.
        if self.boxes.load(Ordering::SeqCst) == 0 {
            self.place.leave();
        }
    }

    fn stopping(&self) -> bool {
        self.talk.stopping.load(Ordering::SeqCst)
    }

    fn connection(&self, mut s: UnixStream) {
        if !same_user(&s) {
            return;
        }
        let end = match self.serve_one(&s) {
            Ok(code) => json!({ "exit": code }),
            Err(why) => json!({ "refused": why }),
        };
        let _ = say(&mut s, &end);
    }

    fn serve_one(&self, s: &UnixStream) -> Result<i32, &'static str> {
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        BufReader::new(s.take(REQUEST_MAX))
            .read_line(&mut line)
            .map_err(|_| "bad_request")?;
        let ask: Ask = serde_json::from_str(&line).map_err(|_| "bad_request")?;
        if !is_ticket_no(&ask.ticket) {
            return Err("bad_ticket");
        }
        let _ = s.set_read_timeout(None);
        let slot = Slot(&self.boxes);
        if self.boxes.fetch_add(1, Ordering::SeqCst) >= BOXES_MAX {
            return Err("too_many");
        }
        // 자리를 잡은 뒤에 본다 — 끝내는 쪽은 표시를 먼저 하고 자리를 센다.
        if self.stopping() {
            return Err("stopping");
        }
        let job = self.redeem(&ask.ticket).ok_or("bad_ticket")?;
        if !wait_for_memory(|| self.stopping() || gone(s, 0)) {
            return Err("low_memory");
        }
        let code = self.run(&job, s).map_err(|e| e.code())?;
        drop(slot);
        Ok(code)
    }

    /// 번호를 명령으로 바꾼다. 장부는 오퍼레이터에 있고, 러너가 이어 준다.
    fn redeem(&self, no: &str) -> Option<Job> {
        self.talk.ask(json!({ "ticket": no }))?.job
    }

    fn run(&self, job: &Job, s: &UnixStream) -> Result<i32, BoxError> {
        let mut r = run::start(
            &self.plan,
            &self.place,
            &job.cwd,
            What::Shell(&job.command),
            &[],
        )?;
        if r.partial() && !self.told_partial.swap(true, Ordering::SeqCst) {
            let _ = say(&mut *lock(&self.talk.runner), &json!({ "partial": true }));
        }
        let (out, err) = (r.child.stdout.take(), r.child.stderr.take());
        let to = Mutex::new(s);
        let over = AtomicBool::new(false);
        let clues = Mutex::new(Clues::new(&self.plan.workspace));
        std::thread::scope(|t| {
            let watcher = t.spawn(|| watch(s, &mut r, &over, &self.talk.stopping));
            // 관은 상자가 통째로 끝나야 닫힌다(`bwrap` 도 함께 쥐고 있다).
            let pumps = [
                t.spawn(|| pump(out, "out", &to, &clues)),
                t.spawn(|| pump(err, "err", &to, &clues)),
            ];
            for p in pumps {
                let _ = p.join();
            }
            // 거두기 전에 감시를 끝낸다 — 거둔 뒤에는 그 번호가 다른 프로세스일 수 있다.
            over.store(true, Ordering::SeqCst);
            let _ = watcher.join();
        });
        let refused = r.refused();
        let code = r.wait()?;
        let clues = clues.into_inner().unwrap_or_else(|p| p.into_inner());
        let net = refused.is_some();
        let notice = notice::notice(code, &refused.unwrap_or_default(), clues, net);
        // 셸 쪽에 적는 것은 맨 뒤다 — 받지 않는 셸이 나머지를 늦추지 못한다.
        if let Some(n) = &notice {
            let twice = lock(&self.blocked).add(&n.whys);
            for why in twice {
                let _ = say(&mut *lock(&self.talk.runner), &json!({ "blocked": why }));
            }
        }
        // 못 옮겨도 다음 상자와 러너의 폴더 검사가 다시 본다.
        if let Ok(moved) =
            run::move_case_variants(&self.plan, &self.place, &self.known, &self.talk.stopping)
            && !moved.is_empty()
        {
            let _ = say(&mut *lock(&self.talk.runner), &json!({ "moved": moved }));
        }
        if let Some(n) = notice {
            tell(s, &n.text);
        }
        Ok(code)
    }
}

/// 셸 쪽에 안내를 적는다. [`NOTICE_WAIT`] 동안 받지 않으면 연결을 끊는다 — 반만 적힌 줄 뒤에 끝을 적지 않는다.
fn tell(mut s: &UnixStream, text: &str) {
    let sent = s
        .set_write_timeout(Some(NOTICE_WAIT))
        .and_then(|()| say(&mut s, &json!({ "err": STANDARD.encode(text) })));
    if sent.is_err() {
        let _ = s.shutdown(std::net::Shutdown::Both);
    }
}

/// 셸 쪽이 떠났는가. `ms` 만큼 기다려 본다.
fn gone(peer: &UnixStream, ms: i32) -> bool {
    let mut p = libc::pollfd {
        fd: peer.as_raw_fd(),
        events: libc::POLLRDHUP,
        revents: 0,
    };
    // SAFETY: 살아 있는 지역 구조체 하나를 넘긴다.
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

/// 셸 쪽이 떠나거나, 상한을 넘거나, 시한이 지나거나, 도우미가 끝내는 중이면 상자를 죽인다.
fn watch(peer: &UnixStream, running: &mut Running, over: &AtomicBool, stopping: &AtomicBool) {
    let end = Instant::now() + RUN_MAX;
    while !over.load(Ordering::SeqCst) {
        let left = gone(peer, 20);
        let cut = Instant::now() > end || stopping.load(Ordering::SeqCst);
        if left || cut || running.over().is_some() {
            running.kill();
            if cut {
                // 받지 않는 셸에 쓰느라 멈춰 있으면 정리로 넘어가지 못한다.
                let _ = peer.shutdown(std::net::Shutdown::Both);
            }
            return;
        }
    }
}

/// 받는 쪽이 떠났어도 끝까지 읽는다 — 관이 막히면 상자가 안 끝난다.
fn pump(from: Option<impl Read>, key: &'static str, to: &Mutex<&UnixStream>, clues: &Mutex<Clues>) {
    let Some(mut from) = from else { return };
    let mut buf = vec![0u8; 32 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        lock(clues).look(key, &buf[..n]);
        let _ = say(&mut *lock(to), &json!({ key: STANDARD.encode(&buf[..n]) }));
    }
}

#[cfg(test)]
#[test]
fn a_shell_that_does_not_read_cannot_hold_the_notice() {
    let (mine, theirs) = UnixStream::pair().unwrap();
    mine.set_nonblocking(true).unwrap();
    while (&mine).write(&[b' '; 4096]).is_ok() {}
    mine.set_nonblocking(false).unwrap();
    let began = Instant::now();
    tell(&mine, "x");
    assert!(began.elapsed() < NOTICE_WAIT * 3);
    // 끊겼다.
    let mut rest = Vec::new();
    (&theirs).read_to_end(&mut rest).unwrap();
}

/// `box-helper` 의 본체.
pub fn main() -> i32 {
    match serve(std::io::stdin(), Box::new(std::io::stdout()), books_dir) {
        Ok(()) => 0,
        Err(why) => {
            println!("{}", json!({ "failed": why }));
            1
        }
    }
}
