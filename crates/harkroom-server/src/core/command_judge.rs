//! `POST /agent/command-judge` — 셸 줄 하나를 실행하기 직전에, 이 턴에 열어도 되는지 답한다. 명령 판정([`super::switches::JUDGE`])이 `on` 일
//! 때만 판정하고, 아니면 `{"state":"off"}` 다. 옛 길([`super::command_match`])은 그대로 둔다.
//!
//! 순서는 **찾기 → 판정 → 쓰기**다.
//! - 찾기: 7일 허가(위치에 묶인 것과 묶이지 않은 것), 위임장의 도구 줄, 정확한 명령 승인(청한 위치가 적혀 있으면 그 위치에서만). 위임장의 명령 줄은 읽지 않는다 — 명령 승인의
//!   사본이라 둘 다 보면 1회 승인이 두 번 열린다.
//! - 판정: [`super::judge`]. 보는 순서도 거기서 정한다.
//! - 쓰기: 명령 승인으로 열 때만 그 줄 하나를 쓰고 감사를 적는다. 그사이 쓸 수 없게 됐으면 그 줄을 빼고 다시 판정한다. 닫히면 아무것도
//!   쓰지 않는다.
//!
//! 답(200):
//! - `{"state":"open","term","grantId","filesChanged"}` — `filesChanged` 는 승인 때 적은 파일이 바뀌었나이고, 모르면 `null` 이다. 여닫는
//!   데는 쓰지 않는다. 1회 승인이면 이 답을 줄 때 이미 쓴 것이라, 부르는 쪽은 실행 한 번에 한 번만 묻는다.
//! - `{"state":"closed","reason","cards"}` — `cards` 는 참고다. 실제 단추는 카드를 세울 때 정한다.
//! - `{"state":"off"}` — 부르는 쪽은 옛 길로 간다.
//!
//! 켜졌는데 DB 권한이나 위치 칸을 확인하지 못했으면 503 이다. 경로는 늘 붙어 있다 — 404 는 이 경로가 없는 옛 서버라는 뜻뿐이다. 그 밖의
//! 오류와 모르는 답에 부르는 쪽은 열지 않는다.
use super::approval_line::{self, Noted, compare_noted, raw_line};
use super::command_match::{
    Ask, FORBIDDEN, Found, MATCH_AUDIT, MatchBody, asked_here, bound_cwd, canonical_digests,
    db_now, files_match, parse_body, sha256_hex, term_of,
};
use super::grant_place::{self, Asked, Need, Place};
use super::grant_reads::{Line, TurnTools, ok_no_store, through_operator, turn_tools};
use super::judge::{Act, Approval, Card, Covers, Facts, Files, Lease, Term, Verdict, judge};
use crate::auth::{Auth, RequireAccount};
use crate::directory::{internal, json_err};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use harkroom_proto::command_line::read_line;
use harkroom_proto::readonly_command::Os;
use harkroom_proto::tool_rules::{ExactCommandVerdict, validate_exact_command};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const BAD: &str = "leaseId, token and command are required";

pub struct JudgeState {
    pub read: PgPool,
    /// [`super::command_match::MATCH_PRIVILEGES`] 를 확인한 쓰기 풀. 없으면 켜졌을 때 503 이다.
    pub write: Option<PgPool>,
}

/// 본문에서 `match` 보다 더 받는 칸.
#[derive(Debug, Clone, PartialEq)]
struct Extra {
    os: Option<Os>,
    /// 지금 잰, 표시에만 쓰는 파일. 꼴이 틀리면 없는 것이다.
    noted: Option<Value>,
}

/// 모르는 `os` 는 본문 전체가 틀린 것이다.
fn parse_extra(v: &Value) -> Option<Extra> {
    let os = match v.get("os") {
        None => None,
        Some(o) => Some(match o.as_str()? {
            "mac" => Os::Mac,
            "linux" => Os::Linux,
            _ => return None,
        }),
    };
    Some(Extra {
        os,
        noted: approval_line::noted(v),
    })
}

/// 카드가 적는 꼴의 줄과, 승인의 내용에 묶이는 파일 경로.
fn card_line(command: &str) -> Result<(String, Vec<String>), &'static str> {
    if !command.is_ascii() {
        return Err("command_shape");
    }
    match validate_exact_command(command) {
        ExactCommandVerdict::Ok { command, files, .. } => {
            Ok((command, files.into_iter().map(|f| f.path).collect()))
        }
        ExactCommandVerdict::Refused("dangerous_flag") => Err("command_shape"),
        ExactCommandVerdict::Refused(_) => match raw_line(command) {
            Ok(line) => Ok((line.to_owned(), Vec::new())),
            Err(approval_line::NotLine::WrapperOnly) => Err("wrapper_only"),
            Err(_) => Err("command_shape"),
        },
    }
}

/// 규칙을 견줄 조각들.
struct Parts<'a> {
    line: &'a str,
    /// 줄을 다 읽었고 조각이 하나다 — 앞부분 꼴은 이때만 줄 전체와 견준다.
    single: bool,
    /// `|` 앞의 첫 조각. 이것으로 전체를 여는지는 판정이 정한다.
    first: Option<String>,
}

fn parts(line: &str, os: Option<Os>) -> Parts<'_> {
    let read = read_line(line, os.unwrap_or(Os::Mac));
    let many = read.as_ref().is_some_and(|l| l.segments.len() > 1);
    Parts {
        line,
        single: read.is_some() && !many,
        first: read
            .filter(|_| many)
            .and_then(|l| l.segments.into_iter().next()),
    }
}

/// 도구 규칙이 이 줄의 어디에 맞나 — (정확 꼴인가, 줄의 어디인가).
fn covers(rule: &str, p: &Parts<'_>) -> Option<(bool, Covers)> {
    let body = rule.strip_prefix("Bash(")?.strip_suffix(')')?;
    let prefix = body.strip_suffix(":*");
    let hit = |text: &str, whole: bool| match prefix {
        None => (text == body).then_some(true),
        Some(p) => (whole
            && text
                .strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')))
        .then_some(false),
    };
    if let Some(exact) = hit(p.line, p.single) {
        return Some((exact, Covers::Line));
    }
    let first = p.first.as_deref()?;
    hit(first, true).map(|exact| (exact, Covers::FirstSegment))
}

/// 위임장 도구 줄의 종류. 기한·원인·횟수는 줄을 읽는 쪽([`super::grant_reads::limits_allow`])이 이미 봤다. 모르는 칸이 있으면 쓰지 않는다.
fn line_term(limits: &Value) -> Option<Term> {
    let Some(o) = limits.as_object() else {
        return limits.is_null().then_some(Term::Mandate);
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "turnCause" | "until"))
    {
        return None;
    }
    Some(if o.contains_key("turnCause") {
        Term::Turn
    } else {
        Term::Mandate
    })
}

/// 맞는 승인 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    id: String,
    term: Term,
    exact: bool,
    covers: Covers,
    /// 명령 승인이다 — 열 때 쓴다.
    command: bool,
    /// 어느 폴더에서나 같은 일을 하는 규칙이다 — 카드에 위치를 적지 않는다.
    placeless: bool,
}

/// 7일 허가나 위임장 줄을 이 위치에서 써도 되는가. `asked` 가 없으면 청한 요청이 없는 것이다.
fn usable_here(h: &Hit, asked: Option<Asked>) -> bool {
    match asked {
        Some(Asked::Here) => true,
        Some(Asked::Elsewhere) => false,
        // 7일과 상시 줄은 줄을 읽는 쪽이 위치를 이미 봤다([`grant_place::stands`]).
        Some(Asked::Unmarked) | None => h.term != Term::Turn || h.placeless,
    }
}

/// 7일 허가와 위임장 줄 가운데 이 줄에 맞는 것.
fn rule_hits(t: &TurnTools, p: &Parts<'_>) -> Vec<Hit> {
    let hit = |rule: &str, id: &str, term| {
        covers(rule, p).map(|(exact, covers)| Hit {
            id: id.to_owned(),
            term,
            exact,
            covers,
            command: false,
            placeless: grant_place::need(rule) == Need::No,
        })
    };
    let weeks = t
        .weeks
        .iter()
        // 사람에게서 이어진 턴인지 모르면 채널 허가를 쓰지 않는다.
        .filter(|_| t.person == Some(true))
        .filter_map(|w| hit(&w.rule, w.id.as_deref()?, Term::SevenDays));
    let lines = t
        .lines
        .iter()
        .filter_map(|Line { rule, id, limits }| hit(rule, id, line_term(limits)?));
    weeks.chain(lines).collect()
}

fn command_hit(f: &Found) -> Hit {
    Hit {
        id: f.0.clone(),
        term: term_of(f),
        exact: true,
        covers: Covers::Line,
        command: true,
        placeless: false,
    }
}

fn card_code(c: &Card) -> &'static str {
    match c {
        Card::Once => "once",
        Card::Turn => "turn",
        Card::SevenDaysExact => "seven_days_exact",
        Card::SevenDays => "seven_days",
    }
}

fn closed(reason: &str, cards: &[Card]) -> Value {
    let cards: Vec<&str> = cards.iter().map(card_code).collect();
    json!({ "state": "closed", "reason": reason, "cards": cards })
}

/// 임대 줄 — 에이전트 · 오퍼레이터 · 채널 · 스레드 · 지났나 · 끝났나 · 원인 글.
type LeaseRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    Option<String>,
);

fn lease_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        approval_line::swap(
            super::command_match::lease_sql(),
            "t.ended from",
            "t.ended, t.\"causeMessageId\"::text from",
        )
    })
}

/// 명령 승인 `$1` 이 나온 요청에 적힌 파일.
const NOTED_OF_SQL: &str = "select r.noted_digests::text from command_grant g \
     join permission_request r on r.id = g.request_id where g.id = $1::uuid";

/// 승인 때 적은 파일이 바뀌었나. 읽지 못해도 판정은 그대로다 — 모름으로 답한다.
async fn files_changed(read: &PgPool, hit: &Hit, now: Option<&Value>) -> Option<bool> {
    if !hit.command || now.is_none() {
        return None;
    }
    let then: Option<String> = match sqlx::query_scalar::<_, Option<String>>(NOTED_OF_SQL)
        .bind(&hit.id)
        .fetch_optional(read)
        .await
    {
        Ok(v) => v.flatten(),
        Err(e) => {
            eprintln!(
                "command judge: noted files not read ({})",
                crate::db_trace::kind(&e)
            );
            None
        }
    };
    let then: Option<Value> = then.and_then(|t| serde_json::from_str(&t).ok());
    match compare_noted(then.as_ref(), now) {
        Noted::Same => Some(false),
        Noted::Changed => Some(true),
        Noted::Unknown => None,
    }
}

async fn run(
    st: &JudgeState,
    write: &PgPool,
    me: &str,
    operator: &str,
    b: &MatchBody,
    x: &Extra,
    place: Option<&Place>,
) -> sqlx::Result<Value> {
    let now = db_now(&st.read).await?;
    let lease: Option<LeaseRow> = sqlx::query_as(lease_sql())
        .bind(&b.lease_id)
        .bind(sha256_hex(&b.token))
        .bind(&now)
        .fetch_optional(&st.read)
        .await?;
    let Some((_, _, Some(channel), Some(thread), _, _, cause)) =
        lease.filter(|(a, o, _, _, expired, ended, _)| {
            a == me && o.as_deref() == Some(operator) && !expired && !ended
        })
    else {
        return Ok(closed("lease_invalid", &[]));
    };
    let (line, want) = match card_line(&b.command) {
        Ok(v) => v,
        Err(reason) => return Ok(closed(reason, &[])),
    };

    let p = parts(&line, x.os);
    let tools = turn_tools(&st.read, me, operator, &channel, cause.as_deref(), true).await?;
    let mut hits = rule_hits(&tools, &p);
    // 위임장의 이번 턴 줄도 청한 위치에서만 쓴다.
    let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    let asked = grant_place::asked(&st.read, &ids, place).await?;
    hits.retain(|h| usable_here(h, asked.get(&h.id).copied()));
    if tools.person == Some(true) {
        let spots = [
            Some((line.as_str(), Covers::Line)),
            p.first.as_deref().map(|f| (f, Covers::FirstSegment)),
        ];
        for (command, covers) in spots.into_iter().flatten() {
            let ask = grant_place::Ask {
                agent: me,
                channel: &channel,
                principal: tools.asker(),
                command,
                place,
            };
            if let Some(f) = grant_place::find(&st.read, ask).await? {
                hits.push(Hit {
                    id: f.id,
                    term: Term::SevenDays,
                    exact: true,
                    covers,
                    command: false,
                    placeless: false,
                });
            }
        }
    }

    // 파일을 묶는 줄인데 잰 파일이 다르면 명령 승인만 못 쓴다. 7일과 위임장은 파일에 묶이지 않는다.
    let measured = want.is_empty() || files_match(&want, &b.files);
    let digests = if want.is_empty() {
        "[]".to_owned()
    } else {
        canonical_digests(&b.files).to_string()
    };
    let handed = super::lease_handed::handed_from(&st.read, &b.lease_id).await;
    let turn = approval_line::turn_on(me);
    let ask = Ask {
        agent: me,
        channel: Some(&channel),
        thread: Some(&thread),
        command: &line,
        now: &now,
        digests: &digests,
        cwd: bound_cwd(b.cwd.as_deref()),
        lease_id: &b.lease_id,
        handed: &handed,
    };
    let mut tx = write.begin().await?;
    if measured {
        let found = ask.find(&mut tx, turn).await?;
        let found = asked_here(&st.read, found, place).await?;
        hits.extend(found.iter().map(command_hit));
    }
    let lease = Lease {
        agent: me,
        channel: Some(&channel),
        thread: Some(&thread),
        live: true,
    };
    let act = Act::Command {
        line: &line,
        os: x.os,
    };
    loop {
        let approvals: Vec<Approval<'_>> = hits
            .iter()
            .map(|h| Approval {
                id: &h.id,
                term: h.term,
                exact: h.exact,
                covers: h.covers,
                // 명령 승인의 지문은 찾는 문장이 이미 맞췄다.
                files: if h.command && !want.is_empty() {
                    Files::Same
                } else {
                    Files::NotApplicable
                },
            })
            .collect();
        let facts = Facts {
            approvals: &approvals,
        };
        let id = match judge(act, &lease, &facts) {
            Verdict::Closed { reason, cards } => {
                let reason = match reason {
                    super::judge::Reason::NoApproval if !measured => "file_list",
                    r => r.as_str(),
                };
                return Ok(closed(reason, cards));
            }
            Verdict::Open { id, .. } => id.to_owned(),
        };
        let Some(at) = hits.iter().position(|h| h.id == id) else {
            return Ok(closed("no_approval", &[]));
        };
        let hit = hits[at].clone();
        if hit.command {
            let Some((id, single_use)) = ask.take(&mut tx, turn, &hit.id).await? else {
                // 찾은 뒤 다른 요청이 썼거나 거뒀다.
                hits.remove(at);
                continue;
            };
            let detail = json!({
                "grantId": id, "singleUse": single_use, "channelId": channel, "threadRootId": thread,
                "commandSha256": sha256_hex(&line), "toolUseId": b.tool_use_id, "leaseId": b.lease_id,
            });
            sqlx::query(MATCH_AUDIT)
                .bind(me)
                .bind(crate::direct::audit_detail(detail).to_string())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        let changed = files_changed(&st.read, &hit, x.noted.as_ref()).await;
        return Ok(json!({
            "state": "open", "term": hit.term.as_str(), "grantId": hit.id, "filesChanged": changed,
        }));
    }
}

pub async fn judge_route(
    State(st): State<Arc<JudgeState>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (head, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&head.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let body = parse_body(parsed.as_ref()).zip(parsed.as_ref().and_then(parse_extra));
    let Some((b, x)) = body else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    if !approval_line::on(&me.id) {
        return ok_no_store(&json!({ "state": "off" }));
    }
    let Some(write) = st
        .write
        .as_ref()
        .filter(|_| approval_line::turn_on(&me.id) && grant_place::ready())
    else {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_ready",
            "the command judge is on but its database privileges are not confirmed",
        );
    };
    let operator = operator_id(&auth);
    let place = grant_place::from_headers(true, &head.headers);
    match run(&st, write, &me.id, operator, &b, &x, place.as_ref()).await {
        Ok(v) => ok_no_store(&v),
        Err(e) => internal(e),
    }
}

fn operator_id(auth: &Auth) -> &str {
    auth.operator
        .as_ref()
        .map(|o| o.id.as_str())
        .unwrap_or_default()
}

/// 코어 라우터에 합칠 줄 — `command_match.rs` 와 같은 길이다.
pub fn routes(
    st: JudgeState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<JudgeState>>::new()
        .post("/agent/command-judge", judge_route)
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

    fn at(rule: &str, line: &str) -> Option<(bool, Covers)> {
        covers(rule, &parts(line, Some(Os::Mac)))
    }

    #[test]
    fn 정확_꼴은_글자가_같을_때만_맞는다() {
        assert_eq!(
            at("Bash(make test)", "make test"),
            Some((true, Covers::Line))
        );
        for line in ["make  test", "make test x", "make tes"] {
            assert_eq!(at("Bash(make test)", line), None, "{line}");
        }
    }

    #[test]
    fn 앞부분_꼴은_낱말_끝에서만_맞고_이은_줄_전체에는_맞지_않는다() {
        let rule = "Bash(kubectl get:*)";
        for line in ["kubectl get", "kubectl get pods"] {
            assert_eq!(at(rule, line), Some((false, Covers::Line)), "{line}");
        }
        for line in [
            "kubectl getx",
            "kubectl get a && x",
            "kubectl get a & x",
            "kubectl get a; x",
            "kubectl get a > b",
            "kubectl get $(x)",
            "kubectl get `x`",
            "kubectl get a || x",
        ] {
            assert_eq!(at(rule, line), None, "{line}");
        }
        assert_eq!(
            at(rule, "kubectl get a | tail -5"),
            Some((false, Covers::FirstSegment))
        );
        assert_eq!(at(rule, "x | kubectl get a"), None);
        assert_eq!(at("mcp__a__b", "mcp__a__b"), None);
    }

    #[test]
    fn 위임장_줄은_적힌_칸으로_가른다() {
        for (limits, want) in [
            (Value::Null, Some(Term::Mandate)),
            (json!({}), Some(Term::Mandate)),
            (json!({ "until": "x" }), Some(Term::Mandate)),
            (json!({ "turnCause": "m", "until": "x" }), Some(Term::Turn)),
            (json!({ "uses": 1 }), None),
            (json!({ "until": "x", "other": 1 }), None),
            (json!([]), None),
        ] {
            assert_eq!(line_term(&limits), want, "{limits}");
        }
    }

    #[test]
    fn 카드가_받지_않는_줄은_여기서도_닫는다() {
        assert_eq!(
            card_line("  make a && make b "),
            Ok(("make a && make b".into(), vec![]))
        );
        for (line, why) in [
            ("make a && git push origin x", "wrapper_only"),
            ("gh pr merge 1", "wrapper_only"),
            ("KUBECONFIG=/k kubectl get pods", "command_shape"),
            ("make a\nmake b", "command_shape"),
            ("echo 한글", "command_shape"),
            ("kubectl get --dangerously-x", "command_shape"),
        ] {
            assert_eq!(card_line(line), Err(why), "{line}");
        }
    }

    #[test]
    fn 모르는_os_는_틀린_본문이다() {
        assert_eq!(parse_extra(&json!({})).unwrap().os, None);
        assert_eq!(
            parse_extra(&json!({ "os": "linux" })).unwrap().os,
            Some(Os::Linux)
        );
        for os in [json!("windows"), json!(1), Value::Null] {
            assert_eq!(parse_extra(&json!({ "os": os })), None);
        }
    }
}
