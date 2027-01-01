use super::*;
use crate::claude_usage_poller::UsageEntry;
use serde_json::json;
use std::cell::{Cell, RefCell};

const T: f64 = 1_790_000_000_000.0;

fn win(pct: f64, resets_at_ms: Option<f64>) -> UsageWindow {
    UsageWindow {
        used_percent: pct,
        resets_at_ms,
        window_minutes: Some(300.0),
    }
}

fn acct(name: &str) -> AccountUsage {
    AccountUsage {
        entry: UsageEntry {
            pool: "team".into(),
            account: name.into(),
            sign_in: Some("0123456789abcdef".into()),
            session: Some(win(22.5, None)),
            weekly: Some(win(75.0, Some(T + 5.0))),
            model_weekly: vec![("Model".into(), win(3.0, None))],
            read_at_ms: Some(T),
            error: None,
        },
        label: Some("Org-Lime".into()),
    }
}

fn pool(name: &str, accounts: Vec<AccountUsage>) -> PoolUsage {
    PoolUsage {
        pool: name.into(),
        complete: true,
        accounts,
    }
}

struct Fake {
    switch: Cell<DeviceSwitch>,
    usage: RefCell<Option<Vec<PoolUsage>>>,
    sent: RefCell<Vec<Value>>,
    up: Cell<bool>,
    /// 남은 만큼 「아직 차례가 아니다」를 돌려준다.
    busy: RefCell<Vec<Duration>>,
    measured: Cell<usize>,
}

impl Fake {
    fn new() -> Self {
        Fake {
            switch: Cell::new(DeviceSwitch::On),
            usage: RefCell::new(Some(vec![pool("team", vec![acct("a1")])])),
            sent: RefCell::default(),
            up: Cell::new(true),
            busy: RefCell::default(),
            measured: Cell::new(0),
        }
    }
    fn take(&self) -> Vec<Value> {
        self.sent.take()
    }
}

impl Ports for Fake {
    fn device_switch(&self) -> DeviceSwitch {
        self.switch.get()
    }
    fn usage(&self) -> Option<Vec<PoolUsage>> {
        self.usage.borrow().clone()
    }
    fn send(&self, f: &OperatorToServerFrame) -> bool {
        if self.up.get() {
            self.sent
                .borrow_mut()
                .push(serde_json::to_value(f).unwrap());
        }
        self.up.get()
    }
    fn refresh(&self) -> Result<(), Duration> {
        if let Some(w) = self.busy.borrow_mut().pop() {
            return Err(w);
        }
        self.measured.set(self.measured.get() + 1);
        Ok(())
    }
}

fn off_json() -> Value {
    json!({ "type": "usage.report", "enabled": false, "pools": [] })
}

/// 켜짐을 듣기 전에는 올리지 않는다(옛 서버는 끝까지 알리지 않는다). 꺼짐을 들으면 멈추고, 다시 붙으면 다시 듣는다.
#[test]
fn nothing_goes_up_until_the_server_says_on() {
    let (u, f) = (Uploader::default(), Fake::new());
    u.beat(&f);
    u.opened();
    u.beat(&f);
    assert!(f.take().is_empty(), "알리지 않는 서버에는 아무것도 안 간다");

    u.switched(true);
    u.beat(&f);
    u.beat(&f);
    let sent = f.take();
    assert_eq!(sent.len(), 1, "같은 값은 한 번만");
    assert_eq!(sent[0]["enabled"], true);

    u.switched(false);
    f.usage.replace(Some(vec![pool("team", vec![acct("a2")])]));
    u.beat(&f);
    assert!(f.take().is_empty(), "꺼짐 뒤에는 새 값도 안 간다");

    u.switched(true);
    u.beat(&f);
    assert_eq!(f.take().len(), 1);

    u.closed();
    u.beat(&f);
    u.opened();
    u.beat(&f);
    assert!(f.take().is_empty(), "앞 연결에서 들은 켜짐을 잇지 않는다");
    u.switched(true);
    u.beat(&f);
    assert_eq!(f.take().len(), 1, "새 연결에는 같은 값도 다시 올린다");

    f.usage.replace(Some(vec![pool("team", vec![acct("a3")])]));
    u.opened();
    u.beat(&f);
    assert!(
        f.take().is_empty(),
        "끊김을 못 들었어도 새 연결은 처음부터다"
    );
}

/// 기기에서 끈 「꺼짐」은 붙을 때마다 다시 간다. 서버 스위치가 켜져 있어도 값은 안 간다.
#[test]
fn device_off_is_repeated_on_every_connection() {
    let (u, f) = (Uploader::default(), Fake::new());
    f.switch.set(DeviceSwitch::Off);
    for _ in 0..3 {
        u.opened();
        u.beat(&f);
        u.beat(&f);
        assert_eq!(f.take(), [off_json()]);
        u.switched(true);
        u.beat(&f);
        assert_eq!(f.take(), [off_json()]);
        u.closed();
    }
    // 붙어 있는 동안 끄고 켜는 것도 따라간다.
    f.switch.set(DeviceSwitch::On);
    u.opened();
    u.switched(true);
    u.beat(&f);
    f.switch.set(DeviceSwitch::Off);
    u.beat(&f);
    f.switch.set(DeviceSwitch::On);
    u.beat(&f);
    let on: Vec<bool> = f
        .take()
        .iter()
        .map(|v| v["enabled"].as_bool().unwrap())
        .collect();
    assert_eq!(on, [true, false, true]);
}

#[test]
fn unreadable_config_or_no_reading_yet_sends_nothing() {
    let (u, f) = (Uploader::default(), Fake::new());
    u.opened();
    u.switched(true);
    f.switch.set(DeviceSwitch::Unknown);
    u.beat(&f);
    f.switch.set(DeviceSwitch::On);
    let usage = f.usage.replace(None);
    u.beat(&f);
    assert!(f.take().is_empty());
    // 못 보낸 것은 보낸 것으로 치지 않는다.
    f.usage.replace(usage);
    f.up.set(false);
    u.beat(&f);
    f.up.set(true);
    u.beat(&f);
    assert_eq!(f.take().len(), 1);
}

#[test]
fn device_switch_reads_the_community_config() {
    let read = |v: Value| device_switch(Ok::<_, ()>(v.as_object().unwrap().clone()));
    assert_eq!(read(json!({})), DeviceSwitch::On);
    assert_eq!(read(json!({ "usageUpload": true })), DeviceSwitch::On);
    assert_eq!(read(json!({ "usageUpload": false })), DeviceSwitch::Off);
    assert_eq!(read(json!({ "usageUpload": "off" })), DeviceSwitch::Off);
    assert_eq!(device_switch(Err(())), DeviceSwitch::Unknown);
}

/// 나가는 칸 전부. 초기화 시각을 모르면 `null` 이고, 실패는 낱말로만 간다. 풀 밖(이름 없는 풀)의 계정은 빠진다.
#[test]
fn the_frame_carries_only_the_allowed_fields() {
    let mut failed = acct("a2");
    failed.entry.error = Some("spawn /home/someone/bin: denied".into());
    failed.entry.read_at_ms = None;
    failed.entry.session = None;
    failed.entry.weekly = None;
    failed.entry.model_weekly.clear();
    failed.entry.sign_in = None;
    failed.label = None;
    let f = report(&[
        pool("", vec![acct("loose")]),
        pool("team", vec![acct("a1"), failed]),
    ]);
    assert_eq!(
        serde_json::to_value(&f).unwrap(),
        json!({ "type": "usage.report", "enabled": true, "pools": [
          { "harness": "claude-code", "pool": "team", "complete": true, "accounts": [
            { "account": "a1", "label": "Org-Lime", "sameAs": "0123456789abcdef", "readAtMs": 1_790_000_000_000_i64,
              "session": { "usedPercent": 22.5, "resetsAtMs": null },
              "weekly": { "usedPercent": 75.0, "resetsAtMs": 1_790_000_000_005_i64 },
              "modelWeekly": [{ "label": "Model", "window": { "usedPercent": 3.0, "resetsAtMs": null } }] },
            { "account": "a2", "readAtMs": null, "error": "other" } ] } ] })
    );
    for (raw, word) in [
        ("unauthorized", "signed_out"),
        ("no-credentials", "signed_out"),
        ("http-429", "rate_limited"),
        ("http-500", "other"),
        ("timeout", "timeout"),
    ] {
        assert_eq!(failure_word(raw), word);
    }
}

#[test]
fn a_cut_list_is_not_complete_and_the_frame_stays_small() {
    let many = |n: usize| (0..n).map(|i| acct(&format!("a{i}"))).collect::<Vec<_>>();
    let OperatorToServerFrame::UsageReport { pools, .. } = report(&[pool("team", many(33))]) else {
        panic!()
    };
    assert_eq!((pools[0].accounts.len(), pools[0].complete), (32, false));

    let all: Vec<PoolUsage> = (0..20).map(|i| pool(&format!("p{i}"), many(32))).collect();
    let f = report(&all);
    let len = serde_json::to_string(&f).unwrap().len();
    assert!(len <= MAX_FRAME_BYTES, "{len}");
    let OperatorToServerFrame::UsageReport { pools, .. } = f else {
        panic!()
    };
    assert!(!pools.is_empty() && pools.len() < MAX_POOLS);
}

/// 이름·메일은 `Debug` 로도 찍히지 않는다.
#[test]
fn names_do_not_print() {
    let shown = format!("{:?}", pool("team", vec![acct("a1")]));
    assert!(!shown.contains("Org-Lime"), "{shown}");
}

/// 진짜 파일로 — 끈 채로 파일이 깨지면 켜짐으로 돌아가지 않는다.
#[test]
fn a_broken_config_file_does_not_turn_it_back_on() {
    let root = std::env::temp_dir().join(format!("hk-usage-upload-{}", std::process::id()));
    std::fs::create_dir_all(root.join("operator")).unwrap();
    let wired = Wired {
        link: ServerLink::new(),
        config: LocalAgents::new(&root.to_string_lossy(), "https://h.example.com"),
        poller: None,
    };
    let read = |text: &str| {
        std::fs::write(root.join("operator/operator.json"), text).unwrap();
        wired.device_switch()
    };
    assert_eq!(read(r#"{"communities":{}}"#), DeviceSwitch::On);
    let off = r#"{"communities":{},"usageUpload":false}"#;
    assert_eq!(read(off), DeviceSwitch::Off);
    assert_eq!(read(&off[..off.len() - 3]), DeviceSwitch::Unknown);
    let _ = std::fs::remove_dir_all(&root);
}

/// 새로고침은 값이 앞과 같아도 번호를 실어 한 번 답한다. 번호는 그 답 하나에만 실린다.
#[test]
fn a_refresh_is_answered_once_with_its_number() {
    let (u, f) = (Uploader::default(), Fake::new());
    assert_eq!(u.asked(5), None, "켜짐을 듣기 전에는 받지 않는다");
    u.opened();
    assert_eq!(u.asked(5), None);
    u.switched(true);
    u.beat(&f);
    assert_eq!(f.take()[0].get("refreshed"), None);
    let a = u.asked(5).unwrap();
    assert!(u.refresh(a, &f, &|_| ()));
    u.beat(&f);
    u.beat(&f);
    let sent = f.take();
    assert_eq!((sent.len(), &sent[0]["refreshed"]), (1, &json!(5)));
    assert_eq!(f.measured.get(), 1);
}

/// 서버에서 껐거나(안내 확인 전 포함) 기기에서 껐으면 재지 않고 값도 안 나간다.
#[test]
fn a_switched_off_device_neither_measures_nor_uploads() {
    let (u, f) = (Uploader::default(), Fake::new());
    u.opened();
    u.switched(false);
    assert_eq!(u.asked(1), None);

    // 받은 뒤에 꺼졌다.
    u.switched(true);
    let a = u.asked(2).unwrap();
    u.switched(false);
    assert!(!u.refresh(a, &f, &|_| ()));
    u.beat(&f);
    assert!(f.take().is_empty());

    // 기기에서 껐다 — 「꺼짐」으로 답해 화면이 기다리지 않게 한다.
    u.switched(true);
    f.switch.set(DeviceSwitch::Off);
    assert!(u.refresh(u.asked(3).unwrap(), &f, &|_| ()));
    u.beat(&f);
    let mut want = off_json();
    want["refreshed"] = json!(3);
    assert_eq!(f.take(), [want]);
    f.switch.set(DeviceSwitch::Unknown);
    assert!(!u.refresh(u.asked(4).unwrap(), &f, &|_| ()));
    assert_eq!(f.measured.get(), 0);
}

#[test]
fn a_refresh_waits_its_turn_and_forgets_the_old_connection() {
    let (u, f) = (Uploader::default(), Fake::new());
    u.opened();
    u.switched(true);
    let slept = RefCell::new(vec![]);
    let sleep = |d| slept.borrow_mut().push(d);
    f.busy.replace(vec![Duration::from_secs(20)]);
    assert!(u.refresh(u.asked(1).unwrap(), &f, &sleep));
    assert_eq!(*slept.borrow(), [Duration::from_secs(20)]);
    // 기다림이 너무 길면 그만둔다 — 서버가 「응답 없음」으로 닫는다.
    f.busy.replace(vec![Duration::from_secs(20); 2]);
    assert!(!u.refresh(u.asked(2).unwrap(), &f, &sleep));

    u.beat(&f);
    f.take();
    let old = u.asked(3).unwrap();
    u.closed();
    u.opened();
    u.switched(true);
    assert!(!u.refresh(old, &f, &sleep));
    u.beat(&f);
    assert_eq!(f.take()[0].get("refreshed"), None);
}
