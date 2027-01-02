//! I2a 잡은 기록 — 오퍼레이터가 작업 판(`work`)에서 「내가 돌릴 수 있는 가장 앞 작업」을 한 문장으로 잡고, 임대를 갱신하고, 놓는다.
//! 표는 `work_claim`(마이그레이션 194)이고 작업마다 한 줄이다.
//!
//! - **자격은 문장이 판정한다.** 그 작업의 담당 에이전트가 이 오퍼레이터의 허용 표(`agent_operator_allow`)에 있고, 오퍼레이터가
//!   회수되지 않았고, 개인 자격증명 에이전트면 기기 소유자가 에이전트 소유자와 같아야 한다(`device_allow` 의 읽기 판정과 같은 규칙).
//!   그리고 그 기기가 그 에이전트의 배정(`agent_assignment`)이어야 한다 — 추가 기기 줄만으로는 잡지 못한다.
//!   부르는 쪽이 넘긴 값으로 자격을 넓힐 수 없다 — `agents` 인자는 후보를 **좁히기만** 한다.
//! - **잡을 수 있는 작업**: 담당이 있고, 안 닫혔고(`open`·`running`·`waiting` — 턴이 서면 뿌리가 `running` 이 되므로 `open` 만 보면
//!   두 번째 글부터 못 잡는다. 다만 `running`·`waiting` 은 **안 닫힌 하위 작업이 없을 때만** 후보다 — 조각으로 쪼개져 조각이 도는 동안의
//!   부모는 잡지 않는다), 살아 있는 줄이 없고, 앞 작업(`after_work_id`)이 닫혔고, 같은 뿌리에서
//!   경로가 겹치는 작업을 누가 쥐고 있지 않다. 담당이 빈 작업(누가 돌릴지 정해지지 않은 과제)은 이 단계에서 잡지 않는다.
//! - **순서**: 사람이 시킨 작업 먼저, 그다음 만든 시각.
//! - **뿌리마다 한 줄로 선다.** 경로 겹침은 「다른 줄」을 보는 조건이라 행 잠금만으로는 두 쪽이 서로의 아직 안 적힌 줄을 못 본다.
//!   그래서 후보를 고른 뒤 그 뿌리의 잠금(트랜잭션 advisory lock)을 쥐고, 그 안에서 조건을 다시 보며 적는다.
//! - **펜싱**: 잡을 때 받은 횟수(`attempts`)가 그 임대의 이름이다. 갱신·놓기·턴 적기는 그 횟수가 지금 줄과 같을 때만 닿는다 —
//!   임대가 끝난 뒤 같은 기기가 다시 잡았더라도 옛 임대를 쥔 쪽은 새 줄을 건드리지 못한다.
//! - **갱신도 자격을 다시 본다**: 허용 표·회수·개인 자격증명 규칙이 잡을 때와 같다. 자격을 잃으면 갱신이 끊겨 임대가 끝난다.
//!   작업이 닫혔거나 담당이 바뀌어도 갱신이 끊긴다.
//! - **임대**: 잡을 때 만료 시각을 적고, 오퍼레이터가 자기가 아직 쥔 작업 목록으로 묶어서 갱신한다([`renew`]). 갱신이 끊기면 만료되고
//!   다음에 잡는 쪽이 같은 줄을 덮어쓴다(`attempts` 가 하나 오른다). 치우는 일꾼은 없다.
//! - 이 모듈은 `work.state` 를 바꾸지 않고 `work_event` 도 적지 않는다 — 상태를 옮기는 일은 잡는 쪽을 잇는 단계가 정한다.
//! - **잡은 줄은 권한의 근거가 아니다.** `work_claim` 을 권한·순서·머지 같은 판정을 **여는** 근거로 읽는 코드를 두지 않는다 — 누가
//!   무엇을 할 수 있는지는 지금처럼 허용 표와 각 길의 문지기가 정한다. 작업 상태가 정본이 되기 전에는 이 줄이 「그 일이 돌고 있다」는
//!   뜻도 아니다. 읽는 곳은 하나다: 턴 임대의 기기 넘김(V10b, [`super::turn_lease::HANDOVER_CLAIM_SQL`])이 **좁히는 조건으로만**
//!   읽는다 — 줄이 없거나 못 읽으면 거절이고, 줄이 있다고 열리는 길은 없다. 이 한 곳을 근거로 선을 더 넘지 않는다.
//!   그 밖에 잡은 줄 그림자(C1, [`super::claim_basis`])가 임대를 낸 뒤 **기록만 하려고** 읽는다 — 그 읽기는 어떤 판정에도 닿지 않는다.
//!   같은 모듈의 문지기(C3, `HARKROOM_CLAIM_BASIS=enforce`, 기본 꺼짐)는 턴 임대 발급에서 넘김과 같은 방향으로만 읽는다: 다른 판정을
//!   다 지난 물음에 **거절을 더할 뿐**이고(기본 규칙은 「다른 기기가 그 줄을 쥠」), 줄이 있다고 통과시키는 자리는 없다. 못 읽으면
//!   거절하지 않는다 — 넘김과 달리 이 길은 평소의 모든 턴이 지나므로, 읽기 실패가 권한을 넓히지 않는 한 턴을 세우지 않는 쪽을 골랐다.
//! - **좁히지 않은 잡기(pull, I2d)**: [`pull_with`]. 스레드로 좁히지 않는 대신 「할 일이 있는 작업」만 후보다(담당의 인박스에 그
//!   스레드의 안 읽힌 글이 있다) — 할 일 없는 열린 작업을 잡고 → 러너가 빈손으로 반납하고 → 또 잡는 고리를 만들지 않는다.
//!   스위치 `HARKROOM_WORK_PULL`(기본 꺼짐)과 [`WORK_PULL_PRIVILEGES`] 가 더 든다.
//! - **턴 잇기(I2d)**: 러너가 턴 임대를 받으며 넘긴 (작업, 횟수)에 그 임대 id 를 적는다([`note_lease_with`]) — 기록용이다.
//! - 언제나 켬(옛 스위치 `HARKROOM_WORK_CLAIM` 은 운영 3곳 모두 `on` 이라 걷었다 — `_with` 의 `on` 인자는 권한 판정·시험용). 부르는 곳은 오퍼레이터 프레임 처리기
//!   ([`super::work_claim_frames`])와 턴 임대 발급([`super::work_run`])이다.
use super::wake_deliver::is_uuid_shaped;
use sqlx::PgPool;

/// 이 모듈의 문장이 닿는 권한(쓰기 역할). `work` 의 UPDATE 는 후보 행을 잠그는 데(`for update … skip locked`) 든다.
/// 하나라도 없으면 잇는 쪽이 이 길을 켜지 않는다(fail-closed).
pub const WORK_CLAIM_PRIVILEGES: &[(&str, &str)] = &[
    ("work_claim", "SELECT"),
    ("work_claim", "INSERT"),
    ("work_claim", "UPDATE"),
    ("work", "SELECT"),
    ("work", "UPDATE"),
    ("agent_operator_allow", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("operator", "SELECT"),
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
];

/// 임대 길이(초)의 기본값과 범위. 오퍼레이터가 넘긴 값은 이 범위로 자른다.
pub const LEASE_DEFAULT_SECS: i32 = 90;
pub const LEASE_MIN_SECS: i32 = 15;
pub const LEASE_MAX_SECS: i32 = 600;
/// 한 번의 갱신·한 번의 후보 좁히기에 받는 id 수 상한.
pub const IDS_MAX: usize = 256;
/// 겹쳐 잡다 진 경우(고른 행을 다른 쪽이 먼저 적음) 다시 고르는 횟수.
const RACE_RETRIES: usize = 3;

/// 켬 판정(순수) — `on`·`1`·`true`(대소문자·앞뒤 공백 무시)만 켠다.
pub fn switch_on(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("on" | "1" | "true")
    )
}

/// 넘어온 임대 길이를 범위로 자른다. 없으면 기본값.
pub fn lease_secs(requested: Option<i32>) -> i32 {
    requested
        .unwrap_or(LEASE_DEFAULT_SECS)
        .clamp(LEASE_MIN_SECS, LEASE_MAX_SECS)
}

/// 하지 않은 까닭. [`Refusal::code`] 가 응답에 실을 글자다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 스위치가 꺼져 있다.
    Disabled,
    /// id 모양이 아니거나 너무 많다.
    BadRequest,
    /// 좁히지 않은 잡기(pull)가 꺼져 있다(스위치 또는 권한). 좁힌 잡기는 그대로다.
    PullDisabled,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Disabled => "work_claim_disabled",
            Refusal::BadRequest => "invalid_request",
            Refusal::PullDisabled => "work_pull_disabled",
        }
    }
}

/// 놓는 까닭(`work_claim.release_reason` 의 check 와 같다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseReason {
    Done,
    Failed,
    Released,
}

impl ReleaseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ReleaseReason::Done => "done",
            ReleaseReason::Failed => "failed",
            ReleaseReason::Released => "released",
        }
    }

    pub fn parse(raw: &str) -> Option<ReleaseReason> {
        match raw {
            "done" => Some(ReleaseReason::Done),
            "failed" => Some(ReleaseReason::Failed),
            "released" => Some(ReleaseReason::Released),
            _ => None,
        }
    }
}

/// 잡은 작업 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    pub work_id: String,
    pub agent_id: String,
    pub channel_id: String,
    pub thread_root_id: String,
    pub root_id: String,
    /// 이 작업이 잡힌 횟수(처음이면 1).
    pub attempts: i32,
    /// 임대 만료 시각(ISO, UTC).
    pub lease_expires_at: String,
}

/// 살아 있는 줄의 술어 — `c` 는 `work_claim` 별칭.
macro_rules! live {
    ($c:literal) => {
        concat!(
            $c,
            ".released_at is null and ",
            $c,
            ".lease_expires_at > now()"
        )
    };
}

/// 자격 술어 — 허용 줄 `al`·오퍼레이터 `o`·에이전트 `a`·설정 `cfg` 가 이미 이어져 있다고 본다. 잡기와 갱신이 같이 쓴다.
/// 허용 줄만으로는 모자라다: 그 기기가 그 에이전트의 배정(기본 기기)이어야 한다. 추가 기기 줄은 기록일 뿐이다.
/// 여러 기기 잡기(X4a-2, [`multi_device_now`])가 켜지면 [`ASSIGNED_HERE`] 한 조각만 뺀 판([`multi_sql`])을 쓴다 —
/// 회수·개인 자격증명·「어딘가에 배정된 에이전트」 조건은 그대로 남아 MO2b 문지기의 「허용 표에 유효」(`gate_shadow::allowed!`)와 같아진다.
macro_rules! entitled {
    () => {
        "o.revoked_at is null and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
         and (coalesce(cfg.credential_scope, 'none') <> 'personal' or cfg.owner_account_id = o.owner_account_id) \
         and exists (select 1 from agent_assignment aa \
                      where aa.agent_id = al.agent_id and aa.operator_id = al.operator_id)"
    };
}

/// [`entitled!`] 에서 「이 기기가 배정이다」만 말하는 조각 — 여러 기기 잡기에서 이것만 뺀다.
pub const ASSIGNED_HERE: &str = " and aa.operator_id = al.operator_id";

/// 여러 기기 잡기(X4a-2) 판 문장의 글자 바꾸기(순수) — [`ASSIGNED_HERE`] 를 지운다. 다른 조건은 한 글자도 바꾸지 않는다.
pub fn multi_text(base: &str) -> String {
    base.replace(ASSIGNED_HERE, "")
}

/// 문장 바꾸기를 한 번만 하고 붙들어 두는 곳 — (바꾸기 종류, 원문 주소)마다 한 판.
fn leak_cached(tag: u8, base: &'static str, f: fn(&str) -> String) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(u8, usize), &'static str>>> = OnceLock::new();
    let key = (tag, base.as_ptr() as usize);
    let mut m = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(key)
        .or_insert_with(|| Box::leak(f(base).into_boxed_str()))
}

/// [`multi_text`] 판 문장(붙들어 둔 것). 도는 기기를 줄에서 정하면([`super::run_device`]) 허용 줄 대신 그 셈을 보는 판이다.
pub fn multi_sql(base: &'static str) -> &'static str {
    if super::run_device::on() {
        leak_cached(2, base, super::run_device::lines_text)
    } else {
        leak_cached(1, base, multi_text)
    }
}

/// 이 에이전트(`$1`)를 잡을 자격이 있는([`entitled!`]) 살아 있는 기기 가운데 `$2` 가 아닌 것. `$3` 은 살아 있음의 나이(초).
/// 스레드 임대의 양보([`super::cred_tier::yields_claim`])가 여러 기기 판([`multi_sql`])으로만 쓴다.
pub const OTHER_DEVICES_SQL: &str = concat!(
    "select o.id::text from agent_operator_allow al \
       join operator o on o.id = al.operator_id \
       join account a on a.id = al.agent_id \
       left join agent_config cfg on cfg.account_id = al.agent_id \
      where al.agent_id = $1::uuid and al.operator_id <> $2::uuid \
        and o.last_seen_at > now() - make_interval(secs => $3::int) and ",
    entitled!(),
    " order by o.last_seen_at desc limit 16"
);

/// 여러 기기 잡기(X4a-2) 켬 — 단계 고르기가 `on` 이고(`HARKROOM_CRED_TIER`) 문지기가 허용 표로 판정할 때(`HARKROOM_MULTI_DEVICE=on`,
/// MO2b)만. 앞것만 켜지면 배정 아닌 기기가 잡아도 그 러너가 인증(`NotAssigned`)에서 막혀 잡기만 돌고, 뒤것만 켜지면 단계 문지기
/// (`T_o = T*`)가 없어 아무 기기나 잡는다 — 그래서 둘 다일 때만 연다. 꺼짐이면 지금 그대로 배정 기기만 잡는다.
/// 도는 기기를 줄에서 정하는 것은 그 둘이 켜진 뒤에만 켜진다([`super::run_device::refusal`]).
pub fn multi_device_now() -> bool {
    super::run_device::on()
        || (super::cred_tier::mode() == Some(super::cred_tier::Mode::On)
            && super::gate_shadow::gate_on())
}

/// 문장 짝을 여러 기기 판으로(켜져 있을 때만).
fn sqls_for(sql: (&'static str, &'static str), multi: bool) -> (&'static str, &'static str) {
    if multi {
        (multi_sql(sql.0), multi_sql(sql.1))
    } else {
        sql
    }
}

/// 후보 하나를 고르는 몸통(`from` 부터 `limit 1` 까지). `$1` 오퍼레이터, `$2` 후보를 좁힐 에이전트 목록(null 이면 안 좁힘),
/// `$3` 이 작업 하나로 좁히기(null 이면 안 좁힘), `$4` 이 스레드의 작업으로 좁히기(null 이면 안 좁힘). 좁히기는 후보를 줄이기만
/// 한다 — 자격 술어는 그대로 붙는다.
macro_rules! candidate {
    ($extra:expr) => {
        concat!(
            "from work w \
             join agent_operator_allow al on al.agent_id = w.assignee_account_id and al.operator_id = $1::uuid \
             join operator o on o.id = al.operator_id \
             join account a on a.id = w.assignee_account_id \
             left join agent_config cfg on cfg.account_id = w.assignee_account_id \
             left join account rq on rq.id = w.requester_account_id \
            where (w.state = 'open' or (w.state in ('running', 'waiting') and not exists ( \
                     select 1 from work ch where ch.parent_id = w.id and ch.closed_at is null))) \
              and w.closed_at is null and ",
            entitled!(),
            $extra,
            " and ($2::uuid[] is null or w.assignee_account_id = any($2::uuid[])) \
              and ($3::uuid is null or w.id = $3::uuid) \
              and ($4::uuid is null or w.thread_root_id = $4::uuid) \
              and not exists (select 1 from work_claim c where c.work_id = w.id and ",
            live!("c"),
            ") \
              and (w.after_work_id is null or exists ( \
                     select 1 from work p where p.id = w.after_work_id and p.closed_at is not null)) \
              and not exists ( \
                     select 1 from work_claim c2 join work w2 on w2.id = c2.work_id \
                      where w2.root_id = w.root_id and w2.id <> w.id and w2.paths && w.paths and ",
            live!("c2"),
            ") \
            order by (rq.kind is not distinct from 'human') desc, w.created_at, w.id \
            limit 1"
        )
    };
}

/// 반납 알림 받을 기기(X4b) — 끝난 임대 `$1` 의 자격 줄을 **가진**(있음) 살아 있는 기기 가운데 `$2`(알림을 받겠다고 밝히고 붙어
/// 있는 기기) 안에서, 그 에이전트를 잡을 **자격이 있고**(허용 줄 + [`entitled!`] — 여러 기기 잡기가 꺼져 있으면 배정 기기만) 그 에이전트에게
/// 열린 작업이 있는 것. 돌려주는 줄: (기기 id, 에이전트 id). 알림일 뿐이다 — 받은 기기의 pull 이 잡기 술어·단계 문지기를 처음부터 다시 본다.
/// - 있음 = 풀: 있음 줄(`credential_presence`, 쓸 수 있는 계정 수 ≠ 0) · 기기 로그인: 그 줄의 기기. 둘 다 기기 주인 = 자격 주인.
/// - 키·기기 없는 로컬 줄은 기기에 묶인 칸이 없다 — 알리지 않는다(pull 주기가 줍는다).
pub const NUDGE_TARGETS_SQL: &str = concat!(
    "with l as ( \
       select s.agent_id, s.credential_id from secret_turn_lease s \
        where s.id = $1::uuid and s.ended_at is not null and s.credential_id is not null \
     ), h as ( \
       select p.operator_id, p.credential_id from credential_presence p join l on l.credential_id = p.credential_id \
        where coalesce(p.usable, 1) > 0 \
       union \
       select c.operator_id, c.id from exec_credential c join l on l.credential_id = c.id \
        where c.kind = 'local' and c.operator_id is not null \
          and coalesce((select p.usable from credential_presence p \
                         where p.credential_id = c.id and p.operator_id = c.operator_id), 1) > 0 \
     ) \
     select distinct o.id::text, l.agent_id::text \
       from l \
       join exec_credential c on c.id = l.credential_id \
       join h on h.credential_id = c.id \
       join operator o on o.id = h.operator_id \
       join agent_operator_allow al on al.agent_id = l.agent_id and al.operator_id = o.id \
       join account a on a.id = l.agent_id \
       left join agent_config cfg on cfg.account_id = l.agent_id \
      where c.kind in ('pool', 'local') and o.owner_account_id = c.owner_account_id \
        and o.last_seen_at > now() - make_interval(secs => 120) \
        and o.id = any($2::uuid[]) and ",
    entitled!(),
    " and exists (select 1 from work w where w.assignee_account_id = l.agent_id and w.closed_at is null \
                    and (w.state = 'open' or (w.state in ('running', 'waiting') and not exists ( \
                         select 1 from work ch where ch.parent_id = w.id and ch.closed_at is null)))) \
      order by 1 limit 64"
);

/// 지금 스위치대로의 반납 알림 받을 기기 문장 — 여러 기기 잡기(X4a-2)가 켜져 있으면 배정 조각을 뺀 판.
pub fn nudge_targets_sql(multi: bool) -> &'static str {
    if multi {
        multi_sql(NUDGE_TARGETS_SQL)
    } else {
        NUDGE_TARGETS_SQL
    }
}

/// 후보 보기 — 잠그지 않고 「지금 잡을 수 있는 가장 앞 작업」과 그 뿌리를 읽는다. 인자는 [`candidate!`] 의 `$1`~`$4`(`$3` 은 null).
pub const CANDIDATE_SQL: &str = concat!("select w.id::text, w.root_id::text ", candidate!(""));

/// 좁히지 않은 잡기(pull)에만 붙는 조건 — **할 일이 있는 작업만** 후보다:
/// ① 담당의 인박스에 그 스레드의 안 읽힌 글이 있다(러너가 떠서 당길 것이 있다 — 없으면 러너가 빈손으로 반납하고 같은 줄을 또 잡는
///   고리가 생긴다) ② 최근에 잡혔던 줄은 잡힌 횟수에 비례해 쉰다([`PULL_BACKOFF_STEP_SECS`] × 횟수, 많아야 [`PULL_BACKOFF_MAX_STEPS`] 배) —
///   러너가 못 뜨는 작업을 임대가 풀릴 때마다 되잡지 않게.
///
/// ① 끝의 `offset 0` 은 뜻이 없고 **실행 계획을 묶는다**: 이것이 없으면 플래너가 이 조각을 조인으로 풀고, 그러면 담당 계정이 펼친 줄
/// ([`super::wake_only::UNREAD_SHAPE`]) 안의 색인까지 내려가지 못해 후보마다 깨움 표를 통째로 읽는 계획을 고를 수 있다.
macro_rules! pull_only {
    () => {
        pull_only!("")
    };
    ($open:expr) => {
        concat!(
            " and exists ( \
                select 1 from inbox ib join message im on im.id = ib.message_id \
                 where ib.account_id = w.assignee_account_id and ib.read_at is null",
            $open,
            " and coalesce(im.thread_root_id, im.id) = w.thread_root_id offset 0) \
          and not exists ( \
                select 1 from work_claim pb where pb.work_id = w.id \
                   and pb.claimed_at > now() - make_interval(secs => least(pb.attempts, 20) * 30)) "
        )
    };
}

/// [`pull_only!`] 에 끼우는 조건(ED) — 그 안 읽힌 줄의 깨움이 열려 있을 때만. 폴이 깨움 행에서 답할 때
/// ([`crate::core::wake_source`]) 러너가 당길 줄과 같은 줄을 본다.
macro_rules! pull_open_wake {
    () => {
        " and exists (select 1 from wake pw where pw.inbox_id = ib.id and pw.state in ('pending', 'delivered'))"
    };
}

/// 되잡기 간격의 한 걸음(초)과 걸음 수 상한 — [`pull_only!`] 의 숫자와 같다(시험이 맞춘다).
pub const PULL_BACKOFF_STEP_SECS: i32 = 30;
pub const PULL_BACKOFF_MAX_STEPS: i32 = 20;
/// 한 번의 `work.pull` 에 잡는 작업 수 상한.
pub const PULL_MAX: usize = 8;

/// [`CANDIDATE_SQL`] 의 pull 판 — [`pull_only!`] 가 더 붙는다.
pub const PULL_CANDIDATE_SQL: &str = concat!(
    "select w.id::text, w.root_id::text ",
    candidate!(pull_only!())
);

/// [`PULL_CANDIDATE_SQL`] 의 깨움 행 판(ED) — 안 읽힌 줄 가운데 깨움이 열린 것만 센다.
pub const PULL_CANDIDATE_WAKE_SQL: &str = concat!(
    "select w.id::text, w.root_id::text ",
    candidate!(pull_only!(pull_open_wake!()))
);

/// 지금 스위치대로의 pull 문장 짝 — 깨움 행 정본(E3-3, [`super::wake_only`])이면 담당의 안 읽힌 글을 깨움 행에서만 본다.
pub fn pull_sqls_now() -> (&'static str, &'static str) {
    static S: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    let (c, k) = S.get_or_init(pull_sqls_alone);
    (c.as_str(), k.as_str())
}

/// [`pull_sqls_now`] 의 깨움 행 정본 판 — 깨움 조건 없는 문장의 `from inbox ib` 만 바꾼다. 안 읽힌 줄만 펼친 것을 읽는다
/// ([`super::wake_only::UNREAD_SHAPE`]) — 이 조각은 열린 작업마다 도므로, 닫힌 깨움까지 펼치면 작업 수 × 깨움 수만큼 읽는다.
fn pull_sqls_alone() -> (String, String) {
    let f = |s: &str| super::wake_only::alone_unread(s, "from inbox ib ", " ib ", 1);
    (f(PULL_CANDIDATE_SQL), f(PULL_CLAIM_SQL))
}

/// pull 문장 짝(후보, 잡기) — 나머지 읽는 곳이 깨움 행을 볼 때는 깨움 행 판이다.
pub fn pull_sqls(wake: bool) -> (&'static str, &'static str) {
    if wake {
        (PULL_CANDIDATE_WAKE_SQL, PULL_CLAIM_WAKE_SQL)
    } else {
        (PULL_CANDIDATE_SQL, PULL_CLAIM_SQL)
    }
}

/// pull 에 더 드는 권한(쓰기 역할) — 안 읽힌 글 읽기. 없으면 pull 만 꺼진다(좁힌 잡기는 그대로).
pub const WORK_PULL_PRIVILEGES: &[(&str, &str)] = &[
    ("inbox.account_id", "SELECT"),
    ("inbox.message_id", "SELECT"),
    ("inbox.read_at", "SELECT"),
    ("message.id", "SELECT"),
    ("message.thread_root_id", "SELECT"),
];

/// 뿌리 잠금 — `$1` 뿌리 작업 id. 트랜잭션이 끝날 때 풀린다. 같은 뿌리의 잡기는 이 줄에서 차례를 기다린다.
/// 두 번째 인자는 이 잠금만의 이름표다(다른 advisory lock 과 키가 겹치지 않게).
pub const ROOT_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended($1::uuid::text, 7230125480327697495))";

/// 잡는 문장 — **뿌리 잠금을 쥔 트랜잭션 안에서** 부른다. `$1`~`$4` 는 [`candidate!`] 그대로(`$3` 은 고른 후보),
/// `$5` 러너 칸 세대, `$6` 임대 길이(초). 조건을 처음부터 다시 본다(잠금을 기다리는 사이 바뀌었을 수 있다).
/// `pick` 이 그 작업 행을 잠근다(다른 쪽이 잠근 행은 건너뛴다). `ins` 는 살아 있는 줄이 없을 때만 적는다.
/// 돌려주는 줄: 고른 작업 + 적혔으면 횟수·만료(안 적혔으면 null — 겹쳐 잡다 진 것).
macro_rules! claim_sql {
    ($extra:expr) => {
        concat!(
            "with pick as ( \
               select w.id, w.assignee_account_id as agent_id, w.channel_id, w.thread_root_id, w.root_id ",
            candidate!($extra),
            " for update of w skip locked \
             ), ins as ( \
               insert into work_claim (work_id, agent_id, operator_id, slot_generation, mode, lease_expires_at) \
               select p.id, p.agent_id, $1::uuid, $5::bigint, 'pull', now() + make_interval(secs => $6::int) from pick p \
               on conflict (work_id) do update \
                  set agent_id = excluded.agent_id, operator_id = excluded.operator_id, \
                      slot_generation = excluded.slot_generation, mode = excluded.mode, turn_id = null, \
                      claimed_at = now(), renewed_at = now(), lease_expires_at = excluded.lease_expires_at, \
                      released_at = null, release_reason = null, attempts = work_claim.attempts + 1 \
                where work_claim.released_at is not null or work_claim.lease_expires_at <= now() \
               returning work_id, attempts, lease_expires_at \
             ) \
             select p.id::text, p.agent_id::text, p.channel_id::text, p.thread_root_id::text, p.root_id::text, i.attempts, ",
            crate::iso!("i.lease_expires_at"),
            " from pick p left join ins i on i.work_id = p.id"
        )
    };
}
pub const CLAIM_SQL: &str = claim_sql!("");
/// [`CLAIM_SQL`] 의 pull 판 — 잠금 안에서도 [`pull_only!`] 를 다시 본다.
pub const PULL_CLAIM_SQL: &str = claim_sql!(pull_only!());
/// [`PULL_CLAIM_SQL`] 의 깨움 행 판(ED).
pub const PULL_CLAIM_WAKE_SQL: &str = claim_sql!(pull_only!(pull_open_wake!()));

/// 묶어서 갱신 — 이 오퍼레이터(`$1`)가 쥔 살아 있는 줄 가운데 `$3`(작업)·`$4`(그 작업을 잡을 때 받은 횟수) 짝이 맞는 것만
/// 만료를 민다. 돌려주는 것은 갱신된 작업 id. 이미 만료됐거나, 다시 잡혀 횟수가 달라졌거나, 그 사이 자격(허용 표·회수·개인
/// 자격증명)을 잃은 줄은 갱신되지 않는다(돌아온 목록에 없으면 잃은 것이다). 작업이 그 사이 닫혔거나 담당이 바뀐 줄도
/// 갱신되지 않는다 — 끝난 일·남의 일의 임대를 붙들고 있지 않게.
pub const RENEW_SQL: &str = concat!(
    "update work_claim c set renewed_at = now(), lease_expires_at = now() + make_interval(secs => $2::int) \
       from unnest($3::uuid[], $4::int[]) as h(work_id, attempts) \
      where c.work_id = h.work_id and c.attempts = h.attempts and c.operator_id = $1::uuid and ",
    live!("c"),
    " and exists ( \
            select 1 from agent_operator_allow al \
              join operator o on o.id = al.operator_id \
              join account a on a.id = al.agent_id \
              left join agent_config cfg on cfg.account_id = al.agent_id \
             where al.agent_id = c.agent_id and al.operator_id = c.operator_id and ",
    entitled!(),
    ") and exists ( \
            select 1 from work w \
             where w.id = c.work_id and w.closed_at is null and w.assignee_account_id = c.agent_id) \
     returning c.work_id::text"
);

/// 놓기 — 이 오퍼레이터(`$1`)가 쥔 살아 있는 줄이고 횟수(`$4`)가 같을 때만. `$3` 까닭.
pub const RELEASE_SQL: &str = concat!(
    "update work_claim c set released_at = now(), release_reason = $3::text \
      where c.work_id = $2::uuid and c.operator_id = $1::uuid and c.attempts = $4::int and ",
    live!("c")
);

/// 턴 적기(기록용) — 이 오퍼레이터(`$1`)가 쥔 살아 있는 줄이고 횟수(`$4`)가 같을 때만.
pub const NOTE_TURN_SQL: &str = concat!(
    "update work_claim c set turn_id = $3::uuid \
      where c.work_id = $2::uuid and c.operator_id = $1::uuid and c.attempts = $4::int and ",
    live!("c")
);

/// 턴 임대에 잇기(I2d) — 러너가 임대를 받으며 넘긴 (작업, 횟수)의 줄에 그 임대 id 를 적는다. [`NOTE_TURN_SQL`] 의 조건에 더해
/// 줄의 에이전트가 임대의 에이전트(`$5`)이고 작업의 스레드가 임대의 스레드(`$6`)일 때만 닿는다 — 러너가 남의 줄·다른 스레드의
/// 작업을 자기 턴에 잇지 못한다. 기록용이다.
pub const NOTE_LEASE_SQL: &str = concat!(
    "update work_claim c set turn_id = $3::uuid \
      where c.work_id = $2::uuid and c.operator_id = $1::uuid and c.attempts = $4::int \
        and c.agent_id = $5::uuid \
        and exists (select 1 from work w where w.id = c.work_id and w.thread_root_id = $6::uuid) and ",
    live!("c")
);

/// 쥔 임대 하나를 가리키는 짝 — 작업과, 그 작업을 잡을 때 받은 횟수([`Claimed::attempts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub work_id: String,
    pub attempts: i32,
}

type ClaimRow = (
    String,
    String,
    String,
    String,
    String,
    Option<i32>,
    Option<String>,
);

fn ids_ok(ids: &[String]) -> bool {
    ids.len() <= IDS_MAX && ids.iter().all(|s| is_uuid_shaped(s))
}

fn held_ok(held: &[Held]) -> bool {
    held.len() <= IDS_MAX
        && held
            .iter()
            .all(|h| is_uuid_shaped(&h.work_id) && h.attempts >= 1)
}

/// 오퍼레이터 `operator_id` 가 판에서 작업 하나를 잡는다. 잡을 것이 없으면 `None`. 스위치는 env 에서 읽는다.
/// `operator_id` 는 인증된 연결의 것이어야 한다 — 이 함수는 그 값이 누구 것인지 다시 묻지 않는다.
pub async fn claim_next(
    pool: &PgPool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
) -> sqlx::Result<Result<Option<Claimed>, Refusal>> {
    claim_next_with(pool, true, operator_id, slot_generation, lease, agents).await
}

/// [`claim_next`] 의 몸통 — 스위치를 인자로 받는다(시험).
pub async fn claim_next_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
) -> sqlx::Result<Result<Option<Claimed>, Refusal>> {
    claim_narrowed_with(pool, on, operator_id, slot_generation, lease, agents, None).await
}

/// [`claim_next`] 에 스레드 좁히기를 더한 것 — `thread_root_id` 가 있으면 그 스레드의 작업만 후보다.
pub async fn claim_narrowed(
    pool: &PgPool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Result<Option<Claimed>, Refusal>> {
    claim_narrowed_with(
        pool,
        true,
        operator_id,
        slot_generation,
        lease,
        agents,
        thread_root_id,
    )
    .await
}

/// [`claim_narrowed`] 의 몸통 — 스위치를 인자로 받는다(시험).
pub async fn claim_narrowed_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Result<Option<Claimed>, Refusal>> {
    if !on {
        return Ok(Err(Refusal::Disabled));
    }
    if !is_uuid_shaped(operator_id)
        || slot_generation < 0
        || !agents.is_none_or(ids_ok)
        || !thread_root_id.is_none_or(is_uuid_shaped)
    {
        return Ok(Err(Refusal::BadRequest));
    }
    claim_one(
        pool,
        (CANDIDATE_SQL, CLAIM_SQL),
        multi_device_now(),
        operator_id,
        slot_generation,
        lease,
        agents,
        thread_root_id,
    )
    .await
    .map(Ok)
}

/// [`claim_narrowed`] 를 여러 기기 잡기 여부(`multi`)를 정해 부른다 — 시험용(켬 판정은 [`multi_device_now`] 가 env·풀로 한다).
/// 단계 문지기는 그대로 [`super::cred_tier::mode`] 를 본다.
pub async fn claim_narrowed_multi(
    pool: &PgPool,
    multi: bool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Option<Claimed>> {
    claim_one(
        pool,
        (CANDIDATE_SQL, CLAIM_SQL),
        multi,
        operator_id,
        slot_generation,
        lease,
        agents,
        thread_root_id,
    )
    .await
}

/// X4a — 단계 고르기가 `on` 일 때 후보를 여럿 본다: 앞 후보가 이 기기에서 「기다림」(`T_o ≠ T*`)이면 건너뛰고 다음 후보를 본다.
/// 후보 보기 문장에서 머리(담당·채널·스레드를 더 읽음)와 꼬리(`limit`)만 바꾼 판이다 — 자격·순서·겹침 조건은 같은 문장이다.
const TIER_CANDIDATES: i64 = 16;

fn tier_candidate_sql(base: &'static str) -> &'static str {
    leak_cached(0, base, tier_candidate_text)
}

/// [`tier_candidate_sql`] 의 글자 바꾸기(순수).
pub fn tier_candidate_text(base: &str) -> String {
    let head = "select w.id::text, w.root_id::text ";
    let body = base.strip_prefix(head).unwrap_or(base);
    let body = body.trim_end();
    let body = body.strip_suffix("limit 1").unwrap_or(body);
    format!(
        "select w.id::text, w.root_id::text, w.assignee_account_id::text, w.channel_id::text, w.thread_root_id::text \
         {body}limit {TIER_CANDIDATES}"
    )
}

type TierCand = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 단계 문지기를 지난 후보만 잡는다(`on` 일 때만 부른다). 기다림인 후보는 판에 그대로 남는다 — 같은 단계 줄이 있는 다른
/// 기기가 잡거나, 줄이 풀린 뒤 이 기기가 다시 당긴다.
async fn claim_tiered(
    pool: &PgPool,
    sql: (&'static str, &'static str),
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Option<Claimed>> {
    let cands: Vec<TierCand> = sqlx::query_as(tier_candidate_sql(sql.0))
        .bind(operator_id)
        .bind(agents)
        .bind(None::<&str>)
        .bind(thread_root_id)
        .fetch_all(pool)
        .await?;
    for (cand_id, root_id, agent, channel, thread) in cands {
        if let (Some(agent), Some(channel), Some(thread)) = (agent, channel, thread) {
            let mut conn = pool.acquire().await?;
            let here = super::device_pick::gate(
                &mut conn,
                super::device_pick::Place::WorkClaim,
                &agent,
                &thread,
                super::device_pick::Call::Waiting,
                operator_id,
            )
            .await?;
            if !here.go() {
                continue;
            }
            let gate = super::cred_tier::gate_pinned(
                &mut conn,
                Some(super::cred_tier::Mode::On),
                &agent,
                &thread,
                operator_id,
                &channel,
                here.pinned(),
            )
            .await?;
            if let super::cred_tier::Gate::Wait { .. } = gate {
                // V10a 측정 — 이 기기에서 기다림이라 건너뛴 후보. (기기, 작업)마다 간격에 한 번.
                if super::measure::due(
                    format!("work.tier_skip:{operator_id}:{cand_id}"),
                    super::measure::V10_NOTE_EVERY,
                ) {
                    super::measure::record(super::measure::work_tier_skip_event(
                        operator_id,
                        &agent,
                        &channel,
                        &thread,
                        &cand_id,
                    ));
                }
                continue;
            }
        }
        if let Some(c) = claim_at(
            pool,
            sql.1,
            operator_id,
            slot_generation,
            lease,
            agents,
            thread_root_id,
            &cand_id,
            &root_id,
        )
        .await?
        {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// 고른 후보 하나를 뿌리 잠금 안에서 잡는다 — 못 잡았으면(겹쳐 잡다 짐) `None`.
#[allow(clippy::too_many_arguments)]
async fn claim_at(
    pool: &PgPool,
    claim_sql: &'static str,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
    cand_id: &str,
    root_id: &str,
) -> sqlx::Result<Option<Claimed>> {
    let mut tx = pool.begin().await?;
    sqlx::query(ROOT_LOCK_SQL)
        .bind(root_id)
        .execute(&mut *tx)
        .await?;
    let row: Option<ClaimRow> = sqlx::query_as(claim_sql)
        .bind(operator_id)
        .bind(agents)
        .bind(cand_id)
        .bind(thread_root_id)
        .bind(slot_generation)
        .bind(lease_secs(lease))
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(match row {
        Some((
            work_id,
            agent_id,
            channel_id,
            thread_root_id,
            root_id,
            Some(attempts),
            Some(lease_expires_at),
        )) => Some(Claimed {
            work_id,
            agent_id,
            channel_id,
            thread_root_id,
            root_id,
            attempts,
            lease_expires_at,
        }),
        _ => None,
    })
}

/// 후보 하나를 골라 잡는다 — `sql` 은 (후보 보기, 잡는 문장) 짝이다(좁힌 잡기 또는 pull). 인자는 이미 본 것으로 친다.
/// 단계 고르기가 `on` 이면 [`claim_tiered`] — 이 기기에서 기다림인 후보는 건너뛴다(X4a `T_o = T*`). 꺼짐·그림자는 그대로다.
/// `multi` 면 [`ASSIGNED_HERE`] 를 뺀 판으로 고르고 잡는다(X4a-2, [`multi_device_now`]).
#[allow(clippy::too_many_arguments)]
async fn claim_one(
    pool: &PgPool,
    sql: (&'static str, &'static str),
    multi: bool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Option<Claimed>> {
    let sql = sqls_for(sql, multi);
    if super::cred_tier::mode() == Some(super::cred_tier::Mode::On) {
        return claim_tiered(
            pool,
            sql,
            operator_id,
            slot_generation,
            lease,
            agents,
            thread_root_id,
        )
        .await;
    }
    for _ in 0..RACE_RETRIES {
        // ① 잠그지 않고 후보와 그 뿌리를 본다.
        let cand: Option<(String, String)> = sqlx::query_as(sql.0)
            .bind(operator_id)
            .bind(agents)
            .bind(None::<&str>)
            .bind(thread_root_id)
            .fetch_optional(pool)
            .await?;
        let Some((cand_id, root_id)) = cand else {
            return Ok(None);
        };
        // ② 그 뿌리의 줄에 서고 ③ 조건을 다시 보며 적는다. 트랜잭션이 끝나면 잠금이 풀린다.
        let mut tx = pool.begin().await?;
        sqlx::query(ROOT_LOCK_SQL)
            .bind(&root_id)
            .execute(&mut *tx)
            .await?;
        let row: Option<ClaimRow> = sqlx::query_as(sql.1)
            .bind(operator_id)
            .bind(agents)
            .bind(&cand_id)
            .bind(thread_root_id)
            .bind(slot_generation)
            .bind(lease_secs(lease))
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        if let Some((
            work_id,
            agent_id,
            channel_id,
            thread_root_id,
            root_id,
            Some(attempts),
            Some(lease_expires_at),
        )) = row
        {
            return Ok(Some(Claimed {
                work_id,
                agent_id,
                channel_id,
                thread_root_id,
                root_id,
                attempts,
                lease_expires_at,
            }));
        }
        // 줄을 기다리는 사이 그 후보를 못 잡게 됐다(남이 잡았거나 겹치는 작업이 먼저 잡혔다) — 다시 고른다.
    }
    Ok(None)
}

/// 좁히지 않은 잡기(I2d pull) — 이 오퍼레이터가 돌릴 수 있고 **할 일이 있는** 작업을 앞에서부터 많아야 `max` 개([`PULL_MAX`] 로 자른다)
/// 잡는다. `agents` 는 후보를 좁히기만 한다. 자격·순서·경로 겹침은 좁힌 잡기와 같은 문장이 판정한다. `on` 은 잡기 스위치와
/// pull 스위치·권한을 함께 본 값이다.
pub async fn pull_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    slot_generation: i64,
    lease: Option<i32>,
    agents: Option<&[String]>,
    max: usize,
) -> sqlx::Result<Result<Vec<Claimed>, Refusal>> {
    if !on {
        return Ok(Err(Refusal::PullDisabled));
    }
    if !is_uuid_shaped(operator_id) || slot_generation < 0 || !agents.is_none_or(ids_ok) || max == 0
    {
        return Ok(Err(Refusal::BadRequest));
    }
    let mut out = Vec::new();
    for _ in 0..max.min(PULL_MAX) {
        let got = claim_one(
            pool,
            pull_sqls_now(),
            multi_device_now(),
            operator_id,
            slot_generation,
            lease,
            agents,
            None,
        )
        .await?;
        match got {
            Some(c) => out.push(c),
            None => break,
        }
    }
    Ok(Ok(out))
}

/// pull 스위치(`HARKROOM_WORK_PULL`, `on`·`1`·`true` 만 켬, 기본 꺼짐) — 잡기 스위치가 켜져 있을 때만 뜻이 있다.
pub(crate) fn pull_switch_from_env() -> bool {
    switch_on(crate::env_once::get(&crate::env_once::WORK_PULL))
}

/// 러너가 턴 임대를 받으며 넘긴 줄에 그 임대를 적는다([`NOTE_LEASE_SQL`]) — 적었으면 `true`.
pub async fn note_lease_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    held: &Held,
    lease_id: &str,
    agent_id: &str,
    thread_root_id: &str,
) -> sqlx::Result<Result<bool, Refusal>> {
    if !on {
        return Ok(Err(Refusal::Disabled));
    }
    if ![operator_id, lease_id, agent_id, thread_root_id]
        .iter()
        .all(|s| is_uuid_shaped(s))
        || !held_ok(std::slice::from_ref(held))
    {
        return Ok(Err(Refusal::BadRequest));
    }
    let n = sqlx::query(NOTE_LEASE_SQL)
        .bind(operator_id)
        .bind(&held.work_id)
        .bind(lease_id)
        .bind(held.attempts)
        .bind(agent_id)
        .bind(thread_root_id)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(Ok(n == 1))
}

/// 오퍼레이터가 아직 쥐고 있다고 말한 작업들의 임대를 민다. 돌려주는 것은 실제로 갱신된 작업 id — 빠진 것은 잃은 줄이다.
pub async fn renew(
    pool: &PgPool,
    operator_id: &str,
    lease: Option<i32>,
    held: &[Held],
) -> sqlx::Result<Result<Vec<String>, Refusal>> {
    renew_with(pool, true, operator_id, lease, held).await
}

pub async fn renew_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    lease: Option<i32>,
    held: &[Held],
) -> sqlx::Result<Result<Vec<String>, Refusal>> {
    renew_multi(pool, on, multi_device_now(), operator_id, lease, held).await
}

/// [`renew_with`] 를 여러 기기 잡기 여부(`multi`)를 정해 부른다. 갱신은 잡기와 같은 자격 술어를 봐야 한다 — 배정 아닌 기기가
/// 여러 기기 판으로 잡은 줄을 배정 판 문장으로 갱신하면 첫 갱신에서 끊겨 임대(90초)가 끝나고 다른 기기가 같은 일을 다시 잡는다.
pub async fn renew_multi(
    pool: &PgPool,
    on: bool,
    multi: bool,
    operator_id: &str,
    lease: Option<i32>,
    held: &[Held],
) -> sqlx::Result<Result<Vec<String>, Refusal>> {
    if !on {
        return Ok(Err(Refusal::Disabled));
    }
    if !is_uuid_shaped(operator_id) || !held_ok(held) {
        return Ok(Err(Refusal::BadRequest));
    }
    if held.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    let work_ids: Vec<&str> = held.iter().map(|h| h.work_id.as_str()).collect();
    let attempts: Vec<i32> = held.iter().map(|h| h.attempts).collect();
    let sql = if multi {
        multi_sql(RENEW_SQL)
    } else {
        RENEW_SQL
    };
    let rows: Vec<String> = sqlx::query_scalar(sql)
        .bind(operator_id)
        .bind(lease_secs(lease))
        .bind(&work_ids)
        .bind(&attempts)
        .fetch_all(pool)
        .await?;
    Ok(Ok(rows))
}

/// 놓는다 — 놓았으면 `true`(내 살아 있는 줄이 아니거나 횟수가 다르면 `false`).
pub async fn release(
    pool: &PgPool,
    operator_id: &str,
    held: &Held,
    reason: ReleaseReason,
) -> sqlx::Result<Result<bool, Refusal>> {
    release_with(pool, true, operator_id, held, reason).await
}

pub async fn release_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    held: &Held,
    reason: ReleaseReason,
) -> sqlx::Result<Result<bool, Refusal>> {
    if !on {
        return Ok(Err(Refusal::Disabled));
    }
    if !is_uuid_shaped(operator_id) || !held_ok(std::slice::from_ref(held)) {
        return Ok(Err(Refusal::BadRequest));
    }
    let n = sqlx::query(RELEASE_SQL)
        .bind(operator_id)
        .bind(&held.work_id)
        .bind(reason.as_str())
        .bind(held.attempts)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(Ok(n == 1))
}

/// 그 작업을 도는 턴을 적는다(기록용) — 적었으면 `true`.
pub async fn note_turn_with(
    pool: &PgPool,
    on: bool,
    operator_id: &str,
    held: &Held,
    turn_id: &str,
) -> sqlx::Result<Result<bool, Refusal>> {
    if !on {
        return Ok(Err(Refusal::Disabled));
    }
    if !is_uuid_shaped(operator_id)
        || !held_ok(std::slice::from_ref(held))
        || !is_uuid_shaped(turn_id)
    {
        return Ok(Err(Refusal::BadRequest));
    }
    let n = sqlx::query(NOTE_TURN_SQL)
        .bind(operator_id)
        .bind(&held.work_id)
        .bind(turn_id)
        .bind(held.attempts)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(Ok(n == 1))
}

#[cfg(test)]
mod tests {
    /// X4a-2 — 여러 기기 판은 「이 기기가 배정」 한 조각만 빼고, 회수·개인 자격증명·「어딘가에 배정」은 그대로다.
    #[test]
    fn multi_text_drops_only_the_assigned_here_condition() {
        for base in [
            CANDIDATE_SQL,
            CLAIM_SQL,
            PULL_CANDIDATE_SQL,
            PULL_CLAIM_SQL,
            PULL_CANDIDATE_WAKE_SQL,
            PULL_CLAIM_WAKE_SQL,
            RENEW_SQL,
        ] {
            assert_eq!(
                base.matches(ASSIGNED_HERE).count(),
                1,
                "원문마다 그 조각이 정확히 한 번: {base}"
            );
            let m = multi_text(base);
            assert!(!m.contains("aa.operator_id"), "{m}");
            assert_eq!(
                m.len() + ASSIGNED_HERE.len(),
                base.len(),
                "그 조각만 빠진다"
            );
            for keep in [
                "o.revoked_at is null",
                "coalesce(cfg.credential_scope, 'none') <> 'personal' or cfg.owner_account_id = o.owner_account_id",
                "exists (select 1 from agent_assignment aa where aa.agent_id = al.agent_id)",
                "a.kind = 'agent' and a.deleted_at is null",
            ] {
                assert!(m.contains(keep), "{keep} 는 남는다: {m}");
            }
        }
        // 깨움 행 정본 판(바꾸기를 겹쳐도)과 단계 후보 판에도 같은 조각이 한 번씩 있다.
        let (c, k) = pull_sqls_alone();
        for base in [c.as_str(), k.as_str()] {
            assert_eq!(base.matches(ASSIGNED_HERE).count(), 1);
        }
        let t = tier_candidate_text(multi_sql(CANDIDATE_SQL));
        assert!(!t.contains(ASSIGNED_HERE) && t.contains("o.revoked_at is null"));
        assert!(
            std::ptr::eq(multi_sql(CLAIM_SQL), multi_sql(CLAIM_SQL)),
            "한 번만 바꾼다"
        );
    }

    #[test]
    fn sqls_for_is_identity_when_off() {
        let s = sqls_for((CANDIDATE_SQL, CLAIM_SQL), false);
        assert!(std::ptr::eq(s.0, CANDIDATE_SQL) && std::ptr::eq(s.1, CLAIM_SQL));
        let s = sqls_for((CANDIDATE_SQL, CLAIM_SQL), true);
        assert!(!s.0.contains(ASSIGNED_HERE) && !s.1.contains(ASSIGNED_HERE));
    }

    #[test]
    fn multi_device_is_off_by_default() {
        // 시험 프로세스에서 문지기(MO2b)는 켜지지 않는다 — 단계 스위치와 무관하게 꺼짐이다.
        assert!(!multi_device_now());
    }

    #[test]
    fn tier_candidate_text_keeps_conditions_and_widens_limit() {
        for base in [CANDIDATE_SQL, PULL_CANDIDATE_SQL, PULL_CANDIDATE_WAKE_SQL] {
            let t = tier_candidate_text(base);
            assert!(
                t.starts_with("select w.id::text, w.root_id::text, w.assignee_account_id::text"),
                "{t}"
            );
            assert!(
                t.trim_end().ends_with(&format!("limit {TIER_CANDIDATES}")),
                "{t}"
            );
            assert!(!t.trim_end().ends_with("limit 1"), "{t}");
            let body = base
                .strip_prefix("select w.id::text, w.root_id::text ")
                .unwrap();
            let body = body.trim_end().strip_suffix("limit 1").unwrap();
            assert!(t.contains(body), "자격·순서·겹침 조건은 같은 문장");
        }
    }

    use super::*;

    /// X4b — 반납 알림 받을 기기 문장: 자격 술어를 그대로 쓰고, 여러 기기 판은 배정 조각만 뺀다.
    #[test]
    fn nudge_targets_keep_the_claim_predicate_and_drop_only_the_assignment_when_multi() {
        let base = NUDGE_TARGETS_SQL;
        assert!(base.contains(entitled!()));
        assert_eq!(base.matches(ASSIGNED_HERE).count(), 1);
        assert!(base.contains("s.ended_at is not null"));
        assert!(base.contains("o.owner_account_id = c.owner_account_id"));
        assert!(base.contains("o.id = any($2::uuid[])"));
        assert!(base.contains("o.revoked_at is null"));
        assert!(base.contains("c.kind in ('pool', 'local')"));
        assert_eq!(nudge_targets_sql(false), base);
        let m = nudge_targets_sql(true);
        assert!(!m.contains(ASSIGNED_HERE));
        assert_eq!(m.len() + ASSIGNED_HERE.len(), base.len());
    }

    #[test]
    fn pull_wake_only_reads_the_wake_shape() {
        let (c, k) = pull_sqls_alone();
        for sql in [&c, &k] {
            assert!(sql.contains(&format!(
                "from {} ib join message im",
                crate::core::wake_only::UNREAD_SHAPE
            )));
            assert!(!sql.contains("pw.inbox_id"));
        }
        // 늘 깨움 행 판이다(E3-5).
        assert_eq!(pull_sqls_now(), (c.as_str(), k.as_str()));
    }

    /// 안 읽힌 글 조각은 조인으로 풀리지 않는다 — 네 문장 모두 `offset 0` 이 한 번 있다.
    #[test]
    fn the_unread_piece_stays_a_per_work_lookup() {
        let (c, k) = pull_sqls_now();
        for sql in [PULL_CANDIDATE_SQL, PULL_CLAIM_SQL, c, k] {
            assert_eq!(
                sql.matches("= w.thread_root_id offset 0)").count(),
                1,
                "{sql}"
            );
        }
    }

    #[test]
    fn pull_wake_statements_only_add_the_open_wake_condition() {
        let open = " and exists (select 1 from wake pw where pw.inbox_id = ib.id and pw.state in ('pending', 'delivered'))";
        for (wake, plain) in [
            (PULL_CANDIDATE_WAKE_SQL, PULL_CANDIDATE_SQL),
            (PULL_CLAIM_WAKE_SQL, PULL_CLAIM_SQL),
        ] {
            assert_eq!(wake.matches(open).count(), 1, "{wake}");
            assert_eq!(wake.replacen(open, "", 1), plain);
            assert!(wake.contains(&format!("ib.read_at is null{open} and coalesce(")));
        }
        assert_eq!(pull_sqls(false), (PULL_CANDIDATE_SQL, PULL_CLAIM_SQL));
        assert_eq!(
            pull_sqls(true),
            (PULL_CANDIDATE_WAKE_SQL, PULL_CLAIM_WAKE_SQL)
        );
    }

    #[test]
    fn switch_default_off() {
        assert!(!switch_on(None));
        assert!(!switch_on(Some("")));
        assert!(!switch_on(Some("shadow")));
        assert!(!switch_on(Some("0")));
        assert!(switch_on(Some("on")));
        assert!(switch_on(Some(" TRUE ")));
        assert!(switch_on(Some("1")));
    }

    #[test]
    fn lease_is_clamped() {
        assert_eq!(lease_secs(None), LEASE_DEFAULT_SECS);
        assert_eq!(lease_secs(Some(0)), LEASE_MIN_SECS);
        assert_eq!(lease_secs(Some(-5)), LEASE_MIN_SECS);
        assert_eq!(lease_secs(Some(86_400)), LEASE_MAX_SECS);
        assert_eq!(lease_secs(Some(120)), 120);
    }

    #[test]
    fn privileges_never_delete_and_stay_out_of_the_operator_core_gate() {
        assert!(WORK_CLAIM_PRIVILEGES.iter().all(|(_, p)| *p != "DELETE"));
        // 이 표의 GRANT 가 늦어도 오퍼레이터 코어는 떠야 한다.
        for (t, _) in crate::write::OPERATOR_PRIVILEGES {
            assert_ne!(*t, "work_claim");
        }
    }

    #[test]
    fn every_write_is_bound_to_the_operator_and_a_live_row() {
        for sql in [RENEW_SQL, RELEASE_SQL, NOTE_TURN_SQL, NOTE_LEASE_SQL] {
            assert!(sql.contains("c.operator_id = $1::uuid"), "{sql}");
            assert!(
                sql.contains("c.released_at is null and c.lease_expires_at > now()"),
                "{sql}"
            );
        }
        // 펜싱: 갱신·놓기·턴 적기는 잡을 때 받은 횟수가 같을 때만 닿는다.
        assert!(RENEW_SQL.contains("c.attempts = h.attempts"));
        for sql in [RELEASE_SQL, NOTE_TURN_SQL, NOTE_LEASE_SQL] {
            assert!(sql.contains("c.attempts = $4::int"), "{sql}");
        }
        // 턴 잇기는 줄의 에이전트·작업의 스레드가 임대와 같을 때만 닿는다.
        assert!(NOTE_LEASE_SQL.contains("c.agent_id = $5::uuid"));
        assert!(NOTE_LEASE_SQL.contains("w.thread_root_id = $6::uuid"));
        // 잡는 문장과 갱신은 허용 표·회수·개인 자격증명 규칙을 스스로 본다.
        assert!(CLAIM_SQL.contains("al.operator_id = $1::uuid"));
        assert!(RENEW_SQL.contains("al.agent_id = c.agent_id and al.operator_id = c.operator_id"));
        for sql in [
            CANDIDATE_SQL,
            CLAIM_SQL,
            RENEW_SQL,
            PULL_CANDIDATE_SQL,
            PULL_CLAIM_SQL,
        ] {
            assert!(sql.contains("o.revoked_at is null"), "{sql}");
            assert!(sql.contains("a.deleted_at is null"), "{sql}");
            assert!(
                sql.contains("cfg.owner_account_id = o.owner_account_id"),
                "{sql}"
            );
        }
        // 갱신은 작업이 아직 열려 있고 담당이 그대로일 때만 닿는다.
        assert!(RENEW_SQL.contains(
            "w.id = c.work_id and w.closed_at is null and w.assignee_account_id = c.agent_id"
        ));
        assert!(CLAIM_SQL.contains("skip locked"));
        // 스레드 좁히기는 후보를 줄이기만 한다 — 자격 술어와 `and` 로 붙는다.
        for sql in [CANDIDATE_SQL, CLAIM_SQL] {
            assert!(
                sql.contains("and ($4::uuid is null or w.thread_root_id = $4::uuid)"),
                "{sql}"
            );
        }
        // 후보 보기는 아무것도 잠그지 않고, 뿌리 잠금은 트랜잭션과 함께 풀린다.
        assert!(!CANDIDATE_SQL.contains("for update"));
        assert!(ROOT_LOCK_SQL.contains("pg_advisory_xact_lock"));
    }

    #[test]
    fn pull_only_takes_work_with_unread_input_and_backs_off() {
        for sql in [PULL_CANDIDATE_SQL, PULL_CLAIM_SQL] {
            // 자격은 좁힌 잡기와 같은 문장이다 — 인증된 연결의 오퍼레이터 허용 표.
            assert!(sql.contains("al.operator_id = $1::uuid"), "{sql}");
            assert!(sql.contains("ib.account_id = w.assignee_account_id and ib.read_at is null"));
            assert!(sql.contains("coalesce(im.thread_root_id, im.id) = w.thread_root_id"));
            assert!(sql.contains(&format!(
                "least(pb.attempts, {PULL_BACKOFF_MAX_STEPS}) * {PULL_BACKOFF_STEP_SECS}"
            )));
        }
        // 좁힌 잡기는 인박스를 읽지 않는다(권한이 없어도 돈다).
        for sql in [CANDIDATE_SQL, CLAIM_SQL] {
            assert!(!sql.contains("inbox"), "{sql}");
        }
        assert_eq!(Refusal::PullDisabled.code(), "work_pull_disabled");
    }

    #[test]
    fn held_pairs_are_checked_before_the_database() {
        let id = "00000000-0000-4000-8000-000000000001".to_string();
        let held = |attempts| Held {
            work_id: id.clone(),
            attempts,
        };
        assert!(held_ok(&[held(1)]));
        assert!(!held_ok(&[held(0)]));
        assert!(!held_ok(&[Held {
            work_id: "nope".into(),
            attempts: 1
        }]));
        assert!(!held_ok(&vec![held(1); IDS_MAX + 1]));
    }

    #[test]
    fn reasons_round_trip() {
        for r in [
            ReleaseReason::Done,
            ReleaseReason::Failed,
            ReleaseReason::Released,
        ] {
            assert_eq!(ReleaseReason::parse(r.as_str()), Some(r));
        }
        assert_eq!(ReleaseReason::parse("expired"), None);
    }

    #[test]
    fn bad_ids_are_refused_before_the_database() {
        assert!(ids_ok(&[]));
        assert!(!ids_ok(&["nope".to_string()]));
        assert!(!ids_ok(&vec![
            "00000000-0000-4000-8000-000000000001"
                .to_string();
            IDS_MAX + 1
        ]));
    }
}
