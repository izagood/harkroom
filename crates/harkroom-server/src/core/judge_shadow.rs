//! 새 판정([`super::judge`])을 지금 길의 답 옆에서 견준다 — `POST /agent/command-grants/match` 가 **답을 정한 뒤**에만 돈다.
//!
//! - 스위치 [`super::switches::JUDGE`] 가 `shadow`·`on` 일 때만. 답은 그대로이고, 떼어 놓은 작업이라 실패·지연이 답에 닿지 않는다.
//! - 승인을 다시 찾지 않는다. 찾는 문장이 1회 승인을 쓰므로, 지금 길이 찾은 결과([`Seen`])를 그대로 받는다.
//! - 측정 줄 둘: [`KIND_JUDGE_MATCH`](승인을 찾는 데 걸린 µs)와 [`KIND_JUDGE_SHADOW`](새 판정에 걸린 µs, 갈래, 까닭).
//!   명령 원문·지문은 싣지 않는다.
//! - 갈래: `same` · `stricter`(지금 열림, 새로 닫힘) · `looser`(지금 닫힘, 새로 열림 — 0 이어야 한다) · `uncompared`(승인을 찾기
//!   전에 거절됐다). 0건은 「차이 없음」이 아니라 「견준 것이 없음」일 수 있으니 건수를 같이 읽는다.
use super::judge::{Act, Approval, Covers, Facts, Files, Lease, Term, Verdict, judge};
use super::measure::Event;
use serde_json::json;
use std::time::{Duration, Instant};

pub use super::measure::{KIND_JUDGE_MATCH, KIND_JUDGE_SHADOW};

/// 지금 길이 본 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// 승인을 찾기 전에 거절했다 — 까닭 코드.
    Skipped(&'static str),
    /// 승인을 찾아 봤다.
    Looked {
        command: String,
        /// 찾은 승인. 없으면 `None`. 스위치가 `on` 이면 판정이 닫아 쓰지 않은 것일 수 있다.
        hit: Option<Hit>,
        took: Duration,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub term: Term,
    /// 견준 파일이 있었는가(있었으면 찾는 문장이 지문까지 맞춘 것이다).
    pub has_files: bool,
}

pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::JUDGE, Some(agent)) != "off"
}

/// 지금 답과 새 답(순수).
pub fn branch(now: bool, new: bool) -> &'static str {
    match (now, new) {
        (true, false) => "stricter",
        (false, true) => "looser",
        _ => "same",
    }
}

fn micros(d: Duration) -> i64 {
    i64::try_from(d.as_micros()).unwrap_or(i64::MAX)
}

/// 측정 줄들(시계 말고는 순수).
pub fn events(agent: &str, channel: Option<&str>, thread: Option<&str>, seen: &Seen) -> Vec<Event> {
    let event = |kind, value, detail| Event {
        kind,
        account_id: Some(agent.to_owned()),
        channel_id: channel.map(str::to_owned),
        thread_root_id: thread.map(str::to_owned),
        ref_id: None,
        value,
        detail: Some(detail),
    };
    let (command, hit, took) = match seen {
        Seen::Skipped(why) => {
            return vec![event(
                KIND_JUDGE_SHADOW,
                None,
                json!({ "branch": "uncompared", "reason": why }),
            )];
        }
        Seen::Looked { command, hit, took } => (command, hit, took),
    };
    let approval = hit.map(|h| Approval {
        // 기록에는 어느 줄인지 남기지 않는다.
        id: "",
        term: h.term,
        exact: true,
        covers: Covers::Line,
        files: if h.has_files {
            Files::Same
        } else {
            Files::NotApplicable
        },
    });
    let t = Instant::now();
    let verdict = judge(
        // 기기의 OS 는 본문에 아직 없다.
        Act::Command {
            line: command,
            os: None,
        },
        &Lease {
            agent,
            channel,
            thread,
            live: true,
        },
        &Facts {
            approvals: approval.as_slice(),
        },
    );
    let judged = micros(t.elapsed());
    let (new, reason) = match verdict {
        Verdict::Open { term, .. } => (true, term.as_str()),
        Verdict::Closed { reason, .. } => (false, reason.as_str()),
    };
    vec![
        event(
            KIND_JUDGE_MATCH,
            Some(micros(*took)),
            json!({ "branch": if hit.is_some() { "hit" } else { "miss" } }),
        ),
        event(
            KIND_JUDGE_SHADOW,
            Some(judged),
            json!({ "branch": branch(hit.is_some(), new), "reason": reason }),
        ),
    ]
}

/// 답을 정한 뒤 부른다. 기다리지 않는다.
pub fn note(agent: &str, channel: Option<&str>, thread: Option<&str>, seen: Seen) {
    if !on(agent) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let agent = agent.to_owned();
    let (channel, thread) = (channel.map(str::to_owned), thread.map(str::to_owned));
    rt.spawn(async move {
        for e in events(&agent, channel.as_deref(), thread.as_deref(), &seen) {
            super::measure::record(e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looked(command: &str, hit: Option<Hit>) -> Vec<Event> {
        let seen = Seen::Looked {
            command: command.into(),
            hit,
            took: Duration::from_micros(42),
        };
        events("a", Some("c"), Some("t"), &seen)
    }

    fn detail(e: &Event) -> (String, String) {
        let d = e.detail.as_ref().unwrap();
        let s = |k: &str| d[k].as_str().unwrap_or("").to_owned();
        (s("branch"), s("reason"))
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    const ONCE: Hit = Hit {
        term: Term::Once,
        has_files: true,
    };

    #[test]
    fn 갈래는_방향을_말한다() {
        assert_eq!(branch(true, true), "same");
        assert_eq!(branch(false, false), "same");
        assert_eq!(branch(true, false), "stricter");
        assert_eq!(branch(false, true), "looser");
    }

    #[test]
    fn 찾은_결과를_그대로_판정에_넘긴다() {
        let hour = Hit {
            term: Term::Hour,
            ..ONCE
        };
        for (line, hit, want) in [
            ("kubectl get pods", Some(ONCE), pair("same", "once")),
            ("kubectl get pods", Some(hour), pair("same", "hour")),
            ("kubectl get pods", None, pair("same", "no_approval")),
            (
                "bash x.sh",
                Some(hour),
                pair("stricter", "approval_not_allowed"),
            ),
            (
                "git push origin x",
                Some(ONCE),
                pair("stricter", "wrapper_only"),
            ),
            ("git push origin x", None, pair("same", "wrapper_only")),
        ] {
            let e = looked(line, hit);
            assert_eq!(e.len(), 2);
            assert_eq!((e[0].kind, e[0].value), (KIND_JUDGE_MATCH, Some(42)));
            assert_eq!(e[1].kind, KIND_JUDGE_SHADOW);
            assert_eq!(detail(&e[1]), want, "{line}");
        }
    }

    #[test]
    fn 승인이_없는데_새로_여는_줄은_없다() {
        for line in ["ls", "make test", "bash x.sh", "a && b", "gh pr merge 1"] {
            assert_eq!(detail(&looked(line, None)[1]).0, "same", "{line}");
        }
    }

    #[test]
    fn 찾기_전에_거절된_줄은_견주지_않는다() {
        let e = events("a", None, None, &Seen::Skipped("file_list"));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].value, None);
        assert_eq!(detail(&e[0]), pair("uncompared", "file_list"));
    }

    #[test]
    fn 명령_원문은_싣지_않는다() {
        for e in looked("kubectl get pods -n example-ns", Some(ONCE)) {
            assert!(!format!("{e:?}").contains("example-ns"));
        }
    }
}
