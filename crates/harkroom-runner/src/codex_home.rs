//! 러너의 격리 `CODEX_HOME` — 정본 `packages/agent/src/codexHome.ts` 의 이식(s8 B3c-2a).
//!
//! codex 의 `CODEX_HOME` 은 config·auth·sessions 를 한꺼번에 바꾼다. 개인 config.toml/MCP 를 물려받지 않도록
//! 러너는 에이전트 상태 디렉터리 아래 별도 홈을 쓰고, **로그인(`auth.json`)만 심볼릭 링크로 빌린다.**
//! 어느 로그인을 빌릴지는 오퍼레이터가 쓰는 `active.json`(커뮤니티마다면 `codex-active.json`)이 정한다.
//!
//! 러너 기동 때 `main.rs` 가 홈을 정하고, codex 턴 직전마다 `codex_prep` 이 링크를 맞춘다(c1).

use std::fmt;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::symlink;
// Windows 파일 링크는 개발자 모드·관리자 권한이 없으면 실패한다 — 그때는 오류로 닫힌다(W4 실측에서 본다).
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::{Env, OPERATOR_ROOT_ENV, PER_COMMUNITY_ENV, resolve_abs};

/// TS `CODEX_ACCOUNT_NAME_PATTERN` = `/^[a-z0-9-]{1,32}$/`. 이 이름은 경로 칸이 된다 — 오퍼레이터
/// `codex_accounts::is_account_name` 과 같은 문법이어야 한다(쓰는 쪽과 읽는 쪽).
pub fn is_account_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// node `path.resolve(p)` — 상대 경로는 현재 디렉터리에 붙인다.
#[cfg(windows)]
fn resolve(p: &str) -> String {
    // Windows 절대 경로(`C:\…`)를 유닉스 규칙으로 풀면 `/<cwd>/C:\…` 로 망가진다 — 오퍼레이터
    // `codex_accounts::normalize` 와 같은 꼴(성분 단위로 `.`·`..` 만 접기)로 맞춘다.
    use std::path::Component;
    let p = Path::new(p);
    // 드라이브 없는 `\\x`·`/x` 도 뿌리가 있으면 그대로 둔다(현재 디렉터리를 붙이지 않는다).
    let joined = if p.is_absolute() || p.has_root() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

/// node `path.resolve(p)` — 상대 경로는 현재 디렉터리에 붙인다.
#[cfg(not(windows))]
fn resolve(p: &str) -> String {
    if p.starts_with('/') {
        return resolve_abs(p);
    }
    let cwd = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".into());
    resolve_abs(&format!("{cwd}/{p}"))
}

/// node `path.resolve(base, p)`.
fn resolve_from(base: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        PathBuf::from(resolve_abs(&p.to_string_lossy()))
    } else {
        PathBuf::from(resolve(&base.join(p).to_string_lossy()))
    }
}

fn home(env: &Env) -> String {
    env.get("HOME").cloned().unwrap_or_default()
}

/// TS `sourceCodexHome` — codex 가 기본으로 쓰는 사용자 상태 루트. 러너가 받은 `CODEX_HOME` 도 존중한다.
pub fn source_codex_home(env: &Env) -> PathBuf {
    match env.get("CODEX_HOME") {
        Some(h) => PathBuf::from(resolve(h)),
        None => PathBuf::from(resolve(&format!("{}/.codex", home(env)))),
    }
}

/// TS `codexAccountsRoot` — 오퍼레이터 `codex_accounts::codex_accounts_root` 와 **같은 값**이어야 한다.
pub fn codex_accounts_root(env: &Env) -> PathBuf {
    match env.get("HARKROOM_CODEX_ACCOUNTS_DIR") {
        Some(d) => PathBuf::from(resolve(d)),
        None => PathBuf::from(resolve(&format!(
            "{}/.harkroom-agent/codex-accounts",
            home(env)
        ))),
    }
}

/// TS `codexActiveFilePath`(`@harkroom/shared/operatorRoots`). 스위치가 켜졌는데 뿌리가 절대 경로가 아니면 `Err`
/// (TS 는 던진다 — 기계에 하나인 자리로 물러서면 커뮤니티끼리 계정 선택이 섞인다).
pub fn codex_active_file_path(codex_root: &Path, env: &Env) -> Result<PathBuf, String> {
    if env.get(PER_COMMUNITY_ENV).map(String::as_str) != Some("1") {
        return Ok(codex_root.join("active.json"));
    }
    match env.get(OPERATOR_ROOT_ENV) {
        Some(root) if root.starts_with('/') => {
            Ok(PathBuf::from(resolve_abs(root)).join("codex-active.json"))
        }
        _ => Err(format!(
            "{PER_COMMUNITY_ENV}=1 인데 {OPERATOR_ROOT_ENV} 가 절대 경로가 아니다"
        )),
    }
}

/// 이번 턴이 쓸 로그인의 자리(`auth.json` 이 있는 디렉터리). `account` 가 `None` 이면 시스템 기본.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSource {
    pub home: PathBuf,
    pub account: Option<String>,
}

/// TS `codexAuthSource` — **실패하지 않는다.** 턴마다 부르므로 파일 하나가 깨졌다고 codex 턴 전부가 죽으면 안 되고,
/// 가리킨 계정에 로그인이 없으면 시스템으로 떨어진다(로그인 안 된 홈을 주면 codex 가 로그인 안내를 찍고 턴이 멈춘다).
pub fn codex_auth_source(env: &Env) -> AuthSource {
    let root = codex_accounts_root(env);
    let system = AuthSource {
        home: source_codex_home(env),
        account: None,
    };
    let active = codex_active_file_path(&root, env)
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("active").and_then(|a| a.as_str()).map(str::to_owned))
        .filter(|a| is_account_name(a));
    let Some(active) = active else {
        return system;
    };
    // H11a — 오퍼레이터가 옛 평평한 꼴을 `default` 풀로 옮겼으면 활성 계정은 `default/<active>` 에 있다(옮기는 중이면 둘 중 하나).
    let found = [
        root.join(&active),
        root.join(harkroom_accounts::CODEX_DEFAULT_POOL)
            .join(&active),
    ]
    .into_iter()
    .find(|h| fs::symlink_metadata(h.join("auth.json")).is_ok());
    match found {
        Some(home) => AuthSource {
            home,
            account: Some(active),
        },
        None => system,
    }
}

/// `ensure_codex_home` 의 실패.
#[derive(Debug)]
pub enum CodexHomeError {
    Io(io::Error),
    /// 격리 홈의 `auth.json` 링크가 우리가 모르는 자리를 가리킨다 — 자동으로 고치지 않는다(사람이 로그인한 파일일 수 있다).
    UnexpectedAuthLink {
        link: PathBuf,
        target: PathBuf,
        expected: PathBuf,
    },
    /// 계정 이름이 경로 칸이 될 수 없는 글자다 — 계정마다의 홈을 만들지 않는다.
    InvalidAccountName,
}

impl From<io::Error> for CodexHomeError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl fmt::Display for CodexHomeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::UnexpectedAuthLink {
                link,
                target,
                expected,
            } => write!(
                f,
                "Harkroom Codex auth 링크가 예상과 다르다: {} -> {}. 예상 대상은 {} 이다. 파일을 확인한 뒤 러너를 다시 시작해라.",
                link.display(),
                target.display(),
                expected.display()
            ),
            Self::InvalidAccountName => write!(f, "codex 계정 이름이 올바르지 않다"),
        }
    }
}

impl std::error::Error for CodexHomeError {}

/// 링크를 돌려도 되는 "우리가 아는 자리"(TS `ensureCodexHome` 의 `opts`).
#[derive(Debug, Clone, Default)]
pub struct KnownHomes {
    /// 보통 시스템 기본 홈.
    pub homes: Vec<PathBuf>,
    /// 이 아래 계정 홈을 가리키는 링크도 돌려도 된다(`codex_accounts_root`).
    pub accounts_root: Option<PathBuf>,
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn tmp_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// TS `ensureCodexHome` — 격리 홈을 0700 으로 만들고, `source_home/auth.json` 이 있으면 그리로 링크한다.
///
/// - 원본 로그인이 없으면 아무것도 만들지 않는다(codex 자신의 로그인 안내가 보이게).
/// - 격리 홈에 일반 파일 `auth.json` 이 있으면 Harkroom 전용 로그인이다 — 보존한다.
/// - 링크가 아는 자리(시스템 기본·계정 뿌리 아래)를 가리키면 활성 계정이 바뀐 것이다 — 임시 링크 + rename 으로
///   **원자적으로** 돌린다(unlink→symlink 사이에 도는 codex 가 "로그인 없음"을 보는 틈이 없게). 파일은 건드리지 않는다.
/// - 모르는 자리면 `UnexpectedAuthLink`.
pub fn ensure_codex_home(
    codex_home: &Path,
    source_home: &Path,
    known: &KnownHomes,
) -> Result<PathBuf, CodexHomeError> {
    harkroom_os::privfs::create_dir_all_private(codex_home)?;
    harkroom_os::privfs::set_dir_private(codex_home)?;

    let source_auth = source_home.join("auth.json");
    let target_auth = codex_home.join("auth.json");
    if fs::symlink_metadata(&source_auth).is_err() {
        return Ok(codex_home.to_path_buf());
    }
    let target_stat = match fs::symlink_metadata(&target_auth) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            symlink(&source_auth, &target_auth)?;
            return Ok(codex_home.to_path_buf());
        }
        Err(e) => return Err(e.into()),
    };
    if !target_stat.file_type().is_symlink() {
        return Ok(codex_home.to_path_buf());
    }
    let target = fs::read_link(&target_auth)?;
    let current = resolve_from(codex_home, &target);
    if current == resolve_from(Path::new("/"), &source_auth) {
        return Ok(codex_home.to_path_buf());
    }
    let current_home = current.parent().map(Path::to_path_buf).unwrap_or_default();
    let in_known = known
        .homes
        .iter()
        .any(|h| resolve_from(Path::new("/"), h) == current_home);
    let in_accounts = known.accounts_root.as_ref().is_some_and(|root| {
        current_home.parent() == Some(resolve_from(Path::new("/"), root).as_path())
    });
    if in_known || in_accounts {
        let tmp = PathBuf::from(format!(
            "{}.tmp-{}",
            target_auth.to_string_lossy(),
            tmp_suffix()
        ));
        symlink(&source_auth, &tmp)?;
        if let Err(e) = fs::rename(&tmp, &target_auth) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        return Ok(codex_home.to_path_buf());
    }
    Err(CodexHomeError::UnexpectedAuthLink {
        link: target_auth,
        target,
        expected: source_auth,
    })
}

/// `link` 를 `target` 을 가리키는 링크로 맞춘다 — 이미 그러면 그대로 두고, 아니면(없음·다른 링크·일반 파일) 임시 링크 +
/// rename 으로 **원자적으로** 갈아 끼운다(같은 계정의 두 턴이 동시에 준비해도 틈이 없다). 일반 파일을 갈았으면 `true`.
fn point_link(link: &Path, target: &Path) -> io::Result<bool> {
    let was_file = match fs::symlink_metadata(link) {
        Ok(m) if m.file_type().is_symlink() => {
            if fs::read_link(link)? == target {
                return Ok(false);
            }
            false
        }
        Ok(m) => m.is_file(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let tmp = PathBuf::from(format!("{}.tmp-{}", link.to_string_lossy(), tmp_suffix()));
    symlink(target, &tmp)?;
    if let Err(e) = fs::rename(&tmp, link) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(was_file)
}

/// 계정 홈의 `auth.json` 이 일반 파일이었을 때 무엇을 했나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFileFix {
    /// 링크였다(또는 없었다) — 고칠 것이 없었다.
    None,
    /// 일반 파일의 내용을 그 계정 원본에 되써 넣고 링크로 되돌렸다.
    WroteBack,
    /// 되써 넣을 조건이 아니어서 일반 파일을 버리고 링크로 되돌렸다(원본이 그대로 쓰인다).
    Discarded,
}

/// 되써 넣을 `auth.json` 의 크기 상한 — 넘으면 로그인 파일로 보지 않는다.
const AUTH_FILE_MAX: u64 = 1 << 20;

/// `auth.json` 본문의 `tokens.account_id`(빈 글자 아님).
fn auth_account_id(bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    v.as_object()?
        .get("tokens")?
        .get("account_id")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// 계정 홈의 일반 파일 `auth.json`(codex 가 토큰을 갱신하며 링크를 파일로 바꿔 쓴 것)을 **같은 계정 원본**에 되써 넣는다.
/// 넣었으면 `true`. 아래 조건이 하나라도 어긋나거나 쓰다 실패하면 아무것도 바꾸지 않고 `false` — 부르는 쪽은 예전처럼
/// 파일을 버리고 링크로 되돌린다(원본 로그인이 그대로 쓰인다).
///
/// - 원본이 **일반 파일로 있다** — 없으면(로그아웃·계정 삭제) 되살리지 않고, 링크면 그 너머를 건드리지 않는다.
/// - 홈의 파일이 원본보다 **새것**이다 — 원본이 더 새것이면 그 계정을 다시 로그인한 것이다.
/// - 두 파일의 `tokens.account_id` 가 **같다** — 같은 이름의 자리에 다른 로그인이 들어왔으면 섞지 않는다.
///
/// 쓰기는 원본 폴더의 임시 파일(0600) + rename 으로 원자적이다 — 도는 codex 가 반쯤 쓰인 로그인을 읽지 않는다.
fn write_back_auth(file: &Path, source: &Path) -> bool {
    use std::io::{Read, Write};
    let Ok(src_meta) = fs::symlink_metadata(source) else {
        return false;
    };
    if !src_meta.file_type().is_file() {
        return false;
    }
    // 링크를 따라가지 않고 연다 — 그새 링크로 바뀌었으면(다른 턴이 먼저 고쳤으면) 할 일이 없다.
    let Ok(mut f) = harkroom_os::privfs::open_read_nofollow(file) else {
        return false;
    };
    let Ok(meta) = f.metadata() else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() > AUTH_FILE_MAX {
        return false;
    }
    match (meta.modified(), src_meta.modified()) {
        (Ok(mine), Ok(theirs)) if mine > theirs => {}
        _ => return false,
    }
    let mut bytes = Vec::new();
    if (&mut f)
        .take(AUTH_FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > AUTH_FILE_MAX
    {
        return false;
    }
    let Ok(src_bytes) = fs::read(source) else {
        return false;
    };
    match (auth_account_id(&bytes), auth_account_id(&src_bytes)) {
        (Some(mine), Some(theirs)) if mine == theirs => {}
        _ => return false,
    }
    let tmp = PathBuf::from(format!("{}.tmp-{}", source.to_string_lossy(), tmp_suffix()));
    let wrote = harkroom_os::privfs::create_new_private(&tmp)
        .and_then(|mut t| {
            t.write_all(&bytes)?;
            t.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, source));
    if wrote.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    wrote.is_ok()
}

/// 링크가 아닌 0700 폴더를 만든다(이미 있으면 권한만 맞춘다). 링크·폴더 아님이면 거절한다.
fn private_dir(dir: &Path) -> io::Result<()> {
    harkroom_os::privfs::create_dir_all_private(dir)?;
    if !fs::symlink_metadata(dir)?.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "codex 홈 자리가 폴더가 아니다",
        ));
    }
    harkroom_os::privfs::set_dir_private(dir)
}

/// 계정마다의 격리 홈 뿌리 — 계정 없는 홈(`<state>/codex-home`)의 형제 `codex-homes`.
pub fn codex_account_homes_root(base_home: &Path) -> PathBuf {
    base_home
        .parent()
        .unwrap_or(Path::new("/"))
        .join("codex-homes")
}

/// 계정 하나의 격리 홈(`<homes_root>/<account>`)을 준비한다(security S5) — 그 홈의 `auth.json` 은 **그 계정의 로그인만** 가리킨다.
/// 다른 계정으로 돌리는 일이 없으므로, 계정이 다른 두 턴이 동시에 돌아도 서로의 토큰을 보지 않는다.
///
/// - 링크가 없으면 만들고, 다른 자리를 가리키면 고친다.
/// - 일반 파일이면(codex 가 토큰을 갱신하며 링크를 파일로 바꿔 쓴 것) 링크로 되돌린다 — 두면 묵은 로그인이 얼어붙는다.
///   되돌리기 전에 그 내용을 같은 계정 원본에 되써 넣는다([`write_back_auth`]) — 버리면 갱신된 토큰이 사라져 그 계정을
///   다시 로그인해야 할 수 있다. 무엇을 했는지 돌려준다(부르는 쪽이 고정 문장으로 알린다).
/// - `sessions` 는 계정 없는 홈의 것 하나를 링크로 같이 쓴다 — 계정이 바뀐 뒤에도 스레드가 이어진다.
pub fn ensure_codex_account_home(
    base_home: &Path,
    account: &str,
    env: &Env,
) -> Result<(PathBuf, AuthFileFix), CodexHomeError> {
    if !is_account_name(account) {
        return Err(CodexHomeError::InvalidAccountName);
    }
    let home = codex_account_homes_root(base_home).join(account);
    let source_auth = codex_accounts_root(env).join(account).join("auth.json");
    ensure_linked_home(base_home, home, &source_auth)
}

/// 풀 계정 홈의 뿌리(C1b) — 계정 없는 홈의 형제 `codex-pool-homes`. 평평한 계정 홈(`codex-homes`)과 이름이 겹치지 않게 따로 둔다.
pub fn codex_pool_homes_root(base_home: &Path) -> PathBuf {
    base_home
        .parent()
        .unwrap_or(Path::new("/"))
        .join("codex-pool-homes")
}

/// 풀 계정 하나의 격리 홈(`codex-pool-homes/<풀>/<계정>`, C1b) — [`ensure_codex_account_home`] 과 같은 규칙인데 로그인 원본이
/// 계정 축이 준 **그 풀 계정 폴더의 `auth.json`** 이다(`active.json` 을 읽지 않는다). 시도마다 계정이 바뀌어도 그 시도의 홈은
/// 그 계정 로그인만 가리킨다. `sessions` 는 계정 없는 홈의 것을 같이 쓴다 — 계정을 넘겨도 스레드 세션이 이어진다.
/// 풀·계정 이름은 경로 칸이 된다 — 계정 이름 문법 밖이면 `InvalidAccountName`(턴을 띄우지 않는다).
pub fn ensure_codex_pool_account_home(
    base_home: &Path,
    pool: &str,
    account: &str,
    account_dir: &Path,
) -> Result<(PathBuf, AuthFileFix), CodexHomeError> {
    if !is_account_name(account) || !is_account_name(pool) {
        return Err(CodexHomeError::InvalidAccountName);
    }
    let home = codex_pool_homes_root(base_home).join(pool).join(account);
    private_dir(home.parent().unwrap_or(Path::new("/")))?;
    ensure_linked_home(base_home, home, &account_dir.join("auth.json"))
}

/// 계정 홈 하나를 맞춘다 — `auth.json` 링크는 `source_auth` 만, `sessions` 는 계정 없는 홈의 것을 가리킨다.
fn ensure_linked_home(
    base_home: &Path,
    home: PathBuf,
    source_auth: &Path,
) -> Result<(PathBuf, AuthFileFix), CodexHomeError> {
    private_dir(&home)?;
    let link = home.join("auth.json");
    let wrote_back = fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_file())
        && write_back_auth(&link, source_auth);
    let fix = match (point_link(&link, source_auth)?, wrote_back) {
        (true, true) => AuthFileFix::WroteBack,
        (true, false) => AuthFileFix::Discarded,
        (false, _) => AuthFileFix::None,
    };

    let shared = codex_sessions_dir(base_home);
    private_dir(&shared)?;
    let sessions = codex_sessions_dir(&home);
    // 링크 대신 진짜 폴더가 있으면(빈 것만) 치운다 — 기록이 든 폴더는 건드리지 않고 실패한다.
    if fs::symlink_metadata(&sessions).is_ok_and(|m| m.file_type().is_dir()) {
        fs::remove_dir(&sessions)?;
    }
    point_link(&sessions, &shared)?;
    Ok((home, fix))
}

/// 계정 없는 홈(`<state>/codex-home`)을 **시스템 기본 로그인**에만 맞춘다 — 이 홈은 이름 있는 계정으로 돌리지 않는다
/// (계정 턴은 [`ensure_codex_account_home`] 의 홈으로 돈다). 일반 파일(Harkroom 전용 로그인)은 예전대로 보존한다.
/// 시스템 로그인이 없는데 계정 뿌리 아래를 가리키는 묵은 링크가 남았으면 지운다(계정 없는 턴이 그 계정으로 돌지 않게).
pub fn sync_codex_system_auth(codex_home: &Path, env: &Env) -> Result<(), CodexHomeError> {
    let system = source_codex_home(env);
    let accounts_root = codex_accounts_root(env);
    ensure_codex_home(
        codex_home,
        &system,
        &KnownHomes {
            homes: vec![system.clone()],
            accounts_root: Some(accounts_root.clone()),
        },
    )?;
    let link = codex_home.join("auth.json");
    if fs::symlink_metadata(system.join("auth.json")).is_err()
        && let Ok(target) = fs::read_link(&link)
    {
        let current = resolve_from(codex_home, &target);
        let root = resolve_from(Path::new("/"), &accounts_root);
        if current.parent().and_then(Path::parent) == Some(root.as_path()) {
            fs::remove_file(&link)?;
        }
    }
    Ok(())
}

/// TS `codexSessionsDir`.
pub fn codex_sessions_dir(codex_home: &Path) -> PathBuf {
    codex_home.join("sessions")
}

#[cfg(test)]
#[path = "codex_home_tests.rs"]
mod tests;
