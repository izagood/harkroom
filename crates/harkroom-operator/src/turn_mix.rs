//! 이 기기에서 샌드박스 안의 턴과 밖의 턴이 **함께** 도는지 — 박동의 `mixedTurns` 가 된다.
//!
//! - 종류마다 마지막으로 시작한 때를 파일의 수정 시각으로 남긴다. 둘 다 [`WINDOW`] 안이면 섞인 것이다. 지금 도는 것만 보면 턴이
//!   끝날 때마다 값이 바뀐다.
//! - 안의 턴은 도우미가 **다 뜬 뒤에** 스스로 적는다(`sandbox/helper.rs`). 뜨지 못한 것은 안의 턴으로 남지 않는다.
//! - 밖의 턴은 오퍼레이터가 적는다: 러너의 자리 물음에 답할 때, 물음에 `"boxed": true` 가 없으면 밖이다. 옛 러너도 밖이다.
//! - 자리는 계정 정보에 적힌 홈이다. 커뮤니티마다 오퍼레이터가 따로 떠도 한 기기에서 같은 것을 본다. 누구의 턴인지는 적지 않는다.
//! - 알리기만 한다. 적거나 읽지 못하면 `None`(모름)이고 턴은 그대로 돈다.
//! - 샌드박스는 리눅스에만 있다. 다른 기기는 늘 「섞이지 않음」이고 파일도 쓰지 않는다.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// 지금을 적는다.
pub fn mark(path: &Path) -> io::Result<()> {
    harkroom_os::privfs::open_truncate_private(path)?.set_modified(SystemTime::now())
}

/// [`WINDOW`] 안에 적혔는가. 앞으로의 시각은 방금으로 읽는다.
fn recent(path: &Path, now: SystemTime) -> io::Result<bool> {
    match std::fs::symlink_metadata(path).and_then(|m| m.modified()) {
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

pub struct TurnMix {
    open: PathBuf,
    boxed: PathBuf,
    /// 마지막으로 적는 데 실패했다.
    lost: AtomicBool,
}

impl TurnMix {
    /// `home` 은 계정 정보의 홈, `books` 는 샌드박스의 장부 폴더다.
    pub fn new(home: &Path, books: &Path) -> Self {
        Self {
            open: home.join(".harkroom-agent").join(OPEN_FILE),
            boxed: books.join(BOXED_FILE),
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
            return Some(false);
        }
        let open = recent(&self.open, now).ok()?;
        if !open && self.lost.load(Ordering::Relaxed) {
            return None;
        }
        Some(open)
    }
}

/// 켜지 않았으면(시험) 아무것도 적지 않는다. 안쪽 `None` 은 홈을 찾지 못한 것이다 — 샌드박스도 그 홈이 없으면 뜨지 못한다.
static MIX: OnceLock<Option<TurnMix>> = OnceLock::new();

/// 프로세스에 한 번.
#[cfg(target_os = "linux")]
pub fn enable() {
    MIX.get_or_init(|| {
        let (home, books) = crate::sandbox::home_and_books()?;
        Some(TurnMix::new(&home, &books))
    });
}

#[cfg(not(target_os = "linux"))]
pub fn enable() {}

/// 러너의 물음에 답한 뒤 부른다.
pub fn note(req: &RunnerLinkRequest, res: &RunnerLinkResponse) {
    if let Some(Some(m)) = MIX.get() {
        m.note(req, res);
    }
}

/// 박동에 싣는 값. `None` 은 모름이다.
pub fn mixed_now() -> Option<bool> {
    if cfg!(not(target_os = "linux")) {
        return Some(false);
    }
    match MIX.get()? {
        Some(m) => m.mixed(SystemTime::now()),
        // 안의 턴이 있을 수 없는 기기다. 모름으로 알리면 샌드박스를 쓰지 않는 기기에도 표시가 선다.
        None => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fresh(name: &str) -> (PathBuf, TurnMix) {
        let d = std::env::temp_dir().join(format!("hk-mix-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("books")).unwrap();
        let m = TurnMix::new(&d, &d.join("books"));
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
}
