//! H3(H0 D5) — 임대에 실을 모델. 설계 최종 시안 harkroom://message/34c873f7-2385-40ce-9ba3-a65ed17247e2.
//!
//! 에이전트 하나가 하네스 여럿을 쓰면 모델 이름이 하네스마다 다르다. 그래서 서버가 **그 턴이 돌 하네스**에 맞는 모델을
//! 정해 임대 답(`lease.model`·`lease.effort`)에 싣는다. 러너가 이 값으로 명령을 짓는 것은 H6 몫이다 — 이 판은 싣기까지만.
//!
//! 차례(축마다 따로, 먼저 값이 있는 것):
//! - 이 스레드에서 이 연결용으로 고른 것(`thread_agent_model.credential_id` = 임대의 연결) → 연결 줄(`agent_exec_credential`, 335) →
//!   연결을 모르는 스레드 지정(`credential_id` 없음) → 기본 하네스면 `agent_config` → 없음(하네스 기본).
//! - 스레드 지정은 하네스가 같을 때만 본다. 다른 연결용으로 고른 것은 보지 않는다.
//! - 키에 적힌 모델(`exec_key_link.model`)은 읽지 않는다 — 새 줄을 미리 채울 때만 쓴다.
//!
//! 하네스는 임대에 적힌 것(X5b `lease.harness`), 비면 `agent_config.harness`(기본 하네스)다.
//!
//! 하네스별 기본값은 없다 — 그 설정과 칸을 걷었다(소유자 결정, 2026-12-25). 기본 하네스 밖 턴은 그 하네스의 기본 모델·effort 로 돈다.
//! 읽기가 실패하면 칸을 싣지 않는다 — 답 모양은 지금 그대로고 러너는 지금처럼 고른다(발급은 막지 않는다).

/// 모델 차례를 한 번에 읽는다. 열: (하네스, 이 연결용 고정 model·effort, 줄 model·effort, 연결 모르는 고정
/// model·effort, 에이전트 기본 model·effort).
/// 고정·에이전트 기본은 하네스가 같은 줄만 나온다(다른 하네스의 이름은 이 하네스가 모른다 — 079 결정 9).
pub const LEASE_MODEL_SQL: &str = "with l as ( \
       select s.agent_id, s.thread_root_id, s.credential_id, \
              coalesce(s.harness, c.harness) as h, c.harness as primary_h, c.model as cm, c.effort as ce \
         from secret_turn_lease s join agent_config c on c.account_id = s.agent_id \
        where s.id = $1::uuid) \
     select l.h, \
       case when t.credential_id = l.credential_id then t.model end as here_model, \
       case when t.credential_id = l.credential_id then t.effort end as here_effort, \
       x.model as line_model, x.effort as line_effort, \
       case when t.credential_id is null then t.model end as pin_model, \
       case when t.credential_id is null then t.effort end as pin_effort, \
       case when l.h = l.primary_h then l.cm end as a_model, \
       case when l.h = l.primary_h then l.ce end as a_effort \
     from l \
     left join agent_exec_credential x on x.agent_id = l.agent_id and x.credential_id = l.credential_id \
     left join thread_agent_model t on t.thread_root_id = l.thread_root_id and t.agent_id = l.agent_id and t.harness = l.h";

type Row = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 고른 모델·effort(둘 다 없으면 `None` — 칸을 싣지 않는다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseModel {
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

fn first<const N: usize>(xs: [Option<String>; N]) -> Option<String> {
    xs.into_iter().flatten().find(|s| !s.is_empty())
}

/// 차례 판정(순수).
pub fn choose(r: Row) -> Option<LeaseModel> {
    let (h, here_m, here_e, line_m, line_e, pin_m, pin_e, a_m, a_e) = r;
    let model = first([here_m, line_m, pin_m, a_m]);
    let effort = first([here_e, line_e, pin_e, a_e]);
    if model.is_none() && effort.is_none() {
        return None;
    }
    Some(LeaseModel {
        harness: h,
        model,
        effort,
    })
}

/// 임대 하나의 모델. 실패·없음이면 `None`.
pub async fn for_lease(pool: &sqlx::PgPool, lease_id: &str) -> Option<LeaseModel> {
    match sqlx::query_as::<_, Row>(LEASE_MODEL_SQL)
        .bind(lease_id)
        .fetch_optional(pool)
        .await
    {
        Ok(r) => r.and_then(choose),
        Err(e) => {
            eprintln!("[turnLease] lease.model 읽기 실패 lease={lease_id} — 칸을 싣지 않는다: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> Option<String> {
        Some(x.to_owned())
    }

    #[test]
    fn this_connection_then_line_then_thread_then_agent() {
        // 두 축이 같은 차례를 따로 본다.
        for axis in 0..2 {
            let get = |here, line, pin, agent| {
                let v = |x: Option<&str>, n: usize| x.filter(|_| n == axis).map(str::to_owned);
                let r: Row = (
                    s("codex"),
                    v(here, 0),
                    v(here, 1),
                    v(line, 0),
                    v(line, 1),
                    v(pin, 0),
                    v(pin, 1),
                    v(agent, 0),
                    v(agent, 1),
                );
                choose(r).and_then(|m| if axis == 0 { m.model } else { m.effort })
            };
            assert_eq!(get(Some("h"), Some("l"), Some("p"), Some("a")), s("h"));
            assert_eq!(get(None, Some("l"), Some("p"), Some("a")), s("l"));
            assert_eq!(get(None, None, Some("p"), Some("a")), s("p"));
            assert_eq!(get(None, None, None, Some("a")), s("a"));
            assert_eq!(get(None, Some(""), None, None), None, "칸을 싣지 않는다");
        }
    }

    #[test]
    fn sql_matches_pin_and_default_only_on_same_harness() {
        assert!(LEASE_MODEL_SQL.contains("t.harness = l.h"));
        assert!(LEASE_MODEL_SQL.contains("when l.h = l.primary_h then l.cm"));
        assert!(LEASE_MODEL_SQL.contains("coalesce(s.harness, c.harness)"));
        assert!(LEASE_MODEL_SQL.contains("when l.h = l.primary_h then l.ce"));
        assert!(!LEASE_MODEL_SQL.contains("exec_key_link"));
        // 하네스별 기본값은 차례에 없다.
        assert!(!LEASE_MODEL_SQL.contains("agent_harness"));
    }
}
