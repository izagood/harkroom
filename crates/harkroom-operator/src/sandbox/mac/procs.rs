//! 상자 하나의 프로세스를 밖에서 찾는다. 부모를 끊고 떨어져 나간 것도 찾는다.
//!
//! 상자마다 그 상자만 읽을 수 있는 빈 파일 하나를 둔다([`Mark`]). 어떤 프로세스가 그 파일을 읽어도 되는지 커널에 물으면 그
//! 상자의 것인지 알 수 있다. 상자에 들지 않은 프로세스는 무엇이든 읽어도 되므로, 어느 상자에도 열지 않은 짝 파일을 함께 묻는다.
//! 파일이 없으면 커널은 늘 「안 된다」고 답한다. 그래서 파일이 사라졌으면 「없음」이 아니라 오류로 본다.
//!
//! 묻는 함수(`sandbox_check`)는 공개 문서에 없다. macOS 판이 바뀌어 답이 달라지면 [`Mark::has`] 가 맞지 않게 되므로, 상자를 쓰기 전에
//! 실제 상자로 확인해야 한다.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, c_char, c_int};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::time::{Duration, Instant};

use harkroom_os::proctree::leftover::ProcTable;

/// `SANDBOX_FILTER_PATH`.
const BY_PATH: c_int = 1;
/// 없는 것으로 보려면 잇달아 이만큼 깨끗해야 한다.
const STILL: usize = 3;

/// `proc_listpids` 가 실제 사용자 번호로 고르는 종류(`PROC_RUID_ONLY`). 커널의 프로세스 수 상한도 실제 사용자로 센다.
const BY_RUID: u32 = 5;
/// 본 것을 기억하는 시간. 번호 10만 개를 다 쓰는 데 걸리는 시간보다 훨씬 짧다.
const KNOWN_FOR: Duration = Duration::from_millis(500);

/// `PROC_PIDT_SHORTBSDINFO`. 셋째 인자가 1 이면 끝나는 중인 것도 읽는다.
const SHORT_INFO: c_int = 13;
/// `PROC_FLAG_INEXIT`.
const IN_EXIT: u32 = 4;

/// `struct proc_bsdshortinfo`.
#[repr(C)]
struct ShortInfo {
    pid: u32,
    ppid: u32,
    pgid: u32,
    status: u32,
    comm: [c_char; 16],
    flags: u32,
    ids: [u32; 6],
    _rest: u32,
}

#[derive(PartialEq, Eq)]
enum Is {
    In,
    /// 상자에 들지 않았다.
    Free,
    /// 다른 상자의 것이거나 끝나는 중이다. 끝나는 중인 것은 제 상자의 파일도 읽지 못한다고 답한다.
    Unknown,
}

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

    /// `dir` 에 이미 있는 표식. 띄운 쪽이 먼저 죽은 상자를 치울 때 쓴다.
    pub fn find(dir: &Path) -> io::Result<Option<Self>> {
        for e in std::fs::read_dir(dir)? {
            let path = e?.path();
            if path.extension() == Some(OsStr::new("box")) {
                let c = |p: std::path::PathBuf| CString::new(p.into_os_string().into_vec());
                return Ok(Some(Self {
                    nobody: c(path.with_extension("none"))?,
                    mine: c(path)?,
                }));
            }
        }
        Ok(None)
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
        self.ask(pid) == Is::In
    }

    fn ask(&self, pid: i32) -> Is {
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
        // 짝 파일을 먼저 묻는다. 거꾸로 하면 묻는 사이 다른 상자에 막 든 것이 이 상자의 것으로 보인다.
        let nobody = may_read(&self.nobody);
        match (may_read(&self.mine), nobody) {
            (0, 1) => Is::In,
            (0, 0) => Is::Free,
            _ => Is::Unknown,
        }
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

    /// 이 상자의 프로세스를 모두 끝낸다. `wait` 안에 없다고 확인하지 못했으면 `false`. 상자는 **새 세션에서** 시작했어야 한다.
    ///
    /// 자식을 낳고 바로 끝나기를 되풀이하는 것도 따라잡아야 한다. 커널이 주는 번호 목록은 한 순간의 것이라 그 가운데 하나는 늘 들어 있지만,
    /// 묻는 사이 끝나기 시작하면 이 상자의 것이었는지 답이 오지 않는다. 그래서 프로세스 그룹으로 가른다. 그룹은 세션을 넘지 못하므로
    /// 상자 밖의 것이 하나라도 있는 그룹에는 이 상자의 것이 없다. 그래도 모르는 번호가 새로 보인 바퀴는 깨끗한 것으로 치지 않고,
    /// 쉬지 않고 다시 돈다.
    pub fn end(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        let mut known = Known::new();
        // 앞 바퀴에서 이미 끝나는 중이던 번호. 더 낳지 못하고, 앞서 낳은 것은 이번 목록에 따로 있다.
        let mut before = HashSet::new();
        let mut still = 0;
        while still < STILL {
            if self.check().is_err() || Instant::now() > until {
                return false;
            }
            if known.since.elapsed() > KNOWN_FOR {
                known = Known::new();
            }
            let Some(pids) = my_pids() else {
                return false;
            };
            // 사라지기 전에 그룹부터 읽는다. 묻는 것은 이보다 훨씬 오래 걸린다.
            let fresh: Vec<_> = pids
                .into_iter()
                .filter(|p| !known.outside.contains(p))
                .map(|p| (p, state(p)))
                .collect();
            let mut clean = true;
            let mut mine = HashSet::new();
            let mut ending = HashMap::new();
            for (pid, seen) in fresh {
                let group = seen.as_ref().map(|s| s.group);
                if group.is_some_and(|g| known.groups.contains(&g)) {
                    continue;
                }
                let is = self.ask(pid);
                // 답을 받은 뒤에도 살아 있으면 산 것의 답이다.
                let live = || state(pid).is_some_and(|s| s.live && Some(s.group) == group);
                match is {
                    Is::In => {
                        clean = false;
                        // SAFETY: 숫자 인자뿐이다. 방금 확인한 번호라 그사이 다시 쓰이지 않는다.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                        mine.extend(group);
                    }
                    Is::Free | Is::Unknown if live() => {
                        known.outside.insert(pid);
                        known.groups.extend(group);
                    }
                    _ => {
                        ending.insert(pid, group);
                    }
                }
            }
            for g in mine {
                // 하나씩 끝내면 그사이 낳은 것을 놓친다. 그룹은 커널이 한 번에 끝낸다.
                if g > 1 && !known.groups.contains(&g) {
                    // SAFETY: 숫자 인자뿐이다.
                    unsafe { libc::killpg(g, libc::SIGKILL) };
                }
            }
            clean &= ending.iter().all(|(pid, group)| {
                before.contains(pid) || group.is_some_and(|g| known.groups.contains(&g))
            });
            before = ending.into_keys().collect();
            if clean {
                still += 1;
                std::thread::sleep(Duration::from_millis(1));
            } else {
                still = 0;
            }
        }
        true
    }
}

/// [`Mark::end`] 가 바퀴 사이에 기억하는 상자 밖의 것. 번호가 한 바퀴 돌아 다시 쓰이기 전에 버린다.
struct Known {
    since: Instant,
    outside: HashSet<i32>,
    /// 그런 프로세스가 있는 그룹.
    groups: HashSet<i32>,
}

impl Known {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            outside: HashSet::new(),
            groups: HashSet::new(),
        }
    }
}

struct State {
    group: i32,
    /// 끝나기 시작하지 않았다.
    live: bool,
}

/// 프로세스의 지금. 끝나는 중인 것도 읽고, 이미 사라졌으면 `None`.
fn state(pid: i32) -> Option<State> {
    // SAFETY: 0 으로 채운 값이 올바른 값이다.
    let mut info: ShortInfo = unsafe { std::mem::zeroed() };
    let size = size_of::<ShortInfo>() as c_int;
    // SAFETY: 살아 있는 구조체와 그 크기를 넘긴다.
    let got = unsafe { libc::proc_pidinfo(pid, SHORT_INFO, 1, (&raw mut info).cast(), size) };
    (got == size).then_some(State {
        group: info.pgid as i32,
        live: info.status != libc::SZOMB && info.flags & IN_EXIT == 0,
    })
}

impl Drop for Mark {
    fn drop(&mut self) {
        for p in [&self.mine, &self.nobody] {
            let _ = std::fs::remove_file(OsStr::from_bytes(p.as_bytes()));
        }
    }
}

/// 이 사용자의 프로세스 번호. 다 읽지 못했으면 `None`.
pub(super) fn my_pids() -> Option<Vec<i32>> {
    let mut pids = vec![0i32; 16 * 1024];
    let size = std::mem::size_of_val(&pids[..]) as c_int;
    // SAFETY: 살아 있는 버퍼와 그 크기를 넘긴다.
    let got =
        unsafe { libc::proc_listpids(BY_RUID, libc::getuid(), pids.as_mut_ptr().cast(), size) };
    let n = usize::try_from(got).ok()? / size_of::<i32>();
    // 가득 찼으면 잘렸을 수 있고, 하나도 없으면 읽지 못한 것이다.
    let whole = n > 0 && n < pids.len();
    pids.truncate(n);
    whole.then_some(pids)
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
