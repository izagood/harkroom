use super::*;
use std::cell::RefCell;

type Notice = (Vec<i64>, Vec<i64>);

struct Fx {
    notices: RefCell<Vec<Notice>>,
    waits: RefCell<Vec<Duration>>,
    reads: RefCell<Vec<Vec<i64>>>,
    logs: RefCell<Vec<String>>,
    link_up: bool,
    read_ok: bool,
}

impl Fx {
    fn new(link_up: bool, read_ok: bool) -> Self {
        Self {
            notices: RefCell::default(),
            waits: RefCell::default(),
            reads: RefCell::default(),
            logs: RefCell::default(),
            link_up,
            read_ok,
        }
    }

    fn run(&self, ledger: &Mutex<Ledger>) -> Flushed {
        flush_done_unread(
            ledger,
            &FlushDeps {
                notify: &|h, d| self.notices.borrow_mut().push((h.to_vec(), d.to_vec())),
                wait_link: &|t| {
                    self.waits.borrow_mut().push(t);
                    self.link_up
                },
                mark_read: &|ids| {
                    self.reads.borrow_mut().push(ids.to_vec());
                    if self.read_ok {
                        Ok(())
                    } else {
                        Err("링크가 없다".into())
                    }
                },
                now: &|| 1_000,
                log: &|l| self.logs.borrow_mut().push(l.to_string()),
            },
            Duration::from_secs(10),
        )
    }
}

/// 읽음 처리에 실패한 entry 를 든 장부.
fn ledger_with_done(ids: &[i64]) -> Mutex<Ledger> {
    let mut l = Ledger::new(&[], 0);
    l.mark_read_result(ids, false, 10);
    Mutex::new(l)
}

#[test]
fn nothing_left_does_not_wait_or_notify() {
    let fx = Fx::new(true, true);
    let ledger = Mutex::new(Ledger::new(&[], 0));
    assert_eq!(fx.run(&ledger), Flushed::Nothing);
    assert!(fx.notices.borrow().is_empty());
    assert!(
        fx.waits.borrow().is_empty(),
        "남은 것이 없으면 기다리지 않는다"
    );
    assert!(fx.reads.borrow().is_empty());
}

#[test]
fn reads_once_the_link_is_back() {
    let fx = Fx::new(true, true);
    let ledger = ledger_with_done(&[7, 9]);
    assert_eq!(fx.run(&ledger), Flushed::Read(2));
    assert_eq!(*fx.notices.borrow(), vec![(vec![], vec![7, 9])]);
    assert_eq!(*fx.waits.borrow(), vec![Duration::from_secs(10)]);
    assert_eq!(*fx.reads.borrow(), vec![vec![7, 9]]);
    assert!(
        ledger.lock().unwrap().done_entries().is_empty(),
        "읽음 처리된 것은 장부에서 빠진다"
    );
}

#[test]
fn link_never_opens_leaves_them_but_notice_is_rewritten() {
    let fx = Fx::new(false, true);
    let ledger = ledger_with_done(&[7]);
    assert_eq!(fx.run(&ledger), Flushed::Left(1));
    // 통지는 끈끈하다 — 링크가 나중에 열리면 이 목록으로 나간다.
    assert_eq!(*fx.notices.borrow(), vec![(vec![], vec![7])]);
    assert!(
        fx.reads.borrow().is_empty(),
        "링크가 없으면 읽음 처리를 부르지 않는다"
    );
    assert_eq!(ledger.lock().unwrap().done_entries(), vec![7]);
    assert_eq!(fx.logs.borrow().len(), 1);
}

#[test]
fn read_failing_again_keeps_them() {
    let fx = Fx::new(true, false);
    let ledger = ledger_with_done(&[7]);
    assert_eq!(fx.run(&ledger), Flushed::Left(1));
    assert_eq!(*fx.reads.borrow(), vec![vec![7]]);
    assert_eq!(ledger.lock().unwrap().done_entries(), vec![7]);
}

#[test]
fn handed_over_done_entries_are_flushed_too() {
    // 앞 세대가 넘긴 끝난 entry(`HARKROOM_HANDOVER_DONE`)도 장부에는 같은 「읽음 남음」이다.
    let fx = Fx::new(true, true);
    let ledger = Mutex::new(Ledger::new(&[3], 0));
    assert_eq!(fx.run(&ledger), Flushed::Read(1));
    assert_eq!(*fx.reads.borrow(), vec![vec![3]]);
}
