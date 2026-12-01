//! MG3 — `permission.request` kind `scope`: 자동 진행이 켜진 스레드에서 계획 관리자가 「이 범위 안 머지」 카드를 청한다.
//!
//! 여기서는 **청하기**만 한다(거절 판정과 카드에 실을 값). 줄은 소유자가 카드를 누를 때 선다([`crate::core::merge_scope`]).
//! 카드에 싣는 값(횟수·기한·회차·끝점)은 에이전트 인자가 아니라 계획판 행에서만 읽는다 — 인자로 받는 것은 저장소 이름과 이유뿐이다.
use super::tools::err;
use crate::core::merge_scope as ms;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

/// 줄에 적는 base — 이 판은 기본 브랜치 이름을 고정한다(다른 base 를 청하는 인자는 없다).
pub const DEFAULT_BASE: &str = "main";
/// 카드 선택지 id — 줄의 `limits` 열쇠이기도 하다.
pub const APPROVE: &str = "approve_scope";

/// 계획판 읽기: 판 · 끝점 · 켠 시각(ms) · 켤 때 고정한 범위.
const PLAN_SQL: &str = "select doc::text, auto_until, (extract(epoch from auto_at) * 1000)::bigint, \
       coalesce(auto_range, '{}'::jsonb)::text \
     from thread_plan where root_id = $1::uuid";

/// 이 갈래가 읽기 풀에서 더 읽는 칸 — homelab GRANT 와 같아야 한다.
pub const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan.root_id", "SELECT"),
    ("thread_plan.doc", "SELECT"),
    ("thread_plan.auto_until", "SELECT"),
    ("thread_plan.auto_at", "SELECT"),
    ("thread_plan.auto_range", "SELECT"),
];

/// 받아들여진 청 — 카드와 줄에 고정할 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    /// `repo:owner/name`.
    pub scope: String,
    pub uses: i64,
    /// 자동 진행 회차(켠 시각 ISO).
    pub auto_at: String,
    pub auto_until: String,
    /// 줄 기한 ISO — 켠 시각 + [`ms::MAX_DAYS`]일.
    pub until: String,
}

/// 계획판 행에서 읽은 것.
#[derive(Debug)]
pub struct PlanRow<'a> {
    pub doc: &'a Value,
    pub auto_until: Option<&'a str>,
    pub auto_at_ms: Option<i64>,
    pub range_steps: usize,
}

/// 순수 판정 — 차례: 스위치 → 저장소 꼴 → 허용 owner → 자동 진행 → 관리자 → 범위·기한.
pub fn decide(
    mode: ms::Mode,
    owners: &ms::Owners,
    repo: &str,
    me: &str,
    plan: Option<&PlanRow<'_>>,
    now_ms: i64,
) -> Result<Ready, &'static str> {
    if mode == ms::Mode::Off {
        return Err("scope_off");
    }
    let Some(scope) = ms::exact_scope(repo) else {
        return Err("bad_repo");
    };
    if !owners.allows(&scope) {
        return Err("owner_not_allowed");
    }
    let Some(p) = plan else {
        return Err("auto_off");
    };
    let (Some(until_node), Some(at)) = (p.auto_until.filter(|u| !u.is_empty()), p.auto_at_ms)
    else {
        return Err("auto_off");
    };
    if p.doc.get("managerId").and_then(Value::as_str) != Some(me) {
        return Err("not_manager");
    }
    let Some(uses) = ms::uses_for(p.range_steps) else {
        return Err("empty_range");
    };
    let until = at + ms::MAX_DAYS * 86_400_000;
    if until <= now_ms {
        return Err("auto_expired");
    }
    Ok(Ready {
        scope,
        uses,
        auto_at: crate::core::msg_post::iso_ms(at),
        auto_until: until_node.to_owned(),
        until: crate::core::msg_post::iso_ms(until),
    })
}

pub fn refusal(code: &'static str) -> String {
    err(code, refusal_message(code))
}

/// 거절 문구 — 청할 때(MCP)와 누를 때([`crate::core::decide_scope`])가 같은 글을 쓴다.
pub fn refusal_message(code: &str) -> &'static str {
    match code {
        "scope_off" => "scope requests are switched off on this server",
        "bad_repo" => "repo must be one exact <owner>/<name> — owner/* is not taken",
        "owner_not_allowed" => "this repository's owner is not on the scope allow list",
        "auto_off" => {
            "auto progress is not on in this thread — a scope is requested only while it is on"
        }
        "not_manager" => "only the plan manager of this thread can request a scope",
        "empty_range" => "the auto progress range has no steps",
        "auto_expired" => {
            "this auto progress run is older than the scope limit — turn it on again first"
        }
        _ => "scope request is not accepted",
    }
}

/// 읽기 풀로 판정한다. `None` 은 DB 오류·읽기 칸 없음(답하지 않는다).
pub async fn check(
    read: &PgPool,
    me: &str,
    repo: &str,
    thread: &str,
    now_ms: i64,
) -> Option<Result<Ready, &'static str>> {
    let mode = ms::mode();
    let owners = ms::Owners::from_env();
    // 스위치·저장소·owner 거절은 DB 를 읽기 전에 낸다(꺼진 운영에는 읽기 칸이 없을 수 있다).
    if let Err(c) = decide(mode, &owners, repo, me, None, now_ms)
        && c != "auto_off"
    {
        return Some(Err(c));
    }
    if !crate::write::missing_in(read, READ_PRIVILEGES, &[])
        .await
        .ok()?
        .is_empty()
    {
        return None;
    }
    let row: Option<(String, Option<String>, Option<i64>, String)> = sqlx::query_as(PLAN_SQL)
        .bind(thread)
        .fetch_optional(read)
        .await
        .ok()?;
    let Some((doc, auto_until, at, range)) = row else {
        return Some(Err("auto_off"));
    };
    let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
    let range_steps = serde_json::from_str::<Map<String, Value>>(&range)
        .map(|m| m.len())
        .unwrap_or(0);
    let plan = PlanRow {
        doc: &doc,
        auto_until: auto_until.as_deref(),
        auto_at_ms: at,
        range_steps,
    };
    Some(decide(mode, &owners, repo, me, Some(&plan), now_ms))
}

/// 카드에 보이는 한 줄.
pub fn target_line(r: &Ready) -> String {
    let short = r.scope.strip_prefix("repo:").unwrap_or(&r.scope);
    format!(
        "범위 안 머지 `{short}` — 자동 진행 끝점 {}까지 · 최대 {}회 · {} 기한 · 게이트 {} · base {DEFAULT_BASE}",
        r.auto_until,
        r.uses,
        r.until,
        ms::DEFAULT_GATES.join(", "),
    )
}

pub fn card_body(agent_handle: &str, r: &Ready, reason: &str) -> String {
    format!(
        "권한 요청 · {agent_handle}\n{}\n이유: {}",
        target_line(r),
        crate::core::permission_card::one_line_reason(reason)
    )
}

/// 줄의 `limits` — 카드에 실은 값과 누를 때 다시 지은 값이 글자까지 같아야 줄이 선다.
pub fn limits_json(r: &Ready, thread: &str) -> Value {
    ms::Limits {
        until: &r.until,
        uses: r.uses,
        thread,
        auto_at: &r.auto_at,
        auto_until: &r.auto_until,
        gates: ms::DEFAULT_GATES,
        base: DEFAULT_BASE,
    }
    .json()
}

/// 카드 meta `permissionRequest`. 요청 id 는 카드 tx 의 훅이 채운다. 위임장 칩은 싣지 않는다 — 줄이 설 위임장은 누를 때 계획판에서 읽는다.
pub fn request_meta(
    agent_id: &str,
    owner: Option<&str>,
    r: &Ready,
    thread: &str,
    reason: &str,
    requested_at: &str,
    expires_at: &str,
) -> Value {
    let limits = limits_json(r, thread);
    json!({
        "requestId": "",
        "agentId": agent_id,
        "ownerAccountId": owner,
        "kind": "scope",
        "target": r.scope.strip_prefix("repo:").unwrap_or(&r.scope),
        "channelId": Value::Null,
        "threadRootId": thread,
        "warnings": [],
        "reason": crate::core::permission_card::one_line_reason(reason),
        "line": { "cap": "merge", "scope": r.scope, "limits": { APPROVE: limits } },
        "bodyTargetLine": target_line(r),
        "requestedAt": requested_at,
        "expiresAt": expires_at,
    })
}

/// 카드 글의 ask meta — 선택지는 [이 범위 안 머지 허락]·[거절] 둘뿐이고 추천 표시는 두지 않는다.
pub fn card_meta(permission_request: Value) -> Map<String, Value> {
    let mut m = crate::core::permission_card::merge_card_meta(permission_request, false);
    if let Some(Value::Object(ask)) = m.get_mut("ask") {
        ask.insert(
            "options".into(),
            json!([
                { "id": APPROVE, "label": "이 범위 안 머지 허락" },
                { "id": "deny", "label": "거절" },
            ]),
        );
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "11111111-1111-1111-1111-111111111111";
    const DAY: i64 = 86_400_000;

    fn plan<'a>(doc: &'a Value, until: Option<&'a str>, at: Option<i64>, n: usize) -> PlanRow<'a> {
        PlanRow {
            doc,
            auto_until: until,
            auto_at_ms: at,
            range_steps: n,
        }
    }

    #[test]
    fn refusals_come_in_order() {
        let owners = ms::Owners::parse(Some("acme"));
        let doc = json!({ "managerId": ME });
        let on = plan(&doc, Some("s3"), Some(0), 3);
        let d = |mode, owners: &ms::Owners, repo, me, p: Option<&PlanRow<'_>>, now| {
            decide(mode, owners, repo, me, p, now)
        };
        assert_eq!(
            d(ms::Mode::Off, &owners, "acme/web", ME, Some(&on), 1),
            Err("scope_off")
        );
        for repo in ["acme/*", "acme", "*/web"] {
            assert_eq!(
                d(ms::Mode::Shadow, &owners, repo, ME, Some(&on), 1),
                Err("bad_repo"),
                "{repo}"
            );
        }
        assert_eq!(
            d(ms::Mode::Shadow, &owners, "other/web", ME, Some(&on), 1),
            Err("owner_not_allowed")
        );
        assert_eq!(
            d(
                ms::Mode::Shadow,
                &ms::Owners::default(),
                "acme/web",
                ME,
                Some(&on),
                1
            ),
            Err("owner_not_allowed")
        );
        assert_eq!(
            d(ms::Mode::Shadow, &owners, "acme/web", ME, None, 1),
            Err("auto_off")
        );
        let off = plan(&doc, None, None, 3);
        assert_eq!(
            d(ms::Mode::Shadow, &owners, "acme/web", ME, Some(&off), 1),
            Err("auto_off")
        );
        let other = json!({ "managerId": "22222222-2222-2222-2222-222222222222" });
        let not_mine = plan(&other, Some("s3"), Some(0), 3);
        assert_eq!(
            d(
                ms::Mode::Shadow,
                &owners,
                "acme/web",
                ME,
                Some(&not_mine),
                1
            ),
            Err("not_manager")
        );
        let empty = plan(&doc, Some("s3"), Some(0), 0);
        assert_eq!(
            d(ms::Mode::Shadow, &owners, "acme/web", ME, Some(&empty), 1),
            Err("empty_range")
        );
        assert_eq!(
            d(
                ms::Mode::Shadow,
                &owners,
                "acme/web",
                ME,
                Some(&on),
                7 * DAY
            ),
            Err("auto_expired")
        );
    }

    #[test]
    fn ready_is_filled_from_the_plan_row_only() {
        let owners = ms::Owners::parse(Some("acme"));
        let doc = json!({ "managerId": ME });
        let on = plan(&doc, Some("s3"), Some(0), 30);
        let r = decide(ms::Mode::Shadow, &owners, " Acme/Web ", ME, Some(&on), DAY).unwrap();
        assert_eq!(r.scope, "repo:acme/web");
        assert_eq!(r.uses, ms::MAX_USES);
        assert_eq!(r.auto_at, "1970-01-01T00:00:00.000Z");
        assert_eq!(r.until, "1970-01-08T00:00:00.000Z");
        assert_eq!(r.auto_until, "s3");
        let m = request_meta(ME, Some(ME), &r, "t", "r", "t0", "t1");
        assert_eq!(m["kind"], json!("scope"));
        assert_eq!(m["target"], json!("acme/web"));
        let l = &m["line"]["limits"][APPROVE];
        assert_eq!(l["thread"], json!("t"));
        assert_eq!(l["uses"], json!(40));
        assert_eq!(l["base"], json!(DEFAULT_BASE));
        assert!(l.get("ciOverride").is_none());
        assert!(m.get("mandateId").is_none());
        let card = card_meta(m);
        let ids: Vec<&str> = card["ask"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [APPROVE, "deny"]);
        assert!(
            card["ask"]["options"]
                .as_array()
                .unwrap()
                .iter()
                .all(|o| o.get("recommended").is_none())
        );
        assert!(card_body("@a", &r, "r").contains("최대 40회"));
    }
}
