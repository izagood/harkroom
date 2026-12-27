use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[cfg(unix)]
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hr-lane-sandbox-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(unix)]
fn exe(p: &Path, mode: u32) {
    fs::write(p, "#!/bin/sh\n").unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn only_linux_claude_lane_needs_bwrap() {
    assert!(lane_needs_bwrap(AgentHarness::ClaudeCode, "linux"));
    // 맥은 OS 격리 장치를 쓴다 — 영향 없음.
    assert!(!lane_needs_bwrap(AgentHarness::ClaudeCode, "macos"));
    // SCRUB 을 넣지 않는 하네스는 bwrap 과 무관하다.
    for h in [
        AgentHarness::Opencode,
        AgentHarness::Codex,
        AgentHarness::Kilo,
        AgentHarness::Pi,
        AgentHarness::Omp,
    ] {
        assert!(!lane_needs_bwrap(h, "linux"), "{}", h.as_str());
    }
}

/// 결정 #9(소유자 2026-12-10) — Windows lane 턴은 실측 전까지 하네스와 상관없이 막는다. 허용 목록이라
/// linux·macos 밖(freebsd 등 모르는 OS)도 막힌다.
#[test]
fn windows_blocks_every_lane_turn() {
    for os in ["windows", "freebsd", "openbsd", ""] {
        assert!(lane_blocked_on_os(os), "{os}");
    }
    for os in ["linux", "macos"] {
        assert!(!lane_blocked_on_os(os), "{os}");
    }
}

/// 이 기기가 Windows 면 bwrap 유무와 상관없이 어느 하네스든 lane 턴이 막힌다.
#[test]
#[cfg(windows)]
fn sandbox_missing_on_windows_for_every_harness() {
    for h in [
        AgentHarness::ClaudeCode,
        AgentHarness::Opencode,
        AgentHarness::Codex,
        AgentHarness::Kilo,
        AgentHarness::Pi,
        AgentHarness::Omp,
    ] {
        assert!(lane_sandbox_missing(h), "{}", h.as_str());
    }
}

#[test]
#[cfg(unix)]
fn bwrap_on_path_is_found_only_when_executable() {
    let d = dir("path");
    let bin = d.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let none = d.join("no-settings.json");
    let pv = std::env::join_paths([PathBuf::from("/nonexistent-hr"), bin.clone()]).unwrap();
    // 없음.
    assert!(!bwrap_found(Some(&pv), &none));
    assert!(!bwrap_found(None, &none));
    // 실행 권한 없는 파일은 없는 것.
    exe(&bin.join("bwrap"), 0o644);
    assert!(!bwrap_found(Some(&pv), &none));
    // 폴더는 없는 것.
    fs::remove_file(bin.join("bwrap")).unwrap();
    fs::create_dir_all(bin.join("bwrap")).unwrap();
    assert!(!bwrap_found(Some(&pv), &none));
    fs::remove_dir_all(bin.join("bwrap")).unwrap();
    exe(&bin.join("bwrap"), 0o755);
    assert!(bwrap_found(Some(&pv), &none));
    // 상대 경로 자리는 보지 않는다(작업 폴더에 둔 가짜 bwrap 을 믿지 않는다).
    let rel = std::env::join_paths([PathBuf::from("bin")]).unwrap();
    assert!(!bwrap_found(Some(&rel), &none));
    let _ = fs::remove_dir_all(&d);
}

#[test]
#[cfg(unix)]
fn managed_settings_bwrap_path_counts() {
    let d = dir("managed");
    let tool = d.join("my-bwrap");
    exe(&tool, 0o755);
    let settings = d.join("managed-settings.json");
    let empty = std::env::join_paths([d.join("empty")]).unwrap();
    fs::write(
        &settings,
        serde_json::json!({"sandbox": {"bwrapPath": tool.to_string_lossy()}}).to_string(),
    )
    .unwrap();
    assert!(bwrap_found(Some(&empty), &settings));
    // 가리키는 파일이 없으면 없는 것.
    fs::write(
        &settings,
        serde_json::json!({"sandbox": {"bwrapPath": d.join("gone").to_string_lossy()}}).to_string(),
    )
    .unwrap();
    assert!(!bwrap_found(Some(&empty), &settings));
    // 상대 경로·깨진 JSON 은 없는 것.
    fs::write(&settings, r#"{"sandbox":{"bwrapPath":"my-bwrap"}}"#).unwrap();
    assert!(!bwrap_found(Some(&empty), &settings));
    fs::write(&settings, "{not json").unwrap();
    assert!(!bwrap_found(Some(&empty), &settings));
    let _ = fs::remove_dir_all(&d);
}
