use super::*;
use crate::local_merge::ExecResult;
use crate::turn_gh_read::{Call, Done, real_gh};
use base64::Engine;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};

const AGENT: &str = "11111111-2222-4333-8444-555555555555";
// 시험용 가짜 값이다.
const TOKEN: &str = "tok-fake-fetcher";

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `TOKEN` 을 낸 요청에만 답하는 git 서버. `/old/` 는 `/acme/` 로 넘긴다.
fn serve(repos: PathBuf, seen: Arc<Mutex<Vec<String>>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (repos, seen) = (repos.clone(), seen.clone());
            std::thread::spawn(move || answer(s, &repos, &seen));
        }
    });
    host
}

fn answer(mut s: TcpStream, repos: &Path, seen: &Mutex<Vec<String>>) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let mut heads = HashMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            heads.insert(k.to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let get = |k: &str| heads.get(k).cloned().unwrap_or_default();
    let mut body = Vec::new();
    if get("transfer-encoding") == "chunked" {
        loop {
            let mut n = String::new();
            r.read_line(&mut n).unwrap();
            let n = usize::from_str_radix(n.trim(), 16).unwrap();
            let mut b = vec![0; n + 2];
            r.read_exact(&mut b).unwrap();
            if n == 0 {
                break;
            }
            body.extend_from_slice(&b[..n]);
        }
    } else {
        body = vec![0; get("content-length").parse().unwrap_or(0)];
        r.read_exact(&mut body).unwrap();
    }
    let mut it = line.split(' ');
    let (method, url) = (it.next().unwrap(), it.next().unwrap());
    seen.lock().unwrap().push(format!("{method} {url}"));
    let mut say = |head: &str| {
        let _ = write!(
            s,
            "HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    };
    let pass = base64::engine::general_purpose::STANDARD.encode(format!("reader:{TOKEN}"));
    if get("authorization") != format!("Basic {pass}") {
        return say("401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"");
    }
    if let Some(rest) = url.strip_prefix("/old/") {
        return say(&format!("301 Moved Permanently\r\nLocation: /acme/{rest}"));
    }
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut cgi = Command::new("git")
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", repos)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", method)
        .env("CONTENT_TYPE", get("content-type"))
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("HTTP_CONTENT_ENCODING", get("content-encoding"))
        .env("GIT_PROTOCOL", get("git-protocol"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut to = cgi.stdin.take().unwrap();
    let feed = std::thread::spawn(move || drop(to.write_all(&body)));
    let mut out = Vec::new();
    cgi.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    let _ = (feed.join(), cgi.wait());
    let status = if out.starts_with(b"Status: 404") {
        "404 Not Found"
    } else {
        "200 OK"
    };
    let _ = write!(s, "HTTP/1.1 {status}\r\nConnection: close\r\n");
    let _ = s.write_all(&out);
}

struct Bench {
    dir: Dir,
    f: TurnRepoFetch,
    logs: Mutex<Vec<String>>,
    asked: Mutex<Vec<Value>>,
    /// 서버가 허락하는 저장소.
    open: Mutex<BTreeSet<String>>,
    seen: Arc<Mutex<Vec<String>>>,
}

fn git(at: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(at)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn bench_with(limits: Limits) -> Bench {
    let id = crate::runners::new_incarnation_id().unwrap();
    let dir = Dir(std::env::temp_dir().join(format!("repo-fetch-{id}")));
    let web = dir.0.join("from/acme/web.git");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::create_dir_all(dir.0.join("stores")).unwrap();
    git(&web, &["init", "-q", "-b", "trunk", "."]);
    std::fs::write(web.join("a.txt"), "one\n").unwrap();
    git(&web, &["add", "."]);
    git(&web, &["commit", "-qm", "one"]);
    git(&web, &["branch", "side"]);
    git(&web, &["tag", "v1"]);
    let seen = Arc::default();
    let host = serve(dir.0.join("from"), Arc::clone(&seen));
    let tokens = GhTokens {
        exec: Arc::new(|_, _, _| ExecResult {
            code: 0,
            stdout: TOKEN.into(),
            stderr: String::new(),
        }),
        gh_path: "gh".into(),
        home: "/h".into(),
        gh_user_for: Arc::new(|_| Some(("reader".into(), "acme/*".into()))),
    };
    // `acme/renamed` 만 이름이 바뀌었다. git 서버는 그래도 내준다.
    let gh: RunGh = Arc::new(|c: &Call<'_>| {
        assert!(!c.args.join(" ").contains(TOKEN));
        let repo = c.args[2].strip_prefix("repos/").unwrap();
        let now = repo.replace("acme/renamed", "elsewhere/web");
        Done {
            code: Some(0),
            out: json!({ "full_name": now }).to_string().into(),
            ..Done::default()
        }
    });
    let at = dir.0.join("stores");
    let mut f = TurnRepoFetch::new(tokens, gh, "git".into(), &at, limits).unwrap();
    f.from = ("http", host);
    let names = [
        "acme/web",
        "old/web",
        "acme/none",
        "acme/lib",
        "acme/renamed",
    ];
    Bench {
        dir,
        f,
        logs: Mutex::default(),
        asked: Mutex::default(),
        open: Mutex::new(names.map(String::from).into()),
        seen,
    }
}

fn bench() -> Bench {
    bench_with(Limits::default())
}

fn lease(id: &str) -> TurnLease {
    TurnLease {
        lease_id: id.into(),
        token: "lt".into(),
        agent_id: AGENT.into(),
    }
}

impl Bench {
    fn post(&self, body: &str) -> Result<(u16, String), String> {
        let v: Value = serde_json::from_str(body).unwrap();
        let repo = v["repo"].as_str().unwrap().to_string();
        self.asked.lock().unwrap().push(v);
        Ok(if self.open.lock().unwrap().contains(&repo) {
            (200, json!({"allowed": true, "repo": repo}).to_string())
        } else {
            (403, json!({"error": {"code": "not_granted"}}).to_string())
        })
    }
    fn go(&self, args: Value) -> Result<Value, String> {
        let r = self.f.handle(
            AGENT,
            &args,
            Some(&lease("l1")),
            &|_, b| self.post(&b),
            &|l| self.logs.lock().unwrap().push(l.into()),
        );
        {
            let (Ok(v) | Err(v)) = &r;
            assert!(!v.to_string().contains(TOKEN));
        }
        r.map_err(|v| v["error"]["code"].as_str().unwrap().to_string())
    }
    fn shown(&self, id: &str) -> Vec<String> {
        self.f
            .for_box(AGENT, Some(&lease(id)), &|_, b| self.post(&b))
    }
    fn from(&self) -> PathBuf {
        self.dir.0.join("from/acme/web.git")
    }
    fn mine(&self) -> PathBuf {
        self.f.dir_of(AGENT).unwrap()
    }
    fn store(&self) -> PathBuf {
        store_in(&self.mine(), "acme/web")
    }
    fn commit(&self, name: &str, body: &[u8]) -> String {
        std::fs::write(self.from().join(name), body).unwrap();
        git(&self.from(), &["add", "."]);
        git(&self.from(), &["commit", "-qm", name]);
        git(&self.from(), &["rev-parse", "HEAD"])
    }
}

#[test]
fn a_repo_that_needs_a_token_is_fetched_whole_and_again() {
    let b = bench();
    let got = b.go(json!({"repo": "Acme/Web"})).unwrap();
    assert_eq!(
        got,
        json!({"repo": "acme/web", "path": "/repos/acme/web.git", "default": "trunk"})
    );
    assert_eq!(
        b.asked.lock().unwrap()[0],
        json!({"leaseId": "l1", "token": "lt", "repo": "acme/web", "read": "repo.fetch"})
    );
    let s = b.store();
    assert_eq!(
        git(&s, &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/side\nrefs/heads/trunk\nrefs/tags/v1"
    );
    assert!(!s.join("shallow").exists());
    assert_eq!(
        std::fs::metadata(b.mine()).unwrap().permissions().mode() & 0o777,
        0o700
    );

    let head = b.commit("b.txt", b"two\n");
    git(&b.from(), &["branch", "-D", "side"]);
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&s, &["for-each-ref", "refs/heads/side"]), "");

    let to = b.dir.0.join("clone");
    git(&b.dir.0, &["clone", "-q", s.to_str().unwrap(), "clone"]);
    assert_eq!(std::fs::read_to_string(to.join("b.txt")).unwrap(), "two\n");
}

#[test]
fn the_token_stays_out_of_files_and_logs() {
    let b = bench();
    b.go(json!({"repo": "acme/web"})).unwrap();
    for bad in ["acme/none", "old/web"] {
        b.go(json!({"repo": bad})).unwrap_err();
    }
    each_file(&b.dir.0.join("stores"), &mut |p, _| {
        let has = std::fs::read(p)
            .unwrap()
            .windows(TOKEN.len())
            .any(|w| w == TOKEN.as_bytes());
        assert!(!has, "{p:?}");
    });
    let logs = b.logs.lock().unwrap().join("\n");
    assert!(!logs.contains(TOKEN));
    assert!(logs.starts_with(&format!("repo.fetch: acme/web ok agent={AGENT}")));
    assert!(!b.f.net_args().join(" ").contains(TOKEN));
}

#[test]
fn only_plain_names_are_taken() {
    let b = bench();
    for bad in [
        json!({}),
        json!({"repo": "acme"}),
        json!({"repo": "acme/.."}),
        json!({"repo": "acme/."}),
        json!({"repo": "acme/web.git"}),
        json!({"repo": "../web"}),
        json!({"repo": "https://github.com/acme/web"}),
        json!({"repo": "acme/web", "branch": "--upload-pack=x"}),
        json!({"repo": "acme/web", "branch": "a:b"}),
        json!({"repo": "acme/web", "branch": ""}),
        json!({"repo": "acme/web", "branch": null}),
        json!({"repo": "acme/web", "url": "x"}),
    ] {
        assert_eq!(b.go(bad.clone()).unwrap_err(), "bad_request", "{bad}");
    }
    assert!(b.asked.lock().unwrap().is_empty());
    assert!(b.f.dir_of("../x").is_none());
}

#[test]
fn without_permission_git_is_not_run() {
    let b = bench();
    assert_eq!(
        b.go(json!({"repo": "other/web"})).unwrap_err(),
        "not_granted"
    );
    let r = b.f.handle(
        AGENT,
        &json!({"repo": "acme/web"}),
        None,
        &|_, _| panic!("묻지 않는다"),
        &|_| {},
    );
    assert_eq!(r.unwrap_err()["error"]["code"], "no_lease");
    let other = |_: &str, _: String| {
        Ok((
            200,
            json!({"allowed": true, "repo": "acme/lib"}).to_string(),
        ))
    };
    let r = b.f.handle(
        AGENT,
        &json!({"repo": "acme/web"}),
        Some(&lease("l1")),
        &other,
        &|_| {},
    );
    assert_eq!(r.unwrap_err()["error"]["code"], "unavailable");
    assert!(b.seen.lock().unwrap().is_empty());
}

#[test]
fn another_address_is_not_followed() {
    let b = bench();
    assert_eq!(b.go(json!({"repo": "old/web"})).unwrap_err(), "moved");
    assert!(b.seen.lock().unwrap().iter().all(|u| !u.contains("/acme/")));
    assert_eq!(b.go(json!({"repo": "acme/none"})).unwrap_err(), "not_found");
}

#[test]
fn a_renamed_repo_is_not_fetched_by_its_old_name() {
    let b = bench();
    git(
        &b.dir.0.join("from/acme"),
        &["clone", "-q", "web.git", "renamed.git"],
    );
    assert_eq!(b.go(json!({"repo": "acme/renamed"})).unwrap_err(), "moved");
    assert!(b.seen.lock().unwrap().is_empty());
}

#[test]
fn one_branch_can_be_asked_for() {
    let b = bench();
    b.go(json!({"repo": "acme/web", "branch": "side"})).unwrap();
    let refs = || git(&b.store(), &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs(), "refs/heads/side");
    assert_eq!(
        b.go(json!({"repo": "acme/web", "branch": "nope"}))
            .unwrap_err(),
        "no_branch"
    );
    // 이름이 폴더로 바뀌어도 받는다.
    git(&b.from(), &["branch", "-D", "side"]);
    git(&b.from(), &["branch", "side/two"]);
    b.go(json!({"repo": "acme/web", "branch": "side/two"}))
        .unwrap();
    assert!(refs().contains("refs/heads/side/two"));
}

#[test]
fn a_repo_over_the_size_limit_leaves_nothing() {
    let b = bench_with(Limits {
        bytes: 3_000_000,
        ..Limits::default()
    });
    b.go(json!({"repo": "acme/web"})).unwrap();
    let before = git(&b.store(), &["rev-parse", "HEAD"]);
    let mut big = vec![0u8; 9_000_000];
    harkroom_os::rand::fill(&mut big).unwrap();
    b.commit("big", &big);
    assert_eq!(b.go(json!({"repo": "acme/web"})).unwrap_err(), "too_large");
    assert!(size_of(&b.store()) < 3_000_000);
    assert_eq!(git(&b.store(), &["rev-parse", "HEAD"]), before);

    std::fs::remove_dir_all(b.store()).unwrap();
    assert_eq!(b.go(json!({"repo": "acme/web"})).unwrap_err(), "too_large");
    assert!(!b.store().exists());
    assert_eq!(size_of(&b.mine()), 0);
}

#[test]
fn a_fetch_over_its_time_is_ended() {
    let b = bench_with(Limits {
        time: Duration::ZERO,
        ..Limits::default()
    });
    assert_eq!(b.go(json!({"repo": "acme/web"})).unwrap_err(), "timed_out");
    assert!(!b.store().exists());
}

#[test]
fn broken_objects_are_refused() {
    let b = bench();
    let from = b.from();
    let tree = git(&from, &["rev-parse", "HEAD^{tree}"]);
    let raw = b.dir.0.join("raw");
    // 시각이 없는 커밋.
    std::fs::write(
        &raw,
        format!("tree {tree}\nauthor a <a@b>\ncommitter a <a@b>\n\nx\n"),
    )
    .unwrap();
    let raw = raw.to_str().unwrap();
    let id = git(
        &from,
        &["hash-object", "-t", "commit", "-w", "--literally", raw],
    );
    std::fs::write(from.join(".git/refs/heads/bad"), format!("{id}\n")).unwrap();
    assert_eq!(
        b.go(json!({"repo": "acme/web"})).unwrap_err(),
        "bad_objects"
    );
    assert!(!b.store().exists());
}

#[test]
fn lfs_and_submodules_stay_as_they_are() {
    let b = bench();
    let from = b.from();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 9\n",
        "0".repeat(64)
    );
    std::fs::write(from.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    std::fs::write(from.join("x.bin"), &pointer).unwrap();
    let at = b.f.from.1.clone();
    std::fs::write(
        from.join(".gitmodules"),
        format!("[submodule \"lib\"]\n\tpath = lib\n\turl = http://{at}/acme/lib.git\n"),
    )
    .unwrap();
    let head = git(&from, &["rev-parse", "HEAD"]);
    git(
        &from,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},lib"),
        ],
    );
    b.commit("c.txt", b"c\n");
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert_eq!(
        git(&b.store(), &["cat-file", "blob", "HEAD:x.bin"]),
        pointer.trim()
    );
    let seen = b.seen.lock().unwrap();
    assert!(
        seen.iter()
            .all(|u| u.contains("/acme/web.git/") && !u.contains("lfs")),
        "{seen:?}"
    );
}

#[test]
fn what_an_ended_git_left_behind_does_not_block_the_next_fetch() {
    let b = bench();
    b.go(json!({"repo": "acme/web"})).unwrap();
    let s = b.store();
    for p in [
        "packed-refs.lock",
        "refs/heads/trunk.lock",
        "objects/pack/tmp_pack_x",
    ] {
        std::fs::create_dir_all(s.join(p).parent().unwrap()).unwrap();
        std::fs::write(s.join(p), "").unwrap();
    }
    // 저장소의 설정을 바꿔 둬도 다음 받기가 되돌린다.
    std::fs::write(s.join("config"), "[core]\n\tbare = false\n").unwrap();
    let head = b.commit("b.txt", b"two\n");
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), head);
    assert!(!s.join("objects/pack/tmp_pack_x").exists());
    assert!(
        std::fs::read_to_string(s.join("config"))
            .unwrap()
            .contains("bare = true")
    );
}

#[test]
fn a_store_that_is_a_link_is_not_written_through() {
    let b = bench();
    let out = b.dir.0.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::create_dir(b.mine()).unwrap();
    symlink(&out, b.mine().join("acme")).unwrap();
    assert_eq!(
        b.go(json!({"repo": "acme/web"})).unwrap_err(),
        "fetch_failed"
    );
    std::fs::remove_file(b.mine().join("acme")).unwrap();
    std::fs::create_dir(b.mine().join("acme")).unwrap();
    symlink(&out, b.store()).unwrap();
    assert_eq!(
        b.go(json!({"repo": "acme/web"})).unwrap_err(),
        "fetch_failed"
    );
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
}

#[test]
fn a_command_sees_only_what_this_turn_fetched_and_may_still_read() {
    let b = bench();
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert_eq!(b.shown("l1"), ["acme/web"]);
    assert!(b.shown("l2").is_empty(), "다른 턴");
    let mut other = lease("l1");
    other.agent_id = "other".into();
    let none = |_: &str, _: String| panic!("묻지 않는다");
    assert!(b.f.for_box(AGENT, Some(&other), &none).is_empty());
    assert!(b.f.for_box(AGENT, None, &none).is_empty());

    b.open.lock().unwrap().clear();
    assert!(b.shown("l1").is_empty(), "허락이 거둬졌다");
    b.open.lock().unwrap().insert("acme/web".into());
    assert_eq!(b.shown("l1"), ["acme/web"]);
    let down = |_: &str, _: String| Err("down".to_string());
    assert!(b.f.for_box(AGENT, Some(&lease("l1")), &down).is_empty());
    b.f.end("l1");
    assert!(b.shown("l1").is_empty(), "끝난 턴");
}

#[test]
fn a_store_with_many_packs_is_made_anew_and_old_ones_go() {
    let b = bench();
    b.go(json!({"repo": "acme/web"})).unwrap();
    let s = b.store();
    for i in 0..PACKS_MAX {
        std::fs::write(s.join(format!("objects/pack/x{i}.pack")), "").unwrap();
    }
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert_eq!(packs_in(&s), 1);
    let work = b.mine().join(WORK);
    let old: Vec<_> = std::fs::read_dir(&work)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(old.len(), 1, "읽던 것은 바로 지우지 않는다");

    let set = |p: &Path, age: Duration| {
        std::fs::File::open(p)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    };
    let lib = store_in(&b.mine(), "acme/lib");
    std::fs::create_dir(&lib).unwrap();
    std::fs::write(lib.join("config"), "").unwrap();
    set(&lib.join("config"), KEEP * 2);
    set(&old[0], KEEP_OLD * 2);
    b.go(json!({"repo": "acme/web"})).unwrap();
    assert!(!old[0].exists() && !lib.exists() && s.exists());
}

#[test]
fn fetches_are_capped() {
    let b = bench_with(Limits {
        at_once: 0,
        ..Limits::default()
    });
    assert_eq!(b.go(json!({"repo": "acme/web"})).unwrap_err(), "busy");
    let b = bench();
    let many = (0..PER_TURN).map(|i| format!("acme/r{i}")).collect();
    lock(&b.f.turns).insert("l1".into(), many);
    assert_eq!(
        b.go(json!({"repo": "acme/web"})).unwrap_err(),
        "too_many_repos"
    );
}

/// 실제 GitHub 에서 받는다. `HARKROOM_FETCH_REPO`(토큰이 있어야 읽는 것)·`HARKROOM_FETCH_MOVED`(이름이 바뀐 것)·
/// `HARKROOM_FETCH_LOGIN`(그 저장소를 읽는 `gh` 계정)을 준다.
#[test]
#[ignore = "인터넷과 gh 로그인이 있어야 한다"]
fn real_github() {
    let var = |k: &str| std::env::var(k).unwrap().to_lowercase();
    let (repo, moved) = (var("HARKROOM_FETCH_REPO"), var("HARKROOM_FETCH_MOVED"));
    let login = var("HARKROOM_FETCH_LOGIN");
    let id = crate::runners::new_incarnation_id().unwrap();
    let dir = Dir(std::env::temp_dir().join(format!("repo-fetch-{id}")));
    std::fs::create_dir(&dir.0).unwrap();
    let make = |login: String, bytes: u64| {
        let gh_path = "gh".to_string();
        let tokens = GhTokens {
            exec: crate::local_merge::default_exec(),
            gh_path: gh_path.clone(),
            home: std::env::var("HOME").unwrap(),
            gh_user_for: Arc::new(move |_| Some((login.clone(), "x/*".into()))),
        };
        let gh = real_gh(gh_path);
        let limits = Limits {
            bytes,
            ..Limits::default()
        };
        TurnRepoFetch::new(tokens, gh, "git".into(), &dir.0, limits).unwrap()
    };
    let yes = |_: &str, b: String| {
        let v: Value = serde_json::from_str(&b).unwrap();
        Ok((200, json!({"allowed": true, "repo": v["repo"]}).to_string()))
    };
    let go = |f: &TurnRepoFetch, repo: &str| {
        let at = Instant::now();
        let r = f.handle(
            AGENT,
            &json!({"repo": repo}),
            Some(&lease("l1")),
            &yes,
            &|_| {},
        );
        let code = match &r {
            Ok(_) => "ok".to_string(),
            Err(v) => v["error"]["code"].as_str().unwrap().to_string(),
        };
        eprintln!("{code} {:.1}s", at.elapsed().as_secs_f32());
        code
    };
    let f = make(login.clone(), Limits::default().bytes);
    assert_eq!(go(&f, &repo), "ok");
    eprintln!(
        "{} bytes",
        size_of(&store_in(&f.dir_of(AGENT).unwrap(), &repo))
    );
    assert_eq!(go(&f, &repo), "ok");
    assert_eq!(go(&f, &moved), "moved");
    std::fs::remove_dir_all(f.dir_of(AGENT).unwrap()).unwrap();
    assert_eq!(go(&make(login, 1_000_000), &repo), "too_large");
}
