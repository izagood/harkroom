//! 상자에서 하나씩 여는 문. 늘 닫힌 곳은 문으로 만들어지지 않는다.

use super::id::{ConnectionId, SecretId};
use super::state;
use super::verdict::FileKind;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU64;

/// 문 하나(확인 전). 모르는 종류·모르는 칸은 읽기를 거절한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DoorSpec {
    Host {
        name: String,
        port: u16,
        cap: SendCap,
        seen: Seen,
    },
    Connection(Connection),
    ReadPath {
        path: String,
        file: FileKind,
    },
    Secret {
        id: SecretId,
        version: u32,
    },
}

/// 확인을 마친 문.
///
/// JSON 에서 바로 읽지 못한다:
/// ```compile_fail,E0277
/// let _: harkroom_proto::judge::Door = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Door {
    /// 목적지 하나.
    Host(Host),
    /// 사람이 맡긴 연결. 로그인은 상자에 들어가지 않는다.
    Connection(Connection),
    /// 작업 폴더 밖의 보통 파일. 읽기만.
    ReadPath(ReadPath),
    /// 비밀 하나. 카드로만 연다.
    Secret(SecretDoor),
}

/// 문으로 만들 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRefused {
    /// 이 기기·내부망·메타데이터 주소이거나, 그렇게 풀릴 수 있는 이름.
    ClosedHost,
    /// 이름의 꼴이 아니거나 포트가 0 이다.
    BadHost,
    /// 늘 닫힌 파일이나 폴더, 어느 사용자든 홈의 숨김 파일과 `Library`, 그것을 품은 폴더.
    ClosedPath,
    /// 절대 경로가 아니거나 `.`·`..` 가 든 경로.
    BadPath,
    /// 보통 파일이 아니다. 폴더를 열면 그 안의 닫힌 이름까지 열린다. 링크·소켓·모르는 종류도 받지 않는다.
    NotFile,
    /// 연결과 처음 보는 곳을 한 상자에 같이 열 수 없다.
    ConnectionWithNewHost,
    /// 연결과 비밀을 한 상자에 같이 열 수 없다.
    ConnectionWithSecret,
}

impl Door {
    pub fn check(spec: DoorSpec, closed: &Closed) -> Result<Self, DoorRefused> {
        Ok(match spec {
            DoorSpec::Host {
                name,
                port,
                cap,
                seen,
            } => Self::Host(Host::new(&name, port, cap, seen)?),
            DoorSpec::Connection(c) => Self::Connection(c),
            DoorSpec::ReadPath { path, file } => {
                Self::ReadPath(ReadPath::new(&path, file, closed)?)
            }
            DoorSpec::Secret { id, version } => Self::Secret(SecretDoor { id, version }),
        })
    }
}

/// 한 상자에 같이 여는 문들. 연결은 처음 보는 곳이나 비밀과 같이 열리지 않는다.
///
/// ```compile_fail,E0423
/// let _ = harkroom_proto::judge::Doors(vec![]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Doors(Vec<Door>);

impl Doors {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn new(doors: Vec<Door>) -> Result<Self, DoorRefused> {
        if doors.iter().any(|d| matches!(d, Door::Connection(_))) {
            for d in &doors {
                match d {
                    Door::Host(h) if h.seen.is_new() => {
                        return Err(DoorRefused::ConnectionWithNewHost);
                    }
                    Door::Secret(_) => return Err(DoorRefused::ConnectionWithSecret),
                    _ => {}
                }
            }
        }
        Ok(Self(doors))
    }

    pub fn check(specs: Vec<DoorSpec>, closed: &Closed) -> Result<Self, DoorRefused> {
        let doors: Result<Vec<_>, _> = specs.into_iter().map(|s| Door::check(s, closed)).collect();
        Self::new(doors?)
    }

    pub fn as_slice(&self) -> &[Door] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/* ───────────── 목적지 ───────────── */

state! {
    /// 이 목적지를 어떻게 아나.
    Seen {
        /// 정해 둔 패키지 저장소.
        Registry = "registry",
        /// 명령을 읽어서 안, 읽기만 하는 주소.
        ReadKnown = "read_known",
        /// 처음 보는 곳.
        New = "new",
    } else
    /// 처음 보는 곳과 같게 다룬다.
    Unknown
}

impl Seen {
    pub fn is_new(self) -> bool {
        !matches!(self, Self::Registry | Self::ReadKnown)
    }
}

/// 이 문으로 내보낼 수 있는 양(바이트). 「상한 없음」은 적을 수 없다. 턴 전체의 합은 문지기가 따로 센다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SendCap(pub NonZeroU64);

/// 목적지 하나. 이름을 푼 실제 주소는 연결할 때 [`closed_address`] 로 다시 본다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Host {
    name: String,
    port: u16,
    cap: SendCap,
    seen: Seen,
}

/// 내부에서만 쓰는 이름의 끝.
const CLOSED_SUFFIXES: &[&str] = &[
    "localhost",
    "localdomain",
    "local",
    "internal",
    "intranet",
    "lan",
    "home",
    "corp",
    "private",
    "home.arpa",
];

impl Host {
    pub fn new(name: &str, port: u16, cap: SendCap, seen: Seen) -> Result<Self, DoorRefused> {
        if port == 0 {
            return Err(DoorRefused::BadHost);
        }
        let name = name.to_ascii_lowercase();
        let bare = name
            .strip_prefix('[')
            .and_then(|n| n.strip_suffix(']'))
            .unwrap_or(&name);
        if let Ok(ip) = bare.parse::<IpAddr>() {
            if closed_address(ip) {
                return Err(DoorRefused::ClosedHost);
            }
            return Ok(Self {
                name: ip.to_string(),
                port,
                cap,
                seen,
            });
        }
        let labels: Vec<&str> = name.split('.').collect();
        let label_ok = |l: &&str| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if name.len() > 253 || !labels.iter().all(label_ok) {
            return Err(DoorRefused::BadHost);
        }
        // 점이 없는 이름은 이 기기의 검색 도메인으로 풀린다.
        if labels.len() < 2
            || CLOSED_SUFFIXES
                .iter()
                .any(|s| name.strip_suffix(s).is_some_and(|r| r.ends_with('.')))
        {
            return Err(DoorRefused::ClosedHost);
        }
        // 끝 조각이 숫자면 IP 의 다른 표기다(`127.1`, `0x7f.1`). 위에서 못 읽은 꼴은 받지 않는다.
        let last = labels[labels.len() - 1];
        if last.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(DoorRefused::BadHost);
        }
        Ok(Self {
            name,
            port,
            cap,
            seen,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn cap(&self) -> SendCap {
        self.cap
    }

    pub fn seen(&self) -> Seen {
        self.seen
    }
}

/// 목적지로 열지 않는 주소. 공개 인터넷의 한 대를 가리키는 주소만 거짓이다.
pub fn closed_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => closed_v4(v),
        IpAddr::V6(v) => closed_v6(v),
    }
}

fn closed_v4(ip: Ipv4Addr) -> bool {
    // 공인 주소 꼴이지만 클라우드가 가상 머신에 설정을 주는 주소.
    if ip.octets() == [168, 63, 129, 16] {
        return true;
    }
    let [a, b, c, _] = ip.octets();
    matches!(
        (a, b, c),
        (0 | 10 | 127, _, _)
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 168, _)
            | (192, 0, 0 | 2)
            | (192, 88, 99)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
            | (224..=255, _, _)
    )
}

fn closed_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // 전역 유니캐스트(2000::/3) 밖은 모두 닫는다: `::1`, `::ffff:a.b.c.d`, `64:ff9b::/96`, `fc00::/7`, `fe80::/10`, `ff00::/8` 이 여기 든다.
    if s[0] & 0xe000 != 0x2000 {
        return true;
    }
    // 안에 다른 주소를 감싸거나(6to4 `2002::/16`, Teredo·예약 `2001::/23`) 문서용인 것(`2001:db8::/32`, `3fff::/20`).
    s[0] == 0x2002
        || (s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
        || (s[0] == 0x3fff && s[1] < 0x1000)
}

/* ───────────── 연결 ───────────── */

state! {
    /// 문지기가 이 연결에서 무엇을 보나.
    View {
        /// 요청 하나하나. 지우기·비밀 읽기 같은 것은 요청마다 다시 가린다.
        Requests = "requests",
        /// 로그인만 대신하고 오가는 내용은 판정에 쓰지 못한다.
        Blind = "blind",
    } else Unknown
}

state! {
    /// 이 연결의 로그인이 읽기용인가.
    Access {
        ReadOnly = "read_only",
        ReadWrite = "read_write",
    } else Unknown
}

state! {
    /// 읽기용이 아닌 로그인을 쓰는 위험을 사람이 직접 골랐나.
    RiskChoice {
        ByPerson = "by_person",
        NotChosen = "not_chosen",
    } else Unknown
}

/// 사람이 맡긴 연결 하나.
///
/// 로그인을 담는 칸이 없고, 모르는 칸이 든 JSON 은 거절한다. id 는 UUID 꼴만 받는다.
/// ```compile_fail,E0560
/// use harkroom_proto::judge::{Access, Connection, ConnectionId, RiskChoice, View};
/// let _ = Connection {
///     id: ConnectionId::new("11111111-1111-4111-8111-111111111111").unwrap(),
///     version: 1,
///     view: View::Requests,
///     access: Access::ReadOnly,
///     risk: RiskChoice::NotChosen,
///     login: String::new(),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub id: ConnectionId,
    pub version: u32,
    pub view: View,
    pub access: Access,
    pub risk: RiskChoice,
}

impl Connection {
    /// 시킨 일이면 카드 없이 열어도 되나. 하나라도 모르면 거짓이다.
    pub fn opens_without_card(&self) -> bool {
        match (self.view, self.access, self.risk) {
            (View::Unknown, _, _) | (_, Access::Unknown, _) | (_, _, RiskChoice::Unknown) => false,
            // 요청마다 다시 판정한다.
            (View::Requests, _, _) => true,
            (View::Blind, Access::ReadOnly, _) => true,
            (View::Blind, Access::ReadWrite, risk) => risk == RiskChoice::ByPerson,
        }
    }
}

/* ───────────── 파일 ───────────── */

/// 이 기기에서 늘 닫힌 곳. 모두 링크를 푼 절대 경로다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    home: Vec<String>,
    dirs: Vec<Vec<String>>,
}

impl Closed {
    /// `dirs`: 오퍼레이터 폴더, 하네스 로그인, 다른 에이전트의 폴더 등. 하나라도 절대 경로가 아니면 만들지 않는다.
    pub fn new<'a>(
        home: &str,
        dirs: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, DoorRefused> {
        let home = parts(home)?;
        if home.is_empty() {
            return Err(DoorRefused::BadPath);
        }
        Ok(Self {
            home,
            dirs: dirs.into_iter().map(parts).collect::<Result<_, _>>()?,
        })
    }

    /// 어떤 문으로도, 카드로도 열지 않는 곳인가.
    fn never(&self, path: &[String]) -> bool {
        let own = |path: &[String]| {
            path.is_empty()
                || self.home.starts_with(path)
                // 맨 위의 숨김 이름은 맥에서 다른 길로 같은 파일을 여는 통로다(`/.vol` 등).
                || path[0].starts_with('.')
                || SYSTEM_DIRS.iter().any(|d| touches(path, d))
                || self
                    .dirs
                    .iter()
                    .any(|d| path.starts_with(d) || d.starts_with(path))
                || path.iter().any(|c| NEVER_NAMES.contains(&c.as_str()))
                || NEVER_RUNS.iter().any(|run| has_run(path, run))
        };
        own(path) || without_private(path).is_some_and(own)
    }

    /// 카드 없이도, 카드의 읽기 문으로도 열지 않는 곳인가. 로그인 칸에는 적을 수 있다.
    fn credential(&self, path: &[String]) -> bool {
        let own = |path: &[String]| {
            self.private_in_home(path)
                || CREDENTIAL_DIRS.iter().any(|d| touches(path, d))
                || path.iter().any(|c| {
                    CREDENTIAL_NAMES.contains(&c.as_str())
                        || CREDENTIAL_PREFIXES.iter().any(|p| c.starts_with(p))
                })
        };
        own(path) || without_private(path).is_some_and(own)
    }

    /// 어느 사용자든 홈의 숨김 파일이나 맥의 `~/Library`(브라우저 쿠키, 앱 로그인)인가.
    fn private_in_home(&self, path: &[String]) -> bool {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        let others = match parts.as_slice() {
            ["home" | "users", _, rest @ ..] | ["root", rest @ ..] | ["var", "root", rest @ ..] => {
                Some(rest.len())
            }
            _ => None,
        };
        let mine = path.strip_prefix(self.home.as_slice()).map(<[String]>::len);
        [others, mine].into_iter().flatten().any(|n| {
            let rest = &parts[parts.len() - n..];
            rest.first() == Some(&"library") || rest.iter().any(|c| c.starts_with('.'))
        })
    }

    /// 카드에 적은 로그인 파일로도 열 수 없는 곳인지 본다.
    pub(super) fn check_login(&self, path: &str) -> Result<String, DoorRefused> {
        let p = parts(path)?;
        if self.never(&p) {
            return Err(DoorRefused::ClosedPath);
        }
        Ok(path.to_owned())
    }
}

/// 프로세스·장치·소켓이 있는 곳과, 같은 디스크를 다른 경로로 보여 주는 곳.
const SYSTEM_DIRS: &[&[&str]] = &[
    &["proc"],
    &["sys"],
    &["dev"],
    &["run"],
    &["var", "run"],
    // 맥: `/System/Volumes/Data/Users/…` 는 `/Users/…` 와 같은 파일이다.
    &["system", "volumes"],
];

/// 전용 통로가 있거나 다른 자격을 여는 이름. 어느 깊이에 있어도 닫는다.
const NEVER_NAMES: &[&str] = &[
    ".ssh",
    ".git-credentials",
    ".netrc",
    "_netrc",
    ".docker",
    ".dockercfg",
    ".gnupg",
    "keychains",
];

/// 이어진 이름으로 알아보는 같은 것. 어느 깊이에 있어도 닫는다.
const NEVER_RUNS: &[&[&str]] = &[
    &[".config", "gh"],
    &[".config", "hub"],
    &[".config", "glab"],
    &[".config", "glab-cli"],
    &[".config", "git"],
    &[".config", "containers"],
    &[".local", "share", "keyrings"],
    &["library", "application support", "glab-cli"],
];

/// 홈 밖에 있어도 자격이 들어 있는 이름.
const CREDENTIAL_NAMES: &[&str] = &[
    ".aws",
    ".azure",
    ".kube",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".vault-token",
];

/// 이렇게 시작하는 이름도 같다(`/tmp/krb5cc_1000`).
const CREDENTIAL_PREFIXES: &[&str] = &["krb5cc"];

/// 홈 밖에서 클러스터 자격이 있는 폴더.
const CREDENTIAL_DIRS: &[&[&str]] = &[
    &["etc", "kubernetes"],
    &["etc", "rancher"],
    &["var", "lib", "kubelet"],
    &["var", "lib", "rancher"],
];

/// 맥에서 `/etc`·`/tmp`·`/var` 의 실제 경로는 `/private` 아래다. 앞을 뗀 것도 같이 견준다.
fn without_private(path: &[String]) -> Option<&[String]> {
    match path {
        [first, rest @ ..] if first == "private" && !rest.is_empty() => Some(rest),
        _ => None,
    }
}

fn has_run(path: &[String], run: &[&str]) -> bool {
    path.windows(run.len())
        .any(|w| w.iter().zip(run).all(|(a, b)| a == b))
}

fn touches(path: &[String], dir: &[&str]) -> bool {
    path.iter().zip(dir).all(|(a, b)| a == b)
}

/// 견주기용 조각. 맥은 대소문자를 가리지 않으므로 어디서나 소문자로 견준다 — 더 닫는 쪽이다.
fn parts(path: &str) -> Result<Vec<String>, DoorRefused> {
    let rest = path.strip_prefix('/').ok_or(DoorRefused::BadPath)?;
    if path.contains('\0') {
        return Err(DoorRefused::BadPath);
    }
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    rest.split('/')
        .map(|c| match c {
            "" | "." | ".." => Err(DoorRefused::BadPath),
            c => Ok(c.to_lowercase()),
        })
        .collect()
}

/// 작업 폴더 밖의 보통 파일 하나. 읽기만.
///
/// ```compile_fail,E0451
/// let _ = harkroom_proto::judge::ReadPath { path: "/etc/hosts".into() };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadPath {
    path: String,
}

impl ReadPath {
    /// `path` 는 링크를 푼 실제 경로, `file` 은 그 경로에서 본 종류여야 한다.
    pub fn new(path: &str, file: FileKind, closed: &Closed) -> Result<Self, DoorRefused> {
        let p = parts(path)?;
        if closed.never(&p) || closed.credential(&p) {
            return Err(DoorRefused::ClosedPath);
        }
        if file != FileKind::File {
            return Err(DoorRefused::NotFile);
        }
        Ok(Self {
            path: path.to_owned(),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.path
    }
}

/// 비밀 하나의 한 판. 값은 담지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretDoor {
    pub id: SecretId,
    pub version: u32,
}
