//! 오퍼레이터가 붙을 때(hello) 그 오퍼레이터의 배정을 전부 다시 민다(AC5 A1, TS `routes/assignmentRoutes.ts` 의 `hub.onFrame`).
//!
//! 서버는 끊기면 잊고 오퍼레이터는 재접속마다 처음부터다 — 이 재전송이 없으면 서버가 재시작한 뒤 아무도 러너를 띄우지 않는다.
//! 오퍼레이터 코어가 이 프로세스로 오면 hello 는 이 허브로만 오므로(TS 허브는 비어 있다) 여기서 답해야 한다.
//!
//! - 종료 요청(`agent_config.stop_requested_at`)이 걸린 에이전트는 밀지 않는다 — 밀면 붙을 때마다 멈춘 러너가 살아난다.
//! - 사용 중지된 에이전트(`account.disabled_at`)도 밀지 않고, 묶음마다 `unassign{drain:false}` 를 함께 보낸다 — 끌 때 붙어 있지
//!   않던 기기에 러너가 남아 있으면 여기서 거둔다. 지운 에이전트도 같다(기기가 hello 에 알린 것으로 가린다).
//! - 도는 기기를 줄에서 정하면, 기기가 알린 것 가운데 책임자가 그 기기의 주인이 아닌 에이전트도 바로 거둔다
//!   (`agent_disable::withdraw_foreign`).
//! - 묶음 끝의 `assign.synced{agentIds}` 에는 실제로 보냈고 아직 이 기기에서 도는 것만 싣는다. 오퍼레이터는 이 목록에 없는 **채택한** 러너만 회수한다.
//!   조회가 실패하면 그 연결이 살아 있는 동안 간격을 늘려 가며 될 때까지 다시 한다([`until_sent`]). 그동안 `assign.synced` 는 보내지
//!   않는다 — 오퍼레이터는 회수하지 않는다(안 죽이는 쪽).
//! - hello 를 놓친 경우: 프레임 구독(broadcast)이 밀려 `Lagged` 가 나면 어느 hello 가 빠졌는지 알 수 없다. 그래서 그때는 **지금
//!   붙어 있는 오퍼레이터 전부**에 다시 민다. 재전송은 같은 목록을 다시 보내는 것이라 겹쳐도 해가 없다(assign 은 같은 정의로
//!   덮어쓰고, synced 는 매번 전체 목록이다).
use super::operator::OperatorCore;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::broadcast;

/// TS `definitionFor` 와 같은 칸(배정과 함께 내려주는 정의 — 머신 값은 없다). 에이전트가 아닌 행은 빠진다.
const RESYNC_SQL: &str = "select a.agent_id::text, json_build_object(\
       'agentId', ac.id, 'handle', ac.handle, 'harness', coalesce(c.harness, 'claude-code'), \
       'instructions', coalesce(c.instructions, ''), 'model', c.model, 'effort', c.effort, \
       'mentionPermission', coalesce(c.mention_permission, 'auto'), \
       'workingDirDefault', c.working_dir, 'ownerAccountId', c.owner_account_id, \
       'credentialScope', coalesce(c.credential_scope, 'none'), \
       'mcpServers', coalesce((select json_agg(m.name order by m.name) from agent_mcp_server m where m.agent_id = ac.id), '[]'::json)\
     )::text \
     from agent_assignment a \
     join account ac on ac.id = a.agent_id and ac.kind = 'agent' \
     left join agent_config c on c.account_id = a.agent_id \
     where a.operator_id = $1::uuid and c.stop_requested_at is null and ac.disabled_at is null \
     order by a.assigned_at, a.agent_id";

/// MO2b 켬 — 허용만 된 에이전트(`$1` id 목록)의 정의. 칸은 [`RESYNC_SQL`] 과 같다(시험이 본다).
const RESYNC_EXTRA_SQL: &str = "select ac.id::text, json_build_object(\
       'agentId', ac.id, 'handle', ac.handle, 'harness', coalesce(c.harness, 'claude-code'), \
       'instructions', coalesce(c.instructions, ''), 'model', c.model, 'effort', c.effort, \
       'mentionPermission', coalesce(c.mention_permission, 'auto'), \
       'workingDirDefault', c.working_dir, 'ownerAccountId', c.owner_account_id, \
       'credentialScope', coalesce(c.credential_scope, 'none'), \
       'mcpServers', coalesce((select json_agg(m.name order by m.name) from agent_mcp_server m where m.agent_id = ac.id), '[]'::json), \
       'runnerPool', true\
     )::text \
     from account ac \
     left join agent_config c on c.account_id = ac.id \
     where ac.id = any($1::uuid[]) and ac.kind = 'agent' and c.stop_requested_at is null and ac.disabled_at is null \
     order by ac.id";

/// 이 기기(`$1`)의 사용 중지된 에이전트 — 배정된 것.
const DISABLED_HERE_SQL: &str = "select a.agent_id::text from agent_assignment a \
       join account ac on ac.id = a.agent_id and ac.kind = 'agent' and ac.disabled_at is not null \
      where a.operator_id = $1::uuid";

/// [`DISABLED_HERE_SQL`] 의 허용 줄 판 — 문지기 켬일 때만 본다.
const DISABLED_ALLOWED_SQL: &str = "select al.agent_id::text from agent_operator_allow al \
       join account ac on ac.id = al.agent_id and ac.kind = 'agent' and ac.disabled_at is not null \
      where al.operator_id = $1::uuid";

async fn disabled_here(pool: &sqlx::PgPool, operator_id: &str) -> sqlx::Result<Vec<String>> {
    let mut out: Vec<String> = sqlx::query_scalar(DISABLED_HERE_SQL)
        .bind(operator_id)
        .fetch_all(pool)
        .await?;
    if let Some(gate) = super::gate_shadow::gate_pool() {
        let more: Vec<String> = sqlx::query_scalar(DISABLED_ALLOWED_SQL)
            .bind(operator_id)
            .fetch_all(gate)
            .await?;
        out.extend(more);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

pub(super) fn spawn_resync(core: Arc<OperatorCore>) {
    let mut frames = core.hub.subscribe_frames();
    tokio::spawn(async move {
        loop {
            let targets = match frames.recv().await {
                Ok((operator_id, frame)) => {
                    if frame.get("type").and_then(Value::as_str) != Some("hello") {
                        continue;
                    }
                    vec![operator_id]
                }
                // 놓친 hello 를 알 수 없다 — 붙어 있는 오퍼레이터 전부에 다시 민다.
                Err(broadcast::error::RecvError::Lagged(_)) => core.hub.online_ids(),
                Err(broadcast::error::RecvError::Closed) => break,
            };
            for operator_id in targets {
                tokio::spawn(resync(core.clone(), operator_id));
            }
        }
    });
}

/// 이 오퍼레이터가 받을 정의 전부를 읽어 `assign` 으로 보낸다. 보낸 에이전트를 돌려준다. 하나라도 못 읽으면 아무것도 보내지 않는다.
/// 읽기부터 보내기까지가 한 차례(`in_order`)라, 늦게 성공해도 그때의 값이고 더 새 정의를 덮지 않는다. `conn` 이 지금 연결이 아니면 가지 않는다.
async fn send_definitions(
    core: &OperatorCore,
    operator_id: &str,
    conn: u64,
) -> sqlx::Result<Vec<String>> {
    super::agent_disable::in_order(async {
        let mut tx = super::agent_disable::read_tx(&core.pool).await?;
        let mut rows: Vec<(String, String)> = sqlx::query_as(RESYNC_SQL)
            .bind(operator_id)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        let ids = match super::run_device::agents_now(operator_id).await? {
            // 도는 기기를 줄에서 정하면 그 셈에 든 에이전트만 보낸다 — 배정돼 있어도 셈에 없으면 뺀다.
            Some(mut runs) => {
                rows.retain(|(a, _)| runs.contains(a));
                runs.retain(|a| !rows.iter().any(|(r, _)| r == a));
                runs
            }
            // MO2b 켬: 허용 표에만 있는 에이전트도 보낸다.
            None => super::gate_shadow::extra_agents(operator_id).await?,
        };
        if !ids.is_empty() {
            let mut tx = super::agent_disable::read_tx(&core.pool).await?;
            let extra: Vec<(String, String)> = sqlx::query_as(RESYNC_EXTRA_SQL)
                .bind(&ids)
                .fetch_all(&mut *tx)
                .await?;
            tx.commit().await?;
            rows.extend(extra);
        }
        let mut defs = Vec::with_capacity(rows.len());
        for (agent_id, definition) in rows {
            let Ok(definition) = serde_json::from_str::<Value>(&definition) else {
                continue;
            };
            let definition =
                super::device_allow::with_line_pools(definition, &agent_id, operator_id).await?;
            defs.push((agent_id, definition));
        }
        for (agent_id, definition) in &defs {
            core.hub.send_on(
                operator_id,
                conn,
                &super::agent_disable::assign_frame(agent_id, definition),
            );
        }
        Ok(defs.into_iter().map(|(a, _)| a).collect())
    })
    .await
}

/// 다시 밀기의 한 단계가 실패했다 — 어느 기기의 어느 단계가 왜 실패했는지 남긴다.
fn log_resync(step: &str, operator_id: &str, e: &sqlx::Error) {
    let code = e.as_database_error().and_then(|d| d.code());
    eprintln!(
        "core: operator {step} resync failed: operator={operator_id} cause={}{}",
        crate::db_trace::kind(e),
        code.map(|c| format!(":{c}")).unwrap_or_default()
    );
}

/// 정의를 보낸 **뒤** 묶음을 닫는다 — 꺼졌거나 이 기기에서 빠진 것을 거두고 `assign.synced` 를 보낸다.
/// 다시 불러도 된다: 읽기를 처음부터 다시 하고, `assign.synced` 는 다 읽은 뒤에만 나간다.
///
/// `conn` 은 정의를 보낸 연결이다. 다시 해 보는 사이 기기가 다시 붙었으면 그만둔다 — 새 연결의 묶음은 그 hello 가 보내고,
/// 옛 목록이 새 연결에 가면 그 사이 더해진 에이전트의 러너가 회수된다.
async fn close_bundle(
    core: &OperatorCore,
    operator_id: &str,
    conn: u64,
    sent: &[String],
) -> sqlx::Result<()> {
    if core.hub.conn_of(operator_id) != Some(conn) {
        return Ok(());
    }
    // 정의를 보낸 **뒤에** 읽는다: 그 사이 꺼진 에이전트도 여기서 걸리고, 이보다 늦게 꺼지면 끄는 쪽의 신호가 뒤에 간다.
    // 보낸 것과 기기가 돌린다고 알린 것도 본다 — 지운 에이전트는 배정·허용 줄이 없어 그 둘로만 보인다.
    let mut seen = core.hub.announced_agents(operator_id);
    seen.extend(sent.iter().cloned());
    let off = async {
        let mut ids = disabled_here(&core.pool, operator_id).await?;
        ids.extend(super::agent_disable::off_among(&core.pool, &seen).await?);
        ids.sort();
        ids.dedup();
        Ok::<_, sqlx::Error>(ids)
    }
    .await
    .inspect_err(|e| log_resync("disabled-agent", operator_id, e))?;
    for id in &off {
        core.hub
            .send_on(operator_id, conn, &super::agent_disable::unassign_frame(id));
    }
    let left = sent.iter().filter(|s| !off.contains(s)).cloned().collect();
    // 그 사이 이 기기에서 빠진 것도 거두고 묶음을 닫는다.
    super::agent_disable::finish_resync(&core.pool, &core.hub, operator_id, conn, left)
        .await
        .inspect_err(|e| log_resync("removed-agent", operator_id, e))
}

/// 다시 해 보는 첫 간격과 상한 — 실패할 때마다 두 배로 는다.
const RESYNC_WAIT: Duration = Duration::from_secs(2);
const RESYNC_WAIT_MAX: Duration = Duration::from_secs(60);

/// `failed` 번 실패한 뒤의 간격(0부터). `r`(0~255)로 반에서 전체 사이에 흩는다 — 여러 기기가 한꺼번에 다시 읽지 않게.
fn resync_wait(failed: u32, r: u8) -> Duration {
    let full = RESYNC_WAIT
        .saturating_mul(1 << failed.min(16))
        .min(RESYNC_WAIT_MAX);
    full / 2 + full / 2 * u32::from(r) / 255
}

/// 연결마다 마지막에 시작한 다시 밀기 — 같은 연결에 새로 시작하면 앞의 것은 그만둔다.
struct ResyncTurn {
    conn: u64,
    turn: u64,
}

static RESYNC_TURNS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

impl ResyncTurn {
    fn turns() -> MutexGuard<'static, BTreeMap<u64, u64>> {
        RESYNC_TURNS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(conn: u64) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let mut turns = Self::turns();
        let turn = N.fetch_add(1, Ordering::Relaxed);
        turns.insert(conn, turn);
        Self { conn, turn }
    }

    fn is_last(&self) -> bool {
        Self::turns().get(&self.conn) == Some(&self.turn)
    }
}

impl Drop for ResyncTurn {
    fn drop(&mut self) {
        let mut turns = Self::turns();
        if turns.get(&self.conn) == Some(&self.turn) {
            turns.remove(&self.conn);
        }
    }
}

/// `job` 이 될 때까지 [`resync_wait`] 만큼 쉬며 다시 한다. `live` 가 거짓이 되면 그만두고 `None` 이다 — 쉬는 중에도
/// 연결이 닫히는 대로(`closes`) 다시 본다.
async fn until_sent<T, F: Future<Output = sqlx::Result<T>>>(
    mut closes: broadcast::Receiver<String>,
    live: impl Fn() -> bool,
    job: impl Fn() -> F,
) -> Option<T> {
    let mut failed = 0;
    while live() {
        if let Ok(v) = job().await {
            return Some(v);
        }
        let mut r = [0u8; 1];
        // 난수를 못 얻으면 흩지 않을 뿐이다.
        let _ = getrandom::fill(&mut r);
        let wait = tokio::time::sleep(resync_wait(failed, r[0]));
        tokio::pin!(wait);
        failed = failed.saturating_add(1);
        while live() {
            tokio::select! {
                _ = &mut wait => break,
                got = closes.recv() => if let Err(broadcast::error::RecvError::Closed) = got {
                    return None;
                },
            }
        }
    }
    None
}

/// 한 오퍼레이터의 배정 전부 → `assign` 여러 개 → `assign.synced`.
async fn resync(core: Arc<OperatorCore>, operator_id: String) {
    // 그 사이 끊겼으면 보낼 곳이 없다 — 다음 hello 가 다시 한다.
    let Some(conn) = core.hub.conn_of(&operator_id) else {
        return;
    };
    // 정의를 못 읽어도 거두기는 한다 — 따로 돈다.
    let (hub, op) = (core.hub.clone(), operator_id.clone());
    tokio::spawn(async move { super::agent_disable::withdraw_foreign(&hub, &op, conn).await });
    let turn = ResyncTurn::take(conn);
    let live = || turn.is_last() && core.hub.conn_of(&operator_id) == Some(conn);
    let Some(sent) = until_sent(core.hub.subscribe_closes(), live, || async {
        send_definitions(&core, &operator_id, conn)
            .await
            .inspect_err(|e| log_resync("assignment", &operator_id, e))
    })
    .await
    else {
        return;
    };
    let close = || close_bundle(&core, &operator_id, conn, &sent);
    if until_sent(core.hub.subscribe_closes(), live, close)
        .await
        .is_none()
    {
        return;
    }
    // MO2a 그림자: 허용 표로 골랐다면 무엇을 더 보내고 덜 보냈을지 잰다(보낸 것은 그대로).
    super::gate_shadow::note_resync(&operator_id);
}

// ── 배정 줄(AC5 A1b, TS `assignmentRoutes.ts` 의 PUT·DELETE `/accounts/agents/:id/assignment`) ──
//
// 배정은 양쪽의 동의다: 서버 쪽에서 고르고(소유자/관리자) ∧ 오퍼레이터가 그 에이전트를 능력으로 등록했어야 한다.
// 재배정은 이전 오퍼레이터에 `unassign{drain:true}` → 새 오퍼레이터에 `assign` 순서다(같은 에이전트를 두 곳이 동시에 돌리지 않는다).
// 판정 순서는 TS 와 같다 — PUT: 인증(401) → 경로 id(400) → 본문(400) → 오퍼레이터(404) → 권한(403) → 능력(409) → 정의(404)
// → 하네스(409) → 개인 자격증명(403) → 쓰기. DELETE: 권한(`agent.manage`, 대상 에이전트) → 배정(404) → 지우기.

use crate::auth::Auth;
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::perm::{Target, TargetKind, can, require_cap};
use crate::write::{AuditEntry, Body, read_body, record_audit};
use crate::writes_settings::ip_of;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

pub(super) const DEFINITION_SQL: &str = "select json_build_object(\
       'agentId', ac.id, 'handle', ac.handle, 'harness', coalesce(c.harness, 'claude-code'), \
       'instructions', coalesce(c.instructions, ''), 'model', c.model, 'effort', c.effort, \
       'mentionPermission', coalesce(c.mention_permission, 'auto'), \
       'workingDirDefault', c.working_dir, 'ownerAccountId', c.owner_account_id, \
       'credentialScope', coalesce(c.credential_scope, 'none'), \
       'mcpServers', coalesce((select json_agg(m.name order by m.name) from agent_mcp_server m where m.agent_id = ac.id), '[]'::json)\
     )::text \
     from account ac left join agent_config c on c.account_id = ac.id \
     where ac.id = $1::uuid and ac.kind = 'agent'";

const ASSIGNMENT_SQL: &str = concat!(
    "select json_build_object('agentId', agent_id, 'operatorId', operator_id, 'assignedBy', assigned_by, 'assignedAt', ",
    crate::iso!("assigned_at"),
    ")::text from agent_assignment where agent_id = $1::uuid"
);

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

fn err(status: StatusCode, code: &str, msg: &str) -> Response {
    json_err(status, code, msg)
}

fn json_text(body: String) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn assignment_of(pool: &sqlx::PgPool, agent_id: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(ASSIGNMENT_SQL)
        .bind(agent_id)
        .fetch_optional(pool)
        .await
}

/// 밀지 않는 에이전트인가 — 쉬게 해 뒀거나 사용 중지됐다.
pub(super) async fn held_back(
    db: impl sqlx::PgExecutor<'_>,
    agent_id: &str,
) -> Result<bool, sqlx::Error> {
    let hit: Option<i32> = sqlx::query_scalar(
        "select 1 from account a left join agent_config c on c.account_id = a.id \
          where a.id = $1::uuid and (c.stop_requested_at is not null or a.disabled_at is not null)",
    )
    .bind(agent_id)
    .fetch_optional(db)
    .await?;
    Ok(hit.is_some())
}

/// 하네스 능력: 오퍼레이터가 그 하네스를 **없다고 말했을 때만** 거절한다(말하지 않았으면 모른다 — 옛 오퍼레이터·빈 표).
fn harness_missing(caps: &Value, harness: &str) -> bool {
    caps.get("harnesses")
        .and_then(|h| h.get(harness))
        .and_then(|h| h.get("installed"))
        .and_then(Value::as_bool)
        == Some(false)
}

fn capable(caps: &Value, agent_id: &str) -> bool {
    caps.get("agentIds")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(agent_id)))
}

/// `PUT /accounts/agents/{id}/assignment` — `{ operatorId }`.
pub async fn put_assignment(
    State(core): State<Arc<OperatorCore>>,
    Path(agent_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let body = tri!(read_body(&parts.headers, body).await);
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let Some(me) = auth.account.clone() else {
        return err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    };
    if !is_zod_uuid(&agent_id) {
        return err(StatusCode::BAD_REQUEST, "invalid_request", "id: invalid");
    }
    let operator_id = match &body {
        Body::Json(Value::Object(m)) => match m.get("operatorId") {
            Some(Value::String(s)) if is_zod_uuid(s) => s.clone(),
            _ => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "operatorId: invalid",
                );
            }
        },
        Body::None => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "operatorId: required",
            );
        }
        _ => return err(StatusCode::BAD_REQUEST, "bad_request", "body: invalid"),
    };

    let owner: Option<String> = db!(sqlx::query_scalar(
        "select owner_account_id::text from operator where id = $1::uuid and revoked_at is null"
    )
    .bind(&operator_id)
    .fetch_optional(&core.pool)
    .await);
    let Some(owner) = owner else {
        return err(StatusCode::NOT_FOUND, "not_found", "그런 오퍼레이터가 없다");
    };
    // 소유자는 **자기** 오퍼레이터에만 배정한다. 남의 오퍼레이터에 넣는 것은 그 사람의 머신에 프로세스를 띄우는 일이라
    // 전역 agent.manage 가 필요하다.
    let target = Target {
        kind: TargetKind::Agent,
        id: &agent_id,
    };
    let allowed = if owner == me.id {
        db!(can(&core.pool, &me, "agent.manage", Some(&target)).await)
    } else {
        db!(can(&core.pool, &me, "agent.manage", None).await)
    };
    if !allowed {
        return err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "이 에이전트를 그 오퍼레이터에 배정할 권한이 없다",
        );
    }

    let caps = core.hub.capabilities(&operator_id);
    let Some(caps) = caps.filter(|c| capable(c, &agent_id)) else {
        return err(
            StatusCode::CONFLICT,
            "not_capable",
            "그 오퍼레이터가 이 에이전트를 돌릴 수 있다고 등록하지 않았다 — 오프라인이거나 로컬 설정에 없다",
        );
    };

    let definition: Option<String> = db!(sqlx::query_scalar(DEFINITION_SQL)
        .bind(&agent_id)
        .fetch_optional(&core.pool)
        .await);
    let Some(definition) = definition.and_then(|d| serde_json::from_str::<Value>(&d).ok()) else {
        return err(StatusCode::NOT_FOUND, "not_found", "그런 에이전트가 없다");
    };
    let harness = definition
        .get("harness")
        .and_then(Value::as_str)
        .unwrap_or("");
    if harness_missing(&caps, harness) {
        return err(
            StatusCode::CONFLICT,
            "harness_missing",
            &format!("그 오퍼레이터의 머신에 {harness} 가 설치돼 있지 않다"),
        );
    }
    // 개인 자격증명을 쥔 에이전트는 **소유자 자신의** 오퍼레이터에만 간다(admin 도 예외 없음).
    if definition.get("credentialScope").and_then(Value::as_str) == Some("personal")
        && definition.get("ownerAccountId").and_then(Value::as_str) != Some(owner.as_str())
    {
        return err(
            StatusCode::FORBIDDEN,
            "personal_on_foreign_operator",
            "개인 자격증명을 쥔 에이전트는 소유자 자신의 오퍼레이터에만 배정할 수 있다",
        );
    }

    // 이전 자리·배정·비밀 grant 세우기를 한 트랜잭션으로(TS 는 따로 쓴다 — 중간에 끊겨 반만 남지 않게).
    let mut tx = db!(core.write.begin().await);
    let previous: Option<String> = db!(sqlx::query_scalar(
        "select operator_id::text from agent_assignment where agent_id = $1::uuid for update"
    )
    .bind(&agent_id)
    .fetch_optional(&mut *tx)
    .await);
    db!(
        sqlx::query(
            "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) \
             on conflict (agent_id) do update set operator_id = excluded.operator_id, assigned_by = excluded.assigned_by, assigned_at = now()"
        )
        .bind(&agent_id)
        .bind(&operator_id)
        .bind(&me.id)
        .execute(&mut *tx)
        .await
    );
    // 다른 오퍼레이터에 묶인 비밀 grant 는 세운다 — 비밀 소유자가 믿은 것은 그 머신이었다.
    db!(super::secret_device::suspend_on_move(&mut tx, &agent_id, &operator_id).await);
    use super::grant_pause as pause;
    let reason = "assignment_changed";
    let stopped = pause::stopped_in(&mut tx, &agent_id, reason).await;
    let ip = ip_of(&parts, &core.trust);
    let who = pause::DeviceActor {
        id: &me.id,
        handle: Some(&me.handle),
        ip: ip.as_deref(),
    };
    let moved = previous.as_deref() != Some(operator_id.as_str());
    pause::device_audit(&mut tx, who, &agent_id, reason, moved).await;
    let session = super::decide_routes::human_session(&me, &auth);
    // 커밋부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 두 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        db!(tx.commit().await);
        pause::notify_device(&me.id, session, stopped);
        // H1 허용 표(기록만) — 커밋 뒤, 요청 밖에서 맞춘다. 실패해도 배정은 그대로다.
        super::device_allow::sync(Some(&agent_id));

        // 순서가 계약이다: 이전 곳이 먼저 놓고(drain), 새 곳이 잡는다.
        // 도는 기기를 줄에서 정하면 이전 곳도 계속 돌 수 있다 — 셈에서 빠졌을 때만 놓는다.
        let by_lines = super::run_device::on();
        let left = previous.clone().filter(|p| *p != operator_id);
        // 놓기는 기다림 없는 보내기다 — 감사 쓰기가 멈춰도 이전 곳이 계속 돌지 않게 감사보다 먼저 한다.
        if let Some(prev) = left.as_deref().filter(|_| !by_lines) {
            core.hub.send(
                prev,
                &json!({ "type": "unassign", "agentId": agent_id, "drain": true }),
            );
        }

        // 감사는 DB 를 읽어야 하는 보내기보다 먼저 — 배정은 이미 저장됐으니 보내기가 어떻게 끝나든 남는다.
        record_audit(
            &core.write,
            AuditEntry {
                action: "agent.assigned",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&agent_id),
                ip: ip.as_deref(),
                detail: json!({ "operatorId": operator_id, "previous": previous }),
            },
        )
        .await;

        if let Some(prev) = left.filter(|_| by_lines) {
            super::agent_disable::withdraw_from_removed(&core.pool, &core.hub, &agent_id, &[prev])
                .await;
        }
        // 멈춰 뒀거나 사용 중지된 에이전트는 자리만 옮기고 띄우지 않는다 — 되돌리기·다시 켜기가 새 자리에 민다.
        // 못 보냈으면 뒤에서 다시 해 본다: 배정은 저장됐으니 답은 성공이다.
        let only = (!by_lines).then(|| operator_id.clone());
        let (c, agent) = (core.clone(), agent_id.clone());
        super::agent_disable::now_or_later("assignment push", move || {
            let (c, agent, only) = (c.clone(), agent.clone(), only.clone());
            async move {
                super::agent_disable::push_lines(&c.pool, &c.hub, &agent, only.as_deref()).await
            }
        })
        .await;
        core.events.emit(
            json!({ "type": "agent_assignment.changed", "agentId": agent_id, "audience": "all" }),
        );
        match db!(assignment_of(&core.write, &agent_id).await) {
            Some(row) => json_text(row),
            None => json_text("null".to_string()),
        }
    })
    .await
    .unwrap_or_else(|| internal(sqlx::Error::WorkerCrashed))
}

/// `DELETE /accounts/agents/{id}/assignment` — `agent.manage`(대상 에이전트).
pub async fn delete_assignment(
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
    let me = tri!(require_cap(&core.pool, &auth, "agent.manage", Some(target)).await);
    if !is_zod_uuid(&agent_id) {
        return err(StatusCode::BAD_REQUEST, "invalid_request", "id: invalid");
    }
    let ip = ip_of(&parts, &core.trust);
    // 지우기부터 답까지 한 일이다 — 요청이 끊겨도, 지워졌으면 기기에서 거두기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let previous: Option<String> = db!(sqlx::query_scalar(
            "delete from agent_assignment where agent_id = $1::uuid returning operator_id::text"
        )
        .bind(&agent_id)
        .fetch_optional(&core.write)
        .await);
        let Some(previous) = previous else {
            return err(StatusCode::NOT_FOUND, "not_found", "배정이 없다");
        };
        // MO5(security m2): 문지기 켬이면 허용으로만 정의를 받은 기기에서도 거둔다 — 허용 줄 정리(`sync`)보다 먼저 읽는다.
        // 못 읽어도 막지 않는다: 배정이 없으니 인증·깨움은 이미 닫혔다(m1), 남은 정의는 다음 hello 가 뺀다.
        let by_lines = super::run_device::on();
        let mut devices = super::gate_shadow::allowed_devices(&agent_id)
            .await
            .unwrap_or_else(|_| {
                eprintln!("core: allowed-device withdraw read failed");
                vec![]
            });
        if by_lines {
            // 배정을 빼도 줄이 가리키는 기기에서는 그대로 돈다 — 셈에서 빠진 기기만 거둔다.
            // 후보를 못 읽었어도 이전 배정 기기는 본다.
            devices.push(previous.clone());
            super::agent_disable::withdraw_from_removed(&core.pool, &core.hub, &agent_id, &devices)
                .await;
        } else {
            for op in devices.iter().filter(|op| **op != previous) {
                super::device_allow::withdraw_from(op, &agent_id);
            }
        }
        super::device_allow::sync(Some(&agent_id));
        if !by_lines {
            core.hub.send(
                &previous,
                &json!({ "type": "unassign", "agentId": agent_id, "drain": true }),
            );
        }
        record_audit(
            &core.write,
            AuditEntry {
                action: "agent.unassigned",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&agent_id),
                ip: ip.as_deref(),
                detail: json!({ "operatorId": previous }),
            },
        )
        .await;
        core.events.emit(
            json!({ "type": "agent_assignment.changed", "agentId": agent_id, "audience": "all" }),
        );
        StatusCode::NO_CONTENT.into_response()
    })
    .await
    .unwrap_or_else(|| internal(sqlx::Error::WorkerCrashed))
}

/// MO5 — 허용으로만 받은 기기(`extra`)에 보내는 정의에 풀 표지(`runnerPool: true`)를 단다. 배정 기기 것은 그대로.
pub fn mark_pool(mut def: serde_json::Value, extra: bool) -> serde_json::Value {
    if extra && let Some(o) = def.as_object_mut() {
        o.insert("runnerPool".into(), serde_json::Value::Bool(true));
    }
    def
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_resync_keeps_every_field_and_marks_the_pool() {
        // MO5: 허용으로만 온 정의는 배정 정의와 칸이 같고, 풀 표지만 더한다.
        for k in [
            "'agentId'",
            "'handle'",
            "'harness'",
            "'instructions'",
            "'model'",
            "'effort'",
            "'mentionPermission'",
            "'workingDirDefault'",
            "'ownerAccountId'",
            "'credentialScope'",
            "'mcpServers'",
        ] {
            assert!(RESYNC_SQL.contains(k), "{k}");
            assert!(RESYNC_EXTRA_SQL.contains(k), "{k}");
        }
        assert!(!RESYNC_SQL.contains("'runnerPool'"));
        assert!(RESYNC_EXTRA_SQL.contains("'runnerPool', true"));
    }

    #[test]
    fn resync_waits_grow_to_a_cap_and_spread() {
        let full = |n| resync_wait(n, 255).as_secs();
        assert_eq!([0, 1, 2, 3, 4, 5].map(full), [2, 4, 8, 16, 32, 60]);
        assert_eq!(resync_wait(u32::MAX, 255), RESYNC_WAIT_MAX);
        assert_eq!(resync_wait(9, 0), RESYNC_WAIT_MAX / 2);
        assert!(resync_wait(9, 100) < resync_wait(9, 101));
    }

    /// 붙은 기기 하나와, 늘 실패하는 일을 다시 해 보는 것. 돌려주는 것은 해 본 횟수.
    fn failing(
        hub: &super::super::operator_hub::OperatorHub,
        conn: u64,
    ) -> (Arc<AtomicU64>, tokio::task::JoinHandle<Option<()>>) {
        let (hub, tries) = (hub.clone(), Arc::new(AtomicU64::new(0)));
        let (turn, n) = (ResyncTurn::take(conn), tries.clone());
        let task = tokio::spawn(async move {
            until_sent(
                hub.subscribe_closes(),
                || turn.is_last() && hub.conn_of("op") == Some(conn),
                || async {
                    n.fetch_add(1, Ordering::Relaxed);
                    Err(sqlx::Error::PoolTimedOut)
                },
            )
            .await
        });
        (tries, task)
    }

    #[tokio::test(start_paused = true)]
    async fn resync_retries_stop_as_soon_as_the_link_closes() {
        for replaced in [false, true] {
            let hub = super::super::operator_hub::OperatorHub::new();
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let reg = hub.add_operator("op", tx.clone());
            let (tries, task) = failing(&hub, hub.conn_of("op").unwrap());
            tokio::time::sleep(Duration::from_secs(600)).await;
            let before = tries.load(Ordering::Relaxed);
            assert!(before > 10, "{before}");
            let cut = tokio::time::Instant::now();
            if replaced {
                hub.add_operator("op", tx);
            } else {
                hub.detach(&reg);
            }
            assert_eq!(task.await.unwrap(), None);
            // 쉬던 간격을 마저 기다리지 않는다.
            assert_eq!(cut.elapsed(), Duration::ZERO, "replaced={replaced}");
            assert_eq!(tries.load(Ordering::Relaxed), before);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_resync_of_a_link_keeps_trying() {
        let hub = super::super::operator_hub::OperatorHub::new();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let _reg = hub.add_operator("op", tx);
        let conn = hub.conn_of("op").unwrap();
        let (first, old) = failing(&hub, conn);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (last, task) = failing(&hub, conn);
        let before = first.load(Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(first.load(Ordering::Relaxed), before);
        assert_eq!(old.await.unwrap(), None);
        assert!(last.load(Ordering::Relaxed) > 10);
        task.abort();
    }

    #[test]
    fn mark_pool_only_on_extra_devices() {
        let d = serde_json::json!({ "agentId": "a" });
        assert_eq!(mark_pool(d.clone(), false), d);
        assert_eq!(mark_pool(d, true)["runnerPool"], true);
    }
}
