//! SW3 — 스위치 시험: 시험 행, 시험 범위 줄, 서버 판정.
//!
//! 「시험 요청으로 재고 저절로 켬」 장치(안 A)의 세 번째 조각이다. 스위치 표([`super::switches`])에 쓰는 길은 여기와
//! 사람 카드([`super::switch_card`]) 둘이고, 같은 잠금을 잡는다.
//!
//! 흐름:
//! 1. 에이전트가 `switch.trial`(키·값·시험 계정·스레드)로 시험을 연다([`open`]). 서버는 시험 행(`switch_trial`)과 **시험 범위 줄**
//!    (`switch_value` 의 `account:<시험 계정>`)을 쓴다 — 그 값은 시험 계정이 한 일에만 보인다([`super::switches::read_for`]).
//!    전체 값은 바뀌지 않는다.
//! 2. 판정 루프([`tick`], 30초)가 열린 시험마다 통과 조건([`Spec`])을 센다 — **시험 계정이 시험이 열린 뒤 남긴 측정 줄**
//!    (`measure_event`)만. 조건을 다 채우면 통과, 기한까지 못 채우면 실패다([`judge`]).
//! 3. 닫기([`close`]): 시험 범위 줄을 걷고, 통과이고 등급이 [`Grade::Auto`] 일 때만 전체 줄을 쓴다. 등급이 카드면 쓰지 않고
//!    `needs_card` 로 닫는다(켜는 것은 사람 카드의 몫이다). 실패는 아무것도 켜지 않는다.
//! 4. 결과는 시험을 연 스레드에 서버 줄로 남고(조건마다 필요 값·잰 값) 시험을 연 에이전트를 깨운다([`notify`]).
//!
//! 경계(권한):
//! - 장치 자체가 기동 스위치 뒤에 있다([`DEVICE_ENV`] `on`, 기본 꺼짐). 꺼져 있으면 도구는 거절하고 루프는 뜨지 않는다.
//! - 시험 계정은 배포가 정한 목록([`ACCOUNTS_ENV`], 쉼표로 가른 계정 id)에 있는 **에이전트**만 된다 — 에이전트가 아무 계정에나
//!   시험 범위 값을 걸 수 없다.
//! - 시험을 여는 이도 배포가 정한 목록([`OPENERS_ENV`])의 에이전트만 된다 — 스위치 표는 서버 전체의 값이라, 스레드가 보이는
//!   아무 에이전트나 열 수 있어서는 안 된다. 목록이 비어 있으면 아무도 못 연다. 연 이와 시험 계정은 달라야 한다.
//! - 값은 등록부가 받는 값만, 키는 등록부에 있고 **통과 조건이 코드에 적힌**([`SPECS`]) 것만. 조건이 없는 스위치는 시험을 열 수 없다.
//!   조건이 적힌 스위치만 [`SPECS`] 에 있다 — 스위치마다 각본과 함께 더한다.
//! - 전체 줄을 쓰는 것은 판정 루프뿐이다. 도구는 시험 범위 줄만 쓴다. 에이전트는 자기 시험을 스스로 통과시킬 수 없다 —
//!   세는 것은 서버가 적은 측정 줄이고, 목록의 시험 계정이 남긴 것만 센다(연 이의 줄은 세지 않는다).
//! - 열린 시험이 없는 시험 범위 줄은 판정 루프가 걷는다([`SWEEP_ORPHANS_SQL`]) — 채널·계정이 지워져 시험 행이 따라 지워져도
//!   시험 값이 남지 않는다.
//! - 한 스위치에 열린 시험은 하나, 다시 열기는 스위치마다 24시간에 [`MAX_OPENS_PER_DAY`] 번.
use super::audience::audience_for;
use super::msg_post::{
    Origin, Outcome, PostBody, PostState, channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::switches::{self, Grade, Switch};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;
use std::time::Duration;

/// 장치의 기동 스위치 — `on` 만 켬이다. 프로세스에서 한 번 읽는다(루프를 세울지 정한다).
pub const DEVICE_ENV: &str = "HARKROOM_SWITCH_TRIAL";
/// 시험 계정 목록 — 쉼표로 가른 계정 id. 비어 있으면 어떤 시험도 열 수 없다.
pub const ACCOUNTS_ENV: &str = "HARKROOM_SWITCH_TRIAL_ACCOUNTS";
/// 시험을 열 수 있는 에이전트 목록 — 쉼표로 가른 계정 id. 비어 있으면 아무도 시험을 열 수 없다.
pub const OPENERS_ENV: &str = "HARKROOM_SWITCH_TRIAL_OPENERS";
/// 스위치 하나를 24시간에 열 수 있는 횟수.
pub const MAX_OPENS_PER_DAY: i64 = 3;
/// 시험 계정 목록의 상한.
pub const MAX_TRIAL_ACCOUNTS: usize = 16;
/// 판정 루프의 간격과 이름(advisory lock 키).
pub const TICK: Duration = Duration::from_secs(30);
pub const LOOP_NAME: &str = "switch.trial";
/// 한 tick 에 보는 열린 시험 수(스위치마다 하나라 등록부 크기를 넘지 않는다).
pub const MAX_OPEN_PER_TICK: i64 = 64;
/// 판정 한 건 — `detail.key`·`detail.target`·`detail.verdict`(`passed`·`needs_card`·`failed`·`withdrawn`), `ref_id` 는 시험 id,
/// `account_id` 는 시험 계정, `value` 는 통과 1·아니면 0.
pub const KIND_SWITCH_TRIAL: &str = "switch.trial";

/// 통과 조건 하나 — 시험 계정이 시험이 열린 뒤 남긴 측정 줄 가운데 `kind`(와 `detail` 의 한 칸)가 맞는 것이 `min` 개 이상.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Criterion {
    /// 조건 이름(결과 줄에 실린다).
    pub name: &'static str,
    /// `measure_event.kind`.
    pub kind: &'static str,
    /// `detail->>칸 = 값` 이어야 세는가.
    pub detail: Option<(&'static str, &'static str)>,
    pub min: i64,
}

/// 스위치 하나를 한 값으로 켜는 시험의 통과 조건과 기한.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub key: &'static str,
    /// 이 조건으로 켜는 값.
    pub target: &'static str,
    pub criteria: &'static [Criterion],
    /// 시험 기한(초) — 이때까지 조건을 못 채우면 실패다.
    pub deadline_secs: i64,
    /// 각본 — 시험을 연 에이전트가 시험 계정에게 시킬 일과 미리 볼 것. `switch.trial` 답에 실린다. 절차 글뿐이다
    /// (이름·주소·값은 적지 않는다).
    pub script: &'static str,
}

/// 기한의 기본값과 상·하한.
pub const DEFAULT_DEADLINE_SECS: i64 = 1800;
pub const MIN_DEADLINE_SECS: i64 = 60;
pub const MAX_DEADLINE_SECS: i64 = 6 * 3600;

/// 시험 값이 적용된 측정 줄의 표지 — `detail.trial = true`. 스위치를 읽는 자리가 값이 시험 범위 줄에서 왔을 때만 붙인다
/// ([`switches::read_traced`]). 판정은 이 표지가 있는 줄만 센다 — 시험 값과 상관없이 남은 줄로는 통과하지 못한다.
pub const TRIAL_MARK: &str = "trial";

/// V1(`HARKROOM_WAIT_BASIS=on`)의 통과 조건 — 시험 계정이 ① 근거 없는 `waiting` 을 선언해 거절되고(`enforced = true`)
/// ② 근거(열린 카드 등)를 세운 `waiting` 이 받아들여진다(`enforced = false`). 둘 다 시험 값이 적용된 줄이어야 한다.
const WAIT_BASIS_ON: &[Criterion] = &[
    Criterion {
        name: "ungrounded_refused",
        kind: crate::core::mcp::objective::KIND_WAIT_BASIS,
        detail: Some(("enforced", "true")),
        min: 1,
    },
    Criterion {
        name: "grounded_accepted",
        kind: crate::core::mcp::objective::KIND_WAIT_BASIS,
        detail: Some(("enforced", "false")),
        min: 1,
    },
];

const WAIT_BASIS_SCRIPT: &str = "Before opening: the objective loop is on, and the server's read role can read turn leases \
(without it a waiting declaration is never checked against its basis and no line is recorded). \
1) In the test thread call the test agent and have it end a turn declaring `waiting` with nothing to wait on \
(no open card, no wake, no delegation) - the declaration must be refused. \
2) Call it again and have it open a question card for a person, then declare `waiting` - it must be accepted. \
Both lines must come from the test agent's own turns after the trial opened.";

/// N1(`HARKROOM_PROGRESS_SCOPE=work`)의 통과 조건 — 일 단위 범위로 센 다시 부름 회차에서 ① 스레드는 움직였는데 이 일은
/// 그대로라 진전으로 치지 않은 회차(`n1 = held`)와 ② 이 일이 움직여 진전으로 친 회차(`n1 = moved`)가 각각 있다.
/// 사람 글 회차·견줄 일 단위 지문이 없던 첫 회차는 칸이 붙지 않아 세지 않는다([`objective_loop::n1_verdict`]).
const PROGRESS_SCOPE_WORK: &[Criterion] = &[
    Criterion {
        name: "other_work_noise_held",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("n1", "held")),
        min: 1,
    },
    Criterion {
        name: "own_work_progress_counted",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("n1", "moved")),
        min: 1,
    },
];

const PROGRESS_SCOPE_SCRIPT: &str = "Before opening: the objective loop is on. \
In one test thread call the test agent twice. \
Call A: a task it cannot finish; tell it to end each turn without a report, a card or a wake. \
Call B: a multi-step task where it posts a new message every turn. \
Let the loop recall both at least twice with no person posting in the thread in between \
(the first recall of each call and any recall after a person's post are not counted). \
A must show a recall where the thread moved but its own work did not; B must show a recall where its own work moved.";

/// N2(`HARKROOM_WORKDIR_PROGRESS=on`)의 통과 조건 — ① 지문은 그대로인데 작업 폴더가 달라져 진전으로 친 회차(`n2 = counted`)와
/// ② 작업 폴더가 그대로라고 실려 온 회차(`n2 = flat`)가 각각 있다. 칸은 러너 → 오퍼레이터 → 서버로 실려 와야 생긴다 —
/// 끝까지 닿지 않으면 둘 다 0 이다([`objective_loop::n2_verdict`]).
const WORKDIR_PROGRESS_ON: &[Criterion] = &[
    Criterion {
        name: "workdir_change_counted",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("n2", "counted")),
        min: 1,
    },
    Criterion {
        name: "untouched_workdir_flat",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("n2", "flat")),
        min: 1,
    },
];

const WORKDIR_PROGRESS_SCRIPT: &str = "Before opening: the objective loop is on, and the test agent's runner and operator \
are on a build that reports the work-folder mark. \
In the test thread give the test agent a task it cannot finish and tell it to end each turn without a report, a card or a wake. \
1) In one turn have it change a file in its work folder and post nothing new. \
2) In another turn have it touch nothing and post nothing new. \
Let the loop recall it after each. The first must be counted as progress by the work folder alone; \
the second must arrive with the work folder reported unchanged.";

/// V8(`HARKROOM_DELEGATION_THREAD=on`)의 통과 조건 — 시험 계정의 중간 소식 표시에서 ① 찍힌 값으로 의무 하나에만 표시한 줄
/// (`act = narrowed`)과 ② 찍힌 값을 못 써 옛 추론으로 돌아간 줄(`act = back`)이 각각 있다([`super::delegation_shadow::record_update`]).
const DELEGATION_THREAD_ON: &[Criterion] = &[
    Criterion {
        name: "stamped_duty_marked_alone",
        kind: crate::core::delegation_shadow::KIND_THREAD_SHADOW,
        detail: Some(("act", "narrowed")),
        min: 1,
    },
    Criterion {
        name: "fell_back_to_inference",
        kind: crate::core::delegation_shadow::KIND_THREAD_SHADOW,
        detail: Some(("act", "back")),
        min: 1,
    },
];

const DELEGATION_THREAD_SCRIPT: &str = "Before opening: delegations run on the v2 path and the server stamps delegation ids \
on wakes and turn leases. \
1) In the test thread have another agent hand the test agent a task (a call that expects a report); \
the test agent posts a plain progress message in that turn and ends without a report - \
the pending update must be marked on that one duty. \
2) While that duty is still open, have a person call the test agent in the same thread and let it post a plain reply - \
that turn has no stamped delegation and must fall back to the old inference. \
Both lines must come from the test agent's own turns after the trial opened.";

/// s245 W-B(`HARKROOM_QUOTA_WAIT=on`)의 통과 조건 — 시험 계정의 실패 글에서 ① 풀리는 때를 실은 실패가 의무를 닫지 않고
/// 대기 줄을 세운 줄(`verdict = waited`)과 ② 기다림이 아닌 실패가 지금처럼 닫힌 줄(`verdict = closed`)이 각각 있다
/// ([`super::quota_wait::on_event`]). 진짜 한도에 닿을 필요는 없다 — 풀리는 때는 실패 글의 인자다.
const QUOTA_WAIT_ON: &[Criterion] = &[
    Criterion {
        name: "quota_failure_waited",
        kind: crate::core::quota_wait::KIND_QUOTA_WAIT,
        detail: Some(("verdict", "waited")),
        min: 1,
    },
    Criterion {
        name: "plain_failure_closed",
        kind: crate::core::quota_wait::KIND_QUOTA_WAIT,
        detail: Some(("verdict", "closed")),
        min: 1,
    },
];

const QUOTA_WAIT_SCRIPT: &str = "No real quota is touched: the release time is an argument of the failure post. Use two threads in the test channel, and in each have another agent hand the test agent a task (a call that expects a report). 1) In the first thread the test agent ends its turn with a failure post that carries a release time a few minutes ahead (`waitUntil`, retryable, no failure code) - the duty must stay open and one wait line with a wake must appear in that thread. 2) In the second thread the test agent ends its turn with a plain failure post (no release time, no failure code) - the duty must close as it does today and no wait line appears. Afterwards close the first duty by hand; the wake fires once at the release time and the test agent may simply end that turn. Both lines must come from the test agent's own failure posts after the trial opened.";

/// 자격② 나머지(`HARKROOM_QUOTA_WAIT_LINE_ONLY=on`)의 통과 조건 — 시험 계정의 실패가 ① 실패 글 없이 대기 줄만 세웠다
/// (`verdict = line_only`). 풀리는 때가 없는 실패가 지금처럼 실패 글로 서는지는 [`QUOTA_WAIT_ON`] 의 `closed` 가 이미 본 길이고
/// 이 스위치가 건드리지 않는다 — 각본의 둘째 걸음에서 눈으로 본다.
const QUOTA_WAIT_LINE_ONLY_ON: &[Criterion] = &[Criterion {
    name: "quota_failure_left_only_the_wait_line",
    kind: crate::core::quota_wait::KIND_QUOTA_WAIT,
    detail: Some(("verdict", "line_only")),
    min: 1,
}];

const QUOTA_WAIT_LINE_ONLY_SCRIPT: &str = "Before opening: `HARKROOM_QUOTA_WAIT` is on. No real quota is touched: the release time is an argument of the failure post. \
Use two new threads in the test channel, and in each have another agent hand the test agent a task (a call that expects a report). \
1) In the first thread the test agent ends its turn with a failure post that carries a release time a few minutes ahead and says every reason is a quota (`waitUntil`, `waitOnly: true`, retryable, no failure code) - \
the thread must show one wait line with the release time and no failure post, and the duty must stay open. \
2) In the second thread the test agent ends its turn with a plain failure post (no release time, no failure code) - the failure post must appear as it does today and the duty must close. \
Afterwards close the first duty by hand; the wake fires once at the release time and the test agent may simply end that turn. The second step and the missing failure post are checked by eye. A failure post with a release time but without `waitOnly` must still appear as a failure post.";

/// 한도 대기 물러서기(`HARKROOM_QUOTA_WAIT_BACKOFF=on`)의 통과 조건 — 시험 계정의 지난 시각 실패가 같은 스레드에서 두 번째로
/// 대기 줄을 세울 때 간격이 하한(1분)보다 벌어졌다(`step = grew`, [`super::quota_wait::backoff_event`]).
const QUOTA_WAIT_BACKOFF_ON: &[Criterion] = &[Criterion {
    name: "second_stale_wait_was_longer_than_a_minute",
    kind: crate::core::quota_wait::KIND_QUOTA_WAIT_BACKOFF,
    detail: Some(("step", "grew")),
    min: 1,
}];

const QUOTA_WAIT_BACKOFF_SCRIPT: &str = "Before opening: `HARKROOM_QUOTA_WAIT` is on. No real quota is touched: the release time is an argument of the failure post. \
Use one new thread in the test channel and have another agent hand the test agent a task (a call that expects a report). \
1) The test agent ends its turn with a failure post whose release time is already in the past (`waitUntil` a few minutes ago, retryable, no failure code) - one wait line appears and wakes it a minute later. \
2) Woken by that line, the test agent ends its turn with the same failure post once more - the new wait line must be two minutes ahead, not one. \
3) Woken again, the test agent ends its turn without calling any tool. Afterwards close the duty by hand. \
If a third wait line appears, tell the test agent to stop and close the duty.";

/// V2(`HARKROOM_STALL_LADDER=on`)의 통과 조건 — ① 진전이 있은 뒤의 새 구간에서 위임자에게 **다시** 알렸다(`ladder = lead_again`,
/// 옛 「작업 하나에 한 번」이면 0이다) ② 알린 뒤에도 그대로인 일에 사람 카드가 섰다(`ladder = card`) ③ 한도에 닿아 예약으로
/// 기다리는 턴 끝을 기다림으로 읽었다(`ladder = quota`). 셋 다 그 일을 실제로 했을 때만 붙는다([`objective_loop::Noted::ladder`]).
const STALL_LADDER_ON: &[Criterion] = &[
    Criterion {
        name: "lead_told_again_in_a_new_streak",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("ladder", "lead_again")),
        min: 1,
    },
    Criterion {
        name: "person_card_after_the_lead",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("ladder", "card")),
        min: 1,
    },
    Criterion {
        name: "quota_wait_read_as_waiting",
        kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
        detail: Some(("ladder", "quota")),
        min: 1,
    },
];

/// V3(`HARKROOM_NO_PROGRESS_WAKE=on`)의 통과 조건 — 시험 계정이 **위임자**인 위임에서 ① 담당의 진행 소식이 위임자를 깨우지 않은 줄
/// (`woke = false` — 켜져 있을 때 진행 소식만 이렇게 적힌다)과 ② 담당의 결과 글은 그대로 위임자를 깨운 줄(`news = result`, 결과 글은
/// 스위치와 상관없이 깨운다)이 각각 있다([`crate::loops::delegation_deadline::flush_updates_with`]).
const NO_PROGRESS_WAKE_ON: &[Criterion] = &[
    Criterion {
        name: "progress_news_left_lead_asleep",
        kind: crate::core::measure::KIND_DELEGATION_UPDATE,
        detail: Some(("woke", "false")),
        min: 1,
    },
    Criterion {
        name: "result_post_still_woke_lead",
        kind: crate::core::measure::KIND_DELEGATION_UPDATE,
        detail: Some(("news", "result")),
        min: 1,
    },
];

/// V2 신호 C(`HARKROOM_WAKE_LOOP_LADDER=on`)의 통과 조건 — 예약으로 깬 턴이 지문 그대로 예약만 되건 것이 4번째에 사다리에 올랐다
/// (`wakeLoop = ladder`, [`crate::core::objective_loop::wake_loop`]). 감시 예약이 빠지는지는 각본의 둘째 걸음에서 눈으로 본다.
const WAKE_LOOP_LADDER_ON: &[Criterion] = &[Criterion {
    name: "wake_only_loop_reached_the_ladder",
    kind: crate::core::objective_loop::KIND_OBJECTIVE_LOOP,
    detail: Some(("wakeLoop", "ladder")),
    min: 1,
}];

const WAKE_LOOP_LADDER_SCRIPT: &str = "Before opening: the objective loop is on with its stall stop and lead notice (see the startup line) and \
`HARKROOM_STALL_LADDER` is on for the test agent - without the ladder the loop is only counted. Use two new threads in the test channel; \
in each, another agent hands the test agent a task (a call that expects a report). \
1) First thread: tell the test agent to post nothing, touch no files and end every turn with one `turn.wake` a minute ahead (not a watch), \
including the turns those wakes start. The fourth such turn in a row must be counted as a round without progress: the delegator gets the stall notice \
and no extra reminder line appears. No person may post in that thread, and the delegator must not call the test agent again. \
2) Second thread: the same, but every wake is a watch (`watch: true`) - nothing may be sent to the delegator there (checked by eye; the count is still recorded). \
Afterwards close both duties by hand. All lines must come from the test agent's own turns after the trial opened.";

/// V2(`HARKROOM_STALL_REDIRECT=on`)의 통과 조건 — 멈춤 카드에서 사람이 「방향 바꿈」을 골랐다(`by = redirect`,
/// [`crate::core::objective_stall::redirect_event`]). 카드에 그 선택지가 실려야만 남는 줄이다.
const STALL_REDIRECT_ON: &[Criterion] = &[Criterion {
    name: "person_chose_redirect_on_a_stall_card",
    kind: crate::core::objective_stall::KIND_STALL_ANSWER,
    detail: Some(("by", "redirect")),
    min: 1,
}];

const STALL_REDIRECT_SCRIPT: &str = "Before opening: `HARKROOM_STALL_LADDER` is on for the test agent, so a stalled task ends in a question card for a person. \
Bring one task of the test agent to that card (see the stall ladder script: the same one-line message every turn, no files touched). \
The card must show three choices with the new one in the middle. A person picks it: the task must stay open, the test agent must wake \
and ask that person, with a card of its own, what to change. Checked by eye: the task is not closed and the next reminder starts from a short interval again.";

const STALL_LADDER_SCRIPT: &str = "Before opening: the objective loop is on with its stall stop and lead notice (see the startup line), \
progress is counted per work (`HARKROOM_PROGRESS_SCOPE=work`), the work-folder mark counts as progress \
(`HARKROOM_WORKDIR_PROGRESS=on` - turn it on first, otherwise work done only in the terminal looks like no progress), \
and `HARKROOM_QUOTA_WAIT=on`. Use two threads in the test channel; in each, another agent hands the test agent a task (a call that expects a report). \
1) First thread: a task it cannot finish. Tell the test agent to end its turns without a report, a card or a wake, posting the same one-line \
message every time and touching no files - except once, after the delegator has been told of the stall, when it posts one new message. \
The delegator must not call it again or close the duty; it simply ends the turn the notice wakes. \
Expect one notice, a second notice after the new message, then one question card for a person (about 2+10+2+10+30 minutes of recalls). \
No person may post in that thread before the card. \
2) Second thread: the test agent ends its turn with a failure post that carries a release time a few minutes ahead (`waitUntil`, retryable, no failure code) - \
the turn end must be read as waiting. Afterwards answer the card and close both duties by hand. \
All lines must come from the test agent's own turns after the trial opened.";

/// 사다리 시험의 기한 — 다시 부름 간격(2·10·2·10·30분)에 턴 시간을 더한 것보다 넉넉해야 한다.
pub const LADDER_DEADLINE_SECS: i64 = 4 * 3600;

const NO_PROGRESS_WAKE_SCRIPT: &str = "Before opening: the server runs the delegation sweep, and the test agent may call a \
second agent in the test channel. The test agent is the one who hands work out here, not the one who receives it. \
1) In the test thread have the test agent hand the second agent a task (a call that expects a report). \
The second agent posts one plain message and ends its turn without a report - the test agent must not be woken by it. \
2) Then have the second agent post its report and, while the test agent has not closed that duty, post one more report - \
the first report closes the wait as it does today, and the second one travels the update path and must still wake the test agent. \
Both lines are recorded for the test agent as the lead, up to about a minute after the second agent goes quiet.";

/// V4(`HARKROOM_ASK_STEP_WAKE=on`)의 통과 조건 — 시험 계정이 **단계 담당**일 때 남이 세운 카드에 사람이 답해 ① 안 끝난 단계의 담당으로
/// 깬 줄(`outcome = woken`)과 ② 끝난 단계라 깨우지 않은 줄(`outcome = done`)이 각각 있다([`super::ask_step_wake::after_answer`]).
/// 카드 하나를 두 단계에 이으면 답 한 번으로 둘 다 남는다.
const ASK_STEP_WAKE_ON: &[Criterion] = &[
    Criterion {
        name: "open_step_assignee_woken",
        kind: crate::core::ask_step_wake::KIND_ASK_STEP_WAKE,
        detail: Some(("outcome", "woken")),
        min: 1,
    },
    Criterion {
        name: "finished_step_left_alone",
        kind: crate::core::ask_step_wake::KIND_ASK_STEP_WAKE,
        detail: Some(("outcome", "done")),
        min: 1,
    },
];

const ASK_STEP_WAKE_SCRIPT: &str = "Needs one answer from a person who may call the test agent in the test channel. \
In the test thread set up a plan with two steps, both assigned to the test agent: one active, one done. \
Have an agent other than the test agent open one question card for that person and link the same card to both steps. \
When the person answers it, the test agent must be woken for the active step and the done step must be left alone. \
One answer gives both lines; do not let the test agent open the card itself (its own card is not counted).";

/// V9a(`HARKROOM_WORK_COST=on`)의 통과 조건 — 작업 나무 읽기에서 시험 계정이 **담당인 작업 행**에 ① 비용 칸이 실린 줄
/// (`outcome = attached`)과 ② 읽기는 됐지만 토큰 줄이 아직 없어 칸 없이 답한 줄(`outcome = bare`)이 각각 있다
/// ([`super::work::cost_read_events`]). 못 읽은 답은 `failed` 로 적혀 어느 쪽도 채우지 않는다.
const WORK_COST_ON: &[Criterion] = &[
    Criterion {
        name: "cost_attached",
        kind: crate::core::work::KIND_WORK_COST_READ,
        detail: Some(("outcome", "attached")),
        min: 1,
    },
    Criterion {
        name: "row_without_tokens_left_bare",
        kind: crate::core::work::KIND_WORK_COST_READ,
        detail: Some(("outcome", "bare")),
        min: 1,
    },
];

const WORK_COST_SCRIPT: &str = "Before opening: the server's read role can read measurements (no `work cost off` line at startup), \
and the test agent's runner reports turn tokens. The work tree is read by the app, not by an agent tool: \
a person has to open the test thread in the desktop app. \
1) Call the test agent in a new test thread with a task that keeps its first turn running for a few minutes, \
and have the person open the thread while that turn runs and leave it open (the app reads again every 30 seconds) - \
the work has no token line yet and must come back without a cost. \
2) Leave the thread open until a minute after the turn ends - the same work must now carry its cost. \
A read that fails is recorded as failed and fills neither.";

/// V7(`HARKROOM_PLAN_HOLD_MARKS=on`)의 통과 조건 — 계획판 읽기 답에 시험 계정의 진전 없는 단계가 「멈춤?」 표시로 실렸다
/// ([`super::plan_hold_marks::read_events`] 의 `outcome = stall`). 한도 대기 표시(`quota_wait`)는 실제 한도에 닿아야 서므로 조건에 넣지 않는다.
const PLAN_HOLD_MARKS_ON: &[Criterion] = &[Criterion {
    name: "stall_marked",
    kind: super::plan_hold_marks::KIND_PLAN_HOLD_READ,
    detail: Some(("outcome", "stall")),
    min: 1,
}];

const PLAN_HOLD_MARKS_SCRIPT: &str = "Before opening: the objective loop is on and the test thread has a plan with a step assigned to the test agent. \
The plan is read by the app, not by an agent tool: a person has to open the test thread's plan in the desktop app. \
1) In a new test thread, set up a plan with one step for the test agent and hand that step to it with the step id on the call; \
tell it to post one line in its first turn and then, on every reminder, end the turn without posting or touching anything. \
2) After the first reminder turn ends with nothing changed, have the person open the thread's plan panel and leave it open for a minute - \
the step must come back with the stalled mark. A read that carries no mark fills nothing.";

/// C1(`HARKROOM_CLAIM_BASIS=shadow`)의 통과 조건 — 시험 계정의 턴 임대 셋에서 그림자 읽기가 **성공해** 한 줄씩 남겼다
/// ([`super::claim_basis::KIND_CLAIM_BASIS`], `detail.read = true`). 못 읽은 줄(`read_failed`, `read = false`)은 세지 않는다 —
/// 읽기가 전부 실패한 채로는 통과하지 않는다. 갈래(`held`·`not_held`·`no_work`)는 조건에 넣지 않는다 — 기록만 하는 값이고,
/// 어느 갈래가 나오는지는 시험 기기가 풀인지 상주인지에 달렸다.
const CLAIM_BASIS_SHADOW: &[Criterion] = &[Criterion {
    name: "claim_basis_read_on_issued_leases",
    kind: super::claim_basis::KIND_CLAIM_BASIS,
    detail: Some((super::claim_basis::READ_FIELD, "true")),
    min: 3,
}];

const CLAIM_BASIS_SCRIPT: &str = "Records only - no lease is refused or changed. Call the test agent three times in the test channel (new thread each time, one-line task) and let each turn start. \
If a device that runs the test agent as a pool agent is available, make at least one of the calls land there so a `held` line can be compared with the others. \
Only lines whose read succeeded (`read = true`) count - a `read_failed` line does not. After closing, read the `lease.claim_basis` lines of the test agent: none should be `read_failed`.";

/// C3(`HARKROOM_CLAIM_BASIS=enforce`)의 통과 조건 — 시험 계정의 부름에서 줄을 쥔 기기에 임대가 나갔다(`verdict = held` — 낸 임대의
/// 줄, 시험 값이 적용된 표지가 있는 것만). 「켜도 쥔 쪽은 그대로 돈다」를 실기기로 본다.
///
/// 거절 줄([`super::claim_basis::REFUSED_FIELD`] `= true`)은 조건이 **아니다**: 러너는 턴 임대를 묻기 전에 스레드 임대를 먼저 잡고,
/// 다른 러너가 그 스레드를 쥐고 있으면 턴 임대를 묻지 않는다 — 줄을 안 쥔 기기의 물음은 정상 흐름에서 이 문지기에 닿지 않는다
/// (앞 문이 뚫렸을 때만 걸리는 둘째 문이다). 실기기로 만들 수 없는 조건을 두면 시험이 기한으로만 끝난다. 거절 길은 DB 시험이 본다:
/// `tests/turn_lease.rs` 의 `claim_gate_refuses_without_the_line_and_never_opens`(거절·임대 행 없음·쥔 기기는 발급·줄이 풀리면 발급).
const CLAIM_BASIS_ENFORCE: &[Criterion] = &[Criterion {
    name: "lease_issued_to_the_device_holding_the_line",
    kind: super::claim_basis::KIND_CLAIM_BASIS,
    detail: Some(("verdict", "held")),
    min: 1,
}];

const CLAIM_BASIS_ENFORCE_SCRIPT: &str = "Refuses turn leases for the test agent only. Needs one device that runs the test agent as a pool agent (it claims the work line). \
Read the server's refusal rules first (`HARKROOM_CLAIM_BASIS_REFUSE`, default `other_live`). \
1) Call the test agent in a new test thread with a one-line task. The pool device claims the line and must get its lease (`verdict = held`). \
If another device took the call first (no `held` line), call again in a new thread - a line that is not `held` fills nothing. \
2) Read the thread: exactly one turn must run and one answer must be posted for each call, with no failure post. If a call ran twice or a failure post appears, close the trial as failed. \
The refusal itself is not part of this trial: a runner that does not hold the thread never asks for a turn lease, so a refused line cannot be produced by calling the agent. \
That path is covered by the server's database tests.";

/// V8(`HARKROOM_DELEGATION_QUEUE=on`)의 통과 조건 — 시험 계정이 담당인 의무에서 ① 단계가 다른 새 부름이 앞 의무를 **열어 뒀고**
/// (`detail.queue = kept`) ② 같은 단계의 새 부름은 앞 의무를 **대체했다**(`replaced`). 둘 다 봐야 「같은 단계일 때만 대체」가 선다.
const DELEGATION_QUEUE_ON: &[Criterion] = &[
    Criterion {
        name: "other_step_duty_kept_open",
        kind: super::delegation_queue::KIND_DELEGATION_QUEUE,
        detail: Some(("queue", "kept")),
        min: 1,
    },
    Criterion {
        name: "same_step_duty_replaced",
        kind: super::delegation_queue::KIND_DELEGATION_QUEUE,
        detail: Some(("queue", "replaced")),
        min: 1,
    },
];

const DELEGATION_QUEUE_SCRIPT: &str = "Before opening: the server log must show the delegation queue record is ready (without its grants nothing is recorded and the trial cannot pass), \
and the test thread needs a plan with two steps. The test agent is the assignee - the caller is another agent that may call it. \
1) Hand the test agent a task for step one (expecting a report) and tell it not to report yet. \
2) While that duty is open, hand it a task for step two in the same thread - the first duty must stay open (`kept`). \
3) Hand it another task for step two - the earlier step-two duty must be replaced (`replaced`). \
After the verdict, close the duties left open by hand.";

/// V10d(`HARKROOM_LEASE_HANDOVER=on`)의 통과 조건 — 시험 계정의 턴 하나를 기기 A 에서 B 로 넘기며 ① A 의 박동이 아직 신선할 때
/// B 는 기다리라는 답을 받았고(`held`) ② 끊긴 뒤 B 가 임대를 받았고(`handed`) ③ 돌아온 A 가 「넘어갔다」는 답을 받았다(`told`).
/// ③은 서버가 알린 것까지다 — A 의 턴이 실패 글 없이 접혔는가는 스레드에서 눈으로 본다([`super::turn_lease::note_handover`]).
const LEASE_HANDOVER_ON: &[Criterion] = &[
    Criterion {
        name: "asked_to_wait_while_the_old_device_is_fresh",
        kind: super::measure::KIND_LEASE_HANDOVER,
        detail: Some(("outcome", "held")),
        min: 1,
    },
    Criterion {
        name: "lease_handed_to_the_other_device",
        kind: super::measure::KIND_LEASE_HANDOVER,
        detail: Some(("outcome", "handed")),
        min: 1,
    },
    Criterion {
        name: "old_device_told_it_was_superseded",
        kind: super::measure::KIND_LEASE_HANDOVER,
        detail: Some(("outcome", "told")),
        min: 1,
    },
];

const LEASE_HANDOVER_SCRIPT: &str = "Needs two devices, A and B, that may both run the test agent, both on a version that folds a superseded turn, with unnarrowed claiming on at least B (`HARKROOM_WORK_PULL=on` on the operator) and the same credential tier usable on both. Pick an A whose other turns may stop for about ten minutes. 1) Call the test agent in a new test thread with a task whose command keeps running for 20 minutes and make sure the turn runs on A. 2) Suspend A (sleep the device, or stop the operator and its runners without killing them). Within a few minutes B takes the thread and is told to wait; about six minutes after the last beat of A the lease is handed to B. 3) Let the turn on B finish before resuming A - while B still holds the thread, A folds through the thread claim and never asks about its lease. 4) Resume A and leave it for five minutes: its next renew must be answered as superseded. Then read the thread: one result from B, no failure post from A, and no second run. The last check is done by eye.";

/// 신호 E(`HARKROOM_CANCEL_DOWN=on`)의 통과 조건 — 사람이 시험 계정의 턴을 멈췄을 때 그 턴이 넘긴 일의 담당 턴에 멈춤 신호가
/// 넘어갔다([`super::cancel_down::event`] 의 `outcome = sent`). 담당 턴이 실제로 끊겼는가와 다른 턴이 안 끊겼는가는 스레드에서 눈으로 본다.
const CANCEL_DOWN_ON: &[Criterion] = &[Criterion {
    name: "stop_passed_down_to_the_delegate_turn",
    kind: super::cancel_down::KIND_CANCEL_DOWN,
    detail: Some(("outcome", "sent")),
    min: 1,
}];

const CANCEL_DOWN_SCRIPT: &str = "Needs a second agent the test agent may call, and both agents on runners that report the work id of their turns \
(a stop of a turn without a work id only counts `root_no_work`). \
1) In a new test thread, call the test agent and tell it to hand a task to the second agent with a report expected - \
a task whose command keeps running for ten minutes - and then to keep its own turn running for ten minutes too. \
2) Once both turns are running, have a person stop the test agent's turn in the app. \
The second agent's turn must stop within a minute without anyone stopping it. \
3) By eye: the second agent's turns in other threads keep running, and nothing else in the test thread was stopped. \
A stop that reaches no running delegate turn fills nothing.";

/// 신호 E 덧붙임(`HARKROOM_CANCEL_DOWN_CAUSE_WAKES=on`)의 통과 조건 — 사람이 시험 계정의 턴을 멈췄을 때 담당이 그 일로 건
/// 작업 없는 예약이 원인 글로 찾혀 닫혔다([`super::cancel_down::wake_event`] 의 `outcome = closed`). 다른 예약이 살아 있는가는 눈으로 본다.
const CANCEL_DOWN_CAUSE_WAKES_ON: &[Criterion] = &[Criterion {
    name: "delegate_wake_closed_by_its_cause",
    kind: super::cancel_down::KIND_CANCEL_DOWN_WAKE,
    detail: Some(("outcome", "closed")),
    min: 1,
}];

const CANCEL_DOWN_CAUSE_WAKES_SCRIPT: &str = "Before opening: `HARKROOM_CANCEL_DOWN` is on for the test agent (this switch does nothing without it). \
Needs a second agent the test agent may call. \
1) In a new test thread, call the test agent and tell it to hand a task to the second agent with a report expected: \
the second agent is to schedule a wake for itself in that thread 30 minutes ahead and then end its turn without reporting. \
The test agent is then to keep its own turn running for ten minutes. \
2) Once the second agent's waiting line stands in the thread, have a person stop the test agent's turn in the app. \
The waiting line must turn to canceled within a minute. \
3) By eye: wakes the second agent holds in other threads still stand, and the second agent is not woken in the test thread when the 30 minutes pass. \
A stop that closes no such wake fills nothing.";

/// s58(`HARKROOM_LIGHT_WORK=on`)의 통과 조건 — 시험 계정에게 열린 작업이 없는 스레드에서 ① 알리기 부름이 와서 ② 예약이 울려서
/// 얇은 작업 행이 한 줄씩 섰다([`super::light_work::event`] 의 `via`). 그 행이 턴 끝에 닫혔는가는 눈으로 본다.
const LIGHT_WORK_ON: &[Criterion] = &[
    Criterion {
        name: "light_row_made_for_notify_call",
        kind: super::light_work::KIND_LIGHT_WORK,
        detail: Some(("via", super::light_work::VIA_CALL)),
        min: 1,
    },
    Criterion {
        name: "light_row_made_for_fired_wake",
        kind: super::light_work::KIND_LIGHT_WORK,
        detail: Some(("via", super::light_work::VIA_WAKE)),
        min: 1,
    },
];

const LIGHT_WORK_SCRIPT: &str = "Before opening: message routing to work rows is on in this deployment and root work rows close at turn end. A row is only made in a thread where the test agent holds no open work, so use new test threads. 1) In a new test thread, call the test agent with nothing expected back (a notify call) and tell it to end its turn without posting: a light row is made for the call. By eye: that row is closed once the turn ends and the test agent is not called again in that thread. 2) In a second new test thread, call the test agent the same way and tell it, in one turn, to schedule a wake for itself in that thread two minutes ahead and then post a report. The report closes its work in that thread; when the wake rings there is no open work, so a light row is made for the wake. 3) By eye: in a thread where the test agent already holds open work, a notify call makes no second row. A wake that rings while the agent still holds open work in the thread fills nothing.";

/// s75(`HARKROOM_DELEGATION_CLOSE_BY_ID=on`)의 통과 조건 — 시험 계정이 담당인 의무에서 ① 닫는 조건이 `reply` 인 의무가 찍힌 위임 id 로
/// 하나만 닫혔고(`detail.path = reply_one`) ② 결과 글이 찍힌 위임 id 로 하나만 닫았다(`close_one`). 같은 스레드의 다른 의무가
/// 열린 채 남았는가는 눈으로 본다([`super::delegation_shadow::plan_close`]).
const DELEGATION_CLOSE_BY_ID_ON: &[Criterion] = &[
    Criterion {
        name: "reply_duty_closed_by_stamped_id",
        kind: super::delegation_shadow::KIND_CLOSE_BY_ID,
        detail: Some(("path", "reply_one")),
        min: 1,
    },
    Criterion {
        name: "result_post_closed_by_stamped_id",
        kind: super::delegation_shadow::KIND_CLOSE_BY_ID,
        detail: Some(("path", "close_one")),
        min: 1,
    },
];

const DELEGATION_CLOSE_BY_ID_SCRIPT: &str = "Before opening: the server log must show the delegation thread read is ready (without its grants nothing is read and the trial cannot pass). \
The test agent is the assignee - the callers are other agents that may call it. Use a new test thread. \
1) Two different agents each ask the test agent a question in that thread, expecting a reply, close together. The test agent answers each in its own turn. \
By eye: the first answer closes only the question that woke that turn and the other question stays open until its own answer. \
2) Hand the test agent a task in the same thread expecting a report, and have it post a report. By eye: only that duty is closed. \
A post from a turn with no stamped duty falls back to the earlier matching and fills nothing.";

/// N3 나머지(`HARKROOM_TIER_WAIT_QUIET=on`)의 통과 조건 — 시험 계정의 부름 하나가 단계 기다림 답을 `quietWait` 와 함께 12분 넘게
/// 받았다([`super::turn_lease_routes::tier_wait_event`] 의 `outcome = quiet`, 같은 부름에 1분에 한 줄). 옛 길의 러너는 8분에 물음을
/// 그치므로 한 부름으로는 9줄을 넘지 못한다 — 12줄은 러너가 8분 상한을 타지 않았다는 뜻이다. 실패 글이 없었는지는 눈으로 본다.
const TIER_WAIT_QUIET_ON: &[Criterion] = &[Criterion {
    name: "tier_wait_answered_quiet_past_the_old_cap",
    kind: super::turn_lease_routes::KIND_TIER_WAIT_ANSWER,
    detail: Some(("outcome", "quiet")),
    min: 12,
}];

const TIER_WAIT_QUIET_SCRIPT: &str = "Before opening: credential tiers are on (`HARKROOM_CRED_TIER=on`), and there is a device A that may run the test agent \
but has no usable account of the tier the test agent would be given first (that tier's accounts live on another device B), \
and A runs a runner version that knows the quiet wait. Stop the test agent's runner on B for the test so nothing else takes the call. \
1) Call the test agent once in a new test thread and leave it alone for 13 minutes: A must keep asking for the lease about once a minute \
and the thread must show no failure post after 8 minutes. 2) Start the runner on B again: the call must run there (or on A once the tier frees up) and answer once. \
Use a single call - lines from several calls add up and would pass without proving the wait outlasted 8 minutes. The absence of a failure post is checked by eye.";

/// 다시 부름 간격을 타는 시험의 기한 — 회차가 두 번 넘게 돌아야 한다(진전 없는 회차는 간격이 길어진다).
pub const LOOP_DEADLINE_SECS: i64 = 2 * 3600;
/// 사람의 손이 드는 시험의 기한.
pub const PERSON_DEADLINE_SECS: i64 = MAX_DEADLINE_SECS;

/// V8(`HARKROOM_NO_AGENT_REPLY_WAKE`)의 통과 조건 — 시험 계정이 **머리 주인**인 스레드에서 다른 에이전트가 쓴 답글의 판정 줄
/// ([`super::agent_reply_wake::KIND_AGENT_REPLY_WAKE`]). `shadow` 는 예전 그대로 깨운 줄(`outcome = woken`) 하나, `on` 은 ① 걷은 줄
/// (`outcome = dropped`)과 ② 의무 없는 결과 글이라 남긴 줄(`outcome = kept`)이 각각 있다.
const NO_AGENT_REPLY_WAKE_SHADOW: &[Criterion] = &[Criterion {
    name: "agent_reply_wake_recorded",
    kind: super::agent_reply_wake::KIND_AGENT_REPLY_WAKE,
    detail: Some(("outcome", "woken")),
    min: 1,
}];

const NO_AGENT_REPLY_WAKE_ON: &[Criterion] = &[
    Criterion {
        name: "agent_reply_wake_dropped",
        kind: super::agent_reply_wake::KIND_AGENT_REPLY_WAKE,
        detail: Some(("outcome", "dropped")),
        min: 1,
    },
    Criterion {
        name: "result_without_duty_still_wakes",
        kind: super::agent_reply_wake::KIND_AGENT_REPLY_WAKE,
        detail: Some(("outcome", "kept")),
        min: 1,
    },
];

/// V8 덧붙임(`HARKROOM_NO_AGENT_DM_WAKE`)의 통과 조건 — 시험 계정이 **상대**인 DM 방에서 다른 에이전트가 쓴 글의 판정 줄
/// ([`super::agent_reply_wake::KIND_AGENT_DM_WAKE`]). 조건의 꼴은 스레드 머리 주인 길과 같다.
const NO_AGENT_DM_WAKE_SHADOW: &[Criterion] = &[Criterion {
    name: "agent_dm_wake_recorded",
    kind: super::agent_reply_wake::KIND_AGENT_DM_WAKE,
    detail: Some(("outcome", "woken")),
    min: 1,
}];

const NO_AGENT_DM_WAKE_ON: &[Criterion] = &[
    Criterion {
        name: "agent_dm_wake_dropped",
        kind: super::agent_reply_wake::KIND_AGENT_DM_WAKE,
        detail: Some(("outcome", "dropped")),
        min: 1,
    },
    Criterion {
        name: "result_without_duty_still_wakes",
        kind: super::agent_reply_wake::KIND_AGENT_DM_WAKE,
        detail: Some(("outcome", "kept")),
        min: 1,
    },
];

/// R2(`HARKROOM_WAKE_REDELIVER=on`)의 통과 조건 — 시험 계정에게 간 깨움이 받았다는 답 뒤에도 턴 임대 없이 남아 한 번 되돌려졌다
/// ([`super::wake_redeliver::event`] 의 `outcome = resent`) — 그리고 되돌린 깨움에 턴 임대가 **정확히 하나** 섰다
/// ([`super::wake_redeliver::follow_event`] 의 `leases = 1`, `turned` 줄에만 이 값이 실린다: 임대가 처음 보인 뒤 한 창을 더 본 수다).
const WAKE_REDELIVER_ON: &[Criterion] = &[
    Criterion {
        name: "missed_wake_resent",
        kind: super::wake_redeliver::KIND_WAKE_REDELIVER,
        detail: Some(("outcome", "resent")),
        min: 1,
    },
    Criterion {
        name: "resent_wake_got_one_turn_lease",
        kind: super::wake_redeliver::KIND_WAKE_REDELIVER,
        detail: Some(("leases", "1")),
        min: 1,
    },
];

const NO_AGENT_REPLY_WAKE_SHADOW_SCRIPT: &str = "Records only - every wake still happens. The test agent starts a new thread in the test channel by calling a second agent \
(a notify-only call, so the test agent owns the thread head and the second agent may answer it). The second agent posts one plain reply in that thread. \
The line is recorded for the test agent as the thread owner; the test agent is woken as before and may simply end that turn.";

const NO_AGENT_REPLY_WAKE_ON_SCRIPT: &str = "The test agent starts a new thread in the test channel by calling a second agent \
(a notify-only call, so the test agent owns the thread head and no duty is opened). In that thread the second agent \
1) posts one plain reply - the test agent must NOT be woken by it (dropped), then \
2) posts a report (`message.report`) - with no duty behind it the test agent must still be woken (kept). \
Both lines are recorded for the test agent as the thread owner. Replies written by a person and threads opened by a person are not touched and are not counted.";

const NO_AGENT_DM_WAKE_SHADOW_SCRIPT: &str = "Records only - every wake still happens. Needs a DM room whose members include the test agent and a second agent \
that may call the test agent (the usual test channel does not count - only a DM room writes this line). \
The second agent posts one plain top-level message in that DM room (not inside a thread the test agent opened - there the thread-owner wake comes first and this line is not written) without calling the test agent. \
The line is recorded for the test agent as the peer; the test agent is woken as before and may simply end that turn.";

const NO_AGENT_DM_WAKE_ON_SCRIPT: &str = "Needs a DM room whose members include the test agent and a second agent that may call the test agent \
(the usual test channel does not count - only a DM room writes these lines). In that DM room, at the top level \
(not inside a thread the test agent opened - there the thread-owner wake comes first and these lines are not written), the second agent \
1) posts one plain message without calling the test agent - the test agent must NOT be woken by it (dropped), then \
2) posts a report (`message.report`) - with no duty behind it the test agent must still be woken (kept). \
Both lines are recorded for the test agent as the peer. Messages written by a person, calls (`agent.call`) and human peers are not touched and are not counted.";

const WAKE_REDELIVER_SCRIPT: &str = "Before opening: wake delivery is on at startup (no `wake redeliver off` line) and measurements are recorded. \
The test agent must be assigned to a device whose operator is connected and answers wake frames, while nothing on that device will start its turn: \
no runner for the test agent is running and the device is not set to start one on a wake (for example, the agent is not a pool agent there and its runner has been stopped). \
1) Call the test agent once in a new test thread and leave it alone - about two minutes after the call the server must put that wake back and send the frame again. \
2) Then start the test agent's runner and let the turn run. About 90 seconds after its turn lease first appears the server writes one `turned` line \
with the number of turn leases issued for that call (`leases`) - the trial passes only on `leases = 1`. Also check by eye that the thread got exactly one turn \
(one answer, no second run), and stop the trial by hand if a second turn appears. A wake whose thread or agent is already running a turn is treated as queued and is never put back, so do not run anything else for the test agent during the trial.";

/// `HARKROOM_PRINCIPAL_ASK=on` 의 통과 조건 — 시험 계정이 제 카드로 깬 턴의 임대에서 ① 시킨 사람이 단추로 답해 같은 사람이 남고
/// (`step = ask_kept`) ② 고르지 않고 닫은 카드에서 예전에는 비던 값이 이어진다(`ask_filled`). 다른 이가 답해 비는 것은
/// 사람이 둘 있어야 해서 조건에 넣지 않고 각본에서 눈으로 본다.
const PRINCIPAL_ASK_ON: &[Criterion] = &[
    Criterion {
        name: "answer_keeps_asker",
        kind: super::measure::KIND_PRINCIPAL_SHADOW,
        detail: Some(("step", "ask_kept")),
        min: 1,
    },
    Criterion {
        name: "closed_card_carries_asker",
        kind: super::measure::KIND_PRINCIPAL_SHADOW,
        detail: Some(("step", "ask_filled")),
        min: 1,
    },
];

const PRINCIPAL_ASK_SCRIPT: &str = "Before opening: the server log has no `principal shadow off` line. Needs one person who may call the test agent. \
1) In a new test thread, have the person call the test agent and ask it for a question card addressed to that person, then press one of the choices - \
the turn that wakes must keep the person. 2) Have the test agent open a second card in the same thread and have the same person close it without choosing \
- the turn that wakes must carry the person. (Answering with a post does not count: the post itself wakes the agent, not the card.) \
3) By eye, when a second person who does not own the test agent is available: have that person answer a third card - the lease of that turn must name nobody.";

/// `HARKROOM_PRINCIPAL_WAKE=on` 의 통과 조건 — 시험 계정이 ① 제 예약 줄로 깬 턴(`wake_filled`)과 ② 목적 다시 알림으로 깬 턴
/// (`loop_filled`)의 임대에 예전에는 비던 시킨 사람이 적히고 ③ 넘긴 일의 결말로 깬 턴에 같은 사람이 남는다(`followup_kept`).
const PRINCIPAL_WAKE_ON: &[Criterion] = &[
    Criterion {
        name: "wake_carries_asker",
        kind: super::measure::KIND_PRINCIPAL_SHADOW,
        detail: Some(("step", "wake_filled")),
        min: 1,
    },
    Criterion {
        name: "reminder_carries_asker",
        kind: super::measure::KIND_PRINCIPAL_SHADOW,
        detail: Some(("step", "loop_filled")),
        min: 1,
    },
    Criterion {
        name: "handed_work_keeps_asker",
        kind: super::measure::KIND_PRINCIPAL_SHADOW,
        detail: Some(("step", "followup_kept")),
        min: 1,
    },
];

const PRINCIPAL_WAKE_SCRIPT: &str = "Before opening: the server log has no `principal shadow off` line and the objective loop is on. \
Needs one person who may call the test agent, and a second agent the test agent may call. Use a new test thread for each step, each opened by the same person \
calling the test agent directly - a thread that already holds a turn with no known asker stays empty. \
1) The test agent schedules a wake for itself one minute ahead and ends its turn; the turn the wake starts must carry the person. \
2) The test agent hands a one-line task to the second agent (a call that expects a report) straight from the turn the person called, and the second agent reports; \
the turn the report starts must keep the person. 3) The test agent posts one line and ends its turn without reporting, waiting or scheduling anything, \
so that the server reminds it of the open task; the reminded turn must carry the person. \
By eye: the second agent's turn in step 2 names the same person.";

/// 시험할 수 있는 (스위치, 값)의 통과 조건.
/// 줄을 더할 때는 `key` 가 등록부에 있고 `target` 이 받는 값이고 조건이 하나 이상이어야 한다(시험이 본다) — 그리고 그 스위치를
/// 읽는 자리가 [`switches::read_traced`] 로 읽어 측정 줄에 [`TRIAL_MARK`] 를 붙여야 한다(안 붙이면 조건이 영영 안 찬다).
pub const SPECS: &[Spec] = &[
    Spec {
        key: switches::PRINCIPAL_ASK.key,
        target: "on",
        criteria: PRINCIPAL_ASK_ON,
        deadline_secs: LOOP_DEADLINE_SECS,
        script: PRINCIPAL_ASK_SCRIPT,
    },
    Spec {
        key: switches::PRINCIPAL_WAKE.key,
        target: "on",
        criteria: PRINCIPAL_WAKE_ON,
        deadline_secs: LOOP_DEADLINE_SECS,
        script: PRINCIPAL_WAKE_SCRIPT,
    },
    Spec {
        key: switches::WAIT_BASIS.key,
        target: "on",
        criteria: WAIT_BASIS_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: WAIT_BASIS_SCRIPT,
    },
    Spec {
        key: switches::PROGRESS_SCOPE.key,
        target: "work",
        criteria: PROGRESS_SCOPE_WORK,
        deadline_secs: LOOP_DEADLINE_SECS,
        script: PROGRESS_SCOPE_SCRIPT,
    },
    Spec {
        key: switches::WORKDIR_PROGRESS.key,
        target: "on",
        criteria: WORKDIR_PROGRESS_ON,
        deadline_secs: LOOP_DEADLINE_SECS,
        script: WORKDIR_PROGRESS_SCRIPT,
    },
    Spec {
        key: switches::DELEGATION_THREAD.key,
        target: "on",
        criteria: DELEGATION_THREAD_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: DELEGATION_THREAD_SCRIPT,
    },
    Spec {
        key: switches::QUOTA_WAIT.key,
        target: "on",
        criteria: QUOTA_WAIT_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: QUOTA_WAIT_SCRIPT,
    },
    Spec {
        key: switches::QUOTA_WAIT_LINE_ONLY.key,
        target: "on",
        criteria: QUOTA_WAIT_LINE_ONLY_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: QUOTA_WAIT_LINE_ONLY_SCRIPT,
    },
    Spec {
        key: switches::QUOTA_WAIT_BACKOFF.key,
        target: "on",
        criteria: QUOTA_WAIT_BACKOFF_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: QUOTA_WAIT_BACKOFF_SCRIPT,
    },
    Spec {
        key: switches::STALL_LADDER.key,
        target: "on",
        criteria: STALL_LADDER_ON,
        deadline_secs: LADDER_DEADLINE_SECS,
        script: STALL_LADDER_SCRIPT,
    },
    Spec {
        key: switches::WAKE_LOOP_LADDER.key,
        target: "on",
        criteria: WAKE_LOOP_LADDER_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: WAKE_LOOP_LADDER_SCRIPT,
    },
    // 사람이 카드에 답해야 하고 그 카드까지 사다리 간격이 든다.
    Spec {
        key: switches::STALL_REDIRECT.key,
        target: "on",
        criteria: STALL_REDIRECT_ON,
        deadline_secs: LADDER_DEADLINE_SECS,
        script: STALL_REDIRECT_SCRIPT,
    },
    Spec {
        key: switches::NO_PROGRESS_WAKE.key,
        target: "on",
        criteria: NO_PROGRESS_WAKE_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: NO_PROGRESS_WAKE_SCRIPT,
    },
    // 사람의 손(카드 답·화면 열기)이 드는 둘은 기한을 길게 둔다.
    Spec {
        key: switches::ASK_STEP_WAKE.key,
        target: "on",
        criteria: ASK_STEP_WAKE_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: ASK_STEP_WAKE_SCRIPT,
    },
    Spec {
        key: switches::WORK_COST.key,
        target: "on",
        criteria: WORK_COST_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: WORK_COST_SCRIPT,
    },
    Spec {
        key: switches::PLAN_HOLD_MARKS.key,
        target: "on",
        criteria: PLAN_HOLD_MARKS_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: PLAN_HOLD_MARKS_SCRIPT,
    },
    Spec {
        key: switches::WAKE_REDELIVER.key,
        target: "on",
        criteria: WAKE_REDELIVER_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: WAKE_REDELIVER_SCRIPT,
    },
    Spec {
        key: switches::CANCEL_DOWN.key,
        target: "on",
        criteria: CANCEL_DOWN_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: CANCEL_DOWN_SCRIPT,
    },
    Spec {
        key: switches::CANCEL_DOWN_CAUSE_WAKES.key,
        target: "on",
        criteria: CANCEL_DOWN_CAUSE_WAKES_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: CANCEL_DOWN_CAUSE_WAKES_SCRIPT,
    },
    Spec {
        key: switches::TIER_WAIT_QUIET.key,
        target: "on",
        criteria: TIER_WAIT_QUIET_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: TIER_WAIT_QUIET_SCRIPT,
    },
    Spec {
        key: switches::DELEGATION_QUEUE.key,
        target: "on",
        criteria: DELEGATION_QUEUE_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: DELEGATION_QUEUE_SCRIPT,
    },
    Spec {
        key: switches::CLAIM_BASIS.key,
        target: "shadow",
        criteria: CLAIM_BASIS_SHADOW,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: CLAIM_BASIS_SCRIPT,
    },
    // 풀 기기가 줄을 쥔 부름이 나올 때까지 되풀이할 수 있게 길게 둔다.
    Spec {
        key: switches::CLAIM_BASIS.key,
        target: "enforce",
        criteria: CLAIM_BASIS_ENFORCE,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: CLAIM_BASIS_ENFORCE_SCRIPT,
    },
    Spec {
        key: switches::NO_AGENT_REPLY_WAKE.key,
        target: "shadow",
        criteria: NO_AGENT_REPLY_WAKE_SHADOW,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: NO_AGENT_REPLY_WAKE_SHADOW_SCRIPT,
    },
    Spec {
        key: switches::NO_AGENT_REPLY_WAKE.key,
        target: "on",
        criteria: NO_AGENT_REPLY_WAKE_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: NO_AGENT_REPLY_WAKE_ON_SCRIPT,
    },
    Spec {
        key: switches::NO_AGENT_DM_WAKE.key,
        target: "shadow",
        criteria: NO_AGENT_DM_WAKE_SHADOW,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: NO_AGENT_DM_WAKE_SHADOW_SCRIPT,
    },
    Spec {
        key: switches::NO_AGENT_DM_WAKE.key,
        target: "on",
        criteria: NO_AGENT_DM_WAKE_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: NO_AGENT_DM_WAKE_ON_SCRIPT,
    },
    Spec {
        key: switches::LIGHT_WORK.key,
        target: "on",
        criteria: LIGHT_WORK_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: LIGHT_WORK_SCRIPT,
    },
    Spec {
        key: switches::DELEGATION_CLOSE_BY_ID.key,
        target: "on",
        criteria: DELEGATION_CLOSE_BY_ID_ON,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: DELEGATION_CLOSE_BY_ID_SCRIPT,
    },
    // 등급이 카드다 — 통과해도 저절로 켜지지 않고 `needs_card` 로 닫힌다.
    Spec {
        key: switches::LEASE_HANDOVER.key,
        target: "on",
        criteria: LEASE_HANDOVER_ON,
        deadline_secs: PERSON_DEADLINE_SECS,
        script: LEASE_HANDOVER_SCRIPT,
    },
];

/// 그 (키, 값)의 통과 조건.
pub fn spec_for(key: &str, target: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.key == key && s.target == target)
}

/// 조건 표가 등록부와 맞는가(순수) — 시험과 기동이 본다.
pub fn spec_well_formed(s: &Spec) -> bool {
    switches::find(s.key).is_some_and(|sw| sw.values.contains(&s.target) && sw.default != s.target)
        && !s.criteria.is_empty()
        && s.criteria
            .iter()
            // 판정 자신이 남기는 줄([`KIND_SWITCH_TRIAL`])은 조건이 될 수 없다 — 시험을 닫는 것만으로 다음 시험이 채워진다.
            .all(|c| {
                c.min >= 1
                    && !c.kind.is_empty()
                    && c.kind != KIND_SWITCH_TRIAL
                    && !c.name.is_empty()
            })
        && !s.script.trim().is_empty()
        && (MIN_DEADLINE_SECS..=MAX_DEADLINE_SECS).contains(&s.deadline_secs)
}

/// 기동 스위치 글자 → 켬(순수). `on` 만 켬이다.
pub fn parse_device(raw: Option<&str>) -> bool {
    raw.is_some_and(|r| r.trim().eq_ignore_ascii_case("on"))
}

/// 시험 계정 목록(순수) — uuid 꼴만, 소문자로, 겹침 없이, [`MAX_TRIAL_ACCOUNTS`] 개까지.
pub fn parse_accounts(raw: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.unwrap_or("").split(',') {
        let p = part.trim().to_ascii_lowercase();
        if super::channels::is_uuid(&p) && !out.contains(&p) && out.len() < MAX_TRIAL_ACCOUNTS {
            out.push(p);
        }
    }
    out
}

/// 장치 설정 — 기동 때 한 번.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub on: bool,
    pub accounts: Vec<String>,
    /// 시험을 열 수 있는 에이전트.
    pub openers: Vec<String>,
}

pub fn device() -> &'static Device {
    static D: OnceLock<Device> = OnceLock::new();
    D.get_or_init(|| Device {
        on: parse_device(std::env::var(DEVICE_ENV).ok().as_deref()),
        accounts: parse_accounts(std::env::var(ACCOUNTS_ENV).ok().as_deref()),
        openers: parse_accounts(std::env::var(OPENERS_ENV).ok().as_deref()),
    })
}

/// 시험 장치가 쓰는 권한(쓰기 역할). 다 있을 때만 도구와 루프가 켜진다.
pub const SWITCH_TRIAL_PRIVILEGES: &[(&str, &str)] = &[
    ("switch_trial", "SELECT"),
    ("switch_trial", "INSERT"),
    ("switch_trial", "UPDATE"),
    ("switch_value", "SELECT"),
    ("switch_value", "INSERT"),
    ("switch_value", "UPDATE"),
    ("switch_value", "DELETE"),
    // 판정이 세는 칸.
    ("measure_event.kind", "SELECT"),
    ("measure_event.account_id", "SELECT"),
    ("measure_event.created_at", "SELECT"),
    ("measure_event.detail", "SELECT"),
    // 결과 줄 뒤의 깨움 행.
    ("agent_wake", "INSERT"),
    // 시험 계정이 에이전트인가.
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
];

/// 시험을 열 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 장치가 꺼져 있다.
    TrialOff,
    /// 등록부에 없는 키.
    UnknownSwitch,
    /// 그 스위치가 받는 값이 아니다.
    BadValue,
    /// 그 (키, 값)의 통과 조건이 코드에 없다.
    NoSpec,
    /// 전체 값이 이미 그 값이다.
    AlreadySet,
    /// 부른 이가 시험을 열 수 있는 목록에 없다.
    NotOpener,
    /// 시험 계정 목록에 없다.
    NotTrialAccount,
    /// 연 이와 시험 계정이 같다 — 제 시험을 제 행동으로 채울 수 없다.
    SelfTrial,
    /// 시험 계정이 에이전트가 아니다(또는 없다).
    NotAgent,
    /// 그 스위치의 시험이 이미 열려 있다.
    TrialOpen,
    /// 24시간 안에 [`MAX_OPENS_PER_DAY`] 번 열었다.
    TooManyTrials,
    /// 사람 카드로만 바꾸는 스위치다 — 카드 전용 등급이거나, 카드 장치가 켜져 있고 다른 스위치와 순서로 묶였거나 예행 중이다.
    CardManaged,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::TrialOff => "trial_off",
            Refusal::UnknownSwitch => "unknown_switch",
            Refusal::BadValue => "bad_value",
            Refusal::NoSpec => "no_spec",
            Refusal::AlreadySet => "already_set",
            Refusal::NotOpener => "not_opener",
            Refusal::NotTrialAccount => "not_trial_account",
            Refusal::SelfTrial => "self_trial",
            Refusal::NotAgent => "not_agent",
            Refusal::TrialOpen => "trial_open",
            Refusal::TooManyTrials => "too_many_trials",
            Refusal::CardManaged => "card_managed",
        }
    }
}

/// DB 를 보기 전의 판정(순수) — 지난 것은 (등록부 줄, 받는 값 글자, 통과 조건).
pub fn precheck<'a>(
    dev: &Device,
    specs: &'a [Spec],
    key: &str,
    value: &str,
    account: &str,
    opener: &str,
    current: impl Fn(&Switch) -> &'static str,
) -> Result<(&'static Switch, &'static str, &'a Spec), Refusal> {
    if !dev.on {
        return Err(Refusal::TrialOff);
    }
    let opener = opener.trim().to_ascii_lowercase();
    if !dev.openers.contains(&opener) {
        return Err(Refusal::NotOpener);
    }
    let sw = switches::find(key).ok_or(Refusal::UnknownSwitch)?;
    if sw.grade == Grade::CardOnly {
        return Err(Refusal::CardManaged);
    }
    let target = switches::accept(sw, value).ok_or(Refusal::BadValue)?;
    let spec = specs
        .iter()
        .find(|s| s.key == sw.key && s.target == target && spec_well_formed(s))
        .ok_or(Refusal::NoSpec)?;
    if current(sw) == target {
        return Err(Refusal::AlreadySet);
    }
    let account = account.trim().to_ascii_lowercase();
    if !dev.accounts.contains(&account) {
        return Err(Refusal::NotTrialAccount);
    }
    if account == opener {
        return Err(Refusal::SelfTrial);
    }
    Ok((sw, target, spec))
}

/// 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 아직 조건을 못 채웠고 기한 전이다.
    Pending,
    Pass,
    Fail,
}

/// 조건마다 잰 값 → 판정(순수). `counts` 는 조건 차례다 — 길이가 다르면 못 잰 조건이 있는 것이라 통과가 아니다.
pub fn judge(criteria: &[Criterion], counts: &[i64], expired: bool) -> Verdict {
    let met = !criteria.is_empty()
        && criteria.len() == counts.len()
        && criteria.iter().zip(counts).all(|(c, n)| *n >= c.min);
    if met {
        Verdict::Pass
    } else if expired {
        Verdict::Fail
    } else {
        Verdict::Pending
    }
}

/// 닫힌 시험의 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// 통과 — 전체 줄을 썼다.
    Passed,
    /// 통과했지만 등급이 카드라 쓰지 않았다.
    NeedsCard,
    Failed,
    /// 판정 전에 걷었다(조건·등록부에서 빠진 키).
    Withdrawn,
}

impl Closed {
    pub fn status(self) -> &'static str {
        match self {
            Closed::Passed => "passed",
            Closed::NeedsCard => "needs_card",
            Closed::Failed => "failed",
            Closed::Withdrawn => "withdrawn",
        }
    }
}

/// 판정과 등급 → 닫는 상태(순수). `Pending` 은 닫지 않는다.
pub fn closing(v: Verdict, grade: Grade) -> Option<Closed> {
    match (v, grade) {
        (Verdict::Pending, _) => None,
        (Verdict::Fail, _) => Some(Closed::Failed),
        (Verdict::Pass, Grade::Auto) => Some(Closed::Passed),
        (Verdict::Pass, Grade::Card | Grade::CardOnly) => Some(Closed::NeedsCard),
    }
}

/// 판정 근거(순수) — 조건마다 이름·필요 값·잰 값·채웠는가. 글·핸들은 없다.
pub fn result_json(criteria: &[Criterion], counts: &[i64]) -> Value {
    Value::Array(
        criteria
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let got = counts.get(i).copied();
                json!({ "name": c.name, "kind": c.kind, "need": c.min, "got": got,
                        "met": got.is_some_and(|g| g >= c.min) })
            })
            .collect(),
    )
}

/// 결과 줄 본문(순수) — 시험을 연 에이전트가 깨어나 읽는 사유다. 조건마다 필요 값·잰 값을 싣는다.
pub fn line_body(key: &str, target: &str, closed: Closed, result: &Value) -> String {
    let head = match closed {
        Closed::Passed => format!("스위치 시험 통과 — `{key}` 를 `{target}` 로 켰다(전체)"),
        Closed::NeedsCard => format!(
            "스위치 시험 통과 — `{key}` = `{target}` 은 등급이 카드라 켜지 않았다. 사람의 확인이 필요하다"
        ),
        Closed::Failed => {
            format!("스위치 시험 실패 — `{key}` = `{target}` 을 켜지 않았다. 시험 범위는 걷었다")
        }
        Closed::Withdrawn => {
            format!("스위치 시험을 걷었다 — `{key}` = `{target}` 의 통과 조건이 이 서버에 없다")
        }
    };
    let rows: Vec<String> = result
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| {
                    format!(
                        "{} {}: 필요 {} · 잰 값 {}",
                        if r["met"].as_bool() == Some(true) {
                            "✓"
                        } else {
                            "✗"
                        },
                        r["name"].as_str().unwrap_or("?"),
                        r["need"],
                        r["got"]
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if rows.is_empty() {
        head
    } else {
        format!("{head}\n{}", rows.join("\n"))
    }
}

/// 결과 줄 meta(순수) — `turn.wake` 의 `wake` 꼴에 `switchTrial` 을 더한 것.
pub fn line_meta(
    trial: &str,
    key: &str,
    target: &str,
    closed: Closed,
    result: &Value,
    wake_at: &str,
) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("wake"));
    meta.insert(
        "wake".into(),
        json!({ "wakeAt": wake_at, "reason": format!("switch trial {} — {key}", closed.status()) }),
    );
    meta.insert(
        "switchTrial".into(),
        json!({ "id": trial, "key": key, "target": target, "status": closed.status(), "criteria": result }),
    );
    meta
}

/// 24시간 안에 그 스위치로 연 시험 수 — `$1` 키.
pub const RECENT_OPENS_SQL: &str = "select count(*)::int8 from switch_trial \
      where key = $1 and opened_at > now() - interval '24 hours'";
/// 그 계정이 에이전트인가 — `$1` 계정.
pub const IS_AGENT_SQL: &str =
    "select exists (select 1 from account where id = $1::uuid and kind = 'agent')";
/// 시험 행 — `$1` 키, `$2` 값, `$3` 시험 계정, `$4` 연 이, `$5` 채널, `$6` 스레드 뿌리, `$7` 기한(초), `$8` 연 턴의 일.
pub const INSERT_TRIAL_SQL: &str = "insert into switch_trial \
        (key, target, account_id, opened_by, channel_id, thread_root_id, deadline_at, auth_work_id) \
      values ($1, $2, $3::uuid, $4::uuid, $5::uuid, $6::uuid, now() + make_interval(secs => $7::int8), $8::uuid) \
      returning id::text, to_char(deadline_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";
/// 시험 범위 줄 — `$1` 키, `$2` 범위(`account:<id>`), `$3` 값, `$4` 적은 이.
pub const PUT_SCOPED_SQL: &str = "insert into switch_value (key, scope, value, updated_by) \
      values ($1, $2, $3, $4::uuid) \
      on conflict (key, scope) do update set value = excluded.value, updated_at = now(), updated_by = excluded.updated_by";
/// 열린 시험 — 오래된 것부터. 칸: id · 키 · 값 · 시험 계정 · 연 이 · 채널 · 스레드 뿌리 · 기한이 지났는가 · 연 턴의 일.
pub const OPEN_TRIALS_SQL: &str = "select id::text, key, target, account_id::text, opened_by::text, channel_id::text, \
            thread_root_id::text, deadline_at <= now(), auth_work_id::text \
       from switch_trial where status = 'open' order by opened_at limit $1";
/// 조건 하나의 잰 값 — `$1` 시험 id, `$2` kind, `$3` detail 칸(없으면 null), `$4` 그 값.
/// 시험 계정이 시험이 열린 뒤 남긴, 시험 값이 적용된 표지([`TRIAL_MARK`])가 있는 줄만 센다. 시험을 연 이의 줄은 세지 않는다(연 이 = 시험 계정은 열 때도 막는다).
pub const COUNT_SQL: &str = "select count(*)::int8 from measure_event e join switch_trial t on t.id = $1::uuid \
      where e.kind = $2 and e.account_id = t.account_id and e.account_id is distinct from t.opened_by \
        and e.created_at >= t.opened_at \
        and e.detail->>'trial' = 'true' \
        and ($3::text is null or e.detail->>$3 = $4)";
/// 시험 닫기 — `$1` 시험 id, `$2` 상태, `$3` 근거. 열려 있을 때만 닫는다(두 번 닫지 않는다).
pub const CLOSE_SQL: &str = "update switch_trial set status = $2, closed_at = now(), result = $3::jsonb \
      where id = $1::uuid and status = 'open' returning id::text";
/// 시험 범위 줄 걷기 — `$1` 키, `$2` 범위.
pub const DROP_SCOPED_SQL: &str = "delete from switch_value where key = $1 and scope = $2";
/// 열린 시험이 없는 시험 범위 줄 걷기 — 시험 행이 닫기를 거치지 않고 사라졌을 때(채널·계정 삭제의 cascade) 남는 줄이다.
/// 전체 줄(`all`)은 건드리지 않는다.
pub const SWEEP_ORPHANS_SQL: &str = "delete from switch_value v where v.scope like 'account:%' \
        and not exists (select 1 from switch_trial t \
                         where t.status = 'open' and t.key = v.key and 'account:' || t.account_id::text = v.scope)";
/// 전체 줄 쓰기 — `$1` 키, `$2` 값. 적은 이는 비운다(서버 판정기).
pub const PUT_ALL_SQL: &str = "insert into switch_value (key, scope, value, updated_by) values ($1, 'all', $2, null) \
      on conflict (key, scope) do update set value = excluded.value, updated_at = now(), updated_by = null";

/// 연 시험.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub id: String,
    pub deadline_at: String,
}

/// 시험 열기의 DB 쪽 — [`precheck`] 를 지난 뒤에 부른다. 한 거래에서 시험 행과 시험 범위 줄을 쓴다.
#[allow(clippy::too_many_arguments)]
pub async fn open(
    write: &PgPool,
    sw: &Switch,
    target: &str,
    spec: &Spec,
    account: &str,
    opener: &str,
    channel: &str,
    root: &str,
    cause: Option<&str>,
) -> sqlx::Result<Result<Opened, Refusal>> {
    let account = account.trim().to_ascii_lowercase();
    if account == opener.trim().to_ascii_lowercase() {
        return Ok(Err(Refusal::SelfTrial));
    }
    let mut tx = write.begin().await?;
    switches::lock_writes(&mut tx).await?;
    if super::switch_card::manages(&mut tx, sw.key).await? {
        return Ok(Err(Refusal::CardManaged));
    }
    let is_agent: bool = sqlx::query_scalar(IS_AGENT_SQL)
        .bind(&account)
        .fetch_one(&mut *tx)
        .await?;
    if !is_agent {
        return Ok(Err(Refusal::NotAgent));
    }
    let recent: i64 = sqlx::query_scalar(RECENT_OPENS_SQL)
        .bind(sw.key)
        .fetch_one(&mut *tx)
        .await?;
    if recent >= MAX_OPENS_PER_DAY {
        return Ok(Err(Refusal::TooManyTrials));
    }
    // 결과 알림은 이 턴이 끝난 뒤에 선다 — 연 턴의 일을 지금 적어 둔다.
    let work = super::wake_origin::handed_work(&mut tx, opener, cause).await;
    let row: (String, String) = match sqlx::query_as(INSERT_TRIAL_SQL)
        .bind(sw.key)
        .bind(target)
        .bind(&account)
        .bind(opener)
        .bind(channel)
        .bind(root)
        .bind(spec.deadline_secs)
        .bind(&work)
        .fetch_one(&mut *tx)
        .await
    {
        Ok(r) => r,
        Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") => {
            return Ok(Err(Refusal::TrialOpen));
        }
        Err(e) => return Err(e),
    };
    sqlx::query(PUT_SCOPED_SQL)
        .bind(sw.key)
        .bind(switches::account_scope(&account))
        .bind(target)
        .bind(opener)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Ok(Opened {
        id: row.0,
        deadline_at: row.1,
    }))
}

/// 열린 시험 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTrial {
    pub id: String,
    pub key: String,
    pub target: String,
    pub account_id: String,
    pub opened_by: Option<String>,
    pub channel_id: String,
    pub thread_root_id: String,
    pub expired: bool,
    /// 시험을 연 턴의 일(`auth_work.id`). 모르면 `None`.
    pub work: Option<String>,
}

/// 닫힌 시험 — 결과 줄을 세우는 데 쓴다.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    pub trial: OpenTrial,
    pub closed: Closed,
    pub result: Value,
}

/// 시험 하나 닫기 — 한 거래에서 상태·시험 범위 줄·(통과이고 저절로일 때만) 전체 줄. 이미 닫혔으면 `false`.
pub async fn close(
    write: &PgPool,
    t: &OpenTrial,
    closed: Closed,
    result: &Value,
) -> sqlx::Result<bool> {
    let mut tx = write.begin().await?;
    switches::lock_writes(&mut tx).await?;
    let hit: Option<String> = sqlx::query_scalar(CLOSE_SQL)
        .bind(&t.id)
        .bind(closed.status())
        .bind(result.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    if hit.is_none() {
        return Ok(false);
    }
    sqlx::query(DROP_SCOPED_SQL)
        .bind(&t.key)
        .bind(switches::account_scope(&t.account_id))
        .execute(&mut *tx)
        .await?;
    if closed == Closed::Passed {
        sqlx::query(PUT_ALL_SQL)
            .bind(&t.key)
            .bind(&t.target)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// 판정 한 바퀴 — 열린 시험마다 세고, 닫을 것은 닫는다. 닫은 시험들을 돌려준다(결과 줄은 부른 쪽이 세운다).
/// `specs` 는 통과 조건 표다(운영은 [`SPECS`], 시험은 제 표를 준다).
pub async fn judge_open(write: &PgPool, specs: &[Spec]) -> sqlx::Result<Vec<Settled>> {
    type Row = (
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        bool,
        Option<String>,
    );
    // 시험 행 없이 남은 시험 범위 줄부터 걷는다(시험 행과 그 줄은 한 거래에서 서므로 열리는 중인 시험의 줄은 안 걸린다).
    sqlx::query(SWEEP_ORPHANS_SQL).execute(write).await?;
    let rows: Vec<Row> = sqlx::query_as(OPEN_TRIALS_SQL)
        .bind(MAX_OPEN_PER_TICK)
        .fetch_all(write)
        .await?;
    let open = rows.into_iter().map(|r| OpenTrial {
        id: r.0,
        key: r.1,
        target: r.2,
        account_id: r.3,
        opened_by: r.4,
        channel_id: r.5,
        thread_root_id: r.6,
        expired: r.7,
        work: r.8,
    });
    let mut out = Vec::new();
    for t in open {
        let sw = switches::find(&t.key);
        let spec = specs
            .iter()
            .find(|s| s.key == t.key && s.target == t.target && spec_well_formed(s));
        let (closed, result) = match (sw, spec) {
            (Some(sw), Some(spec)) if switches::accept(sw, &t.target).is_some() => {
                let mut counts = Vec::with_capacity(spec.criteria.len());
                for c in spec.criteria {
                    let n: i64 = sqlx::query_scalar(COUNT_SQL)
                        .bind(&t.id)
                        .bind(c.kind)
                        .bind(c.detail.map(|d| d.0))
                        .bind(c.detail.map(|d| d.1))
                        .fetch_one(write)
                        .await?;
                    counts.push(n);
                }
                let Some(closed) = closing(judge(spec.criteria, &counts, t.expired), sw.grade)
                else {
                    continue;
                };
                (closed, result_json(spec.criteria, &counts))
            }
            _ => (Closed::Withdrawn, Value::Array(Vec::new())),
        };
        if close(write, &t, closed, &result).await? {
            super::measure::record(super::measure::Event {
                kind: KIND_SWITCH_TRIAL,
                account_id: Some(t.account_id.clone()),
                channel_id: Some(t.channel_id.clone()),
                thread_root_id: Some(t.thread_root_id.clone()),
                ref_id: Some(t.id.clone()),
                value: Some(i64::from(matches!(
                    closed,
                    Closed::Passed | Closed::NeedsCard
                ))),
                detail: Some(
                    json!({ "key": t.key, "target": t.target, "verdict": closed.status() }),
                ),
            });
            out.push(Settled {
                trial: t,
                closed,
                result,
            });
        }
    }
    Ok(out)
}

/// 예약 행 — `$1` 담당, `$2` 채널, `$3` 결과 줄, `$4` 깨울 시각, `$5` 시험을 연 턴의 일.
const WAKE_SQL: &str = "insert into agent_wake (account_id, channel_id, message_id, wake_at, auth_work_id) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::timestamptz, $5::uuid)";

/// 결과 줄 + 시험을 연 에이전트 깨움. 작성자는 시험을 연 에이전트다(한도 대기 줄과 같은 꼴 — 사람 글 갈래를 타지 않고,
/// 깨어난 턴은 사람 턴으로 읽히지 않는다). 연 이가 지워졌으면 줄을 세우지 않는다(`false`).
pub async fn notify(st: &PostState, s: &Settled) -> sqlx::Result<bool> {
    let Some(opener) = s.trial.opened_by.as_deref() else {
        return Ok(false);
    };
    let channel = s.trial.channel_id.as_str();
    let wake_at = iso_ms(now_ms());
    let audience = audience_for(&st.write, channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, channel).await?;
    let input = PostBody {
        body: line_body(&s.trial.key, &s.trial.target, s.closed, &s.result),
        attachment_ids: Vec::new(),
        thread_root: Some(s.trial.thread_root_id.clone()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta: line_meta(
            &s.trial.id,
            &s.trial.key,
            &s.trial.target,
            s.closed,
            &s.result,
            &wake_at,
        ),
        wake: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let posted = post_in_tx(
        st, channel, opener, true, &input, None, &audience, is_dm, &origin,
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
    sqlx::query(WAKE_SQL)
        .bind(opener)
        .bind(channel)
        .bind(&message)
        .bind(&wake_at)
        .bind(&s.trial.work)
        .execute(&st.write)
        .await?;
    Ok(true)
}

/// 루프의 tick 하나 — 판정하고, 닫은 시험마다 결과 줄을 세운다. 줄을 못 세워도 닫힘은 남는다(로그 한 줄).
pub async fn tick(st: &PostState, specs: &[Spec]) -> sqlx::Result<usize> {
    let settled = judge_open(&st.write, specs).await?;
    for s in &settled {
        match notify(st, s).await {
            Ok(true) => {}
            Ok(false) => eprintln!(
                "front: switch trial {} closed — no line (opener gone or post refused)",
                s.closed.status()
            ),
            Err(e) => eprintln!(
                "front: switch trial {} closed — line failed ({})",
                s.closed.status(),
                crate::db_trace::kind(&e)
            ),
        }
    }
    Ok(settled.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::switches::{CRED_NO_BUSY, WAIT_BASIS};

    const ACC: &str = "11111111-1111-4111-8111-111111111111";
    const OPN: &str = "33333333-3333-4333-8333-333333333333";
    const CRIT: &[Criterion] = &[
        Criterion {
            name: "refused",
            kind: "objective.wait_basis",
            detail: Some(("verdict", "refused")),
            min: 1,
        },
        Criterion {
            name: "seen",
            kind: "objective.wait_basis",
            detail: None,
            min: 2,
        },
    ];
    const SPEC: Spec = Spec {
        key: "HARKROOM_WAIT_BASIS",
        target: "on",
        criteria: CRIT,
        deadline_secs: DEFAULT_DEADLINE_SECS,
        script: "do the thing",
    };

    fn dev() -> Device {
        Device {
            on: true,
            accounts: vec![ACC.to_owned()],
            openers: vec![OPN.to_owned()],
        }
    }

    /// 시킨 사람 잇기의 조건은 측정 줄이 실제로 내는 `step` 글자만 쓴다 — 오타면 시험이 영영 안 찬다.
    #[test]
    fn principal_criteria_name_steps_the_lease_can_record() {
        use crate::core::principal_shadow::{BRANCHES, change};
        let (a, b) = (Some("a"), Some("b"));
        let changes = [(None, None), (None, a), (a, None), (a, a), (a, b)];
        let steps: Vec<String> = BRANCHES
            .iter()
            .flat_map(|br| changes.map(|(x, y)| format!("{br}_{}", change(x, y))))
            .collect();
        for c in PRINCIPAL_ASK_ON.iter().chain(PRINCIPAL_WAKE_ON) {
            let (k, v) = c.detail.unwrap();
            assert_eq!(k, "step");
            assert!(steps.iter().any(|s| s == v), "{v}");
        }
        let place = ("c", "t");
        let e = crate::core::measure::principal_shadow_event(
            "a",
            place,
            "l",
            "wake",
            true,
            Some(("filled", true)),
        );
        let d = e.detail.unwrap();
        assert_eq!(d["step"], "wake_filled");
        assert_eq!(d[TRIAL_MARK], true);
        for ruled in [None, Some(("filled", false))] {
            let e =
                crate::core::measure::principal_shadow_event("a", place, "l", "wake", true, ruled);
            assert!(e.detail.unwrap().get(TRIAL_MARK).is_none());
        }
    }

    #[test]
    fn the_shipped_spec_table_is_well_formed() {
        for s in SPECS {
            assert!(spec_well_formed(s), "{}", s.key);
        }
        assert!(spec_well_formed(&SPEC));
        // 기본값으로 「켜는」 시험·조건 없는 시험·등록부 밖 키는 꼴이 아니다.
        assert!(!spec_well_formed(&Spec {
            target: "off",
            ..SPEC
        }));
        assert!(!spec_well_formed(&Spec {
            criteria: &[],
            ..SPEC
        }));
        assert!(!spec_well_formed(&Spec {
            key: "HARKROOM_OBJECTIVE_LOOP",
            ..SPEC
        }));
        assert!(!spec_well_formed(&Spec {
            deadline_secs: 5,
            ..SPEC
        }));
        assert!(!spec_well_formed(&Spec {
            script: " ",
            ..SPEC
        }));
        // 판정 자신이 남기는 줄은 조건이 될 수 없다.
        assert!(!spec_well_formed(&Spec {
            criteria: &[Criterion {
                name: "self",
                kind: KIND_SWITCH_TRIAL,
                detail: None,
                min: 1,
            }],
            ..SPEC
        }));
    }

    /// V3·V4·V9a 의 조건은 그 스위치가 **실제로 남기는 줄**로 채워진다 — 줄을 짓는 함수의 출력을 조건과 견준다.
    /// 시험 값이 닿지 않은 줄에는 표지가 없어 어느 조건도 채우지 않는다.
    #[test]
    fn the_new_criteria_match_the_lines_the_switches_write() {
        use crate::core::measure::Event;
        use crate::core::{ask_step_wake as v4, work as v9};
        use crate::loops::delegation_deadline::update_event;
        // `COUNT_SQL` 의 detail 조건과 같은 견줌(`->>` 는 글자로 꺼낸다).
        let cell = |e: &Event, k: &str| match e.detail.as_ref().and_then(|d| d.get(k)) {
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(v) => Some(v.to_string()),
            None => None,
        };
        let met = |sw: &Switch, e: &Event| -> Vec<&'static str> {
            spec_for(sw.key, "on")
                .unwrap()
                .criteria
                .iter()
                .filter(|c| {
                    let (k, v) = c.detail.unwrap();
                    c.kind == e.kind
                        && cell(e, TRIAL_MARK).as_deref() == Some("true")
                        && cell(e, k).as_deref() == Some(v)
                })
                .map(|c| c.name)
                .collect()
        };
        let v3 = &switches::NO_PROGRESS_WAKE;
        let up = |progress, woke, trial| update_event("d", ACC, "r", progress, woke, (true, trial));
        assert_eq!(
            met(v3, &up(true, false, true)),
            ["progress_news_left_lead_asleep"]
        );
        assert_eq!(
            met(v3, &up(false, true, true)),
            ["result_post_still_woke_lead"]
        );
        assert!(met(v3, &up(true, false, false)).is_empty());

        let step = |outcome, trial| {
            v4::event(
                "card",
                &v4::Judged {
                    step: "s1".into(),
                    assignee: Some(ACC.into()),
                    channel: ACC.into(),
                    root: ACC.into(),
                    outcome,
                    on: true,
                    trial,
                },
            )
        };
        let sw = &switches::ASK_STEP_WAKE;
        assert_eq!(
            met(sw, &step(v4::Outcome::Woken, true)),
            ["open_step_assignee_woken"]
        );
        assert_eq!(
            met(sw, &step(v4::Outcome::Done, true)),
            ["finished_step_left_alone"]
        );
        assert!(met(sw, &step(v4::Outcome::Hidden, true)).is_empty());
        assert!(met(sw, &step(v4::Outcome::Woken, false)).is_empty());

        let read = |row: serde_json::Value, ok| {
            v9::cost_read_events(&[row], "r", ok, |_| (true, true)).remove(0)
        };
        let sw = &switches::WORK_COST;
        let with = serde_json::json!({ "assigneeId": ACC, "cost": { "turns": 1 } });
        let without = serde_json::json!({ "assigneeId": ACC });
        assert_eq!(met(sw, &read(with, true)), ["cost_attached"]);
        assert_eq!(
            met(sw, &read(without.clone(), true)),
            ["row_without_tokens_left_bare"]
        );
        assert!(met(sw, &read(without, false)).is_empty());
    }

    #[test]
    fn the_device_is_on_only_with_on_and_accounts_are_uuids() {
        assert!(parse_device(Some(" ON ")));
        for off in [None, Some(""), Some("1"), Some("true"), Some("shadow")] {
            assert!(!parse_device(off), "{off:?}");
        }
        assert_eq!(
            parse_accounts(Some(&format!(" {ACC}, nope ,{},{ACC}", ACC.to_uppercase()))),
            vec![ACC.to_owned()]
        );
        assert!(parse_accounts(None).is_empty());
    }

    #[test]
    fn precheck_refuses_in_order() {
        let specs = [SPEC];
        let off = |_: &Switch| "off";
        let chk = |d: &Device, s: &[Spec], k: &str, v: &str, a: &str| {
            precheck(d, s, k, v, a, OPN, off)
                .map(|(sw, t, _)| (sw.key, t))
                .map_err(Refusal::code)
        };
        assert_eq!(
            chk(&Device::default(), &specs, WAIT_BASIS.key, "on", ACC),
            Err("trial_off")
        );
        assert_eq!(
            chk(&dev(), &specs, "HARKROOM_OBJECTIVE_LOOP", "on", ACC),
            Err("unknown_switch")
        );
        assert_eq!(
            chk(&dev(), &specs, WAIT_BASIS.key, "shadow", ACC),
            Err("bad_value")
        );
        // 조건이 코드에 없는 스위치·값은 열 수 없다 — 운영 표에 조건이 적힌 것만 열린다.
        assert_eq!(
            chk(&dev(), SPECS, CRED_NO_BUSY.key, "on", ACC),
            Err("no_spec")
        );
        assert!(chk(&dev(), SPECS, WAIT_BASIS.key, "on", ACC).is_ok());
        assert_eq!(
            chk(&dev(), &specs, CRED_NO_BUSY.key, "on", ACC),
            Err("no_spec")
        );
        assert_eq!(
            chk(&dev(), &specs, WAIT_BASIS.key, "off", ACC),
            Err("no_spec")
        );
        assert_eq!(
            chk(
                &dev(),
                &specs,
                WAIT_BASIS.key,
                "on",
                "22222222-2222-4222-8222-222222222222"
            ),
            Err("not_trial_account")
        );
        assert_eq!(
            chk(&dev(), &specs, WAIT_BASIS.key, " On ", &ACC.to_uppercase()),
            Ok((WAIT_BASIS.key, "on"))
        );
        // 연 이는 배포 목록의 에이전트만 — 목록이 비면 아무도 못 연다. 연 이 = 시험 계정도 안 된다.
        let by = |d: &Device, a: &str, o: &str| {
            precheck(d, &specs, WAIT_BASIS.key, "on", a, o, off)
                .map(|_| ())
                .map_err(Refusal::code)
        };
        assert_eq!(by(&dev(), ACC, ACC), Err("not_opener"));
        assert_eq!(
            by(
                &Device {
                    openers: Vec::new(),
                    ..dev()
                },
                ACC,
                OPN
            ),
            Err("not_opener")
        );
        assert_eq!(
            by(
                &Device {
                    openers: vec![OPN.to_owned(), ACC.to_owned()],
                    ..dev()
                },
                ACC,
                &ACC.to_uppercase()
            ),
            Err("self_trial")
        );
        assert_eq!(by(&dev(), ACC, &OPN.to_uppercase()), Ok(()));
        let on = |_: &Switch| "on";
        assert_eq!(
            precheck(&dev(), &specs, WAIT_BASIS.key, "on", ACC, OPN, on)
                .map(|_| ())
                .map_err(Refusal::code),
            Err("already_set")
        );
    }

    #[test]
    fn judge_passes_only_when_every_criterion_is_met() {
        assert_eq!(judge(CRIT, &[1, 2], false), Verdict::Pass);
        assert_eq!(judge(CRIT, &[5, 9], true), Verdict::Pass);
        assert_eq!(judge(CRIT, &[0, 2], false), Verdict::Pending);
        assert_eq!(judge(CRIT, &[1, 1], true), Verdict::Fail);
        // 못 잰 조건이 있으면 통과가 아니다.
        assert_eq!(judge(CRIT, &[1], false), Verdict::Pending);
        assert_eq!(judge(CRIT, &[1], true), Verdict::Fail);
        assert_eq!(judge(&[], &[], false), Verdict::Pending);
        assert_eq!(judge(&[], &[], true), Verdict::Fail);
    }

    #[test]
    fn only_auto_grade_is_written_on_pass() {
        assert_eq!(closing(Verdict::Pass, Grade::Auto), Some(Closed::Passed));
        assert_eq!(closing(Verdict::Pass, Grade::Card), Some(Closed::NeedsCard));
        assert_eq!(closing(Verdict::Fail, Grade::Auto), Some(Closed::Failed));
        assert_eq!(closing(Verdict::Fail, Grade::Card), Some(Closed::Failed));
        assert_eq!(closing(Verdict::Pending, Grade::Auto), None);
    }

    #[test]
    fn the_result_line_names_need_and_got() {
        let r = result_json(CRIT, &[1, 0]);
        assert_eq!(r[0]["met"], true);
        assert_eq!(r[1]["met"], false);
        let body = line_body("HARKROOM_WAIT_BASIS", "on", Closed::Failed, &r);
        assert!(body.contains("실패") && body.contains("✓ refused: 필요 1 · 잰 값 1"));
        assert!(body.contains("✗ seen: 필요 2 · 잰 값 0"));
        let meta = line_meta(
            "t1",
            "HARKROOM_WAIT_BASIS",
            "on",
            Closed::Failed,
            &r,
            "2026-01-01T00:00:00.000Z",
        );
        assert_eq!(meta["kind"], "wake");
        assert_eq!(meta["switchTrial"]["status"], "failed");
        assert!(line_body("K", "on", Closed::Passed, &r).contains("켰다"));
        assert!(line_body("K", "on", Closed::NeedsCard, &r).contains("카드"));
    }

    /// 쓰는 문장이 닿는 표·칸은 권한 목록에 있다.
    #[test]
    fn privileges_cover_the_tables_the_sql_touches() {
        let has = |t: &str, p: &str| {
            SWITCH_TRIAL_PRIVILEGES
                .iter()
                .any(|(a, b)| *a == t && *b == p)
        };
        for p in ["SELECT", "INSERT", "UPDATE"] {
            assert!(has("switch_trial", p));
        }
        for p in ["SELECT", "INSERT", "UPDATE", "DELETE"] {
            assert!(has("switch_value", p));
        }
        for c in ["kind", "account_id", "created_at", "detail"] {
            assert!(
                COUNT_SQL.contains(&format!("e.{c}"))
                    && has(&format!("measure_event.{c}"), "SELECT")
            );
        }
        // 전체 줄을 쓰는 문장은 닫기에서만 쓴다 — 도구가 쓰는 줄은 시험 범위다.
        assert!(PUT_ALL_SQL.contains("'all'") && !PUT_SCOPED_SQL.contains("'all'"));
        // 걷기는 시험 범위 줄만, 연 이의 줄은 세지 않는다.
        assert!(SWEEP_ORPHANS_SQL.contains("v.scope like 'account:%'"));
        assert!(COUNT_SQL.contains("e.account_id is distinct from t.opened_by"));
    }
}
