//! 공통 권한 판정기의 타입. 어떤 하네스로 돌든 같은 물음에 같은 답을 내려고, 물음·근거·답의 모양을 한 곳에 둔다.
//!
//! **기록에만 연결돼 있다.** 명령 기록(`command.look`)이 [`needs`]·[`sketch`] 로 「새 판정이면 어땠을까」를 센다. 지금 도는 판정과 카드는 이
//! 모듈을 읽지 않는다.
//!
//! | 무엇 | 어디 | 누가 채우나 |
//! |---|---|---|
//! | 물음 [`Ask`] | `ask.rs` | 하네스별 구현체 |
//! | 근거 [`Basis`] | `basis.rs` | 서버가 준 사실([`RootFacts`]·[`ApprovalFacts`]) |
//! | 상자에서 여는 문 [`Door`] | `door.rs` | 판정기 |
//! | 답 [`Verdict`] | `verdict.rs` | 판정기 |
//! | 할 일 [`Do`] | `settle.rs` | [`settle`] |
//! | 명령에 필요한 것 [`Needs`] | `needs.rs`(자원의 종류는 `cluster.rs`, 다른 명령을 돌리는 옵션은 `runs.rs`) | [`needs`]. **세는 데만** 쓴다 |
//!
//! 「상자」는 하크룸이 만드는 샌드박스, 「문」은 그 상자에서 하나씩 여는 것(목적지·연결·파일·비밀)이다.
//!
//! ## 지키는 것
//! - **근거 없는 허락은 만들 수 없다.** [`Allow`] 의 칸은 비공개이고, 만드는 함수는 모두 근거를 받는다.
//! - **허락·근거·문은 JSON 에서 바로 읽지 않는다.** 읽을 수 있는 것은 확인 전의 모양(`*Facts`·[`DoorSpec`])뿐이고,
//!   확인하는 함수를 지나야 쓸 수 있는 타입이 된다.
//! - **모르는 값은 여는 쪽으로 가지 않는다.** 모르는 칸·모르는 종류는 읽기를 거절하고, 모르는 상태 값은 `Unknown` 으로
//!   읽어 카드를 세우는 쪽으로 다룬다.
//! - **「누가 시켰나」는 물음에 없다.** [`Ask`] 에는 그 칸이 없고, 서버의 답인 [`RootFacts`] 에만 있다.
//!
//! 타입은 값이 어디서 왔는지까지 증명하지 못한다. [`RootFacts`]·[`ApprovalFacts`] 를 서버의 답에서만 채우는 것,
//! 경로를 링크를 푼 뒤에 넘기는 것([`Ask::on_disk`])은 부르는 쪽의 몫이다.

mod ask;
mod basis;
mod cluster;
mod door;
mod harkroom_tools;
mod id;
mod needs;
mod on_disk;
mod options;
mod runs;
mod settle;
mod verdict;

pub use ask::{Act, Ask, Backstop, Can, Credential, Lane, Mode, ShellAct, WrapperAct};
pub use basis::{
    Approval, ApprovalFacts, ApprovedScope, Asked, Asker, Basis, Handed, MandateLine, NotAsked,
    Outside, POLICY_VERSION, PolicyLine, RoleRef, Root, RootFacts, ScopeSpec, Via, YesNo,
};
pub use door::{
    Access, Closed, Connection, Door, DoorRefused, DoorSpec, Doors, Host, ReadPath, RiskChoice,
    SecretDoor, Seen, SendCap, View, closed_address,
};
pub use harkroom_tools::{ASKED_AS_WRAPPERS, HARKROOM_TOOLS};
pub use id::{
    AccountId, ApprovalId, BadId, ConnectionId, MandateLineId, RoleId, RootId, SecretId, WorkId,
};
pub use needs::{
    Footing, Hosts, Link, Needs, Reads, Reconciler, SentFile, Sketch, card_why, needs, sketch,
};
pub use on_disk::NotResolved;
pub use settle::{Do, NoAnswer, settle};
pub use verdict::{
    Allow, CardDraft, CardWhy, Digest, FileKind, LoginFile, LoginSpec, NeedsCard, Pin, PinRefused,
    PinSpec, Pinned, Reach, Unsure, Verdict,
};

/// 모르는 글자를 `Unknown` 으로 읽는 상태 값. 칸이 없거나 글자가 아니면 읽기를 거절한다.
macro_rules! state {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $s:literal),+ $(,)? } else $(#[$um:meta])* $u:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vm])* $v,)+ $(#[$um])* $u }
        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$v => $s,)+ Self::$u => "unknown" }
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = String::deserialize(d)?;
                Ok(match v.as_str() { $($s => Self::$v,)+ _ => Self::$u })
            }
        }
    };
}
use state;

#[cfg(all(test, unix))]
mod on_disk_tests;
#[cfg(test)]
mod record_tests;
#[cfg(test)]
mod settle_tests;
#[cfg(test)]
mod tests;
