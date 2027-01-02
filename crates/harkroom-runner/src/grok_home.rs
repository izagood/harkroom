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
//! - `[claude_compat] imported = true` — 저장소의 `.mcp.json` 을 읽지 않게 하는 공식 표지(2.0.31 실측). MCP 는 오퍼레이터가 준 것만 쓴다.
//!
//! 작업 폴더의 `.grok` 은 끄는 설정이 없어, 있으면 띄우지 않는다([`has_project_config`]).
//!
//! 작업 폴더 신뢰는 `trusted_folders.toml` 에 미리 적는다(적지 않으면 확인창이 입력칸을 덮는다).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;

use crate::pool_login::PoolPrepError;
use crate::turn_files::write_private;

pub const LOGIN_FILE: &str = "auth.json";
/// lane 턴의 키를 싣는 env. grok 은 모델 항목 `env_key` 로 적힌 이름을 모델이 실행하는 셸에서 뺀다(2.0.31 실측).
pub const GROK_LANE_KEY_ENV: &str = "HARKROOM_GROK_LANE_KEY";
pub const GROK_LANE_BASE_URL_ENV: &str = "HARKROOM_GROK_LANE_BASE_URL";
/// lane 턴의 모델 항목 이름 — `allowed_models` 의 `grok-*` 에 든다.
pub const GROK_LANE_MODEL: &str = "grok-harkroom-lane";
/// 턴의 판정 재료를 싣는 env — 오퍼레이터 `grok_hook::GROK_HOOK_SPEC_ENV` 와 같은 이름.
pub const GROK_HOOK_SPEC_ENV: &str = "HARKROOM_GROK_HOOK";
/// 모든 턴의 grok 샌드박스. 작업·임시 폴더 밖에 쓰지 못하고, 홈의 hook·설정·신뢰 장부는 그 안에서도 못 고친다. 못 걸면 grok 이
/// 뜨지 않는다(macOS·Linux).
pub const GROK_SANDBOX: &str = "workspace";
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
    /// 사람 홈 — 그 안의 `.grok` 은 프로젝트 설정이 아니다.
    pub user_home: PathBuf,
    /// 턴의 도구를 판정할 오퍼레이터.
    pub operator_bin: String,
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
    out.push_str("\n[claude_compat]\nimported = true\n");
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

/// 러너가 홈에 두는 hook 파일. `hooks/` 의 다른 파일은 턴마다 치운다.
const HOOK_FILE: &str = "harkroom.json";
/// 홈에서 러너가 쓰지 않는데 hook·도구·지시·정책을 바꾸는 이름. 턴마다 치운다.
const STEERING_NAMES: [&str; 21] = [
    "hooks-paths",
    "disabled-hooks",
    "managed_config.toml",
    "managed_config.sig.json",
    "managed_config.expired.sig.json",
    "requirements.toml",
    "team_hooks.json",
    "team_hooks.sig.json",
    "sandbox.toml",
    "mcp.json",
    "lsp.json",
    "plugins",
    "installed-plugins",
    "agents",
    "roles",
    "rules",
    "skills",
    "commands",
    "workflows",
    "extensions",
    "AGENTS.md",
];

/// 모든 도구에 거는 판정. 못 뜨거나 시한을 넘기거나 답을 못 읽으면 막힌다 — `failClosed` 와 차단 종료 2 를 겹친다.
fn hook_json(operator_bin: &str) -> Result<String, String> {
    let bin = crate::turn_rules::quoted_operator(operator_bin).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "hooks": { "PreToolUse": [{ "hooks": [{
        "type": "command",
        "command": format!("{bin} hook pretool --grok || exit 2"),
        "timeout": 15,
        "failClosed": true,
    }] }] } })
    .to_string())
}

/// `hooks/` 에 우리 파일만 남긴다. 같은 홈에서 다른 턴이 돌고 있을 수 있어 폴더를 지웠다 만들지 않는다 — 그 사이에 뜬 하위 에이전트는
/// 판정 없이 돈다. 우리 파일은 바꿔치기(rename)로 쓴다.
fn write_only_hook(home: &Path, body: &str) -> std::io::Result<()> {
    let hooks = home.join("hooks");
    if std::fs::symlink_metadata(&hooks).is_ok_and(|m| !m.is_dir()) {
        remove_any(&hooks)?;
    }
    harkroom_os::privfs::create_dir_all_private(&hooks)?;
    let ours = hooks.join(HOOK_FILE);
    if std::fs::symlink_metadata(&ours).is_ok_and(|m| !m.is_file()) {
        remove_any(&ours)?;
    }
    write_private(&ours, body)?;
    for e in std::fs::read_dir(&hooks)? {
        let e = e?;
        if e.file_name() != HOOK_FILE {
            remove_any(&e.path())?;
        }
    }
    Ok(())
}

/// 샌드박스와, 판정을 이루는 자리의 쓰기 거절. 샌드박스가 커널에서 막는 것과 겹친다.
fn guard_toml(guarded: &[String]) -> String {
    let deny: Vec<String> = guarded.iter().map(|p| q(&format!("Edit({p})"))).collect();
    format!(
        "\n[sandbox]\nprofile = {}\n\n[permission]\ndeny = [{}]\n",
        q(GROK_SANDBOX),
        deny.join(", ")
    )
}

/// 한 턴의 판정 재료(`GROK_HOOK_SPEC_ENV` 값).
pub fn encode_hook_spec(
    rules: &[String],
    workspace: &Path,
    home: &Path,
    operator_bin: &str,
) -> String {
    use base64::Engine;
    let spec = serde_json::json!({ "rules": rules, "workspace": workspace, "guarded": [home, operator_bin] });
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(spec.to_string())
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    }
}

const PROJECT_DIR: &str = ".grok";
/// [`GrokPrep::ensure`] 가 작업 폴더의 `.grok` 때문에 멈췄을 때의 코드.
pub const PROJECT_CONFIG_CODE: &str = "grok_project_config";
/// 사람에게 보이는 까닭. 경로는 싣지 않는다.
pub const PROJECT_CONFIG_NOTICE: &str = "작업 폴더나 그 위 폴더에 .grok 폴더가 있어 Grok 을 띄우지 않았다 — 하크룸은 저장소에 든 Grok 설정을 쓰지 않는다. \
     그 폴더를 치우거나 다른 하네스로 바꾼 뒤 다시 불러야 한다";

/// grok 이 프로젝트 설정으로 읽을 수 있는 `.grok` 이 작업 폴더나 그 위에 있는가. grok 은 작업 폴더에서 git 뿌리까지 거슬러 읽는다
/// (2.0.31 실측) — 뿌리를 잘못 짚어도 새지 않게 맨 위까지 본다. 못 읽으면 있는 것으로 본다.
///
/// 사람 홈의 `.grok` 은 홈이 작업 폴더이거나 git 뿌리가 홈 이상일 때만 본다. grok 이 스스로 쓰는 `runtime` 은 설정이 아니다.
pub fn has_project_config(workspace: &Path, user_home: &Path) -> bool {
    let Ok(ws) = std::fs::canonicalize(workspace) else {
        return true;
    };
    let home = std::fs::canonicalize(user_home).unwrap_or_else(|_| user_home.to_path_buf());
    let git_root = git_root(&ws);
    ws.ancestors().any(|d| {
        let at_home = d == home;
        if at_home && d != ws && !git_root.is_some_and(|g| home.starts_with(g)) {
            return false;
        }
        let p = d.join(PROJECT_DIR);
        match std::fs::symlink_metadata(&p) {
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            // 빈 폴더는 없는 것과 같다.
            Ok(m) if m.is_dir() => std::fs::read_dir(&p).map_or(true, |mut names| {
                names.any(|n| !n.is_ok_and(|n| at_home && n.file_name() == "runtime"))
            }),
            Ok(_) => true,
        }
    })
}

/// 가장 가까운 git 뿌리(`.git` 이 폴더든 파일이든).
fn git_root(real_ws: &Path) -> Option<&Path> {
    real_ws
        .ancestors()
        .find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok())
}

/// git worktree 의 본 저장소 폴더. worktree 가 아니면(폴더 `.git`·하위 모듈·맨 저장소) `None`.
fn main_checkout(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = root.join(text.strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = std::fs::canonicalize(gitdir.join(common.trim())).ok()?;
    (common.file_name()? == ".git").then(|| common.parent().map(Path::to_path_buf))?
}

/// 이 턴의 폴더를 믿는 장부의 줄들 — (머리줄, 줄 전체). 저장소의 하위 폴더에서 띄우면 grok 은 git 뿌리를, worktree 에서 띄우면
/// 본 저장소를 묻는다(2.0.31 실측) — 함께 적지 않으면 확인창이 입력칸을 덮는다. 본 저장소의 설정을 읽지는 않는다.
fn trust_rows(workspace: &Path) -> std::io::Result<Vec<(String, String)>> {
    let real = std::fs::canonicalize(workspace)?;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let root = git_root(&real);
    let main = root.and_then(main_checkout);
    std::iter::once(real.as_path())
        .chain(root.filter(|r| *r != real))
        .chain(main.as_deref())
        .map(|d| {
            let d = d
                .to_str()
                .ok_or_else(|| std::io::Error::other("작업 폴더 이름이 UTF-8 이 아니다"))?;
            let head = format!("[folders.{}]", q(d));
            let row = format!("{head}\ntrusted = true\ndecided_at = {at}\n");
            Ok((head, row))
        })
        .collect()
}

/// 못 쓰는 판일 때 사람이 보는 문장. 하크룸이 설치할 수 없는 기기에서는 설치하라고 하지 않는다.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const GROK_VERSION_REFUSED: &str = "이 기기에 grok 2.0.31 이 없거나 판을 읽지 못해 턴을 띄우지 않았다 — 하크룸은 아직 이 기기에 Grok CLI를 설치할 수 없다. 이 에이전트를 맥이나 리눅스 기기에서 돌린다.";
/// 못 쓰는 판일 때 사람이 보는 문장.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub const GROK_VERSION_REFUSED: &str = "이 기기에 grok 2.0.31 이 없거나 판을 읽지 못해 턴을 띄우지 않았다 — 설정 › AI 연결 › 연결 추가 › 구독 계정으로 로그인에서 Grok을 고르고 설치한다. 새 연결은 만들지 않아도 된다.";

/// `grok --version` 출력으로 막을지 정한다. 못 읽은 것도 막는다 — 모르는 판에서는 이 모듈의 설정이 듣는지 알 수 없다.
fn version_gate(raw: Option<&str>) -> Result<(), String> {
    if raw.is_some_and(harkroom_accounts::grok_version_supported) {
        Ok(())
    } else {
        Err(GROK_VERSION_REFUSED.into())
    }
}

impl GrokPrep {
    /// 띄울 `grok` 이 [`harkroom_accounts::GROK_VERSION`] 인가. 턴마다 묻는다 — 판은 러너 모르게 바뀐다.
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
        if has_project_config(workspace, &self.user_home) {
            return Err(PROJECT_CONFIG_CODE.into());
        }
        // Windows 에서는 grok 이 샌드박스를 걸지 못한 채 뜬다.
        if cfg!(windows) {
            return Err("grok_sandbox_unsupported".into());
        }
        // 구독 홈은 여러 스레드가 함께 쓴다 — 신뢰 장부를 읽고 고쳐 쓰는 사이에 다른 턴의 줄을 잃지 않게 한 번에 하나씩.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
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
                symlink(&src, &login).map_err(io)?;
            }
        }
        let mcp = crate::turn_files::read_mcp_servers(&self.mcp_config_path)
            .map_err(|e| format!("MCP 표를 읽지 못했다: {e}"))?;
        let mut config = config_toml(&mcp, lane);
        for name in STEERING_NAMES {
            remove_any(&home.join(name)).map_err(io)?;
        }
        write_only_hook(home, &hook_json(&self.operator_bin)?).map_err(io)?;
        let real = std::fs::canonicalize(home).map_err(io)?;
        config.push_str(&guard_toml(&[
            format!("{}/**", real.to_string_lossy()),
            self.operator_bin.clone(),
        ]));
        write_private(&home.join("config.toml"), &config).map_err(io)?;
        let rows = trust_rows(workspace).map_err(io)?;
        let path = home.join("trusted_folders.toml");
        // 같은 계정 홈을 여러 스레드가 함께 쓴다 — 다른 폴더의 줄은 남긴다.
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let new: String = rows
            .into_iter()
            .filter(|(head, _)| !old.lines().any(|l| l == head))
            .map(|(_, row)| row)
            .collect();
        if !new.is_empty() {
            write_private(&path, &format!("{old}{new}")).map_err(io)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "grok_home_tests.rs"]
mod tests;
