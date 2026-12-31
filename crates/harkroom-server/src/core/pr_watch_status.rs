//! S5.4 — `POST /agent/pr-watches/{id}/status`(TS `mergeRoutes.ts` → `prWatch.ts::reportWatchStatus`). 오퍼레이터가 gh 로 읽은
//! PR 상태를 받아 감시를 넘기고, 바뀌었으면 구독자 스레드마다 시스템 줄 하나와 `wake` 하나를 남긴다. `{ changed, state }`.
//!
//! - 위임 v2 스위치가 꺼져 있으면 409 `disabled`. 값이 없는 채로 뜬 서버는 이 라우트를 붙이지 않는다(`main.rs`).
//! - 체크 정렬은 TS `localeCompare`(ICU 루트 콜레이션)를 [`collate`] 로 흉내 낸다: 공백 < 문장부호·기호(CLDR 루트 순) < 숫자 < 글자,
//!   글자는 대소문자를 먼저 무시해 비교하고 같으면 소문자가 앞이다. ASCII 밖 글자는 코드포인트 순(악센트 접기 없음)이다 —
//!   체크 이름은 사실상 ASCII 라 어긋나는 일은 비-ASCII 이름끼리의 순서뿐이다(본문에는 개수만, meta 에만 실린다).
//! - TS 의 `now`(JS `new Date()`)는 DB `now()` 로 본다.
//! - 시스템 줄이 TS 몫 스레드에 닿으면(`Outcome::ToTs`) 감시는 이미 넘어갔으므로 TS 로 넘기지 않고 그 구독자를 건너뛴다
//!   (TS `posted.failure` 와 같은 처리). 문서화된 어긋남이다.
//! - 깨움은 할 일이 생긴 줄에만 건다([`wakes`]). 체크가 도는 진행만 바뀌면 줄은 서지만 깨우지 않는다 — 한 스레드의 턴은 하나씩
//!   돌아서, 진행마다 깨우면 사람 글·예약이 그 뒤로 밀린다. 새로 깨울 때는 같은 감시의 아직 안 뜬 앞 깨움을 닫는다([`SUPERSEDE_SQL`]).
//! - fail-closed: 글 경로와 [`PR_WATCH_STATUS_PRIVILEGES`] 가 다 있을 때만 붙는다.
use super::grant_reads::through_operator;
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use super::msg_read::is_uuid;
use super::readiness::Gate;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::sync::{Arc, OnceLock};

/// 쓰기 풀에 있어야 하는 칸 권한(글 경로는 `msg_post::MESSAGE_POST_PRIVILEGES` 로 따로 본다).
/// 새 운영 GRANT: `grant update (last_status, last_polled_at) on pr_watch`(state·ended_at 은 due 묶음에서 받았다).
pub const PR_WATCH_STATUS_PRIVILEGES: &[(&str, &str)] = &[
    ("pr_watch", "SELECT"),
    ("pr_watch.last_status", "UPDATE"),
    ("pr_watch.last_polled_at", "UPDATE"),
    ("pr_watch.state", "UPDATE"),
    ("pr_watch.ended_at", "UPDATE"),
    ("pr_watch_subscriber", "SELECT"),
    // 깨울 때 구독을 잠근다([`super::wake_origin::watch_still`]) — `pr.watch` 묶음에서 이미 받은 칸이다.
    ("pr_watch_subscriber.delegation_id", "UPDATE"),
    ("account_grant", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("inbox", "INSERT"),
    // 같은 감시의 앞 깨움 닫기([`SUPERSEDE_SQL`]).
    ("wake", "SELECT"),
    ("wake.state", "UPDATE"),
    ("wake.closed_at", "UPDATE"),
    ("message", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    // 큐 감시 끝 → 위임자 깨움(`LEADS_SQL`). 같은 쓰기 풀이 `pr.watch` 묶음(`PR_WATCH_PRIVILEGES`)에서 이미 받은 SELECT 다.
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
];

pub const PR_WATCH_STATES: &[&str] = &["OPEN", "CLOSED", "MERGED"];
pub const PR_WATCH_CONCLUSIONS: &[&str] = &[
    "",
    "SUCCESS",
    "FAILURE",
    "NEUTRAL",
    "CANCELLED",
    "SKIPPED",
    "TIMED_OUT",
    "ACTION_REQUIRED",
    "STALE",
    "ERROR",
    "STARTUP_FAILURE",
    "QUEUED",
    "IN_PROGRESS",
    "COMPLETED",
    "WAITING",
    "REQUESTED",
    "PENDING",
    "EXPECTED",
];
const CONCLUDED: &[&str] = &[
    "SUCCESS",
    "FAILURE",
    "NEUTRAL",
    "CANCELLED",
    "SKIPPED",
    "TIMED_OUT",
    "ACTION_REQUIRED",
    "STALE",
    "ERROR",
    "STARTUP_FAILURE",
];

// 보고하는 에이전트의 구독 줄 하나 — 큐 감시(`merge_queue`) 줄이 있으면 그것을 먼저 고른다(grant 재확인을 건너뛰는 갈래).
const WATCH_SQL: &str = "select w.id::text, w.repo, w.number, w.head, w.until, w.last_status::text, s.channel_id::text, s.source \
       from pr_watch w join pr_watch_subscriber s on s.watch_id = w.id and s.account_id = $2::uuid \
      where w.id = $1::uuid and w.state = 'open' order by (s.source = 'merge_queue') desc limit 1";
const CHANGED_SQL: &str =
    "select ($1::jsonb is distinct from last_status) as c from pr_watch where id = $2::uuid";
const UPDATE_SQL: &str = "update pr_watch set last_status = $2::jsonb, last_polled_at = now(), \
            state = coalesce($3, state), ended_at = case when $3::text is null then null else now() end \
      where id = $1::uuid and state = 'open' and last_status is not distinct from $4::jsonb";
const SUBS_SQL: &str = "select account_id::text, channel_id::text, thread_root_id::text, source from pr_watch_subscriber where watch_id = $1::uuid";
/// 큐 감시가 끝났을 때 같이 깨울 위임자 — 그 스레드에서 큐에 넣은 에이전트(`$2`)에게 일을 넘겼고 아직 닫히지 않은 위임의 머리.
/// 살아 있는 에이전트만(사람은 `wake` 로 깨우지 않는다 — 시스템 줄이 스레드에 보인다).
const LEADS_SQL: &str = "select distinct d.lead_account_id::text from team_delegation d \
       join team_delegation_item di on di.delegation_id = d.id \
       join account a on a.id = d.lead_account_id \
      where d.thread_root_id = $1::uuid and di.delegate_account_id = $2::uuid \
        and (di.outcome is null or di.outcome = 'reported') and d.lead_account_id <> $2::uuid \
        and a.kind = 'agent' and a.disabled_at is null and a.deleted_at is null";
const QUEUE_SOURCE: &str = "merge_queue";
const WAKE_SQL: &str = "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'wake') on conflict do nothing";

/// 같은 감시의 앞 줄로 선 깨움 가운데 아직 턴이 안 뜬 것을 닫는다 — 새 줄이 지금 상태를 다 싣고 있다.
/// `$1` 계정 · `$2` 새 줄 · `$3` 스레드 뿌리 · `$4` 감시 · `$5` 일(없으면 null — 감시를 건 사람별로 가른 줄끼리만 갈음한다).
/// 끝 줄(`state` 가 `open` 이 아닌 것)은 닫지 않는다. 러너가 쥔 것·임대가 살아 있는 것은 도는 턴의 원인 글이라 그대로 둔다.
pub const SUPERSEDE_SQL: &str = "update wake w set state = 'canceled', closed_at = now() \
       from message m \
      where w.account_id = $1::uuid and w.message_id <> $2::uuid and w.state in ('pending', 'delivered') \
        and w.inbox_id is null and (w.claimed_until is null or w.claimed_until <= now()) \
        and w.auth_work_id is not distinct from $5::uuid \
        and m.id = w.message_id and m.thread_root_id = $3::uuid and m.kind = 'system' \
        and m.meta->'prWatch'->>'watchId' = $4 and m.meta->'prWatch'->>'state' = 'open' \
        and not exists (select 1 from secret_turn_lease l where l.agent_id = w.account_id \
                          and l.cause_message_id = w.message_id and l.ended_at is null)";

fn grant_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        v["repo_grant_for"]
            .as_str()
            .expect("golden fragment repo_grant_for")
            .to_string()
    })
}

#[derive(Debug, PartialEq, Clone)]
pub struct Check {
    pub name: String,
    pub conclusion: String,
}

#[derive(Debug, PartialEq, Default, Clone)]
pub struct Status {
    pub state: String,
    pub head: String,
    pub checks: Vec<Check>,
    /// 머지 큐에 들어 있는가 — 칸을 보내지 않는 오퍼레이터(옛 판)는 `None` 이고, 그때는 큐 판정을 하지 않는다.
    pub in_queue: Option<bool>,
    /// GitHub `mergeStateStatus` — 칸을 보내지 않는 오퍼레이터(옛 판)나 모르는 값은 `None` 이고, 그때는 이 칸으로 깨우지 않는다.
    pub merge_state: Option<String>,
    /// `UNSTABLE` 일 때 필수 체크가 하나 이상이고 모두 통과했나 — 오퍼레이터의 머지 관문이 낸 답. 칸을 보내지 않는 옛 판은 `None`.
    pub required_passed: Option<bool>,
    /// 큐에서 빠진 까닭(GitHub `RemovedFromMergeQueueEvent.reason`) — 오퍼레이터가 읽었을 때만. [`clean_reason`] 을 거친 글자다.
    pub removed: Option<String>,
}

/// 받는 `mergeStateStatus` 값. `UNKNOWN`(GitHub 이 아직 계산 중)은 받지 않고 앞 값을 잇는다([`keep_merge_state`]).
const MERGE_STATES: &[&str] = &[
    "BEHIND",
    "BLOCKED",
    "CLEAN",
    "DIRTY",
    "DRAFT",
    "HAS_HOOKS",
    "UNSTABLE",
];

/// GitHub 이 머지를 막지 않는 상태인가. `UNSTABLE` 은 안 끝났거나 실패한 체크가 있다는 뜻이다 — 필수 체크를 정하지 않은 저장소에서는
/// 어느 체크가 실패해도 이 값이므로 체크 통과로 읽지 않는다([`Status::required_passed`]).
pub(crate) fn mergeable(state: &str) -> bool {
    matches!(state, "CLEAN" | "HAS_HOOKS" | "UNSTABLE")
}

/// 이번 보고에 머지 상태가 없으면 앞 보고의 값을 잇는다 — 계산 중(`UNKNOWN`)이 끼었다고 같은 상태를 두 번 알리지 않는다.
/// head 가 바뀌었으면 잇지 않는다.
fn keep_merge_state(last: Option<&Value>, sum: &mut Status) {
    if sum.merge_state.is_some() {
        return;
    }
    let text = |k: &str| last.and_then(|l| l.get(k)).and_then(Value::as_str);
    if text("head") == Some(sum.head.as_str()) {
        sum.merge_state = text("mergeState").map(str::to_owned);
    }
}

/// 까닭 글자의 상한(글자 수).
pub const REMOVED_REASON_MAX: usize = 80;

/// 큐에서 빠진 까닭을 시스템 줄에 실을 수 있는 글자로 줄인다 — ASCII 영숫자·`_`·공백만 남기고 [`REMOVED_REASON_MAX`] 자에서
/// 자른다. 문장부호는 하나도 남지 않으므로 링크·참조·마크다운·멘션 꼴이 만들어지지 않는다(이 값은 바깥에서 온 글이고 스레드에
/// 보인다. GitHub 의 까닭 값은 `FAILED_CHECKS` 같은 열거형 꼴이라 이 글자로 충분하다). 남는 것이 없으면 `None`.
pub fn clean_reason(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ' ')
        .collect();
    let kept: String = kept
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(REMOVED_REASON_MAX)
        .collect();
    let kept = kept.trim_end().to_owned();
    (!kept.is_empty()).then_some(kept)
}

/// zod 모양 그대로(남는 키는 버린다). 틀리면 None → 400.
pub fn parse_body(body: Option<&Value>) -> Option<Status> {
    let o = body?.as_object()?;
    let state = o
        .get("state")?
        .as_str()
        .filter(|s| PR_WATCH_STATES.contains(s))?;
    let head = o
        .get("headRefOid")?
        .as_str()
        .filter(|h| h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))?;
    let arr = o.get("checks")?.as_array()?;
    if arr.len() > 100 {
        return None;
    }
    let mut checks = Vec::with_capacity(arr.len());
    for c in arr {
        let c = c.as_object()?;
        let name = c.get("name")?.as_str()?;
        if name.encode_utf16().count() > 200 {
            return None;
        }
        let conclusion = c
            .get("conclusion")?
            .as_str()
            .filter(|s| PR_WATCH_CONCLUSIONS.contains(s))?;
        checks.push(Check {
            name: name.to_owned(),
            conclusion: conclusion.to_owned(),
        });
    }
    // 큐 칸 둘은 없어도 된다(옛 오퍼레이터). 모양이 틀리면 없는 것으로 본다 — 보고 전체를 거절하지 않는다.
    let in_queue = o.get("inQueue").and_then(Value::as_bool);
    let merge_state = o
        .get("mergeState")
        .and_then(Value::as_str)
        .filter(|s| MERGE_STATES.contains(s))
        .map(str::to_owned);
    let required_passed = o.get("requiredPassed").and_then(Value::as_bool);
    let removed = o
        .get("queueRemovedReason")
        .and_then(Value::as_str)
        .and_then(clean_reason);
    Some(Status {
        state: state.to_owned(),
        head: head.to_owned(),
        checks,
        in_queue,
        merge_state,
        required_passed,
        removed,
    })
}

/// CLDR 루트에서 ASCII 문장부호·기호의 순서(공백 다음, 숫자 앞).
const PUNCT_ORDER: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// 한 글자의 (1차 갈래, 1차 값, 3차 값). 갈래: 0 공백 · 1 문장부호·기호 · 2 숫자 · 3 글자 · 4 그 밖.
fn weight(c: char) -> (u8, u32, u8) {
    if c.is_whitespace() {
        return (0, c as u32, 0);
    }
    if let Some(i) = PUNCT_ORDER.find(c) {
        return (1, i as u32, 0);
    }
    if c.is_ascii_digit() {
        return (2, c as u32, 0);
    }
    if c.is_alphabetic() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        return (3, lower as u32, u8::from(c != lower));
    }
    (4, c as u32, 0)
}

/// TS `a.localeCompare(b)` 근사 — 1차(대소문자 무시)를 끝까지 본 뒤 3차(소문자 먼저).
pub fn collate(a: &str, b: &str) -> Ordering {
    let wa: Vec<_> = a.chars().map(weight).collect();
    let wb: Vec<_> = b.chars().map(weight).collect();
    let prim = |w: &[(u8, u32, u8)]| w.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>();
    prim(&wa)
        .cmp(&prim(&wb))
        .then_with(|| {
            wa.iter()
                .map(|x| x.2)
                .collect::<Vec<_>>()
                .cmp(&wb.iter().map(|x| x.2).collect::<Vec<_>>())
        })
        .then_with(|| a.cmp(b))
}

/// TS `summarize` — 이름 200자·결론 대문자 40자로 자르고 이름순.
pub fn summarize(s: &Status) -> Status {
    let mut checks: Vec<Check> = s
        .checks
        .iter()
        .map(|c| Check {
            name: super::api_results::js_slice(&c.name, 200),
            conclusion: c.conclusion.to_uppercase().chars().take(40).collect(),
        })
        .collect();
    checks.sort_by(|a, b| collate(&a.name, &b.name));
    Status {
        state: s.state.to_uppercase(),
        head: s.head.clone(),
        checks,
        in_queue: s.in_queue,
        merge_state: s.merge_state.clone(),
        required_passed: s.required_passed,
        removed: s.removed.clone(),
    }
}

/// `last_status` 에 남는 모양. 큐 칸은 보낸 보고에만 실린다 — 안 보내는 오퍼레이터의 줄은 전과 글자 그대로다.
/// 까닭은 싣지 않는다(바뀐 것 가르기에 끼지 않게 — 줄과 meta 에만 실린다).
fn status_json(s: &Status) -> Value {
    let mut v = json!({
        "state": s.state, "head": s.head,
        "checks": s.checks.iter().map(|c| json!({ "name": c.name, "conclusion": c.conclusion })).collect::<Vec<_>>(),
    });
    if let Some(q) = s.in_queue {
        v["inQueue"] = json!(q);
    }
    if let Some(m) = &s.merge_state {
        v["mergeState"] = json!(m);
    }
    v
}

/// 큐 감시(`merge_queue` · `until: merged`)인데 PR 은 열려 있고 큐 밖인가 — 큐에서 빠졌다고 볼 때만 참.
///
/// 한 번의 「큐 밖」으로는 끝내지 않는다: 앞 보고가 「큐 안」이었거나 앞 보고도 「큐 밖」이었을 때만이다. 큐에 넣은 직후 GitHub 이
/// 아직 큐 칸을 채우지 않은 한 번의 읽기로 감시를 끝내지 않으려는 것이다(그 경우 한 주기 늦게 잡힌다).
/// 큐 칸을 보내지 않는 오퍼레이터의 보고(`in_queue: None`)는 언제나 거짓이다.
pub fn left_queue(source: &str, until: &str, last: Option<&Value>, sum: &Status) -> bool {
    source == QUEUE_SOURCE
        && until == "merged"
        && sum.state == "OPEN"
        && sum.in_queue == Some(false)
        && last
            .and_then(|l| l.get("inQueue"))
            .is_some_and(Value::is_boolean)
}

/// 큐에서 빠진 줄 — PR 은 열려 있다. 까닭이 있으면 싣는다.
pub fn dequeued_line(repo: &str, number: i32, sum: &Status, head: &str) -> String {
    let short: String = sum.head.chars().take(9).collect();
    let why = sum
        .removed
        .as_deref()
        .map(|r| format!(" · 까닭: {r}"))
        .unwrap_or_default();
    let moved = if sum.head == head {
        ""
    } else {
        " · head 가 바뀌었다"
    };
    format!(
        "📤 {repo}#{number} 머지 큐에서 빠짐 — PR 은 열려 있다{why}{moved} · head {short} (머지 큐 감시)"
    )
}

/// TS `nextState`.
pub fn next_state(until: &str, head: &str, sum: &Status) -> Option<&'static str> {
    if until == "merged" {
        return (sum.state == "MERGED" || sum.state == "CLOSED").then_some("done");
    }
    if sum.state == "MERGED" {
        return Some("done");
    }
    if sum.state == "CLOSED" || sum.head != head {
        return Some("gone");
    }
    (!sum.checks.is_empty()
        && sum
            .checks
            .iter()
            .all(|c| CONCLUDED.contains(&c.conclusion.as_str())))
    .then_some("done")
}

/// 실패로 끝난 결론인가 — 줄의 「실패」 수([`line`])와 같은 기준이다.
pub(crate) fn failed(conclusion: &str) -> bool {
    CONCLUDED.contains(&conclusion) && !matches!(conclusion, "SUCCESS" | "NEUTRAL" | "SKIPPED")
}

/// 이 보고로 구독자를 깨울까. 거짓이면 줄만 선다.
///
/// 깨우는 것: 감시 끝(머지·닫힘·head 바뀜·큐에서 빠짐이 여기 든다) · PR 상태나 head 가 바뀜 · 큐에 들고 남 · 이름별 실패 수가
/// 늘어남 · 체크가 모두 끝남 · 충돌이 남 · 머지할 수 있게 됨(필수 체크가 모두 통과). 그 밖(대기 → 도는 중, 하나 더 통과, 다시 돌려 실패가 줄어듦)은 진행일 뿐이다.
pub fn wakes(last: Option<&Value>, sum: &Status, end: Option<&str>) -> bool {
    if end.is_some() {
        return true;
    }
    let text = |k: &str| last.and_then(|l| l.get(k)).and_then(Value::as_str);
    if text("state").is_some_and(|s| s != sum.state) || text("head").is_some_and(|h| h != sum.head)
    {
        return true;
    }
    let was_queued = last.and_then(|l| l.get("inQueue")).and_then(Value::as_bool);
    if let (Some(a), Some(b)) = (was_queued, sum.in_queue)
        && a != b
    {
        return true;
    }
    if let Some(now) = sum.merge_state.as_deref() {
        let was = text("mergeState");
        if (now == "DIRTY" && was != Some("DIRTY"))
            || (mergeable(now) && !was.is_some_and(mergeable))
        {
            return true;
        }
    }
    let before: Vec<(&str, &str)> = last
        .and_then(|l| l.get("checks"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c.get("name")?.as_str()?, c.get("conclusion")?.as_str()?)))
        .collect();
    let failures_now = |name: &str| {
        sum.checks
            .iter()
            .filter(|c| c.name == name && failed(&c.conclusion))
            .count()
    };
    let failures_before = |name: &str| {
        before
            .iter()
            .filter(|(n, k)| *n == name && failed(k))
            .count()
    };
    if sum
        .checks
        .iter()
        .any(|c| failures_now(&c.name) > failures_before(&c.name))
    {
        return true;
    }
    let all_now = !sum.checks.is_empty()
        && sum
            .checks
            .iter()
            .all(|c| CONCLUDED.contains(&c.conclusion.as_str()));
    let all_before = !before.is_empty() && before.iter().all(|(_, k)| CONCLUDED.contains(k));
    all_now && !all_before
}

/// 시스템 줄 본문(TS 와 글자 하나까지 같게).
pub fn line(repo: &str, number: i32, sum: &Status, end: Option<&str>, head: &str) -> String {
    let concluded = |c: &Check| CONCLUDED.contains(&c.conclusion.as_str());
    let done = sum.checks.iter().filter(|c| concluded(c)).count();
    let failing = sum.checks.iter().filter(|c| failed(&c.conclusion)).count();
    let tail = match end {
        Some("done") => " · 감시 끝",
        Some("gone") if sum.head != head => " · head 가 바뀌어 감시 끝",
        Some("gone") => " · PR 이 닫혀 감시 끝",
        _ => "",
    };
    format!(
        "👀 {repo}#{number} {} · 체크 {done}/{} 끝 · 실패 {failing}{tail}",
        sum.state,
        sum.checks.len()
    )
}

/// 머지 래퍼가 큐에 넣으며 건 감시(`source: merge_queue`)가 끝났을 때의 줄 — 머지됐으면 래퍼의 머지 줄과 같은 머리(🔀),
/// 머지 없이 닫혔으면 큐에서 빠졌다는 줄. 그 밖(아직 열림)은 `None` — 보통 감시 줄([`line`])을 쓴다.
pub fn queue_line(repo: &str, number: i32, sum: &Status, head: &str) -> Option<String> {
    let short: String = head.chars().take(9).collect();
    match sum.state.as_str() {
        "MERGED" => Some(format!(
            "🔀 {repo}#{number} 머지됨 · head {short} (머지 큐 감시)"
        )),
        "CLOSED" => Some(format!(
            "📤 {repo}#{number} 머지 큐에서 빠짐 — 머지되지 않고 닫혔다 · head {short} (머지 큐 감시)"
        )),
        _ => None,
    }
}

fn scopes(repo: &str) -> (String, String) {
    let scope = format!("repo:{repo}");
    let owner = repo.split_once('/').map_or(repo, |(o, _)| o);
    (scope, format!("repo:{owner}/*"))
}

/// 감시 구독의 일을 시킨 사람들 — `$1` 감시, `$2` 에이전트, `$3` 스레드(비면 모든 스레드).
const WATCH_ASKERS_SQL: &str = "select distinct k.requester_account_id::text from pr_watch_work p \
       join auth_work k on k.id = p.auth_work_id and k.assignee_account_id = p.account_id \
      where p.watch_id = $1::uuid and p.account_id = $2::uuid and ($3::uuid is null or p.thread_root_id = $3::uuid) \
        and k.requester_account_id is not null";

/// 이 저장소의 머지 허가가 있나. 시킨 사람별로 가르면 이 감시를 시킨 사람 가운데 하나의 허가여야 한다 — 모르면 없다.
async fn holds_grant(
    pool: &sqlx::PgPool,
    account: &str,
    repo: &str,
    channel: &str,
    (watch, thread): (&str, Option<&str>),
) -> sqlx::Result<bool> {
    let keyed = match super::grant_key::gate(account) {
        Gate::Waiting => return Ok(false),
        g => g == Gate::Open,
    };
    if !keyed {
        return granted_to(pool, account, repo, channel, None).await;
    }
    let askers: Vec<String> = sqlx::query_scalar(WATCH_ASKERS_SQL)
        .bind(watch)
        .bind(account)
        .bind(thread)
        .fetch_all(pool)
        .await?;
    for a in askers {
        if granted_to(pool, account, repo, channel, Some(a)).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 허가 하나를 본다. `asker` 가 있으면 그 사람이 시킨 일의 허가만이다.
async fn granted_to(
    pool: &sqlx::PgPool,
    account: &str,
    repo: &str,
    channel: &str,
    asker: Option<String>,
) -> sqlx::Result<bool> {
    let (scope, org) = scopes(repo);
    let keyed = asker.is_some();
    let sql = super::grant_key::merge_read(account, grant_sql(), keyed);
    let q = sqlx::query(sql)
        .bind(account.to_owned())
        .bind(vec![scope.clone(), org])
        .bind(scope)
        .bind(channel.to_owned())
        .bind("repo.merge");
    let q = if keyed { q.bind(asker) } else { q };
    Ok(q.fetch_optional(pool).await?.is_some())
}

/// 감시 없이 이 저장소의 PR 을 읽어도 되나([`super::pr_link`]) — 감시와 같은 허가다. 시킨 사람별로 가르는데 시킨 사람을 모르면 안 된다.
pub(crate) async fn repo_readable(
    pool: &sqlx::PgPool,
    account: &str,
    repo: &str,
    channel: &str,
    asker: Option<String>,
) -> sqlx::Result<bool> {
    match super::grant_key::gate(account) {
        Gate::Waiting => Ok(false),
        Gate::Open if asker.is_none() => Ok(false),
        Gate::Open => granted_to(pool, account, repo, channel, asker).await,
        _ => granted_to(pool, account, repo, channel, None).await,
    }
}

/// 체크를 한 낱말로 — 하나라도 실패로 끝났으면 `failed`, 다 끝났으면 `passed`, 도는 것이 있으면 `running`, 없으면 `unknown`.
/// 새 실행에 밀려 취소된 것(같은 이름의 취소되지 않은 실행이 있다)은 보지 않는다.
pub(crate) fn checks_state(s: &Status) -> &'static str {
    let gone = |c: &Check| matches!(c.conclusion.as_str(), "CANCELLED" | "STALE");
    let kept: Vec<&str> = s
        .checks
        .iter()
        .filter(|c| !(gone(c) && s.checks.iter().any(|o| o.name == c.name && !gone(o))))
        .map(|c| c.conclusion.as_str())
        .collect();
    if kept.iter().any(|c| failed(c)) {
        "failed"
    } else if kept.is_empty() {
        "unknown"
    } else if kept.iter().all(|c| CONCLUDED.contains(c)) {
        "passed"
    } else {
        "running"
    }
}

enum Done {
    Refused(StatusCode, &'static str),
    Ok(bool, &'static str),
}

type WatchRow = (
    String,
    String,
    i32,
    String,
    String,
    Option<String>,
    String,
    String,
);

async fn report(st: &PostState, agent: &str, watch: &str, status: &Status) -> sqlx::Result<Done> {
    let w = &st.write;
    let row: Option<WatchRow> = sqlx::query_as(WATCH_SQL)
        .bind(watch)
        .bind(agent)
        .fetch_optional(w)
        .await?;
    let Some((id, repo, number, head, until, last, channel, source)) = row else {
        // 감시가 아니면 위임에 이은 PR 일 수 있다 — 적기만 하고 줄·깨움은 없다.
        match super::pr_link::report(w, agent, watch, &summarize(status)).await? {
            Some(Ok(state)) => return Ok(Done::Ok(false, state)),
            Some(Err(code)) => return Ok(Done::Refused(StatusCode::FORBIDDEN, code)),
            None => {}
        }
        return Ok(Done::Refused(StatusCode::NOT_FOUND, "not_found"));
    };
    // 큐 감시는 서버가 머지 판정(1회 승인·위임장 줄·grant)을 통과시킨 바로 그 PR·head 에 건 것이다 — `account_grant` 가 없는
    // 길(1회 승인·위임장)로 넣은 머지도 끝을 알려야 하므로 여기서 grant 를 다시 보지 않는다. 손으로 건 감시는 그대로 본다.
    if source != QUEUE_SOURCE && !holds_grant(w, agent, &repo, &channel, (&id, None)).await? {
        return Ok(Done::Refused(StatusCode::FORBIDDEN, "not_granted"));
    }
    let last_json: Option<Value> = last.as_deref().and_then(|l| serde_json::from_str(l).ok());
    let read = summarize(status);
    let mut sum = read.clone();
    keep_merge_state(last_json.as_ref(), &mut sum);
    let sum_json = status_json(&sum);
    let sum_text = sum_json.to_string();
    let changed: bool = sqlx::query_scalar::<_, Option<bool>>(CHANGED_SQL)
        .bind(&sum_text)
        .bind(&id)
        .fetch_optional(w)
        .await?
        .flatten()
        .unwrap_or(true);
    // 큐에서 빠졌으면 감시를 끝낸다(`gone`) — 다시 넣으면 래퍼가 새 감시를 건다.
    let dequeued = left_queue(&source, &until, last_json.as_ref(), &sum);
    let end = if dequeued {
        Some("gone")
    } else {
        next_state(&until, &head, &sum)
    };
    let upd = sqlx::query(UPDATE_SQL)
        .bind(&id)
        .bind(&sum_text)
        .bind(end)
        .bind(last.as_deref())
        .execute(w)
        .await?;
    // 이 PR 을 올린 위임에도 적는다(스위치 `HARKROOM_PR_LINK`). 줄과 깨움에는 닿지 않는다. 머지 상태는 앞 값을 잇지 않은 그대로 준다.
    super::pr_link::seen(w, &repo, number, &read).await;
    if upd.rows_affected() == 0 || (!changed && end.is_none()) {
        return Ok(Done::Ok(false, "open"));
    }
    let wake = wakes(last_json.as_ref(), &sum, end);
    let subs: Vec<(String, String, String, String)> =
        sqlx::query_as(SUBS_SQL).bind(&id).fetch_all(w).await?;
    // 같은 감시에 손으로 건 구독이 같이 붙어 있으면 그쪽에는 보통 감시 줄이 간다 — 끝난 까닭은 닫힘이 아니라 큐 빠짐이다.
    let watch_line = if dequeued {
        format!(
            "{} · 머지 큐에서 빠져 감시 끝",
            line(&repo, number, &sum, None, &head)
        )
    } else {
        line(&repo, number, &sum, end, &head)
    };
    for (account, ch, thread, source) in subs {
        let queued = source == QUEUE_SOURCE;
        // 채널 판정은 글 읽기와 같다(공개 standard 채널이거나 멤버) — 멤버 행만 보면 공개 채널에서 일하는 에이전트가 빠진다.
        if !super::msg_read::channel_visible(w, &account, &ch).await?
            || (!queued && !holds_grant(w, &account, &repo, &ch, (&id, Some(&thread))).await?)
        {
            continue;
        }
        let queue_end = if queued && dequeued {
            Some(dequeued_line(&repo, number, &sum, &head))
        } else {
            (queued && end == Some("done"))
                .then(|| queue_line(&repo, number, &sum, &head))
                .flatten()
        };
        // 큐 감시가 끝났으면 넘긴 쪽도 깨운다 — 큐에 넣은 담당이 긴 예약으로 기다리는 동안 위임자가 멈춰 있지 않게.
        let leads: Vec<String> = if queue_end.is_some() {
            sqlx::query_scalar(LEADS_SQL)
                .bind(&thread)
                .bind(&account)
                .fetch_all(w)
                .await?
        } else {
            Vec::new()
        };
        // 채널 판정은 잠그기 전에 끝낸다 — 아래 트랜잭션은 다른 연결을 빌리지 않는다.
        let mut seen = Vec::with_capacity(leads.len());
        for lead in leads {
            if super::msg_read::channel_visible(w, &lead, &ch).await? {
                seen.push(lead);
            }
        }
        let leads = seen;
        // 감시를 건 사람별로 줄과 깨움을 가른다 — 한 줄에는 한 사람의 일만 실린다. 같은 사람이 여러 번 걸었어도 하나다.
        // 위임자마다 모든 줄을 모아 어느 줄에서 깨울지 먼저 정한다([`super::wake_origin::lead_lines`]).
        let (stamps, lead_plan) = {
            let mut c = w.acquire().await?;
            let stamps = super::wake_origin::watch_stamps(&mut c, &id, &account, &thread).await;
            let mut plan = Vec::with_capacity(leads.len());
            for lead in &leads {
                let mut lines = Vec::with_capacity(stamps.len());
                for s in &stamps {
                    lines.push(
                        super::wake_origin::watch_lead(&mut c, s, &account, lead, &thread).await,
                    );
                }
                plan.push(super::wake_origin::lead_lines(&lines));
            }
            (stamps, plan)
        };
        // 위임자마다 (취소라 막았나, 깨웠나).
        let mut lead_done: Vec<(bool, bool)> = lead_plan
            .iter()
            .map(|p| (!p.contains(&true), false))
            .collect();
        let body = queue_end.unwrap_or_else(|| watch_line.clone());
        for (nth, stamp) in stamps.iter().enumerate() {
            let mut meta = Map::new();
            let mut pw = json!({
                "watchId": id, "repo": repo, "number": number, "head": head, "until": until,
                "state": end.unwrap_or("open"), "status": sum_json, "source": source,
            });
            if queued && dequeued {
                pw["dequeued"] = json!(true);
                if let Some(r) = &sum.removed {
                    pw["removedReason"] = json!(r);
                }
            }
            meta.insert("prWatch".into(), pw);
            let audience = super::audience::audience_for(w, &ch).await?.to_json();
            let is_dm = channel_is_dm(w, &ch).await?;
            let input = PostBody {
                body: body.clone(),
                attachment_ids: Vec::new(),
                thread_root: Some(thread.clone()),
                also_in_channel: false,
            };
            let origin = Origin {
                ui: None,
                meta,
                system: true,
                ..Origin::default()
            };
            let out = post_in_tx(
                st, &ch, &account, true, &input, None, &audience, is_dm, &origin,
            )
            .await?;
            let Outcome::Posted { row, .. } = out else {
                continue;
            };
            let message: Value =
                serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
            // 진행만 바뀐 줄은 스레드에 남기고 끝낸다.
            if !wake {
                continue;
            }
            if let Some(mid) = message.get("id").and_then(Value::as_str) {
                // 한 트랜잭션 — inbox 줄과 깨움 행(스위치가 켜져 있을 때)이 같이 선다.
                let mut tx = w.begin().await?;
                // 구독을 읽은 뒤에 감시가 닫혔으면 깨우지 않는다.
                let armed = stamp;
                let Some(stamp) =
                    super::wake_origin::watch_still(&mut tx, &id, &account, &thread, armed).await?
                else {
                    continue;
                };
                // 깨움 행을 만지기 전에 위임과 위쪽 일을 잠근다 — 멈춤의 정리와 같은 순서다. 다시 보는 것은 뒤의 다른 문장들이다.
                let open: Vec<String> = if leads.is_empty() {
                    Vec::new()
                } else {
                    let works: Vec<&str> =
                        [armed.work(), stamp.work()].into_iter().flatten().collect();
                    super::wake_origin::hold_leads(&mut tx, &leads, &thread, &account, &works)
                        .await;
                    sqlx::query_scalar(LEADS_SQL)
                        .bind(&thread)
                        .bind(&account)
                        .fetch_all(&mut *tx)
                        .await?
                };
                // 시킨 사람 잇기 — 감시를 걸 때 구독에 적어 둔 값을 줄로 옮긴다(실패해도 깨움은 선다).
                super::principal_shadow::stamp_watch_line(&mut tx, mid, &id, &account, &thread)
                    .await;
                sqlx::query(WAKE_SQL)
                    .bind(&account)
                    .bind(mid)
                    .execute(&mut *tx)
                    .await?;
                super::wake_write::along_one(&mut tx, mid, &account, &stamp).await?;
                sqlx::query(SUPERSEDE_SQL)
                    .bind(&account)
                    .bind(mid)
                    .bind(&thread)
                    .bind(&id)
                    .bind(stamp.work())
                    .execute(&mut *tx)
                    .await?;
                let mut now_done = lead_done.clone();
                for (l, lead) in leads.iter().enumerate() {
                    // 그 사이 위임이 닫혔다.
                    if !open.contains(lead) {
                        continue;
                    }
                    let Some(lead_stamp) = lead_wake(
                        &mut tx,
                        (armed, &stamp),
                        (&account, lead, &thread),
                        lead_plan[l][nth],
                        &mut now_done[l].0,
                    )
                    .await
                    else {
                        continue;
                    };
                    sqlx::query(WAKE_SQL)
                        .bind(lead)
                        .bind(mid)
                        .execute(&mut *tx)
                        .await?;
                    super::wake_write::along_one(&mut tx, mid, lead, &lead_stamp).await?;
                    now_done[l].1 = true;
                }
                tx.commit().await?;
                lead_done = now_done;
            }
        }
        for (lead, (held, woke)) in leads.iter().zip(&lead_done) {
            if *held && !woke {
                super::measure::record(super::wake_origin::lead_held_event(lead, &thread, &id));
            }
        }
    }
    Ok(Done::Ok(changed, end.unwrap_or("open")))
}

/// 잠근 뒤에 다시 본 이 줄로 위임자를 깨울 도장 — 없으면 이 줄에서는 깨우지 않는다. `armed` 는 처음 읽은 도장, `now` 는 지금 적힌 도장(같은
/// 갈래가 다시 걸었으면 다른 일이다), `planned` 는 처음에 이 줄로 정했나. 취소라 막았으면 `held` 를 켠다.
async fn lead_wake(
    conn: &mut sqlx::PgConnection,
    (armed, now): (&super::wake_origin::Stamp, &super::wake_origin::Stamp),
    (agent, lead, thread): (&str, &str, &str),
    planned: bool,
    held: &mut bool,
) -> Option<super::wake_origin::Stamp> {
    use super::wake_origin::{LeadLine, Stamp, WakeOrigin, watch_lead};
    let line = watch_lead(conn, now, agent, lead, thread).await;
    if let LeadLine::Live(s) = line {
        return Some(s);
    }
    if !planned {
        return None;
    }
    if line == LeadLine::Canceled
        || (armed.work() != now.work()
            && watch_lead(conn, armed, agent, lead, thread).await == LeadLine::Canceled)
    {
        *held = true;
        return None;
    }
    Some(Stamp::unknown(WakeOrigin::PrWatchLead))
}

/// [`report`] 를 스위치·라우트 없이 부른다(DB 시험용) — `Ok((changed, state))` 또는 거절 코드.
pub async fn report_status(
    st: &PostState,
    agent: &str,
    watch: &str,
    status: &Status,
) -> sqlx::Result<Result<(bool, &'static str), &'static str>> {
    Ok(match report(st, agent, watch, status).await? {
        Done::Ok(changed, state) => Ok((changed, state)),
        Done::Refused(_, code) => Err(code),
    })
}

/// 위임 v2 는 언제나 켬(옛 스위치 `HARKROOM_DELEGATION_V2` 는 걷었다).
fn v2_on() -> bool {
    true
}

pub async fn status_route(
    State(st): State<Arc<PostState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let (_bytes, parsed) = match super::ask::read_bytes(&parts.headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an agent through its operator can do this",
        );
    }
    let body = parse_body(Some(parsed.as_ref().unwrap_or(&json!({}))));
    let (true, Some(body)) = (is_uuid(&id), body) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "state, headRefOid and checks are required",
        );
    };
    let res = if v2_on() {
        report(&st, &me.id, &id, &body).await
    } else {
        Ok(Done::Refused(StatusCode::CONFLICT, "disabled"))
    };
    match res {
        Err(e) => internal(e),
        Ok(Done::Refused(s, code)) => {
            json_err(s, code, &format!("pr watch status not recorded: {code}"))
        }
        Ok(Done::Ok(changed, state)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            json!({ "changed": changed, "state": state }).to_string(),
        )
            .into_response(),
    }
}

pub fn routes(
    st: PostState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PostState>>::new()
        .post("/agent/pr-watches/{id}/status", status_route)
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
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha() -> String {
        "a".repeat(40)
    }

    #[test]
    fn queue_line_says_merged_or_left_the_queue() {
        let st = |s: &str| Status {
            state: s.into(),
            head: sha(),
            ..Status::default()
        };
        assert_eq!(
            queue_line("o/r", 3, &st("MERGED"), &sha()).as_deref(),
            Some("🔀 o/r#3 머지됨 · head aaaaaaaaa (머지 큐 감시)")
        );
        assert_eq!(
            queue_line("o/r", 3, &st("CLOSED"), &sha()).as_deref(),
            Some(
                "📤 o/r#3 머지 큐에서 빠짐 — 머지되지 않고 닫혔다 · head aaaaaaaaa (머지 큐 감시)"
            )
        );
        assert_eq!(queue_line("o/r", 3, &st("OPEN"), &sha()), None);
    }

    #[test]
    fn only_lines_that_need_a_turn_wake() {
        let st = |checks: &[(&str, &str)]| Status {
            state: "OPEN".into(),
            head: sha(),
            checks: checks
                .iter()
                .map(|(n, k)| Check {
                    name: (*n).into(),
                    conclusion: (*k).into(),
                })
                .collect(),
            ..Status::default()
        };
        let queued = st(&[("a", "QUEUED"), ("b", "QUEUED")]);
        let running = st(&[("a", "IN_PROGRESS"), ("b", "QUEUED")]);
        let one_ok = st(&[("a", "SUCCESS"), ("b", "QUEUED")]);
        let one_bad = st(&[("a", "FAILURE"), ("b", "QUEUED")]);
        let all_ok = st(&[("a", "SUCCESS"), ("b", "SUCCESS")]);
        let was = |s: &Status| status_json(s);
        // 진행뿐 — 첫 보고도, 도는 중으로 바뀐 것도, 하나 더 통과한 것도, 다시 돌려 실패가 사라진 것도.
        assert!(!wakes(None, &queued, None));
        assert!(!wakes(Some(&was(&queued)), &running, None));
        assert!(!wakes(Some(&was(&running)), &one_ok, None));
        assert!(!wakes(Some(&was(&one_bad)), &running, None));
        // 이미 알린 실패가 그대로인 채 다른 체크만 움직인 것.
        let bad_moving = st(&[("a", "FAILURE"), ("b", "IN_PROGRESS")]);
        assert!(!wakes(Some(&was(&one_bad)), &bad_moving, None));
        // 새 실패 — 첫 보고에 이미 있던 것, 이름이 같은 체크의 둘째 실패도.
        assert!(wakes(None, &one_bad, None));
        assert!(wakes(Some(&was(&running)), &one_bad, None));
        let twice = st(&[("a", "FAILURE"), ("a", "CANCELLED"), ("b", "QUEUED")]);
        assert!(wakes(Some(&was(&one_bad)), &twice, None));
        // 모두 끝남은 한 번만.
        assert!(wakes(Some(&was(&one_ok)), &all_ok, None));
        assert!(!wakes(Some(&was(&all_ok)), &all_ok, None));
        // 감시 끝은 늘.
        for end in ["done", "gone"] {
            assert!(wakes(Some(&was(&queued)), &queued, Some(end)));
        }
        // PR 상태·head·큐 칸.
        let mut moved = queued.clone();
        moved.head = "b".repeat(40);
        assert!(wakes(Some(&was(&queued)), &moved, None));
        let mut closed = queued.clone();
        closed.state = "CLOSED".into();
        assert!(wakes(Some(&was(&queued)), &closed, None));
        let (mut q_in, mut q_out) = (queued.clone(), queued.clone());
        q_in.in_queue = Some(true);
        q_out.in_queue = Some(false);
        assert!(wakes(Some(&was(&q_in)), &q_out, None));
        assert!(!wakes(Some(&was(&queued)), &q_out, None));
    }

    #[test]
    fn conflict_and_required_checks_green_wake_once() {
        let at = |m: Option<&str>| Status {
            state: "OPEN".into(),
            head: sha(),
            checks: vec![Check {
                name: "optional".into(),
                conclusion: "IN_PROGRESS".into(),
            }],
            merge_state: m.map(str::to_owned),
            ..Status::default()
        };
        let was = |m: Option<&str>| status_json(&at(m));
        // 필수 체크가 다 통과했다 — 필수가 아닌 체크가 아직 돌아도 깨운다.
        for ok in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
            assert!(
                wakes(Some(&was(Some("BLOCKED"))), &at(Some(ok)), None),
                "{ok}"
            );
        }
        assert!(!wakes(
            Some(&was(Some("UNSTABLE"))),
            &at(Some("CLEAN")),
            None
        ));
        // 충돌은 처음 났을 때만.
        assert!(wakes(Some(&was(Some("BLOCKED"))), &at(Some("DIRTY")), None));
        assert!(!wakes(Some(&was(Some("DIRTY"))), &at(Some("DIRTY")), None));
        assert!(!wakes(Some(&was(None)), &at(Some("BLOCKED")), None));
        // 계산 중(칸 없음)이 끼어도 앞 값을 이어 두 번 알리지 않는다. head 가 바뀌면 잇지 않는다.
        let mut gap = at(None);
        keep_merge_state(Some(&was(Some("CLEAN"))), &mut gap);
        assert_eq!(gap.merge_state.as_deref(), Some("CLEAN"));
        let mut moved = at(None);
        moved.head = "b".repeat(40);
        keep_merge_state(Some(&was(Some("CLEAN"))), &mut moved);
        assert_eq!(moved.merge_state, None);
        // 모르는 값·계산 중은 칸이 없는 것으로 받는다.
        for v in ["UNKNOWN", "clean", ""] {
            let b = json!({ "state": "OPEN", "headRefOid": sha(), "checks": [], "mergeState": v });
            assert_eq!(parse_body(Some(&b)).unwrap().merge_state, None, "{v}");
        }
    }

    #[test]
    fn supersede_keeps_end_lines_running_turns_and_other_work() {
        for part in [
            "m.meta->'prWatch'->>'watchId' = $4",
            "m.meta->'prWatch'->>'state' = 'open'",
            "w.message_id <> $2::uuid",
            "m.thread_root_id = $3::uuid",
            "w.auth_work_id is not distinct from $5::uuid",
            "w.claimed_until <= now()",
            "l.ended_at is null",
        ] {
            assert!(SUPERSEDE_SQL.contains(part), "{part}");
        }
    }

    #[test]
    fn queue_watch_reads_no_account_grant_and_wakes_open_leads() {
        // 보고하는 쪽의 구독 줄은 큐 감시를 먼저 고른다 — 손으로 건 줄이 먼저 잡혀 grant 재확인에 걸리지 않게.
        assert!(WATCH_SQL.contains("order by (s.source = 'merge_queue') desc limit 1"));
        assert!(SUBS_SQL.contains("source"));
        // 위임자는 아직 닫히지 않은 의무(열림·결과만 온 것)의 머리이고, 살아 있는 에이전트이며, 큐에 넣은 자신이 아니다.
        assert!(LEADS_SQL.contains("di.outcome is null or di.outcome = 'reported'"));
        assert!(LEADS_SQL.contains("d.lead_account_id <> $2::uuid"));
        assert!(
            LEADS_SQL
                .contains("a.kind = 'agent' and a.disabled_at is null and a.deleted_at is null")
        );
    }

    #[test]
    fn left_queue_needs_a_queue_watch_an_open_pr_and_a_second_look() {
        let st = |state: &str, q: Option<bool>| Status {
            state: state.into(),
            head: sha(),
            in_queue: q,
            ..Status::default()
        };
        let seen_in = json!({ "state": "OPEN", "head": sha(), "checks": [], "inQueue": true });
        let seen_out = json!({ "state": "OPEN", "head": sha(), "checks": [], "inQueue": false });
        let old = json!({ "state": "OPEN", "head": sha(), "checks": [] });
        let out = st("OPEN", Some(false));
        assert!(left_queue("merge_queue", "merged", Some(&seen_in), &out));
        assert!(left_queue("merge_queue", "merged", Some(&seen_out), &out));
        // 첫 보고·큐 칸을 본 적 없는 앞 보고 — 한 번의 「큐 밖」으로는 끝내지 않는다.
        assert!(!left_queue("merge_queue", "merged", None, &out));
        assert!(!left_queue("merge_queue", "merged", Some(&old), &out));
        // 큐 안·칸 없음(옛 오퍼레이터)·닫힘·머지됨·손으로 건 감시·체크 감시는 아니다.
        for s in [
            st("OPEN", Some(true)),
            st("OPEN", None),
            st("CLOSED", Some(false)),
            st("MERGED", Some(false)),
        ] {
            assert!(
                !left_queue("merge_queue", "merged", Some(&seen_in), &s),
                "{s:?}"
            );
        }
        assert!(!left_queue("manual", "merged", Some(&seen_in), &out));
        assert!(!left_queue("merge_queue", "checks", Some(&seen_in), &out));
    }

    #[test]
    fn dequeued_line_carries_reason_and_head_move() {
        let mut s = Status {
            state: "OPEN".into(),
            head: sha(),
            in_queue: Some(false),
            ..Status::default()
        };
        assert_eq!(
            dequeued_line("o/r", 3, &s, &sha()),
            "📤 o/r#3 머지 큐에서 빠짐 — PR 은 열려 있다 · head aaaaaaaaa (머지 큐 감시)"
        );
        s.removed = clean_reason("FAILED_CHECKS");
        assert_eq!(
            dequeued_line("o/r", 3, &s, &"b".repeat(40)),
            "📤 o/r#3 머지 큐에서 빠짐 — PR 은 열려 있다 · 까닭: FAILED_CHECKS · head 가 바뀌었다 · head aaaaaaaaa (머지 큐 감시)"
        );
    }

    #[test]
    fn reason_keeps_plain_text_only() {
        assert_eq!(
            clean_reason("FAILED_CHECKS").as_deref(),
            Some("FAILED_CHECKS")
        );
        // 문장부호는 전부 지운다.
        assert_eq!(
            clean_reason("CI failure: checks (2/3)").as_deref(),
            Some("CI failure checks 23")
        );
        // 줄바꿈·제어 글자는 공백으로, 마크다운·멘션·꺾쇠는 지운다.
        assert_eq!(
            clean_reason("a\nb\t**c** <@x> [l](h) `k`").as_deref(),
            Some("a b c x lh k")
        );
        // 링크·참조 꼴은 남지 않는다.
        assert_eq!(
            clean_reason("see https://example.com/a.b?c=1 o/r#5").as_deref(),
            Some("see httpsexamplecomabc1 or5")
        );
        for raw in ["scheme://host/path", "o/r#5", "a.b:c"] {
            let got = clean_reason(raw).unwrap_or_default();
            assert!(
                !got.contains([':', '/', '.', '#']),
                "문장부호가 남았다: {got}"
            );
        }
        assert_eq!(clean_reason("  \n "), None);
        assert_eq!(clean_reason("@@@"), None);
        assert_eq!(
            clean_reason(&"x".repeat(200)).map(|s| s.len()),
            Some(REMOVED_REASON_MAX)
        );
    }

    #[test]
    fn queue_fields_are_optional_and_never_refuse_a_report() {
        let base = |extra: Value| {
            let mut v = json!({ "state": "OPEN", "headRefOid": sha(), "checks": [] });
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        let p = |v: Value| parse_body(Some(&v)).expect("보고는 받는다");
        assert_eq!(p(base(json!({}))).in_queue, None);
        assert_eq!(p(base(json!({ "inQueue": false }))).in_queue, Some(false));
        assert_eq!(p(base(json!({ "inQueue": "no" }))).in_queue, None);
        let r = p(base(
            json!({ "inQueue": false, "queueRemovedReason": "MANUAL\n@x" }),
        ));
        assert_eq!(r.removed.as_deref(), Some("MANUAL x"));
        assert_eq!(p(base(json!({ "queueRemovedReason": 3 }))).removed, None);
        // 큐 칸이 없는 보고의 저장 모양은 전과 같다(옛 오퍼레이터의 「바뀜」 판정이 흔들리지 않는다).
        let plain = status_json(&summarize(&p(base(json!({})))));
        assert_eq!(
            plain,
            json!({ "state": "OPEN", "head": sha(), "checks": [] })
        );
        let with = status_json(&summarize(&p(base(
            json!({ "inQueue": true, "queueRemovedReason": "x" }),
        ))));
        assert_eq!(
            with,
            json!({ "state": "OPEN", "head": sha(), "checks": [], "inQueue": true })
        );
    }

    #[test]
    fn body_like_zod() {
        let ok = json!({ "state": "OPEN", "headRefOid": sha(), "checks": [{ "name": "ci", "conclusion": "" }], "x": 1 });
        assert!(parse_body(Some(&ok)).is_some());
        for bad in [
            json!({ "state": "open", "headRefOid": sha(), "checks": [] }),
            json!({ "state": "OPEN", "headRefOid": "A".repeat(40), "checks": [] }),
            json!({ "state": "OPEN", "headRefOid": sha() }),
            json!({ "state": "OPEN", "headRefOid": sha(), "checks": [{ "name": "ci", "conclusion": "success" }] }),
            json!({ "state": "OPEN", "headRefOid": sha(), "checks": [{ "name": "x".repeat(201), "conclusion": "" }] }),
        ] {
            assert!(parse_body(Some(&bad)).is_none(), "{bad}");
        }
    }

    #[test]
    fn collate_like_locale_compare() {
        let mut v = vec!["b", "B", "a", "_x", "10", "9", "A", "-y", "ab"];
        v.sort_by(|a, b| collate(a, b));
        assert_eq!(v, ["_x", "-y", "10", "9", "a", "A", "ab", "b", "B"]);
        // 1차가 다르면 대소문자보다 앞선다: "a" < "B" < "c".
        let mut w = vec!["c", "B", "a"];
        w.sort_by(|a, b| collate(a, b));
        assert_eq!(w, ["a", "B", "c"]);
    }

    #[test]
    fn next_state_and_line_like_ts() {
        let c = |n: &str, k: &str| Check {
            name: n.into(),
            conclusion: k.into(),
        };
        let s = Status {
            state: "OPEN".into(),
            head: sha(),
            checks: vec![c("a", "SUCCESS"), c("b", "FAILURE")],
            ..Status::default()
        };
        assert_eq!(next_state("checks", &sha(), &s), Some("done"));
        assert_eq!(next_state("merged", &sha(), &s), None);
        assert_eq!(next_state("checks", &"b".repeat(40), &s), Some("gone"));
        let p = Status {
            checks: vec![c("a", "PENDING")],
            ..Status {
                state: "OPEN".into(),
                head: sha(),
                ..Status::default()
            }
        };
        assert_eq!(next_state("checks", &sha(), &p), None);
        assert_eq!(
            line("o/r", 3, &s, Some("done"), &sha()),
            "👀 o/r#3 OPEN · 체크 2/2 끝 · 실패 1 · 감시 끝"
        );
        assert_eq!(
            line("o/r", 3, &s, Some("gone"), &"b".repeat(40)),
            "👀 o/r#3 OPEN · 체크 2/2 끝 · 실패 1 · head 가 바뀌어 감시 끝"
        );
    }
}
