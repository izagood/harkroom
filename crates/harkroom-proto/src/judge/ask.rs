//! 판정기에 묻는 것. 하네스별 구현체가 채운다 — 그래서 「누가 시켰나」는 여기 없다([`super::RootFacts`]).

use super::id::{ConnectionId, SecretId};
use super::state;
use serde::{Deserialize, Serialize};

/// 물음 하나.
///
/// 시킨 사람이나 바깥 글 표시를 끼워 보내면 읽기부터 거절된다.
///
/// 경로(`place`·`turn_dir`·[`Act`] 의 `paths`·`root`)는 모두 링크를 푼 절대 경로다. 파일이 있는 기기에서 물음을 만들 때
/// [`Ask::on_disk`] 를 지나게 한다 — JSON 을 읽거나 판정할 때는 디스크를 보지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Ask {
    pub act: Act,
    /// 링크를 푼 실제 위치.
    pub place: String,
    /// 이 턴의 작업 폴더(링크를 푼 것).
    pub turn_dir: String,
    pub lane: Lane,
    pub can: Can,
}

/// 하려는 일. 모르는 종류는 읽기를 거절한다. 하네스의 모르는 도구는 [`Act::Unknown`] 으로 적는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Act {
    Shell(ShellAct),
    Read {
        /// 링크를 푼 절대 경로.
        paths: Vec<String>,
    },
    Write {
        /// 링크를 푼 절대 경로. 아직 없는 파일이면 있는 폴더까지 푼 것.
        paths: Vec<String>,
    },
    Search {
        /// 링크를 푼 절대 경로.
        root: String,
    },
    Mcp {
        server: String,
        tool: String,
    },
    /// 스킬이나 하위 에이전트를 부른다.
    Delegate {
        name: String,
    },
    Send {
        method: String,
        host: String,
    },
    Wrapper {
        act: WrapperAct,
    },
    Unknown {
        tool: String,
    },
}

/// 셸 명령 한 줄.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellAct {
    pub line: String,
}

/// 오퍼레이터가 대신 하는 일. 셸 명령과 다른 타입이라 셸을 받는 자리에 넣을 수 없다.
///
/// ```compile_fail,E0308
/// use harkroom_proto::judge::{ShellAct, WrapperAct};
/// fn in_box(_: &ShellAct) {}
/// in_box(&WrapperAct::Push { repo: "o/r".into(), branch: "b".into() });
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WrapperAct {
    Merge {
        repo: String,
        pr: u64,
        head: String,
    },
    Push {
        repo: String,
        branch: String,
    },
    /// 연결의 이름은 바뀔 수 있어 id 와 판으로 가리킨다.
    Api {
        connection: ConnectionId,
        version: u32,
        method: String,
        path: String,
    },
    /// 비밀 하나의 한 판. 이름이 아니라 id 로 가리킨다.
    Secret {
        id: SecretId,
        version: u32,
    },
}

/// 어떤 하네스·자격·모드로 도는 턴인가. 판정의 답을 바꾸는 값이 아니라 기록과 뒷단 고르기에 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lane {
    pub harness: String,
    pub credential: Credential,
    pub mode: Mode,
}

state! {
    Credential {
        Subscription = "subscription",
        ApiKey = "api_key",
    } else Unknown
}

state! {
    Mode {
        Auto = "auto",
        ReadOnly = "read_only",
    } else
    /// 읽기 전용과 같게 다룬다.
    Unknown
}

impl Mode {
    pub fn may_write(self) -> bool {
        self == Self::Auto
    }
}

/// 이 하네스의 구현체가 할 수 있는 것.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Can {
    pub backstop: Backstop,
    /// 카드의 답을 기다릴 수 있는 시간(초). 0 이면 못 기다린다.
    pub wait_secs: u32,
    /// 명령을 다른 명령으로 바꿔 돌릴 수 있는가.
    pub rewrite: bool,
}

state! {
    /// 판단하지 못한 일을 받아 줄 뒷단.
    Backstop {
        Classifier = "classifier",
        OwnSandbox = "own_sandbox",
        Box = "box",
    } else
    /// 뒷단이 없거나 모른다. 둘을 같게 다룬다.
    Unknown
}
