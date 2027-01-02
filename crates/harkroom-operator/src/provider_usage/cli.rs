//! 계정별 한도 사용률을 **각 하네스 CLI** 로 읽는다. TS 옮겨 온 원본은 옛 Node 오퍼레이터(P3 에서 지움)의 `src/cliUsage.ts`.
//! codex 는 API 를 직접 부르는 `fetch_codex_provider_usage` 보다 먼저 쓰고(`cli_then_api`), claude 는 API 가 안 될 때 쓴다(`api_then_cli`).
//!
//! - Claude: `claude -p /usage` 를 `CLAUDE_CONFIG_DIR=<계정>` 으로 돌려 텍스트를 해석한다.
//! - Grok: 문서에 있는 `grok usage --json` 을 `GROK_HOME=<계정>` 으로.
//! - Codex: `codex app-server` 의 JSON-RPC `account/rateLimits/read` 를 `CODEX_HOME=<계정>` 으로.
//!
//! 토큰은 이 프로세스를 지나지 않는다 — CLI 가 자기 로그인으로 묻는다. 깨지면 던지지 않고 꼬리표
//! (`cli-unavailable`·`cli-unparsed`·`cli-error`·`timeout`)만 싣는다. stderr·RPC 에러 본문은 싣지 않는다.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;

use super::{ExtraWindow, Measured, UsageWindow, clamp_percent, num, parse_iso_ms};

/// 프로브 하나의 상한(TS `PROBE_TIMEOUT_MS`). claude 는 node 앱이라 뜨는 데 몇 초가 걸린다.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(45);
/// stdout 을 모으는 상한(TS 256 KiB).
const STDOUT_CAP: usize = 256 * 1024;

/// TS `usageProbeDir` — 사람의 프로젝트 안에서 돌리지 않는다(신뢰 대화상자·설정 상속).
pub fn usage_probe_dir(override_dir: Option<&OsStr>, home: Option<&OsStr>) -> PathBuf {
    match override_dir {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(home.unwrap_or_default())
            .join(".harkroom-agent")
            .join("usage-probe"),
    }
}

/// 이 프로세스의 환경으로 [`usage_probe_dir`].
pub fn default_usage_probe_dir() -> PathBuf {
    usage_probe_dir(
        std::env::var_os("HARKROOM_USAGE_PROBE_DIR").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn ensure_probe_dir(dir: &Path) {
    let _ = harkroom_os::privfs::create_dir_all_private(dir);
}

// ── Claude `/usage` ─────────────────────────────────────────────────────────────

/// 풀리는 때 글자 해석은 러너와 같이 쓴다(`harkroom-accounts`).
pub use harkroom_accounts::reset_time::parse_claude_reset;

static ANSI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").expect("ansi regex"));
static LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    // `% used` 뒤는 구분자(· • -)로 이어진 칸들이다. CLI 2.1.346 부터 `resets` 앞에
    // 덧칸(`27m of 5h`·`day 3 of 7`)이 끼므로 꼬리를 통째로 받고 `resets` 칸은 따로 찾는다.
    Regex::new(r"(?i)^\s*Current (session|week(?: \(([^)]+)\))?):\s*(\d+(?:\.\d+)?)% used(\s*[·•-].*)?\s*$")
        .expect("usage line regex")
});
/// 꼬리 칸 가운데 `resets …` 칸. 그 뒤 글자는 전부 시각이다(지금까지 본 판은 `resets` 가 마지막 칸).
static RESETS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[·•-]\s*resets\s+(.+?)\s*$").expect("usage resets regex"));
static ALL_MODELS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^all models$").expect("all models regex"));

/// TS `parseClaudeUsageText` — 세션·주간 창이 하나도 없으면 `None`(로그인 안 됨·판본 바뀜).
pub fn parse_claude_usage_text(text: &str, now: f64) -> Option<Measured> {
    let mut session = None;
    let mut weekly = None;
    let mut extra = Vec::new();
    let clean = ANSI_RE.replace_all(text, "");
    for line in clean.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(m) = LINE_RE.captures(line) else {
            continue;
        };
        let Ok(used) = m[3].parse::<f64>() else {
            continue;
        };
        let w = UsageWindow {
            used_percent: clamp_percent(used),
            resets_at_ms: m
                .get(4)
                .and_then(|tail| RESETS_RE.captures(tail.as_str()))
                .and_then(|r| parse_claude_reset(&r[1], now)),
            window_minutes: None,
        };
        if m[1].eq_ignore_ascii_case("session") {
            session = Some(w);
        } else {
            match m.get(2) {
                Some(label) if !ALL_MODELS_RE.is_match(label.as_str()) => extra.push(ExtraWindow {
                    label: format!("{} weekly", label.as_str()),
                    window: w,
                }),
                _ => weekly = Some(w),
            }
        }
    }
    (session.is_some() || weekly.is_some()).then_some(Measured {
        fetched_at_ms: now,
        session,
        weekly,
        extra: Some(extra),
        plan: None,
        error: None,
        source: None,
    })
}

/// 명령 하나를 돌려 (종료 코드, stdout) 을 받는다. 테스트가 가짜를 끼운다(TS `RunCommand`).
/// 코드가 `None` 이면 못 띄웠거나 시한에 죽였거나 신호로 끝났다.
pub trait RunCommand {
    fn run(
        &self,
        cmd: &str,
        args: &[&str],
        envs: &[(&str, &OsStr)],
        cwd: &Path,
        timeout: Duration,
    ) -> (Option<i32>, String);
}

/// 기본 실행기. stdout 만 모은다 — stderr 에는 무엇이 섞일지 모른다(결과에 싣지 않는다).
pub struct StdRunCommand;

impl RunCommand for StdRunCommand {
    fn run(
        &self,
        cmd: &str,
        args: &[&str],
        envs: &[(&str, &OsStr)],
        cwd: &Path,
        timeout: Duration,
    ) -> (Option<i32>, String) {
        run_collect(Command::new(cmd), args, envs, cwd, timeout)
    }
}

/// 이 프로세스의 환경에서 [`CLEAN_ENV_KEEP`] 만 물려주는 실행기 — 셸에 있던 API 키·다른 로그인이 계정 폴더의 로그인보다
/// 먼저 쓰여 **남의 사용량**을 읽는 일을 막는다.
pub struct CleanEnvRun;

const CLEAN_ENV_KEEP: &[&str] = &[
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

impl RunCommand for CleanEnvRun {
    fn run(
        &self,
        cmd: &str,
        args: &[&str],
        envs: &[(&str, &OsStr)],
        cwd: &Path,
        timeout: Duration,
    ) -> (Option<i32>, String) {
        let mut c = Command::new(cmd);
        c.env_clear();
        for k in CLEAN_ENV_KEEP {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        run_collect(c, args, envs, cwd, timeout)
    }
}

fn run_collect(
    mut c: Command,
    args: &[&str],
    envs: &[(&str, &OsStr)],
    cwd: &Path,
    timeout: Duration,
) -> (Option<i32>, String) {
    c.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in envs {
        c.env(k, v);
    }
    let Ok(mut child) = c.spawn() else {
        return (None, String::new());
    };
    let reader = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            // 상한을 넘으면 버리면서 끝까지 읽는다 — 파이프가 차서 자식이 멈추지 않게.
            let mut keep = Vec::new();
            let mut buf = [0u8; 8192];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let room = STDOUT_CAP.saturating_sub(keep.len());
                keep.extend_from_slice(&buf[..n.min(room)]);
            }
            String::from_utf8_lossy(&keep).into_owned()
        })
    });
    let deadline = Instant::now() + timeout;
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.and_then(|r| r.join().ok()).unwrap_or_default();
    (code, out)
}

/// TS `claudeCliUsage`.
pub fn claude_cli_usage(
    config_dir: &Path,
    now: f64,
    run: &dyn RunCommand,
    probe_dir: &Path,
) -> Measured {
    ensure_probe_dir(probe_dir);
    let (code, stdout) = run.run(
        "claude",
        &[
            "-p",
            "/usage",
            "--no-session-persistence",
            "--allowed-tools",
            "",
            // 프로브 프로세스에서만 Remote Control 기동을 끈다(저장된 설정은 그대로).
            "--settings",
            r#"{"remoteControlAtStartup":false}"#,
        ],
        &[("CLAUDE_CONFIG_DIR", config_dir.as_os_str())],
        probe_dir,
        PROBE_TIMEOUT,
    );
    if code.is_none() {
        return Measured::failed(now, "cli-unavailable");
    }
    parse_claude_usage_text(&stdout, now).unwrap_or_else(|| Measured::failed(now, "cli-unparsed"))
}

// ── Grok `usage --json` ─────────────────────────────────────────────────────────

/// `grok usage --json` 의 답. 주 단위 한도를 알 때만 값을 준다 — `status` 가 `ok` 가 아니거나(API 키·팀 관리 등)
/// `usedPercent` 가 `null` 이거나 월 단위면 `None` 이다. 0% 로 바꾸거나 월 한도를 주간 칸에 넣지 않는다.
pub fn parse_grok_usage(text: &str, now: f64) -> Option<Measured> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let word = |k: &str| v.get(k).and_then(Value::as_str);
    if word("status") != Some("ok") || word("period") != Some("weekly") {
        return None;
    }
    Some(Measured {
        fetched_at_ms: now,
        session: None,
        weekly: Some(UsageWindow {
            used_percent: clamp_percent(num(v.get("usedPercent"))?),
            resets_at_ms: word("resetsAt").and_then(parse_iso_ms),
            window_minutes: None,
        }),
        extra: None,
        plan: word("plan").map(str::to_owned),
        error: None,
        source: Some("cli"),
    })
}

/// `exe` 는 부르는 쪽이 판을 확인한 `grok` 이다. 로그인이 없는 폴더로는 부르지 않는다(그 폴더에 파일을 만든다).
pub fn grok_cli_usage(
    exe: &Path,
    grok_home: &Path,
    now: f64,
    run: &dyn RunCommand,
    probe_dir: &Path,
) -> Measured {
    ensure_probe_dir(probe_dir);
    let Some(exe) = exe.to_str() else {
        return Measured::failed(now, "cli-unavailable");
    };
    let on = OsStr::new("1");
    let (code, stdout) = run.run(
        exe,
        &["usage", "--json"],
        &[
            ("GROK_HOME", grok_home.as_os_str()),
            // 계정 폴더에는 러너 홈의 설정(자동 갱신·계측 끔)이 없다.
            ("GROK_DISABLE_AUTOUPDATER", on),
            ("DISABLE_TELEMETRY", on),
        ],
        probe_dir,
        PROBE_TIMEOUT,
    );
    match code {
        None => Measured::failed(now, "cli-unavailable"),
        Some(0) => {
            parse_grok_usage(&stdout, now).unwrap_or_else(|| Measured::failed(now, "cli-unparsed"))
        }
        Some(_) => Measured::failed(now, "cli-error"),
    }
}

// ── Codex `app-server` ──────────────────────────────────────────────────────────

/// JSON-RPC 한 줄씩 주고받는 자식(TS `RpcChild`). `terminate` 는 끝낼 때 한 번 부른다.
pub struct RpcChild {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub terminate: Box<dyn FnOnce() + Send>,
}

/// 테스트가 가짜를 끼운다(TS `SpawnRpc`). 못 띄우면 `None`.
pub trait SpawnRpc {
    fn spawn(&self, codex_home: &Path, cwd: &Path) -> Option<RpcChild>;
}

pub struct StdSpawnRpc;

/// SIGTERM 을 보내고, 뒤에서 거둔다 — 5초 안에 안 끝나면 SIGKILL.
fn terminate_child(mut child: Child) {
    // 유닉스는 SIGTERM, Windows 는 TerminateProcess(그만두기 신호가 없다). 거두기 전이라 번호가 아직 내 자식 것이다.
    harkroom_os::proctree::stop_child(&child, false);
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
            }
        }
    });
}

impl SpawnRpc for StdSpawnRpc {
    fn spawn(&self, codex_home: &Path, cwd: &Path) -> Option<RpcChild> {
        let mut child = Command::new("codex")
            .args(["-s", "read-only", "-a", "never", "app-server"])
            .env("CODEX_HOME", codex_home)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        Some(RpcChild {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            terminate: Box::new(move || terminate_child(child)),
        })
    }
}

fn codex_rpc_window(raw: Option<&Value>) -> Option<UsageWindow> {
    let o = raw?.as_object()?;
    let used = o.get("usedPercent")?.as_f64()?;
    Some(UsageWindow {
        used_percent: clamp_percent(used),
        resets_at_ms: o
            .get("resetsAt")
            .and_then(Value::as_f64)
            .map(|s| s * 1000.0),
        window_minutes: o.get("windowDurationMins").and_then(Value::as_f64),
    })
}

/// TS `parseCodexRateLimits` — 창이 하나도 없으면 `None`.
pub fn parse_codex_rate_limits(result: &Value, now: f64) -> Option<Measured> {
    let rl = result.get("rateLimits")?;
    let session = codex_rpc_window(rl.get("primary"));
    let weekly = codex_rpc_window(rl.get("secondary"));
    if session.is_none() && weekly.is_none() {
        return None;
    }
    Some(Measured {
        fetched_at_ms: now,
        session,
        weekly,
        extra: None,
        plan: rl
            .get("planType")
            .and_then(Value::as_str)
            .map(str::to_owned),
        error: None,
        source: None,
    })
}

/// JS 의 참거짓(`if (msg.error)`).
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn send_line(stdin: &mut dyn Write, v: &Value) {
    // 쓰기 실패는 무시한다 — 자식이 끝나면 stdout 이 닫혀 끝난다(TS 와 같다).
    let _ = writeln!(stdin, "{v}").and_then(|()| stdin.flush());
}

/// TS `codexCliUsage` — initialize → initialized → account/rateLimits/read.
pub fn codex_cli_usage(
    codex_home: &Path,
    now: f64,
    spawn: &dyn SpawnRpc,
    probe_dir: &Path,
    timeout: Duration,
) -> Measured {
    ensure_probe_dir(probe_dir);
    let Some(RpcChild {
        mut stdin,
        stdout,
        terminate,
    }) = spawn.spawn(codex_home, probe_dir)
    else {
        return Measured::failed(now, "cli-unavailable");
    };
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
        // 여기서 tx 가 떨어지면 받는 쪽은 Disconnected — 자식이 끝났다.
    });
    send_line(
        &mut *stdin,
        &serde_json::json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "harkroom", "version": "0"}}}),
    );
    let deadline = Instant::now() + timeout;
    let result = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = match rx.recv_timeout(left) {
            Ok(l) => l,
            Err(mpsc::RecvTimeoutError::Timeout) => break Measured::failed(now, "timeout"),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Measured::failed(now, "cli-unavailable");
            }
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match msg.get("id").and_then(Value::as_f64) {
            Some(1.0) => {
                send_line(&mut *stdin, &serde_json::json!({"method": "initialized"}));
                send_line(
                    &mut *stdin,
                    &serde_json::json!({"id": 2, "method": "account/rateLimits/read", "params": null}),
                );
            }
            Some(2.0) => {
                // 에러 본문은 싣지 않는다 — 무엇이 들어 있을지 모른다.
                if msg.get("error").is_some_and(truthy) {
                    break Measured::failed(now, "cli-error");
                }
                let parsed = msg
                    .get("result")
                    .and_then(|r| parse_codex_rate_limits(r, now));
                break parsed.unwrap_or_else(|| Measured::failed(now, "cli-unparsed"));
            }
            _ => {}
        }
    };
    drop(stdin);
    terminate();
    result
}

#[cfg(test)]
mod tests;
