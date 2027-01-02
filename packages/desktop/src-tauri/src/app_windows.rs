//! 채널·스레드를 **새 창으로 띄우는 문**(designer 판 3, 소유자 결정 W1~W4).
//!
//! ## 왜 `window.open` 인가
//!
//! 연결(WebSocket)·알림·읽음은 앱 전체에 **하나**여야 한다 — 창마다 컨트롤러를 띄우면
//! 같은 메시지에 OS 알림이 창 수만큼 뜨고, 읽음 위치가 두 벌이 된다. Tauri 의 일반 창
//! (`WebviewWindowBuilder` 로 만든 창)은 **자기 자바스크립트 세계**를 따로 가지므로 스토어를
//! 나눠 쓸 수 없다. 반면 메인 웹뷰가 `window.open` 으로 연 창은 같은 웹뷰 설정을 물려받아
//! 오프너와 **같은 출처의 `Window` 객체**로 이어진다 — 메인의 React 가 그 문서에 포털로
//! 그리면 스토어·컨트롤러는 메인 하나 그대로다. 새 창은 그리기만 한다.
//!
//! ## 무엇을 열어 주는가
//!
//! 앱이 스스로 여는 창 하나뿐이다: `about:blank#hk-win=<key>`. 그 밖의 요청(본문 링크의
//! `target=_blank`, 웹뷰 기본 메뉴의 `Open Link in New Window` …)은 **거절한다** — 그 길은
//! 지금까지 아무것도 열지 않았고(`on_new_window` 가 없으면 WKWebView 는 nil 을 돌려준다),
//! 이 파일이 그 문을 넓히지 않는다. 바깥 주소는 `external_link` 가 브라우저로 넘긴다.
//!
//! **전제**: `popup_label` 은 어느 프레임이 요청했는지 모른다. 메인 안의 다른 출처 프레임(미리보기 iframe)은
//! `sandbox` 에 `allow-popups` 가 없어 이 문에 닿지 못한다. 어떤 iframe 이든 `allow-popups` 를 주는 순간 그
//! 프레임이 `hk-win` 키로 자기 출처의 창을 열 수 있게 된다 — 그때는 이 문에서 요청한 프레임을 가려야 한다.

use tauri::Url;

/// 메인 창의 라벨. `tauri.conf.json` 의 창 선언과 capabilities 가 같은 값을 쓴다.
pub const MAIN_LABEL: &str = "main";

/// 새 창 라벨의 머리. 키(`thread-<uuid>` 같은 것)를 붙여 라벨을 만든다 — 키가 같으면 라벨도
/// 같아서, 이미 띄운 창을 화면이 라벨로 다시 찾는다(`src/lib/appWindows.ts`).
pub const POPUP_PREFIX: &str = "win-";

/// `window.open` 요청이 앱이 연 창이면 그 창의 라벨을, 아니면 `None`(거절).
///
/// 키는 `[a-z0-9-]` 1~80자만 받는다 — 라벨 문법(영숫자·`-`·`/`·`:`·`_`)보다 좁게 잡아
/// 이상한 키가 라벨을 깨거나 다른 창 라벨을 흉내 내지 못하게 한다.
///
/// **`#` 이 `%23` 으로 온다**(실측, Tauri 2.11.5·wry 0.55, 2026-10-06): WKWebView 가 넘기는
/// `absoluteString` 이 `about:blank%23hk-win=…` 이라 `Url::fragment()` 가 비어 있다. 두 꼴을 다 받되
/// 머리(`about:blank`) 뒤는 정확히 이 꼴이어야 한다.
pub fn popup_label(url: &Url) -> Option<String> {
    let rest = url.as_str().strip_prefix("about:blank")?;
    let key = rest.strip_prefix("#hk-win=").or_else(|| rest.strip_prefix("%23hk-win="))?;
    let ok = !key.is_empty()
        && key.len() <= 80
        && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| format!("{POPUP_PREFIX}{key}"))
}

/// 메인 창을 세운다. 설정의 창 선언(`create: false`)을 그대로 쓰고 새 창 문만 단다 —
/// 설정에 선언된 창은 빌더를 거치지 않아 `on_new_window` 를 걸 자리가 없다.
pub fn build_main<R: tauri::Runtime>(app: &tauri::App<R>) -> tauri::Result<()> {
    use tauri::Manager as _;
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_LABEL)
        .cloned()
        .expect("tauri.conf.json 에 main 창이 있어야 한다");
    let handle = app.handle().clone();
    // 로그인 항목으로 떴으면 창 없이 둔다(`login_item.rs`) — 웹뷰는 숨은 채 돌아 오퍼레이터·러너를 세운다.
    // Dock 아이콘을 누르면 `RunEvent::Reopen` 이 띄운다.
    let at_login = crate::login_item::launched_at_login();
    if std::env::var_os("HARKROOM_LAUNCH_SMOKE").is_some() {
        eprintln!("harkroom-launch-smoke: launched_at_login={at_login}");
    }
    let quiet = app.path().app_data_dir().ok().and_then(|dir| crate::idle_update::take_quiet(&dir));
    let quiet_launch = quiet.is_some();
    // 창은 **숨긴 채** 만들고 위치를 되살린 뒤에 보인다(`show_after_restore`) — 가운데에 떴다가 옮겨지는 깜빡임을 없앤다.
    let main = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?
        .visible(false)
        .on_new_window(move |url, features| {
            let Some(label) = popup_label(&url) else {
                return tauri::webview::NewWindowResponse::Deny;
            };
            // 같은 라벨이 이미 있으면 새로 만들지 않는다. 화면은 먼저 라벨로 찾아 앞으로
            // 가져오므로 여기 오는 일은 거의 없지만, 두 번 눌러 겹친 요청이 창을 둘 만들면 안 된다.
            if let Some(existing) = handle.get_webview_window(&label) {
                let _ = existing.set_focus();
                return tauri::webview::NewWindowResponse::Deny;
            }
            let built = tauri::WebviewWindowBuilder::new(
                &handle,
                &label,
                tauri::WebviewUrl::External(url.clone()),
            )
            .window_features(features)
            // 위치·크기는 `window-state` 플러그인이 라벨로 되살린다(`window_state_plugin`). 숨긴 채 만들어 옮겨지는 것이 안 보이게 한다.
            .visible(false)
            .title("Harkroom")
            // 최소 크기는 판 3: 스레드 창 360×420, 채널 창 520×480.
            .min_inner_size(
                if label.starts_with("win-channel-") { 520.0 } else { 360.0 },
                if label.starts_with("win-channel-") { 480.0 } else { 420.0 },
            )
            .disable_drag_drop_handler()
            // 창 제목은 화면이 정한다(`#채널 · 루트 첫 줄`) — 포털 문서의 `document.title` 을 따른다.
            .on_document_title_changed(|window, title| {
                let _ = window.set_title(&title);
            })
            .build();
            match built {
                Ok(window) => {
                    // 조용히 다시 뜬 앱이 되살리는 창은 뒤에서 연다. 사람이 누른 것이면 그 손길로 앱이 이미 앞에 있다.
                    if quiet_launch && !crate::idle_update::app_is_active() {
                        show_behind(&window);
                    } else {
                        show_after_restore(&window);
                    }
                    tauri::webview::NewWindowResponse::Create { window }
                }
                Err(_) => tauri::webview::NewWindowResponse::Deny,
            }
        })
        .build()?;
    allow_script_windows(&main);
    match quiet {
        // 쓰지 않을 때의 자동 업데이트로 다시 떴다 — 숨겨 둔 창은 숨긴 채로, 보이던 창은 초점을 빼앗지 않고 보인다.
        Some(q) => {
            if q.shown {
                show_behind(&main);
            }
        }
        None if config.visible && !at_login => show_after_restore(&main),
        None => {}
    }
    Ok(())
}

/// 창 위치·크기를 저장하고 되살리는 플러그인(소유자 결정 B, 2026-12-09).
///
/// **왜 웹 쪽 `screenX/screenY` 가 아닌가**: WKWebView 에서 그 값은 늘 가짜다(x=0, y=주 화면 높이) — wry 가 창 틀을
/// 알려 주는 WebKit 콜백을 구현하지 않아서다. 그래서 그 값으로 되살린 새 창이 모두 주 화면 왼쪽 아래에 겹쳐 떴다.
/// 플러그인은 Rust 창 API(물리 px)로 읽고, 창 이동·크기 변경·닫기·앱 종료(`RunEvent::Exit`, 업데이트 재시작 포함) 때 적는다.
///
/// - 대상: 메인과 새 창(`win-*`)만(`tracks_state`). 새 창은 라벨이 키라서 같은 스레드·채널 창이 같은 자리로 돌아온다.
/// - 상태: 위치·크기·최대화만. **보임(VISIBLE)은 빼다** — 넣으면 로그인 항목으로 숨긴 채 뜬 메인이나 X 로 숨긴 메인을
///   플러그인이 다시 보이게 한다. 장식(DECORATIONS)은 메인의 오버레이 제목줄을 건드리므로 뺀다.
/// - 화면 밖: 저장 좌표가 지금 어느 모니터와도 겹치지 않으면 위치는 되살리지 않는다(플러그인 `restore_state`) —
///   그때 창은 tao 기본 자리(주 화면 가운데)에 뜬다.
pub fn window_state_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use tauri_plugin_window_state::{Builder, StateFlags};
    Builder::default()
        .with_state_flags(StateFlags::POSITION | StateFlags::SIZE | StateFlags::MAXIMIZED)
        .with_filter(tracks_state)
        .build()
}

/// 위치를 저장·복원할 창인가 — 메인과 앱이 연 새 창(`win-*`). 그 밖의 창은 앱에 없지만, 생겨도 여기 들지 않는다.
pub fn tracks_state(label: &str) -> bool {
    label == MAIN_LABEL || label.starts_with(POPUP_PREFIX)
}

/// 창을 보이되 앱을 앞으로 가져오지 않는다 — 다른 앱을 쓰는 사람의 초점과 화면을 빼앗지 않는다.
#[cfg(target_os = "macos")]
fn show_behind<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let w = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(ns) = w.ns_window() else { return };
        // SAFETY: 메인 스레드에서, 살아 있는 창에 부른다. `orderBack:` 은 앱을 활성으로 만들지 않는다.
        unsafe {
            use objc2::{msg_send, runtime::AnyObject};
            let ns = ns as *mut AnyObject;
            let _: () = msg_send![ns, orderBack: std::ptr::null::<AnyObject>()];
        }
    });
}
#[cfg(not(target_os = "macos"))]
fn show_behind<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let _ = window.show();
}

/// 플러그인이 위치를 되살린 **뒤에** 창을 보인다. 플러그인의 복원은 창이 붙을 때 `run_on_main_thread` 로 줄을 서므로
/// (tauri `manager/window.rs` `attach_window`), 빌드가 끝난 뒤 같은 줄에 세운 보이기는 그 뒤에 돈다.
fn show_after_restore<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let w = window.clone();
    let _ = window.run_on_main_thread(move || {
        let _ = w.show();
        let _ = w.set_focus();
    });
}

/// 창 X·⌘W 를 **숨김**으로 바꿀 창인가. macOS 의 메인 창만이다 — 맥 앱 관례(Slack·메일)대로
/// 마지막 창을 닫아도 앱은 살아 있어야 연결·러너·알림이 끊기지 않는다. 메인 창을 실제로 닫으면
/// 웹뷰(스토어·컨트롤러·연결)가 함께 사라지고, 새 창(`win-*`)은 그 웹뷰가 포털로 그리던 것이라
/// 껍데기만 남는다. 새 창은 지금처럼 그냥 닫는다. 맥이 아닌 OS 는 `is_main_off_mac` → `tray.rs` 가 정한다.
///
/// **종료 경로는 여기를 지나지 않는다**(Tauri 2.11.5·tao 0.35.3 소스로 확인): ⌘Q·메뉴 Quit 은
/// `NSApp terminate:` → 루프 끝, 업데이트 뒤 재시작(`plugin-process` 의 `request_restart`)은
/// `RunEvent::ExitRequested`·`Exit` 로 간다 — 어느 쪽도 창마다 `CloseRequested` 를 보내지 않으니
/// 숨김이 종료를 막을 수 없다.
pub fn hides_on_close(label: &str) -> bool {
    cfg!(target_os = "macos") && label == MAIN_LABEL
}

/// 맥이 아닌 OS 의 메인 창인가 — 닫기를 트레이 설정(`tray::current_close_action`)으로 바꾼다(L1a-2).
pub fn is_main_off_mac(label: &str) -> bool {
    !cfg!(target_os = "macos") && label == MAIN_LABEL
}

/// 숨긴(또는 최소화한) 메인 창을 다시 앞으로. Dock 아이콘 클릭(`RunEvent::Reopen`)과 알림 클릭이 쓴다.
pub fn show_main<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri::Manager as _;
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 재시작 복원(W2)은 사람이 누르지 않은 `window.open` 이다. WKWebView 는 기본으로 그것을
/// 막는다(`javaScriptCanOpenWindowsAutomatically = NO`). 메인 웹뷰에서만 켠다 — 열 수 있는
/// 것은 위 `popup_label` 이 받은 창뿐이라 이 스위치가 바깥 문을 넓히지 않는다.
#[cfg(target_os = "macos")]
fn allow_script_windows<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let _ = window.with_webview(|webview| unsafe {
        use objc2::{msg_send, runtime::AnyObject};
        let view = webview.inner() as *mut AnyObject;
        let config: *mut AnyObject = msg_send![view, configuration];
        let prefs: *mut AnyObject = msg_send![config, preferences];
        let _: () = msg_send![prefs, setJavaScriptCanOpenWindowsAutomatically: true];
    });
}

#[cfg(not(target_os = "macos"))]
fn allow_script_windows<R: tauri::Runtime>(_window: &tauri::WebviewWindow<R>) {}

#[cfg(test)]
mod tests {
    use super::{hides_on_close, popup_label, tracks_state};
    use tauri::Url;

    fn label(s: &str) -> Option<String> {
        popup_label(&Url::parse(s).unwrap())
    }

    #[test]
    fn 앱이_연_창만_라벨을_받는다() {
        assert_eq!(
            label("about:blank#hk-win=thread-0b7e2c1a-1111-4a4a-9c9c-123456789abc").as_deref(),
            Some("win-thread-0b7e2c1a-1111-4a4a-9c9c-123456789abc")
        );
        assert_eq!(label("about:blank#hk-win=channel-abc").as_deref(), Some("win-channel-abc"));
        // WKWebView 가 실제로 넘기는 꼴
        assert_eq!(label("about:blank%23hk-win=channel-abc").as_deref(), Some("win-channel-abc"));
    }

    #[test]
    fn 그_밖의_새_창_요청은_거절한다() {
        // 본문 링크·기본 메뉴의 Open Link in New Window
        assert_eq!(label("https://github.com/izagood/harkroom"), None);
        assert_eq!(label("tauri://localhost/index.html"), None);
        assert_eq!(label("about:blank"), None);
        assert_eq!(label("about:blank#other=thread-x"), None);
        // 라벨 문법을 깨거나 다른 창을 흉내 내는 키
        assert_eq!(label("about:blank#hk-win="), None);
        assert_eq!(label("about:blank#hk-win=../main"), None);
        assert_eq!(label("about:blank#hk-win=Thread-X"), None);
        assert_eq!(label("about:blank#hk-win=a:b"), None);
        assert_eq!(label(&format!("about:blank#hk-win={}", "a".repeat(81))), None);
        assert_eq!(label("about:srcdoc#hk-win=thread-x"), None);
        assert_eq!(label("about:blank?x=1#hk-win=thread-x"), None);
        assert_eq!(label("about:blank%23hk-win=thread-x%23hk-win=main"), None);
        assert_eq!(label("about:blankx#hk-win=thread-x"), None);
    }

    #[test]
    fn 위치를_저장하는_창은_메인과_새_창뿐이다() {
        assert!(tracks_state("main"));
        assert!(tracks_state("win-thread-0b7e2c1a-1111-4a4a-9c9c-123456789abc"));
        assert!(tracks_state("win-channel-abc"));
        assert!(!tracks_state("Main"));
        assert!(!tracks_state("settings"));
        assert!(!tracks_state("xwin-channel-abc"));
    }

    #[test]
    fn 창_닫기를_숨김으로_바꾸는_것은_맥의_메인_창뿐이다() {
        assert_eq!(hides_on_close("main"), cfg!(target_os = "macos"));
        assert!(!hides_on_close("win-thread-0b7e2c1a-1111-4a4a-9c9c-123456789abc"));
        assert!(!hides_on_close("win-channel-abc"));
        assert!(!hides_on_close("Main"));
    }
}
