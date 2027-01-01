//! TS `test/usageChain.test.ts` 의 캐시 경우를 옮긴다(TTL·공유·stale·force·forget).
use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

fn clock() -> (Arc<AtomicU64>, impl Fn() -> f64 + Send + Sync + 'static) {
    let t = Arc::new(AtomicU64::new(1_000_000));
    let c = t.clone();
    (t, move || c.load(Ordering::SeqCst) as f64)
}

fn m(p: f64) -> Measured {
    let mut v = Measured::failed(0.0, "x");
    v.error = None;
    v.fetched_at_ms = p;
    v
}

fn counting(n: &Arc<AtomicUsize>, val: f64) -> impl FnOnce() -> Measured + Send + 'static {
    let n = n.clone();
    move || {
        n.fetch_add(1, Ordering::SeqCst);
        m(val)
    }
}

#[test]
fn ttl_reuses_then_reloads() {
    let (t, now) = clock();
    let c = UsageCache::new(1000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        c.get("a", counting(&n, 1.0), CacheOpts::default())
            .fetched_at_ms,
        1.0
    );
    assert_eq!(
        c.get("a", counting(&n, 2.0), CacheOpts::default())
            .fetched_at_ms,
        1.0
    );
    assert_eq!(n.load(Ordering::SeqCst), 1);
    t.fetch_add(1000, Ordering::SeqCst);
    assert_eq!(
        c.get("a", counting(&n, 3.0), CacheOpts::default())
            .fetched_at_ms,
        3.0
    );
    assert_eq!(n.load(Ordering::SeqCst), 2);
}

#[test]
fn concurrent_callers_share_one_load() {
    let (_t, now) = clock();
    let c = UsageCache::new(1000.0, now);
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let n = Arc::new(AtomicUsize::new(0));
    let n1 = n.clone();
    let c1 = c.clone();
    let first = std::thread::spawn(move || {
        c1.get(
            "a",
            move || {
                n1.fetch_add(1, Ordering::SeqCst);
                go_rx.recv().unwrap();
                m(7.0)
            },
            CacheOpts::default(),
        )
    });
    while n.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let c2 = c.clone();
    let n2 = n.clone();
    let second = std::thread::spawn(move || c2.get("a", counting(&n2, 9.0), CacheOpts::default()));
    std::thread::sleep(Duration::from_millis(30));
    go_tx.send(()).unwrap();
    assert_eq!(first.join().unwrap().fetched_at_ms, 7.0);
    assert_eq!(second.join().unwrap().fetched_at_ms, 7.0);
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn stale_returns_old_then_swaps_in_background() {
    let (t, now) = clock();
    let c = UsageCache::new(1000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    c.get("a", counting(&n, 1.0), CacheOpts::default());
    t.fetch_add(5000, Ordering::SeqCst);
    let stale = CacheOpts {
        stale: true,
        ..Default::default()
    };
    assert_eq!(c.get("a", counting(&n, 2.0), stale).fetched_at_ms, 1.0);
    for _ in 0..200 {
        if n.load(Ordering::SeqCst) == 2
            && c.get("a", counting(&n, 99.0), CacheOpts::default())
                .fetched_at_ms
                == 2.0
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("뒤에서 잰 값이 들어오지 않았다");
}

#[test]
fn stale_without_old_value_waits() {
    let (_t, now) = clock();
    let c = UsageCache::new(1000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    let stale = CacheOpts {
        stale: true,
        ..Default::default()
    };
    assert_eq!(c.get("a", counting(&n, 4.0), stale).fetched_at_ms, 4.0);
}

#[test]
fn force_skips_ttl_and_caches_result() {
    let (_t, now) = clock();
    let c = UsageCache::new(60_000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    c.get("a", counting(&n, 1.0), CacheOpts::default());
    let force = CacheOpts {
        force: true,
        ..Default::default()
    };
    assert_eq!(c.get("a", counting(&n, 2.0), force).fetched_at_ms, 2.0);
    assert_eq!(
        c.get("a", counting(&n, 3.0), CacheOpts::default())
            .fetched_at_ms,
        2.0
    );
    assert_eq!(n.load(Ordering::SeqCst), 2);
}

#[test]
fn forget_drops_and_late_revalidate_does_not_resurrect() {
    let (t, now) = clock();
    let c = UsageCache::new(1000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    c.get("a", counting(&n, 1.0), CacheOpts::default());
    t.fetch_add(5000, Ordering::SeqCst);
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let stale = CacheOpts {
        stale: true,
        ..Default::default()
    };
    assert_eq!(
        c.get(
            "a",
            move || {
                go_rx.recv().unwrap();
                m(2.0)
            },
            stale
        )
        .fetched_at_ms,
        1.0
    );
    c.forget("a");
    go_tx.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        c.get("a", counting(&n, 3.0), CacheOpts::default())
            .fetched_at_ms,
        3.0
    );
}

#[test]
fn forget_under_drops_dir_and_children_only() {
    let (_t, now) = clock();
    let c = UsageCache::new(60_000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    // 키는 실제처럼 OS 구분자로 이은 경로다(Windows `\\`).
    let key = |parts: &[&str]| {
        parts
            .iter()
            .collect::<std::path::PathBuf>()
            .to_string_lossy()
            .into_owned()
    };
    let (pool, a, other) = (
        key(&["/p", "pool"]),
        key(&["/p", "pool", "a"]),
        key(&["/p", "pool2", "a"]),
    );
    for k in [&pool, &a, &other] {
        c.get(k, counting(&n, 1.0), CacheOpts::default());
    }
    c.forget_under(Path::new(&pool));
    assert_eq!(
        c.get(&pool, counting(&n, 2.0), CacheOpts::default())
            .fetched_at_ms,
        2.0
    );
    assert_eq!(
        c.get(&a, counting(&n, 2.0), CacheOpts::default())
            .fetched_at_ms,
        2.0
    );
    assert_eq!(
        c.get(&other, counting(&n, 2.0), CacheOpts::default())
            .fetched_at_ms,
        1.0
    );
}

#[test]
fn panic_in_load_drops_entry() {
    let (_t, now) = clock();
    let c = UsageCache::new(60_000.0, now);
    let n = Arc::new(AtomicUsize::new(0));
    let v = c.get("a", || panic!("boom"), CacheOpts::default());
    assert_eq!(v.error.as_deref(), Some("network"));
    assert_eq!(
        c.get("a", counting(&n, 5.0), CacheOpts::default())
            .fetched_at_ms,
        5.0
    );
}

/// 새로고침 — 1분 안에 잰 값과 재는 중인 값에는 붙고, 그보다 오래됐으면 TTL 안이어도 새로 잰다.
#[test]
fn within_skips_recent_values_and_joins_a_running_one() {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(1_000_000));
    let c2 = clock.clone();
    let c = UsageCache::new(120_000.0, move || c2.load(Ordering::SeqCst) as f64);
    let n = Arc::new(AtomicUsize::new(0));
    let fresh = CacheOpts {
        within_ms: Some(60_000.0),
        ..Default::default()
    };
    c.get("a", counting(&n, 1.0), CacheOpts::default());
    clock.fetch_add(59_000, Ordering::SeqCst);
    c.get("a", counting(&n, 2.0), fresh);
    assert_eq!(n.load(Ordering::SeqCst), 1);
    clock.fetch_add(1_000, Ordering::SeqCst);
    c.get("a", counting(&n, 3.0), CacheOpts::default());
    assert_eq!(n.load(Ordering::SeqCst), 1, "평소 물음은 2분을 지킨다");
    c.get("a", counting(&n, 4.0), fresh);
    assert_eq!(n.load(Ordering::SeqCst), 2);

    // 오래 걸리는 재기 — 시작한 지 1분이 넘었어도 하나 더 띄우지 않는다.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (up, started) = std::sync::mpsc::channel::<()>();
    let slow = {
        let c = c.clone();
        std::thread::spawn(move || {
            c.get(
                "b",
                move || {
                    up.send(()).unwrap();
                    wait.recv().unwrap();
                    Measured::failed(7.0, "slow")
                },
                CacheOpts::default(),
            )
        })
    };
    started.recv().unwrap();
    clock.fetch_add(70_000, Ordering::SeqCst);
    let joined = {
        let (c, n) = (c.clone(), n.clone());
        std::thread::spawn(move || c.get("b", counting(&n, 5.0), fresh))
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    go.send(()).unwrap();
    slow.join().unwrap();
    assert_eq!(joined.join().unwrap().error.as_deref(), Some("slow"));
    assert_eq!(n.load(Ordering::SeqCst), 2);
}
