//! S5.3 C3b — grant 읽기 줄. 러너·오퍼레이터가 턴마다 읽는 두 라우트를 TS `permissionRequestRoutes.ts` 와 같은 응답으로 낸다.
//!
//! - `GET /agent/tool-allows?channelId=&cause=` → `{ rules, reach }`
//! - `GET /agent/command-grants?channelId=&threadRootId=` → `{ grants }`
//!
//! 약속:
//! - **읽기만 한다.** 읽기 풀만 쓰므로 새 GRANT 가 없다. `POST /agent/command-grants/match` 는 grant 를 **쓴다**(`use_count`·`used_at`·
//!   `bound_cwd` UPDATE + 감사 INSERT) — 읽기 풀인 이 줄이 아니라 쓰기 풀의 `command_match.rs`(C3b B1)가 맡는다.
//! - 문장은 TS 정본(`TOOL_ALLOWS_SQL`·`TOOL_REACH_SQL`·`MANDATE_TURN_LEASE_SQL`·`MANDATE_AGENT_CHANNEL_SQL`·`VALID_MANDATE_OWNER_SQL`·
//!   `MANDATE_LINES_STORED_SQL`·`COMMAND_GRANTS_SQL`)을 `golden/sql_fragments.json` 에서 읽는다.
//! - 규칙·명령 판정은 TS `validateToolRule`·`validateExactCommand` 를 TS 골든으로 고정한 `harkroom_proto::tool_rules` 를 쓴다.
//! - 위임장 줄을 준 사람이 소유자가 아니면 그 사람이 **지금도** 정할 수 있는지 3a 판정(잠그지 않음)으로 다시 본다(TS `mayDecideFor`).
//! - 오퍼레이터를 거친 에이전트만(사람·에이전트 PAT 는 403). 200 에만 `cache-control: no-store`(TS 와 같이 400·403 에는 없다).
use super::decide_core::may_decide_for_unlocked;
use super::decide_stage::{Use, pick};
use super::mcp::reads4::parse_tool_scope;
use super::msg_read::is_uuid;
use super::readiness::Gate;
use super::tool_work_judge::Read;
use crate::auth::{Account, Auth, RequireAccount};
use crate::directory::{form_pairs, internal, json_err};
use axum::extract::{RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use harkroom_proto::tool_rules::{
    ExactCommandVerdict, ToolRuleVerdict, validate_exact_command, validate_tool_rule,
};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

const FORBIDDEN: &str = "only an agent through its operator can do this";
const TOOL_BAD: &str = "channelId (uuid) is required";
const GRANTS_BAD: &str = "channelId and threadRootId (uuids) are required";
/// TS `MANDATE_IDLE_MS`(7일).
const MANDATE_IDLE_MS: i64 = 7 * 86_400_000;

fn frag(k: &str) -> &'static str {
    crate::core::channels::frag(k)
}

/// 골든을 감싼 문장들 — `'static` 이어야 sqlx 가 받는다(`reads4.rs` 와 같은 꼴).
struct Sql {
    lease: String,
    owner: String,
    lines: String,
    grants: String,
}

fn sql() -> &'static Sql {
    static S: std::sync::OnceLock<Sql> = std::sync::OnceLock::new();
    S.get_or_init(|| Sql {
        lease: format!(
            "select t.\"mandateId\"::text from ({}) t",
            frag("grant_mandate_turn_lease")
        ),
        owner: format!(
            "select t.owner::text from ({}) t",
            frag("grant_valid_mandate_owner")
        ),
        lines: format!(
            "select t.cap, t.scope, t.limits::text, t.\"agentIds\"::text[], t.\"grantedBy\"::text, t.id::text from ({}) t",
            frag("grant_mandate_lines_stored")
        ),
        // 행 순서는 TS 문장의 `order by created_at` 그대로(`rows_sql`), `expiresAt` 은 toISOString 꼴.
        grants: crate::core::channels::rows_sql(frag("grant_command_grants"), &["expiresAt"]),
    })
}

/// TS `req.account.kind !== 'agent' || !req.operator` 의 반대.
pub fn through_operator(me: &Account, auth: &Auth) -> bool {
    me.kind == "agent" && auth.operator.is_some()
}

/// zod `z.object({...}).safeParse(req.query)` — 적은 키만 본다. 같은 키가 둘이면(fastify 가 배열로 읽음) 실패, 모르는 키는 버린다.
/// `required` 는 꼭 있어야 하는 키, `optional` 은 있으면 uuid 여야 하는 키. 값은 같은 순서로 돌려준다.
pub fn parse_query(
    raw: Option<&str>,
    required: &[&str],
    optional: &[&str],
) -> Option<Vec<Option<String>>> {
    let keys: Vec<&str> = required.iter().chain(optional).copied().collect();
    let mut vals: Vec<Option<String>> = vec![None; keys.len()];
    let mut seen = vec![0u8; keys.len()];
    for (k, v) in form_pairs(raw.unwrap_or("")) {
        if let Some(i) = keys.iter().position(|x| *x == k) {
            seen[i] = seen[i].saturating_add(1);
            vals[i] = Some(v);
        }
    }
    if seen.iter().any(|n| *n > 1) {
        return None;
    }
    for (i, v) in vals.iter().enumerate() {
        match v {
            None if i < required.len() => return None,
            Some(s) if !is_uuid(s) => return None,
            _ => {}
        }
    }
    Some(vals)
}

/// TS `v.ok && v.rule === rule`.
pub fn canonical_rule(rule: &str) -> bool {
    matches!(validate_tool_rule(rule), ToolRuleVerdict::Ok { rule: r, .. } if r == rule)
}

/// TS `v.ok && v.command === command`.
pub fn canonical_command(command: &str) -> bool {
    matches!(validate_exact_command(command), ExactCommandVerdict::Ok { command: c, .. } if c == command)
}

/// JS 기본 `Array.prototype.sort()` — UTF-16 코드 단위 순서. `Set` 처럼 겹침도 지운다.
pub fn js_sorted(set: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = set
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    v.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    v
}

/// `YYYY-MM-DDTHH:MM:SS(.mmm)Z` → 유닉스 밀리초. 서버가 적는 꼴(`toISOString`)만 받는다 — 다른 꼴은 `Date.parse` 의 NaN 처럼 None.
pub fn iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let ok_head = b.len() >= 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && *b.last()? == b'Z';
    if !ok_head {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let ms = match b.len() {
        20 => 0,
        24 if b[19] == b'.' => n(20..23)?,
        _ => return None,
    };
    let (y, mo, d, h, mi, se) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let days = crate::write::days_from_civil(y, mo, d);
    Some(days * 86_400_000 + ((h * 60 + mi) * 60 + se) * 1000 + ms)
}

/// 위임장 줄 하나의 `limits` 가 지금 이 턴에서 argv 에 실릴 수 있나(TS `mandateToolRulesFor` 의 세 조건).
/// - `uses` 키가 있으면 싣지 않는다(n번을 지킬 수 없음) · `turnCause` 는 이 턴의 원인과 같아야 · `until` 은 지금보다 뒤여야.
pub fn limits_allow(limits: &Value, cause: &str, now_ms: i64) -> bool {
    let Some(o) = limits.as_object() else {
        // TS `(l.limits ?? {})` — 객체가 아닌 값(배열·수)은 키가 없는 것과 같다. null 도 같다.
        return true;
    };
    if o.contains_key("uses") {
        return false;
    }
    if let Some(t) = o.get("turnCause")
        && t.as_str() != Some(cause)
    {
        return false;
    }
    if let Some(u) = o.get("until") {
        match u.as_str().and_then(iso_ms) {
            Some(at) if at > now_ms => {}
            _ => return false,
        }
    }
    true
}

pub(crate) fn ok_no_store(v: &Value) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        v.to_string(),
    )
        .into_response()
}

/// 이 요청의 「지금」 — TS 가 한 요청에서 `new Date()` 하나를 여러 문장에 쓰는 것처럼 한 값을 돌려 쓴다.
struct Now {
    txt: String,
    ms: i64,
    idle_cutoff: String,
}

async fn now(pool: &PgPool) -> sqlx::Result<Now> {
    let (txt, ms, idle_cutoff): (String, f64, String) = sqlx::query_as(
        "select to_char(t at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
                floor(extract(epoch from t) * 1000)::float8, \
                to_char((t - make_interval(secs => $1::float8 / 1000)) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
           from (select date_trunc('milliseconds', clock_timestamp()) as t) n",
    )
    .bind(MANDATE_IDLE_MS as f64)
    .fetch_one(pool)
    .await?;
    Ok(Now {
        txt,
        ms: ms as i64,
        idle_cutoff,
    })
}

/// 누구의 도구 허가를 읽나.
enum TurnOf {
    /// 가르지 않는다(스위치 꺼짐).
    Any,
    /// 이 턴을 시킨 사람의 줄만. `None` 은 모름 — 맞는 줄이 없다.
    Principal(Option<String>),
    /// 가르는데 그 칸을 아직 확인하지 못했다 — 맞는 줄이 없다.
    Waiting,
}

/// `grant_tool_allows`·`grant_tool_reach` 의 가르지 않는 판 — 위치가 적힌 줄은 뺀다.
fn any_sql() -> &'static (String, String) {
    static S: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        use super::grant_key::anywhere;
        (
            anywhere(frag("grant_tool_allows")),
            anywhere(frag("grant_tool_reach")),
        )
    })
}

/// [`any_sql`]·[`principal_sql`] 의 첫째에 줄의 id 를 더한 판.
fn with_ids(principal: bool) -> &'static str {
    static S: std::sync::OnceLock<[String; 2]> = std::sync::OnceLock::new();
    let both = S.get_or_init(|| {
        [any_sql(), principal_sql()].map(|s| {
            super::approval_line::swap(
                &s.0,
                "select scope from account_grant",
                "select scope, id::text from account_grant",
            )
        })
    });
    &both[usize::from(principal)]
}

/// `grant_tool_allows`·`grant_tool_reach` 의 시킨 사람 판.
fn principal_sql() -> &'static (String, String) {
    static S: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        use super::grant_key::matching;
        (
            matching(frag("grant_tool_allows"), 5),
            matching(frag("grant_tool_reach"), 3),
        )
    })
}

/// 채널 허가 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Week {
    pub rule: String,
    /// 청했을 때만 읽는다.
    pub id: Option<String>,
}

/// TS `toolAllowsFor` — 이 채널에서 받은 살아 있는 allow 규칙(정규형만). `ids` 면 줄의 id 도 읽는다.
async fn tool_allows_for(
    pool: &PgPool,
    agent: &str,
    channel: &str,
    n: &Now,
    turn: &TurnOf,
    ids: bool,
) -> sqlx::Result<Vec<Week>> {
    let prefix = format!("tool:{channel}:");
    let mut q = sqlx::query(match turn {
        TurnOf::Waiting => return Ok(vec![]),
        TurnOf::Any if ids => pick(agent, with_ids(false), Use::OwnerOnly),
        TurnOf::Principal(_) if ids => pick(agent, with_ids(true), Use::Principal),
        TurnOf::Any => pick(agent, any_sql().0.as_str(), Use::OwnerOnly),
        TurnOf::Principal(_) => pick(agent, principal_sql().0.as_str(), Use::Principal),
    })
    .bind(agent)
    .bind(&prefix)
    .bind(&n.txt)
    .bind(channel);
    if let TurnOf::Principal(p) = turn {
        q = q.bind(p.as_deref());
    }
    let mut rows: Vec<(String, Option<String>)> = Vec::new();
    for r in q.fetch_all(pool).await? {
        let id = if ids { Some(r.try_get(1)?) } else { None };
        rows.push((r.try_get(0)?, id));
    }
    let scopes = rows.iter().map(|r| r.0.clone()).collect();
    let still: BTreeSet<String> = super::grant_place::still_anywhere(pool, agent, scopes)
        .await?
        .into_iter()
        .collect();
    Ok(rows
        .into_iter()
        .filter(|(scope, _)| still.contains(scope))
        .filter_map(|(scope, id)| {
            let rule = scope.get(prefix.len()..)?.to_owned();
            canonical_rule(&rule).then_some(Week { rule, id })
        })
        .collect())
}

/// TS `toolReachFor` — 모든 채널의 합.
async fn tool_reach_for(
    pool: &PgPool,
    agent: &str,
    n: &Now,
    turn: &TurnOf,
) -> sqlx::Result<Vec<String>> {
    let mut q = sqlx::query_as(match turn {
        TurnOf::Waiting => return Ok(vec![]),
        TurnOf::Any => pick(agent, any_sql().1.as_str(), Use::OwnerOnly),
        TurnOf::Principal(_) => pick(agent, principal_sql().1.as_str(), Use::Principal),
    })
    .bind(agent)
    .bind(&n.txt);
    if let TurnOf::Principal(p) = turn {
        q = q.bind(p.as_deref());
    }
    let rows: Vec<(String,)> = q.fetch_all(pool).await?;
    let scopes = rows.into_iter().map(|r| r.0).collect();
    Ok(super::grant_place::still_anywhere(pool, agent, scopes)
        .await?
        .into_iter()
        .filter_map(|scope| {
            let (_, rule) = parse_tool_scope(&scope)?;
            canonical_rule(rule).then(|| rule.to_owned())
        })
        .collect())
}

/// 위임장 저장 줄 한 행 — cap · scope · limits(jsonb 글자) · agentIds · grantedBy · id.
type LineRow = (
    String,
    String,
    Option<String>,
    Option<Vec<String>>,
    String,
    String,
);

/// 이 턴에 통하는 위임장 도구 줄 하나.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line {
    pub rule: String,
    pub id: String,
    pub limits: Value,
}

/// TS `mandateToolRulesFor` — 이 턴(원인 글)의 임대가 가리키는 위임장의 저장된 tool 줄. 일로 찾는 판정([`super::tool_work_judge`])이
/// 켜져 있으면(`judged`) 위임장을 그 판정에서 받고, 닫혔거나 읽지 못했으면 줄이 없다.
async fn mandate_tool_rules_for(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    channel: &str,
    cause: &str,
    n: &Now,
    judged: Option<&Read>,
) -> sqlx::Result<Vec<Line>> {
    if let Some(r) = judged {
        let Some(m) = &r.judged.mandate else {
            return Ok(vec![]);
        };
        return tool_lines_of(pool, m, judged, agent, operator, channel, cause, n).await;
    }
    let lease: Option<(Option<String>,)> = sqlx::query_as(sql().lease.as_str())
        .bind(agent)
        .bind(cause)
        .bind(operator)
        .bind(channel)
        .bind(&n.txt)
        .fetch_optional(pool)
        .await?;
    let Some((Some(mandate),)) = lease else {
        return Ok(vec![]);
    };
    tool_lines_of(pool, &mandate, None, agent, operator, channel, cause, n).await
}

/// 위임장 `mandate` 의 저장된 tool 줄 가운데 이 턴에 실을 것. 위임장이 유효하고, 턴과 같은 채널이고, 에이전트의 주인이 위임장 주인일 때만.
/// `judged` 가 줄 하나를 짚었으면([`super::tool_work_judge::Judged::only`]) 그 줄만 본다 — 조건은 같다.
#[allow(clippy::too_many_arguments)]
async fn tool_lines_of(
    pool: &PgPool,
    mandate: &str,
    judged: Option<&Read>,
    agent: &str,
    operator: &str,
    channel: &str,
    cause: &str,
    n: &Now,
) -> sqlx::Result<Vec<Line>> {
    let owner: Option<(String,)> = sqlx::query_as(sql().owner.as_str())
        .bind(mandate)
        .bind(&n.idle_cutoff)
        .fetch_optional(pool)
        .await?;
    let Some((owner,)) = owner else {
        return Ok(vec![]);
    };
    let same = sqlx::query(frag("grant_mandate_agent_channel"))
        .bind(mandate)
        .bind(agent)
        .bind(channel)
        .fetch_optional(pool)
        .await?;
    if same.is_none() {
        return Ok(vec![]);
    }
    // 저장된 줄(회수 제외)만 — 상시 줄(readOnly)은 grant 라 `toolAllowsFor` 가 이미 준다(TS 는 `l.readOnly` 로 건너뛴다).
    let lines: Vec<LineRow> = sqlx::query_as(sql().lines.as_str())
        .bind(mandate)
        .fetch_all(pool)
        .await?;
    // 단계로 정하는 에이전트면 소유자가 아닌 사람이 준 줄은 그 사람이 시킨 턴에만 싣는다.
    let asker =
        if super::decide_stage::gate(agent) == Gate::Open && lines.iter().any(|l| l.4 != owner) {
            match judged {
                Some(r) => r.asker.clone(),
                None => {
                    super::grant_key::turn_principal(
                        pool,
                        super::grant_key::Kind::Tool,
                        agent,
                        Some(cause),
                        Some(operator),
                    )
                    .await?
                }
            }
        } else {
            None
        };
    let only = judged.and_then(|r| r.judged.only.as_deref());
    let mut still: HashMap<(String, i16), bool> = HashMap::new();
    let mut out = Vec::new();
    for (cap, scope, limits, agent_ids, granted_by, id) in lines {
        if cap != "tool" || only.is_some_and(|o| o != id) {
            continue;
        }
        if let Some(ids) = &agent_ids
            && !ids.iter().any(|a| a == agent)
        {
            continue;
        }
        let limits: Value = limits
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        // C-3: 소유자가 아닌 사람이 준 줄은 그 사람이 지금도 이 채널에서 정할 수 있을 때만.
        if granted_by != owner {
            let stage = super::decide_stage::line_stage(&limits);
            let key = (granted_by, stage);
            let ok = match still.get(&key) {
                Some(v) => *v,
                None => {
                    let mut conn = pool.acquire().await?;
                    let v = may_decide_for_unlocked(
                        &mut conn,
                        agent,
                        &key.0,
                        Some(channel),
                        super::decide_stage::Need::card(stage, asker.as_deref()),
                    )
                    .await?
                    .ok
                    .is_some();
                    still.insert(key, v);
                    v
                }
            };
            if !ok {
                continue;
            }
        }
        if !limits_allow(&limits, cause, n.ms) {
            continue;
        }
        // 이미 준 상시 줄 — 더는 통하지 않는 규칙은 채널 허가와 함께 닫는다. 한 턴에 묶인 줄은 그대로다 — 켜기 전에 선
        // 카드를 켠 뒤에 [이번 턴만]으로 눌러도 생기며, 사람이 그 규칙을 보고 눌렀고 그 턴에서만 통한다.
        if limits.get("turnCause").is_none() && !super::grant_place::stands(agent, &scope) {
            continue;
        }
        if canonical_rule(&scope) {
            out.push(Line {
                rule: scope,
                id,
                limits,
            });
        }
    }
    Ok(out)
}

/// 이 턴에 통하는 도구 허가.
pub(crate) struct TurnTools {
    pub weeks: Vec<Week>,
    pub lines: Vec<Line>,
    /// 사람에게서 이어진 턴인가. 그 판정이 꺼져 있으면 `None`.
    pub person: Option<bool>,
    now: Now,
    turn: TurnOf,
}

impl TurnTools {
    /// 7일 허가를 가를 때의 시킨 사람.
    pub fn asker(&self) -> Option<&str> {
        match &self.turn {
            TurnOf::Principal(p) => p.as_deref(),
            _ => None,
        }
    }
}

/// 이 턴의 채널 허가와 위임장 줄. 턴에 싣는 규칙([`tool_allows`])과 실행 직전의 판정([`super::command_judge`])이 같이 쓴다.
/// 둘째는 `ids` 를 켜서 부른다 — 줄의 id 를 읽고, 턴에 실은 수를 재는 측정은 적지 않는다.
pub(crate) async fn turn_tools(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    channel: &str,
    cause: Option<&str>,
    ids: bool,
) -> sqlx::Result<TurnTools> {
    let n = now(pool).await?;
    // 일로 찾는 판정이 켜져 있으면 이 턴의 값을 여기서 한 번만 읽는다 — 아래는 모두 이 값을 쓴다.
    let asked = super::tool_work_judge::Turn {
        agent,
        operator,
        channel,
        cause,
    };
    let judged = super::tool_work_judge::read(asked).await;
    let turn = match super::grant_key::gate(agent) {
        Gate::Off => TurnOf::Any,
        Gate::Waiting => TurnOf::Waiting,
        Gate::Open => TurnOf::Principal(match &judged {
            Some(r) => r.asker.clone(),
            None => {
                super::grant_key::turn_principal(
                    pool,
                    super::grant_key::Kind::Tool,
                    agent,
                    cause,
                    Some(operator),
                )
                .await?
            }
        }),
    };
    let mut granted = tool_allows_for(pool, agent, channel, &n, &turn, ids).await?;
    // 채널 허가는 사람에게서 이어진 턴에만 싣는다. `reach` 는 그대로다 — 모든 채널 규칙의 합이고, 러너의 hook 이 `rules` 밖의 것을 막는다.
    if let Some(r) = &judged {
        let withheld = if r.starter.is_person() {
            0
        } else {
            granted.len()
        };
        if withheld > 0 {
            granted.clear();
        }
        if !ids {
            r.record_grants(asked, withheld);
        }
    }
    let lines = match cause {
        Some(cause) => {
            let lines =
                mandate_tool_rules_for(pool, agent, operator, channel, cause, &n, judged.as_ref())
                    .await;
            match &judged {
                Some(r) => {
                    // 줄을 못 읽으면 줄 없이 답한다 — 채널 허가까지 막지 않는다.
                    if let Err(e) = &lines {
                        eprintln!("tool work: lines not read ({})", crate::db_trace::kind(e));
                    }
                    let lines = lines.ok();
                    if !ids {
                        let distinct = |l: &Vec<Line>| {
                            l.iter().map(|l| &l.rule).collect::<BTreeSet<_>>().len()
                        };
                        r.record_lines(asked, lines.as_ref().map(distinct));
                    }
                    lines.unwrap_or_default()
                }
                None => lines?,
            }
        }
        None => vec![],
    };
    Ok(TurnTools {
        weeks: granted,
        lines,
        person: judged.as_ref().map(|r| r.starter.is_person()),
        now: n,
        turn,
    })
}

/// `GET /agent/tool-allows`.
pub async fn tool_allows(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(q) = parse_query(raw.as_deref(), &["channelId"], &["cause"]) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", TOOL_BAD);
    };
    let channel = q[0].as_deref().unwrap_or_default();
    let operator = auth
        .operator
        .as_ref()
        .map(|o| o.id.as_str())
        .unwrap_or_default();
    let run = async {
        let t = turn_tools(&pool, &me.id, operator, channel, q[1].as_deref(), false).await?;
        let lines: BTreeSet<String> = t.lines.into_iter().map(|l| l.rule).collect();
        let granted = t.weeks.into_iter().map(|w| w.rule);
        let reach = tool_reach_for(&pool, &me.id, &t.now, &t.turn).await?;
        let rules = js_sorted(granted.chain(lines.iter().cloned()));
        let reach = js_sorted(reach.into_iter().chain(lines));
        Ok::<_, sqlx::Error>(json!({ "rules": rules, "reach": reach }))
    };
    match run.await {
        Ok(v) => ok_no_store(&v),
        Err(e) => internal(e),
    }
}

/// `GET /agent/command-grants`.
pub async fn command_grants(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(q) = parse_query(raw.as_deref(), &["channelId", "threadRootId"], &[]) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", GRANTS_BAD);
    };
    let run = async {
        let n = now(&pool).await?;
        let text: String =
            sqlx::query_scalar(pick(&me.id, sql().grants.as_str(), Use::CommandList))
                .bind(&me.id)
                .bind(q[0].as_deref())
                .bind(q[1].as_deref())
                .bind(&n.txt)
                .fetch_one(&*pool)
                .await?;
        Ok::<_, sqlx::Error>(text)
    };
    let text = match run.await {
        Ok(t) => t,
        Err(e) => return internal(e),
    };
    let rows: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    let mut grants = Vec::new();
    for r in rows {
        let command = r["command"].as_str().unwrap_or_default();
        if !canonical_command(command) {
            continue;
        }
        grants.push(format!(
            "{{\"id\":{},\"command\":{},\"singleUse\":{},\"expiresAt\":{}}}",
            r["id"], r["command"], r["singleUse"], r["expiresAt"]
        ));
    }
    let body = format!("{{\"grants\":[{}]}}", grants.join(","));
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

/// 코어 라우터에 합칠 줄 — 읽기 풀만 쓴다(`decide_check.rs` 와 같은 길: 인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/agent/tool-allows", tool_allows)
        .get("/agent/command-grants", command_grants)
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

    const C: &str = "1f8fad5b-d9cb-469f-a165-70867728950e";
    const T: &str = "2f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn query_like_zod() {
        let one = |raw: &str| parse_query(Some(raw), &["channelId"], &["cause"]);
        assert_eq!(
            one(&format!("channelId={C}")),
            Some(vec![Some(C.into()), None])
        );
        assert_eq!(
            one(&format!("channelId={C}&cause={T}&x=1")),
            Some(vec![Some(C.into()), Some(T.into())])
        );
        assert_eq!(one(""), None, "channelId 없음");
        assert_eq!(one(&format!("channelId={C}&cause=")), None, "빈 cause");
        assert_eq!(
            one(&format!("channelId={C}&channelId={C}")),
            None,
            "같은 키 둘"
        );
        assert_eq!(
            parse_query(
                Some(&format!("channelId={C}")),
                &["channelId", "threadRootId"],
                &[]
            ),
            None
        );
    }

    #[test]
    fn limits_follow_ts() {
        let now = iso_ms("2026-11-16T06:00:00.000Z").unwrap();
        assert!(limits_allow(&json!({}), "c", now));
        assert!(limits_allow(&Value::Null, "c", now));
        assert!(!limits_allow(&json!({ "uses": 1 }), "c", now));
        assert!(
            !limits_allow(&json!({ "uses": null }), "c", now),
            "키만 있어도"
        );
        assert!(limits_allow(&json!({ "turnCause": "c" }), "c", now));
        assert!(!limits_allow(&json!({ "turnCause": "d" }), "c", now));
        assert!(limits_allow(
            &json!({ "until": "2026-11-16T06:00:00.001Z" }),
            "c",
            now
        ));
        assert!(!limits_allow(
            &json!({ "until": "2026-11-16T06:00:00.000Z" }),
            "c",
            now
        ));
        assert!(!limits_allow(&json!({ "until": "x" }), "c", now));
        assert!(!limits_allow(&json!({ "until": null }), "c", now));
    }

    #[test]
    fn iso_round() {
        assert_eq!(iso_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(iso_ms("1970-01-01T00:00:01Z"), Some(1000));
        assert_eq!(iso_ms("1970-01-01 00:00:01Z"), None);
    }

    #[test]
    fn js_sort_is_utf16() {
        // U+FF61(BMP, 코드 단위 0xFF61) 은 U+1F600(서로게이트 0xD83D…) 보다 UTF-16 으로는 뒤, UTF-8 로는 앞.
        let v = js_sorted([
            "\u{FF61}".to_string(),
            "\u{1F600}".to_string(),
            "a".into(),
            "a".into(),
        ]);
        assert_eq!(
            v,
            vec!["a".to_string(), "\u{1F600}".into(), "\u{FF61}".into()]
        );
    }
}
