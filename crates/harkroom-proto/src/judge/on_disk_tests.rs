//! 물음의 경로가 디스크의 실제 위치로 풀리는지 본다([`Ask::on_disk`]).
use super::*;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

/// 시험마다 따로 쓰는 폴더. 끝나면 지운다.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("judge-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("turn/sub")).unwrap();
        fs::create_dir_all(dir.join("out")).unwrap();
        fs::write(dir.join("turn/file"), "").unwrap();
        fs::write(dir.join("out/file"), "").unwrap();
        // 임시 폴더 자체가 링크 아래일 수 있다(맥의 `/var`).
        Self(dir.canonicalize().unwrap())
    }

    fn at(&self, path: &str) -> String {
        self.0.join(path).to_str().unwrap().to_owned()
    }

    fn ask(&self, act: Act) -> Ask {
        Ask {
            act,
            place: self.at("turn"),
            turn_dir: self.at("turn"),
            lane: Lane {
                harness: "h".into(),
                credential: Credential::ApiKey,
                mode: Mode::Auto,
            },
            can: Can {
                backstop: Backstop::Box,
                wait_secs: 0,
                rewrite: true,
            },
        }
    }

    fn write(&self, path: &str) -> Result<String, NotResolved> {
        let paths = vec![path.to_owned()];
        self.ask(Act::Write { paths })
            .on_disk()
            .map(|ask| match ask.act {
                Act::Write { paths } => paths[0].clone(),
                other => panic!("{other:?}"),
            })
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn paths_become_the_real_place() {
    let d = Dir::new("real");
    symlink(d.at("out"), d.at("turn/door")).unwrap();
    symlink(d.at("turn/sub"), d.at("turn/near")).unwrap();
    for (path, want) in [
        ("file", "turn/file"),
        ("sub/../file", "turn/file"),
        ("new", "turn/new"),
        ("new/", "turn/new"),
        ("./new/.", "turn/new"),
        ("new/deep/er", "turn/new/deep/er"),
        ("near/new", "turn/sub/new"),
        ("door/file", "out/file"),
        ("door/new", "out/new"),
        ("door/new/deep", "out/new/deep"),
        ("door/../turn/new", "turn/new"),
    ] {
        assert_eq!(d.write(path), Ok(d.at(want)), "{path}");
        assert_eq!(d.write(&d.at(&format!("turn/{path}"))), Ok(d.at(want)));
    }
}

#[test]
fn what_cannot_be_resolved_makes_no_question() {
    let d = Dir::new("none");
    symlink(d.at("out/later"), d.at("turn/later")).unwrap();
    symlink(d.at("turn/loop"), d.at("turn/loop")).unwrap();
    for path in [
        "", "later", "later/", "later/.", "later//", "later/x", "loop", "loop/", "file/x",
        "new/../x",
    ] {
        assert_eq!(d.write(path), Err(NotResolved), "{path}");
    }
    for change in [
        (|a| a.place = "turn".into()) as fn(&mut Ask),
        |a| a.turn_dir = "turn".into(),
        |a| a.turn_dir = String::new(),
    ] {
        let mut ask = d.ask(Act::Read { paths: vec![] });
        change(&mut ask);
        assert_eq!(ask.on_disk(), Err(NotResolved));
    }
    for end in ["", "/", "/."] {
        let mut ask = d.ask(Act::Read { paths: vec![] });
        ask.turn_dir = d.at("turn/later") + end;
        assert_eq!(ask.on_disk(), Err(NotResolved), "{end}");
    }
}

#[test]
fn an_allow_reaches_by_the_real_place() {
    let d = Dir::new("reach");
    symlink(d.at("out"), d.at("turn/door")).unwrap();
    symlink(d.at("turn"), d.at("alias")).unwrap();
    let covers = |line, act| {
        let mut ask = d.ask(act);
        // 작업 폴더를 링크로 적어도 같은 답이다.
        ask.turn_dir = d.at("alias");
        let ask = ask.on_disk().unwrap();
        Allow::policy(line, &ask).covers(&ask)
    };
    let one = |p: &str| vec![d.at(p)];
    for (path, want) in [
        ("turn/file", true),
        ("turn/new", true),
        ("alias/new", true),
        ("turn/door/file", false),
        ("turn/door/new", false),
    ] {
        let paths = one(path);
        assert_eq!(covers(PolicyLine::TurnDirWrite, Act::Write { paths }), want);
        let paths = one(path);
        assert_eq!(covers(PolicyLine::TurnDirRead, Act::Read { paths }), want);
    }
    for (root, want) in [("turn/sub", true), ("turn/door", false)] {
        let root = d.at(root);
        assert_eq!(covers(PolicyLine::TurnDirRead, Act::Search { root }), want);
    }
}
