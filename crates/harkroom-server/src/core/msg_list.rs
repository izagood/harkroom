//! S5.3 C1b-1b — 채널·스레드 메시지 목록 `GET /channels/{id}/messages`(TS `messageRoutes.ts` 의 같은 줄 + `listMessages`).
//!
//! - 문장은 TS 정본 `LIST_MESSAGES_SQL`·`HAS_OLDER_SQL`(`services/messages.ts`)과 `PLAN_PROGRESS_PLANS_SQL`·
//!   `CHILD_FACTS_AUDIENCE_SQL`(`services/threadPlan.ts`) 그대로 — `golden/sql_fragments.json` 에서 읽는다.
//! - 행 JSON 은 Postgres 가 만든다(`row_to_json`, 칸 순서 = 열 순서). 맨 겉 timestamptz 셋만 toISOString 꼴(`msg_read.rs` 와 같다).
//! - 머리 행(답글 아님·지우지 않음)에는 `planProgress` 를 맨 끝 키로 붙인다 — TS `attachPlanProgress` 가 객체에 키를 더하는 것과 같은 자리.
//!   진행률 계산은 `shared/planGraph.ts` 의 `derivePlan`·`planProgress` 를 옮긴 [`plan_progress`] 다(청중 기준, 자식은 1단).
//! - 순서가 규칙이다(TS 와 같다): 인증(401) → id 검사(400) → 쿼리 검사(400) → 채널을 볼 수 있는지(403, 없는 채널은 통과 → 빈 목록).
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

struct Sql {
    thread_around: String,
    thread_before: String,
    thread_since: String,
    thread_latest: String,
    around: String,
    /// 점프 조회의 채널 창 — around 갈래에 본문 줄(feed) 조건만 더한 것([`feed_scoped`]).
    around_feed: String,
    before: String,
    before_feed: String,
    since: String,
    latest: String,
    has_older_channel: String,
    has_older_feed: String,
    /// 점프 조회의 hasNewer — `has_older_feed` 의 방향만 뒤집은 것.
    has_newer_feed: String,
    has_older_thread: String,
    plans: String,
    children: String,
    visible: String,
    read_list_row: String,
    /// `message.read` 의 `turnId` 갈래 — 스레드·채널 since 문장에 「내가 그 턴에 쓴 글」 조건만 더한 것([`turn_scoped`]).
    thread_since_turn: String,
    since_turn: String,
}

/// 갈래 문장을 감싼다 — 행마다 (본문 json, id, seq, 머리인가). 갈래는 모두 seq 오름차순으로 끝나므로 겉 `order by` 가 같은 순서다.
pub(crate) fn wrap(branch: &str) -> String {
    format!(
        "select (select json_object_agg(e.key, case e.key \
               when 'createdAt' then to_json({}) \
               when 'editedAt' then to_json({}) \
               when 'deletedAt' then to_json({}) \
               else e.value end order by e.ord) \
             from json_each(row_to_json(t)) with ordinality as e(key, value, ord))::text as body, \
           t.id::text as id, t.seq::int8 as seq, t.\"threadRootId\"::text as thread_root_id, \
           (t.\"threadRootId\" is null and t.\"deletedAt\" is null) as is_root \
         from ({branch}) t order by t.seq",
        crate::iso!("t.\"createdAt\""),
        crate::iso!("t.\"editedAt\""),
        crate::iso!("t.\"deletedAt\""),
    )
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            thread_around: wrap(&frag("list_messages_threadAround")),
            thread_before: wrap(&frag("list_messages_threadBefore")),
            thread_since: wrap(&frag("list_messages_threadSince")),
            thread_latest: wrap(&frag("list_messages_threadLatest")),
            around: wrap(&frag("list_messages_around")),
            around_feed: wrap(&feed_scoped(&frag("list_messages_around"))),
            before: wrap(&frag("list_messages_before")),
            before_feed: wrap(&frag("list_messages_beforeFeed")),
            since: wrap(&frag("list_messages_since")),
            latest: wrap(&frag("list_messages_latest")),
            has_older_channel: frag("has_older_channel"),
            has_older_feed: frag("has_older_feed"),
            has_newer_feed: newer_of(&frag("has_older_feed")),
            has_older_thread: frag("has_older_thread"),
            plans: format!(
                "select p.root_id::text, p.channel_id::text, p.doc::text, p.rev::int8, {} \
                 from ({}) p",
                crate::iso!("p.updated_at"),
                digest_frag(&frag("plan_progress_plans"), ", doc,")
            ),
            children: format!(
                "select f.id::text, f.channel_id::text, f.doc::text, f.public_channel from ({}) f",
                digest_frag(&frag("plan_progress_children"), " p.doc,")
            ),
            visible: format!(
                "select {} as visible from channel c where c.id = $2::uuid",
                frag("channel_visible_c_p1uuid")
            ),
            read_list_row: wrap(&frag("read_list_row")),
            thread_since_turn: wrap(&turn_scoped(
                &frag("list_messages_threadSince"),
                "m.seq > $3 and",
                "$5",
                "$6",
            )),
            since_turn: wrap(&turn_scoped(
                &frag("list_messages_since"),
                "m.seq > $2 and",
                "$4",
                "$5",
            )),
        }
    })
}

/// since 갈래 문장에 「작성자 = 나, `meta.turnId` = 그 턴」 조건을 더한다 — 러너가 턴 뒤·턴 도중에 「이 턴이 무엇을 올렸나」를 물을 때
/// 스레드 전체를 쪽으로 넘겨 읽지 않게(30명이 한 스레드에 답하면 첫 쪽 밖의 내 글을 못 봤다). 기준 조건(`anchor`)이 문장에 하나도 없으면
/// 골든 문장이 바뀐 것이다 — 조용히 조건 없는 문장을 쓰지 않도록 시작할 때 터뜨린다.
fn turn_scoped(branch: &str, anchor: &str, author: &str, turn: &str) -> String {
    assert!(
        branch.contains(anchor),
        "turn_scoped: 기준 조건 `{anchor}` 이 없다"
    );
    branch.replace(
        anchor,
        &format!("{anchor} m.author_id = {author}::uuid and m.meta->>'turnId' = {turn} and"),
    )
}

/// 본문에 설 줄(뿌리, 또는 채널에도 올린 답글) — `list_messages_beforeFeed`·`has_older_feed` 와 같은 조건.
const FEED_COND: &str = " and (m.thread_root_id is null or m.also_in_channel)";

/// around 갈래의 위·아래 두 반쪽에 본문 줄 조건을 더한다. 반쪽 끝(`order by`)이 둘이 아니면 골든 문장이 바뀐 것이라 시작할 때 터뜨린다.
fn feed_scoped(around: &str) -> String {
    const OLDER: &str = "\n          order by m.seq desc limit $3)";
    const NEWER: &str = "\n          order by m.seq limit $3)";
    assert!(
        around.matches(OLDER).count() == 1 && around.matches(NEWER).count() == 1,
        "feed_scoped: around 반쪽 끝이 바뀌었다"
    );
    around
        .replace(OLDER, &format!("{FEED_COND}{OLDER}"))
        .replace(NEWER, &format!("{FEED_COND}{NEWER}"))
}

/// `has_older_feed`(`m.seq < $2`)를 hasNewer(`m.seq > $2`)로 뒤집는다.
fn newer_of(older: &str) -> String {
    assert_eq!(
        older.matches("m.seq < $2").count(),
        1,
        "newer_of: 기준 조건이 바뀌었다"
    );
    older.replace("m.seq < $2", "m.seq > $2")
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// JS `Number(string)` — zod `z.coerce.number()` 가 부르는 것. 빈 문자열(공백만)은 0, `0x`·`0o`·`0b`, `Infinity`.
fn js_number(raw: &str) -> f64 {
    let s = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> f64 {
        if p.is_empty() || !p.chars().all(|c| c.is_digit(r)) {
            return f64::NAN;
        }
        p.chars()
            .fold(0.0, |acc, c| acc * r as f64 + c.to_digit(r).unwrap() as f64)
    };
    let low = s.to_ascii_lowercase();
    if let Some(p) = low.strip_prefix("0x") {
        return radix(p, 16);
    }
    if let Some(p) = low.strip_prefix("0o") {
        return radix(p, 8);
    }
    if let Some(p) = low.strip_prefix("0b") {
        return radix(p, 2);
    }
    match s {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // JS 십진 리터럴: 부호? 숫자들 [. 숫자들] [e 부호? 숫자들] — Rust 의 "inf"·"nan" 은 받지 않는다.
    let ok = {
        let b = s.trim_start_matches(['+', '-']);
        let (mant, exp) = match b.find(['e', 'E']) {
            Some(i) => (&b[..i], Some(&b[i + 1..])),
            None => (b, None),
        };
        let digits = mant.chars().filter(|c| c.is_ascii_digit()).count();
        let mant_ok = digits > 0
            && mant.chars().all(|c| c.is_ascii_digit() || c == '.')
            && mant.matches('.').count() <= 1;
        let exp_ok = exp.is_none_or(|e| {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && e.chars().all(|c| c.is_ascii_digit())
        });
        s.len() - b.len() <= 1 && mant_ok && exp_ok
    };
    if ok {
        s.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

#[derive(Debug, Default, PartialEq)]
struct Query {
    since: Option<i64>,
    before: Option<i64>,
    around: Option<i64>,
    limit: Option<i64>,
    thread: Option<String>,
    feed: bool,
}

/// TS 의 zod 쿼리 검사와 같은 판정. 모르는 키는 버린다(zod strip). 같은 키가 둘 이상이면 배열이라 zod 가 거절한다.
fn parse_query(raw: Option<&str>) -> Result<Query, &'static str> {
    let mut seen: HashMap<String, Vec<String>> = HashMap::new();
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        seen.entry(k).or_default().push(v);
    }
    let one = |k: &str| -> Result<Option<&str>, &'static str> {
        match seen.get(k).map(Vec::as_slice) {
            None => Ok(None),
            Some([v]) => Ok(Some(v.as_str())),
            Some(_) => Err("repeated query key"),
        }
    };
    let int = |k: &str, min: f64, max: Option<f64>| -> Result<Option<i64>, &'static str> {
        let Some(v) = one(k)? else { return Ok(None) };
        let n = js_number(v);
        if !n.is_finite() || n.fract() != 0.0 || n < min || max.is_some_and(|m| n > m) {
            return Err("bad number");
        }
        if n > i64::MAX as f64 {
            return Err("number out of range");
        }
        Ok(Some(n as i64))
    };
    let q = Query {
        since: int("since", 0.0, None)?,
        before: int("before", 0.0, None)?,
        around: int("around", 0.0, None)?,
        limit: int("limit", 1.0, Some(500.0))?,
        thread: match one("thread")? {
            None => None,
            Some(t) if is_uuid(t) => Some(t.to_string()),
            Some(_) => return Err("thread: invalid uuid"),
        },
        feed: match one("feed")? {
            None => false,
            Some("1") => true,
            Some(_) => return Err("feed: must be 1"),
        },
    };
    if [q.before, q.since, q.around].iter().flatten().count() > 1 {
        return Err("before, since and around are different directions — send one");
    }
    if q.feed && (q.before.is_none() || q.thread.is_some()) {
        return Err("feed=1 goes with before on a channel page (not with since, around or thread)");
    }
    Ok(q)
}

// ── 계획판 진행률(shared/planGraph.ts 이식) ───────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: i64,
    pub total: i64,
    pub active: i64,
    pub blocked: i64,
    pub waiting: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    Hidden,
    Shown(Progress),
}

/// JS 참값인 문자열만(빈 문자열·null·없음은 거짓).
fn truthy_str(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn str_list(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// 골든 문장이 읽는 문서 칸(`doc`)을 요약 칸(`digest`, 마이그 211)으로 바꾼다 — 칸 이름은 `doc` 그대로 내보낸다.
/// 요약은 [`derive_plan`]·[`linked_roots`]·멈춘 단계 세기가 읽는 칸(그룹 id·dependsOn·linkedRootId, 단계 id·state·groupId·
/// dependsOn)만 담으므로 진행률은 문서로 센 것과 같다. 목록 한 쪽·연결 자식처럼 **여러 계획을 한 번에** 읽는 길은 이 칸만 읽는다.
/// `needle` 은 문장에서 문서 칸을 고르는 조각(앞뒤 구분자 포함)이고 한 번만 나와야 한다.
pub(crate) fn digest_frag(frag: &str, needle: &str) -> String {
    assert_eq!(
        frag.matches(needle).count(),
        1,
        "golden fragment: {needle:?}"
    );
    frag.replacen(needle, &needle.replace("doc", "digest as doc"), 1)
}

/// 목록이 계획 진행률을 읽는 두 문장(계획들 · 연결 자식들, 둘 다 `$1` 루트들) — DB 시험이 실제 표에서 돌려 본다.
#[doc(hidden)]
pub fn plan_progress_sqls() -> (&'static str, &'static str) {
    let s = sql();
    (s.plans.as_str(), s.children.as_str())
}

/// 계획에 연결된 자식 스레드 id 들(그룹 순서, 중복 없음) — TS `linkedRoots`.
pub fn linked_roots(doc: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in doc["groups"].as_array().into_iter().flatten() {
        if let Some(id) = truthy_str(&g["linkedRootId"])
            && !out.iter().any(|o| o == id)
        {
            out.push(id.to_string());
        }
    }
    out
}

/// TS `derivePlan` 의 노드 하나 — `{ derived, waitingOn, startedEarly }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedNode {
    pub derived: String,
    pub waiting_on: Vec<String>,
    pub started_early: bool,
}

/// JS 객체의 「정수 색인」 키(`"0"`·`"12"`, 앞자리 0 없음, 2^32-1 미만)인가 — 그런 키는 넣은 순서와 상관없이 맨 앞에 오름차순으로 선다.
fn js_index_key(k: &str) -> Option<u32> {
    if k.is_empty() || (k.len() > 1 && k.starts_with('0')) || !k.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    k.parse::<u32>().ok().filter(|n| *n != u32::MAX)
}

/// TS `derivePlan(doc, linked)` — 노드 id 마다 파생 상태. 순서는 TS 결과 객체의 키 순서다(그룹 뒤 단계, 같은 id 는 처음 자리에
/// 나중 값, 정수 꼴 키는 맨 앞).
pub fn derive_plan(doc: &Value, linked: &HashMap<String, Linked>) -> Vec<(String, DerivedNode)> {
    const ZERO: Progress = Progress {
        done: 0,
        total: 0,
        active: 0,
        blocked: 0,
        waiting: 0,
    };
    let empty = Vec::new();
    let groups_v = doc["groups"].as_array().unwrap_or(&empty);
    let steps_v = doc["steps"].as_array().unwrap_or(&empty);
    let gid = |g: &Value| g["id"].as_str().unwrap_or("").to_string();
    let groups: HashMap<String, &Value> = groups_v.iter().map(|g| (gid(g), g)).collect();
    let steps: HashMap<String, &Value> = steps_v.iter().map(|s| (gid(s), s)).collect();
    let mut steps_of: HashMap<&str, Vec<&Value>> = HashMap::new();
    for s in steps_v {
        if let Some(g) = truthy_str(&s["groupId"]) {
            steps_of.entry(g).or_default().push(s);
        }
    }
    let linked_of = |g: &Value| -> Linked {
        truthy_str(&g["linkedRootId"])
            .and_then(|id| linked.get(id).copied())
            .unwrap_or(Linked::Shown(ZERO))
    };

    struct Done<'a> {
        memo: HashMap<String, bool>,
        busy: HashSet<String>,
        groups: &'a HashMap<String, &'a Value>,
        steps: &'a HashMap<String, &'a Value>,
        steps_of: &'a HashMap<&'a str, Vec<&'a Value>>,
    }
    fn is_done(d: &mut Done, id: &str, linked_of: &dyn Fn(&Value) -> Linked) -> bool {
        if let Some(m) = d.memo.get(id) {
            return *m;
        }
        if d.busy.contains(id) {
            return false;
        }
        d.busy.insert(id.to_string());
        let mut done = false;
        if let Some(s) = d.steps.get(id) {
            done = s["state"].as_str() == Some("done");
        } else if let Some(g) = d.groups.get(id).copied() {
            if truthy_str(&g["linkedRootId"]).is_some() {
                done = matches!(linked_of(g), Linked::Shown(p) if p.total > 0 && p.done == p.total);
            } else {
                let members: Vec<String> = d
                    .steps_of
                    .get(id)
                    .map(|m| {
                        m.iter()
                            .map(|s| s["id"].as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                done = !members.is_empty() && members.iter().all(|m| is_done(d, m, linked_of));
            }
        }
        d.busy.remove(id);
        d.memo.insert(id.to_string(), done);
        done
    }
    let mut d = Done {
        memo: HashMap::new(),
        busy: HashSet::new(),
        groups: &groups,
        steps: &steps,
        steps_of: &steps_of,
    };
    let pending_deps = |d: &mut Done, deps: Vec<&str>| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for x in deps {
            if !out.iter().any(|o| o == x) && !is_done(d, x, &linked_of) {
                out.push(x.to_string());
            }
        }
        out
    };

    let mut step_nodes: Vec<(String, DerivedNode)> = Vec::new();
    for s in steps_v {
        let parent = truthy_str(&s["groupId"]).and_then(|g| groups.get(g).copied());
        let mut deps = str_list(&s["dependsOn"]);
        if let Some(p) = parent {
            deps.extend(str_list(&p["dependsOn"]));
        }
        let waiting_on = pending_deps(&mut d, deps);
        let state = s["state"].as_str().unwrap_or("").to_string();
        let node = if state == "pending" {
            DerivedNode {
                derived: if waiting_on.is_empty() {
                    "ready"
                } else {
                    "waiting"
                }
                .into(),
                waiting_on,
                started_early: false,
            }
        } else {
            let started_early = !waiting_on.is_empty();
            DerivedNode {
                derived: state,
                waiting_on,
                started_early,
            }
        };
        step_nodes.push((gid(s), node));
    }
    // TS `result` — 그룹 먼저 넣고 단계가 뒤에 덮는다. 같은 키는 처음 자리에 나중 값.
    let mut out: Vec<(String, DerivedNode)> = Vec::with_capacity(groups_v.len() + steps_v.len());
    // 자리표로 찾는다 — 노드마다 앞을 훑으면 노드 수의 제곱이 된다.
    let mut slot_of: HashMap<String, usize> = HashMap::with_capacity(out.capacity());
    let mut put = |out: &mut Vec<(String, DerivedNode)>, id: String, node: DerivedNode| {
        match slot_of.get(&id) {
            Some(&i) => out[i].1 = node,
            None => {
                slot_of.insert(id.clone(), out.len());
                out.push((id, node));
            }
        }
    };
    for g in groups_v {
        let id = gid(g);
        let waiting_on = pending_deps(&mut d, str_list(&g["dependsOn"]));
        let derived = if truthy_str(&g["linkedRootId"]).is_some() {
            match linked_of(g) {
                Linked::Hidden => {
                    put(
                        &mut out,
                        id,
                        DerivedNode {
                            derived: "hidden".into(),
                            waiting_on,
                            started_early: false,
                        },
                    );
                    continue;
                }
                Linked::Shown(p) => {
                    if is_done(&mut d, &id, &linked_of) {
                        "done"
                    } else if p.blocked > 0 {
                        "blocked"
                    } else if p.active > 0 || p.done > 0 {
                        "active"
                    } else if !waiting_on.is_empty() {
                        "waiting"
                    } else {
                        "ready"
                    }
                }
            }
        } else {
            let members: Vec<&str> = steps_of
                .get(id.as_str())
                .map(|m| {
                    m.iter()
                        .map(|s| s["state"].as_str().unwrap_or(""))
                        .collect()
                })
                .unwrap_or_default();
            if is_done(&mut d, &id, &linked_of) {
                "done"
            } else if members.contains(&"blocked") {
                "blocked"
            } else if members.contains(&"active") || members.contains(&"done") {
                "active"
            } else if !waiting_on.is_empty() {
                "waiting"
            } else {
                "ready"
            }
        };
        let started = matches!(derived, "done" | "blocked" | "active");
        let started_early = started && !waiting_on.is_empty();
        put(
            &mut out,
            id,
            DerivedNode {
                derived: derived.into(),
                waiting_on,
                started_early,
            },
        );
    }
    for (id, node) in step_nodes {
        put(&mut out, id, node);
    }
    // 정수 꼴 키는 맨 앞 오름차순(안정 정렬이라 나머지는 넣은 순서 그대로).
    out.sort_by_key(|(k, _)| match js_index_key(k) {
        Some(n) => (0, n),
        None => (1, 0),
    });
    out
}

/// TS `planProgress(doc, linked)` — `derivePlan` 의 파생 상태로 단위를 센다.
pub fn plan_progress(doc: &Value, linked: &HashMap<String, Linked>) -> Progress {
    let empty = Vec::new();
    let groups_v = doc["groups"].as_array().unwrap_or(&empty);
    let steps_v = doc["steps"].as_array().unwrap_or(&empty);
    let gid = |g: &Value| g["id"].as_str().unwrap_or("").to_string();
    let derived: HashMap<String, String> = derive_plan(doc, linked)
        .into_iter()
        .map(|(k, n)| (k, n.derived))
        .collect();
    let mut units: Vec<String> = steps_v.iter().map(gid).collect();
    units.extend(
        groups_v
            .iter()
            .filter(|g| truthy_str(&g["linkedRootId"]).is_some())
            .map(gid),
    );
    let mut p = Progress {
        total: units.len() as i64,
        ..Default::default()
    };
    for id in &units {
        match derived.get(id).map(String::as_str) {
            Some("done") => p.done += 1,
            Some("active") => p.active += 1,
            Some("blocked") => p.blocked += 1,
            Some("waiting") => p.waiting += 1,
            _ => {}
        }
    }
    p
}

struct Row {
    body: String,
    id: String,
    seq: i64,
    thread_root_id: Option<String>,
    is_root: bool,
}

/// 계획들의 처분 스냅숏 칸과 DB 의 지금(epoch 초) — `$1` 루트들.
const DISPOSES_SQL: &str = "select root_id::text, dispose::text, extract(epoch from now())::int8 \
     from thread_plan where root_id = any($1::uuid[])";

/// 루트 → 미처분 단계 수. 읽지 못하면(그 칸 권한이 없는 풀 등) `None` — 진행률은 그대로 내고 수만 빠진다.
/// 트랜잭션 안에서는 부르지 않는다(실패한 문장이 트랜잭션을 깬다).
async fn undisposed_counts(
    conn: &mut sqlx::PgConnection,
    roots: &[String],
    plans: &HashMap<String, (String, Value, i64, String)>,
) -> Option<HashMap<String, usize>> {
    use super::plan_dispose_snapshot::{Snapshot, view_count};
    let rows: Vec<(String, String, i64)> = sqlx::query_as(DISPOSES_SQL)
        .bind(roots)
        .fetch_all(&mut *conn)
        .await
        .ok()?;
    Some(
        rows.into_iter()
            .filter_map(|(root, raw, now)| {
                let (_, doc, _, _) = plans.get(&root)?;
                let snap = Snapshot::parse(&serde_json::from_str::<Value>(&raw).ok()?);
                let n = view_count(doc, &snap, now);
                Some((root, n))
            })
            .collect(),
    )
}

/// 머리 행의 `planProgress` 값. `undisposed`(미처분 단계 수 — 「손볼 곳」)는 읽었을 때만 붙는다 — 키가 없으면 「모른다」다.
fn progress_value(p: &Progress, rev: i64, updated: &str, undisposed: Option<usize>) -> Value {
    let mut o = Map::new();
    o.insert("done".into(), p.done.into());
    o.insert("total".into(), p.total.into());
    o.insert("active".into(), p.active.into());
    o.insert("blocked".into(), p.blocked.into());
    o.insert("waiting".into(), p.waiting.into());
    o.insert("rev".into(), rev.into());
    o.insert("updatedAt".into(), updated.into());
    if let Some(n) = undisposed {
        o.insert("undisposed".into(), n.into());
    }
    Value::Object(o)
}

/// TS `attachPlanProgress` — 머리 행마다 `planProgress`(계획 없으면 null). 쿼리는 최대 둘(계획들, 연결 자식들).
/// `with_undisposed` 면 미처분 단계 수도 읽어 `planProgress.undisposed` 로 싣는다(쿼리 하나 더).
async fn attach_plan_progress(
    conn: &mut sqlx::PgConnection,
    rows: &mut [Row],
    with_undisposed: bool,
) -> Result<(), sqlx::Error> {
    let roots: Vec<String> = rows
        .iter()
        .filter(|r| r.is_root)
        .map(|r| r.id.clone())
        .collect();
    if roots.is_empty() {
        return Ok(());
    }
    let s = sql();
    let plan_rows: Vec<(String, String, String, i64, String)> = sqlx::query_as(s.plans.as_str())
        .bind(&roots)
        .fetch_all(&mut *conn)
        .await?;
    let mut plans: HashMap<String, (String, Value, i64, String)> = HashMap::new();
    let mut children: Vec<String> = Vec::new();
    for (root, channel, doc, rev, updated) in plan_rows {
        let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
        for c in linked_roots(&doc) {
            if !children.contains(&c) {
                children.push(c);
            }
        }
        plans.insert(root, (channel, doc, rev, updated));
    }
    // 자식: (채널, 공개인가, 진행률 — 계획이 없으면 None). 자식의 연결 그룹은 다시 풀지 않는다(1단).
    let mut facts: HashMap<String, (String, bool, Option<Progress>)> = HashMap::new();
    if !children.is_empty() {
        let child_rows: Vec<(String, String, Option<String>, bool)> =
            sqlx::query_as(s.children.as_str())
                .bind(&children)
                .fetch_all(&mut *conn)
                .await?;
        let none = HashMap::new();
        for (id, channel, doc, public) in child_rows {
            let progress = doc
                .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                .filter(|d| !d.is_null())
                .map(|d| plan_progress(&d, &none));
            facts.insert(id, (channel, public, progress));
        }
    }
    let counts = if with_undisposed && !plans.is_empty() {
        undisposed_counts(conn, &roots, &plans).await
    } else {
        None
    };
    for r in rows.iter_mut().filter(|r| r.is_root) {
        let pp = match plans.get(&r.id) {
            None => Value::Null,
            Some((channel, doc, rev, updated)) => {
                let mut map = HashMap::new();
                for id in linked_roots(doc) {
                    let l = match facts.get(&id) {
                        Some((c, public, progress)) if *public || c == channel => {
                            Linked::Shown(progress.unwrap_or_default())
                        }
                        _ => Linked::Hidden,
                    };
                    map.insert(id, l);
                }
                let n = counts.as_ref().map(|m| m.get(&r.id).copied().unwrap_or(0));
                progress_value(&plan_progress(doc, &map), *rev, updated, n)
            }
        };
        // 행 JSON 의 맨 끝 `}` 앞에 끼운다 — 칸 순서를 지키려고 다시 파싱하지 않는다.
        if r.body.ends_with('}') {
            r.body.pop();
            r.body.push_str(",\"planProgress\":");
            r.body.push_str(&pp.to_string());
            r.body.push('}');
        }
    }
    Ok(())
}

/// TS `readListRow` — 목록에 보이는 모양 그대로 한 행(자리표시자 포함, 머리면 `planProgress` 까지). 목록에서 사라졌으면 None.
/// 지우기(`msg_delete.rs`)가 「지운 자리가 남았나」를 판정 규칙을 다시 쓰지 않고 묻는 길이다.
pub(crate) async fn read_list_row(
    conn: &mut sqlx::PgConnection,
    channel: &str,
    id: &str,
) -> Result<Option<String>, sqlx::Error> {
    let got = sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(
        sql().read_list_row.as_str(),
    )
    .bind(channel)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((body, id, seq, thread_root_id, is_root)) = got else {
        return Ok(None);
    };
    let mut rows = [Row {
        body,
        id,
        seq,
        thread_root_id,
        is_root,
    }];
    // 쓰기 트랜잭션 안에서 불린다 — 멈춤 수는 읽지 않는다(키가 없으면 앱은 「모른다」로 읽어 앞 값을 지킨다).
    attach_plan_progress(conn, &mut rows, false).await?;
    let [mut row] = rows;
    super::card_ui::attach(&mut row.body);
    super::ui_check::attach(conn, &mut row.body).await;
    Ok(Some(row.body))
}

async fn exists(
    pool: &PgPool,
    q: &'static str,
    binds: (&str, Option<&str>, i64),
) -> Result<bool, sqlx::Error> {
    let mut query = sqlx::query_scalar::<_, i32>(q).bind(binds.0);
    if let Some(t) = binds.1 {
        query = query.bind(t);
    }
    Ok(query.bind(binds.2).fetch_optional(pool).await?.is_some())
}

/// 본문 줄(feed) 페이지 한 번의 최대 줄 수.
pub(crate) const FEED_LIMIT_MAX: i64 = 100;

/// `GET /channels/{id}/messages`.
/// 갈래를 골라 행을 읽고 `planProgress` 를 붙인다 — REST 목록과 MCP `message.read`(S5.3 C4a-3)가 같이 쓴다.
async fn fetch_rows(pool: &PgPool, id: &str, q: &Query) -> Result<Vec<Row>, sqlx::Error> {
    fetch_rows_with(pool, id, q, super::thread_plan_read::dispose_view_on()).await
}

/// [`fetch_rows`] 의 몸통 — `with_undisposed` 면 머리 행에 미처분 단계 수도 싣는다(스위치와 떼어 시험한다).
async fn fetch_rows_with(
    pool: &PgPool,
    id: &str,
    q: &Query,
    with_undisposed: bool,
) -> Result<Vec<Row>, sqlx::Error> {
    let s = sql();
    // 본문 줄(feed) 페이지는 줄마다 스레드 집계를 붙인다 — 이미 배포된 앱이 450 줄을 물어도 100 줄로 자른다.
    // 받은 줄이 적으면 `hasMore` 가 참으로 남아 앱이 이어 받는다.
    let limit = q.limit.unwrap_or(200).min(if q.before.is_some() && q.feed {
        FEED_LIMIT_MAX
    } else {
        500
    });
    let half = ((limit + 1) / 2).max(1);
    let base = |text: &'static str| {
        sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(text).bind(id)
    };
    let fetched = if let Some(t) = q.thread.as_deref() {
        if let Some(a) = q.around {
            base(&s.thread_around)
                .bind(t)
                .bind(a)
                .bind(half)
                .fetch_all(pool)
                .await
        } else if let Some(b) = q.before {
            base(&s.thread_before)
                .bind(t)
                .bind(b)
                .bind(limit)
                .fetch_all(pool)
                .await
        } else if let Some(n) = q.since.filter(|n| *n > 0) {
            base(&s.thread_since)
                .bind(t)
                .bind(n)
                .bind(limit)
                .fetch_all(pool)
                .await
        } else {
            base(&s.thread_latest)
                .bind(t)
                .bind(limit)
                .fetch_all(pool)
                .await
        }
    } else if let Some(a) = q.around {
        // feed+around 는 쿼리로 받지 않는다(`parse_query`) — 점프 조회만 만든다.
        base(if q.feed { &s.around_feed } else { &s.around })
            .bind(a)
            .bind(half)
            .fetch_all(pool)
            .await
    } else if let Some(b) = q.before {
        base(if q.feed { &s.before_feed } else { &s.before })
            .bind(b)
            .bind(limit)
            .fetch_all(pool)
            .await
    } else if let Some(n) = q.since.filter(|n| *n > 0) {
        base(&s.since).bind(n).bind(limit).fetch_all(pool).await
    } else {
        base(&s.latest).bind(limit).fetch_all(pool).await
    };
    let mut rows: Vec<Row> = match fetched {
        Ok(r) => r
            .into_iter()
            .map(|(body, id, seq, thread_root_id, is_root)| Row {
                body,
                id,
                seq,
                thread_root_id,
                is_root,
            })
            .collect(),
        Err(e) => return Err(e),
    };
    // 연결은 진행률 붙이기 동안만 쥔다 — 읽기 풀은 작아서(outbox 리스너가 하나를 쥔다) 쥔 채 뒤의 hasMore 를 풀에 물으면 서로 기다린다.
    {
        let mut conn = pool.acquire().await?;
        attach_plan_progress(&mut conn, &mut rows, with_undisposed).await?;
    }
    // R5 카드 B(Q1): 모든 행에 출처 도장·서버 투영을 붙인다 — 읽을 때만, 저장하지 않는다.
    for r in rows.iter_mut() {
        super::card_ui::attach(&mut r.body);
    }
    // 체크 목록 ✓ 상태(`uiState`) — 스위치가 켜져 있을 때만. Checklist 가 든 행만 DB 를 묻는다.
    if super::ui_check::switch_on() {
        let mut conn = pool.acquire().await?;
        for r in rows.iter_mut() {
            super::ui_check::attach(&mut conn, &mut r.body).await;
        }
    }

    Ok(rows)
}

/// 채널 최신 목록의 행 JSON 글자들 — 미처분 수 스위치를 인자로 받는다(DB 시험이 쓴다).
pub async fn latest_rows_with(
    pool: &PgPool,
    channel: &str,
    with_undisposed: bool,
) -> Result<Vec<String>, sqlx::Error> {
    Ok(
        fetch_rows_with(pool, channel, &Query::default(), with_undisposed)
            .await?
            .into_iter()
            .map(|r| r.body)
            .collect(),
    )
}

/// MCP `message.read` — TS `listMessages(pool, channelId, { since, limit, threadRootId })` 의 행 JSON 글자들(가시성은 부른 쪽이 본다).
/// `turn` 이 있으면 (나, 턴 id) — 그 턴이 이 채널(스레드)에 쓴 글만 since 뒤로 읽는다([`turn_scoped`]).
pub(crate) async fn rows_for_mcp(
    pool: &PgPool,
    channel: &str,
    since: Option<i64>,
    limit: Option<i64>,
    thread: Option<String>,
    turn: Option<(&str, &str)>,
) -> Result<Vec<String>, sqlx::Error> {
    if let Some((me, turn_id)) = turn {
        return turn_rows(pool, channel, since, limit, thread.as_deref(), me, turn_id).await;
    }
    let q = Query {
        since,
        limit,
        thread,
        ..Query::default()
    };
    Ok(fetch_rows(pool, channel, &q)
        .await?
        .into_iter()
        .map(|r| r.body)
        .collect())
}

/// [`rows_for_mcp`] 의 턴 갈래 — 진행률·카드 투영은 붙이지 않는다(러너는 작성자·seq·kind·`meta.turnId` 만 본다).
async fn turn_rows(
    pool: &PgPool,
    channel: &str,
    since: Option<i64>,
    limit: Option<i64>,
    thread: Option<&str>,
    me: &str,
    turn_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let s = sql();
    let since = since.unwrap_or(0);
    let limit = limit.unwrap_or(200).min(500);
    let q = |text: &'static str| {
        sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(text).bind(channel)
    };
    let rows = match thread {
        Some(t) => {
            q(&s.thread_since_turn)
                .bind(t)
                .bind(since)
                .bind(limit)
                .bind(me)
                .bind(turn_id)
                .fetch_all(pool)
                .await?
        }
        None => {
            q(&s.since_turn)
                .bind(since)
                .bind(limit)
                .bind(me)
                .bind(turn_id)
                .fetch_all(pool)
                .await?
        }
    };
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn list_messages(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !is_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "id: invalid uuid",
        );
    }
    let q = match parse_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let s = sql();
    let pool = pool.as_ref();
    let visible: Option<bool> = match sqlx::query_scalar(s.visible.as_str())
        .bind(&me.id)
        .bind(&id)
        .fetch_optional(pool)
        .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    if visible == Some(false) {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "not a member of this dm channel",
        );
    }

    let rows = match fetch_rows(pool, &id, &q).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    };

    // hasMore — 스레드는 그 스레드 답글로만(since·around 면 false), 채널은 첫 행 seq 로(피드면 본문에 설 줄로).
    let has_more = if let Some(t) = q.thread.as_deref() {
        // TS `m.threadRootId === q.thread` — 글자 그대로 비교한다(대문자 uuid 면 맞는 답글이 없다).
        let oldest = rows.iter().find(|r| r.thread_root_id.as_deref() == Some(t));
        match oldest {
            Some(r) if q.since.is_none() && q.around.is_none() => {
                exists(pool, &s.has_older_thread, (id.as_str(), Some(t), r.seq)).await
            }
            _ => Ok(false),
        }
    } else if let Some(first) = rows.first() {
        let text = if q.feed {
            &s.has_older_feed
        } else {
            &s.has_older_channel
        };
        exists(pool, text, (id.as_str(), None, first.seq)).await
    } else {
        Ok(false)
    };
    let has_more = match has_more {
        Ok(b) => b,
        Err(e) => return internal(e),
    };

    let mut out = String::with_capacity(rows.iter().map(|r| r.body.len() + 1).sum::<usize>() + 32);
    out.push_str("{\"messages\":[");
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&r.body);
    }
    out.push_str("],\"hasMore\":");
    out.push_str(if has_more { "true" } else { "false" });
    out.push('}');
    json_ok(out)
}

/// 점프 조회 한쪽(위·아래)의 기본 줄 수와 상한 — `?limit=` 로 조절한다.
const JUMP_SIDE_DEFAULT: i64 = 50;
const JUMP_SIDE_MAX: i64 = 100;

/// 점프 조회의 쿼리 — `limit`(한쪽 줄 수, 1..=100, 넘으면 100) 하나만 받는다.
fn parse_jump_query(raw: Option<&str>) -> Result<i64, &'static str> {
    let mut side = JUMP_SIDE_DEFAULT;
    for (k, v) in url::form_urlencoded::parse(raw.unwrap_or("").as_bytes()) {
        match k.as_ref() {
            "limit" => {
                let n = js_number(&v);
                if !(n.is_finite() && n.fract() == 0.0 && n >= 1.0) {
                    return Err("limit: must be a positive integer");
                }
                side = (n.min(JUMP_SIDE_MAX as f64)) as i64;
            }
            _ => return Err("unknown query parameter (only limit)"),
        }
    }
    Ok(side)
}

fn push_rows(out: &mut String, rows: &[Row]) {
    out.push('[');
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&r.body);
    }
    out.push(']');
}

/// `GET /messages/{id}/jump` — 링크·저장 글로 건너뛸 때 한 번에 받는다(S4): 대상 행 + 그 채널의 본문 줄(feed) around 창
/// (대상 seq 기준 위·아래 각 `limit` 줄, 위쪽은 기준 줄 포함) + `hasOlder`·`hasNewer`. 대상이 답글이면 채널 창의 기준은 그 뿌리 글이고,
/// 스레드 around 창(`GET /channels/{id}/messages?thread=&around=` 와 같은 꼴, `hasMore` 는 false)과 `threadRootId` 를 함께 싣는다.
/// 판정은 `GET /messages/{id}` 와 같다: 인증(401) → id 검사(400) → 쿼리(400) → 지운 것·없는 것 404 → 채널을 볼 수 없으면 403.
pub async fn jump(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !is_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "id: invalid uuid",
        );
    }
    let side = match parse_jump_query(raw.as_deref()) {
        Ok(n) => n,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let pool = pool.as_ref();
    let (mut target, channel) = match super::msg_read::visible_message(pool, &me.id, &id).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (seq, root) = match serde_json::from_str::<Value>(&target) {
        Ok(v) => (
            v["seq"].as_i64(),
            v["threadRootId"].as_str().map(str::to_string),
        ),
        Err(_) => (None, None),
    };
    let Some(seq) = seq else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        );
    };
    super::card_ui::attach(&mut target);
    if super::ui_check::switch_on()
        && let Ok(mut conn) = pool.acquire().await
    {
        super::ui_check::attach(&mut conn, &mut target).await;
    }
    // 채널 창의 기준 — 답글이면 뿌리 글의 seq(뿌리가 지워졌어도 행은 있다).
    let anchor = match root.as_deref() {
        None => seq,
        Some(r) => {
            match sqlx::query_scalar::<_, i64>(
                "select seq::int8 from message where id = $1::uuid and channel_id = $2::uuid",
            )
            .bind(r)
            .bind(&channel)
            .fetch_optional(pool)
            .await
            {
                Ok(Some(n)) => n,
                Ok(None) => seq,
                Err(e) => return internal(e),
            }
        }
    };
    let feed_q = Query {
        around: Some(anchor),
        feed: true,
        limit: Some(side * 2),
        ..Query::default()
    };
    let feed = match fetch_rows(pool, &channel, &feed_q).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let s = sql();
    let (has_older, has_newer) = match (feed.first(), feed.last()) {
        (Some(first), Some(last)) => {
            let older = exists(pool, &s.has_older_feed, (channel.as_str(), None, first.seq)).await;
            let newer = exists(pool, &s.has_newer_feed, (channel.as_str(), None, last.seq)).await;
            match (older, newer) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(e), _) | (_, Err(e)) => return internal(e),
            }
        }
        _ => (false, false),
    };
    let thread = match root.as_deref() {
        None => None,
        Some(r) => {
            let q = Query {
                thread: Some(r.to_string()),
                around: Some(seq),
                limit: Some(side * 2),
                ..Query::default()
            };
            match fetch_rows(pool, &channel, &q).await {
                Ok(rows) => Some(rows),
                Err(e) => return internal(e),
            }
        }
    };

    let cap = target.len()
        + feed.iter().map(|r| r.body.len() + 1).sum::<usize>()
        + thread
            .as_ref()
            .map_or(0, |t| t.iter().map(|r| r.body.len() + 1).sum::<usize>())
        + 256;
    let mut out = String::with_capacity(cap);
    out.push_str("{\"message\":");
    out.push_str(&target);
    out.push_str(",\"channelId\":");
    out.push_str(&Value::from(channel.as_str()).to_string());
    out.push_str(",\"threadRootId\":");
    match root.as_deref() {
        Some(r) => out.push_str(&Value::from(r).to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"feed\":{\"messages\":");
    push_rows(&mut out, &feed);
    out.push_str(",\"hasOlder\":");
    out.push_str(if has_older { "true" } else { "false" });
    out.push_str(",\"hasNewer\":");
    out.push_str(if has_newer { "true" } else { "false" });
    out.push_str("},\"thread\":");
    match &thread {
        Some(rows) => {
            out.push_str("{\"messages\":");
            push_rows(&mut out, rows);
            out.push_str(",\"hasMore\":false}");
        }
        None => out.push_str("null"),
    }
    out.push('}');
    json_ok(out)
}

/// 코어 라우터에 합칠 줄 — `msg_read.rs` 와 같은 길(인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/channels/{id}/messages", list_messages)
        .get("/messages/{id}/jump", jump)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 턴 갈래는 since 갈래에 「나·그 턴」 조건만 더한 것이다 — 스레드 문장은 머리·답 두 곳, 채널 문장은 한 곳.
    #[test]
    fn turn_scoped_since_adds_author_and_turn() {
        let s = sql();
        let cond =
            |n: &str, t: &str| format!("m.author_id = {n}::uuid and m.meta->>'turnId' = {t} and");
        assert_eq!(s.thread_since_turn.matches(&cond("$5", "$6")).count(), 2);
        assert_eq!(s.since_turn.matches(&cond("$4", "$5")).count(), 1);
        assert_eq!(
            s.thread_since_turn
                .replace(&format!(" {}", cond("$5", "$6")), ""),
            s.thread_since
        );
        assert_eq!(
            s.since_turn.replace(&format!(" {}", cond("$4", "$5")), ""),
            s.since
        );
    }

    /// 점프 조회의 채널 창은 around 갈래의 두 반쪽에만 본문 줄 조건을 더한 것이고, hasNewer 는 hasOlder 의 방향만 뒤집은 것이다.
    #[test]
    fn jump_feed_sql_is_around_plus_feed_cond() {
        let s = sql();
        assert_eq!(s.around_feed.matches(FEED_COND).count(), 2);
        assert_eq!(s.around_feed.replace(FEED_COND, ""), s.around);
        assert!(s.has_newer_feed.contains("m.seq > $2"));
        assert_eq!(
            s.has_newer_feed.replace("m.seq > $2", "m.seq < $2"),
            s.has_older_feed
        );
    }

    #[test]
    fn jump_query_limit() {
        assert_eq!(parse_jump_query(None), Ok(50));
        assert_eq!(parse_jump_query(Some("limit=7")), Ok(7));
        assert_eq!(parse_jump_query(Some("limit=500")), Ok(100));
        assert!(parse_jump_query(Some("limit=0")).is_err());
        assert!(parse_jump_query(Some("limit=1.5")).is_err());
        assert!(parse_jump_query(Some("limit=x")).is_err());
        assert!(parse_jump_query(Some("around=3")).is_err());
    }

    #[test]
    fn golden_sql_loads() {
        let s = sql();
        assert!(s.latest.contains("order by m.seq desc limit $2"));
        assert!(s.thread_around.contains("m.thread_root_id = $2::uuid"));
        assert!(s.has_older_feed.contains("m.seq < $2"));
        assert!(s.plans.contains("thread_plan"));
        assert!(s.children.contains("false as viewer_visible"));
        // 여러 계획을 한 번에 읽는 두 문장은 문서가 아니라 요약 칸을 읽는다.
        assert!(s.plans.contains("channel_id, digest as doc, rev"));
        assert!(s.children.contains(" p.digest as doc,") && !s.children.contains("p.doc"));
    }

    #[test]
    fn number_like_js() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number(" 5 "), 5.0);
        assert_eq!(js_number("0x10"), 16.0);
        assert_eq!(js_number("1e2"), 100.0);
        assert_eq!(js_number("5.0"), 5.0);
        assert!(js_number("5a").is_nan());
        assert!(js_number("inf").is_nan());
        assert!(js_number("--1").is_nan());
        assert!(js_number(".").is_nan());
        assert_eq!(js_number(".5"), 0.5);
        assert_eq!(js_number("Infinity"), f64::INFINITY);
    }

    #[test]
    fn query_rules() {
        assert_eq!(parse_query(None), Ok(Query::default()));
        assert_eq!(parse_query(Some("since=")).unwrap().since, Some(0));
        assert_eq!(parse_query(Some("limit=500")).unwrap().limit, Some(500));
        assert!(parse_query(Some("limit=0")).is_err());
        assert!(parse_query(Some("limit=501")).is_err());
        assert!(parse_query(Some("since=-1")).is_err());
        assert!(parse_query(Some("since=1.5")).is_err());
        assert!(parse_query(Some("since=1&before=2")).is_err());
        assert!(parse_query(Some("since=1&since=2")).is_err());
        assert!(parse_query(Some("feed=1")).is_err());
        assert!(
            parse_query(Some(
                "feed=1&before=3&thread=0f8fad5b-d9cb-469f-a165-70867728950e"
            ))
            .is_err()
        );
        assert!(parse_query(Some("feed=true&before=3")).is_err());
        assert!(parse_query(Some("feed=1&before=3")).unwrap().feed);
        assert!(parse_query(Some("thread=nope")).is_err());
        assert_eq!(parse_query(Some("x=1&limit=3")).unwrap().limit, Some(3));
    }

    fn step(id: &str, group: Option<&str>, state: &str, deps: &[&str]) -> Value {
        json!({"id": id, "groupId": group, "title": id, "state": state, "links": [], "dependsOn": deps})
    }

    #[test]
    fn progress_counts_like_ts() {
        let doc = json!({
            "goal": "g",
            "groups": [
                {"id": "g1", "title": "a", "dependsOn": []},
                {"id": "g2", "title": "b", "dependsOn": ["g1"]},
                {"id": "g3", "title": "linked", "linkedRootId": "c1", "dependsOn": []},
                {"id": "g4", "title": "hidden", "linkedRootId": "c2", "dependsOn": []},
                {"id": "g5", "title": "empty", "dependsOn": []}
            ],
            "steps": [
                step("s1", Some("g1"), "done", &[]),
                step("s2", Some("g1"), "active", &[]),
                step("s3", Some("g2"), "pending", &[]),
                step("s4", None, "pending", &["g5"]),
                step("s5", None, "blocked", &[]),
                step("s6", None, "pending", &[])
            ]
        });
        let mut m = HashMap::new();
        m.insert(
            "c1".to_string(),
            Linked::Shown(Progress {
                done: 2,
                total: 2,
                ..Default::default()
            }),
        );
        m.insert("c2".to_string(), Linked::Hidden);
        // s1 done · s2 active · s3 waiting(g1 덜 끝남) · s4 waiting(빈 그룹은 끝난 게 아님) · s5 blocked · s6 ready · g3 done · g4 hidden
        assert_eq!(
            plan_progress(&doc, &m),
            Progress {
                done: 2,
                total: 8,
                active: 1,
                blocked: 1,
                waiting: 2
            }
        );
        // 맵에 없는 연결 그룹은 total 0 으로 읽힌다 → ready.
        assert_eq!(
            plan_progress(&doc, &HashMap::new()),
            Progress {
                done: 1,
                total: 8,
                active: 1,
                blocked: 1,
                waiting: 2
            }
        );
        assert_eq!(linked_roots(&doc), vec!["c1".to_string(), "c2".to_string()]);
    }

    #[test]
    fn progress_value_adds_undisposed_only_when_read() {
        let p = Progress {
            done: 1,
            total: 3,
            active: 2,
            ..Default::default()
        };
        // 읽지 않았으면 전과 같은 글자다 — 키가 없다.
        assert_eq!(
            progress_value(&p, 7, "t", None),
            json!({"done": 1, "total": 3, "active": 2, "blocked": 0, "waiting": 0, "rev": 7, "updatedAt": "t"})
        );
        // 읽었으면 0 도 싣는다 — 「없다」와 「모른다」가 갈린다.
        assert_eq!(progress_value(&p, 7, "t", Some(0))["undisposed"], 0);
        assert_eq!(progress_value(&p, 7, "t", Some(2))["undisposed"], 2);
    }

    #[test]
    fn progress_survives_cycles() {
        let doc = json!({"goal": "", "groups": [], "steps": [
            step("s1", None, "pending", &["s2"]),
            step("s2", None, "pending", &["s1"])
        ]});
        assert_eq!(
            plan_progress(&doc, &HashMap::new()),
            Progress {
                done: 0,
                total: 2,
                active: 0,
                blocked: 0,
                waiting: 2
            }
        );
    }
}
