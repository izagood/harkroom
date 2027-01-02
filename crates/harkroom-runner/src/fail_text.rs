//! 실패 통지 본문 조립(정본 `prompt.ts` 의 `LEASE_LOST_NOTICE`·`quotaNotice`·`sessionConflictNotice`·
//! `providerLaneNotice`·`threadModelRejectedNotice`·`retryNotice`·`stallNotice`·`withAccountTrail`·`accountTrailReason`, B4-2).
//!
//! [`FailBody`] 는 결말 갈래(`mention_settle`)가 고른 **사실**이고, 사람이 읽는 문장은 여기서만 만든다. 계정 축 흔적에는
//! 실패 **종류**와 `계정 N`(시도 순서)만 싣는다 — 화면 원문·이메일·계정 이름(풀 폴더 이름)은 싣지 않는다.

use crate::account_failover::{AccountFailure, AccountFailureKind};
use crate::mention_scheduler::MODEL_REJECT_MAX;
use crate::mention_settle::{FailBody, NoLeaseWhy};

/// 정본 `LEASE_LOST_NOTICE`.
pub const LEASE_LOST_NOTICE: &str = "(이 부름의 실행 허가를 다시 받지 못했습니다 — 비밀·API·머지를 쓸 수 없어 시작하지 않았습니다. 다시 불러 주세요)";

/// 재시도하는 사이 임대가 만료됐고 새로 받지 못했을 때의 본문.
pub const LEASE_EXPIRED_NOTICE: &str = "(실행 허가 만료 — 이 부름을 재시도하는 사이 허가 시간이 지났고, 새 허가를 받지 못해 시작하지 않았습니다. API 주소와 키 설정은 고칠 것이 없습니다. 다시 불러 주세요)";

/// 자격 단계 기다림이 긴 상한을 넘었을 때의 본문.
pub const TIER_WAIT_CAP_NOTICE: &str = "(이 기기에서 쓸 실행 자격이 없어 시작하지 못했습니다 — 먼저 쓸 계정이 이 기기에 없거나 모두 쓰이고 있고, 다른 기기도 이 일을 잡지 않았습니다. 그 계정이 있는 기기를 켜거나 다시 불러 주세요)";

/// 정본 shared `PROVIDER_LANE_RECALLABLE_CODES` — 다시 부르면 풀리는 API 키 연결 실패 코드.
pub const PROVIDER_LANE_RECALLABLE_CODES: [&str; 3] =
    [NO_LEASE_CODE, "lease_invalid", CALL_TOO_OLD_CODE];
/// 그 턴의 임대가 없어 키를 꺼내지 못했다. 까닭은 [`NoLeaseWhy`] 가 가른다.
pub const NO_LEASE_CODE: &str = "no_lease";
/// 부름이 너무 오래돼 서버가 임대를 주지 않았다 — 새로 부르면 풀린다.
pub const CALL_TOO_OLD_CODE: &str = "call_too_old";
/// 정본 `RETRY_REASON_MAX_CHARS`(모델 거절 사유 자르기).
const RETRY_REASON_MAX_CHARS: usize = 160;

/// **옛 서버만 낸다** — 키 하루 상한은 없앴다. 새 앱이 아직 안 올린 서버에 붙었을 때 「주소·키를 확인하라」고 잘못 안내하지 않게 문구만 남긴다.
pub const KEY_CAP_CODE: &str = "key_cap";
/// 이 기기에 lane 턴 격리 도구(linux bubblewrap)가 없어 띄우지 않았다(B1) — 키 설정이 아니라 기기에 설치할 것.
pub use crate::lane_sandbox::SANDBOX_MISSING_CODE;
/// 오퍼레이터의 모델 중계를 쓸 수 없어 띄우지 않았다.
pub const RELAY_UNAVAILABLE_CODE: &str = "relay_unavailable";
/// 서버가 소유자가 시키지 않은 턴에 이 기기 로컬 설정의 키를 쓰지 않게 했다.
pub const DEVICE_KEY_OWNER_ONLY_CODE: &str = "device_key_owner_only";
/// 서버가 소유자가 시키지 않은 턴에 이 에이전트의 API 키를 내주지 않았다.
pub const KEY_OWNER_ONLY_CODE: &str = "key_owner_only";
/// 작업 폴더(또는 그 위)에 다음 턴의 지시를 바꾸는 이름이 있어 띄우지 않았다 — 키 설정이 아니라 폴더를 봐야 한다. 경로는 싣지 않는다.
pub const WORKSPACE_PROTECTED_CODE: &str = "workspace_protected";

/// 이 기기에서 모델 서버까지 연결이 열리지 않아 오퍼레이터가 막았다 — 키 설정이 아니라 기기의 네트워크다.
pub const MODEL_UNREACHABLE_CODE: &str = "model_unreachable";

/// 키를 꺼내는 요청이 잠깐 몰려 거절됐다 — 키·주소 문제가 아니고 기다리면 풀린다. 러너가 부름을 쥔 채 백오프 뒤 다시 띄운다.
pub const RATE_LIMITED_CODE: &str = "rate_limited";
/// 이만큼 이어지면 스레드에 한 번 알린다(그 뒤에도 계속 다시 시도한다) — 백오프로 10분 남짓이다. 실패 글은 넘겨받은 일을 닫으므로
/// 곧 풀릴 막힘에는 올리지 않는다.
pub const RATE_LIMITED_NOTICE_AT: u32 = 12;
/// 그 통지에 싣는 까닭.
pub const RATE_LIMITED_REASON: &str =
    "API 키를 꺼내는 요청이 잠깐 막혔다(rate_limited) — 설정은 고칠 것이 없다";

pub fn provider_lane_recallable(code: &str) -> bool {
    PROVIDER_LANE_RECALLABLE_CODES.contains(&code)
}

/// `subscription` 은 한도에 걸린 구독의 이름이다. 모르면 이름 없이 쓴다. 계정 풀의 이름은 사람 이름일 수 있어 싣지 않는다(#1039).
pub fn quota_notice(subscription: Option<&str>, resets_at: Option<&str>) -> String {
    let whose = subscription
        .map(|s| format!("{s} 구독의 "))
        .unwrap_or_default();
    match resets_at {
        None => format!("({whose}사용량 한도에 걸렸습니다 — 한도가 풀린 뒤 다시 불러 주세요)"),
        Some(at) => {
            format!(
                "({whose}사용량 한도에 걸렸습니다 — {at} 에 풀립니다. 그 뒤에 다시 불러 주세요)"
            )
        }
    }
}

/// 한도 실패의 까닭 한 줄(실패 카드·「내 차례」). `subscription` 은 [`quota_notice`] 와 같다.
pub fn quota_reason(subscription: Option<&str>, resets_at: Option<&str>) -> String {
    match (subscription, resets_at) {
        (None, None) => "한도가 풀리는 시각을 읽지 못했다".into(),
        (None, Some(at)) => format!("{at} 에 풀린다"),
        (Some(s), None) => format!("{s} 구독의 한도가 풀리는 시각을 읽지 못했다"),
        (Some(s), Some(at)) => format!("{s} 구독의 한도가 {at} 에 풀린다"),
    }
}

pub fn session_conflict_notice() -> String {
    "(하네스 세션 상태가 어긋나 답할 수 없었습니다 — 운영자가 러너 로그를 확인해야 합니다)".into()
}

/// 코드만 싣는다 — 주소·비밀 이름·경로는 싣지 않는다(코드는 이미 허용 목록으로 접힌 값).
pub fn provider_lane_notice(code: &str) -> String {
    if code == KEY_CAP_CODE {
        return "(이 API 키의 하루 사용 상한에 닿아 이 턴을 진행하지 못했습니다 — 설정은 고칠 것이 없습니다. \
                상한은 한국 시각 자정에 풀립니다.)"
            .into();
    }
    if code == SANDBOX_MISSING_CODE {
        return "(이 기기에 bubblewrap(bwrap)이 없어 API 키 턴을 격리할 수 없어 띄우지 않았습니다 — 키 설정은 고칠 것이 없습니다. \
                이 기기에서 sudo apt-get install -y bubblewrap 을 실행한 뒤 다시 불러 주세요. 까닭: sandbox_missing)"
            .into();
    }
    if code == MODEL_UNREACHABLE_CODE {
        return "(이 기기에서 모델 서버에 닿지 못해 API 키 턴을 띄우지 않았습니다 — 키 설정은 고칠 것이 없습니다. \
                이 기기의 네트워크나 VPN 연결을 확인한 뒤 다시 불러 주세요. 까닭: model_unreachable)"
            .into();
    }
    if code == RELAY_UNAVAILABLE_CODE {
        return "(이 기기의 모델 중계를 쓸 수 없어 API 키 턴을 띄우지 않았습니다 — 오퍼레이터를 다시 띄운 뒤 다시 불러 주세요. \
                또 멈추면 데스크톱의 에이전트 설정 › 모델 연결에서 API 주소·키·추가 설정을 확인해 주세요. 까닭: relay_unavailable)"
            .into();
    }
    if code == DEVICE_KEY_OWNER_ONLY_CODE {
        return "(이 기기에만 설정된 API 키는 다른 사람이 시킨 일에 쓰지 않아 이 턴을 띄우지 않았습니다. 누가 시켰는지 모르는 일도 같습니다 — \
                에이전트 소유자가 직접 부르거나, 소유자가 에이전트 설정에서 서버에 저장한 키로 바꾼 뒤 다시 불러 주세요. 까닭: device_key_owner_only)"
            .into();
    }
    if code == KEY_OWNER_ONLY_CODE {
        return "(다른 사람이 시킨 일에는 이 에이전트의 API 키를 쓰지 않아 이 턴을 띄우지 않았습니다. 누가 시켰는지 모르는 일도 같습니다 — \
                에이전트 소유자가 직접 부르거나, 소유자가 에이전트 설정에서 구독 로그인을 먼저 쓰게 바꾼 뒤 다시 불러 주세요. 까닭: key_owner_only)"
            .into();
    }
    if code == WORKSPACE_PROTECTED_CODE {
        return "(작업 폴더에 다음 턴의 지시를 바꿀 수 있는 이름(.claude·CLAUDE.md·.mcp.json 같은 것)이 있어 API 키 턴을 띄우지 않았습니다 — \
                키 설정은 고칠 것이 없습니다. 이 에이전트의 작업 폴더에서 그 이름을 치운 뒤 다시 불러 주세요. 까닭: workspace_protected)"
            .into();
    }
    if provider_lane_recallable(code) {
        format!(
            "(이 멘션의 실행 허가를 쓸 수 없어 턴을 띄우지 않았습니다. \
             설정은 고칠 것이 없습니다. 다시 불러 주시면 새 허가로 뜹니다. 까닭: {code})"
        )
    } else {
        format!(
            "(API 키 연결을 준비하지 못해 이 턴을 띄우지 않았습니다 — 다시 시도하지 않습니다. \
             데스크톱의 에이전트 설정 › 모델 연결에서 API 주소와 API 키(비밀 허락)를 확인한 뒤 다시 불러 주세요. 까닭: {code})"
        )
    }
}

/// 상자 도우미가 못 뜬 까닭([`crate::box_helper::BoxHelper::start`] 의 낱말) — 경로는 싣지 않는다. 아직 부르는 곳이 없다.
pub fn box_helper_notice(code: &str) -> String {
    let why = match code {
        "workspace_overlaps" => {
            "이 작업 폴더의 안쪽이나 바깥쪽 폴더에서 다른 턴이 돌고 있습니다. 그 턴이 끝난 뒤 다시 불러 주세요. \
             자주 겹치면 에이전트마다 서로 겹치지 않는 작업 폴더를 지정해 주세요"
        }
        "no_bwrap" => {
            "이 기기에 bubblewrap(bwrap)이 없습니다. 이 기기에서 sudo apt-get install -y bubblewrap 을 실행한 뒤 다시 불러 주세요"
        }
        "books_version" => {
            "이 기기의 샌드박스 기록이 이 오퍼레이터가 모르는 판입니다. 오퍼레이터를 새 판으로 올린 뒤 다시 불러 주세요"
        }
        "books_not_private" => {
            "이 기기의 샌드박스 기록 폴더(~/.harkroom-box)가 이 사용자만 여는 폴더가 아닙니다. 폴더의 주인과 권한(700)을 확인한 뒤 다시 불러 주세요"
        }
        "box_not_started" => {
            "bubblewrap(bwrap)은 있지만 이 기기에서 샌드박스가 시작되지 않습니다. 기기의 보안 설정(AppArmor 등)이 막고 있는지 확인한 뒤 다시 불러 주세요"
        }
        "no_limits" => {
            "이 기기에서 샌드박스의 메모리와 프로세스 수 상한을 걸 수 없습니다. 사용자 systemd가 있어야 합니다. \
             이 기기에서 systemctl --user status 가 되는지 확인하고, 안 되면 sudo loginctl enable-linger <사용자 이름> 을 실행한 뒤 다시 불러 주세요"
        }
        "bad_plan" => {
            "이 에이전트의 작업 폴더나 도구 폴더를 샌드박스에서 쓸 수 없습니다. 작업 폴더가 홈 전체나 시스템 폴더이면 홈 안에 따로 만든 폴더로 바꾼 뒤 다시 불러 주세요"
        }
        "unsupported_cpu" => {
            "이 기기의 CPU에서는 샌드박스를 쓸 수 없습니다. 다른 기기에서 불러 주세요"
        }
        _ => "다시 불러도 같으면 이 기기의 오퍼레이터를 다시 띄운 뒤 불러 주세요",
    };
    format!(
        "(셸 명령을 가두는 샌드박스를 준비하지 못해 턴을 띄우지 않았습니다. {why}. 까닭: {code})"
    )
}

/// 임대가 없어 못 띄운 턴의 통지 — 까닭을 모르면 단정하지 않는다.
pub fn no_lease_notice(why: NoLeaseWhy) -> String {
    match why {
        NoLeaseWhy::CallTooOld => format!(
            "(요청이 오래돼 실행하지 않았습니다 — 서버는 오래 처리되지 않은 부름에 실행 허가를 주지 않습니다. \
             설정은 고칠 것이 없습니다. 아직 필요하면 새로 불러 주세요. 까닭: {CALL_TOO_OLD_CODE})"
        ),
        NoLeaseWhy::Lost => format!(
            "(이 멘션의 실행 허가가 없어 턴을 띄우지 않았습니다 — 앞서 받은 허가를 이 기기의 오퍼레이터에서 찾지 못했습니다. \
             오퍼레이터가 다시 떴거나 허가 시간이 지났을 수 있습니다. 설정은 고칠 것이 없습니다. 다시 불러 주시면 새 허가로 뜹니다. 까닭: {NO_LEASE_CODE})"
        ),
        NoLeaseWhy::Expired => LEASE_EXPIRED_NOTICE.into(),
        NoLeaseWhy::Unknown => format!(
            "(이 멘션의 실행 허가가 없어 턴을 띄우지 않았습니다 — 허가를 받지 못한 까닭은 확인하지 못했습니다. \
             다시 불러 주시면 새 허가를 청합니다. 까닭: {NO_LEASE_CODE})"
        ),
    }
}

/// 글 끝의 「 하네스: …」 — `api_error` 는 이미 가린 한 줄이고, 공백을 접어 앞 160자만 싣는다. 보여 줄 줄이 없으면(가린 뒤 빈 줄)
/// 아무것도 붙이지 않는다.
fn harness_said(api_error: &str) -> String {
    let line = api_error.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line == crate::turn_end::MASKED_API_ERROR {
        return String::new();
    }
    let line: String = line.chars().take(RETRY_REASON_MAX_CHARS).collect();
    format!(" 하네스: {line}")
}

/// 모델 거절이 상한까지 이어졌다.
pub fn model_rejected_notice(api_error: &str) -> String {
    format!(
        "(설정된 모델을 찾을 수 없거나 쓸 권한이 없어 답하지 못했습니다 — 같은 오류가 {MODEL_REJECT_MAX}번 이어져 다시 시도를 멈췄습니다. \
         에이전트 설정에서 모델과 연결(로그인·API 키)을 확인한 뒤 새로 불러 주세요.{})",
        harness_said(api_error)
    )
}

/// 턴 자리에서 실행 조합이 거절된 멘션의 통지 — 코드만 싣는다(주소·이름·값은 없다).
pub fn slot_refused_notice(code: &str) -> String {
    format!(
        "(오퍼레이터가 이 스레드의 실행 조합을 받지 않아 턴을 띄우지 않았습니다 — 다시 시도하지 않습니다. \
         스레드의 실행 조합과 데스크톱의 에이전트 설정을 확인한 뒤 다시 불러 주세요. 까닭: {code})"
    )
}

/// 정본은 `.filter(Boolean)` — 빈 문자열 effort 도 뺀다. 사유는 공백을 접어 앞 160자(정본 UTF-16, 여기는 `char`).
pub fn thread_model_rejected_notice(
    model: Option<&str>,
    effort: Option<&str>,
    api_error: &str,
) -> String {
    let parts: Vec<&str> = [Some(model.unwrap_or("설정 모델")), effort]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    let value = parts.join(" · ");
    format!(
        "(이 스레드에 지정한 모델 {value} 을 하네스가 받지 않아 답하지 못했습니다 — 다시 시도하지 않습니다. \
         스레드 머리의 모델 칩에서 기본으로 되돌리거나 다른 모델을 골라 다시 불러 주세요.{})",
        harness_said(api_error)
    )
}

pub fn retry_notice(tried: u32, reason: Option<&str>) -> String {
    let tail = reason.map(|r| format!(", 원인: {r}")).unwrap_or_default();
    format!("(답하지 못하고 끝나 다시 시도합니다 — {tried}회째{tail})")
}

/// 하네스에 로그인이 없어 접은 턴의 까닭 — [`login_refused_notice`] 의 「원인」 자리에 선다.
pub const LOGIN_MISSING_REASON: &str = "이 기기에 Claude 로그인이 없고, 대신 쓸 연결로도 넘어가지 못했습니다. 이 기기에서 Claude 에 로그인하거나, 에이전트 설정 › 모델과 연결의 「쓰는 차례」에서 쓸 수 있는 API 키를 넣거나 맨 위로 옮긴 뒤 다시 불러 주세요";

/// 쓸 수 있는 계정이 남지 않아 끝난 턴 — 계정마다의 까닭(「로그인이 풀림」)은 [`with_account_trail`] 이 붙인다.
pub fn login_refused_notice(reason: Option<&str>) -> String {
    let tail = reason.map(|r| format!(". 원인: {r}")).unwrap_or_default();
    format!("(답하지 못하고 끝났습니다 — 다시 시도하지 않습니다{tail})")
}

/// 정본 `stallNotice`. `screen` 은 `gate`·`idle`·`stuck`, 그 밖(모름)은 옛 문장.
pub fn stall_notice(stall_ms: u64, screen_line: Option<&str>, screen: Option<&str>) -> String {
    // `Math.round(ms / 60_000)` — 양수에서 반올림(0.5 는 올림).
    let min = (stall_ms + 30_000) / 60_000;
    let err_line = screen_line
        .filter(|l| !l.is_empty())
        .map(|l| format!(" 화면의 마지막 오류 줄: \"{l}\""))
        .unwrap_or_default();
    match screen {
        Some("gate") => format!(
            "(하네스가 {min}분 동안 확인 물음 앞에 서 있어 접었습니다 — 이 스레드의 터미널을 열어 무엇을 묻는지 확인한 뒤 다시 불러 주세요.{err_line})"
        ),
        Some("idle") => format!(
            "(답을 남기지 못하고 끝났습니다 — {min}분 뒤에 알아채 접었습니다. 다시 부르면 이어서 합니다.{err_line})"
        ),
        Some("stuck") => format!(
            "(하네스가 {min}분 동안 아무것도 하지 않아 접었습니다 — 다시 불러도 같은 곳에서 멈출 수 있어 자동으로 다시 시도하지 않습니다. \
             이 스레드의 터미널을 열어 화면을 확인해 주세요.{err_line})"
        ),
        _ => format!(
            "(하네스가 {min}분 동안 아무것도 하지 않아 접었습니다 — 다시 시도하지 않습니다: \
             같은 자리에 다시 서기 때문입니다. 이 스레드의 터미널을 열어 화면을 확인해 주세요 — \
             확인을 기다리는 물음이 서 있을 수 있습니다.{err_line})"
        ),
    }
}

/// 사람이 [중단] 한 턴의 실패 칸 — 결말 갈래(`settle`)와 턴 뒤 갈래(`apply_after_turn`)가 같이 쓴다.
pub const CANCELED_WHAT: &str = "사람이 중단해 답하지 않고 턴을 끝냈다";
pub const CANCELED_REASON: &str = "다시 시도하지 않는다 — 이어서 하려면 다시 불러야 한다";
/// 사람이 멈춘 턴의 `message.fail` 코드 — 서버·화면이 「막힘」이 아니라 「멈춤」으로 센다.
pub const CANCELED_CODE: &str = "canceled";
/// 사람이 [중단] 한 턴의 통지 — 누가 눌렀는지는 싣지 않는다(본문의 `@이름` 은 그 사람을 다시 부른다).
pub const CANCELED_NOTICE: &str = "(중단 요청을 받아 이 턴을 멈췄습니다 — 다시 시도하지 않습니다. 이어서 하려면 다시 불러 주세요.)";

/// 429 로 접은 부름의 `message.fail` 코드(`laneCode` 인 [`RATE_LIMITED_CODE`] 와 다른 칸이다) — 서버가 대기 줄과 예약을 세운다. 이 코드를 모르는 서버는 입력을 거절하고 글을 세우지 않는다.
pub const CALL_RATE_LIMITED_CODE: &str = "rate_limited";
/// 서버가 그 예약을 세우지 못했을 때 서는 글.
pub const RATE_LIMITED_NOTICE: &str = "(AI 서비스가 요청이 많다며 받지 않아(429) 답하지 못했습니다 — 다시 시도하는 예약도 걸지 못해 여기서 멈췄습니다. 잠시 뒤 다시 불러 주세요)";

/// 꺼진 하네스 통지의 할 일 한 줄.
pub const HARNESS_OFF_REASON: &str = "에이전트 설정에서 다른 하네스를 고르거나, 이 하네스를 다시 쓰려면 서버와 이 기기의 오퍼레이터에 HARKROOM_EXTRA_HARNESSES=on 을 준 뒤 다시 띄운다";

/// 꺼진 하네스 문장 — 멘션 턴의 실패 글과 터미널 열기 거절이 같이 쓴다.
pub fn harness_off_notice(harness: &str) -> String {
    format!(
        "꺼진 하네스({harness})입니다 — 지금은 쓰지 않게 꺼 둔 하네스라 띄우지 않았습니다. 다른 하네스로 바꿔 돌리지도 않았습니다. \
         에이전트 설정에서 다른 하네스를 고르거나, 다시 쓰려면 서버와 이 기기의 오퍼레이터에 HARKROOM_EXTRA_HARNESSES=on 을 준 뒤 다시 띄워 주세요."
    )
}

/// [`FailBody`] → 스레드에 남길 본문(계정 흔적 붙이기 전).
pub fn fail_body_text(body: &FailBody) -> String {
    match body {
        FailBody::LeaseLost => LEASE_LOST_NOTICE.into(),
        FailBody::LeaseExpired => LEASE_EXPIRED_NOTICE.into(),
        FailBody::TierWaitCap => TIER_WAIT_CAP_NOTICE.into(),
        FailBody::Quota {
            subscription,
            resets_at,
            ..
        } => quota_notice(*subscription, resets_at.as_deref()),
        FailBody::SessionConflict => session_conflict_notice(),
        FailBody::ProviderLane { code } => provider_lane_notice(code),
        FailBody::NoLease { why } => no_lease_notice(*why),
        FailBody::ModelRejected { api_error } => model_rejected_notice(api_error),
        FailBody::HarnessOff { harness } => format!("({})", harness_off_notice(harness)),
        FailBody::ThreadModelRejected {
            model,
            effort,
            api_error,
        } => thread_model_rejected_notice(model.as_deref(), effort.as_deref(), api_error),
        FailBody::Stall {
            stall_ms,
            screen,
            screen_line,
        } => stall_notice(*stall_ms, screen_line.as_deref(), screen.as_deref()),
        FailBody::Canceled => CANCELED_NOTICE.into(),
        FailBody::RateLimited => RATE_LIMITED_NOTICE.into(),
        FailBody::LoginRefused { reason } => login_refused_notice(reason.as_deref()),
        FailBody::Retry { tried, reason } => retry_notice(*tried, reason.as_deref()),
    }
}

/// 계정 이유 한 칸(종류만). **계정 이름을 싣지 않는다** — 이 말은 스레드 본문과 실패 카드 `reason` 으로 서버에 가고,
/// 계정 이름은 계정 풀의 폴더 이름이라 사람 이름일 수 있다(#1039). `계정 N`(이 턴에서 시도한 순서, 1부터)으로 쓰고,
/// 어느 계정인지는 러너 로그의 전환 줄(`switch_log_line`)이 같은 순서로 남긴다. 정본 `prompt.ts::accountFailureText` 와 같다.
fn account_failure_text(f: &AccountFailure, index: usize) -> String {
    let who = match f.account {
        None => "(기본 계정)".to_string(),
        Some(_) => format!("계정 {}", index + 1),
    };
    match f.kind {
        AccountFailureKind::Gate => format!("{who}: 설정 확인 화면에서 사람의 선택을 기다림"),
        AccountFailureKind::Quota => match &f.resets_at {
            None => format!("{who}: 사용량 한도"),
            Some(at) => format!("{who}: 사용량 한도({at} 에 풀림)"),
        },
        AccountFailureKind::Credential => format!("{who}: 로그인이 풀림"),
        AccountFailureKind::LoginMissing => format!("{who}: 로그인이 없음"),
        AccountFailureKind::Timeout => format!("{who}: 입력창이 뜨지 않음(시간 초과)"),
    }
}

/// 정본 `withAccountTrail` — 축을 안 넘겼으면 원문 그대로.
pub fn with_account_trail(notice: &str, trail: &[AccountFailure]) -> String {
    if trail.is_empty() {
        return notice.into();
    }
    let mut lines = vec![notice.to_string(), "계정별 이유:".to_string()];
    lines.extend(
        trail
            .iter()
            .enumerate()
            .map(|(i, f)| format!("- {}", account_failure_text(f, i))),
    );
    if trail.iter().any(|f| f.kind == AccountFailureKind::Gate) {
        lines.push(
            "설정 확인 화면에 선 계정은 그 계정으로 claude 를 터미널에서 한 번 실행해 화면의 물음에 답하면 풀립니다. 그 뒤 다시 불러 주세요."
                .into(),
        );
    }
    lines.join("\n")
}

/// 정본 `accountTrailReason` — 실패 카드 `reason` 한 줄.
pub fn account_trail_reason(trail: &[AccountFailure]) -> Option<String> {
    if trail.is_empty() {
        return None;
    }
    Some(
        trail
            .iter()
            .enumerate()
            .map(|(i, f)| account_failure_text(f, i))
            .collect::<Vec<_>>()
            .join(" · "),
    )
}

#[cfg(test)]
#[path = "fail_text_tests.rs"]
mod tests;
