//! PTY 실행의 Windows 쪽 — ConPTY(W3b). 유닉스 `unix.rs` 와 같은 겉(`spawn_pty`·`PtyHandle`·`PtyProcess`·
//! `read_until_closed_or_stopped`)을 둔다. 설계는 internal W1 설계서 §3(ConPTY)·§4.1(턴 Job)이다.
//!
//! - 띄우기: 비상속 관 둘 → `CreatePseudoConsole` → `STARTUPINFOEX` 에 PSEUDOCONSOLE 속성만 →
//!   `CreateProcessW(절대 경로, bInheritHandles=FALSE, SUSPENDED)` → 턴 Job 에 넣기 → `ResumeThread`.
//!   물려줄 핸들이 없으므로 유닉스의 spawn 줄 세우기(fd CLOEXEC 틈)는 Windows PTY 에는 필요 없다.
//! - 끝내기: 협조 종료 = `ClosePseudoConsole`(하네스에 CTRL_CLOSE) → 유예 → `TerminateJobObject(job, 143)`.
//!   강제 종료 = `TerminateJobObject(job, 137)`. 어느 쪽도 pid 로 프로세스를 다시 열지 않는다 — Job 손잡이를 쥐고 있으므로
//!   번호가 재사용돼도 다른 프로세스에 닿지 않는다(security #3091 W3b 조건).
//! - `ClosePseudoConsole` 은 conhost 가 남은 출력을 다 쓸 때까지 막힐 수 있다. 출력 관을 읽는 스레드가 도는 동안에만 부른다
//!   (러너 `pty_turn` 은 읽기 스레드를 `wait` 보다 먼저 세운다).
//! - .cmd·.bat 은 띄우지 않는다 — `CreateProcessW` 가 cmd.exe 로 넘겨 인자를 다시 해석한다. npm shim 해석은 W4 몫이다.

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::{ExecutableNotFound, PtyExit, SpawnError, SpawnSpec, pty_env_defaults};
use crate::proctree::tree::win::{Job, KILLED_EXIT};

/// 협조 종료(ClosePseudoConsole)의 유예가 지나 걷은 턴의 종료 코드 — 유닉스 SIGTERM 회수(128+15)와 같은 수다.
/// 러너의 「정상 회수」 판정(`turn_run::SIGTERM_EXIT`)이 이 수를 본다.
const TERMINATED_EXIT: u32 = 143;

fn has_runnable_ext(p: &Path) -> bool {
    p.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"))
}

fn is_runnable(p: &Path) -> bool {
    has_runnable_ext(p) && std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// `command` 를 `path` 로 풀어 띄울 수 있는 절대 경로를 돌려준다. 유닉스 execvp 규칙 대신(W1 설계 §3.3):
/// - 이름에 `\`·`/` 가 있으면 **절대 경로**만 받는다(확장자가 없으면 `.exe` 를 붙여 본다).
/// - PATH 는 `;` 로 나누고 빈 항목·상대 항목은 버린다(작업 폴더를 찾지 않는다).
/// - 확장자는 `PATHEXT` 를 믿지 않고 `.exe`(이미 붙었으면 `.exe`·`.com`)만 본다. .cmd·.bat 은 찾지 않는다.
pub fn resolve_executable(command: &str, path: Option<&str>) -> Option<PathBuf> {
    let with_exe = |p: PathBuf| -> Option<PathBuf> {
        if p.extension().is_some() {
            return is_runnable(&p).then_some(p);
        }
        let mut s = p.into_os_string();
        s.push(".exe");
        let p = PathBuf::from(s);
        is_runnable(&p).then_some(p)
    };
    if command.contains(['\\', '/']) {
        let p = PathBuf::from(command);
        return if p.is_absolute() { with_exe(p) } else { None };
    }
    if command.is_empty() {
        return None;
    }
    path.unwrap_or("")
        .split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(Path::new)
        .filter(|d| d.is_absolute())
        .find_map(|d| with_exe(d.join(command)))
}

/// 유닉스와 같은 이름의 잠금. Windows PTY spawn 은 물려줄 핸들이 없어 줄 세울 필요가 없지만, 「fd 를 막 열고 띄우는」
/// 다른 자식이 같은 잠금을 쓰도록 겉을 맞춘다.
pub fn spawn_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// ConPTY 손잡이. 한 번만 닫는다 — 협조 종료·`wait`·Drop 중 먼저 오는 쪽이 닫는다.
struct PseudoConsole(Mutex<Option<Hpc>>);

struct Hpc(HPCON);
// SAFETY: HPCON 은 어느 스레드에서 써도 되는 ConPTY 손잡이다. 닫기는 Mutex 로 한 번만 한다.
unsafe impl Send for Hpc {}

impl PseudoConsole {
    fn resize(&self, cols: u16, rows: u16) {
        if let Ok(g) = self.0.lock()
            && let Some(h) = g.as_ref()
        {
            // SAFETY: 닫히지 않은 HPCON 이다(잠금을 쥔 채 부른다).
            unsafe { ResizePseudoConsole(h.0, coord(cols, rows)) };
        }
    }

    /// 닫는다(막힐 수 있다 — 출력 관을 읽는 스레드가 돌고 있어야 한다). 잠금 밖에서 닫아 resize 가 기다리지 않게 한다.
    fn close(&self) {
        let h = self.0.lock().ok().and_then(|mut g| g.take());
        if let Some(h) = h {
            // SAFETY: take 로 꺼낸, 아직 닫지 않은 HPCON 이다.
            unsafe { ClosePseudoConsole(h.0) };
        }
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        self.close();
    }
}

fn coord(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.clamp(1, i16::MAX as u16) as i16,
        Y: rows.clamp(1, i16::MAX as u16) as i16,
    }
}

struct State {
    /// 프로세스 손잡이가 신호 상태가 된 뒤 선다 — 이 뒤로는 쓰기·크기 바꾸기를 하지 않는다.
    exited: bool,
    kill_escalation_armed: bool,
}

/// PTY 조작 손잡이(유닉스 `PtyHandle` 과 같은 겉). 복제해 여러 곳이 쥔다. 끝난 뒤엔 no-op 이고 던지지 않는다.
#[derive(Clone)]
pub struct PtyHandle {
    input: Arc<File>,
    pc: Arc<PseudoConsole>,
    /// 턴 Job — 하네스와 그 손자까지. 마지막 복제가 사라지면 `KILL_ON_JOB_CLOSE` 로 남은 프로세스가 끝난다.
    job: Arc<Job>,
    pid: u32,
    state: Arc<Mutex<State>>,
    kill_grace: Duration,
}

impl PtyHandle {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn exited(&self) -> bool {
        self.state.lock().map(|s| s.exited).unwrap_or(true)
    }

    pub fn write(&self, chunk: &[u8]) {
        if self.exited() {
            return;
        }
        let _ = (&*self.input).write_all(chunk);
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if self.exited() {
            return;
        }
        self.pc.resize(cols, rows);
    }

    /// 유닉스 `kill` 과 같은 뜻: `sigkill` 이면 턴 Job 을 137 로 바로 끝낸다. 아니면 `ClosePseudoConsole`(하네스에
    /// CTRL_CLOSE)을 보내고 유예 뒤 Job 을 143 으로 끝낸다. 협조 종료는 한 번만 세운다. Close 가 막힐 수 있어 따로 스레드에서 한다.
    pub fn kill(&self, sigkill: bool) {
        if sigkill {
            self.job.terminate_with(KILLED_EXIT);
            return;
        }
        {
            let Ok(mut s) = self.state.lock() else { return };
            if s.exited || s.kill_escalation_armed {
                return;
            }
            s.kill_escalation_armed = true;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            me.pc.close();
            std::thread::sleep(me.kill_grace);
            // 이미 모두 끝났으면 빈 Job 이라 아무 일도 없다 — pid 가 아니라 Job 이라 재사용 걱정이 없다.
            me.job.terminate_with(TERMINATED_EXIT);
        });
    }

    /// 물러나기 유예 뒤의 강제 종료 — 턴 Job(하네스와 손자)을 137 로 끝낸다. 보냈으면 `true`.
    /// 유닉스의 「그 PTY 의 프로세스 그룹에 SIGKILL」과 같은 자리다. pid 로 다시 열지 않는다.
    pub fn kill_group(&self) -> bool {
        !self.exited() && self.job.terminate_with(KILLED_EXIT)
    }
}

/// 띄운 PTY 하나. `reader` 는 ConPTY 출력 관의 읽기 끝이다.
pub struct PtyProcess {
    pub handle: PtyHandle,
    pub reader: File,
    process: OwnedHandle,
}

impl PtyProcess {
    /// 자식이 끝날 때까지 막는다. 끝나면 ConPTY 를 닫아 출력 관에 EOF 가 오게 한다 — 그 사이 읽기 스레드가 남은 출력을
    /// 비운다(W1 §3.2: 옛 「종료 대기 → Close → 남은 출력 읽기」 순서는 교착이 나서 버렸다).
    pub fn wait(self) -> io::Result<PtyExit> {
        let h = self.process.as_raw_handle() as HANDLE;
        // SAFETY: 우리가 쥔 살아 있는 프로세스 손잡이다.
        if unsafe { WaitForSingleObject(h, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        if let Ok(mut s) = self.handle.state.lock() {
            s.exited = true;
        }
        let mut code: u32 = 0;
        // SAFETY: 같은 손잡이와 지역 출력 칸이다.
        let ok = unsafe { GetExitCodeProcess(h, &mut code) };
        let code = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(code)
        };
        self.handle.pc.close();
        Ok(PtyExit {
            code: Some(code? as i32),
            signal: None,
        })
    }
}

fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut v: Vec<u16> = s.encode_wide().collect();
    if v.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in argument",
        ));
    }
    v.push(0);
    Ok(v)
}

/// MSVC 인자 규칙(`CommandLineToArgvW`)으로 한 인자를 붙인다. 따옴표 앞 역슬래시는 두 배로, 끝 역슬래시도 두 배로.
fn push_arg(out: &mut String, arg: &str) -> io::Result<()> {
    if arg.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in argument",
        ));
    }
    if !out.is_empty() {
        out.push(' ');
    }
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        out.push_str(arg);
        return Ok(());
    }
    out.push('"');
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    Ok(())
}

fn command_line(command: &str, args: &[String]) -> io::Result<Vec<u16>> {
    let mut s = String::new();
    push_arg(&mut s, command)?;
    for a in args {
        push_arg(&mut s, a)?;
    }
    wide(OsStr::new(&s))
}

/// 자식 env 블록(UTF-16, `k=v\0…\0\0`). 키는 대소문자 없이 하나로 — 뒤에 온 것이 이긴다. 정렬은 대문자 키 순서.
fn env_block(env: &[(String, String)], extra: &[(&'static str, String)]) -> io::Result<Vec<u16>> {
    let mut all: Vec<(String, String)> = Vec::new();
    for (k, v) in env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .chain(extra.iter().map(|(k, v)| (*k, v.as_str())))
    {
        if k.is_empty() || k.contains(['=', '\0']) || v.contains('\0') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad env entry"));
        }
        all.retain(|(o, _)| !o.eq_ignore_ascii_case(k));
        all.push((k.to_string(), v.to_string()));
    }
    all.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut out: Vec<u16> = Vec::new();
    for (k, v) in &all {
        out.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
        out.push(0);
    }
    if out.is_empty() {
        out.push(0);
    }
    out.push(0);
    Ok(out)
}

/// 비상속 익명 관 하나(읽기, 쓰기). 보안 속성 null = 상속 안 됨 — 같은 러너가 std `Command` 로 띄우는 다른 자식에게도
/// 새지 않는다(W1 R5).
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut r: HANDLE = std::ptr::null_mut();
    let mut w: HANDLE = std::ptr::null_mut();
    // SAFETY: 지역 출력 칸 둘, 보안 속성 null, 기본 크기.
    if unsafe { CreatePipe(&mut r, &mut w, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe 가 막 연 손잡이다 — 소유권을 넘겨받는다.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(r as RawHandle),
            OwnedHandle::from_raw_handle(w as RawHandle),
        )
    })
}

/// 속성 목록 버퍼(PSEUDOCONSOLE 하나). Drop 에서 지운다.
struct AttrList(Vec<usize>);

impl AttrList {
    fn new() -> io::Result<AttrList> {
        let mut size: usize = 0;
        // SAFETY: 크기만 묻는 첫 호출 — 실패(ERROR_INSUFFICIENT_BUFFER)가 정상이다.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        // SAFETY: 위에서 받은 크기 이상의 정렬된 버퍼다.
        if unsafe { InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), 1, 0, &mut size) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(AttrList(buf))
    }

    fn ptr(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        // SAFETY: new 에서 초기화한 목록이다.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

/// PTY 를 열고 자식을 띄운다(유닉스 `spawn_pty` 와 같은 겉). 하네스 부재는 spawn **전에** 잰다.
pub fn spawn_pty(spec: &SpawnSpec<'_>, kill_grace: Duration) -> Result<PtyProcess, SpawnError> {
    // Windows env 키는 대소문자를 가리지 않는다(`Path` 가 흔하다).
    let path = spec
        .env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.as_str());
    let not_found = || {
        SpawnError::NotFound(ExecutableNotFound {
            command: spec.harness.to_string(),
            path: path.map(str::to_string),
        })
    };
    if resolve_executable(spec.harness, path).is_none() {
        return Err(not_found());
    }
    let program = resolve_executable(spec.command, path).ok_or_else(not_found)?;
    let io_err = SpawnError::Io;

    let app = wide(program.as_os_str()).map_err(io_err)?;
    let mut cmdline = command_line(spec.command, spec.args).map_err(io_err)?;
    let env = env_block(
        spec.env,
        &pty_env_defaults(spec.env, std::env::var("LANG").ok().as_deref()),
    )
    .map_err(io_err)?;
    let cwd = wide(spec.cwd.as_os_str()).map_err(io_err)?;

    // 입력 관: 우리가 쓰는 쪽(in_w) → ConPTY 가 읽는 쪽(in_r). 출력 관: ConPTY 가 쓰는 쪽(out_w) → 우리가 읽는 쪽(out_r).
    let (in_r, in_w) = pipe().map_err(io_err)?;
    let (out_r, out_w) = pipe().map_err(io_err)?;
    let mut hpc: HPCON = Default::default();
    // SAFETY: 살아 있는 관 손잡이 둘과 지역 출력 칸이다.
    let hr = unsafe {
        CreatePseudoConsole(
            coord(spec.cols, spec.rows),
            in_r.as_raw_handle() as HANDLE,
            out_w.as_raw_handle() as HANDLE,
            0,
            &mut hpc,
        )
    };
    if hr < 0 {
        return Err(SpawnError::Io(io::Error::from_raw_os_error(hr)));
    }
    let pc = Arc::new(PseudoConsole(Mutex::new(Some(Hpc(hpc)))));
    // conhost 가 복제해 쥐었다 — 우리 쪽 끝은 닫아야 자식이 끝났을 때 EOF 가 온다.
    drop(in_r);
    drop(out_w);

    let mut attrs = AttrList::new().map_err(io_err)?;
    // SAFETY: 초기화된 목록, lpValue 는 HPCON 값 자체(MS 예제와 같음), 크기는 HPCON 크기.
    if unsafe {
        UpdateProcThreadAttribute(
            attrs.ptr(),
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const c_void,
            std::mem::size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    } == 0
    {
        return Err(SpawnError::Io(io::Error::last_os_error()));
    }

    // SAFETY: 0 으로 채운 STARTUPINFOEXW 는 유효하다.
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    // 부모 stdio 가 관으로 리다이렉트된 러너(오퍼레이터가 띄움)에서 자식이 ConPTY 대신 부모 std 핸들을 받는 함정(W1 M1)을
    // 막는다 — std 핸들을 null 로 명시한다. 실물 확인은 W7.
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = attrs.ptr();
    // SAFETY: 0 으로 채운 출력 칸이다.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // Job 은 띄우기 전에 만든다 — 못 만들면 띄우지 않는다.
    let job = Arc::new(Job::new().map_err(io_err)?);
    // SAFETY: 모든 문자열은 NUL 로 끝나는 지역 버퍼, 명령줄은 쓰기 가능, env 는 UTF-16 블록, 상속 FALSE.
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    drop(attrs);
    if ok == 0 {
        let e = io::Error::last_os_error();
        // 사전 검사와 spawn 사이에 사라진 경우 — 결론이 같으니 같은 타입으로 올린다.
        return Err(if e.kind() == io::ErrorKind::NotFound {
            not_found()
        } else {
            SpawnError::Io(e)
        });
    }
    // SAFETY: CreateProcessW 가 막 연 손잡이다 — 소유권을 넘겨받는다.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(pi.hProcess as RawHandle),
            OwnedHandle::from_raw_handle(pi.hThread as RawHandle),
        )
    };
    // 멈춘 채 띄웠으므로 Job 에 넣기 전에 손자가 생길 틈이 없다(W3a `spawn_tree` 의 µs 틈과 다르다).
    if let Err(e) = job.assign_raw(pi.hProcess) {
        // SAFETY: 아직 돌지 않은 우리 자식이다.
        unsafe { TerminateProcess(pi.hProcess, KILLED_EXIT) };
        return Err(SpawnError::Io(e));
    }
    // SAFETY: 멈춘 채 띄운 주 스레드 손잡이다.
    if unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) } == u32::MAX {
        let e = io::Error::last_os_error();
        job.terminate_with(KILLED_EXIT);
        return Err(SpawnError::Io(e));
    }
    drop(thread);

    let input = File::from(in_w);
    let reader = File::from(out_r);
    let handle = PtyHandle {
        input: Arc::new(input),
        pc,
        job,
        pid: pi.dwProcessId,
        state: Arc::new(Mutex::new(State {
            exited: false,
            kill_escalation_armed: false,
        })),
        kill_grace,
    };
    Ok(PtyProcess {
        handle,
        reader,
        process,
    })
}

/// 출력 관을 끝까지 읽는다 — ConPTY 가 닫히면 관이 끊겨(ERROR_BROKEN_PIPE) 끝난다. 그것은 오류가 아니라 끝이다.
pub fn read_until_closed(reader: File, on_chunk: impl FnMut(&[u8])) {
    read_until_closed_or_stopped(reader, &AtomicBool::new(false), on_chunk);
}

/// 읽을 것이 없을 때 `stop` 을 다시 볼 간격. 익명 관에는 poll 이 없어 `PeekNamedPipe` 로 들여다본다.
const READ_STOP_POLL: Duration = Duration::from_millis(20);

/// `read_until_closed` 에 멈춤 깃발을 더했다(유닉스와 같은 뜻). 읽을 것이 있을 때만 `ReadFile` 하므로 막히지 않고 깃발을 본다.
pub fn read_until_closed_or_stopped(
    mut reader: File,
    stop: &AtomicBool,
    mut on_chunk: impl FnMut(&[u8]),
) {
    let mut buf = vec![0u8; 64 * 1024];
    let h = reader.as_raw_handle() as HANDLE;
    loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let mut avail: u32 = 0;
        // SAFETY: 살아 있는 관 손잡이, 버퍼 없이 남은 양만 묻는다.
        let ok = unsafe {
            PeekNamedPipe(
                h,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut avail,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            // 끊김(ERROR_BROKEN_PIPE)을 포함해 어떤 실패든 끝이다.
            return;
        }
        if avail == 0 {
            std::thread::sleep(READ_STOP_POLL);
            continue;
        }
        let want = (avail as usize).min(buf.len());
        match reader.read(&mut buf[..want]) {
            Ok(0) => return,
            Ok(n) => on_chunk(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(cmd: &str, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let w = command_line(cmd, &args).unwrap();
        String::from_utf16(&w[..w.len() - 1]).unwrap()
    }

    #[test]
    fn quotes_like_msvc() {
        assert_eq!(
            line("a", &["b c", "", r#"x"y"#, r"d\", r#"e\"f"#]),
            r#"a "b c" "" "x\"y" d\ "e\\\"f""#
        );
        assert_eq!(line("a", &[r"p q\"]), r#"a "p q\\""#);
        assert!(command_line("a", &["x\0y".to_string()]).is_err());
    }

    #[test]
    fn env_block_dedupes_case_insensitively() {
        let env = vec![
            ("Path".to_string(), "A".to_string()),
            ("x".to_string(), "1".to_string()),
        ];
        let b = env_block(&env, &[("PATH", "B".to_string())]).unwrap();
        let s = String::from_utf16(&b).unwrap();
        assert_eq!(s, "PATH=B\0x=1\0\0");
        assert!(env_block(&[("a=b".to_string(), "1".to_string())], &[]).is_err());
    }

    /// 사람이 `Lang`·`term` 처럼 대소문자 섞인 키로 준 값을 기본값이 덮지 않는다(#3093 security nit 2).
    #[test]
    fn env_defaults_keep_mixed_case_keys() {
        let env = vec![
            ("Lang".to_string(), "ko_KR.UTF-8".to_string()),
            ("term".to_string(), "dumb".to_string()),
        ];
        let defaults = pty_env_defaults(&env, Some("en_US.UTF-8"));
        assert_eq!(defaults, vec![("COLORTERM", "truecolor".to_string())]);
        let s = String::from_utf16(&env_block(&env, &defaults).unwrap()).unwrap();
        assert_eq!(s, "COLORTERM=truecolor\0Lang=ko_KR.UTF-8\0term=dumb\0\0");
    }

    #[test]
    fn resolve_skips_relative_and_cmd() {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let sys32 = format!(r"{sys}\System32");
        let found = resolve_executable("cmd", Some(&format!(".;;relative;{sys32}"))).unwrap();
        assert!(found.is_absolute());
        assert!(resolve_executable("cmd", Some(".;relative")).is_none());
        assert!(resolve_executable(r"relative\cmd.exe", Some(&sys32)).is_none());
        assert!(resolve_executable(&format!(r"{sys32}\cmd"), None).is_some());
    }

    /// ConPTY 로 `cmd /c echo` 왕복 — 출력이 오고 EOF 로 끝나며 종료 코드가 보인다(W1 W3 완료 조건).
    #[test]
    fn conpty_echo_roundtrip() {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let path = format!(r"{sys}\System32");
        let env = vec![
            ("PATH".to_string(), path.clone()),
            ("SystemRoot".to_string(), sys.clone()),
        ];
        let args = vec![
            "/d".to_string(),
            "/c".to_string(),
            "echo hark-w3b& exit 7".to_string(),
        ];
        let cwd = std::env::temp_dir();
        let spec = SpawnSpec {
            harness: "cmd",
            command: "cmd",
            args: &args,
            env: &env,
            cwd: &cwd,
            cols: 80,
            rows: 24,
        };
        let p = spawn_pty(&spec, Duration::from_secs(1)).unwrap();
        let reader = p.reader.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let mut out = Vec::new();
            read_until_closed(reader, |c| out.extend_from_slice(c));
            out
        });
        let exit = p.wait().unwrap();
        let out = t.join().unwrap();
        assert_eq!(exit.code, Some(7));
        assert!(String::from_utf8_lossy(&out).contains("hark-w3b"));
    }

    /// 강제 종료는 Job 으로 — 손잡이를 쥔 채 137 로 끝난다(pid 로 다시 열지 않는다).
    #[test]
    fn kill_group_terminates_job_with_137() {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let path = format!(r"{sys}\System32");
        let env = vec![
            ("PATH".to_string(), path.clone()),
            ("SystemRoot".to_string(), sys.clone()),
        ];
        let args = vec![
            "/d".to_string(),
            "/c".to_string(),
            "ping -n 30 127.0.0.1 >nul".to_string(),
        ];
        let cwd = std::env::temp_dir();
        let spec = SpawnSpec {
            harness: "cmd",
            command: "cmd",
            args: &args,
            env: &env,
            cwd: &cwd,
            cols: 80,
            rows: 24,
        };
        let p = spawn_pty(&spec, Duration::from_secs(1)).unwrap();
        let reader = p.reader.try_clone().unwrap();
        let t = std::thread::spawn(move || read_until_closed(reader, |_| {}));
        assert!(p.handle.kill_group());
        let exit = p.wait().unwrap();
        t.join().unwrap();
        assert_eq!(exit.code, Some(137));
    }
}
