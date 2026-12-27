//! `harkroom-operator update [--check] [--target <판>] [--allow-downgrade]` — 화면 없는 기기의 오퍼레이터가 스스로 판을 올린다(M1).
//!
//! 차례: 목록(`operator-manifest.json`)과 그 서명을 받는다 → **서명 검증**(공개키는 빌드 때 굽는다) → 판 판정 →
//! 제 플랫폼 파일을 받는다 → 크기·sha256 검증 → 지금 바이너리를 `.prev` 로 두고 rename 으로 바꾼다 → 새 바이너리로
//! 자기 점검 → 실패하면 `.prev` 로 되돌린다. `--check` 는 받기·검증까지만 한다.
//!
//! 지키는 것:
//! - 공개키가 구워지지 않았으면 거절한다. 검증 없이 바꾸는 길은 없다.
//! - 받은 바이트를 메모리에서 검증하고, **그 바이트**를 0700 폴더 안에 새로 만든 파일에 쓴 뒤 다시 읽어 맞춰 보고 rename 한다.
//! - 목록의 파일 이름은 한 마디 이름만 받는다(`/`·`\`·`..`·숨김 이름 거절).
//! - 받는 자리는 https 이고 정해 둔 호스트뿐이다 — 리다이렉트도 한 걸음마다 같은 판정을 거친다.
//! - 목표 판이 지금 판보다 낮으면 `--allow-downgrade` 없이는 거절한다. 목록의 판이 요청한 판과 다르면 거절한다.
//! - 앱 번들 안의 오퍼레이터는 바꾸지 않는다(앱 업데이트가 맡는다).
//! - 옆에 러너(`harkroom-runner`)가 있으면 목록의 러너 파일(`role: runner`)과 **함께** 바꾼다. 목록에 러너가 없으면
//!   거절한다 — 오퍼레이터만 올리면 두 바이너리의 판이 어긋난다.
//!
//! `serve` 안의 자동 루프(`auto_update`)가 같은 길(`probe` → `apply`)을 쓴다.
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

/// 목록 서명을 검증할 ed25519 공개키(32바이트, base64). 릴리스 빌드가 env 로 굽는다 — 없으면 `update` 는 거절한다.
const PUBKEY_B64: Option<&str> = option_env!("HARKROOM_UPDATE_PUBKEY");
const RELEASES: &str = "https://github.com/izagood/harkroom/releases";
const MANIFEST_NAME: &str = "operator-manifest.json";
/// 받기를 허락하는 호스트(릴리스 자산은 첫 호스트에서 뒤의 호스트로 넘어간다).
const ALLOWED_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_HOPS: usize = 5;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    pub platform: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// `operator`(없으면 이것) 또는 `runner`.
    pub role: String,
}

pub const ROLE_OPERATOR: &str = "operator";
pub const ROLE_RUNNER: &str = "runner";
/// 오퍼레이터 옆에 놓이는 러너 바이너리의 이름(`serve` 가 찾는 그 이름). 옛 `-rs` 이름 자리는 [`crate::serve::runner_beside`] 가 찾는다.
pub const RUNNER_FILE: &str = crate::serve::RUST_RUNNER_NAME;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub files: Vec<ManifestFile>,
}

/// 안정 판(`a.b.c`)만 읽는다. 앞의 `v` 는 받아 준다.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut it = s.split('.');
    let mut next = || -> Option<u64> {
        let p = it.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let v = (next()?, next()?, next()?);
    if it.next().is_some() {
        return None;
    }
    Some(v)
}

/// 한 마디 파일 이름인가 — 경로 구분자·`..`·숨김 이름·제어 문자를 거절한다.
pub fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let v: Value =
        serde_json::from_slice(bytes).map_err(|_| "목록이 JSON 이 아니다".to_string())?;
    let version = v["version"].as_str().unwrap_or_default().to_string();
    if parse_version(&version).is_none() {
        return Err("목록의 판을 읽을 수 없다".into());
    }
    let mut files = Vec::new();
    for f in v["files"].as_array().ok_or("목록에 files 가 없다")? {
        let file = ManifestFile {
            platform: f["platform"].as_str().unwrap_or_default().to_string(),
            name: f["name"].as_str().unwrap_or_default().to_string(),
            size: f["size"].as_u64().ok_or("목록의 size 가 수가 아니다")?,
            sha256: f["sha256"].as_str().unwrap_or_default().to_string(),
            role: match f.get("role") {
                None | Some(Value::Null) => ROLE_OPERATOR.to_string(),
                Some(r) => r.as_str().unwrap_or_default().to_string(),
            },
        };
        if file.role != ROLE_OPERATOR && file.role != ROLE_RUNNER {
            return Err("목록의 role 을 모른다".into());
        }
        if !safe_file_name(&file.name) {
            return Err("목록의 파일 이름이 한 마디 이름이 아니다".into());
        }
        if file.sha256.len() != 64 || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("목록의 sha256 꼴이 틀렸다".into());
        }
        if file.size == 0 || file.size > MAX_BINARY_BYTES {
            return Err("목록의 size 가 범위 밖이다".into());
        }
        files.push(file);
    }
    Ok(Manifest { version, files })
}

/// 목록 바이트의 ed25519 서명을 검증한다. 공개키가 없으면 거절한다.
pub fn verify_signature(
    pubkey_b64: Option<&str>,
    manifest: &[u8],
    sig_b64: &str,
) -> Result<(), String> {
    let key = pubkey_b64
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or("서명 키 없음 — 이 빌드에는 업데이트 서명 공개키가 없다")?;
    let key = STANDARD
        .decode(key)
        .map_err(|_| "서명 공개키 꼴이 틀렸다".to_string())?;
    let sig = STANDARD
        .decode(sig_b64.trim())
        .map_err(|_| "서명 꼴이 틀렸다".to_string())?;
    if key.len() != 32 || sig.len() != 64 {
        return Err("서명 또는 공개키 길이가 틀렸다".into());
    }
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key)
        .verify(manifest, &sig)
        .map_err(|_| "목록 서명 검증 실패".to_string())
}

/// 판 판정. `Ok(true)` 는 바꿀 것이 있음, `Ok(false)` 는 이미 그 판.
pub fn check_target(
    current: &str,
    manifest_version: &str,
    requested: Option<&str>,
    allow_downgrade: bool,
) -> Result<bool, String> {
    let cur = parse_version(current).ok_or("지금 판을 모른다(릴리스 빌드가 아니다)")?;
    let got = parse_version(manifest_version).ok_or("목록의 판을 읽을 수 없다")?;
    if let Some(r) = requested {
        let want = parse_version(r).ok_or("--target 판을 읽을 수 없다")?;
        if want != got {
            return Err(format!(
                "목록의 판({manifest_version})이 요청한 판({r})과 다르다"
            ));
        }
    }
    if got == cur {
        return Ok(false);
    }
    if got < cur && !allow_downgrade {
        return Err(format!(
            "다운그레이드 거절: 목표 {manifest_version} < 지금 {current} (--allow-downgrade 로만)"
        ));
    }
    Ok(true)
}

pub fn platform_key(os: &str, arch: &str) -> String {
    format!("{os}-{arch}")
}

/// 이 플랫폼의 오퍼레이터 파일.
pub fn pick_file<'a>(m: &'a Manifest, platform: &str) -> Result<&'a ManifestFile, String> {
    pick_role(m, platform, ROLE_OPERATOR)
}

/// 이 플랫폼의 그 역할(`operator`·`runner`) 파일 — 꼭 하나여야 한다.
pub fn pick_role<'a>(
    m: &'a Manifest,
    platform: &str,
    role: &str,
) -> Result<&'a ManifestFile, String> {
    let mut it = m
        .files
        .iter()
        .filter(|f| f.platform == platform && f.role == role);
    match (it.next(), it.next()) {
        (Some(f), None) => Ok(f),
        (None, _) => Err(format!("목록에 이 플랫폼({platform})의 {role} 파일이 없다")),
        _ => Err(format!(
            "목록에 이 플랫폼({platform})의 {role} 파일이 여럿이다"
        )),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 받은 바이트가 목록의 크기·sha256 과 같은가.
pub fn verify_bytes(file: &ManifestFile, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != file.size {
        return Err(format!(
            "크기가 다르다: 목록 {} · 받은 것 {}",
            file.size,
            bytes.len()
        ));
    }
    if !sha256_hex(bytes).eq_ignore_ascii_case(&file.sha256) {
        return Err("sha256 이 다르다".into());
    }
    Ok(())
}

/// 받아도 되는 주소인가 — https 이고, 허락한 호스트이고, 사용자 정보·포트가 없다.
pub fn check_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("https 가 아닌 주소는 받지 않는다")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') || authority.contains(':') {
        return Err("주소에 사용자 정보·포트가 있다".into());
    }
    let host = authority.to_ascii_lowercase();
    if ALLOWED_HOSTS.contains(&host.as_str()) {
        Ok(())
    } else {
        Err(format!("허락하지 않은 호스트에서 받지 않는다: {host}"))
    }
}

/// 한 걸음 받기의 결과 — 본문이거나, 넘어갈 주소다.
pub enum Hop {
    Body(Vec<u8>),
    Redirect(String),
}

/// 리다이렉트를 손으로 따라가며 걸음마다 `check_url` 을 거친다.
pub fn fetch_checked(
    url: &str,
    max_bytes: u64,
    hop: &dyn Fn(&str, u64) -> Result<Hop, String>,
) -> Result<Vec<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..MAX_HOPS {
        check_url(&url)?;
        match hop(&url, max_bytes)? {
            Hop::Body(b) => return Ok(b),
            Hop::Redirect(next) => url = next,
        }
    }
    Err("리다이렉트가 너무 많다".into())
}

fn http_hop(url: &str, max_bytes: u64) -> Result<Hop, String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(300)))
            .build(),
    );
    let mut res = agent
        .get(url)
        .call()
        .map_err(|e| format!("받기 실패: {e}"))?;
    let status = res.status();
    if status.is_redirection() {
        let loc = res
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or("리다이렉트에 location 이 없다")?;
        return Ok(Hop::Redirect(loc.to_string()));
    }
    if !status.is_success() {
        return Err(format!("받기 실패: HTTP {}", status.as_u16()));
    }
    let mut buf = Vec::new();
    res.body_mut()
        .as_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("받기 실패: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err("받은 것이 너무 크다".into());
    }
    Ok(Hop::Body(buf))
}

/// 바꿀 파일 하나 — 자리(`exe`)와 목록의 줄, 받은 바이트.
pub struct Swap<'a> {
    pub exe: &'a Path,
    pub file: &'a ManifestFile,
    pub bytes: &'a [u8],
}

fn base_name(exe: &Path) -> Result<&str, String> {
    exe.file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "실행 파일 이름을 모른다".to_string())
}

/// `exe` 의 보관본 자리(`<이름>.prev`).
pub fn prev_path(exe: &Path) -> Result<PathBuf, String> {
    let dir = exe.parent().ok_or("실행 파일의 폴더를 모른다")?;
    Ok(dir.join(format!("{}.prev", base_name(exe)?)))
}

/// 검증한 바이트로 `exe` 를 바꾼다. 실패하면 원래 바이너리로 되돌린다.
///
/// 임시 파일은 `exe` 옆(같은 파일 시스템)의 0700 폴더 안에 **새로** 만든다. 쓴 뒤 다시 읽어 `file` 과 맞춰 본 것만
/// rename 한다. `self_check` 는 바꾼 뒤의 `exe` 가 뜨는지 본다.
#[cfg(unix)]
pub fn install(
    exe: &Path,
    file: &ManifestFile,
    bytes: &[u8],
    self_check: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    install_all(&[Swap { exe, file, bytes }], self_check).map(|mut v| v.remove(0))
}

/// 여러 파일(오퍼레이터와 러너)을 **함께** 바꾼다 — 전부 바뀌거나 전부 원래대로다.
///
/// 차례: 모두 검증 → 모두 임시 폴더에 쓰고 다시 읽어 맞춤 → 모두 `.prev` 로 보관 → 모두 rename → 하나씩 자기 점검.
/// 보관 뒤의 어느 걸음이 실패해도 이미 바꾼 것을 `.prev` 로 되돌린다. 파일들은 한 폴더에 있어야 한다.
#[cfg(unix)]
pub fn install_all(
    swaps: &[Swap<'_>],
    self_check: &dyn Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>, String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let first = swaps.first().ok_or("바꿀 파일이 없다")?;
    // 파일 시스템에 손대기 전에 전부 본다.
    for s in swaps {
        verify_bytes(s.file, s.bytes)?;
    }
    let dir = first.exe.parent().ok_or("실행 파일의 폴더를 모른다")?;
    if swaps.iter().any(|s| s.exe.parent() != Some(dir)) {
        return Err("바꿀 파일들이 한 폴더에 있지 않다".into());
    }
    let stage = dir.join(format!(
        ".{}.update.{}",
        base_name(first.exe)?,
        std::process::id()
    ));
    // create(재귀 아님) — 이미 있으면(남이 미리 놓은 폴더·링크) 실패한다.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(|e| format!("임시 폴더를 만들 수 없다: {e}"))?;
    let restore = |i: usize, s: &Swap<'_>| -> std::io::Result<()> {
        let back = stage.join(format!("back{i}"));
        std::fs::copy(prev_path(s.exe).map_err(std::io::Error::other)?, &back)?;
        std::fs::rename(&back, s.exe)
    };
    let result = (|| -> Result<Vec<PathBuf>, String> {
        let mut news = Vec::new();
        for (i, s) in swaps.iter().enumerate() {
            let new = stage.join(format!("new{i}"));
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&new)
                .map_err(|e| format!("임시 파일을 만들 수 없다: {e}"))?;
            f.write_all(s.bytes)
                .map_err(|e| format!("쓰기 실패: {e}"))?;
            f.sync_all().map_err(|e| format!("쓰기 실패: {e}"))?;
            drop(f);
            // 쓴 것을 다시 읽어 맞춘다 — rename 할 파일이 검증한 바로 그 내용이어야 한다.
            let written = std::fs::read(&new).map_err(|e| format!("다시 읽기 실패: {e}"))?;
            verify_bytes(s.file, &written)?;
            news.push(new);
        }
        // 지금 바이너리를 보관한다(복사 → rename, 반쯤 쓰인 `.prev` 를 남기지 않는다).
        let mut prevs = Vec::new();
        for (i, s) in swaps.iter().enumerate() {
            let prev = prev_path(s.exe)?;
            let keep = stage.join(format!("prev{i}"));
            std::fs::copy(s.exe, &keep).map_err(|e| format!("보관 실패: {e}"))?;
            std::fs::rename(&keep, &prev).map_err(|e| format!("보관 실패: {e}"))?;
            prevs.push(prev);
        }
        let mut swapped = 0;
        let mut failure = None;
        for (s, new) in swaps.iter().zip(&news) {
            if let Err(e) = std::fs::rename(new, s.exe) {
                failure = Some(format!("교체 실패: {e}"));
                break;
            }
            swapped += 1;
        }
        if failure.is_none() && !swaps.iter().all(|s| self_check(s.exe)) {
            failure = Some("새 바이너리의 자기 점검 실패".to_string());
        }
        if let Some(why) = failure {
            // 하나가 안 되돌려져도 나머지는 끝까지 되돌린다 — 못 되돌린 것은 이름과 함께 모아 낸다.
            let failed: Vec<String> = swaps
                .iter()
                .enumerate()
                .take(swapped)
                .filter_map(|(i, s)| {
                    restore(i, s)
                        .err()
                        .map(|e| format!("{}: {e}", base_name(s.exe).unwrap_or("?")))
                })
                .collect();
            return Err(if failed.is_empty() {
                format!("{why} — 이전 판으로 되돌렸다")
            } else {
                format!("{why}, 되돌림도 실패({})", failed.join("; "))
            });
        }
        Ok(prevs)
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// 묶음의 판 표지(`<PREFIX>/VERSION`, `install.sh` 가 쓴다)를 디스크의 바이너리와 맞춘다. 실패해도 조용히 넘어간다.
///
/// `exe` 가 `<PREFIX>/bin/` 아래이고 표지가 **이미 보통 파일로 있을 때만** 고친다(새로 만들지 않고, 링크는 따라가지
/// 않는다). 적는 것은 `a.b.c` 꼴로 읽히는 판뿐이다. 옆에 새로 만들어 쓰고 rename 한다.
#[cfg(unix)]
pub fn note_version(exe: &Path, version: &str) {
    use std::os::unix::fs::OpenOptionsExt;
    if parse_version(version).is_none() {
        return;
    }
    let Some(prefix) = exe
        .parent()
        .filter(|d| d.file_name().is_some_and(|n| n == "bin"))
        .and_then(Path::parent)
    else {
        return;
    };
    let marker = prefix.join("VERSION");
    if !std::fs::symlink_metadata(&marker).is_ok_and(|m| m.file_type().is_file()) {
        return;
    }
    let tmp = prefix.join(format!(".VERSION.{}", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)
        .and_then(|mut f| f.write_all(format!("{version}\n").as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, &marker));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// `exe` 를 보관본(`.prev`)으로 되돌린다 — 새 판이 뜨자마자 죽기를 되풀이할 때 `auto_update` 가 쓴다.
/// 보관본이 없으면 실패한다(아무것도 바꾸지 않는다).
#[cfg(unix)]
pub fn restore_prev(exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let prev = prev_path(exe)?;
    let dir = exe.parent().ok_or("실행 파일의 폴더를 모른다")?;
    let stage = dir.join(format!(
        ".{}.rollback.{}",
        base_name(exe)?,
        std::process::id()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(|e| format!("임시 폴더를 만들 수 없다: {e}"))?;
    let back = stage.join("back");
    let result = std::fs::copy(&prev, &back)
        .and_then(|_| std::fs::set_permissions(&back, std::fs::Permissions::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&back, exe))
        .map_err(|e| format!("되돌림 실패: {e}"));
    let _ = std::fs::remove_dir_all(&stage);
    result
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct UpdateArgs {
    pub check: bool,
    pub target: Option<String>,
    pub allow_downgrade: bool,
}

pub fn parse_update_args(argv: &[String]) -> Result<UpdateArgs, String> {
    let mut a = UpdateArgs::default();
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--check" => a.check = true,
            "--allow-downgrade" => a.allow_downgrade = true,
            "--target" => {
                let v = it.next().ok_or("--target 에 판이 없다")?;
                parse_version(v).ok_or("--target 판을 읽을 수 없다")?;
                a.target = Some(v.strip_prefix('v').unwrap_or(v).to_string());
            }
            other => return Err(format!("모르는 인자: {other}")),
        }
    }
    Ok(a)
}

fn asset_url(target: Option<&str>, name: &str) -> String {
    match target {
        Some(v) => format!("{RELEASES}/download/v{v}/{name}"),
        None => format!("{RELEASES}/latest/download/{name}"),
    }
}

/// 이 빌드에 서명 공개키가 구워져 있는가 — 없으면 `update` 도 자동 루프도 아무것도 받지 않는다.
pub fn has_pubkey() -> bool {
    PUBKEY_B64.map(str::trim).is_some_and(|k| !k.is_empty())
}

/// 릴리스가 구운 이 바이너리의 판(없으면 빈 문자열 — 개발 빌드).
pub fn current_version() -> &'static str {
    option_env!("HARKROOM_BUILD_VERSION").unwrap_or_default()
}

/// 한 걸음 받기 — 시험이 네트워크 없이 갈아 끼운다.
pub type HopFn<'a> = &'a dyn Fn(&str, u64) -> Result<Hop, String>;

/// 서명된 목록을 받아 검증하고 판을 판정한다. `Ok(None)` 은 이미 그 판.
///
/// 파일은 받지 않는다 — 자동 루프가 주기마다 부르는 가벼운 걸음이다.
pub fn probe(
    pubkey_b64: Option<&str>,
    current: &str,
    target: Option<&str>,
    allow_downgrade: bool,
    hop: HopFn<'_>,
) -> Result<Option<Manifest>, String> {
    probe_staged(pubkey_b64, current, target, allow_downgrade, hop).map_err(|(_, e)| e)
}

/// 확인이 어디서 틀어졌는가. 글(`String`)은 로그에만 남기고, 서버에 알릴 때는 이 갈래만 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFail {
    /// 목록·서명을 받지 못했다(네트워크·주소).
    Fetch,
    /// 받았지만 서명이 맞지 않거나 목록 꼴이 틀렸다.
    Verify,
    /// 키 없음·판 판정 거절.
    Other,
}

/// `probe` 와 같고, 실패에 갈래를 붙인다.
pub fn probe_staged(
    pubkey_b64: Option<&str>,
    current: &str,
    target: Option<&str>,
    allow_downgrade: bool,
    hop: HopFn<'_>,
) -> Result<Option<Manifest>, (ProbeFail, String)> {
    // 키가 없으면 네트워크에 나가기 전에 거절한다.
    if pubkey_b64.map(str::trim).is_none_or(str::is_empty) {
        return Err((
            ProbeFail::Other,
            "서명 키 없음 — 이 빌드에는 업데이트 서명 공개키가 없다".into(),
        ));
    }
    let fetch = |e| (ProbeFail::Fetch, e);
    let verify = |e| (ProbeFail::Verify, e);
    let manifest_bytes =
        fetch_checked(&asset_url(target, MANIFEST_NAME), MAX_MANIFEST_BYTES, hop).map_err(fetch)?;
    let sig = fetch_checked(
        &asset_url(target, &format!("{MANIFEST_NAME}.sig")),
        MAX_MANIFEST_BYTES,
        hop,
    )
    .map_err(fetch)?;
    verify_signature(pubkey_b64, &manifest_bytes, &String::from_utf8_lossy(&sig))
        .map_err(verify)?;
    let manifest = parse_manifest(&manifest_bytes).map_err(verify)?;
    if !check_target(current, &manifest.version, target, allow_downgrade)
        .map_err(|e| (ProbeFail::Other, e))?
    {
        return Ok(None);
    }
    Ok(Some(manifest))
}

/// 받아서 검증까지 끝낸 파일 묶음 — 오퍼레이터가 먼저고, 러너는 옆에 러너가 있을 때만 있다.
pub struct Fetched {
    pub operator: (ManifestFile, Vec<u8>),
    pub runner: Option<(ManifestFile, Vec<u8>)>,
}

/// 목록의 제 플랫폼 파일을 받아 크기·sha256 을 맞춘다. `with_runner` 면 러너 파일이 목록에 **있어야** 한다.
pub fn fetch_files(
    manifest: &Manifest,
    platform: &str,
    with_runner: bool,
    hop: HopFn<'_>,
) -> Result<Fetched, String> {
    download_files(manifest, platform, with_runner, hop)?.verify()
}

/// 받기만 한 묶음 — **아직 맞춰 보지 않았다**. `verify` 를 거쳐야 `Fetched` 가 된다.
pub struct Downloaded(Fetched);

impl Downloaded {
    /// 받은 바이트를 목록의 크기·sha256 과 맞춘다.
    pub fn verify(self) -> Result<Fetched, String> {
        verify_bytes(&self.0.operator.0, &self.0.operator.1)?;
        if let Some((file, bytes)) = &self.0.runner {
            verify_bytes(file, bytes)?;
        }
        Ok(self.0)
    }
}

/// 목록의 제 플랫폼 파일을 받는다(맞추기는 `Downloaded::verify`). 받기와 검증을 따로 알릴 수 있게 나눴다.
pub fn download_files(
    manifest: &Manifest,
    platform: &str,
    with_runner: bool,
    hop: HopFn<'_>,
) -> Result<Downloaded, String> {
    let get = |role: &str| -> Result<(ManifestFile, Vec<u8>), String> {
        let file = pick_role(manifest, platform, role)?;
        // 파일은 목록과 같은 릴리스(목록의 판)에서 받는다.
        let bytes = fetch_checked(
            &asset_url(Some(&manifest.version), &file.name),
            file.size,
            hop,
        )?;
        Ok((file.clone(), bytes))
    };
    // 러너 줄이 없으면 오퍼레이터를 받기 전에 거절한다.
    if with_runner {
        pick_role(manifest, platform, ROLE_RUNNER)
            .map_err(|e| format!("{e} — 오퍼레이터만 바꾸면 러너와 판이 어긋난다"))?;
    }
    Ok(Downloaded(Fetched {
        operator: get(ROLE_OPERATOR)?,
        runner: if with_runner {
            Some(get(ROLE_RUNNER)?)
        } else {
            None
        },
    }))
}

/// 자동 루프의 확인 걸음 — 최신 릴리스의 목록을 구운 공개키로 검증한다(다운그레이드는 거절).
pub fn probe_latest(current: &str) -> Result<Option<Manifest>, (ProbeFail, String)> {
    probe_staged(PUBKEY_B64, current, None, false, &http_hop)
}

/// 자동 루프의 받기 걸음(검증 전).
pub fn download_latest_files(
    manifest: &Manifest,
    platform: &str,
    with_runner: bool,
) -> Result<Downloaded, String> {
    download_files(manifest, platform, with_runner, &http_hop)
}

/// 이 프로세스의 실행 파일 자리와, 그 옆에 러너가 있으면 러너 자리.
pub fn self_paths() -> Result<(PathBuf, Option<PathBuf>), String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| format!("실행 파일 자리를 모른다: {e}"))?;
    let runner = exe
        .parent()
        .map(crate::serve::runner_beside)
        .filter(|p| p.is_file());
    Ok((exe, runner))
}

/// `--version` 이 뜨고 그 줄에 목표 판이 있는가.
fn version_self_check(p: &Path, version: &str) -> bool {
    std::process::Command::new(p)
        .arg("--version")
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(version))
        .unwrap_or(false)
}

/// 디스크의 `exe` 가 이미 그 판인가(같은 바이너리를 쓰는 다른 `serve` 가 먼저 바꿨을 때).
pub fn on_disk_is(exe: &Path, version: &str) -> bool {
    version_self_check(exe, version)
}

/// 받은 묶음으로 `exe`(와 `runner`)를 바꾼다. 돌려주는 것은 오퍼레이터의 보관본 자리.
#[cfg(unix)]
pub fn apply(
    version: &str,
    exe: &Path,
    runner: Option<&Path>,
    fetched: &Fetched,
) -> Result<PathBuf, String> {
    let mut swaps = vec![Swap {
        exe,
        file: &fetched.operator.0,
        bytes: &fetched.operator.1,
    }];
    match (runner, &fetched.runner) {
        (Some(r), Some((file, bytes))) => swaps.push(Swap {
            exe: r,
            file,
            bytes,
        }),
        (None, None) => {}
        _ => return Err("러너 자리와 받은 러너 파일이 짝이 맞지 않는다".into()),
    }
    let prev = install_all(&swaps, &|p| version_self_check(p, version)).map(|mut v| v.remove(0))?;
    note_version(exe, version);
    Ok(prev)
}

fn run(args: &UpdateArgs) -> Result<String, String> {
    let current = current_version();
    let target = args.target.as_deref();
    let Some(manifest) = probe(PUBKEY_B64, current, target, args.allow_downgrade, &http_hop)?
    else {
        return Ok(format!("이미 {} 이다", target.unwrap_or(current)));
    };
    let (exe, runner) = self_paths()?;
    let platform = platform_key(std::env::consts::OS, std::env::consts::ARCH);
    let fetched = fetch_files(&manifest, &platform, runner.is_some(), &http_hop)?;
    if args.check {
        return Ok(format!(
            "{current} → {} 검증 통과(--check: 바꾸지 않았다)",
            manifest.version
        ));
    }
    let kind = crate::hello::install_kind_of(&exe.to_string_lossy(), false, !current.is_empty());
    if kind != "bundle" {
        return Err(match kind {
            "app" => "앱 번들 안의 오퍼레이터다 — 앱 업데이트를 쓰라".to_string(),
            _ => "릴리스 묶음으로 깐 오퍼레이터가 아니다 — 바꾸지 않는다".to_string(),
        });
    }
    #[cfg(unix)]
    {
        let prev = apply(&manifest.version, &exe, runner.as_deref(), &fetched)?;
        Ok(format!(
            "{current} → {} 로 바꿨다(이전 판: {}{}) — 도는 오퍼레이터는 다시 띄워야 새 판이 된다",
            manifest.version,
            prev.display(),
            if runner.is_some() {
                " · 러너도 함께"
            } else {
                ""
            }
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = (&fetched, &runner);
        Err("이 플랫폼에서는 바꾸지 않는다".to_string())
    }
}

/// `(stdout, stderr, exit)` — 인자 오류 2, 거절·실패 1.
pub fn update_main(argv: &[String]) -> (String, String, i32) {
    let args = match parse_update_args(argv) {
        Ok(a) => a,
        Err(e) => return (String::new(), e, 2),
    };
    match run(&args) {
        Ok(out) => (out, String::new(), 0),
        Err(e) => (String::new(), format!("update: {e}"), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;

    fn keypair() -> ring::signature::Ed25519KeyPair {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    fn file_for(bytes: &[u8]) -> ManifestFile {
        ManifestFile {
            platform: "linux-x86_64".into(),
            name: "harkroom-operator-linux-x86_64".into(),
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            role: ROLE_OPERATOR.into(),
        }
    }

    fn manifest_json(name: &str) -> String {
        format!(
            r#"{{"version":"1.2.3","files":[{{"platform":"linux-x86_64","name":"{name}","size":3,"sha256":"{}"}}]}}"#,
            sha256_hex(b"abc")
        )
    }

    #[cfg(unix)]
    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.5.63"), Some((0, 5, 63)));
        for bad in ["", "1.2", "1.2.3.4", "1.2.3-rc1", "1..3", "a.b.c", "1.2.+3"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn manifest_parses_and_rejects_path_escape() {
        let m = parse_manifest(manifest_json("op-linux").as_bytes()).unwrap();
        assert_eq!(m.version, "1.2.3");
        assert_eq!(pick_file(&m, "linux-x86_64").unwrap().name, "op-linux");
        assert!(pick_file(&m, "linux-aarch64").is_err());
        assert!(pick_role(&m, "linux-x86_64", ROLE_RUNNER).is_err());
        for bad in [
            "../op",
            "a/b",
            "/etc/passwd",
            "..",
            ".hidden",
            "a\\\\b",
            "",
            "a..b",
            "a b",
        ] {
            assert!(
                parse_manifest(manifest_json(bad).as_bytes()).is_err(),
                "{bad}"
            );
        }
        assert!(parse_manifest(b"not json").is_err());
        assert!(parse_manifest(br#"{"version":"1.2.3"}"#).is_err());
    }

    /// 릴리스의 서명 도구(`ops/operator-manifest.py`)가 만든 목록·서명을 이 검증이 받는다 — 두 쪽의 꼴이 같다.
    /// 픽스처는 버리는 키로 만들었다(개인키는 저장소에 없다).
    #[test]
    fn release_tool_output_verifies_and_parses() {
        let key = include_str!("../fixtures/update-manifest/pubkey");
        let body = include_bytes!("../fixtures/update-manifest/operator-manifest.json");
        let sig = include_str!("../fixtures/update-manifest/operator-manifest.json.sig");
        verify_signature(Some(key), body, sig).unwrap();
        let mut tampered = body.to_vec();
        tampered.push(b' ');
        assert!(verify_signature(Some(key), &tampered, sig).is_err());
        let m = parse_manifest(body).unwrap();
        assert_eq!(m.version, "1.2.3");
        for arch in ["x86_64", "aarch64"] {
            let f = pick_file(&m, &platform_key("linux", arch)).unwrap();
            assert_eq!(f.name, format!("harkroom-operator-linux-{arch}"));
            // 도구는 러너도 싣는다 — 옆에 러너가 있는 오퍼레이터가 받아들이는 목록이다.
            let r = pick_role(&m, &platform_key("linux", arch), ROLE_RUNNER).unwrap();
            assert_eq!(r.name, format!("harkroom-runner-linux-{arch}"));
        }
    }

    #[test]
    fn signature_required_and_checked() {
        let kp = keypair();
        let key = STANDARD.encode(kp.public_key().as_ref());
        let body = manifest_json("op");
        let sig = STANDARD.encode(kp.sign(body.as_bytes()).as_ref());
        assert!(verify_signature(Some(&key), body.as_bytes(), &sig).is_ok());
        // 키가 없거나 비었으면 거절.
        for none in [None, Some(""), Some("  ")] {
            let e = verify_signature(none, body.as_bytes(), &sig).unwrap_err();
            assert!(e.starts_with("서명 키 없음"), "{e}");
        }
        // 한 글자라도 바뀐 목록·다른 키·깨진 서명은 거절.
        let tampered = body.replace("1.2.3", "9.9.9");
        assert!(verify_signature(Some(&key), tampered.as_bytes(), &sig).is_err());
        let other = STANDARD.encode(keypair().public_key().as_ref());
        assert!(verify_signature(Some(&other), body.as_bytes(), &sig).is_err());
        assert!(verify_signature(Some(&key), body.as_bytes(), "AAAA").is_err());
        assert!(verify_signature(Some(&key), body.as_bytes(), "").is_err());
    }

    #[test]
    fn target_rules() {
        assert_eq!(check_target("1.2.3", "1.2.4", None, false), Ok(true));
        assert_eq!(check_target("1.2.3", "1.2.3", None, false), Ok(false));
        assert_eq!(
            check_target("1.2.3", "v1.2.4", Some("1.2.4"), false),
            Ok(true)
        );
        // 다운그레이드는 명시 옵션으로만.
        assert!(check_target("1.2.3", "1.2.2", None, false).is_err());
        assert!(check_target("1.10.0", "1.9.9", Some("1.9.9"), false).is_err());
        assert_eq!(
            check_target("1.2.3", "1.2.2", Some("1.2.2"), true),
            Ok(true)
        );
        // 목록의 판이 요청과 다르면 거절(옵션이 있어도).
        assert!(check_target("1.2.3", "1.2.5", Some("1.2.4"), true).is_err());
        // 지금 판을 모르면 거절.
        assert!(check_target("", "1.2.4", None, true).is_err());
    }

    #[test]
    fn bytes_must_match_size_and_hash() {
        let f = file_for(b"abc");
        assert!(verify_bytes(&f, b"abc").is_ok());
        assert!(verify_bytes(&f, b"abd").is_err());
        assert!(verify_bytes(&f, b"abcd").is_err());
    }

    #[test]
    fn urls_and_redirects_stay_on_allowed_hosts() {
        assert!(check_url("https://github.com/o/r/releases/latest/download/x").is_ok());
        assert!(check_url("https://GitHub.com/x").is_ok());
        for bad in [
            "http://github.com/x",
            "https://evil.example/x",
            "https://github.com.evil.example/x",
            "https://github.com@evil.example/x",
            "https://evil.example#github.com/x",
            "https://github.com:8443/x",
            "file:///etc/passwd",
            "/relative",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        // 허락한 호스트로 넘어가는 것은 따라간다.
        let ok = fetch_checked("https://github.com/a", 10, &|u, _| {
            Ok(if u.ends_with("/a") {
                Hop::Redirect("https://objects.githubusercontent.com/b".into())
            } else {
                Hop::Body(b"ok".to_vec())
            })
        });
        assert_eq!(ok.unwrap(), b"ok");
        // 다른 호스트로 넘기면 그 호스트에는 요청조차 보내지 않는다.
        let asked = std::cell::RefCell::new(Vec::new());
        let r = fetch_checked("https://github.com/a", 10, &|u, _| {
            asked.borrow_mut().push(u.to_string());
            Ok(Hop::Redirect("https://evil.example/b".into()))
        });
        assert!(r.is_err());
        assert_eq!(*asked.borrow(), vec!["https://github.com/a".to_string()]);
        // 끝없는 리다이렉트는 끊는다.
        let r = fetch_checked("https://github.com/a", 10, &|_, _| {
            Ok(Hop::Redirect("https://github.com/a".into()))
        });
        assert!(r.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn install_swaps_and_keeps_prev() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("swap");
        let exe = d.join("op");
        std::fs::write(&exe, b"old").unwrap();
        let seen_mode = std::cell::Cell::new(0);
        let prev = install(&exe, &file_for(b"new!"), b"new!", &|p| {
            // 자기 점검 때 임시 폴더는 소유자만 들어갈 수 있다.
            let stage = p
                .parent()
                .unwrap()
                .join(format!(".op.update.{}", std::process::id()));
            seen_mode.set(std::fs::metadata(stage).unwrap().permissions().mode() & 0o777);
            std::fs::read(p).unwrap() == b"new!"
        })
        .unwrap();
        assert_eq!(seen_mode.get(), 0o700);
        assert_eq!(std::fs::read(&exe).unwrap(), b"new!");
        assert_eq!(std::fs::read(&prev).unwrap(), b"old");
        assert_eq!(prev, d.join("op.prev"));
        assert_ne!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o100,
            0
        );
        // 임시 폴더는 남지 않는다.
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn install_rolls_back_when_self_check_fails() {
        let d = tmp("rollback");
        let exe = d.join("op");
        std::fs::write(&exe, b"old").unwrap();
        let e = install(&exe, &file_for(b"broken"), b"broken", &|_| false).unwrap_err();
        assert!(e.contains("되돌렸다"), "{e}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_unverified_bytes_and_preplaced_stage() {
        let d = tmp("refuse");
        let exe = d.join("op");
        std::fs::write(&exe, b"old").unwrap();
        // 목록과 다른 바이트는 파일 시스템에 손대기 전에 거절.
        assert!(install(&exe, &file_for(b"good"), b"evil", &|_| true).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert!(!d.join("op.prev").exists());
        // 임시 폴더 자리에 남이 미리 놓은 것이 있으면 거절(그 안에 쓰지 않는다).
        let stage = d.join(format!(".op.update.{}", std::process::id()));
        std::fs::create_dir(&stage).unwrap();
        assert!(install(&exe, &file_for(b"good"), b"good", &|_| true).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn runner_file_for(bytes: &[u8]) -> ManifestFile {
        ManifestFile {
            name: "harkroom-runner-linux-x86_64".into(),
            role: ROLE_RUNNER.into(),
            ..file_for(bytes)
        }
    }

    #[test]
    fn manifest_roles() {
        let two = format!(
            r#"{{"version":"1.2.3","files":[
                {{"platform":"linux-x86_64","name":"op","size":3,"sha256":"{h}"}},
                {{"platform":"linux-x86_64","role":"runner","name":"run","size":3,"sha256":"{h}"}}]}}"#,
            h = sha256_hex(b"abc")
        );
        let m = parse_manifest(two.as_bytes()).unwrap();
        // role 이 없는 줄은 오퍼레이터다. 같은 플랫폼의 두 역할은 서로 섞이지 않는다.
        assert_eq!(pick_file(&m, "linux-x86_64").unwrap().name, "op");
        assert_eq!(
            pick_role(&m, "linux-x86_64", ROLE_RUNNER).unwrap().name,
            "run"
        );
        for bad in [r#""role":"shell""#, r#""role":7"#, r#""role":"""#] {
            let j = two.replace(r#""role":"runner""#, bad);
            assert!(parse_manifest(j.as_bytes()).is_err(), "{bad}");
        }
    }

    /// 목록·서명·파일을 주소 끝 이름으로 내주는 가짜 받기. 부른 주소를 적는다.
    fn serve_assets<'a>(
        assets: &'a [(&'a str, Vec<u8>)],
        asked: &'a std::cell::RefCell<Vec<String>>,
    ) -> impl Fn(&str, u64) -> Result<Hop, String> + 'a {
        move |url, _| {
            asked.borrow_mut().push(url.to_string());
            let name = url.rsplit('/').next().unwrap_or_default();
            assets
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, b)| Hop::Body(b.clone()))
                .ok_or_else(|| format!("받기 실패: HTTP 404 ({name})"))
        }
    }

    fn signed(kp: &ring::signature::Ed25519KeyPair, manifest: &str) -> (String, Vec<u8>) {
        (
            STANDARD.encode(kp.public_key().as_ref()),
            STANDARD
                .encode(kp.sign(manifest.as_bytes()).as_ref())
                .into_bytes(),
        )
    }

    #[test]
    fn probe_needs_key_and_signature_before_trusting_the_version() {
        let kp = keypair();
        let body = manifest_json("op");
        let (key, sig) = signed(&kp, &body);
        let assets = [
            (MANIFEST_NAME, body.clone().into_bytes()),
            ("operator-manifest.json.sig", sig.clone()),
        ];
        let asked = std::cell::RefCell::new(Vec::new());
        let hop = serve_assets(&assets, &asked);
        // 새 판이면 목록을, 같은 판이면 None 을 준다.
        let m = probe(Some(&key), "1.2.2", None, false, &hop)
            .unwrap()
            .unwrap();
        assert_eq!(m.version, "1.2.3");
        assert_eq!(probe(Some(&key), "1.2.3", None, false, &hop), Ok(None));
        // 목록보다 높은 판에서는 거절한다(자동 루프는 내려가지 않는다).
        assert!(probe(Some(&key), "1.2.4", None, false, &hop).is_err());
        // 키가 없으면 어디에도 묻지 않는다.
        asked.borrow_mut().clear();
        assert!(probe(None, "1.2.2", None, false, &hop).is_err());
        assert!(probe(Some(" "), "1.2.2", None, false, &hop).is_err());
        assert!(asked.borrow().is_empty());
        // 다른 키로 서명된 목록·서명이 없는 목록은 판을 읽기 전에 거절한다.
        let other = STANDARD.encode(keypair().public_key().as_ref());
        assert!(probe(Some(&other), "1.2.2", None, false, &hop).is_err());
        // 실패의 갈래 — 서명이 틀리면 Verify, 받지 못하면 Fetch, 키 없음·판 거절은 Other.
        let kind = |r: Result<Option<Manifest>, (ProbeFail, String)>| r.err().map(|(k, _)| k);
        assert_eq!(
            kind(probe_staged(Some(&other), "1.2.2", None, false, &hop)),
            Some(ProbeFail::Verify)
        );
        assert_eq!(
            kind(probe_staged(Some(&key), "1.2.4", None, false, &hop)),
            Some(ProbeFail::Other)
        );
        assert_eq!(
            kind(probe_staged(None, "1.2.2", None, false, &hop)),
            Some(ProbeFail::Other)
        );
        let unsigned = [(MANIFEST_NAME, body.into_bytes())];
        let hop = serve_assets(&unsigned, &asked);
        assert!(probe(Some(&key), "1.2.2", None, false, &hop).is_err());
        assert_eq!(
            kind(probe_staged(Some(&key), "1.2.2", None, false, &hop)),
            Some(ProbeFail::Fetch)
        );
    }

    #[test]
    fn fetch_requires_the_runner_line_when_a_runner_sits_beside() {
        let op = file_for(b"abc");
        let run = runner_file_for(b"runner!");
        let asked = std::cell::RefCell::new(Vec::new());
        let assets = [
            (op.name.as_str(), b"abc".to_vec()),
            (run.name.as_str(), b"runner!".to_vec()),
        ];
        let hop = serve_assets(&assets, &asked);
        let both = Manifest {
            version: "1.2.3".into(),
            files: vec![op.clone(), run.clone()],
        };
        let f = fetch_files(&both, "linux-x86_64", true, &hop).unwrap();
        assert_eq!(f.operator.1, b"abc");
        assert_eq!(f.runner.unwrap().1, b"runner!");
        // 파일은 목록의 판(릴리스)에서 받는다.
        assert!(
            asked
                .borrow()
                .iter()
                .all(|u| u.contains("/download/v1.2.3/"))
        );
        // 옆에 러너가 없으면 러너를 받지 않는다.
        asked.borrow_mut().clear();
        let f = fetch_files(&both, "linux-x86_64", false, &hop).unwrap();
        assert!(f.runner.is_none());
        assert_eq!(asked.borrow().len(), 1);
        // 러너 줄이 없는 목록은 아무것도 받기 전에 거절한다.
        asked.borrow_mut().clear();
        let only_op = Manifest {
            version: "1.2.3".into(),
            files: vec![op.clone()],
        };
        let e = fetch_files(&only_op, "linux-x86_64", true, &hop)
            .err()
            .unwrap();
        assert!(e.contains("어긋난다"), "{e}");
        assert!(asked.borrow().is_empty());
        // 받은 바이트가 목록과 다르면 거절한다.
        let wrong = [
            (op.name.as_str(), b"abc".to_vec()),
            (run.name.as_str(), b"RUNNER!".to_vec()),
        ];
        let hop = serve_assets(&wrong, &asked);
        assert!(fetch_files(&both, "linux-x86_64", true, &hop).is_err());
        // 받기와 맞추기는 따로다 — 받기는 되고, 맞추기에서 거절한다.
        let got = download_files(&both, "linux-x86_64", true, &hop);
        assert!(got.is_ok_and(|d| d.verify().is_err()));
    }

    #[cfg(unix)]
    #[test]
    fn install_all_swaps_both_or_neither() {
        let d = tmp("pair");
        let (op, run) = (d.join("op"), d.join(RUNNER_FILE));
        std::fs::write(&op, b"old-op").unwrap();
        std::fs::write(&run, b"old-run").unwrap();
        let (fo, fr) = (file_for(b"new-op"), runner_file_for(b"new-run"));
        let swaps = |o: &'static [u8], r: &'static [u8]| {
            [(op.clone(), fo.clone(), o), (run.clone(), fr.clone(), r)]
        };
        let run_all = |items: &[(PathBuf, ManifestFile, &'static [u8])],
                       check: &dyn Fn(&Path) -> bool| {
            let v: Vec<Swap<'_>> = items
                .iter()
                .map(|(e, f, b)| Swap {
                    exe: e,
                    file: f,
                    bytes: b,
                })
                .collect();
            install_all(&v, check)
        };
        // 러너의 자기 점검이 실패하면 이미 바꾼 오퍼레이터도 되돌린다.
        let e = run_all(&swaps(b"new-op", b"new-run"), &|p| p != run).unwrap_err();
        assert!(e.contains("되돌렸다"), "{e}");
        assert_eq!(std::fs::read(&op).unwrap(), b"old-op");
        assert_eq!(std::fs::read(&run).unwrap(), b"old-run");
        // 하나를 못 되돌려도 나머지는 되돌리고, 못 되돌린 것을 이름으로 알린다.
        let lost = d.join("op.prev");
        let e = run_all(&swaps(b"new-op", b"new-run"), &|_| {
            let _ = std::fs::remove_file(&lost);
            false
        })
        .unwrap_err();
        assert!(e.contains("되돌림도 실패(op:"), "{e}");
        assert!(!e.contains(RUNNER_FILE), "{e}");
        assert_eq!(std::fs::read(&op).unwrap(), b"new-op");
        assert_eq!(std::fs::read(&run).unwrap(), b"old-run");
        std::fs::write(&op, b"old-op").unwrap();
        std::fs::write(&lost, b"old-op").unwrap();
        // 한 파일이라도 목록과 다르면 아무것도 건드리지 않는다.
        std::fs::remove_file(d.join("op.prev")).unwrap();
        assert!(run_all(&swaps(b"new-op", b"evil"), &|_| true).is_err());
        assert!(!d.join("op.prev").exists());
        assert_eq!(std::fs::read(&op).unwrap(), b"old-op");
        // 둘 다 맞으면 둘 다 바뀌고 둘 다 보관된다.
        let prevs = run_all(&swaps(b"new-op", b"new-run"), &|_| true).unwrap();
        assert_eq!(
            prevs,
            vec![d.join("op.prev"), d.join(format!("{RUNNER_FILE}.prev"))]
        );
        assert_eq!(std::fs::read(&op).unwrap(), b"new-op");
        assert_eq!(std::fs::read(&run).unwrap(), b"new-run");
        assert_eq!(std::fs::read(&prevs[1]).unwrap(), b"old-run");
        // 보관본으로 되돌린다(자동 루프의 되돌림 길). 실행 권한이 남는다.
        use std::os::unix::fs::PermissionsExt;
        restore_prev(&op).unwrap();
        restore_prev(&run).unwrap();
        assert_eq!(std::fs::read(&op).unwrap(), b"old-op");
        assert_eq!(std::fs::read(&run).unwrap(), b"old-run");
        assert_ne!(
            std::fs::metadata(&op).unwrap().permissions().mode() & 0o100,
            0
        );
        // 임시 폴더는 남지 않는다. 보관본이 없으면 되돌리지 않는다.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 4);
        std::fs::remove_file(d.join("op.prev")).unwrap();
        assert!(restore_prev(&op).is_err());
        assert_eq!(std::fs::read(&op).unwrap(), b"old-op");
        // 다른 폴더의 파일을 한 묶음으로 바꾸지 않는다.
        let far = tmp("pair-far").join("x");
        std::fs::write(&far, b"old").unwrap();
        let v = [
            (op.clone(), fo.clone(), &b"new-op"[..]),
            (far.clone(), fr.clone(), &b"new-run"[..]),
        ];
        assert!(run_all(&v, &|_| true).is_err());
        assert_eq!(std::fs::read(&far).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(far.parent().unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn version_marker_follows_the_binary() {
        let d = tmp("marker");
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("op");
        let marker = d.join("VERSION");
        // 표지가 없으면 만들지 않는다.
        note_version(&exe, "1.2.4");
        assert!(!marker.exists());
        std::fs::write(&marker, "1.2.3\n").unwrap();
        note_version(&exe, "1.2.4");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "1.2.4\n");
        // 판 꼴이 아니면 적지 않는다. `bin/` 아래가 아니면 건드리지 않는다.
        note_version(&exe, "../x");
        note_version(&d.join("op"), "9.9.9");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "1.2.4\n");
        // 링크는 따라가지 않는다.
        let target = d.join("elsewhere");
        std::fs::write(&target, "keep").unwrap();
        std::fs::remove_file(&marker).unwrap();
        std::os::unix::fs::symlink(&target, &marker).unwrap();
        note_version(&exe, "1.2.5");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn args() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_update_args(&s(&["--check", "--target", "v1.2.3"])).unwrap(),
            UpdateArgs {
                check: true,
                target: Some("1.2.3".into()),
                allow_downgrade: false
            }
        );
        assert!(parse_update_args(&s(&["--target"])).is_err());
        assert!(parse_update_args(&s(&["--target", "../x"])).is_err());
        assert!(parse_update_args(&s(&["--force"])).is_err());
    }
}
