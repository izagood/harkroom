//! C2 — **글자 멘션 깨움 걷기**. 에이전트가 쓴 글 본문의 `@handle` 은 에이전트를 깨우지 않는다(inbox 항목·깨움·회신권·암묵 위임을
//! 만들지 않는다). 에이전트가 에이전트를 부르는 길은 `agent.call` 도구다.
//!
//! - 스위치가 없다 — 늘 걷는다(옛 `HARKROOM_TEXT_MENTION_WAKE` 는 읽지 않는다, FX3b).
//! - 집합(`@group`)·`@channel` 은 받는 사람을 호출함 쓰기([`super::mention_fanout`])에서 펼치므로, 거기서 에이전트를 빼라는
//!   표지(`skip_agent_fanout`)만 남긴다. 사람 수신자는 그대로 받는다.
//! - 판정은 순수 함수 [`wakes`] 하나다(저자 종류·대상 종류·글이 생긴 길 → 깨움 여부).
//! - **새 길을 열지 않는다** — 호출 게이트([`super::mention_calls::resolve`])가 이미 정한 부름에서 **빼기만** 한다.
//! - 걷은 멘션은 C1 경고(`mention_not_called`, 이유 [`REASON`])로 부른 쪽에 돌아가고, 건수는 `measure_event` 에 갈래·수만 남는다.
use super::mention_calls::Resolved;
use super::mention_parse::TargetKind;

/// 걷은 멘션의 경고 이유(`warnings[].reason`).
pub const REASON: &str = "text_mention_off";

/// 글쓴이 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    Human,
    Agent,
}

/// 멘션 대상 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Callee {
    Human,
    Agent,
    /// 팀 — 팀원은 에이전트뿐이다.
    Team,
}

/// 글이 생긴 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// 본문을 글쓴이가 그대로 적은 글(`message.post`·`progress`·`turn.wake`·REST·`message.report`/`fail`·카드).
    Text,
    /// 도구가 `to` 인자로 대상을 정한 호출 — `agent.call`(자기 조각·의무 있는 부름·위임 글) 뿐이다.
    /// `message.report`/`fail`·`message.ask`·권한·묶음 카드는 본문을 에이전트가 적으므로 [`Route::Text`] 다(FX3c).
    /// 카드의 `to` 로 정한 받는 계정은 [`apply`] 의 `keep` 으로 남긴다.
    Tool,
    /// 시스템 줄·서버 알림 줄·계획 자동 진행 깨움.
    System,
}

/// 글이 생긴 꼴 — [`route_of`] 의 입력(`msg_post::Origin` 의 표지에서 짓는다).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shape {
    /// 시스템 줄·서버 알림 줄·계획 자동 진행 깨움.
    pub system: bool,
    /// `agent.call` 이 `to` 인자로 지은 글(머리 멘션·자기 조각·의무 있는 부름·위임 글).
    pub agent_call: bool,
    /// 결과를 닫는 글(`message.report`·`message.fail`).
    pub result: bool,
    /// 카드(`message.ask`·권한 카드·묶음 카드 — 서비스 호출 포함).
    pub card: bool,
}

/// 글이 생긴 길. FX3c — 결과 글·카드는 본문을 에이전트가 적으므로 [`Route::Text`] 다. [`Route::Tool`] 은 `agent.call` 뿐이다.
pub fn route_of(s: Shape) -> Route {
    match s {
        Shape { system: true, .. } => Route::System,
        Shape {
            agent_call: true, ..
        } => Route::Tool,
        // 결과 글·카드도, 맨 글도 같다 — 본문을 에이전트가 적었다.
        Shape { result, card, .. } => {
            let _ = (result, card);
            Route::Text
        }
    }
}

/// 이 멘션이 대상을 깨우는가. 걷는 것은 「에이전트가 글자로 적은 에이전트·팀 멘션」 하나뿐이다.
pub fn wakes(author: Author, callee: Callee, route: Route) -> bool {
    !(author == Author::Agent && callee != Callee::Human && route == Route::Text)
}

/// 걷은 것 — 갈래별 수.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stripped {
    pub accounts: usize,
    pub teams: usize,
}

/// 판정([`wakes`])대로 부름에서 에이전트 계정·팀을 뺀다. 사람 계정 부름은 그대로다. 뺀 계정은 `missed_handles` 에 [`REASON`] 으로 싣는다
/// (게이트가 이미 막은 계정·글쓴이 자신은 싣지 않는다 — 앞의 것은 이미 `gate_denied` 경고가 있다).
/// 뒤따르는 inbox 넣기·회신권·암묵 위임은 모두 `called_ids`·`team_plans`·`target_call` 만 보므로 뺀 대상에는 아무것도 서지 않는다.
/// `keep` — 도구 인자로 정한 받는 계정(카드의 `to`, FX3c). 글자 멘션이어도 걷지 않는다.
pub fn apply(
    author: Author,
    route: Route,
    author_id: &str,
    keep: Option<&str>,
    r: &mut Resolved,
) -> Stripped {
    let mut out = Stripped::default();
    if !wakes(author, Callee::Agent, route) {
        type Calls = Vec<(String, String)>;
        let (kept, agents): (Calls, Calls) = std::mem::take(&mut r.called_agents)
            .into_iter()
            .partition(|(a, _)| keep == Some(a.as_str()));
        r.called_agents = kept;
        r.called_ids
            .retain(|id| !agents.iter().any(|(a, _)| a == id));
        for (id, handle) in &agents {
            if id == author_id || r.denied_ids.contains(id) {
                continue;
            }
            out.accounts += 1;
            if !r.missed_handles.iter().any(|(h, _)| h == handle) {
                r.missed_handles.push((handle.clone(), REASON));
            }
        }
    }
    if !wakes(author, Callee::Team, route) {
        // 집합(`@group`)·`@channel` 은 받는 사람을 호출함 쓰기에서 펼친다 — 거기서 에이전트를 빼도록 표지만 남긴다.
        r.skip_agent_fanout = true;
        let before = r.target_call.len();
        r.target_call.retain(|t| t.kind != TargetKind::Team);
        out.teams = before - r.target_call.len();
        r.team_plans.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::mention_calls::TeamPlan;
    use crate::core::mention_parse::Target;
    use std::collections::HashSet;

    #[test]
    fn decision_table() {
        use Author as A;
        use Callee as C;
        use Route as R;
        // (저자, 대상, 길) → 깨움.
        let table = [
            // 걷음 — 에이전트 글의 글자 멘션만 에이전트·팀을 못 깨운다.
            (A::Agent, C::Agent, R::Text, false),
            (A::Agent, C::Team, R::Text, false),
            // ① 사람 글은 그대로.
            (A::Human, C::Agent, R::Text, true),
            (A::Human, C::Team, R::Text, true),
            (A::Human, C::Human, R::Text, true),
            // ② 에이전트 글이 사람을 멘션.
            (A::Agent, C::Human, R::Text, true),
            // ③ 도구가 만든 호출.
            (A::Agent, C::Agent, R::Tool, true),
            (A::Agent, C::Team, R::Tool, true),
            (A::Agent, C::Human, R::Tool, true),
            // ④⑤ 시스템·자동 진행 줄.
            (A::Agent, C::Agent, R::System, true),
            (A::Human, C::Agent, R::System, true),
            (A::Agent, C::Team, R::System, true),
        ];
        for (a, c, r, want) in table {
            assert_eq!(wakes(a, c, r), want, "{a:?} {c:?} {r:?}");
        }
    }

    fn resolved() -> Resolved {
        Resolved {
            normalized_body: "@bot @blocked @human @squad 봐줘".into(),
            account_handles: HashSet::new(),
            called_ids: vec!["bot".into(), "blocked".into(), "human".into()],
            called_agents: vec![
                ("bot".into(), "bot".into()),
                ("blocked".into(), "blocked".into()),
            ],
            denied_ids: HashSet::from(["blocked".to_string()]),
            team_plans: vec![TeamPlan {
                team_id: "t1".into(),
                recipients: vec!["m1".into()],
                via_lead: false,
            }],
            target_call: vec![
                Target {
                    kind: TargetKind::Team,
                    id: "t1".into(),
                },
                Target {
                    kind: TargetKind::Group,
                    id: "g1".into(),
                },
            ],
            channel_called: false,
            skip_agent_fanout: false,
            call_meta: serde_json::Map::new(),
            missed: Vec::new(),
            missed_handles: vec![("blocked".into(), "gate_denied")],
            external: vec![],
        }
    }

    #[test]
    fn human_tool_system_untouched() {
        for (a, route) in [
            (Author::Human, Route::Text),
            (Author::Agent, Route::Tool),
            (Author::Agent, Route::System),
        ] {
            let mut r = resolved();
            assert_eq!(apply(a, route, "me", None, &mut r), Stripped::default());
            assert_eq!(r, resolved(), "{a:?} {route:?}");
        }
    }

    /// 걷으면 에이전트·팀 부름이 빠지고 사람 부름·집합은 남는다. 암묵 위임·회신권은 `called_ids` 에서 담당을 고르므로
    /// (`msg_post` 의 `called_ids ∩ inbox 가 간 계정`) 걷힌 에이전트에게는 의무가 서지 않는다 — 남는 것은 사람뿐이다.
    #[test]
    fn agent_text_mentions_stripped_and_no_obligation_candidates() {
        let mut r = resolved();
        let s = apply(Author::Agent, Route::Text, "me", None, &mut r);
        assert_eq!(
            s,
            Stripped {
                accounts: 1,
                teams: 1
            }
        );
        assert_eq!(r.called_ids, vec!["human".to_string()]);
        assert!(r.team_plans.is_empty());
        assert_eq!(r.target_call.len(), 1);
        assert_eq!(r.target_call[0].kind, TargetKind::Group);
        // 집합은 남지만 펼칠 때 에이전트를 빼라는 표지가 선다.
        assert!(r.skip_agent_fanout);
        // 경고 — 게이트가 막은 것은 옛 이유 그대로, 걷힌 것은 새 이유.
        assert_eq!(
            r.missed_handles,
            vec![
                ("blocked".to_string(), "gate_denied"),
                ("bot".to_string(), REASON)
            ]
        );
        // 암묵 위임 담당 후보(에이전트)가 없다.
        let agents = ["bot", "blocked"];
        assert!(!r.called_ids.iter().any(|c| agents.contains(&c.as_str())));
    }

    /// FX3c — 도구 글(결과·카드)도 본문의 글자 @에이전트로는 깨우지 않는다. `agent.call` 만 도구 길이다.
    #[test]
    fn route_table_tool_posts_are_text() {
        let none = Shape::default();
        let table = [
            // (글, 꼴, 길)
            ("message.post", none, Route::Text),
            (
                "message.report",
                Shape {
                    result: true,
                    ..none
                },
                Route::Text,
            ),
            (
                "message.fail",
                Shape {
                    result: true,
                    ..none
                },
                Route::Text,
            ),
            ("message.ask", Shape { card: true, ..none }, Route::Text),
            ("permission card", Shape { card: true, ..none }, Route::Text),
            ("askBundle card", Shape { card: true, ..none }, Route::Text),
            (
                "agent.call",
                Shape {
                    agent_call: true,
                    ..none
                },
                Route::Tool,
            ),
            (
                "agent.call report-closing",
                Shape {
                    agent_call: true,
                    result: true,
                    ..none
                },
                Route::Tool,
            ),
            (
                "system line",
                Shape {
                    system: true,
                    ..none
                },
                Route::System,
            ),
            (
                "notice with card",
                Shape {
                    system: true,
                    card: true,
                    ..none
                },
                Route::System,
            ),
        ];
        for (what, shape, want) in table {
            assert_eq!(route_of(shape), want, "{what}");
        }
        // 에이전트가 쓴 결과 글·카드 본문의 @에이전트·@팀 은 깨우지 않는다.
        for shape in [
            Shape {
                result: true,
                ..none
            },
            Shape { card: true, ..none },
        ] {
            assert!(!wakes(Author::Agent, Callee::Agent, route_of(shape)));
            assert!(!wakes(Author::Agent, Callee::Team, route_of(shape)));
            assert!(wakes(Author::Agent, Callee::Human, route_of(shape)));
        }
    }

    /// FX3c — 카드의 `to` 로 정한 받는 계정은 걷지 않고, 본문에 함께 적힌 다른 @에이전트만 걷는다.
    #[test]
    fn card_to_target_kept() {
        let mut r = resolved();
        let s = apply(Author::Agent, Route::Text, "me", Some("bot"), &mut r);
        assert_eq!(s.accounts, 0);
        assert_eq!(r.called_ids, vec!["bot".to_string(), "human".to_string()]);
        assert_eq!(
            r.called_agents,
            vec![("bot".to_string(), "bot".to_string())]
        );
        // 게이트가 막은 계정은 그대로 막힌 채(옛 경고).
        assert_eq!(
            r.missed_handles,
            vec![("blocked".to_string(), "gate_denied")]
        );
    }
}
