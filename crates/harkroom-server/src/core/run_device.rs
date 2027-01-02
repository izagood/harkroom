//! 도는 기기를 「쓰는 차례」의 줄에서 셈하는 판정. 표와 조건은 [`super::run_device_shadow`] 머리말에 있다 — 견주는 기록과 이 판정은
//! 같은 SQL 조각([`run_device_ctes`])을 쓴다.
//!
//! - 스위치 `HARKROOM_RUN_DEVICE=on`. 기본은 꺼짐이고, 꺼져 있으면 아무도 이 판정을 묻지 않는다.
//! - 켜려면 문지기 켬(`HARKROOM_MULTI_DEVICE=on`)·비밀 기기 판정 켬(`HARKROOM_SECRET_DEVICE=on`)·단계 고르기 켬(`HARKROOM_CRED_TIER=on`)이
//!   먼저다([`refusal`]). 단계 고르기가 없으면 뒤 차례 풀만 있는 기기가 앞 차례 풀이 있는 기기보다 먼저 일을 잡는다.
//! - 켜면 인증·중계는 [`gate`], 깨움은 [`PENDING_SQL`]·[`ACK_SQL`], 일 잡기·갱신·양보·반납 알림은 [`lines_text`] 로 바꾼 문장을 쓴다.
//! - 에이전트가 다른 에이전트를 부를 때 「내려가 있어도 깨울 수 있나」도 이 셈의 기기에서 본다(`mcp::delegate_gate::wake_devices`).
//! - 정의를 보낼 기기와 거둘 기기도 이 셈을 따른다([`devices_now`]·[`agents_now`]·[`reach_now`], 쓰는 곳은 `gate_shadow`·`agent_disable`).
//! - 비밀·키를 여는 기기도 이 셈을 따른다(`secret_device`·`exec_line_device`). 기기를 고르지 않은 키 줄은 어디서도 쓰지 않는다.
//! - 기기를 정할 수 없는 줄은 근거가 아니다(모름 = 돌 수 없음). 로그인이 모두 풀린 기기도 돌 기기가 아니다.
//! - 읽지 못하면 오류를 그대로 돌려준다 — 부르는 쪽은 통과로 읽지 않는다.
use sqlx::PgPool;
use std::sync::OnceLock;

/// `ag`·`line`·`basis` 세 CTE — `with` 부터 `basis` 의 닫는 괄호까지. `$which` 는 `account a` 를 좁히는 조건이다.
/// `asleep_too` 면 꺼 둔 에이전트도 센다 — 다시 켜면 돌 기기를 물을 때만 쓴다.
macro_rules! run_device_ctes {
    ($which:literal) => {
        $crate::core::run_device::run_device_ctes!(@ " and a.disabled_at is null", $which)
    };
    (asleep_too $which:literal) => {
        $crate::core::run_device::run_device_ctes!(@ "", $which)
    };
    (@ $awake:literal, $which:literal) => {
        concat!(
            "with ag as ( \
       select a.id, g.owner_account_id as owner, coalesce(g.credential_scope, 'none') as scope, \
              exists (select 1 from agent_exec_credential_set z where z.agent_id = a.id) as configured \
         from account a left join agent_config g on g.account_id = a.id \
        where a.kind = 'agent' and a.deleted_at is null",
            $awake,
            " and ",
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
        where l.how = 'old' \
          and (not l.is_pool \
               or (p.credential_id is not null \
                   and (exists (select 1 from secret_turn_lease t join operator r on r.id = t.operator_id \
                                 where t.agent_id = l.agent_id and coalesce(r.first_operator_id, r.id) = coalesce(o.first_operator_id, o.id)) \
                        or not exists (select 1 from secret_turn_lease n where n.agent_id = l.agent_id)))) \
     )"
        )
    };
}
pub(crate) use run_device_ctes;

/// 식 — `$which` 로 좁힌 에이전트가 기기 `$device` 에서 돌 수 있나. 다른 문장 안에 끼운다.
macro_rules! runs_on_sql {
    ($which:literal, $device:literal) => {
        concat!(
            "exists (",
            $crate::core::run_device::run_device_ctes!($which),
            " select 1 from basis b where b.awake and b.operator_id = ",
            $device,
            ")"
        )
    };
}
pub(crate) use runs_on_sql;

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

/// 에이전트(`$1`)를 기기(`$2`)에 세우는 줄. 로그인이 풀린 줄도 센다(다시 로그인하면 그 기기에서 돈다). 꺼 둔 에이전트의
/// 줄도 센다(다시 켜면 돈다). 배정된 기기면 비어 있다.
pub const HOLDS_SQL: &str = concat!(
    run_device_ctes!(asleep_too "a.id = $1::uuid"),
    " select distinct b.cred_id::text from basis b \
       where b.operator_id = $2::uuid and b.cred_id is not null \
         and not exists (select 1 from agent_assignment s \
                          where s.agent_id = b.agent_id and s.operator_id = b.operator_id) \
       order by 1"
);

/// 에이전트들(`$1`)을 세우는 (에이전트, 기기, 지금 돌 수 있나). 마지막 칸이 거짓이면 그 기기의 로그인이 모두 풀린 것이다 — 다시
/// 로그인하면 돈다. 꺼 둔 에이전트도 센다.
pub const STANDS_SQL: &str = concat!(
    run_device_ctes!(asleep_too "a.id = any($1::text[]::uuid[])"),
    " select b.agent_id::text, b.operator_id::text, bool_or(b.awake) from basis b group by 1, 2 order by 1, 2"
);

/// 기기(`$1`)에서 돌 수 있는 에이전트 — 근거는 늘 기기 주인의 에이전트에만 서므로 그 안에서만 셈한다.
pub const AGENTS_SQL: &str = concat!(
    run_device_ctes!(
        "g.owner_account_id = (select d.owner_account_id from operator d where d.id = $1::uuid)"
    ),
    " select distinct b.agent_id::text from basis b where b.awake and b.operator_id = $1::uuid order by 1"
);

/// 에이전트(`$1`)의 정의를 받은 적이 있을 만한 기기 — 주인의 기기 전부와 배정·허용 줄이 가리키는 기기. 거둘 곳을 찾는 데만 쓴다.
pub const REACH_SQL: &str = "select o.id::text from operator o \
      where o.revoked_at is null \
        and (o.owner_account_id = (select g.owner_account_id from agent_config g where g.account_id = $1::uuid) \
             or exists (select 1 from agent_assignment s where s.agent_id = $1::uuid and s.operator_id = o.id) \
             or exists (select 1 from agent_operator_allow w where w.agent_id = $1::uuid and w.operator_id = o.id)) \
      order by 1";

/// 책임자가 `$2`(여럿) 가운데 하나였을 때 에이전트(`$1`)의 정의를 받았을 만한 기기와, 그것이 지금 책임자의 기기인가 — [`REACH_SQL`] 은 지금 책임자의 기기만 찾는다.
pub const FORMER_SQL: &str = "select o.id::text, \
             exists (select 1 from agent_config g where g.account_id = $1::uuid and g.owner_account_id = o.owner_account_id) \
       from operator o \
      where o.revoked_at is null \
        and (o.owner_account_id = any($2::uuid[]) \
             or exists (select 1 from agent_assignment s where s.agent_id = $1::uuid and s.operator_id = o.id) \
             or exists (select 1 from agent_operator_allow w where w.agent_id = $1::uuid and w.operator_id = o.id)) \
      order by 1";

/// 에이전트들(`$2`) 가운데 기기(`$1`)의 주인이 책임자가 아닌 것. 이 서버에 없는 것과 꺼진 것은 빼고 답한다.
pub const FOREIGN_SQL: &str = "select a.id::text from account a \
       left join agent_config g on g.account_id = a.id \
      where a.id = any($2::uuid[]) and a.kind = 'agent' and a.disabled_at is null \
        and not exists (select 1 from operator o where o.id = $1::uuid and o.owner_account_id = g.owner_account_id) \
      order by 1";

/// 허용 표(`agent_operator_allow al`) 자리에 끼우는 하위 질의 — 칸 이름이 같다(`agent_id`·`operator_id`).
macro_rules! runs {
    ($which:literal) => {
        concat!(
            "(",
            run_device_ctes!($which),
            " select distinct b.agent_id, b.operator_id from basis b where b.awake) al "
        )
    };
}

const ALLOW: &str = "agent_operator_allow al ";
/// 허용 줄에만 붙는 조건 — 배정은 줄에서 셈한 답을 바꾸지 않는다.
const ASSIGNED: &str = " and exists (select 1 from agent_assignment aa \
                      where aa.agent_id = al.agent_id and aa.operator_id = al.operator_id)";

/// 키 줄의 쓸 기기. 안 고른 옛 줄은 null 이고, 고르기는 그것을 「어느 기기나」로 읽는다.
const KEY_IDS: &str = "select exec_key_devices(x.agent_id, c.id) as ids";
/// 줄에서 셈할 때의 [`KEY_IDS`] — 안 고른 줄은 쓸 기기가 없는 것이다.
const KEY_IDS_CHOSEN: &str =
    "select coalesce(exec_key_devices(x.agent_id, c.id), '{}'::uuid[]) as ids";

/// 허용 줄로 자격을 보는 문장을 줄에서 셈한 기기로 바꾼다(순수). 나머지 조건은 그대로다.
pub fn lines_text(base: &str) -> String {
    base.replace(ALLOW, runs!("true"))
        .replace(ASSIGNED, "")
        .replace(KEY_IDS, KEY_IDS_CHOSEN)
}

/// 깨움을 보낼 후보. 칸·거르개·순서는 [`super::wake_deliver::PENDING_SQL`] 과 같다.
pub const PENDING_SQL: &str = concat!(
    "select w.id::text, w.account_id::text, w.message_id::text, w.channel_id::text, \
            w.thread_root_id::text, w.work_id::text, w.reason, al.operator_id::text \
       from wake w join ",
    runs!(
        "a.id in (select p.account_id from wake p where p.state = 'pending' and p.created_at > now() - interval '10 minutes')"
    ),
    "on al.agent_id = w.account_id \
      where w.state = 'pending' and al.operator_id = any($1::uuid[]) \
        and w.channel_id is not null and w.thread_root_id is not null \
        and w.created_at > now() - interval '10 minutes' \
      order by w.created_at, w.id limit 200"
);

/// ack — 그 기기(`$2`)에서 돌 수 있는 에이전트의 깨움만 `delivered` 로.
pub const ACK_SQL: &str = concat!(
    "update wake w set state = 'delivered' from ",
    runs!("a.id = (select p.account_id from wake p where p.id = $1::uuid)"),
    "where w.id = $1::uuid and w.state = 'pending' \
       and al.agent_id = w.account_id and al.operator_id = $2::uuid"
);

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 스위치 글자(순수) — `on` 만 켬이다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::RUN_DEVICE))
}

/// 켤 수 없는 까닭. 없으면 켠다.
pub fn refusal(
    gate_on: bool,
    secret_device: super::secret_device::Mode,
    tier: Option<super::cred_tier::Mode>,
    privileges_ok: bool,
) -> Option<&'static str> {
    if !gate_on {
        Some("the device gate is not on")
    } else if secret_device != super::secret_device::Mode::On {
        Some("the secret device check is not on")
    } else if tier != Some(super::cred_tier::Mode::On) {
        Some("the credential tier pick is not on")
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

/// 에이전트들이 돌 수 있는 (에이전트, 기기). 꺼져 있으면 `None` — 부르는 쪽이 배정·허용 표를 본다.
pub async fn devices_now(agents: &[String]) -> Result<Option<Vec<(String, String)>>, sqlx::Error> {
    match POOL.get() {
        Some(db) => devices_for(db, agents).await.map(Some),
        None => Ok(None),
    }
}

/// [`STANDS_SQL`] 의 답. 꺼져 있으면 `None`.
pub async fn stands_now(
    agents: &[String],
) -> Result<Option<Vec<(String, String, bool)>>, sqlx::Error> {
    match POOL.get() {
        Some(db) => sqlx::query_as(STANDS_SQL)
            .bind(agents)
            .fetch_all(db)
            .await
            .map(Some),
        None => Ok(None),
    }
}

/// [`devices_now`] 를 정의 보내기 차례 안에서 에이전트 하나만 — 읽기에 시한이 있다([`super::agent_disable::read_tx`]).
pub(super) async fn devices_in_turn(
    agent: &str,
) -> Result<Option<Vec<(String, String)>>, sqlx::Error> {
    let Some(db) = POOL.get() else {
        return Ok(None);
    };
    let mut tx = super::agent_disable::read_tx(db).await?;
    let rows = sqlx::query_as(DEVICES_SQL)
        .bind([agent.to_owned()])
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(rows))
}

/// 기기에서 돌 수 있는 에이전트. 꺼져 있으면 `None`. 정의 보내기 차례 안에서 읽는다(시한이 있다).
pub async fn agents_now(device: &str) -> Result<Option<Vec<String>>, sqlx::Error> {
    let Some(db) = POOL.get() else {
        return Ok(None);
    };
    let mut tx = super::agent_disable::read_tx(db).await?;
    let runs = sqlx::query_scalar(AGENTS_SQL)
        .bind(device)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(runs))
}

/// 이 가운데 기기의 주인이 책임자가 아닌 에이전트([`FOREIGN_SQL`]). 꺼져 있으면 빈 목록. 읽기에 시한이 있다.
pub(super) async fn foreign_among(
    device: &str,
    agents: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    let Some(db) = POOL.get().filter(|_| !agents.is_empty()) else {
        return Ok(vec![]);
    };
    let mut tx = super::agent_disable::read_tx(db).await?;
    let out = sqlx::query_scalar(FOREIGN_SQL)
        .bind(device)
        .bind(agents)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// 거둘 후보([`REACH_SQL`]). 꺼져 있으면 `None`.
pub async fn reach_now(agent: &str) -> Result<Option<Vec<String>>, sqlx::Error> {
    match POOL.get() {
        Some(db) => sqlx::query_scalar(REACH_SQL)
            .bind(agent)
            .fetch_all(db)
            .await
            .map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::super::cred_tier::{Mode as Tier, TIER_SQL_KEY_RUN, TIER_SQL_MULTI};
    use super::super::secret_device::Mode;
    use super::super::wake_deliver;
    use super::super::work_claim as wc;
    use super::*;

    #[test]
    fn it_turns_on_only_behind_the_other_switches() {
        let tier = Some(Tier::On);
        assert_eq!(refusal(true, Mode::On, tier, true), None);
        assert!(refusal(false, Mode::On, tier, true).is_some());
        assert!(refusal(true, Mode::Off, tier, true).is_some());
        assert!(refusal(true, Mode::Shadow, tier, true).is_some());
        assert!(refusal(true, Mode::On, None, true).is_some());
        assert!(refusal(true, Mode::On, Some(Tier::Shadow), true).is_some());
        assert!(refusal(true, Mode::On, tier, false).is_some());
        assert!(!on());
    }

    #[test]
    fn only_the_word_on_turns_it_on() {
        assert!(parse_switch(Some(" ON ")));
        for raw in [None, Some(""), Some("shadow"), Some("1"), Some("true")] {
            assert!(!parse_switch(raw), "{raw:?}");
        }
    }

    #[test]
    fn rewritten_statements_never_read_the_device_tables() {
        let (pull, pull_claim) = wc::pull_sqls_now();
        for base in [
            wc::CANDIDATE_SQL,
            wc::CLAIM_SQL,
            wc::RENEW_SQL,
            wc::OTHER_DEVICES_SQL,
            wc::NUDGE_TARGETS_SQL,
            pull,
            pull_claim,
            TIER_SQL_MULTI,
            TIER_SQL_KEY_RUN,
        ] {
            assert_eq!(base.matches(ALLOW).count(), 1, "{base}");
            assert_eq!(base.matches(ASSIGNED).count(), 1, "{base}");
            let t = lines_text(base);
            assert!(!t.contains("agent_operator_allow"), "{t}");
            // 남은 배정 읽기는 옛 줄 조건뿐이다.
            assert_eq!(t.matches("agent_assignment").count(), 1, "{t}");
            // 그 둘 말고는 한 글자도 다르지 않다.
            let back = t
                .replace(runs!("true"), ALLOW)
                .replace(KEY_IDS_CHOSEN, KEY_IDS);
            assert_eq!(back, base.replace(ASSIGNED, ""));
        }
    }

    #[test]
    fn wakes_keep_the_delivery_filters() {
        for f in [
            "w.state = 'pending'",
            "w.channel_id is not null and w.thread_root_id is not null",
            "w.created_at > now() - interval '10 minutes'",
            "order by w.created_at, w.id limit 200",
            "w.thread_root_id::text, w.work_id::text, w.reason",
        ] {
            assert!(wake_deliver::PENDING_SQL.contains(f), "{f}");
            assert!(PENDING_SQL.contains(f), "{f}");
        }
        assert!(ACK_SQL.contains("w.id = $1::uuid and w.state = 'pending'"));
        for sql in [PENDING_SQL, ACK_SQL] {
            assert!(!sql.contains("agent_operator_allow"), "{sql}");
        }
    }

    #[test]
    fn the_shadow_and_the_check_share_one_basis() {
        let basis = |q: &'static str| {
            let from = q.find("), line as (").unwrap();
            let end = "where n.agent_id = l.agent_id))))";
            &q[from..from + q[from..].find(end).unwrap() + end.len()]
        };
        let shadow = basis(super::super::run_device_shadow::PAIRS_SQL);
        assert_eq!(basis(ADMITS_SQL), shadow);
        assert_eq!(basis(DEVICES_SQL), shadow);
        assert_eq!(basis(AGENTS_SQL), shadow);
        assert_eq!(basis(HOLDS_SQL), shadow);
        assert_eq!(basis(STANDS_SQL), shadow);
        let off = "a.disabled_at is null";
        assert!(!HOLDS_SQL.contains(off));
        assert!(!STANDS_SQL.contains(off));
        assert!(
            [ADMITS_SQL, DEVICES_SQL, AGENTS_SQL]
                .iter()
                .all(|q| q.contains(off))
        );
        assert!(!shadow.contains("agent_operator_allow"));
    }
}
