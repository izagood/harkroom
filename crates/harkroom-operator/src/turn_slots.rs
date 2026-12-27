//! 동시 턴 상한 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/turnSlots.ts` 이식(s21b-3a).
//!
//! 오퍼레이터 **전체**에서 센다. 러너가 턴을 띄우기 직전 `http.forward POST /agent/turn-slots`
//! 로 자리를 묻고, 여기서 답한다 — 서버로 나가지 않는다.
//!
//! - 자리가 없으면 409. 러너는 그 멘션을 읽음 처리하지 않는다 — 인박스가 곧 대기열이다.
//! - 자리의 키는 `(runner_id, key)` 다. runner_id 는 링크 인증이 정한 값이다.
//! - relay 가 끊기거나 **다시 붙으면** 그 러너의 자리를 전부 돌려받는다(`release_runner`, security #1127 L1).
//! - 자리는 relay 소켓에서만 잡고 놓는다. 다른 소켓이면 403 이고 서버로도 넘기지 않는다(security #1127 L2).
//! - 상한은 언제나 기기 메모리·디스크 여유로 계산한다([`crate::device_capacity`]) — 숫자로 덮는 설정은 없다.
//! - 계산한 상한은 기동 때 한 번 잡고, **새 자리를 줄 때마다 다시 잰다**([`PROBE_EVERY_MS`] 안에서는 앞 값을 쓴다).
//!   가용 메모리·디스크가 줄면 새 턴이 인박스에서 기다리고, 도는 턴은 건드리지 않는다.
//! - 계산하는 상한은 **기기 합계**로 센다(S3) — 한 기기의 오퍼레이터들(커뮤니티마다 하나)이 공용 장부
//!   ([`crate::turn_slot_ledger`])에 각자 쥔 칸 수와 잰 상한을 적고, 판정은 장부 잠금 안에서 합계로 한다.
//!   [`PROBE_EVERY_MS`] 안의 「앞서 잰 상한」도 기기에서 가장 최근에 잰 것을 같이 쓴다. 장부를 못 쓰면 자기 턴만 센다.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::device_capacity::{Capacity, WaitReason, decide, describe, measure, wait_reasons};
use crate::turn_slot_ledger::{LEDGER_FILE, Ledger, Row, SHARED_ENV, shared_enabled};

use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

pub const TURN_SLOTS_PATH: &str = "/agent/turn-slots";
pub const TURN_SLOTS_RELEASE_PATH: &str = "/agent/turn-slots/release";
/// 계산한 상한을 다시 재는 간격. 이 안에서는 앞서 잰 상한을 그대로 쓴다 — 한꺼번에 몰린 요청이 같은 「가용 메모리」를
/// 저마다 보고 전부 들어오는 것을 막는다(방금 받은 턴은 아직 메모리를 쓰지 않았다).
pub const PROBE_EVERY_MS: u64 = 10_000;
const LIMIT_LOG_EVERY_MS: u64 = 60_000;
/// 러너가 보내는 키(스레드 키) 길이 상한. 비교에만 쓰고 어디에도 찍지 않는다.
const KEY_MAX: usize = 512;
const FULL_LOG_EVERY_MS: u64 = 60_000;

/// 자리를 못 받은 턴을 「기다리는 중」으로 치는 시간. 러너는 약 5초마다 다시 묻는다 — 이만큼 묻지 않으면 그만둔 것이다.
pub const WAIT_FRESH_MS: u64 = 30_000;
/// 기다리는 턴을 이만큼까지만 적는다 — 이유는 겹치므로 몇 개만 봐도 같다.
const WAITING_MAX: usize = 1024;

type Probe = Box<dyn Fn() -> Capacity + Send + Sync>;

/// 계산하는 상한의 상태.
struct Dynamic {
    probe: Probe,
    probed_at: Option<u64>,
    logged_at: u64,
    /// 기기 공용 장부(S3). 없으면 이 오퍼레이터 턴만 센다.
    ledger: Option<Ledger>,
    /// 지금 상한을 정한 값(남이 잰 상한을 쓰면 그쪽이 잰 값) — 장부 줄에 싣고, 기다리는 이유를 여기서 낸다.
    last_cap: Capacity,
    /// 장부를 못 써서 옛 판정으로 간 것을 마지막으로 찍은 시각.
    ledger_fail_logged_at: Option<u64>,
}

pub struct TurnSlots {
    max: Option<u32>,
    dynamic: Option<Dynamic>,
    held: HashMap<String, HashSet<String>>,
    count: usize,
    /// 장부에서 마지막으로 본 다른 오퍼레이터들의 칸 합계(장부를 안 쓰면 0).
    others_held: usize,
    last_full_log_at: u64,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
    log: Box<dyn Fn(&str) + Send + Sync>,
    /// 러너 하나가 쥔 자리 수가 바뀔 때마다 `(runner_id, 쥔 수)` 를 받는다(러너 풀 그림자, I1a). 판정에는 쓰지 않는다.
    observer: Option<SlotObserver>,
    /// 자리를 한 번이라도 잡은 러너(`take_took` 가 물으면 지운다). 풀 러너의 빈 훑기 판정에만 쓴다.
    took: HashSet<String>,
    /// 자리를 못 받고 기다리는 턴 `(runner_id, key)` → 마지막으로 거절한 시각과 그때의 이유. 판정에는 쓰지 않는다.
    waiting: HashMap<(String, String), (u64, Vec<WaitReason>)>,
}

/// `took` 가 이보다 커지면 비운다 — 묻지 않는 러너의 기록이 끝없이 쌓이지 않게. 비워진 러너는 「안 잡았다」로 읽힌다.
const TOOK_MAX: usize = 4096;

/// 자리 수 통지를 받는 쪽. **이 표의 잠금을 쥔 채 불린다** — 안에서 `TurnSlots` 를 다시 잠그지 않고, 다른 잠금·입출력·
/// 패닉할 수 있는 일을 하지 않는다(채널에 넣고 바로 돌아온다 — 패닉하면 칸 표의 잠금이 오염된다).
pub type SlotObserver = Box<dyn Fn(&str, usize) + Send + Sync>;

fn answer(req: &RunnerLinkRequest, status: u16, body: String) -> RunnerLinkResponse {
    let id = match req {
        RunnerLinkRequest::HttpForward { id, .. } => id.clone(),
        _ => String::new(),
    };
    RunnerLinkResponse::HttpResponse { id, status, body }
}

/// 남겨 둘 칸을 `상한 - 1` 까지로 묶는다 — 칸이 하나뿐이면 0 이 되어 에이전트 턴도 뜬다.
fn clamp_keep_free(keep_free: i64, limit: i64) -> i64 {
    keep_free.min((limit - 1).max(0))
}

impl TurnSlots {
    pub fn new(
        max: Option<u32>,
        now: impl Fn() -> u64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            max,
            dynamic: None,
            held: HashMap::new(),
            count: 0,
            others_held: 0,
            last_full_log_at: 0,
            now: Box::new(now),
            log: Box::new(log),
            observer: None,
            took: HashSet::new(),
            waiting: HashMap::new(),
        }
    }

    /// 자리를 못 받은 턴을 적는다 — 이유는 지금 상한을 정한 값에서 낸다.
    fn note_waiting(&mut self, runner_id: &str, key: String, limit: u32) {
        let t = (self.now)();
        self.waiting
            .retain(|_, (at, _)| t.saturating_sub(*at) < WAIT_FRESH_MS);
        let why = match &self.dynamic {
            Some(dy) => wait_reasons(&dy.last_cap, limit),
            None => vec![WaitReason::Other],
        };
        let id = (runner_id.to_string(), key);
        if self.waiting.len() < WAITING_MAX || self.waiting.contains_key(&id) {
            self.waiting.insert(id, (t, why));
        }
    }

    /// 지금 새 턴이 기다리는 이유(박동이 싣는다). 자리를 못 받은 턴이 없으면 빈 목록이다.
    pub fn wait_reasons(&self) -> Vec<WaitReason> {
        let t = (self.now)();
        self.waiting
            .values()
            .filter(|(at, _)| t.saturating_sub(*at) < WAIT_FRESH_MS)
            .flat_map(|(_, why)| why.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// 그 러너가 자리를 한 번이라도 잡았는가 — 답하고 그 기록을 지운다(러너가 끝났을 때 한 번 묻는다).
    pub fn take_took(&mut self, runner_id: &str) -> bool {
        self.took.remove(runner_id)
    }

    /// 자리 수 통지를 건다(한 번 — 두 번째는 앞 것을 덮지 않고 버린다).
    pub fn set_observer(&mut self, observer: SlotObserver) {
        if self.observer.is_none() {
            self.observer = Some(observer);
        }
    }

    fn notify(&self, runner_id: &str) {
        if let Some(o) = &self.observer {
            o(runner_id, self.held.get(runner_id).map_or(0, HashSet::len));
        }
    }

    /// 상한을 기기 자원으로 계산한다. 만들 때 한 번 재서 그 근거를 로그에 남긴다.
    pub fn dynamic(
        probe: impl Fn() -> Capacity + Send + Sync + 'static,
        now: impl Fn() -> u64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        let mut slots = Self::new(None, now, log);
        let cap = probe();
        let d = decide(&cap, 0);
        let t = (slots.now)();
        (slots.log)(&describe(&d, &cap, 0));
        slots.max = Some(d.limit);
        slots.dynamic = Some(Dynamic {
            probe: Box::new(probe),
            probed_at: Some(t),
            logged_at: t,
            ledger: None,
            last_cap: cap,
            ledger_fail_logged_at: None,
        });
        slots
    }

    /// 기기 공용 장부로 센다([`TurnSlots::dynamic`] 으로 만들었을 때만). 내 줄을 바로 세운다.
    /// 기동 때 잰 상한은 남의 턴을 모르고 잰 것이라 버린다 — 첫 요청이 기기 합계로 다시 잰다.
    pub fn share(&mut self, ledger: Ledger) {
        let Some(dy) = self.dynamic.as_mut() else {
            return;
        };
        dy.probed_at = None;
        let path = ledger.path.display().to_string();
        dy.ledger = Some(ledger);
        (self.log)(&format!("동시 턴 상한: 기기 공용 장부로 센다({path})"));
        self.sync_ledger();
    }

    /// 내 줄을 지금 쥔 칸 수로 고친다(놓을 때). 실패해도 판정은 다음 요청이 다시 한다.
    fn sync_ledger(&mut self) {
        let Some(dy) = self.dynamic.as_ref() else {
            return;
        };
        let Some(ledger) = dy.ledger.as_ref() else {
            return;
        };
        let row = Row {
            pid: 0,
            held: self.count,
            at: (self.now)(),
            probed_at: dy.probed_at,
            limit: self.max,
            cap: dy.last_cap,
        };
        if let Ok(others) = ledger.update(|o| (Some(row), o.held())) {
            self.others_held = others;
        }
    }

    /// 장부 잠금 안에서 기기 합계로 판정하고, 받으면 내 줄을 +1 해 둔다. `(받음, 판정에 쓴 합계)`.
    /// 장부를 못 쓰면 `None` — 부르는 쪽이 자기 턴만 세는 옛 판정으로 간다.
    fn judge_shared(&mut self, keep_free: i64) -> Option<(bool, usize)> {
        let t = (self.now)();
        let count = self.count;
        let my_limit = self.max;
        let my_probe = self
            .dynamic
            .as_ref()
            .and_then(|dy| Some((dy.probed_at?, my_limit?, dy.last_cap)));
        let dy = self.dynamic.as_mut()?;
        let ledger = dy.ledger.as_ref()?;
        let probe = &dy.probe;
        let r = ledger.update(|others| {
            let total = count.saturating_add(others.held());
            // 간격 안에 잰 상한이 있으면 그것을 쓴다(방금 받은 턴은 아직 메모리를 안 썼다).
            // 남이 잰 값은 장부에서 온 것이라 더 받는 쪽으로는 믿지 않는다 — 내 상한보다 낮을 때만 쓴다.
            let fresh = |p: &(u64, u32, Capacity)| p.0 <= t && t - p.0 < PROBE_EVERY_MS;
            let mine = my_probe.filter(fresh);
            let theirs = others
                .newest_probe(t)
                .filter(fresh)
                .filter(|(_, l, _)| my_limit.is_some_and(|m| *l <= m));
            let chosen = match (mine, theirs) {
                (Some(m), Some(o)) => Some(if o.1 < m.1 { o } else { m }),
                (m, o) => m.or(o),
            };
            let (probed_at, limit, cap, measured) = match chosen {
                Some((at, limit, cap)) => (at, limit, cap, None),
                None => {
                    let cap = probe();
                    let d = decide(&cap, total);
                    (t, d.limit, cap, Some(d))
                }
            };
            let ok = i64::try_from(total).unwrap_or(i64::MAX)
                < i64::from(limit) - clamp_keep_free(keep_free, i64::from(limit));
            let row = Row {
                pid: 0,
                held: count + usize::from(ok),
                at: t,
                probed_at: Some(probed_at),
                limit: Some(limit),
                cap,
            };
            (
                Some(row),
                (ok, total, others.held(), probed_at, limit, cap, measured),
            )
        });
        let (ok, total, others, probed_at, limit, cap, measured) = match r {
            Ok(v) => v,
            Err(e) => {
                if dy
                    .ledger_fail_logged_at
                    .is_none_or(|at| t.saturating_sub(at) >= LIMIT_LOG_EVERY_MS)
                {
                    dy.ledger_fail_logged_at = Some(t);
                    (self.log)(&format!(
                        "동시 턴 장부를 못 썼다 — 이 오퍼레이터 턴만 세서 판정한다: {e}"
                    ));
                }
                return None;
            }
        };
        self.others_held = others;
        dy.probed_at = Some(probed_at);
        dy.last_cap = cap;
        if self.max != Some(limit) {
            self.max = Some(limit);
            if let Some(d) = measured
                && t.saturating_sub(dy.logged_at) >= LIMIT_LOG_EVERY_MS
            {
                dy.logged_at = t;
                (self.log)(&format!("{} — 기기 합계", describe(&d, &cap, total)));
            }
        }
        Some((ok, total))
    }

    /// 판정에 쓰는 도는 턴 수 — 이 오퍼레이터 것 + 장부에서 마지막으로 본 다른 오퍼레이터들 것.
    pub fn device_in_use(&self) -> usize {
        self.count.saturating_add(self.others_held)
    }

    /// 계산하는 상한이면 다시 잰다. 간격([`PROBE_EVERY_MS`]) 안이면 앞 값을 둔다.
    fn refresh_limit(&mut self) {
        let Some(dy) = self.dynamic.as_mut() else {
            return;
        };
        let t = (self.now)();
        if dy
            .probed_at
            .is_some_and(|at| t.saturating_sub(at) < PROBE_EVERY_MS)
        {
            return;
        }
        dy.probed_at = Some(t);
        let cap = (dy.probe)();
        dy.last_cap = cap;
        let d = decide(&cap, self.count);
        if self.max != Some(d.limit) {
            self.max = Some(d.limit);
            // 도는 턴 수에 따라 오르내리므로 줄마다 찍지 않는다.
            if t.saturating_sub(dy.logged_at) >= LIMIT_LOG_EVERY_MS {
                dy.logged_at = t;
                (self.log)(&describe(&d, &cap, self.count));
            }
        }
    }

    /// 프로세스 하나에 하나 — 여러 커뮤니티의 러너를 합쳐 센다(TS run.ts 는 오퍼레이터당 하나를 만든다).
    pub fn process() -> Arc<Mutex<TurnSlots>> {
        static SLOTS: OnceLock<Arc<Mutex<TurnSlots>>> = OnceLock::new();
        Arc::clone(SLOTS.get_or_init(|| {
            let log = |line: &str| eprintln!("{line}");
            let now = || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            };
            // 턴이 쓰는 자리(~/.harkroom-agent)의 디스크를 본다. 아직 없으면 홈.
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let ledger = home
                .as_ref()
                .filter(|_| shared_enabled(std::env::var(SHARED_ENV).ok().as_deref()))
                .map(|h| Ledger::new(h.join(".harkroom-agent").join(LEDGER_FILE)));
            let mut slots = TurnSlots::dynamic(
                move || {
                    let agent = home.as_ref().map(|h| h.join(".harkroom-agent"));
                    let paths: Vec<&Path> = [agent.as_deref(), home.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    measure(&paths)
                },
                now,
                log,
            );
            match ledger {
                Some(l) => slots.share(l),
                None => eprintln!(
                    "동시 턴 상한: 이 오퍼레이터 턴만 센다({SHARED_ENV} 로 껐거나 HOME 이 없다)"
                ),
            }
            Arc::new(Mutex::new(slots))
        }))
    }

    pub fn max(&self) -> Option<u32> {
        self.max
    }

    pub fn in_use(&self) -> usize {
        self.count
    }

    pub fn by_runner(&self) -> HashMap<String, usize> {
        self.held
            .iter()
            .map(|(r, k)| (r.clone(), k.len()))
            .collect()
    }

    fn body_field<'a>(body: &'a Option<Value>, name: &str) -> Option<&'a Value> {
        body.as_ref().and_then(|v| v.get(name))
    }

    /// 자리 요청이면 답한다. 아니면 `None`(다음 처리기로).
    pub fn maybe_handle(
        &mut self,
        runner_id: &str,
        req: &RunnerLinkRequest,
        from: RunnerLinkKind,
    ) -> Option<RunnerLinkResponse> {
        let RunnerLinkRequest::HttpForward {
            method, path, body, ..
        } = req
        else {
            return None;
        };
        if method != "POST" {
            return None;
        }
        let path = path.split('?').next().unwrap_or_default();
        if path != TURN_SLOTS_PATH && path != TURN_SLOTS_RELEASE_PATH {
            return None;
        }
        if from != RunnerLinkKind::Relay {
            return Some(answer(
                req,
                403,
                json!({"error": {"code": "forbidden", "message": "턴 자리는 러너 relay 에서만 잡는다"}})
                    .to_string(),
            ));
        }
        let parsed: Option<Value> = body.as_deref().and_then(|b| serde_json::from_str(b).ok());
        let key = Self::body_field(&parsed, "key")
            .and_then(Value::as_str)
            .filter(|k| !k.is_empty() && k.chars().count() <= KEY_MAX)
            .map(str::to_string);
        let Some(key) = key else {
            return Some(answer(
                req,
                400,
                json!({"error": {"code": "bad_request", "message": "key 가 없다"}}).to_string(),
            ));
        };

        if path == TURN_SLOTS_RELEASE_PATH {
            self.waiting.remove(&(runner_id.to_string(), key.clone()));
            if let Some(mine) = self.held.get_mut(runner_id)
                && mine.remove(&key)
            {
                self.count -= 1;
                if mine.is_empty() {
                    self.held.remove(runner_id);
                }
                self.notify(runner_id);
                self.sync_ledger();
            }
            // 멱등 — 없는 자리를 놓아도 204 다.
            return Some(answer(req, 204, String::new()));
        }

        let ok_body =
            |count: usize, max: Option<u32>| json!({"max": max, "inUse": count}).to_string();
        // 같은 키를 다시 잡으면 이미 쥔 것이다(재시도) — 두 번 세지 않는다.
        if self.held.get(runner_id).is_some_and(|m| m.contains(&key)) {
            return Some(answer(req, 200, ok_body(self.count, self.max)));
        }
        // 사람이 직접 부른 턴이 아니면 러너가 `keepFree`(0~4 정수) 를 싣고, 그만큼 자리를 남겨 둔다. 옛 러너는 안 싣는다(0).
        // 남기는 칸은 `상한 - 1` 을 넘지 않는다 — 칸이 하나뿐인 머신에서 에이전트 턴이 영영 못 뜨지 않게(그때는 0).
        let keep_free = Self::body_field(&parsed, "keepFree")
            .and_then(|v| {
                // TS Number.isInteger: 2.0 도 정수다.
                v.as_u64().or_else(|| {
                    v.as_f64()
                        .filter(|f| f.fract() == 0.0 && *f >= 0.0)
                        .map(|f| f as u64)
                })
            })
            .filter(|n| *n <= 4)
            .unwrap_or(0) as i64;
        let shared = self.judge_shared(keep_free);
        let in_use = match shared {
            Some((_, total)) => total,
            None => {
                self.refresh_limit();
                self.count
            }
        };
        let full = match shared {
            Some((ok, _)) => !ok,
            None => self.max.is_some_and(|max| {
                self.count as i64 >= max as i64 - clamp_keep_free(keep_free, max as i64)
            }),
        };
        if let Some(max) = self.max.filter(|_| full) {
            let t = (self.now)();
            if t.saturating_sub(self.last_full_log_at) > FULL_LOG_EVERY_MS {
                self.last_full_log_at = t;
                (self.log)(&format!(
                    "동시 턴 상한({max})이 찼다 — 새 턴은 자리가 날 때까지 인박스에서 기다린다"
                ));
            }
            self.note_waiting(runner_id, key, max);
            return Some(answer(
                    req,
                    409,
                    json!({
                        "error": {"code": "turn_slots_full", "message": format!("동시 턴 상한 {max} 이 찼다")},
                        "max": max,
                        "inUse": in_use,
                    })
                    .to_string(),
                ));
        }
        self.waiting.remove(&(runner_id.to_string(), key.clone()));
        self.held
            .entry(runner_id.to_string())
            .or_default()
            .insert(key);
        self.count += 1;
        if self.took.len() >= TOOK_MAX {
            self.took.clear();
        }
        self.took.insert(runner_id.to_string());
        self.notify(runner_id);
        Some(answer(req, 200, ok_body(in_use + 1, self.max)))
    }

    /// 러너가 죽었거나 relay 가 다시 붙었다 — 그 러너의 자리를 돌려받는다.
    pub fn release_runner(&mut self, runner_id: &str) {
        self.waiting.retain(|(r, _), _| r != runner_id);
        if let Some(mine) = self.held.remove(runner_id) {
            self.count -= mine.len();
            self.notify(runner_id);
            self.sync_ledger();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(path: &str, body: Value) -> RunnerLinkRequest {
        RunnerLinkRequest::HttpForward {
            id: "q".into(),
            method: "POST".into(),
            path: path.into(),
            body: Some(body.to_string()),
            content_type: Some("application/json".into()),
            body_base64: None,
        }
    }

    fn status(r: Option<RunnerLinkResponse>) -> u16 {
        match r.expect("handled") {
            RunnerLinkResponse::HttpResponse { status, .. } => status,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn slots(max: Option<u32>) -> TurnSlots {
        TurnSlots::new(max, || 1_000_000, |_| {})
    }

    #[test]
    fn take_took_remembers_a_runner_that_ever_got_a_slot_and_forgets_once_asked() {
        let mut s = slots(Some(1));
        assert!(!s.take_took("r1"));
        s.maybe_handle(
            "r1",
            &req(TURN_SLOTS_PATH, json!({"key":"a"})),
            RunnerLinkKind::Relay,
        );
        // 거절된 요청은 잡은 것이 아니다.
        s.maybe_handle(
            "r2",
            &req(TURN_SLOTS_PATH, json!({"key":"b"})),
            RunnerLinkKind::Relay,
        );
        // 놓거나 러너가 끝나 자리를 돌려받아도 「잡았었다」는 남는다 — 끝난 뒤에 묻기 때문이다.
        s.release_runner("r1");
        assert!(s.take_took("r1"));
        assert!(!s.take_took("r1"));
        assert!(!s.take_took("r2"));
    }

    const GIB: u64 = 1024 * 1024 * 1024;

    fn acquire(s: &mut TurnSlots, key: &str) -> u16 {
        status(s.maybe_handle(
            "r",
            &req(TURN_SLOTS_PATH, json!({"key": key})),
            RunnerLinkKind::Relay,
        ))
    }

    #[test]
    fn dynamic_limit_follows_the_device_and_logs_why() {
        // 가용 메모리를 시험이 바꾼다(GiB). 전체 8GB → 천장 8, 남겨 둘 몫 1GB.
        let avail = Arc::new(Mutex::new(8u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let (a, c, l) = (Arc::clone(&avail), Arc::clone(&clock), Arc::clone(&lines));
        let mut s = TurnSlots::dynamic(
            move || Capacity {
                mem_total: Some(8 * GIB),
                mem_available: Some(*a.lock().unwrap() * GIB),
                disk_free: Some(100 * GIB),
            },
            move || *c.lock().unwrap(),
            move |line| l.lock().unwrap().push(line.to_string()),
        );
        assert_eq!(s.max(), Some(8));
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            [
                "동시 턴 상한: 8 (메모리 전체 8.0GB·가용 8.0GB, 디스크 여유 100.0GB, 도는 턴 0, 기준 전체 메모리)"
            ]
        );
        assert_eq!(acquire(&mut s, "a"), 200);
        assert_eq!(acquire(&mut s, "b"), 200);
        // 가용이 2GB 로 줄었다 — 간격 안에서는 앞 상한을 쓴다.
        *avail.lock().unwrap() = 2;
        assert_eq!(acquire(&mut s, "c"), 200);
        assert_eq!(s.max(), Some(8));
        // 간격이 지나면 다시 잰다: 도는 3 + (2GB − 1GB) ÷ 512MB = 5.
        *clock.lock().unwrap() += PROBE_EVERY_MS;
        assert_eq!(acquire(&mut s, "d"), 200);
        assert_eq!(s.max(), Some(5));
        assert_eq!(acquire(&mut s, "e"), 200);
        // 같은 간격 안의 요청은 잰 여유를 나눠 쓴다 — 여섯째는 기다린다. 이미 쥔 키의 재시도는 통과한다.
        assert_eq!(acquire(&mut s, "f"), 409);
        assert_eq!(acquire(&mut s, "a"), 200);
        assert_eq!(s.in_use(), 5);
        // 가용이 바닥이어도 도는 턴은 그대로고, 새 턴만 기다린다.
        *avail.lock().unwrap() = 0;
        *clock.lock().unwrap() += PROBE_EVERY_MS;
        assert_eq!(acquire(&mut s, "f"), 409);
        assert_eq!(s.max(), Some(5));
        assert_eq!(s.in_use(), 5);
        // 메모리가 돌아오면 다시 받는다. 바뀐 상한은 1분에 한 번만 찍는다.
        *avail.lock().unwrap() = 8;
        *clock.lock().unwrap() += LIMIT_LOG_EVERY_MS;
        assert_eq!(acquire(&mut s, "f"), 200);
        assert_eq!(s.max(), Some(8));
        let lines = lines.lock().unwrap();
        assert_eq!(
            lines.last().unwrap(),
            "동시 턴 상한: 8 (메모리 전체 8.0GB·가용 8.0GB, 디스크 여유 100.0GB, 도는 턴 5, 기준 전체 메모리)"
        );
        // 기동 줄 + 「찼다」 줄 + 바뀐 상한 줄.
        assert_eq!(lines.len(), 3, "{lines:?}");
    }

    #[test]
    fn wait_reasons_last_only_while_a_turn_is_refused() {
        // 전체 8GB → 천장 8, 남겨 둘 몫 1GB. 가용 1GB·디스크 6GB → 메모리 0, 디스크 1개 여유.
        let disk = Arc::new(Mutex::new(6u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (d, c) = (Arc::clone(&disk), Arc::clone(&clock));
        let mut s = TurnSlots::dynamic(
            move || Capacity {
                mem_total: Some(8 * GIB),
                mem_available: Some(GIB),
                disk_free: Some(*d.lock().unwrap() * GIB),
            },
            move || *c.lock().unwrap(),
            |_| {},
        );
        assert_eq!(acquire(&mut s, "a"), 200);
        assert_eq!(acquire(&mut s, "b"), 200);
        // 자원이 모자라도 거절된 턴이 없으면 빈 목록이다.
        assert_eq!(s.wait_reasons(), []);
        assert_eq!(acquire(&mut s, "c"), 409);
        assert_eq!(s.wait_reasons(), [WaitReason::Memory]);
        // 디스크도 바닥나면 다시 물은 때의 이유로 바뀐다.
        *disk.lock().unwrap() = 2;
        *clock.lock().unwrap() += PROBE_EVERY_MS;
        assert_eq!(acquire(&mut s, "c"), 409);
        assert_eq!(s.wait_reasons(), [WaitReason::Memory, WaitReason::Disk]);
        // 더 묻지 않으면 빠진다.
        *clock.lock().unwrap() += WAIT_FRESH_MS - 1;
        assert_eq!(s.wait_reasons().len(), 2);
        *clock.lock().unwrap() += 1;
        assert_eq!(s.wait_reasons(), []);
        // 자리를 받으면 바로 빠진다.
        assert_eq!(acquire(&mut s, "c"), 409);
        let release = req(TURN_SLOTS_RELEASE_PATH, json!({"key": "a"}));
        s.maybe_handle("r", &release, RunnerLinkKind::Relay);
        assert_eq!(acquire(&mut s, "c"), 200);
        assert_eq!(s.wait_reasons(), []);
        // 러너가 사라지면 그 러너의 기다림도 사라진다.
        assert_eq!(acquire(&mut s, "d"), 409);
        s.release_runner("r");
        assert_eq!(s.wait_reasons(), []);
    }

    #[test]
    fn a_limit_borrowed_from_another_operator_keeps_its_reason() {
        let avail = Arc::new(Mutex::new(16u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, mut b, _) = pair("why", Arc::clone(&avail), Arc::clone(&clock));
        assert_eq!(acquire(&mut a, "a1"), 200);
        // a 가 잰 뒤 메모리가 줄었고 b 가 다시 쟀다. a 는 b 의 낮은 상한을 쓴다.
        *avail.lock().unwrap() = 2;
        *clock.lock().unwrap() += PROBE_EVERY_MS;
        assert_eq!(acquire(&mut b, "b1"), 200);
        assert_eq!(acquire(&mut b, "b2"), 409);
        *avail.lock().unwrap() = 16;
        assert_eq!(acquire(&mut a, "a2"), 409);
        assert_eq!(a.max(), Some(2));
        assert_eq!(a.wait_reasons(), [WaitReason::Memory]);
    }

    /// 같은 장부 파일을 보는 오퍼레이터 둘(pid 100·200). 가용 메모리·시계는 시험이 바꾼다.
    fn pair(
        name: &str,
        avail_gib: Arc<Mutex<u64>>,
        clock: Arc<Mutex<u64>>,
    ) -> (TurnSlots, TurnSlots, PathBuf) {
        let d = std::env::temp_dir().join(format!("hk-slots-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join(LEDGER_FILE);
        let mk = |pid: u32| {
            let (a, c) = (Arc::clone(&avail_gib), Arc::clone(&clock));
            let mut s = TurnSlots::dynamic(
                move || Capacity {
                    mem_total: Some(16 * GIB),
                    mem_available: Some(*a.lock().unwrap() * GIB),
                    disk_free: Some(500 * GIB),
                },
                move || *c.lock().unwrap(),
                |_| {},
            );
            s.share(Ledger {
                path: path.clone(),
                pid,
                alive: |p| p == 100 || p == 200,
                lock: crate::turn_slot_ledger::lock_options(),
            });
            s
        };
        (mk(100), mk(200), path)
    }

    fn ledger_rows(path: &Path) -> Vec<(u64, u64)> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["pid"].as_u64().unwrap(), r["held"].as_u64().unwrap()))
            .collect()
    }

    #[test]
    fn two_operators_share_one_device_limit() {
        // 전체 16GB → 천장 16, 남겨 둘 몫 2GB. 가용 4GB → 여유 (4−2)÷0.5 = 4.
        let avail = Arc::new(Mutex::new(4u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, mut b, path) = pair("share", Arc::clone(&avail), Arc::clone(&clock));
        // 둘 다 기동하자마자 줄이 선다.
        assert_eq!(ledger_rows(&path), [(100, 0), (200, 0)]);
        assert_eq!(acquire(&mut a, "a1"), 200);
        assert_eq!(acquire(&mut a, "a2"), 200);
        assert_eq!(acquire(&mut b, "b1"), 200);
        assert_eq!(acquire(&mut b, "b2"), 200);
        // 같은 간격 안 — 기기 합계 4 가 상한 4 에 닿았다. 각자 셌다면 b 는 2개를 더 받았을 것이다.
        assert_eq!(acquire(&mut b, "b3"), 409);
        assert_eq!(acquire(&mut a, "a3"), 409);
        assert_eq!(ledger_rows(&path), [(100, 2), (200, 2)]);
        assert_eq!(a.device_in_use(), 4);
        // a 가 하나 놓으면 장부가 줄고 b 가 받는다.
        assert_eq!(
            status(a.maybe_handle(
                "r",
                &req(TURN_SLOTS_RELEASE_PATH, json!({"key":"a1"})),
                RunnerLinkKind::Relay
            )),
            204
        );
        assert_eq!(ledger_rows(&path), [(100, 1), (200, 2)]);
        assert_eq!(acquire(&mut b, "b3"), 200);
        assert_eq!(ledger_rows(&path), [(100, 1), (200, 3)]);
        // 러너가 죽어 자리를 돌려받아도 장부에 적힌다.
        a.release_runner("r");
        assert_eq!(ledger_rows(&path), [(100, 0), (200, 3)]);
    }

    #[test]
    fn keep_free_counts_the_whole_device_on_the_shared_ledger() {
        // 가용 4GB → 기기 상한 4. 사람이 부르지 않은 턴(keepFree 1)은 기기 합계 3 까지만 받는다.
        let avail = Arc::new(Mutex::new(4u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, mut b, _) = pair("keepfree", avail, clock);
        let agent = |s: &mut TurnSlots, key: &str| {
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key": key, "keepFree": 1})),
                RunnerLinkKind::Relay,
            ))
        };
        assert_eq!(agent(&mut a, "a1"), 200);
        assert_eq!(agent(&mut a, "a2"), 200);
        assert_eq!(agent(&mut b, "b1"), 200);
        // 다른 오퍼레이터가 받은 칸까지 세어 마지막 한 칸은 남긴다.
        assert_eq!(agent(&mut b, "b2"), 409);
        assert_eq!(agent(&mut a, "a3"), 409);
        // 사람이 부른 턴(keepFree 없음)은 마지막 칸을 쓴다.
        assert_eq!(acquire(&mut b, "b2"), 200);
        assert_eq!(acquire(&mut a, "a3"), 409);
    }

    #[test]
    fn forged_rows_cannot_raise_the_limit() {
        // 가용 4GB → 상한 4. 남의 줄이 미래 시각·큰 상한을 적어도, 칸 수를 터무니없이 적어도 더 받지 않는다.
        let avail = Arc::new(Mutex::new(4u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, _b, path) = pair("forge", avail, clock);
        let forged = |rows: Value| {
            std::fs::write(&path, json!({"v": 1, "rows": rows}).to_string()).unwrap();
        };
        forged(json!([{"pid": 200, "held": 0, "at": 1, "probedAt": u64::MAX - 1, "limit": 4000}]));
        for k in ["a1", "a2", "a3", "a4"] {
            assert_eq!(acquire(&mut a, k), 200);
        }
        assert_eq!(acquire(&mut a, "a5"), 409);
        assert_eq!(a.max(), Some(4));
        // 간격 안의 더 큰 상한도 남의 것이면 믿지 않는다.
        forged(json!([
            {"pid": 100, "held": 4, "at": 1},
            {"pid": 200, "held": 0, "at": 1, "probedAt": 1_000_000, "limit": 4000}
        ]));
        assert_eq!(acquire(&mut a, "a5"), 409);
        // 칸 수가 넘치는 줄은 버린다 — 합계가 음수로 돌아 받는 일이 없다.
        forged(json!([{"pid": 200, "held": u64::MAX, "at": 1}]));
        assert_eq!(acquire(&mut a, "a5"), 409);
        assert_eq!(ledger_rows(&path), [(100, 4)]);
    }

    #[test]
    fn floor_of_two_is_for_the_device_not_each_operator() {
        // 가용이 바닥 — 기기 전체에서 하한 2만 돈다(오퍼레이터마다 2가 아니다).
        let avail = Arc::new(Mutex::new(0u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, mut b, _) = pair("floor", avail, clock);
        assert_eq!(acquire(&mut a, "a1"), 200);
        assert_eq!(acquire(&mut b, "b1"), 200);
        assert_eq!(acquire(&mut b, "b2"), 409);
        assert_eq!(acquire(&mut a, "a2"), 409);
        assert_eq!(a.max(), Some(2));
    }

    #[test]
    fn dead_operator_rows_are_cleared_and_held_lock_falls_back_to_own_count() {
        let avail = Arc::new(Mutex::new(4u64));
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let (mut a, _b, path) = pair("dead", Arc::clone(&avail), Arc::clone(&clock));
        // 죽은 pid 300 이 칸 9개를 쥔 채 남았다 — 치우고 센다.
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v["rows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"pid": 300, "held": 9, "at": 1}));
        std::fs::write(&path, v.to_string()).unwrap();
        assert_eq!(acquire(&mut a, "a1"), 200);
        assert_eq!(ledger_rows(&path), [(100, 1), (200, 0)]);
        // 살아 있는 남이 잠금을 쥐고 있다 — 기다리다 옛 판정(자기 턴만)으로 받는다. 장부는 그대로다.
        let lock = path.with_file_name(format!("{LEDGER_FILE}.lock"));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        std::fs::write(&lock, format!("{} {now} x\n", std::process::id())).unwrap();
        assert_eq!(acquire(&mut a, "a2"), 200);
        assert_eq!(a.in_use(), 2);
        assert_eq!(ledger_rows(&path), [(100, 1), (200, 0)]);
        std::fs::remove_file(&lock).unwrap();
    }

    #[test]
    fn fixed_limit_does_not_use_the_ledger() {
        let d = std::env::temp_dir().join(format!("hk-slots-{}-fixed", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join(LEDGER_FILE);
        let mut s = slots(Some(2));
        s.share(Ledger::new(path.clone()));
        assert_eq!(acquire(&mut s, "a"), 200);
        assert!(!path.exists());
    }

    #[test]
    fn caps_counts_retries_once_and_releases() {
        let mut s = slots(Some(2));
        assert_eq!(
            status(s.maybe_handle(
                "r1",
                &req(TURN_SLOTS_PATH, json!({"key":"a"})),
                RunnerLinkKind::Relay
            )),
            200
        );
        // 재시도는 두 번 세지 않는다.
        assert_eq!(
            status(s.maybe_handle(
                "r1",
                &req(TURN_SLOTS_PATH, json!({"key":"a"})),
                RunnerLinkKind::Relay
            )),
            200
        );
        assert_eq!(s.in_use(), 1);
        assert_eq!(
            status(s.maybe_handle(
                "r2",
                &req(TURN_SLOTS_PATH, json!({"key":"a"})),
                RunnerLinkKind::Relay
            )),
            200
        );
        assert_eq!(
            status(s.maybe_handle(
                "r2",
                &req(TURN_SLOTS_PATH, json!({"key":"b"})),
                RunnerLinkKind::Relay
            )),
            409
        );
        // 남의 자리는 못 놓는다 — r2 가 r1 의 키 a 를 놓으면 자기 a 가 놓인다.
        assert_eq!(
            status(s.maybe_handle(
                "r2",
                &req(TURN_SLOTS_RELEASE_PATH, json!({"key":"zz"})),
                RunnerLinkKind::Relay
            )),
            204
        );
        assert_eq!(s.in_use(), 2);
        assert_eq!(
            status(s.maybe_handle(
                "r2",
                &req(TURN_SLOTS_RELEASE_PATH, json!({"key":"a"})),
                RunnerLinkKind::Relay
            )),
            204
        );
        assert_eq!(s.in_use(), 1);
        assert_eq!(s.by_runner().get("r1"), Some(&1));
        assert!(!s.by_runner().contains_key("r2"));
        s.release_runner("r1");
        assert_eq!(s.in_use(), 0);
    }

    #[test]
    fn keep_free_reserves_slots_for_people() {
        let mut s = slots(Some(3));
        s.maybe_handle(
            "r",
            &req(TURN_SLOTS_PATH, json!({"key":"a"})),
            RunnerLinkKind::Relay,
        );
        s.maybe_handle(
            "r",
            &req(TURN_SLOTS_PATH, json!({"key":"b"})),
            RunnerLinkKind::Relay,
        );
        assert_eq!(
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key":"c","keepFree":1})),
                RunnerLinkKind::Relay
            )),
            409
        );
        // 범위 밖 keepFree 는 0 으로 읽는다.
        assert_eq!(
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key":"c","keepFree":9})),
                RunnerLinkKind::Relay
            )),
            200
        );
    }

    #[test]
    fn keep_free_never_locks_out_a_one_slot_machine() {
        let mut s = slots(Some(1));
        // 칸이 하나뿐이면 남길 칸이 없다 — 사람이 부르지 않은 턴도 빈 칸을 쓴다.
        assert_eq!(
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key":"a","keepFree":1})),
                RunnerLinkKind::Relay
            )),
            200
        );
        // 찼으면 누구든 기다린다.
        assert_eq!(
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key":"b"})),
                RunnerLinkKind::Relay
            )),
            409
        );
        // 칸이 둘이면 사람이 부르지 않은 턴은 하나만 쓰고, 마지막 칸은 사람 턴이 쓴다.
        let mut s = slots(Some(2));
        let take = |s: &mut TurnSlots, key: &str, keep: Option<u32>| {
            let body = match keep {
                Some(k) => json!({"key": key, "keepFree": k}),
                None => json!({"key": key}),
            };
            status(s.maybe_handle("r", &req(TURN_SLOTS_PATH, body), RunnerLinkKind::Relay))
        };
        assert_eq!(take(&mut s, "a", Some(1)), 200);
        assert_eq!(take(&mut s, "b", Some(1)), 409);
        assert_eq!(take(&mut s, "c", None), 200);
        // keepFree 가 칸 수보다 커도 한 칸은 쓸 수 있다.
        let mut s = slots(Some(2));
        assert_eq!(take(&mut s, "a", Some(4)), 200);
        assert_eq!(take(&mut s, "b", Some(4)), 409);
    }

    #[test]
    fn observer_hears_each_change_of_a_runners_held_count() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut s = slots(Some(4));
        let sink = Arc::clone(&seen);
        s.set_observer(Box::new(move |r, n| {
            sink.lock().unwrap().push((r.to_string(), n))
        }));
        // 두 번째 배선은 버린다.
        s.set_observer(Box::new(|_, _| panic!("앞 통지를 덮으면 안 된다")));
        let take = |s: &mut TurnSlots, r: &str, path: &str, key: &str| {
            status(s.maybe_handle(r, &req(path, json!({"key": key})), RunnerLinkKind::Relay))
        };
        assert_eq!(take(&mut s, "r1", TURN_SLOTS_PATH, "k1"), 200);
        // 같은 키 재시도·없는 자리 놓기는 수가 안 바뀌므로 통지도 없다.
        assert_eq!(take(&mut s, "r1", TURN_SLOTS_PATH, "k1"), 200);
        assert_eq!(take(&mut s, "r1", TURN_SLOTS_RELEASE_PATH, "nope"), 204);
        assert_eq!(take(&mut s, "r1", TURN_SLOTS_PATH, "k2"), 200);
        assert_eq!(take(&mut s, "r1", TURN_SLOTS_RELEASE_PATH, "k1"), 204);
        assert_eq!(take(&mut s, "r2", TURN_SLOTS_PATH, "k1"), 200);
        s.release_runner("r1");
        s.release_runner("r1");
        let want: Vec<(String, usize)> = [("r1", 1), ("r1", 2), ("r1", 1), ("r2", 1), ("r1", 0)]
            .iter()
            .map(|(r, n)| (r.to_string(), *n))
            .collect();
        assert_eq!(*seen.lock().unwrap(), want);
    }

    #[test]
    fn non_relay_is_forbidden_and_bad_key_is_400() {
        let mut s = slots(None);
        for kind in [
            RunnerLinkKind::Bridge,
            RunnerLinkKind::Hook,
            RunnerLinkKind::Wrapper,
        ] {
            assert_eq!(
                status(s.maybe_handle("r", &req(TURN_SLOTS_PATH, json!({"key":"a"})), kind)),
                403
            );
        }
        assert_eq!(
            status(s.maybe_handle("r", &req(TURN_SLOTS_PATH, json!({})), RunnerLinkKind::Relay)),
            400
        );
        let long = "x".repeat(KEY_MAX + 1);
        assert_eq!(
            status(s.maybe_handle(
                "r",
                &req(TURN_SLOTS_PATH, json!({"key": long})),
                RunnerLinkKind::Relay
            )),
            400
        );
        assert_eq!(s.in_use(), 0);
    }

    #[test]
    fn unlimited_and_other_paths_pass_through() {
        let mut s = slots(None);
        for i in 0..50 {
            assert_eq!(
                status(s.maybe_handle(
                    "r",
                    &req(TURN_SLOTS_PATH, json!({"key": format!("k{i}")})),
                    RunnerLinkKind::Relay
                )),
                200
            );
        }
        assert!(
            s.maybe_handle("r", &req("/agent/config", json!({})), RunnerLinkKind::Relay)
                .is_none()
        );
        let get = RunnerLinkRequest::HttpForward {
            id: "q".into(),
            method: "GET".into(),
            path: TURN_SLOTS_PATH.into(),
            body: None,
            content_type: None,
            body_base64: None,
        };
        assert!(s.maybe_handle("r", &get, RunnerLinkKind::Relay).is_none());
    }
}
