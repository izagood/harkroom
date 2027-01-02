//! 상자의 규칙 글(SBPL). 뒤에 적은 규칙이 이긴다.
//!
//! | 자리 | 상자에서 |
//! |---|---|
//! | 시스템, 개발 도구, 정한 도구 폴더 | 읽기·실행 |
//! | 작업 폴더 | 읽기·쓰기(보호 이름과 git 설정은 읽기) |
//! | 상자만의 홈과 임시 폴더 | 읽기·쓰기(git 설정은 읽기). 명령이 끝나면 지운다 |
//! | 네트워크 | 없음. 임시 폴더 안의 유닉스 소켓만 |
//! | 시스템 서비스(mach) | 없음 |
//! | 그 밖 | 없음 |
//!
//! 리눅스와 달리 이름의 규칙으로 막으므로, 없는 보호 이름 자리에 빈 파일을 만들지 않는다. 하위 저장소의 git 설정도 깊이와 상관없이 막힌다.

use std::fmt::Write;
use std::path::{Component, Path, PathBuf};

use harkroom_proto::protected_names::PROTECTED_NAMES;

use super::procs::Mark;

/// 홈의 숨김 폴더 가운데 도구로 열 수 있는 것. 로그인 파일은 이 폴더들의 위에 있다.
const HOME_TOOLS: &[&str] = &[
    ".cargo/bin",
    ".cargo/registry",
    ".rustup/toolchains",
    ".local/bin",
    ".nvm/versions",
    ".bun/bin",
    ".deno/bin",
    ".pyenv/versions",
    "go/bin",
];
/// 홈 밖에서 도구 폴더가 될 수 있는 곳.
const SYSTEM_TOOLS: &[&str] = &[
    "/opt/homebrew",
    "/usr/local",
    "/Library/Developer",
    "/Applications/Xcode.app/Contents",
    "/nix/store",
];

/// 늘 읽고 실행하는 곳.
const SYSTEM: &[&str] = &[
    "/bin",
    "/sbin",
    "/usr/bin",
    "/usr/sbin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/System",
    "/Library/Apple",
];
/// 읽기만 하는 곳.
const READ: &[&str] = &[
    "/private/var/db/timezone",
    "/private/var/db/dyld",
    "/private/etc/ssl",
    "/private/etc/localtime",
    "/private/var/select",
];
/// 링크라서 정보만 읽는 곳.
const LINKS: &[&str] = &["/var", "/tmp", "/etc", "/private/etc", "/private/var"];

/// 읽을 수 있는 커널 정보. 도구가 뜰 때 읽는 기기의 크기와 판뿐이고, 프로세스의 것은 없다. 넓히지 않는다.
const SYSCTL: &[&str] = &[
    "hw.activecpu",
    "hw.byteorder",
    "hw.cacheconfig",
    "hw.cachelinesize",
    "hw.cachelinesize_compat",
    "hw.cpu64bit_capable",
    "hw.cpufamily",
    "hw.cpufrequency",
    "hw.cpufrequency_compat",
    "hw.cpusubfamily",
    "hw.cpusubtype",
    "hw.cputype",
    "hw.l1dcachesize",
    "hw.l1icachesize",
    "hw.l2cachesize",
    "hw.l3cachesize",
    "hw.logicalcpu",
    "hw.logicalcpu_max",
    "hw.machine",
    "hw.memsize",
    "hw.ncpu",
    "hw.nperflevels",
    "hw.packages",
    "hw.pagesize",
    "hw.pagesize_compat",
    "hw.physicalcpu",
    "hw.physicalcpu_max",
    "hw.tbfrequency",
    "hw.tbfrequency_compat",
    "hw.vectorunit",
    "kern.argmax",
    // `uname` 이 읽는다. 없으면 node 가 뜨지 않는다.
    "kern.hostname",
    "kern.maxfilesperproc",
    "kern.osproductversion",
    "kern.osrelease",
    "kern.ostype",
    "kern.osvariant_status",
    "kern.osversion",
    "kern.secure_kernel",
    "kern.usrstack64",
    "kern.version",
    // 없으면 node 가 CPU 를 0개로 센다.
    "machdep.cpu.brand_string",
    "sysctl.proc_cputype",
    "sysctl.proc_translated",
    "vm.loadavg",
];
const SYSCTL_PREFIX: &[&str] = &["hw.optional.", "hw.perflevel"];

/// 상자가 쓰는 폴더 안 어디에 있든 쓰지 않는 git 폴더의 것.
const GIT_SETTINGS: &[&str] = &["config", "config.worktree", "commondir", "hooks"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    Workspace,
    Scratch,
    /// 표식이 상자가 쓰는 폴더 안에 있거나 적을 수 없는 경로다.
    Mark,
    Tool(PathBuf),
}

/// 상자 하나의 규칙을 정하는 값. 셸은 이 값을 바꾸지 못한다.
pub struct Profile<'a> {
    /// 링크를 푼 경로.
    pub workspace: &'a Path,
    /// 이 상자만의 폴더. 홈과 임시 폴더가 이 안에 있다.
    pub scratch: &'a Path,
    /// 이 사용자의 실제 홈.
    pub home: &'a Path,
    pub read_only: bool,
    pub tools: &'a [PathBuf],
    /// 이 상자의 프로세스를 밖에서 알아보는 표식([`super::procs`]).
    pub mark: &'a Mark,
}

/// 홈 밖에서 도구 폴더로 열 수 있는 자리인가.
pub(super) fn is_system_tool(p: &Path) -> bool {
    SYSTEM_TOOLS.iter().any(|d| p.starts_with(d))
}

pub(super) fn is_real_dir(p: &Path) -> bool {
    p.is_absolute() && p.is_dir() && std::fs::canonicalize(p).is_ok_and(|r| r == p)
}

/// 규칙 글에 그대로 적을 수 있는 경로인가.
fn is_plain(p: &Path) -> bool {
    p.to_str()
        .is_some_and(|s| !s.chars().any(|c| c.is_control() || matches!(c, '"' | '\\')))
}

impl Profile<'_> {
    fn check(&self) -> Result<(), ProfileError> {
        let (ws, scratch) = (self.workspace, self.scratch);
        let inside_system = |p: &Path| {
            SYSTEM
                .iter()
                .chain(SYSTEM_TOOLS)
                .any(|d| p.starts_with(d) || Path::new(d).starts_with(p))
        };
        if !is_real_dir(ws) || !is_plain(ws) || self.home.starts_with(ws) || inside_system(ws) {
            return Err(ProfileError::Workspace);
        }
        if !is_real_dir(scratch)
            || !is_plain(scratch)
            || self.home.starts_with(scratch)
            || inside_system(scratch)
            || scratch.starts_with(ws)
            || ws.starts_with(scratch)
        {
            return Err(ProfileError::Scratch);
        }
        let mark = self.mark.path();
        if !is_plain(mark) || [ws, scratch].iter().any(|d| mark.starts_with(d)) {
            return Err(ProfileError::Mark);
        }
        for t in self.tools {
            let known =
                is_system_tool(t) || HOME_TOOLS.iter().any(|d| t.starts_with(self.home.join(d)));
            let apart = [ws, scratch]
                .iter()
                .all(|d| !t.starts_with(d) && !d.starts_with(t));
            if !known || !is_real_dir(t) || !is_plain(t) || !apart {
                return Err(ProfileError::Tool(t.clone()));
            }
        }
        Ok(())
    }

    /// 규칙 글.
    pub fn text(&self) -> Result<String, ProfileError> {
        self.check()?;
        let (ws, scratch) = (show(self.workspace), show(self.scratch));
        let tools: Vec<String> = self.tools.iter().map(|t| show(t)).collect();
        let mut s = String::from("(version 1)\n(deny default)\n");

        let _ = writeln!(
            s,
            "(allow file-read-data (literal \"{}\"))",
            show(self.mark.path())
        );
        // 프로세스. 같은 상자의 것만 보고 끝낸다.
        s.push_str("(allow process-fork)\n(deny process-info*)\n");
        s.push_str("(allow process-info* signal (target same-sandbox))\n");
        rule(&mut s, "allow sysctl-read", |s| {
            for n in SYSCTL_PREFIX {
                let _ = write!(s, " (sysctl-name-prefix \"{n}\")");
            }
            for n in SYSCTL {
                let _ = write!(s, " (sysctl-name \"{n}\")");
            }
        });

        // 읽고 실행하는 곳.
        let run = SYSTEM
            .iter()
            .copied()
            .chain(tools.iter().map(String::as_str));
        rule(
            &mut s,
            "allow file-read* process-exec file-map-executable",
            |s| subpaths(s, run),
        );
        rule(&mut s, "allow file-read*", |s| {
            subpaths(s, READ.iter().copied());
        });
        // 경로를 따라 내려갈 만큼만 위 폴더의 정보를 연다. 목록은 안 보인다.
        rule(&mut s, "allow file-read-metadata", |s| {
            let mut up: Vec<&Path> = [self.workspace, self.scratch]
                .into_iter()
                .chain(self.tools.iter().map(PathBuf::as_path))
                .flat_map(|p| p.ancestors().skip(1))
                .chain(LINKS.iter().map(Path::new))
                .collect();
            up.sort();
            up.dedup();
            for p in up {
                let _ = write!(s, " (literal \"{}\")", show(p));
            }
        });
        // `/` 는 이것이 없으면 프로그램이 뜨지 않는다.
        s.push_str("(allow file-read-data (literal \"/\"))\n");

        // 장치와 터미널. 터미널은 이 상자가 연 것만.
        s.push_str(
            "(allow file-read* file-write-data (literal \"/dev/null\") (literal \"/dev/zero\"))\n",
        );
        s.push_str("(allow file-read* (literal \"/dev/random\") (literal \"/dev/urandom\"))\n");
        s.push_str("(allow file-read* file-write* (subpath \"/dev/fd\"))\n");
        s.push_str("(allow pseudo-tty)\n");
        s.push_str("(allow file-read* file-write* file-ioctl (literal \"/dev/ptmx\"))\n");
        s.push_str("(allow file-read* file-write* file-ioctl (require-all (regex #\"^/dev/ttys[0-9]+$\") (extension \"com.apple.sandbox.pty\")))\n");

        // 터미널의 이름을 찾을 때 읽는다.
        s.push_str("(allow file-read-data file-read-metadata (literal \"/dev\"))\n");
        s.push_str("(allow file-read-metadata (regex #\"^/dev/ttys[0-9]+$\"))\n");

        // 상자만의 폴더. 유닉스 소켓은 여기에만 만든다.
        let all = "file-read* file-write* process-exec file-map-executable";
        let _ = writeln!(s, "(allow {all} (subpath \"{scratch}\"))");
        let _ = writeln!(
            s,
            "(allow network-bind network-inbound (local unix-socket (subpath \"{scratch}\")))"
        );
        let _ = writeln!(
            s,
            "(allow network-outbound (remote unix-socket (subpath \"{scratch}\")))"
        );
        // 파이썬의 여러 프로세스 모듈이 쓰는 이름.
        s.push_str("(allow ipc-posix-sem (ipc-posix-name-regex #\"^/?mp-\"))\n");

        if self.read_only {
            let _ = writeln!(
                s,
                "(allow file-read* process-exec file-map-executable (subpath \"{ws}\"))"
            );
        } else {
            let _ = writeln!(s, "(allow {all} (subpath \"{ws}\"))");
            self.close(&mut s);
        }
        // 폴더 자신은 옮기거나 지우지 못한다.
        let _ = writeln!(
            s,
            "(deny file-write-unlink (literal \"{ws}\") (literal \"{scratch}\"))"
        );
        Ok(s)
    }

    /// 쓰지 않는 것을 닫는다. 맨 끝에 온다.
    fn close(&self, s: &mut String) {
        let ws = literal(&show(self.workspace));
        // 다른 이름을 붙여 그 이름으로 쓰는 것도 막는다.
        let _ = writeln!(
            s,
            "(deny file-write* file-link (regex #\"^{ws}/{}(/|$)\"))",
            any(PROTECTED_NAMES)
        );
        // 상자가 쓰는 폴더는 git 에 대해 모두 같다.
        for dir in [self.workspace, self.scratch] {
            close_git(s, &literal(&show(dir)));
        }
    }
}

/// `dir`(정규식) 아래 모든 저장소의 git 설정을 닫는다.
fn close_git(s: &mut String, dir: &str) {
    let git = format!("^{dir}/(.*/)?{}", same_names(".git"));
    let inner = format!("{git}/{}", any(&["modules", "worktrees"]));
    // 저장소의 git 폴더와, 그 안의 하위 모듈·워크트리의 것.
    let _ = writeln!(
        s,
        "(deny file-write* file-link (regex #\"{git}(/{}/.*)?/{}(/|$)\"))",
        any(&["modules", "worktrees"]),
        any(GIT_SETTINGS)
    );
    // git 폴더 자신은 새로 만들거나 옮기지 못한다 — 옮기면 안의 설정이 다른 이름이 된다.
    let _ = writeln!(
        s,
        "(deny file-write-create file-write-unlink file-link (regex #\"{git}$\"))"
    );
    // 하위 모듈과 워크트리의 폴더도 같다. git 이 일하며 만들고 지우는 폴더만 뺀다.
    let work = "rebase-merge|rebase-apply|sequencer";
    let store = "objects/[0-9a-f][0-9a-f]|(refs|logs)/.*";
    // 하위 모듈은 이름이 경로라 어느 깊이에나 있을 수 있다. 그래서 만드는 것은 지우는 것보다 좁다.
    let made = format!("(modules|worktrees)/.+/({store})|worktrees/[^/]+/({work})");
    for (what, free) in [
        ("file-write-create", made),
        ("file-write-unlink", format!("{work}|{store}")),
    ] {
        let _ = writeln!(
            s,
            "(deny {what} (require-all (vnode-type DIRECTORY) (regex #\"{inner}(/|$)\") (require-not (regex #\"/({free})$\"))))"
        );
    }
    // 폴더를 대신하는 링크.
    let _ = writeln!(
        s,
        "(deny file-write-create (require-all (vnode-type SYMLINK) (regex #\"{inner}(/|$)\")))"
    );
    // `.git` 이 파일인 저장소(워크트리)는 그 파일이 설정의 자리를 정한다.
    let _ = writeln!(
        s,
        "(deny file-write* (require-all (vnode-type REGULAR-FILE) (regex #\"{git}$\")))"
    );
}

/// 이름들 가운데 하나에 맞는 꼴.
fn any(names: &[&str]) -> String {
    let all: Vec<String> = names.iter().map(|n| same_names(n)).collect();
    format!("({})", all.join("|"))
}

fn show(p: &Path) -> String {
    debug_assert!(p.components().all(|c| c != Component::ParentDir));
    p.to_string_lossy().into_owned()
}

fn rule(s: &mut String, head: &str, body: impl FnOnce(&mut String)) {
    let _ = write!(s, "({head}");
    body(s);
    s.push_str(")\n");
}

fn subpaths<'a>(s: &mut String, dirs: impl Iterator<Item = &'a str>) {
    for d in dirs {
        let _ = write!(s, " (subpath \"{d}\")");
    }
}

/// 정규식에서 글자 그대로 맞는 꼴.
fn literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() && !matches!(c, '/' | '-' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 파일 시스템이 `name` 과 같게 보는 이름에 모두 맞는 꼴. `name` 은 소문자다.
fn same_names(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("st") {
            let _ = write!(out, "({}{}|\u{fb05}|\u{fb06})", either('s'), either('t'));
            rest = r;
        } else {
            out.push_str(&either(c));
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn either(c: char) -> String {
    match c {
        's' => "(s|S|\u{17f})".into(),
        'k' => "(k|K|\u{212a})".into(),
        c if c.is_ascii_lowercase() => format!("[{c}{}]", c.to_ascii_uppercase()),
        c => literal(&c.to_string()),
    }
}
