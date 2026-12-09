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
        Err(Denial::WrongOperator) if matches!(c.row.kind.as_deref(), Some("pool" | "local")) => {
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

/// 그 (에이전트 `$1`, 스레드 `$2` — 없으면 null, 이 턴의 기기 `$3`)의 허용 목록 전부와 줄마다의 판정 재료·살아 있는 한도 표지.
/// 표지는 L1([`super::exec_line_status::limit_hits`])로 본다 — 기기 없는 로컬 줄은 `$3` 기기 표지만 걸린다(H12-A).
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
              (c.kind not in ('pool', 'local') or (c.kind = 'local' and c.operator_id is null) \
                 or exists (select 1 from operator w \
                 where w.id = c.operator_id and w.owner_account_id = x.added_by)) as allowed, \
              c.operator_id::text, \
              coalesce((select o.revoked_at is null from operator o where o.id = c.operator_id), false) as operator_live, \
              c.pool_harness, c.pool_name, l.base_url, l.secret_id::text, \
              (select m.channel_id::text from message m where m.id = $2::uuid) as channel, \
              (select lm.reason from exec_credential_limit lm \
                where lm.credential_id = c.id and lm.until > now() \
                  and (lm.operator_id is null or lm.operator_id = coalesce(c.operator_id, $3::uuid) \
                       or (c.kind = 'key')) \
                order by lm.until desc limit 1) as limited, \
              ((c.id = (select id from lead)) is true) as lead, \
              exists (select 1 from pin) as pinned, \
              (select p.set_by_kind from pin p) as pin_kind, \
              l.model as key_model, l.env::text as key_env \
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
       on conflict (credential_id, operator_id) do update \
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
    operator_id: &str,
) -> sqlx::Result<Option<Vec<Candidate>>> {
    let mut c = pool.acquire().await?;
    plan_on(&mut c, agent_id, thread_root_id, operator_id).await
}

/// [`plan`] 을 주어진 연결(트랜잭션)에서.
pub async fn plan_on(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: Option<&str>,
    operator_id: &str,
) -> sqlx::Result<Option<Vec<Candidate>>> {
    use sqlx::Row as _;
    let rows = sqlx::query(CANDIDATES_SQL)
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(operator_id)
        .fetch_all(&mut *conn)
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
                key_model: r.try_get("key_model")?,
                key_env: r.try_get("key_env")?,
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
    let mut c = pool.acquire().await?;
    choose_on(
        &mut c,
        pool,
        agent_id,
        operator_id,
        thread_root_id,
        lease_channel,
        when,
    )
    .await
}

/// [`choose`] 를 주어진 연결(트랜잭션)에서 — 임대 발급 tx 가 부른다(X3a). `pool` 은 그림자 줄을 따로 적을 때만 쓴다.
pub async fn choose_on(
    conn: &mut sqlx::PgConnection,
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
    when: super::agent_exec_credential::PinWhen,
) -> sqlx::Result<Picked> {
    match mode() {
        Some(Mode::On) => {
            if let Some(cands) = plan_on(conn, agent_id, thread_root_id, operator_id).await? {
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
    let verdict = super::agent_exec_credential::choose_on(
        conn,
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
        match plan(&pool, &agent, root.as_deref(), &op).await {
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

// ---------------------------------------------------------------------------------------------
// 구독 한도 알림 — 오퍼레이터가 「이 턴이 쓴 풀 줄이 한도에 닿았다」고 알린다(`POST /agent/exec-combo/credential/limit`)
// ---------------------------------------------------------------------------------------------

/// 한도 알림이 더 쓰는 권한 — 임대에 적힌 자격 줄(`secret_turn_lease.credential_id`, 마이그레이션 217)을 읽는다.
/// 그 칸은 표시용이라 운영 GRANT 가 없을 수 있다 — 없으면 넘김은 그대로 켜지고 알림만 적지 않는다(`marked: false`).
/// 표지 적기는 [`CRED_FAILOVER_PRIVILEGES`] 의 INSERT·UPDATE 다. DELETE 는 쓰지 않는다.
pub const LIMIT_REPORT_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
    ("secret_turn_lease.credential_id", "SELECT"),
    ("exec_credential", "SELECT"),
];

/// 측정 종류 — 그림자에서 「적었을 구독 한도 표지」 한 줄.
pub const KIND_LIMIT_SHADOW: &str = "cred.limit_report_shadow";

/// 알림이 세울 수 있는 표지의 가장 긴 길이 — 표의 검사(`until <= noted_at + 25h`)보다 짧다.
pub const QUOTA_MAX_MS: i64 = 24 * 60 * 60 * 1000;

/// 알린 「풀리는 때」 → 적을 때(순수). 지금이거나 지난 때는 `None`(부르는 쪽이 400), 24시간 뒤보다 늦으면 24시간 뒤로 자른다.
pub fn quota_until(now_ms: i64, until_ms: i64) -> Option<i64> {
    (until_ms > now_ms).then(|| until_ms.min(now_ms.saturating_add(QUOTA_MAX_MS)))
}

/// 그 임대(`$1`)가 **실제로 받은** 자격 줄 — 풀 줄이고 그 임대의 기기 것일 때만. 줄 id 는 서버가 임대에서 읽는다
/// (부르는 쪽은 줄을 고르지 못한다). 키·로컬 줄, 자격이 안 적힌 임대는 줄이 없다.
const LEASE_POOL_ROW: &str = "from secret_turn_lease l          join exec_credential c on c.id = l.credential_id         where l.id = $1::uuid and c.kind = 'pool' and c.operator_id = l.operator_id";

/// H12-A — 그 임대(`$1`)가 실제로 받은 **로컬** 줄: 기기 없는 로컬(옛 로컬, 여러 기기·에이전트가 같이 쓰는 줄 하나)이거나
/// 그 임대 기기의 기기 로그인 줄일 때만. 표지는 늘 **임대의 기기**(`l.operator_id`)로 적는다 — 공유 줄이라도 다른 기기의 로컬은
/// 막지 않는다(L1 [`super::exec_line_status::limit_hits`]). 풀·키 줄, 자격이 안 적힌 임대는 줄이 없다.
const LEASE_LOCAL_ROW: &str = "from secret_turn_lease l          join exec_credential c on c.id = l.credential_id         where l.id = $1::uuid and c.kind = 'local' and l.operator_id is not null           and (c.operator_id is null or c.operator_id = l.operator_id)";

/// 표지 쓰기의 공통 끝 — 더 늦게 풀리는 표지가 이미 있으면 그 때와 까닭을 둔다.
const MARK_QUOTA_UPSERT: &str = "on conflict (credential_id, operator_id) do update            set reason = case when t.until > excluded.until then t.reason else excluded.reason end,                until = greatest(t.until, excluded.until),                noted_at = now()";

/// 구독 한도 표지 — `$1` 임대 · `$2` 풀리는 때(ms) · `$3` 러너가 그 턴에 실제로 쓴 풀 이름. 이름은 **대조만** 한다 —
/// 임대에 적힌 줄의 풀 이름과 다르면(기동 답과 임대 발급 사이에 표지가 바뀌어 줄이 어긋났다) 적지 않는다. 이름으로 줄을 고르지 않는다.
/// 적은 때는 서버 시각이고, 풀리는 때는 DB 시각으로 다시 본다
/// (지난 때면 적지 않고, 24시간 뒤보다 늦으면 자른다). 더 늦게 풀리는 표지가 이미 있으면 그 때와 까닭을 둔다([`MARK_KEY_CAP_SQL`] 과 같다).
pub fn mark_quota_sql() -> String {
    format!(
        "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at)          select c.id, l.operator_id, 'quota', least(to_timestamp($2::bigint / 1000.0), now() + interval '24 hours'), now()            {LEASE_POOL_ROW} and c.pool_name = $3 and to_timestamp($2::bigint / 1000.0) > now()          {MARK_QUOTA_UPSERT}"
    )
}

/// 그림자가 읽는 줄 — 표지를 적었을 풀 줄의 id(`$1` 임대 · `$2` 러너가 쓴 풀 이름 — 대조만).
pub fn quota_row_sql() -> String {
    format!("select c.id::text {LEASE_POOL_ROW} and c.pool_name = $2")
}

/// H12-A — 로컬 줄의 구독 한도 표지(`$1` 임대 · `$2` 풀리는 때 ms). 러너가 서버 풀 없이(기기 로그인으로) 돈 턴의 알림이다.
/// (줄, 임대 기기)에 적는다 — 풀리는 때 다루기는 [`mark_quota_sql`] 과 같다.
pub fn mark_local_quota_sql() -> String {
    format!(
        "insert into exec_credential_limit as t (credential_id, operator_id, reason, until, noted_at)          select c.id, l.operator_id, 'quota', least(to_timestamp($2::bigint / 1000.0), now() + interval '24 hours'), now()            {LEASE_LOCAL_ROW} and to_timestamp($2::bigint / 1000.0) > now()          {MARK_QUOTA_UPSERT}"
    )
}

/// 그림자가 읽는 로컬 줄(`$1` 임대).
pub fn local_quota_row_sql() -> String {
    format!("select c.id::text {LEASE_LOCAL_ROW}")
}

/// 알림이 가리키는 줄 갈래 — 러너가 그 턴에 무엇으로 돌았나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RanOn<'a> {
    /// 서버가 고른 계정 풀(이름은 임대 줄의 풀 이름과 **대조만** 한다).
    Pool(&'a str),
    /// 서버 풀 없이 기기 로그인으로(H12-A) — 임대 줄이 로컬일 때만 적는다.
    Local,
}

static LIMIT_REPORT: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 한도 알림을 켠다(프로세스에 한 번) — `main.rs` 가 [`LIMIT_REPORT_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_limit_report() {
    let _ = LIMIT_REPORT.set(());
}

pub fn limit_report_enabled() -> bool {
    LIMIT_REPORT.get().is_some()
}

/// 알림을 낸 임대 — 부르는 쪽이 이미 확인한 것(이 에이전트·오퍼레이터의 살아 있는 임대).
pub struct ReportLease<'a> {
    pub id: &'a str,
    pub agent_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
}

/// 그림자 한 줄(순수) — 적었을 표지. 줄 id 와 까닭·남은 길이뿐이다.
pub fn limit_shadow_event(
    lease: &ReportLease<'_>,
    credential_id: &str,
    now_ms: i64,
    until_ms: i64,
) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_LIMIT_SHADOW,
        account_id: Some(lease.agent_id.to_owned()),
        channel_id: Some(lease.channel_id.to_owned()),
        thread_root_id: Some(lease.thread_root_id.to_owned()),
        ref_id: Some(credential_id.to_owned()),
        value: Some(1),
        detail: Some(serde_json::json!({
            "reason": Limit::Quota.tag(),
            "verdict": "would_mark",
            "forMs": until_ms.saturating_sub(now_ms),
        })),
    }
}

/// 구독 한도 알림을 받는다 — 그 임대가 받은 풀(또는 로컬, H12-A) 줄에 표지를 적었으면 `true`.
///
/// - 꺼짐(또는 알림 권한 없음): 아무것도 하지 않는다.
/// - `shadow`: 적었을 줄이 있으면 측정 한 줄만 남긴다.
/// - `on`: 표지를 적는다. [`RanOn::Pool`] 이면 임대에 자격이 안 적혔거나 그 줄이 풀이 아니거나, 그 줄의 풀 이름이
///   (러너가 그 턴에 실제로 쓴 풀)과 다르면 적지 않는다. [`RanOn::Local`] 이면 그 줄이 로컬(기기 없는 로컬 또는 그 임대
///   기기의 로그인 줄)일 때만 (줄, 임대 기기)에 적는다.
///
/// `until_ms` 는 [`quota_until`] 을 지난 값이어야 한다.
pub async fn report_quota(
    pool: &sqlx::PgPool,
    lease: &ReportLease<'_>,
    ran_on: RanOn<'_>,
    now_ms: i64,
    until_ms: i64,
) -> sqlx::Result<bool> {
    if !limit_report_enabled() {
        return Ok(false);
    }
    match mode() {
        Some(Mode::On) => {
            let done = match ran_on {
                RanOn::Pool(name) => {
                    sqlx::query(sqlx::AssertSqlSafe(mark_quota_sql()))
                        .bind(lease.id)
                        .bind(until_ms)
                        .bind(name)
                        .execute(pool)
                        .await?
                }
                RanOn::Local => {
                    sqlx::query(sqlx::AssertSqlSafe(mark_local_quota_sql()))
                        .bind(lease.id)
                        .bind(until_ms)
                        .execute(pool)
                        .await?
                }
            };
            Ok(done.rows_affected() > 0)
        }
        Some(Mode::Shadow) => {
            let row: Option<String> = match ran_on {
                RanOn::Pool(name) => {
                    sqlx::query_scalar(sqlx::AssertSqlSafe(quota_row_sql()))
                        .bind(lease.id)
                        .bind(name)
                        .fetch_optional(pool)
                        .await?
                }
                RanOn::Local => {
                    sqlx::query_scalar(sqlx::AssertSqlSafe(local_quota_row_sql()))
                        .bind(lease.id)
                        .fetch_optional(pool)
                        .await?
                }
            };
            if let Some(id) = row {
                super::measure::record(limit_shadow_event(lease, &id, now_ms, until_ms));
            }
            Ok(false)
        }
        None => Ok(false),
    }
}

// ---------------------------------------------------------------------------------------------
// 스레드 시스템 줄 — 넘긴 턴마다 한 줄(보안 조건 C4)
// ---------------------------------------------------------------------------------------------

/// 줄의 기계 종류(`meta.credFailover.kind`).
pub const LINE_KIND: &str = "cred.failover";

/// 줄에 싣는 자격 이름의 길이 상한(UTF-16 단위).
const LABEL_MAX: usize = 60;

/// 줄이 더 쓰는 권한 — 글 경로의 칸은 글 경로가 본다. 여기는 이름을 읽는 칸뿐이다.
pub const LINE_PRIVILEGES: &[(&str, &str)] =
    &[("exec_credential", "SELECT"), ("account", "SELECT")];

/// 두 줄(`$1`·`$2`)의 이름과 종류 — 스레드 자격 줄(`thread_credential::change_line`)이 이미 스레드에 적는 이름이다.
/// 주소·비밀 id·풀 계정 이름·기기 이름은 읽지 않는다.
pub const LABELS_SQL: &str = "select c.id::text, c.name, c.kind from exec_credential c \
      where c.id in ($1::uuid, $2::uuid)";

pub const HANDLE_SQL: &str = "select handle from account where id = $1::uuid";

static LINE_POST: std::sync::OnceLock<super::msg_post::PostState> = std::sync::OnceLock::new();

/// 넘김 줄을 켠다(프로세스에 한 번) — `main.rs` 가 글 경로와 권한을 본 뒤 부른다.
pub fn enable_line(post: super::msg_post::PostState) {
    let _ = LINE_POST.set(post);
}

/// 넘김 줄을 올릴 글 경로(P2 — 단계·선호 줄 [`super::cred_route`] 도 같은 길로 올린다).
pub fn line_post() -> Option<&'static super::msg_post::PostState> {
    LINE_POST.get()
}

/// 넘김 줄이 켜졌는가.
pub fn line_enabled() -> bool {
    LINE_POST.get().is_some()
}

/// 넘김 줄 멱등 열쇠의 머리 — 서버만 쓴다. 글 쓰기 HTTP 길은 이 머리로 시작하는 열쇠를 거절한다(`msg_post`).
pub const LINE_KEY_PREFIX: &str = "cred-failover:";

/// 멱등 열쇠 — 같은 턴(임대)의 같은 넘김(`from` → `to`)은 한 줄이다. 턴 답을 여러 번 물어도 줄은 하나다.
pub fn line_key(lease_id: &str, over: &Over) -> String {
    format!("{LINE_KEY_PREFIX}{lease_id}:{}:{}", over.from, over.to)
}

/// 사람이 붙인 이름을 줄에 실을 꼴로 — 줄바꿈을 걷고 `@` 를 무력화하고 자른다. 잘렸으면 끝이 `…` 다(상한 안에서).
pub fn plain_label(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let one = one.trim();
    if one.encode_utf16().count() <= LABEL_MAX {
        return one.to_owned();
    }
    let mut cut = super::api_results::js_slice(one, LABEL_MAX - 1);
    cut.push('…');
    cut
}

/// 줄에 보이는 자격 한 줄 — 이름과 종류(`pool`·`key`·`none`)뿐이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub kind: String,
}

/// 넘김 줄의 본문과 meta(순수). 본문은 옛 앱·알림이 읽는 한국어 문장이고, 새 앱은 `meta.i18n` 으로 제 언어로 적는다.
/// 싣는 것: 까닭 · 두 줄의 이름과 종류 · 에이전트 계정 id. 자격 줄 id·비밀·주소·기기는 싣지 않는다.
pub fn failover_line(
    agent: &str,
    handle: &str,
    reason: Limit,
    from: &Label,
    to: &Label,
) -> (String, serde_json::Map<String, serde_json::Value>) {
    use serde_json::json;
    let (from_name, to_name) = (plain_label(&from.name), plain_label(&to.name));
    let (key, why) = match reason {
        Limit::Quota => ("system.credFailover.quota", "사용 한도 도달"),
        Limit::KeyCap => ("system.credFailover.keyCap", "키 예산 상한 도달"),
    };
    let mut meta = serde_json::Map::new();
    meta.insert("accountId".into(), json!(agent));
    meta.insert(
        "credFailover".into(),
        json!({
            "kind": LINE_KIND,
            "reason": reason.tag(),
            "agentId": agent,
            "from": { "name": from_name, "kind": from.kind },
            "to": { "name": to_name, "kind": to.kind },
        }),
    );
    meta.insert(
        "i18n".into(),
        json!({ "key": key, "args": { "agentId": agent, "from": from_name, "to": to_name } }),
    );
    let body = format!(
        "↪ {}: 「{from_name}」 {why} → 이 턴은 「{to_name}」(으)로 실행",
        plain_label(handle)
    );
    (body, meta)
}

/// 넘긴 턴의 스레드에 시스템 줄 하나를 남긴다(스위치 `on`, 그 턴이 그 줄을 실제로 받은 뒤에 부른다).
/// 같은 (임대, `from` → `to`)는 한 줄이다([`line_key`]). **실패해도 턴의 답을 바꾸지 않는다** — 흔적만 남긴다.
pub async fn announce(agent_id: &str, lease_id: &str, channel: &str, root: &str, over: &Over) {
    let Some(post) = LINE_POST.get() else {
        eprintln!("front: credential failover line off — turn failed over without a thread line");
        return;
    };
    match announce_on(post, agent_id, lease_id, channel, root, over).await {
        Ok(true) => {}
        Ok(false) => eprintln!("front: credential failover line not posted"),
        Err(e) => eprintln!(
            "front: credential failover line failed ({})",
            e.as_database_error().map_or("io", |_| "db")
        ),
    }
}

/// [`announce`] 의 몸 — 줄이 섰으면(지금 올렸거나 이미 있으면) `true`.
pub async fn announce_on(
    post: &super::msg_post::PostState,
    agent_id: &str,
    lease_id: &str,
    channel: &str,
    root: &str,
    over: &Over,
) -> sqlx::Result<bool> {
    use super::msg_post::{Origin, Outcome, PostBody, channel_is_dm, post_in_tx};
    let rows: Vec<(String, String, String)> = sqlx::query_as(LABELS_SQL)
        .bind(&over.from)
        .bind(&over.to)
        .fetch_all(&post.write)
        .await?;
    let label = |id: &str| {
        rows.iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, name, kind)| Label {
                name: name.clone(),
                kind: kind.clone(),
            })
    };
    // 그 사이 줄이 지워졌으면 이름을 지어내지 않는다 — 줄 없이 흔적만 남긴다.
    let (Some(from), Some(to)) = (label(&over.from), label(&over.to)) else {
        return Ok(false);
    };
    let handle: Option<String> = sqlx::query_scalar(HANDLE_SQL)
        .bind(agent_id)
        .fetch_optional(&post.write)
        .await?;
    let (body, meta) = failover_line(
        agent_id,
        handle.as_deref().unwrap_or(""),
        over.reason,
        &from,
        &to,
    );
    let audience = super::audience::audience_for(&post.write, channel)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&post.write, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let key = line_key(lease_id, over);
    let out = post_in_tx(
        post,
        channel,
        agent_id,
        true,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    Ok(matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)))
}

// ---------------------------------------------------------------------------------------------
// X3a — 임대 발급 때 자격을 한 번 골라 같은 tx 에서 임대에 적는다(D10). 턴 답·한도 알림은 그 값을 읽기만 한다.
// ---------------------------------------------------------------------------------------------

/// 발급 때 고르기가 더 쓰는 권한 — 임대의 자격 칸을 읽고 적는다(마이그레이션 217). 고르기 자체의 권한은
/// [`super::agent_exec_credential::AGENT_EXEC_CREDENTIAL_PRIVILEGES`] 가 이미 본다.
pub const LEASE_PICK_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.credential_id", "SELECT"),
    ("secret_turn_lease.credential_id", "UPDATE"),
];

static LEASE_PICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 발급 때 고르기를 켠다(프로세스에 한 번) — `main.rs` 가 자격 고르기를 켜고 [`LEASE_PICK_PRIVILEGES`] 를 본 뒤 부른다.
/// 넘김 스위치와 따로다(꺼짐·그림자에서도 발급 때 고른다 — 넘김만 안 할 뿐).
pub fn enable_lease_pick() {
    LEASE_PICK.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 발급 때 고르기가 켜졌나.
pub fn lease_pick_enabled() -> bool {
    LEASE_PICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// 방금 넣은 임대(아직 커밋 전).
pub struct Turn<'a> {
    pub lease_id: &'a str,
    pub agent_id: &'a str,
    pub operator_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
}

/// 발급 때 고른 결과. 커밋 뒤 [`after_commit`] 에 넘긴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeasePick {
    /// 임대에 적었다(줄 id). `over` 가 있으면 넘겨서 고른 줄이다. `harness` 는 하네스 집합 고르기(X5b, `on` ∧ 권한)가
    /// 고른 하네스다 — 임대 `harness` 칸에 적었고 임대 답에 싣는다. 그 밖에는 `None`(답 모양 그대로).
    Noted {
        id: String,
        over: Option<Over>,
        harness: Option<String>,
        /// P2(s47) — 단계 고르기(`on`)가 고른 턴의 스레드 줄(선호 빗나감 ↪·돌아옴 ↩·단계 넘어감 ⤵·돌아옴 ⤴).
        /// 바뀔 때만 있다(D6·D9). 단계 고르기 길에서는 `over` 대신 이것만 줄로 남긴다.
        route: Option<super::cred_route::Route>,
    },
    /// 적을 줄이 없다 — 셈 길과 그 갈래.
    Gap {
        cause: super::measure::LeaseGap,
        sub: &'static str,
    },
    /// 단계 고르기(`on`)가 기다림을 냈다 — 부르는 쪽(발급)이 임대를 내지 않는다(security C2).
    Wait { t_star: i16 },
}

/// X5b — 고른 하네스를 임대에 적는다(migration 245).
pub const RECORD_LEASE_HARNESS_SQL: &str =
    "update secret_turn_lease set harness = $2 where id = $1::uuid";

/// 임대 답에 실을 하네스(순수) — 하네스 집합 고르기가 고른 것만.
pub fn lease_harness(pick: Option<&LeasePick>) -> Option<&str> {
    match pick {
        Some(LeasePick::Noted {
            harness: Some(h), ..
        }) => Some(h.as_str()),
        _ => None,
    }
}

/// 기다림이면 그 `T*`(순수) — 발급이 임대를 되돌릴지 정한다.
pub fn tier_wait(pick: &LeasePick) -> Option<i16> {
    match pick {
        LeasePick::Wait { t_star } => Some(*t_star),
        _ => None,
    }
}

/// 임대 발급 tx 안에서 그 턴의 자격 줄을 **한 번** 고르고 임대에 적는다 — 고르기·고정·적기가 한 tx 다(D10).
///
/// - 오퍼레이터가 바라는 자격은 받지 않는다 — 서버가 임대의 스레드·채널로만 고른다.
/// - 키 줄도 적는다(값은 아직 안 연다). 턴 답이 이 값을 읽고 그 줄로 값 사슬을 지난다.
/// - 고르기가 DB 오류로 실패해도 임대는 나가야 한다 — 저장점(savepoint) 안에서 고르고, 실패면 저장점만 되돌려 빈 칸으로 둔다(E5).
pub async fn pick_for_lease(
    tx: &mut sqlx::PgConnection,
    pool: &sqlx::PgPool,
    t: &Turn<'_>,
) -> sqlx::Result<LeasePick> {
    use super::agent_exec_credential::PinWhen;
    use super::measure::LeaseGap;
    use sqlx::Connection as _;
    let mut sp = tx.begin().await?;
    // X3 — 단계 고르기(스위치 기본 꺼짐). `on` 이면 그 답을 쓰고, 사람 고정·빈 목록·쓸 줄 없음이면 아래 지금 고르기로 간다.
    let multi = super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    );
    let mut route_now: Option<super::cred_route::Now> = None;
    let tiered = match super::cred_tier::mode() {
        None => None,
        Some(mode) => {
            match super::cred_tier::load_with(
                &mut sp,
                t.agent_id,
                t.thread_root_id,
                t.operator_id,
                t.channel_id,
                multi,
            )
            .await
            {
                Ok(Some(rows)) => {
                    // P2(s47) — 스레드 선호: 자격 선호(사람·에이전트가 고른 줄)는 ⓪ 로 단계를 건너뛰고, 스레드 모델의
                    // 하네스는 `T*` 안에서만 본다. 읽기는 안쪽 저장점이라 실패해도 이 발급을 깨뜨리지 않는다.
                    let pref = super::cred_tier::load_pref_or_none(
                        &mut sp,
                        t.agent_id,
                        t.thread_root_id,
                        multi,
                    )
                    .await?;
                    let (tier, pref_out) = super::cred_tier::pick_with(
                        &rows,
                        &pref,
                        t.operator_id,
                        Some(t.channel_id),
                    );
                    route_now = super::cred_route::now_of(&rows, &tier, &pref, pref_out);
                    super::measure::record(super::cred_tier::event(
                        t.agent_id,
                        Some(t.thread_root_id),
                        Some(t.lease_id),
                        mode,
                        &rows,
                        &tier,
                    ));
                    (mode == super::cred_tier::Mode::On).then_some(tier)
                }
                Ok(None) => None,
                Err(e) => {
                    sp.rollback().await?;
                    eprintln!(
                        "front: lease credential tier pick failed ({})",
                        e.as_database_error().map_or("io", |_| "db")
                    );
                    sp = tx.begin().await?;
                    None
                }
            }
        }
    };
    let mut picked_harness: Option<String> = None;
    let picked_res = match tiered {
        Some(super::cred_tier::Tier::Wait { t_star }) => {
            sp.commit().await?;
            return Ok(LeasePick::Wait { t_star });
        }
        Some(super::cred_tier::Tier::Use {
            chosen,
            over,
            harness,
            ..
        }) => {
            picked_harness = multi.then_some(harness);
            // 단계 고르기 길의 넘김은 `route` 줄(바뀔 때만)로 남긴다 — 임대마다 서던 넘김 줄은 세우지 않는다(D9).
            let _ = over;
            Ok(Picked {
                verdict: Ok(chosen),
                over: None,
            })
        }
        Some(super::cred_tier::Tier::Exhausted) | None => {
            choose_on(
                &mut sp,
                pool,
                t.agent_id,
                t.operator_id,
                Some(t.thread_root_id),
                Some(t.channel_id),
                PinWhen::Lease,
            )
            .await
        }
    };
    let picked = match picked_res {
        Ok(p) => p,
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: lease credential pick failed ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            return Ok(LeasePick::Gap {
                cause: LeaseGap::NoteFailed,
                sub: "pick_error",
            });
        }
    };
    let id = match &picked.verdict {
        Err(d) => {
            sp.commit().await?;
            return Ok(LeasePick::Gap {
                cause: LeaseGap::Refused,
                sub: d.code(),
            });
        }
        Ok(c) => match c.id() {
            Some(id) => id.to_owned(),
            None => {
                sp.commit().await?;
                return Ok(LeasePick::Gap {
                    cause: LeaseGap::Unset,
                    sub: "local_no_id",
                });
            }
        },
    };
    let noted = sqlx::query(super::agent_combo_credential::RECORD_LEASE_CREDENTIAL_SQL)
        .bind(t.lease_id)
        .bind(&id)
        .execute(&mut *sp)
        .await;
    if let Err(e) = noted {
        sp.rollback().await?;
        eprintln!(
            "front: lease credential not recorded ({})",
            e.as_database_error().map_or("io", |_| "db")
        );
        return Ok(LeasePick::Gap {
            cause: LeaseGap::NoteFailed,
            sub: "record_error",
        });
    }
    if let Some(h) = &picked_harness {
        let noted = sqlx::query(RECORD_LEASE_HARNESS_SQL)
            .bind(t.lease_id)
            .bind(h)
            .execute(&mut *sp)
            .await;
        if let Err(e) = noted {
            // 하네스를 못 적으면 칸을 비운다 — 러너는 정의의 첫 하네스로 돈다(X5c 의 「없으면 def.harness」).
            eprintln!(
                "front: lease harness not recorded ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            sp.rollback().await?;
            return Ok(LeasePick::Gap {
                cause: LeaseGap::NoteFailed,
                sub: "record_harness_error",
            });
        }
    }
    // P2 — 바뀔 때만 줄: 같은 (에이전트, 스레드)의 바로 앞 임대와 견준다. 안쪽 저장점에서 읽어 실패는 줄 없이 지나간다
    // (바깥 저장점을 깨뜨려 임대 발급이 실패하지 않게).
    let route = match route_now {
        Some(now) => {
            let mut inner = sp.begin().await?;
            match super::cred_route::prev_on(&mut inner, t).await {
                Ok(prev) => {
                    inner.commit().await?;
                    super::cred_route::route_of(&now, prev.as_ref())
                }
                Err(e) => {
                    inner.rollback().await?;
                    eprintln!(
                        "front: credential route prev read failed ({})",
                        e.as_database_error().map_or("io", |_| "db")
                    );
                    None
                }
            }
        }
        None => None,
    };
    sp.commit().await?;
    Ok(LeasePick::Noted {
        id,
        over: picked.over,
        harness: picked_harness,
        route,
    })
}

/// 커밋 뒤 — 빈 칸이면 그 길을 세고(X0), 넘겨서 고른 줄이면 스레드에 한 줄 남긴다(요청 밖, 실패는 로그 한 줄).
pub fn after_commit(t: &Turn<'_>, pick: LeasePick) {
    match pick {
        LeasePick::Gap { cause, sub } => {
            super::measure::lease_gap(t.agent_id, Some(t.lease_id), cause, sub);
        }
        // 발급이 되돌려서 여기 오지 않는다(임대가 없다).
        LeasePick::Wait { .. } => {}
        LeasePick::Noted {
            route: Some(route), ..
        } => {
            let Ok(rt) = tokio::runtime::Handle::try_current() else {
                return;
            };
            let (agent, lease) = (t.agent_id.to_owned(), t.lease_id.to_owned());
            let (channel, root) = (t.channel_id.to_owned(), t.thread_root_id.to_owned());
            rt.spawn(async move {
                super::cred_route::announce(&agent, &lease, &channel, &root, &route).await;
            });
        }
        LeasePick::Noted { over: None, .. } => {}
        LeasePick::Noted {
            over: Some(over), ..
        } => {
            let Ok(rt) = tokio::runtime::Handle::try_current() else {
                return;
            };
            let (agent, lease) = (t.agent_id.to_owned(), t.lease_id.to_owned());
            let (channel, root) = (t.channel_id.to_owned(), t.thread_root_id.to_owned());
            rt.spawn(async move {
                announce(&agent, &lease, &channel, &root, &over).await;
            });
        }
    }
}

/// 시험·도구용 — 한 tx 에서 고르고 적은 뒤 커밋하고, 넘김 줄을 **기다려** 세운다. 적은 줄 id 를 돌려준다.
pub async fn pick_and_settle(pool: &sqlx::PgPool, t: &Turn<'_>) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let pick = pick_for_lease(&mut tx, pool, t).await?;
    tx.commit().await?;
    match pick {
        LeasePick::Noted {
            id, over, route, ..
        } => {
            if let Some(route) = route {
                super::cred_route::announce(
                    t.agent_id,
                    t.lease_id,
                    t.channel_id,
                    t.thread_root_id,
                    &route,
                )
                .await;
            } else if let Some(over) = over {
                announce(
                    t.agent_id,
                    t.lease_id,
                    t.channel_id,
                    t.thread_root_id,
                    &over,
                )
                .await;
            }
            Ok(Some(id))
        }
        LeasePick::Gap { cause, sub } => {
            super::measure::lease_gap(t.agent_id, Some(t.lease_id), cause, sub);
            Ok(None)
        }
        LeasePick::Wait { .. } => Ok(None),
    }
}

/// 발급 때 고르기가 꺼진 서버(권한 없음)에서 발급된 임대 — 그 길을 센다(X0 E2 자리).
pub fn lease_pick_off(agent_id: &str, lease_id: &str) {
    super::measure::lease_gap(
        agent_id,
        Some(lease_id),
        super::measure::LeaseGap::SwitchOff,
        "lease_pick_off",
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn lease_answer_carries_harness_only_from_harness_pick() {
        let with = LeasePick::Noted {
            id: "c".into(),
            over: None,
            harness: Some("codex".into()),
            route: None,
        };
        assert_eq!(lease_harness(Some(&with)), Some("codex"));
        let without = LeasePick::Noted {
            id: "c".into(),
            over: None,
            harness: None,
            route: None,
        };
        assert_eq!(lease_harness(Some(&without)), None);
        assert_eq!(lease_harness(Some(&LeasePick::Wait { t_star: 1 })), None);
        assert_eq!(lease_harness(None), None);
    }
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
            key_model: None,
            key_env: None,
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
            key_model: None,
            key_env: None,
            ..base(id, "key")
        }
    }

    fn cand(row: Row, limit: Option<Limit>) -> Candidate {
        Candidate { row, limit }
    }

    fn device_local(id: &str, op: &str) -> Row {
        Row {
            operator_id: Some(op.into()),
            operator_live: true,
            ..base(id, "local")
        }
    }

    /// 기기 로그인 줄은 풀 줄과 같은 길 — 다른 기기면 건너뛰고(고장 아님) 그 기기면 쓴다.
    #[test]
    fn device_local_line_on_another_device_is_skipped_like_a_pool() {
        assert_eq!(
            step(&cand(device_local("a", OTHER_OP), None), OP, Some(CH)),
            Step::Skip(Skip::OtherDevice)
        );
        assert_eq!(
            step(&cand(device_local("a", OP), None), OP, Some(CH)),
            Step::Use(Chosen::Local {
                id: Some("a".into())
            })
        );
        // 기기 주인이 넣지 않은 줄은 건너뛰지 않고 막는다(풀 줄과 같다).
        let foreign = Row {
            allowed: false,
            ..device_local("a", OP)
        };
        assert_eq!(
            step(&cand(foreign, None), OP, Some(CH)),
            Step::Block(Denial::NotAllowed)
        );
    }

    #[test]
    fn candidates_sql_scopes_device_local_lines_like_pools() {
        assert!(CANDIDATES_SQL.contains(
            "c.kind not in ('pool', 'local') or (c.kind = 'local' and c.operator_id is null)"
        ));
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
            key_model: None,
            key_env: None,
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
    fn reported_until_must_be_ahead_and_is_cut_at_a_day() {
        let now = 1_800_000_000_000_i64;
        assert_eq!(quota_until(now, now), None);
        assert_eq!(quota_until(now, now - 1), None);
        assert_eq!(quota_until(now, 0), None);
        assert_eq!(quota_until(now, i64::MIN), None);
        assert_eq!(quota_until(now, now + 1), Some(now + 1));
        assert_eq!(
            quota_until(now, now + QUOTA_MAX_MS),
            Some(now + QUOTA_MAX_MS)
        );
        assert_eq!(
            quota_until(now, now + QUOTA_MAX_MS + 1),
            Some(now + QUOTA_MAX_MS)
        );
        assert_eq!(quota_until(now, i64::MAX), Some(now + QUOTA_MAX_MS));
    }

    #[test]
    fn quota_mark_names_its_row_from_the_lease_only() {
        let sql = mark_quota_sql();
        // 줄은 임대에서 읽는다 — 묶는 값은 임대와 때 둘뿐이고, 풀 줄·그 기기 것만이다.
        assert!(sql.contains("join exec_credential c on c.id = l.credential_id"));
        assert!(
            sql.contains("l.id = $1::uuid and c.kind = 'pool' and c.operator_id = l.operator_id")
        );
        // 러너가 쓴 풀 이름은 대조만 한다 — 줄을 고르는 조건(`l.credential_id`)은 그대로다.
        assert!(sql.contains("and c.pool_name = $3 and to_timestamp("));
        assert!(!sql.contains("$4"));
        assert!(quota_row_sql().ends_with("c.operator_id = l.operator_id and c.pool_name = $2"));
        assert!(sql.contains("select c.id, l.operator_id, 'quota', least("));
        // 표지는 (자격, 기기) 단위다(X1) — 임대의 기기를 적는다.
        assert!(sql.contains("on conflict (credential_id, operator_id)"));
        assert!(sql.contains("now() + interval '24 hours'), now()"));
        assert!(sql.contains("to_timestamp($2::bigint / 1000.0) > now()"));
        assert!(sql.contains("until = greatest(t.until, excluded.until)"));
        assert!(sql.contains("noted_at = now()"));
        for s in [sql, quota_row_sql()] {
            assert!(!s.to_ascii_lowercase().contains("delete"));
        }
        assert!(
            LIMIT_REPORT_PRIVILEGES
                .iter()
                .chain(CRED_FAILOVER_PRIVILEGES)
                .all(|(_, p)| ["SELECT", "INSERT", "UPDATE"].contains(p))
        );
    }

    #[test]
    fn local_quota_mark_is_per_lease_device_and_names_its_row_from_the_lease_only() {
        let sql = mark_local_quota_sql();
        // H12-A — 로컬 줄만: 기기 없는 로컬(공유 줄) 또는 그 임대 기기의 로그인 줄. 묶는 값은 임대와 때 둘뿐이다.
        assert!(sql.contains("join exec_credential c on c.id = l.credential_id"));
        assert!(sql.contains("l.id = $1::uuid and c.kind = 'local' and l.operator_id is not null"));
        assert!(sql.contains("(c.operator_id is null or c.operator_id = l.operator_id)"));
        assert!(!sql.contains("$3"));
        // 표지는 늘 임대의 기기에 선다 — 공유 줄이라도 다른 기기의 로컬을 막지 않는다(L1).
        assert!(sql.contains("select c.id, l.operator_id, 'quota', least("));
        assert!(sql.contains("on conflict (credential_id, operator_id)"));
        assert!(sql.contains("to_timestamp($2::bigint / 1000.0) > now()"));
        assert!(sql.contains("until = greatest(t.until, excluded.until)"));
        assert!(!local_quota_row_sql().contains("$2"));
        for s in [sql, local_quota_row_sql()] {
            assert!(!s.contains("c.kind = 'pool'"));
            assert!(!s.to_ascii_lowercase().contains("delete"));
        }
        // 기기 없는 로컬 줄의 표지 읽기는 이 턴의 기기(`$3`)로 거른다.
        assert!(CANDIDATES_SQL.contains("lm.operator_id = coalesce(c.operator_id, $3::uuid)"));
    }

    #[test]
    fn limit_shadow_line_carries_ids_and_tags_only() {
        let lease = ReportLease {
            id: "lease",
            agent_id: "agent",
            channel_id: CH,
            thread_root_id: "root",
        };
        let e = limit_shadow_event(&lease, "a", 1_000, 61_000);
        assert_eq!(e.kind, KIND_LIMIT_SHADOW);
        assert_eq!(e.ref_id.as_deref(), Some("a"));
        assert_eq!(e.account_id.as_deref(), Some("agent"));
        let d = e.detail.unwrap();
        assert_eq!(d["reason"], "quota");
        assert_eq!(d["verdict"], "would_mark");
        assert_eq!(d["forMs"], 60_000);
        assert_eq!(d.as_object().unwrap().len(), 3);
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

    #[test]
    fn failover_line_carries_names_kinds_and_reason_only() {
        const AGENT: &str = "00000000-0000-4000-8000-0000000000a1";
        let from = Label {
            name: "work\nsub @all".into(),
            kind: "pool".into(),
        };
        let to = Label {
            name: "team key".into(),
            kind: "key".into(),
        };
        let (body, meta) = failover_line(AGENT, "helper", Limit::Quota, &from, &to);
        assert_eq!(
            body,
            "↪ helper: 「work sub ＠all」 사용 한도 도달 → 이 턴은 「team key」(으)로 실행"
        );
        assert_eq!(meta["accountId"], AGENT);
        let m = &meta["credFailover"];
        assert_eq!(m["kind"], LINE_KIND);
        assert_eq!(m["reason"], "quota");
        assert_eq!(m["agentId"], AGENT);
        assert_eq!(
            m["from"],
            serde_json::json!({ "name": "work sub ＠all", "kind": "pool" })
        );
        assert_eq!(
            m["to"],
            serde_json::json!({ "name": "team key", "kind": "key" })
        );
        assert_eq!(m.as_object().unwrap().len(), 5);
        assert_eq!(meta["i18n"]["key"], "system.credFailover.quota");
        assert_eq!(
            meta["i18n"]["args"],
            serde_json::json!({ "agentId": AGENT, "from": "work sub ＠all", "to": "team key" })
        );
        assert_eq!(meta.len(), 3);

        let (body, meta) = failover_line(AGENT, "helper", Limit::KeyCap, &to, &from);
        assert!(body.contains("「team key」 키 예산 상한 도달 → 이 턴은"));
        assert_eq!(meta["credFailover"]["reason"], "key_cap");
        assert_eq!(meta["i18n"]["key"], "system.credFailover.keyCap");

        // 긴 이름은 자른다.
        let long = Label {
            name: "가".repeat(200),
            kind: "key".into(),
        };
        let (_, meta) = failover_line(AGENT, "helper", Limit::Quota, &long, &to);
        let cut = meta["i18n"]["args"]["from"].as_str().unwrap();
        assert_eq!(cut.chars().count(), LABEL_MAX);
        // 잘린 이름은 끝이 `…` 다. 상한에 꼭 맞는 이름은 그대로다.
        assert!(cut.ends_with('…'));
        assert_eq!(plain_label(&"가".repeat(LABEL_MAX)), "가".repeat(LABEL_MAX));
    }

    #[test]
    fn line_key_is_one_per_lease_and_pair() {
        let over = |from: &str, to: &str| Over {
            from: from.into(),
            to: to.into(),
            reason: Limit::Quota,
        };
        assert_eq!(line_key("L", &over("a", "b")), "cred-failover:L:a:b");
        assert_eq!(
            line_key("L", &over("a", "b")),
            line_key("L", &over("a", "b"))
        );
        assert_ne!(
            line_key("L", &over("a", "b")),
            line_key("L", &over("a", "c"))
        );
        assert_ne!(
            line_key("L", &over("a", "b")),
            line_key("M", &over("a", "b"))
        );
        // 까닭은 열쇠에 없다 — 같은 턴의 같은 넘김은 까닭이 달리 읽혀도 한 줄이다.
        let cap = Over {
            reason: Limit::KeyCap,
            ..over("a", "b")
        };
        assert_eq!(line_key("L", &cap), line_key("L", &over("a", "b")));
        // 줄은 이름·종류만 읽는다.
        for banned in ["base_url", "secret", "pool_name", "operator"] {
            assert!(!LABELS_SQL.contains(banned), "{banned}");
        }
    }
}
