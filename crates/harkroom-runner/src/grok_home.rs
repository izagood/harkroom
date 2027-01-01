//! grok(xAI grok CLI 2.x) 러너 홈 — `GROK_HOME` 을 러너가 짓는다(2.0.31 실측, macOS).
//!
//! - 계정 없는 홈 `<state>/grok-home`: 사람 `~/.grok/auth.json` 만 링크한다.
//! - 풀 계정 홈 `<state>/grok-pool-homes/<풀>/<계정>`: 그 계정 폴더의 `auth.json` 만 링크한다. 세션도 이 안이라 계정마다 따로다.
//! - API 키 연결(lane) 홈 `<state>/grok-provider-lane/threads/<해시>`: 로그인이 없다. `auth.json` 이 있으면 띄우지 않는다 —
//!   grok 은 로그인 세션을 키보다 먼저 쓴다.
//!
//! `config.toml` 은 늘 러너가 통째로 쓴다. 적는 까닭이 있는 것만 적는다:
//! - `[compat.claude]`·`[compat.cursor]`·`[compat.codex]` 전부 끔 — 켜져 있으면 사람의 `~/.claude.json`·`~/.cursor/mcp.json`·저장소의
//!   `.cursor/mcp.json` 에 적힌 MCP 를 묻지 않고 실행하고 `~/.claude/settings.json` 의 훅도 돈다.
//! - `allowed_models = ["grok-*"]` — 구독 연결에서 다른 회사 모델로 돌지 않게.
//! - `prompt_suggestions = false` — 답이 끝나면 입력칸에 다음 입력 제안이 떠서 우리 글과 섞인다.
//! - 턴 열쇠는 값이 아니라 `${이름}` 으로 적는다. grok 은 MCP 자식에 제 env 를 물려주지 않고 이 칸만 푼다.
//!
//! 작업 폴더 신뢰는 `trusted_folders.toml` 에 미리 적는다(적지 않으면 확인창이 입력칸을 덮는다).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::pool_login::PoolPrepError;
use crate::turn_files::write_private;

pub const LOGIN_FILE: &str = "auth.json";
/// lane 턴의 키를 싣는 env. grok 은 모델 항목 `env_key` 로 적힌 이름을 모델이 실행하는 셸에서 뺀다(2.0.31 실측).
pub const GROK_LANE_KEY_ENV: &str = "HARKROOM_GROK_LANE_KEY";
pub const GROK_LANE_BASE_URL_ENV: &str = "HARKROOM_GROK_LANE_BASE_URL";
/// lane 턴의 모델 항목 이름 — `allowed_models` 의 `grok-*` 에 든다.
pub const GROK_LANE_MODEL: &str = "grok-harkroom-lane";
/// 하네스 env 에서 늘 빼는 이름 — 사람 셸에 있던 키·설정이 구독 연결의 로그인과 섞이지 않게.
pub const DROPPED_ENV: [&str; 4] = [
    "XAI_API_KEY",
    "GROK_CONFIG",
    "GROK_XAI_API_BASE_URL",
    "GROK_FOLDER_TRUST",
];

/// 이 하네스에 줄 수 있는 모델인가 — xAI 모델(`grok-…`)만 받는다.
pub fn grok_model_ok(m: &str) -> bool {
    m.starts_with("grok-") && crate::pi_lane::lane_model_ok(m)
}

/// 한 러너의 grok 홈 자리.
#[derive(Clone, Debug)]
pub struct GrokPrep {
    pub home: PathBuf,
    pub lane: bool,
    /// 오퍼레이터가 쓴 MCP 표 — 턴마다 다시 읽는다.
    pub mcp_config_path: PathBuf,
    /// `auth.json` 원본이 있는 폴더. lane 이면 쓰지 않는다.
    pub login_dir: PathBuf,
    /// 러너가 물려받은 PATH 와 사람 홈 — 띄울 `grok` 의 판을 물을 때 쓴다.
    pub base_path: Option<String>,
    pub user_home: PathBuf,
}

/// lane 한 턴의 연결 값(키 값은 들지 않는다 — env 이름만 적는다).
#[derive(Clone, Debug)]
pub struct GrokLane<'a> {
    pub base_url: &'a str,
    pub model: &'a str,
}

pub fn source_grok_dir(grok_home: Option<&str>, home: &Path) -> PathBuf {
    grok_home
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".grok"))
}

/// TOML 기본 문자열. JSON 문자열 표기는 TOML 기본 문자열에도 맞는다 — 다른 것은 DEL(0x7f) 하나라 따로 바꾼다.
fn q(s: &str) -> String {
    serde_json::to_string(s)
        .expect("문자열 직렬화")
        .replace('\u{7f}', "\\u007f")
}

fn string_table(v: Option<&Value>, extra: &[(&str, String)]) -> Option<String> {
    let mut rows: Vec<String> = v
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(k, _)| !extra.iter().any(|(e, _)| e == k))
        .filter_map(|(k, v)| Some(format!("{} = {}", q(k), q(v.as_str()?))))
        .collect();
    rows.extend(extra.iter().map(|(k, v)| format!("{} = {}", q(k), q(v))));
    (!rows.is_empty()).then(|| format!("{{ {} }}", rows.join(", ")))
}

/// 러너가 쓰는 `config.toml` 전문.
pub fn config_toml(mcp: &Map<String, Value>, lane: Option<&GrokLane<'_>>) -> String {
    let mut out = String::from("[cli]\nauto_update = false\n\n[ui]\nprompt_suggestions = false\n");
    out.push_str("\n[features]\ntelemetry = false\n\n[models]\nallowed_models = [\"grok-*\"]\n");
    if lane.is_some() {
        out.push_str(&format!("default = {}\n", q(GROK_LANE_MODEL)));
    }
    for vendor in ["claude", "cursor"] {
        out.push_str(&format!(
            "\n[compat.{vendor}]\nskills = false\nrules = false\nagents = false\nmcps = false\nhooks = false\n"
        ));
    }
    out.push_str("\n[compat.codex]\nskills = false\nhooks = false\n");
    if let Some(l) = lane {
        out.push_str(&format!(
            "\n[model.{}]\nmodel = {}\nbase_url = {}\nenv_key = {}\n",
            q(GROK_LANE_MODEL),
            q(l.model),
            q(&format!("{}/v1", l.base_url)),
            q(GROK_LANE_KEY_ENV)
        ));
    }
    for (name, e) in mcp {
        let mut body = format!("\n[mcp_servers.{}]\n", q(name));
        if let Some(url) = e.get("url").and_then(Value::as_str) {
            body.push_str(&format!("url = {}\n", q(url)));
            if let Some(t) = string_table(e.get("headers"), &[]) {
                body.push_str(&format!("headers = {t}\n"));
            }
        } else if let Some(cmd) = e.get("command").and_then(Value::as_str) {
            body.push_str(&format!("command = {}\n", q(cmd)));
            let args: Vec<String> = e
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(q))
                .collect();
            body.push_str(&format!("args = [{}]\n", args.join(", ")));
            // 턴마다 바뀌는 값은 우리 다리에만 준다.
            let turn: Vec<(&str, String)> = if name == "harkroom" {
                crate::turn_env::GROK_BRIDGE_ENV
                    .iter()
                    .map(|k| (*k, format!("${{{k}}}")))
                    .collect()
            } else {
                Vec::new()
            };
            if let Some(t) = string_table(e.get("env"), &turn) {
                body.push_str(&format!("env = {t}\n"));
            }
        } else {
            continue;
        }
        out.push_str(&body);
    }
    out
}

/// 작업 폴더 하나를 믿는 장부 전문. 이 홈은 러너 것이라 그 턴의 폴더만 적는다.
fn trust_toml(workspace: &Path) -> std::io::Result<String> {
    let real = std::fs::canonicalize(workspace)?;
    let real = real
        .to_str()
        .ok_or_else(|| std::io::Error::other("작업 폴더 이름이 UTF-8 이 아니다"))?;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Ok(format!(
        "[folders.{}]\ntrusted = true\ndecided_at = {at}\n",
        q(real)
    ))
}

/// 못 쓰는 판일 때 사람이 보는 문장.
pub const GROK_VERSION_REFUSED: &str =
    "이 기기의 grok 이 2.x 가 아니라 턴을 띄우지 않았다 — 설정 › AI 연결에서 Grok 을 설치한다";

/// `grok --version` 출력으로 막을지 정한다. 못 읽었으면 막지 않는다 — 없는 실행 파일은 띄우는 자리가 따로 알린다.
fn version_gate(raw: Option<&str>) -> Result<(), String> {
    match raw {
        Some(v) if !harkroom_accounts::grok_version_supported(v) => {
            Err(GROK_VERSION_REFUSED.into())
        }
        _ => Ok(()),
    }
}

impl GrokPrep {
    /// 띄울 `grok` 이 2.x 인가. 1.x 는 이 모듈이 쓰는 설정(다른 회사 MCP·훅 끄기)을 모른다. 턴마다 묻는다 — 판은 러너 모르게 바뀐다.
    pub fn check_version(&self) -> Result<(), String> {
        let raw = crate::lane_version::read_harness_version(
            crate::adapter::AgentHarness::Grok,
            self.base_path.as_deref(),
            &self.user_home,
            None,
            None,
            None,
        );
        if raw.is_none() {
            eprintln!("grok 의 판을 읽지 못했다");
        }
        version_gate(raw.as_deref())
    }

    /// 풀 계정 하나의 홈. 계정 폴더는 [`crate::pool_login::verify_pool_login`] 을 지나야 한다.
    pub fn for_pool_account(
        &self,
        pool: &str,
        account: &str,
        account_dir: &Path,
    ) -> Result<GrokPrep, PoolPrepError> {
        if self.lane {
            return Err("lane 러너는 grok 풀 계정으로 돌지 않는다".into());
        }
        if !harkroom_accounts::is_account_name(pool) || !harkroom_accounts::is_account_name(account)
        {
            return Err("풀·계정 이름이 계정 이름 문법 밖이다".into());
        }
        crate::pool_login::verify_pool_login(account_dir, pool, account, &[LOGIN_FILE])?;
        let root = self
            .home
            .parent()
            .unwrap_or(Path::new("/"))
            .join("grok-pool-homes");
        Ok(GrokPrep {
            home: root.join(pool).join(account),
            login_dir: account_dir.to_path_buf(),
            ..self.clone()
        })
    }

    /// 이 스레드가 쓸 홈. lane 은 모델·주소가 턴마다 다를 수 있어 스레드마다 가른다.
    pub fn turn_home(&self, thread_key: &str) -> PathBuf {
        if self.lane {
            crate::pi_lane::pi_lane_thread_home(&self.home, thread_key)
        } else {
            self.home.clone()
        }
    }

    /// 턴 직전에 홈을 맞춘다. 실패하면 부르는 쪽이 턴을 띄우지 않는다.
    pub fn ensure(
        &self,
        home: &Path,
        workspace: &Path,
        lane: Option<&GrokLane<'_>>,
    ) -> Result<(), String> {
        let io = |e: std::io::Error| format!("grok 홈: {}", e.kind());
        harkroom_os::privfs::create_dir_all_private(home).map_err(io)?;
        let login = home.join(LOGIN_FILE);
        let linked = std::fs::symlink_metadata(&login);
        if self.lane {
            if linked.is_ok() {
                return Err("harness_login_present".into());
            }
        } else {
            let src = self.login_dir.join(LOGIN_FILE);
            if std::fs::read_link(&login).ok().as_deref() != Some(src.as_path()) {
                if linked.is_ok() {
                    std::fs::remove_file(&login).map_err(io)?;
                }
                std::os::unix::fs::symlink(&src, &login).map_err(io)?;
            }
        }
        let mcp = crate::turn_files::read_mcp_servers(&self.mcp_config_path)
            .map_err(|e| format!("MCP 표를 읽지 못했다: {e}"))?;
        write_private(&home.join("config.toml"), &config_toml(&mcp, lane)).map_err(io)?;
        let trust = trust_toml(workspace).map_err(io)?;
        let path = home.join("trusted_folders.toml");
        // 같은 계정 홈을 여러 스레드가 함께 쓴다 — 다른 폴더의 줄은 남긴다.
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let head = trust.lines().next().unwrap_or_default();
        if !old.lines().any(|l| l == head) {
            write_private(&path, &format!("{old}{trust}")).map_err(io)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "grok_home_tests.rs"]
mod tests;
