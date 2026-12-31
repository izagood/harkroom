//! 에이전트 설정 화면의 상태 글 — 지금 무엇을 하는 중이고, 고칠 것이 무엇인가.
//!
//! - `GET /accounts/agent-states[?connections=1]` → `{ agents: [State] }`. 보이는 범위는 `GET /accounts/agents` 와 같다
//!   (관리자는 전부, 그 밖은 자기가 소유한 에이전트).
//! - `GET /accounts/agents/{id}/activity` → `State` + `working`(지금 하는 일) + `recentThreads`(최근 일한 스레드).
//!   소유자나 관리자만 — 아니면 없는 에이전트와 똑같이 404.
//!
//! `State` = `{ agentId, state, reason, since, liveTurns, attention }`:
//! - `state`: `working` · `ready` · `stopping`(쉬라는 말을 받고 마치는 중) · `stop_pending`(아직 못 받음) ·
//!   `restarting`(하던 일을 마치면 다시 시작) · `resting` · `offline` · `unknown`.
//! - `reason`: `offline`·`unknown`·`resting` 의 까닭 코드. 문구는 화면이 정한다.
//! - `attention`: 고칠 것 `[{ code, … }]`.
//!
//! 규율:
//! - **스레드의 제목·채널은 보는 사람이 그 채널을 볼 수 있을 때만 싣는다.** 에이전트의 소유자라도 자기가 없는 비공개 채널·DM 의
//!   것은 받지 않는다. 지금 하는 일은 `thread: null` 로 수와 시작 시각만 남고, 최근 스레드는 줄째 빠진다.
//! - 판정에 쓰지 않는다. 배달·권한은 이 값을 보지 않는다.
//! - 하네스·세션 id·러너 id·계정 순번은 내보내지 않는다.
//! - 읽기만 한다. AI 연결 판정은 권한이 모자라면 빼고 `connectionsChecked: false` 로 말한다.
use super::channels::frag;
use super::operator::OperatorCore;
use super::operator_hub::AgentOnDevice;
use super::relay_live::RELAY_HUB_TTL_SEC;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// 서버가 갓 떴을 때 기기가 다시 붙기를 기다리는 동안. 그 사이의 「안 붙음」은 꺼짐이 아니라 모름이다.
const SETTLE: Duration = Duration::from_secs(60);
const RECENT_THREADS: i64 = 5;
/// 최근 스레드를 찾으려고 훑는 그 에이전트의 글 수.
const RECENT_SCAN: i64 = 300;
const WORKING_MAX: i64 = 10;

/// 에이전트마다의 재료. `$1` = 소유자로 거르기(null 이면 전부), `$2` = 한 에이전트만(null 이면 전부), `$3` = 허브 TTL 초.
const ROWS_SQL: &str = concat!(
    "select a.id::text, a.disabled_at is not null, ",
    crate::iso!("c.stop_requested_at"),
    ", c.stop_acked_at is not null, asg.operator_id::text, \
       (select count(*) from agent_session_live l join relay_hub h on h.hub_epoch = l.hub_epoch \
         where l.agent_account_id = a.id and h.seen_at > now() - make_interval(secs => $3)), \
       exists (select 1 from agent_presence p where p.account_id = a.id and p.expires_at > now()), \
       (select count(*) from pat t where t.account_id = a.id and t.revoked_at is null) \
     from account a left join agent_config c on c.account_id = a.id \
       left join agent_assignment asg on asg.agent_id = a.id \
     where a.kind = 'agent' and a.deleted_at is null \
       and ($1::uuid is null or c.owner_account_id = $1::uuid) \
       and ($2::uuid is null or a.id = $2::uuid) \
     order by a.handle"
);

type Row = (
    String,
    bool,
    Option<String>,
    bool,
    Option<String>,
    i64,
    bool,
    i64,
);

/// 한 에이전트의 판정 재료(순수 함수의 입력).
#[derive(Debug, Clone, Default)]
struct Facts {
    disabled: bool,
    stop_requested_at: Option<String>,
    stop_acked: bool,
    live_turns: i64,
    /// 기기 없이 토큰으로 붙은 러너까지 포함한 생존 신호.
    present: bool,
    devices: Vec<AgentOnDevice>,
    refused: bool,
    /// 서버가 갓 떠서 기기 목록을 아직 믿을 수 없다.
    settling: bool,
}

/// (상태, 까닭, 그 상태가 시작된 시각).
type Verdict = (&'static str, Option<&'static str>, Option<String>);

/// 판정(순수). 모르는 것을 아는 척하지 않는다 — 확인하지 못했으면 `unknown` 과 까닭이다.
fn judge(f: &Facts) -> Verdict {
    let any_online = f.devices.iter().any(|d| d.online);
    let all_reported = f.devices.iter().all(|d| d.online && d.reported);
    let runners: usize = f.devices.iter().map(|d| d.runners).sum();
    let busy = f.live_turns > 0;
    if f.stop_requested_at.is_some() || f.disabled {
        let since = f.stop_requested_at.clone();
        let rest_reason = f.disabled.then_some("disabled");
        // 모든 기기가 붙어서 러너가 없다고 알렸을 때만 「쉬는 중」이라고 말한다.
        if all_reported && runners == 0 && !busy && !f.present {
            return ("resting", rest_reason, since);
        }
        if f.disabled && f.stop_requested_at.is_none() {
            return if busy {
                ("stopping", rest_reason, None)
            } else {
                ("resting", rest_reason, None)
            };
        }
        if busy || (runners > 0 && f.stop_acked) {
            return ("stopping", None, since);
        }
        if f.settling {
            return ("unknown", Some("server_restarted"), since);
        }
        if !f.stop_acked {
            let reason = (!any_online).then_some("device_offline");
            return ("stop_pending", reason, since);
        }
        if any_online && runners == 0 && f.present && f.devices.iter().all(|d| d.online) {
            // 러너는 물러났고 마지막 생존 신호가 아직 만료되지 않았다.
            return ("stopping", None, since);
        }
        return ("unknown", Some("device_offline"), since);
    }
    if let Some(at) = f
        .devices
        .iter()
        .find_map(|d| d.restart_requested_at.clone())
    {
        return ("restarting", None, Some(at));
    }
    if busy {
        return ("working", None, None);
    }
    if f.refused {
        return ("offline", Some("refused"), None);
    }
    if any_online {
        if f.devices.iter().any(|d| d.online && d.reported) || f.present {
            return ("ready", None, None);
        }
        return ("unknown", Some("device_starting"), None);
    }
    if f.present {
        return ("ready", None, None);
    }
    if f.devices.is_empty() {
        return ("offline", Some("no_device"), None);
    }
    if f.settling {
        return ("unknown", Some("server_restarted"), None);
    }
    ("offline", Some("device_offline"), None)
}

/// 고칠 것(순수). 순서가 화면의 순서다 — 일을 못 하게 막는 것이 먼저다.
fn attention(
    state: &Verdict,
    refusal: Option<&Value>,
    connections_ok: Option<bool>,
    old_tokens: i64,
) -> Vec<Value> {
    let mut out = Vec::new();
    if state.0 == "offline" {
        match state.1 {
            Some("refused") => out.push(json!({
                "code": "refused", "detail": refusal.map_or(Value::Null, |r| r["reason"].clone()),
            })),
            Some(code) => out.push(json!({ "code": code })),
            None => {}
        }
    }
    if connections_ok == Some(false) && state.0 != "resting" {
        out.push(json!({ "code": "no_connection" }));
    }
    if old_tokens > 0 {
        out.push(json!({ "code": "old_tokens", "count": old_tokens }));
    }
    out
}

/// 쓸 수 있는 AI 연결이 하나라도 있나. 연결을 고른 적 없는 에이전트는 기기의 로그인을 쓰는데 서버는 그 상태를 모른다 → `None`.
/// 읽지 못해도 `None`(「없다」와 가른다).
async fn connections_ok(core: &OperatorCore, agent: &str) -> Option<bool> {
    use super::{exec_line_status as ls, secret_device as sd};
    let gate = sd::mode() == sd::Mode::On;
    match ls::material(&core.write, agent, agent, true).await {
        Ok(Some(m)) if m.configured && !m.devices.is_empty() => Some(m.lines.iter().any(|l| {
            m.devices
                .iter()
                .any(|d| ls::usable_on(&m, l, d, gate).is_ok())
        })),
        Ok(_) => None,
        Err(e) => {
            eprintln!(
                "agent states: connection check failed ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            None
        }
    }
}

async fn connections_readable(core: &OperatorCore) -> bool {
    matches!(
        crate::write::missing_in(
            &core.write,
            super::exec_line_status::LINE_STATUS_PRIVILEGES,
            &[]
        )
        .await,
        Ok(m) if m.is_empty()
    )
}

/// 그 범위의 에이전트 상태들. `connections` 면 AI 연결도 본다(에이전트마다 한 번 읽으니 화면을 열 때만 청한다).
async fn collect(
    core: &OperatorCore,
    owner: Option<&str>,
    only: Option<&str>,
    connections: bool,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(ROWS_SQL)
        .bind(owner)
        .bind(only)
        .bind(RELAY_HUB_TTL_SEC as f64)
        .fetch_all(&core.pool)
        .await?;
    let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let mut extra: HashMap<String, Vec<String>> = HashMap::new();
    let lines = super::run_device::devices_now(&ids).await?;
    let by_lines = lines.is_some();
    let more = match lines {
        Some(rows) => rows,
        None => super::gate_shadow::extra_devices_many(&ids).await?,
    };
    for (agent, op) in more {
        extra.entry(agent).or_default().push(op);
    }
    let settling = core.hub.uptime() < SETTLE;
    let mut out = Vec::with_capacity(rows.len());
    for (id, disabled, stop_requested_at, stop_acked, assigned, live_turns, present, tokens) in rows
    {
        let refusal = core.hub.refusal_of(assigned.as_deref(), &id);
        // 줄에서 셈한 목록은 배정 기기까지 다 든 답이다.
        let devices = assigned
            .filter(|_| !by_lines)
            .into_iter()
            .chain(extra.remove(&id).unwrap_or_default())
            .map(|op| core.hub.agent_on(&op, &id))
            .collect();
        let verdict = judge(&Facts {
            disabled,
            stop_requested_at,
            stop_acked,
            live_turns,
            present,
            devices,
            refused: refusal.is_some(),
            settling,
        });
        let conn = if connections {
            connections_ok(core, &id).await
        } else {
            None
        };
        let fix = attention(&verdict, refusal.as_ref(), conn, tokens);
        out.push(json!({
            "agentId": id, "state": verdict.0, "reason": verdict.1, "since": verdict.2,
            "liveTurns": live_turns, "attention": fix,
        }));
    }
    Ok(out)
}

/// `GET /accounts/agent-states`.
pub async fn states(
    State(core): State<Arc<OperatorCore>>,
    RequireAccount(me, _): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    let owner = (!me.is_admin).then_some(me.id.as_str());
    let want = url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .any(|(k, v)| k == "connections" && v == "1");
    let checked = want && connections_readable(&core).await;
    match collect(&core, owner, None, checked).await {
        Ok(agents) => {
            json_ok(json!({ "agents": agents, "connectionsChecked": checked }).to_string())
        }
        Err(e) => internal(e),
    }
}

/// 스레드 한 줄의 칸 — `v` 가 거짓이면 null. 별칭 `c`(channel)·`r`(뿌리 글)·`tt`(thread_title)·`root` 를 기대한다.
/// 뿌리 글이 지워졌으면 제목과 발췌는 null 이다.
const THREAD_JSON: &str = "json_build_object('channelId', c.id, 'channelName', c.name, 'channelKind', c.kind, \
     'rootId', r.id, 'title', case when r.deleted_at is null then coalesce(tt.manual_title, tt.agent_title) else null end, \
     'excerpt', case when r.deleted_at is null then left(r.body, 120) else null end)";

/// 채널이 보는 사람(`$2`)에게 보이나 — 다른 읽기 길과 같은 술어.
fn visible() -> String {
    frag("channel_visible_c_p1uuid").replace("$1::uuid", "$2::uuid")
}

/// 지금 하는 일. 안 보이는 채널의 것은 `thread: null`.
fn working_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select coalesce(json_agg(json_build_object('startedAt', x.at, 'thread', x.thread) order by x.started_at nulls last), '[]')::text \
             from (select l.started_at, {at} as at, case when {vis} then {thread} else null end as thread \
               from agent_session_live l join relay_hub h on h.hub_epoch = l.hub_epoch \
               join channel c on c.id = l.channel_id \
               left join message r on r.id = l.thread_root_id and r.channel_id = l.channel_id \
               left join thread_title tt on tt.thread_root_id = r.id \
              where l.agent_account_id = $1::uuid and h.seen_at > now() - make_interval(secs => $3) \
              order by l.started_at nulls last limit {WORKING_MAX}) x",
            at = crate::iso!("l.started_at"),
            vis = visible(),
            thread = THREAD_JSON,
        )
    })
}

/// 최근 일한 스레드 — 그 에이전트가 마지막으로 글을 남긴 순서. 안 보이는 채널의 것은 줄째 빠진다.
fn recent_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "with mine as (select coalesce(m.thread_root_id, m.id) as root, m.created_at from message m \
               where m.author_id = $1::uuid and m.deleted_at is null order by m.created_at desc limit {RECENT_SCAN}), \
             g as (select root, max(created_at) as at from mine group by root) \
             select coalesce(json_agg(json_build_object('lastAt', x.iso, 'thread', x.thread) order by x.at desc), '[]')::text \
             from (select g.at, {at} as iso, {thread} as thread \
               from g join message r on r.id = g.root join channel c on c.id = r.channel_id \
               left join thread_title tt on tt.thread_root_id = r.id \
              where r.deleted_at is null and {vis} order by g.at desc limit {RECENT_THREADS}) x",
            at = crate::iso!("g.at"),
            thread = THREAD_JSON,
            vis = visible(),
        )
    })
}

/// `GET /accounts/agents/{id}/activity`.
pub async fn activity(
    State(core): State<Arc<OperatorCore>>,
    RequireAccount(me, _): RequireAccount,
    Path(id): Path<String>,
) -> Response {
    let not_found = || json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    if !is_zod_uuid(&id) {
        return not_found();
    }
    let owner = (!me.is_admin).then_some(me.id.as_str());
    let checked = connections_readable(&core).await;
    let run = async {
        let Some(mut state) = collect(&core, owner, Some(&id), checked).await?.pop() else {
            return Ok::<_, sqlx::Error>(None);
        };
        let working: String = sqlx::query_scalar(working_sql())
            .bind(&id)
            .bind(&me.id)
            .bind(RELAY_HUB_TTL_SEC as f64)
            .fetch_one(&core.pool)
            .await?;
        let recent: String = sqlx::query_scalar(recent_sql())
            .bind(&id)
            .bind(&me.id)
            .fetch_one(&core.pool)
            .await?;
        let parse = |t: &str| serde_json::from_str::<Value>(t).unwrap_or_else(|_| json!([]));
        state["working"] = parse(&working);
        state["recentThreads"] = parse(&recent);
        state["connectionsChecked"] = json!(checked);
        Ok(Some(state))
    };
    match run.await {
        Ok(Some(v)) => json_ok(v.to_string()),
        Ok(None) => not_found(),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(runners: usize) -> AgentOnDevice {
        AgentOnDevice {
            online: true,
            reported: true,
            runners,
            restart_requested_at: None,
        }
    }
    fn code(f: Facts) -> (&'static str, Option<&'static str>) {
        let v = judge(&f);
        (v.0, v.1)
    }
    fn stop(acked: bool, devices: Vec<AgentOnDevice>) -> Facts {
        Facts {
            stop_requested_at: Some("t".into()),
            stop_acked: acked,
            devices,
            ..Facts::default()
        }
    }

    #[test]
    fn plain_states() {
        let f = |live_turns, devices| Facts {
            live_turns,
            devices,
            ..Facts::default()
        };
        assert_eq!(code(f(0, vec![on(1)])), ("ready", None));
        assert_eq!(code(f(2, vec![on(1)])), ("working", None));
        assert_eq!(code(f(0, vec![])), ("offline", Some("no_device")));
        assert_eq!(
            code(f(0, vec![AgentOnDevice::default()])),
            ("offline", Some("device_offline"))
        );
        assert_eq!(
            code(Facts {
                settling: true,
                devices: vec![AgentOnDevice::default()],
                ..Facts::default()
            }),
            ("unknown", Some("server_restarted"))
        );
        assert_eq!(
            code(Facts {
                refused: true,
                devices: vec![on(0)],
                ..Facts::default()
            }),
            ("offline", Some("refused"))
        );
    }

    #[test]
    fn resting_only_when_every_device_says_so() {
        assert_eq!(code(stop(true, vec![on(0)])), ("resting", None));
        // 멈출 러너가 없었으면 받았다는 표시도 오지 않는다 — 그래도 쉬는 중이다.
        assert_eq!(code(stop(false, vec![on(0)])), ("resting", None));
        assert_eq!(code(stop(true, vec![on(1)])), ("stopping", None));
        assert_eq!(code(stop(false, vec![on(1)])), ("stop_pending", None));
        let off = AgentOnDevice::default;
        assert_eq!(
            code(stop(false, vec![off()])),
            ("stop_pending", Some("device_offline"))
        );
        assert_eq!(
            code(stop(true, vec![on(0), off()])),
            ("unknown", Some("device_offline"))
        );
        let mut busy = stop(false, vec![on(1)]);
        busy.live_turns = 1;
        assert_eq!(code(busy), ("stopping", None));
    }

    #[test]
    fn restart_wait_is_shown_over_working() {
        let mut d = on(1);
        d.restart_requested_at = Some("at".into());
        let v = judge(&Facts {
            live_turns: 1,
            devices: vec![d],
            ..Facts::default()
        });
        assert_eq!(v, ("restarting", None, Some("at".into())));
    }

    #[test]
    fn attention_puts_blocking_items_first() {
        let v = attention(
            &("offline", Some("device_offline"), None),
            None,
            Some(false),
            5,
        );
        let codes: Vec<&str> = v.iter().filter_map(|x| x["code"].as_str()).collect();
        assert_eq!(codes, ["device_offline", "no_connection", "old_tokens"]);
        assert!(attention(&("ready", None, None), None, None, 0).is_empty());
    }

    #[test]
    fn thread_fields_are_behind_visibility() {
        assert!(working_sql().contains("else null end as thread"));
        assert!(recent_sql().contains("r.deleted_at is null and"));
        for s in [working_sql(), recent_sql()] {
            assert!(s.contains(&visible()));
        }
    }
}
