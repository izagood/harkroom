//! 사용 중지와 다시 켜기의 뒷일 — `PATCH /accounts/agents/{id}` 의 `disabled` 가 커밋된 **뒤에** 부른다.
//! 쉬게 하기(`operator_stop`)와 같은 신호 길을 쓰고, 지우기(`agent_delete`)처럼 기다리지 않고 거둔다.
//!
//! 끌 때([`disabled`]):
//! 1. 도는 세션마다 멈춤 신호를 보내고, 그 에이전트가 도는 기기 전부(배정 기기 ∪ 허용 줄이 있는 기기)에 `unassign{drain:false}` 를
//!    보낸다. 꺼진 계정의 요청은 거절되므로(`auth.rs`) 돌던 턴을 마저 끝낼 수 없다 — 그래서 `drain` 이 아니다.
//!    붙어 있지 않은 기기는 다음 hello 때 같은 프레임을 받는다(`operator_assign::resync`).
//! 2. 살아 있는 턴 임대를 끝낸다 — 턴이 쥔 열쇠(비밀·머지)가 만료까지 남지 않게.
//! 3. 일이 걸린 스레드마다 사람의 [중단] 과 같은 정리([`super::turn_settle`])를 한다: 넘겨받은 일은 `canceled` 로 닫혀 넘긴 쪽이
//!    알고, 이 에이전트가 넘긴 일과 예약도 닫힌다.
//! 4. 아직 안 읽은 부름을 닫는다.
//!
//! 켤 때([`enabled`]): 꺼져 있던 사이 쌓인 부름을 닫고, 쉬게 해 둔 에이전트가 아니면 정의를 다시 민다. 그래서 다시 켠 에이전트는
//! **새 부름부터** 받는다. 쉬게 하기 표지(`stop_requested_at`)는 어느 쪽도 건드리지 않는다 — 쉬던 에이전트는 켜도 쉰다.
//!
//! 어느 것도 던지지 않는다: 켜고 끄는 일은 이미 커밋됐다. 못 한 것은 종류만 로그에 남긴다.
use super::operator_assign::{DEFINITION_SQL, mark_pool};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 이 에이전트의 일이 걸린 스레드 — 살아 있는 턴 · 넘겨받은 일 · 넘긴 일 · 예약.
pub const THREADS_SQL: &str = "select distinct x.root::text from ( \
       select l.thread_root_id as root from secret_turn_lease l where l.agent_id = $1::uuid and l.ended_at is null \
       union all \
       select d.thread_root_id from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
        where i.delegate_account_id = $1::uuid and i.outcome is null \
       union all \
       select d.thread_root_id from team_delegation d where d.lead_account_id = $1::uuid and d.notified_at is null \
       union all \
       select coalesce(m.thread_root_id, m.id) from agent_wake w join message m on m.id = w.message_id \
        where w.account_id = $1::uuid and w.fired_at is null and w.canceled_at is null \
     ) x where x.root is not null";

pub const END_LEASES_SQL: &str =
    "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid and ended_at is null";

/// 안 읽은 부름 닫기 — 깨움 행과 inbox 줄 둘 다(어느 쪽이 정본이든 같은 결과).
pub const CLOSE_WAKES_SQL: &str = "update wake set state = 'done', closed_at = now() \
      where account_id = $1::uuid and state in ('pending', 'delivered')";
pub const CLOSE_INBOX_SQL: &str =
    "update inbox set read_at = now() where account_id = $1::uuid and read_at is null";

fn log(what: &str, e: &sqlx::Error) {
    eprintln!(
        "core: agent disable {what} failed: {}",
        crate::db_trace::kind(e)
    );
}

pub fn unassign_frame(agent: &str) -> Value {
    json!({ "type": "unassign", "agentId": agent, "drain": false })
}

/// 거둘 기기 — 배정 기기와 허용 줄이 있는 기기 전부(유효한지는 보지 않는다. 거두기는 넓어도 해가 없다).
async fn devices(pool: &PgPool, agent: &str) -> Vec<String> {
    let mut out = super::gate_shadow::devices_for(pool, agent)
        .await
        .unwrap_or_else(|e| {
            log("device read", &e);
            vec![]
        });
    match super::gate_shadow::allowed_devices(agent).await {
        Ok(more) => {
            for d in more {
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
        Err(e) => log("allowed-device read", &e),
    }
    out
}

async fn close_calls(write: &PgPool, agent: &str) {
    for sql in [CLOSE_WAKES_SQL, CLOSE_INBOX_SQL] {
        if let Err(e) = sqlx::query(sql).bind(agent).execute(write).await {
            log("call close", &e);
        }
    }
}

/// 끈 뒤. `by` 는 끈 사람의 handle(멈춤 신호에 실린다).
pub async fn disabled(write: &PgPool, agent: &str, by: &str) {
    if let Some(relay) = super::relay::process_relay() {
        for s in relay.list_sessions(Some(&[agent.to_owned()])) {
            if let Some(sid) = s.get("sessionId").and_then(Value::as_str) {
                relay.cancel_session(sid, by);
            }
        }
    }
    if let Some(hub) = super::operator_hub::process_hub() {
        for op in devices(write, agent).await {
            hub.send(&op, &unassign_frame(agent));
        }
    }
    let threads: Vec<String> = sqlx::query_scalar(THREADS_SQL)
        .bind(agent)
        .fetch_all(write)
        .await
        .unwrap_or_else(|e| {
            log("thread read", &e);
            vec![]
        });
    if let Err(e) = sqlx::query(END_LEASES_SQL).bind(agent).execute(write).await {
        log("lease end", &e);
    }
    for t in &threads {
        super::turn_settle::settle_canceled_turn(write, t, agent, "").await;
    }
    close_calls(write, agent).await;
}

/// 켠 뒤.
pub async fn enabled(write: &PgPool, agent: &str) {
    close_calls(write, agent).await;
    let Some(hub) = super::operator_hub::process_hub() else {
        return;
    };
    // 못 읽으면 밀지 않는다 — 다음 hello 가 다시 판정한다.
    match super::operator_assign::held_back(write, agent).await {
        Ok(false) => {}
        Ok(true) => return,
        Err(e) => return log("state read", &e),
    }
    let def: Option<String> = match sqlx::query_scalar(DEFINITION_SQL)
        .bind(agent)
        .fetch_optional(write)
        .await
    {
        Ok(d) => d,
        Err(e) => return log("definition read", &e),
    };
    let Some(def) = def.and_then(|d| serde_json::from_str::<Value>(&d).ok()) else {
        return;
    };
    match super::gate_shadow::devices_for(write, agent).await {
        // 맨 앞이 배정 기기다 — 나머지는 허용으로만 받은 기기라 풀 표지를 단다(`operator_stop::stop_undo` 와 같다).
        Ok(devices) => {
            for (i, op) in devices.iter().enumerate() {
                hub.send(
                    op,
                    &json!({ "type": "assign", "agentId": agent, "definition": mark_pool(def.clone(), i > 0) }),
                );
            }
        }
        Err(e) => log("device read", &e),
    }
}
