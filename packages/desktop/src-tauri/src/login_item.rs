//! 「로그인할 때 자동으로 시작」 — macOS 로그인 항목(`SMAppService.mainAppService`, macOS 13+).
//!
//! ## 왜 앱째(mainApp)인가
//!
//! 오퍼레이터는 앱이 띄우는 자식이고, 오퍼레이터를 세우고 등록하는 일(`controller.ts::ensureOperatorAndRegister`)과
//! 러너를 띄우는 일은 앱(웹뷰)이 한다. 오퍼레이터만 로그인 항목(`SMAppService.agent` + LaunchAgent plist)으로 띄우면
//! 그 일을 앱 밖으로 옮겨야 하고, 앱이 나중에 떴을 때 이미 떠 있는 오퍼레이터와 두 갈래가 된다. 앱을 **창 없이**
//! 띄우면 지금 길이 그대로 돈다 — 그래서 앱째 띄운다.
//!
//! ## 왜 tauri-plugin-autostart 가 아닌가
//!
//! 그 플러그인의 macOS 구현은 LaunchAgent plist 를 직접 쓰거나 AppleScript 로 System Events 를 부른다 — 켜짐/꺼짐만
//! 알고 「macOS 승인 대기」를 읽지 못하며, AppleScript 길은 자동화 권한 창을 하나 더 띄운다. `SMAppService` 는
//! 새 크레이트 없이(이미 끌고 있는 objc2) 부를 수 있고 상태(꺼짐·켜짐·승인 필요)를 돌려준다.
//!
//! ## 표면
//!
//! 웹뷰가 넘기는 것은 켜기/끄기 불리언 하나뿐이다. 무엇을 등록할지(이 앱 번들)·어느 설정 화면을 열지는 여기서 정한다.

/// 웹뷰에 돌려주는 상태. 문자열 꼴은 `src/lib/loginItem.ts` 의 `LoginItemStatus` 와 같다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// macOS 13 미만·macOS 밖 — 묶음째 숨긴다.
    Unsupported,
    /// 등록 안 됨(한 번도 안 켰거나, 시스템 설정에서 지웠다).
    Off,
    /// 등록됨 — 다음 로그인 때 뜬다.
    On,
    /// 등록은 했는데 사람이 시스템 설정 › 로그인 항목에서 허용해야 한다.
    Approval,
    /// 그 밖(문서에 없는 값) — 지어내지 않는다.
    Unknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Unsupported => "unsupported",
            Status::Off => "off",
            Status::On => "on",
            Status::Approval => "approval",
            Status::Unknown => "unknown",
        }
    }

    /// `SMAppServiceStatus` 값 → 상태. 0 notRegistered · 1 enabled · 2 requiresApproval · 3 notFound.
    ///
    /// `mainApp` 의 3(notFound)은 꺼짐이다 — macOS 26 실측: 한 번도 등록 안 한 번들도, 등록했다가 시스템 설정
    /// › 로그인 항목에서 「-」로 지운 번들도 3 을 준다(`unregister` 뒤에만 0). 번들을 같은 자리에 갈아 끼워도(업데이트) 1 은 남는다.
    pub fn from_raw(raw: isize) -> Self {
        match raw {
            0 | 3 => Status::Off,
            1 => Status::On,
            2 => Status::Approval,
            _ => Status::Unknown,
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Status;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSError;

    // `SMAppService` 는 ServiceManagement 프레임워크에 있다. 클래스는 이름으로 찾으므로(`AnyClass::get`)
    // macOS 13 미만에서도 앱이 뜨고, 그때는 `Unsupported` 다.
    #[link(name = "ServiceManagement", kind = "framework")]
    extern "C" {}

    fn class() -> Option<&'static AnyClass> {
        AnyClass::get(c"SMAppService")
    }

    fn main_app() -> Option<Retained<AnyObject>> {
        let cls = class()?;
        // SAFETY: `+[SMAppService mainAppService]` 는 인자 없이 객체를 돌려준다(macOS 13+, 클래스가 있을 때만 여기 온다).
        unsafe { msg_send![cls, mainAppService] }
    }

    /// `SMAppServiceStatus` 날값. macOS 13 미만이면 None.
    pub fn raw_status() -> Option<isize> {
        let svc = main_app()?;
        // SAFETY: `status` 는 NSInteger(`SMAppServiceStatus`)를 돌려준다.
        Some(unsafe { msg_send![&*svc, status] })
    }

    pub fn status() -> Status {
        raw_status().map_or(Status::Unsupported, Status::from_raw)
    }

    pub fn set(enabled: bool) -> Result<Status, String> {
        let svc = main_app().ok_or("login items need macOS 13 or later")?;
        // SAFETY: 두 메서드 모두 `- (BOOL)xxxAndReturnError:(NSError **)` 꼴이다 — objc2 의 `_` 오류 관례가 그 꼴을 받는다.
        let res: Result<(), Retained<NSError>> = unsafe {
            if enabled {
                msg_send![&*svc, registerAndReturnError: _]
            } else {
                msg_send![&*svc, unregisterAndReturnError: _]
            }
        };
        match res {
            Ok(()) => Ok(status()),
            Err(e) => {
                // 꺼진 것을 또 끄면 macOS 가 오류를 낸다 — 바라는 결과(꺼짐)와 같으면 실패로 치지 않는다.
                let now = status();
                if !enabled && now == Status::Off {
                    return Ok(now);
                }
                Err(format!("{} (code {})", e.localizedDescription(), e.code()))
            }
        }
    }

    pub fn open_settings() -> Result<(), String> {
        let cls = class().ok_or("login items need macOS 13 or later")?;
        // SAFETY: `+[SMAppService openSystemSettingsLoginItems]` — 인자·반환 없음. 시스템 설정의 로그인 항목 화면을 연다.
        unsafe {
            let _: () = msg_send![cls, openSystemSettingsLoginItems];
        }
        Ok(())
    }

    /// 이 프로세스가 **로그인 항목으로** 떴는가. macOS 는 로그인 때 띄운 앱의 첫 Apple Event(`kAEOpenApplication`)에
    /// `keyAEPropData = keyAELaunchedAsLogInItem` 을 싣는다. 이 이벤트는 앱이 뜨는 동안(setup)만 「지금 이벤트」다.
    pub fn launched_at_login() -> bool {
        use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
        const fn code(s: &[u8; 4]) -> u32 {
            u32::from_be_bytes(*s)
        }
        let Some(ev) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
            return false;
        };
        // `eventID`·`paramDescriptorForKeyword:` 는 objc2-foundation 에서 objc2-core-services 기능 뒤에 있다 — 크레이트를
        // 새로 들이지 않으려고 같은 메서드를 직접 부른다.
        // SAFETY: `- (AEEventID)eventID`(FourCharCode), `- (NSAppleEventDescriptor *)paramDescriptorForKeyword:(AEKeyword)`.
        let id: u32 = unsafe { msg_send![&*ev, eventID] };
        let prop: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![&*ev, paramDescriptorForKeyword: code(b"prdt")] };
        id == code(b"oapp") && prop.map(|d| d.enumCodeValue()) == Some(code(b"lgit"))
    }
}

#[cfg(target_os = "macos")]
pub use mac::{launched_at_login, open_settings, raw_status, set, status};

/// Linux: XDG autostart(`$XDG_CONFIG_HOME/autostart/harkroom.desktop`, L1a). macOS 로그인 항목과 같은 뜻 —
/// 로그인하면 앱째 **창 없이** 뜬다(`--autostart` 인자로 `launched_at_login` 이 안다).
///
/// 무엇을 띄울지는 여기서 정한다(웹뷰는 불리언만 넘긴다): AppImage 로 떴으면 `$APPIMAGE`(그 파일), 아니면 지금 실행
/// 파일(deb 은 `/usr/bin/harkroom`). 우리가 쓴 파일인지는 `X-Harkroom-Autostart=1` 줄로 가린다 — 사람이 손으로 만든 같은
/// 이름 파일을 끄기가 지우지 않는다.
#[cfg(target_os = "linux")]
mod xdg {
    use super::Status;
    use std::path::{Path, PathBuf};

    pub const FILE_NAME: &str = "harkroom.desktop";
    pub const MARKER: &str = "X-Harkroom-Autostart=1";
    pub const ARG: &str = "--autostart";

    pub fn dir_from(xdg_config_home: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
        match xdg_config_home {
            // 명세: 절대 경로가 아니면 무시한다.
            Some(x) if x.starts_with('/') => Some(PathBuf::from(x).join("autostart")),
            _ => home.map(|h| h.join(".config").join("autostart")),
        }
    }

    fn file() -> Option<PathBuf> {
        let x = std::env::var("XDG_CONFIG_HOME").ok();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        dir_from(x.as_deref(), home.as_deref()).map(|d| d.join(FILE_NAME))
    }

    /// Desktop Entry 명세의 Exec 인자 따옴표: `"…"` 안에서 `"` `` ` `` `$` `\` 를 역슬래시로, `%` 는 `%%` 로.
    pub fn exec_quote(arg: &str) -> String {
        let mut out = String::from("\"");
        for c in arg.chars() {
            match c {
                '"' | '`' | '$' | '\\' => {
                    out.push('\\');
                    out.push(c);
                }
                '%' => out.push_str("%%"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    }

    pub fn entry_text(exe: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=Harkroom\nExec={} {ARG}\nIcon=harkroom\nTerminal=false\nX-GNOME-Autostart-enabled=true\n{MARKER}\n",
            exec_quote(exe)
        )
    }

    /// 파일 글 → 상태. 우리 표지가 있고 `Hidden=true`·`X-GNOME-Autostart-enabled=false` 가 아니면 켜짐.
    pub fn status_of(text: Option<&str>) -> Status {
        let Some(text) = text else { return Status::Off };
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        if !lines.contains(&MARKER) {
            return Status::Off;
        }
        if lines.iter().any(|l| *l == "Hidden=true" || *l == "X-GNOME-Autostart-enabled=false") {
            return Status::Off;
        }
        Status::On
    }

    fn launch_target() -> Result<String, String> {
        if let Some(app_image) = std::env::var_os("APPIMAGE") {
            return app_image.into_string().map_err(|_| "AppImage path is not UTF-8".to_string());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        exe.into_os_string().into_string().map_err(|_| "executable path is not UTF-8".to_string())
    }

    pub fn status() -> Status {
        let Some(f) = file() else { return Status::Unknown };
        status_at(&f)
    }

    pub fn set(enabled: bool) -> Result<Status, String> {
        let f = file().ok_or("HOME is not set")?;
        let target = if enabled { Some(launch_target()?) } else { None };
        set_at(&f, target.as_deref())
    }

    pub fn status_at(f: &Path) -> Status {
        status_of(std::fs::read_to_string(f).ok().as_deref())
    }

    /// `target` 이 있으면 그것을 띄우는 항목을 쓰고(켜기), 없으면 우리가 쓴 항목만 지운다(끄기).
    pub fn set_at(f: &Path, target: Option<&str>) -> Result<Status, String> {
        if let Some(exe) = target {
            let dir = f.parent().ok_or("bad autostart path")?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let tmp = dir.join(format!(".{FILE_NAME}.tmp"));
            std::fs::write(&tmp, entry_text(exe)).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, f).map_err(|e| e.to_string())?;
        } else {
            match std::fs::read_to_string(f) {
                // 우리가 쓴 파일만 지운다.
                Ok(text) if text.lines().any(|l| l.trim() == MARKER) => {
                    std::fs::remove_file(f).map_err(|e| e.to_string())?;
                }
                Ok(_) => return Err(format!("{} was not written by Harkroom", f.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(status_at(f))
    }

    /// 기동 확인(`HARKROOM_LAUNCH_SMOKE`)용 — 실제 자리(`~/.config/autostart`)를 건드리지 않고 임시 폴더에서 켜고 끈다.
    pub fn smoke_line() -> String {
        let f = std::env::temp_dir().join(format!("harkroom-smoke-autostart-{}", std::process::id())).join(FILE_NAME);
        let target = launch_target().unwrap_or_else(|e| format!("<{e}>"));
        let on = set_at(&f, Some(&target));
        let exec = std::fs::read_to_string(&f).ok().and_then(|t| t.lines().find(|l| l.starts_with("Exec=")).map(str::to_string));
        let off = set_at(&f, None);
        let _ = std::fs::remove_dir(f.parent().unwrap_or(Path::new("/nonexistent")));
        format!("xdg autostart on={:?} off={:?} {}", on.map(|s| s.as_str()), off.map(|s| s.as_str()), exec.unwrap_or_default())
    }

    pub fn launched_at_login() -> bool {
        std::env::args().skip(1).any(|a| a == ARG)
    }
}

#[cfg(target_os = "linux")]
pub use xdg::{launched_at_login, set, smoke_line, status};

#[cfg(target_os = "linux")]
pub fn raw_status() -> Option<isize> {
    Some(match status() {
        Status::On => 1,
        _ => 0,
    })
}

/// Linux 에는 열 「시스템 설정 › 로그인 항목」이 없다 — 토글이 곧 그 설정이다.
#[cfg(target_os = "linux")]
pub fn open_settings() -> Result<(), String> {
    Err("not available on Linux".into())
}

/// Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 의 `Harkroom` 값(W5). macOS 로그인 항목·XDG
/// autostart 와 같은 뜻 — 로그인하면 앱째 **창 없이** 뜬다(`--autostart` 인자로 `launched_at_login` 이 안다).
///
/// 사용자별 설치(NSIS currentUser)라 HKCU 만 쓴다 — 관리자 권한이 필요 없고 다른 사용자에게 번지지 않는다.
/// 우리가 쓴 값인지는 값 글이 `--autostart` 로 끝나는지로 가린다 — 끄기는 그런 값만 지운다.
/// 작업 관리자 › 시작 앱에서 사람이 「사용 안 함」으로 바꾸면 Windows 는 `…\Explorer\StartupApproved\Run` 에 표시를
/// 남기고 Run 값은 그대로 둔다. 그때는 다음 로그인에 뜨지 않으므로 **꺼짐**으로 읽고, 앱에서 다시 켜면 그 표시를 지운다
/// (사람이 이 앱에서 켜기를 고른 것이 가장 새 뜻이다).
#[cfg(windows)]
mod win {
    use super::Status;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    pub const VALUE: &str = "Harkroom";
    pub const ARG: &str = "--autostart";

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Run 값 글: 실행 파일은 따옴표로 감싼다(경로에 빈칸이 있을 수 있다 — `%LOCALAPPDATA%\Programs\…`).
    pub fn command_line(exe: &str) -> String {
        format!("\"{exe}\" {ARG}")
    }

    pub fn is_ours(value: &str) -> bool {
        value.trim_end().ends_with(ARG)
    }

    /// 그 Run 값이 **지금 이 실행 파일**을 띄우는가 — 설치 자리가 옮겨졌거나 옛 판이 남긴 값이면 켜져 있어도 이 앱은
    /// 뜨지 않으니 꺼짐으로 읽는다(스위치를 켜면 지금 exe 로 다시 쓴다). Windows 경로는 대소문자를 가리지 않는다.
    pub fn points_to(value: &str, exe: &str) -> bool {
        value.trim().eq_ignore_ascii_case(&command_line(exe))
    }

    /// StartupApproved 값의 첫 바이트: 짝수(02·06 …)면 사용, 홀수(03·07 …)면 사람이 끔. 값이 없으면 사용.
    pub fn approved(raw: Option<&[u8]>) -> bool {
        raw.and_then(|b| b.first()).is_none_or(|b| b & 1 == 0)
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: open 이 돌려준 열린 키다.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn open(path: &str, access: u32) -> Result<Key, u32> {
        let p = wide(path);
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: p 는 NUL 로 끝난다. 없으면 만든다(HKCU 아래 사용자 키 — Run 은 보통 이미 있다).
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                p.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                std::ptr::null(),
                &mut h,
                std::ptr::null_mut(),
            )
        };
        if rc == ERROR_SUCCESS { Ok(Key(h)) } else { Err(rc) }
    }

    fn get(path: &str, flags: u32) -> Option<Vec<u8>> {
        let p = wide(path);
        let v = wide(VALUE);
        let mut len: u32 = 0;
        // SAFETY: 크기만 묻는다(버퍼 null).
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, p.as_ptr(), v.as_ptr(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut len)
        };
        if rc != ERROR_SUCCESS || len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        // SAFETY: buf 는 len 바이트다. 커널이 돌려준 len 만 남긴다.
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, p.as_ptr(), v.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize);
        Some(buf)
    }

    fn run_value() -> Option<String> {
        let raw = get(RUN_KEY, RRF_RT_REG_SZ)?;
        let u: Vec<u16> =
            (0..raw.len() / 2).map(|i| u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]])).take_while(|&c| c != 0).collect();
        Some(String::from_utf16_lossy(&u))
    }

    fn current_exe() -> Option<String> {
        std::env::current_exe().ok()?.into_os_string().into_string().ok()
    }

    pub fn status() -> Status {
        let Some(exe) = current_exe() else { return Status::Off };
        match run_value() {
            Some(v) if points_to(&v, &exe) && approved(get(APPROVED_KEY, RRF_RT_REG_BINARY).as_deref()) => Status::On,
            _ => Status::Off,
        }
    }

    fn delete(path: &str) -> Result<(), String> {
        let key = match open(path, KEY_SET_VALUE) {
            Ok(k) => k,
            Err(rc) => return Err(format!("open {path}: {rc}")),
        };
        let v = wide(VALUE);
        // SAFETY: 열린 키, NUL 로 끝나는 이름.
        let rc = unsafe { RegDeleteValueW(key.0, v.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(format!("delete {path}: {rc}")) }
    }

    pub fn set(enabled: bool) -> Result<Status, String> {
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe = exe.into_os_string().into_string().map_err(|_| "executable path is not UTF-8".to_string())?;
            let key = open(RUN_KEY, KEY_SET_VALUE | KEY_QUERY_VALUE).map_err(|rc| format!("open Run: {rc}"))?;
            let data = wide(&command_line(&exe));
            let v = wide(VALUE);
            // SAFETY: data 는 NUL 포함 UTF-16, 크기는 바이트로 준다.
            let rc = unsafe {
                windows_sys::Win32::System::Registry::RegSetValueExW(
                    key.0,
                    v.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            if rc != ERROR_SUCCESS {
                return Err(format!("set Run: {rc}"));
            }
            // 작업 관리자에서 꺼 둔 표시가 있으면 지운다(머리 주석).
            if get(APPROVED_KEY, RRF_RT_REG_BINARY).is_some() {
                delete(APPROVED_KEY)?;
            }
        } else {
            match run_value() {
                Some(v) if is_ours(&v) => delete(RUN_KEY)?,
                Some(_) => return Err("the Harkroom Run entry was not written by Harkroom".into()),
                None => {}
            }
        }
        Ok(status())
    }

    pub fn launched_at_login() -> bool {
        std::env::args().skip(1).any(|a| a == ARG)
    }
}

#[cfg(windows)]
pub use win::{launched_at_login, set, status};

#[cfg(windows)]
pub fn raw_status() -> Option<isize> {
    Some(match status() {
        Status::On => 1,
        _ => 0,
    })
}

/// Windows 는 토글이 곧 그 설정이다(작업 관리자 › 시작 앱에서 끈 것도 위 status 가 읽는다).
#[cfg(windows)]
pub fn open_settings() -> Result<(), String> {
    Err("not available on Windows".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn status() -> Status {
    Status::Unsupported
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn set(_enabled: bool) -> Result<Status, String> {
    Err("not supported on this OS yet".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn open_settings() -> Result<(), String> {
    Err("not supported on this OS yet".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn raw_status() -> Option<isize> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn launched_at_login() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::Status;

    #[test]
    fn raw_status_maps_not_found_to_off_and_the_rest_to_unknown() {
        assert_eq!(Status::from_raw(0), Status::Off);
        assert_eq!(Status::from_raw(1), Status::On);
        assert_eq!(Status::from_raw(2), Status::Approval);
        assert_eq!(Status::from_raw(3), Status::Off);
        assert_eq!(Status::from_raw(-1), Status::Unknown);
    }

    #[test]
    fn strings_match_the_webview_type() {
        let all = [Status::Unsupported, Status::Off, Status::On, Status::Approval, Status::Unknown];
        let names: Vec<_> = all.iter().map(|s| s.as_str()).collect();
        assert_eq!(names, ["unsupported", "off", "on", "approval", "unknown"]);
    }

    #[cfg(target_os = "linux")]
    mod xdg_tests {
        use super::super::xdg::*;
        use super::Status;
        use std::path::Path;

        #[test]
        fn 자리는_xdg_config_home_절대경로만_따르고_아니면_home_config() {
            assert_eq!(dir_from(Some("/x/cfg"), Some(Path::new("/home/alice"))).unwrap(), Path::new("/x/cfg/autostart"));
            assert_eq!(dir_from(Some("rel"), Some(Path::new("/home/alice"))).unwrap(), Path::new("/home/alice/.config/autostart"));
            assert_eq!(dir_from(None, Some(Path::new("/home/alice"))).unwrap(), Path::new("/home/alice/.config/autostart"));
            assert!(dir_from(None, None).is_none());
        }

        #[test]
        fn exec_따옴표는_명세대로() {
            assert_eq!(exec_quote("/usr/bin/harkroom"), "\"/usr/bin/harkroom\"");
            assert_eq!(exec_quote("/h/My $Apps/a\"b%.AppImage"), "\"/h/My \\$Apps/a\\\"b%%.AppImage\"");
        }

        #[test]
        fn 우리_표지가_있고_꺼짐_표시가_없을_때만_켜짐() {
            let on = entry_text("/usr/bin/harkroom");
            assert!(on.contains("Exec=\"/usr/bin/harkroom\" --autostart"));
            assert_eq!(status_of(Some(&on)), Status::On);
            assert_eq!(status_of(Some(&format!("{on}Hidden=true\n"))), Status::Off);
            assert_eq!(status_of(Some("[Desktop Entry]\nExec=harkroom\n")), Status::Off);
            assert_eq!(status_of(None), Status::Off);
        }
    }

    #[cfg(windows)]
    mod win_tests {
        use super::super::win::*;

        #[test]
        fn run_값은_따옴표_exe_와_autostart_이고_그런_값만_우리_것() {
            let v = command_line(r"C:\Users\a b\AppData\Local\Programs\Harkroom\harkroom.exe");
            assert_eq!(v, "\"C:\\Users\\a b\\AppData\\Local\\Programs\\Harkroom\\harkroom.exe\" --autostart");
            assert!(is_ours(&v));
            assert!(!is_ours(r"C:\other\harkroom.exe"));
        }

        #[test]
        fn run_값이_다른_exe_를_가리키면_지금_앱의_것이_아니다() {
            let exe = r"C:\Users\a b\AppData\Local\Programs\Harkroom\harkroom.exe";
            assert!(points_to(&command_line(exe), exe));
            assert!(points_to(&command_line(&exe.to_uppercase()), exe));
            assert!(!points_to(&command_line(r"C:\Old\Harkroom\harkroom.exe"), exe));
            assert!(!points_to(&format!("\"{exe}\""), exe));
        }

        #[test]
        fn startup_approved_홀수_첫_바이트만_꺼짐() {
            assert!(approved(None));
            assert!(approved(Some(&[2, 0, 0, 0])));
            assert!(approved(Some(&[6, 0])));
            assert!(!approved(Some(&[3, 0, 0, 0])));
            assert!(!approved(Some(&[7])));
        }
    }
}
