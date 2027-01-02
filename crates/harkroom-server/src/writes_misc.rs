//! 가벼운 쓰기③(S5.2 P4c-2) — 스레드 임대·푸시 기기.
//!
//! | TS | 옮김 |
//! |---|---|
//! | `routes/threadClaimRoutes.ts` | `POST /agent/thread-claims` · `POST /agent/thread-claims/release` |
//! | `routes/pushRoutes.ts` | `PUT /push/devices` · `DELETE /push/devices/current` |
//!
//! 작업 항목 REST(`GET·PUT /work-items`·`DELETE /work-items/{id}`)는 「내 작업」 보드를 걷으며 지웠다(P4) — 부르는 앱이 없다.
//! 표 `work_item` 은 남긴다(지우는 것은 뒤 단계).
//!
//! 메모리 상태: 없다(`threadClaims.ts`·`pushRoutes.ts` 에 모듈 수준 Map·캐시 없음). 「내 것만」: 임대는 PAT 주인 에이전트 몫만 · 푸시는 지금 세션에
//! 묶인 줄만. 순서는 TS 와 같다(본문 → preHandler → zod).
use crate::auth::{Auth, RequireAccount, Via};
use crate::core::{cred_tier, turn_cap};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::routes::AppState;
use crate::write::Body;
use crate::writes_settings::{bad, body_then, js_len, write_pool};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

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

// ── 스레드 임대 ───────────────────────────────────────────────────────

/// services/threadClaims.ts `THREAD_CLAIM_*_TTL_SEC`.
const TTL_DEFAULT: i64 = 90;
const TTL_MIN: f64 = 15.0;
const TTL_MAX: f64 = 600.0;
const CLAIM_BAD: &str = "channelId, threadRootId (uuid) and holder are required; workId and causeMessageId, when given, must be uuids";

#[derive(Debug, PartialEq, Eq)]
pub struct ClaimKey {
    pub channel: String,
    pub root: String,
    pub holder: String,
    pub ttl: i64,
    /// P2a 작업 칸 — 본문의 `workId`(uuid). 없거나 `null` 이면 `""`(옛 러너 = 스레드 하나에 임대 하나).
    pub work: String,
    /// P2a D2 — 본문의 `causeMessageId`(uuid, 그 턴을 띄운 글). 작업을 밝히지 않은 잡기에서 서버가 이것으로 작업을 정한다.
    /// 없거나 `null` 이면 `""`.
    pub cause: String,
}

/// 선택 uuid 칸 — 없거나 `null` 이면 `""`, uuid 면 소문자, 그 밖이면 거절(`None`).
fn opt_uuid(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) => Some(String::new()),
        Some(Value::String(w)) if is_zod_uuid(w) => Some(w.to_ascii_lowercase()),
        Some(_) => None,
    }
}

/// zod `{ channelId: uuid, threadRootId: uuid, holder: string 1..100, ttlSec?: int 15..600, workId?: uuid | null,
/// causeMessageId?: uuid | null }`(`req.body ?? {}`).
pub fn parse_claim(body: &Body, with_ttl: bool) -> Option<ClaimKey> {
    let empty = Map::new();
    let o = match body {
        Body::Json(Value::Object(o)) => o,
        Body::None => &empty,
        _ => return None,
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    let (channel, root, holder) = (s("channelId")?, s("threadRootId")?, s("holder")?);
    if !is_zod_uuid(channel) || !is_zod_uuid(root) || !(1..=100).contains(&js_len(holder)) {
        return None;
    }
    let ttl = match (with_ttl, o.get("ttlSec")) {
        (true, Some(v)) => {
            let n = v.as_f64()?;
            if n.fract() != 0.0 || !(TTL_MIN..=TTL_MAX).contains(&n) {
                return None;
            }
            n as i64
        }
        _ => TTL_DEFAULT,
    };
    let work = opt_uuid(o.get("workId"))?;
    let cause = opt_uuid(o.get("causeMessageId"))?;
    Some(ClaimKey {
        channel: channel.into(),
        root: root.into(),
        holder: holder.into(),
        ttl,
        work,
        cause,
    })
}

#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
async fn agent_claim_gate(
    req: Request,
) -> Result<(Body, crate::auth::Account, Option<String>), Response> {
    let (body, RequireAccount(me, auth), _) = body_then::<RequireAccount>(req).await?;
    if me.kind != "agent" {
        return Err(json_err(
            StatusCode::FORBIDDEN,
            "agent_only",
            "thread claims are only for agent accounts",
        ));
    }
    Ok((body, me, auth.operator.map(|o| o.id)))
}

/// `POST /agent/thread-claims` — 잡기·하트비트. 남이 산 임대를 쥐었으면 409(`expiresAt` 실음), 에이전트별 동시 턴 상한
/// ([`turn_cap`])이 찼으면 409 `agent_turn_cap`, 최소 판 아래 오퍼레이터의 새 잡기면 409 `operator_outdated`
/// (`thread_home::gate`, 스위치가 켜졌을 때만), 이 기기에 쓸 줄이 없고 다른 기기에 있으면 409 `credential_elsewhere`
/// (`cred_tier::yields_claim_now`, 여러 기기 잡기가 켜졌을 때만, 2분까지). `cache-control: no-store`.
pub async fn claim(State(st): State<AppState>, req: Request) -> Response {
    let (body, me, operator) = tri!(agent_claim_gate(req).await);
    let Some(mut k) = parse_claim(&body, true) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", CLAIM_BAD);
    };
    let pool = tri!(write_pool(&st));
    db!(sqlx::query("delete from agent_thread_claim where agent_id = $1::uuid and expires_at < now() - interval '1 hour'").bind(&me.id).execute(pool).await);
    // P2a D2 — 작업을 밝히지 않고 원인 글을 준 잡기는 서버가 작업을 정한다(러너는 멘션 때 작업을 모른다). 못 정하면 작업 없는
    // 잡기(스레드 전체)로 간다. 정한 작업은 응답 `workId` 로 돌려주고, 러너는 하트비트·놓기에 그 값을 싣는다.
    if k.work.is_empty() && !k.cause.is_empty() {
        let found =
            db!(turn_cap::work_for_cause(pool, &me.id, &k.channel, &k.root, &k.cause).await);
        k.work = found.unwrap_or_default();
    }
    let want = turn_cap::Want {
        agent: &me.id,
        channel: &k.channel,
        root: &k.root,
        holder: &k.holder,
        ttl_secs: k.ttl as i32,
        work: &k.work,
        operator: operator.as_deref(),
    };
    let conflict = |body: Value| {
        let mut r = json_ok(body.to_string());
        *r.status_mut() = StatusCode::CONFLICT;
        r
    };
    // 최소 판 거절 — 잡기 전에 본다(이미 쥔 임대의 하트비트는 통과). 옛 러너는 409 를 「지금은 못 잡는다」로 읽고 다시 묻는다.
    if let Some(refused) = crate::core::thread_home::gate(
        &me.id,
        &k.channel,
        &k.root,
        &k.holder,
        &k.work,
        operator.as_deref(),
    )
    .await
    {
        let mut r = conflict(json!({
            "error": { "code": "operator_outdated", "message": "this operator is below the minimum version this server accepts; update it" },
            "reason": refused.reason,
            "version": refused.version,
            "min": refused.min,
        }));
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    // 이 기기에 쓸 구독·키 줄이 없고 다른 기기가 할 수 있으면 잡지 않는다. 러너는 409 를 「지금은 못 잡는다」로 읽고 요청을 닫지 않는다.
    // 정해 둔 기기가 따로 있어도 같은 답이다([`crate::core::device_pick`]). 이 기기로 정해졌으면 다른 기기에 양보하지 않는다.
    let elsewhere = match operator.as_deref() {
        None => false,
        Some(op) => {
            use crate::core::device_pick::{self, Gate};
            let ask = cred_tier::ClaimAsk {
                agent: &me.id,
                channel: &k.channel,
                root: &k.root,
                holder: &k.holder,
                work: &k.work,
                operator: op,
            };
            let here = if device_pick::mode(&me.id).is_some()
                && !db!(cred_tier::holds_claim(pool, &ask).await)
            {
                let cause = Some(k.cause.as_str()).filter(|c| !c.is_empty());
                device_pick::claim_gate(pool, &me.id, &k.root, cause, op).await
            } else {
                Gate::Go { pinned: false }
            };
            !here.go() || (!here.pinned() && cred_tier::yields_claim_now(pool, ask).await)
        }
    };
    if elsewhere {
        let mut r = conflict(json!({
            "error": { "code": "credential_elsewhere", "message": "another device of this agent has the credential for this turn" },
        }));
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    let mut r = match db!(turn_cap::claim(pool, want, turn_cap::cap_for(want.agent)).await) {
        turn_cap::Outcome::Held(at) => {
            cred_tier::claim_held(&me.id, &k.channel, &k.root);
            // 그림자: 스레드 집 규칙·최소 판을 요청 밖에서 잰다(응답은 그대로).
            crate::core::thread_home::note(&me.id, &k.channel, &k.root, operator.as_deref());
            // 그림자: 경로가 겹쳐 순서를 기다렸을 것인지 요청 밖에서 잰다(응답은 그대로).
            crate::core::path_wait::note(&me.id, &k.channel, &k.root);
            let work = (!k.work.is_empty()).then_some(k.work.as_str());
            json_ok(json!({ "claimed": true, "expiresAt": at, "workId": work }).to_string())
        }
        turn_cap::Outcome::Taken(held) => conflict(json!({
            "error": { "code": "thread_claimed", "message": "another runner of this agent holds this thread (or this work in it)" },
            "expiresAt": held,
        })),
        // 밝힌 작업이 그 에이전트·스레드의 열린 작업이 아니다(security ①). 러너는 409 를 「지금은 못 잡는다」로 읽는다.
        turn_cap::Outcome::BadWork => conflict(json!({
            "error": { "code": "bad_work", "message": "workId is not an open work item of this agent in this thread" },
        })),
        // 에이전트별 동시 턴 상한 — 러너는 409 를 「지금은 못 잡는다」로 읽고 다음 폴에 다시 묻는다(인박스가 대기열).
        turn_cap::Outcome::Capped { live, cap } => {
            turn_cap::note_wait(&me.id, &k.channel, &k.root, live, cap);
            conflict(json!({
                "error": { "code": "agent_turn_cap", "message": "this agent already runs as many turns as its cap allows" },
                "cap": cap,
                "live": live,
            }))
        }
    };
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `POST /agent/thread-claims/release` — 멱등(이미 없거나 남의 것이어도 204, 남의 임대는 지우지 않는다).
pub async fn release(State(st): State<AppState>, req: Request) -> Response {
    let (body, me, operator) = tri!(agent_claim_gate(req).await);
    let Some(k) = parse_claim(&body, false) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", CLAIM_BAD);
    };
    let pool = tri!(write_pool(&st));
    db!(sqlx::query(turn_cap::RELEASE_SQL)
        .bind(&me.id)
        .bind(&k.channel)
        .bind(&k.root)
        .bind(&k.holder)
        .bind(&k.work)
        .bind(operator.as_deref())
        .execute(pool)
        .await);
    StatusCode::NO_CONTENT.into_response()
}

// ── 푸시 기기 ─────────────────────────────────────────────────────────

/// pushRoutes.ts `PUSH_DEVICES_PER_ACCOUNT`·`DEFAULT_PUSH_PREFS`.
const PUSH_DEVICES_PER_ACCOUNT: i64 = 20;
const PREF_KEYS: &[&str] = &["mention", "dm", "threadReply", "ask", "preview", "badge"];
fn default_prefs() -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in [
        ("mention", true),
        ("dm", true),
        ("threadReply", true),
        ("ask", true),
        ("preview", false),
        ("badge", true),
    ] {
        m.insert(k.into(), Value::Bool(v));
    }
    m
}

/// TS `requireHumanSession` — 사람의 로그인 세션만(PAT·오퍼레이터 토큰 403).
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
fn human_session(auth: &Auth) -> Result<(String, String), Response> {
    let Some(a) = &auth.account else {
        return Err(json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        ));
    };
    match (&auth.via, &auth.credential_hash) {
        (Some(Via::Session), Some(h)) if a.kind == "human" => Ok((a.id.clone(), h.clone())),
        _ => Err(json_err(
            StatusCode::FORBIDDEN,
            "push_session_only",
            "푸시 기기는 사람의 로그인 세션으로만 등록한다",
        )),
    }
}

#[derive(Debug, PartialEq)]
pub struct DeviceInput {
    pub token: String,
    pub env: String,
    pub prefs: Map<String, Value>,
}

/// zod strict `{ token: /^[0-9a-fA-F]{64,200}$/ → 소문자, platform: 'ios', env: enum, prefs?: partial strict booleans }`.
pub fn parse_device(body: &Body) -> Result<DeviceInput, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "token" | "platform" | "env" | "prefs"))
    {
        return Err("unrecognized key");
    }
    let token = match o.get("token") {
        Some(Value::String(t))
            if (64..=200).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            t.to_ascii_lowercase()
        }
        _ => return Err("token"),
    };
    if o.get("platform") != Some(&Value::String("ios".into())) {
        return Err("platform");
    }
    let env = match o.get("env") {
        Some(Value::String(e)) if e == "production" || e == "sandbox" => e.clone(),
        _ => return Err("env"),
    };
    let prefs = match o.get("prefs") {
        None => Map::new(),
        Some(Value::Object(p)) => {
            if p.iter()
                .any(|(k, v)| !PREF_KEYS.contains(&k.as_str()) || !v.is_boolean())
            {
                return Err("prefs");
            }
            p.clone()
        }
        Some(_) => return Err("prefs"),
    };
    Ok(DeviceInput { token, env, prefs })
}

const UPSERT_DEVICE: &str = concat!(
    "insert into push_device (account_id, session_token_hash, platform, apns_env, token, prefs) \
     values ($1::uuid, $2, 'ios', $3, $4, $5::jsonb) \
     on conflict (token, account_id) do update \
       set session_token_hash = excluded.session_token_hash, platform = excluded.platform, \
           apns_env = excluded.apns_env, prefs = excluded.prefs, last_seen_at = now() \
     returning json_build_object('id', id, 'platform', platform, 'env', apns_env, 'prefs', prefs, 'createdAt', ",
    crate::iso!("created_at"),
    ", 'lastSeenAt', ",
    crate::iso!("last_seen_at"),
    ")::text"
);

/// `PUT /push/devices` — 같은 (토큰, 계정)이면 지금 세션으로 옮기고 prefs 는 보낸 키만 바꾼다. 계정당 20대(가장 오래 안 본 것부터 지움).
pub async fn put_device(State(st): State<AppState>, req: Request) -> Response {
    let (body, RequireAccount(_, auth), _) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        // 계정이 없으면 RequireAccount 가 TS 와 같은 401 을 낸다.
        Err(r) => return r,
    };
    let (account, hash) = tri!(human_session(&auth));
    let dev = tri!(parse_device(&body).map_err(bad));
    let pool = tri!(write_pool(&st));
    let mut tx = db!(pool.begin().await);
    let before: Option<String> = db!(sqlx::query_scalar(
        "select prefs::text from push_device where token = $1 and account_id = $2::uuid for update"
    )
    .bind(&dev.token)
    .bind(&account)
    .fetch_optional(&mut *tx)
    .await);
    let mut prefs = default_prefs();
    if let Some(Value::Object(b)) = before.as_deref().and_then(|s| serde_json::from_str(s).ok()) {
        prefs.extend(b);
    }
    prefs.extend(dev.prefs.clone());
    let row: String = db!(sqlx::query_scalar(UPSERT_DEVICE)
        .bind(&account)
        .bind(&hash)
        .bind(&dev.env)
        .bind(&dev.token)
        .bind(Value::Object(prefs).to_string())
        .fetch_one(&mut *tx)
        .await);
    db!(sqlx::query(
        "delete from push_device where account_id = $1::uuid and id not in (\
           select id from push_device where account_id = $1::uuid order by last_seen_at desc, id limit $2)"
    )
    .bind(&account)
    .bind(PUSH_DEVICES_PER_ACCOUNT)
    .execute(&mut *tx)
    .await);
    db!(tx.commit().await);
    json_ok(row)
}

/// `DELETE /push/devices/current` — 지금 세션에 묶인 줄만 지운다(토큰을 받지 않는다). 204.
pub async fn delete_device(State(st): State<AppState>, req: Request) -> Response {
    let (_, RequireAccount(_, auth), _) = tri!(body_then::<RequireAccount>(req).await);
    let (account, hash) = tri!(human_session(&auth));
    let pool = tri!(write_pool(&st));
    db!(sqlx::query(
        "delete from push_device where session_token_hash = $1 and account_id = $2::uuid"
    )
    .bind(&hash)
    .bind(&account)
    .execute(pool)
    .await);
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn claim_shapes() {
        let ok =
            Body::Json(json!({ "channelId": U, "threadRootId": U, "holder": "h", "ttlSec": 30 }));
        assert_eq!(parse_claim(&ok, true).unwrap().ttl, 30);
        assert_eq!(parse_claim(&ok, false).unwrap().ttl, TTL_DEFAULT);
        // 옛 러너(workId 없음·null)는 빈 작업 칸 — 예전 열쇠 그대로.
        assert_eq!(parse_claim(&ok, true).unwrap().work, "");
        let null_work =
            Body::Json(json!({ "channelId": U, "threadRootId": U, "holder": "h", "workId": null }));
        assert_eq!(parse_claim(&null_work, true).unwrap().work, "");
        let w = "abcdef01-0000-4000-8000-00000000000a";
        let with_work = Body::Json(
            json!({ "channelId": U, "threadRootId": U, "holder": "h", "workId": w.to_ascii_uppercase() }),
        );
        assert_eq!(parse_claim(&with_work, false).unwrap().work, w, "소문자로");
        for bad in [json!(""), json!("w1"), json!(7)] {
            for key in ["workId", "causeMessageId"] {
                let mut o = json!({ "channelId": U, "threadRootId": U, "holder": "h" });
                o[key] = bad.clone();
                assert!(parse_claim(&Body::Json(o), true).is_none(), "{key} {bad}");
            }
        }
        // 원인 글(옛 러너는 안 보낸다) — 없거나 null 이면 "", uuid 면 소문자.
        assert_eq!(parse_claim(&ok, true).unwrap().cause, "");
        let with_cause = Body::Json(
            json!({ "channelId": U, "threadRootId": U, "holder": "h", "causeMessageId": w.to_ascii_uppercase() }),
        );
        let k = parse_claim(&with_cause, true).unwrap();
        assert_eq!((k.cause.as_str(), k.work.as_str()), (w, ""));
        assert!(
            parse_claim(&Body::None, true).is_none(),
            "본문 없음은 빈 객체로 읽혀 400"
        );
        assert!(
            parse_claim(
                &Body::Json(json!({ "channelId": U, "threadRootId": U, "holder": "" })),
                true
            )
            .is_none()
        );
        assert!(
            parse_claim(
                &Body::Json(
                    json!({ "channelId": U, "threadRootId": U, "holder": "h", "ttlSec": 5 })
                ),
                true
            )
            .is_none()
        );
        assert!(
            parse_claim(
                &Body::Json(
                    json!({ "channelId": U, "threadRootId": U, "holder": "h", "ttlSec": 30.5 })
                ),
                true
            )
            .is_none()
        );
    }

    #[test]
    fn device_shapes() {
        let t = "AB".repeat(32);
        let d = parse_device(&Body::Json(json!({ "token": t, "platform": "ios", "env": "sandbox", "prefs": { "preview": true } }))).unwrap();
        assert_eq!(d.token, "ab".repeat(32), "소문자로");
        assert!(
            parse_device(&Body::Json(
                json!({ "token": "ab".repeat(32), "platform": "android", "env": "sandbox" })
            ))
            .is_err()
        );
        assert!(
            parse_device(&Body::Json(
                json!({ "token": "ab".repeat(32), "platform": "ios", "env": "sandbox", "x": 1 })
            ))
            .is_err(),
            "strict"
        );
        assert!(parse_device(&Body::Json(json!({ "token": "ab".repeat(32), "platform": "ios", "env": "sandbox", "prefs": { "loud": true } }))).is_err());
        assert!(
            parse_device(&Body::Json(
                json!({ "token": "zz".repeat(32), "platform": "ios", "env": "sandbox" })
            ))
            .is_err()
        );
    }
}
