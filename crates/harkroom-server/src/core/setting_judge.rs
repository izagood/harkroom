//! 에이전트가 하려는 설정 변경 하나를 **적용·승인 카드·거절**로 가른다. 설정을 바꾸는 도구는 모두 이 함수를 지난다.
//!
//! - 거절: 꺼져 있다, 살아 있는 턴이 아니다, 지정되지 않았거나 거뒀다, 대상이 없다, **지정한 사람이 지금 그 일을 할 수 없다**.
//!   지정한 사람의 권한은 부를 때마다 다시 본다 — 역할이 내려가거나 소유자가 바뀌면 그때부터 거절이다.
//! - 카드([`CardWhy`]): 지우기, 지정된 에이전트(자기 포함)의 지시문·모델·풀, 회사·개인을 넘는 풀·모델, 관리자 역할을 가진 에이전트, 도구를 허락하거나
//!   쓰기 검사에 걸린 스킬, 그리고
//!   **지정한 사람의 요청에서 이어진 턴이 아닐 때**. 예약·자동화로 깬 턴은 뒤의 것이다.
//! - 적용: 나머지.
//! - 요청에서 이어졌나는 둘 다 맞아야 한다: ① 턴의 권한용 일을 시킨 사람이 지정한 사람이고, 사슬에 낀 에이전트도
//!   모두 그 사람 소유다([`rooted`]) ② 이 턴부터 처음 글까지 턴을 깨운
//!   까닭이 사람 글, 넘긴 일, 카드 답뿐이고 끝에 있는 글이 지정한 사람의 것이다([`asked`]). 모르면 카드다.
//! - 지정을 주거나 거두는 일, 이 기준, 비밀 값은 [`Action`] 에 없다 — 도구가 청할 길이 없다.
//! - 부르는 쪽은 설정을 쓰는 트랜잭션에서 부르고, 적용이면 같은 트랜잭션에서 쓰고 기록한다([`super::setting_change`]). 지정 줄을 잠그므로
//!   그 사이의 거두기는 끝난 뒤에 선다. 오류는 적용이 아니다.
use super::auth_work_shadow::{OTHERS_SQL, Seen, rooted};
use super::decide_core::channel_visible_conn;
use super::setting_delegate::on;
use crate::auth::Account;
use crate::lists::is_zod_uuid;
use crate::perm::can_on;
use sqlx::PgConnection;

/// 지금 도는 턴 — 오퍼레이터가 붙인 값이어야 한다(도구 인자로 받지 않는다).
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    pub agent: &'a str,
    pub operator: &'a str,
    pub cause: &'a str,
}

/// 하려는 일. id 는 계정·자동화·채널의 것, 스킬은 slug.
#[derive(Debug, Clone, Copy)]
pub enum Action<'a> {
    AgentCreate,
    /// 이름·설명.
    AgentRename {
        agent: &'a str,
    },
    /// 지시문.
    AgentBehavior {
        agent: &'a str,
    },
    /// `crosses`: 모델을 바꾸면 도는 계정이 회사와 개인을 넘나들 수 있나. 모르면 `None`.
    AgentModel {
        agent: &'a str,
        crosses: Option<bool>,
    },
    /// `crosses`: 회사와 개인을 넘나드나. 표시가 없어 모르면 `None`.
    AgentPool {
        agent: &'a str,
        crosses: Option<bool>,
    },
    AgentJoin {
        agent: &'a str,
        channel: &'a str,
    },
    AgentLeave {
        agent: &'a str,
        channel: &'a str,
    },
    AgentDelete {
        agent: &'a str,
    },
    AutomationCreate {
        channel: &'a str,
    },
    /// 내용·켜고 끄기. `channel` 은 옮길 채널.
    AutomationEdit {
        id: &'a str,
        channel: Option<&'a str>,
    },
    AutomationDelete {
        id: &'a str,
    },
    /// `why`: 본문 자체가 사람을 거쳐야 하는 까닭.
    SkillCreate {
        why: &'a [CardWhy],
    },
    /// 내용·켜고 끄기.
    SkillEdit {
        slug: &'a str,
        why: &'a [CardWhy],
    },
    SkillDelete {
        slug: &'a str,
    },
}

/// 판정의 근거 — 기록에 그대로 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Basis {
    pub agent: String,
    pub delegate: String,
    pub granted_by: String,
    pub channel: String,
    pub thread: String,
    pub cause: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardWhy {
    Delete,
    /// 자기 설정.
    SelfChange,
    /// 다른 지정된 에이전트의 지시문·모델·풀.
    OtherDelegate,
    /// 회사·개인을 넘거나 표시가 없는 풀.
    PoolCrosses,
    /// 회사·개인을 넘을 수 있거나, 넘는지 모르는 모델.
    ModelCrosses,
    /// 관리자 역할을 가진 에이전트.
    AdminAgent,
    /// 도구를 허락하거나 명령을 돌릴 수 있는 스킬.
    SkillTools,
    /// 쓰기 검사에 걸린 스킬.
    SkillFlagged,
    /// 지정한 사람의 요청에서 이어진 턴이 아니다.
    NotAsked,
    /// 그 턴이 도는 사이 다른 사람이 같은 스레드에 썼다.
    OthersSpoke,
}

impl CardWhy {
    pub const fn code(self) -> &'static str {
        match self {
            CardWhy::Delete => "delete",
            CardWhy::SelfChange => "self_change",
            CardWhy::OtherDelegate => "other_delegate",
            CardWhy::PoolCrosses => "pool_crosses",
            CardWhy::ModelCrosses => "model_crosses",
            CardWhy::AdminAgent => "admin_agent",
            CardWhy::SkillTools => "skill_tools",
            CardWhy::SkillFlagged => "skill_flagged",
            CardWhy::NotAsked => "not_asked",
            CardWhy::OthersSpoke => "others_spoke",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyWhy {
    Off,
    NoTurn,
    NotDelegate,
    NoTarget,
    /// 지정한 사람이 지금 할 수 없는 일.
    GrantorCannot,
}

impl DenyWhy {
    pub const fn code(self) -> &'static str {
        match self {
            DenyWhy::Off => "setting_change_off",
            DenyWhy::NoTurn => "no_live_turn",
            DenyWhy::NotDelegate => "not_delegate",
            DenyWhy::NoTarget => "not_found",
            DenyWhy::GrantorCannot => "grantor_cannot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Apply(Basis),
    /// 까닭은 하나 이상 — 변경 자체의 것이 먼저, 부른 턴의 것이 다음.
    Card(Basis, Vec<CardWhy>),
    Deny(DenyWhy),
}

/// 에이전트 `$1` · 원인 글 `$2` · 오퍼레이터 `$3` 의 살아 있는 임대. 정리 회차의 임대는 뺀다.
const LEASE_SQL: &str = "select l.id::text, l.channel_id::text, l.thread_root_id::text, l.auth_work_id::text \
       from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and l.operator_id = $3::uuid \
        and l.ended_at is null and l.expires_at > now() and bg_round_lease(l.id) is not true \
      order by l.created_at desc limit 1";

/// 에이전트 `$1` 의 살아 있는 지정 — 지정한 사람이 지금도 소유자이고 살아 있는 사람 계정일 때만.
const DELEGATE_SQL: &str = "select d.id::text, g.id::text, g.handle, g.display_name, g.role, g.is_admin \
       from setting_delegate d join account a on a.id = d.agent_id \
       join agent_config c on c.account_id = d.agent_id and c.owner_account_id = d.granted_by \
       join account g on g.id = d.granted_by \
      where d.agent_id = $1::uuid and d.revoked_at is null \
        and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
        and g.kind = 'human' and g.role <> 'guest' and g.deleted_at is null and g.disabled_at is null \
      for share of d";

type DelegateRow = (String, String, String, String, String, bool);

/// 대상 에이전트 `$1` — 소유자 · 관리자 역할인가 · 지정됐나(거두지 않은 줄이 있으면 소유자가 바뀌었어도 지정된 것으로 본다).
const TARGET_SQL: &str = "select c.owner_account_id::text, a.role in ('owner', 'admin') or a.is_admin, \
            exists (select 1 from setting_delegate d where d.agent_id = a.id and d.revoked_at is null) \
       from account a join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";

/// 에이전트 `$1` 의 턴을 원인 글 `$2` 가 깨운 까닭들과, 그 글의 글쓴이 · 글을 낸 턴의 원인 글 · 카드에 답한 사람 · 그 답이 직접 고른
/// 것인가(일괄·글 답·거울이 아님).
const HOP_SQL: &str = "select (select array_agg(distinct w.origin) from wake w \
              where w.account_id = $1::uuid and w.message_id = m.id and w.state <> 'canceled'), \
            m.author_id::text, m.cause_message_id::text, m.meta->'ask'->>'answeredBy', \
            coalesce(m.meta->'ask'->>'answeredVia', '') = '' and coalesce(m.meta->'ask'->>'mirrorOf', '') = '' \
       from message m where m.id = $2::uuid and m.deleted_at is null";

type Hop = (
    Option<Vec<String>>,
    String,
    Option<String>,
    Option<String>,
    bool,
);

/// 넘긴 일을 이만큼까지 거슬러 올라간다. 더 길면 카드다.
const MAX_HOPS: usize = 12;

#[derive(Debug, PartialEq)]
enum Step {
    /// 지정한 사람의 글에서 시작했다.
    Asked,
    /// 이 에이전트의, 이 원인 글로 돈 턴을 본다.
    Up(String, String),
    No,
}

/// 턴 하나를 깨운 까닭으로 다음에 볼 턴을 정한다. 까닭이 여럿이면 모두 같은 갈래여야 한다.
fn step(agent: &str, grantor: &str, hop: Hop) -> Step {
    let (origins, author, up, answered_by, direct) = hop;
    let origins = origins.unwrap_or_default();
    let all = |of: &[&str]| !origins.is_empty() && origins.iter().all(|o| of.contains(&o.as_str()));
    if all(&["human_post", "human_reply", "message_edit"]) {
        return match author == grantor {
            true => Step::Asked,
            false => Step::No,
        };
    }
    let relayed = all(&[
        "agent_call",
        "delegation",
        "delegation_done",
        "delegation_update",
    ]);
    // 카드는 자기가 세운 것에 지정한 사람이 직접 골라 답했을 때만. 그 카드를 세운 턴도 요청에서 이어졌어야 한다.
    let answered = all(&["ask_answered"])
        && author == agent
        && direct
        && answered_by.as_deref() == Some(grantor);
    match up {
        Some(up) if relayed || answered => Step::Up(author, up),
        _ => Step::No,
    }
}

/// 이 턴이 지정한 사람의 글에서 이어졌나.
async fn asked(conn: &mut PgConnection, turn: &Turn<'_>, grantor: &str) -> sqlx::Result<bool> {
    let (mut agent, mut cause) = (turn.agent.to_owned(), turn.cause.to_owned());
    for _ in 0..MAX_HOPS {
        let hop: Option<Hop> = sqlx::query_as(HOP_SQL)
            .bind(&agent)
            .bind(&cause)
            .fetch_optional(&mut *conn)
            .await?;
        let Some(hop) = hop else { return Ok(false) };
        match step(&agent, grantor, hop) {
            Step::Asked => return Ok(true),
            Step::No => return Ok(false),
            Step::Up(a, c) => (agent, cause) = (a, c),
        }
    }
    Ok(false)
}

struct TargetAgent {
    owner: Option<String>,
    admin: bool,
    delegate: bool,
}

async fn target_agent(conn: &mut PgConnection, id: &str) -> sqlx::Result<Option<TargetAgent>> {
    if !is_zod_uuid(id) {
        return Ok(None);
    }
    let row: Option<(Option<String>, bool, bool)> = sqlx::query_as(TARGET_SQL)
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(owner, admin, delegate)| TargetAgent {
        owner,
        admin,
        delegate,
    }))
}

/// 채널이 있고 그 사람이 지금 볼 수 있나.
async fn sees(conn: &mut PgConnection, who: &str, channel: &str) -> sqlx::Result<bool> {
    if !is_zod_uuid(channel) {
        return Ok(false);
    }
    let there: bool =
        sqlx::query_scalar("select exists (select 1 from channel where id = $1::uuid)")
            .bind(channel)
            .fetch_one(&mut *conn)
            .await?;
    Ok(there && channel_visible_conn(conn, channel, who).await?)
}

/// 대상과 지정한 사람의 지금 권한. 넘으면 거절, 아니면 이 일 자체가 카드감인 까닭.
async fn check(
    conn: &mut PgConnection,
    me: &str,
    grantor: &Account,
    action: &Action<'_>,
) -> sqlx::Result<Result<Vec<CardWhy>, DenyWhy>> {
    let admin = grantor.role == "owner" || grantor.role == "admin";
    let agent = match *action {
        Action::AgentCreate => {
            let ok = can_on(conn, grantor, "agent.create", None).await?;
            return Ok(ok.then(Vec::new).ok_or(DenyWhy::GrantorCannot));
        }
        Action::SkillCreate { why } => {
            let ok = can_on(conn, grantor, "agent.privileged", None).await?;
            return Ok(ok.then(|| why.to_vec()).ok_or(DenyWhy::GrantorCannot));
        }
        Action::SkillEdit { slug, .. } | Action::SkillDelete { slug } => {
            let there: bool =
                sqlx::query_scalar("select exists (select 1 from workspace_skill where slug = $1)")
                    .bind(slug)
                    .fetch_one(&mut *conn)
                    .await?;
            if !there {
                return Ok(Err(DenyWhy::NoTarget));
            }
            let ok = can_on(conn, grantor, "agent.privileged", None).await?;
            let card = match *action {
                Action::SkillEdit { why, .. } => why,
                _ => &[CardWhy::Delete],
            };
            return Ok(ok.then(|| card.to_vec()).ok_or(DenyWhy::GrantorCannot));
        }
        Action::AutomationCreate { channel } => {
            let ok = sees(conn, &grantor.id, channel).await?;
            return Ok(ok.then(Vec::new).ok_or(DenyWhy::GrantorCannot));
        }
        Action::AutomationEdit { id, .. } | Action::AutomationDelete { id } => {
            if !is_zod_uuid(id) {
                return Ok(Err(DenyWhy::NoTarget));
            }
            let row: Option<(String, String)> = sqlx::query_as(
                "select owner_id::text, channel_id::text from automation where id = $1::uuid and deleted_at is null",
            )
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
            let Some((owner, now_in)) = row else {
                return Ok(Err(DenyWhy::NoTarget));
            };
            if owner != grantor.id {
                return Ok(Err(DenyWhy::GrantorCannot));
            }
            let Action::AutomationEdit { channel, .. } = *action else {
                return Ok(Ok(vec![CardWhy::Delete]));
            };
            let ok = sees(conn, &grantor.id, channel.unwrap_or(&now_in)).await?;
            return Ok(ok.then(Vec::new).ok_or(DenyWhy::GrantorCannot));
        }
        Action::AgentRename { agent }
        | Action::AgentBehavior { agent }
        | Action::AgentModel { agent, .. }
        | Action::AgentPool { agent, .. }
        | Action::AgentJoin { agent, .. }
        | Action::AgentLeave { agent, .. }
        | Action::AgentDelete { agent } => agent,
    };
    let Some(t) = target_agent(conn, agent).await? else {
        return Ok(Err(DenyWhy::NoTarget));
    };
    let owns = t.owner.as_deref() == Some(grantor.id.as_str());
    let can = match *action {
        // 실행 자격은 관리자라도 남의 에이전트 것을 바꾸지 못한다.
        Action::AgentPool { .. } => owns,
        Action::AgentJoin { channel, .. } => {
            (owns || admin) && sees(conn, &grantor.id, channel).await?
        }
        // 다른 계정을 채널에서 빼는 일은 관리자만 한다.
        Action::AgentLeave { channel, .. } => admin && sees(conn, &grantor.id, channel).await?,
        _ => owns || admin,
    };
    if !can {
        return Ok(Err(DenyWhy::GrantorCannot));
    }
    let behavior = matches!(
        action,
        Action::AgentBehavior { .. } | Action::AgentModel { .. } | Action::AgentPool { .. }
    );
    let why = match *action {
        Action::AgentDelete { .. } => Some(CardWhy::Delete),
        _ if agent.eq_ignore_ascii_case(me) => Some(CardWhy::SelfChange),
        _ if t.admin => Some(CardWhy::AdminAgent),
        _ if behavior && t.delegate => Some(CardWhy::OtherDelegate),
        Action::AgentPool { crosses, .. } if crosses != Some(false) => Some(CardWhy::PoolCrosses),
        Action::AgentModel { crosses, .. } if crosses != Some(false) => Some(CardWhy::ModelCrosses),
        _ => None,
    };
    Ok(Ok(Vec::from_iter(why)))
}

/// 이 사람이 지금 이 일을 직접 할 수 있나 — 지정과 스위치는 보지 않는다.
pub(crate) async fn person_may(
    conn: &mut PgConnection,
    who: &Account,
    action: &Action<'_>,
) -> sqlx::Result<Result<(), DenyWhy>> {
    Ok(check(conn, "", who, action).await?.map(|_| ()))
}

/// 살아 있는 턴과 지정 — 판정의 앞 절반.
struct Stand {
    grantor: Account,
    basis: Basis,
    lease: String,
    work: Option<String>,
}

/// 이 에이전트의 살아 있는 지정과 지정한 사람. 지정 줄을 잠근다.
async fn delegated(
    conn: &mut PgConnection,
    agent: &str,
) -> sqlx::Result<Option<(String, Account)>> {
    let row: Option<DelegateRow> = sqlx::query_as(DELEGATE_SQL)
        .bind(agent)
        .fetch_optional(conn)
        .await?;
    Ok(
        row.map(|(delegate, id, handle, display_name, role, is_admin)| {
            let grantor = Account {
                id,
                handle,
                display_name,
                kind: "human".into(),
                is_admin,
                role,
                status: String::new(),
                status_text: None,
                avatar_attachment_id: None,
            };
            (delegate, grantor)
        }),
    )
}

async fn stand(conn: &mut PgConnection, turn: &Turn<'_>) -> sqlx::Result<Result<Stand, DenyWhy>> {
    if !on() {
        return Ok(Err(DenyWhy::Off));
    }
    if ![turn.agent, turn.operator, turn.cause]
        .iter()
        .all(|v| is_zod_uuid(v))
    {
        return Ok(Err(DenyWhy::NoTurn));
    }
    let lease: Option<(String, String, String, Option<String>)> = sqlx::query_as(LEASE_SQL)
        .bind(turn.agent)
        .bind(turn.cause)
        .bind(turn.operator)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((lease, channel, thread, work)) = lease else {
        return Ok(Err(DenyWhy::NoTurn));
    };
    let Some((delegate, grantor)) = delegated(conn, turn.agent).await? else {
        return Ok(Err(DenyWhy::NotDelegate));
    };
    let basis = Basis {
        agent: turn.agent.to_owned(),
        delegate,
        granted_by: grantor.id.clone(),
        channel,
        thread,
        cause: turn.cause.to_owned(),
    };
    Ok(Ok(Stand {
        grantor,
        basis,
        lease,
        work,
    }))
}

/// 지정한 사람의 요청에서 이어진 턴이 아니면 그 까닭.
async fn unasked(
    conn: &mut PgConnection,
    turn: &Turn<'_>,
    s: &Stand,
) -> sqlx::Result<Option<CardWhy>> {
    let basis = &s.basis;
    let by_work = match &s.work {
        None => false,
        Some(w) => rooted(conn, w, turn.agent, &mut Seen::default())
            .await?
            .is_ok_and(|r| {
                r.requester == basis.granted_by && r.owners.iter().all(|o| *o == basis.granted_by)
            }),
    };
    if !by_work || !asked(conn, turn, &basis.granted_by).await? {
        return Ok(Some(CardWhy::NotAsked));
    }
    let others: Option<Option<bool>> = sqlx::query_scalar(OTHERS_SQL)
        .bind(&s.lease)
        .bind(&basis.granted_by)
        .fetch_optional(&mut *conn)
        .await?;
    Ok((others.flatten() != Some(false)).then_some(CardWhy::OthersSpoke))
}

/// 판정. 설정을 쓰는 트랜잭션의 연결로 부른다.
pub async fn judge(
    conn: &mut PgConnection,
    turn: &Turn<'_>,
    action: &Action<'_>,
) -> sqlx::Result<Verdict> {
    let s = match stand(conn, turn).await? {
        Err(d) => return Ok(Verdict::Deny(d)),
        Ok(s) => s,
    };
    let own = match check(conn, turn.agent, &s.grantor, action).await? {
        Err(d) => return Ok(Verdict::Deny(d)),
        Ok(w) => w,
    };
    // 변경 자체가 카드감이어도 누가 시킨 일인지는 따로 본다 — 승인하는 사람이 알아야 한다.
    let whys: Vec<CardWhy> = own
        .into_iter()
        .chain(unasked(conn, turn, &s).await?)
        .collect();
    Ok(match whys.is_empty() {
        true => Verdict::Apply(s.basis),
        false => Verdict::Card(s.basis, whys),
    })
}

/// 카드에서 승인한 변경의 판정. 턴은 이미 끝났을 수 있으므로 보지 않고, 나머지는 지금 값으로 다시 본다: 켜져 있나, 카드를 세울 때의
/// **그** 지정이 살아 있나, 대상이 있나, 지정한 사람이 지금도 할 수 있나. 되면 이 일 자체가 카드감인 까닭을 준다.
/// `basis` 는 카드에 적어 둔 것이고, 승인한 사람이 `basis.granted_by` 인지는 부르는 쪽이 먼저 본다.
pub(crate) async fn approved(
    conn: &mut PgConnection,
    basis: &Basis,
    action: &Action<'_>,
) -> sqlx::Result<Result<Vec<CardWhy>, DenyWhy>> {
    if !on() {
        return Ok(Err(DenyWhy::Off));
    }
    match delegated(conn, &basis.agent).await? {
        Some((id, grantor)) if id == basis.delegate && grantor.id == basis.granted_by => {
            check(conn, &basis.agent, &grantor, action).await
        }
        _ => Ok(Err(DenyWhy::NotDelegate)),
    }
}

/// 지금 턴의 근거 — 지정과 지정한 사람. 무엇을 할 수 있는지는 보지 않는다.
pub(crate) async fn ground(
    conn: &mut PgConnection,
    turn: &Turn<'_>,
) -> sqlx::Result<Result<Basis, DenyWhy>> {
    Ok(stand(conn, turn).await?.map(|s| s.basis))
}

/// 카드를 세울 때의 지정이 아직 살아 있나. 지정 줄을 잠근다.
pub(crate) async fn still(conn: &mut PgConnection, basis: &Basis) -> sqlx::Result<bool> {
    let now = delegated(conn, &basis.agent).await?;
    Ok(now.is_some_and(|(id, g)| id == basis.delegate && g.id == basis.granted_by))
}

impl CardWhy {
    /// 변경 자체가 아니라 부른 턴 때문에 카드로 갔나. 승인할 때는 턴을 다시 보지 않는다.
    pub(crate) const fn is_about_turn(self) -> bool {
        matches!(self, CardWhy::NotAsked | CardWhy::OthersSpoke)
    }
}

/// 설정을 읽어도 되나 — 바꿀 때와 같이 지정·살아 있는 턴·지정한 사람의 요청을 본다. 되면 지정한 사람을 준다.
pub(crate) async fn reader(
    conn: &mut PgConnection,
    turn: &Turn<'_>,
) -> sqlx::Result<Result<Account, &'static str>> {
    let s = match stand(conn, turn).await? {
        Err(d) => return Ok(Err(d.code())),
        Ok(s) => s,
    };
    Ok(match unasked(conn, turn, &s).await? {
        Some(w) => Err(w.code()),
        None => Ok(s.grantor),
    })
}

/// 지금 턴이 선 채널과 스레드 머리. 살아 있는 임대가 없으면 `None`.
pub(crate) async fn place(
    conn: &mut PgConnection,
    turn: &Turn<'_>,
) -> sqlx::Result<Option<(String, String)>> {
    if ![turn.agent, turn.operator, turn.cause]
        .iter()
        .all(|v| is_zod_uuid(v))
    {
        return Ok(None);
    }
    let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(LEASE_SQL)
        .bind(turn.agent)
        .bind(turn.cause)
        .bind(turn.operator)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(_, channel, thread, _)| (channel, thread)))
}

#[cfg(test)]
mod tests {
    use super::super::wake_origin::WakeOrigin;
    use super::*;

    fn hop(origins: &[&str], author: &str) -> Hop {
        let o = (!origins.is_empty()).then(|| origins.iter().map(|o| (*o).to_owned()).collect());
        (o, author.into(), Some("up".into()), Some("p".into()), true)
    }

    #[test]
    fn only_posts_relays_and_direct_answers_lead_back_to_the_person() {
        for o in WakeOrigin::ALL {
            let got = step("bot", "p", hop(&[o.as_str()], "bot"));
            let up = Step::Up("bot".into(), "up".into());
            let want = match o {
                WakeOrigin::AgentCall
                | WakeOrigin::Delegation
                | WakeOrigin::DelegationDone
                | WakeOrigin::DelegationUpdate
                | WakeOrigin::AskAnswered => up,
                _ => Step::No,
            };
            assert_eq!(got, want, "{o:?}");
            let person = step("bot", "p", hop(&[o.as_str()], "p"));
            let posted = matches!(
                o,
                WakeOrigin::HumanPost | WakeOrigin::HumanReply | WakeOrigin::MessageEdit
            );
            assert_eq!(person == Step::Asked, posted, "{o:?}");
        }
    }

    #[test]
    fn unknown_or_mixed_origins_do_not_count() {
        for o in [
            &[][..],
            &["unrecorded"],
            &["human_post", "scheduled"],
            &["delegation", "automation"],
        ] {
            assert_eq!(step("bot", "p", hop(o, "p")), Step::No, "{o:?}");
        }
    }

    #[test]
    fn an_answer_counts_only_when_the_person_picked_it_on_the_agents_own_card() {
        let base = || hop(&["ask_answered"], "bot");
        let mut other = base();
        other.3 = Some("q".into());
        let mut bulk = base();
        bulk.4 = false;
        let mut no_cause = base();
        no_cause.2 = None;
        for h in [other, bulk, no_cause, hop(&["ask_answered"], "else")] {
            assert_eq!(step("bot", "p", h), Step::No);
        }
    }
}
