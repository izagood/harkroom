//! Windows 로컬 IPC = named pipe. 설계: internal#8 §2.
//!
//! - 서버·클라이언트 모두 `FILE_FLAG_OVERLAPPED` — 한 연결을 `try_clone` 해 읽기·쓰기 스레드를 나눠도 서로 막지 않게.
//! - 시간 제한 = overlapped + `WaitForSingleObject`, 넘으면 `CancelIoEx`(유닉스 `set_read_timeout` 대응, 오류 꼴 `WouldBlock`).
//! - 양쪽이 서로 확인한다: 서버는 접속마다 클라이언트 토큰 SID 를, 클라이언트는 hello 전에 pipe 소유자와 서버 프로세스 SID 를.
//! - pipe DACL 은 내 SID 만(모든 인스턴스 같은 서술자) · 원격 클라이언트 거절.
//!
//! 프레이밍·hello·토큰 비교는 호출부 그대로다 — 이 모듈은 「바이트 관」만 바꾼다.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TokenIntegrityLevel, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, READ_CONTROL, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, INFINITE, OpenProcess, OpenProcessToken, OpenThreadToken,
    PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};

use crate::privfs::windows::{
    Local, current_user_sid_string, last_err, sid_is_me, token_info_of, token_user_is_me,
};

const BUF: u32 = 64 * 1024;
/// 다른 클라이언트가 인스턴스를 쥐고 있을 때(`ERROR_PIPE_BUSY`) 기다리는 시간과 횟수.
const BUSY_WAIT_MS: u32 = 2_000;
const BUSY_TRIES: u32 = 3;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// `\\.\pipe\<name>` 의 전체 경로. `name` 은 pipe 이름 한 칸(구분자 없음)이어야 한다.
pub fn pipe_path(name: &str) -> io::Result<String> {
    if name.is_empty() || name.len() > 200 || name.contains(['\\', '/', '\0']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad pipe name"));
    }
    Ok(format!(r"\\.\pipe\{name}"))
}

/// 수동 리셋 이벤트 하나(overlapped 한 번에 하나씩 쓴다).
struct Event(OwnedHandle);
impl Event {
    fn new() -> io::Result<Self> {
        let h = unsafe { CreateEventW(null_mut(), 1, 0, null_mut()) };
        if h.is_null() {
            return Err(last_err());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(h) }))
    }
}

/// 내 SID 만 허용하는 pipe 보안 서술자(소유자도 나). 모든 인스턴스에 같은 것을 쓴다.
struct PipeSd(Local);
impl PipeSd {
    fn new() -> io::Result<Self> {
        let me = current_user_sid_string()?;
        let w = wide(&format!("O:{me}D:P(A;;GA;;;{me})"));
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
        Ok(Self(Local(sd)))
    }
}
// SAFETY: 서술자는 만든 뒤 읽기만 한다(LocalFree 는 Drop 한 번).
unsafe impl Send for PipeSd {}
unsafe impl Sync for PipeSd {}

struct Inner {
    h: OwnedHandle,
    server: bool,
    closed: AtomicBool,
    read_to: Mutex<Option<Duration>>,
    write_to: Mutex<Option<Duration>>,
}

/// 연결 하나. `try_clone` 은 같은 연결을 나눠 쥔다(유닉스 소켓 복제처럼 시간 제한·`shutdown` 이 함께 간다).
pub struct Stream(Arc<Inner>);

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream")
            .field("server", &self.0.server)
            .field("closed", &self.closed())
            .finish()
    }
}

fn ms(d: Option<Duration>) -> u32 {
    match d {
        None => INFINITE,
        Some(d) => d.as_millis().clamp(1, (INFINITE - 1) as u128) as u32,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Stream {
    fn new(h: OwnedHandle, server: bool) -> Self {
        Self(Arc::new(Inner {
            h,
            server,
            closed: AtomicBool::new(false),
            read_to: Mutex::new(None),
            write_to: Mutex::new(None),
        }))
    }

    fn raw(&self) -> HANDLE {
        self.0.h.as_raw_handle()
    }

    /// 오퍼레이터 pipe 에 붙는다. hello 를 보내기 전에 pipe 소유자와 서버 프로세스 사용자가 나인지 확인한다 —
    /// 아니면 끊고 `PermissionDenied`(토큰·러너 비밀을 남에게 보내지 않는다). 없으면 `NotFound`.
    pub fn connect(name: &str) -> io::Result<Self> {
        let path = wide(&pipe_path(name)?);
        let mut tries = 0;
        let h = loop {
            let h = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE | READ_CONTROL,
                    0,
                    null_mut(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                break unsafe { OwnedHandle::from_raw_handle(h) };
            }
            let e = unsafe { GetLastError() };
            tries += 1;
            if e == ERROR_PIPE_BUSY && tries < BUSY_TRIES {
                unsafe { WaitNamedPipeW(path.as_ptr(), BUSY_WAIT_MS) };
                continue;
            }
            return Err(io::Error::from_raw_os_error(e as i32));
        };
        verify_server(&h)?;
        Ok(Self::new(h, false))
    }

    /// 서로 붙은 한 쌍(유닉스 `UnixStream::pair` 대응) — 시험·같은 프로세스 안 관에 쓴다.
    /// 이름은 매번 OS 난수로 새로 뽑고 첫 인스턴스로만 만들므로(`Listener::bind`) 남이 미리 쥔 이름에는 붙지 않는다.
    /// DACL·양쪽 신원 확인은 보통 접속과 같다.
    pub fn pair() -> io::Result<(Self, Self)> {
        let name = format!("harkroom-pair-{}", crate::rand::hex(16)?);
        let listener = Listener::bind(&name)?;
        // 첫 인스턴스가 이미 떠 있어 connect 는 곧바로 붙고, accept 는 ERROR_PIPE_CONNECTED 로 바로 돌아온다.
        let client = Self::connect(&name)?;
        let server = listener.accept()?;
        Ok((client, server))
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self(Arc::clone(&self.0)))
    }

    pub fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        check_timeout(d)?;
        *lock(&self.0.read_to) = d;
        Ok(())
    }

    pub fn set_write_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        check_timeout(d)?;
        *lock(&self.0.write_to) = d;
        Ok(())
    }

    /// 연결을 닫는다: 이후 읽기는 EOF, 쓰기는 `BrokenPipe`, 다른 스레드에서 막혀 있던 입출력은 깨어난다.
    /// pipe 에는 한쪽만 닫기가 없어 `Read`·`Write`·`Both` 모두 같다. 서버 쪽이면 상대도 끊긴 것을 본다.
    pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
        if !self.0.closed.swap(true, Ordering::SeqCst) {
            unsafe { CancelIoEx(self.raw(), null_mut()) };
            if self.0.server {
                unsafe { DisconnectNamedPipe(self.raw()) };
            }
        }
        Ok(())
    }

    fn closed(&self) -> bool {
        self.0.closed.load(Ordering::SeqCst)
    }

    fn io(&self, write: bool, ptr: *mut u8, len: usize) -> io::Result<usize> {
        if self.closed() {
            return if write {
                Err(io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(0)
            };
        }
        let len = len.min(u32::MAX as usize) as u32;
        let timeout = ms(*lock(if write {
            &self.0.write_to
        } else {
            &self.0.read_to
        }));
        let ev = Event::new()?;
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev.0.as_raw_handle();
        let ok = unsafe {
            if write {
                WriteFile(self.raw(), ptr, len, null_mut(), &mut ov)
            } else {
                ReadFile(self.raw(), ptr, len, null_mut(), &mut ov)
            }
        };
        if ok == 0 {
            let e = unsafe { GetLastError() };
            if e != ERROR_IO_PENDING {
                return self.map_err(write, e);
            }
            // 걸어 둔 뒤 다른 스레드가 닫았으면 기다리지 않는다.
            if self.closed() {
                unsafe { CancelIoEx(self.raw(), &ov) };
            }
            let w = unsafe { WaitForSingleObject(ev.0.as_raw_handle(), timeout) };
            if w == WAIT_TIMEOUT {
                unsafe { CancelIoEx(self.raw(), &ov) };
                let mut n = 0u32;
                // 취소와 완료가 엇갈렸으면 받은 바이트를 버리지 않는다.
                if unsafe { GetOverlappedResult(self.raw(), &ov, &mut n, 1) } != 0 {
                    return Ok(n as usize);
                }
                return Err(io::ErrorKind::WouldBlock.into());
            } else if w != WAIT_OBJECT_0 {
                unsafe { CancelIoEx(self.raw(), &ov) };
                let mut n = 0u32;
                unsafe { GetOverlappedResult(self.raw(), &ov, &mut n, 1) };
                return Err(last_err());
            }
        }
        let mut n = 0u32;
        if unsafe { GetOverlappedResult(self.raw(), &ov, &mut n, 1) } == 0 {
            return self.map_err(write, unsafe { GetLastError() });
        }
        Ok(n as usize)
    }

    fn map_err(&self, write: bool, e: u32) -> io::Result<usize> {
        let gone = matches!(
            e,
            ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA
        ) || (e == ERROR_OPERATION_ABORTED && self.closed());
        match (gone, write) {
            (true, false) => Ok(0),
            (true, true) => Err(io::ErrorKind::BrokenPipe.into()),
            _ => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
}

fn check_timeout(d: Option<Duration>) -> io::Result<()> {
    if d == Some(Duration::ZERO) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot set a 0 duration timeout",
        ));
    }
    Ok(())
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}
impl Read for &Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.io(false, buf.as_mut_ptr(), buf.len())
    }
}
impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Write for &Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // WriteFile 은 버퍼를 읽기만 한다.
        self.io(true, buf.as_ptr().cast_mut(), buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 붙은 상대가 이 프로세스와 같은 사용자인가 — 두 OS 공통 이름. Windows 는 `Stream::connect` 가 hello 전에
/// pipe 소유자·서버 프로세스 사용자·무결성(medium 이상)을 이미 확인했으므로 연결이 있으면 참이다.
pub fn peer_is_me(_sock: &Stream) -> bool {
    true
}

/// 클라이언트 쪽 확인: pipe 객체 소유자가 나이고, 서버 프로세스 토큰 사용자도 나다. 둘 다 통과해야 한다
/// (서버 PID 는 재사용 경합이 있어 소유자 확인이 주 판정이다).
fn verify_server(h: &OwnedHandle) -> io::Result<()> {
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "pipe server is not this user",
        )
    };
    let mut owner: PSID = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let rc = unsafe {
        GetSecurityInfo(
            h.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        )
    };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    let _free = Local(sd);
    if !sid_is_me(owner)? {
        return Err(denied());
    }
    let mut pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(h.as_raw_handle(), &mut pid) } == 0 {
        return Err(last_err());
    }
    let p = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if p.is_null() {
        return Err(denied());
    }
    let p = unsafe { OwnedHandle::from_raw_handle(p) };
    let mut tok: HANDLE = null_mut();
    if unsafe { OpenProcessToken(p.as_raw_handle(), TOKEN_QUERY, &mut tok) } == 0 {
        return Err(denied());
    }
    let tok = unsafe { OwnedHandle::from_raw_handle(tok) };
    if !token_user_is_me(&token_info_of(&tok, TokenUser)?)? {
        return Err(denied());
    }
    // 같은 사용자라도 낮은 무결성(샌드박스·브라우저 렌더러 등) 프로세스가 이름을 먼저 쥐었을 수 있다 — medium 미만이면 거절.
    if integrity_rid(&token_info_of(&tok, TokenIntegrityLevel)?)? < SECURITY_MANDATORY_MEDIUM_RID {
        return Err(denied());
    }
    Ok(())
}

/// `SECURITY_MANDATORY_MEDIUM_RID`(winnt.h). 기능 플래그 하나를 더 켜지 않으려고 값을 둔다.
const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;

/// `TokenIntegrityLevel` 정보의 무결성 RID(라벨 SID 의 마지막 하위 권한). 꼴이 틀리면 오류(닫힌 쪽).
fn integrity_rid(info: &crate::privfs::windows::TokenInfo) -> io::Result<u32> {
    let sid = unsafe { (*info.as_ptr::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    if sid.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "no integrity label",
        ));
    }
    let n = unsafe { *GetSidSubAuthorityCount(sid) };
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bad integrity label",
        ));
    }
    Ok(unsafe { *GetSidSubAuthority(sid, u32::from(n) - 1) })
}

/// 서버 쪽 확인: 붙은 클라이언트의 토큰 사용자가 나인가. Impersonate → 스레드 토큰 → RevertToSelf.
fn client_is_me(h: HANDLE) -> io::Result<bool> {
    if unsafe { ImpersonateNamedPipeClient(h) } == 0 {
        return Err(last_err());
    }
    let mut tok: HANDLE = null_mut();
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut tok) };
    let open_err = last_err();
    if unsafe { RevertToSelf() } == 0 {
        // 남의 신원으로 계속 돌 수는 없다.
        std::process::abort();
    }
    if opened == 0 {
        return Err(open_err);
    }
    let tok = unsafe { OwnedHandle::from_raw_handle(tok) };
    token_user_is_me(&token_info_of(&tok, TokenUser)?)
}

/// pipe 서버. 다음 인스턴스를 미리 하나 만들어 두고 `accept` 마다 붙은 것을 내준다(접속마다 스레드 모델 그대로).
pub struct Listener {
    path: Vec<u16>,
    sd: PipeSd,
    next: Mutex<Option<OwnedHandle>>,
}

// 유닉스 `UnixListener` 처럼 `Debug` 를 준다(오퍼레이터의 `ClaimOutcome` 이 derive 한다). 손잡이·보안 기술자는 싣지 않는다.
impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("path", &String::from_utf16_lossy(&self.path))
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// 이 이름의 첫 인스턴스를 만든다. 이미 누가 쥔 이름이면 실패한다(`FILE_FLAG_FIRST_PIPE_INSTANCE`) —
    /// 단일 실행 판정은 lock 파일 몫이라, 이 실패는 「내 이름을 남이 쥐었다」는 이상 신호다.
    pub fn bind(name: &str) -> io::Result<Self> {
        let me = Self {
            path: wide(&pipe_path(name)?),
            sd: PipeSd::new()?,
            next: Mutex::new(None),
        };
        let first = me.instance(true)?;
        *lock(&me.next) = Some(first);
        Ok(me)
    }

    fn instance(&self, first: bool) -> io::Result<OwnedHandle> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0.0,
            bInheritHandle: 0,
        };
        let mut open = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let h = unsafe {
            CreateNamedPipeW(
                self.path.as_ptr(),
                open,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUF,
                BUF,
                0,
                &sa,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(last_err());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    /// 클라이언트 하나를 기다린다. 사용자가 다른 클라이언트는 끊고 다음을 기다린다.
    pub fn accept(&self) -> io::Result<Stream> {
        loop {
            let h = match lock(&self.next).take() {
                Some(h) => h,
                None => self.instance(false)?,
            };
            let ev = Event::new()?;
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = ev.0.as_raw_handle();
            let connected = if unsafe { ConnectNamedPipe(h.as_raw_handle(), &mut ov) } != 0 {
                true
            } else {
                match unsafe { GetLastError() } {
                    ERROR_PIPE_CONNECTED => true,
                    ERROR_IO_PENDING => {
                        let mut n = 0u32;
                        unsafe { GetOverlappedResult(h.as_raw_handle(), &ov, &mut n, 1) != 0 }
                    }
                    // 붙었다가 바로 떠난 클라이언트 — 이 인스턴스는 버리고 다음.
                    ERROR_NO_DATA => false,
                    e => return Err(io::Error::from_raw_os_error(e as i32)),
                }
            };
            // 다음 클라이언트가 PIPE_BUSY 를 덜 보게 바로 새 인스턴스를 만들어 둔다.
            if let Ok(n) = self.instance(false) {
                *lock(&self.next) = Some(n);
            }
            if !connected {
                continue;
            }
            match client_is_me(h.as_raw_handle()) {
                Ok(true) => return Ok(Stream::new(h, true)),
                _ => {
                    unsafe { DisconnectNamedPipe(h.as_raw_handle()) };
                    continue;
                }
            }
        }
    }

    pub fn incoming(&self) -> Incoming<'_> {
        Incoming(self)
    }
}

pub struct Incoming<'a>(&'a Listener);
impl Iterator for Incoming<'_> {
    type Item = io::Result<Stream>;
    fn next(&mut self) -> Option<Self::Item> {
        Some(self.0.accept())
    }
}

#[cfg(test)]
mod tests;
