//! 요청 길에서 읽던 env 스위치를 프로세스에서 한 번만 읽는다(s39 A).
//!
//! 이 값들은 파드가 뜬 뒤 바뀌지 않는다(바꾸려면 매니페스트를 고쳐 다시 띄운다) — 그런데 요청마다 `std::env::var` 로
//! 다시 읽고 있었다(환경 잠금 + 문자열 복사). 여기서 처음 쓸 때 한 번 읽어 쥐고, [`force_all`] 로 기동 때 미리 채운다.
//! 판정 함수(`delegation_v2`·`principal_invoke_enabled` 등)는 그대로 — 값을 어디서 가져오는지만 바뀐다.
use std::sync::LazyLock;

macro_rules! env_once {
    ($($(#[$m:meta])* $name:ident = $key:literal;)*) => {
        $(
            $(#[$m])*
            pub static $name: LazyLock<Option<String>> = LazyLock::new(|| std::env::var($key).ok());
        )*
        /// 기동 때 전부 한 번 읽는다(`routes::router`).
        pub fn force_all() {
            $( LazyLock::force(&$name); )*
        }
    };
}

env_once! {
    /// 위임 v2 스위치(`msg_post::delegation_v2`).
    DELEGATION_V2 = "HARKROOM_DELEGATION_V2";
    /// 글의 칸 표지 스위치(`chat_lane::mode`) — `shadow`·`on` 일 때 찍는다(기록만). 없으면 꺼짐.
    CHAT_LANE = "HARKROOM_CHAT_LANE";
    /// 서버 쪽 백그라운드 켜짐(`loops::bg::background_enabled`).
    BACKGROUND_ENABLED = "HARKROOM_BACKGROUND_ENABLED";
    /// 원인 제공자 부름 스위치(`mention_calls::principal_invoke_enabled`).
    PRINCIPAL_INVOKE = "HARKROOM_PRINCIPAL_INVOKE";
    /// 자기 쪼개기 스위치(`mcp::delegate_gate::self_split_on`).
    SELF_SPLIT = "HARKROOM_SELF_SPLIT";
    /// 자기 조각 수 상한(`mcp::delegate_gate::piece_cap`).
    SELF_PIECE_CAP = "HARKROOM_SELF_PIECE_CAP";
    /// 카드 판정 응답 칸(`self_serve::hint_on`).
    ASK_SELF_SERVE = "HARKROOM_ASK_SELF_SERVE";
    /// 조각 판정 스위치(`piece_verdict::switch_on`).
    PIECE_VERDICT = "HARKROOM_PIECE_VERDICT";
    /// 판에서 잡기 스위치(`work_claim::switch_on`).
    WORK_CLAIM = "HARKROOM_WORK_CLAIM";
    /// 좁히지 않은 잡기 스위치(`work_claim::pull_switch_from_env`).
    WORK_PULL = "HARKROOM_WORK_PULL";
    /// 턴이 서고 끝날 때 뿌리 작업 상태 옮기기 스위치(`work_run::switch_from_env`).
    WORK_RUN = "HARKROOM_WORK_RUN";
    /// 에이전트별 동시 턴 상한(`turn_cap::parse_cap`).
    AGENT_TURN_CAP = "HARKROOM_AGENT_TURN_CAP";
    /// 허용 표 더하기·빼기 스위치(`device_allow::parse_switch`).
    MULTI_DEVICE = "HARKROOM_MULTI_DEVICE";
    /// 비밀 꺼내기 기기 판정 스위치(`secret_device::parse_switch`).
    SECRET_DEVICE = "HARKROOM_SECRET_DEVICE";
    UI_CHECKLIST = "HARKROOM_UI_CHECKLIST";
    /// 스레드 집 규칙 그림자(`thread_home::parse_switch`).
    THREAD_HOME = "HARKROOM_THREAD_HOME";
    /// 오퍼레이터 최소 판(`thread_home::parse_version`) — 없으면 판정하지 않는다.
    MIN_OPERATOR_VERSION = "HARKROOM_MIN_OPERATOR_VERSION";
    /// 최소 판 아래 오퍼레이터의 새 잡기 거절(`thread_home::parse_gate`) — `on` 일 때만 거절하고, `shadow` 는 거절했을 잡기를 적기만 한다.
    MIN_OPERATOR_GATE = "HARKROOM_MIN_OPERATOR_GATE";
    /// 하위 결과 모으기 스위치(`split_collect::enabled`).
    SPLIT_COLLECT = "HARKROOM_SPLIT_COLLECT";
    /// 단계 처분 스위치(`loops::plan_dispose::mode`) — 읽기 답이 미처분 단계를 싣는지에 쓴다(`turn` 부터).
    PLAN_DISPOSE = "HARKROOM_PLAN_DISPOSE";
    /// 위임이 선 계획 단계를 `active` 로(`mcp::plan_write::call_active_on`) — `on` 일 때만.
    PLAN_CALL_ACTIVE = "HARKROOM_PLAN_CALL_ACTIVE";
    /// 닫힌 위임에 늦게 온 결과 글 알림(`late_report::mode`) — `on`·`shadow` 만 뜻이 있다.
    LATE_REPORT_NOTIFY = "HARKROOM_LATE_REPORT_NOTIFY";
    /// 목적 닫기 연쇄 그림자 셈(`root_cascade::mode`) — `shadow`·`on` 모두 셈만 한다.
    ROOT_CASCADE = "HARKROOM_ROOT_CASCADE";
    /// 사람 신호 뒤 뿌리 나무의 턴 수 상한(`root_budget::parse_turn_cap`) — 그림자 판정에만 쓴다. 없으면 수만 적는다.
    ROOT_TURN_CAP = "HARKROOM_ROOT_TURN_CAP";
    /// 키 하나의 하루 가중 토큰 상한(`key_budget::parse_cap`) — 그림자 판정에만 쓴다. 없으면 판정하지 않는다.
    KEY_DAILY_TOKEN_CAP = "HARKROOM_KEY_DAILY_TOKEN_CAP";
    /// 경로 겹침 순서 대기 그림자(`path_wait::parse_switch`) — `shadow`·`on` 모두 기록만 한다.
    PATH_WAIT = "HARKROOM_PATH_WAIT";
    /// 한도 대기 길(`quota_wait::parse_switch`) — `on` 이면 기다리면 풀리는 실패 글이 의무를 닫지 않고 대기 줄을 세운다. `shadow` 는 그 판정을 적기만 한다.
    QUOTA_WAIT = "HARKROOM_QUOTA_WAIT";
    /// 실행 자격 넘김(`cred_failover::parse_mode`) — `shadow` 는 넘겼을 판정만 적고 `on` 은 한도인 줄을 건너뛴다.
    CRED_FAILOVER = "HARKROOM_CRED_FAILOVER";
    /// 고르기 새 규칙 그림자(`run_resolve::parse_switch`) — `shadow` 만 뜻이 있다(견준 결과를 적기만 한다).
    RUN_RESOLVE = "HARKROOM_RUN_RESOLVE";
    /// 같은 담당 다시 부르기 줄 세우기 그림자(`delegation_queue::parse_switch`) — `shadow`·`on` 모두 기록만 한다.
    DELEGATION_QUEUE = "HARKROOM_DELEGATION_QUEUE";
    /// 위임장 강제(`lease_read::mandate_switch`).
    MANDATE_ENFORCE = "HARKROOM_MANDATE_ENFORCE";
    /// 범위 허락 머지 스위치(`review_verdict::mode`) — `shadow`·`on` 일 때만 검토 판정을 적는 길이 붙는다.
    MERGE_SCOPE = "HARKROOM_MERGE_SCOPE";
    /// 게이트별 검토자 계정 id 목록(`review_verdict::Gates::from_env`).
    REVIEW_GATES = "HARKROOM_REVIEW_GATES";
    /// 범위 카드를 받는 저장소 owner 목록(`merge_scope::Owners::from_env`) — 비면 아무 저장소도 받지 않는다.
    MERGE_SCOPE_OWNERS = "HARKROOM_MERGE_SCOPE_OWNERS";
    /// avcs 서버 env 값(빈 값 거르기는 쓰는 쪽이 한다).
    AVCS_BASE_URL = "AVCS_BASE_URL";
    /// 첨부 상한(`attachment_upload::max_bytes_from_env`).
    ATTACHMENT_MAX_BYTES = "ATTACHMENT_MAX_BYTES";
}

/// `Option<&str>` 꼴로 — 기존 판정 함수에 그대로 넘긴다.
pub fn get(v: &'static LazyLock<Option<String>>) -> Option<&'static str> {
    v.as_deref()
}
