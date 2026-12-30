//! API 키 연결 claude 턴의 추가 env 를 에이전트의 셸 명령에서도 읽히게 한다.
//!
//! lane 턴은 `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1` 로 떠서([`crate::lane_sandbox`]) claude 가 비밀처럼 보이는 env 를 하위 프로세스에서
//! 걷는다. 모델 키를 가리려는 것인데, 사람이 추가 설정에 적은 값도 이름에 KEY·TOKEN·PASSWORD 가 들면 함께 걷힌다. 걷기는 켜 둔
//! 채, claude 가 공식으로 주는 길(`SessionStart` hook 의 `CLAUDE_ENV_FILE` — 셸 명령 앞에 도는 스크립트)로 그 값만 되돌린다.
//!
//! - 값은 턴 파일(0600, 러너 상태 폴더의 턴 MCP 자리) 하나에만 있고 턴이 끝나면 지워진다. argv·claude 설정 폴더에는 그 파일의
//!   **경로만** 간다.
//! - 모델 인증에 쓰는 이름([`shell_visible`]·[`CLOUD_MODEL_SECRETS`])과 그 값이 든 다른 이름은 싣지 않는다.
//! - 셸에 이미 있는 이름은 건드리지 않는다 — 걷힌 것만 채운다.
//! - 셸 변수 이름이 될 수 없는 이름(`npm_config_//…` 따위)은 이 길로 실을 수 없다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::provider_lane::{LaneFileError, mkdir_private, name_ok, write_atomic};

/// lane env 에 얹는 턴 파일 경로의 이름표 — [`crate::turn_env::child_env`] 가 버린다(하네스 env 에는 넣지 않는다).
/// `HARKROOM_*` 는 추가 env 로 받지 않으니 사람이 적은 값과 겹치지 않는다.
pub const LANE_SHELL_ENV_FILE: &str = "HARKROOM_LANE_SHELL_ENV_FILE";

/// 값이 곧 모델 인증 비밀인 이름. 이 값이 든 것은 다른 이름으로 적혀 있어도 싣지 않는다. `1` 같은 설정값이 섞이면 상관없는
/// 이름까지 빠지므로 인증 이름만 적는다.
const MODEL_AUTH_ENV: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// 켜지면 클라우드 자격으로 모델에 붙는 스위치와, 그때 모델 인증 비밀이 되는 이름의 짝. 꺼져 있으면 보통의 클라우드 키다.
/// 파일 경로·식별자만 받는 쪽(Vertex 의 `GOOGLE_APPLICATION_CREDENTIALS` 따위)은 비밀값이 아니라 적지 않는다.
const CLOUD_MODEL_SECRETS: &[(&[&str], &[&str])] = &[
    (
        &[
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_MANTLE",
            "CLAUDE_CODE_USE_ANTHROPIC_AWS",
        ],
        &[
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_CONTAINER_AUTHORIZATION_TOKEN",
        ],
    ),
    (
        &["CLAUDE_CODE_USE_FOUNDRY"],
        &[
            "AZURE_CLIENT_SECRET",
            "AZURE_CLIENT_CERTIFICATE_PASSWORD",
            "AZURE_PASSWORD",
        ],
    ),
];

/// 켜진 스위치인가. 끄는 값으로 분명히 읽히는 것만 꺼짐으로 본다.
fn switch_on(v: &str) -> bool {
    !matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

/// 이 연결에서 모델 인증 비밀이 되는 클라우드 자격 이름.
fn cloud_model_secrets(lane: &BTreeMap<String, String>) -> Vec<&'static str> {
    CLOUD_MODEL_SECRETS
        .iter()
        .filter(|(switches, _)| {
            switches
                .iter()
                .any(|k| lane.get(*k).is_some_and(|v| switch_on(v)))
        })
        .flat_map(|(_, names)| names.iter().copied())
        .collect()
}

/// 셸에 되돌려도 되는 이름인가 — 셸 변수 이름 꼴이고, claude 자신의 설정·모델 인증 이름이 아닐 때.
fn shell_visible(name: &str) -> bool {
    let mut b = name.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !["ANTHROPIC_", "CLAUDE_", "HARKROOM_"]
            .iter()
            .any(|p| name.starts_with(p))
        && name != "AWS_BEARER_TOKEN_BEDROCK"
}

/// 작은따옴표로 감싼 셸 낱말 — 안의 글자는 어느 것도 풀리지 않는다.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// 턴 파일의 내용. 되돌릴 것이 없으면 `None`.
pub fn shell_env_script(lane: &BTreeMap<String, String>) -> Option<String> {
    let cloud = cloud_model_secrets(lane);
    let secrets: Vec<&str> = MODEL_AUTH_ENV
        .iter()
        .chain(&cloud)
        .filter_map(|k| lane.get(*k))
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .collect();
    let out: String = lane
        .iter()
        .filter(|(k, v)| {
            shell_visible(k)
                && !cloud.contains(&k.as_str())
                && !secrets.iter().any(|s| v.contains(s))
        })
        .map(|(k, v)| format!("[ -n \"${{{k}+x}}\" ] || export {k}={}\n", sh_quote(v)))
        .collect();
    (!out.is_empty()).then_some(out)
}

/// 셸 env 파일 자리(러너 상태 폴더, 0700). 턴 MCP 자리와 나눈다 — 그 자리는 새 러너가 뜰 때 오래된 것부터 쓸리는데, 이 파일은
/// 물러나는 옛 러너의 턴이 명령을 돌릴 때마다 다시 읽는다.
pub const LANE_SHELL_ENV_DIR: &str = "lane-shell-env";

/// 턴 파일을 쓴다(0600). 되돌릴 것이 없으면 쓰지 않는다. 이름에 이 러너의 pid 를 넣어 [`sweep`] 이 산 러너의 것을 남기게 한다.
pub fn write_shell_env(
    state_dir: &Path,
    turn_id: &str,
    lane: &BTreeMap<String, String>,
) -> Result<Option<PathBuf>, LaneFileError> {
    let Some(body) = shell_env_script(lane) else {
        return Ok(None);
    };
    if !name_ok(turn_id) {
        return Err(LaneFileError::BadName {
            what: "writeShellEnv",
        });
    }
    let dir = state_dir.join(LANE_SHELL_ENV_DIR);
    mkdir_private(&dir)?;
    let path = dir.join(format!("{turn_id}.{}.sh", std::process::id()));
    write_atomic(&path, &body)?;
    Ok(Some(path))
}

/// lane env 에 턴 파일 경로의 이름표를 얹는다. 경로가 UTF-8 이 아니면 얹지 않는다(값이 셸에 안 보일 뿐 턴은 돈다).
pub fn with_file(
    mut lane: BTreeMap<String, String>,
    file: Option<&Path>,
) -> BTreeMap<String, String> {
    if let Some(f) = file.and_then(Path::to_str) {
        lane.insert(LANE_SHELL_ENV_FILE.to_owned(), f.to_owned());
    }
    lane
}

/// 기동 때 — 턴 도중 죽은 러너가 남긴 파일을 지운다. 만든 러너가 살아 있으면 둔다.
pub fn sweep(state_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(state_dir.join(LANE_SHELL_ENV_DIR)) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        // `<턴 id>.<pid>.sh` — 쓰다 만 임시 파일(`….sh.<pid>.<n>.tmp`)도 둘째 조각이 pid 다.
        let owner = name
            .to_str()
            .and_then(|n| n.split('.').nth(1))
            .and_then(|p| p.parse::<i32>().ok());
        if !owner.is_some_and(|p| p > 0 && harkroom_os::proctree::process_alive(p)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// `SessionStart` hook 한 벌 — 셸 명령 앞에서 턴 파일을 읽게 한다. 파일이 없으면(끝난 턴) 아무 일도 없다.
pub fn session_start_hook(file: &str) -> Value {
    let f = sh_quote(file);
    let line = format!("if [ -r {f} ]; then . {f}; fi");
    let command = format!("printf '%s\\n' {} > \"$CLAUDE_ENV_FILE\"", sh_quote(&line));
    json!([{ "hooks": [{ "type": "command", "command": command, "timeout": 15 }] }])
}

#[cfg(test)]
#[path = "lane_shell_env_tests.rs"]
mod tests;
