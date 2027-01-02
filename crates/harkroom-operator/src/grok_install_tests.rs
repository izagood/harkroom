use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const BODY: &[u8] = b"fake grok";

fn sha(b: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, b)
        .as_ref()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

struct Root(PathBuf);
impl Root {
    fn new() -> Root {
        let p = std::env::temp_dir().join(format!(
            "hk-grok-install-{}",
            crate::endpoint::random_hex(8).unwrap()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Root(p)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build(body: &[u8]) -> Build {
    Build {
        url: "https://x.ai/cli/unified/agent-host-test".into(),
        sha256: Box::leak(sha(body).into_boxed_str()),
        bytes: body.len() as u64,
    }
}

/// `published` = 공식 `.sha256` 본문, `body` = 실제로 오는 파일, `version` = 받은 파일이 말하는 판.
fn installer(
    root: &Root,
    published: String,
    body: &'static [u8],
    version: &str,
) -> Arc<GrokInstall> {
    let version = version.to_string();
    GrokInstall::with(
        root.0.clone(),
        Some(build(BODY)),
        Box::new(move |url| {
            if url.ends_with(".sha256") {
                let text = published.clone().into_bytes();
                return Ok((Box::new(std::io::Cursor::new(text)), None));
            }
            Ok((Box::new(body), Some(body.len() as u64)))
        }),
        Box::new(move |_| Some(version.clone())),
        Box::new(|| None),
    )
}

fn files(g: &GrokInstall) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(g.bin_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[cfg(unix)]
#[test]
fn installs_only_into_the_harkroom_folder() {
    use std::os::unix::fs::PermissionsExt;
    let root = Root::new();
    let g = installer(
        &root,
        format!("{}  agent-host-test\n", sha(BODY)),
        BODY,
        "grok 2.0.31 (abc) [unified]",
    );
    assert_eq!(g.status()["state"], "missing");
    assert!(!g.ready());
    g.install().unwrap();
    assert_eq!(files(&g), ["grok"]);
    let exe = g.bin_dir().join("grok");
    assert_eq!(std::fs::read(&exe).unwrap(), BODY);
    assert_eq!(
        std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let top: Vec<_> = std::fs::read_dir(&root.0)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(top, [".harkroom-agent"], "전용 폴더 밖에는 쓰지 않는다");
    let s = g.status();
    assert_eq!(s["state"], "ready");
    assert_eq!(s["version"], "2.0.31");
    assert!(g.ready());
}

#[test]
fn a_wrong_hash_or_version_keeps_the_old_file_and_leaves_no_temp() {
    let root = Root::new();
    let good = sha(BODY);
    for (published, body, version, want) in [
        // 공식 .sha256 이 확인해 둔 값과 다르다.
        (sha(b"other"), BODY, "grok 2.0.31", InstallError::Checksum),
        (String::new(), BODY, "grok 2.0.31", InstallError::Checksum),
        // 온 파일이 다르다.
        (
            good.clone(),
            &b"tampered"[..],
            "grok 2.0.31",
            InstallError::Checksum,
        ),
        // 해시는 맞는데 다른 판이라고 한다.
        (good.clone(), BODY, "grok 1.9.0", InstallError::Run),
    ] {
        let g = installer(&root, published, body, version);
        harkroom_os::privfs::create_dir_all_private(&g.bin_dir()).unwrap();
        std::fs::write(g.bin_dir().join("grok"), "before").unwrap();
        assert_eq!(g.install(), Err(want));
        assert_eq!(files(&g), ["grok"], "{want:?}");
        assert_eq!(
            std::fs::read_to_string(g.bin_dir().join("grok")).unwrap(),
            "before"
        );
    }
}

#[test]
fn an_old_grok_on_path_is_reported_as_old_and_not_ready() {
    let root = Root::new();
    let bin = root.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("grok"), "old").unwrap();
    let path = bin.to_string_lossy().into_owned();
    let g = GrokInstall::with(
        root.0.clone(),
        Some(build(BODY)),
        Box::new(|_| Err(InstallError::Network)),
        Box::new(|p| {
            let own = p.to_string_lossy().contains(".harkroom-agent");
            Some(if own { "grok 2.0.31" } else { "grok 1.4.2" }.to_string())
        }),
        Box::new(move || Some(path.clone())),
    );
    let s = g.status();
    assert_eq!(
        (&s["state"], &s["version"]),
        (&json!("old"), &json!("1.4.2"))
    );
    assert!(!g.ready());
    assert_eq!(s["downloadBytes"], BODY.len() as u64);
    // 설치가 실패해도 있던 것이 「없다」로 바뀌지 않는다.
    assert_eq!(g.install(), Err(InstallError::Network));
    let s = g.status();
    assert_eq!(
        (&s["state"], &s["present"]),
        (&json!("failed"), &json!(true))
    );
    // 전용 폴더의 것이 PATH 의 옛 판보다 먼저다.
    harkroom_os::privfs::create_dir_all_private(&g.bin_dir()).unwrap();
    std::fs::write(g.bin_dir().join("grok"), "new").unwrap();
    assert!(g.ready());
}

#[test]
fn start_runs_once_and_reports_failure() {
    let root = Root::new();
    let opens = Arc::new(AtomicUsize::new(0));
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let gate_rx = Mutex::new(gate_rx);
    let seen = Arc::clone(&opens);
    let g = GrokInstall::with(
        root.0.clone(),
        Some(build(BODY)),
        Box::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            let _ = gate_rx.lock().unwrap().recv();
            Err(InstallError::Network)
        }),
        Box::new(|_| None),
        Box::new(|| None),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let tx2 = tx.clone();
    g.start(Box::new(move |ok| tx.send(ok).unwrap()));
    assert_eq!(g.status()["state"], "installing");
    g.start(Box::new(move |ok| tx2.send(ok).unwrap()));
    gate_tx.send(()).unwrap();
    assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    assert_eq!(
        opens.load(Ordering::SeqCst),
        1,
        "두 번 눌러도 한 번만 받는다"
    );
    let s = g.status();
    assert_eq!(
        (&s["state"], &s["error"]),
        (&json!("failed"), &json!("network"))
    );
    assert_eq!(s["present"], false);
}

#[test]
fn a_device_without_an_official_build_is_unsupported() {
    assert!(build_for("windows", "x86_64").is_none());
    let b = build_for("macos", "aarch64").unwrap();
    assert_eq!(
        b.url,
        "https://x.ai/cli/unified/agent-host-2.0.31-macos-aarch64"
    );
    assert_eq!(b.bytes, 359_693_392);
    let root = Root::new();
    let g = GrokInstall::with(
        root.0.clone(),
        None,
        Box::new(|_| panic!("받지 않는다")),
        Box::new(|_| None),
        Box::new(|| None),
    );
    assert_eq!(g.status()["supported"], false);
    assert_eq!(g.status()["canLogin"], cfg!(target_os = "macos"));
    assert_eq!(g.install(), Err(InstallError::Unsupported));
}

/// 공식 주소에서 진짜로 받는다(360MB) — 손으로 돌린다: `cargo test --lib real_download -- --ignored`.
#[test]
#[ignore]
fn real_download() {
    let root = Root::new();
    let g = GrokInstall::new(root.0.clone(), Box::new(|| None));
    g.install().unwrap();
    let s = g.status();
    assert_eq!(
        (&s["state"], &s["version"]),
        (&json!("ready"), &json!(GROK_VERSION))
    );
    println!("{s}");
}
