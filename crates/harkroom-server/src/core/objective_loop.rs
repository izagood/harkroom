//! 목적 루프 본체(LP2) — 열린 작업마다 「턴 끝 → 기다릴 근거가 없으면 목적을 다시 넣어 다시 부름」.
//!
//! - 자리: 턴 끝 판정([`super::turn_end_judge::turn_ended`])이 판정을 적은 **뒤**, 위임 다시 부르기(DA) 다음. DA 가 먼저 예약을
//!   걸었으면 그 예약이 「걸린 예약」 근거가 되어 여기서는 또 부르지 않는다(한 번의 턴 끝에 한 번만).
//! - 스위치 [`SWITCH_ENV`](`off`(기본) | `shadow` | `on`). `shadow` 는 「했을 일」을 측정 한 줄로만 남긴다(작업 행·예약·글을 고치지
//!   않는다). `on` 은 실제로 다시 부르고, 턴 끝 판정의 닫기 규칙을 바꾼다([`close_for`]) — 보통 글만으로는 닫지 않는다.
//! - 판정([`decide`]): 매듭지었다(보고·실패·취소) → 끝 · 기다릴 근거(열린 카드·걸린 예약·열린 하위 위임·아래 안 끝난 작업·PR 감시·
//!   도는 턴·안 읽힌 글·`waiting` 선언) → 기다림 · 뿌리 작업의 `done` 선언 → 닫음 · 그 밖 → 다시 부름.
//! - 근거 없는 기다림(V1, [`ungrounded`]): `HARKROOM_WAIT_BASIS=on` 이면 `waiting` 선언 하나만으로는 쉬지 않는다 — 다른 근거가
//!   하나도 없으면 다시 부른다(`no_basis`). 선언 도구도 같은 스위치로 그런 선언을 그 자리에서 거절한다(`mcp::objective`).
//! - **끝 선언은 그 턴의 것만 읽는다**([`DECLARED_SQL`]). 선언에는 오퍼레이터가 지은 헤더의 원인 글 id 가 실리고, 그 값이 끝난 임대의
//!   원인 글과 같을 때만 그 턴의 선언으로 본다 — 같은 에이전트의 다른 스레드 턴이 스레드 id 만 넣어 남긴 선언은 읽히지 않는다.
//!   선언이 없는 턴(옛 러너·다른 구현으로 넘어간 턴)은 「끝나지 않음」이다.
//! - 러너 표지(`caps: ["objective"]`, 임대 발급 요청): 끝 선언을 아는 러너의 턴만 다시 부른다. 표지는 러너가 스스로 올리는 값이라
//!   **루프에서 빼는 데만** 쓴다 — 권한 판정에는 닿지 않는다. 표지가 없는 턴은 다시 부르지도, 보통 글로 닫지도 않는다.
//! - 대리 실패 건너뜀(FX1a, [`covers`]): 루프가 `on` 이고 그 임대의 러너가 표지를 올렸으면 임대 답에 건너뜀 알림
//!   ([`LEASE_FIELD`])을 싣는다 — 러너가 「글은 냈는데 보고가 없는」 위임 턴을 대리 실패로 닫지 않아야 그 턴 끝이
//!   여기까지 온다(실패 글이 있으면 판정이 매듭으로 읽는다). 알림은 러너 자신의 실패 줄을 빼는 데만 쓰인다 — 권한에는 닿지 않는다.
//! - 다시 부르기: 작업 행 잠금 아래 회차 칸([`next_round`])을 올리고, 간격([`delay_sec`]) 뒤로 **예약 깨움 한 줄**(대기 줄 +
//!   `agent_wake` 행)을 담당 이름으로 세운다. 전달은 기존 예약 루프가 한다. 그 줄에는 원인 사슬이 없다 — 다시 부른 턴은 사람의
//!   권한(머지 등)을 물려받지 않는다. 에이전트가 건 `turn.wake` 가 있으면 그것이 먼저다(걸린 예약 = 기다림).
//! - 회차: 상한 없이 센다. 사람이 그 스레드에 글을 쓰면 1 부터 다시 센다. 간격은 진전 없는 회차 수에 따라
//!   2 → 10 → 30 → 60분, 진전(상태 지문이 바뀜·사람 글)이 있으면 2분으로 돌아간다. 담당이 그 스레드에 새 글을 쓴 것도
//!   진전이다(N8a). 회차 수·진전 없는 회차 수로 멈추지 않는다 — 목적이 열려 있는 동안 계속 다시 부른다.
//! - 헛돎 멈춤(LP3, [`super::objective_stall`])·회차 상한 멈춤(FX2c)은 걷었다(숫자로 막지 않는다). 아래는 옛 멈춤 카드의 길이다 —
//!   이미 선 카드의 답과 표시를 위해 남는다. 예전에는 진전 없는 회차가 몇 번 이어지면 다시 부르지 않았다. 뿌리 작업이면 담당
//!   이름으로 사람 앞 카드 한 장([계속]/[목적 닫기])을 세우고 — 열린 카드가 기다릴 근거가 되어 루프가 쉰다 — 위임받은 작업이면 카드
//!   없이 멈추고 위임자에게 알림 한 줄을 넣는다(FX1b, [`stall::notify_lead`] — 작업 하나에 한 번, 위임은 닫지 않는다). 알림 권한이
//!   없으면 알림 없이 멈춘다(위임은 기한이 닫고 위임자를 깨운다). 작업의 상태 칸은 고치지 않는다(지문에 들어 있어 고치면 진전으로 읽힌다).
//! - 옛 회차 상한 멈춤(FX2c): 사람의 새 글 없이 정해진 회차를 채운 뒤의 턴 끝도 같은 멈춤으로 닫는다 — 뿌리 작업이면 사람 카드
//!   (`cap_card`, 본문만 다르다), 위임받은 작업이면 카드 없이(`cap_delegated`) 같은 위임자 알림을 넣는다. 예전에는 조용히 건너뛰어(`round_cap`) 하루 뒤 정리가
//!   접었다. 멈춤 권한이 없으면 예전대로 건너뛴다.
//! - 진전 없음 사다리(V2, [`ladder_for`], `HARKROOM_STALL_LADDER=on`): 진전 없는 회차가 서면([`LEAD_IDLE`]) 위임받은 작업은 위임자에게
//!   **구간마다 한 번** 알리고, 다시 부르는 간격이 끝까지 벌어질 회차([`CARD_IDLE`])에도 그대로면 다시 부르는 대신 사람 카드를 세우고
//!   쉰다(열린 카드 = 기다릴 근거). 진전이 있으면 구간이 새로 시작한다. 단은 새 숫자 상한이 아니라 간격 표([`DELAYS_SEC`])의 칸이다.
//!   카드를 못 세우면 다시 부르기로 돌아간다 — 조용히 멈추지 않는다. 한도에 닿아 예약으로 기다리는 실패는 기다림(`quota`)으로 읽는다.
//! - 여기서 하지 않는 것: 화면 표시, 옛 장치(위임 다시 부르기 등) 걷기.
use super::loop_shadow::{Holds, holds};
use super::mcp::objective::Objective;
use super::measure;
use super::msg_post::{
    Origin, Outcome, PostBody, PostState, channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::objective_stall as stall;
use super::plan_dispose::Shape;
use super::turn_end_judge::{Close, Judged, Skip, would_close};
use super::wake_origin::Reminder;
use super::work_shadow::{Facts, Verdict};
use crate::core::audience::audience_for;
use crate::loops::plan_dispose;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_OBJECTIVE_LOOP";
/// 다시 부르는 간격(초) — 진전 없는 회차 수(0·1·2·3 이상)로 고른다.
pub const DELAYS_SEC: [i64; 4] = [2 * 60, 10 * 60, 30 * 60, 60 * 60];
/// 측정 종류 — `detail.step`(`close`·`wait`·`skip`·`recall`)·`detail.why`·`detail.round`·`detail.idle`·`detail.delaySec`·
/// `detail.mode`·`detail.declared`·`detail.capable`·`detail.root`·`detail.posted`. `value` 는 다시 부름이면 1. `ref_id` 는 임대 id.
pub const KIND_OBJECTIVE_LOOP: &str = "objective.loop";
/// 다시 부를 때 남기는 작업 사건.
pub const EVENT_RECALLED: &str = "loop.recalled";
/// 임대 발급 요청의 러너 표지 가운데 이 루프가 보는 것.
pub const CAP_OBJECTIVE: &str = "objective";

/// 읽기(`shadow`)에 드는 권한 — 턴 끝 판정·그림자 측정이 읽는 것 위에 회차 칸(마이그레이션 207 이 안 깔린 DB 를 거른다)·계획 판·계정.
pub const LOOP_PRIVILEGES: &[(&str, &str)] = &[
    ("work.loop_round", "SELECT"),
    ("work.loop_idle", "SELECT"),
    ("work.loop_mark", "SELECT"),
    ("work.loop_recalled_at", "SELECT"),
    ("thread_plan", "SELECT"),
    ("thread_plan_step_edit", "SELECT"),
    ("account", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
];

/// 켬(`on`)에 더 드는 권한 — 글 올리기(`msg_post::MESSAGE_POST_PRIVILEGES`) 위에. 없으면 `shadow` 로 돈다.
pub const LOOP_ON_PRIVILEGES: &[(&str, &str)] = &[
    ("work.loop_round", "UPDATE"),
    ("work.loop_idle", "UPDATE"),
    ("work.loop_mark", "UPDATE"),
    ("work.loop_recalled_at", "UPDATE"),
    ("agent_wake", "INSERT"),
];

/// 스위치 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Off,
    Shadow,
    On,
}

/// 스위치 글자를 읽는다 — 없거나 모르는 값이면 `Off`(기본). 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_switch(raw: Option<&str>) -> Switch {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Switch::Shadow,
        Some("on") => Switch::On,
        _ => Switch::Off,
    }
}

/// 환경에서 읽은 스위치.
pub fn switch_from_env() -> Switch {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 끝난 임대 하나의 끝 선언과 러너 표지 — `$1` 임대, `$2` 에이전트. 임대가 없거나 남의 것이면 0줄.
/// 선언은 둘을 합쳐 가장 늦은 것 하나: 글 없는 선언(작업 사건 `objective.declared`)과 글의 `meta.objective`.
/// 둘 다 **그 선언에 실린 원인 글 id 가 이 임대의 원인 글과 같을 때만** 읽는다.
pub const DECLARED_SQL: &str = "with l as ( \
       select id, agent_id, thread_root_id, cause_message_id, created_at from secret_turn_lease \
        where id = $1::uuid and agent_id = $2::uuid \
     ), d as ( \
       select e.payload->>'objective' as o, e.created_at as at \
         from work_event e join work w on w.id = e.work_id join l on true \
        where w.thread_root_id = l.thread_root_id and w.assignee_account_id = l.agent_id \
          and e.kind = 'objective.declared' and e.created_at >= l.created_at \
          and e.payload->>'causeMessageId' = l.cause_message_id::text \
       union all \
       select m.meta->>'objective', m.created_at from message m join l on true \
        where m.author_id = l.agent_id and m.thread_root_id = l.thread_root_id \
          and m.created_at >= l.created_at and m.deleted_at is null and m.kind = 'user' \
          and m.meta ? 'objective' and m.meta->>'objectiveCause' = l.cause_message_id::text \
     ) \
     select (select o from d order by at desc limit 1), \
       exists (select 1 from audit_log a \
                where a.action in ('secret.lease.issued', 'secret.lease.reissued') and a.target = l.agent_id::text \
                  and a.at >= l.created_at - interval '5 minutes' \
                  and coalesce(a.detail->>'newLeaseId', a.detail->>'leaseId') = l.id::text \
                  and a.detail->'caps' ? 'objective') \
     from l";

/// 그 임대(턴)의 끝 선언과 「끝 선언을 아는 러너인가」. 임대를 못 찾으면 `(None, false)`.
pub async fn declared(
    pool: &PgPool,
    lease_id: &str,
    agent_id: &str,
) -> sqlx::Result<(Option<Objective>, bool)> {
    let row: Option<(Option<String>, bool)> = sqlx::query_as(DECLARED_SQL)
        .bind(lease_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map_or((None, false), |(o, capable)| {
        let o = match o.as_deref() {
            Some("done") => Some(Objective::Done),
            Some("waiting") => Some(Objective::Waiting),
            _ => None,
        };
        (o, capable)
    }))
}

/// 임대 발급 요청의 선택 칸 `caps` — 아는 표지만 남긴다(지금은 [`CAP_OBJECTIVE`] 하나). 꼴이 틀리면 빈 목록.
pub fn parse_caps(v: &Value) -> Vec<&'static str> {
    let has = v
        .get("caps")
        .and_then(Value::as_array)
        .filter(|a| a.len() <= 16)
        .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(CAP_OBJECTIVE)));
    if has { vec![CAP_OBJECTIVE] } else { Vec::new() }
}

/// 임대 발급 답에 싣는 칸 이름(FX1a) — 참일 때만 싣는다. 러너는 이 칸이 참이면 담당 쪽 대리 실패 줄을 건너뛴다.
/// 이름은 옛 위임 다시 부르기(DA) 때 정한 것이다 — 러너가 이 글자를 읽으므로 바꾸지 않는다.
pub const LEASE_FIELD: &str = "delegationRecall";

/// 이 임대의 턴 끝을 루프가 맡는가(순수, FX1a) — 루프가 실제로 다시 부르고(`on`) 그 임대의 러너가 끝 선언을 안다고 올렸을 때만.
/// 참이면 임대 답에 「대리 실패 건너뜀」 알림을 싣는다. `shadow`·`off` 이거나 표지가 없으면 거짓 — 러너의 대리 실패가 그대로 나간다.
pub fn covers(sw: Switch, caps: &[&str]) -> bool {
    sw == Switch::On && caps.contains(&CAP_OBJECTIVE)
}

/// 판정 → 뿌리 작업을 닫을 것인가(순수). 루프가 켜져(`on`) 있지 않으면 지금 규칙 그대로([`would_close`]).
/// 켜져 있으면: 보통 글만으로는(`answered`) 닫지 않고, 말없이 끝난 판정에 그 턴의 `done` 선언이 있으면 닫는다(`declared → done`).
pub fn close_for(sw: Switch, f: Facts, v: Verdict, declared: Option<Objective>) -> Option<Close> {
    let now = would_close(f, v);
    if sw != Switch::On {
        return now;
    }
    now.filter(|c| c.by != "answered").or_else(|| {
        (v == Verdict::Silent && declared == Some(Objective::Done)).then_some(Close {
            by: "declared",
            state: "done",
        })
    })
}

/// 이 턴 끝에서 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 끝 — 무엇 때문에(`report`·`fail`·`canceled`·`declared`). 닫는 것은 턴 끝 판정이다.
    Close(&'static str),
    /// 기다린다 — 근거.
    Wait(&'static str),
    /// 루프에 넣지 않는다 — 까닭(`no_caps`·`closed`, 멈춤을 하지 않을 때의 `round_cap`).
    Skip(&'static str),
    /// 다시 부른다 — 어떻게 끝난 턴인가(`answered`·`silent`·`unreported`).
    Recall(&'static str),
    /// 멈춘다 — 헛돎: `card`(뿌리 작업, 사람 카드)·`delegated`(위임받은 작업, 카드 없음). 회차 상한: `cap_card`·`cap_delegated`.
    Stall(&'static str),
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Close(_) => "close",
            Step::Wait(_) => "wait",
            Step::Skip(_) => "skip",
            Step::Recall(_) => "recall",
            Step::Stall(_) => "stall",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Step::Close(w) | Step::Wait(w) | Step::Skip(w) | Step::Recall(w) | Step::Stall(w) => w,
        }
    }
}

/// 판정 + 기다림 근거 + 선언 → 할 일(순수). 앞선 줄이 이긴다:
/// 1. 매듭지었다(실패·보고·취소) → 끝. 단 보고인데 목적 아래 열린 것이 남아 판정이 닫지 않았으면([`Skip::OpenUnder`]) 기다린다.
/// 2. 열린 카드 · 열린 하위 위임 · 걸린 예약 → 기다린다(판정이 이미 갈랐다).
/// 3. 아래 안 끝난 작업 · 열린 PR 감시 · 도는 다른 턴 · 안 읽힌 글 → 기다린다.
/// 4. `done` 선언 — 뿌리 작업이면 끝. 위임받은 작업이면 끝이 아니다(위임은 보고로만 닫힌다) → 다시 부른다(`unreported`).
/// 5. `waiting` 선언 → 기다린다.
/// 6. 끝 선언을 모르는 러너의 턴 → 루프에 넣지 않는다.
/// 7. 그 밖 → 다시 부른다. 글을 냈으면 `answered`, 안 냈으면 `silent`.
pub fn decide(j: &Judged, h: Holds) -> Step {
    let f = j.facts;
    let root = j.target.as_ref().is_some_and(|t| t.root);
    match j.verdict {
        Verdict::Settled if f.posted_fail => return Step::Close("fail"),
        // N9c — 보고는 받았지만 목적 아래 열린 것이 남아 판정이 닫지 않았다 → 끝이 아니라 기다림.
        Verdict::Settled if f.posted_report && j.skip == Some(Skip::OpenUnder) => {
            return Step::Wait("open_under");
        }
        Verdict::Settled if f.posted_report => return Step::Close("report"),
        Verdict::Settled => return Step::Close("canceled"),
        Verdict::WaitingOnHuman => return Step::Wait("ask"),
        Verdict::WaitingOnChild => return Step::Wait("sub_delegation"),
        // V2 — 실패 글을 냈는데 기다림으로 판정됐으면 한도 대기다(`turn_end_judge::verdict_for` 만 이 짝을 낸다).
        Verdict::WaitingOnWake if f.posted_fail => return Step::Wait("quota"),
        Verdict::WaitingOnWake => return Step::Wait("wake"),
        Verdict::Silent => {}
    }
    if h.open_child {
        Step::Wait("open_child")
    } else if h.pr_watch {
        Step::Wait("pr_watch")
    } else if h.live_turn {
        Step::Wait("live_turn")
    } else if j.skip == Some(Skip::PendingMessage) {
        Step::Wait("pending_message")
    } else if j.declared == Some(Objective::Done) && root {
        Step::Close("declared")
    } else if j.declared == Some(Objective::Waiting) {
        Step::Wait("declared")
    } else if !j.capable {
        Step::Skip("no_caps")
    } else if j.declared == Some(Objective::Done) {
        Step::Recall("unreported")
    } else if f.posted_any {
        Step::Recall("answered")
    } else {
        Step::Recall("silent")
    }
}

/// [`decide`] 에 단계 처분(HD2′)을 얹은 것(순수). 관리자의 뿌리 작업이고 그 계획에 미처분 단계가 있으면(`undisposed`) 매듭·도는 턴·
/// 안 읽힌 글 다음으로 앞선다 — 카드·하위 위임·예약·`waiting`·`done` 선언이 있어도 다시 부른다(`undisposed`). 단계가 안 적힌 기다림은
/// 단계를 붙들지 못한다(단계에 단 카드·위임·PR 감시는 이미 처분 판정이 기다림·움직임으로 쳤다).
pub fn decide_disposing(j: &Judged, h: Holds, undisposed: bool) -> Step {
    let root = j.target.as_ref().is_some_and(|t| t.root);
    let open = undisposed
        && root
        && j.capable
        && !h.closed
        && !h.live_turn
        && j.verdict != Verdict::Settled
        && j.skip != Some(Skip::PendingMessage);
    if open {
        Step::Recall("undisposed")
    } else {
        decide(j, h)
    }
}

/// 근거 없는 기다림(V1, 순수) — `waiting` 선언만으로 쉬려던 턴 끝을 다시 부름(`no_basis`)으로 바꾼다. [`decide`] 가
/// `Wait("declared")` 까지 왔다면 판정·근거 읽기가 기다릴 대상(카드·예약·하위 위임·아래 작업·PR 감시·도는 턴·안 읽힌 글)을 하나도
/// 못 찾은 것이다 — 선언 말고는 근거가 없다. 스위치(`mcp::objective::WAIT_SWITCH_ENV`)가 꺼져 있거나 끝 선언을 모르는 러너의 턴이면 그대로 둔다.
pub fn ungrounded(step: Step, capable: bool, enforce: bool) -> Step {
    if enforce && capable && step == Step::Wait("declared") {
        Step::Recall("no_basis")
    } else {
        step
    }
}

/// 간격(초) — 진전 없는 회차 수로 고른다.
pub fn delay_sec(idle: i32) -> i64 {
    let i = usize::try_from(idle.max(0))
        .unwrap_or(0)
        .min(DELAYS_SEC.len() - 1);
    DELAYS_SEC[i]
}

/// 다음 회차.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Round {
    /// 사람 글 없이 이어진 회차(1부터).
    pub round: i32,
    /// 진전 없이 이어진 회차 수.
    pub idle: i32,
    /// 지난 회차 뒤 바뀐 것이 있는가(첫 회차는 `true`).
    pub changed: bool,
}

/// 회차 칸 → 다음 회차(순수). 회차 수에 상한은 없다 — 목적이 열려 있는 동안 계속 다시 부른다.
/// 사람이 글을 썼으면 1 부터 다시 세고 진전으로 친다. 지문이 지난 회차와 같으면 진전 없는 회차로 센다.
pub fn next_round(
    round: i32,
    idle: i32,
    prev_mark: Option<&str>,
    mark: &str,
    human_since: bool,
) -> Round {
    if human_since {
        return Round {
            round: 1,
            idle: 0,
            changed: true,
        };
    }
    let changed = prev_mark.is_none_or(|p| p != mark);
    Round {
        round: round.saturating_add(1),
        idle: if changed { 0 } else { idle.saturating_add(1) },
        changed,
    }
}

/// 작업 폴더 변화(N2)를 회차에 더한다(순수). `on` 이고 그 턴 동안 작업 폴더가 달라졌으면(`Some(true)`) 지문이 그대로여도
/// 진전으로 친다 — 진전 없는 회차 수가 0 으로 돌아가 간격이 다시 짧아진다. 그 밖(꺼짐·`Some(false)`·모름)은 그대로다.
pub fn with_workdir(r: Round, workdir: Option<bool>, on: bool) -> Round {
    if on && workdir == Some(true) && !r.changed {
        Round {
            idle: 0,
            changed: true,
            ..r
        }
    } else {
        r
    }
}

/// 위임자에게 알리는 단(V2) — 진전 없는 첫 회차. 간격이 처음 벌어지는 회차다.
pub const LEAD_IDLE: i32 = 1;
/// 사람 카드를 세우는 단(V2) — 간격 표의 마지막 칸에 닿는 회차. 더 벌릴 간격이 없으니 다시 부르는 대신 사람에게 묻는다.
pub const CARD_IDLE: i32 = DELAYS_SEC.len() as i32 - 1;

/// 그 에이전트에게 진전 없음 사다리(V2)가 켜져 있는가와 그 값의 출처(시험 범위 값인가) — `agent` 는 서버가 아는 주체(임대의 에이전트)다.
pub fn ladder_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::STALL_LADDER, Some(agent));
    (r.value == "on", r.trial)
}

/// 이 회차에 위임자에게 알릴 것인가(순수) — 위임받은 작업이고 진전 없는 회차일 때. 구간마다 한 번은 알림 문장이 가린다
/// ([`stall::LEAD_STREAK_SQL`]).
pub fn lead_due(root: bool, r: Round) -> bool {
    !root && r.idle >= LEAD_IDLE
}

/// 이 회차에 다시 부르는 대신 사람 카드를 세울 것인가(순수). `told` 는 이번 구간에 위임자에게 알렸거나 알릴 위임자가 없는가 —
/// 위임자가 먼저다. 이 작업의 멈춤 카드가 이미 열려 있으면(`open`) 또 세우지 않는다.
pub fn card_due(r: Round, told: bool, open: bool) -> bool {
    r.idle >= CARD_IDLE && told && !open
}

/// 신호 C — 예약만 되거는 고리를 사다리에 올리기 시작하는 연속 횟수. 예약으로 깬 턴이 지문 그대로 예약만 다시 건 것이
/// 이 횟수째부터 진전 없는 회차로 센다.
pub const WAKE_LOOP_FROM: i32 = 4;
/// 예약만 되걸고 끝난 턴마다 남기는 작업 사건 — payload `n`(연속 횟수)·`mark`(그때 지문)·`as`([`WakeLoop::as_str`]).
pub const EVENT_WAKE_ONLY: &str = "loop.wake_only";

/// 그 에이전트에게 신호 C 가 켜져 있는가와 그 값의 출처(시험 범위 값인가) — `agent` 는 서버가 아는 주체(임대의 에이전트)다.
pub fn wake_loop_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::WAKE_LOOP_LADDER, Some(agent));
    (r.value == "on", r.trial)
}

/// [`WAKE_LOOP_SQL`] 이 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeFacts {
    /// 이 턴을 깨운 글이 예약 대기 줄이다.
    pub woke_by_wake: bool,
    /// 이 턴을 깨운 줄이나 지금 걸린 예약이 감시(`watch`)다.
    pub watch: bool,
    /// 이 턴을 깨운 줄이나 지금 걸린 예약이 한도 대기다.
    pub quota: bool,
    /// 지난 [`EVENT_WAKE_ONLY`] 의 연속 횟수와 지문 — 없으면 처음이다.
    pub last: Option<(i32, String)>,
    /// 지난 [`EVENT_WAKE_ONLY`] 뒤(없으면 작업이 선 뒤) 그 스레드에 사람 글이 있다.
    pub human_since: bool,
}

/// 예약만 되건 턴 하나의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeLoop {
    /// 세기만 했다 — 아직 [`WAKE_LOOP_FROM`] 번째 앞이다.
    Counted,
    /// 감시 예약이라 올리지 않는다(횟수는 센다).
    Watch,
    /// PR 감시가 걸린 일이라 올리지 않는다(횟수는 센다).
    PrWatch,
    /// 사다리에 올린다.
    Ladder,
}

impl WakeLoop {
    pub fn as_str(self) -> &'static str {
        match self {
            WakeLoop::Counted => "counted",
            WakeLoop::Watch => "watch",
            WakeLoop::PrWatch => "pr_watch",
            WakeLoop::Ladder => "ladder",
        }
    }
}

/// 예약만 되건 턴 → (갈래, 연속 횟수)(순수). 예약으로 깬 턴이 아니거나 한도 대기면 고리가 아니다(`None`).
/// 사람 글이 있었거나 지문이 지난번과 다르면 1 부터 다시 센다 — 그 턴 자체는 「지문 그대로」의 첫 번째다.
pub fn wake_loop(f: &WakeFacts, pr_watch: bool, mark: &str) -> Option<(WakeLoop, i32)> {
    if !f.woke_by_wake || f.quota {
        return None;
    }
    let n = match &f.last {
        Some((n, m)) if !f.human_since && m == mark => n.saturating_add(1),
        _ => 1,
    };
    let kind = if f.watch {
        WakeLoop::Watch
    } else if pr_watch {
        WakeLoop::PrWatch
    } else if n >= WAKE_LOOP_FROM {
        WakeLoop::Ladder
    } else {
        WakeLoop::Counted
    };
    Some((kind, n))
}

/// 신호 C 의 회차(순수) — 고리로 사다리에 오른 턴은 지문이 [`WAKE_LOOP_FROM`] 번 그대로였던 것이다. 저장된 지문(`loop_mark`)이
/// 오래된 다시 부름의 것이라 「바뀜」으로 읽혀도 진전 없는 첫 회차로 센다. 사람 글 회차(1 부터 다시)와 이미 그대로인 회차는 그대로 둔다.
pub fn held_round(s: &State, r: Round) -> Round {
    if s.human_since || !r.changed {
        r
    } else {
        Round {
            idle: LEAD_IDLE,
            changed: false,
            ..r
        }
    }
}

/// 예약만 되건 턴의 재료 — `$1` 작업, `$2` 담당, `$3` 이 턴을 깨운 글. 그 담당의 작업이 아니면 0줄.
/// 돌려주는 칸: 깨운 글이 예약 대기 줄인가, 감시인가(깨운 줄 또는 그 담당의 걸린 예약), 한도 대기인가(같은 둘),
/// 지난 [`EVENT_WAKE_ONLY`] 의 횟수·지문, 그 사건 뒤 사람 글이 있는가.
/// 걸린 예약의 범위는 턴 끝 판정(`state_sql!`)과 같다 — 그 스레드에 걸린 것과, 다른 스레드에 걸고 그 스레드로 보고하는(`reportTo`) 것.
/// 지난 사건은 마지막 [`stall::EVENT_RESUMED`] 뒤의 것만 잇는다 — 사람이 멈춤 카드에 답했으면([목적 닫기] 말고는 어떤 답이든) 0 부터 다시 센다.
pub const WAKE_LOOP_SQL: &str = "with last as (        select e.created_at, (e.payload->>'n')::int4 as n, e.payload->>'mark' as mark from work_event e         where e.work_id = $1::uuid and e.kind = 'loop.wake_only'           and e.created_at > coalesce((select max(r.created_at) from work_event r                                         where r.work_id = $1::uuid and r.kind = 'loop.resumed'), '-infinity'::timestamptz)         order by e.created_at desc, e.id desc limit 1      ), pend as (        select km.meta->'wake' as wake from agent_wake k join message km on km.id = k.message_id          join work w on w.id = $1::uuid         where k.account_id = w.assignee_account_id and k.fired_at is null and k.canceled_at is null           and (coalesce(km.thread_root_id, km.id) = w.thread_root_id             or lower(km.meta->'wake'->'reportTo'->>'threadRootId') = w.thread_root_id::text)        union all        select c.meta->'wake' from message c where c.id = $3::uuid and c.meta ? 'wake'      )      select exists (select 1 from message c where c.id = $3::uuid and c.meta ? 'wake'),             exists (select 1 from pend where wake->>'watch' = 'true'),             exists (select 1 from pend where wake ? 'quotaWait'),             (select n from last), (select mark from last),             exists (select 1 from message hm join account ha on ha.id = hm.author_id                      where hm.thread_root_id = w.thread_root_id and ha.kind = 'human' and hm.deleted_at is null                        and hm.kind = 'user' and hm.created_at > coalesce((select created_at from last), w.created_at))        from work w where w.id = $1::uuid and w.assignee_account_id = $2::uuid";

/// 멈춤의 갈래 — 뿌리 작업이면 사람 카드, 위임받은 작업이면 카드 없이.
pub fn stall_step(root: bool) -> Step {
    Step::Stall(if root { "card" } else { "delegated" })
}

/// 회차 상한 멈춤의 갈래(FX2c) — 뿌리 작업이면 사람 카드, 위임받은 작업이면 카드 없이.
pub fn cap_step(root: bool) -> Step {
    Step::Stall(if root { "cap_card" } else { "cap_delegated" })
}

macro_rules! state_sql {
    () => {
        "select w.closed_at is not null, w.loop_round, w.loop_idle, w.loop_mark, \
       exists (select 1 from message hm join account ha on ha.id = hm.author_id \
                where hm.thread_root_id = w.thread_root_id and ha.kind = 'human' and hm.deleted_at is null \
                  and hm.kind = 'user' and hm.created_at > coalesce(w.loop_recalled_at, w.created_at)), \
       exists (select 1 from agent_wake k join message km on km.id = k.message_id \
                where k.account_id = w.assignee_account_id and k.fired_at is null and k.canceled_at is null \
                  and (coalesce(km.thread_root_id, km.id) = w.thread_root_id \
                    or lower(km.meta->'wake'->'reportTo'->>'threadRootId') = w.thread_root_id::text)), \
       md5(concat_ws('|', \
         coalesce((select p.rev::text from thread_plan p where p.root_id = w.thread_root_id), ''), \
         coalesce((select string_agg(c.id::text || ':' || c.state, ',' order by c.id) from work c \
                    where (c.parent_id = w.id or c.root_id = w.id) and c.id <> w.id), ''), \
         coalesce((select string_agg(pw.id::text || '@' || pw.head || ':' || pw.state, ',' order by pw.id) \
                     from pr_watch_subscriber s join pr_watch pw on pw.id = s.watch_id \
                    where s.account_id = w.assignee_account_id and s.thread_root_id = w.thread_root_id), ''), \
         (select count(*)::text || '@' || coalesce(max(am.created_at)::text, '') from message am \
           where am.thread_root_id = w.thread_root_id and am.author_id = w.assignee_account_id \
             and am.kind = 'user' and am.deleted_at is null \
             and not (am.meta ? 'wake') and not (am.meta ? 'loopStall') \
             and coalesce(am.meta->>'kind', '') <> 'failure'), \
         w.state)), \
       w.channel_id::text, w.source_message_id::text, w.title, \
       coalesce((select jsonb_typeof(p.doc->'closed') = 'object' from thread_plan p where p.root_id = w.thread_root_id), false), \
       md5(concat_ws('|', \
         (select count(*)::text || '@' || coalesce(max(pe.rev)::text, '') from thread_plan_step_edit pe \
           where pe.root_id = w.thread_root_id and pe.account_id = w.assignee_account_id \
             and exists (select 1 from work_event te where te.work_id = w.id and te.kind = 'turn.judged' \
                           and te.payload->>'causeMessageId' = pe.cause_message_id::text)), \
         coalesce((select string_agg(c.id::text || ':' || c.state, ',' order by c.id) from work c \
                    where (c.parent_id = w.id or c.root_id = w.id) and c.id <> w.id), ''), \
         coalesce((select string_agg(pw.id::text || '@' || pw.head || ':' || pw.state, ',' order by pw.id) \
                     from pr_watch_subscriber s join pr_watch pw on pw.id = s.watch_id \
                    where s.account_id = w.assignee_account_id and s.thread_root_id = w.thread_root_id \
                      and s.delegation_id is not distinct from w.delegation_id), ''), \
         (select count(distinct md5(am.body))::text from message am \
           where am.thread_root_id = w.thread_root_id and am.author_id = w.assignee_account_id \
             and am.kind = 'user' and am.deleted_at is null \
             and not (am.meta ? 'wake') and not (am.meta ? 'loopStall') \
             and coalesce(am.meta->>'kind', '') <> 'failure' \
             and exists (select 1 from work_event te where te.work_id = w.id and te.kind = 'turn.judged' \
                           and te.payload->>'causeMessageId' = am.cause_message_id::text)), \
         w.state)) \
     from work w where w.id = $1::uuid and w.assignee_account_id = $2::uuid"
    };
}

/// 작업 하나의 회차 상태 — `$1` 작업, `$2` 담당. 그 담당의 작업이 아니면 0줄.
/// 돌려주는 칸: 닫혔는가, 회차, 진전 없는 회차 수, 지난 지문, 지난 회차 뒤 사람 글이 있는가, 걸린 예약이 있는가, 지금 지문,
/// 채널, 목적 글, 제목, 그 스레드 계획판이 닫혔는가(EC8). 지문은 계획 판 번호·아래 작업 상태·PR 감시 head·담당이 그 스레드에 쓴 글(수·마지막 시각)·작업 상태를
/// 접은 md5 다(본문은 들어가지 않는다). 담당 이름으로 서버가 세운 줄(예약 대기 줄 `wake`·멈춤 카드 `loopStall`)은 세지 않는다 —
/// 루프가 스스로 세운 줄이 진전으로 읽히면 멈추지 않는다. 커밋은 PR 감시 head 로만 보인다(서버에 커밋 원본이 없다).
///
/// 마지막 칸은 **일 단위 지문**(N1, [`State::mark_work`])이다 — 같은 스레드의 옆 일(같은 담당의 다른 부름·다른 담당)이 움직여도
/// 바뀌지 않게 네 재료를 이 작업으로 좁힌다:
/// - 글: 이 작업의 턴이 쓴 것만. 글에는 그 글을 낸 턴의 원인 글(`message.cause_message_id`, 오퍼레이터를 거친 요청에만 실린다)이
///   있고, 턴 끝 판정은 턴마다 `turn.judged` 사건을 **그 턴이 맡은 작업**에 원인 글과 함께 남긴다 — 둘이 같은 글만 센다.
///   수는 **서로 다른 본문**의 수다(같은 본문을 다시 올린 것은 진전이 아니다). 글 시각은 넣지 않는다.
/// - 계획판: **이 작업의 턴이 고친 단계**만 — 단계 고침 기록(`thread_plan_step_edit`, 마이그레이션 258)에서 담당이 적었고 원인 글이
///   이 작업의 `turn.judged` 와 같은 줄의 수와 마지막 판 번호. 관리자·다른 에이전트가 그 단계를 고친 것, 같은 담당의 옆 일이 고친 것은
///   들어가지 않는다. 기록이 깔리기 전에 고친 단계는 줄이 없어 0에서 시작한다.
/// - PR 감시: 이 작업의 위임에 붙은 감시만(뿌리 작업이면 위임 없이 건 감시만).
/// - 아래 작업 상태·작업 상태는 스레드 지문과 같다(원래 일 단위다).
pub const STATE_SQL: &str = state_sql!();
/// [`STATE_SQL`] 에 작업 행 잠금을 붙인 것 — 회차를 올리는 트랜잭션에서 쓴다.
pub const STATE_LOCKED_SQL: &str = concat!(state_sql!(), " for update of w");

/// 회차 올리기 — `$1` 작업, `$2` 담당, `$3` 회차, `$4` 진전 없는 회차 수, `$5` 지문. 열린 작업만 닿는다. 상태 칸은 고치지 않는다.
pub const CLAIM_SQL: &str = "update work set loop_round = $3, loop_idle = $4, loop_mark = $5, loop_recalled_at = now() \
    where id = $1::uuid and assignee_account_id = $2::uuid and closed_at is null";

/// 멈춤 적기 — `$1` 작업, `$2` 담당, `$3` 진전 없는 회차 수, `$4` 지문. 회차·마지막으로 부른 때·상태는 그대로 둔다(부르지 않았다).
pub const STALL_SQL: &str = "update work set loop_idle = $3, loop_mark = $4 \
    where id = $1::uuid and assignee_account_id = $2::uuid and closed_at is null";

/// 멈춤 카드를 알릴 사람 — `$1` 작업. 그 작업의 원인 사람(`cause_account_id`)이 사람 계정일 때만 한 줄.
pub const STALL_PUSH_TO_SQL: &str = "select a.id::text from work w join account a on a.id = w.cause_account_id \
    where w.id = $1::uuid and a.kind = 'human'";

/// 예약 행 — `$1` 담당, `$2` 채널, `$3` 대기 줄, `$4` 깨울 시각(대기 줄 meta 의 `wakeAt` 과 같은 값), `$5` 이을 일.
pub const WAKE_SQL: &str = "insert into agent_wake (account_id, channel_id, message_id, wake_at, auth_work_id) \
    values ($1::uuid, $2::uuid, $3::uuid, $4::timestamptz, $5::uuid)";

/// 그 작업의 (목적 글, 낳은 위임) — `$1` 작업. 다시 알림이 이을 일을 견줄 때만 읽는다([`super::wake_origin::recalled`]).
const GOAL_SQL: &str =
    "select w.source_message_id::text, w.delegation_id::text from work w where w.id = $1::uuid";

/// [`STATE_SQL`] 이 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub closed: bool,
    pub round: i32,
    pub idle: i32,
    pub prev_mark: Option<String>,
    pub human_since: bool,
    pub pending_wake: bool,
    pub mark: String,
    pub channel_id: String,
    pub source_message_id: Option<String>,
    pub title: String,
    /// 그 스레드 계획판이 닫혔다(EC8 `closed`) — 사람이 「끝」이라 한 스레드라 목적 다시 알림을 건너뛴다.
    pub plan_closed: bool,
    /// 일 단위 지문(N1) — 이 작업의 턴이 남긴 것만 접은 md5. [`Scope::Work`] 일 때 진전 판정에 쓴다.
    pub mark_work: String,
}

type StateRow = (
    bool,
    i32,
    i32,
    Option<String>,
    bool,
    bool,
    String,
    String,
    Option<String>,
    String,
    bool,
    String,
);

fn state(r: StateRow) -> State {
    State {
        closed: r.0,
        round: r.1,
        idle: r.2,
        prev_mark: r.3,
        human_since: r.4,
        pending_wake: r.5,
        mark: r.6,
        channel_id: r.7,
        source_message_id: r.8,
        title: r.9,
        plan_closed: r.10,
        mark_work: r.11,
    }
}

/// 회차 상태 → 부를 것인가(순수). 닫혔으면 `closed`, 그 사이 예약이 걸렸으면 `wake`(기다림). 회차 상한은 없다.
pub fn plan(s: &State) -> Result<Round, Step> {
    plan_with(s, false)
}

/// 계획판이 닫힌 스레드(EC8)는 `plan_closed` 로 건너뛴다 — 미처분 회차여도 그렇다(닫힌 계획에는 미처분이 없다).
/// [`plan`] 에 미처분 회차인가(`undisposed`, HD2′)를 더한 것 — 미처분 때문에 부르는 회차는 걸린 예약을 보고 물러나지 않는다
/// (상관없는 예약으로 빠져나가는 길을 막는다). 닫힘은 그대로다.
pub fn plan_with(s: &State, undisposed: bool) -> Result<Round, Step> {
    plan_scoped(s, undisposed, scope())
}

/// [`plan_with`] 에 진전 지문의 범위를 넘긴 것(순수) — 범위는 그 턴의 에이전트에게 유효한 값이다([`scope_for`]).
pub fn plan_scoped(s: &State, undisposed: bool, scope: Scope) -> Result<Round, Step> {
    if s.closed {
        Err(Step::Skip("closed"))
    } else if s.plan_closed {
        Err(Step::Skip("plan_closed"))
    } else if s.pending_wake && !undisposed {
        Err(Step::Wait("wake"))
    } else {
        Ok(round_in(s, scope))
    }
}

/// 진전 지문의 범위 스위치(N1) — `work` 면 일 단위 지문으로 진전을 가린다. 그 밖(기본)은 스레드 지문이다.
pub const SCOPE_ENV: &str = super::switches::PROGRESS_SCOPE.key;

/// 진전을 가리는 지문의 범위.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// 스레드 지문 — 그 스레드에서 그 담당이 남긴 것 전부(옛 동작).
    Thread,
    /// 일 단위 지문 — 이 작업의 턴이 남긴 것만.
    Work,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Thread => "thread",
            Scope::Work => "work",
        }
    }
}

/// 범위 글자를 읽는다 — `work` 만 일 단위, 없거나 모르는 값은 스레드(기본). 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_scope(raw: Option<&str>) -> Scope {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("work") => Scope::Work,
        _ => Scope::Thread,
    }
}

/// 지금의 범위 — 값은 스위치 등록부가 읽는다(`switches::read`, 이 판은 env 를 프로세스에 한 번).
pub fn scope() -> Scope {
    parse_scope(Some(super::switches::read(
        &super::switches::PROGRESS_SCOPE,
    )))
}

/// 그 에이전트에게 유효한 범위와 출처(시험 범위 값인가) — `agent` 는 서버가 아는 주체(임대의 에이전트)다.
pub fn scope_for(agent: &str) -> (Scope, bool) {
    let r = super::switches::read_traced(&super::switches::PROGRESS_SCOPE, Some(agent));
    (parse_scope(Some(r.value)), r.trial)
}

/// 측정 줄에 그 턴에 적용된 세 스위치 값을 더한다(순수) — `detail.scope`·`detail.workdirOn`·`detail.ladderOn`, 그리고 그 회차의 갈래
/// `detail.n1`([`n1_verdict`])·`detail.n2`([`n2_verdict`]). 하나라도 시험 범위 값이면
/// 시험 표지([`super::switch_trial::TRIAL_MARK`])를 붙인다 — 시험 판정은 그 표지가 있는 줄만 센다.
pub fn traced(
    mut e: measure::Event,
    scope: (Scope, bool),
    workdir: (bool, bool),
    ladder: (bool, bool),
    seen: Option<Seen>,
) -> measure::Event {
    if let Some(Value::Object(d)) = e.detail.as_mut() {
        d.insert("scope".to_owned(), json!(scope.0.as_str()));
        d.insert("workdirOn".to_owned(), json!(workdir.0));
        d.insert("ladderOn".to_owned(), json!(ladder.0));
        // 시험 판정이 세는 두 칸 — 「돌았다」가 아니라 그 스위치가 가른 회차에만 붙는다.
        if let Some(v) = seen.and_then(|s| n1_verdict(scope.0, s)) {
            d.insert("n1".to_owned(), json!(v));
        }
        if let Some(v) = seen.and_then(|s| n2_verdict(workdir.0, s)) {
            d.insert("n2".to_owned(), json!(v));
        }
        if scope.1 || workdir.1 || ladder.1 {
            d.insert(super::switch_trial::TRIAL_MARK.to_owned(), json!(true));
        }
    }
    e
}

/// 신호 C 의 시험 표지(순수) — 고리를 센 줄이고 그 스위치 값이 시험 범위 값이면 붙인다.
pub fn wake_loop_traced(mut e: measure::Event, trial: bool) -> measure::Event {
    if trial && let Some(Value::Object(d)) = e.detail.as_mut() {
        d.insert(super::switch_trial::TRIAL_MARK.to_owned(), json!(true));
    }
    e
}

/// 저장된 지문(`work.loop_mark`) → (스레드 지문, 일 단위 지문). 옛 값은 스레드 지문 하나뿐이다 — 일 단위 쪽은 없다(첫 회차는 진전).
pub fn split_mark(stored: Option<&str>) -> (Option<&str>, Option<&str>) {
    match stored {
        None => (None, None),
        Some(v) => match v.split_once('/') {
            Some((t, w)) => (Some(t), Some(w)),
            None => (Some(v), None),
        },
    }
}

/// 저장할 지문 — 두 범위를 함께 적는다(`스레드/일`). 범위 스위치를 바꿔도 지난 회차와 견줄 값이 남는다.
pub fn stored_mark(s: &State) -> String {
    format!("{}/{}", s.mark, s.mark_work)
}

/// 두 범위에서 각각 「지난 회차 뒤 바뀌었는가」 — (스레드, 일 단위). 측정에만 쓴다(범위 스위치와 무관하게 둘 다 잰다).
pub fn changed_both(s: &State) -> (bool, bool) {
    let (t, w) = split_mark(s.prev_mark.as_deref());
    (
        s.human_since || t.is_none_or(|p| p != s.mark),
        s.human_since || w.is_none_or(|p| p != s.mark_work),
    )
}

/// 지난 회차에 일 단위 지문이 적혀 있었는가 — 없으면(첫 회차, N1 앞 서버가 적은 옛 꼴) 일 단위 「바뀜」은 견줄 값 없이 참이다.
pub fn had_work_mark(s: &State) -> bool {
    split_mark(s.prev_mark.as_deref()).1.is_some()
}

/// 그 범위의 지문으로 센 다음 회차(순수).
pub fn round_in(s: &State, scope: Scope) -> Round {
    let (t, w) = split_mark(s.prev_mark.as_deref());
    let (prev, mark) = match scope {
        Scope::Thread => (t, s.mark.as_str()),
        Scope::Work => (w, s.mark_work.as_str()),
    };
    next_round(s.round, s.idle, prev, mark, s.human_since)
}

/// 제목을 대기 줄에 넣을 꼴로 — 줄바꿈·제어 글자·`@` 를 빼고 80자까지.
pub fn title_for_line(title: &str) -> String {
    let flat: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| *c != '@')
        .collect();
    flat.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect()
}

/// 목적을 가리키는 글자 — 목적 글 링크(없으면 고정 문구)와 제목.
pub fn goal_text(s: &State) -> String {
    let goal = match &s.source_message_id {
        Some(id) => format!("harkroom://message/{id}"),
        None => "이 스레드에서 맡은 일".to_owned(),
    };
    let title = title_for_line(&s.title);
    if title.is_empty() {
        goal
    } else {
        format!("{goal} 「{title}」")
    }
}

/// 대기 줄 본문 — 목적 글 링크·제목·회차·지난 회차 뒤 바뀐 것·끝내는 법. 멘션은 풀리지 않는다(`no_mentions`).
pub fn recall_body(s: &State, r: Round) -> String {
    let goal = goal_text(s);
    format!(
        "서버가 목적을 다시 알림(회차 {}) — 목적: {goal} · 지난 회차 뒤 바뀐 것 {} · \
         끝났으면 message.report 나 objective \"done\", 기다리는 중이면 turn.wake·message.ask·objective \"waiting\", \
         막혔으면 message.fail 로 남긴다",
        r.round,
        if r.changed { "있음" } else { "없음" },
    )
}

/// 미처분 단계를 대기 줄에 붙이는 꼬리(HD2′) — 단계 id 와 꼴만, 없으면 빈 글자. 멘션·링크는 넣지 않는다.
pub fn undisposed_tail(steps: &[(String, Shape)]) -> String {
    if steps.is_empty() {
        return String::new();
    }
    let list: Vec<String> = steps
        .iter()
        .map(|(id, shape)| format!("{}({})", title_for_line(id), shape.as_str()))
        .collect();
    format!(
        " · 처분 안 된 계획 단계: {} — 단계마다 넘기기(agent.call planStepId)·카드(message.ask planStepId)·보류(thread.plan.item hold·reviewAt)·끝 중 하나를 적는다",
        list.join(", ")
    )
}

/// 대기 줄 meta — 보통의 예약 줄(`kind: wake`)에 `loop` 조각을 더한 것. 화면은 예약 대기 줄로 그린다.
pub fn recall_meta(work_id: &str, r: Round, body: &str, wake_at: &str) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("wake"));
    meta.insert(
        "wake".into(),
        json!({
            "wakeAt": wake_at,
            "reason": body,
            // 회차 상한은 없다. `max` 는 옛 앱(`round <= max` 를 요구) 호환으로 이번 회차를 싣는다.
            "loop": { "workId": work_id, "round": r.round, "max": r.round, "changed": r.changed },
        }),
    );
    meta
}

struct Config {
    pool: PgPool,
    /// `on` 일 때만 — 대기 줄을 올릴 글 쓰기 상태.
    post: Option<PostState>,
    /// 헛돎 멈춤을 하는가(`on` 이고 멈춤 권한이 있을 때). 아니면 회차 상한까지 그대로 돈다.
    stall: bool,
    /// 위임받은 작업이 멈출 때 위임자에게 알리는가(FX1b — 멈춤을 하고 알림 권한이 있을 때).
    notice: bool,
}

static CONFIG: OnceLock<Config> = OnceLock::new();

/// 켠다(프로세스에 한 번). `post` 가 있으면 `on`, 없으면 `shadow`. `stall` 은 `on` 에서 헛돎 멈춤을 하는가,
/// `notice` 는 위임받은 작업이 멈출 때 위임자에게 알리는가(멈춤을 할 때만 뜻이 있다).
pub fn enable(pool: PgPool, post: Option<PostState>, stall: bool, notice: bool) {
    let _ = CONFIG.set(Config {
        pool,
        post,
        stall,
        notice: stall && notice,
    });
}

/// 위임자 알림(FX1b)이 켜져 있으면 그 알림을 쓰는 풀 — 꺼져 있으면 `None`. 못 잡힌 위임 감시가 턴이 안 선 위임을 알릴 때 읽는다.
pub fn lead_notice_pool() -> Option<PgPool> {
    let cfg = CONFIG.get()?;
    if !cfg.notice {
        return None;
    }
    cfg.post.as_ref().map(|st| st.write.clone())
}

/// 스위치가 `on` 인데 권한이 모자라 루프가 `on` 으로 서지 못했는가(N8b). 기동 때 한 번 정한다.
static DEMOTED: OnceLock<()> = OnceLock::new();

/// 스위치가 `on` 인데 루프가 `on` 으로 서지 못했다고 적는다(기동 때 한 번, N8b). 그 뒤 턴 끝 판정은 보통 글만으로 뿌리 작업을
/// 닫지 않는다([`close_rule`]) — 운영자는 `on` 을 골랐으므로 몰래 옛 닫기(answered)로 돌아가지 않는다.
pub fn mark_demoted() {
    let _ = DEMOTED.set(());
}

/// 닫기 규칙에 쓸 스위치(순수, N8b). 스위치가 `on` 인데 강등됐으면(`demoted`) `on` 의 닫기 규칙을 쓴다 — 보통 글만으로 닫지 않고
/// `done` 선언·보고·실패·취소로만 닫는다. 아니면 도는 스위치 그대로(`off`·명시한 `shadow` 는 지금 규칙).
pub fn close_rule_for(sw: Switch, demoted: bool) -> Switch {
    if demoted { Switch::On } else { sw }
}

/// [`close_rule_for`] 에 이 프로세스의 강등 여부를 넣은 것.
pub fn close_rule(sw: Switch) -> Switch {
    close_rule_for(sw, DEMOTED.get().is_some())
}

/// 지금 도는 스위치 — 켜지 않았으면 `Off`. 턴 끝 판정이 닫기 규칙을 고를 때 읽는다(강등이면 [`close_rule`] 을 거친다).
pub fn switch() -> Switch {
    match CONFIG.get() {
        None => Switch::Off,
        Some(c) if c.post.is_some() => Switch::On,
        Some(_) => Switch::Shadow,
    }
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    crate::db_trace::kind(e)
}

/// 읽기만 — 작업의 회차 상태. 그 담당의 작업이 아니면 `None`.
pub async fn peek(pool: &PgPool, work_id: &str, agent_id: &str) -> sqlx::Result<Option<State>> {
    let row: Option<StateRow> = sqlx::query_as(STATE_SQL)
        .bind(work_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(state))
}

/// 잠금 아래 다시 읽고, 부를 것이면 회차 칸을 올리고 `loop.recalled` 사건을 남긴다. 서버가 둘이어도 한 번의 턴 끝에 한 번만 오른다
/// (늦은 쪽은 앞 쪽이 건 예약을 보고 물러난다 — 예약 줄은 이 트랜잭션 뒤에 서므로 그 틈의 겹침은 대기 줄 두 개로 남을 수 있다).
/// 회차 수로 멈추지 않는다 — 회차 상한 멈춤(FX2c)은 걷었다(숫자 상한으로 폭주를 막지 않는다). 진전 없음 사다리(V2, [`ladder_for`])가
/// 켜져 있고 멈춤을 할 수 있으면(`stall` = 뿌리 작업인가) 끝 단의 회차는 부르지 않고 [`Step::Stall`] 을 돌려준다([`card_due`]) —
/// 진전 없는 회차 수와 지문만 적고, 카드는 부르는 쪽이 세운다. 꺼져 있으면 계속 다시 부른다.
pub async fn claim(
    pool: &PgPool,
    work_id: &str,
    agent_id: &str,
    lease_id: &str,
    stall: Option<bool>,
    undisposed: bool,
    wake_loop: bool,
) -> sqlx::Result<Option<(State, Result<Round, Step>)>> {
    let mut tx = pool.begin().await?;
    let row: Option<StateRow> = sqlx::query_as(STATE_LOCKED_SQL)
        .bind(work_id)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(s) = row.map(state) else {
        return Ok(None);
    };
    // N2 — 그 턴의 임대 끝내기에 실려 온 작업 폴더 변화. 스위치가 켜져 있으면 진전으로 치고 사건에 남긴다(꺼져 있으면 러너가 뜨지 않아 칸이 비어 있다).
    let workdir = super::workdir_note::get(lease_id);
    // 두 스위치는 그 임대의 에이전트에게 유효한 값으로 읽는다(시험 범위 값은 시험 계정에게만 보인다).
    let scope_now = scope_for(agent_id).0;
    // 신호 C — 예약만 되거는 고리의 회차는 걸린 예약을 보고 물러나지 않고(그 예약이 고리다), 지문이 그대로였던 회차로 센다.
    let by_mark = plan_scoped(&s, undisposed || wake_loop, scope_now)
        .map(|r| if wake_loop { held_round(&s, r) } else { r });
    let planned =
        by_mark.map(|r| with_workdir(r, workdir, super::workdir_note::on_for(agent_id).0));
    if let (Ok(r), Some(root)) = (planned, stall)
        && r.idle >= CARD_IDLE
        && ladder_for(agent_id).0
    {
        let (told, open): (bool, bool) = sqlx::query_as(stall::CARD_READY_SQL)
            .bind(work_id)
            .fetch_one(&mut *tx)
            .await?;
        if open {
            return Ok(Some((s, Err(Step::Wait("ask")))));
        }
        if card_due(r, told, open) {
            let done = sqlx::query(STALL_SQL)
                .bind(work_id)
                .bind(agent_id)
                .bind(r.idle)
                .bind(stored_mark(&s))
                .execute(&mut *tx)
                .await?;
            if done.rows_affected() == 0 {
                return Ok(Some((s, Err(Step::Skip("closed")))));
            }
            let p = json!({
                "round": s.round, "idle": r.idle, "leaseId": lease_id, "root": root,
                "workdir": workdir, "scope": scope_now.as_str(),
            });
            sqlx::query("insert into work_event (work_id, kind, actor_account_id, payload) values ($1::uuid, $2, null::uuid, $3::jsonb)")
                .bind(work_id)
                .bind(stall::EVENT_STALLED)
                .bind(p.to_string())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(Some((s, Err(stall_step(root)))));
        }
    }
    if let Ok(r) = planned {
        let done = sqlx::query(CLAIM_SQL)
            .bind(work_id)
            .bind(agent_id)
            .bind(r.round)
            .bind(r.idle)
            .bind(stored_mark(&s))
            .execute(&mut *tx)
            .await?;
        if done.rows_affected() == 0 {
            return Ok(Some((s, Err(Step::Skip("closed")))));
        }
        // N1 — 두 범위의 진전을 함께 적는다(전/후 수치의 재료). 판정에 쓴 것은 `scope` 쪽이다.
        let (changed_thread, changed_work) = changed_both(&s);
        let p = json!({
            "round": r.round, "idle": r.idle, "changed": r.changed,
            "delaySec": delay_sec(r.idle), "leaseId": lease_id,
            "workdir": workdir, "changedMark": by_mark.map(|m| m.changed).ok(),
            "scope": scope_now.as_str(), "changedThread": changed_thread, "changedWork": changed_work,
            // 전/후 비교에서 거를 두 칸: 사람 글 회차(두 범위가 함께 참이 된다)와, 견줄 일 단위 지문이 없던 회차
            // (첫 회차·옛 꼴 지문 — `changedWork` 가 무조건 참이다).
            "humanSince": s.human_since, "hadWorkMark": had_work_mark(&s),
            "wakeLoop": wake_loop,
        });
        sqlx::query("insert into work_event (work_id, kind, actor_account_id, payload) values ($1::uuid, $2, null::uuid, $3::jsonb)")
            .bind(work_id)
            .bind(EVENT_RECALLED)
            .bind(p.to_string())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(Some((s, planned)))
}

/// 대기 줄 + 예약 행. 줄이 올라갔으면 `true`.
#[allow(clippy::too_many_arguments)]
pub async fn schedule(
    st: &PostState,
    thread: &str,
    agent: &str,
    work_id: &str,
    by: Reminder<'_>,
    s: &State,
    r: Round,
    undisposed: &[(String, Shape)],
) -> sqlx::Result<bool> {
    schedule_with_tail(
        st,
        thread,
        agent,
        work_id,
        by,
        s,
        r,
        &undisposed_tail(undisposed),
    )
    .await
}

/// [`schedule`] 의 몸통 — `by` 는 이 알림을 낳은 것이다(이을 일이 이것으로 갈린다, [`super::wake_origin::recalled`]). 대기 줄 본문 뒤에 붙일 꼬리를 받는다(미처분 단계·닫힌 부름의 보고처 안내).
#[allow(clippy::too_many_arguments)]
pub async fn schedule_with_tail(
    st: &PostState,
    thread: &str,
    agent: &str,
    work_id: &str,
    by: Reminder<'_>,
    s: &State,
    r: Round,
    tail: &str,
) -> sqlx::Result<bool> {
    // EC7 — 처분 안 된 사람 말이 남았으면 그 수를 꼬리에 더한다(읽기 실패면 빼고 올린다).
    let human = match super::mcp::disposal::undisposed(&st.read, thread).await {
        Ok((n, _)) => super::mcp::disposal::recall_tail(n),
        Err(_) => String::new(),
    };
    let body = format!("{}{tail}{human}", recall_body(s, r));
    let wake_at = iso_ms(now_ms() + delay_sec(r.idle) * 1_000);
    let audience = audience_for(&st.write, &s.channel_id).await?.to_json();
    let is_dm = channel_is_dm(&st.write, &s.channel_id).await?;
    let input = PostBody {
        body: body.clone(),
        attachment_ids: Vec::new(),
        thread_root: Some(thread.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta: recall_meta(work_id, r, &body, &wake_at),
        wake: true,
        server_notice: true,
        // CL-4 — 이 줄로 깬 턴의 글이 칸을 잃지 않게 목적 글을 칸 원인으로 준다(원인 고리가 없는 서버 줄이다).
        lane_cause: s.source_message_id.clone(),
        no_mentions: true,
        ..Origin::default()
    };
    let posted = post_in_tx(
        st,
        &s.channel_id,
        agent,
        // 작성자는 담당 에이전트다 — 사람 글 갈래(남의 열린 예약 깨우기·사람 위임 키 잇기)를 타지 않는다.
        true,
        &input,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    let Outcome::Posted { row, .. } = posted else {
        return Ok(false);
    };
    let Some(message) = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
    else {
        return Ok(false);
    };
    let mut conn = st.write.acquire().await?;
    let goal: Option<(Option<String>, Option<String>)> = sqlx::query_as(GOAL_SQL)
        .bind(work_id)
        .fetch_optional(&mut *conn)
        .await?;
    let (source, delegation) = goal.unwrap_or_default();
    let linked = super::wake_origin::recalled(
        &mut conn,
        agent,
        thread,
        by,
        source.as_deref(),
        delegation.as_deref(),
    )
    .await;
    sqlx::query(WAKE_SQL)
        .bind(agent)
        .bind(&s.channel_id)
        .bind(&message)
        .bind(&wake_at)
        .bind(&linked)
        .execute(&mut *conn)
        .await?;
    Ok(true)
}

/// 멈춤 카드의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// 뿌리 작업 — [계속]·[목적 닫기].
    Root,
    /// 넘겨받은 일(V2) — [계속]·[그만두기].
    Delegated,
}

/// 멈추기로 한 회차의 뒷일 — 카드를 세운다. 못 세우면(오류·거절) 같은 회차로 다시 부른다 — 카드도 예약도 없이 남으면 그 일은
/// 아무도 모르게 멈춘다. 돌려주는 값은 카드가 섰는가.
#[allow(clippy::too_many_arguments)]
async fn card_or_recall(
    st: &PostState,
    thread: &str,
    agent: &str,
    work_id: &str,
    by: Reminder<'_>,
    s: &State,
    r: Round,
    card: Card,
    steps: &[(String, Shape)],
) -> sqlx::Result<bool> {
    match post_card(st, thread, agent, work_id, s, r.idle, card).await {
        Ok(true) => return Ok(true),
        Ok(false) => eprintln!("objective loop: stall card refused"),
        Err(e) => eprintln!("objective loop: stall card failed ({})", kind_of(&e)),
    }
    schedule(st, thread, agent, work_id, by, s, r, steps).await?;
    Ok(false)
}

/// 멈추기로 한 회차의 수(순수) — [`claim`] 이 멈출 때 센 것과 같다. 작업 폴더 변화로 구간이 끊기는 회차는 멈춤까지 오지 않는다.
fn stalled_round(s: &State, agent: &str) -> Round {
    round_in(s, scope_for(agent).0)
}

/// 멈춤 카드 — 담당 이름으로 그 스레드에 사람 앞 카드 한 장. 카드가 섰으면 `true`. 원인 사람이 이 글로 알림을 받지 않았으면
/// 카드 푸시를 넣는다(보통 카드와 같은 문장). 원인 사슬은 없다 — 카드의 답이 사람의 행동이다.
/// 넘겨받은 일의 카드(V2)는 본문과 둘째 선택지만 다르다.
pub async fn post_card(
    st: &PostState,
    thread: &str,
    agent: &str,
    work_id: &str,
    s: &State,
    idle: i32,
    card: Card,
) -> sqlx::Result<bool> {
    let audience = audience_for(&st.write, &s.channel_id).await?.to_json();
    let is_dm = channel_is_dm(&st.write, &s.channel_id).await?;
    let mut body = match card {
        Card::Root => stall::card_body(&goal_text(s), idle),
        Card::Delegated => stall::delegated_card_body(&goal_text(s), idle),
    };
    let mut meta = match card {
        Card::Root => stall::card_meta(work_id, s.round, idle),
        Card::Delegated => stall::delegated_card_meta(work_id, s.round, idle),
    };
    // V2 — 「방향 바꿈」 선택지. 스위치가 꺼져 있으면 카드는 전과 같다.
    if stall::redirect_for(agent).0 {
        body = format!("{body} · {}", stall::redirect_tail());
        meta = stall::with_redirect(meta);
    }
    // V7 — 까닭 한 줄. 스위치가 꺼져 있으면 카드는 전과 같다. 마지막 진전 시각을 못 읽으면 까닭만 싣는다.
    if super::plan_hold_marks::on_for(Some(agent)).0 {
        let reason = match card {
            Card::Root => stall::REASON_NO_PROGRESS,
            Card::Delegated => stall::REASON_NO_PROGRESS_TOLD,
        };
        let why: Option<(i64, Option<String>)> = sqlx::query_as(stall::WHY_SQL)
            .bind(work_id)
            .fetch_optional(&st.write)
            .await
            .ok()
            .flatten();
        let (since, lead) = why.map_or((None, None), |(at, lead)| (Some(iso_ms(at)), lead));
        body = format!("{body} · {}", stall::reason_line(reason));
        meta = stall::with_reason(meta, reason, since.as_deref(), lead.as_deref());
    }
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(thread.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let posted = post_in_tx(
        st,
        &s.channel_id,
        agent,
        true,
        &input,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    let Outcome::Posted { row, notified, .. } = posted else {
        return Ok(false);
    };
    let Some(message) = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
    else {
        return Ok(false);
    };
    let to: Option<String> = sqlx::query_scalar(STALL_PUSH_TO_SQL)
        .bind(work_id)
        .fetch_optional(&st.write)
        .await?;
    if let Some(to) = to.filter(|t| !notified.iter().any(|n| n == t)) {
        sqlx::query(super::permission_card::enqueue_ask_push_sql())
            .bind(&to)
            .bind(&message)
            .execute(&st.write)
            .await?;
    }
    Ok(true)
}

/// 한 건의 결과 — 측정에 적는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noted {
    pub step: Step,
    pub round: Option<Round>,
    /// `on` 에서 대기 줄(멈춤이면 카드, 위임받은 작업의 멈춤이면 위임자 알림)이 올라갔는가.
    pub posted: Option<bool>,
    /// 다시 부르는 회차에서 본 진전(두 범위·작업 폴더) — 측정 줄의 `n1`·`n2` 칸의 재료다([`traced`]). 회차가 없으면 `None`.
    pub seen: Option<Seen>,
    /// 사다리(V2)가 이 턴 끝에서 한 일 — `lead`(위임자에게 처음 알림)·`lead_again`(앞 구간에 이어 다시 알림)·`card`(사람 카드)·
    /// `quota`(한도 대기를 기다림으로 읽음). 사다리가 꺼져 있거나 아무것도 안 했으면 `None`.
    pub ladder: Option<&'static str>,
    /// 신호 C — 예약만 되건 턴이면 그 갈래와 연속 횟수(측정 줄의 `wakeLoop`·`wakeLoopN`). 꺼져 있거나 고리가 아니면 `None`.
    pub wake_loop: Option<(WakeLoop, i32)>,
}

/// 한 회차에서 본 진전(순수 값) — 범위 스위치와 무관하게 둘 다 잰 것([`changed_both`])과 작업 폴더 칸.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub changed_thread: bool,
    pub changed_work: bool,
    pub human_since: bool,
    pub had_work_mark: bool,
    /// 그 턴의 작업 폴더 변화(러너가 뜬 값) — 모르면 `None`.
    pub workdir: Option<bool>,
    /// 지문만으로 본 「바뀜」(작업 폴더를 치기 전).
    pub changed_mark: bool,
}

/// [`Seen`] 을 상태에서 뽑는다(순수) — `scope` 는 그 턴에 적용된 범위다.
pub fn seen_of(s: &State, scope: Scope, workdir: Option<bool>) -> Seen {
    let (changed_thread, changed_work) = changed_both(s);
    Seen {
        changed_thread,
        changed_work,
        human_since: s.human_since,
        had_work_mark: had_work_mark(s),
        workdir,
        changed_mark: round_in(s, scope).changed,
    }
}

/// N1 시험의 갈래(순수) — 일 단위 범위(`work`)로 센 회차에서만 뜻이 있다. 사람 글 회차와 견줄 일 단위 지문이 없던 회차는
/// 거른다(둘 다 무조건 「바뀜」이라 가르지 못한다). `held` = 스레드는 움직였는데 이 일은 그대로(옛 범위였다면 진전으로 셌을 회차),
/// `moved` = 이 일이 움직였다.
pub fn n1_verdict(scope: Scope, seen: Seen) -> Option<&'static str> {
    if scope != Scope::Work || seen.human_since || !seen.had_work_mark {
        None
    } else if seen.changed_work {
        Some("moved")
    } else if seen.changed_thread {
        Some("held")
    } else {
        None
    }
}

/// N2 시험의 갈래(순수) — 작업 폴더를 진전에 칠 때(`on`)만 뜻이 있다. `counted` = 지문은 그대로인데 작업 폴더가 달라져 진전으로
/// 친 회차, `flat` = 작업 폴더가 그대로라고 실려 온 회차(칸이 러너에서 서버까지 닿았다는 증거이기도 하다). 칸이 없으면 없음.
pub fn n2_verdict(workdir_on: bool, seen: Seen) -> Option<&'static str> {
    match (workdir_on, seen.workdir) {
        (true, Some(true)) if !seen.changed_mark => Some("counted"),
        (true, Some(false)) => Some("flat"),
        _ => None,
    }
}

/// 측정 한 줄(순수) — id·갈래·수뿐이다(본문·제목은 싣지 않는다).
pub fn event(agent_id: &str, lease_id: &str, j: &Judged, n: Noted, on: bool) -> measure::Event {
    measure::Event {
        kind: KIND_OBJECTIVE_LOOP,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(j.channel_id.clone()),
        thread_root_id: Some(j.thread_root_id.clone()),
        ref_id: Some(lease_id.to_owned()),
        value: Some(i64::from(matches!(n.step, Step::Recall(_)))),
        detail: Some(json!({
            "step": n.step.name(), "why": n.step.why(),
            "round": n.round.map(|r| r.round), "idle": n.round.map(|r| r.idle),
            "delaySec": n.round.map(|r| delay_sec(r.idle)),
            "mode": if on { "on" } else { "shadow" },
            "declared": j.declared.map(Objective::as_str), "capable": j.capable,
            "root": j.target.as_ref().map(|t| t.root), "posted": n.posted,
            "ladder": n.ladder,
            "wakeLoop": n.wake_loop.map(|w| w.0.as_str()), "wakeLoopN": n.wake_loop.map(|w| w.1),
        })),
    }
}

/// 판정 한 건을 루프로 돌린다 — `post` 가 있으면 실제로 다시 부르고(헛돎 멈춤 포함), 없으면 읽기만 한다. 작업이 없거나 이 턴보다
/// 먼저 닫혀 있던 작업이면 `None`.
pub async fn run(
    pool: &PgPool,
    post: Option<&PostState>,
    agent_id: &str,
    lease_id: &str,
    j: &Judged,
) -> sqlx::Result<Option<Noted>> {
    run_opts(pool, post, true, true, agent_id, lease_id, j).await
}

/// [`run`] 에 헛돎 멈춤을 하는가(`stall`)를 더한 것 — `false` 면 `on` 에서도 멈추지 않고 회차 상한까지 다시 부른다.
/// 읽기만 할 때(`post` 없음)는 `stall` 과 상관없이 「멈췄을 것」을 돌려준다. 위임자 알림은 하지 않는다([`run_opts`]).
pub async fn run_with(
    pool: &PgPool,
    post: Option<&PostState>,
    stall: bool,
    agent_id: &str,
    lease_id: &str,
    j: &Judged,
) -> sqlx::Result<Option<Noted>> {
    run_opts(pool, post, stall, false, agent_id, lease_id, j).await
}

/// [`run_with`] 에 위임자 알림을 하는가(`notice`, FX1b)를 더한 것 — 위임받은 작업이 멈출 때(`delegated`·`cap_delegated`) 그 위임의
/// 위임자에게 알림 한 줄을 넣는다. 넣었는가는 [`Noted::posted`] 에 실린다(`notice` 가 꺼져 있으면 `None`).
pub async fn run_opts(
    pool: &PgPool,
    post: Option<&PostState>,
    stall: bool,
    notice: bool,
    agent_id: &str,
    lease_id: &str,
    j: &Judged,
) -> sqlx::Result<Option<Noted>> {
    let Some(t) = &j.target else {
        return Ok(None);
    };
    let Some(h) = holds(pool, &t.work_id, agent_id).await? else {
        return Ok(None);
    };
    if h.closed && !j.closed {
        return Ok(None);
    }
    // HD2′ — 관리자의 뿌리 턴이면 그 스레드 계획판의 미처분 단계를 읽는다. 못 읽으면 처분 없이 지금 규칙대로 간다.
    let undisposed = if t.root && plan_dispose::turn_enabled() {
        match plan_dispose::undisposed_for(pool, &j.thread_root_id, agent_id).await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("objective loop: dispose check skipped ({})", kind_of(&e));
                vec![]
            }
        }
    } else {
        vec![]
    };
    let step = decide_disposing(j, h, !undisposed.is_empty());
    // 시험 범위 값은 그 임대의 에이전트에게만 적용된다(계정은 임대에서 온다).
    let step = ungrounded(
        step,
        j.capable,
        super::mcp::objective::wait_enforced_for(agent_id).0,
    );
    let undisposed = if step == Step::Recall("undisposed") {
        undisposed
    } else {
        vec![]
    };
    let noted = |step, round, posted| {
        Ok(Some(Noted {
            step,
            round,
            posted,
            seen: None,
            ladder: (step == Step::Wait("quota")).then_some("quota"),
            wake_loop: None,
        }))
    };
    let rung = |n: sqlx::Result<Option<Noted>>, ladder: Option<&'static str>| {
        n.map(|o| o.map(|n| Noted { ladder, ..n }))
    };
    // 회차가 선 갈래에만 그 회차에서 본 진전을 붙인다(측정 줄의 `n1`·`n2`).
    let scope_now = scope_for(agent_id).0;
    let workdir_now = super::workdir_note::get(lease_id);
    let seeing = |n: sqlx::Result<Option<Noted>>, s: &State| {
        n.map(|o| {
            o.map(|n| Noted {
                seen: Some(seen_of(s, scope_now, workdir_now)),
                ..n
            })
        })
    };
    // 신호 C — 예약이 걸린 채 끝난 턴. 켜져 있고 사건을 적을 수 있을 때만(`on` + 멈춤 권한) 고리인지 센다.
    if step == Step::Wait("wake")
        && stall
        && let Some(st) = post
        && wake_loop_for(agent_id).0
    {
        match wake_only(
            st, &t.work_id, t.root, notice, agent_id, lease_id, j, h.pr_watch,
        )
        .await
        {
            Ok(Some(n)) => return Ok(Some(n)),
            Ok(None) => {}
            Err(e) => eprintln!("objective loop: wake loop skipped ({})", kind_of(&e)),
        }
    }
    if !matches!(step, Step::Recall(_)) {
        return noted(step, None, None);
    }
    let Some(st) = post else {
        return match peek(pool, &t.work_id, agent_id).await? {
            Some(s) => match plan_scoped(&s, !undisposed.is_empty(), scope_now) {
                Ok(r) => seeing(noted(step, Some(r), None), &s),
                Err(other) => noted(other, None, None),
            },
            None => Ok(None),
        };
    };
    match claim(
        &st.write,
        &t.work_id,
        agent_id,
        lease_id,
        stall.then_some(t.root),
        !undisposed.is_empty(),
        false,
    )
    .await?
    {
        Some((s, Err(Step::Stall(why)))) => {
            let card = if t.root { Card::Root } else { Card::Delegated };
            let r = stalled_round(&s, agent_id);
            let posted = match card_or_recall(
                st,
                &j.thread_root_id,
                agent_id,
                &t.work_id,
                Reminder::TurnEnd(lease_id),
                &s,
                r,
                card,
                &undisposed,
            )
            .await
            {
                Ok(p) => p,
                Err(e) => {
                    eprintln!(
                        "objective loop: recall after stall card failed ({})",
                        kind_of(&e)
                    );
                    false
                }
            };
            rung(
                noted(Step::Stall(why), None, Some(posted)),
                posted.then_some("card"),
            )
        }
        Some((s, Ok(r))) => {
            let posted = match schedule(
                st,
                &j.thread_root_id,
                agent_id,
                &t.work_id,
                Reminder::TurnEnd(lease_id),
                &s,
                r,
                &undisposed,
            )
            .await
            {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("objective loop: schedule failed ({})", kind_of(&e));
                    false
                }
            };
            if posted {
                plan_dispose::note_woken(&st.write, &j.thread_root_id, &undisposed).await;
            }
            // 넘겨받은 일을 글 없이 끝낸 첫 턴 — 다시 부르면서 위임자에게도 바로 알린다(작업 하나에 한 번).
            if notice
                && stall::silent_notice_due(t.root, j.facts.posted_any)
                && let Err(e) =
                    stall::notify_lead_silent(&st.write, &t.work_id, agent_id, lease_id).await
            {
                eprintln!(
                    "objective loop: silent lead notice failed ({})",
                    kind_of(&e)
                );
            }
            // V2 — 진전 없는 구간마다 한 번 위임자에게 알린다. 같은 구간에 이미 알렸으면 아무것도 하지 않는다.
            let mut told = None;
            if notice && lead_due(t.root, r) && ladder_for(agent_id).0 {
                match stall::notify_lead_streak(&st.write, &t.work_id, agent_id, lease_id, r.idle)
                    .await
                {
                    Ok(again) => told = again.map(|a| if a { "lead_again" } else { "lead" }),
                    Err(e) => eprintln!("objective loop: lead notice failed ({})", kind_of(&e)),
                }
            }
            rung(seeing(noted(step, Some(r), Some(posted)), &s), told)
        }
        Some((_, Err(other))) => noted(other, None, None),
        None => Ok(None),
    }
}

/// 신호 C — 예약이 걸린 채 끝난 턴이 「예약만 되거는 고리」인지 세고, [`WAKE_LOOP_FROM`] 번째부터 사다리에 올린다.
/// 고리가 아니면(예약으로 깬 턴이 아니다·한도 대기) `None` — 부르는 쪽이 전처럼 기다림으로 적는다.
/// - 턴마다 [`EVENT_WAKE_ONLY`] 사건 한 줄(횟수·지문·갈래)을 남긴다. 감시 예약·PR 감시가 걸린 일은 세기만 한다.
/// - 올리는 회차는 **다시 부르지 않는다** — 담당이 건 예약이 이미 그 턴을 깨운다. 회차 칸만 올리고([`claim`] 의 `wake_loop`),
///   사다리 스위치([`ladder_for`])가 켜진 에이전트면 위임자 알림·사람 카드를 사다리 그대로 세운다. 꺼져 있으면 세기만 한다.
/// - 카드를 못 세우면 같은 회차로 다시 부른다([`card_or_recall`]) — 카드도 알림도 없이 남지 않게.
#[allow(clippy::too_many_arguments)]
async fn wake_only(
    st: &PostState,
    work_id: &str,
    root: bool,
    notice: bool,
    agent_id: &str,
    lease_id: &str,
    j: &Judged,
    pr_watch: bool,
) -> sqlx::Result<Option<Noted>> {
    let Some(s) = peek(&st.write, work_id, agent_id).await? else {
        return Ok(None);
    };
    if s.closed || s.plan_closed {
        return Ok(None);
    }
    type Row = (bool, bool, bool, Option<i32>, Option<String>, bool);
    let row: Option<Row> = sqlx::query_as(WAKE_LOOP_SQL)
        .bind(work_id)
        .bind(agent_id)
        .bind(&j.cause_message_id)
        .fetch_optional(&st.write)
        .await?;
    let Some((woke_by_wake, watch, quota, n, mark, human_since)) = row else {
        return Ok(None);
    };
    let facts = WakeFacts {
        woke_by_wake,
        watch,
        quota,
        last: n.zip(mark),
        human_since,
    };
    let scope_now = scope_for(agent_id).0;
    let mark_now = match scope_now {
        Scope::Thread => s.mark.as_str(),
        Scope::Work => s.mark_work.as_str(),
    };
    let Some((kind, n)) = wake_loop(&facts, pr_watch, mark_now) else {
        return Ok(None);
    };
    // 사다리가 꺼진 에이전트의 고리는 세기만 한다 — 올릴 사다리가 없다.
    let kind = if kind == WakeLoop::Ladder && !ladder_for(agent_id).0 {
        WakeLoop::Counted
    } else {
        kind
    };
    let p = json!({ "n": n, "mark": mark_now, "as": kind.as_str(), "leaseId": lease_id });
    sqlx::query("insert into work_event (work_id, kind, actor_account_id, payload) values ($1::uuid, $2, null::uuid, $3::jsonb)")
        .bind(work_id)
        .bind(EVENT_WAKE_ONLY)
        .bind(p.to_string())
        .execute(&st.write)
        .await?;
    let waiting = |round, ladder| Noted {
        step: Step::Wait("wake"),
        round,
        posted: None,
        seen: None,
        ladder,
        wake_loop: Some((kind, n)),
    };
    if kind != WakeLoop::Ladder {
        return Ok(Some(waiting(None, None)));
    }
    match claim(
        &st.write,
        work_id,
        agent_id,
        lease_id,
        Some(root),
        false,
        true,
    )
    .await?
    {
        Some((s, Err(Step::Stall(why)))) => {
            let card = if root { Card::Root } else { Card::Delegated };
            let r = held_round(&s, stalled_round(&s, agent_id));
            let posted = card_or_recall(
                st,
                &j.thread_root_id,
                agent_id,
                work_id,
                Reminder::TurnEnd(lease_id),
                &s,
                r,
                card,
                &[],
            )
            .await?;
            Ok(Some(Noted {
                step: Step::Stall(why),
                round: None,
                posted: Some(posted),
                seen: None,
                ladder: posted.then_some("card"),
                wake_loop: Some((kind, n)),
            }))
        }
        Some((_, Ok(r))) => {
            let mut told = None;
            if notice && lead_due(root, r) {
                match stall::notify_lead_streak(&st.write, work_id, agent_id, lease_id, r.idle)
                    .await
                {
                    Ok(again) => told = again.map(|a| if a { "lead_again" } else { "lead" }),
                    Err(e) => eprintln!("objective loop: lead notice failed ({})", kind_of(&e)),
                }
            }
            Ok(Some(waiting(Some(r), told)))
        }
        // 열린 멈춤 카드(`ask`)·그 사이 닫힘 — 세기는 했다.
        Some((_, Err(_))) | None => Ok(Some(waiting(None, None))),
    }
}

/// 턴 끝 판정이 판정을 적은 뒤 부른다. 꺼져 있으면 아무것도 하지 않는다. 실패는 로그 한 줄(오류 갈래만)로 삼킨다.
pub async fn after_judged(agent_id: &str, lease_id: &str, j: &Judged) {
    let Some(cfg) = CONFIG.get() else { return };
    match run_opts(
        &cfg.pool,
        cfg.post.as_ref(),
        cfg.stall,
        cfg.notice,
        agent_id,
        lease_id,
        j,
    )
    .await
    {
        Ok(Some(n)) => measure::record(wake_loop_traced(
            traced(
                event(agent_id, lease_id, j, n, cfg.post.is_some()),
                scope_for(agent_id),
                super::workdir_note::on_for(agent_id),
                ladder_for(agent_id),
                n.seen,
            ),
            n.wake_loop.is_some() && wake_loop_for(agent_id).1,
        )),
        Ok(None) => {}
        Err(e) => eprintln!("objective loop: skipped ({})", kind_of(&e)),
    }
}

/// 턴 없이 훑어서 부르는 알림이 회차 사건의 임대 자리에 적는 글자. 이을 일은 이 글자가 아니라 [`Reminder`] 로 정한다.
const SWEEP_PLAN: &str = "plan.dispose";
const SWEEP_REPORT_TO: &str = "call.reportTo";

/// 관리자가 그 스레드에서 맡은 열린 뿌리 작업(가장 최근 것).
pub const ROOT_WORK_SQL: &str = "select id::text from work where parent_id is null and closed_at is null \
      and thread_root_id = $1::uuid and assignee_account_id = $2::uuid order by created_at desc limit 1";

/// 훑기 깨움(HD3′) — 턴 밖에서 미처분 단계가 새로 생긴 계획의 관리자를 그 뿌리 작업의 목적 루프 길로 한 번 부른다(턴 끝 검사와 같은
/// 회차·간격·헛돎 멈춤을 탄다). 목적 루프가 `on` 이고 턴 끝 검사가 켜졌을 때만. 열린 뿌리 작업이 없으면 부르지 않는다
/// (뿌리가 닫힌 스레드의 미처분은 그림자 `rootClosed` 로만 센다). 실패는 로그 한 줄로 삼킨다.
pub async fn sweep_recall(root: &str, manager: &str, steps: &[(String, Shape)]) {
    let Some(cfg) = CONFIG.get() else { return };
    let Some(st) = cfg.post.as_ref() else { return };
    if !plan_dispose::turn_enabled() {
        return;
    }
    let work: Option<String> = match sqlx::query_scalar(ROOT_WORK_SQL)
        .bind(root)
        .bind(manager)
        .fetch_optional(&cfg.pool)
        .await
    {
        Ok(w) => w,
        Err(e) => {
            eprintln!("objective loop: sweep recall skipped ({})", kind_of(&e));
            return;
        }
    };
    let Some(work) = work else { return };
    let claimed = claim(
        &st.write,
        &work,
        manager,
        SWEEP_PLAN,
        cfg.stall.then_some(true),
        true,
        false,
    )
    .await;
    let res = match claimed {
        Ok(Some((s, Ok(r)))) => {
            match schedule(st, root, manager, &work, Reminder::Sweep, &s, r, steps).await {
                Ok(posted) => {
                    if posted {
                        plan_dispose::note_woken(&st.write, root, steps).await;
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Ok(Some((s, Err(Step::Stall(_))))) => {
            let r = stalled_round(&s, manager);
            card_or_recall(
                st,
                root,
                manager,
                &work,
                Reminder::Sweep,
                &s,
                r,
                Card::Root,
                steps,
            )
            .await
            .map(|_| ())
        }
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = res {
        eprintln!("objective loop: sweep recall failed ({})", kind_of(&e));
    }
}

/// P4 보고처 목적 다시 부르기 — 닫힌 부름(`team_delegation.notified_at` 이 찍힌 것)의 보고처 스레드에서 위임자가 맡은 열린 뿌리
/// 작업을 목적 루프 길로 한 번 부른다(결정 4). 닫힌 지 [`REPORT_TO_GRACE_SEC`] 가 지나도록 위임자가 그 보고처에 아무 글도 쓰지
/// 않았고, 그곳에서 도는 턴도 없을 때만 — 그 사이에 결말로 깬 턴이 보고처에 보고했으면 부르지 않는다.
/// 닫힘의 갈래(보고·실패·위임자가 닫음·기한 idle/max_age)를 가리지 않는다 — 모두 `notified_at` 을 찍는다. 그래서 기한이 조용히
/// 닫은 부름(깨움이 없던 것)도 여기서 보고처의 위임자가 깨어난다.
/// 단, 담당 전부가 **대체**(`closed_reason = 'superseded'`)로 닫힌 부름은 뺀다 — 같은 위임자가 새로 넘긴 위임이 그 일을 이어받았으니
/// 옛 부름으로 보고처를 다시 부르면 이미 대체된 일을 두 번 부른다. 담당 하나라도 대체 밖의 결말(보고·실패 등)이 있으면 그대로 부른다.
/// 부름 하나에 한 번 — 작업 사건 [`EVENT_REPORT_TO`](`payload.callId`)를 먼저 적고 부른다. 걸린 예약이 있으면 회차 계획이 물러난다
/// ([`plan`] 의 `wake`). 보고처는 부를 때 검사(볼 수 있는 채널의 스레드 머리)를 지난 값이고, 대기 줄은 위임자 이름으로
/// [`post_in_tx`] 로 선다. 멤버·가시성 관문은 `post_in_tx` 가 아니라 세우기 직전의 `channel_visible`(위임자, 줄이 서는 채널) 한 줄이다.
pub const REPORT_TO_GRACE_SEC: i32 = 3 * 60;
/// 닫힌 지 이보다 오래된 부름은 보지 않는다(기동 직후 옛 부름을 한꺼번에 줍지 않게).
pub const REPORT_TO_MAX_AGE_SEC: i32 = 60 * 60;
/// 한 번 훑을 때 보는 부름 수 상한.
pub const REPORT_TO_BATCH: i64 = 20;
/// 보고처 다시 부르기를 적는 작업 사건(부름 하나에 한 번).
pub const EVENT_REPORT_TO: &str = "loop.reportTo";

/// 보고처 목적을 다시 부를 닫힌 부름 — `$1` 유예 초, `$2` 나이 상한 초, `$3` 줄 수.
/// 돌려주는 칸: 부름 id, 위임자, 보고처 채널, 보고처 스레드, 그 스레드에서 위임자가 맡은 가장 최근 열린 뿌리 작업.
pub const REPORT_TO_DUE_SQL: &str = "select d.id::text, d.lead_account_id::text, w.channel_id::text, \
            d.report_to_root_id::text, w.id::text \
       from team_delegation d \
       join lateral (select rw.id, rw.channel_id from work rw where rw.parent_id is null and rw.closed_at is null \
                        and rw.thread_root_id = d.report_to_root_id and rw.channel_id = d.report_to_channel_id \
                        and rw.assignee_account_id = d.lead_account_id \
                      order by rw.created_at desc limit 1) w on true \
      where d.report_to_root_id is not null and d.notified_at is not null \
        and d.notified_at <= now() - ($1::int * interval '1 second') \
        and d.notified_at > now() - ($2::int * interval '1 second') \
        and not exists (select 1 from team_delegation_item i where i.delegation_id = d.id and i.outcome is null) \
        and exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                      and i.closed_reason is distinct from 'superseded') \
        and not exists (select 1 from work_event e where e.work_id = w.id and e.kind = 'loop.reportTo' \
                          and e.payload->>'callId' = d.id::text) \
        and not exists (select 1 from message m where m.thread_root_id = d.report_to_root_id \
                          and m.author_id = d.lead_account_id and m.deleted_at is null and m.created_at >= d.notified_at) \
        and not exists (select 1 from secret_turn_lease tl where tl.agent_id = d.lead_account_id \
                          and tl.thread_root_id = d.report_to_root_id and tl.ended_at is null and tl.expires_at > now()) \
      order by d.notified_at limit $3";

/// 부름 하나에 한 번 — 이미 적혔으면 0줄.
const REPORT_TO_MARK_SQL: &str = "insert into work_event (work_id, kind, actor_account_id, payload) \
     select $1::uuid, 'loop.reportTo', null::uuid, jsonb_build_object('callId', $2::text) \
      where not exists (select 1 from work_event e where e.work_id = $1::uuid and e.kind = 'loop.reportTo' \
                          and e.payload->>'callId' = $2::text)";

/// 보고처 대기 줄 꼬리 — 닫힌 부름의 결과를 이 스레드에 보고하라는 안내. 링크는 부름 id 를 그대로 싣지 않는다(글 id 가 아니다).
pub fn report_to_tail() -> &'static str {
    " · 이 스레드로 보고하기로 한 부름(agent.call)이 닫혔다 — 그 결과를 이 스레드에 보고한다(message.report)"
}

/// [`REPORT_TO_DUE_SQL`] 한 줄.
type ReportToRow = (String, String, String, String, String);

/// 기한 루프가 15초마다 부른다. 목적 루프가 `on` 이 아니면 아무것도 하지 않는다. 실패는 로그 한 줄로 삼킨다.
pub async fn sweep_report_to() {
    let Some(cfg) = CONFIG.get() else { return };
    let Some(st) = cfg.post.as_ref() else { return };
    let due: Vec<ReportToRow> = match sqlx::query_as(REPORT_TO_DUE_SQL)
        .bind(REPORT_TO_GRACE_SEC)
        .bind(REPORT_TO_MAX_AGE_SEC)
        .bind(REPORT_TO_BATCH)
        .fetch_all(&st.write)
        .await
    {
        Ok(d) => d,
        Err(e) => {
            eprintln!("objective loop: report-to sweep skipped ({})", kind_of(&e));
            return;
        }
    };
    for (call, lead, channel, root, work) in due {
        if let Err(e) = recall_report_to(st, cfg.stall, &call, &lead, &channel, &root, &work).await
        {
            eprintln!("objective loop: report-to recall failed ({})", kind_of(&e));
        }
    }
}

/// 부름 하나 — 표지를 적고(이미 있으면 물러난다), 회차를 잡아 대기 줄을 세운다. 멈출 회차면 멈춤 카드(뿌리 작업이다).
async fn recall_report_to(
    st: &PostState,
    stall: bool,
    call: &str,
    lead: &str,
    channel: &str,
    root: &str,
    work: &str,
) -> sqlx::Result<()> {
    // 보고처는 부를 때 검사를 지났지만 그 뒤 채널에서 빠졌을 수 있다 — 지금 볼 수 있는 채널일 때만 그 스레드에 줄을 세운다.
    // `channel` 은 줄이 실제로 서는 작업 행의 채널이다(SQL 이 보고처 채널과 같은 것만 집는다). 이 한 줄이 관문이다 —
    // 뒤의 `post_in_tx` 는 스레드 머리가 그 채널 것인지만 보고 멤버는 보지 않는다.
    // 못 보면 표지를 적지 않고 물러난다(나이 상한이 지나면 더 보지 않는다).
    if !super::msg_read::channel_visible(&st.write, lead, channel).await? {
        return Ok(());
    }
    let marked = sqlx::query(REPORT_TO_MARK_SQL)
        .bind(work)
        .bind(call)
        .execute(&st.write)
        .await?;
    if marked.rows_affected() == 0 {
        return Ok(());
    }
    match claim(
        &st.write,
        work,
        lead,
        SWEEP_REPORT_TO,
        stall.then_some(true),
        false,
        false,
    )
    .await?
    {
        Some((s, Ok(r))) => {
            schedule_with_tail(
                st,
                root,
                lead,
                work,
                Reminder::ReportTo(call),
                &s,
                r,
                report_to_tail(),
            )
            .await?;
        }
        Some((s, Err(Step::Stall(_)))) => {
            let r = stalled_round(&s, lead);
            card_or_recall(
                st,
                root,
                lead,
                work,
                Reminder::ReportTo(call),
                &s,
                r,
                Card::Root,
                &[],
            )
            .await?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::turn_end_judge::Target;
    use crate::core::work_shadow::judge;

    const NONE: Facts = Facts {
        posted_report: false,
        posted_fail: false,
        open_ask: false,
        scheduled_wake: false,
        sub_delegation_open: false,
        posted_any: false,
        turn_canceled: false,
    };

    fn judged(f: Facts, root: bool, declared: Option<Objective>, capable: bool) -> Judged {
        let verdict = judge(f);
        Judged {
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            cause_message_id: "m".into(),
            facts: f,
            verdict,
            target: Some(Target {
                work_id: "w".into(),
                root,
                via: "routed".into(),
            }),
            close: None,
            overlap: false,
            closed: false,
            skip: None,
            declared,
            capable,
        }
    }

    #[test]
    fn ungrounded_recalls_only_a_declared_wait_when_enforced() {
        let w = Step::Wait("declared");
        assert_eq!(ungrounded(w, true, true), Step::Recall("no_basis"));
        // 스위치가 꺼져 있거나 끝 선언을 모르는 러너의 턴이면 그대로.
        assert_eq!(ungrounded(w, true, false), w);
        assert_eq!(ungrounded(w, false, true), w);
        // 근거가 있는 기다림·끝·건너뜀·다른 다시 부름은 건드리지 않는다.
        for s in [
            Step::Wait("ask"),
            Step::Wait("wake"),
            Step::Wait("sub_delegation"),
            Step::Wait("open_child"),
            Step::Wait("pr_watch"),
            Step::Wait("live_turn"),
            Step::Wait("pending_message"),
            Step::Wait("open_under"),
            Step::Close("declared"),
            Step::Skip("no_caps"),
            Step::Recall("silent"),
            Step::Recall("undisposed"),
        ] {
            assert_eq!(ungrounded(s, true, true), s, "{s:?}");
        }
    }

    #[test]
    fn report_to_sweep_reads_closed_calls_once() {
        // 닫힌 부름만(열린 담당이 없고 notified_at 이 찍힌 것), 유예·나이 창, 부름 하나에 한 번(표지), 위임자가 이미 보고처에 썼거나
        // 그곳에서 턴이 돌면 뺀다. 담당 전부가 대체로 닫힌 부름도 뺀다(P0).
        for needle in [
            "d.report_to_root_id is not null and d.notified_at is not null",
            "d.notified_at <= now() - ($1::int",
            "d.notified_at > now() - ($2::int",
            "i.outcome is null",
            "i.closed_reason is distinct from 'superseded'",
            "e.kind = 'loop.reportTo'",
            "m.author_id = d.lead_account_id and m.deleted_at is null and m.created_at >= d.notified_at",
            "tl.ended_at is null and tl.expires_at > now()",
            "rw.assignee_account_id = d.lead_account_id",
            "rw.channel_id = d.report_to_channel_id",
            "select d.id::text, d.lead_account_id::text, w.channel_id::text",
        ] {
            assert!(REPORT_TO_DUE_SQL.contains(needle), "{needle}");
        }
        assert!(REPORT_TO_MARK_SQL.contains("'loop.reportTo'"));
        assert!(REPORT_TO_MARK_SQL.contains("where not exists"));
        assert_eq!(EVENT_REPORT_TO, "loop.reportTo");
        assert!(report_to_tail().contains("message.report"));
        assert!(!report_to_tail().contains('@'));
    }

    #[test]
    fn switch_is_off_unless_shadow_or_on() {
        assert_eq!(parse_switch(None), Switch::Off);
        assert_eq!(parse_switch(Some("")), Switch::Off);
        assert_eq!(parse_switch(Some("true")), Switch::Off);
        assert_eq!(parse_switch(Some(" Shadow ")), Switch::Shadow);
        assert_eq!(parse_switch(Some("ON")), Switch::On);
        // 이 시험 프로세스는 켜지 않는다.
        assert_eq!(switch(), Switch::Off);
    }

    #[test]
    fn demoted_on_keeps_on_close_rule() {
        let answered = Facts {
            posted_any: true,
            ..NONE
        };
        let silent = judge(answered);
        // 강등이 아니면 도는 스위치 그대로 — off·명시한 shadow 는 보통 글로 닫는다.
        for sw in [Switch::Off, Switch::Shadow, Switch::On] {
            assert_eq!(close_rule_for(sw, false), sw);
        }
        // `on` 을 골랐는데 강등됐으면(읽기 권한 부족으로 off, 쓰기 권한 부족으로 shadow) 보통 글만으로는 닫지 않는다.
        for sw in [Switch::Off, Switch::Shadow] {
            let rule = close_rule_for(sw, true);
            assert_eq!(rule, Switch::On);
            assert_eq!(close_for(rule, answered, silent, None), None);
            assert_eq!(
                close_for(rule, answered, silent, Some(Objective::Done)).map(|c| c.by),
                Some("declared")
            );
        }
        // 이 시험 프로세스는 강등을 적지 않는다.
        assert_eq!(close_rule(Switch::Shadow), Switch::Shadow);
    }

    #[test]
    fn close_rule_changes_only_when_on() {
        let answered = Facts {
            posted_any: true,
            ..NONE
        };
        let silent = judge(answered);
        for sw in [Switch::Off, Switch::Shadow] {
            assert_eq!(
                close_for(sw, answered, silent, None).map(|c| c.by),
                Some("answered")
            );
            // 꺼져 있으면 선언은 닫기에 닿지 않는다.
            assert_eq!(
                close_for(sw, NONE, judge(NONE), Some(Objective::Done)),
                None
            );
        }
        // 켜지면 보통 글로는 닫지 않는다 — 선언이 있어야 닫는다.
        assert_eq!(close_for(Switch::On, answered, silent, None), None);
        assert_eq!(
            close_for(Switch::On, answered, silent, Some(Objective::Waiting)),
            None
        );
        assert_eq!(
            close_for(Switch::On, answered, silent, Some(Objective::Done)),
            Some(Close {
                by: "declared",
                state: "done"
            })
        );
        assert_eq!(
            close_for(Switch::On, NONE, judge(NONE), Some(Objective::Done)).map(|c| c.by),
            Some("declared")
        );
        // 보고·실패·취소는 그대로 닫는다.
        let report = Facts {
            posted_report: true,
            posted_any: true,
            ..NONE
        };
        assert_eq!(
            close_for(Switch::On, report, judge(report), None).map(|c| c.by),
            Some("report")
        );
        // 기다리는 판정은 `done` 선언이 있어도 닫지 않는다.
        let asking = Facts {
            open_ask: true,
            posted_any: true,
            ..NONE
        };
        assert_eq!(
            close_for(Switch::On, asking, judge(asking), Some(Objective::Done)),
            None
        );
    }

    #[test]
    fn decide_table() {
        let h = Holds::default();
        let answered = Facts {
            posted_any: true,
            ..NONE
        };
        let d = |f, root, declared, capable, h| decide(&judged(f, root, declared, capable), h);
        // 선언 없는 턴 — 아는 러너면 다시 부르고, 모르는 러너면 루프에 넣지 않는다.
        assert_eq!(d(answered, true, None, true, h), Step::Recall("answered"));
        assert_eq!(d(NONE, true, None, true, h), Step::Recall("silent"));
        assert_eq!(d(answered, true, None, false, h), Step::Skip("no_caps"));
        // 선언.
        let done = Some(Objective::Done);
        let waiting = Some(Objective::Waiting);
        assert_eq!(d(answered, true, done, true, h), Step::Close("declared"));
        assert_eq!(
            d(answered, false, done, true, h),
            Step::Recall("unreported")
        );
        assert_eq!(d(answered, false, done, false, h), Step::Skip("no_caps"));
        assert_eq!(d(answered, true, waiting, true, h), Step::Wait("declared"));
        assert_eq!(
            d(answered, false, waiting, false, h),
            Step::Wait("declared")
        );
        // 매듭·판정이 가른 기다림은 선언·표지보다 먼저다.
        let f = |edit: fn(&mut Facts)| {
            let mut x = NONE;
            edit(&mut x);
            x
        };
        assert_eq!(
            d(f(|x| x.posted_report = true), true, None, false, h),
            Step::Close("report")
        );
        assert_eq!(
            d(f(|x| x.posted_fail = true), true, None, true, h),
            Step::Close("fail")
        );
        assert_eq!(
            d(f(|x| x.turn_canceled = true), true, None, true, h),
            Step::Close("canceled")
        );
        assert_eq!(
            d(f(|x| x.open_ask = true), true, done, true, h),
            Step::Wait("ask")
        );
        assert_eq!(
            d(f(|x| x.scheduled_wake = true), true, None, true, h),
            Step::Wait("wake")
        );
        assert_eq!(
            d(f(|x| x.sub_delegation_open = true), true, None, true, h),
            Step::Wait("sub_delegation")
        );
        // 근거가 있으면 `done` 선언이 있어도 기다린다.
        for (holds, want) in [
            (
                Holds {
                    open_child: true,
                    pr_watch: true,
                    live_turn: true,
                    ..h
                },
                "open_child",
            ),
            (
                Holds {
                    pr_watch: true,
                    live_turn: true,
                    ..h
                },
                "pr_watch",
            ),
            (
                Holds {
                    live_turn: true,
                    ..h
                },
                "live_turn",
            ),
        ] {
            assert_eq!(d(answered, true, done, true, holds), Step::Wait(want));
        }
        let mut j = judged(answered, true, None, true);
        j.skip = Some(Skip::PendingMessage);
        assert_eq!(decide(&j, h), Step::Wait("pending_message"));
        // N9c — 보고는 냈지만 목적 아래 열린 것이 남아 판정이 닫지 않았다 → 기다림. 실패·취소는 그대로 끝이다.
        let reported = Facts {
            posted_report: true,
            posted_any: true,
            ..NONE
        };
        let mut j = judged(reported, true, None, true);
        assert_eq!(decide(&j, h), Step::Close("report"));
        j.skip = Some(Skip::OpenUnder);
        assert_eq!(decide(&j, h), Step::Wait("open_under"));
        let failed = Facts {
            posted_fail: true,
            posted_any: true,
            ..NONE
        };
        let mut j = judged(failed, true, None, true);
        j.skip = Some(Skip::OpenUnder);
        assert_eq!(decide(&j, h), Step::Close("fail"));
    }

    #[test]
    fn work_folder_change_counts_as_progress_only_when_switched_on() {
        let idle = Round {
            round: 4,
            idle: 3,
            changed: false,
        };
        let moved = Round {
            round: 4,
            idle: 0,
            changed: true,
        };
        // 켜짐 + 그 턴 동안 작업 폴더가 달라졌다 → 진전(간격이 2분으로 돌아간다). 회차 수는 그대로다.
        assert_eq!(with_workdir(idle, Some(true), true), moved);
        assert_eq!(
            delay_sec(with_workdir(idle, Some(true), true).idle),
            DELAYS_SEC[0]
        );
        // 꺼짐·달라지지 않음·모름 → 그대로.
        for (workdir, on) in [
            (Some(true), false),
            (Some(false), true),
            (None, true),
            (None, false),
        ] {
            assert_eq!(with_workdir(idle, workdir, on), idle, "{workdir:?} {on}");
        }
        // 이미 진전인 회차는 건드리지 않는다.
        assert_eq!(with_workdir(moved, Some(true), true), moved);
        assert_eq!(with_workdir(moved, Some(false), true), moved);
    }

    #[test]
    fn rounds_back_off_and_reset() {
        assert_eq!(
            [0, 1, 2, 3, 9, -1].map(delay_sec),
            [120, 600, 1800, 3600, 3600, 120]
        );
        // 첫 회차 — 지난 지문이 없다.
        assert_eq!(
            next_round(0, 0, None, "a", false),
            Round {
                round: 1,
                idle: 0,
                changed: true
            }
        );
        // 지문이 같으면 진전 없는 회차가 쌓이고, 바뀌면 0 으로.
        assert_eq!(
            next_round(1, 0, Some("a"), "a", false),
            Round {
                round: 2,
                idle: 1,
                changed: false
            }
        );
        assert_eq!(next_round(2, 1, Some("a"), "a", false).idle, 2);
        assert_eq!(
            next_round(5, 3, Some("a"), "b", false),
            Round {
                round: 6,
                idle: 0,
                changed: true
            }
        );
        // 상한 없음 — 회차가 아무리 쌓여도 다시 부른다. 사람 글이 있으면 1 부터 다시.
        assert_eq!(next_round(1_000, 4, Some("a"), "a", false).round, 1_001);
        assert_eq!(
            next_round(i32::MAX, 4, Some("a"), "a", false).round,
            i32::MAX
        );
        assert_eq!(
            next_round(1_000, 4, Some("a"), "a", true),
            Round {
                round: 1,
                idle: 0,
                changed: true
            }
        );
    }

    #[test]
    fn idle_rounds_keep_recalling_without_a_stall_cap() {
        // 첫 턴 끝 → 회차 1(진전). 그 뒤 진전 없는 턴 끝이 아무리 이어져도 다시 부른다(멈춤 상한 없음).
        let mut r = next_round(0, 0, None, "a", false);
        for idle in 1..=50 {
            r = next_round(r.round, r.idle, Some("a"), "a", false);
            assert_eq!((r.round, r.idle, r.changed), (idle + 1, idle, false));
        }
        let mut s = st();
        s.round = 1_000;
        s.idle = 1_000;
        s.prev_mark = Some(s.mark.clone());
        assert_eq!(plan(&s).map(|r| (r.round, r.idle)), Ok((1_001, 1_001)));
        // 진전(지문이 바뀜)·사람 글이면 진전 칸이 0 으로.
        assert_eq!(next_round(r.round, r.idle, Some("a"), "b", false).idle, 0);
        assert_eq!(next_round(r.round, 9, Some("a"), "a", true).idle, 0);
        assert_eq!(cap_step(true), Step::Stall("cap_card"));
        assert_eq!(cap_step(false), Step::Stall("cap_delegated"));
        assert_eq!(
            (cap_step(true).name(), cap_step(false).why()),
            ("stall", "cap_delegated")
        );
        assert_eq!(stall_step(true), Step::Stall("card"));
        assert_eq!(stall_step(false), Step::Stall("delegated"));
        assert_eq!(
            (stall_step(true).name(), stall_step(true).why()),
            ("stall", "card")
        );
        // 멈춤은 열린 내 작업의 진전 칸·지문만 — 회차·부른 때·상태·닫힘은 그대로.
        assert!(STALL_SQL.contains("assignee_account_id = $2::uuid and closed_at is null"));
        for col in ["loop_round", "loop_recalled_at", "state =", "closed_at ="] {
            assert!(!STALL_SQL.contains(col), "{col}");
        }
        assert!(STALL_PUSH_TO_SQL.contains("a.kind = 'human'"));
    }

    fn st() -> State {
        State {
            closed: false,
            round: 1,
            idle: 0,
            prev_mark: Some("a".into()),
            human_since: false,
            pending_wake: false,
            mark: "a".into(),
            channel_id: "c".into(),
            source_message_id: Some("00000000-0000-4000-8000-000000000001".into()),
            title: "배포  확인\n@someone 에게".into(),
            plan_closed: false,
            mark_work: "a".into(),
        }
    }

    #[test]
    fn closed_plan_skips_the_recall_even_for_undisposed_rounds() {
        let mut s = st();
        s.plan_closed = true;
        assert_eq!(plan(&s), Err(Step::Skip("plan_closed")));
        assert_eq!(plan_with(&s, true), Err(Step::Skip("plan_closed")));
        // 작업이 닫힌 것이 앞이다.
        s.closed = true;
        assert_eq!(plan(&s), Err(Step::Skip("closed")));
    }

    #[test]
    fn undisposed_steps_outrank_waits_but_not_knots_turns_or_unread() {
        let h = Holds::default();
        let wake = Facts {
            scheduled_wake: true,
            ..NONE
        };
        let ask = Facts {
            open_ask: true,
            ..NONE
        };
        let report = Facts {
            posted_report: true,
            ..NONE
        };
        let d = |f, root, declared, capable, h, u| {
            decide_disposing(&judged(f, root, declared, capable), h, u)
        };
        let recall = Step::Recall("undisposed");
        // 상관없는 예약·카드·`waiting`·`done` 선언·하위 작업·PR 감시로는 빠져나가지 못한다.
        assert_eq!(d(wake, true, None, true, h, true), recall);
        assert_eq!(d(ask, true, None, true, h, true), recall);
        assert_eq!(
            d(NONE, true, Some(Objective::Waiting), true, h, true),
            recall
        );
        assert_eq!(d(NONE, true, Some(Objective::Done), true, h, true), recall);
        let child = Holds {
            open_child: true,
            pr_watch: true,
            ..h
        };
        assert_eq!(d(NONE, true, None, true, child, true), recall);
        // 미처분이 없으면 지금 규칙 그대로.
        assert_eq!(d(wake, true, None, true, h, false), Step::Wait("wake"));
        // 매듭·도는 턴·닫힌 작업·위임받은 작업·끝 선언을 모르는 러너는 앞선다.
        assert_eq!(d(report, true, None, true, h, true), Step::Close("report"));
        let live = Holds {
            live_turn: true,
            ..h
        };
        assert_eq!(
            d(NONE, true, None, true, live, true),
            Step::Wait("live_turn")
        );
        let closed = Holds { closed: true, ..h };
        assert_ne!(d(NONE, true, None, true, closed, true), recall);
        assert_eq!(d(wake, false, None, true, h, true), Step::Wait("wake"));
        assert_eq!(d(NONE, true, None, false, h, true), Step::Skip("no_caps"));
        let mut j = judged(NONE, true, None, true);
        j.skip = Some(Skip::PendingMessage);
        assert_eq!(decide_disposing(&j, h, true), Step::Wait("pending_message"));
    }

    #[test]
    fn undisposed_round_ignores_a_pending_wake_but_not_close() {
        let mut s = st();
        s.pending_wake = true;
        assert_eq!(plan_with(&s, false), Err(Step::Wait("wake")));
        assert_eq!(plan_with(&s, true).map(|r| r.round), Ok(2));
        s.closed = true;
        assert_eq!(plan_with(&s, true), Err(Step::Skip("closed")));
        let mut s = st();
        s.round = 20;
        assert_eq!(plan_with(&s, true).map(|r| r.round), Ok(21));
    }

    #[test]
    fn undisposed_tail_lists_ids_and_shapes_only() {
        assert_eq!(undisposed_tail(&[]), "");
        let t = undisposed_tail(&[
            ("s3".into(), Shape::Startable),
            ("s@9\n".into(), Shape::ReviewDue),
        ]);
        assert!(t.contains("s3(startable)"), "{t}");
        assert!(t.contains("s9(review_due)"), "{t}");
        assert!(!t.contains('@') && !t.contains('\n'), "{t}");
        assert!(t.contains("planStepId") && t.contains("reviewAt"), "{t}");
    }

    #[test]
    fn plan_steps_aside_for_closed_work_and_a_pending_wake_only() {
        assert_eq!(plan(&st()).map(|r| r.round), Ok(2));
        let mut s = st();
        s.pending_wake = true;
        assert_eq!(plan(&s), Err(Step::Wait("wake")));
        s.closed = true;
        assert_eq!(plan(&s), Err(Step::Skip("closed")));
        let mut s = st();
        s.round = 20;
        assert_eq!(plan(&s).map(|r| r.round), Ok(21));
    }

    #[test]
    fn wait_line_names_the_goal_the_round_and_how_to_end() {
        let s = st();
        let r = Round {
            round: 3,
            idle: 1,
            changed: false,
        };
        let body = recall_body(&s, r);
        assert!(body.starts_with("서버가 목적을 다시 알림(회차 3)"));
        assert!(body.contains("harkroom://message/00000000-0000-4000-8000-000000000001"));
        assert!(body.contains("「배포 확인 someone 에게」"));
        assert!(body.contains("바뀐 것 없음"));
        for how in [
            "message.report",
            "objective \"done\"",
            "turn.wake",
            "message.fail",
        ] {
            assert!(body.contains(how), "{how}");
        }
        assert!(!body.contains('@') && !body.contains('\n'));
        let mut bare = st();
        bare.source_message_id = None;
        bare.title = String::new();
        let body = recall_body(&bare, Round { changed: true, ..r });
        assert!(body.contains("목적: 이 스레드에서 맡은 일 ·") && body.contains("바뀐 것 있음"));
        assert_eq!(title_for_line(&"가".repeat(200)).chars().count(), 80);

        let meta = recall_meta("w1", r, &body, "2026-01-01T00:02:00.000Z");
        assert_eq!(meta["kind"], "wake");
        assert_eq!(meta["wake"]["loop"]["workId"], "w1");
        assert_eq!(meta["wake"]["loop"]["round"], 3);
        assert_eq!(meta["wake"]["loop"]["changed"], false);
        assert_eq!(meta["wake"]["wakeAt"], "2026-01-01T00:02:00.000Z");
    }

    #[test]
    fn progress_mark_counts_the_assignee_posts_but_not_server_lines() {
        for needle in [
            "am.author_id = w.assignee_account_id",
            "am.kind = 'user' and am.deleted_at is null",
            "not (am.meta ? 'wake') and not (am.meta ? 'loopStall')",
            // 러너가 꺼진 동안 서버가 담당 이름으로 세우는 stale 알림(`loops/stale.rs`, meta kind failure)은 진전이 아니다.
            "coalesce(am.meta->>'kind', '') <> 'failure'",
        ] {
            assert!(STATE_SQL.contains(needle), "{needle}");
        }
        // 본문은 지문에 그대로 들어가지 않는다 — 일 단위 지문이 「서로 다른 본문 수」를 세려고 접은 값(md5)만 본다.
        assert_eq!(STATE_SQL.matches("am.body").count(), 1);
        assert!(STATE_SQL.contains("count(distinct md5(am.body))"));
    }

    #[test]
    fn work_scoped_mark_is_narrowed_to_this_works_turns() {
        for needle in [
            // 글: 이 작업에 남은 턴 끝 판정의 원인 글과 같은 원인 글을 가진 것만.
            "te.work_id = w.id and te.kind = 'turn.judged'",
            "te.payload->>'causeMessageId' = am.cause_message_id::text",
            // 계획판: 담당이 이 작업의 턴(원인 글)에서 고친 단계 기록만.
            "pe.root_id = w.thread_root_id and pe.account_id = w.assignee_account_id",
            "te.payload->>'causeMessageId' = pe.cause_message_id::text",
            // PR 감시: 이 작업의 위임에 붙은 것만.
            "s.delegation_id is not distinct from w.delegation_id",
        ] {
            assert!(STATE_SQL.contains(needle), "{needle}");
        }
        // 단계 내용·담당 칸으로는 거르지 않는다(남이 고친 것이 섞인다).
        assert!(!STATE_SQL.contains("st->>'assigneeId'"));
        assert!(STATE_LOCKED_SQL.ends_with(" for update of w"));
    }

    #[test]
    fn scope_is_thread_unless_work() {
        assert_eq!(parse_scope(None), Scope::Thread);
        assert_eq!(parse_scope(Some("on")), Scope::Thread);
        assert_eq!(parse_scope(Some(" Work ")), Scope::Work);
        assert_eq!(
            (Scope::Thread.as_str(), Scope::Work.as_str()),
            ("thread", "work")
        );
    }

    #[test]
    fn stored_mark_keeps_both_scopes_and_reads_the_old_shape() {
        assert_eq!(split_mark(None), (None, None));
        // 옛 값(스레드 지문 하나) — 일 단위 쪽은 없어 첫 회차는 진전이다.
        assert_eq!(split_mark(Some("abc")), (Some("abc"), None));
        assert_eq!(split_mark(Some("abc/def")), (Some("abc"), Some("def")));
        let mut s = st();
        s.mark_work = "w".into();
        assert_eq!(stored_mark(&s), "a/w");

        // 옆 일이 움직였다: 스레드 지문은 바뀌고 일 단위 지문은 그대로 — 범위에 따라 진전이 갈린다.
        s.prev_mark = Some("old/w".into());
        assert_eq!(changed_both(&s), (true, false));
        assert_eq!(
            (
                round_in(&s, Scope::Thread).idle,
                round_in(&s, Scope::Work).idle
            ),
            (0, 1)
        );
        // 이 일이 움직였다.
        s.prev_mark = Some("a/old".into());
        assert_eq!(changed_both(&s), (false, true));
        assert_eq!(
            (
                round_in(&s, Scope::Thread).idle,
                round_in(&s, Scope::Work).idle
            ),
            (1, 0)
        );
        // 사람 글은 두 범위 모두 진전이고 1 부터 다시 센다.
        s.prev_mark = Some("a/w".into());
        s.human_since = true;
        assert_eq!(changed_both(&s), (true, true));
        assert_eq!(round_in(&s, Scope::Work).round, 1);
        // 옛 값에서 넘어온 첫 회차 — 스레드 범위는 예전 판정 그대로, 일 단위는 진전.
        s.human_since = false;
        s.prev_mark = Some("a".into());
        assert_eq!(changed_both(&s), (false, true));
        // 그 회차는 견줄 일 단위 지문이 없던 회차다 — 전/후 수치에서 뺀다.
        assert!(!had_work_mark(&s));
        s.prev_mark = Some("a/w".into());
        assert!(had_work_mark(&s));
        s.prev_mark = None;
        assert!(!had_work_mark(&s));
    }

    #[test]
    fn caps_keep_only_the_known_mark() {
        assert_eq!(
            parse_caps(&json!({ "caps": ["objective"] })),
            vec!["objective"]
        );
        assert_eq!(
            parse_caps(&json!({ "caps": ["x", "objective", 1] })),
            vec!["objective"]
        );
        for bad in [
            json!({}),
            json!({ "caps": "objective" }),
            json!({ "caps": ["Objective"] }),
            json!({ "caps": [["objective"]] }),
            json!({ "caps": vec!["x"; 17] }),
        ] {
            assert!(parse_caps(&bad).is_empty(), "{bad}");
        }
    }

    /// FX1a — 건너뜀 알림은 루프가 실제로 다시 부르고 그 임대의 러너가 표지를 올렸을 때만.
    #[test]
    fn covers_only_when_on_and_the_runner_knows_objectives() {
        let caps = parse_caps(&json!({ "caps": ["objective"] }));
        assert!(covers(Switch::On, &caps));
        for sw in [Switch::Off, Switch::Shadow] {
            assert!(!covers(sw, &caps), "{sw:?}");
        }
        assert!(!covers(Switch::On, &[]));
        assert!(!covers(Switch::On, &parse_caps(&json!({ "caps": ["x"] }))));
        // 이 시험 프로세스는 루프를 켜지 않는다 — 알림은 실리지 않는다.
        assert!(!covers(switch(), &caps));
    }

    #[test]
    fn statements_stay_inside_the_assignee_and_the_turn() {
        // 선언은 임대의 원인 글과 같은 것만 — 두 길 모두.
        assert!(DECLARED_SQL.contains("e.payload->>'causeMessageId' = l.cause_message_id::text"));
        assert!(DECLARED_SQL.contains("m.meta->>'objectiveCause' = l.cause_message_id::text"));
        assert!(DECLARED_SQL.contains("where id = $1::uuid and agent_id = $2::uuid"));
        assert!(!DECLARED_SQL.contains("token"));
        for s in [STATE_SQL, CLAIM_SQL] {
            assert!(s.contains("assignee_account_id = $2::uuid"), "{s}");
        }
        assert!(STATE_LOCKED_SQL.ends_with("for update of w"));
        // 회차 올리기는 열린 작업의 회차 칸만 — 상태·닫힘은 건드리지 않는다.
        assert!(CLAIM_SQL.contains("closed_at is null"));
        assert!(!CLAIM_SQL.contains("state =") && !CLAIM_SQL.contains("closed_at = "));
        assert!(LOOP_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        assert!(
            LOOP_ON_PRIVILEGES
                .iter()
                .all(|(t, _)| t.starts_with("work.loop_") || *t == "agent_wake")
        );
    }

    /// 신호 C — 예약으로 깬 턴이 지문 그대로 예약만 되건 것을 세고 4번째부터 올린다. 지문·사람 글이 0 으로 돌리고,
    /// 감시·PR 감시는 세기만, 한도 대기·예약으로 깨지 않은 턴은 고리가 아니다.
    #[test]
    fn wake_loop_counts_and_climbs_from_the_fourth() {
        let f = |last: Option<(i32, &str)>| WakeFacts {
            woke_by_wake: true,
            watch: false,
            quota: false,
            last: last.map(|(n, m)| (n, m.to_owned())),
            human_since: false,
        };
        assert_eq!(
            wake_loop(&f(None), false, "m"),
            Some((WakeLoop::Counted, 1))
        );
        assert_eq!(
            wake_loop(&f(Some((2, "m"))), false, "m"),
            Some((WakeLoop::Counted, 3))
        );
        assert_eq!(
            wake_loop(&f(Some((3, "m"))), false, "m"),
            Some((WakeLoop::Ladder, 4))
        );
        assert_eq!(
            wake_loop(&f(Some((9, "m"))), false, "m"),
            Some((WakeLoop::Ladder, 10))
        );
        // 지문이 바뀌었거나 사람 글이 있었으면 처음부터.
        assert_eq!(
            wake_loop(&f(Some((9, "old"))), false, "m"),
            Some((WakeLoop::Counted, 1))
        );
        let human = WakeFacts {
            human_since: true,
            ..f(Some((9, "m")))
        };
        assert_eq!(wake_loop(&human, false, "m"), Some((WakeLoop::Counted, 1)));
        // 빼는 예약 — 횟수는 센다.
        let watch = WakeFacts {
            watch: true,
            ..f(Some((5, "m")))
        };
        assert_eq!(wake_loop(&watch, false, "m"), Some((WakeLoop::Watch, 6)));
        assert_eq!(
            wake_loop(&f(Some((5, "m"))), true, "m"),
            Some((WakeLoop::PrWatch, 6))
        );
        // 고리가 아닌 것.
        let quota = WakeFacts {
            quota: true,
            ..f(Some((5, "m")))
        };
        assert_eq!(wake_loop(&quota, false, "m"), None);
        let called = WakeFacts {
            woke_by_wake: false,
            ..f(Some((5, "m")))
        };
        assert_eq!(wake_loop(&called, false, "m"), None);
        assert_eq!(WAKE_LOOP_FROM, 4);
        assert!(WAKE_LOOP_SQL.contains("'loop.wake_only'") && EVENT_WAKE_ONLY == "loop.wake_only");
        // 걸린 예약은 턴 끝 판정([`STATE_SQL`])과 같은 범위로 본다 — 다른 스레드에 걸고 이 스레드로 보고하는 예약도 든다.
        assert!(WAKE_LOOP_SQL.contains("km.meta->'wake'->'reportTo'->>'threadRootId'"));
        // 사람이 멈춤 카드에서 이어 가라고 한 뒤([계속]·[방향 바꿈])에는 그 앞의 횟수를 잇지 않는다.
        assert!(
            WAKE_LOOP_SQL.contains("r.kind = 'loop.resumed'")
                && stall::EVENT_RESUMED == "loop.resumed"
        );
    }

    /// 신호 C 의 회차 — 저장된 지문이 낡아 「바뀜」으로 읽혀도 진전 없는 첫 회차다. 사람 글 회차는 그대로 1 부터.
    #[test]
    fn held_round_reads_a_stale_mark_as_no_progress() {
        let changed = Round {
            round: 3,
            idle: 0,
            changed: true,
        };
        let s = |human| State {
            closed: false,
            round: 2,
            idle: 0,
            prev_mark: None,
            human_since: human,
            pending_wake: true,
            mark: "a".into(),
            channel_id: "c".into(),
            source_message_id: None,
            title: "t".into(),
            plan_closed: false,
            mark_work: "b".into(),
        };
        assert_eq!(
            held_round(&s(false), changed),
            Round {
                round: 3,
                idle: LEAD_IDLE,
                changed: false
            }
        );
        assert_eq!(held_round(&s(true), changed), changed);
        let flat = Round {
            round: 5,
            idle: 2,
            changed: false,
        };
        assert_eq!(held_round(&s(false), flat), flat);
        // 시험 표지는 시험 범위 값일 때만.
        let e = || measure::Event {
            kind: KIND_OBJECTIVE_LOOP,
            account_id: None,
            channel_id: None,
            thread_root_id: None,
            ref_id: None,
            value: None,
            detail: Some(json!({})),
        };
        assert_eq!(
            wake_loop_traced(e(), true).detail.unwrap()[crate::core::switch_trial::TRIAL_MARK],
            true
        );
        assert!(
            wake_loop_traced(e(), false)
                .detail
                .unwrap()
                .get(crate::core::switch_trial::TRIAL_MARK)
                .is_none()
        );
    }

    #[test]
    fn measure_line_carries_ids_and_branches_only() {
        let j = judged(NONE, true, Some(Objective::Waiting), true);
        let n = Noted {
            step: Step::Recall("silent"),
            round: Some(Round {
                round: 2,
                idle: 1,
                changed: false,
            }),
            posted: Some(true),
            seen: None,
            ladder: None,
            wake_loop: None,
        };
        let e = event("a", "l", &j, n, true);
        assert_eq!((e.kind, e.value), (KIND_OBJECTIVE_LOOP, Some(1)));
        let d = e.detail.unwrap();
        assert_eq!(d["step"], "recall");
        assert_eq!(d["why"], "silent");
        assert_eq!(d["round"], 2);
        assert_eq!(d["delaySec"], 600);
        assert_eq!(d["mode"], "on");
        assert_eq!(d["declared"], "waiting");
        let w = event(
            "a",
            "l",
            &j,
            Noted {
                step: Step::Wait("ask"),
                round: None,
                posted: None,
                seen: None,
                ladder: None,
                wake_loop: None,
            },
            false,
        );
        assert_eq!(w.value, Some(0));
        assert_eq!(w.detail.unwrap()["mode"], "shadow");
    }

    /// SW4 — N1·N2 갈래는 그 스위치가 가른 회차에만 붙는다(「돌았다」만으로는 붙지 않는다).
    #[test]
    fn trial_verdicts_mark_only_the_rounds_the_switch_decided() {
        let seen = |t, w, human, had, workdir, mark| Seen {
            changed_thread: t,
            changed_work: w,
            human_since: human,
            had_work_mark: had,
            workdir,
            changed_mark: mark,
        };
        // N1 — 일 단위 범위에서만, 사람 글 회차·견줄 지문 없던 회차는 거른다.
        let held = seen(true, false, false, true, None, false);
        let moved = seen(true, true, false, true, None, true);
        assert_eq!(n1_verdict(Scope::Work, held), Some("held"));
        assert_eq!(n1_verdict(Scope::Work, moved), Some("moved"));
        assert_eq!(n1_verdict(Scope::Thread, held), None);
        assert_eq!(n1_verdict(Scope::Thread, moved), None);
        assert_eq!(
            n1_verdict(Scope::Work, seen(true, true, true, true, None, true)),
            None
        );
        assert_eq!(
            n1_verdict(Scope::Work, seen(true, true, false, false, None, true)),
            None
        );
        assert_eq!(
            n1_verdict(Scope::Work, seen(false, false, false, true, None, false)),
            None
        );
        // N2 — 켜져 있을 때만, 지문이 이미 바뀐 회차는 작업 폴더가 가른 것이 아니다.
        let touched = seen(false, false, false, true, Some(true), false);
        let flat = seen(false, false, false, true, Some(false), false);
        assert_eq!(n2_verdict(true, touched), Some("counted"));
        assert_eq!(n2_verdict(true, flat), Some("flat"));
        assert_eq!(n2_verdict(false, touched), None);
        assert_eq!(n2_verdict(false, flat), None);
        assert_eq!(
            n2_verdict(true, seen(true, true, false, true, Some(true), true)),
            None
        );
        assert_eq!(
            n2_verdict(true, seen(false, false, false, true, None, false)),
            None
        );
        // 측정 줄 — 갈래가 있을 때만 칸이 생긴다.
        let base = || measure::Event {
            kind: KIND_OBJECTIVE_LOOP,
            detail: Some(json!({ "step": "recall" })),
            ..Default::default()
        };
        let e = traced(
            base(),
            (Scope::Work, true),
            (true, true),
            (false, false),
            Some(held),
        );
        let d = e.detail.as_ref().unwrap();
        assert_eq!((&d["n1"], d.get("n2")), (&json!("held"), None));
        let e = traced(
            base(),
            (Scope::Thread, false),
            (true, true),
            (false, false),
            Some(touched),
        );
        let d = e.detail.as_ref().unwrap();
        assert_eq!((d.get("n1"), &d["n2"]), (None, &json!("counted")));
        let e = traced(
            base(),
            (Scope::Thread, false),
            (false, false),
            (false, false),
            Some(touched),
        );
        let d = e.detail.as_ref().unwrap();
        assert!(d.get("n1").is_none() && d.get("n2").is_none());
    }

    /// SW4 — 측정 줄은 그 턴에 적용된 두 스위치 값을 싣고, 시험 범위 값이었을 때만 시험 표지가 붙는다.
    #[test]
    fn traced_event_carries_the_applied_values_and_the_trial_mark() {
        let base = || measure::Event {
            kind: KIND_OBJECTIVE_LOOP,
            detail: Some(json!({ "step": "recall" })),
            ..Default::default()
        };
        let plain = traced(
            base(),
            (Scope::Thread, false),
            (false, false),
            (false, false),
            None,
        );
        let d = plain.detail.as_ref().unwrap();
        assert_eq!(
            (&d["scope"], &d["workdirOn"]),
            (&json!("thread"), &json!(false))
        );
        assert!(d.get("trial").is_none());
        let by_scope = traced(
            base(),
            (Scope::Work, true),
            (false, false),
            (false, false),
            None,
        );
        let d = by_scope.detail.as_ref().unwrap();
        assert_eq!((&d["scope"], &d["trial"]), (&json!("work"), &json!(true)));
        let by_workdir = traced(
            base(),
            (Scope::Thread, false),
            (true, true),
            (false, false),
            None,
        );
        let d = by_workdir.detail.as_ref().unwrap();
        assert_eq!((&d["workdirOn"], &d["trial"]), (&json!(true), &json!(true)));
    }

    /// V2 — 위임자가 먼저, 그다음 사람. 단은 간격 표의 칸이다.
    #[test]
    fn the_ladder_tells_the_lead_first_and_the_person_at_the_last_delay() {
        let r = |idle| Round {
            round: 9,
            idle,
            changed: idle == 0,
        };
        assert!(!lead_due(false, r(0)));
        assert!(lead_due(false, r(1)) && lead_due(false, r(5)));
        assert!(!lead_due(true, r(5)), "뿌리 작업에는 위임자가 없다");
        assert_eq!(delay_sec(CARD_IDLE), *DELAYS_SEC.last().unwrap());
        assert!(delay_sec(CARD_IDLE - 1) < delay_sec(CARD_IDLE));
        assert!(!card_due(r(CARD_IDLE - 1), true, false));
        assert!(card_due(r(CARD_IDLE), true, false));
        assert!(!card_due(r(CARD_IDLE), false, false), "위임자가 먼저다");
        assert!(
            !card_due(r(CARD_IDLE), true, true),
            "열린 카드가 있으면 또 세우지 않는다"
        );
    }

    /// V2 — 한도 대기는 실패가 아니라 기다림이고, 뿌리 작업을 닫지 않는다. 보통 실패·보고·취소는 그대로다.
    #[test]
    fn a_quota_wait_is_a_wait_and_never_closes_the_work() {
        use crate::core::turn_end_judge::verdict_for;
        let f = Facts {
            posted_fail: true,
            posted_any: true,
            scheduled_wake: true,
            ..NONE
        };
        let mut j = judged(f, true, None, true);
        assert_eq!(decide(&j, Holds::default()), Step::Close("fail"));
        j.verdict = verdict_for(f, true);
        assert_eq!(decide(&j, Holds::default()), Step::Wait("quota"));
        assert_eq!(close_for(Switch::On, f, j.verdict, None), None);
        assert_eq!(verdict_for(f, false), Verdict::Settled);
        for g in [
            Facts {
                posted_report: true,
                ..f
            },
            Facts {
                turn_canceled: true,
                ..f
            },
        ] {
            assert_eq!(verdict_for(g, true), Verdict::Settled);
        }
    }

    /// V2 — 사다리 값이 시험 범위에서 왔으면 측정 줄에 시험 표지가 붙는다.
    #[test]
    fn the_ladder_value_marks_the_line() {
        let base = measure::Event {
            kind: KIND_OBJECTIVE_LOOP,
            detail: Some(json!({ "step": "stall", "ladder": "card" })),
            ..Default::default()
        };
        let e = traced(
            base,
            (Scope::Work, false),
            (false, false),
            (true, true),
            None,
        );
        let d = e.detail.unwrap();
        assert_eq!((&d["ladderOn"], &d["trial"]), (&json!(true), &json!(true)));
        assert_eq!(d["ladder"], "card");
    }
}
