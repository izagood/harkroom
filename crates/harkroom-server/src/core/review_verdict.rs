//! MG1 — 검토 판정 기록. 검토 게이트(security 등)의 OK/막음을 채팅 글이 아니라 서버 기록(`review_verdict`)으로 남긴다.
//! **이 모듈은 적고, 읽어서 「이어지는가」를 답할 뿐이다 — 머지 판정(`merge_checks`)은 이 모듈을 부르지 않는다.**
//!
//! 쓰는 길은 하나다: `POST /agent/review-verdicts`. 오퍼레이터가 가로채는 도구(`review.record`)가 gh 로 PR 을 읽고 부른다.
//! - 순서: 본문 규칙(413·415·깨진 JSON 400) → 인증 401 → 오퍼레이터로 선 에이전트 아님 403 `forbidden`
//!   → 본문 꼴 아님 400 `bad_request` → 임대(같은 에이전트·오퍼레이터, 만료·종료 아님) 아님 403 `lease_invalid`
//!   → 저장소 이름 꼴 아님 400 `bad_repo` → 임대의 에이전트가 그 게이트의 검토자 목록에 없음 403 `not_reviewer`
//!   → 그 저장소를 읽을 grant(`repo.read`·`repo.merge`) 없음 403 `not_granted` → 한 줄 적고 200.
//! - 검토자는 **임대의 `agent_id`** 로만 정한다(본문에 검토자 칸이 없다). 게이트별 검토자 계정 id 목록은 env
//!   [`GATES_ENV`] 다 — 없거나 꼴이 틀리면 아무도 적지 못한다(fail-closed). 모르는 게이트도 `not_reviewer` 다.
//! - head·diffId·base 는 오퍼레이터가 gh 로 읽어 채운 값이다. 에이전트가 도구에 낸 인자는 저장소·번호·게이트·판정뿐이다.
//! - 스위치 [`SWITCH_ENV`] 가 `shadow`·`on` 일 때만 `main.rs` 가 이 길을 붙인다. off(기본)면 길이 없다(404) — 표 권한도 보지 않는다.
//! - 덧쌓기만 한다. 세는 것은 (저장소, PR, 게이트)의 **마지막** 줄 하나이고([`latest`]), 유효 기한은 [`VALID_DAYS`] 일이다.
//! - 감사에는 id·번호·게이트·판정·head 만 적는다. PR 제목·본문·체크 이름·글은 싣지 않는다.
use super::msg_read::is_uuid;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use crate::write::{AuditEntry, record_audit};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 스위치 이름. `off`(기본)·`shadow`·`on`.
pub const SWITCH_ENV: &str = "HARKROOM_MERGE_SCOPE";
/// 게이트별 검토자 계정 id 목록. 꼴: `security=<uuid>,<uuid>;designer=<uuid>`.
pub const GATES_ENV: &str = "HARKROOM_REVIEW_GATES";
/// 판정 한 줄의 유효 기한(일).
pub const VALID_DAYS: i32 = 7;

/// 쓰기 풀에 있어야 하는 권한 — 임대 읽기·저장소 grant 판정(`pr_status_checks` 와 같다)·감사·판정 표.
/// 판정 표에는 INSERT·SELECT 만 준다(UPDATE·DELETE 는 주지 않는다 — 덧쌓기).
pub const REVIEW_VERDICT_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("audit_log", "INSERT"),
    ("review_verdict", "SELECT"),
    ("review_verdict", "INSERT"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
}

/// 스위치 값 읽기 — 모르는 값·빈 값은 off.
pub fn parse_mode(v: Option<&str>) -> Mode {
    match v.map(str::trim) {
        Some("shadow") => Mode::Shadow,
        Some("on") => Mode::On,
        _ => Mode::Off,
    }
}

pub fn mode() -> Mode {
    parse_mode(crate::env_once::get(&crate::env_once::MERGE_SCOPE))
}

fn gate_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

fn hex_ok(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 게이트 → 검토자 계정 id(소문자) 목록.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gates(Vec<(String, Vec<String>)>);

impl Gates {
    /// `security=<uuid>,<uuid>;designer=<uuid>`. **한 군데라도 꼴이 틀리면 통째로 빈 목록이다**(반쯤 읽은 설정으로 열지 않는다).
    pub fn parse(v: Option<&str>) -> Gates {
        let Some(v) = v.map(str::trim).filter(|s| !s.is_empty()) else {
            return Gates::default();
        };
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for part in v.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let Some((gate, ids)) = part.split_once('=') else {
                return Gates::default();
            };
            let gate = gate.trim();
            let ids: Vec<String> = ids
                .split(',')
                .map(|i| i.trim().to_ascii_lowercase())
                .collect();
            if !gate_ok(gate)
                || ids.is_empty()
                || ids.iter().any(|i| !is_uuid(i))
                || out.iter().any(|(g, _)| g == gate)
            {
                return Gates::default();
            }
            out.push((gate.to_owned(), ids));
        }
        Gates(out)
    }

    /// 지금 값 — DB(`workspace_profile.review_gates`, ⑤-a) 가 있으면 그것, 없으면 env. 요청마다 부른다(사본이라 DB 를 읽지 않는다).
    pub fn from_env() -> Gates {
        let snap = super::workspace_limits::snapshot();
        Gates::parse(super::workspace_limits::text_or_env(
            snap.ws.review_gates.as_deref(),
            crate::env_once::get(&crate::env_once::REVIEW_GATES),
        ))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 이 계정이 그 게이트의 검토자인가. 모르는 게이트는 거짓.
    pub fn allows(&self, gate: &str, account_id: &str) -> bool {
        let id = account_id.to_ascii_lowercase();
        self.0.iter().any(|(g, ids)| g == gate && ids.contains(&id))
    }
}

/// 오퍼레이터가 보낸 판정 한 줄(임대 칸 빼고).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub repo: String,
    pub number: i64,
    pub gate: String,
    pub verdict: String,
    pub head: String,
    pub diff_id: String,
    pub base_ref: String,
    pub base_sha: String,
}

const FORBIDDEN: &str = "only an agent through its operator can do this";
const BAD: &str =
    "leaseId, token, repo, number, gate, verdict, head, diffId, baseRef and baseSha are required";

fn s<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k)?.as_str()
}

/// 본문 꼴. 남는 키는 무시한다. 맞으면 (leaseId, token, 판정 줄).
fn parse(body: Option<&Value>) -> Option<(String, String, Input)> {
    let o = body?.as_object()?;
    let lease = s(o, "leaseId").filter(|l| is_uuid(l))?;
    let token = s(o, "token").filter(|t| (1..=200).contains(&t.encode_utf16().count()))?;
    let repo = s(o, "repo").filter(|r| (3..=201).contains(&r.len()))?;
    let number = o
        .get("number")?
        .as_i64()
        .filter(|n| (1..=999_999_999).contains(n))?;
    let gate = s(o, "gate").filter(|g| gate_ok(g))?;
    let verdict = s(o, "verdict").filter(|v| matches!(*v, "ok" | "block"))?;
    let head = s(o, "head").filter(|h| hex_ok(h, 40))?;
    let diff_id = s(o, "diffId").filter(|d| d.is_empty() || hex_ok(d, 64))?;
    let base_ref = s(o, "baseRef").filter(|b| {
        (1..=255).contains(&b.len()) && !b.chars().any(|c| c.is_control() || c.is_whitespace())
    })?;
    let base_sha = s(o, "baseSha").filter(|h| hex_ok(h, 40))?;
    Some((
        lease.to_owned(),
        token.to_owned(),
        Input {
            repo: repo.to_owned(),
            number,
            gate: gate.to_owned(),
            verdict: verdict.to_owned(),
            head: head.to_owned(),
            diff_id: diff_id.to_owned(),
            base_ref: base_ref.to_owned(),
            base_sha: base_sha.to_owned(),
        },
    ))
}

/// 적힌 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub id: String,
    pub repo: String,
    pub created_at: String,
}

/// 판정 한 줄 적기 — `Ok(Ok(_))` 적음, `Ok(Err(code))` 거절(감사는 이미 썼다).
pub async fn record(
    w: &PgPool,
    gates: &Gates,
    agent: &str,
    operator: &str,
    lease_id: &str,
    token: &str,
    input: &Input,
) -> sqlx::Result<Result<Recorded, &'static str>> {
    let now = super::merge_approval_peek::db_now(w).await?;
    let lease = super::lease_read::read_lease(w, lease_id, token, &now).await?;
    let lease_ok = lease.as_ref().is_some_and(|l| {
        l.agent_id == agent && l.operator_id.as_deref() == Some(operator) && !l.expired && !l.ended
    });
    let scope = super::merge_approval_peek::repo_scope(&input.repo);
    let number = input.number;
    let gate = input.gate.as_str();
    let deny = |code: &'static str| async move {
        record_audit(
            w,
            AuditEntry {
                action: "review.verdict.denied",
                actor_id: Some(agent),
                actor_handle: None,
                target: None,
                ip: None,
                detail: json!({ "number": number, "gate": gate, "code": code }),
            },
        )
        .await;
        Ok(Err(code))
    };
    if !lease_ok {
        return deny("lease_invalid").await;
    }
    // R2 C3 — 정리 회차 임대로는 열지 않는다.
    if let Some(l) = lease.as_ref()
        && super::lease_read::is_bg_round(w, &l.id).await?
    {
        return deny("bg_round_not_allowed").await;
    }
    let Some(scope) = scope else {
        return deny("bad_repo").await;
    };
    // 검토자는 임대의 에이전트다 — 본문이 고르지 못한다.
    if !gates.allows(gate, agent) {
        return deny("not_reviewer").await;
    }
    let channel = lease.as_ref().and_then(|l| l.channel_id.as_deref());
    let turn = lease.as_ref().map(|l| l.id.as_str());
    let readable = super::pr_status_checks::has_grant(w, "repo.read", agent, &scope, channel, turn)
        .await?
        || super::pr_status_checks::has_grant(w, "repo.merge", agent, &scope, channel, turn)
            .await?;
    if !readable {
        return deny("not_granted").await;
    }
    let repo = scope["repo:".len()..].to_owned();
    let (id, created_at): (String, String) = sqlx::query_as(
        "insert into review_verdict(repo, pr_number, head_sha, diff_id, base_ref, base_sha, gate, verdict, reviewer_id, lease_id) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9::uuid, $10::uuid) \
         returning id::text, to_char(created_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .bind(&repo)
    .bind(input.number)
    .bind(&input.head)
    .bind(&input.diff_id)
    .bind(&input.base_ref)
    .bind(&input.base_sha)
    .bind(&input.gate)
    .bind(&input.verdict)
    .bind(agent)
    .bind(lease_id)
    .fetch_one(w)
    .await?;
    record_audit(
        w,
        AuditEntry {
            action: "review.verdict.recorded",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(&scope),
            ip: None,
            detail: json!({
                "verdictId": id, "number": number, "gate": gate, "verdict": input.verdict,
                "head": input.head, "hasDiffId": !input.diff_id.is_empty(),
            }),
        },
    )
    .await;
    Ok(Ok(Recorded {
        id,
        repo,
        created_at,
    }))
}

/// (저장소, PR, 게이트)의 마지막 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    pub id: String,
    pub head: String,
    pub diff_id: String,
    pub base_ref: String,
    pub verdict: String,
    pub reviewer_id: String,
    /// 유효 기한([`VALID_DAYS`]) 안인가(DB 시계).
    pub fresh: bool,
}

/// 마지막 줄 하나. 같은 시각에 둘이 있으면 막음을 앞에 둔다(fail-closed).
pub async fn latest(
    pool: &PgPool,
    repo: &str,
    number: i64,
    gate: &str,
) -> sqlx::Result<Option<Latest>> {
    let row: Option<(String, String, String, String, String, String, bool)> = sqlx::query_as(
        "select id::text, head_sha, diff_id, base_ref, verdict, reviewer_id::text, \
                created_at > now() - make_interval(days => $4) \
         from review_verdict where repo = $1 and pr_number = $2 and gate = $3 \
         order by created_at desc, (verdict = 'block') desc limit 1",
    )
    .bind(repo.to_lowercase())
    .bind(number)
    .bind(gate)
    .bind(VALID_DAYS)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(id, head, diff_id, base_ref, verdict, reviewer_id, fresh)| Latest {
            id,
            head,
            diff_id,
            base_ref,
            verdict,
            reviewer_id,
            fresh,
        },
    ))
}

/// 판정이 무엇으로 이어졌나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    Head,
    DiffId,
}

impl Match {
    pub fn as_str(self) -> &'static str {
        match self {
            Match::Head => "head",
            Match::DiffId => "diffId",
        }
    }
}

/// 지금 PR 에 대한 그 게이트의 상태.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// 마지막 줄이 OK 이고 지금 PR 로 이어진다.
    Pass { id: String, by: Match },
    /// 게이트가 없는 것으로 본다. 까닭 코드: `none`·`expired`·`blocked`·`self_review`·`stale`.
    Missing(&'static str),
}

/// 지금 PR(오퍼레이터가 읽은 값).
#[derive(Debug, Clone, Copy)]
pub struct Now<'a> {
    pub head: &'a str,
    /// 빈 값 = 모름.
    pub diff_id: &'a str,
    pub base_ref: &'a str,
    /// 머지를 부른 에이전트.
    pub merger: &'a str,
    /// PR 을 만든 에이전트(알 수 있으면).
    pub author: Option<&'a str>,
}

/// 마지막 줄이 지금 PR 의 게이트를 채우는가(순수 판정 — 머지 판정이 쓸 자리, 이 판에서는 부르는 곳이 없다).
/// - 마지막 줄만 본다: 막음이면 앞선 OK 가 있어도 없는 것이다.
/// - 검토자가 머지를 부른 에이전트이거나 PR 을 만든 에이전트면 없는 것이다.
/// - 이어지는 조건: base 이름이 같고, 거기에 head 가 같거나 「diffId 가 양쪽 다 비지 않고 같다」. diffId 가 빈 값이면 head 만 본다.
///   base 이름이 다르면 head 가 같아도 잇지 않는다 — 대상 브랜치를 돌리면 같은 head 로도 머지될 변경이 달라진다.
pub fn standing(latest: Option<&Latest>, now: Now<'_>) -> Standing {
    let Some(l) = latest else {
        return Standing::Missing("none");
    };
    if !l.fresh {
        return Standing::Missing("expired");
    }
    if l.verdict != "ok" {
        return Standing::Missing("blocked");
    }
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if same(&l.reviewer_id, now.merger) || now.author.is_some_and(|a| same(&l.reviewer_id, a)) {
        return Standing::Missing("self_review");
    }
    if l.base_ref != now.base_ref {
        return Standing::Missing("stale");
    }
    if hex_ok(now.head, 40) && l.head == now.head {
        return Standing::Pass {
            id: l.id.clone(),
            by: Match::Head,
        };
    }
    if hex_ok(&l.diff_id, 64) && l.diff_id == now.diff_id {
        return Standing::Pass {
            id: l.id.clone(),
            by: Match::DiffId,
        };
    }
    Standing::Missing("stale")
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

#[derive(Clone)]
pub struct St {
    pub write: PgPool,
}

/// `POST /agent/review-verdicts`.
pub async fn route(
    State(st): State<Arc<St>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    let (agent, operator) = match (&me.kind[..], &auth.operator) {
        ("agent", Some(op)) => (me.id.clone(), op.id.clone()),
        _ => return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN),
    };
    let Some((lease_id, token, input)) = parse(parsed.as_ref()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    match record(
        &st.write,
        &Gates::from_env(),
        &agent,
        &operator,
        &lease_id,
        &token,
        &input,
    )
    .await
    {
        Err(e) => internal(e),
        Ok(Err(code)) => no_store(json_err(
            if code == "bad_repo" {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::FORBIDDEN
            },
            code,
            &format!("review verdict not recorded: {code}"),
        )),
        Ok(Ok(r)) => no_store(
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                json!({
                    "recorded": true, "id": r.id, "repo": r.repo, "number": input.number,
                    "gate": input.gate, "verdict": input.verdict, "head": input.head,
                    "diffId": input.diff_id, "baseRef": input.base_ref, "createdAt": r.created_at,
                })
                .to_string(),
            )
                .into_response(),
        ),
    }
}

/// 코어 라우터에 합칠 줄(인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    write: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<St>>::new()
        .post("/agent/review-verdicts", route)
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
        router: t.router.with_state(Arc::new(St { write })),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-2222-4333-8444-555555555555";
    const B: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    const C: &str = "99999999-8888-4777-8666-555555555555";

    #[test]
    fn switch_defaults_off() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("ON")), Mode::Off);
        assert_eq!(parse_mode(Some("true")), Mode::Off);
        assert_eq!(parse_mode(Some(" shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("on")), Mode::On);
    }

    #[test]
    fn gates_parse_is_all_or_nothing() {
        let g = Gates::parse(Some(&format!("security={A}, {B} ; designer={C}")));
        assert!(g.allows("security", A));
        assert!(g.allows("security", &B.to_uppercase()));
        assert!(!g.allows("security", C));
        assert!(g.allows("designer", C));
        assert!(!g.allows("qa", A), "모르는 게이트");
        for bad in [
            "",
            "security",
            "security=",
            "security=not-a-uuid",
            &format!("security={A};designer=nope"),
            &format!("Security={A}"),
            &format!("security={A};security={B}"),
            &format!("security={A},"),
        ] {
            let g = Gates::parse(Some(bad));
            assert!(g.is_empty(), "{bad}");
            assert!(!g.allows("security", A), "{bad}");
        }
        assert!(Gates::parse(None).is_empty());
    }

    fn body() -> Value {
        json!({
            "leaseId": "00000000-0000-4000-8000-000000000001", "token": "t", "repo": "o/r", "number": 7,
            "gate": "security", "verdict": "ok", "head": "a".repeat(40), "diffId": "b".repeat(64),
            "baseRef": "main", "baseSha": "c".repeat(40), "reviewerId": A, "extra": 1,
        })
    }

    #[test]
    fn body_shape() {
        let (_, _, i) = parse(Some(&body())).expect("ok");
        assert_eq!(
            (i.number, i.gate.as_str(), i.verdict.as_str()),
            (7, "security", "ok")
        );
        let mut empty_diff = body();
        empty_diff["diffId"] = json!("");
        assert!(
            parse(Some(&empty_diff)).is_some(),
            "빈 diffId 는 모름으로 받는다"
        );
        assert!(parse(None).is_none());
        for (k, v) in [
            ("leaseId", json!("nope")),
            ("token", json!("")),
            ("repo", json!("ab")),
            ("number", json!(0)),
            ("number", json!(1.5)),
            ("gate", json!("Security")),
            ("gate", json!("")),
            ("verdict", json!("approve")),
            ("head", json!("A".repeat(40))),
            ("head", json!("a".repeat(39))),
            ("diffId", json!("b".repeat(63))),
            ("diffId", Value::Null),
            ("baseRef", json!("")),
            ("baseRef", json!("ma in")),
            ("baseSha", json!("")),
        ] {
            let mut b = body();
            b[k] = v.clone();
            assert!(parse(Some(&b)).is_none(), "{k}={v}");
        }
    }

    fn row(verdict: &str, diff: &str) -> Latest {
        Latest {
            id: "v1".into(),
            head: "a".repeat(40),
            diff_id: diff.into(),
            base_ref: "main".into(),
            verdict: verdict.into(),
            reviewer_id: A.into(),
            fresh: true,
        }
    }

    fn now<'a>(head: &'a str, diff: &'a str, base: &'a str) -> Now<'a> {
        Now {
            head,
            diff_id: diff,
            base_ref: base,
            merger: B,
            author: None,
        }
    }

    #[test]
    fn standing_follows_head_or_diff_with_base() {
        let h = "a".repeat(40);
        let h2 = "d".repeat(40);
        let d = "b".repeat(64);
        let d2 = "e".repeat(64);
        let ok = row("ok", &d);
        assert_eq!(
            standing(None, now(&h, &d, "main")),
            Standing::Missing("none")
        );
        assert_eq!(
            standing(Some(&ok), now(&h, "", "main")),
            Standing::Pass {
                id: "v1".into(),
                by: Match::Head
            },
            "head·base 이름이 같으면 이어진다"
        );
        assert_eq!(
            standing(Some(&ok), now(&h, &d, "release")),
            Standing::Missing("stale"),
            "base 이름이 다르면 head·diffId 가 같아도 잇지 않는다"
        );
        assert_eq!(
            standing(Some(&ok), now(&h2, &d, "main")),
            Standing::Pass {
                id: "v1".into(),
                by: Match::DiffId
            },
            "head 가 달라도 diffId·base 이름이 같으면 이어진다"
        );
        assert_eq!(
            standing(Some(&ok), now(&h2, &d, "release")),
            Standing::Missing("stale"),
            "base 이름이 다르면 diffId 로 잇지 않는다"
        );
        assert_eq!(
            standing(Some(&ok), now(&h2, &d2, "main")),
            Standing::Missing("stale")
        );
        // 빈 diffId 는 모름 — 양쪽이 다 비어도 같다고 보지 않는다.
        let unknown = row("ok", "");
        assert_eq!(
            standing(Some(&unknown), now(&h2, "", "main")),
            Standing::Missing("stale")
        );
        assert_eq!(
            standing(Some(&ok), now(&h2, "", "main")),
            Standing::Missing("stale")
        );
        assert_eq!(
            standing(Some(&unknown), now(&h, "", "main")),
            Standing::Pass {
                id: "v1".into(),
                by: Match::Head
            }
        );
    }

    #[test]
    fn standing_closes_on_block_expiry_and_self_review() {
        let h = "a".repeat(40);
        let d = "b".repeat(64);
        assert_eq!(
            standing(Some(&row("block", &d)), now(&h, &d, "main")),
            Standing::Missing("blocked")
        );
        let mut old = row("ok", &d);
        old.fresh = false;
        assert_eq!(
            standing(Some(&old), now(&h, &d, "main")),
            Standing::Missing("expired")
        );
        let ok = row("ok", &d);
        let mut n = now(&h, &d, "main");
        n.merger = A;
        assert_eq!(
            standing(Some(&ok), n),
            Standing::Missing("self_review"),
            "검토자 = 머지자"
        );
        let mut n = now(&h, &d, "main");
        n.author = Some(A);
        assert_eq!(
            standing(Some(&ok), n),
            Standing::Missing("self_review"),
            "검토자 = PR 만든 에이전트"
        );
        let mut n = now(&h, &d, "main");
        n.author = Some(C);
        assert!(matches!(standing(Some(&ok), n), Standing::Pass { .. }));
    }
}
