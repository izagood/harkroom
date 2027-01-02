//! 쓰지 않을 때 자동 업데이트 — Rust 쪽 절반(macOS). 웹뷰 쪽은 `src/lib/idleUpdate.ts`.
//!
//! - **박자**: 숨거나 가려진 웹뷰는 타이머가 멎는다. 1분마다 여기서 이벤트를 보내 웹뷰가 판정하게 한다.
//! - **에이전트 턴**: 재시작한 앱은 옛 판 오퍼레이터를 내리고 새로 띄운다(`daemon_client::should_retire_daemon`). 러너는 살아남아
//!   턴을 마저 끝내도록 되어 있지만, 그 교체를 도는 턴 위에서 하지 않는다. 읽지 못했거나 낡은 값은 **돌고 있는 것으로** 본다.
//! - **설치**: 내려받은 뒤, 바꾸기 직전에 한 번 더 본다. 관리자 암호를 물어야 하는 자리면 하지 않는다 — 아무도 없는 화면에 암호 창을
//!   띄우지 않는다.
//! - **조용한 재시작**: 표지를 남겨 새 앱이 앞으로 나오지 않게 하고, 숨겨 둔 창은 숨긴 채로 둔다. 다시 여는 창도 뒤에서 연다.
//! - **기록**: 판정이 바뀔 때마다 앱 데이터 폴더의 `idle-update.log` 에 한 줄(JSON). 웹뷰가 준 낱말은 모양을 가려 받는다 —
//!   글 내용이 섞여 들 수 없게.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_updater::Update;

use crate::{app_windows, community_root, daemon_client, update_channel};

pub const TICK_EVENT: &str = "idle-update://tick";
const TICK: Duration = Duration::from_secs(60);
/// 오퍼레이터는 10초마다 장부의 자기 줄을 고친다. 이보다 오래됐으면 모르는 것이다.
const ROW_FRESH_MS: u64 = 60_000;
const QUIET_FILE: &str = "restart-quiet";
const QUIET_FRESH_S: u64 = 120;
const LOG_FILE: &str = "idle-update.log";
/// 넘으면 앞 것을 `.1` 로 밀어 둔다 — 두 벌을 합쳐 이 값의 두 배를 넘지 않는다.
const LOG_MAX: u64 = 256 * 1024;
/// 한 줄에 적는 까닭의 수. 창이 아주 많아도 줄이 끝없이 길어지지 않는다.
const LOG_ITEMS: usize = 200;

/// 내려받아 서명까지 확인한 판. 바꾸기 전에 다시 볼 것이 있어 내려받기와 설치를 나눈다.
#[derive(Default)]
pub struct Downloaded(Mutex<Option<(Update, Vec<u8>)>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Agents {
    Idle,
    Busy,
    /// 읽지 못했다 — 부르는 쪽은 `Busy` 와 같게 다룬다.
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleUpdateState {
    supported: bool,
    agents: Agents,
    /// 떠 있는 창의 라벨 전부 — 화면의 장부에 없는 창이 있으면 상태를 모르는 것이다.
    windows: Vec<String>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: 신호 0 은 아무것도 보내지 않고 그 pid 가 있는지만 본다.
    pid > 0 && unsafe { libc::kill(pid, 0) == 0 }
}
#[cfg(not(unix))]
fn alive(_pid: i64) -> bool {
    true
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// 이 앱의 오퍼레이터들(커뮤니티마다 하나)이 쥔 턴. `roots` 는 오퍼레이터 뿌리, `slots` 는 기기 공용 턴 장부(`turn-slots.json`).
fn agents_at(roots: &[PathBuf], slots: &Path, now: u64, alive: impl Fn(i64) -> bool) -> Agents {
    let ledger = read_json(slots);
    let rows = ledger.as_ref().and_then(|v| v.get("rows")).and_then(Value::as_array);
    for root in roots {
        let dir = root.join("operator");
        // 회수 중 러너 — 앞 판에서 넘어온 턴을 아직 끝내는 중이다. 턴 장부에는 안 보일 수 있다.
        // 살아 있는 러너 가운데 가장 먼저 뜬 시각. 시각이 없는 러너는 0 — 언제나 오퍼레이터보다 먼저다.
        let mut oldest_runner: Option<u64> = None;
        let runners_file = dir.join("runners-v1.json");
        if runners_file.exists() {
            let Some(file) = read_json(&runners_file) else { return Agents::Unknown };
            let Some(runners) = file.get("runners").and_then(Value::as_array) else { return Agents::Unknown };
            for r in runners.iter().filter(|r| r.get("pid").and_then(Value::as_i64).is_some_and(&alive)) {
                if r.get("retiring").is_some_and(|x| !x.is_null()) {
                    return Agents::Busy;
                }
                let started = r.get("startedAtMs").and_then(Value::as_u64).unwrap_or(0);
                oldest_runner = Some(oldest_runner.map_or(started, |o| o.min(started)));
            }
        }
        let pid_file = dir.join("operator-v1.pid");
        if !pid_file.exists() {
            // 오퍼레이터 없이 살아 있는 러너의 턴은 장부로 알 수 없다(아래도 같다).
            if oldest_runner.is_some() {
                return Agents::Unknown;
            }
            continue;
        }
        let Some(operator) = read_json(&pid_file) else { return Agents::Unknown };
        let Some(pid) = operator.get("pid").and_then(Value::as_i64) else { return Agents::Unknown };
        if !alive(pid) {
            if oldest_runner.is_some() {
                return Agents::Unknown;
            }
            continue;
        }
        // 오퍼레이터가 죽었다 다시 뜨면 살아 있던 러너를 이어받지만, 그 러너가 이미 돌리던 턴은 자기 줄에 세지 않는다.
        let started = operator.get("startedAtMs").and_then(Value::as_u64);
        if oldest_runner.is_some_and(|r| started.is_none_or(|s| r < s)) {
            return Agents::Unknown;
        }
        let row = rows.and_then(|a| a.iter().find(|r| r.get("pid").and_then(Value::as_i64) == Some(pid)));
        let held = row.and_then(|r| r.get("held")).and_then(Value::as_u64);
        let at = row.and_then(|r| r.get("at")).and_then(Value::as_u64);
        match (held, at) {
            (Some(held), _) if held > 0 => return Agents::Busy,
            (Some(_), Some(at)) if now.saturating_sub(at) < ROW_FRESH_MS => {}
            // 등록 전 오퍼레이터는 서버에 붙지 않아 턴을 받지 않고, 자기 줄도 뜰 때 한 번만 적는다.
            (Some(_), _) if oldest_runner.is_none() && !registered(&dir) => {}
            _ => return Agents::Unknown,
        }
    }
    Agents::Idle
}

fn agents(app: &AppHandle) -> Agents {
    let (Ok(data), Ok(home)) = (app.path().app_data_dir(), app.path().home_dir()) else {
        return Agents::Unknown;
    };
    let Ok(roots) = community_root::all_roots(&daemon_client::app_data_root(&data)) else {
        return Agents::Unknown;
    };
    agents_at(&roots, &home.join(".harkroom-agent").join("turn-slots.json"), now_ms(), alive)
}

/// 관리자 암호 없이 바꿀 수 있는 `.app` 안에서 도는가.
#[cfg(target_os = "macos")]
fn replaceable() -> bool {
    let Some(bundle) = std::env::current_exe().ok().and_then(|exe| crate::restart_front::bundle_root(&exe)) else {
        return false;
    };
    let writable = |p: &Path| {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: 널로 끝나는 경로 하나를 넘기고 접근 가능 여부만 받는다.
        std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 })
    };
    writable(&bundle) && bundle.parent().is_some_and(writable)
}
#[cfg(not(target_os = "macos"))]
fn replaceable() -> bool {
    false
}

/// 1분마다 웹뷰를 깨운다. 바꿀 수 없는 자리(개발 빌드·다른 OS)면 세우지 않는다.
pub fn spawn_tick(app: &AppHandle) {
    if !replaceable() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(TICK);
        let _ = app.emit_to(app_windows::MAIN_LABEL, TICK_EVENT, ());
    });
}

#[tauri::command(async)]
pub fn idle_update_state(app: AppHandle) -> IdleUpdateState {
    IdleUpdateState {
        supported: replaceable(),
        agents: agents(&app),
        windows: app.webview_windows().into_keys().collect(),
    }
}

/// 판정 한 줄을 남긴다. `result`·`blockers` 는 정해진 낱말(`main:reading`)이고 `found` 는 찾은 판이다.
#[tauri::command(async)]
pub fn idle_update_note(app: AppHandle, result: String, found: Option<String>, blockers: Vec<String>) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let running = app.package_info().version.to_string();
    let line = note_line(&local_time(), &running, &result, found.as_deref(), &blockers).ok_or("not a verdict")?;
    append_log(&dir, &line, LOG_MAX).map_err(|e| e.to_string())
}

/// 글이 섞여 들 수 없는 모양만 받는다 — 짧은 소문자 낱말과 판 번호.
fn note_line(at: &str, running: &str, result: &str, found: Option<&str>, blockers: &[String]) -> Option<String> {
    let word = |s: &str| {
        !s.is_empty() && s.len() <= 48 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b':')
    };
    let version = |s: &str| s.len() <= 48 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b));
    if !word(result) || !found.is_none_or(version) || blockers.len() > LOG_ITEMS || !blockers.iter().all(|b| word(b)) {
        return None;
    }
    Some(serde_json::json!({ "at": at, "running": running, "found": found, "result": result, "blockers": blockers }).to_string())
}

fn append_log(dir: &Path, line: &str, max: u64) -> std::io::Result<()> {
    use std::io::Write;
    let file = dir.join(LOG_FILE);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() + line.len() as u64 >= max) {
        std::fs::rename(&file, dir.join(format!("{LOG_FILE}.1")))?;
    }
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(&file)?, "{line}")
}

/// 이 기기의 시각, 시간대까지(`2027-01-02T13:14:32+0900`).
#[cfg(unix)]
fn local_time() -> String {
    let now = (now_ms() / 1000) as libc::time_t;
    let mut buf = [0u8; 40];
    // SAFETY: 모두 이 함수의 지역 값이고, 길이를 넘겨 그 안에만 쓴다. 형식 글은 널로 끝난다.
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%dT%H:%M:%S%z".as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}
#[cfg(not(unix))]
fn local_time() -> String {
    now_ms().to_string()
}

/// 화면이 본 `(channel, version)` 을 내려받아 쥔다. 설치하지 않는다.
#[tauri::command]
pub async fn idle_update_download(
    pending: State<'_, update_channel::PendingUpdate>,
    held: State<'_, Downloaded>,
    channel: String,
    version: String,
) -> Result<(), String> {
    let update = update_channel::pending_for(&pending, &channel, &version)?;
    let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    *held.0.lock().map_err(|e| e.to_string())? = Some((update, bytes));
    Ok(())
}

/// 쥔 판으로 바꾼다. 턴이 돌고 있으면 버리고 `false`. 바꾼 뒤 재시작은 웹뷰가 부른다.
#[tauri::command(async)]
pub fn idle_update_apply(app: AppHandle, window: WebviewWindow, held: State<'_, Downloaded>) -> Result<bool, String> {
    let (update, bytes) =
        held.0.lock().map_err(|e| e.to_string())?.take().ok_or_else(|| "nothing was downloaded".to_string())?;
    if !replaceable() || agents(&app) != Agents::Idle {
        return Ok(false);
    }
    let shown = window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let front = shown && app_is_active();
    update.install(bytes).map_err(|e| e.to_string())?;
    // 하크룸을 맨 앞에 둔 채 자리를 비웠으면 표지를 남기지 않는다 — 수동 설치처럼 앞으로 돌아온다.
    if !front {
        mark_quiet(&dir, shown, now_ms() / 1000);
    }
    Ok(true)
}

/// 내려받은 것을 버린다(그 사이 사람이 돌아왔다).
#[tauri::command]
pub fn idle_update_discard(held: State<'_, Downloaded>) {
    if let Ok(mut h) = held.0.lock() {
        *h = None;
    }
}

/// 이 앱이 지금 맨 앞 앱인가.
#[cfg(target_os = "macos")]
pub fn app_is_active() -> bool {
    use objc2::{class, msg_send, runtime::AnyObject};
    // SAFETY: NSRunningApplication 은 어느 스레드에서나 읽을 수 있다. 널이면 읽지 않는다.
    unsafe {
        let me: *mut AnyObject = msg_send![class!(NSRunningApplication), currentApplication];
        !me.is_null() && msg_send![me, isActive]
    }
}
#[cfg(not(target_os = "macos"))]
pub fn app_is_active() -> bool {
    false
}

fn mark_quiet(dir: &Path, shown: bool, now: u64) {
    let word = if shown { "shown" } else { "hidden" };
    if let Err(e) = std::fs::write(dir.join(QUIET_FILE), format!("{word} {now}")) {
        eprintln!("harkroom: 조용한 재시작 표지를 못 적었다 — {e}");
    }
}

/// 옛 앱: 지금 끝나는 것이 조용한 재시작인가(표지는 새 앱이 읽도록 둔다).
pub fn is_quiet(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(QUIET_FILE)).is_ok_and(|t| parse_quiet(&t, now_ms() / 1000).is_some())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quiet {
    /// 재시작 전에 메인 창이 보였는가.
    pub shown: bool,
}

/// 새 앱: 표지를 읽고 지운다.
pub fn take_quiet(dir: &Path) -> Option<Quiet> {
    let file = dir.join(QUIET_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    // 지우지 못한 표지는 쓰지 않는다 — 다음 실행이 또 읽는다.
    std::fs::remove_file(&file).ok()?;
    parse_quiet(&text, now_ms() / 1000)
}

fn parse_quiet(text: &str, now: u64) -> Option<Quiet> {
    let (word, at) = text.trim().split_once(' ')?;
    let fresh = now.checked_sub(at.parse().ok()?)? <= QUIET_FRESH_S;
    let shown = match word {
        "shown" => true,
        "hidden" => false,
        _ => return None,
    };
    fresh.then_some(Quiet { shown })
}

/// 오퍼레이터 토큰이 있는가. 못 읽으면 있는 것으로 본다.
fn registered(operator_dir: &Path) -> bool {
    match std::fs::read_dir(operator_dir.join("secrets")) {
        Ok(mut files) => files.any(|f| f.map_or(true, |f| f.file_name().to_string_lossy().starts_with("operator-token."))),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 10_000_000;

    struct Site {
        dir: PathBuf,
    }
    impl Site {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hk-idle-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("a/operator")).unwrap();
            std::fs::create_dir_all(dir.join("b/operator")).unwrap();
            Self { dir }
        }
        fn write(&self, rel: &str, v: Value) {
            std::fs::write(self.dir.join(rel), v.to_string()).unwrap();
        }
        fn register(&self, root: &str) {
            let secrets = self.dir.join(root).join("operator/secrets");
            std::fs::create_dir_all(&secrets).unwrap();
            std::fs::write(secrets.join("operator-token.0123456789abcdef"), "t").unwrap();
        }
        /// pid 900 만 죽었다.
        fn judge(&self) -> Agents {
            agents_at(&[self.dir.join("a"), self.dir.join("b")], &self.dir.join("slots.json"), NOW, |p| p != 900)
        }
    }
    impl Drop for Site {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn 오퍼레이터가_없으면_턴도_없다() {
        let s = Site::new("none");
        assert_eq!(s.judge(), Agents::Idle);
        s.write("a/operator/operator-v1.pid", json!({"pid": 900}));
        assert_eq!(s.judge(), Agents::Idle);
    }

    #[test]
    fn 어느_커뮤니티든_턴을_쥐면_바쁘다() {
        let s = Site::new("busy");
        s.write("a/operator/operator-v1.pid", json!({"pid": 1}));
        s.write("b/operator/operator-v1.pid", json!({"pid": 2}));
        let rows = |a: u64, b: u64| json!({"v": 1, "rows": [{"pid": 1, "held": a, "at": NOW}, {"pid": 2, "held": b, "at": NOW}]});
        s.write("slots.json", rows(0, 0));
        assert_eq!(s.judge(), Agents::Idle);
        s.write("slots.json", rows(0, 1));
        assert_eq!(s.judge(), Agents::Busy);
        // 다른 앱이 띄운 오퍼레이터의 턴은 이 앱의 재시작이 건드리지 않는다.
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW}, {"pid": 2, "held": 0, "at": NOW}, {"pid": 3, "held": 4, "at": NOW}]}));
        assert_eq!(s.judge(), Agents::Idle);
    }

    #[test]
    fn 못_읽었거나_낡았으면_모른다고_한다() {
        let s = Site::new("unknown");
        s.write("a/operator/operator-v1.pid", json!({"pid": 1}));
        s.register("a");
        assert_eq!(s.judge(), Agents::Unknown, "장부 없음");
        s.write("slots.json", json!({"rows": [{"pid": 2, "held": 0, "at": NOW}]}));
        assert_eq!(s.judge(), Agents::Unknown, "내 줄 없음");
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW - ROW_FRESH_MS}]}));
        assert_eq!(s.judge(), Agents::Unknown, "낡은 줄");
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW}]}));
        assert_eq!(s.judge(), Agents::Idle);
        std::fs::write(s.dir.join("a/operator/runners-v1.json"), "{").unwrap();
        assert_eq!(s.judge(), Agents::Unknown, "깨진 러너 장부");
    }

    #[test]
    fn 등록_전_오퍼레이터는_줄이_낡아도_막지_않는다() {
        let s = Site::new("unregistered");
        let slots = |held: u64| json!({"rows": [{"pid": 1, "held": held, "at": NOW - ROW_FRESH_MS}]});
        s.write("a/operator/operator-v1.pid", json!({"pid": 1}));
        s.write("slots.json", slots(0));
        assert_eq!(s.judge(), Agents::Idle);
        s.write("slots.json", slots(1));
        assert_eq!(s.judge(), Agents::Busy);
        s.write("slots.json", slots(0));
        s.register("a");
        assert_eq!(s.judge(), Agents::Unknown, "등록 뒤에는 낡은 줄을 믿지 않는다");
    }

    #[test]
    fn 앞_판에서_넘어온_턴을_끝내는_러너가_있으면_바쁘다() {
        let s = Site::new("retiring");
        let runner = |pid: i64, retiring: bool| {
            let mut r = json!({"agentId": "a", "pid": pid, "startedAtMs": 20});
            if retiring {
                r["retiring"] = json!({"holding": [7], "done": []});
            }
            json!({"version": 1, "runners": [r]})
        };
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW}]}));
        s.write("a/operator/operator-v1.pid", json!({"pid": 1, "startedAtMs": 10}));
        s.write("a/operator/runners-v1.json", runner(5, false));
        assert_eq!(s.judge(), Agents::Idle);
        s.write("a/operator/runners-v1.json", runner(5, true));
        assert_eq!(s.judge(), Agents::Busy);
        s.write("a/operator/runners-v1.json", runner(900, true));
        assert_eq!(s.judge(), Agents::Idle);
    }

    #[test]
    fn 오퍼레이터_없이_살아_있는_러너가_있으면_모른다고_한다() {
        let s = Site::new("orphan");
        let runner = |pid: i64| json!({"version": 1, "runners": [{"agentId": "a", "pid": pid, "startedAtMs": 20}]});
        s.write("a/operator/runners-v1.json", runner(5));
        assert_eq!(s.judge(), Agents::Unknown, "pid 파일 없음");
        s.write("a/operator/operator-v1.pid", json!({"pid": 900}));
        assert_eq!(s.judge(), Agents::Unknown, "죽은 오퍼레이터");
        // 다시 뜬 오퍼레이터가 이어받은 러너 — 줄은 새것이고 0 이어도 그 러너의 턴은 세지 않은 것이다.
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW}]}));
        s.write("a/operator/operator-v1.pid", json!({"pid": 1, "startedAtMs": 21}));
        assert_eq!(s.judge(), Agents::Unknown, "이어받은 러너");
        s.write("a/operator/operator-v1.pid", json!({"pid": 1}));
        assert_eq!(s.judge(), Agents::Unknown, "시각 모름");
        // 등록 전 오퍼레이터여도 러너가 살아 있으면 낡은 줄을 믿지 않는다.
        s.write("a/operator/operator-v1.pid", json!({"pid": 1, "startedAtMs": 20}));
        s.write("slots.json", json!({"rows": [{"pid": 1, "held": 0, "at": NOW - ROW_FRESH_MS}]}));
        assert_eq!(s.judge(), Agents::Unknown, "등록 전 오퍼레이터");
        s.write("a/operator/runners-v1.json", runner(900));
        assert_eq!(s.judge(), Agents::Idle);
    }

    #[test]
    fn 기록은_정해진_낱말만_받는다() {
        let b = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let line = note_line("t", "1.0.0", "unsafe", Some("1.0.1-rc.1"), &b(&["in-use", "main:reading", "thread-0b7e2c1a:unsaved-text"])).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["blockers"], json!(["in-use", "main:reading", "thread-0b7e2c1a:unsaved-text"]));
        assert_eq!((&v["running"], &v["found"]), (&json!("1.0.0"), &json!("1.0.1-rc.1")));
        for bad in ["쓰던 글", "a b", "a\nb", "", "A", &"a".repeat(49)] {
            assert_eq!(note_line("t", "1", "unsafe", None, &b(&[bad])), None, "{bad:?}");
            assert_eq!(note_line("t", "1", bad, None, &[]), None, "{bad:?}");
        }
        assert_eq!(note_line("t", "1", "off", Some("1.0 글"), &[]), None);
        assert_eq!(note_line("t", "1", "unsafe", None, &vec!["a".to_string(); LOG_ITEMS + 1]), None);
    }

    #[test]
    fn 기록은_정한_크기의_두_배를_넘지_않는다() {
        let s = Site::new("log");
        for i in 0..200 {
            append_log(&s.dir, &format!("line-{i:04}"), 100).unwrap();
        }
        let read = |n: &str| std::fs::read_to_string(s.dir.join(n)).unwrap();
        let (now, before) = (read("idle-update.log"), read("idle-update.log.1"));
        assert!(now.len() <= 100 && before.len() <= 100, "{} {}", now.len(), before.len());
        assert!(now.ends_with("line-0199\n"));
    }

    #[cfg(unix)]
    #[test]
    fn 시각에_시간대가_붙는다() {
        let t = local_time();
        assert!(t.len() == 24 && t.as_bytes()[10] == b'T' && matches!(t.as_bytes()[19], b'+' | b'-'), "{t}");
    }

    #[test]
    fn 조용한_재시작_표지는_방금_것만_한_번_읽는다() {
        assert_eq!(parse_quiet("shown 1000", 1000), Some(Quiet { shown: true }));
        assert_eq!(parse_quiet("hidden 1000", 1120), Some(Quiet { shown: false }));
        for (t, now) in [("shown 1000", 1121), ("shown 1000", 999), ("", 0), ("shown", 0), ("front 1000", 1000)] {
            assert_eq!(parse_quiet(t, now), None, "{t:?}");
        }
        let s = Site::new("quiet");
        assert_eq!(take_quiet(&s.dir), None);
        mark_quiet(&s.dir, false, now_ms() / 1000);
        assert!(is_quiet(&s.dir));
        assert_eq!(take_quiet(&s.dir), Some(Quiet { shown: false }));
        assert!(!is_quiet(&s.dir));
    }
}
