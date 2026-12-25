//! 관계 함수 그림자 — 호출 게이트([`super::invoke_gate::may_invoke`])가 답할 때마다 DB 함수 `agent_use_relation`(마이그레이션 275)은
//! 뭐라고 답하는지 옆에서 물어 견준다. **판정은 그대로다.** 읽기만 하고, 요청 밖(`tokio::spawn`)에서 다른 연결로 돈다.
//!
//! - 견주는 부름: 사람·에이전트가 직접 적은 부름과 팀 부름. 묶음·채널 전체·자동 멘션은 범위와 무관한 규칙이 끼어 뺀다.
//!   회신권(084)은 관계가 아니라 스레드에 붙은 예외라 **그 앞의 답**과 견준다.
//! - 측정 줄([`KIND_RELATION_SHADOW`]): `detail.branch` 는 `same`·`looser`(함수만 허용)·`stricter`(게이트만 허용),
//!   `detail.relation`·`detail.reason`·`detail.stage` 는 함수의 답, `detail.scope` 는 옛 범위, `value` 는 함수가 걸린 마이크로초,
//!   `ref_id` 는 부른 계정이다.
//! - 같은 (에이전트, 부른 계정, 채널)은 [`NOTE_EVERY`] 에 한 번만 묻고, 동시에 [`MAX_INFLIGHT`] 개까지만 돈다(넘치면 버린다).
//! - 켜짐: 기동 때 [`RELATION_PRIVILEGES`] 와 함수 둘이 다 있을 때만([`enable`]). 게이트가 읽은 때와 함수가 읽는 때 사이에
//!   범위가 바뀌면 다르다고 적힐 수 있다.
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub const KIND_RELATION_SHADOW: &str = "relation.shadow";
pub const NOTE_EVERY: Duration = Duration::from_secs(600);
pub const MAX_INFLIGHT: usize = 2;
const NOTED_MAX: usize = 8192;

/// 두 함수가 읽는 표(부른 역할의 권한으로 읽는다).
pub const RELATION_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_use_grant", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_owner_delegate", "SELECT"),
    ("handle_group_member", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("secret_grant", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_mcp_server", "SELECT"),
];

const FUNCTIONS_SQL: &str = "select coalesce(bool_and(case when to_regprocedure(f) is null then false \
        else has_function_privilege(to_regprocedure(f), 'EXECUTE') end), false) \
   from unnest(array['agent_use_relation(uuid,uuid,uuid)', 'agent_use_items(uuid,jsonb)']) f";

/// 함수 둘이 있고 부를 수 있나.
pub async fn has_functions(pool: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar(FUNCTIONS_SQL).fetch_one(pool).await
}

/// 에이전트 `$1` · 시킨 계정 `$2` · 부른 채널 `$3`(없으면 null).
pub const RELATION_SQL: &str = "select relation, stage, items::text, grant_id::text, reason \
   from agent_use_relation($1::uuid, $2::uuid, $3::uuid)";

/// 함수의 답. `items` 는 소유자·대리일 때만 `None` 이다 — 관계는 `relation` 으로만 읽는다.
#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub relation: String,
    pub stage: i16,
    pub items: Option<Value>,
    pub grant_id: Option<String>,
    pub reason: String,
}

impl Relation {
    pub fn allows(&self) -> bool {
        matches!(self.relation.as_str(), "owner" | "delegate" | "allowed")
    }
}

type Row = (String, i16, Option<String>, Option<String>, String);

pub async fn relation(
    conn: &mut PgConnection,
    agent: &str,
    caller: &str,
    channel: Option<&str>,
) -> sqlx::Result<Relation> {
    let (relation, stage, items, grant_id, reason): Row = sqlx::query_as(RELATION_SQL)
        .bind(agent)
        .bind(caller)
        .bind(channel)
        .fetch_one(conn)
        .await?;
    Ok(Relation {
        relation,
        stage,
        items: items.and_then(|t| serde_json::from_str(&t).ok()),
        grant_id,
        reason,
    })
}

static POOL: OnceLock<PgPool> = OnceLock::new();
static INFLIGHT: Semaphore = Semaphore::const_new(MAX_INFLIGHT);

/// 견주기를 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

type Key = (String, String, String);
static NOTED: Mutex<Option<HashMap<Key, Instant>>> = Mutex::new(None);

fn due(key: Key, now: Instant) -> bool {
    let Ok(mut g) = NOTED.lock() else {
        return false;
    };
    let map = g.get_or_insert_with(HashMap::new);
    if map
        .get(&key)
        .is_some_and(|at| now.duration_since(*at) < NOTE_EVERY)
    {
        return false;
    }
    if map.len() >= NOTED_MAX {
        map.clear();
    }
    map.insert(key, now);
    true
}

/// 게이트의 답과 함수의 답(순수).
pub fn branch(gate: bool, function: bool) -> &'static str {
    match (gate, function) {
        (false, true) => "looser",
        (true, false) => "stricter",
        _ => "same",
    }
}

/// 측정 줄 하나(순수).
pub fn event(
    agent: &str,
    caller: &str,
    channel: Option<&str>,
    scope: &str,
    gate: bool,
    r: &Relation,
    micros: i64,
) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_RELATION_SHADOW,
        account_id: Some(agent.to_owned()),
        channel_id: channel.map(str::to_owned),
        thread_root_id: None,
        ref_id: Some(caller.to_owned()),
        value: Some(micros),
        detail: Some(json!({
            "branch": branch(gate, r.allows()),
            "relation": r.relation,
            "reason": r.reason,
            "stage": r.stage,
            "scope": scope,
        })),
    }
}

/// 게이트가 답한 뒤 부른다 — 기다리지 않고, 실패는 로그 한 줄이다. 꺼져 있으면 아무것도 하지 않는다.
pub fn note(agent: &str, caller: &str, channel: &str, scope: &str, gate: bool) {
    let Some(pool) = POOL.get() else { return };
    let uuid = super::wake_deliver::is_uuid_shaped;
    if !uuid(agent) || !uuid(caller) || !(channel.is_empty() || uuid(channel)) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Ok(permit) = INFLIGHT.try_acquire() else {
        return;
    };
    if !due(
        (agent.to_owned(), caller.to_owned(), channel.to_owned()),
        Instant::now(),
    ) {
        return;
    }
    let (agent, caller, scope) = (agent.to_owned(), caller.to_owned(), scope.to_owned());
    let channel = Some(channel.to_owned()).filter(|c| !c.is_empty());
    rt.spawn(async move {
        let _permit = permit;
        let run = async {
            let mut conn = pool.acquire().await?;
            let t = Instant::now();
            let r = relation(&mut conn, &agent, &caller, channel.as_deref()).await?;
            Ok::<_, sqlx::Error>((
                r,
                i64::try_from(t.elapsed().as_micros()).unwrap_or(i64::MAX),
            ))
        };
        match run.await {
            Ok((r, us)) => super::measure::record(event(
                &agent,
                &caller,
                channel.as_deref(),
                &scope,
                gate,
                &r,
                us,
            )),
            Err(e) => eprintln!(
                "core: relation shadow read failed: {}",
                crate::db_trace::kind(&e)
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(relation: &str) -> Relation {
        Relation {
            relation: relation.into(),
            stage: 1,
            items: None,
            grant_id: None,
            reason: "x".into(),
        }
    }

    #[test]
    fn only_three_relations_allow() {
        for r in ["owner", "delegate", "allowed"] {
            assert!(answer(r).allows(), "{r}");
        }
        // 모르는 글자는 허용이 아니다.
        for r in ["none", "", "OWNER", "other"] {
            assert!(!answer(r).allows(), "{r}");
        }
    }

    #[test]
    fn branches_name_the_direction() {
        assert_eq!(branch(true, true), "same");
        assert_eq!(branch(false, false), "same");
        assert_eq!(branch(false, true), "looser");
        assert_eq!(branch(true, false), "stricter");
    }

    #[test]
    fn event_carries_the_answer_and_time() {
        let e = event("a", "b", None, "list", true, &answer("none"), 42);
        assert_eq!(e.kind, "relation.shadow");
        assert_eq!(e.value, Some(42));
        let d = e.detail.unwrap();
        assert_eq!(d["branch"], "stricter");
        assert_eq!(d["scope"], "list");
    }

    #[test]
    fn same_key_is_asked_once_per_window() {
        let k = |s: &str| ("a".to_owned(), s.to_owned(), "c".to_owned());
        let t = Instant::now();
        assert!(due(k("x"), t));
        assert!(!due(k("x"), t + NOTE_EVERY / 2));
        assert!(due(k("y"), t));
        assert!(due(k("x"), t + NOTE_EVERY));
    }

    #[test]
    fn statements_only_read() {
        for sql in [RELATION_SQL, FUNCTIONS_SQL] {
            assert!(sql.starts_with("select "));
        }
        assert!(RELATION_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }
}
