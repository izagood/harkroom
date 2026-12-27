//! 턴에 싣는 위임장 도구 줄을 어느 위임장에서 찾나 — 임대에 적힌 권한용 일의 **뿌리**가 선 스레드의, 지금 살아 있는 위임장이다.
//! `main.rs` 가 기동 때 [`enable`] 로 켠다. 부르기 전에는 [`super::grant_reads`] 가 임대의 위임장을 그대로 본다.
//!
//! - 일에서 위임장까지는 머지 판정([`super::merge_work_judge`])과 같은 [`reach`] 를 쓴다. 일이 없거나, 모르거나, 멈췄거나, 위임장이
//!   끝났거나, 읽지 못하면 줄은 0개다 — 임대의 위임장으로 이어 보지 않는다.
//! - 예외 하나: 일이 없는 턴이라도 「이번 턴만」 카드의 답으로 깼으면 **그 카드의 요청에서 나온 줄 하나**는 싣는다([`ONCE_SQL`]). 일이
//!   있던 턴이 세운 카드(시킨 사람 아닌 사람이 답해 일이 이어지지 않은 때)는 **그 일이 지금도 닿을 때만**이다([`reach`]) — 멈췄거나 담당이
//!   아니거나 읽지 못하면 싣지 않는다. 일이 있는데 닫힌 턴에도 열지 않는다.
//! - 머지와 다른 점: 위임장의 채널과 턴의 채널이 같아야 한다([`super::grant_reads`] 가 줄을 읽을 때 본다). 다른 채널로 넘긴 일에는 싣지 않는다.
//! - 읽기만 한다. 줄은 턴을 띄우기 전에 한 번 실려 나가므로, 거둔 허락은 다음 턴부터 빠진다.
//! - 켜면 7일 도구 허가의 「시킨 사람」([`super::grant_key`], 스위치가 켜져 있을 때)도 그 일을 시킨 사람으로 읽는다.
//! - 켜면 채널 도구 허가(`tool.allow`)는 **사람에게서 이어진 턴**에만 싣는다([`starter`]): 임대에 권한용 일이 있거나, 임대에 적힌 시킨 사람
//!   ([`super::principal_shadow`])이 있을 때, 또는 원인 글이 사람이 그림 버튼을 누르거나 체크 목록을 다 채운 줄일 때([`presser`]).
//!   셋 다 아니거나 읽지 못하면 싣지 않는다. 누가 시켰는지는 가르지 않는다 — 그것은 [`super::grant_key`] 다.
//! - 누름 줄은 채널 도구 허가에만 쓴다. 임대의 일과 시킨 사람은 빈 채로 두므로 위임장 줄·머지·비밀, 그 턴이 넘긴 일과 예약에는 닿지 않는다.
//! - 정확한 명령 승인은 여기서 다루지 않는다(그 스레드 안에서만 통한다).
use super::auth_work_shadow::{
    BLANK_SQL, Closed, LEASE_SQL, SHADOW_PRIVILEGES, Seen, reach, recorded,
};
use super::wake_origin::AUTH_WORK_PRIVILEGES;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 임대 `$lease`(별칭)의 원인 글이 누름 줄(`meta.uiAction`·`meta.uiCheck`)이면 누른 사람(계정 id), 아니면 null. 서버가 만든 지워지지 않은
/// 시스템 줄이고, 그 그림을 그린 에이전트가 임대의 에이전트이고, 글쓴이와 글에 적힌 시킨 사람이 같은, 지금 살아 있는 사람 계정일 때만.
/// 임대의 `principal_account_id` 는 보지 않는다. 읽는 칸은 [`PRESSER_PRIVILEGES`].
macro_rules! presser {
    ($lease:literal) => {
        concat!(
            "(select ph.id from message pm join account ph on ph.id = pm.author_id \
               where pm.id = ",
            $lease,
            ".cause_message_id and pm.kind = 'system' and pm.deleted_at is null \
                 and coalesce(pm.meta->'uiAction', pm.meta->'uiCheck')->>'agentId' = ",
            $lease,
            ".agent_id::text and pm.principal_account_id = pm.author_id \
                 and ph.kind = 'human' and ph.deleted_at is null and ph.disabled_at is null)"
        )
    };
}
pub(crate) use presser;

/// [`presser`] 가 읽는 칸.
pub const PRESSER_PRIVILEGES: &[(&str, &str)] = &[
    ("message.id", "SELECT"),
    ("message.author_id", "SELECT"),
    ("message.kind", "SELECT"),
    ("message.deleted_at", "SELECT"),
    ("message.meta", "SELECT"),
    ("message.principal_account_id", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
];

/// 도구 줄 읽기 한 번 — `value` 는 실은 줄 수, `ref_id` 는 임대 id, `detail` 은 [`Judged::detail`]. 켜졌을 때만 적는다.
pub const KIND_TOOL_WORK: &str = "auth_work.tool_lines";

/// 채널 도구 허가 읽기 한 번 — `value` 는 싣지 않은 규칙 수, `detail.starter` 는 [`Starter::code`]. 켜졌을 때만 적는다.
pub const KIND_TOOL_GRANTS: &str = "auth_work.tool_grants";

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
    v.extend_from_slice(PRESSER_PRIVILEGES);
    v.extend(AUTH_WORK_PRIVILEGES.iter().filter(|(_, p)| *p == "SELECT"));
    v.extend([
        ("secret_turn_lease.operator_id", "SELECT"),
        ("secret_turn_lease.channel_id", "SELECT"),
        ("secret_turn_lease.shadow_principal_id", "SELECT"),
        ("secret_turn_lease.shadow_principal_branch", "SELECT"),
        ("mandate.id", "SELECT"),
        ("mandate.owner_account_id", "SELECT"),
        ("mandate.delegator_account_id", "SELECT"),
        ("mandate.ended_at", "SELECT"),
        ("mandate.automation_id", "SELECT"),
        ("secret_turn_lease.mandate_id", "SELECT"),
        ("permission_request", "SELECT"),
        ("mandate_line", "SELECT"),
        ("agent_config.account_id", "SELECT"),
    ]);
    v.sort_unstable();
    v.dedup();
    v
}

/// 이 턴의 살아 있는 임대 — 에이전트 `$1` · 원인 글 `$2` · 오퍼레이터 `$3` · 채널 `$4`. (에이전트, 원인 글)에 많아야 하나다(157).
const TURN_SQL: &str = "select l.id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.operator_id = $3::uuid and l.channel_id = $4::uuid \
        and l.ended_at is null and l.expires_at > now()";

/// 임대 `$1` 이 「이번 턴만」 카드의 답으로 깬 턴이면 그 줄 — (위임장, 줄). 원인 글이 이 에이전트가 이 채널에서 낸, 승인된 도구 요청의
/// 카드이고, 줄이 그 요청에서 나와 이 에이전트와 이 턴에만 걸렸고, 임대의 위임장에 있을 때만. 셋째 칸은 카드를 세운 턴의 일(`auth_work_card`) — 있으면 부르는 쪽이 [`reach`] 로 본다.
/// 기한, 위임장의 유효, 승인한 사람이 지금도 정할 수 있는지는 줄을 읽는 쪽([`super::grant_reads`])이 다른 줄과 똑같이 본다.
const ONCE_SQL: &str = "select l.mandate_id::text, l.id::text, c.auth_work_id::text from secret_turn_lease t \
       join permission_request r on r.card_message_id = t.cause_message_id and r.agent_id = t.agent_id \
        and r.channel_id = t.channel_id and r.kind = 'tool' and r.status = 'granted' \
       join mandate_line l on l.request_id = r.id and l.mandate_id = t.mandate_id and l.cap = 'tool' and l.revoked_at is null \
        and l.agent_ids = array[t.agent_id] and l.limits->>'turnCause' = t.cause_message_id::text and l.limits ? 'until' \
       left join auth_work_card c on c.message_id = t.cause_message_id \
      where t.id = $1::uuid and t.auth_work_id is null \
      limit 1";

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
    /// 있으면 그 위임장에서 이 줄 하나만 싣는다([`ONCE_SQL`]). 이때 [`Judged::closed`] 는 `no_work` 로 남는다.
    pub only: Option<String>,
    /// 「이번 턴만」 카드에 적힌 일이 닿지 않아 그 줄을 싣지 않은 까닭([`Closed::code`]).
    pub card: Option<&'static str>,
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
            "once": self.only.is_some(),
            "blank": self.seen.blank,
            "card": self.card,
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
        // 출처가 안 적힌 깨움이 섞였으면 예외도 없다.
        if recorded(&j.seen.origins) {
            let once: Option<(String, String, Option<String>)> = sqlx::query_as(ONCE_SQL)
                .bind(j.lease.as_deref())
                .fetch_optional(&mut *conn)
                .await?;
            if let Some((mandate, line, card_work)) = once {
                let closed = match card_work {
                    // 측정에는 이 턴의 일이 빈 채로 남긴다 — 카드의 일에서 읽은 사실은 섞지 않는다.
                    Some(w) => reach(&mut conn, &w, t.agent, &mut Seen::default())
                        .await?
                        .err(),
                    None => None,
                };
                match closed {
                    None => {
                        j.mandate = Some(mandate);
                        j.only = Some(line);
                    }
                    Some(c) => j.card = Some(c.code()),
                }
            }
        }
        // 까닭은 측정에만 쓴다 — 읽지 못해도 판정은 그대로다.
        j.seen.blank = sqlx::query_scalar(BLANK_SQL)
            .bind(j.lease.as_deref())
            .fetch_optional(&mut *conn)
            .await
            .unwrap_or_default();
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

/// 턴이 어디에서 이어졌나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    /// 임대에 권한용 일이 있다 — 일의 뿌리는 늘 사람이 직접 쓴 글이다.
    Work,
    /// 일은 비었지만 임대에 시킨 사람이 적혀 있다.
    Asker,
    /// 둘 다 비었지만 원인 글이 사람이 누른 줄이다([`presser`]) — 그 턴에만 통하고, 이어진 턴에는 남지 않는다.
    Press,
    /// 사람에게 닿지 않는다. 턴을 모르는 것도 여기다.
    Nobody,
    /// 읽지 못했다.
    Unread,
}

impl Starter {
    pub const fn code(self) -> &'static str {
        match self {
            Starter::Work => "work",
            Starter::Asker => "asker",
            Starter::Press => "press",
            Starter::Nobody => "nobody",
            Starter::Unread => "error",
        }
    }

    pub const fn is_person(self) -> bool {
        matches!(self, Starter::Work | Starter::Asker | Starter::Press)
    }
}

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 살아 있는 임대(오퍼레이터 `$3`, null 이면 보지 않음)에 일이 있나 · 시킨 사람이 적혀 있나 · 원인 글이
/// 누름 줄인가.
/// 시킨 사람은 계산한 칸만 읽는다 — 임대의 `principal_account_id` 는 스위치에 따라 뜻이 달라 쓰지 않는다.
const STARTER_SQL: &str = concat!(
    "select l.auth_work_id is not null, \
            l.shadow_principal_branch is not null and l.shadow_principal_id is not null, ",
    presser!("l"),
    " is not null \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and ($3::uuid is null or l.operator_id = $3::uuid) \
        and l.ended_at is null and l.expires_at > now() \
      order by l.created_at desc limit 1"
);

/// 이 턴이 어디에서 이어졌나. 꺼져 있으면 `None` — 부르는 쪽이 가르지 않는다.
pub async fn starter(agent: &str, cause: Option<&str>, operator: Option<&str>) -> Option<Starter> {
    let pool = POOL.get()?;
    let Some(cause) = cause else {
        return Some(Starter::Nobody);
    };
    let row: sqlx::Result<Option<(bool, bool, bool)>> = sqlx::query_as(STARTER_SQL)
        .bind(agent)
        .bind(cause)
        .bind(operator)
        .fetch_optional(pool)
        .await;
    Some(match row {
        Ok(Some((true, _, _))) => Starter::Work,
        Ok(Some((false, true, _))) => Starter::Asker,
        Ok(Some((false, false, true))) => Starter::Press,
        Ok(_) => Starter::Nobody,
        Err(e) => {
            eprintln!(
                "tool work: starter not read ({})",
                crate::db_trace::kind(&e)
            );
            Starter::Unread
        }
    })
}

/// [`starter`] 로 가른 결과를 적는다 — 기다리지 않는다. `withheld` 는 싣지 않은 규칙 수.
pub fn record_starter(s: Starter, agent: &str, channel: &str, withheld: usize) {
    super::measure::record(super::measure::Event {
        kind: KIND_TOOL_GRANTS,
        value: i64::try_from(withheld).ok(),
        detail: Some(json!({ "starter": s.code() })),
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: None,
        ref_id: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads() {
        assert!(privileges().iter().all(|(_, p)| *p == "SELECT"));
        for sql in [TURN_SQL, ONCE_SQL, STARTER_SQL] {
            assert!(sql.starts_with("select ") && !sql.contains("for update"));
        }
    }

    #[test]
    fn off_until_someone_enables_it() {
        assert!(!on());
    }
}
