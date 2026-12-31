//! 턴 끝 판정을 턴 끝 자리에 잇는다(I2c). `shadow` 는 기록만, `on` 은 판정대로 **뿌리 작업을 닫는다**.
//!
//! - 턴 끝 자리는 턴 임대 끝내기(`POST /agent/turn-leases/{id}/end`, [`super::turn_lease_routes::end`])다. 임대가 끝난 뒤
//!   [`turn_ended`] 가 요청 밖에서 그 턴의 사실([`Facts`])을 읽고 [`judge`] 로 판정해, 그 턴이 맡았던 작업에
//!   [`EVENT_TURN_JUDGED`] 사건 한 줄을 남긴다. 뿌리 작업이면 「닫을 것」([`would_close`])도 같이 싣는다.
//! - **닫는 것은 뿌리 작업뿐이다**([`Mode::On`], [`close_root`]). 위임이 낳은 하위 작업은 위임 쪽(`work_shadow`)이 닫는다 — 여기서는
//!   건드리지 않는다. 뿌리도 아래 가운데 하나라도 있으면 닫지 않고 까닭을 사건에 적는다([`Skip`]):
//!   그 뿌리 아래 안 끝난 작업 · 그 스레드에서 그 에이전트의 살아 있는 임대(뒤 턴이 돌고 있다) · 그 작업으로 라우팅됐는데 아직
//!   안 읽힌 글(턴이 곧 뜬다) · 시킨 본인이 멈췄는데 그 작업에 다른 사람의 몫이 있다(소유자·admin 의 멈춤은 가리지 않는다).
//!   닫기는 라우팅과 같은 (스레드, 에이전트) 잠금 아래에서 한다 — 닫는 사이에 글이 그 작업으로 가지 않는다.
//! - **닫힌 뿌리는 다시 열지 않는다.** 닫힌 뒤 그 스레드에 온 글은 라우팅이 새 뿌리를 세우고(`work_route` 는 열린 작업만 찾는다),
//!   새 위임도 위임 쪽이 새 뿌리를 세워 그 밑에 하위 작업을 둔다. 한 스레드에 뿌리가 차례로 여럿 생긴다 — 뿌리 하나는 「한 번의
//!   부름에서 끝맺음까지」다. 작업을 못 찾은 판정(`work=none`)은 닫을 것이 없고, 사건도 작업 행도 만들지 않는다.
//! - 임대·위임·예약은 고치지 않는다. 쓰는 것은 `work_event` 줄, 측정 줄, 그리고 `on` 일 때 `work` 의 상태 칸뿐이다.
//!   (판정 뒤에 이어 도는 [`super::report_ack`] 는 따로다 — 스위치가 켜지면 자기 쓰기 풀로 보고된 위임 의무를 닫는다.)
//! - 사실은 「그 에이전트 × 그 스레드 × 임대가 선 뒤」 창으로 읽는다 — 턴마다 가르는 열쇠가 글에 없어, 같은 스레드에서 같은
//!   에이전트의 턴이 겹치면 서로의 글을 같이 본다(근삿값). 겹쳤는지는 판정마다 적는다(`overlap`) — 오판 비율의 윗값이다.
//! - 취소는 감사 줄(`agent.turn.canceled`)로 읽는다. 시킨 본인이 멈춘 줄(`via` 나 `stoppedBy` 가 `requester`)은 그 사람이 시킨 턴에만 읽는다. 스레드가 적힌 줄은 그 스레드의 턴만 취소로 읽고, 스레드가 없는 옛 줄은
//!   채널까지만 가른다. 감사 줄이 임대 끝보다 늦게 적힐 수 있어 판정을 [`SETTLE_DELAY`] 만큼 늦춘다. 새 부름이 밀어낸 턴은 적힌 곳이 없다.
//! - 임대가 끝내기 없이 만료되거나 다시 주기로 접힌 턴은 이 자리를 지나지 않는다(판정 없음) — 늦은 판정([`late_sweep`])이 켜져 있으면
//!   그것이 줍고, 아니면 그렇게 남은 뿌리는 [`sweep`] 이 적는다.
//! - 기다리는 판정은 [`QUEUE_MAX`] 개까지다. 넘으면 그 판정은 버리고 측정 한 줄을 남긴다(작업은 열린 채 남아 늦은 판정이나 [`sweep`] 몫이 된다).
//! - 늦은 판정(FX2b, [`late_sweep`]): 위임 기한 루프(문지기 아래)가 [`LATE_EVERY`] 에 한 번 부른다. 열린 작업이 있는 (스레드, 담당)의
//!   **마지막 임대**만 보고, 그 임대가 ① 끝났는데 [`LATE_ENDED_SEC`] 넘게 판정 사건이 없다(`unjudged` — 줄이 넘쳤거나 기다리는 사이
//!   서버가 다시 떴다) ② 끝내기 없이 만료된 지 [`LATE_EXPIRED_SEC`] 가 넘었다(`expired`) ③ 판정은 됐는데 그 뒤에 아래 작업이 뒤늦게
//!   맞춰져 닫혔다(`resync` — 판정 때는 「아래 안 끝난 작업」으로 기다렸다) 가운데 하나면 **같은 판정·같은 뒷일**(닫기·다시 부름·멈춤)을
//!   태운다. 뿌리만이 아니라 맡은 작업 전부가 대상이다. 판정하면 그 임대의 판정 사건이 남아 다시 줍지 않는다(다시 불러 새 턴이 서면
//!   마지막 임대가 바뀐다). 스위치 [`LATE_SWITCH_ENV`](`off`(기본) | `shadow` | `on`) — `shadow` 는 「주웠을 것」을 측정 한 줄로만 남긴다.
//!   읽는 칸은 판정이 이미 읽는 것뿐이다(임대의 여섯 칸·작업·작업 사건). 사실은 판정하는 때에 읽는다 — 임대가 끝난 직후가 아니다.
//! - 켬: 언제나(옛 스위치 `HARKROOM_TURN_END_JUDGE` 는 걷었다) — [`TURN_JUDGE_PRIVILEGES`] 가 다 있을 때.
//!   [`TURN_CLOSE_PRIVILEGES`] 까지 있으면 닫는다. 없으면 `shadow` 로 돈다.
//! - 옛 뿌리 훑기 [`sweep`]: `on` 일 때 기동 때와 그 뒤 [`SWEEP_EVERY`] 마다, [`SWEEP_AGE`] 넘게 고쳐지지 않았고 움직임이 없는
//!   (살아 있는 임대·열린 카드·예약·열린 하위 위임·안 끝난 하위 작업이 하나도 없는) 뿌리에 `root.kept` 사건을 남긴다. **취소하지 않는다** —
//!   일을 끝내는 것은 턴의 결말과 사람뿐이다(소유자 결정 2026-12-31). 사람에게 보이는 일은 멈춘 일 기록([`super::stalled_work`])의 몫이다.
//!   열린 PR 감시가 붙은 뿌리는 적지 않는다(PR 감시 표를 읽을 수 있을 때). 마지막 턴이 `waiting` 을 선언했거나, 라우팅된 글이 아직 안 읽힌
//!   뿌리는 [`SWEEP_WAITING_AGE`] 를 넘겨야 적고 까닭을 `waiting`·`unread` 로 적는다.
//! - 멈춘 턴의 뿌리([`settle_stopped`]): `on` 이면 위임 기한 루프가 [`STOPPED_EVERY`] 에 한 번, 사람이 멈춘 턴이 남긴 열린 뿌리를
//!   움직일 것이 없을 때 `canceled` 로 닫는다. 사람의 멈춤을 마저 적용하는 것이라 [`sweep`] 과 어긋나지 않는다.
use super::work;
pub use super::work_shadow::{Facts, Verdict, judge};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 판정 그림자가 쓰는 권한 — 읽기와 `work_event` 한 줄 넣기. 시퀀스는 `work::WORK_SEQUENCE_PRIVILEGES`.
/// 임대 표는 읽는 칸만 적는다(토큰 해시는 읽지 않는다). 없으면 `main.rs` 가 켜지 않는다(나머지는 그대로 돈다).
pub const TURN_JUDGE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.channel_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("secret_turn_lease.shadow_principal_id", "SELECT"),
    ("message", "SELECT"),
    ("agent_wake", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.detail", "SELECT"),
    ("work", "SELECT"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
];

/// 닫기([`Mode::On`])에 더 드는 권한 — 작업 상태 칸 고치기와 「아직 안 읽힌 글」 읽기. 없으면 `shadow` 로 돈다.
pub const TURN_CLOSE_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "UPDATE"),
    ("inbox.account_id", "SELECT"),
    ("inbox.message_id", "SELECT"),
    ("inbox.read_at", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("audit_log.actor_id", "SELECT"),
];

/// 멈춘 턴의 뿌리 마저 닫기([`settle_stopped`])에 더 드는 읽기. 없으면 그것만 돌지 않는다.
pub const STOPPED_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("audit_log.actor_id", "SELECT"),
    ("wake.account_id", "SELECT"),
    ("wake.message_id", "SELECT"),
    ("wake.state", "SELECT"),
];

/// 턴 끝 판정을 남기는 사건 종류.
pub const EVENT_TURN_JUDGED: &str = "turn.judged";
/// 임대가 끝난 뒤 사실을 읽기까지 기다리는 시간 — 취소의 감사 줄·정리가 임대 끝보다 늦게 적힐 수 있다.
pub const SETTLE_DELAY: Duration = Duration::from_secs(3);
/// 오래 움직임이 없는 뿌리를 열어 둔 채 남기는 사건 종류. 앞 판은 이런 뿌리를 `canceled` 로 접고 `root.swept` 를 남겼다 — 옛 줄에만 있다.
pub const EVENT_ROOT_KEPT: &str = "root.kept";
/// 기다리는 판정 수 상한 — 판정은 하나씩 돌고([`GATE`]) 나머지는 여기까지만 줄을 선다.
pub const QUEUE_MAX: usize = 256;
/// 이만큼 고쳐지지 않은 뿌리부터 적는다.
pub const SWEEP_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// 마지막 턴이 `waiting` 을 선언한 뿌리는 이만큼 고쳐지지 않아야 적는다.
pub const SWEEP_WAITING_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 훑는 간격.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);
/// 한 번에 적는 뿌리 수 상한.
pub const SWEEP_MAX: i64 = 500;

/// 늦은 판정(FX2b) 스위치 환경 변수.
pub const LATE_SWITCH_ENV: &str = "HARKROOM_LATE_JUDGE";
/// 늦은 판정 간격 — 기한 루프는 더 자주 돌지만 이만큼에 한 번만 훑는다.
pub const LATE_EVERY: Duration = Duration::from_secs(60);
/// 끝난 임대에 판정 사건이 이만큼 없으면 판정을 놓친 것으로 본다(초) — 보통의 판정은 [`SETTLE_DELAY`] 뒤 곧 적힌다.
pub const LATE_ENDED_SEC: i32 = 60;
/// 끝내기 없이 만료된 뒤 이만큼 지나야 본다(초) — 러너의 늦은 끝내기를 기다린다.
pub const LATE_EXPIRED_SEC: i32 = 120;
/// 끝난(만료된) 지 이보다 오래된 임대는 보지 않는다(초) — 그런 뿌리는 [`sweep`] 몫이다.
pub const LATE_MAX_AGE_SEC: i32 = 24 * 60 * 60;
/// 한 번 훑을 때 판정하는 임대 수 상한.
pub const LATE_BATCH: i64 = 20;

/// 멈춘 턴의 뿌리를 마저 닫으려고 훑는 간격.
pub const STOPPED_EVERY: Duration = Duration::from_secs(60);
/// 멈춘 때와 마지막 턴의 끝에서 이만큼 지나야 닫는다 — 보통의 판정이 먼저다.
pub const STOPPED_QUIET: Duration = Duration::from_secs(60);
/// 한 번에 닫는 뿌리 수 상한.
pub const STOPPED_BATCH: i64 = 50;
/// 닫을 뿌리를 찾는 문장의 시간 상한(밀리초). 넘으면 그 회차는 건너뛴다 — 같은 루프의 위임 기한을 늦추지 않는다.
const STOPPED_FIND_MS: u32 = 5_000;
/// 이 훑기가 닫을 때 사건에 적는 까닭([`Close::by`]).
const BY_STOPPED: &str = "stopped";
/// 멈춘 턴의 끝에서 닫을 때 사건에 적는 까닭([`would_close`]).
const BY_CANCELED: &str = "canceled";
/// 실패를 알린 턴의 끝에서 닫을 때 사건에 적는 까닭([`would_close`]).
const BY_FAIL: &str = "fail";

/// 사람에게 건 열린 카드(답도 닫힘도 없는 것) — 지워진 글·권한 카드·막혀서 서버가 세운 카드(`stuck_card`)는 뺀다(`loops::plan_progress::CARDS_SQL` 과 같은 규칙).
macro_rules! open_ask {
    ($agent:literal, $thread:literal) => {
        concat!(
            "exists (select 1 from message q where q.thread_root_id = ",
            $thread,
            " and q.author_id = ",
            $agent,
            " and q.deleted_at is null and q.meta ? 'ask' and not (q.meta ? 'permissionRequest') and not (q.meta ? 'stuckCard') \
               and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedAt' is null)"
        )
    };
}

/// 걸려 있는 예약 — 그 스레드에 걸었거나 그 스레드로 보고하기로 한 것(`loops::delegation_deadline` 과 같은 규칙).
macro_rules! pending_wake {
    ($agent:literal, $thread:literal) => {
        concat!(
            "exists (select 1 from agent_wake k join message km on km.id = k.message_id where k.account_id = ",
            $agent,
            " and k.fired_at is null and k.canceled_at is null and (coalesce(km.thread_root_id, km.id) = ",
            $thread,
            " or lower(km.meta->'wake'->'reportTo'->>'threadRootId') = ",
            $thread,
            "::text))"
        )
    };
}

/// 아직 턴이 되지 않은 깨움의 (담당, 스레드) — 그 스레드의 글로 깼거나, 울린 예약이 그 스레드로 보고하기로 한 것([`pending_wake`] 과
/// 같은 규칙). 라우팅 사건이 없는 깨움(카드 답·울린 예약·PR 감시·위임 소식)도 여기에는 있다. 스레드는 글자다.
macro_rules! open_wakes {
    () => {
        "(select ow.account_id as agent, v.thread from wake ow join message om on om.id = ow.message_id \
           cross join lateral (values (coalesce(om.thread_root_id, om.id)::text), \
                                      (lower(om.meta->'wake'->'reportTo'->>'threadRootId'))) v(thread) \
          where ow.state in ('pending', 'delivered') and v.thread is not null)"
    };
}

/// 자기가 넘긴 열린 위임 — 자기 조각(담당 = 위임자)은 하위 위임이 아니다. 그 스레드에서 넘긴 것뿐 아니라 결과를 그 스레드로
/// 돌려주기로 한 부름(보고처 `report_to_root_id`, P4)도 센다 — 다른 스레드에서 넘겼어도 보고처 쪽 목적은 그 부름을 기다리는 중이다.
macro_rules! open_sub_delegation {
    ($agent:literal, $thread:literal) => {
        concat!(
            "exists (select 1 from team_delegation sd join team_delegation_item si on si.delegation_id = sd.id \
              where sd.lead_account_id = ",
            $agent,
            " and (sd.thread_root_id = ",
            $thread,
            " or sd.report_to_root_id = ",
            $thread,
            ") and si.outcome is null and si.delegate_account_id <> sd.lead_account_id)"
        )
    };
}

/// 임대 `l` 의 턴을 멈춘 감사 줄 `a` 인가 — 스레드가 안 적힌 옛 줄은 채널까지만 가른다.
macro_rules! stop_line {
    () => {
        "a.action = 'agent.turn.canceled' and a.target = l.agent_id::text \
                 and a.at >= l.created_at and a.detail->>'channelId' = l.channel_id::text \
                 and coalesce(a.detail->>'threadRootId', l.thread_root_id::text) = l.thread_root_id::text"
    };
}

/// 작업 `k` 가 온전히 감사 줄 `a` 의 사람 것인가 — 작업이 선 뒤 그 자리에서 돈 턴이 전부 그 사람이 시킨 것이고, 그 작업으로 온 글도
/// 전부 그 사람의 것이다. 사람의 글은 쓴 사람으로, 에이전트의 글은 거기 적힌 시킨 사람으로 견준다. 모르는 것이 하나라도 있으면 아니다.
/// 담당 앞으로 서버가 쓴 줄(시킨 사람을 계산하지 않는다)은 세지 않는다.
macro_rules! solely_asked {
    () => {
        concat!(
            "(not exists (select 1 from secret_turn_lease o where o.agent_id = k.assignee_account_id and o.thread_root_id = k.thread_root_id \
                         and coalesce(o.ended_at, o.expires_at) >= k.created_at and ",
            super::cancel_requester::asked_by!("a.actor_id", "o."),
            " is not true) \
      and not exists (select 1 from work_event re \
                        left join message rm on rm.id = (case when re.payload->>'messageId' ~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' \
                                                              then (re.payload->>'messageId')::uuid end) \
                        left join account ra on ra.id = coalesce(rm.author_id, re.actor_account_id) \
                       where re.work_id = k.id and re.kind = 'message.routed' \
                         and not coalesce(rm.author_id = k.assignee_account_id and rm.shadow_principal_branch is null, false) \
                         and (case when ra.kind = 'human' then a.actor_id = ra.id else ",
            super::cancel_requester::asked_by!("a.actor_id", "rm."),
            " end) is not true))"
        )
    };
}

/// 사실 문장을 짓는다 — `$end` 는 임대의 끝 칸을 고르는 식, `$cond` 는 읽을 임대의 조건.
macro_rules! facts_sql {
    ($end:literal, $cond:literal) => {
        concat!(
            "with l as ( \
       select id, agent_id, channel_id, thread_root_id, cause_message_id, created_at, principal_account_id, \
              shadow_principal_id, ",
            $end,
            " from secret_turn_lease where id = $1::uuid and agent_id = $2::uuid and ",
            $cond,
            " ), mine as ( \
       select m.meta from message m join l on m.author_id = l.agent_id \
        where (m.thread_root_id = l.thread_root_id or m.id = l.thread_root_id) \
          and m.created_at >= l.created_at and m.deleted_at is null and m.kind = 'user' \
     ) \
     select l.channel_id::text, l.thread_root_id::text, l.cause_message_id::text, \
       exists (select 1 from mine where meta->>'kind' = 'report'), \
       (exists (select 1 from mine where meta->>'kind' = 'failure') \
         or exists (select 1 from message q where q.author_id = l.agent_id and q.thread_root_id = l.thread_root_id \
                      and q.created_at >= l.created_at and q.deleted_at is null and q.meta->'wake' ? 'quotaWait')), ",
    open_ask!("l.agent_id", "l.thread_root_id"),
    ", ",
    pending_wake!("l.agent_id", "l.thread_root_id"),
    ", ",
    open_sub_delegation!("l.agent_id", "l.thread_root_id"),
    ", exists (select 1 from mine), \
       exists (select 1 from audit_log a where ",
    stop_line!(),
    " and (",
    super::cancel_requester::not_by_requester!(),
    " or ",
    super::cancel_requester::asked_by!("a.actor_id", "l."),
    ")), \
       exists (select 1 from secret_turn_lease o where o.agent_id = l.agent_id and o.thread_root_id = l.thread_root_id \
                 and o.id <> l.id and o.created_at < l.ended_at and coalesce(o.ended_at, o.expires_at) > l.created_at) \
     from l"
        )
    };
}

/// 끝난 임대 하나의 사실 — `$1` 임대, `$2` 에이전트. 임대가 없거나 남의 것이거나 아직 안 끝났으면 0줄.
/// 돌려주는 칸: 채널·스레드·원인 글, [`Facts`] 의 일곱 칸(보고·실패·열린 카드·예약·하위 위임·글·취소), 그리고 겹친 턴이 있었는가
/// (같은 에이전트·같은 스레드의 다른 임대가 이 임대의 창과 겹친다).
/// 「실패」 칸은 실패 글뿐 아니라 **이 턴이 세운 한도 대기 줄**(`meta.wake.quotaWait`)도 센다 — 「대기 줄만」
/// ([`super::switches::QUOTA_WAIT_LINE_ONLY`])이 켜지면 실패 글 없이 그 줄만 서는데, 그 턴도 한도로 끝난 턴이다. 이 칸을 읽는
/// 자리(한도 대기 판정 [`verdict_for`] · 목적 루프의 `quota` 갈래 · 보고 「받음」 [`super::report_ack::eligible`])가 실패 글이
/// 섰을 때와 같은 길을 간다.
pub const FACTS_SQL: &str = facts_sql!("ended_at", "ended_at is not null");

/// [`FACTS_SQL`] 의 늦은 판정 판(FX2b) — 끝내기 없이 만료된 임대도 읽는다. 그 임대의 끝은 만료 시각으로 친다.
pub const LATE_FACTS_SQL: &str = facts_sql!(
    "coalesce(ended_at, expires_at) as ended_at",
    "(ended_at is not null or expires_at <= now())"
);

/// 그 임대의 가장 늦은 판정 사건 — 그 스레드에서 그 담당이 맡은 작업들의 사건 가운데. `$lease`·`$thread`·`$agent` 는 SQL 식.
macro_rules! judged_at {
    ($lease:literal, $thread:literal, $agent:literal) => {
        concat!(
            "(select max(je.created_at) from work_event je join work jw on jw.id = je.work_id where jw.thread_root_id = ",
            $thread,
            " and jw.assignee_account_id = ",
            $agent,
            " and je.kind = 'turn.judged' and je.payload->>'leaseId' = ",
            $lease,
            "::text)"
        )
    };
}

/// 판정 뒤에 뒤늦게 맞춰져 닫힌 아래 작업이 있는가(`work_shadow::resync_closed` 의 `resync: true` 사건) — `$since` 는 견줄 시각.
macro_rules! resynced_after {
    ($thread:literal, $agent:literal, $since:literal) => {
        concat!(
            "exists (select 1 from work p join work c on (c.parent_id = p.id or c.root_id = p.id) and c.id <> p.id \
               join work_event ce on ce.work_id = c.id where p.thread_root_id = ",
            $thread,
            " and p.assignee_account_id = ",
            $agent,
            " and p.closed_at is null and ce.kind = 'delegation.closed' and ce.payload->>'resync' = 'true' \
               and ce.created_at > ",
            $since,
            ")"
        )
    };
}

/// 늦게 판정할 임대(FX2b) — `$1` 끝난 뒤 기다린 초, `$2` 만료 뒤 기다린 초, `$3` 임대 나이 상한(초), `$4` 줄 수.
/// 열린 작업이 있는 (스레드, 담당)마다 **마지막 임대 하나**만 본다. 그 임대가 그 열린 작업보다 먼저 끝났으면(그 작업의 턴이 아니다)
/// 보지 않고, 그 담당의 살아 있는 임대가 그 스레드에 있으면(턴이 돌고 있다) 보지 않는다.
/// 돌려주는 칸: 임대, 담당, 까닭 — `unjudged`(끝났는데 판정 사건이 없다) · `expired`(끝내기 없이 만료됐다) ·
/// `resync`(판정 뒤에 아래 작업이 뒤늦게 맞춰져 닫혔다). 읽기만 한다.
pub const LATE_SQL: &str = concat!(
    "with open as ( \
       select w.thread_root_id as thread, w.assignee_account_id as agent, min(w.created_at) as since \
         from work w where w.closed_at is null and w.assignee_account_id is not null \
        group by w.thread_root_id, w.assignee_account_id \
     ), last as ( \
       select o.thread, o.agent, l.id, l.ended_at, l.expires_at, coalesce(l.ended_at, l.expires_at) as at \
         from open o cross join lateral ( \
              select tl.id, tl.ended_at, tl.expires_at from secret_turn_lease tl \
               where tl.agent_id = o.agent and tl.thread_root_id = o.thread \
               order by tl.created_at desc, tl.id desc limit 1) l \
        where coalesce(l.ended_at, l.expires_at) >= o.since \
          and coalesce(l.ended_at, l.expires_at) > now() - ($3::int * interval '1 second') \
          and not exists (select 1 from secret_turn_lease x where x.agent_id = o.agent and x.thread_root_id = o.thread \
                            and x.ended_at is null and x.expires_at > now()) \
     ), seen as ( \
       select s.*, ",
    judged_at!("s.id", "s.thread", "s.agent"),
    " as judged_at from last s \
     ) \
     select s.id::text, s.agent::text, \
            case when s.judged_at is not null then 'resync' when s.ended_at is null then 'expired' else 'unjudged' end \
       from seen s \
      where (s.judged_at is null and s.ended_at is not null and s.ended_at <= now() - ($1::int * interval '1 second')) \
         or (s.judged_at is null and s.ended_at is null and s.expires_at <= now() - ($2::int * interval '1 second')) \
         or (s.judged_at is not null and ",
    resynced_after!("s.thread", "s.agent", "s.judged_at"),
    ") order by s.at, s.id limit $4"
);

/// 임대 하나가 아직 늦은 판정감인가 — `$1` 임대, `$2` 담당. 줄을 선 뒤([`GATE`] 아래) 다시 본다: 그 사이 보통의 판정이 적혔으면 거짓.
/// 판정 사건이 없거나, 있어도 그 뒤에 뒤늦게 맞춰져 닫힌 아래 작업이 있으면 참.
pub const LATE_STILL_SQL: &str = concat!(
    "select j.at is null or ",
    resynced_after!("l.thread_root_id", "l.agent_id", "j.at"),
    " from secret_turn_lease l cross join lateral (select ",
    judged_at!("l.id", "l.thread_root_id", "l.agent_id"),
    " as at) j where l.id = $1::uuid and l.agent_id = $2::uuid"
);

/// 그 턴이 맡았던 작업 — `$1` 스레드, `$2` 에이전트, `$3` 원인 글. 앞선 줄이 이긴다:
/// ① 원인 글이 라우팅된 작업(`message.routed`) ② 원인 글이 낳은 작업(위임 글의 하위 작업) ③ 그 스레드에서 맡은 열린 작업 가운데 가장 최근 것.
/// 돌려주는 칸: 작업 id, 뿌리인가(부모도 위임도 없다), 찾은 길(`routed`·`source`·`thread`).
pub const WORK_SQL: &str = "select w.id::text, (w.parent_id is null and w.delegation_id is null), x.via from ( \
       (select e.work_id, 'routed' as via, 1 as ord from work_event e join work rw on rw.id = e.work_id \
         where rw.thread_root_id = $1::uuid and rw.assignee_account_id = $2::uuid \
           and e.kind = 'message.routed' and e.payload->>'messageId' = $3::uuid::text \
         order by e.id desc limit 1) \
       union all \
       (select sw.id, 'source', 2 from work sw \
         where sw.source_message_id = $3::uuid and sw.assignee_account_id = $2::uuid and sw.thread_root_id = $1::uuid \
         order by sw.created_at desc, sw.id desc limit 1) \
       union all \
       (select tw.id, 'thread', 3 from work tw \
         where tw.thread_root_id = $1::uuid and tw.assignee_account_id = $2::uuid and tw.closed_at is null \
         order by tw.updated_at desc, tw.created_at desc, tw.id desc limit 1) \
     ) x join work w on w.id = x.work_id order by x.ord limit 1";

/// 닫히지 않은 뿌리 작업 세기(읽기뿐) — 전체, 하루 넘은 것, 「움직임이 없는 것」(담당의 살아 있는 임대·열린 카드·예약·열린 하위
/// 위임이 하나도 없다). 마지막 수가 정리 대상의 어림이다. 아무것도 닫지 않는다.
pub const OPEN_ROOTS_SQL: &str = concat!(
    "select count(*)::int8, \
       (count(*) filter (where w.created_at < now() - interval '1 day'))::int8, \
       (count(*) filter (where not exists ( \
              select 1 from secret_turn_lease tl \
               where tl.agent_id = w.assignee_account_id and tl.thread_root_id = w.thread_root_id \
                 and tl.ended_at is null and tl.expires_at > now()) \
          and not ",
    open_ask!("w.assignee_account_id", "w.thread_root_id"),
    " and not ",
    pending_wake!("w.assignee_account_id", "w.thread_root_id"),
    " and not ",
    open_sub_delegation!("w.assignee_account_id", "w.thread_root_id"),
    "))::int8 \
     from work w where w.parent_id is null and w.delegation_id is null and w.closed_at is null"
);

/// 그 작업(`w`)으로 라우팅됐는데 담당이 아직 안 읽은 글이 있는가 — 닫기([`CLOSE_CHECK_SQL`])와 옛 뿌리 훑기([`SWEEP_SQL`])가 같이 쓴다.
/// `join inbox i on` 은 돌릴 때 [`super::wake_only::alone_unread`] 이 깨움 행을 읽게 바꾼다(문장마다 정확히 한 번 나와야 한다).
/// `$extra` 는 줄을 더 거르는 조건이다(없으면 빈 글자) — 선언 도구는 선언하는 턴을 부른 글을 뺀다([`WAIT_BASIS_SQL`]).
macro_rules! routed_unread {
    ($extra:literal) => {
        concat!(
            "exists (select 1 from work_event e join inbox i on i.message_id::text = e.payload->>'messageId' \
                where e.work_id = w.id and e.kind = 'message.routed' \
                  and i.account_id = w.assignee_account_id and i.read_at is null",
            $extra,
            ")"
        )
    };
}

/// 그 스레드에서 그 에이전트의 살아 있는 임대(도는 턴)가 있는가 — 닫기([`CLOSE_CHECK_SQL`])·목적 루프의 근거
/// (`loop_shadow::HOLDS_SQL`)·선언 도구([`WAIT_BASIS_SQL`])가 같은 조건으로 본다. `$extra` 는 줄을 더 거르는 조건이다.
macro_rules! live_lease {
    ($agent:literal, $thread:literal, $extra:literal) => {
        concat!(
            "exists (select 1 from secret_turn_lease tl \
                where tl.agent_id = ",
            $agent,
            " and tl.thread_root_id = ",
            $thread,
            " and tl.ended_at is null and tl.expires_at > now()",
            $extra,
            ")"
        )
    };
}

/// 기다릴 근거(V1) — `$1` 스레드, `$2` 에이전트, `$3` 선언하는 턴을 부른 글(오퍼레이터가 지은 헤더, 없으면 null). 한 줄, 일곱 칸:
/// 열린 카드 · 걸린 예약 · 넘긴 열린 위임 · 내 열린 작업 아래 안 끝난 작업 · 열린 PR 감시 · 그 스레드에서 도는 내 다른 턴 ·
/// 내 열린 작업으로 라우팅됐는데 아직 안 읽힌 글. 앞 셋은 턴 끝 판정([`FACTS_SQL`])과, 그다음 둘은 목적 루프의 근거
/// (`loop_shadow::HOLDS_SQL`)와, 뒤 둘은 닫기 전 확인([`CLOSE_CHECK_SQL`] — 목적 루프의 `live_turn`·`pending_message`)과 같은
/// 조각이다 — 선언 도구가 받는 근거와 루프가 쉬는 근거가 갈리지 않게 여기서 같은 조각으로 짓는다.
/// - **사람의 답을 기다리는 근거는 열린 카드뿐이다.** 글로 물은 것은 근거가 아니다(서버는 그 글이 물음인지 모른다).
/// - 뒤 둘은 선언하는 턴 자신을 뺀다: 그 턴의 임대(원인 글이 `$3`)와 그 턴을 부른 글(`$3`)은 「다른 턴」·「안 읽힌 글」이 아니다.
///   `$3` 이 없으면(오퍼레이터를 거치지 않은 선언 — 임대도 깨움도 없다) 빼지 않는다.
/// - `join inbox i on` 은 돌릴 때 깨움 행을 읽게 바뀐다([`wait_basis_sql`]).
pub const WAIT_BASIS_SQL: &str = concat!(
    "select ",
    open_ask!("$2::uuid", "$1::uuid"),
    ", ",
    pending_wake!("$2::uuid", "$1::uuid"),
    ", ",
    open_sub_delegation!("$2::uuid", "$1::uuid"),
    ", exists (select 1 from work w join work c on (c.parent_id = w.id or c.root_id = w.id) and c.id <> w.id \
                where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid \
                  and w.closed_at is null and c.closed_at is null), \
       exists (select 1 from pr_watch_subscriber s join pr_watch pw on pw.id = s.watch_id \
                where pw.state = 'open' and s.account_id = $2::uuid and s.thread_root_id = $1::uuid), ",
    live_lease!(
        "$2::uuid",
        "$1::uuid",
        " and ($3::text is null or tl.cause_message_id::text is distinct from lower($3::text))"
    ),
    ", exists (select 1 from work w where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid \
                 and w.closed_at is null and ",
    routed_unread!(" and ($3::text is null or i.message_id::text <> lower($3::text))"),
    ")"
);

/// [`WAIT_BASIS_SQL`] 의 돌릴 문장 — 닫기 전 문장([`close_check_sql`])처럼 에이전트의 안 읽힌 글을 깨움 행에서 본다.
pub fn wait_basis_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| super::wake_only::alone_unread(WAIT_BASIS_SQL, "join inbox i on", " i on", 1))
}

/// 닫기 전에 보는 것 — `$1` 작업, `$2` 에이전트. 뿌리이고 그 에이전트가 맡은 작업일 때만 한 줄(그 행을 잠근다).
/// 돌려주는 칸: 지금 상태, 닫혔는가, 아래에 안 끝난 작업이 있는가, 살아 있는 임대가 있는가, 라우팅됐는데 안 읽힌 글이 있는가.
pub const CLOSE_CHECK_SQL: &str = concat!(
    "select w.state, w.closed_at is not null, \
       exists (select 1 from work c where c.root_id = w.id and c.id <> w.id and c.closed_at is null), ",
    live_lease!("w.assignee_account_id", "w.thread_root_id", ""),
    ", ",
    routed_unread!(""),
    " from work w \
    where w.id = $1::uuid and w.assignee_account_id = $2::uuid and w.parent_id is null and w.delegation_id is null \
      for update of w"
);

/// 닫기 전 문장 — 담당이 에이전트면 안 읽힌 글을 깨움 행에서 본다([`super::wake_only::UNREAD_SHAPE`], 폴이 내줄 줄과 같다).
pub fn close_check_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        // 깨움 행 정본(E3-3)이면 담당의 안 읽힌 글은 깨움 행에서만 본다.
        super::wake_only::alone_unread(CLOSE_CHECK_SQL, "join inbox i on", " i on", 1)
    })
}

/// 정리 문장 — 닫기 전 문장([`close_check_sql`])처럼 담당이 에이전트면 안 읽힌 글을 깨움 행에서 본다. `watch` 는 [`SWEEP_WATCH_SQL`].
pub fn sweep_sql_run(watch: bool) -> &'static str {
    static S: [std::sync::OnceLock<String>; 2] =
        [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    S[usize::from(watch)].get_or_init(|| {
        let sql = if watch { SWEEP_WATCH_SQL } else { SWEEP_SQL };
        super::wake_only::alone_unread(sql, "join inbox i on", " i on", 1)
    })
}

/// 뿌리 작업 닫기 — `$1` 작업, `$2` 끝난 상태. 뿌리이고 아직 안 닫혔을 때만 닿는다.
pub const CLOSE_SQL: &str = "update work set state = $2, updated_at = now(), closed_at = now() \
    where id = $1::uuid and parent_id is null and delegation_id is null and closed_at is null";

/// 옛 뿌리를 적는 문장을 짓는다 — `$watch` 는 더 붙일 제외 조건(없으면 빈 글자).
macro_rules! sweep_sql {
    ($watch:expr) => {
        concat!(
            "with stale as ( \
       select w.id, w.state, j.waiting, u.unread from work w \
        cross join lateral (select coalesce(( \
              select e.payload->>'declared' = 'waiting' from work_event e \
               where e.work_id = w.id and e.kind = 'turn.judged' order by e.id desc limit 1), false) as waiting) j \
        cross join lateral (select ",
            routed_unread!(""),
            " as unread) u \
        where w.parent_id is null and w.delegation_id is null and w.closed_at is null \
          and w.updated_at < now() - make_interval(secs => case when j.waiting or u.unread then $3::int else $1::int end) \
          and not exists (select 1 from work_event k where k.work_id = w.id and k.kind = 'root.kept' and k.created_at >= w.updated_at) \
          and not exists (select 1 from work c where c.root_id = w.id and c.id <> w.id and c.closed_at is null) \
          and not exists ( \
              select 1 from secret_turn_lease tl \
               where tl.agent_id = w.assignee_account_id and tl.thread_root_id = w.thread_root_id \
                 and tl.ended_at is null and tl.expires_at > now()) \
          and not ",
            open_ask!("w.assignee_account_id", "w.thread_root_id"),
            " and not ",
            pending_wake!("w.assignee_account_id", "w.thread_root_id"),
            " and not ",
            open_sub_delegation!("w.assignee_account_id", "w.thread_root_id"),
            $watch,
            " order by w.created_at, w.id limit $2 for update of w skip locked \
     ), noted as ( \
       insert into work_event (work_id, kind, actor_account_id, payload) \
       select id, 'root.kept', null::uuid, jsonb_build_object('state', state, \
              'reason', case when waiting then 'waiting' when unread then 'unread' else 'stale' end) \
         from stale returning 1 \
     ) select count(*)::int8 from noted"
        )
    };
}

/// 옛 뿌리 적기 — `$1` 나이(초), `$2` 한 번에 적는 수, `$3` 기다리는 뿌리(`waiting` 을 선언했거나 라우팅된 글이 아직 안 읽힌 뿌리)의
/// 나이(초). 고쳐진 지 오래됐고 움직임이 없는
/// 뿌리마다 [`EVENT_ROOT_KEPT`] 사건(상태·까닭)을 한 번 남기고, 적은 수를 돌려준다. **작업 행은 고치지 않는다** — 일은 열린 채 남는다.
/// 그 뒤 작업이 다시 고쳐졌다가 또 오래되면 새로 한 번 적는다.
/// 「`waiting` 을 선언했다」는 그 작업의 마지막 판정 사건([`EVENT_TURN_JUDGED`])의 `declared` 로 읽는다 — 임대와 대조된 선언만이다.
/// 까닭은 `waiting` · `unread`(안 읽힌 글이 있었다) · `stale` 가운데 하나다. 돌릴 때는 [`sweep_sql_run`] 을 쓴다(깨움 행을 읽게 바꾼 것).
pub const SWEEP_SQL: &str = sweep_sql!("");

/// [`SWEEP_SQL`] 에 「열린 PR 감시가 붙은 뿌리는 뺀다」를 더한 것(목적 루프의 기다림 근거 `loop_shadow::HOLDS_SQL` 과 같은 조건).
/// PR 감시 표를 읽는 권한은 목적 루프의 읽기 권한에 들어 있다 — 루프가 켜져 있을 때만 이 문장을 쓴다([`sweep`]).
pub const SWEEP_WATCH_SQL: &str = sweep_sql!(
    " and not exists (select 1 from pr_watch_subscriber ps join pr_watch pw on pw.id = ps.watch_id \
                       where pw.state = 'open' and ps.account_id = w.assignee_account_id \
                         and ps.thread_root_id = w.thread_root_id)"
);

/// 사람이 멈춘 턴의 열린 뿌리 — `$1` 기다린 초, `$2` 줄 수. 돌려주는 칸: 작업, 담당, 스레드, 임대.
/// - 멈춤은 사람의 것만 읽는다(`person_stop`). 스레드가 안 적힌 옛 감사 줄은 읽지 않는다.
/// - 시킨 본인의 멈춤은 그 작업이 온전히 그 사람 것일 때만 닿는다(`solely_asked`). 턴 끝에서 닫을 때도 같다([`STOP_REACHES_SQL`]).
/// - 그 턴이 맡았던 작업([`WORK_SQL`])만이다.
/// - 멈춘 뒤 새 턴·이 작업으로 온 글·사람의 글이 있으면 뺀다. 그 턴이 보고를 냈으면 보고가 정한다([`Skip::OpenUnder`]).
/// - 아직 움직일 것(도는 턴·안 끝난 아래 작업·열린 깨움(안 읽힌 글도 깨움이다)·열린 카드·예약·넘긴 위임·PR 감시)이 있으면 뺀다.
///
/// 돌릴 때는 [`stopped_sql_run`] 을 쓴다.
const STOPPED_SQL: &str = concat!(
    "with stop as materialized ( \
       select a.at, a.target, a.actor_id, a.detail from audit_log a where ",
    super::wake_origin::person_stop!(),
    " and a.at <= now() - make_interval(secs => $1::int) \
     ), hit as materialized ( \
       select distinct on (k.id) k.id, k.thread_root_id as thread, k.assignee_account_id as agent, l.id as lease, l.cause_message_id as cause, l.created_at as began, a.at \
         from stop a join work k on k.assignee_account_id::text = a.target and k.thread_root_id::text = a.detail->>'threadRootId' \
              and k.channel_id::text = a.detail->>'channelId' and k.created_at <= a.at \
         join secret_turn_lease l on l.agent_id = k.assignee_account_id and l.thread_root_id = k.thread_root_id \
              and l.created_at <= a.at and coalesce(l.ended_at, l.expires_at) >= a.at - interval '10 seconds' \
              and coalesce(nullif(a.detail->>'causeMessageId', '') = l.cause_message_id::text, true) \
        where k.parent_id is null and k.delegation_id is null and k.closed_at is null and (",
    super::cancel_requester::not_by_requester!(),
    " or (",
    super::cancel_requester::asked_by!("a.actor_id", "l."),
    " and ",
    solely_asked!(),
    ")) order by k.id, a.at desc, l.created_at desc, l.id desc \
     ), waking as materialized ( \
       select o.agent, o.thread from ",
    open_wakes!(),
    " o where o.agent in (select h.agent from hit h) \
     ) \
     select w.id::text, w.assignee_account_id::text, w.thread_root_id::text, h.lease::text \
       from hit h join work w on w.id = h.id \
      where not exists (select 1 from secret_turn_lease n where n.agent_id = w.assignee_account_id and n.thread_root_id = w.thread_root_id \
                          and (n.created_at > h.at or coalesce(n.ended_at, n.expires_at) > now() - make_interval(secs => $1::int))) \
        and not exists (select 1 from waking o where o.agent = w.assignee_account_id and o.thread = w.thread_root_id::text) \
        and not exists (select 1 from work c where c.root_id = w.id and c.id <> w.id and c.closed_at is null) \
        and not exists (select 1 from work_event r where r.work_id = w.id and r.kind = 'message.routed' and r.created_at > h.at) \
        and not exists (select 1 from message y join account ya on ya.id = y.author_id and ya.kind = 'human' \
                         where y.thread_root_id = w.thread_root_id and y.kind = 'user' and y.deleted_at is null and y.created_at > h.at) \
        and not exists (select 1 from message p where p.thread_root_id = w.thread_root_id and p.author_id = w.assignee_account_id \
                         and p.kind = 'user' and p.deleted_at is null and p.meta->>'kind' = 'report' and p.created_at >= h.began) \
        and not exists (select 1 from pr_watch_subscriber ps join pr_watch pw on pw.id = ps.watch_id \
                         where pw.state = 'open' and ps.account_id = w.assignee_account_id and ps.thread_root_id = w.thread_root_id) \
        and not ",
    open_ask!("w.assignee_account_id", "w.thread_root_id"),
    " and not ",
    pending_wake!("w.assignee_account_id", "w.thread_root_id"),
    " and not ",
    open_sub_delegation!("w.assignee_account_id", "w.thread_root_id"),
    " and w.id::text = (select t.id from (/*target*/) as t(id, root, via)) \
      order by h.at, w.id limit $2"
);

/// 임대 `$2` 의 턴을 멈춘 것이 뿌리 작업 `$1` 까지 닫는가 — 시킨 본인의 멈춤이면 그 작업이 온전히 그 사람 것일 때만이다.
/// 멈춘 적이 없는 턴이면 null. 멈춘 턴인지는 사실 문장([`FACTS_SQL`])과 같은 줄로 가른다.
const STOP_REACHES_SQL: &str = concat!(
    "select bool_or(",
    super::cancel_requester::not_by_requester!(),
    " or ",
    solely_asked!(),
    ") from secret_turn_lease l join work k on k.id = $1::uuid join audit_log a on ",
    stop_line!(),
    " where l.id = $2::uuid and (",
    super::cancel_requester::not_by_requester!(),
    " or ",
    super::cancel_requester::asked_by!("a.actor_id", "l."),
    ")"
);

/// 닫기 직전에 잠금 아래에서 다시 보는 열린 깨움 — `$1` 담당, `$2` 스레드.
const OPEN_WAKE_SQL: &str = concat!(
    "select exists (select 1 from ",
    open_wakes!(),
    " o where o.agent = $1::uuid and o.thread = lower($2))"
);

/// [`STOPPED_SQL`] 의 돌릴 문장 — 맡았던 작업은 [`WORK_SQL`] 그대로 찾는다.
fn stopped_sql_run() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let target = WORK_SQL
            .replace("$1::uuid", "h.thread")
            .replace("$2::uuid", "h.agent")
            .replace("$3::uuid", "h.cause");
        STOPPED_SQL.replace("/*target*/", &target)
    })
}

static POOL: OnceLock<PgPool> = OnceLock::new();
/// 멈춘 턴의 뿌리를 마저 닫는가. [`enable_stopped`] 가 정한다.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// 멈춘 턴의 뿌리를 마지막으로 훑은 때.
static STOPPED_SWEPT: Mutex<Option<Instant>> = Mutex::new(None);
/// 닫는가([`Mode::On`]). [`enable`] 이 정한다.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// 늦은 판정 스위치 — 0 꺼짐 · 1 `shadow` · 2 `on`. [`enable_late`] 가 정한다.
static LATE: AtomicU8 = AtomicU8::new(0);
/// 늦은 판정을 마지막으로 훑은 때.
static LATE_SWEPT: Mutex<Option<Instant>> = Mutex::new(None);
/// `shadow` 가 이미 적은 (임대, 까닭) — 판정 사건이 안 남아 훑을 때마다 다시 잡히므로 한 번만 적는다.
static LATE_SEEN: Mutex<Option<HashSet<(String, &'static str)>>> = Mutex::new(None);
/// [`LATE_SEEN`] 상한 — 넘으면 비우고 다시 센다.
const LATE_SEEN_MAX: usize = 4096;
/// 줄 선 판정 수(도는 것 포함).
static PENDING: AtomicUsize = AtomicUsize::new(0);
/// 버린 판정 수(아직 측정에 안 적은 것)와 마지막으로 적은 때.
static DROPPED: AtomicU64 = AtomicU64::new(0);
static DROP_NOTED: Mutex<Option<Instant>> = Mutex::new(None);
/// 버린 판정을 측정에 적는 간격.
const DROP_NOTE_EVERY: Duration = Duration::from_secs(60);

/// 판정을 어디까지 하는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 기록만 — 작업 행은 그대로다.
    Shadow,
    /// 판정대로 뿌리 작업을 닫는다.
    On,
}

/// 닫을 판정인데 닫지 않은 까닭. [`Skip::as_str`] 가 사건에 싣는 이름이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// 뿌리 작업이 아니거나 그 에이전트의 작업이 아니다(행을 못 찾았다).
    NotRoot,
    /// 이미 닫혀 있다.
    Closed,
    /// 그 뿌리 아래 안 끝난 작업이 있다.
    OpenChild,
    /// 그 스레드에서 그 에이전트의 다른 턴이 돌고 있다.
    LiveTurn,
    /// 그 작업으로 라우팅된 글이 아직 안 읽혔다 — 턴이 곧 뜬다.
    PendingMessage,
    /// 시킨 본인이 자기 턴을 멈췄는데 그 작업이 온전히 그 사람 것은 아니다([`STOP_REACHES_SQL`]).
    Shared,
    /// 보고(`report`)로 닫을 판정인데 목적 아래 열린 것(넘긴 일·내가 관리자인 계획의 안 끝난 단계)이 남았다(N9c) —
    /// 보고는 받되 뿌리는 닫지 않고 기다린다([`report_waits`]).
    OpenUnder,
}

impl Skip {
    pub fn as_str(self) -> &'static str {
        match self {
            Skip::NotRoot => "not_root",
            Skip::Closed => "closed",
            Skip::OpenChild => "open_child",
            Skip::LiveTurn => "live_turn",
            Skip::PendingMessage => "pending_message",
            Skip::Shared => "shared",
            Skip::OpenUnder => "open_under",
        }
    }
}

/// 닫기 전 확인(순수) — 앞선 줄이 이긴다. `None` 이면 닫는다.
pub fn close_guard(closed: bool, open_child: bool, live_turn: bool, pending: bool) -> Option<Skip> {
    if closed {
        Some(Skip::Closed)
    } else if open_child {
        Some(Skip::OpenChild)
    } else if live_turn {
        Some(Skip::LiveTurn)
    } else if pending {
        Some(Skip::PendingMessage)
    } else {
        None
    }
}
/// 한 번에 도는 판정 수 — 요청과 나눠 쓰는 쓰기 풀에서 연결을 많아야 하나 쓴다.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// 보고로 뿌리를 닫기 전에 목적 아래 열린 것을 본다(N9c) — `objective.set`·`message.post` 의 `done` 거절과 같은 판정
/// ([`super::mcp::objective::open_under`]). 열린 것이 있으면 `true`(닫지 않고 기다린다). 읽기가 실패하면 그 종류만 남기고
/// `false` — 이 검사 전과 같이 닫는다(권한이 모자란 서버에서 판정 전체를 멈추지 않는다).
pub async fn report_waits(pool: &PgPool, thread_root_id: &str, agent_id: &str) -> bool {
    match super::mcp::objective::open_under(pool, thread_root_id, agent_id).await {
        Ok(o) => o.any(),
        Err(e) => {
            eprintln!(
                "turn end judge: open-under read failed ({}) — closing on report as before",
                kind_of(&e)
            );
            false
        }
    }
}

/// 뿌리 작업이 이미 닫혔는지 — [`report_waits`] 앞에서 본다. 잠금 밖의 읽기라 경합은 [`close_root`] 가 잠금 아래에서 다시 거른다.
async fn root_closed(pool: &PgPool, work_id: &str) -> sqlx::Result<bool> {
    let closed: Option<bool> =
        sqlx::query_scalar("select closed_at is not null from work where id = $1::uuid")
            .bind(work_id)
            .fetch_optional(pool)
            .await?;
    Ok(closed.unwrap_or(false))
}

/// 판정을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다. `mode` 가 [`Mode::On`] 이면 판정대로 뿌리 작업을 닫는다.
pub fn enable(pool: PgPool, mode: Mode) {
    if POOL.set(pool).is_ok() {
        CLOSING.store(mode == Mode::On, Ordering::Relaxed);
    }
}

fn mode() -> Mode {
    if CLOSING.load(Ordering::Relaxed) {
        Mode::On
    } else {
        Mode::Shadow
    }
}

/// 닫았을 것 — 무엇 때문에(`by`), 어느 상태로(`state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Close {
    /// `report` | `fail` | `canceled` | `answered` | `declared`(목적 루프가 켜졌을 때의 `done` 선언) |
    /// `stopped`(멈춘 턴의 뿌리를 나중에 마저 닫았다 — [`settle_stopped`]) |
    /// `light`(얇은 작업 행이 기다릴 것 없이 끝났다 — [`super::light_work`]).
    pub by: &'static str,
    /// `work.state` 의 끝난 값.
    pub state: &'static str,
}

/// 판정 → 뿌리 작업을 닫았을 것인가(순수). 기다리는 판정(사람·예약·하위 위임)은 닫지 않는다.
///
/// | 판정 | 사실 | 닫았을 것 |
/// |---|---|---|
/// | `Settled` | 실패를 알렸다 | `fail` → `failed` |
/// | `Settled` | 보고를 냈다 | `report` → `done` |
/// | `Settled` | 취소뿐이다 | `canceled` → `canceled` |
/// | `Silent` | 글을 냈다(보통의 답) | `answered` → `done` |
/// | `Silent` | 글도 없다 | 닫지 않는다 |
pub fn would_close(f: Facts, v: Verdict) -> Option<Close> {
    let close = |by, state| Some(Close { by, state });
    match v {
        Verdict::Settled if f.posted_fail => close(BY_FAIL, "failed"),
        Verdict::Settled if f.posted_report => close("report", "done"),
        Verdict::Settled => close(BY_CANCELED, "canceled"),
        Verdict::Silent if f.posted_any => close("answered", "done"),
        _ => None,
    }
}

/// 사실 → 판정(순수)에 한도 대기(V2)를 더한 것. 실패 글을 냈어도 그 스레드에 한도 대기 예약이 걸려 있으면(`quota_waits`) 매듭이
/// 아니라 기다림([`Verdict::WaitingOnWake`])이다 — 닫으면 풀리는 때에 깬 턴이 이어 갈 작업이 없다. 보고·취소는 그대로 매듭이다.
pub fn verdict_for(f: Facts, quota_waits: bool) -> Verdict {
    if quota_waits && f.posted_fail && !f.posted_report && !f.turn_canceled {
        Verdict::WaitingOnWake
    } else {
        judge(f)
    }
}

/// 그 턴이 맡았던 작업.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub work_id: String,
    /// 뿌리 작업인가 — 위임이 낳은 하위 작업은 위임 그림자가 닫는다.
    pub root: bool,
    /// 찾은 길(`routed`·`source`·`thread`).
    pub via: String,
}

/// 판정 한 건.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub channel_id: String,
    pub thread_root_id: String,
    pub cause_message_id: String,
    pub facts: Facts,
    pub verdict: Verdict,
    /// 작업을 못 찾았으면 `None`(라우팅 그림자가 꺼져 있었거나 그 글이 라우팅되지 않았다) — 사건은 남기지 않는다.
    pub target: Option<Target>,
    /// 뿌리 작업이고 닫을 판정일 때만.
    pub close: Option<Close>,
    /// 같은 에이전트·같은 스레드의 다른 턴이 이 턴과 겹쳤다 — 사실이 섞였을 수 있다.
    pub overlap: bool,
    /// 실제로 닫았다([`Mode::On`] 이고 막는 것이 없었다).
    pub closed: bool,
    /// 닫을 판정인데 닫지 않은 까닭([`Mode::On`] 에서만).
    pub skip: Option<Skip>,
    /// 이 턴의 끝 선언(LP2) — 목적 루프가 꺼져 있으면 읽지 않는다(`None`). 그 턴의 임대와 대조된 선언만이다.
    pub declared: Option<super::mcp::objective::Objective>,
    /// 끝 선언을 아는 러너의 턴인가(LP2) — 루프에서 빼는 데만 쓴다. 루프가 꺼져 있으면 `false`.
    pub capable: bool,
}

/// 사건 payload — id·판정·사실뿐이다(본문은 싣지 않는다).
pub fn payload(lease_id: &str, j: &Judged) -> Value {
    let f = j.facts;
    json!({
        "leaseId": lease_id,
        "causeMessageId": j.cause_message_id,
        "verdict": j.verdict.as_str(),
        "facts": {
            "report": f.posted_report, "fail": f.posted_fail, "openAsk": f.open_ask, "wake": f.scheduled_wake,
            "subDelegation": f.sub_delegation_open, "posted": f.posted_any, "canceled": f.turn_canceled,
        },
        "root": j.target.as_ref().map(|t| t.root),
        "via": j.target.as_ref().map(|t| t.via.as_str()),
        "wouldClose": j.close.map(|c| c.state),
        "closeBy": j.close.map(|c| c.by),
        "overlap": j.overlap,
        "closed": j.closed,
        "closeSkipped": j.skip.map(Skip::as_str),
        "declared": j.declared.map(super::mcp::objective::Objective::as_str),
    })
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    crate::db_trace::kind(e)
}

/// 줄 선 판정 하나 — 떨어질 때 수를 돌려놓는다.
struct Queued;

impl Queued {
    /// 줄에 선다. [`QUEUE_MAX`] 를 넘으면 `None`.
    fn enter() -> Option<Queued> {
        if PENDING.fetch_add(1, Ordering::Relaxed) >= QUEUE_MAX {
            PENDING.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(Queued)
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 버린 판정을 센다. [`DROP_NOTE_EVERY`] 에 한 번, 그동안 버린 수를 측정 한 줄과 로그 한 줄로 남긴다.
fn note_dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let Ok(mut at) = DROP_NOTED.lock() else {
        return;
    };
    if at.is_some_and(|t| now.duration_since(t) < DROP_NOTE_EVERY) {
        return;
    }
    *at = Some(now);
    drop(at);
    let n = DROPPED.swap(0, Ordering::Relaxed);
    eprintln!("turn end judge: queue full ({QUEUE_MAX}) — dropped {n}");
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_TURN_JUDGE_DROPPED,
        value: Some(i64::try_from(n).unwrap_or(i64::MAX)),
        detail: Some(json!({ "queueMax": QUEUE_MAX })),
        ..Default::default()
    });
}

/// 임대 끝내기가 **성공한 뒤** 부른다 — 요청 밖에서 판정을 적는다(켜져 있으면 닫는다). 꺼져 있으면 아무것도 하지 않는다.
pub fn turn_ended(lease_id: &str, agent_id: &str) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(queued) = Queued::enter() else {
        note_dropped();
        return;
    };
    let (lease, agent) = (lease_id.to_owned(), agent_id.to_owned());
    rt.spawn(async move {
        let _queued = queued;
        tokio::time::sleep(SETTLE_DELAY).await;
        let Ok(_one) = GATE.acquire().await else {
            return;
        };
        follow(pool, lease, agent, None).await;
    });
}

/// 판정이 끝나면(어느 갈래로든) 그 임대의 작업 폴더 칸을 지운다(N2).
struct WorkdirNote(String);

impl Drop for WorkdirNote {
    fn drop(&mut self) {
        super::workdir_note::take(&self.0);
    }
}

/// 판정 한 건과 그 뒷일 — [`GATE`] 를 쥔 채 부른다. `late` 는 늦은 판정이 주운 까닭(보통의 턴 끝이면 `None`).
async fn follow(pool: &PgPool, lease: String, agent: String, late: Option<&'static str>) {
    let looping = super::objective_loop::switch();
    let judged = judge_late(pool, &lease, &agent, mode(), looping, late).await;
    // N2 — 끝내기에 실려 온 「작업 폴더가 달라졌는가」. 목적 루프가 아래에서 읽는다([`super::workdir_note::get`]). 판정을 못 했어도
    // 여기서 지운다.
    let workdir = super::workdir_note::get(&lease);
    let _noted = WorkdirNote(lease.clone());
    match judged {
        Ok(Some(j)) => {
            // LP2 — 목적 루프: 기다릴 근거가 없으면 목적을 다시 넣어 다시 부른다(스위치 `HARKROOM_OBJECTIVE_LOOP`, 기본 꺼짐).
            super::objective_loop::after_judged(&agent, &lease, &j).await;
            // LP0 — 「루프였다면」 무엇을 했을지와 보통 글만으로 닫힌 수를 측정에 적는다(기록만).
            super::loop_shadow::after_judged(&agent, &lease, &j).await;
            // V5 — 이 턴이 받은 보고(턴이 서기 전에 `reported` 가 된 의무)를 「받음」으로 닫는다(스위치 `HARKROOM_REPORT_ACK`, 기본
            // 꺼짐 — 꺼져 있으면 닫혔을 건수만 측정에 적는다). 늦은 판정·취소·실패로 끝난 턴은 건드리지 않는다.
            super::report_ack::after_judged(pool, &agent, &lease, &j, late).await;
            // 턴이 도는 사이 시킨 사람 아닌 사람의 글이 섰는지 측정에 적는다(기록만).
            super::others_spoke::after_judged(pool, &agent, &lease, &j, late).await;
            super::measure::record(super::measure::Event {
                kind: super::measure::KIND_TURN_JUDGED,
                account_id: Some(agent),
                channel_id: Some(j.channel_id.clone()),
                thread_root_id: Some(j.thread_root_id.clone()),
                ref_id: Some(lease),
                value: Some(i64::from(j.close.is_some())),
                detail: Some(json!({
                    "verdict": j.verdict.as_str(),
                    "work": j.target.as_ref().map_or("none", |t| t.via.as_str()),
                    "root": j.target.as_ref().map(|t| t.root),
                    "closeBy": j.close.map(|c| c.by),
                    "overlap": j.overlap,
                    "closed": j.closed,
                    "closeSkipped": j.skip.map(Skip::as_str),
                    "late": late,
                    "workdir": workdir,
                })),
            })
        }
        Ok(None) => {}
        Err(e) => eprintln!("turn end judge: turn.judged skipped ({})", kind_of(&e)),
    }
}

/// 늦은 판정 스위치.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Late {
    Off,
    /// 「주웠을 것」을 측정에만 적는다.
    Shadow,
    /// 주워서 판정한다.
    On,
}

/// 스위치 글자를 읽는다 — 없거나 모르는 값이면 `Off`(기본). 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_late(raw: Option<&str>) -> Late {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Late::Shadow,
        Some("on") => Late::On,
        _ => Late::Off,
    }
}

/// 환경에서 읽은 늦은 판정 스위치.
pub fn late_from_env() -> Late {
    parse_late(std::env::var(LATE_SWITCH_ENV).ok().as_deref())
}

/// 늦은 판정을 켠다 — 판정([`enable`])이 켜진 뒤에 부른다. 판정이 꺼져 있으면 이 스위치도 닿지 않는다([`late_sweep`]).
pub fn enable_late(late: Late) {
    let v = match late {
        Late::Off => 0,
        Late::Shadow => 1,
        Late::On => 2,
    };
    LATE.store(v, Ordering::Relaxed);
}

/// 지금 도는 늦은 판정 스위치.
pub fn late() -> Late {
    match LATE.load(Ordering::Relaxed) {
        1 => Late::Shadow,
        2 => Late::On,
        _ => Late::Off,
    }
}

/// 늦은 판정이 내는 까닭 글자를 고정 낱말로 — 모르는 값은 `None`.
pub fn late_case(raw: &str) -> Option<&'static str> {
    match raw {
        "unjudged" => Some("unjudged"),
        "expired" => Some("expired"),
        "resync" => Some("resync"),
        _ => None,
    }
}

/// 지금 훑을 차례인가 — [`LATE_EVERY`] 에 한 번만 참이다(참이면 때를 적는다).
fn late_due(now: Instant) -> bool {
    due(&LATE_SWEPT, LATE_EVERY, now)
}

/// 마지막으로 돈 때(`swept`)에서 `every` 가 지났는가 — 지났으면 때를 적는다.
fn due(swept: &Mutex<Option<Instant>>, every: Duration, now: Instant) -> bool {
    let Ok(mut at) = swept.lock() else {
        return false;
    };
    if at.is_some_and(|t| now.duration_since(t) < every) {
        return false;
    }
    *at = Some(now);
    true
}

/// `shadow` 가 이 (임대, 까닭)을 처음 보는가(처음이면 적어 둔다).
fn late_first(lease: &str, case: &'static str) -> bool {
    let mut seen = LATE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if set.len() >= LATE_SEEN_MAX {
        set.clear();
    }
    set.insert((lease.to_owned(), case))
}

/// 늦게 판정할 임대 — (임대, 담당, 까닭). 읽기만.
pub async fn late_candidates(
    pool: &PgPool,
    ended_sec: i32,
    expired_sec: i32,
    max: i64,
) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as(LATE_SQL)
        .bind(ended_sec)
        .bind(expired_sec)
        .bind(LATE_MAX_AGE_SEC)
        .bind(max)
        .fetch_all(pool)
        .await
}

/// 그 임대가 아직 늦은 판정감인가([`LATE_STILL_SQL`]). 임대가 없으면 거짓.
pub async fn late_still(pool: &PgPool, lease_id: &str, agent_id: &str) -> sqlx::Result<bool> {
    let still: Option<bool> = sqlx::query_scalar(LATE_STILL_SQL)
        .bind(lease_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(still.unwrap_or(false))
}

fn note_late(lease: &str, agent: &str, case: &'static str, on: bool) {
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_TURN_JUDGE_LATE,
        account_id: Some(agent.to_owned()),
        ref_id: Some(lease.to_owned()),
        value: Some(1),
        detail: Some(json!({ "case": case, "mode": if on { "on" } else { "shadow" } })),
        ..Default::default()
    });
}

/// 늦은 판정 한 번(FX2b) — 위임 기한 루프가 문지기 아래에서 부른다. 판정이나 스위치가 꺼져 있으면 아무것도 하지 않는다.
/// [`LATE_EVERY`] 에 한 번만 훑고, 주운 임대마다 보통의 턴 끝과 같은 판정·뒷일을 한 건씩([`GATE`]) 태운다. 실패는 로그 한 줄로 삼킨다.
/// 돌려주는 값은 주운 임대 수(`shadow` 면 처음 적은 수).
pub async fn late_sweep() -> usize {
    let Some(pool) = POOL.get() else { return 0 };
    let sw = late();
    if sw == Late::Off || !late_due(Instant::now()) {
        return 0;
    }
    let rows = match late_candidates(pool, LATE_ENDED_SEC, LATE_EXPIRED_SEC, LATE_BATCH).await {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("turn end judge: late sweep failed ({})", kind_of(&e));
            return 0;
        }
    };
    let mut n = 0;
    for (lease, agent, case) in rows {
        let Some(case) = late_case(&case) else {
            continue;
        };
        if sw == Late::Shadow {
            if late_first(&lease, case) {
                note_late(&lease, &agent, case, false);
                n += 1;
            }
            continue;
        }
        let Ok(_one) = GATE.acquire().await else {
            return n;
        };
        // 줄을 선 사이 보통의 판정이 적혔으면 물러난다.
        match late_still(pool, &lease, &agent).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                eprintln!("turn end judge: late check failed ({})", kind_of(&e));
                continue;
            }
        }
        note_late(&lease, &agent, case, true);
        follow(pool, lease, agent, Some(case)).await;
        n += 1;
    }
    n
}

type FactsRow = (
    String,
    String,
    String,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);

/// 뿌리 작업 하나를 닫는다 — 라우팅과 같은 (스레드, 에이전트) 잠금 아래에서 막는 것이 없는지 보고, 없으면 상태를 옮기고
/// `state` 사건(앞 상태·까닭·임대)을 같은 트랜잭션에 남긴다. 닫았으면 `Ok(None)`, 안 닫았으면 그 까닭.
pub async fn close_root(
    pool: &PgPool,
    work_id: &str,
    agent_id: &str,
    thread_root_id: &str,
    lease_id: &str,
    close: Close,
) -> sqlx::Result<Option<Skip>> {
    let mut tx = pool.begin().await?;
    sqlx::query(super::work_route::LOCK_SQL)
        .bind(thread_root_id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let row: Option<(String, bool, bool, bool, bool)> = sqlx::query_as(close_check_sql())
        .bind(work_id)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((from, closed, open_child, live_turn, pending)) = row else {
        return Ok(Some(Skip::NotRoot));
    };
    if let Some(skip) = close_guard(closed, open_child, live_turn, pending) {
        return Ok(Some(skip));
    }
    // 후보를 고른 뒤에 선 깨움.
    if close.by == BY_STOPPED
        && sqlx::query_scalar::<_, bool>(OPEN_WAKE_SQL)
            .bind(agent_id)
            .bind(thread_root_id)
            .fetch_one(&mut *tx)
            .await?
    {
        return Ok(Some(Skip::PendingMessage));
    }
    // 멈춘 적이 없는 턴의 끝은 가리지 않는다.
    if [BY_CANCELED, BY_FAIL].contains(&close.by) {
        let reaches: Option<bool> = sqlx::query_scalar(STOP_REACHES_SQL)
            .bind(work_id)
            .bind(lease_id)
            .fetch_one(&mut *tx)
            .await?;
        if !reaches.unwrap_or(close.by == BY_FAIL) {
            return Ok(Some(Skip::Shared));
        }
    }
    let done = sqlx::query(CLOSE_SQL)
        .bind(work_id)
        .bind(close.state)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(Some(Skip::Closed));
    }
    let p = json!({ "from": from, "to": close.state, "by": close.by, "leaseId": lease_id });
    sqlx::query("insert into work_event (work_id, kind, actor_account_id, payload) values ($1::uuid, 'state', $2::uuid, $3::jsonb)")
        .bind(work_id)
        .bind(agent_id)
        .bind(p.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(None)
}

/// 멈춘 턴의 뿌리 마저 닫기를 켠다 — [`STOPPED_PRIVILEGES`] 가 있을 때 부른다. 판정이 닫지 않는 모드면 켜도 돌지 않는다.
pub fn enable_stopped() {
    STOPPED.store(true, Ordering::Relaxed);
}

/// 사람이 턴을 멈췄는데 턴 끝에서 닫히지 못한 뿌리를 막던 것이 사라진 뒤 `canceled` 로 닫는다([`STOPPED_SQL`]). 막는 것은 닫을 때
/// 잠금 아래에서 다시 본다([`close_root`]). `quiet` 는 멈춘 때와 마지막 턴의 끝에서 지나야 하는 시간. 닫은 수를 돌려준다.
pub async fn settle_stopped(pool: &PgPool, quiet: Duration, max: i64) -> sqlx::Result<usize> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('statement_timeout', $1, true)")
        .bind(STOPPED_FIND_MS.to_string())
        .execute(&mut *tx)
        .await?;
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(stopped_sql_run())
        .bind(i32::try_from(quiet.as_secs()).unwrap_or(i32::MAX))
        .bind(max)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let close = Close {
        by: BY_STOPPED,
        state: "canceled",
    };
    let mut n = 0;
    for (work, agent, thread, lease) in rows {
        if close_root(pool, &work, &agent, &thread, &lease, close)
            .await?
            .is_none()
        {
            n += 1;
        }
    }
    Ok(n)
}

/// [`settle_stopped`] 한 번 — 위임 기한 루프가 문지기 아래에서 부른다. [`STOPPED_EVERY`] 에 한 번만 돌고 실패는 로그 한 줄로 삼킨다.
pub async fn stopped_sweep() {
    let Some(pool) = POOL.get() else { return };
    if mode() != Mode::On
        || !STOPPED.load(Ordering::Relaxed)
        || !due(&STOPPED_SWEPT, STOPPED_EVERY, Instant::now())
    {
        return;
    }
    match settle_stopped(pool, STOPPED_QUIET, STOPPED_BATCH).await {
        Ok(0) => {}
        Ok(n) => eprintln!("turn end judge: {n} root works of stopped turns closed"),
        Err(e) => eprintln!(
            "turn end judge: stopped turn sweep failed ({})",
            kind_of(&e)
        ),
    }
}

/// [`turn_ended`] 의 몸통. 임대가 없거나 남의 것이거나 아직 안 끝났으면 `None`. 작업을 찾았으면 그 작업에 사건 한 줄을 남긴다.
/// `mode` 가 [`Mode::On`] 이고 뿌리 작업을 닫을 판정이면 닫는다([`close_root`]) — 하위 작업은 어느 모드에서도 닫지 않는다.
pub async fn judge_with(
    pool: &PgPool,
    lease_id: &str,
    agent_id: &str,
    mode: Mode,
) -> sqlx::Result<Option<Judged>> {
    judge_as(
        pool,
        lease_id,
        agent_id,
        mode,
        super::objective_loop::Switch::Off,
    )
    .await
}

/// [`judge_with`] 에 목적 루프 스위치를 더한 것(LP2). 루프가 꺼져 있지 않으면 그 턴의 끝 선언과 러너 표지를 읽어 판정에 싣고,
/// `on` 이면 닫기 규칙이 바뀐다([`super::objective_loop::close_for`]) — 보통 글만으로는 닫지 않고 `done` 선언으로 닫는다.
pub async fn judge_as(
    pool: &PgPool,
    lease_id: &str,
    agent_id: &str,
    mode: Mode,
    looping: super::objective_loop::Switch,
) -> sqlx::Result<Option<Judged>> {
    judge_late(pool, lease_id, agent_id, mode, looping, None).await
}

/// [`judge_as`] 에 늦은 판정의 까닭(`late`)을 더한 것(FX2b). `late` 가 있으면 끝내기 없이 만료된 임대도 읽고([`LATE_FACTS_SQL`]),
/// 사건에 `late` 를 싣는다. 판정·닫기 규칙은 같다.
pub async fn judge_late(
    pool: &PgPool,
    lease_id: &str,
    agent_id: &str,
    mode: Mode,
    looping: super::objective_loop::Switch,
    late: Option<&'static str>,
) -> sqlx::Result<Option<Judged>> {
    let facts_sql = if late.is_some() {
        LATE_FACTS_SQL
    } else {
        FACTS_SQL
    };
    let row: Option<FactsRow> = sqlx::query_as(facts_sql)
        .bind(lease_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    let Some((channel, thread, cause, report, fail, ask, wake, sub, posted, canceled, overlap)) =
        row
    else {
        return Ok(None);
    };
    let facts = Facts {
        posted_report: report,
        posted_fail: fail,
        open_ask: ask,
        scheduled_wake: wake,
        sub_delegation_open: sub,
        posted_any: posted,
        turn_canceled: canceled,
    };
    // V2 — 한도에 닿아 예약으로 기다리는 실패는 끝이 아니라 기다림이다. 사다리 스위치가 켜진 에이전트만 읽는다.
    let quota_waits = fail
        && wake
        && super::objective_loop::ladder_for(agent_id).0
        && sqlx::query_scalar::<_, bool>(super::quota_wait::PENDING_SQL)
            .bind(agent_id)
            .bind(&thread)
            .fetch_one(pool)
            .await?;
    let verdict = verdict_for(facts, quota_waits);
    let found: Option<(String, bool, String)> = sqlx::query_as(WORK_SQL)
        .bind(&thread)
        .bind(agent_id)
        .bind(&cause)
        .fetch_optional(pool)
        .await?;
    let target = found.map(|(work_id, root, via)| Target { work_id, root, via });
    let (declared, capable) = match (looping, &target) {
        (super::objective_loop::Switch::Off, _) | (_, None) => (None, false),
        _ => super::objective_loop::declared(pool, lease_id, agent_id).await?,
    };
    let close = match &target {
        Some(t) if t.root => super::objective_loop::close_for(
            super::objective_loop::close_rule(looping),
            facts,
            verdict,
            declared,
        ),
        _ => None,
    };
    // s58 — 얇은 작업 행(`light_work`)은 목적을 받은 일이 아니다: 기다릴 것 없이 끝난 턴이면 글·끝 선언이 없어도 닫는다.
    let light = match &target {
        Some(t) if close.is_none() && t.root && super::light_work::closes(verdict, declared) => {
            super::light_work::still_light(pool, &t.work_id).await?
        }
        _ => false,
    };
    let close = if light {
        Some(super::light_work::CLOSE)
    } else {
        close
    };
    let skip = match (mode, &target, close) {
        (Mode::On, Some(t), Some(c)) => {
            // 이미 닫힌 뿌리는 `closed` 가 먼저다 — 옛 턴을 다시 판정할 때 뒤에 선 위임을 「열린 것」으로 세지 않는다.
            if c.by == "report"
                && !root_closed(pool, &t.work_id).await?
                && report_waits(pool, &thread, agent_id).await
            {
                Some(Skip::OpenUnder)
            } else {
                close_root(pool, &t.work_id, agent_id, &thread, lease_id, c).await?
            }
        }
        _ => None,
    };
    let judged = Judged {
        channel_id: channel,
        thread_root_id: thread,
        cause_message_id: cause,
        facts,
        verdict,
        target,
        close,
        overlap,
        closed: mode == Mode::On && close.is_some() && skip.is_none(),
        skip,
        declared,
        capable,
    };
    if let Some(t) = &judged.target {
        let mut p = payload(lease_id, &judged);
        if let Some(case) = late {
            p["late"] = Value::from(case);
        }
        let event_id =
            work::append_event(pool, &t.work_id, EVENT_TURN_JUDGED, Some(agent_id), &p).await?;
        // V9a — 이 임대를 그 작업의 비용 장부에 잇는다(켜져 있을 때만, 실패는 삼킨다).
        super::work_cost::judged(lease_id, &t.work_id, event_id).await;
        // I2d — 닫지 않은 뿌리가 `running` 이면 `waiting` 으로(스위치 `HARKROOM_WORK_RUN`). 닫는 길과는 따로다.
        if t.root && !judged.closed && super::work_run::running_on() {
            super::work_run::turn_waits(
                pool,
                &t.work_id,
                agent_id,
                lease_id,
                judged.verdict.as_str(),
            )
            .await?;
        }
    }
    Ok(Some(judged))
}

/// 옛 뿌리 훑기 한 번. 적은 수를 돌려준다. `waiting` 을 선언했거나 라우팅된 글이 아직 안 읽힌 뿌리는 [`SWEEP_WAITING_AGE`](`age` 보다
/// 짧지 않게)를 넘겨야 적고,
/// 목적 루프가 켜져 있으면(`shadow` 포함 — PR 감시 표 읽기 권한을 확인한 뒤다) 열린 PR 감시가 붙은 뿌리를 뺀다.
pub async fn sweep(pool: &PgPool, age: Duration, max: i64) -> sqlx::Result<i64> {
    let watch = super::objective_loop::switch() != super::objective_loop::Switch::Off;
    sweep_with(pool, age, SWEEP_WAITING_AGE.max(age), max, watch).await
}

/// [`sweep`] 의 몸통 — `waiting_age` 는 기다리는 뿌리(`waiting` 선언·안 읽힌 라우팅 글)의 나이, `watch` 면 열린 PR 감시가 붙은 뿌리를 뺀다([`SWEEP_WATCH_SQL`]).
pub async fn sweep_with(
    pool: &PgPool,
    age: Duration,
    waiting_age: Duration,
    max: i64,
    watch: bool,
) -> sqlx::Result<i64> {
    let secs = |d: Duration| i32::try_from(d.as_secs()).unwrap_or(i32::MAX);
    sqlx::query_scalar(sweep_sql_run(watch))
        .bind(secs(age))
        .bind(max)
        .bind(secs(waiting_age))
        .fetch_one(pool)
        .await
}

/// 옛 뿌리 훑기를 건다([`Mode::On`] 일 때만 부른다) — 지금 한 번, 그 뒤 [`SWEEP_EVERY`] 마다. 적은 것이 있으면 로그 한 줄.
pub fn spawn_sweep(pool: PgPool) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        loop {
            match sweep(&pool, SWEEP_AGE, SWEEP_MAX).await {
                Ok(0) => {}
                Ok(n) => eprintln!("turn end judge: {n} idle root works kept open"),
                Err(e) => eprintln!("turn end judge: sweep failed ({})", kind_of(&e)),
            }
            tokio::time::sleep(SWEEP_EVERY).await;
        }
    });
}

/// 닫히지 않은 뿌리 작업 수 — (전체, 하루 넘은 것, 움직임이 없는 것). 세기만 한다.
pub async fn open_roots(pool: &PgPool) -> sqlx::Result<(i64, i64, i64)> {
    sqlx::query_as(OPEN_ROOTS_SQL).fetch_one(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// V1 — 선언 도구의 근거는 닫기·목적 루프와 같은 조각이고, 선언하는 턴 자신(그 임대·그 턴을 부른 글)은 뺀다.
    #[test]
    fn the_wait_basis_reads_the_same_pieces_as_the_close_check_and_the_loop() {
        let live = live_lease!("w.assignee_account_id", "w.thread_root_id", "");
        assert!(CLOSE_CHECK_SQL.contains(live));
        assert!(crate::core::loop_shadow::HOLDS_SQL.contains(live));
        assert!(WAIT_BASIS_SQL.contains(
            "tl.agent_id = $2::uuid and tl.thread_root_id = $1::uuid and tl.ended_at is null and tl.expires_at > now() \
             and ($3::text is null or tl.cause_message_id::text is distinct from lower($3::text))"
        ));
        // 안 읽힌 글 — 닫기와 같은 줄에 「이 턴을 부른 글은 뺀다」만 더한다.
        let unread = routed_unread!("");
        let head = &unread[..unread.len() - 1];
        assert!(WAIT_BASIS_SQL.contains(head) && CLOSE_CHECK_SQL.contains(head));
        assert!(WAIT_BASIS_SQL.contains("i.message_id::text <> lower($3::text)"));
        // 사람의 답을 기다리는 근거는 카드 한 가지다 — 글의 선언 칸(`meta.objective`)은 읽지 않는다.
        assert_eq!(WAIT_BASIS_SQL.matches("q.meta ? 'ask'").count(), 1);
        assert!(!WAIT_BASIS_SQL.contains("objective"));
        // 돌릴 문장은 깨움 행을 읽는다(낱말이 정확히 한 번).
        assert_eq!(WAIT_BASIS_SQL.matches("join inbox i on").count(), 1);
        assert!(wait_basis_sql().contains(crate::core::wake_only::UNREAD_SHAPE));
        let low = WAIT_BASIS_SQL.to_lowercase();
        assert!(!low.contains("update ") && !low.contains("insert "));
    }

    #[test]
    fn close_check_reads_agent_rows_from_wakes() {
        let sql = close_check_sql();
        assert!(sql.contains(crate::core::wake_only::UNREAD_SHAPE));
        assert!(sql.ends_with("for update of w"));
    }

    fn facts(bits: u8) -> Facts {
        let b = |i: u8| bits & (1 << i) != 0;
        Facts {
            posted_report: b(0),
            posted_fail: b(1),
            open_ask: b(2),
            scheduled_wake: b(3),
            sub_delegation_open: b(4),
            posted_any: b(5),
            turn_canceled: b(6),
        }
    }

    #[test]
    fn would_close_table() {
        let f = Facts::default();
        let cases = [
            (f, None),
            (
                Facts {
                    posted_any: true,
                    ..f
                },
                Some(("answered", "done")),
            ),
            (
                Facts {
                    posted_report: true,
                    posted_any: true,
                    ..f
                },
                Some(("report", "done")),
            ),
            (
                Facts {
                    posted_fail: true,
                    posted_report: true,
                    ..f
                },
                Some(("fail", "failed")),
            ),
            (
                Facts {
                    turn_canceled: true,
                    ..f
                },
                Some(("canceled", "canceled")),
            ),
            (
                Facts {
                    turn_canceled: true,
                    posted_report: true,
                    ..f
                },
                Some(("report", "done")),
            ),
            // 기다리는 판정은 글을 냈어도 닫지 않는다.
            (
                Facts {
                    open_ask: true,
                    posted_any: true,
                    ..f
                },
                None,
            ),
            (
                Facts {
                    scheduled_wake: true,
                    posted_any: true,
                    ..f
                },
                None,
            ),
            (
                Facts {
                    sub_delegation_open: true,
                    posted_any: true,
                    ..f
                },
                None,
            ),
        ];
        for (facts, want) in cases {
            let got = would_close(facts, judge(facts)).map(|c| (c.by, c.state));
            assert_eq!(got, want, "{facts:?}");
        }
    }

    /// 일곱 사실의 모든 조합에서 — 닫았을 상태는 끝난 상태이고, 기다리는 판정은 닫지 않는다.
    #[test]
    fn would_close_exhaustive_invariants() {
        for bits in 0u8..128 {
            let f = facts(bits);
            let v = judge(f);
            let c = would_close(f, v);
            if let Some(c) = c {
                assert!(work::is_closed(c.state), "{f:?}");
                assert!(matches!(v, Verdict::Settled | Verdict::Silent), "{f:?}");
            }
            let waiting = matches!(
                v,
                Verdict::WaitingOnHuman | Verdict::WaitingOnWake | Verdict::WaitingOnChild
            );
            if waiting {
                assert_eq!(c, None, "{f:?}");
            }
            assert_eq!(
                v == Verdict::Settled,
                c.is_some() && c.unwrap().by != "answered"
            );
        }
    }

    #[test]
    fn payload_carries_ids_verdict_and_facts_only() {
        let f = Facts {
            posted_report: true,
            posted_any: true,
            ..Facts::default()
        };
        let v = judge(f);
        let mut j = Judged {
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            cause_message_id: "m".into(),
            facts: f,
            verdict: v,
            target: Some(Target {
                work_id: "w".into(),
                root: true,
                via: "routed".into(),
            }),
            close: would_close(f, v),
            overlap: false,
            closed: false,
            skip: None,
            declared: None,
            capable: false,
        };
        let p = payload("l", &j);
        assert_eq!(
            p,
            json!({
                "leaseId": "l", "causeMessageId": "m", "verdict": "settled",
                "facts": { "report": true, "fail": false, "openAsk": false, "wake": false,
                           "subDelegation": false, "posted": true, "canceled": false },
                "root": true, "via": "routed", "wouldClose": "done", "closeBy": "report",
                "overlap": false, "closed": false, "closeSkipped": null, "declared": null,
            })
        );
        j.overlap = true;
        j.skip = Some(Skip::OpenChild);
        let p = payload("l", &j);
        assert_eq!(
            (&p["overlap"], &p["closeSkipped"]),
            (&json!(true), &json!("open_child"))
        );
        j.target = None;
        j.close = None;
        let p = payload("l", &j);
        assert!(p["root"].is_null() && p["via"].is_null() && p["wouldClose"].is_null());
    }

    #[test]
    fn sql_only_reads() {
        for sql in [FACTS_SQL, WORK_SQL, OPEN_ROOTS_SQL] {
            let low = sql.to_ascii_lowercase();
            assert!(
                low.starts_with("with ") || low.starts_with("select "),
                "{sql}"
            );
            for w in [
                "insert ",
                "update ",
                "delete ",
                "for update",
                " body",
                "token",
            ] {
                assert!(!low.contains(w), "{w}: {sql}");
            }
        }
        // 임대는 끝난 것, 그 에이전트의 것만.
        assert!(FACTS_SQL.contains("agent_id = $2::uuid and ended_at is not null"));
        // 세는 것은 닫히지 않은 뿌리뿐이다.
        assert!(
            OPEN_ROOTS_SQL.contains(
                "w.parent_id is null and w.delegation_id is null and w.closed_at is null"
            )
        );
        assert_eq!(EVENT_TURN_JUDGED, "turn.judged");
    }

    #[test]
    fn privileges_insert_only_the_event_row() {
        for (t, p) in TURN_JUDGE_PRIVILEGES {
            assert!(matches!(*p, "SELECT" | "INSERT"), "{t} {p}");
            assert!(*p != "INSERT" || *t == "work_event", "{t}");
            // 토큰 해시 칸은 읽지 않는다 — 임대 표는 칸으로만 적는다.
            assert!(
                *t != "secret_turn_lease" && !t.ends_with("token_hash"),
                "{t}"
            );
        }
    }

    /// 닫기 전 확인의 모든 조합 — 하나라도 막으면 닫지 않고, 앞선 까닭이 이긴다.
    #[test]
    fn close_guard_blocks_on_any_reason() {
        for bits in 0u8..16 {
            let b = |i: u8| bits & (1 << i) != 0;
            let got = close_guard(b(0), b(1), b(2), b(3));
            assert_eq!(got.is_none(), bits == 0, "{bits}");
            let want = if b(0) {
                Some(Skip::Closed)
            } else if b(1) {
                Some(Skip::OpenChild)
            } else if b(2) {
                Some(Skip::LiveTurn)
            } else if b(3) {
                Some(Skip::PendingMessage)
            } else {
                None
            };
            assert_eq!(got, want, "{bits}");
        }
        let names: std::collections::HashSet<_> = [
            Skip::NotRoot,
            Skip::Closed,
            Skip::OpenChild,
            Skip::LiveTurn,
            Skip::PendingMessage,
            Skip::OpenUnder,
        ]
        .iter()
        .map(|s| s.as_str())
        .collect();
        assert_eq!(names.len(), 6);
    }

    /// 닫는 문장은 뿌리에만 닿는다 — 하위 작업(부모·위임이 있는 행)은 조건에서 빠진다.
    #[test]
    fn close_and_sweep_touch_only_open_roots() {
        let root = "parent_id is null and delegation_id is null and closed_at is null";
        assert!(CLOSE_SQL.contains(root), "{CLOSE_SQL}");
        assert!(CLOSE_CHECK_SQL.contains("w.parent_id is null and w.delegation_id is null"));
        assert!(CLOSE_CHECK_SQL.contains("w.assignee_account_id = $2::uuid"));
        assert!(CLOSE_CHECK_SQL.ends_with("for update of w"));
        assert!(
            CLOSE_CHECK_SQL.contains("c.root_id = w.id and c.id <> w.id and c.closed_at is null")
        );
        assert!(CLOSE_CHECK_SQL.contains("i.read_at is null"));
        for sql in [SWEEP_SQL, SWEEP_WATCH_SQL] {
            assert!(sql.contains(
                "w.parent_id is null and w.delegation_id is null and w.closed_at is null"
            ));
            assert!(sql.contains("c.root_id = w.id and c.id <> w.id and c.closed_at is null"));
            // 나이는 둘 — `waiting` 을 선언했거나 라우팅된 글이 안 읽힌 뿌리는 `$3`, 그 밖은 `$1`. 선언은 마지막 판정 사건에서 읽는다.
            assert!(sql.contains(
                "make_interval(secs => case when j.waiting or u.unread then $3::int else $1::int end)"
            ));
            // 안 읽힌 글 확인은 닫기와 같은 글자다 — 돌릴 때 깨움 행을 읽게 바뀐다(낱말이 정확히 한 번).
            assert!(
                sql.contains(routed_unread!("")) && CLOSE_CHECK_SQL.contains(routed_unread!(""))
            );
            assert_eq!(sql.matches("join inbox i on").count(), 1);
            assert!(sql.contains(
                "e.work_id = w.id and e.kind = 'turn.judged' order by e.id desc limit 1"
            ));
            assert!(sql.contains(
                "case when waiting then 'waiting' when unread then 'unread' else 'stale' end"
            ));
            assert!(sql.contains("skip locked"));
            // 일을 끝내지 않는다 — 작업 행을 고치는 말이 없다.
            assert!(!sql.contains("update work") && !sql.contains("'canceled'"));
            assert_eq!(sql.matches("'root.kept'").count(), 2);
        }
        // 열린 PR 감시 제외는 한쪽 문장에만 — 루프의 기다림 근거와 같은 조건(그 담당 × 그 스레드 × 열린 감시).
        assert!(!SWEEP_SQL.contains("pr_watch"));
        for watch in [false, true] {
            let run = sweep_sql_run(watch);
            assert!(!run.contains("join inbox i on") && run.contains("from wake w"));
            assert_eq!(run.contains("pr_watch"), watch);
        }
        assert!(
            SWEEP_WATCH_SQL.contains("pw.state = 'open' and ps.account_id = w.assignee_account_id")
        );
        assert!(SWEEP_WATCH_SQL.contains("ps.thread_root_id = w.thread_root_id)"));
        assert!(SWEEP_WAITING_AGE > SWEEP_AGE);
        assert_eq!(EVENT_ROOT_KEPT, "root.kept");
        for sql in [CLOSE_SQL, CLOSE_CHECK_SQL, SWEEP_SQL, SWEEP_WATCH_SQL] {
            let low = sql.to_ascii_lowercase();
            for w in ["delete ", " body", "token"] {
                assert!(!low.contains(w), "{w}: {sql}");
            }
        }
        // 닫기에 더 드는 권한은 작업 상태 고치기와 인박스·계정·감사 줄의 칸 읽기뿐이다.
        for (t, p) in TURN_CLOSE_PRIVILEGES {
            assert!(
                (*t == "work" && *p == "UPDATE")
                    || (["inbox.", "account.", "audit_log."]
                        .iter()
                        .any(|x| t.starts_with(x))
                        && *p == "SELECT"),
                "{t} {p}"
            );
        }
    }

    /// 사실 문장은 취소를 스레드까지 가르고(스레드 없는 옛 줄은 채널까지), 겹친 임대를 본다.
    #[test]
    fn facts_split_cancel_by_thread_and_see_overlap() {
        assert!(FACTS_SQL.contains(
            "coalesce(a.detail->>'threadRootId', l.thread_root_id::text) = l.thread_root_id::text"
        ));
        assert!(FACTS_SQL.contains("o.id <> l.id and o.created_at < l.ended_at"));
        // P4 — 이 스레드로 보고하기로 한 다른 스레드의 부름도 열린 하위 위임으로 센다(두 판 모두).
        for sql in [FACTS_SQL, LATE_FACTS_SQL] {
            assert!(sql.contains(
                "(sd.thread_root_id = l.thread_root_id or sd.report_to_root_id = l.thread_root_id)"
            ));
        }
    }

    /// 줄은 [`QUEUE_MAX`] 까지다 — 넘으면 서지 못하고, 떨어지면 자리가 돌아온다.
    #[test]
    fn queue_is_bounded() {
        let mut held = Vec::new();
        while let Some(q) = Queued::enter() {
            held.push(q);
            assert!(held.len() <= QUEUE_MAX);
        }
        assert!(Queued::enter().is_none());
        held.pop();
        let again = Queued::enter();
        assert!(again.is_some());
        drop(again);
        drop(held);
        assert!(Queued::enter().is_some());
    }

    #[test]
    fn late_switch_is_off_unless_shadow_or_on() {
        assert_eq!(parse_late(None), Late::Off);
        assert_eq!(parse_late(Some("")), Late::Off);
        assert_eq!(parse_late(Some("true")), Late::Off);
        assert_eq!(parse_late(Some(" Shadow ")), Late::Shadow);
        assert_eq!(parse_late(Some("ON")), Late::On);
        // 이 시험 프로세스는 켜지 않는다.
        assert_eq!(late(), Late::Off);
        assert_eq!(LATE_SWITCH_ENV, "HARKROOM_LATE_JUDGE");
        for c in ["unjudged", "expired", "resync"] {
            assert_eq!(late_case(c), Some(c));
        }
        assert_eq!(late_case("other"), None);
    }

    #[test]
    fn late_sweep_runs_once_per_interval_and_shadow_notes_a_lease_once() {
        let t0 = Instant::now();
        assert!(late_due(t0));
        assert!(!late_due(t0 + Duration::from_secs(15)));
        assert!(!late_due(t0 + LATE_EVERY - Duration::from_secs(1)));
        assert!(late_due(t0 + LATE_EVERY));
        assert!(late_first("l1", "unjudged"));
        assert!(!late_first("l1", "unjudged"));
        // 같은 임대라도 까닭이 다르면 따로 적는다(판정 뒤의 뒤늦은 맞춤).
        assert!(late_first("l1", "resync"));
        assert!(late_first("l2", "unjudged"));
    }

    /// 늦은 판정 문장은 읽기만 하고, 마지막 임대 하나·열린 작업·임대의 판정 사건만 본다.
    #[test]
    fn late_statements_only_read_the_last_lease_of_open_work() {
        for sql in [LATE_SQL, LATE_STILL_SQL, LATE_FACTS_SQL] {
            let low = sql.to_ascii_lowercase();
            assert!(
                low.starts_with("with ") || low.starts_with("select "),
                "{sql}"
            );
            for w in [
                "insert ",
                "update ",
                "delete ",
                "for update",
                " body",
                "token",
            ] {
                assert!(!low.contains(w), "{w}: {sql}");
            }
        }
        assert!(LATE_SQL.contains("w.closed_at is null and w.assignee_account_id is not null"));
        assert!(LATE_SQL.contains("order by tl.created_at desc, tl.id desc limit 1"));
        assert!(LATE_SQL.contains("coalesce(l.ended_at, l.expires_at) >= o.since"));
        assert!(LATE_SQL.contains("x.ended_at is null and x.expires_at > now()"));
        assert!(LATE_SQL.contains("limit $4"));
        for sql in [LATE_SQL, LATE_STILL_SQL] {
            assert!(sql.contains("je.kind = 'turn.judged' and je.payload->>'leaseId' = "));
            assert!(
                sql.contains("ce.kind = 'delegation.closed' and ce.payload->>'resync' = 'true'")
            );
        }
        assert!(LATE_STILL_SQL.contains("where l.id = $1::uuid and l.agent_id = $2::uuid"));
        // 사실 문장 둘은 임대 조건과 끝 칸만 다르다.
        assert!(
            LATE_FACTS_SQL
                .contains("agent_id = $2::uuid and (ended_at is not null or expires_at <= now())")
        );
        assert!(LATE_FACTS_SQL.contains("coalesce(ended_at, expires_at) as ended_at"));
        assert_eq!(
            LATE_FACTS_SQL
                .replace("coalesce(ended_at, expires_at) as ended_at", "ended_at")
                .replace(
                    "(ended_at is not null or expires_at <= now())",
                    "ended_at is not null"
                ),
            FACTS_SQL
        );
        // 읽는 칸은 판정 권한 안이다 — 임대 표에서 새로 읽는 칸이 없다.
        for col in [
            "id",
            "agent_id",
            "thread_root_id",
            "created_at",
            "ended_at",
            "expires_at",
        ] {
            assert!(
                TURN_JUDGE_PRIVILEGES
                    .contains(&(format!("secret_turn_lease.{col}").leak() as &str, "SELECT")),
                "{col}"
            );
        }
        assert_eq!(
            super::super::work_shadow::EVENT_DELEGATION_CLOSED,
            "delegation.closed"
        );
        assert!(
            LATE_EXPIRED_SEC > LATE_ENDED_SEC && LATE_ENDED_SEC as u64 > SETTLE_DELAY.as_secs()
        );
    }

    #[test]
    fn hook_is_a_noop_when_not_enabled() {
        // 풀이 없으면(켜지 않았으면) 런타임 밖에서도 그냥 돌아온다.
        turn_ended(
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
        );
    }
}
