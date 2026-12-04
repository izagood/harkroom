//! 실행 자격 넘김 — 한도에 닿은 줄을 건너뛰고 **허용 목록의 다음 줄**로 그 턴을 돌린다.
//!
//! 스위치 [`SWITCH_ENV`](`shadow`·`on`, 없으면 꺼짐). 꺼져 있으면 자격 고르기는 `agent_exec_credential` 그대로다
//! (고른 줄 하나가 막히면 그 턴을 막는다).
//!
//! 넘기는 까닭은 둘뿐이다 — 「기다리면 풀리는」 한도:
//! - 구독 사용 한도([`Limit::Quota`]) — 그 줄에 살아 있는 한도 표지(`exec_credential_limit`)가 있다.
//! - 키 하루 상한([`Limit::KeyCap`]) — `key_budget` 이 그 키를 거절했다(같은 표지로 남는다).
//!
//! 넘기지 않는 것: 그 밖의 거절 전부. 허용 목록에 없음·하네스 안 맞음·지워진 줄·쓸 수 없는 줄은 **그 턴을 막는다**
//! (고장 난 자격은 소리 내 막혀야 사람이 고친다). 값 사슬의 거절(부여·채널·기기)도 넘기지 않는다 — 그것은 부르는 쪽이
//! 고른 줄 하나로 값 사슬에 들어가 그대로 답한다.
//! 하나만 예외다: 풀 줄이 **이 턴의 기기 것이 아닐 때**([`Denial::WrongOperator`])는 「이 기기엔 없는 줄」로 건너뛴다.
//! 값이 나가지 않으니 새는 것이 없고, 여러 기기에 배정된 에이전트의 목록에는 기기마다 풀 줄이 있다.
//!
//! 약속:
//! - 후보는 **허용 목록 안의 줄뿐**이다. 목록 밖 줄·로컬(`kind: none`)로 떨어지지 않는다.
//! - 한 턴에서 줄마다 **한 번씩만** 본다([`walk`] 는 앞에서 뒤로 한 번 지난다).
//! - **사람이 고정한 스레드는 넘기지 않는다**([`pin_follows_list`]) — 그 줄이 막히면 지금처럼 막히거나 기다린다.
//! - 쓸 줄이 하나도 남지 않으면([`Outcome::Exhausted`]) 부르는 쪽은 넘김이 없던 때의 답으로 돌아간다(한도 대기 길이 받는다).
//! - 판정 재료를 읽지 못하면 넘기지 않고 그 턴을 막는다(부르는 쪽이 오류를 그대로 올린다).
use super::agent_exec_credential::{Chosen, Denial, Row, judge};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_CRED_FAILOVER";

/// 한 번에 보는 후보 수 — 순서 바꾸기 길이 받는 줄 수와 같다.
pub const MAX_CANDIDATES: usize = super::exec_credential::ORDER_MAX;

/// 스위치의 두 단계.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 넘겼을 판정만 적는다 — 답은 그대로다.
    Shadow,
    /// 넘긴다.
    On,
}

/// 스위치 글자 → 단계(순수). `shadow`·`on` 만 켠다(대소문자·앞뒤 공백 무시).
pub fn parse_mode(raw: Option<&str>) -> Option<Mode> {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Some(Mode::Shadow),
        Some("on") => Some(Mode::On),
        _ => None,
    }
}

/// 한도의 갈래 — `exec_credential_limit.reason` 의 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// 구독 사용 한도.
    Quota,
    /// 키 하루 상한.
    KeyCap,
}

impl Limit {
    pub fn tag(self) -> &'static str {
        match self {
            Limit::Quota => "quota",
            Limit::KeyCap => "key_cap",
        }
    }

    /// 표의 글자 → 갈래. 모르는 글자는 `None` 이다 — 부르는 쪽은 그것을 「표지 없음」으로 읽지 않고 오류로 다룬다.
    pub fn from_tag(s: &str) -> Option<Self> {
        match s {
            "quota" => Some(Limit::Quota),
            "key_cap" => Some(Limit::KeyCap),
            _ => None,
        }
    }
}

/// 사람이 정한 고정이 아닌가 — 고정 줄이 없거나(`None`) 첫 턴이 저절로 적은 것(`turn`)일 때만 목록을 따른다.
/// 사람이 고른 줄(`human`)·에이전트가 부르며 고른 줄(`agent`)·모르는 값은 넘기지 않는다.
pub fn pin_follows_list(set_by_kind: Option<&str>) -> bool {
    matches!(set_by_kind, None | Some("turn"))
}

/// 후보 한 줄 — 허용 목록의 줄 하나와 그 줄의 살아 있는 한도 표지.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub row: Row,
    pub limit: Option<Limit>,
}

/// 건너뛴 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// 한도 표지가 살아 있다.
    Limited(Limit),
    /// 풀 줄이 이 턴의 기기 것이 아니다.
    OtherDevice,
}

/// 줄 하나의 판정(순수).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Use(Chosen),
    Skip(Skip),
    /// 그 줄은 고장이다 — 그 턴을 막는다(다음 줄로 가지 않는다).
    Block(Denial),
}

/// 후보 하나를 본다(순수). 고장을 한도보다 **먼저** 본다 — 한도 표지가 선 줄이라도 고장이면 막는다.
pub fn step(c: &Candidate, operator_id: &str, lease_channel: Option<&str>) -> Step {
    match judge(&c.row, operator_id, lease_channel) {
        Err(Denial::WrongOperator) if c.row.kind.as_deref() == Some("pool") => {
            Step::Skip(Skip::OtherDevice)
        }
        Err(d) => Step::Block(d),
        Ok(chosen) => match c.limit {
            Some(l) => Step::Skip(Skip::Limited(l)),
            None => match chosen {
                // 후보는 목록의 줄이다 — id 없는 로컬(「설정 안 함」)은 후보가 될 수 없다.
                Chosen::Local { id: None } => Step::Block(Denial::Unusable),
                c => Step::Use(c),
            },
        },
    }
}

/// 목록을 한 번 지난 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `index` 번째 후보를 쓴다. `skipped` 는 그 앞에서 건너뛴 줄(후보 자리, 까닭)이다 — 비어 있으면 넘김이 아니다.
    Use {
        index: usize,
        chosen: Chosen,
        skipped: Vec<(usize, Skip)>,
    },
    /// `index` 번째 후보가 고장이다 — 그 턴을 막는다.
    Block { index: usize, denial: Denial },
    /// 쓸 줄이 남지 않았다(다 한도이거나 다른 기기 것이다, 또는 후보가 없다).
    Exhausted { skipped: Vec<(usize, Skip)> },
}

impl Outcome {
    /// 넘김인가 — 한도 때문에 건너뛴 줄이 있고 뒤의 줄을 쓴다. 다른 기기의 풀 줄만 건너뛴 것은 넘김이 아니다.
    pub fn failed_over(&self) -> bool {
        match self {
            Outcome::Use { skipped, .. } => {
                skipped.iter().any(|(_, s)| matches!(s, Skip::Limited(_)))
            }
            _ => false,
        }
    }
}

/// 후보를 앞에서부터 **한 번씩** 본다(순수). [`MAX_CANDIDATES`] 를 넘는 줄은 보지 않는다.
pub fn walk(cands: &[Candidate], operator_id: &str, lease_channel: Option<&str>) -> Outcome {
    let mut skipped = Vec::new();
    for (index, c) in cands.iter().take(MAX_CANDIDATES).enumerate() {
        match step(c, operator_id, lease_channel) {
            Step::Use(chosen) => {
                return Outcome::Use {
                    index,
                    chosen,
                    skipped,
                };
            }
            Step::Skip(s) => skipped.push((index, s)),
            Step::Block(denial) => return Outcome::Block { index, denial },
        }
    }
    Outcome::Exhausted { skipped }
}

#[cfg(test)]
mod tests {
    use super::super::agent_exec_credential::Source;
    use super::*;

    const OP: &str = "00000000-0000-4000-8000-0000000000aa";
    const OTHER_OP: &str = "00000000-0000-4000-8000-0000000000bb";
    const CH: &str = "00000000-0000-4000-8000-0000000000cc";

    fn base(id: &str, kind: &str) -> Row {
        Row {
            source: Some(Source::Default),
            id: Some(id.to_owned()),
            kind: Some(kind.to_owned()),
            harness: "claude-code".into(),
            configured: true,
            harness_ok: true,
            allowed: true,
            operator_id: None,
            operator_live: false,
            pool_harness: None,
            pool_name: None,
            base_url: None,
            secret_id: None,
            channel: Some(CH.into()),
        }
    }

    fn pool(id: &str, op: &str) -> Row {
        Row {
            operator_id: Some(op.into()),
            operator_live: true,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("work".into()),
            ..base(id, "pool")
        }
    }

    fn key(id: &str) -> Row {
        Row {
            base_url: Some("https://api.example.com".into()),
            secret_id: Some("00000000-0000-4000-8000-0000000000dd".into()),
            ..base(id, "key")
        }
    }

    fn cand(row: Row, limit: Option<Limit>) -> Candidate {
        Candidate { row, limit }
    }

    #[test]
    fn switch_knows_shadow_and_on_only() {
        assert_eq!(parse_mode(Some(" Shadow ")), Some(Mode::Shadow));
        assert_eq!(parse_mode(Some("ON")), Some(Mode::On));
        for off in [None, Some(""), Some("off"), Some("1"), Some("true")] {
            assert_eq!(parse_mode(off), None, "{off:?}");
        }
    }

    #[test]
    fn limit_tags_round_trip_and_unknown_is_none() {
        for l in [Limit::Quota, Limit::KeyCap] {
            assert_eq!(Limit::from_tag(l.tag()), Some(l));
        }
        assert_eq!(Limit::from_tag("auth"), None);
        assert_eq!(Limit::from_tag(""), None);
    }

    #[test]
    fn only_unpinned_or_turn_pinned_threads_follow_the_list() {
        assert!(pin_follows_list(None));
        assert!(pin_follows_list(Some("turn")));
        for k in ["human", "agent", "", "TURN"] {
            assert!(!pin_follows_list(Some(k)), "{k}");
        }
    }

    #[test]
    fn first_usable_row_wins_and_nothing_is_skipped() {
        let cands = [cand(pool("a", OP), None), cand(key("b"), None)];
        let out = walk(&cands, OP, Some(CH));
        assert!(
            matches!(&out, Outcome::Use { index: 0, chosen: Chosen::Pool { id, .. }, skipped } if id == "a" && skipped.is_empty())
        );
        assert!(!out.failed_over());
    }

    #[test]
    fn a_limited_row_is_skipped_for_the_next_row_in_the_list() {
        let cands = [
            cand(pool("a", OP), Some(Limit::Quota)),
            cand(key("b"), Some(Limit::KeyCap)),
            cand(key("c"), None),
        ];
        let out = walk(&cands, OP, Some(CH));
        match &out {
            Outcome::Use {
                index,
                chosen,
                skipped,
            } => {
                assert_eq!(*index, 2);
                assert_eq!(chosen.id(), Some("c"));
                assert_eq!(
                    skipped,
                    &vec![
                        (0, Skip::Limited(Limit::Quota)),
                        (1, Skip::Limited(Limit::KeyCap))
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(out.failed_over());
    }

    #[test]
    fn another_devices_pool_row_is_skipped_but_is_not_a_failover() {
        let cands = [cand(pool("a", OTHER_OP), None), cand(pool("b", OP), None)];
        let out = walk(&cands, OP, Some(CH));
        assert!(
            matches!(&out, Outcome::Use { index: 1, skipped, .. } if skipped == &vec![(0, Skip::OtherDevice)])
        );
        assert!(!out.failed_over());
    }

    #[test]
    fn a_broken_row_blocks_the_turn_instead_of_moving_on() {
        // 허용 목록에 없음 · 하네스 안 맞음 · 쓸 수 없는 줄 — 뒤에 쓸 줄이 있어도 넘기지 않는다.
        let not_allowed = Row {
            allowed: false,
            ..key("a")
        };
        let wrong_harness = Row {
            harness_ok: false,
            ..key("a")
        };
        let no_secret = Row {
            secret_id: None,
            ..key("a")
        };
        for (row, denial) in [
            (not_allowed, Denial::NotAllowed),
            (wrong_harness, Denial::HarnessMismatch),
            (no_secret, Denial::Unusable),
        ] {
            let cands = [cand(row, None), cand(key("b"), None)];
            assert_eq!(
                walk(&cands, OP, Some(CH)),
                Outcome::Block { index: 0, denial }
            );
        }
        // 한도 표지가 서 있어도 고장이 먼저다.
        let cands = [
            cand(
                Row {
                    allowed: false,
                    ..key("a")
                },
                Some(Limit::KeyCap),
            ),
            cand(key("b"), None),
        ];
        assert_eq!(
            walk(&cands, OP, Some(CH)),
            Outcome::Block {
                index: 0,
                denial: Denial::NotAllowed
            }
        );
        // 폐기된 기기의 풀 줄은 「다른 기기」로 건너뛴다(값이 나가지 않는다) — 판정이 같은 거절로 답한다.
        let revoked = Row {
            operator_live: false,
            ..pool("a", OP)
        };
        assert!(matches!(
            walk(&[cand(revoked, None), cand(key("b"), None)], OP, Some(CH)),
            Outcome::Use { index: 1, .. }
        ));
    }

    #[test]
    fn a_thread_outside_the_lease_channel_blocks_every_row() {
        let cands = [cand(key("a"), None)];
        assert_eq!(
            walk(&cands, OP, Some("00000000-0000-4000-8000-0000000000ee")),
            Outcome::Block {
                index: 0,
                denial: Denial::ThreadMismatch
            }
        );
    }

    #[test]
    fn nothing_left_is_exhausted_and_never_local() {
        let cands = [
            cand(pool("a", OP), Some(Limit::Quota)),
            cand(pool("b", OTHER_OP), None),
        ];
        assert_eq!(
            walk(&cands, OP, Some(CH)),
            Outcome::Exhausted {
                skipped: vec![(0, Skip::Limited(Limit::Quota)), (1, Skip::OtherDevice)]
            }
        );
        assert_eq!(
            walk(&[], OP, Some(CH)),
            Outcome::Exhausted { skipped: vec![] }
        );
    }

    #[test]
    fn each_row_is_looked_at_once_and_the_list_is_capped() {
        let many: Vec<Candidate> = (0..MAX_CANDIDATES + 1)
            .map(|i| {
                let limit = (i < MAX_CANDIDATES).then_some(Limit::Quota);
                cand(key(&format!("k{i}")), limit)
            })
            .collect();
        // 상한 뒤의 줄은 쓸 수 있어도 보지 않는다.
        match walk(&many, OP, Some(CH)) {
            Outcome::Exhausted { skipped } => assert_eq!(skipped.len(), MAX_CANDIDATES),
            other => panic!("{other:?}"),
        }
    }
}
