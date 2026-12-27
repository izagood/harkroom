//! S5.4 TP1 — 스레드 계획판 읽기 한 줄. TS `routes/threadPlanRoutes.ts` 의 `GET /threads/:rootId/plan` 을 옮긴다.
//!
//! - 판정 순서는 TS 와 같다: `requireAccount`(401) → rootId 가 uuid 아님(404) → 루트 글이 없거나 지웠거나 답글(404) →
//!   그 채널을 못 봄(404, `assertChannelVisible`) → 계획 없음(`{ plan: null }`). 거절은 모두 `{ "error": "not_found" }` 로 같다 —
//!   못 보는 스레드에 계획이 있는지 없는지를 가르지 않는다. admin 예외는 없다(내용 읽기 권한이다).
//! - 연결 그룹의 진행률은 **보는 사람 기준**(TS `linkedFor({ viewer })`): 자식 루트 글이 없거나 그 채널을 못 보면 `hidden` 이고
//!   `channelId`·`progress` 를 싣지 않는다. 파생 상태(`derived`)·진행률(`progress`)도 그 맵으로 센다 — 못 보는 자식이 끝났다는
//!   사실이 부모의 「시작 가능」으로 새지 않게.
//! - 자식 사실 문장은 TS 골든 `plan_progress_children`(청중 기준 `childFacts`)에 가시성 술어(`channel_visible_c_p1uuid`)를
//!   보는 사람 자리로 얹은 것이다. 판정은 `msg_list.rs` 의 [`derive_plan`]·[`plan_progress`](shared `planGraph.ts` 이식).
//! - **읽기만 한다.** 읽기 풀만 쓰고 새 GRANT 가 없다. 필요한 SELECT 는 [`THREAD_PLAN_READ_PRIVILEGES`] — 없으면 `main.rs` 가
//!   이 줄을 붙이지 않아 TS 에 남는다.
//! - 미처분 단계(「손볼 곳」): 처분 스위치가 `turn`·`on` 일 때만 처분 훑기가 적어 둔 스냅숏(`thread_plan.dispose`)을 따로 읽어,
//!   미처분 단계가 있으면 `undisposed: { <단계 id>: { shape, since, wokenAt, reviewAt?, signals } }` 를 덧붙인다
//!   (`plan_dispose_snapshot::view_json`). 스위치가 낮거나 미처분이 없으면 그 읽기도 키도 없다(답이 전과 같다). 문서에서 그 단계가
//!   끝났거나 판정 때와 상태가 다르면 싣지 않는다. 옛 `stalled` 키는 더 싣지 않는다.
//! - 계획 쓰기(`POST …/plan/start`·`PUT …/plan/manager`·`DELETE …/plan/auto`)와 MCP `thread.plan` 쓰기·`thread.plan.item` 은 TS 에 남긴다.
//!   MCP `thread.plan` 읽기(`plan` 인자 없음)는 [`plan_view_json`] 을 같이 쓴다(`core/mcp/plan_read.rs`).
use super::msg_list::{DerivedNode, Linked, Progress, derive_plan, linked_roots, plan_progress};
use super::msg_read::channel_visible;
use super::operator_hub::OperatorHub;
use super::plan_dispose_snapshot::{self as snapshot, Snapshot};
use super::plan_seats::{self, Dag};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// 읽기 풀에 있어야 하는 권한. `channel_member` 는 가시성 술어(`channelVisibleSql`)가 읽는다.
pub const THREAD_PLAN_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("message", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("thread_plan", "SELECT"),
];

/// TS `threadRootChannel` — 지운 글은 없는 것.
pub(crate) const ROOT_SQL: &str = "select channel_id::text, thread_root_id is null from message where id = $1::uuid and deleted_at is null";

/// TS `getThreadPlan`(`THREAD_PLAN_COLUMNS`) — 시각은 `toISOString` 꼴.
const PLAN_SQL: &str = concat!(
    "select root_id::text, channel_id::text, doc::text, rev::int8, ",
    crate::iso!("updated_at"),
    ", updated_by::text, flag_reason, auto_until, auto_source::text, auto_by::text, ",
    crate::iso!("auto_at"),
    " from thread_plan where root_id = $1::uuid"
);

/// 스냅숏 칸과 DB 의 지금(epoch 초).
const DISPOSE_SQL: &str = "select dispose::text, extract(epoch from now())::int8 from thread_plan where root_id = $1::uuid";

/// 읽기 답이 미처분 단계를 싣나 — 처분 스위치가 `turn`·`on` 일 때만.
pub(crate) fn dispose_view_on() -> bool {
    use crate::loops::plan_dispose::{Mode, mode};
    mode(crate::env_once::get(&crate::env_once::PLAN_DISPOSE)) >= Mode::Turn
}

/// TS `childFacts(db, roots, viewerId)` — `$1` 자식 루트들, `$2` 보는 사람.
fn children_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        let visible = frag("channel_visible_c_p1uuid").replace("$1::uuid", "$2::uuid");
        format!(
            "select f.id::text, f.channel_id::text, f.doc::text, ({visible}) as viewer_visible \
             from ({}) f join channel c on c.id = f.channel_id",
            super::msg_list::digest_frag(&frag("plan_progress_children"), " p.doc,")
        )
    })
}

/// TS GET 의 거절 — 몸통은 `{ "error": "not_found" }`(코드 객체가 아니라 문자열이다).
fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        r#"{"error":"not_found"}"#,
    )
        .into_response()
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn opt_q(s: &Option<String>) -> String {
    s.as_deref().map_or_else(|| "null".into(), q)
}

/// JS 참값인 문자열(빈 문자열·null 은 거짓).
fn truthy(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|s| !s.is_empty())
}

fn progress_json(p: &Progress) -> String {
    format!(
        r#"{{"done":{},"total":{},"active":{},"blocked":{},"waiting":{}}}"#,
        p.done, p.total, p.active, p.blocked, p.waiting
    )
}

/// 계획 한 장의 진행률 — 옛 다섯 칸 뒤에 자리 대기 수(`queued`)가 붙는다. 연결 그룹의 자식 진행률([`progress_json`])에는 없다.
fn progress_queued_json(p: &Progress, queued: usize) -> String {
    format!(
        r#"{{"done":{},"total":{},"active":{},"blocked":{},"waiting":{},"queued":{queued}}}"#,
        p.done, p.total, p.active, p.blocked, p.waiting
    )
}

/// 자식 루트 하나의 사실. 행이 없으면(없거나 지웠거나 답글) 맵에 없다 = 없는 자식.
struct Child {
    channel_id: String,
    viewer_visible: bool,
    progress: Option<Progress>,
}

/// TS `linkedFor(doc, { viewer })` 의 맵과 `linked` 보기. 맵은 순수 판정이다(DB 결과를 받아 만든다).
fn linked_view(doc: &Value, facts: &HashMap<String, Child>) -> (HashMap<String, Linked>, String) {
    let mut map = HashMap::new();
    for id in linked_roots(doc) {
        let l = match facts.get(&id) {
            Some(c) if c.viewer_visible => Linked::Shown(c.progress.unwrap_or_default()),
            _ => Linked::Hidden,
        };
        map.insert(id, l);
    }
    let mut views: Vec<String> = Vec::new();
    for g in doc["groups"].as_array().into_iter().flatten() {
        let Some(root) = g["linkedRootId"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let group = q(g["id"].as_str().unwrap_or(""));
        views.push(match (map.get(root), facts.get(root)) {
            (Some(Linked::Shown(p)), Some(c)) => format!(
                r#"{{"groupId":{group},"rootId":{},"hidden":false,"channelId":{},"progress":{}}}"#,
                q(root),
                q(&c.channel_id),
                progress_json(p)
            ),
            _ => format!(
                r#"{{"groupId":{group},"rootId":{},"hidden":true,"channelId":null,"progress":null}}"#,
                q(root)
            ),
        });
    }
    (map, format!("[{}]", views.join(",")))
}

/// 파생 상태 보기. 옛 세 칸(`derived`·`waitingOn`·`startedEarly`)은 그대로이고, 단계 노드에는 DAG 칸
/// (`waits`·`startable`·`blocks`·`critical`, [`plan_seats`])이 뒤에 붙는다 — 그룹 노드에는 붙지 않는다.
fn derived_json(derived: &[(String, DerivedNode)], dag: &Dag) -> String {
    let parts: Vec<String> = derived
        .iter()
        .map(|(id, n)| {
            let waiting: Vec<String> = n.waiting_on.iter().map(|w| q(w)).collect();
            format!(
                r#"{}:{{"derived":{},"waitingOn":[{}],"startedEarly":{}{}}}"#,
                q(id),
                q(&n.derived),
                waiting.join(","),
                n.started_early,
                dag.steps
                    .get(id)
                    .map(plan_seats::StepDag::fields_json)
                    .unwrap_or_default()
            )
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// 담당 가운데 사람인 계정 — 사람은 담당 자리를 세지 않는다. 읽지 못하면(그 표 권한이 없는 풀 등) 빈 집합이다 —
/// 계획 답은 그대로 내고, 사람 담당 단계가 자리 대기로 보일 수 있을 뿐이다. 트랜잭션 안에서는 부르지 않는다.
const HUMANS_SQL: &str =
    "select id::text from account where id = any($1::uuid[]) and kind = 'human'";

async fn human_assignees(pool: &PgPool, doc: &Value) -> HashSet<String> {
    let mut ids: Vec<String> = Vec::new();
    for s in doc["steps"].as_array().into_iter().flatten() {
        if let Some(a) = s["assigneeId"].as_str()
            && s["state"].as_str() != Some("done")
            && crate::lists::is_zod_uuid(a)
            && !ids.iter().any(|x| x == a)
        {
            ids.push(a.to_string());
        }
    }
    if ids.is_empty() {
        return HashSet::new();
    }
    sqlx::query_scalar::<_, String>(HUMANS_SQL)
        .bind(&ids)
        .fetch_all(pool)
        .await
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

/// 사람이 아닌 미완 담당마다 오퍼레이터가 알린 기본 용량(소문자 계정 id → 값). 맡은 오퍼레이터가 붙어 있지 않거나 박동이 없는
/// 담당은 넣지 않는다 — 그 담당은 기본 1(`source: "default"`)로 보인다. 허브는 메모리라 서버가 막 다시 뜬 직후에도 그렇다.
fn dynamic_capacities(
    hub: Option<&OperatorHub>,
    doc: &Value,
    humans: &HashSet<String>,
) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Some(hub) = hub else { return out };
    let cap_for = super::turn_cap::cap_for;
    for s in doc["steps"].as_array().into_iter().flatten() {
        if let Some(a) = s["assigneeId"].as_str()
            && s["state"].as_str() != Some("done")
            && !humans.contains(a)
        {
            let key = a.to_ascii_lowercase();
            if !out.contains_key(&key)
                && let Some(max) = hub.turns_max_of(&key)
            {
                let cap = cap_for(&key);
                out.insert(key, plan_seats::dynamic_capacity(max, cap));
            }
        }
    }
    out
}

type PlanRow = (
    String,         // root_id
    String,         // channel_id
    String,         // doc
    i64,            // rev
    String,         // updated_at
    Option<String>, // updated_by
    Option<String>, // flag_reason
    Option<String>, // auto_until
    Option<String>, // auto_source
    Option<String>, // auto_by
    Option<String>, // auto_at
);

/// `GET /threads/{rootId}/plan`.
pub async fn get_thread_plan(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(root_id): Path<String>,
) -> Response {
    if !crate::lists::is_zod_uuid(&root_id) {
        return not_found();
    }
    let pool = read.as_ref();
    let channel = match sqlx::query_as::<_, (String, bool)>(ROOT_SQL)
        .bind(&root_id)
        .fetch_optional(pool)
        .await
    {
        Ok(Some((c, true))) => c,
        Ok(_) => return not_found(),
        Err(e) => return internal(e),
    };
    match channel_visible(pool, &me.id, &channel).await {
        Ok(true) => {}
        Ok(false) => return not_found(),
        Err(e) => return internal(e),
    }
    match plan_view_json(pool, &me.id, &root_id).await {
        Ok(body) => json_ok(body),
        Err(e) => internal(e),
    }
}

/// EC11 — `GET /threads/{rootId}/decisions`: 결정 장부를 앱(사람·에이전트 누구든 스레드를 보는 계정)이 읽는다.
/// 거절은 계획판 읽기와 같다(uuid 아님·루트 아님·채널을 못 봄 → 404). 답은 MCP `thread.decision` 읽기와 같은
/// `{ decisions, omitted }` — 근거 채널을 못 보면 글자·이름표를 빼고, 비밀 꼴은 가려서 싣는다(`thread_decision::render`).
pub async fn get_thread_decisions(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(root_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !crate::lists::is_zod_uuid(&root_id) {
        return not_found();
    }
    let pool = read.as_ref();
    let channel = match sqlx::query_as::<_, (String, bool)>(ROOT_SQL)
        .bind(&root_id)
        .fetch_optional(pool)
        .await
    {
        Ok(Some((c, true))) => c,
        Ok(_) => return not_found(),
        Err(e) => return internal(e),
    };
    match channel_visible(pool, &me.id, &channel).await {
        Ok(true) => {}
        Ok(false) => return not_found(),
        Err(e) => return internal(e),
    }
    // 질의 `includeSuperseded=1` 이면 뒤집힌 줄·끝난 단계 줄도 싣는다.
    let include = url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .any(|(k, v)| k == "includeSuperseded" && include_superseded(Some(&v)));
    let side = super::turn_principal::Side::Off;
    match super::mcp::thread_decision::read_for(pool, &me.id, &root_id, include, &side).await {
        Some(v) => json_ok(v.to_string()),
        None => internal(sqlx::Error::Protocol("thread_decision read failed".into())),
    }
}

/// `includeSuperseded` 는 `1`·`true` 만 참이다(`0`·`false` 를 참으로 읽지 않는다).
fn include_superseded(v: Option<&str>) -> bool {
    matches!(v, Some("1") | Some("true"))
}

/// 연결 그룹 자식들의 사실(보는 사람 기준) — TS `childFacts(db, roots, viewer)`.
async fn child_facts(
    pool: &PgPool,
    viewer: &str,
    doc: &Value,
) -> Result<HashMap<String, Child>, sqlx::Error> {
    let roots = linked_roots(doc);
    let mut facts: HashMap<String, Child> = HashMap::new();
    if !roots.is_empty() {
        let rows: Vec<(String, String, Option<String>, bool)> = sqlx::query_as(children_sql())
            .bind(&roots)
            .bind(viewer)
            .fetch_all(pool)
            .await?;
        let none = HashMap::new();
        for (id, channel_id, child_doc, viewer_visible) in rows {
            // 재귀하지 않는다(K5): 자식의 연결 그룹은 맵 없이 센다.
            let progress = child_doc
                .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                .filter(|d| !d.is_null())
                .map(|d| plan_progress(&d, &none));
            facts.insert(
                id,
                Child {
                    channel_id,
                    viewer_visible,
                    progress,
                },
            );
        }
    }
    Ok(facts)
}

/// TS `linkedFor(pool, doc, { viewer }).map` — 파생 상태를 보는 사람 기준으로 셀 맵(`POST …/plan/start` 미리보기가 쓴다).
pub(crate) async fn linked_map(
    pool: &PgPool,
    viewer: &str,
    doc: &Value,
) -> Result<HashMap<String, Linked>, sqlx::Error> {
    let facts = child_facts(pool, viewer, doc).await?;
    Ok(linked_view(doc, &facts).0)
}

/// V7 — 그 스레드의 단계 표시(`holds`) JSON. 실을 것이 없거나 읽기가 실패하면 `None`(실패는 한 줄 남긴다). `on` 은 그 에이전트의 표시를 싣는가와
/// 시험 값인가다(운영은 [`super::plan_hold_marks::on_for`] — 스위치와 떼어 시험한다).
pub async fn hold_marks(
    pool: &PgPool,
    root_id: &str,
    doc: &Value,
    on: fn(Option<&str>) -> (bool, bool),
) -> Option<String> {
    use super::plan_hold_marks as marks;
    let stalls: Vec<marks::StallRow> = sqlx::query_as(marks::STALLS_SQL)
        .bind(root_id)
        .fetch_all(pool)
        .await
        .inspect_err(|e| eprintln!("[plan.holds] stalls read failed root={root_id}: {e}"))
        .ok()?;
    let quota: Vec<marks::QuotaRow> = sqlx::query_as(marks::QUOTA_SQL)
        .bind(root_id)
        .fetch_all(pool)
        .await
        .inspect_err(|e| eprintln!("[plan.holds] quota read failed root={root_id}: {e}"))
        .ok()?;
    let delegates: Vec<marks::DelegateRow> = if quota.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(marks::STEP_DELEGATES_SQL)
            .bind(root_id)
            .fetch_all(pool)
            .await
            .inspect_err(|e| eprintln!("[plan.holds] delegates read failed root={root_id}: {e}"))
            .ok()?
    };
    let (stalls, quota) = marks::keep_on(stalls, quota, on);
    for e in marks::read_events(root_id, &stalls, &quota, on) {
        let key = format!(
            "{}:{root_id}:{}:{}",
            marks::KIND_PLAN_HOLD_READ,
            e.account_id.as_deref().unwrap_or(""),
            e.detail
                .as_ref()
                .and_then(|d| d["outcome"].as_str())
                .unwrap_or(""),
        );
        if super::measure::due(key, marks::READ_NOTE_EVERY) {
            super::measure::record(e);
        }
    }
    marks::view_json(doc, &stalls, &quota, &delegates)
}

/// 루트·가시성 판정을 **지난 뒤**의 답 몸통 `{"plan":view|null}` — REST GET 과 MCP `thread.plan` 읽기(S5.4 A4a)가 같이 쓴다.
/// TS `getThreadPlan` → `threadPlanView(pool, row, viewer)`. DB 오류는 그대로 돌려준다(REST 는 500, MCP 는 TS 로 넘긴다).
pub async fn plan_view_json(
    pool: &PgPool,
    viewer: &str,
    root_id: &str,
) -> Result<String, sqlx::Error> {
    plan_view_json_with(pool, viewer, root_id, dispose_view_on()).await
}

/// [`plan_view_json`] 에서 처분 스위치만 뗀 것 — 오퍼레이터 허브는 프로세스의 것을 쓴다.
pub async fn plan_view_json_with(
    pool: &PgPool,
    viewer: &str,
    root_id: &str,
    with_undisposed: bool,
) -> Result<String, sqlx::Error> {
    let hub = super::operator_hub::process_hub();
    plan_view_json_hub(pool, viewer, root_id, with_undisposed, hub.as_ref()).await
}

/// [`plan_view_json`] — 연결 그룹의 진행률은 `viewer` 와 `askers` 가 모두 보는 스레드만 싣는다.
pub async fn plan_view_json_for(
    pool: &PgPool,
    viewer: &str,
    askers: &[String],
    root_id: &str,
) -> Result<String, sqlx::Error> {
    let hub = super::operator_hub::process_hub();
    view_json(
        pool,
        viewer,
        askers,
        root_id,
        dispose_view_on(),
        hub.as_ref(),
    )
    .await
}

/// [`plan_view_json`] 의 몸통 — `with_undisposed` 면 미처분 단계도 읽어 싣고, `hub` 가 있으면 담당 용량의 기본값을 거기서 읽는다
/// (스위치·프로세스 허브와 떼어 시험한다).
pub async fn plan_view_json_hub(
    pool: &PgPool,
    viewer: &str,
    root_id: &str,
    with_undisposed: bool,
    hub: Option<&OperatorHub>,
) -> Result<String, sqlx::Error> {
    view_json(pool, viewer, &[], root_id, with_undisposed, hub).await
}

async fn view_json(
    pool: &PgPool,
    viewer: &str,
    askers: &[String],
    root_id: &str,
    with_undisposed: bool,
    hub: Option<&OperatorHub>,
) -> Result<String, sqlx::Error> {
    let row: PlanRow = match sqlx::query_as(PLAN_SQL)
        .bind(root_id)
        .fetch_optional(pool)
        .await?
    {
        Some(r) => r,
        None => return Ok(r#"{"plan":null}"#.into()),
    };
    let (
        root,
        chan,
        doc_text,
        rev,
        updated_at,
        updated_by,
        flag,
        auto_until,
        auto_src,
        auto_by,
        auto_at,
    ) = row;
    let doc: Value = serde_json::from_str(&doc_text).unwrap_or(Value::Null);
    let mut facts = child_facts(pool, viewer, &doc).await?;
    for f in facts.values_mut() {
        f.viewer_visible =
            f.viewer_visible && super::principal_read::all_see(pool, askers, &f.channel_id).await?;
    }
    let (map, linked) = linked_view(&doc, &facts);
    let flagged = if truthy(&flag) {
        format!(r#"{{"reason":{}}}"#, opt_q(&flag))
    } else {
        "null".into()
    };
    let auto = match (&auto_until, &auto_at) {
        (Some(u), Some(at)) if !u.is_empty() => format!(
            r#"{{"until":{},"sourceMessageId":{},"by":{},"at":{}}}"#,
            q(u),
            opt_q(&auto_src),
            opt_q(&auto_by),
            q(at)
        ),
        _ => "null".into(),
    };
    // 미처분 단계 — 이 읽기가 실패해도(그 칸 권한이 없는 풀 등) 계획 답은 그대로 낸다. 표시가 빠질 뿐이다.
    let undisposed = if with_undisposed {
        sqlx::query_as::<_, (String, i64)>(DISPOSE_SQL)
            .bind(root_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|(raw, now)| {
                let v: Value = serde_json::from_str(&raw).ok()?;
                snapshot::view_json(&doc, &Snapshot::parse(&v), now)
            })
            .map(|j| format!(r#","undisposed":{j}"#))
            .unwrap_or_default()
    } else {
        String::new()
    };
    // V7 — 단계의 「멈춤?」·「한도 대기」 표시. 스위치가 닿는 담당이 없으면 읽지 않는다. 읽기가 실패해도 계획 답은 그대로 낸다.
    let holds = if super::plan_hold_marks::worth_reading(&doc, super::plan_hold_marks::on_for) {
        hold_marks(pool, root_id, &doc, super::plan_hold_marks::on_for)
            .await
            .map(|j| format!(r#","holds":{j}"#))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let derived = derive_plan(&doc, &map);
    let humans = human_assignees(pool, &doc).await;
    let dag = plan_seats::derive_dag(
        &doc,
        &derived,
        &humans,
        &dynamic_capacities(hub, &doc, &humans),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64),
    );
    // 옛 키는 그 자리 그대로, 새 키(`seats`·`criticalPath`, 진행률의 `queued`)는 뒤에 붙는다.
    Ok(format!(
        r#"{{"plan":{{"rootId":{},"channelId":{},"doc":{doc_text},"rev":{rev},"updatedAt":{},"updatedBy":{},"flagged":{flagged},"derived":{},"progress":{},"linked":{linked},"auto":{auto}{undisposed},"seats":{},"criticalPath":{}{holds}}}}}"#,
        q(&root),
        q(&chan),
        q(&updated_at),
        opt_q(&updated_by),
        derived_json(&derived, &dag),
        progress_queued_json(&plan_progress(&doc, &map), dag.queued),
        dag.seats_json(),
        dag.critical_path_json(),
    ))
}

pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/threads/{rootId}/plan", get_thread_plan)
        .get("/threads/{rootId}/decisions", get_thread_decisions)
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

    #[test]
    fn include_superseded_only_explicit_true() {
        assert!(include_superseded(Some("1")));
        assert!(include_superseded(Some("true")));
        assert!(!include_superseded(Some("0")));
        assert!(!include_superseded(Some("false")));
        assert!(!include_superseded(Some("")));
        assert!(!include_superseded(None));
    }

    #[test]
    fn children_sql_binds_viewer() {
        let s = children_sql();
        assert!(s.contains("cm_vis.account_id = $2::uuid"), "{s}");
        assert!(!s.contains("$1::uuid)"), "{s}");
        assert!(s.contains("any($1::uuid[])"), "{s}");
    }

    fn doc() -> Value {
        json!({"goal": "g", "groups": [
            {"id": "g1", "title": "seen", "linkedRootId": "c1", "dependsOn": []},
            {"id": "g2", "title": "hidden", "linkedRootId": "c2", "dependsOn": []},
            {"id": "g3", "title": "gone", "linkedRootId": "c3", "dependsOn": []}
        ], "steps": [
            {"id": "s1", "groupId": null, "title": "a", "state": "pending", "links": [], "dependsOn": ["g2"]},
            {"id": "s2", "groupId": null, "title": "b", "state": "active", "links": [], "dependsOn": ["g1", "g1"]}
        ]})
    }

    fn done() -> Progress {
        Progress {
            done: 1,
            total: 1,
            ..Default::default()
        }
    }

    #[test]
    fn invisible_child_is_hidden_and_does_not_count() {
        let mut facts = HashMap::new();
        for (id, visible) in [("c1", true), ("c2", false)] {
            facts.insert(
                id.to_string(),
                Child {
                    channel_id: format!("ch-{id}"),
                    viewer_visible: visible,
                    progress: Some(done()),
                },
            );
        }
        let (map, linked) = linked_view(&doc(), &facts);
        assert_eq!(map["c1"], Linked::Shown(done()));
        assert_eq!(map["c2"], Linked::Hidden);
        assert_eq!(map["c3"], Linked::Hidden);
        let v: Value = serde_json::from_str(&linked).unwrap();
        assert_eq!(
            v,
            json!([
                {"groupId": "g1", "rootId": "c1", "hidden": false, "channelId": "ch-c1", "progress": {"done": 1, "total": 1, "active": 0, "blocked": 0, "waiting": 0}},
                {"groupId": "g2", "rootId": "c2", "hidden": true, "channelId": null, "progress": null},
                {"groupId": "g3", "rootId": "c3", "hidden": true, "channelId": null, "progress": null}
            ])
        );
        assert!(!linked.contains("ch-c2"));
        // 못 보는 g2 가 끝났어도 s1 은 그것을 기다린다.
        // 옛 세 칸은 그대로이고, 단계 노드에만 DAG 칸이 뒤에 붙는다.
        let derived = derive_plan(&doc(), &map);
        let dag = plan_seats::derive_dag(&doc(), &derived, &HashSet::new(), &HashMap::new(), 0);
        let d: Value = serde_json::from_str(&derived_json(&derived, &dag)).unwrap();
        assert_eq!(
            d,
            json!({
                "g1": {"derived": "done", "waitingOn": [], "startedEarly": false},
                "g2": {"derived": "hidden", "waitingOn": [], "startedEarly": false},
                "g3": {"derived": "hidden", "waitingOn": [], "startedEarly": false},
                "s1": {"derived": "waiting", "waitingOn": ["g2"], "startedEarly": false,
                       "waits": [{"kind": "dep", "id": "g2"}], "startable": false, "blocks": 0, "critical": false},
                "s2": {"derived": "active", "waitingOn": [], "startedEarly": false,
                       "waits": [], "startable": false, "blocks": 0, "critical": false}
            })
        );
        let keys: Vec<String> = derive_plan(&doc(), &map)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, ["g1", "g2", "g3", "s1", "s2"]);
    }

    #[test]
    fn started_early_and_js_key_order() {
        let doc = json!({"goal": "", "groups": [{"id": "g1", "title": "", "dependsOn": []}], "steps": [
            {"id": "s1", "groupId": "g1", "title": "", "state": "pending", "links": [], "dependsOn": []},
            {"id": "10", "groupId": null, "title": "", "state": "done", "links": [], "dependsOn": ["s1"]},
            {"id": "2", "groupId": null, "title": "", "state": "blocked", "links": [], "dependsOn": []}
        ]});
        let d = derive_plan(&doc, &HashMap::new());
        let keys: Vec<&str> = d.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["2", "10", "g1", "s1"]);
        let ten = &d[1].1;
        assert_eq!(ten.waiting_on, ["s1"]);
        assert!(ten.started_early);
        assert_eq!(d[2].1.derived, "ready");
    }
}
