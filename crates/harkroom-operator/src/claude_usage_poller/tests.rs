//! TS `test/claudeUsagePoller.test.ts` 의 경우를 옮기고, 합쳐 쓰기·파일 모양·뒤 스레드를 더 본다.
use super::*;
use crate::provider_usage::ExtraWindow;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: f64 = 1_790_000_000_000.0;
const RESET: f64 = T0 + 3.0 * 3_600_000.0;

#[derive(Clone, Copy)]
enum Pct {
    Ok(f64),
    Fail,
}

struct Fake {
    clock: Arc<AtomicU64>,
    pct: Arc<Mutex<HashMap<String, Pct>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    fn advance(&self, ms: f64) {
        self.clock.fetch_add(ms as u64, Ordering::SeqCst);
    }
    fn set(&self, name: &str, p: Pct) {
        self.pct.lock().unwrap().insert(name.into(), p);
    }
    fn take_calls(&self) -> Vec<String> {
        let mut c = std::mem::take(&mut *self.calls.lock().unwrap());
        c.sort();
        c
    }
}

fn tmp_root(name: &str, accounts: &[&str]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-usage-poll-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"work","order":{},"agents":{}}"#,
    )
    .unwrap();
    for a in accounts {
        fs::create_dir_all(d.join("work").join(a)).unwrap();
    }
    d
}

fn setup(root: &Path, shared_file: bool) -> (ClaudeUsagePoller, Fake) {
    let fake = Fake {
        clock: Arc::new(AtomicU64::new(T0 as u64)),
        pct: Arc::default(),
        calls: Arc::default(),
    };
    let (clock, pct, calls) = (fake.clock.clone(), fake.pct.clone(), fake.calls.clone());
    let clock2 = clock.clone();
    let poller = ClaudeUsagePoller::new(PollerOpts {
        root: root.to_path_buf(),
        pools_path: root.join("pools.json"),
        now: Box::new(move || clock2.load(Ordering::SeqCst) as f64),
        read_sign_in: Box::new(|_| SignIn::default()),
        measure: Box::new(move |dir, _| {
            let name = dir.file_name().unwrap().to_string_lossy().to_string();
            calls.lock().unwrap().push(name.clone());
            let now = clock.load(Ordering::SeqCst) as f64;
            match pct
                .lock()
                .unwrap()
                .get(&name)
                .copied()
                .unwrap_or(Pct::Ok(0.0))
            {
                Pct::Fail => Measured::failed(now, "timeout"),
                Pct::Ok(p) => Measured {
                    fetched_at_ms: now,
                    session: Some(UsageWindow {
                        used_percent: p,
                        resets_at_ms: Some(RESET),
                        window_minutes: None,
                    }),
                    weekly: Some(UsageWindow {
                        used_percent: p / 2.0,
                        resets_at_ms: Some(RESET + 86_400_000.0),
                        window_minutes: None,
                    }),
                    extra: Some(vec![ExtraWindow {
                        label: "Opus weekly".into(),
                        window: UsageWindow {
                            used_percent: 1.0,
                            resets_at_ms: None,
                            window_minutes: None,
                        },
                    }]),
                    plan: None,
                    error: None,
                    source: None,
                },
            }
        }),
        log: None,
        shared_file,
    });
    (poller, fake)
}

fn read_file(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join(CLAUDE_USAGE_FILE)).unwrap()).unwrap()
}

fn account<'a>(f: &'a Value, name: &str) -> &'a Value {
    f["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account"] == name)
        .unwrap()
}

#[cfg(unix)]
#[test]
fn first_tick_measures_all_and_writes_ts_shape() {
    let root = tmp_root("first", &["aria", "bex"]);
    let (p, f) = setup(&root, false);
    f.set("aria", Pct::Ok(40.0));
    p.tick();
    assert_eq!(f.take_calls(), ["aria", "bex"]);
    let file = read_file(&root);
    assert_eq!(file["version"], 1);
    // 정수로 떨어지는 시각은 정수 글자로 — TS `JSON.stringify` 와 같다.
    assert_eq!(file["writtenAtMs"], json!(T0 as i64));
    assert_eq!(
        *account(&file, "aria"),
        json!({
            "pool": "work", "account": "aria", "signIn": null,
            "session": {"usedPercent": 40, "resetsAtMs": RESET as i64},
            "weekly": {"usedPercent": 20, "resetsAtMs": (RESET + 86_400_000.0) as i64},
            "modelWeekly": [{"label": "Opus weekly", "window": {"usedPercent": 1, "resetsAtMs": null}}],
            "readAtMs": T0 as i64,
        })
    );
    // 키 순서도 TS 와 같다.
    let keys: Vec<&String> = account(&file, "aria").as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "pool",
            "account",
            "signIn",
            "session",
            "weekly",
            "modelWeekly",
            "readAtMs"
        ]
    );
    let text = fs::read_to_string(root.join(CLAUDE_USAGE_FILE)).unwrap();
    assert!(text.ends_with("}\n"));
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(root.join(CLAUDE_USAGE_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // tmp 파일이 남지 않는다.
    assert!(
        fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
}

#[test]
fn moved_account_every_2min_idle_every_10min() {
    let root = tmp_root("cadence", &["aria", "bex"]);
    let (p, f) = setup(&root, false);
    f.set("aria", Pct::Ok(10.0));
    p.tick();
    f.advance(USAGE_POLL_ACTIVE_MS);
    f.set("aria", Pct::Ok(12.0));
    f.take_calls();
    p.tick();
    // 두 번째 조회 전에는 어느 쪽도 "움직였다"를 모른다.
    assert!(f.take_calls().is_empty());
    f.advance(USAGE_POLL_IDLE_MS - USAGE_POLL_ACTIVE_MS);
    p.tick();
    assert_eq!(f.take_calls(), ["aria", "bex"]);
    f.advance(USAGE_POLL_ACTIVE_MS);
    p.tick();
    assert_eq!(f.take_calls(), ["aria"]);
}

#[test]
fn failure_keeps_previous_values_and_read_at() {
    let root = tmp_root("fail-keep", &["aria"]);
    let (p, f) = setup(&root, false);
    f.set("aria", Pct::Ok(50.0));
    p.tick();
    f.advance(USAGE_POLL_IDLE_MS);
    f.set("aria", Pct::Fail);
    p.tick();
    let a = account(&read_file(&root), "aria").clone();
    assert_eq!(a["readAtMs"], json!(T0 as i64));
    assert_eq!(a["session"]["usedPercent"], 50);
    assert_eq!(a["error"], "timeout");
}

#[test]
fn never_read_account_has_no_windows() {
    let root = tmp_root("never", &["aria"]);
    let (p, f) = setup(&root, false);
    f.set("aria", Pct::Fail);
    p.tick();
    assert_eq!(
        *account(&read_file(&root), "aria"),
        json!({"pool": "work", "account": "aria", "signIn": null, "session": null, "weekly": null,
               "modelWeekly": [], "readAtMs": null, "error": "timeout"})
    );
}

#[test]
fn account_removed_from_disk_leaves_file() {
    let root = tmp_root("gone", &["aria", "bex"]);
    let (p, f) = setup(&root, false);
    p.tick();
    fs::remove_dir_all(root.join("work").join("bex")).unwrap();
    f.advance(1000.0);
    p.tick();
    let file = read_file(&root);
    let names: Vec<&str> = file["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["account"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["aria"]);
}

#[test]
fn forget_remeasures_only_that_account() {
    let root = tmp_root("forget", &["aria", "cedar"]);
    let (p, f) = setup(&root, false);
    f.set("aria", Pct::Ok(40.0));
    p.tick();
    f.take_calls();
    f.set("aria", Pct::Ok(5.0));
    f.advance(1000.0);
    p.forget(&root.join("work").join("aria"));
    assert_eq!(f.take_calls(), ["aria"]);
    assert_eq!(
        account(&read_file(&root), "aria")["session"]["usedPercent"],
        5
    );
}

#[test]
fn overlapping_ticks_measure_once() {
    let root = tmp_root("overlap", &["aria"]);
    let (p, f) = setup(&root, false);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    // 첫 회차를 잼 함수 안에서 붙잡아 둔다.
    let p2 = {
        let g = gate.clone();
        let calls = f.calls.clone();
        let clock = f.clock.clone();
        ClaudeUsagePoller::new(PollerOpts {
            root: root.clone(),
            pools_path: root.join("pools.json"),
            now: Box::new(move || clock.load(Ordering::SeqCst) as f64),
            read_sign_in: Box::new(|_| SignIn::default()),
            measure: Box::new(move |_, _| {
                calls.lock().unwrap().push("aria".into());
                let (m, cv) = &*g;
                let mut open = m.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
                Measured::failed(T0, "timeout")
            }),
            log: None,
            shared_file: false,
        })
    };
    drop(p);
    let a = {
        let p = p2.clone();
        std::thread::spawn(move || p.tick())
    };
    while f.calls.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let b = {
        let p = p2.clone();
        std::thread::spawn(move || p.tick())
    };
    std::thread::sleep(Duration::from_millis(50));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    a.join().unwrap();
    b.join().unwrap();
    assert_eq!(f.take_calls(), ["aria"]);
}

#[test]
fn shared_file_merges_with_other_writer() {
    let root = tmp_root("shared", &["aria", "bex"]);
    // 다른 프로세스가 쓴 값: 내가 모르는 계정(zed), 나보다 최근에 잰 aria.
    fs::write(
        root.join(CLAUDE_USAGE_FILE),
        serde_json::to_string(&json!({"version": 1, "writtenAtMs": 1, "accounts": [
            {"pool": "other", "account": "zed", "signIn": null, "session": null, "weekly": null,
             "modelWeekly": [], "readAtMs": 5, "extraKey": true},
            {"pool": "work", "account": "aria", "signIn": null, "session": null, "weekly": null,
             "modelWeekly": [], "readAtMs": T0 + 10.0},
        ]}))
        .unwrap(),
    )
    .unwrap();
    let (p, f) = setup(&root, true);
    f.set("aria", Pct::Ok(30.0));
    f.set("bex", Pct::Ok(10.0));
    p.tick();
    let file = read_file(&root);
    let accts = file["accounts"].as_array().unwrap();
    let names: Vec<&str> = accts
        .iter()
        .map(|a| a["account"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["zed", "aria", "bex"]);
    // 모르는 키까지 그대로 남는다.
    assert_eq!(account(&file, "zed")["extraKey"], true);
    // 디스크 쪽이 더 최근이면 그것을 남긴다.
    assert_eq!(account(&file, "aria")["session"], Value::Null);
    assert_eq!(account(&file, "bex")["session"]["usedPercent"], 10);
    assert!(!root.join("usage.json.lock").exists());

    // 내가 사라진 것을 본 계정만 남의 값에서도 뺀다.
    fs::remove_dir_all(root.join("work").join("bex")).unwrap();
    f.advance(1000.0);
    p.tick();
    let file = read_file(&root);
    let names: Vec<&str> = file["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["account"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["zed", "aria"]);
}

#[test]
fn merge_prefers_newer_and_mine_on_tie() {
    let e = |acct: &str, at: Value, tag: &str| json!({"pool": "p", "account": acct, "readAtMs": at, "tag": tag});
    let out = merge_usage_entries(
        vec![
            e("a", json!(10), "disk"),
            e("b", json!(10), "disk"),
            e("c", json!(1), "disk"),
        ],
        vec![
            e("a", json!(10), "mine"),
            e("b", json!(5), "mine"),
            e("d", Value::Null, "mine"),
        ],
        &HashSet::from([usage_key("p", "c")]),
    );
    let tags: Vec<String> = out
        .iter()
        .map(|v| {
            format!(
                "{}:{}",
                v["account"].as_str().unwrap(),
                v["tag"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(tags, ["a:mine", "b:disk", "d:mine"]);
}

#[test]
fn wrong_version_on_disk_is_ignored() {
    let root = tmp_root("badver", &["aria"]);
    fs::write(
        root.join(CLAUDE_USAGE_FILE),
        r#"{"version":2,"accounts":[{"pool":"x","account":"y"}]}"#,
    )
    .unwrap();
    assert!(read_usage_file(&root.join(CLAUDE_USAGE_FILE)).is_empty());
    fs::write(root.join(CLAUDE_USAGE_FILE), "{broken").unwrap();
    assert!(read_usage_file(&root.join(CLAUDE_USAGE_FILE)).is_empty());
}

#[test]
fn background_thread_ticks_and_stops() {
    let root = tmp_root("thread", &["aria"]);
    let (p, f) = setup(&root, false);
    let h = p
        .start_with(Duration::from_millis(10), Duration::from_secs(3600))
        .unwrap();
    while f.calls.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    p.stop();
    h.join().unwrap();
    assert!(root.join(CLAUDE_USAGE_FILE).exists());
}

#[test]
fn sign_in_key_matches_ts_and_hides_ids() {
    let root = tmp_root("signin", &["aria", "bex", "cy"]);
    let oauth = |org: &str, acct: &str| {
        json!({"oauthAccount": {"organizationUuid": org, "accountUuid": acct, "emailAddress": "a@example.com"}})
            .to_string()
    };
    fs::write(
        root.join("work/aria/.claude.json"),
        oauth("org-1", "acct-1"),
    )
    .unwrap();
    fs::write(root.join("work/bex/.claude.json"), oauth("org-1", "acct-1")).unwrap();
    let a = read_sign_in_key(&root.join("work/aria")).unwrap();
    // node: createHash('sha256').update('org-1:acct-1').digest('hex').slice(0, 16)
    assert_eq!(a, "163c300f042dd8e9");
    assert!(!a.contains("org-1"));
    assert_eq!(
        read_sign_in_key(&root.join("work/bex")).as_deref(),
        Some(a.as_str())
    );
    assert_eq!(read_sign_in_key(&root.join("work/cy")), None);
}

/// 평평한 구조로 읽혀도(pools.json 없음) 계정을 품은 디렉터리(풀)를 `CLAUDE_CONFIG_DIR` 로 재지 않는다.
#[test]
fn never_measures_a_pool_dir() {
    let root = tmp_root("pool-dir", &[]);
    fs::remove_file(root.join("pools.json")).unwrap();
    fs::create_dir_all(root.join("work/aria")).unwrap();
    fs::write(root.join("work/aria/.claude.json"), "{}").unwrap();
    fs::create_dir_all(root.join("solo")).unwrap();
    let (p, f) = setup(&root, false);
    p.tick();
    assert_eq!(f.take_calls(), ["solo"]);
    let file = read_file(&root);
    assert!(
        !file["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["account"] == "work")
    );
    fs::remove_dir_all(&root).ok();
}

/// 한 계정의 폴러 — 회차마다 (로그인, 잰 결과)를 바꿔 가며 돌린다.
struct OneAccount {
    poller: ClaudeUsagePoller,
    clock: Arc<AtomicU64>,
    now: Arc<Mutex<(Option<&'static str>, Pct)>>,
}

impl OneAccount {
    fn new(name: &str) -> Self {
        let root = tmp_root(name, &["aria"]);
        let clock = Arc::new(AtomicU64::new(T0 as u64));
        let now = Arc::new(Mutex::new((None, Pct::Fail)));
        let (c1, c2, n1, n2) = (clock.clone(), clock.clone(), now.clone(), now.clone());
        let poller = ClaudeUsagePoller::new(PollerOpts {
            root: root.clone(),
            pools_path: root.join("pools.json"),
            now: Box::new(move || c1.load(Ordering::SeqCst) as f64),
            read_sign_in: Box::new(move |_| {
                let k = n1.lock().unwrap().0;
                SignIn {
                    key: k.map(str::to_owned),
                    label: k.map(|k| format!("team {k}")),
                }
            }),
            measure: Box::new(move |_, _| {
                let at = c2.load(Ordering::SeqCst) as f64;
                match n2.lock().unwrap().1 {
                    Pct::Fail => Measured::failed(at, "timeout"),
                    Pct::Ok(p) => Measured {
                        fetched_at_ms: at,
                        session: Some(UsageWindow {
                            used_percent: p,
                            resets_at_ms: None,
                            window_minutes: None,
                        }),
                        weekly: None,
                        extra: None,
                        plan: None,
                        error: None,
                        source: None,
                    },
                }
            }),
            log: None,
            shared_file: false,
        });
        OneAccount { poller, clock, now }
    }

    /// 회차 하나를 돌리고 올라갈 모습을 본다.
    fn turn(&self, sign_in: Option<&'static str>, p: Pct) -> Value {
        *self.now.lock().unwrap() = (sign_in, p);
        self.clock
            .fetch_add(USAGE_POLL_IDLE_MS as u64, Ordering::SeqCst);
        self.poller.tick();
        self.up()
    }

    fn up(&self) -> Value {
        let f = crate::usage_upload::report(&self.poller.published().unwrap());
        serde_json::to_value(f).unwrap()["pools"][0]["accounts"][0].clone()
    }
}

/// 같은 자리에 다른 계정이 로그인했다 — 새 계정의 첫 재기가 실패해도 앞 계정의 %와 읽은 때가 실리지 않는다.
/// 사이에 로그인을 못 읽었거나 재기가 실패한 회차가 끼어도 같다.
#[test]
fn a_new_sign_in_never_carries_the_old_numbers() {
    for (i, between) in [
        vec![],
        vec![(None, Pct::Fail)],
        vec![(Some("a"), Pct::Fail)],
        vec![(None, Pct::Fail), (Some("a"), Pct::Fail), (None, Pct::Fail)],
        vec![(None, Pct::Ok(41.0))],
    ]
    .into_iter()
    .enumerate()
    {
        let o = OneAccount::new(&format!("switch-{i}"));
        let a = o.turn(Some("a"), Pct::Ok(40.0));
        assert_eq!(a["session"]["usedPercent"], 40.0);
        assert_eq!(a["label"], "team a");
        for (s, p) in between {
            let v = o.turn(s, p);
            if matches!(p, Pct::Fail) {
                // 같은 계정의 실패는 앞 값을 그대로 둔다.
                assert_eq!(
                    (&v["session"], &v["readAtMs"]),
                    (&a["session"], &a["readAtMs"])
                );
                assert_eq!((&v["sameAs"], &v["label"]), (&json!("a"), &json!("team a")));
            }
        }
        let b = o.turn(Some("b"), Pct::Fail);
        assert_eq!(
            b,
            json!({ "account": "aria", "label": "team b", "sameAs": "b", "readAtMs": null, "error": "timeout" }),
            "경우 {i}"
        );
        let b = o.turn(Some("b"), Pct::Ok(7.0));
        assert_eq!(b["session"]["usedPercent"], 7.0);
    }
}

/// 재는 사이에 로그인이 바뀌면 그 값이 누구 것인지 모른다 — 버리고, 기한을 기다리지 않고 다음 회차에 다시 잰다.
#[test]
fn a_sign_in_during_the_measurement_drops_the_reading() {
    let root = tmp_root("mid", &["aria"]);
    let reads = Arc::new(AtomicU64::new(0));
    let clock = Arc::new(AtomicU64::new(T0 as u64));
    let (r, c1, c2) = (reads.clone(), clock.clone(), clock.clone());
    let p = ClaudeUsagePoller::new(PollerOpts {
        root: root.clone(),
        pools_path: root.join("pools.json"),
        now: Box::new(move || c1.load(Ordering::SeqCst) as f64),
        // 첫 읽기만 a — 재는 사이 b 로 바뀐다.
        read_sign_in: Box::new(move |_| SignIn {
            key: Some(
                if r.fetch_add(1, Ordering::SeqCst) == 0 {
                    "a"
                } else {
                    "b"
                }
                .into(),
            ),
            label: None,
        }),
        measure: Box::new(move |_, _| {
            let mut m = Measured::failed(c2.load(Ordering::SeqCst) as f64, "x");
            m.error = None;
            m.session = Some(UsageWindow {
                used_percent: 40.0,
                resets_at_ms: None,
                window_minutes: None,
            });
            m
        }),
        log: None,
        shared_file: false,
    });
    let entry = |p: &ClaudeUsagePoller| p.published().unwrap()[0].accounts[0].entry.clone();
    p.tick();
    let e = entry(&p);
    assert_eq!((e.sign_in.as_deref(), e.read_at_ms), (Some("b"), None));
    assert!(e.session.is_none());
    clock.fetch_add(60_000, Ordering::SeqCst);
    p.tick();
    assert_eq!(entry(&p).session.unwrap().used_percent, 40.0);
}

/// 첫 회차 전에는 올릴 것이 없다. 못 읽은 것이 있는 풀은 「끝까지 읽음」이 아니다. 이름은 `usage.json` 에 적지 않는다.
#[cfg(unix)]
#[test]
fn published_says_when_a_pool_was_not_fully_read() {
    let o = OneAccount::new("complete");
    assert_eq!(o.poller.published(), None);
    o.turn(Some("a"), Pct::Ok(1.0));
    assert!(o.poller.published().unwrap()[0].complete);
    let root = o.poller.0.opts.root.clone();
    assert!(
        !fs::read_to_string(root.join(CLAUDE_USAGE_FILE))
            .unwrap()
            .contains("team a")
    );
    std::os::unix::fs::symlink(root.join("gone"), root.join("work").join("bex")).unwrap();
    o.turn(Some("a"), Pct::Ok(1.0));
    let p = &o.poller.published().unwrap()[0];
    assert_eq!((p.accounts.len(), p.complete), (1, false));
}

#[test]
fn sign_in_name_is_the_team_then_the_mail() {
    let root = tmp_root("name", &["aria"]);
    let dir = root.join("work/aria");
    let read = |oauth: Value| {
        fs::write(
            dir.join(".claude.json"),
            json!({ "oauthAccount": oauth }).to_string(),
        )
        .unwrap();
        read_sign_in(&dir).label
    };
    let mail = "a@example.com";
    assert_eq!(
        read(json!({ "organizationName": "Org-Lime", "emailAddress": mail })).as_deref(),
        Some("Org-Lime")
    );
    assert_eq!(
        read(json!({ "organizationName": " ", "emailAddress": mail })).as_deref(),
        Some(mail)
    );
    assert_eq!(read(json!({})), None);
}

/// 새로고침은 기한을 기다리지 않는다. 1분 안에 잰 계정은 건너뛰고, 30초 안의 다음 새로고침은 기다릴 시간만 받는다.
#[cfg(unix)]
#[test]
fn a_refresh_measures_now_but_skips_recent_accounts() {
    let root = tmp_root("refresh", &["aria", "bex"]);
    let (p, f) = setup(&root, false);
    p.tick();
    f.take_calls();
    f.advance(59_000.0);
    assert_eq!(p.refresh(), Ok(()));
    assert!(f.take_calls().is_empty(), "1분 안에 쟀다");
    f.advance(1_000.0);
    assert_eq!(p.refresh(), Ok(()));
    assert_eq!(f.take_calls(), ["aria", "bex"]);
    // 새 계정이 생겨 잴 것이 있어도 30초 안에는 시작하지 않는다.
    fs::create_dir_all(root.join("work/cleo")).unwrap();
    f.advance(10_000.0);
    assert_eq!(p.refresh(), Err(Duration::from_secs(20)));
    assert!(f.take_calls().is_empty());
    f.advance(20_000.0);
    assert_eq!(p.refresh(), Ok(()));
    assert_eq!(f.take_calls(), ["cleo"]);
    let _ = fs::remove_dir_all(&root);
}

/// 30초는 이 기기의 모든 커뮤니티를 합쳐 센다 — 같은 뿌리를 쓰는 다른 오퍼레이터의 새로고침도 막는다.
#[cfg(unix)]
#[test]
fn the_refresh_gap_is_shared_by_every_community_on_the_device() {
    let root = tmp_root("refresh-shared", &["aria"]);
    let ((a, fa), (b, fb)) = (setup(&root, true), setup(&root, true));
    assert_eq!(a.refresh(), Ok(()));
    assert_eq!(fa.take_calls(), ["aria"]);
    fb.advance(5_000.0);
    assert_eq!(b.refresh(), Err(Duration::from_secs(25)));
    assert!(fb.take_calls().is_empty());
    fb.advance(25_000.0);
    assert_eq!(b.refresh(), Ok(()));
    assert_eq!(fb.take_calls(), ["aria"]);
    let _ = fs::remove_dir_all(&root);
}

/// 다른 커뮤니티가 1분 안에 재 본 계정은 건너뛴다(평소 회차도, 실패한 시도도). 나누는 것은 「쟀다」뿐이다 — 값은 자기가 잰 것 그대로다.
#[cfg(unix)]
#[test]
fn a_refresh_skips_what_another_community_just_measured() {
    let root = tmp_root("refresh-tried", &["aria", "bex"]);
    let ((a, fa), (b, fb)) = (setup(&root, true), setup(&root, true));
    let used = |p: &ClaudeUsagePoller| {
        let e = &p.published().unwrap()[0].accounts[0].entry;
        (e.session.as_ref().unwrap().used_percent, e.read_at_ms)
    };
    let forward = |ms: f64| {
        fa.advance(ms);
        fb.advance(ms);
    };
    fb.set("aria", Pct::Ok(10.0));
    b.tick();
    fb.take_calls();
    forward(600_000.0);
    fa.set("aria", Pct::Ok(77.0));
    fa.set("bex", Pct::Fail);
    a.tick();
    assert_eq!(fa.take_calls(), ["aria", "bex"]);

    forward(59_000.0);
    assert_eq!(b.refresh(), Ok(()));
    assert!(fb.take_calls().is_empty(), "다른 커뮤니티가 1분 안에 쟀다");
    assert_eq!(used(&b), (10.0, Some(T0)), "남이 잰 값을 가져오지 않는다");
    let shared = fs::read_to_string(root.join(TRIED_FILE)).unwrap();
    let rows: Vec<Map<String, Value>> = serde_json::from_str(&shared).unwrap();
    for r in &rows {
        let mut keys: Vec<_> = r.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["account", "pool", "signIn", "triedAtMs"]);
    }

    forward(1_000.0);
    assert_eq!(b.refresh(), Ok(()));
    assert_eq!(fb.take_calls(), ["aria", "bex"]);
    // 값이 하나도 없는 커뮤니티는 기다리지 않고 잰다.
    let (c, fc) = setup(&root, true);
    fc.advance(660_000.0 + REFRESH_GAP_MS);
    assert_eq!(c.refresh(), Ok(()));
    assert_eq!(fc.take_calls(), ["aria", "bex"]);
    let _ = fs::remove_dir_all(&root);
}

/// 다른 로그인으로 잰 것·앞날의 때·깨진 파일은 막지 않는다.
#[test]
fn only_a_recent_try_of_the_same_sign_in_counts() {
    let root = tmp_root("tried-rows", &["aria"]);
    let (p, _) = setup(&root, false);
    p.tick();
    let st = p.0.run.lock().unwrap();
    let mine = st.get(&root.join("work/aria"));
    let now = T0 + 100_000.0;
    let due_after = |body: String| {
        fs::write(root.join(TRIED_FILE), body).unwrap();
        refresh_due(mine, &read_tried(&root, now), now)
    };
    let row = |account: &str, key: Value, at: f64| {
        json!([{ "pool": "work", "account": account, "signIn": key, "triedAtMs": at }]).to_string()
    };
    assert!(!due_after(row("aria", Value::Null, now - 1.0)));
    assert!(due_after(row("aria", Value::Null, now - REFRESH_SKIP_MS)));
    assert!(due_after(row("aria", Value::Null, now + 1.0)));
    assert!(due_after(row("aria", json!("other"), now - 1.0)));
    assert!(due_after(row("bex", Value::Null, now - 1.0)));
    assert!(due_after("{".into()));
    drop(st);
    let _ = fs::remove_dir_all(&root);
}

/// 재는 중인 것도 친다 — 끝나기를 기다리지 않고 건너뛴다.
#[cfg(unix)]
#[test]
fn a_refresh_skips_what_another_community_is_measuring() {
    let root = tmp_root("tried-running", &["aria"]);
    let (b, fb) = setup(&root, true);
    b.tick();
    fb.take_calls();
    fb.advance(120_000.0);
    let (up, started) = std::sync::mpsc::channel::<()>();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (up, wait) = (Mutex::new(up), Mutex::new(wait));
    let a = ClaudeUsagePoller::new(PollerOpts {
        root: root.clone(),
        pools_path: root.join("pools.json"),
        now: Box::new(|| T0 + 120_000.0),
        read_sign_in: Box::new(|_| SignIn::default()),
        measure: Box::new(move |_, _| {
            up.lock().unwrap().send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
            Measured::failed(T0, "timeout")
        }),
        log: None,
        shared_file: true,
    });
    let round = std::thread::spawn(move || a.tick());
    started.recv().unwrap();
    assert_eq!(b.refresh(), Ok(()));
    assert!(fb.take_calls().is_empty());
    go.send(()).unwrap();
    round.join().unwrap();
    let _ = fs::remove_dir_all(&root);
}

/// 재는 중에 누르면 그 회차에 붙는다 — 같은 계정을 한 번 더 재지 않는다.
#[cfg(unix)]
#[test]
fn a_refresh_joins_a_running_round() {
    let root = tmp_root("refresh-join", &["aria"]);
    let calls = Arc::new(AtomicU64::new(0));
    let (up, started) = std::sync::mpsc::channel::<()>();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (up, wait) = (Mutex::new(up), Mutex::new(wait));
    let n = calls.clone();
    let p = ClaudeUsagePoller::new(PollerOpts {
        root: root.clone(),
        pools_path: root.join("pools.json"),
        now: Box::new(|| T0),
        read_sign_in: Box::new(|_| SignIn::default()),
        measure: Box::new(move |_, _| {
            n.fetch_add(1, Ordering::SeqCst);
            up.lock().unwrap().send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
            Measured::failed(T0, "timeout")
        }),
        log: None,
        shared_file: false,
    });
    let (p1, p2) = (p.clone(), p.clone());
    let round = std::thread::spawn(move || p1.tick());
    started.recv().unwrap();
    let pressed = std::thread::spawn(move || p2.refresh());
    std::thread::sleep(Duration::from_millis(100));
    assert!(!pressed.is_finished());
    go.send(()).unwrap();
    round.join().unwrap();
    assert_eq!(pressed.join().unwrap(), Ok(()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let _ = fs::remove_dir_all(&root);
}
