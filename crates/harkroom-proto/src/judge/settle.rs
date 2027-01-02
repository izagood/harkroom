//! 판정의 답을 하네스가 할 일로 바꾸는 표. 어느 하네스든 이 표 하나를 쓴다.
//!
//! | 답 | 셸 명령 | 파일·MCP 같은 도구 | 래퍼(머지·push·API·비밀) |
//! |---|---|---|---|
//! | 허락 | 상자(근거가 연 만큼) | 진행 | 진행 |
//! | 물음 | 카드를 세우고 나머지를 계속 | 같음 | 같음 |
//! | 거절 | 거절 | 거절 | 거절 |
//! | 모름 | 문 없는 상자 | 하네스의 검사가 있으면 거기, 없으면 거절 | 거절 |
//! | 판정하지 못함 | 모름과 같음 | 모름과 같음 | 거절 |
//!
//! 허락은 답한 그 물음에만 쓴다. 다른 물음이거나 근거가 미치는 곳을 넘는 일이면([`super::Allow::covers`]) 판정하지 못한 것과 같다.
//! 고치지 않는 턴에서는 읽기인지 모르는 일도 거절한다.
//!
//! 상자가 없는 하네스에서는 셸의 「상자」가 하네스 자신의 검사([`Do::LeaveToHarness`])가 되고, 그것도 없으면 거절이다.
//! 카드의 답을 기다리는 칸은 없다 — 카드를 세우면 바로 돌아온다.

use super::ask::{Act, Ask, Backstop, Can};
use super::verdict::{CardDraft, Pin, Reach, Verdict};
use serde::Serialize;

/// 하네스가 할 일.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Do {
    /// 상자에서 돌린다.
    RunInBox { reach: Reach },
    /// 셸이 아닌 도구를 그대로 부른다.
    Proceed,
    /// 카드를 세우고, 이 일 없이 할 수 있는 나머지를 계속한다.
    AskAndGoOn { card: CardDraft },
    Refuse {
        why: String,
        /// 대신 할 길. 없으면 없다고 적는다.
        instead: String,
    },
    /// 허락도 거절도 하지 않고 하네스 자신의 검사에 맡긴다.
    LeaveToHarness,
}

impl Do {
    /// 기록에 쓰는 이름.
    pub fn name(&self) -> &'static str {
        match self {
            Self::RunInBox { .. } => "box",
            Self::Proceed => "proceed",
            Self::AskAndGoOn { .. } => "card",
            Self::Refuse { .. } => "refuse",
            Self::LeaveToHarness => "harness",
        }
    }
}

/// 서버에 닿지 못했거나 판정 코드가 멈춰 답이 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

fn refuse(why: &str) -> Do {
    Do::Refuse {
        why: why.to_owned(),
        instead: "none".to_owned(),
    }
}

/// 답을 할 일로 바꾼다.
pub fn settle(ask: &Ask, answer: Result<Verdict, NoAnswer>) -> Do {
    let Ask { act, lane, can, .. } = ask;
    let answer = match answer {
        Ok(Verdict::Allow(allow)) if !allow.covers(ask) => Err(NoAnswer),
        other => other,
    };
    match answer {
        Ok(Verdict::Deny { why, instead }) => Do::Refuse { why, instead },
        Ok(Verdict::AskHuman(card)) => Do::AskAndGoOn { card },
        Ok(Verdict::Allow(allow)) => match act {
            _ if !lane.mode.may_write() && writes(act) => refuse("read-only turn"),
            Act::Shell(_) => shell(can, allow.reach().clone()),
            _ => Do::Proceed,
        },
        Ok(Verdict::Unsure { .. }) | Err(NoAnswer) => match act {
            _ if !lane.mode.may_write() && writes(act) => refuse("read-only turn"),
            Act::Shell(_) => shell(can, Reach::closed()),
            Act::Wrapper { .. } => refuse("not judged"),
            _ if can.backstop == Backstop::Classifier => Do::LeaveToHarness,
            _ => refuse("not judged"),
        },
    }
}

/// 고치는 일이거나, 고칠 수 있는 일인가. 셸·MCP·하위 에이전트와 모르는 도구는 무엇을 할지 모른다.
fn writes(act: &Act) -> bool {
    match act {
        Act::Shell(_)
        | Act::Write { .. }
        | Act::Send { .. }
        | Act::Wrapper { .. }
        | Act::Mcp { .. }
        | Act::Delegate { .. }
        | Act::Unknown { .. } => true,
        Act::Read { .. } | Act::Search { .. } => false,
    }
}

fn shell(can: &Can, reach: Reach) -> Do {
    match can.backstop {
        Backstop::Box if can.rewrite => Do::RunInBox { reach },
        // 카드에 적은 사본으로만 돌 수 있는 명령을 작업 폴더에서 돌리지 않는다.
        Backstop::Classifier | Backstop::OwnSandbox if *reach.pin() == Pin::None => {
            Do::LeaveToHarness
        }
        _ => refuse("no box"),
    }
}
