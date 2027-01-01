//! Windows 비공개 파일·폴더. 유닉스 `unix.rs` 와 같은 이름·시그니처를 낸다. 설계: internal#8 §5.
//!
//! - 0700 폴더·0600 파일 → **만드는 순간** 보호 DACL(내 SID + SYSTEM, 상속 끊음)을 `SECURITY_ATTRIBUTES` 로 싣는다.
//! - `O_NOFOLLOW` → `FILE_FLAG_OPEN_REPARSE_POINT` 로 열고, **연 핸들**의 속성으로 reparse point 를 거절한다.
//! - uid 비교 → 프로세스 토큰 `TokenUser` SID 비교.
//! - 대상을 여는 쪽은 `FILE_SHARE_DELETE` 를 준다 — 열려 있는 동안에도 tmp→rename 교체가 되게.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetSecurityDescriptorDacl, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_ALWAYS, CREATE_NEW, CreateDirectoryW, CreateFileW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
    GetFileInformationByHandle, MoveFileExW, OPEN_ALWAYS, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

fn wide(p: &Path) -> Vec<u16> {
    OsStr::new(p)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub(crate) fn last_err() -> io::Error {
    io::Error::last_os_error()
}

/// `LocalAlloc` 으로 받은 것을 놓는다.
pub(crate) struct Local(pub(crate) *mut core::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0 as HLOCAL) };
        }
    }
}

/// 토큰 정보 한 칸. `TOKEN_USER` 처럼 **자기 버퍼 안을 가리키는 포인터**(SID)를 품으므로 받은 버퍼를
/// 그대로 쥐고 있어야 한다 — 바이트를 복사해 원래 버퍼를 놓으면 그 포인터가 해제된 메모리를 가리킨다.
pub(crate) struct TokenInfo(Vec<u64>);
impl TokenInfo {
    pub(crate) fn as_ptr<T>(&self) -> *const T {
        self.0.as_ptr().cast()
    }
}

/// 이 프로세스 토큰 정보 한 칸을 받는다.
fn token_info(class: i32) -> io::Result<TokenInfo> {
    let mut tok: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } == 0 {
        return Err(last_err());
    }
    let tok = unsafe { OwnedHandle::from_raw_handle(tok) };
    token_info_of(&tok, class)
}

/// 주어진 토큰(`TOKEN_QUERY` 로 열림)의 정보 한 칸을 받는다.
pub(crate) fn token_info_of(tok: &OwnedHandle, class: i32) -> io::Result<TokenInfo> {
    let mut len = 0u32;
    unsafe { GetTokenInformation(tok.as_raw_handle(), class, null_mut(), 0, &mut len) };
    if len == 0 {
        return Err(last_err());
    }
    // TOKEN_USER 는 포인터를 품으므로 8바이트 맞춤으로 받는다.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    if unsafe {
        GetTokenInformation(
            tok.as_raw_handle(),
            class,
            buf.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    } == 0
    {
        return Err(last_err());
    }
    Ok(TokenInfo(buf))
}

/// 토큰 정보(`TokenUser`) 바이트의 SID 가 이 프로세스 사용자 SID 와 같은가.
pub(crate) fn token_user_is_me(info: &TokenInfo) -> io::Result<bool> {
    let theirs = unsafe { (*info.as_ptr::<TOKEN_USER>()).User.Sid };
    sid_is_me(theirs)
}

/// 이 SID 가 이 프로세스 사용자 SID 와 같은가.
pub(crate) fn sid_is_me(sid: PSID) -> io::Result<bool> {
    let mine = token_info(TokenUser)?;
    let me = unsafe { (*mine.as_ptr::<TOKEN_USER>()).User.Sid };
    Ok(!sid.is_null() && unsafe { EqualSid(sid, me) } != 0)
}

/// 이 프로세스 사용자 SID(`TokenUser`)를 SDDL 문자열(`S-1-5-21-…`)로.
pub fn current_user_sid_string() -> io::Result<String> {
    let info = token_info(TokenUser)?;
    let user = unsafe { &*info.as_ptr::<TOKEN_USER>() };
    let mut s: *mut u16 = null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut s) } == 0 {
        return Err(last_err());
    }
    let _free = Local(s.cast());
    let len = (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count();
    Ok(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(s, len)
    }))
}

/// 토큰이 승격(관리자)인가. 승격으로 만든 객체의 소유자는 Administrators 그룹이 되어 소유자 확인이 어긋난다 —
/// 시작부가 이 값을 보고 실행을 거부한다(설계 §5.1).
pub fn is_elevated() -> io::Result<bool> {
    let info = token_info(TokenElevation)?;
    let e = unsafe { &*info.as_ptr::<TOKEN_ELEVATION>() };
    Ok(e.TokenIsElevated != 0)
}

/// 보호 DACL(내 SID + SYSTEM 모두 허용, 상속 끊음)을 담은 보안 서술자. 폴더는 아래로 상속(OICI)한다.
struct PrivateSd {
    sd: Local,
}

impl PrivateSd {
    fn new(dir: bool) -> io::Result<Self> {
        let me = current_user_sid_string()?;
        let inh = if dir { "OICI" } else { "" };
        let sddl = format!("O:{me}D:P(A;{inh};FA;;;{me})(A;{inh};FA;;;SY)");
        let w: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err(last_err());
        }
        Ok(Self { sd: Local(sd) })
    }

    fn attrs(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0,
            bInheritHandle: 0,
        }
    }

    fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut acl: *mut ACL = null_mut();
        if unsafe { GetSecurityDescriptorDacl(self.sd.0, &mut present, &mut acl, &mut defaulted) }
            == 0
            || present == 0
        {
            return Err(io::Error::other("private descriptor has no DACL"));
        }
        Ok(acl)
    }

    /// 열린 핸들에 이 DACL 을 보호(상속 끊음)로 다시 건다. 핸들은 `WRITE_DAC` 로 열려 있어야 한다.
    fn apply(&self, h: HANDLE) -> io::Result<()> {
        let rc = unsafe {
            SetSecurityInfo(
                h,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                self.dacl()?,
                null(),
            )
        };
        if rc != 0 {
            Err(io::Error::from_raw_os_error(rc as i32))
        } else {
            Ok(())
        }
    }
}

fn open_raw(
    path: &Path,
    access: u32,
    disposition: u32,
    flags: u32,
    sa: Option<&SECURITY_ATTRIBUTES>,
) -> io::Result<fs::File> {
    let w = wide(path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            sa.map_or(null(), |s| s as *const _),
            disposition,
            flags,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(last_err());
    }
    Ok(unsafe { fs::File::from_raw_handle(h) })
}

fn handle_info(f: &fs::File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(last_err());
    }
    Ok(info)
}

fn refuse_reparse(f: &fs::File) -> io::Result<()> {
    if handle_info(f)?.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("reparse point"));
    }
    Ok(())
}

/// `tmp` 에 비공개 새 파일(`CREATE_NEW`·reparse 거절)로 쓰고 flush 한 뒤 `path` 로 rename 한다. 실패하면 `tmp` 를 지운다.
pub fn write_via_tmp(tmp: &Path, path: &Path, body: &[u8]) -> io::Result<()> {
    let res = (|| {
        let mut f = create_new_private_nofollow(tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(tmp);
    }
    res
}

/// 비공개 새 파일(`CREATE_NEW`)을 연다. 그 자리에 무엇이 있으면 실패한다.
pub fn create_new_private(path: &Path) -> io::Result<fs::File> {
    let sd = PrivateSd::new(false)?;
    open_raw(
        path,
        GENERIC_WRITE | READ_CONTROL | WRITE_DAC,
        CREATE_NEW,
        FILE_ATTRIBUTE_NORMAL,
        Some(&sd.attrs()),
    )
}

/// 비공개 새 파일(`CREATE_NEW`, reparse point 를 따라가지 않음)을 연다.
pub fn create_new_private_nofollow(path: &Path) -> io::Result<fs::File> {
    let sd = PrivateSd::new(false)?;
    let f = open_raw(
        path,
        GENERIC_WRITE | READ_CONTROL | WRITE_DAC,
        CREATE_NEW,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
        Some(&sd.attrs()),
    )?;
    refuse_reparse(&f)?;
    Ok(f)
}

/// 연 파일에 비공개 DACL 을 다시 건다(유닉스의 0600 재설정). 이 모듈이 연 파일(`WRITE_DAC`)에만 쓴다.
pub fn set_file_private(f: &fs::File) -> io::Result<()> {
    PrivateSd::new(false)?.apply(f.as_raw_handle())
}

/// `path` 를 열어(없으면 비공개로 만들고, 있으면 비움) 그 자리에 쓴다. 있던 파일의 DACL 은 그대로(유닉스와 같다).
pub fn write_truncate(path: &Path, body: &[u8]) -> io::Result<()> {
    open_truncate_private(path)?.write_all(body)
}

/// `path` 를 연다(없으면 비공개로 만들고, 있으면 비움). 있던 파일의 DACL 은 그대로(유닉스와 같다).
pub fn open_truncate_private(path: &Path) -> io::Result<fs::File> {
    let sd = PrivateSd::new(false)?;
    open_raw(
        path,
        GENERIC_WRITE,
        CREATE_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        Some(&sd.attrs()),
    )
}

/// 덧붙여 쓰기(없으면 비공개로 만듦)로 연다. reparse point 는 따라가지 않고 연 핸들에서 거절하며, 일반 파일인지 본다.
/// 있던 파일의 DACL 은 그대로(유닉스와 같다).
pub fn open_append_private_nofollow(path: &Path) -> io::Result<fs::File> {
    let sd = PrivateSd::new(false)?;
    let f = open_raw(
        path,
        FILE_GENERIC_WRITE & !FILE_WRITE_DATA,
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
        Some(&sd.attrs()),
    )?;
    regular_file(f)
}

/// 읽기로 연다. reparse point 는 따라가지 않고 연 핸들에서 거절하며, 일반 파일인지 본다.
pub fn open_read_nofollow(path: &Path) -> io::Result<fs::File> {
    let f = open_raw(
        path,
        GENERIC_READ,
        OPEN_EXISTING,
        FILE_FLAG_OPEN_REPARSE_POINT,
        None,
    )?;
    regular_file(f)
}

/// 비밀 파일(토큰 등)을 읽기로 연다 — reparse point 는 따라가지 않고, 연 핸들이 일반 파일이며 소유자가 나이고 DACL 이
/// 나·SYSTEM 에게만 허용할 때만 돌려준다. 확인은 **연 핸들**에서 하므로 잰 뒤 바뀌는 틈이 없다. 없으면 `NotFound`.
pub fn open_read_owned_private(path: &Path) -> io::Result<fs::File> {
    // GENERIC_READ 는 READ_CONTROL 을 품는다 — 같은 핸들로 보안 정보를 읽는다.
    let f = open_read_nofollow(path)?;
    check_owner_and_dacl(f.as_raw_handle())?;
    Ok(f)
}

/// 단일 실행 lock 파일을 **공유 없이**(share 0) 연다 — 없으면 비공개 DACL 로 만든다. 다른 프로세스가 이미 쥐고 있으면
/// `Ok(None)`(그 프로세스가 살아 있다는 뜻 — 프로세스가 죽으면 OS 가 핸들을 닫아 lock 이 풀린다). 돌려받은 파일을
/// 쥐고 있는 동안이 lock 이다. reparse point 는 따라가지 않고 연 핸들에서 거절하며, 일반 파일이고 소유자가 나이며 DACL 이
/// 나·SYSTEM 에게만 열렸는지 본다(이미 있던 파일도). 설계: internal#8 §2.1.
pub fn open_lock_exclusive(path: &Path) -> io::Result<Option<fs::File>> {
    let sd = PrivateSd::new(false)?;
    let sa = sd.attrs();
    let w = wide(path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            &sa,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        let e = last_err();
        if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
            return Ok(None);
        }
        return Err(e);
    }
    let f = unsafe { fs::File::from_raw_handle(h) };
    let f = regular_file(f)?;
    // 이미 있던 lock 파일에는 만들 때 거는 DACL 이 먹지 않는다 — 연 핸들(GENERIC_READ ⊃ READ_CONTROL)에서 소유자가 나이고
    // DACL 이 나·SYSTEM 에게만 열렸는지 본다. 아니면 시작을 멈춘다(닫힌 쪽).
    check_owner_and_dacl(f.as_raw_handle())?;
    Ok(Some(f))
}

fn regular_file(f: fs::File) -> io::Result<fs::File> {
    let attrs = handle_info(&f)?.dwFileAttributes;
    if attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(f)
}

/// 폴더 하나를 비공개 DACL 로 새로 만든다(부모는 만들지 않음). 이미 있으면 `AlreadyExists` 로 실패한다.
pub fn create_dir_private(dir: &Path) -> io::Result<()> {
    let sd = PrivateSd::new(true)?;
    let sa = sd.attrs();
    let w = wide(dir);
    if unsafe { CreateDirectoryW(w.as_ptr(), &sa) } == 0 {
        return Err(last_err());
    }
    Ok(())
}

/// `from` 을 `to` 로 옮긴다. `to` 에 무엇이든(빈 폴더·링크도) 있으면 덮지 않고 실패한다.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: 둘 다 NUL 로 끝나는 살아 있는 경로다.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(last_err());
    }
    Ok(())
}

/// `mkdir -p` — 새로 만드는 폴더만 비공개 DACL(이미 있으면 그대로).
pub fn create_dir_all_private(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        create_dir_all_private(parent)?;
    }
    let sd = PrivateSd::new(true)?;
    let sa = sd.attrs();
    let w = wide(dir);
    if unsafe { CreateDirectoryW(w.as_ptr(), &sa) } == 0 {
        let e = last_err();
        if e.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) && dir.is_dir() {
            return Ok(());
        }
        return Err(e);
    }
    Ok(())
}

fn open_dir(dir: &Path, access: u32, nofollow: bool) -> io::Result<fs::File> {
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if nofollow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    open_raw(dir, access, OPEN_EXISTING, flags, None)
}

/// 그 자리에 비공개 DACL(아래로 상속)을 보호로 다시 건다(링크면 대상을 따라간다 — 유닉스 `chmod` 와 같다).
/// 상속을 받는 하위 항목은 OS 가 따라 고친다. 상속을 끊은 하위 항목까지 고치려면 [`set_tree_private`].
pub fn set_dir_private(dir: &Path) -> io::Result<()> {
    let f = open_dir(dir, READ_CONTROL | WRITE_DAC, false)?;
    PrivateSd::new(true)?.apply(f.as_raw_handle())
}

/// 폴더와 **이미 있는 하위 파일·폴더 전부**에 비공개 DACL 을 다시 건다(옛 설치를 고칠 때). reparse point 는 따라가지
/// 않고 건너뛴다(그 너머는 이 폴더 밖이다). 유닉스 쪽은 같은 이름으로 0700/0600 을 다시 건다.
pub fn set_tree_private(dir: &Path) -> io::Result<()> {
    let d = open_dir(dir, READ_CONTROL | WRITE_DAC, true)?;
    refuse_reparse(&d)?;
    PrivateSd::new(true)?.apply(d.as_raw_handle())?;
    let file_sd = PrivateSd::new(false)?;
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let ft = ent.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = ent.path();
        if ft.is_dir() {
            // 링크가 아닌 reparse 폴더(OneDrive 자리표시 등)는 파일 쪽처럼 건너뛴다 — 트리 전체를 멈추지 않는다.
            let sub = open_dir(&p, READ_CONTROL, true)?;
            if handle_info(&sub)?.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            drop(sub);
            set_tree_private(&p)?;
        } else {
            let f = open_raw(
                &p,
                READ_CONTROL | WRITE_DAC,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )?;
            if handle_info(&f)?.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            file_sd.apply(f.as_raw_handle())?;
        }
    }
    Ok(())
}

/// `mkdir -p`(비공개) 뒤, 그 자리가 reparse point 아닌 폴더이고 소유자가 나이며 DACL 이 나·SYSTEM 에게만 허용하는지 본다.
/// 아니면 쓰지 않게 오류. 이미 있던 폴더는 만들 때 DACL 이 먹지 않으므로 이 확인이 본체다.
pub fn ensure_owned_private_dir(dir: &Path) -> io::Result<()> {
    create_dir_all_private(dir)?;
    check_owned_private_dir(dir)
}

/// 만들지 않고 본다 — 그 자리가 reparse point 아닌 폴더이고 소유자가 나이며 DACL 이 나·SYSTEM 에게만 허용하는지.
/// 없으면 `NotFound`.
pub fn check_owned_private_dir(dir: &Path) -> io::Result<()> {
    let f = open_dir(dir, READ_CONTROL, true)?;
    let attrs = handle_info(&f)?.dwFileAttributes;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("not a directory"));
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::other("not a directory"));
    }
    check_owner_and_dacl(f.as_raw_handle())
}

fn check_owner_and_dacl(h: HANDLE) -> io::Result<()> {
    let mut owner: PSID = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let rc = unsafe {
        GetSecurityInfo(
            h,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    let _free = Local(sd);
    let info = token_info(TokenUser)?;
    let me = unsafe { (*info.as_ptr::<TOKEN_USER>()).User.Sid };
    if owner.is_null() || unsafe { EqualSid(owner, me) } == 0 {
        return Err(io::Error::other("not owned by this user"));
    }
    // DACL 이 없으면(NULL DACL) 모두에게 열린 것이다.
    if dacl.is_null() {
        return Err(io::Error::other("group/other access"));
    }
    let count = unsafe { (*dacl).AceCount } as u32;
    for i in 0..count {
        let mut ace: *mut core::ffi::c_void = null_mut();
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
            return Err(last_err());
        }
        let hdr = unsafe { &*(ace as *const ACE_HEADER) };
        if hdr.AceType != ACCESS_ALLOWED_ACE_TYPE {
            // 거부 ACE 는 열어 주지 않는다. 그 밖의 허용 꼴(객체·콜백 ACE)은 모양이 달라 거절한다.
            if hdr.AceType == 1 {
                continue;
            }
            return Err(io::Error::other("group/other access"));
        }
        let sid = unsafe { &raw mut (*(ace as *mut ACCESS_ALLOWED_ACE)).SidStart } as PSID;
        let mine = unsafe { EqualSid(sid, me) } != 0;
        let system = unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0;
        if !mine && !system {
            return Err(io::Error::other("group/other access"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
