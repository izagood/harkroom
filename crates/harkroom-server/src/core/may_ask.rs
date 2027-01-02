//! 이 사람이 **지금도** 이 에이전트에게 시켜도 되나 — 공통 판정기의 [`Asker::may_ask`] 를 채우는 한 자리. 아직 부르는 곳이 없다.
//!
//! | 에이전트 | 시켜도 되는 사람 |
//! |---|---|
//! | 역할 없음 · 개인 비서 | 소유자, 소유자가 작업 단계([`WORK`]) 이상으로 허용한 사람 |
//! | 팀 에이전트 | 소유자, 역할에 적힌 사람 묶음의 팀원 가운데 지금 허용받은 사람. 단계는 역할이 작업으로 올린다 — 소유자가 이름을 적은 줄이 있으면 그 줄의 단계를 따른다 |
//! | 역할이 멈춤 | 소유자 |
//!
//! - 허용과 단계는 `agent_use_relation`(275)의 답만 쓴다. 옛 범위로 부르는 사람·채널 멤버·누구나는 조사 단계라 들지 않는다.
//! - 게스트는 이름을 적어 허용했어도, 소유자여도 들지 않는다. 사람 계정이 아니거나 꺼졌거나 지워졌어도 같다.
//! - 넘어온 일([`of_work`])은 뿌리를 시킨 사람을 사슬의 **담당마다**, 그 일이 선 채널과 뿌리의 채널 **둘 다**에서 본다. 하나라도
//!   아니면 아니다 — 거쳐 온 에이전트가 범위를 넓히지 못한다.
//! - 연결은 답과 따로 본다([`MayAsk::connector`]): 소유자이거나, 그 연결을 적은 줄이 작업 단계 이상인 사람만. 역할이 올린 단계는 연결에 쓰지 않는다.
//! - 답을 간직하지 않는다. 문을 열 때마다 다시 부른다. 사실은 한 문장으로 읽어 서로 다른 때의 것이 섞이지 않는다.
//! - 읽지 못하면 오류를 돌려준다. 부르는 쪽은 닫는다.
use super::agent_role::role_stopped;
use super::auth_work_shadow::{Closed, Seen, rooted};
use super::use_relation::Relation;
use harkroom_proto::judge::{AccountId, Asker, YesNo};
use sqlx::PgConnection;

/// 관계 함수가 읽는 표([`super::use_relation::RELATION_PRIVILEGES`])와 일의 사슬이 읽는 표
/// ([`super::auth_work_shadow::SHADOW_PRIVILEGES`]) 말고 더 읽는 것.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("agent_role", "SELECT"),
    ("handle_group", "SELECT"),
    ("handle_group_member", "SELECT"),
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
];

/// 「시킨 일」로 치는 가장 낮은 단계.
pub const WORK: i16 = 2;

/// 아닌 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 살아 있는 사람 계정이 아니다.
    NotPerson,
    Guest,
    /// 에이전트가 꺼졌거나 지워졌다.
    AgentOff,
    /// 맡긴 역할이 멈췄고 소유자가 아니다.
    RoleStopped,
    /// 팀 에이전트인데 팀원이 아니다.
    NotMember,
    /// 허용받지 않았다.
    NotAllowed,
    /// 허용은 받았지만 작업 단계보다 낮다.
    LowStage,
}

/// 에이전트 하나를 채널 하나에서 본 답.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    agent: String,
    person: Option<Person>,
    relation: Relation,
    role: Role,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Person {
    Member,
    Guest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    None,
    Stopped,
    Personal,
    Team { member: bool },
}

impl Look {
    fn owner(&self) -> bool {
        self.relation.relation == "owner"
    }

    fn why(&self) -> Option<Why> {
        match self.person {
            None => return Some(Why::NotPerson),
            Some(Person::Guest) => return Some(Why::Guest),
            Some(Person::Member) => {}
        }
        if self.relation.off() {
            return Some(Why::AgentOff);
        }
        if self.owner() {
            return None;
        }
        match self.role {
            Role::Stopped => return Some(Why::RoleStopped),
            Role::Team { member: false } => return Some(Why::NotMember),
            Role::Team { member: true } | Role::Personal | Role::None => {}
        }
        if self.relation.relation != "allowed" {
            return Some(Why::NotAllowed);
        }
        // 팀원의 단계는 역할이 올린다. 이 사람을 적은 줄이 있으면 그 줄의 단계가 먼저다.
        let raised =
            matches!(self.role, Role::Team { member: true }) && self.relation.reason != "person";
        (!raised && self.relation.stage < WORK).then_some(Why::LowStage)
    }
}

/// 답 하나. 읽은 때의 것이다.
#[derive(Debug, Clone, PartialEq)]
pub struct MayAsk {
    agent: String,
    looks: Vec<Look>,
}

impl MayAsk {
    /// 아니면 그 까닭. 본 것이 없어도 아니다.
    pub fn why(&self) -> Option<Why> {
        if self.looks.is_empty() {
            return Some(Why::NotAllowed);
        }
        self.looks.iter().find_map(Look::why)
    }

    pub fn yes_no(&self) -> YesNo {
        match self.why() {
            None => YesNo::Yes,
            Some(_) => YesNo::No,
        }
    }

    /// 이 에이전트의 연결 `id` 를 이 사람이 시킨 일에 써도 되나. 에이전트가 그 연결을 가졌는지는 부르는 쪽이 따로 본다.
    pub fn connector(&self, id: &str) -> bool {
        let mut own = self
            .looks
            .iter()
            .filter(|l| l.agent == self.agent)
            .peekable();
        self.why().is_none()
            && own.peek().is_some()
            && own.all(|l| {
                l.owner()
                    || (l.relation.stage >= WORK
                        && l.relation.items.as_ref().is_some_and(|i| {
                            i["apis"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|x| x == id))
                        }))
            })
    }
}

/// 사람 `$1` 을 에이전트 `$2[i]`·채널 `$3[i]`(빈 글자면 채널 없음)마다 본다.
const LOOK_SQL: &str = concat!(
    "select x.agent, h.role, u.relation, u.stage, u.items::text, u.grant_id::text, u.reason, \
            case when r.id is null then 'none' when (",
    role_stopped!(),
    ") is not null then 'stopped' else r.kind end, \
            exists (select 1 from handle_group_member m where m.group_id = r.group_id and m.account_id = $1::uuid) \
       from unnest($2::text[], $3::text[]) x(agent, channel) \
       cross join lateral agent_use_relation(x.agent::uuid, $1::uuid, nullif(x.channel, '')::uuid) u \
       left join account h on h.id = $1::uuid and h.kind = 'human' and h.deleted_at is null and h.disabled_at is null \
       left join agent_role r on r.agent_id = x.agent::uuid and r.closed_at is null \
       left join agent_config c on c.account_id = r.agent_id \
       left join account g on g.id = r.granted_by"
);

type Row = (
    String,
    Option<String>,
    String,
    i16,
    Option<String>,
    Option<String>,
    String,
    String,
    bool,
);

/// 일 `$1` 의 사슬에서 볼 것 — 담당마다 그 일이 선 채널과 뿌리의 채널.
const PAIRS_SQL: &str = "with recursive up as (\
       select k.id, k.parent_id, k.assignee_account_id, k.channel_id from auth_work k where k.id = $1::uuid \
       union \
       select p.id, p.parent_id, p.assignee_account_id, p.channel_id from up join auth_work p on p.id = up.parent_id) \
     select up.assignee_account_id::text, up.channel_id::text from up \
     union select up.assignee_account_id::text, r.channel_id::text from up join up r on r.parent_id is null";

async fn look(
    conn: &mut PgConnection,
    person: &str,
    agent: &str,
    pairs: Vec<(String, String)>,
) -> sqlx::Result<MayAsk> {
    let (agents, channels): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    let rows: Vec<Row> = sqlx::query_as(LOOK_SQL)
        .bind(person)
        .bind(&agents)
        .bind(&channels)
        .fetch_all(conn)
        .await?;
    let looks = rows
        .into_iter()
        .map(
            |(agent, person, relation, stage, items, grant_id, reason, role, member)| Look {
                agent,
                person: person.map(|r| match r.as_str() {
                    "guest" => Person::Guest,
                    _ => Person::Member,
                }),
                relation: Relation {
                    relation,
                    stage,
                    items: items.and_then(|t| serde_json::from_str(&t).ok()),
                    grant_id,
                    reason,
                },
                role: match role.as_str() {
                    "none" => Role::None,
                    "personal" => Role::Personal,
                    "team" => Role::Team { member },
                    _ => Role::Stopped,
                },
            },
        )
        .collect();
    Ok(MayAsk {
        agent: agent.to_owned(),
        looks,
    })
}

/// `person` 이 `channel` 에서 `agent` 에게 바로 시킬 때.
pub async fn direct(
    conn: &mut PgConnection,
    person: &str,
    agent: &str,
    channel: Option<&str>,
) -> sqlx::Result<MayAsk> {
    let pair = (agent.to_owned(), channel.unwrap_or_default().to_owned());
    look(conn, person, agent, vec![pair]).await
}

/// 권한용 일 `work` 을 맡은 `agent` — 뿌리를 시킨 사람과 그 답. 사슬이 온전하지 않거나 멈췄으면 그 까닭이다.
pub async fn of_work(
    conn: &mut PgConnection,
    work: &str,
    agent: &str,
) -> sqlx::Result<Result<(Asker, MayAsk), Closed>> {
    let root = match rooted(conn, work, agent, &mut Seen::default()).await? {
        Ok(r) => r,
        Err(c) => return Ok(Err(c)),
    };
    let pairs = sqlx::query_as(PAIRS_SQL)
        .bind(work)
        .fetch_all(&mut *conn)
        .await?;
    let may = look(conn, &root.requester, agent, pairs).await?;
    let Ok(id) = AccountId::new(&root.requester) else {
        return Ok(Err(Closed::RequesterGone));
    };
    let asker = Asker {
        id,
        may_ask: may.yes_no(),
    };
    Ok(Ok((asker, may)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn seen(relation: &str, stage: i16, reason: &str, role: Role) -> Look {
        Look {
            agent: "a".into(),
            person: Some(Person::Member),
            relation: Relation {
                relation: relation.into(),
                stage,
                items: (relation != "owner").then(|| json!({ "apis": ["c1"] })),
                grant_id: None,
                reason: reason.into(),
            },
            role,
        }
    }

    fn of(looks: Vec<Look>) -> MayAsk {
        MayAsk {
            agent: "a".into(),
            looks,
        }
    }

    #[test]
    fn one_no_closes_the_whole_chain() {
        let yes = seen("owner", 3, "owner", Role::None);
        let mut other = seen("allowed", 1, "anyone", Role::None);
        other.agent = "b".into();
        assert_eq!(of(vec![yes.clone()]).yes_no(), YesNo::Yes);
        let both = of(vec![yes, other]);
        assert_eq!(both.why(), Some(Why::LowStage));
        assert!(!both.connector("c1"));
        assert_eq!(of(vec![]).yes_no(), YesNo::No);
    }

    #[test]
    fn unknown_words_do_not_allow() {
        for r in ["", "none", "delegate", "OWNER", "other"] {
            let l = seen(r, 3, "x", Role::Personal);
            assert_eq!(l.why(), Some(Why::NotAllowed), "{r}");
            let l = seen(r, 3, "x", Role::Team { member: true });
            assert_eq!(l.why(), Some(Why::NotAllowed), "{r}");
        }
    }

    #[test]
    fn a_connector_needs_its_own_permission() {
        let named = of(vec![seen("allowed", 2, "person", Role::None)]);
        assert!(named.connector("c1") && !named.connector("c2"));
        let team = Role::Team { member: true };
        for (stage, open) in [(1, false), (2, true), (3, true)] {
            let member = of(vec![seen("allowed", stage, "group", team)]);
            assert_eq!(member.yes_no(), YesNo::Yes, "{stage}");
            assert_eq!(member.connector("c1"), open, "{stage}");
            assert!(!member.connector("c2"), "{stage}");
        }
        assert!(of(vec![seen("owner", 3, "owner", Role::None)]).connector("c2"));
    }
}
