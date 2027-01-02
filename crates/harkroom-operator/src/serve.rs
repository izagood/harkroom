//! `harkroom-operator serve --base-url <url> [--home <dir>] [--app-data <dir>] [--runner-command <절대 경로>]`
//! `[--app-version <x.y.z>] [--launch-nonce <값>]`
//! — 커뮤니티 하나의 오퍼레이터 소켓을 연다(S2 A2·A3b).
//!
//! 뿌리는 `harkroom-roots::resolve_community_root` 로 정한다. 커뮤니티가 다르면 뿌리·소켓이 달라 **여럿이 함께 뜬다**.
//! `--app-data` 를 주면 그 아래 `operators.json` 색인을 읽어 색인에 적힌 자리(옛 자리 포함)를 먼저 쓴다(A3b).
//! 색인이 깨져 있으면 뜨지 않는다 — 빈 색인으로 치면 같은 커뮤니티가 두 자리로 갈린다. 색인 쓰기는 이 판에 없다.
//! `--runner-command` 는 node 러너 프로그램이다(없어도 된다 — 앱은 주지 않고, 그때는 옆의 Rust 러너만 띄운다).
//! 클라이언트(앱)는 프로그램을 고르지 못하고 env 만 준다(`#250` 경계).
//! `--app-version`·`--launch-nonce` 는 앱이 띄울 때 준다(A4②). 앱은 pid 레코드의 appVersion 이 자기보다 낮으면 그 오퍼레이터를
//! 물리고 새로 띄우므로(`should_retire_daemon`), crate 판(0.1.0)을 그대로 적으면 앱이 띄울 때마다 물린다.
//! 이름을 잡으면 stdout 에 JSON 한 줄(`listening`·`root`·`pid`)을 찍고 듣는다. 점유 중이면 그 사실을 찍고 [`EXIT_OCCUPIED`](10)로 끝난다.
use crate::endpoint::{ClaimOutcome, claim, random_hex};
use crate::index::read_roots_index;
use crate::local_agents::LocalAgents;
use crate::local_mcp::{LocalMcp, claude_config_path};
use crate::local_merge::{LocalMerge, default_gh_path};
use crate::runners::RunnerLaunch;
use crate::socket::{ServerState, accept_loop};
use harkroom_proto::p3::DaemonIdentity;
use harkroom_roots::{CommunityRootResolution, OperatorRootsIndex, resolve_community_root};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// 성공하면 돌아오지 않는다(듣기 고리). 돌아오면 (stdout 한 줄, 종료 코드).
/// 이 실행 파일과 같은 폴더의 러너(앱 번들의 `Contents/MacOS/`, [`runner_beside`]). 실행 파일 위치를 모르면 없다.
fn rust_runner_beside_self() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    Some(runner_beside(dir).to_string_lossy().into_owned())
}

/// `dir` 옆의 러너 자리. 지금 이름([`RUST_RUNNER_NAME`])이 있으면 그것, 없고 옛 이름([`LEGACY_RUNNER_NAME`])이 있으면 옛 이름,
/// 둘 다 없으면 지금 이름이다. 옛 이름은 `-rs` 시절에 깔고 `update` 로 판만 올린 헤드리스 설치 자리다 — `update` 는 있던
/// 파일 이름을 그대로 두고 내용만 바꾸므로, 새 판 오퍼레이터가 지금 이름만 찾으면 그 자리에서 러너를 못 띄운다.
pub fn runner_beside(dir: &std::path::Path) -> std::path::PathBuf {
    let now = dir.join(RUST_RUNNER_NAME);
    if now.exists() {
        return now;
    }
    let old = dir.join(LEGACY_RUNNER_NAME);
    if old.exists() { old } else { now }
}

/// 러너를 띄울 고정값을 기동 인자에서 세운다. `--runner-command`(node 러너 프로그램)는 **없어도 된다** — 앱 번들은 node 러너를
/// 싣지 않고 이 인자도 주지 않는다. 그때는 옆의 Rust 러너만으로 띄운다. 둘 다 없으면 러너를 못 띄우는 오퍼레이터다(`None`).
///
/// B4-5c: Rust 러너는 **이 오퍼레이터 실행 파일 옆의 고정 이름**으로만 찾는다(PATH·인자 경로 없음).
fn runner_launch(
    runner_command: Option<&str>,
    rust_command: Option<String>,
) -> Result<Option<RunnerLaunch>, &'static str> {
    match runner_command {
        Some(c) if c.starts_with('/') => Ok(Some(RunnerLaunch {
            command: Some(c.to_string()),
            args: Vec::new(),
            rust_command,
        })),
        Some(_) => Err("--runner-command 는 절대 경로여야 한다"),
        None => Ok(rust_command.map(|rs| RunnerLaunch {
            command: None,
            args: Vec::new(),
            rust_command: Some(rs),
        })),
    }
}

/// Rust 러너 사이드카 이름 — `tauri.conf.json` `externalBin` 의 `binaries/harkroom-runner` 와 같다.
pub const RUST_RUNNER_NAME: &str = "harkroom-runner";
/// 옛 러너 이름(~v0.5.357, TS 판과 갈리려고 `-rs` 를 달던 때). 찾기만 한다([`runner_beside`]).
pub const LEGACY_RUNNER_NAME: &str = "harkroom-runner-rs";

/// 같은 커뮤니티의 소켓을 **살아 있는 다른 오퍼레이터가 쥐고 있어** 물러났다는 종료 코드.
///
/// 앱(`packages/desktop/src-tauri/src/daemon_client.rs` 의 `EXIT_OCCUPIED`)이 이 값을 보고
/// 「다른 harkroom 이 쥐고 있다 — 그 앱을 종료하라」는 안내를 붙인다. 다른 실패(1·2)와 섞으면 그 안내가 죽는다.
/// 옛 Node 오퍼레이터와 같은 10 이다. 두 값은 `packages/desktop/test/operatorExitCodes.test.ts` 가 소스를 읽어 대조한다.
pub const EXIT_OCCUPIED: i32 = 10;

pub fn serve_main(args: &[String], env_home: Option<String>) -> (String, i32) {
    let Some(base_url) = flag(args, "--base-url") else {
        return (
            json!({"ok": false, "error": "--base-url 이 없다"}).to_string(),
            2,
        );
    };
    let Some(home) = flag(args, "--home").map(str::to_string).or(env_home) else {
        return (
            json!({"ok": false, "error": "HOME 을 모른다"}).to_string(),
            2,
        );
    };
    let index = match flag(args, "--app-data") {
        Some(dir) => match read_roots_index(dir) {
            Ok(i) => i,
            Err(e) => return (json!({"ok": false, "error": e}).to_string(), 1),
        },
        None => OperatorRootsIndex::default(),
    };
    let launch = match runner_launch(flag(args, "--runner-command"), rust_runner_beside_self()) {
        Ok(l) => l,
        Err(e) => return (json!({"ok": false, "error": e}).to_string(), 2),
    };
    let root = match resolve_community_root(&home, base_url, &index) {
        CommunityRootResolution::Ok { root, .. } => root,
        CommunityRootResolution::Refused(r) => {
            return (json!({"ok": false, "refused": r}).to_string(), 1);
        }
    };
    let identity = DaemonIdentity {
        pid: i64::from(std::process::id()),
        started_at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
        launch_nonce: flag(args, "--launch-nonce")
            .map(str::to_string)
            .unwrap_or_else(|| random_hex(8).unwrap_or_default()),
        entry_path: std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        app_version: flag(args, "--app-version")
            // 릴리즈 묶음(Linux tarball)은 `HARKROOM_BUILD_VERSION` 으로 판을 굽는다 — 없으면 crate 판이다.
            .unwrap_or(option_env!("HARKROOM_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))
            .to_string(),
    };
    // 관리자(승격)로 뜨면 만드는 폴더·파일·pipe 의 소유자가 Administrators 가 되어 소유자 확인이 어긋난다 — 자리를
    // 잡기 전에 거부한다. 못 재면 닫힌 쪽(거부)이다.
    #[cfg(windows)]
    if !matches!(harkroom_os::privfs::is_elevated(), Ok(false)) {
        return (
            json!({"ok": false, "error": "관리자 권한(승격)으로는 오퍼레이터를 띄우지 않는다 — 일반 사용자로 다시 실행"})
                .to_string(),
            1,
        );
    }
    let auto_update = crate::auto_update::mode_for(args, flag(args, "--launch-nonce").is_some());
    let state = ServerState::new(identity.clone(), launch);
    match claim(&root, &identity) {
        Ok(ClaimOutcome::Claimed {
            listener,
            paths,
            token,
            connect_addr,
            // 자리(Windows 는 lock 파일 핸들)는 이 갈래가 끝날 때(= accept_loop 가 끝날 때)까지 쥔다.
            guard: _claim_guard,
        }) => {
            // 모델 중계(R1a) — 자리를 쥔 오퍼레이터만, 환경 값으로 켠 때만 포트를 연다. 기본은 서버가 청할 때만이고 그 전에는 아무것도 열지 않는다.
            // 그 앞에서 열린 파일 한도를 올린다(내리지는 않는다).
            crate::open_files::raise_and_log();
            crate::model_relay::start_process_if_enabled();
            // 자동 업데이트(묶음) — 방금 바꾼 판이 뜨자마자 죽기를 되풀이하면 일을 시작하기 전에 이전 판으로 되돌리고 끝낸다.
            // 자리를 쥔 뒤에만 센다: 이미 도는 오퍼레이터 옆에서 뜬 `serve`(occupied 로 곧 끝난다)는 「시작」이 아니고,
            // 업데이트 상태 파일도 바이너리도 건드리지 않는다. 되돌렸으면 자리를 놓고(듣는 소켓을 닫는다) 끝낸다 —
            // 남은 소켓 이름은 다음에 뜨는 프로세스가 잔해로 치운다.
            #[cfg(unix)]
            if crate::auto_update::rolled_back_on_start(auto_update, &root, &|line| {
                eprintln!("{line}")
            }) {
                drop(listener);
                return (String::new(), 1);
            }
            state.set_token(token);
            // 러너 장부(s21c-2b-2) — 자리는 `<appDataDir>/operator/runners-v1.json`. Rust 의 appDataDir 은 커뮤니티 뿌리다
            // (TS `appDataDirFromSocket` = 소켓 두 단계 위 = 같은 폴더). 소켓을 쥔 뒤에 건다 — writer 는 이 오퍼레이터 하나다.
            state.runners.set_ledger(crate::runners::LedgerBinding {
                writer: crate::runner_ledger::RunnerLedgerWriter::new(
                    std::path::PathBuf::from(&root),
                    Box::new(|line: &str| eprintln!("{line}")),
                ),
                nonce: identity.launch_nonce.clone(),
                // 러너 세대 — 띄운 쪽이 준 판, 없으면(묶음) 구운 판. 아래 고아 채택이 같은 값으로 견준다.
                app_version: runner_generation(flag(args, "--app-version")),
            });
            // 러너 로그(s21c-2c-2a) — `<appDataDir>/operator/runner-<agentId>.log`. 장부와 같은 뿌리다.
            state.runners.set_log_dir(std::path::PathBuf::from(&root));
            state.set_local_agents(LocalAgents::new(&root, base_url));
            // 지금 안 쓰는 하네스를 여는 플래그 — 앱이 읽는 하네스 목록과 계정 풀 배선이 본다. 서버 링크도 같은 규칙으로 읽는다.
            state.set_extra_harnesses(
                crate::switches::Switches::read(
                    |k| std::env::var(k).ok(),
                    LocalAgents::new(&root, base_url)
                        .read_config()
                        .ok()
                        .as_ref(),
                )
                .extra_harnesses
                .on,
            );
            state.set_local_mcp(LocalMcp::new(
                &root,
                Some(claude_config_path(
                    std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
                    &home,
                )),
            ));
            // claude 계정 풀(s21c3a). `pools.json` 자리를 못 정하면(커뮤니티 모드인데 뿌리 env 가 틀림) 배선하지 않는다 —
            // 그때 `claude*` 요청은 TS 와 같은 `no-such-runner` 로 거절된다.
            let accounts_root =
                crate::claude_accounts::claude_accounts_root(|k| std::env::var(k).ok(), &home);
            match crate::claude_accounts::pools_file_path(&accounts_root, |k| std::env::var(k).ok())
            {
                Ok(pools_path) => {
                    let accounts =
                        crate::claude_accounts::ClaudeAccounts::new(accounts_root, pools_path);
                    // 기동 때 한 번 `order` 를 디스크와 맞춘다(TS run.ts). 실패해도 기동을 막지 않는다. 이름만 적는다.
                    if let Ok((added, removed)) = accounts.reconcile_order()
                        && (!added.is_empty() || !removed.is_empty())
                    {
                        let or_none = |v: &[String]| {
                            if v.is_empty() {
                                "없음".to_string()
                            } else {
                                v.join(", ")
                            }
                        };
                        eprintln!(
                            "claude 계정 순서 맞춤: 더함 {} · 뺌 {}",
                            or_none(&added),
                            or_none(&removed)
                        );
                    }
                    // 로그인(s21c3b) — 상태는 계정 풀과 같은 디스크 판정(정체 + 자격 존재)이다.
                    state.set_claude_logins(crate::claude_login::ClaudeLogins::new(
                        accounts.root().to_path_buf(),
                        accounts.pools_path().to_path_buf(),
                        Box::new(crate::claude_login::os_spawn_login),
                        std::sync::Arc::new(|dir: &std::path::Path| {
                            crate::claude_accounts::account_status_from_disk(
                                dir,
                                &crate::claude_accounts::os_has_keychain,
                            )
                        }),
                        crate::claude_login::LOGIN_KILL_GRACE,
                    ));
                    state.set_claude_accounts(accounts);
                }
                Err(e) => eprintln!("claude 계정 풀을 배선하지 않는다: {e}"),
            }
            // codex 계정(s21c3c). `active.json` 자리를 못 정하면(커뮤니티 모드인데 뿌리 env 가 틀림) 배선하지 않는다 —
            // 그때 `codex*` 요청은 TS 와 같은 `no-such-runner` 로 거절된다.
            let codex_root =
                crate::codex_accounts::codex_accounts_root(|k| std::env::var(k).ok(), &home);
            // H11a — 옛 평평한 codex 계정을 `default` 풀로 옮긴다(여러 번 불러도 같다). 이름·경로는 로그에 싣지 않는다.
            match harkroom_accounts::migrate_legacy_layout(
                harkroom_accounts::AccountHarness::Codex,
                |k| std::env::var(k).ok(),
                std::path::Path::new(&home),
            ) {
                Ok(harkroom_accounts::MigrateOutcome::Migrated { accounts }) => {
                    eprintln!("codex 계정 {accounts}개를 default 풀로 옮겼다")
                }
                Ok(_) => {}
                Err(e) => eprintln!("codex 계정을 default 풀로 옮기지 못했다(옛 꼴로 둔다): {e}"),
            }
            match crate::codex_accounts::active_file_path(&codex_root, |k| std::env::var(k).ok()) {
                Ok(active_path) => {
                    // H11b — 화면의 풀 단위 요청(`accounts*{harness:codex}`)은 진짜 뿌리 위 풀 포트로 간다.
                    match harkroom_accounts::pools_file_path(
                        harkroom_accounts::AccountHarness::Codex,
                        &codex_root,
                        |k| std::env::var(k).ok(),
                    ) {
                        Ok(pools_path) => state.set_codex_pools(
                            crate::claude_accounts::ClaudeAccounts::pooled(
                                codex_root.clone(),
                                pools_path,
                                Box::new(crate::codex_accounts::status_from_disk),
                            )
                            .with_first_write_seed({
                                let home = home.clone();
                                Box::new(move || {
                                    harkroom_accounts::legacy_default_pool_seed(
                                        harkroom_accounts::AccountHarness::Codex,
                                        |k| std::env::var(k).ok(),
                                        std::path::Path::new(&home),
                                    )
                                })
                            }),
                        ),
                        Err(e) => eprintln!("codex 계정 풀을 배선하지 않는다: {e}"),
                    }
                    // 옮긴 뒤면 옛 codex 요청(목록·로그인·삭제)은 `default` 풀 폴더를 다룬다. `active.json` 은 뿌리에 그대로 둔다.
                    let codex_root = harkroom_accounts::legacy_store_dir(
                        harkroom_accounts::AccountHarness::Codex,
                        &codex_root,
                        |k| std::env::var(k).ok(),
                    );
                    state.set_codex_logins(crate::codex_login::CodexLogins::new(
                        codex_root.clone(),
                        Box::new(crate::codex_login::os_spawn_login),
                        std::sync::Arc::new(crate::codex_accounts::status_from_disk),
                        crate::codex_login::LOGIN_KILL_GRACE,
                    ));
                    state.set_codex_accounts(crate::codex_accounts::CodexAccounts::new(
                        codex_root,
                        crate::codex_accounts::system_codex_home(|k| std::env::var(k).ok(), &home),
                        active_path,
                    ))
                }
                Err(e) => eprintln!("codex 계정을 배선하지 않는다: {e}"),
            }
            // H11c — 등록부의 나머지 하네스(opencode·kilo·pi·omp) 풀. 옛 꼴이 없으니 옮기기도 없다. 자리를 못 정하면 그 하네스만 뺀다.
            let extra_on = state.extra_harnesses();
            state.set_grok_install(crate::grok_install::GrokInstall::new(
                std::path::PathBuf::from(&home),
                Box::new(|| {
                    crate::hello::read_login_path(
                        std::env::var("SHELL").ok().as_deref(),
                        std::time::Duration::from_secs(5),
                    )
                }),
            ));
            state.set_harness_pools(
                harkroom_accounts::AccountHarness::ALL
                    .into_iter()
                    .filter(|h| harkroom_accounts::harness_open(h.spec().runner_id, extra_on))
                    .filter(|h| {
                        !matches!(
                            h,
                            harkroom_accounts::AccountHarness::Claude
                                | harkroom_accounts::AccountHarness::Codex
                        )
                    })
                    .filter_map(|h| {
                        let get = |k: &str| std::env::var(k).ok();
                        let root =
                            harkroom_accounts::accounts_root(h, get, std::path::Path::new(&home));
                        match harkroom_accounts::pools_file_path(h, &root, get) {
                            Ok(pools_path) => Some((
                                h,
                                crate::claude_accounts::ClaudeAccounts::pooled(
                                    root,
                                    pools_path,
                                    Box::new(move |dir| {
                                        let logged_in =
                                            harkroom_accounts::account_logged_in(h, dir);
                                        // 흔적을 파일로 못 보는 하네스(omp)는 폴더만 있어도 로그인으로 센다(서버 판정 그대로).
                                        // 화면이 「로그인됨」이라 말하지 않게 「모름」 표지를 같이 싣는다(designer #3122 ①).
                                        if matches!(
                                            h.spec().logged_in,
                                            harkroom_accounts::LoggedInMarker::Unknown
                                        ) {
                                            json!({ "loggedIn": logged_in, "marker": "unknown" })
                                        } else {
                                            json!({ "loggedIn": logged_in })
                                        }
                                    }),
                                ),
                            )),
                            Err(e) => {
                                eprintln!("{} 계정 풀을 배선하지 않는다: {e}", h.as_str());
                                None
                            }
                        }
                    })
                    .collect(),
            );
            // 공급자 사용률(s21c3d-3) — 화면 요청과 폴러가 claude 캐시 하나를 함께 쓴다(TS `measureUsage`).
            let meters = crate::usage_meter::UsageMeters::system();
            let poller = start_usage_poller(&meters, &home);
            let signed_in_poller = poller.clone();
            let link_poller = poller.clone();
            state.set_usage_meters(
                meters,
                // TS `void usagePoller?.forget(dir)` — 한 회차(CLI 45초까지)를 로그인 스레드가 기다리지 않게 따로 돈다.
                Some(Box::new(move |dir: &std::path::Path| {
                    if let Some(p) = signed_in_poller.clone() {
                        let dir = dir.to_path_buf();
                        std::thread::spawn(move || p.forget(&dir));
                    }
                })),
            );
            state.set_local_merge(LocalMerge::new(
                LocalAgents::new(&root, base_url),
                default_gh_path(),
                home.clone(),
            ));
            // 서버 링크 — 토큰이 있으면 지금 띄우고, 없으면(등록 전) `operatorRegister` 가 claim 한 뒤 띄운다(s9, TS `startOne`).
            // 한 프로세스에 링크는 하나다 — 이미 떠 있으면 다시 띄우지 않는다.
            let link_slot: std::sync::Arc<std::sync::Mutex<Option<LinkHandle>>> =
                std::sync::Arc::default();
            let attach = {
                let slot = std::sync::Arc::clone(&link_slot);
                let weak = std::sync::Arc::downgrade(&state);
                let (root, base_url, home) = (root.clone(), base_url.to_string(), home.clone());
                let app_version = flag(args, "--app-version").map(str::to_string);
                // 앱만 `--launch-nonce` 를 준다(daemon_client.rs) — Claude in Chrome 판정의 첫 조건(s9 G6, TS run.ts appLaunched).
                let app_launched = flag(args, "--launch-nonce").is_some();
                // 기기 표지(H1) — 띄운 쪽이 채널을 알려 줄 때만 hello 에 싣는다.
                // 스스로 판을 올리는 묶음은 띄운 쪽이 없어도 제 채널을 싣는다.
                let update_channel =
                    flag(args, "--update-channel")
                        .map(str::to_string)
                        .or_else(|| {
                            (auto_update == crate::auto_update::Mode::On)
                                .then(|| crate::auto_update::CHANNEL.to_string())
                        });
                // 러너·하네스가 붙을 주소 — Windows 는 소켓 경로가 아니라 커뮤니티 뿌리다(접속마다 이름 파일을 다시 읽는다).
                let socket_path = connect_addr.clone();
                move || {
                    let Some(state) = weak.upgrade() else { return };
                    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_some() {
                        return;
                    }
                    *slot = spawn_server_link(
                        state,
                        LocalAgents::new(&root, &base_url),
                        base_url.clone(),
                        home.clone(),
                        app_version.clone(),
                        std::path::Path::new(&root),
                        socket_path.clone(),
                        app_launched,
                        update_channel.clone(),
                        link_poller.clone(),
                    );
                }
            };
            attach();
            let renew_cfg = LocalAgents::new(&root, base_url);
            state.set_link_control(crate::socket::LinkControl {
                is_up: {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move || slot.lock().map(|s| s.is_some()).unwrap_or(true))
                },
                attach: Box::new(attach),
                // 다시 등록 — `register` 가 방금 쓴 토큰 파일을 읽어 도는 링크에 넣는다(값을 요청 길로 들고 다니지 않는다).
                renew: {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move || {
                        let slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                        match (slot.as_ref(), renew_cfg.operator_token()) {
                            (Some(h), Some(t)) => {
                                h.renew(&t);
                                true
                            }
                            _ => false,
                        }
                    })
                },
                // 링크 상태(안 A) — 링크가 없으면(등록 전) null.
                link_state: {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move || {
                        let slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                        slot.as_ref().map(|h| h.state.snapshot().to_json())
                    })
                },
                retry_now: {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move || {
                        let slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                        slot.as_ref().map(|h| h.link.retry_now()).unwrap_or(false)
                    })
                },
                // 앱의 [다시 연결](읽기 전용 gate 창) — 서버가 러너 caps 를 잃었을 때 announce 를 다시 낸다.
                // 서버의 announce 처리는 덮어쓰기라 몇 번 불러도 같다. 링크가 없으면(등록 전) false.
                resync_runners: {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move || {
                        let slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                        slot.as_ref().map(|h| h.mux.resync()).is_some()
                    })
                },
            });
            println!(
                "{}",
                json!({"ok": true, "listening": paths.socket_path, "root": root, "pid": identity.pid})
            );
            // 턴 칸 표를 기동 때 만든다 — 계산하는 상한이면 기기 공용 장부에 내 줄이 바로 선다(S3). 첫 턴을 기다리면
            // 그 사이 다른 오퍼레이터가 이 오퍼레이터를 모르고 잰다.
            drop(crate::turn_slots::TurnSlots::process());
            // 소켓을 쥔 뒤에 띄운다 — 자리를 못 잡은 프로세스(occupied)는 바이너리를 건드리지 않는다.
            #[cfg(unix)]
            crate::auto_update::spawn(
                auto_update,
                &root,
                Box::new(|| {
                    crate::turn_slots::TurnSlots::process()
                        .lock()
                        .map(|s| s.in_use())
                        .unwrap_or(0)
                }),
                Box::new(|line| eprintln!("{line}")),
                // 업데이트 단계(`upgrade.progress`)를 내는 길 — 링크가 없거나(등록 전) 끊겨 있으면 false 고, 루프가 쌓아 둔다.
                {
                    let slot = std::sync::Arc::clone(&link_slot);
                    Box::new(move |frame| {
                        slot.lock()
                            .ok()
                            .and_then(|s| s.as_ref().map(|h| h.link.send(frame)))
                            .unwrap_or(false)
                    })
                },
            );
            // 종료 길(W2a-3): accept 는 막혀 있는 호출이라 따로 돌리고, 이 갈래는 `shutdown` 요청(또는 accept 가 끝남)을
            // 기다린다. 받으면 진행 중인 로그인 자식을 거두고 돌아간다 — main 이 `process::exit` 로 남은 스레드(막힌
            // accept 포함)를 같이 끝낸다. 자리(lock 핸들)는 프로세스와 함께 놓인다.
            let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
            {
                let tx = std::sync::Mutex::new(stop_tx.clone());
                state.set_shutdown_hook(Box::new(move || {
                    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
                }));
            }
            {
                let st = std::sync::Arc::clone(&state);
                std::thread::spawn(move || {
                    accept_loop(st, listener);
                    let _ = stop_tx.send(());
                });
            }
            let _ = stop_rx.recv();
            eprintln!("오퍼레이터를 내린다 — 진행 중인 로그인을 거둔다");
            state.shutdown_logins();
            state.shutdown_codex_logins();
            if let Some(p) = &poller {
                p.stop();
            }
            (String::new(), 0)
        }
        Ok(ClaimOutcome::Occupied { paths }) => (
            json!({"ok": false, "occupied": paths.socket_path, "root": root}).to_string(),
            EXIT_OCCUPIED,
        ),
        Err(e) => (json!({"ok": false, "error": e.to_string()}).to_string(), 1),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 러너 풀 그림자 장부 — 프로세스 하나에 하나(턴 칸이 프로세스 하나에 하나라서). 스위치가 꺼져 있으면 `None` 이고 칸 통지도 걸지 않는다.
fn lock_claims(
    c: &std::sync::Mutex<crate::work_claims::WorkClaims>,
) -> std::sync::MutexGuard<'_, crate::work_claims::WorkClaims> {
    c.lock().unwrap_or_else(|p| p.into_inner())
}

fn pool_shadow_if_on() -> Option<std::sync::Arc<std::sync::Mutex<crate::runner_pool::PoolShadow>>> {
    type Shared = std::sync::Arc<std::sync::Mutex<crate::runner_pool::PoolShadow>>;
    static POOL: std::sync::OnceLock<Option<Shared>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let mode = crate::runner_pool::mode(
            std::env::var(crate::runner_pool::RUNNER_POOL_ENV)
                .ok()
                .as_deref(),
        );
        if mode != crate::runner_pool::PoolMode::Shadow {
            return None;
        }
        let pool: Shared = Default::default();
        let seen = std::sync::Arc::clone(&pool);
        // 칸 통지는 칸 잠금을 쥔 채 불린다 — 거기서는 채널에 넣기만 하고, 장부 잠금·로그는 이 스레드가 잠금 밖에서 한다.
        let (tx, rx) = std::sync::mpsc::channel::<(String, usize)>();
        let spawned = std::thread::Builder::new()
            .name("runner-pool".into())
            .spawn(move || {
                for (runner, held) in rx {
                    let now = now_ms();
                    let line = {
                        let mut p = seen.lock().unwrap_or_else(|p| p.into_inner());
                        p.on_slots(&runner, held, now);
                        p.summary_if_due(now)
                    };
                    if let Some(line) = line {
                        eprintln!("러너 풀(그림자): {line}");
                    }
                }
            });
        if spawned.is_err() {
            eprintln!("러너 풀 그림자: 장부 스레드를 띄우지 못했다 — 켜지 않는다");
            return None;
        }
        crate::turn_slots::TurnSlots::process()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .set_observer(Box::new(move |runner, held| {
                let _ = tx.send((runner.to_string(), held));
            }));
        eprintln!(
            "러너 풀 그림자 켜짐({}=shadow) — 세기만 하고 러너는 그대로 상주한다",
            crate::runner_pool::RUNNER_POOL_ENV
        );
        Some(pool)
    })
    .clone()
}

/// 서버 링크 스레드(s21a-2) — 이 커뮤니티의 토큰이 있으면 `wss://…/operator` 로 붙어 hello 를 올리고, 끊기면 backoff 로 다시 붙는다.
/// 토큰이 없으면(등록 전) 띄우지 않는다 — `operatorRegister`(s9)가 claim 한 뒤 다시 부른다.
/// 러너로 가는 프레임은 릴레이 다중화기로 넘기고(s21b-2), 나머지는 종류만 stderr 에 적는다(assign·unassign 처리는 s21c).
/// 러너 링크도 여기서 배선한다 — 토큰이 없으면 러너 요청을 넘길 곳이 없으므로 러너 hello 는 앱 hello 로 검사돼 거절된다.
/// 하네스 능력은 hello 마다 새로 잰다 — 사람이 그 사이 claude 를 설치·로그인했을 수 있다(TS community.ts).
/// 사용량 폴러(TS run.ts `createClaudeUsagePoller` — 커뮤니티 서버에 붙은 오퍼레이터만). 이 오퍼레이터는 늘 커뮤니티에 붙는다.
/// 계정 뿌리·`pools.json` 자리를 못 정하면 띄우지 않는다. 커뮤니티마다 프로세스 모드면 `usage.json` 을 여럿이 함께 쓴다.
fn start_usage_poller(
    meters: &crate::usage_meter::UsageMeters,
    home: &str,
) -> Option<crate::claude_usage_poller::ClaudeUsagePoller> {
    use crate::claude_usage_poller::{ClaudeUsagePoller, PollerOpts, read_sign_in};
    let env = |k: &str| std::env::var(k).ok();
    let root = crate::claude_accounts::claude_accounts_root(env, home);
    let pools_path = match crate::claude_accounts::pools_file_path(&root, env) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("사용량 폴러를 띄우지 않는다: {e}");
            return None;
        }
    };
    let m = meters.clone();
    let poller = ClaudeUsagePoller::new(PollerOpts {
        root,
        pools_path,
        measure: Box::new(move |dir, fresh| m.poller_measure(dir, fresh)),
        read_sign_in: Box::new(read_sign_in),
        now: Box::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as f64)
                .unwrap_or(0.0)
        }),
        log: Some(Box::new(|line: &str| eprintln!("{line}"))),
        shared_file: env("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() == Some("1"),
    });
    match poller.start() {
        Ok(_) => Some(poller),
        Err(e) => {
            eprintln!("사용량 폴러 기동 실패: {e}");
            None
        }
    }
}

/// 러너 세대(장부의 `spawnedByAppVersion`·고아 채택의 판 대조)에 쓰는 이 오퍼레이터의 판 — hello 에 싣는 판과 같다.
/// 띄운 쪽이 준 판(`--app-version`, 데스크톱 앱)이 먼저고, 없으면 릴리스가 구운 판(묶음)이다. 묶음은 스스로 판을 올리는데,
/// 세대를 견주지 않으면 다시 뜰 때마다 앞 판이 띄운 러너를 그대로 이어받아 러너만 옛 코드로 남는다.
fn runner_generation(app_version: Option<&str>) -> Option<String> {
    crate::hello::shown_version(app_version, option_env!("HARKROOM_BUILD_VERSION"))
}

#[allow(clippy::too_many_arguments)] // 링크 하나를 세우는 재료 — 묶음 구조체를 만들 만큼 부르는 곳이 많지 않다(한 곳).
pub fn spawn_server_link(
    state: std::sync::Arc<ServerState>,
    local: LocalAgents,
    base_url: String,
    home: String,
    version: Option<String>,
    root: &std::path::Path,
    socket_path: String,
    app_launched: bool,
    update_channel: Option<String>,
    usage_poller: Option<crate::claude_usage_poller::ClaudeUsagePoller>,
) -> Option<LinkHandle> {
    use crate::harnesses::detect_harnesses;
    use crate::hello::{announce_of, capabilities, read_login_path};
    // 서버에 알리는 판(hello·러너 `AGENT_VERSION`). 묶음은 `--app-version` 없이 뜨므로 구운 판으로 물러선다.
    // 러너 세대 판정(adopt·장부)도 같은 값으로 한다(`runner_generation`) — 묶음이 판을 올리면 앞 판이 띄운 러너를
    // 이어받지 않고 회수한 뒤 새 판으로 다시 띄운다. 구운 판도 없는 개발 빌드만 세대 판정을 하지 않는다.
    let shown_version =
        crate::hello::shown_version(version.as_deref(), option_env!("HARKROOM_BUILD_VERSION"));
    use crate::server_link::{ServerLink, ServerLinkOptions, SystemClock};
    use crate::ws_dialer::WsDialer;
    use harkroom_proto::p2::OperatorToServerFrame;
    use std::path::Path;
    use std::time::Duration;

    let secrets_root = root.join("turn-secrets");
    let operator_dir = root.join("operator");
    let Some(token) = local
        .operator_token()
        .map(crate::op_token::SharedToken::new)
    else {
        eprintln!(
            "서버 링크를 띄우지 않는다 — 이 커뮤니티의 오퍼레이터 토큰이 없다(등록 전): {base_url}"
        );
        return None;
    };
    let shell = std::env::var("SHELL").ok();
    let login_path = read_login_path(shell.as_deref(), Duration::from_secs(5));
    if login_path.is_none() {
        eprintln!("로그인 셸 PATH 를 못 읽었다 — 러너가 하네스를 못 찾을 수 있다");
    }
    // 켜는 값(EE2) — env 가 있으면 env, 없으면 이 커뮤니티 `operator.json`. 뜰 때 한 번 읽고 러너에도 이 값을 넘긴다.
    let switches = crate::switches::Switches::read(
        |k| std::env::var(k).ok(),
        local.read_config().ok().as_ref(),
    );
    eprintln!("{}", switches.log_line());
    let extra_on = switches.extra_harnesses.on;
    let pool_default = crate::switches::PoolDefault::new(
        switches.pool_default,
        crate::switches::POOL_DEFAULT_BUILT_IN,
    );
    // 머지·`pr.status` 가 쓸 몫(caps 클로저가 local·home 을 가져가기 전에 떼어 둔다).
    let merge_cfg = local.clone();
    // 배정 조정기가 쓸 몫(s21c-1b-2b) — 같은 이유로 먼저 떼어 둔다.
    let assign_cfg = local.clone();
    let assign_cfg_adopt = local.clone();
    // API 키 연결(op-lane)이 쓸 몫 — lane 설정은 부를 때마다 이것으로 operator.json 을 다시 읽는다.
    let lane_cfg = local.clone();
    let assign_login_path = login_path.clone();
    let secrets_dir = secrets_root.to_string_lossy().into_owned();
    let merge_home = home.clone();
    // hello 의 계정 풀 이름(CR4)이 쓸 몫 — 붙을 때마다 기기 설정을 다시 읽는다.
    let pools_home = home.clone();
    // gh 계정 보고(D1)가 쓸 몫 — 로컬 에이전트 유무·`merge` 설정·gh 로그인(이름뿐).
    let gh_cfg = local.clone();
    let gh_home = home.clone();
    let gh_ledger = std::sync::Arc::new(crate::gh_report::GhLedger::default());
    // 작업 폴더 청소가 쓸 몫(s21c5-4) — 같은 이유로 먼저 떼어 둔다.
    let cleanup_cfg = local.clone();
    let cleanup_home = home.clone();
    // PR 감시 폴러가 쓸 몫 — 같은 이유로 먼저 떼어 둔다(에이전트 목록은 tick 마다 operator.json 에서 다시 읽는다).
    let watch_cfg = local.clone();
    // 구독 사용량 올리기가 쓸 몫 — 이 기기의 스위치(`usageUpload`)를 매번 다시 읽는다.
    let usage_cfg = local.clone();
    // 하네스가 받는 모델 목록(G5, TS communities.ts `models`) — 기동 뒤 한 번 재고 그 뒤로는 이 값을 싣는다.
    let models_login_path = login_path.clone();
    let models_home = home.clone();
    let models: std::sync::Arc<std::sync::RwLock<serde_json::Map<String, serde_json::Value>>> =
        std::sync::Arc::default();
    let caps_models = std::sync::Arc::clone(&models);
    // 능력(`{agentIds, harnesses}`)은 hello 와 설정 변경 알림이 같이 쓴다 — 매번 새로 잰다.
    let caps: std::sync::Arc<dyn Fn() -> serde_json::Value + Send + Sync> =
        std::sync::Arc::new(move || {
            let harnesses = detect_harnesses(
                login_path.as_deref(),
                &|k| std::env::var(k).ok(),
                Path::new(&home),
                &|p| p.exists(),
                &|p| std::fs::read(p).ok(),
            );
            let harnesses = crate::harnesses::only_open(harnesses, extra_on);
            let models = caps_models.read().map(|m| m.clone()).unwrap_or_default();
            capabilities(
                &local.agent_ids(),
                crate::harness_models::with_models(harnesses, &models),
            )
        });
    let link = ServerLink::new();
    // 모델 목록은 하네스를 **실행해** 묻는다(codex 는 카탈로그를 네트워크로 받는다) — 기동을 붙잡지 않는다.
    // hello 는 목록 없이 먼저 나가고, 다 재면 `capabilities` 를 다시 낸다(끊겨 있으면 다음 hello 가 싣는다).
    // 하네스 업데이트는 오퍼레이터 재시작과 같이 오므로 기동 때 한 번만 잰다(TS 와 같다).
    {
        let link = link.clone();
        let caps = caps.clone();
        std::thread::spawn(move || {
            let detected = detect_harnesses(
                models_login_path.as_deref(),
                &|k| std::env::var(k).ok(),
                Path::new(&models_home),
                &|p| p.exists(),
                &|p| std::fs::read(p).ok(),
            );
            let detected = crate::harnesses::only_open(detected, extra_on);
            let measured = crate::harness_models::measure(
                &detected,
                models_login_path.as_deref(),
                Path::new(&models_home),
                &|bin, args, path| {
                    crate::harness_models::system_exec(
                        bin,
                        args,
                        path,
                        crate::harness_models::LIST_TIMEOUT,
                    )
                },
            );
            let summary: Vec<String> = measured
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_array().map_or(0, Vec::len)))
                .collect();
            eprintln!(
                "하네스 모델: {}",
                if summary.is_empty() {
                    "없음".to_string()
                } else {
                    summary.join(", ")
                }
            );
            if let Ok(mut m) = models.write() {
                *m = measured;
            }
            let _ = link.send(&OperatorToServerFrame::Capabilities {
                capabilities: caps(),
            });
        });
    }
    let owner = std::sync::Arc::new(crate::community::OwnerCell::default());
    // TS `community.setAgents` — 붙어 있으면 `capabilities` 를 다시 낸다. 끊겨 있으면 다음 hello 가 새 표를 싣는다(send 의 false 는 실패가 아니다).
    // 배정된 에이전트의 로컬 설정을 조정기에 넘기는 자리 — 조정기는 아래에서 서므로 나중에 채운다.
    let on_locals: std::sync::Arc<std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    {
        let link = link.clone();
        let caps = caps.clone();
        let on_locals = std::sync::Arc::clone(&on_locals);
        state.set_on_agents_changed(Box::new(move || {
            // 다음 spawn 이 새 env 를 쓰고, API 키 연결이 바뀌었으면 러너가 다시 뜬다(TS setAgents C1).
            if let Some(f) = on_locals.get() {
                f();
            }
            let _ = link.send(&OperatorToServerFrame::Capabilities {
                capabilities: caps(),
            });
        }));
    }
    // 머지·`pr.status` 의 gh 계정은 이 커뮤니티 `operator.json` 의 `merge`(TS run.ts `ghUserFor`). 부를 때마다 다시 읽는다.
    // PR 감시 폴러도 같은 한 벌을 쓴다(TS run.ts 의 `prFirstSeen` 공유).
    // gh 계정 보고 장부는 머지 길만 채운다(TS `noteGhUse`) — 폴러는 `pr_status` 만 쓰므로 장부에 닿지 않는다.
    let merge_handlers = {
        let cfg = merge_cfg;
        let mut h = crate::bridge::MergeHandlers::system(
            crate::local_merge::default_gh_path(),
            merge_home,
            std::sync::Arc::new(move |repo: &str| {
                let c = cfg.read_config().ok()?;
                crate::local_merge::pick_merge_gh_user(c.get("merge"), repo)
            }),
        );
        h.gh_ledger = std::sync::Arc::clone(&gh_ledger);
        h
    };
    // 러너 링크·다중화기·서버 전달(s21b-2). 러너 요청은 이 커뮤니티의 오퍼레이터 토큰으로 서버에 넘긴다.
    // 서버 요청이 가는 길 — 직접 길(iroh)이 있으면 그리로, 없으면 https. 등록하지 않은 기기는 https 뿐이다.
    let to_server: std::sync::Arc<dyn crate::forward::Transport> = {
        let https: std::sync::Arc<dyn crate::forward::Transport> =
            std::sync::Arc::new(crate::forward::UreqTransport::default());
        let direct = crate::direct_link::DirectLink::start(crate::direct_link::Settings {
            base_url: base_url.clone(),
            root: root.to_path_buf(),
            token: token.clone(),
            https: https.clone(),
            // 앱이 띄운 맥 오퍼레이터만 앱 입구를 연다.
            announce: (app_launched && cfg!(target_os = "macos")).then(|| {
                use harkroom_direct::entry::Entry;
                let (weak, base) = (std::sync::Arc::downgrade(&state), base_url.clone());
                std::sync::Arc::new(move |entry: &std::sync::Arc<Entry>, up: bool| {
                    if let Some(st) = weak.upgrade() {
                        st.set_local_access(&base, entry, up);
                    }
                }) as harkroom_direct::entry::Announce
            }),
        });
        std::sync::Arc::new(crate::direct_link::DirectTransport::new(
            direct, https, &base_url,
        ))
    };
    let bridge = crate::bridge::build_bridge(
        std::sync::Arc::new(link.clone()),
        to_server.clone(),
        base_url.clone(),
        token.clone(),
        crate::turn_keys::TurnKeyLedger::process(),
        crate::turn_slots::TurnSlots::process(),
        {
            // 기동 쓸기(TS `sweepAll`) — 앞 오퍼레이터가 남긴 마운트 폴더는 이 프로세스가 모르는 임대다.
            let r = crate::turn_secrets::SecretsRoot { root: secrets_root };
            let n = r.sweep_all();
            if n > 0 {
                eprintln!("turn-secrets: 기동 쓸기 {n}개");
            }
            Some(r)
        },
        Some(merge_handlers.clone()),
    );
    // PR 감시 폴러(위임 재설계 P5, TS run.ts `createPrWatchPoller(...).start()`) — `pr.status` 와 같은 gh 길·같은 「처음 본 시각」.
    // 서버 스위치가 꺼지면 due 가 비어 gh 를 부르지 않는다. 프로세스와 함께 산다(TS 처럼 멈추지 않는다).
    // 링크 세대 — due 403 을 받은 에이전트는 다음 hello 나 배정(`Assign`)까지 건너뛴다(링크가 다시 붙거나 배정이 오면 다시 묻는다).
    // 폴러 자체는 아래 배정 조정기(`frames`)가 선 뒤에 띄운다.
    let hello_gen = crate::pr_watch_poller::HelloGeneration::default();
    state.set_runner_link(std::sync::Arc::clone(&bridge.runner_link));
    // 앱의 `terminal*` 요청이 같은 허브를 쓴다(s21c-4).
    state.set_local_terminal(std::sync::Arc::clone(&bridge.hub));
    // 작업 폴더 청소(s21c5-4, TS run.ts 377·767). 주인 장부는 relay 가로채기 자리에, 서비스는 앱 소켓에 건다. 기동 1분 뒤·1시간마다 돈다.
    state.set_workspace_cleanup(crate::workspace_cleanup::wire::wire(
        crate::workspace_cleanup::wire::WireInputs {
            config: cleanup_cfg,
            app_data: root.to_path_buf(),
            home: cleanup_home,
            base_url: base_url.clone(),
            token: token.clone(),
            runner_link: std::sync::Arc::clone(&bridge.runner_link),
            owners_slot: std::sync::Arc::clone(&bridge.cleanup_owners),
        },
    ));
    let bridge_link_adopt = std::sync::Arc::clone(&bridge.runner_link);
    // 회수 중 세대(s21c-2c-2b): 러너의 「인박스를 놓았다」는 러너 표로, 앞 세대가 다 물러나면 지금 세대에 보류 풀기를 알린다.
    {
        let runners = std::sync::Arc::clone(&state.runners);
        let _ = bridge
            .poll_stopped
            .set(Box::new(move |agent, runner, holding, done| {
                runners.note_poll_stopped(agent, runner, holding, done);
            }));
        let link = std::sync::Arc::clone(&bridge.runner_link);
        state
            .runners
            .set_release_handover(Box::new(move |agent, runner| {
                if link.send(runner, &serde_json::json!({ "type": "handover.released" })) {
                    eprintln!("이관 보류 풀기: agent={agent} runner={runner}");
                }
            }));
        // Windows 에는 SIGTERM 이 없다 — 러너 회수의 「물러나라」를 그 러너 자신의 링크로 보낸다(W3a-2). 유닉스는 쓰지 않는다.
        let link = std::sync::Arc::clone(&bridge.runner_link);
        state.runners.set_request_shutdown(Box::new(move |runner| {
            link.send(runner, &serde_json::json!({ "type": "runner.shutdown" }))
        }));
    }
    // 로컬 터미널 허브(s21c-4) — 서버의 `local.view`·`local.writer` 를 여기서 걸러 넣는다.
    let local_hub = std::sync::Arc::clone(&bridge.hub);
    let local_link = std::sync::Arc::clone(&bridge.runner_link);
    let mux = bridge.mux;
    // 앱의 [다시 연결](읽기 전용 gate 창)이 `relayResync` 로 부른다 — 링크 손잡이가 쥔다.
    let handle_mux = std::sync::Arc::clone(&mux);
    // 배정 조정기(s21c-1b-2b, TS communities.ts runnerDeps·community.ts onFrame).
    let frames = {
        use crate::assignments::{AssignmentOptions, AssignmentReconciler};
        use crate::community::{AssignmentFrames, SystemDeps};
        let mcp = state.local_mcp();
        let started_link = link.clone();
        let started_mux = std::sync::Arc::clone(&mux);
        let oauth = mcp.map_or_else(
            || {
                std::sync::Arc::new(crate::mcp_oauth::McpOAuth::new(
                    operator_dir.join("secrets").join("mcp-oauth.json"),
                ))
            },
            |m| m.oauth(),
        );
        // 갱신이 돌기 전에 단다 — 서버로 옮긴 도구인지 듣기 전에는 갱신하지 않는다.
        let login_gate = std::sync::Arc::new(crate::mcp_login_move::Gate::default());
        login_gate.attach(&oauth);
        let move_oauth = std::sync::Arc::clone(&oauth);
        crate::mcp_token_push::start(std::sync::Arc::clone(&oauth), operator_dir.join("mcp"));
        let reject_oauth = std::sync::Arc::clone(&oauth);
        let server_managed = std::sync::Arc::new(crate::turn_mcp_tokens::ServerManaged::load(
            crate::turn_mcp_tokens::managed_path(&operator_dir),
        ));
        let turn_oauth = std::sync::Arc::clone(&oauth);
        let turn_managed = std::sync::Arc::clone(&server_managed);
        let turn_claude = mcp.and_then(|m| m.claude_config_path().map(Path::to_path_buf));
        let missing_mcp = crate::community::MissingMcp::default();
        let started_missing = std::sync::Arc::clone(&missing_mcp);
        let deps = SystemDeps {
            runners: std::sync::Arc::clone(&state.runners),
            link: std::sync::Arc::clone(&bridge.runner_link),
            local: assign_cfg.clone(),
            pool_default: pool_default.clone(),
            wake_turn: switches.wake_turn.on,
            extra_harnesses: switches.extra_harnesses.on,
            mcp_registry: operator_dir.join("mcp-servers.json"),
            claude_config: mcp.and_then(|m| m.claude_config_path().map(Path::to_path_buf)),
            oauth,
            server_managed,
            missing_mcp: std::sync::Arc::clone(&missing_mcp),
            mcp_dir: operator_dir.join("mcp"),
            // 셸 글(hook 명령·허용 규칙·지시문)에 들어간다 — Windows 드라이브 경로는 `/` 로(Git Bash 가 `\` 를 푼다).
            operator_bin: std::env::current_exe()
                .map(|p| harkroom_os::exe::shell_path(&p.to_string_lossy()))
                .unwrap_or_default(),
            // 러너 env 의 PATH 와 같은 규칙(`assignments`): 로그인 PATH 가 있으면 그것, 없으면 물려받는 이 프로세스의 PATH.
            harness_path: assign_login_path
                .clone()
                .filter(|p| !p.is_empty())
                .or_else(|| std::env::var("PATH").ok()),
            owner: std::sync::Arc::clone(&owner),
            on_started: Box::new(move |agent_id: &str, runner_id: &str| {
                let _ = started_link.send(&OperatorToServerFrame::RunnerStarted {
                    agent_id: agent_id.to_string(),
                    runner_id: runner_id.to_string(),
                    missing_mcp: started_missing
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(agent_id)
                        .cloned()
                        .unwrap_or_default(),
                });
                // 러너 링크의 첫 announce 가 started 를 앞질렀으면 서버가 버렸다 — caps 째로 한 번 더 낸다(relay_mux::reannounce).
                started_mux.reannounce(runner_id);
            }),
            combo_boot: std::sync::Arc::clone(&bridge.combo_boot),
            app_launched,
            // TS 는 `homedir()` — 러너 env·계정 풀 판정과 같은 이 프로세스의 HOME 으로 잰다.
            home: std::env::var("HOME").unwrap_or_default(),
        };
        let mut opts = AssignmentOptions::new(socket_path, deps.operator_bin.clone());
        opts.login_path = assign_login_path;
        opts.app_version = shown_version.clone();
        opts.turn_secrets_dir = Some(secrets_dir);
        let reconciler = AssignmentReconciler::new(std::sync::Arc::new(deps), opts);
        let send_link = link.clone();
        let frames = AssignmentFrames::start(
            reconciler,
            base_url.clone(),
            std::sync::Arc::new(move |f| send_link.send(&f)),
            Box::new(|| crate::runners::new_incarnation_id().unwrap_or_default()),
        );
        let names = std::sync::Arc::clone(&frames);
        let _ = bridge.mcp_rejected.set(crate::mcp_token_push::on_rejected(
            reject_oauth,
            operator_dir.join("mcp"),
            Box::new(move |agent_id: &str| names.mcp_names_of(agent_id)),
        ));
        let names = std::sync::Arc::clone(&frames);
        let turn_mcp = std::sync::Arc::new(crate::turn_mcp_tokens::TurnMcpTokens::new(
            turn_managed,
            Box::new(move |agent_id: &str| names.mcp_names_of(agent_id)),
            turn_oauth,
            operator_dir.join("mcp-servers.json"),
            turn_claude,
            operator_dir.join("mcp"),
        ));
        let _ = bridge.turn_mcp.set(std::sync::Arc::clone(&turn_mcp));
        crate::mcp_login_move::start(crate::mcp_login_move::Mover::new(
            login_gate,
            move_oauth,
            turn_mcp,
            crate::mcp_login_move::http(to_server.clone(), base_url.clone(), token.clone()),
            Box::new(crate::mcp_oauth::revoke_login),
        ));
        frames
    };
    // PR 감시 폴러는 배정이 선 뒤에 띄운다 — 서버가 이 오퍼레이터에 배정한 에이전트만 묻는다(로컬 설정에만 남은 칸은 403 만 받는다).
    crate::pr_watch_poller::PrWatchPoller {
        pr: merge_handlers.pr_status.clone(),
        http: crate::pr_watch_poller::agent_http(
            to_server.clone(),
            base_url.clone(),
            token.clone(),
        ),
        agent_ids: std::sync::Arc::new(move || watch_cfg.agent_ids()),
        assigned: {
            let frames = std::sync::Arc::clone(&frames);
            std::sync::Arc::new(move |agent_id: &str| frames.is_assigned(agent_id))
        },
        log: std::sync::Arc::new(|line: &str| eprintln!("{line}")),
        hello: hello_gen.clone(),
        denied: std::sync::Arc::default(),
        compared: std::sync::Arc::default(),
    }
    .start();
    let local_of = {
        let cfg = assign_cfg;
        // 적은 풀 기본값은 뜰 때 한 번 읽은 값이다 — 설정 변경 알림으로 로컬 칸을 다시 읽어도 그대로다. 안 적었으면 붙은 서버를 따른다.
        let pool_default = pool_default.clone();
        std::sync::Arc::new(move |agent_id: &str| {
            cfg.agent_entry(agent_id)
                .map(|e| crate::community::local_agent_of(&e, pool_default.on()))
        })
    };
    {
        let frames = std::sync::Arc::clone(&frames);
        let local_of = std::sync::Arc::clone(&local_of);
        let _ = on_locals.set(Box::new(move || frames.set_locals(&*local_of)));
    }
    // API 키 연결(op-lane, TS run.ts laneTurnGate·providerLaneMount) — 막기 판정은 조정기, lane 설정은 operator.json 에서 매번.
    {
        struct Lane {
            frames: std::sync::Arc<crate::community::AssignmentFrames>,
            cfg: LocalAgents,
        }
        impl crate::provider_lane_mount::LanePorts for Lane {
            fn mismatch(&self, runner_id: &str, agent_id: &str) -> bool {
                self.frames.lane_mismatch(runner_id, agent_id)
            }
            fn combo_gate(
                &self,
                runner_id: &str,
                agent_id: &str,
                want: &crate::assignments::ComboWant,
            ) -> bool {
                self.frames.combo_gate(runner_id, agent_id, want)
            }
            fn pool_known(&self, agent_id: &str, harness: Option<&str>, name: &str) -> bool {
                self.frames.pool_known_in(agent_id, harness, name)
            }
            fn note_mode(&self, runner_id: &str, on: bool) {
                self.frames.note_runner_lane(runner_id, on);
            }
            fn lane_of(&self, agent_id: &str) -> Option<crate::local_agents::ProviderLane> {
                self.cfg
                    .agent_entry(agent_id)?
                    .get("providerLane")
                    .and_then(crate::local_agents::read_provider_lane_config)
            }
            fn model_reachable(&self, base_url: &str, env: &[(String, String)]) -> bool {
                crate::model_reach::reachable(base_url, env)
            }
        }
        let _ = bridge.lane.set(std::sync::Arc::new(Lane {
            frames: std::sync::Arc::clone(&frames),
            cfg: lane_cfg,
        }));
    }
    // I2b — 잡기 장부. 깨움 때만 잡고 옆에 적는다(러너 빌림·순서 판정에 쓰지 않는다).
    let work_claims = std::sync::Arc::new(std::sync::Mutex::new(
        crate::work_claims::WorkClaims::default(),
    ));
    // I2d — 러너 링크 쪽에도 건다(턴 칸 답에 쥔 줄의 작업 id 를 싣는다). 좁히지 않은 잡기는 스위치(`HARKROOM_WORK_PULL=on`
    // 또는 `operator.json` 의 `workPull`, 기본 꺼짐 — `switches.rs`).
    let _ = bridge.work_claims.set(std::sync::Arc::clone(&work_claims));
    if switches.work_pull.on {
        lock_claims(&work_claims).set_pull(true);
        eprintln!("잡기(I2d): 좁히지 않은 잡기 켬 — 빈 칸만큼 판에서 잡는다");
    }
    // 러너 종료 → 다중화기 잊기 · 서버에 `runner.exited` · 배정이면 조정기가 다시 띄울지 판단(TS run.ts onExit).
    {
        let frames = std::sync::Arc::clone(&frames);
        let exit_link = link.clone();
        let exit_mux = std::sync::Arc::clone(&mux);
        let exit_runner_link = std::sync::Arc::clone(&bridge.runner_link);
        let exit_claims = std::sync::Arc::clone(&work_claims);
        state.set_on_runner_exit(Box::new(move |exit: &crate::runners::RunnerExit| {
            // I2b — 그 에이전트로 쥔 줄을 전부 놓는다(코드 0 = released, 그 밖 = failed). 쥔 줄이 없으면 아무것도 안 보낸다.
            let releases = lock_claims(&exit_claims).on_runner_exit(&exit.agent_id, exit.code);
            for f in &releases {
                let _ = exit_link.send(f);
            }
            exit_mux.forget(&exit.incarnation_id);
            // 러너 종료 때 그 러너의 턴 열쇠를 거둔다(runner id = incarnation id).
            exit_runner_link.on_runner_exited(&exit.incarnation_id);
            let _ = exit_link.send(&OperatorToServerFrame::RunnerExited {
                runner_id: exit.incarnation_id.clone(),
                code: exit.code.map(i64::from),
                reason: None,
                agent_id: None,
            });
            // 풀 에이전트의 러너가 스스로 끝났다(코드 0) — 서버에 「깨움이 오면 다시 띄우는 에이전트」라고 알린다. 서버는 이것으로
            // 러너가 내려간 풀 에이전트를 부를 수 있는 대상으로 본다(알리지 않으면 「접속 안 함」으로 막힌다).
            if exit.code == Some(0) && frames.is_pool(&exit.agent_id) {
                let _ = exit_link.send(&OperatorToServerFrame::RunnerParked {
                    agent_id: exit.agent_id.clone(),
                });
            }
            // 78 의 사유(로그인 풀림·PAT 거절·하네스 부재)는 로그 꼬리로만 가린다 — 판정은 한 곳(TS run.ts onExit).
            let reason = crate::runner_log::runner_exit_reason(&exit.tail_lines);
            frames.on_runner_exit(&exit.agent_id, exit.code, reason);
        }));
    }
    // 고아 채택(s21c-2b-3, TS run.ts adoptOrphans) — 종료 통지를 건 뒤, 서버 hello 전에 한다(hello 가 채택한 러너를 알린다).
    // 채택한 러너는 내 자식이 아니라 종료를 `kill(pid, 0)` 2초 폴링으로 묻는다(TS ADOPTED_POLL_MS).
    {
        use crate::runner_ledger::{
            legacy_runner_ledger_path, read_runner_ledger, runner_ledger_path,
        };
        struct Ports<'a> {
            local: &'a LocalAgents,
            runners: &'a crate::runners::RunnerTable,
            link: &'a crate::runner_link::RunnerLinkServer,
        }
        impl crate::adopt::AdoptPorts for Ports<'_> {
            fn is_local(&self, agent_id: &str) -> bool {
                self.local.agent_entry(agent_id).is_some()
            }
            fn adopt(&self, e: &crate::runner_ledger::RunnerLedgerEntry) -> bool {
                self.runners.adopt_runner(e).is_some()
            }
            fn retire(&self, e: &crate::runner_ledger::RunnerLedgerEntry) {
                // 회수 중 표에 적고(장부·announce·이관 보류) 시작 시각이 같을 때만 SIGTERM(s21c-2c-2b retiring 2/2).
                self.runners.retire(e);
            }
            fn link_expect(&self, runner_id: &str, agent_id: &str, secret: &str) {
                self.link.expect(runner_id, agent_id, secret);
            }
        }
        let (adopted, rejected) = crate::adopt::adopt_orphans(
            read_runner_ledger(&runner_ledger_path(root)),
            read_runner_ledger(&legacy_runner_ledger_path(root)),
            &crate::adopt::PsProbe,
            shown_version.as_deref(),
            &Ports {
                local: &assign_cfg_adopt,
                runners: &state.runners,
                link: &bridge_link_adopt,
            },
        );
        // 후보가 0건이어도 적는다 — 「장부를 봤는데 없었다」와 「안 봤다」를 가른다(TS #456 ②).
        eprintln!(
            "고아 채택: {}건 채택, {}건 거절",
            adopted.len(),
            rejected.len()
        );
        for line in adopted.iter().chain(&rejected) {
            eprintln!("  {line}");
        }
        // 러너가 먼저 죽었을 때 걷을 하위 프로세스를 적는다 — 러너가 있는 동안 계속(없으면 아무것도 읽지 않는다).
        #[cfg(unix)]
        {
            let below_runners = std::sync::Arc::clone(&state.runners);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    below_runners.note_below();
                }
            });
        }
        let poll_runners = std::sync::Arc::clone(&state.runners);
        std::thread::spawn(move || {
            // 채택·회수는 위 `adopt_orphans` 에서만 생긴다 — 다 끝나면 이 스레드도 끝낸다(영원히 2초마다 깨지 않는다).
            loop {
                std::thread::sleep(Duration::from_secs(2));
                if !poll_runners.poll_adopted() {
                    break;
                }
            }
        });
    }
    // 박동(`status`) — 도는 턴·메모리·디스크 여유. 디스크는 동시 턴 상한이 보는 자리와 같다(HOME 의 데이터 디렉터리 → HOME).
    // MCP 칸은 이 커뮤니티가 배정한 에이전트가 켠 이름만 본다.
    let beat_mcp: crate::status_beat::McpSource = {
        let frames = std::sync::Arc::clone(&frames);
        let mcp = state.local_mcp().cloned();
        let base_url = base_url.clone();
        Box::new(move || crate::mcp_status::collect(&frames.mcp_names(), &base_url, mcp.as_ref()?))
    };
    crate::turn_mix::enable();
    crate::status_beat::spawn(
        link.clone(),
        crate::turn_slots::TurnSlots::process(),
        std::env::var_os("HOME").map(std::path::PathBuf::from),
        beat_mcp,
    );
    // CPU·스왑 압박 재기 — 10초마다 동시 턴 상한을 고친다.
    crate::device_pressure::spawn(
        crate::turn_slots::TurnSlots::process(),
        std::env::var_os("HOME").map(std::path::PathBuf::from),
    );
    // gh 계정 보고(D1, TS community.ts `beatGh`) — 붙을 때·주인 같은 배정이 올 때·박동(30초)마다. 같은 값이면 보내지 않는다.
    let (gh_kick, gh_rx) = std::sync::mpsc::channel::<()>();
    let gh_reporter = std::sync::Arc::new(crate::gh_report::GhReporter::new(gh_ledger));
    {
        struct Ports {
            cfg: LocalAgents,
            home: String,
            logins: crate::gh_report::LoginsCache,
            frames: std::sync::Arc<crate::community::AssignmentFrames>,
            owner: std::sync::Arc<crate::community::OwnerCell>,
            link: crate::server_link::ServerLink,
        }
        impl crate::gh_report::GhReportPorts for Ports {
            fn has_local_agents(&self) -> bool {
                !self.cfg.agent_ids().is_empty()
            }
            fn merge_config(&self) -> Option<serde_json::Value> {
                self.cfg.read_config().ok()?.get("merge").cloned()
            }
            fn logins(&self) -> Vec<String> {
                self.logins.get(std::time::Instant::now(), || {
                    crate::gh_report::read_gh_logins(
                        &crate::local_merge::default_exec(),
                        &crate::local_merge::default_gh_path(),
                        &self.home,
                    )
                })
            }
            fn own_agent_attached(&self) -> bool {
                // 주인을 못 읽으면(None) 싣지 않는다.
                let me = self.owner.wait(Duration::from_secs(10));
                self.frames.own_agent_attached(me.as_deref())
            }
            fn send(&self, report: serde_json::Value) -> bool {
                self.link.send(&OperatorToServerFrame::GhReport { report })
            }
        }
        let ports = Ports {
            cfg: gh_cfg,
            home: gh_home,
            logins: crate::gh_report::LoginsCache::default(),
            frames: std::sync::Arc::clone(&frames),
            owner: std::sync::Arc::clone(&owner),
            link: link.clone(),
        };
        let reporter = std::sync::Arc::clone(&gh_reporter);
        let _ = std::thread::Builder::new()
            .name("gh-report".into())
            .spawn(move || {
                use std::sync::mpsc::RecvTimeoutError;
                while let Ok(()) | Err(RecvTimeoutError::Timeout) =
                    gh_rx.recv_timeout(Duration::from_secs(30))
                {
                    if ports.link.connected() {
                        reporter.beat(&ports);
                    }
                }
            });
    }
    let open_gh_kick = gh_kick.clone();
    let runners_state = state.clone();
    let hello_mux = std::sync::Arc::clone(&mux);
    let labels = crate::hello::device_labels(app_launched, update_channel.as_deref());
    let assign_gen = hello_gen.clone();
    let hello_frames = std::sync::Arc::clone(&frames);
    // 이 연결에서 마지막으로 올린 계정 풀 이름(CR4) — hello 가 새로 채우고(다시 붙으면 갈아 끼운다), 아래 일꾼이 바뀐 것만 다시 올린다.
    let pools_sent: std::sync::Arc<std::sync::Mutex<Option<crate::hello::PoolReport>>> =
        std::sync::Arc::default();
    {
        let (sent, pools_link, home, pools_frames) = (
            std::sync::Arc::clone(&pools_sent),
            link.clone(),
            pools_home.clone(),
            std::sync::Arc::clone(&frames),
        );
        let _ = std::thread::Builder::new()
            .name("account-pools".into())
            .spawn(move || {
                loop {
                    // 파일만 읽는다. 서버가 10초 안의 다시 올림을 버리므로 그보다 길게 잡는다.
                    std::thread::sleep(Duration::from_secs(15));
                    if !pools_link.connected() {
                        continue;
                    }
                    let now = crate::hello::pool_report(
                        &|k| std::env::var(k).ok(),
                        Path::new(&home),
                        extra_on,
                    );
                    let f = {
                        let mut last = sent.lock().unwrap_or_else(|p| p.into_inner());
                        crate::hello::pools_rereport(&mut last, now)
                    };
                    // 값(풀 이름)은 로그에 적지 않는다.
                    if let Some(f) = f {
                        let _ = pools_link.send(&f);
                        // 풀이 생겼거나 없어졌으면 받을 수 있는 에이전트도 바뀐다 — 다시 붙기를 기다리지 않는다.
                        pools_frames.recheck();
                    }
                }
            });
    }
    // 구독 사용량 올리기 — 서버가 켜짐을 알린 연결에서만 올린다(`usage_upload.rs`).
    let can_report_usage = usage_poller.is_some();
    let usage = crate::usage_upload::spawn(link.clone(), usage_cfg, usage_poller);
    let (frame_usage, open_usage, close_usage) = (usage.clone(), usage.clone(), usage);
    let (hello_pools_sent, close_pools_sent) = (
        std::sync::Arc::clone(&pools_sent),
        std::sync::Arc::clone(&pools_sent),
    );
    let hello = Box::new(move || {
        hello_gen.bump();
        let mut hello = crate::hello::build_hello_labeled(
            caps(),
            announce_of(&runners_state.runners),
            hello_mux.sessions(),
            shown_version.as_deref(),
            &labels,
        );
        // 다시 붙을 때 — 서버는 앞 연결에서 들은 풀 에이전트를 잊었다. 지금 배정된 풀 에이전트를 다시 알린다(처음 붙을 때는 비어 있다).
        if let OperatorToServerFrame::Hello {
            pool_agents,
            account_pools,
            account_pool_sizes,
            account_pools_complete,
            account_pools_removed,
            pool_harnesses,
            usage_report,
            usage_refresh,
            ..
        } = &mut hello
        {
            *usage_report = can_report_usage.then_some(true);
            *usage_refresh = can_report_usage.then_some(true);
            *pool_harnesses = Some(
                crate::hello::pool_turn_harnesses(extra_on)
                    .map(str::to_string)
                    .collect(),
            );
            *pool_agents = Some(hello_frames.pool_agents()).filter(|v| !v.is_empty());
            // 계정 풀 이름(CR4)과 풀마다의 계정 수(X2) — 서버가 「쓸 자격」의 구독 풀 줄과 있음 줄로 세운다. 값은 로그에 적지 않는다.
            let report = crate::hello::pool_report(
                &|k| std::env::var(k).ok(),
                Path::new(&pools_home),
                extra_on,
            );
            *hello_pools_sent.lock().unwrap_or_else(|p| p.into_inner()) = Some(report.clone());
            *account_pools = Some(report.0);
            *account_pool_sizes = Some(Box::new(report.1));
            *account_pools_complete = Some(report.2);
            *account_pools_removed = Some(report.3).filter(|r| !r.is_empty()).map(Box::new);
        }
        hello
    });
    let frame_mux = std::sync::Arc::clone(&mux);
    let open_frames = std::sync::Arc::clone(&frames);
    let close_frames = std::sync::Arc::clone(&frames);
    let reap_runners = std::sync::Arc::clone(&state.runners);
    let wake_link = link.clone();
    // E2b(스위치 `HARKROOM_WAKE_TURN=on` 또는 `operator.json` 의 `wakeTurn`, 기본 꺼짐 — `switches.rs`) — 깨움을 그 에이전트의
    // 지금 세대 러너로 넘긴다.
    let wake_forward_on = switches.wake_turn.on;
    let (wake_runners, wake_runner_link) = (
        std::sync::Arc::clone(&state.runners),
        std::sync::Arc::clone(&bridge_link_adopt),
    );
    // I1a(스위치 `HARKROOM_RUNNER_POOL=shadow`, 기본 꺼짐) — 풀이 정본이었다면 빌렸을·반납했을 수를 세기만 한다.
    let pool_shadow = pool_shadow_if_on();
    let (frame_claims, open_claims) = (
        std::sync::Arc::clone(&work_claims),
        std::sync::Arc::clone(&work_claims),
    );
    // 잡기 장부의 주기 일(답 기한·러너 없는 줄 놓기·갱신·비율 로그). 장부가 비어 있으면 아무것도 보내지 않는다. 프로세스와 함께 산다.
    {
        let (claims, tick_link, tick_runners, tick_frames) = (
            std::sync::Arc::clone(&work_claims),
            link.clone(),
            std::sync::Arc::clone(&state.runners),
            std::sync::Arc::clone(&frames),
        );
        let _ = std::thread::Builder::new()
            .name("work-claims".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    // 러너 표는 장부 잠금 밖에서 읽는다 — 종료 통지(표 쪽 → 장부)와 잠금 순서가 엇갈리지 않게.
                    let agents = lock_claims(&claims).held_agents();
                    let alive: std::collections::HashSet<String> = agents
                        .into_iter()
                        .filter(|a| tick_runners.current_incarnation(a).is_some())
                        .collect();
                    let t = lock_claims(&claims).tick(now_ms(), &|a| alive.contains(a));
                    for f in &t.frames {
                        let _ = tick_link.send(f);
                    }
                    if t.off.is_some() {
                        eprintln!(
                            "잡기(I2b): 답이 없다(잡기 프레임을 모르는 서버) — 이 연결에서는 묻지 않는다"
                        );
                    }
                    if let Some(line) = t.log {
                        eprintln!("잡기(I2b): {line}");
                    }
                    if t.pull_off.is_some() {
                        eprintln!(
                            "잡기(I2d): work.pull 에 답이 없다(모르는 서버) — 이 연결에서는 pull 을 묻지 않는다"
                        );
                    }
                    // I2d — 빈 칸만큼 판에서 잡는다(스위치). 턴 칸·배정 표는 장부 잠금 밖에서 읽는다.
                    if lock_claims(&claims).pull_on() {
                        let (in_use, max) = {
                            let slots = crate::turn_slots::TurnSlots::process();
                            let s = slots.lock().unwrap_or_else(|p| p.into_inner());
                            // 상한이 기기 합계면 도는 수도 기기 합계로 — 남의 턴 몫까지 잡지 않게(S3).
                            (s.device_in_use(), s.max())
                        };
                        let agents = tick_frames.pool_agents();
                        let f = lock_claims(&claims).pull(max, in_use, agents, now_ms());
                        if let Some(f) = f {
                            let _ = tick_link.send(&f);
                        }
                    }
                }
            });
    }
    let on_frame = Box::new(move |frame: harkroom_proto::p2::ServerToOperatorFrame| {
        // E2a(그림자) — 깨움 프레임은 적어 두고 받았다고만 답한다. 턴을 열지 않고 다른 동작도 바꾸지 않는다(글 내용은 오지 않는다).
        if let harkroom_proto::p2::ServerToOperatorFrame::Wake { wake_id, .. } = &frame {
            static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            eprintln!("깨움 프레임 받음(그림자 — 턴을 열지 않는다): {wake_id} (누적 {n})");
            let _ = wake_link.send(&OperatorToServerFrame::WakeAck {
                wake_id: wake_id.clone(),
            });
            if wake_forward_on {
                let out = crate::wake_forward::forward(
                    &frame,
                    |agent| wake_runners.current_incarnation(agent),
                    |runner, f| wake_runner_link.send(runner, f),
                );
                eprintln!("깨움 넘김(E2b): {wake_id} → {out:?}");
            }
            if let (Some(pool), harkroom_proto::p2::ServerToOperatorFrame::Wake { agent_id, .. }) =
                (&pool_shadow, &frame)
            {
                // 턴 칸을 먼저 읽고 놓은 뒤에 장부를 잠근다 — 칸 통지(칸 잠금 → 장부 잠금)와 순서가 엇갈리지 않게.
                let (in_use, max) = {
                    let slots = crate::turn_slots::TurnSlots::process();
                    let s = slots.lock().unwrap_or_else(|p| p.into_inner());
                    (s.device_in_use(), s.max())
                };
                let runner = wake_runners.current_incarnation(agent_id);
                let now = now_ms();
                // 깨움마다 찍지 않는다 — 수치가 바뀌었을 때 간격을 두고 한 줄(장부 잠금을 놓은 뒤에 찍는다).
                let line = {
                    let mut p = pool.lock().unwrap_or_else(|p| p.into_inner());
                    p.on_wake(agent_id, runner.as_deref(), in_use, max, now);
                    p.summary_if_due(now)
                };
                if let Some(line) = line {
                    eprintln!("러너 풀(그림자): {line}");
                }
            }
            // I1b — 러너를 반납한 풀 에이전트(로컬 설정 `runnerPool: true`)면 빌려 띄운다. 풀 에이전트가 아니면 아무 일도 없다.
            if let harkroom_proto::p2::ServerToOperatorFrame::Wake {
                agent_id,
                thread_root_id,
                ..
            } = &frame
            {
                frames.on_wake(agent_id);
                // I2b — 풀 에이전트의 깨움이면 그 (에이전트, 스레드)로 좁혀 잡으러 간다. 위의 빌림을 막지도 기다리지도 않는다.
                let claim = lock_claims(&frame_claims).on_wake(
                    agent_id,
                    thread_root_id,
                    frames.is_pool(agent_id),
                    now_ms(),
                );
                if let Some(f) = claim {
                    let _ = wake_link.send(&f);
                }
            }
            return;
        }
        // 이 커뮤니티의 「사용량 올리기」 스위치. 꺼짐이면 이 줄을 지난 뒤로는 아무것도 올리지 않는다.
        if let harkroom_proto::p2::ServerToOperatorFrame::UsageUpload { enabled } = &frame {
            frame_usage.switched(*enabled);
            return;
        }
        // 주인이 새로고침을 눌렀다. 번호만 온다 — 무엇을 재는지는 이 기기가 정한다.
        if let harkroom_proto::p2::ServerToOperatorFrame::UsageRefresh { n } = &frame {
            frame_usage.refresh(*n);
            return;
        }
        // X4b — 반납 알림: 그 에이전트의 자격 줄이 풀렸다. 풀 에이전트면 pull 주기를 기다리지 않고 곧 묻는다(잡을지는 서버가 다시 판정).
        if let harkroom_proto::p2::ServerToOperatorFrame::WorkNudge { agent_id } = &frame {
            let pool = frames.is_pool(agent_id);
            lock_claims(&frame_claims).on_nudge(pool, now_ms());
            return;
        }
        // I2b — 잡기·갱신의 답. 장부에만 적는다.
        match &frame {
            harkroom_proto::p2::ServerToOperatorFrame::WorkClaimed {
                request_id,
                work,
                error,
            } => {
                use crate::work_claims::Claimed;
                let out = lock_claims(&frame_claims).on_claimed(
                    request_id,
                    work.as_ref(),
                    error.as_deref(),
                    now_ms(),
                );
                match out {
                    Claimed::Retry {
                        agent_id,
                        thread_root_id,
                    } => {
                        let (claims, link) =
                            (std::sync::Arc::clone(&frame_claims), wake_link.clone());
                        let _ = crate::community::schedule_thread(
                            Box::new(move || {
                                let f = lock_claims(&claims).retry(
                                    &agent_id,
                                    &thread_root_id,
                                    now_ms(),
                                );
                                if let Some(f) = f {
                                    let _ = link.send(&f);
                                }
                            }),
                            crate::work_claims::RETRY_AFTER_MS,
                        );
                    }
                    Claimed::Mismatch(release) => {
                        let _ = wake_link.send(&release);
                    }
                    Claimed::Off(_) => eprintln!(
                        "잡기(I2b): 서버 스위치가 꺼져 있다 — 이 연결에서는 묻지 않는다(깨움으로 빌리는 길 그대로)"
                    ),
                    _ => {}
                }
                return;
            }
            harkroom_proto::p2::ServerToOperatorFrame::WorkPulled {
                request_id,
                works,
                error,
            } => {
                let out = lock_claims(&frame_claims).on_pulled(
                    request_id,
                    works,
                    error.as_deref(),
                    now_ms(),
                );
                for f in &out.release {
                    let _ = wake_link.send(f);
                }
                if out.off.is_some() {
                    eprintln!(
                        "잡기(I2d): 서버의 work.pull 스위치가 꺼져 있다 — 이 연결에서는 pull 을 묻지 않는다"
                    );
                }
                // 잡힌 줄의 에이전트 러너를 빌려 띄운다(깨움과 같은 길 — 풀 에이전트가 아니면 아무 일도 없다).
                for agent in &out.wake {
                    frames.on_wake(agent);
                }
                return;
            }
            harkroom_proto::p2::ServerToOperatorFrame::WorkRenewed {
                request_id,
                work_ids,
                error,
                ..
            } => {
                if lock_claims(&frame_claims)
                    .on_renewed(request_id, work_ids, error.as_deref())
                    .is_some()
                {
                    eprintln!("잡기(I2b): 서버 스위치가 꺼졌다 — 이 연결에서는 묻지 않는다");
                }
                return;
            }
            _ => {}
        }
        // 배정 프레임은 조정기로(작업 스레드에서 차례로 처리한다).
        if frames.on_frame(&frame, &*local_of) {
            // 주인이 같은 에이전트가 붙으면 로그인 목록을 다음 박동까지 기다리지 않고 낸다(TS `beatGh`).
            if matches!(
                frame,
                harkroom_proto::p2::ServerToOperatorFrame::Assign { .. }
            ) {
                // 배정 전에 due 403 을 받아 건너뛰던 에이전트를 PR 감시 폴러가 다시 묻게 한다(다음 hello 를 기다리지 않는다).
                assign_gen.bump();
                let _ = gh_kick.send(());
            }
            // 재전송 묶음 끝 — 배정에 없는 채택 러너 회수(①b). `ps` 를 부르므로 링크 스레드 밖에서 한다.
            if matches!(
                frame,
                harkroom_proto::p2::ServerToOperatorFrame::AssignSynced { .. }
            ) && frames.synced_keep().is_some()
            {
                let (f, t, l) = (
                    std::sync::Arc::clone(&frames),
                    std::sync::Arc::clone(&reap_runners),
                    std::sync::Arc::clone(&local_of),
                );
                let _ = std::thread::Builder::new()
                    .name("adopted-reap".into())
                    .spawn(move || {
                        // 자동으로 받은 것은 배정 작업 스레드가 칸과 함께 거둔다(`Job::ReleaseAuto`) — 두 번 신호하지 않는다.
                        crate::community::reap_unassigned_adopted(&|| f.synced_keep(), &t, &|a| {
                            l(a).is_some_and(|l| !l.auto)
                        });
                    });
            }
            return;
        }
        // 로컬 직결 키 — 러너로 내리지 않고 허브에 넣는다(이 커뮤니티의 이 러너 세션일 때만).
        if crate::bridge::apply_local_frame(
            &local_hub,
            &|r| local_link.agent_of(r),
            &|a| local_of(a).is_some(),
            &frame,
        ) {
            return;
        }
        // 러너로 가는 말은 다중화기가 runnerId 로 보낸다(러너가 없으면 거기서 로그를 남기고 버린다).
        if frame_mux.route_server_frame(&frame).is_some() {
            return;
        }
        let ty = serde_json::to_value(&frame)
            .ok()
            .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
            .unwrap_or_default();
        eprintln!("서버 프레임(아직 처리 안 함): {ty}");
    });
    let self_url = base_url.clone();
    let close_owner = std::sync::Arc::clone(&owner);
    let self_token = token.clone();
    let handle_token = token.clone();
    let handle_link = link.clone();
    let mut opts = ServerLinkOptions::new(base_url.clone(), token, hello, on_frame);
    let url_open = base_url.clone();
    // 링크 상태(안 A) — 바뀔 때마다 앱에 `serverLinkState` 로 흘리고, `serverLinkGet` 이 이 칸을 읽는다.
    use crate::server_link::Clock as _;
    let link_state = std::sync::Arc::new(crate::link_state::LinkState::new(
        &base_url,
        SystemClock.now_ms(),
    ));
    let handle_link_state = std::sync::Arc::clone(&link_state);
    let emit: std::sync::Arc<dyn Fn(crate::link_state::LinkSnapshot) + Send + Sync> = {
        let weak = std::sync::Arc::downgrade(&state);
        std::sync::Arc::new(move |snap: crate::link_state::LinkSnapshot| {
            if let Some(st) = weak.upgrade() {
                st.broadcast_event("serverLinkState", snap.to_json());
            }
        })
    };
    let (open_ls, open_emit) = (std::sync::Arc::clone(&link_state), emit.clone());
    let (close_ls, close_emit) = (std::sync::Arc::clone(&link_state), emit.clone());
    let (wait_ls, wait_emit) = (link_state, emit);
    opts.on_wait = Some(Box::new(move |delay_ms: u64| {
        wait_emit(wait_ls.waiting(SystemClock.now_ms() + delay_ms));
    }));
    opts.on_open = Some(Box::new(move || {
        eprintln!("서버에 붙었다: {url_open}");
        open_emit(open_ls.opened(SystemClock.now_ms()));
        open_frames.reset_synced();
        lock_claims(&open_claims).on_open();
        open_usage.opened();
        // 소유자는 붙을 때마다 새로 읽는다(TS selfOwner) — 그 사이 온 personal assign 은 답을 기다린다.
        // 못 읽으면 이 연결이 사는 동안 간격을 두고 다시 묻고, 읽으면 그 사이 거절한 배정을 다시 본다.
        let turn = owner.begin();
        let (owner, u, t, tr, frames) = (
            std::sync::Arc::clone(&owner),
            self_url.clone(),
            self_token.clone(),
            to_server.clone(),
            std::sync::Arc::clone(&open_frames),
        );
        let _ = std::thread::Builder::new()
            .name("operators-self".into())
            .spawn(move || {
                crate::community::read_owner_until_known(
                    &owner,
                    turn,
                    &|| crate::community::read_self(tr.as_ref(), &u, &t.get()),
                    &std::thread::sleep,
                    &|| frames.recheck(),
                );
            });
        // 재접속 사이에 놓친 세션 목록을 다시 낸다(TS community.ts onOpen).
        mux.resync();
        // gh 보고는 다시 붙으면 잊고 곧바로 낸다 — 서버가 첫 값을 받게(TS `lastGh = null`).
        gh_reporter.reset();
        let _ = open_gh_kick.send(());
    }));
    opts.on_close = Some(Box::new(move |reason: &str| {
        close_frames.reset_synced();
        close_owner.stop();
        close_usage.closed();
        // 다음 연결의 hello 가 다시 싣는다 — 그 전에는 다시 올리지 않는다.
        *close_pools_sent.lock().unwrap_or_else(|p| p.into_inner()) = None;
        eprintln!("서버와 끊겼다: {base_url} — {reason}");
        // 멈추는 길(`stopped`)은 끊김이 아니다 — 프로세스가 내려간다.
        if reason != "stopped" {
            let (why, code) = crate::ws_dialer::classify_failure(reason);
            close_emit(close_ls.failed(SystemClock.now_ms(), why, code));
        }
    }));
    let dial_locals = std::sync::Arc::clone(&on_locals);
    let thread = std::thread::Builder::new()
        .name("server-link".into())
        .spawn(move || {
            // hello 를 만들기 전에 불린다 — 바뀐 풀 기본값이 그 hello 의 풀 에이전트 목록부터 맞는다.
            let mut dialer = WsDialer::new(Box::new(move |wakes| {
                if pool_default.server_said(wakes) {
                    eprintln!(
                        "풀 기본값: 이 서버는 깨움으로 풀 러너를 띄울 줄 {} — 안 적은 에이전트는 {}",
                        if wakes { "안다" } else { "모른다" },
                        if wakes { "풀로 돈다" } else { "상주한다" }
                    );
                    if let Some(f) = dial_locals.get() {
                        f();
                    }
                }
            }));
            link.run(&opts, &mut dialer, &SystemClock);
        })
        .ok()?;
    Some(LinkHandle {
        _thread: thread,
        link: handle_link,
        token: handle_token,
        state: handle_link_state,
        mux: handle_mux,
    })
}

/// 떠 있는 서버 링크(s9b). 다시 등록은 `token` 칸에 새 값을 넣고 `link.reconnect()` 로 지금 연결을 내린다 —
/// 링크·전달·청소·self 조회가 모두 이 칸을 나눠 가진다.
pub struct LinkHandle {
    _thread: std::thread::JoinHandle<()>,
    pub link: crate::server_link::ServerLink,
    pub token: crate::op_token::SharedToken,
    /// 링크 상태(안 A) — `serverLinkGet` 이 읽는다.
    pub state: std::sync::Arc<crate::link_state::LinkState>,
    /// 러너 announce 장부 — `relayResync` 가 붙어 있는 러너들의 announce(caps 포함)를 다시 낸다.
    pub mux: std::sync::Arc<crate::relay_mux::RelayMux>,
}

impl LinkHandle {
    /// 새 토큰으로 갈아 끼우고 다시 붙는다(TS `startOne`: 토큰이 바뀌면 내리고 새 토큰으로 다시 붙는다).
    /// 러너는 그대로 산다 — 새 연결의 hello 가 살아 있는 러너를 알리고, assign 이 멱등으로 다시 잡는다.
    pub fn renew(&self, token: &str) {
        self.token.set(token);
        self.link.reconnect();
    }
}

#[cfg(test)]
mod runner_launch_tests {
    use super::{LEGACY_RUNNER_NAME, RUST_RUNNER_NAME, runner_beside, runner_launch};

    /// 옆자리 러너: 지금 이름 > 옛 `-rs` 이름 > (둘 다 없으면) 지금 이름. 옛 이름만 있는 자리는 `update` 로 판만 올린 헤드리스 설치다.
    #[test]
    fn runner_beside_prefers_current_name_then_legacy() {
        let dir = std::env::temp_dir().join(format!("op-beside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(runner_beside(&dir), dir.join(RUST_RUNNER_NAME));
        std::fs::write(dir.join(LEGACY_RUNNER_NAME), "").unwrap();
        assert_eq!(runner_beside(&dir), dir.join(LEGACY_RUNNER_NAME));
        std::fs::write(dir.join(RUST_RUNNER_NAME), "").unwrap();
        assert_eq!(runner_beside(&dir), dir.join(RUST_RUNNER_NAME));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 앱 번들 꼴: `--runner-command` 없이도 옆의 Rust 러너만으로 러너를 띄울 수 있다. 둘 다 없으면 못 띄운다.
    #[test]
    fn rust_runner_alone_is_enough_to_launch() {
        let l = runner_launch(None, Some("/app/harkroom-runner".into()))
            .unwrap()
            .unwrap();
        assert_eq!(l.command, None);
        assert_eq!(l.rust_command.as_deref(), Some("/app/harkroom-runner"));
        assert!(runner_launch(None, None).unwrap().is_none());
    }

    /// 인자를 주면 그대로 받는다(절대 경로만).
    #[test]
    fn explicit_runner_command_is_kept_and_must_be_absolute() {
        let l = runner_launch(Some("/app/harkroom-runner"), None)
            .unwrap()
            .unwrap();
        assert_eq!(l.command.as_deref(), Some("/app/harkroom-runner"));
        assert_eq!(l.rust_command, None);
        assert!(runner_launch(Some("harkroom-runner"), None).is_err());
    }
}
