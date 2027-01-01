//! 신호 E 나머지 — 사람이 멈춘 턴이 넘긴 일의 **담당 턴까지** 멈춤을 전한다.
//!
//! 지금까지: 사람이 턴을 멈추면 그 에이전트가 그 스레드에서 넘긴 미결 위임은 DB 에서 닫히지만([`super::turn_settle`] ②),
//! 그 위임으로 돌던 담당의 턴은 신호를 못 받아 끝까지 돈다. 이 모듈은 그 사이를 메운다.
//!
//! - 스위치 `HARKROOM_CANCEL_DOWN=on`(기본 꺼짐, 등록부 [`super::switches::CANCEL_DOWN`]). 꺼져 있으면 읽는 것도 보내는 것도 없다.
//!   스위치의 주체는 **사람이 멈춘 그 에이전트**다(릴레이 세션의 에이전트 — 서버가 아는 값).
//! - 범위: 멈춘 세션이 밝힌 **작업 아래의** 위임만이다(위임이 낳은 작업 행의 부모가 그 작업 — [`LED_OPEN_SQL`]). 같은 에이전트가
//!   그 스레드에서 다른 작업으로 넘긴 일의 담당 턴은 끊지 않는다. 멈춘 세션이 작업을 밝히지 않았으면 아무도 끊지 않고 아래도
//!   닫지 않으며 세기만 한다(`root_no_work`). 뿌리 정리가 의무를 닫는 것은 이 모듈과 무관하게 그대로다.
//!   부모 작업은 서버가 위임을 만들 때 고른 값(그 스레드에서 넘긴 이의 가장 새 열린 작업)이라, 한 스레드에서 작업 둘을 같이
//!   돌리는 에이전트에서는 어긋날 수 있다.
//! - 차례: ① 정리 **전에** 그 작업 아래의 미결 위임 id 를 읽어 둔다([`led_open`]) ② 정리가 끝난 뒤
//!   그 가운데 **실제로 닫힌**(`notified_at` 이 찍히고 의무가 `canceled`) 위임의 작업 행만 고른다([`TARGETS_SQL`]) —
//!   정리가 롤백됐으면 아무도 끊지 않는다 ③ 담당의 도는 세션 가운데 **세션의 작업 id 가 그 작업 행**인 것만 멈춤 신호를 보낸다
//!   ([`pick`]). 작업을 밝히지 않은 세션은 끊지 않고 세기만 한다 — 같은 담당이 그 스레드·다른 스레드에서 돌리는 다른 일은 산다.
//! - 세션이 작업을 밝히지 않았으면(러너의 작업 열쇠가 꺼진 보통의 경우) **서버가** 그 에이전트·채널·스레드의 살아 있는 턴 임대로
//!   작업을 찾는다 — 임대가 **정확히 하나**일 때만이다. 멈춘 쪽은 임대의 원인 글이 라우팅됐거나 낳은 열린 작업
//!   ([`super::turn_cap::CAUSE_WORK_SQL`]), 담당 쪽은 닫힌 위임의 작업 행 가운데 임대에 찍힌 위임이 그 위임이거나 원인 글이
//!   그 작업을 낳았거나 그 작업으로 라우팅된 것([`LEASE_TARGET_SQL`] — 정리 뒤라 닫힌 작업도 본다). 임대가 없거나 둘 이상이거나
//!   작업이 하나로 안 정해지면 지금처럼 세기만 한다. 예약·보고로 깬 턴은 원인 글이 위임 글이 아니라 임대의 위임 칸으로만 잡힌다.
//! - 끊은 턴마다 감사 줄 `agent.turn.canceled` 를 남긴다(행위자 = 멈춘 사람, 대상 = 담당, 채널·스레드·세션은 **담당 세션의 값**) —
//!   멈춘 사람이 그 담당의 소유자가 아니어도 닿는 길이라 누가 끊었는지 남기고, 턴 끝 판정이 그 턴을 취소로 읽는 근거다.
//!   신호와 감사 줄이 먼저, 아래 닫기가 나중이다 — 아직 도는 담당이 그 사이 새로 넘기는 일을 줄인다.
//! - 아래로: 닫힌 위임의 담당이 **그 위임을 하다가** 넘긴 일(`parent_delegation_id` 가 그 위임)만 닫고 같은 차례를 되풀이한다
//!   ([`MAX_DEPTH`] 까지) — 담당의 턴이 지금 돌고 있지 않아도 내려간다(손자 턴은 돌고 있을 수 있다). 부모를 모르는 부름
//!   (칸이 빈 것)은 닫지도 끊지도 않는다 — 좁은 쪽으로 떨어진다.
//! - 담당의 예약은 **작업 id 가 그 작업 행과 정확히 같은 것만** 닫는다. 작업 없는(`''`) 예약과 다른 작업의 예약은 산다.
//! - 덧붙임 스위치 `HARKROOM_CANCEL_DOWN_CAUSE_WAKES=on`(기본 꺼짐, [`super::switches::CANCEL_DOWN_CAUSE_WAKES`], 주체는 같다):
//!   작업 없는(`''`) 예약도 **원인 글이 그 위임을 가리키면** 닫는다 — 예약 줄의 원인 글이 위임 글이거나, 그 작업을 낳았거나
//!   그 작업으로 라우팅된 글이거나, 그런 턴이 건 예약 줄일 때([`super::turn_settle::CAUSE_WAKES_COND`]). 예약에 작업 id 가
//!   안 적히는 보통의 경우(작업 쪼개기가 꺼짐)에 멈춘 일이 담당의 예약으로 되살아나는 것을 막는다. 원인 글이 없는 예약과
//!   다른 글(같은 스레드의 답글 등)로 깬 턴이 건 예약은 그대로 산다 — 좁은 쪽으로 떨어진다. 닫은 수는 측정 줄
//!   [`KIND_CANCEL_DOWN_WAKE`] 로 남는다.
//! - **시킨 본인의 멈춤**([`By::requester`])은 그 사람이 시킨 것에만 닿는다([`super::cancel_requester`]): 위임(뿌리에서 닫힌 것과 그 아래)은 그
//!   사람이 시킨 것만 따라가고, 담당의 세션은 작업이 맞아도 멈추기 문과 같은 판정이 「그 사람이 시킨 턴」일 때만 끊고(아니면
//!   `not_asked` 로 센다), 예약도 그 사람이 시킨 턴이 건 것만 닫는다. 시킨 사람을 모르거나 못 읽으면 건드리지 않는다.
//!   덧붙임 스위치가 켜져 있으면 서버가 그 위임의 일로 건 예약과 PR 감시도 닫는다([`super::requester_wakes`]). 소유자·admin 의 멈춤도 멘션
//!   턴이면 같다 — 그 위임이 낳은 일을 시킨 사람의 것만이다.
//! - 던지지 않는다. 읽기·쓰기가 실패하면 그 자리에서 멈추고 종류만 로그에 남긴다 — 사람의 멈춤 답은 바뀌지 않는다.
use super::relay::{CancelOutcome, RelayHub, Session};
use super::wake_preempt::{Preempted, announce};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};

/// 측정 종류 — 아래로 전한 멈춤 한 건. `account_id` 는 사람이 멈춘 에이전트, `ref_id` 는 닫힌 위임 id,
/// `detail.outcome` 은 [`Outcome::code`], `detail.depth` 는 몇 단 아래인가(1 = 바로 아래).
pub const KIND_CANCEL_DOWN: &str = "turn.cancel_down";
/// 측정 종류 — 원인 글로 찾아 닫은 작업 없는 예약. `account_id` 는 사람이 멈춘 에이전트, `ref_id` 는 닫힌 위임 id,
/// `value` 는 닫은 예약 수, `detail.outcome` 은 `closed`, `detail.depth` 는 몇 단 아래인가.
pub const KIND_CANCEL_DOWN_WAKE: &str = "turn.cancel_down_wake";
/// 따라 내려가는 깊이 상한.
pub const MAX_DEPTH: usize = 4;
/// 한 번에 보는 위임·작업 행 상한.
pub const MAX_ROWS: i64 = 200;

/// 이 모듈이 쓰는 권한(쓰기 역할) — 닫는 쓰기는 [`super::turn_settle::SETTLE_CANCEL_PRIVILEGES`] 에 이미 있다.
/// 기동 때 확인한다([`set_missing`]) — 빠졌으면 스위치가 켜져 있어도 돌지 않는다.
pub const CANCEL_DOWN_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("work", "SELECT"),
    ("work_event", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("audit_log", "INSERT"),
];

/// 기동 확인에서 권한이 빠졌다 — 켜져 있어도 읽지도 보내지도 않는다.
static MISSING: AtomicBool = AtomicBool::new(false);

/// 기동 때 한 번 — [`CANCEL_DOWN_PRIVILEGES`] 가 빠졌으면(또는 확인을 못 했으면) 이 길을 닫는다.
pub fn set_missing(missing: bool) {
    MISSING.store(missing, Ordering::Relaxed);
}

/// 그 에이전트가 그 스레드에서 **그 작업으로** 넘긴 미결 위임(`$4` 넘긴 쪽 작업 id) — 위임이 낳은 작업 행의 부모가 그 작업일 때만.
/// 잠그지 않고 읽는다.
pub const LED_OPEN_SQL: &str = "select d.id::text from team_delegation d \
      where d.lead_account_id = $1::uuid and d.thread_root_id = $2::uuid and d.notified_at is null \
        and exists (select 1 from work c where c.delegation_id = d.id and c.parent_id = $4::uuid) \
      order by d.created_at limit $3";

/// 멈춘 세션이 작업을 밝히지 않았을 때 — 그 스레드에서 넘긴 미결 위임 전부(세기만 한다).
pub const LED_ANY_SQL: &str = "select id::text from team_delegation \
      where lead_account_id = $1::uuid and thread_root_id = $2::uuid and notified_at is null \
      order by created_at limit $3";

/// 그 에이전트가 그 채널·스레드에서 쥔 살아 있는 턴 임대의 원인 글 — 둘까지만 읽는다(하나일 때만 쓴다).
pub const LEASE_CAUSE_SQL: &str = "select cause_message_id::text from secret_turn_lease       where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid         and ended_at is null and expires_at > now() limit 2";

/// 담당 쪽 — 그 에이전트의 살아 있는 임대가 **하나뿐**일 때, 닫힌 위임의 작업 행(`$4`) 가운데 그 임대가 가리키는 것.
/// 임대에 찍힌 위임이 그 작업의 위임이거나, 원인 글이 그 작업을 낳았거나 그 작업으로 라우팅됐을 때만. 닫힌 작업도 본다.
pub const LEASE_TARGET_SQL: &str = "with l as (select delegation_id, cause_message_id from secret_turn_lease         where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid           and ended_at is null and expires_at > now() limit 2)      select w.id::text from work w join l on true       where (select count(*) from l) = 1 and w.id = any($4::uuid[]) and w.assignee_account_id = $1::uuid         and (w.delegation_id = l.delegation_id or w.source_message_id = l.cause_message_id              or exists (select 1 from work_event e where e.work_id = w.id and e.kind = 'message.routed'                          and e.payload->>'messageId' = l.cause_message_id::text))       order by w.id limit 2";

/// 감사 줄의 `detail.via` — 사람이 직접 멈춘 줄과 가른다.
pub const VIA: &str = "cancel_down";

/// 멈춘 사람(감사 줄의 행위자).
#[derive(Debug, Clone, Copy)]
pub struct By<'a> {
    pub id: &'a str,
    pub handle: &'a str,
    pub ip: Option<&'a str>,
    /// 소유자·admin 이 아니라 그 턴을 시킨 본인으로 멈췄다 — 그 사람이 시킨 것에만 닿는다.
    pub requester: bool,
    /// 멈춘 세션이 멘션 턴인가 — 그때만 서버가 담당에게 건 예약과 PR 감시까지 닫는다(사람이 연 터미널은 아니다).
    pub mention: bool,
}

impl<'a> By<'a> {
    /// 이 사람이 시킨 것에만 닿아야 하면 그 사람.
    fn only(&self) -> Option<&'a str> {
        self.requester.then_some(self.id)
    }
}

/// 정리 전에 읽어 둔 것 — `scoped` 가 거짓이면 멈춘 세션이 작업을 밝히지 않은 것이라 세기만 한다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Led {
    pub ids: Vec<String>,
    pub scoped: bool,
    /// 작업을 세션이 아니라 턴 임대로 찾았다(측정 줄에 적는다).
    pub by_lease: bool,
}

/// 닫힌 위임의 작업 행 — (작업 id, 담당, 위임 id, 작업의 스레드). 위임이 실제로 닫혔고 그 담당의 의무가 `canceled` 일 때만 나온다.
pub const TARGETS_SQL: &str = "select w.id::text, w.assignee_account_id::text, d.id::text, w.thread_root_id::text \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id and i.outcome = 'canceled' \
       join work w on w.delegation_id = d.id and w.assignee_account_id = i.delegate_account_id \
      where d.id = any($1::uuid[]) and d.notified_at is not null \
      order by d.created_at, w.id limit $2";

/// 끊긴 담당이 그 위임을 하다가 넘긴 미결 위임 — 부모 칸으로만 잇는다. 그 위임을 부모로 적는 새 위임은 막지 않는다(`no key`).
pub const CHILDREN_SQL: &str = "select id::text from team_delegation \
      where parent_delegation_id = $1::uuid and lead_account_id = $2::uuid and notified_at is null \
      order by created_at limit $3 for no key update";

/// 작업 행 한 줄 — (작업 id, 담당, 위임 id, 작업의 스레드).
pub type Target = (String, String, String, String);

/// 세션 하나의 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// 그 위임의 작업으로 도는 턴 — 멈춤 신호를 보낸다(위임 id).
    Cut(String),
    /// 작업을 밝히지 않은 세션 — 끊지 않고 센다.
    NoWork,
    /// 다른 일로 도는 세션 — 건드리지 않는다.
    Other,
}

/// 세션(에이전트, 작업 id)을 닫힌 위임의 작업 행에 견준다(순수). 담당과 작업 id 가 **둘 다** 맞아야 끊는다.
pub fn pick(agent: &str, work: &str, targets: &[Target]) -> Pick {
    if !targets.iter().any(|t| t.1 == agent) {
        return Pick::Other;
    }
    if !super::channels::is_uuid(work) {
        return Pick::NoWork;
    }
    match targets
        .iter()
        .find(|t| t.1 == agent && t.0.eq_ignore_ascii_case(work))
    {
        Some(t) => Pick::Cut(t.2.clone()),
        None => Pick::Other,
    }
}

/// 측정 줄의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 멈춤 신호를 러너에 넘겼다.
    Sent,
    /// 누르는 사이 스스로 끝났다.
    Gone,
    /// 러너가 없거나 너무 옛 판이라 못 넘겼다.
    NotSent,
    /// 작업을 밝히지 않은 세션이라 끊지 않았다.
    NoWork,
    /// 시킨 본인의 멈춤인데 그 사람이 시킨 턴인지 알 수 없거나 아니라 끊지 않았다.
    NotAsked,
    /// 멈춘 세션이 작업을 밝히지 않아, 그 멈춤으로 닫힌 위임 아래로는 아무것도 하지 않았다.
    RootNoWork,
}

impl Outcome {
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Sent => "sent",
            Outcome::Gone => "gone",
            Outcome::NotSent => "not_sent",
            Outcome::NoWork => "no_work",
            Outcome::NotAsked => "not_asked",
            Outcome::RootNoWork => "root_no_work",
        }
    }

    pub fn of(o: &CancelOutcome) -> Self {
        match o {
            CancelOutcome::Ok => Outcome::Sent,
            CancelOutcome::NotFound => Outcome::Gone,
            CancelOutcome::NoRunner | CancelOutcome::RunnerOutdated => Outcome::NotSent,
        }
    }
}

/// 그 에이전트에게 켜져 있는가와, 값이 시험 범위 줄에서 왔는가. `agent` 는 릴레이 세션의 에이전트(서버가 아는 값)만 준다.
pub fn on_for(agent: &str) -> (bool, bool) {
    if MISSING.load(Ordering::Relaxed) {
        return (false, false);
    }
    let r = super::switches::read_traced(&super::switches::CANCEL_DOWN, Some(agent));
    (r.value == "on", r.trial)
}

/// 원인 글로 예약을 닫는 덧붙임이 그 에이전트에게 켜져 있는가와, 값이 시험 범위 줄에서 왔는가. [`on_for`] 가 꺼져 있으면
/// 부르지 않는다(이 스위치만 켜서는 아무 일도 없다).
pub fn cause_wakes_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::CANCEL_DOWN_CAUSE_WAKES, Some(agent));
    (r.value == "on", r.trial)
}

/// 원인 글로 닫은 예약의 측정 줄(순수). id 와 수만 싣는다.
pub fn wake_event(
    root_agent: &str,
    thread_root: &str,
    delegation: &str,
    closed: usize,
    depth: usize,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({ "outcome": "closed", "depth": depth });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = Value::Bool(true);
    }
    super::measure::Event {
        kind: KIND_CANCEL_DOWN_WAKE,
        account_id: Some(root_agent.to_owned()),
        thread_root_id: Some(thread_root.to_owned()),
        ref_id: Some(delegation.to_owned()),
        value: Some(closed as i64),
        detail: Some(detail),
        ..Default::default()
    }
}

/// 측정 줄(순수). 글 본문·핸들은 싣지 않는다.
pub fn event(
    root_agent: &str,
    thread_root: &str,
    delegation: &str,
    outcome: Outcome,
    depth: usize,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({ "outcome": outcome.code(), "depth": depth });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = Value::Bool(true);
    }
    super::measure::Event {
        kind: KIND_CANCEL_DOWN,
        account_id: Some(root_agent.to_owned()),
        thread_root_id: Some(thread_root.to_owned()),
        ref_id: Some(delegation.to_owned()),
        value: Some(1),
        detail: Some(detail),
        ..Default::default()
    }
}

/// 정리 **전에** 부른다 — 켜져 있으면 멈춘 세션의 작업(`work`) 아래의 미결 위임 id. 꺼져 있으면 읽지 않고 빈 목록이다.
/// `work` 가 uuid 가 아니면(작업을 밝히지 않은 세션) 살아 있는 턴 임대의 원인 글로 작업을 찾고([`root_work`]), 그래도 없으면
/// 그 스레드에서 넘긴 미결 위임을 세기용으로만 읽는다.
pub async fn led_open(
    write: &PgPool,
    agent: &str,
    channel: &str,
    thread_root: &str,
    work: &str,
) -> Led {
    if !on_for(agent).0 {
        return Led::default();
    }
    let mut by_lease = false;
    let found;
    let work = if super::channels::is_uuid(work) {
        work
    } else {
        found = root_work(write, agent, channel, thread_root).await;
        by_lease = found.is_some();
        found.as_deref().unwrap_or("")
    };
    let scoped = super::channels::is_uuid(work);
    let q = if scoped {
        sqlx::query_scalar(LED_OPEN_SQL)
            .bind(agent)
            .bind(thread_root)
            .bind(MAX_ROWS)
            .bind(work)
    } else {
        sqlx::query_scalar(LED_ANY_SQL)
            .bind(agent)
            .bind(thread_root)
            .bind(MAX_ROWS)
    };
    let ids = q.fetch_all(write).await.unwrap_or_else(|e| {
        log_err("read", &e);
        Vec::new()
    });
    Led {
        ids,
        scoped,
        by_lease,
    }
}

/// 멈춘 쪽 — 살아 있는 턴 임대가 정확히 하나이고 그 원인 글이 그 에이전트의 열린 작업을 가리킬 때 그 작업. 아니면 `None`.
pub async fn root_work(write: &PgPool, agent: &str, channel: &str, thread: &str) -> Option<String> {
    use super::channels::is_uuid;
    if !is_uuid(channel) || !is_uuid(thread) {
        return None;
    }
    let causes: Vec<Option<String>> = sqlx::query_scalar(LEASE_CAUSE_SQL)
        .bind(agent)
        .bind(channel)
        .bind(thread)
        .fetch_all(write)
        .await
        .unwrap_or_else(|e| {
            log_err("lease", &e);
            Vec::new()
        });
    let [Some(cause)] = causes.as_slice() else {
        return None;
    };
    super::turn_cap::work_for_cause(write, agent, channel, thread, cause)
        .await
        .unwrap_or_else(|e| {
            log_err("lease", &e);
            None
        })
}

/// 담당 쪽 — 작업을 밝히지 않은 세션의 턴 임대가 닫힌 위임의 작업 행 하나를 가리킬 때 그 작업 id. 아니면 `None`.
pub async fn lease_work(write: &PgPool, s: &Session, targets: &[Target]) -> Option<String> {
    use super::channels::is_uuid;
    let (who, channel, thread) = (
        field(s, "agentAccountId"),
        field(s, "channelId"),
        field(s, "threadRootId"),
    );
    if !is_uuid(&channel) || !is_uuid(&thread) {
        return None;
    }
    let works: Vec<String> = targets
        .iter()
        .filter(|t| t.1 == who)
        .map(|t| t.0.clone())
        .collect();
    let hit: Vec<String> = sqlx::query_scalar(LEASE_TARGET_SQL)
        .bind(&who)
        .bind(&channel)
        .bind(&thread)
        .bind(works)
        .fetch_all(write)
        .await
        .unwrap_or_else(|e| {
            log_err("lease", &e);
            Vec::new()
        });
    match hit.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// 아래로 끊은 턴의 감사 줄(순수) — 채널·스레드·세션은 **담당 세션의 값**이다(턴 끝 판정이 그 값으로 그 턴을 찾는다).
/// 시킨 본인의 멈춤이면 그 표지와 담당 턴의 원인 글을 더한다 — 읽는 쪽이 그 사람이 시킨 턴에만 취소로 읽는다.
pub fn audit_detail(session: &Session, delegation: &str, requester: bool) -> Value {
    let mut d = json!({
        "sessionId": session.get("sessionId").cloned().unwrap_or(Value::Null),
        "channelId": session.get("channelId").cloned().unwrap_or(Value::Null),
        "threadRootId": session.get("threadRootId").cloned().unwrap_or(Value::Null),
        "via": VIA,
        "delegationId": delegation,
    });
    if requester {
        d[super::cancel_requester::MARK] = Value::from(super::cancel_requester::VIA);
        d["causeMessageId"] = session
            .get("causeMessageId")
            .cloned()
            .unwrap_or(Value::Null);
    }
    d
}

/// 위임 `ids` 가운데 이 멈춤이 닿아도 되는 것 — `only` 가 있으면 그 사람이 시킨 것만.
async fn reachable(
    write: &PgPool,
    ids: Vec<String>,
    only: Option<&str>,
) -> Result<Vec<String>, sqlx::Error> {
    match only {
        Some(who) => {
            let mut conn = write.acquire().await?;
            super::cancel_requester::only_theirs(&mut conn, ids, who).await
        }
        None => Ok(ids),
    }
}

fn log_err(what: &str, e: &sqlx::Error) {
    // 값·id 를 남기지 않는다 — 종류만.
    eprintln!(
        "front: cancel-down {what} failed ({})",
        crate::db_trace::kind(e)
    );
}

fn field(s: &Session, k: &str) -> String {
    s.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

/// 닫힌 위임의 작업 행 하나 아래를 닫는다(한 트랜잭션) — 담당이 그 위임을 하다가 넘긴 미결 위임과, 담당이 그 작업으로 건 예약.
/// `cause_wakes` 가 참이면 작업 없는 예약 가운데 원인 글이 그 위임을 가리키는 것도 닫는다. `only` 가 있으면 그 사람이 시킨 위임·예약만
/// 닫는다. (닫은 위임 id, 그렇게 닫은 예약 수).
pub async fn close_below(
    write: &PgPool,
    t: &Target,
    cause_wakes: bool,
    only: Option<&str>,
    mention: bool,
) -> Result<(Vec<String>, usize), sqlx::Error> {
    let (work, lead, delegation, thread) = (&t.0, &t.1, &t.2, &t.3);
    let mut tx = write.begin().await?;
    let ids: Vec<String> = sqlx::query_scalar(CHILDREN_SQL)
        .bind(delegation)
        .bind(lead)
        .bind(MAX_ROWS)
        .fetch_all(&mut *tx)
        .await?;
    let ids = match only {
        Some(who) => super::cancel_requester::only_theirs(&mut tx, ids, who).await?,
        None => ids,
    };
    let mut out = Preempted::default();
    for d in &ids {
        super::turn_settle::close_led(&mut tx, d, &mut out).await?;
    }
    super::turn_settle::close_work_wakes(&mut tx, thread, lead, work, only, &mut out).await?;
    let by_cause = if cause_wakes {
        super::turn_settle::close_cause_wakes(
            &mut tx, thread, lead, delegation, work, only, &mut out,
        )
        .await?
    } else {
        0
    };
    announce(&mut tx, &out).await?;
    tx.commit().await?;
    // 서버가 그 위임의 일로 건 예약과 PR 감시 — 작업 없는 예약까지 닫는 스위치가 켜져 있을 때만. 소유자·admin 이 멈췄으면 그 위임이 낳은
    // 일을 시킨 사람의 것이다. 모르면 남긴다.
    let asker = match only {
        Some(who) => Some(who.to_owned()),
        None if cause_wakes && mention => {
            super::wake_origin::call_asker(write, delegation, lead).await
        }
        None => None,
    };
    if let (true, Some(who)) = (cause_wakes, asker.as_deref()) {
        super::requester_wakes::close(
            write,
            super::requester_wakes::Scope {
                agent: lead,
                thread,
                who,
                delegation: Some(delegation),
            },
        )
        .await;
    }
    Ok((ids, by_cause))
}

/// 정리 **뒤에** 부른다. `led` 는 [`led_open`] 이 준 것, `agent` 는 사람이 멈춘 에이전트, `by` 는 멈춘 사람이다.
/// 보낸 멈춤 신호 수를 돌려준다(시험용).
pub async fn run(
    hub: &RelayHub,
    write: &PgPool,
    by: By<'_>,
    agent: &str,
    thread_root: &str,
    led: Led,
) -> usize {
    let (on, trial) = on_for(agent);
    if !on {
        return 0;
    }
    let wakes = cause_wakes_for(agent);
    cut(hub, write, by, agent, thread_root, led, trial, wakes).await
}

/// [`run`] 의 몸통 — 스위치는 부르는 쪽이 본다. `wakes` 는 (원인 글로 예약도 닫나, 그 값이 시험 범위에서 왔나).
#[allow(clippy::too_many_arguments)]
pub(super) async fn cut(
    hub: &RelayHub,
    write: &PgPool,
    by: By<'_>,
    agent: &str,
    thread_root: &str,
    led: Led,
    trial: bool,
    (cause_wakes, wakes_trial): (bool, bool),
) -> usize {
    if led.ids.is_empty() {
        return 0;
    }
    let root_by_lease = led.by_lease;
    // `lease` — 그 줄의 작업을 세션이 아니라 턴 임대로 찾았다(뿌리든 담당이든).
    let note = |d: &str, o: Outcome, depth: usize, lease: bool| {
        let mut e = event(agent, thread_root, d, o, depth, trial);
        if (lease || root_by_lease)
            && let Some(detail) = e.detail.as_mut()
        {
            detail["by"] = Value::from(if lease { "lease" } else { "root_lease" });
        }
        super::measure::record(e);
    };
    let read = |ids: Vec<String>| async move {
        sqlx::query_as::<_, Target>(TARGETS_SQL)
            .bind(ids)
            .bind(MAX_ROWS)
            .fetch_all(write)
            .await
    };
    let only = by.only();
    let ids = match reachable(write, led.ids, only).await {
        Ok(v) => v,
        Err(e) => {
            log_err("read", &e);
            return 0;
        }
    };
    if !led.scoped {
        // 멈춘 세션이 작업을 밝히지 않았다 — 어느 위임이 그 턴의 것인지 모른다. 끊지도 아래를 닫지도 않고 센다.
        match read(ids).await {
            Ok(targets) => {
                for t in &targets {
                    note(&t.2, Outcome::RootNoWork, 1, false);
                }
            }
            Err(e) => log_err("read", &e),
        }
        return 0;
    }
    let mut frontier = ids;
    let mut sent = 0;
    for depth in 1..=MAX_DEPTH {
        if frontier.is_empty() {
            break;
        }
        let targets = match read(frontier).await {
            Ok(t) => t,
            Err(e) => {
                log_err("read", &e);
                break;
            }
        };
        if targets.is_empty() {
            break;
        }
        let mut agents: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
        agents.sort();
        agents.dedup();
        // 신호와 감사 줄이 먼저다 — 아래 닫기는 그 뒤(도는 담당이 그 사이 새로 넘기는 일을 줄인다).
        let running = hub.list_sessions(Some(&agents));
        for s in &running {
            let (sid, who, mut work) = (
                field(s, "sessionId"),
                field(s, "agentAccountId"),
                field(s, "workId"),
            );
            // 세션이 작업을 밝히지 않았으면 그 턴의 임대로 찾는다 — 하나로 안 정해지면 아래에서 세기만 한다.
            let mut lease = false;
            if pick(&who, &work, &targets) == Pick::NoWork
                && let Some(w) = lease_work(write, s, &targets).await
            {
                work = w;
                lease = true;
            }
            match pick(&who, &work, &targets) {
                Pick::Other => {}
                Pick::NoWork => {
                    // 어느 위임인지 모른다 — 그 담당의 첫 줄을 근거로 적는다.
                    if let Some(t) = targets.iter().find(|t| t.1 == who) {
                        note(&t.2, Outcome::NoWork, depth, false);
                    }
                }
                Pick::Cut(d) => {
                    // 작업이 같아도 다른 사람이 시킨 턴일 수 있다 — 시킨 본인의 멈춤은 멈추기 문과 같은 판정을 세션마다 한다.
                    if let Some(me) = only {
                        let peers: Vec<Session> = running
                            .iter()
                            .filter(|p| field(p, "agentAccountId") == who)
                            .cloned()
                            .collect();
                        let theirs = super::cancel_requester::is_requester(write, me, s, &peers)
                            .await
                            .unwrap_or_else(|e| {
                                log_err("asker", &e);
                                false
                            });
                        if !theirs {
                            note(&d, Outcome::NotAsked, depth, lease);
                            continue;
                        }
                    }
                    let o = Outcome::of(&hub.cancel_session(&sid, by.handle));
                    if o == Outcome::Sent {
                        sent += 1;
                        crate::write::record_audit(
                            write,
                            crate::write::AuditEntry {
                                action: "agent.turn.canceled",
                                actor_id: Some(by.id),
                                actor_handle: Some(by.handle),
                                target: Some(&who),
                                ip: by.ip,
                                detail: audit_detail(s, &d, by.requester),
                            },
                        )
                        .await;
                    }
                    note(&d, o, depth, lease);
                }
            }
        }
        // 담당의 턴이 돌든 안 돌든 작업 행마다 아래를 닫는다 — 손자 턴은 돌고 있을 수 있다.
        let mut next = Vec::new();
        for t in &targets {
            match close_below(write, t, cause_wakes, only, by.mention).await {
                Ok((ids, by_cause)) => {
                    next.extend(ids);
                    if by_cause > 0 {
                        super::measure::record(wake_event(
                            agent,
                            thread_root,
                            &t.2,
                            by_cause,
                            depth,
                            wakes_trial,
                        ));
                    }
                }
                Err(e) => log_err("close", &e),
            }
        }
        frontier = next;
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const W1: &str = "00000000-0000-4000-8000-000000000101";
    const W2: &str = "00000000-0000-4000-8000-000000000102";
    const D1: &str = "00000000-0000-4000-8000-000000000201";

    fn targets() -> Vec<Target> {
        vec![(W1.into(), A.into(), D1.into(), B.into())]
    }

    #[test]
    fn only_the_session_running_that_work_is_cut() {
        assert_eq!(pick(A, W1, &targets()), Pick::Cut(D1.into()));
        assert_eq!(
            pick(A, &W1.to_ascii_uppercase(), &targets()),
            Pick::Cut(D1.into())
        );
        // 같은 담당이 다른 일로 도는 턴(다른 스레드·다른 사람이 건 위임).
        assert_eq!(pick(A, W2, &targets()), Pick::Other);
        // 작업은 같아도 담당이 다르면 아니다.
        assert_eq!(pick(B, W1, &targets()), Pick::Other);
    }

    #[test]
    fn a_session_without_a_work_id_is_counted_not_cut() {
        assert_eq!(pick(A, "", &targets()), Pick::NoWork);
        assert_eq!(pick(A, "not-a-uuid", &targets()), Pick::NoWork);
        // 닫힌 위임의 담당이 아니면 세지도 않는다.
        assert_eq!(pick(B, "", &targets()), Pick::Other);
        assert_eq!(pick(A, W1, &[]), Pick::Other);
    }

    #[test]
    fn outcomes_map_from_the_hub_answer() {
        assert_eq!(Outcome::of(&CancelOutcome::Ok), Outcome::Sent);
        assert_eq!(Outcome::of(&CancelOutcome::NotFound), Outcome::Gone);
        assert_eq!(Outcome::of(&CancelOutcome::NoRunner), Outcome::NotSent);
        assert_eq!(
            Outcome::of(&CancelOutcome::RunnerOutdated),
            Outcome::NotSent
        );
        assert_eq!(Outcome::Sent.code(), "sent");
        assert_eq!(Outcome::NoWork.code(), "no_work");
        assert_eq!(Outcome::RootNoWork.code(), "root_no_work");
    }

    #[test]
    fn the_audit_line_carries_the_delegate_sessions_own_place() {
        let s: Session = json!({ "sessionId": "s9", "agentAccountId": A, "channelId": B, "threadRootId": W2, "workId": W1 })
            .as_object()
            .unwrap()
            .clone();
        let d = audit_detail(&s, D1, false);
        assert_eq!(d["sessionId"], "s9");
        assert_eq!(d["channelId"], B);
        assert_eq!(d["threadRootId"], W2);
        assert_eq!(d["via"], VIA);
        assert_eq!(d["delegationId"], D1);
        // 표지는 시킨 본인의 멈춤에만 붙는다.
        assert!(d.get("stoppedBy").is_none() && d.get("causeMessageId").is_none());
        let mut s = s;
        s.insert("causeMessageId".into(), json!(D1));
        let d = audit_detail(&s, D1, true);
        assert_eq!(
            (&d["via"], &d["stoppedBy"]),
            (&json!(VIA), &json!("requester"))
        );
        assert_eq!(d["causeMessageId"], D1);
        assert!(CANCEL_DOWN_PRIVILEGES.contains(&("audit_log", "INSERT")));
    }

    #[test]
    fn the_event_carries_ids_only_and_the_trial_mark_when_scoped() {
        let e = event(A, B, D1, Outcome::Sent, 2, true);
        assert_eq!(e.kind, KIND_CANCEL_DOWN);
        assert_eq!(e.account_id.as_deref(), Some(A));
        assert_eq!(e.ref_id.as_deref(), Some(D1));
        let d = e.detail.unwrap();
        assert_eq!(d["outcome"], "sent");
        assert_eq!(d["depth"], 2);
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
        let d = event(A, B, D1, Outcome::NoWork, 1, false).detail.unwrap();
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
    }

    #[test]
    fn the_wake_event_carries_the_count_and_ids_only() {
        let e = wake_event(A, B, D1, 3, 2, true);
        assert_eq!(e.kind, KIND_CANCEL_DOWN_WAKE);
        assert_eq!(e.account_id.as_deref(), Some(A));
        assert_eq!(e.thread_root_id.as_deref(), Some(B));
        assert_eq!(e.ref_id.as_deref(), Some(D1));
        assert_eq!(e.value, Some(3));
        let d = e.detail.unwrap();
        assert_eq!(d["outcome"], "closed");
        assert_eq!(d["depth"], 2);
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
        let d = wake_event(A, B, D1, 1, 1, false).detail.unwrap();
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
        // 덧붙임은 기본이 꺼짐이다 — 켜지 않으면 작업 없는 예약은 지금처럼 산다.
        assert_eq!(
            crate::core::switches::CANCEL_DOWN_CAUSE_WAKES.default,
            "off"
        );
    }

    #[test]
    fn the_reads_stay_narrow() {
        // 실제로 닫힌 위임의, 그 담당의 작업 행만.
        assert!(TARGETS_SQL.contains("d.notified_at is not null"));
        assert!(TARGETS_SQL.contains("i.outcome = 'canceled'"));
        assert!(TARGETS_SQL.contains("w.assignee_account_id = i.delegate_account_id"));
        // 아래로는 부모 칸과 넘긴 이가 둘 다 맞는 미결 위임만.
        assert!(CHILDREN_SQL.contains("parent_delegation_id = $1::uuid"));
        assert!(CHILDREN_SQL.contains("lead_account_id = $2::uuid"));
        assert!(CHILDREN_SQL.contains("notified_at is null"));
        assert!(LED_OPEN_SQL.contains("thread_root_id = $2::uuid"));
        // 멈춘 세션의 작업 아래의 위임만.
        assert!(LED_OPEN_SQL.contains("c.delegation_id = d.id and c.parent_id = $4::uuid"));
        assert!(LED_ANY_SQL.contains("thread_root_id = $2::uuid"));
        // 임대로 찾기는 살아 있는 임대가 하나뿐일 때만이고, 그 에이전트·채널·스레드로 좁다.
        for q in [LEASE_CAUSE_SQL, LEASE_TARGET_SQL] {
            assert!(q.contains(
                "agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid"
            ));
            assert!(q.contains("ended_at is null and expires_at > now() limit 2"));
        }
        assert!(LEASE_TARGET_SQL.contains("(select count(*) from l) = 1"));
        assert!(
            LEASE_TARGET_SQL
                .contains("w.id = any($4::uuid[]) and w.assignee_account_id = $1::uuid")
        );
        for q in [
            LED_OPEN_SQL,
            LED_ANY_SQL,
            TARGETS_SQL,
            CHILDREN_SQL,
            LEASE_TARGET_SQL,
        ] {
            assert!(q.contains("limit"));
        }
        const { assert!(MAX_DEPTH >= 1 && MAX_DEPTH <= 8) };
    }
}
