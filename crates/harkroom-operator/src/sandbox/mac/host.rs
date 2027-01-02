//! 도우미([`crate::sandbox::helper`])가 맥의 상자를 부르는 자리.

use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use serde_json::Value;

use super::keeper::Keeper;
pub use super::limits::wait_for_memory;
use super::run::{self, Plan};
pub use super::run::{BoxError, Running};
use super::seat::clean_leftovers;
use crate::sandbox::helper::{Seen, Setup};

/// 상대가 떠났을 때 `poll` 이 알리는 것. 맥은 청하지 않으면 알리지 않는다.
pub const GONE: libc::c_short = libc::POLLHUP;

/// 상자의 폴더를 둘 곳이 이 사용자만의 것이 아니다.
#[derive(Debug)]
pub struct BooksError;

impl BooksError {
    pub fn code(&self) -> &'static str {
        "books_not_private"
    }
}

/// 상자의 폴더를 두는 곳. 맥이 사용자마다 따로 주는 임시 폴더다.
pub fn books_dir(_user: &str) -> Result<PathBuf, BooksError> {
    let dir = std::fs::canonicalize(std::env::temp_dir()).map_err(|_| BooksError)?;
    let meta = std::fs::symlink_metadata(&dir).map_err(|_| BooksError)?;
    // SAFETY: 실패가 없는 부름이다.
    let mine = meta.uid() == unsafe { libc::getuid() } && meta.mode() & 0o077 == 0;
    mine.then_some(dir).ok_or(BooksError)
}

pub struct Host {
    plan: Plan,
    keeper: Mutex<Keeper>,
}

impl Host {
    /// 이 기기에서 상자가 막을 것을 모두 막는지까지 본다([`super::check`]). 하나라도 아니면 까닭의 낱말.
    pub fn open(
        setup: &Setup,
        books: impl Fn(&str) -> Result<PathBuf, BooksError>,
    ) -> Result<Self, &'static str> {
        let mut plan = Plan::new(
            &setup.workspace,
            &setup.home,
            setup.read_only,
            &setup.tools,
            &setup.env,
        )
        .map_err(|e| e.code())?;
        plan.under = books(&setup.user).map_err(|e| e.code())?;
        if !matches!(clean_leftovers(&plan.under), Ok(true)) {
            return Err("bad_state");
        }
        // 확인하는 상자도 지킴이가 지킨다.
        let keeper = Keeper::start(&plan.under).map_err(|_| "no_keeper")?;
        super::check::all(&plan.under)?;
        Ok(Self {
            plan,
            keeper: Mutex::new(keeper),
        })
    }

    /// 맥에는 아직 문지기가 없다. 네트워크 없이 몰래 띄우지 않고 거절한다.
    pub fn with_net(
        self,
        _may: impl Fn(Value) -> bool + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
        Err("no_gate")
    }

    pub fn mark_used(&self) {}

    pub fn start(&self, cwd: &Path, command: &str) -> Result<Running, BoxError> {
        self.keeper
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .ready(&self.plan.under)?;
        run::start(&self.plan, cwd, command)
    }

    /// 이름의 규칙이 대소문자만 다른 것도 막으므로 옮길 것이 없다.
    pub fn tidy(&self, _stopping: &AtomicBool) -> Vec<String> {
        Vec::new()
    }

    /// 못 끝낸 것은 도우미가 죽은 뒤 지킴이가 치운다.
    pub fn close(&self, _idle: bool) {}
}

/// 상자가 막은 탓에 실패한 듯한 출력이면 덧붙일 글.
pub fn hint(output: &Seen) -> Option<&'static str> {
    (output.not_permitted || output.no_name).then_some(
        "harkroom: 이 명령은 샌드박스 안에서 돌았습니다. 샌드박스에서는 네트워크(localhost 포함), 작업 폴더 밖, \
         지시문과 에이전트 설정 파일, git 설정(.git/config, hooks)에 닿지 못합니다. git init 과 git clone 은 .git/config 를 \
         새로 쓰므로 임시 폴더($TMPDIR)에서도 실패합니다. 이미 있는 저장소에서 브랜치를 만들어 일하고, 새 저장소가 꼭 필요하면 \
         무엇이 왜 필요한지 스레드에 적으세요. localhost 서버를 쓰는 시험도 실패합니다. 같은 명령을 다시 돌려도 결과는 같습니다",
    )
}

/// 상대의 OS 사용자.
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: 살아 있는 지역 값 둘에 커널이 채운다.
    let r = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
    (r == 0).then_some(uid)
}
