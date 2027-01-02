//! 판정기 입구(J2) — 「이 턴이 이 행위를 해도 되는가」를 한 곳에서 답하는 **순수 함수**다. DB·시계·환경을 읽지 않는다.
//!
//! - 묻는 것: 행위([`Act`]) + 턴 임대([`Lease`]) + 사실([`Facts`], 부르는 쪽이 찾아 온 승인과 파일 대조 결과).
//! - 답: [`Verdict::Open`](연 승인 하나의 id 와 종류) 또는 [`Verdict::Closed`](까닭 + 세울 수 있는 카드).
//! - 명령을 읽는 규칙과 가장 긴 승인은 `harkroom_proto::command_line` 이 정한다. 여기에 다시 적지 않는다.
//! - 「읽기만」 라벨은 승인을 대신하지 않는다 — 승인이 없으면 읽기만 하는 명령도 닫힌다.
//! - 순서: 임대 → 안 이어진 행위 → 래퍼로만 → 승인의 유무·기간·파일 → 열림. 앞에서 닫히면 끝이다.
//! - 승인이 여럿 맞으면 긴 것부터 본다([`Term::rank`]) — 부르는 쪽이 준 순서는 같은 종류 안에서만 뜻이 있다.
//! - 줄이 도는 OS 를 모르면 맥과 linux 로 다 읽어 더 닫힌 쪽을 쓴다.
//! - 머지·push·외부 API·비밀은 입력 꼴만 있다. 이 입구로 옮기기 전에는 늘 [`Reason::NotConnected`] 로 닫는다.
use harkroom_proto::command_line::{Longest, longest_approval, read_line};
use harkroom_proto::readonly_command::Os;

/// 하려는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act<'a> {
    /// 셸 줄 전체(조각 따로가 아니다)와 그것이 도는 기기의 OS(모르면 `None`).
    Command {
        line: &'a str,
        os: Option<Os>,
    },
    Merge {
        repo: &'a str,
        number: i64,
        head: &'a str,
    },
    Push {
        repo: &'a str,
        branch: &'a str,
    },
    Api {
        connector: &'a str,
        method: &'a str,
        path: &'a str,
    },
    Secret {
        name: &'a str,
    },
}

/// 턴 임대에서 읽은 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    pub agent: &'a str,
    pub channel: Option<&'a str>,
    pub thread: Option<&'a str>,
    /// 그 에이전트·그 기기의 것이고, 안 끝났고, 기한이 남았는가.
    pub live: bool,
}

/// 승인의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Term {
    Once,
    Turn,
    /// 이미 있는 1시간 승인. 읽기만 하고 새 카드로는 내놓지 않는다.
    Hour,
    SevenDays,
    /// 위임장 줄. 읽기만 하고 새 카드로는 내놓지 않는다.
    Mandate,
}

impl Term {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Turn => "turn",
            Self::Hour => "hour",
            Self::SevenDays => "seven_days",
            Self::Mandate => "mandate",
        }
    }

    /// 보는 순서 — 긴 승인이 있으면 짧은 것을 아낀다.
    const fn rank(self) -> u8 {
        match self {
            Self::SevenDays | Self::Mandate => 0,
            Self::Hour => 1,
            Self::Turn => 2,
            Self::Once => 3,
        }
    }

    /// 이 줄에 둘 수 있는 승인인가. 1회·이번 턴보다 긴 것은 7일과 같은 기준으로 본다.
    fn fits(self, longest: Longest, exact: bool) -> bool {
        match (self, longest) {
            (_, Longest::WrapperOnly) => false,
            (Self::Once | Self::Turn, _) => true,
            (_, Longest::OnceOrTurn) => false,
            (_, Longest::SevenDaysExact) => exact,
            (_, Longest::SevenDays) => true,
        }
    }
}

/// 승인 때 잰 파일과 지금 잰 파일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    Same,
    Changed,
    /// 견줄 파일이 없다.
    NotApplicable,
}

/// 승인이 줄의 어디에 맞았는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covers {
    Line,
    /// `|` 앞의 첫 조각만.
    FirstSegment,
}

/// 부르는 쪽이 찾은, 지금 살아 있고 이 행위에 맞는 승인 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval<'a> {
    /// 그 승인 줄의 id. 열면 이 줄 하나만 쓴다.
    pub id: &'a str,
    pub term: Term,
    /// 카드의 명령 그대로와 맞았는가(앞부분 꼴이면 `false`).
    pub exact: bool,
    pub covers: Covers,
    pub files: Files,
}

/// 부르는 쪽이 확인한 사실.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts<'a> {
    pub approvals: &'a [Approval<'a>],
}

/// 닫은 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    LeaseInvalid,
    /// 승인으로 열지 않는다 — 래퍼로만.
    WrapperOnly,
    FilesChanged,
    /// 승인은 있지만 이 줄에 둘 수 있는 것이 아니다.
    ApprovalNotAllowed,
    NoApproval,
    /// 아직 이 입구로 옮기지 않은 행위.
    NotConnected,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LeaseInvalid => "lease_invalid",
            Self::WrapperOnly => "wrapper_only",
            Self::FilesChanged => "files_changed",
            Self::ApprovalNotAllowed => "approval_not_allowed",
            Self::NoApproval => "no_approval",
            Self::NotConnected => "not_connected",
        }
    }
}

/// 세울 수 있는 카드의 선택지.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    Once,
    Turn,
    /// 7일, 카드의 명령 그대로만.
    SevenDaysExact,
    SevenDays,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict<'a> {
    /// `id` 는 연 승인 줄이다. `files_changed` 는 승인 뒤 파일이 바뀌었다는 표시다 — 7일·위임장은 그것으로 닫지 않는다.
    Open {
        id: &'a str,
        term: Term,
        files_changed: bool,
    },
    Closed {
        reason: Reason,
        cards: &'static [Card],
    },
}

fn closed(reason: Reason, cards: &'static [Card]) -> Verdict<'static> {
    Verdict::Closed { reason, cards }
}

fn cards_for(longest: Longest) -> &'static [Card] {
    match longest {
        Longest::WrapperOnly => &[],
        Longest::OnceOrTurn => &[Card::Once, Card::Turn],
        Longest::SevenDaysExact => &[Card::Once, Card::Turn, Card::SevenDaysExact],
        Longest::SevenDays => &[Card::Once, Card::Turn, Card::SevenDays],
    }
}

/// 판정한다.
pub fn judge<'a>(act: Act<'_>, lease: &Lease<'_>, facts: &Facts<'a>) -> Verdict<'a> {
    if !lease.live {
        return closed(Reason::LeaseInvalid, &[]);
    }
    match act {
        Act::Command { line, os } => command(line, os, facts),
        Act::Merge { .. } | Act::Push { .. } | Act::Api { .. } | Act::Secret { .. } => {
            closed(Reason::NotConnected, &[])
        }
    }
}

/// 줄 하나에서 읽은 것: 가장 긴 승인과, 첫 조각의 승인으로 전체를 여는가.
fn read(line: &str, os: Os) -> (Longest, bool) {
    // 못 읽은 줄도 카드를 세우는 쪽과 같은 값을 쓴다.
    read_line(line, os).map_or_else(
        || (longest_approval(line, os), false),
        |l| (l.longest, l.opens_with_first_approval()),
    )
}

fn stricter(a: Longest, b: Longest) -> Longest {
    let rank = |l| match l {
        Longest::WrapperOnly => 0,
        Longest::OnceOrTurn => 1,
        Longest::SevenDaysExact => 2,
        Longest::SevenDays => 3,
    };
    if rank(a) <= rank(b) { a } else { b }
}

fn command<'a>(line: &str, os: Option<Os>, facts: &Facts<'a>) -> Verdict<'a> {
    let (longest, first_opens) = match os {
        Some(os) => read(line, os),
        None => {
            let (mac, linux) = (read(line, Os::Mac), read(line, Os::Linux));
            (stricter(mac.0, linux.0), mac.1 && linux.1)
        }
    };
    if longest == Longest::WrapperOnly {
        return closed(Reason::WrapperOnly, &[]);
    }
    let cards = cards_for(longest);
    let mut reason = Reason::NoApproval;
    let in_order = (0..=Term::Once.rank())
        .flat_map(|r| facts.approvals.iter().filter(move |a| a.term.rank() == r));
    for a in in_order {
        if !a.term.fits(longest, a.exact) || (a.covers == Covers::FirstSegment && !first_opens) {
            if reason == Reason::NoApproval {
                reason = Reason::ApprovalNotAllowed;
            }
            continue;
        }
        let files_changed = a.files == Files::Changed;
        if files_changed && !matches!(a.term, Term::SevenDays | Term::Mandate) {
            reason = Reason::FilesChanged;
            continue;
        }
        return Verdict::Open {
            id: a.id,
            term: a.term,
            files_changed,
        };
    }
    closed(reason, cards)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE: Lease<'_> = Lease {
        agent: "a",
        channel: Some("c"),
        thread: Some("t"),
        live: true,
    };

    fn ap(term: Term, exact: bool, covers: Covers) -> Approval<'static> {
        Approval {
            id: term.as_str(),
            term,
            exact,
            covers,
            files: Files::Same,
        }
    }

    fn ask<'a>(line: &str, approvals: &'a [Approval<'a>]) -> Verdict<'a> {
        judge(
            Act::Command {
                line,
                os: Some(Os::Mac),
            },
            &LIVE,
            &Facts { approvals },
        )
    }

    fn open(term: Term) -> Verdict<'static> {
        Verdict::Open {
            id: term.as_str(),
            term,
            files_changed: false,
        }
    }

    fn reason(v: Verdict<'_>) -> Reason {
        match v {
            Verdict::Closed { reason, .. } => reason,
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn 승인이_없으면_읽기만_하는_명령도_닫는다() {
        assert_eq!(
            ask("kubectl get pods", &[]),
            closed(
                Reason::NoApproval,
                &[Card::Once, Card::Turn, Card::SevenDays]
            )
        );
        assert_eq!(
            ask("make test", &[]),
            closed(
                Reason::NoApproval,
                &[Card::Once, Card::Turn, Card::SevenDaysExact]
            )
        );
        for line in ["bash x.sh", "make a && make b"] {
            assert_eq!(
                ask(line, &[]),
                closed(Reason::NoApproval, &[Card::Once, Card::Turn]),
                "{line}"
            );
        }
    }

    #[test]
    fn 래퍼로만인_줄은_어떤_승인으로도_안_열고_카드도_없다() {
        for term in [Term::Once, Term::Turn, Term::SevenDays] {
            assert_eq!(
                ask("git push origin x", &[ap(term, true, Covers::Line)]),
                closed(Reason::WrapperOnly, &[])
            );
        }
    }

    #[test]
    fn 못_읽은_줄도_래퍼로만인_일이_들었으면_닫는다() {
        let once = [ap(Term::Once, true, Covers::Line)];
        for line in ["make a && git push origin x", "cd r; gh pr merge 1"] {
            assert_eq!(ask(line, &once), closed(Reason::WrapperOnly, &[]), "{line}");
        }
    }

    #[test]
    fn 준_순서와_상관없이_긴_승인부터_쓴다() {
        let all = [Term::Once, Term::Turn, Term::Hour, Term::SevenDays];
        let list: Vec<_> = all.map(|t| ap(t, true, Covers::Line)).into();
        for n in (1..=all.len()).rev() {
            assert_eq!(ask("make test", &list[..n]), open(all[n - 1]));
        }
    }

    #[test]
    fn 승인의_기간은_줄의_가장_긴_승인을_넘지_못한다() {
        let week = [ap(Term::SevenDays, true, Covers::Line)];
        let prefix = [ap(Term::SevenDays, false, Covers::Line)];
        assert_eq!(ask("make test", &week), open(Term::SevenDays));
        assert_eq!(
            reason(ask("make test", &prefix)),
            Reason::ApprovalNotAllowed
        );
        assert_eq!(ask("kubectl get pods", &prefix), open(Term::SevenDays));
        for line in ["bash x.sh", "make a && make b"] {
            assert_eq!(
                reason(ask(line, &week)),
                Reason::ApprovalNotAllowed,
                "{line}"
            );
            assert_eq!(
                ask(line, &[ap(Term::Once, true, Covers::Line)]),
                open(Term::Once),
                "{line}"
            );
        }
    }

    #[test]
    fn 첫_조각의_승인은_뒤가_모두_보기_목록일_때만_전체를_연다() {
        let first = [ap(Term::Turn, true, Covers::FirstSegment)];
        assert_eq!(ask("make test | tail -5", &first), open(Term::Turn));
        for line in ["make test | tee a.txt", "make test | head -5", "make test"] {
            assert_eq!(
                reason(ask(line, &first)),
                Reason::ApprovalNotAllowed,
                "{line}"
            );
        }
    }

    #[test]
    fn 임대가_죽었으면_승인이_있어도_닫는다() {
        let once = [ap(Term::Once, true, Covers::Line)];

        let dead = Lease {
            live: false,
            ..LIVE
        };
        let facts = Facts { approvals: &once };
        let act = Act::Command {
            line: "ls",
            os: Some(Os::Mac),
        };
        assert_eq!(judge(act, &dead, &facts), closed(Reason::LeaseInvalid, &[]));
    }

    #[test]
    fn 안_옮긴_행위는_승인이_있어도_닫는다() {
        let once = [ap(Term::Once, true, Covers::Line)];
        let facts = Facts { approvals: &once };
        for act in [
            Act::Merge {
                repo: "o/r",
                number: 1,
                head: "h",
            },
            Act::Push {
                repo: "o/r",
                branch: "b",
            },
            Act::Api {
                connector: "x",
                method: "GET",
                path: "/",
            },
            Act::Secret {
                name: "example-key",
            },
        ] {
            assert_eq!(judge(act, &LIVE, &facts), closed(Reason::NotConnected, &[]));
        }
    }

    #[test]
    fn 파일이_바뀌면_짧은_승인은_닫고_7일은_표시만_한다() {
        let with = |term| {
            [Approval {
                files: Files::Changed,
                ..ap(term, true, Covers::Line)
            }]
        };
        for term in [Term::Once, Term::Turn, Term::Hour] {
            assert_eq!(
                reason(ask("make test", &with(term))),
                Reason::FilesChanged,
                "{term:?}"
            );
        }
        for term in [Term::SevenDays, Term::Mandate] {
            assert_eq!(
                ask("make test", &with(term)),
                Verdict::Open {
                    id: term.as_str(),
                    term,
                    files_changed: true
                }
            );
        }
        let none = [Approval {
            files: Files::NotApplicable,
            ..ap(Term::Once, true, Covers::Line)
        }];
        assert_eq!(ask("make test", &none), open(Term::Once));
    }

    #[test]
    fn 한_시간과_위임장은_7일과_같은_기준이고_카드로는_안_나온다() {
        for term in [Term::Hour, Term::Mandate] {
            let a = [ap(term, true, Covers::Line)];
            assert_eq!(ask("kubectl get pods", &a), open(term));
            assert_eq!(ask("make test", &a), open(term));
            assert_eq!(
                ask("bash x.sh", &a),
                closed(Reason::ApprovalNotAllowed, &[Card::Once, Card::Turn])
            );
        }
    }

    #[test]
    fn 맞지_않는_승인_뒤의_맞는_승인으로_연다() {
        let two = [
            ap(Term::SevenDays, true, Covers::Line),
            ap(Term::Once, true, Covers::Line),
        ];
        assert_eq!(ask("bash x.sh", &two), open(Term::Once));
    }

    #[test]
    fn 같은_종류가_둘이면_연_줄의_id_를_말한다() {
        let with = |id, files| Approval {
            id,
            files,
            ..ap(Term::Once, true, Covers::Line)
        };
        let opened = |two: &[Approval<'_>]| match ask("bash x.sh", two) {
            Verdict::Open { id, .. } => id.to_owned(),
            v => panic!("{v:?}"),
        };
        assert_eq!(
            opened(&[with("a", Files::Same), with("b", Files::Same)]),
            "a"
        );
        assert_eq!(
            opened(&[with("a", Files::Changed), with("b", Files::Same)]),
            "b"
        );
    }

    #[test]
    fn os_를_모르면_더_닫힌_쪽이다() {
        // `tail -r` 은 맥에서만 보기 조각이다.
        let first = [ap(Term::Turn, true, Covers::FirstSegment)];
        let on = |os| {
            judge(
                Act::Command {
                    line: "make test | tail -r",
                    os,
                },
                &LIVE,
                &Facts { approvals: &first },
            )
        };
        assert_eq!(on(Some(Os::Mac)), open(Term::Turn));
        assert_eq!(reason(on(Some(Os::Linux))), Reason::ApprovalNotAllowed);
        assert_eq!(on(None), on(Some(Os::Linux)));
    }
}
