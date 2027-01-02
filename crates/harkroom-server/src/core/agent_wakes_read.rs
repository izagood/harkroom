//! S5.4 — `GET /agent-wakes`(TS `agentRelayRoutes.ts`). 아직 오지 않은 깨움 목록 `{ wakes: [...] }`.
//!
//! - admin 은 전체, `?scope=visible`(admin 아님)은 채널 가시성(TS 골든 `channelVisibleSql`)으로, 그 외는 소유한 에이전트 것만.
//!   소유한 에이전트가 없으면 질의 없이 빈 목록.
//! - wake 메시지가 지워졌으면 `reason` 만 null(줄은 남긴다).
//! - **읽기만 한다.** 새 GRANT 없음 — 필요한 SELECT 는 [`AGENT_WAKES_READ_PRIVILEGES`], 없으면 `main.rs` 가 TS 에 남긴다.
use super::channels::{frag, rows_sql};
use super::relay_routes::{owned_agent_ids, wants_visible};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_ok};
use axum::extract::{RawQuery, State};
use axum::response::Response;
use serde_json::Value;
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};

/// 읽기 풀에 있어야 하는 권한(가시성 술어가 읽는 표 포함).
pub const AGENT_WAKES_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_wake", "SELECT"),
    ("message", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("agent_config", "SELECT"),
    ("thread_title", "SELECT"),
];

/// `{visible}` 자리에 보는 사람의 채널 가시성 술어를 끼운다. 소유자·관리자 범위는 줄을 채널로 거르지 않으므로(자기 에이전트의
/// 예약은 다 보인다) 스레드 제목은 여기서 따로 가린다 — 볼 수 없는 채널이면 null.
/// 스레드의 첫 글이 지워졌어도 null 이다(줄은 남긴다).
const BASE: &str = "select w.id, w.account_id, w.channel_id, w.message_id, w.wake_at, \
     coalesce(m.thread_root_id, m.id) as thread_root_id, \
     case when m.deleted_at is null then m.body else null end as reason, \
     case when {visible} then (select json_build_object('agent', tt.agent_title, 'manual', tt.manual_title) from thread_title tt \
       join message r on r.id = tt.thread_root_id and r.deleted_at is null \
       where tt.thread_root_id = coalesce(m.thread_root_id, m.id) \
         and (tt.agent_title is not null or tt.manual_title is not null)) end as thread_title \
     from agent_wake w join message m on m.id = w.message_id join channel c on c.id = w.channel_id \
     where w.fired_at is null and w.canceled_at is null";

enum Scope {
    All,
    Owned,
    Visible,
}

fn sql(s: Scope) -> &'static str {
    static ALL: OnceLock<String> = OnceLock::new();
    static OWNED: OnceLock<String> = OnceLock::new();
    static VIS: OnceLock<String> = OnceLock::new();
    let vis = frag("channel_visible_c_p1uuid");
    let build = |extra: String| {
        rows_sql(
            &format!(
                "{}{extra} order by w.wake_at limit 200",
                BASE.replace("{visible}", vis)
            ),
            &["wake_at"],
        )
    };
    match s {
        Scope::All => ALL.get_or_init(|| build(String::new())),
        Scope::Owned => OWNED.get_or_init(|| build(" and w.account_id = any($2::uuid[])".into())),
        Scope::Visible => VIS.get_or_init(|| build(format!(" and {vis}"))),
    }
}

/// 켜질 기기를 기다리는 일([`super::device_wait`]) — 예약 표에 없어 따로 읽는다. 칸과 가림은 [`BASE`] 와 같고, `wake_at` 은 주인에게
/// 다시 물을 때다.
const WAITS: &str = "select w.id, w.agent_id as account_id, w.channel_id, w.line_id as message_id, w.ask_at as wake_at, \
     w.thread_root_id, case when m.deleted_at is null then m.body else null end as reason, \
     case when {visible} then (select json_build_object('agent', tt.agent_title, 'manual', tt.manual_title) from thread_title tt \
       join message r on r.id = tt.thread_root_id and r.deleted_at is null \
       where tt.thread_root_id = w.thread_root_id \
         and (tt.agent_title is not null or tt.manual_title is not null)) end as thread_title \
     from device_wait w join message m on m.id = w.line_id join channel c on c.id = w.channel_id \
     where w.fired_at is null and w.ended_at is null";

/// 기다리는 일의 줄. 기다리기가 꺼져 있거나 읽지 못하면 빈 목록이다 — 예약 목록은 그대로 나간다.
async fn device_waits(pool: &PgPool, me: &str, s: Scope) -> Vec<Value> {
    if !super::device_wait::ready() {
        return vec![];
    }
    let vis = frag("channel_visible_c_p1uuid");
    let base = WAITS.replace("{visible}", vis);
    let extra = match s {
        Scope::All => String::new(),
        Scope::Owned => " and exists (select 1 from agent_config g where g.account_id = w.agent_id and g.owner_account_id = $1::uuid)".into(),
        Scope::Visible => format!(" and {vis}"),
    };
    let text = rows_sql(
        &format!("{base}{extra} order by w.created_at limit 200"),
        &["wake_at"],
    );
    match sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(text))
        .bind(me)
        .fetch_one(pool)
        .await
    {
        Ok(t) => serde_json::from_str(&t).unwrap_or_default(),
        Err(e) => {
            eprintln!(
                "agent wakes: device waits skipped ({})",
                crate::db_trace::kind(&e)
            );
            vec![]
        }
    }
}

/// 행 → TS `AgentWakeView`(키 순서 그대로). serde_json 은 키를 정렬하므로 손으로 잇는다.
fn view(r: &Value) -> String {
    format!(
        "{{\"id\":{},\"agentAccountId\":{},\"channelId\":{},\"threadRootId\":{},\"messageId\":{},\"wakeAt\":{},\"reason\":{},\"threadTitle\":{}}}",
        r["id"],
        r["account_id"],
        r["channel_id"],
        r["thread_root_id"],
        r["message_id"],
        r["wake_at"],
        r["reason"],
        r["thread_title"]
    )
}

pub async fn agent_wakes(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    let visible_only = wants_visible(raw.as_deref()) && !me.is_admin;
    let run = async {
        let text: String = if me.is_admin {
            sqlx::query_scalar(sql(Scope::All))
                .bind(&me.id)
                .fetch_one(&*pool)
                .await?
        } else if visible_only {
            sqlx::query_scalar(sql(Scope::Visible))
                .bind(&me.id)
                .fetch_one(&*pool)
                .await?
        } else {
            let ids = owned_agent_ids(&pool, &me.id).await?;
            if ids.is_empty() {
                return Ok(None);
            }
            sqlx::query_scalar(sql(Scope::Owned))
                .bind(&me.id)
                .bind(ids)
                .fetch_one(&*pool)
                .await?
        };
        Ok::<_, sqlx::Error>(Some(text))
    };
    let text = match run.await {
        Ok(t) => t,
        Err(e) => return internal(e),
    };
    let rows: Vec<Value> = text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut wakes: Vec<String> = rows.iter().map(view).collect();
    let scope = if me.is_admin {
        Scope::All
    } else if visible_only {
        Scope::Visible
    } else {
        Scope::Owned
    };
    for w in device_waits(&pool, &me.id, scope).await {
        let mut one = view(&w);
        one.pop();
        wakes.push(format!("{one},\"deviceWait\":true}}"));
    }
    json_ok(format!("{{\"wakes\":[{}]}}", wakes.join(",")))
}

/// TS `listReportWakes` 의 머리 — 스레드 머리 글의 채널과 그 채널이 내게 보이나($2).
pub(crate) fn report_head_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select m.channel_id::text, {} as visible from message m join channel c on c.id = m.channel_id \
             where m.id = $1::uuid and m.thread_root_id is null and m.deleted_at is null",
            frag("channel_visible_c_p1uuid").replace("$1::uuid", "$2::uuid")
        )
    })
}

/// TS `listReportWakes` 의 목록(최대 50, `wake_at` 순) → `ReportWakeView` 배열 JSON(키 순서 그대로).
fn report_wakes_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select coalesce(json_agg(json_build_object('id', x.id, 'agentAccountId', x.account_id, \
             'wakeAt', to_char(x.wake_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
             'reason', case when x.anchor_visible and not x.deleted then x.body else null end, \
             'anchor', case when x.anchor_visible then json_build_object('channelId', x.anchor_channel, 'threadRootId', x.anchor_root) else null end) \
             order by x.ord), '[]')::text from (select q.*, row_number() over () as ord from (\
             select w.id, w.account_id, w.wake_at, wm.body, wm.deleted_at is not null as deleted, \
             wm.channel_id as anchor_channel, coalesce(wm.thread_root_id, wm.id) as anchor_root, {} as anchor_visible \
             from agent_wake w join message wm on wm.id = w.message_id join channel ac on ac.id = wm.channel_id \
             where w.fired_at is null and w.canceled_at is null \
             and wm.meta->'wake'->'reportTo'->>'threadRootId' = $1::text \
             and wm.meta->'wake'->'reportTo'->>'channelId' = $2::text \
             order by w.wake_at limit 50) q) x",
            frag("channel_visible_ac_p2uuid").replace("$2::uuid", "$3::uuid")
        )
    })
}

pub(crate) fn plain_err(status: axum::http::StatusCode, code: &str) -> Response {
    use axum::response::IntoResponse;
    (
        status,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        format!("{{\"error\":\"{code}\"}}"),
    )
        .into_response()
}

/// `GET /threads/{rootId}/report-wakes` — TS 와 같은 판정: id 꼴이 아니면 404 → 머리 없음 404 → 안 보임 403 → `{wakes}`.
pub async fn report_wakes(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _auth): RequireAccount,
    axum::extract::Path(root): axum::extract::Path<String>,
) -> Response {
    use axum::http::StatusCode;
    // TS `UUID_RE`(대소문자 무관 8-4-4-4-12).
    if !crate::core::msg_read::is_uuid(&root) {
        return plain_err(StatusCode::NOT_FOUND, "not_found");
    }
    let head: Option<(String, bool)> = match sqlx::query_as(report_head_sql())
        .bind(&root)
        .bind(&me.id)
        .fetch_optional(&*pool)
        .await
    {
        Ok(h) => h,
        Err(e) => return internal(e),
    };
    let Some((channel, visible)) = head else {
        return plain_err(StatusCode::NOT_FOUND, "not_found");
    };
    if !visible {
        return plain_err(StatusCode::FORBIDDEN, "forbidden");
    }
    match sqlx::query_scalar::<_, String>(report_wakes_sql())
        .bind(&root)
        .bind(&channel)
        .bind(&me.id)
        .fetch_one(&*pool)
        .await
    {
        Ok(t) => json_ok(format!("{{\"wakes\":{t}}}")),
        Err(e) => internal(e),
    }
}

pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/agent-wakes", agent_wakes)
        .get("/threads/{rootId}/report-wakes", report_wakes)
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
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn view_keys_in_ts_order() {
        let v = view(&json!({
            "id": "i", "account_id": "a", "channel_id": "c", "thread_root_id": "t",
            "message_id": "m", "wake_at": "2026-01-01T00:00:00.000Z", "reason": null,
            "thread_title": { "agent": "t", "manual": null }
        }));
        assert_eq!(
            v,
            r#"{"id":"i","agentAccountId":"a","channelId":"c","threadRootId":"t","messageId":"m","wakeAt":"2026-01-01T00:00:00.000Z","reason":null,"threadTitle":{"agent":"t","manual":null}}"#
        );
    }

    #[test]
    fn report_wakes_sql_binds_viewer_as_last_param() {
        assert!(report_head_sql().contains("cm_vis.account_id = $2::uuid"));
        let q = report_wakes_sql();
        assert!(q.contains("cm_vis.account_id = $3::uuid") && q.contains("limit 50"));
    }
}
