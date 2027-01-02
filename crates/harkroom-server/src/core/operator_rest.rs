//! `/operators*` REST 8개(C2a, TS `routes/operatorRoutes.ts`). 소켓과 같은 프로세스에 둬야 하는 까닭: 폐기(DELETE·claim
//! `replaces`)는 허브의 소켓을 4401 로 끊고, 목록·self·능력은 허브가 든 「지금 붙어 있나·박동」을 싣는다.
//!
//! 순서는 TS 와 같다: fastify 본문 읽기 → preHandler(인증·권한) → zod. 거절 상태·코드는 같고 문구(zod 의 issue 목록)는 다르다.
//! 이벤트는 이 프로세스의 허브로 낸다(TS `emitEvent` 와 같은 꼴) — core=rust 에서 `/ws` 를 답하는 쪽이 여기다.
use super::operator::OperatorCore;
use crate::auth::{Account, Auth, RequireAccount, RequireOperator};
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::perm::{Target, TargetKind, can, require_cap};
use crate::write::{AuditEntry, Body, read_body, record_audit};
use crate::writes_settings::{ip_of, js_len};
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const REGISTER_CODE_TTL: Duration = Duration::from_secs(5 * 60);
/// TS `UPGRADE_HISTORY_MAX`.
const UPGRADE_HISTORY_MAX: i64 = 20;
/// shared `OPERATOR_LABEL_MAX`.
pub const OPERATOR_LABEL_MAX: usize = 64;

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}
macro_rules! db {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return internal(e),
        }
    };
}

/// TS `OP_COLS` 를 JSON 한 줄로(칸 순서도 같다).
macro_rules! op_json {
    ($p:literal) => {
        concat!(
            "json_build_object('id', ",
            $p,
            "id, 'ownerAccountId', ",
            $p,
            "owner_account_id, 'name', ",
            $p,
            "name, 'createdAt', ",
            crate::iso!("created_at"),
            ", 'lastSeenAt', ",
            crate::iso!("last_seen_at"),
            ", 'revokedAt', ",
            crate::iso!("revoked_at"),
            ", 'version', ",
            $p,
            "version, 'label', ",
            $p,
            "label, 'machineId', ",
            $p,
            "machine_id, 'platform', ",
            $p,
            "platform, 'arch', ",
            $p,
            "arch, 'installKind', ",
            $p,
            "install_kind, 'updateChannel', ",
            $p,
            "update_channel)::text"
        )
    };
}

fn rand_b64url(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("os random");
    crate::inbox_today::b64url(&b)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

struct CodeEntry {
    owner: String,
    code_id: String,
    expires: Instant,
}

/// TS `createRegisterCodes` — 1회용, TTL. `codeId` 는 코드와 따로 뽑는다(이벤트로 퍼져도 코드를 되짚을 수 없다).
pub struct RegisterCodes {
    ttl: Duration,
    live: Mutex<HashMap<String, CodeEntry>>,
}

impl RegisterCodes {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            live: Mutex::new(HashMap::new()),
        }
    }
    pub fn issue(&self, owner: &str) -> (String, String) {
        let code = format!("hkreg_{}", rand_b64url(16));
        let code_id = rand_b64url(9);
        let now = Instant::now();
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        // TS 는 지난 코드를 쓰일 때까지 들고 있다 — 여기선 낼 때 만료분을 걷는다(같은 답, 메모리만 다르다).
        live.retain(|_, e| e.expires > now);
        live.insert(
            code.clone(),
            CodeEntry {
                owner: owner.to_owned(),
                code_id: code_id.clone(),
                expires: now + self.ttl,
            },
        );
        (code, code_id)
    }
    /// 있든 없든 지운다 — 두 번째 시도는 언제나 실패다. `(owner, codeId)`.
    pub fn consume(&self, code: &str) -> Option<(String, String)> {
        let e = self
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(code)?;
        (e.expires >= Instant::now()).then_some((e.owner, e.code_id))
    }
}

fn bad_request(msg: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "bad_request", msg)
}
fn not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "그런 오퍼레이터가 없다")
}
pub(super) fn json_text(body: String) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

/// 박동에서 기기 주인만 보는 칸(`mcp`·`mixedTurns`)을 남에게는 뺀다. viewer 가 없으면 그대로다.
fn for_viewer(mut status: Value, owner: &str, viewer: Option<&str>) -> Value {
    if let (Some(v), Value::Object(m)) = (viewer, &mut status)
        && v != owner
    {
        m.remove("mcp");
        m.remove("mixedTurns");
    }
    status
}

/// TS `view(row, viewer)` — 행 JSON 끝에 `online`·`status` 를 붙인다. 주인에게만 보내는 칸은 [`for_viewer`] 가 뺀다.
fn view(core: &OperatorCore, row: &str, viewer: Option<&str>) -> String {
    let parsed: Value = serde_json::from_str(row).unwrap_or(Value::Null);
    let id = parsed.get("id").and_then(Value::as_str).unwrap_or("");
    let owner = parsed
        .get("ownerAccountId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let status = for_viewer(core.hub.status(id).unwrap_or(Value::Null), owner, viewer);
    let head = row.strip_suffix('}').unwrap_or(row);
    format!(
        r#"{head},"online":{},"status":{status}}}"#,
        core.hub.is_online(id)
    )
}

/// 본문을 읽고(fastify) 인증을 꺼낸다 — 본문 오류가 인증 오류보다 먼저다.
#[allow(clippy::result_large_err)]
async fn body_auth(req: Request) -> Result<(Body, Auth, axum::http::request::Parts), Response> {
    let (parts, body) = req.into_parts();
    let body = read_body(&parts.headers, body).await?;
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    Ok((body, auth, parts))
}

fn op_target(id: &str) -> Target<'_> {
    Target {
        kind: TargetKind::Operator,
        id,
    }
}

/// `POST /operators/register-codes` — `operator.register`.
pub async fn register_code(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let (_, auth, _) = tri!(body_auth(req).await);
    let me: Account = tri!(require_cap(&core.pool, &auth, "operator.register", None).await);
    let (code, code_id) = core.codes.issue(&me.id);
    let expires = super::operator_hub::iso_from_ms(now_ms() + REGISTER_CODE_TTL.as_millis() as i64);
    json_text(json!({ "code": code, "codeId": code_id, "expiresAt": expires }).to_string())
}

/// zod `claimBody` — `{ code: startsWith('hkreg_'), name: 1..64, replaces?: uuid }`. 본문 없음은 `{}`.
pub fn parse_claim(body: &Body) -> Result<(String, String, Option<String>), &'static str> {
    let empty = serde_json::Map::new();
    let o = match body {
        Body::None => &empty,
        Body::Json(Value::Object(o)) => o,
        _ => return Err("Expected object"),
    };
    let code = match o.get("code") {
        Some(Value::String(c)) if c.starts_with("hkreg_") => c.clone(),
        _ => return Err("code"),
    };
    let name = match o.get("name") {
        Some(Value::String(n)) if (1..=64).contains(&js_len(n)) => n.clone(),
        _ => return Err("name"),
    };
    let replaces = match o.get("replaces") {
        None => None,
        Some(Value::String(r)) if is_zod_uuid(r) => Some(r.clone()),
        Some(_) => return Err("replaces"),
    };
    Ok((code, name, replaces))
}

/// 다시 등록한 기기(`$2`)가 옛 등록(`$1`)과 같은 기기라고 적는다. 여러 번 다시 등록해도 맨 처음 id 를 잇는다.
const FIRST_SQL: &str = "update operator n set first_operator_id = coalesce(o.first_operator_id, o.id) \
      from operator o where o.id = $1::uuid and n.id = $2::uuid";

/// `POST /operators/claim` — 인증 없음(코드가 인증). 새 행·옛 행 폐기·배정 이동·비밀 grant 세우기는 한 트랜잭션.
pub async fn claim(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let (body, _, parts) = tri!(body_auth(req).await);
    let (code, name, replaces) = tri!(parse_claim(&body).map_err(bad_request));
    let Some((owner, code_id)) = core.codes.consume(&code) else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "invalid_code",
            "등록 코드가 없거나 만료됐다",
        );
    };
    let token = format!("hkop_{}", rand_b64url(32));
    let hash = crate::auth::hash_token(&token);
    let mut tx = db!(core.write.begin().await);
    let mut row: String = db!(
        sqlx::query_scalar(concat!(
            "insert into operator (owner_account_id, name, token_hash) values ($1::uuid, $2, $3) returning ",
            op_json!("")
        ))
        .bind(&owner)
        .bind(&name)
        .bind(&hash)
        .fetch_one(&mut *tx)
        .await
    );
    let new_id = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|v| v["id"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut replaced: Option<(String, Vec<String>)> = None;
    let mut stopped: Vec<String> = Vec::new();
    if let Some(old) = &replaces {
        // 코드를 낸 사람의 것일 때만 폐기한다. 아니면 조용히 넘어간다(남의 id 를 떠보는 길이 되지 않게).
        let hit: Option<Option<String>> = db!(
            sqlx::query_scalar(
                "update operator set revoked_at = now() \
                  where id = $1::uuid and owner_account_id = $2::uuid and revoked_at is null returning label"
            )
            .bind(old)
            .bind(&owner)
            .fetch_optional(&mut *tx)
            .await
        );
        if let Some(label) = hit {
            db!(sqlx::query(FIRST_SQL)
                .bind(old)
                .bind(&new_id)
                .execute(&mut *tx)
                .await);
            db!(super::mcp_login_revoke::on_device_revoked(&mut tx, old).await);
            if let Some(label) = label {
                row = db!(sqlx::query_scalar(concat!(
                    "update operator set label = $2 where id = $1::uuid returning ",
                    op_json!("")
                ))
                .bind(&new_id)
                .bind(&label)
                .fetch_one(&mut *tx)
                .await);
            }
            // 「사용량 올리기」를 꺼 둔 기기는 다시 등록해도 꺼져 있다.
            db!(sqlx::query(
                "update operator n set usage_upload = false from operator o \
                      where n.id = $2::uuid and o.id = $1::uuid and not o.usage_upload"
            )
            .bind(old)
            .bind(&new_id)
            .execute(&mut *tx)
            .await);
            let moved: Vec<String> = db!(
                sqlx::query_scalar(
                    "update agent_assignment set operator_id = $2::uuid where operator_id = $1::uuid returning agent_id::text"
                )
                .bind(old)
                .bind(&new_id)
                .fetch_all(&mut *tx)
                .await
            );
            db!(super::exec_line_device::replace_in(&mut tx, old, &new_id).await);
            let ip = ip_of(&parts, &core.trust);
            for agent in &moved {
                // TS `suspendSecretGrants(client, { agentId, exceptOperatorId }, 'assignment_changed')`.
                db!(super::secret_device::suspend_on_move(&mut tx, agent, &new_id).await);
                let reason = "assignment_changed";
                let ids = super::grant_pause::stopped_in(&mut tx, agent, reason).await;
                let who = super::grant_pause::DeviceActor {
                    id: &owner,
                    handle: None,
                    ip: ip.as_deref(),
                };
                super::grant_pause::device_audit(&mut tx, who, agent, reason, true).await;
                stopped.extend(ids);
            }
            replaced = Some((old.clone(), moved));
        }
    }
    let old = replaced.as_ref().map(|(old, _)| old.as_str());
    // 이름은 멈춤 줄에 적힐 뿐이다 — 못 읽어도 멈춘다.
    let by: Option<String> = match old {
        Some(_) => sqlx::query_scalar("select handle from account where id = $1::uuid")
            .bind(&owner)
            .fetch_one(&core.pool)
            .await
            .ok(),
        None => None,
    };
    db!(commit_and_cut(&core, tx, old, by.as_deref().unwrap_or("")).await);
    // 등록 코드는 소유자가 로그인해서 낸다 — 옮긴 이는 그 소유자다.
    super::grant_pause::notify_device(&owner, true, stopped);
    // H1 허용 표(기록만) — 옮겨진 배정을 따라 맞춘다.
    if let Some((_, moved)) = &replaced {
        for agent in moved {
            super::device_allow::sync(Some(agent));
        }
    }
    let operator = view(&core, &row, None);
    // commit 뒤의 일은 응답을 막지 못한다(security #1025) — 감사·이벤트가 실패해도 토큰은 돌려준다.
    let ip = ip_of(&parts, &core.trust);
    let mut detail = json!({ "name": name });
    if let Some((old, _)) = &replaced {
        detail["replaces"] = json!(old);
    }
    record_audit(
        &core.write,
        AuditEntry {
            action: "operator.registered",
            actor_id: Some(&owner),
            actor_handle: None,
            target: Some(&new_id),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
    if let Some((old, moved)) = &replaced {
        record_audit(
            &core.write,
            AuditEntry {
                action: "operator.revoked",
                actor_id: Some(&owner),
                actor_handle: None,
                target: Some(old),
                ip: ip.as_deref(),
                detail: json!({ "replacedBy": new_id, "movedAssignments": moved.len() }),
            },
        )
        .await;
    }
    core.events.emit(json!({ "type": "operator.changed", "operatorId": new_id, "audience": [owner], "codeId": code_id }));
    if let Some((old, moved)) = &replaced {
        core.changed_all(old);
        super::operator_device_key::announce(&core, old).await;
        for agent in moved {
            core.events.emit(
                json!({ "type": "agent_assignment.changed", "agentId": agent, "audience": "all" }),
            );
        }
    }
    let replaced_json = replaced.as_ref().map_or_else(
        || "null".to_string(),
        |(old, moved)| json!({ "operatorId": old, "movedAssignments": moved.len() }).to_string(),
    );
    json_text(format!(
        r#"{{"operator":{operator},"token":{},"replaced":{replaced_json}}}"#,
        Value::String(token)
    ))
}

/// `GET /operators` — 내 것, `operator.manage` 면 전부. `?check=<id>` 를 주면 그 오퍼레이터의 상태를 `checked` 로 덧붙인다.
pub async fn list(
    State(core): State<Arc<OperatorCore>>,
    RequireAccount(me, _): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    let all = db!(can(&core.pool, &me, "operator.manage", None).await);
    let rows: Vec<String> = db!(
        sqlx::query_scalar(concat!(
            "select ",
            op_json!(""),
            " from operator where revoked_at is null and ($1::bool or owner_account_id = $2::uuid) order by created_at"
        ))
        .bind(all)
        .bind(&me.id)
        .fetch_all(&core.pool)
        .await
    );
    let items: Vec<String> = rows.iter().map(|r| view(&core, r, Some(&me.id))).collect();
    let check = url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .find(|(k, v)| k == "check" && is_zod_uuid(v))
        .map(|(_, v)| v.into_owned());
    let checked = match &check {
        None => String::new(),
        Some(id) => {
            // 목록과 같은 범위에서만 답한다 — 볼 수 없는 것은 `unknown` 이다(남의 id 를 떠보는 길이 되지 않게).
            let revoked: Option<bool> = db!(sqlx::query_scalar(
                "select revoked_at is not null from operator \
                      where id = $1::uuid and ($2::bool or owner_account_id = $3::uuid)"
            )
            .bind(id)
            .bind(all)
            .bind(&me.id)
            .fetch_optional(&core.pool)
            .await);
            let state = match revoked {
                Some(true) => "revoked",
                Some(false) => "active",
                None => "unknown",
            };
            format!(r#","checked":{}"#, json!({ "id": id, "state": state }))
        }
    };
    json_text(format!(r#"{{"operators":[{}]{checked}}}"#, items.join(",")))
}

/// `GET /operators/self` — 오퍼레이터 토큰.
pub async fn self_view(
    State(core): State<Arc<OperatorCore>>,
    RequireOperator(op, _): RequireOperator,
) -> Response {
    let row: Option<String> = db!(sqlx::query_scalar(concat!(
        "select ",
        op_json!(""),
        " from operator where id = $1::uuid"
    ))
    .bind(&op.id)
    .fetch_optional(&core.pool)
    .await);
    match row {
        Some(r) => json_text(view(&core, &r, None)),
        None => not_found(),
    }
}

/// `GET /operators/{id}/capabilities` — 오프라인이면 404 `offline`.
pub async fn capabilities(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (_, auth, _) = tri!(body_auth(req).await);
    tri!(require_cap(&core.pool, &auth, "operator.manage", Some(op_target(&id))).await);
    match core.hub.capabilities(&id) {
        Some(c) => json_text(c.to_string()),
        None => json_err(
            StatusCode::NOT_FOUND,
            "offline",
            "오퍼레이터가 붙어 있지 않다",
        ),
    }
}

/// `GET /operators/{id}/upgrades` — 최근 것부터 20줄.
pub async fn upgrades(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (_, auth, _) = tri!(body_auth(req).await);
    tri!(require_cap(&core.pool, &auth, "operator.manage", Some(op_target(&id))).await);
    let body: String = db!(
        sqlx::query_scalar(concat!(
            "select json_build_object('upgrades', coalesce((select json_agg(x order by x.id desc) from (",
            "select id, stage, from_version, to_version, error, ",
            crate::iso!("at"),
            " as at from operator_upgrade where operator_id = $1::uuid order by id desc limit $2) x), '[]'::json))::text"
        ))
        .bind(&id)
        .bind(UPGRADE_HISTORY_MAX)
        .fetch_one(&core.pool)
        .await
    );
    // id 는 정렬에만 쓴다 — 칸 이름을 TS 와 맞춰 다시 적는다.
    let v: Value = serde_json::from_str(&body).unwrap_or(json!({ "upgrades": [] }));
    let rows: Vec<String> = v["upgrades"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| {
                    format!(
                        r#"{{"stage":{},"from":{},"to":{},"error":{},"at":{}}}"#,
                        r["stage"], r["from_version"], r["to_version"], r["error"], r["at"]
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    json_text(format!(r#"{{"upgrades":[{}]}}"#, rows.join(",")))
}

/// shared `normalizeOperatorLabel` — 공백 접기, 보이지 않는 글자 지우기(이모지를 이루는 ZWJ·변이 선택자·지역 깃발 태그는 남김), trim.
pub fn normalize_label(raw: Option<&str>) -> Option<String> {
    use std::sync::OnceLock;
    static RE: OnceLock<[regex::Regex; 4]> = OnceLock::new();
    let [invisible, picto, modifier, emoji] = RE.get_or_init(|| {
        [
            regex::Regex::new(r"^[\p{Cc}\p{Cf}\p{Default_Ignorable_Code_Point}\x{2800}]$").unwrap(),
            regex::Regex::new(r"^\p{Extended_Pictographic}$").unwrap(),
            regex::Regex::new(r"^\p{Emoji_Modifier}$").unwrap(),
            regex::Regex::new(r"^\p{Emoji}$").unwrap(),
        ]
    });
    let raw = raw?;
    // JS `/[\s\u0085]+/gu` — `\s` 는 WhiteSpace + FEFF(BOM). Rust `char::is_whitespace` 는 FEFF 를 빼므로 따로 넣는다.
    let mut folded = String::with_capacity(raw.len());
    let mut in_ws = false;
    for c in raw.chars() {
        if c.is_whitespace() || c == '\u{FEFF}' || c == '\u{85}' {
            if !in_ws {
                folded.push(' ');
            }
            in_ws = true;
        } else {
            folded.push(c);
            in_ws = false;
        }
    }
    let cps: Vec<char> = folded.chars().collect();
    let is = |re: &regex::Regex, c: Option<&char>| {
        c.is_some_and(|c| re.is_match(c.encode_utf8(&mut [0; 4])))
    };
    let mut flag = std::collections::HashSet::new();
    let tag = |c: char| {
        ('\u{E0030}'..='\u{E0039}').contains(&c) || ('\u{E0061}'..='\u{E007A}').contains(&c)
    };
    let mut i = 0;
    while i < cps.len() {
        if cps[i] == '\u{1F3F4}' {
            let mut j = i + 1;
            while j < cps.len() && j - i <= 7 && tag(cps[j]) {
                j += 1;
            }
            let count = j - i - 1;
            if (3..=7).contains(&count) && cps.get(j) == Some(&'\u{E007F}') {
                flag.extend(i + 1..=j);
                i = j;
            }
        }
        i += 1;
    }
    let keep_joiner = |i: usize| {
        if cps[i] != '\u{200D}' || i == 0 {
            return false;
        }
        let mut b = i - 1;
        if cps[b] == '\u{FE0F}' {
            if b == 0 {
                return false;
            }
            b -= 1;
        }
        let before = cps.get(b);
        let after = cps.get(i + 1);
        (is(picto, before) || is(modifier, before)) && is(picto, after)
    };
    let keep_selector = |i: usize| {
        (cps[i] == '\u{FE0F}' || cps[i] == '\u{FE0E}') && i > 0 && is(emoji, cps.get(i - 1))
    };
    let mut out = String::new();
    for (i, c) in cps.iter().enumerate() {
        if !is(invisible, Some(c)) || flag.contains(&i) || keep_joiner(i) || keep_selector(i) {
            out.push(*c);
        }
    }
    let out = out.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    (!out.is_empty()).then(|| out.to_string())
}

/// zod `renameBody` — `label` 은 꼭 있어야 한다(string ≤ 200 | null). 정리 뒤 ≤ 64.
pub fn parse_rename(body: &Body) -> Result<Option<String>, &'static str> {
    let empty = serde_json::Map::new();
    let o = match body {
        Body::None => &empty,
        Body::Json(Value::Object(o)) => o,
        _ => return Err("Expected object"),
    };
    let label = match o.get("label") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if js_len(s) <= 200 => normalize_label(Some(s)),
        _ => return Err("label"),
    };
    if label
        .as_deref()
        .is_some_and(|l| js_len(l) > OPERATOR_LABEL_MAX)
    {
        return Err("label 은 64자까지다");
    }
    Ok(label)
}

/// `PATCH /operators/{id}` — 이름 바꾸기. 같은 값이면 감사·이벤트 없음.
pub async fn rename(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (body, auth, parts) = tri!(body_auth(req).await);
    let me = tri!(require_cap(&core.pool, &auth, "operator.manage", Some(op_target(&id))).await);
    let label = tri!(parse_rename(&body).map_err(bad_request));
    let hit: Option<(String, Option<String>)> = db!(
        sqlx::query_as(concat!(
            "with prev as (select id as prev_id, label as before from operator where id = $1::uuid and revoked_at is null for update) \
             update operator set label = $2 from prev where operator.id = prev.prev_id returning ",
            op_json!("operator."),
            ", prev.before"
        ))
        .bind(&id)
        .bind(&label)
        .fetch_optional(&core.write)
        .await
    );
    let Some((row, before)) = hit else {
        return not_found();
    };
    if before != label {
        record_audit(
            &core.write,
            AuditEntry {
                action: "operator.renamed",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&id),
                ip: ip_of(&parts, &core.trust).as_deref(),
                detail: json!({ "from": before, "to": label }),
            },
        )
        .await;
        core.changed_all(&id);
    }
    json_text(view(&core, &row, Some(&me.id)))
}

/// 커밋하고, 거둔 기기(`gone`)가 있으면 그 기기의 턴을 멈춘 뒤 연결을 끊는다. 한 일로 묶어 요청이 끊겨도 끝까지 간다.
async fn commit_and_cut(
    core: &Arc<OperatorCore>,
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    gone: Option<&str>,
    by: &str,
) -> sqlx::Result<()> {
    let Some(gone) = gone.map(str::to_owned) else {
        return tx.commit().await;
    };
    let (core, by) = (core.clone(), by.to_owned());
    super::agent_disable::detached(async move {
        tx.commit().await?;
        super::mcp_login_hand::stop_device(&gone, &by);
        core.hub.disconnect(&gone, 4401, "operator revoked");
        Ok(())
    })
    .await
    .unwrap_or(Err(sqlx::Error::WorkerCrashed))
}

/// `DELETE /operators/{id}` — 폐기, 붙어 있던 소켓은 4401. 204.
pub async fn revoke(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (_, auth, parts) = tri!(body_auth(req).await);
    let me = tri!(require_cap(&core.pool, &auth, "operator.manage", Some(op_target(&id))).await);
    let mut tx = db!(core.write.begin().await);
    let hit: Option<String> = db!(
        sqlx::query_scalar(
            "update operator set revoked_at = now() where id = $1::uuid and revoked_at is null returning id::text"
        )
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
    );
    if hit.is_none() {
        return not_found();
    }
    db!(super::mcp_login_revoke::on_device_revoked(&mut tx, &id).await);
    db!(commit_and_cut(&core, tx, Some(&id), &me.handle).await);
    record_audit(
        &core.write,
        AuditEntry {
            action: "operator.revoked",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&id),
            ip: ip_of(&parts, &core.trust).as_deref(),
            detail: json!({}),
        },
    )
    .await;
    core.changed_all(&id);
    // 다른 서버 프로세스에 붙은 연결도 곧바로 끊기게 outbox 로도 낸다.
    super::operator_device_key::announce(&core, &id).await;
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_only_status_fields_are_dropped_for_others() {
        let status = json!({ "turns": { "running": 1 }, "mcp": [], "mixedTurns": true });
        assert_eq!(for_viewer(status.clone(), "u1", Some("u1")), status);
        assert_eq!(for_viewer(status.clone(), "u1", None), status);
        assert_eq!(
            for_viewer(status, "u1", Some("u2")),
            json!({ "turns": { "running": 1 } })
        );
    }

    #[test]
    fn label_normalize_matches_shared_cases() {
        assert_eq!(normalize_label(None), None);
        assert_eq!(normalize_label(Some("   ")), None);
        assert_eq!(
            normalize_label(Some(" a\n\tb  c ")).as_deref(),
            Some("a b c")
        );
        assert_eq!(normalize_label(Some("a\u{200B}b")).as_deref(), Some("ab"));
        assert_eq!(normalize_label(Some("\u{2800}x")).as_deref(), Some("x"));
        // 👩🏽‍💻 — ZWJ 는 남는다.
        let dev = "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}";
        assert_eq!(normalize_label(Some(dev)).as_deref(), Some(dev));
        // ❤️ 는 남고, 글자 뒤 FE0F 는 지운다.
        assert_eq!(
            normalize_label(Some("\u{2764}\u{FE0F}")).as_deref(),
            Some("\u{2764}\u{FE0F}")
        );
        assert_eq!(normalize_label(Some("a\u{FE0F}")).as_deref(), Some("a"));
        // 🏴󠁧󠁢󠁳󠁣󠁴󠁿 (스코틀랜드) 는 남는다.
        let sct = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        assert_eq!(normalize_label(Some(sct)).as_deref(), Some(sct));
        assert_eq!(normalize_label(Some("x\u{E0067}")).as_deref(), Some("x"));
    }

    #[test]
    fn claim_and_rename_shapes() {
        let u = "00000000-0000-4000-8000-000000000001";
        assert!(parse_claim(&Body::None).is_err());
        assert!(parse_claim(&Body::Json(json!({ "code": "hkreg_x", "name": "m" }))).is_ok());
        assert!(parse_claim(&Body::Json(json!({ "code": "x", "name": "m" }))).is_err());
        assert!(parse_claim(&Body::Json(json!({ "code": "hkreg_x", "name": "" }))).is_err());
        assert!(
            parse_claim(&Body::Json(
                json!({ "code": "hkreg_x", "name": "m", "replaces": u })
            ))
            .is_ok()
        );
        assert!(
            parse_claim(&Body::Json(
                json!({ "code": "hkreg_x", "name": "m", "replaces": "no" })
            ))
            .is_err()
        );
        assert_eq!(
            parse_rename(&Body::Json(json!({ "label": null }))),
            Ok(None)
        );
        assert_eq!(
            parse_rename(&Body::Json(json!({ "label": "  " }))),
            Ok(None)
        );
        assert!(
            parse_rename(&Body::Json(json!({}))).is_err(),
            "label 은 꼭 있어야 한다"
        );
        assert!(parse_rename(&Body::Json(json!({ "label": "a".repeat(65) }))).is_err());
        assert!(parse_rename(&Body::Json(json!({ "label": "a".repeat(201) }))).is_err());
    }

    #[test]
    fn register_codes_are_one_shot_and_expire() {
        let c = RegisterCodes::new(Duration::from_secs(60));
        let (code, id) = c.issue("o");
        assert!(code.starts_with("hkreg_") && code.len() == 6 + 22);
        assert_eq!(id.len(), 12);
        assert_eq!(c.consume(&code), Some(("o".into(), id)));
        assert_eq!(c.consume(&code), None);
        let c = RegisterCodes::new(Duration::ZERO);
        let (code, _) = c.issue("o");
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(c.consume(&code), None);
    }
}
