//! 풀 계정 로그인 원본 검사(H11c-2 C, security k1) — opencode·kilo·pi 가 같이 쓰고, omp(D P1)도 이 함수를 쓴다.
//!
//! 풀 계정 홈은 그 계정 폴더(`<계정 뿌리>/<풀>/<계정>`)의 로그인 파일을 **링크**로 빌린다. 그 원본이 다시 링크(예: 사람
//! `~/.pi/agent/auth.json`)이거나 계정 폴더·풀 폴더 자체가 링크면, 풀 턴이 계정이 아니라 사람 개인 자격으로 돈다. 그래서 띄우기
//! 전에 본다:
//! - 계정 폴더 경로 `<뿌리>/<풀>/<계정>` 의 풀·계정 칸이 진짜 폴더(링크 아님)이고, canonical 이 `canonical(뿌리)/<풀>/<계정>` 이다.
//! - 원본 로그인 파일은 없거나(로그인 전) **정규 파일**이다 — 링크·폴더·그 밖이면 거절. 원본까지 가는 중간 폴더(`opencode/`)도 링크면 거절.
//!
//! 거절이면 부르는 쪽은 그 시도를 띄우지 않고 그 계정에 「로그인 풀림」 표지를 세워 다음 계정으로 넘긴다
//! ([`crate::mention_parts`]). 이 검사는 턴마다(시도마다) 한다 — 원본은 계정 주인이 언제든 바꿀 수 있다.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// 거절 까닭 — 경로·이름은 싣지 않는다(로그에 그대로 찍혀도 풀·계정 이름이 안 나가게).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolLoginError {
    /// 계정 폴더 경로가 `<뿌리>/<풀>/<계정>` 꼴이 아니다(이름 칸이 다르다).
    NotAccountPath,
    /// 계정 폴더·풀 폴더가 없거나 진짜 폴더가 아니다(링크 포함).
    AccountDirNotReal,
    /// canonical 경로가 계정 뿌리 아래 그 자리가 아니다.
    OutsideRoot,
    /// 원본 로그인 파일(또는 그 중간 폴더)이 링크다.
    LoginIsLink,
    /// 원본 로그인 파일이 정규 파일이 아니다(폴더 등).
    LoginNotFile,
    /// pi 계열 `models.json` 의 키 칸(`apiKey`·`headers` 값)이 리터럴이 아니다(`$VAR`·`${VAR}` env 치환 또는 `!명령` 셸 실행 —
    /// pi 1.4.0 실측) 또는 JSON 으로 읽히지 않는다.
    ModelsKeyNotLiteral,
    /// pi 계열 `auth.json` 의 `type:"api_key"` 자격 `key` 가 리터럴이 아니다(`$VAR`·`${VAR}`·`!명령` — pi 1.4.0
    /// `auth-storage.js` 가 `resolveConfigValue` 로 푼다) 또는 JSON 객체로 읽히지 않는다.
    AuthKeyNotLiteral,
    /// 읽다가 IO 오류가 났다(없음 말고).
    Io(io::ErrorKind),
}

impl std::fmt::Display for PoolLoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::NotAccountPath => "풀 계정 폴더 경로가 <뿌리>/<풀>/<계정> 꼴이 아니다",
            Self::AccountDirNotReal => "풀 계정 폴더(또는 풀 폴더)가 진짜 폴더가 아니다",
            Self::OutsideRoot => "풀 계정 폴더의 실제 경로가 계정 뿌리 아래가 아니다",
            Self::LoginIsLink => "풀 계정의 로그인 원본이 링크다",
            Self::LoginNotFile => "풀 계정의 로그인 원본이 정규 파일이 아니다",
            Self::ModelsKeyNotLiteral => {
                "풀 계정 models.json 의 키 칸이 리터럴이 아니다(env 치환·명령 실행 꼴)"
            }
            Self::AuthKeyNotLiteral => {
                "풀 계정 auth.json 의 api_key 자격 key 가 리터럴이 아니다(env 치환·명령 실행 꼴)"
            }
            Self::Io(_) => "풀 계정 로그인 원본을 읽지 못했다",
        };
        if let Self::Io(k) = self {
            write!(f, "{s}({k:?})")
        } else {
            f.write_str(s)
        }
    }
}

impl std::error::Error for PoolLoginError {}

/// 풀 계정 홈 준비(`for_pool_account`)의 실패 — 로그인 원본 검사 거절([`PoolLoginError`])은 부르는 쪽이 그 계정에 표지를 세우고
/// 다음 계정으로 넘기므로 따로 가른다. 그 밖(이름 문법·lane·폴더 만들기)은 그 시도를 띄우지 않는 것으로 끝난다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolPrepError {
    Login(PoolLoginError),
    Other(String),
}

impl std::fmt::Display for PoolPrepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Login(e) => e.fmt(f),
            Self::Other(s) => f.write_str(s),
        }
    }
}

impl From<PoolLoginError> for PoolPrepError {
    fn from(e: PoolLoginError) -> Self {
        Self::Login(e)
    }
}

impl From<String> for PoolPrepError {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}

impl From<&str> for PoolPrepError {
    fn from(s: &str) -> Self {
        Self::Other(s.to_string())
    }
}

fn real_dir(p: &Path) -> Result<(), PoolLoginError> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_dir() => Ok(()),
        Ok(_) => Err(PoolLoginError::AccountDirNotReal),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(PoolLoginError::AccountDirNotReal),
        Err(e) => Err(PoolLoginError::Io(e.kind())),
    }
}

/// 풀 계정 폴더와 그 안 로그인 원본(`login_files` — 계정 폴더 기준 상대 경로, 예 `auth.json`·`opencode/auth.json`)을 본다.
/// 통과하면 `Ok`. 원본이 없는 것은 통과(로그인 전 — 링크를 걸지 않는다).
pub fn verify_pool_login(
    account_dir: &Path,
    pool: &str,
    account: &str,
    login_files: &[&str],
) -> Result<(), PoolLoginError> {
    // 등록부 축이 짓는 경로는 `<뿌리>/<풀>/<계정>`(harkroom_accounts `config_dir: dir.join(name)`)이다 — 그 꼴만 받는다.
    let names_ok = account_dir.file_name().and_then(|n| n.to_str()) == Some(account)
        && account_dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            == Some(pool);
    let pool_dir = account_dir.parent().ok_or(PoolLoginError::NotAccountPath)?;
    let root = pool_dir.parent().ok_or(PoolLoginError::NotAccountPath)?;
    if !names_ok || root.as_os_str().is_empty() {
        return Err(PoolLoginError::NotAccountPath);
    }
    // 풀·계정 칸은 진짜 폴더여야 한다 — 칸 하나가 링크면 뿌리 밖으로 나간다.
    real_dir(pool_dir)?;
    real_dir(account_dir)?;
    // 뿌리 자체(사람이 env 로 옮긴 자리)는 링크여도 된다 — 그 아래 실제 경로가 `canonical(뿌리)/<풀>/<계정>` 이면 된다.
    let canon_root = fs::canonicalize(root).map_err(|e| PoolLoginError::Io(e.kind()))?;
    let canon_dir = fs::canonicalize(account_dir).map_err(|e| PoolLoginError::Io(e.kind()))?;
    if canon_dir != canon_root.join(pool).join(account) {
        return Err(PoolLoginError::OutsideRoot);
    }
    for rel in login_files {
        check_login_file(account_dir, Path::new(rel))?;
    }
    Ok(())
}

/// 계정 폴더 아래 `rel` 까지 걸어가며 칸마다 링크가 아닌지 본다. 마지막 칸은 없거나 정규 파일이어야 한다.
fn check_login_file(account_dir: &Path, rel: &Path) -> Result<(), PoolLoginError> {
    let parts: Vec<_> = rel.components().collect();
    let mut cur: PathBuf = account_dir.to_path_buf();
    for (i, c) in parts.iter().enumerate() {
        let Component::Normal(name) = c else {
            return Err(PoolLoginError::NotAccountPath);
        };
        cur.push(name);
        let last = i + 1 == parts.len();
        match fs::symlink_metadata(&cur) {
            // 없으면 그 아래도 없다 — 로그인 전이다.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(PoolLoginError::Io(e.kind())),
            Ok(m) if m.file_type().is_symlink() => return Err(PoolLoginError::LoginIsLink),
            Ok(m) if last && !m.file_type().is_file() => return Err(PoolLoginError::LoginNotFile),
            Ok(m) if !last && !m.file_type().is_dir() => return Err(PoolLoginError::LoginNotFile),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// pi 계열(pi·omp) `models.json` 의 키 칸이 **리터럴**인지 본다(H11c-2 C k2-pi). pi 1.4.0 실측(12-10): `apiKey`·`headers` 값의
/// `$VAR`·`${VAR}` 는 러너 env 값으로 풀리고, `!명령` 은 셸로 실행된 출력이 쓰인다(맨 env 이름·`{env:…}` 는 글자 그대로 나간다).
/// 풀 턴이 계정 파일을 거쳐 러너(사람) env 의 키를 끌어오거나 명령을 돌리지 않게, 키 칸에 `$` 가 있거나 `!` 로 시작하면 거절한다.
/// 파일이 없으면 통과(로그인 파일 검사가 정규 파일임을 이미 봤다). JSON 이 아니면 거절(닫힌 쪽).
pub fn verify_models_json_literal(path: &Path) -> Result<(), PoolLoginError> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(PoolLoginError::Io(e.kind())),
    };
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| PoolLoginError::ModelsKeyNotLiteral)?;
    if key_fields_literal(&v, false) {
        Ok(())
    } else {
        Err(PoolLoginError::ModelsKeyNotLiteral)
    }
}

/// pi 계열(pi·omp) `auth.json` 의 `type:"api_key"` 자격 `key` 가 **리터럴**인지 본다(H11c-2 C k2-pi, security s155 막음 1).
/// pi 1.4.0 `auth-storage.js`(`read`·`list`)는 그 `key` 를 `resolveConfigValue(key, credential.env)` 로 푼다 — `$VAR`·`${VAR}` 는
/// 자격의 `env` 칸 다음 러너 env 값으로, `!명령` 은 셸 실행 출력으로. models.json 과 같은 까닭으로 `$` 를 품거나 `!` 로 시작하면
/// 거절한다. OAuth 자격(`type:"oauth"`)은 풀지 않으므로 보지 않는다. 파일이 없으면 통과, JSON 객체가 아니면 거절(닫힌 쪽).
pub fn verify_auth_json_literal(path: &Path) -> Result<(), PoolLoginError> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(PoolLoginError::Io(e.kind())),
    };
    let Ok(serde_json::Value::Object(creds)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return Err(PoolLoginError::AuthKeyNotLiteral);
    };
    let bad = creds.values().any(|c| {
        c.get("type").and_then(|t| t.as_str()) == Some("api_key")
            && matches!(c.get("key"), Some(serde_json::Value::String(k)) if resolvable(k))
    });
    if bad {
        Err(PoolLoginError::AuthKeyNotLiteral)
    } else {
        Ok(())
    }
}

/// pi 계열(pi·omp) 계정 폴더의 로그인·제공자 파일(`auth.json`·`models.json`) 키 칸이 모두 리터럴인지 한 번에 본다 —
/// [`verify_auth_json_literal`] + [`verify_models_json_literal`]. omp(D)도 이 함수를 쓴다.
pub fn verify_pi_login_literal(account_dir: &Path) -> Result<(), PoolLoginError> {
    verify_auth_json_literal(&account_dir.join("auth.json"))?;
    verify_models_json_literal(&account_dir.join("models.json"))
}

fn resolvable(s: &str) -> bool {
    s.starts_with('!') || s.contains('$')
}

/// 트리 어디든 `apiKey` 칸의 글자, `headers` 객체 아래의 글자가 치환 꼴이 아니면 참.
fn key_fields_literal(v: &serde_json::Value, in_headers: bool) -> bool {
    use serde_json::Value;
    match v {
        Value::Object(m) => m.iter().all(|(k, x)| match x {
            Value::String(s) if in_headers || k == "apiKey" => !resolvable(s),
            _ => key_fields_literal(x, in_headers || k == "headers"),
        }),
        Value::Array(a) => a.iter().all(|x| key_fields_literal(x, in_headers)),
        Value::String(s) if in_headers => !resolvable(s),
        _ => true,
    }
}

#[cfg(test)]
#[path = "pool_login_tests.rs"]
mod tests;
