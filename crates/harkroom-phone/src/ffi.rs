//! Dart 가 부르는 C 함수. 글은 모두 UTF-8 이고, 돌려준 글은 [`hk_free`] 로 지운다.
use crate::{Said, Want, new_key, prove, start};
use serde_json::json;
use std::ffi::{CStr, CString, c_char};
use std::panic::catch_unwind;
use std::ptr::null_mut;
use std::sync::Arc;
use tokio::sync::watch;

/// 아무 스레드에서나 불린다.
pub type Tell = extern "C" fn(i32);

pub struct Handle(watch::Sender<bool>);

fn out(s: String) -> *mut c_char {
    CString::new(s).map_or(null_mut(), CString::into_raw)
}

/// # Safety
/// `p` 는 null 이거나 0 으로 끝나는 글이다.
unsafe fn text<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// # Safety
/// `p` 는 여기서 돌려준 글이거나 null 이고, 한 번만 지운다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_free(p: *mut c_char) {
    if !p.is_null() {
        drop(unsafe { CString::from_raw(p) });
    }
}

/// `{"secret","publicKey"}`.
#[unsafe(no_mangle)]
pub extern "C" fn hk_new_key() -> *mut c_char {
    catch_unwind(|| {
        let (secret, public) = new_key();
        out(json!({ "secret": secret, "publicKey": public }).to_string())
    })
    .unwrap_or(null_mut())
}

/// 등록 서명(hex). 못 하면 null.
///
/// # Safety
/// 세 글은 [`text`] 의 조건을 지킨다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_prove(
    secret: *const c_char,
    account: *const c_char,
    nonce: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(a), Some(n)) = (unsafe { (text(secret), text(account), text(nonce)) })
    else {
        return null_mut();
    };
    catch_unwind(|| prove(s, a, n).map_or(null_mut(), out)).unwrap_or(null_mut())
}

/// 붙기 시작한다. `answer` 에 `{"socket"}` 또는 `{"error"}` 를 적고, 성공하면 손잡이를 준다. `tell` 은 `2`(끝)가 올 때까지 살아 있어야 한다.
///
/// # Safety
/// `want` 는 [`text`] 의 조건을 지키고, `answer` 는 쓸 수 있는 자리다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_open(
    want: *const c_char,
    tell: Tell,
    answer: *mut *mut c_char,
) -> *mut Handle {
    let raw = unsafe { text(want) }.unwrap_or("");
    let got = catch_unwind(|| {
        let say = Arc::new(move |s: Said| tell(s as i32));
        Want::parse(raw).and_then(|w| start(w, say))
    })
    .unwrap_or(Err("panic"));
    let (handle, said) = match got {
        Ok((stop, socket)) => (
            Box::into_raw(Box::new(Handle(stop))),
            json!({ "socket": socket }),
        ),
        Err(e) => (null_mut(), json!({ "error": e })),
    };
    unsafe { *answer = out(said.to_string()) };
    handle
}

/// 닫기를 시작하고 바로 돌아온다. 다 닫히면 `tell(2)` 가 온다.
///
/// # Safety
/// `h` 는 [`hk_open`] 이 준 손잡이고, 한 번만 부른다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_close(h: *mut Handle) {
    if !h.is_null() {
        let h = unsafe { Box::from_raw(h) };
        h.0.send_replace(true);
    }
}
