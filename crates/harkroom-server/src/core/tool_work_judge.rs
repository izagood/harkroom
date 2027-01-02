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
//! - 러너는 허락을 읽은 다음에 임대를 받는다. 그래서 [`read`] 는 살아 있는 임대가 있으면 거기 적힌 값을, 없으면 곧 낼 임대에 적힐 값
//!   ([`super::turn_lease::foresee`])을 쓴다. 요청 하나에서 값은 한 번만 정하고, 7일 허가의 시킨 사람·채널 허가·위임장 줄이 모두 그 값을 쓴다.
//!   권한 카드·머지·비밀은 지금처럼 살아 있는 임대만 본다.
//! - 도구·명령 권한 카드가 허락을 적을 위임장도 여기서 찾는다([`card_mandate`]) — 턴에 싣는 줄과 같은 위임장이다.
//! - 정확한 명령 승인은 여기서 다루지 않는다(그 스레드 안에서만 통한다).
use super::auth_work_shadow::{
    BLANK_SQL, Closed, ORIGINS_SQL, SHADOW_PRIVILEGES, Seen, reach, recorded,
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

/// 도구 줄 읽기 한 번 — `value` 는 실은 줄 수, `ref_id` 는 임대 id, `detail` 은 [`Read::detail`]. 켜졌을 때만 적는다.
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

/// 곧 낼 임대의 값([`super::turn_lease::foresee`])이 더 읽는 칸 — 임대를 내는 쪽이 이미 읽는 것들이다.
const FORESEE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.last_renewed_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_wake.message_id", "SELECT"),
    ("agent_wake.account_id", "SELECT"),
    ("agent_wake.mandate_id", "SELECT"),
    ("agent_wake.created_at", "SELECT"),
    ("mandate.channel_id", "SELECT"),
    ("mandate.thread_root_id", "SELECT"),
    ("mandate.last_activity_at", "SELECT"),
];

/// 판정이 읽는 권한 — 전부 SELECT 다. 줄 자체는 도구 허가를 읽는 풀이 지금처럼 읽는다.
pub fn privileges() -> Vec<(&'static str, &'static str)> {
    let mut v = SHADOW_PRIVILEGES.to_vec();
    v.extend_from_slice(PRESSER_PRIVILEGES);
    v.extend(AUTH_WORK_PRIVILEGES.iter().filter(|(_, p)| *p == "SELECT"));
    v.extend(FORESEE_PRIVILEGES);
    v.extend(
        super::principal_shadow::SHADOW_PRIVILEGES
            .iter()
            .filter(|(_, p)| *p == "SELECT"),
    );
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
        ("automation.id", "SELECT"),
        ("automation.deleted_at", "SELECT"),
        ("automation.enabled", "SELECT"),
        ("automation.approved_at", "SELECT"),
        ("secret_turn_lease.mandate_id", "SELECT"),
        ("permission_request", "SELECT"),
        ("mandate_line", "SELECT"),
        ("agent_config.account_id", "SELECT"),
    ]);
    v.sort_unstable();
    v.dedup();
    v
}

/// 에이전트 `$1` · 원인 글 `$2` · 오퍼레이터 `$3` 의 살아 있는 임대 — id · 채널 · 위임장 · 일 · 시킨 사람이 적혀 있나([`STARTER_SQL`] 과 같은 칸).
/// (에이전트, 원인 글)에 많아야 하나다(157).
const TURN_SQL: &str = "select l.id::text, l.channel_id::text, l.mandate_id::text, l.auth_work_id::text, \
            l.shadow_principal_branch is not null and l.shadow_principal_id is not null \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.operator_id = $3::uuid \
        and l.ended_at is null and l.expires_at > now() \
      order by l.created_at desc limit 1";

/// 에이전트 `$1` · 원인 글 `$2` · 일 `$3` — 그 일을 시킨 사람(이 에이전트가 담당일 때만) · 원인 글이 누름 줄이면 누른 사람.
const PEOPLE_SQL: &str = concat!(
    "select (select k.requester_account_id::text from auth_work k where k.id = $3::uuid and k.assignee_account_id = l.agent_id), ",
    presser!("l"),
    "::text from (select $1::uuid as agent_id, $2::uuid as cause_message_id) l"
);

/// 일이 없는 턴(에이전트 `$1` · 원인 글 `$2` · 채널 `$3`)이 「이번 턴만」 카드의 답으로 깬 것이면 그 줄 — (위임장, 줄). 원인 글이 이
/// 에이전트가 이 채널에서 낸, 승인된 도구 요청의 카드이고, 줄이 그 요청에서 나와 이 에이전트와 이 턴에만 걸렸을 때만.
/// 셋째 칸은 카드를 세운 턴의 일(`auth_work_card`) — 있으면 부르는 쪽이 [`reach`] 로 본다. 줄은 턴의 위임장이나 그 일이 닿는 위임장에
/// 있어야 하고, 그것도 부르는 쪽이 본다.
/// 기한, 위임장의 유효, 승인한 사람이 지금도 정할 수 있는지는 줄을 읽는 쪽([`super::grant_reads`])이 다른 줄과 똑같이 본다.
const ONCE_SQL: &str = "select l.mandate_id::text, l.id::text, c.auth_work_id::text from permission_request r \
       join mandate_line l on l.request_id = r.id and l.cap = 'tool' and l.revoked_at is null \
        and l.agent_ids = array[$1::uuid] and l.limits->>'turnCause' = $2::uuid::text and l.limits ? 'until' \
       left join auth_work_card c on c.message_id = r.card_message_id \
      where r.card_message_id = $2::uuid and r.agent_id = $1::uuid and r.channel_id = $3::uuid \
        and r.kind = 'tool' and r.status = 'granted' \
      limit 1";

/// [`BLANK_SQL`] 을 임대 대신 에이전트 `$1` · 원인 글 `$2` 로 읽는 판.
fn blank_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let mut out = BLANK_SQL.to_owned();
        for (from, to) in [
            (
                "from secret_turn_lease l left join",
                "from (select $1::uuid as agent_id, $2::uuid as cause_message_id) l left join",
            ),
            (" where l.id = $1::uuid", ""),
        ] {
            assert_eq!(out.matches(from).count(), 1, "{from}");
            out = out.replacen(from, to, 1);
        }
        out
    })
}

/// 읽는 턴.
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    pub agent: &'a str,
    pub operator: &'a str,
    pub channel: &'a str,
    pub cause: Option<&'a str>,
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
    pub seen: Seen,
}

/// 요청 하나에서 읽은 것. 허락을 싣는 갈래마다 임대를 따로 읽지 않는다.
#[derive(Debug)]
pub struct Read {
    pub starter: Starter,
    /// 7일 도구 허가의 시킨 사람 — 일을 시킨 사람, 일이 비었으면 누른 사람([`super::grant_key`] 의 도구 판과 같은 값).
    pub asker: Option<String>,
    pub judged: Judged,
    /// 값의 출처 — `lease`(살아 있는 임대) · `foreseen`(곧 낼 임대) · 그 밖은 읽을 턴이 없는 까닭.
    pub basis: &'static str,
    pub lease: Option<String>,
}

impl Read {
    /// 줄 판정의 `detail` — id 와 갈래만. 규칙은 싣지 않는다.
    pub fn detail(&self, cause: &str) -> Value {
        let j = &self.judged;
        json!({
            "closed": j.closed,
            "work": j.seen.work,
            "root": j.seen.root,
            "origins": j.seen.origins,
            "otherThread": j.seen.other_thread,
            "mandate": j.mandate,
            "once": j.only.is_some(),
            "blank": j.seen.blank,
            "card": j.card,
            "basis": self.basis,
            "cause": cause,
        })
    }

    /// 채널 허가를 읽은 결과를 적는다 — 기다리지 않는다. `withheld` 는 싣지 않은 규칙 수.
    pub fn record_grants(&self, t: Turn<'_>, withheld: usize) {
        self.record(
            KIND_TOOL_GRANTS,
            t,
            withheld,
            json!({ "starter": self.starter.code(), "basis": self.basis, "cause": t.cause }),
        );
    }

    /// 위임장 줄을 읽은 결과를 적는다 — 기다리지 않는다. `lines` 는 실은 줄 수, 줄을 읽지 못했으면 `None`.
    pub fn record_lines(&self, t: Turn<'_>, lines: Option<usize>) {
        if let Some(cause) = t.cause {
            let mut detail = self.detail(cause);
            if lines.is_none() {
                detail["closed"] = json!("error");
            }
            self.record(KIND_TOOL_WORK, t, lines.unwrap_or_default(), detail);
        }
    }

    fn record(&self, kind: &'static str, t: Turn<'_>, value: usize, detail: Value) {
        super::measure::record(super::measure::Event {
            kind,
            value: i64::try_from(value).ok(),
            detail: Some(detail),
            account_id: Some(t.agent.to_owned()),
            channel_id: Some(t.channel.to_owned()),
            thread_root_id: None,
            ref_id: self.lease.clone(),
        });
    }
}

/// 이 턴의 도구 허락을 정하는 값들. 꺼져 있으면 `None` — 부르는 쪽이 예전 길로 읽는다. 실패도 닫힌 값으로 돌려준다.
pub async fn read(t: Turn<'_>) -> Option<Read> {
    let pool = POOL.get()?;
    let mut r = Read {
        starter: Starter::Unread,
        asker: None,
        judged: Judged::default(),
        basis: "error",
        lease: None,
    };
    if let Err(e) = fill(pool, t, &mut r).await {
        eprintln!("tool work: not judged ({})", crate::db_trace::kind(&e));
        r.judged.closed = Some("error");
        r.judged.mandate = None;
        r.judged.only = None;
    }
    Some(r)
}

/// 턴의 값 — 임대에 적힌 것이거나 적힐 것.
struct Basis {
    channel: String,
    mandate: Option<String>,
    work: Option<String>,
    asker: bool,
}

/// 모든 문장이 같은 때의 DB 를 본다. 읽기만 한다.
async fn fill(pool: &PgPool, t: Turn<'_>, r: &mut Read) -> sqlx::Result<()> {
    let mut tx = pool
        .begin_with("begin isolation level repeatable read read only")
        .await?;
    let basis = match t.cause {
        Some(cause) => basis(&mut tx, t, cause, r).await?,
        None => {
            r.basis = "no_cause";
            None
        }
    };
    let (Some(b), Some(cause)) = (basis, t.cause) else {
        r.starter = Starter::Nobody;
        r.judged.closed = Some(Closed::NoWork.code());
        return Ok(());
    };
    let (requester, press): (Option<String>, Option<String>) = sqlx::query_as(PEOPLE_SQL)
        .bind(t.agent)
        .bind(cause)
        .bind(b.work.as_deref())
        .fetch_one(&mut *tx)
        .await?;
    r.starter = Starter::of(b.work.is_some(), b.asker, press.is_some());
    r.asker = if b.work.is_some() { requester } else { press };
    if !b.channel.eq_ignore_ascii_case(t.channel) {
        r.judged.closed = Some(Closed::NoWork.code());
        return Ok(());
    }
    match decide(&mut tx, t.agent, cause, &b, &mut r.judged).await? {
        Ok(m) => r.judged.mandate = Some(m),
        Err(c) => r.judged.closed = Some(c.code()),
    }
    Ok(())
}

/// 살아 있는 임대가 있으면 그것만 본다 — 비었거나 채널이 달라도 곧 낼 임대로 이어 보지 않는다. 곧 낼 임대는 채널까지 같아야 한다.
async fn basis(
    conn: &mut sqlx::PgConnection,
    t: Turn<'_>,
    cause: &str,
    r: &mut Read,
) -> sqlx::Result<Option<Basis>> {
    type Row = (String, String, Option<String>, Option<String>, bool);
    let live: Option<Row> = sqlx::query_as(TURN_SQL)
        .bind(t.agent)
        .bind(cause)
        .bind(t.operator)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some((id, channel, mandate, work, asker)) = live {
        r.basis = "lease";
        r.lease = Some(id);
        return Ok(Some(Basis {
            channel,
            mandate,
            work,
            asker,
        }));
    }
    match super::turn_lease::foresee(conn, t.agent, t.operator, cause).await? {
        Ok(f) if f.channel_id.eq_ignore_ascii_case(t.channel) => {
            r.basis = "foreseen";
            Ok(Some(Basis {
                channel: f.channel_id,
                mandate: f.mandate_id,
                work: f.work,
                asker: f.asker.is_some(),
            }))
        }
        Ok(_) => {
            r.basis = "other_channel";
            Ok(None)
        }
        Err(why) => {
            r.basis = why;
            Ok(None)
        }
    }
}

async fn decide(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    cause: &str,
    b: &Basis,
    j: &mut Judged,
) -> sqlx::Result<Result<String, Closed>> {
    j.seen.origins = sqlx::query_scalar(ORIGINS_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_one(&mut *conn)
        .await?;
    let Some(work) = &b.work else {
        // 출처가 안 적힌 깨움이 섞였으면 예외도 없다.
        if recorded(&j.seen.origins) {
            let once: Option<(String, String, Option<String>)> = sqlx::query_as(ONCE_SQL)
                .bind(agent)
                .bind(cause)
                .bind(&b.channel)
                .fetch_optional(&mut *conn)
                .await?;
            if let Some((mandate, line, card_work)) = once {
                let reached = match card_work {
                    // 측정에는 이 턴의 일이 빈 채로 남긴다 — 카드의 일에서 읽은 사실은 섞지 않는다.
                    Some(w) => reach(&mut *conn, &w, agent, &mut Seen::default())
                        .await?
                        .map(|r| r.mandate),
                    None => Ok(None),
                };
                match reached {
                    Ok(at) if [&at, &b.mandate].contains(&&Some(mandate.clone())) => {
                        j.mandate = Some(mandate);
                        j.only = Some(line);
                    }
                    Ok(_) => {}
                    Err(c) => j.card = Some(c.code()),
                }
            }
        }
        // 까닭은 측정에만 쓴다 — 읽지 못해도 판정은 그대로다.
        j.seen.blank = sqlx::query_scalar(blank_sql())
            .bind(agent)
            .bind(cause)
            .fetch_optional(&mut *conn)
            .await
            .unwrap_or_default();
        return Ok(Err(Closed::NoWork));
    };
    j.seen.work = Some(work.clone());
    if !recorded(&j.seen.origins) {
        return Ok(Err(Closed::Unrecorded));
    }
    Ok(match reach(conn, work, agent, &mut j.seen).await? {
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
    /// 임대에 일이 있나 · 시킨 사람이 적혀 있나 · 원인 글이 누름 줄인가.
    const fn of(work: bool, asker: bool, press: bool) -> Starter {
        match (work, asker, press) {
            (true, _, _) => Starter::Work,
            (_, true, _) => Starter::Asker,
            (_, _, true) => Starter::Press,
            _ => Starter::Nobody,
        }
    }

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

/// 살아 있는 임대로만 본, 이 턴이 어디에서 이어졌나 — 권한 카드가 쓴다. 꺼져 있으면 `None` — 부르는 쪽이 가르지 않는다.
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
        Ok(Some((work, asker, press))) => Starter::of(work, asker, press),
        Ok(None) => Starter::Nobody,
        Err(e) => {
            eprintln!(
                "tool work: starter not read ({})",
                crate::db_trace::kind(&e)
            );
            Starter::Unread
        }
    })
}

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 살아 있는 임대(오퍼레이터 `$3`, null 이면 보지 않음)의 일. 고르는 임대는 [`STARTER_SQL`] 과 같다.
const CARD_WORK_SQL: &str = "select l.auth_work_id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and ($3::uuid is null or l.operator_id = $3::uuid) \
        and l.ended_at is null and l.expires_at > now() \
      order by l.created_at desc limit 1";

/// 위임장 `$1` 이 채널 `$2` 의 것인가 — 턴에 줄을 싣는 쪽이 보는 조건과 같다.
const SAME_CHANNEL_SQL: &str =
    "select exists (select 1 from mandate where id = $1::uuid and channel_id = $2::uuid)";

/// 권한 카드의 허락을 적을 위임장을 어디서 찾나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardMandate {
    /// 판정이 꺼졌거나 턴에 일이 없다 — 임대의 위임장을 쓴다.
    Lease,
    /// 턴의 일이 닿는, 지금 쓸 수 있는 위임장. 비었으면 줄을 적어도 이 턴에 실리지 않으니 위임장 없는 카드를 세운다.
    Work(Option<String>),
}

/// `cause` 로 도는 `agent` 의 턴이 `channel` 에 세우는 도구·명령 카드의 위임장. 턴에 싣는 줄([`read`])과 같은 [`reach`] 로 찾는다.
/// 읽지 못하면 오류다 — 다른 위임장으로 이어 보지 않는다.
pub async fn card_mandate(
    agent: &str,
    cause: &str,
    operator: Option<&str>,
    channel: &str,
) -> sqlx::Result<CardMandate> {
    let Some(pool) = POOL.get() else {
        return Ok(CardMandate::Lease);
    };
    let mut conn = pool.acquire().await?;
    let work: Option<Option<String>> = sqlx::query_scalar(CARD_WORK_SQL)
        .bind(agent)
        .bind(cause)
        .bind(operator)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(work) = work.flatten() else {
        return Ok(CardMandate::Lease);
    };
    let reached = reach(&mut conn, &work, agent, &mut Seen::default()).await?;
    let Some(m) = reached.ok().and_then(|r| r.mandate) else {
        return Ok(CardMandate::Work(None));
    };
    let here: bool = sqlx::query_scalar(SAME_CHANNEL_SQL)
        .bind(&m)
        .bind(channel)
        .fetch_one(&mut *conn)
        .await?;
    // 오래 쉰 위임장에는 줄을 적지 못한다 — 줄을 쓰는 쪽과 같은 문장으로 본다.
    let now = super::msg_post::now_ms();
    let usable = here && super::mandate_line_match::still_valid(&mut conn, &m, now).await?;
    Ok(CardMandate::Work(usable.then_some(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads() {
        assert!(privileges().iter().all(|(_, p)| *p == "SELECT"));
        for sql in [
            TURN_SQL,
            PEOPLE_SQL,
            ONCE_SQL,
            blank_sql(),
            STARTER_SQL,
            CARD_WORK_SQL,
            SAME_CHANNEL_SQL,
        ] {
            assert!(sql.starts_with("select ") && !sql.contains("for update"));
        }
    }

    #[test]
    fn off_until_someone_enables_it() {
        assert!(!on());
    }
}
