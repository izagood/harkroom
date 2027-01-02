//! SW1~SW3 — 스위치 등록부, 스위치 표의 메모리 사본, 읽기 함수.
//!
//! 「시험 요청으로 재고 저절로 켬」 장치(안 A: 실행 중 스위치 표 + 서버 판정기)의 앞 두 조각이다. 값의 출처는 둘이고 차례는
//! **스위치 표(`switch_value`) → env → 기본값**이다. 표가 비어 있으면 동작은 env 만 읽던 때와 같다. 표에 쓰는 길은 시험 장치
//! ([`super::switch_trial`])와 사람 카드([`super::switch_card`]) 둘이고, 둘은 같은 잠금([`lock_writes`])을 잡는다.
//! 예행 줄(`switch_canary`)은 카드 장치가 켜졌을 때만 읽는다 — 정한 계정에만 만료까지 전체 값보다 먼저 통한다.
//!
//! - 등록부([`REGISTRY`]): 이 길로 읽는 스위치의 키·받는 값·기본값·등급. 등록부에 없는 키는 이 길로 읽지 못한다([`find`]) —
//!   표에 그런 키의 줄이 있어도 사본에 싣지 않는다.
//! - 읽기([`read`]): 지금 유효한 값 — 받는 값 가운데 하나를 돌려준다([`effective`]). 표의 글자가 받는 값이 아니면 그 줄은 없는
//!   것으로 보고 env 로 넘어간다. env 가 없거나 모르는 글자면 기본값이다([`resolve`]).
//!   env 는 프로세스에서 한 번만 읽는다(파드가 뜬 뒤 바뀌지 않는다, `env_once` 와 같은 약속).
//! - 시험 범위([`read_for`]): 표의 `account:<계정 id>` 줄은 그 계정이 한 일에만 그 값을 준다 — 시험이 열린 동안만 있다.
//!   계정을 아는 자리에서 [`read_for`] 로 읽어야 그 줄이 보인다. [`read`] 는 전체 범위만 본다.
//! - 사본([`reload`]): 표의 전체 범위 줄(`scope = 'all'`)과 시험 범위 줄을 읽어 프로세스 안에 쥔다. 기동 때 한 번, 그 뒤 30초마다
//!   ([`spawn_refresh`]), 그리고 표가 바뀌었다는 알림([`SWITCH_CHANNEL`], 표의 트리거가 보낸다)이 오면 다시 읽는다. 읽기가
//!   실패하면 쥐고 있던 사본을 그대로 둔다(표가 아직 없으면 빈 사본 = env 만). 요청 길은 DB 를 읽지 않는다.
//! - 등급([`Grade`]): 시험을 통과했을 때 사람 카드 없이 켜도 되는가. 판정 루프([`super::switch_trial`])가 읽는다 — `Auto` 만
//!   전체 줄을 쓴다. 등급을 코드에 두는 까닭은 PR 에서 검토받기 위해서다.
//!
//! 값의 뜻(무엇이 켬인가)은 스위치를 쓰는 모듈의 판정 함수가 그대로 가진다(`parse_wait_switch`·`parse_scope`·
//! `workdir_note::parse_switch`). 여기는 「어느 글자가 지금 값인가」만 답한다.
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

/// 시험을 통과했을 때 켜는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    /// 사람 카드 없이 켜도 된다 — 끄면 그대로 원복되고, 권한·비밀·머지·비용 상한을 넓히지 않고, 지우는 데이터가 없다.
    Auto,
    /// 시험을 통과해도 사람 카드가 필요하다.
    Card,
    /// 사람 카드([`super::switch_card`])로만 켠다 — env 를 읽지 않고(예행 줄 → 전체 줄 → 기본값) 시험도 열 수 없다.
    /// [`super::switch_order::ROWS`] 에 줄이 있어야 하고, 값을 모르거나 순서가 어긋나면 그 줄의 `when_unknown` 이다.
    CardOnly,
}

/// 등록부 한 줄.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    /// 환경 변수 이름이자 스위치의 키.
    pub key: &'static str,
    /// 받는 값(소문자). 이 밖의 글자는 기본값으로 읽는다.
    pub values: &'static [&'static str],
    /// 기본값 — `values` 가운데 하나이고, 옛 동작 그대로인 값이다.
    pub default: &'static str,
    pub grade: Grade,
}

/// V1 — `on` 이면 근거 없는 `waiting` 선언을 거절하고 목적 루프가 그런 선언만으로는 쉬지 않는다.
pub const WAIT_BASIS: Switch = Switch {
    key: "HARKROOM_WAIT_BASIS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// N1 — 목적 루프가 진전을 가리는 지문의 범위. `work` 면 일 단위 지문이다.
pub const PROGRESS_SCOPE: Switch = Switch {
    key: "HARKROOM_PROGRESS_SCOPE",
    values: &["thread", "work"],
    default: "thread",
    grade: Grade::Auto,
};

/// N2 — `on` 이면 턴 동안 작업 폴더가 달라진 것을 진전으로 친다. `mark` 는 러너가 지문을 뜨게만 하고(사건·측정의 그 칸이
/// 채워진다) 진전에는 치지 않는다 — 켜기 전 값을 쌓는 데 쓴다.
pub const WORKDIR_PROGRESS: Switch = Switch {
    key: "HARKROOM_WORKDIR_PROGRESS",
    values: &["off", "mark", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// N3 — `on` 이면 자격 단계 고르기가 「임대 수 ≥ 풀의 계정 수」를 바쁨으로 보지 않는다(`cred_tier::no_busy`).
/// **`HARKROOM_CRED_TIER` 가 `shadow`·`on` 일 때만 뜻이 있다** — 단계 고르기가 꺼져 있으면 바쁨 판정도 측정 줄
/// (`cred.tier_pick`)도 돌지 않아, 이 스위치를 켜도 달라지는 것이 없고 켜기 전 값도 쌓이지 않는다.
/// 한 계정에 턴이 몰려 한도에 빨리 닿을 수 있어 등급은 카드다.
pub const CRED_NO_BUSY: Switch = Switch {
    key: "HARKROOM_CRED_NO_BUSY",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// V3 — `on` 이면 위임 담당의 「진행 소식」(결과 글이 아닌 턴 끝 update)으로는 위임자를 깨우지 않는다. 결말·막힘·물음은 그대로 깨운다.
pub const NO_PROGRESS_WAKE: Switch = Switch {
    key: "HARKROOM_NO_PROGRESS_WAKE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V8 — 턴 임대·깨움 행에 찍힌 위임 id 읽기(`delegation_shadow`). `shadow` 는 다섯 자리에서 지금 추론과 견주어 세기만 한다.
/// `on` 은 **중간 소식(update) 자리만** 찍힌 값을 쓴다: 찍힌 값이 그 턴의 의무 하나를 줄 때 그 의무에만 표시하고, 아니면 옛 추론
/// 그대로다 — 표시되는 의무는 옛 집합의 부분집합이라 깨움이 줄기만 하고, 권한·비밀·머지 범위를 넓히지 않는다. 끄면 그대로 원복된다.
/// 닫기·보고처로 범위를 넓히는 판에서는 등급을 카드로 올린다.
pub const DELEGATION_THREAD: Switch = Switch {
    key: "HARKROOM_DELEGATION_THREAD",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V4 — `on` 이면 계획 단계에 이어진 카드에 답이 달릴 때 그 단계의 담당(카드 쓴 이와 다른 에이전트)도 깨운다.
/// 깨움 문(채널 보임·답한 사람이 부를 수 있음)은 그대로 탄다 — 권한·비밀·머지 범위는 넓히지 않는다.
pub const ASK_STEP_WAKE: Switch = Switch {
    key: "HARKROOM_ASK_STEP_WAKE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V5 — `on` 이면 보고된 의무를 그 보고를 받은 위임자의 턴이 끝날 때 「받음」으로 닫는다(`report_ack`).
/// **켜기 전에 `HARKROOM_LATE_REPORT_NOTIFY=on` 이 먼저다** — 닫힌 뒤 담당이 올리는 후속 보고는 늦은 보고 길
/// (`late_report`)로만 위임자에게 닿는데, 그 스위치가 꺼져 있으면 조용히 닿지 않고, 켜져 있어도 닫힌 지
/// `LATE_REPORT_WINDOW_SEC`(6시간)를 넘으면 닿지 않는다. 그 스위치는 등록부 밖이라 판정기가 이 앞 조건을 보지 못한다 —
/// 그래서 등급은 카드다.
pub const REPORT_ACK: Switch = Switch {
    key: "HARKROOM_REPORT_ACK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// V9a — `on` 이면 작업 나무 읽기(`GET /threads/{rootId}/work`)가 작업별 토큰·턴 시간 합(`cost`)과 뿌리의 나무 합(`treeCost`)을
/// 싣는다(`work::cost_for` — 시험 값은 시험 계정이 담당인 작업 행에만 닿는다). 읽기 답에 칸을 더할 뿐이다 — 이 수로 멈추거나 거절하는 곳이 없고, 끄면 칸이 빠진다.
pub const WORK_COST: Switch = Switch {
    key: "HARKROOM_WORK_COST",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V10b — `on` 이면 박동이 끊긴 턴 임대를 **다른 오퍼레이터**에게 다시 줄 수 있다. 조건 셋이 모두 참일 때만이다
/// (`turn_lease::handover_ok` — 앞 임대 박동 끊김 · 묻는 오퍼레이터의 살아 있는 잡은 줄 · 묻는 러너만 스레드 임대를 쥠).
/// 턴 임대는 비밀·머지 권한의 근거라 등급은 카드다. 쓰기 역할에 `turn_lease::LEASE_HANDOVER_PRIVILEGES` 가 없으면 켜도 넘기지 않는다.
pub const LEASE_HANDOVER: Switch = Switch {
    key: "HARKROOM_LEASE_HANDOVER",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// N3 나머지 — `on` 이면 자격 단계 기다림(409 `credential_tier_wait`) 답에 `quietWait` 칸을 싣는다. 그 칸을 아는 러너는 8분 뒤
/// 「임대 잃음」 실패 글을 내는 대신 60초마다 다시 물으며 길게 기다린다(판에서 다른 기기가 잡거나 줄이 풀릴 때까지, 러너의 긴
/// 상한을 넘으면 까닭을 적은 실패 글 하나). 답에 칸 하나를 더할 뿐이다 — 임대는 여전히 나가지 않고 권한·비밀·머지 범위를 넓히지
/// 않으며, 끄면 다음 물음부터 옛 길(8분 상한)이다. 시험 범위는 묻는 러너의 에이전트 계정이다.
pub const TIER_WAIT_QUIET: Switch = Switch {
    key: "HARKROOM_TIER_WAIT_QUIET",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V2 — 진전 없음 사다리(`objective_loop::ladder_for`). `on` 이면 목적 루프가 진전 없는 구간마다 위임자에게 한 번 알리고, 다시
/// 부르는 간격이 끝까지 벌어져도 그대로면 사람 카드를 세우고 쉰다. 기다림이 된 한도 실패(`quota_wait`)로 끝난 턴은 실패로 닫지 않고
/// 기다림으로 읽는다. 세우는 카드·알림은 그 일의 스레드 안이고 권한·비밀·머지 범위를 넓히지 않으며, 끄면 다시 부르기만 하는
/// 옛 동작으로 돌아간다(이미 선 카드는 답할 수 있다).
/// **켜는 차례**: 터미널 안에서만 한 일을 진전으로 치는 [`WORKDIR_PROGRESS`] 가 먼저다 — 꺼져 있으면 그런 턴이 진전 없음으로 세어진다.
pub const STALL_LADDER: Switch = Switch {
    key: "HARKROOM_STALL_LADDER",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// s245 W-B — 한도 대기 길(`quota_wait`). `on` 이면 기다리면 풀리는 실패 글(풀리는 때를 실은 한도)이 위임 의무를
/// 닫지 않고 풀리는 때에 대기 줄 + 예약을 세운다. `shadow` 는 그 판정을 적기만 한다.
/// 서는 것은 그 에이전트가 `turn.wake` 로 스스로 걸 수 있는 예약과 같은 꼴이다(하한 1분은 같고, 상한은 `turn.wake` 의 6시간보다 긴 하루 — 키 상한이 다음 자정에 풀려서다) — 권한·비밀·머지 범위를 넓히지 않고,
/// 끄면 새 실패 글은 다시 의무를 닫는다(이미 걸린 예약은 한 번 깨우고 끝난다).
pub const QUOTA_WAIT: Switch = Switch {
    key: "HARKROOM_QUOTA_WAIT",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 자격② 나머지 — `on` 이면 기다림이 된 한도 실패(`quota_wait`)에서 실패 글을 세우지 않고 대기 줄 하나만 세운다
/// (`mcp::msg_post::answer_fail`). **[`QUOTA_WAIT`] 가 `on` 일 때만 뜻이 있다.** 대기 줄을 새로 세우지 못했으면(풀리는 때를 못 읽음 ·
/// 이미 걸린 예약 · 줄 쓰기 실패 · 사람 차례를 알리는 실패) 실패 글은 지금처럼 선다. 서는 글이 하나 줄 뿐이다 — 권한·비밀·머지
/// 범위를 넓히지 않고, 끄면 다음 실패부터 실패 글 + 대기 줄이다.
pub const QUOTA_WAIT_LINE_ONLY: Switch = Switch {
    key: "HARKROOM_QUOTA_WAIT_LINE_ONLY",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 한도 대기의 지난 시각 물러서기(`quota_wait::stale_wait_ms`). `on` 이면 풀리는 때가 **이미 지난** 한도 실패의 대기 줄을
/// 늘 1분 뒤가 아니라, 그 스레드에서 같은 에이전트가 최근에 세운 그런 줄 수만큼 벌려(1분 → 2분 → 4분 … 최대 1시간) 세운다.
/// **[`QUOTA_WAIT`] 가 `on` 일 때만 뜻이 있다.** 풀리는 때가 앞날인 실패는 닿지 않는다. 깨우는 간격이 벌어질 뿐이다 —
/// 권한·비밀·머지 범위를 넓히지 않고 지우는 데이터가 없으며, 끄면 다음 실패부터 다시 1분 뒤다.
pub const QUOTA_WAIT_BACKOFF: Switch = Switch {
    key: "HARKROOM_QUOTA_WAIT_BACKOFF",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V2 신호 C — 예약만 되거는 고리(`objective_loop::wake_only`). `on` 이면 예약으로 깬 턴이 진전 지문은 그대로인 채 예약만 다시
/// 걸고 끝난 것을 세고, 연속 [`super::objective_loop::WAKE_LOOP_FROM`] 번째부터 진전 없는 회차로 쳐서 사다리
/// ([`STALL_LADDER`] 가 켜진 에이전트만)에 올린다 — 위임자 알림, 그 뒤 사람 카드. 감시(`watch`) 예약·PR 감시가 걸린 일은
/// 세기만 하고 올리지 않으며, 한도 대기는 세지 않는다. 사람이 멈춤 카드에서 이어 가라고 하면 0 부터 다시 센다. 서는 것은 사다리가 이미 세우는 알림 줄·카드와 같은 꼴이다 — 권한·비밀·머지 범위를 넓히지 않고
/// 지우는 데이터가 없으며, 끄면 예약이 걸린 턴 끝은 전처럼 기다림이다.
pub const WAKE_LOOP_LADDER: Switch = Switch {
    key: "HARKROOM_WAKE_LOOP_LADDER",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V2 — 멈춤 카드의 셋째 선택지 「방향 바꿈」(`objective_stall::OPTION_REDIRECT`). `on` 이면 새 멈춤 카드(뿌리 작업·넘겨받은 일
/// 둘 다)에 그 선택지가 실린다. 고르면 일은 닫지 않고 회차 칸을 처음으로 돌린 뒤 담당을 깨운다 — 「계속」과 같은 문장이고 사건의
/// `by` 만 다르다. 카드 선택지 하나를 더할 뿐이다 — 권한·비밀·머지 범위를 넓히지 않고, 끄면 새 카드는 전과 같다(이미 선 카드의
/// 선택지는 답할 수 있다).
pub const STALL_REDIRECT: Switch = Switch {
    key: "HARKROOM_STALL_REDIRECT",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V7 — 계획판 단계의 「멈춤?」·「한도 대기」 표시와 멈춤 카드의 까닭 한 줄(`plan_hold_marks`). `on` 이면 계획판 읽기 답이
/// 단계마다 `holds` 칸을 덧붙이고 새 멈춤 카드 표지에 까닭(`reason`)이 실린다. 이미 그 스레드를 볼 수 있는 사람에게 나가는 답에
/// 시각·수·카드 글 id 만 더한다 — 권한·비밀·머지 범위를 넓히지 않고 지우는 데이터가 없으며, 끄면 답이 전과 같다.
pub const PLAN_HOLD_MARKS: Switch = Switch {
    key: "HARKROOM_PLAN_HOLD_MARKS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// R2 — 놓친 깨움 되돌리기(`wake_redeliver`). `shadow` 는 ack 뒤 창 안에 턴 임대가 서지 않은 깨움을 세기만 하고, `on` 은 그 깨움
/// 행을 `pending` 으로 되돌려 프레임을 다시 보낸다(깨움마다 `MAX_REDELIVERS` 번까지, 줄 서 있는 것으로 보이면 되돌리지 않는다).
/// 다시 가는 것은 이미 그 기기에 갔던 알림 프레임이다 — 턴이 하나만 서는 것은 그대로 스레드·턴 임대가 지키고, 권한·비밀·머지 범위를
/// 넓히지 않으며 지우는 데이터가 없다. 끄면 다음 훑기부터 되돌리지 않는다(이미 `pending` 으로 돌아간 행은 평소처럼 전달된다).
pub const WAKE_REDELIVER: Switch = Switch {
    key: "HARKROOM_WAKE_REDELIVER",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V8 — 같은 담당을 다시 부를 때의 앞 의무 대체(`delegation_queue`). `shadow` 는 대체되는 앞 의무를 기록만 한다(동작 그대로).
/// `on` 은 앞 의무와 새 부름이 **같은 계획 단계**(둘 다 단계 없음 포함)일 때만 대체하고, 단계가 다르면 앞 의무를 열어 둔다.
/// 주체는 **담당**이다 — 시험 값은 시험 계정이 담당인 의무에만 닿는다. 열어 두는 것은 이미 선 의무뿐이라 권한·비밀·머지 범위를
/// 넓히지 않고 지우는 데이터가 없으며, 끄면 다음 부름부터 다시 단계와 상관없이 대체한다(열려 있던 의무는 위임자가 닫는다).
pub const DELEGATION_QUEUE: Switch = Switch {
    key: "HARKROOM_DELEGATION_QUEUE",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 신호 E — `on` 이면 사람이 멈춘 턴이 넘긴 일의 담당 턴까지 멈춤 신호를 전한다(`cancel_down`). 끊는 것은 멈춘 세션의 작업 아래에서
/// **이미 닫힌 위임**의 작업으로 도는 턴뿐이다(세션의 작업 id 와 담당이 둘 다 맞을 때). 멈춘 사람이 그 담당 에이전트의 소유자가
/// 아니어도 닿는다 — 직접 멈출 권한이 아니라 「그 사람이 멈춘 턴이 넘긴 일」이라는 사슬이 근거이고, 끊은 턴마다 감사 줄을 남긴다.
/// 비밀·머지 범위를 넓히지 않고 지우는 데이터가 없으며, 끄면 담당 턴이 끝까지 도는 옛 동작으로 돌아간다. 주체는 사람이 멈춘 에이전트다.
/// 담당이 그 작업으로 건 예약을 닫는 것은 `HARKROOM_WORK_ROUTE_SPLIT=on` 일 때만 듣는다(예약에 작업 id 가 그때만 적힌다) —
/// 서버가 거는 예약(한도 대기·목적 다시 알림)은 그때도 닫히지 않는다.
pub const CANCEL_DOWN: Switch = Switch {
    key: "HARKROOM_CANCEL_DOWN",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 신호 E 덧붙임 — `on` 이면 아래로 전하는 멈춤([`CANCEL_DOWN`] 이 켜져 있을 때만 돈다)이 담당의 **작업 없는 예약**도
/// 원인 글이 그 닫힌 위임을 가리킬 때 닫는다(`cancel_down` · `turn_settle::CAUSE_WAKES_COND`). 닫는 것은 사람의 멈춤으로 이미
/// 닫힌 위임의 담당이 그 일로 돈 턴에서 건 예약뿐이다 — 원인 글이 없는 예약·다른 글로 깬 턴이 건 예약·다른 스레드의 예약은
/// 닿지 않는다. 권한·비밀·머지 범위를 넓히지 않고, 닫힌 예약은 줄에 표시가 남으며(지우지 않는다) 끄면 다음 멈춤부터 그런 예약이
/// 다시 산다. 주체는 사람이 멈춘 에이전트다.
pub const CANCEL_DOWN_CAUSE_WAKES: Switch = Switch {
    key: "HARKROOM_CANCEL_DOWN_CAUSE_WAKES",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// C1·C3 — 잡은 줄(`claim_basis`). `shadow`·`on` 이면 턴 임대를 낸 뒤 그 (기기, 에이전트, 스레드)의 살아 있는 잡은 줄이
/// 있었는지를 읽어 측정 한 줄(`lease.claim_basis`)로 남긴다 — 둘은 같고 기록만 한다(발급·거절·답은 바뀌지 않는다).
/// `enforce`(C3)는 거기에 더해 발급 tx 안에서 같은 자리를 읽고, 거절 규칙(`HARKROOM_CLAIM_BASIS_REFUSE`, 기본은 「다른 기기가
/// 그 줄을 쥐고 있다」뿐)에 걸리면 임대를 내지 않는다. 좁히기만 한다 — 줄이 있다고 열리는 길은 없고, 못 읽으면 임대는 나간다.
/// 임대를 거절하는 값이 있어 등급은 카드다(시험을 통과해도 사람이 켠다).
pub const CLAIM_BASIS: Switch = Switch {
    key: "HARKROOM_CLAIM_BASIS",
    values: &["off", "shadow", "on", "enforce"],
    default: "off",
    grade: Grade::Card,
};

/// V8 — 에이전트가 쓴 답글이 에이전트인 머리 주인을 깨우던 것(`thread_reply`)을 걷는다(`agent_reply_wake`). `shadow` 는 예전 그대로
/// 깨우고 꼴만 적는다. `on` 은 깨우지 않는다 — 결과 글인데 그 작성자가 머리 주인에게서 받은 의무가 그 스레드에 없을 때만 남긴다.
/// 넘긴 일의 결말·물음은 제 길(`delegation_done`·`delegation_update`·`ask_answered`·부름)로 그대로 간다. 깨움이 줄기만 하고
/// 권한·비밀·머지 범위를 넓히지 않으며 지우는 데이터가 없고, 끄면 그대로 원복된다. 주체는 머리 주인(깨움을 받는 쪽)이다.
pub const NO_AGENT_REPLY_WAKE: Switch = Switch {
    key: "HARKROOM_NO_AGENT_REPLY_WAKE",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// V8 덧붙임 — DM 방에서 에이전트가 쓴 글이 **에이전트인 상대**를 깨우던 것(`dm`)을 걷는다(`agent_reply_wake::decide_dm`).
/// 값과 남기는 것은 [`NO_AGENT_REPLY_WAKE`] 와 같다: `shadow` 는 예전 그대로 깨우고 꼴만 적고, `on` 은 의무 없는 결과 글만 남긴다.
/// 부름(`agent.call`)·넘긴 일의 결말·카드 답은 제 길로 그대로 가고, 사람이 쓴 글·사람인 상대는 닿지 않는다. 깨움이 줄기만 하고
/// 권한·비밀·머지 범위를 넓히지 않으며 지우는 데이터가 없고, 끄면 그대로 원복된다. 주체는 깨움을 받는 상대 에이전트다.
pub const NO_AGENT_DM_WAKE: Switch = Switch {
    key: "HARKROOM_NO_AGENT_DM_WAKE",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// s58 — 얇은 작업 행(`light_work`). `on` 이면 예약이 울릴 때와 알리기 부름(`expect: "none"`)이 올 때, 그 스레드에서 그 에이전트가
/// 맡은 열린 작업이 하나도 없으면 뿌리 작업 한 줄을 세운다 — 작업 행 없이 뜨던 턴이 잡을 줄을 갖는다. 열린 작업이 있으면 아무것도
/// 하지 않는다. 세운 행은 그 턴이 기다릴 것 없이 끝나면 턴 끝 판정이 닫는다(목적 루프가 알림 턴을 다시 부르지 않게). 작업 행은
/// 권한의 근거가 아니고 위임장·원인 사람 칸은 비어 있다 — 권한·비밀·머지 범위를 넓히지 않고 지우는 데이터가 없으며, 끄면 다음
/// 깨움부터 행을 세우지 않는다(이미 선 얇은 행은 같은 규칙으로 닫힌다). 주체는 깨어나는 에이전트다.
pub const LIGHT_WORK: Switch = Switch {
    key: "HARKROOM_LIGHT_WORK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 시킨 사람 잇기(카드 답) — `on` 이면 내가 세운 카드의 답으로 깬 턴의 임대에, 답한 사람이 아니라 **카드를 세운 턴을 시킨 사람**을
/// 적는다(`principal_shadow::effective`). 답한 이가 그 사람도 소유자도 아니거나 그 값을 모르면 비운다. 남이 세운 카드로 깬 턴은 이 스위치와 상관없이 답한 이가 그러면 비운다(`wake_cause::lease_cause`). 카드의 승인·선택을 누가 했는지는 카드의 답 칸이 그대로 말한다.
/// 임대의 시킨 사람은 부름·위임장 판정의 근거라 등급은 카드다. 쓰기 역할에 `principal_shadow::SHADOW_PRIVILEGES` 가 없으면 켜도
/// 지금 값 그대로다. 끄면 다음 임대부터 원복된다. 주체는 임대를 받는 에이전트다.
pub const PRINCIPAL_ASK: Switch = Switch {
    key: "HARKROOM_PRINCIPAL_ASK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 시킨 사람 잇기(다시 깬 턴) — `on` 이면 예약 줄·목적 다시 알림·넘긴 일의 결말과 소식으로 깬 턴의 임대에, 처음 그 일을 시킨 사람을
/// 적는다(`principal_shadow::effective`). 남이 쓴 줄이거나, 시킨 사람이 다른 일이 섞였거나, 그 값을 모르면 비운다. 등급이 카드인 까닭·권한·끄기는
/// [`PRINCIPAL_ASK`] 와 같다. 자동 진행 줄은 켠 사람의 값이 줄에 이미 적혀 있어 이 스위치와 무관하다. 주체는 임대를 받는 에이전트다.
pub const PRINCIPAL_WAKE: Switch = Switch {
    key: "HARKROOM_PRINCIPAL_WAKE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 이 길로 읽는 스위치 전부. 줄을 더할 때는 여기에도 넣는다 — 빠진 줄은 [`read`] 가 env 없이 기본값으로 답한다.
pub const REGISTRY: &[Switch] = &[
    WAIT_BASIS,
    PROGRESS_SCOPE,
    WORKDIR_PROGRESS,
    CRED_NO_BUSY,
    NO_PROGRESS_WAKE,
    DELEGATION_THREAD,
    ASK_STEP_WAKE,
    REPORT_ACK,
    WORK_COST,
    LEASE_HANDOVER,
    PRINCIPAL_ASK,
    PRINCIPAL_WAKE,
    QUOTA_WAIT,
    STALL_LADDER,
    WAKE_LOOP_LADDER,
    STALL_REDIRECT,
    PLAN_HOLD_MARKS,
    WAKE_REDELIVER,
    TIER_WAIT_QUIET,
    QUOTA_WAIT_LINE_ONLY,
    QUOTA_WAIT_BACKOFF,
    CLAIM_BASIS,
    CANCEL_DOWN,
    CANCEL_DOWN_CAUSE_WAKES,
    DELEGATION_QUEUE,
    NO_AGENT_REPLY_WAKE,
    NO_AGENT_DM_WAKE,
    LIGHT_WORK,
    DELEGATION_CLOSE_BY_ID,
    OWNER_MEMORY,
    JUDGE,
    PRINCIPAL_READ,
    TURN_PRINCIPAL,
    GRANT_PRINCIPAL,
    DECIDE_STAGE,
    OWNER_ASK,
    RELAY_OTHERS,
    KEY_DEVICES,
    COMMAND_LOOK,
    REPORT_LEDGER,
    PR_LINK,
    REPORT_FIELDS,
    PR_USABLE,
    DELEGATION_STUCK,
    STALLED_WORK,
    STUCK_CARD,
    END_NOTE,
    QUIET_LINE,
    THREAD_PROGRESS,
    FAILURE_REPEAT,
    SETTING_CHANGE,
    RUN_PICK,
    DEVICE_PICK,
    EXTERNAL_AGENTS,
];

/// `on` 이면 턴이 돌 기기를 부름에 적은 기기 → 스레드의 기기 → 에이전트의 기본 기기 → 먼저 잡는 기기로 고른다(`device_pick`).
/// `shadow` 는 판정만 하고 측정 줄을 남긴다. **`HARKROOM_RUN_DEVICE` 가 켜져 있고 새 표 둘의 권한이 있을 때만 돈다.**
/// 도는 기기가 바뀌므로 등급은 카드다. 주체는 불린 에이전트다.
pub const DEVICE_PICK: Switch = Switch {
    key: "HARKROOM_DEVICE_PICK",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 턴이 쓸 연결을 에이전트의 다음 턴 지정 → 사람이 정한 선호 종류 → 쓰는 차례(같은 단계면 구독 먼저)로 고른다(`run_pick`).
/// **`HARKROOM_CRED_TIER` 가 `on` 이고 새 표 둘의 권한이 있을 때만 돈다.** 에이전트가 허용된 유료 키를 스스로 고를 수 있게 되므로 등급은 카드다.
/// 주체는 턴을 도는 에이전트다.
pub const RUN_PICK: Switch = Switch {
    key: "HARKROOM_RUN_PICK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 사람이 지정한 에이전트가 하크룸 설정을 바꾸는 판정이 열린다(`setting_judge`). 권한을 넓히는 스위치라 등급은 카드다.
pub const SETTING_CHANGE: Switch = Switch {
    key: "HARKROOM_SETTING_CHANGE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 같은 원인의 실패가 되풀이되면 자동화가 에이전트를 부르는 장치. `off` 면 그 시작 조건을 새로 저장하지 못한다(`automation_failure`).
/// `shadow` 는 세기만([`super::failure_repeat`]), `on` 은 부르기까지다([`super::failure_call`]). 에이전트를 저절로 부르게 되므로 등급은 카드다.
pub const FAILURE_REPEAT: Switch = Switch {
    key: "HARKROOM_FAILURE_REPEAT",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 처음 요청한 스레드에서 다른 스레드의 도는 턴과 기다리는 것을 읽는 길(`GET /threads/{rootId}/progress`·목록용 `GET /channels/{channelId}/progress`)이 답한다(`thread_progress`).
/// 다른 채널의 일을 보이는 길이라 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const THREAD_PROGRESS: Switch = Switch {
    key: "HARKROOM_THREAD_PROGRESS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 머지된 PR 이 도는 서버나 공개된 최신 릴리스에 들었는지 적는다(`pr_usable`). 적기만 하므로 깨움·글은 그대로다. 오퍼레이터가 GitHub 을
/// 더 읽게 되므로 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const PR_USABLE: Switch = Switch {
    key: "HARKROOM_PR_USABLE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 맡긴 일이 막혔나·오래 걸리나·기다리나와 막힌 자리마다의 시계를 적는다(`delegation_stuck`). 적기만 하므로 깨움·카드·글은 그대로다. 켠 뒤
/// 카드가 몇 장 설지 재는 것이 목적이라 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const DELEGATION_STUCK: Switch = Switch {
    key: "HARKROOM_DELEGATION_STUCK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 안 끝난 일(작업과 계획 단계) 가운데 다음에 움직일 것이 없는 것을 적는다(`stalled_work`). 적기만 하므로 깨움·카드·화면은 그대로다. 켠 뒤
/// 하루 몇 건인지 재는 것이 목적이라 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const STALLED_WORK: Switch = Switch {
    key: "HARKROOM_STALLED_WORK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 맡긴 일이 30분 막혔을 때 서버가 요청한 사람에게 카드를 세운다(`stuck_card`). 사람에게 알림이 가므로 등급은 카드다.
pub const STUCK_CARD: Switch = Switch {
    key: "HARKROOM_STUCK_CARD",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 넘긴 에이전트가 10분 안에 알리지 않은 끝 소식을 서버가 그 에이전트를 한 번 깨우고, 그래도 알리지 않으면 처음 요청한
/// 스레드에 쓴다(`report_post`). 깨우기는 [`REPORT_FIELDS`] 도 켜져야 한다. `shadow` 는 쓸 글을 세기만 하고 깨우지 않는다.
/// 사람에게 알림이 가므로 등급은 카드다.
pub const END_NOTE: Switch = Switch {
    key: "HARKROOM_END_NOTE",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 도는 일이 있는데 처음 요청한 스레드가 30분 넘게 조용할 때 지금 하는 일을 한 줄 쓴다(`report_post`). 알림은 없지만 사람이 읽는
/// 스레드에 글이 늘므로 등급은 카드다.
pub const QUIET_LINE: Switch = Switch {
    key: "HARKROOM_QUIET_LINE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 push 를 받은 위임에 잇고, 그 PR 의 CI 실패·머지·닫힘을 위임이 닫힌 뒤에도 적는다(`pr_link`). 적기만 하므로 깨움·글·허락은 그대로다.
/// 오퍼레이터가 GitHub 을 더 읽게 되므로 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const PR_LINK: Switch = Switch {
    key: "HARKROOM_PR_LINK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 완료 보고가 「확인하지 못한 것」·「원인과 과정」·소식 번호 칸을 받아 적고, 넘긴 에이전트에게 아직 안 알린 소식을 건넨다(`report_fields`·`untold_news`).
/// 깨움·글은 그대로지만 모든 에이전트의 도구 목록과 프롬프트가 바뀌므로 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const REPORT_FIELDS: Switch = Switch {
    key: "HARKROOM_REPORT_FIELDS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 위임마다 처음 요청한 스레드·요청한 사람과 보고할 소식을 적는다(`report_ledger`). 적기만 하므로 깨움·보고처·글은 그대로다. 켠 뒤 비율을
/// 재는 것이 목적이라 시험으로 저절로 켜지 않는다 — 등급은 카드다.
pub const REPORT_LEDGER: Switch = Switch {
    key: "HARKROOM_REPORT_LEDGER",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 오퍼레이터에 되돌리기 어려운 명령의 표를 주고, 그 표로 판정한 답을 받아 적는다(`command_look`). 적기만 하므로 명령의 허락·거절·카드는
/// 그대로다. 지우는 데이터가 없고 끄면 10분 안에 기록이 멈춘다. 오퍼레이터가 받은 표를 그 기기의 에이전트 모두가 같이 써서 계정마다
/// 가를 수 없으므로(시험 범위를 못 읽는다) 등급은 카드다.
pub const COMMAND_LOOK: Switch = Switch {
    key: "HARKROOM_COMMAND_LOOK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 소유자 아닌 사람이 시킨 턴이 소유자의 비밀을 읽거나 외부 API 를 부를 때 소유자의 확인을 받는다(`owner_ask`).
/// 시킨 사람을 모르는 턴은 막는다(소유자의 자동화만 그대로다). 함께 켜야 하는 다른 스위치([`PRINCIPAL_ASK`]·[`PRINCIPAL_WAKE`])가 있어
/// 등급은 카드다. 주체는 비밀·연결을 쓰는 에이전트다.
pub const OWNER_ASK: Switch = Switch {
    key: "HARKROOM_OWNER_ASK",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 소유자 아닌 사람이 시킨 턴은 에이전트 기억을 싣지도 읽지도 쓰지도 않고, 밤 정리는 소유자 쪽 글만 본다(`owner_memory`).
/// 시킨 사람을 모르는 턴은 소유자 쪽만 쓴 스레드가 아니면 같게 막는다. 좁히기만 하고 지우는 데이터가 없으며 끄면 그대로 원복된다. 함께 켜야 하는 다른 스위치가 있어
/// 등급은 카드다. 주체는 기억을 가진 에이전트다.
pub const OWNER_MEMORY: Switch = Switch {
    key: "HARKROOM_OWNER_MEMORY",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 소유자 아닌 사람이 시킨 턴(시킨 사람을 모르는 턴 포함)의 API 키 줄은 오퍼레이터의 모델 중계로만 간다(`relay_others`).
/// `all` 이면 소유자가 시킨 턴까지 모든 턴의 API 키 줄이 중계로만 간다. `refuse` 이면 소유자가 시키지 않은 턴에 키 줄을 내주지 않는다(구독 줄은 그대로다).
/// 세 값 모두 그 턴이 실패할 수 있으므로 등급은 카드다. 주체는 에이전트다.
pub const RELAY_OTHERS: Switch = Switch {
    key: "HARKROOM_RELAY_OTHERS",
    values: &["off", "refuse", "on", "all"],
    default: "off",
    grade: Grade::Card,
};

/// API 키 줄을 사람이 고른 기기에서만 쓴다(`exec_line_device`). `shadow` 이면 막았을 것만 적고 그대로 두며, `on` 이면 고르기·꺼내기에서
/// 막는다. 고르지 않은 기기의 턴이 멈출 수 있으므로 등급은 카드다. 서버 전체에 하나로 읽는다.
pub const KEY_DEVICES: Switch = Switch {
    key: "HARKROOM_KEY_DEVICES",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 실행 판정기 입구(`judge`). `shadow` 이면 명령 승인을 찾는 길이 답한 뒤 새 판정을 옆에서 내고 다른 수와 걸린 시간만 적는다
/// (`judge_shadow`) — 답은 그대로다. `on` 이면 그 기록에 더해 새 판정이 연 승인만 쓰고(닫으면 쓰지 않는다), 명령 승인 카드가 어떤 줄이든 받고 이번 실행·7일 단추를 두며, 파일의
/// 코드를 실행하는 명령의 앞부분 꼴은 도구 카드로도 청하지 못한다(`approval_line`). 권한을 넓힐 수 있어 등급은 카드다.
/// 주체는 턴을 도는 에이전트다.
pub const JUDGE: Switch = Switch {
    key: "HARKROOM_JUDGE",
    values: &["off", "shadow", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 소유자 아닌 사람이 시킨 턴의 MCP 읽기가 그 사람에게도 보이는 채널로 좁아지고, 첨부 미리보기 토큰은 내주지 않는다
/// (`principal_read`). 시킨 사람을 모르는 턴은 소유자 쪽만 쓴 스레드에서만 그대로 두고 수를 세며, 아니면 거절한다. 좁히기만 하고 지우는 데이터가 없으며 끄면 그대로 원복된다.
/// 함께 켜야 하는 다른 스위치가 있어 등급은 카드다. 주체는 읽는 에이전트다.
pub const PRINCIPAL_READ: Switch = Switch {
    key: "HARKROOM_PRINCIPAL_READ",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 턴 맥락(사람 말·장부·요지판·메모·인계 칸·최근 창·작업 사실)을 시킨 사람별로 가르고, 소유자 아닌 사람이 시킨 턴이 소유자 쪽
/// 것을 덮지 못한다(`turn_principal`). 시킨 사람을 모르는 턴은 읽기는 그대로, 쓰기는 따로 둔다. 끄면 예전 표·예전 글자로 돌아간다.
/// 함께 켜야 하는 다른 스위치가 있어 등급은 카드다. 주체는 턴을 도는 에이전트다.
pub const TURN_PRINCIPAL: Switch = Switch {
    key: "HARKROOM_TURN_PRINCIPAL",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 7일 도구 허가와 7일 머지 허가가 그 일을 시킨 사람의 턴에만 통한다(`grant_key`). 시킨 사람을 모르는 턴과, 시킨 사람이 적히지 않은 허가는
/// 서로 맞지 않는다 — 켜기 전에 있던 허가를 먼저 옮겨 적지 않으면 전부 다시 묻는다. 지우는 데이터가 없고 끄면 그대로 원복된다. 기본 키와 권한을 확인하기 전(기동 로그 `grant key not ready`)에는 7일 허가를 새로 주지도 않고 이미 준 것도 통하지 않는다. 이관이 앞서야 해서 등급은 카드다.
/// 주체는 허가를 받은 에이전트다.
pub const GRANT_PRINCIPAL: Switch = Switch {
    key: "HARKROOM_GRANT_PRINCIPAL",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// `on` 이면 승인 카드를 소유자와 그 일을 시킨 사람만 정하고, 시킨 사람은 허용된 단계만큼만 정한다(`decide_stage`): 2단계는 이번 한 번,
/// 3단계는 7일까지. 소유자가 아닌 사람이 이미 준 허가도 같은 규칙으로 다시 본다. 좁히기만 하고 지우는 데이터가 없으며 끄면 그대로 원복된다.
/// 권한을 확인하기 전(기동 로그 `decide stage not ready`)에는 소유자만 정한다.
/// 허용 줄이 없는 에이전트에서는 소유자만 정하게 되므로 등급은 카드다. 주체는 카드를 세운 에이전트다.
pub const DECIDE_STAGE: Switch = Switch {
    key: "HARKROOM_DECIDE_STAGE",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// V8 덧붙임 — 닫기를 찍힌 위임 id 로(`delegation_shadow::plan_close`). `on` 이면 에이전트의 글이 의무를 닫는 두 자리(결과 글 ·
/// 닫는 조건이 `reply` 인 의무의 첫 답글)에서, 이 턴을 깨운 글에 찍힌 위임이 작성자가 담당인 **열린 의무 하나**를 주면 그 의무만 닫는다.
/// 찍힌 값이 없거나 믿을 수 없으면 옛 고르기 그대로다. 닫히는 것은 옛 길이 닫던 의무이거나 그 턴이 실제로 받은 의무 하나뿐이라
/// 권한·비밀·머지 범위를 넓히지 않고 지우는 데이터가 없으며, 끄면 다음 글부터 옛 고르기로 돌아간다(열려 남은 의무는 위임자가 닫는다).
/// 찍힌 값을 읽는 권한은 [`DELEGATION_THREAD`] 의 것을 같이 쓴다 — 그 권한이 확인되지 않았으면 켜도 돌지 않는다. 주체는 글 작성자(담당)다.
pub const DELEGATION_CLOSE_BY_ID: Switch = Switch {
    key: "HARKROOM_DELEGATION_CLOSE_BY_ID",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Auto,
};

/// 외부 실행 에이전트([`super::external_agent`]) — `on` 이면 바깥 서비스가 돌리는 에이전트의 입구와 전달이 열린다. 지금은 읽는 곳이
/// 없어 켜도 달라지는 것이 없다. 켜면 글이 바깥으로 나가므로 등급은 카드다. 기본 막음은 이 스위치와 상관없이 선다.
pub const EXTERNAL_AGENTS: Switch = Switch {
    key: "HARKROOM_EXTERNAL_AGENTS",
    values: &["off", "on"],
    default: "off",
    grade: Grade::Card,
};

/// 키로 등록부 줄을 찾는다.
pub fn find(key: &str) -> Option<&'static Switch> {
    REGISTRY.iter().find(|s| s.key == key)
}

/// 글자 → 그 스위치의 값(순수). 앞뒤 공백·대소문자는 가리지 않는다. 없거나 받는 값이 아니면 기본값이다.
pub fn resolve(sw: &Switch, raw: Option<&str>) -> &'static str {
    let Some(raw) = raw else { return sw.default };
    let raw = raw.trim();
    sw.values
        .iter()
        .copied()
        .find(|v| v.eq_ignore_ascii_case(raw))
        .unwrap_or(sw.default)
}

/// 등록부 차례대로 env 에서 읽은 값(프로세스에 한 번).
fn from_env() -> &'static [&'static str] {
    static VALUES: OnceLock<Vec<&'static str>> = OnceLock::new();
    VALUES.get_or_init(|| {
        REGISTRY
            .iter()
            .map(|s| resolve(s, std::env::var(s.key).ok().as_deref()))
            .collect()
    })
}

/// 받는 값 가운데 그 글자와 같은 것(순수). 앞뒤 공백·대소문자는 가리지 않는다. 받는 값이 아니면 없음 — 기본값으로 메우지 않는다.
pub fn accept(sw: &Switch, raw: &str) -> Option<&'static str> {
    let raw = raw.trim();
    sw.values
        .iter()
        .copied()
        .find(|v| v.eq_ignore_ascii_case(raw))
}

/// 출처 둘에서 유효한 값을 고른다(순수) — 표의 글자가 받는 값이면 그것, 아니면 env(없거나 모르는 글자면 기본값).
pub fn effective(sw: &Switch, table: Option<&str>, env: Option<&str>) -> &'static str {
    table
        .and_then(|t| accept(sw, t))
        .unwrap_or_else(|| resolve(sw, env))
}

/// 표가 바뀌었다는 알림 채널 — `switch_value` 의 트리거가 줄이 들어가거나 바뀌거나 지워질 때 키를 실어 보낸다.
/// 듣는 쪽은 payload 를 믿지 않고 표를 통째로 다시 읽는다([`reload`]).
pub const SWITCH_CHANNEL: &str = "harkroom_switch";
/// 알림이 없어도 이 간격으로 다시 읽는다(알림을 놓쳤거나 듣는 연결이 끊겼을 때의 상한).
pub const REFRESH_EVERY: Duration = Duration::from_secs(30);
/// 사본을 읽는 데 필요한 권한(읽기 역할). 쓰는 길은 시험 장치([`super::switch_trial`])뿐이다.
pub const SWITCH_READ_PRIVILEGES: &[(&str, &str)] = &[("switch_value", "SELECT")];
/// 사본이 읽는 줄 — 전체 범위와 시험 범위. 전체 줄은 등록부 크기를, 시험 줄은 열린 시험 수(스위치마다 하나)를 넘을 일이 없지만
/// 상한을 둔다.
const LOAD_SQL: &str = "select key, scope, value from switch_value order by key, scope limit 2000";
/// 예행 줄까지 한 문장으로 읽는다 — 전체 값과 예행이 같은 순간의 것이어야 한다. 지워진 계정과 끝난 줄은 싣지 않는다.
const LOAD_WITH_CANARY_SQL: &str = "(select key, scope, value, null::int8 from switch_value order by key, scope limit 2000) \
     union all \
     (select c.key, 'canary:' || c.account_id::text, c.value, (extract(epoch from c.expires_at) * 1000)::int8 \
        from switch_canary c join account a on a.id = c.account_id and a.deleted_at is null \
       where c.expires_at > now() order by c.key, c.account_id limit 2000)";
/// 예행 줄의 범위 글자 앞머리([`LOAD_WITH_CANARY_SQL`] 이 붙인다).
const CANARY_SCOPE_PREFIX: &str = "canary:";
/// 예행 줄을 읽는 권한(읽기 역할). 없으면 예행 없이 전처럼 읽는다.
pub const CANARY_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("switch_canary", "SELECT"),
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
];
/// 마지막 읽기가 예행 줄까지 읽었는가.
static CANARY_READ: AtomicBool = AtomicBool::new(false);

/// 예행 줄을 읽고 있는가 — 카드 장치가 준비됐는지의 한 조건이다.
pub fn canary_read() -> bool {
    CANARY_READ.load(Ordering::Acquire)
}
/// 시험 범위 줄의 `scope` 앞머리 — 뒤는 계정 id(소문자 uuid)다.
pub const ACCOUNT_SCOPE_PREFIX: &str = "account:";

/// 한 계정의 시험 범위 글자(순수) — 계정 id 는 소문자로 맞춘다.
pub fn account_scope(account_id: &str) -> String {
    format!(
        "{ACCOUNT_SCOPE_PREFIX}{}",
        account_id.trim().to_ascii_lowercase()
    )
}

/// 표의 사본 — 등록부에 있는 키이고 받는 값인 줄만 쥔다(키·값 모두 등록부의 글자다).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TableCopy {
    /// 전체 범위 줄.
    pub all: HashMap<&'static str, &'static str>,
    /// 시험 범위 줄 — (키, 계정 id 소문자) → 값.
    pub scoped: HashMap<(&'static str, String), &'static str>,
    /// 예행 줄 — (키, 계정 id 소문자) → (값, 끝나는 시각 유닉스 ms).
    pub canary: HashMap<(&'static str, String), (&'static str, i64)>,
    /// 표를 한 번이라도 읽었는가.
    pub loaded: bool,
}

fn copy() -> &'static RwLock<Arc<TableCopy>> {
    static COPY: OnceLock<RwLock<Arc<TableCopy>>> = OnceLock::new();
    COPY.get_or_init(RwLock::default)
}

fn snapshot() -> Arc<TableCopy> {
    copy().read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// 스위치 표에 쓰는 길이 모두 먼저 잡는 잠금(트랜잭션이 끝나면 풀린다).
pub async fn lock_writes(conn: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtext('harkroom_switch'), 0)")
        .execute(conn)
        .await?;
    Ok(())
}

/// 표에서 읽은 줄들(키·범위·값) → 사본(순수). 등록부에 없는 키, 받는 값이 아닌 글자, 모르는 범위는 버린다.
pub fn accepted_copy(rows: &[(String, String, String)]) -> TableCopy {
    let mut out = TableCopy::default();
    for (k, scope, v) in rows {
        let Some(sw) = find(k) else { continue };
        let Some(val) = accept(sw, v) else { continue };
        if scope == "all" {
            out.all.insert(sw.key, val);
        } else if let Some(acc) = scope.strip_prefix(ACCOUNT_SCOPE_PREFIX)
            && super::channels::is_uuid(acc)
        {
            out.scoped.insert((sw.key, acc.to_ascii_lowercase()), val);
        }
    }
    out
}

/// 표에서 읽은 줄들 → 사본에 실을 것(순수). 등록부에 없는 키와 받는 값이 아닌 글자는 버린다.
pub fn accepted_rows(rows: &[(String, String)]) -> HashMap<&'static str, &'static str> {
    rows.iter()
        .filter_map(|(k, v)| {
            let sw = find(k)?;
            Some((sw.key, accept(sw, v)?))
        })
        .collect()
}

type WideRow = (String, String, String, Option<i64>);

/// 전체·시험 범위·예행 줄이 섞인 답 → 사본(순수).
pub fn accepted_wide(rows: Vec<WideRow>) -> TableCopy {
    let (canary, plain): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.3.is_some());
    let plain: Vec<_> = plain.into_iter().map(|r| (r.0, r.1, r.2)).collect();
    let mut out = accepted_copy(&plain);
    for (k, scope, v, until) in canary {
        let Some(sw) = find(&k) else { continue };
        if let Some(val) = accept(sw, &v)
            && let Some(acc) = scope.strip_prefix(CANARY_SCOPE_PREFIX)
            && let Some(until) = until
        {
            out.canary
                .insert((sw.key, acc.to_ascii_lowercase()), (val, until));
        }
    }
    out
}

/// 카드 장치가 켜져 있으면 예행 줄까지, 아니면 예전 문장 그대로. 새 표만 못 읽으면 예전 문장으로 물러난다 —
/// 새 표의 권한 때문에 이미 켜 둔 스위치가 env 로 돌아가면 안 된다.
async fn load(pool: &PgPool) -> Result<(TableCopy, bool), sqlx::Error> {
    if super::switch_card::device_on() {
        match sqlx::query_as::<_, WideRow>(LOAD_WITH_CANARY_SQL)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => return Ok((accepted_wide(rows), true)),
            // 권한이 없거나 표·칸이 없을 때만 물러난다. 그 밖의 실패는 쥔 사본을 그대로 둔다.
            Err(e)
                if matches!(
                    e.as_database_error().and_then(|d| d.code()).as_deref(),
                    Some("42501" | "42P01" | "42703")
                ) =>
            {
                if canary_read() {
                    eprintln!("front: switch canary off ({})", crate::db_trace::kind(&e));
                }
            }
            Err(e) => return Err(e),
        }
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(LOAD_SQL).fetch_all(pool).await?;
    Ok((accepted_copy(&rows), false))
}

/// 표를 다시 읽어 사본을 갈아 끼운다. 실패하면 쥐고 있던 사본을 그대로 둔다. 돌려주는 값은 사본에 실린 **전체 범위** 줄 수다.
pub async fn reload(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let (mut next, canary) = load(pool).await?;
    next.loaded = true;
    let n = next.all.len();
    *copy().write().unwrap_or_else(|p| p.into_inner()) = Arc::new(next);
    CANARY_READ.store(canary, Ordering::Release);
    Ok(n)
}

/// 기동 때 한 번 읽고, 그 뒤 [`REFRESH_EVERY`] 마다 다시 읽는다. 표가 없거나 읽을 권한이 없으면 한 줄 알리고 env 만으로 돈다 —
/// 뒤에 표·권한이 생기면 다음 회차에 저절로 붙는다(기동을 막지 않는다).
pub async fn spawn_refresh(pool: PgPool) {
    let mut ok = match reload(&pool).await {
        Ok(n) => {
            eprintln!("front: switch table on ({n} rows)");
            true
        }
        Err(e) => {
            eprintln!(
                "front: switch table off — env only ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    };
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(REFRESH_EVERY).await;
            let now = reload(&pool).await.is_ok();
            if now != ok {
                eprintln!(
                    "front: switch table {}",
                    if now {
                        "on"
                    } else {
                        "read failed — keeping the last copy"
                    }
                );
                ok = now;
            }
        }
    });
}

/// 지금 유효한 값 — 표의 사본 → env → 기본값. 등록부에 없는 줄은 기본값이다.
pub fn read(sw: &Switch) -> &'static str {
    view(None).traced(sw).value
}

fn env_of(sw: &Switch) -> Option<&'static str> {
    let i = REGISTRY.iter().position(|s| s.key == sw.key)?;
    Some(from_env()[i])
}

/// 전체 값과 온 곳 — DB 에서 방금 읽은 전체 줄의 글자로 고른다. 카드를 세우고 누를 때 쓴다.
pub fn all_value(sw: &Switch, table: Option<&str>) -> (&'static str, super::switch_order::Source) {
    use super::switch_order::Source;
    if let Some(v) = table.and_then(|t| accept(sw, t)) {
        return (v, Source::Table);
    }
    let env = std::env::var(sw.key).ok();
    match env.as_deref().and_then(|v| accept(sw, v)) {
        Some(v) if sw.grade != Grade::CardOnly => (v, Source::Env),
        _ => (sw.default, Source::Default),
    }
}

/// 한 계정이 한 순간에 보는 스위치들 — 사본을 한 번 잡아 여러 스위치를 그 사본으로만 답한다.
#[derive(Debug, Clone)]
pub struct View {
    copy: Arc<TableCopy>,
    account: Option<String>,
    now_ms: i64,
    trial_on: bool,
    card_on: bool,
}

/// 지금 사본으로 그 계정의 [`View`] 를 잡는다. 계정은 [`read_traced`] 와 같이 서버가 아는 주체에서만 준다.
pub fn view(account_id: Option<&str>) -> View {
    View {
        copy: snapshot(),
        account: account_id.map(|a| a.trim().to_ascii_lowercase()),
        now_ms: super::msg_post::now_ms(),
        trial_on: super::switch_trial::device().on,
        card_on: super::switch_card::device_on(),
    }
}

impl View {
    pub fn read(&self, sw: &Switch) -> &'static str {
        self.traced(sw).value
    }

    pub fn traced(&self, sw: &Switch) -> Traced {
        self.pick(sw, super::switch_order::row_of, env_of)
    }

    /// 몸통 — 순서 표와 env 를 받아 시험이 제 것을 준다.
    fn pick(
        &self,
        sw: &Switch,
        row_of: fn(&str) -> Option<&'static super::switch_order::Row>,
        env_of: fn(&Switch) -> Option<&'static str>,
    ) -> Traced {
        let plain = |value| Traced {
            value,
            trial: false,
        };
        let only = sw.grade == Grade::CardOnly;
        if !only
            && let Some(value) = scoped_in(&self.copy, sw, self.account.as_deref(), self.trial_on)
        {
            return Traced { value, trial: true };
        }
        let env = if only { None } else { env_of(sw) };
        if !only && env.is_none() {
            // 등록부에 없는 줄.
            return plain(sw.default);
        }
        let all = self.copy.all.get(sw.key).copied();
        let all = all.or(env).unwrap_or(sw.default);
        let value = self.canary(sw, all).unwrap_or(all);
        if !only {
            return plain(value);
        }
        let Some(row) = row_of(sw.key) else {
            return plain(sw.default);
        };
        let unknown = row.when_unknown.unwrap_or(sw.default);
        let stands = value == sw.default
            || row.needs.iter().all(|(need, values)| {
                find(need).is_some_and(|n| values.contains(&self.pick(n, row_of, env_of).value))
            });
        plain(if self.copy.loaded && stands {
            value
        } else {
            unknown
        })
    }

    /// 이 계정의 살아 있는 예행 값. 전체 값보다 약하면 없는 것으로 본다.
    fn canary(&self, sw: &Switch, all: &str) -> Option<&'static str> {
        if !self.card_on {
            return None;
        }
        let key = (sw.key, self.account.clone()?);
        let (value, until) = self.copy.canary.get(&key).copied()?;
        (until > self.now_ms && !super::switch_order::weaker(sw.key, value, all)).then_some(value)
    }
}

/// 읽은 값과 그 출처.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traced {
    pub value: &'static str,
    /// 시험 범위 줄에서 온 값인가 — 참이면 그 값은 시험 중인 계정에게만 적용된 것이다.
    pub trial: bool,
}

/// 사본에서 그 계정의 시험 범위 값(순수). 시험 장치가 꺼져 있으면 시험 범위 줄은 없는 것으로 읽는다 —
/// 줄을 걷는 판정 루프는 장치가 켜져 있을 때만 돌아서, 꺼진 뒤 남은 줄이 값을 바꾸면 안 된다.
pub fn scoped_in(
    copy: &TableCopy,
    sw: &Switch,
    account_id: Option<&str>,
    device_on: bool,
) -> Option<&'static str> {
    if !device_on {
        return None;
    }
    let key = find(sw.key)?.key;
    let acc = account_id?.trim().to_ascii_lowercase();
    copy.scoped.get(&(key, acc)).copied()
}

/// 그 계정이 한 일에 유효한 값과 출처 — 그 계정의 시험 범위 줄 → 예행 줄 → 전체([`read`]). 계정을 모르면 [`read`] 와 같다.
/// **`account_id` 는 서버가 아는 주체(인증된 계정·임대의 에이전트)에서만 준다** — 요청 인자나 본문에서 꺼낸 id 를 주지 않는다.
pub fn read_traced(sw: &Switch, account_id: Option<&str>) -> Traced {
    view(account_id).traced(sw)
}

/// [`read_traced`] 의 값만. 시험 범위 줄은 시험이 열린 동안만 있으므로, 시험이 없으면 어느 계정에게나 [`read`] 와 같은 답이다.
pub fn read_for(sw: &Switch, account_id: Option<&str>) -> &'static str {
    read_traced(sw, account_id).value
}

/// 기동 때 한 번 읽어 둔다(`routes::router`).
pub fn force_all() {
    from_env();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_rows_are_well_formed() {
        for (i, s) in REGISTRY.iter().enumerate() {
            assert!(s.key.starts_with("HARKROOM_"), "{}", s.key);
            assert!(s.values.contains(&s.default), "{} default", s.key);
            for v in s.values {
                assert_eq!(*v, v.trim().to_ascii_lowercase(), "{} value {v}", s.key);
            }
            assert!(
                REGISTRY[..i].iter().all(|p| p.key != s.key),
                "{} twice",
                s.key
            );
        }
    }

    #[test]
    fn the_three_moved_switches_keep_their_names_and_defaults() {
        assert_eq!(WAIT_BASIS.key, "HARKROOM_WAIT_BASIS");
        assert_eq!(WAIT_BASIS.default, "off");
        assert_eq!(PROGRESS_SCOPE.key, "HARKROOM_PROGRESS_SCOPE");
        assert_eq!(PROGRESS_SCOPE.default, "thread");
        assert_eq!(WORKDIR_PROGRESS.key, "HARKROOM_WORKDIR_PROGRESS");
        assert_eq!(WORKDIR_PROGRESS.default, "off");
        assert_eq!(CRED_NO_BUSY.key, "HARKROOM_CRED_NO_BUSY");
        assert_eq!(CRED_NO_BUSY.default, "off");
        assert_eq!(CRED_NO_BUSY.grade, Grade::Card);
        assert_eq!(REPORT_ACK.grade, Grade::Card);
        assert_eq!(REGISTRY.len(), 54);
        assert_eq!(EXTERNAL_AGENTS.key, "HARKROOM_EXTERNAL_AGENTS");
        assert_eq!(EXTERNAL_AGENTS.default, "off");
        assert_eq!(EXTERNAL_AGENTS.grade, Grade::Card);
        assert_eq!(SETTING_CHANGE.key, "HARKROOM_SETTING_CHANGE");
        assert_eq!(SETTING_CHANGE.default, "off");
        assert_eq!(SETTING_CHANGE.grade, Grade::Card);
        assert_eq!(FAILURE_REPEAT.key, "HARKROOM_FAILURE_REPEAT");
        assert_eq!(FAILURE_REPEAT.default, "off");
        assert_eq!(FAILURE_REPEAT.grade, Grade::Card);
        assert_eq!(THREAD_PROGRESS.key, "HARKROOM_THREAD_PROGRESS");
        assert_eq!(THREAD_PROGRESS.default, "off");
        assert_eq!(THREAD_PROGRESS.grade, Grade::Card);
        assert_eq!(PR_USABLE.key, "HARKROOM_PR_USABLE");
        assert_eq!(PR_USABLE.default, "off");
        assert_eq!(PR_USABLE.grade, Grade::Card);
        assert_eq!(DELEGATION_STUCK.key, "HARKROOM_DELEGATION_STUCK");
        assert_eq!(DELEGATION_STUCK.default, "off");
        assert_eq!(DELEGATION_STUCK.grade, Grade::Card);
        assert_eq!(STALLED_WORK.key, "HARKROOM_STALLED_WORK");
        assert_eq!(STALLED_WORK.default, "off");
        assert_eq!(STALLED_WORK.grade, Grade::Card);
        assert_eq!(STUCK_CARD.key, "HARKROOM_STUCK_CARD");
        assert_eq!(STUCK_CARD.default, "off");
        assert_eq!(STUCK_CARD.grade, Grade::Card);
        assert_eq!(END_NOTE.key, "HARKROOM_END_NOTE");
        assert_eq!(END_NOTE.default, "off");
        assert_eq!(END_NOTE.grade, Grade::Card);
        assert_eq!(RUN_PICK.key, "HARKROOM_RUN_PICK");
        assert_eq!(RUN_PICK.default, "off");
        assert_eq!(RUN_PICK.grade, Grade::Card);
        assert_eq!(DEVICE_PICK.key, "HARKROOM_DEVICE_PICK");
        assert_eq!(DEVICE_PICK.default, "off");
        assert_eq!(DEVICE_PICK.grade, Grade::Card);
        assert_eq!(QUIET_LINE.key, "HARKROOM_QUIET_LINE");
        assert_eq!(QUIET_LINE.default, "off");
        assert_eq!(QUIET_LINE.grade, Grade::Card);
        assert_eq!(PR_LINK.key, "HARKROOM_PR_LINK");
        assert_eq!(PR_LINK.default, "off");
        assert_eq!(PR_LINK.grade, Grade::Card);
        assert_eq!(REPORT_FIELDS.key, "HARKROOM_REPORT_FIELDS");
        assert_eq!(REPORT_FIELDS.default, "off");
        assert_eq!(REPORT_FIELDS.grade, Grade::Card);
        assert_eq!(REPORT_LEDGER.key, "HARKROOM_REPORT_LEDGER");
        assert_eq!(REPORT_LEDGER.default, "off");
        assert_eq!(REPORT_LEDGER.grade, Grade::Card);
        assert_eq!(COMMAND_LOOK.key, "HARKROOM_COMMAND_LOOK");
        assert_eq!(COMMAND_LOOK.default, "off");
        assert_eq!(COMMAND_LOOK.grade, Grade::Card);
        assert_eq!(DECIDE_STAGE.key, "HARKROOM_DECIDE_STAGE");
        assert_eq!(DECIDE_STAGE.default, "off");
        assert_eq!(DECIDE_STAGE.grade, Grade::Card);
        assert_eq!(PRINCIPAL_WAKE.key, "HARKROOM_PRINCIPAL_WAKE");
        assert_eq!(PRINCIPAL_WAKE.default, "off");
        assert_eq!(PRINCIPAL_WAKE.grade, Grade::Card);
        assert_eq!(GRANT_PRINCIPAL.key, "HARKROOM_GRANT_PRINCIPAL");
        assert_eq!(GRANT_PRINCIPAL.default, "off");
        assert_eq!(GRANT_PRINCIPAL.grade, Grade::Card);
        assert_eq!(JUDGE.key, "HARKROOM_JUDGE");
        assert_eq!(JUDGE.values, ["off", "shadow", "on"]);
        assert_eq!(JUDGE.default, "off");
        assert_eq!(JUDGE.grade, Grade::Card);
        assert_eq!(PRINCIPAL_ASK.key, "HARKROOM_PRINCIPAL_ASK");
        assert_eq!(PRINCIPAL_ASK.default, "off");
        assert_eq!(PRINCIPAL_ASK.grade, Grade::Card);
        assert_eq!(RELAY_OTHERS.key, "HARKROOM_RELAY_OTHERS");
        assert_eq!(RELAY_OTHERS.default, "off");
        assert_eq!(RELAY_OTHERS.grade, Grade::Card);
        assert_eq!(KEY_DEVICES.key, "HARKROOM_KEY_DEVICES");
        assert_eq!(KEY_DEVICES.values, ["off", "shadow", "on"]);
        assert_eq!(KEY_DEVICES.default, "off");
        assert_eq!(KEY_DEVICES.grade, Grade::Card);
        assert_eq!(OWNER_MEMORY.key, "HARKROOM_OWNER_MEMORY");
        assert_eq!(OWNER_MEMORY.default, "off");
        assert_eq!(OWNER_MEMORY.grade, Grade::Card);
        assert_eq!(OWNER_ASK.key, "HARKROOM_OWNER_ASK");
        assert_eq!(OWNER_ASK.default, "off");
        assert_eq!(OWNER_ASK.grade, Grade::Card);
        assert_eq!(
            DELEGATION_CLOSE_BY_ID.key,
            "HARKROOM_DELEGATION_CLOSE_BY_ID"
        );
        assert_eq!(DELEGATION_CLOSE_BY_ID.default, "off");
        assert_eq!(LIGHT_WORK.key, "HARKROOM_LIGHT_WORK");
        assert_eq!(LIGHT_WORK.default, "off");
        assert_eq!(LIGHT_WORK.grade, Grade::Auto);
        assert_eq!(
            CANCEL_DOWN_CAUSE_WAKES.key,
            "HARKROOM_CANCEL_DOWN_CAUSE_WAKES"
        );
        assert_eq!(CANCEL_DOWN_CAUSE_WAKES.default, "off");
        assert_eq!(CANCEL_DOWN_CAUSE_WAKES.grade, Grade::Auto);
        assert_eq!(NO_AGENT_DM_WAKE.key, "HARKROOM_NO_AGENT_DM_WAKE");
        assert_eq!(NO_AGENT_DM_WAKE.default, "off");
        assert_eq!(NO_AGENT_DM_WAKE.grade, Grade::Auto);
        assert_eq!(NO_AGENT_REPLY_WAKE.key, "HARKROOM_NO_AGENT_REPLY_WAKE");
        assert_eq!(NO_AGENT_REPLY_WAKE.default, "off");
        assert_eq!(NO_AGENT_REPLY_WAKE.grade, Grade::Auto);
        assert_eq!(TIER_WAIT_QUIET.key, "HARKROOM_TIER_WAIT_QUIET");
        assert_eq!(TIER_WAIT_QUIET.default, "off");
        assert_eq!(TIER_WAIT_QUIET.grade, Grade::Auto);
        assert_eq!(WAKE_LOOP_LADDER.key, "HARKROOM_WAKE_LOOP_LADDER");
        assert_eq!(WAKE_LOOP_LADDER.default, "off");
        assert_eq!(WAKE_LOOP_LADDER.grade, Grade::Auto);
        assert_eq!(STALL_REDIRECT.key, "HARKROOM_STALL_REDIRECT");
        assert_eq!(STALL_REDIRECT.default, "off");
        assert_eq!(STALL_REDIRECT.grade, Grade::Auto);
        assert_eq!(QUOTA_WAIT_LINE_ONLY.key, "HARKROOM_QUOTA_WAIT_LINE_ONLY");
        assert_eq!(QUOTA_WAIT_LINE_ONLY.default, "off");
        assert_eq!(QUOTA_WAIT_LINE_ONLY.grade, Grade::Auto);
        assert_eq!(QUOTA_WAIT_BACKOFF.key, "HARKROOM_QUOTA_WAIT_BACKOFF");
        assert_eq!(QUOTA_WAIT_BACKOFF.default, "off");
        assert_eq!(QUOTA_WAIT_BACKOFF.grade, Grade::Auto);
        assert_eq!(DELEGATION_QUEUE.key, "HARKROOM_DELEGATION_QUEUE");
        assert_eq!(DELEGATION_QUEUE.default, "off");
        assert_eq!(resolve(&DELEGATION_QUEUE, Some(" Shadow ")), "shadow");
        assert_eq!(resolve(&DELEGATION_QUEUE, Some("1")), "off");
        assert_eq!(QUOTA_WAIT.key, "HARKROOM_QUOTA_WAIT");
        assert_eq!(QUOTA_WAIT.default, "off");
        assert_eq!(QUOTA_WAIT.grade, Grade::Auto);
        assert_eq!(DELEGATION_THREAD.default, "off");
        assert_eq!(resolve(&DELEGATION_THREAD, Some(" Shadow ")), "shadow");
        assert_eq!(DELEGATION_THREAD.grade, Grade::Auto);
        assert_eq!(LEASE_HANDOVER.grade, Grade::Card);
        assert_eq!(ASK_STEP_WAKE.key, "HARKROOM_ASK_STEP_WAKE");
        assert_eq!(ASK_STEP_WAKE.default, "off");
    }

    /// N2 — `mark` 는 받는 값이지만 진전에 치는 값은 아니다.
    #[test]
    fn workdir_mark_is_a_value_that_does_not_count_as_progress() {
        use crate::core::workdir_note::{parse_mark, parse_switch};
        assert_eq!(resolve(&WORKDIR_PROGRESS, Some(" Mark ")), "mark");
        assert!(parse_mark(Some("mark")) && !parse_switch(Some("mark")));
        assert!(parse_mark(Some("on")) && parse_switch(Some("on")));
        assert!(!parse_mark(Some("off")) && !parse_switch(Some("off")));
        assert!(!parse_mark(None) && !parse_mark(Some("")) && !parse_mark(Some("1")));
    }

    /// 표 → env → 기본값. 표의 글자가 받는 값이 아니면 env 로 넘어간다.
    #[test]
    fn the_table_wins_over_env_only_with_a_known_value() {
        assert_eq!(effective(&WAIT_BASIS, Some("on"), Some("off")), "on");
        assert_eq!(effective(&WAIT_BASIS, Some("off"), Some("on")), "off");
        assert_eq!(effective(&WAIT_BASIS, Some(" ON "), None), "on");
        assert_eq!(effective(&WAIT_BASIS, None, Some("on")), "on");
        assert_eq!(effective(&WAIT_BASIS, Some("shadow"), Some("on")), "on");
        assert_eq!(effective(&WAIT_BASIS, Some(""), Some("on")), "on");
        assert_eq!(effective(&WAIT_BASIS, Some("true"), None), "off");
        assert_eq!(effective(&WAIT_BASIS, None, None), "off");
        assert_eq!(
            effective(&PROGRESS_SCOPE, Some("work"), Some("thread")),
            "work"
        );
        assert_eq!(
            effective(&WORKDIR_PROGRESS, Some("mark"), Some("on")),
            "mark"
        );
    }

    #[test]
    fn the_copy_keeps_only_registered_keys_with_known_values() {
        let rows = [
            ("HARKROOM_WAIT_BASIS".to_owned(), " ON ".to_owned()),
            (
                "HARKROOM_PROGRESS_SCOPE".to_owned(),
                "everything".to_owned(),
            ),
            ("HARKROOM_OBJECTIVE_LOOP".to_owned(), "on".to_owned()),
            ("harkroom_workdir_progress".to_owned(), "on".to_owned()),
        ];
        let m = accepted_rows(&rows);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("HARKROOM_WAIT_BASIS"), Some(&"on"));
    }

    /// SW3 — 시험 범위 줄은 전체 줄과 따로 쥔다. 모르는 범위·계정 꼴이 아닌 것·등록부 밖 키는 버린다.
    #[test]
    fn the_copy_splits_all_and_account_scopes() {
        let acc = "11111111-1111-4111-8111-111111111111";
        let row = |k: &str, s: &str, v: &str| (k.to_owned(), s.to_owned(), v.to_owned());
        let c = accepted_copy(&[
            row("HARKROOM_WAIT_BASIS", "all", "off"),
            row("HARKROOM_WAIT_BASIS", &account_scope(acc), " ON "),
            row("HARKROOM_PROGRESS_SCOPE", &account_scope(acc), "everything"),
            row("HARKROOM_PROGRESS_SCOPE", "account:someone", "work"),
            row("HARKROOM_PROGRESS_SCOPE", "trial", "work"),
            row("HARKROOM_OBJECTIVE_LOOP", &account_scope(acc), "on"),
        ]);
        assert_eq!(c.all.len(), 1);
        assert_eq!(c.all.get("HARKROOM_WAIT_BASIS"), Some(&"off"));
        assert_eq!(c.scoped.len(), 1);
        assert_eq!(
            c.scoped.get(&("HARKROOM_WAIT_BASIS", acc.to_owned())),
            Some(&"on")
        );
        assert_eq!(
            account_scope(" 11111111-1111-4111-8111-11111111AAAA "),
            "account:11111111-1111-4111-8111-11111111aaaa"
        );
    }

    #[test]
    fn the_progress_wake_switch_is_off_by_default() {
        assert_eq!(NO_PROGRESS_WAKE.key, "HARKROOM_NO_PROGRESS_WAKE");
        assert_eq!(NO_PROGRESS_WAKE.default, "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some("1")), "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some("true")), "off");
        assert_eq!(resolve(&NO_PROGRESS_WAKE, Some(" On ")), "on");
        assert_eq!(find("HARKROOM_NO_PROGRESS_WAKE"), Some(&NO_PROGRESS_WAKE));
    }

    #[test]
    fn resolve_takes_only_known_values() {
        assert_eq!(resolve(&WAIT_BASIS, None), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("on")), "on");
        assert_eq!(resolve(&WAIT_BASIS, Some(" ON\n")), "on");
        assert_eq!(resolve(&WAIT_BASIS, Some("shadow")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("1")), "off");
        assert_eq!(resolve(&WAIT_BASIS, Some("true")), "off");
        assert_eq!(resolve(&PROGRESS_SCOPE, Some("Work ")), "work");
        assert_eq!(resolve(&PROGRESS_SCOPE, Some("on")), "thread");
        assert_eq!(resolve(&PROGRESS_SCOPE, None), "thread");
    }

    /// 옮기기 전과 같은 답 — 어떤 글자를 넣어도 「등록부로 고른 값 → 옛 판정 함수」가 「옛 판정 함수에 바로」와 같다.
    #[test]
    fn the_registry_path_answers_like_the_old_parsers() {
        use crate::core::mcp::objective::parse_wait_switch;
        use crate::core::objective_loop::parse_scope;
        use crate::core::workdir_note::parse_switch;
        let raws = [
            None,
            Some(""),
            Some("on"),
            Some("ON"),
            Some(" on "),
            Some("off"),
            Some("shadow"),
            Some("work"),
            Some(" WORK\t"),
            Some("thread"),
            Some("1"),
            Some("true"),
            Some("o n"),
            Some("on,work"),
        ];
        for raw in raws {
            assert_eq!(
                parse_wait_switch(Some(resolve(&WAIT_BASIS, raw))),
                parse_wait_switch(raw),
                "{raw:?}"
            );
            assert_eq!(
                parse_scope(Some(resolve(&PROGRESS_SCOPE, raw))),
                parse_scope(raw),
                "{raw:?}"
            );
            assert_eq!(
                parse_switch(Some(resolve(&WORKDIR_PROGRESS, raw))),
                parse_switch(raw),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn find_knows_only_registered_keys() {
        assert_eq!(find("HARKROOM_WAIT_BASIS"), Some(&WAIT_BASIS));
        assert_eq!(find("HARKROOM_OBJECTIVE_LOOP"), None);
        assert_eq!(find("harkroom_wait_basis"), None);
    }

    /// 등록부에 없는 줄은 env 를 읽지 않고 기본값이다.
    #[test]
    fn an_unregistered_row_reads_its_default() {
        let stray = Switch {
            key: "HARKROOM_NOT_IN_REGISTRY",
            values: &["off", "on"],
            default: "off",
            grade: Grade::Card,
        };
        assert_eq!(read(&stray), "off");
    }

    /// SW4 — 시험 범위 줄은 장치가 켜져 있고 그 계정일 때만 값을 준다.
    #[test]
    fn scoped_value_needs_the_device_and_the_same_account() {
        let acc = "11111111-1111-4111-8111-111111111111";
        let c = accepted_copy(&[(
            WAIT_BASIS.key.to_owned(),
            account_scope(acc),
            "on".to_owned(),
        )]);
        assert_eq!(scoped_in(&c, &WAIT_BASIS, Some(acc), true), Some("on"));
        // 대소문자·공백은 가리지 않는다.
        assert_eq!(
            scoped_in(
                &c,
                &WAIT_BASIS,
                Some(&format!(" {} ", acc.to_uppercase())),
                true
            ),
            Some("on")
        );
        // 장치가 꺼져 있으면 남은 줄은 없는 것이다.
        assert_eq!(scoped_in(&c, &WAIT_BASIS, Some(acc), false), None);
        // 다른 계정·계정 모름·다른 스위치.
        let other = "22222222-2222-4222-8222-222222222222";
        assert_eq!(scoped_in(&c, &WAIT_BASIS, Some(other), true), None);
        assert_eq!(scoped_in(&c, &WAIT_BASIS, None, true), None);
        assert_eq!(scoped_in(&c, &PROGRESS_SCOPE, Some(acc), true), None);
    }

    const ACC: &str = "11111111-1111-4111-8111-111111111111";
    const NARROW: Switch = Switch {
        key: "HARKROOM_TEST_NARROW",
        values: &["off", "on"],
        default: "off",
        grade: Grade::CardOnly,
    };

    fn test_row(key: &str) -> Option<&'static super::super::switch_order::Row> {
        static ROW: super::super::switch_order::Row = super::super::switch_order::Row {
            key: "HARKROOM_TEST_NARROW",
            needs: &[("HARKROOM_PRINCIPAL_ASK", &["on"])],
            strength: &["off", "on"],
            apart: &[],
            canary: true,
            when_unknown: Some("on"),
        };
        (key == ROW.key).then_some(&ROW)
    }

    fn view_of(copy: TableCopy, now_ms: i64, card_on: bool) -> View {
        View {
            copy: Arc::new(copy),
            account: Some(ACC.into()),
            now_ms,
            trial_on: true,
            card_on,
        }
    }

    fn rows(r: &[(&str, &str, &str, Option<i64>)]) -> TableCopy {
        let rows = r
            .iter()
            .map(|r| (r.0.into(), r.1.into(), r.2.into(), r.3))
            .collect();
        TableCopy {
            loaded: true,
            ..accepted_wide(rows)
        }
    }

    /// 있던 스위치는 전부 env 만으로 켜진다 — 등급이 카드여도 그대로다.
    #[test]
    fn every_switch_in_use_still_follows_its_env_value() {
        for sw in REGISTRY {
            assert_ne!(sw.grade, Grade::CardOnly, "{}", sw.key);
            for v in sw.values {
                assert_eq!(effective(sw, None, Some(v)), *v, "{}", sw.key);
            }
        }
        let on = |_: &Switch| Some("on");
        for sw in [&PRINCIPAL_ASK, &PRINCIPAL_WAKE] {
            for loaded in [false, true] {
                let copy = TableCopy {
                    loaded,
                    ..TableCopy::default()
                };
                for card_on in [false, true] {
                    let v = view_of(copy.clone(), 0, card_on);
                    assert_eq!(v.pick(sw, test_row, on).value, "on", "{}", sw.key);
                }
            }
        }
    }

    #[test]
    fn a_canary_counts_only_while_the_device_is_on_and_the_time_is_left() {
        let scope = format!("canary:{ACC}");
        let c = rows(&[("HARKROOM_OWNER_ASK", &scope, "on", Some(100))]);
        let off = |_: &Switch| Some("off");
        let at = |now, on| view_of(c.clone(), now, on).pick(&OWNER_ASK, test_row, off);
        assert_eq!(at(99, true).value, "on");
        assert!(!at(99, true).trial, "a canary is not a trial");
        assert_eq!(at(100, true).value, "off");
        assert_eq!(at(99, false).value, "off");
        let mut other = view_of(c.clone(), 1, true);
        other.account = None;
        assert_eq!(other.pick(&OWNER_ASK, test_row, off).value, "off");
    }

    #[test]
    fn a_card_only_switch_ignores_env_and_trials() {
        let on = |_: &Switch| Some("on");
        let c = rows(&[]);
        assert_eq!(view_of(c, 0, true).pick(&NARROW, test_row, on).value, "off");
        let mut c = rows(&[("HARKROOM_PRINCIPAL_ASK", "all", "on", None)]);
        c.scoped.insert((NARROW.key, ACC.into()), "on");
        assert_eq!(view_of(c, 0, true).pick(&NARROW, test_row, on).value, "off");
    }

    #[test]
    fn a_card_only_switch_falls_to_its_unknown_value() {
        let off = |_: &Switch| Some("off");
        let on = |_: &Switch| Some("on");
        let never_read = TableCopy::default();
        let v = view_of(never_read, 0, true);
        assert_eq!(v.pick(&NARROW, test_row, off).value, "on");
        // 앞이 켜져 있으면 표의 값 그대로, 앞이 꺼졌으면 「모를 때의 값」이다. 장치가 꺼져 있어도 같다.
        let quiet: fn(&str) -> Option<&'static super::super::switch_order::Row> = |k| {
            static ROW: super::super::switch_order::Row = super::super::switch_order::Row {
                key: "HARKROOM_TEST_NARROW",
                needs: &[("HARKROOM_PRINCIPAL_ASK", &["on"])],
                strength: &["off", "on"],
                apart: &[],
                canary: true,
                when_unknown: Some("off"),
            };
            (k == ROW.key).then_some(&ROW)
        };
        let mut c = rows(&[]);
        c.all.insert(NARROW.key, "on");
        for card_on in [false, true] {
            let v = view_of(c.clone(), 0, card_on);
            assert_eq!(v.pick(&NARROW, quiet, on).value, "on");
            assert_eq!(v.pick(&NARROW, quiet, off).value, "off");
            assert_eq!(v.pick(&NARROW, test_row, off).value, "on");
        }
    }
}
