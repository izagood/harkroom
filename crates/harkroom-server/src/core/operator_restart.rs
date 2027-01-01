//! AC5 A3 — 재시작 줄(`POST /accounts/agents/{id}/restart`)을 Rust 오퍼레이터 코어로 옮긴다.
//! TS `accountRoutes.ts` restart 를 그대로 따른다.
//!
//! 오퍼레이터 코어가 `/operator` 소켓을 가져가면 TS 허브는 비어서, TS 의 재시작은 늘 409 `operator_offline` 이다
//! ([재시작] 버튼이 듣지 않는다). 쓰기는 감사 한 줄뿐이라 새 DB 권한은 없다.
//!
//! 순서(TS 와 같다): 권한(`agent.manage`, 대상 에이전트) → 경로 id 400 → 에이전트 404 → 멈춤 409 `stopped`
//! → 배정 409 `not_assigned` → (MO5) `?operatorId=` 가 돌 수 있는 기기가 아니면 409 `not_allowed_device` → 정의 `assign` 다시 밀기
//! → `agent.restart` → 보내는 사이 꺼졌거나 기기가 빠졌으면 다시 거두기 → 하나도 못 보내면 409 `operator_offline` → 감사 → 202 `{ operatorId, operatorIds }`.
use super::operator::OperatorCore;
use super::operator_assign::DEFINITION_SQL;
use crate::auth::{Account, Auth};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::perm::{Target, TargetKind, require_cap};
use crate::write::{AuditEntry, record_audit};
use crate::writes_settings::ip_of;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;
use std::sync::Arc;

macro_rules! db {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return internal(e),
        }
    };
}

fn disabled_first() -> Response {
    json_err(
        StatusCode::CONFLICT,
        "disabled",
        "사용 중지된 에이전트다 — 먼저 다시 켠다",
    )
}

fn not_allowed_device() -> Response {
    json_err(
        StatusCode::CONFLICT,
        "not_allowed_device",
        "그 기기에서는 이 에이전트가 돌지 않는다",
    )
}

/// `POST /accounts/agents/{id}/restart` — 배정은 그대로 두고 새 정의(`assign`)를 먼저 민 뒤 `agent.restart` 를 보낸다.
pub async fn restart(
    State(core): State<Arc<OperatorCore>>,
    Path(agent_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let target = Target {
        kind: TargetKind::Agent,
        id: &agent_id,
    };
    let me = match require_cap(&core.pool, &auth, "agent.manage", Some(target)).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !is_zod_uuid(&agent_id) {
        return json_err(StatusCode::BAD_REQUEST, "invalid_request", "id: invalid");
    }
    // TS `getAgent` 와 같은 대상: 지우지 않은 에이전트 계정. (handle, 멈춤 요청 여부, 사용 중지 여부)
    let row: Option<(String, bool, bool)> = db!(sqlx::query_as(
        "select a.handle, c.stop_requested_at is not null, a.disabled_at is not null \
           from account a left join agent_config c on c.account_id = a.id \
          where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null"
    )
    .bind(&agent_id)
    .fetch_optional(&core.pool)
    .await);
    let Some((handle, stopped, disabled)) = row else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    if disabled {
        return disabled_first();
    }
    if stopped {
        return stopped_first();
    }
    let pick = picked_operator(parts.uri.query());
    if pick == Pick::Bad {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "operatorId: invalid",
        );
    }
    // 정의 보내기부터 감사까지 한 일이다 — 요청이 끊겨도 보낸 것을 거두는 데까지 간다.
    let ip = ip_of(&parts, &core.trust);
    let job = send_and_record(core, agent_id, handle, me, ip, pick);
    super::agent_disable::detached(job)
        .await
        .unwrap_or_else(|| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "internal error",
            )
        })
}

fn stopped_first() -> Response {
    json_err(
        StatusCode::CONFLICT,
        "stopped",
        "멈춰 둔 에이전트다 — 먼저 실행(되돌리기)을 누른다",
    )
}

/// 고른 기기에 정의와 `agent.restart` 를 보내고([`send_restart`]), 그 사이 꺼졌거나 빠졌으면 거두고, 감사를 남긴다.
async fn send_and_record(
    core: Arc<OperatorCore>,
    agent_id: String,
    handle: String,
    me: Account,
    ip: Option<String>,
    pick: Pick,
) -> Response {
    let (asked, mut sent_to) = match db!(send_restart(&core, &agent_id, &pick).await) {
        Sent::NotAssigned => {
            return json_err(
                StatusCode::CONFLICT,
                "not_assigned",
                "배정된 오퍼레이터가 없다",
            );
        }
        Sent::NotAllowed => return not_allowed_device(),
        Sent::To { asked, online } => (asked, online),
    };
    // 보내는 사이 꺼졌으면 거두고, 꺼진 에이전트와 같은 답을 준다.
    if super::agent_disable::withdraw_if_off(&core.pool, &core.hub, &agent_id, &sent_to).await {
        for op in &sent_to {
            core.hub.forget_restart(op, &agent_id);
        }
        return disabled_first();
    }
    // 보내는 사이 빠진 기기에서도 거둔다. 그 기기는 다시 띄운 기기로 세지 않는다.
    let gone =
        super::agent_disable::withdraw_from_removed(&core.pool, &core.hub, &agent_id, &asked).await;
    for op in &gone {
        core.hub.forget_restart(op, &agent_id);
    }
    sent_to.retain(|op| !gone.contains(op));
    if gone.len() == asked.len() {
        // 보내는 사이 쉬게 했으면 처음부터 쉬던 에이전트와 같은 답을 준다.
        if db!(super::operator_assign::held_back(&core.pool, &agent_id).await) {
            return stopped_first();
        }
        return not_allowed_device();
    }
    let Some(op) = sent_to.first().cloned() else {
        return json_err(
            StatusCode::CONFLICT,
            "operator_offline",
            "그 오퍼레이터가 지금 붙어 있지 않다",
        );
    };
    record_audit(
        &core.write,
        AuditEntry {
            action: "agent.restart.requested",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&agent_id),
            ip: ip.as_deref(),
            detail: json!({ "handle": handle, "operatorId": op, "operatorIds": sent_to }),
        },
    )
    .await;
    // `operatorId` 는 옛 화면용(첫 기기), `operatorIds` 는 실제로 다시 띄운 기기 전부(MO5).
    let mut r = json_ok(json!({ "operatorId": op, "operatorIds": sent_to }).to_string());
    *r.status_mut() = StatusCode::ACCEPTED;
    r
}

/// [`send_restart`] 의 결과.
enum Sent {
    NotAssigned,
    NotAllowed,
    /// 보내려던 기기와, 그중 붙어 있어 실제로 받은 기기.
    To {
        asked: Vec<String>,
        online: Vec<String>,
    },
}

/// 고른 기기마다 지금 정의(`assign`)를 먼저, 이어서 `agent.restart` 를 보낸다. 받을 기기와 정의는 차례([`in_order`]) 안에서 읽는다.
///
/// [`in_order`]: super::agent_disable::in_order
async fn send_restart(core: &OperatorCore, agent_id: &str, pick: &Pick) -> sqlx::Result<Sent> {
    super::agent_disable::in_order(async {
        // MO5 — 배정 기기(맨 앞)와, 문지기 켬이면 허용 표에 유효한 기기. `?operatorId=` 로 그중 하나만 고를 수 있다.
        let devices = super::gate_shadow::targets_in_turn(&core.pool, agent_id).await?;
        if devices.is_empty() {
            return Ok(Sent::NotAssigned);
        }
        let targets: Vec<(String, bool)> = devices
            .into_iter()
            .filter(|(d, _)| !matches!(pick, Pick::One(op) if op != d))
            .collect();
        if targets.is_empty() {
            return Ok(Sent::NotAllowed);
        }
        // 새 정의를 먼저 보낸다 — 오퍼레이터는 마지막으로 받은 정의로 다시 띄운다(TS 주석).
        let mut tx = super::agent_disable::read_tx(&core.pool).await?;
        let definition: Option<String> = sqlx::query_scalar(DEFINITION_SQL)
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        let definition =
            definition.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok());
        let mut frames = Vec::with_capacity(targets.len());
        for (op, extra) in targets {
            let frame = match &definition {
                Some(def) => {
                    let def = super::operator_assign::mark_pool(def.clone(), extra);
                    let def = super::device_allow::with_line_pools(def, agent_id, &op).await?;
                    Some(super::agent_disable::assign_frame(agent_id, &def))
                }
                None => None,
            };
            frames.push((op, frame));
        }
        // 여기부터는 기다림이 없다.
        let mut online = Vec::new();
        for (op, frame) in &frames {
            let pushed = frame.as_ref().is_none_or(|f| core.hub.send(op, f));
            core.hub.note_restart(op, agent_id);
            if pushed
                && core
                    .hub
                    .send(op, &json!({ "type": "agent.restart", "agentId": agent_id }))
            {
                online.push(op.clone());
            } else {
                core.hub.forget_restart(op, agent_id);
            }
        }
        let asked = frames.into_iter().map(|(op, _)| op).collect();
        Ok(Sent::To { asked, online })
    })
    .await
}

/// `?operatorId=` — 없으면 전부, uuid 면 그 기기 하나, 그 밖이면 400.
#[derive(Debug, PartialEq)]
enum Pick {
    All,
    One(String),
    Bad,
}

fn picked_operator(query: Option<&str>) -> Pick {
    let Some(q) = query else { return Pick::All };
    let mut found = None;
    for pair in q.split('&') {
        if let Some(v) = pair.strip_prefix("operatorId=") {
            if found.is_some() {
                return Pick::Bad;
            }
            found = Some(v);
        }
    }
    match found {
        None => Pick::All,
        Some(v) if is_zod_uuid(v) => Pick::One(v.to_ascii_lowercase()),
        Some(_) => Pick::Bad,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_pick_from_query() {
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(picked_operator(None), Pick::All);
        assert_eq!(picked_operator(Some("x=1")), Pick::All);
        assert_eq!(
            picked_operator(Some(&format!("operatorId={id}"))),
            Pick::One(id.into())
        );
        assert_eq!(picked_operator(Some("operatorId=nope")), Pick::Bad);
        assert_eq!(
            picked_operator(Some(&format!("operatorId={id}&operatorId={id}"))),
            Pick::Bad
        );
    }
}
