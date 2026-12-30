//! 정본 `createMentionScheduler().runOne` 의 결말 갈래(B4-1b-2b-2a) — 턴 임대 판정, 턴이 끝난 뒤의 성공·실패 갈래,
//! 그리고 `finally` 의 장부 정리. 하네스 턴 자체(`withAccountFailover` + `runMentionTurn`)는 이 모듈 밖이다:
//! 호출자가 턴을 돌린 뒤 그 결과를 [`TurnEnd`] 로 접어 [`settle`] 에 넘긴다.
//!
//! 순서는 정본 그대로다.
//! - 임대 판정([`lease_gate`]): 409 `lease_used`·무응답은 8분 동안 조용히 미뤘다 다시 묻는다(시도로 세지 않는다).
//!   상한까지 409 면 실패 통지 → 읽음 → 회계 지움 → 임대 놓기. 무응답은 상한 뒤 비밀 없이 돈다.
//! - 성공: 회계 지움 → 읽음 → 임대 놓기 → 펜싱됐으면 표지 → 종료 요청 전달.
//! - 펜싱(스레드 임대 잃음): 읽음·통지·회계 없이 이번 시도를 세지 않고 표지만 남긴다 — 넘겨받은 러너가 잇는다.
//! - 계정 관문: 재기동(상한 5회·2시간). 상한이면 읽음 처리로 흘려보낸다.
//! - 재시도로 낫지 않는 실패(한도·세션 충돌·API 키 연결·스레드에 지정한 모델 거절·정지): 실패 통지 → 읽음 → 회계 지움 → 임대 놓기.
//! - 사람의 [중단]: 실패 통지(「중단했다」) → 읽음 → 회계 지움 → 임대 놓기. 임대 잃음보다 먼저 보고, 다시 띄우지 않는다.
//! - 모델 거절(에이전트 설정의 모델이 없거나 쓸 권한이 없음): 알림 없이 백오프로 다시 띄우다가 같은 부름에서
//!   [`MODEL_REJECT_MAX`](crate::mention_scheduler::MODEL_REJECT_MAX) 번 이어지면 실패 통지 하나로 닫는다. 횟수는 서버의 깨움 행에도
//!   적어, 러너가 다시 뜨거나 다른 기기가 이어받아도 잇는다.
//! - 모델 회사의 429: 진행 글 한 번(넘겨받은 일을 닫지 않는다)과 백오프. 이 부름을 [`RATE_LIMIT_FOLD_MS`] 넘게 쥐었으면 서버에 다시
//!   깨워 달라고 하고, **그 답을 받은 뒤에만** 읽음 → 회계 지움 → 임대 놓기. 서버가 받지 않으면(옛 서버·꺼짐·안 닿음) 계속 백오프다.
//! - 그 밖: 재시도 통지(entry 당 1회)와 백오프. 횟수로 포기하지 않는다 — 백오프 간격으로 계속 다시 띄운다.
//!
//! 통지 실패는 관측의 실패라 판정을 바꾸지 않는다(로그 한 줄). 읽음 처리 실패는 장부의 「읽음 남음」으로 간다
//! ([`Ledger::mark_read_result`]) — 턴을 다시 띄우지 않고 다음 폴에 읽음 처리만 다시 한다.
//! 통지 본문은 [`FailNotice`] 값으로 넘기고 문구 조립은 받는 쪽(B4-2 멘션 턴 본체) 몫이다 — 화면 원문은 여기 없다.

use crate::mention_ledger::{GateRequeueOutcome, Ledger, LongWait, RebuildWait};
use crate::mention_scheduler::{MODEL_REJECT_MAX, RATE_LIMIT_FOLD_MS};
use crate::turn_notice::retry_reason;

/// 정본 `secretLeases.acquire` 의 결과.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseState {
    /// 받았거나, 이 러너가 턴 임대를 쓰지 않는다.
    Ready,
    /// 비밀이 없는 등 — 임대 없이 돈다(정본이 삼키는 거절).
    Declined,
    /// 409 — 앞 러너가 받아 갔다.
    LeaseUsed,
    /// 409 — 다른 기기가 **지금** 돌리고 있다(V10c). 실패로 알리지 않고 물러나 기다린다.
    HeldElsewhere,
    /// 409 — 이 기기에서는 그 자격 단계를 못 쓴다(서버가 조용한 기다림이라고 답함). 8분 상한 없이 길게 기다린다.
    TierWait,
    /// 무응답.
    Unreachable,
    /// X5c — 임대가 부품과 다른 하네스·모델을 실었다. 임대는 쥔 채 그 값으로 다시 짓는다.
    Rebuild,
}

/// 턴 임대 판정의 결말.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseGate {
    /// 턴을 돌린다.
    Run,
    /// 조용히 미뤘다 — 이 턴은 여기서 끝(시도로 세지 않음).
    Deferred,
    /// 임대도 자리도 놓지 않고 그 자리에서 부품을 다시 짓는다 — 턴은 아직 도는 중이다.
    Rebuild,
    /// 상한까지 409 — 실패 통지·읽음 처리까지 했다.
    GaveUp,
}

/// 하네스 턴이 끝난 모양(정본 `try` 의 반환과 `catch` 의 오류 갈래를 접은 것).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// 답을 냈다. `stop_requested_at` 은 턴이 받은 종료 요청 시각.
    Done {
        stop_requested_at: Option<String>,
    },
    /// 계정 관문 때문에 접었다(`AccountGateRequeueError`). `queued` 면 그 계정 설정 폴더의 표식이 지워진 뒤.
    GateRequeue {
        why: String,
        queued_config_dir: Option<String>,
    },
    /// 사용량 한도. `api_line` 은 하네스가 자기 기록에 적은 오류 한 줄(화면이 아니다).
    /// `marked` 는 서버가 이 턴의 임대 줄에 한도 표지를 적었다는 답(H12-B″) — 그러면 실패 글 대신 한 번 다시 띄운다.
    Quota {
        resets_at: Option<String>,
        api_line: Option<String>,
        marked: bool,
    },
    SessionConflict {
        message: String,
    },
    /// API 키 연결 실패. `recallable` 은 정본 `providerLaneRecallable(code)`.
    ProviderLane {
        code: String,
        recallable: bool,
    },
    ThreadModelRejected {
        model: Option<String>,
        effort: Option<String>,
        api_error: String,
    },
    /// 하네스가 「모델이 없거나 쓸 수 없다」고 답했다(스레드 지정이 아닌 모델). `api_error` 는 가린 한 줄.
    ModelRejected {
        api_error: String,
    },
    /// 지금 안 쓰는 하네스(플래그가 꺼짐)라 띄우지 않았다.
    HarnessOff {
        harness: &'static str,
    },
    /// 하네스 정지. `screen` 은 정지 순간 화면 판정(`gate`·`idle`·`stuck`), `screen_line` 은 가린 한 줄.
    Stall {
        stall_ms: u64,
        screen: Option<String>,
        screen_line: Option<String>,
    },
    /// 사람이 [중단] 해 답 없이 끝났다 — 실패 글 한 번·읽음 처리로 끝내고 다시 띄우지 않는다.
    Canceled,
    /// 쓸 수 있는 계정이 남지 않았다 — 마지막 계정까지 로그인이 거절됐다. 다시 띄워도 같은 자리라 한 번 알리고 끝낸다.
    /// `err_text` 는 [`Self::Other`] 와 같은 문장. `marked` 는 로그인이 없다는 알림을 받은 서버가 이 기기의 로그인 줄을 잠시 빼
    /// 두었다는 답 — 그러면 실패 글 대신 한 번 다시 띄운다(다음 자격으로 간다).
    LoginRefused {
        err_text: String,
        marked: bool,
    },
    /// 그 밖의 실패. `err_text` 는 사람이 보는 자리에 실을 문장(준비 실패면 종류만).
    /// `rate_limited` 는 모델 회사의 429 로 끝났다는 표지 — 기다리면 풀리므로 실패 글 대신 진행 글로 알린다.
    Other {
        err_text: String,
        rate_limited: bool,
    },
}

/// 임대가 없어 못 띄운 턴의 까닭 — 아는 만큼만 말한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoLeaseWhy {
    /// 부름이 너무 오래돼 서버가 주지 않았다(서버가 그렇다고 답했다).
    CallTooOld,
    /// 이 러너가 받았는데 오퍼레이터가 찾지 못한다.
    Lost,
    /// 이 러너가 받은 허가가 만료됐고 새로 받지 못했다.
    Expired,
    /// 모른다 — 다른 까닭의 거절, 옛 서버, 서버에 안 닿음.
    Unknown,
}

/// 스레드에 남길 실패 통지(정본 `harkroom.fail` 의 본문 + 표지). 본문 문구는 받는 쪽이 조립한다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailBody {
    LeaseLost,
    /// 실행 허가를 아직 못 받아 계속 기다린다 — 실패가 아니라 진행 글이다.
    LeaseWaiting,
    /// 재시도하는 사이 실행 허가가 만료됐고 새로 받지 못했다.
    LeaseExpired,
    /// 이 기기에서 쓸 자격 단계를 긴 상한까지 받지 못했다.
    TierWaitCap,
    Quota {
        resets_at: Option<String>,
        /// 풀리는 때를 시각으로 읽은 값(RFC 3339) — `message.fail` 의 `waitUntil`. 글자를 못 읽으면 없다.
        wait_until: Option<String>,
    },
    SessionConflict,
    ProviderLane {
        code: String,
    },
    /// 턴 임대가 없어 띄우지 않았다(`no_lease`).
    NoLease {
        why: NoLeaseWhy,
    },
    /// 같은 부름에서 모델 거절이 상한까지 이어졌다.
    ModelRejected {
        api_error: String,
    },
    /// 지금 안 쓰는 하네스라 띄우지 않았다.
    HarnessOff {
        harness: &'static str,
    },
    ThreadModelRejected {
        model: Option<String>,
        effort: Option<String>,
        api_error: String,
    },
    Stall {
        stall_ms: u64,
        screen: Option<String>,
        screen_line: Option<String>,
    },
    /// 사람이 [중단] 했다 — 다시 시도하지 않는다.
    Canceled,
    /// 쓸 수 있는 계정이 남지 않았다. 계정마다의 까닭은 계정 축 흔적이 붙는다.
    LoginRefused {
        reason: Option<String>,
    },
    /// 429 가 이어져 접는다. 서버가 예약을 세우면 이 글은 서지 않는다 — 못 세웠을 때의 실패 글이다.
    RateLimited,
    /// 정본 `retryNotice(tried, reason)`.
    Retry {
        tried: u32,
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailNotice {
    pub body: FailBody,
    pub retryable: bool,
    pub what: String,
    pub reason: Option<String>,
    /// 실패 표지(`provider_lane`·`thread_model_rejected`).
    pub code: Option<&'static str>,
    /// `provider_lane` 의 세부 코드.
    pub lane_code: Option<String>,
}

/// 결말이 밖에 하는 일(정본 `deps` 중 runOne 결말 몫).
pub trait SettleDeps {
    fn now(&self) -> u64;
    /// 실패 통지. 계정 축 흔적(`withAccountTrail`)은 받는 쪽이 붙인다.
    fn fail(&mut self, notice: &FailNotice) -> Result<(), String>;
    /// 다시 시도하는 중이라는 알림 — 진행 글이다. 실패 글(`fail`)과 달리 넘겨받은 일을 닫지 않는다.
    fn waiting(&mut self, body: &FailBody) -> Result<(), String>;
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String>;
    /// 이 부름의 턴이 모델 거절로 끝났는지를 서버에 적고 이어진 횟수를 받는다. 모르면 `None` — 러너 안의 수로 센다.
    fn note_model_reject(&mut self, rejected: bool) -> Option<u32>;
    /// 이 기기에서 모델 서버에 닿지 못했다고 서버에 알린다. 서버가 그 키 줄을 이 기기에서 잠시 비켜 두었으면 참이다.
    fn report_unreachable(&mut self) -> bool {
        false
    }
    /// 이 부름에 임대가 없는 까닭.
    fn no_lease_why(&self) -> NoLeaseWhy;
    /// 턴 임대 놓기(정본 `secretLeases.release`, 실패는 삼킨다).
    fn release_lease(&mut self);
    /// 임대 잃음 표지(정본 `noticeFenced`, 실패는 삼킨다).
    fn notice_fenced(&mut self);
    /// 정본 `turnOutcome` — 성공이면 `true`, 하네스 API 오류로 끝났으면 `false`.
    fn turn_outcome(&mut self, ok: bool);
    fn stop_requested(&mut self, at: &str);
    fn log(&mut self, line: &str);
}

/// 정본 `finish` — 묶음이면 구성원 전부 읽음 처리하고 장부에 결말을 적는다.
fn finish(ledger: &mut Ledger, deps: &mut dyn SettleDeps, lead: i64) {
    let ids = ledger.finish_ids(lead);
    if ids.is_empty() {
        return;
    }
    let ok = match deps.mark_read(&ids) {
        Ok(()) => true,
        Err(e) => {
            deps.log(&format!(
                "entry {} 읽음 처리 실패(턴은 끝났다 — 다시 띄우지 않고 다음 폴에 읽음 처리만 다시 한다): {e}",
                join_ids(&ids)
            ));
            false
        }
    };
    let now = deps.now();
    ledger.mark_read_result(&ids, ok, now);
}

fn join_ids(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

fn send_fail(deps: &mut dyn SettleDeps, notice: &FailNotice, label: &str) {
    if let Err(e) = deps.fail(notice) {
        deps.log(&format!("{label} 통지 발화 실패(읽음 처리 계속): {e}"));
    }
}

/// 실패 통지 → 읽음 → 회계 지움 → 임대 놓기(재시도로 낫지 않는 갈래의 공통 끝).
fn fail_and_finish(
    ledger: &mut Ledger,
    deps: &mut dyn SettleDeps,
    lead: i64,
    notice: &FailNotice,
    label: &str,
) {
    send_fail(deps, notice, label);
    finish(ledger, deps, lead);
    ledger.settle(lead);
    deps.release_lease();
}

/// 모델 서버에 닿지 못한 부름을 실패로 알리기 전에 보는 횟수.
pub const MODEL_UNREACHABLE_TRIES: u32 = 3;

/// 턴 임대 판정(정본 runOne 머리). `tried` 는 이번 시도 번호.
pub fn lease_gate(
    ledger: &mut Ledger,
    deps: &mut dyn SettleDeps,
    lead: i64,
    tried: u32,
    state: LeaseState,
) -> LeaseGate {
    // V10c — 그 기기가 끝내면 읽음이 서서 폴이 이 멘션을 더 주지 않고, 박동이 끊기면 서버가 이 칸을 빼고 답해 아래 상한 길로 간다.
    if state == LeaseState::HeldElsewhere {
        let now = deps.now();
        ledger.held_elsewhere(lead, tried, now);
        return LeaseGate::Deferred;
    }
    // 자격 단계 기다림 — 판에서 다른 기기가 잡으면 읽음이 서서 폴이 이 멘션을 더 주지 않고, 줄이 풀리면 다음 물음에 임대가 온다.
    // 8분 상한(`lease_wait`)은 타지 않는다. 긴 상한을 넘으면 「임대 잃음」이 아니라 까닭을 적은 실패 글 하나로 알린다.
    if state == LeaseState::TierWait {
        let now = deps.now();
        if ledger.tier_wait(lead, tried, now) {
            return LeaseGate::Deferred;
        }
        ledger.lease_settled(lead);
        deps.log(&format!(
            "이 기기에서 쓸 자격 단계를 {}분 동안 받지 못했다(409 credential_tier_wait) — 돌리지 않고 실패로 알린다",
            crate::mention_scheduler::TIER_WAIT_MAX_MS / 60_000
        ));
        let notice = FailNotice {
            body: FailBody::TierWaitCap,
            retryable: true,
            what: "이 기기에서 쓸 실행 자격이 없어 이 부름을 시작하지 못했다".into(),
            reason: Some(
                "먼저 쓸 자격 단계의 계정이 이 기기에 없거나 다 쓰이고 있고, 그 사이 다른 기기도 이 일을 잡지 않았다 — 그 자격이 있는 기기를 켜거나 다시 부르면 새로 고른다"
                    .into(),
            ),
            code: None,
            lane_code: None,
        };
        fail_and_finish(ledger, deps, lead, &notice, "자격 단계 기다림 상한");
        return LeaseGate::GaveUp;
    }
    if matches!(state, LeaseState::LeaseUsed | LeaseState::Unreachable) {
        let now = deps.now();
        if ledger.lease_wait(lead, tried, now) {
            return LeaseGate::Deferred;
        }
        // 상한이 지나도 부름을 닫지 않는다 — 앞 임대가 풀리면 그때 돈다. 기다린다는 글은 부름마다 한 번이고, 긴 상한에서만 닫는다.
        if state == LeaseState::LeaseUsed {
            match ledger.lease_wait_long(lead, tried, now) {
                LongWait::Quiet => return LeaseGate::Deferred,
                LongWait::Tell => {
                    if let Err(e) = deps.waiting(&FailBody::LeaseWaiting) {
                        deps.log(&format!(
                            "실행 허가를 기다린다는 글을 못 올렸다(계속 기다린다): {e}"
                        ));
                    }
                    return LeaseGate::Deferred;
                }
                LongWait::GiveUp => {}
            }
        }
    }
    if state == LeaseState::Rebuild {
        let now = deps.now();
        match ledger.rebuild_wait(lead, tried, now) {
            RebuildWait::Now => return LeaseGate::Rebuild,
            RebuildWait::Later => return LeaseGate::Deferred,
            RebuildWait::GiveUp => {}
        }
    }
    ledger.lease_settled(lead);
    // X5c — 상한까지 다시 짓고도 하네스가 어긋났다. 어긋난 채로 돌리지 않는다(그 하네스용 자격을 다른 하네스에 싣지 않는다).
    if state == LeaseState::Rebuild {
        deps.log("임대 하네스와 지은 하네스가 상한까지 어긋났다 — 돌리지 않고 실패로 알린다");
        let notice = FailNotice {
            body: FailBody::LeaseLost,
            retryable: true,
            what: "이 부름의 하네스를 실행 허가와 맞추지 못했다".into(),
            reason: Some(
                "서버가 고른 하네스로 명령을 짓지 못해 시작하지 않았다 — 다시 부르면 새 허가로 돈다".into(),
            ),
            code: None,
            lane_code: None,
        };
        fail_and_finish(ledger, deps, lead, &notice, "하네스 어긋남");
        return LeaseGate::GaveUp;
    }
    if state == LeaseState::LeaseUsed {
        deps.log(&format!(
            "턴 임대를 {}분 동안 다시 받지 못했다(409 lease_used) — 돌리지 않고 실패로 알린다",
            crate::mention_scheduler::LEASE_LONG_WAIT_MAX_MS / 60_000
        ));
        let expired = deps.no_lease_why() == NoLeaseWhy::Expired;
        let notice = FailNotice {
            body: if expired {
                FailBody::LeaseExpired
            } else {
                FailBody::LeaseLost
            },
            retryable: true,
            what: if expired {
                "실행 허가가 만료됐고 새로 받지 못했다"
            } else {
                "이 부름의 실행 허가를 다시 받지 못했다"
            }
            .into(),
            reason: Some(
                "비밀·API 연결·머지를 쓸 수 없는 턴이라 시작하지 않았다 — 다시 부르면 새 허가로 돈다"
                    .into(),
            ),
            code: None,
            lane_code: None,
        };
        fail_and_finish(ledger, deps, lead, &notice, "임대 잃음");
        return LeaseGate::GaveUp;
    }
    LeaseGate::Run
}

/// 턴 결말(정본 runOne 의 `try` 끝 + `catch`). `fenced` 는 이 턴이 쥔 스레드 임대를 잃었다는 신호,
/// `harness_api_error` 는 오류에 하네스 API 오류 줄이 실렸는가(정본 `turnOutcome(false)`).
/// 계정 축 소진 판정(`noticeHarnessLogin`·`exitIfUnrecoverable`)은 호출자가 이 함수 **앞에서** 한다 — 물러남이 통지보다 먼저다.
pub fn settle(
    ledger: &mut Ledger,
    deps: &mut dyn SettleDeps,
    lead: i64,
    tried: u32,
    end: TurnEnd,
    fenced: bool,
    harness_api_error: bool,
) {
    if let TurnEnd::Done { stop_requested_at } = end {
        deps.turn_outcome(true);
        finish(ledger, deps, lead);
        ledger.settle(lead);
        deps.release_lease();
        // 답을 낸 뒤 잃었으면 답은 이미 나갔다 — 읽음은 그대로 두고 접혔다는 사실만 남긴다.
        if fenced {
            deps.notice_fenced();
        }
        if let Some(at) = stop_requested_at {
            deps.stop_requested(&at);
        }
        return;
    }
    if harness_api_error {
        deps.turn_outcome(false);
    }
    // 사람의 [중단] 이 임대 잃음보다 먼저다 — 넘겨받은 러너가 이어 돌리면 멈추라고 한 턴이 되살아난다.
    if end == TurnEnd::Canceled {
        deps.log("사람이 턴을 중단했다 — 재시도하지 않는다(읽음 처리한다)");
        let notice = FailNotice {
            body: FailBody::Canceled,
            retryable: true,
            what: crate::fail_text::CANCELED_WHAT.into(),
            reason: Some(crate::fail_text::CANCELED_REASON.into()),
            code: Some(crate::fail_text::CANCELED_CODE),
            lane_code: None,
        };
        fail_and_finish(ledger, deps, lead, &notice, "중단");
        return;
    }
    // 임대를 잃어 접혔다 — 실패가 아니다. 오류 종류가 아니라 신호로 가른다.
    if fenced {
        ledger.uncount(lead, tried);
        deps.release_lease();
        deps.log("스레드 임대를 잃어 턴을 접었다 — 넘겨받은 러너가 잇는다");
        deps.notice_fenced();
        return;
    }
    match end {
        TurnEnd::Done { .. } | TurnEnd::Canceled => unreachable!("handled above"),
        TurnEnd::GateRequeue {
            why,
            queued_config_dir,
        } => {
            deps.release_lease();
            let dir = if why == "queued" {
                queued_config_dir.as_deref()
            } else {
                None
            };
            let now = deps.now();
            match ledger.gate_requeue(lead, tried, dir, now) {
                GateRequeueOutcome::GiveUp { count } => {
                    deps.log(&format!(
                        "계정 관문 — 다시 띄우기 상한({count}회) — 읽음 처리한다"
                    ));
                    finish(ledger, deps, lead);
                }
                GateRequeueOutcome::Requeue { count } => deps.log(&format!(
                    "계정 관문 — 턴을 접고 다시 띄운다({why}, {count}/{})",
                    crate::mention_scheduler::GATE_REQUEUE_MAX
                )),
            }
        }
        TurnEnd::Quota {
            resets_at,
            api_line,
            marked,
        } => {
            // H12-B″ — 서버가 이 임대 줄에 표지를 적었으면 실패 글 대신 1회 다시 띄운다. 임대를 먼저 놓아야 서버가 「끝난 임대 +
            // 그 임대가 살아 있는 동안 적힌 표지」를 보고 새 임대(표지 없는 다른 자격)를 준다. 두 번째 한도는 아래 실패 글로 간다.
            if marked && ledger.quota_requeue(lead, tried) {
                deps.release_lease();
                deps.log(&format!(
                    "사용량 한도 — 서버가 표지를 적었다, 다른 자격으로 한 번 다시 띄운다 (풀림: {})",
                    resets_at.as_deref().unwrap_or("알 수 없음")
                ));
                return;
            }
            let api = if resets_at.is_none() {
                api_line
                    .map(|l| format!(" 하네스 오류: {}", l.chars().take(200).collect::<String>()))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            deps.log(&format!(
                "사용량 한도 — 재시도하지 않는다 (풀림: {}){api}",
                resets_at.as_deref().unwrap_or("알 수 없음")
            ));
            let reason = match &resets_at {
                None => "한도가 풀리는 시각을 읽지 못했다".to_string(),
                Some(at) => format!("{at} 에 풀린다"),
            };
            // 하네스가 적은 글자(`7pm (Asia/Seoul)`)를 시각으로 — 못 읽으면 지금처럼 기다림 없는 실패다.
            let wait_until = resets_at.as_deref().and_then(|t| {
                harkroom_accounts::reset_time::reset_wait_until(t, deps.now() as f64)
            });
            let notice = FailNotice {
                body: FailBody::Quota {
                    resets_at,
                    wait_until,
                },
                retryable: true,
                what: "사용량 한도로 답하지 못했다".into(),
                reason: Some(reason),
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "한도");
        }
        TurnEnd::SessionConflict { message } => {
            deps.log(&format!(
                "하네스 세션 충돌 — 재시도하지 않는다 (러너의 세션 상태와 하네스 디스크가 어긋났다): {message}"
            ));
            let notice = FailNotice {
                body: FailBody::SessionConflict,
                retryable: false,
                what: "하네스 세션 상태가 어긋나 답하지 못했다".into(),
                reason: Some(
                    "운영자가 러너 로그를 확인해야 한다 — 다시 불러도 같은 자리에서 실패한다"
                        .into(),
                ),
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "세션 충돌");
        }
        TurnEnd::ProviderLane { code, .. } if code == crate::fail_text::NO_LEASE_CODE => {
            let why = deps.no_lease_why();
            deps.log(&format!("턴 임대가 없다 — 재시도하지 않는다: {why:?}"));
            let (what, reason, lane_code) = match why {
                NoLeaseWhy::CallTooOld => (
                    "요청이 오래돼 실행하지 않았다",
                    "서버는 오래 처리되지 않은 부름에 실행 허가를 주지 않는다 — 아직 필요하면 새로 부르면 된다",
                    crate::fail_text::CALL_TOO_OLD_CODE,
                ),
                NoLeaseWhy::Lost => (
                    "실행 허가가 없어 턴을 띄우지 않았다",
                    "앞서 받은 허가를 이 기기의 오퍼레이터에서 찾지 못했다 — 다시 부르면 새 허가로 뜬다",
                    crate::fail_text::NO_LEASE_CODE,
                ),
                NoLeaseWhy::Expired => (
                    "실행 허가가 만료됐고 새로 받지 못했다",
                    "재시도하는 사이 허가 시간이 지났고 서버가 새 허가를 주지 않았다 — 다시 부르면 새 허가를 청한다",
                    crate::fail_text::NO_LEASE_CODE,
                ),
                NoLeaseWhy::Unknown => (
                    "실행 허가가 없어 턴을 띄우지 않았다",
                    "허가를 받지 못한 까닭은 확인하지 못했다 — 다시 부르면 새 허가를 청한다",
                    crate::fail_text::NO_LEASE_CODE,
                ),
            };
            let notice = FailNotice {
                body: FailBody::NoLease { why },
                retryable: true,
                what: what.into(),
                reason: Some(reason.into()),
                code: Some("provider_lane"),
                lane_code: Some(lane_code.into()),
            };
            fail_and_finish(ledger, deps, lead, &notice, "임대 없음");
        }
        // 잠깐 끊긴 것일 수 있어 바로 실패로 닫지 않는다. 서버가 받아 적었으면 임대를 놓고 새로 청한다 — 다른 기기나 다음 자격으로
        // 간다. 아니면 이 기기에서 조용히 몇 번 더 본다(한 번에 몇 초다). 횟수는 이 까닭만 센다 — 다른 까닭으로 쉰 시도가 몫을 줄이지 않는다.
        TurnEnd::ProviderLane { code, .. }
            if code == crate::fail_text::MODEL_UNREACHABLE_CODE
                && ledger.unreachable_count(lead) + 1 < MODEL_UNREACHABLE_TRIES =>
        {
            let seen = ledger.note_unreachable(lead);
            if deps.report_unreachable() && ledger.unreachable_requeue(lead, tried) {
                deps.release_lease();
                deps.log("이 기기에서 모델 서버에 닿지 못했다 — 다른 자격·기기로 다시 청한다");
                return;
            }
            deps.log(&format!(
                "이 기기에서 모델 서버에 닿지 못했다 ({seen}/{MODEL_UNREACHABLE_TRIES}) — 잠시 뒤 다시 본다"
            ));
            let now = deps.now();
            ledger.retry_quietly(lead, tried, now);
        }
        // 요청이 몰려 키를 못 꺼냈을 뿐이다 — 부름을 끝내지 않고 아래 「그 밖의 실패」처럼 쉬었다 다시 띄운다. 곧 풀리는 일이라 오래 이어질 때만 한 번 알린다.
        TurnEnd::ProviderLane { code, .. } if code == crate::fail_text::RATE_LIMITED_CODE => {
            deps.log(&format!(
                "API 키를 꺼내는 요청이 잠깐 막혔다 ({tried}회째) — 쉬었다 다시 시도한다: {code}"
            ));
            let now = deps.now();
            if tried < crate::fail_text::RATE_LIMITED_NOTICE_AT {
                ledger.retry_quietly(lead, tried, now);
            } else if ledger.retry_later(lead, tried, now) {
                let reason = Some(crate::fail_text::RATE_LIMITED_REASON.to_owned());
                let notice = FailNotice {
                    body: FailBody::Retry {
                        tried,
                        reason: reason.clone(),
                    },
                    retryable: true,
                    what: "API 키를 꺼내는 요청이 몰려 턴을 아직 띄우지 못했다".into(),
                    reason,
                    code: None,
                    lane_code: None,
                };
                if let Err(e) = deps.fail(&notice) {
                    deps.log(&format!("재시도 통지 발화 실패(재시도는 계속된다): {e}"));
                }
            }
        }
        TurnEnd::ProviderLane { code, recallable } => {
            deps.log(&format!("API 키 연결 실패 — 재시도하지 않는다: {code}"));
            let (retryable, what, reason) = if code == crate::fail_text::KEY_CAP_CODE {
                // 하루 상한이 남아 있는 옛 서버의 답이다. 다시 불러도 자정 전에는 같은 자리에서 막힌다.
                (
                    false,
                    "API 키 하루 상한에 닿아 턴을 진행하지 못했다",
                    "상한은 한국 시각 자정에 풀린다 — 설정은 고칠 것이 없다",
                )
            } else if code == crate::fail_text::SANDBOX_MISSING_CODE {
                // 키·주소 문제가 아니다 — 기기에 격리 도구를 깔아야 풀린다. 깔기 전에는 다시 불러도 같은 자리에서 막힌다.
                (
                    false,
                    "이 기기에 bubblewrap(bwrap)이 없어 API 키 턴을 격리할 수 없어 띄우지 않았다",
                    "이 기기에서 sudo apt-get install -y bubblewrap 을 실행한 뒤 다시 불러야 한다 — 키 설정은 고칠 것이 없다",
                )
            } else if code == crate::fail_text::MODEL_UNREACHABLE_CODE {
                (
                    false,
                    "이 기기에서 모델 서버에 닿지 못해 API 키 턴을 띄우지 않았다",
                    "이 기기의 네트워크나 VPN 연결을 확인한 뒤 다시 불러야 한다 — 키 설정은 고칠 것이 없다",
                )
            } else if code == crate::fail_text::RELAY_UNAVAILABLE_CODE {
                (
                    false,
                    "이 기기의 모델 중계를 쓸 수 없어 API 키 턴을 띄우지 않았다",
                    "오퍼레이터를 다시 띄운 뒤 다시 불러야 한다 — 또 멈추면 API 주소·키를 확인한다",
                )
            } else if code == crate::fail_text::DEVICE_KEY_OWNER_ONLY_CODE {
                (
                    false,
                    "이 기기에만 설정된 API 키는 다른 사람이 시킨 일에 쓰지 않아 턴을 띄우지 않았다",
                    "에이전트 소유자가 직접 부르거나, 소유자가 서버에 저장한 키로 바꾼 뒤 다시 불러야 한다",
                )
            } else if code == crate::fail_text::KEY_OWNER_ONLY_CODE {
                (
                    false,
                    "다른 사람이 시킨 일에는 이 에이전트의 API 키를 쓰지 않아 턴을 띄우지 않았다",
                    "에이전트 소유자가 직접 부르거나, 소유자가 구독 로그인을 먼저 쓰게 바꾼 뒤 다시 불러야 한다",
                )
            } else if code == crate::fail_text::WORKSPACE_PROTECTED_CODE {
                // 키·주소 문제가 아니다 — 작업 폴더의 이름을 치워야 풀린다. 치우기 전에는 다시 불러도 같은 자리에서 막힌다.
                (
                    false,
                    "작업 폴더에 지시를 바꾸는 이름이 있어 API 키 턴을 띄우지 않았다",
                    "작업 폴더에서 그 이름(.claude·CLAUDE.md 등)을 치운 뒤 다시 불러야 한다 — 키 설정은 고칠 것이 없다",
                )
            } else if recallable {
                (
                    true,
                    "쓸 수 있는 실행 허가가 없어 턴을 띄우지 않았다",
                    "서버가 이 턴의 허가를 받아들이지 않았다 — 다시 부르면 새 허가로 뜬다",
                )
            } else {
                (
                    false,
                    "API 키 연결을 준비하지 못해 턴을 띄우지 않았다",
                    "데스크톱의 에이전트 설정에서 API 주소·키를 확인해야 한다 — 같은 설정으로는 다시 실패한다",
                )
            };
            // 옛 서버 호환(표지 거절 시 `unknown` → 표지 없이 다시)은 받는 쪽 `fail` 이 한다 — 정본과 같이
            // 입력 검증 거절(-32602)일 때만 다시 올린다(네트워크 실패는 두 번 갈 수 있어 다시 올리지 않는다).
            let notice = FailNotice {
                body: FailBody::ProviderLane { code: code.clone() },
                retryable,
                what: what.into(),
                reason: Some(reason.into()),
                code: Some("provider_lane"),
                lane_code: Some(code),
            };
            fail_and_finish(ledger, deps, lead, &notice, "API 키 연결 실패");
        }
        TurnEnd::HarnessOff { harness } => {
            deps.log(&format!("꺼진 하네스 — 띄우지 않는다: {harness}"));
            // 플래그나 설정을 바꾸기 전에는 다시 불러도 같다. 다른 하네스로 바꿔 돌리지 않는다.
            let notice = FailNotice {
                body: FailBody::HarnessOff { harness },
                retryable: false,
                what: format!("꺼진 하네스({harness})라 턴을 띄우지 않았다"),
                reason: Some(crate::fail_text::HARNESS_OFF_REASON.into()),
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "꺼진 하네스");
        }
        TurnEnd::ThreadModelRejected {
            model,
            effort,
            api_error,
        } => {
            deps.log(&format!(
                "스레드 지정 모델 거절 — 재시도하지 않는다 ({}·{}): {api_error}",
                model.as_deref().unwrap_or("-"),
                effort.as_deref().unwrap_or("-")
            ));
            let notice = FailNotice {
                body: FailBody::ThreadModelRejected {
                    model,
                    effort,
                    api_error,
                },
                retryable: false,
                what: "이 스레드에 지정한 모델을 하네스가 받지 않았다".into(),
                reason: Some(
                    "스레드 머리의 모델 칩에서 기본으로 되돌리거나 다른 모델을 골라야 한다 — 같은 지정으로는 다시 실패한다"
                        .into(),
                ),
                code: Some("thread_model_rejected"),
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "모델 거절");
        }
        TurnEnd::Stall {
            stall_ms,
            screen,
            screen_line,
        } => {
            deps.log("하네스 정지 — 재시도하지 않는다 (사람이 그 터미널을 봐야 한다)");
            let s = screen.as_deref();
            let what = if s == Some("idle") {
                "하네스가 답을 올리지 않고 차례를 끝냈다"
            } else {
                "하네스가 서 있어 답하지 못했다"
            };
            let reason = match s {
                Some("gate") => "그 터미널을 열어 화면의 확인 물음에 답해야 한다",
                Some("idle") => "다시 부르면 이어서 한다",
                Some("stuck") => "그 터미널을 열어 화면을 확인해야 한다",
                _ => {
                    "그 터미널을 열어 화면을 확인해야 한다 — 확인을 기다리는 물음이 서 있을 수 있다"
                }
            };
            let notice = FailNotice {
                retryable: s == Some("idle"),
                body: FailBody::Stall {
                    stall_ms,
                    screen,
                    screen_line,
                },
                what: what.into(),
                reason: Some(reason.into()),
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "정지");
        }
        TurnEnd::ModelRejected { api_error } => {
            let server = deps.note_model_reject(true);
            let count = ledger.model_reject(lead, server);
            if count < MODEL_REJECT_MAX {
                deps.log(&format!(
                    "모델 거절 ({count}/{MODEL_REJECT_MAX}) — 알리지 않고 다시 시도한다: {api_error}"
                ));
                let now = deps.now();
                ledger.retry_quietly(lead, tried, now);
                return;
            }
            deps.log(&format!(
                "모델 거절이 {count}번 이어졌다 — 재시도하지 않는다: {api_error}"
            ));
            let notice = FailNotice {
                body: FailBody::ModelRejected { api_error },
                retryable: false,
                what: "설정된 모델을 찾을 수 없거나 쓸 권한이 없어 답하지 못했다".into(),
                reason: Some(
                    "에이전트 설정에서 모델과 연결(로그인·API 키)을 확인한 뒤 새로 불러야 한다 — 같은 설정으로는 다시 실패한다"
                        .into(),
                ),
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "모델 거절");
        }
        TurnEnd::LoginRefused { err_text, marked } => {
            // 임대를 먼저 놓아야 서버가 새 임대를 준다. 두 번째로 오면(다음 자격이 없다) 아래 실패 글로 간다.
            if marked && ledger.quota_requeue(lead, tried) {
                deps.release_lease();
                deps.log("이 기기에 로그인이 없다 — 서버가 표지를 적었다, 다른 자격으로 한 번 다시 띄운다");
                return;
            }
            deps.log(&format!(
                "모든 계정의 로그인이 거절됐다 — 재시도하지 않는다: {err_text}"
            ));
            let reason = retry_reason(&err_text);
            let notice = FailNotice {
                body: FailBody::LoginRefused {
                    reason: reason.clone(),
                },
                retryable: true,
                what: "멘션에 답하지 못하고 턴이 끝났다".into(),
                reason,
                code: None,
                lane_code: None,
            };
            fail_and_finish(ledger, deps, lead, &notice, "로그인 거절");
        }
        TurnEnd::Other {
            err_text,
            rate_limited,
        } => {
            // 다른 까닭이 끼면 모델 거절은 이어진 것이 아니다.
            // 이 러너의 첫 시도면 앞 러너·다른 기기가 세던 수가 서버에 있을 수 있어 같이 되돌린다. 그 뒤로는 센 것이 있을 때만 보낸다.
            if ledger.model_reject_broken(lead) || tried == 1 {
                deps.note_model_reject(false);
            }
            deps.log(&format!("답변 실패 ({tried}회째): {err_text}"));
            let reason = retry_reason(&err_text);
            // 횟수 상한 없이 백오프 뒤 다시 띄운다 — 재시도 통지는 entry 당 1회. 통지가 실패해도 재시도 회계는 그대로 간다.
            let now = deps.now();
            // 429 는 같은 모델로 기다렸다 다시 한다. 실패 글을 올리면 러너는 계속하는데 넘겨받은 일이 실패로 닫힌다. 실패 통지를
            // 쓴 것으로 치지 않으므로, 뒤에 다른 까닭으로 실패하면 그때는 실패 글이 선다.
            if rate_limited {
                if now.saturating_sub(ledger.began(lead, now)) >= RATE_LIMIT_FOLD_MS {
                    let notice = FailNotice {
                        body: FailBody::RateLimited,
                        retryable: true,
                        what: "AI 서비스가 요청을 받지 않아(429) 답하지 못했다".into(),
                        reason: reason.clone(),
                        code: Some(crate::fail_text::CALL_RATE_LIMITED_CODE),
                        lane_code: None,
                    };
                    match deps.fail(&notice) {
                        Ok(()) => {
                            deps.log(
                                "429 가 이어져 이 부름을 접었다 — 다시 깨우는 것은 서버의 예약이다",
                            );
                            finish(ledger, deps, lead);
                            ledger.settle(lead);
                            deps.release_lease();
                            return;
                        }
                        Err(e) => deps.log(&format!(
                            "429 예약을 서버가 받지 않았다(러너가 계속 다시 시도한다): {e}"
                        )),
                    }
                }
                ledger.retry_quietly(lead, tried, now);
                if ledger.rate_limit_first(lead)
                    && let Err(e) = deps.waiting(&FailBody::Retry { tried, reason })
                {
                    deps.log(&format!("429 대기 알림 발화 실패(재시도는 계속된다): {e}"));
                }
                return;
            }
            if ledger.retry_later(lead, tried, now) {
                let notice = FailNotice {
                    body: FailBody::Retry {
                        tried,
                        reason: reason.clone(),
                    },
                    retryable: true,
                    what: "멘션에 답하지 못하고 턴이 끝났다".into(),
                    reason,
                    code: None,
                    lane_code: None,
                };
                if let Err(e) = deps.fail(&notice) {
                    deps.log(&format!("재시도 통지 발화 실패(재시도는 계속된다): {e}"));
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "mention_settle_tests.rs"]
mod tests;
