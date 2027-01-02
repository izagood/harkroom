//! 상자에 무엇이 보이나. 아무것도 없는 데서 시작해 하나씩 더한다.
//!
//! | 자리 | 상자에서 |
//! |---|---|
//! | `/usr`, `/etc` 의 정한 것, 도구 폴더 | 읽기 |
//! | 작업 폴더 | 읽기·쓰기(보호 이름과 git 설정은 읽기) |
//! | 홈, `/tmp` | 상자만의 빈 폴더. 명령이 끝나면 사라진다 |
//! | 받아 둔 저장소 | 읽기. 그 명령에 허락된 것만 `/repos` 아래에 |
//! | 그 밖 | 없음 |

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::gate;
use super::limits::Limits;

/// 상자 안의 홈.
pub const HOME: &str = "/home/box";

/// 오퍼레이터가 받아 둔 저장소가 읽기로 보이는 자리. `<여기>/<owner>/<name>.git`.
pub const REPOS: &str = "/repos";

/// 홈의 숨김 폴더 가운데 도구로 열 수 있는 것. 로그인 파일은 이 폴더들의 위에 있다(`~/.cargo/credentials.toml`).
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
const SYSTEM_TOOLS: &[&str] = &["/opt", "/usr", "/snap", "/nix/store"];

const ETC: &[&str] = &[
    "/etc/alternatives",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/localtime",
    "/etc/ssl/certs",
    "/etc/ssl/openssl.cnf",
    "/etc/pki/tls/certs",
    "/etc/pki/ca-trust/extracted",
    "/etc/ca-certificates",
];

/// 상자에 넘길 수 있는 환경 변수.
const ENV: &[&str] = &[
    "LANG",
    "LC_ALL",
    "TZ",
    "TERM",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Workspace,
    Cwd,
    Tool(PathBuf),
    Env(String),
    /// 받아 둔 저장소를 열 수 없다.
    Repo,
    /// 기기의 메모리 크기를 읽지 못했다.
    Memory,
}

/// 도우미가 뜰 때 정해지는 것. 셸은 이 값을 바꾸지 못한다.
#[derive(Debug, Clone)]
pub struct Plan {
    pub workspace: PathBuf,
    pub read_only: bool,
    pub limits: Limits,
    tools: Vec<PathBuf>,
    env: Vec<(String, String)>,
    /// 작업 폴더를 경로로 묶는가. 아니면 띄우는 쪽이 연 폴더를 준다.
    by_path: bool,
    scratch: Option<Scratch>,
    /// 있으면 셸 명령의 상자가 문지기를 거쳐 밖에 닿는다.
    pub(super) net: Option<Arc<gate::Turn>>,
}

/// 상자만의 빈 폴더 하나. 그 안의 자리는 띄우는 쪽이 묶음으로 채운다.
#[derive(Debug, Clone)]
struct Scratch {
    at: PathBuf,
    /// 그 안에 만들 링크(이름, 가리키는 곳).
    links: Vec<(OsString, OsString)>,
}

/// 링크를 푼 절대 경로인가.
fn is_real(p: &Path) -> bool {
    p.is_absolute() && std::fs::canonicalize(p).is_ok_and(|r| r == p)
}

impl Plan {
    /// `home` 은 이 사용자의 실제 홈이다.
    pub fn new(
        workspace: &Path,
        home: &Path,
        read_only: bool,
        tools: &[PathBuf],
        env: &[(String, String)],
    ) -> Result<Self, PlanError> {
        let home = std::fs::canonicalize(home).map_err(|_| PlanError::Workspace)?;
        if !is_real(workspace)
            || !workspace.is_dir()
            || home.starts_with(workspace)
            // 상자가 제 것으로 쓰는 자리를 작업 폴더가 덮지 않게.
            || ["/usr", "/etc", "/proc", "/dev", HOME, REPOS]
                .iter()
                .any(|d| workspace.starts_with(d) || Path::new(d).starts_with(workspace))
        {
            return Err(PlanError::Workspace);
        }
        for t in tools {
            let known = SYSTEM_TOOLS
                .iter()
                .any(|d| t.starts_with(d) && !home.starts_with(d))
                || HOME_TOOLS.iter().any(|d| t.starts_with(home.join(d)));
            if !known || !is_real(t) || !t.is_dir() || t.starts_with(workspace) {
                return Err(PlanError::Tool(t.clone()));
            }
        }
        for (k, v) in env {
            if !ENV.contains(&k.as_str()) || v.contains('\0') {
                return Err(PlanError::Env(k.clone()));
            }
        }
        Ok(Self {
            workspace: workspace.to_path_buf(),
            read_only,
            limits: Limits::here().map_err(|_| PlanError::Memory)?,
            tools: tools.to_vec(),
            env: env.to_vec(),
            by_path: true,
            scratch: None,
            net: None,
        })
    }

    /// 하크룸이 스스로 읽기만 하는 상자. 작업 폴더는 띄우는 쪽이 연 것으로 묶고, 환경 변수는 여기 적힌 것만 든다.
    pub(super) fn reading(
        workspace: &Path,
        home: &Path,
        env: &[(&str, &str)],
    ) -> Result<Self, PlanError> {
        let mut p = Self::new(workspace, home, true, &[], &[])?;
        p.env = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        p.by_path = false;
        Ok(p)
    }

    /// 네트워크를 문지기로 연다. 같은 `turn` 을 쓰는 상자들은 보낼 수 있는 양을 나눠 쓴다.
    pub(super) fn with_net(mut self, turn: Arc<gate::Turn>) -> Self {
        self.net = Some(turn);
        self
    }

    /// `at` 을 상자만의 빈 폴더로 둔다. 명령이 끝나면 사라진다.
    pub(super) fn with_scratch(mut self, at: &Path, links: Vec<(OsString, OsString)>) -> Self {
        self.scratch = Some(Scratch {
            at: at.to_path_buf(),
            links,
        });
        self
    }

    /// 명령이 시작할 폴더. 작업 폴더 안이어야 한다.
    pub fn check_cwd(&self, cwd: &Path) -> Result<(), PlanError> {
        let plain = cwd
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir));
        if plain && cwd.starts_with(&self.workspace) && is_real(cwd) && cwd.is_dir() {
            Ok(())
        } else {
            Err(PlanError::Cwd)
        }
    }

    fn path_var(&self) -> OsString {
        let mut dirs: Vec<PathBuf> = self.tools.clone();
        dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
        std::env::join_paths(dirs).unwrap_or_else(|_| "/usr/bin:/bin".into())
    }

    /// 작업 폴더의 묶음과 명령을 뺀 `bwrap` 인자.
    pub fn base_args(&self, cwd: &Path) -> Vec<OsString> {
        let mut a = Args(Vec::new());
        for f in [
            "--unshare-user",
            "--unshare-pid",
            "--unshare-net",
            "--unshare-ipc",
            "--unshare-uts",
            "--unshare-cgroup-try",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
        ] {
            a.push(&[&f]);
        }
        a.push(&[&"--cap-drop", &"ALL"]);
        a.push(&[&"--hostname", &"box"]);
        a.push(&[&"--ro-bind", &"/usr", &"/usr"]);
        for d in ["/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32"] {
            // 요즘 배포판은 `/usr` 안을 가리키는 링크다.
            match std::fs::read_link(d) {
                Ok(to) => a.push(&[&"--symlink", &to, &d]),
                Err(_) => a.push(&[&"--ro-bind-try", &d, &d]),
            }
        }
        for f in ETC {
            // 링크면 푼 것을 그 이름으로 덮는다.
            if let Ok(real) = std::fs::canonicalize(f) {
                a.push(&[&"--ro-bind-try", &real, f]);
            }
        }
        a.push(&[&"--proc", &"/proc"]);
        a.push(&[&"--dev", &"/dev"]);
        let tmp = self.limits.tmp().to_string();
        for d in ["/tmp", "/var/tmp", HOME] {
            a.push(&[&"--perms", &"0700", &"--size", &tmp, &"--tmpfs", &d]);
        }
        for t in self.tools.iter().filter(|t| !t.starts_with("/usr")) {
            a.push(&[&"--ro-bind", t, t]);
        }
        if self.by_path {
            let bind = if self.read_only {
                "--ro-bind"
            } else {
                "--bind"
            };
            a.push(&[&bind, &self.workspace, &self.workspace]);
        }
        if let Some(s) = &self.scratch {
            a.push(&[&"--perms", &"0700", &"--size", &tmp, &"--tmpfs", &s.at]);
            for (name, to) in &s.links {
                a.push(&[&"--symlink", to, &s.at.join(name)]);
            }
        }
        for (k, v) in [
            ("HOME", HOME),
            ("USER", "box"),
            ("LOGNAME", "box"),
            ("TMPDIR", "/tmp"),
            ("SHELL", "/bin/bash"),
        ] {
            a.push(&[&"--setenv", &k, &v]);
        }
        a.push(&[&"--setenv", &"PATH", &self.path_var()]);
        for (k, v) in &self.env {
            a.push(&[&"--setenv", k, v]);
        }
        a.push(&[&"--chdir", &cwd]);
        a.0
    }
}

struct Args(Vec<OsString>);
impl Args {
    fn push(&mut self, items: &[&dyn AsRef<std::ffi::OsStr>]) {
        self.0.extend(items.iter().map(|i| i.as_ref().to_owned()));
    }
}
