//! 이 기기에서 샌드박스 안의 턴과 밖의 턴이 **함께** 도는지 — 박동의 `mixedTurns` 가 된다.
//!
//! - 종류마다 마지막으로 시작한 때를 파일의 수정 시각으로 남긴다. 둘 다 [`WINDOW`] 안이면 섞인 것이다. 지금 도는 것만 보면 턴이
//!   끝날 때마다 값이 바뀐다.
//! - 안의 턴은 도우미가 **다 뜬 뒤에** 스스로 적는다(`sandbox/helper.rs`). 뜨지 못한 것은 안의 턴으로 남지 않는다.
//! - 밖의 턴은 오퍼레이터가 적는다: 러너의 자리 물음에 답할 때, 물음에 `"boxed": true` 가 없으면 밖이다. 옛 러너도 밖이다.
//! - 자리는 계정 정보에 적힌 홈이다. 찾지 못하면 박동마다 다시 찾는다. 커뮤니티마다 오퍼레이터가 따로 떠도 한 기기에서 같은 것을 본다. 누구의 턴인지는 적지 않는다.
//! - 알리기만 한다. 적거나 읽지 못하면 `None`(모름)이고 턴은 그대로 돈다.
//! - 샌드박스는 리눅스에만 있다. 다른 기기는 늘 「섞이지 않음」이고 파일도 쓰지 않는다.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use harkroom_proto::p1::{RunnerLinkRequest, RunnerLinkResponse};
use serde_json::Value;

use crate::provider_lane_mount::TURN_POOL_PATH;
use crate::turn_slots::{BG_KEY, TURN_SLOTS_PATH};

pub const WINDOW: Duration = Duration::from_secs(24 * 3600);
/// 장부 폴더 안의 파일 — 도우미가 적는다.
pub const BOXED_FILE: &str = "last-boxed";
/// `~/.harkroom-agent` 안의 파일.
const OPEN_FILE: &str = "last-open-turn";

/// 표시 파일을 쓸 수 있게 연다. 보통 파일이 아니면 오류다 — 링크를 따라가지 않고, 여는 데서 기다리지 않는다.
fn open_mark(path: &Path, create: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(create).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = o.open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(f)
}

/// 지금을 적는다.
pub fn mark(path: &Path) -> io::Result<()> {
    open_mark(path, true)?.set_modified(SystemTime::now())
}

/// [`WINDOW`] 안에 적혔는가. 앞으로의 시각은 방금으로 읽는다. 적을 수 없는 자리면 오류다 — 적지 못한 턴이 있을 수 있다.
fn recent(path: &Path, now: SystemTime) -> io::Result<bool> {
    match open_mark(path, false).and_then(|f| f.metadata()?.modified()) {
        Ok(at) => Ok(now.duration_since(at).is_ok_and(|d| d < WINDOW) || at > now),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// 러너가 샌드박스 밖의 턴을 시작하는 물음과, 시작해도 된다는 답인가.
fn starts_open_turn(req: &RunnerLinkRequest, res: &RunnerLinkResponse) -> bool {
    let RunnerLinkRequest::HttpForward {
        method, path, body, ..
    } = req
    else {
        return false;
    };
    let path = path.split('?').next().unwrap_or_default();
    if method != "POST" || (path != TURN_SLOTS_PATH && path != TURN_POOL_PATH) {
        return false;
    }
    if !matches!(res, RunnerLinkResponse::HttpResponse { status: 200, .. }) {
        return false;
    }
    let body: Value = body
        .as_deref()
        .and_then(|b| serde_json::from_str(b).ok())
        .unwrap_or_default();
    // 백그라운드 회차의 자리는 일감이 없어도 잡는다 — 턴이 아니다.
    body["boxed"] != true && body["key"] != BG_KEY
}

/// 표시를 두는 곳.
pub struct Homes {
    pub home: PathBuf,
    /// 샌드박스의 장부 폴더.
    pub books: PathBuf,
    /// 계정 정보에서 찾았다. 아니면 도우미는 다른 홈을 볼 수 있다.
    pub sure: bool,
}

pub struct TurnMix {
    open: PathBuf,
    boxed: PathBuf,
    /// [`Homes::sure`] 가 아니면 장부 폴더가 있을 때만 믿는다.
    sure: bool,
    /// 마지막으로 적는 데 실패했다.
    lost: AtomicBool,
}

impl TurnMix {
    pub fn new(at: Homes) -> Self {
        Self {
            open: at.home.join(".harkroom-agent").join(OPEN_FILE),
            boxed: at.books.join(BOXED_FILE),
            sure: at.sure,
            lost: AtomicBool::new(false),
        }
    }

    fn note(&self, req: &RunnerLinkRequest, res: &RunnerLinkResponse) {
        if !starts_open_turn(req, res) {
            return;
        }
        let made = self.open.parent().map_or(Ok(()), std::fs::create_dir_all);
        let failed = made.and_then(|()| mark(&self.open)).is_err();
        if failed && !self.lost.swap(true, Ordering::Relaxed) {
            eprintln!("샌드박스 밖에서 시작한 턴을 적지 못했다 — 기기의 표시는 「모름」이 된다");
        } else if !failed {
            self.lost.store(false, Ordering::Relaxed);
        }
    }

    fn mixed(&self, now: SystemTime) -> Option<bool> {
        let boxed = recent(&self.boxed, now).ok()?;
        // 안의 턴이 없으면 밖의 턴을 못 적었어도 섞이지 않았다.
        if !boxed {
            let known = self.sure || self.boxed.parent().is_some_and(Path::is_dir);
            return known.then_some(false);
        }
        let open = recent(&self.open, now).ok()?;
        if !open && self.lost.load(Ordering::Relaxed) {
            return None;
        }
        Some(open)
    }
}

/// 이 프로세스의 표시. 계정 정보에서 홈을 찾을 때까지 다시 찾는다.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Here {
    on: bool,
    mix: Option<TurnMix>,
    /// 적을 자리를 찾기 전에 밖에서 시작한 턴이 있다.
    missed: bool,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Here {
    fn seeking(&self) -> bool {
        self.on && self.mix.as_ref().is_none_or(|m| !m.sure)
    }

    fn put(&mut self, at: Homes) {
        // 찾는 사이 다른 쪽이 먼저 넣었다.
        if !self.seeking() {
            return;
        }
        let found = TurnMix::new(at);
        if self.mix.as_ref().is_some_and(|m| m.open == found.open) {
            self.mix.as_mut().expect("방금 봤다").sure = found.sure;
            return;
        }
        // 그동안 밖에서 시작한 턴은 이 자리에 없다.
        found.lost.store(true, Ordering::Relaxed);
        self.mix = Some(found);
    }

    fn note(&mut self, req: &RunnerLinkRequest, res: &RunnerLinkResponse) {
        match &self.mix {
            Some(m) => m.note(req, res),
            None => self.missed |= starts_open_turn(req, res),
        }
    }

    fn mixed(&self, now: SystemTime) -> Option<bool> {
        match &self.mix {
            Some(m) => m.mixed(now),
            // 홈이 없으면 샌드박스도 뜨지 못한다. 모름으로 알리면 샌드박스를 쓰지 않는 기기에도 표시가 선다.
            None => self.on.then_some(false),
        }
    }
}

fn lock(here: &Mutex<Here>) -> MutexGuard<'_, Here> {
    here.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 아직 찾지 못했으면 찾아 넣고, 잠근 채 돌려준다. 찾는 동안은 잠그지 않는다 — 계정을 묻는 데 오래 걸리는 기기가 있다.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn look(here: &Mutex<Here>, find: impl Fn() -> Option<Homes>) -> MutexGuard<'_, Here> {
    let found = if lock(here).seeking() { find() } else { None };
    let mut h = lock(here);
    if let Some(at) = found {
        h.put(at);
    }
    h
}

/// 켜지 않았으면(시험) 아무것도 적지 않는다.
static HERE: Mutex<Here> = Mutex::new(Here {
    on: false,
    mix: None,
    missed: false,
});

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn start(here: &Mutex<Here>, find: impl Fn() -> Option<Homes>) {
    lock(here).on = true;
    let h = look(here, find);
    if let (Some(m), false) = (&h.mix, h.missed) {
        // 이 프로세스가 놓친 턴은 아직 없다.
        m.lost.store(false, Ordering::Relaxed);
    }
}

/// 프로세스에 한 번.
#[cfg(target_os = "linux")]
pub fn enable() {
    start(&HERE, crate::sandbox::home_and_books);
}

#[cfg(not(target_os = "linux"))]
pub fn enable() {}

/// 러너의 물음에 답한 뒤 부른다.
pub fn note(req: &RunnerLinkRequest, res: &RunnerLinkResponse) {
    lock(&HERE).note(req, res);
}

/// 박동에 싣는 값. `None` 은 모름이다.
#[cfg(target_os = "linux")]
pub fn mixed_now() -> Option<bool> {
    look(&HERE, crate::sandbox::home_and_books).mixed(SystemTime::now())
}

#[cfg(not(target_os = "linux"))]
pub fn mixed_now() -> Option<bool> {
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(d: &Path, sure: bool) -> Homes {
        Homes {
            home: d.to_path_buf(),
            books: d.join("books"),
            sure,
        }
    }

    fn fresh(name: &str) -> (PathBuf, TurnMix) {
        let d = std::env::temp_dir().join(format!("hk-mix-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("books")).unwrap();
        let m = TurnMix::new(at(&d, true));
        (d, m)
    }

    fn ask(path: &str, body: Value) -> RunnerLinkRequest {
        RunnerLinkRequest::HttpForward {
            id: "q".into(),
            method: "POST".into(),
            path: path.into(),
            body: Some(body.to_string()),
            body_base64: None,
            content_type: None,
        }
    }

    fn reply(status: u16) -> RunnerLinkResponse {
        RunnerLinkResponse::HttpResponse {
            id: "q".into(),
            status,
            body: String::new(),
        }
    }

    #[test]
    fn mixed_only_when_both_kinds_started_within_the_window() {
        let (d, m) = fresh("both");
        let now = SystemTime::now();
        assert_eq!(m.mixed(now), Some(false));
        m.note(&ask(TURN_SLOTS_PATH, json!({"key": "a"})), &reply(200));
        assert_eq!(m.mixed(now), Some(false));
        mark(&m.boxed).unwrap();
        assert_eq!(m.mixed(SystemTime::now()), Some(true));
        // 앞으로의 시각으로 적혀 있어도 섞인 것이다.
        assert_eq!(m.mixed(now - Duration::from_secs(60)), Some(true));
        assert_eq!(
            m.mixed(SystemTime::now() + WINDOW + Duration::from_secs(1)),
            Some(false)
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_granted_turns_outside_the_box_are_noted() {
        for (path, body, status, noted) in [
            (TURN_SLOTS_PATH, json!({"key": "a"}), 200, true),
            (TURN_POOL_PATH, json!({"key": "a"}), 200, true),
            (
                TURN_SLOTS_PATH,
                json!({"key": "a", "boxed": false}),
                200,
                true,
            ),
            (
                TURN_SLOTS_PATH,
                json!({"key": "a", "boxed": "yes"}),
                200,
                true,
            ),
            (
                TURN_SLOTS_PATH,
                json!({"key": "a", "boxed": true}),
                200,
                false,
            ),
            (TURN_SLOTS_PATH, json!({"key": BG_KEY}), 200, false),
            (TURN_SLOTS_PATH, json!({"key": "a"}), 409, false),
            ("/agent/turn-slots/release", json!({"key": "a"}), 200, false),
        ] {
            let (d, m) = fresh("which");
            m.note(&ask(path, body.clone()), &reply(status));
            assert_eq!(m.open.exists(), noted, "{path} {body} {status}");
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_turn_that_could_not_be_noted_makes_it_unknown() {
        let (d, m) = fresh("lost");
        // 폴더가 있을 자리에 파일이 있다.
        std::fs::write(d.join(".harkroom-agent"), b"").unwrap();
        m.note(&ask(TURN_SLOTS_PATH, json!({"key": "a"})), &reply(200));
        assert_eq!(m.mixed(SystemTime::now()), Some(false));
        mark(&m.boxed).unwrap();
        assert_eq!(m.mixed(SystemTime::now()), None);
        std::fs::remove_file(d.join(".harkroom-agent")).unwrap();
        m.note(&ask(TURN_SLOTS_PATH, json!({"key": "a"})), &reply(200));
        assert_eq!(m.mixed(SystemTime::now()), Some(true));
        let _ = std::fs::remove_dir_all(d);
    }

    /// 표시 자리에 보통 파일이 아닌 것이 있으면 건드리지도 기다리지도 않고 「모름」이 된다.
    #[cfg(unix)]
    #[test]
    fn only_a_plain_file_is_a_mark() {
        use std::os::unix::ffi::OsStrExt;
        let (d, m) = fresh("plain");
        let other = d.join("other");
        std::fs::write(&other, "mine").unwrap();
        let put: [&dyn Fn(); 3] = [
            &|| std::os::unix::fs::symlink(&other, &m.boxed).unwrap(),
            &|| {
                let p = std::ffi::CString::new(m.boxed.as_os_str().as_bytes()).unwrap();
                // SAFETY: NUL 로 끝나는 경로다.
                assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
            },
            &|| std::fs::create_dir(&m.boxed).unwrap(),
        ];
        for (i, put) in put.iter().enumerate() {
            put();
            let (tx, rx) = std::sync::mpsc::channel();
            let path = m.boxed.clone();
            std::thread::spawn(move || tx.send(mark(&path).is_err()));
            let refused = rx.recv_timeout(Duration::from_secs(5));
            assert_eq!(refused, Ok(true), "{i}");
            assert_eq!(m.mixed(SystemTime::now()), None, "{i}");
            let _ = std::fs::remove_file(&m.boxed);
            let _ = std::fs::remove_dir(&m.boxed);
        }
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        mark(&m.boxed).unwrap();
        assert_eq!(m.mixed(SystemTime::now()), Some(false));
        let _ = std::fs::remove_dir_all(d);
    }

    /// 홈은 찾을 때까지 다시 찾는다. 그 전의 일은 모르는 것으로 둔다.
    #[test]
    fn the_home_is_looked_up_again_until_the_account_has_one() {
        let now = SystemTime::now;
        let (a, _) = fresh("env");
        let (b, real) = fresh("account");
        std::fs::remove_dir(a.join("books")).unwrap();
        mark(&real.boxed).unwrap();
        let here = Mutex::new(Here {
            on: true,
            mix: None,
            missed: false,
        });
        assert_eq!(look(&here, || None).mixed(now()), Some(false));
        // `HOME` 으로 찾았고 거기에 장부가 없다 — 도우미는 다른 홈을 보고 있을 수 있다.
        assert_eq!(look(&here, || Some(at(&a, false))).mixed(now()), None);
        std::fs::create_dir(a.join("books")).unwrap();
        assert_eq!(look(&here, || None).mixed(now()), Some(false));
        let h = look(&here, || Some(at(&b, true)));
        assert_eq!(h.mixed(now()), None, "앞서 시작한 밖의 턴을 모른다");
        let m = h.mix.as_ref().unwrap();
        m.note(&ask(TURN_SLOTS_PATH, json!({"key": "a"})), &reply(200));
        assert_eq!(h.mixed(now()), Some(true));
        drop(h);
        drop(look(&here, || panic!("찾은 뒤에는 묻지 않는다")));
        for d in [a, b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// 홈을 찾는 데 오래 걸려도, 그사이 턴의 물음에 답하는 쪽은 기다리지 않는다.
    #[test]
    fn a_slow_lookup_does_not_hold_up_a_turn() {
        let (d, _) = fresh("slow");
        let here = Mutex::new(Here {
            on: true,
            mix: None,
            missed: false,
        });
        let (asked, asking) = std::sync::mpsc::channel();
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        let answered = Mutex::new(answered);
        let free = std::thread::scope(|s| {
            s.spawn(|| {
                drop(look(&here, || {
                    asked.send(()).unwrap();
                    let _ = answered.lock().unwrap().recv();
                    Some(at(&d, true))
                }));
            });
            asking.recv().unwrap();
            let free = here.try_lock().is_ok();
            answer.send(()).unwrap();
            free
        });
        assert!(free, "찾는 동안 잠겨 있다");
        assert!(!lock(&here).seeking());
        // 늦게 온 답은 먼저 찾은 것을 바꾸지 않는다.
        lock(&here).put(at(&d.join("late"), false));
        assert!(!lock(&here).seeking());
        let _ = std::fs::remove_dir_all(d);
    }

    /// 처음 찾는 동안 시작한 턴은 적지 못했으니 모름이다. 그런 턴이 없으면 섞이지 않음이다.
    #[test]
    fn a_turn_started_during_the_first_lookup_is_not_forgotten() {
        for (turn, want) in [(true, None), (false, Some(false))] {
            let (d, m) = fresh("first");
            mark(&m.boxed).unwrap();
            let here = Mutex::new(Here {
                on: false,
                mix: None,
                missed: false,
            });
            start(&here, || {
                if turn {
                    let req = ask(TURN_SLOTS_PATH, json!({"key": "a"}));
                    lock(&here).note(&req, &reply(200));
                }
                Some(at(&d, true))
            });
            assert_eq!(lock(&here).mixed(SystemTime::now()), want);
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
