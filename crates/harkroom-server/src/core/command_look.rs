//! 되돌리기 어려운 명령의 기록 — 오퍼레이터가 에이전트의 셸 명령을 [`super::hard_to_undo`] 의 표로 판정한 결과를 받아 **적기만** 한다.
//! 명령의 허락·거절과 카드는 바꾸지 않는다. 적힌 줄은 세는 데만 쓰고 **허락의 근거로 읽지 않는다**.
//!
//! - `GET /agent/undo-table?version=1` — 표의 글자 그대로. 오퍼레이터가 읽을 수 있는 판을 물어 오고, 없는 판이면 404 다.
//!   꺼져 있을 때의 404 는 `error.code` 가 [`OFF_CODE`] 다 — 오퍼레이터는 이 낱말이 있을 때만 꺼졌다고 믿는다.
//! - `POST /agent/command-looks` — `{leaseId, token, answer, why, rules, spared, micros}`. 명령의 글자를 받을 칸이 없다. `answer`·`why` 는
//!   정해 둔 낱말만, `rules` 는 지금 표에 있는 줄 이름만 적는다(모르는 이름은 수만 센다) — 남이 무엇을 보내도 그 글자는 남지 않는다.
//! - 걸린 줄이 있거나 묻는 답은 한 건에 한 줄([`KIND_LOOK`])이다. 걸린 것 없는 `clear`·`unread` 는 아주 많아 [`REST_BATCH`] 건을 모아 한
//!   줄([`KIND_LOOK_REST`])로 적는다 — 서버가 다시 뜨면 모으던 것(많아야 그만큼)은 사라진다.
//! - `needs`(없어도 된다)는 명령에 필요한 것의 갈래와 수다([`Needs`]). 있으면 새 판정기라면 무엇을 했을지를 어림해 [`KIND_JUDGE`] 한 줄을 **더**
//!   적는다. 위의 두 줄은 그대로다. 읽지 못하는 꼴이면 그 줄만 없다.
//! - 스위치 [`switches::COMMAND_LOOK`](기본 꺼짐)이 `on` 일 때만 적는다. 꺼져 있으면 오퍼레이터가 10분 안에 보내기를 멈추고, 받은 것도 적지 않는다.
//! - 켜고 끄는 법은 `docs/work-model.md`. 줄 수는 [`KIND_LOOK`] 은 행으로, [`KIND_LOOK_REST`] 는 `value` 의 합으로 센다.
use super::grant_reads::through_operator;
use super::hard_to_undo::{TABLE_JSON, table};
use super::measure::{self, Event};
use super::merge_approval_peek::{sha256_hex, str_len_ok};
use super::msg_read::is_uuid;
use super::switches;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{RawQuery, Request, State};
use axum::http::{StatusCode, header::CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use harkroom_proto::hard_to_undo::{Answer, Why};
use harkroom_proto::judge::{Footing, Needs, Sketch, sketch};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};

/// 묻거나 줄에 걸린 명령 한 건 — `value` 는 기기에서 판정에 걸린 µs, `ref_id` 는 임대 id. `detail.branch` 는 [`branch`],
/// `detail.rules` 는 걸린 줄, `detail.kinds` 는 그 갈래, `detail.spared` 는 이 턴이 만든 폴더라 빠진 줄이 있었는가.
pub const KIND_LOOK: &str = "command.look";
/// 걸린 것 없는 명령의 묶음 — `value` 는 묶음 크기, `detail.branch` 는 `clear`·`unread`.
pub const KIND_LOOK_REST: &str = "command.look_rest";
/// 새 판정기라면 무엇을 했을까 — 필요한 것이 있거나 묻는 명령 한 건. `value` 는 줄에서 읽은 보내는 양(KiB), `ref_id` 는 임대 id.
/// `detail.root` 는 `person`(사람의 글이 세운 일이 임대에 적힘)·`card`(사람이 카드에 답해 선 일 — 그 글은 에이전트가 썼다)·`unknown`, `detail.branch` 는 `<root>_<할 일>`([`judged`]).
pub const KIND_JUDGE: &str = "command.judge";
pub const REST_BATCH: i64 = 50;

pub const LOOK_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("auth_work", "SELECT"),
    ("message.id", "SELECT"),
    ("message.meta", "SELECT"),
];

/// 기록이 꺼졌다는 답. 오퍼레이터(`turn_command_look`)가 같은 글자를 견준다. 상태는 옛 앱이 읽는 404 그대로다.
const OFF_CODE: &str = "command_look_off";
const FORBIDDEN: &str = "only an agent through its operator can do this";
const BAD: &str = "leaseId, token, answer, why, rules, spared and micros are required";
const RULES_MAX: usize = 16;
const MICROS_MAX: i64 = 60_000_000;

/// 살아 있는 임대의 채널·스레드와, 적힌 일의 뿌리가 무엇에서 섰나(`person` 사람의 글·`card` 카드의 답, 일이 없으면 null) — `$1` 임대, `$2` 토큰
/// 해시, `$3` 에이전트, `$4` 오퍼레이터. 하위 일도 뿌리의 근거 글로 가르고, 일이 있는데 뿌리나 그 글을 못 찾으면 `unknown` 이다.
const LEASE_SQL: &str = "select l.channel_id::text, l.thread_root_id::text, \
            case when l.auth_work_id is null then null when s.id is null then 'unknown' \
                 when s.meta->>'kind' = 'ask' then 'card' else 'person' end \
       from secret_turn_lease l \
       left join auth_work k on k.id = l.auth_work_id left join auth_work r on r.id = k.root_id and r.parent_id is null \
       left join message s on s.id = r.source_message_id \
      where l.id = $1::uuid and l.token_hash = $2 and l.agent_id = $3::uuid and l.operator_id = $4::uuid \
        and l.expires_at > now() and l.ended_at is null";

fn on() -> bool {
    switches::read(&switches::COMMAND_LOOK) == "on"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub lease_id: String,
    pub token: String,
    /// 답과 까닭을 한 낱말로([`branch`]).
    pub branch: &'static str,
    /// 표에 있는 줄 이름만.
    pub rules: Vec<&'static str>,
    pub kinds: Vec<&'static str>,
    /// 지금 표에 없는 이름의 수(기기가 낡은 표를 쓰는 동안).
    pub unknown: usize,
    pub spared: bool,
    pub micros: i64,
    /// 묻는 줄 가운데 첫 줄의 갈래.
    pub asks: Option<&'static str>,
    /// 옛 오퍼레이터는 싣지 않는다.
    pub needs: Option<Needs>,
}

/// 아는 답과 까닭의 짝만.
fn branch(answer: &str, why: Option<&str>) -> Option<&'static str> {
    Some(match (answer, why) {
        ("clear", None) => "clear",
        ("unread", None) => "unread",
        ("ask", Some("listed")) => "ask_listed",
        ("ask", Some("undecided")) => "ask_undecided",
        ("ask", Some("danger_word")) => "ask_danger_word",
        ("ask", Some("too_much")) => "ask_too_much",
        ("ask", Some("no_table")) => "ask_no_table",
        _ => return None,
    })
}

pub fn parse_body(body: Option<&Value>) -> Option<Look> {
    let o = body?.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    let why = match o.get("why")? {
        Value::Null => None,
        v => Some(v.as_str()?),
    };
    let sent = o.get("rules")?.as_array()?;
    if sent.len() > RULES_MAX {
        return None;
    }
    let names: BTreeSet<&str> = sent.iter().map(Value::as_str).collect::<Option<_>>()?;
    let found: Vec<_> = table()
        .into_iter()
        .flat_map(|t| &t.rules)
        .filter(|r| names.contains(r.id.as_str()))
        .collect();
    let kinds: BTreeSet<&'static str> = found.iter().map(|r| r.kind.as_str()).collect();
    Some(Look {
        lease_id: s("leaseId").filter(|v| is_uuid(v))?.to_owned(),
        token: str_len_ok(o.get("token")?, 1, 200)?.to_owned(),
        branch: branch(s("answer")?, why)?,
        unknown: names.len() - found.len(),
        rules: found.iter().map(|r| r.id.as_str()).collect(),
        kinds: kinds.into_iter().collect(),
        spared: o.get("spared")?.as_bool()?,
        micros: o
            .get("micros")?
            .as_i64()
            .filter(|n| (0..=MICROS_MAX).contains(n))?,
        asks: found
            .iter()
            .find(|r| r.ask != Some(false))
            .map(|r| r.kind.as_str()),
        needs: o
            .get("needs")
            .and_then(|v| Needs::deserialize(v).ok())
            .map(Needs::capped),
    })
}

/// 모으는 중인 수.
#[derive(Default)]
pub struct Rest {
    clear: AtomicI64,
    unread: AtomicI64,
}

/// 적을 줄 — 묶음이 아직 덜 찼으면 없다.
pub fn event(rest: &Rest, agent: &str, place: (&str, &str), l: &Look) -> Option<Event> {
    let quiet = l.rules.is_empty() && l.unknown == 0 && !l.spared;
    let counter = match l.branch {
        "clear" if quiet => Some(&rest.clear),
        "unread" if quiet => Some(&rest.unread),
        _ => None,
    };
    if let Some(c) = counter {
        let n = c.fetch_add(1, Ordering::Relaxed) + 1;
        return (n % REST_BATCH == 0).then(|| Event {
            kind: KIND_LOOK_REST,
            account_id: None,
            channel_id: None,
            thread_root_id: None,
            ref_id: None,
            value: Some(REST_BATCH),
            detail: Some(json!({ "branch": l.branch })),
        });
    }
    Some(Event {
        kind: KIND_LOOK,
        account_id: Some(agent.to_owned()),
        channel_id: Some(place.0.to_owned()),
        thread_root_id: Some(place.1.to_owned()),
        ref_id: Some(l.lease_id.clone()),
        value: Some(l.micros),
        detail: Some(json!({
            "branch": l.branch, "rules": l.rules, "kinds": l.kinds,
            "unknownRules": l.unknown, "spared": l.spared,
        })),
    })
}

/// 어림한 할 일의 이름 — 카드면 까닭까지.
fn done(s: &Sketch) -> String {
    match s.card {
        Some(why) => format!("card_{}", why.as_str()),
        None => s.act.name().to_owned(),
    }
}

/// 새 판정기의 답을 어림한 줄. 필요한 것도 묻는 것도 없는 명령은 늘 상자라서 적지 않는다([`KIND_LOOK_REST`] 의 수와 같다).
///
/// 뿌리를 모르면 역할이 있을 때와 없을 때를 둘 다 적는다 — 역할을 적는 표가 아직 없다. `branch` 는 역할이 있을 때다.
pub fn judged(agent: &str, place: (&str, &str), root: Option<&str>, l: &Look) -> Option<Event> {
    let needs = l.needs.as_ref()?;
    let (answer, why) = match l.branch {
        "clear" => (Answer::Clear, None),
        "unread" => (Answer::Unread, None),
        "ask_no_table" => (Answer::Ask, Some(Why::NoTable)),
        _ => (Answer::Ask, None),
    };
    if needs.is_empty() && answer != Answer::Ask {
        return None;
    }
    let on = |f| done(&sketch(answer, why, l.asks, needs, f));
    let mut detail = if let Some(r) = root.filter(|r| matches!(*r, "person" | "card")) {
        json!({ "root": r, "branch": format!("{r}_{}", on(Footing::Person)) })
    } else {
        json!({
            "root": "unknown", "branch": format!("unknown_{}", on(Footing::Role)),
            "noRole": on(Footing::Nothing),
        })
    };
    detail["look"] = json!(l.branch);
    detail["needs"] = json!(needs);
    Some(Event {
        kind: KIND_JUDGE,
        account_id: Some(agent.to_owned()),
        channel_id: Some(place.0.to_owned()),
        thread_root_id: Some(place.1.to_owned()),
        ref_id: Some(l.lease_id.clone()),
        value: i64::try_from(needs.send_kib).ok(),
        detail: Some(detail),
    })
}

/// 이 임대의 채널·스레드와, 적힌 일의 뿌리([`LEASE_SQL`]). 살아 있지 않거나 남의 것이면 `None`.
pub async fn place(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    l: &Look,
) -> sqlx::Result<Option<(String, String, Option<String>)>> {
    sqlx::query_as(LEASE_SQL)
        .bind(&l.lease_id)
        .bind(sha256_hex(&l.token))
        .bind(agent)
        .bind(operator)
        .fetch_optional(pool)
        .await
}

fn json_ok(status: StatusCode, body: String) -> Response {
    let head = [(CONTENT_TYPE, "application/json; charset=utf-8")];
    (status, head, body).into_response()
}

fn no_table() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such table version")
}

fn turned_off() -> Response {
    json_err(
        StatusCode::NOT_FOUND,
        OFF_CODE,
        "command look is turned off",
    )
}

/// 지금 스위치에서 이 물음에 주는 표.
fn table_answer(on: bool, query: Option<&str>) -> Response {
    match (on, query) {
        (false, _) => turned_off(),
        (true, Some("version=1")) => json_ok(StatusCode::OK, TABLE_JSON.to_owned()),
        (true, _) => no_table(),
    }
}

/// `GET /agent/undo-table`.
pub async fn table_route(
    RequireAccount(me, auth): RequireAccount,
    RawQuery(query): RawQuery,
) -> Response {
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    table_answer(on(), query.as_deref())
}

/// `POST /agent/command-looks`.
pub async fn look_route(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    static REST: OnceLock<Rest> = OnceLock::new();
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(l) = parse_body(parsed.as_ref()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    if !on() {
        return turned_off();
    }
    let operator = auth
        .operator
        .as_ref()
        .map(|o| o.id.as_str())
        .unwrap_or_default();
    match place(&read, &me.id, operator, &l).await {
        Err(e) => internal(e),
        Ok(None) => json_err(
            StatusCode::FORBIDDEN,
            "lease_invalid",
            "not recorded: lease_invalid",
        ),
        Ok(Some((channel, thread, root))) => {
            let rest = REST.get_or_init(Rest::default);
            if let Some(e) = event(rest, &me.id, (&channel, &thread), &l) {
                measure::record(e);
            }
            if let Some(e) = judged(&me.id, (&channel, &thread), root.as_deref(), &l) {
                measure::record(e);
            }
            json_ok(StatusCode::ACCEPTED, json!({ "noted": true }).to_string())
        }
    }
}

/// 코어 라우터에 합칠 줄 — `work_push.rs` 와 같은 길. 읽기만 하므로 읽기 풀이면 된다.
pub fn routes(
    read: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/agent/undo-table", table_route)
        .post("/agent/command-looks", look_route)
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
        router: t.router.with_state(Arc::new(read)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(answer: &str, why: Value, rules: Value) -> Value {
        json!({
            "leaseId": "11111111-2222-4333-8444-555555555555", "token": "t",
            "answer": answer, "why": why, "rules": rules, "spared": false, "micros": 12,
        })
    }

    #[test]
    fn words_that_are_not_ours_never_reach_the_record() {
        let v = sent("ask", json!("listed"), json!(["rm_tree", "my password"]));
        let l = parse_body(Some(&v)).unwrap();
        assert_eq!((l.rules.as_slice(), l.unknown), (&["rm_tree"][..], 1));
        assert_eq!(l.kinds, ["data_loss"]);
        let e = event(&Rest::default(), "a", ("c", "t"), &l).unwrap();
        assert_eq!((e.kind, e.value), (KIND_LOOK, Some(12)));
        assert!(!format!("{e:?}").contains("password"));
        for bad in [
            sent("my password", Value::Null, json!([])),
            sent("ask", json!("my password"), json!([])),
            sent("ask", Value::Null, json!([])),
            sent("clear", json!("listed"), json!([])),
            sent("clear", Value::Null, json!([1])),
            sent("clear", Value::Null, json!(vec!["x"; 17])),
        ] {
            assert_eq!(parse_body(Some(&bad)), None, "{bad}");
        }
        for (key, value) in [
            ("leaseId", json!("x")),
            ("micros", json!(-1)),
            ("micros", json!(1.5)),
            ("spared", json!("yes")),
        ] {
            let mut bad = sent("clear", Value::Null, json!([]));
            bad[key] = value;
            assert_eq!(parse_body(Some(&bad)), None, "{key}");
        }
    }

    #[test]
    fn the_new_judge_adds_a_line_and_changes_no_other() {
        let place = ("c", "t");
        let with = |mut v: Value, line: &str| {
            v["needs"] = json!(harkroom_proto::judge::needs(line).0);
            parse_body(Some(&v)).unwrap()
        };
        let clear = || sent("clear", Value::Null, json!([]));
        let on = |by: bool, l: &Look| {
            let d = judged("a", place, by.then_some("person"), l)?.detail?;
            Some((d["branch"].clone(), d["noRole"].clone()))
        };
        // 옛 오퍼레이터와 읽지 못하는 꼴은 그 줄만 없다.
        let old = parse_body(Some(&clear())).unwrap();
        assert_eq!(on(true, &old), None);
        let mut odd = clear();
        odd["needs"] = json!({ "host": "my password" });
        assert_eq!(parse_body(Some(&odd)), Some(old.clone()));
        // 있던 줄은 `needs` 가 있어도 같다.
        let get = with(clear(), "curl \"https://$H/\"");
        let (a, b) = (Rest::default(), Rest::default());
        for _ in 0..REST_BATCH {
            let lines = [event(&a, "a", place, &old), event(&b, "a", place, &get)];
            assert_eq!(format!("{:?}", lines[0]), format!("{:?}", lines[1]));
        }
        assert_eq!(on(true, &get), Some((json!("person_box"), Value::Null)));
        let unknown = (
            json!("unknown_card_new_host_with_outside"),
            json!("card_not_asked"),
        );
        assert_eq!(on(false, &get), Some(unknown));
        assert_eq!(on(false, &with(clear(), "ls")), None);
        let push = with(sent("ask", json!("listed"), json!(["rm_tree"])), "ls");
        let lost = Some((json!("person_card_irreversible"), Value::Null));
        assert_eq!(on(true, &push), lost);
        // 카드의 답에서 선 일은 할 일은 같게 어림하고 이름만 가른다. 모르는 뿌리는 모름이다.
        let root = |r| {
            let d = judged("a", place, Some(r), &get).unwrap().detail.unwrap();
            (d["root"].clone(), d["branch"].clone())
        };
        assert_eq!(root("card"), (json!("card"), json!("card_box")));
        assert_eq!(root("unknown").0, "unknown");
    }

    #[tokio::test]
    async fn off_is_said_by_name() {
        let ask = async |on, query| {
            let r = table_answer(on, query);
            let status = r.status().as_u16();
            let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            let v: Value = serde_json::from_slice(&body).unwrap();
            (status, v["error"]["code"].as_str().map(str::to_owned))
        };
        let off = (404, Some("command_look_off".to_owned()));
        assert_eq!(ask(false, Some("version=1")).await, off);
        assert_eq!(ask(false, None).await, off);
        // 모르는 판은 꺼진 것이 아니다.
        let unknown = (404, Some("not_found".to_owned()));
        assert_eq!(ask(true, Some("version=2")).await, unknown);
        assert_eq!(ask(true, Some("version=1")).await, (200, None));
    }

    #[test]
    fn no_other_code_reads_the_record() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, found);
                } else if !p.ends_with("core/command_look.rs") {
                    let text = std::fs::read(&p).unwrap();
                    let text = String::from_utf8_lossy(&text);
                    if [KIND_LOOK, "KIND_LOOK", KIND_JUDGE]
                        .iter()
                        .any(|k| text.contains(k))
                    {
                        found.push(p.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn quiet_answers_are_counted_in_batches() {
        let rest = Rest::default();
        let l = parse_body(Some(&sent("unread", Value::Null, json!([])))).unwrap();
        let lines: Vec<Event> = (0..REST_BATCH * 2)
            .filter_map(|_| event(&rest, "a", ("c", "t"), &l))
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].kind, lines[0].value), (KIND_LOOK_REST, Some(50)));
        // 걸린 줄이 있으면 묻지 않는 답이라도 한 건씩 적는다.
        let l = parse_body(Some(&sent("clear", Value::Null, json!(["merge"])))).unwrap();
        assert_eq!(event(&rest, "a", ("c", "t"), &l).unwrap().kind, KIND_LOOK);
    }
}
