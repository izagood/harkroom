//! 깨움의 출처와 권한용 일(마이그레이션 280) — **적기만** 한다. 이 칸을 읽어 판정하는 곳은 아직 없다.
//!
//! - 깨움 행을 쓰는 함수([`super::wake_write`])는 [`Stamp`] 를 꼭 받는다: 어느 길로 깨웠나([`WakeOrigin`])와, 그 깨움이 잇는 일.
//! - 일은 **정확히 아는 때만** 적는다. 모르면 비우고(「모름」) 깨움은 그대로 넣는다. 있던 `wake.work_id`·`work.parent_id` 는 근삿값이
//!   섞여 있어 여기서 읽지 않는다.
//! - 이 판이 잇는 길: 깨움 → 임대([`lease_work`]) → 그 턴이 부른 에이전트의 깨움·그 턴이 건 예약([`turn_work`]) → 예약이 울린
//!   깨움([`reservation`]). 하나로 정해지지 않으면 비운다. **첫 값을 넣는 길(사람 글 → 새 뿌리 일)은 뒤 판 몫이라, 그때까지
//!   일 칸은 늘 빈다.**
//! - 위임·결말·PR 감시·한도 대기·카드 답은 이을 일을 뒤 판이 정한다 — 지금은 출처만 적는다([`Stamp::unknown`]).
//! - 기동 때 [`AUTH_WORK_PRIVILEGES`] 가 없으면 일은 비우고 출처만 적는다. 읽기는 저장점 안이라 실패가 깨움·임대로 번지지 않는다.
//! - 새 길을 더할 때: [`WakeOrigin`] 에 갈래를 더하고, `wake_origin_known` 제약을 넓히는 마이그레이션을 쓰고, [`REASONS`] 를 맞춘다.
//!   빠뜨리면 아래 시험과 `tests/wake_origin.rs` 가 실패한다.
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

macro_rules! origins {
    ($($(#[$doc:meta])* $name:ident = $text:literal),+ $(,)?) => {
        /// 깨움을 낳은 길. 「안 적힘」(`unrecorded`)은 옛 서버·옛 행만 갖는 DB 기본값이라 여기에 없다.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum WakeOrigin { $($(#[$doc])* $name),+ }
        impl WakeOrigin {
            pub const ALL: &'static [WakeOrigin] = &[$(WakeOrigin::$name),+];
            /// `wake.origin` 에 적는 글자.
            pub const fn as_str(self) -> &'static str {
                match self { $(WakeOrigin::$name => $text),+ }
            }
        }
    };
}

origins! {
    /// 사람이 새 글(스레드 머리)로 부름.
    HumanPost = "human_post",
    /// 사람이 답글로 부름.
    HumanReply = "human_reply",
    /// 사람이 자기 글을 고쳐 새로 부름. 에이전트가 고친 글은 아무도 깨우지 않는다(`msg_edit.rs` 의 `agent_author`).
    MessageEdit = "message_edit",
    /// 내가 세운 카드에 답이 왔다.
    AskAnswered = "ask_answered",
    /// 내가 세운 카드가 답 없이 닫혔다.
    AskClosed = "ask_closed",
    /// 남이 세운 카드의 답으로, 그 카드가 걸린 계획 단계의 담당이 깼다.
    AskStep = "ask_step",
    /// 그림의 버튼·체크 누름.
    UiAction = "ui_action",
    /// 에이전트가 글로 부름(멘션·답글·DM).
    AgentCall = "agent_call",
    /// 서버가 세운 줄이 부름.
    SystemLine = "system_line",
    /// 자동화 회차 글.
    Automation = "automation",
    /// 계획판 자동 진행 줄.
    PlanAuto = "plan_auto",
    /// 계획판 「시작」 글 — 누른 것은 사람이지만 본문은 서버가 쓴다.
    PlanStart = "plan_start",
    /// 미리 써 둔 예약 글이 나감 — 쓴 때와 깨운 때가 다르다(턴이 건 예약은 `scheduled`).
    ScheduledPost = "scheduled_post",
    /// 일 넘기기 — 담당을 깨움.
    Delegation = "delegation",
    /// 넘긴 일의 결말 — 넘긴 쪽을 깨움.
    DelegationDone = "delegation_done",
    /// 넘긴 일의 소식·진전 없음 알림 — 넘긴 쪽을 깨움.
    DelegationUpdate = "delegation_update",
    /// 턴이 스스로 건 예약.
    Scheduled = "scheduled",
    /// 사용 한도 대기 뒤 재개.
    QuotaWait = "quota_wait",
    /// 목적 다시 알림.
    ObjectiveLoop = "objective_loop",
    /// 스위치 시험 결과 알림.
    SwitchTrial = "switch_trial",
    /// PR 감시 — 감시를 건 에이전트.
    PrWatch = "pr_watch",
    /// 머지 큐 감시가 끝나 같이 깨운 위임자(감시를 건 쪽이 아니다).
    PrWatchLead = "pr_watch_lead",
}

/// 깨움 사유(`inbox.reason`·`wake.reason`) 전부와, 그 사유로 올 수 있는 출처. `inbox_reason_check` 와 같은 목록이어야 한다.
/// 에이전트 깨움이 되지 않는 사유는 빈 목록이다.
pub const REASONS: &[(&str, &[WakeOrigin])] = {
    use WakeOrigin::*;
    &[
        (
            "mention",
            &[
                HumanPost,
                HumanReply,
                MessageEdit,
                AgentCall,
                SystemLine,
                Automation,
                PlanAuto,
                PlanStart,
                ScheduledPost,
            ],
        ),
        (
            "team_mention",
            &[
                HumanPost,
                HumanReply,
                MessageEdit,
                AgentCall,
                SystemLine,
                Automation,
                PlanAuto,
                PlanStart,
                ScheduledPost,
            ],
        ),
        (
            "thread_reply",
            &[
                HumanReply,
                AgentCall,
                SystemLine,
                Automation,
                PlanStart,
                ScheduledPost,
            ],
        ),
        (
            "dm",
            &[
                HumanPost,
                HumanReply,
                AgentCall,
                SystemLine,
                Automation,
                PlanStart,
                ScheduledPost,
            ],
        ),
        (
            "wake",
            &[
                Scheduled,
                QuotaWait,
                ObjectiveLoop,
                SwitchTrial,
                PrWatch,
                PrWatchLead,
            ],
        ),
        ("ask_answered", &[AskAnswered, AskStep]),
        ("ask_closed", &[AskClosed]),
        ("team_delegated", &[Delegation]),
        ("delegation_done", &[DelegationDone]),
        ("delegation_update", &[DelegationUpdate]),
        // 옛 판이 쓰던 사유 — 지금 쓰는 길이 없다(폴이 `delegation_update` 를 바꿔 보일 뿐이다).
        ("delegation_followup", &[]),
        ("ui_action", &[UiAction]),
        // SQL 함수(233·234)가 inbox 에만 넣는다 — 깨움 행을 만들지 않고, 부르는 서버 코드도 없다.
        ("bg_round", &[]),
    ]
};

/// 깨움 한 번에 적는 것 — 출처(필수)와 정확히 아는 일.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub origin: WakeOrigin,
    /// 그 깨움이 잇는 일. 정확히 모르면 `None`.
    pub work: Option<String>,
}

impl Stamp {
    /// 이을 일을 모른다 — 출처만 적는다.
    pub const fn unknown(origin: WakeOrigin) -> Stamp {
        Stamp { origin, work: None }
    }
}

/// 일을 잇는 데 드는 권한(글·임대 쓰기 풀). 없으면 일 칸을 비운다.
pub const AUTH_WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.auth_work_id", "SELECT"),
    ("agent_wake.auth_work_id", "SELECT"),
    ("agent_wake.auth_work_id", "INSERT"),
    ("secret_turn_lease.auth_work_id", "SELECT"),
    ("secret_turn_lease.auth_work_id", "INSERT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`AUTH_WORK_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 일을 이을 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// (에이전트 `$1`, 원인 글 `$2`)의 깨움이 잇는 일. 갈음된(`canceled`) 것을 뺀 깨움 행이 **모두 같은 일**을 가리킬 때만 —
/// 하나라도 비었거나 서로 다르면 비운다.
pub const LEASE_WORK_SQL: &str = "select case when count(*) = count(w.auth_work_id) and count(distinct w.auth_work_id) = 1 \
            then min(w.auth_work_id::text) end \
       from wake w where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state <> 'canceled'";

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 턴의 일. 그 턴의 살아 있는 임대가 있고, 그 에이전트의 살아 있는 임대가 **모두 같은 일**을
/// 가리킬 때만 — 나란히 도는 턴의 일이 갈리거나 하나라도 모르면 비운다.
pub const TURN_WORK_SQL: &str = "select case when count(*) filter (where l.cause_message_id = $2::uuid) = 1 \
             and count(*) = count(l.auth_work_id) and count(distinct l.auth_work_id) = 1 \
            then min(l.auth_work_id::text) end \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.ended_at is null and l.expires_at > now()";

/// 예약 `$1`(`agent_wake.id`)의 일 — 예약을 걸 때 적어 둔 값.
pub const RESERVED_WORK_SQL: &str =
    "select k.auth_work_id::text from agent_wake k where k.id = $1::uuid";

/// 예약 줄 `$1` 의 갈래 — 서버가 줄을 세울 때 `meta` 에 찍은 표지로 가른다. 표지가 없으면 턴이 스스로 건 예약이다.
pub const RESERVED_KIND_SQL: &str = "select case when m.meta->'wake' ? 'loop' then 'objective_loop' \
             when m.meta->'wake' ? 'quotaWait' then 'quota_wait' \
             when m.meta ? 'switchTrial' then 'switch_trial' \
             else 'scheduled' end \
       from message m where m.id = $1::uuid";

/// 저장점 안에서 일 하나를 읽는다. 꺼져 있거나 실패하면 `None`(실패는 로그 한 줄).
async fn read(
    conn: &mut PgConnection,
    what: &str,
    sql: &'static str,
    binds: &[&str],
) -> Option<String> {
    use sqlx::Connection;
    if !ready() {
        return None;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("wake origin: {what} unknown (savepoint)");
        return None;
    };
    let mut q = sqlx::query_scalar::<_, Option<String>>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    match q.fetch_optional(&mut *sp).await {
        Ok(v) => {
            if sp.commit().await.is_err() {
                eprintln!("wake origin: {what} unknown (release)");
                return None;
            }
            v.flatten()
        }
        Err(e) => {
            eprintln!(
                "wake origin: {what} unknown ({})",
                crate::db_trace::kind(&e)
            );
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 원인 글로 받는 새 임대에 적을 일([`LEASE_WORK_SQL`]).
pub async fn lease_work(conn: &mut PgConnection, agent: &str, cause: &str) -> Option<String> {
    read(conn, "lease", LEASE_WORK_SQL, &[agent, cause]).await
}

/// 지금 도는 턴의 일([`TURN_WORK_SQL`]). 원인을 모르는 요청이면 `None`.
pub async fn turn_work(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
) -> Option<String> {
    let cause = cause.filter(|c| super::msg_read::is_uuid(c))?;
    read(conn, "turn", TURN_WORK_SQL, &[agent, cause]).await
}

/// 울리는 예약의 출처와 일 — `wake_id` 는 예약 행, `line` 은 대기 줄. 스스로 건 예약만 일을 잇는다.
pub async fn reservation(
    conn: &mut PgConnection,
    wake_id: &str,
    line: &str,
) -> Result<Stamp, sqlx::Error> {
    let kind: String = sqlx::query_scalar(RESERVED_KIND_SQL)
        .bind(line)
        .fetch_one(&mut *conn)
        .await?;
    let origin = match kind.as_str() {
        "objective_loop" => WakeOrigin::ObjectiveLoop,
        "quota_wait" => WakeOrigin::QuotaWait,
        "switch_trial" => WakeOrigin::SwitchTrial,
        _ => WakeOrigin::Scheduled,
    };
    let work = match origin {
        WakeOrigin::Scheduled => read(conn, "reservation", RESERVED_WORK_SQL, &[wake_id]).await,
        _ => None,
    };
    Ok(Stamp { origin, work })
}
