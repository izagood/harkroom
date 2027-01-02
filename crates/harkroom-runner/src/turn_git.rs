//! 샌드박스 턴의 하네스가 스스로 부르는 `git`. PATH 맨 앞의 이 `git` 은 지금 폴더의 저장소를 샌드박스에서 읽기만 한다
//! (`harkroom-operator box-git-here`). **아직 어느 턴도 쓰지 않는다**([`crate::turn_command::TurnCommandOptions::boxed_git`]).
//!
//! - 하네스의 환경 변수는 홈을 찾는 데 드는 셋만 넘긴다. `GIT_*` 와 턴 열쇠는 오퍼레이터에도 가지 않는다.
//! - 에이전트의 셸 명령은 샌드박스 안에서 제 PATH 로 돈다 — 이 `git` 을 만나지 않는다.

use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use crate::turn_env::{PATH_LIST_SEP, sh_quote};

/// `dir` 에 `git` 을 두고 PATH 에 실을 글자를 돌려준다. `dir` 은 에이전트의 명령이 쓰지 못하는 곳이어야 한다.
/// 여러 턴이 함께 써도 된다 — 내용이 같고, 통째로 바꿔 넣는다.
pub fn prepare(dir: &Path, operator_bin: &str) -> io::Result<String> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    let name = dir
        .to_str()
        .filter(|d| dir.is_absolute() && !d.contains(PATH_LIST_SEP))
        .ok_or_else(bad)?;
    if !Path::new(operator_bin).is_absolute() {
        return Err(bad());
    }
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let at = std::fs::symlink_metadata(dir)?;
    // SAFETY: 실패가 없는 부름이다.
    let me = unsafe { libc::getuid() };
    if !at.is_dir() || at.uid() != me || at.mode() & 0o022 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let text = format!(
        "#!/bin/sh\nexec /usr/bin/env -i HOME=\"$HOME\" USER=\"$USER\" LOGNAME=\"$LOGNAME\" {} box-git-here \"$@\"\n",
        sh_quote(operator_bin)
    );
    let new = dir.join(format!(
        ".git-{}",
        harkroom_os::rand::hex(8).map_err(|_| io::Error::other("rand"))?
    ));
    let put = || {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&new)?;
        f.write_all(text.as_bytes())?;
        drop(f);
        std::fs::rename(&new, dir.join("git"))
    };
    put().inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })?;
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::process::Command;

    fn room(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-turn-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_the_arguments_and_the_home_reach_the_operator() {
        let d = room("env");
        let op = d.join("it's an operator");
        std::fs::write(&op, "#!/bin/sh\nprintf '<%s>' \"$@\"\necho\nenv\n").unwrap();
        std::fs::set_permissions(&op, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..2 {
            prepare(&d.join("bin"), op.to_str().unwrap()).unwrap();
        }
        let path = prepare(&d.join("bin"), op.to_str().unwrap()).unwrap();
        let o = Command::new("/bin/sh")
            .args(["-c", "exec git log -1 '--format=%s x'"])
            .env("PATH", format!("{path}:/usr/bin:/bin"))
            .env("HOME", "/h o")
            .env("GIT_DIR", "/other/.git")
            .env("HARKROOM_TURN_KEY", "key")
            .output()
            .unwrap();
        let text = String::from_utf8(o.stdout).unwrap();
        let (asked, env) = text.split_once('\n').unwrap();
        assert_eq!(asked, "<box-git-here><log><-1><--format=%s x>");
        assert!(env.contains("HOME=/h o\n"), "{env}");
        assert!(
            !env.contains("GIT_DIR") && !env.contains("TURN_KEY"),
            "{env}"
        );
        assert_eq!(std::fs::read_dir(d.join("bin")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_that_others_can_change_is_refused() {
        let d = room("dir");
        let op = "/op";
        std::fs::create_dir(d.join("open")).unwrap();
        std::fs::set_permissions(d.join("open"), std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::create_dir(d.join("real")).unwrap();
        symlink(d.join("real"), d.join("link")).unwrap();
        for name in ["open", "link", "a:b"] {
            assert!(prepare(&d.join(name), op).is_err(), "{name}");
        }
        assert!(prepare(Path::new("rel"), op).is_err());
        assert!(prepare(&d.join("ok"), "op").is_err());
        prepare(&d.join("ok"), op).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}
