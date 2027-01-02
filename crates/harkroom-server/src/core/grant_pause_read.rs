//! 멈춘 비밀 허락의 지금 상태 — 정지 알림 카드·실패 카드와 그 확인 창이 읽는다. 읽기만 한다.
//!
//! - `GET /secret-grants/mine?ids=<uuid,…>` → `{grants:[…]}`. 부른 사람이 **비밀 주인인** 허락만 준다. 남의 것·없는 것은 말없이 빠진다.
//! - `GET /accounts/agents/{id}/paused-grants` → `{grants:[…], owners:[…], agentOwnerId, given}`. `grants` 는 부른 사람이 비밀 주인인
//!   멈춘 허락이다. `owners` 는 멈춘 허락이 있는 비밀의 주인 id 전부다 — 주인이 아닌 사람에게는 「누가 풀 수 있나」만 보인다(비밀 이름·
//!   고친 사람·바뀐 칸 없음). `given` 은 부른 사람의 비밀 가운데 가장 늦게 준 허락의 시각과 준 사람이다.
//! - 기기에 묶인 허락은 `deviceState` 로 그 기기에서 지금 돌 수 있는지 말한다: `runs`·`signed_out`(다시 로그인하면 된다)·`unassigned`·
//!   `elsewhere`(거두고 다시 준다)·`unknown`(읽지 못함). 기준은 다시 승인과 같다([`super::secret_grant_give::device_states`]).
//! - 둘 다 사람의 로그인 세션만 받는다. 비밀 값은 읽지 않는다.
use crate::auth::{Account, Auth, RequireAccount};
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use sqlx::PgPool;
use std::sync::Arc;

/// 한 번에 묻는 허락 수의 상한.
const IDS_MAX: usize = 500;

#[derive(Clone)]
pub struct PausedState {
    pub read: PgPool,
}

macro_rules! iso {
    ($c:literal) => {
        concat!(
            "to_char(",
            $c,
            " at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
        )
    };
}

/// 허락 한 줄. `changes` 는 멈춘 뒤의 정지 기록이고 새것이 앞이다. `lastChangedAt` 은 그 가운데 마지막 시각 — 다시 승인이 받는 값이다
/// (`secrets_read::GRANTS_SQL` 과 같은 식).
macro_rules! row {
    () => {
        concat!(
            "json_build_object('id', g.id, 'secretId', s.id, 'secretName', s.name, 'agentId', g.agent_id, ",
            "'channelId', g.channel_id, 'operatorId', g.operator_id, 'grantedBy', g.granted_by, 'grantedAt', ",
            iso!("g.granted_at"),
            ", 'suspendedAt', ",
            iso!("g.suspended_at"),
            ", 'suspendReason', g.suspend_reason, 'lastChangedAt', ",
            iso!("ch.last"),
            ", 'changes', coalesce(ch.list, '[]'::json), 'agentOwnerId', c.owner_account_id, ",
            "'assignedOperatorId', asg.operator_id, 'agentDisabled', a.disabled_at is not null, ",
            "'agentDeleted', a.deleted_at is not null, 'secretExpired', coalesce(s.expires_at <= now(), false))"
        )
    };
}

macro_rules! from {
    () => {
        concat!(
            " from secret_grant g join secret s on s.id = g.secret_id join account a on a.id = g.agent_id \
              left join agent_config c on c.account_id = g.agent_id \
              left join agent_assignment asg on asg.agent_id = g.agent_id \
              left join lateral (select max(al.at) as last, json_agg(json_build_object('actorId', al.actor_id, \
                  'actorHandle', al.actor_handle, 'at', ",
            iso!("al.at"),
            ", 'fields', coalesce(al.detail->'fields', '[]'::jsonb)) order by al.at desc) as list from audit_log al \
                where g.suspended_at is not null and al.action = 'secret.grant.suspended' \
                  and al.target = g.agent_id::text and al.at >= g.suspended_at) ch on true "
        )
    };
}

const MINE_SQL: &str = concat!(
    "select json_build_object('grants', coalesce(json_agg(",
    row!(),
    " order by s.name, a.handle, g.id), '[]'::json))::text",
    from!(),
    "where g.id = any($2::uuid[]) and s.owner_account_id = $1::uuid"
);

const AGENT_SQL: &str = concat!(
    "select json_build_object('grants', (select coalesce(json_agg(",
    row!(),
    " order by s.name, g.id), '[]'::json)",
    from!(),
    "where g.agent_id = x.id and g.suspended_at is not null and s.owner_account_id = $1::uuid), \
     'owners', (select coalesce(json_agg(distinct s.owner_account_id), '[]'::json) from secret_grant g \
         join secret s on s.id = g.secret_id where g.agent_id = x.id and g.suspended_at is not null), \
     'agentOwnerId', (select c.owner_account_id from agent_config c where c.account_id = x.id), \
     'given', (select json_build_object('by', g.granted_by, 'at', ",
    iso!("g.granted_at"),
    ") from secret_grant g join secret s on s.id = g.secret_id \
         where g.agent_id = x.id and g.suspended_at is null and s.owner_account_id = $1::uuid \
         order by g.granted_at desc limit 1))::text \
     from account x where x.id = $2::uuid and x.kind = 'agent' and x.deleted_at is null"
);

/// 기기에 묶인 허락마다 `deviceState` 를 채운다.
async fn with_device_states(read: &PgPool, raw: String) -> String {
    use super::secret_grant_give::{Bound, device_states};
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return raw;
    };
    let Some(grants) = v["grants"].as_array_mut() else {
        return raw;
    };
    let (mut rows, mut of) = (Vec::new(), Vec::new());
    for g in grants {
        let text = |k: &str| g[k].as_str().map(str::to_owned);
        if let (Some(agent), Some(device)) = (text("agentId"), text("operatorId")) {
            let assigned = text("assignedOperatorId");
            of.push(Bound {
                agent,
                device,
                assigned,
            });
            rows.push(g);
        }
    }
    if of.is_empty() {
        return raw;
    }
    for (g, s) in rows.into_iter().zip(device_states(read, &of).await) {
        g["deviceState"] = s.code().into();
    }
    v.to_string()
}

#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
fn human(me: &Account, auth: &Auth) -> Result<(), Response> {
    if super::decide_routes::human_session(me, auth) {
        return Ok(());
    }
    Err(json_err(
        StatusCode::FORBIDDEN,
        "session_required",
        "only a signed-in session can read paused grants",
    ))
}

/// `?ids=` — uuid 를 쉼표로. 비었거나 uuid 가 아니거나 너무 많으면 `None`.
fn parse_ids(raw: Option<&str>) -> Option<Vec<String>> {
    let all = url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "ids")?
        .1
        .into_owned();
    let ids: Vec<String> = all.split(',').map(str::to_owned).collect();
    (ids.len() <= IDS_MAX && ids.iter().all(|i| crate::lists::is_zod_uuid(i))).then_some(ids)
}

/// `GET /secret-grants/mine?ids=`.
pub async fn mine(
    State(st): State<Arc<PausedState>>,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Err(r) = human(&me, &auth) {
        return r;
    }
    let Some(ids) = parse_ids(raw.as_deref()) else {
        return json_err(StatusCode::BAD_REQUEST, "invalid_request", "ids: invalid");
    };
    match sqlx::query_scalar::<_, String>(MINE_SQL)
        .bind(&me.id)
        .bind(&ids)
        .fetch_one(&st.read)
        .await
    {
        Ok(v) => json_ok(with_device_states(&st.read, v).await),
        Err(e) => internal(e),
    }
}

/// `GET /accounts/agents/{id}/paused-grants`.
pub async fn of_agent(
    State(st): State<Arc<PausedState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = human(&me, &auth) {
        return r;
    }
    if !crate::lists::is_zod_uuid(&id) {
        return json_err(StatusCode::BAD_REQUEST, "invalid_request", "id: invalid");
    }
    match sqlx::query_scalar::<_, String>(AGENT_SQL)
        .bind(&me.id)
        .bind(&id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(Some(v)) => json_ok(with_device_states(&st.read, v).await),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "not_found", "no such agent"),
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: PausedState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PausedState>>::new()
        .get("/secret-grants/mine", mine)
        .get("/accounts/agents/{id}/paused-grants", of_agent)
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

    const A: &str = "0b9f6c1e-1d2a-4c3b-9e8f-7a6b5c4d3e2f";

    #[test]
    fn ids_are_uuids_and_bounded() {
        assert_eq!(parse_ids(Some(&format!("ids={A},{A}"))).unwrap().len(), 2);
        assert!(parse_ids(None).is_none());
        assert!(parse_ids(Some("ids=")).is_none());
        assert!(parse_ids(Some("ids=x")).is_none());
        let many = vec![A; IDS_MAX + 1].join(",");
        assert!(parse_ids(Some(&format!("ids={many}"))).is_none());
    }

    #[test]
    fn rows_are_scoped_to_the_secret_owner_and_carry_no_values() {
        assert!(MINE_SQL.contains("s.owner_account_id = $1::uuid"));
        assert_eq!(
            AGENT_SQL.matches("s.owner_account_id = $1::uuid").count(),
            2
        );
        for q in [MINE_SQL, AGENT_SQL] {
            assert!(!q.contains("sealed"), "{q}");
        }
    }
}
