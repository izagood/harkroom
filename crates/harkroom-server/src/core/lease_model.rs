//! H3(H0 D5) — 임대에 실을 모델. 설계 최종 시안 harkroom://message/34c873f7-2385-40ce-9ba3-a65ed17247e2.
//!
//! 에이전트 하나가 하네스 여럿을 쓰면 모델 이름이 하네스마다 다르다. 그래서 서버가 **그 턴이 돌 하네스**에 맞는 모델을
//! 정해 임대 답(`lease.model`·`lease.effort`)에 싣는다. 러너가 이 값으로 명령을 짓는 것은 H6 몫이다 — 이 판은 싣기까지만.
//!
//! 차례(축마다 따로, 먼저 값이 있는 것):
//! - model: 키 줄 모델(`exec_key_link.model`) → 그 하네스의 스레드 고정(`thread_agent_model`, 하네스가 같을 때만) →
//!   그 하네스의 에이전트 기본(`agent_harness.model`, migration 248) → 기본 하네스면 `agent_config.model` → 없음(하네스 기본).
//! - effort: 스레드 고정 → `agent_harness.effort` → 기본 하네스면 `agent_config.effort` → 없음.
//!
//! 하네스는 임대에 적힌 것(X5b `lease.harness`), 비면 `agent_config.harness`(기본 하네스)다.
//!
//! H8b(security n2 #3038) — 기본 하네스의 모델은 에이전트 설정(`agent_config`)만 정한다(H8 PUT 은 기본 하네스를 409 로 막는다).
//! 기본 하네스를 codex 로 바꾸면 전에 넣은 codex 행 모델이 남는데, 그것이 설정 칸을 말없이 이기지 않게 기본 하네스 턴에서는
//! `agent_harness` 행을 보지 않는다.
//! 읽기가 실패하면 칸을 싣지 않는다 — 답 모양은 지금 그대로고 러너는 지금처럼 고른다(발급은 막지 않는다).

/// 모델 차례를 한 번에 읽는다. 열: (하네스, 키 모델, 고정 모델, 고정 effort, 하네스 기본 model, effort, 에이전트 기본 model, effort).
/// 고정·에이전트 기본은 하네스가 같은 줄만 나온다(다른 하네스의 이름은 이 하네스가 모른다 — 079 결정 9).
pub const LEASE_MODEL_SQL: &str = "with l as ( \
       select s.agent_id, s.thread_root_id, s.credential_id, \
              coalesce(s.harness, c.harness) as h, c.harness as primary_h, c.model as cm, c.effort as ce \
         from secret_turn_lease s join agent_config c on c.account_id = s.agent_id \
        where s.id = $1::uuid) \
     select l.h, \
       (select k.model from exec_credential ec join exec_key_link k on k.id = ec.key_link_id \
         where ec.id = l.credential_id) as key_model, \
       t.model as pin_model, t.effort as pin_effort, \
       case when l.h is distinct from l.primary_h then ah.model end as h_model, \
       case when l.h is distinct from l.primary_h then ah.effort end as h_effort, \
       case when l.h = l.primary_h then l.cm end as a_model, \
       case when l.h = l.primary_h then l.ce end as a_effort \
     from l \
     left join thread_agent_model t on t.thread_root_id = l.thread_root_id and t.agent_id = l.agent_id and t.harness = l.h \
     left join agent_harness ah on ah.agent_id = l.agent_id and ah.harness = l.h";

type Row = (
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

fn first(xs: [Option<String>; 4]) -> Option<String> {
    xs.into_iter().flatten().find(|s| !s.is_empty())
}

/// 차례 판정(순수).
pub fn choose(r: Row) -> Option<LeaseModel> {
    let (h, key, pin_m, pin_e, h_m, h_e, a_m, a_e) = r;
    let model = first([key, pin_m, h_m, a_m]);
    let effort = first([pin_e, h_e, a_e, None]);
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
    fn key_model_wins_then_pin_then_harness_then_agent() {
        let all = (
            s("codex"),
            s("k"),
            s("p"),
            s("pe"),
            s("h"),
            s("he"),
            s("a"),
            s("ae"),
        );
        assert_eq!(choose(all.clone()).unwrap().model, s("k"));
        assert_eq!(
            choose((
                all.0.clone(),
                None,
                s("p"),
                None,
                s("h"),
                None,
                s("a"),
                None
            ))
            .unwrap()
            .model,
            s("p")
        );
        assert_eq!(
            choose((all.0.clone(), None, None, None, s("h"), None, s("a"), None))
                .unwrap()
                .model,
            s("h")
        );
        assert_eq!(
            choose((all.0.clone(), None, None, None, None, None, s("a"), None))
                .unwrap()
                .model,
            s("a")
        );
    }

    #[test]
    fn effort_has_no_key_axis() {
        let r = choose((s("codex"), s("k"), None, None, None, s("he"), None, s("ae"))).unwrap();
        assert_eq!(r.effort, s("he"));
    }

    #[test]
    fn nothing_means_no_field() {
        assert_eq!(
            choose((s("codex"), None, None, None, None, None, None, None)),
            None
        );
        assert_eq!(
            choose((s("codex"), s(""), None, None, None, None, None, None)),
            None
        );
    }

    #[test]
    fn sql_matches_pin_and_default_only_on_same_harness() {
        assert!(LEASE_MODEL_SQL.contains("t.harness = l.h"));
        assert!(LEASE_MODEL_SQL.contains("ah.harness = l.h"));
        assert!(LEASE_MODEL_SQL.contains("when l.h = l.primary_h then l.cm"));
        assert!(LEASE_MODEL_SQL.contains("coalesce(s.harness, c.harness)"));
        // n2 — 기본 하네스 턴은 agent_harness 행 모델·effort 를 보지 않는다.
        assert!(
            LEASE_MODEL_SQL.contains(
                "case when l.h is distinct from l.primary_h then ah.model end as h_model"
            )
        );
        assert!(
            LEASE_MODEL_SQL.contains(
                "case when l.h is distinct from l.primary_h then ah.effort end as h_effort"
            )
        );
    }
}
