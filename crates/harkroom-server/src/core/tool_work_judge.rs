//! 턴에 싣는 위임장 도구 줄을 어느 위임장에서 찾나 — 임대에 적힌 권한용 일의 **뿌리**가 선 스레드의, 지금 살아 있는 위임장이다.
//! **아직 켜는 곳이 없다**: [`enable`] 을 부르기 전에는 [`super::grant_reads`] 가 임대의 위임장을 그대로 본다.
//!
//! - 일에서 위임장까지는 머지 판정([`super::merge_work_judge`])과 같은 [`reach`] 를 쓴다. 일이 없거나, 모르거나, 멈췄거나, 위임장이
//!   끝났거나, 읽지 못하면 줄은 0개다 — 임대의 위임장으로 이어 보지 않는다.
//! - 머지와 다른 점: 위임장의 채널과 턴의 채널이 같아야 한다([`super::grant_reads`] 가 줄을 읽을 때 본다). 다른 채널로 넘긴 일에는 싣지 않는다.
//! - 읽기만 한다. 줄은 턴을 띄우기 전에 한 번 실려 나가므로, 거둔 허락은 다음 턴부터 빠진다.
//! - 켜면 7일 도구 허가의 「시킨 사람」([`super::grant_key`], 스위치가 켜져 있을 때)도 그 일을 시킨 사람으로 읽는다.
//! - 일과 무관한 허가(7일 채널 허가·정확한 명령 승인)는 여기서 다루지 않는다.
use super::auth_work_shadow::{Closed, LEASE_SQL, SHADOW_PRIVILEGES, Seen, reach, recorded};
use super::wake_origin::AUTH_WORK_PRIVILEGES;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 도구 줄 읽기 한 번 — `value` 는 실은 줄 수, `ref_id` 는 임대 id, `detail` 은 [`Judged::detail`]. 켜졌을 때만 적는다.
pub const KIND_TOOL_WORK: &str = "auth_work.tool_lines";

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 도구 줄을 일로 찾기 시작한다(프로세스에 한 번, 끄는 길은 없다). `pool` 에는 [`privileges`] 가 있어야 한다 — 없으면 줄이 0개다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

pub fn on() -> bool {
    POOL.get().is_some()
}

/// 판정이 읽는 권한 — 전부 SELECT 다. 줄 자체는 도구 허가를 읽는 풀이 지금처럼 읽는다.
pub fn privileges() -> Vec<(&'static str, &'static str)> {
    let mut v = SHADOW_PRIVILEGES.to_vec();
    v.extend(AUTH_WORK_PRIVILEGES.iter().filter(|(_, p)| *p == "SELECT"));
    v.extend([
        ("secret_turn_lease.operator_id", "SELECT"),
        ("secret_turn_lease.channel_id", "SELECT"),
        ("mandate.id", "SELECT"),
        ("mandate.owner_account_id", "SELECT"),
        ("mandate.delegator_account_id", "SELECT"),
        ("mandate.ended_at", "SELECT"),
        ("mandate.automation_id", "SELECT"),
    ]);
    v.sort_unstable();
    v.dedup();
    v
}

/// 이 턴의 살아 있는 임대 — 에이전트 `$1` · 원인 글 `$2` · 오퍼레이터 `$3` · 채널 `$4`. (에이전트, 원인 글)에 많아야 하나다(157).
const TURN_SQL: &str = "select l.id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.operator_id = $3::uuid and l.channel_id = $4::uuid \
        and l.ended_at is null and l.expires_at > now()";

/// 읽는 턴.
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    pub agent: &'a str,
    pub operator: &'a str,
    pub channel: &'a str,
    pub cause: &'a str,
}

/// 판정 하나.
#[derive(Debug, Default)]
pub struct Judged {
    /// 줄을 찾을 위임장. 비었으면 [`Judged::closed`] 가 까닭이다.
    pub mandate: Option<String>,
    /// 닫은 까닭([`Closed::code`]). 읽지 못했으면 `error`.
    pub closed: Option<&'static str>,
    pub lease: Option<String>,
    pub seen: Seen,
}

impl Judged {
    /// 측정 줄의 `detail` — id 와 갈래만. 규칙은 싣지 않는다.
    pub fn detail(&self) -> Value {
        json!({
            "closed": self.closed,
            "work": self.seen.work,
            "root": self.seen.root,
            "origins": self.seen.origins,
            "otherThread": self.seen.other_thread,
            "mandate": self.mandate,
        })
    }

    /// 읽은 뒤 한 번 적는다 — 기다리지 않는다. `lines` 는 실은 줄 수.
    pub fn record(self, t: Turn<'_>, lines: usize) {
        super::measure::record(super::measure::Event {
            kind: KIND_TOOL_WORK,
            value: i64::try_from(lines).ok(),
            detail: Some(self.detail()),
            account_id: Some(t.agent.to_owned()),
            channel_id: Some(t.channel.to_owned()),
            thread_root_id: None,
            ref_id: self.lease,
        });
    }
}

/// 이 턴이 도구 줄을 찾을 위임장. 꺼져 있으면 `None` — 부르는 쪽이 임대의 위임장을 본다. 실패도 닫힌 판정으로 돌려준다.
pub async fn judge(t: Turn<'_>) -> Option<Judged> {
    let pool = POOL.get()?;
    let mut j = Judged::default();
    match decide(pool, t, &mut j).await {
        Ok(Ok(m)) => j.mandate = Some(m),
        Ok(Err(c)) => j.closed = Some(c.code()),
        Err(e) => {
            eprintln!("tool work: not judged ({})", crate::db_trace::kind(&e));
            j.closed = Some("error");
        }
    }
    Some(j)
}

async fn decide(
    pool: &PgPool,
    t: Turn<'_>,
    j: &mut Judged,
) -> sqlx::Result<Result<String, Closed>> {
    let mut conn = pool.acquire().await?;
    j.lease = sqlx::query_scalar(TURN_SQL)
        .bind(t.agent)
        .bind(t.cause)
        .bind(t.operator)
        .bind(t.channel)
        .fetch_optional(&mut *conn)
        .await?;
    type Row = (Option<String>, Option<String>, Option<bool>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(LEASE_SQL)
        .bind(j.lease.as_deref())
        .bind(t.agent)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((work, origins, _, _)) = row else {
        return Ok(Err(Closed::NoWork));
    };
    j.seen.origins = origins;
    let Some(work) = work else {
        return Ok(Err(Closed::NoWork));
    };
    j.seen.work = Some(work.clone());
    if !recorded(&j.seen.origins) {
        return Ok(Err(Closed::Unrecorded));
    }
    Ok(match reach(&mut conn, &work, t.agent, &mut j.seen).await? {
        Ok(r) => r.mandate.ok_or(Closed::NoMandate),
        Err(c) => Err(c),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads() {
        assert!(privileges().iter().all(|(_, p)| *p == "SELECT"));
        assert!(TURN_SQL.starts_with("select ") && !TURN_SQL.contains("for update"));
    }

    #[test]
    fn off_until_someone_enables_it() {
        assert!(!on());
    }
}
