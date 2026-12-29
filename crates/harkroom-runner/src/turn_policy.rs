//! 정본 `policy.ts` 의 턴 실패 판정과, `run_one` 이 받는 시도 오류 [`AttemptError`].
//!
//! **판정 재료는 하네스가 스스로 적은 것뿐이다**(정본 2026-09-16): 한도·자격증명·모델 거절은 하네스 세션 기록의 API 오류 줄
//! (`FailureMarks::harness_api_error`)만 본다 — 화면 꼬리에는 주입한 프롬프트(사람이 쓴 글)가 에코돼 섞이므로, 그것을
//! 재료로 쓰면 누구든 본문 한 줄로 멀쩡한 계정을 옮겨 타게 하거나 러너를 물러나게 할 수 있다. 세션 충돌만 정본처럼
//! 꼬리를 보는데, 그 문구(`is already in use`)는 claude 가 띄우기 직후 내는 것이라 하네스가 프롬프트를 받기 전이다.
//!
//! 결말 순서(정본 `mentionScheduler.ts` 의 `catch`): 한도 → 세션 충돌 → API 키 연결 → 스레드 모델 거절 → 정지 → 그 밖.

use crate::account_failover::{AccountFailureClass, AccountFailureKind, AttemptEnd, FailureOf};
use crate::fail_text::provider_lane_recallable;
use crate::harness_records::HarnessErrorKind;
use crate::mention_run::TurnError;
use crate::mention_settle::TurnEnd;
use crate::thread_model::AxisSource;
use crate::turn_failure::FailureMarks;

/// 정본 `quotaFromText` — `You've hit your session|usage|<모델> limit … resets <시각>`. 시각은 줄 끝·ESC·뒤꼬리 구분자
/// (`·`·`•`)에서 멈춘다 — claude 가 `resets 3pm (Asia/Seoul) · out of usage credits` 처럼 시각 뒤에 덧붙이는 말을
/// 시각에 섞으면 풀림 시각 파서가 못 읽어 한도 알림(표지·B″ 다시 줄 세우기)이 통째로 빠진다(2026-12-09 실측).
///
/// 모델별 한도(`You've hit your Fable limit`)도 한도 소진이다 — 이것을 놓치면 그 턴은 「그 밖의 실패」로 닫혀 축의 다음
/// 계정(다른 풀)으로 넘어가지 않고 같은 계정으로 되풀이 실패한다.
pub fn quota_from_text(text: &str) -> Option<Option<String>> {
    if !HIT_YOUR_LIMIT.is_match(text) {
        return None;
    }
    // 여기서 찾은 자리로 원문을 자른다 — 바이트 길이가 그대로인 ASCII 소문자로만 바꾼다.
    let lower = text.to_ascii_lowercase();
    let resets = lower.find("resets").and_then(|i| {
        let rest = &text[i + "resets".len()..];
        let rest = rest.strip_prefix(|c: char| c.is_whitespace())?;
        let rest = rest.trim_start();
        let end = rest.find(['\n', '\u{1b}', '·', '•']).unwrap_or(rest.len());
        let t = rest[..end].trim();
        (!t.is_empty()).then(|| t.to_string())
    });
    Some(resets)
}

/// `hit your [낱말 0~3개] limit` — 낱말은 영숫자·`.`·`-`(`session`·`usage`·`weekly`·`Fable`·`Opus 4.5` …). 낱말 수를
/// 좁게 두는 것은 `hit your … limit` 사이에 문장이 끼는 다른 글을 한도로 읽지 않으려는 것이다.
static HIT_YOUR_LIMIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)hit\s*your\s*(?:[a-z0-9.\-]+\s+){0,3}limit").expect("quota pattern")
});

/// 정본 `isQuotaExhausted` — 하네스 기록만 본다. 구조값 오류(C1a, codex)가 먼저이고, 풀리는 때는 RFC 3339(UTC) 글자로
/// 낸다(`reset_time::parse_reset` 이 읽는다). 그다음 API 오류 줄(claude).
pub fn quota_exhausted(marks: &FailureMarks) -> Option<Option<String>> {
    if let Some(e) = &marks.harness_turn_error {
        return match e.kind {
            HarnessErrorKind::Quota { resets_at_ms } => Some(resets_at_ms.and_then(|ms| {
                #[allow(clippy::cast_precision_loss)]
                harkroom_accounts::reset_time::rfc3339_utc(ms as f64)
            })),
            _ => None,
        };
    }
    marks.harness_api_error.as_deref().and_then(quota_from_text)
}

/// 구조값 오류를 낸 하네스가 **계정 축을 가진 하네스인가**(C1a). C1b 부터 codex 도 제 계정 축(codex 풀 계정, 하네스별 허브)을
/// 돌므로 한도·로그인 풀림으로 그 축을 넘기고, 표식은 그 시도의 codex 계정 폴더에 선다(키 = (하네스, 계정), D7).
/// 계정 축이 없는 하네스의 오류는 축을 넘기지도 표식을 세우지도 않는다 — 턴은 한도·실패로만 닫힌다.
fn axis_owns(marks: &FailureMarks) -> bool {
    marks
        .harness_turn_error
        .as_ref()
        .is_none_or(|e| crate::adapter::has_account_pool(e.harness).unwrap_or(false))
}

/// 정본 `HARNESS_CREDENTIAL_PATTERNS` — 공백을 **전부** 지운 뒤 맞춘다(화면 폭 랩과 무관하게).
const HARNESS_CREDENTIAL_PATTERNS: [&str; 7] = [
    "couldnotresolveauthentication",
    "x-api-key",
    "authentication_error",
    "failedtoauthenticate",
    "oauthsessionexpired",
    "notloggedin",
    "loginreacheditstimelimit",
];

/// 정본 `isCredentialFailure` 의 하네스 갈래 — 하네스 기록의 API 오류만 본다. 하네스가 적은 코드가 먼저이고, 코드가 없는
/// 기록은 글로 가른다. 계정과 상관없는 403([`relay_key_cap`])은 부르는 쪽이 먼저 뺀다.
pub fn harness_credential(marks: &FailureMarks) -> bool {
    if let Some(e) = &marks.harness_turn_error {
        return e.kind == HarnessErrorKind::Credential;
    }
    marks.harness_credential_code.is_some()
        || marks
            .harness_api_error
            .as_deref()
            .is_some_and(credential_from_text)
}

/// 그 글이 자격증명 실패를 말하는가([`HARNESS_CREDENTIAL_PATTERNS`]).
pub fn credential_from_text(s: &str) -> bool {
    let squashed: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    HARNESS_CREDENTIAL_PATTERNS
        .iter()
        .any(|p| squashed.contains(p))
}

/// 오퍼레이터의 모델 중계가 그 키의 하루 상한으로 요청을 거절할 때의 코드(오퍼레이터 `model_relay::KEY_CAP_CODE`).
pub const RELAY_KEY_CAP: &str = "relay_key_cap";

/// 도는 중에 하루 상한에 닿았는가 — 하네스가 남긴 API 오류에 중계의 거절 코드가 있다. 설정도 로그인도 고칠 것이 없다.
pub fn relay_key_cap(marks: &FailureMarks) -> bool {
    let said = |s: &str| s.contains(RELAY_KEY_CAP);
    marks.harness_api_error.as_deref().is_some_and(said)
        || marks
            .harness_turn_error
            .as_ref()
            .is_some_and(|e| said(&e.message))
}

/// 정본 `isSessionIdConflict` — `Session ID … is already in use`(꼬리 앞이 잘려도 맞게 뒤 문구만).
pub fn session_id_conflict(tail: &str) -> bool {
    tail.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .contains("isalreadyinuse")
}

/// 정본 `isThreadModelRejected` — 스레드 지정으로 돌았고, 하네스 API 오류가 모델·effort 를 말할 때만.
/// 구조값 오류(codex·opencode·pi)는 [`model_rejected`] 가 맞고 **모델 축**을 스레드가 정했을 때다 — effort 만 정했으면 거절된 모델은
/// 에이전트 설정의 것이라 고칠 곳이 다르다.
pub fn thread_model_rejected(marks: &FailureMarks) -> bool {
    let Some(tm) = &marks.thread_model else {
        return false;
    };
    if marks.harness_turn_error.is_some() {
        return tm.source.model == AxisSource::Thread && model_rejected(marks);
    }
    let Some(api) = marks.harness_api_error.as_deref() else {
        return false;
    };
    // 게이트웨이의 요청 한도 글은 모델 이름을 같이 싣는다 — 모델을 바꿀 일이 아니라 기다리면 풀린다.
    if passing_text(api) {
        return false;
    }
    let l = api.to_lowercase();
    l.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| w == "model")
        || l.contains("effort")
        || l.contains("reasoning")
}

/// 하네스가 「그 모델이 없거나 쓸 권한이 없다」고 말하는 꼴 — claude · OpenAI 꼴 코드 · codex 문장. 넓히지 않는다: 여기 맞으면 다시
/// 시도하지 않게 되므로, 모델을 스치듯 말하는 일시 장애가 들어오면 안 된다.
static MODEL_REJECTED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)issue with the selected model|\bmodel_not_found\b|\bmodel\b.{0,200}\bdoes not exist\b|\bmodel\b.{0,200}\bis not supported when using codex\b",
    )
    .expect("model rejected pattern")
});
/// 기다리면 풀릴 수 있는 답 — 모델 거절 글이 섞여 있어도 이쪽이 먼저다(게이트웨이는 빈 자리가 없을 때 5xx 에 `model_not_found` 를 싣는다).
static MODEL_TRANSIENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)overloaded|rate.?limit|too many requests|\b(?:api error|status|http)\b\D{0,10}(?:429|5\d\d)\b",
    )
    .expect("transient pattern")
});

/// AI 서비스가 요청이 몰려 받지 않았다(429). `Request rejected (429)` 는 claude 가 안에서 재시도를 다 쓰고 남기는 줄이다(실측).
/// 구독 사용량 한도(`hit your … limit`)는 [`quota_exhausted`] 가 먼저 가져간다.
static RATE_LIMITED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)rate[ _-]?limit|too many requests|\brequest rejected \(429\)|^\s*429\b|\b(?:api error|status|http)\b\D{0,10}429\b",
    )
    .expect("rate limited pattern")
});

/// 429 가 아닌 4xx — 이름에 `rate-limit` 이 든 모델의 거절 같은 것은 기다려도 안 풀린다.
static OTHER_4XX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)\b(?:api error|status|http)\b\D{0,10}4(?:[013-9]\d|2[0-8])\b")
        .expect("other 4xx pattern")
});

/// 기다려도 안 풀리는 429 — 결제·요금제를 사람이 고쳐야 한다.
static NEEDS_PAYMENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)insufficient[ _]quota|exceeded your current quota|extra usage is required|credit balance|billing|payment",
    )
    .expect("needs payment pattern")
});

fn rate_limited_text(s: &str) -> bool {
    RATE_LIMITED.is_match(s) && !OTHER_4XX.is_match(s)
}

/// 기다리면 풀릴 수 있는 답인가 — 모델 이름이 섞여 있어도 모델을 바꿀 일이 아니다.
fn passing_text(s: &str) -> bool {
    rate_limited_text(s) || (MODEL_TRANSIENT.is_match(s) && !OTHER_4XX.is_match(s))
}

/// 기다리면 풀리는 429 로 끝난 턴인가 — 하네스 기록의 오류만 본다. 기다렸다 같은 모델로 다시 띄운다.
pub fn rate_limited(marks: &FailureMarks) -> bool {
    if let Some(e) = &marks.harness_turn_error {
        return e.kind == HarnessErrorKind::Other
            && (e.info == "rate_limit_exceeded" || rate_limited_text(&e.message))
            && !NEEDS_PAYMENT.is_match(&e.message);
    }
    marks
        .harness_api_error
        .as_deref()
        .is_some_and(|s| rate_limited_text(s) && !NEEDS_PAYMENT.is_match(s))
}

/// 그 글이 모델 거절을 말하는가.
fn model_rejected_text(s: &str) -> bool {
    MODEL_REJECTED.is_match(s) && !passing_text(s)
}

/// 모델을 하네스가 받지 않았는가(누가 정한 모델인지는 [`thread_model_rejected`] 가 가른다) — 하네스 기록의 오류만 본다(화면 꼬리에는 사람 글이 섞인다).
pub fn model_rejected(marks: &FailureMarks) -> bool {
    if let Some(e) = &marks.harness_turn_error {
        return e.kind == HarnessErrorKind::Other && model_rejected_text(&e.message);
    }
    marks
        .harness_api_error
        .as_deref()
        .is_some_and(model_rejected_text)
}

/// 프롬프트가 입력창까지 못 갔다(정본 `PromptNotDeliveredError.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotDelivered {
    /// 화면이 사람의 선택을 기다린다.
    Waiting,
    /// 상한까지 입력창을 못 봤다.
    Timeout,
}

/// `run_one` 이 받는 시도 하나의 오류(정본 `runMentionTurn` 이 던지는 `failure`).
///
/// `Debug` 는 손으로 짠다 — `tail` 은 판정 재료(사람 글이 에코될 수 있다)라 길이만, 표지는 [`FailureMarks`] 의 가린 Debug.
#[derive(Clone, Default)]
pub struct AttemptError {
    /// 사람이 보는 실패 문장(이미 가린 [`crate::turn_notice::TurnFailure`] 문장, 준비 실패면 종류만).
    pub message: String,
    /// 판정 재료로만 쓰는 화면 꼬리(턴 열쇠를 지운 것). 글에 싣지 않는다.
    pub tail: String,
    pub marks: FailureMarks,
    pub not_delivered: Option<NotDelivered>,
    /// API 키 연결 준비 실패의 접힌 코드(정본 `ProviderLaneError`).
    pub lane_code: Option<String>,
    /// 하네스 실행 파일이 없다(정본 `ExecutableNotFoundError`) — 턴 실패가 아니라 러너가 물러날 일(`before_fail` 이 본다).
    pub executable_missing: bool,
    /// 지금 안 쓰는 하네스라 띄우지 않았다(플래그가 꺼짐) — 그 하네스 이름.
    pub harness_off: Option<&'static str>,
}

impl std::fmt::Debug for AttemptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttemptError")
            .field("message", &self.message)
            .field("tail_len", &self.tail.len())
            .field("marks", &self.marks)
            .field("not_delivered", &self.not_delivered)
            .field("lane_code", &self.lane_code)
            .field("executable_missing", &self.executable_missing)
            .field("harness_off", &self.harness_off)
            .finish()
    }
}

impl AccountFailureClass for AttemptError {
    /// 정본 `accountFailureOf` — 한도 → 프롬프트 미전달(관문·시한) → 하네스 자격증명.
    fn account_failure(&self) -> Option<FailureOf> {
        // 하네스가 403 을 로그인 실패로 적어도 계정 문제가 아니다.
        if relay_key_cap(&self.marks) {
            return None;
        }
        let owns = axis_owns(&self.marks);
        if owns && let Some(resets_at) = quota_exhausted(&self.marks) {
            return Some(FailureOf {
                kind: AccountFailureKind::Quota,
                resets_at,
            });
        }
        if let Some(n) = self.not_delivered {
            return Some(FailureOf {
                kind: match n {
                    NotDelivered::Waiting => AccountFailureKind::Gate,
                    NotDelivered::Timeout => AccountFailureKind::Timeout,
                },
                resets_at: None,
            });
        }
        (owns && harness_credential(&self.marks)).then_some(FailureOf {
            kind: AccountFailureKind::Credential,
            resets_at: None,
        })
    }
}

impl TurnError for AttemptError {
    fn attempt_end(&self) -> AttemptEnd {
        if self.not_delivered == Some(NotDelivered::Waiting) {
            return AttemptEnd::Waiting;
        }
        if axis_owns(&self.marks) && harness_credential(&self.marks) && !relay_key_cap(&self.marks)
        {
            return AttemptEnd::Credential;
        }
        AttemptEnd::OtherErr
    }

    fn harness_api_error(&self) -> bool {
        self.marks.harness_api_error.is_some() || self.marks.harness_turn_error.is_some()
    }

    /// 계정 관문으로 접힌 턴은 [`AttemptError`] 가 아니라 따로 온다(정본 `AccountGateRequeueError`).
    fn is_gate_requeue(&self) -> bool {
        false
    }

    /// 정본 `catch` 순서: 한도 → 세션 충돌 → API 키 연결 → 스레드 모델 거절 → 정지 → 모델 거절 → 그 밖.
    fn into_turn_end(self) -> TurnEnd {
        // 하네스를 띄우지도 않았으니 다른 판정 재료가 없다.
        if let Some(harness) = self.harness_off {
            return TurnEnd::HarnessOff { harness };
        }
        if relay_key_cap(&self.marks) {
            return TurnEnd::ProviderLane {
                code: crate::fail_text::KEY_CAP_CODE.to_owned(),
                recallable: false,
            };
        }
        if let Some(resets_at) = quota_exhausted(&self.marks) {
            return TurnEnd::Quota {
                resets_at,
                api_line: self.marks.harness_api_error.clone(),
                marked: false,
            };
        }
        if session_id_conflict(&self.tail) {
            return TurnEnd::SessionConflict {
                message: self.message,
            };
        }
        if let Some(code) = self.lane_code {
            let recallable = provider_lane_recallable(&code);
            return TurnEnd::ProviderLane { code, recallable };
        }
        if thread_model_rejected(&self.marks) {
            let tm = self.marks.thread_model.as_ref();
            return TurnEnd::ThreadModelRejected {
                model: tm.and_then(|t| t.model.clone()),
                effort: tm.and_then(|t| t.effort.clone()),
                // 보이는 글에는 가린 줄만(#2028 security 낮음) — 판정은 위에서 원문으로 끝났다.
                api_error: self
                    .marks
                    .harness_api_error_shown
                    .clone()
                    .unwrap_or_else(|| crate::turn_end::MASKED_API_ERROR.to_owned()),
            };
        }
        if let Some(stall_ms) = self.marks.stalled_ms.filter(|ms| *ms > 0) {
            return TurnEnd::Stall {
                stall_ms,
                screen: self.marks.stalled_screen.map(|s| s.as_str().to_string()),
                screen_line: self.marks.stalled_screen_line.clone(),
            };
        }
        if model_rejected(&self.marks) {
            return TurnEnd::ModelRejected {
                // 보이는 글에는 가린 줄만 — 판정은 위에서 원문으로 끝났다.
                api_error: self
                    .marks
                    .harness_api_error_shown
                    .clone()
                    .unwrap_or_else(|| crate::turn_end::MASKED_API_ERROR.to_owned()),
            };
        }
        TurnEnd::Other {
            rate_limited: rate_limited(&self.marks),
            err_text: self.message,
        }
    }
}

#[cfg(test)]
#[path = "turn_policy_tests.rs"]
mod tests;
