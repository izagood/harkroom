//! 실패 글(`meta.kind = failure`)에 **원인 이름**을 붙이는 표. 같은 이름끼리 세어 되풀이를 알아본다.
//!
//! - 글자로 묶지 않는 까닭: 같은 원인의 문구가 판마다 바뀌면 둘로 갈라지고(「새 임대로 돈다」 → 「새 허가로 돈다」),
//!   다른 원인이 같은 문구를 쓰면 하나로 합쳐진다(「실행 조합을 확인해야 한다」의 자격 막힘과 모르는 풀).
//! - 보는 차례: 에이전트가 쓴 글인가 → `code`·`laneCode` → 하네스 오류 문장(`reason`) → 러너·서버가 정해 둔 `what`.
//!   어느 것에도 안 맞으면 [`UNCLASSIFIED`] 하나로 묶는다 — 새 문구가 조용히 사라지지 않게.
//! - **이름은 저장되는 열쇠다.** 고치거나 지우면 지난 기록과 끊긴다. 문구가 바뀌면 이름은 두고 문구를 더한다.
//! - 돌려주는 것은 이름뿐이다. 실패 글의 글자는 결과에 싣지 않는다(다른 채널로 옮겨질 수 있다).
use crate::p1::PROVIDER_LANE_FAILURE_CODES;
use regex::Regex;
use serde_json::Value;
use std::borrow::Cow;
use std::sync::LazyLock;

/// 표에 없는 실패.
pub const UNCLASSIFIED: &str = "unclassified";

/// 실패 하나의 원인.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    /// 저장하는 이름. `provider_lane` 은 `lane:<세부 코드>`.
    pub name: Cow<'static, str>,
    /// 되풀이되면 에이전트를 부르는가. 거짓이면 세기만 한다 — 사람이 기기에서 풀거나 기다리면 이어지는 것이다.
    pub calls: bool,
}

fn call(name: &'static str) -> Cause {
    Cause {
        name: Cow::Borrowed(name),
        calls: true,
    }
}

fn count(name: &'static str) -> Cause {
    Cause {
        name: Cow::Borrowed(name),
        calls: false,
    }
}

/// 턴이 답 없이 끝났을 때 러너가 쓰는 `what`. 원인은 `reason` 에만 있다.
const TURN_ENDED: &str = "멘션에 답하지 못하고 턴이 끝났다";
/// 서버의 「아무도 집지 않은 요청」 통지(`loops/stale.rs`)의 `what` 끝. 앞에는 부른 이름이 붙는다.
const NOT_PICKED_UP: &str = "에게 온 이 요청이 아직 처리되지 않았다";

/// 러너가 정해 둔 `what`(표지 없는 실패) → 원인. 옛 판의 문구도 남겨 둔다.
const BY_WHAT: &[(&str, &str)] = &[
    ("이 부름의 실행 허가를 다시 받지 못했다", "lease_lost"),
    // 2026-12 전 문구.
    ("이 부름의 턴 임대를 다시 받지 못했다", "lease_lost"),
    (
        "이 부름의 하네스를 실행 허가와 맞추지 못했다",
        "lease_harness_mismatch",
    ),
    (
        "이 기기에서 쓸 실행 자격이 없어 이 부름을 시작하지 못했다",
        "no_credential_on_device",
    ),
    ("사용량 한도로 답하지 못했다", "quota_exhausted"),
    (
        "AI 서비스가 요청을 받지 않아(429) 답하지 못했다",
        "service_busy",
    ),
    (
        "API 키를 꺼내는 요청이 몰려 턴을 아직 띄우지 못했다",
        "key_reveal_limited",
    ),
    (
        "하네스 세션 상태가 어긋나 답하지 못했다",
        "session_conflict",
    ),
    ("하네스가 서 있어 답하지 못했다", "harness_stalled"),
    (
        "하네스가 답을 올리지 않고 차례를 끝냈다",
        "no_answer_posted",
    ),
    (
        "설정된 모델을 찾을 수 없거나 쓸 권한이 없어 답하지 못했다",
        "model_rejected",
    ),
    (
        "감시 예약으로 깨어난 턴이 다음 예약 없이 끝났다",
        "watch_not_rebooked",
    ),
    (
        "약속한 스레드에 보고하지 않고 깨움 턴이 끝났다",
        "promised_report_missing",
    ),
    (
        "부름의 보고처에 보고하지 않고 결말 턴이 끝났다",
        "promised_report_missing",
    ),
];

/// 하네스가 「그 모델이 없거나 쓸 권한이 없다」고 말하는 꼴(러너 `turn_policy.rs` 의 `MODEL_REJECTED` 와 같다).
static MODEL_REJECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)issue with the selected model|\bmodel_not_found\b|\bmodel\b.{0,200}\bdoes not exist\b|\bmodel\b.{0,200}\bis not supported when using codex\b")
        .expect("model rejected pattern")
});
/// AI 서비스가 바쁘거나 잠깐 고장 난 꼴. 모델 거절보다 먼저 본다 — 게이트웨이는 5xx 에 `model_not_found` 를 싣기도 한다.
static SERVICE_BUSY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)overloaded|rate.?limit|too many requests|\b(?:api error|status|http)\b\D{0,10}(?:429|5\d\d)\b")
        .expect("service busy pattern")
});

/// 하네스 API 오류 문장 → 원인. `t` 는 소문자다.
fn api_error(t: &str) -> Cause {
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["can't use your claude subscription"]) {
        return call("subscription_refused");
    }
    if has(&[
        "please run /login",
        "login reached its time limit",
        "not logged in",
    ]) {
        return call("login_expired");
    }
    if has(&["usage limit", "quota", "credit balance"]) {
        return call("quota_exhausted");
    }
    if SERVICE_BUSY.is_match(t) {
        return call("service_busy");
    }
    if MODEL_REJECTED.is_match(t) {
        return call("model_rejected");
    }
    if has(&["connection lost", "connection error", "connection closed"]) {
        return call("connection_lost");
    }
    call("api_error_other")
}

/// [`TURN_ENDED`] 의 `reason` → 원인. 문장은 러너의 `TurnFailure::message`·준비 실패 문구다.
fn turn_ended(reason: &str) -> Cause {
    for head in ["harness API 에러:", "harness API 오류(하네스 기록):"] {
        if let Some(rest) = reason.strip_prefix(head) {
            return api_error(&rest.to_lowercase());
        }
    }
    const HEADS: &[(&str, &str)] = &[
        ("harness 무발화 ", "silent_timeout"),
        ("harness 발화 확인 불가 ", "answer_unknown"),
        ("harness 정지 ", "harness_stalled"),
        ("harness 종료 ", "harness_exited"),
        ("디스크가 가득 차 ", "disk_full"),
        ("턴을 준비하지 못했다", "prepare_failed"),
        ("계정 축이 비었다", "no_account"),
        ("다른 러너가 이 스레드를 넘겨받아 ", "handed_over"),
    ];
    HEADS
        .iter()
        .find(|(h, _)| reason.starts_with(h))
        .map_or_else(|| call(UNCLASSIFIED), |(_, n)| call(n))
}

/// 표지(`code`)가 있는 실패. `None` 은 세지 않는 것, `Some(None)` 은 모르는 표지(문구로 넘긴다).
fn by_code(code: &str, lane: Option<&str>) -> Option<Option<Cause>> {
    Some(Some(match code {
        // 사람이 멈춘 것은 실패가 아니다.
        "canceled" => return None,
        "account_gate" | "folder_trust" => count("terminal_confirm"),
        // 물음 없이 시작이 늦다 — 기다리면 그 자리에서 이어진다.
        "slow_start" => count("slow_start"),
        "inject_unconfirmed" => call("inject_unconfirmed"),
        "thread_model_rejected" => call("thread_model_rejected"),
        "provider_lane" => {
            // 목록 밖 글자를 이름에 섞지 않는다.
            let lane = PROVIDER_LANE_FAILURE_CODES
                .iter()
                .find(|c| Some(**c) == lane)
                .copied()
                .unwrap_or("unknown");
            Cause {
                name: Cow::Owned(format!("lane:{lane}")),
                calls: true,
            }
        }
        _ => return Some(None),
    }))
}

/// 글의 `meta` 에서 원인을 읽는다. `None` 은 **세지 않는 글**이다:
/// 실패 글이 아님 · 사람이 멈춤 · 에이전트가 제 턴에서 직접 쓴 실패(`meta.turnId` 가 있다).
///
/// 에이전트가 쓴 실패를 빼는 까닭: 문장에 하던 일의 내용이 들어 있고, 러너의 문구를 흉내 내 수를 부풀릴 수도 있다.
/// `turnId` 는 서버가 턴의 요청에 붙인다. 러너나 서버가 쓴 통지인지는 부르는 쪽이 서버의 표지(`failureFrom`)로 먼저 가린다.
pub fn cause_of(meta: &Value) -> Option<Cause> {
    if meta.get("kind").and_then(Value::as_str) != Some("failure") || meta.get("turnId").is_some() {
        return None;
    }
    let failure = meta.get("failure")?;
    let text = |k: &str| failure.get(k).and_then(Value::as_str);
    if let Some(code) = text("code")
        && let Some(cause) = by_code(code, text("laneCode"))?
    {
        return Some(cause);
    }
    let reason = text("reason").unwrap_or_default();
    let Some(what) = text("what") else {
        // 하네스가 차례를 마치지 않고 꺼지면 러너는 `what`·`reason` 없이 본문만 쓴다.
        return Some(call(if reason.is_empty() {
            "no_answer_posted"
        } else {
            UNCLASSIFIED
        }));
    };
    if what == TURN_ENDED {
        return Some(turn_ended(reason));
    }
    // 턴 도중의 확인 물음에는 표지가 없다.
    if what == "하네스가 사람의 확인을 기다린다" {
        return Some(count("terminal_confirm"));
    }
    if what.ends_with(NOT_PICKED_UP) {
        return Some(if reason.starts_with("실행 기기의 디스크가 가득 찼다") {
            call("disk_full")
        } else {
            count("agent_offline")
        });
    }
    if what.starts_with("꺼진 하네스(") {
        return Some(call("harness_off"));
    }
    Some(
        BY_WHAT
            .iter()
            .find(|(w, _)| *w == what)
            .map_or_else(|| call(UNCLASSIFIED), |(_, n)| call(n)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 실제 실패 글에서 **문구만** 옮긴 표본(이름·id·모델·기기는 가짜다).
    #[test]
    fn samples_get_their_cause() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../fixtures/failure-causes/cases.json"))
                .expect("cases.json");
        assert!(cases.len() > 30);
        for c in &cases {
            let got = cause_of(&c["meta"]);
            let want = c["cause"].as_str();
            assert_eq!(got.as_ref().map(|g| g.name.as_ref()), want, "{c}");
            assert_eq!(got.is_some_and(|g| g.calls), c["calls"] == true, "{c}");
        }
    }

    fn name(meta: &Value) -> String {
        cause_of(meta).expect("counted").name.into_owned()
    }

    #[test]
    fn reworded_notice_stays_one_and_shared_wording_splits() {
        let lost = |w: &str, r: &str| json!({"kind":"failure","failure":{"what":w,"reason":r,"retryable":true}});
        assert_eq!(
            name(&lost(
                "이 부름의 턴 임대를 다시 받지 못했다",
                "다시 부르면 새 임대로 돈다"
            )),
            name(&lost(
                "이 부름의 실행 허가를 다시 받지 못했다",
                "다시 부르면 새 허가로 돈다"
            )),
        );
        let combo = |lane: &str| {
            json!({"kind":"failure","failure":{"code":"provider_lane","laneCode":lane,"retryable":false,
                "what":"오퍼레이터가 실행 조합을 받지 않아 턴을 띄우지 않았다",
                "reason":"스레드의 실행 조합과 에이전트 설정을 확인해야 한다 — 같은 설정으로는 다시 실패한다"}})
        };
        assert_ne!(
            name(&combo("credential_blocked")),
            name(&combo("combo_pool_unknown"))
        );
    }

    #[test]
    fn agent_written_failures_are_not_counted_even_with_runner_wording() {
        let mut m = json!({"kind":"failure","failure":{"what":TURN_ENDED,"reason":"harness 종료 1","retryable":true}});
        assert_eq!(name(&m), "harness_exited");
        m["turnId"] = "t".into();
        assert_eq!(cause_of(&m), None);
    }

    #[test]
    fn name_never_carries_the_message_text() {
        for m in [
            json!({"kind":"failure","failure":{"code":"provider_lane","laneCode":"비밀 글자"}}),
            json!({"kind":"failure","failure":{"code":"비밀 글자","what":"비밀 글자","reason":"비밀 글자"}}),
            json!({"kind":"failure","failure":{"what":TURN_ENDED,"reason":"harness API 에러: 비밀 글자"}}),
        ] {
            assert!(!name(&m).contains("비밀"), "{m}");
        }
    }

    #[test]
    fn other_kinds_are_ignored() {
        assert_eq!(cause_of(&json!({"kind":"report"})), None);
        assert_eq!(cause_of(&json!({"kind":"failure"})), None);
        assert_eq!(cause_of(&Value::Null), None);
    }
}
