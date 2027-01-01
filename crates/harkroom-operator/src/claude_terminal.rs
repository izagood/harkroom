//! 계정 터미널 열기 — TS `claudeAccounts.ts` 의 `openTerminal`·`terminalScript`·`nodeOpenInTerminal` 과
//! 공유 `claudeGates.ts` 의 `markClaudeWorkspaceTrusted` 이식(s9 G8, 요청 `claudeAccountOpenTerminal`).
//!
//! 그 계정의 `CLAUDE_CONFIG_DIR` 로 **사람에게** Terminal.app 의 `claude` 를 연다. 사람이 로그인·관문 화면을
//! 직접 지나게 하는 길이다.
//!
//! - **경로는 우리가 조립한 값뿐이다**(`under` 로 잰 계정 디렉터리) — 웹뷰가 넘긴 문자열이 셸에 들어가지 않는다.
//!   풀·계정 이름은 `under` 가 문법(`[a-z0-9-]`)으로 거른다.
//! - 작업 폴더는 **열 때마다 새로 만든 빈 폴더**다(TS `mkdtemp`, security 권고 10-01). 신뢰한 폴더의
//!   `.claude/settings.json`(훅)·`.mcp.json`·`CLAUDE.md` 는 확인 없이 읽히므로, 남아 있는 폴더를 계속 신뢰해 두면
//!   파일 하나로 사람의 대화 세션에 훅을 심을 수 있다. 막 만든 빈 폴더에는 그런 것이 없다.
//! - 스크립트는 그 폴더 **밖**(`.terminal/` 바로 밑)에 둔다. 뿌리의 점 디렉터리라 풀·계정 문법에 안 걸린다.
//! - `.command` 파일은 `open -a Terminal` 로 연다 — AppleScript 권한(자동화 승인)이 필요 없다.
use crate::claude_accounts::under;
use crate::claude_login::{ATTENTION_FILE, edit_global_config, mark_account_gates};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `.command` 파일을 여는 함수. 시험은 가짜를 끼운다 — 진짜 창을 띄우지 않게.
pub type OpenInTerminal<'a> = dyn Fn(&Path) -> Result<(), String> + 'a;

/// 셸 단일따옴표 인용(TS `shQuote`). 경로에 `'` 가 들어 있어도 깨지지 않는다.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// 사람에게 여는 터미널의 스크립트(TS `terminalScript`). `claude` 가 끝나면 관문 표식을 지운다 — 사람이 그 화면을
/// 지났든 아니든 다음 턴이 다시 재 보고, 아직 막혀 있으면 러너가 표식을 다시 세운다.
pub fn terminal_script(config_dir: &Path, work_dir: &Path, label: &str) -> String {
    let config = config_dir.to_string_lossy();
    let work = work_dir.to_string_lossy();
    let attention = config_dir.join(ATTENTION_FILE);
    [
        "#!/bin/zsh -l".to_string(),
        format!("cd {} || exit 1", sh_quote(&work)),
        format!("export CLAUDE_CONFIG_DIR={}", sh_quote(&config)),
        format!(
            "echo {}",
            sh_quote(&format!(
                "harkroom: {label} 계정의 Claude Code 다. 뜨는 화면을 직접 고르고, 끝나면 /exit 로 나온다."
            ))
        ),
        "claude".to_string(),
        format!("rm -f {}", sh_quote(&attention.to_string_lossy())),
        // 막 만든 작업 폴더를 치운다. 비었을 때만 지워진다(`rmdir`) — 사람이 무언가 남겼으면 그대로 둔다.
        format!("cd / && rmdir {} 2>/dev/null", sh_quote(&work)),
        format!(
            "echo {}",
            sh_quote("harkroom: 끝났다. 이 창은 닫아도 된다 — 다음 턴부터 이 계정을 다시 쓴다.")
        ),
        String::new(),
    ]
    .join("\n")
}

/// TS `markClaudeWorkspaceTrusted` — 이 디렉터리를 그 계정이 **신뢰한 작업 폴더**로 적는다(없을 때만). 썼으면 참.
/// 쓰는 길과 쓰지 않는 때는 [`edit_global_config`] 와 같다.
pub fn mark_workspace_trusted(config_dir: &Path, workspace_dir: &Path) -> Result<bool, String> {
    let key = workspace_dir.to_string_lossy().into_owned();
    edit_global_config(config_dir, |doc| {
        let mut projects = doc
            .get("projects")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut entry = projects
            .get(&key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if entry.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
            return false;
        }
        entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        projects.insert(key.clone(), Value::Object(entry));
        doc.insert("projects".into(), Value::Object(projects));
        true
    })
}

/// `base` 아래 `session-<무작위>` 빈 폴더를 0700 으로 새로 만든다(TS `mkdtemp`). 있던 폴더는 쓰지 않는다 — `create_dir`
/// 가 이미 있으면 실패하므로 다른 이름으로 다시 한다.
fn make_session_dir(base: &Path) -> Result<PathBuf, String> {
    for _ in 0..8 {
        let name = format!(
            "session-{}",
            crate::endpoint::random_hex(6).map_err(|e| e.to_string())?
        );
        let dir = base.join(name);
        match harkroom_os::privfs::create_dir_private(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("터미널 작업 폴더를 만들지 못했다".into())
}

/// 계정 터미널을 연다(TS `ClaudeAccountsPort.openTerminal`). 없는 계정은 거절한다.
pub fn open_terminal(
    root: &Path,
    pool: &str,
    account: &str,
    open: &OpenInTerminal<'_>,
) -> Result<(), String> {
    let dir = under(root, &[pool, account])?;
    if !fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
        return Err(format!("계정이 없다: {pool}/{account}"));
    }
    let base = root.join(".terminal");
    harkroom_os::privfs::create_dir_all_private(&base).map_err(|e| e.to_string())?;
    let work_dir = make_session_dir(&base)?;
    // 폴더 신뢰 화면·첫 실행 화면이 먼저 뜨면 사람이 고쳐야 할 관문이 그 뒤에 가린다 — 미리 지난다.
    // 못 적었어도 터미널은 연다(TS `.catch(() => undefined)`).
    let _ = mark_account_gates(&dir);
    let _ = mark_workspace_trusted(&dir, &work_dir);
    let script = base.join(format!("{pool}-{account}.command"));
    let body = terminal_script(&dir, &work_dir, &format!("{pool}/{account}"));
    write_script(&script, &body)?;
    open(&script)
}

/// 스크립트를 내 것만 읽고 실행할 수 있게 쓴다(0700).
#[cfg(unix)]
fn write_script(script: &Path, body: &str) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o700)
        .open(script)
        .map_err(|e| e.to_string())?;
    f.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    drop(f);
    // 이미 있던 스크립트면 `mode` 가 안 먹는다 — 실행 권한을 다시 못박는다.
    fs::set_permissions(script, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
}

/// Windows 에는 실행 비트가 없다 — 비공개 DACL(내 SID + SYSTEM)로 쓴다. `.command` 를 여는 길은 macOS 전용이다.
#[cfg(windows)]
fn write_script(script: &Path, body: &str) -> Result<(), String> {
    let mut f = harkroom_os::privfs::open_truncate_private(script).map_err(|e| e.to_string())?;
    f.write_all(body.as_bytes()).map_err(|e| e.to_string())
}

/// 이 기기에서 로그인 창을 열 수 있나. 여는 길([`os_open_in_terminal`])이 macOS 의 `open` 하나뿐이다.
pub const CAN_OPEN_TERMINAL: bool = cfg!(target_os = "macos");

/// 로그인 창을 열지 못했다는 표지 — 거절 글의 맨 앞에 붙고, 화면이 이것을 보고 제 말로 바꿔 적는다. 창을 여는 데까지 가지 못한
/// 실패(폴더·스크립트를 못 만듦)에는 붙이지 않는다.
pub const LOGIN_TERMINAL_FAILED: &str = "login-terminal-failed";

/// 운영 배선: `open -a Terminal <스크립트>`(TS `nodeOpenInTerminal`).
pub fn os_open_in_terminal(script: &Path) -> Result<(), String> {
    let status = std::process::Command::new("open")
        .arg("-a")
        .arg("Terminal")
        .arg(script)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("open -a Terminal 실패: {status}"))
    }
}

#[cfg(test)]
#[path = "claude_terminal_tests.rs"]
mod tests;

/// 등록부의 터미널 로그인 하네스(H11c — opencode·kilo·pi·omp) 계정에 로그인 창을 연다. 계정 폴더가 없으면 만든다(0700).
///
/// [`open_terminal`] 과 같은 규율이다 — 경로는 `under` 로 잰 계정 디렉터리, 명령은 등록부의 고정 글자, 작업 폴더는
/// 열 때마다 새로 만든 빈 폴더다(pi 는 작업 폴더의 파일을 읽는 에이전트 화면이다). 하네스 홈 env 하나만 계정 폴더로 준다 —
/// `HOME` 은 바꾸지 않는다.
pub fn open_login_terminal(
    root: &Path,
    pool: &str,
    account: &str,
    harness: harkroom_accounts::AccountHarness,
    tool_dir: Option<&Path>,
    open: &OpenInTerminal<'_>,
) -> Result<(), String> {
    let spec = harness.spec();
    let harkroom_accounts::LoginKind::Terminal(command) = spec.login else {
        return Err(format!("{} 은 터미널 로그인 하네스가 아니다", spec.id));
    };
    let harkroom_accounts::HomeKind::Env(home_env) = spec.home;
    let dir = under(root, &[pool, account])?;
    let is_new = !dir.exists();
    harkroom_os::privfs::create_dir_all_private(&dir).map_err(|e| e.to_string())?;
    let opened = write_and_open_login(root, pool, account, &dir, home_env, tool_dir, command, open);
    if opened.is_err() && is_new {
        // 창이 안 열렸는데 폴더가 남으면 로그인한 적 없는 계정이 목록에 선다. 빈 폴더만 지운다.
        let _ = fs::remove_dir(&dir);
    }
    opened
}

#[allow(clippy::too_many_arguments)]
fn write_and_open_login(
    root: &Path,
    pool: &str,
    account: &str,
    dir: &Path,
    home_env: &str,
    tool_dir: Option<&Path>,
    command: &str,
    open: &OpenInTerminal<'_>,
) -> Result<(), String> {
    let base = root.join(".terminal");
    harkroom_os::privfs::create_dir_all_private(&base).map_err(|e| e.to_string())?;
    let work_dir = make_session_dir(&base)?;
    let script = base.join(format!("{pool}-{account}.command"));
    let body = login_script(
        dir,
        &work_dir,
        home_env,
        tool_dir,
        command,
        &format!("{pool}/{account}"),
    );
    // 계정 터미널과 같은 작성기 — 유닉스 0700 다시 못박기 · Windows 비공개 DACL.
    let opened = write_script(&script, &body)
        .and_then(|()| open(&script).map_err(|e| format!("{LOGIN_TERMINAL_FAILED}: {e}")));
    if opened.is_err() {
        // 스크립트가 돌지 않았으니 스스로 치우지 못한다. 작업 폴더는 비어 있을 때만 지운다.
        let _ = fs::remove_file(&script);
        let _ = fs::remove_dir(&work_dir);
    }
    opened
}

/// [`open_login_terminal`] 의 스크립트 — 하네스 홈 env 만 계정 폴더로 주고 등록부의 로그인 명령을 돌린다.
pub fn login_script(
    account_dir: &Path,
    work_dir: &Path,
    home_env: &str,
    tool_dir: Option<&Path>,
    command: &str,
    label: &str,
) -> String {
    let work = work_dir.to_string_lossy();
    let path =
        tool_dir.map(|d| format!("export PATH={}:\"$PATH\"", sh_quote(&d.to_string_lossy())));
    let mut lines = vec![
        "#!/bin/zsh -l".to_string(),
        format!("cd {} || exit 1", sh_quote(&work)),
        format!(
            "export {home_env}={}",
            sh_quote(&account_dir.to_string_lossy())
        ),
    ];
    lines.extend(path);
    if home_env == "GROK_HOME" {
        // 로그인하는 사이 판이 바뀌면 다음 턴이 막힌다. 러너 홈의 `auto_update = false` 는 계정 폴더에 없다.
        lines.push("export GROK_DISABLE_AUTOUPDATER=1".to_string());
    }
    lines.extend([
        format!(
            "echo {}",
            sh_quote(&format!(
                "harkroom: {label} 계정 로그인이다. 화면을 따라 로그인하고 끝나면 나온다(에이전트 화면이면 /login 뒤 /exit)."
            ))
        ),
        command.to_string(),
        format!("cd / && rmdir {} 2>/dev/null", sh_quote(&work)),
        format!(
            "echo {}",
            sh_quote("harkroom: 끝났다. 이 창은 닫아도 된다 — 계정 목록을 새로 고치면 로그인 상태가 보인다.")
        ),
        String::new(),
    ]);
    lines.join("\n")
}

#[cfg(test)]
mod h11c_login_tests {
    use super::*;

    #[test]
    fn login_script_sets_only_the_harness_home_and_runs_the_registry_command() {
        let s = login_script(
            Path::new("/r/team/a'1"),
            Path::new("/r/.terminal/s"),
            "XDG_DATA_HOME",
            None,
            "opencode auth login",
            "team/a1",
        );
        assert!(s.starts_with("#!/bin/zsh -l\n"));
        assert!(s.contains("export XDG_DATA_HOME='/r/team/a'\\''1'\n"));
        assert!(s.contains("\nopencode auth login\n"));
        assert!(!s.contains("export HOME"), "HOME 은 바꾸지 않는다");
        assert!(!s.contains("export PATH"));
        assert!(
            !s.contains("AUTOUPDATER"),
            "다른 하네스의 로그인은 그대로다"
        );
        // 하크룸이 받은 도구가 있으면 사람 PATH 의 옛 판보다 먼저 찾는다.
        let s = login_script(
            Path::new("/r/team/a1"),
            Path::new("/r/.terminal/s"),
            "GROK_HOME",
            Some(Path::new("/h/t o/bin")),
            "grok login",
            "team/a1",
        );
        assert!(s.contains("export PATH='/h/t o/bin':\"$PATH\"\n"), "{s}");
        assert!(s.find("export PATH").unwrap() < s.find("\ngrok login\n").unwrap());
        assert!(
            s.find("\nexport GROK_DISABLE_AUTOUPDATER=1\n").unwrap()
                < s.find("\ngrok login\n").unwrap()
        );
    }

    #[test]
    fn opens_login_terminal_for_terminal_harness_only() {
        let root = std::env::temp_dir().join(format!("hk-h11c-term-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let opened = std::cell::RefCell::new(Vec::<PathBuf>::new());
        let open = |p: &Path| {
            opened.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        use harkroom_accounts::AccountHarness as H;
        open_login_terminal(&root, "team", "a1", H::Pi, None, &open).unwrap();
        assert!(root.join("team/a1").is_dir(), "계정 폴더를 만든다");
        let body = fs::read_to_string(&opened.borrow()[0]).unwrap();
        assert!(body.contains("export PI_CODING_AGENT_DIR=") && body.contains("\npi\n"));
        assert!(open_login_terminal(&root, "team", "a1", H::Codex, None, &open).is_err());
        assert!(open_login_terminal(&root, "..", "a1", H::Kilo, None, &open).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_open_leaves_no_new_account_but_keeps_an_existing_one() {
        let root = std::env::temp_dir().join(format!("hk-login-fail-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("grok")).unwrap();
        use harkroom_accounts::AccountHarness as H;
        let fail = |_: &Path| Err("open failed".to_string());
        let run = |account: &str, open: &OpenInTerminal<'_>| {
            open_login_terminal(&root, "grok", account, H::Grok, None, open)
        };
        assert_eq!(
            run("a1", &fail).unwrap_err(),
            "login-terminal-failed: open failed"
        );
        assert!(!root.join("grok/a1").exists(), "새로 만든 폴더는 지운다");
        assert!(root.join("grok").is_dir(), "연결은 남는다");
        let left = || fs::read_dir(root.join(".terminal")).unwrap().count();
        assert_eq!(left(), 0, "스크립트와 작업 폴더를 남기지 않는다");
        run("b2", &|_: &Path| Ok(())).unwrap();
        let accounts = fs::read_dir(root.join("grok")).unwrap().count();
        assert_eq!(accounts, 1, "다시 누르면 계정은 하나다");
        assert_eq!(left(), 2, "열렸으면 스크립트와 작업 폴더가 있다");
        // 있던 계정은 비어 있어도 지우지 않는다.
        assert!(run("b2", &fail).is_err());
        assert!(root.join("grok/b2").is_dir());
        let _ = fs::remove_dir_all(&root);
    }
}
