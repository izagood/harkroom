//! PTY 의 OS 공통 부분 — 오류·띄우기 명세·종료 결과·터미널 기본 env. 띄우기·조작은 `unix`·`windows` 에 있다.

use std::io;
use std::path::Path;

/// 실행 파일 부재(정본 `ExecutableNotFoundError`, #340) — 턴 실패가 아니라 러너가 잘못 세워진 것이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutableNotFound {
    pub command: String,
    pub path: Option<String>,
}

/// 화면·서버로 갈 수 있는 문구에는 **명령 이름만** 싣는다 — `PATH` 는 이 맥의 로컬 경로라 `message.fail` 로 채팅에 남으면
/// 안 된다(security B3b-2a 낮음). 정본은 `PATH=` 를 싣는다. 진단용 전체는 `local_detail()` 로 로컬 로그에만 쓴다.
impl std::fmt::Display for ExecutableNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "executable not found: {}", self.command)
    }
}

impl ExecutableNotFound {
    /// 로컬 로그 전용 — 찾아본 `PATH` 까지 싣는다.
    pub fn local_detail(&self) -> String {
        format!(
            "executable not found: {} (PATH={})",
            self.command,
            self.path.as_deref().unwrap_or("")
        )
    }
}

impl std::error::Error for ExecutableNotFound {}

#[derive(Debug)]
pub enum SpawnError {
    NotFound(ExecutableNotFound),
    Io(io::Error),
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(e) => e.fmt(f),
            Self::Io(e) => write!(f, "pty spawn: {e}"),
        }
    }
}

impl std::error::Error for SpawnError {}

pub struct SpawnSpec<'a> {
    /// 하네스 자체(감싸기 전) — 부재 사전 검사는 이것으로 한다(정본 순서).
    pub harness: &'a str,
    /// `compose_spawn` 이 낸 실제 spawn 대상·인자.
    pub command: &'a str,
    pub args: &'a [String],
    /// 자식 env 전체(정본 `plan.env` — 러너 env 를 물려주지 않는다).
    pub env: &'a [(String, String)],
    pub cwd: &'a Path,
    pub cols: u16,
    pub rows: u16,
}

/// 끝난 자식의 결과. node-pty 는 시그널로 죽으면 `exitCode` 0 에 `signal` 을 따로 준다 — 정본은 `exitCode` 만 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtyExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl PtyExit {
    /// 정본 `TurnResult.exitCode` 와 같은 값(node-pty unix: 시그널 종료면 0).
    pub fn node_exit_code(self) -> i32 {
        self.code.unwrap_or(0)
    }
}

/// PTY 자식에 넣는 터미널 기본값 — `env_clear()` 뒤라 자식 env 에 없으면 하네스가 「터미널 아님」으로 보고 색·굵게를 끈다
/// (supports-color 수준 0). 자식 env 에 이미 있는 키는 덮지 않는다. `LANG` 은 러너 자신의 값(`parent_lang`)이 있으면
/// 그것을, 없으면 UTF-8 로캘을 준다 — C 로캘이면 한글 폭·조합이 어긋난다.
pub fn pty_env_defaults(
    env: &[(String, String)],
    parent_lang: Option<&str>,
) -> Vec<(&'static str, String)> {
    // Windows env 키는 대소문자를 가리지 않는다 — `env_block` 이 대소문자 없이 합치므로 여기서도 같게 본다.
    // 안 그러면 `Lang` 처럼 섞인 키로 준 값이 뒤에 붙는 기본값에 덮인다.
    let has = |key: &str| {
        env.iter().any(|(k, _)| {
            if cfg!(windows) {
                k.eq_ignore_ascii_case(key)
            } else {
                k == key
            }
        })
    };
    let lang = parent_lang
        .filter(|v| !v.is_empty())
        .unwrap_or("en_US.UTF-8");
    [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("LANG", lang),
    ]
    .into_iter()
    .filter(|(k, _)| !has(k))
    .map(|(k, v)| (k, v.to_string()))
    .collect()
}
