//! API 키 연결 턴의 하위 프로세스 격리 도구 확인(B1).
//!
//! lane 턴의 claude 는 기본으로 `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1`([`lane_scrubs_subprocess_env`])로 뜬다 — 하위 프로세스가 키 env 를
//! 못 보게 지우고 가둔다. linux 의 claude 는 그때 bubblewrap(`bwrap`)이 꼭 있어야 하고, 없으면 시작하자마자 exit 1 로
//! 끝난다(2.1.337 실측). 러너는 그 실패를 「harness 종료 1」로만 알았다. 그래서 **키를 받기 전에** bwrap 을 찾고, 없으면
//! claude 를 띄우지 않고 `sandbox_missing` 으로 접는다. 러너가 스스로 격리를 끄고 이어 가는 일은 없다.
//!
//! 격리는 기본이 켬이고, 키를 넣는 사람이 추가 설정에 이 이름을 직접 적은 때만 그 값을 따른다(소유자 결정 2026-12-30).
//! 여기의 확인은 그 값을 보지 않는다 — 꺼 둔 키의 턴도 bwrap 이 없으면 똑같이 접는다.
//!
//! macOS 는 OS 의 격리 장치를 써서 bwrap 이 필요 없다 — 확인하지 않는다.
//!
//! Windows 는 claude 가 하위 프로세스를 격리하는지 아직 실측하지 않았다. 격리하지 않으면 키 env 가 하위 프로세스로 샌다.
//! 그래서 실측(W4) 전까지 Windows 의 lane 턴은 **하네스와 상관없이** 늘 `sandbox_missing` 으로 접는다(닫힌 쪽,
//! 소유자 결정 2026-12-10). 구독 계정 턴은 lane 이 아니라 이 관문에 닿지 않는다.
//!
//! 찾는 자리(claude 가 보는 것과 같게): ① 러너 `PATH` 의 `bwrap` ② claude 관리 설정의 `sandbox.bwrapPath`.
//! 실행 가능한 보통 파일이어야 있다고 본다. 경로는 로그·서버 어디에도 싣지 않는다(코드 하나만 나간다).

use std::ffi::OsStr;
use std::path::Path;

use crate::adapter::AgentHarness;
use crate::provider_lane::lane_scrubs_subprocess_env;

/// claude 의 linux 관리 설정 파일(시스템 전체).
pub const CLAUDE_MANAGED_SETTINGS_LINUX: &str = "/etc/claude-code/managed-settings.json";
/// 실패 코드(허용 목록 `PROVIDER_LANE_FAILURE_CODES` 안).
pub const SANDBOX_MISSING_CODE: &str = "sandbox_missing";

/// 이 OS·하네스의 lane 턴에 bwrap 이 필요한가. `os` 는 `std::env::consts::OS` 꼴.
pub fn lane_needs_bwrap(harness: AgentHarness, os: &str) -> bool {
    os == "linux" && lane_scrubs_subprocess_env(harness)
}

/// 이 OS 에서는 lane 턴의 하위 프로세스 격리를 믿을 수 없어 lane 턴을 늘 막는가(하네스 무관). `os` 는
/// `std::env::consts::OS` 꼴. 허용 목록이다: 격리를 확인한 linux·macos 밖은 모두 막는다(닫힌 쪽).
/// Windows 는 실측 전까지 여기서 막힌다(소유자 결정 2026-12-10).
pub fn lane_blocked_on_os(os: &str) -> bool {
    !matches!(os, "linux" | "macos")
}

#[cfg(unix)]
fn executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// bwrap 은 linux 에서만 찾는다(`lane_needs_bwrap`). 다른 OS 에서는 실행 비트가 없으니 보통 파일인지만 본다.
#[cfg(not(unix))]
fn executable_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// 관리 설정의 `sandbox.bwrapPath`(절대 경로만). 파일이 없거나 못 읽으면 `None`.
fn managed_bwrap_path(settings: &Path) -> Option<std::path::PathBuf> {
    let raw = std::fs::read_to_string(settings).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let p = v.get("sandbox")?.get("bwrapPath")?.as_str()?;
    let p = Path::new(p);
    p.is_absolute().then(|| p.to_path_buf())
}

/// bwrap 이 있는가 — `path_var` 의 각 자리의 `bwrap`, 또는 관리 설정의 `sandbox.bwrapPath`.
pub fn bwrap_found(path_var: Option<&OsStr>, managed_settings: &Path) -> bool {
    let on_path = path_var.is_some_and(|pv| {
        std::env::split_paths(pv)
            .filter(|d| d.is_absolute())
            .any(|d| executable_file(&d.join("bwrap")))
    });
    on_path || managed_bwrap_path(managed_settings).is_some_and(|p| executable_file(&p))
}

/// 이 기기에서 이 하네스의 lane 턴이 격리 도구가 없어 뜨지 못하는가(실제 OS·`PATH`·관리 설정을 본다).
pub fn lane_sandbox_missing(harness: AgentHarness) -> bool {
    let os = std::env::consts::OS;
    lane_blocked_on_os(os)
        || lane_needs_bwrap(harness, os)
            && !bwrap_found(
                std::env::var_os("PATH").as_deref(),
                Path::new(CLAUDE_MANAGED_SETTINGS_LINUX),
            )
}

#[cfg(test)]
#[path = "lane_sandbox_tests.rs"]
mod tests;
