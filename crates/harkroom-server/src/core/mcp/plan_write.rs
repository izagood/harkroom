//! S5.4 A4b2 — MCP `thread.plan` **쓰기**(`plan` 객체·null)와 `thread.plan.item`(자동 진행 `auto` 칸 없는 것)을 Rust 가 답한다.
//! TS `services/threadPlan.ts` 의 `writeThreadPlan`·`setThreadPlan` 과 `mcpPlugin.ts` 의 두 핸들러·`planWritten` 을 옮긴다.
//!
//! - 입력 꼴은 [`super::plan_input`](zod 이식)이 본다. 애매하면 `None` → TS.
//! - 판정 순서는 TS 와 같다: `agents_only` → 루트(`not_found`·`not_root`) → 가시성(`forbidden`) → 잠금(`for update`) →
//!   새 판 만들기(guard 비교 / [`apply_plan_item`]) → 번호표(`plan_seq`) → 관리자(기본값·`invalid_manager`) → [`validate_plan`] →
//!   **새로 건** 단계 담당이 에이전트인지(`assignee_not_agent`, N9d) → 연결 꼴(`invalid_linked_root`·`self_link`) → **새로 더한** 연결만 존재·가시성(`linked_thread_unavailable`) →
//!   쓰기 검사([`plan_texts`] → `scan_write`, 걸려도 저장하고 `flag_reason`) → 저장 → `thread_plan_link` 다시 쓰기 → 이벤트.
//!   새 판은 **반드시** `validate_plan` 과 쓰기 검사를 지난 뒤에만 저장한다(security, A4b1 조건).
//! - 관리자가 바뀌는데 자동 진행이 켜져 있으면 같은 tx 에서 끄고 커밋 뒤 끄기 알림(`noticePlanAutoOff`)을 올린다. 알림 글 경로
//!   (`McpWrites::plan_auto_off`, TP3 끄기 칸 권한)가 없을 때만 되감고 TS 로 넘긴다.
//! - `thread.plan.changed` 이벤트는 같은 트랜잭션에서 outbox 에 넣는다(커밋돼야 나간다). progress 는 **청중 맵**(public standard 이거나
//!   같은 채널인 자식만 연다), 도구 답의 progress·nowReady·nowWaiting 은 **부른 계정 맵**이다(TS R2).
//! - 트랜잭션 앞의 DB 오류는 `None`(TS 가 다시 돈다). 트랜잭션을 연 뒤의 오류는 `internal`(security W1).
//! - 백그라운드 회차의 읽기 전용 관문(`bg_plan_read_only`)은 TS `/mcp/admit` 이 이미 봤다([`super::route::serve`]).
use super::plan_input::{PlanSet, parse_item, parse_plan_set};
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::msg_list::{Linked, Progress, derive_plan, linked_roots, plan_progress};
use crate::core::plan_graph::{
    ItemPatch, PlanError, apply_plan_item, diff_derived, plan_seq, plan_texts, validate_plan,
};
use crate::core::plan_seats;
use crate::core::turn_principal::{self, Side};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::OnceLock;

/// 쓰기 풀에 있어야 하는 권한(표, 권한) — 읽기는 `pg_read_all_data`. 없으면 `main.rs` 가 쓰기를 TS 에 둔다.
/// homelab 의 앞단 쓰기 역할 GRANT 와 같아야 한다.
pub const PLAN_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan", "INSERT"),
    ("thread_plan", "UPDATE"),
    ("thread_plan", "DELETE"),
    ("thread_plan_link", "INSERT"),
    ("thread_plan_link", "DELETE"),
    ("event_outbox", "INSERT"),
];
/// 단계 고침 기록(N1, 마이그레이션 258 `thread_plan_step_edit`)에 드는 권한 — **따로 본다**. 없으면 계획 쓰기는 그대로 되고 기록만
/// 남기지 않는다(`main.rs` 가 [`set_step_edits`] 로 켠다). 계획 쓰기를 이 권한에 묶으면 GRANT 가 늦을 때 쓰기 전체가 TS 로 물러난다.
pub const PLAN_STEP_EDIT_PRIVILEGES: &[(&str, &str)] = &[("thread_plan_step_edit", "INSERT")];
static STEP_EDITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 단계 고침 기록을 켠다 — 쓰기 풀에 [`PLAN_STEP_EDIT_PRIVILEGES`] 가 있을 때만 부른다.
pub fn set_step_edits(on: bool) {
    STEP_EDITS.store(on, std::sync::atomic::Ordering::Relaxed);
}
fn step_edits_on() -> bool {
    STEP_EDITS.load(std::sync::atomic::Ordering::Relaxed)
}
/// 이 쓰기가 고친 단계 한 줄씩 — `$1` 루트, `$2` 단계 id 들, `$3` 고친 계정, `$4` 그 턴의 원인 글, `$5` 새 판 번호.
pub const STEP_EDIT_SQL: &str = "insert into thread_plan_step_edit (root_id, step_id, account_id, cause_message_id, rev) \
     select $1::uuid, s, $3::uuid, $4::uuid, $5 from unnest($2::text[]) s";

/// 앞 판과 견줘 내용이 달라졌거나 새로 생긴 단계의 id(지운 단계는 없다). 앞 판이 없으면 새 판의 단계 전부.
pub(crate) fn edited_steps(before: Option<&Value>, doc: &Value) -> Vec<String> {
    let steps = |d: &Value| d["steps"].as_array().cloned().unwrap_or_default();
    let old = before.map(steps).unwrap_or_default();
    steps(doc)
        .iter()
        .filter_map(|st| {
            let id = st["id"].as_str()?;
            let same = old.iter().any(|o| o["id"].as_str() == Some(id) && o == st);
            (!same).then(|| id.to_owned())
        })
        .collect()
}

/// 시퀀스 권한 — `event_outbox.id` 는 bigserial.
pub const PLAN_WRITE_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// TS `PLAN_ERROR_MESSAGES` — 쓰기 갈래에서 나올 수 있는 코드 전부.
const MESSAGES: &[(&str, &str)] = &[
    ("not_found", "그런 글이 없다"),
    (
        "not_root",
        "스레드 루트 글의 id 를 줘라(대화 프롬프트 맨 위의 threadRootId)",
    ),
    ("forbidden", "not a member of this channel"),
    (
        "guard_required",
        "계획이 이미 있다 — thread.plan 으로 읽고 그 updatedAt 을 ifUpdatedAt 으로 줘라(다른 에이전트가 세운 단계가 날아가지 않게). 단계 하나만 고칠 거면 thread.plan.item 을 써라",
    ),
    (
        "conflict",
        "그 사이 다른 턴이 계획을 고쳤다 — 다시 읽고 합쳐서 그 updatedAt 으로 써라",
    ),
    (
        "rev_conflict",
        "그 사이 계획이 바뀌었다(ifRev 불일치) — 다시 읽고 고쳐라",
    ),
    (
        "rev_required",
        "인계 칸(handoff)을 쓰거나 지울 때는 ifRev 가 필수다 — 같이 온 rev·handoff 가 지금 값이다. 남이 쓴 인계면 합쳐서 그 rev 로 다시 써라",
    ),
    (
        "no_plan",
        "아직 계획이 없다 — thread.plan 으로 먼저 세워라(ifUpdatedAt: null)",
    ),
    (
        "invalid_manager",
        "managerId 는 이 채널을 볼 수 있는 에이전트 계정이어야 한다",
    ),
    (
        "assignee_not_agent",
        "단계의 assigneeId 는 에이전트 계정만 된다 — 사람 확인이 필요하면 「<사람>에게 확인 받기」 단계를 에이전트 담당으로 두고, 그 에이전트가 message.ask(planStepId) 카드를 세워 단계에 잇는다",
    ),
    (
        "manager_required",
        "type: 'plan' 에는 managerId(null 이면 비운다)나 capacity 를 준다",
    ),
    ("unknown_item", "그런 단계·그룹이 없다"),
    (
        "field_not_for_type",
        "그 종류에 없는 칸이다(state·groupId·links·blockedReason·hold·reviewAt·handoff 는 단계만, linkedRootId 는 그룹만, capacity 는 type: 'plan' 만)",
    ),
    ("title_required", "새 단계·그룹에는 title 이 필요하다"),
    (
        "linked_thread_unavailable",
        "연결할 스레드가 없거나 볼 수 없다(답글 id 도 이것이다)",
    ),
    ("self_link", "자기 스레드는 연결할 수 없다"),
    ("invalid_linked_root", "linkedRootId 가 uuid 꼴이 아니다"),
    (
        "dependency_cycle",
        "의존이 고리를 이룬다 — path 를 보고 하나를 끊어라",
    ),
    ("unknown_ref", "없는 단계·그룹을 가리켰다"),
    ("self_ref", "자기 자신을 의존으로 걸었다"),
    (
        "linked_group_has_steps",
        "다른 스레드에 연결한 그룹은 자기 단계를 가질 수 없다(그 스레드의 계획이 정본이다)",
    ),
    ("limit_exceeded", "상한을 넘었다"),
    ("duplicate_id", "같은 id 가 둘이다"),
    (
        "group_already_linked",
        "그 그룹은 이미 다른 스레드에 이어져 있다 — 바꾸려면 thread.plan.item 으로 linkedRootId 를 고쳐라",
    ),
    (
        "invalid_id",
        "id 꼴이 틀렸다(그룹 g1~g9999, 단계 s1~s9999). 번호가 9999 에 닿아 더 더할 수 없으면 thread.plan 으로 읽은 뒤 지우고(plan: null) 새 번호로 다시 세우면 풀린다",
    ),
    (
        "other_asker",
        "이 턴을 시킨 사람의 일이 아닌 곳에서 쓴 인계 칸이라 바꾸거나 지울 수 없다",
    ),
];

const AGENTS_ONLY: &str = "계획판 쓰기 도구는 에이전트만 쓴다";

fn q(s: &str) -> String {
    Value::from(s).to_string()
}

/// 쓰기 거절 — 중괄호 없는 칸 글자(TS 객체 키 순서). 코드는 첫 칸에서 다시 읽는다.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    code: &'static str,
    fields: String,
}

impl Refusal {
    fn id(code: &'static str, id: &str) -> Self {
        Self {
            code,
            fields: format!("\"code\":{},\"id\":{}", q(code), q(id)),
        }
    }
    fn plain(code: &'static str) -> Self {
        Self {
            code,
            fields: format!("\"code\":{}", q(code)),
        }
    }
    fn plan(e: &PlanError) -> Self {
        Self {
            code: e.code(),
            fields: e.fields_json(),
        }
    }
    /// TS `planError` — `{ error: { ...error, message } }`.
    fn text(&self) -> String {
        let msg = MESSAGES
            .iter()
            .find(|(c, _)| *c == self.code)
            .map_or(self.code, |(_, m)| m);
        text_result(&format!(
            "{{\"error\":{{{},\"message\":{}}}}}",
            self.fields,
            q(msg)
        ))
    }
}

fn internal() -> String {
    err("internal", "the write failed; it was not retried")
}

/// TS `UUID_RE`(대소문자 무시, 판 숫자 안 봄).
fn is_uuid_shape(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn golden(k: &str) -> String {
    let v: Value = serde_json::from_str(include_str!("../../../golden/sql_fragments.json"))
        .expect("golden/sql_fragments.json");
    v[k].as_str()
        .unwrap_or_else(|| panic!("golden fragment {k}"))
        .to_string()
}

/// TS `childFacts(client, roots, viewer)` — 청중 판정 칸(`public_channel`)과 보는 사람 칸을 같이 읽는다. `$1` 자식들, `$2` 보는 사람.
fn children_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let visible = golden("channel_visible_c_p1uuid").replace("$1::uuid", "$2::uuid");
        format!(
            "select f.id::text, f.channel_id::text, f.doc::text, f.public_channel, ({visible}) as viewer_visible \
             from ({}) f join channel c on c.id = f.channel_id",
            crate::core::msg_list::digest_frag(&golden("plan_progress_children"), " p.doc,")
        )
    })
}

/// TS 관리자 자격 — 지워지지 않은 에이전트이고 그 채널을 본다. `$1` 계정, `$2` 채널.
fn manager_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select 1 from account a join channel c on c.id = $2::uuid \
              where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null \
                and not is_external_agent(a.id) and {}",
            golden("channel_visible_c_p1uuid")
        )
    })
}

/// 새로 건 담당 중 쓸 수 있는 것 — 지워지지 않은 에이전트 계정. `$1` 담당들. 채널 가시성은 보지 않는다(담당을 먼저 적고
/// 채널에 나중에 넣는 흐름을 막지 않는다 — 부르는 길이 따로 본다).
const AGENT_ASSIGNEES_SQL: &str = "select a.id::text from account a \
     where a.id = any($1::uuid[]) and a.kind = 'agent' and a.deleted_at is null \
       and not is_external_agent(a.id)";

/// 이 쓰기가 **새로** 건 단계 담당(N9d) — 앞 판의 같은 단계와 담당이 같으면 옛 값이라 다시 따지지 않는다.
/// 계획판은 에이전트들의 계획이라 담당은 에이전트만 받는다. 이미 저장된 옛 사람 담당 단계는 다른 칸을 고칠 때 막지 않는다.
fn new_assignees(doc: &Value, before: Option<&Value>) -> Vec<String> {
    let prev = |id: &str| -> Option<String> {
        before?["steps"]
            .as_array()?
            .iter()
            .find(|st| st["id"].as_str() == Some(id))
            .and_then(|st| st["assigneeId"].as_str())
            .map(str::to_ascii_lowercase)
    };
    let mut out: Vec<String> = Vec::new();
    for st in doc["steps"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let Some(a) = st["assigneeId"].as_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        let id = st["id"].as_str().unwrap_or("");
        if prev(id).as_deref() != Some(a.as_str()) && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

const LOCK_SQL: &str = concat!(
    "select ",
    crate::iso!("updated_at"),
    ", rev::int8, doc::text, auto_until, auto_at is not null from thread_plan where root_id = $1::uuid for update"
);

const UPSERT_SQL: &str = concat!(
    "insert into thread_plan (root_id, channel_id, doc, flag_reason, updated_by) values ($1::uuid, $2::uuid, $3::jsonb, $4, $5::uuid) \
     on conflict (root_id) do update \
       set doc = excluded.doc, flag_reason = excluded.flag_reason, updated_by = excluded.updated_by, \
           rev = thread_plan.rev + 1, \
           updated_at = greatest(now(), thread_plan.updated_at + interval '1 millisecond') \
     returning rev::int8, ",
    crate::iso!("updated_at")
);

/// 자식 루트 하나의 사실(행이 없으면 없는 자식).
#[derive(Debug, Clone)]
struct Child {
    channel_id: String,
    public_channel: bool,
    viewer_visible: bool,
    progress: Option<Progress>,
}

type Facts = Vec<(String, Child)>;

fn find<'a>(facts: &'a Facts, id: &str) -> Option<&'a Child> {
    facts.iter().find(|(k, _)| k == id).map(|(_, c)| c)
}

async fn child_facts(
    conn: &mut PgConnection,
    roots: &[String],
    viewer: &str,
) -> sqlx::Result<Facts> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, String, Option<String>, bool, bool)> = sqlx::query_as(children_sql())
        .bind(roots)
        .bind(viewer)
        .fetch_all(&mut *conn)
        .await?;
    let none = HashMap::new();
    Ok(rows
        .into_iter()
        .map(|(id, channel_id, doc, public_channel, viewer_visible)| {
            // 재귀하지 않는다(K5).
            let progress = doc
                .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                .filter(|d| !d.is_null())
                .map(|d| plan_progress(&d, &none));
            (
                id,
                Child {
                    channel_id,
                    public_channel,
                    viewer_visible,
                    progress,
                },
            )
        })
        .collect())
}

/// 받는 쪽 맵 — 보는 사람(`audience: None`) 또는 부모 채널 청중(`Some(채널)`). 못 보거나 없는 자식은 hidden.
fn linked_map(doc: &Value, facts: &Facts, audience: Option<&str>) -> HashMap<String, Linked> {
    linked_roots(doc)
        .into_iter()
        .map(|id| {
            let shown = find(facts, &id).filter(|c| match audience {
                None => c.viewer_visible,
                Some(ch) => c.public_channel || c.channel_id == ch,
            });
            let l = match shown {
                Some(c) => Linked::Shown(c.progress.unwrap_or_default()),
                None => Linked::Hidden,
            };
            (id, l)
        })
        .collect()
}

fn progress_value(p: &Progress) -> Value {
    json!({ "done": p.done, "total": p.total, "active": p.active, "blocked": p.blocked, "waiting": p.waiting })
}

fn progress_text(p: &Progress) -> String {
    format!(
        r#"{{"done":{},"total":{},"active":{},"blocked":{},"waiting":{}}}"#,
        p.done, p.total, p.active, p.blocked, p.waiting
    )
}

/// 잠근 판.
struct Locked {
    updated_at: String,
    rev: i64,
    doc: Value,
    auto_on: bool,
}

/// 새 판을 만드는 법.
enum Build {
    /// `thread.plan` 전체 쓰기(`None` = 지우기).
    #[allow(clippy::option_option)]
    Set {
        doc: Option<Value>,
        guard: Option<Option<String>>,
    },
    /// `thread.plan.item`.
    Item(Box<ItemPatch>),
    /// 잠근 판 `(doc, rev)` 에서 새 판을 만드는 함수(HTTP `plan/start`, S5.4 TP5b). `Err` 는 거절 코드.
    Custom(StartBuild),
    /// TS `linkPlanGroup` 의 build — 부모 계획의 그룹을 위임 스레드에 잇는다(`agent.call` 의 `planGroupId`, P6-5).
    LinkGroup { group: String, child: String },
    /// TS `completePlanStep` 의 build — 그 단계를 done 으로(`message.report` 의 `planStepId`). `handoff` 가 있으면(보고의
    /// 「남은 것」, TC8) 그 단계의 인계 칸도 같은 판에서 덮는다.
    CompleteStep {
        step: String,
        handoff: Option<String>,
        /// 단계 결과 글(EC4) — report 의 `result`, 비면 본문 첫 줄. 종류는 늘 끝(`done`).
        result: Option<String>,
    },
    /// HD4′ — 그 단계가 걸린 위임이 섰을 때 `pending` 단계를 `active` 로(`agent.call`, [`activate_plan_step`]).
    ActivateStep { step: String },
}

/// HD4′ 스위치(`HARKROOM_PLAN_CALL_ACTIVE`) 글자를 읽는다 — `on` 일 때만 위임이 선 단계를 `active` 로 바꾼다. 없거나 다른
/// 값이면 꺼짐(기본). 앞뒤 공백·대소문자는 가리지 않는다.
pub(crate) fn parse_call_active(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// HD4′ 스위치가 켜졌나(값은 프로세스에 한 번 읽는다, [`crate::env_once`]).
pub(crate) fn call_active_on() -> bool {
    parse_call_active(crate::env_once::PLAN_CALL_ACTIVE.as_deref())
}

/// HD4′ 의 build. 판이 없으면 `no_plan`, 단계가 없으면 `unknown_item`, `pending` 이 아니면(`active`·`blocked`·`done`)
/// `unchanged` — 막힘은 까닭을 적은 사람이 풀고, 끝난 단계는 되살리지 않는다. 표시용이다: 「움직임」 판정은 위임 행을 본다.
fn build_activate_step(now: Option<(&Value, i64)>, step: &str) -> Result<Value, Refusal> {
    let Some((doc, rev)) = now else {
        return Err(Refusal::plain("no_plan"));
    };
    let found = doc.get("steps").and_then(Value::as_array).and_then(|a| {
        a.iter()
            .find(|s| s.get("id").and_then(Value::as_str) == Some(step))
    });
    let Some(s) = found else {
        return Err(Refusal::id("unknown_item", step));
    };
    if s.get("state").and_then(Value::as_str) != Some("pending") {
        return Err(Refusal::plain("unchanged"));
    }
    let patch = ItemPatch {
        type_: Some("step".to_owned()),
        id: Some(step.to_owned()),
        state: Some("active".to_owned()),
        ..ItemPatch::default()
    };
    apply_plan_item(Some((doc, rev)), &patch)
        .map(|(d, _)| d)
        .map_err(|e| Refusal::plan(&e))
}

/// TC13 — `thread.plan.item` 이 인계 칸(`handoff`, 지우기 `null` 포함)을 건드리면 판 대조(`ifRev`)가 필수다. 인계는 덮어쓰기라
/// 대조 없이 쓰면 다른 턴이 그 사이 적은 인계를 모르고 지운다. 거절에는 지금 `rev` 와 그 단계의 지금 `handoff`(없으면 `null`)를
/// 같이 실어 다시 읽지 않고 합칠 수 있게 한다. 판이 없으면 여기서 막지 않는다(`apply_plan_item` 의 `no_plan`). 인계를 건드리지
/// 않는 고치기와 서버 안 갈래(`message.report` 의 「남은 것」 등 — `Build::CompleteStep`)는 그대로다.
fn handoff_guard(now: Option<(&Value, i64)>, p: &ItemPatch) -> Result<(), Refusal> {
    let (Some(_), Some((doc, rev))) = (&p.handoff, now) else {
        return Ok(());
    };
    let code = match p.if_rev {
        None => "rev_required",
        Some(want) if want != rev => "rev_conflict",
        Some(_) => return Ok(()),
    };
    let cur = p.id.as_deref().and_then(|id| {
        doc.get("steps").and_then(Value::as_array).and_then(|a| {
            a.iter()
                .find(|s| s.get("id").and_then(Value::as_str) == Some(id))
        })
    });
    let handoff = cur
        .and_then(|s| s.get("handoff"))
        .filter(|h| h.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    let mut fields = format!("\"code\":{},\"rev\":{rev}", q(code));
    if let Some(id) = p.id.as_deref() {
        fields.push_str(&format!(",\"id\":{}", q(id)));
    }
    fields.push_str(&format!(",\"handoff\":{handoff}"));
    Err(Refusal { code, fields })
}

/// TS `completePlanStep` 의 build. 판이 없으면 `no_plan`, 단계가 없으면 `unknown_item`, 이미 done 이면 `unchanged`.
/// 나머지 판정은 `applyPlanItem({ type: 'step', id, state: 'done' })` 이다.
fn build_complete_step(
    now: Option<(&Value, i64)>,
    step: &str,
    handoff: Option<String>,
    result: Option<String>,
) -> Result<Value, Refusal> {
    let Some((doc, rev)) = now else {
        return Err(Refusal::plain("no_plan"));
    };
    let found = doc.get("steps").and_then(Value::as_array).and_then(|a| {
        a.iter()
            .find(|s| s.get("id").and_then(Value::as_str) == Some(step))
    });
    let Some(s) = found else {
        return Err(Refusal::id("unknown_item", step));
    };
    if s.get("state").and_then(Value::as_str) == Some("done") {
        return Err(Refusal::plain("unchanged"));
    }
    let patch = ItemPatch {
        type_: Some("step".to_owned()),
        id: Some(step.to_owned()),
        state: Some("done".to_owned()),
        handoff: handoff.map(Some),
        result: result.map(|t| Some(json!({ "kind": "done", "text": t }))),
        ..ItemPatch::default()
    };
    apply_plan_item(Some((doc, rev)), &patch)
        .map(|(d, _)| d)
        .map_err(|e| Refusal::plan(&e))
}

/// TS `linkPlanGroup` 의 build. 판이 없으면 `no_plan`, 그룹이 없으면 `unknown_item`, 이미 그 스레드에 이어졌으면 `unchanged`,
/// **다른** 스레드에 이어졌으면 `group_already_linked`(남이 건 연결을 갈아 끼우지 않는다). 나머지 판정은 `applyPlanItem` 이다.
fn build_link_group(
    now: Option<(&Value, i64)>,
    group: &str,
    child: &str,
) -> Result<Value, Refusal> {
    let Some((doc, rev)) = now else {
        return Err(Refusal::plain("no_plan"));
    };
    let found = doc.get("groups").and_then(Value::as_array).and_then(|a| {
        a.iter()
            .find(|g| g.get("id").and_then(Value::as_str) == Some(group))
    });
    let Some(g) = found else {
        return Err(Refusal::id("unknown_item", group));
    };
    // TS `if (group.linkedRootId)` — 빈 글자는 거짓이다.
    if let Some(l) = g
        .get("linkedRootId")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty())
    {
        // TS `toLowerCase()` 비교 — 둘 다 uuid 꼴(ASCII)이라 ASCII 소문자로 같다.
        return Err(if l.eq_ignore_ascii_case(child) {
            Refusal::plain("unchanged")
        } else {
            Refusal::id("group_already_linked", group)
        });
    }
    let patch = ItemPatch {
        type_: Some("group".to_owned()),
        id: Some(group.to_owned()),
        linked_root_id: Some(Some(child.to_owned())),
        ..ItemPatch::default()
    };
    apply_plan_item(Some((doc, rev)), &patch)
        .map(|(d, _)| d)
        .map_err(|e| Refusal::plan(&e))
}

/// [`Build::Custom`] 의 함수.
pub(crate) type StartBuild =
    Box<dyn FnOnce(Option<(&Value, i64)>) -> Result<Value, &'static str> + Send>;

/// TS `setThreadPlan` 의 build — guard 비교. 시각은 둘 다 밀리초 ISO 글자라 글자 비교가 `getTime()` 비교와 같다.
#[allow(clippy::option_option)]
fn build_set(
    now: Option<&Locked>,
    doc: Option<Value>,
    guard: Option<Option<String>>,
) -> Result<Option<Value>, Refusal> {
    if let (Some(n), None) = (now, &guard) {
        return Err(Refusal {
            code: "guard_required",
            fields: format!(
                "\"code\":\"guard_required\",\"updatedAt\":{},\"rev\":{}",
                q(&n.updated_at),
                n.rev
            ),
        });
    }
    if let Some(want) = guard
        && want.as_deref() != now.map(|n| n.updated_at.as_str())
    {
        let (at, rev) = now.map_or(("null".into(), "null".into()), |n| {
            (q(&n.updated_at), n.rev.to_string())
        });
        return Err(Refusal {
            code: "conflict",
            fields: format!("\"code\":\"conflict\",\"updatedAt\":{at},\"rev\":{rev}"),
        });
    }
    Ok(doc)
}

/// 관리자 칸 정리(TS): 칸이 없으면 앞 판 값 유지, null 이면 비움. 처음 세울 때 비었으면 쓰는 에이전트. `(새 관리자, 앞 관리자)`.
///
/// 관리자를 **누가 적었는지**(`managerBy`)도 여기서 서버가 정한다 — 입력에서 온 값은 쓰지 않는다(입력 꼴이 이미 버린다).
/// 서버가 관리자를 스스로 깨울 때(멈춤 판정) 「적은 계정이 그 관리자를 부를 수 있나」를 보는 근거다.
/// - 관리자가 바뀌면 지금 쓰는 계정.
/// - 그대로면 앞 판 값. 앞 판에 적은 계정이 없는데(이 칸이 생기기 전의 판) 관리자 자신이 쓰면 관리자 자신.
/// - 관리자가 비면 지운다.
fn settle_manager(
    doc: &mut Value,
    before: Option<&Value>,
    me: &str,
) -> (Option<String>, Option<String>) {
    let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let prev = before.and_then(|b| s(&b["managerId"]));
    let prev_by = before.and_then(|b| s(&b[MANAGER_BY]));
    let Some(o) = doc.as_object_mut() else {
        return (None, prev);
    };
    let mut manager = match o.get("managerId") {
        None => prev.clone(),
        Some(v) => s(v),
    };
    if before.is_none() && manager.is_none() {
        manager = Some(me.to_string());
    }
    let by = match &manager {
        None => None,
        Some(m) if Some(m) != prev.as_ref() => Some(me.to_string()),
        Some(m) => prev_by.or_else(|| (m == me).then(|| me.to_string())),
    };
    match &manager {
        Some(m) => {
            o.insert("managerId".into(), Value::from(m.as_str()));
        }
        None => {
            o.remove("managerId");
        }
    }
    match by {
        Some(b) => {
            o.insert(MANAGER_BY.into(), Value::from(b));
        }
        None => {
            o.remove(MANAGER_BY);
        }
    }
    (manager, prev)
}

/// 계획 문서에서 관리자를 적은 계정의 칸 이름. [`settle_manager`] 만 쓴다.
pub(crate) const MANAGER_BY: &str = "managerBy";

/// 연결 꼴 — TS 순서(그룹 순서, 중복 없음)로 첫 거절.
fn link_shape(doc: &Value, root: &str) -> Option<Refusal> {
    for id in linked_roots(doc) {
        if !is_uuid_shape(&id) {
            return Some(Refusal::id("invalid_linked_root", &id));
        }
        if id.eq_ignore_ascii_case(root) {
            return Some(Refusal::id("self_link", &id));
        }
    }
    None
}

/// 잠근 판과 견줘 새로 더한 연결(R1).
fn added_links(doc: &Value, before: Option<&Value>) -> Vec<String> {
    let had: Vec<String> = before
        .map(|b| {
            linked_roots(b)
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    linked_roots(doc)
        .into_iter()
        .filter(|id| !had.contains(&id.to_ascii_lowercase()))
        .collect()
}

/// TS `childFacts` 맵 순서(찾은 행 → 못 찾은 것)로 첫 거절.
fn unavailable(added: &[String], facts: &Facts) -> Option<Refusal> {
    if let Some((id, _)) = facts
        .iter()
        .find(|(id, c)| added.contains(id) && !c.viewer_visible)
    {
        return Some(Refusal::id("linked_thread_unavailable", id));
    }
    added
        .iter()
        .find(|id| find(facts, id).is_none())
        .map(|id| Refusal::id("linked_thread_unavailable", id))
}

/// 쓴 결과.
enum Outcome {
    Refused(Refusal),
    Deleted,
    Written {
        id: String,
        rev: i64,
        updated_at: String,
        doc: Value,
        before: Option<Value>,
        facts: Facts,
        flag: Option<crate::core::content_scan::ScanHit>,
        /// 관리자가 바뀌어 자동 진행을 같은 tx 에서 껐다 — (새 관리자, 앞 관리자). 끄기 알림은 부른 쪽 몫이다.
        auto_off: Option<(Option<String>, Option<String>)>,
    },
    /// 관리자가 바뀌는데 자동 진행이 켜져 있다 — 되감았다. TS 가 답한다.
    ToTs,
}

/// 지금(밀리초 UTC ISO) — 보류를 적은 때(`heldAt`)에 쓴다.
fn now_iso() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// 이 턴이 바꿀 수 없는 인계 칸을 바꾸거나 지운 단계 id(첫 것).
fn closed_handoff(
    before: Option<&Value>,
    after: &Value,
    side: &Side,
    unmarked: bool,
) -> Option<String> {
    crate::core::plan_graph::changed_handoffs(before?, after)
        .into_iter()
        .find(|(_, mark)| !side.may_edit_handoff(mark.as_deref(), unmarked))
        .map(|(id, _)| id)
}

#[allow(clippy::too_many_arguments)]
async fn write_plan(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    build: Build,
    clear_auto: bool,
    cause: Option<&str>,
    side: &Side,
    unmarked: bool,
) -> sqlx::Result<Outcome> {
    let mut tx = write.begin().await?;
    let cur: Option<(String, i64, String, Option<String>, bool)> = sqlx::query_as(LOCK_SQL)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    let now = cur.map(|(updated_at, rev, doc, auto_until, auto_at)| Locked {
        updated_at,
        rev,
        doc: serde_json::from_str(&doc).unwrap_or(Value::Null),
        auto_on: auto_until.is_some_and(|u| !u.is_empty()) && auto_at,
    });
    let refuse = |r: Refusal| Ok(Outcome::Refused(r));
    let built = match build {
        Build::Set { doc, guard } => {
            build_set(now.as_ref(), doc, guard).map(|d| (d, String::new()))
        }
        Build::Item(p) => handoff_guard(now.as_ref().map(|n| (&n.doc, n.rev)), &p).and_then(|()| {
            apply_plan_item(now.as_ref().map(|n| (&n.doc, n.rev)), &p)
                .map(|(d, id)| (Some(d), id))
                .map_err(|e| Refusal::plan(&e))
        }),
        Build::Custom(f) => f(now.as_ref().map(|n| (&n.doc, n.rev)))
            .map(|d| (Some(d), String::new()))
            .map_err(Refusal::plain),
        Build::LinkGroup { group, child } => {
            build_link_group(now.as_ref().map(|n| (&n.doc, n.rev)), &group, &child)
                .map(|d| (Some(d), String::new()))
        }
        Build::CompleteStep {
            step,
            handoff,
            result,
        } => build_complete_step(
            now.as_ref().map(|n| (&n.doc, n.rev)),
            &step,
            // 보고는 이미 섰다 — 바꿀 수 없는 인계 칸이면 덮지 않고 단계만 끝낸다.
            handoff.filter(|_| {
                now.as_ref().is_none_or(|n| {
                    crate::core::plan_graph::handoff_open(&n.doc, &step, |m| {
                        side.may_edit_handoff(m, unmarked)
                    })
                })
            }),
            result,
        )
        .map(|d| (Some(d), String::new())),
        Build::ActivateStep { step } => {
            build_activate_step(now.as_ref().map(|n| (&n.doc, n.rev)), &step)
                .map(|d| (Some(d), String::new()))
        }
    };
    let before = now.as_ref().map(|n| &n.doc);
    let doc = match built {
        Err(r) => {
            tx.rollback().await?;
            return refuse(r);
        }
        Ok((None, _)) => {
            if let Some(id) = closed_handoff(before, &Value::Null, side, unmarked) {
                tx.rollback().await?;
                return refuse(Refusal::id(turn_principal::CODE, &id));
            }
            sqlx::query("delete from thread_plan where root_id = $1::uuid")
                .bind(root)
                .execute(&mut *tx)
                .await?;
            emit(&mut tx, channel, root, None).await?;
            tx.commit().await?;
            return Ok(Outcome::Deleted);
        }
        Ok((Some(d), id)) => (d, id),
    };
    let (mut doc, id) = doc;
    // 번호표는 서버가 정한다(입력 seq 는 zod 가 버렸다).
    let (s, g) = plan_seq(before, &doc);
    if let Some(o) = doc.as_object_mut() {
        o.insert("seq".into(), json!({ "s": s, "g": g }));
    }
    // 보류 칸(HD1′) — 적은 때는 서버가 찍고, 근거가 사라진 칸은 지운다.
    let stamp = now_iso();
    crate::core::plan_graph::settle_holds(before, &mut doc, &stamp);
    // 인계 칸(TC8) — 쓴 이·적은 때는 서버가 찍고, 통째 쓰기가 칸을 주지 않으면 앞 판 인계를 잇는다.
    crate::core::plan_graph::settle_handoffs(before, &mut doc, me, &stamp);
    // 그 인계를 쓴 턴의 시킨 사람 표지 — 글이 바뀐 때만 새로 찍는다. 다른 사람 일의 인계를 바꾸거나 지우는 판은 거절한다.
    crate::core::plan_graph::settle_handoff_marks(before, &mut doc, side.label().as_deref());
    if let Some(id) = closed_handoff(before, &doc, side, unmarked) {
        tx.rollback().await?;
        return refuse(Refusal::id(turn_principal::CODE, &id));
    }
    // 단계 결과 칸(EC4) — 적은 때는 서버가 찍고, 통째 쓰기가 칸을 주지 않으면 앞 판 결과를 잇는다.
    crate::core::plan_graph::settle_results(before, &mut doc, &stamp);
    let (manager, prev_manager) = settle_manager(&mut doc, before, me);
    // 담당 용량도 관리자 칸처럼 — 통째 쓰기가 칸을 주지 않으면 앞 판 값을 잇는다(비우려면 빈 객체를 준다).
    if let (Some(o), Some(cap)) = (
        doc.as_object_mut(),
        before.map(|b| &b["capacity"]).filter(|c| c.is_object()),
    ) {
        o.entry("capacity").or_insert_with(|| cap.clone());
    }
    // 닫힘 칸(EC8)은 `thread.plan.item` 의 `closed` 갈래(사람 글 근거)로만 바뀐다 — 다른 쓰기는 앞 판 값을 그대로 잇고, 입력에 섞여
    // 들어온 값은 버린다(근거 없이 닫거나 다시 여는 길을 막는다).
    if let Some(o) = doc.as_object_mut() {
        o.remove("closed");
        if let Some(c) = before.map(|b| &b["closed"]).filter(|c| c.is_object()) {
            o.insert("closed".into(), c.clone());
        }
    }
    let auto_off =
        if now.is_some() && manager != prev_manager && now.as_ref().is_some_and(|n| n.auto_on) {
            if !clear_auto {
                tx.rollback().await?;
                return Ok(Outcome::ToTs);
            }
            Some((manager.clone(), prev_manager.clone()))
        } else {
            None
        };
    if let Some(m) = manager
        .as_deref()
        .filter(|m| Some(*m) != prev_manager.as_deref())
    {
        // zod 를 지난 uuid 지만, 앞 판에서 온 값이 아니면 언제나 새 값이다 — 형식이 이상하면 거절로 둔다.
        let ok = crate::lists::is_zod_uuid(m)
            && sqlx::query(manager_sql())
                .bind(m)
                .bind(channel)
                .fetch_optional(&mut *tx)
                .await?
                .is_some();
        if !ok {
            tx.rollback().await?;
            return refuse(Refusal::id("invalid_manager", m));
        }
    }
    if let Err(e) = validate_plan(&doc) {
        tx.rollback().await?;
        return refuse(Refusal::plan(&e));
    }
    let fresh = new_assignees(&doc, before);
    if !fresh.is_empty() {
        let ok: Vec<String> = if fresh.iter().all(|a| crate::lists::is_zod_uuid(a)) {
            sqlx::query_scalar(AGENT_ASSIGNEES_SQL)
                .bind(&fresh)
                .fetch_all(&mut *tx)
                .await?
        } else {
            Vec::new()
        };
        if let Some(bad) = fresh.iter().find(|a| !ok.contains(a)) {
            tx.rollback().await?;
            return refuse(Refusal::id("assignee_not_agent", bad));
        }
    }
    if let Some(r) = link_shape(&doc, root) {
        tx.rollback().await?;
        return refuse(r);
    }
    let added = added_links(&doc, before);
    let added_facts = child_facts(&mut tx, &added, me).await?;
    if let Some(r) = unavailable(&added, &added_facts) {
        tx.rollback().await?;
        return refuse(r);
    }
    // 쓰기 검사(080) — validate_plan 을 지난 판에만. 걸려도 저장하고 flag_reason 에 남긴다.
    let texts = plan_texts(&doc);
    let parts: Vec<Option<&str>> = texts.iter().map(|t| Some(t.as_str())).collect();
    let flag = crate::core::content_scan::scan_write(&parts);
    let (rev, updated_at): (i64, String) = sqlx::query_as(UPSERT_SQL)
        .bind(root)
        .bind(channel)
        .bind(doc.to_string())
        .bind(flag.as_ref().map(|f| f.reason.as_str()))
        .bind(me)
        .fetch_one(&mut *tx)
        .await?;
    super::thread_decision::mark_steps_closed(&mut tx, root, before, &doc, side).await?;
    // 단계 고침 기록(N1) — 이 턴(원인 글)이 고친 단계만. 원인 글이 없는 쓰기(사람 세션·서버 훅)는 어느 일에도 이을 수 없어 적지 않는다.
    if let Some(c) = cause.filter(|c| step_edits_on() && crate::lists::is_zod_uuid(c)) {
        let edited = edited_steps(before, &doc);
        if !edited.is_empty() {
            sqlx::query(STEP_EDIT_SQL)
                .bind(root)
                .bind(&edited)
                .bind(me)
                .bind(c)
                .bind(rev)
                .execute(&mut *tx)
                .await?;
        }
    }
    // 역참조는 doc 에서 다시 만든다 — 정본은 doc 하나다.
    sqlx::query("delete from thread_plan_link where parent_root = $1::uuid")
        .bind(root)
        .execute(&mut *tx)
        .await?;
    let roots = linked_roots(&doc);
    if !roots.is_empty() {
        sqlx::query(
            "insert into thread_plan_link (parent_root, child_root) select $1::uuid, unnest($2::uuid[]) on conflict do nothing",
        )
        .bind(root)
        .bind(&roots)
        .execute(&mut *tx)
        .await?;
    }
    // TS `managerChanged && written.auto` — 같은 tx 에서 끈다(rev 는 올리지 않는다).
    if auto_off.is_some() {
        sqlx::query(AUTO_CLEAR_SQL)
            .bind(root)
            .execute(&mut *tx)
            .await?;
        crate::core::merge_scope::revoke_for_thread(&mut tx, root, None, "plan_changed").await?;
    }
    // 답(보는 사람 맵)과 이벤트(청중 맵)에 쓸 사실 — 앞 판·새 판의 연결 전부.
    let mut all = roots;
    for id in before.map(linked_roots).unwrap_or_default() {
        if !all.contains(&id) {
            all.push(id);
        }
    }
    let facts = child_facts(&mut tx, &all, me).await?;
    let audience_progress = plan_progress(&doc, &linked_map(&doc, &facts, Some(channel)));
    emit(
        &mut tx,
        channel,
        root,
        Some((rev, &audience_progress, &doc)),
    )
    .await?;
    tx.commit().await?;
    Ok(Outcome::Written {
        id,
        rev,
        updated_at,
        doc,
        before: now.map(|n| n.doc),
        facts,
        flag,
        auto_off,
    })
}

/// TS `writeThreadPlan` 의 관리자 바뀜 자동 진행 끄기.
const AUTO_CLEAR_SQL: &str = "update thread_plan \
     set auto_until = null, auto_source = null, auto_by = null, auto_mandate = null, auto_at = null, \
         auto_woken = '{}'::jsonb, auto_range = '{}'::jsonb \
     where root_id = $1::uuid";

/// TS `emitPlanChanged(pool, channel, root, row)` — 판이 있을 때, 같은 tx 의 outbox 로(S5.4 TP3 자동 진행 끄기가 쓴다).
/// 진행률은 청중 맵(public standard 이거나 같은 채널)으로 센다. `viewer` 는 자식 사실 문장의 자리를 채울 뿐 맵에 쓰지 않는다.
pub(crate) async fn emit_changed(
    conn: &mut PgConnection,
    channel: &str,
    root: &str,
    rev: i64,
    doc: &Value,
    viewer: &str,
) -> sqlx::Result<()> {
    let facts = child_facts(&mut *conn, &linked_roots(doc), viewer).await?;
    let progress = plan_progress(doc, &linked_map(doc, &facts, Some(channel)));
    emit(conn, channel, root, Some((rev, &progress, doc))).await
}

/// 스냅숏 칸과 DB 의 지금(epoch 초) — `$1` 루트.
pub const EVENT_DISPOSE_SQL: &str = "select dispose::text, extract(epoch from now())::int8 from thread_plan where root_id = $1::uuid";

/// 이벤트에 실을 「손볼 곳」 수 — 목록 행의 `planProgress.undisposed` 와 같은 셈(`view_count`)을 **새 판 문서**로 한다.
/// 읽기는 세이브포인트 안에서 한다 — 실패해도(그 칸 권한이 없는 풀 등) 바깥 트랜잭션은 살고 수만 빠진다(`None`).
pub async fn undisposed_with(
    conn: &mut PgConnection,
    sql: &'static str,
    root: &str,
    doc: &Value,
) -> Option<usize> {
    use crate::core::plan_dispose_snapshot::{Snapshot, view_count};
    use sqlx::Acquire;
    let mut sp = conn.begin().await.ok()?;
    let read: sqlx::Result<Option<(String, i64)>> = sqlx::query_as(sql)
        .bind(root)
        .fetch_optional(&mut *sp)
        .await;
    match read {
        Ok(row) => {
            sp.commit().await.ok()?;
            let (raw, now) = row?;
            let snap = Snapshot::parse(&serde_json::from_str::<Value>(&raw).ok()?);
            Some(view_count(doc, &snap, now))
        }
        Err(_) => {
            let _ = sp.rollback().await;
            None
        }
    }
}

/// [`undisposed_with`] 를 처분 스위치가 `turn`·`on` 일 때만 부른다(목록 행·읽기 답과 같은 조건).
async fn event_undisposed(conn: &mut PgConnection, root: &str, doc: &Value) -> Option<usize> {
    if !crate::core::thread_plan_read::dispose_view_on() {
        return None;
    }
    undisposed_with(conn, EVENT_DISPOSE_SQL, root, doc).await
}

/// 이벤트의 `progress` — 「손볼 곳」 수는 읽었을 때만 붙는다(키가 없으면 「모른다」다).
fn event_progress(p: &Progress, undisposed: Option<usize>) -> Value {
    let mut v = progress_value(p);
    if let (Some(n), Some(o)) = (undisposed, v.as_object_mut()) {
        o.insert("undisposed".into(), n.into());
    }
    v
}

/// TS `emitPlanChanged` — 지웠으면 rev·progress 가 null. 판이 있으면 그 문서(`doc`)로 「손볼 곳」 수를 세어 싣는다.
async fn emit(
    conn: &mut PgConnection,
    channel: &str,
    root: &str,
    row: Option<(i64, &Progress, &Value)>,
) -> sqlx::Result<()> {
    let audience = crate::core::audience::audience_on(&mut *conn, channel).await?;
    let progress = match row {
        Some((_, p, doc)) => Some(event_progress(
            p,
            event_undisposed(&mut *conn, root, doc).await,
        )),
        None => None,
    };
    let event = json!({
        "type": "thread.plan.changed",
        "channelId": channel,
        "rootId": root,
        "rev": row.map(|(r, _, _)| r),
        "progress": progress,
        "audience": audience.to_json(),
    });
    crate::write::emit_event(conn, &event).await?;
    Ok(())
}

/// TS `planWritten` — `{ ok, rev, updatedAt, progress, ...extra, nowReady, nowWaiting, ...flagged }` 그 키 순서.
fn written_text(
    rev: i64,
    updated_at: &str,
    doc: &Value,
    before: Option<&Value>,
    facts: &Facts,
    flag: Option<&crate::core::content_scan::ScanHit>,
    extra: Option<(&str, bool)>,
) -> String {
    let after_map = linked_map(doc, facts, None);
    let after = derive_plan(doc, &after_map);
    let prev = before
        .map(|b| derive_plan(b, &linked_map(b, facts, None)))
        .unwrap_or_default();
    let (ready, waiting) = diff_derived(&prev, &after);
    let mut s = format!(
        "{{\"ok\":true,\"rev\":{rev},\"updatedAt\":{},\"progress\":{}",
        q(updated_at),
        progress_text(&plan_progress(doc, &after_map))
    );
    if let Some((id, removed)) = extra {
        s.push_str(&format!(",\"id\":{},\"removed\":{removed}", q(id)));
    }
    s.push_str(&format!(
        ",\"nowReady\":{},\"nowWaiting\":{}",
        json!(ready),
        json!(waiting)
    ));
    if let Some(f) = flag {
        s.push_str(&format!(
            ",\"flagged\":{{\"reason\":{},\"rules\":{}}},\"notice\":{}",
            q(&f.reason),
            json!(f.rules),
            q(&format!(
                "저장했지만 쓰기 검사에 걸렸다({}) — 사람에게는 보이지만 다음 턴 프롬프트에는 싣지 않는다. 남의 글을 옮겼거나 비밀 값을 넣었다면 빼고 다시 써라.",
                f.reason
            ))
        ));
    }
    // 안 적힌 간선 경고(거절 아님) — 통째 쓰기는 모든 단계, 단계 하나를 고친 쓰기는 그 단계만. 그룹·계획 칸 쓰기와 지우기에는 없다.
    match extra {
        None => s.push_str(&plan_seats::hints_json(doc, None)),
        Some((id, false)) if id.starts_with('s') => {
            s.push_str(&plan_seats::hints_json(doc, Some(id)));
        }
        Some(_) => {}
    }
    s.push('}');
    text_result(&s)
}

/// 루트·가시성(트랜잭션 앞, 읽기 풀). `Err` 는 거절 글자. DB 오류는 `None` → TS.
pub(super) async fn gate(
    read: &PgPool,
    me: &Account,
    root: &str,
) -> Option<Result<String, String>> {
    let row: Option<(String, bool)> = sqlx::query_as(crate::core::thread_plan_read::ROOT_SQL)
        .bind(root)
        .fetch_optional(read)
        .await
        .ok()?;
    let channel = match row {
        None => return Some(Err(Refusal::plain("not_found").text())),
        Some((_, false)) => return Some(Err(Refusal::plain("not_root").text())),
        Some((c, true)) => c,
    };
    if !crate::core::msg_read::channel_visible(read, &me.id, &channel)
        .await
        .ok()?
    {
        return Some(Err(Refusal::plain("forbidden").text()));
    }
    Some(Ok(channel))
}

#[allow(clippy::too_many_arguments)]
async fn run(
    read: &PgPool,
    write: &PgPool,
    post: Option<&crate::core::msg_post::PostState>,
    me: &Account,
    root: &str,
    build: Build,
    item_removed: Option<bool>,
    cause: Option<&str>,
) -> Option<String> {
    if me.kind != "agent" {
        return Some(err("agents_only", AGENTS_ONLY));
    }
    let channel = match gate(read, me, root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    let Ok(side) = turn_principal::side(read, &me.id, cause).await else {
        return Some(internal());
    };
    let Ok(unmarked) = turn_principal::unmarked_open(read, &me.id, root, &side).await else {
        return Some(internal());
    };
    Some(
        match write_plan(
            write,
            &me.id,
            root,
            &channel,
            build,
            post.is_some(),
            cause,
            &side,
            unmarked,
        )
        .await
        {
            Err(_) => internal(),
            Ok(Outcome::ToTs) => return None,
            Ok(Outcome::Written {
                id,
                rev,
                updated_at,
                doc,
                before,
                facts,
                flag,
                auto_off: Some((next, prev)),
            }) => {
                // TS `writeThreadPlan` — 커밋 뒤 `noticePlanAutoOff(…, [나, 새 관리자, 앞 관리자], 'manager_changed')`.
                if let Some(post) = post {
                    let authors = [Some(me.id.as_str()), next.as_deref(), prev.as_deref()];
                    if crate::core::thread_plan_auto_off::notice_manager_changed(
                        post, &channel, root, &authors,
                    )
                    .await
                    .is_err()
                    {
                        return Some(internal());
                    }
                }
                written_text(
                    rev,
                    &updated_at,
                    &doc,
                    before.as_ref(),
                    &facts,
                    flag.as_ref(),
                    item_removed.map(|r| (id.as_str(), r)),
                )
            }
            Ok(Outcome::Refused(r)) => r.text(),
            Ok(Outcome::Deleted) => text_result(r#"{"ok":true,"deleted":true}"#),
            Ok(Outcome::Written {
                id,
                rev,
                updated_at,
                doc,
                before,
                facts,
                flag,
                ..
            }) => written_text(
                rev,
                &updated_at,
                &doc,
                before.as_ref(),
                &facts,
                flag.as_ref(),
                // TS 는 applyPlanItem 이 고른 id 를 답에 싣는다 — 새 노드면 판을 잠근 뒤에야 안다.
                item_removed.map(|r| (id.as_str(), r)),
            ),
        },
    )
}

/// `thread.plan` 쓰기(`plan` 키가 있음). 읽기·애매한 꼴은 `None`.
pub async fn answer_set(
    read: &PgPool,
    write: &PgPool,
    post: Option<&crate::core::msg_post::PostState>,
    me: &Account,
    args: &Value,
) -> Option<String> {
    answer_set_caused(read, write, post, me, args, None).await
}

/// [`answer_set`] 에 그 턴의 원인 글(`cause`, 오퍼레이터가 실은 헤더)을 더한 것 — 고친 단계를 그 턴에 잇는다(N1).
pub async fn answer_set_caused(
    read: &PgPool,
    write: &PgPool,
    post: Option<&crate::core::msg_post::PostState>,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    let PlanSet { root, doc, guard } = parse_plan_set(args)?;
    run(
        read,
        write,
        post,
        me,
        &root,
        Build::Set { doc, guard },
        None,
        cause,
    )
    .await
}

/// `thread.plan.item`(`auto` 칸 없는 것).
pub async fn answer_item(
    read: &PgPool,
    write: &PgPool,
    post: Option<&crate::core::msg_post::PostState>,
    me: &Account,
    args: &Value,
) -> Option<String> {
    answer_item_caused(read, write, post, me, args, None).await
}

/// [`answer_item`] 에 그 턴의 원인 글을 더한 것(N1, [`answer_set_caused`] 와 같다).
pub async fn answer_item_caused(
    read: &PgPool,
    write: &PgPool,
    post: Option<&crate::core::msg_post::PostState>,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    let (root, patch) = parse_item(args)?;
    let removed = patch.remove == Some(true);
    run(
        read,
        write,
        post,
        me,
        &root,
        Build::Item(Box::new(patch)),
        Some(removed),
        cause,
    )
    .await
}

/// HTTP `PUT /threads/:rootId/plan/manager`(S5.4 TP4)의 쓰기 결과.
pub(crate) enum ManagerWrite {
    /// 거절 — 코드와 TS 오류 객체의 칸 글자(중괄호 없이, TS 키 순서).
    Refused { code: &'static str, fields: String },
    /// 썼다. `auto_off` 는 관리자가 바뀌어 자동 진행을 껐을 때 (새 관리자, 앞 관리자) — 끄기 알림은 부른 쪽 몫.
    Written {
        auto_off: Option<(Option<String>, Option<String>)>,
    },
    /// TS `deleted` 갈래(type plan 은 판을 지우지 않지만 같은 꼴로 둔다).
    Deleted,
    /// 관리자가 바뀌는데 자동 진행이 켜져 있다 — 되감았다. TS 가 답한다(끄기 알림).
    ToTs,
}

/// TS `writeThreadPlan(…, (prev) => applyPlanItem(prev, { type: 'plan', managerId }))` — 사람 세션 갈래. 루트·가시성은 부른 쪽이 봤다.
pub(crate) async fn write_manager(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    manager: Option<String>,
    clear_auto: bool,
) -> sqlx::Result<ManagerWrite> {
    let patch = ItemPatch {
        type_: Some("plan".to_owned()),
        manager_id: Some(manager),
        ..ItemPatch::default()
    };
    Ok(
        match write_plan(
            write,
            me,
            root,
            channel,
            Build::Item(Box::new(patch)),
            clear_auto,
            None,
            &Side::Off,
            true,
        )
        .await?
        {
            Outcome::Refused(r) => ManagerWrite::Refused {
                code: r.code,
                fields: r.fields,
            },
            Outcome::Written { auto_off, .. } => ManagerWrite::Written { auto_off },
            Outcome::Deleted => ManagerWrite::Deleted,
            Outcome::ToTs => ManagerWrite::ToTs,
        },
    )
}

/// HTTP `POST …/plan/start` 의 잠금 안 쓰기(TS `writeThreadPlan(…, (prev) => …)`). 루트·가시성은 부른 쪽이 봤다.
/// 관리자는 바꾸지 않는 판이라 자동 진행 끄기 갈래는 없다 — 생기면 `ToTs`.
pub(crate) async fn write_custom(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    f: StartBuild,
) -> sqlx::Result<(ManagerWrite, Option<i64>)> {
    Ok(
        match write_plan(
            write,
            me,
            root,
            channel,
            Build::Custom(f),
            false,
            None,
            &Side::Off,
            true,
        )
        .await?
        {
            Outcome::Refused(r) => (
                ManagerWrite::Refused {
                    code: r.code,
                    fields: r.fields,
                },
                None,
            ),
            Outcome::Written { auto_off, rev, .. } => {
                (ManagerWrite::Written { auto_off }, Some(rev))
            }
            Outcome::Deleted => (ManagerWrite::Deleted, None),
            Outcome::ToTs => (ManagerWrite::ToTs, None),
        },
    )
}

/// TS `linkPlanCard` + `planHookOut` — `message.ask` 의 `planStepId`. 카드가 선 **뒤** 그 단계에 `{kind:'card', messageId}` 를 잇고,
/// 도구 답의 `plan` 칸(JSON 글자)을 돌려준다. 루트·가시성은 부른 쪽이 봤다(그 스레드에 방금 카드를 세웠다).
pub(crate) async fn link_plan_card(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    step: &str,
    message_id: &str,
) -> sqlx::Result<String> {
    let patch = ItemPatch {
        type_: Some("step".to_owned()),
        id: Some(step.to_owned()),
        add_links: Some(vec![
            serde_json::json!({ "kind": "card", "messageId": message_id }),
        ]),
        ..ItemPatch::default()
    };
    let out = write_plan(
        write,
        me,
        root,
        channel,
        Build::Item(Box::new(patch)),
        false,
        None,
        &Side::Off,
        true,
    )
    .await?;
    Ok(plan_hook_out(match out {
        Outcome::Refused(r) => Err(r),
        Outcome::Written { rev, .. } => Ok(rev),
        Outcome::Deleted => Err(Refusal::plain("unexpected_delete")),
        // 관리자를 바꾸지 않는 판이라 오지 않는다.
        Outcome::ToTs => Err(Refusal::plain("internal")),
    }))
}

/// TS `completePlanStep` + `planHookOut` — `message.report` 의 `planStepId`. 보고가 선 **뒤** 그 단계를 done 으로 바꾸고
/// 도구 답의 `plan` 칸(JSON 글자)을 돌려준다. 루트·가시성은 부른 쪽이 봤다(그 스레드에 방금 보고를 세웠다).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn complete_plan_step(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    step: &str,
    handoff: Option<String>,
    result: Option<String>,
    side: &Side,
    unmarked: bool,
) -> sqlx::Result<String> {
    let build = Build::CompleteStep {
        step: step.to_owned(),
        handoff,
        result,
    };
    let out = write_plan(write, me, root, channel, build, false, None, side, unmarked).await?;
    Ok(plan_hook_out(match out {
        Outcome::Refused(r) => Err(r),
        Outcome::Written { rev, .. } => Ok(rev),
        Outcome::Deleted => Err(Refusal::plain("unexpected_delete")),
        // 관리자를 바꾸지 않는 판이라 오지 않는다.
        Outcome::ToTs => Err(Refusal::plain("internal")),
    }))
}

/// HD4′ — `agent.call` 의 의무가 걸린 단계(`team_delegation.plan_step_id`)가 `pending` 이면 `active` 로 바꾼다. 위임이 선 **뒤**에
/// 부른다(위임은 되돌리지 않는다). 바뀌었으면 새 판 번호, 바꿀 것이 없거나 거절이면 `None`(거절 코드는 기록만 한다).
pub(crate) async fn activate_plan_step(
    write: &PgPool,
    me: &str,
    root: &str,
    channel: &str,
    step: &str,
) -> sqlx::Result<Option<i64>> {
    let build = Build::ActivateStep {
        step: step.to_owned(),
    };
    Ok(
        match write_plan(
            write,
            me,
            root,
            channel,
            build,
            false,
            None,
            &Side::Off,
            true,
        )
        .await?
        {
            Outcome::Written { rev, .. } => Some(rev),
            Outcome::Refused(r) => {
                if r.code != "unchanged" {
                    eprintln!("agent.call: plan step {step} not activated: {}", r.code);
                }
                None
            }
            Outcome::Deleted | Outcome::ToTs => None,
        },
    )
}

/// TS `linkPlanGroup` + `planHookOut` — `agent.call` 의 `planRootId`·`planGroupId`(P6-5). 위임 글이 선 **뒤** 부모 계획
/// (`parent`)의 그룹을 위임 스레드(`child`)에 잇고 도구 답의 `plan` 칸(JSON 글자)을 돌려준다. 부모 스레드는 다른 채널일 수 있어
/// TS `writeThreadPlan` 처럼 루트(`not_found`·`not_root`)·가시성(`forbidden`)을 여기서 본다 — 거절도 `plan` 칸에 싣는다(위임은 이미 섰다).
pub(crate) async fn link_plan_group(
    read: &PgPool,
    write: &PgPool,
    me: &str,
    parent: &str,
    group: &str,
    child: &str,
) -> sqlx::Result<String> {
    let row: Option<(String, bool)> = sqlx::query_as(crate::core::thread_plan_read::ROOT_SQL)
        .bind(parent)
        .fetch_optional(read)
        .await?;
    let channel = match row {
        None => return Ok(plan_hook_out(Err(Refusal::plain("not_found")))),
        Some((_, false)) => return Ok(plan_hook_out(Err(Refusal::plain("not_root")))),
        Some((c, true)) => c,
    };
    if !crate::core::msg_read::channel_visible(read, me, &channel).await? {
        return Ok(plan_hook_out(Err(Refusal::plain("forbidden"))));
    }
    let build = Build::LinkGroup {
        group: group.to_owned(),
        child: child.to_owned(),
    };
    let out = write_plan(
        write,
        me,
        parent,
        &channel,
        build,
        false,
        None,
        &Side::Off,
        true,
    )
    .await?;
    Ok(plan_hook_out(match out {
        Outcome::Refused(r) => Err(r),
        Outcome::Written { rev, .. } => Ok(rev),
        Outcome::Deleted => Err(Refusal::plain("unexpected_delete")),
        // 관리자를 바꾸지 않는 판이라 오지 않는다.
        Outcome::ToTs => Err(Refusal::plain("internal")),
    }))
}

/// TS `planHookOut(toHookResult(res))` — `unchanged` 는 성공으로 접는다.
fn plan_hook_out(r: Result<i64, Refusal>) -> String {
    match r {
        Ok(rev) => format!("{{\"ok\":true,\"rev\":{rev}}}"),
        Err(r) if r.code == "unchanged" => "{\"ok\":true,\"unchanged\":true}".to_owned(),
        Err(r) => {
            let msg = MESSAGES
                .iter()
                .find(|(c, _)| *c == r.code)
                .map_or(r.code, |(_, m)| m);
            format!(
                "{{\"ok\":false,\"error\":{{{},\"message\":{}}}}}",
                r.fields,
                q(msg)
            )
        }
    }
}

/// [`write_system`] 이 쓴 판.
pub(crate) struct SystemWritten {
    pub channel: String,
    pub rev: i64,
    pub doc: Value,
    pub before: Value,
}

const SYSTEM_LOCK_SQL: &str =
    "select channel_id::text, doc::text from thread_plan where root_id = $1::uuid for update";

/// TS `writeThreadPlan(pool, root, { system: true }, build)` — 계획판 감시(P5)의 자동 갱신 한 경로.
///
/// `build` 가 `None` 이면 바꿀 것이 없다(TS `unchanged`) — rev 를 올리지 않고 `None`. 계획이 없어도 `None`.
/// system 은 계정이 아니라서 스레드 권한을 보지 않고 `updated_by` 는 null 이다. 관리자 칸은 앞 판 값을 그대로 둔다
/// (처음 세우는 판이 아니므로 기본 관리자도 없다). 감시의 build 는 단계 상태만 바꾸므로 연결이 늘지 않는다 —
/// 늘었으면 쓰지 않는다(그런 build 는 없다).
pub(crate) async fn write_system(
    write: &PgPool,
    root: &str,
    build: impl FnOnce(&Value) -> Option<Value>,
) -> sqlx::Result<Option<SystemWritten>> {
    let mut tx = write.begin().await?;
    let cur: Option<(String, String)> = sqlx::query_as(SYSTEM_LOCK_SQL)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((channel, before)) = cur else {
        tx.rollback().await?;
        return Ok(None);
    };
    let before: Value = serde_json::from_str(&before).unwrap_or(Value::Null);
    let Some(mut doc) = build(&before) else {
        tx.rollback().await?;
        return Ok(None);
    };
    let (s, g) = plan_seq(Some(&before), &doc);
    if let Some(o) = doc.as_object_mut() {
        o.insert("seq".into(), json!({ "s": s, "g": g }));
    }
    if validate_plan(&doc).is_err()
        || link_shape(&doc, root).is_some()
        || !added_links(&doc, Some(&before)).is_empty()
    {
        tx.rollback().await?;
        return Ok(None);
    }
    let texts = plan_texts(&doc);
    let parts: Vec<Option<&str>> = texts.iter().map(|t| Some(t.as_str())).collect();
    let flag = crate::core::content_scan::scan_write(&parts);
    let (rev, _): (i64, String) = sqlx::query_as(UPSERT_SQL)
        .bind(root)
        .bind(&channel)
        .bind(doc.to_string())
        .bind(flag.as_ref().map(|f| f.reason.as_str()))
        .bind(None::<&str>)
        .fetch_one(&mut *tx)
        .await?;
    // 연결이 그대로라 thread_plan_link 는 다시 쓰지 않는다(TS 는 같은 줄로 다시 쓴다 — 결과가 같다).
    let map = audience_map(&mut tx, &doc, &channel).await?;
    emit(
        &mut tx,
        &channel,
        root,
        Some((rev, &plan_progress(&doc, &map), &doc)),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(SystemWritten {
        channel,
        rev,
        doc,
        before,
    }))
}

/// 보는 사람이 없는 자리(청중 맵만 쓸 때) — 자식 사실 문장의 `$2` 를 채울 뿐이다.
pub(crate) const NO_VIEWER: &str = "00000000-0000-0000-0000-000000000000";

/// TS `linkedFor(pool, doc, { audience: channel }).map` — 부모 채널 청중 전원에게 한 값으로 갈 맵.
pub(crate) async fn audience_map(
    conn: &mut PgConnection,
    doc: &Value,
    channel: &str,
) -> sqlx::Result<HashMap<String, Linked>> {
    let facts = child_facts(&mut *conn, &linked_roots(doc), NO_VIEWER).await?;
    Ok(linked_map(doc, &facts, Some(channel)))
}

/// 부모 전파의 이벤트(TS `emitEvent({..., via: 'linked'})`) — 같은 tx 의 outbox 로. 진행률은 청중 맵으로 센다.
pub(crate) async fn emit_linked(
    conn: &mut PgConnection,
    channel: &str,
    root: &str,
    rev: i64,
    progress: &Progress,
    doc: &Value,
) -> sqlx::Result<()> {
    let audience = crate::core::audience::audience_on(&mut *conn, channel).await?;
    let undisposed = event_undisposed(&mut *conn, root, doc).await;
    let event = json!({
        "type": "thread.plan.changed",
        "channelId": channel,
        "rootId": root,
        "rev": rev,
        "progress": event_progress(progress, undisposed),
        "audience": audience.to_json(),
        "via": "linked",
    });
    crate::write::emit_event(conn, &event).await?;
    Ok(())
}

#[cfg(test)]
#[path = "plan_write_tests.rs"]
mod tests;
