use super::*;
use crate::workspace_cleanup::BlockReason;
use std::path::Path;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tmpdir() -> Tmp {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("hk-c5s-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

#[derive(Default)]
struct Fake {
    removed: Mutex<Vec<String>>,
}
impl CleanupPorts for Arc<Fake> {
    fn check(&self, _: &CleanupItem, _: &HashSet<String>) -> Option<BlockReason> {
        None
    }
    fn remove(&self, item: &CleanupItem) -> Result<(), String> {
        self.removed.lock().unwrap().push(item.path.clone());
        Ok(())
    }
    fn size(&self, _: &str) -> Option<f64> {
        None
    }
    fn remove_deps(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

const NOW: u64 = 1_800_000_000_000;

fn service(root: &Path) -> (WorkspaceCleanup, Arc<Fake>, Arc<CleanupOwners>) {
    service_with(root, Box::new(Vec::new))
}

/// 회차가 `agents` 를 묻는 자리에서 멈추는 서비스 — `started` 가 오면 회차가 잠금을 쥐고 도는 중이고,
/// `release` 로 보내야 끝난다. socket 시험도 쓴다.
pub(crate) fn blocking_sweep_service(
    root: &Path,
) -> (
    WorkspaceCleanup,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new((started_tx, release_rx));
    let (s, _, _) = service_with(
        root,
        Box::new(move || {
            let g = gate.lock().unwrap();
            let _ = g.0.send(());
            let _ = g.1.recv();
            Vec::new()
        }),
    );
    (s, started_rx, release_tx)
}

fn service_with(
    root: &Path,
    agents: AgentsFn,
) -> (WorkspaceCleanup, Arc<Fake>, Arc<CleanupOwners>) {
    let owners = Arc::new(CleanupOwners::new(
        root.join("owners.json"),
        Box::new(|| NOW),
        Box::new(|| true),
        None,
        Box::new(|_| {}),
    ));
    let fake = Arc::new(Fake::default());
    let deps = CleanupServiceDeps {
        ledger_path: root.join("ledger.json"),
        config: LocalAgents::new(root.to_str().unwrap(), "https://example.invalid"),
        owners: owners.clone(),
        agents,
        forward: Box::new(|_, _| unreachable!("묻지 않는다")),
        scan: Arc::new(ScanDeps {
            exec: Arc::new(|_: &str, _: &[String], _: &[(String, String)]| {
                crate::local_merge::ExecResult {
                    code: 1,
                    stdout: String::new(),
                    stderr: String::new(),
                }
            }),
            git_path: "/nonexistent".into(),
            gh_path: "/nonexistent".into(),
            gh_env: vec![],
            home: root.to_str().unwrap().into(),
            protected: vec![],
            boxed: || false,
        }),
        now: Box::new(|| NOW),
        log: Box::new(|_| {}),
    };
    (
        WorkspaceCleanup::new(deps, Box::new(fake.clone())),
        fake,
        owners,
    )
}

fn listed(path: &str, kind: CleanupKind) -> CleanupItem {
    CleanupItem {
        state: CleanupState::Listed,
        thread: Some(ThreadRef {
            channel_id: "11111111-1111-1111-1111-111111111111".into(),
            thread_root_id: "22222222-2222-2222-2222-222222222222".into(),
        }),
        listed_at: Some(iso_from_ms(NOW - 2 * DAY_MS)),
        delete_after: Some(iso_from_ms(NOW + 5 * DAY_MS)),
        ..CleanupItem::blank(path, kind)
    }
}

fn seed(root: &Path, items: Vec<CleanupItem>) {
    write_ledger(
        &root.join("ledger.json"),
        &CleanupLedger {
            items,
            ..CleanupLedger::default()
        },
    )
    .unwrap();
}

#[test]
fn settings_default_off_and_written_to_operator_json() {
    let t = tmpdir();
    let (s, _, _) = service(&t.0);
    assert_eq!(
        s.get()["settings"],
        json!({ "enabled": false, "graceDays": 7 })
    );
    let v = s
        .set_settings(&json!({ "enabled": true, "graceDays": 99 }))
        .unwrap();
    assert_eq!(v["settings"], json!({ "enabled": true, "graceDays": 30 }));
    let raw: Value =
        serde_json::from_str(&std::fs::read_to_string(t.0.join("operator/operator.json")).unwrap())
            .unwrap();
    assert_eq!(raw["cleanup"], json!({ "enabled": true, "graceDays": 30 }));
    // 준 칸만 바꾼다.
    let v = s.set_settings(&json!({ "graceDays": 3 })).unwrap();
    assert_eq!(v["settings"], json!({ "enabled": true, "graceDays": 3 }));
}

#[test]
fn grace_change_recomputes_delete_after() {
    let t = tmpdir();
    let (s, _, _) = service(&t.0);
    seed(&t.0, vec![listed("/tmp/x/wt", CleanupKind::Worktree)]);
    s.set_settings(&json!({ "graceDays": 3 })).unwrap();
    let l = read_ledger(&t.0.join("ledger.json"));
    assert_eq!(l.items[0].delete_after, Some(iso_from_ms(NOW + DAY_MS)));
}

#[test]
fn delete_now_refused_when_off() {
    let t = tmpdir();
    let (s, fake, _) = service(&t.0);
    seed(&t.0, vec![listed("/tmp/x/wt", CleanupKind::Worktree)]);
    assert!(s.act("/tmp/x/wt", HumanAction::DeleteNow, "u").is_err());
    assert!(fake.removed.lock().unwrap().is_empty());
}

#[test]
fn delete_now_worktree_goes_to_ports_and_stamps_by() {
    let t = tmpdir();
    let (s, fake, _) = service(&t.0);
    s.set_settings(&json!({ "enabled": true })).unwrap();
    seed(&t.0, vec![listed("/tmp/x/wt", CleanupKind::Worktree)]);
    s.act("/tmp/x/wt", HumanAction::DeleteNow, "u1").unwrap();
    assert_eq!(*fake.removed.lock().unwrap(), vec!["/tmp/x/wt".to_string()]);
    let l = read_ledger(&t.0.join("ledger.json"));
    assert!(l.items.is_empty());
    assert_eq!(l.events.last().unwrap().by.as_deref(), Some("u1"));
}

#[test]
fn thread_dir_is_never_removed_by_operator() {
    let t = tmpdir();
    let (s, fake, _) = service(&t.0);
    s.set_settings(&json!({ "enabled": true })).unwrap();
    let item = listed("/tmp/x/thread", CleanupKind::ThreadDir);
    seed(&t.0, vec![item.clone()]);
    let _ = s.act("/tmp/x/thread", HumanAction::DeleteNow, "u1");
    assert!(fake.removed.lock().unwrap().is_empty());
    // 러너에게 맡겼다 — 원장에는 남는다.
    assert_eq!(read_ledger(&t.0.join("ledger.json")).items.len(), 1);
}

#[test]
fn get_does_not_wait_for_a_running_sweep() {
    let t = tmpdir();
    seed(&t.0, vec![listed("/tmp/x/wt", CleanupKind::Worktree)]);
    let (s, started, release) = blocking_sweep_service(&t.0);
    let s = Arc::new(s);
    let sw = {
        let s = Arc::clone(&s);
        std::thread::spawn(move || s.sweep())
    };
    started
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("회차가 시작됐다");
    // 회차가 잠금을 쥐고 도는 중 — get 은 기다리지 않고 직전 판과 running 을 돌려준다.
    // 다른 스레드에서 부르고 시한을 둔다 — 잠금을 기다리는 회귀면 굳지 않고 실패한다.
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let s = Arc::clone(&s);
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let v = s.get();
            let _ = tx.send((v, t0.elapsed()));
        });
    }
    let got = rx.recv_timeout(std::time::Duration::from_secs(2));
    release.send(()).unwrap();
    let (v, took) = got.expect("회차가 도는 동안 get 이 2초 안에 돌아오지 않았다");
    assert!(
        took < std::time::Duration::from_millis(500),
        "get 이 {took:?} 걸렸다"
    );
    assert_eq!(v["running"], json!(true));
    assert_eq!(v["ledger"]["items"][0]["path"], json!("/tmp/x/wt"));
    sw.join().unwrap().unwrap();
    assert_eq!(s.get()["running"], json!(false));
}
