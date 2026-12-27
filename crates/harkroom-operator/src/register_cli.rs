//! `harkroom-operator register <baseUrl> <code> [--name <이름>] [--home <dir>] [--app-data <dir>]` — 사람이 터미널에서
//! 등록 코드(설정 › Operators 가 발급, 5분·1회)를 이 머신의 오퍼레이터 등록으로 바꾼다(P1a, Node 오퍼레이터 걷기 앞 단계).
//!
//! 정본은 TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/cli.ts`(`parseCliArgs` 의 `register`·`register`·`registerViaRunningOperator`)와
//! `main.ts` 의 `register` 갈래다.
//!
//! TS 와 같은 것:
//! - 인자 꼴(`register <baseUrl> <code> [--name n]`)과 검사(http(s) URL 만, 끝 `/` 를 걷는다). 설정 › Operators 가 보여 주는
//!   명령이 이 꼴이다.
//! - **도는 오퍼레이터가 있으면 그쪽에 시킨다**(`operatorRegister`) — 그쪽이 claim 하고 곧바로 서버에 붙는다. 소켓·토큰이 없거나
//!   hello 가 거절되면 파일 길로 간다(`register`: claim → 토큰 → `operator.json` 의 `operatorId`). 도는 쪽이 **요청을** 거절하면
//!   그 사유로 끝낸다(파일 길로 다시 가지 않는다 — 코드는 1회용이다).
//! - 앱 데이터 자리: `HARKROOM_DATA_DIR`, 없으면 플랫폼 기본(`app.harkroom.desktop`).
//!
//! TS 와 다른 것(Rust 오퍼레이터의 자리 규칙 때문):
//! - **`--app-data` 로 기본 자리가 아닌 폴더를 주면 그 폴더가 따로 도는 인스턴스의 자리다**(s337) — 색인에 이 커뮤니티가
//!   없으면 뿌리를 `<dir>/c/<8자>` 로 잡아 `<dir>/operators.json` 에 적는다([`ensure_instance_root`]). 한 기기에 같은
//!   커뮤니티의 오퍼레이터를 둘 등록하는 길이다. 적지 않으면 뿌리가 HOME 에서 계산돼 이미 있는 오퍼레이터와 같은 자리가 된다.
//! - 파일을 쓰는 자리는 앱 데이터 폴더가 아니라 **그 커뮤니티의 뿌리**다(`resolve_community_root`, 색인 `operators.json` 을
//!   먼저 본다). Rust 오퍼레이터(`serve`)가 읽는 자리가 거기다. `--home`·`--app-data` 는 `serve` 와 같은 뜻이다.
use crate::forward::Transport;
use crate::index::{parse_index, read_roots_index, roots_index_path};
use crate::local_agents::LocalAgents;
use crate::local_register::{RegisterInput, claim_transport, register};
use harkroom_os::ipc::Stream;
use harkroom_roots::{
    COMMUNITY_ROOT_HASH_FALLBACK_LENGTH, COMMUNITY_ROOT_HASH_LENGTH, CommunityRootResolution,
    DAEMON_PROTOCOL_VERSION, OperatorRootsIndex, SOCKET_PATH_LIMIT_BYTES, community_root_hash,
    community_root_key, computed_community_root, daemon_endpoint_paths, resolve_community_root,
    same_root,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

/// TS `APP_IDENTIFIER` — Tauri `identifier` 와 같다.
pub const APP_IDENTIFIER: &str = "app.harkroom.desktop";

pub const USAGE: &str = "사용법: harkroom-operator register <baseUrl> <code> [--name <이름>] [--home <dir>] [--app-data <dir>]";

/// 도는 오퍼레이터 답을 기다리는 시한. 그쪽이 claim(30초)을 하므로 그보다 넉넉히 둔다.
pub const LIVE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, PartialEq, Eq)]
pub struct RegisterArgs {
    pub base_url: String,
    pub code: String,
    pub name: Option<String>,
    pub home: Option<String>,
    pub app_data: Option<String>,
}

impl std::fmt::Debug for RegisterArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterArgs")
            .field("base_url", &self.base_url)
            .field("code", &"<redacted>")
            .field("name", &self.name)
            .field("home", &self.home)
            .field("app_data", &self.app_data)
            .finish()
    }
}

/// TS `flagValue` — 플래그가 있는데 값이 없으면 오류.
fn flag(argv: &[String], name: &str) -> Result<Option<String>, String> {
    match argv.iter().position(|a| a == name) {
        None => Ok(None),
        Some(i) => argv
            .get(i + 1)
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("{name} 에 값이 없다")),
    }
}

/// http(s) URL 인가 — TS `new URL` + `^https?:$` 검사. 호스트가 비면 URL 이 아니다.
pub(crate) fn check_url(raw: &str) -> Result<(), String> {
    let lower = raw.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if lower.contains("://") || lower.contains(':') && !lower.starts_with('/') {
        return Err(format!("baseUrl 은 http(s) 여야 한다: {raw}"));
    } else {
        return Err(format!("baseUrl 이 URL 이 아니다: {raw}"));
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(format!("baseUrl 이 URL 이 아니다: {raw}"));
    }
    Ok(())
}

/// `register` 뒤의 인자(`argv[0]` 은 baseUrl). TS `parseCliArgs` 의 `register` 갈래.
pub fn parse_register_args(argv: &[String]) -> Result<RegisterArgs, String> {
    let (Some(base), Some(code)) = (argv.first(), argv.get(1)) else {
        return Err(USAGE.to_string());
    };
    if base.is_empty() || code.is_empty() || base.starts_with("--") || code.starts_with("--") {
        return Err(USAGE.to_string());
    }
    check_url(base)?;
    let rest = &argv[2..];
    Ok(RegisterArgs {
        base_url: community_root_key(base).to_string(),
        code: code.clone(),
        // TS 는 `cmd.name` 이 빈 문자열이면 싣지 않는다. 공백만이면 소켓 쪽 판독(`read_register_payload`)과 같이 걷는다.
        name: flag(rest, "--name")?
            .map(|n| {
                n.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .to_string()
            })
            .filter(|n| !n.is_empty()),
        home: flag(rest, "--home")?,
        app_data: flag(rest, "--app-data")?,
    })
}

/// TS `defaultDataDir` — 앱이 쓰는 데이터 디렉터리(Tauri `app_data_dir`).
pub fn default_app_data(env: &dyn Fn(&str) -> Option<String>, home: &str) -> String {
    if let Some(d) = env("HARKROOM_DATA_DIR").filter(|d| !d.is_empty()) {
        return d;
    }
    let home = Path::new(home);
    let dir = if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else if cfg!(windows) {
        // Tauri `app_data_dir` 는 Windows 에서 Roaming AppData(`%APPDATA%`) 아래다.
        env("APPDATA")
            .filter(|d| !d.is_empty())
            .map(Into::into)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
    } else {
        env("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(Into::into)
            .unwrap_or_else(|| home.join(".local").join("share"))
    };
    dir.join(APP_IDENTIFIER).to_string_lossy().into_owned()
}

/// 이 커뮤니티의 뿌리 — `serve` 와 같은 규칙(색인이 있으면 색인, 깨졌으면 거절).
pub fn register_root(home: &str, base_url: &str, app_data: &str) -> Result<String, String> {
    let index = if Path::new(app_data).exists() {
        read_roots_index(app_data)?
    } else {
        OperatorRootsIndex::default()
    };
    match resolve_community_root(home, base_url, &index) {
        CommunityRootResolution::Ok { root, .. } => Ok(root),
        CommunityRootResolution::Refused(r) => Err(format!(
            "이 커뮤니티의 뿌리를 정하지 못했다: {}",
            serde_json::to_string(&r).unwrap_or_default()
        )),
    }
}

/// 사람이 `--app-data` 로 **기본 자리가 아닌** 폴더를 줬나 — 그 폴더는 따로 도는 인스턴스의 자리다.
/// 기본 자리(앱이 쓰는 폴더, `HARKROOM_DATA_DIR` 포함)를 그대로 적은 것은 인스턴스가 아니다 — 앱의 색인을 건드리지 않는다.
pub fn instance_app_data<'a>(explicit: Option<&'a str>, default: &str) -> Option<&'a str> {
    explicit.filter(|d| !same_root(d, default))
}

/// 인스턴스 폴더의 색인에 이 커뮤니티의 뿌리(`<app_data>/c/<8자>`)를 적는다. 이미 있으면 그대로 둔다(쓰지 않는다).
///
/// `serve`·`agent`·`account`·`doctor` 는 `--app-data` 의 색인으로 뿌리를 찾으므로, 여기서 한 줄 적어 두면 같은 인자로
/// 모두 이 인스턴스를 본다. 색인이 깨졌으면 거절한다(빈 색인으로 치고 덮지 않는다). 모르는 칸은 그대로 둔다.
/// **claim 앞에** 부른다 — 코드는 1회용이라, 등록한 뒤에 색인을 못 쓰면 등록이 길을 잃는다.
pub fn ensure_instance_root(app_data: &str, base_url: &str) -> Result<String, String> {
    if !app_data.starts_with('/') {
        return Err(format!("--app-data 는 절대 경로여야 한다: {app_data}"));
    }
    let path = roots_index_path(app_data);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("오퍼레이터 색인을 못 열었다({e}): {path}")),
    };
    let index = match &text {
        Some(t) => parse_index(t, &path)?,
        None => OperatorRootsIndex::default(),
    };
    let key = community_root_key(base_url);
    if let Some(e) = index.communities.get(key) {
        return Ok(e.root.clone());
    }
    let taken = |r: &str| index.communities.values().any(|e| same_root(&e.root, r));
    let at = |len: usize| {
        Path::new(app_data)
            .join("c")
            .join(community_root_hash(key, len))
            .to_string_lossy()
            .into_owned()
    };
    let mut root = at(COMMUNITY_ROOT_HASH_LENGTH);
    if taken(&root) {
        root = at(COMMUNITY_ROOT_HASH_FALLBACK_LENGTH);
        if taken(&root) {
            return Err(format!(
                "이 폴더의 뿌리 자리를 다른 커뮤니티가 쓴다: {root}"
            ));
        }
    }
    let socket = daemon_endpoint_paths(&root).socket_path;
    if socket.len() > SOCKET_PATH_LIMIT_BYTES {
        return Err(format!(
            "--app-data 경로가 길다 — 소켓 경로가 {}바이트다(상한 {SOCKET_PATH_LIMIT_BYTES}): {socket}",
            socket.len()
        ));
    }
    let mut doc: Value = match &text {
        Some(t) => serde_json::from_str(t)
            .map_err(|e| format!("오퍼레이터 색인을 못 읽었다({e}): {path}"))?,
        None => json!({"version": 1, "communities": {}}),
    };
    doc["communities"][key] = json!({ "root": root });
    write_index(app_data, &path, &doc)?;
    Ok(root)
}

/// 색인을 옆 파일에 쓰고 바꿔 끼운다(반쯤 쓰인 색인은 `serve` 가 거절한다). 폴더를 새로 만들면 0700 이다.
fn write_index(app_data: &str, path: &str, doc: &Value) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("오퍼레이터 색인을 못 썼다({e}): {path}");
    harkroom_os::privfs::create_dir_all_private(std::path::Path::new(app_data)).map_err(fail)?;
    let tmp = format!("{path}.{}.tmp", std::process::id());
    let body = serde_json::to_string_pretty(doc).map_err(|e| format!("{e}"))? + "\n";
    let written = harkroom_os::privfs::open_truncate_private(std::path::Path::new(&tmp))
        .and_then(|mut f| f.write_all(body.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    })
}

/// 도는 오퍼레이터에 `operatorRegister` 를 시킨다(TS `registerViaRunningOperator`).
/// - `Ok(None)`: 도는 오퍼레이터가 없다(토큰 파일 없음·접속 실패·hello 거절) — 호출자가 파일 길로 간다.
/// - `Err`: 도는 오퍼레이터가 요청을 거절했다 — 그 사유로 끝낸다.
pub fn register_via_running_operator(
    root: &str,
    input: &RegisterInput,
    timeout: Duration,
) -> Result<Option<Value>, String> {
    let paths = daemon_endpoint_paths(root);
    #[cfg(unix)]
    let Ok(token) = std::fs::read_to_string(&paths.token_path) else {
        return Ok(None);
    };
    // Windows 는 토큰을 내 소유·비공개 DACL·보통 파일일 때만 읽는다(`account_cli` 와 같은 확인). 아니면 도는 오퍼레이터가
    // 없는 것으로 치고 파일 길로 간다.
    #[cfg(windows)]
    let Ok(Some(token)) = crate::account_cli::read_socket_token(&paths.token_path) else {
        return Ok(None);
    };
    // account CLI 와 같은 확인 — 엔드포인트 폴더가 내 소유의 닫힌 폴더가 아니면 「도는 오퍼레이터 없음」으로 파일 길로 간다.
    #[cfg(windows)]
    if crate::account_cli::check_endpoint_dir(&paths.dir).is_err() {
        return Ok(None);
    }
    let Ok(addr) = crate::connect_addr::connect_address(root, &paths) else {
        return Ok(None);
    };
    let Ok(sock) = Stream::connect(&addr) else {
        return Ok(None);
    };
    let _ = sock.set_read_timeout(Some(timeout));
    let mut writer = match sock.try_clone() {
        Ok(w) => w,
        Err(_) => return Ok(None),
    };
    let hello = json!({ "type": "hello", "version": DAEMON_PROTOCOL_VERSION, "token": token.trim(), "role": "app" });
    if writer.write_all(format!("{hello}\n").as_bytes()).is_err() {
        return Ok(None);
    }
    let mut reader = BufReader::new(sock);
    let mut next = || -> Option<Value> {
        let mut buf = String::new();
        loop {
            buf.clear();
            match reader.read_line(&mut buf) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            // 깨진 줄은 건너뛴다(TS `if (!line.ok) continue`).
            if let Ok(v) = serde_json::from_str::<Value>(buf.trim_end()) {
                return Some(v);
            }
        }
    };
    // hello 답. 끊김·거절이면 도는 오퍼레이터가 없는 것으로 친다(TS `resolve(null)`).
    match next() {
        Some(v) if v.get("ok") == Some(&Value::Bool(true)) => {}
        _ => return Ok(None),
    }
    let mut payload = json!({ "baseUrl": input.base_url, "code": input.code });
    if let Some(n) = &input.name {
        payload["name"] = Value::String(n.clone());
    }
    let req = json!({ "id": "register", "type": "operatorRegister", "payload": payload });
    writer
        .write_all(format!("{req}\n").as_bytes())
        .map_err(|e| format!("오퍼레이터에 등록을 보내지 못했다: {e}"))?;
    // 우리 요청의 답만 본다 — 그 사이 앱 연결로 오는 알림 줄은 건너뛴다.
    loop {
        let Some(msg) = next() else {
            return Err("오퍼레이터가 등록에 답하지 않고 끊었다".to_string());
        };
        if msg.get("id").and_then(Value::as_str) != Some("register") {
            continue;
        }
        if msg.get("ok") == Some(&Value::Bool(true)) {
            return Ok(Some(msg.get("payload").cloned().unwrap_or(Value::Null)));
        }
        return Err(msg
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("오퍼레이터가 등록을 거절했다")
            .to_string());
    }
}

/// 등록 한 번의 결과.
#[derive(Debug, PartialEq)]
pub struct Registered {
    pub out: Value,
    /// 도는 오퍼레이터가 맡았나.
    pub live: bool,
    pub root: String,
}

/// 뿌리를 정하고 → 도는 오퍼레이터 → 없으면 파일. `transport`·`hostname` 은 파일 길에서만 쓴다.
pub fn run_register(
    args: &RegisterArgs,
    home: &str,
    app_data: &str,
    transport: &dyn Transport,
    hostname: &dyn Fn() -> String,
    live_timeout: Duration,
) -> Result<Registered, String> {
    let root = register_root(home, &args.base_url, app_data)?;
    let input = RegisterInput {
        base_url: args.base_url.clone(),
        code: args.code.clone(),
        name: args.name.clone(),
    };
    if let Some(out) = register_via_running_operator(&root, &input, live_timeout)? {
        return Ok(Registered {
            out,
            live: true,
            root,
        });
    }
    let local = LocalAgents::new(&root, &args.base_url);
    let out = register(&local, transport, &input, hostname).map_err(|e| e.message)?;
    Ok(Registered {
        out,
        live: false,
        root,
    })
}

/// Node 러너 사이드카 이름 — Rust 오퍼레이터는 이것을 `--runner-command` 로 받는다. 앱 번들에는 없다(옆에 있을 때만 쓴다).
pub const RUNNER_SIDECAR_NAME: &str = "harkroom-runner";

/// 앱 없이 이 커뮤니티의 오퍼레이터를 띄울 명령(P1b 안 A — `run` 대신 커뮤니티마다 `serve` 하나).
/// - 뿌리가 계산한 자리가 아니면(색인 `operators.json` 이 정한 자리) `--app-data` 를 붙인다 — 없으면 `serve` 가 다른 뿌리를 본다.
/// - node 러너 사이드카가 옆에 있으면 `--runner-command` 를 붙인다 — 없으면(앱 번들) `serve` 는 옆의 Rust 러너만 띄운다.
pub fn serve_command(
    bin: &str,
    runner: Option<&str>,
    base_url: &str,
    root: &str,
    home: &str,
    app_data: &str,
) -> String {
    let key = community_root_key(base_url);
    let mut cmd = format!("{} serve --base-url {}", shell_quote(bin), shell_quote(key));
    if !same_root(
        root,
        &computed_community_root(home, key, COMMUNITY_ROOT_HASH_LENGTH),
    ) {
        cmd.push_str(&format!(" --app-data {}", shell_quote(app_data)));
    }
    if let Some(r) = runner {
        cmd.push_str(&format!(" --runner-command {}", shell_quote(r)));
    }
    cmd
}

/// 안내 줄을 그대로 붙여 넣어도 낱말이 갈리지 않게 한다(security #2272 권고). macOS 옛 자리
/// (`~/Library/Application Support/…`)처럼 공백이 있으면 인자가 둘로 갈려 `serve` 가 실패했다.
/// 셸이 특별히 읽지 않는 글자만 있으면 그대로 두고, 아니면 작은따옴표로 감싼다(안의 `'` 는 `'\''`).
fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// 도는 오퍼레이터가 없을 때 「띄워 두는 법」을 어느 기기 꼴로 안내할지.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// 앱이 오퍼레이터를 띄우는 기기(macOS).
    App,
    /// 설치기(`ops/install.sh`)가 systemd user 유닛 `harkroom-operator@<키>` 를 깔아 두는 기기(Linux).
    Systemd {
        /// 유닛 인스턴스 이름 — 커뮤니티 키(뿌리 `c/<8자>` 의 그 8자). 그 이름의 env 파일을 이 기기의 **다른 오퍼레이터**가
        /// 쓰고 있으면 `<8자>-<뿌리 해시 4자>` 다([`unit_name`]).
        key: String,
        base_url: String,
        /// 유닛 env 파일의 `EXTRA_ARGS`(색인이 정한 옛 뿌리면 `--app-data <dir>`, 아니면 빈 글).
        extra_args: String,
    },
}

/// 이 커뮤니티의 유닛 인스턴스 이름(커뮤니티 키). 계산한 뿌리 `…/c/<8자>` 의 마지막 마디다 — `doctor`·설치기 안내의 `<key>` 와 같다.
pub fn community_unit_key(base_url: &str) -> String {
    let root = computed_community_root(
        "/",
        community_root_key(base_url),
        COMMUNITY_ROOT_HASH_LENGTH,
    );
    Path::new(&root)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 유닛 env 파일(`~/.config/harkroom/operator-<이름>.env`)의 `EXTRA_ARGS` 값. 줄이 없으면 빈 글이다.
fn env_extra_args(text: &str) -> &str {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("EXTRA_ARGS="))
        .map(str::trim)
        .unwrap_or("")
}

/// 이 뿌리의 유닛 인스턴스 이름. 커뮤니티 키의 env 파일이 없거나 이미 이 뿌리 것이면(`EXTRA_ARGS` 가 같다) 키 그대로다.
/// **다른 뿌리 것이면**(한 기기에 같은 커뮤니티의 오퍼레이터가 둘) 키 뒤에 뿌리 해시 4자를 붙인다 — 키를 그대로 안내하면
/// 그 줄을 따라 친 사람이 먼저 있던 오퍼레이터의 env 파일을 덮는다.
pub fn unit_name(key: &str, root: &str, extra_args: &str, existing_env: Option<&str>) -> String {
    match existing_env {
        Some(text) if env_extra_args(text) != extra_args => {
            format!("{key}-{}", community_root_hash(root, 4))
        }
        _ => key.to_string(),
    }
}

/// [`Standing`] 을 고른다. `linux` 는 `cfg!(target_os = "linux")`(시험이 바꿔 끼운다). `env_file` 은 유닛 이름을 받아
/// 그 env 파일의 글을 준다(없으면 `None`).
pub fn standing_for(
    linux: bool,
    base_url: &str,
    root: &str,
    home: &str,
    app_data: &str,
    env_file: &dyn Fn(&str) -> Option<String>,
) -> Standing {
    if !linux {
        return Standing::App;
    }
    let key = community_root_key(base_url);
    let computed = computed_community_root(home, key, COMMUNITY_ROOT_HASH_LENGTH);
    let extra_args = if same_root(root, &computed) {
        String::new()
    } else {
        format!("--app-data {app_data}")
    };
    let unit_key = community_unit_key(base_url);
    Standing::Systemd {
        key: unit_name(&unit_key, root, &extra_args, env_file(&unit_key).as_deref()),
        base_url: key.to_string(),
        extra_args,
    }
}

/// 사람에게 보일 줄(TS `main.ts` 의 두 줄). 도는 오퍼레이터가 없었으면 띄워 두는 법([`Standing`])과 `serve` 명령을 함께 보인다.
pub fn success_lines(r: &Registered, serve_cmd: &str, standing: &Standing) -> String {
    let s = |k: &str| r.out.get(k).and_then(Value::as_str).unwrap_or("");
    let config = Path::new(&r.root).join("operator").join("operator.json");
    let head = format!(
        "등록됐다: {} ({}) @ {} — 설정: {}",
        s("name"),
        s("operatorId"),
        s("baseUrl"),
        config.display()
    );
    if r.live {
        return format!(
            "{head}\n도는 오퍼레이터가 방금 그 커뮤니티에 붙었다. 이제 설정 › 에이전트 상세에서 이 오퍼레이터를 배정하면 러너가 뜬다."
        );
    }
    let runner_note = if serve_cmd.contains(" --runner-command ") {
        ""
    } else {
        "\n러너는 이 실행 파일 옆의 harkroom-runner 로 뜬다(그 파일이 없으면 배정이 와도 러너를 못 띄운다)."
    };
    let tail = "그다음 설정 › 에이전트 상세에서 이 오퍼레이터를 배정하면 러너가 뜬다.";
    match standing {
        Standing::App => format!(
            "{head}\n이 커뮤니티의 오퍼레이터가 떠 있지 않다. 앱을 열거나, 앱 없이 두려면 이 명령을 띄운다(늘 떠 있게 하는 법은 저장소 docs/operations.md 8-1):\n  {serve_cmd}{runner_note}\n{tail}"
        ),
        Standing::Systemd {
            key,
            base_url,
            extra_args,
        } => format!(
            "{head}\n이 커뮤니티의 오퍼레이터가 떠 있지 않다. 설치기(install.sh)가 깐 systemd 유닛으로 띄워 둔다(커뮤니티 키 {key}):\n  mkdir -p ~/.config/harkroom\n  printf 'BASE_URL=%s\\nEXTRA_ARGS=%s\\n' {url} {extra} > ~/.config/harkroom/operator-{key}.env\n  systemctl --user enable --now harkroom-operator@{key}\n  loginctl enable-linger \"$USER\"      # 로그아웃해도 돌게\n로그:\n  journalctl --user -u harkroom-operator@{key} -f\n  sudo journalctl _SYSTEMD_USER_UNIT=harkroom-operator@{key}.service -f      # 위 줄이 권한이 없다고 하면(사용자별 journal 이 없는 기기)\n유닛을 깔지 않았으면 이 명령으로 바로 띄운다:\n  {serve_cmd}{runner_note}\n{tail}",
            url = shell_quote(base_url),
            extra = shell_quote(extra_args),
        ),
    }
}

/// 이 실행 파일과 그 옆의 러너 사이드카(있을 때만).
fn self_and_runner() -> (String, Option<String>) {
    let Ok(exe) = std::env::current_exe() else {
        return ("harkroom-operator".to_string(), None);
    };
    let runner = exe
        .parent()
        .map(|d| d.join(RUNNER_SIDECAR_NAME))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());
    (exe.to_string_lossy().into_owned(), runner)
}

/// `register` 진입점. (stdout 글, stderr 글, 종료 코드).
pub fn register_main(
    argv: &[String],
    env: &dyn Fn(&str) -> Option<String>,
) -> (String, String, i32) {
    let args = match parse_register_args(argv) {
        Ok(a) => a,
        Err(e) => return (String::new(), e, 2),
    };
    let Some(home) = args.home.clone().or_else(|| env("HOME")) else {
        return (String::new(), "HOME 을 모른다".to_string(), 2);
    };
    let default = default_app_data(env, &home);
    if let Some(dir) = instance_app_data(args.app_data.as_deref(), &default)
        && let Err(e) = ensure_instance_root(dir, &args.base_url)
    {
        return (String::new(), e, 1);
    }
    let app_data = args.app_data.clone().unwrap_or(default);
    match run_register(
        &args,
        &home,
        &app_data,
        &claim_transport(),
        &crate::local_merge::hostname,
        LIVE_TIMEOUT,
    ) {
        Ok(r) => {
            let (bin, runner) = self_and_runner();
            let cmd = serve_command(
                &bin,
                runner.as_deref(),
                &args.base_url,
                &r.root,
                &home,
                &app_data,
            );
            let standing = standing_for(
                cfg!(target_os = "linux"),
                &args.base_url,
                &r.root,
                &home,
                &app_data,
                &|unit| {
                    std::fs::read_to_string(
                        Path::new(&home)
                            .join(".config/harkroom")
                            .join(format!("operator-{unit}.env")),
                    )
                    .ok()
                },
            );
            (success_lines(&r, &cmd, &standing), String::new(), 0)
        }
        Err(e) => (String::new(), e, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forward::HttpReply;
    #[cfg(unix)]
    use harkroom_os::ipc::Listener;
    use std::sync::Mutex;

    const URL: &str = "http://c.example.com";

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl Dir {
        fn new() -> Dir {
            use std::sync::atomic::{AtomicU32, Ordering};
            static SEQ: AtomicU32 = AtomicU32::new(0);
            // 소켓 경로 상한(100바이트) 안에 들게 /tmp 아래 짧게 둔다.
            let d = std::path::PathBuf::from(format!(
                "/tmp/hkrc-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn p(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }

    struct Fake {
        status: u16,
        body: String,
        calls: Mutex<Vec<Value>>,
    }
    impl Fake {
        fn ok() -> Fake {
            Fake {
                status: 201,
                body: json!({"operator": {"id": "op-1", "name": "mac"}, "token": "tok-1"})
                    .to_string(),
                calls: Mutex::new(Vec::new()),
            }
        }
    }
    impl Transport for Fake {
        fn send(
            &self,
            _m: &str,
            url: &str,
            _h: &[(String, String)],
            body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            let b: Value = serde_json::from_slice(&body.unwrap_or_default()).unwrap();
            self.calls
                .lock()
                .unwrap()
                .push(json!({"url": url, "body": b}));
            Ok(HttpReply {
                status: self.status,
                content_type: "application/json".into(),
                body: self.body.clone(),
            })
        }
    }

    #[test]
    fn parse_matches_ts_cli() {
        let a = parse_register_args(&s(&["https://c.example.com//", "CODE", "--name", " mac "]))
            .unwrap();
        assert_eq!(a.base_url, "https://c.example.com");
        assert_eq!(a.code, "CODE");
        assert_eq!(a.name.as_deref(), Some("mac"));
        assert!(!format!("{a:?}").contains("CODE"), "Debug 는 코드를 숨긴다");
        let plain = parse_register_args(&s(&[URL, "C"])).unwrap();
        assert_eq!(plain.name, None);
        assert_eq!(parse_register_args(&s(&[URL])).unwrap_err(), USAGE);
        assert_eq!(parse_register_args(&s(&[])).unwrap_err(), USAGE);
        assert_eq!(
            parse_register_args(&s(&["ftp://x.example.com", "C"])).unwrap_err(),
            "baseUrl 은 http(s) 여야 한다: ftp://x.example.com"
        );
        assert_eq!(
            parse_register_args(&s(&["not a url", "C"])).unwrap_err(),
            "baseUrl 이 URL 이 아니다: not a url"
        );
        assert_eq!(
            parse_register_args(&s(&["https://", "C"])).unwrap_err(),
            "baseUrl 이 URL 이 아니다: https://"
        );
        assert_eq!(
            parse_register_args(&s(&[URL, "C", "--name"])).unwrap_err(),
            "--name 에 값이 없다"
        );
    }

    #[test]
    fn default_app_data_follows_ts() {
        let env = |k: &str| (k == "HARKROOM_DATA_DIR").then(|| "/x/data".to_string());
        assert_eq!(default_app_data(&env, "/h"), "/x/data");
        let none = |_: &str| None;
        let want = if cfg!(target_os = "macos") {
            "/h/Library/Application Support/app.harkroom.desktop"
        } else if cfg!(windows) {
            "/h\\AppData\\Roaming\\app.harkroom.desktop"
        } else {
            "/h/.local/share/app.harkroom.desktop"
        };
        assert_eq!(default_app_data(&none, "/h"), want);
        if cfg!(windows) {
            let roaming = |k: &str| (k == "APPDATA").then(|| r"C:\U\AppData\Roaming".to_string());
            assert_eq!(
                default_app_data(&roaming, "/h"),
                r"C:\U\AppData\Roaming\app.harkroom.desktop"
            );
        }
    }

    #[test]
    fn root_uses_index_like_serve() {
        let d = Dir::new();
        let app = format!("{}/app", d.p());
        // 색인이 없으면 계산한 자리.
        let computed = register_root(d.p(), URL, &app).unwrap();
        assert_eq!(
            computed,
            harkroom_roots::computed_community_root(d.p(), URL, 8)
        );
        // 색인이 있으면 그 자리.
        std::fs::create_dir_all(&app).unwrap();
        let legacy = format!("{}/legacy", d.p());
        std::fs::write(
            format!("{app}/operators.json"),
            json!({"version": 1, "communities": {URL: {"root": legacy}}}).to_string(),
        )
        .unwrap();
        assert_eq!(register_root(d.p(), URL, &app).unwrap(), legacy);
        // 깨진 색인은 거절(빈 색인으로 치지 않는다).
        std::fs::write(format!("{app}/operators.json"), "{").unwrap();
        assert!(register_root(d.p(), URL, &app).is_err());
    }

    /// 도는 오퍼레이터가 없으면 파일 길 — 토큰과 operator.json 이 **뿌리에** 생기고 Rust 오퍼레이터가 읽는다.
    #[test]
    fn no_running_operator_writes_root_files() {
        let d = Dir::new();
        let args = parse_register_args(&s(&[URL, "C0DE"])).unwrap();
        let fake = Fake::ok();
        let r = run_register(
            &args,
            d.p(),
            &format!("{}/app", d.p()),
            &fake,
            &|| "host".into(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(!r.live);
        assert_eq!(
            r.out,
            json!({"operatorId": "op-1", "name": "mac", "baseUrl": URL, "replaced": null})
        );
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["url"], format!("{URL}/operators/claim"));
        assert_eq!(calls[0]["body"], json!({"code": "C0DE", "name": "host"}));
        let local = LocalAgents::new(&r.root, URL);
        assert_eq!(local.operator_token().as_deref(), Some("tok-1"));
        assert_eq!(local.operator_id().as_deref(), Some("op-1"));
        let cmd = serve_command(
            "/b/op",
            None,
            URL,
            &r.root,
            d.p(),
            &format!("{}/app", d.p()),
        );
        assert_eq!(cmd, format!("/b/op serve --base-url {URL}"));
        let lines = success_lines(&r, &cmd, &Standing::App);
        assert!(
            lines.starts_with(&format!(
                "등록됐다: mac (op-1) @ {URL} — 설정: {}",
                Path::new(&r.root)
                    .join("operator")
                    .join("operator.json")
                    .display()
            )),
            "{lines}"
        );
        // 도는 오퍼레이터가 없었다 — `run` 이 아니라 이 커뮤니티의 `serve` 명령을 보인다(P1b 안 A).
        assert!(lines.contains(&format!("\n  /b/op serve --base-url {URL}\n")));
        assert!(lines.contains("옆의 harkroom-runner 로 뜬다"));
        assert!(!lines.contains(" run"));
        // 저장소 안 틀 파일 경로를 가리키지 않는다 — 설치된 기기에는 그 파일이 없다.
        assert!(!lines.contains("template"));
    }

    /// Linux 는 앱이 없다 — 설치기가 깐 유닛(`harkroom-operator@<키>`)과 로그 보는 법을 실제 키로 안내한다.
    #[test]
    fn linux_points_at_the_installed_systemd_unit() {
        let home = "/h";
        let computed = harkroom_roots::computed_community_root(home, URL, 8);
        let key = community_unit_key(&format!("{URL}/"));
        assert_eq!(key.len(), 8);
        assert!(computed.ends_with(&format!("/c/{key}")), "{computed}");
        let r = Registered {
            out: json!({"name": "box", "operatorId": "op-1", "baseUrl": URL}),
            live: false,
            root: computed.clone(),
        };
        let standing = standing_for(true, &format!("{URL}/"), &computed, home, "/h/app", &|_| {
            None
        });
        assert_eq!(
            standing,
            Standing::Systemd {
                key: key.clone(),
                base_url: URL.to_string(),
                extra_args: String::new()
            }
        );
        let cmd = format!("/b/op serve --base-url {URL}");
        let lines = success_lines(&r, &cmd, &standing);
        assert!(!lines.contains("앱을 열거나"), "{lines}");
        assert!(!lines.contains("template"), "{lines}");
        for want in [
            format!(
                "printf 'BASE_URL=%s\\nEXTRA_ARGS=%s\\n' {URL} '' > ~/.config/harkroom/operator-{key}.env"
            ),
            format!("systemctl --user enable --now harkroom-operator@{key}\n"),
            "loginctl enable-linger \"$USER\"".to_string(),
            format!("journalctl --user -u harkroom-operator@{key} -f"),
            format!("sudo journalctl _SYSTEMD_USER_UNIT=harkroom-operator@{key}.service -f"),
            format!("\n  {cmd}\n"),
        ] {
            assert!(lines.contains(&want), "없다: {want}\n{lines}");
        }
        // 색인이 정한 옛 뿌리면 유닛도 그 뿌리를 봐야 한다.
        let legacy = standing_for(true, URL, "/h/app", home, "/h/app", &|_| None);
        let Standing::Systemd { extra_args, .. } = &legacy else {
            panic!("systemd 가 아니다");
        };
        assert_eq!(extra_args, "--app-data /h/app");
        assert!(success_lines(&r, &cmd, &legacy).contains("'--app-data /h/app' >"));
        // 맥은 그대로 앱 안내다. 도는 오퍼레이터가 맡았으면 어느 쪽도 띄우는 법을 보이지 않는다.
        assert_eq!(
            standing_for(false, URL, &computed, home, "/h/app", &|_| None),
            Standing::App
        );
        let live = Registered { live: true, ..r };
        assert!(!success_lines(&live, &cmd, &standing).contains("systemctl"));
    }

    /// `serve` 명령은 register 가 쓴 뿌리를 가리켜야 한다 — 색인이 정한 뿌리면 `--app-data`, 러너를 알면 `--runner-command`.
    #[test]
    fn serve_command_quotes_paths_with_spaces() {
        let home = "/h";
        let app_data = "/Users/a/Library/Application Support/dev.harkroom.app";
        assert_eq!(
            serve_command(
                "/Apps/My Apps/Harkroom.app/Contents/MacOS/harkroom-operator",
                Some("/Apps/My Apps/Harkroom.app/Contents/MacOS/harkroom-runner"),
                URL,
                app_data,
                home,
                app_data
            ),
            format!(
                "'/Apps/My Apps/Harkroom.app/Contents/MacOS/harkroom-operator' serve --base-url {URL} \
                 --app-data '/Users/a/Library/Application Support/dev.harkroom.app' \
                 --runner-command '/Apps/My Apps/Harkroom.app/Contents/MacOS/harkroom-runner'"
            )
        );
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("/b/op"), "/b/op");
    }

    #[test]
    fn serve_command_points_at_the_same_root() {
        let home = "/h";
        let computed = harkroom_roots::computed_community_root(home, URL, 8);
        assert_eq!(
            serve_command("/b/op", None, &format!("{URL}/"), &computed, home, "/h/app"),
            format!("/b/op serve --base-url {URL}")
        );
        // 색인의 legacy 뿌리(옛 단일 자리) — --app-data 가 없으면 serve 는 계산한 뿌리를 보고 토큰을 못 찾는다.
        assert_eq!(
            serve_command(
                "/b/op",
                Some("/b/harkroom-runner"),
                URL,
                "/h/app",
                home,
                "/h/app"
            ),
            format!(
                "/b/op serve --base-url {URL} --app-data /h/app --runner-command /b/harkroom-runner"
            )
        );
        // 러너를 알면 안내 줄을 덧붙이지 않는다.
        let r = Registered {
            out: json!({}),
            live: false,
            root: computed.clone(),
        };
        let cmd = serve_command(
            "/b/op",
            Some("/b/harkroom-runner"),
            URL,
            &computed,
            home,
            "/h/app",
        );
        assert!(!success_lines(&r, &cmd, &Standing::App).contains("붙인다"));
        let live = Registered { live: true, ..r };
        assert!(!success_lines(&live, &cmd, &Standing::App).contains("serve"));
    }

    /// 토큰 파일은 있는데 소켓이 죽었으면(잔해) 파일 길로 간다.
    #[test]
    fn stale_token_without_socket_falls_back() {
        let d = Dir::new();
        let root = register_root(d.p(), URL, &format!("{}/app", d.p())).unwrap();
        let paths = daemon_endpoint_paths(&root);
        std::fs::create_dir_all(&paths.dir).unwrap();
        std::fs::write(&paths.token_path, "t\n").unwrap();
        let input = RegisterInput {
            base_url: URL.into(),
            code: "c".into(),
            name: None,
        };
        assert_eq!(
            register_via_running_operator(&root, &input, Duration::from_secs(2)).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    /// 가짜 도는 오퍼레이터 — 받은 줄을 돌려주고 `replies` 를 차례로 쓴다.
    fn fake_operator(
        root: &str,
        token: &str,
        replies: Vec<Value>,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        let paths = daemon_endpoint_paths(root);
        std::fs::create_dir_all(&paths.dir).unwrap();
        std::fs::write(&paths.token_path, format!("{token}\n")).unwrap();
        let listener = Listener::bind(&paths.socket_path).unwrap();
        std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let mut w = sock.try_clone().unwrap();
            let mut r = BufReader::new(sock);
            let mut seen = Vec::new();
            for reply in replies {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                seen.push(serde_json::from_str(line.trim_end()).unwrap());
                let _ = w.write_all(format!("{reply}\n").as_bytes());
            }
            seen
        })
    }

    #[cfg(unix)]
    #[test]
    fn running_operator_claims_and_no_file_is_written() {
        let d = Dir::new();
        let app = format!("{}/app", d.p());
        let root = register_root(d.p(), URL, &app).unwrap();
        let payload =
            json!({"operatorId": "op-9", "name": "mac", "baseUrl": URL, "replaced": null});
        let paths = daemon_endpoint_paths(&root);
        std::fs::create_dir_all(&paths.dir).unwrap();
        std::fs::write(&paths.token_path, "sock-tok\n").unwrap();
        let listener = Listener::bind(&paths.socket_path).unwrap();
        let reply = payload.clone();
        let h = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let mut w = sock.try_clone().unwrap();
            let mut r = BufReader::new(sock);
            let mut seen: Vec<Value> = Vec::new();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            seen.push(serde_json::from_str(line.trim_end()).unwrap());
            w.write_all(b"{\"type\":\"hello\",\"ok\":true}\n").unwrap();
            line.clear();
            r.read_line(&mut line).unwrap();
            seen.push(serde_json::from_str(line.trim_end()).unwrap());
            // 깨진 줄·우리 요청과 무관한 줄은 건너뛰고 id 가 맞는 답만 본다.
            w.write_all(b"not json\n{\"type\":\"event\"}\n").unwrap();
            w.write_all(
                format!(
                    "{}\n",
                    json!({"id": "register", "ok": true, "payload": reply})
                )
                .as_bytes(),
            )
            .unwrap();
            seen
        });
        let args = parse_register_args(&s(&[URL, "C0DE", "--name", "mac"])).unwrap();
        let fake = Fake::ok();
        let r = run_register(
            &args,
            d.p(),
            &app,
            &fake,
            &|| "host".into(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(r.live);
        assert_eq!(r.out, payload);
        assert!(
            fake.calls.lock().unwrap().is_empty(),
            "직접 claim 하지 않는다"
        );
        assert!(
            LocalAgents::new(&r.root, URL).operator_token().is_none(),
            "파일은 도는 오퍼레이터 몫이다"
        );
        let seen = h.join().unwrap();
        assert_eq!(
            seen[0],
            json!({"type": "hello", "version": 1, "token": "sock-tok", "role": "app"})
        );
        assert_eq!(
            seen[1],
            json!({"id": "register", "type": "operatorRegister",
                   "payload": {"baseUrl": URL, "code": "C0DE", "name": "mac"}})
        );
    }

    #[cfg(unix)]
    #[test]
    fn hello_refused_falls_back_to_file() {
        let d = Dir::new();
        let app = format!("{}/app", d.p());
        let root = register_root(d.p(), URL, &app).unwrap();
        let srv = fake_operator(
            &root,
            "old",
            vec![json!({"type": "hello", "ok": false, "error": {"code": "unauthorized"}})],
        );
        let args = parse_register_args(&s(&[URL, "C0DE"])).unwrap();
        let fake = Fake::ok();
        let r = run_register(
            &args,
            d.p(),
            &app,
            &fake,
            &|| "h".into(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(!r.live);
        assert_eq!(fake.calls.lock().unwrap().len(), 1);
        srv.join().unwrap();
    }

    #[cfg(unix)]
    /// 도는 오퍼레이터가 요청을 거절하면 그 사유로 끝낸다 — 1회용 코드를 파일 길에서 다시 쓰지 않는다.
    #[test]
    fn running_operator_refusal_is_final() {
        let d = Dir::new();
        let app = format!("{}/app", d.p());
        let root = register_root(d.p(), URL, &app).unwrap();
        let srv = fake_operator(
            &root,
            "t",
            vec![
                json!({"type": "hello", "ok": true}),
                json!({"id": "register", "ok": false,
                       "error": {"code": "bad-payload", "message": "등록 실패(400): 코드가 만료됐다"}}),
            ],
        );
        let args = parse_register_args(&s(&[URL, "C0DE"])).unwrap();
        let fake = Fake::ok();
        let e = run_register(
            &args,
            d.p(),
            &app,
            &fake,
            &|| "h".into(),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(e, "등록 실패(400): 코드가 만료됐다");
        assert!(fake.calls.lock().unwrap().is_empty());
        srv.join().unwrap();
    }

    #[cfg(unix)]
    /// s337 — 한 기기에 같은 커뮤니티의 오퍼레이터 둘. 둘째는 `--app-data` 로 준 폴더 안에 뿌리를 잡고, 첫째의 토큰·설정을 건드리지 않는다.
    #[test]
    fn a_second_instance_registers_beside_the_first() {
        let d = Dir::new();
        let default = format!("{}/app", d.p());
        let first_args = parse_register_args(&s(&[URL, "C1"])).unwrap();
        let first = run_register(
            &first_args,
            d.p(),
            &default,
            &Fake::ok(),
            &|| "host".into(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(first.root, computed_community_root(d.p(), URL, 8));

        let inst = format!("{}/i2", d.p());
        let args =
            parse_register_args(&s(&[URL, "C2", "--name", "box-2", "--app-data", &inst])).unwrap();
        let dir = instance_app_data(args.app_data.as_deref(), &default).unwrap();
        let root = ensure_instance_root(dir, &args.base_url).unwrap();
        assert_eq!(root, format!("{inst}/c/{}", community_unit_key(URL)));
        let second_fake = Fake {
            status: 201,
            body: json!({"operator": {"id": "op-2", "name": "box-2"}, "token": "tok-2"})
                .to_string(),
            calls: Mutex::new(Vec::new()),
        };
        let second = run_register(
            &args,
            d.p(),
            &inst,
            &second_fake,
            &|| "host".into(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(second.root, root);
        assert!(!second.live);
        let two = LocalAgents::new(&second.root, URL);
        assert_eq!(two.operator_token().as_deref(), Some("tok-2"));
        assert_eq!(two.operator_id().as_deref(), Some("op-2"));
        // 첫째는 그대로다.
        let one = LocalAgents::new(&first.root, URL);
        assert_eq!(one.operator_token().as_deref(), Some("tok-1"));
        assert_eq!(one.operator_id().as_deref(), Some("op-1"));
        // `serve`·`agent`·`account`·`doctor` 는 같은 `--app-data` 로 이 뿌리를 찾는다. 기본 자리는 여전히 첫째다.
        assert_eq!(register_root(d.p(), URL, &inst).unwrap(), root);
        assert_eq!(register_root(d.p(), URL, &default).unwrap(), first.root);
        let cmd = serve_command("/b/op", None, URL, &root, d.p(), &inst);
        assert_eq!(
            cmd,
            format!("/b/op serve --base-url {URL} --app-data {inst}")
        );
        // 다시 불러도 같은 뿌리이고 색인을 다시 쓰지 않는다.
        let index = format!("{inst}/operators.json");
        let before = std::fs::read_to_string(&index).unwrap();
        assert_eq!(
            ensure_instance_root(&inst, &format!("{URL}/")).unwrap(),
            root
        );
        assert_eq!(std::fs::read_to_string(&index).unwrap(), before);
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &str| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&inst), mode(&index)), (0o700, 0o600));
    }

    #[test]
    fn the_default_app_data_is_not_an_instance() {
        assert_eq!(instance_app_data(None, "/h/app"), None);
        assert_eq!(instance_app_data(Some("/h/app"), "/h/app"), None);
        assert_eq!(instance_app_data(Some("/h/./app/"), "/h/app"), None);
        assert_eq!(instance_app_data(Some("/h/i2"), "/h/app"), Some("/h/i2"));
    }

    #[test]
    fn instance_root_keeps_the_index_it_found() {
        let d = Dir::new();
        let inst = format!("{}/i", d.p());
        std::fs::create_dir_all(&inst).unwrap();
        let index = format!("{inst}/operators.json");
        // 다른 커뮤니티의 줄과 모르는 칸은 남는다.
        std::fs::write(
            &index,
            json!({"version": 1, "note": "keep",
                   "communities": {"https://other.example.com": {"root": "/o/r", "operatorId": "op-9", "x": 1}}})
            .to_string(),
        )
        .unwrap();
        let root = ensure_instance_root(&inst, URL).unwrap();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&index).unwrap()).unwrap();
        assert_eq!(doc["note"], "keep");
        assert_eq!(
            doc["communities"]["https://other.example.com"],
            json!({"root": "/o/r", "operatorId": "op-9", "x": 1})
        );
        assert_eq!(doc["communities"][URL], json!({ "root": root }));
        // 이미 있는 줄은 그 자리를 그대로 쓴다(옛 자리를 새 자리로 바꾸지 않는다).
        assert_eq!(
            ensure_instance_root(&inst, "https://other.example.com/").unwrap(),
            "/o/r"
        );
        // 깨진 색인은 거절하고 덮지 않는다.
        std::fs::write(&index, "{").unwrap();
        assert!(ensure_instance_root(&inst, URL).is_err());
        assert_eq!(std::fs::read_to_string(&index).unwrap(), "{");
    }

    #[test]
    fn instance_root_refuses_relative_and_long_paths() {
        assert_eq!(
            ensure_instance_root("rel/dir", URL).unwrap_err(),
            "--app-data 는 절대 경로여야 한다: rel/dir"
        );
        let d = Dir::new();
        let long = format!("{}/{}", d.p(), "x".repeat(90));
        let e = ensure_instance_root(&long, URL).unwrap_err();
        assert!(e.starts_with("--app-data 경로가 길다"), "{e}");
        assert!(!Path::new(&long).exists(), "거절이면 폴더도 만들지 않는다");
    }

    /// 커뮤니티 키의 env 파일을 다른 오퍼레이터가 쓰고 있으면 유닛 이름을 달리 안내한다 — 같은 이름이면 그 파일을 덮는다.
    #[test]
    fn a_second_instance_gets_its_own_unit_name() {
        let key = community_unit_key(URL);
        let root = "/h/i2/c/abcd";
        let extra = "--app-data /h/i2";
        assert_eq!(unit_name(&key, root, extra, None), key);
        assert_eq!(
            unit_name(
                &key,
                root,
                extra,
                Some("BASE_URL=x\nEXTRA_ARGS=--app-data /h/i2\n")
            ),
            key
        );
        let other = unit_name(&key, root, extra, Some("BASE_URL=x\nEXTRA_ARGS=\n"));
        assert_eq!(other, format!("{key}-{}", community_root_hash(root, 4)));
        assert_eq!(unit_name(&key, root, extra, Some("BASE_URL=x\n")), other);
        // 기본 자리의 오퍼레이터는 자기 env 파일(EXTRA_ARGS 빈 값)을 만나도 키 그대로다.
        assert_eq!(
            unit_name(&key, "/h/r", "", Some("BASE_URL=x\nEXTRA_ARGS=\n")),
            key
        );
        let standing = standing_for(true, URL, root, "/h", "/h/i2", &|unit| {
            (unit == key).then(|| "BASE_URL=x\nEXTRA_ARGS=\n".to_string())
        });
        let r = Registered {
            out: json!({"name": "box-2", "operatorId": "op-2", "baseUrl": URL}),
            live: false,
            root: root.to_string(),
        };
        let lines = success_lines(&r, "/b/op serve", &standing);
        assert!(
            lines.contains(&format!("> ~/.config/harkroom/operator-{other}.env")),
            "{lines}"
        );
        assert!(lines.contains(&format!("enable --now harkroom-operator@{other}\n")));
        assert!(!lines.contains(&format!("operator-{key}.env")), "{lines}");
    }

    #[test]
    fn main_reports_usage_and_missing_home() {
        let none = |_: &str| None;
        let (out, err, code) = register_main(&s(&[URL]), &none);
        assert_eq!((out.as_str(), err.as_str(), code), ("", USAGE, 2));
        let (_, err, code) = register_main(&s(&[URL, "C"]), &none);
        assert_eq!((err.as_str(), code), ("HOME 을 모른다", 2));
    }
}
