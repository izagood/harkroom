//! 턴이 서지 않은 위임 감시 — 담당의 턴이 한 번도 서지 않은 위임을 위임자에게 알린다.
//!
//! - 옛 위임 다시 부르기(DA, 스위치 `HARKROOM_DELEGATION_RECALL`)는 걷었다(LP5). 말없이 끝난 턴을 다시 부르는 일은 목적 루프
//!   ([`super::objective_loop`])가 맡는다. 이 모듈 이름과 `team_delegation_item` 의 `recall_*` 칸(마이그레이션 200)은 옛 서버 판과
//!   섞여 돌 수 있게 남긴다 — 이 모듈은 그 칸을 읽기만 한다(옛 막힘 표시가 있으면 건너뛴다).
//! - 남은 것: 기한 루프(`loops::delegation_deadline`, 15초마다·문지기 아래)가 [`sweep_unjudged`] 로 「위임 뒤 [`UNCLAIMED_SEC`] 가
//!   지나도록 그 스레드에서 담당의 턴 임대가 하나도 서지 않은」 위임(`no_turn`)을 찾아, 목적 루프의 위임자 알림이 켜져 있을 때만
//!   ([`super::objective_loop::lead_notice_pool`]) 그 알림과 같은 줄·같은 사건으로 한 번 알린다([`notify_no_turn`]). 턴 끝 판정을
//!   지나지 않으므로 목적 루프에 닿지 않는 경우다. 다시 부르지 않고 위임 항목도 고치지 않는다. 위임은 닫지 않는다.
//! - 기다림 근거(열린 카드·걸린 예약·열린 하위 위임·열린 PR 감시·도는 턴)가 있거나 만든 지 [`UNJUDGED_MAX_AGE_SEC`] 가 넘은 위임은
//!   보지 않는다. 끝내기 없이 만료된 임대(`lease_expired`)는 늦은 판정(`turn_end_judge::late_sweep`) 몫이라 여기서 거른다.
use sqlx::PgPool;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// 감시(DB): 위임(또는 옛 서버가 마지막으로 다시 부른 때) 뒤 이만큼 턴이 안 서면 못 잡힌 것으로 본다.
pub const UNCLAIMED_SEC: i32 = 10 * 60;
/// 감시(DB): 목적 루프의 다시 알림 깨움이 발화한 뒤 이만큼 그 스레드에서 담당의 턴 임대가 안 서면 못 잡힌 것으로 본다
/// (2026-12-10: 다시 알림 뒤 턴이 안 떠 회차가 멈춘 채 위임자가 아무것도 몰랐다). 첫 턴의 [`UNCLAIMED_SEC`] 보다 길다 —
/// 다시 알림은 앞 턴이 막 끝난 뒤라 그 기기가 정리 중일 수 있다.
pub const RECALL_UNCLAIMED_SEC: i32 = 30 * 60;
/// 감시(DB): 임대가 끝내기 없이 만료된 뒤 이만큼 지나야 본다(러너의 늦은 끝내기를 기다린다).
pub const EXPIRED_GRACE_SEC: i32 = 120;
/// 감시(DB): 만든 지 이보다 오래된 위임은 보지 않는다(기한 루프의 나이 닫힘 몫).
pub const UNJUDGED_MAX_AGE_SEC: i32 = 24 * 60 * 60;
/// 감시(DB): 한 번 훑을 때 보는 항목 수 상한.
pub const UNJUDGED_BATCH: i64 = 20;

/// 위임 항목 읽기에 드는 권한([`CANDIDATE_SQL`]). 새 칸 줄은 마이그레이션 200 이 안 깔린 DB 를 거른다. 임대 표는 읽는 칸만(토큰 해시는 읽지 않는다).
pub const RECALL_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("team_delegation_item.recall_count", "SELECT"),
    ("team_delegation_item.recall_blocked_at", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
];

/// 감시(DB)가 더 읽는 것([`UNJUDGED_SQL`]). 임대 표는 읽는 칸만.
pub const UNJUDGED_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation_item.recalled_at", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("message", "SELECT"),
    ("agent_wake", "SELECT"),
    ("device_wait", "SELECT"),
];

/// 담당의 열린 위임 항목 하나 — `$1` 스레드, `$2` 에이전트. 가장 최근 위임. 자기 조각(담당 = 위임자)은 뺀다.
/// 돌려주는 칸: 위임 id, 채널, 위임자, 위임 글, 다시 부른 횟수, 막힘 표시가 있는가, 멈춤 알림이 이미 갔는가,
/// 열린 PR 감시가 있는가, 그 스레드에서 그 에이전트의 살아 있는 임대가 있는가.
macro_rules! candidate_sql {
    () => {
        "select d.id::text, d.channel_id::text, d.lead_account_id::text, d.message_id::text, \
       i.recall_count, i.recall_blocked_at is not null, i.stalled_notified_at is not null, \
       exists (select 1 from pr_watch_subscriber s join pr_watch w on w.id = s.watch_id \
                where w.state = 'open' and s.account_id = i.delegate_account_id and s.thread_root_id = d.thread_root_id), \
       exists (select 1 from secret_turn_lease tl \
                where tl.agent_id = i.delegate_account_id and tl.thread_root_id = d.thread_root_id \
                  and tl.ended_at is null and tl.expires_at > now()) \
     from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
    where d.thread_root_id = $1::uuid and i.delegate_account_id = $2::uuid and i.outcome is null \
      and i.delegate_account_id <> d.lead_account_id \
    order by d.created_at desc, d.id desc limit 1"
    };
}
pub const CANDIDATE_SQL: &str = candidate_sql!();

/// 위임자에게 이미 안 읽은 알림이 있는가 — `$1` 위임자, `$2` 위임 글(`loops::delegation_deadline` 의 멈춤 알림과 같은 검사).
pub const NOTICE_EXISTS_SQL: &str = "select exists (select 1 from inbox where account_id = $1::uuid and message_id = $2::uuid \
       and reason = 'delegation_update' and read_at is null)";

/// 알림 중복 검사 문장 — 위임자가 에이전트면 깨움 행에서, 사람이면 inbox 줄에서 본다([`super::wake_only::INBOX_SHAPE`]).
pub fn notice_exists_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        // 깨움 행 정본(E3-3) — 위임자가 에이전트면 깨움 행에서만, 사람이면 inbox 줄에서 본다.
        super::wake_only::alone(NOTICE_EXISTS_SQL, "from inbox where ", " ni where ", 1)
    })
}

/// 위임자 알림 한 줄(`loops::delegation_deadline` 의 멈춤 알림과 같은 줄).
pub const NOTICE_SQL: &str = "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'delegation_update')";

/// 판정을 지나지 않은 열린 위임 항목(DB) — `$1` 턴이 안 선 채 기다린 초, `$2` 만료 뒤 기다린 초, `$3` 위임 나이 상한(초), `$4` 줄 수.
/// 돌려주는 칸: 스레드, 담당, 까닭(`no_turn` | `lease_expired`). 그 (스레드, 담당)의 가장 최근 열린 위임만 본다([`CANDIDATE_SQL`] 과 같은 줄).
/// 기준 시각(`anchor`)은 위임을 만든 때와 마지막으로 다시 부른 때 가운데 늦은 쪽이다.
/// 빼는 것: 이미 막힘 · 자기 조각 · 살아 있는 임대 · 열린 카드(권한 카드 제외) · 걸린 예약 · 꺼진 기기를 기다리는 부름(시작한 지 `$1` 초가 안 된 것도) · 자기가 넘긴 열린 위임(그 스레드로
/// 보고하기로 한 다른 스레드의 부름 포함, P4)
/// (`turn_end_judge` 의 기다림 근거와 같은 규칙). 열린 PR 감시는 [`decide`] 가 가른다.
pub const UNJUDGED_SQL: &str = "with open as ( \
       select d.thread_root_id as thread, i.delegate_account_id as agent, \
              greatest(d.created_at, coalesce(i.recalled_at, d.created_at)) as base, \
              (select max(rk.fired_at) from agent_wake rk join message rm on rm.id = rk.message_id \
                where rk.account_id = i.delegate_account_id and rk.fired_at is not null and rk.canceled_at is null \
                  and coalesce(rm.thread_root_id, rm.id) = d.thread_root_id and rm.meta->'wake' ? 'loop' \
                  and rk.fired_at > d.created_at) as recalled \
         from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
        where i.outcome is null and i.recall_blocked_at is null \
          and i.delegate_account_id <> d.lead_account_id and d.thread_root_id is not null \
          and d.created_at > now() - ($3::int * interval '1 second') \
          and not exists (select 1 from team_delegation_item i2 join team_delegation d2 on d2.id = i2.delegation_id \
                           where d2.thread_root_id = d.thread_root_id and i2.delegate_account_id = i.delegate_account_id \
                             and i2.outcome is null and i2.delegate_account_id <> d2.lead_account_id \
                             and (d2.created_at, d2.id) > (d.created_at, d.id)) \
     ), anchored as ( \
       select o.thread, o.agent, greatest(o.base, coalesce(o.recalled, o.base)) as anchor, \
              (o.recalled is not null and o.recalled > o.base) as by_recall \
         from open o \
     ), seen as ( \
       select o.thread, o.agent, o.anchor, o.by_recall, \
              exists (select 1 from secret_turn_lease tl where tl.agent_id = o.agent and tl.thread_root_id = o.thread \
                        and coalesce(tl.ended_at, tl.expires_at) >= o.anchor) as any_turn, \
              coalesce((select tl.ended_at is null and tl.expires_at <= now() - ($2::int * interval '1 second') \
                          from secret_turn_lease tl where tl.agent_id = o.agent and tl.thread_root_id = o.thread \
                         order by tl.created_at desc limit 1), false) as last_expired \
         from anchored o \
        where not exists (select 1 from secret_turn_lease tl where tl.agent_id = o.agent and tl.thread_root_id = o.thread \
                            and tl.ended_at is null and tl.expires_at > now()) \
          and not exists (select 1 from message q where q.thread_root_id = o.thread and q.author_id = o.agent \
                            and q.deleted_at is null and q.meta ? 'ask' and not (q.meta ? 'permissionRequest') and not (q.meta ? 'stuckCard') \
                            and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedAt' is null) \
          and not exists (select 1 from agent_wake k join message km on km.id = k.message_id \
                           where k.account_id = o.agent and k.fired_at is null and k.canceled_at is null \
                             and (coalesce(km.thread_root_id, km.id) = o.thread \
                               or lower(km.meta->'wake'->'reportTo'->>'threadRootId') = o.thread::text)) \
          and not exists (select 1 from device_wait dw where dw.agent_id = o.agent and dw.thread_root_id = o.thread and dw.ended_at is null \
                             and (dw.fired_at is null or dw.fired_at > now() - ($1::int * interval '1 second'))) \
          and not exists (select 1 from team_delegation sd join team_delegation_item si on si.delegation_id = sd.id \
                           where sd.lead_account_id = o.agent \
                             and (sd.thread_root_id = o.thread or sd.report_to_root_id = o.thread) \
                             and si.outcome is null and si.delegate_account_id <> sd.lead_account_id) \
     ) \
     select s.thread::text, s.agent::text, case when s.any_turn then 'lease_expired' else 'no_turn' end \
       from seen s \
      where (not s.any_turn and s.anchor < now() - ((case when s.by_recall then $5::int else $1::int end) * interval '1 second')) \
         or (s.any_turn and s.last_expired) \
      order by s.anchor limit $4";

/// 열린 위임 항목에 대해 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub delegation_id: String,
    pub channel_id: String,
    pub lead_id: String,
    pub message_id: String,
    pub recall_count: i32,
    pub blocked: bool,
    pub stall_notified: bool,
    pub pr_watch: bool,
    pub live_turn: bool,
}

type CandidateRow = (String, String, String, String, i32, bool, bool, bool, bool);

fn candidate(r: CandidateRow) -> Candidate {
    Candidate {
        delegation_id: r.0,
        channel_id: r.1,
        lead_id: r.2,
        message_id: r.3,
        recall_count: r.4,
        blocked: r.5,
        stall_notified: r.6,
        pr_watch: r.7,
        live_turn: r.8,
    }
}

/// 열린 위임 항목에 대해 알릴 것이 있는가(순수) — 앞선 줄이 이긴다: 열린 PR 감시 · 다른 턴이 돌고 있다 · 옛 막힘 표시가 있다 →
/// 알리지 않는다(`Some` 이 아니다, 까닭 낱말). 그 밖이면 `None`(알릴 근거 없음 = 알린다).
pub fn skip_reason(c: &Candidate) -> Option<&'static str> {
    if c.pr_watch {
        Some("pr_watch")
    } else if c.live_turn {
        Some("live_turn")
    } else if c.blocked {
        Some("blocked")
    } else {
        None
    }
}

/// 켰을 때의 읽기 풀.
static CONFIG: OnceLock<PgPool> = OnceLock::new();
/// 이 프로세스가 턴이 안 선 것으로 이미 알린(또는 알릴 것이 없다고 본) (위임, 담당) — 훑을 때마다 같은 문장을 다시 돌리지 않는다.
/// 정본은 작업 사건(`loop.lead_notified`)이다 — 이 집합이 비어도 두 번 알리지 않는다.
static NO_TURN_NOTIFIED: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);
/// [`NO_TURN_NOTIFIED`] 상한 — 넘으면 비우고 다시 센다.
const NO_TURN_SEEN_MAX: usize = 4096;

/// 켠다(프로세스에 한 번) — 읽기 권한([`RECALL_PRIVILEGES`]·[`UNJUDGED_PRIVILEGES`])이 다 있을 때 `main.rs` 가 부른다.
pub fn enable(pool: PgPool) {
    let _ = CONFIG.set(pool);
}

/// 감시가 내는 까닭 글자를 고정 낱말로 — 모르는 값은 `None`.
pub fn unjudged_case(raw: &str) -> Option<&'static str> {
    match raw {
        "no_turn" => Some("no_turn"),
        "lease_expired" => Some("lease_expired"),
        _ => None,
    }
}

/// 판정을 지나지 않은 열린 위임 항목 — (스레드, 담당, 까닭). 읽기만.
pub async fn unjudged(
    pool: &PgPool,
    unclaimed_sec: i32,
    expired_grace_sec: i32,
) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as(UNJUDGED_SQL)
        .bind(unclaimed_sec)
        .bind(expired_grace_sec)
        .bind(UNJUDGED_MAX_AGE_SEC)
        .bind(UNJUDGED_BATCH)
        .bind(RECALL_UNCLAIMED_SEC)
        .fetch_all(pool)
        .await
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    crate::db_trace::kind(e)
}

/// 못 잡힌 위임 감시(DB) — 기한 루프가 문지기 아래에서 부른다. 켜지 않았거나 위임자 알림이 꺼져 있으면 아무것도 하지 않는다.
/// 본 `no_turn` 항목 수. 실패는 로그 한 줄로 삼킨다.
pub async fn sweep_unjudged() -> usize {
    let Some(pool) = CONFIG.get() else { return 0 };
    let Some(write) = super::objective_loop::lead_notice_pool() else {
        return 0;
    };
    let rows = match unjudged(pool, UNCLAIMED_SEC, EXPIRED_GRACE_SEC).await {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("no-turn sweep: read failed ({})", kind_of(&e));
            return 0;
        }
    };
    let mut n = 0;
    for (thread, agent, case) in rows {
        if unjudged_case(&case) != Some("no_turn") {
            continue;
        }
        if let Err(e) = notify_no_turn(pool, &write, &thread, &agent).await {
            eprintln!("no-turn sweep: notice failed ({})", kind_of(&e));
        }
        n += 1;
    }
    n
}

/// (위임, 담당)을 이 프로세스가 처음 알리는가(처음이면 적어 둔다).
fn no_turn_first(delegation: &str, agent: &str) -> bool {
    let mut seen = NO_TURN_NOTIFIED.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if set.len() >= NO_TURN_SEEN_MAX {
        set.clear();
    }
    set.insert((delegation.to_owned(), agent.to_owned()))
}

fn no_turn_forget(delegation: &str, agent: &str) {
    let mut seen = NO_TURN_NOTIFIED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(set) = seen.as_mut() {
        set.remove(&(delegation.to_owned(), agent.to_owned()));
    }
}

/// 담당의 턴이 서지 않은 위임을 위임자에게 알린다 — `read` 로 그 스레드·그 담당의 열린 위임 항목을 읽고([`CANDIDATE_SQL`]),
/// 기다릴 근거가 없을 때만([`skip_reason`] — 열린 PR 감시·도는 턴·옛 막힘 표시는 뺀다) `write` 로 알림 한 줄을 넣는다.
/// 옛 멈춤 알림이 이미 간 항목은 건너뛴다. 알림 줄을 넣었으면 `Some(true)`, 사건만 남겼으면(안 읽은 알림이 이미 있다)·이미 알렸으면
/// `Some(false)`, 알릴 것이 없으면 `None`. 위임 항목은 고치지 않는다.
pub async fn notify_no_turn(
    read: &PgPool,
    write: &PgPool,
    thread: &str,
    agent: &str,
) -> sqlx::Result<Option<bool>> {
    let row: Option<CandidateRow> = sqlx::query_as(CANDIDATE_SQL)
        .bind(thread)
        .bind(agent)
        .fetch_optional(read)
        .await?;
    let Some(c) = row.map(candidate) else {
        return Ok(None);
    };
    if c.stall_notified || skip_reason(&c).is_some() {
        return Ok(None);
    }
    if !no_turn_first(&c.delegation_id, agent) {
        return Ok(Some(false));
    }
    match super::objective_stall::notify_lead_no_turn(write, &c.delegation_id, agent).await {
        Ok(sent) => Ok(sent),
        Err(e) => {
            // 다음 훑기에서 다시 해 본다.
            no_turn_forget(&c.delegation_id, agent);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_check_reads_agent_leads_from_wakes() {
        let sql = notice_exists_sql();
        // 사람 위임자는 inbox 줄, 에이전트 위임자는 깨움 행 — 둘 다 INBOX_SHAPE 안에 있다.
        assert!(sql.contains(crate::core::wake_only::INBOX_SHAPE));
        assert!(!sql.contains("from inbox where "));
    }

    fn cand() -> Candidate {
        Candidate {
            delegation_id: "d".into(),
            channel_id: "c".into(),
            lead_id: "l".into(),
            message_id: "m".into(),
            recall_count: 0,
            blocked: false,
            stall_notified: false,
            pr_watch: false,
            live_turn: false,
        }
    }

    #[test]
    fn waiting_grounds_and_old_blocked_items_are_left_alone() {
        assert_eq!(skip_reason(&cand()), None);
        // 옛 서버가 올린 횟수는 가르지 않는다.
        let mut c = cand();
        c.recall_count = 9;
        assert_eq!(skip_reason(&c), None);
        let mut c = cand();
        c.pr_watch = true;
        assert_eq!(skip_reason(&c), Some("pr_watch"));
        let mut c = cand();
        c.live_turn = true;
        assert_eq!(skip_reason(&c), Some("live_turn"));
        let mut c = cand();
        c.blocked = true;
        assert_eq!(skip_reason(&c), Some("blocked"));
    }

    #[test]
    fn statements_only_read() {
        assert!(CANDIDATE_SQL.contains("i.outcome is null"));
        assert!(CANDIDATE_SQL.contains("i.delegate_account_id <> d.lead_account_id"));
        for s in [CANDIDATE_SQL, UNJUDGED_SQL, NOTICE_EXISTS_SQL] {
            assert!(!s.contains("update "), "{s}");
            assert!(!s.contains("token"), "{s}");
        }
        assert!(RECALL_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        assert!(UNJUDGED_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn unjudged_sweep_skips_waiting_grounds_and_reads_no_token() {
        for needle in [
            "i.outcome is null and i.recall_blocked_at is null",
            "i.delegate_account_id <> d.lead_account_id",
            "tl.ended_at is null and tl.expires_at > now()",
            "q.meta ? 'ask' and not (q.meta ? 'permissionRequest')",
            "k.fired_at is null and k.canceled_at is null",
            "si.outcome is null and si.delegate_account_id <> sd.lead_account_id",
        ] {
            assert!(UNJUDGED_SQL.contains(needle), "{needle}");
        }
        // P4 — 이 스레드로 보고하기로 한 다른 스레드의 부름도 기다림 근거다.
        assert!(
            UNJUDGED_SQL
                .contains("(sd.thread_root_id = o.thread or sd.report_to_root_id = o.thread)")
        );
        // 다시 알림 깨움이 발화한 뒤 턴이 안 서면(30분) 같은 no_turn 으로 본다 — 목적 루프 깨움만, 그 스레드·그 담당만.
        for needle in [
            "rk.account_id = i.delegate_account_id and rk.fired_at is not null and rk.canceled_at is null",
            "coalesce(rm.thread_root_id, rm.id) = d.thread_root_id and rm.meta->'wake' ? 'loop'",
            "case when s.by_recall then $5::int else $1::int end",
        ] {
            assert!(UNJUDGED_SQL.contains(needle), "{needle}");
        }
        const { assert!(RECALL_UNCLAIMED_SEC > UNCLAIMED_SEC) };
        assert!(UNJUDGED_PRIVILEGES.contains(&("agent_wake", "SELECT")));
        assert!(UNJUDGED_PRIVILEGES.contains(&("message", "SELECT")));
        assert_eq!(unjudged_case("no_turn"), Some("no_turn"));
        assert_eq!(unjudged_case("lease_expired"), Some("lease_expired"));
        assert_eq!(unjudged_case("x"), None);
    }

    #[test]
    fn a_delegation_is_noted_once_per_process_until_forgotten() {
        assert!(no_turn_first("d-once", "a-once"));
        assert!(!no_turn_first("d-once", "a-once"));
        assert!(no_turn_first("d-once", "b-once"));
        no_turn_forget("d-once", "a-once");
        assert!(no_turn_first("d-once", "a-once"));
    }
}
