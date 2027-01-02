//! 카드로 바꾸는 스위치의 순서 표와, 바꾼 뒤의 모습을 검사하는 판정(순수). 쓰는 길은 [`super::switch_card`] 다.
//!
//! - 표([`ROWS`])에 줄이 있는 스위치만 카드로 바꿀 수 있다. 앞 조건이 없으면 「없음」(`needs: &[]`)이라고 적는다.
//! - 검사는 「바꾼 뒤의 모습」 전체로 한다([`broken`]) — 전체 값과 예행 계정마다 따로 본다. 바꾸기 전부터 어긋나 있던 것은 이번 변경을
//!   막지 않는다([`plan`]): 급히 끄는 길이 다른 자리의 어긋남에 막히지 않게 한다.
//! - 등급이 [`Grade::CardOnly`] 인 스위치는 읽을 때도 같은 표를 본다([`super::switches`]).
use super::switches::{Switch, accept, find};
use std::collections::{BTreeMap, BTreeSet};

/// 순서 표 한 줄.
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub key: &'static str,
    /// 기본값이 아닐 때 앞 스위치가 가져야 하는 값.
    pub needs: &'static [(&'static str, &'static [&'static str])],
    /// 받는 값 전부 — 약한 것부터. 예행 값은 전체 값보다 약할 수 없다.
    pub strength: &'static [&'static str],
    /// 어느 쪽도 다른 쪽을 덮지 못하는 값 두 짝 — 서로 약한 것으로 본다.
    pub apart: &'static [(&'static str, &'static str)],
    /// 읽는 자리가 모두 계정별로 읽는가. 아니면 예행을 걸 수 없다.
    pub canary: bool,
    /// 지금 값을 모를 때(한 번도 못 읽음·순서가 어긋남)의 값. 등급이 `CardOnly` 인 스위치는 반드시 적는다.
    pub when_unknown: Option<&'static str>,
}

const ON: &[&str] = &["on"];
const OFF_ON: &[&str] = &["off", "on"];
const PRINCIPAL: &[(&str, &[&str])] = &[
    ("HARKROOM_PRINCIPAL_ASK", ON),
    ("HARKROOM_PRINCIPAL_WAKE", ON),
];

const fn row(
    key: &'static str,
    needs: &'static [(&'static str, &'static [&'static str])],
    strength: &'static [&'static str],
    canary: bool,
) -> Row {
    Row {
        key,
        needs,
        strength,
        apart: &[],
        canary,
        when_unknown: None,
    }
}

pub const ROWS: &[Row] = &[
    row("HARKROOM_PRINCIPAL_ASK", &[], OFF_ON, true),
    row("HARKROOM_PRINCIPAL_WAKE", &[], OFF_ON, true),
    row("HARKROOM_OWNER_ASK", PRINCIPAL, OFF_ON, true),
    // 밤 정리가 전체 값을 읽는다.
    row("HARKROOM_OWNER_MEMORY", PRINCIPAL, OFF_ON, false),
    row("HARKROOM_PRINCIPAL_READ", PRINCIPAL, OFF_ON, true),
    // `all` 은 `on` 의 가르기를 그대로 쓰므로 앞 조건도 같다. `refuse` 는 소유자 턴을, `all` 은 그 밖의 턴을 덜 좁힌다.
    Row {
        apart: &[("all", "refuse")],
        ..row(
            "HARKROOM_RELAY_OTHERS",
            PRINCIPAL,
            &["off", "on", "all", "refuse"],
            true,
        )
    },
    row("HARKROOM_GRANT_PRINCIPAL", PRINCIPAL, OFF_ON, true),
    row(
        "HARKROOM_DECIDE_STAGE",
        &[("HARKROOM_GRANT_PRINCIPAL", ON)],
        OFF_ON,
        true,
    ),
];

pub fn row_of(key: &str) -> Option<&'static Row> {
    ROWS.iter().find(|r| r.key == key)
}

/// 이 스위치가 순서 표에서 다른 스위치와 묶여 있는가.
pub fn tied(key: &str) -> bool {
    ROWS.iter()
        .any(|r| (r.key == key && !r.needs.is_empty()) || r.needs.iter().any(|n| n.0 == key))
}

fn rank(r: &Row, value: &str) -> usize {
    r.strength.iter().position(|v| *v == value).unwrap_or(0)
}

/// `a` 가 `b` 보다 약한 값인가([`Row::apart`] 의 짝은 서로 약하다). 표에 없는 스위치는 견주지 않는다.
pub fn weaker(key: &str, a: &str, b: &str) -> bool {
    row_of(key).is_some_and(|r| {
        rank(r, a) < rank(r, b) || r.apart.iter().any(|p| *p == (a, b) || *p == (b, a))
    })
}

/// 전체 값이 온 곳.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Table,
    Env,
    Default,
}

impl Source {
    pub fn code(self) -> &'static str {
        match self {
            Source::Table => "table",
            Source::Env => "env",
            Source::Default => "default",
        }
    }
}

/// 예행 줄 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canary {
    pub value: &'static str,
    /// 끝나는 시각(유닉스 ms).
    pub until: i64,
}

/// 순서 표에 있는 스위치 전부의 지금 모습. 만료된 예행 줄은 넣지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub all: BTreeMap<&'static str, (&'static str, Option<Source>)>,
    /// (스위치, 계정 id 소문자) → 예행.
    pub canary: BTreeMap<(&'static str, String), Canary>,
}

impl State {
    pub fn value(&self, sw: &Switch) -> &'static str {
        self.all.get(sw.key).map_or(sw.default, |v| v.0)
    }

    /// 그 계정에 유효한 값과, 예행에서 왔으면 그 끝.
    fn for_account(&self, sw: &Switch, account: &str) -> (&'static str, Option<i64>) {
        let all = self.value(sw);
        match self.canary.get(&(sw.key, account.to_owned())) {
            Some(c) if !weaker(sw.key, c.value, all) => (c.value, Some(c.until)),
            _ => (all, None),
        }
    }
}

/// 순서가 어긋난 곳 — (뒤 스위치, 앞 스위치, 계정). 계정이 비면 전체 값이다.
pub type Broken = BTreeSet<(&'static str, &'static str, String)>;

/// 어긋난 곳 전부. 전체 값은 전체 값끼리만 본다 — 앞이 예행으로만 켜진 것은 켜진 것이 아니다.
pub fn broken(s: &State) -> Broken {
    let mut out = Broken::new();
    let accounts: BTreeSet<&String> = s.canary.keys().map(|k| &k.1).collect();
    for r in ROWS {
        let Some(sw) = find(r.key) else { continue };
        for (need, values) in r.needs {
            let Some(before) = find(need) else { continue };
            if s.value(sw) != sw.default && !values.contains(&s.value(before)) {
                out.insert((r.key, need, String::new()));
            }
            for acc in &accounts {
                let (mine, until) = s.for_account(sw, acc);
                if mine == sw.default {
                    continue;
                }
                let (theirs, ends) = s.for_account(before, acc);
                let held = values.contains(&theirs);
                // 앞이 전체 값만으로 서 있지 않으면 앞의 예행이 먼저 끝나면 안 된다.
                let outlives = match (ends, until) {
                    (Some(e), Some(u)) => !values.contains(&s.value(before)) && u > e,
                    (Some(_), None) => !values.contains(&s.value(before)),
                    _ => false,
                };
                if !held || outlives {
                    out.insert((r.key, need, (*acc).clone()));
                }
            }
        }
    }
    out
}

/// 바꿀 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// 정한 계정에만 `until` 까지.
    Canary {
        key: String,
        value: String,
        accounts: Vec<String>,
        until: i64,
    },
    /// 전체 값.
    All { key: String, value: String },
    /// 전체를 기본값으로. `dependents` 면 이 스위치에 기대는 켜진 스위치까지 함께.
    Off { key: String, dependents: bool },
}

impl Op {
    pub fn key(&self) -> &str {
        match self {
            Op::Canary { key, .. } | Op::All { key, .. } | Op::Off { key, .. } => key,
        }
    }
}

/// 바꿀 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    UnknownSwitch,
    /// 순서 표에 줄이 없다.
    NotListed,
    BadValue,
    NoCanary,
    /// 전체 값보다 약한 예행.
    Weaker,
    AlreadySet,
    /// 앞 스위치가 켜져 있지 않다(또는 앞의 예행이 먼저 끝난다).
    NeedsEarlier,
    /// 이 스위치에 기대는 스위치가 켜져 있다.
    HasDependents,
}

impl No {
    pub fn code(self) -> &'static str {
        match self {
            No::UnknownSwitch => "unknown_switch",
            No::NotListed => "not_listed",
            No::BadValue => "bad_value",
            No::NoCanary => "canary_not_supported",
            No::Weaker => "weaker_than_all",
            No::AlreadySet => "already_set",
            No::NeedsEarlier => "needs_earlier_switch",
            No::HasDependents => "dependents_on",
        }
    }
}

/// 한 번의 변경이 표에 할 일.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Change {
    /// 전체 줄에 적을 값(스위치, 전 값, 전 값이 온 곳, 새 값).
    pub all: Vec<(&'static str, &'static str, Option<Source>, &'static str)>,
    /// 지울 예행 줄(스위치, 계정, 값, 끝).
    pub dropped: Vec<(&'static str, String, &'static str, i64)>,
    /// 세울 예행 줄(스위치, 계정, 그 계정의 전 값, 새 값, 끝).
    pub canary: Vec<(&'static str, String, &'static str, &'static str, i64)>,
}

/// 이 스위치에 직접·건너 기대는 것 전부.
fn dependents(key: &str) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    loop {
        let n = out.len();
        for r in ROWS {
            if r.needs.iter().any(|(k, _)| *k == key || out.contains(k)) {
                out.insert(r.key);
            }
        }
        if out.len() == n {
            return out;
        }
    }
}

/// 이 스위치와 앞뒤로 이어진 것 전부(자신 포함) — 「전」을 견주고 열린 시험을 보는 범위다.
pub fn related(key: &str) -> BTreeSet<&'static str> {
    let mut out: BTreeSet<&'static str> = row_of(key).map(|r| r.key).into_iter().collect();
    loop {
        let n = out.len();
        for r in ROWS {
            if out.contains(r.key) {
                out.extend(r.needs.iter().map(|x| x.0));
            } else if r.needs.iter().any(|x| out.contains(x.0)) {
                out.insert(r.key);
            }
        }
        if out.len() == n {
            return out;
        }
    }
}

/// 전체 값을 바꾸며 그 스위치의 예행 줄을 걷는다.
fn set_all(s: &mut State, c: &mut Change, sw: &'static Switch, value: &'static str) {
    let (old, src) = s.all.get(sw.key).copied().unwrap_or((sw.default, None));
    c.all.push((sw.key, old, src, value));
    s.all.insert(sw.key, (value, Some(Source::Table)));
    s.canary.retain(|k, v| {
        let keep = k.0 != sw.key;
        if !keep {
            c.dropped.push((sw.key, k.1.clone(), v.value, v.until));
        }
        keep
    });
}

/// 이 변경을 해도 되는가 — 되면 표에 할 일.
pub fn plan(before: &State, op: &Op) -> Result<Change, No> {
    let sw = find(op.key()).ok_or(No::UnknownSwitch)?;
    let r = row_of(sw.key).ok_or(No::NotListed)?;
    let (mut s, mut c) = (before.clone(), Change::default());
    match op {
        Op::Canary {
            value,
            accounts,
            until,
            ..
        } => {
            if !r.canary {
                return Err(No::NoCanary);
            }
            let value = accept(sw, value)
                .filter(|v| *v != sw.default)
                .ok_or(No::BadValue)?;
            if value == s.value(sw) {
                return Err(No::AlreadySet);
            }
            if weaker(sw.key, value, s.value(sw)) {
                return Err(No::Weaker);
            }
            for acc in accounts {
                let was = s.for_account(sw, acc).0;
                c.canary.push((sw.key, acc.clone(), was, value, *until));
                let line = Canary {
                    value,
                    until: *until,
                };
                s.canary.insert((sw.key, acc.clone()), line);
            }
        }
        Op::All { value, .. } => {
            let value = accept(sw, value)
                .filter(|v| *v != sw.default)
                .ok_or(No::BadValue)?;
            if value == s.value(sw) {
                return Err(No::AlreadySet);
            }
            set_all(&mut s, &mut c, sw, value);
        }
        Op::Off {
            dependents: with, ..
        } => {
            let live = |s: &State, sw: &Switch| {
                s.value(sw) != sw.default || s.canary.keys().any(|k| k.0 == sw.key)
            };
            let behind: Vec<&'static Switch> = dependents(sw.key)
                .into_iter()
                .filter_map(find)
                .filter(|d| live(&s, d))
                .collect();
            if !live(&s, sw) && (behind.is_empty() || !with) {
                return Err(No::AlreadySet);
            }
            if *with {
                for d in behind {
                    set_all(&mut s, &mut c, d, d.default);
                }
            }
            set_all(&mut s, &mut c, sw, sw.default);
        }
    }
    let old = broken(before);
    // 이미 어긋나 있던 것은 두되, 이 변경이 켜는 스위치의 것은 언제나 막는다.
    let turning_on = !matches!(op, Op::Off { .. });
    let now = broken(&s);
    let wrong: Vec<&str> = now
        .iter()
        .filter(|b| !old.contains(*b) || (turning_on && b.0 == sw.key))
        .map(|b| b.0)
        .collect();
    if wrong.contains(&sw.key) {
        return Err(No::NeedsEarlier);
    }
    if !wrong.is_empty() {
        return Err(No::HasDependents);
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::switches::{Grade, REGISTRY};

    const ASK: &str = "HARKROOM_PRINCIPAL_ASK";
    const WAKE: &str = "HARKROOM_PRINCIPAL_WAKE";
    const OWNER: &str = "HARKROOM_OWNER_ASK";
    const GRANT: &str = "HARKROOM_GRANT_PRINCIPAL";
    const STAGE: &str = "HARKROOM_DECIDE_STAGE";

    fn state(on: &[&str]) -> State {
        let mut s = State::default();
        for k in on {
            s.all
                .insert(find(k).unwrap().key, ("on", Some(Source::Env)));
        }
        s
    }
    fn with(mut s: State, key: &str, acc: &str, until: i64) -> State {
        let line = Canary { value: "on", until };
        s.canary.insert((find(key).unwrap().key, acc.into()), line);
        s
    }
    fn on(key: &str) -> Op {
        Op::All {
            key: key.into(),
            value: "on".into(),
        }
    }
    fn off(key: &str, dependents: bool) -> Op {
        Op::Off {
            key: key.into(),
            dependents,
        }
    }
    fn canary(key: &str, acc: &str, until: i64) -> Op {
        Op::Canary {
            key: key.into(),
            value: "on".into(),
            accounts: vec![acc.into()],
            until,
        }
    }

    #[test]
    fn rows_match_the_registry_and_have_no_loops() {
        for r in ROWS {
            let sw = find(r.key).expect(r.key);
            let (mut a, mut b) = (sw.values.to_vec(), r.strength.to_vec());
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "{}", r.key);
            assert_eq!(r.strength[0], sw.default, "{}", r.key);
            assert!(!dependents(r.key).contains(r.key), "{} loops", r.key);
            for (need, values) in r.needs {
                let n = find(need).expect(need);
                assert!(row_of(need).is_some(), "{need} has no row");
                assert!(values.iter().all(|v| n.values.contains(v)));
                assert!(!values.contains(&n.default));
            }
        }
        for sw in REGISTRY.iter().filter(|s| s.grade == Grade::CardOnly) {
            let v = row_of(sw.key).and_then(|r| r.when_unknown);
            assert!(v.is_some_and(|v| sw.values.contains(&v)), "{}", sw.key);
        }
    }

    #[test]
    fn only_listed_switches_and_known_values_pass() {
        let s = state(&[ASK, WAKE]);
        assert_eq!(plan(&s, &on("HARKROOM_NOPE")), Err(No::UnknownSwitch));
        assert_eq!(plan(&s, &on("HARKROOM_WAIT_BASIS")), Err(No::NotListed));
        assert_eq!(plan(&s, &on("HARKROOM_TURN_PRINCIPAL")), Err(No::NotListed));
        for value in ["off", "maybe"] {
            let op = Op::All {
                key: OWNER.into(),
                value: value.into(),
            };
            assert_eq!(plan(&s, &op), Err(No::BadValue));
        }
        assert_eq!(plan(&s, &on(ASK)), Err(No::AlreadySet));
        assert_eq!(plan(&s, &off(OWNER, false)), Err(No::AlreadySet));
        assert_eq!(
            plan(&s, &canary("HARKROOM_OWNER_MEMORY", "a", 9)),
            Err(No::NoCanary)
        );
    }

    #[test]
    fn turning_on_needs_every_earlier_switch_for_everyone() {
        assert_eq!(plan(&state(&[ASK]), &on(OWNER)), Err(No::NeedsEarlier));
        // 앞이 예행으로만 켜진 것은 전체를 켜는 근거가 아니다.
        let s = with(state(&[ASK]), WAKE, "a", 100);
        assert_eq!(plan(&s, &on(OWNER)), Err(No::NeedsEarlier));
        let s = with(state(&[ASK, WAKE]), OWNER, "a", 100);
        let c = plan(&s, &on(OWNER)).unwrap();
        assert_eq!(c.all, [(OWNER, "off", None, "on")]);
        assert_eq!(c.dropped, [(OWNER, "a".to_owned(), "on", 100)]);
        assert_eq!(
            plan(&state(&[ASK, WAKE]), &on(STAGE)),
            Err(No::NeedsEarlier)
        );
        assert!(plan(&state(&[ASK, WAKE, GRANT]), &on(STAGE)).is_ok());
    }

    #[test]
    fn a_canary_cannot_outlive_the_canary_it_stands_on() {
        let s = with(state(&[ASK]), WAKE, "a", 100);
        assert!(plan(&s, &canary(OWNER, "a", 100)).is_ok());
        assert_eq!(plan(&s, &canary(OWNER, "a", 101)), Err(No::NeedsEarlier));
        assert_eq!(plan(&s, &canary(OWNER, "b", 50)), Err(No::NeedsEarlier));
        // 앞이 전체로 켜져 있으면 앞의 예행 줄은 상관없다.
        assert!(plan(&state(&[ASK, WAKE]), &canary(OWNER, "b", 999)).is_ok());
        // 앞의 예행을 더 일찍 끝나게 바꿔도 막힌다.
        let s = with(s, OWNER, "a", 90);
        assert_eq!(plan(&s, &canary(WAKE, "a", 80)), Err(No::HasDependents));
    }

    #[test]
    fn a_canary_weaker_than_the_value_for_everyone_is_refused_and_not_read() {
        let key = "HARKROOM_RELAY_OTHERS";
        let mut s = state(&[ASK, WAKE]);
        s.all.insert(key, ("refuse", Some(Source::Table)));
        assert_eq!(plan(&s, &canary(key, "a", 9)), Err(No::Weaker));
        let s = with(s, key, "a", 9);
        assert_eq!(s.for_account(find(key).unwrap(), "a").0, "refuse");
    }

    #[test]
    fn relay_for_every_turn_can_be_tried_on_one_agent_but_not_mixed_with_refuse() {
        let key = "HARKROOM_RELAY_OTHERS";
        let sw = find(key).unwrap();
        let try_all = Op::Canary {
            key: key.into(),
            value: "all".into(),
            accounts: vec!["a".into()],
            until: 9,
        };
        for from in ["off", "on"] {
            let mut s = state(&[ASK, WAKE]);
            s.all.insert(key, (from, Some(Source::Table)));
            assert!(plan(&s, &try_all).is_ok(), "{from}");
        }
        assert_eq!(plan(&state(&[ASK]), &try_all), Err(No::NeedsEarlier));
        for (all, one) in [("all", "refuse"), ("refuse", "all"), ("all", "on")] {
            assert!(weaker(key, one, all), "{one} < {all}");
            let mut s = state(&[ASK, WAKE]);
            s.all.insert(key, (all, Some(Source::Table)));
            let c = Canary {
                value: one,
                until: 9,
            };
            s.canary.insert((key, "a".into()), c);
            assert_eq!(s.for_account(sw, "a").0, all);
        }
    }

    #[test]
    fn turning_off_an_earlier_switch_takes_its_dependents_along() {
        let s = state(&[ASK, WAKE, GRANT, STAGE]);
        assert_eq!(plan(&s, &off(ASK, false)), Err(No::HasDependents));
        let c = plan(&s, &off(ASK, true)).unwrap();
        let keys: Vec<_> = c.all.iter().map(|a| (a.0, a.3)).collect();
        assert_eq!(keys, [(STAGE, "off"), (GRANT, "off"), (ASK, "off")]);
        // 뒤가 예행으로만 켜져 있어도 같다.
        let s = with(state(&[ASK, WAKE]), OWNER, "a", 100);
        assert_eq!(plan(&s, &off(WAKE, false)), Err(No::HasDependents));
        let c = plan(&s, &off(WAKE, true)).unwrap();
        assert_eq!(c.dropped, [(OWNER, "a".to_owned(), "on", 100)]);
    }

    /// 전부터 어긋나 있던 자리는 끄는 것을 막지 않는다.
    #[test]
    fn an_old_break_does_not_block_turning_off() {
        let s = state(&[ASK, OWNER, GRANT, STAGE]);
        assert!(!broken(&s).is_empty());
        assert!(plan(&s, &off(STAGE, false)).is_ok());
        assert!(plan(&s, &off(OWNER, false)).is_ok());
        assert_eq!(plan(&s, &off(ASK, false)), Err(No::HasDependents));
    }

    #[test]
    fn related_reaches_both_ways() {
        let all = related(STAGE);
        assert!(all.contains(ASK) && all.contains(OWNER) && all.contains(GRANT));
        assert!(tied(ASK) && tied(STAGE) && !tied("HARKROOM_WAIT_BASIS"));
    }
}
