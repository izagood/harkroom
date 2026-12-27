//! 시킨 사람(principal) 잇기 — 임대와 에이전트 글에 새 값을 옆 칸에 적고(마이그레이션 265·276), 스위치가 켜진 갈래는 임대의 값으로 쓴다.
//!
//! - 새 값은 임대를 넣기 **앞**에 한 번만 계산한다([`decide`]). 옆 칸에 적는 값과 스위치가 켜졌을 때 임대에 쓰는 값이 같은 계산이다
//!   ([`effective`]). 스위치가 꺼져 있으면 임대의 값은 골든 `turn_lease_cause` 가 정한 지금 값 그대로다.
//! - 스위치는 둘이다: [`PRINCIPAL_ASK`](super::switches::PRINCIPAL_ASK) 는 `ask`, [`PRINCIPAL_WAKE`](super::switches::PRINCIPAL_WAKE)
//!   는 `wake`·`loop`·`followup` 갈래만 바꾼다. 나머지 갈래는 켜도 지금 값이다(다른 이가 답한 남의 카드로 깬 `call` 만 `ask` 스위치로 비운다).
//! - 켜져 있는데 계산이 실패하면 값을 비운다(모름) — 지금 값으로 떨어지지 않는다.
//! - 새 값이 지금 값과 갈리는 갈래는 다섯이다. 그 밖(사람이 직접 부름·그림 버튼·자동 진행)은 지금 값 그대로(`same`).
//!   - `ask` — 내가 세운 카드의 답으로 깬 턴: 카드를 세운 턴의 값(카드 글에 적힌 값). 답한 이가 그 사람도 에이전트의 소유자도 아니면
//!     비운다(거울·일괄 답·글로 답한 카드도 같다, 답 없이 닫힌 카드는 잇는다). 서버가 세운 멈춤 카드는 쓴 턴이 없어서 그 카드가
//!     가리키는 내 열린 작업에서 읽는다(`loop` 와 같은 식). 남이 세운 카드로 깬 턴(`call`)도 답한 이를 같게 보고, `PRINCIPAL_ASK` 가
//!     켜져 있으면 임대의 값도 비운다([`Decision::other_answered`]).
//!   - `wake` — 내가 건 예약 줄로 깬 턴: 예약을 건 턴의 값(예약 줄에 적힌 값).
//!     서버가 쓰는 예약 줄은 쓴 턴이 없어서 따로 옮겨 적는다: 사용 한도 대기 줄은 한도에 걸린 턴의 임대에서([`stamp_wait_line`],
//!     이미 걸린 줄에 다른 턴이 기대면 [`merge_wait_line`]),
//!     PR 감시 줄은 감시를 걸 때 구독에 적어 둔 값에서([`stamp_watch`]·[`stamp_watch_line`]). 남이 쓴 줄로 깬 턴은 비운다.
//!   - `loop` — 목적 다시 알림 줄로 깬 턴: 그 줄이 가리키는, 같은 스레드의 내 **열린** 작업의 목적 글에서 읽는다.
//!     그 작업에 시킨 사람이 다르거나 모르는 글·카드 답·턴이 섞였으면 비운다([`work_value`]).
//!   - `followup` — 넘긴 일의 결말·소식으로 깬 턴(`delegation_done`·`delegation_update`): 원인 글이 내가 쓴 위임 글이면 그 글에
//!     적힌 값이다. 담당이 쓴 소식 글이면 깨움 행에 찍힌 위임이 하나뿐일 때 그 위임 글의 값이다([`news_value`]). 같은 스레드에 시킨 사람이 다른 일이 여럿 열려 있어도 보고가 온 그 위임의 값만 읽는다.
//!   - `call` — 에이전트가 쓴 글로 깬 턴(위 갈래가 아닐 때): 그 글을 쓴 턴의 값(글에 적힌 값).
//! - 글에 적힌 값은 계산 표지(`shadow_principal_branch`)가 있으면 그림자 칸 그대로다(비었으면 모름). 표지가 없는 글(이 판 전의 글)만
//!   그림자 칸, 없으면 지금 칸을 읽는다([`noted_value`]). 목적 글이 사람 글이면 그 사람이다.
//! - 새 값도 지금 값처럼 살아 있는 사람 계정일 때만 남는다.
//! - 꺼짐: 기동 때 [`SHADOW_PRIVILEGES`] 가 다 있어야 켠다([`enable`]). 칸이 없는 DB·권한이 모자란 역할이면 아무 문장도 돌지 않는다.
//!   켜져 있어도 문장마다 savepoint 로 감싸 실패가 임대 발급·글 쓰기로 번지지 않는다(로그 한 줄).
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 적고 읽는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.shadow_principal_id", "SELECT"),
    ("secret_turn_lease.shadow_principal_id", "UPDATE"),
    ("secret_turn_lease.shadow_principal_branch", "SELECT"),
    ("secret_turn_lease.shadow_principal_branch", "UPDATE"),
    ("message.shadow_principal_id", "SELECT"),
    ("message.shadow_principal_id", "UPDATE"),
    ("message.shadow_principal_branch", "SELECT"),
    ("message.shadow_principal_branch", "UPDATE"),
    ("secret_turn_lease", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("wake", "SELECT"),
    ("work", "SELECT"),
    ("team_delegation", "SELECT"),
    ("work_event.work_id", "SELECT"),
    ("work_event.kind", "SELECT"),
    ("work_event.payload", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];

/// PR 감시 구독에 적고 읽는 데 더 드는 권한(277). 없으면 감시 줄에만 적지 않는다.
pub const WATCH_PRIVILEGES: &[(&str, &str)] = &[
    ("pr_watch_subscriber", "SELECT"),
    ("pr_watch_subscriber.shadow_principal_id", "UPDATE"),
    ("pr_watch_subscriber.shadow_principal_branch", "UPDATE"),
];

/// 갈래 이름 — 임대의 `shadow_principal_branch` 와 측정 줄의 `detail.branch`.
pub const BRANCHES: &[&str] = &["same", "ask", "wake", "loop", "followup", "call"];

static READY: AtomicBool = AtomicBool::new(false);
static WATCH_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`SHADOW_PRIVILEGES`] 와 [`WATCH_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_watch() {
    WATCH_READY.store(true, Ordering::Relaxed);
}

fn watch_ready() -> bool {
    ready() && WATCH_READY.load(Ordering::Relaxed)
}

/// 기동 때 [`SHADOW_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 적을 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// 글 `t` 에 적힌 값 — 계산 표지가 있으면 그 값 그대로(빈 값은 모름), 없으면 옛 글이라 지금 칸까지 본다.
fn noted_value(t: &str) -> String {
    format!(
        "(case when {t}.shadow_principal_branch is not null then {t}.shadow_principal_id \
               else coalesce({t}.shadow_principal_id, {t}.principal_account_id) end)"
    )
}

/// 글 `m`(작성자 `a`)에서 읽는 값 — 사람이 직접 쓴 글이면 그 사람, 에이전트 글이면 글에 적힌 값.
fn source_value(m: &str, a: &str) -> String {
    format!(
        "(case when {a}.kind = 'human' and {m}.kind = 'user' and not ({m}.meta ? 'automation') then {m}.author_id \
          when {a}.kind = 'agent' then {} end)",
        noted_value(m)
    )
}

/// 카드(`ask` = 그 글의 `meta.ask`)의 답이 시킨 사람 `value` 를 그대로 잇게 하는가 — 답이 없거나, 답한 이가 그 사람이거나 에이전트의
/// 소유자 `owner` 일 때만이다. 글로 답해 닫힌 카드(`replied`)는 닫은 이가 답한 이고, 그 뒤 새 카드로 대체됐으면 `repliedBy` 다.
/// 누가 답했는지 모르면 잇지 않는다([`reply_unknown`] 포함).
fn answer_carries(ask: &str, value: &str, owner: &str) -> String {
    format!(
        "(case when {} then false \
               when {ask}->>'answeredWith' is null and {ask}->>'answeredBy' is null \
                 and {ask}->>'repliedBy' is null and {ask}->>'closedReason' is distinct from 'replied' then true \
               else coalesce(coalesce({ask}->>'answeredBy', case when {ask}->>'answeredWith' is null \
                                 then coalesce({ask}->>'repliedBy', {ask}->>'closedBy') end) \
                    in (({value})::text, ({owner})::text), false) end)",
        reply_unknown(ask)
    )
}

/// 카드(`ask`)가 글로 답한 뒤 대체됐는데 답한 이가 안 적혀 있는가 — `repliedBy` 를 남기기 전에 대체된 카드다. 닫은 이는 대체한 쪽이라
/// 답한 이로 읽지 않는다.
pub(super) fn reply_unknown(ask: &str) -> String {
    format!(
        "coalesce({ask}->>'closedReason' = 'superseded' and {ask}->>'replyMessageId' is not null \
           and {ask}->>'repliedBy' is null, false)"
    )
}

/// 에이전트 `$1` 의 열린 작업 `work`(id 글자 식)의 시킨 사람 — 목적 글에서 읽는다. 그 작업에 시킨 사람이 다르거나 모르는 글이
/// 붙었거나, 작업이 선 뒤 그 스레드의 내 카드에 다른 이가 답했거나, 작업이 선 뒤 그 스레드에서 돈 내 턴(임대)의 시킨 사람이 다르거나 모르면
/// 비운다. 내가 쓴 줄은 계산한 것만 견준다(서버가 쓴 줄에는 값이 없다).
fn work_value(work: &str) -> String {
    let (main, routed) = (source_value("os", "oa"), source_value("rm", "ra"));
    let carries = answer_carries("qm.meta->'ask'", &main, "b.owner_id");
    let turn = noted_value("sl");
    format!(
        "(select {main} \
            from work k join message os on os.id = k.source_message_id join account oa on oa.id = os.author_id \
           where k.assignee_account_id = $1::uuid and k.closed_at is null and os.deleted_at is null \
             and k.id::text = {work} and k.channel_id = b.channel_id and k.thread_root_id = b.root_id \
             and os.channel_id = b.channel_id and coalesce(os.thread_root_id, os.id) = k.thread_root_id \
             and not exists (select 1 from work_event we \
                   join message rm on rm.id = (case when we.payload->>'messageId' ~ '^[0-9a-f]{{8}}(-[0-9a-f]{{4}}){{3}}-[0-9a-f]{{12}}$' \
                                                    then (we.payload->>'messageId')::uuid end) \
                   join account ra on ra.id = rm.author_id \
                  where we.work_id = k.id and we.kind = 'message.routed' \
                    and not (rm.author_id = $1::uuid and rm.shadow_principal_branch is null) \
                    and {routed} is distinct from {main}) \
             and not exists (select 1 from secret_turn_lease sl \
                  where sl.agent_id = $1::uuid and sl.thread_root_id = k.thread_root_id and sl.created_at >= k.created_at \
                    and {turn} is distinct from {main}) \
             and not exists (select 1 from message qm \
                  where (qm.thread_root_id = k.thread_root_id or qm.id = k.thread_root_id) \
                    and qm.author_id = $1::uuid and qm.meta ? 'ask' and not {carries} \
                    and (case when coalesce(qm.meta->'ask'->>'answeredAt', qm.meta->'ask'->>'closedAt') ~ '^[0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}T' \
                              then coalesce(qm.meta->'ask'->>'answeredAt', qm.meta->'ask'->>'closedAt')::timestamptz >= k.created_at \
                              else true end)) \
           limit 1)"
    )
}

/// 담당이 쓴 소식 글 `b` 로 깬 에이전트 `$1` 의 값 — 그 깨움 행에 찍힌 위임(`wake.delegation_id`)의 위임 글에 적힌 값이다. 같은 스레드에서
/// 내가 넘긴 위임만 보고, 찍힌 것이 없거나 둘 이상이면 비운다. 소식 글에 적힌 값(담당의 턴)은 쓰지 않는다.
fn news_value() -> String {
    format!(
        "(select {} from message dm where dm.author_id = $1::uuid and dm.deleted_at is null and dm.id = ( \
            select min(nd.message_id::text)::uuid from wake nw join team_delegation nd on nd.id = nw.delegation_id \
             where nw.state <> 'canceled' and nw.account_id = $1::uuid and nw.message_id = b.id \
               and nw.reason = 'delegation_update' and nd.lead_account_id = $1::uuid and nd.thread_root_id = b.root_id \
            having count(distinct nd.id) = 1))",
        noted_value("dm")
    )
}

/// 에이전트 `$1`·원인 글 `$2` 의 갈래와 새 값. 갈래가 null 이면 지금 값 그대로인 갈래다(`same`).
///
/// 갈래를 고르는 순서는 지금 값을 정하는 문장과 같다: 그림 버튼 → 예약·후속 보고 깨움 → 자동 진행 → 내 카드 → 에이전트 글 → 나머지.
/// 원인 글이 카드면 갈래와 상관없이 답한 이를 본다([`answer_carries`]). 남이 세운 카드에 다른 이가 답했으면 갈래가 `call_other` 다.
pub fn shadow_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(build_shadow_sql)
}

fn build_shadow_sql() -> String {
    let (noted, news) = (noted_value("b"), news_value());
    let (stall, looped) = (work_value("b.stall_work"), work_value("b.loop_work"));
    let carries = answer_carries("b.ask", "v.id", "b.owner_id");
    let owner = "(select oc.owner_account_id from agent_config oc where oc.account_id = $1::uuid)";
    let call_carries = answer_carries("m.meta->'ask'", &noted_value("m"), owner);
    format!(
        "select b.branch, \
           (select h.id::text from account h \
             where h.kind = 'human' and h.deleted_at is null and h.disabled_at is null and h.id = v.id and {carries}) as id \
         from (select m.id, m.author_id, m.channel_id, coalesce(m.thread_root_id, m.id) as root_id, \
                      m.shadow_principal_id, m.shadow_principal_branch, m.principal_account_id, \
                      m.meta->'ask' as ask, \
                      {owner} as owner_id, \
                      m.meta->'loopStall'->>'workId' as stall_work, \
                      m.meta->'wake'->'loop'->>'workId' as loop_work, \
                      (case \
                         when m.kind = 'system' and m.meta ?| array['uiAction', 'uiCheck'] then 'press' \
                         when exists (select 1 from wake fw where fw.state <> 'canceled' and fw.account_id = $1::uuid \
                                       and fw.message_id = m.id and fw.reason in ('delegation_done', 'delegation_update', 'delegation_followup')) \
                           then 'followup' \
                         when exists (select 1 from wake lw where lw.state <> 'canceled' and lw.account_id = $1::uuid \
                                       and lw.message_id = m.id and lw.reason = 'wake') \
                           then (case when m.author_id <> $1::uuid then 'wake_other' \
                                      when m.meta->'wake' ? 'loop' then 'loop' else 'wake' end) \
                         when m.kind = 'system' and m.meta ? 'planAuto' then null \
                         when m.meta ? 'ask' and m.author_id = $1::uuid then 'ask' \
                         when m.meta ? 'ask' and not {call_carries} \
                              and exists (select 1 from account ca where ca.id = m.author_id and ca.kind = 'agent') then 'call_other' \
                         when exists (select 1 from account ca where ca.id = m.author_id and ca.kind = 'agent') then 'call' \
                         else null end) as branch \
                 from message m where m.id = $2::uuid and m.deleted_at is null) b \
         cross join lateral (select (case b.branch \
               when 'ask' then (case when b.stall_work is null then {noted} else {stall} end) \
               when 'wake' then {noted} \
               when 'call' then {noted} \
               when 'loop' then {looped} \
               when 'followup' then (case when b.author_id = $1::uuid then {noted} else {news} end) \
               end) as id) v"
    )
}

/// 임대 `$1` 의 그림자 칸에 새 값 `$2` 와 갈래 `$3` 을 적는다.
pub const LEASE_STAMP_SQL: &str = "update secret_turn_lease set shadow_principal_id = $2::uuid, shadow_principal_branch = $3 \
      where id = $1::uuid";

/// 에이전트 `$1` 이 원인 `$2` 로 받은 살아 있는(`$3` 시각) 임대의 새 값과 갈래 — 그 턴이 쓰는 글의 INSERT 에 싣는다. 계산하지 않은
/// 임대는 0줄이고, 계산했는데 빈 값이면 갈래만 있다.
pub const POST_VALUE_SQL: &str = "select l.shadow_principal_id::text, l.shadow_principal_branch from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.ended_at is null \
        and l.expires_at > $3::timestamptz and l.shadow_principal_branch is not null \
      order by l.created_at desc limit 1";

/// 서버가 세운 사용 한도 대기 줄 `$1` 에, 한도에 걸린 턴(에이전트 `$2`·원인 글 `$3`)의 가장 새 임대 값을 옮겨 적는다. 실패를 알릴 때는
/// 그 턴의 임대가 막 끝났을 수 있어서 끝난 지 10분까지 본다. 줄과 같은 채널·스레드의 임대만이다.
pub const WAIT_LINE_STAMP_SQL: &str = "update message m set shadow_principal_id = x.id, shadow_principal_branch = x.branch \
       from (select l.shadow_principal_id as id, l.shadow_principal_branch as branch, l.channel_id, l.thread_root_id, l.ended_at \
               from secret_turn_lease l where l.agent_id = $2::uuid and l.cause_message_id = $3::uuid \
              order by l.created_at desc limit 1) x \
      where m.id = $1::uuid and m.author_id = $2::uuid and x.branch is not null \
        and m.channel_id = x.channel_id and m.thread_root_id = x.thread_root_id \
        and (x.ended_at is null or x.ended_at > now() - interval '10 minutes')";

/// 에이전트 `$1` 의 스레드 `$2` 에 이미 걸려 있는 사용 한도 대기 줄에 원인 글 `$3` 의 턴도 기대게 됐을 때 — 그 턴의 값(읽는 조건은
/// [`WAIT_LINE_STAMP_SQL`] 과 같다)이 줄의 값과 다르거나 모르면 비우고 표지만 남긴다.
pub const WAIT_LINE_MERGE_SQL: &str = "update message m set shadow_principal_id = null, \
            shadow_principal_branch = coalesce(m.shadow_principal_branch, 'wake') \
       from agent_wake k \
      where k.message_id = m.id and k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
        and m.author_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait' \
        and not coalesce(m.shadow_principal_id = (select x.id \
              from (select l.shadow_principal_id as id, l.shadow_principal_branch as branch, l.channel_id, l.thread_root_id, l.ended_at \
                      from secret_turn_lease l where l.agent_id = $1::uuid and l.cause_message_id = $3::uuid \
                     order by l.created_at desc limit 1) x \
             where x.branch is not null and x.channel_id = m.channel_id and x.thread_root_id = $2::uuid \
               and (x.ended_at is null or x.ended_at > now() - interval '10 minutes')), false)";

/// 구독 (감시 `$1`, 에이전트 `$2`, 스레드 `$3`)에 감시를 건 턴의 값을 적는다 — 원인 글 `$4` 로 받은 살아 있는 임대에서, 원인 글이 없으면 임대
/// `$5` 에서. 이미 있던 구독(`$6` 거짓)은 적힌 값과 같을 때만 남는다. 다르거나 어느 쪽이든 모르면 비우고 표지만 남긴다.
pub const WATCH_STAMP_SQL: &str = "update pr_watch_subscriber s set \
            shadow_principal_id = case when $6::bool or s.shadow_principal_id = x.id then x.id end, \
            shadow_principal_branch = coalesce(x.branch, s.shadow_principal_branch, 'wake') \
       from (select 1) one left join lateral (select l.shadow_principal_id as id, l.shadow_principal_branch as branch \
               from secret_turn_lease l \
              where l.agent_id = $2::uuid and l.ended_at is null and l.expires_at > now() \
                and (case when $4::uuid is not null then l.cause_message_id = $4::uuid else l.id = $5::uuid end) \
              order by l.created_at desc limit 1) x on true \
      where s.watch_id = $1::uuid and s.account_id = $2::uuid and s.thread_root_id = $3::uuid";

/// 구독 (감시 `$2`, 에이전트 `$3`, 스레드 `$4`)에 적어 둔 값을 감시 줄 `$1` 로 옮긴다. 계산하지 않은 구독은 0줄.
pub const WATCH_LINE_STAMP_SQL: &str = "update message m set shadow_principal_id = s.shadow_principal_id, \
            shadow_principal_branch = s.shadow_principal_branch \
       from pr_watch_subscriber s \
      where m.id = $1::uuid and m.author_id = $3::uuid and s.watch_id = $2::uuid and s.account_id = $3::uuid \
        and s.thread_root_id = $4::uuid and s.shadow_principal_branch is not null";

/// 그림자 칸이 찬 임대 가운데 임대의 값과 다른 줄 수 — 갈래별. `$1` 시각 뒤에 낸 임대만. 스위치가 켜진 갈래는 두 칸이 같아서 0 이다 —
/// 켠 뒤에 골든의 값과 갈린 수는 측정 줄(`principal.shadow`)의 `differs` 로 센다.
pub const COUNT_SQL: &str = "select shadow_principal_branch as branch, count(*)::int8 as leases, \
            count(*) filter (where shadow_principal_id is distinct from principal_account_id)::int8 as differ \
       from secret_turn_lease \
      where shadow_principal_branch is not null and created_at > $1::timestamptz \
      group by 1 order by 1";

/// 임대 하나의 계산 — 갈래와 새 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub branch: &'static str,
    pub value: Option<String>,
    /// 남이 세운 카드로 깬 턴인데 답한 이가 카드에 적힌 시킨 사람도 소유자도 아니다(모름 포함).
    pub other_answered: bool,
    /// 에이전트가 부른 턴인데 부른 글에서 계산한 값과 지금 값이 다르다(한쪽만 빈 것 포함).
    pub call_differs: bool,
}

impl Decision {
    /// [`shadow_sql`] 의 줄과 지금 값에서.
    pub fn read(branch: Option<&str>, computed: Option<String>, current: Option<&str>) -> Decision {
        let other_answered = branch == Some("call_other");
        let (branch, value) = if other_answered {
            ("call", None)
        } else {
            resolve(branch, computed, current)
        };
        let call_differs = branch == "call" && value.as_deref() != current;
        Decision {
            branch,
            value,
            other_answered,
            call_differs,
        }
    }
}

/// [`decide`] 의 결말.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decided {
    /// 꺼져 있다(칸·권한 없음) — 지금 값 그대로다.
    Off,
    /// 켜져 있는데 못 읽었다.
    Failed,
    Known(Decision),
}

/// 어느 갈래의 새 값을 임대에 쓰나(스위치).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Apply {
    pub ask: bool,
    pub wake: bool,
    /// 그 값이 시험 범위 줄에서 왔는가 — 측정 줄의 시험 표지에만 쓴다.
    pub ask_trial: bool,
    pub wake_trial: bool,
    /// 두 스위치 가운데 하나라도 어느 에이전트에게 시험 중인가. 그동안은 켜지 않은 에이전트도 다른 이가 답한 남의 카드에서 값을 잇지 않는다.
    pub trial_open: bool,
}

impl Apply {
    /// 이 에이전트의 임대에 켜진 것. 시험 범위는 임대를 받는 에이전트 계정이다.
    pub fn for_agent(agent_id: &str) -> Apply {
        use super::switches::{PRINCIPAL_ASK, PRINCIPAL_WAKE, read_traced, trial_open};
        let ask = read_traced(&PRINCIPAL_ASK, Some(agent_id));
        let wake = read_traced(&PRINCIPAL_WAKE, Some(agent_id));
        Apply {
            ask: ask.value == "on",
            wake: wake.value == "on",
            ask_trial: ask.trial,
            wake_trial: wake.trial,
            trial_open: trial_open(&PRINCIPAL_ASK) || trial_open(&PRINCIPAL_WAKE),
        }
    }

    /// 다른 이가 답한 남의 카드로 깬 턴을 비우는가.
    fn guards_cards(self) -> bool {
        self.ask || self.trial_open
    }

    /// 새 값을 읽어야 하는가 — 켜진 갈래가 있거나 카드를 본다.
    pub fn reads(self) -> bool {
        self.any() || self.trial_open
    }

    /// 이 임대의 값을 정한 스위치가 켜져 있으면 그 값이 시험 범위 줄에서 왔는가. 스위치와 무관한 임대는 `None`.
    pub fn ruled_by(self, d: &Decision) -> Option<bool> {
        if self.covers(d.branch) {
            return Some(if d.branch == "ask" {
                self.ask_trial
            } else {
                self.wake_trial
            });
        }
        (self.ask && (d.other_answered || d.call_differs)).then_some(self.ask_trial)
    }

    /// 켜진 갈래가 하나라도 있는가.
    pub fn any(self) -> bool {
        self.ask || self.wake
    }

    fn covers(self, branch: &str) -> bool {
        match branch {
            "ask" => self.ask,
            "wake" | "loop" | "followup" => self.wake,
            _ => false,
        }
    }
}

/// 임대에 적을 값(순수) — 켜진 갈래면 새 값(빈 값 포함), 아니면 지금 값. 다른 이가 답한 카드로 깬 `call` 과, 부른 글에서 계산한
/// 값이 지금 값과 다른 `call` 은 카드 답 스위치가 켜져 있으면 비운다. 켜진 것이 있는데 계산을 못 했으면 비운다.
pub fn effective(decided: &Decided, apply: Apply, current: Option<&str>) -> Option<String> {
    match decided {
        Decided::Known(d) if apply.covers(d.branch) => d.value.clone(),
        Decided::Known(d) if apply.guards_cards() && d.other_answered => None,
        Decided::Known(d) if apply.ask && d.call_differs => None,
        Decided::Failed if apply.any() => None,
        _ => current.map(str::to_owned),
    }
}

/// 스위치가 정한 임대에서 지금 값 `current` 가 임대에 쓴 값 `used` 로 어떻게 바뀌었나(순수) — 측정 줄의 `detail.step` 뒷말.
pub fn change(current: Option<&str>, used: Option<&str>) -> &'static str {
    match (current, used) {
        (None, None) => "empty",
        (None, Some(_)) => "filled",
        (Some(_), None) => "emptied",
        (Some(a), Some(b)) if a == b => "kept",
        _ => "moved",
    }
}

/// 갈래 글자와 계산한 값, 지금 값 → (적을 갈래, 적을 값)(순수). 갈래가 없거나 모르는 글자면 지금 값 그대로(`same`)다 —
/// 내 것이 아닌 예약 줄(`wake_other`)은 이을 턴을 모르므로 지금처럼 비운다. 그림 버튼·체크 목록 줄(`press`)은 임대의 지금 값은 그대로 두고
/// 이을 값만 비운다.
pub fn resolve(
    branch: Option<&str>,
    computed: Option<String>,
    current: Option<&str>,
) -> (&'static str, Option<String>) {
    match branch {
        Some("wake_other") => ("wake", None),
        Some("press") => ("same", None),
        Some(b) => match BRANCHES.iter().find(|k| **k == b && b != "same") {
            Some(k) => (k, computed),
            None => ("same", current.map(str::to_owned)),
        },
        None => ("same", current.map(str::to_owned)),
    }
}

/// 원인 글로 깰 턴의 갈래와 새 값을 읽는다 — 임대를 넣기 앞에 한 번. `current` 는 지금 문장이 정한 값이다. 읽기만 하고, 실패는 저장점
/// 안에 가둔다.
pub async fn decide(
    conn: &mut PgConnection,
    agent_id: &str,
    cause_message_id: &str,
    current: Option<&str>,
) -> Decided {
    use sqlx::Connection;
    if !ready() {
        return Decided::Off;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: read skipped (savepoint)");
        return Decided::Failed;
    };
    let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(shadow_sql())
        .bind(agent_id)
        .bind(cause_message_id)
        .fetch_optional(&mut *sp)
        .await;
    match row {
        Ok(Some((branch, computed))) => {
            if sp.commit().await.is_err() {
                eprintln!("principal shadow: read skipped (release)");
                return Decided::Failed;
            }
            Decided::Known(Decision::read(branch.as_deref(), computed, current))
        }
        Ok(None) => {
            let _ = sp.rollback().await;
            Decided::Failed
        }
        Err(e) => {
            eprintln!(
                "principal shadow: read skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            Decided::Failed
        }
    }
}

/// 갓 낸 임대 `lease_id` 의 그림자 칸에 [`decide`] 의 값을 적는다. 적었으면 `true`. 실패해도 임대는 나간다(저장점).
pub async fn stamp_lease(conn: &mut PgConnection, lease_id: &str, d: &Decision) -> bool {
    use sqlx::Connection;
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: lease skipped (savepoint)");
        return false;
    };
    let r = sqlx::query(LEASE_STAMP_SQL)
        .bind(lease_id)
        .bind(d.value.as_deref())
        .bind(d.branch)
        .execute(&mut *sp)
        .await;
    match r {
        Ok(_) => {
            let ok = sp.commit().await.is_ok();
            if !ok {
                eprintln!("principal shadow: lease skipped (release)");
            }
            ok
        }
        Err(e) => {
            eprintln!(
                "principal shadow: lease skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            false
        }
    }
}

/// 에이전트 글에 실을 그 턴 임대의 (새 값, 갈래). 꺼져 있거나 계산하지 않은 임대거나 못 읽으면 `None` — 글 쓰기는 이어진다(저장점).
pub async fn read_post(
    conn: &mut PgConnection,
    agent_id: &str,
    cause_message_id: &str,
    now_iso: &str,
) -> Option<(Option<String>, String)> {
    use sqlx::Connection;
    if !ready() {
        return None;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: post skipped (savepoint)");
        return None;
    };
    let r = sqlx::query_as::<_, (Option<String>, String)>(POST_VALUE_SQL)
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(now_iso)
        .fetch_optional(&mut *sp)
        .await;
    match r {
        Ok(v) => {
            if sp.commit().await.is_err() {
                eprintln!("principal shadow: post skipped (release)");
                return None;
            }
            v
        }
        Err(e) => {
            eprintln!(
                "principal shadow: post skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 저장점 안에서 한 문장 — 실패는 로그 한 줄로 삼키고 그 문장만 되돌린다.
async fn guarded(
    conn: &mut PgConnection,
    what: &str,
    q: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
) {
    use sqlx::Connection;
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: {what} skipped (savepoint)");
        return;
    };
    match q.execute(&mut *sp).await {
        Ok(_) => {
            if sp.commit().await.is_err() {
                eprintln!("principal shadow: {what} skipped (release)");
            }
        }
        Err(e) => {
            eprintln!(
                "principal shadow: {what} skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
        }
    }
}

/// 사용 한도 대기 줄에 한도에 걸린 턴의 값을 적는다. 꺼져 있거나 원인 글을 모르면 아무것도 하지 않는다 — 그 줄로 깬 턴은 빈 값이다.
pub async fn stamp_wait_line(
    conn: &mut PgConnection,
    line_id: &str,
    agent_id: &str,
    cause_message_id: Option<&str>,
) {
    let Some(cause) = cause_message_id.filter(|_| ready()) else {
        return;
    };
    let q = sqlx::query(WAIT_LINE_STAMP_SQL)
        .bind(line_id)
        .bind(agent_id)
        .bind(cause);
    guarded(conn, "wait line", q).await;
}

/// 이미 걸려 있는 사용 한도 대기 줄에 이 턴도 기댄다 — 줄의 값이 이 턴의 값과 다르거나 모르면 비운다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn merge_wait_line(
    conn: &mut PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    cause_message_id: Option<&str>,
) {
    if !ready() {
        return;
    }
    let q = sqlx::query(WAIT_LINE_MERGE_SQL)
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(cause_message_id);
    guarded(conn, "wait line merge", q).await;
}

/// 감시를 건 턴 — 원인 글(도구로 건 감시)이나 임대(머지 래퍼가 건 큐 감시)로 찾는다.
#[derive(Debug, Clone, Copy)]
pub enum WatchTurn<'a> {
    Cause(&'a str),
    Lease(&'a str),
}

/// PR 감시 구독에 감시를 건 턴의 값을 적는다. `fresh` 는 구독 행을 방금 넣었는가다. 턴을 모르면 빈 값과 표지를 적는다.
/// 꺼져 있으면 아무것도 하지 않는다.
pub async fn stamp_watch(
    conn: &mut PgConnection,
    watch_id: &str,
    agent_id: &str,
    thread_root_id: &str,
    turn: Option<WatchTurn<'_>>,
    fresh: bool,
) {
    if !watch_ready() {
        return;
    }
    let (cause, lease) = match turn {
        Some(WatchTurn::Cause(c)) => (Some(c), None),
        Some(WatchTurn::Lease(l)) => (None, Some(l)),
        None => (None, None),
    };
    let q = sqlx::query(WATCH_STAMP_SQL)
        .bind(watch_id)
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(cause)
        .bind(lease)
        .bind(fresh);
    guarded(conn, "watch", q).await;
}

/// 구독에 적어 둔 값을 감시 줄로 옮긴다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn stamp_watch_line(
    conn: &mut PgConnection,
    line_id: &str,
    watch_id: &str,
    agent_id: &str,
    thread_root_id: &str,
) {
    if !watch_ready() {
        return;
    }
    let q = sqlx::query(WATCH_LINE_STAMP_SQL)
        .bind(line_id)
        .bind(watch_id)
        .bind(agent_id)
        .bind(thread_root_id);
    guarded(conn, "watch line", q).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_branches_keep_the_current_value() {
        assert_eq!(
            resolve(None, Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
        assert_eq!(resolve(None, None, None), ("same", None));
        // 모르는 글자는 지금 값 그대로다.
        assert_eq!(
            resolve(Some("other"), Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
        assert_eq!(
            resolve(Some("same"), Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
    }

    #[test]
    fn carried_branches_take_the_computed_value_even_when_empty() {
        for b in ["ask", "wake", "loop", "followup", "call"] {
            assert_eq!(
                resolve(Some(b), Some("x".into()), Some("a")),
                (b, Some("x".into()))
            );
            assert_eq!(resolve(Some(b), None, Some("a")), (b, None));
        }
        // 남이 쓴 예약 줄은 이을 턴을 모른다 — 비운다.
        assert_eq!(
            resolve(Some("wake_other"), Some("x".into()), None),
            ("wake", None)
        );
        // 버튼을 누른 것은 말이 아니다 — 이을 값만 비운다.
        assert_eq!(
            resolve(Some("press"), Some("x".into()), Some("a")),
            ("same", None)
        );
    }

    /// 다른 이가 답한 남의 카드 — 갈래는 `call` 이고 비운다.
    #[test]
    fn a_call_from_a_card_someone_else_answered_is_empty() {
        let d = Decision::read(Some("call_other"), Some("x".into()), Some("a"));
        assert_eq!((d.branch, d.value.as_deref()), ("call", None));
        assert!(d.other_answered);
        assert!(!Decision::read(Some("call"), None, Some("a")).other_answered);
    }

    /// 부른 글의 두 값이 다르면 카드 답 스위치가 켜졌을 때만 임대를 비운다. 옆 칸의 값은 그대로 남는다.
    #[test]
    fn a_call_whose_two_values_differ_is_empty() {
        let (ask, wake) = (
            Apply {
                ask: true,
                ..Apply::default()
            },
            Apply {
                wake: true,
                ..Apply::default()
            },
        );
        for (computed, now, want) in [
            (Some("a"), Some("a"), Some("a")),
            (Some("b"), Some("a"), None),
            (None, Some("a"), None),
            (Some("a"), None, None),
            (None, None, None),
        ] {
            let d = Decision::read(Some("call"), computed.map(str::to_owned), now);
            assert_eq!(d.value.as_deref(), computed);
            let d = Decided::Known(d);
            assert_eq!(effective(&d, ask, now).as_deref(), want);
            assert_eq!(effective(&d, wake, now).as_deref(), now);
            assert_eq!(effective(&d, Apply::default(), now).as_deref(), now);
        }
        let same = Decision::read(Some("press"), None, Some("a"));
        assert!(!same.call_differs);
    }

    /// 시험이 열려 있는 동안은 켜지 않은 에이전트도 다른 이가 답한 남의 카드에서 값을 잇지 않는다. 그 밖의 임대는 지금 값 그대로다.
    #[test]
    fn an_open_trial_only_guards_cards_for_the_others() {
        let guard = Apply {
            trial_open: true,
            ..Apply::default()
        };
        let card = Decided::Known(Decision::read(Some("call_other"), None, Some("a")));
        assert_eq!(effective(&card, guard, Some("a")), None);
        for b in ["ask", "wake", "loop", "followup", "call"] {
            let d = Decided::Known(Decision::read(Some(b), Some("b".into()), Some("a")));
            assert_eq!(effective(&d, guard, Some("a")).as_deref(), Some("a"), "{b}");
        }
        assert_eq!(
            effective(&Decided::Failed, guard, Some("a")).as_deref(),
            Some("a")
        );
        assert!(guard.reads() && !guard.any() && !Apply::default().reads());
    }

    /// 시험 표지는 그 임대의 값을 정한 스위치에서만 온다.
    #[test]
    fn the_trial_mark_follows_the_switch_that_ruled_the_lease() {
        let ask = Apply {
            ask: true,
            ask_trial: true,
            wake: true,
            ..Apply::default()
        };
        let read =
            |b: &str, v: Option<&str>| Decision::read(Some(b), v.map(str::to_owned), Some("a"));
        assert_eq!(ask.ruled_by(&read("ask", None)), Some(true));
        assert_eq!(ask.ruled_by(&read("call_other", None)), Some(true));
        assert_eq!(ask.ruled_by(&read("call", Some("b"))), Some(true));
        assert_eq!(ask.ruled_by(&read("call", Some("a"))), None);
        assert_eq!(ask.ruled_by(&read("press", None)), None);
        for b in ["wake", "loop", "followup"] {
            assert_eq!(ask.ruled_by(&read(b, None)), Some(false), "{b}");
        }
        assert_eq!(Apply::default().ruled_by(&read("ask", None)), None);
        for (now, used, want) in [
            (None, None, "empty"),
            (None, Some("a"), "filled"),
            (Some("a"), None, "emptied"),
            (Some("a"), Some("a"), "kept"),
            (Some("a"), Some("b"), "moved"),
        ] {
            assert_eq!(change(now, used), want);
        }
    }

    #[test]
    fn statements_only_touch_the_shadow_columns() {
        let col = concat!("principal_", "account_id");
        for sql in [
            LEASE_STAMP_SQL,
            WAIT_LINE_STAMP_SQL,
            WAIT_LINE_MERGE_SQL,
            WATCH_LINE_STAMP_SQL,
            WATCH_STAMP_SQL,
        ] {
            assert!(sql.starts_with("update "), "{sql}");
            assert!(!sql.contains(&format!("set {col}")), "{sql}");
            assert!(!sql.contains(&format!(", {col} =")), "{sql}");
            assert!(sql.contains("set shadow_principal_id = "), "{sql}");
        }
        let read = shadow_sql();
        assert!(read.starts_with("select "));
        for w in ["insert ", "update ", "delete ", "for update"] {
            assert!(!read.contains(w), "{w}");
        }
        assert!(COUNT_SQL.starts_with("select "));
    }

    #[test]
    fn value_is_read_from_rows_and_must_be_a_live_human() {
        let read = shadow_sql();
        // 값은 요청 인자가 아니라 글·작업에서 온다 — 인자는 에이전트와 원인 글 둘뿐이다.
        assert!(read.contains("$1::uuid") && read.contains("$2::uuid"));
        assert!(!read.contains("$3"));
        assert!(
            read.contains("h.kind = 'human' and h.deleted_at is null and h.disabled_at is null")
        );
        // 닫힌 깨움은 세지 않는다.
        assert_eq!(read.matches("state <> 'canceled'").count(), 3);
        // 옮겨 적기는 살아 있는 임대에서만, 계산한 임대에서만.
        assert!(POST_VALUE_SQL.contains("l.ended_at is null"));
        assert!(POST_VALUE_SQL.contains("l.shadow_principal_branch is not null"));
    }

    /// 계산한 글은 그 값 그대로 읽는다 — 비었으면 모름이고 지금 칸으로 떨어지지 않는다. 글에서 읽는 자리는 모두 같은 식이다.
    #[test]
    fn a_computed_empty_value_never_falls_back_to_the_current_column() {
        let read = shadow_sql();
        for t in ["b", "os", "rm", "sl", "m", "dm"] {
            assert!(read.contains(&noted_value(t)), "{t}");
        }
        let mut rest = read.to_owned();
        for t in ["b", "os", "rm", "sl", "m", "dm"] {
            rest = rest.replace(&noted_value(t), "");
        }
        assert!(!rest.contains("coalesce(b.shadow") && !rest.contains("coalesce(os.shadow"));
        assert!(!rest.contains("os.principal_") && !rest.contains("rm.principal_"));
        // 옮겨 적기는 빈 값도 갈래와 함께 적는다.
        assert!(
            POST_VALUE_SQL
                .starts_with("select l.shadow_principal_id::text, l.shadow_principal_branch ")
        );
        assert!(!POST_VALUE_SQL.contains("l.shadow_principal_id is not null"));
    }

    /// 갈래를 고르는 순서가 지금 값을 정하는 골든과 같다 — 한쪽만 바뀌면 여기서 깨진다.
    #[test]
    fn branches_are_picked_in_the_same_order_as_the_current_statement() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).unwrap();
        let golden = v["turn_lease_cause"].as_str().unwrap();
        let golden = &golden[golden.find("(case\n").expect("principal case")
            ..golden.find("as \"principalId\"").expect("principal end")];
        let order = |sql: &str, marks: &[&str]| {
            let mut last = 0;
            for m in marks {
                let at = sql[last..].find(m).unwrap_or_else(|| panic!("{m}")) + last;
                last = at + m.len();
            }
        };
        order(
            golden,
            &[
                "when m.kind = 'system' and m.meta ?| array['uiAction', 'uiCheck']",
                "iw.reason in ('wake', 'delegation_followup')) then null",
                "when m.kind = 'system' and m.meta ? 'planAuto'",
                "when m.meta ? 'ask' and m.author_id = i.account_id",
                "when a.kind = 'human' and m.kind = 'user'",
                "when a.kind = 'agent' then m.principal_account_id",
                "else null end)",
            ],
        );
        assert_eq!(golden.matches("\n  when ").count(), 6);
        let read = shadow_sql();
        let read = &read[read.find("(case when m.kind").expect("branch case")..];
        order(
            read,
            &[
                "when m.kind = 'system' and m.meta ?| array['uiAction', 'uiCheck'] then 'press'",
                "'delegation_followup')) then 'followup'",
                "lw.reason = 'wake')",
                "when m.kind = 'system' and m.meta ? 'planAuto' then null",
                "when m.meta ? 'ask' and m.author_id = $1::uuid then 'ask'",
                "ca.kind = 'agent') then 'call'",
                "else null end) as branch",
            ],
        );
    }

    /// 스위치가 켜진 갈래만 새 값을 쓴다. 비었으면 빈 채로 쓰고, 못 읽었으면 비운다.
    #[test]
    fn only_switched_branches_use_the_new_value() {
        let known = |branch, value: Option<&str>| {
            Decided::Known(Decision {
                branch,
                value: value.map(str::to_owned),
                other_answered: false,
                call_differs: false,
            })
        };
        let off = Apply::default();
        let ask = Apply { ask: true, ..off };
        let wake = Apply { wake: true, ..off };
        let now = Some("now");
        assert_eq!(
            effective(&known("ask", Some("new")), off, now).as_deref(),
            now
        );
        assert_eq!(
            effective(&known("ask", Some("new")), ask, now).as_deref(),
            Some("new")
        );
        assert_eq!(effective(&known("ask", None), ask, now), None);
        for b in ["same", "wake", "loop", "followup", "call"] {
            assert_eq!(
                effective(&known(b, Some("new")), ask, now).as_deref(),
                now,
                "{b}"
            );
        }
        for b in ["wake", "loop", "followup"] {
            assert_eq!(
                effective(&known(b, Some("new")), wake, now).as_deref(),
                Some("new"),
                "{b}"
            );
            assert_eq!(effective(&known(b, None), wake, now), None, "{b}");
        }
        for b in ["same", "ask", "call"] {
            assert_eq!(
                effective(&known(b, Some("new")), wake, now).as_deref(),
                now,
                "{b}"
            );
        }
        let other = Decided::Known(Decision::read(Some("call_other"), None, now));
        assert_eq!(effective(&other, ask, now), None);
        assert_eq!(effective(&other, wake, now).as_deref(), now);
        assert_eq!(effective(&other, off, now).as_deref(), now);
        assert_eq!(effective(&Decided::Failed, wake, now), None);
        assert_eq!(effective(&Decided::Failed, ask, now), None);
        assert_eq!(effective(&Decided::Failed, off, now).as_deref(), now);
        assert_eq!(effective(&Decided::Off, ask, now).as_deref(), now);
    }

    #[test]
    fn off_until_enabled_privileges_cover_both_tables() {
        for t in [
            "secret_turn_lease.shadow_principal_id",
            "secret_turn_lease.shadow_principal_branch",
            "message.shadow_principal_id",
            "message.shadow_principal_branch",
        ] {
            assert!(SHADOW_PRIVILEGES.contains(&(t, "UPDATE")), "{t}");
        }
    }
}
