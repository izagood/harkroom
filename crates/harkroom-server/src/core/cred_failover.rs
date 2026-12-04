//! 실행 자격 넘김 — 한도에 닿은 줄을 건너뛰고 **허용 목록의 다음 줄**로 그 턴을 돌린다.
//!
//! 스위치 [`SWITCH_ENV`](`shadow`·`on`, 없으면 꺼짐). 꺼져 있으면 자격 고르기는 `agent_exec_credential` 그대로다
//! (고른 줄 하나가 막히면 그 턴을 막는다).
//!
//! 넘기는 까닭은 둘뿐이다 — 「기다리면 풀리는」 한도:
//! - 구독 사용 한도([`Limit::Quota`]) — 그 줄에 살아 있는 한도 표지(`exec_credential_limit`)가 있다.
//! - 키 하루 상한([`Limit::KeyCap`]) — `key_budget` 이 그 키를 거절했다(같은 표지로 남는다).
//!
//! 넘기지 않는 것: 그 밖의 거절 전부. 허용 목록에 없음·하네스 안 맞음·지워진 줄·쓸 수 없는 줄은 **그 턴을 막는다**
//! (고장 난 자격은 소리 내 막혀야 사람이 고친다). 값 사슬의 거절(부여·채널·기기)도 넘기지 않는다 — 그것은 부르는 쪽이
//! 고른 줄 하나로 값 사슬에 들어가 그대로 답한다.
//! 하나만 예외다: 풀 줄이 **이 턴의 기기 것이 아닐 때**([`Denial::WrongOperator`])는 「이 기기엔 없는 줄」로 건너뛴다.
//! 값이 나가지 않으니 새는 것이 없고, 여러 기기에 배정된 에이전트의 목록에는 기기마다 풀 줄이 있다.
//!
//! 약속:
//! - 후보는 **허용 목록 안의 줄뿐**이다. 목록 밖 줄·로컬(`kind: none`)로 떨어지지 않는다.
//! - 한 턴에서 줄마다 **한 번씩만** 본다([`walk`] 는 앞에서 뒤로 한 번 지난다).
//! - **사람이 고정한 스레드는 넘기지 않는다**([`pin_follows_list`]) — 그 줄이 막히면 지금처럼 막히거나 기다린다.
//! - 쓸 줄이 하나도 남지 않으면([`Outcome::Exhausted`]) 부르는 쪽은 넘김이 없던 때의 답으로 돌아간다(한도 대기 길이 받는다).
//! - 판정 재료를 읽지 못하면 넘기지 않고 그 턴을 막는다(부르는 쪽이 오류를 그대로 올린다).
use super::agent_exec_credential::{Chosen, Denial, Row, judge};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_CRED_FAILOVER";

/// 한 번에 보는 후보 수 — 순서 바꾸기 길이 받는 줄 수와 같다.
pub const MAX_CANDIDATES: usize = super::exec_credential::ORDER_MAX;

/// 스위치의 두 단계.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 넘겼을 판정만 적는다 — 답은 그대로다.
    Shadow,
    /// 넘긴다.
    On,
}

/// 스위치 글자 → 단계(순수). `shadow`·`on` 만 켠다(대소문자·앞뒤 공백 무시).
pub fn parse_mode(raw: Option<&str>) -> Option<Mode> {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Some(Mode::Shadow),
        Some("on") => Some(Mode::On),
        _ => None,
    }
}

/// 한도의 갈래 — `exec_credential_limit.reason` 의 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// 구독 사용 한도.
    Quota,
    /// 키 하루 상한.
    KeyCap,
}

impl Limit {
    pub fn tag(self) -> &'static str {
        match self {
            Limit::Quota => "quota",
            Limit::KeyCap => "key_cap",
        }
    }

    /// 표의 글자 → 갈래. 모르는 글자는 `None` 이다 — 부르는 쪽은 그것을 「표지 없음」으로 읽지 않고 오류로 다룬다.
    pub fn from_tag(s: &str) -> Option<Self> {
        match s {
            "quota" => Some(Limit::Quota),
            "key_cap" => Some(Limit::KeyCap),
            _ => None,
        }
    }
}

/// 사람이 정한 고정이 아닌가 — 고정 줄이 없거나(`None`) 첫 턴이 저절로 적은 것(`turn`)일 때만 목록을 따른다.
/// 사람이 고른 줄(`human`)·에이전트가 부르며 고른 줄(`agent`)·모르는 값은 넘기지 않는다.
pub fn pin_follows_list(set_by_kind: Option<&str>) -> bool {
    matches!(set_by_kind, None | Some("turn"))
}

/// 후보 한 줄 — 허용 목록의 줄 하나와 그 줄의 살아 있는 한도 표지.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub row: Row,
    pub limit: Option<Limit>,
}

/// 건너뛴 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// 한도 표지가 살아 있다.
    Limited(Limit),
    /// 풀 줄이 이 턴의 기기 것이 아니다.
    OtherDevice,
}

/// 줄 하나의 판정(순수).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Use(Chosen),
    Skip(Skip),
    /// 그 줄은 고장이다 — 그 턴을 막는다(다음 줄로 가지 않는다).
    Block(Denial),
}

/// 후보 하나를 본다(순수). 고장을 한도보다 **먼저** 본다 — 한도 표지가 선 줄이라도 고장이면 막는다.
pub fn step(c: &Candidate, operator_id: &str, lease_channel: Option<&str>) -> Step {
    match judge(&c.row, operator_id, lease_channel) {
        Err(Denial::WrongOperator) if c.row.kind.as_deref() == Some("pool") => {
            Step::Skip(Skip::OtherDevice)
        }
        Err(d) => Step::Block(d),
        Ok(chosen) => match c.limit {
            Some(l) => Step::Skip(Skip::Limited(l)),
            None => match chosen {
                // 후보는 목록의 줄이다 — id 없는 로컬(「설정 안 함」)은 후보가 될 수 없다.
                Chosen::Local { id: None } => Step::Block(Denial::Unusable),
                c => Step::Use(c),
            },
        },
    }
}

/// 목록을 한 번 지난 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `index` 번째 후보를 쓴다. `skipped` 는 그 앞에서 건너뛴 줄(후보 자리, 까닭)이다 — 비어 있으면 넘김이 아니다.
    Use {
        index: usize,
        chosen: Chosen,
        skipped: Vec<(usize, Skip)>,
    },
    /// `index` 번째 후보가 고장이다 — 그 턴을 막는다.
    Block { index: usize, denial: Denial },
    /// 쓸 줄이 남지 않았다(다 한도이거나 다른 기기 것이다, 또는 후보가 없다).
    Exhausted { skipped: Vec<(usize, Skip)> },
}

impl Outcome {
    /// 넘김인가 — 한도 때문에 건너뛴 줄이 있고 뒤의 줄을 쓴다. 다른 기기의 풀 줄만 건너뛴 것은 넘김이 아니다.
    pub fn failed_over(&self) -> bool {
        match self {
            Outcome::Use { skipped, .. } => {
                skipped.iter().any(|(_, s)| matches!(s, Skip::Limited(_)))
            }
            _ => false,
        }
    }
}

/// 후보를 앞에서부터 **한 번씩** 본다(순수). [`MAX_CANDIDATES`] 를 넘는 줄은 보지 않는다.
pub fn walk(cands: &[Candidate], operator_id: &str, lease_channel: Option<&str>) -> Outcome {
    let mut skipped = Vec::new();
    for (index, c) in cands.iter().take(MAX_CANDIDATES).enumerate() {
        match step(c, operator_id, lease_channel) {
            Step::Use(chosen) => {
                return Outcome::Use {
                    index,
                    chosen,
                    skipped,
                };
            }
            Step::Skip(s) => skipped.push((index, s)),
            Step::Block(denial) => return Outcome::Block { index, denial },
        }
    }
    Outcome::Exhausted { skipped }
}

// ---------------------------------------------------------------------------------------------
// DB — 후보 읽기 · 고르기 · 키 상한 표지 · 그림자
// ---------------------------------------------------------------------------------------------

/// 넘김이 더 쓰는 권한(자격 고르기의 칸은 `AGENT_EXEC_CREDENTIAL_PRIVILEGES`). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const CRED_FAILOVER_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential_limit", "SELECT"),
    // 키 하루 상한에 닿은 줄의 표지는 서버가 적는다([`MARK_KEY_CAP_SQL`]).
    ("exec_credential_limit", "INSERT"),
    ("exec_credential_limit", "UPDATE"),
];

/// 측정 종류 — 그림자에서 「넘겼을 것」 한 줄.
pub const KIND_SHADOW: &str = "cred.failover_shadow";

/// 그 (에이전트 `$1`, 스레드 `$2` — 없으면 null)의 허용 목록 전부와 줄마다의 판정 재료·살아 있는 한도 표지.
/// 맨 앞은 **지금 고르기가 고를 줄**(고정 줄, 없으면 기본 줄 — `lead`)이고 그 뒤는 목록 순서다. 그래서 맨 앞 줄에 표지가
/// 없으면 넘김은 아무것도 바꾸지 않는다. `allowed` 의 풀 조건은 `RESOLVE_SQL` 과 같다.
pub const CANDIDATES_SQL: &str = "with a as ( \
         select coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code') as harness \
       ), pin as ( \
         select p.credential_id, p.set_by_kind from thread_agent_credential p \
          where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid \
       ), lead as ( \
         select coalesce((select credential_id from pin), \
                         (select d.credential_id from agent_exec_credential d \
                           where d.agent_id = $1::uuid and d.is_default and not exists (select 1 from pin) \
                           limit 1)) as id \
       ) \
       select c.id::text, c.kind, a.harness, \
              (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses)) as harness_ok, \
              (c.kind <> 'pool' or exists (select 1 from operator w \
                 where w.id = c.operator_id and w.owner_account_id = x.added_by)) as allowed, \
              c.operator_id::text, \
              coalesce((select o.revoked_at is null from operator o where o.id = c.operator_id), false) as operator_live, \
              c.pool_harness, c.pool_name, l.base_url, l.secret_id::text, \
              (select m.channel_id::text from message m where m.id = $2::uuid) as channel, \
              (select lm.reason from exec_credential_limit lm \
                where lm.credential_id = c.id and lm.until > now()) as limited, \
              ((c.id = (select id from lead)) is true) as lead, \
              exists (select 1 from pin) as pinned, \
              (select p.set_by_kind from pin p) as pin_kind \
         from agent_exec_credential x \
         join exec_credential c on c.id = x.credential_id \
        cross join a \
         left join exec_key_link l on l.id = c.key_link_id \
        where x.agent_id = $1::uuid \
        order by ((c.id = (select id from lead)) is true) desc, x.position, x.is_default desc, x.added_at, x.credential_id \
        limit 64";

/// 키 하루 상한 표지 — `$1` 자격 줄 · `$2` 풀리는 때(ms, 다음 KST 자정). 적은 때는 서버 시각이다.
/// 더 늦게 풀리는 표지가 이미 있으면 그 때와 까닭을 둔다.
pub const MARK_KEY_CAP_SQL: &str = "insert into exec_credential_limit as t (credential_id, reason, until, noted_at) \
       values ($1::uuid, 'key_cap', to_timestamp($2::bigint / 1000.0), now()) \
       on conflict (credential_id) do update \
         set reason = case when t.until > excluded.until then t.reason else excluded.reason end, \
             until = greatest(t.until, excluded.until), \
             noted_at = now()";

static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();

/// 넘김을 켠다(프로세스에 한 번) — `main.rs` 가 권한을 본 뒤 부른다.
pub fn enable(mode: Mode) {
    let _ = MODE.set(mode);
}

/// 켜진 단계. 안 켜졌으면 `None`.
pub fn mode() -> Option<Mode> {
    MODE.get().copied()
}

/// 환경에서 읽은 스위치(프로세스에 한 번).
pub fn mode_from_env() -> Option<Mode> {
    parse_mode(crate::env_once::get(&crate::env_once::CRED_FAILOVER))
}

/// 넘길 수 있는 물음의 후보(맨 앞이 지금 고를 줄). 넘김을 보지 않을 물음이면 `None`:
/// 목록이 비었거나 · 사람(또는 에이전트)이 고정한 스레드이거나 · 지금 고를 줄이 목록에 없다(지워진 고정 줄·기본 없음).
pub async fn plan(
    pool: &sqlx::PgPool,
    agent_id: &str,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Option<Vec<Candidate>>> {
    use sqlx::Row as _;
    let rows = sqlx::query(CANDIDATES_SQL)
        .bind(agent_id)
        .bind(thread_root_id)
        .fetch_all(pool)
        .await?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let lead: bool = first.try_get(13)?;
    let pinned: bool = first.try_get(14)?;
    let pin_kind: Option<String> = first.try_get(15)?;
    let follows = if pinned {
        pin_follows_list(Some(pin_kind.as_deref().unwrap_or("")))
    } else {
        pin_follows_list(None)
    };
    if !lead || !follows {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let limited: Option<String> = r.try_get(12)?;
        let limit = match limited.as_deref() {
            None => None,
            // 모르는 까닭은 「표지 없음」으로 읽지 않는다 — 읽기 실패로 올려 그 턴을 막는다.
            Some(t) => Some(Limit::from_tag(t).ok_or_else(|| {
                sqlx::Error::Protocol("exec_credential_limit.reason: unknown value".into())
            })?),
        };
        out.push(Candidate {
            row: Row {
                source: Some(super::agent_exec_credential::Source::Default),
                id: r.try_get(0)?,
                kind: r.try_get(1)?,
                harness: r.try_get(2)?,
                configured: true,
                harness_ok: r.try_get(3)?,
                allowed: r.try_get(4)?,
                operator_id: r.try_get(5)?,
                operator_live: r.try_get(6)?,
                pool_harness: r.try_get(7)?,
                pool_name: r.try_get(8)?,
                base_url: r.try_get(9)?,
                secret_id: r.try_get(10)?,
                channel: r.try_get(11)?,
            },
            limit,
        });
    }
    Ok(Some(out))
}

/// 넘긴 것 — 어느 줄(`from`)이 왜(`reason`) 막혀 어느 줄(`to`)을 쓰나. 줄 id 뿐이다(이름·주소 없음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    pub from: String,
    pub to: String,
    pub reason: Limit,
}

/// 고른 결과. `over` 가 있으면 넘겨서 고른 줄이다 — 부르는 쪽은 그 줄로 **스레드를 고정하지 않는다**.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub verdict: Result<Chosen, Denial>,
    pub over: Option<Over>,
}

/// 후보와 목록을 지난 결과 → 넘김 답(순수). 맨 앞 줄에 표지가 없거나 쓸 줄이 남지 않았으면 `None` — 지금 고르기로 답한다.
pub fn settle(cands: &[Candidate], outcome: Outcome) -> Option<Picked> {
    let lead = cands.first()?;
    let reason = lead.limit?;
    match outcome {
        Outcome::Use { chosen, .. } => {
            let over = match (lead.row.id.clone(), chosen.id()) {
                (Some(from), Some(to)) if from != to => Some(Over {
                    from,
                    to: to.to_owned(),
                    reason,
                }),
                _ => None,
            };
            Some(Picked {
                verdict: Ok(chosen),
                over,
            })
        }
        Outcome::Block { denial, .. } => Some(Picked {
            verdict: Err(denial),
            over: None,
        }),
        Outcome::Exhausted { .. } => None,
    }
}

/// 그림자 한 줄(순수) — 넘겼을 판정. `asked` 는 물은 길(`startup`·`turn`).
pub fn shadow_event(
    agent_id: &str,
    thread_root_id: Option<&str>,
    asked: &'static str,
    cands: &[Candidate],
    outcome: &Outcome,
) -> Option<super::measure::Event> {
    let lead = cands.first()?;
    let reason = lead.limit?;
    let (verdict, to, skipped) = match outcome {
        Outcome::Use {
            chosen, skipped, ..
        } => ("would_use", chosen.id(), skipped.len()),
        Outcome::Block { .. } => ("would_block", None, 0),
        Outcome::Exhausted { skipped } => ("exhausted", None, skipped.len()),
    };
    Some(super::measure::Event {
        kind: KIND_SHADOW,
        account_id: Some(agent_id.to_owned()),
        channel_id: lead.row.channel.clone(),
        thread_root_id: thread_root_id.map(str::to_owned),
        ref_id: lead.row.id.clone(),
        value: Some(i64::from(verdict == "would_use")),
        detail: Some(serde_json::json!({
            "asked": asked,
            "reason": reason.tag(),
            "verdict": verdict,
            "to": to,
            "skipped": skipped,
        })),
    })
}

/// 그 물음의 자격 줄을 고른다 — 자격 고르기(`agent_exec_credential::choose`)를 감싼다.
///
/// - 꺼짐: 그대로 부른다.
/// - `shadow`: 그대로 부르고, 넘겼을 판정을 기다리지 않고 따로 적는다(읽기 실패는 로그 한 줄로 삼킨다).
/// - `on`: 지금 고를 줄에 한도 표지가 살아 있으면 목록을 한 번 지나 다음 줄로 답한다(그 줄로 고정하지 않는다).
///   쓸 줄이 남지 않으면 그대로 부른 답이다. 후보를 읽지 못하면 오류로 올린다(넘기지 않고 막는다).
pub async fn choose(
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
    when: super::agent_exec_credential::PinWhen,
) -> sqlx::Result<Picked> {
    match mode() {
        Some(Mode::On) => {
            if let Some(cands) = plan(pool, agent_id, thread_root_id).await? {
                let outcome = walk(&cands, operator_id, lease_channel);
                if let Some(p) = settle(&cands, outcome) {
                    return Ok(p);
                }
            }
        }
        Some(Mode::Shadow) => shadow(
            pool,
            agent_id,
            operator_id,
            thread_root_id,
            lease_channel,
            None,
        ),
        None => {}
    }
    let verdict = super::agent_exec_credential::choose(
        pool,
        agent_id,
        operator_id,
        thread_root_id,
        lease_channel,
        when,
    )
    .await?;
    Ok(Picked {
        verdict,
        over: None,
    })
}

/// 그림자 판정을 따로 돌려 적는다 — 기다리지 않는다. `capped` 는 방금 키 상한으로 거절된 줄(표지를 적지 않고 선 것으로 친다).
pub fn shadow(
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
    capped: Option<&str>,
) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (pool, agent, op) = (pool.clone(), agent_id.to_owned(), operator_id.to_owned());
    let (root, channel, capped) = (
        thread_root_id.map(str::to_owned),
        lease_channel.map(str::to_owned),
        capped.map(str::to_owned),
    );
    let asked = if channel.is_some() { "turn" } else { "startup" };
    rt.spawn(async move {
        match plan(&pool, &agent, root.as_deref()).await {
            Ok(Some(mut cands)) => {
                if let (Some(id), Some(lead)) = (capped.as_deref(), cands.first_mut())
                    && lead.row.id.as_deref() == Some(id)
                    && lead.limit.is_none()
                {
                    lead.limit = Some(Limit::KeyCap);
                }
                let outcome = walk(&cands, &op, channel.as_deref());
                if let Some(e) = shadow_event(&agent, root.as_deref(), asked, &cands, &outcome) {
                    super::measure::record(e);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!(
                "front: credential failover shadow skipped ({})",
                err.as_database_error().map_or("io", |_| "db")
            ),
        }
    });
}

/// 키 하루 상한에 닿은 줄에 표지를 적는다(`on` 에서만 부른다) — 풀리는 때는 다음 KST 자정이다.
pub async fn mark_key_cap(
    pool: &sqlx::PgPool,
    credential_id: &str,
    now_ms: i64,
) -> sqlx::Result<()> {
    sqlx::query(MARK_KEY_CAP_SQL)
        .bind(credential_id)
        .bind(super::key_budget::next_reset_ms(now_ms))
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::agent_exec_credential::Source;
    use super::*;

    const OP: &str = "00000000-0000-4000-8000-0000000000aa";
    const OTHER_OP: &str = "00000000-0000-4000-8000-0000000000bb";
    const CH: &str = "00000000-0000-4000-8000-0000000000cc";

    fn base(id: &str, kind: &str) -> Row {
        Row {
            source: Some(Source::Default),
            id: Some(id.to_owned()),
            kind: Some(kind.to_owned()),
            harness: "claude-code".into(),
            configured: true,
            harness_ok: true,
            allowed: true,
            operator_id: None,
            operator_live: false,
            pool_harness: None,
            pool_name: None,
            base_url: None,
            secret_id: None,
            channel: Some(CH.into()),
        }
    }

    fn pool(id: &str, op: &str) -> Row {
        Row {
            operator_id: Some(op.into()),
            operator_live: true,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("work".into()),
            ..base(id, "pool")
        }
    }

    fn key(id: &str) -> Row {
        Row {
            base_url: Some("https://api.example.com".into()),
            secret_id: Some("00000000-0000-4000-8000-0000000000dd".into()),
            ..base(id, "key")
        }
    }

    fn cand(row: Row, limit: Option<Limit>) -> Candidate {
        Candidate { row, limit }
    }

    #[test]
    fn switch_knows_shadow_and_on_only() {
        assert_eq!(parse_mode(Some(" Shadow ")), Some(Mode::Shadow));
        assert_eq!(parse_mode(Some("ON")), Some(Mode::On));
        for off in [None, Some(""), Some("off"), Some("1"), Some("true")] {
            assert_eq!(parse_mode(off), None, "{off:?}");
        }
    }

    #[test]
    fn limit_tags_round_trip_and_unknown_is_none() {
        for l in [Limit::Quota, Limit::KeyCap] {
            assert_eq!(Limit::from_tag(l.tag()), Some(l));
        }
        assert_eq!(Limit::from_tag("auth"), None);
        assert_eq!(Limit::from_tag(""), None);
    }

    #[test]
    fn only_unpinned_or_turn_pinned_threads_follow_the_list() {
        assert!(pin_follows_list(None));
        assert!(pin_follows_list(Some("turn")));
        for k in ["human", "agent", "", "TURN"] {
            assert!(!pin_follows_list(Some(k)), "{k}");
        }
    }

    #[test]
    fn first_usable_row_wins_and_nothing_is_skipped() {
        let cands = [cand(pool("a", OP), None), cand(key("b"), None)];
        let out = walk(&cands, OP, Some(CH));
        assert!(
            matches!(&out, Outcome::Use { index: 0, chosen: Chosen::Pool { id, .. }, skipped } if id == "a" && skipped.is_empty())
        );
        assert!(!out.failed_over());
    }

    #[test]
    fn a_limited_row_is_skipped_for_the_next_row_in_the_list() {
        let cands = [
            cand(pool("a", OP), Some(Limit::Quota)),
            cand(key("b"), Some(Limit::KeyCap)),
            cand(key("c"), None),
        ];
        let out = walk(&cands, OP, Some(CH));
        match &out {
            Outcome::Use {
                index,
                chosen,
                skipped,
            } => {
                assert_eq!(*index, 2);
                assert_eq!(chosen.id(), Some("c"));
                assert_eq!(
                    skipped,
                    &vec![
                        (0, Skip::Limited(Limit::Quota)),
                        (1, Skip::Limited(Limit::KeyCap))
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(out.failed_over());
    }

    #[test]
    fn another_devices_pool_row_is_skipped_but_is_not_a_failover() {
        let cands = [cand(pool("a", OTHER_OP), None), cand(pool("b", OP), None)];
        let out = walk(&cands, OP, Some(CH));
        assert!(
            matches!(&out, Outcome::Use { index: 1, skipped, .. } if skipped == &vec![(0, Skip::OtherDevice)])
        );
        assert!(!out.failed_over());
    }

    #[test]
    fn a_broken_row_blocks_the_turn_instead_of_moving_on() {
        // 허용 목록에 없음 · 하네스 안 맞음 · 쓸 수 없는 줄 — 뒤에 쓸 줄이 있어도 넘기지 않는다.
        let not_allowed = Row {
            allowed: false,
            ..key("a")
        };
        let wrong_harness = Row {
            harness_ok: false,
            ..key("a")
        };
        let no_secret = Row {
            secret_id: None,
            ..key("a")
        };
        for (row, denial) in [
            (not_allowed, Denial::NotAllowed),
            (wrong_harness, Denial::HarnessMismatch),
            (no_secret, Denial::Unusable),
        ] {
            let cands = [cand(row, None), cand(key("b"), None)];
            assert_eq!(
                walk(&cands, OP, Some(CH)),
                Outcome::Block { index: 0, denial }
            );
        }
        // 한도 표지가 서 있어도 고장이 먼저다.
        let cands = [
            cand(
                Row {
                    allowed: false,
                    ..key("a")
                },
                Some(Limit::KeyCap),
            ),
            cand(key("b"), None),
        ];
        assert_eq!(
            walk(&cands, OP, Some(CH)),
            Outcome::Block {
                index: 0,
                denial: Denial::NotAllowed
            }
        );
        // 폐기된 기기의 풀 줄은 「다른 기기」로 건너뛴다(값이 나가지 않는다) — 판정이 같은 거절로 답한다.
        let revoked = Row {
            operator_live: false,
            ..pool("a", OP)
        };
        assert!(matches!(
            walk(&[cand(revoked, None), cand(key("b"), None)], OP, Some(CH)),
            Outcome::Use { index: 1, .. }
        ));
    }

    #[test]
    fn a_thread_outside_the_lease_channel_blocks_every_row() {
        let cands = [cand(key("a"), None)];
        assert_eq!(
            walk(&cands, OP, Some("00000000-0000-4000-8000-0000000000ee")),
            Outcome::Block {
                index: 0,
                denial: Denial::ThreadMismatch
            }
        );
    }

    #[test]
    fn nothing_left_is_exhausted_and_never_local() {
        let cands = [
            cand(pool("a", OP), Some(Limit::Quota)),
            cand(pool("b", OTHER_OP), None),
        ];
        assert_eq!(
            walk(&cands, OP, Some(CH)),
            Outcome::Exhausted {
                skipped: vec![(0, Skip::Limited(Limit::Quota)), (1, Skip::OtherDevice)]
            }
        );
        assert_eq!(
            walk(&[], OP, Some(CH)),
            Outcome::Exhausted { skipped: vec![] }
        );
    }

    #[test]
    fn settle_answers_only_when_the_lead_row_is_limited() {
        // 맨 앞 줄에 표지가 없으면 넘김은 답하지 않는다(지금 고르기 그대로).
        let cands = [cand(pool("a", OP), None), cand(key("b"), None)];
        assert_eq!(settle(&cands, walk(&cands, OP, Some(CH))), None);
        // 표지가 서 있으면 다음 줄 — 어디서 어디로 왜 넘겼는지 줄 id 로 남는다.
        let cands = [
            cand(pool("a", OP), Some(Limit::Quota)),
            cand(key("b"), None),
        ];
        let p = settle(&cands, walk(&cands, OP, Some(CH))).unwrap();
        assert_eq!(p.verdict.as_ref().ok().and_then(|c| c.id()), Some("b"));
        assert_eq!(
            p.over,
            Some(Over {
                from: "a".into(),
                to: "b".into(),
                reason: Limit::Quota
            })
        );
        // 쓸 줄이 남지 않으면 답하지 않는다(부르는 쪽이 지금 고르기로 돌아간다).
        let cands = [cand(pool("a", OP), Some(Limit::Quota))];
        assert_eq!(settle(&cands, walk(&cands, OP, Some(CH))), None);
        // 뒤 줄이 고장이면 막는다.
        let broken = Row {
            allowed: false,
            ..key("b")
        };
        let cands = [cand(pool("a", OP), Some(Limit::Quota)), cand(broken, None)];
        assert_eq!(
            settle(&cands, walk(&cands, OP, Some(CH))),
            Some(Picked {
                verdict: Err(Denial::NotAllowed),
                over: None
            })
        );
    }

    #[test]
    fn shadow_line_carries_ids_and_tags_only() {
        let cands = [cand(key("a"), Some(Limit::KeyCap)), cand(key("b"), None)];
        let out = walk(&cands, OP, None);
        let e = shadow_event("agent", Some("root"), "startup", &cands, &out).unwrap();
        assert_eq!(e.kind, KIND_SHADOW);
        assert_eq!(e.ref_id.as_deref(), Some("a"));
        assert_eq!(e.value, Some(1));
        let d = e.detail.unwrap();
        assert_eq!(d["reason"], "key_cap");
        assert_eq!(d["verdict"], "would_use");
        assert_eq!(d["to"], "b");
        assert_eq!(d.as_object().unwrap().len(), 5);
        // 맨 앞 줄에 표지가 없으면 줄을 적지 않는다.
        let cands = [cand(key("a"), None)];
        assert!(shadow_event("agent", None, "turn", &cands, &walk(&cands, OP, None)).is_none());
    }

    #[test]
    fn sql_orders_the_lead_row_first_and_reads_live_markers_only() {
        assert!(CANDIDATES_SQL.contains("lm.until > now()"));
        assert!(
            CANDIDATES_SQL
                .contains("order by ((c.id = (select id from lead)) is true) desc, x.position")
        );
        assert!(CANDIDATES_SQL.contains("w.owner_account_id = x.added_by"));
        assert!(MARK_KEY_CAP_SQL.contains("noted_at = now()"));
        assert!(!MARK_KEY_CAP_SQL.contains("$3"));
    }

    #[test]
    fn each_row_is_looked_at_once_and_the_list_is_capped() {
        let many: Vec<Candidate> = (0..MAX_CANDIDATES + 1)
            .map(|i| {
                let limit = (i < MAX_CANDIDATES).then_some(Limit::Quota);
                cand(key(&format!("k{i}")), limit)
            })
            .collect();
        // 상한 뒤의 줄은 쓸 수 있어도 보지 않는다.
        match walk(&many, OP, Some(CH)) {
            Outcome::Exhausted { skipped } => assert_eq!(skipped.len(), MAX_CANDIDATES),
            other => panic!("{other:?}"),
        }
    }
}
