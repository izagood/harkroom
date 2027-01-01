//! 정본 `test/mentionScheduler.test.ts` 의 admit 판정 대조(유예·스레드·임대·자리·묶음·고아).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use serde_json::json;

struct Claim(Arc<AtomicUsize>, Option<String>);
impl ThreadClaimHandle for Claim {
    fn release(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn work(&self) -> Option<&str> {
        self.1.as_deref()
    }
}

#[derive(Default)]
struct Fake {
    now: u64,
    held: HashSet<i64>,
    controlled: HashMap<String, Option<String>>,
    defer_result: Option<DeferResult>,
    warned: Vec<String>,
    busy: HashSet<String>,
    reserved: Vec<String>,
    /// 예약 순간 인터랙티브가 끼어든 스레드(`reserve_mention` 이 거절).
    reserve_refused: HashSet<String>,
    notices: Vec<(String, AdmitNotice)>,
    fails: Vec<String>,
    claims: Option<ClaimMode>,
    /// 앵커별 임대 답(없으면 `claims`).
    claim_by_root: HashMap<String, ClaimMode>,
    /// 서버에 물은 앵커(하나씩이든 한꺼번에든 물은 순서대로).
    claim_asked: Vec<String>,
    /// 한꺼번에 잡기로 온 묶음.
    claim_batches: Vec<Vec<String>>,
    /// 한꺼번에 잡은 직후 인터랙티브가 끼어든 스레드(레지스트리가 바빠진다).
    busy_after_batch: HashSet<String>,
    claim_releases: Arc<AtomicUsize>,
    slot: Option<SlotOutcome>,
    /// 턴 자리를 물은 횟수.
    slot_asked: usize,
    /// 실행 조합 거절 통지(앵커, 부름, 코드).
    refusals: Vec<(String, String, String)>,
    refusal_fails: bool,
    slot_releases: Vec<String>,
    /// 자리를 물을 때 실은 `keepFree`(물은 순서대로).
    keep_free: Vec<Option<u32>>,
    started: Vec<String>,
    read: Vec<Vec<i64>>,
    read_fails: bool,
    launches: Rc<RefCell<Vec<Launched>>>,
    /// P2a C 스위치.
    work_key: bool,
    /// 임대에 실은 글 → 서버가 정한 작업(없으면 스레드 전체).
    work_by_cause: HashMap<String, String>,
    /// 임대에 실은 글(물은 순서대로).
    claim_causes: Vec<Option<String>>,
    /// 띄운 턴의 턴 키.
    launch_keys: Vec<String>,
}

/// (대표 id, 시도, 묶인 수, 임대 쥠, 자리 쥠)
type Launched = (i64, u32, usize, bool, bool);

#[derive(Clone, Copy)]
enum ClaimMode {
    Busy,
    Grant,
}

impl AdmitDeps for Fake {
    fn now(&self) -> u64 {
        self.now
    }
    fn held_entry_ids(&self) -> HashSet<i64> {
        self.held.clone()
    }
    fn attention_active(&mut self, _: &str) -> bool {
        false
    }
    fn control_of(&self, key: &str) -> Option<ThreadControl> {
        self.controlled.get(key).map(|h| ThreadControl {
            opened_by_handle: h.clone(),
        })
    }
    fn defer(&mut self, _: &str, _: i64, _: i64, _: u64) -> DeferResult {
        self.defer_result.clone().expect("defer result")
    }
    fn mark_warned(&mut self, key: &str) {
        self.warned.push(key.into());
    }
    fn registry_busy(&self, key: &str) -> bool {
        self.busy.contains(key)
    }
    fn reserve_mention(&mut self, key: &str) -> Option<MentionReservation> {
        if self.reserve_refused.contains(key) {
            return None;
        }
        self.reserved.push(key.into());
        Some(MentionReservation::detached())
    }
    fn notice(&mut self, _: &str, anchor: &str, n: &AdmitNotice) -> Result<(), String> {
        self.notices.push((anchor.into(), n.clone()));
        Ok(())
    }
    fn fail(&mut self, _: &str, _: &str, body: &str, _: &str, _: &str) -> Result<(), String> {
        self.fails.push(body.into());
        Err("down".into())
    }
    fn fail_refused(
        &mut self,
        _: &str,
        anchor: &str,
        mention_id: &str,
        code: &str,
    ) -> Result<(), String> {
        self.refusals
            .push((anchor.into(), mention_id.into(), code.into()));
        if self.refusal_fails {
            return Err("down".into());
        }
        Ok(())
    }
    fn hold_claims(&mut self, wants: &[ClaimWant]) -> Vec<ClaimHold> {
        self.claim_batches
            .push(wants.iter().map(|w| w.anchor.clone()).collect());
        let holds = wants
            .iter()
            .map(|w| self.hold_claim(&w.channel, &w.anchor, w.cause.as_deref()))
            .collect();
        let late = std::mem::take(&mut self.busy_after_batch);
        self.busy.extend(late);
        holds
    }
    fn hold_claim(&mut self, _: &str, anchor: &str, cause: Option<&str>) -> ClaimHold {
        self.claim_asked.push(anchor.into());
        self.claim_causes.push(cause.map(str::to_owned));
        let work = cause.and_then(|c| self.work_by_cause.get(c).cloned());
        match self.claim_by_root.get(anchor).copied().or(self.claims) {
            None => ClaimHold::NotConfigured,
            Some(ClaimMode::Busy) => ClaimHold::Busy,
            Some(ClaimMode::Grant) => {
                ClaimHold::Held(Box::new(Claim(self.claim_releases.clone(), work)))
            }
        }
    }
    fn work_key_on(&self) -> bool {
        self.work_key
    }
    fn acquire_slot(&mut self, _: &str, keep_free: Option<u32>) -> Option<SlotOutcome> {
        self.slot_asked += 1;
        self.keep_free.push(keep_free);
        self.slot
    }
    fn release_slot(&mut self, key: &str) {
        self.slot_releases.push(key.into());
    }
    fn turn_started(&mut self, key: &str, _: &str) {
        self.started.push(key.into());
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.read.push(ids.to_vec());
        if self.read_fails {
            Err("timeout".into())
        } else {
            Ok(())
        }
    }
    fn launch(&mut self, l: Launch) {
        self.launch_keys.push(l.thread_key.clone());
        self.launches.borrow_mut().push((
            l.lead_id(),
            l.tried,
            l.bundled.len(),
            l.claim.is_some(),
            l.slot_held,
        ));
    }
}

fn human_ctx() -> BatchContext {
    let mut ctx = BatchContext::default();
    ctx.human_ids.insert("u1".into());
    ctx.agent_ids.insert("a1".into());
    ctx
}

fn msg(id: &str, author: &str, root: &str) -> Value {
    json!({ "id": id, "seq": 7, "channelId": "c", "threadRootId": root, "authorId": author, "kind": "user", "body": "hi" })
}

fn batch(entries: Vec<Value>, messages: Vec<Value>) -> Value {
    json!({ "entries": entries, "messages": messages })
}

fn ent(id: i64, mid: &str) -> Value {
    json!({ "id": id, "messageId": mid, "reason": "mention" })
}

#[test]
fn starts_one_turn_and_registers_before_launch() {
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        ..Fake::default()
    };
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(
        out,
        AdmitOutcome {
            started: 1,
            deferred: 0,
            blocked: 0
        }
    );
    assert_eq!(f.reserved, vec!["c/r"]);
    assert_eq!(f.started, vec!["c/r"]);
    assert_eq!(*f.launches.borrow(), vec![(1, 1, 0, false, false)]);
    assert!(l.thread_in_flight("c/r"));
    assert_eq!(l.holding_entries(), vec![1]);
    // 같은 entry 가 묵은 배치로 다시 와도 도는 중이라 막힌다.
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.blocked, 1);
    assert_eq!(f.launches.borrow().len(), 1);
}

#[test]
fn orphan_is_marked_read_and_failure_surfaces() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    let b = batch(vec![ent(9, "gone")], vec![]);
    assert!(admit(&mut l, &mut f, &b, &human_ctx()).is_ok());
    assert_eq!(f.read, vec![vec![9]]);
    f.read_fails = true;
    assert_eq!(
        admit(&mut l, &mut f, &b, &human_ctx()),
        Err("timeout".into())
    );
}

#[test]
fn bg_round_entry_without_a_round_is_marked_read_not_launched() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    // 사유 bg_round 인데 meta.bgRound 가 없다 — 보통 멘션 턴으로 뜨면 안 된다.
    let bad = json!({ "id": 3, "messageId": "m1", "reason": "bg_round" });
    let b = batch(vec![bad], vec![msg("m1", "a1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.started, 0);
    assert!(f.launches.borrow().is_empty());
    assert!(f.reserved.is_empty());
    assert_eq!(f.read, vec![vec![3]]);
    // 회차가 있으면 띄운다.
    let mut good = msg("m2", "a1", "r2");
    good["meta"] = json!({ "bgRound": { "jobId": "j1", "kind": "cleanup" } });
    let b = batch(
        vec![json!({ "id": 4, "messageId": "m2", "reason": "bg_round" })],
        vec![good],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.started, 1);
}

#[test]
fn controlled_thread_defers_with_one_notice_and_warns_at_limit() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    f.controlled.insert("c/r".into(), Some("jae".into()));
    f.defer_result = Some(DeferResult {
        should_notify: true,
        pending: 3,
        held_ms: 0,
        warned: false,
    });
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(
        out,
        AdmitOutcome {
            started: 0,
            deferred: 1,
            blocked: 0
        }
    );
    assert_eq!(
        f.notices,
        vec![(
            "r".into(),
            AdmitNotice::Controlled {
                handle: "jae".into(),
                pending: 3
            }
        )]
    );
    // 경고 발화가 실패해도 먼저 적었으므로 다시 시도하지 않는다.
    assert_eq!(f.warned, vec!["c/r"]);
    assert_eq!(f.fails.len(), 1);
    assert!(f.fails[0].starts_with("jae 의 조종이 1분째"));
    assert!(f.launches.borrow().is_empty());
    // 시도로 세지 않는다.
    assert!(l.attempt(1).is_none());
}

#[test]
fn control_without_handle_says_owner_and_no_warn_below_limit() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    f.controlled.insert("c/r".into(), None);
    f.defer_result = Some(DeferResult {
        should_notify: false,
        pending: 1,
        held_ms: DEFER_WARN_MS as i64 - 1,
        warned: false,
    });
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert!(f.notices.is_empty());
    assert!(f.warned.is_empty());
    assert_eq!(
        control_held_notice("책임자", 2, 90_000).split(' ').next(),
        Some("책임자")
    );
    assert!(control_held_notice("x", 2, 90_000).contains("2분째"));
}

#[test]
fn busy_thread_notices_humans_once_but_not_agents() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    f.busy.insert("c/r".into());
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2")],
        vec![msg("m1", "u1", "r"), msg("m2", "a1", "r")],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.blocked, 2);
    assert_eq!(f.notices, vec![("r".into(), AdmitNotice::BlockedByTurn)]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.notices.len(), 1);
    // 명단을 모르면 알리지 않는다.
    let mut l2 = Ledger::default();
    let mut f2 = Fake::default();
    f2.busy.insert("c/r".into());
    admit(&mut l2, &mut f2, &b, &BatchContext::default()).unwrap();
    assert!(f2.notices.is_empty());
}

#[test]
fn claim_busy_blocks_and_full_slot_releases_claim() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Busy),
        ..Fake::default()
    };
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    assert_eq!(admit(&mut l, &mut f, &b, &human_ctx()).unwrap().blocked, 1);
    f.claims = Some(ClaimMode::Grant);
    f.slot = Some(SlotOutcome::Full);
    assert_eq!(admit(&mut l, &mut f, &b, &human_ctx()).unwrap().blocked, 1);
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), 1);
    assert!(l.attempt(1).is_none());
    f.slot = Some(SlotOutcome::Granted);
    assert_eq!(admit(&mut l, &mut f, &b, &human_ctx()).unwrap().started, 1);
    assert_eq!(*f.launches.borrow(), vec![(1, 1, 0, true, true)]);
}

#[test]
fn release_holds_frees_claim_slot_once() {
    let releases = Arc::new(AtomicUsize::new(0));
    let mut launch = Launch {
        lead_entry: ent(1, "m1"),
        lead_mention: msg("m1", "u1", "r"),
        bundled: vec![],
        anchor: "r".into(),
        thread_key: "c/r".into(),
        tried: 1,
        claim: Some(Box::new(Claim(releases.clone(), None))),
        slot_held: true,
        reservation: None,
    };
    let mut slots = Vec::new();
    let mut ended = Vec::new();
    launch.release_holds(&mut |k| slots.push(k.to_string()), &mut |k, m| {
        ended.push(format!("{k}:{m}"))
    });
    launch.release_holds(&mut |k| slots.push(k.to_string()), &mut |_, _| {});
    assert_eq!(releases.load(Ordering::SeqCst), 1);
    assert_eq!(slots, vec!["c/r"]);
    assert_eq!(ended, vec!["c/r:m1"]);
}

#[test]
fn same_human_mentions_bundle_into_newest_lead() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3")],
        vec![
            msg("m1", "u1", "r"),
            msg("m2", "u1", "r"),
            msg("m3", "u1", "r"),
        ],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    // 첫 entry 가 묶음을 띄우고, 나머지는 도는 중이라 막힌다.
    assert_eq!(
        out,
        AdmitOutcome {
            started: 1,
            deferred: 0,
            blocked: 2
        }
    );
    assert_eq!(*f.launches.borrow(), vec![(3, 1, 2, false, false)]);
    assert_eq!(l.finish_ids(3), vec![1, 2, 3]);
}

#[test]
fn held_by_previous_generation_is_not_mine() {
    let mut l = Ledger::default();
    let mut f = Fake::default();
    f.held.insert(1);
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    assert_eq!(admit(&mut l, &mut f, &b, &human_ctx()).unwrap().blocked, 1);
    assert!(f.launches.borrow().is_empty());
}

#[test]
fn done_unread_is_reread_without_turn() {
    let mut l = Ledger::new(&[5], 0);
    let mut f = Fake::default();
    let b = batch(vec![ent(5, "m5")], vec![msg("m5", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out, AdmitOutcome::default());
    assert_eq!(f.read, vec![vec![5]]);
    assert!(l.done_entries().is_empty());
    // 읽음까지 끝났으니 다시 와도 아무것도 하지 않는다.
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.read.len(), 1);
    assert!(f.launches.borrow().is_empty());
}

/// security ②(run_one 연결): 같은 글을 가리키는 **다른** entry(고쳐 다시 부름 등)도 앞 실행이 도는 동안 띄우지 않는다 —
/// 글의 스레드 열쇠가 같아 장부가 막는다. 그래서 같은 mention_id 의 [중단] 자리는 동시에 둘이 열리지 않는다.
#[test]
fn second_entry_for_same_message_is_blocked_while_running() {
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        ..Fake::default()
    };
    let first = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    assert_eq!(
        admit(&mut l, &mut f, &first, &human_ctx()).unwrap().started,
        1
    );
    let second = batch(vec![ent(2, "m1")], vec![msg("m1", "u1", "r")]);
    let out = admit(&mut l, &mut f, &second, &human_ctx()).unwrap();
    assert_eq!(out.started, 0);
    assert_eq!(out.blocked, 1);
    assert_eq!(f.launches.borrow().len(), 1);
}

#[test]
fn interactive_racing_in_before_reserve_blocks_and_releases_holds() {
    // `control_of` 판정 뒤 예약 전에 인터랙티브가 등록됐다 — 장부에 적지 않고 임대·자리를 놓고 막힘으로 센다.
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        claims: Some(ClaimMode::Grant),
        slot: Some(SlotOutcome::Granted),
        ..Fake::default()
    };
    f.reserve_refused.insert("c/r".into());
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(
        out,
        AdmitOutcome {
            started: 0,
            deferred: 0,
            blocked: 1
        }
    );
    assert!(f.launches.borrow().is_empty());
    assert!(f.started.is_empty());
    assert!(!l.thread_in_flight("c/r"));
    assert_eq!(f.slot_releases, vec!["c/r"]);
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), 1);
}

/// 서로 다른 스레드의 임대는 한 묶음으로 잡는다 — 거절이 섞여도 잡힌 것만 띄우고, 스레드마다 한 번만 묻는다.
#[test]
fn distinct_threads_are_claimed_in_one_batch_and_refusals_only_block_their_own() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Grant),
        ..Fake::default()
    };
    f.claim_by_root.insert("r2".into(), ClaimMode::Busy);
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3"), ent(4, "m4")],
        vec![
            msg("m1", "u1", "r1"),
            msg("m2", "u1", "r2"),
            msg("m3", "u1", "r3"),
            // 거절된 스레드의 두 번째 글(다른 사람) — 다시 묻지 않는다.
            msg("m4", "a1", "r2"),
        ],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(
        out,
        AdmitOutcome {
            started: 2,
            deferred: 0,
            blocked: 2
        }
    );
    assert_eq!(f.claim_batches, vec![vec!["r1", "r2", "r3"]]);
    assert_eq!(f.claim_asked, vec!["r1", "r2", "r3"], "스레드마다 한 번");
    assert_eq!(
        *f.launches.borrow(),
        vec![(1, 1, 0, true, false), (3, 1, 0, true, false)]
    );
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), 0);
}

/// 스레드가 하나면 묶지 않고 전처럼 제 차례에 잡는다. 남이 쥔 스레드의 글이 여럿이어도 한 폴에 한 번만 묻는다.
#[test]
fn a_single_thread_is_claimed_in_turn_and_asked_once_per_poll() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Busy),
        ..Fake::default()
    };
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3")],
        vec![
            msg("m1", "u1", "r"),
            msg("m2", "a1", "r"),
            msg("m3", "u1", "r"),
        ],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.blocked, 3);
    assert!(f.claim_batches.is_empty());
    assert_eq!(f.claim_asked, vec!["r"]);
    // 다음 폴에는 다시 묻는다 — 남이 놓았는지는 서버만 안다.
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.claim_asked, vec!["r", "r"]);
}

/// 이 프로세스가 돌리고 있는 스레드는 서버에 묻지 않는다. 그 턴이 끝나면 다시 잡는다.
#[test]
fn a_running_thread_is_not_claimed_until_its_turn_ends() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Grant),
        ..Fake::default()
    };
    let first = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r1")]);
    assert_eq!(
        admit(&mut l, &mut f, &first, &human_ctx()).unwrap().started,
        1
    );
    assert_eq!(f.claim_asked, vec!["r1"]);

    // r1 이 도는 동안: 도는 entry(1)·같은 스레드의 새 글(2)은 묻지 않고, 다른 스레드 둘만 한 묶음으로 잡는다.
    let second = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3"), ent(4, "m4")],
        vec![
            msg("m1", "u1", "r1"),
            msg("m2", "u1", "r1"),
            msg("m3", "u1", "r2"),
            msg("m4", "u1", "r3"),
        ],
    );
    let out = admit(&mut l, &mut f, &second, &human_ctx()).unwrap();
    assert_eq!((out.started, out.blocked), (2, 2));
    assert_eq!(f.claim_batches, vec![vec!["r2", "r3"]]);
    assert_eq!(
        f.claim_asked,
        vec!["r1", "r2", "r3"],
        "도는 r1 은 다시 묻지 않는다"
    );

    // r1 의 턴이 끝났다(읽음 처리는 아직) — 같은 스레드의 새 글은 다시 잡아 띄운다.
    l.release(1, "c/r1");
    let third = batch(vec![ent(2, "m2")], vec![msg("m2", "u1", "r1")]);
    assert_eq!(
        admit(&mut l, &mut f, &third, &human_ctx()).unwrap().started,
        1
    );
    assert_eq!(f.claim_asked, vec!["r1", "r2", "r3", "r1"]);
}

/// 미리 잡은 뒤 그 스레드에 인터랙티브가 끼어들면 띄우지 않고, 잡아 둔 임대는 놓는다.
#[test]
fn a_prefetched_claim_that_is_not_used_is_released() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Grant),
        ..Fake::default()
    };
    f.busy_after_batch.insert("c/r2".into());
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2")],
        vec![msg("m1", "u1", "r1"), msg("m2", "u1", "r2")],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((out.started, out.blocked), (1, 1));
    assert_eq!(*f.launches.borrow(), vec![(1, 1, 0, true, false)]);
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), 1, "안 쓴 r2 임대");
    assert_eq!(f.claim_asked, vec!["r1", "r2"]);
}

/// 조종 중·백오프 중인 entry 는 미리 잡는 묶음에 넣지 않는다.
#[test]
fn controlled_and_backing_off_entries_are_left_out_of_the_batch() {
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        claims: Some(ClaimMode::Grant),
        ..Fake::default()
    };
    f.controlled.insert("c/r1".into(), None);
    f.defer_result = Some(DeferResult {
        should_notify: false,
        pending: 1,
        held_ms: 0,
        warned: false,
    });
    // entry 2 는 한 번 실패해 백오프 중이다.
    let tried = l.start(&[2], "c/r2");
    assert!(l.retry_later(2, tried, 1_000));
    l.release(2, "c/r2");
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3"), ent(4, "m4")],
        vec![
            msg("m1", "u1", "r1"),
            msg("m2", "u1", "r2"),
            msg("m3", "u1", "r3"),
            msg("m4", "u1", "r4"),
        ],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((out.started, out.deferred, out.blocked), (2, 1, 1));
    assert_eq!(f.claim_batches, vec![vec!["r3", "r4"]]);
    assert_eq!(f.claim_asked, vec!["r3", "r4"]);
}

#[test]
fn refused_slot_closes_the_mention_with_one_notice_and_never_asks_again() {
    let mut l = Ledger::default();
    let mut f = Fake {
        claims: Some(ClaimMode::Grant),
        slot: Some(SlotOutcome::Refused("combo_pool_unknown")),
        ..Fake::default()
    };
    // 같은 스레드의 멘션 둘 + 다른 스레드 하나.
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2"), ent(3, "m3")],
        vec![
            msg("m1", "u1", "r"),
            msg("m2", "u1", "r"),
            msg("m3", "u1", "r2"),
        ],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((out.started, out.blocked), (0, 0));
    assert!(f.launches.borrow().is_empty());
    // 스레드마다 통지 하나·자리 물음 하나. 통지에는 코드만 간다.
    assert_eq!(
        f.refusals,
        vec![
            ("r".into(), "m1".into(), "combo_pool_unknown".into()),
            ("r2".into(), "m3".into(), "combo_pool_unknown".into())
        ]
    );
    assert_eq!(f.slot_asked, 2);
    assert_eq!(f.read, vec![vec![1, 2, 3]]);
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), 2);
    assert!(l.attempt(1).is_none());
    // 다음 폴에 같은 entry 가 또 와도 자리를 다시 묻지 않고 통지도 다시 내지 않는다.
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((f.slot_asked, f.refusals.len()), (2, 2));
}

#[test]
fn refused_slot_stays_closed_when_notice_and_mark_read_fail() {
    let mut l = Ledger::default();
    let mut f = Fake {
        slot: Some(SlotOutcome::Refused("combo_not_allowed")),
        refusal_fails: true,
        read_fails: true,
        ..Fake::default()
    };
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((f.slot_asked, f.refusals.len()), (1, 1));
    // 읽음 처리가 실패했어도 다음 폴은 읽음 처리만 다시 한다.
    f.read_fails = false;
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((f.slot_asked, f.refusals.len()), (1, 1));
    assert_eq!(f.read.last(), Some(&vec![1]));
    assert!(f.launches.borrow().is_empty());
}

#[test]
fn only_turns_people_called_may_take_the_last_slot() {
    let ctx = human_ctx();
    let human = msg("m1", "u1", "r");
    let mention = ent(1, "m1");
    assert_eq!(slot_keep_free(&mention, &human, &ctx), None);
    // 사람 글이라도 답글·DM 사유는 같다.
    let dm = json!({ "id": 1, "messageId": "m1", "reason": "dm" });
    assert_eq!(slot_keep_free(&dm, &human, &ctx), None);
    // 에이전트가 부른 턴·예약·위임 결말은 마지막 칸을 남긴다.
    let agent = msg("m2", "a1", "r");
    assert_eq!(slot_keep_free(&mention, &agent, &ctx), Some(1));
    let wake = json!({ "id": 2, "messageId": "m2", "reason": "wake" });
    assert_eq!(slot_keep_free(&wake, &agent, &ctx), Some(1));
    let followup = json!({ "id": 2, "messageId": "m2", "reason": "delegation_followup" });
    assert_eq!(slot_keep_free(&followup, &agent, &ctx), Some(1));
    // 자동화가 사람 이름으로 낸 글·사람 계정의 시스템 줄은 사람 턴이 아니다.
    let mut automation = msg("m3", "u1", "r");
    automation["meta"] = json!({ "automation": { "id": "x" } });
    assert_eq!(slot_keep_free(&mention, &automation, &ctx), Some(1));
    let mut system = msg("m4", "u1", "r");
    system["kind"] = json!("system");
    assert_eq!(slot_keep_free(&mention, &system, &ctx), Some(1));
    // 정리 회차는 사람 글에 붙어도 남긴다.
    let bg = json!({ "id": 5, "messageId": "m1", "reason": "bg_round" });
    assert_eq!(slot_keep_free(&bg, &human, &ctx), Some(1));
}

#[test]
fn a_card_a_person_answered_counts_as_a_person_calling() {
    let ctx = human_ctx();
    let answered = json!({ "id": 1, "messageId": "k1", "reason": "ask_answered" });
    let mut card = msg("k1", "a1", "r");
    card["meta"] = json!({ "ask": { "answeredBy": "u1", "answeredWith": "a" } });
    assert_eq!(slot_keep_free(&answered, &card, &ctx), None);
    card["meta"] = json!({ "ask": { "answeredBy": "a1", "answeredWith": "a" } });
    assert_eq!(slot_keep_free(&answered, &card, &ctx), Some(1));
    card["meta"] = json!({ "ask": { "closedReason": "superseded" } });
    assert_eq!(slot_keep_free(&answered, &card, &ctx), Some(1));
}

#[test]
fn unknown_roster_does_not_hold_back_a_slot() {
    let agent = msg("m2", "a1", "r");
    assert_eq!(
        slot_keep_free(&ent(1, "m2"), &agent, &BatchContext::default()),
        None
    );
}

#[test]
fn admit_asks_for_the_slot_with_the_reservation_of_its_cause() {
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        slot: Some(SlotOutcome::Granted),
        ..Fake::default()
    };
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2")],
        vec![msg("m1", "u1", "r1"), msg("m2", "a1", "r2")],
    );
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.keep_free, vec![None, Some(1)]);
}

// ── P2a C 턴 키(작업) ──

fn work_fake() -> Fake {
    Fake {
        now: 1_000,
        claims: Some(ClaimMode::Grant),
        work_key: true,
        ..Fake::default()
    }
}

#[test]
fn work_key_off_sends_no_cause_and_keeps_thread_keys() {
    // 꺼짐 골든: 임대에 글을 싣지 않고, 턴 키·예약·자리·장부 열쇠가 모두 스레드 키다.
    let mut l = Ledger::default();
    let mut f = Fake {
        now: 1_000,
        claims: Some(ClaimMode::Grant),
        ..Fake::default()
    };
    f.work_by_cause.insert("m1".into(), "w1".into());
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.claim_causes, vec![None]);
    assert_eq!(f.launch_keys, vec!["c/r"]);
    assert_eq!(f.reserved, vec!["c/r"]);
    assert!(l.thread_in_flight("c/r"));
}

#[test]
fn work_key_on_keys_the_turn_by_the_server_work() {
    let mut l = Ledger::default();
    let mut f = work_fake();
    f.work_by_cause.insert("m1".into(), "w1".into());
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.claim_causes, vec![Some("m1".to_string())]);
    assert_eq!(f.launch_keys, vec!["c/r#w1"]);
    assert_eq!(f.reserved, vec!["c/r#w1"]);
    assert_eq!(f.started, vec!["c/r#w1"]);
    assert!(l.thread_in_flight("c/r#w1"));
    assert!(!l.thread_in_flight("c/r"));
}

#[test]
fn work_key_on_unrouted_falls_back_to_the_thread_key() {
    // 서버가 작업을 못 정했다(라우팅 전) — 스레드 전체 열쇠로 지금처럼 돈다.
    let mut l = Ledger::default();
    let mut f = work_fake();
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.launch_keys, vec!["c/r"]);
}

#[test]
fn work_key_on_two_works_in_one_thread_run_side_by_side() {
    let mut l = Ledger::default();
    let mut f = work_fake();
    f.work_by_cause.insert("m1".into(), "w1".into());
    f.work_by_cause.insert("m2".into(), "w2".into());
    // 다른 사람 둘(묶이지 않게) — 묶음은 작업 턴에서 어차피 끈다.
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2")],
        vec![msg("m1", "u1", "r"), msg("m2", "u1", "r")],
    );
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.started, 2);
    assert_eq!(f.launch_keys, vec!["c/r#w1", "c/r#w2"]);
    // 작업 턴은 묶지 않는다.
    assert!(f.launches.borrow().iter().all(|l| l.2 == 0));
    // 새 배치의 다른 작업 글은 도는 w1·w2 와 섞이지 않고 뜬다.
    f.work_by_cause.insert("m3".into(), "w3".into());
    let b = batch(vec![ent(3, "m3")], vec![msg("m3", "u1", "r")]);
    assert_eq!(admit(&mut l, &mut f, &b, &human_ctx()).unwrap().started, 1);
    assert_eq!(f.launch_keys.last().unwrap(), "c/r#w3");
}

#[test]
fn work_key_on_same_work_or_thread_wide_waits_for_the_running_turn() {
    let mut l = Ledger::default();
    let mut f = work_fake();
    f.work_by_cause.insert("m1".into(), "w1".into());
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    let releases = f.claim_releases.load(Ordering::SeqCst);
    // 같은 작업 — 막히고 잡은 임대는 놓는다.
    f.work_by_cause.insert("m2".into(), "w1".into());
    let b = batch(vec![ent(2, "m2")], vec![msg("m2", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((out.started, out.blocked), (0, 1));
    assert_eq!(f.claim_releases.load(Ordering::SeqCst), releases + 1);
    // 작업을 못 정한 글(스레드 전체) — 작업 턴이 도는 동안 섞지 않는다.
    let b = batch(vec![ent(3, "m3")], vec![msg("m3", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!((out.started, out.blocked), (0, 1));
    assert_eq!(f.launch_keys, vec!["c/r#w1"]);
}

#[test]
fn work_key_on_controlled_thread_defers_every_work() {
    // 사람이 스레드를 쥐었으면(인터랙티브) 어떤 작업도 기다린다 — 조종 판정은 스레드 키로 한다.
    let mut l = Ledger::default();
    let mut f = work_fake();
    f.work_by_cause.insert("m1".into(), "w1".into());
    f.controlled.insert("c/r".into(), Some("jb".into()));
    f.defer_result = Some(DeferResult {
        should_notify: false,
        pending: 1,
        held_ms: 0,
        warned: false,
    });
    let b = batch(vec![ent(1, "m1")], vec![msg("m1", "u1", "r")]);
    let out = admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(out.deferred, 1);
    assert!(f.claim_causes.is_empty());
    assert!(f.launch_keys.is_empty());
}

#[test]
fn work_key_on_prefetch_carries_each_cause() {
    let mut l = Ledger::default();
    let mut f = work_fake();
    f.work_by_cause.insert("m1".into(), "w1".into());
    f.work_by_cause.insert("m2".into(), "w2".into());
    let b = batch(
        vec![ent(1, "m1"), ent(2, "m2")],
        vec![msg("m1", "u1", "r1"), msg("m2", "u1", "r2")],
    );
    admit(&mut l, &mut f, &b, &human_ctx()).unwrap();
    assert_eq!(f.claim_batches.len(), 1);
    assert_eq!(
        f.claim_causes,
        vec![Some("m1".to_string()), Some("m2".to_string())]
    );
    assert_eq!(f.launch_keys, vec!["c/r1#w1", "c/r2#w2"]);
}
