//! 도우미([`super::helper`])가 이 OS 의 상자를 부르는 자리(리눅스). 맥은 `mac/host.rs` 다.

use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::gate;
use super::helper::Setup;
pub use super::limits::wait_for_memory;
use super::place::Place;
pub use super::place::{PlaceError as BooksError, books_dir};
use super::plan::Plan;
use super::run::{self, What};
pub use super::run::{BoxError, Running};

/// 상대가 떠났을 때 `poll` 이 알리는 것.
pub const GONE: libc::c_short = libc::POLLRDHUP;

pub struct Host {
    plan: Plan,
    place: Arc<Place>,
    /// 턴이 시작할 때 이미 있던, 대소문자만 다른 보호 이름.
    known: BTreeSet<String>,
}

impl Host {
    /// 상자를 띄울 수 있는지까지 본다. 안 되면 까닭의 낱말.
    pub fn open(
        setup: &Setup,
        books: impl Fn(&str) -> Result<std::path::PathBuf, BooksError>,
    ) -> Result<Self, &'static str> {
        let plan = Plan::new(
            &setup.workspace,
            &setup.home,
            setup.read_only,
            &setup.tools,
            &setup.env,
        )
        .map_err(|_| "bad_plan")?;
        let place = books(&setup.user)
            .and_then(|dir| Place::open(&setup.workspace, &dir))
            .map_err(|e| e.code())?;
        super::guard::clean_leftovers(&place).map_err(|_| "bad_state")?;
        run::probe().map_err(|e| e.code())?;
        let known = super::guard::case_variants(&setup.workspace).map_err(|_| "bad_plan")?;
        Ok(Self {
            plan,
            place: Arc::new(place),
            known,
        })
    }

    /// 문지기로 네트워크를 연다. `may` 는 목적지마다 불리고, 답을 모르면 거짓이어야 한다.
    pub fn with_net(
        mut self,
        may: impl Fn(Value) -> bool + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
        self.plan = self.plan.with_net(Arc::new(gate::Turn::new(move |h| {
            may(json!({ "name": h.name(), "port": h.port(), "seen": h.seen() }))
        })));
        Ok(self)
    }

    /// 이 기기에서 상자를 썼다고 적는다. 적지 못해도 턴은 그대로 돈다 — 기기의 표시가 「모름」이 된다([`crate::turn_mix`]).
    pub fn mark_used(&self) {
        let _ = self.place.mark_boxed();
    }

    pub fn start(&self, cwd: &Path, command: &str) -> Result<Running, BoxError> {
        run::start(&self.plan, &self.place, cwd, What::Shell(command), &[])
    }

    /// 상자 하나가 끝난 뒤의 정리. 옮긴 이름을 돌려준다. 못 옮겨도 다음 상자와 러너의 폴더 검사가 다시 본다.
    pub fn tidy(&self, stopping: &AtomicBool) -> Vec<String> {
        run::move_case_variants(&self.plan, &self.place, &self.known, stopping).unwrap_or_default()
    }

    /// 끝낼 때 남은 것을 치운다. `idle` 이면 도는 상자가 없다.
    pub fn close(&self, idle: bool) {
        let _ = super::guard::clean_leftovers(&self.place);
        // 소켓을 받는 스레드가 이 값을 끝까지 들고 있어, 떨어지기를 기다리지 않고 놓는다. 아직 도는 상자가 있으면 프로세스가 끝날 때 풀린다.
        if idle {
            self.place.leave();
        }
    }
}

/// 상자가 막은 탓에 실패한 듯한 출력이면 덧붙일 글.
pub fn hint(_output: &super::helper::Seen) -> Option<&'static str> {
    None
}

/// 상대의 OS 사용자.
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    // SAFETY: 크기를 함께 넘기는 지역 구조체에 커널이 채운다.
    unsafe {
        let mut c: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut c).cast(),
            &mut len,
        );
        (r == 0).then_some(c.uid)
    }
}
