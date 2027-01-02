//! `harkroom-operator mcp-away <명령> <인자…>` — MCP 서버를 작업 폴더가 아닌 `/` 에서 띄운다.
//!
//! 하네스는 MCP 서버를 작업 폴더에서 띄운다. 여기서 명령의 실제 경로를 작업 폴더 밖에서 찾고, `/` 로 옮긴 뒤 이 프로세스가
//! 그대로 그 명령이 된다. 작업 폴더 안의 명령이면 띄우지 않는다.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 띄우지 못했을 때의 종료 코드.
pub const FAILED: i32 = 126;

/// 성공하면 돌아오지 않는다.
pub fn main(args: &[OsString]) -> i32 {
    let Some((command, rest)) = args.split_first() else {
        eprintln!("mcp-away: 띄울 명령이 없다");
        return FAILED;
    };
    let Ok(folder) = std::env::current_dir().and_then(|d| d.canonicalize()) else {
        eprintln!("mcp-away: 지금 폴더를 알 수 없다");
        return FAILED;
    };
    let path = outside(&std::env::var_os("PATH").unwrap_or_default(), &folder);
    let Some(program) = find(command, &path, &folder) else {
        eprintln!(
            "mcp-away: {} 을(를) 작업 폴더 밖에서 찾지 못했다",
            command.to_string_lossy()
        );
        return FAILED;
    };
    let mut c = Command::new(&program);
    c.args(rest)
        .current_dir("/")
        .env("PATH", join(&path))
        .env("PWD", "/")
        .env_remove("OLDPWD");
    eprintln!("mcp-away: {} — {}", program.display(), c.exec());
    FAILED
}

/// PATH 에서 상대 경로와 `folder` 안의 폴더를 뺀다.
fn outside(path: &OsStr, folder: &Path) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|d| d.is_absolute() && d.canonicalize().is_ok_and(|r| !r.starts_with(folder)))
        .collect()
}

fn join(path: &[PathBuf]) -> OsString {
    std::env::join_paths(path).unwrap_or_default()
}

/// 이름은 `path` 에서 찾는다. 경로면 절대 경로만 받는다. 링크를 따라간 자리가 `folder` 안이면 없는 것이다.
fn find(command: &OsStr, path: &[PathBuf], folder: &Path) -> Option<PathBuf> {
    let named = Path::new(command);
    let ok = |p: &Path| {
        harkroom_os::exe::is_executable_file(p)
            && p.canonicalize().is_ok_and(|r| !r.starts_with(folder))
    };
    if named.is_absolute() {
        return ok(named).then(|| named.to_path_buf());
    }
    if named.components().count() != 1 {
        return None;
    }
    path.iter().map(|d| d.join(named)).find(|p| ok(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn commands_are_found_outside_the_folder_only() {
        let root = std::env::temp_dir().join(format!("hk-mcp-away-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (work, bin) = (root.join("work"), root.join("bin"));
        for d in [&work, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (work, bin) = (work.canonicalize().unwrap(), bin.canonicalize().unwrap());
        let put = |p: PathBuf| {
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        put(work.join("tool"));
        put(work.join("inner"));
        put(bin.join("tool"));
        symlink(work.join("inner"), bin.join("inner")).unwrap();
        symlink(&work, root.join("alias")).unwrap();

        let listed = [work.clone(), root.join("alias"), ".".into(), bin.clone()];
        let path = outside(&join(&listed), &work);
        assert_eq!(path, std::slice::from_ref(&bin));
        let f = |c: &OsStr| find(c, &path, &work);
        assert_eq!(f("tool".as_ref()), Some(bin.join("tool")));
        assert_eq!(f(bin.join("tool").as_os_str()), Some(bin.join("tool")));
        for no in ["inner", "none", "./tool", "..", ""] {
            assert_eq!(f(no.as_ref()), None, "{no}");
        }
        assert_eq!(f(work.join("tool").as_os_str()), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
