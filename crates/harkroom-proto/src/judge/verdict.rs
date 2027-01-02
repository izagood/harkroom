//! 판정기의 답. 허락은 근거에서만 만들어지고, 허락이 미치는 곳은 근거가 정한다.

use super::ask::{Act, Ask, WrapperAct};
use super::basis::{Approval, Asked, Basis, MandateLine, POLICY_VERSION, PolicyLine};
use super::door::{Closed, Door, DoorRefused, DoorSpec, Doors};
use super::harkroom_tools;
use super::state;
use crate::protected_names::is_protected_path;
use serde::{Deserialize, Serialize};

/// 답 하나. 답은 이 프로그램 안에서 만들고, JSON 에서 읽지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Verdict {
    Allow(Box<Allow>),
    Deny {
        why: String,
        /// 대신 할 길. 없으면 없다고 적는다.
        instead: String,
    },
    AskHuman(CardDraft),
    Unsure {
        why: Unsure,
    },
}

/// 판단하지 못했다. 허락의 근거가 될 수 없다:
///
/// ```compile_fail,E0308
/// use harkroom_proto::judge::{Allow, Unsure};
/// let _ = Allow::approved(Unsure::Clear);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unsure {
    /// 명령을 읽지 못했다.
    Unread,
    /// 읽었고 걸리는 것은 없지만 허락할 근거도 없다.
    Clear,
}

/* ───────────── 허락 ───────────── */

/// 물음 하나에 대한 허락. 만드는 길은 근거마다 하나씩, 넷뿐이다. 다른 물음에는 쓰이지 않는다([`Allow::covers`]).
///
/// 근거를 빼면 컴파일되지 않는다:
/// ```compile_fail,E0061
/// use harkroom_proto::judge::{Allow, Ask, Doors};
/// fn no_basis(ask: &Ask) { let _ = Allow::asked(Doors::none(), ask); }
/// ```
///
/// 무엇에 대한 허락인지를 빼도 컴파일되지 않는다:
/// ```compile_fail,E0061
/// use harkroom_proto::judge::{Allow, PolicyLine};
/// let _ = Allow::policy(PolicyLine::TurnDirRead);
/// ```
///
/// 칸을 직접 채워 만들 수 없다:
/// ```compile_fail,E0451
/// use harkroom_proto::judge::{Allow, Ask, Basis, Reach};
/// fn forge(basis: Basis, reach: Reach, ask: Ask) -> Allow { Allow { basis, reach, ask } }
/// ```
///
/// JSON 에서 읽을 수 없다:
/// ```compile_fail,E0277
/// let _: harkroom_proto::judge::Allow = serde_json::from_str("{}").unwrap();
/// ```
///
/// 근거가 있으면 된다:
/// ```
/// use harkroom_proto::judge::{Allow, Approval, Ask, Asked, Doors, MandateLine, NeedsCard, PolicyLine};
/// fn by_card(a: Approval, ask: &Ask) -> Allow { Allow::approved(a, ask) }
/// fn by_mandate(l: MandateLine, ask: &Ask) -> Allow { Allow::mandated(l, ask) }
/// fn by_policy(ask: &Ask) -> Allow { Allow::policy(PolicyLine::TurnDirRead, ask) }
/// fn by_asker(a: Asked, ask: &Ask) -> Result<Allow, NeedsCard> { Allow::asked(a, Doors::none(), ask) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Allow {
    basis: Basis,
    reach: Reach,
    /// 이 허락이 답한 물음. 명령의 글자가 들어 있어 기록에는 싣지 않는다.
    #[serde(skip)]
    ask: Ask,
}

/// 허락이 미치는 곳. 늘 상자이고, 문과 고정이 있으면 그만큼만 더 열린다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reach {
    doors: Doors,
    pin: Pin,
}

impl Reach {
    /// 문도 고정도 없는 상자. 근거가 없는 명령이 도는 곳이다.
    pub(super) fn closed() -> Self {
        Self {
            doors: Doors::none(),
            pin: Pin::None,
        }
    }

    pub fn doors(&self) -> &Doors {
        &self.doors
    }

    pub fn pin(&self) -> &Pin {
        &self.pin
    }
}

/// 시킨 일이어도 카드가 서야 하는 문.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NeedsCard {
    /// 비밀은 카드로만 연다.
    Secret,
    /// 바깥 글이 섞였거나 섞였는지 모르는 일에서 처음 보는 곳.
    NewHostWithOutside,
    /// 읽기용이 아닌데 사람이 위험을 고르지 않았거나, 연결의 성질을 모른다.
    Connection,
}

impl Allow {
    /// 사람이 누른 카드. 미치는 곳은 카드에 적힌 그대로다 — 부르는 쪽이 고르지 못한다.
    pub fn approved(approval: Approval, ask: &Ask) -> Self {
        let (doors, pin) = approval.reach();
        Self {
            basis: Basis::Approval(approval),
            reach: Reach { doors, pin },
            ask: ask.clone(),
        }
    }

    /// 위임장의 줄. 상자 안까지만.
    pub fn mandated(line: MandateLine, ask: &Ask) -> Self {
        Self::closed_box(Basis::Mandate { line: line.id }, ask)
    }

    /// 정책 줄. 상자 안까지만.
    pub fn policy(line: PolicyLine, ask: &Ask) -> Self {
        Self::closed_box(
            Basis::Policy {
                line,
                version: POLICY_VERSION,
            },
            ask,
        )
    }

    /// 시킨 일. 필요한 문을 열되, 카드가 필요한 문이 하나라도 있으면 만들어지지 않는다.
    ///
    /// 되살릴 수 없거나 밖으로 나가거나 권한이 커지는 일인지는 여기서 보지 않는다 — 판정기가 먼저 가린다.
    pub fn asked(asked: Asked, doors: Doors, ask: &Ask) -> Result<Self, NeedsCard> {
        for door in doors.as_slice() {
            match door {
                Door::Secret(_) => return Err(NeedsCard::Secret),
                Door::Host(h) if h.seen().is_new() && asked.outside().asks_before_new_host() => {
                    return Err(NeedsCard::NewHostWithOutside);
                }
                Door::Connection(c) if !c.opens_without_card() => {
                    return Err(NeedsCard::Connection);
                }
                Door::Host(_) | Door::Connection(_) | Door::ReadPath(_) => {}
            }
        }
        Ok(Self {
            basis: Basis::Asked(asked),
            reach: Reach {
                doors,
                pin: Pin::None,
            },
            ask: ask.clone(),
        })
    }

    fn closed_box(basis: Basis, ask: &Ask) -> Self {
        Self {
            basis,
            reach: Reach::closed(),
            ask: ask.clone(),
        }
    }

    /// 이 허락이 이 물음에 답하나. 물음이 한 칸이라도 다르거나, 일이 근거가 미치는 곳을 넘으면 아니다.
    ///
    /// | 일 | 미치는 곳 |
    /// |---|---|
    /// | 셸 | 상자가 막는다. 고정한 명령이면 글자와 위치까지 같아야 한다 |
    /// | 읽기·찾기 | 작업 폴더 안, 그리고 읽기는 문으로 연 파일 |
    /// | 쓰기 | 작업 폴더 안. 보호하는 이름이 든 경로는 빼고([`is_protected_path`]) |
    /// | 보내기 | 문으로 연 목적지 |
    /// | MCP | 도구 표에 있는 하크룸 도구([`super::HARKROOM_TOOLS`]). 시킨 일이거나 그 정책 줄 |
    /// | 스킬 | 시킨 일이거나, 그것을 적은 정책 줄 |
    /// | 머지·push | 시킨 일 |
    /// | API | 시킨 일이나 카드가 연, 같은 연결의 문 |
    /// | 비밀 | 그 비밀을 적은 카드 |
    /// | 모르는 도구 | 없음 |
    pub fn covers(&self, ask: &Ask) -> bool {
        self.ask == *ask && self.names(&ask.act) && self.reaches(ask)
    }

    /// 근거가 이 종류의 일을 가리키나.
    fn names(&self, act: &Act) -> bool {
        match (&self.basis, act) {
            // 셸은 어느 근거로든 상자 안에서 돈다.
            (_, Act::Shell(_)) => true,
            (_, Act::Unknown { .. }) => false,
            (Basis::Asked(_), Act::Mcp { server, tool }) => harkroom_tools::listed(server, tool),
            (Basis::Asked(_), _) => true,
            (Basis::Policy { line, .. }, _) => match line {
                PolicyLine::TurnDirRead => matches!(act, Act::Read { .. } | Act::Search { .. }),
                PolicyLine::TurnDirWrite => matches!(act, Act::Write { .. }),
                PolicyLine::HarkroomMcp => {
                    matches!(act, Act::Mcp { server, tool } if harkroom_tools::listed(server, tool))
                }
                PolicyLine::RunnerSkill => matches!(act, Act::Delegate { .. }),
            },
            (
                Basis::Approval(_) | Basis::Mandate { .. },
                Act::Read { .. } | Act::Write { .. } | Act::Search { .. } | Act::Send { .. },
            ) => true,
            // 카드에는 연결과 비밀을 문으로 적는다.
            (
                Basis::Approval(_),
                Act::Wrapper {
                    act: WrapperAct::Api { .. } | WrapperAct::Secret { .. },
                },
            ) => true,
            // 카드와 위임장에는 아직 이 일들을 적는 칸이 없다.
            (
                Basis::Approval(_) | Basis::Mandate { .. },
                Act::Mcp { .. } | Act::Delegate { .. } | Act::Wrapper { .. },
            ) => false,
        }
    }

    /// 일이 허락이 미치는 곳 안에 있나.
    fn reaches(&self, ask: &Ask) -> bool {
        if let Pin::Pinned(p) = &self.reach.pin {
            return matches!(&ask.act, Act::Shell(s) if s.line == p.command)
                && ask.place == p.place;
        }
        let doors = self.reach.doors.as_slice();
        let inside = |path: &str| under(path, &ask.turn_dir).is_some();
        let writable =
            |path: &str| under(path, &ask.turn_dir).is_some_and(|rest| !is_protected_path(rest));
        let open = |path: &str| {
            doors
                .iter()
                .any(|d| matches!(d, Door::ReadPath(r) if r.as_str() == path))
        };
        match &ask.act {
            Act::Read { paths } => !paths.is_empty() && paths.iter().all(|p| inside(p) || open(p)),
            Act::Write { paths } => !paths.is_empty() && paths.iter().all(|p| writable(p)),
            Act::Search { root } => inside(root),
            // 포트를 적는 칸이 없어 https 의 포트로 본다.
            Act::Send { host, .. } => doors.iter().any(|d| {
                matches!(d, Door::Host(h) if h.port() == 443 && h.name().eq_ignore_ascii_case(host))
            }),
            Act::Wrapper { act } => match act {
                WrapperAct::Api {
                    connection,
                    version,
                    ..
                } => doors.iter().any(|d| {
                    matches!(d, Door::Connection(c) if c.id == *connection && c.version == *version)
                }),
                WrapperAct::Secret { id, version } => doors.iter().any(
                    |d| matches!(d, Door::Secret(s) if s.id == *id && s.version == *version),
                ),
                WrapperAct::Merge { .. } | WrapperAct::Push { .. } => true,
            },
            Act::Shell(_) | Act::Mcp { .. } | Act::Delegate { .. } | Act::Unknown { .. } => true,
        }
    }

    pub fn basis(&self) -> &Basis {
        &self.basis
    }

    pub fn reach(&self) -> &Reach {
        &self.reach
    }
}

/* ───────────── 카드로 승인된 명령 ───────────── */

/// SHA-256 이나 HMAC-SHA-256 의 소문자 16진수 64자.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest(String);

impl TryFrom<String> for Digest {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(s))
        } else {
            Err("not a sha-256 hex digest")
        }
    }
}

impl From<Digest> for String {
    fn from(v: Digest) -> String {
        v.0
    }
}

state! {
    /// 카드를 만들 때 본, 링크를 따라가지 않은 종류.
    FileKind {
        /// 보통 파일. 소켓·장치·파이프는 여기 들지 않는다.
        File = "file",
        Dir = "dir",
        Link = "link",
    } else Unknown
}

/// 카드에 적은 로그인 파일(확인 전).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginSpec {
    pub path: String,
    pub file: FileKind,
    /// 이 기기의 오퍼레이터만 가진 열쇠를 섞은 값. 이 값으로 내용을 짐작하지 못한다.
    pub digest: Digest,
}

/// 카드에 적은 로그인 파일 하나. 폴더는 담기지 않는다.
///
/// ```compile_fail,E0451
/// use harkroom_proto::judge::{Digest, LoginFile};
/// fn forge(digest: Digest) -> LoginFile { LoginFile { path: "/home/u/.kube".into(), digest } }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoginFile {
    path: String,
    digest: Digest,
}

impl LoginFile {
    pub fn check(spec: LoginSpec, closed: &Closed) -> Result<Self, PinRefused> {
        if spec.file != FileKind::File {
            return Err(PinRefused::LoginNotFile);
        }
        Ok(Self {
            path: closed.check_login(&spec.path)?,
            digest: spec.digest,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn digest(&self) -> &Digest {
        &self.digest
    }
}

/// 카드에 적은 명령 하나(확인 전). 문·로그인·결과는 적지 않으면 비어 있다 — 네트워크도 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PinSpec {
    /// 글자까지 같은 명령.
    pub command: String,
    /// 링크를 푼 실제 위치.
    pub place: String,
    /// 보이는 파일 목록 전체(경로·종류·실행 권한·내용)의 해시.
    pub files_digest: Digest,
    #[serde(default)]
    pub doors: Vec<DoorSpec>,
    #[serde(default)]
    pub logins: Vec<LoginSpec>,
    /// 되가져올 결과. 작업 폴더 기준 경로.
    #[serde(default)]
    pub results: Vec<String>,
}

/// 카드에 적은 것으로 쓸 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", content = "why", rename_all = "camelCase")]
pub enum PinRefused {
    Door(DoorRefused),
    /// 명령이 비었거나 읽을 수 없는 글자가 들었다.
    BadCommand,
    BadPlace,
    /// 로그인 칸에는 파일 하나만 적는다. 폴더·링크·모르는 종류는 받지 않는다.
    LoginNotFile,
    /// 결과는 작업 폴더 안의 상대 경로여야 한다.
    BadResult,
}

/// 카드로 승인된 명령. 적힌 것이 하나라도 다르면 이 승인이 아니다.
///
/// ```compile_fail,E0451
/// use harkroom_proto::judge::{Pinned, PinSpec};
/// fn forge(p: Pinned) -> Pinned { Pinned { command: "other".into(), ..p } }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pinned {
    command: String,
    place: String,
    files_digest: Digest,
    doors: Doors,
    logins: Vec<LoginFile>,
    results: Vec<String>,
}

/// 명령이 고정돼 있나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Pin {
    /// 작업 폴더에서 바로 돈다.
    None,
    /// 카드에 적은 파일의 사본에서만 돈다.
    Pinned(Pinned),
}

impl Pinned {
    pub fn check(spec: PinSpec, closed: &Closed) -> Result<Self, PinRefused> {
        if spec.command.trim().is_empty() || spec.command.contains('\0') {
            return Err(PinRefused::BadCommand);
        }
        if !spec.place.starts_with('/') || !plain(&spec.place[1..]) {
            return Err(PinRefused::BadPlace);
        }
        if !spec.results.iter().all(|r| plain(r)) {
            return Err(PinRefused::BadResult);
        }
        Ok(Self {
            command: spec.command,
            place: spec.place,
            files_digest: spec.files_digest,
            doors: Doors::check(spec.doors, closed)?,
            logins: spec
                .logins
                .into_iter()
                .map(|l| LoginFile::check(l, closed))
                .collect::<Result<_, _>>()?,
            results: spec.results,
        })
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn place(&self) -> &str {
        &self.place
    }

    pub fn files_digest(&self) -> &Digest {
        &self.files_digest
    }

    pub fn doors(&self) -> &Doors {
        &self.doors
    }

    pub fn logins(&self) -> &[LoginFile] {
        &self.logins
    }

    pub fn results(&self) -> &[String] {
        &self.results
    }
}

/// 비지 않았고 `.`·`..`·빈 조각이 없는 상대 경로.
fn plain(path: &str) -> bool {
    !path.contains('\0') && path.split('/').all(|c| !matches!(c, "" | "." | ".."))
}

/// `path` 가 `dir` 이거나 그 안이면 `dir` 아래의 나머지. 둘 다 `.`·`..` 가 없는 절대 경로여야 한다.
fn under<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let absolute = |p: &str| p.strip_prefix('/').is_some_and(plain);
    if !absolute(path) || !absolute(dir) {
        return None;
    }
    path.strip_prefix(dir)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/* ───────────── 카드 ───────────── */

/// 세울 카드의 초안.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CardDraft {
    pub why: CardWhy,
    pub text: String,
}

/// 묻는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CardWhy {
    /// 되살릴 수 없다.
    Irreversible,
    /// 밖으로 나간다.
    SendsOut,
    /// 권한이 커진다.
    WidensPower,
    /// 시킨 일이 아닌데 새 문이 필요하다.
    NotAsked,
    Secret,
    NewHostWithOutside,
    Connection,
}

impl CardWhy {
    /// 기록에 쓰는 이름.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Irreversible => "irreversible",
            Self::SendsOut => "sends_out",
            Self::WidensPower => "widens_power",
            Self::NotAsked => "not_asked",
            Self::Secret => "secret",
            Self::NewHostWithOutside => "new_host_with_outside",
            Self::Connection => "connection",
        }
    }
}

impl From<NeedsCard> for CardWhy {
    fn from(v: NeedsCard) -> Self {
        match v {
            NeedsCard::Secret => Self::Secret,
            NeedsCard::NewHostWithOutside => Self::NewHostWithOutside,
            NeedsCard::Connection => Self::Connection,
        }
    }
}
