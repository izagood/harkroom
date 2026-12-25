//! S5.5 — `GET /collab/proposals`(TS `routes/collabRoutes.ts` + `avcs/proposalReader.ts` + `avcs/proposals.ts` + `avcs/client.ts`).
//!
//! 협업 탭이 읽는 제안 트리. 채널에 바인딩된 저장소마다 avcs 의 로그(`sync` → `objects/fetch`)를 커서로 따라잡고,
//! 파생 상태(`GET /reduced`, ETag)를 얹어 `intent` 를 뿌리로 접는다. 판정(상태·충돌)은 avcs 가 준 것을 그대로 쓴다.
//!
//! TS 와 같게 둔 것:
//! - 로그 캐시·환원 캐시는 **프로세스 메모리**다(키 `baseUrl repo view`). 재기동하면 0부터 다시 읽는다.
//! - 저장소 하나가 실패하면 그 줄만 `error: "unreachable"` 이고 나머지는 선다.
//! - 보고 있는 서버(URL)는 `GET /leases` 와 같은 규칙으로 푼다(`projection_config` → env `AVCS_BASE_URL`).
//!
//! TS 와 다른 것:
//! - avcs 응답 하나에 [`RESPONSE_MAX_BYTES`] 상한을 둔다(넘으면 그 저장소만 `unreachable`). TS 는 상한이 없다.
//! - 캐시 잠금은 커서를 읽을 때와 붙일 때만 쥔다 — avcs 호출 동안 다른 협업 요청을 막지 않는다.
//!
//! avcs 주소는 `http://`·`https://` 둘 다 여기서 읽는다(`crate::avcs_http` 가 scheme 으로 고른다).
//!
//! TS 로 넘기는 것(아무것도 읽기 전에):
//! - 저장소가 둘 이상인데 이름에 `[A-Za-z0-9_./-]`(GitHub 이름 글자) 밖의 글자가 있을 때 — TS 는 `localeCompare`(ICU)로 줄을 세우고,
//!   그 순서는 이 글자들에 대해서만 여기서 낸다([`icu_cmp`], 골든 `golden/collab_repo_order.json`). TS 를 끌 때 Rust 순서로 확정한다.
//!
//! 저장소는 **부른 계정이 볼 수 있는 채널**에 연결된 것만이다(글 읽기와 같은 술어 `channel_visible_c_p1uuid`, 관리자도 같다).
//! avcs 를 부르기 전에 거르고, `channelIds` 에도 볼 수 있는 채널만 싣는다. avcs 주소(`baseUrl`)는 관리자에게만 싣고 나머지는
//! 빈 글자다(`null` 은 「연결 안 함」) — 연결 여부는 `configured` 가 말한다.
//!
//! **읽기만 한다.** 필요한 SELECT 는 [`COLLAB_READ_PRIVILEGES`], 없으면 `main.rs` 가 TS 에 남긴다.
use crate::auth::RequireAccount;
use crate::directory::{internal, json_ok};
use crate::loops::projection::{FETCH_CHUNK, PROJECTED, repo_path, resolve_url};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::response::Response;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// 읽기 풀에 있어야 하는 권한.
pub const COLLAB_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("projection_config", "SELECT"),
    ("channel.id", "SELECT"),
    ("channel.repo", "SELECT"),
    ("channel.kind", "SELECT"),
    ("channel.visibility", "SELECT"),
    ("channel_member", "SELECT"),
    ("account_key.key_id", "SELECT"),
    ("account_key.account_id", "SELECT"),
];

const TIMEOUT: Duration = Duration::from_secs(30);
/// avcs 응답 하나의 바이트 상한(TS 에는 없다). 로그 조각(`FETCH_CHUNK` 개)·환원 상태가 이보다 크면 그 저장소는 `unreachable`.
pub const RESPONSE_MAX_BYTES: usize = 32 * 1024 * 1024;

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn opt(v: &str) -> Option<String> {
    (!v.is_empty()).then(|| v.to_owned())
}

/// TS `actorId` — 객체(배열 포함)일 때만 `id` 를 읽는다.
fn actor_id(v: &Value) -> Option<String> {
    opt(s(v.get("id")?))
}

fn first_str(v: &Value) -> Option<String> {
    v.as_array()?
        .iter()
        .find_map(Value::as_str)
        .map(str::to_owned)
}

/// 글자 배열 칸 — 배열이 아니거나 글자가 아닌 것은 버린다.
fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect()
}

/// TS `referencedOp`.
fn referenced_op(obj: &Value) -> Option<String> {
    match s(&obj["type"]) {
        "decision" => first_str(&obj["chosenOps"]),
        "evidence" => first_str(&obj["forOps"]),
        _ => None,
    }
}

/// TS `AvcsLogEntry` 중 제안 조립(`buildProposals`)이 읽는 네 타입. 나머지 타입은 엔트리가 되지만 조립이 버린다.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Intent,
    Operation,
    Evidence,
    Decision,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    log_index: i64,
    oid: String,
    kind: Kind,
    actor_key_id: Option<String>,
    intent_oid: Option<String>,
    summary: String,
    /// `(changesBehavior, breaksPublicApi)` — operation 이 `effects` 를 선언했을 때만.
    effects: Option<(bool, bool)>,
    /// avcs 기록의 `createdAt` 그대로(낸 쪽이 적은 시각이다). 없으면 `None`.
    created_at: Option<String>,
    detail: Detail,
}

/// 타입마다 더 읽는 칸.
#[derive(Debug, Clone, PartialEq)]
enum Detail {
    None,
    /// operation — 바뀐 파일. avcs 의 작업 하나는 파일 하나만 바꾼다(`note` 는 없음)라 상한을 두지 않는다.
    File(FileChange),
    Evidence {
        for_ops: Vec<String>,
        kind: String,
        result: String,
    },
    Decision {
        chosen: Vec<String>,
        rejected: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct FileChange {
    /// `put`·`edit`·`delete`·`rename`.
    change: &'static str,
    path: String,
    /// 이름을 바꾼 작업의 옛 경로.
    from: Option<String>,
}

/// avcs `OperationBody` — 경로가 없으면 `target.entityId`(avcs `keysOf` 와 같다). 모르는 종류·`note` 는 `None`.
fn file_change(op: &Value) -> Option<FileChange> {
    let body = &op["body"];
    let target = || opt(s(&op["target"]["entityId"]));
    let change = match s(&body["kind"]) {
        "put_file" => "put",
        "edit_file" => "edit",
        "delete_file" => "delete",
        "rename_file" => "rename",
        _ => return None,
    };
    Some(FileChange {
        change,
        path: opt(s(&body["path"])).or_else(target)?,
        from: (change == "rename")
            .then(|| opt(s(&body["fromPath"])).or_else(target))
            .flatten(),
    })
}

/// TS `toEntries` — 조립이 쓰는 타입만. `intent_of_op` 는 op → intent.
fn to_entry(
    obj: &Value,
    oid: &str,
    log_index: i64,
    intent_of_op: &HashMap<String, Option<String>>,
) -> Option<Entry> {
    let via_op =
        |obj: &Value| referenced_op(obj).and_then(|r| intent_of_op.get(&r).cloned().flatten());
    let (kind, actor_key_id, intent_oid, summary, effects) = match s(&obj["type"]) {
        "intent" => (
            Kind::Intent,
            opt(s(&obj["owner"])),
            Some(oid.to_owned()),
            s(&obj["title"]).to_owned(),
            None,
        ),
        "operation" => {
            let eff = &obj["effects"];
            let declared = (eff.is_object() || eff.is_array()).then(|| {
                (
                    eff.get("changesBehavior") == Some(&Value::Bool(true)),
                    eff.get("breaksPublicApi") == Some(&Value::Bool(true)),
                )
            });
            (
                Kind::Operation,
                actor_id(&obj["actor"]),
                opt(s(&obj["intentOid"])),
                s(&obj["declaredPurpose"]).to_owned(),
                declared,
            )
        }
        "decision" => (
            Kind::Decision,
            actor_id(&obj["decidedBy"]),
            via_op(obj),
            s(&obj["reason"]).to_owned(),
            None,
        ),
        "evidence" => (
            Kind::Evidence,
            actor_id(&obj["producedBy"]),
            via_op(obj),
            format!("{} {}", s(&obj["kind"]), s(&obj["result"]))
                .trim()
                .to_owned(),
            None,
        ),
        _ => return None,
    };
    let detail = match kind {
        Kind::Intent => Detail::None,
        Kind::Operation => file_change(obj).map_or(Detail::None, Detail::File),
        Kind::Evidence => Detail::Evidence {
            for_ops: strs(&obj["forOps"]),
            kind: s(&obj["kind"]).to_owned(),
            result: s(&obj["result"]).to_owned(),
        },
        Kind::Decision => Detail::Decision {
            chosen: strs(&obj["chosenOps"]),
            rejected: strs(&obj["rejectedOps"]),
        },
    };
    Some(Entry {
        log_index,
        oid: oid.to_owned(),
        kind,
        actor_key_id,
        intent_oid,
        summary,
        effects,
        created_at: opt(s(&obj["createdAt"])),
        detail,
    })
}

// ---- avcs HTTP(TS `client.ts`) ----

type Http = crate::avcs_http::AvcsClient;

struct Got {
    status: u16,
    etag: Option<String>,
    bytes: Bytes,
}

async fn http(
    client: &Http,
    method: hyper::Method,
    url: String,
    body: Option<Value>,
    if_none_match: Option<&str>,
) -> Result<Got, String> {
    let mut req = hyper::Request::builder().method(method).uri(url);
    if let Some(e) = if_none_match {
        req = req.header("if-none-match", e);
    }
    let payload = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Bytes::from(b.to_string())
        }
        None => Bytes::new(),
    };
    let req = req.body(Full::new(payload)).map_err(|e| e.to_string())?;
    let work = async {
        let res = client.request(req).await.map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let etag = res
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        // 응답 크기 상한 — 넘으면 그 저장소만 `unreachable`(메모리를 avcs 응답 크기에 맡기지 않는다).
        let bytes = http_body_util::Limited::new(res.into_body(), RESPONSE_MAX_BYTES)
            .collect()
            .await
            .map_err(|e| e.to_string())?
            .to_bytes();
        Ok(Got {
            status,
            etag,
            bytes,
        })
    };
    tokio::time::timeout(TIMEOUT, work)
        .await
        .map_err(|_| "timeout".to_owned())?
}

fn parse(got: &Got, what: &str) -> Result<Value, String> {
    if !(200..300).contains(&got.status) {
        return Err(format!("avcs {what} failed: {}", got.status));
    }
    serde_json::from_slice(&got.bytes).map_err(|e| e.to_string())
}

/// TS `fetchObjects`.
async fn fetch_objects(
    client: &Http,
    base: &str,
    repo: &str,
    oids: &[String],
) -> Result<HashMap<String, Value>, String> {
    let mut out = HashMap::new();
    for chunk in oids.chunks(FETCH_CHUNK) {
        let got = http(
            client,
            hyper::Method::POST,
            format!("{base}/{}/objects/fetch", repo_path(repo)),
            Some(json!({ "oids": chunk })),
            None,
        )
        .await?;
        let body = parse(&got, "objects/fetch")?;
        let Some(objects) = body["objects"].as_array() else {
            return Err("avcs objects/fetch: no objects".to_owned());
        };
        for o in objects {
            if let Some(oid) = o["oid"].as_str() {
                out.insert(oid.to_owned(), o.clone());
            }
        }
        if body["truncated"].as_bool() == Some(true) {
            break;
        }
    }
    Ok(out)
}

fn type_of_oid(oid: &str) -> &str {
    match oid.find('_') {
        Some(i) if i > 0 => &oid[..i],
        _ => "",
    }
}

/// TS `fetchSince` — 엔트리와 다음 커서.
async fn fetch_since(
    client: &Http,
    base: &str,
    repo: &str,
    since: i64,
) -> Result<(Vec<Entry>, i64), String> {
    let got = http(
        client,
        hyper::Method::GET,
        format!("{base}/{}/sync?since={since}", repo_path(repo)),
        None,
        None,
    )
    .await?;
    let body = parse(&got, "sync")?;
    let cursor = body["cursor"].as_i64().unwrap_or(0);
    let oids: Vec<String> = match &body["oids"] {
        Value::Null => vec![],
        Value::Array(a) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or("avcs sync: bad oid"))
            .collect::<Result<_, _>>()?,
        _ => return Err("avcs sync: bad oids".to_owned()),
    };
    // logIndex는 필터 전 objlog 위치다.
    let wanted: Vec<(String, i64)> = oids
        .into_iter()
        .enumerate()
        .map(|(i, o)| (o, since + i as i64 + 1))
        .filter(|(o, _)| PROJECTED.contains(&type_of_oid(o)))
        .collect();
    if wanted.is_empty() {
        return Ok((vec![], cursor));
    }
    let want_oids: Vec<String> = wanted.iter().map(|(o, _)| o.clone()).collect();
    let objects = fetch_objects(client, base, repo, &want_oids).await?;

    // op → intent. 이번 배치의 operation 에서 먼저 채우고, 앞선 배치에 있던 op 는 모아서 한 번 더 받는다.
    let mut intent_of_op: HashMap<String, Option<String>> = HashMap::new();
    for (oid, obj) in &objects {
        if s(&obj["type"]) == "operation" {
            intent_of_op.insert(oid.clone(), opt(s(&obj["intentOid"])));
        }
    }
    let missing: BTreeSet<String> = objects
        .values()
        .filter_map(referenced_op)
        .filter(|r| !intent_of_op.contains_key(r))
        .collect();
    if !missing.is_empty() {
        let more: Vec<String> = missing.into_iter().collect();
        for (oid, obj) in fetch_objects(client, base, repo, &more).await? {
            if s(&obj["type"]) == "operation" {
                intent_of_op.insert(oid, opt(s(&obj["intentOid"])));
            }
        }
    }

    let mut entries = vec![];
    let mut next = cursor;
    for (oid, log_index) in &wanted {
        let Some(obj) = objects.get(oid) else {
            // 배치가 실어오지 못한 객체 — 커서를 이 앞에 세워 다음에 다시 받는다.
            next = next.min(log_index - 1);
            break;
        };
        entries.extend(to_entry(obj, oid, *log_index, &intent_of_op));
    }
    Ok((entries, next))
}

/// TS `AvcsReduced` 중 조립이 읽는 칸.
#[derive(Debug, Clone, Default, PartialEq)]
struct Reduced {
    cursor: Value,
    materializer: String,
    tree_hash: String,
    statuses: Value,
    blocked: Value,
    conflicts: Vec<Value>,
    etag: Option<String>,
}

fn reduced_of(body: &Value, etag: Option<String>) -> Result<Reduced, String> {
    if body.is_null() {
        return Err("avcs reduced: null body".to_owned());
    }
    Ok(Reduced {
        cursor: if body["cursor"].is_number() {
            body["cursor"].clone()
        } else {
            json!(0)
        },
        materializer: s(&body["materializer"]).to_owned(),
        tree_hash: s(&body["treeHash"]).to_owned(),
        statuses: body["statuses"].clone(),
        blocked: body["blockedReasons"].clone(),
        conflicts: body["conflicts"].as_array().cloned().unwrap_or_default(),
        etag,
    })
}

enum ReducedRead {
    NotModified,
    Missing,
    Got(Box<Reduced>),
}

/// TS `fetchReduced` — 304 는 「안 바뀜」, 404 는 「환원 평면 없음」(오류 아님).
async fn fetch_reduced(
    client: &Http,
    base: &str,
    repo: &str,
    etag: Option<&str>,
) -> Result<ReducedRead, String> {
    let got = http(
        client,
        hyper::Method::GET,
        format!("{base}/{}/reduced?view=main", repo_path(repo)),
        None,
        etag.filter(|e| !e.is_empty()),
    )
    .await?;
    match got.status {
        304 => Ok(ReducedRead::NotModified),
        404 => Ok(ReducedRead::Missing),
        _ => {
            let body = parse(&got, "reduced")?;
            Ok(ReducedRead::Got(Box::new(reduced_of(
                &body,
                got.etag.clone(),
            )?)))
        }
    }
}

// ---- 조립(TS `proposals.ts`) ----

struct Op {
    oid: String,
    purpose: String,
    actor: Option<String>,
    status: Value,
    blocked: Value,
    effects: Option<(bool, bool)>,
    evidence: Vec<Value>,
    created_at: Option<String>,
    file: Option<FileChange>,
}

impl Op {
    /// 규칙이 막은 작업인가. avcs 는 정책 규칙이 막을 때만 `blockedReasons` 를 적는다 — 사람의 결정으로 거부된 작업과
    /// 자동 판정에서 밀린 작업은 `rejected` 이지만 까닭이 없다. 저장소 멤버가 아닌 쪽의 변경(`quarantined`)은 까닭이
    /// 있어도 먼저 검토를 기다리는 것이라 여기 들지 않는다.
    fn blocked_by_rule(&self) -> bool {
        self.status == "rejected" && self.blocked.as_str().is_some_and(|b| !b.is_empty())
    }
}

struct Proposal {
    intent_oid: String,
    title: String,
    owner: Option<String>,
    last_log_index: i64,
    created_at: Option<String>,
    ops: Vec<Op>,
    decisions: Vec<Value>,
    conflicts: Vec<Value>,
}

fn state_order(state: &str) -> u8 {
    match state {
        "needs_decision" => 0,
        "check_failed" => 1,
        "open" => 2,
        "unknown" => 3,
        "accepted" => 4,
        _ => 5,
    }
}

/// TS `stateOf` — 막는 것이 이긴다.
fn state_of(p: &Proposal, has_reduced: bool) -> &'static str {
    if !has_reduced {
        return "unknown";
    }
    if !p.conflicts.is_empty() {
        return "needs_decision";
    }
    let st: Vec<&str> = p
        .ops
        .iter()
        .map(|o| o.status.as_str().unwrap_or("\u{0}"))
        .collect();
    if st.contains(&"needs_decision") {
        return "needs_decision";
    }
    if st.contains(&"quarantined") {
        return "check_failed";
    }
    if st.iter().any(|x| *x == "proposed" || *x == "validating") {
        return "open";
    }
    if st.is_empty() {
        return "open";
    }
    if st.iter().all(|x| *x == "accepted") {
        return "accepted";
    }
    if st.iter().all(|x| *x == "rejected" || *x == "superseded") {
        return "rejected";
    }
    "open"
}

fn effects_json(e: (bool, bool)) -> Value {
    json!({ "changesBehavior": e.0, "breaksPublicApi": e.1 })
}

/// JS `a ?? null` — 없는 칸은 null.
fn or_null(map: &Value, key: &str) -> Value {
    map.get(key).cloned().unwrap_or(Value::Null)
}

/// TS `buildProposals` → `{ proposals, reducedAt }` 와 그 안의 actor 키.
fn build(
    entries: &[Entry],
    reduced: Option<&Reduced>,
    keys: &mut BTreeSet<String>,
) -> (Value, Value) {
    let mut props: Vec<Proposal> = vec![];
    let mut by_intent: HashMap<String, usize> = HashMap::new();
    // op oid → (제안, 그 안의 op 자리). 같은 oid 가 다시 오면 뒤 것이 이긴다(TS `opIndex.set`).
    let mut op_index: HashMap<String, (usize, usize)> = HashMap::new();
    let null = Value::Null;
    let statuses = reduced.map_or(&null, |r| &r.statuses);
    let blocked = reduced.map_or(&null, |r| &r.blocked);

    for e in entries {
        if e.kind == Kind::Intent {
            let p = Proposal {
                intent_oid: e.oid.clone(),
                title: e.summary.clone(),
                owner: e.actor_key_id.clone(),
                last_log_index: e.log_index,
                created_at: e.created_at.clone(),
                ops: vec![],
                decisions: vec![],
                conflicts: vec![],
            };
            match by_intent.get(&e.oid) {
                Some(&i) => {
                    op_index.retain(|_, (pi, _)| *pi != i);
                    props[i] = p;
                }
                None => {
                    by_intent.insert(e.oid.clone(), props.len());
                    props.push(p);
                }
            }
            continue;
        }
        let Some(&i) = e.intent_oid.as_ref().and_then(|o| by_intent.get(o)) else {
            continue;
        };
        let p = &mut props[i];
        p.last_log_index = p.last_log_index.max(e.log_index);
        if e.kind == Kind::Operation {
            op_index.insert(e.oid.clone(), (i, p.ops.len()));
            p.ops.push(Op {
                oid: e.oid.clone(),
                purpose: e.summary.clone(),
                actor: e.actor_key_id.clone(),
                status: or_null(statuses, &e.oid),
                blocked: or_null(blocked, &e.oid),
                effects: e.effects,
                evidence: vec![],
                created_at: e.created_at.clone(),
                file: match &e.detail {
                    Detail::File(f) => Some(f.clone()),
                    _ => None,
                },
            });
        }
    }

    // 검증·결정은 작업을 다 세운 뒤에 붙인다 — 로그에서 가리키는 작업보다 먼저 나와도 제자리를 찾는다.
    for e in entries {
        match &e.detail {
            // 검증은 `forOps` 가 가리키는 작업마다 붙는다. 가리키는 작업이 목록에 없으면 싣지 않는다 — 다른 작업에
            // 붙이면 그 작업이 검증된 것처럼 읽힌다.
            Detail::Evidence {
                for_ops,
                kind,
                result,
            } => {
                let mut seen = HashSet::new();
                for (pi, oi) in for_ops.iter().filter_map(|o| op_index.get(o).copied()) {
                    if !seen.insert((pi, oi)) {
                        continue;
                    }
                    let p = &mut props[pi];
                    p.last_log_index = p.last_log_index.max(e.log_index);
                    p.ops[oi].evidence.push(json!({
                        "oid": e.oid, "summary": e.summary, "actorKeyId": e.actor_key_id,
                        "kind": kind, "result": result, "createdAt": e.created_at,
                    }));
                    keys.extend(e.actor_key_id.clone());
                }
            }
            // 결정은 고른 작업과 버린 작업이 든 제안마다 한 번씩 붙는다 — 고른 것 없이 거절만 한 결정도 그 제안에 선다.
            Detail::Decision { chosen, rejected } => {
                let mut seen = HashSet::new();
                for (pi, _) in chosen
                    .iter()
                    .chain(rejected)
                    .filter_map(|o| op_index.get(o).copied())
                {
                    if !seen.insert(pi) {
                        continue;
                    }
                    let p = &mut props[pi];
                    p.last_log_index = p.last_log_index.max(e.log_index);
                    p.decisions.push(json!({
                        "oid": e.oid, "reason": e.summary, "decidedByKeyId": e.actor_key_id,
                        "decidedAt": e.created_at, "chosenOps": chosen, "rejectedOps": rejected,
                    }));
                    keys.extend(e.actor_key_id.clone());
                }
            }
            Detail::None | Detail::File(_) => {}
        }
    }

    for c in reduced.map_or(&[][..], |r| &r.conflicts) {
        let mut seen: HashSet<usize> = HashSet::new();
        for o in c["options"].as_array().into_iter().flatten() {
            let Some(&(pi, _)) = o["opOid"].as_str().and_then(|oid| op_index.get(oid)) else {
                continue;
            };
            if !seen.insert(pi) {
                continue;
            }
            let mut m = Map::new();
            // `kind`: `concurrent_write`(규칙이 우열을 못 가림)·`needs_human`(규칙상, 또는 같은 줄이 겹쳐 사람이 정함).
            for k in ["id", "key", "reason", "kind"] {
                if let Some(v) = c.get(k) {
                    m.insert(k.to_owned(), v.clone());
                }
            }
            // 고를 후보 수 — 1 이면 겹친 상대 없이 사람이 정할 일이다. 후보는 모두 이 저장소의 작업이다.
            let options: HashSet<&str> = c["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["opOid"].as_str())
                .collect();
            m.insert("optionCount".into(), json!(options.len()));
            props[pi].conflicts.push(Value::Object(m));
        }
    }

    let mut out: Vec<(u8, i64, Value)> = props
        .into_iter()
        .map(|p| {
            let state = state_of(&p, reduced.is_some());
            let declared: Vec<(bool, bool)> = p.ops.iter().filter_map(|o| o.effects).collect();
            let effects = if declared.is_empty() {
                Value::Null
            } else {
                effects_json((declared.iter().any(|e| e.0), declared.iter().any(|e| e.1)))
            };
            keys.extend(p.owner.clone());
            // 작업 하나라도 규칙에 막혔는가. `state` 는 그대로 둔다 — 이미 깔린 앱은 모르는 상태 값에 문구가 없다.
            // 화면이 이름을 고르는 순서: `needs_decision`(사람이 지금 고를 것이 있다) → 이 칸 → 나머지 `state`.
            let blocked_by_rule = p.ops.iter().any(Op::blocked_by_rule);
            let ops: Vec<Value> = p
                .ops
                .into_iter()
                .map(|o| {
                    keys.extend(o.actor.clone());
                    let by_rule = o.blocked_by_rule();
                    let files: Vec<Value> = o
                        .file
                        .into_iter()
                        .map(|f| json!({ "path": f.path, "change": f.change, "fromPath": f.from }))
                        .collect();
                    let mut m = Map::new();
                    m.insert("oid".into(), json!(o.oid));
                    m.insert("purpose".into(), json!(o.purpose));
                    m.insert("actorKeyId".into(), json!(o.actor));
                    m.insert("status".into(), o.status);
                    m.insert("blockedReason".into(), o.blocked);
                    if let Some(e) = o.effects {
                        m.insert("effects".into(), effects_json(e));
                    }
                    m.insert("evidence".into(), Value::Array(o.evidence));
                    m.insert("blockedByRule".into(), json!(by_rule));
                    m.insert("createdAt".into(), json!(o.created_at));
                    m.insert("files".into(), Value::Array(files));
                    Value::Object(m)
                })
                .collect();
            let v = json!({
                "intentOid": p.intent_oid,
                "title": p.title,
                "ownerKeyId": p.owner,
                "lastLogIndex": p.last_log_index,
                "ops": ops,
                "decisions": p.decisions,
                "state": state,
                "conflicts": p.conflicts,
                "effects": effects,
                "createdAt": p.created_at,
                "blockedByRule": blocked_by_rule,
            });
            (state_order(state), p.last_log_index, v)
        })
        .collect();
    // 안정 정렬 — 같은 자리는 로그에 나온 순서 그대로(JS `sort` 와 같다).
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let reduced_at = reduced.map_or(
        Value::Null,
        |r| json!({ "cursor": r.cursor, "materializer": r.materializer, "treeHash": r.tree_hash }),
    );
    (
        Value::Array(out.into_iter().map(|x| x.2).collect()),
        reduced_at,
    )
}

// ---- 읽기(TS `ProposalReader`) ----

#[derive(Default)]
struct Cache {
    logs: HashMap<String, (Vec<Entry>, i64)>,
    reductions: HashMap<String, Option<Reduced>>,
}

#[derive(Clone)]
pub struct CollabState {
    pub read: PgPool,
    client: Http,
    /// 커서·ETag 를 읽을 때와 결과를 붙일 때만 잠깐 쥔다 — avcs 호출 동안에는 놓는다(느린 avcs 뒤에 협업 요청이 줄 서지 않게).
    /// 같은 구간을 두 요청이 겹쳐 붙이지 않도록, 붙일 때 커서가 읽은 때 그대로인지 본다([`read_repo`]).
    cache: Arc<tokio::sync::Mutex<Cache>>,
}

impl CollabState {
    pub fn new(read: PgPool) -> Self {
        Self {
            read,
            client: crate::avcs_http::client(),
            cache: Arc::default(),
        }
    }
}

async fn read_repo(
    client: &Http,
    cache: &tokio::sync::Mutex<Cache>,
    base: &str,
    repo: &str,
    keys: &mut BTreeSet<String>,
) -> Result<(Value, Value), String> {
    let key = format!("{base} {repo} main");
    // 1) 잠깐 쥐고 커서·ETag 만 읽는다.
    let (since, cached) = {
        let c = cache.lock().await;
        (
            c.logs.get(&key).map_or(0, |l| l.1),
            c.reductions.get(&key).cloned().flatten(),
        )
    };
    // 2) 잠금 없이 avcs 를 읽는다.
    let (entries, next) = fetch_since(client, base.trim_end_matches('/'), repo, since).await?;
    let etag = cached.as_ref().and_then(|r| r.etag.clone());
    let fetched = fetch_reduced(client, base.trim_end_matches('/'), repo, etag.as_deref()).await?;
    // 3) 다시 쥐고 붙인다. 그 사이 다른 요청이 커서를 옮겼으면 그쪽이 같은 구간을 이미 붙였다 — 이 조각은 버린다.
    let mut c = cache.lock().await;
    let log = c.logs.entry(key.clone()).or_default();
    if log.1 == since {
        log.0.extend(entries);
        log.1 = next;
    }
    let reduced = match fetched {
        // 304 — 그 사이 더 새 환원이 들어왔으면 그것을 쓴다.
        ReducedRead::NotModified => c.reductions.get(&key).cloned().flatten().or(cached),
        ReducedRead::Missing => None,
        ReducedRead::Got(r) => Some(*r),
    };
    c.reductions.insert(key.clone(), reduced.clone());
    let entries = &c.logs[&key].0;
    Ok(build(entries, reduced.as_ref(), keys))
}

/// 이름 글자의 ICU 뿌리 순서 1차 무게 — 기호(`_` `-` `.` `/`) < 숫자 < 글자(대소문자 같은 자리). 모르는 글자는 `None`.
fn icu_primary(b: u8) -> Option<u8> {
    Some(match b {
        b'_' => 0,
        b'-' => 1,
        b'.' => 2,
        b'/' => 3,
        b'0'..=b'9' => 10 + (b - b'0'),
        b'a'..=b'z' => 20 + (b - b'a'),
        b'A'..=b'Z' => 20 + (b - b'A'),
        _ => return None,
    })
}

/// TS 의 `localeCompare` 줄 세우기를 여기서 낼 수 있는 이름인가 — GitHub 이름에 쓰는 ASCII 글자뿐일 때다.
fn plain_name(repo: &str) -> bool {
    repo.bytes().all(|b| icu_primary(b).is_some())
}

/// [`plain_name`] 인 두 이름을 TS `a.localeCompare(b)`(ICU 뿌리 순서)와 같게 견준다.
///
/// 1차: 글자 무게를 앞에서부터(짧은 쪽이 앞). 1차가 전부 같으면(대소문자만 다른 이름) 3차: 처음 다른 자리에서 소문자가 앞.
/// 이 글자들에는 2차(악센트) 차이가 없다. 근거는 Node 로 구운 `golden/collab_repo_order.json` 이다.
fn icu_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| s.bytes().map(icu_primary).collect::<Vec<_>>();
    key(a).cmp(&key(b)).then_with(|| {
        a.bytes()
            .map(|c| c.is_ascii_uppercase())
            .cmp(b.bytes().map(|c| c.is_ascii_uppercase()))
    })
}

/// 바인딩 줄(나온 순서)을 저장소로 접는다 — `None` 이면 줄 세우기를 TS 에 맡긴다.
fn fold_repos(bound: Vec<(String, String)>) -> Option<Vec<(String, Vec<String>)>> {
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for (repo, channel) in bound {
        match out.iter_mut().find(|(r, _)| *r == repo) {
            Some((_, ids)) => ids.push(channel),
            None => out.push((repo, vec![channel])),
        }
    }
    if out.len() > 1 && !out.iter().all(|(r, _)| plain_name(r)) {
        return None;
    }
    out.sort_by(|a, b| icu_cmp(&a.0, &b.0));
    // 채널 행은 ORDER BY 없이 읽힌다 — 답의 `channelIds` 순서가 DB 계획에 따라 흔들리지 않게 정렬한다(TS 도 순서를 약속하지 않는다).
    for (_, ids) in &mut out {
        ids.sort();
    }
    Some(out)
}

/// 부른 계정(`$1`)이 볼 수 있는 채널의 저장소 바인딩.
fn bound_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select c.repo, c.id::text from channel c where c.repo is not null and c.kind = 'standard' and {}",
            super::channels::frag("channel_visible_c_p1uuid")
        )
    })
}

pub async fn proposals(
    State(st): State<Arc<CollabState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RequireAccount(me, _): RequireAccount,
    req: Request,
) -> Response {
    let to_ts = |req: Request| async {
        let (parts, _) = req.into_parts();
        crate::proxy::forward(ConnectInfo(peer), Request::from_parts(parts, Body::empty())).await
    };
    let app: Option<String> =
        match sqlx::query_scalar("select avcs_base_url from projection_config where id = true")
            .fetch_optional(&st.read)
            .await
        {
            Ok(v) => v.flatten(),
            Err(e) => return internal(e),
        };
    let env = crate::env_once::get(&crate::env_once::AVCS_BASE_URL).filter(|v| !v.is_empty());
    let Some(base) = resolve_url(env, app.as_deref()) else {
        return json_ok(r#"{"baseUrl":null,"configured":false,"repos":[]}"#.to_owned());
    };
    let bound: Vec<(String, String)> = match sqlx::query_as(bound_sql())
        .bind(&me.id)
        .fetch_all(&st.read)
        .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    let Some(by_repo) = fold_repos(bound) else {
        return to_ts(req).await;
    };

    let mut keys = BTreeSet::new();
    let mut repos = vec![];
    {
        for (repo, channel_ids) in by_repo {
            let mut repo_keys = BTreeSet::new();
            match read_repo(&st.client, &st.cache, &base, &repo, &mut repo_keys).await {
                Ok((proposals, reduced_at)) => {
                    keys.extend(repo_keys);
                    repos.push(json!({
                        "repo": repo, "channelIds": channel_ids, "error": null,
                        "proposals": proposals, "reducedAt": reduced_at,
                    }));
                }
                Err(e) => {
                    eprintln!("collab: repo read failed ({e})");
                    repos.push(json!({
                        "repo": repo, "channelIds": channel_ids, "error": "unreachable",
                        "proposals": [], "reducedAt": null,
                    }));
                }
            }
        }
    }

    let mut actors = Map::new();
    if !keys.is_empty() {
        let ids: Vec<String> = keys.into_iter().collect();
        let rows: Vec<(String, String)> = match sqlx::query_as(
            "select key_id, account_id::text from account_key where key_id = any($1::text[])",
        )
        .bind(ids)
        .fetch_all(&st.read)
        .await
        {
            Ok(v) => v,
            Err(e) => return internal(e),
        };
        for (k, a) in rows {
            actors.insert(k, json!(a));
        }
    }
    // 옛 앱은 `null` 만 「연결 안 함」으로 읽는다 — 관리자가 아니면 빈 글자로 준다.
    let shown = if me.is_admin { base.as_str() } else { "" };
    json_ok(
        json!({ "baseUrl": shown, "configured": true, "repos": repos, "actors": actors })
            .to_string(),
    )
}

pub fn routes(
    st: CollabState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<CollabState>>::new()
        .get("/collab/proposals", proposals)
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

    fn entries(objs: &[(&str, Value)], ops: &[(&str, &str)]) -> Vec<Entry> {
        let map: HashMap<String, Option<String>> = ops
            .iter()
            .map(|(o, i)| ((*o).to_owned(), Some((*i).to_owned())))
            .collect();
        objs.iter()
            .enumerate()
            .filter_map(|(i, (oid, o))| to_entry(o, oid, i as i64 + 1, &map))
            .collect()
    }

    #[test]
    fn tree_folds_like_ts() {
        let es = entries(
            &[
                (
                    "intent_a",
                    json!({"type": "intent", "owner": "k1", "title": "A"}),
                ),
                (
                    "intent_b",
                    json!({"type": "intent", "owner": "", "title": "B"}),
                ),
                (
                    "operation_1",
                    json!({"type": "operation", "actor": {"id": "k2"}, "intentOid": "intent_a",
                           "declaredPurpose": "p1", "effects": {"changesBehavior": true}}),
                ),
                (
                    "evidence_1",
                    json!({"type": "evidence", "forOps": ["operation_1"], "producedBy": {"id": "k3"},
                           "kind": "test", "result": "pass"}),
                ),
                (
                    "decision_1",
                    json!({"type": "decision", "chosenOps": ["operation_1"], "decidedBy": {"id": "k1"}, "reason": "ok"}),
                ),
                (
                    "operation_x",
                    json!({"type": "operation", "intentOid": "intent_gone", "declaredPurpose": "lost"}),
                ),
                ("lease_1", json!({"type": "lease", "writeScopes": ["a"]})),
            ],
            &[("operation_1", "intent_a")],
        );
        assert_eq!(es.len(), 6, "lease 는 조립 재료가 아니다");
        let mut keys = BTreeSet::new();
        // 환원 평면 없음 → 전부 unknown, 로그 늦은 것이 위.
        let (p, at) = build(&es, None, &mut keys);
        assert_eq!(at, Value::Null);
        assert_eq!(p[0]["intentOid"], "intent_a");
        assert_eq!(p[0]["state"], "unknown");
        assert_eq!(p[0]["lastLogIndex"], 5);
        assert_eq!(p[0]["ops"][0]["status"], Value::Null);
        assert_eq!(
            p[0]["ops"][0]["effects"],
            json!({"changesBehavior": true, "breaksPublicApi": false})
        );
        assert_eq!(p[0]["ops"][0]["evidence"][0]["summary"], "test pass");
        assert_eq!(p[0]["decisions"][0]["decidedByKeyId"], "k1");
        assert_eq!(p[1]["ownerKeyId"], Value::Null);
        assert_eq!(p[1]["effects"], Value::Null);
        assert_eq!(
            keys.into_iter().collect::<Vec<_>>(),
            ["k1", "k2", "k3"],
            "뿌리 없는 op 의 키는 없다"
        );

        // 환원 평면 — 충돌이 걸린 제안이 위로, op 없는 intent 는 open.
        let r = reduced_of(
            &json!({"cursor": 7, "materializer": "m", "treeHash": "t",
                    "statuses": {"operation_1": "accepted"},
                    "blockedReasons": {"operation_1": "why"},
                    "conflicts": [{"id": "c1", "key": "file:a", "kind": "k", "reason": "r",
                                   "options": [{"opOid": "operation_1"}, {"opOid": "operation_1"}, {"opOid": "nope"}]}]}),
            Some("e".into()),
        )
        .unwrap();
        let (p, at) = build(&es, Some(&r), &mut BTreeSet::new());
        assert_eq!(
            at,
            json!({"cursor": 7, "materializer": "m", "treeHash": "t"})
        );
        assert_eq!(p[0]["state"], "needs_decision");
        assert_eq!(
            p[0]["conflicts"],
            json!([{"id": "c1", "key": "file:a", "reason": "r", "kind": "k", "optionCount": 2}])
        );
        assert_eq!(p[0]["ops"][0]["blockedReason"], "why");
        assert_eq!(p[1]["state"], "open");
        let mut r2 = r.clone();
        r2.conflicts.clear();
        let (p, _) = build(&es, Some(&r2), &mut BTreeSet::new());
        assert_eq!(p[0]["intentOid"], "intent_b", "open 이 accepted 보다 위");
        assert_eq!(p[1]["state"], "accepted");
    }

    #[test]
    fn details_land_on_the_ops_they_name() {
        let es = entries(
            &[
                (
                    "intent_a",
                    json!({"type": "intent", "title": "A", "createdAt": "2026-01-01T00:00:00Z"}),
                ),
                ("intent_b", json!({"type": "intent", "title": "B"})),
                // 가리키는 작업보다 로그에 먼저 나온 검증.
                (
                    "evidence_1",
                    json!({"type": "evidence", "forOps": ["operation_1", "operation_3", "operation_1", "gone"],
                           "producedBy": {"id": "k3"}, "kind": "unit_test", "result": "partial",
                           "detail": "not sent", "createdAt": "2026-01-03T00:00:00Z"}),
                ),
                (
                    "operation_1",
                    json!({"type": "operation", "intentOid": "intent_a", "createdAt": "2026-01-02T00:00:00Z",
                           "body": {"kind": "edit_file", "path": "a.rs"}}),
                ),
                (
                    "operation_2",
                    json!({"type": "operation", "intentOid": "intent_a",
                           "body": {"kind": "rename_file", "fromPath": "b.rs", "path": "c.rs"}}),
                ),
                (
                    "operation_3",
                    json!({"type": "operation", "intentOid": "intent_b", "target": {"entityId": "d.rs"},
                           "body": {"kind": "delete_file"}}),
                ),
                (
                    "operation_4",
                    json!({"type": "operation", "intentOid": "intent_b", "body": {"kind": "note"}}),
                ),
                // 고른 것 없이 거절만 한 결정.
                (
                    "decision_1",
                    json!({"type": "decision", "chosenOps": [], "rejectedOps": ["operation_3", "operation_4"],
                           "decidedBy": {"id": "k9"}, "reason": "no", "createdAt": "2026-01-04T00:00:00Z"}),
                ),
                // 두 제안에 걸친 결정.
                (
                    "decision_2",
                    json!({"type": "decision", "chosenOps": ["operation_1"], "rejectedOps": ["operation_3"],
                           "decidedBy": {"id": "k1"}, "reason": "pick"}),
                ),
                (
                    "evidence_2",
                    json!({"type": "evidence", "forOps": ["gone"], "kind": "lint", "result": "pass"}),
                ),
            ],
            &[],
        );
        let mut keys = BTreeSet::new();
        let (p, _) = build(&es, None, &mut keys);
        let by = |id: &str| {
            p.as_array()
                .unwrap()
                .iter()
                .find(|x| x["intentOid"] == id)
                .unwrap()
                .clone()
        };
        let (a, b) = (by("intent_a"), by("intent_b"));
        assert_eq!(a["createdAt"], "2026-01-01T00:00:00Z");
        assert_eq!(b["createdAt"], Value::Null);
        assert_eq!(a["ops"][0]["createdAt"], "2026-01-02T00:00:00Z");
        assert_eq!(
            a["ops"][0]["files"],
            json!([{"path": "a.rs", "change": "edit", "fromPath": null}])
        );
        assert_eq!(
            a["ops"][1]["files"],
            json!([{"path": "c.rs", "change": "rename", "fromPath": "b.rs"}])
        );
        assert_eq!(
            b["ops"][0]["files"],
            json!([{"path": "d.rs", "change": "delete", "fromPath": null}])
        );
        assert_eq!(b["ops"][1]["files"], json!([]));
        let ev = json!([{"oid": "evidence_1", "summary": "unit_test partial", "actorKeyId": "k3",
                         "kind": "unit_test", "result": "partial", "createdAt": "2026-01-03T00:00:00Z"}]);
        assert_eq!(a["ops"][0]["evidence"], ev);
        assert_eq!(b["ops"][0]["evidence"], ev);
        assert_eq!(
            a["ops"][1]["evidence"],
            json!([]),
            "마지막 작업에 붙지 않는다"
        );
        assert_eq!(b["ops"][1]["evidence"], json!([]));
        assert_eq!(a["decisions"].as_array().unwrap().len(), 1);
        assert_eq!(
            b["decisions"][0],
            json!({"oid": "decision_1", "reason": "no", "decidedByKeyId": "k9",
                   "decidedAt": "2026-01-04T00:00:00Z", "chosenOps": [],
                   "rejectedOps": ["operation_3", "operation_4"]})
        );
        assert_eq!(b["decisions"][1]["oid"], "decision_2");
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["k1", "k3", "k9"]);
    }

    #[test]
    fn rule_block_is_told_apart_from_a_rejection() {
        let es = entries(
            &[
                ("intent_a", json!({"type": "intent", "title": "A"})),
                (
                    "operation_1",
                    json!({"type": "operation", "intentOid": "intent_a"}),
                ),
                (
                    "operation_2",
                    json!({"type": "operation", "intentOid": "intent_a"}),
                ),
            ],
            &[],
        );
        let look = |statuses: Value, blocked: Value, conflicts: Value| {
            let r = reduced_of(
                &json!({"statuses": statuses, "blockedReasons": blocked, "conflicts": conflicts}),
                None,
            )
            .unwrap();
            let p = build(&es, Some(&r), &mut BTreeSet::new()).0[0].clone();
            (
                p["state"].as_str().unwrap().to_owned(),
                p["blockedByRule"].as_bool().unwrap(),
                p["ops"][0]["blockedByRule"].as_bool().unwrap(),
            )
        };
        let mixed = json!({"operation_1": "rejected", "operation_2": "accepted"});
        let all = json!({"operation_1": "rejected", "operation_2": "rejected"});
        let why = json!({"operation_1": "rule x: missing trusted unit_test=pass"});
        // 작업 하나만 막혀도 제안이 막힘이다. `state` 는 옛 앱이 아는 값 그대로다.
        assert_eq!(
            look(mixed.clone(), why.clone(), json!([])),
            ("open".into(), true, true)
        );
        assert_eq!(
            look(all.clone(), why.clone(), json!([])),
            ("rejected".into(), true, true)
        );
        // 사람이 거부했거나 자동 판정에서 밀린 것은 까닭이 없다.
        assert_eq!(
            look(all, json!({}), json!([])),
            ("rejected".into(), false, false)
        );
        // 멤버가 아닌 쪽의 변경은 까닭이 있어도 「검토 기다림」이다.
        assert_eq!(
            look(
                json!({"operation_1": "quarantined", "operation_2": "accepted"}),
                why.clone(),
                json!([])
            ),
            ("check_failed".into(), false, false)
        );
        // 충돌과 겹치면 둘 다 보인다 — 화면은 `needs_decision` 을 먼저 고른다.
        assert_eq!(
            look(
                mixed,
                why,
                json!([{"id": "c", "key": "file:a", "kind": "needs_human", "options": [{"opOid": "operation_2"}]}])
            ),
            ("needs_decision".into(), true, true)
        );
    }

    #[test]
    fn repo_fold_and_order_guard() {
        let b = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(r, c)| ((*r).to_owned(), (*c).to_owned()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fold_repos(b(&[("o/b", "1"), ("o/a", "2"), ("o/b", "3")])),
            Some(vec![
                ("o/a".to_owned(), vec!["2".to_owned()]),
                ("o/b".to_owned(), vec!["1".to_owned(), "3".to_owned()]),
            ])
        );
        assert_eq!(
            fold_repos(b(&[("o/a", "9"), ("o/a", "1"), ("o/a", "5")])),
            Some(vec![(
                "o/a".to_owned(),
                vec!["1".to_owned(), "5".to_owned(), "9".to_owned()]
            )]),
            "채널 id 는 읽힌 순서가 아니라 정렬해 낸다"
        );
        let order = |v: &[(&str, &str)]| {
            fold_repos(b(v)).map(|o| o.into_iter().map(|(r, _)| r).collect::<Vec<_>>())
        };
        assert_eq!(
            order(&[
                ("o/B", "1"),
                ("o/b", "2"),
                ("o/a_b", "3"),
                ("o/a", "4"),
                ("o/a-b", "5")
            ]),
            Some(vec![
                "o/a".into(),
                "o/a_b".into(),
                "o/a-b".into(),
                "o/b".into(),
                "o/B".into()
            ]),
            "대문자·밑줄은 TS(ICU) 순서로 — 바이트 순서가 아니다"
        );
        for odd in ["o/한글", "o/a b", "o/a@b", "o/é", "o/a+b", ""] {
            let got = fold_repos(b(&[(odd, "1"), ("o/a", "2")]));
            assert_eq!(
                got.is_none(),
                !odd.is_empty(),
                "{odd:?}: 그 밖의 글자는 TS 로"
            );
        }
        assert!(
            fold_repos(b(&[("O/Weird_", "1")])).is_some(),
            "하나뿐이면 순서가 없다"
        );
        assert!(reduced_of(&Value::Null, None).is_err());
    }

    /// 골든은 `packages/server/test/rustCollabRepoOrderGolden.test.ts` 가 Node 의 `localeCompare` 로 굽는다.
    #[test]
    fn repo_order_matches_ts_golden() {
        let v: Value = serde_json::from_str(include_str!("../../golden/collab_repo_order.json"))
            .expect("golden/collab_repo_order.json");
        let sorted: Vec<&str> = v["sorted"]
            .as_array()
            .expect("sorted")
            .iter()
            .map(|x| x.as_str().expect("name"))
            .collect();
        assert!(sorted.len() > 700, "골든이 비었다");
        assert!(sorted.iter().all(|n| plain_name(n)));
        // 모든 쌍 — 골든에서 앞선 이름은 여기서도 앞선다(같다고 치는 쌍도 없다).
        for (i, a) in sorted.iter().enumerate() {
            for b in &sorted[i + 1..] {
                assert_eq!(icu_cmp(a, b), std::cmp::Ordering::Less, "{a:?} < {b:?}");
                assert_eq!(icu_cmp(b, a), std::cmp::Ordering::Greater, "{b:?} > {a:?}");
            }
        }
        // 실제 길(`fold_repos`)로도 — 뒤집어 넣어도 골든 순서로 나온다.
        let bound = sorted
            .iter()
            .rev()
            .map(|r| ((*r).to_owned(), "c".to_owned()))
            .collect();
        let got = fold_repos(bound).expect("전부 아는 글자");
        let got: Vec<&str> = got.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(got, sorted);
    }
}
