//! 허락의 근거. 넷 중 하나가 꼭 있어야 허락이 만들어진다.

use super::door::{Closed, DoorRefused, Doors};
use super::id::{AccountId, ApprovalId, MandateLineId, RoleId, RootId, WorkId};
use super::state;
use super::verdict::{Pin, PinRefused, PinSpec, Pinned};
use serde::{Deserialize, Serialize};

/// 허락의 근거.
///
/// 「읽지 못함」·「모르겠음」([`super::Unsure`])은 근거가 아니다.
///
/// JSON 에서 바로 읽지 못한다:
/// ```compile_fail,E0277
/// let _: harkroom_proto::judge::Basis = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Basis {
    /// 사람이 누른 카드.
    Approval(Approval),
    /// 위임장의 한 줄.
    Mandate { line: MandateLineId },
    /// 프로그램에 든 고정 목록의 한 줄.
    Policy { line: PolicyLine, version: u32 },
    /// 시켜도 되는 사람이 시킨 일이거나, 사람이 맡긴 역할 안의 일.
    Asked(Asked),
}

/// 위임장의 줄 하나를 근거로 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MandateLine {
    pub id: MandateLineId,
}

/// 정책 줄 목록의 판. 줄을 더하거나 뜻을 바꾸면 올린다.
pub const POLICY_VERSION: u32 = 1;

/// 근거로 쓸 수 있는 정책 줄의 전부. 늘 상자 안까지만 허락하고 문을 열지 못한다.
///
/// 읽지 못한 셸 명령에 거는 줄은 두지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyLine {
    TurnDirRead,
    TurnDirWrite,
    HarkroomMcp,
    /// 러너가 깐 스킬. 이름이 아니라 실제 경로로 확인한 것.
    RunnerSkill,
}

/* ───────────── 시킨 일 ───────────── */

/// 역할의 한 판. 고치면 판이 달라지므로 id 만으로는 어느 범위였는지 모른다.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleRef {
    pub id: RoleId,
    pub version: u32,
}

/// 일이 무엇으로 시작됐나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Root {
    /// 사람이 시킨 일.
    Work { id: RootId, work: WorkId },
    /// 에이전트가 맡은 역할로 스스로 시작한 일.
    Role { id: RootId, role: RoleRef },
    /// 이어진 기록이 끊겨 뿌리를 모른다.
    Unrecorded {},
}

state! {
    /// 이 일에 바깥 사람의 글이 섞였나.
    ///
    /// 칸이 없으면 읽기를 거절한다. 모르는 값은 [`Outside::Unknown`] 이고, 있는 것과 같게 다룬다.
    Outside {
        No = "no",
        Yes = "yes",
    } else Unknown
}

impl Outside {
    /// 처음 보는 곳에 연결하기 전에 물어야 하나.
    pub fn asks_before_new_host(self) -> bool {
        self != Self::No
    }
}

state! {
    /// 서버가 확인한 예/아니오. 모르면 아니오로 다룬다.
    YesNo {
        Yes = "yes",
        No = "no",
    } else Unknown
}

/// 시킨 사람. 역할로 시작한 일이면 그 역할을 맡긴 사람이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Asker {
    pub id: AccountId,
    /// 지금도 이 에이전트에게 시켜도 되는 사람인가.
    pub may_ask: YesNo,
}

state! {
    /// 이 일이 어떻게 이 턴에 왔나.
    ///
    /// 칸이 없으면 읽기를 거절한다. 거쳐 온 역할이 없다는 것만으로는 곧장 온 일인지 알 수 없다 —
    /// 역할 없는 에이전트가 넘겼거나 기록이 끊겨도 [`Handed::roles`] 는 빈다.
    Via {
        /// 다른 에이전트를 거치지 않은 것을 서버가 확인했다.
        Direct = "direct",
        /// 다른 에이전트가 넘겼다.
        Agent = "agent",
    } else Unknown
}

/// 다른 에이전트를 거쳐 온 길.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handed {
    pub via: Via,
    /// 넘겨 온 역할들. 처음 시작한 쪽부터 차례대로. 비었다고 곧장 온 일로 읽지 않는다([`Via`]).
    pub roles: Vec<RoleRef>,
    /// 받는 에이전트의 사람이 이 길로 넘어온 일을 받기로 골랐나. 고르기 전이면 `no` 다.
    pub accepted: YesNo,
}

/// 서버가 턴의 뿌리에서 읽어 준 사실. 아직 근거가 아니다 — [`Asked::from_server`] 를 지나야 한다.
///
/// 모든 칸이 필수다. 빠진 칸을 채워 주는 기본값이 없다:
/// ```compile_fail,E0063
/// use harkroom_proto::judge::{RootFacts, Root, Handed, Via, YesNo, Asker, AccountId};
/// let id = AccountId::new("11111111-1111-4111-8111-111111111111").unwrap();
/// let _ = RootFacts {
///     agent: id.clone(),
///     root: Root::Unrecorded {},
///     by: Asker { id, may_ask: YesNo::Yes },
///     judged_role: None,
///     handed: Handed { via: Via::Direct, roles: vec![], accepted: YesNo::No },
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RootFacts {
    /// 이 답이 가리키는 에이전트. 「시켜도 되는 사람」은 에이전트마다 다르다.
    pub agent: AccountId,
    pub root: Root,
    pub by: Asker,
    /// 이 판정에 쓴 역할(이 에이전트의 것). 사람이 시킨 일이면 없다. 칸 자체는 꼭 있어야 한다(`null`).
    #[serde(deserialize_with = "present")]
    pub judged_role: Option<RoleRef>,
    pub handed: Handed,
    pub outside: Outside,
}

/// 없어도 되는 값이지만 칸은 꼭 있어야 한다 — 빠뜨린 것과 「없음」을 가른다.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

/// 「시킨 일」이 아닌 까닭. 닫힌 상자까지만 되고 새 문은 카드다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotAsked {
    /// 이 에이전트에게 시켜도 되는 사람이 아니거나 모른다.
    AskerMayNot,
    /// 역할로 도는 일인데 판정에 쓴 역할이 없다.
    NoRole,
    /// 넘어온 일을 받기로 고르지 않았다.
    HandedNotAccepted,
    /// 적힌 길이 서로 어긋난다 — 처음 시작한 역할이나 판정한 역할, 거쳐 왔다는 표시와 역할 목록이 맞지 않는다.
    PathBroken,
    /// 거쳐 왔는지 모르거나, 뿌리를 모르는데 다른 에이전트를 거쳐 왔다. 처음 시작한 역할을 확인할 수 없다.
    StartUnknown,
}

/// 확인을 마친 「시킨 일」.
///
/// 칸을 직접 채워 만들 수 없다:
/// ```compile_fail,E0451
/// use harkroom_proto::judge::{Asked, RootFacts};
/// fn forge(facts: RootFacts) -> Asked { Asked { facts } }
/// ```
///
/// 서버의 답을 확인해서만 만든다:
/// ```
/// use harkroom_proto::judge::{Asked, NotAsked, RootFacts};
/// fn check(facts: RootFacts) -> Result<Asked, NotAsked> { Asked::from_server(facts) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Asked {
    facts: RootFacts,
}

impl Asked {
    pub fn from_server(facts: RootFacts) -> Result<Self, NotAsked> {
        if facts.by.may_ask != YesNo::Yes {
            return Err(NotAsked::AskerMayNot);
        }
        let handed = &facts.handed;
        match &facts.root {
            // 사람이 시킨 일은 거쳐 온 길과 상관없이 그 사람으로 본다.
            Root::Work { .. } => {}
            Root::Role { role: start, .. } => {
                let judged = facts.judged_role.as_ref().ok_or(NotAsked::NoRole)?;
                match (handed.via, handed.roles.first()) {
                    (Via::Unknown, _) => return Err(NotAsked::StartUnknown),
                    // 곧장 시작한 일이면 시작한 역할이 곧 판정한 역할이다.
                    (Via::Direct, None) if judged == start => {}
                    (Via::Agent, Some(first)) if first == start => {
                        if handed.accepted != YesNo::Yes {
                            return Err(NotAsked::HandedNotAccepted);
                        }
                    }
                    (Via::Direct | Via::Agent, _) => return Err(NotAsked::PathBroken),
                }
            }
            Root::Unrecorded {} => {
                if facts.judged_role.is_none() {
                    return Err(NotAsked::NoRole);
                }
                match (handed.via, handed.roles.is_empty()) {
                    (Via::Direct, true) => {}
                    (Via::Direct, false) => return Err(NotAsked::PathBroken),
                    (Via::Agent | Via::Unknown, _) => return Err(NotAsked::StartUnknown),
                }
            }
        }
        Ok(Self { facts })
    }

    pub fn agent(&self) -> &AccountId {
        &self.facts.agent
    }

    pub fn by(&self) -> &AccountId {
        &self.facts.by.id
    }

    pub fn root(&self) -> &Root {
        &self.facts.root
    }

    /// 뿌리의 id. 기록이 끊겼으면 없다.
    pub fn root_id(&self) -> Option<&RootId> {
        match &self.facts.root {
            Root::Work { id, .. } | Root::Role { id, .. } => Some(id),
            Root::Unrecorded {} => None,
        }
    }

    pub fn judged_role(&self) -> Option<&RoleRef> {
        self.facts.judged_role.as_ref()
    }

    pub fn via(&self) -> Via {
        self.facts.handed.via
    }

    pub fn handed_roles(&self) -> &[RoleRef] {
        &self.facts.handed.roles
    }

    /// 바깥 글 표시. 뿌리를 모르면 서버가 「없음」이라고 적었어도 모르는 것으로 본다.
    pub fn outside(&self) -> Outside {
        match (&self.facts.root, self.facts.outside) {
            (Root::Unrecorded {}, Outside::No) => Outside::Unknown,
            (_, v) => v,
        }
    }
}

/* ───────────── 카드 승인 ───────────── */

/// 서버가 준 승인. 아직 근거가 아니다 — [`Approval::from_server`] 를 지나야 한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalFacts {
    pub id: ApprovalId,
    pub scope: ScopeSpec,
}

/// 카드가 허락한 범위(확인 전). 모르는 종류는 읽기를 거절한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ScopeSpec {
    /// 앞부분만 견주는 승인이나, 범위를 적지 않은 승인. 상자 안까지만.
    Box {},
    /// 카드에 적은 문만.
    Doors { doors: Vec<super::DoorSpec> },
    /// 카드에 적은, 글자까지 같은 명령 하나.
    Command { pin: PinSpec },
}

/// 카드가 허락한 범위.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovedScope {
    Box,
    Doors { doors: Doors },
    Command { pin: Pinned },
}

/// 사람이 누른 카드. 허락이 미치는 곳은 카드에 적힌 범위에서만 나온다.
///
/// ```compile_fail,E0451
/// use harkroom_proto::judge::{Approval, ApprovalId, ApprovedScope};
/// fn forge(id: ApprovalId) -> Approval { Approval { id, scope: ApprovedScope::Box } }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    id: ApprovalId,
    scope: ApprovedScope,
}

impl Approval {
    /// `closed` 는 이 기기에서 늘 닫힌 곳이다. 승인에 적혀 있어도 열지 않는다.
    pub fn from_server(facts: ApprovalFacts, closed: &Closed) -> Result<Self, PinRefused> {
        let scope = match facts.scope {
            ScopeSpec::Box {} => ApprovedScope::Box,
            ScopeSpec::Doors { doors } => ApprovedScope::Doors {
                doors: Doors::check(doors, closed).map_err(PinRefused::Door)?,
            },
            ScopeSpec::Command { pin } => ApprovedScope::Command {
                pin: Pinned::check(pin, closed)?,
            },
        };
        Ok(Self {
            id: facts.id,
            scope,
        })
    }

    pub fn id(&self) -> &ApprovalId {
        &self.id
    }

    pub fn scope(&self) -> &ApprovedScope {
        &self.scope
    }

    pub(super) fn reach(&self) -> (Doors, Pin) {
        match &self.scope {
            ApprovedScope::Box => (Doors::none(), Pin::None),
            ApprovedScope::Doors { doors } => (doors.clone(), Pin::None),
            ApprovedScope::Command { pin } => (pin.doors().clone(), Pin::Pinned(pin.clone())),
        }
    }
}

impl From<DoorRefused> for PinRefused {
    fn from(v: DoorRefused) -> Self {
        Self::Door(v)
    }
}
