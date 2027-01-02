//! 지킴이(`box-keeper`). 도우미가 갑자기 죽어도 상자가 남지 않게 한다. 맥에는 띄운 쪽이 죽으면 함께 끝내 주는 커널 기능이 없다.
//!
//! 도우미가 하나씩 띄우고 관을 쥔다. 도우미가 죽으면 커널이 관을 닫고, 지킴이는 주인을 잃은 상자를 끝낸 뒤 스스로 끝난다.
//! 도우미의 프로세스 그룹과 세션에서 떨어져 있어, 그 그룹을 통째로 끝내도 남는다.

use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::seat::clean_leftovers;

/// 남은 것을 끝내 보는 횟수와 그 사이. 도우미의 마지막 상자가 막 뜨던 중일 수 있어 한 번으로 그치지 않는다.
const TRIES: usize = 20;
const BETWEEN: Duration = Duration::from_millis(500);
/// 잇달아 이만큼 남은 것이 없으면 끝낸다.
const CLEAN: usize = 3;

pub struct Keeper {
    child: Child,
}

impl Keeper {
    /// `under` 는 상자의 폴더들을 두는 곳이다.
    pub fn start(under: &Path) -> io::Result<Self> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("box-keeper")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: 자식에서 async-signal-safe 한 부름 하나만 한다.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let to = child.stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        to.write_all(under.as_os_str().as_bytes())?;
        to.write_all(b"\n")?;
        Ok(Self { child })
    }

    /// 상자를 띄우기 전에 부른다. 죽었으면 새로 띄우고, 안 되면 상자를 띄우지 않는다.
    pub fn ready(&mut self, under: &Path) -> io::Result<()> {
        if self.child.try_wait()?.is_some() {
            *self = Self::start(under)?;
        }
        Ok(())
    }
}

/// `box-keeper` 의 본체. 첫 줄이 폴더이고, 그 뒤 입력이 닫히면 도우미가 끝난 것이다.
pub fn main() -> i32 {
    let mut text = Vec::new();
    if io::stdin().read_to_end(&mut text).is_err() || text.pop() != Some(b'\n') {
        return 1;
    }
    let under = PathBuf::from(std::ffi::OsString::from_vec(text));
    let mut clean = 0;
    for _ in 0..TRIES {
        clean = match clean_leftovers(&under) {
            Ok(true) => clean + 1,
            _ => 0,
        };
        if clean == CLEAN {
            return 0;
        }
        std::thread::sleep(BETWEEN);
    }
    1
}
