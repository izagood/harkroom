//! 정본 `createMentionScheduler` 의 장부(B4-1b-2a) — admit 이 entry 를 거르는 순서, 재시도·관문·임대 대기 회계,
//! 끝난 entry 표, 같은 사람 멘션 묶기. 서버 호출·턴 띄우기·통지는 하지 않는다 — 그것은 B4-1b-2b 가 이 위에 얹는다.
//!
//! 시각은 모두 호출자가 준 `now`(ms)다. 정본의 `Map` 순회 순서(넣은 순)는 `done_entries` 에서만 밖으로 보이므로
//! 그 표만 넣은 순서를 지킨다.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;

use crate::mention_scheduler::{
    BLOCKED_NOTICED_MAX, BUNDLE_MAX_ENTRIES, BUNDLE_MAX_FAILURES, DONE_UNREAD_MAX_MS,
    GATE_REQUEUE_MAX, GATE_WAIT_MAX_MS, HELD_ELSEWHERE_RETRY_MS, LEASE_LONG_RETRY_MS,
    LEASE_LONG_WAIT_MAX_MS, LEASE_RETRY_MS, LEASE_WAIT_MAX_MS, ORPHAN_WAIT_MS, RECENTLY_DONE_MS,
    TIER_WAIT_MAX_MS, TIER_WAIT_RETRY_MS, backoff_for, is_plain_mention,
};
use crate::poll_loop::BatchContext;

/// 한 번에 묶어 싣는 본문 글자 수 상한(정본 `BUNDLE_MAX_CHARS = DELTA_MAX_CHARS / 2`, `prompt.ts` 60,000).
pub const BUNDLE_MAX_CHARS: usize = 30_000;
/// H6 — 임대와 맞추려 바로 다시 짓는 상한(항목별). 다시 지은 부품은 임대 값으로 지어지므로 보통 한 번이면 맞는다.
pub const REBUILD_FAST_MAX: u32 = 2;

/// 정본 `mentionAnchor` — 스레드 안이면 그 루트, 채널 최상위면 그 멘션 자신.
pub fn mention_anchor(mention: &Value) -> &str {
    mention
        .get("threadRootId")
        .and_then(Value::as_str)
        .or_else(|| mention.get("id").and_then(Value::as_str))
        .unwrap_or_default()
}

/// 정본 `SessionStore.threadKey`.
pub fn thread_key(channel_id: &str, thread_root_id: Option<&str>) -> String {
    format!("{channel_id}/{}", thread_root_id.unwrap_or("_root"))
}

/// 턴 키를 스레드 키와 작업으로 가르는 구분자. `/` 가 아니어야 한다 — 열쇠를 `/` 로 자르는 곳(오퍼레이터
/// `thread_of_key` 의 `rsplit_once('/')` 등)이 작업까지 뿌리로 읽는다.
pub const WORK_SEP: char = '#';

/// 턴 키(P2a C) — 작업이 있으면 `채널/뿌리#작업`, 없으면 스레드 키 그대로다(스위치가 꺼져 있으면 늘 없음 →
/// 지금 키와 한 글자도 다르지 않다). 세션·작업 폴더·턴 칸·임대가 이 키로 작업마다 나뉜다.
pub fn work_turn_key(thread_key: &str, work: Option<&str>) -> String {
    match work.filter(|w| !w.is_empty()) {
        Some(w) => format!("{thread_key}{WORK_SEP}{w}"),
        None => thread_key.to_string(),
    }
}

/// 턴 키 → 스레드 키(`#작업` 을 뗀다). 스레드 단위로 보는 곳(사람 제어·스레드 모델·고정 계정·표지)이 쓴다.
pub fn thread_of_turn_key(key: &str) -> &str {
    key.split_once(WORK_SEP).map_or(key, |(t, _)| t)
}

/// 두 턴 키가 한 러너 안에서 함께 설 수 없는가(P2a C). 같은 키이거나, 같은 스레드에서 한쪽이 스레드 전체(`''`)면 부딪친다 —
/// **`''` 와 작업을 섞어 쥐지 않는다.** 같은 스레드의 서로 다른 작업끼리는 부딪치지 않는다.
pub fn turn_keys_clash(a: &str, b: &str) -> bool {
    a == b
        || (thread_of_turn_key(a) == thread_of_turn_key(b)
            && (work_of_turn_key(a).is_none() || work_of_turn_key(b).is_none()))
}

/// 턴 키의 작업. 작업 없는 키(`''`, 스레드 전체)면 `None`.
pub fn work_of_turn_key(key: &str) -> Option<&str> {
    key.split_once(WORK_SEP)
        .map(|(_, w)| w)
        .filter(|w| !w.is_empty())
}

/// 멘션 줄 하나의 스레드 키(앵커 기준).
pub fn mention_thread_key(mention: &Value) -> String {
    let channel = mention
        .get("channelId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    thread_key(channel, Some(mention_anchor(mention)))
}

/// 항목별 시도 횟수·다음 시도 가능 시각·재시도 통지를 이미 했는가.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attempt {
    pub tried: u32,
    pub not_before: u64,
    pub noticed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateWait {
    pub config_dir: String,
    pub since: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateRequeue {
    pub count: u32,
    pub since: u64,
}

/// 임대와 어긋난 부품을 다시 짓는 판정([`Ledger::rebuild_wait`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebuildWait {
    /// 지금 이 몸통 안에서 바로 다시 짓는다 — 장부의 「도는 중」과 시도 수를 그대로 둔다.
    Now,
    /// 바로 짓기를 다 썼다 — 미뤘다가 다시 띄운다.
    Later,
    /// 시간 상한을 넘었다 — 호출자가 실패로 알린다.
    GiveUp,
}

/// admit 앞쪽 관문(스레드를 보기 전)의 판정.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreGate {
    /// 스레드 판정으로 넘어간다.
    Proceed,
    /// 이번 폴엔 띄우지 않는다(백오프·관문 대기·도는 중·이관 보류).
    Blocked,
    /// 아무것도 하지 않는다(끝내고 읽음까지 한 것).
    Skip,
    /// 턴 없이 읽음 처리만(관문 대기 상한을 넘김 — 정본 `orphans`).
    MarkRead,
    /// 끝났는데 읽음 처리만 남은 것 — 배치 끝에 한 번에 다시 읽음 처리(정본 `doneAgain`).
    DoneAgain,
}

/// 계정 관문 때문에 턴을 접었을 때의 판정.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateRequeueOutcome {
    /// 다시 띄운다(`queued` 면 표식이 지워진 뒤).
    Requeue { count: u32 },
    /// 안전판 — 더 띄우지 않고 읽음 처리한다.
    GiveUp { count: u32 },
}

/// 임대가 정해지기를 기다린 기록(항목별).
#[derive(Clone, Copy, Debug)]
struct LeaseWaiting {
    /// 첫 거절.
    since: u64,
    /// 마지막으로 물은 때.
    last: u64,
    /// 그때 정한 다음 물음까지의 간격.
    every: u64,
    /// 실제로 기다린 시간의 합 — 물음 사이가 간격보다 길었던 몫(같은 스레드의 다른 턴이 돈 시간)은 세지 않는다.
    waited: u64,
}

/// [`Ledger::lease_wait_long`] 의 답.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LongWait {
    /// 조용히 다시 묻는다.
    Quiet,
    /// 다시 묻되, 기다린다고 한 번 알린다.
    Tell,
    GiveUp,
}

/// 정본 `createMentionScheduler` 의 인메모리 표들.
#[derive(Debug, Default)]
pub struct Ledger {
    attempts: HashMap<i64, Attempt>,
    gate_waits: HashMap<i64, GateWait>,
    gate_requeues: HashMap<i64, GateRequeue>,
    lease_waits: HashMap<i64, LeaseWaiting>,
    /// 오래 기다린다고 이미 알린 항목 — 기다림이 새로 시작돼도 다시 알리지 않는다. 결말([`Self::settle`])에서 지운다.
    lease_long_told: HashSet<i64>,
    /// 자격 단계 기다림이 시작된 때(항목별) — `lease_waits` 와 따로 센다(상한이 다르다).
    tier_waits: HashMap<i64, u64>,
    /// H6 — 임대와 맞추려 바로 다시 지은 횟수(항목별). 상한을 넘으면 `lease_wait` 의 느린 길로 간다.
    rebuilds: HashMap<i64, u32>,
    in_flight_entries: HashSet<i64>,
    in_flight_threads: HashSet<String>,
    blocked_noticed: HashSet<i64>,
    blocked_noticed_order: VecDeque<i64>,
    /// 넣은 순서를 지킨다(`done_entries`).
    done_unread: Vec<(i64, u64)>,
    recently_done: HashMap<i64, u64>,
    bundles: HashMap<i64, Vec<i64>>,
    /// H12-B″ — 한도 표지 뒤 다시 띄우기를 이미 한 항목(항목당 1회). 결말([`Self::settle`])에서 지운다.
    quota_requeues: HashSet<i64>,
    /// 모델 서버에 닿지 못해 다른 자격·기기로 이미 넘긴 항목(항목당 1회). 한도 뒤 다시 띄우기([`Self::quota_requeues`])와 따로 둔다 —
    /// 구독 한도로 키에 넘어온 부름도 그 키의 서버에 닿지 못하면 한 번 더 넘길 수 있어야 한다.
    unreachable_requeues: HashSet<i64>,
    /// 모델 서버에 닿지 못한 횟수(항목별) — 다른 까닭의 시도(`Attempt::tried`)와 섞지 않는다.
    unreachable_seen: HashMap<i64, u32>,
    /// 429 로 기다린다고 이미 알린 항목 — 항목마다 한 번만 알린다.
    rate_limit_told: HashSet<i64>,
    /// 이 항목의 첫 턴이 뜬 때 — 429 로 얼마나 쥐었는지 잰다.
    began: HashMap<i64, u64>,
    /// 이어진 모델 거절 횟수(항목별) — 서버가 세어 주지 못할 때의 수. 다른 실패가 끼거나 결말이 나면 지운다.
    model_rejects: HashMap<i64, u32>,
}

impl Ledger {
    /// 앞 세대가 끝냈는데 읽음 처리만 못 한 entry(정본 `handoverDone`)는 처음부터 「끝났다」로 둔다 — 시각은 지금.
    pub fn new(handover_done: &[i64], now: u64) -> Self {
        let mut l = Self::default();
        for &id in handover_done {
            l.set_done_unread(id, now);
        }
        l
    }

    fn set_done_unread(&mut self, id: i64, at: u64) {
        if !self.done_unread.iter().any(|(i, _)| *i == id) {
            self.done_unread.push((id, at));
        }
    }

    fn is_done_unread(&self, id: i64) -> bool {
        self.done_unread.iter().any(|(i, _)| *i == id)
    }

    pub fn attempt(&self, id: i64) -> Option<Attempt> {
        self.attempts.get(&id).copied()
    }

    pub fn gate_wait(&self, id: i64) -> Option<&GateWait> {
        self.gate_waits.get(&id)
    }

    pub fn gate_requeue_of(&self, id: i64) -> Option<GateRequeue> {
        self.gate_requeues.get(&id).copied()
    }

    /// 정본 `pruneDoneUnread` — 상한을 넘긴 끝난 entry 를 표에서 지운다. 폴마다 한 번.
    pub fn prune(&mut self, now: u64) {
        self.done_unread
            .retain(|(_, since)| now.saturating_sub(*since) <= DONE_UNREAD_MAX_MS);
        self.recently_done
            .retain(|_, since| now.saturating_sub(*since) <= RECENTLY_DONE_MS);
    }

    /// admit 앞쪽 관문(정본 순서 그대로: 백오프 → 관문 대기 → 끝남·읽음 남음 → 최근 끝남 → 도는 중 → 이관 보류).
    /// `attention_active(configDir)` 는 그 계정의 관문 표식이 아직 있는가 — 실패는 「없음」으로 준다(정본 `.catch(() => false)`).
    pub fn pre_gate(
        &mut self,
        id: i64,
        now: u64,
        held: &HashSet<i64>,
        attention_active: &mut dyn FnMut(&str) -> bool,
    ) -> PreGate {
        // 관문 0: 실패 백오프 — 읽기만 한다. 증가는 모든 관문 뒤다.
        if self.attempts.get(&id).is_some_and(|r| r.not_before > now) {
            return PreGate::Blocked;
        }
        if let Some(gw) = self.gate_waits.get(&id) {
            if now.saturating_sub(gw.since) > GATE_WAIT_MAX_MS {
                self.gate_waits.remove(&id);
                self.gate_requeues.remove(&id);
                self.attempts.remove(&id);
                return PreGate::MarkRead;
            }
            if attention_active(&gw.config_dir) {
                return PreGate::Blocked;
            }
            self.gate_waits.remove(&id);
        }
        if self.is_done_unread(id) {
            return PreGate::DoneAgain;
        }
        if self.recently_done.contains_key(&id) {
            return PreGate::Skip;
        }
        if self.in_flight_entries.contains(&id) || held.contains(&id) {
            return PreGate::Blocked;
        }
        PreGate::Proceed
    }

    /// [`Ledger::pre_gate`] 가 이 entry 를 `Proceed` 로 넘길 것이 **확실한가** — 장부를 고치지 않고 본다(스레드 임대를
    /// 미리 한꺼번에 잡을 entry 를 고르는 데 쓴다). 관문 대기가 걸린 entry 는 판정이 표식 읽기에 달려 있어 `false` 로
    /// 준다 — 그 entry 는 미리 잡지 않고 제 차례에 잡는다.
    pub fn would_proceed(&self, id: i64, now: u64, held: &HashSet<i64>) -> bool {
        !(self.attempts.get(&id).is_some_and(|r| r.not_before > now)
            || self.gate_waits.contains_key(&id)
            || self.is_done_unread(id)
            || self.recently_done.contains_key(&id)
            || self.in_flight_entries.contains(&id)
            || held.contains(&id))
    }

    /// 이 프로세스 안에서 그 스레드에 턴을 띄우기로 이미 정했는가(정본 `inFlightThreads`). 레지스트리 판정은 호출자가 더한다.
    pub fn thread_in_flight(&self, key: &str) -> bool {
        self.in_flight_threads.contains(key)
    }

    /// P2a C — `key` 와 부딪치는 턴이 도는가([`turn_keys_clash`]). 작업 키가 없으면 [`Self::thread_in_flight`] 와 같다.
    pub fn turn_in_flight(&self, key: &str) -> bool {
        self.in_flight_threads
            .iter()
            .any(|k| turn_keys_clash(k, key))
    }

    /// 앞 턴 대기 통지를 이 entry 에 처음 하는가(entry 당 1회). 상한을 넘으면 오래된 것부터 잊는다.
    pub fn note_blocked(&mut self, id: i64) -> bool {
        if !self.blocked_noticed.insert(id) {
            return false;
        }
        self.blocked_noticed_order.push_back(id);
        while self.blocked_noticed.len() > BLOCKED_NOTICED_MAX {
            match self.blocked_noticed_order.pop_front() {
                Some(old) => {
                    self.blocked_noticed.remove(&old);
                }
                None => break,
            }
        }
        true
    }

    fn forget_blocked(&mut self, id: i64) {
        if self.blocked_noticed.remove(&id) {
            self.blocked_noticed_order.retain(|x| *x != id);
        }
    }

    /// 정본 `canJoinBundle` — 혼자서도 지금 뜰 수 있는 entry 인가(앞쪽 관문을 읽기만 한다).
    pub fn can_join_bundle(&self, id: i64, now: u64, held: &HashSet<i64>) -> bool {
        if self
            .attempts
            .get(&id)
            .is_some_and(|r| r.not_before > now || r.tried >= BUNDLE_MAX_FAILURES)
        {
            return false;
        }
        !self.gate_waits.contains_key(&id)
            && !self.is_done_unread(id)
            && !self.recently_done.contains_key(&id)
            && !self.in_flight_entries.contains(&id)
            && !held.contains(&id)
    }

    /// 정본 `bundleFor` — `entry` 와 한 턴으로 묶을 entry 들의 `batch.entries` 색인(오래된 순, 끝이 대표).
    /// 묶을 수 없으면 `[entry_idx]` 하나다.
    pub fn bundle_for(
        &self,
        batch: &Value,
        entry_idx: usize,
        ctx: &BatchContext,
        now: u64,
        held: &HashSet<i64>,
    ) -> Vec<usize> {
        let entries = batch
            .get("entries")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let Some(entry) = entries.get(entry_idx) else {
            return vec![entry_idx];
        };
        let Some(mention) = message_for(batch, entry) else {
            return vec![entry_idx];
        };
        let lead_id = entry_id(entry);
        if !is_plain_mention(entry, mention)
            || self.attempts.get(&lead_id).map_or(0, |a| a.tried) >= BUNDLE_MAX_FAILURES
        {
            return vec![entry_idx];
        }
        let author = mention.get("authorId").and_then(Value::as_str);
        let key = mention_thread_key(mention);
        let cause = entry.get("causeKey").filter(|v| !v.is_null());
        let author_is_human = author.is_some_and(|a| ctx.human_ids.contains(a));
        // 턴 임대는 대표 글 하나에서 나온다. 에이전트 글은 원인 키가 같을 때만, 키가 없으면 사람으로 확인된 글만 묶는다.
        let same_cause = |other: &Value| {
            let oc = other.get("causeKey").filter(|v| !v.is_null());
            if cause.is_some() || oc.is_some() {
                return cause == oc;
            }
            author_is_human
        };
        let mut group = vec![entry_idx];
        let mut chars = body_chars(mention);
        for (i, other) in entries.iter().enumerate() {
            if group.len() >= BUNDLE_MAX_ENTRIES {
                break;
            }
            let oid = entry_id(other);
            if oid <= lead_id {
                continue;
            }
            let Some(row) = message_for(batch, other) else {
                continue;
            };
            if row.get("authorId").and_then(Value::as_str) != author
                || !same_cause(other)
                || !is_plain_mention(other, row)
                || !self.can_join_bundle(oid, now, held)
            {
                continue;
            }
            if mention_thread_key(row) != key {
                continue;
            }
            // 본문을 다 싣지 못할 글은 넣지 않는다 — 안 실린 글을 읽음 처리하면 #1699 가 돌아온다.
            let len = body_chars(row);
            if chars + len > BUNDLE_MAX_CHARS {
                break;
            }
            chars += len;
            group.push(i);
        }
        group
    }

    /// 관문을 다 지난 묶음을 띄우기로 정한다 — 장부 등록은 동기적으로, 띄우기 전에. 돌려준 값은 대표의 이번 시도 번호.
    /// `group` 은 entry id(오래된 순, 끝이 대표).
    pub fn start(&mut self, group: &[i64], key: &str) -> u32 {
        let lead = *group.last().expect("group is never empty");
        if group.len() > 1 {
            self.bundles.insert(lead, group.to_vec());
            // 관문 재시도 횟수는 구성원의 최대값을 대표가 물려받는다.
            let heaviest = group
                .iter()
                .filter_map(|id| self.gate_requeues.get(id).copied())
                .max_by_key(|r| r.count);
            for id in group {
                self.gate_requeues.remove(id);
            }
            if let Some(h) = heaviest {
                self.gate_requeues.insert(lead, h);
            }
            // 한도 다시 띄우기를 쓴 구성원이 있으면 대표가 물려받는다 — 묶음으로 1회 상한을 비껴가지 않게.
            if group.iter().any(|id| self.quota_requeues.remove(id)) {
                self.quota_requeues.insert(lead);
            }
            if group.iter().any(|id| self.unreachable_requeues.remove(id)) {
                self.unreachable_requeues.insert(lead);
            }
            if let Some(n) = group
                .iter()
                .filter_map(|id| self.unreachable_seen.remove(id))
                .max()
            {
                self.unreachable_seen.insert(lead, n);
            }
            if group.iter().any(|id| self.rate_limit_told.remove(id)) {
                self.rate_limit_told.insert(lead);
            }
            if let Some(at) = group.iter().filter_map(|id| self.began.remove(id)).min() {
                self.began.insert(lead, at);
            }
        }
        for &id in group {
            self.in_flight_entries.insert(id);
            self.forget_blocked(id);
        }
        self.in_flight_threads.insert(key.to_string());
        // 유일한 증가 지점. `noticed` 를 보존한다 — 떨어뜨리면 entry 당 1회 통지 약속이 깨진다.
        let prior = self
            .attempts
            .get(&lead)
            .copied()
            .or_else(|| group.iter().find_map(|id| self.attempts.get(id).copied()));
        let tried = group
            .iter()
            .map(|id| self.attempts.get(id).map_or(0, |a| a.tried))
            .max()
            .unwrap_or(0)
            + 1;
        for &id in group {
            if id != lead {
                self.attempts.remove(&id);
            }
        }
        self.attempts.insert(
            lead,
            Attempt {
                tried,
                not_before: 0,
                noticed: prior.is_some_and(|p| p.noticed),
            },
        );
        tried
    }

    /// 정본 `finish` 가 읽음 처리할 id — 묶음이면 구성원 전부(대표 포함).
    pub fn finish_ids(&self, lead: i64) -> Vec<i64> {
        self.bundles
            .get(&lead)
            .cloned()
            .unwrap_or_else(|| vec![lead])
    }

    /// 정본 `finishMany` 의 결말. 성공이면 최근 끝남으로, 실패면 읽음 남음으로(처음 적힌 시각을 지킨다).
    pub fn mark_read_result(&mut self, ids: &[i64], ok: bool, now: u64) {
        if ok {
            for &id in ids {
                self.done_unread.retain(|(i, _)| *i != id);
                self.recently_done.insert(id, now);
            }
        } else {
            for &id in ids {
                self.set_done_unread(id, now);
            }
        }
    }

    /// 턴이 끝나 결말을 냈다(성공·포기·임대 잃음 통지·정지 통지) — 재시도·관문 회계를 지운다.
    pub fn settle(&mut self, lead: i64) {
        self.attempts.remove(&lead);
        self.gate_requeues.remove(&lead);
        self.rebuilds.remove(&lead);
        self.quota_requeues.remove(&lead);
        self.unreachable_requeues.remove(&lead);
        self.unreachable_seen.remove(&lead);
        self.rate_limit_told.remove(&lead);
        self.began.remove(&lead);
        self.model_rejects.remove(&lead);
        self.lease_long_told.remove(&lead);
    }

    /// 모델 거절이 하나 더 이어졌다 — 이어진 횟수. `server` 는 서버가 센 수(앞 러너·다른 기기의 몫까지)이고 큰 쪽을 쓴다.
    pub fn model_reject(&mut self, lead: i64, server: Option<u32>) -> u32 {
        let n = self.model_rejects.entry(lead).or_insert(0);
        *n = n.saturating_add(1).max(server.unwrap_or(0));
        *n
    }

    /// 다른 까닭으로 끝나 이어짐이 끊겼다 — 세던 것이 있었나.
    pub fn model_reject_broken(&mut self, lead: i64) -> bool {
        self.model_rejects.remove(&lead).is_some()
    }

    /// 알림 없이 백오프 뒤 다시 띄운다 — 재시도 통지를 했는지는 바꾸지 않는다(뒤에 다른 실패가 오면 그때 한 번 알린다).
    pub fn retry_quietly(&mut self, lead: i64, tried: u32, now: u64) {
        let noticed = self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried,
                not_before: now + backoff_for(tried),
                noticed,
            },
        );
    }

    /// 이 항목의 첫 턴이 뜬 때 — 처음이면 `now` 로 적는다.
    pub fn began(&mut self, lead: i64, now: u64) -> u64 {
        *self.began.entry(lead).or_insert(now)
    }

    /// 429 로 기다린다는 알림을 이 항목에서 처음 하는가.
    pub fn rate_limit_first(&mut self, lead: i64) -> bool {
        self.rate_limit_told.insert(lead)
    }

    /// H12-B″ — 사용량 한도로 끝났고 서버가 그 임대 줄에 표지를 적었다. 이 항목에서 처음이면 시도를 세지 않고 바로 다시 띄울 수
    /// 있게 두고 `true`(호출자는 임대를 놓고 읽음 처리하지 않는다 — 서버가 표지를 보고 새 임대·새 자격을 준다). 이미 한 번 했으면
    /// `false`(호출자가 지금처럼 실패로 알린다).
    pub fn quota_requeue(&mut self, lead: i64, tried: u32) -> bool {
        if !self.quota_requeues.insert(lead) {
            return false;
        }
        self.uncount(lead, tried);
        true
    }

    /// 모델 서버에 닿지 못했고 서버가 그 키 줄을 이 기기에서 비켜 두었다. 이 항목에서 처음이면 [`Self::quota_requeue`] 처럼 바로 다시
    /// 띄울 수 있게 두고 `true` — 새 자격으로 가니 닿지 못한 횟수도 처음부터 센다.
    pub fn unreachable_requeue(&mut self, lead: i64, tried: u32) -> bool {
        if !self.unreachable_requeues.insert(lead) {
            return false;
        }
        self.unreachable_seen.remove(&lead);
        self.uncount(lead, tried);
        true
    }

    /// 지금까지 모델 서버에 닿지 못한 횟수.
    pub fn unreachable_count(&self, lead: i64) -> u32 {
        self.unreachable_seen.get(&lead).copied().unwrap_or(0)
    }

    /// 모델 서버에 또 닿지 못했다 — 센 뒤의 횟수.
    pub fn note_unreachable(&mut self, lead: i64) -> u32 {
        let n = self.unreachable_seen.entry(lead).or_insert(0);
        *n = n.saturating_add(1);
        *n
    }

    /// 지금까지의 기다림 — 앞 물음 뒤로 흐른 시간을 간격 + 여유([`LEASE_RETRY_MS`])까지만 더한다. 그보다 길게 못 물은 것은 같은
    /// 스레드의 다른 턴이 돌아 이 부름을 띄우지 못한 시간이다.
    fn lease_waiting(&self, lead: i64, now: u64) -> LeaseWaiting {
        let Some(w) = self.lease_waits.get(&lead).copied() else {
            return LeaseWaiting {
                since: now,
                last: now,
                every: LEASE_RETRY_MS,
                waited: 0,
            };
        };
        let step = now.saturating_sub(w.last).min(w.every + LEASE_RETRY_MS);
        LeaseWaiting {
            last: now,
            waited: w.waited + step,
            ..w
        }
    }

    /// 시도로 세지 않고 `w.every` 뒤에 다시 묻는다.
    fn lease_defer(&mut self, lead: i64, tried: u32, w: LeaseWaiting) {
        self.lease_waits.insert(lead, w);
        let noticed = self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried: tried.saturating_sub(1),
                not_before: w.last + w.every,
                noticed,
            },
        );
    }

    /// 턴 임대가 아직 정해지지 않았다(409 `lease_used`·무응답). 상한 안이면 `true` — 조용히 미뤘다 다시 묻는다(시도로 세지 않는다).
    /// 상한은 실제로 기다린 시간으로 센다([`LeaseWaiting::waited`]). `false` 면 기록을 남겨 둔다 — [`Self::lease_wait_long`] 이 잇거나
    /// 호출자가 [`Self::lease_settled`] 로 지운다.
    pub fn lease_wait(&mut self, lead: i64, tried: u32, now: u64) -> bool {
        let w = self.lease_waiting(lead, now);
        if w.waited < LEASE_WAIT_MAX_MS {
            self.lease_defer(lead, tried, w);
            return true;
        }
        self.lease_waits.insert(lead, w);
        false
    }

    /// [`Self::lease_wait`] 상한 뒤 — 부름을 닫지 않고 [`LEASE_LONG_RETRY_MS`] 마다 계속 묻는다. 기다린 합이
    /// [`LEASE_LONG_WAIT_MAX_MS`] 를 넘으면 그만둔다. 같은 `now` 로 `lease_wait` 바로 뒤에 부른다.
    pub fn lease_wait_long(&mut self, lead: i64, tried: u32, now: u64) -> LongWait {
        let mut w = self.lease_waiting(lead, now);
        if w.waited >= LEASE_LONG_WAIT_MAX_MS {
            self.lease_waits.remove(&lead);
            return LongWait::GiveUp;
        }
        w.every = LEASE_LONG_RETRY_MS;
        self.lease_defer(lead, tried, w);
        if self.lease_long_told.insert(lead) {
            LongWait::Tell
        } else {
            LongWait::Quiet
        }
    }

    /// 다른 기기가 지금 이 부름을 돌리고 있다(V10c) — 시도로 세지 않고 [`HELD_ELSEWHERE_RETRY_MS`] 뒤에 다시 묻는다. 상한 시계
    /// ([`Self::lease_wait`])는 돌리지 않고 지운다: 8분은 「아무도 안 돌리는데 임대를 못 받음」의 상한이지 남의 턴 길이가 아니다.
    /// 이 기다림의 끝은 그 임대의 수명이다 — 서버는 박동이 끊기거나 끝난 임대를 「돌리고 있다」고 답하지 않는다.
    pub fn held_elsewhere(&mut self, lead: i64, tried: u32, now: u64) {
        self.lease_waits.remove(&lead);
        // 남의 턴 길이를 단계 기다림 상한([`TIER_WAIT_MAX_MS`])에 얹지 않는다 — 그 뒤 다시 단계를 기다리면 새로 센다.
        self.tier_waits.remove(&lead);
        let noticed = self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried: tried.saturating_sub(1),
                not_before: now + HELD_ELSEWHERE_RETRY_MS,
                noticed,
            },
        );
    }

    /// 이 기기에서 못 쓰는 자격 단계를 기다린다 — 시도로 세지 않고 [`TIER_WAIT_RETRY_MS`] 뒤에 다시 묻는다. 8분 시계
    /// ([`Self::lease_wait`])는 돌리지 않고 지운다. 첫 기다림부터 [`TIER_WAIT_MAX_MS`] 를 넘으면 `false`(호출자가 까닭을 적어 알린다).
    pub fn tier_wait(&mut self, lead: i64, tried: u32, now: u64) -> bool {
        self.lease_waits.remove(&lead);
        let since = self.tier_waits.get(&lead).copied().unwrap_or(now);
        if now.saturating_sub(since) >= TIER_WAIT_MAX_MS {
            self.tier_waits.remove(&lead);
            return false;
        }
        self.tier_waits.insert(lead, since);
        let noticed = self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried: tried.saturating_sub(1),
                not_before: now + TIER_WAIT_RETRY_MS,
                noticed,
            },
        );
        true
    }

    /// X5c·H6 — 임대의 하네스·모델과 지은 부품이 어긋나 다시 짓는다. 앞 [`REBUILD_FAST_MAX`] 번은 **놓지 않고 그 자리에서**
    /// 다시 짓는다(다시 지은 부품은 임대 값으로 지어지므로 보통 한 번이면 맞는다). 놓고 다음 폴을 기다리면 그 사이 물러나는 러너가
    /// 이 부름을 「도는 턴」으로 보지 않고 임대를 놓는다. 그 뒤로는 [`Self::lease_wait`] 처럼 미룬다.
    /// 시간 상한(`LEASE_WAIT_MAX_MS`)은 첫 어긋남부터 같이 센다.
    pub fn rebuild_wait(&mut self, lead: i64, tried: u32, now: u64) -> RebuildWait {
        let w = self.lease_waiting(lead, now);
        if now.saturating_sub(w.since) >= LEASE_WAIT_MAX_MS {
            self.lease_waits.remove(&lead);
            self.rebuilds.remove(&lead);
            return RebuildWait::GiveUp;
        }
        let n = self.rebuilds.entry(lead).or_insert(0);
        if *n >= REBUILD_FAST_MAX {
            return if self.lease_wait(lead, tried, now) {
                RebuildWait::Later
            } else {
                RebuildWait::GiveUp
            };
        }
        *n += 1;
        self.lease_waits.insert(lead, w);
        RebuildWait::Now
    }

    /// 임대가 정해졌다(받았든 상한을 넘겼든) — 대기 표에서 지운다.
    pub fn lease_settled(&mut self, lead: i64) {
        self.lease_waits.remove(&lead);
        self.tier_waits.remove(&lead);
        self.rebuilds.remove(&lead);
    }

    /// 빈 폴(서버에 이 에이전트의 안 읽은 항목이 없다)에서만 부른다 — 다시 물을 시각이 [`ORPHAN_WAIT_MS`] 넘게 지났는데 도는
    /// 턴이 없는 기다림 줄은 다른 기기가 그 항목을 끝내 폴이 더 주지 않는 것이다. 걷지 않으면 [`Self::quiet`] 가 계속 거짓이라
    /// 「작업 하나」 러너가 끝나지 않는다. 걷은 수를 돌려준다. 항목이 아직 안 읽힌 채면 폴이 비지 않아 이 자리에 오지 않는다.
    ///
    /// `held_at_poll` 은 그 폴을 **시작할 때** 도는 턴이 쥐고 있던 항목이다. 서버는 그 항목을 뺀 채 답하므로, 폴이 떠 있는
    /// 동안 턴이 끝나 「다시 띄우기」로 정해진 항목은 안 읽힌 채인데도 빈 답이 올 수 있다. 그 줄(`not_before` 0)을 걷으면
    /// 다시 띄우는 횟수 상한([`GATE_REQUEUE_MAX`]·한도 1회)이 0으로 돌아가므로 걷지 않는다 — 정말 남은 줄이면 다음 빈 폴이 걷는다.
    pub fn sweep_orphans(&mut self, now: u64, held_at_poll: &[i64]) -> usize {
        let gone: Vec<i64> = self
            .attempts
            .iter()
            .filter(|(id, a)| {
                !self.in_flight_entries.contains(id)
                    && !held_at_poll.contains(id)
                    && now.saturating_sub(a.not_before) >= ORPHAN_WAIT_MS
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            self.settle(*id);
            self.lease_settled(*id);
        }
        gone.len()
    }

    /// 실패가 아닌 접힘(스레드 임대 잃음) — 이번 시도를 세지 않고 바로 다시 띄울 수 있게 둔다.
    pub fn uncount(&mut self, lead: i64, tried: u32) {
        let noticed = self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried: tried.saturating_sub(1),
                not_before: 0,
                noticed,
            },
        );
    }

    /// 계정 관문 때문에 접었다. 상한(`GATE_REQUEUE_MAX`·`GATE_WAIT_MAX_MS`)을 넘으면 포기(호출자가 읽음 처리).
    /// `queued_config_dir` 가 있으면 그 계정 표식이 지워질 때까지 기다린다.
    pub fn gate_requeue(
        &mut self,
        lead: i64,
        tried: u32,
        queued_config_dir: Option<&str>,
        now: u64,
    ) -> GateRequeueOutcome {
        let rq = self.gate_requeues.entry(lead).or_insert(GateRequeue {
            count: 0,
            since: now,
        });
        rq.count += 1;
        let rq = *rq;
        if rq.count > GATE_REQUEUE_MAX || now.saturating_sub(rq.since) > GATE_WAIT_MAX_MS {
            self.gate_requeues.remove(&lead);
            self.gate_waits.remove(&lead);
            self.attempts.remove(&lead);
            return GateRequeueOutcome::GiveUp { count: rq.count };
        }
        self.uncount(lead, tried);
        if let Some(dir) = queued_config_dir.filter(|d| !d.is_empty()) {
            self.gate_waits.insert(
                lead,
                GateWait {
                    config_dir: dir.to_string(),
                    since: rq.since,
                },
            );
        }
        GateRequeueOutcome::Requeue { count: rq.count }
    }

    /// 아직 시도가 남은 실패 — 이 entry 만 쉬고 나머지는 흐른다. 돌려준 값은 재시도 통지를 이번에 처음 하는가.
    pub fn retry_later(&mut self, lead: i64, tried: u32, now: u64) -> bool {
        let first = !self.attempts.get(&lead).is_some_and(|a| a.noticed);
        self.attempts.insert(
            lead,
            Attempt {
                tried,
                not_before: now + backoff_for(tried),
                noticed: true,
            },
        );
        first
    }

    /// 정본 `runOne` 의 `finally` — 어떤 길로 끝나든 맨 먼저. 묶음은 한 몸이라 대표의 재시도·관문 대기를 구성원이 같이 진다.
    pub fn release(&mut self, lead: i64, key: &str) {
        let members = self.bundles.remove(&lead).unwrap_or_else(|| vec![lead]);
        let record = self.attempts.get(&lead).copied();
        let gw = self.gate_waits.get(&lead).cloned();
        for id in members {
            self.in_flight_entries.remove(&id);
            if id == lead {
                continue;
            }
            match record {
                Some(r) => {
                    let noticed = self.attempts.get(&id).map_or(r.noticed, |a| a.noticed);
                    self.attempts.insert(id, Attempt { noticed, ..r });
                }
                None => {
                    self.attempts.remove(&id);
                }
            }
            if let Some(g) = &gw {
                self.gate_waits.insert(id, g.clone());
            }
        }
        self.in_flight_threads.remove(key);
    }

    /// 이 러너만 아는 일이 하나도 없는가(I1b) — 도는 턴·재시도 대기·관문 대기·임대 대기·읽음 못 적은 끝난 항목이 전부 비었다.
    /// 하나라도 있으면 러너가 끝날 때 그 기억이 사라지므로 「작업 하나」 러너는 끝나지 않는다. 최근 끝남·막힘 알림 표는 세지 않는다
    /// (앞 것은 읽음이 적힌 항목이고, 뒤 것의 항목은 안 읽힌 채라 폴이 다시 내준다 — 빈 폴이 오지 않는다).
    pub fn quiet(&self) -> bool {
        self.attempts.is_empty()
            && self.gate_waits.is_empty()
            && self.gate_requeues.is_empty()
            && self.lease_waits.is_empty()
            && self.tier_waits.is_empty()
            && self.rebuilds.is_empty()
            && self.in_flight_entries.is_empty()
            && self.in_flight_threads.is_empty()
            && self.done_unread.is_empty()
            && self.bundles.is_empty()
    }

    /// 도는 턴이 쥔 entry(정본 `holdingEntries`).
    pub fn holding_entries(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self.in_flight_entries.iter().copied().collect();
        v.sort_unstable();
        v
    }

    /// 끝냈지만 읽음 처리를 못 한 entry(정본 `doneEntries`, 넣은 순).
    pub fn done_entries(&self) -> Vec<i64> {
        self.done_unread.iter().map(|(i, _)| *i).collect()
    }
}

fn entry_id(entry: &Value) -> i64 {
    entry.get("id").and_then(Value::as_i64).unwrap_or(i64::MIN)
}

/// entry 가 가리키는 메시지 줄(정본 `batch.messages.find((m) => m.id === entry.messageId)`).
pub fn message_for<'a>(batch: &'a Value, entry: &Value) -> Option<&'a Value> {
    let mid = entry.get("messageId").and_then(Value::as_str)?;
    batch
        .get("messages")
        .and_then(Value::as_array)?
        .iter()
        .find(|m| m.get("id").and_then(Value::as_str) == Some(mid))
}

/// 정본 `body.length`(UTF-16 단위).
fn body_chars(row: &Value) -> usize {
    row.get("body")
        .and_then(Value::as_str)
        .map_or(0, |s| s.encode_utf16().count())
}

#[cfg(test)]
#[path = "mention_ledger_tests.rs"]
mod tests;
