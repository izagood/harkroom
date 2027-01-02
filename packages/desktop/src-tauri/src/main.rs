#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 비밀 보관은 **OS 키체인**에 맡긴다(macOS Keychain / Windows Credential Manager /
//! Linux Secret Service). Tauri 에 공식 키체인 플러그인이 없어 `keyring` 크레이트를 세 개의
//! 명령으로 노출한다 — 플러그인을 기다리는 것보다 얇고, 프런트가 보는 표면은 어차피 같다.
//!
//! 프런트는 이 세 명령이 없거나 실패하는 환경(브라우저 개발·테스트)에서 `localStorage` 로
//! 물러난다(`lib/session.ts`). 그래서 여기서는 실패를 숨기지 않고 문자열로 돌려준다 —
//! 조용히 성공한 척하면 프런트가 평문 경로로 내려갈 기회를 잃는다.

mod app_windows;
mod attachment_save;
mod community_root;
mod daemon_client;
#[cfg(target_os = "macos")]
mod local_door;
mod external_link;
mod fda_probe;
mod idle_update;
mod login_item;
mod login_path;
mod mcp_login_callback;
mod mcp_stdio_confirm;
mod notification;
#[cfg(target_os = "macos")]
mod restart_front;
mod pinch_zoom;
mod scroll_sync;
mod tray;
mod concealed_clipboard;
mod update_channel;

use std::collections::HashMap;

use tauri::Manager;

/// 키체인 서비스 이름은 **`daemon_client` 가 정한다** — 상수가 여기 없는 것이 요점이다.
///
/// `#515`: 이름이 번들 ID 하나(`app.harkroom.desktop`)뿐이라 개발 빌드와 설치된 `.app` 이
/// 같은 항목을 봤다. 릴리즈 `v0.1.0` 을 처음 설치한 사람이 로그인 화면 없이 개발 서버의
/// 계정으로 들어갔다(실측 2026-09-06).
///
/// `#486` 이 앱 데이터 **뿌리**를 워크트리별로 갈랐지만 키체인은 그 뿌리를 안 썼다 —
/// 이 자리에 상수가 따로 있었기 때문이다. 그래서 상수를 지우고 **뿌리를 정하는 그
/// 모듈에서 같은 구획으로 파생시킨다**(`daemon_client::keychain_service_name` 주석의
/// "한 출처"). 두 곳이 따로 정하는 상태로 되돌리면 같은 버그가 그대로 재발한다.
///
/// 매 호출마다 문자열을 새로 만든다. 키체인 호출은 어차피 IPC 를 건너 OS 로 가고
/// (승인 대화상자까지 뜬다 — `#450`), 그 옆에서 짧은 `format!` 하나는 재는 값이 아니다.
fn entry(key: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(&daemon_client::keychain_service_name(), key).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// 키체인 커맨드는 **절대 메인 스레드에서 돌면 안 된다** — `#450`
//
// ## 무엇이 일어났나 (실측 2026-09-06)
//
// 앱이 러너를 하나도 안 띄우고 멎었다. `sample` 로 5초를 떴더니 **3875/3875 샘플이 한
// 지점**에 있었다:
//
// ```text
// main-thread → tauri ipc → keyring::Entry::get_password
//   → SecKeychainFindGenericPassword → CSSM_DecryptDataFinal
// ```
//
// 그리고 같은 시각 `SecurityAgent`(macOS 의 키체인 승인 대화상자) 프로세스가 떠 있었다.
//
// **키체인 읽기가 사용자 승인을 요구할 수 있다.** 재빌드로 앱 서명이 바뀌면 키체인 ACL 이
// 무효화돼 매번 물어보므로, 개발 중 반복 빌드 환경에서 특히 잘 난다.
//
// ## 왜 진단하기 어려운가 — 이것이 이 주석의 존재 이유다
//
// **앱이 죽지 않는다.** 크래시도, 에러 로그도, 예외도 없다. 프로세스는 살아 있고 창도
// 그려져 있다. 겉으로 보이는 것은 "러너가 안 뜬다"뿐이라, 러너·사이드카·PATH·소켓을
// 아무리 봐도 원인이 안 나온다(실제로 그 순서로 헤맸다). 접근성 트리조차 무응답이므로
// UI 자동화로도 안 잡힌다. **`sample` 로 스택을 떠야만 보인다.**
//
// ## 왜 `spawn_blocking` 인가 — `async fn` 만으로는 부족하다
//
// 동기 `#[tauri::command]` 는 Tauri 가 **메인 스레드에서** 실행한다. 그래서 `async fn` 으로
// 바꾸는 것이 첫 걸음이다. 그런데 `keyring` 자체가 동기라, `async fn` 안에서 그대로
// 부르면 이번에는 **async 런타임의 워커 스레드**가 블록된다 — 메인 스레드는 살았지만 그
// 워커를 쓰는 다른 커맨드들이 줄줄이 밀린다. 이 앱에서 그 줄에 서는 것이 바로
// `daemon_spawn_runner` 다(러너 기동은 키체인 읽기 **다음** 순서다).
//
// `spawn_blocking` 은 그 목적으로 있는 자리다: 블로킹 작업 전용 풀에서 돌려 메인 스레드도
// async 워커도 잡지 않는다.
//
// ## 타임아웃을 두지 않는다
//
// 승인 대화상자가 떠 있는 동안 이 호출은 **정상적으로** 오래 걸린다. 타임아웃은
// "사람이 아직 안 눌렀다"와 "고장났다"를 구분하지 못하고, 앞의 것을 실패로 처리하면
// 사람이 승인을 누른 뒤에도 앱은 이미 실패한 상태다 — 지금보다 나쁘다.
// `#431` 이 러너 유예에 상한을 두지 않은 것과 같은 판단이다.
//
// ## `async` 를 떼도 **아무것도 안 깨진다** — 타입이 막아 주지 않는다
//
// "그래도 컴파일이나 타입이 잡아 주겠지"라고 생각하기 쉬운데, **못 잡는다.** 웹뷰 쪽
// 호출은 `await invoke('secret_get', { key })`(`lib/runnerLauncher.ts`) 하나이고,
// **`invoke` 는 Rust 가 `fn` 이든 `async fn` 이든 언제나 `Promise` 를 돌려준다.** 그래서
// 누가 `async` 를 떼도 TS 는 그대로 통과하고, 조용히 메인 스레드로 돌아간다.
//
// 이것이 이 결함의 성질이기도 하다 — **처음 동기로 쓰였을 때도 아무 신호가 없었다.**
//
// ## 회귀선에 대해 — **증상을 재현하는 것은 없다**
//
// 키체인 승인 대화상자를 테스트에서 만들 방법이 없고, "메인 스레드가 안 막힌다"를 재려면
// 그 대화상자가 필요하다. 그래서 `test/runnerShellScope.test.ts` 가 **소스를 읽어
// `async fn` + `spawn_blocking` 이라는 성질만** 고정한다 — 위에서 본 대로 타입이 못 잡으니
// 그것이라도 있어야 변경이 눈에 띈다. 동기로 되돌렸을 때 RED 가 되는 것은 그 검사뿐이다.
//
// ## 이 수정이 맞다는 증거 (실측 2026-09-06)
//
// 사용자가 대화상자에 응답하자 **앱을 재시작하지 않았는데 같은 프로세스가 그대로 풀리고
// 러너 2개가 떴다.** 추정이 아니라 관측이다 — 앱은 고장난 것이 아니라 **기다리고 있었다.**
// 그 기다림은 10분을 넘겼고, 그것이 정상 동작이었다. 타임아웃을 뒀다면 사실이 아닌
// "실패"를 화면에 띄웠을 것이다.
// ---------------------------------------------------------------------------

/// 없으면 `None`. "없다"와 "읽을 수 없다"는 다르다 — 후자는 Err 로 올려야 프런트가
/// 폴백할지 로그아웃할지 판단할 수 있다.
#[tauri::command]
async fn secret_get(key: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || match entry(&key)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    })
    .await
    .map_err(|e| format!("키체인 조회 스레드가 끊겼다: {e}"))?
}

#[tauri::command]
async fn secret_set(key: String, value: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        entry(&key)?.set_password(&value).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("키체인 저장 스레드가 끊겼다: {e}"))?
}

/// 없는 것을 지우는 것도 성공이다 — 결과 상태가 같으니 재시도가 안전하다.
#[tauri::command]
async fn secret_delete(key: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || match entry(&key)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    })
    .await
    .map_err(|e| format!("키체인 삭제 스레드가 끊겼다: {e}"))?
}

// ---------------------------------------------------------------------------
// 프로세스 그룹 분리 spawn(#431 1단계 A) — 이제 **daemon 을 띄우는 데** 쓴다.
//
// **왜 이것이 필요한가**(실측, 2026-09-05): 앱을 SIGKILL 해도 자식은 살아남았지만 PGID 가
// 앱 프로세스 그룹 그대로였고, `kill -TERM -<그 그룹>` 한 번에 전부 죽었다. 즉 자식이
// 살아남는 것은 "아무도 그 그룹에 시그널을 안 보내서"일 뿐이고, 앱 종료 훅에 누가
// `dispose()`류 정리를 연결하거나 launcher(pnpm)·셸·OS 가 세션 종료로 그룹에 시그널을
// 보내는 순간 이 우연한 생존은 사라진다. orca 는 daemon 을 자기 PGID 로 분리해 이 경로를
// 원천 차단한다 — 이 spawn 이 같은 일을 한다: 자식을 **자기 세션/프로세스 그룹**으로 뗀다.
//
// **`tauri-plugin-shell` 의 `Command.create` 는 이 제어를 노출하지 않는다** — 그래서
// `#425` 가 만든 패턴(웹뷰는 파라미터를 넘기지 않고 실행 대상·인자가 Rust 안에 고정되는
// invoke 커맨드)을 그대로 재사용한다. `shell:allow-spawn` 스코프의 리터럴 인자 제약과
// 같은 이유로, 여기서도 웹뷰가 프로그램·인자·옵션 중 어느 것도 고르지 못한다.
//
// ## `#431` 2단계-b 3/3 — 러너를 앱이 아니라 **daemon 이** 띄운다
//
// 이 파일에 있던 `runner_spawn`·`runner_wait_exit`·`runner_kill` 과 그 pid 표
// (`RunnerRegistry`)가 **사라졌다.** 러너를 소유하는 것이 앱이 아니라 daemon 이 됐기
// 때문이다 — 앱이 여전히 러너를 직접 띄울 수 있으면 "무엇이 러너를 소유하는가"가 둘로
// 갈리고, 그 상태가 이 이슈가 없애려는 바로 그것이다.
//
// **그 자리는 폴백으로도 남기지 않았다.** 남기면 daemon 기동 실패가 조용히 옛 경로로
// 흘러 "daemon 이 도는 줄 알았는데 아니었다"가 된다(`daemon_client.rs` 모듈 주석의
// "왜 폴백이 없나"). 실패는 실패로 화면에 오른다(`#368`).
//
// `detached_command()` 는 그대로 남는다 — 이제 그것이 띄우는 것이 daemon 이고, 러너는
// daemon 이 자기 쪽에서 같은 성질(`detached`)로 띄운다(옛 Node 오퍼레이터(P3 에서 지움)의 `src/runners.ts`).
// ---------------------------------------------------------------------------

/// 이 실행 파일(앱)과 같은 디렉터리에서 사이드카를 찾는다. Tauri 의 `externalBin` 번들링이
/// `<name>-<target-triple>` 을 `<name>` 으로 이름을 바꿔 앱 실행 파일과 **같은 디렉터리**에
/// 복사한다(`tauri-build::copy_binaries`) — 그래서 `current_exe()` 의 부모 디렉터리를 그대로
/// 쓴다. 개발 모드(`cargo run`)에서도 `cargo-tauri`가 빌드된 사이드카를 `target/debug/` 로
/// 미리 복사해 두므로 같은 경로 규칙이 그대로 통한다.
///
/// ## `name` 파라미터는 웹뷰의 입력이 아니다 (`#431` 2단계-b 3/3)
///
/// daemon 도 사이드카가 되면서 이 함수가 이름을 받게 됐다. **그 이름을 넘기는 자리는 Rust 안의
/// 상수뿐이다** — `OPERATOR_SIDECAR_NAME`(node 러너는 번들에서 빠져 그 이름은 없다).
/// 웹뷰가 이 함수에 닿는 경로는 없다: 커맨드 시그니처 어디에도 프로그램 이름을 받는
/// 파라미터가 없고, 그 성질을 `test/runnerShellScope.test.ts` 가 소스를 읽어 못박는다.
///
/// 이름을 파라미터로 뺀 것이 경계를 넓히지 **않는** 이유가 그것이다 — 넓히는 것은
/// "웹뷰가 값을 고를 수 있는가"이지 "함수가 인자를 받는가"가 아니다.
fn sidecar_path(name: &str) -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("실행 파일 경로를 얻지 못했다: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "실행 파일에 부모 디렉터리가 없다".to_string())?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    Ok(dir.join(file))
}

// ---------------------------------------------------------------------------
// `#433` — **여기 있던 `ensure_node_pty_alongside_sidecar()` 는 걷어냈다.**
//
// 그 함수는 앱이 뜰 때 번들 안에 심볼릭 링크를 만들어 `externalBin` 자리와
// `bundle.resources` 자리를 이었다:
//
//   Contents/MacOS/node_modules → <절대경로>/Contents/Resources/node_modules
//
// 그 함수의 주석이 **"릴리스 파이프라인(서명·공증)이 들어오는 시점에는 이 함수를 반드시
// 걷어내야 한다"** 고 예고했고, 지금이 그 시점이다. 예고대로 두 가지가 실제로 터졌다(실측):
//
//   codesign --verify → a sealed resource is missing or invalid
//                       file added: …/Harkroom.app/Contents/MacOS/node_modules
//   xcrun stapler staple → rejected (invalid destination for symbolic link in bundle)
//
// 두 번째가 결정적이다. **공증 자체는 통과했다**(`notarytool submit` → `status: Accepted`).
// 그런데 티켓을 앱에 박는 `stapler` 가 번들 바깥을 가리키는 절대 경로 링크를 거절한다.
// 티켓이 안 박히면 오프라인에서 Gatekeeper 를 통과하지 못하므로, "공증은 됐다"만으로는
// 배포가 성립하지 않는다.
//
// **대신 무엇을 하는가** — 예고 주석이 제시한 첫 번째 안 그대로다: 사이드카가 리소스
// 경로에서 `node-pty` 를 직접 해석한다(`packages/agent/src/nodePtyLoader.ts`). 러너가 자기
// 파일 위치에서 `../Resources/node_modules/node-pty` 를 계산해 `createRequire` 로 부른다.
// **번들에 아무것도 쓰지 않으므로** 봉인도 링크 검사도 건드리지 않는다.
//
// 그래서 이 파일에는 이제 그 자리가 없다 — `daemon_spawn_runner` 도 러너를 띄우기 전에
// 아무 배치 작업을 하지 않는다. 배치를 아는 것은 러너 자신뿐이다.
//
// 회귀선: `packages/desktop/test/bundleSignable.test.ts`(번들에 심볼릭 링크가 없다),
// `packages/agent/test/nodePtyLoader.test.ts`(후보 경로와 해석).
// ---------------------------------------------------------------------------

/// 프로세스 그룹 분리를 건 `Command` 를 만든다. **`daemon_client::daemon_command()` 와
/// `tests::` 아래 회귀 테스트가 이 함수 하나를 공유한다** — 실물 커맨드 안에 인라인해 두면
/// 테스트가 `tauri::State`·`AppHandle` 없이는 이 로직을 부를 수 없고, 그러면 "PGID 가 자기
/// 자신인지"를 실제 프로세스로 재는 자리가 이 파일에 없어진다.
///
/// **공유가 회귀선의 전제다.** 3/3 구현 중 실제로 겪었다: 테스트가 커맨드를 자기 손으로
/// 다시 조립하던 동안에는 `detached_command` 를 걷어내도 **초록이었다** — 재는 대상과 도는
/// 대상이 갈려 있었기 때문이다. 이 함수를 공유시킨 뒤에야 되돌려 RED 가 섰다.
///
/// **핵심 한 줄**: 자식을 새 세션의 리더로 만든다 — `setsid(2)` 는 새 세션과 새 프로세스
/// 그룹을 만들고 그 그룹의 PGID 를 자기 pid 로 세운다. `fork` 뒤·`exec` 전에 자식 프로세스
/// 안에서 불러야 하므로 `pre_exec` 훅을 쓴다(`exec` 뒤에는 이 프로세스 자신이 사라지므로
/// 다른 자리가 없다).
///
/// Windows 의 대응 개념은 `CREATE_NEW_PROCESS_GROUP` 이다 — 콘솔 이벤트(Ctrl+C 등)가 새
/// 그룹에 전파되지 않게 분리한다. Windows 에는 POSIX 프로세스 그룹이 없어 완전히 같은
/// 것은 아니지만, "부모 콘솔·잡(job)에 딸린 시그널이 자식에 안 가게 한다"는 목적은 같다.
fn detached_command(program: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // -1 은 "이미 세션 리더다"(그럴 리 없다 — 방금 fork 된 자식은 부모의
                // 그룹에 있다) 뿐이라 여기서는 사실상 일어나지 않는다. 혹시 나면 자식은
                // 원래 그룹에 남을 뿐 exec 자체는 계속 진행되게 둔다 — spawn 자체를
                // 막을 이유는 아니다(이어지는 PGID 회귀선이 그 실패를 그대로 잡아낸다).
                if libc::setsid() == -1 {
                    // errno 를 그대로 남긴다 — 여기서 이유를 지어내지 않는다(#368).
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
        // 오퍼레이터·러너는 콘솔 프로그램이다. GUI 앱(콘솔 없음)이 그대로 띄우면 Windows 가 새 콘솔 창을 열어 사람 앞에
        // 검은 창이 남는다 — 창 없이 띄운다. 출력은 어차피 로그 파일로 돌린다(`redirect_output_to_log`).
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    cmd
}

// ---------------------------------------------------------------------------
// daemon 커맨드(#431 2단계-b 3/3) — 앱이 daemon 을 통해 러너를 소유한다.
//
// **세 커맨드가 웹뷰에서 받는 것은 전부 값이다.** 프로그램 경로도, 소켓·토큰 경로도,
// daemon 인자도 아니다 — 그것들은 `daemon_client` 가 `sidecar_path()`·`app_data_dir()`
// 에서 계산한다(`daemon_client.rs` 모듈 주석의 표). 이것이 `runner_spawn` 이 지키던
// 성질을 daemon 쪽으로 그대로 이은 자리다.
// ---------------------------------------------------------------------------

/// 웹뷰가 러너 exit 을 듣는 이벤트 이름. **`incarnationId` 를 그대로 실어 보낸다** —
/// 세대를 가리는 것은 앱 쪽(`runnerLauncher.handleExit`)의 일이고, Rust 는 daemon 이
/// 말한 사실을 옮기기만 한다(`#419` 의 계약이 소켓 너머로 이어지는 자리).
pub const RUNNER_EXIT_EVENT: &str = "harkroom://runner-exit";

/// 계정 로그인 진행 통지(2026-09-08). **`RUNNER_EXIT_EVENT` 와 같은 길로 간다** — 데몬이
/// 소켓에 이벤트를 쓰고, `daemon_client` 가 그것을 받아 이 이름으로 웹뷰에 emit 한다.
///
/// 응답이 아니라 이벤트인 이유: `claude auth login` 은 URL 을 찍고 사람이 브라우저를
/// 다녀오는 동안 기다린다 — 요청 하나에 대한 답으로 담을 수 없는 길이의 시간이다.
pub const CLAUDE_LOGIN_EVENT: &str = "harkroom://claude-login";

/// codex 로그인 진행 통지. `CLAUDE_LOGIN_EVENT` 와 같은 길이다.
pub const CODEX_LOGIN_EVENT: &str = "harkroom://codex-login";

/// 오퍼레이터 ↔ 서버 링크 상태(안 A). 오퍼레이터의 `serverLinkState` 이벤트를 그대로 올린다 — 까닭은 이미 낱말로
/// 접혀 오고(원문 오류 없음), 어느 커뮤니티의 것인지는 몸의 `host` 로 화면이 가린다.
pub const OPERATOR_LINK_EVENT: &str = "harkroom://operator-link";

/// 앱 입구(직접 연결)의 주소가 서거나 거둬졌다 — `{ baseUrl, url | null }`. 주소에는 열쇠가 들어 있다.
pub const LOCAL_ACCESS_EVENT: &str = "harkroom://local-access";

/// 자식에게 넘길 `PATH` 를 웹뷰에 **알려 준다** — 만들어 주는 것이 아니다(`#513`).
///
/// ## 왜 이 커맨드가 생겼나 — 출처를 하나로 합치려고
///
/// 앞 판본에서 이 값을 만드는 자리는 웹뷰였다(`runnerLauncher.ts::tauriLoginPathReader`
/// 가 shell 플러그인으로 `sh -lc 'echo $PATH'` 를 돌렸다). 그런데 `#513` 이 요구하는
/// 것은 **daemon 도 그 값을 갖는 것**이고, daemon 은 웹뷰보다 먼저 뜬다(`#431` 2단계 A).
/// 그래서 Rust 가 스스로 캐내게 됐고, 그러면 웹뷰의 셸 호출은 **두 번째 출처**가 된다.
///
/// 두 출처는 갈릴 수 있다 — 다른 셸, 다른 시점, 한쪽만 실패. 그래서 웹뷰 쪽 셸 호출을
/// 없애고 이 커맨드로 바꿨다. **값은 하나, 캐시도 하나**(`login_path::LOGIN_PATH`).
///
/// **웹뷰가 넘기는 파라미터가 없다.** 고를 것이 없으므로 이 커맨드는 실행 표면을 넓히지
/// 않는다 — 오히려 `capabilities/default.json` 에서 `shell:allow-execute` 항목이
/// 통째로 사라졌다(웹뷰가 프로그램을 실행할 수 있는 표면이 0개가 됐다).
///
/// **실패하지 않는다.** `child_path()` 는 조회에 실패해도 폴백을 돌려준다 — 여기서
/// `Err` 를 내면 웹뷰가 러너 spawn 자체를 포기하고, 그것은 이 이슈가 없애려는
/// "PATH 때문에 아무것도 안 뜬다"를 다른 자리에 다시 만드는 것이다.
#[tauri::command]
fn login_path() -> String {
    login_path::child_path()
}

/// 전체 디스크 접근 상태(`fda_probe.rs`). 파라미터가 없다 — 웹뷰는 무엇을 확인할지 고르지 못한다.
#[tauri::command]
async fn fda_status() -> String {
    // 새 프로세스로 확인할 수 있어 IPC 스레드를 막지 않게 블로킹 풀에서 돈다.
    tauri::async_runtime::spawn_blocking(|| fda_probe::status().as_str())
        .await
        .unwrap_or("unknown")
        .to_string()
}

/// 시스템 설정의 전체 디스크 접근 칸을 연다. 주소는 Rust 상수다.
#[tauri::command]
fn fda_open_settings() -> Result<(), String> {
    fda_probe::open_settings()
}

/// 로그인 항목 상태(`login_item.rs`). 파라미터가 없다.
#[tauri::command]
fn login_item_status() -> String {
    login_item::status().as_str().to_string()
}

/// 로그인 항목을 켜거나 끈다. 웹뷰가 고르는 것은 켜기/끄기 하나뿐이다 — 무엇을 등록할지(이 앱 번들)는 Rust 가 정한다.
/// 성공하면 바뀐 상태를, 실패하면 macOS 가 준 사유를 돌려준다.
#[tauri::command]
fn login_item_set(enabled: bool) -> Result<String, String> {
    login_item::set(enabled).map(|s| s.as_str().to_string())
}

/// 시스템 설정 › 일반 › 로그인 항목 화면을 연다.
#[tauri::command]
fn login_item_open_settings() -> Result<(), String> {
    login_item::open_settings()
}

/// Finder 에서 이 앱 번들을 보인다(설정 목록에 끌어다 놓기용).
#[tauri::command]
fn fda_reveal_app() -> Result<(), String> {
    fda_probe::reveal_app()
}

/// 이 앱 번들의 버전.
///
/// 웹뷰가 이 값을 두 곳에 쓴다: 러너에 심는 `AGENT_VERSION`(러너가 서버에 자기 버전을
/// 보고하는 근거)과 **뒤처진 러너 판정**의 기준. 러너 사이드카는 이 앱과 같은 번들에서
/// 나오므로 이 값이 곧 그 러너의 버전이다.
///
/// **daemon 의 `--app-version` 을 쓰면 안 되는 이유**가 이 커맨드의 존재 이유다. 상주
/// daemon 은 자기를 띄운 **옛 앱 세대**일 수 있다(실측 2026-09-07: daemon 0.1.6 이
/// 소켓을 쥔 채 0.1.7 에게 물러나지 않았다). 그 값을 심으면 새 번들로 뜬 러너에 옛
/// 버전이 붙고, 재기동해도 화면에는 계속 뒤처진 것으로 보인다.
///
/// **실패하지 않는다.** `package_info()` 는 컴파일 시점에 박힌 값이다.
#[tauri::command]
fn app_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

/// 이 앱 번들 안의 `harkroom-operator` 전체 경로 — 설정 › Operators 의 등록 명령에 그대로 쓴다.
///
/// 앱은 PATH 에 아무것도 깔지 않는다. 그래서 화면이 맨 이름(`harkroom-operator register …`)을 보여 주면
/// 첫 설치 맥에서 `command not found` 로 실패했다(10-27). 오퍼레이터를 띄울 때 쓰는 바로 그 경로
/// (`sidecar_path`)를 준다 — 앱을 어디에 깔았든 붙여 넣으면 된다.
///
/// 붙여 넣어도 쓸모없는 경로면 `None` 이다: App Translocation(격리된 다운로드를 그 자리에서 열면 macOS 가
/// 읽기 전용 임시 경로로 옮겨 띄운다)·DMG 안(`/Volumes/…`). 화면은 그때 맥 기본 설치 경로로 물러선다.
#[tauri::command]
fn operator_cli_path() -> Option<String> {
    // `register` 는 Rust 오퍼레이터에 있다(P1a #2272) — 앱이 싣는 오퍼레이터도 그것 하나다(P2).
    let path = sidecar_path(daemon_client::OPERATOR_SIDECAR_NAME).ok()?;
    pastable_cli_path(&path)
}

fn pastable_cli_path(path: &std::path::Path) -> Option<String> {
    let text = path.to_str()?;
    if text.contains("/AppTranslocation/") || text.starts_with("/Volumes/") {
        return None;
    }
    Some(text.to_string())
}

#[cfg(test)]
mod operator_cli_path_tests {
    use super::pastable_cli_path;
    use std::path::Path;

    #[test]
    fn 설치된_경로는_그대로_준다() {
        let p = "/Users/alice/My Apps/Harkroom.app/Contents/MacOS/harkroom-operator";
        assert_eq!(pastable_cli_path(Path::new(p)).as_deref(), Some(p));
    }

    #[test]
    fn 임시_경로는_주지_않는다() {
        let translocated = "/private/var/folders/x/T/AppTranslocation/ABC/d/Harkroom.app/Contents/MacOS/harkroom-operator";
        assert_eq!(pastable_cli_path(Path::new(translocated)), None);
        assert_eq!(pastable_cli_path(Path::new("/Volumes/Harkroom/Harkroom.app/Contents/MacOS/harkroom-operator")), None);
    }
}

// ── daemon 을 부르는 커맨드는 전부 블로킹 풀에서 돈다(2026-10-01) ──────────────────────
//
// 아래 커맨드들은 모두 `ensure_daemon`(상태 락 + `ping` 왕복, daemon 이 없으면 띄우고 최대 30초
// 기다린다)과 `DaemonConnection::request`(응답을 최대 30초 기다린다)를 지난다. 그것을 동기
// `#[tauri::command] fn` 으로 두면 Tauri 가 **메인 스레드에서** 돌려 그동안 창 전체가 굳는다 —
// 위 `secret_*` 와 같은 결함이다. 실측(2026-10-01): 설정 › Provider accounts 를 열면 계정마다
// `claude -p /usage`·`codex app-server` 를 띄우는 usage 명령이 메인 스레드를 잡아 화면이
// "로딩"에 멈췄다.
//
// 그래서 `async fn` + `spawn_blocking` 이다(`secret_*` 머리 주석의 "왜 `async fn` 만으로는
// 부족한가"와 같은 이유 — 소켓 대기도 동기다). `tauri::State` 는 빌린 값이라 블로킹 풀로 못
// 넘기므로 `AppHandle` 만 넘기고 거기서 다시 꺼낸다.
//
// 동시성: 메인 스레드가 직렬로 줄 세우던 것이 이제 겹칠 수 있다. `ensure_daemon` 은 상태 락으로
// 하나씩 지나고, 소켓 요청은 id 로 짝짓는 대기표(`Pending`)라 겹쳐도 안전하다.
//
// **동기로 되돌려도 타입이 못 잡는다** — `invoke` 는 언제나 `Promise` 다. `runnerShellScope.test.ts`
// 가 "`ensure_daemon` 을 부르는 커맨드는 `async fn` 이고 이 함수를 지난다"를 소스에서 고정한다.
async fn on_daemon_pool<T: Send + 'static>(
    app: tauri::AppHandle,
    f: impl FnOnce(&tauri::AppHandle, &daemon_client::DaemonState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<daemon_client::DaemonState>();
        f(&app, &state)
    })
    .await
    .map_err(|e| format!("daemon 호출 스레드가 끊겼다: {e}"))?
}

// ── claude 계정 풀(2026-09-08) ────────────────────────────────────────────────
//
// **여덟 명령이 하는 일은 소켓으로 넘기는 것뿐이다.** 프로세스를 띄우지도, 파일을 읽지도
// 않는다 — 그 실행은 데몬이 한다.
//
// 왜 그런 모양인가: 웹뷰에는 로컬 파일을 읽거나 프로그램을 띄울 표면이 **의도적으로**
// 없다(`capabilities/default.json` 에 `shell:allow-execute` 가 0개, `#513` 이 지웠다).
// 계정 풀은 로컬 디렉터리이고 로그인은 로컬 프로세스인데, 그 문을 다시 열지 않고
// **이름 붙은 연산**을 데몬에 두는 것이 이 설계다. 웹뷰가 넘기는 것은 이름·코드·id 뿐이고
// `runnerShellScope.test.ts` 가 그 사실을 파라미터 단위로 단언한다.
//
// 응답이 `serde_json::Value` 인 이유: 계정 목록은 필드가 많고 UI 만 읽으며 Rust 는 그 모양에
// 대해 아무 판단도 하지 않는다. 구조체로 받으면 필드가 하나 늘 때마다 Rust 를 고쳐야 하고
// 그 고침은 아무것도 지켜 주지 않는다.
#[tauri::command]
async fn claude_accounts_list(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_accounts_list()
    })
    .await
}

/// 오퍼레이터의 서버 링크 상태 한 장(안 A ②) — 끊긴 도중에 앱이 켜져도 첫 값을 받게. 링크가 없으면 null,
/// 옛 오퍼레이터(요청을 모름)면 `Err` 다 — 화면은 둘 다 「카드 없음」으로 둔다.
#[tauri::command]
async fn operator_server_link_get(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.server_link_get()
    })
    .await
}

/// 앱 입구의 지금 주소(없으면 null). 이미 들은 값만 답한다 — 오퍼레이터를 띄우지 않는다.
#[tauri::command]
fn operator_local_access(community: Option<String>) -> Option<String> {
    daemon_client::local_access(community.as_deref()?)
}

/// [지금 다시 시도](안 A ③) — 오퍼레이터의 재접속 대기를 건너뛴다. `{retried}` 를 돌려준다.
#[tauri::command]
async fn operator_server_link_retry_now(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.server_link_retry_now()
    })
    .await
}

/// 읽기 전용 gate 창의 [다시 연결] — 서버가 러너의 입력 능력(caps)을 모를 때 오퍼레이터가 announce 를 다시 낸다.
/// 받는 값이 없다(웹뷰가 넘기는 것은 커뮤니티뿐). `{resynced}` 를 돌려준다.
#[tauri::command]
async fn operator_relay_resync(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.relay_resync()
    })
    .await
}

#[tauri::command]
async fn claude_accounts_configure(
    app: tauri::AppHandle,
    config: serde_json::Value,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        // `config` 는 **경로가 아니라 이름들의 표**다(기본 풀·순서·배정). 이름 문법은 데몬이
        // 잰다 — 여기서 재면 두 곳에 같은 규칙이 생기고 한쪽만 고쳐지는 날이 온다.
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_accounts_configure(config)
    })
    .await
}

#[tauri::command]
async fn claude_account_login_start(
    app: tauri::AppHandle,
    pool: String,
    account: String,
    reauth: Option<bool>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_login_start(&pool, &account, reauth.unwrap_or(false))
    })
    .await
}

#[tauri::command]
async fn claude_account_login_submit(
    app: tauri::AppHandle,
    login_id: String,
    code: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_login_submit(&login_id, &code)
    })
    .await
}

#[tauri::command]
async fn claude_account_login_cancel(
    app: tauri::AppHandle,
    login_id: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_login_cancel(&login_id)
    })
    .await
}

#[tauri::command]
async fn claude_account_remove(
    app: tauri::AppHandle,
    pool: String,
    account: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_remove(&pool, &account)
    })
    .await
}

#[tauri::command]
async fn claude_account_open_terminal(
    app: tauri::AppHandle,
    pool: String,
    account: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_open_terminal(&pool, &account)
    })
    .await
}

#[tauri::command]
async fn claude_pool_remove(
    app: tauri::AppHandle,
    pool: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_pool_remove(&pool)
    })
    .await
}

// ── codex 계정(2026-09-28) ────────────────────────────────────────────────────
//
// 계정 풀 명령과 같다: 웹뷰는 **계정 이름·로그인 id** 만 넘기고, `codex login` 을 띄우는 것도
// 파일을 쓰는 것도 데몬이다(`runnerShellScope.test.ts` 가 파라미터를 고정한다).
// 한도 사용률(2026-09-28). 웹뷰는 이름과 [Refresh usage] 여부(`force`, 2026-10-09)만 넘긴다 — CLI 를
// 띄우고 (실패하면) 토큰을 읽어 API 를 부르는 것은 데몬이다. 셋 다 빠지면 지금처럼 캐시 값이다.
#[tauri::command]
async fn claude_accounts_provider_usage(
    app: tauri::AppHandle,
    force: Option<bool>,
    pool: Option<String>,
    account: Option<String>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_accounts_provider_usage(
            force.unwrap_or(false),
            pool.as_deref(),
            account.as_deref(),
        )
    })
    .await
}

#[tauri::command]
async fn codex_accounts_provider_usage(
    app: tauri::AppHandle,
    force: Option<bool>,
    account: Option<String>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.codex_accounts_provider_usage(force.unwrap_or(false), account.as_deref())
    })
    .await
}

/// H11b — 하네스 공통 계정 요청 하나. 웹뷰가 넘기는 것은 동사(고정 목록)·하네스 이름·이름들의 표뿐이다 —
/// 경로·프로그램은 없다. 동사·이름 문법은 `daemon_client::harness_account_request` 가 재고, 나머지는 데몬이 잰다.
#[tauri::command]
async fn harness_accounts_request(
    app: tauri::AppHandle,
    verb: String,
    harness: String,
    payload: Option<serde_json::Value>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.harness_accounts_request(&verb, &harness, payload)
    })
    .await
}

// 오퍼레이터 로컬 설정. 웹뷰가 넘기는 것은 서버 URL·에이전트 id·
// 작업 디렉터리 문자열뿐이고 파일은 데몬이 쓴다 — `runnerShellScope.test.ts` 의 경계 그대로.
#[tauri::command]
async fn operator_register(
    app: tauri::AppHandle,
    base_url: String,
    code: String,
    name: Option<String>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        crate::community_root::check_same_community(&base_url, community.as_deref())?;
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_register(&base_url, &code, name.as_deref())
    })
    .await
}

#[tauri::command]
async fn operator_agents_list(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_agents_list()
    })
    .await
}

#[tauri::command]
async fn operator_agent_set(
    app: tauri::AppHandle,
    base_url: String,
    agent_id: String,
    config: serde_json::Value,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        crate::community_root::check_same_community(&base_url, community.as_deref())?;
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_agent_set(&base_url, &agent_id, config)
    })
    .await
}

/// API 키 연결 설정(provider lane). 사람이 실행 탭에서 [저장]·[지우고 저장]을 누를 때만 부른다(security n2).
#[tauri::command]
async fn operator_agent_provider_lane_set(
    app: tauri::AppHandle,
    base_url: String,
    agent_id: String,
    lane: serde_json::Value,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        crate::community_root::check_same_community(&base_url, community.as_deref())?;
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_agent_provider_lane_set(&base_url, &agent_id, lane)
    })
    .await
}

#[tauri::command]
async fn operator_agent_remove(
    app: tauri::AppHandle,
    base_url: String,
    agent_id: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        crate::community_root::check_same_community(&base_url, community.as_deref())?;
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_agent_remove(&base_url, &agent_id)
    })
    .await
}

#[tauri::command]
async fn operator_mcp_list(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_mcp_list()
    })
    .await
}

#[tauri::command]
async fn operator_mcp_set(
    app: tauri::AppHandle,
    name: String,
    definition: serde_json::Value,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_mcp_set(&name, definition)
    })
    .await
}

/// stdio MCP 정의를 넣는다. 그 명령은 에이전트 턴이 그대로 실행하므로, 웹뷰의 말만으로는 넣지 않는다 — 여기 Rust 가
/// 띄우는 OS 확인창에서 사람이 그 명령을 보고 허락해야 소켓으로 나간다(`mcp_stdio_confirm.rs`). 거절은 오류가 아니라
/// `{ declined: true }` 다. `operator_mcp_set` 은 여전히 stdio 를 못 싣는다.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn operator_mcp_set_stdio(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    name: String,
    command: String,
    args: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    keep_env: Vec<String>,
    locale: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    mcp_stdio_confirm::ensure_main_window(webview.label())?;
    let request = mcp_stdio_confirm::StdioRequest { name, command, args, env, keep_env };
    mcp_stdio_confirm::check(&request)?;
    on_daemon_pool(app, move |app, state| {
        if !mcp_stdio_confirm::ask_human(app, &request, &locale)? {
            return Ok(serde_json::json!({ "declined": true }));
        }
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_mcp_set_stdio(&request)
    })
    .await
}

#[tauri::command]
async fn operator_mcp_remove(
    app: tauri::AppHandle,
    name: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_mcp_remove(&name)
    })
    .await
}

#[tauri::command]
async fn operator_merge_get(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_merge_get()
    })
    .await
}

#[tauri::command]
async fn workspace_cleanup_get(app: tauri::AppHandle, community: Option<String>) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.workspace_cleanup_get()
    })
    .await
}

#[tauri::command]
async fn workspace_cleanup_settings_set(
    app: tauri::AppHandle,
    enabled: Option<bool>,
    grace_days: Option<u32>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.workspace_cleanup_settings_set(enabled, grace_days)
    })
    .await
}

/// 보존·되돌리기·삭제 예정에 넣기. 경로가 원장에 있는지·동작 이름은 오퍼레이터가 검사한다.
#[tauri::command]
async fn workspace_cleanup_act(
    app: tauri::AppHandle,
    path: String,
    action: String,
    by: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.workspace_cleanup_act(&path, &action, &by)
    })
    .await
}

#[tauri::command]
async fn workspace_cleanup_sweep(app: tauri::AppHandle, community: Option<String>) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.workspace_cleanup_sweep()
    })
    .await
}

/// 머지 래퍼의 gh 계정을 고른다 — `gh_user` 가 None 이면 지운다. `scope` 가 있으면 그 권한 줄의 계정이고(스레드
/// e085b6a7), `migrate` 가 있으면 옛 기기 기본값을 그 줄들에 한 번 복사한다. 검사는 오퍼레이터가 한다(security C7).
#[tauri::command]
async fn operator_merge_set(
    app: tauri::AppHandle,
    gh_user: Option<String>,
    scope: Option<String>,
    migrate: Option<Vec<String>>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_merge_set(gh_user.as_deref(), scope.as_deref(), migrate.as_deref())
    })
    .await
}

/// 머지 권한 줄마다 그 계정이 닿는지 — 웹뷰가 주는 것은 범위 문자열뿐이고 모양은 오퍼레이터가 다시 잰다.
#[tauri::command]
async fn operator_merge_check(
    app: tauri::AppHandle,
    scopes: Vec<String>,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_merge_check(&scopes)
    })
    .await
}

/// 원격 MCP 의 OAuth — `action` 은 start·status·forget. 웹뷰가 넘기는 것은 이름 하나다.
#[tauri::command]
async fn operator_mcp_auth(
    app: tauri::AppHandle,
    action: String,
    name: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let method = match action.as_str() {
            "start" => "operatorMcpAuthStart",
            "status" => "operatorMcpAuthStatus",
            "forget" => "operatorMcpAuthForget",
            _ => return Err(format!("알 수 없는 MCP 인증 동작: {action}")),
        };
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_mcp_auth(method, &name)
    })
    .await
}

/// 등록 중인 API 키로 그 주소의 모델 이름 목록을 받는다. 부르는 것도 주소 검사도 오퍼레이터가 한다. 키를 로그에 적지 않는다.
#[tauri::command]
async fn operator_key_models_fetch(
    app: tauri::AppHandle,
    provider_url: String,
    key: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.operator_key_models_fetch(&provider_url, &key)
    })
    .await
}

/// 서버가 맡는 MCP 로그인의 돌아올 자리를 연다. 웹뷰는 도구 이름만 고르고 포트는 여기서 정한다(`mcp_login_callback.rs`).
#[tauri::command]
async fn mcp_login_listen(app: tauri::AppHandle, provider: String) -> Result<u16, String> {
    // 앞 흐름이 포트를 놓기를 기다릴 수 있다 — 화면 스레드를 막지 않는다.
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<mcp_login_callback::Callbacks>().listen(&provider)
    })
    .await
    .map_err(|_| "failed".to_string())?
}

/// 브라우저가 돌아오기를 기다려 코드를 준다. `state` 가 맞는 것만.
#[tauri::command]
async fn mcp_login_wait(app: tauri::AppHandle, port: u16, state: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<mcp_login_callback::Callbacks>().wait(port, &state, mcp_login_callback::WAIT)
    })
    .await
    .map_err(|_| "failed".to_string())?
}

#[tauri::command]
fn mcp_login_cancel(app: tauri::AppHandle, port: u16) {
    app.state::<mcp_login_callback::Callbacks>().cancel(port);
}

#[tauri::command]
async fn claude_account_move(
    app: tauri::AppHandle,
    account: String,
    to_pool: String,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.claude_account_move(&account, &to_pool)
    })
    .await
}

/// daemon 을 확보하고 러너를 띄우라고 시킨다.
///
/// **daemon 이 없으면 띄우고 있으면 붙는다**(`ensure_daemon`). 실패하면 그대로 `Err` 다 —
/// 앱이 직접 러너를 띄우는 폴백은 **없다**(이 파일 위쪽 "그 자리는 폴백으로도 남기지
/// 않았다" 참조). 그 `Err` 문자열이 화면의 `failed` + `message` 로 그대로 올라간다.
///
/// **exit 통지 콜백을 여기서 안 넘긴다**(`#431` 2단계 A). 넘기던 시절에는 이 커맨드가
/// 언제나 `ensure_daemon` 의 첫 호출자여서 우연히 맞았지만, 이제 `daemon_ensure` 가 앱
/// 기동 직후 먼저 붙는다 — 콜백은 `ensure_daemon` 안에서 하나로 조립된다
/// (`daemon_client::runner_exit_emitter`).
#[tauri::command]
async fn daemon_spawn_runner(
    app: tauri::AppHandle,
    agent_id: String,
    harkroom_pat: String,
    harkroom_url: String,
    path: String,
    agent_version: Option<String>,
    community: Option<String>,
) -> Result<daemon_client::SpawnRunnerResult, String> {
    on_daemon_pool(app, move |app, state| {
        // **여기서 배치를 손보지 않는다**(`#433` — 위의 큰 주석). `node-pty` 를 찾는 것은
        // 러너 자신의 일이 됐고(`nodePtyLoader.ts`), 그래서 이 커맨드는 daemon 을 확보해
        // 러너를 띄우라고 말하는 것만 한다. 번들에 쓰는 자리가 없어야 서명·공증이 성립한다.
        let (conn, _kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;

        let mut env = HashMap::new();
        env.insert("HARKROOM_PAT".to_string(), harkroom_pat);
        env.insert("HARKROOM_URL".to_string(), harkroom_url);
        env.insert("PATH".to_string(), path);
        // `agent_version` 만 `Option` 인 이유: 나머지 셋은 없으면 러너가 아예 못 뜨지만
        // 이것은 **없을 수 있는 값**이다(`AppVersionReader` 가 `null` 을 돌려주는 경우).
        // 그때 빈 문자열을 심으면 러너가 빈 버전을 보고하고, 화면은 '모른다'와 구별할 수
        // 없는 값을 얻는다 — 없으면 **넣지 않는다**(docs/design.md §4).
        //
        // 이 파라미터가 없던 시절에는 웹뷰가 `env.AGENT_VERSION` 을 채워도 이 자리에서
        // 통째로 사라졌고, 그래서 모든 러너가 자기 버전을 `'unknown'` 으로 보고했다.
        // 그 누락이 조용했던 이유는 위층 테스트가 가짜 spawner 만 봤기 때문이다
        // (`test/daemonSpawner.test.ts` 가 이제 실제 invoke 인자를 단언한다).
        if let Some(version) = agent_version.filter(|v| !v.is_empty()) {
            env.insert("AGENT_VERSION".to_string(), version);
        }
        conn.spawn_runner(&agent_id, env)
    })
    .await
}

/// **세대를 실어 보낸다** — 없으면 daemon 이 "지금 것"을 죽이고, 그 사이 새로 뜬 러너가
/// 대신 죽을 수 있다(`daemon_client::DaemonConnection::kill_runner` 주석).
///
/// **회수는 종료가 아니다**(`#337`). 여기서 하는 것은 daemon 에 SIGTERM 을 보내라고
/// 말하는 것뿐이고, 유예를 자르거나 SIGKILL 로 승격하는 경로는 이쪽에도 daemon 쪽에도
/// 없다 — 러너만이 자기 턴이 끝났는지 안다.
#[tauri::command]
async fn daemon_kill_runner(
    app: tauri::AppHandle,
    agent_id: String,
    incarnation_id: Option<String>,
    community: Option<String>,
) -> Result<(), String> {
    on_daemon_pool(app, move |app, state| {
        let (conn, _) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        conn.kill_runner(&agent_id, incarnation_id.as_deref())
    })
    .await
}

/// daemon 이 지금 들고 있는 러너들. **관측이지 판단이 아니다** — daemon 은
/// "이렇게 되어 있다"만 말한다(`daemonProtocol.ts::RunnerInfo` 주석).
///
/// 응답에 daemon 자신의 사실(`daemonPid`·`attached`·경로들)을 함께 싣는다. 러너 목록만
/// 주면 "러너가 0개다"와 "daemon 이 방금 떴다"를 구분할 수 없고, 그 구분이 없으면 사람이
/// `ps` 로 밖에서 대조해야 한다 — 실물 검증이 "같은 pid 면 붙은 것"으로 재는 그 값이다.
///
/// ## `#431` 2단계 A — 이것이 **앱 기동 시 daemon 을 세우는 자리**다
///
/// `ensure_daemon` 을 부르므로 이 커맨드 하나로 "daemon 을 세우고 무엇이 도는지 묻는다"가
/// 함께 일어난다. 앱은 러너를 하나도 안 띄울 상황에서도 이것을 먼저 부른다 —
/// **daemon 은 러너의 부산물이 아니라 상주 프로세스다**(`runnerLauncher.ts::observeDaemon`
/// 주석의 순환 참조).
#[tauri::command]
async fn daemon_list_runners(
    app: tauri::AppHandle,
    community: Option<String>,
) -> Result<serde_json::Value, String> {
    on_daemon_pool(app, move |app, state| {
        let paths = daemon_client::resolve_endpoint_paths(app)?;
        let (conn, kind) = daemon_client::ensure_daemon(app, state, community.as_deref())?;
        let runners = conn.list_runners()?;
        Ok(serde_json::json!({
            "daemonPid": conn.daemon_pid,
            "attached": kind == daemon_client::EnsureKind::Attached,
            "socketPath": paths.socket,
            "logPath": paths.log,
            "runners": runners.get("runners").cloned().unwrap_or(serde_json::Value::Null),
        }))
    })
    .await
}

/// 미리보기 패널(#1069)이 iframe 에 넣으려는 **서명 URL 하나**를 내비게이션 훅에 한 번 허용해 둔다(A′).
/// 판정·수명·한 번은 `external_link::PreviewAllowance` 가 지킨다. **main 웹뷰에서만** 받는다 — 다른 웹뷰가 생겨도
/// 그쪽이 앱 화면에 이동 허용을 꽂을 수 없게(capabilities 도 main 뿐이다).
#[tauri::command]
fn allow_preview_once(
    webview: tauri::Webview,
    state: tauri::State<'_, external_link::PreviewAllowance>,
    url: String,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("allow_preview_once is only for the main webview".into());
    }
    state
        .allow(&url, std::time::Instant::now())
        .map_err(|e| e.to_string())
}

/// 첨부 저장 ① — **받기 전에** 저장 창을 띄운다(2026-10-23, 소유자 결정 92bf2dea D2 — `attachment_save.rs` 머리 주석).
///
/// 웹뷰가 넘기는 것은 이름 **제안** 문자열 하나다. 경로는 사람이 저장 창에서 고르고 Rust 표에만 남는다.
/// 돌려주는 것은 표(token)·고른 이름·폴더 이름뿐이다. 취소하면 `None` — 그러면 바이트를 받지도 않는다.
/// 저장 창이 닫힐 때까지 기다리므로 블로킹 풀에서 돈다(메인 스레드에서 기다리면 창 자신이 굳는다).
#[tauri::command]
async fn pick_save_target(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    filename: String,
) -> Result<Option<attachment_save::Picked>, String> {
    attachment_save::ensure_app_window(webview.label())?;
    tauri::async_runtime::spawn_blocking(move || attachment_save::pick_with_dialog(&app, &filename))
        .await
        .map_err(|e| format!("저장 창 스레드가 끊겼다: {e}"))?
}

/// 첨부 저장 ② — ①에서 받은 표의 자리에 바이트를 쓴다. 표마다 **한 번만** 쓴다.
///
/// 바이트는 raw 본문(`InvokeBody::Raw`), 표는 헤더(`x-harkroom-save-token`)다 — JSON 숫자 배열로 받으면 수 MB
/// 첨부가 수십 MB JSON 이 된다. 웹뷰는 경로를 줄 자리가 없다.
/// 디스크 쓰기는 블로킹 풀에서 한다 — 동기 명령은 메인 스레드에서 돌아 큰 파일을 쓰는 동안 창이 굳는다.
#[tauri::command]
async fn write_saved_attachment(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    attachment_save::ensure_app_window(webview.label())?;
    let token = request
        .headers()
        .get(attachment_save::TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| "저장 표가 없다".to_string())?;
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        tauri::ipc::InvokeBody::Json(_) => return Err("저장할 바이트는 raw 본문으로 보내야 한다".into()),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<attachment_save::SavedFiles>();
        attachment_save::write(&state, token, &bytes)
    })
    .await
    .map_err(|e| format!("저장 스레드가 끊겼다: {e}"))?
}

/// 방금 저장한 파일을 Finder 에서 집어 보여 준다. 웹뷰는 **쓴 표**만 줄 수 있다 — 경로를 줄 자리가 없다.
#[tauri::command]
fn reveal_saved_attachment(
    webview: tauri::Webview,
    state: tauri::State<'_, attachment_save::SavedFiles>,
    token: u64,
) -> Result<(), String> {
    attachment_save::ensure_app_window(webview.label())?;
    attachment_save::reveal(&state, token)
}

fn main() {
    // 전체 디스크 접근 확인용으로 띄워진 프로세스면 확인만 하고 끝난다(`fda_probe.rs`).
    fda_probe::exit_if_probe_child();
    let builder = tauri::Builder::default();
    // 맥이 아닌 OS: 앱을 한 번 더 실행하면 새로 띄우지 않고 기존 창을 앞으로(L1a-2, D2 시안 7번).
    // 트레이를 못 띄운 환경에서 숨긴/최소화한 창을 다시 여는 마지막 길이기도 하다. 맨 처음 등록해야 한다(플러그인 문서).
    // macOS 는 LaunchServices 가 이미 한 벌만 띄우고 Dock `Reopen` 이 창을 연다 — 바꾸지 않는다.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| app_windows::show_main(app)));
    builder
        .manage(tray::TrayState::default())
        // 알림 표면. **발신은 `notification::notification_send` 가 한다** — 이 플러그인의
        // 데스크탑 구현은 클릭을 알려줄 수 없어서다(`src/notification.rs` 머리 주석).
        // 플러그인은 macOS 밖의 발신 경로로 남는다.
        .plugin(tauri_plugin_notification::init())
        // 링크를 OS 로 넘기는 표면. 권한은 capabilities/default.json 에서 허용한다.
        .plugin(tauri_plugin_shell::init())
        // 웹뷰가 앱 밖으로 **이동하는 것 자체**를 막고 그 주소를 브라우저로 넘긴다.
        // 화면단(`MessageBody`)의 왼쪽 클릭 처리와 겹치지 않는다 — 그쪽이 못 보는 경로,
        // 예컨대 macOS 웹뷰 기본 우클릭 메뉴의 `Open Link` 가 여기로 온다
        // (`external_link.rs` 머리 주석). **shell 플러그인보다 뒤에 둔다** — 훅 안에서
        // 그 플러그인의 상태를 꺼내 쓴다.
        .plugin(external_link::init())
        // 앱 내부 업데이트. 화면(설정 → Updates)이 확인·설치를 부르고, 설치가 끝나면
        // `process` 플러그인의 relaunch 로 새 버전으로 다시 뜬다. 두 플러그인이 한 벌이다 —
        // 재시작 표면이 없으면 사람이 손으로 앱을 껐다 켜야 하고, 그동안 설치된 것과
        // 돌고 있는 것이 갈린다.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // 첨부 저장 창. Rust 의 `attachment_save::pick_with_dialog` 만 쓴다 — `dialog:*` 권한을 열지 않는다.
        .plugin(tauri_plugin_dialog::init())
        // 메인·새 창의 위치·크기 저장과 복원(`app_windows::window_state_plugin`). 창 이동·크기·닫기·종료 때 적는다.
        .plugin(app_windows::window_state_plugin())
        .manage(attachment_save::SavedFiles::default())
        // 채널(Stable/Ludicrous)을 고르는 확인·설치. 엔드포인트는 JS 가 못 바꿔서 Rust 명령이다(`update_channel.rs`).
        .manage(update_channel::PendingUpdate::default())
        .manage(idle_update::Downloaded::default())
        .manage(mcp_login_callback::Callbacks::default())
        .manage(daemon_client::DaemonState::new())
        // 알림 클릭을 받는 델리게이트를 세운다(`notification::install`). **기동 때 한 번**
        // 이어야 한다 — 첫 알림을 보낼 때 세우면 그 알림의 클릭을 놓칠 수 있다.
        .setup(|app| {
            // 메인 창은 설정이 아니라 여기서 세운다 — 채널·스레드 새 창 문(`app_windows`)을
            // 빌더에 걸어야 해서다.
            app_windows::build_main(app)?;
            // 트레이 상주(맥이 아닌 OS 만, `tray.rs`). 실패해도 앱은 뜬다 — 그때 닫기는 최소화다.
            #[cfg(not(target_os = "macos"))]
            tray::install(app.handle());
            notification::install(app.handle());
            pinch_zoom::install(app.handle());
            update_channel::spawn_probe(app.handle());
            idle_update::spawn_tick(app.handle());
            // 격리 C 옮기기(P7): 커뮤니티마다 모드로 처음 뜨면 옛 자리 커뮤니티를 색인에 `legacy` 로 적는다(이동 0).
            // 실패해도 앱은 뜬다 — 그때는 옛 자리를 몰라 새 뿌리를 쓴다. 끄는 스위치(`=0`)는 Node 오퍼레이터와 함께 걷었다(P2).
            if let Ok(dir) = tauri::Manager::path(app).app_data_dir() {
                let root = daemon_client::app_data_root(&dir);
                // 색인이 아직 없으면(옛 단일 Node 오퍼레이터를 쓰던 판에서 올라옴) 그 자리에 떠 있던 오퍼레이터를 먼저 내린다 —
                // 색인을 고치기 전에 자리를 읽는다.
                for line in daemon_client::retire_operators_at(&community_root::roots_to_retire_on_switch(&root), &daemon_client::my_bundle_operators()) {
                    eprintln!("harkroom: {line}");
                    daemon_client::log_line(&line);
                }
                let res = community_root::adopt_legacy(&root, &tauri::Manager::path(app).home_dir().unwrap_or_default()).map(|k| k.map(|k| format!("옛 자리를 legacy 칸으로 적었다: {k}")));
                match res {
                    Ok(Some(line)) => eprintln!("harkroom: {line}"),
                    Ok(None) => {}
                    Err(e) => eprintln!("harkroom: 오퍼레이터 색인 옮기기 실패 — {e}"),
                }
            }
            // 기동 확인(`scripts/launch-smoke.sh`)이 "setup 을 지났다"를 읽는 표지. 켜지 않으면 아무것도 안 한다.
            if std::env::var_os("HARKROOM_LAUNCH_SMOKE").is_some() {
                eprintln!("harkroom-launch-smoke: login_item raw_status={:?}", login_item::raw_status());
                #[cfg(target_os = "linux")]
                eprintln!("harkroom-launch-smoke: {}", login_item::smoke_line());
                eprintln!("harkroom-launch-smoke: setup done");
            }
            Ok(())
        })
        // 맥에서 메인 창 X·⌘W 는 창만 숨긴다 — 앱·러너·연결·알림은 계속 돈다(`app_windows::hides_on_close`).
        // Dock 아이콘을 누르면 아래 `run` 의 `Reopen` 이 다시 띄운다. ⌘Q·업데이트 재시작은 이 이벤트를 거치지 않는다.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if app_windows::hides_on_close(window.label()) {
                    api.prevent_close();
                    let _ = window.hide();
                } else if app_windows::is_main_off_mac(window.label()) {
                    // 맥이 아닌 OS 의 메인 창(D2 시안): 트레이에 남기 · 트레이 없음이면 최소화 · 설정 「종료」면 종료 길.
                    let app = window.app_handle();
                    match tray::current_close_action(app) {
                        tray::CloseAction::Hide => {
                            api.prevent_close();
                            let _ = window.hide();
                            tray::first_close_notice(app);
                        }
                        tray::CloseAction::Minimize => {
                            api.prevent_close();
                            let _ = window.minimize();
                        }
                        tray::CloseAction::Quit => {
                            api.prevent_close();
                            tray::request_quit(app);
                        }
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            allow_preview_once,
            secret_get,
            secret_set,
            secret_delete,
            daemon_spawn_runner,
            daemon_kill_runner,
            daemon_list_runners,
            login_path,
            notification::notification_send,
            app_version,
            fda_status,
            fda_open_settings,
            fda_reveal_app,
            login_item_status,
            login_item_set,
            login_item_open_settings,
            operator_cli_path,
            update_channel::app_update_check,
            update_channel::app_update_install,
            idle_update::idle_update_state,
            idle_update::idle_update_note,
            idle_update::idle_update_download,
            idle_update::idle_update_apply,
            idle_update::idle_update_discard,
            concealed_clipboard::clipboard_write_concealed,
            scroll_sync::scroll_sync_read,
            scroll_sync::scroll_sync_log,
            pick_save_target,
            write_saved_attachment,
            reveal_saved_attachment,
            claude_accounts_list,
            operator_server_link_get,
            operator_local_access,
            operator_server_link_retry_now,
            operator_relay_resync,
            claude_accounts_configure,
            claude_account_login_start,
            claude_account_login_submit,
            claude_account_login_cancel,
            claude_account_remove,
            claude_account_open_terminal,
            claude_pool_remove,
            claude_account_move,
            claude_accounts_provider_usage,
            codex_accounts_provider_usage,
            harness_accounts_request,
            operator_register,
            operator_agents_list,
            operator_agent_set,
            operator_agent_provider_lane_set,
            operator_mcp_list,
            operator_mcp_set,
            operator_mcp_set_stdio,
            operator_mcp_remove,
            operator_merge_get,
            operator_merge_set,
            operator_merge_check,
            workspace_cleanup_get,
            workspace_cleanup_settings_set,
            workspace_cleanup_act,
            workspace_cleanup_sweep,
            operator_mcp_auth,
            operator_key_models_fetch,
            mcp_login_listen,
            mcp_login_wait,
            mcp_login_cancel,
            operator_agent_remove,
            tray::tray_attach,
            tray::tray_update,
            tray::app_quit,
            tray::tray_detach,
            tray::tray_quit_ack,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Harkroom")
        .run(|_app, event| match event {
            // 복구 키를 복사하고 60초가 지나기 전에 앱을 끄면 비우기 스레드가 함께 죽는다 — 끝나기 전에 한 번 비운다.
            tauri::RunEvent::Exit => concealed_clipboard::clear_on_exit(),
            // 업데이트·「다시 시작」으로 끝난다 — 새 앱이 앞으로 올 수 있게 표지를 남긴다(`restart_front.rs`).
            #[cfg(target_os = "macos")]
            tauri::RunEvent::ExitRequested { code: Some(tauri::RESTART_EXIT_CODE), .. } => {
                // 쓰지 않을 때의 자동 업데이트는 앞으로 나오지 않는다(`idle_update.rs`).
                if let Some(dir) = _app.path().app_data_dir().ok().filter(|d| !idle_update::is_quiet(d)) {
                    restart_front::mark(&dir);
                }
            }
            // 그 재시작으로 막 뜬 앱이면 앞으로 가져온다. 표지가 없으면(평소 실행·로그인 자동 시작) 아무것도 안 한다.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Ready => {
                if let Some(old_pid) = _app.path().app_data_dir().ok().and_then(|dir| restart_front::take(&dir)) {
                    restart_front::bring_to_front(old_pid);
                }
            }
            // Dock 아이콘 클릭. X 로 숨긴 메인 창을 다시 띄운다 — 새 창만 떠 있어도 메인을 앞으로 가져온다.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => app_windows::show_main(_app),
            _ => {}
        });
}

#[cfg(all(test, unix))]
mod tests {
    //! `#431` 1단계 A 의 회귀선 — **PGID 가 자기 자신인지**를 실제 프로세스로 잰다.
    //!
    //! 왜 이것이 필요한가(실측, 2026-09-05): 앱을 SIGKILL 해도 러너는 살아남았지만 PGID 가
    //! 앱 프로세스 그룹 그대로였고, `kill -TERM -<그 그룹>` 한 번에 러너 전부가 죽었다.
    //! `setsid` 가 빠지면 이 테스트가 그 회귀를 그대로 재현한다 — "되돌려 RED" 절차가
    //! 확인하는 것이 정확히 이것이다.
    use super::detached_command;
    use std::process::Stdio;
    use std::{thread, time::Duration};

    /// 이 프로세스(테스트 러너) 자신의 PGID. 자식이 이것과 **다르면** 분리가 된 것이다.
    fn own_pgid() -> libc::pid_t {
        unsafe { libc::getpgid(0) }
    }

    fn child_pgid(pid: u32) -> libc::pid_t {
        unsafe { libc::getpgid(pid as libc::pid_t) }
    }

    #[test]
    fn setsid_로_띄운_자식의_pgid_는_자기_자신이다() {
        // `sleep` 은 어느 유닉스 기기에도 있고, PGID 를 잴 동안 살아 있게 붙잡아 두는
        // 용도로 충분하다 — 사이드카 자체를 여기서 띄우지 않는 이유는 이 테스트가
        // "분리 메커니즘"만 재기 때문이다(사이드카 존재 여부는 `build:sidecar`의 몫).
        let mut cmd = detached_command(std::path::Path::new("/bin/sleep"));
        cmd.arg("2")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .expect("sleep 을 못 띄웠다 — /bin/sleep 이 있는지 확인하라");
        let pid = child.id();

        // fork 직후 pre_exec 가 setsid 를 걸 시간을 준다 — 경쟁을 피하려고 살짝 기다린다.
        thread::sleep(Duration::from_millis(50));

        let pgid = child_pgid(pid);
        assert_ne!(
            pgid,
            own_pgid(),
            "자식의 PGID({pgid})가 이 테스트 프로세스의 PGID({})와 같다 — \
             setsid 가 빠졌거나 깨졌다는 뜻이다. 이것이 「앱 종료와 러너 생존이 무관하다」가 \
             다시 우연이 되는 그 실패다.",
            own_pgid()
        );
        // 분리된 세션의 리더는 자기 자신의 pid 가 곧 PGID 다(setsid(2) 의 계약).
        assert_eq!(
            pgid, pid as libc::pid_t,
            "PGID 가 자기 자신의 pid 와도 다르다 — 분리는 됐지만 세션 리더가 아니다",
        );

        let _ = child.kill();
        let _ = child.wait();
    }
}
