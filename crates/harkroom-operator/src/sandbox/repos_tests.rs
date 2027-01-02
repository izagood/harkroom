//! 받아 둔 저장소가 상자에서 어떻게 보이나.
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use super::client;
use super::guard::Pin;
use super::plan::PlanError;
use super::repos::pins;
use super::run::{self, What};
use super::tests::{GOOD, Room, help_all, room};

fn git(at: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(at)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn names(r: &[&str]) -> Vec<String> {
    r.iter().map(|s| s.to_string()).collect()
}

/// `acme/web` 과 `acme/other` 가 있는 폴더.
fn stores(r: &Room) -> std::path::PathBuf {
    let dir = r.root.join("repos");
    let src = r.root.join("src");
    std::fs::create_dir_all(dir.join("acme")).unwrap();
    std::fs::create_dir(&src).unwrap();
    git(&src, &["init", "-q", "-b", "trunk"]);
    std::fs::write(src.join("a.txt"), "one\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "one"]);
    for n in ["web", "other"] {
        let to = dir.join(format!("acme/{n}.git"));
        git(&src, &["clone", "-q", "--bare", ".", to.to_str().unwrap()]);
    }
    dir
}

fn sh(r: &Room, more: Vec<Pin>, c: &str) -> (i32, String) {
    use std::io::Read;
    let what = format!("{{ {c}\n}} 2>&1");
    let mut b =
        run::start_with(&r.plan(), &r.place(), &r.ws, What::Shell(&what), &[], more).unwrap();
    drop(b.child.stderr.take());
    let mut text = String::new();
    let mut out = b.child.stdout.take().unwrap();
    out.read_to_string(&mut text).unwrap();
    (b.wait().unwrap(), text)
}

#[test]
fn an_allowed_repo_is_read_only_and_the_rest_is_not_there() {
    let Some(r) = room() else { return };
    let dir = stores(&r);
    let web = || pins(Some(&dir), &names(&["acme/web"])).unwrap();
    let (code, text) = sh(
        &r,
        web(),
        "ls /repos /repos/acme; ls /repos/acme/other.git 2>/dev/null",
    );
    assert_eq!(
        text.lines().take(4).collect::<Vec<_>>(),
        ["/repos:", "acme", "", "/repos/acme:"]
    );
    assert!(
        text.contains("web.git") && !text.contains("other"),
        "{text}"
    );
    assert_ne!(code, 0);
    let (code, text) = sh(
        &r,
        web(),
        "git clone -q /repos/acme/web.git got && cat got/a.txt && cd got && git fetch -q origin trunk",
    );
    assert_eq!((code, text.as_str()), (0, "one\n"));
    for c in [
        "touch /repos/acme/web.git/x",
        "echo x >>/repos/acme/web.git/config",
        "rm -rf /repos/acme/web.git/objects",
        "mkdir /repos/acme/y",
        "git -C /repos/acme/web.git branch new trunk",
    ] {
        assert_ne!(sh(&r, web(), c).0, 0, "{c}");
    }
    assert!(!dir.join("acme/web.git/x").exists());
    assert!(dir.join("acme/web.git/objects").exists());
    assert_ne!(
        sh(&r, Vec::new(), "ls /repos").0,
        0,
        "허락이 없으면 자리도 없다"
    );
}

/// 작업 폴더의 저장소가 어떻게 생겼든 옮기는 일은 상자 안에서만 일어난다.
#[test]
fn a_workspace_repo_cannot_send_the_objects_outside() {
    let Some(r) = room() else { return };
    let dir = stores(&r);
    let out = r.home.join("out");
    std::fs::create_dir(&out).unwrap();
    git(&r.ws, &["init", "-q"]);
    std::fs::remove_dir_all(r.ws.join(".git/objects/pack")).unwrap();
    symlink(&out, r.ws.join(".git/objects/pack")).unwrap();
    let more = pins(Some(&dir), &names(&["acme/web"])).unwrap();
    // 객체 수와 상관없이 묶음으로 쓰게 한다.
    sh(
        &r,
        more,
        "git -c fetch.unpackLimit=1 fetch -q /repos/acme/web.git trunk",
    );
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
}

#[test]
fn what_cannot_be_opened_stops_the_command() {
    let Some(r) = room() else { return };
    let dir = stores(&r);
    symlink(dir.join("acme/web.git"), dir.join("acme/link.git")).unwrap();
    for bad in [
        "acme/none",
        "acme/link",
        "acme/..",
        "../acme/web",
        "Acme/web",
    ] {
        let got = pins(Some(&dir), &names(&[bad])).err();
        assert_eq!(got, Some(PlanError::Repo), "{bad}");
    }
    assert_eq!(
        pins(None, &names(&["acme/web"])).err(),
        Some(PlanError::Repo)
    );
    assert!(pins(None, &[]).unwrap().is_empty());
}

#[test]
fn the_helper_shows_what_the_job_names() {
    for (names, want) in [
        (&["acme/web"][..], (0, "web.git\n")),
        (&["acme/none"][..], (client::FAILED, "")),
    ] {
        let Some(r) = room() else { return };
        let dir = stores(&r);
        let h = help_all(&r, "ls /repos/acme", None, Some((&dir, names)));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = client::run(GOOD, &h.socket, &mut out, &mut err);
        assert_eq!((code, String::from_utf8_lossy(&out).as_ref()), want);
        h.input.shutdown(std::net::Shutdown::Both).unwrap();
        h.done.join().unwrap().unwrap();
    }
}
