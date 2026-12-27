//! 하네스가 이 워크스페이스를 **신뢰하도록** 미리 적어 둔다 — 정본 `packages/agent/src/workspaceTrust.ts` 의 이식(s8 B3c-2a).
//!
//! TUI 턴에서는 하네스가 워크스페이스 신뢰를 묻는다. 러너는 답할 수 없어 대화상자가 화면을 덮은 채 한도까지 매달리고,
//! 그 대화상자가 준비 표시(`❯`)를 담고 있어 프롬프트가 모달에 타이핑되기도 했다(2026-09-08). 신뢰가 여는 것은 그
//! 디렉터리의 project-local 설정 로드이고, 그 디렉터리는 **러너가 만들어 에이전트에게 준 워크스페이스**다 — 새 권한이 아니다.
//!
//! 모든 `ensure_*` 는 **실패를 삼킨다**(로그만). 못 적었으면 관문이 뜨고 준비 대기가 상한에서 사람을 부른다 — 그 실패가 이미 사실을 말한다.
//!
//! 어댑터 표에서 장부 자리를 고르는 일은 [`trust_target`](정본 `trustViaAdapter`, s8 B3e-7b)이 한다.
//! 이 모듈에 없는 것: 계정 관문 기록 `markClaudeAccountGates`(오퍼레이터 crate `claude_login::mark_account_gates` 에 있다 — 공유 자리는 B3d 때 정한다).
//! 아직 연결되지 않았다 — 오퍼레이터는 계속 node 러너를 띄운다.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value};

/// 신뢰 장부 하나 — 어느 파일에 어떤 형식으로 적는가. 어댑터 표의 `trust` 칸을 풀어 B3d 가 만든다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustTarget {
    /// claude `<config dir>/.claude.json` 의 `projects[dir].hasTrustDialogAccepted`.
    ClaudeJson(PathBuf),
    /// 기본 로그인(`CLAUDE_CONFIG_DIR` 없음) claude 의 장부 — **사람의 실제 `<home>/.claude.json`**. claude 는 config dir 이
    /// 없으면 `<home>/.claude/.claude.json` 이 아니라 이 파일을 읽는다. 쓰기는 [`edit_person_json`] 의 엄격한 길로만 한다.
    PersonClaudeJson(PathBuf),
    /// codex `<CODEX_HOME>/config.toml` 의 `[projects."<dir>"] trust_level`.
    CodexToml(PathBuf),
}

/// 0600 제자리 쓰기(TS `writeFile(path, …, { mode: 0o600 })` — 모드는 새로 만들 때만 걸린다).
fn write_0600(path: &Path, text: &str) -> io::Result<()> {
    let mut f = harkroom_os::privfs::open_truncate_private(path)?;
    f.write_all(text.as_bytes())
}

fn mkdir_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => fs::create_dir_all(p),
        _ => Ok(()),
    }
}

/// JSON 객체 문서를 읽는다. 없거나 깨졌거나 객체가 아니면 빈 문서(하네스가 나머지를 채운다).
fn read_object(path: &Path) -> Map<String, Value> {
    match fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn pretty(doc: Map<String, Value>) -> io::Result<String> {
    serde_json::to_string_pretty(&Value::Object(doc)).map_err(io::Error::other)
}

/// [`edit_person_json`] 의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonEdit {
    Written,
    /// 이미 그 값이라 쓰지 않았다.
    Unchanged,
    /// 링크·일반 파일 아님·못 읽음·깨짐·객체 아님, 또는 두 번 읽는 동안 하네스가 계속 고쳤다 — 쓰지 않았다.
    Skipped(&'static str),
}

/// 파일이 지금 어떤 모습인가 — 읽은 뒤 rename 직전까지 하네스가 고쳤는지 본다. 없으면 `None`.
fn stamp(path: &Path) -> io::Result<Option<(u64, Option<std::time::SystemTime>)>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some((m.len(), m.modified().ok()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn temp_beside(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.hk-{}-{nanos}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// **사람의 실제 설정 파일**(기본 로그인 `<home>/.claude.json`·`<home>/.claude/settings.json`)을 고친다. 하네스가 쉬지 않고
/// 고치는 파일이고 MCP 설정·계정 상태가 같이 산다(security T2 ①~④):
/// - 링크·일반 파일이 아니면 쓰지 않는다(rename 이 링크를 일반 파일로 바꾼다). 없으면 빈 문서로 새로 만든다.
/// - 못 읽거나 깨졌거나 객체가 아니면 **쓰지 않는다** — 빈 문서 위에 쓰면 사람 설정 전체가 덮인다.
/// - `edit` 가 `false` 면(이미 그 값) 쓰지 않는다. 다른 키·키 순서는 그대로다(`preserve_order`).
/// - 같은 폴더 임시 파일(0600, 새로 만듦) → rename. rename 직전에 크기·mtime 이 읽을 때와 다르면 한 번 다시 읽고 고친다.
///   두 번째도 다르면 쓰지 않는다.
pub fn edit_person_json(
    path: &Path,
    mut edit: impl FnMut(&mut Map<String, Value>) -> bool,
) -> io::Result<PersonEdit> {
    for _ in 0..2 {
        let before = stamp(path)?;
        let mut doc = match before {
            None => Map::new(),
            Some(_) => {
                let m = fs::symlink_metadata(path)?;
                if !m.file_type().is_file() {
                    return Ok(PersonEdit::Skipped("일반 파일이 아니다(링크 등)"));
                }
                let Ok(text) = fs::read_to_string(path) else {
                    return Ok(PersonEdit::Skipped("읽지 못했다"));
                };
                match serde_json::from_str::<Value>(&text) {
                    Ok(Value::Object(m)) => m,
                    _ => return Ok(PersonEdit::Skipped("JSON 객체가 아니다(깨졌거나 쓰는 중)")),
                }
            }
        };
        if !edit(&mut doc) {
            return Ok(PersonEdit::Unchanged);
        }
        let text = pretty(doc)?;
        mkdir_parent(path)?;
        let tmp = temp_beside(path);
        let wrote = (|| {
            let mut f = harkroom_os::privfs::create_new_private(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = wrote {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if stamp(path)? != before {
            let _ = fs::remove_file(&tmp);
            continue;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(PersonEdit::Written);
    }
    Ok(PersonEdit::Skipped("읽는 동안 하네스가 계속 고쳤다"))
}

/// 신뢰 한 칸을 문서에 넣는다. 이미 있으면 `false`. 다른 키·순서는 그대로다.
fn put_trust(doc: &mut Map<String, Value>, workspace_dir: &str) -> bool {
    // 꺼내지 않고 복사한다 — 같은 키에 다시 넣어야 하네스가 쓴 키 순서가 그대로 남는다.
    let mut projects = match doc.get("projects") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let mut entry = match projects.get(workspace_dir) {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    if entry.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
        return false;
    }
    entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
    projects.insert(workspace_dir.to_string(), Value::Object(entry));
    doc.insert("projects".into(), Value::Object(projects));
    true
}

fn person_edit_result(r: io::Result<PersonEdit>) -> io::Result<()> {
    match r? {
        PersonEdit::Skipped(why) => Err(io::Error::other(format!(
            "사람 설정 파일을 고치지 않았다 — {why}"
        ))),
        _ => Ok(()),
    }
}

/// 신뢰 칸을 적고 **남았는지 다시 읽어 본다** — 쓰는 사이 다른 쓰기가 끼면 칸이 사라질 수 있다.
///
/// 실측(2026-12-04): 한 계정에 턴 11개가 35초 안에 함께 떴다. 계정의 `.claude.json` 은 턴마다 러너가 신뢰를 적고 그 계정의
/// claude 들도 쉬지 않고 통째로 다시 쓴다. 한 턴의 칸만 사라져 그 턴의 claude 가 폴더 신뢰 확인창에 섰고 사람이 눌러야 했다
/// (그 칸은 러너가 적는 꼴이 아니라 claude 기본 꼴로 다시 생겼다 — 러너가 적은 칸이 지워졌다는 흔적).
/// 그래서 [`edit_person_json`](읽은 뒤 바뀌었으면 다시 읽기 · 임시 파일 → rename)으로 적고, 쓴 뒤 다시 읽어 칸이 없으면
/// 조금 쉬었다 다시 적는다. 다시 읽기만으로는 **읽은 뒤에** 덮이는 것을 못 잡는다 — 부르는 쪽이 [`trust_lock`] 을 쥐고 부른다.
/// `Ok(true)` 는 이번에 적었다, `Ok(false)` 는 이미 적혀 있었다. 끝내 못 적으면 마지막 까닭을 돌려준다.
fn trust_claude_json(
    workspace_dir: &str,
    path: &Path,
    mut after_write: impl FnMut(&Path),
) -> io::Result<Result<bool, &'static str>> {
    let mut why = "";
    for attempt in 0..TRUST_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(TRUST_RETRY_GAP);
        }
        match edit_person_json(path, |doc| put_trust(doc, workspace_dir))? {
            PersonEdit::Unchanged => return Ok(Ok(attempt > 0)),
            PersonEdit::Written => {
                after_write(path);
                if is_trusted(path, workspace_dir) {
                    return Ok(Ok(true));
                }
                why = "적은 뒤 다른 쓰기가 신뢰 칸을 지웠다";
            }
            PersonEdit::Skipped(w) => {
                why = w;
                // 링크·일반 파일 아님은 기다려도 안 바뀐다 — 다시 적어 보지 않는다(쉬는 만큼 턴이 늦어진다).
                if fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file()) {
                    break;
                }
            }
        }
    }
    Ok(Err(why))
}

/// 신뢰를 다시 적어 볼 횟수와 그 사이 쉼 — 하네스가 설정을 통째로 다시 쓰는 데 걸리는 시간보다 길게.
const TRUST_ATTEMPTS: usize = 3;
const TRUST_RETRY_GAP: std::time::Duration = std::time::Duration::from_millis(150);

/// 신뢰를 적는 동안 쥘 claude 설정 잠금([`crate::claude_config_lock`]). 이미 적혀 있거나 일반 파일이 아니면(쓰지 않을 것이다)
/// 잡지 않는다. 못 잡으면 로그만 남기고 잠금 없이 적는다 — 확인창이 뜰 수는 있어도 턴을 막지는 않는다.
fn trust_lock(path: &Path, workspace_dir: &str) -> Option<crate::claude_config_lock::ConfigLock> {
    if is_trusted(path, workspace_dir)
        || fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file())
        || mkdir_parent(path).is_err()
    {
        return None;
    }
    let lock = crate::claude_config_lock::ConfigLock::acquire(path);
    if lock.is_none() {
        eprintln!("[workspaceTrust] claude 설정 잠금을 잡지 못했다 — 잠금 없이 신뢰를 적는다");
    }
    lock
}

/// 지금 파일에 이 작업 폴더의 신뢰 칸이 있나.
fn is_trusted(path: &Path, workspace_dir: &str) -> bool {
    read_object(path)
        .get("projects")
        .and_then(|p| p.get(workspace_dir))
        .and_then(|e| e.get("hasTrustDialogAccepted"))
        == Some(&Value::Bool(true))
}

/// 기본 로그인 claude 의 신뢰 — 사람의 `<home>/.claude.json` 에 **이 작업 폴더 한 칸만**, 엄격한 길로 적는다.
/// 못 적으면(링크·깨짐·계속 고쳐짐) 쓰지 않고 까닭을 돌려준다 — 사람 설정 위에 빈 문서를 쓰지 않는다.
pub fn trust_for_claude_person(workspace_dir: &str, path: &Path) -> io::Result<()> {
    let _lock = trust_lock(path, workspace_dir);
    match trust_claude_json(workspace_dir, path, |_| {})? {
        Ok(_) => Ok(()),
        Err(why) => Err(io::Error::other(format!(
            "사람 설정 파일을 고치지 않았다 — {why}"
        ))),
    }
}

/// TS `trustForClaude` — 계정 폴더(격리)의 `.claude.json`. **이미 적혀 있으면 쓰지 않는다**(같은 파일을 보는 하네스와 경합하고,
/// 하네스의 다른 상태를 덮을 위험). 같은 계정의 다른 턴·claude 와 함께 쓰는 파일이라 [`trust_claude_json`] 의 길로 적는다.
/// 그 길로 끝내 못 적으면(링크·깨진 파일 등) 옛 길로 물러선다 — 격리 폴더라 깨진 파일은 최소 문서로 시작한다.
pub fn trust_for_claude(workspace_dir: &str, path: &Path) -> io::Result<()> {
    trust_for_claude_with(workspace_dir, path, |_| {})
}

fn trust_for_claude_with(
    workspace_dir: &str,
    path: &Path,
    after_write: impl FnMut(&Path),
) -> io::Result<()> {
    let _lock = trust_lock(path, workspace_dir);
    if trust_claude_json(workspace_dir, path, after_write)?.is_ok() {
        return Ok(());
    }
    let mut doc = read_object(path);
    if !put_trust(&mut doc, workspace_dir) {
        return Ok(());
    }
    mkdir_parent(path)?;
    // 0600 — 이 파일에는 MCP 설정과 사용 통계가 함께 산다.
    write_0600(path, &pretty(doc)?)
}

/// TS `trustForCodex` — TOML 파서 없이 **없으면 덧붙인다**(격리 홈의 파일이라 우리가 적은 것과 하네스의 UI 상태뿐이다).
/// 경로는 TOML 기본 문자열 `"…"` 안에 그대로 들어가므로 `"`·`\`·제어 문자(개행 포함)가 있으면 적지 않고 거절한다 —
/// 그런 경로는 다른 절·키를 끼워 넣을 수 있다(security B3d 낮음, 정본은 거르지 않는다).
pub fn trust_for_codex(workspace_dir: &str, path: &Path) -> io::Result<()> {
    if workspace_dir
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "작업 폴더 경로에 따옴표·역슬래시·제어 문자가 있어 codex 신뢰를 적지 않는다",
        ));
    }
    let header = format!("[projects.\"{workspace_dir}\"]");
    edit_codex_config(path, |text| {
        if text.contains(&header) {
            return None;
        }
        let sep = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        Some(format!(
            "{text}{sep}\n{header}\ntrust_level = \"trusted\"\n"
        ))
    })
}

fn config_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    // 아무도 안 쥔 자물쇠는 걷는다(TS 가 끝난 약속을 지도에서 지우는 것과 같은 일).
    map.retain(|_, l| Arc::strong_count(l) > 1);
    map.entry(path.to_path_buf()).or_default().clone()
}

/// TS `editCodexConfig` — codex 홈 `config.toml` 고치기를 이 러너 안에서 **한 줄로 세운다**(같은 에이전트의 턴들이 동시에
/// 신뢰·hook 신뢰를 적는다 — 읽고 쓰는 사이에 다른 쓰기가 끼면 앞 턴이 적은 절이 사라진다). 쓰기는 임시 파일 + rename 이라
/// codex 가 반쯤 쓴 파일을 읽지 않는다. `edit` 가 `None` 이거나 같은 글이면 쓰지 않는다.
pub fn edit_codex_config(path: &Path, edit: impl FnOnce(&str) -> Option<String>) -> io::Result<()> {
    let lock = config_lock(path);
    let _held = lock.lock().unwrap_or_else(|p| p.into_inner());
    let text = fs::read_to_string(path).unwrap_or_default();
    let Some(out) = edit(&text) else {
        return Ok(());
    };
    if out == text {
        return Ok(());
    }
    mkdir_parent(path)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = PathBuf::from(format!(
        "{}.{}.{nanos}.tmp",
        path.to_string_lossy(),
        std::process::id()
    ));
    write_0600(&tmp, &out)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// TS `acceptDangerousModeForClaude` — bypassPermissions 경고 화면을 미리 지나 둔다. 기본 경로는 아니다(harkroom `auto` 는
/// claude `auto` 로 번역된다); 사람이 터미널에서 bypass 로 올려 쓸 때 세션이 경고 화면에서 멈추지 않게 남긴다.
/// 계정 단위(`settings.json`)다. 이미 적혀 있으면 쓰지 않는다.
pub fn accept_dangerous_mode_for_claude(config_dir: &Path) -> io::Result<()> {
    let path = config_dir.join("settings.json");
    let mut doc = read_object(&path);
    if doc.get("skipDangerousModePermissionPrompt") == Some(&Value::Bool(true)) {
        return Ok(());
    }
    doc.insert(
        "skipDangerousModePermissionPrompt".into(),
        Value::Bool(true),
    );
    mkdir_parent(&path)?;
    write_0600(&path, &pretty(doc)?)
}

/// 기본 로그인 bypass 수락 — 사람의 `settings.json` 에 키 하나만, 엄격한 길([`edit_person_json`])로.
pub fn accept_dangerous_mode_person(path: &Path) -> io::Result<()> {
    person_edit_result(edit_person_json(path, |doc| {
        if doc.get("skipDangerousModePermissionPrompt") == Some(&Value::Bool(true)) {
            return false;
        }
        doc.insert(
            "skipDangerousModePermissionPrompt".into(),
            Value::Bool(true),
        );
        true
    }))
}

/// TS `ACCOUNT_SETTINGS_KEEP_KEYS` — 풀 계정 settings 에서 **남길** 키(허용 목록). 나머지는 지운다.
pub const ACCOUNT_SETTINGS_KEEP_KEYS: [&str; 4] = [
    "theme",
    "tui",
    "skipDangerousModePermissionPrompt",
    "enabledPlugins",
];

/// TS `scrubAccountPermissionSettings` — 풀 계정 config 의 settings 를 허용 목록으로 걷는다(권한은 서버 grant 로만 들어온다).
///
/// - 일반 파일이 아니면(링크·디렉터리) **따라가지 않고** 건너뛴다 — 사람의 `~/.claude/settings.json` 을 가리키는 링크일 수 있다.
/// - 깨진 파일·객체 아닌 문서는 고치지 않는다(claude 도 못 읽는다).
///
/// 지운 것을 `<경로>#<키>` 로 돌려준다(로그·시험용).
pub fn scrub_account_permission_settings(config_dir: &Path) -> io::Result<Vec<String>> {
    let mut removed = Vec::new();
    for name in ["settings.json", "settings.local.json"] {
        let path = config_dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_file() => {}
            Ok(_) => {
                eprintln!(
                    "[workspaceTrust] 계정 설정이 일반 파일이 아니다(링크·디렉터리) — 따라가지 않고 건너뛴다: {}",
                    path.display()
                );
                continue;
            }
            Err(_) => continue,
        }
        let Some(Value::Object(mut rec)) = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let drop: Vec<String> = rec
            .keys()
            .filter(|k| !ACCOUNT_SETTINGS_KEEP_KEYS.contains(&k.as_str()))
            .cloned()
            .collect();
        if drop.is_empty() {
            continue;
        }
        for k in &drop {
            rec.remove(k);
        }
        write_0600(&path, &pretty(rec)?)?;
        let shown = path.display().to_string();
        removed.extend(drop.iter().map(|k| format!("{shown}#{k}")));
        eprintln!(
            "[workspaceTrust] 계정 설정에서 허용 목록 밖 키를 지웠다({}) — 권한은 서버 승인으로만 들어온다: {shown}",
            drop.join(", ")
        );
    }
    Ok(removed)
}

/// TS `ensureDangerousModeAccepted` 의 앞 두 걸음 — claude 만, PTY 를 띄우기 전에. 실패는 로그만 남긴다.
///
/// `claude_config_dir` 가 `None` 이면 시스템 기본(`~/.claude`) — 사람이 평소 쓰는 설정이라 bypass 기록만 하고 **걷지 않는다.**
/// 세 번째 걸음(계정 관문 `markClaudeAccountGates`)은 B3d 가 이 뒤에 잇는다(모듈 머리 주석).
pub fn ensure_dangerous_mode_accepted(
    harness: &str,
    claude_config_dir: Option<&Path>,
    home: &Path,
) {
    if harness != "claude-code" {
        return;
    }
    ensure_bypass_accepted(harness, claude_config_dir, home);
    let Some(pool_dir) = claude_config_dir else {
        return;
    };
    if let Err(e) = scrub_account_permission_settings(pool_dir) {
        eprintln!(
            "[workspaceTrust] 계정 설정 권한 키 걷기 실패(턴은 계속한다 — argv 의 Edit deny 와 분류기가 남는다): {e}"
        );
    }
}

/// [`ensure_dangerous_mode_accepted`] 의 첫 걸음만 — bypass 수락 기록(`settings.json`). claude 만, 실패는 로그만.
/// 턴 준비([`prepare_harness_gates`])는 지금 이것만 부른다 — 풀 계정 설정 걷기와 계정 관문은 계정 풀(L3c-3)이 잇는다.
pub fn ensure_bypass_accepted(harness: &str, claude_config_dir: Option<&Path>, home: &Path) {
    if harness != "claude-code" {
        return;
    }
    // 기본 로그인의 `<home>/.claude/settings.json` 은 사람의 파일이라 엄격한 길로 적는다(security T2 ①②).
    let res = match claude_config_dir {
        Some(dir) => accept_dangerous_mode_for_claude(dir),
        None => accept_dangerous_mode_person(&home.join(".claude").join("settings.json")),
    };
    if let Err(e) = res {
        eprintln!(
            "[workspaceTrust] bypassPermissions 수락 기록 실패(턴은 계속한다 — 경고 화면이 뜨면 준비 대기가 상한에서 사람을 부른다): {e}"
        );
    }
}

/// 턴 준비 관문 — **PTY 를 띄우기 전, 시도마다** 그 시도의 계정 폴더로 부른다(정본 `mentionTurn.ts` 의 차례: 신뢰 → bypass).
/// 신뢰는 이 턴의 작업 폴더 **하나만** 적는다. codex 홈을 따로 받지 않았으면 codex 가 실제로 읽는 `<home>/.codex` 다.
/// 실패는 모두 로그만 남기고 턴은 계속한다(경로·값은 로그에 싣지 않는다).
/// 지금 하지 않는 것: 풀 계정 설정 걷기(`scrub_account_permission_settings`)·계정 관문(`hasCompletedOnboarding`) — L3c-3.
pub fn prepare_harness_gates(
    harness: crate::adapter::AgentHarness,
    workspace_dir: &str,
    claude_config_dir: Option<&Path>,
    codex_home: Option<&Path>,
    home: &Path,
) {
    // 상대 경로면(집을 모르는 짓개·빈 작업 폴더) 아무것도 적지 않는다 — 실행 폴더 아래에 장부를 만들지 않는다.
    if !home.is_absolute() || !Path::new(workspace_dir).is_absolute() {
        eprintln!(
            "[workspaceTrust] 집 또는 작업 폴더가 절대 경로가 아니라 신뢰·bypass 기록을 건너뛴다(턴은 계속한다)"
        );
        return;
    }
    let codex = codex_home
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".codex"));
    // 신뢰는 사람의 실제 설정에도 적힌다 — 작업 폴더(또는 그 실제 경로)가 루트·집·집의 상위면 그 넓은 자리를 신뢰로 열게
    // 되므로 **두 키 모두** 적지 않는다(띄우기 검사보다 먼저 돈다, T4b security 막음 1).
    if trust_too_wide(Path::new(workspace_dir), home) {
        eprintln!(
            "[workspaceTrust] 작업 폴더가 루트·집·집의 상위라 신뢰를 적지 않는다(턴은 계속한다 — 띄우기 검사가 거른다)"
        );
        ensure_bypass_accepted(harness.as_str(), claude_config_dir, home);
        return;
    }
    ensure_workspace_trusted_via_adapter(harness, workspace_dir, claude_config_dir, &codex, home);
    // 하네스는 작업 폴더를 **실제 경로**로 풀어 신뢰를 찾는다(macOS `/tmp` → `/private/tmp`, 심링크가 섞인 집 등) — 풀린 경로가
    // 다르면 그 키로도 적는다(같은 폴더 하나, 새 폴더를 열지 않는다). 못 풀면 적어 둔 키 하나로 둔다.
    if let Some(real) = real_path_if_different(workspace_dir) {
        ensure_workspace_trusted_via_adapter(harness, &real, claude_config_dir, &codex, home);
    }
    ensure_bypass_accepted(harness.as_str(), claude_config_dir, home);
}

/// 신뢰로 열기엔 너무 넓은 자리인가 — 그 경로나 실제 경로가 루트이거나, 집(그 실제 경로 포함)이거나 집의 상위.
pub fn trust_too_wide(workspace_dir: &Path, home: &Path) -> bool {
    let mut paths = vec![workspace_dir.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(workspace_dir) {
        paths.push(real);
    }
    let mut homes = vec![home.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(home) {
        homes.push(real);
    }
    paths
        .iter()
        .any(|p| p.parent().is_none() || homes.iter().any(|h| h.starts_with(p)))
}

/// 작업 폴더의 실제 경로 — 적어 둔 경로와 다를 때만(같거나 못 풀면 `None`).
pub fn real_path_if_different(workspace_dir: &str) -> Option<String> {
    let real = std::fs::canonicalize(workspace_dir).ok()?;
    let real = real.to_str()?.to_string();
    (real != workspace_dir).then_some(real)
}

/// TS `ensureWorkspaceTrusted` — 이 턴의 워크스페이스를 하네스가 신뢰하게 한다. **PTY 를 띄우기 전에** 부른다.
/// `target` 이 `None` 이면 그 하네스에는 신뢰 관문이 없다(opencode 등) — 아무것도 쓰지 않는다. 실패는 로그만.
pub fn ensure_workspace_trusted(workspace_dir: &str, target: Option<&TrustTarget>) {
    let res = match target {
        None => return,
        Some(TrustTarget::ClaudeJson(p)) => trust_for_claude(workspace_dir, p),
        Some(TrustTarget::PersonClaudeJson(p)) => trust_for_claude_person(workspace_dir, p),
        Some(TrustTarget::CodexToml(p)) => trust_for_codex(workspace_dir, p),
    };
    if let Err(e) = res {
        eprintln!(
            "[workspaceTrust] 작업 폴더 신뢰 기록 실패(턴은 계속한다 — 대화상자가 뜨면 준비 대기가 상한에서 실패한다): {e}"
        );
    }
}

/// TS `trustViaAdapter` — 장부의 자리와 형식을 **어댑터 표**(`adapter.rs` 의 `trust` 칸)에서 고른다. 하네스 이름으로 갈리지 않으므로
/// 새 하네스는 표만 채우면 된다. `Ok(None)` 은 그 하네스에 신뢰 관문이 없다는 뜻이다(opencode·pi 등 — 아무것도 쓰지 않는다).
/// `claude_config_dir` 가 없으면 정본처럼 `<home>/.claude` 를 뿌리로 쓴다. 어댑터가 없는 하네스는 `Unsupported`.
pub fn trust_target(
    harness: crate::adapter::AgentHarness,
    claude_config_dir: Option<&Path>,
    codex_home: &Path,
    home: &Path,
) -> Result<Option<TrustTarget>, crate::adapter::Unsupported> {
    use crate::adapter::{TrustKind, TrustRoot, adapter_for};
    let Some(ledger) = adapter_for(harness)?.trust else {
        return Ok(None);
    };
    // config dir 이 없으면(기본 로그인) claude 는 `<home>/.claude.json` 을 읽는다 — `<home>/.claude/.claude.json` 이 아니다
    // (claude 의 전역 설정 = `join(configDir || homedir, ".claude.json")`). 그 파일은 사람의 것이라 엄격한 길로 적는다.
    let person = matches!(ledger.root, TrustRoot::AccountConfigDir) && claude_config_dir.is_none();
    let root = match ledger.root {
        TrustRoot::AccountConfigDir => claude_config_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.to_path_buf()),
        TrustRoot::CodexHome => codex_home.to_path_buf(),
    };
    let path = root.join(ledger.file);
    Ok(Some(match ledger.kind {
        TrustKind::ClaudeJson if person => TrustTarget::PersonClaudeJson(path),
        TrustKind::ClaudeJson => TrustTarget::ClaudeJson(path),
        TrustKind::CodexToml => TrustTarget::CodexToml(path),
    }))
}

/// 어댑터 표로 장부를 고른 뒤 [`ensure_workspace_trusted`] 로 적는다(정본 `ensureWorkspaceTrusted` → `trustViaAdapter`).
/// **PTY 를 띄우기 전에** 부른다. 실패(어댑터 없음 포함)는 정본처럼 로그만 남기고 턴은 계속한다.
pub fn ensure_workspace_trusted_via_adapter(
    harness: crate::adapter::AgentHarness,
    workspace_dir: &str,
    claude_config_dir: Option<&Path>,
    codex_home: &Path,
    home: &Path,
) {
    match trust_target(harness, claude_config_dir, codex_home, home) {
        Ok(t) => ensure_workspace_trusted(workspace_dir, t.as_ref()),
        Err(e) => eprintln!(
            "[workspaceTrust] 작업 폴더 신뢰 기록 실패(턴은 계속한다 — 대화상자가 뜨면 준비 대기가 상한에서 실패한다): {e}"
        ),
    }
}

#[cfg(test)]
#[path = "workspace_trust_tests.rs"]
mod tests;
