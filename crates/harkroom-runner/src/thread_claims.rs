//! 스레드 임대 실물(L2a) — 정본 `packages/agent/src/threadClaims.ts` 이식. 러너 사이의 스레드 잠금이다: 턴을 띄우기 전에 서버에서
//! (에이전트, 스레드) 임대를 잡고, 턴 동안 박동으로 밀고, 다른 러너가 넘겨받으면(박동 409) 잃음을 알린다.
//!
//! - **holder 는 이 러너 프로세스다**(기동 때 지은 무작위 id) — 같은 에이전트 러너 둘을 가른다.
//! - **한 프로세스 안에서도 스레드당 하나다.** 놓기가 끝나기 전에 같은 스레드를 다시 잡으면 앞 턴의 놓기가 뒤 턴의 임대를
//!   지운다(같은 holder) — 그래서 놓기가 끝날 때까지 `Busy`.
//! - **잃으면 접는다**(펜스): 박동이 `Taken` 을 받으면 표지(`fenced`)가 서고(다시 내려가지 않는다) 박동이 멈추며, 걸어 둔
//!   알림(`on_lost` — 그 멘션 슬롯의 `fence_lost` 로 잇는다, #2042·#2071 길)을 한 번 부른다. **`on_lost` 는 박동 시계 스레드
//!   안에서 불린다 — 그 안에서 손잡이의 `release` 를 부르면 시계를 떨구며 제 스레드를 기다리는 교착이다.** 표지만 세운다. 일시 오류(링크·5xx)로는
//!   울리지 않는다 — 잃었는지 모르는 것이지 잃은 것이 아니다.
//! - **확인하지 못하면 띄우지 않는다**(fail-closed): 잡기 오류는 `Busy`(다음 폴에 다시 묻는다). 옛 서버(404)는 임대가 없는
//!   것이라 잃을 일 없는 손잡이를 준다 — 그 손잡이도 이 프로세스 안의 열쇠는 쥐고 놓기·Drop 에서 지운다.
//! - **놓기는 날아가는 박동을 기다린다**(같은 잠금) — 놓은 뒤 도착한 박동이 임대를 되살리지 않게. 손잡이가 떨어지면(패닉
//!   풀림 포함) 놓는다(Drop 가드). 놓기 실패는 로그만 — 만료(`ttl`)가 놓는다.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::mention_admit::{ClaimHold, ThreadClaimHandle};
use crate::mention_ledger::{turn_keys_clash, work_turn_key};
use crate::rest::{ClaimOutcome, ClaimScope, HarkroomRestClient, RunnerLink};
use crate::turn_io::Timer;

/// 정본 `THREAD_CLAIM_TTL_SEC` — 러너가 죽은 뒤 넘겨받기까지의 상한.
pub const THREAD_CLAIM_TTL_SEC: u64 = 90;
/// 정본 `THREAD_CLAIM_HEARTBEAT_MS` — 만료의 1/3.
pub const THREAD_CLAIM_HEARTBEAT: Duration = Duration::from_secs(30);

/// 임대 서버 길(실물 [`HarkroomRestClient`]).
pub trait ClaimClient: Send + Sync {
    /// 잡기와 박동이 같은 호출이다. 링크·서버 오류는 `Err`. P2a C — `scope` 가 비면 옛 본문이고, 잡혔으면 서버가 정한
    /// 작업(`None` = 스레드 전체)을 같이 돌려준다.
    fn claim(
        &self,
        channel_id: &str,
        root: &str,
        holder: &str,
        ttl_sec: u64,
        scope: ClaimScope<'_>,
    ) -> Result<(ClaimOutcome, Option<String>), String>;
    /// 멱등. 오류는 `Err`(만료가 대신 놓는다). `work` 는 잡을 때 받은 작업을 그대로 되싣는다.
    fn release(
        &self,
        channel_id: &str,
        root: &str,
        holder: &str,
        work: Option<&str>,
    ) -> Result<(), String>;
}

impl<L: RunnerLink> ClaimClient for HarkroomRestClient<L> {
    fn claim(
        &self,
        channel_id: &str,
        root: &str,
        holder: &str,
        ttl_sec: u64,
        scope: ClaimScope<'_>,
    ) -> Result<(ClaimOutcome, Option<String>), String> {
        self.claim_thread_scoped(channel_id, root, holder, ttl_sec, scope)
            .map_err(|e| e.to_string())
    }
    fn release(
        &self,
        channel_id: &str,
        root: &str,
        holder: &str,
        work: Option<&str>,
    ) -> Result<(), String> {
        self.release_thread_scoped(channel_id, root, holder, work)
            .map_err(|e| e.to_string())
    }
}

/// P2a C — 이 프로세스가 `key`(스레드 키에 `#작업` 이 붙었을 수 있다)를 더 쥘 수 있는가([`turn_keys_clash`]). 같은 키는 안 된다(놓기 전).
/// **한 스레드에서 `''`(스레드 전체) 임대와 작업 임대를 섞어 쥐지 않는다** — 스레드 전체를 쥐었으면 그 스레드의 어떤 작업도,
/// 작업 하나라도 쥐었으면 스레드 전체도 `Busy`. 서로 다른 작업끼리는 함께 쥔다.
fn may_take(held: &HashSet<String>, key: &str) -> bool {
    !held.iter().any(|k| turn_keys_clash(k, key))
}

/// 잃었을 때 부를 알림.
pub type OnLost = Arc<dyn Fn() + Send + Sync>;

/// 러너 수명의 스레드 임대 묶음.
pub struct ThreadClaims<C: ClaimClient + 'static> {
    client: Arc<C>,
    holder: String,
    ttl_sec: u64,
    heartbeat: Duration,
    held: Arc<Mutex<HashSet<String>>>,
    /// P2a C — 작업을 서버가 정하는 잡기(`causeMessageId` 만 실은 것)가 날아가 있는 스레드. 같은 스레드에 하나만 —
    /// 둘이 같은 작업으로 정해지면 서버는 같은 holder 의 같은 행을 두 번 잡은 것으로 받으므로, 뒤엣것을 놓으면 앞엣것의 행이 지워진다.
    resolving: Mutex<HashSet<String>>,
    /// P2a C 턴 키 스위치(기본 꺼짐). 받아들이기가 이것을 보고 임대에 `causeMessageId` 를 싣는다.
    work_key: bool,
    warned_unsupported: AtomicBool,
    warned_outdated: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl<C: ClaimClient + 'static> ThreadClaims<C> {
    pub fn new(client: Arc<C>, holder: String) -> Self {
        Self::with_timing(client, holder, THREAD_CLAIM_TTL_SEC, THREAD_CLAIM_HEARTBEAT)
    }

    pub fn with_timing(client: Arc<C>, holder: String, ttl_sec: u64, heartbeat: Duration) -> Self {
        Self {
            client,
            holder,
            ttl_sec,
            heartbeat,
            held: Arc::default(),
            resolving: Mutex::default(),
            work_key: false,
            warned_unsupported: AtomicBool::new(false),
            warned_outdated: AtomicBool::new(false),
        }
    }

    /// P2a C 턴 키 스위치를 켠다(기동 때 한 번).
    #[must_use]
    pub fn with_work_key(mut self, on: bool) -> Self {
        self.work_key = on;
        self
    }

    /// P2a C 턴 키 스위치가 켜져 있는가.
    pub fn work_key_on(&self) -> bool {
        self.work_key
    }

    /// 정본 `hold` — 잡았으면 손잡이(`Held`), 남이 쥐었거나 확인하지 못했거나 이 프로세스가 아직 쥐고(놓고) 있으면 `Busy`.
    pub fn hold(&self, channel_id: &str, root: &str, on_lost: Option<OnLost>) -> ClaimHold {
        self.hold_scoped(channel_id, root, ClaimScope::default(), on_lost)
    }

    /// P2a C — 작업 칸 임대. `scope.work_id` 가 있으면 이 프로세스 안의 열쇠가 `채널/뿌리#작업` 이고, 없으면 지금 열쇠다.
    /// 박동·놓기는 서버가 돌려준 작업(없으면 청한 작업)을 되싣는다. `scope` 가 비면 [`Self::hold`] 와 같다.
    pub fn hold_scoped(
        &self,
        channel_id: &str,
        root: &str,
        scope: ClaimScope<'_>,
        on_lost: Option<OnLost>,
    ) -> ClaimHold {
        if scope.work_id.is_none_or(str::is_empty)
            && scope.cause_message_id.is_some_and(|c| !c.is_empty())
        {
            return self.hold_by_cause(channel_id, root, scope, on_lost);
        }
        let key = work_turn_key(&format!("{channel_id}/{root}"), scope.work_id);
        {
            let mut held = lock(&self.held);
            if !may_take(&held, &key) {
                return ClaimHold::Busy;
            }
            held.insert(key.clone());
        }
        let outcome = match crate::call_timing::timed("POST /agent/thread-claims", || {
            self.client
                .claim(channel_id, root, &self.holder, self.ttl_sec, scope)
        }) {
            Ok((o, granted)) => {
                // 서버가 정한 작업이 우선이다. 서버가 작업을 말하지 않으면(옛 서버·스레드 전체) 청한 작업을 되싣는다.
                let work =
                    granted.or_else(|| scope.work_id.filter(|w| !w.is_empty()).map(str::to_string));
                (o, work)
            }
            Err(e) => {
                lock(&self.held).remove(&key);
                eprintln!(
                    "[threadClaims] {key}: 임대를 확인하지 못했다 — 이번 폴에는 띄우지 않는다({e})"
                );
                return ClaimHold::Busy;
            }
        };
        let (outcome, work) = outcome;
        match outcome {
            ClaimOutcome::Taken => {
                lock(&self.held).remove(&key);
                ClaimHold::Busy
            }
            ClaimOutcome::Outdated => {
                // 띄우지 않는다. 읽음 처리도 하지 않는다 — 오퍼레이터 판을 올리면 다음 폴에 저절로 잡힌다.
                lock(&self.held).remove(&key);
                self.warn_outdated();
                ClaimHold::Busy
            }
            ClaimOutcome::Unsupported => {
                // 열쇠는 쥔 채 둔다 — 이 러너 안의 스레드 잠금(놓기·Drop 이 지운다).
                self.warn_unsupported();
                ClaimHold::Held(Box::new(NoClaim {
                    key,
                    held: Arc::clone(&self.held),
                    released: AtomicBool::new(false),
                }))
            }
            ClaimOutcome::Held => {
                ClaimHold::Held(Box::new(self.start(key, channel_id, root, work, on_lost)))
            }
        }
    }

    /// P2a C — 작업을 아직 모른다. 서버가 `causeMessageId` 로 작업을 정해 돌려주고(못 정하면 스레드 전체), 이 프로세스 안의
    /// 열쇠는 **답을 받은 뒤** 정한다 — 묻기 전에 스레드 열쇠를 쥐면 같은 스레드의 다른 작업 턴이 도는 동안 늘 `Busy` 다.
    /// 답의 열쇠가 이미 쥔 열쇠와 같으면 그 행은 이미 쥔 손잡이의 것이다 — 놓지 않고 `Busy`. `''` 와 작업이 섞이면 방금 잡은 행만 놓고 `Busy`.
    fn hold_by_cause(
        &self,
        channel_id: &str,
        root: &str,
        scope: ClaimScope<'_>,
        on_lost: Option<OnLost>,
    ) -> ClaimHold {
        let thread = format!("{channel_id}/{root}");
        {
            let held = lock(&self.held);
            // 스레드 전체를 쥐었으면 어떤 작업으로 정해져도 섞인다 — 묻지 않는다.
            if held.contains(&thread) || !lock(&self.resolving).insert(thread.clone()) {
                return ClaimHold::Busy;
            }
        }
        let _resolving = Resolving {
            set: &self.resolving,
            thread: &thread,
        };
        let (outcome, granted) = match crate::call_timing::timed(
            "POST /agent/thread-claims",
            || {
                self.client
                    .claim(channel_id, root, &self.holder, self.ttl_sec, scope)
            },
        ) {
            Ok(r) => r,
            Err(e) => {
                eprintln!(
                    "[threadClaims] {thread}: 임대를 확인하지 못했다 — 이번 폴에는 띄우지 않는다({e})"
                );
                return ClaimHold::Busy;
            }
        };
        let key = work_turn_key(&thread, granted.as_deref());
        match outcome {
            ClaimOutcome::Taken => ClaimHold::Busy,
            ClaimOutcome::Outdated => {
                self.warn_outdated();
                ClaimHold::Busy
            }
            ClaimOutcome::Unsupported => {
                self.warn_unsupported();
                let mut held = lock(&self.held);
                if !may_take(&held, &key) {
                    return ClaimHold::Busy;
                }
                held.insert(key.clone());
                ClaimHold::Held(Box::new(NoClaim {
                    key,
                    held: Arc::clone(&self.held),
                    released: AtomicBool::new(false),
                }))
            }
            ClaimOutcome::Held => {
                {
                    let mut held = lock(&self.held);
                    if held.contains(&key) {
                        return ClaimHold::Busy;
                    }
                    if may_take(&held, &key) {
                        held.insert(key.clone());
                    } else {
                        drop(held);
                        eprintln!(
                            "[threadClaims] {key}: 같은 스레드에서 '' 와 작업 임대를 섞지 않는다 — 방금 잡은 것을 놓고 Busy"
                        );
                        if let Err(e) =
                            self.client
                                .release(channel_id, root, &self.holder, granted.as_deref())
                        {
                            eprintln!("[threadClaims] {key}: 놓기 실패 — 만료가 놓는다({e})");
                        }
                        return ClaimHold::Busy;
                    }
                }
                if let Some(w) = granted.as_deref() {
                    eprintln!("[threadClaims] {thread}: 작업 {w} 임대");
                }
                ClaimHold::Held(Box::new(
                    self.start(key, channel_id, root, granted, on_lost),
                ))
            }
        }
    }

    fn warn_outdated(&self) {
        if !self.warned_outdated.swap(true, Ordering::SeqCst) {
            eprintln!(
                "[threadClaims] 서버가 이 기기의 오퍼레이터 판이 낮다고 새 스레드 임대를 거절했다(operator_outdated) — 앱을 업데이트할 때까지 새 턴을 띄우지 않는다"
            );
        }
    }

    fn warn_unsupported(&self) {
        if !self.warned_unsupported.swap(true, Ordering::SeqCst) {
            eprintln!(
                "[threadClaims] 서버가 스레드 임대를 모른다(옛 서버) — 이 러너 안의 스레드 잠금만으로 띄운다"
            );
        }
    }

    fn start(
        &self,
        key: String,
        channel_id: &str,
        root: &str,
        work: Option<String>,
        on_lost: Option<OnLost>,
    ) -> HeldClaim<C> {
        let shared = Arc::new(Shared {
            client: Arc::clone(&self.client),
            channel_id: channel_id.to_string(),
            root: root.to_string(),
            work,
            holder: self.holder.clone(),
            key,
            released: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            wire: Mutex::new(()),
            held: Arc::clone(&self.held),
        });
        let (s, ttl) = (Arc::clone(&shared), self.ttl_sec);
        let timer = Timer::every(self.heartbeat, move || {
            // 놓기와 같은 잠금 — 박동이 날아가는 동안에는 놓지 않고, 놓은 뒤에는 박동하지 않는다.
            let _wire = lock(&s.wire);
            if s.released.load(Ordering::SeqCst) {
                return false;
            }
            let scope = ClaimScope {
                work_id: s.work.as_deref(),
                cause_message_id: None,
            };
            match s
                .client
                .claim(&s.channel_id, &s.root, &s.holder, ttl, scope)
                .map(|(o, _)| o)
            {
                // 박동이 받는 판 거절(`Outdated`)도 잃음이다 — 서버는 쥔 임대의 박동을 판과 상관없이
                // 받으므로, 이 답은 그 임대를 더는 쥐고 있지 않다는 뜻이다. 닫힌 쪽으로 접는다.
                Ok(ClaimOutcome::Taken | ClaimOutcome::Outdated) => {
                    if !s.lost.swap(true, Ordering::SeqCst) {
                        eprintln!(
                            "[threadClaims] {}: 임대를 잃었다 — 박동이 거절됐다(다른 러너가 넘겨받았거나 임대가 사라졌다). 이 턴을 접는다",
                            s.key
                        );
                        if let Some(f) = &on_lost {
                            f();
                        }
                    }
                    false
                }
                // 일시 오류는 다음 박동이 민다(만료 전에 두 번 더).
                Ok(ClaimOutcome::Held | ClaimOutcome::Unsupported) | Err(_) => true,
            }
        });
        HeldClaim {
            shared,
            timer: Mutex::new(Some(timer)),
        }
    }

    /// 이 프로세스가 쥐고(또는 놓고) 있는 스레드 수(진단·시험용).
    pub fn held_count(&self) -> usize {
        lock(&self.held).len()
    }
}

struct Shared<C: ClaimClient> {
    client: Arc<C>,
    channel_id: String,
    root: String,
    /// 서버가 준 작업 — 박동·놓기에 되싣는다(`None` = 스레드 전체, 옛 본문).
    work: Option<String>,
    holder: String,
    key: String,
    released: AtomicBool,
    lost: AtomicBool,
    /// 박동과 놓기를 한 줄로 세운다.
    wire: Mutex<()>,
    held: Arc<Mutex<HashSet<String>>>,
}

/// 작업을 정하는 잡기가 끝나면(어느 길로든) 그 스레드를 `resolving` 에서 뺀다.
struct Resolving<'a> {
    set: &'a Mutex<HashSet<String>>,
    thread: &'a str,
}

impl Drop for Resolving<'_> {
    fn drop(&mut self) {
        lock(self.set).remove(self.thread);
    }
}

/// 잡은 임대의 손잡이.
pub struct HeldClaim<C: ClaimClient> {
    shared: Arc<Shared<C>>,
    timer: Mutex<Option<Timer>>,
}

impl<C: ClaimClient> ThreadClaimHandle for HeldClaim<C> {
    fn release(&self) {
        let s = &self.shared;
        if s.released.swap(true, Ordering::SeqCst) {
            return;
        }
        // 박동을 멈추고, 날아가는 박동이 끝나기를 기다린 뒤 놓는다.
        drop(lock(&self.timer).take());
        let _wire = lock(&s.wire);
        if let Err(e) = s
            .client
            .release(&s.channel_id, &s.root, &s.holder, s.work.as_deref())
        {
            eprintln!("[threadClaims] {}: 놓기 실패 — 만료가 놓는다({e})", s.key);
        }
        lock(&s.held).remove(&s.key);
    }
    fn fenced(&self) -> bool {
        self.shared.lost.load(Ordering::SeqCst)
    }
    fn work(&self) -> Option<&str> {
        self.shared.work.as_deref()
    }
}

impl<C: ClaimClient> Drop for HeldClaim<C> {
    /// 놓기를 잊거나 패닉으로 풀려도 놓는다 — 놓지 않으면 같은 스레드가 이 프로세스에서 영영 `Busy` 다.
    fn drop(&mut self) {
        self.release();
    }
}

/// 옛 서버 — 잃을 임대가 없다. 이 프로세스 안의 스레드 잠금(열쇠)만 쥐고, 놓기·Drop 에서 지운다.
struct NoClaim {
    key: String,
    held: Arc<Mutex<HashSet<String>>>,
    released: AtomicBool,
}

impl ThreadClaimHandle for NoClaim {
    fn release(&self) {
        if !self.released.swap(true, Ordering::SeqCst) {
            lock(&self.held).remove(&self.key);
        }
    }
}

impl Drop for NoClaim {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
#[path = "thread_claims_tests.rs"]
mod tests;
