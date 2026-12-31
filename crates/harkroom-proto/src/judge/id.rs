//! id 는 종류마다 다른 타입이고 UUID 꼴만 받는다. 이름이나 다른 글자를 id 칸에 담을 수 없다.

use serde::{Deserialize, Serialize};
use std::fmt;

/// UUID 꼴이 아니다. 받은 글자는 싣지 않는다 — 오류가 기록에 남을 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadId;

impl fmt::Display for BadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a uuid")
    }
}

impl std::error::Error for BadId {}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

macro_rules! ids {
    ($($(#[$m:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);
        impl TryFrom<String> for $name {
            type Error = BadId;
            fn try_from(s: String) -> Result<Self, BadId> {
                if is_uuid(&s) { Ok(Self(s.to_ascii_lowercase())) } else { Err(BadId) }
            }
        }
        impl From<$name> for String {
            fn from(v: $name) -> String { v.0 }
        }
        impl $name {
            pub fn new(s: &str) -> Result<Self, BadId> { Self::try_from(s.to_owned()) }
            pub fn as_str(&self) -> &str { &self.0 }
        }
    )+};
}

ids! {
    /// 사람이나 에이전트의 계정.
    AccountId,
    /// 일이 시작된 뿌리. 예약·위임으로 이어져도 같다.
    RootId,
    /// 사람이 시킨 일.
    WorkId,
    /// 에이전트에게 맡긴 역할. 판은 [`super::RoleRef`] 에 따로 있다.
    RoleId,
    ApprovalId,
    MandateLineId,
    ConnectionId,
    SecretId,
}
