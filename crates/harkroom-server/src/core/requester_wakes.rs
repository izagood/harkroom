//! 사람이 턴을 멈춘 뒤 — **서버가 건** 예약과 PR 감시 가운데 그 턴을 시킨 사람의 것을 닫는다.
//!
//! 「그 사람」([`Scope::who`])은 시킨 본인이 멈췄으면 멈춘 사람이고, 소유자·admin 이 멈췄으면 멈춘 턴의 일을 시킨 사람이다
//! ([`super::wake_origin::stopped_asker`], 담당 쪽은 [`super::wake_origin::call_asker`]). 뒤의 것을 모르면 부르지 않는다. 멘션 턴의 멈춤만
//! 부른다 — 사람이 연 터미널, 에이전트 끄기, `turn.cancel` 의 정리는 부르지 않는다.
//!
//! 턴이 스스로 건 예약은 [`super::turn_settle`] 이 예약 줄에 옮겨 적힌 시킨 사람으로 닫는다. 서버가 나중에 쓰는 줄에는 그 값이 없으므로
//! 여기서는 서버가 적어 둔 일(`auth_work_id`)로 가른다: 그 일의 담당이 이 에이전트이고 시킨 사람이 그 사람일 때만이다. 일이 비었거나
//! 찾을 수 없으면 남긴다.
//!
//! - 닫는 것: 사용 한도 대기, 꺼진 기기를 기다리는 부름, 목적 다시 알림, PR 감시(머지 큐 감시도), 그리고 이 셋이 이미 울렸지만 아직 턴이 안 뜬 깨움.
//! - 닫지 않는 것: 스위치 시험의 결과 알림(미리 걸려 있지 않다), 자동화·예약 글·계획 자동 진행(사람이 따로 켠 것이다).
//! - 줄이나 구독에 시킨 사람이 계산돼 있고 그 사람과 다르면 일이 맞아도 남긴다. 한도 대기는 비어 있어도 남긴다.
//! - 범위([`Scope`]): 멈춘 에이전트는 그 스레드 전부, 넘겨받은 담당은 이번에 닫힌 위임의 일뿐이다.
//! - PR 감시 구독 하나에는 여러 사람의 몫(`pr_watch_work`)이 얹힌다. 그 사람의 몫만 지우고, 남은 몫이 없을 때만 구독을 지운다([`verdict`]).
//!   지우는 권한([`WATCH_CLOSE_PRIVILEGES`])이 없으면 감시만 남는다([`enable_watch`]).
//! - 차례: 예약 → 감시 → 울린 깨움. 앞의 둘을 닫는 사이에 울린 것까지 마지막 문장이 본다.
//! - 셋은 따로 커밋한다. 하나가 실패해도 나머지와, 앞서 닫은 위임·예약은 그대로다. 던지지 않는다.
//! - 닫은 것이 있으면 측정 한 줄([`KIND`])을 남긴다 — 지운 감시의 id 도 싣는다.
use super::wake_preempt::{Preempted, announce};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};

/// 측정 종류 — 한 번의 정리. `account_id` 는 그 예약·감시의 에이전트, `ref_id` 는 담당 쪽일 때 닫힌 위임, `value` 는 닫은 수의 합.
pub const KIND: &str = "turn.requester_closed";

/// PR 감시의 몫을 지우는 데 드는 권한(쓰기 역할). 구독의 `update` 는 줄을 잠그는 데 쓴다.
/// 새 운영 GRANT: `grant delete on pr_watch_work, pr_watch_subscriber`.
pub const WATCH_CLOSE_PRIVILEGES: &[(&str, &str)] = &[
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("pr_watch_subscriber", "DELETE"),
    ("pr_watch_subscriber.delegation_id", "UPDATE"),
    ("pr_watch_work", "SELECT"),
    ("pr_watch_work", "DELETE"),
    ("auth_work", "SELECT"),
];

static WATCH_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`WATCH_CLOSE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_watch() {
    WATCH_READY.store(true, Ordering::Relaxed);
}

/// 무엇을 닫나.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    pub agent: &'a str,
    pub thread: &'a str,
    /// 이 사람이 시킨 것만 닫는다.
    pub who: &'a str,
    /// 담당 쪽이면 이번에 닫힌 위임 — 그 위임이 낳은 일의 것만 닫는다.
    pub delegation: Option<&'a str>,
}

/// 닫은 것.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closed {
    pub waits: usize,
    /// 그 사람의 몫을 지운 감시 id.
    pub watches: Vec<String>,
    pub wakes: u64,
}

impl Closed {
    pub fn total(&self) -> usize {
        self.waits + self.watches.len() + self.wakes as usize
    }
}

/// 일 `k` 가 범위 안인가 — `$1` 에이전트, `$3` 그 사람, `$4` 위임(없으면 null).
macro_rules! theirs {
    () => {
        "k.assignee_account_id = $1::uuid and k.requester_account_id = $3::uuid \
           and ($4::uuid is null or k.delegation_id = $4::uuid)"
    };
}

/// 한도 대기·목적 다시 알림 예약을 닫는다(`$2` 스레드). 돌려주는 것은 (보고처, 대기 줄 id).
pub const WAITS_SQL: &str = concat!(
    "update agent_wake w set canceled_at = now() from message m, auth_work k \
      where m.id = w.message_id and k.id = w.auth_work_id \
        and w.account_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid \
        and w.fired_at is null and w.canceled_at is null and ",
    theirs!(),
    " and (m.meta->'wake' ? 'loop' or m.meta->'wake' ? 'quotaWait') \
      and (not m.meta->'wake' ? 'quotaWait' or m.shadow_principal_id is not null) \
      and coalesce(m.shadow_principal_id, $3::uuid) = $3::uuid \
      and coalesce(m.principal_account_id, $3::uuid) = $3::uuid \
      returning m.meta->'wake'->'reportTo', m.id::text"
);

/// 꺼진 기기를 기다리는 부름을 끝낸다. 돌려주는 것은 [`WAITS_SQL`] 과 같다.
pub const DEVICE_WAITS_SQL: &str = concat!(
    "update device_wait d set ended_at = now(), ended_how = 'stopped' from auth_work k \
      where k.id = d.auth_work_id and d.agent_id = $1::uuid and d.thread_root_id = $2::uuid \
        and d.fired_at is null and d.ended_at is null and ",
    theirs!(),
    " returning null::jsonb, d.line_id::text"
);

/// 그 사람의 몫이 있는 열린 감시의 구독을 잠근다. 몫을 읽고 지우는 것은 뒤 문장들이다 — 잠금을 기다리는 사이 다른 사람이 건 몫을 봐야 한다.
pub const LOCK_WATCHES_SQL: &str = concat!(
    "select s.watch_id::text from pr_watch_subscriber s \
       join pr_watch pw on pw.id = s.watch_id and pw.state = 'open' \
      where s.account_id = $1::uuid and s.thread_root_id = $2::uuid \
        and exists (select 1 from pr_watch_work p join auth_work k on k.id = p.auth_work_id \
                     where p.watch_id = s.watch_id and p.account_id = s.account_id and p.thread_root_id = s.thread_root_id and ",
    theirs!(),
    ") order by s.watch_id for update of s"
);

/// 잠근 구독(감시 `$5`)의 (계산된 시킨 사람이 있나, 그것이 그 사람인가, 범위 안의 몫, 다른 사람이나 모르는 이의 몫, 모든 몫).
pub const SHARES_SQL: &str = concat!(
    "select s.shadow_principal_id is not null, coalesce(s.shadow_principal_id = $3::uuid, false), \
            count(p.lane) filter (where ",
    theirs!(),
    "), count(p.lane) filter (where k.requester_account_id is distinct from $3::uuid), count(p.lane) \
       from pr_watch_subscriber s \
       left join pr_watch_work p on p.watch_id = s.watch_id and p.account_id = s.account_id and p.thread_root_id = s.thread_root_id \
       left join auth_work k on k.id = p.auth_work_id \
      where s.watch_id = $5::uuid and s.account_id = $1::uuid and s.thread_root_id = $2::uuid \
      group by s.shadow_principal_id"
);

/// 잠근 구독에서 범위 안의 몫을 지운다.
pub const DROP_SHARES_SQL: &str = concat!(
    "delete from pr_watch_work p using auth_work k \
      where k.id = p.auth_work_id and p.watch_id = $5::uuid and p.account_id = $1::uuid and p.thread_root_id = $2::uuid and ",
    theirs!()
);

/// 몫이 하나도 안 남은 구독을 지운다.
pub const DROP_WATCH_SQL: &str = "delete from pr_watch_subscriber s \
      where s.watch_id = $1::uuid and s.account_id = $2::uuid and s.thread_root_id = $3::uuid \
        and not exists (select 1 from pr_watch_work p where p.watch_id = s.watch_id and p.account_id = s.account_id \
                           and p.thread_root_id = s.thread_root_id)";

/// 이미 울렸지만 아직 턴이 안 뜬 깨움을 닫는다. 「안 뜬」의 뜻은 [`super::pr_watch_status::SUPERSEDE_SQL`] 과 같다.
pub const FIRED_SQL: &str = concat!(
    "update wake w set state = 'canceled', closed_at = now() from message m, auth_work k \
      where m.id = w.message_id and k.id = w.auth_work_id \
        and w.account_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid \
        and w.origin in ('quota_wait', 'objective_loop', 'pr_watch', 'pr_watch_lead', 'device_wait') \
        and w.state in ('pending', 'delivered') \
        and w.inbox_id is null and (w.claimed_until is null or w.claimed_until <= now()) and ",
    theirs!(),
    " and (w.origin <> 'quota_wait' or m.shadow_principal_id is not null) \
      and coalesce(m.shadow_principal_id, $3::uuid) = $3::uuid \
      and coalesce(m.principal_account_id, $3::uuid) = $3::uuid \
      and not exists (select 1 from secret_turn_lease l where l.agent_id = w.account_id \
                         and l.cause_message_id = w.message_id and l.ended_at is null)"
);

/// 구독 하나를 어떻게 할까.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    /// 그 사람의 몫만 지운다.
    Share,
    /// 몫을 지우고 구독도 지운다.
    Whole,
}

/// `known`·`same` 은 구독에 계산된 시킨 사람이 있는가와 그것이 그 사람인가. 비어 있으면 다른 사람이나 모르는 이의 몫(`others`)이 실제로
/// 있을 때만 몫을 지운다 — 없는데 비었으면 적히지 않은 몫이 있을 수 있다.
pub fn verdict(known: bool, same: bool, mine: i64, others: i64, all: i64) -> Verdict {
    if mine == 0 || (known && !same) || (!known && others == 0) {
        Verdict::Keep
    } else if known && mine == all {
        Verdict::Whole
    } else {
        Verdict::Share
    }
}

fn log_err(what: &str, e: &sqlx::Error) {
    // 값·id 를 남기지 않는다 — 종류만.
    eprintln!(
        "front: requester stop could not close {what} ({})",
        crate::db_trace::kind(e)
    );
}

async fn waits(write: &PgPool, s: Scope<'_>) -> Result<usize, sqlx::Error> {
    let mut tx = write.begin().await?;
    let mut rows: Vec<(Option<Value>, String)> = sqlx::query_as(WAITS_SQL)
        .bind(s.agent)
        .bind(s.thread)
        .bind(s.who)
        .bind(s.delegation)
        .fetch_all(&mut *tx)
        .await?;
    if super::device_wait::ready() {
        rows.extend(
            sqlx::query_as::<_, (Option<Value>, String)>(DEVICE_WAITS_SQL)
                .bind(s.agent)
                .bind(s.thread)
                .bind(s.who)
                .bind(s.delegation)
                .fetch_all(&mut *tx)
                .await?,
        );
    }
    let n = rows.len();
    let mut out = Preempted::default();
    super::turn_settle::closed_wakes(&mut tx, rows, &mut out).await?;
    announce(&mut tx, &out).await?;
    tx.commit().await?;
    Ok(n)
}

async fn watches(write: &PgPool, s: Scope<'_>) -> Result<Vec<String>, sqlx::Error> {
    let mut tx = write.begin().await?;
    let ids: Vec<String> = sqlx::query_scalar(LOCK_WATCHES_SQL)
        .bind(s.agent)
        .bind(s.thread)
        .bind(s.who)
        .bind(s.delegation)
        .fetch_all(&mut *tx)
        .await?;
    let mut done = Vec::new();
    for id in ids {
        let shares: Option<(bool, bool, i64, i64, i64)> = sqlx::query_as(SHARES_SQL)
            .bind(s.agent)
            .bind(s.thread)
            .bind(s.who)
            .bind(s.delegation)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((known, same, mine, others, all)) = shares else {
            continue;
        };
        let v = verdict(known, same, mine, others, all);
        if v == Verdict::Keep {
            continue;
        }
        sqlx::query(DROP_SHARES_SQL)
            .bind(s.agent)
            .bind(s.thread)
            .bind(s.who)
            .bind(s.delegation)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        if v == Verdict::Whole {
            sqlx::query(DROP_WATCH_SQL)
                .bind(&id)
                .bind(s.agent)
                .bind(s.thread)
                .execute(&mut *tx)
                .await?;
        }
        done.push(id);
    }
    tx.commit().await?;
    Ok(done)
}

async fn fired(write: &PgPool, s: Scope<'_>) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(FIRED_SQL)
        .bind(s.agent)
        .bind(s.thread)
        .bind(s.who)
        .bind(s.delegation)
        .execute(write)
        .await?
        .rows_affected())
}

/// 측정 줄(순수) — 수와 id 만.
pub fn event(s: Scope<'_>, c: &Closed) -> super::measure::Event {
    super::measure::Event {
        kind: KIND,
        account_id: Some(s.agent.to_owned()),
        thread_root_id: Some(s.thread.to_owned()),
        ref_id: s.delegation.map(str::to_owned),
        value: Some(c.total() as i64),
        detail: Some(json!({ "waits": c.waits, "watches": c.watches, "wakes": c.wakes })),
        ..Default::default()
    }
}

/// 범위 안의 것을 닫는다. 위임과 턴이 건 예약의 정리가 **커밋된 뒤에** 부른다. 닫은 것을 돌려준다(시험용).
pub async fn close(write: &PgPool, s: Scope<'_>) -> Closed {
    use super::channels::is_uuid;
    let mut c = Closed::default();
    if ![s.agent, s.thread, s.who]
        .into_iter()
        .chain(s.delegation)
        .all(is_uuid)
    {
        return c;
    }
    match waits(write, s).await {
        Ok(n) => c.waits = n,
        Err(e) => log_err("server wakes", &e),
    }
    if WATCH_READY.load(Ordering::Relaxed) {
        match watches(write, s).await {
            Ok(v) => c.watches = v,
            Err(e) => log_err("pr watches", &e),
        }
    }
    match fired(write, s).await {
        Ok(n) => c.wakes = n,
        Err(e) => log_err("fired wakes", &e),
    }
    if c.total() > 0 {
        super::measure::record(event(s, &c));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_subscription_needs_someone_elses_share() {
        use Verdict::*;
        for (known, same, mine, others, all, want) in [
            (true, true, 1, 0, 1, Whole),
            (true, true, 2, 0, 2, Whole),
            (true, true, 1, 1, 2, Share),
            // 같은 사람의 다른 위임의 몫이 남는다.
            (true, true, 1, 0, 2, Share),
            (true, false, 1, 1, 2, Keep),
            (true, false, 1, 0, 1, Keep),
            (false, false, 1, 1, 2, Share),
            (false, false, 1, 0, 1, Keep),
            (false, false, 1, 0, 2, Keep),
            (true, true, 0, 1, 1, Keep),
        ] {
            assert_eq!(
                verdict(known, same, mine, others, all),
                want,
                "{known} {same} {mine} {others} {all}"
            );
        }
    }

    #[test]
    fn every_statement_is_scoped_by_the_work() {
        for q in [
            WAITS_SQL,
            LOCK_WATCHES_SQL,
            SHARES_SQL,
            DROP_SHARES_SQL,
            FIRED_SQL,
        ] {
            assert_eq!(q.matches(theirs!()).count(), 1, "{q}");
        }
        for q in [WAITS_SQL, FIRED_SQL] {
            assert!(q.contains("coalesce(m.shadow_principal_id, $3::uuid) = $3::uuid"));
            assert!(q.contains("m.shadow_principal_id is not null"));
        }
        // 「아직 턴이 안 뜬」은 앞 깨움을 갈음하는 문장과 같은 뜻이다.
        for part in [
            "w.state in ('pending', 'delivered')",
            "w.inbox_id is null and (w.claimed_until is null or w.claimed_until <= now())",
            "l.cause_message_id = w.message_id and l.ended_at is null",
        ] {
            assert!(FIRED_SQL.contains(part), "{part}");
            assert!(
                super::super::pr_watch_status::SUPERSEDE_SQL.contains(part),
                "{part}"
            );
        }
    }

    #[test]
    fn the_event_carries_counts_and_ids() {
        let s = Scope {
            agent: "a",
            thread: "t",
            who: "w",
            delegation: Some("d"),
        };
        let c = Closed {
            waits: 1,
            watches: vec!["x".into()],
            wakes: 2,
        };
        let e = event(s, &c);
        assert_eq!((e.kind, e.value), (KIND, Some(4)));
        assert_eq!(e.ref_id.as_deref(), Some("d"));
        assert_eq!(
            e.detail.unwrap(),
            json!({ "waits": 1, "watches": ["x"], "wakes": 2 })
        );
    }
}
