//! 맥이 아닌 OS 의 트레이 상주(L1a-2, 승인된 D2 시안 — 계획판 s2).
#![cfg_attr(target_os = "macos", allow(dead_code))]
//!
//! - 메인 창 X → 창을 숨기고 트레이에 남는다(러너·연결·알림은 계속). 설정이 「종료」면 종료 길로 간다.
//! - 트레이를 못 띄우면(AppIndicator 확장이 꺼진 GNOME 등) 닫기 = 최소화 — 앱이 안 보이는 채로 숨어 다시 못 여는 일을 막는다.
//! - 처음 숨길 때만 OS 알림 한 번(A안). 데스크톱 알림 플러그인은 버튼·클릭을 전하지 못해(`notification.rs` 머리 주석)
//!   알림은 본문만 싣고, [지금 종료]는 트레이 메뉴의 [Harkroom 종료]가 맡는다(시안의 승인된 대안).
//! - 메뉴: 열기 · 상태 한 줄(누르면 러너 화면) · 로그인할 때 자동 실행 · 종료. 문구는 웹뷰가 i18n 으로 넘긴다
//!   (`tray_update`) — 넘기기 전에는 영어 기본값.
//! - 종료: 웹뷰가 붙어 있으면(`tray_attach`) 「진행 중인 턴이 있으면 확인창」을 웹뷰가 맡고 `app_quit` 으로 끝낸다.
//!   웹뷰가 없으면(로그인 전 화면이 깨졌을 때 등) 바로 끝낸다 — 종료할 길이 막히면 안 된다.
//!   웹뷰는 종료 요청을 받자마자 `tray_quit_ack` 로 답한다. [`QUIT_ACK_TIMEOUT`] 안에 답이 없으면(리스너가
//!   내려갔거나 웹뷰가 멈춤) 그냥 끝낸다 — 리스너 자리가 어긋나도 종료가 막히지 않게 하는 안전판이다(#3049 security).
//!   리스너가 내려갈 때는 `tray_detach` 로 표지를 되돌린다.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

pub const EVENT_QUIT_REQUESTED: &str = "tray://quit-requested";
pub const EVENT_OPEN_RUNNERS: &str = "tray://open-runners";
pub const EVENT_AUTOSTART_CHANGED: &str = "tray://autostart-changed";
const NOTICE_FLAG_FILE: &str = "tray-close-notice-shown";
/// 종료 요청에 웹뷰가 답할 시간. 넘으면 확인창 없이 끝낸다.
pub const QUIT_ACK_TIMEOUT: Duration = Duration::from_secs(3);

/// 웹뷰가 넘기는 문구·상태(`src/lib/tray.ts` 의 `TrayLabels` 와 같은 꼴).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    pub open: String,
    pub status: String,
    pub autostart: String,
    pub quit: String,
    pub tooltip: String,
    pub attention: bool,
    pub notice_title: String,
    pub notice_body: String,
    /// 설정 › 일반 「창을 닫으면」 — true 면 트레이에 남기, false 면 종료.
    pub stay_on_close: bool,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            open: "Open Harkroom".into(),
            status: "Harkroom".into(),
            autostart: "Launch at login".into(),
            quit: "Quit Harkroom".into(),
            tooltip: "Harkroom".into(),
            attention: false,
            notice_title: "Harkroom is still running".into(),
            notice_body: "Closing the window keeps runners and notifications going. Use the tray icon to reopen or quit.".into(),
            stay_on_close: true,
        }
    }
}

struct Items {
    tray: TrayIcon<Wry>,
    open: MenuItem<Wry>,
    status: MenuItem<Wry>,
    /// Windows 는 아직 자동 실행(`login_item`)이 없어 메뉴에서 뺀다(W 단계 전까지) — 그때는 `None`.
    autostart: Option<CheckMenuItem<Wry>>,
    quit: MenuItem<Wry>,
}

#[derive(Default)]
pub struct TrayState {
    available: AtomicBool,
    webview_attached: AtomicBool,
    labels: Mutex<TrayLabels>,
    items: Mutex<Option<Items>>,
    attention: AtomicBool,
    /// 보낸 종료 요청 번호와 웹뷰가 답한 번호(`tray_quit_ack`). 안전판이 둘을 견준다.
    quit_sent: AtomicU64,
    quit_acked: AtomicU64,
}

/// 메인 창 닫기를 어떻게 바꿀지.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    Hide,
    Minimize,
    Quit,
}

pub fn close_action(tray_available: bool, stay_on_close: bool) -> CloseAction {
    match (stay_on_close, tray_available) {
        (false, _) => CloseAction::Quit,
        (true, true) => CloseAction::Hide,
        (true, false) => CloseAction::Minimize,
    }
}

pub fn current_close_action(app: &AppHandle) -> CloseAction {
    let st = app.state::<TrayState>();
    let stay = st.labels.lock().map(|l| l.stay_on_close).unwrap_or(true);
    close_action(st.available.load(Ordering::SeqCst), stay)
}

/// 트레이 아이콘을 그린다(32px RGBA). 로고의 7줄 파형 — Linux 는 흰 단색(GNOME 위쪽 막대는 늘 검정),
/// Windows 는 밝은·어두운 작업 표시줄 둘 다에서 보이게 회색 줄 + 가운데 줄만 주황. 주의면 오른쪽 위 노란 점.
pub fn icon_rgba(attention: bool) -> Vec<u8> {
    const N: usize = 32;
    let mut px = vec![0u8; N * N * 4];
    // (x 중심, 위, 아래) — 16 격자 값(`d2-tray.html` 의 symbol #wave)을 2배.
    let bars: [(f32, f32, f32); 7] = [
        (2.0, 6.5, 9.5),
        (4.0, 5.2, 10.8),
        (6.0, 3.8, 12.2),
        (8.0, 2.2, 13.8),
        (10.0, 4.1, 11.9),
        (12.0, 5.6, 10.4),
        (14.0, 6.6, 9.4),
    ];
    let windows = cfg!(target_os = "windows");
    for (i, (cx, top, bottom)) in bars.iter().enumerate() {
        let rgb: [u8; 3] = if !windows {
            [255, 255, 255]
        } else if i == 3 {
            [0xE8, 0x61, 0x3C]
        } else {
            [0x8A, 0x8A, 0x8A]
        };
        for y in 0..N {
            for x in 0..N {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (cx, top, bottom) = (cx * 2.0, top * 2.0, bottom * 2.0);
                // 굵기 3.2px 둥근 끝 선분까지의 거리.
                let dy = if fy < top { top - fy } else if fy > bottom { fy - bottom } else { 0.0 };
                let d = ((fx - cx).powi(2) + dy.powi(2)).sqrt();
                let a = (1.6 + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    let o = (y * N + x) * 4;
                    px[o..o + 3].copy_from_slice(&rgb);
                    px[o + 3] = px[o + 3].max((a * 255.0) as u8);
                }
            }
        }
    }
    if attention {
        let (cx, cy, r) = (25.0f32, 7.0f32, 5.0f32);
        for y in 0..N {
            for x in 0..N {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (r + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    let o = (y * N + x) * 4;
                    px[o..o + 4].copy_from_slice(&[0xF0, 0xB4, 0x3C, (a * 255.0) as u8]);
                }
            }
        }
    }
    px
}

fn icon(attention: bool) -> Image<'static> {
    Image::new_owned(icon_rgba(attention), 32, 32)
}

/// 기동 때 한 번(`main.rs` setup). 실패해도 앱은 뜬다 — 그때는 닫기가 최소화가 된다.
pub fn install(app: &AppHandle) {
    match build(app) {
        Ok(items) => {
            let st = app.state::<TrayState>();
            st.available.store(true, Ordering::SeqCst);
            *st.items.lock().unwrap() = Some(items);
        }
        Err(e) => eprintln!("harkroom: 트레이를 띄우지 못했다(닫기 = 최소화) — {e}"),
    }
}

fn build(app: &AppHandle) -> tauri::Result<Items> {
    let l = TrayLabels::default();
    let open = MenuItem::with_id(app, "tray-open", &l.open, true, None::<&str>)?;
    let status = MenuItem::with_id(app, "tray-status", &l.status, true, None::<&str>)?;
    // 자동 실행을 지원하는 OS(macOS 13+·Linux XDG·Windows HKCU Run)에서만 둔다.
    let autostart = if crate::login_item::status() == crate::login_item::Status::Unsupported {
        None
    } else {
        let on = crate::login_item::status() == crate::login_item::Status::On;
        Some(CheckMenuItem::with_id(app, "tray-autostart", &l.autostart, true, on, None::<&str>)?)
    };
    let quit = MenuItem::with_id(app, "tray-quit", &l.quit, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &status])?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    if let Some(a) = &autostart {
        menu.append(a)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&quit)?;
    let tray = TrayIconBuilder::with_id("harkroom-tray")
        .icon(icon(false))
        .tooltip(&l.tooltip)
        .menu(&menu)
        // Windows 관례: 왼쪽 클릭 = 창 열기, 오른쪽 = 메뉴. GNOME AppIndicator 는 늘 메뉴라 첫 줄이 「열기」다.
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                crate::app_windows::show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(Items { tray, open, status, autostart, quit })
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "tray-open" => crate::app_windows::show_main(app),
        "tray-status" => {
            crate::app_windows::show_main(app);
            let _ = app.emit(EVENT_OPEN_RUNNERS, ());
        }
        "tray-autostart" => {
            let want = crate::login_item::status() != crate::login_item::Status::On;
            let res = crate::login_item::set(want);
            let now = crate::login_item::status() == crate::login_item::Status::On;
            if let Some(a) = app.state::<TrayState>().items.lock().unwrap().as_ref().and_then(|i| i.autostart.as_ref()) {
                let _ = a.set_checked(now);
            }
            if let Err(e) = res {
                eprintln!("harkroom: 트레이에서 자동 실행을 바꾸지 못했다 — {e}");
            }
            let _ = app.emit(EVENT_AUTOSTART_CHANGED, now);
        }
        "tray-quit" => request_quit(app),
        _ => {}
    }
}

/// 종료 요청(트레이 [종료]·닫기 설정 「종료」). 웹뷰가 붙어 있으면 창을 보이고 웹뷰에 맡긴다(진행 중인 턴 확인창).
/// 웹뷰가 [`QUIT_ACK_TIMEOUT`] 안에 `tray_quit_ack` 로 답하지 않으면 그냥 끝낸다(안전판).
pub fn request_quit(app: &AppHandle) {
    let st = app.state::<TrayState>();
    if !st.webview_attached.load(Ordering::SeqCst) {
        app.exit(0);
        return;
    }
    let seq = st.quit_sent.fetch_add(1, Ordering::SeqCst) + 1;
    crate::app_windows::show_main(app);
    let _ = app.emit(EVENT_QUIT_REQUESTED, ());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(QUIT_ACK_TIMEOUT);
        let st = app.state::<TrayState>();
        if !quit_was_acked(st.quit_acked.load(Ordering::SeqCst), seq) {
            eprintln!("harkroom: 종료 요청에 웹뷰가 답하지 않아 그냥 끝낸다");
            app.exit(0);
        }
    });
}

/// 요청 `seq` 뒤로 웹뷰가 한 번이라도 답했나. 답 번호는 그때까지 보낸 요청 번호다.
pub fn quit_was_acked(acked: u64, seq: u64) -> bool {
    acked >= seq
}

/// 창을 숨긴 뒤 부른다 — 처음 한 번만 OS 알림을 띄우고 앱 데이터 폴더에 표지를 남긴다.
pub fn first_close_notice(app: &AppHandle) {
    let Ok(dir) = app.path().app_data_dir() else { return };
    let flag = dir.join(NOTICE_FLAG_FILE);
    if flag.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&flag, b"1");
    let (title, body) = {
        let l = app.state::<TrayState>().labels.lock().unwrap().clone();
        (l.notice_title, l.notice_body)
    };
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title(title).body(body).show();
}

/// 웹뷰가 뜨면 부른다. 트레이가 떠 있는지(설정의 경고 한 줄)를 돌려준다.
#[tauri::command]
pub fn tray_attach(app: AppHandle) -> bool {
    let st = app.state::<TrayState>();
    st.webview_attached.store(true, Ordering::SeqCst);
    st.available.load(Ordering::SeqCst)
}

/// 종료 리스너가 내려갈 때 부른다 — 그 뒤 종료 요청은 확인창 없이 바로 끝낸다.
#[tauri::command]
pub fn tray_detach(app: AppHandle) {
    app.state::<TrayState>().webview_attached.store(false, Ordering::SeqCst);
}

/// 웹뷰가 종료 요청을 받았다는 답. 확인창을 띄운 뒤 사람이 고르는 동안 안전판이 끝내지 않게 한다.
#[tauri::command]
pub fn tray_quit_ack(app: AppHandle) {
    let st = app.state::<TrayState>();
    st.quit_acked.store(st.quit_sent.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// 문구·상태를 갈아 끼운다. 아이콘은 주의 여부가 바뀔 때만 바꾼다(AppIndicator 깜빡임 줄이기).
#[tauri::command]
pub fn tray_update(app: AppHandle, labels: TrayLabels) {
    let st = app.state::<TrayState>();
    if let Some(items) = st.items.lock().unwrap().as_ref() {
        let _ = items.open.set_text(&labels.open);
        let _ = items.status.set_text(&labels.status);
        let _ = items.quit.set_text(&labels.quit);
        let _ = items.tray.set_tooltip(Some(&labels.tooltip));
        if st.attention.swap(labels.attention, Ordering::SeqCst) != labels.attention {
            let _ = items.tray.set_icon(Some(icon(labels.attention)));
        }
        if let Some(a) = &items.autostart {
            let on = crate::login_item::status() == crate::login_item::Status::On;
            let _ = a.set_text(&labels.autostart);
            let _ = a.set_checked(on);
        }
    }
    *st.labels.lock().unwrap() = labels;
}

/// 웹뷰의 확인(또는 확인이 필요 없음) 뒤 실제로 끝낸다.
#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 닫기_동작은_설정과_트레이_유무로_정해진다() {
        assert_eq!(close_action(true, true), CloseAction::Hide);
        assert_eq!(close_action(false, true), CloseAction::Minimize);
        assert_eq!(close_action(true, false), CloseAction::Quit);
        assert_eq!(close_action(false, false), CloseAction::Quit);
    }

    #[test]
    fn 종료_안전판은_요청_뒤_답이_있어야_멈춘다() {
        assert!(!quit_was_acked(0, 1));
        assert!(quit_was_acked(1, 1));
        // 앞 요청에만 답하고 새 요청엔 답이 없으면 끝낸다.
        assert!(!quit_was_acked(1, 2));
        assert!(quit_was_acked(3, 2));
    }

    #[test]
    fn 아이콘은_32px_rgba이고_주의면_노란_점이_있다() {
        let plain = icon_rgba(false);
        let warn = icon_rgba(true);
        assert_eq!(plain.len(), 32 * 32 * 4);
        let o = (7 * 32 + 25) * 4;
        assert_eq!(plain[o + 3], 0);
        assert_eq!(&warn[o..o + 3], &[0xF0, 0xB4, 0x3C]);
        // 가운데 줄(8 → 16px)의 한가운데는 칠해져 있다.
        let c = (16 * 32 + 16) * 4;
        assert_eq!(plain[c + 3], 255);
    }
}
