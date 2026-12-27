//! 에이전트별 동시 턴 상한 — 스레드 임대(`POST /agent/thread-claims`)를 잡는 자리에서 센다.
//!
//! - 러너는 턴을 띄우기 직전에 그 스레드의 임대를 잡고, 도는 동안 하트비트로 늘리고, 끝나면 놓는다. 그래서 「그 에이전트의 살아 있는
//!   임대 수」가 곧 「그 에이전트가 지금 돌리는 턴 수」다. 한 (에이전트, 스레드)에는 임대가 하나뿐이라(표의 기본 키) 스레드 하나 —
//!   그 스레드의 뿌리 작업 하나 — 에 도는 턴은 원래 하나다. 여기서 더하는 것은 **에이전트 하나가 동시에 쥐는 스레드 수**의 상한이다.
//! - 넘치면 409 `agent_turn_cap` 을 준다. 러너는 409 를 「지금은 못 잡는다」로 읽어 그 멘션을 읽음 처리하지 않고 다음 폴에 다시
//!   묻는다 — 인박스가 곧 대기열이다(기기 상한 `turn_slots_full` 과 같은 길). 글·알림은 서지 않는다.
//! - **이미 쥔 임대의 하트비트는 세지 않는다.** 같은 holder 가 같은 스레드를 다시 잡는 것은 늘리기다 — 여기서 409 를 주면 러너가
//!   도는 턴을 임대 잃음으로 끊는다. 그래서 상한을 낮춰도 도는 턴은 그대로 끝까지 돈다.
//! - 세는 것과 적는 것 사이에 같은 에이전트의 다른 잡기가 끼지 못하게 에이전트마다 줄을 세운다(트랜잭션 advisory lock).
//!   상한이 꺼져 있어도 줄은 세운다(작업 없는 잡기와 작업 잡기가 서로를 막는 확인 때문) — 세기만 하지 않는다.
//! - P2a(마이그레이션 249): 임대 열쇠는 (에이전트, 스레드, 작업)이다. 작업 칸 `''` 는 작업을 밝히지 않은 잡기(옛 러너)로 스레드
//!   전체를 쥔 것으로 본다 — 남이 쥔 같은 스레드의 어떤 줄과도 겹치지 않는다. 작업을 밝힌 잡기끼리만 같은 스레드에서 동시에 돈다.
//! - 기록: 막힌 잡기는 측정 한 줄(`turn.cap_wait`, (에이전트, 스레드)마다 [`NOTE_EVERY`] 에 한 번)과 로그 한 줄(같은 간격에 한 번)을
//!   남긴다. 기다린 시간은 이미 있는 `queue.wait`(멘션 → 턴 임대)로 잰다.
//! - **기본은 상한 없음이다**(소유자 결정 2026-12-09 — 에이전트 동시 실행을 막는 제약은 기기 리소스 한도 하나만 둔다).
//!   사람이 특정 에이전트만 조이고 싶을 때 쓰는 자리만 남긴다: 에이전트 설정 `agent_config.turn_cap`(0 = 끔, 1..=[`CAP_MAX`])
//!   → 스위치 `HARKROOM_AGENT_TURN_CAP`(`0`·`off`·없음 = 상한 없음, 1..=[`CAP_MAX`] 면 그 값) → 상한 없음.
//!   잘못 적은 env 값은 상한 없음으로 읽고 로그 한 줄을 남긴다.
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_AGENT_TURN_CAP";
/// 기본 상한 — 없음. 동시 실행은 기기 리소스 한도(오퍼레이터의 턴 슬롯)만 막는다.
pub const DEFAULT_CAP: Option<i64> = None;
/// 받는 가장 큰 값.
pub const CAP_MAX: i64 = 256;
/// 같은 (에이전트, 스레드)의 막힘을 다시 적기까지의 간격 — 러너는 몇 초마다 다시 묻는다.
pub const NOTE_EVERY: Duration = Duration::from_secs(60);
/// 막힘 표에 두는 열쇠 수 상한. 넘으면 비운다(다시 적힐 뿐이다).
const NOTED_MAX: usize = 2048;

/// 잡기·하트비트 — 없으면 넣고, 같은 holder 거나 만료된 줄이면 덮는다. 남이 산 임대를 쥐었으면 0줄.
///
/// `operator_id`(마이그 263)는 **잡을 때** 인증된 오퍼레이터다. 살아 있는 줄의 하트비트는 이 칸을 고치지 않는다 — 다른 오퍼레이터가
/// 같은 holder 글자를 대고 하트비트해도 줄의 주인이 바뀌지 않게(기기 넘김 조건 ㉢이 이 칸을 본다, security C1). 하트비트 자체는
/// 거절하지 않는다 — 여기서 409 를 주면 도는 턴이 끊긴다.
const UPSERT_SQL: &str = concat!(
    "insert into agent_thread_claim (agent_id, channel_id, thread_root_id, work_key, holder, expires_at, operator_id) \
     values ($1::uuid, $2::uuid, $3::uuid, $6, $4, now() + make_interval(secs => $5::int), $7::uuid) \
     on conflict (agent_id, channel_id, thread_root_id, work_key) do update \
       set holder = excluded.holder, expires_at = excluded.expires_at, \
           claimed_at = case when agent_thread_claim.holder = excluded.holder then agent_thread_claim.claimed_at else now() end, \
           operator_id = case when agent_thread_claim.holder = excluded.holder and agent_thread_claim.expires_at > now() \
                              then agent_thread_claim.operator_id else excluded.operator_id end \
       where agent_thread_claim.holder = excluded.holder or agent_thread_claim.expires_at <= now() \
     returning ",
    crate::iso!("expires_at"),
    ", operator_id::text"
);

/// 줄의 주인(`row`)과 묻는 오퍼레이터(`asking`)를 둘 다 알고 서로 다른가(순수, security n1) — 그렇다면 같은 holder 글자를 다른
/// 오퍼레이터가 댄 하트비트다. 한쪽이라도 모르면 「다름」이라고 하지 않는다(옛 줄·오퍼레이터를 거치지 않은 요청).
pub fn other_operator<'r>(row: Option<&'r str>, asking: Option<&str>) -> Option<&'r str> {
    let (row, asking) = (row?, asking?);
    (!row.eq_ignore_ascii_case(asking)).then_some(row)
}

/// 그 (스레드, 작업)을 쥔 쪽의 만료 시각(409 응답에 싣는다).
const HELD_SQL: &str = concat!(
    "select ",
    crate::iso!("expires_at"),
    " from agent_thread_claim where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid and work_key = $4"
);

/// 작업 없는 잡기('')와 작업 잡기는 서로를 막는다 — 남(다른 holder)이 같은 스레드에 쥔 살아 있는 줄 중
/// 한쪽이라도 ''이고 열쇠가 다른 줄의 만료 시각. 옛 러너('')가 쥔 스레드에 새 러너가 작업 턴을 겹쳐 띄우지 않게 한다(#866).
const CROSS_SQL: &str = concat!(
    "select ",
    crate::iso!("expires_at"),
    " from agent_thread_claim where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid \
       and work_key <> $4 and (work_key = '' or $4 = '') and holder <> $5 and expires_at > now() \
     order by expires_at desc limit 1"
);

/// 에이전트마다 한 줄 — 트랜잭션이 끝나면 풀린다.
const LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('agent_turn_cap:' || $1::text, 0))";

/// 이 holder 가 이 (스레드, 작업)의 줄을 이미 쥐고 있는가(하트비트). 만료됐어도 쥔 것으로 본다 — 늦은 하트비트로 도는 턴을 끊지 않는다.
const MINE_SQL: &str = "select exists(select 1 from agent_thread_claim \
       where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid and work_key = $5 and holder = $4)";

/// 러너가 밝힌 작업이 그 에이전트가 그 스레드에서 맡은 **열린** 작업인가(security ① — 작업 id 는 러너 말이 아니라 서버가 확인한다).
const WORK_OPEN_SQL: &str = "select exists(select 1 from work \
       where id = $1::uuid and assignee_account_id = $2::uuid and channel_id = $3::uuid and thread_root_id = $4::uuid \
         and closed_at is null)";

/// 원인 글 → 그 에이전트의 열린 작업(P2a D2). 턴 끝 판정의 [`super::turn_end_judge::WORK_SQL`] 중 **정확한 두 갈래만** 쓴다 —
/// 그 글이 라우팅된 작업(`message.routed`), 없으면 그 글이 낳은 작업(`source_message_id`). 「스레드의 아무 열린 작업」
/// 갈래는 쓰지 않는다: 열쇠를 잘못 붙이느니 작업 없는 잡기(스레드 전체)로 떨어진다.
pub const CAUSE_WORK_SQL: &str = "select x.id::text from ( \
       (select rw.id, 1 as ord from work_event e join work rw on rw.id = e.work_id \
         where rw.assignee_account_id = $1::uuid and rw.channel_id = $2::uuid and rw.thread_root_id = $3::uuid \
           and rw.closed_at is null and e.kind = 'message.routed' and e.payload->>'messageId' = $4::uuid::text \
         order by e.id desc limit 1) \
       union all \
       (select sw.id, 2 from work sw \
         where sw.source_message_id = $4::uuid and sw.assignee_account_id = $1::uuid and sw.channel_id = $2::uuid \
           and sw.thread_root_id = $3::uuid and sw.closed_at is null \
         order by sw.created_at desc, sw.id desc limit 1) \
     ) x order by x.ord limit 1";

/// 원인 글로 작업을 정한다 — 없으면 `None`(작업 없는 잡기로 간다). 읽기뿐.
pub async fn work_for_cause(
    pool: &PgPool,
    agent: &str,
    channel: &str,
    root: &str,
    cause: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(CAUSE_WORK_SQL)
        .bind(agent)
        .bind(channel)
        .bind(root)
        .bind(cause)
        .fetch_optional(pool)
        .await
}

/// 그 에이전트가 **다른 (스레드, 작업)에** 쥔 살아 있는 임대 수.
const LIVE_SQL: &str = "select count(*)::int8 from agent_thread_claim \
       where agent_id = $1::uuid and expires_at > now() \
         and not (channel_id = $2::uuid and thread_root_id = $3::uuid and work_key = $4)";

/// 스위치 글자 → 상한(순수). `None` 이 「상한 없음」이다.
pub fn parse_cap(raw: Option<&str>) -> Option<i64> {
    let v = raw.map(|v| v.trim().to_ascii_lowercase());
    match v.as_deref() {
        None | Some("") | Some("0" | "off") => DEFAULT_CAP,
        Some(s) if valid(s) => s.parse::<i64>().ok(),
        Some(_) => DEFAULT_CAP,
    }
}

/// 1..=[`CAP_MAX`] 의 숫자 글자인가(앞 0·부호·소수점은 받지 않는다).
fn valid(s: &str) -> bool {
    s.len() <= 3
        && s.bytes().all(|b| b.is_ascii_digit())
        && !s.starts_with('0')
        && s.parse::<i64>().is_ok_and(|n| (1..=CAP_MAX).contains(&n))
}

/// 적힌 env 값이 읽히지 않았는가 — 상한 없음으로 읽은 까닭을 로그에 남길 때 쓴다(순수).
fn ignored(raw: Option<&str>) -> bool {
    let Some(v) = raw.map(|v| v.trim().to_ascii_lowercase()) else {
        return false;
    };
    !(v.is_empty() || v == "0" || v == "off" || valid(&v))
}

/// 환경 변수 [`SWITCH_ENV`] 에서 읽는다(프로세스에 한 번) — 워크스페이스 기본값.
pub fn env_cap() -> Option<i64> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let raw = crate::env_once::get(&crate::env_once::AGENT_TURN_CAP);
    if ignored(raw) {
        WARNED.call_once(|| {
            eprintln!("front: {SWITCH_ENV} is not 0, off or 1..={CAP_MAX} — no per-agent turn cap");
        });
    }
    parse_cap(raw)
}

/// 그 에이전트의 상한 — DB(`agent_config.turn_cap`, ⑤-a, 0 = 상한 없음) → env → 기본(상한 없음).
pub fn cap_for(agent: &str) -> Option<i64> {
    let snap = super::workspace_limits::snapshot();
    let db = snap
        .agents
        .get(&agent.to_ascii_lowercase())
        .and_then(|c| c.turn_cap);
    super::workspace_limits::agent_cap(db, env_cap)
}

/// 잡기 한 번의 인자.
#[derive(Debug, Clone, Copy)]
pub struct Want<'a> {
    pub agent: &'a str,
    pub channel: &'a str,
    pub root: &'a str,
    pub holder: &'a str,
    pub ttl_secs: i32,
    /// 그 턴이 맡은 작업 id — `""` 는 작업을 밝히지 않은 잡기(옛 러너)로, 스레드 하나에 임대 하나인 예전 규칙 그대로다.
    pub work: &'a str,
    /// 이 요청을 인증한 오퍼레이터 — 본문이 아니라 인증에서 온다. 오퍼레이터를 거치지 않았으면 `None`.
    pub operator: Option<&'a str>,
}

/// 잡기의 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 잡았다(또는 늘렸다) — 만료 시각.
    Held(String),
    /// 같은 에이전트의 다른 러너가 그 스레드를 쥐고 있다 — 그 줄의 만료 시각.
    Taken(Option<String>),
    /// 상한이 찼다 — 다른 스레드에 쥔 살아 있는 임대 수와 상한.
    Capped { live: i64, cap: i64 },
    /// 밝힌 작업이 그 에이전트·스레드의 열린 작업이 아니다(새 잡기만 — 이미 쥔 줄의 하트비트는 확인하지 않는다).
    BadWork,
}

/// 스레드(·작업) 임대를 잡는다. 에이전트마다 줄을 세우고, `cap` 이 `None` 이면 세지 않는다.
pub async fn claim(pool: &PgPool, want: Want<'_>, cap: Option<i64>) -> sqlx::Result<Outcome> {
    let Want {
        agent,
        channel,
        root,
        holder,
        ttl_secs,
        work,
        operator,
    } = want;
    let upsert = || {
        sqlx::query_as::<_, (String, Option<String>)>(UPSERT_SQL)
            .bind(agent)
            .bind(channel)
            .bind(root)
            .bind(holder)
            .bind(ttl_secs)
            .bind(work)
            .bind(operator)
    };
    let held = || {
        sqlx::query_scalar::<_, String>(HELD_SQL)
            .bind(agent)
            .bind(channel)
            .bind(root)
            .bind(work)
    };
    // 줄 세우기는 상한이 꺼져 있어도 한다 — 「작업 없는 잡기('')는 스레드 전체」 규칙(아래 CROSS)을 세기와 적기 사이에 지키려고.
    let mut tx = pool.begin().await?;
    sqlx::query(LOCK_SQL).bind(agent).execute(&mut *tx).await?;
    let mine: bool = sqlx::query_scalar(MINE_SQL)
        .bind(agent)
        .bind(channel)
        .bind(root)
        .bind(holder)
        .bind(work)
        .fetch_one(&mut *tx)
        .await?;
    // 새로 잡는 작업 줄은 서버가 작업을 확인한다. 이미 쥔 줄의 하트비트는 보지 않는다 — 도는 사이 작업이 닫혀도 턴을 끊지 않는다.
    if !mine && !work.is_empty() {
        let open: bool = sqlx::query_scalar(WORK_OPEN_SQL)
            .bind(work)
            .bind(agent)
            .bind(channel)
            .bind(root)
            .fetch_one(&mut *tx)
            .await?;
        if !open {
            tx.commit().await?;
            return Ok(Outcome::BadWork);
        }
    }
    let cross: Option<String> = sqlx::query_scalar(CROSS_SQL)
        .bind(agent)
        .bind(channel)
        .bind(root)
        .bind(work)
        .bind(holder)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(at) = cross {
        tx.commit().await?;
        return Ok(Outcome::Taken(Some(at)));
    }
    if let (Some(cap), false) = (cap, mine) {
        let live: i64 = sqlx::query_scalar(LIVE_SQL)
            .bind(agent)
            .bind(channel)
            .bind(root)
            .bind(work)
            .fetch_one(&mut *tx)
            .await?;
        if live >= cap {
            tx.commit().await?;
            return Ok(Outcome::Capped { live, cap });
        }
    }
    let mut row_operator = None;
    let out = match upsert().fetch_optional(&mut *tx).await? {
        Some((at, op)) => {
            row_operator = op;
            Outcome::Held(at)
        }
        None => Outcome::Taken(held().fetch_optional(&mut *tx).await?),
    };
    tx.commit().await?;
    // n1 측정 — 받되(거절하면 도는 턴이 끊긴다) 줄의 주인이 아닌 쪽의 하트비트였으면 한 줄 남긴다.
    if let (Some(owner), Some(asking)) =
        (other_operator(row_operator.as_deref(), operator), operator)
        && super::measure::due(
            format!("claim.other_operator:{agent}:{root}:{asking}"),
            super::measure::V10_NOTE_EVERY,
        )
    {
        super::measure::record(super::measure::claim_other_operator_event(
            agent, channel, root, owner, asking,
        ));
    }
    Ok(out)
}

/// 놓기 — 그 holder 의 줄만 지운다. 줄과 요청의 오퍼레이터를 둘 다 알면 같을 때만이다: 다른 오퍼레이터가 holder 글자만 대고
/// 남의 살아 있는 줄을 지우면 기기 넘김 조건 ㉢(다른 러너의 살아 있는 줄 없음)이 거짓으로 참이 된다(security C1).
pub const RELEASE_SQL: &str = "delete from agent_thread_claim \
       where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid and work_key = $5 and holder = $4 \
         and (operator_id is null or $6::uuid is null or operator_id = $6::uuid)";

/// 막힘 표 — (에이전트, 스레드) → 마지막으로 적은 때. 빈 열쇠는 로그 줄의 간격이다.
static NOTED: Mutex<Option<HashMap<(String, String), Instant>>> = Mutex::new(None);

/// 이 열쇠를 지금 적을 차례인가(간격 안이면 `false`). 표가 차면 비운다.
fn due(key: (String, String), now: Instant) -> bool {
    let Ok(mut g) = NOTED.lock() else {
        return false;
    };
    let map = g.get_or_insert_with(HashMap::new);
    if map
        .get(&key)
        .is_some_and(|at| now.duration_since(*at) < NOTE_EVERY)
    {
        return false;
    }
    if map.len() >= NOTED_MAX {
        map.clear();
    }
    map.insert(key, now);
    true
}

/// 막힌 잡기를 적는다 — 측정 한 줄((에이전트, 스레드)마다 간격에 한 번)과 로그 한 줄(간격에 한 번). 응답을 기다리게 하지 않는다.
pub fn note_wait(agent: &str, channel: &str, root: &str, live: i64, cap: i64) {
    let now = Instant::now();
    if due((String::new(), String::new()), now) {
        eprintln!("front: agent turn cap {cap} reached — new turns wait in the inbox");
    }
    if !due((agent.to_owned(), root.to_owned()), now) {
        return;
    }
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_TURN_CAP_WAIT,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(root.to_owned()),
        ref_id: None,
        value: Some(live),
        detail: Some(json!({ "cap": cap })),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_operator_needs_both_sides_known_and_different() {
        assert_eq!(other_operator(Some("a1"), Some("b2")), Some("a1"));
        assert_eq!(other_operator(Some("a1"), Some("A1")), None);
        assert_eq!(other_operator(None, Some("b2")), None);
        assert_eq!(other_operator(Some("a1"), None), None);
    }

    #[test]
    fn cap_is_off_unless_a_valid_number_is_set() {
        assert_eq!(DEFAULT_CAP, None);
        for (raw, want, warn) in [
            (None, None, false),
            (Some(""), None, false),
            (Some("  "), None, false),
            (Some("0"), None, false),
            (Some(" OFF "), None, false),
            (Some("1"), Some(1), false),
            (Some(" 4 "), Some(4), false),
            (Some("16"), Some(16), false),
            (Some("256"), Some(256), false),
            // 잘못 적은 값은 상한 없음으로 읽고 로그로 알린다.
            (Some("257"), None, true),
            (Some("9999"), None, true),
            (Some("-1"), None, true),
            (Some("3.5"), None, true),
            (Some("on"), None, true),
            (Some("00"), None, true),
            (Some("04"), None, true),
        ] {
            assert_eq!(parse_cap(raw), want, "{raw:?}");
            assert_eq!(ignored(raw), warn, "{raw:?}");
        }
    }

    #[test]
    fn sql_counts_only_live_claims_on_other_threads() {
        assert!(LIVE_SQL.contains("expires_at > now()"));
        assert!(LIVE_SQL.contains(
            "not (channel_id = $2::uuid and thread_root_id = $3::uuid and work_key = $4)"
        ));
        // 작업 칸은 잡기·하트비트·쥔 쪽 읽기 모두의 열쇠다.
        for sql in [UPSERT_SQL, HELD_SQL, MINE_SQL] {
            assert!(sql.contains("work_key"), "{sql}");
        }
        // 하트비트 판정은 holder 까지 본다 — 남의 줄을 내 것으로 읽지 않는다.
        assert!(MINE_SQL.contains("holder = $4"));
        for sql in [
            HELD_SQL,
            LOCK_SQL,
            MINE_SQL,
            LIVE_SQL,
            CROSS_SQL,
            WORK_OPEN_SQL,
            CAUSE_WORK_SQL,
        ] {
            let low = sql.to_ascii_lowercase();
            assert!(low.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete "] {
                assert!(!low.contains(w), "{sql}");
            }
        }
        // 넣는 줄은 부른 에이전트의 것뿐이다.
        assert!(UPSERT_SQL.starts_with("insert into agent_thread_claim (agent_id,"));
    }

    #[test]
    fn work_is_checked_against_the_agent_thread_and_open_state() {
        // 러너가 밝힌 작업은 그 에이전트·채널·스레드의 열린 작업이어야 한다.
        for part in [
            "id = $1::uuid",
            "assignee_account_id = $2::uuid",
            "channel_id = $3::uuid",
            "thread_root_id = $4::uuid",
            "closed_at is null",
        ] {
            assert!(WORK_OPEN_SQL.contains(part), "{part}");
        }
        // 원인 글 해석은 정확한 두 갈래(라우팅·낳은 글)뿐 — 「스레드의 아무 열린 작업」 갈래는 없다.
        assert!(CAUSE_WORK_SQL.contains("'message.routed'"));
        assert!(CAUSE_WORK_SQL.contains("source_message_id = $4::uuid"));
        assert_eq!(CAUSE_WORK_SQL.matches("closed_at is null").count(), 2);
        assert_eq!(
            CAUSE_WORK_SQL
                .matches("assignee_account_id = $1::uuid")
                .count(),
            2
        );
        assert!(!CAUSE_WORK_SQL.contains("updated_at desc"));
    }

    #[test]
    fn a_blocked_key_is_noted_once_per_interval() {
        let key = || ("a-note-test".to_owned(), "t-note-test".to_owned());
        let t0 = Instant::now();
        assert!(due(key(), t0));
        assert!(!due(key(), t0 + Duration::from_secs(1)));
        assert!(!due(key(), t0 + NOTE_EVERY - Duration::from_millis(1)));
        assert!(due(key(), t0 + NOTE_EVERY));
        // 다른 스레드는 따로 센다.
        assert!(due(("a-note-test".to_owned(), "t-other".to_owned()), t0));
    }

    #[test]
    fn note_is_a_noop_outside_a_runtime() {
        // 측정이 꺼져 있거나 런타임 밖이면 그냥 돌아온다.
        note_wait("a", "c", "t", 16, 16);
    }
}
