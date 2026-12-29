//! 도는 기기를 「쓰는 차례」의 줄에서 셈하는 판정. 표와 조건은 [`super::run_device_shadow`] 머리말에 있다 — 견주는 기록과 이 판정은
//! 같은 SQL 조각([`run_device_ctes`])을 쓴다.
//!
//! - 스위치 `HARKROOM_RUN_DEVICE=on`. 기본은 꺼짐이고, 꺼져 있으면 아무도 이 판정을 묻지 않는다.
//! - 켜려면 문지기 켬(`HARKROOM_MULTI_DEVICE=on`)과 비밀 기기 판정 켬(`HARKROOM_SECRET_DEVICE=on`)이 먼저다([`refusal`]).
//! - 기기를 정할 수 없는 줄은 근거가 아니다(모름 = 돌 수 없음). 로그인이 모두 풀린 기기도 돌 기기가 아니다.
//! - 읽지 못하면 오류를 그대로 돌려준다 — 부르는 쪽은 통과로 읽지 않는다.
use sqlx::PgPool;
use std::sync::OnceLock;

/// `ag`·`line`·`basis` 세 CTE — `with` 부터 `basis` 의 닫는 괄호까지. `$which` 는 `account a` 를 좁히는 조건이다.
macro_rules! run_device_ctes {
    ($which:literal) => {
        concat!(
            "with ag as ( \
       select a.id, g.owner_account_id as owner, coalesce(g.credential_scope, 'none') as scope, \
              exists (select 1 from agent_exec_credential_set z where z.agent_id = a.id) as configured \
         from account a left join agent_config g on g.account_id = a.id \
        where a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
          and ",
            $which,
            " \
     ), line as ( \
       select ag.id as agent_id, ag.owner, c.id as cred_id, c.operator_id as cred_device, \
              case when c.kind = 'key' then 'key' \
                   when c.kind = 'pool' and c.pool_harness = 'codex' and c.pool_name = 'default' then 'old' \
                   when c.kind = 'pool' then 'pool' \
                   when c.operator_id is null then 'old' \
                   else 'login' end as how, \
              c.kind = 'pool' as is_pool \
         from ag \
         join agent_exec_credential x on x.agent_id = ag.id and x.added_by = ag.owner \
         join exec_credential c on c.id = x.credential_id \
        where c.kind = 'key' or (c.kind = 'local' and c.operator_id is null) or c.owner_account_id = ag.owner \
       union all \
       select ag.id, ag.owner, null::uuid, null::uuid, 'old', false from ag where not ag.configured \
     ), basis as ( \
       select l.agent_id, l.cred_id, p.operator_id, coalesce(p.usable, 1) > 0 as awake \
         from line l join credential_presence p on p.credential_id = l.cred_id \
         join operator o on o.id = p.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'pool' \
       union all \
       select l.agent_id, l.cred_id, o.id, \
              coalesce((select p.usable from credential_presence p \
                         where p.credential_id = l.cred_id and p.operator_id = o.id), 1) > 0 \
         from line l join operator o on o.id = l.cred_device and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'login' \
       union all \
       select l.agent_id, l.cred_id, o.id, true \
         from line l join agent_exec_credential_device d on d.agent_id = l.agent_id and d.credential_id = l.cred_id \
         join operator o on o.id = d.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
        where l.how = 'key' \
       union all \
       select l.agent_id, l.cred_id, o.id, coalesce(p.usable, 1) > 0 \
         from line l join agent_assignment s on s.agent_id = l.agent_id \
         join operator o on o.id = s.operator_id and o.revoked_at is null and o.owner_account_id = l.owner \
         left join credential_presence p on p.credential_id = l.cred_id and p.operator_id = o.id \
        where l.how = 'old' and (not l.is_pool or p.credential_id is not null) \
          and exists (select 1 from secret_turn_lease t where t.agent_id = l.agent_id and t.operator_id = o.id) \
     )"
        )
    };
}
pub(crate) use run_device_ctes;

/// 에이전트(`$1`)가 기기(`$2`)에서 돌 수 있나.
pub const ADMITS_SQL: &str = concat!(
    run_device_ctes!("a.id = $1::uuid"),
    " select exists (select 1 from basis b where b.operator_id = $2::uuid and b.awake)"
);

/// 에이전트들(`$1`)이 돌 수 있는 (에이전트, 기기).
pub const DEVICES_SQL: &str = concat!(
    run_device_ctes!("a.id = any($1::text[]::uuid[])"),
    " select distinct b.agent_id::text, b.operator_id::text from basis b where b.awake order by 1, 2"
);

static POOL: OnceLock<PgPool> = OnceLock::new();

/// `HARKROOM_RUN_DEVICE` — `on` 만 켬이다.
pub fn switch_from_env() -> bool {
    std::env::var("HARKROOM_RUN_DEVICE").is_ok_and(|v| v.trim() == "on")
}

/// 켤 수 없는 까닭. 없으면 켠다.
pub fn refusal(
    gate_on: bool,
    secret_device: super::secret_device::Mode,
    privileges_ok: bool,
) -> Option<&'static str> {
    if !gate_on {
        Some("the device gate is not on")
    } else if secret_device != super::secret_device::Mode::On {
        Some("the secret device check is not on")
    } else if !privileges_ok {
        Some("missing privileges")
    } else {
        None
    }
}

/// 켠다 — [`refusal`] 이 없을 때만 부른다. 프로세스가 사는 동안 바뀌지 않는다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

pub fn on() -> bool {
    POOL.get().is_some()
}

pub async fn admits(db: &PgPool, agent: &str, device: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(ADMITS_SQL)
        .bind(agent)
        .bind(device)
        .fetch_one(db)
        .await
}

/// 문지기가 묻는 자리 — 꺼져 있으면 `None`(부르는 쪽이 옛 판정을 한다). 켜져 있으면 이 답이 전부다. 배정·허용 표는 보지 않는다.
/// `Err` 는 「읽지 못함」이다. 받아들이면 안 되고 「돌 수 없음」으로 답해도 안 된다([`super::gate_shadow::admits`] 와 같다).
/// 두 id 는 uuid 여야 한다.
pub async fn gate(agent: &str, device: &str) -> Result<Option<bool>, sqlx::Error> {
    match POOL.get() {
        Some(db) => admits(db, agent, device).await.map(Some),
        None => Ok(None),
    }
}

pub async fn devices_for(
    db: &PgPool,
    agents: &[String],
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(DEVICES_SQL).bind(agents).fetch_all(db).await
}

#[cfg(test)]
mod tests {
    use super::super::secret_device::Mode;
    use super::*;

    #[test]
    fn it_turns_on_only_behind_both_checks() {
        assert_eq!(refusal(true, Mode::On, true), None);
        assert!(refusal(false, Mode::On, true).is_some());
        assert!(refusal(true, Mode::Off, true).is_some());
        assert!(refusal(true, Mode::Shadow, true).is_some());
        assert!(refusal(true, Mode::On, false).is_some());
        assert!(!on());
    }

    #[test]
    fn the_shadow_and_the_check_share_one_basis() {
        let basis = |q: &'static str| {
            let from = q.find("), line as (").unwrap();
            let end = "t.operator_id = o.id)";
            &q[from..from + q[from..].find(end).unwrap() + end.len()]
        };
        let shadow = basis(super::super::run_device_shadow::PAIRS_SQL);
        assert_eq!(basis(ADMITS_SQL), shadow);
        assert_eq!(basis(DEVICES_SQL), shadow);
        assert!(!shadow.contains("agent_operator_allow"));
    }
}
