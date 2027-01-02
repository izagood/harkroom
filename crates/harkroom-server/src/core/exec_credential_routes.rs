//! 실행 자격 줄 관리 HTTP 길(CR1) — [`super::exec_credential`] 의 읽기·쓰기를 그대로 내놓는다. 화면은 아직 없다.
//!
//! | 줄 | 누가 |
//! |---|---|
//! | `GET /exec/credentials` | 사람 |
//! | `POST /exec/credentials` | `key` = 소유자·관리자이면서 그 비밀의 소유자 · `pool` = 그 오퍼레이터의 소유자 |
//! | `PATCH /exec/credentials/{id}` (`{ "name" }`) | `pool` 줄만 · 그 오퍼레이터의 소유자(관리자도 못 함) · `name` 칸 UPDATE GRANT 가 있을 때만 붙는다 |
//! | `PUT /exec/credentials/{id}/account-side` | 그 줄의 주인이 로그인한 앱에서만(관리자도 못 함) · `account_side` 칸 UPDATE GRANT 가 있을 때만 붙는다 · [`super::account_side`] |
//! | `DELETE /exec/credentials/{id}` | `key` = 그 비밀의 소유자 · `pool` = 그 오퍼레이터의 소유자나 관리자 |
//! | `GET /exec/agents/{agentId}/credentials` | 사람 |
//! | `PUT`·`DELETE /exec/agents/{agentId}/credentials/{credentialId}` · `PUT …/default` | 그 에이전트의 소유자 |
//! | `GET`·`PUT /exec/agents/{agentId}/credential-preference` (`{ "kind" }` 선호 연결 종류) | 읽기 = 그 에이전트의 소유자·관리자 · 쓰기 = 그 에이전트의 소유자 · `HARKROOM_RUN_PICK` 이 꺼져 있으면 409 `preference_off` |
//! | `GET`·`PUT /exec/agents/{agentId}/credentials/tiers` (X7 단계) · `…/credential-tiers` (P3 그룹) | 읽기 = 그 에이전트의 소유자·관리자 · 쓰기 = 그 에이전트의 소유자(관리자도 못 함) · 단계 고르기(`HARKROOM_CRED_TIER=on`)일 때만 — 아니면 409 `tier_off` |
//! | `GET /exec/agents/{agentId}/lines` (AG1 줄 상태) | 그 에이전트의 소유자·관리자 · 읽기 GRANT 가 다 있을 때만 붙는다 |
//!
//! - **판정은 전부 [`super::exec_credential`] 이 한다** — 이 파일은 요청을 풀고 답을 싸기만 한다. 에이전트 계정·오퍼레이터
//!   토큰은 읽기도 403 이다. MCP 도구로는 내놓지 않는다.
//! - 쓰기는 감사 로그에 남긴다(`exec.credential.*`). 감사에는 id·종류·줄 이름만 싣는다 — 풀 이름·주소는 싣지 않는다.
//! - 권한이 없으면 `main.rs` 가 이 길을 붙이지 않는다 — 그때는 404 다(나머지 서버는 그대로 돈다).
use super::exec_combo::ComboError;
use super::exec_combo_routes::{ExecComboState, audit, body_json, fail, json_ok};
use super::exec_credential::{self as xc, CredentialInput};
use crate::auth::RequireAccount;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::sync::Arc;

type St = State<Arc<ExecComboState>>;

pub async fn list_credentials(State(st): St, RequireAccount(me, auth): RequireAccount) -> Response {
    match xc::list_credentials(&st.write, &me, &auth).await {
        Ok(v) => json_ok(StatusCode::OK, json!({ "credentials": v })),
        Err(e) => fail(e),
    }
}

pub async fn create_credential(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    parts: Parts,
    raw: Bytes,
) -> Response {
    // 사람인지를 본문보다 먼저 본다 — 못 쓰는 계정에게 본문 오류를 알려 주지 않는다.
    if !super::exec_combo::is_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let input = match body_json(&raw).and_then(|b| CredentialInput::parse(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 만들기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::create_credential(&st.write, &me, &auth, &input).await {
            Ok(id) => {
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.credential.created",
                    &id,
                    json!({ "name": input.name(), "kind": input.kind() }),
                )
                .await;
                json_ok(StatusCode::CREATED, json!({ "id": id }))
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// 풀 줄 이름 바꾸기 — 감사에는 id·종류만 싣는다(옛·새 줄 이름도, 풀 이름도 싣지 않는다).
pub async fn rename_credential(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !super::exec_combo::is_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let name = match body_json(&raw).and_then(|b| xc::parse_rename(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::rename_credential(&st.write, &me, &auth, &id, &name).await {
            Ok(()) => {
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.credential.renamed",
                    &id,
                    json!({ "kind": "pool" }),
                )
                .await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn delete_credential(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    parts: Parts,
) -> Response {
    let agents = if crate::lists::is_zod_uuid(&id) {
        super::exec_credential_push::agents_of(&st.write, std::slice::from_ref(&id)).await
    } else {
        vec![]
    };
    // 지우기와 보내기는 한 일이다 — 요청이 끊겨도, 지워졌으면 그 줄을 쓰던 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::delete_credential(&st.write, &me, &auth, &id).await {
            Ok(()) => {
                super::agent_disable::spawn_push_lines(&st.write, agents, None);
                audit(&st, &parts, &me, "exec.credential.deleted", &id, json!({})).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn list_allowed(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    match xc::list_allowed(&st.write, &me, &auth, &agent_id).await {
        Ok((configured, v)) => json_ok(
            StatusCode::OK,
            json!({ "configured": configured, "credentials": v, "lineHarness": xc::line_harness_on(), "lineModels": true }),
        ),
        Err(e) => fail(e),
    }
}

async fn allow_done(
    st: &ExecComboState,
    parts: &Parts,
    me: &crate::auth::Account,
    action: &str,
    agent_id: &str,
    credential_id: &str,
    res: Result<(), ComboError>,
) -> Response {
    match res {
        Ok(()) => {
            audit(
                st,
                parts,
                me,
                action,
                agent_id,
                json!({ "credentialId": credential_id }),
            )
            .await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => fail(e),
    }
}

pub async fn allow_add(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((agent_id, credential_id)): Path<(String, String)>,
    parts: Parts,
) -> Response {
    // 넣기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let res = xc::allow_add_harness(&st.write, &me, &auth, &agent_id, &credential_id).await;
        if res.is_ok() {
            super::exec_credential_push::line_changed(&st.write, &agent_id, &credential_id);
        }
        // H1(D3) — 줄의 하네스가 집합에 새로 들었으면 247 트리거가 집합에 넣고 비밀 부여를 정지했다. 하네스 집합 쓰기(X5b)와 같은 감사.
        if let Ok(xc::Added {
            new_harness: Some(h),
            ..
        }) = &res
        {
            let detail = json!({ "credentialId": credential_id, "added": [h] });
            audit(&st, &parts, &me, "agent.harnesses.auto", &agent_id, detail).await;
            let detail = json!({ "reason": super::agent_harness::SUSPEND_REASON,
            "fields": ["harnesses"], "added": [h], "credentialId": credential_id });
            audit(
                &st,
                &parts,
                &me,
                "secret.grant.suspended",
                &agent_id,
                detail,
            )
            .await;
        }
        match res {
            Ok(added) => {
                let session = super::decide_routes::human_session(&me, &auth);
                super::grant_pause::notify_line(&me, session, added.stopped);
                let detail =
                    json!({ "credentialId": credential_id, "keyGranted": added.key_granted });
                let action = "exec.credential.allow_added";
                audit(&st, &parts, &me, action, &agent_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn allow_remove(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((agent_id, credential_id)): Path<(String, String)>,
    parts: Parts,
) -> Response {
    // 빼기부터 답까지 한 일이다 — 요청이 끊겨도, 빠졌으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        // 「키 넣기」 줄이 어느 목록에도 안 남으면 그 키(비밀)까지 같은 tx 로 지워진다 — 감사에 그 사실만 남긴다(비밀 id·이름 없음).
        match xc::allow_remove_full(&st.write, &me, &auth, &agent_id, &credential_id).await {
            Ok(done) => {
                super::exec_credential_push::line_changed(&st.write, &agent_id, &credential_id);
                let detail = json!({ "credentialId": credential_id,
                "keyDeleted": done.key_deleted, "grantRevoked": done.grant_revoked });
                let action = "exec.credential.allow_removed";
                audit(&st, &parts, &me, action, &agent_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn set_default(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((agent_id, credential_id)): Path<(String, String)>,
    parts: Parts,
) -> Response {
    // 정하기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        let res = xc::set_default(&st.write, &me, &auth, &agent_id, &credential_id).await;
        let action = "exec.credential.default_set";
        allow_done(&st, &parts, &me, action, &agent_id, &credential_id, res).await
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// 연결 줄의 모델 정하기 — 에이전트 주인만([`super::line_model::set`]).
pub async fn set_model(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((agent_id, credential_id)): Path<(String, String)>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    use super::line_model as lm;
    let (model, effort) = match body_json(&raw).and_then(|b| lm::parse(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 정하기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let pick = (model.as_deref(), effort.as_deref());
        match lm::set(&st.write, &me, &auth, &agent_id, &credential_id, pick).await {
            Ok(Ok(())) => {
                super::exec_credential_push::line_changed(&st.write, &agent_id, &credential_id);
                let detail =
                    json!({ "credentialId": credential_id, "model": model, "effort": effort });
                let action = "exec.credential.model_set";
                audit(&st, &parts, &me, action, &agent_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Ok(Err((code, msg))) => crate::directory::json_err(StatusCode::BAD_REQUEST, code, &msg),
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

fn preference_off() -> Response {
    crate::directory::json_err(
        StatusCode::CONFLICT,
        "preference_off",
        "connection preference is not on",
    )
}

/// 에이전트의 선호 연결 종류 읽기([`super::run_pick`]) — 문은 단계 읽기와 같다. `allowed` 는 허용 목록에 있는 그 종류의 줄 수다:
/// 0 이면 그 종류를 골라도 쓸 줄이 없다.
pub async fn get_preference(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    match preference(&st, &me, &auth, &agent_id).await {
        Ok(Some(v)) => json_ok(StatusCode::OK, v),
        Ok(None) => preference_off(),
        Err(e) => fail(e),
    }
}

/// 꺼져 있으면 `None`.
async fn preference(
    st: &ExecComboState,
    me: &crate::auth::Account,
    auth: &crate::auth::Auth,
    agent_id: &str,
) -> Result<Option<serde_json::Value>, ComboError> {
    use super::run_pick::{self as rp, Kind};
    let viewer = super::exec_combo::human(me, auth)?;
    super::exec_combo::uuid(agent_id, "agentId")?;
    let mine: bool = sqlx::query_scalar(rp::OWNER_SQL)
        .bind(agent_id)
        .bind(viewer)
        .fetch_one(&st.write)
        .await?;
    if !mine && !super::exec_combo::can_manage(me, auth) {
        return Err(ComboError::Forbidden);
    }
    if !rp::on(agent_id) {
        return Ok(None);
    }
    let mut c = st.write.acquire().await?;
    let kind = rp::load_kind(&mut c, agent_id).await?;
    let lines: Vec<String> = sqlx::query_scalar(
        "select c.kind from agent_exec_credential x join exec_credential c on c.id = x.credential_id \
          where x.agent_id = $1::uuid",
    )
    .bind(agent_id)
    .fetch_all(&mut *c)
    .await?;
    let count = |k: Kind| {
        lines
            .iter()
            .filter(|l| Kind::of_line(Some(l)) == Some(k))
            .count()
    };
    Ok(Some(json!({
        "kind": kind.map(Kind::tag),
        "allowed": { "subscription": count(Kind::Subscription), "api_key": count(Kind::ApiKey) },
    })))
}

/// 에이전트의 선호 연결 종류 정하기 `{ "kind": "subscription"|"api_key"|null }` — 그 에이전트의 주인만(관리자도 못 함).
pub async fn set_preference(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    use super::run_pick as rp;
    // 정하기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        let done = async {
            let owner = super::exec_combo::human(&me, &auth)?;
            super::exec_combo::uuid(&agent_id, "agentId")?;
            if !rp::on(&agent_id) {
                return Ok(None);
            }
            let kind = body_json(&raw).and_then(|b| parse_preference(&b))?;
            if !rp::set_kind(&st.write, owner, &agent_id, kind).await? {
                return Err(ComboError::Forbidden);
            }
            Ok(Some(kind))
        }
        .await;
        match done {
            Ok(Some(kind)) => {
                let detail = json!({ "kind": kind.map(rp::Kind::tag) });
                let action = "exec.credential.preference_set";
                audit(&st, &parts, &me, action, &agent_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Ok(None) => preference_off(),
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// 본문은 `kind` 한 칸이다. `null` 은 「정하지 않음」이고, 칸이 없으면 받지 않는다.
fn parse_preference(v: &serde_json::Value) -> Result<Option<super::run_pick::Kind>, ComboError> {
    use serde_json::Value;
    let o = v.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.len() != 1 {
        return Err(ComboError::Invalid("body"));
    }
    match o.get("kind") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => super::run_pick::Kind::from_tag(s)
            .map(Some)
            .ok_or(ComboError::Invalid("kind")),
        _ => Err(ComboError::Invalid("kind")),
    }
}

fn device_off() -> Response {
    crate::directory::json_err(
        StatusCode::CONFLICT,
        "device_pick_off",
        "picking a device is not on",
    )
}

/// 정해 둔 기기와 고를 수 있는 기기([`super::device_pick`]) — 그 에이전트의 주인만. 기기 이름이 실리므로 관리자도 못 본다.
pub async fn get_device(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    axum::extract::RawQuery(q): axum::extract::RawQuery,
) -> Response {
    use super::device_pick as dp;
    let read = async {
        let viewer = super::exec_combo::human(&me, &auth)?;
        super::exec_combo::uuid(&agent_id, "agentId")?;
        // `?threadRootId=` — 있으면 그 스레드의 기기도 싣는다.
        let thread = q
            .as_deref()
            .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("threadRootId=")));
        if let Some(t) = thread {
            super::exec_combo::uuid(t, "threadRootId")?;
        }
        if super::owner_memory::owner(&st.write, &agent_id)
            .await
            .as_deref()
            != Some(viewer)
        {
            return Err(ComboError::Forbidden);
        }
        if dp::mode(&agent_id).is_none() {
            return Ok(None);
        }
        let mut c = st.write.acquire().await?;
        let prefs = dp::prefs(&mut c, &agent_id, thread).await?;
        let pref = |p: &Option<dp::Pref>| {
            p.as_ref()
                .map(|p| json!({ "deviceId": p.device, "only": p.only }))
        };
        let devices: Vec<serde_json::Value> = dp::mine(&mut c, &agent_id)
            .await?
            .iter()
            .map(dp::Mine::view)
            .collect();
        Ok(Some(json!({
            "agentDevice": pref(&prefs.agent),
            "threadDevice": pref(&prefs.thread),
            "devices": devices,
        })))
    };
    match read.await {
        Ok(Some(v)) => json_ok(StatusCode::OK, v),
        Ok(None) => device_off(),
        Err(e) => fail(e),
    }
}

/// 기기 정하기 `{ "deviceId": uuid|null, "only": bool, "threadRootId"?: uuid }` — 그 에이전트의 주인만(관리자도 못 함).
/// `threadRootId` 가 없으면 에이전트의 기본 기기, `deviceId` 가 `null` 이면 거두기다. 없는 기기·남의 기기·돌 수 없는 기기는 한 답이다.
pub async fn set_device(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    use super::device_pick as dp;
    // 정하기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        let done = async {
            let owner = super::exec_combo::human(&me, &auth)?;
            super::exec_combo::uuid(&agent_id, "agentId")?;
            if super::owner_memory::owner(&st.write, &agent_id)
                .await
                .as_deref()
                != Some(owner)
            {
                return Err(ComboError::Forbidden);
            }
            if dp::mode(&agent_id).is_none() {
                return Ok(None);
            }
            let (pick, thread) = body_json(&raw).and_then(|b| parse_device(&b))?;
            if let Some(t) = &thread
                && !thread_seen(&st.write, owner, t).await?
            {
                return Err(ComboError::Invalid("threadRootId"));
            }
            if let Some(p) = &pick {
                let mut c = st.write.acquire().await?;
                let all = dp::devices(&mut c, &agent_id).await?;
                if !all.iter().any(|d| d.id == p.device) {
                    return Err(ComboError::Invalid("deviceId"));
                }
            }
            if !dp::set_pref(
                &st.write,
                owner,
                &agent_id,
                thread.as_deref(),
                pick.as_ref(),
            )
            .await?
            {
                return Err(ComboError::Forbidden);
            }
            Ok(Some((pick, thread)))
        }
        .await;
        match done {
            Ok(Some((pick, thread))) => {
                let detail = json!({
                    "deviceId": pick.as_ref().map(|p| &p.device),
                    "only": pick.as_ref().is_some_and(|p| p.only),
                    "threadRootId": thread,
                });
                audit(&st, &parts, &me, "device.preference_set", &agent_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Ok(None) => device_off(),
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

fn line_answer(r: sqlx::Result<super::device_line::Did>) -> Response {
    use super::device_line::Did;
    let no = |code, msg| crate::directory::json_err(StatusCode::CONFLICT, code, msg);
    match r {
        Ok(Did::Done) => StatusCode::NO_CONTENT.into_response(),
        Ok(Did::NoLine) => fail(ComboError::NotFound),
        Ok(Did::Forbidden) => fail(ComboError::Forbidden),
        Ok(Did::PickOff) => device_off(),
        Ok(Did::Unavailable) => fail(ComboError::Invalid("deviceId")),
        Ok(Did::Started) => no("already_started", "this work has already started"),
        Ok(Did::Over) => no("wait_over", "this wait is already over"),
        Ok(Did::DeviceOff) => no("device_off", "this device is off"),
        Ok(Did::Fixed) => no(
            "device_fixed",
            "this agent or thread is fixed to one device",
        ),
        Err(e) => fail(ComboError::Db(e)),
    }
}

/// 대기 줄 하나가 기다리는 기기 — 그 줄을 세운 에이전트의 주인만. 기기 이름이 실린다.
pub async fn get_device_line(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(line): Path<String>,
) -> Response {
    if let Err(e) = super::exec_combo::uuid(&line, "messageId") {
        return fail(e);
    }
    if !super::decide_routes::human_session(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    match super::device_line::read(&st.write, &me.id, &line).await {
        Ok(Ok(v)) => json_ok(StatusCode::OK, v),
        Ok(Err(no)) => line_answer(Ok(no)),
        Err(e) => fail(ComboError::Db(e)),
    }
}

/// 기다리는 일 하나를 고른 기기에서 지금 시작한다 `{ "deviceId": uuid }` — 그 에이전트의 주인만. 설정은 그대로다.
pub async fn start_device_line(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(line): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    let device = body_json(&raw).and_then(|b| parse_start(&b));
    on_line(st, me, auth, line, parts, Some(device)).await
}

/// 기다리는 일 하나를 그만둔다 — 그 에이전트의 주인만.
pub async fn stop_device_line(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(line): Path<String>,
    parts: Parts,
) -> Response {
    on_line(st, me, auth, line, parts, None).await
}

async fn on_line(
    st: Arc<ExecComboState>,
    me: crate::auth::Account,
    auth: crate::auth::Auth,
    line: String,
    parts: Parts,
    device: Option<Result<String, ComboError>>,
) -> Response {
    if let Err(e) = super::exec_combo::uuid(&line, "messageId") {
        return fail(e);
    }
    if !super::decide_routes::human_session(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let device = match device.transpose() {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    // 시작부터 감사까지 한 일이다 — 요청이 끊겨도 끝까지 간다.
    super::agent_disable::detached(async move {
        let did = match &device {
            Some(d) => super::device_line::start(&st.write, &me.id, &line, d).await,
            None => super::device_line::stop(&st.write, &me.id, &line).await,
        };
        if matches!(did, Ok(super::device_line::Did::Done)) {
            let action = if device.is_some() {
                "device.wait_start"
            } else {
                "device.wait_stop"
            };
            audit(
                &st,
                &parts,
                &me,
                action,
                &line,
                json!({ "deviceId": device }),
            )
            .await;
        }
        line_answer(did)
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

fn parse_start(v: &serde_json::Value) -> Result<String, ComboError> {
    let o = v
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or(ComboError::Invalid("body"))?;
    o.get("deviceId")
        .and_then(serde_json::Value::as_str)
        .filter(|s| crate::lists::is_zod_uuid(s))
        .map(str::to_lowercase)
        .ok_or(ComboError::Invalid("deviceId"))
}

/// 이 사람이 볼 수 있는 채널의 스레드 뿌리인가.
async fn thread_seen(pool: &sqlx::PgPool, viewer: &str, root: &str) -> Result<bool, sqlx::Error> {
    let channel: Option<String> = sqlx::query_scalar(
        "select channel_id::text from message \
          where id = $1::uuid and thread_root_id is null and deleted_at is null",
    )
    .bind(root)
    .fetch_optional(pool)
    .await?;
    match channel {
        Some(c) => super::msg_read::channel_visible(pool, viewer, &c).await,
        None => Ok(false),
    }
}

type DeviceBody = (Option<super::device_pick::Pref>, Option<String>);

/// 본문의 `deviceId` 는 꼭 있어야 한다. `only` 는 기기를 줄 때만 받고, 없으면 거짓이다.
fn parse_device(v: &serde_json::Value) -> Result<DeviceBody, ComboError> {
    use serde_json::Value;
    let o = v.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys()
        .any(|k| !["deviceId", "only", "threadRootId"].contains(&k.as_str()))
    {
        return Err(ComboError::Invalid("body"));
    }
    let id = |v: &Value, name: &'static str| {
        v.as_str()
            .filter(|s| crate::lists::is_zod_uuid(s))
            .map(str::to_lowercase)
            .ok_or(ComboError::Invalid(name))
    };
    let only = match o.get("only") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ComboError::Invalid("only")),
    };
    let thread = o
        .get("threadRootId")
        .map(|t| id(t, "threadRootId"))
        .transpose()?;
    let pick = match (o.get("deviceId"), only) {
        (Some(Value::Null), None) => None,
        (Some(Value::Null), Some(_)) => return Err(ComboError::Invalid("only")),
        (Some(d), only) => Some(super::device_pick::Pref {
            device: id(d, "deviceId")?,
            only: only.unwrap_or(false),
        }),
        (None, _) => return Err(ComboError::Invalid("deviceId")),
    };
    Ok((pick, thread))
}

/// 허용 목록 순서 바꾸기 — 감사에는 줄 수만 싣는다.
pub async fn set_order(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !super::exec_combo::is_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let ids = match body_json(&raw).and_then(|b| xc::parse_order(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::set_order(&st.write, &me, &auth, &agent_id, &ids).await {
            Ok(()) => {
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.credential.order_set",
                    &agent_id,
                    json!({ "count": ids.len() }),
                )
                .await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// X7 — 단계 편집이 열려 있나: 단계 고르기가 `on` 일 때만. 꺼짐·shadow 에서는 단계가 고르기에 쓰이지 않으므로
/// 쓰기를 받지 않는다(지금 그대로) — 화면은 409 `tier_off` 를 보고 단계 칸을 숨긴다.
fn tier_open() -> bool {
    super::cred_tier::mode() == Some(super::cred_tier::Mode::On)
}

fn tier_off() -> Response {
    crate::directory::json_err(
        StatusCode::CONFLICT,
        "tier_off",
        "credential tier is not on",
    )
}

/// X7 — 한 에이전트 허용 줄의 단계 읽기.
pub async fn list_tiers(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    if !tier_open() {
        return tier_off();
    }
    match xc::list_tiers(&st.write, &me, &auth, &agent_id).await {
        Ok(v) => json_ok(StatusCode::OK, json!({ "tiers": v })),
        Err(e) => fail(e),
    }
}

/// X7 — 단계 통째로 쓰기. 감사에는 줄 id 와 단계만 싣는다(풀 이름 없음).
pub async fn set_tiers(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !super::exec_combo::is_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    if !tier_open() {
        return tier_off();
    }
    let (ids, tiers) = match body_json(&raw).and_then(|b| xc::parse_tiers(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 쓰기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::set_tiers(&st.write, &me, &auth, &agent_id, &ids, &tiers).await {
            Ok(order) => {
                let set: Vec<_> = ids
                    .iter()
                    .zip(&tiers)
                    .map(|(id, t)| json!({ "credentialId": id, "tier": t }))
                    .collect();
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.credential.tiers_set",
                    &agent_id,
                    json!({ "tiers": set, "order": order }),
                )
                .await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// P3(s46) — 단계 그룹 읽기 `{ "groups": [[id, …], …] }`(그룹 순서 = 단계 순서). 문은 X7 단계 읽기와 같다.
pub async fn list_tier_groups(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    if !tier_open() {
        return tier_off();
    }
    match xc::list_tiers(&st.write, &me, &auth, &agent_id).await {
        Ok(v) => json_ok(StatusCode::OK, json!({ "groups": xc::groups_of(&v) })),
        Err(e) => fail(e),
    }
}

/// P3(s46) — 단계 그룹 통째로 쓰기. 빈 그룹은 빠지고 1..n 으로 다시 매긴다(D2). 쓰기·감사는 X7 단계 쓰기와 같다
/// (감사 action 만 `exec.credential.tier_groups_set`).
pub async fn set_tier_groups(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !super::exec_combo::is_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    if !tier_open() {
        return tier_off();
    }
    let (ids, tiers) = match body_json(&raw).and_then(|b| xc::parse_groups(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 쓰기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match xc::set_tiers(&st.write, &me, &auth, &agent_id, &ids, &tiers).await {
            Ok(order) => {
                let set: Vec<_> = ids
                    .iter()
                    .zip(&tiers)
                    .map(|(id, t)| json!({ "credentialId": id, "tier": t }))
                    .collect();
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.credential.tier_groups_set",
                    &agent_id,
                    json!({ "tiers": set, "order": order }),
                )
                .await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// AG1 — 줄 상태 읽기. 판정은 [`super::exec_line_status`] 가 한다. 기기 판정이 켜져 있을 때만(`On`) 기기를 본다 —
/// 값 꺼내기 사슬이 실제로 막는 것과 같은 조건이다(shadow 는 막지 않는다).
pub async fn line_status(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    let gate = super::secret_device::mode() == super::secret_device::Mode::On;
    match super::exec_line_status::read(&st.write, &me, &auth, &agent_id, gate).await {
        Ok(v) => json_ok(StatusCode::OK, v),
        Err(e) => fail(e),
    }
}

/// `rename` = 쓰기 풀에 [`xc::EXEC_CREDENTIAL_RENAME_PRIVILEGES`] 가 있나. 없으면 이름 바꾸기 길만 붙이지 않는다(405).
/// `lines` = [`super::exec_line_status::LINE_STATUS_PRIVILEGES`] 가 있나. 없으면 줄 상태 길만 붙이지 않는다(404).
/// `side` = [`super::account_side::PRIVILEGES`] 가 있나. 없으면 회사/개인 표시를 바꾸는 길만 붙이지 않는다(404).
pub fn routes(
    st: ExecComboState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
    rename: bool,
    lines: bool,
    side: bool,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let mut t = Table::<Arc<ExecComboState>>::new()
        .get("/exec/credentials", list_credentials)
        .post("/exec/credentials", create_credential)
        .delete("/exec/credentials/{id}", delete_credential);
    if rename {
        t = t.patch("/exec/credentials/{id}", rename_credential);
    }
    if side {
        t = t.put(
            "/exec/credentials/{id}/account-side",
            super::account_side::set_route,
        );
    }
    if lines {
        t = t.get("/exec/agents/{agentId}/lines", line_status);
    }
    let t = t
        .get("/exec/agents/{agentId}/credentials", list_allowed)
        .put("/exec/agents/{agentId}/credentials/order", set_order)
        .get("/exec/agents/{agentId}/credentials/tiers", list_tiers)
        .put("/exec/agents/{agentId}/credentials/tiers", set_tiers)
        .get("/exec/agents/{agentId}/credential-tiers", list_tier_groups)
        .put("/exec/agents/{agentId}/credential-tiers", set_tier_groups)
        .get(
            "/exec/agents/{agentId}/credential-preference",
            get_preference,
        )
        .put(
            "/exec/agents/{agentId}/credential-preference",
            set_preference,
        )
        .get("/exec/agents/{agentId}/device", get_device)
        .put("/exec/agents/{agentId}/device", set_device)
        .get("/device-lines/{messageId}", get_device_line)
        .post("/device-lines/{messageId}/start", start_device_line)
        .post("/device-lines/{messageId}/stop", stop_device_line)
        .put(
            "/exec/agents/{agentId}/credentials/{credentialId}",
            allow_add,
        )
        .delete(
            "/exec/agents/{agentId}/credentials/{credentialId}",
            allow_remove,
        )
        .put(
            "/exec/agents/{agentId}/credentials/{credentialId}/default",
            set_default,
        )
        .put(
            "/exec/agents/{agentId}/credentials/{credentialId}/model",
            set_model,
        )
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
