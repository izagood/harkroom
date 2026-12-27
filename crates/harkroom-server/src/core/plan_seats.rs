//! 계획판 DAG 의 순수 층 — 문서(와 「누가 사람인가」)만으로 계산하는 파생 값. I/O 가 없다.
//!
//! [`derive_plan`](super::msg_list::derive_plan) 의 파생 상태(`derived`·`waitingOn`·`startedEarly`)는 「앞 단계가 끝났나」 하나만 본다.
//! 그 값은 그대로 두고(옛 앱이 읽는다) 여기서 단계마다 네 칸을 더한다:
//! - `waits` — 무엇을 기다리나. `dep`(덜 끝난 앞 노드) · `seat`(담당 자리가 차서 줄을 섬) · `hold`(보류) · `time`(다시 볼 시각이 아직 안 옴).
//!   열린 카드·감시 중 PR·사람 손은 산 사실이라 여기서 다루지 않는다(계획 읽기가 따로 얹는다).
//! - `startable` — `pending` 이고 `waits` 가 비었다. 「진짜 시작 가능」.
//! - `blocks` — 이 단계가 끝나야 풀리는 미완 단계 수(간선을 따라 뒤로, 끝난 노드에서 멈춘다).
//! - `critical` — 미완 단계의 가장 긴 사슬(단계 무게 1, 그룹 무게 0)에 든다. 사슬이 둘 이상의 단계일 때만 있다.
//!
//! 담당 자리:
//! - 용량은 문서의 `capacity: { <계정 id>: N }` → 없으면 그 담당 오퍼레이터가 알린 동시 턴 상한([`dynamic_capacity`]) →
//!   그것도 모르면 1. 어디서 온 값인지는 자리의 `source`(`plan`·`operator`·`default`)가 싣는다. **사람은 세지 않는다**(자리 대기가 없다).
//!   오퍼레이터 값은 부르는 쪽이 넘긴다(여기는 I/O 가 없다). 지금은 보여 주는 값이다 — 실제 동시 턴 수를 묶지 않는다.
//! - 차지한 자리 = 그 담당의 `active` 단계 수(이 계획 안).
//! - 줄 = 그 담당의 `pending` 단계 가운데 다른 기다림(`dep`·`hold`·`time`)이 없는 것. 순서는 `blocks` 큰 것 먼저, 같으면 문서 순서.
//!   빈 자리만큼 앞에서부터 `startable`, 나머지는 `seat` 기다림(줄에서의 순번 `pos`, 바로 앞선 단계 `ahead`).
//!   보류·앞 단계 대기인 단계는 줄에 서지 않으므로 줄 머리를 붙들지 않는다.
//!
//! 간선은 [`plan_graph::edges`](super::plan_graph) 그대로다(단계 = 자기 의존 + 부모 그룹의 의존, 그룹 = 자기 의존 + 자기 단계들).
//! 쓰기 길이 순환을 거절하지만, 여기서도 순환에 든 노드는 조용히 건너뛴다(끝없이 돌지 않는다).
use super::msg_list::DerivedNode;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

/// `capacity` 가 없는 담당의 동시 줄 수.
pub const DEFAULT_CAPACITY: usize = 1;
/// `capacity` 값 하나의 상한 — 에이전트 하나가 동시에 도는 스레드 상한(`turn_cap`)과 같은 크기다.
pub const MAX_CAPACITY: usize = 16;
/// `capacity` 에 적을 수 있는 담당 수.
pub const MAX_CAPACITY_ENTRIES: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// 덜 끝난 앞 노드(단계·그룹 id).
    Dep { id: String },
    /// 담당 자리가 차서 줄을 선다. `pos` 는 줄에서의 순번(1부터), `ahead` 는 바로 앞선 단계(줄 머리면 자리를 쥔 `active` 단계).
    Seat {
        assignee: String,
        pos: usize,
        ahead: Option<String>,
    },
    /// 보류(`hold`).
    Hold,
    /// 다시 볼 시각(`reviewAt`)이 아직 오지 않았다.
    Time { at: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepDag {
    pub waits: Vec<Wait>,
    pub startable: bool,
    pub blocks: usize,
    pub critical: bool,
}

/// 용량이 어디서 왔나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 계획에 적은 `capacity`.
    Plan,
    /// 그 담당의 오퍼레이터가 알린 동시 턴 상한.
    Operator,
    /// 둘 다 없다 — 오퍼레이터가 꺼졌거나(서버가 막 다시 뜬 직후 포함) 아직 박동이 없다. [`DEFAULT_CAPACITY`].
    Default,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Operator => "operator",
            Self::Default => "default",
        }
    }
}

/// 담당 하나의 자리 — 차지(`used`)·용량(`capacity`)·줄(`queued`)과 용량의 출처(`source`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    pub assignee: String,
    pub used: usize,
    pub capacity: usize,
    pub queued: usize,
    pub source: Source,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dag {
    /// 단계 id → 파생 값(끝난 단계 포함 — 끝난 단계는 전부 빈 값이다).
    pub steps: HashMap<String, StepDag>,
    /// 가장 긴 미완 사슬(앞 단계부터). 단계가 둘 미만이면 비었다.
    pub critical_path: Vec<String>,
    /// 사람이 아닌 담당마다(문서에 처음 나온 순서, 미완 단계가 있는 담당만).
    pub seats: Vec<Seat>,
    /// 자리 대기 단계 수(`seats[].queued` 의 합).
    pub queued: usize,
}

const EMPTY: &Vec<Value> = &Vec::new();

fn arr(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap_or(EMPTY)
}

fn truthy(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn filled(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}

/// 문서의 `capacity` 에 적힌 그 담당의 동시 줄 수(1..=[`MAX_CAPACITY`]). 없거나 꼴이 틀리면 `None`.
/// 계정 id 는 대소문자를 가리지 않고 견준다(옛 판이 대문자 키로 적어 둔 문서도 읽는다).
fn planned_capacity(doc: &Value, assignee: &str) -> Option<usize> {
    let caps = doc["capacity"].as_object()?;
    caps.get(assignee)
        .or_else(|| {
            caps.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(assignee))
                .map(|(_, v)| v)
        })?
        .as_u64()
        .filter(|n| *n >= 1)
        .map(|n| (n as usize).min(MAX_CAPACITY))
}

/// 문서만 본 동시 줄 수 — 적힌 값이 없으면 [`DEFAULT_CAPACITY`].
pub fn capacity_of(doc: &Value, assignee: &str) -> usize {
    planned_capacity(doc, assignee).unwrap_or(DEFAULT_CAPACITY)
}

/// 오퍼레이터가 알린 값에서 담당 하나의 기본 용량(1..=[`MAX_CAPACITY`]).
/// `operator_max` 는 박동의 `turns.max`(`None` = 상한 없음), `turn_cap` 은 서버의 에이전트별 동시 턴 상한(`None` = 상한 없음).
/// 둘 가운데 작은 값이고, 둘 다 상한이 없으면 [`MAX_CAPACITY`] 다. 오퍼레이터의 상한은 담당끼리 나누지 않는다.
pub fn dynamic_capacity(operator_max: Option<u64>, turn_cap: Option<i64>) -> usize {
    let cap = |n: u64| usize::try_from(n).unwrap_or(MAX_CAPACITY);
    let op = operator_max.map_or(MAX_CAPACITY, cap);
    let turn = turn_cap
        .and_then(|n| u64::try_from(n).ok())
        .map_or(MAX_CAPACITY, cap);
    op.min(turn).clamp(1, MAX_CAPACITY)
}

/// 그 담당의 용량과 출처 — 계획에 적은 값 → 오퍼레이터 값(`dynamic`, 열쇠는 소문자 계정 id) → [`DEFAULT_CAPACITY`].
pub fn resolve_capacity(
    doc: &Value,
    dynamic: &HashMap<String, usize>,
    assignee: &str,
) -> (usize, Source) {
    if let Some(n) = planned_capacity(doc, assignee) {
        return (n, Source::Plan);
    }
    match dynamic.get(&assignee.to_ascii_lowercase()) {
        Some(n) => ((*n).clamp(1, MAX_CAPACITY), Source::Operator),
        None => (DEFAULT_CAPACITY, Source::Default),
    }
}

/// `reviewAt` 이 `now_ms`(epoch 밀리초)보다 뒤인가. 읽지 못하는 글자는 기다림이 아니다.
fn in_future(at: &str, now_ms: i64) -> bool {
    chrono::DateTime::parse_from_rfc3339(at).is_ok_and(|t| t.timestamp_millis() > now_ms)
}

/// 단계마다 `waits`·`startable`·`blocks`·`critical` 과 담당 자리. `derived` 는 같은 문서의 [`derive_plan`] 결과,
/// `humans` 는 사람인 담당의 계정 id(소문자 그대로 견준다), `dynamic` 은 오퍼레이터가 알린 담당별 기본 용량
/// (소문자 계정 id → [`dynamic_capacity`], 오퍼레이터를 모르는 담당은 없다), `now_ms` 는 지금(epoch 밀리초).
///
/// [`derive_plan`]: super::msg_list::derive_plan
pub fn derive_dag(
    doc: &Value,
    derived: &[(String, DerivedNode)],
    humans: &HashSet<String>,
    dynamic: &HashMap<String, usize>,
    now_ms: i64,
) -> Dag {
    let steps = arr(&doc["steps"]);
    let derived_of: HashMap<&str, &DerivedNode> =
        derived.iter().map(|(k, n)| (k.as_str(), n)).collect();
    fn state(s: &Value) -> &str {
        s["state"].as_str().unwrap_or("")
    }
    fn id(s: &Value) -> &str {
        s["id"].as_str().unwrap_or("")
    }

    // ── 그래프: 노드(그룹 뒤 단계) → 앞 노드. 미완(open)인 노드만 뜻이 있다.
    let g = super::plan_graph::edges(doc);
    let at: HashMap<&str, usize> = {
        let mut m = HashMap::with_capacity(g.len());
        for (i, (k, _)) in g.iter().enumerate() {
            m.entry(k.as_str()).or_insert(i);
        }
        m
    };
    let step_ids: HashSet<&str> = steps.iter().map(id).collect();
    let is_step: Vec<bool> = g
        .iter()
        .map(|(k, _)| step_ids.contains(k.as_str()))
        .collect();
    let open: Vec<bool> = g
        .iter()
        .map(|(k, _)| {
            derived_of
                .get(k.as_str())
                .is_some_and(|n| n.derived != "done")
        })
        .collect();
    // 미완 노드 사이의 변만 남긴다(끝난 노드에서 사슬이 끊긴다).
    let prereqs: Vec<Vec<usize>> = g
        .iter()
        .enumerate()
        .map(|(i, (_, deps))| {
            if !open[i] {
                return Vec::new();
            }
            let mut seen = HashSet::new();
            deps.iter()
                .filter_map(|d| at.get(d.as_str()).copied())
                .filter(|p| open[*p] && *p != i && seen.insert(*p))
                .collect()
        })
        .collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); g.len()];
    for (i, ps) in prereqs.iter().enumerate() {
        for &p in ps {
            dependents[p].push(i);
        }
    }

    // ── blocks: 뒤로 닿는 미완 단계 수. 방문 표시는 도장(stamp)으로 재사용한다.
    let mut blocks = vec![0usize; g.len()];
    let mut stamp = vec![usize::MAX; g.len()];
    let mut queue: Vec<usize> = Vec::new();
    for root in 0..g.len() {
        if !open[root] || !is_step[root] {
            continue;
        }
        stamp[root] = root;
        queue.clear();
        queue.push(root);
        let mut n = 0;
        while let Some(x) = queue.pop() {
            for &y in &dependents[x] {
                if stamp[y] != root {
                    stamp[y] = root;
                    n += usize::from(is_step[y]);
                    queue.push(y);
                }
            }
        }
        blocks[root] = n;
    }

    // ── critical: 위상 순서(Kahn)로 「이 노드에서 끝나는 가장 긴 사슬」을 센다. 순환에 든 노드는 순서에 들지 못해 빠진다.
    let mut indeg: Vec<usize> = prereqs.iter().map(Vec::len).collect();
    let mut ready: VecDeque<usize> = (0..g.len())
        .filter(|i| open[*i] && indeg[*i] == 0)
        .collect();
    let mut chain = vec![0usize; g.len()];
    let mut prev: Vec<Option<usize>> = vec![None; g.len()];
    let mut sorted = vec![false; g.len()];
    while let Some(x) = ready.pop_front() {
        sorted[x] = true;
        let mut best = 0;
        for &p in &prereqs[x] {
            if chain[p] > best {
                best = chain[p];
                prev[x] = Some(p);
            }
        }
        chain[x] = best + usize::from(is_step[x]);
        for &y in &dependents[x] {
            indeg[y] -= 1;
            if indeg[y] == 0 {
                ready.push_back(y);
            }
        }
    }
    let mut end: Option<usize> = None;
    for s in steps {
        if let Some(&i) = at.get(id(s))
            && sorted[i]
            && is_step[i]
            && chain[i] >= 2
            && end.is_none_or(|e| chain[i] > chain[e])
        {
            end = Some(i);
        }
    }
    let mut critical_path: Vec<String> = Vec::new();
    let mut cur = end;
    while let Some(i) = cur {
        if is_step[i] {
            critical_path.push(g[i].0.clone());
        }
        cur = prev[i];
    }
    critical_path.reverse();
    let on_path: HashSet<&str> = critical_path.iter().map(String::as_str).collect();

    // ── 단계마다 dep·hold·time.
    let mut out: HashMap<String, StepDag> = HashMap::with_capacity(steps.len());
    for s in steps {
        let sid = id(s);
        let mut d = StepDag::default();
        if state(s) != "done" {
            if state(s) == "pending"
                && let Some(n) = derived_of.get(sid)
            {
                d.waits
                    .extend(n.waiting_on.iter().map(|w| Wait::Dep { id: w.clone() }));
            }
            if filled(&s["hold"]) {
                d.waits.push(Wait::Hold);
            }
            if let Some(t) = truthy(&s["reviewAt"])
                && in_future(t, now_ms)
            {
                d.waits.push(Wait::Time { at: t.to_string() });
            }
            d.blocks = at.get(sid).map_or(0, |i| blocks[*i]);
            d.critical = on_path.contains(sid);
        }
        out.insert(sid.to_string(), d);
    }

    // ── 담당 자리. 사람이 아닌 담당마다 줄을 세운다.
    let mut seats: Vec<Seat> = Vec::new();
    let mut order: Vec<&str> = Vec::new();
    for s in steps {
        if state(s) != "done"
            && let Some(a) = truthy(&s["assigneeId"])
            && !humans.contains(a)
            && !order.contains(&a)
        {
            order.push(a);
        }
    }
    for a in order {
        let mine = |s: &&Value| truthy(&s["assigneeId"]) == Some(a);
        let active: Vec<&str> = steps
            .iter()
            .filter(mine)
            .filter(|s| state(s) == "active")
            .map(id)
            .collect();
        let mut line: Vec<&str> = steps
            .iter()
            .filter(mine)
            .filter(|s| state(s) == "pending" && out.get(id(s)).is_some_and(|d| d.waits.is_empty()))
            .map(id)
            .collect();
        // 안정 정렬 — blocks 가 같으면 문서 순서가 남는다.
        line.sort_by_key(|sid| std::cmp::Reverse(out.get(*sid).map_or(0, |d| d.blocks)));
        let (capacity, source) = resolve_capacity(doc, dynamic, a);
        let free = capacity.saturating_sub(active.len());
        for (i, sid) in line.iter().enumerate().skip(free) {
            let ahead = if i > 0 {
                Some(line[i - 1].to_string())
            } else {
                active.first().map(|s| s.to_string())
            };
            if let Some(d) = out.get_mut(*sid) {
                d.waits.push(Wait::Seat {
                    assignee: a.to_string(),
                    pos: i - free + 1,
                    ahead,
                });
            }
        }
        seats.push(Seat {
            assignee: a.to_string(),
            used: active.len(),
            capacity,
            queued: line.len().saturating_sub(free),
            source,
        });
    }

    for s in steps {
        if let Some(d) = out.get_mut(id(s)) {
            d.startable = state(s) == "pending" && d.waits.is_empty();
        }
    }
    let queued = seats.iter().map(|s| s.queued).sum();
    Dag {
        steps: out,
        critical_path,
        seats,
        queued,
    }
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

impl Wait {
    /// `{"kind":"dep","id":…}` · `{"kind":"seat","assigneeId":…,"pos":n,"ahead":…|null}` · `{"kind":"hold"}` · `{"kind":"time","at":…}`.
    pub fn json(&self) -> String {
        match self {
            Self::Dep { id } => format!(r#"{{"kind":"dep","id":{}}}"#, q(id)),
            Self::Seat {
                assignee,
                pos,
                ahead,
            } => format!(
                r#"{{"kind":"seat","assigneeId":{},"pos":{pos},"ahead":{}}}"#,
                q(assignee),
                ahead.as_deref().map_or_else(|| "null".into(), q)
            ),
            Self::Hold => r#"{"kind":"hold"}"#.into(),
            Self::Time { at } => format!(r#"{{"kind":"time","at":{}}}"#, q(at)),
        }
    }
}

impl StepDag {
    /// 파생 노드에 잇는 칸 글자(앞 쉼표 포함): `,"waits":[…],"startable":b,"blocks":n,"critical":b`.
    pub fn fields_json(&self) -> String {
        let waits: Vec<String> = self.waits.iter().map(Wait::json).collect();
        format!(
            r#","waits":[{}],"startable":{},"blocks":{},"critical":{}"#,
            waits.join(","),
            self.startable,
            self.blocks,
            self.critical
        )
    }
}

impl Dag {
    /// `[{"assigneeId":…,"used":n,"capacity":n,"queued":n,"source":"plan"|"operator"|"default"}]`.
    pub fn seats_json(&self) -> String {
        let parts: Vec<String> = self
            .seats
            .iter()
            .map(|s| {
                format!(
                    r#"{{"assigneeId":{},"used":{},"capacity":{},"queued":{},"source":"{}"}}"#,
                    q(&s.assignee),
                    s.used,
                    s.capacity,
                    s.queued,
                    s.source.as_str()
                )
            })
            .collect();
        format!("[{}]", parts.join(","))
    }

    pub fn critical_path_json(&self) -> String {
        let parts: Vec<String> = self.critical_path.iter().map(|s| q(s)).collect();
        format!("[{}]", parts.join(","))
    }
}

/// 단계 제목에 적힌 단계 id(`s35` 꼴) 가운데 간선으로 이어지지 않은 것 — 「~ 뒤」를 글로만 적고 `dependsOn` 을 빠뜨린 경우를 찾는다.
/// `only` 가 있으면 그 단계만 본다(단계 하나를 고친 쓰기). 끝난 단계와 끝난 단계를 가리키는 것은 뺀다(이을 까닭이 없다).
/// 자기 `dependsOn`·부모 그룹의 `dependsOn`·자기 자신은 이어진 것으로 본다. `(단계 id, 안 이어진 id 들)` 을 문서 순서로 낸다.
pub fn unlinked_refs(doc: &Value, only: Option<&str>) -> Vec<(String, Vec<String>)> {
    let steps = arr(&doc["steps"]);
    let state_of: HashMap<&str, &str> = steps
        .iter()
        .map(|s| {
            (
                s["id"].as_str().unwrap_or(""),
                s["state"].as_str().unwrap_or(""),
            )
        })
        .collect();
    let group_deps: HashMap<&str, &Vec<Value>> = arr(&doc["groups"])
        .iter()
        .map(|g| (g["id"].as_str().unwrap_or(""), arr(&g["dependsOn"])))
        .collect();
    let mut out = Vec::new();
    for s in steps {
        let sid = s["id"].as_str().unwrap_or("");
        if only.is_some_and(|o| o != sid) || s["state"].as_str() == Some("done") {
            continue;
        }
        let mut linked: HashSet<&str> = arr(&s["dependsOn"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        if let Some(deps) = truthy(&s["groupId"]).and_then(|g| group_deps.get(g)) {
            linked.extend(deps.iter().filter_map(Value::as_str));
        }
        let mut refs: Vec<String> = Vec::new();
        for r in step_ids_in(s["title"].as_str().unwrap_or("")) {
            if r != sid
                && !linked.contains(r)
                && state_of.get(r).is_some_and(|st| *st != "done")
                && !refs.iter().any(|x| x == r)
            {
                refs.push(r.to_string());
            }
        }
        if !refs.is_empty() {
            out.push((sid.to_string(), refs));
        }
    }
    out
}

/// 글 안의 단계 id 꼴(`s[1-9][0-9]{0,3}`) — 앞뒤가 영숫자·밑줄이 아닌 것만(`ids3`·`s35a`·`s0`·`s12345` 는 아니다).
fn step_ids_in(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b's' && (i == 0 || !word(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let digits = &b[i + 1..j];
            if (1..=4).contains(&digits.len()) && digits[0] != b'0' && (j == b.len() || !word(b[j]))
            {
                out.push(&text[i..j]);
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// 쓰기 답에 잇는 글자(앞 쉼표 포함) — 안 이어진 것이 없으면 빈 글자(답이 전과 같다).
/// `,"hints":{"unlinkedRefs":[{"id":"s9","refs":["s3"]}]}`.
pub fn hints_json(doc: &Value, only: Option<&str>) -> String {
    let found = unlinked_refs(doc, only);
    if found.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = found
        .iter()
        .map(|(id, refs)| {
            let refs: Vec<String> = refs.iter().map(|r| q(r)).collect();
            format!(r#"{{"id":{},"refs":[{}]}}"#, q(id), refs.join(","))
        })
        .collect();
    format!(r#","hints":{{"unlinkedRefs":[{}]}}"#, parts.join(","))
}

#[cfg(test)]
#[path = "plan_seats_tests.rs"]
mod tests;
