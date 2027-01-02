//! grok(xAI grok CLI 2.x) 설치 — 사람이 누를 때만 공식 주소에서 실행 파일 하나를 하크룸 전용 폴더에 받는다.
//!
//! - 공식 설치 스크립트는 쓰지 않는다. 그것은 사람의 `grok`·`agent` 명령과 셸 설정을 바꾼다. 여기서는 `~/.harkroom-agent/tools/grok`
//!   밖에 아무것도 쓰지 않는다.
//! - 판은 [`GROK_VERSION`] 하나다(화면 판정·설정을 잰 판). 해시는 여기 적은 값과 공식 `.sha256` 이 **둘 다** 맞아야 한다 —
//!   파일과 `.sha256` 은 같은 서버에 있어 그것만으로는 서버에서 바뀐 것을 못 가린다.
//! - 받은 파일은 같은 폴더의 임시 이름에 쓰고, 해시와 `--version` 을 지나야 `grok` 으로 rename 한다.
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 받는 판.
pub use harkroom_accounts::GROK_VERSION;
const BASE_URL: &str = "https://x.ai/cli/unified";
/// 받는 바이트 상한 — 2.0.31 은 330~373MB 다.
const MAX_BYTES: u64 = 600 * 1024 * 1024;
/// 내려받기 전체 시한.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(1800);
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
/// 이보다 오래된 임시 파일은 앞 실행이 남긴 잔해로 보고 치운다(받는 시한보다 길다).
const STALE_AFTER: Duration = Duration::from_secs(3600);

/// (`std::env::consts` 의 OS, 아키텍처) → 공식 파일의 플랫폼 이름·해시·바이트 수(누르기 전에 적을 크기).
const BUILDS: [(&str, &str, &str, &str, u64); 4] = [
    (
        "macos",
        "aarch64",
        "macos-aarch64",
        "f2bcda2e0fa5c9a0606d3e52f75ffe0956ee2c999265bbe5273b42c9e0cbf5c0",
        359_693_392,
    ),
    (
        "macos",
        "x86_64",
        "macos-x86_64",
        "456d45b25db31e9e6ff8213c37c5d1bf81b79467b6ac039e38d57063c8ffa830",
        373_172_176,
    ),
    (
        "linux",
        "x86_64",
        "linux-x86_64",
        "096dcc26c625c745dc045761b5ca3025c2c95b954f049af1de4b4af6ec6287fc",
        367_875_576,
    ),
    (
        "linux",
        "aarch64",
        "linux-aarch64",
        "a862c2ddf80a818b03730a5077725f46fbe5cc1d1869e0194ceececde086ffc1",
        330_345_392,
    ),
];

/// 이 기기에 받을 공식 파일. 하크룸이 아직 설치를 지원하지 않는 기기면 `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub url: String,
    pub sha256: &'static str,
    pub bytes: u64,
}

pub fn build_for(os: &str, arch: &str) -> Option<Build> {
    BUILDS
        .iter()
        .find(|(o, a, _, _, _)| *o == os && *a == arch)
        .map(|(_, _, platform, sha256, bytes)| Build {
            url: format!("{BASE_URL}/agent-host-{GROK_VERSION}-{platform}"),
            sha256,
            bytes: *bytes,
        })
}

/// 설치 실패 — 화면은 이 코드로만 문구를 고른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallError {
    /// 하크룸이 아직 설치를 지원하지 않는 기기.
    Unsupported,
    /// 못 받았다.
    Network,
    /// 해시가 다르다.
    Checksum,
    /// 디스크에 못 썼다.
    Disk,
    /// 받은 파일이 그 판으로 뜨지 않는다.
    Run,
}

impl InstallError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Network => "network",
            Self::Checksum => "checksum",
            Self::Disk => "disk",
            Self::Run => "run",
        }
    }
}

/// 주소 하나를 여는 함수 — 본문과 크기(알면). 시험은 가짜를 끼운다.
pub type Open = dyn Fn(&str) -> Result<(Box<dyn Read>, Option<u64>), InstallError> + Send + Sync;
/// 실행 파일의 `--version` 출력. 시험은 가짜를 끼운다.
pub type AskVersion = dyn Fn(&Path) -> Option<String> + Send + Sync;

/// 운영 배선 — 넘어가는 주소는 따라가지 않는다(공식 주소가 바로 준다).
pub fn https_open(url: &str) -> Result<(Box<dyn Read>, Option<u64>), InstallError> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build(),
    );
    let res = agent.get(url).call().map_err(|e| {
        eprintln!("grok 받기 실패: {e}");
        InstallError::Network
    })?;
    if res.status().as_u16() != 200 {
        eprintln!("grok 받기 실패: HTTP {}", res.status().as_u16());
        return Err(InstallError::Network);
    }
    let size = res.body().content_length();
    Ok((Box::new(res.into_body().into_reader()), size))
}

/// `grok --version` — 빈 env 에 전용 `HOME` 만 준다(사람 홈을 건드리지 않게).
pub fn ask_version(exe: &Path, home: &Path) -> Option<String> {
    let mut child = std::process::Command::new(exe)
        .arg("--version")
        .env_clear()
        .env("HOME", home)
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(None) if started.elapsed() < VERSION_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child
        .stdout
        .take()?
        .take(4096)
        .read_to_string(&mut out)
        .ok()?;
    Some(out.trim().to_string()).filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Installing { got: u64, total: Option<u64> },
    Failed(InstallError),
}

/// 이 기기의 grok 설치 상태와 설치 동작.
pub struct GrokInstall {
    home: PathBuf,
    build: Option<Build>,
    open: Box<Open>,
    version: Box<AskVersion>,
    path: Box<dyn Fn() -> Option<String> + Send + Sync>,
    path_seen: OnceLock<Option<String>>,
    phase: Mutex<Phase>,
}

impl GrokInstall {
    pub fn new(
        home: PathBuf,
        path: Box<dyn Fn() -> Option<String> + Send + Sync>,
    ) -> Arc<GrokInstall> {
        let version_home = home.join(harkroom_accounts::GROK_TOOL_DIR);
        Self::with(
            home,
            build_for(std::env::consts::OS, std::env::consts::ARCH),
            Box::new(https_open),
            Box::new(move |exe| ask_version(exe, &version_home)),
            path,
        )
    }

    pub fn with(
        home: PathBuf,
        build: Option<Build>,
        open: Box<Open>,
        version: Box<AskVersion>,
        path: Box<dyn Fn() -> Option<String> + Send + Sync>,
    ) -> Arc<GrokInstall> {
        Arc::new(GrokInstall {
            home,
            build,
            open,
            version,
            path,
            path_seen: OnceLock::new(),
            phase: Mutex::new(Phase::Idle),
        })
    }

    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 전용 폴더.
    pub fn bin_dir(&self) -> PathBuf {
        self.home.join(harkroom_accounts::GROK_BIN_DIR)
    }

    /// 러너가 띄울 `grok` — 러너 PATH 와 같은 순서(전용 폴더 → 로그인 셸 PATH → 공식 스크립트 자리)로 찾는다.
    fn found(&self) -> Option<PathBuf> {
        let path = self.path_seen.get_or_init(|| (self.path)());
        let mut dirs = vec![self.bin_dir()];
        dirs.extend(
            path.as_deref()
                .map(harkroom_os::exe::path_dirs)
                .unwrap_or_default(),
        );
        if let Some(rel) = crate::harnesses::fallback_bin_dir("grok") {
            dirs.push(self.home.join(rel));
        }
        dirs.into_iter()
            .map(|d| d.join("grok"))
            .find(|p| p.is_file())
    }

    /// 쓸 수 있는 판인가 — 로그인 창을 열기 전에 본다.
    pub fn ready(&self) -> bool {
        self.ready_exe().is_some()
    }

    /// 쓸 수 있는 판이면 그 실행 파일. 먼저 찾은 것이 다른 판이면 뒤의 것을 찾지 않는다 — 러너가 띄울 것과 같아야 한다.
    pub fn ready_exe(&self) -> Option<PathBuf> {
        let exe = self.found()?;
        let version = (self.version)(&exe)?;
        harkroom_accounts::grok_version_supported(&version).then_some(exe)
    }

    /// 화면에 주는 상태. `state`: missing·old·ready·installing·failed. `present` = 어느 판이든 `grok` 이 있다(실패 뒤에도 남는다).
    pub fn status(&self) -> Value {
        let mut out = json!({
            "supported": self.build.is_some(),
            "canLogin": crate::claude_terminal::CAN_OPEN_TERMINAL,
            "targetVersion": GROK_VERSION,
            "source": self.build.as_ref().map(|b| b.url.as_str()),
            "downloadBytes": self.build.as_ref().map(|b| b.bytes),
        });
        let phase = *self.phase();
        if let Phase::Installing { got, total } = phase {
            out["state"] = json!("installing");
            out["receivedBytes"] = json!(got);
            out["totalBytes"] = json!(total);
            return out;
        }
        let version = self.found().map(|p| (self.version)(&p));
        let ok = matches!(&version, Some(Some(v)) if harkroom_accounts::grok_version_supported(v));
        out["present"] = json!(version.is_some());
        out["state"] = json!(match (&version, phase) {
            _ if ok => "ready",
            (_, Phase::Failed(_)) => "failed",
            (Some(_), _) => "old",
            (None, _) => "missing",
        });
        if let Some(n) = version
            .flatten()
            .as_deref()
            .and_then(harkroom_accounts::grok_version_number)
        {
            out["version"] = json!(n);
        }
        if let (false, Phase::Failed(e)) = (ok, phase) {
            out["error"] = json!(e.as_str());
        }
        out
    }

    /// 설치를 시작한다. 이미 받는 중이면 그대로 둔다. 끝나면 `done(성공?)` 을 부른다.
    pub fn start(self: &Arc<Self>, done: Box<dyn FnOnce(bool) + Send>) {
        {
            let mut p = self.phase();
            if matches!(*p, Phase::Installing { .. }) {
                return;
            }
            *p = Phase::Installing {
                got: 0,
                total: None,
            };
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.install()))
                .unwrap_or_else(|_| {
                    *me.phase() = Phase::Failed(InstallError::Run);
                    Err(InstallError::Run)
                });
            match res {
                Ok(()) => eprintln!("grok {GROK_VERSION} 설치함"),
                Err(e) => eprintln!("grok 설치 실패: {}", e.as_str()),
            }
            done(res.is_ok());
        });
    }

    /// 설치하고 상태를 결과로 맞춘다.
    pub fn install(&self) -> Result<(), InstallError> {
        let res = self.fetch_and_place();
        *self.phase() = match res {
            Ok(()) => Phase::Idle,
            Err(e) => Phase::Failed(e),
        };
        res
    }

    /// 받기 → 해시 → `--version` → rename. 실패하면 임시 파일을 지우고 있던 `grok` 은 그대로 둔다.
    fn fetch_and_place(&self) -> Result<(), InstallError> {
        let build = self.build.as_ref().ok_or(InstallError::Unsupported)?;
        let disk = |e: std::io::Error| {
            eprintln!("grok 설치 — 디스크: {e}");
            InstallError::Disk
        };
        let published = self.published_sha256(build)?;
        if !published.eq_ignore_ascii_case(build.sha256) {
            eprintln!("grok 설치 — 공식 .sha256 이 확인한 값과 다르다");
            return Err(InstallError::Checksum);
        }
        let dir = self.bin_dir();
        harkroom_os::privfs::create_dir_all_private(&dir).map_err(disk)?;
        sweep_stale(&dir);
        let tmp = dir.join(format!(
            ".download-{}",
            crate::endpoint::random_hex(8).map_err(disk)?
        ));
        let res = self.download(build, &tmp).and_then(|()| {
            let v = (self.version)(&tmp).ok_or(InstallError::Run)?;
            if harkroom_accounts::grok_version_number(&v) != Some(GROK_VERSION) {
                return Err(InstallError::Run);
            }
            std::fs::rename(&tmp, dir.join("grok")).map_err(disk)
        });
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res
    }

    /// 공식 `.sha256` 의 첫 낱말.
    fn published_sha256(&self, build: &Build) -> Result<String, InstallError> {
        let (body, _) = (self.open)(&format!("{}.sha256", build.url))?;
        let mut text = String::new();
        body.take(4096)
            .read_to_string(&mut text)
            .map_err(|_| InstallError::Network)?;
        text.split_whitespace()
            .next()
            .map(str::to_string)
            .ok_or(InstallError::Checksum)
    }

    fn download(&self, build: &Build, tmp: &Path) -> Result<(), InstallError> {
        let (mut body, total) = (self.open)(&build.url)?;
        *self.phase() = Phase::Installing { got: 0, total };
        let disk = |e: std::io::Error| {
            eprintln!("grok 설치 — 쓰기: {e}");
            InstallError::Disk
        };
        let mut f = create_exe(tmp).map_err(disk)?;
        let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buf = vec![0u8; 256 * 1024];
        let mut got = 0u64;
        loop {
            let n = body.read(&mut buf).map_err(|e| {
                eprintln!("grok 받기 끊김: {e}");
                InstallError::Network
            })?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > MAX_BYTES {
                return Err(InstallError::Checksum);
            }
            sha.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(disk)?;
            *self.phase() = Phase::Installing { got, total };
        }
        f.sync_all().map_err(disk)?;
        let hex: String = sha
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hex.eq_ignore_ascii_case(build.sha256) {
            Ok(())
        } else {
            Err(InstallError::Checksum)
        }
    }
}

/// 나만 읽고 실행하는 새 파일. 이미 있으면 실패한다.
fn create_exe(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o700);
    o.open(path)
}

/// 앞 실행이 죽어 남긴 임시 파일을 치운다. 지금 받는 중인 다른 오퍼레이터의 파일은 건드리지 않는다.
fn sweep_stale(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d > STALE_AFTER);
        if old && e.file_name().to_string_lossy().starts_with(".download-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(all(test, unix))]
#[path = "grok_install_tests.rs"]
mod tests;
