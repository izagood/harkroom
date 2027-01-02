//! 턴 임대 라우트(S5.3 C6b-2) — TS `routes/secretRoutes.ts` 의 `POST /agent/turn-leases`·`/{id}/end`·`/{id}/renew` 를 옮긴다.
//! 판정·쓰기는 [`super::turn_lease`] 가 하고, 여기서는 TS 와 같은 차례로 거른다: 인증(401) → 오퍼레이터를 거친 에이전트(403) →
//! 본문(400) → 판정. 감사 줄(`secret.lease.issued|reissued|conflict`)은 TS 와 같은 칸이고 토큰·해시는 싣지 않는다.
//!
//! - 잠금: 쓰기 풀에 [`super::turn_lease::TURN_LEASE_PRIVILEGES`] 가 다 있을 때만 선다(`main.rs`).
//!   아니면 세 줄 모두 TS 에 남는다.
//! - 요청별로 TS 에 넘기는 갈래는 없다 — 자동화 회차 글의 위임장(⑤b)도 [`super::turn_lease::issue`] 가 같은 tx 에서 한다.
use super::msg_read::is_uuid;
use super::turn_lease::{self as lease, Issue};
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err};
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, BODY_LIMIT, record_audit};
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 발급 답의 정리 회차 표지 칸(R2b).
pub const BG_ROUND_FIELD: &str = "bgRound";

pub struct LeaseState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

/// TS `viaOperator` — 에이전트 계정이 오퍼레이터 토큰으로 선 요청만. (agent_id, operator_id).
#[allow(clippy::result_large_err)]
fn via_operator(me: &Account, auth: &crate::auth::Auth) -> Result<(String, String), Response> {
    match (&me.kind[..], &auth.operator) {
        ("agent", Some(op)) => Ok((me.id.clone(), op.id.clone())),
        _ => Err(json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an agent through its operator can do this",
        )),
    }
}

/// fastify 처럼 본문을 읽는다(한도 413 → 형식 400/415). 본문이 없거나 JSON 이 아니면 `None`(TS `req.body ?? {}` 뒤 zod 가 400).
#[allow(clippy::result_large_err)]
async fn read_body(
    headers: &axum::http::HeaderMap,
    body: Body,
) -> Result<(axum::body::Bytes, Option<Value>), Response> {
    let bytes = to_bytes(body, BODY_LIMIT).await.map_err(|_| {
        json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        )
    })?;
    let parsed = crate::write::fastify_body(headers, &bytes)?;
    Ok((
        bytes,
        match parsed {
            crate::write::Body::Json(v) => Some(v),
            // 본문 없음 = `{}` — 필수 칸이 없어 아래에서 400 이다.
            crate::write::Body::None => Some(json!({})),
            crate::write::Body::Text(_) => None,
        },
    ))
}

/// zod `z.string().min(lo).max(hi)` — 길이는 JS 처럼 UTF-16 단위로 센다.
fn str_in(v: &Value, lo: usize, hi: usize) -> Option<&str> {
    let s = v.as_str()?;
    let n = s.encode_utf16().count();
    (lo..=hi).contains(&n).then_some(s)
}

/// `POST /agent/turn-leases` 본문 — (causeMessageId, claimHolder?). 틀리면 None.
fn parse_issue(v: &Value) -> Option<(String, Option<String>)> {
    let o = v.as_object()?;
    let cause = o.get("causeMessageId")?.as_str().filter(|s| is_uuid(s))?;
    let holder = match o.get("claimHolder") {
        None => None,
        Some(h) => Some(str_in(h, 1, 100)?.to_string()),
    };
    Some((cause.to_string(), holder))
}

/// `POST /agent/turn-leases` 본문의 선택 칸 `work: {workId, attempts}`(I2d) — 러너가 이 턴에 넘겨받은 잡은 줄. 모양이 틀리면
/// 없는 것으로 친다(임대 발급을 막지 않는다 — 기록용 칸이다). 맞는 줄인지는 적는 문장이 본다.
fn parse_work(v: &Value) -> Option<super::work_claim::Held> {
    let w = v.as_object()?.get("work")?.as_object()?;
    let work_id = w.get("workId")?.as_str().filter(|s| is_uuid(s))?;
    let attempts = i32::try_from(w.get("attempts")?.as_i64()?)
        .ok()
        .filter(|n| *n >= 1)?;
    Some(super::work_claim::Held {
        work_id: work_id.to_string(),
        attempts,
    })
}

/// `/end`·`/renew` 본문의 `token`(1..200).
fn parse_token(v: &Value) -> Option<String> {
    str_in(v.as_object()?.get("token")?, 1, 200).map(str::to_string)
}

fn bad_request(message: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

fn ok_json(v: &Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

fn not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such live lease")
}

/// 다른 오퍼레이터에게 다시 주기로 끝난 임대의 늘리기 답(V10b) — 오퍼레이터·러너가 이 글자로 「밀려남」을 가른다(V10c).
pub const SUPERSEDED_CODE: &str = "lease_superseded";

/// `lease_used` 답의 칸 — 앞 임대가 다른 오퍼레이터에서 살아 있다(V10c). 러너 `rest.rs` 가 같은 글자로 읽는다.
pub const HELD_ELSEWHERE_FIELD: &str = "heldElsewhere";

/// 잡은 줄 거절(C3) 답의 칸 — 거절 까닭(`other_live`·`not_held`·`no_work`). 코드는 `lease_used` 그대로다: 그 코드를 모르는 러너는
/// 409 를 「거절 → 비밀 없이 돈다」로 읽으므로 새 코드를 쓰면 턴이 떠 버린다. 옛 러너는 이 칸을 버린다.
pub const NO_CLAIM_FIELD: &str = "noClaim";

/// 잡은 줄 거절 답의 몸(순수). 다른 기기가 그 줄을 쥐고 있으면 `heldElsewhere` 도 싣는다 — 러너는 실패 글 없이 물러나 기다리고,
/// 그 기기가 턴을 끝내면 읽음이 서서 이 부름을 더 받지 않는다. 그 밖의 까닭은 보통의 `lease_used` 미룸 길(상한 뒤 실패 글)이다.
pub fn no_claim_body(refused: &super::claim_basis::Refused) -> Value {
    let mut v = json!({ "error": {
        "code": "lease_used",
        "message": "this device does not hold the work line for this thread; the turn does not start here",
    } });
    v[NO_CLAIM_FIELD] = json!(refused.reason);
    if refused.other_live {
        v[HELD_ELSEWHERE_FIELD] = json!(true);
    }
    v
}

/// `not_invoked` 답의 칸 — 부름은 있으나 너무 오래돼 임대를 주지 않는다. 러너 `rest.rs` 가 같은 글자로 읽는다. 코드·상태는 그대로라
/// 옛 러너는 이 칸을 버리고 지금처럼 돈다.
pub const CALL_TOO_OLD_FIELD: &str = "callTooOld";

/// `not_invoked` 답의 몸(순수) — 나이 때문일 때만 칸을 더한다.
pub fn not_invoked_body(too_old: bool) -> Value {
    let mut v = json!({ "error": {
        "code": "not_invoked",
        "message": "this agent was not recently invoked by that message",
    } });
    if too_old {
        v[CALL_TOO_OLD_FIELD] = json!(true);
    }
    v
}

/// 단계 기다림의 오류 코드 — 러너 `rest.rs` 가 같은 글자로 읽는다.
pub const TIER_WAIT_CODE: &str = "credential_tier_wait";

/// 단계 기다림 답의 칸 — 러너는 8분 상한 없이 길게 기다린다(`HARKROOM_TIER_WAIT_QUIET`). 러너 `rest.rs` 가 같은 글자로 읽는다.
pub const QUIET_WAIT_FIELD: &str = "quietWait";

/// 단계 기다림 답 한 번의 측정 줄 종류 — `detail.outcome`: `quiet`(칸을 실어 답함) · `capped`(칸 없이 답함 = 옛 길).
/// `ref_id` 는 원인 글, `value` 는 기다리는 단계. (에이전트, 원인 글, 갈래)마다 1분에 한 번.
pub const KIND_TIER_WAIT_ANSWER: &str = "lease.tier_wait";

/// 스위치 글자 → 조용한 기다림인가(순수).
pub fn parse_quiet_wait(v: &str) -> bool {
    v == "on"
}

/// 단계 기다림 답의 몸(순수) — `quiet` 일 때만 칸을 더한다. 옛 러너는 모르는 칸을 버린다.
pub fn tier_wait_body(t_star: i16, quiet: bool) -> Value {
    let mut v = json!({ "error": {
        "code": TIER_WAIT_CODE,
        "message": format!("credential tier {t_star} is busy on this device; the turn waits"),
    } });
    if quiet {
        v[QUIET_WAIT_FIELD] = json!(true);
    }
    v
}

/// 단계 기다림 답 한 줄(순수). `trial` 이면 시험 표지를 붙인다.
pub fn tier_wait_event(
    agent_id: &str,
    cause_message_id: &str,
    t_star: i16,
    quiet: bool,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({ "outcome": if quiet { "quiet" } else { "capped" } });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_TIER_WAIT_ANSWER,
        account_id: Some(agent_id.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(cause_message_id.to_owned()),
        value: Some(i64::from(t_star)),
        detail: Some(detail),
    }
}

/// `POST /agent/turn-leases`.
pub async fn issue(
    State(st): State<Arc<LeaseState>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (agent_id, operator_id) = match via_operator(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (parts, body) = req.into_parts();
    let (_, v) = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some((cause, holder)) = v.as_ref().and_then(parse_issue) else {
        return bad_request("body: invalid");
    };
    let passed_work = v.as_ref().and_then(parse_work);
    // LP2 — 러너가 올린 턴 능력 표지(선택 칸). 발급 줄에만 싣는다 — 목적 루프가 「끝 선언을 아는 러너의 턴인가」를 읽는 데만 쓰고,
    // 권한 판정에는 닿지 않는다. 모양이 틀리면 빈 목록(발급을 막지 않는다).
    let caps = v
        .as_ref()
        .map(super::objective_loop::parse_caps)
        .unwrap_or_default();
    let issued = match lease::issue(
        &st.write,
        &agent_id,
        &operator_id,
        &cause,
        holder.as_deref(),
    )
    .await
    {
        Ok(i) => i,
        Err(e) => return internal(e),
    };
    let ip = crate::trust_proxy::request_ip(&parts, &st.trust);
    let audit = |action: &'static str, detail: Value| AuditEntry {
        action,
        actor_id: Some(&me.id),
        actor_handle: Some(&me.handle),
        target: Some(&agent_id),
        ip: ip.as_deref(),
        detail,
    };
    match issued {
        Issue::LeaseUsed => {
            // 충돌은 사건이다(H2·S1) — TS 와 같은 줄.
            record_audit(
                &st.write,
                audit(
                    "secret.lease.conflict",
                    json!({ "causeMessageId": cause, "operatorId": operator_id }),
                ),
            )
            .await;
            let mut v = json!({ "error": {
                "code": "lease_used",
                "message": "this mention has already had a lease; a lease is issued once per mention",
            } });
            // V10c — 다른 기기가 지금 이 부름의 턴을 돌리고 있다. 러너는 실패 글 없이 물러나 기다린다(옛 러너는 이 칸을 모른다).
            if lease::held_elsewhere(&st.write, &agent_id, &operator_id, &cause).await {
                v[HELD_ELSEWHERE_FIELD] = json!(true);
                lease::note_handover(&agent_id, None, &cause, "held", None);
            }
            let mut r = ok_json(&v);
            *r.status_mut() = StatusCode::CONFLICT;
            r
        }
        // X4a·security C2 — 단계 기다림: 임대 없음 → 러너는 턴을 시작하지 않고 미뤘다 다시 묻는다(`lease_used` 와 같은 미룸).
        // `HARKROOM_TIER_WAIT_QUIET=on`(시험 범위는 이 에이전트)이면 `quietWait` 를 실어 러너가 8분 실패 글 없이 길게 기다리게 한다.
        Issue::TierWait { t_star } => {
            let sw =
                super::switches::read_traced(&super::switches::TIER_WAIT_QUIET, Some(&agent_id));
            let quiet = parse_quiet_wait(sw.value);
            if super::measure::due(
                format!("lease.tier_wait:{quiet}:{agent_id}:{cause}"),
                super::measure::V10_NOTE_EVERY,
            ) {
                super::measure::record(tier_wait_event(&agent_id, &cause, t_star, quiet, sw.trial));
            }
            let mut r = ok_json(&tier_wait_body(t_star, quiet));
            *r.status_mut() = StatusCode::CONFLICT;
            r
        }
        // C3 — 잡은 줄 문지기의 거절: 임대 없음. 러너가 아는 `lease_used` 미룸으로 답한다(턴은 시작되지 않는다).
        Issue::NoClaim {
            channel_id,
            thread_root_id,
            refused,
        } => {
            if super::measure::due(
                format!("lease.claim_basis.refused:{agent_id}:{cause}"),
                super::measure::V10_NOTE_EVERY,
            ) {
                super::measure::record(super::claim_basis::refused_event(
                    &agent_id,
                    &operator_id,
                    &channel_id,
                    &thread_root_id,
                    &cause,
                    &refused,
                ));
            }
            let mut r = ok_json(&no_claim_body(&refused));
            *r.status_mut() = StatusCode::CONFLICT;
            r
        }
        Issue::NotInvoked | Issue::CallTooOld => {
            let mut r = ok_json(&not_invoked_body(issued == Issue::CallTooOld));
            *r.status_mut() = StatusCode::FORBIDDEN;
            r
        }
        Issue::Ok(i) => {
            // V10d 측정 — 다른 기기에게 넘겨 준 임대.
            if let Some(r) = i.reissue.as_ref().filter(|r| r.via == "device_handover") {
                lease::note_handover(
                    &agent_id,
                    Some((&i.channel_id, &i.thread_root_id)),
                    &cause,
                    "handed",
                    Some(r.since_last_beat_sec),
                );
            }
            // 발급 줄 — 토큰·해시 없음.
            let entry = match &i.reissue {
                Some(r) => audit(
                    "secret.lease.reissued",
                    json!({
                        "causeMessageId": cause, "operatorId": operator_id, "oldLeaseId": r.old_lease_id,
                        "newLeaseId": i.lease_id, "waitedSec": i.waited_sec,
                        "sinceLastBeatSec": r.since_last_beat_sec, "via": r.via, "caps": caps,
                    }),
                ),
                None => audit(
                    "secret.lease.issued",
                    json!({
                        "causeMessageId": cause, "operatorId": operator_id,
                        "leaseId": i.lease_id, "waitedSec": i.waited_sec, "caps": caps,
                    }),
                ),
            };
            // N8c — 목적 루프는 「끝 선언을 아는 러너인가」를 이 발급 줄의 caps 로 읽는다(`objective_loop::DECLARED_SQL`).
            // 줄이 안 적혔으면 판정은 `no_caps` 로 건너뛰므로, 아래 건너뜀 알림도 싣지 않는다 — 실으면 러너는 대리 실패를 건너뛰고
            // 루프는 맡지 않아 그 턴이 닫히지도 다시 불리지도 않는다. 알림이 없으면 러너의 대리 실패가 그대로 나간다(닫는 쪽).
            let recorded = record_audit(&st.write, entry).await;
            // I2d — 잡은 줄에 이 턴을 적고(잡기 켬), 그 턴의 뿌리 작업을 running 으로(스위치). 요청 밖에서 돈다.
            super::work_run::turn_started(super::work_run::Started {
                lease_id: i.lease_id.clone(),
                agent_id: agent_id.clone(),
                operator_id: operator_id.clone(),
                thread_root_id: i.thread_root_id.clone(),
                cause_message_id: cause.clone(),
                work: passed_work,
            });
            // C1 — 잡은 줄 그림자. 임대는 이미 나갔다 — 요청 밖에서 읽고 기록만 한다(꺼져 있으면 아무것도 안 한다).
            super::claim_basis::turn_issued(
                &st.write,
                super::claim_basis::Turn {
                    lease_id: i.lease_id.clone(),
                    agent_id: agent_id.clone(),
                    operator_id: operator_id.clone(),
                    channel_id: i.channel_id.clone(),
                    thread_root_id: i.thread_root_id.clone(),
                    reissue: i.reissue.is_some(),
                },
            );
            // KB2 — 뿌리 나무의 턴 수 판정 그림자. 기록만 한다(꺼져 있으면 아무것도 안 한다) — 임대·답은 그대로다.
            super::root_budget::turn_started(super::root_budget::Turn {
                lease_id: &i.lease_id,
                agent_id: &agent_id,
                channel_id: &i.channel_id,
                thread_root_id: &i.thread_root_id,
                cause_message_id: &cause,
                reissue: i.reissue.is_some(),
            });
            // TC0b — 이 턴이 돌 하네스를 임대마다 한 줄(측정만). 러너가 실은 칸이 없거나 틀리면 줄이 없다 — 발급·답은 그대로다.
            super::measure::turn_harness(
                &agent_id,
                &i.lease_id,
                &i.channel_id,
                &i.thread_root_id,
                v.as_ref().and_then(|v| v.get("harness")),
                i.reissue.is_some(),
            );
            // X3a — 발급 tx 가 고른 자격: 빈 칸이면 그 길을 세고, 단계·선호가 바뀌었으면 스레드에 한 줄 남긴다(요청 밖).
            let turn = super::lease_pick::Turn {
                lease_id: &i.lease_id,
                agent_id: &agent_id,
                operator_id: &operator_id,
                channel_id: &i.channel_id,
                thread_root_id: &i.thread_root_id,
            };
            // X5b — 하네스 집합 고르기가 고른 하네스(`on` ∧ 권한일 때만). 러너(X5c)가 이 하네스로 명령을 짓는다.
            let harness = super::lease_pick::lease_harness(i.pick.as_deref()).map(str::to_owned);
            match i.pick.clone() {
                Some(p) => super::lease_pick::after_commit(&turn, *p).await,
                None => super::lease_pick::lease_pick_off(&agent_id, &i.lease_id),
            }
            let mut lease = json!({
                "id": i.lease_id, "token": i.token, "channelId": i.channel_id,
                "threadRootId": i.thread_root_id, "expiresAt": i.expires_at,
            });
            // FX1a — 목적 루프가 이 임대의 턴 끝을 맡으면(루프 `on` + 이 임대의 러너 표지) 알린다 — 러너가 담당 쪽 대리 실패를
            // 건너뛴다. 아니면 칸을 싣지 않는다(답 모양 그대로).
            if let Some(h) = harness {
                lease["harness"] = json!(h);
            }
            // H3(H0 D5) — 그 턴 하네스에 맞는 모델·effort. 없거나 읽기 실패면 칸을 싣지 않는다(답 모양 그대로).
            // 러너가 이 값으로 짓는 것은 H6 몫이다.
            if let Some(m) = super::lease_model::for_lease(&st.write, &i.lease_id).await {
                if let Some(model) = m.model {
                    lease["model"] = json!(model);
                }
                if let Some(effort) = m.effort {
                    lease["effort"] = json!(effort);
                }
            }
            if recorded && super::objective_loop::covers(super::objective_loop::switch(), &caps) {
                lease[super::objective_loop::LEASE_FIELD] = json!(true);
            }
            // R2b — 정리 회차 임대면(판정은 `bg_round_lease`, 임대 행 하나로만) 표지를 싣는다. 러너가 오퍼레이터에 옮기고,
            // 오퍼레이터는 서버를 거치지 않는 도구(git 자격 등)까지 먼저 거절한다. 보통 임대는 칸을 싣지 않는다(답 모양 그대로).
            // 판정을 못 읽으면 표지를 싣는다 — 오퍼레이터 쪽 자격 도구만 닫히고 턴은 그대로 돈다(닫는 쪽).
            let bg_round = match super::lease_read::is_bg_round(&st.write, &i.lease_id).await {
                Ok(b) => b,
                Err(e) => {
                    eprintln!(
                        "[turnLease] bg_round_lease 판정 실패 lease={} — 회차 표지를 싣는다: {e}",
                        i.lease_id
                    );
                    true
                }
            };
            if bg_round {
                lease[BG_ROUND_FIELD] = json!(true);
            }
            // N2 — 스위치가 `mark`·`on` 일 때만 러너에게 작업 폴더 지문을 바란다고 알린다. 꺼져 있으면 칸이 없고 러너는 뜨지 않는다.
            if super::workdir_note::marks_for(&agent_id) {
                lease[super::workdir_note::LEASE_FIELD] = json!(true);
            }
            no_store(ok_json(&json!({ "lease": lease })))
        }
    }
}

/// `POST /agent/model-rejects` 본문 — (causeMessageId, rejected). 틀리면 None.
fn parse_model_reject(v: &Value) -> Option<(String, bool)> {
    let o = v.as_object()?;
    let cause = o.get("causeMessageId")?.as_str().filter(|s| is_uuid(s))?;
    Some((cause.to_string(), o.get("rejected")?.as_bool()?))
}

/// `POST /agent/model-rejects` `{causeMessageId, rejected}` → `{count}` — 그 부름에서 「모델이 없거나 쓸 수 없다」가 이어진 횟수.
/// `rejected: false` 는 다른 까닭으로 끝나 이어짐이 끊긴 것이다(0 으로). 러너가 다시 뜨거나 다른 기기가 이어받아도 세던 수를 잇는다.
/// 오래된 부름은 임대 없이도 돌므로 임대를 요구하지 않는다 — 고치는 것은 자기 계정의 열린 깨움 행의 이 칸뿐이다.
pub async fn model_rejects(
    State(st): State<Arc<LeaseState>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (agent_id, _) = match via_operator(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (parts, body) = req.into_parts();
    let (_, v) = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some((cause, rejected)) = v.as_ref().and_then(parse_model_reject) else {
        return bad_request("body: invalid");
    };
    match lease::note_model_reject(&st.write, &agent_id, &cause, rejected).await {
        Ok(count) => no_store(ok_json(&json!({ "count": count }))),
        Err(e) => internal(e),
    }
}

/// 끝내기 본문의 선택 칸 — 러너가 물러나며 재시도를 기다리던 부름을 되돌린다. 정확히 `true` 일 때만이고, 옛 오퍼레이터는 싣지 않는다.
pub const HANDED_BACK_FIELD: &str = "handedBack";

/// `/end`·`/renew` 공통 — 거르기와 (lease id, token, 작업 폴더가 달라졌는가, 되돌리기인가). 셋째 칸(N2)은 끝내기만 읽는다 — 없거나 참·거짓이
/// 아니면 `None`(모름)이고 거절하지 않는다(옛 오퍼레이터는 싣지 않는다).
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy).
async fn lease_and_token(
    id: &str,
    req: Request,
) -> Result<(String, String, Option<bool>, bool), Response> {
    let (parts, body) = req.into_parts();
    let (_, v) = read_body(&parts.headers, body).await?;
    match (is_uuid(id), v.as_ref().and_then(parse_token)) {
        (true, Some(t)) => Ok((
            id.to_string(),
            t,
            v.as_ref().and_then(super::workdir_note::parse),
            v.as_ref().and_then(|v| v.get(HANDED_BACK_FIELD)) == Some(&Value::Bool(true)),
        )),
        _ => Err(bad_request("leaseId and token are required")),
    }
}

/// `POST /agent/turn-leases/{id}/end` — 끝냈으면 204, 없으면 404.
pub async fn end(
    State(st): State<Arc<LeaseState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (agent_id, _) = match via_operator(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (id, token, workdir, handed_back) = match lease_and_token(&id, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let ended = if handed_back {
        lease::hand_back(&st.write, &id, &token, &agent_id).await
    } else {
        lease::end(&st.write, &id, &token, &agent_id).await
    };
    match ended {
        Ok(true) => {
            // N2 — 작업 폴더가 달라졌는가를 적어 둔다(토큰이 맞아 끝난 임대만). 아래 판정과 목적 루프가 읽고 지운다.
            if let Some(changed) = workdir {
                super::workdir_note::put(&id, changed);
            }
            // 다른 기기로 옮기는 예약은 이 턴이 정상으로 끝나야 울린다. 되돌린 부름은 끝난 것이 아니라 다음 러너가 이어 돈다 —
            // 놓아 주면 같은 일이 옮긴 기기와 이어받은 기기에서 두 번 돈다. 그대로 두면 예약 훑기가 접는다([`super::device_pick::DROP_SQL`]).
            if !handed_back {
                super::device_pick::lease_ended(&st.write, &id, &agent_id).await;
            }
            // 턴 끝 판정(그림자) — 요청 밖에서 기록만 한다. 응답은 그대로다.
            super::turn_end_judge::turn_ended(&id, &agent_id);
            // X4b — 풀린 자격 줄을 가진 기기에 반납 알림(단계 `on` 일 때만, 요청 밖).
            super::release_nudge::lease_ended(&id);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => not_found(),
        Err(e) => internal(e),
    }
}

/// `POST /agent/turn-leases/{id}/renew` — 늘린 만료 시각. 끝났거나 만료됐으면 404(되살리지 않는다).
pub async fn renew(
    State(st): State<Arc<LeaseState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (agent_id, operator_id) = match via_operator(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (id, token, _, _) = match lease_and_token(&id, req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    match lease::renew(&st.write, &id, &token, &agent_id, &operator_id).await {
        Ok(Some(at)) => no_store(ok_json(&json!({ "expiresAt": at }))),
        Ok(None) => {
            // V10b — 다른 오퍼레이터에게 넘어가 끝난 임대면 코드로 알린다(상태는 그대로 404). 확인이 실패하면 예전 답이다.
            match lease::superseded(&st.write, &id, &token, &agent_id, &operator_id).await {
                Ok(true) => {
                    lease::note_handover(&agent_id, None, &id, "told", None);
                    no_store(json_err(
                        StatusCode::NOT_FOUND,
                        SUPERSEDED_CODE,
                        "this lease was reissued to another operator",
                    ))
                }
                _ => no_store(not_found()),
            }
        }
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: LeaseState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<LeaseState>>::new()
        .post("/agent/turn-leases", issue)
        .post("/agent/turn-leases/{id}/end", end)
        .post("/agent/turn-leases/{id}/renew", renew)
        .post("/agent/model-rejects", model_rejects)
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
    /// 조용한 기다림 칸은 스위치가 `on` 일 때만 실린다 — 꺼져 있으면 답은 옛 모양 그대로다.
    #[test]
    fn tier_wait_body_carries_the_quiet_field_only_when_on() {
        assert!(!super::parse_quiet_wait("off") && super::parse_quiet_wait("on"));
        assert_eq!(super::super::switches::TIER_WAIT_QUIET.default, "off");
        let off = super::tier_wait_body(2, false);
        assert_eq!(off["error"]["code"], super::TIER_WAIT_CODE);
        assert!(off.get(super::QUIET_WAIT_FIELD).is_none());
        assert_eq!(
            off["error"]["message"],
            "credential tier 2 is busy on this device; the turn waits"
        );
        let on = super::tier_wait_body(2, true);
        assert_eq!(on[super::QUIET_WAIT_FIELD], serde_json::json!(true));
        assert_eq!(on["error"], off["error"]);
    }

    #[test]
    fn tier_wait_event_marks_branch_and_trial() {
        let e = super::tier_wait_event("a", "m", 3, true, true);
        assert_eq!((e.kind, e.value), ("lease.tier_wait", Some(3)));
        assert_eq!(e.ref_id.as_deref(), Some("m"));
        let d = e.detail.unwrap();
        assert_eq!(d["outcome"], "quiet");
        assert_eq!(
            d[super::super::switch_trial::TRIAL_MARK],
            serde_json::json!(true)
        );
        let d = super::tier_wait_event("a", "m", 3, false, false)
            .detail
            .unwrap();
        assert_eq!(d["outcome"], "capped");
        assert!(d.get(super::super::switch_trial::TRIAL_MARK).is_none());
    }

    use super::*;

    /// 나이 때문에 막힌 부름만 칸을 싣는다 — 코드·글은 어느 쪽도 옛 모양 그대로다.
    #[test]
    fn not_invoked_marks_only_calls_that_are_too_old() {
        let plain = not_invoked_body(false);
        assert_eq!(plain["error"]["code"], "not_invoked");
        assert!(plain.get(CALL_TOO_OLD_FIELD).is_none());
        let old = not_invoked_body(true);
        assert_eq!(old["error"], plain["error"]);
        assert_eq!(old[CALL_TOO_OLD_FIELD], true);
    }

    #[test]
    fn model_reject_body_needs_a_uuid_and_a_bool() {
        assert_eq!(
            parse_model_reject(&json!({ "causeMessageId": U, "rejected": true })),
            Some((U.into(), true))
        );
        for bad in [
            json!({}),
            json!({ "causeMessageId": U }),
            json!({ "causeMessageId": "x", "rejected": true }),
            json!({ "causeMessageId": U, "rejected": "true" }),
        ] {
            assert!(parse_model_reject(&bad).is_none(), "{bad}");
        }
    }

    /// C3 — 잡은 줄 거절은 러너가 아는 `lease_used` 로 나간다. 다른 기기가 쥔 경우에만 「물러나 기다림」 칸이 붙는다.
    #[test]
    fn no_claim_answers_as_lease_used_and_marks_held_elsewhere_only_for_other_live() {
        use crate::core::claim_basis::Refused;
        let other = Refused {
            reason: "other_live",
            other_live: true,
            pool: None,
            trial: false,
        };
        let v = no_claim_body(&other);
        assert_eq!(v["error"]["code"], "lease_used");
        assert_eq!(v[NO_CLAIM_FIELD], "other_live");
        assert_eq!(v[HELD_ELSEWHERE_FIELD], true);
        for reason in ["not_held", "no_work"] {
            let v = no_claim_body(&Refused {
                reason,
                other_live: false,
                pool: Some(true),
                trial: false,
            });
            assert_eq!(v["error"]["code"], "lease_used");
            assert_eq!(v[NO_CLAIM_FIELD], reason);
            assert!(v.get(HELD_ELSEWHERE_FIELD).is_none());
        }
    }

    const U: &str = "0b9e8f2a-1c3d-4e5f-8a9b-0c1d2e3f4a5b";

    #[test]
    fn issue_body_matches_zod() {
        assert_eq!(
            parse_issue(&json!({ "causeMessageId": U })),
            Some((U.into(), None))
        );
        assert_eq!(
            parse_issue(&json!({ "causeMessageId": U, "claimHolder": "h" })),
            Some((U.into(), Some("h".into())))
        );
        assert!(parse_issue(&json!({})).is_none());
        assert!(parse_issue(&json!({ "causeMessageId": "x" })).is_none());
        assert!(parse_issue(&json!({ "causeMessageId": U, "claimHolder": "" })).is_none());
        assert!(parse_issue(&json!({ "causeMessageId": U, "claimHolder": null })).is_none());
        assert!(
            parse_issue(&json!({ "causeMessageId": U, "claimHolder": "a".repeat(101) })).is_none()
        );
        assert!(
            parse_issue(&json!({ "causeMessageId": U, "claimHolder": "a".repeat(100) })).is_some()
        );
        assert!(parse_issue(&json!([U])).is_none());
    }

    #[test]
    fn token_length_counts_utf16_like_js() {
        assert!(parse_token(&json!({ "token": "" })).is_none());
        assert!(parse_token(&json!({ "token": "t".repeat(200) })).is_some());
        assert!(parse_token(&json!({ "token": "t".repeat(201) })).is_none());
        // 이모지 하나 = UTF-16 2단위 → 100개가 200.
        assert!(parse_token(&json!({ "token": "😀".repeat(100) })).is_some());
        assert!(parse_token(&json!({ "token": "😀".repeat(101) })).is_none());
        assert!(parse_token(&json!({ "token": 1 })).is_none());
    }
}
