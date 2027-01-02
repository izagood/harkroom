use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// `tmp` 에 0600 새 파일(`create_new`·`O_NOFOLLOW`)로 쓰고 fsync 한 뒤 `path` 로 rename 한다. 실패하면 `tmp` 를 지운다.
/// 그 자리에 링크가 있어도 링크를 따라가 대상을 덮지 않고 링크째 바뀐다. `tmp` 이름은 호출부가 짓는다.
pub fn write_via_tmp(tmp: &Path, path: &Path, body: &[u8]) -> io::Result<()> {
    let res = (|| {
        let mut f = create_new_private_nofollow(tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        fs::rename(tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(tmp);
    }
    res
}

/// 0600 새 파일(`create_new`)을 연다. 링크를 따로 막지 않는다(`create_new` 는 그 자리에 무엇이 있으면 실패한다).
pub fn create_new_private(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// 0600 새 파일(`create_new`·`O_NOFOLLOW`)을 연다.
pub fn create_new_private_nofollow(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// 연 파일의 권한을 0600 으로 맞춘다(umask 를 탄 mode 를 다시 박는다).
pub fn set_file_private(f: &fs::File) -> io::Result<()> {
    f.set_permissions(fs::Permissions::from_mode(0o600))
}

/// `path` 를 0600 으로 열어(`create`·`truncate`) 그 자리에 쓴다. 새로 만들 때만 0600 이 먹는다(있던 파일의 권한은 그대로).
pub fn write_truncate(path: &Path, body: &[u8]) -> io::Result<()> {
    open_truncate_private(path)?.write_all(body)
}

/// `path` 를 0600 으로 연다(`write`·`create`·`truncate`). 새로 만들 때만 0600 이 먹는다(있던 파일의 권한은 그대로).
pub fn open_truncate_private(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

/// 0600 으로 덧붙여 쓰기(`append`·`create`)로 연다. 마지막 칸이 링크면 열지 않고(`O_NOFOLLOW`), FIFO 에 멈추지 않게
/// (`O_NONBLOCK`) 연 뒤 **연 핸들**이 일반 파일인지 본다. 새로 만들 때만 0600 이 먹는다(있던 파일의 권한은 그대로).
pub fn open_append_private_nofollow(path: &Path) -> io::Result<fs::File> {
    let f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    regular_file(f)
}

/// 읽기로 연다. 마지막 칸이 링크면 열지 않고(`O_NOFOLLOW`), FIFO 에 멈추지 않게(`O_NONBLOCK`) 연 뒤 연 핸들이 일반
/// 파일인지 본다.
pub fn open_read_nofollow(path: &Path) -> io::Result<fs::File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    regular_file(f)
}

/// 비밀 파일(토큰 등)을 읽기로 연다 — 링크는 열지 않고, **연 핸들**이 일반 파일이며 내 것이고 그룹·남에게 닫혀(0600 이하)
/// 있을 때만 돌려준다. 없으면 `NotFound`.
pub fn open_read_owned_private(path: &Path) -> io::Result<fs::File> {
    let f = open_read_nofollow(path)?;
    let meta = f.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("not owned by this user"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other("group/other access"));
    }
    Ok(f)
}

fn regular_file(f: fs::File) -> io::Result<fs::File> {
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(f)
}

/// 폴더 하나를 0700 으로 새로 만든다(`mkdir`, 부모는 만들지 않음). 이미 있으면 `AlreadyExists` 로 실패한다.
pub fn create_dir_private(dir: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(dir)
}

/// `mkdir -p` — 새로 만드는 폴더만 0700(이미 있으면 그대로).
pub fn create_dir_all_private(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// 그 자리의 권한을 0700 으로 맞춘다(링크면 대상을 따라간다 — `chmod` 와 같다).
pub fn set_dir_private(dir: &Path) -> io::Result<()> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// 폴더(0700)와 **이미 있는 하위 파일(0600)·폴더(0700) 전부**의 권한을 다시 건다(옛 설치를 고칠 때). 링크는 따라가지
/// 않고 건너뛴다(그 너머는 이 폴더 밖이다). Windows 쪽은 같은 이름으로 DACL 을 다시 건다.
pub fn set_tree_private(dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(io::Error::other("not a directory"));
    }
    set_dir_private(dir)?;
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let ft = ent.file_type()?;
        let p = ent.path();
        if ft.is_symlink() {
            continue;
        } else if ft.is_dir() {
            set_tree_private(&p)?;
        } else {
            // 실행 비트가 있던 파일은 0700 으로 — 실행 파일이 섞인 트리에서 실행 비트를 지우지 않는다.
            let mode = if ent.metadata()?.permissions().mode() & 0o111 != 0 {
                0o700
            } else {
                0o600
            };
            fs::set_permissions(&p, fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// `mkdir -p`(0700) 뒤, 그 자리가 링크 아닌 폴더이고 그룹·남에게 닫혀 있고 내 것인지 본다. 아니면 쓰지 않게 오류.
/// 이미 있던 폴더는 mode 가 먹지 않으므로 이 확인이 본체다.
pub fn ensure_owned_private_dir(dir: &Path) -> io::Result<()> {
    create_dir_all_private(dir)?;
    check_owned_private_dir(dir)
}

/// 만들지 않고 본다 — 그 자리가 링크 아닌 폴더이고 그룹·남에게 닫혀 있고 내 것인지. 없으면 `NotFound`.
pub fn check_owned_private_dir(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other("not a directory"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other("group/other access"));
    }
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("not owned by this user"));
    }
    Ok(())
}

/// 폴더 `from` 을 `to` 로 옮긴다. `to` 에 무엇이든(빈 폴더·링크도) 있으면 덮지 않고 실패한다. 파일 시스템이 이 옮기기를
/// 모르면(NFS) 자리를 먼저 만들고 옮긴다([`rename_claimed`]).
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    /// 파일 시스템이 덮지 않는 옮기기를 모를 때의 답.
    const UNSUPPORTED: i32 = if cfg!(target_os = "macos") {
        libc::ENOTSUP
    } else {
        libc::EINVAL
    };
    match rename_noreplace(from, to) {
        Err(e) if e.raw_os_error() == Some(UNSUPPORTED) => rename_claimed(from, to, || ()),
        r => r,
    }
}

/// 빈 폴더를 `to` 에 새로 만들고(무엇이 있으면 실패한다) 그 위로 옮긴다. 그 사이 `to` 가 링크·파일·찬 폴더로 바뀌면 옮기기가
/// 실패한다. 실패하면 만든 빈 폴더만 지운다. `between` 은 시험이 그 사이에 끼어드는 자리다.
fn rename_claimed(from: &Path, to: &Path, between: impl FnOnce()) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(to)?;
    between();
    fs::rename(from, to).inspect_err(|_| {
        let _ = fs::remove_dir(to);
    })
}

/// 덮지 않는 옮기기 하나. 이것을 모르는 파일 시스템에서는 실패한다.
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
    let (from, to) = (c(from)?, c(to)?);
    // SAFETY: 둘 다 NUL 로 끝나는 살아 있는 경로다.
    #[cfg(target_os = "linux")]
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    // SAFETY: 위와 같다.
    #[cfg(target_os = "macos")]
    let r = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("hk-os-privfs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// 자리를 먼저 만드는 옮기기도, 전부터 있던 것과 그 사이에 생긴 것을 덮지 않는다.
    #[test]
    fn claiming_the_place_never_replaces() {
        let root = std::env::temp_dir().join(format!("hk-claim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        let (from, to, none) = (root.join("from"), root.join("to"), root.join("none"));
        fs::create_dir(&from).unwrap();
        fs::write(from.join("a"), "new").unwrap();

        let put = |kind: &str| match kind {
            "file" => fs::write(&to, "mine").unwrap(),
            "empty" => fs::create_dir(&to).unwrap(),
            "full" => {
                fs::create_dir(&to).unwrap();
                fs::write(to.join("b"), "mine").unwrap();
            }
            "link" => std::os::unix::fs::symlink(&from, &to).unwrap(),
            _ => std::os::unix::fs::symlink(&none, &to).unwrap(),
        };
        let intact = |kind: &str| {
            assert_eq!(fs::read_to_string(from.join("a")).unwrap(), "new", "{kind}");
            assert!(!none.exists());
            match kind {
                "file" => assert_eq!(fs::read_to_string(&to).unwrap(), "mine"),
                "empty" => assert_eq!(fs::read_dir(&to).unwrap().count(), 0),
                "full" => assert_eq!(fs::read_to_string(to.join("b")).unwrap(), "mine"),
                "link" => assert_eq!(fs::read_link(&to).unwrap(), from),
                _ => assert_eq!(fs::read_link(&to).unwrap(), none),
            }
        };
        let clear = || {
            if fs::symlink_metadata(&to).unwrap().is_dir() {
                fs::remove_dir_all(&to).unwrap();
            } else {
                fs::remove_file(&to).unwrap();
            }
        };
        for kind in ["file", "empty", "full", "link", "dangling"] {
            put(kind);
            assert!(rename_claimed(&from, &to, || ()).is_err(), "{kind}");
            intact(kind);
            clear();
        }
        for kind in ["file", "full", "link", "dangling"] {
            let swap = || {
                fs::remove_dir(&to).unwrap();
                put(kind);
            };
            assert!(rename_claimed(&from, &to, swap).is_err(), "{kind}");
            intact(kind);
            clear();
        }

        // 옮길 것이 없으면 만든 자리도 남기지 않는다.
        assert!(rename_claimed(&none, &to, || ()).is_err());
        assert!(!to.exists());

        rename_claimed(&from, &to, || ()).unwrap();
        assert_eq!(fs::read_to_string(to.join("a")).unwrap(), "new");
        assert!(!from.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn write_via_tmp_makes_0600_and_replaces_link_not_target() {
        let d = tmpdir("tmp");
        let target = d.join("target");
        fs::write(&target, "keep").unwrap();
        let path = d.join("f");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        write_via_tmp(&d.join("f.tmp"), &path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        let m = fs::symlink_metadata(&path).unwrap();
        assert!(m.is_file());
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        assert!(!d.join("f.tmp").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn write_via_tmp_refuses_linked_tmp_and_cleans_up() {
        let d = tmpdir("tmplink");
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("t")).unwrap();
        assert!(write_via_tmp(&d.join("t"), &d.join("f"), b"x").is_err());
        assert!(fs::symlink_metadata(d.join("t")).is_err());
        assert!(!d.join("nowhere").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn ensure_owned_private_dir_refuses_open_mode_and_links() {
        let d = tmpdir("own");
        let ok = d.join("a/b");
        ensure_owned_private_dir(&ok).unwrap();
        assert_eq!(
            fs::metadata(&ok).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let open = d.join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_owned_private_dir(&open).is_err());
        std::os::unix::fs::symlink(&ok, d.join("ln")).unwrap();
        assert!(ensure_owned_private_dir(&d.join("ln")).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn create_new_private_is_0600_and_refuses_existing() {
        let d = tmpdir("cnew");
        let p = d.join("f");
        drop(create_new_private(&p).unwrap());
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(create_new_private(&p).is_err());
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("ln")).unwrap();
        assert!(create_new_private_nofollow(&d.join("ln")).is_err());
        assert!(!d.join("nowhere").exists());
        let f = create_new_private_nofollow(&d.join("g")).unwrap();
        fs::set_permissions(d.join("g"), fs::Permissions::from_mode(0o644)).unwrap();
        set_file_private(&f).unwrap();
        assert_eq!(
            fs::metadata(d.join("g")).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn set_tree_private_fixes_existing_children_and_skips_links() {
        let d = tmpdir("tree");
        let sub = d.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("f"), "x").unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(sub.join("f"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(sub.join("bin"), "#!/bin/sh").unwrap();
        fs::set_permissions(sub.join("bin"), fs::Permissions::from_mode(0o755)).unwrap();
        let outside = d.join("outside");
        fs::write(&outside, "y").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&outside, sub.join("ln")).unwrap();
        set_tree_private(&sub).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&sub), 0o700);
        assert_eq!(mode(&sub.join("f")), 0o600);
        assert_eq!(mode(&sub.join("bin")), 0o700);
        assert_eq!(mode(&outside), 0o644);
        assert!(set_tree_private(&sub.join("ln")).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn append_and_read_nofollow_refuse_links_and_append_is_0600() {
        let d = tmpdir("app");
        let p = d.join("log");
        open_append_private_nofollow(&p)
            .unwrap()
            .write_all(b"a")
            .unwrap();
        open_append_private_nofollow(&p)
            .unwrap()
            .write_all(b"b")
            .unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut open_read_nofollow(&p).unwrap(), &mut s).unwrap();
        assert_eq!(s, "ab");
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::os::unix::fs::symlink(&p, d.join("ln")).unwrap();
        assert!(open_append_private_nofollow(&d.join("ln")).is_err());
        assert!(open_read_nofollow(&d.join("ln")).is_err());
        assert!(open_read_nofollow(&d).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn open_read_owned_private_refuses_open_mode_links_and_dirs() {
        let d = tmpdir("ownread");
        assert_eq!(
            open_read_owned_private(&d.join("none")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let p = d.join("tok");
        write_via_tmp(&d.join("tok.tmp"), &p, b"t").unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut open_read_owned_private(&p).unwrap(), &mut s).unwrap();
        assert_eq!(s, "t");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(open_read_owned_private(&p).is_err());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&p, d.join("ln")).unwrap();
        assert!(open_read_owned_private(&d.join("ln")).is_err());
        assert!(open_read_owned_private(&d).is_err());
        assert_eq!(
            check_owned_private_dir(&d.join("nodir"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        check_owned_private_dir(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(check_owned_private_dir(&d).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn create_dir_private_is_0700_and_refuses_existing() {
        let d = tmpdir("mk1");
        let p = d.join("s");
        create_dir_private(&p).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            create_dir_private(&p).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn write_truncate_new_file_is_0600() {
        let d = tmpdir("trunc");
        let p = d.join("f");
        write_truncate(&p, b"one").unwrap();
        write_truncate(&p, b"2").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "2");
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&d).unwrap();
    }
}
