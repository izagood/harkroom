//! `harkroom-operator` — `merge`(A1)·`serve`(A2, 앱 소켓 서버)·`mcp-bridge`(s21b-2b)·`api`(3d-3a)·`hook`(3d-3b-2a)·`register`(P1a)·`doctor`(L1a, 기기 점검)·`account`(L1a, 터미널 계정 로그인)·`update`(M1, 스스로 판 올리기)·`agent`(L1c, 돌릴 에이전트 목록)·`git-credential`(턴 셸의 git 자격 도우미)·`direct`(서버와 바로 잇는 길의 시험판)만 한다.
//! 나머지는 TS 오퍼레이터가 맡는다.
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use harkroom_operator::hook_cli::HOOK_TIMEOUT_MS;
use harkroom_operator::hook_run::{
    HookArgs, HookIo, HookOutcome, hook_fallback, parse_hook_args, run_hook,
};
use harkroom_operator::merge::{LinkEnv, REQUEST_TIMEOUT, call_operator_tool_as, merge_main};
use harkroom_proto::p1::RunnerLinkKind;

/// 결과를 쓰고 끝내는 것은 한 번뿐이다 — 본 갈래와 시한 갈래가 겹치면 먼저 잡은 쪽만 쓴다.
static FINISHED: AtomicBool = AtomicBool::new(false);

fn finish(o: HookOutcome) -> ! {
    if FINISHED.swap(true, Ordering::SeqCst) {
        // 다른 갈래가 쓰고 끝내는 중이다 — 그쪽의 exit 를 기다린다.
        loop {
            std::thread::park();
        }
    }
    // 동기로 쓴다(잘린 채 끝나면 「결정 없음」이 된다). 써지지 않아도 종료 코드가 막는다.
    if let Some(s) = o.stdout {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }
    if let Some(s) = o.stderr {
        let _ = std::io::stderr().lock().write_all(s.as_bytes());
    }
    std::process::exit(o.exit);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `hook <event>` — 시한(10초)·패닉도 그 hook 의 실패 갈래(`hook_fallback`)로 끝낸다. 막는 hook 이 패닉 종료 코드(101)로
/// 끝나면 하네스가 막지 않고 넘기므로(fail-open) 패닉도 반드시 이 길로 온다.
fn hook_entry(argv: &[String]) -> ! {
    let args: HookArgs = parse_hook_args(argv);
    let env = |k: &str| std::env::var(k).ok();
    let temp = std::env::temp_dir();
    {
        let args = args.clone();
        let temp = temp.clone();
        std::panic::set_hook(Box::new(move |_| {
            finish(hook_fallback(
                &args,
                &|k| std::env::var(k).ok(),
                &temp,
                now_ms(),
                "uncaught",
            ));
        }));
    }
    {
        let args = args.clone();
        let temp = temp.clone();
        std::thread::spawn(move || {
            // codex 승인 요청은 사람의 카드 답을 기다린다 — codex hook timeout(1800초)보다 조금 짧은 시한.
            let limit = if args.codex && args.event == harkroom_operator::codex_permission::EVENT {
                harkroom_operator::codex_permission::WAIT_MS
            } else if args.event == harkroom_operator::hook_run::LOOK_EVENT && !args.guard {
                harkroom_operator::hook_cli::LOOK_TIMEOUT_MS
            } else {
                HOOK_TIMEOUT_MS
            };
            std::thread::sleep(Duration::from_millis(limit));
            finish(hook_fallback(
                &args,
                &|k| std::env::var(k).ok(),
                &temp,
                now_ms(),
                "timeout",
            ));
        });
    }
    let cwd = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let link = LinkEnv::from_env(env, cwd);
    let ask = |name: &str, a: serde_json::Value| {
        link.as_ref()
            .map(|l| call_operator_tool_as(l, name, a, REQUEST_TIMEOUT, RunnerLinkKind::Hook))
    };
    let mut stdin = std::io::stdin().lock();
    let mut io = HookIo {
        env: &env,
        stdin: &mut stdin,
        now_ms: now_ms(),
        temp_dir: temp,
        ask: &ask,
        sleep: &|ms| std::thread::sleep(Duration::from_millis(ms)),
    };
    finish(run_hook(&args, &mut io))
}

fn main() {
    // Windows: HOME 이 없으면 USERPROFILE 로(스레드를 띄우기 전에). 유닉스는 그대로.
    harkroom_os::home::fill_home_from_profile();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(a) if harkroom_proto::version_line::is_version_arg(a) => {
            println!(
                "{}",
                harkroom_proto::version_line::version_line(
                    "harkroom-operator",
                    option_env!("HARKROOM_BUILD_VERSION"),
                    env!("CARGO_PKG_VERSION"),
                    option_env!("HARKROOM_BUILD_COMMIT"),
                )
            );
        }
        Some("merge") => {
            let cwd = std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned());
            let link = LinkEnv::from_env(|k| std::env::var(k).ok(), cwd);
            let (line, exit) = merge_main(&args[1..], link, REQUEST_TIMEOUT);
            println!("{line}");
            std::process::exit(exit);
        }
        // 셸 명령을 가두어 돌리는 상자. 아직 이것을 띄우는 러너가 없다.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some("box-helper") => {
            std::process::exit(harkroom_operator::sandbox::helper::main());
        }
        // 에이전트가 쓰는 저장소를 읽는 git. 러너가 부른다.
        #[cfg(target_os = "linux")]
        Some("box-git") => {
            let rest = std::env::args_os().skip(2).collect();
            std::process::exit(harkroom_operator::sandbox::git::main(rest));
        }
        // 샌드박스 턴의 하네스가 스스로 부르는 git.
        #[cfg(target_os = "linux")]
        Some("box-git-here") => {
            let rest = std::env::args_os().skip(2).collect();
            std::process::exit(harkroom_operator::sandbox::git::here_main(rest));
        }
        #[cfg(target_os = "linux")]
        Some("box-git-build") => {
            let rest = std::env::args_os().skip(2).collect();
            std::process::exit(harkroom_operator::sandbox::git::build_main(rest));
        }
        #[cfg(target_os = "macos")]
        Some("box-keeper") => {
            std::process::exit(harkroom_operator::sandbox::mac::keeper::main());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some("box-run") => {
            use harkroom_operator::sandbox::client;
            let socket = std::env::var(client::SOCKET_ENV).ok();
            std::process::exit(client::main(&args[1..], socket.as_deref()));
        }
        Some("push") => {
            let cwd = std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned());
            let link = LinkEnv::from_env(|k| std::env::var(k).ok(), cwd);
            let (line, exit) =
                harkroom_operator::push::push_main(&args[1..], link, REQUEST_TIMEOUT);
            println!("{line}");
            std::process::exit(exit);
        }
        Some("api") => {
            let cwd = std::env::current_dir().ok();
            let link = LinkEnv::from_env(
                |k| std::env::var(k).ok(),
                cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            );
            let base = cwd.unwrap_or_default();
            let (line, exit) = harkroom_operator::api_cli::api_main(
                &args[1..],
                link,
                |p| harkroom_operator::api_cli::read_body_file(&base, p),
                REQUEST_TIMEOUT,
            );
            println!("{line}");
            std::process::exit(exit);
        }
        Some("hook") => hook_entry(&args[1..]),
        Some("git-credential") => {
            std::process::exit(harkroom_operator::git_credential_cli::git_credential_entry(
                &args[1..],
            ));
        }
        // MCP 서버를 작업 폴더 밖에서 띄운다. 러너가 MCP 설정에 적는다.
        #[cfg(unix)]
        Some("mcp-away") => {
            let rest: Vec<_> = std::env::args_os().skip(2).collect();
            std::process::exit(harkroom_operator::mcp_away::main(&rest));
        }
        Some("mcp-bridge") => {
            std::process::exit(harkroom_operator::mcp_bridge::mcp_bridge_main());
        }
        Some("register") => {
            let (out, err, exit) =
                harkroom_operator::register_cli::register_main(&args[1..], &|k| {
                    std::env::var(k).ok()
                });
            if !out.is_empty() {
                println!("{out}");
            }
            if !err.is_empty() {
                eprintln!("{err}");
            }
            std::process::exit(exit);
        }
        Some("doctor") => {
            let (out, err, exit) =
                harkroom_operator::doctor::doctor_main(&args[1..], &|k| std::env::var(k).ok());
            if !out.is_empty() {
                println!("{out}");
            }
            if !err.is_empty() {
                eprintln!("{err}");
            }
            std::process::exit(exit);
        }
        Some("update") => {
            let (out, err, exit) = harkroom_operator::update::update_main(&args[1..]);
            if !out.is_empty() {
                println!("{out}");
            }
            if !err.is_empty() {
                eprintln!("{err}");
            }
            std::process::exit(exit);
        }
        Some("account") => {
            let code = harkroom_operator::account_cli::account_main(
                &args[1..],
                &|k| std::env::var(k).ok(),
                Box::new(std::io::BufReader::new(std::io::stdin())),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            );
            std::process::exit(code);
        }
        Some("agent") => {
            let code = harkroom_operator::agent_cli::agent_main(
                &args[1..],
                &|k| std::env::var(k).ok(),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            );
            std::process::exit(code);
        }
        Some("direct") => {
            let code = harkroom_operator::direct_cli::direct_main(
                &args[1..],
                &|k| std::env::var(k).ok(),
                &mut std::io::stdout(),
            );
            std::process::exit(code);
        }
        Some("serve") => {
            let (line, exit) =
                harkroom_operator::serve::serve_main(&args[1..], std::env::var("HOME").ok());
            println!("{line}");
            std::process::exit(exit);
        }
        other => {
            eprintln!(
                "harkroom-operator: {} is not implemented yet (only `merge`, `push`, `api`, `hook`, `mcp-bridge`, `register`, `doctor`, `update`, `account`, `agent`, `git-credential`, `direct`, `serve` and `--version`)",
                other.unwrap_or("(none)")
            );
            std::process::exit(2);
        }
    }
}
