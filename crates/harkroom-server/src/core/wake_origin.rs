//! 깨움의 출처와 권한용 일(마이그레이션 280·281) — **적기만** 한다. 이 칸을 읽어 판정하는 곳은 아직 없다.
//!
//! - 깨움 행을 쓰는 함수([`super::wake_write`])는 [`Stamp`] 를 꼭 받는다: 어느 길로 깨웠나([`WakeOrigin`])와, 그 깨움이 잇는 일.
//! - 일은 **정확히 아는 때만** 적는다. 모르면 비우고(「모름」) 깨움은 그대로 넣는다. 있던 `wake.work_id`·`work.parent_id` 는 근삿값이
//!   섞여 있어 여기서 읽지 않는다.
//! - 이 판이 잇는 길: 깨움 → 임대([`lease_work`]) → 그 턴이 부른 에이전트의 깨움·그 턴이 건 예약([`handed_work`]) → 예약이 울린
//!   깨움([`reservation`]). 하나로 정해지지 않으면 비운다.
//! - **첫 값은 사람 글에서만 나온다**([`open_roots`]): 사람이 세션으로 쓴 글이 에이전트를 깨우면, 깨움마다 새 뿌리 일(`auth_work`)을 세운다.
//!   글쓴이가 곧 시킨 사람이다. 앞 일에 붙이지 않으므로 다른 사람의 글은 인용·링크가 있어도, 작업 판의 쪼개기 스위치가 꺼져 있어도
//!   앞 사람의 일이 되지 않는다. 글쓴이가 세션으로 글을 고쳐 **새로** 부른 에이전트에게도 고친 때의 새 뿌리를 세운다([`open_edit_roots`]).
//!   서버가 쓴 글·예약 글·자동화 글은 뿌리를 세우지 않는다(일은 빈다).
//! - 카드 답([`card_answer`]): 답한 사람이 그 카드를 세운 턴의 뿌리를 시킨 사람일 때만 그 일을 잇는다. 아니면 비우고, 그 턴의 임대가
//!   비므로 거기서 나간 부름·예약도 빈다. 일이 안 적힌 머지 권한 카드를 직접 허락한 것만은 그 턴이 원래 하던 일을 찾아 잇는다
//!   ([`super::card_resume`]). 이을 일이 없는 보통 카드에 에이전트의 소유자가 직접 답했으면 새 뿌리 일을 세운다([`super::card_root`] —
//!   사람 글 말고 뿌리를 세우는 길은 이것 하나다). 답 없이 닫힌 카드는 잇지 않는다.
//! - 계획 단계 담당([`step_answer`]): 카드의 일이 아니라, 카드를 세운 에이전트가 그 단계로 맡긴 담당 자신의 일을 잇는다. 답 뒤에 맡기면 이미 깬
//!   빈 턴의 임대와 깨움에 그 일을 적는다([`super::step_work::fill`]).
//! - 에이전트가 쓴 글·카드·예약·감시·한도 대기·목적 다시 알림·스위치 시험은 그 턴의 에이전트가 그 일의 담당일 때만 일을 넘긴다([`handed_work`]).
//! - 위임([`delegated`], 282): 위임을 건 턴의 일 아래에 담당마다 새 하위 일을 세운다. 채널이 달라도 같다. 턴의 일을 모르면 세우지 않는다.
//!   그 일의 담당이 넘긴 에이전트가 아니어도(글로 불려 남의 일을 이은 턴) 세우지 않는다 — 세우면 사이에 낀 에이전트가 사슬에서 빠진다.
//! - 위임의 결말([`delegation_done`])·소식([`delegation_news`])·재촉([`delegation_notice`])으로 깬 위임자는 **위임할 때 적어 둔 자기 일**로
//!   돌아간다. 결말은 담당 자신의 글이 닫았을 때만이다 — 멈춤·기한·넘긴 쪽이 닫음은 비운다. 담당의 글에 적힌 일은 보지 않는다.
//! - 스레드 머리 주인이 아래 담당의 답글로 깰 때([`Stamp::back_to`]): 머리 주인이 글쓴이 일의 사슬 위쪽 담당이면 그 자기 일로 돌아간다.
//!   글쓴이의 일이 살아 있을 때만([`CANCELED_SQL`])이고, 위쪽에 그 담당의 일이 둘 이상이면 고르지 않는다.
//! - 알리는 부름([`told`] — `agent.call` 의 `expect: "none"`): 부른 쪽과 불린 쪽이 이미 일을 주고받는 사이면 불린 쪽 자신의 일을 적는다. 아니면
//!   부른 턴의 일이 그대로 적히고, 불린 쪽은 담당이 아니라서 넘기지도 판정을 지나지도 못한다.
//! - PR 감시([`arm_watch`]·[`watch_stamps`], 283): 감시를 건 턴의 일을 **갈래**([`lane`] — 시킨 사람과 사슬의 소유자들)마다 적고, 소식이 오면
//!   갈래마다 깨움 하나를 세운다. 일을 모르는 턴이 건 몫은 따로 빈 깨움이다. 큐 감시로 같이 깨는 위임자는 그 일을 낳은 위임의 자기 일로
//!   돌아간다([`watch_lead`]). 위임자의 일이 취소된 것이 확실하면 위임자는 깨우지 않는다([`lead_lines`]).
//! - 한도 대기([`stopped_work`]): 멈춘 턴의 일을 예약에 적는다. 대기 줄은 스레드마다 갈래 하나에 하나이고, 다른 일이
//!   기대면 그 예약의 일을 비운다([`lean_on_wait`]).
//! - 목적 다시 알림([`recalled`]): 알림의 종류([`Reminder`])마다 다르다. 턴이 끝나 부르면 그 턴의 일, 계획판을 훑어 부르면 그 스레드에서 같은
//!   사람이 이 에이전트에게 시킨 최근 일([`SWEPT_WORK_SQL`]), 보고처로 부르면 닫힌 부름을 건 자기 일이다. 목적의 일이 멈췄으면 어느 것이든 비운다.
//! - 계획 자동 진행([`plan_auto`]): 켠 글이 관리 에이전트에게 세운 뿌리 일. 지금 켜져 있을 때만이다.
//! - 스위치 시험: 시험을 연 턴의 일을 시험 행에 적어 두고 결과 알림이 잇는다. 자동화는 사람의 일에 잇지 않는다(늘 빈다).
//! - 취소된 일의 감시·예약은 그 일을 적은 채 깨운다 — 권한 판정이 그 자리에서 막는다. 취소는 일의 원본에서 읽는다
//!   ([`canceled`]): 사람이나 일을 넘긴 에이전트가 턴을 멈추거나([`cancel_turn`]) 사람이 멈춤 카드로 목적을 닫으면([`cancel_goal`]) 그 일에 적고(285), 위임의 취소는
//!   그 의무의 결말에 있다 — 담당의 글 없이 끝난 위임도 취소다. 새 위임이 이어받은 것(`heirs!`)은 이어받은 일을 따라간다. 담당 에이전트를 끄면 다시 켤 때까지 생긴 일이 취소로 읽힌다(287 — 일마다 적지 않고 시각으로 가른다). 사람이 멘션 턴을 멈추면 그 턴을 시킨 사람의 몫의 감시·예약만 닫는다([`super::requester_wakes`]). 그 밖의 멈춤은 감시 행을 건드리지 않는다 — 같은 감시를 건 다른 사람의 소식까지 끊긴다.
//! - [`Stamp`] 의 칸은 이 모듈만 채운다 — 다른 파일은 여기의 함수로만 일을 얻는다. 일 칸을 쓰는 문장의 자리는
//!   `tests/wake_origin_paths.rs` 가 센다.
//! - 남은 위험: 도는 턴에 끼어든 다른 사람의 글은 그 턴의 일을 바꾸지 않는다. 그 글이 낳은 깨움은 따로 제 뿌리를 갖지만, 이미 도는 턴이
//!   그 글을 읽고 한 부름·예약은 처음 시킨 사람의 일로 적힌다.
//! - 기동 때 [`AUTH_WORK_PRIVILEGES`] 가 없으면 일은 비우고 출처만 적는다. 읽기는 저장점 안이라 실패가 깨움·임대로 번지지 않는다.
//! - 새 길을 더할 때: [`WakeOrigin`] 에 갈래를 더하고, `wake_origin_known` 제약을 넓히는 마이그레이션을 쓰고, [`REASONS`] 를 맞춘다.
//!   빠뜨리면 아래 시험과 `tests/wake_origin.rs` 가 실패한다.
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

macro_rules! origins {
    ($($(#[$doc:meta])* $name:ident = $text:literal),+ $(,)?) => {
        /// 깨움을 낳은 길. 「안 적힘」(`unrecorded`)은 옛 행만 갖는 값이라 여기에 없다(DB 기본값은 284 가 걷었다).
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
    /// 꺼져 있던 기기가 켜져 시작하는 부름([`super::device_wait`]). 일은 처음 부름의 것이다.
    DeviceWait = "device_wait",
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
                DeviceWait,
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
    origin: WakeOrigin,
    /// 그 깨움이 잇는 일(`auth_work.id`). 정확히 모르면 `None`.
    work: Option<String>,
}

impl Stamp {
    /// 이을 일을 모른다 — 출처만 적는다.
    pub const fn unknown(origin: WakeOrigin) -> Stamp {
        Stamp { origin, work: None }
    }

    /// 도는 턴이 낳은 깨움 — 그 턴이 넘길 수 있는 일을 잇는다([`handed_work`]).
    pub async fn of_turn(
        conn: &mut PgConnection,
        origin: WakeOrigin,
        agent: &str,
        cause: Option<&str>,
    ) -> Stamp {
        let work = handed_work(conn, agent, cause).await;
        Stamp { origin, work }
    }

    /// `writer` 가 스레드 `thread` 에 쓴 글의 도장을 머리 주인 `owner` 에게 줄 때 — `owner` 가 그 일의 사슬 위쪽 담당이면 그 자기
    /// 일로 바꾼다([`ABOVE_WORK_SQL`]). 하나로 정해지지 않으면 도장을 그대로 준다. 에이전트의 글이 아닌 도장은 건드리지 않는다.
    pub async fn back_to(
        &self,
        conn: &mut PgConnection,
        owner: &str,
        writer: &str,
        thread: &str,
    ) -> Stamp {
        let above = match (self.origin, self.work()) {
            (WakeOrigin::AgentCall, Some(w)) => {
                read_unjitted(conn, "above", ABOVE_WORK_SQL, &[w, writer, owner, thread]).await
            }
            _ => None,
        };
        Stamp {
            origin: self.origin,
            work: above.or_else(|| self.work.clone()),
        }
    }

    /// 시험 전용 — 임의의 일을 넣는다. `src` 에서 부르면 `tests/wake_origin_paths.rs` 가 실패한다.
    #[doc(hidden)]
    pub fn for_test(origin: WakeOrigin, work: Option<&str>) -> Stamp {
        Stamp {
            origin,
            work: work.map(str::to_owned),
        }
    }

    pub const fn origin(&self) -> WakeOrigin {
        self.origin
    }

    pub fn work(&self) -> Option<&str> {
        self.work.as_deref()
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
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("wake.auth_work_id", "UPDATE"),
    ("auth_work", "SELECT"),
    ("auth_work", "INSERT"),
    ("auth_work_card", "SELECT"),
    ("auth_work_card", "INSERT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("auth_work.delegation_id", "INSERT"),
    ("wake.reason", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
];

/// PR 감시를 갈래마다 적는 데 더 드는 권한(283). 없으면 감시로 깬 턴의 일만 비운다.
pub const WATCH_WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("pr_watch_work", "SELECT"),
    ("pr_watch_work", "INSERT"),
    ("pr_watch_work.auth_work_id", "UPDATE"),
    ("pr_watch_work.armed_at", "UPDATE"),
];

/// 적힌 일을 비우거나(283) 취소를 적는(285) 데 더 드는 권한. 없어도 다른 것은 그대로 돈다 — 기동 때 빠진 것을 로그에만 남긴다.
pub const MARK_WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_wake.auth_work_id", "UPDATE"),
    ("auth_work.canceled_at", "UPDATE"),
    ("auth_work.canceled_by_account_id", "UPDATE"),
    ("auth_work.canceled_via", "UPDATE"),
    ("secret_turn_lease.channel_id", "SELECT"),
    ("team_delegation_item", "SELECT"),
    // 담당이 꺼져 있던 때(287)를 읽는다.
    ("account.disabled_at", "SELECT"),
    ("account.last_off_at", "SELECT"),
    // 멈춤의 감사 줄을 읽는다.
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.detail", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);
static WATCH_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`WATCH_WORK_PRIVILEGES`] 가 다 있으면 켠다([`enable`] 도 켜져 있어야 돈다).
pub fn enable_watch() {
    WATCH_READY.store(true, Ordering::Relaxed);
}

fn watch_ready() -> bool {
    ready() && WATCH_READY.load(Ordering::Relaxed)
}

/// 기동 때 [`AUTH_WORK_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 일을 이을 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// (에이전트 `$1`, 원인 글 `$2`)의 깨움이 잇는 일. 갈음된(`canceled`) 것을 뺀 깨움 행이 **모두 같은 일**을 가리킬 때만 —
/// 하나라도 비었거나 서로 다르면 비운다. 자기에게 넘긴 조각은 위임 글 하나에 담당 깨움과 결말 깨움이 함께 붙는다 — 결말이 났으면
/// 담당 깨움은 세지 않는다(결말의 일이 비었으면 비운다).
pub const LEASE_WORK_SQL: &str = "select case when count(*) = count(w.auth_work_id) and count(distinct w.auth_work_id) = 1 \
            then min(w.auth_work_id::text) end \
       from wake w where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state <> 'canceled' \
        and not (w.reason = 'team_delegated' and exists (\
          select 1 from wake e where e.account_id = w.account_id and e.message_id = w.message_id \
             and e.reason = 'delegation_done' and e.state <> 'canceled'))";

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 턴의 일 — **그 턴의 살아 있는 임대 하나**만 본다(한 에이전트·원인 글에 많아야 하나, 157).
/// 같은 에이전트의 다른 턴이 비었거나 다른 일이어도 상관없다. 맞는 임대가 없거나 그 임대가 비었으면 비운다 — 다른 임대로 채우지 않는다.
/// 원인 글은 오퍼레이터를 거친 값만 넘겨야 한다.
pub const TURN_WORK_SQL: &str = "select case when count(*) = 1 then min(l.auth_work_id::text) end \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.ended_at is null and l.expires_at > now()";

/// 일 `$1` 의 담당이 `$2` 일 때만 그 일.
pub const OWN_WORK_SQL: &str = "select k.id::text from auth_work k \
      where k.id = $1::uuid and k.assignee_account_id = $2::uuid";

/// 일 `$1` 의 담당이 `$2` 이고 시킨 사람이 `$3` 일 때만 그 일.
pub const ASKED_WORK_SQL: &str = "select k.id::text from auth_work k \
      where k.id = $1::uuid and k.assignee_account_id = $2::uuid and k.requester_account_id = $3::uuid";

/// 예약 `$1`(`agent_wake.id`)의 일 — 예약을 걸 때 적어 둔 값.
pub const RESERVED_WORK_SQL: &str =
    "select k.auth_work_id::text from agent_wake k where k.id = $1::uuid";

/// 예약 줄 `$1` 의 갈래 — 서버가 줄을 세울 때 `meta` 에 찍은 표지로 가른다. 표지가 없으면 턴이 스스로 건 예약이다.
pub const RESERVED_KIND_SQL: &str = "select case when m.meta->'wake' ? 'loop' then 'objective_loop' \
             when m.meta->'wake' ? 'quotaWait' then 'quota_wait' \
             when m.meta ? 'switchTrial' then 'switch_trial' \
             else 'scheduled' end \
       from message m where m.id = $1::uuid";

/// 사람 글 `$1`(글쓴이 `$2`)이 낸 깨움 가운데 `$which` 에 맞는 것마다 새 뿌리 일을 세우고 그 깨움에 적는 문장. 부르는 쪽의 말만 믿지 않고
/// 글 행을 다시 본다: 글쓴이가 살아 있는 사람 계정이고, 보통 글이며, 자동화·그림 누름이 아니다.
macro_rules! roots {
    ($which:literal) => {
        concat!(
            "with called as materialized (\
       select w.id as wake_id, w.account_id as agent, m.id as message, m.channel_id as channel, \
              coalesce(m.thread_root_id, m.id) as thread, m.author_id as author \
         from message m \
         join account h on h.id = m.author_id and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
         join wake w on w.message_id = m.id \
        where m.id = $1::uuid and m.author_id = $2::uuid and m.kind = 'user' and m.deleted_at is null \
          and not coalesce(m.meta ?| array['automation', 'uiAction', 'uiCheck'], false) \
          and ",
            $which,
            " and w.auth_work_id is null and w.state <> 'canceled'), \
     fresh as materialized (\
       select gen_random_uuid() as id, d.* \
         from (select distinct agent, message, channel, thread, author from called) d), \
     made as (\
       insert into auth_work (id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, \
                              assignee_account_id, assignee_owner_id) \
       select f.id, f.id, f.author, f.message, f.channel, f.thread, f.agent, \
              (select g.owner_account_id from agent_config g where g.account_id = f.agent) \
         from fresh f \
       returning id, assignee_account_id) \
     update wake w set auth_work_id = made.id \
       from called c join made on made.assignee_account_id = c.agent \
      where w.id = c.wake_id"
        )
    };
}

/// 새 글 — 출처가 사람 글(`human_post`·`human_reply`)인 깨움만. 고친 글·위임으로 바뀐 깨움은 고르지 않는다.
pub const OPEN_ROOTS_SQL: &str = roots!("w.origin in ('human_post', 'human_reply')");

/// 고친 글 — 그 고침으로 새로 깬 계정들 `$3`(쉼표로 이은 id)의 깨움만. 앞선 고침이 남긴 빈 깨움은 채우지 않고, 이 글로 이미 뿌리를 가진
/// 에이전트는 뺀다(한 글이 한 에이전트에게 세우는 뿌리는 하나다, 281).
pub const OPEN_EDIT_ROOTS_SQL: &str = roots!(
    "w.origin = 'message_edit' and w.account_id = any(string_to_array($3, ',')::uuid[]) \
          and not exists (select 1 from auth_work k where k.source_message_id = m.id \
                and k.assignee_account_id = w.account_id and k.parent_id is null)"
);

/// 카드 `$1` 을 세운 턴의 일 `$2` 를 적는다. 카드가 아니면(물음 meta 가 없으면) 적지 않는다.
pub const NOTE_CARD_SQL: &str = "insert into auth_work_card (message_id, auth_work_id) \
     select m.id, $2::uuid from message m where m.id = $1::uuid and jsonb_typeof(m.meta->'ask') = 'object' \
     on conflict (message_id) do nothing";

/// 카드 `$1` 의 답으로 카드를 세운 `$2` 가 깰 때 잇는 일 — 답한 `$3` 이 그 뿌리 일을 시킨, 살아 있는 사람일 때만.
pub const CARD_ANSWER_SQL: &str = "select k.id::text \
       from auth_work_card c \
       join message m on m.id = c.message_id and m.author_id = $2::uuid and m.deleted_at is null \
       join auth_work k on k.id = c.auth_work_id \
       join auth_work r on r.id = k.root_id and r.parent_id is null \
       join account h on h.id = r.requester_account_id and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
      where c.message_id = $1::uuid and r.requester_account_id = $3::uuid";

/// 카드 `$1` 을 세운 에이전트 `$2` 의 새 뿌리 일 — 시킨 사람은 답한 `$3`, 근거 글은 그 카드다. 다른 조건은 [`super::card_root`] 가 먼저 보고,
/// 여기서는 답한 사람이 지금 소유자인지와 원본에서 직접 답한 고치지 않은 카드인지만 다시 본다. 그 카드가 세운 뿌리가 이미 있으면 줄이 없다.
pub const OPEN_CARD_ROOT_SQL: &str = "insert into auth_work (id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, \
                            assignee_account_id, assignee_owner_id) \
     select x.id, x.id, h.id, m.id, m.channel_id, coalesce(m.thread_root_id, m.id), m.author_id, g.owner_account_id \
       from (select gen_random_uuid() as id) x cross join message m \
       join agent_config g on g.account_id = m.author_id \
       join account h on h.id = g.owner_account_id and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
      where m.id = $1::uuid and m.author_id = $2::uuid and h.id = $3::uuid and m.deleted_at is null and m.edited_at is null \
        and m.meta->'ask'->>'answeredBy' = h.id::text and m.meta->'ask'->>'answeredOn' = 'original' \
     on conflict do nothing returning id::text";

/// 위임 `$1` 이 담당 `$2` 에게 세우는 하위 일 — 부모 `$3` 은 위임을 건 턴의 일이다. 부모의 담당이 그 위임을 넘긴 에이전트이고 뿌리 행이
/// 있을 때만 한 줄. 뿌리·시킨 사람은 뿌리에서, 채널·스레드는 위임 글이 선 곳에서 온다.
pub const OPEN_CHILD_SQL: &str = "insert into auth_work (id, root_id, parent_id, requester_account_id, source_message_id, channel_id, \
                            thread_root_id, assignee_account_id, assignee_owner_id, delegation_id) \
     select gen_random_uuid(), r.id, p.id, r.requester_account_id, d.message_id, d.channel_id, d.thread_root_id, \
            i.delegate_account_id, \
            (select g.owner_account_id from agent_config g where g.account_id = i.delegate_account_id), d.id \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = $2::uuid \
       join auth_work p on p.id = $3::uuid and p.assignee_account_id = d.lead_account_id \
       join auth_work r on r.id = p.root_id and r.parent_id is null \
      where d.id = $1::uuid \
     returning id::text";

/// 끝난 위임들 `$2`(쉼표로 이은 id — 모아 깨우는 자기 조각이면 여럿)의 위임자 `$1` 이 돌아갈 일. 담당마다 **자기 글로** 닫았고
/// (`closed_by_message_id` 의 글쓴이 = 담당) 모든 줄의 부모가 같은 일일 때만.
/// 보고한 뒤 위임자가 닫은 몫(`closed`)도 담당의 글이 남아 있어 센다 — 보고 없이 닫힌 몫·멈춤·기한은 그 글이 없거나 결말이 달라 비운다.
pub const DONE_WORK_SQL: &str = "select case when count(*) > 0 and count(*) = count(k.parent_id) and count(distinct k.parent_id) = 1 \
             and count(distinct d.id) = cardinality(string_to_array($2, ',')) \
             and bool_and(coalesce(i.outcome in ('reported', 'done', 'failed', 'closed') and m.author_id = i.delegate_account_id, false)) \
            then min(k.parent_id::text) end \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id \
       left join message m on m.id = i.closed_by_message_id \
       left join auth_work k on k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id \
      where d.lead_account_id = $1::uuid and d.id = any(string_to_array($2, ',')::uuid[])";

/// 위임의 담당 항목 `i` 가 **담당 자신의 실패 글**로 닫혔나 — 멈춤을 알린 글(`failure.code` 가 `canceled`)과 지워진 글은 아니다.
/// 러너는 턴이 실패하면 이 글로 의무를 닫고도 같은 일을 다시 돌린다.
macro_rules! failed_by_delegate {
    () => {
        "(i.outcome = 'failed' and exists (select 1 from message f \
              where f.id = i.closed_by_message_id and f.author_id = i.delegate_account_id and f.deleted_at is null \
                and f.meta->'failure'->>'code' is distinct from 'canceled'))"
    };
}

/// 일 `$id` 에서 뿌리까지 든 담당 소유자들 — 하나라도 모르거나 뿌리에 닿지 못하면 null. 안에서 별칭 `c` 를 쓰므로 `$id` 에는 쓰지 못한다.
macro_rules! owners {
    ($id:literal) => {
        concat!(
            "(with recursive o as (\
               select c.id, c.parent_id, c.assignee_owner_id from auth_work c where c.id = ",
            $id,
            " union \
               select p.id, p.parent_id, p.assignee_owner_id from o join auth_work p on p.id = o.parent_id) \
             select case when bool_or(o.parent_id is null) and count(*) = count(o.assignee_owner_id) \
                    then string_agg(distinct o.assignee_owner_id::text, ',') end from o)"
        )
    };
}

pub(super) use owners;

/// 글 `$m` 을 쓴 턴의 일이 `$k` 인가 — 글에 적힌 원인 글(`cause_message_id`, 오퍼레이터를 거친 글을 넣을 때만 적힌다)로 글쓴이가 받은
/// 임대가 있고, 다시 받은 것까지 **모두** 그 일일 때만 참이다. 하나라도 모르거나 다르면 거짓이고, null 은 내지 않는다.
macro_rules! written_in {
    ($m:literal, $k:literal) => {
        concat!(
            "(select count(*) > 0 and count(*) = count(*) filter (where wl.auth_work_id = ",
            $k,
            ".id) from secret_turn_lease wl where wl.agent_id = ",
            $m,
            ".author_id and wl.cause_message_id = ",
            $m,
            ".cause_message_id)"
        )
    };
}

/// 담당 `$3` 의 소식 글 `$4` 가 위임 `$2` 에 실려 위임자 `$1` 을 깨울 때 돌아갈 일. 글쓴이가 그 담당이고 그 위임의 스레드에 선 글일 때만.
/// 그 의무가 열려 있거나 보고된 채이거나 담당의 실패 글로 닫혔을 때만 — 멈췄거나 넘긴 쪽이 닫은 뒤의 소식은 비운다.
/// 실패로 닫힌 것이면 `<돌아갈 일>:<담당의 일>:<스레드>` 로 답한다 — 부르는 쪽이 [`resumable`] 로 더 본다. 보고된 것이면
/// `<돌아갈 일>:reported` 로 답한다 — 부르는 쪽이 [`pair_stopped`] 로 더 본다. 멈춤을 알리는 소식 글은 비운다.
/// 소식은 (스레드, 담당)으로 실려 한 글이 여러 위임에 걸릴 수 있다 — 살아 있는 다른 위임의 일이 다르거나 비었으면 비운다. 실패로 닫힌
/// 위임이면 결말과 상관없이 다른 위임도 본다: 시킨 사람이나 소유자들이 다르거나 모르는 일이 있으면 비운다. 다른 실패한 위임에 일이 없으면,
/// 이 소식을 쓴 턴의 일이 이 위임의 담당 일일 때만([`written_in!`]) 잇는다.
pub const NEWS_WORK_SQL: &str = concat!(
    "select case when i.outcome = 'failed' then k.parent_id::text || ':' || k.id::text || ':' || d.thread_root_id::text \
            when i.outcome = 'reported' then k.parent_id::text || ':reported' \
            else k.parent_id::text end \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = $3::uuid \
       join auth_work k on k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id \
       join message m on m.id = $4::uuid and m.author_id = i.delegate_account_id and m.deleted_at is null \
        and coalesce(m.thread_root_id, m.id) = d.thread_root_id \
      where d.id = $2::uuid and d.lead_account_id = $1::uuid \
        and (i.outcome is null or i.outcome = 'reported' \
          or (m.meta->'failure'->>'code' is distinct from 'canceled' and ",
    failed_by_delegate!(),
    ")) \
        and not exists (select 1 from team_delegation o \
              join team_delegation_item oi on oi.delegation_id = o.id and oi.delegate_account_id = i.delegate_account_id \
              left join auth_work ok on ok.delegation_id = o.id and ok.assignee_account_id = oi.delegate_account_id \
             where o.lead_account_id = d.lead_account_id and o.thread_root_id = d.thread_root_id and o.id <> d.id \
               and (((oi.outcome is null or oi.outcome = 'reported') and ok.parent_id is distinct from k.parent_id) \
                 or (i.outcome = 'failed' and (ok.id is not null or (oi.outcome = 'failed' and not ",
    written_in!("m", "k"),
    ")) \
                   and (ok.requester_account_id = k.requester_account_id and ",
    owners!("ok.id"),
    " = ",
    owners!("k.id"),
    ") is not true)))"
);

/// 담당 일 `k`(그 위임의 담당 항목 `i`)를 이어받은 일들 — 넘긴 쪽·담당·스레드가 같고, 시킨 사람과 소유자들이 같은 것. 새 위임이 `report` 인지
/// `reply` 인지는 가리지 않는다. 둘 가운데 하나다:
///
/// - 새 위임으로 대체됐다: 대체와 같은 트랜잭션에서 섰다(`created_at` = `closed_at`).
/// - 위임자의 턴이 닫고 곧바로 같은 단계로 다시 맡겼고 그 사이 사람의 말이 없었다: 뜻은 DB 함수 `reissued_work`(322)에 있고, 모르면 비운다.
///   그 꼴로 닫힌 일만 묻는다 — 다른 일에는 null 을 넘겨 함수가 돌지 않는다(`strict`).
macro_rules! heirs {
    () => {
        concat!(
            "select nk.id from team_delegation d \
               join team_delegation nd on nd.lead_account_id = d.lead_account_id and nd.thread_root_id = d.thread_root_id \
                and nd.created_at = i.closed_at and nd.id <> d.id \
               join auth_work nk on nk.delegation_id = nd.id and nk.assignee_account_id = k.assignee_account_id \
              where d.id = k.delegation_id and i.outcome = 'closed' and i.closed_reason = 'superseded' \
                and i.closed_by_message_id is null and nk.requester_account_id = k.requester_account_id \
                and ",
            owners!("nk.id"),
            " = ",
            owners!("k.id"),
            " union all \
             select nk.id from auth_work nk \
              where nk.id = (select reissued_work(case when i.outcome = 'closed' and i.closed_reason = 'delegator_close' \
                                and i.closed_by_message_id is null and i.closed_lease_id is not null then k.id end)) \
                and nk.assignee_account_id = k.assignee_account_id and nk.requester_account_id = k.requester_account_id \
                and ",
            owners!("nk.id"),
            " = ",
            owners!("k.id")
        )
    };
}

/// 글 `$m`(별칭)을 쓴 턴의 일 — 글쓴이가 그 원인 글로 받은 임대가 다시 받은 것까지 **모두** 같은 일일 때만. 아니면 null.
macro_rules! written_work {
    ($m:literal) => {
        concat!(
            "(select case when count(*) = count(wl.auth_work_id) and count(distinct wl.auth_work_id) = 1 \
                     then min(wl.auth_work_id::text)::uuid end \
                from secret_turn_lease wl where wl.agent_id = ",
            $m,
            ".author_id and wl.cause_message_id = ",
            $m,
            ".cause_message_id)"
        )
    };
}

/// 담당 `$3` 의 소식 글 `$4` 를 어느 위임으로 판정하나 — 소식이 실린 위임 `$2` 가 아니라 글을 쓴 턴의 일([`written_work!`])로 정한다.
///
/// - `piece:<위임>:<담당의 일>`: 그 일이 위임자 `$1` 이 그 글의 스레드에서 이 담당에게 맡긴 것이다.
/// - `carried`: 쓴 턴을 모르거나, 다른 일이지만 시킨 사람과 소유자들이 `$2` 의 담당 일과 같다 — 실린 위임으로 판정한다.
/// - `other`: 그 밖의 일. 비운다.
pub const NEWS_PIECE_SQL: &str = concat!(
    "select case when t.id is null then 'carried' \
            when t.assignee_account_id = $3::uuid and exists (select 1 from team_delegation w \
                  where w.id = t.delegation_id and w.lead_account_id = $1::uuid \
                    and w.thread_root_id = coalesce(m.thread_root_id, m.id)) \
              then 'piece:' || t.delegation_id::text || ':' || t.id::text \
            when exists (select 1 from auth_work ck where ck.delegation_id = $2::uuid and ck.assignee_account_id = $3::uuid \
                  and ck.requester_account_id = t.requester_account_id and ",
    owners!("ck.id"),
    " = ",
    owners!("t.id"),
    ") then 'carried' else 'other' end \
       from message m left join auth_work t on t.id = ",
    written_work!("m"),
    " where m.id = $4::uuid and m.author_id = $3::uuid"
);

/// 담당 일 `$1` 의 위임 `$2` 가 소식 글 `$3` 의 스레드에서 아직 열려 있거나 보고된 채이면 그 부모 일.
pub const OPEN_PARENT_SQL: &str = "select k.parent_id::text from auth_work k \
       join team_delegation d on d.id = k.delegation_id \
       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = k.assignee_account_id \
       join message m on m.id = $3::uuid and m.author_id = k.assignee_account_id and m.deleted_at is null \
        and coalesce(m.thread_root_id, m.id) = d.thread_root_id \
      where k.id = $1::uuid and d.id = $2::uuid and (i.outcome is null or i.outcome = 'reported')";

/// 담당 일 `$1` 이 새 위임으로 대체됐을 때 끝까지 따라가 이어받은 것 — `<위임>:<담당의 일>`. 하나로 정해지지 않으면 비운다. 이어받은 일의
/// 조건은 [`heirs!`] 에 있고, 살아 있는지는 보지 않는다.
pub const LAST_HEIR_SQL: &str = concat!(
    "with recursive line as (\
       select k.id, 0 as step from auth_work k where k.id = $1::uuid \
       union \
       select h.id, 1 from line l join auth_work k on k.id = l.id \
         join team_delegation_item i on i.delegation_id = k.delegation_id and i.delegate_account_id = k.assignee_account_id \
         cross join lateral (",
    heirs!(),
    ") h) \
     select case when count(distinct k.id) = 1 then min(k.delegation_id::text || ':' || k.id::text) end \
       from line l join auth_work k on k.id = l.id \
       join team_delegation_item i on i.delegation_id = k.delegation_id and i.delegate_account_id = k.assignee_account_id \
      where l.step = 1 and i.closed_reason is distinct from 'superseded'"
);

/// 멈춤을 볼 일들 `need` 와 줄마다의 멈춤 `seen` — 첫 줄들(`$seed`)과 견줄 때(`pick.at`)는 부르는 문장이 정한다.
///
/// 멈춤: 멈춘 일 · 담당이 지금 꺼져 있거나 마지막으로 꺼져 있던 때(287)까지 생긴 일 · 위임이 `canceled`·`timeout` 으로 끝났거나 담당의 글
/// (`closed_by_message_id`) 없이 끝난 일. 살아 있음: 열린 위임과, 담당의 글로 끝난 `reported`·`done`·`failed`·`closed`. 모름: 담당 계정이나
/// 위임 줄이 없거나 모르는 결말이다. 줄마다 **자기 멈춤만** 본다(위쪽 일은 제 줄에서 센다).
///
/// 새 위임이 이어받은 것(`heirs!`)은 이어받은 일이 살아 있으면 멈춤이 아니다: 이어받은 일과 그 위쪽(`strict`)은 언제 멈췄든 멈춤으로 세고, 또 대체됐으면
/// 끝까지 따라간다. 대체됐어도 턴이 멈췄거나 담당이 꺼졌던 일은 멈춤이다.
///
/// 행이 없는 일은 `seen` 에서 빠진다 — 그것까지 「모름」으로 볼 문장은 `need` 와 줄 수를 견준다(`state!`).
macro_rules! need_seen {
    ($seed:literal) => {
        concat!(
            "need as (",
            $seed,
            " union \
               select x.id, true from need n join auth_work k on k.id = n.id cross join pick \
                 left join team_delegation_item i on i.delegation_id = k.delegation_id and i.delegate_account_id = k.assignee_account_id \
                 cross join lateral (\
                   select k.parent_id as id where n.strict and k.parent_id is not null \
                   union all \
                   select h.id from (",
            heirs!(),
            ") h where n.strict or i.closed_at >= pick.at) x), \
             seen as (\
               select k.id, n.strict, pick.at, k.canceled_at, a.disabled_at, i.closed_at, \
                      case when k.created_at <= a.last_off_at then a.last_off_at end as off_at, \
                      a.id is not null and (k.delegation_id is null or (i.delegation_id is not null and (i.outcome is null \
                        or i.outcome in ('canceled', 'timeout', 'reported', 'done', 'failed', 'closed')))) as known, \
                      coalesce(i.outcome in ('canceled', 'timeout') \
                        or (i.outcome is not null and i.closed_by_message_id is null), false) as ended, \
                      exists (",
            heirs!(),
            ") as replaced \
                 from need n join auth_work k on k.id = n.id cross join pick \
                 left join account a on a.id = k.assignee_account_id \
                 left join team_delegation_item i on i.delegation_id = k.delegation_id and i.delegate_account_id = k.assignee_account_id) "
        )
    };
}

/// `seen` 의 줄 `s` 가 `at` 뒤에 멈췄나.
macro_rules! stopped {
    () => {
        "((s.canceled_at is not null and (s.strict or s.canceled_at >= s.at)) \
           or (s.disabled_at is not null and (s.strict or s.disabled_at >= s.at)) \
           or (s.off_at is not null and (s.strict or s.off_at >= s.at)) \
           or (s.ended and (s.strict or coalesce(s.closed_at, 'infinity') >= s.at) \
               and not (s.replaced and s.canceled_at is null and s.disabled_at is null and s.off_at is null)))"
    };
}

/// 일 `$1` 의 멈춤 — [`CANCELED_SQL`] 의 뜻이고, 다른 문장은 괄호로 감싸 `= 'false'` 일 때만 살아 있다고 본다.
macro_rules! state {
    () => {
        concat!(
            "with recursive pick as materialized (select '-infinity'::timestamptz as at), ",
            need_seen!("select k.id, true as strict from auth_work k where k.id = $1::uuid"),
            "select case when bool_or(",
            stopped!(),
            ") then 'true' \
               when count(*) > 0 and count(*) = (select count(*) from need) and bool_and(s.known) then 'false' end \
               from seen s"
        )
    };
}

/// 일 `$1`(담당 `$2`)에서 뿌리까지의 사슬 `up` — `here` 는 그 담당이 건 위임이 스레드 `$4` 의 것인가, `via` 는 그 위임이다.
macro_rules! up {
    () => {
        "with recursive up as (\
           select k.id, k.parent_id, k.delegation_id, k.assignee_account_id, false as here, null::uuid as via \
             from auth_work k where k.id = $1::uuid and k.assignee_account_id = $2::uuid \
           union \
           select p.id, p.parent_id, p.delegation_id, p.assignee_account_id, \
                  coalesce(d.lead_account_id = p.assignee_account_id and d.thread_root_id = $4::uuid, false), d.id \
             from up \
             join auth_work p on p.id = up.parent_id \
             left join team_delegation d on d.id = up.delegation_id) "
    };
}

/// 일 `$1`(담당 `$2`)의 사슬 위쪽에서 `$3` 이 담당인 일 — 뿌리까지 보아 **하나뿐**이고, `$1` 이 살아 있음이 확실하며([`CANCELED_SQL`] —
/// 위쪽 일도 거기서 본다), `$3` 이 건 위임이 스레드 `$4` 의 것일 때만.
pub const ABOVE_WORK_SQL: &str = concat!(
    up!(),
    "select case when count(*) = 1 and bool_and(up.here) and (",
    state!(),
    ") = 'false' then min(up.id::text) end \
       from up where up.assignee_account_id = $3::uuid and up.id <> $1::uuid"
);

/// [`ABOVE_WORK_SQL`] 과 같은 조건을 세 갈래로 답한다 — `$3` 이 사슬 위쪽에 없으면 `none`, 있는데 조건에 맞지 않으면 `blocked`, 맞으면
/// `<그 일>:<그가 건 위임>`. 일 `$1` 이 `$2` 의 것이 아니면 null.
pub const ABOVE_CALL_SQL: &str = concat!(
    up!(),
    "select case when not exists (select 1 from up) then null \
                 when count(*) = 0 then 'none' \
                 when count(*) = 1 and bool_and(up.here) and (",
    state!(),
    ") = 'false' then min(up.id::text || ':' || up.via::text) \
                 else 'blocked' end \
       from up where up.assignee_account_id = $3::uuid and up.id <> $1::uuid"
);

/// `$1` 이 스레드 `$3` 에서 담당 `$2` 에게 `report` 로 맡겨 아직 열려 있는 위임마다 한 줄, 새것부터 — `<담당의 일>:<위임>`, 일이 적혀 있지
/// 않으면 null. `$4` 가 비어 있지 않으면 그 계획 단계에 걸린 것만.
pub const OPEN_PIECES_SQL: &str = "select k.id::text || ':' || d.id::text \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = $2::uuid \
       left join auth_work k on k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id \
      where d.lead_account_id = $1::uuid and d.thread_root_id = $3::uuid and i.outcome is null and d.close_on = 'report' \
        and ($4::text = '' or d.plan_step_id = $4::text) \
      order by d.created_at desc, d.id desc";

/// 스레드 `$3` 에서 두 에이전트 `$1`·`$2` 가 서로 맡긴 위임 가운데 **가장 최근 것**이 `$1` 이 `$2` 에게 `report` 로 맡긴 것이고 담당의 실패
/// 글로 닫혔으면 `<담당의 일>:<위임>`. 둘 사이에 열린 위임이 하나라도 있거나 일이 적혀 있지 않으면 비운다.
pub const FAILED_PIECE_SQL: &str = concat!(
    "with between_two as materialized (\
       select d.id, d.created_at, d.lead_account_id, d.close_on, \
              i.delegate_account_id, i.outcome, i.closed_by_message_id \
         from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
        where d.thread_root_id = $3::uuid and $1::uuid <> $2::uuid \
          and ((d.lead_account_id = $1::uuid and i.delegate_account_id = $2::uuid) \
            or (d.lead_account_id = $2::uuid and i.delegate_account_id = $1::uuid))) \
     select k.id::text || ':' || i.id::text \
       from (select * from between_two b order by b.created_at desc, b.id desc limit 1) i \
       join auth_work k on k.delegation_id = i.id and k.assignee_account_id = i.delegate_account_id \
      where i.lead_account_id = $1::uuid and i.close_on = 'report' \
        and not exists (select 1 from between_two b where b.outcome is null) and ",
    failed_by_delegate!()
);

/// 위임 `$1` 을 건 뒤 그 스레드에서 담당 `$2` 나 넘긴 쪽의 턴을 멈춘 감사 줄이 있나 — 일과 위임에 적힌 취소에 더해 본다.
/// 누가 멈췄는지는 가리지 않고, 채널·스레드가 안 적힌 줄도 센다. 위임이 없으면 줄이 없다(모름).
pub const PAIR_STOPPED_SQL: &str = "select (exists (select 1 from audit_log a \
              where a.action = 'agent.turn.canceled' and a.target in ($2, d.lead_account_id::text) and a.at >= d.created_at \
                and coalesce(a.detail->>'channelId', d.channel_id::text) = d.channel_id::text \
                and coalesce(a.detail->>'threadRootId', d.thread_root_id::text) = d.thread_root_id::text))::text \
       from team_delegation d where d.id = $1::uuid";

/// 서버가 위임 글 `$2` 로 위임자 `$1` 을 재촉할 때(움직임 없음 등) 돌아갈 일 — 그 글이 세운 담당 줄이 모두 같은 일을 가리킬 때만.
pub const NOTICE_WORK_SQL: &str = "select case when count(*) = count(k.parent_id) and count(distinct k.parent_id) = 1 \
            then min(k.parent_id::text) end \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id \
       left join auth_work k on k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id \
      where d.lead_account_id = $1::uuid and d.message_id = $2::uuid";

/// 위임 글 `$2` 의 소식으로 위임자 `$1` 을 깨워도 되나 — 담당마다 아직 열려 있거나 **담당 자신의 글**로 닫혔고(멈춤을 알린 글은 아니다),
/// 위임을 건 뒤 담당의 턴이나(작업 스레드) 위임자의 턴을(작업 스레드와 처음 요청한 스레드) 멈춘 감사 줄이 없을 때만 `true`. 누가
/// 멈췄는지는 가리지 않고, 채널·스레드가 안 적힌 줄도 센다. 위임이 없으면 거짓이다.
pub const NEWS_WAKE_OK_SQL: &str = "select (count(*) > 0 and bool_and( \
            (i.outcome is null or (i.outcome in ('reported', 'done', 'failed', 'closed') and exists (select 1 from message m \
                 where m.id = i.closed_by_message_id and m.author_id = i.delegate_account_id \
                   and m.meta->'failure'->>'code' is distinct from 'canceled'))) \
            and not exists (select 1 from audit_log a \
                 where a.action = 'agent.turn.canceled' and a.at >= d.created_at \
                   and ((a.target in (i.delegate_account_id::text, d.lead_account_id::text) \
                         and coalesce(a.detail->>'channelId', d.channel_id::text) = d.channel_id::text \
                         and coalesce(a.detail->>'threadRootId', d.thread_root_id::text) = d.thread_root_id::text) \
                     or (a.target = d.lead_account_id::text \
                         and coalesce(a.detail->>'channelId', d.origin_channel_id::text) = d.origin_channel_id::text \
                         and coalesce(a.detail->>'threadRootId', d.origin_root_id::text) = d.origin_root_id::text)))))::text \
       from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
      where d.lead_account_id = $1::uuid and d.message_id = $2::uuid";

/// 일 `$1` 의 갈래 — 시킨 사람과, 그 일에서 뿌리까지 든 담당 소유자들(만들 때의 값, 모르면 `?`). 뿌리까지 닿지 못하면 비운다.
/// 시킨 사람이 같아도 다른 소유자가 낀 사슬은 다른 갈래다 — 한 줄에 얹으면 낀 소유자가 사라진다.
pub const LANE_SQL: &str = "with recursive up as (\
       select k.id, k.parent_id, k.requester_account_id, k.assignee_owner_id from auth_work k where k.id = $1::uuid \
       union \
       select p.id, p.parent_id, p.requester_account_id, p.assignee_owner_id from up join auth_work p on p.id = up.parent_id) \
     select case when bool_or(up.parent_id is null) \
            then max(case when up.id = $1::uuid then up.requester_account_id::text end) || ':' \
                 || string_agg(distinct coalesce(up.assignee_owner_id::text, '?'), ',') end \
       from up";

/// 임대 `$1`(에이전트 `$2` 의 것)의 일. `$3` 이 참이면 살아 있는 임대만.
pub const LEASE_ID_WORK_SQL: &str = "select l.auth_work_id::text from secret_turn_lease l \
      where l.id = $1::uuid and l.agent_id = $2::uuid \
        and (not $3::bool or (l.ended_at is null and l.expires_at > now()))";

/// 구독 (감시 `$1`, 에이전트 `$2`, 스레드 `$3`)에 갈래 `$4` 의 일 `$5` 를 적는다(빈 글자 = 모름). 있던 구독(`$6` 거짓)인데 적힌 갈래가
/// 없으면 앞에 건 턴의 몫으로 「모름」 줄도 남긴다.
pub const ARM_WATCH_SQL: &str = "insert into pr_watch_work (watch_id, account_id, thread_root_id, lane, auth_work_id) \
     select $1::uuid, $2::uuid, $3::uuid, $4::text, nullif($5, '')::uuid \
     union all \
     select $1::uuid, $2::uuid, $3::uuid, '', null \
      where not $6::bool and $4::text <> '' and not exists (select 1 from pr_watch_work p \
              where p.watch_id = $1::uuid and p.account_id = $2::uuid and p.thread_root_id = $3::uuid) \
     on conflict (watch_id, account_id, thread_root_id, lane) \
        do update set auth_work_id = excluded.auth_work_id, armed_at = now()";

/// 구독 (감시 `$1`, 에이전트 `$2`, 스레드 `$3`)의 갈래마다 하나 — 그 일(모름이면 null).
pub const WATCH_WORKS_SQL: &str = "select p.auth_work_id::text from pr_watch_work p \
      where p.watch_id = $1::uuid and p.account_id = $2::uuid and p.thread_root_id = $3::uuid \
      order by p.armed_at, p.lane";

/// 구독 (감시 `$1`, 에이전트 `$2`, 스레드 `$3`)을 지우지 못하게 잠근다 — 다시 거는 것은 막지 않는다.
pub const HOLD_WATCH_SQL: &str = "select 1 from pr_watch_subscriber s \
      where s.watch_id = $1::uuid and s.account_id = $2::uuid and s.thread_root_id = $3::uuid for key share";

/// 그 구독에 일 `$4` 의 몫이 아직 있나 — 있으면 지금 적힌 일(같은 갈래 `$5` 가 다시 걸었으면 그 일).
pub const WATCH_SHARE_SQL: &str = "select p.auth_work_id::text from pr_watch_work p \
      where p.watch_id = $1::uuid and p.account_id = $2::uuid and p.thread_root_id = $3::uuid \
        and p.auth_work_id is not null and (p.auth_work_id = $4::uuid or p.lane = $5) \
      order by (p.auth_work_id = $4::uuid) desc limit 1";

/// 감시를 건 일 `$1`(담당 `$2`)이 `$3` 이 스레드 `$4` 에서 넘긴 것이면 그 위임자의 일, 아니면 `other`. 그 일을 못 찾으면 줄이 없다.
pub const WATCH_LEAD_SQL: &str = "select case when d.id is null then 'other' else k.parent_id::text end from auth_work k \
       left join team_delegation d on d.id = k.delegation_id and d.lead_account_id = $3::uuid and d.thread_root_id = $4::uuid \
      where k.id = $1::uuid and k.assignee_account_id = $2::uuid";

/// 위임자들 `$1`(쉼표로 이은 id)이 스레드 `$2` 에서 담당 `$3` 에게 넘겨 아직 열려 있거나 보고된 위임을 만든 순서로 잠근다. 멈춤의 정리가 그
/// 위임을 닫는 순서([`super::turn_settle`])와 같아야 서로 물지 않는다.
pub const HOLD_CALLS_SQL: &str = "select d.id::text from team_delegation d \
      where d.lead_account_id = any(string_to_array($1, ',')::uuid[]) and d.thread_root_id = $2::uuid \
        and exists (select 1 from team_delegation_item i where i.delegation_id = d.id and i.delegate_account_id = $3::uuid \
                       and (i.outcome is null or i.outcome = 'reported')) \
      order by d.created_at, d.id for share of d";

/// 감시를 건 일들 `$3`(쉼표로 이은 id) 가운데 위임자들 `$1` 이 스레드 `$2` 에서 넘긴 것의 **위쪽 일을 뿌리까지** 잠근다 — 뿌리부터 아래로.
/// 위쪽 어느 일을 멈춰도 취소를 적는 문장이 이 잠금을 기다린다.
pub const HOLD_ABOVE_SQL: &str = "with recursive up as (\
        select k.id as leaf, k.parent_id as id, 1 as n from auth_work k \
          join team_delegation d on d.id = k.delegation_id and d.thread_root_id = $2::uuid \
           and d.lead_account_id = any(string_to_array($1, ',')::uuid[]) \
         where k.id = any(string_to_array($3, ',')::uuid[]) and k.parent_id is not null \
        union all \
        select up.leaf, p.parent_id, up.n + 1 from up join auth_work p on p.id = up.id where p.parent_id is not null), \
      far as (select x.id, min(x.total - x.n) as depth \
                from (select id, n, max(n) over (partition by leaf) as total from up) x group by x.id) \
      select k.id::text from auth_work k join far on far.id = k.id order by far.depth, k.id for share of k";

/// 사용 한도로 멈춘 턴(에이전트 `$1`, 원인 글 `$2`, 스레드 `$3`)의 일. 러너는 턴이 끝난 뒤에 실패를 알리기도 해서 끝난 지 10분까지 본다.
/// 그 원인 글로 받은 가장 새 임대만 본다 — 같은 에이전트의 다른 턴은 보지 않는다. 원인 글은 오퍼레이터를 거친 값만 넘겨야 한다.
pub const STOPPED_WORK_SQL: &str = "select x.work::text \
       from (select l.auth_work_id as work, l.ended_at, l.expires_at from secret_turn_lease l \
              where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.thread_root_id = $3::uuid \
              order by l.created_at desc limit 1) x \
      where least(coalesce(x.ended_at, x.expires_at), x.expires_at) > now() - interval '10 minutes'";

/// 실패한 턴(에이전트 `$1`, 원인 글 `$2`, 스레드 `$3`)의 일과 그 위임 — `<일>:<위임>`. 그 원인 글로 받은 임대가 다시 받은 것까지 **모두** 그
/// 스레드의 같은 일이고, 그 일의 담당이 `$1`, 그 위임의 스레드가 `$3` 이며, 가장 새 임대가 살아 있거나 끝난 지 10분 안일 때만이다.
pub const FAILED_TURN_SQL: &str = "select k.id::text || ':' || k.delegation_id::text \
       from (select min(l.auth_work_id::text)::uuid as work, \
                    count(*) = count(l.auth_work_id) and count(distinct l.auth_work_id) = 1 \
                      and bool_and(l.thread_root_id is not distinct from $3::uuid) as one, \
                    (array_agg(least(coalesce(l.ended_at, l.expires_at), l.expires_at) \
                       order by l.created_at desc, l.id desc))[1] as until \
               from secret_turn_lease l where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid) x \
       join auth_work k on k.id = x.work and k.assignee_account_id = $1::uuid \
       join team_delegation d on d.id = k.delegation_id and d.thread_root_id = $3::uuid \
      where x.one and x.until > now() - interval '10 minutes'";

/// 에이전트 `$1` 이 스레드 `$2` 에 걸어 둔 한도 대기 예약마다 하나 — 그 일(모름이면 null).
pub const WAITING_WORKS_SQL: &str = "select k.auth_work_id::text from agent_wake k join message m on m.id = k.message_id \
      where k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
        and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait'";

/// 에이전트 `$1` 이 스레드 `$2` 에 걸어 둔 한도 대기 예약 가운데 일이 `$3` 인 것의 일을 비운다 — 예약은 그대로 울린다.
pub const CLEAR_WAIT_SQL: &str = "update agent_wake k set auth_work_id = null from message m \
      where m.id = k.message_id and k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
        and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait' and k.auth_work_id = $3::uuid";

/// 에이전트 `$1` 의 목적이 가리키는 일 — 넘겨받은 일이면 그 위임 `$3` 의 하위 일, 아니면 목적 글 `$2` 가 세운 뿌리(빈 글자 = 없음).
pub const GOAL_WORK_SQL: &str = "select k.id::text from auth_work k \
      where k.assignee_account_id = $1::uuid \
        and case when $3::text <> '' then k.delegation_id = nullif($3, '')::uuid \
                 else k.parent_id is null and k.source_message_id = nullif($2, '')::uuid end";

/// 일 `$1` 의 묶음 — 시킨 사람, 뿌리 일의 스레드, 뿌리까지 든 담당 소유자들. 갈래([`LANE_SQL`])와 달리 처음 시킨 스레드를 넣고, 소유자를
/// 하나라도 모르면 비운다. 갈래는 감시 표에 적히는 값이라 거기에 더하지 않는다.
pub const BUNDLE_SQL: &str = concat!(
    "select k.requester_account_id::text || ':' || r.thread_root_id::text || ':' || ",
    owners!("k.id"),
    " from auth_work k join auth_work r on r.id = k.root_id and r.parent_id is null where k.id = $1::uuid"
);

/// 스레드 `$2` 에서 에이전트 `$1` 을 깨운 글이나 카드 답에 사람 `$who` 가 아닌 사람의 것이 있거나, 다른 사람이 시킨 일로 깬 적이 있나. 일을
/// 남기지 않는 글(고친 글·예약 글 등)도 세도록 취소된 깨움까지 본다. 에이전트 이름으로 나간 자동화 글은 그 자동화의 주인이 쓴 것으로 센다.
macro_rules! others_woke {
    ($who:literal) => {
        concat!(
            "exists (select 1 from message t \
              join wake w on w.message_id = t.id and w.account_id = $1::uuid \
              left join account a on a.id = t.author_id \
              left join account b on b.id::text = t.meta->'ask'->>'answeredBy' \
              left join auth_work k on k.id = w.auth_work_id \
             where (t.id = $2::uuid or t.thread_root_id = $2::uuid) \
               and ((a.kind is distinct from 'agent' and t.author_id <> ",
            $who,
            ") \
                 or (a.kind = 'agent' and t.meta ? 'automation' and t.meta->'automation'->>'ownerId' is distinct from (",
            $who,
            ")::text) \
                 or (b.kind is distinct from 'agent' and t.meta->'ask'->>'answeredBy' <> (",
            $who,
            ")::text) \
                 or (w.auth_work_id is not null and k.requester_account_id is distinct from ",
            $who,
            ")))"
        )
    };
}
pub(super) use others_woke;

/// 스레드 `$2` 에서 사람이 에이전트 `$1` 에게 시킨 뿌리 일 가운데 가장 최근 것 — 그 일들을 모두 한 사람이 시켰고 담당 소유자도 하나이며, 목적
/// 글 `$3` 도 그 사람이 썼을 때만. 그 스레드에서 이 에이전트를 깨운 글이나 카드 답에 다른 사람의 것이 있거나, 다른 사람이 시킨 일로 깬 적이
/// 있으면 비운다([`others_woke!`]).
pub const SWEPT_WORK_SQL: &str = concat!(
    "with mine as materialized (\
       select k.id, k.requester_account_id as who, k.assignee_owner_id as owner, k.created_at from auth_work k \
        where k.thread_root_id = $2::uuid and k.assignee_account_id = $1::uuid and k.parent_id is null), \
     pick as (select m.id, m.who from mine m order by m.created_at desc, m.id desc limit 1) \
     select p.id::text from pick p \
       join message g on g.id = $3::uuid and g.author_id = p.who \
      where (select count(distinct m.who) = 1 and count(distinct m.owner) = 1 and count(*) = count(m.owner) from mine m) \
        and not ",
    others_woke!("p.who")
);

/// 에이전트 `$1` 이 스레드 `$2` 에 직접 쓴 목적 글 `$3` 을 쓴 턴의 일([`written_work!`]) — 지워지지 않은 보통 글이고, 그 스레드에서 이
/// 에이전트를 그 일을 시킨 사람이 아닌 사람이 깨운 적이 없을 때만([`others_woke!`]).
pub const OWN_GOAL_WORK_SQL: &str = concat!(
    "select gk.id::text from message g join auth_work gk on gk.id = ",
    written_work!("g"),
    " where g.id = $3::uuid and g.author_id = $1::uuid and g.kind = 'user' and g.deleted_at is null \
        and coalesce(g.thread_root_id, g.id) = $2::uuid and not ",
    others_woke!("gk.requester_account_id")
);

/// 사람(또는 사람의 멈춤을 전한 서버)이 턴을 멈춘 감사 줄 `a` 인가 — 일을 넘긴 에이전트의 `turn.cancel` 과 사람이 연 터미널
/// (`interactive`)은 아니다. 세션 종류를 모르는 줄은 센다.
macro_rules! person_stop {
    () => {
        "a.action = 'agent.turn.canceled' and a.detail->>'via' is distinct from 'delegator' \
           and a.detail->>'mode' is distinct from 'interactive'"
    };
}

pub(super) use person_stop;

/// `seen` 의 줄 `s` 가 **담당이 스스로 거둔 하위 일**이고, 그 뒤에 같은 사람이 이어 가라고 답했나 — 그러면 멈춤으로 세지 않는다.
///
/// - 거둔 일: 일 `$2` 의 담당이 `turn.cancel` 로 멈춘 하위 일이고, 위임도 그 멈춤으로(`canceled`) 끝났거나 끝나지 않았다. 그 담당의 턴을 사람이
///   멈춘 기록이 있거나 담당이 꺼진 적이 있으면 아니다.
/// - 답: 스레드 `$1` 에 그 담당이 세운 카드에, 일 `$2` 를 시킨 사람이 거둔 뒤에 직접 답했다. 권한·머지·멈춤·막힘 카드와 거울, 일괄로 답한 것은
///   아니다.
macro_rules! taken_back {
    () => {
        concat!(
            "(not s.strict and s.disabled_at is null and s.off_at is null and exists (\
               select 1 from auth_work b \
                 join auth_work p on p.id = $2::uuid and p.assignee_account_id = b.canceled_by_account_id \
                 join team_delegation_item bi on bi.delegation_id = b.delegation_id and bi.delegate_account_id = b.assignee_account_id \
                where b.id = s.id and b.canceled_via = 'delegator_stop' \
                  and (bi.outcome = 'canceled' or not s.ended) \
                  and not exists (select 1 from audit_log a where ",
            person_stop!(),
            " and a.target = b.assignee_account_id::text and a.at >= b.created_at \
                          and coalesce(a.detail->>'threadRootId', b.thread_root_id::text) = b.thread_root_id::text) \
                  and exists (select 1 from message c \
                        where c.thread_root_id = $1::uuid and c.author_id = p.assignee_account_id and c.deleted_at is null \
                          and c.meta->>'kind' = 'ask' and c.meta->'ask'->>'answeredBy' = p.requester_account_id::text \
                          and c.meta->'ask'->>'answeredVia' is null and c.meta->'ask'->>'mirrorOf' is null \
                          and not (c.meta ?| array['permissionRequest', 'permissionMirror', 'mergeDenial', 'loopStall', 'stuckCard', 'deviceWaitCard']) \
                          and not exists (select 1 from permission_request q where q.card_message_id = c.id) \
                          and (c.meta->'ask'->>'answeredAt')::timestamptz \
                              > greatest(b.canceled_at, coalesce(bi.closed_at, b.canceled_at)))))"
        )
    };
}

/// 일 `$2` 가 선 뒤에 스레드 `$1` 에서 사람이 턴을 멈춘 감사 줄이 있나 — 일에 적힌 취소에 더해 본다. 채널·스레드가
/// 안 적힌 줄도 센다. 일이 없으면 줄이 없다(모름).
pub const PERSON_STOPPED_SQL: &str = concat!(
    "select (exists (select 1 from audit_log a where ",
    person_stop!(),
    " and a.at >= k.created_at \
         and coalesce(a.detail->>'channelId', k.channel_id::text) = k.channel_id::text \
         and coalesce(a.detail->>'threadRootId', $1) = $1))::text \
       from auth_work k where k.id = $2::uuid"
);

/// 일 `$3` 이 선 뒤에 턴을 멈춘 감사 줄이 있나 — 스레드 `$2` 에서는 에이전트 `$1` 의 멈춤과 사람이 멈춘 누구의 턴이든, 그 일을 처음 시킨
/// 스레드에서는 `$1` 의 멈춤만. 채널은 가리지 않고 스레드가 안 적힌 줄도 센다. 답은 `<멈췄나>:<처음 시킨 스레드>` 이고, 일이 없으면 줄이 없다.
pub const OWN_GOAL_STOPPED_SQL: &str = concat!(
    "select (exists (select 1 from audit_log a where a.action = 'agent.turn.canceled' and a.at >= gk.created_at \
         and ((a.target = $1 and coalesce(a.detail->>'threadRootId', $2) in ($2, r.thread_root_id::text)) \
           or (coalesce(a.detail->>'threadRootId', $2) = $2 and ",
    person_stop!(),
    "))))::text || ':' || r.thread_root_id::text \
       from auth_work gk join auth_work r on r.id = gk.root_id and r.parent_id is null where gk.id = $3::uuid"
);

/// 스레드 `$1` 에서 시킨 일과 거기서 뻗어 나간 일(다른 스레드의 것도) 가운데 일 `$2` 가 선 뒤에 멈춘 것이 있나 — 있으면 `true`, 모르는 것이
/// 있으면 null, 모두 확인됐을 때만 `false`. 멈춤의 뜻은 `need_seen!` 에 있고, 담당이 스스로 거둔 것은 `taken_back!` 이면 세지 않는다.
///
/// 그 일들의 담당을 그 일의 스레드에서 사람이 멈춘 감사 줄(`stops`)도 멈춤이다 — 일 `$2` 와 그 담당의 일이 모두 선 뒤의 것만 보고, 채널·스레드가
/// 안 적힌 줄도 센다(담당·채널·스레드마다 가장 늦은 멈춤과 가장 이른 일만 견준다). 감사 줄은 어느 일의 턴인지 가리지 않으므로, 그 담당이 거기서 하던 다른 일의 멈춤이어도 비운다.
pub const STOPPED_SINCE_SQL: &str = concat!(
    "with recursive pick as materialized (select k.created_at as at from auth_work k where k.id = $2::uuid), \
     stops as materialized (\
       select a.target, a.detail->>'channelId' as channel, a.detail->>'threadRootId' as thread, max(a.at) as at \
         from audit_log a cross join pick where ",
    person_stop!(),
    " and a.at >= pick.at group by 1, 2, 3), ",
    need_seen!(
        "select k.id, false as strict from auth_work r join auth_work k on k.root_id = r.id \
          where r.thread_root_id = $1::uuid and r.parent_id is null"
    ),
    "select case when bool_or(",
    stopped!(),
    " and not ",
    taken_back!(),
    ") or exists (\
         select 1 from (select k.assignee_account_id::text as who, k.channel_id::text as channel, \
                               k.thread_root_id::text as thread, min(k.created_at) as at \
                          from seen w join auth_work k on k.id = w.id group by 1, 2, 3) k \
           join stops p on p.target = k.who and p.at >= k.at \
          where coalesce(p.channel, k.channel) = k.channel and coalesce(p.thread, k.thread) = k.thread) \
       then 'true' when bool_and(s.known) then 'false' end from seen s"
);

/// 스레드 `$3` 에서 두 에이전트 `$1`·`$2` 가 서로 맡긴 위임 가운데 위임 `$4` 보다 **나중에 맡긴** 것이 멈췄나 — 언제 멈췄는지는 보지 않는다.
/// 멈춘 것이 있으면 `true`, 일이 적혀 있지 않은 것이나 모르는 것이 있으면 null, 나중 것이 없거나 모두 살아 있으면 `false`. 위임 `$4` 가 없으면
/// null.
pub const STOPPED_LATER_SQL: &str = concat!(
    "with recursive base as materialized (select b.id, b.created_at from team_delegation b where b.id = $4::uuid), \
     later as materialized (\
       select (select k.id from auth_work k where k.delegation_id = d.id and k.assignee_account_id = i.delegate_account_id) as work \
         from base b \
         join team_delegation d on d.thread_root_id = $3::uuid and d.id <> b.id and d.created_at >= b.created_at \
         join team_delegation_item i on i.delegation_id = d.id \
        where (d.lead_account_id = $1::uuid and i.delegate_account_id = $2::uuid) \
           or (d.lead_account_id = $2::uuid and i.delegate_account_id = $1::uuid)), \
     pick as materialized (select '-infinity'::timestamptz as at), ",
    need_seen!("select l.work as id, false as strict from later l where l.work is not null"),
    "select case when bool_or(",
    stopped!(),
    ") then 'true' \
                 when not exists (select 1 from base) or exists (select 1 from later l where l.work is null) then null \
                 when coalesce(bool_and(s.known), true) then 'false' end \
       from seen s"
);

/// 일 `$1` 을 시킨 사람이 글 `$2` 의 글쓴이인가. `$3` 이 참이면 그 일의 뿌리가 그 글과 같은 스레드의 것이기도 해야 한다.
pub const ASKED_BY_SQL: &str = "select 'true' from auth_work k \
       join auth_work r on r.id = k.root_id and r.parent_id is null \
       join message g on g.id = $2::uuid and g.author_id = r.requester_account_id \
      where k.id = $1::uuid and (not $3::bool or r.thread_root_id = coalesce(g.thread_root_id, g.id))";

/// 스레드 `$1` 의 계획판에 지금 켜져 있는 자동 진행의 근거 글이 관리 에이전트에게 세운 뿌리 일 — 켠 사람이 `$2` 일 때만.
pub const PLAN_AUTO_WORK_SQL: &str = "select k.id::text from thread_plan p \
       join auth_work k on k.source_message_id = p.auto_source and k.parent_id is null \
        and k.requester_account_id = p.auto_by and k.assignee_account_id::text = p.doc->>'managerId' \
      where p.root_id = $1::uuid and p.auto_until is not null and p.auto_by = $2::uuid";

/// 멈춘 턴(에이전트 `$1`, 채널 `$2`, 스레드 `$3`, 원인 글 `$4`)의 일. 멈춤 신호를 받은 러너가 먼저 끝냈을 수 있어 막 끝난 임대까지 본다.
/// 고른 임대가 모두 같은 일을 가리킬 때만이고, 아니면 [`Unmarked`] 의 코드다. 늘 한 줄이라 빈 답은 읽기 실패다.
pub const STOPPED_TURN_SQL: &str = "select case when count(*) = 0 then 'no_lease' \
            when count(l.auth_work_id) = 0 then 'no_work' \
            when count(*) <> count(l.auth_work_id) or count(distinct l.auth_work_id) > 1 then 'split' \
            else min(l.auth_work_id::text) end \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.channel_id = $2::uuid and l.thread_root_id = $3::uuid and l.cause_message_id = $4::uuid \
        and l.expires_at > now() and (l.ended_at is null or l.ended_at > now() - interval '1 minute')";

/// 일 `$1` 을 사람 `$2` 가 `$3` 의 길로 취소했다고 적는다. 처음 적힌 값이 남는다.
pub const CANCEL_WORK_SQL: &str = "update auth_work k \
        set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = $3::text \
      where k.id = $1::uuid and k.canceled_at is null";

/// 일 `$1` 이 취소됐나 — 자기·조상·뿌리와, 새 위임으로 대체된 것이면 이어받은 일과 그 조상까지 하나씩 보고, **하나라도 취소면** `true`, 그다음
/// 하나라도 모르거나 행이 없으면 null, 모두 확인됐을 때만 `false` 다. 일이 없으면 null 이다. 취소의 뜻은 `need_seen!` 에 있다.
///
/// 「이 일이 살아 있나」를 묻는 다른 문장([`ABOVE_WORK_SQL`]·[`ABOVE_CALL_SQL`])도 이것을 그대로 쓴다.
pub const CANCELED_SQL: &str = state!();

/// 일이 멈췄나([`CANCELED_SQL`]) — `true`·`false`, 모르면 `None`.
pub(super) async fn stopped(conn: &mut PgConnection, work: &str) -> Option<String> {
    read(conn, "stopped", CANCELED_SQL, &[work]).await
}

/// 기다리던 부름의 깨움 — 기다림에 적어 둔 일을 잇는다.
pub(super) fn waited(work: &str) -> Stamp {
    Stamp {
        origin: WakeOrigin::DeviceWait,
        work: Some(work.to_owned()),
    }
}

/// 저장점 안에서 일 하나를 읽는다. 꺼져 있거나 실패하면 `None`(실패는 로그 한 줄).
pub(super) async fn read(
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

/// JIT 를 끄고 [`read`] — 멈춤을 줄마다 보는 문장은 도는 조각이 많아 계획 비용이 크게 잡히고, 그러면 읽기(수십 ms)보다 JIT 컴파일(1초 남짓)이
/// 길다. 끄는 것은 이 읽기에서만이다.
pub(super) async fn read_unjitted(
    conn: &mut PgConnection,
    what: &str,
    sql: &'static str,
    binds: &[&str],
) -> Option<String> {
    use sqlx::{Connection, Row};
    if !ready() {
        return None;
    }
    let mut sp = conn.begin().await.ok()?;
    // 저장점을 놓아도 `set local` 은 바깥 트랜잭션에 남는다 — 앞 값을 되돌려 놓는다.
    let was: String = sqlx::query("select current_setting('jit')")
        .fetch_one(&mut *sp)
        .await
        .ok()?
        .try_get(0)
        .ok()?;
    let set = "select set_config('jit', $1, true)";
    sqlx::query(set).bind("off").execute(&mut *sp).await.ok()?;
    let v = read(&mut sp, what, sql, binds).await;
    sqlx::query(set).bind(&was).execute(&mut *sp).await.ok()?;
    sp.commit().await.ok()?;
    v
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

/// `agent` 가 담당인 일만 남긴다([`OWN_WORK_SQL`]).
async fn own(conn: &mut PgConnection, agent: &str, work: Option<String>) -> Option<String> {
    read(conn, "own", OWN_WORK_SQL, &[&work?, agent]).await
}

/// 지금 도는 턴이 다음 깨움·카드·예약에 넘길 수 있는 일 — 그 턴의 일이되 `agent` 가 그 일의 담당일 때만이다([`OWN_WORK_SQL`]).
/// 담당이 아닌 턴은 일을 넘기지 않는다. 비우는 것은 일 칸뿐이고 깨움은 그대로 나간다.
pub async fn handed_work(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
) -> Option<String> {
    let work = turn_work(conn, agent, cause).await;
    own(conn, agent, work).await
}

/// 울리는 예약의 출처와 일 — `wake_id` 는 예약 행, `line` 은 대기 줄. 일은 예약을 걸 때 적어 둔 값이다.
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
    let work = read(conn, "reservation", RESERVED_WORK_SQL, &[wake_id]).await;
    Ok(Stamp { origin, work })
}

/// 저장점 안에서 한 문장을 쓴다. 꺼져 있거나 실패하면 아무것도 남지 않는다(실패는 로그 한 줄) — 깨움은 일 없이 그대로 남는다.
/// 돌려주는 값은 쓴 줄 수이고, 쓰지 못했으면 `None` 이다.
async fn write(
    conn: &mut PgConnection,
    what: &str,
    sql: &'static str,
    binds: &[&str],
) -> Option<u64> {
    use sqlx::Connection;
    if !ready() {
        return None;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("wake origin: {what} not written (savepoint)");
        return None;
    };
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    match q.execute(&mut *sp).await {
        Ok(done) => {
            if sp.commit().await.is_err() {
                eprintln!("wake origin: {what} not written (release)");
                return None;
            }
            Some(done.rows_affected())
        }
        Err(e) => {
            eprintln!(
                "wake origin: {what} not written ({})",
                crate::db_trace::kind(&e)
            );
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 사람이 방금 세션으로 쓴 글의 깨움마다 새 뿌리 일을 세운다([`OPEN_ROOTS_SQL`]). 글과 **같은 트랜잭션**에서, 깨움을 다 넣은 뒤 부른다.
pub async fn open_roots(conn: &mut PgConnection, message_id: &str, author: &str) {
    write(conn, "roots", OPEN_ROOTS_SQL, &[message_id, author]).await;
}

/// 글쓴이가 방금 세션으로 고친 글이 새로 깨운 에이전트(`fresh`)마다 새 뿌리 일을 세운다([`OPEN_EDIT_ROOTS_SQL`]). 고치기와 **같은
/// 트랜잭션**에서, 깨움을 다 넣은 뒤 부른다 — 일의 `created_at` 이 글의 `edited_at` 과 같은 때가 된다.
pub async fn open_edit_roots(
    conn: &mut PgConnection,
    message_id: &str,
    author: &str,
    fresh: &[String],
) {
    let fresh = fresh.join(",");
    write(
        conn,
        "edit roots",
        OPEN_EDIT_ROOTS_SQL,
        &[message_id, author, &fresh],
    )
    .await;
}

/// 에이전트가 세운 카드에 그 턴의 일을 적는다. 넘길 수 있는 일이 없으면([`handed_work`]) 적지 않는다. 카드 글과 같은 트랜잭션에서 부른다.
pub async fn note_card(
    conn: &mut PgConnection,
    message_id: &str,
    agent: &str,
    cause: Option<&str>,
) {
    if let Some(w) = handed_work(conn, agent, cause).await {
        write(conn, "card", NOTE_CARD_SQL, &[message_id, &w]).await;
    }
}

/// 카드에 답이 와 카드를 세운 `asker` 를 깨울 때([`CARD_ANSWER_SQL`]). 일이 안 적힌 머지 카드의 직접 허락이면 원래 하던 일을 찾는다
/// ([`super::card_resume`]). 이을 일이 없는 보통 카드에 소유자가 원본에서 직접 답했으면 새 뿌리 일을 세운다([`super::card_root`]).
/// `actor` 는 서버가 확인한, 답한 계정이다.
pub async fn card_answer(
    conn: &mut PgConnection,
    message_id: &str,
    asker: &str,
    actor: &str,
) -> Stamp {
    let known = [message_id, asker, actor]
        .iter()
        .all(|id| super::msg_read::is_uuid(id));
    let work = if known {
        let binds = [message_id, asker, actor];
        match read(conn, "card answer", CARD_ANSWER_SQL, &binds).await {
            Some(w) => Some(w),
            None => match super::card_resume::resumed(conn, message_id, asker, actor).await {
                Some(w) => Some(w),
                None => super::card_root::opened(conn, message_id, asker, actor).await,
            },
        }
    } else {
        None
    };
    Stamp {
        origin: WakeOrigin::AskAnswered,
        work,
    }
}

/// 계획 단계에 이은 카드의 답으로 그 단계의 담당 `agent` 를 깨울 때 — 카드를 세운 에이전트가 그 단계로 맡긴 담당 자신의 일을 잇는다
/// ([`super::step_work`]). `actor` 는 서버가 확인한, 답한 계정이다.
pub async fn step_answer(
    conn: &mut PgConnection,
    message_id: &str,
    agent: &str,
    actor: &str,
) -> Stamp {
    let known = [message_id, agent, actor]
        .iter()
        .all(|id| super::msg_read::is_uuid(id));
    Stamp {
        origin: WakeOrigin::AskStep,
        work: match known {
            true => super::step_work::at_answer(conn, message_id, agent, actor).await,
            false => None,
        },
    }
}

/// 위임 `delegation` 으로 담당 `delegate` 를 깨울 때 — 위임을 건 턴의 일 `turn` 아래에 하위 일을 세우고 그것을 적는다([`OPEN_CHILD_SQL`]).
/// `turn` 은 [`Stamp::of_turn`] 이 검증된 임대에서 읽은 값만 준다. 담당 항목을 넣은 뒤, 위임 글과 같은 트랜잭션에서 부른다.
pub async fn delegated(
    conn: &mut PgConnection,
    delegation: &str,
    delegate: &str,
    turn: Option<&str>,
) -> Stamp {
    let work = match turn {
        Some(t) => read(conn, "child", OPEN_CHILD_SQL, &[delegation, delegate, t]).await,
        None => None,
    };
    Stamp {
        origin: WakeOrigin::Delegation,
        work,
    }
}

/// 넘긴 일의 결말로 위임자 `lead` 를 깨울 때([`DONE_WORK_SQL`]). `delegations` 는 이 깨움이 알리는 위임 전부.
pub async fn delegation_done(conn: &mut PgConnection, lead: &str, delegations: &[String]) -> Stamp {
    Stamp {
        origin: WakeOrigin::DelegationDone,
        work: read(
            conn,
            "delegation done",
            DONE_WORK_SQL,
            &[lead, &delegations.join(",")],
        )
        .await,
    }
}

/// 담당의 실패 글로 닫힌 위임 `call` 의 일 `work` 를 이어도 되나 — 그 일이 살아 있고, 둘 사이에 나중에 맡긴 것 가운데 멈춘 것이 없고, 그 뒤
/// 둘의 턴을 멈춘 기록도 없을 때만([`STOPPED_LATER_SQL`]·[`PAIR_STOPPED_SQL`]). 못 읽으면 거짓이다.
async fn resumable(
    conn: &mut PgConnection,
    lead: &str,
    delegate: &str,
    thread: &str,
    call: &str,
    work: &str,
) -> bool {
    if canceled(conn, work).await != Some(false) {
        return false;
    }
    let binds = [lead, delegate, thread, call];
    let later = read_unjitted(conn, "stopped later", STOPPED_LATER_SQL, &binds).await;
    later.as_deref() == Some("false") && !pair_stopped(conn, call, delegate).await
}

/// [`PAIR_STOPPED_SQL`] — 못 읽으면 멈춘 것으로 본다.
pub(super) async fn pair_stopped(conn: &mut PgConnection, call: &str, delegate: &str) -> bool {
    let binds = [call, delegate];
    let v = read(conn, "pair stopped", PAIR_STOPPED_SQL, &binds).await;
    v.as_deref() != Some("false")
}

/// 위임 `call` 로 본 소식의 일([`NEWS_WORK_SQL`]). 실패로 닫힌 위임이면 [`resumable`] 까지, 보고된 위임이면 [`pair_stopped`] 까지 맞을 때만
/// 잇는다. 바깥 `None` 은 그 문장이 비운 것이고, 안쪽 `None` 은 멈춤이 있어 비운 것이다.
async fn news_by_call(
    conn: &mut PgConnection,
    lead: &str,
    call: &str,
    delegate: &str,
    message_id: &str,
) -> Option<Option<String>> {
    let binds = [lead, call, delegate, message_id];
    let found = read(conn, "delegation news", NEWS_WORK_SQL, &binds).await?;
    let v = found.split(':').collect::<Vec<_>>();
    let ok = match v[..] {
        [_] => true,
        [_, "reported"] => !pair_stopped(conn, call, delegate).await,
        [_, work, thread] => resumable(conn, lead, delegate, thread, call, work).await,
        _ => false,
    };
    Some(ok.then(|| v[0].to_owned()))
}

/// 소식을 쓴 턴의 위임 `call`(담당의 일 `work`)로 돌아갈 일. [`news_by_call`] 이 다른 위임 때문에 비웠으면, 이 위임이 열려 있거나 보고된 채이고
/// 담당의 일이 살아 있으며 그 뒤 둘의 턴을 멈춘 기록이 없을 때만 잇는다([`OPEN_PARENT_SQL`]).
async fn news_by_piece(
    conn: &mut PgConnection,
    lead: &str,
    call: &str,
    work: &str,
    delegate: &str,
    message_id: &str,
) -> Option<String> {
    if let Some(found) = news_by_call(conn, lead, call, delegate, message_id).await {
        return found;
    }
    let binds = [work, call, message_id];
    let parent = read(conn, "news piece open", OPEN_PARENT_SQL, &binds).await?;
    if canceled(conn, work).await != Some(false) || pair_stopped(conn, call, delegate).await {
        return None;
    }
    Some(parent)
}

/// 담당의 소식 글로 위임자를 깨울 때 — 글을 쓴 턴의 위임으로 정하고([`NEWS_PIECE_SQL`]), 그 턴을 모르면 소식이 실린 위임 `delegation` 으로
/// 정한다. 쓴 턴의 위임이 새 위임으로 대체됐으면 살아 있을 때만 이어받은 위임([`LAST_HEIR_SQL`])으로 본다.
pub async fn delegation_news(
    conn: &mut PgConnection,
    lead: &str,
    delegation: &str,
    delegate: &str,
    message_id: &str,
) -> Stamp {
    Stamp {
        origin: WakeOrigin::DelegationUpdate,
        work: news_work(conn, lead, delegation, delegate, message_id).await,
    }
}

async fn news_work(
    conn: &mut PgConnection,
    lead: &str,
    delegation: &str,
    delegate: &str,
    message_id: &str,
) -> Option<String> {
    let binds = [lead, delegation, delegate, message_id];
    let by = read(conn, "news piece", NEWS_PIECE_SQL, &binds).await?;
    if by == "carried" {
        return news_by_call(conn, lead, delegation, delegate, message_id)
            .await
            .flatten();
    }
    let (call, work) = by.strip_prefix("piece:")?.split_once(':')?;
    let Some(heir) = read(conn, "news heir", LAST_HEIR_SQL, &[work]).await else {
        return news_by_piece(conn, lead, call, work, delegate, message_id).await;
    };
    if canceled(conn, work).await != Some(false) {
        return None;
    }
    let (call, work) = heir.split_once(':')?;
    news_by_piece(conn, lead, call, work, delegate, message_id).await
}

/// 러너가 스스로 올린 실패 글 `message_id` 로 스레드 머리 주인 `lead` 를 깨울 때 — 실패한 턴(담당 `delegate`, 원인 글 `cause`)의 일을
/// `lead` 가 직접 맡겼으면 `lead` 자신의 일이다. 하나라도 어긋나거나 못 읽으면 비우고, 담당의 일로 채우지 않는다.
pub async fn failed_turn(
    conn: &mut PgConnection,
    lead: &str,
    delegate: &str,
    thread: &str,
    message_id: &str,
    cause: &str,
) -> Stamp {
    Stamp {
        origin: WakeOrigin::AgentCall,
        work: failed_turn_work(conn, lead, delegate, thread, message_id, cause).await,
    }
}

/// [`failed_turn`] 의 일 — 같은 글이 소식으로 깨울 때의 판정([`NEWS_WORK_SQL`])과 사슬 위쪽 판정([`ABOVE_WORK_SQL`])이 같은 일을 가리키고,
/// 그 턴이 멈추지 않았으며, 위임이 열려 있어도 [`resumable`] 까지 맞을 때만이다.
async fn failed_turn_work(
    conn: &mut PgConnection,
    lead: &str,
    delegate: &str,
    thread: &str,
    message_id: &str,
    cause: &str,
) -> Option<String> {
    let cause = Some(cause).filter(|c| super::msg_read::is_uuid(c))?;
    let binds = [delegate, cause, thread];
    let turn = read(conn, "failed turn", FAILED_TURN_SQL, &binds).await?;
    let (work, call) = turn.split_once(':')?;
    // 멈춤을 볼 때 의무 줄을 잠근다. 의무를 닫는 길은 모두 위임을 먼저 잠그므로 여기서도 이 글이 닫을 때와 같은 위임들을 먼저 잠근다.
    if !super::msg_post::hold_open_duties(conn, delegate, thread).await {
        return None;
    }
    if super::turn_stopped::known(conn, delegate, cause).await != Some(false) {
        return None;
    }
    let news = [lead, call, delegate, message_id];
    let news = read(conn, "failed turn news", NEWS_WORK_SQL, &news).await?;
    let above = [work, delegate, lead, thread];
    let above = read_unjitted(conn, "failed turn above", ABOVE_WORK_SQL, &above).await?;
    if news.split(':').next() != Some(above.as_str()) {
        return None;
    }
    resumable(conn, lead, delegate, thread, call, work)
        .await
        .then_some(above)
}

/// 서버가 위임 글로 위임자를 재촉할 때([`NOTICE_WORK_SQL`]).
pub async fn delegation_notice(conn: &mut PgConnection, lead: &str, message_id: &str) -> Stamp {
    Stamp {
        origin: WakeOrigin::DelegationUpdate,
        work: read(
            conn,
            "delegation notice",
            NOTICE_WORK_SQL,
            &[lead, message_id],
        )
        .await,
    }
}

/// 끝 글을 쓰기 전에 위임 글 `message_id` 로 위임자 `lead` 를 깨울 때 — [`delegation_notice`] 와 같은 일이다. 그 위임이나 두 사람의 턴이
/// 멈췄거나([`NEWS_WAKE_OK_SQL`]) 그 일이 멈췄으면, 또는 그것을 읽지 못하면 `None` 이고, 그때는 깨우지 않는다.
pub async fn end_news(conn: &mut PgConnection, lead: &str, message_id: &str) -> Option<Stamp> {
    let ok = read(conn, "end news", NEWS_WAKE_OK_SQL, &[lead, message_id]).await;
    if ok.as_deref() != Some("true") {
        return None;
    }
    let stamp = delegation_notice(conn, lead, message_id).await;
    if let Some(work) = stamp.work()
        && canceled(conn, work).await != Some(false)
    {
        return None;
    }
    Some(stamp)
}

/// 여러 줄 읽기 — 저장점 안에서. 실패하면 `None`(로그 한 줄).
pub(super) async fn read_all(
    conn: &mut PgConnection,
    what: &str,
    sql: &'static str,
    binds: &[&str],
) -> Option<Vec<Option<String>>> {
    use sqlx::Connection;
    let mut sp = conn.begin().await.ok()?;
    let mut q = sqlx::query_scalar::<_, Option<String>>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    match q.fetch_all(&mut *sp).await {
        Ok(v) => sp.commit().await.is_ok().then_some(v),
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

/// 일의 갈래([`LANE_SQL`]) — 같은 갈래의 일만 한 줄에 얹는다.
pub async fn lane(conn: &mut PgConnection, work: &str) -> Option<String> {
    read(conn, "lane", LANE_SQL, &[work]).await
}

/// `agent` 가 담당이고 갈래를 아는 일만 남긴다 — (갈래, 일). 담당이 아닌 턴은 비운다([`handed_work`] 와 같은 판정).
async fn with_lane(
    conn: &mut PgConnection,
    agent: &str,
    work: Option<String>,
) -> Option<(String, String)> {
    let work = own(conn, agent, work).await?;
    Some((lane(conn, &work).await?, work))
}

/// 임대 id 로 읽는 일([`LEASE_ID_WORK_SQL`]). uuid 가 아니면(턴 없이 부르는 길) `None`.
async fn lease_id_work(
    conn: &mut PgConnection,
    lease: &str,
    agent: &str,
    live: bool,
) -> Option<String> {
    if !super::msg_read::is_uuid(lease) {
        return None;
    }
    let live = if live { "true" } else { "false" };
    read(conn, "lease id", LEASE_ID_WORK_SQL, &[lease, agent, live]).await
}

/// PR 감시 구독에 감시를 건 턴의 일을 그 갈래로 적는다([`ARM_WATCH_SQL`]). 구독과 같은 트랜잭션에서 부른다. `fresh` 는 구독 행을 방금
/// 넣었는가다. 거짓을 돌려주면 이 턴의 몫이 적히지 않은 것이다 — 있던 구독이면 앞사람의 일에 얹히므로 부르는 쪽이 되돌려야 한다.
pub async fn arm_watch(
    conn: &mut PgConnection,
    watch: &str,
    agent: &str,
    thread: &str,
    turn: Option<super::principal_shadow::WatchTurn<'_>>,
    fresh: bool,
) -> bool {
    use super::principal_shadow::WatchTurn;
    if !watch_ready() {
        return true;
    }
    let work = match turn {
        Some(WatchTurn::Cause(c)) => turn_work(conn, agent, Some(c)).await,
        Some(WatchTurn::Lease(l)) => lease_id_work(conn, l, agent, true).await,
        None => None,
    };
    let (lane, work) = with_lane(conn, agent, work).await.unwrap_or_default();
    let fresh = if fresh { "true" } else { "false" };
    write(
        conn,
        "watch",
        ARM_WATCH_SQL,
        &[watch, agent, thread, &lane, &work, fresh],
    )
    .await
    .is_some()
}

/// 감시 소식으로 구독 하나를 깨울 도장들 — 갈래마다 하나([`WATCH_WORKS_SQL`]). 적힌 갈래가 없으면(옛 구독·꺼짐·못 읽음) 빈 것 하나다.
/// 빈 목록은 돌려주지 않는다 — 깨움은 늘 선다.
pub async fn watch_stamps(
    conn: &mut PgConnection,
    watch: &str,
    agent: &str,
    thread: &str,
) -> Vec<Stamp> {
    let works = if watch_ready() {
        read_all(
            conn,
            "watch works",
            WATCH_WORKS_SQL,
            &[watch, agent, thread],
        )
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    if works.is_empty() {
        return vec![Stamp::unknown(WakeOrigin::PrWatch)];
    }
    works
        .into_iter()
        .map(|work| Stamp {
            origin: WakeOrigin::PrWatch,
            work,
        })
        .collect()
}

/// 깨우기 직전(같은 트랜잭션) — 구독을 잠그고, [`watch_stamps`] 로 읽은 몫이 아직 있는지 다시 본다. 구독이나 그 몫이 지워졌으면 `None`:
/// 깨우지 않는다. 그 사이 같은 갈래가 다시 걸었으면 지금 적힌 일로 바꾼다. 일이 빈 도장은 구독만 본다(적힌 몫이 없던 옛 구독도 깨운다).
pub async fn watch_still(
    conn: &mut PgConnection,
    watch: &str,
    agent: &str,
    thread: &str,
    stamp: &Stamp,
) -> Result<Option<Stamp>, sqlx::Error> {
    let held: Option<i32> = sqlx::query_scalar(HOLD_WATCH_SQL)
        .bind(watch)
        .bind(agent)
        .bind(thread)
        .fetch_optional(&mut *conn)
        .await?;
    if held.is_none() {
        return Ok(None);
    }
    let Some(work) = stamp.work() else {
        return Ok(Some(stamp.clone()));
    };
    // 잠근 뒤의 다른 문장이어야 기다리는 사이 지워진 몫이 안 보인다.
    let lane = lane(conn, work).await;
    let now: Option<String> = sqlx::query_scalar(WATCH_SHARE_SQL)
        .bind(watch)
        .bind(agent)
        .bind(thread)
        .bind(work)
        .bind(lane)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(now.map(|w| Stamp {
        origin: stamp.origin,
        work: Some(w),
    }))
}

/// 큐 감시의 줄 하나가 위임자에게 무엇인가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeadLine {
    /// 위임자가 넘긴 살아 있는 일의 줄 — 그 자기 일로 돌아간다.
    Live(Stamp),
    /// 누구의 일인지, 또는 살아 있는지 모른다. 담당의 일만 취소된 것도 여기다.
    Unknown,
    /// 위임자의 일이 취소됐다.
    Canceled,
    /// 다른 쪽이 넘긴 일의 줄이다.
    Other,
}

/// 위임자 하나를 어느 줄에서 깨울까(순수) — 살아 있는 줄들, 없으면 모르는 첫 줄, 그것도 없고 취소된 줄이 있으면 아무 데서도, 모두 남의
/// 줄이면 첫 줄.
pub fn lead_lines(lines: &[LeadLine]) -> Vec<bool> {
    let live = lines.iter().any(|l| matches!(l, LeadLine::Live(_)));
    let one = lines
        .iter()
        .position(|l| *l == LeadLine::Unknown)
        .or_else(|| (!lines.contains(&LeadLine::Canceled)).then_some(0));
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if live {
                matches!(l, LeadLine::Live(_))
            } else {
                one == Some(i)
            }
        })
        .collect()
}

/// 큐 감시가 끝나 같이 깨울 위임자 `lead` 에게 이 줄이 무엇인가 — `watch` 는 감시를 건 `agent` 의 도장이다.
pub async fn watch_lead(
    conn: &mut PgConnection,
    watch: &Stamp,
    agent: &str,
    lead: &str,
    thread: &str,
) -> LeadLine {
    let Some(work) = watch.work() else {
        return LeadLine::Unknown;
    };
    let binds = [work, agent, lead, thread];
    let above = match read(conn, "watch lead", WATCH_LEAD_SQL, &binds).await {
        Some(v) if v == "other" => return LeadLine::Other,
        Some(v) => v,
        None => return LeadLine::Unknown,
    };
    if canceled(conn, work).await == Some(false) {
        return LeadLine::Live(Stamp {
            origin: WakeOrigin::PrWatchLead,
            work: Some(above),
        });
    }
    // 담당의 일이 취소됐거나 모른다 — 위임자의 일이 취소일 때만 취소다.
    match canceled(conn, &above).await {
        Some(true) => LeadLine::Canceled,
        _ => LeadLine::Unknown,
    }
}

/// 위임자들을 깨우기 전(같은 트랜잭션) — 그 위임들과, 감시를 건 일들 `works` 의 위쪽 일을 잠근다. 뒤의 문장이 다시 보는 값이 커밋까지
/// 바뀌지 않는다. 잠그지 못해도(권한 없음) 던지지 않는다 — 다시 보기는 그대로 한다.
pub async fn hold_leads(
    conn: &mut PgConnection,
    leads: &[String],
    thread: &str,
    agent: &str,
    works: &[&str],
) {
    let (leads, works) = (leads.join(","), works.join(","));
    read_all(conn, "lead calls", HOLD_CALLS_SQL, &[&leads, thread, agent]).await;
    if ready() && !works.is_empty() {
        read_all(
            conn,
            "lead works",
            HOLD_ABOVE_SQL,
            &[&leads, thread, &works],
        )
        .await;
    }
}

/// 위임자의 일이 취소돼 큐 감시의 끝으로 깨우지 않은 한 건 — `account_id` 는 위임자, `ref_id` 는 감시.
pub const KIND_LEAD_HELD: &str = "auth_work.watch_lead_held";

/// [`KIND_LEAD_HELD`] 의 측정 줄(순수).
pub fn lead_held_event(lead: &str, thread: &str, watch: &str) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_LEAD_HELD,
        account_id: Some(lead.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: Some(watch.to_owned()),
        value: Some(1),
        ..Default::default()
    }
}

/// 사용 한도로 멈춘 턴의 일([`STOPPED_WORK_SQL`]). 담당이 아니거나 갈래를 모르면 비운다.
pub async fn stopped_work(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
    thread: &str,
) -> Option<String> {
    let cause = cause.filter(|c| super::msg_read::is_uuid(c))?;
    let work = read(
        conn,
        "stopped turn",
        STOPPED_WORK_SQL,
        &[agent, cause, thread],
    )
    .await;
    with_lane(conn, agent, work).await.map(|(_, w)| w)
}

/// 멈춘 턴이 그 스레드에 이미 걸린 한도 대기 예약에 기댈 수 있나 — 같은 갈래(둘 다 모름 포함)의 것이 있으면 참이다. 기대는 예약의 일이 이
/// 턴의 일(`work`)과 다르면 그 예약의 일을 비운다([`CLEAR_WAIT_SQL`]) — 깨움은 남는다. 비운 줄이 있을 때만 기대고, 비우지
/// 못했거나 못 읽었으면 따로 건다. 꺼져 있으면 `None` — 부르는 쪽이 스레드마다 하나인 옛 판정으로 본다.
pub async fn lean_on_wait(
    conn: &mut PgConnection,
    agent: &str,
    thread: &str,
    work: Option<&str>,
) -> Option<bool> {
    if !ready() {
        return None;
    }
    let Some(waiting) = read_all(conn, "waiting", WAITING_WORKS_SQL, &[agent, thread]).await else {
        return Some(false);
    };
    if waiting.iter().any(|w| w.as_deref() == work) {
        return Some(true);
    }
    let Some(work) = work else {
        return Some(false);
    };
    let Some(mine) = lane(conn, work).await else {
        return Some(false);
    };
    for theirs in waiting.iter().flatten() {
        if lane(conn, theirs).await.as_ref() == Some(&mine) {
            let cleared = write(conn, "wait", CLEAR_WAIT_SQL, &[agent, thread, theirs]).await;
            return Some(cleared.is_some_and(|n| n > 0));
        }
    }
    Some(false)
}

/// 알리는 부름(`agent.call` 의 `expect: "none"`)이 불린 에이전트 자신의 일로 이은 한 건([`told`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    agent: String,
    stamp: Stamp,
    /// 부른 턴의 일.
    from: String,
    /// `up`(담당이 맡긴 쪽을 부름) · `down`(맡긴 쪽이 담당을 부름) · `failed`(맡긴 쪽이, 실패로 닫힌 위임의 담당을 다시 부름).
    way: &'static str,
}

impl Told {
    pub fn agent(&self) -> &str {
        &self.agent
    }

    pub fn stamp(&self) -> &Stamp {
        &self.stamp
    }
}

/// 알리는 부름이 이은 일 한 건 — `account_id` 는 불린 에이전트, `ref_id` 는 부른 글, `detail.from`·`detail.to` 는 부른 턴의 일과 이은 일,
/// `detail.way` 는 방향이다. 두 일을 처음 시킨 스레드가 다를 수 있어 둘 다 남긴다.
pub const KIND_TOLD: &str = "auth_work.told";

/// [`KIND_TOLD`] 의 측정 줄(순수).
pub fn told_event(t: &Told, channel: &str, thread: &str, message: &str) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_TOLD,
        account_id: Some(t.agent.clone()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: Some(message.to_owned()),
        value: Some(1),
        detail: Some(serde_json::json!({ "from": t.from, "to": t.stamp.work(), "way": t.way })),
    }
}

/// `<일>:<위임>` 을 가른다.
pub(super) fn work_and_call(v: &str) -> Option<(String, String)> {
    let (w, d) = v.split_once(':')?;
    Some((w.to_owned(), d.to_owned()))
}

/// 묶음([`BUNDLE_SQL`])에서 처음 시킨 스레드를 뺀 것 — 시킨 사람과 소유자들.
fn people(bundle: &str) -> Option<(&str, &str)> {
    let mut parts = bundle.splitn(3, ':');
    let who = parts.next()?;
    parts.next()?;
    Some((who, parts.next()?))
}

/// `lead` 가 스레드 `thread` 에서 `delegate` 에게 `report` 로 맡겨 열려 있는 가장 최근 위임의 (담당의 일, 위임) — `step` 을 주면 그 계획 단계에
/// 걸린 것만 본다. 열린 것마다 일이 적혀 있고 묶음([`BUNDLE_SQL`])이 모두 같을 때만이다.
pub async fn open_piece(
    conn: &mut PgConnection,
    lead: &str,
    delegate: &str,
    thread: &str,
    step: Option<&str>,
) -> Option<(String, String)> {
    if !ready() {
        return None;
    }
    let binds = [lead, delegate, thread, step.unwrap_or("")];
    let open: Vec<(String, String)> = read_all(conn, "open pieces", OPEN_PIECES_SQL, &binds)
        .await?
        .into_iter()
        .map(|v| work_and_call(&v?))
        .collect::<Option<_>>()?;
    let mut same: Option<String> = None;
    for (work, _) in &open {
        let b = bundle(conn, work).await?;
        if same.get_or_insert_with(|| b.clone()) != &b {
            return None;
        }
    }
    open.into_iter().next()
}

/// `lead` 가 `delegate` 에게 마지막으로 맡겼다가 담당의 실패 글로 닫힌 위임의 (담당의 일, 위임)([`FAILED_PIECE_SQL`]).
async fn failed_piece(
    conn: &mut PgConnection,
    lead: &str,
    delegate: &str,
    thread: &str,
) -> Option<(String, String)> {
    let binds = [lead, delegate, thread];
    work_and_call(&read(conn, "failed piece", FAILED_PIECE_SQL, &binds).await?)
}

/// `caller` 의 턴(일 `mine`)이 `agent` 를 알리는 부름으로 불렀을 때 이을 `agent` 자신의 일과 방향. 정하지 못하면 `None`.
async fn told_work(
    conn: &mut PgConnection,
    mine: &str,
    caller: &str,
    agent: &str,
    thread: &str,
) -> Option<(String, &'static str)> {
    let binds = [mine, caller, agent, thread];
    let above = read_unjitted(conn, "above call", ABOVE_CALL_SQL, &binds).await?;
    let ((work, call), way) = match above.as_str() {
        // 위쪽에 없을 때만 아래를 본다 — 있는데 조건에 걸렸으면 다른 길로 잇지 않는다.
        "none" => match open_piece(conn, caller, agent, thread, None).await {
            Some(open) => (open, "down"),
            None => (failed_piece(conn, caller, agent, thread).await?, "failed"),
        },
        "blocked" => return None,
        v => (work_and_call(v)?, "up"),
    };
    if canceled(conn, &work).await != Some(false) {
        return None;
    }
    let (a, b) = (bundle(conn, mine).await?, bundle(conn, &work).await?);
    let same = match way {
        "up" => a == b,
        _ => people(&a)? == people(&b)?,
    };
    if !same {
        return None;
    }
    let binds = [caller, agent, thread, call.as_str()];
    let stopped = read_unjitted(conn, "stopped later", STOPPED_LATER_SQL, &binds).await?;
    if way == "failed" && pair_stopped(conn, &call, agent).await {
        return None;
    }
    (stopped == "false").then_some((work, way))
}

/// 알리는 부름으로 부른 에이전트 `agents` 가운데, 이미 일을 주고받는 사이라 **불린 쪽 자신의 일**로 이을 수 있는 것. `stamp` 는 부른 턴의
/// 도장([`Stamp::of_turn`]), `agents` 는 `agent.call` 의 `to` 가 바로 가리킨 에이전트만이다(팀으로 펼친 것·본문의 글자는 넣지 않는다).
///
/// - 불린 쪽이 부른 턴의 일 위쪽 담당이면 그 자기 일([`ABOVE_CALL_SQL`]) — 묶음이 같을 때만.
/// - 위쪽에 없고, 부른 쪽이 이 스레드에서 맡긴 열린 위임이 있으면 그 담당의 일([`open_piece`]) — 시킨 사람과 소유자들이 같을 때만. 처음 시킨
///   스레드는 달라도 된다.
/// - 열린 위임이 없고 둘 사이의 가장 최근 위임이 담당의 실패 글로 닫혔으면 그 담당의 일([`FAILED_PIECE_SQL`]) — 위와 같은 조건에, 그 뒤 둘의
///   턴을 멈춘 기록이 없을 때만.
/// - 두 일이 모두 살아 있고, 그 위임보다 나중에 둘 사이에 맡긴 것 가운데 멈춘 것이 없을 때만([`STOPPED_LATER_SQL`]).
///
/// 하나라도 어긋나거나 못 읽으면 싣지 않는다 — 부른 턴의 일이 그대로 적히고, 담당이 아니므로 권한 판정이 닫는다.
pub async fn told(
    conn: &mut PgConnection,
    stamp: &Stamp,
    caller: &str,
    agents: &[&str],
    thread: &str,
) -> Vec<Told> {
    let mut out = vec![];
    let (WakeOrigin::AgentCall, Some(mine)) = (stamp.origin, stamp.work()) else {
        return out;
    };
    if agents.is_empty() || canceled(conn, mine).await != Some(false) {
        return out;
    }
    for agent in agents {
        if let Some((work, way)) = told_work(conn, mine, caller, agent, thread).await {
            out.push(Told {
                agent: (*agent).to_owned(),
                stamp: Stamp {
                    origin: stamp.origin,
                    work: Some(work),
                },
                from: mine.to_owned(),
                way,
            });
        }
    }
    out
}

/// 목적 다시 알림을 낳은 것 — 종류마다 잇는 일이 다르다([`recalled`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reminder<'a> {
    /// 턴이 끝났다 — 그 턴의 임대 id.
    TurnEnd(&'a str),
    /// 턴 없이 계획판을 훑었다.
    Sweep,
    /// 닫힌 부름의 결과를 보고처에 알릴 차례다 — 그 위임 id.
    ReportTo(&'a str),
}

/// 알리는 목적의 일([`GOAL_WORK_SQL`]). 바깥 `None` 은 못 읽음, 안쪽 `None` 은 기록이 없음이다.
async fn goal_work(
    conn: &mut PgConnection,
    agent: &str,
    source: Option<&str>,
    delegation: Option<&str>,
) -> Option<Option<String>> {
    if !ready() {
        return None;
    }
    let found = read_all(
        conn,
        "goal",
        GOAL_WORK_SQL,
        &[agent, source.unwrap_or(""), delegation.unwrap_or("")],
    )
    .await?;
    Some(found.into_iter().next().flatten())
}

/// 일의 묶음([`BUNDLE_SQL`]).
async fn bundle(conn: &mut PgConnection, work: &str) -> Option<String> {
    read(conn, "bundle", BUNDLE_SQL, &[work]).await
}

/// 스레드 `thread` 에서 목적 글 `source` 를 쓴 사람이 `agent` 에게 시킨 최근 일([`SWEPT_WORK_SQL`]) — 그 일이 살아 있고, 그 뒤에 멈춘 일이
/// 없을 때만([`STOPPED_SINCE_SQL`] — 그 일들의 담당을 사람이 멈춘 기록도 거기서 본다). 그 뒤에 그 스레드에서 사람이 턴을 멈춘 기록이 있어도 비운다([`PERSON_STOPPED_SQL`]).
async fn swept(conn: &mut PgConnection, agent: &str, thread: &str, source: &str) -> Option<String> {
    let work = read(conn, "swept", SWEPT_WORK_SQL, &[agent, thread, source]).await?;
    if canceled(conn, &work).await != Some(false) {
        return None;
    }
    let binds = [thread, work.as_str()];
    let by_person = read(conn, "person stopped", PERSON_STOPPED_SQL, &binds).await?;
    if by_person != "false" {
        return None;
    }
    let stopped = read_unjitted(conn, "stopped since", STOPPED_SINCE_SQL, &binds).await?;
    (stopped == "false").then_some(work)
}

/// 에이전트가 직접 쓴 목적 글 `source` 로, 끝난 턴의 일 `ended` 를 이어도 되나 — 그 글을 쓴 턴의 일([`OWN_GOAL_WORK_SQL`])이 `ended` 와 같은
/// 묶음이고 둘 다 살아 있으며, 그 뒤 멈춘 기록([`OWN_GOAL_STOPPED_SQL`])도 처음 시킨 스레드에서 뻗은 일 가운데 멈춘 것([`STOPPED_SINCE_SQL`])도
/// 없을 때만. 목적의 일은 견주기만 한다. 마지막 문장이 가장 느려 맨 뒤에 둔다.
async fn own_goal_holds(
    conn: &mut PgConnection,
    agent: &str,
    thread: &str,
    source: &str,
    ended: &str,
) -> Option<bool> {
    let binds = [agent, thread, source];
    let goal = read(conn, "own goal", OWN_GOAL_WORK_SQL, &binds).await?;
    if bundle(conn, &goal).await? != bundle(conn, ended).await? {
        return None;
    }
    for work in [goal.as_str(), ended] {
        if canceled(conn, work).await != Some(false) {
            return None;
        }
    }
    let binds = [agent, thread, goal.as_str()];
    let stops = read(conn, "own goal stopped", OWN_GOAL_STOPPED_SQL, &binds).await?;
    let first = stops.strip_prefix("false:")?;
    let binds = [first, goal.as_str()];
    let since = read_unjitted(conn, "stopped since", STOPPED_SINCE_SQL, &binds).await?;
    Some(since == "false")
}

/// 목적 다시 알림이 잇는 일. `source`·`delegation` 은 작업 판의 값이라 **견주기만** 한다 — 근삿값일 수 있어 그것만으로는 일을 정하지 않는다.
/// 목적의 일이 기록돼 있으면 살아 있음이 확실할 때만 잇는다. 하나라도 어긋나거나 못 읽으면 비운다.
///
/// - [`Reminder::TurnEnd`]: 끝난 턴의 일. 목적의 일과 같은 갈래이거나, 목적의 일이 기록돼 있지 않으면 [`swept`] 가 고른 일과 같은 묶음일
///   때만. 목적 글을 이 에이전트가 직접 썼으면 [`own_goal_holds`] 가 맞을 때도 잇는다. 끝난 턴의 일이 비었으면 다른 일로 채우지 않는다.
/// - [`Reminder::Sweep`]: [`swept`] 가 고른 일. 목적의 일이 기록돼 있으면 그것과 같은 묶음일 때만.
/// - [`Reminder::ReportTo`]: 그 부름을 건 자기 일([`delegation_done`]). 목적 글을 쓴 사람이 시킨 일일 때만.
///
/// 넘겨받은 목적(`delegation` 이 있음)은 [`swept`] 로 정하지 않는다.
pub async fn recalled(
    conn: &mut PgConnection,
    agent: &str,
    thread: &str,
    by: Reminder<'_>,
    source: Option<&str>,
    delegation: Option<&str>,
) -> Option<String> {
    let goal = goal_work(conn, agent, source, delegation).await?;
    if let Some(g) = &goal
        && canceled(conn, g).await != Some(false)
    {
        return None;
    }
    let own_goal = source.filter(|_| delegation.is_none());
    match by {
        Reminder::TurnEnd(lease) => {
            let ended = lease_id_work(conn, lease, agent, false).await;
            let (ended_lane, ended) = with_lane(conn, agent, ended).await?;
            let same = match goal {
                Some(g) => with_lane(conn, agent, Some(g)).await?.0 == ended_lane,
                None => match swept(conn, agent, thread, own_goal?).await {
                    Some(recent) => bundle(conn, &recent).await? == bundle(conn, &ended).await?,
                    None => own_goal_holds(conn, agent, thread, own_goal?, &ended).await?,
                },
            };
            same.then_some(ended)
        }
        Reminder::Sweep => {
            let recent = swept(conn, agent, thread, own_goal?).await?;
            let same = match goal {
                Some(g) => bundle(conn, &recent).await? == bundle(conn, &g).await?,
                None => true,
            };
            same.then_some(recent)
        }
        Reminder::ReportTo(call) => {
            let work = delegation_done(conn, agent, &[call.to_owned()])
                .await
                .work?;
            read(conn, "asked by", ASKED_BY_SQL, &[&work, source?, "false"]).await?;
            Some(work)
        }
    }
}

/// 계획 자동 진행 줄로 관리 에이전트를 깨울 때([`PLAN_AUTO_WORK_SQL`]). `by` 는 그 줄의 글쓴이(켠 사람)다.
pub async fn plan_auto(conn: &mut PgConnection, thread: Option<&str>, by: &str) -> Stamp {
    let work = match thread {
        Some(t) => read(conn, "plan auto", PLAN_AUTO_WORK_SQL, &[t, by]).await,
        None => None,
    };
    Stamp {
        origin: WakeOrigin::PlanAuto,
        work,
    }
}

/// 일 하나에 취소를 적는다([`CANCEL_WORK_SQL`]).
async fn cancel(conn: &mut PgConnection, work: &str, by: &str, via: &str) -> Option<u64> {
    write(conn, "cancel", CANCEL_WORK_SQL, &[work, by, via]).await
}

/// 일 `$1`(담당 `$2`)을 시킨 사람.
pub const ASKER_SQL: &str = "select k.requester_account_id::text from auth_work k \
      where k.id = $1::uuid and k.assignee_account_id = $2::uuid";

/// 멈춘 턴의 일을 시킨 사람([`STOPPED_TURN_SQL`]) — 임대가 없거나, 일이 비었거나 갈리거나, 그 에이전트가 담당이 아니면 `None`(모름).
pub async fn stopped_asker(
    pool: &sqlx::PgPool,
    agent: &str,
    channel: &str,
    thread: &str,
    cause: &str,
) -> Option<String> {
    use super::msg_read::is_uuid;
    if ![agent, channel, thread, cause].iter().all(|id| is_uuid(id)) {
        return None;
    }
    let mut conn = pool.acquire().await.ok()?;
    let turn = [agent, channel, thread, cause];
    let work = read(&mut conn, "stopped asker", STOPPED_TURN_SQL, &turn).await?;
    if !is_uuid(&work) {
        return None;
    }
    read(&mut conn, "stopped asker", ASKER_SQL, &[&work, agent]).await
}

/// 위임 `$1` 이 담당 `$2` 에게 낳은 일을 시킨 사람 — 하나로 정해질 때만.
pub const CALL_ASKER_SQL: &str = "select case when count(distinct k.requester_account_id) = 1 then min(k.requester_account_id::text) end \
       from auth_work k where k.delegation_id = $1::uuid and k.assignee_account_id = $2::uuid";

/// [`CALL_ASKER_SQL`] — 모르거나 못 읽으면 `None`.
pub async fn call_asker(pool: &sqlx::PgPool, delegation: &str, agent: &str) -> Option<String> {
    let mut conn = pool.acquire().await.ok()?;
    read(
        &mut conn,
        "call asker",
        CALL_ASKER_SQL,
        &[delegation, agent],
    )
    .await
}

/// 누가 도는 턴을 멈췄나 — `auth_work.canceled_via` 의 값이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopVia {
    /// 사람의 [그만두기].
    Person,
    /// 소유자·admin 이 아닌 시킨 본인의 [그만두기] — 그 사람이 시킨 일만 취소로 적는다([`ASKED_WORK_SQL`]).
    Requester,
    /// 일을 넘긴 에이전트의 `turn.cancel`(287).
    Delegator,
}

impl StopVia {
    pub const fn code(self) -> &'static str {
        match self {
            StopVia::Person | StopVia::Requester => "turn_stop",
            StopVia::Delegator => "delegator_stop",
        }
    }
}

/// 멈춘 턴의 일에 취소를 적지 못한 까닭 — 측정 [`KIND_CANCEL_UNMARKED`] 의 `detail.branch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmarked {
    /// 일 잇기가 꺼져 있다([`ready`]).
    Off,
    /// 세션에 에이전트·채널·스레드 가운데 하나가 없다.
    NoPlace,
    /// 세션에 원인 글이 없거나 깨졌다.
    NoCause,
    /// 세션과 맞는 임대가 없다.
    NoLease,
    /// 임대에 일이 안 적혀 있다.
    NoWork,
    /// 맞는 임대들이 같은 일을 가리키지 않는다.
    Split,
    /// 그 에이전트가 그 일의 담당이 아니다 — 적지 않는 것이 맞는 경우다.
    NotOwner,
    /// 시킨 본인의 멈춤인데 그 일을 시킨 사람이 아니다 — 적지 않는 것이 맞는 경우다.
    NotAsker,
    /// 읽거나 쓰지 못했다.
    Db,
}

impl Unmarked {
    pub const fn code(self) -> &'static str {
        match self {
            Unmarked::Off => "off",
            Unmarked::NoPlace => "no_place",
            Unmarked::NoCause => "no_cause",
            Unmarked::NoLease => "no_lease",
            Unmarked::NoWork => "no_work",
            Unmarked::Split => "split",
            Unmarked::NotOwner => "not_owner",
            Unmarked::NotAsker => "not_asker",
            Unmarked::Db => "db_error",
        }
    }
}

/// 멘션 턴을 멈췄는데 그 일에 취소를 적지 못한 한 건 — `ref_id` 는 원인 글, `detail.branch` 는 [`Unmarked`], `detail.via` 는 [`StopVia`] 의
/// 코드.
pub const KIND_CANCEL_UNMARKED: &str = "auth_work.cancel_unmarked";

/// 못 적은 한 건의 측정 줄(순수). 깨진 id 는 비운다 — 줄은 남아야 한다.
pub fn unmarked_event(
    agent: &str,
    channel: &str,
    thread: &str,
    cause: &str,
    via: StopVia,
    why: Unmarked,
) -> super::measure::Event {
    let id = |v: &str| super::msg_read::is_uuid(v).then(|| v.to_owned());
    super::measure::Event {
        kind: KIND_CANCEL_UNMARKED,
        account_id: id(agent),
        channel_id: id(channel),
        thread_root_id: id(thread),
        ref_id: id(cause),
        value: Some(1),
        detail: Some(serde_json::json!({ "branch": why.code(), "via": via.code() })),
    }
}

/// `by` 가 `via` 의 길로 멈춘 턴의 일을 취소로 적는다([`STOPPED_TURN_SQL`]). 멈춤 신호가 나간 뒤 부른다. `cause` 는 멈춘 세션의 원인 글이다 —
/// 없거나 임대와 맞지 않으면, 또 그 에이전트가 그 일의 담당이 아니거나 시킨 본인의 멈춤인데 그 일을 시킨 사람이 아니면 아무 일도 취소하지 않는다. 던지지 않는다. 적지 못했으면
/// 까닭을 로그와 측정([`KIND_CANCEL_UNMARKED`])에 남기고 돌려준다. 이미 취소된 일은 적힌 것이다.
pub async fn cancel_turn(
    pool: &sqlx::PgPool,
    agent: &str,
    channel: &str,
    thread: &str,
    cause: &str,
    by: &str,
    via: StopVia,
) -> Option<Unmarked> {
    let why = mark_turn(pool, agent, channel, thread, cause, by, via)
        .await
        .err()?;
    eprintln!("wake origin: stopped turn not marked ({})", why.code());
    super::measure::record(unmarked_event(agent, channel, thread, cause, via, why));
    Some(why)
}

async fn mark_turn(
    pool: &sqlx::PgPool,
    agent: &str,
    channel: &str,
    thread: &str,
    cause: &str,
    by: &str,
    via: StopVia,
) -> Result<(), Unmarked> {
    use super::msg_read::is_uuid;
    if !ready() {
        return Err(Unmarked::Off);
    }
    if ![agent, channel, thread].iter().all(|id| is_uuid(id)) {
        return Err(Unmarked::NoPlace);
    }
    if !is_uuid(cause) {
        return Err(Unmarked::NoCause);
    }
    let mut conn = pool.acquire().await.map_err(|_| Unmarked::Db)?;
    let found = read(
        &mut conn,
        "stopped lease",
        STOPPED_TURN_SQL,
        &[agent, channel, thread, cause],
    )
    .await
    .ok_or(Unmarked::Db)?;
    let work = match found.as_str() {
        "no_lease" => return Err(Unmarked::NoLease),
        "no_work" => return Err(Unmarked::NoWork),
        "split" => return Err(Unmarked::Split),
        w => w,
    };
    let own = read_all(&mut conn, "own", OWN_WORK_SQL, &[work, agent])
        .await
        .ok_or(Unmarked::Db)?;
    if own.is_empty() {
        return Err(Unmarked::NotOwner);
    }
    if via == StopVia::Requester {
        let asked = read_all(&mut conn, "asked", ASKED_WORK_SQL, &[work, agent, by])
            .await
            .ok_or(Unmarked::Db)?;
        if asked.is_empty() {
            return Err(Unmarked::NotAsker);
        }
    }
    cancel(&mut conn, work, by, via.code())
        .await
        .map(|_| ())
        .ok_or(Unmarked::Db)
}

/// 닫는 목적(글 `source`, 그 일 `root`)과 함께 취소할, 카드를 부른 턴(임대 `lease`)의 일 — 견주기만 한다.
async fn goal_turn(
    conn: &mut PgConnection,
    agent: &str,
    source: &str,
    root: Option<&str>,
    lease: &str,
) -> Option<String> {
    let turn = lease_id_work(conn, lease, agent, false).await;
    let (turn_lane, turn) = with_lane(conn, agent, turn).await?;
    let same = match root {
        Some(r) => with_lane(conn, agent, Some(r.to_owned())).await?.0 == turn_lane,
        None => read(conn, "asked by", ASKED_BY_SQL, &[&turn, source, "true"])
            .await
            .is_some(),
    };
    same.then_some(turn)
}

/// 사람 `by` 가 멈춤 카드로 닫은 목적의 일을 취소로 적는다 — 그 목적 글 `source` 가 담당 `agent` 에게 세운 뿌리 일과, 카드를 부른 턴
/// (임대 `lease`)의 일이 같은 갈래면 그것도. 목적의 일이 기록돼 있지 않으면, 그 턴의 일이 목적 글의 스레드에서 그 글쓴이가 시킨 것일 때만
/// 취소한다. 이미 멈춘 목적이어도, 그 스레드에 다른 사람의 글이 있어도 적는다 — [`recalled`] 의 조건을 여기에 걸지 않는다.
/// 카드의 답과 같은 트랜잭션에서, 실제로 닫았을 때만 부른다.
pub async fn cancel_goal(
    conn: &mut PgConnection,
    agent: &str,
    source: &str,
    lease: Option<&str>,
    by: &str,
) {
    let Some(root) = goal_work(conn, agent, Some(source), None).await else {
        return;
    };
    let turn = goal_turn(conn, agent, source, root.as_deref(), lease.unwrap_or("")).await;
    for w in [root, turn].into_iter().flatten() {
        cancel(conn, &w, by, "goal_close").await;
    }
}

/// 일이 취소됐나([`CANCELED_SQL`]) — 자기·조상·뿌리와 이어받은 일을 한 번에 본다. `None` 은 모름이다: 읽는 쪽은 닫는다.
pub async fn canceled(conn: &mut PgConnection, work: &str) -> Option<bool> {
    let v = read_unjitted(conn, "canceled", CANCELED_SQL, &[work]).await?;
    Some(v == "true")
}
