//! 기기(오퍼레이터)마다의 러너 버전 — `agent_runner_device`(migration 292).
//!
//! 한 에이전트의 러너는 배정된 기기와 허용된 기기에서 **함께** 돌 수 있다. 화면은 러너 버전을 그 러너를 띄운 오퍼레이터의 버전과
//! 견줘야 하므로, 폴이 온 오퍼레이터를 버전과 같이 적는다. 오퍼레이터는 토큰으로 확인한 값이라 러너가 새 칸을 보낼 필요가 없다
//! — 옛 러너의 폴도 그대로 적힌다.
//!
//! 부가 기록이다: 쓰기·읽기가 실패해도 폴과 목록은 그대로 답하고, 화면은 「버전 모름」으로 남는다.
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 이 파일이 읽고 쓰는 것. 없으면 `main.rs` 가 쓰기를 켜지 않는다.
pub const RUNNER_DEVICE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_runner_device", "SELECT"),
    ("agent_runner_device", "INSERT"),
    ("agent_runner_device", "UPDATE"),
];

/// 버전이 그대로여도 `seen_at` 을 새로 적는 간격. [`CURRENT_SQL`] 의 창(10분)보다 넉넉히 짧아야 도는 러너가 창 밖으로 나가지 않는다.
const REFRESH: Duration = Duration::from_secs(2 * 60);

pub const NOTE_SQL: &str = "insert into agent_runner_device (agent_id, operator_id, version, seen_at) \
     values ($1::uuid, $2::uuid, $3, now()) \
     on conflict (agent_id, operator_id) do update set version = excluded.version, seen_at = excluded.seen_at";

/// 에이전트마다 **지금 도는** 러너의 기기와 버전(최근 것부터). 최근 10분 안에 폴한 기기 전부이고, 하나도 없으면(러너가 꺼짐)
/// 마지막으로 돈 기기 하나다. 폐기된 오퍼레이터는 뺀다.
pub const CURRENT_SQL: &str = "with d as ( \
       select r.agent_id, r.operator_id, r.version, r.seen_at, \
              max(r.seen_at) over (partition by r.agent_id) as last_seen \
         from agent_runner_device r join operator o on o.id = r.operator_id and o.revoked_at is null \
        where r.agent_id = any($1::uuid[])) \
     select agent_id::text, \
            json_agg(json_build_object('operatorId', operator_id, 'version', version) order by seen_at desc, operator_id)::text \
       from d where seen_at > now() - interval '10 minutes' or seen_at = last_seen \
      group by agent_id";

type Noted = Mutex<HashMap<(String, String), (String, Instant)>>;

fn noted() -> &'static Noted {
    static C: OnceLock<Noted> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn fresh(c: &Noted, key: &(String, String), version: &str, now: Instant) -> bool {
    let m = c.lock().unwrap_or_else(|p| p.into_inner());
    m.get(key)
        .is_some_and(|(v, at)| v == version && now.duration_since(*at) < REFRESH)
}

/// 이 기기의 러너가 이 버전으로 폴했다. 실패는 로그 한 줄이고 기억하지 않는다(다음 폴이 다시 적는다).
pub async fn note(write: &PgPool, agent: &str, operator: &str, version: &str) {
    let key = (agent.to_owned(), operator.to_owned());
    if version.is_empty() || fresh(noted(), &key, version, Instant::now()) {
        return;
    }
    match sqlx::query(NOTE_SQL)
        .bind(agent)
        .bind(operator)
        .bind(version)
        .execute(write)
        .await
    {
        Ok(_) => {
            noted()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(key, (version.to_owned(), Instant::now()));
        }
        Err(e) => eprintln!("runner device: note failed — {}", crate::db_trace::kind(&e)),
    }
}

/// 에이전트 → `[{"operatorId","version"}]`(json 글자). 줄이 없는 에이전트는 답에 없다. 권한 판정은 호출자 몫이다.
pub async fn current_for(
    pool: &PgPool,
    agents: &[String],
) -> Result<HashMap<String, String>, sqlx::Error> {
    if agents.is_empty() {
        return Ok(Default::default());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(CURRENT_SQL)
        .bind(agents)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_do_not_share_the_throttle() {
        let c: Noted = Default::default();
        let t = Instant::now();
        let a = ("agent".to_owned(), "op-a".to_owned());
        let b = ("agent".to_owned(), "op-b".to_owned());
        c.lock().unwrap().insert(a.clone(), ("1".into(), t));
        assert!(fresh(&c, &a, "1", t));
        assert!(!fresh(&c, &a, "2", t));
        assert!(!fresh(&c, &b, "1", t));
        assert!(!fresh(&c, &a, "1", t + REFRESH));
    }
}
