//! 상자 하나의 프로세스를 밖에서 찾는다. 부모를 끊고 떨어져 나간 것도 찾는다.
//!
//! 상자마다 그 상자만 읽을 수 있는 빈 파일 하나를 둔다([`Mark`]). 어떤 프로세스가 그 파일을 읽어도 되는지 커널에 물으면 그
//! 상자의 것인지 알 수 있다. 상자에 들지 않은 프로세스는 무엇이든 읽어도 되므로, 어느 상자에도 열지 않은 짝 파일을 함께 묻는다.
//! 파일이 없으면 커널은 늘 「안 된다」고 답한다. 그래서 파일이 사라졌으면 「없음」이 아니라 오류로 본다.
//!
//! 묻는 함수(`sandbox_check`)는 공개 문서에 없다. macOS 판이 바뀌어 답이 달라지면 [`Mark::has`] 가 맞지 않게 되므로, 상자를 쓰기 전에
//! 실제 상자로 확인해야 한다.

use std::ffi::{CString, OsStr, c_char, c_int};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::time::{Duration, Instant};

use harkroom_os::proctree::leftover::{ProcTable, signal_same};

/// `SANDBOX_FILTER_PATH`.
const BY_PATH: c_int = 1;
/// 없는 것으로 보려면 잇달아 이만큼 안 보여야 한다. 표를 읽는 사이 태어난 것을 놓치지 않게 한다.
const QUIET: usize = 2;

unsafe extern "C" {
    static SANDBOX_CHECK_NO_REPORT: c_int;
    fn sandbox_check(pid: libc::pid_t, operation: *const c_char, kind: c_int, ...) -> c_int;
}

/// 상자 하나의 표식. 떨어지면 파일을 지운다.
pub struct Mark {
    mine: CString,
    nobody: CString,
}

/// 프로세스 하나(번호, 커널 시작 시각).
pub type Member = (i32, u64);

impl Mark {
    /// `dir` 은 상자가 쓰지 못하는, 링크를 푼 폴더다.
    pub fn new(dir: &Path) -> io::Result<Self> {
        let mut raw = [0u8; 16];
        harkroom_os::rand::fill(&mut raw)?;
        let no: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let at = |kind: &str| -> io::Result<CString> {
            let path = dir.join(format!("{no}.{kind}"));
            File::create_new(&path)?;
            Ok(CString::new(path.into_os_string().into_vec())?)
        };
        Ok(Self {
            mine: at("box")?,
            nobody: at("none")?,
        })
    }

    fn check(&self) -> io::Result<()> {
        for p in [&self.mine, &self.nobody] {
            std::fs::symlink_metadata(OsStr::from_bytes(p.as_bytes()))?;
        }
        Ok(())
    }

    pub(super) fn path(&self) -> &Path {
        Path::new(OsStr::from_bytes(self.mine.as_bytes()))
    }

    /// 이 상자의 프로세스인가.
    pub fn has(&self, pid: i32) -> bool {
        let may_read = |path: &CString| {
            // SAFETY: NUL 로 끝나는 살아 있는 글자들이고, 경로로 묻는 종류는 경로 하나를 더 받는다.
            unsafe {
                sandbox_check(
                    pid,
                    c"file-read-data".as_ptr(),
                    BY_PATH | SANDBOX_CHECK_NO_REPORT,
                    path.as_ptr(),
                )
            }
        };
        may_read(&self.mine) == 0 && may_read(&self.nobody) == 1
    }

    /// 지금 도는 이 상자의 프로세스.
    pub fn members(&self) -> io::Result<Vec<Member>> {
        let found = ProcTable::read()
            .0
            .iter()
            .filter(|(pid, _)| self.has(**pid))
            .map(|(pid, row)| (*pid, row.start))
            .collect();
        self.check()?;
        Ok(found)
    }

    /// 이 상자의 프로세스를 모두 끝낸다. 먼저 멈춰 세워 새로 낳지 못하게 한다. `wait` 안에 못 끝냈으면 `false`.
    pub fn end(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        let mut quiet = 0;
        while quiet < QUIET {
            let Ok(now) = self.members() else {
                return false;
            };
            quiet = if now.is_empty() { quiet + 1 } else { 0 };
            for sig in [libc::SIGSTOP, libc::SIGKILL] {
                for (pid, start) in &now {
                    signal_same(*pid, *start, sig);
                }
            }
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        for p in [&self.mine, &self.nobody] {
            let _ = std::fs::remove_file(OsStr::from_bytes(p.as_bytes()));
        }
    }
}

/// 프로세스들이 쓰는 메모리의 합. 커널이 프로세스마다 매기는 값(활성 상태 보기의 「메모리」)을 더한다.
pub fn memory(members: &[Member]) -> u64 {
    members.iter().filter_map(|(pid, _)| footprint(*pid)).sum()
}

fn footprint(pid: i32) -> Option<u64> {
    // SAFETY: 0 으로 채운 값이 올바른 값이다.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: 판 번호에 맞는 구조체 하나를 넘긴다.
    let r = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&raw mut info).cast()) };
    (r == 0).then_some(info.ri_phys_footprint)
}
