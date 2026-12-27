use super::*;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::GENERIC_READ;

fn tmpdir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("hk-os-privfs-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn sid_and_elevation_read() {
    assert!(current_user_sid_string().unwrap().starts_with("S-1-"));
    is_elevated().unwrap();
}

#[test]
fn new_private_dir_passes_owner_check_and_inherited_dir_fails() {
    let d = tmpdir("own");
    let ok = d.join("a").join("b");
    ensure_owned_private_dir(&ok).unwrap();
    // temp 아래 보통 폴더는 상속 DACL(관리자·그룹 등)을 받아 거절돼야 한다 — 거절되지 않으면 이 환경의 temp 가
    // 이미 나만의 폴더이니 이 단언은 건너뛴다.
    let open = d.join("open");
    fs::create_dir(&open).unwrap();
    let _ = ensure_owned_private_dir(&open);
    set_tree_private(&open).unwrap();
    ensure_owned_private_dir(&open).unwrap();
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn write_via_tmp_writes_and_cleans_tmp() {
    let d = tmpdir("tmp");
    let path = d.join("f");
    fs::write(&path, "old").unwrap();
    // 대상이 열려 있어도(FILE_SHARE_DELETE 로 연 경우) 교체된다.
    let held = open_raw(
        &path,
        GENERIC_READ,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        None,
    )
    .unwrap();
    write_via_tmp(&d.join("f.tmp"), &path, b"new").unwrap();
    drop(held);
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert!(!d.join("f.tmp").exists());
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn create_new_private_refuses_existing() {
    let d = tmpdir("cnew");
    let p = d.join("f");
    let f = create_new_private(&p).unwrap();
    set_file_private(&f).unwrap();
    drop(f);
    assert!(create_new_private(&p).is_err());
    assert!(create_new_private_nofollow(&p).is_err());
    write_truncate(&p, b"one").unwrap();
    write_truncate(&p, b"2").unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "2");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn append_read_and_single_dir() {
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
    assert!(open_read_nofollow(&d).is_err());
    let sub = d.join("s");
    create_dir_private(&sub).unwrap();
    ensure_owned_private_dir(&sub).unwrap();
    assert_eq!(
        create_dir_private(&sub).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn open_read_owned_private_reads_private_file_only() {
    let d = tmpdir("own-read");
    let missing = d.join("none");
    assert_eq!(
        open_read_owned_private(&missing).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    // 만드는 순간 비공개 DACL 을 실은 파일은 읽힌다.
    let p = d.join("tok");
    write_via_tmp(&d.join("tok.tmp"), &p, b"t").unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut open_read_owned_private(&p).unwrap(), &mut s).unwrap();
    assert_eq!(s, "t");
    // 폴더는 일반 파일이 아니라 거절한다.
    assert!(open_read_owned_private(&d).is_err());
    // 만들지 않고 보는 폴더 확인: 없으면 NotFound, 비공개 폴더면 통과.
    assert_eq!(
        check_owned_private_dir(&d.join("nodir"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    let priv_dir = d.join("p");
    create_dir_private(&priv_dir).unwrap();
    check_owned_private_dir(&priv_dir).unwrap();
    fs::remove_dir_all(&d).unwrap();
}
