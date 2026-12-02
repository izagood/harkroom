//! 위임 = 하위 작업 행 + 턴 끝 판정(D1) — 위임 옆에 작업 행을 **따라 적는다**. 위임의 닫힘·알림은 바꾸지 않는다.
//!
//! - 이름은 그림자지만 **여기서 적은 작업 행은 읽힌다**: 턴 끝 판정([`super::turn_end_judge`], `on` 이면 뿌리를 닫는다)·목적 루프
//!   ([`super::objective_loop`], 열린 하위 작업을 기다릴 근거로 본다)·작업 잡기([`super::work_claim`]). 따라 적기를 놓치면 그 길들이 어긋난다.
//! - 위임의 정본은 여전히 `team_delegation`·`team_delegation_item` 이다. 여기서는 그 옆에 `work` 행을 따라 적는다:
//!   위임 글이 커밋된 뒤 [`delegation_created`] 가 위임자의 부모 작업을 찾거나 만들고 담당마다 하위 작업(`running`)을 세운다.
//!   의무가 닫히는 자리마다(`measure::delegation_outcomes` 옆) [`delegation_closed`] 가 그 하위 작업을 닫고
//!   `delegation.closed` 사건을 남긴다.
//! - **기존 트랜잭션 안에서 문장을 돌리지 않는다.** 모두 요청 밖(`tokio::spawn`)에서 다른 연결로 돈다 — 실패는 로그 한 줄
//!   (오류 갈래만)로 삼킨다. 닫힘 훅은 부른 쪽 tx 가 커밋되기 전에 돌 수 있어, 그 tx 가 롤백되면 작업 행이 앞서 닫힌다(근삿값).
//! - 결말 → 작업 상태는 [`state_for`] 의 표다.
//! - 닫힘 훅을 놓친 하위 작업은 [`resync_closed`] 가 다시 맞춘다(FX2a) — 위임 기한 루프(문지기 아래)가 부르고, [`RESYNC_EVERY`] 에
//!   한 번, 의무는 이미 닫혔는데([`RESYNC_GRACE_SEC`] 넘게) 아직 열려 있는 하위 작업을 같은 닫기로 닫는다. 놓친 채 두면 그 뿌리 작업은
//!   「아래 안 끝난 작업」 때문에 닫히지도, 다시 불리지도, 정리되지도 않는다.
//! - 턴 끝 판정 [`judge`] 는 순수 함수다(사실 → 판정). 턴 끝 자리에서 사실을 읽어 판정을 적는 일은
//!   [`super::turn_end_judge`] 가 한다(기록만).
//! - 스위치 `HARKROOM_TURN_END_JUDGE`(`off` | `shadow`(기본) | `on`) — [`switch_from_env`]. `off` 면 그림자 기록을 켜지 않는다.
//!   이 모듈의 따라 적기는 `on` 과 `shadow` 에서 똑같이 돈다. `on` 의 뒷일(뿌리 닫기·다시 부름)은 [`super::turn_end_judge`] 와
//!   [`super::objective_loop`] 가 한다.
use super::work::{self, NewWork};
use serde_json::json;
use sqlx::PgPool;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 그림자 기록이 쓰는 권한 — `work::WORK_PRIVILEGES` + 위임 표 읽기 + 182 의 새 칸 + 위임 글의 원장 칸 읽기. 시퀀스는 `work::WORK_SEQUENCE_PRIVILEGES`.
/// 없으면 `main.rs` 가 켜지 않는다(나머지는 그대로 돈다). `work.delegation_id` 줄은 마이그레이션 182 가 안 깔린 DB 를 거른다.
pub const WORK_SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work", "INSERT"),
    ("work", "UPDATE"),
    ("work.delegation_id", "INSERT"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    // 하위 작업의 원인 사람·위임장을 위임 글 행에서 읽는다(`work::INSERT_DELEGATED_SQL`).
    ("message.id", "SELECT"),
    ("message.principal_account_id", "SELECT"),
    ("message.mandate_id", "SELECT"),
];

/// 하위 작업이 닫힐 때 남기는 사건 종류.
pub const EVENT_DELEGATION_CLOSED: &str = "delegation.closed";
/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_TURN_END_JUDGE";
/// 맞춤 간격 — 부르는 쪽(기한 루프)은 더 자주 돌아도 이 간격에 한 번만 읽는다.
pub const RESYNC_EVERY: Duration = Duration::from_secs(60);
/// 의무가 닫힌 뒤 이만큼 지난 것만 맞춘다 — 닫힘 훅(요청 밖 spawn)이 먼저 돌 틈이다.
pub const RESYNC_GRACE_SEC: i32 = 60;
/// 한 번에 맞추는 하위 작업 수 상한.
pub const RESYNC_MAX: i64 = 100;

/// 놓친 닫힘 찾기 — `$1` 틈(초), `$2` 상한. 열린 하위 작업 가운데 그 (위임, 담당) 의무가 이미 닫힌 것.
/// 돌려주는 칸: 위임 id, 담당, 결말, 닫힌 까닭. 아는 결말([`state_for`])만 고른다 — 모르는 결말은 닫을 수 없어 상한만 채운다.
/// 이미 끝난 상태인데 `closed_at` 만 빈 행은 고르지 않는다(N8g) — `work::set_state` 는 같은 상태면 아무것도 하지 않으므로
/// 그런 행이 앞에 쌓이면 상한을 영영 차지해 뒤 행이 맞춰지지 않는다.
/// 새 권한은 없다: `work`·`team_delegation_item` 읽기는 [`WORK_SHADOW_PRIVILEGES`] 에 이미 있다.
pub const RESYNC_SQL: &str = "select w.delegation_id::text, w.assignee_account_id::text, i.outcome, i.closed_reason \
       from work w \
       join team_delegation_item i \
         on i.delegation_id = w.delegation_id and i.delegate_account_id = w.assignee_account_id \
      where w.delegation_id is not null and w.closed_at is null \
        and w.state not in ('done', 'failed', 'canceled') \
        and i.outcome in ('reported', 'done', 'failed', 'timeout', 'closed', 'canceled') \
        and coalesce(i.closed_at, w.created_at) < now() - make_interval(secs => $1::int) \
      order by w.created_at, w.id limit $2";

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 그림자 기록을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 스위치 값. `On` 은 이 단계에서 `Shadow` 와 같은 동작이다(모듈 머리 참고).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Off,
    Shadow,
    On,
}

/// 스위치 글자를 읽는다 — 없거나 모르는 값이면 `Shadow`(기본). 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_switch(raw: Option<&str>) -> Switch {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("off") => Switch::Off,
        Some("on") => Switch::On,
        _ => Switch::Shadow,
    }
}

/// 환경 변수 [`SWITCH_ENV`] 에서 읽는다.
pub fn switch_from_env() -> Switch {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 위임 결말(`team_delegation_item.outcome`) → 하위 작업 상태.
///
/// | 결말 | 작업 상태 | 까닭 |
/// |---|---|---|
/// | `reported`·`done` | `done` | 담당이 보고했다 |
/// | `failed` | `failed` | 담당이 실패를 알렸다 |
/// | `timeout` | `failed` | 기한까지 답이 없었다 — 일은 되지 않았다 |
/// | `closed`(대체·위임자 닫음·idle·max_age)·`canceled` | `canceled` | 결과와 무관하게 접혔다 |
///
/// 모르는 결말은 `None`(아무것도 하지 않는다).
pub fn state_for(outcome: &str) -> Option<&'static str> {
    match outcome {
        "reported" | "done" => Some("done"),
        "failed" | "timeout" => Some("failed"),
        "closed" | "canceled" => Some("canceled"),
        _ => None,
    }
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    e.as_database_error().map_or("io", |_| "db")
}

fn spawn<F>(f: impl FnOnce(&'static PgPool) -> F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(f(pool));
}

/// 위임 글이 **커밋된 뒤** 부른다 — 요청 밖에서 부모·하위 작업 행을 세운다. 꺼져 있으면 아무것도 하지 않는다.
pub fn delegation_created(delegation_id: &str) {
    let id = delegation_id.to_owned();
    spawn(move |pool| async move {
        if let Err(e) = delegation_created_with(pool, &id).await {
            eprintln!("work shadow: delegation.created skipped ({})", kind_of(&e));
        }
    });
}

/// [`delegation_created`] 의 몸통. 되풀이해도 같은 결과다 — 부모는 열린 행을 다시 찾고, 하위는 (위임, 담당) 유일 인덱스가 막는다.
/// 새로 만든 하위 작업 수를 돌려준다. 위임 행이 없으면 0.
pub async fn delegation_created_with(pool: &PgPool, delegation_id: &str) -> sqlx::Result<usize> {
    let head: Option<(String, String, String, String, String)> = sqlx::query_as(
        "select channel_id::text, thread_root_id::text, lead_account_id::text, message_id::text, \
                to_char(deadline_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
           from team_delegation where id = $1::uuid",
    )
    .bind(delegation_id)
    .fetch_optional(pool)
    .await?;
    let Some((channel, thread, lead, message, deadline)) = head else {
        return Ok(0);
    };
    let delegates: Vec<String> = sqlx::query_scalar(
        "select delegate_account_id::text from team_delegation_item \
          where delegation_id = $1::uuid order by delegate_account_id",
    )
    .bind(delegation_id)
    .fetch_all(pool)
    .await?;
    if delegates.is_empty() {
        return Ok(0);
    }
    // 위임자의 부모 작업 — 그 스레드에서 위임자가 맡은 열린 작업 가운데 가장 새것(위임자 자신이 받은 위임의 하위 작업일 수 있다).
    // F1a 자기 조각(담당 = 위임자)이면 앞서 세운 자기 조각의 작업은 부모로 잡지 않는다 — 조각끼리는 사슬이 아니라 형제다.
    let self_piece = delegates.iter().any(|d| d == &lead);
    let found: Option<String> = sqlx::query_scalar(
        "select w.id::text from work w \
          where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null \
            and not ($3::bool and exists ( \
                  select 1 from team_delegation sd \
                   where sd.id = w.delegation_id and sd.lead_account_id = w.assignee_account_id)) \
          order by w.created_at desc, w.id desc limit 1",
    )
    .bind(&thread)
    .bind(&lead)
    .bind(self_piece)
    .fetch_optional(pool)
    .await?;
    let parent = match found {
        Some(p) => p,
        None => {
            let root = NewWork {
                channel_id: &channel,
                thread_root_id: &thread,
                source_message_id: Some(&thread),
                assignee_account_id: Some(&lead),
                ..Default::default()
            };
            match work::create(pool, &root, None).await? {
                Some(p) => p,
                None => return Ok(0),
            }
        }
    };
    let mut made = 0;
    for d in &delegates {
        let child = NewWork {
            channel_id: &channel,
            thread_root_id: &thread,
            parent_id: Some(&parent),
            source_message_id: Some(&message),
            assignee_account_id: Some(d),
            requester_account_id: Some(&lead),
            due_at_iso: Some(&deadline),
            delegation_id: Some(delegation_id),
            ..Default::default()
        };
        // 이미 있으면(되풀이) `None` — 상태도 건드리지 않는다.
        if let Some(id) = work::create(pool, &child, Some(&lead)).await? {
            work::set_state(pool, &id, "running", None).await?;
            made += 1;
        }
    }
    Ok(made)
}

/// 닫힌 위임 의무들 — `ids` 는 **위임 id**(`team_delegation.id`)다(`measure::delegation_outcomes` 와 같은 값).
/// `delegate` 가 있으면 그 담당의 하위 작업만, 없으면 그 위임의 아직 안 끝난 하위 작업 전부를 닫는다
/// (이미 끝난 작업은 그대로 둔다 — 보고된 뒤 idle 로 닫히는 의무는 작업이 이미 `done` 이다).
pub fn delegation_closed(
    ids: &[String],
    delegate: Option<&str>,
    outcome: &str,
    reason: Option<&str>,
) {
    if ids.is_empty() || POOL.get().is_none() {
        return;
    }
    let (ids, delegate) = (ids.to_vec(), delegate.map(str::to_owned));
    let (outcome, reason) = (outcome.to_owned(), reason.map(str::to_owned));
    spawn(move |pool| async move {
        for id in &ids {
            let r =
                delegation_closed_with(pool, id, delegate.as_deref(), &outcome, reason.as_deref());
            if let Err(e) = r.await {
                eprintln!("work shadow: delegation.closed skipped ({})", kind_of(&e));
            }
        }
    });
}

/// [`delegation_closed`] 의 몸통(위임 하나). 닫은 하위 작업 수를 돌려준다. 모르는 결말이면 0.
pub async fn delegation_closed_with(
    pool: &PgPool,
    delegation_id: &str,
    delegate: Option<&str>,
    outcome: &str,
    reason: Option<&str>,
) -> sqlx::Result<usize> {
    close_children(pool, delegation_id, delegate, outcome, reason, false).await
}

/// 닫기 한 번 — 훅([`delegation_closed_with`])과 맞춤([`resync_closed_with`])이 같이 쓴다. 되풀이해도 같은 결과다(열린 작업만 닫는다).
/// `resync` 면 사건에 `resync: true` 를 싣는다(훅을 놓쳐 뒤늦게 닫았다는 표시).
async fn close_children(
    pool: &PgPool,
    delegation_id: &str,
    delegate: Option<&str>,
    outcome: &str,
    reason: Option<&str>,
    resync: bool,
) -> sqlx::Result<usize> {
    let Some(state) = state_for(outcome) else {
        return Ok(0);
    };
    let open: Vec<String> = sqlx::query_scalar(
        "select id::text from work \
          where delegation_id = $1::uuid and closed_at is null \
            and ($2::uuid is null or assignee_account_id = $2::uuid) \
          order by created_at, id",
    )
    .bind(delegation_id)
    .bind(delegate)
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for w in &open {
        if work::set_state(pool, w, state, None).await? {
            let mut payload = json!({ "outcome": outcome, "reason": reason });
            if resync {
                payload["resync"] = json!(true);
            }
            work::append_event(pool, w, EVENT_DELEGATION_CLOSED, None, &payload).await?;
            n += 1;
        }
    }
    Ok(n)
}

/// 맞춤 한 번(FX2a) — 의무는 닫혔는데 열려 있는 하위 작업을 그 결말대로 닫는다. 닫은 수를 돌려준다.
/// 훅과 겹쳐도 한 번만 닫힌다(`work::set_state` 가 행을 잠그고, 같은 상태면 아무것도 하지 않는다).
pub async fn resync_closed_with(pool: &PgPool, grace_sec: i32, max: i64) -> sqlx::Result<usize> {
    let missed: Vec<(String, String, String, Option<String>)> = sqlx::query_as(RESYNC_SQL)
        .bind(grace_sec)
        .bind(max)
        .fetch_all(pool)
        .await?;
    let mut n = 0;
    for (delegation, delegate, outcome, reason) in &missed {
        // 한 행의 실패가 회차 전체를 멈추지 않게 삼키고 다음 행으로 간다(N8g) — 실패한 행은 다음 회차에 다시 고른다.
        match close_children(
            pool,
            delegation,
            Some(delegate),
            outcome,
            reason.as_deref(),
            true,
        )
        .await
        {
            Ok(k) => n += k,
            Err(e) => eprintln!("work shadow: resync row skipped ({})", kind_of(&e)),
        }
    }
    Ok(n)
}

/// 마지막으로 맞춘 때.
static RESYNCED: Mutex<Option<Instant>> = Mutex::new(None);

/// 지금 맞출 차례인가 — [`RESYNC_EVERY`] 에 한 번만 참이다(참이면 때를 적는다).
fn resync_due(now: Instant) -> bool {
    let Ok(mut at) = RESYNCED.lock() else {
        return false;
    };
    if at.is_some_and(|t| now.duration_since(t) < RESYNC_EVERY) {
        return false;
    }
    *at = Some(now);
    true
}

/// 위임 기한 루프가 스윕마다 부른다(문지기 아래 — 서버가 여럿이어도 한 곳만 돈다). 그림자가 꺼져 있으면 아무것도 하지 않는다.
/// 실패는 로그 한 줄(오류 갈래만)로 삼킨다 — 다음 차례에 다시 본다.
pub async fn resync_closed() {
    let Some(pool) = POOL.get() else { return };
    if !resync_due(Instant::now()) {
        return;
    }
    match resync_closed_with(pool, RESYNC_GRACE_SEC, RESYNC_MAX).await {
        Ok(0) => {}
        Ok(n) => eprintln!("work shadow: resynced {n} child works whose delegation had closed"),
        Err(e) => eprintln!("work shadow: resync skipped ({})", kind_of(&e)),
    }
}

/// 턴이 끝났을 때 서버가 아는 사실. 모두 「그 에이전트 × 그 스레드 × 그 턴」 기준이다.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// 이 턴에 보고(`message.report`)를 냈다.
    pub posted_report: bool,
    /// 이 턴에 실패(`message.fail`)를 알렸다.
    pub posted_fail: bool,
    /// 사람에게 건 물음이 열려 있다.
    pub open_ask: bool,
    /// 스스로 예약한 깨움이 남아 있다.
    pub scheduled_wake: bool,
    /// 자기가 넘긴 하위 위임이 열려 있다.
    pub sub_delegation_open: bool,
    /// 이 턴에 글을 하나라도 냈다(보고·실패가 아니어도). 판정을 바꾸지 않는다 — 기록에 같이 싣는 재료다.
    pub posted_any: bool,
    /// 턴이 취소됐다(사람이 멈췄거나 새 부름이 밀어냈다).
    pub turn_canceled: bool,
}

/// 턴 끝 판정. `Silent` 만이 「맡은 일이 아무 매듭 없이 남았다」다 — 다음 단계가 담당을 다시 부를 근거.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 매듭지었다 — 보고·실패를 냈거나, 턴이 취소돼 따로 정리된다.
    Settled,
    /// 사람의 답을 기다린다.
    WaitingOnHuman,
    /// 예약한 깨움을 기다린다.
    WaitingOnWake,
    /// 하위 위임의 결말을 기다린다.
    WaitingOnChild,
    /// 아무 매듭 없이 끝났다(글을 냈더라도 보고·실패·기다림이 없다).
    Silent,
}

impl Verdict {
    /// 사건 payload 에 싣는 이름.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Settled => "settled",
            Verdict::WaitingOnHuman => "waiting_on_human",
            Verdict::WaitingOnWake => "waiting_on_wake",
            Verdict::WaitingOnChild => "waiting_on_child",
            Verdict::Silent => "silent",
        }
    }
}

/// 사실 → 판정(순수). 앞선 줄이 이긴다:
/// 1. 보고·실패를 냈다 → `Settled`(의무가 이미 닫혔다).
/// 2. 턴이 취소됐다 → `Settled`(취소 정리 길이 따로 닫는다 — 다시 부르면 취소를 거스른다).
/// 3. 열린 물음 → `WaitingOnHuman`(사람이 막고 있으면 다른 기다림보다 먼저 보인다).
/// 4. 열린 하위 위임 → `WaitingOnChild`.
/// 5. 예약한 깨움 → `WaitingOnWake`.
/// 6. 그 밖 → `Silent`.
pub fn judge(f: Facts) -> Verdict {
    if f.posted_report || f.posted_fail || f.turn_canceled {
        Verdict::Settled
    } else if f.open_ask {
        Verdict::WaitingOnHuman
    } else if f.sub_delegation_open {
        Verdict::WaitingOnChild
    } else if f.scheduled_wake {
        Verdict::WaitingOnWake
    } else {
        Verdict::Silent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_parses_with_shadow_default() {
        for (raw, want) in [
            (None, Switch::Shadow),
            (Some(""), Switch::Shadow),
            (Some("shadow"), Switch::Shadow),
            (Some("off"), Switch::Off),
            (Some(" OFF "), Switch::Off),
            (Some("on"), Switch::On),
            (Some("On"), Switch::On),
            (Some("1"), Switch::Shadow),
            (Some("true"), Switch::Shadow),
        ] {
            assert_eq!(parse_switch(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn outcome_maps_to_a_known_closed_work_state() {
        for (outcome, want) in [
            ("reported", Some("done")),
            ("done", Some("done")),
            ("failed", Some("failed")),
            ("timeout", Some("failed")),
            ("closed", Some("canceled")),
            ("canceled", Some("canceled")),
            ("", None),
            ("open", None),
        ] {
            assert_eq!(state_for(outcome), want, "{outcome}");
            if let Some(s) = want {
                assert!(work::STATES.contains(&s) && work::is_closed(s));
            }
        }
    }

    /// FX2a — 맞춤 문장은 읽기만 하고, 열린 하위 작업 × 닫힌 의무만 고르며, 고르는 결말은 전부 닫을 수 있는 것이다.
    #[test]
    fn resync_reads_only_open_children_of_closed_items() {
        let low = RESYNC_SQL.to_ascii_lowercase();
        assert!(low.starts_with("select "));
        for w in ["insert ", "update ", "delete ", "for update", " body"] {
            assert!(!low.contains(w), "{w}");
        }
        assert!(RESYNC_SQL.contains("w.delegation_id is not null and w.closed_at is null"));
        assert!(RESYNC_SQL.contains("i.delegate_account_id = w.assignee_account_id"));
        // N8g — 이미 끝난 상태의 행은 고르지 않는다(같은 상태면 set_state 가 아무것도 안 해 상한만 차지한다).
        let excluded = RESYNC_SQL
            .split("w.state not in (")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .unwrap();
        for st in work::STATES.iter().filter(|s| work::is_closed(s)) {
            assert!(excluded.contains(&format!("'{st}'")), "{st}");
        }
        assert!(RESYNC_SQL.contains("limit $2"));
        let listed = RESYNC_SQL
            .split("i.outcome in (")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .unwrap();
        let outcomes: Vec<&str> = listed
            .split(',')
            .map(|o| o.trim().trim_matches('\''))
            .collect();
        assert_eq!(outcomes.len(), 6);
        for o in outcomes {
            assert!(state_for(o).is_some(), "{o}");
        }
    }

    #[test]
    fn resync_runs_once_per_interval() {
        let t0 = Instant::now();
        assert!(resync_due(t0));
        assert!(!resync_due(t0 + Duration::from_secs(15)));
        assert!(!resync_due(t0 + RESYNC_EVERY - Duration::from_secs(1)));
        assert!(resync_due(t0 + RESYNC_EVERY));
        assert!(!resync_due(t0 + RESYNC_EVERY + Duration::from_secs(15)));
    }

    #[test]
    fn judge_table() {
        let f = Facts::default();
        let cases = [
            (f, Verdict::Silent),
            (
                Facts {
                    posted_any: true,
                    ..f
                },
                Verdict::Silent,
            ),
            (
                Facts {
                    posted_report: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    posted_fail: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    turn_canceled: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    open_ask: true,
                    ..f
                },
                Verdict::WaitingOnHuman,
            ),
            (
                Facts {
                    scheduled_wake: true,
                    ..f
                },
                Verdict::WaitingOnWake,
            ),
            (
                Facts {
                    sub_delegation_open: true,
                    ..f
                },
                Verdict::WaitingOnChild,
            ),
            // 겹칠 때의 앞뒤.
            (
                Facts {
                    posted_report: true,
                    open_ask: true,
                    scheduled_wake: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    posted_fail: true,
                    sub_delegation_open: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    turn_canceled: true,
                    open_ask: true,
                    ..f
                },
                Verdict::Settled,
            ),
            (
                Facts {
                    open_ask: true,
                    sub_delegation_open: true,
                    scheduled_wake: true,
                    ..f
                },
                Verdict::WaitingOnHuman,
            ),
            (
                Facts {
                    sub_delegation_open: true,
                    scheduled_wake: true,
                    ..f
                },
                Verdict::WaitingOnChild,
            ),
            (
                Facts {
                    scheduled_wake: true,
                    posted_any: true,
                    ..f
                },
                Verdict::WaitingOnWake,
            ),
        ];
        for (facts, want) in cases {
            assert_eq!(judge(facts), want, "{facts:?}");
        }
    }

    /// 일곱 사실의 모든 조합(128)에서 — `posted_any` 는 판정을 바꾸지 않고, `Silent` 는 매듭·기다림이 하나도 없을 때뿐이다.
    #[test]
    fn judge_exhaustive_invariants() {
        for bits in 0u8..128 {
            let b = |i: u8| bits & (1 << i) != 0;
            let facts = Facts {
                posted_report: b(0),
                posted_fail: b(1),
                open_ask: b(2),
                scheduled_wake: b(3),
                sub_delegation_open: b(4),
                posted_any: b(5),
                turn_canceled: b(6),
            };
            let v = judge(facts);
            assert_eq!(
                v,
                judge(Facts {
                    posted_any: !facts.posted_any,
                    ..facts
                })
            );
            let nothing = !(b(0) || b(1) || b(2) || b(3) || b(4) || b(6));
            assert_eq!(v == Verdict::Silent, nothing, "{facts:?}");
            assert_eq!(v == Verdict::Settled, b(0) || b(1) || b(6), "{facts:?}");
        }
    }

    #[test]
    fn verdict_names_are_distinct() {
        let all = [
            Verdict::Settled,
            Verdict::WaitingOnHuman,
            Verdict::WaitingOnWake,
            Verdict::WaitingOnChild,
            Verdict::Silent,
        ];
        let names: std::collections::HashSet<_> = all.iter().map(|v| v.as_str()).collect();
        assert_eq!(names.len(), all.len());
    }

    #[test]
    fn hooks_are_noops_when_not_enabled() {
        // 풀이 없으면(켜지 않았으면) 런타임 밖에서도 그냥 돌아온다.
        delegation_created("00000000-0000-4000-8000-000000000001");
        delegation_closed(
            &["00000000-0000-4000-8000-000000000001".into()],
            None,
            "closed",
            None,
        );
    }
}
