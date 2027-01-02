//! 턴 임대(S5.3 C6b) — TS `services/secretAccess.ts` 의 `issueTurnLease`·`renewTurnLease`·`endTurnLease` 를 옮긴다.
//! 러너가 멘션의 턴을 시작하기 직전에 받는 임대로, reveal·머지·위임 키가 이 임대 행을 본다(비밀 보관소 PR 2·157 다시 주기).
//!
//! - 문장은 TS 가 정본이다 — `golden/sql_fragments.json` 의 `turn_lease_*` 를 그대로 쓰고(`rustSqlFragments.test.ts` 가 묶는다),
//!   시간 상수도 같은 골든의 `turn_lease_consts` 에서 읽는다.
//! - 이중 발급 막기: TS 와 **같은 열쇠**(`pg_advisory_xact_lock(hashtext('lease:<agent>:<cause>'))`)로 같은 (에이전트, 멘션)의 발급을
//!   줄 세운다. 그래서 TS 와 Rust 가 같은 DB 에서 동시에 발급해도 한 부름에 살아 있는 임대는 하나다(`rustFrontDb.test.ts` 동시 시험).
//! - 시각: TS 는 앱 시계(`now`)를 쓴다. 여기서는 트랜잭션의 DB `now()` 를 밀리초로 자른 값 하나를 판정·쓰기에 같이 쓴다
//!   (TS 가 쓴 행과 같은 정밀도 — 만료 시각 글자가 같은 꼴로 나온다).
//! - 자동화 위임장(⑤b, TS `automationMandateForCause`)도 여기서 한다: 원인 글·깨움 행에 키가 없고 그 글이 키를 줄 수 있는
//!   자동화 회차 글이면, 맡긴 사람(자동화 소유자)이 **지금도** 그 에이전트를 정할 수 있는지 같은 tx 안에서 다시 보고
//!   (자동화, 에이전트 소유자)당 하나인 위임장을 만들거나 잇는다. 문장 넷은 골든 `turn_lease_automation_*` 그대로다.
//! - 배선은 [`super::turn_lease_routes`](C6b-2).
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 발급·다시 주기·늘리기·끝내기가 쓰는 권한 — homelab GRANT 와 같아야 한다. 하나라도 없으면 C6b-2 배선이 서지 않는다(TS 에 남는다).
/// 임대 행은 넣고, `ended_at`·`expires_at`·`last_renewed_at` 세 칸만 고친다. 자동화 위임장(⑤b)은 회차·자동화 행을 읽고
/// 위임장 행을 넣고 `last_activity_at` 한 칸만 고친다.
pub const TURN_LEASE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "INSERT"),
    ("secret_turn_lease.ended_at", "UPDATE"),
    ("secret_turn_lease.expires_at", "UPDATE"),
    ("secret_turn_lease.last_renewed_at", "UPDATE"),
    ("audit_log", "INSERT"),
    ("automation_run.automation_id", "SELECT"),
    ("automation_run.message_id", "SELECT"),
    ("automation_run.trigger_kind", "SELECT"),
    ("automation_run.initiated_by", "SELECT"),
    ("automation.id", "SELECT"),
    ("automation.owner_id", "SELECT"),
    ("automation.channel_id", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.approved_at", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("automation.mandate_session_at", "SELECT"),
    ("mandate.id", "SELECT"),
    ("mandate.automation_id", "SELECT"),
    ("mandate.owner_account_id", "SELECT"),
    // 원인 줄이 스레드 머리에서 새로 선 위임장을 찾을 때 읽는다(맡긴 사람·머리·채널 대조).
    ("mandate.delegator_account_id", "SELECT"),
    ("mandate.root_message_id", "SELECT"),
    ("mandate.thread_root_id", "SELECT"),
    ("mandate.channel_id", "SELECT"),
    ("mandate.ended_at", "SELECT"),
    // TOUCH 문장의 `greatest(last_activity_at, …)` 가 이 칸을 읽는다 — UPDATE 만으로는 모자라다.
    ("mandate.last_activity_at", "SELECT"),
    ("mandate", "INSERT"),
    ("mandate.last_activity_at", "UPDATE"),
];

struct Sql {
    /// 원인 줄 — 깨움 행에서 읽는다(EC, [`super::wake_cause`]).
    cause: String,
    used: String,
    prior: String,
    claim_moved: String,
    end_prior: String,
    insert: String,
    /// [`Sql::insert`] + `auth_work_id`(마이그레이션 280) — 이을 일을 정확히 알 때만 쓴다.
    insert_with_work: String,
    end: String,
    renew: String,
    automation_run: String,
    automation_mandate_insert: String,
    automation_mandate_live: String,
    automation_mandate_touch: String,
    ttl_ms: i64,
    max_ms: i64,
    renew_ms: i64,
    inbox_max_age_ms: i64,
    reissue_stale_ms: i64,
    max_reissues: i64,
}

/// 원인 글 `cause`·에이전트 `agent`(둘 다 SQL 식)의 자동화 회차 — 자동화 위임장과 같은 골든 조건을 다른 문장 안에 끼운다.
/// 줄은 `automationId`·`delegatorId`·`ownerId`·`channelId` 다. 안쪽 별칭(`r`·`a`·`m`·`c`)은 식의 별칭과 겹치면 안 된다.
pub(crate) fn automation_run_expr(cause: &str, agent: &str) -> String {
    let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
        .expect("golden/sql_fragments.json");
    let golden = v["turn_lease_automation_run"]
        .as_str()
        .expect("golden fragment turn_lease_automation_run");
    assert!(golden.contains("$1::uuid") && golden.contains("$2::uuid"));
    golden.replace("$1::uuid", cause).replace("$2::uuid", agent)
}

/// 임대 넣기 문장(골든)에 `auth_work_id` 칸을 더한다. 값은 마지막 자리(`$12`)다.
fn insert_with_work(golden: &str) -> String {
    let out = golden
        .replacen("reissue_of)", "reissue_of, auth_work_id)", 1)
        .replacen("$11::uuid)", "$11::uuid, $12::uuid)", 1);
    assert!(out.contains("reissue_of, auth_work_id)") && out.contains("$11::uuid, $12::uuid)"));
    format!("with x as ({out}) select id::text from x")
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        let consts: Vec<i64> = frag("turn_lease_consts")
            .split(',')
            .map(|n| n.parse().expect("turn_lease_consts"))
            .collect();
        let [ttl_ms, max_ms, renew_ms, inbox_max_age_ms, reissue_stale_ms, max_reissues] =
            consts[..]
        else {
            panic!("turn_lease_consts: six numbers");
        };
        let cause = |inner: &str| {
            format!(
                "select c.\"channelId\"::text, c.\"threadRootId\"::text, c.\"mandateId\"::text, c.\"principalId\"::text, \
                   (extract(epoch from c.\"inboxAt\") * 1000)::int8 from ({inner}) c"
            )
        };
        Sql {
            cause: cause(&super::wake_cause::lease_cause(&frag("turn_lease_cause"))),
            used: frag("turn_lease_used"),
            prior: format!(
                "select p.id::text, p.\"operatorId\"::text, p.ended, p.\"lastBeat\"::text, \
                   (extract(epoch from p.\"lastBeat\") * 1000)::int8, p.total::int8 from ({}) p",
                frag("turn_lease_prior")
            ),
            claim_moved: frag("turn_lease_claim_moved"),
            end_prior: frag("turn_lease_end_prior"),
            insert: format!(
                "with x as ({}) select id::text from x",
                frag("turn_lease_insert")
            ),
            insert_with_work: insert_with_work(&frag("turn_lease_insert")),
            end: frag("turn_lease_end"),
            renew: format!(
                "with x as ({}) select to_char(x.\"expiresAt\" at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') from x",
                frag("turn_lease_renew")
            ),
            automation_run: format!(
                "select x.\"automationId\"::text, x.\"delegatorId\"::text, x.\"ownerId\"::text, x.\"channelId\"::text from ({}) x",
                frag("turn_lease_automation_run")
            ),
            automation_mandate_insert: format!(
                "with x as ({}) select id::text from x",
                frag("turn_lease_automation_mandate_insert")
            ),
            automation_mandate_live: format!(
                "select y.id::text from ({}) y",
                frag("turn_lease_automation_mandate_live")
            ),
            automation_mandate_touch: frag("turn_lease_automation_mandate_touch"),
            ttl_ms,
            max_ms,
            renew_ms,
            inbox_max_age_ms,
            reissue_stale_ms,
            max_reissues,
        }
    })
}

/// 끝난 임대 뒤의 새 부름인가(SF-A) — 이 (에이전트, 글)의 **가장 새 임대보다 뒤에 선** 열린 깨움 행이 있나.
///
/// - 깨움 행은 서버만 쓴다. 임대 하나는 자기보다 먼저 선 깨움을 모두 쓴 것으로 치므로, 깨움 행 하나로 받는 새 임대는 많아야 하나다
///   (끝난 턴이 같은 깨움으로 임대를 다시 받는 길은 그대로 막혀 있다).
/// - 임대의 `created_at` 은 밀리초로 자른 값이라, 같은 밀리초 안에서 임대보다 먼저 선 깨움이 「뒤」로 읽히지 않게 1ms 를 띄운다.
/// - 읽는 칸은 원인 줄·앞 임대 문장이 이미 읽는 칸뿐이다(`wake` 의 계정·글·상태·시각, 임대의 `created_at`) — 새 GRANT 없음.
const REWAKE_SQL: &str = "select 1 from wake w \
     where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state in ('pending', 'delivered') \
       and w.created_at > $3::timestamptz \
       and w.created_at >= (select max(l.created_at) from secret_turn_lease l \
                             where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid) + interval '1 millisecond' \
     limit 1";

/// H12-B″ — 끝난 앞 임대(`$1`)로 돈 턴이 구독 한도에 닿았나. 그 임대 줄의 `limit_noted_at`(마이그레이션 323)만 본다.
///
/// - 칸은 서버만 쓴다(오퍼레이터의 한도 알림 → [`super::cred_limit::report_quota`] — 그 임대의 토큰으로 온 알림이 **그 임대의** 자격 줄에
///   표지를 세웠을 때, 임대가 살아 있는 동안만). 그래서 러너가 「다시 달라」고 우겨서는 이 길이 열리지 않는다.
/// - (자격 줄, 기기)마다 한 줄인 표지의 시각은 보지 않는다 — 같은 풀의 다른 턴이 뒤이어 한도에 닿으면 덮이고, 한도에 안 닿은 턴에게도
///   이웃의 표지가 제 창 안으로 보인다.
/// - 새 임대를 받으면 그 임대가 가장 새 임대가 되고 그 칸은 비어 있으므로, 한도 하나로 받는 새 임대는 많아야 하나다
///   (두 번째 한도는 새 임대에 새로 적혀야 한다 — 러너 장부는 1회로 더 좁힌다).
pub const QUOTA_REWAKE_SQL: &str = "select 1 from secret_turn_lease l \
      where l.id = $1::uuid and l.ended_at is not null and l.limit_noted_at is not null";

/// 임대 줄에 적을 권한([`super::cred_limit::LEASE_LIMIT_PRIVILEGES`])이 없는 서버의 [`QUOTA_REWAKE_SQL`] — 앞 판의 규칙이다: 앞 임대의
/// `[created_at, ended_at]` 안에 그 줄·그 기기의 표지가 적혔나. 이웃 턴의 한도가 표지를 덮으면 놓친다.
pub const QUOTA_REWAKE_BY_MARK_SQL: &str = "select 1 from secret_turn_lease l \
       join exec_credential_limit lm on lm.credential_id = l.credential_id and lm.operator_id = l.operator_id \
      where l.id = $1::uuid and l.ended_at is not null and lm.reason in ('quota', 'unreachable') \
        and lm.noted_at >= l.created_at and lm.noted_at <= l.ended_at \
      limit 1";

/// 되돌린 임대를 적고 읽는 권한(마이그레이션 334). 없으면 되돌리기도 보통 끝내기로 다룬다.
pub const LEASE_HANDBACK_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.handed_back_at", "SELECT"),
    ("secret_turn_lease.handed_back_at", "UPDATE"),
];

/// 한 부름이 되돌리기로 새 임대를 받는 최대 횟수 — 러너가 뜨자마자 물러나기를 되풀이해도 여기서 멎는다.
pub const HANDBACK_MAX: i64 = 5;

/// 끝난 앞 임대(`$1`)가 러너가 물러나며 되돌린 것인가 — 그 부름(`$2` 에이전트, `$3` 글)에서 되돌린 수가 `$4` 를 넘지 않을 때만.
/// 새 임대는 이 칸이 비어 있으므로 되돌리기 하나로 받는 새 임대는 하나다. 부름이 아직 열려 있는지는 원인 줄이 먼저 본다 —
/// 사람이 멈췄거나 처리된 부름은 여기 닿지 않는다.
pub const HANDBACK_REWAKE_SQL: &str = "select 1 from secret_turn_lease l \
      where l.id = $1::uuid and l.ended_at is not null and l.handed_back_at is not null \
        and (select count(*) from secret_turn_lease n \
              where n.agent_id = $2::uuid and n.cause_message_id = $3::uuid and n.handed_back_at is not null) <= $4::int8";

/// 되돌리기 — 토큰이 맞는 살아 있는 자기 임대만([`end`] 와 같은 조건) 끝내며 되돌린 때를 적는다.
pub const HAND_BACK_SQL: &str = "update secret_turn_lease set ended_at = now(), handed_back_at = now() \
      where id = $1::uuid and token_hash = $2 and agent_id = $3::uuid and ended_at is null";

static HANDBACK_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 되돌리기를 켠다 — [`LEASE_HANDBACK_PRIVILEGES`] 를 확인한 `main.rs` 만 부른다.
pub fn enable_handback() {
    HANDBACK_OK.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn handback_on() -> bool {
    HANDBACK_OK.load(std::sync::atomic::Ordering::Relaxed)
}

/// V10b 기기 넘김 — 발급 길이 더 읽는 표(쓰기 역할). 하나라도 없으면 기동 때 켜지 않는다([`enable_handover`]) — 지금 동작 그대로다.
pub const LEASE_HANDOVER_PRIVILEGES: &[(&str, &str)] = &[
    ("work_claim", "SELECT"),
    ("work", "SELECT"),
    ("agent_thread_claim", "SELECT"),
];

/// V10b ㉡ — 묻는 오퍼레이터(`$1`)가 그 에이전트(`$2`)·채널(`$3`)·스레드(`$4`)의 **살아 있는** 잡은 줄을 쥐었나.
///
/// - 열쇠는 `work_claim::NOTE_LEASE_SQL` 과 같은 (오퍼레이터, 에이전트, 스레드, 살아 있음)이다. 러너가 넘긴 작업 id 로 좁히지 않는다 —
///   잡은 작업과 턴이 맡은 작업이 다를 수 있다([`super::work_run`] 머리말).
/// - 이 줄은 **좁히는 조건**일 뿐이다: 줄이 있다고 열리는 길은 없고, 없거나 못 읽으면 지금처럼 `lease_used` 다.
pub const HANDOVER_CLAIM_SQL: &str = "select 1 from work_claim c join work w on w.id = c.work_id       where c.operator_id = $1::uuid and c.agent_id = $2::uuid         and w.channel_id = $3::uuid and w.thread_root_id = $4::uuid         and c.released_at is null and c.lease_expires_at > now()       limit 1";

/// V10b ㉢ — 그 (에이전트, 채널, 스레드)에 묻는 holder(`$4`)가 **묻는 오퍼레이터(`$5`)로 잡은** 살아 있는 스레드 임대 줄을 쥐었고,
/// 그 밖의 살아 있는 줄이 하나도 없나. 같은 기기 길의 `turn_lease_claim_moved` 는 작업 열쇠를 안 봐서 작업이 다른 두 러너가 같이
/// 살아 있어도 참이다 — 기기를 넘길 때는 옛 러너의 스레드 박동이 끊겼다는 것까지 본다.
///
/// holder 글자는 요청에서 오므로 그것만으로 「묻는 쪽의 줄」을 정하지 않는다(security C1): 줄의 오퍼레이터는 잡을 때 인증에서 적힌다
/// ([`super::turn_cap`]). 오퍼레이터를 모르는 줄(옛 판이 넣은 것)은 묻는 쪽의 줄로 치지 않고, 남의 줄로는 친다(닫힌 쪽).
pub const HANDOVER_THREAD_SQL: &str = "select exists(select 1 from agent_thread_claim \
          where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid \
            and holder = $4 and operator_id = $5::uuid and expires_at > now()) \
    and not exists(select 1 from agent_thread_claim \
          where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid \
            and (holder <> $4 or operator_id is distinct from $5::uuid) and expires_at > now())";

/// V10c — 그 부름(`$1` 에이전트, `$2` 글)의 임대가 **다른 오퍼레이터**(`$3` 이 아님)에서 아직 살아 있고 박동이 신선한가
/// (`$4` 초 안). 참이면 그 기기가 턴을 돌리는 중이다 — 러너는 실패 글 없이 물러나 기다린다.
pub const HELD_ELSEWHERE_SQL: &str = "select 1 from secret_turn_lease \
     where agent_id = $1::uuid and cause_message_id = $2::uuid and operator_id <> $3::uuid \
       and ended_at is null and expires_at > now() \
       and coalesce(last_renewed_at, created_at) > now() - make_interval(secs => $4::float8) \
     limit 1";

/// V10b — 끝난 임대(`$1`, 토큰 해시 `$2`, 에이전트 `$3`, 오퍼레이터 `$4`)가 **다른 오퍼레이터에게 다시 주기로** 끝났나.
/// 뒤 임대는 같은 (에이전트, 원인 글)의 행이고 `reissue_of` 로 이 임대를 가리킨다. 늘리기가 빈손일 때만 묻는다.
pub const SUPERSEDED_SQL: &str = "select 1 from secret_turn_lease l        join secret_turn_lease n on n.agent_id = l.agent_id and n.cause_message_id = l.cause_message_id         and n.reissue_of = l.id       where l.id = $1::uuid and l.token_hash = $2 and l.agent_id = $3::uuid and l.operator_id = $4::uuid         and l.ended_at is not null and n.operator_id <> l.operator_id       limit 1";

/// 기동 때 [`LEASE_HANDOVER_PRIVILEGES`] 가 다 있었나(`main.rs`).
static HANDOVER_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 기기 넘김 길을 연다 — 권한을 확인한 `main.rs` 만 부른다. 스위치가 꺼져 있으면 열어도 달라지는 것이 없다.
pub fn enable_handover() {
    HANDOVER_OK.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 스위치 글자 → 켬인가(순수). `on` 만 켬이다.
pub fn parse_handover(raw: &str) -> bool {
    raw == "on"
}

/// 이 에이전트의 임대에 기기 넘김이 켜져 있나 — 권한이 있고 스위치(`HARKROOM_LEASE_HANDOVER`, 시험 범위는 에이전트 계정)가 `on`.
fn handover_on(agent_id: &str) -> bool {
    HANDOVER_OK.load(std::sync::atomic::Ordering::Relaxed)
        && parse_handover(super::switches::read_for(
            &super::switches::LEASE_HANDOVER,
            Some(agent_id),
        ))
}

/// V10d 측정 — 기기 넘김 한 걸음([`super::measure::KIND_LEASE_HANDOVER`]). `agent_id` 는 인증된 러너의 에이전트다. 값이 시험 범위
/// 줄에서 왔으면 시험 표지를 붙인다. 기록만 하고 답은 바꾸지 않는다. `handed` 는 넘김마다, 나머지는 같은 열쇠에 간격마다 한 번.
pub fn note_handover(
    agent_id: &str,
    place: Option<(&str, &str)>,
    ref_id: &str,
    outcome: &'static str,
    value: Option<i64>,
) {
    if outcome != "handed"
        && !super::measure::due(
            format!("lease.handover:{outcome}:{agent_id}:{ref_id}"),
            super::measure::V10_NOTE_EVERY,
        )
    {
        return;
    }
    let trial =
        super::switches::read_traced(&super::switches::LEASE_HANDOVER, Some(agent_id)).trial;
    super::measure::record(super::measure::lease_handover_event(
        agent_id, place, ref_id, outcome, value, trial,
    ));
}

/// 앞 임대의 기기(`operator_id`)에서 이 에이전트의 러너가 끝난 것을 **확인했나**. 그 기기가 지금 이 서버에 붙어 있고, 이번 연결에서
/// 떠 있는 러너를 알렸고, 그 가운데 이 에이전트의 것이 없을 때만 참이다. 꺼져 있거나 다른 서버 프로세스에 붙었으면 모르는 것이라 거짓이다.
fn runner_gone(operator_id: &str, agent_id: &str) -> bool {
    super::operator_hub::process_hub().is_some_and(|h| {
        let on = h.agent_on(operator_id, agent_id);
        on.online && on.reported && on.runners == 0
    })
}

/// V10b 판정(순수) — 다른 오퍼레이터에게 다시 줘도 되나. 셋이 **모두** 참이어야 한다: ㉠ 앞 임대 박동 끊김 ㉡ 묻는 오퍼레이터의
/// 살아 있는 잡은 줄, 또는 옛 기기의 러너가 끝난 것을 확인함([`runner_gone`]) ㉢ 묻는 holder 만 스레드 임대를 쥠. 스레드 임대가 넘어온 것(`claim_moved`)만으로는 넘기지 않는다.
pub fn handover_ok(on: bool, stale: bool, claim_or_gone: bool, holds_thread_alone: bool) -> bool {
    on && stale && claim_or_gone && holds_thread_alone
}

/// 한도 표지 길을 물을 수 있나 — 표지가 적히는 때(단계 고르기 `on` + 표지 적기·한도 알림 켜짐)와 같다. 꺼져 있으면 표지가 없으니 묻지 않는다
/// (그 칸의 GRANT 가 없을 수도 있다).
fn quota_rewake_enabled() -> bool {
    super::cred_limit::limit_report_enabled() && super::cred_limit::marks_on()
}

/// 부름당 다시 주기 한도.
pub(crate) fn max_reissues() -> i64 {
    sql().max_reissues
}

/// TS `sha256` — 토큰은 해시만 저장한다.
fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// TS `randomBytes(32).toString('base64url')`.
fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("os random");
    URL_SAFE_NO_PAD.encode(b)
}

/// TS `LeaseIssue.reissue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reissue {
    pub old_lease_id: String,
    pub since_last_beat_sec: i64,
    /// `"thread_claim"` | `"stale_beat"` | `"device_handover"`(V10b — 다른 오퍼레이터에게 넘김).
    pub via: &'static str,
}

/// 평문 `token` 은 응답 한 곳에만 나간다 — `Debug` 는 손으로 써서 가린다(로그·tracing 에 `{:?}` 로 새지 않게).
#[derive(Clone, PartialEq, Eq)]
pub struct Issued {
    pub lease_id: String,
    pub token: String,
    pub channel_id: String,
    pub thread_root_id: String,
    /// TS `toISOString()` 꼴.
    pub expires_at: String,
    pub waited_sec: i64,
    pub reissue: Option<Reissue>,
    /// X3a — 발급 tx 에서 고른 자격(발급 때 고르기가 꺼져 있으면 None). 커밋 뒤 `lease_pick::after_commit` 에 넘긴다.
    pub pick: Option<Box<super::lease_pick::LeasePick>>,
}

impl std::fmt::Debug for Issued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issued")
            .field("lease_id", &self.lease_id)
            .field("token", &"<redacted>")
            .field("channel_id", &self.channel_id)
            .field("thread_root_id", &self.thread_root_id)
            .field("expires_at", &self.expires_at)
            .field("waited_sec", &self.waited_sec)
            .field("reissue", &self.reissue)
            .field("pick", &self.pick)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    Ok(Issued),
    /// TS `not_invoked` — 이 에이전트가 최근에 그 글로 불리지 않았다(읽지 않은 6시간 안 인박스 항목 없음).
    NotInvoked,
    /// 열린 부름은 있으나 6시간보다 오래됐다 — [`Issue::NotInvoked`] 와 같이 임대를 주지 않고, 까닭만 가른다.
    CallTooOld,
    /// TS `lease_used` — 그 부름에 이미 임대를 줬고 다시 주기 조건도, 새 부름([`REWAKE_SQL`])도, 앞 임대의 한도([`QUOTA_REWAKE_SQL`])도 아니다.
    LeaseUsed,
    /// X4a·security C2 — 단계 고르기(`HARKROOM_CRED_TIER=on`)가 「기다림」을 냈다: `T*` 단계 줄이 이 기기에서 다 바쁘거나 없다.
    /// 임대를 **만들지 않는다**(발급 tx 를 통째로 되돌린다) — 턴이 시작되지 않고 부름은 그대로 남는다.
    TierWait {
        t_star: i16,
    },
    /// C3 — 잡은 줄 문지기(`HARKROOM_CLAIM_BASIS=enforce`)가 거절했다. 임대를 **만들지 않는다**(발급 tx 를 통째로 되돌린다) —
    /// 턴이 시작되지 않고 부름은 그대로 남는다. 좁히는 조건이다: 다른 문지기를 다 지난 물음에만 닿는다.
    NoClaim {
        channel_id: String,
        thread_root_id: String,
        refused: super::claim_basis::Refused,
    },
}

/// 원인 글 한 줄: 채널·스레드·위임장·principal·인박스 시각(epoch ms).
pub type CauseRow = (String, String, Option<String>, Option<String>, i64);
/// 앞 임대: id·오퍼레이터·끝남·마지막 박동(글자·epoch ms)·이 부름의 행 수.
type PriorRow = (String, String, bool, String, i64, i64);

/// 트랜잭션 시각 — 밀리초로 자른 `now()` 의 글자와 epoch ms.
async fn tx_now(tx: &mut sqlx::PgConnection) -> Result<(String, i64), sqlx::Error> {
    sqlx::query_as(
        "select date_trunc('milliseconds', now())::text, (extract(epoch from date_trunc('milliseconds', now())) * 1000)::int8",
    )
    .fetch_one(tx)
    .await
}

/// 원인 글 한 줄을 깨움 행에서 읽는다(EC).
pub async fn cause_row(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    cause_message_id: &str,
    min_inbox: &str,
) -> Result<Option<CauseRow>, sqlx::Error> {
    sqlx::query_as(sql().cause.as_str())
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(min_inbox)
        .fetch_optional(&mut *conn)
        .await
}

/// 원인 글로 칠 가장 이른 깨움 시각 — `now` 에서 `inbox_max_age_ms` 앞.
async fn inbox_floor(conn: &mut sqlx::PgConnection, now: &str) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("select ($1::timestamptz - make_interval(secs => $2::float8))::text")
        .bind(now)
        .bind(sql().inbox_max_age_ms as f64 / 1000.0)
        .fetch_one(conn)
        .await
}

/// 이 (에이전트, 글)의 가장 새 임대.
async fn prior_lease(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    cause_message_id: &str,
) -> Result<Option<PriorRow>, sqlx::Error> {
    sqlx::query_as(sql().prior.as_str())
        .bind(agent_id)
        .bind(cause_message_id)
        .fetch_optional(conn)
        .await
}

/// 끝난 앞 임대 `prior_id` 뒤에 임대를 새로 줄 부름인가 — 발급과 미리 읽기([`foresee`])가 같이 쓴다. 읽기만 한다.
async fn woken_again(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    cause_message_id: &str,
    min_inbox: &str,
    prior_id: &str,
) -> Result<bool, sqlx::Error> {
    // 끝난 임대 뒤에 **새로 선** 열린 깨움 행이 있으면 새 부름이다(같은 글로 다시 깨운 것 — 예: 자기 조각의 결말 깨움).
    // 다시 주기가 아니라 새 임대다: 오퍼레이터가 달라도 되고 `reissue_of` 는 비운다.
    let rewoken = sqlx::query(REWAKE_SQL)
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(min_inbox)
        .fetch_optional(&mut *conn)
        .await?
        .is_some();
    // 러너가 물러나며 되돌린 부름 — 턴은 이미 끝났고 재시도만 남았다. 다음 러너가 새 임대로 이어받는다(`reissue_of` 는 비운다 —
    // 앞 임대의 1회 승인은 잇지 않는다).
    if !rewoken
        && handback_on()
        && sqlx::query(HANDBACK_REWAKE_SQL)
            .bind(prior_id)
            .bind(agent_id)
            .bind(cause_message_id)
            .bind(HANDBACK_MAX)
            .fetch_optional(&mut *conn)
            .await?
            .is_some()
    {
        return Ok(true);
    }
    // H12-B″ — 새 깨움 행이 없어도, 끝난 앞 임대로 돈 턴이 한도에 닿았으면 같은 부름을 한 번 더 돌린다
    // (러너가 한도로 끝난 턴을 실패 글 대신 다시 줄 세운 것). 새 임대의 자격은 아래 고르기가 표지를 보고 다시 고른다.
    Ok(rewoken
        || (quota_rewake_enabled()
            && sqlx::query(if super::cred_limit::lease_limit_enabled() {
                QUOTA_REWAKE_SQL
            } else {
                QUOTA_REWAKE_BY_MARK_SQL
            })
            .bind(prior_id)
            .fetch_optional(&mut *conn)
            .await?
            .is_some()))
}

/// 이어진 모델 거절 횟수를 적는 문장 — `$3` 이 참이면 하나 올리고, 거짓이면 0 으로 돌린다(이미 0 이면 고치지 않는다).
/// 열린 깨움 행만 고친다: 새 부름은 새 행이라 0 부터 센다.
pub const MODEL_REJECT_SQL: &str = "with x as (update wake \
        set model_rejects = case when $3 then least(model_rejects + 1, 1000) else 0 end \
      where account_id = $1::uuid and message_id = $2::uuid and state in ('pending', 'delivered') \
        and ($3 or model_rejects <> 0) \
      returning model_rejects) \
    select coalesce(max(model_rejects), 0) from x";

/// 이 부름에서 「모델이 없거나 쓸 수 없다」가 이어진 횟수를 적고 지금 값을 준다. 열린 부름이 없으면 0.
pub async fn note_model_reject(
    pool: &PgPool,
    agent_id: &str,
    cause_message_id: &str,
    rejected: bool,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar(MODEL_REJECT_SQL)
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(rejected)
        .fetch_one(pool)
        .await
}

/// 곧 낼 임대에 적힐 값([`foresee`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreseen {
    pub channel_id: String,
    /// 자동화가 새로 세울 위임장은 비어 있다.
    pub mandate_id: Option<String>,
    pub work: Option<String>,
    /// 임대의 `shadow_principal_id` 에 적힐 값.
    pub asker: Option<String>,
}

/// 지금 이 오퍼레이터가 임대를 청하면 거기 적힐 값 — [`issue_gated`] 와 같은 함수로 읽기만 한다. 살아 있는 이 오퍼레이터의 임대가 없을 때
/// 부른다. 앞 임대 때문에 내주지 않을 부름이면 그 까닭이다. 부르는 쪽의 holder 를 모르므로 끝나지 않은 앞 임대는 박동이 끊긴
/// 이 오퍼레이터의 것만 지난다.
pub async fn foresee(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
) -> Result<Result<Foreseen, &'static str>, sqlx::Error> {
    let (now, now_ms) = tx_now(&mut *conn).await?;
    let min_inbox = inbox_floor(&mut *conn, &now).await?;
    let Some((channel_id, _, mandate_id, principal, _)) =
        cause_row(&mut *conn, agent_id, cause_message_id, &min_inbox).await?
    else {
        return Ok(Err("not_invoked"));
    };
    if let Some((id, operator, ended, _, last_beat_ms, total)) =
        prior_lease(&mut *conn, agent_id, cause_message_id).await?
    {
        if ended {
            if !woken_again(&mut *conn, agent_id, cause_message_id, &min_inbox, &id).await? {
                return Ok(Err("used"));
            }
        } else if operator != operator_id {
            return Ok(Err("other_operator"));
        } else if total > sql().max_reissues || now_ms - last_beat_ms < sql().reissue_stale_ms {
            return Ok(Err("used"));
        }
    }
    let asker = match super::principal_shadow::decide(
        &mut *conn,
        agent_id,
        cause_message_id,
        principal.as_deref(),
    )
    .await
    {
        super::principal_shadow::Decided::Known(d) => d.value,
        _ => None,
    };
    let work = super::wake_origin::lease_work(&mut *conn, agent_id, cause_message_id).await;
    Ok(Ok(Foreseen {
        channel_id,
        mandate_id,
        work,
        asker,
    }))
}

/// TS `issueTurnLease`. `claim_holder` 는 묻는 러너의 스레드 임대 holder(옛 러너는 없다).
pub async fn issue(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
    claim_holder: Option<&str>,
) -> Result<Issue, sqlx::Error> {
    issue_gated(
        pool,
        agent_id,
        operator_id,
        cause_message_id,
        claim_holder,
        handover_on(agent_id),
        super::claim_basis::gate_for(agent_id, operator_id),
    )
    .await
}

/// 잡은 줄 문지기 없이 — 넘김 전과 문장·판정이 같다(시험이 `handover` 만 갈아 부른다).
pub async fn issue_with(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
    claim_holder: Option<&str>,
    handover: bool,
) -> Result<Issue, sqlx::Error> {
    issue_gated(
        pool,
        agent_id,
        operator_id,
        cause_message_id,
        claim_holder,
        handover,
        None,
    )
    .await
}

/// [`issue`] 의 몸 — `handover` 는 기기 넘김(V10b)이 켜졌는가다. 거짓이면 문장·판정이 넘김 전과 한 글자도 다르지 않다.
/// `claim_gate` 는 잡은 줄 문지기(C3)다 — None 이면 그 문장이 돌지 않고, Some 이어도 거절을 더할 뿐 앞 판정을 바꾸지 않는다.
pub async fn issue_gated(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
    claim_holder: Option<&str>,
    handover: bool,
    claim_gate: Option<super::claim_basis::Gate>,
) -> Result<Issue, sqlx::Error> {
    let s = sql();
    let mut tx = pool.begin().await?;
    let (now, now_ms) = tx_now(&mut tx).await?;
    // 같은 (에이전트, 멘션) 의 동시 발급을 줄 세운다 — TS 와 같은 열쇠라 TS·Rust 사이에서도 줄이 선다.
    sqlx::query("select pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lease:{agent_id}:{cause_message_id}"))
        .execute(&mut *tx)
        .await?;
    let min_inbox = inbox_floor(&mut tx, &now).await?;
    let row = cause_row(&mut tx, agent_id, cause_message_id, &min_inbox).await?;
    let Some((channel_id, thread_root_id, mandate_id, principal_id, inbox_ms)) = row else {
        // 나이 조건만 뺀 같은 문장 — 줄이 있으면 막은 것은 나이뿐이다. 까닭을 가를 뿐 임대는 어느 쪽도 나가지 않는다.
        let too_old = cause_row(&mut tx, agent_id, cause_message_id, "-infinity")
            .await?
            .is_some();
        tx.rollback().await?;
        return Ok(if too_old {
            Issue::CallTooOld
        } else {
            Issue::NotInvoked
        });
    };
    let used = sqlx::query(s.used.as_str())
        .bind(agent_id)
        .bind(cause_message_id)
        .fetch_optional(&mut *tx)
        .await?
        .is_some();
    let mut reissue: Option<Reissue> = None;
    let mut rewake = false;
    if used {
        let prior = prior_lease(&mut tx, agent_id, cause_message_id).await?;
        let Some((prior_id, prior_op, prior_ended, last_beat, last_beat_ms, total)) = prior else {
            tx.rollback().await?;
            return Ok(Issue::LeaseUsed);
        };
        let stale = now_ms - last_beat_ms >= s.reissue_stale_ms;
        let claim_moved = match claim_holder {
            Some(h) if !prior_ended => sqlx::query(s.claim_moved.as_str())
                .bind(agent_id)
                .bind(&channel_id)
                .bind(&thread_root_id)
                .bind(h)
                .bind(&last_beat)
                .fetch_optional(&mut *tx)
                .await?
                .is_some(),
            _ => false,
        };
        if prior_ended {
            if !woken_again(&mut tx, agent_id, cause_message_id, &min_inbox, &prior_id).await? {
                tx.rollback().await?;
                return Ok(Issue::LeaseUsed);
            }
            rewake = true;
        } else {
            // V10b — 다른 오퍼레이터: 켜져 있고 ㉠㉡㉢ 이 모두 참일 때만 넘긴다. 하나라도 빠지거나 못 읽으면 아래에서 거절한다.
            let other = prior_op != operator_id;
            let handed = match claim_holder {
                Some(h) if other && handover && stale && total <= s.max_reissues => {
                    // 못 읽으면 거짓이다(닫힌 쪽으로) — 그러면 아래에서 거절하고 tx 를 되돌리므로 깨진 tx 로 더 가지 않는다.
                    let holds_claim = sqlx::query(HANDOVER_CLAIM_SQL)
                        .bind(operator_id)
                        .bind(agent_id)
                        .bind(&channel_id)
                        .bind(&thread_root_id)
                        .fetch_optional(&mut *tx)
                        .await
                        .is_ok_and(|r| r.is_some());
                    // 잡은 줄이 없어도, 옛 기기의 러너가 끝난 것을 확인했으면 두 번 돌 일이 없다.
                    let claim_or_gone = holds_claim || runner_gone(&prior_op, agent_id);
                    let holds_thread_alone = claim_or_gone
                        && sqlx::query_scalar::<_, bool>(HANDOVER_THREAD_SQL)
                            .bind(agent_id)
                            .bind(&channel_id)
                            .bind(&thread_root_id)
                            .bind(h)
                            .bind(operator_id)
                            .fetch_one(&mut *tx)
                            .await
                            .unwrap_or(false);
                    handover_ok(handover, stale, claim_or_gone, holds_thread_alone)
                }
                _ => false,
            };
            if (other && !handed) || !(stale || claim_moved) || total > s.max_reissues {
                // V10a 측정 — 다른 기기라 거절한 요청(답은 그대로). 러너가 되묻는 동안 (에이전트, 글)마다 간격에 한 번.
                if prior_op != operator_id
                    && super::measure::due(
                        format!("lease.other_device:{agent_id}:{cause_message_id}"),
                        super::measure::V10_NOTE_EVERY,
                    )
                {
                    super::measure::record(super::measure::lease_other_device_event(
                        agent_id,
                        &channel_id,
                        &thread_root_id,
                        cause_message_id,
                        round_div(now_ms - last_beat_ms, 1000),
                        stale,
                        claim_moved,
                        total,
                    ));
                }
                tx.rollback().await?;
                return Ok(Issue::LeaseUsed);
            }
            sqlx::query(s.end_prior.as_str())
                .bind(&prior_id)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            reissue = Some(Reissue {
                old_lease_id: prior_id,
                since_last_beat_sec: round_div(now_ms - last_beat_ms, 1000),
                via: if handed {
                    "device_handover"
                } else if stale {
                    "stale_beat"
                } else {
                    "thread_claim"
                },
            });
        }
    }
    // 이 기기로 갈 부름이 아니면 임대를 적지 않는다([`super::device_pick`], 꺼져 있으면 읽지 않는다). 못 읽어도 내주지 않는다.
    if !super::device_pick::lease_here(
        &mut tx,
        agent_id,
        &thread_root_id,
        cause_message_id,
        operator_id,
    )
    .await
    {
        tx.rollback().await?;
        return Ok(Issue::NoClaim {
            channel_id,
            thread_root_id,
            refused: super::device_pick::refused(),
        });
    }
    // C3 — 부름·다시 주기 판정을 다 지난 물음만 여기 닿는다. 거절이면 임대를 적지 않고 tx 를 되돌린다(앞 임대를 끝낸 것도 되돌아간다).
    // 못 읽으면 거절하지 않는다 — 읽기는 저장점 안이라 아래 문장은 그대로 돈다.
    if let Some(g) = claim_gate.as_ref() {
        let refused = super::claim_basis::gate(
            &mut tx,
            g,
            operator_id,
            agent_id,
            &channel_id,
            &thread_root_id,
        )
        .await;
        if let Some(refused) = refused {
            tx.rollback().await?;
            return Ok(Issue::NoClaim {
                channel_id,
                thread_root_id,
                refused,
            });
        }
    }
    // TS 와 같은 차례: 위임장은 다시 주기 판정 뒤에 새로 계산한다(옛 임대에서 베끼지 않는다).
    // ⑤b: 원인 글·깨움 행에 키가 없으면 — 그 글이 키를 줄 수 있는 자동화 회차 글일 때 그 자동화의 위임장.
    let mut automation_mandate: Option<AutomationMandate> = None;
    let mut mandate_id = mandate_id;
    if mandate_id.is_none() {
        automation_mandate =
            automation_mandate_for_cause(&mut tx, agent_id, cause_message_id, &channel_id, &now)
                .await?;
        mandate_id = automation_mandate.as_ref().map(|m| m.mandate_id.clone());
    }
    let token = new_token();
    let (expires_at, expires_iso): (String, String) = sqlx::query_as(
        "select ($1::timestamptz + make_interval(secs => $2::float8))::text, \
           to_char(($1::timestamptz + make_interval(secs => $2::float8)) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .bind(&now)
    .bind(s.ttl_ms as f64 / 1000.0)
    .fetch_one(&mut *tx)
    .await?;
    // 시킨 사람 잇기 — 새 값을 한 번 계산해, 스위치가 켜진 갈래는 임대의 값으로 쓰고 아래에서 옆 칸에 적는다. 꺼져 있으면 지금 값 그대로다.
    let decided = super::principal_shadow::decide(
        &mut tx,
        agent_id,
        cause_message_id,
        principal_id.as_deref(),
    )
    .await;
    let apply = super::principal_shadow::Apply::for_agent(agent_id);
    let lease_principal =
        super::principal_shadow::effective(&decided, apply, principal_id.as_deref());
    // 이 턴이 잇는 일(280, 적기만) — 원인 글의 깨움 행이 모두 같은 일을 가리킬 때만. 모르면 옛 문장 그대로 넣는다(칸은 빈다).
    let work = super::wake_origin::lease_work(&mut tx, agent_id, cause_message_id).await;
    let insert = match work {
        Some(_) => s.insert_with_work.as_str(),
        None => s.insert.as_str(),
    };
    let mut q = sqlx::query_scalar(insert)
        .bind(sha256_hex(&token))
        .bind(agent_id)
        .bind(operator_id)
        .bind(cause_message_id)
        .bind(&channel_id)
        .bind(&thread_root_id)
        .bind(&now)
        .bind(&expires_at)
        .bind(mandate_id.as_deref())
        .bind(lease_principal.as_deref())
        .bind(reissue.as_ref().map(|r| r.old_lease_id.as_str()));
    if let Some(w) = work.as_deref() {
        q = q.bind(w);
    }
    let lease_id: String = q.fetch_one(&mut *tx).await?;
    // W1 — 원인 글 깨움 행에 찍힌 위임 id 가 하나뿐이면 임대로 옮긴다(찍기만, 읽는 곳은 W2). 실패해도 임대는 나간다(저장점).
    super::delegation_thread::copy_to_lease(&mut tx, &lease_id, agent_id, cause_message_id).await;
    // 시킨 사람 잇기 — 계산한 값을 옆 칸에 적는다. 실패해도 임대는 나간다(저장점).
    let noted = match &decided {
        super::principal_shadow::Decided::Known(d)
            if super::principal_shadow::stamp_lease(&mut tx, &lease_id, d).await =>
        {
            Some(d)
        }
        _ => None,
    };
    // X3a(D10) — 이 턴의 자격 줄을 여기서 한 번 고르고 같은 tx 에서 임대에 적는다. 고르기가 실패해도 임대는 나간다(저장점).
    let pick = if super::lease_pick::lease_pick_enabled() {
        Some(Box::new(
            super::lease_pick::pick_for_lease(
                &mut tx,
                &super::lease_pick::Turn {
                    lease_id: &lease_id,
                    agent_id,
                    operator_id,
                    channel_id: &channel_id,
                    thread_root_id: &thread_root_id,
                },
            )
            .await?,
        ))
    } else {
        None
    };
    // C2 — 기다림이면 임대를 내지 않는다. 고른 칸만 비우고 턴을 예전 고르기로 돌리던 구멍(security C2)을 닫는다.
    if let Some(t_star) = pick.as_deref().and_then(super::lease_pick::tier_wait) {
        tx.rollback().await?;
        return Ok(Issue::TierWait { t_star });
    }
    tx.commit().await?;
    // TS `auditAutomationMandateCreated` — 새로 만든 위임장만, 커밋 뒤에, 실패는 삼킨다(임대는 이미 나갔다).
    if let Some(m) = automation_mandate.filter(|m| m.created) {
        let r = sqlx::query(super::mandate_card_thread::MANDATE_CREATED_AUDIT)
            .bind(&m.delegator_id)
            .bind(&m.mandate_id)
            .bind(crate::direct::audit_detail(m.audit_detail()).to_string())
            .execute(pool)
            .await;
        if let Err(e) = r {
            eprintln!(
                "front: audit record failed (mandate.created): {}",
                crate::db_trace::kind(&e)
            );
        }
    }
    // A1 측정 — 줄 서기(inbox → 임대). 기록만(best-effort, 기다리지 않는다).
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_QUEUE_WAIT,
        account_id: Some(agent_id.to_string()),
        channel_id: Some(channel_id.clone()),
        thread_root_id: Some(thread_root_id.clone()),
        ref_id: Some(cause_message_id.to_string()),
        value: Some(round_div(now_ms - inbox_ms, 1000).max(0)),
        detail: Some(serde_json::json!({ "reissue": reissue.is_some(), "rewake": rewake })),
    });
    // 시킨 사람 잇기 그림자 측정 — 새 값이 지금 값과 달랐나. 기록만.
    if let Some(d) = noted {
        super::measure::record(super::measure::principal_shadow_event(
            agent_id,
            (&channel_id, &thread_root_id),
            &lease_id,
            d.branch,
            d.value.as_deref() != principal_id.as_deref(),
            apply.ruled_by(d).map(|trial| {
                let change = super::principal_shadow::change(
                    principal_id.as_deref(),
                    lease_principal.as_deref(),
                );
                (change, trial)
            }),
        ));
    }
    // V10a 측정 — 이 에이전트의 살아 있는 임대 수(병렬). 커밋 뒤 요청 밖에서 읽고 적는다.
    super::measure::turn_parallel(agent_id, &channel_id, &thread_root_id, &lease_id);
    // 권한용 일이 비었거나 담당이 다르면 출처와 까닭을 적는다. 커밋 뒤 요청 밖에서 읽고 적는다 — 기록만.
    super::lease_work_gap::note(agent_id, &channel_id, &thread_root_id, &lease_id);
    Ok(Issue::Ok(Issued {
        lease_id,
        token,
        channel_id,
        thread_root_id,
        expires_at: expires_iso,
        waited_sec: round_div(now_ms - inbox_ms, 1000).max(0),
        reissue,
        pick,
    }))
}

/// TS `AutomationLeaseMandate`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AutomationMandate {
    mandate_id: String,
    created: bool,
    automation_id: String,
    owner_id: String,
    delegator_id: String,
}

impl AutomationMandate {
    /// TS `auditAutomationMandateCreated` 의 detail.
    fn audit_detail(&self) -> Value {
        serde_json::json!({
            "mandateId": self.mandate_id, "via": "automation", "automationId": self.automation_id,
            "ownerId": self.owner_id, "delegatorId": self.delegator_id,
        })
    }
}

/// 회차 한 줄: 자동화·맡긴 사람(자동화 소유자)·에이전트 소유자·자동화 채널.
type RunRow = (String, String, Option<String>, String);

/// TS `automationMandateForCause` — 이 원인 글이 키를 줄 수 있는 자동화 회차 글이면 그 위임장(없으면 만든다). 아니면 `None`.
/// 임대 발급 tx 안에서만 부른다. 키를 주는 조건(켜짐·승인·사람 세션·정기 또는 소유자 본인이 돌린 회차)은 골든 문장에 있고,
/// 여기서는 채널이 같은지와 맡긴 사람이 **지금도** 이 에이전트를 정할 수 있는지를 더 본다(TS `mayDecideFor` 와 같은 판정).
async fn automation_mandate_for_cause(
    tx: &mut sqlx::PgConnection,
    agent_id: &str,
    cause_message_id: &str,
    channel_id: &str,
    now: &str,
) -> Result<Option<AutomationMandate>, sqlx::Error> {
    let s = sql();
    let run: Option<RunRow> = sqlx::query_as(s.automation_run.as_str())
        .bind(cause_message_id)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((automation_id, delegator_id, Some(owner_id), run_channel)) = run else {
        return Ok(None);
    };
    if run_channel != channel_id {
        return Ok(None);
    }
    let v = super::decide_core::may_decide_for_unlocked(
        &mut *tx,
        agent_id,
        &delegator_id,
        Some(&run_channel),
        // 위임장은 부를 수 있는 사람이면 선다 — 그 안의 줄은 줄마다 다시 본다.
        super::decide_stage::Need::stage(1),
    )
    .await?;
    if v.ok.is_none() {
        return Ok(None);
    }
    let inserted: Option<String> = sqlx::query_scalar(s.automation_mandate_insert.as_str())
        .bind(&owner_id)
        .bind(&delegator_id)
        .bind(&automation_id)
        .bind(&run_channel)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
    let created = inserted.is_some();
    let id = match inserted {
        Some(id) => Some(id),
        None => {
            sqlx::query_scalar(s.automation_mandate_live.as_str())
                .bind(&automation_id)
                .bind(&owner_id)
                .fetch_optional(&mut *tx)
                .await?
        }
    };
    let Some(mandate_id) = id else {
        return Ok(None);
    };
    sqlx::query(s.automation_mandate_touch.as_str())
        .bind(&mandate_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    Ok(Some(AutomationMandate {
        mandate_id,
        created,
        automation_id,
        owner_id,
        delegator_id,
    }))
}

/// JS `Math.round(a / b)`(b > 0) — 절반은 +∞ 쪽으로.
fn round_div(a: i64, b: i64) -> i64 {
    (a as f64 / b as f64 + 0.5).floor() as i64
}

/// TS `endTurnLease` — 토큰이 맞는 살아 있는(끝나지 않은) 자기 임대만 끝낸다. 끝냈으면 true.
pub async fn end(
    pool: &PgPool,
    lease_id: &str,
    token: &str,
    agent_id: &str,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query(sql().end.as_str())
        .bind(lease_id)
        .bind(sha256_hex(token))
        .bind(agent_id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// 러너가 물러나며, 재시도를 기다리던 부름의 임대를 되돌린다 — 끝내되 다음 러너가 이어받을 수 있게 적는다. 권한이 없으면 [`end`] 다.
pub async fn hand_back(
    pool: &PgPool,
    lease_id: &str,
    token: &str,
    agent_id: &str,
) -> Result<bool, sqlx::Error> {
    if !handback_on() {
        return end(pool, lease_id, token, agent_id).await;
    }
    let r = sqlx::query(HAND_BACK_SQL)
        .bind(lease_id)
        .bind(sha256_hex(token))
        .bind(agent_id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// TS `renewTurnLease` — 늘린 뒤의 만료 시각(TS `toISOString()` 꼴). 끝났거나 만료됐거나 남의 것이면 None.
pub async fn renew(
    pool: &PgPool,
    lease_id: &str,
    token: &str,
    agent_id: &str,
    operator_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    let s = sql();
    let mut tx = pool.begin().await?;
    let (now, _) = tx_now(&mut tx).await?;
    let out: Option<String> = sqlx::query_scalar(s.renew.as_str())
        .bind(lease_id)
        .bind(sha256_hex(token))
        .bind(agent_id)
        .bind(&now)
        .bind(s.renew_ms as f64 / 1000.0)
        .bind(s.max_ms as f64 / 1000.0)
        .bind(operator_id)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// V10c — `lease_used` 로 거절한 부름을 다른 오퍼레이터가 지금 돌리고 있나([`HELD_ELSEWHERE_SQL`]). 기기 넘김이 꺼져 있으면 읽지
/// 않고 거짓이다(답이 예전 그대로).
pub async fn held_elsewhere(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
) -> bool {
    handover_on(agent_id)
        && held_elsewhere_now(pool, agent_id, operator_id, cause_message_id)
            .await
            .unwrap_or(false)
}

/// [`held_elsewhere`] 의 읽기 — 스위치를 보지 않는다.
pub async fn held_elsewhere_now(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    cause_message_id: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(HELD_ELSEWHERE_SQL)
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(operator_id)
        .bind(sql().reissue_stale_ms as f64 / 1000.0)
        .fetch_optional(pool)
        .await?
        .is_some())
}

/// V10b — 늘리기가 빈손일 때: 그 임대가 다른 오퍼레이터에게 다시 주기로 끝났나([`SUPERSEDED_SQL`]). 참이면 라우트가
/// `lease_superseded` 로 답한다 — 옛 기기가 「만료」와 「밀려남」을 가를 수 있게. 토큰·에이전트·오퍼레이터가 맞는 자기 임대만 본다.
pub async fn superseded(
    pool: &PgPool,
    lease_id: &str,
    token: &str,
    agent_id: &str,
    operator_id: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(SUPERSEDED_SQL)
        .bind(lease_id)
        .bind(sha256_hex(token))
        .bind(agent_id)
        .bind(operator_id)
        .fetch_optional(pool)
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cause_wake_reads_no_inbox_rows() {
        // 깨움 행 정본(E3-3)은 이 판정을 따로 옮기지 않는다 — 깨움 판(EC `on`)이 이미 inbox 표를 읽지 않는다.
        let s = sql();
        assert!(!s.cause.contains("from inbox") && !s.cause.contains("join inbox"));
    }

    #[test]
    fn rewake_reads_only_open_wakes_newer_than_the_newest_lease() {
        assert!(REWAKE_SQL.contains("w.account_id = $1::uuid and w.message_id = $2::uuid"));
        assert!(REWAKE_SQL.contains("w.state in ('pending', 'delivered')"));
        assert!(REWAKE_SQL.contains("max(l.created_at)"));
        assert!(REWAKE_SQL.contains("l.agent_id = $1::uuid and l.cause_message_id = $2::uuid"));
        assert!(!REWAKE_SQL.contains("inbox"));
    }

    #[test]
    fn golden_consts_match_ts_values() {
        let s = sql();
        assert_eq!(s.ttl_ms, 35 * 60_000);
        assert_eq!(s.max_ms, 70 * 60_000);
        assert_eq!(s.renew_ms, 10 * 60_000);
        assert_eq!(s.inbox_max_age_ms, 6 * 60 * 60_000);
        // 러너 박동 4분의 1.5배.
        assert_eq!(s.reissue_stale_ms, 6 * 60_000);
        assert_eq!(s.max_reissues, 2);
    }

    /// V10b — 꺼져 있으면 무엇이 참이어도 안 넘기고, 켜져 있어도 셋 중 하나라도 빠지면 안 넘긴다.
    #[test]
    fn handover_needs_the_switch_and_all_three_signals() {
        for bits in 0..16u8 {
            let (on, stale, claim, thread) =
                (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            assert_eq!(handover_ok(on, stale, claim, thread), bits == 15, "{bits}");
        }
        assert!(parse_handover("on") && !parse_handover("off") && !parse_handover("shadow"));
        assert_eq!(super::super::switches::LEASE_HANDOVER.default, "off");
        assert_eq!(
            super::super::switches::LEASE_HANDOVER.grade,
            super::super::switches::Grade::Card
        );
    }

    /// V10b — 넘김 문장은 러너가 넘긴 작업 id 를 받지 않고, 살아 있는 줄만 본다.
    #[test]
    fn handover_sql_reads_live_rows_keyed_by_the_server() {
        assert!(HANDOVER_CLAIM_SQL.contains("c.operator_id = $1::uuid and c.agent_id = $2::uuid"));
        assert!(
            HANDOVER_CLAIM_SQL.contains("c.released_at is null and c.lease_expires_at > now()")
        );
        assert!(!HANDOVER_CLAIM_SQL.contains("$5"));
        assert!(
            HANDOVER_THREAD_SQL
                .contains("holder = $4 and operator_id = $5::uuid and expires_at > now()")
        );
        assert!(HANDOVER_THREAD_SQL.contains(
            "(holder <> $4 or operator_id is distinct from $5::uuid) and expires_at > now()"
        ));
        assert!(!HANDOVER_THREAD_SQL.contains("work_key"));
        assert!(SUPERSEDED_SQL.contains("n.reissue_of = l.id"));
        assert!(SUPERSEDED_SQL.contains("n.operator_id <> l.operator_id"));
        assert!(SUPERSEDED_SQL.contains("l.token_hash = $2"));
    }

    #[test]
    fn token_shape_matches_base64url_32_bytes() {
        let t = new_token();
        assert_eq!(t.len(), 43);
        assert!(
            t.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
        assert_ne!(t, new_token());
    }

    #[test]
    fn sha256_is_hex_of_utf8() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn debug_hides_token() {
        let i = Issued {
            lease_id: "l".into(),
            token: "SECRET-TOKEN".into(),
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            expires_at: "e".into(),
            waited_sec: 0,
            reissue: None,
            pick: None,
        };
        let d = format!("{:?}", Issue::Ok(i));
        assert!(!d.contains("SECRET-TOKEN") && d.contains("<redacted>"));
    }

    #[test]
    fn round_div_matches_math_round() {
        assert_eq!(round_div(1499, 1000), 1);
        assert_eq!(round_div(1500, 1000), 2);
        assert_eq!(round_div(0, 1000), 0);
        assert_eq!(round_div(-1500, 1000), -1);
    }
}
