//! 비밀 꺼내기의 기기 판정(MO4) — 에이전트를 기기 여러 대에서 돌릴 때, 비밀 부여가 **어느 기기에서** 열리는지 정한다.
//!
//! 부여(`secret_grant.operator_id`)는 두 값이다(마이그레이션 없음).
//! - **기기에 묶인 부여**(값 = 기기 하나): 소유자가 그 기기를 골랐다. 그 기기가 지금 배정 기기이거나 허용 표에 유효할 때만 열린다
//!   — 허용에서 빠진 기기는 묶인 부여가 있어도 닫힌다.
//! - **기기를 고르지 않은 부여**(null): 소유자가 동의한 범위는 「배정 기기」였다. 그래서 지금 배정 기기이거나, 허용 표에 유효하고
//!   **기기 소유자가 비밀 소유자와 같을 때만** 열린다. 관리자가 허용 표에 자기 기기를 더하는 것만으로 남의 비밀이 그 기기에서
//!   열리지 않는다(남의 기기에서 쓰려면 소유자가 그 기기를 콕 집어 부여한다).
//! - 둘 다 기기가 회수되지 않았고, 개인 자격증명 에이전트면 기기 소유자가 에이전트 소유자와 같아야 한다(MO1 `effective` 와 같은 조건).
//! - 판정은 「허용 표 ∪ 지금 배정」으로 읽는다 — 허용 표는 배정을 커밋 뒤에 맞추므로(`device_allow::sync`) 잠깐 비어 있을 수 있다.
//! - 도는 기기를 「쓰는 차례」의 줄에서 정하면([`super::run_device::on`]) 배정·허용 표 대신 그 셈을 읽는다([`LINES_DEVICE_SQL`]).
//!   그때 기기를 고르지 않은 부여는 **비밀 소유자의 기기이면서 에이전트가 돌 수 있는 기기**에서만 열린다. 배정 기기라는 것은 근거가 아니다.
//!
//! 스위치 [`SWITCH_ENV`]: 없음·`off` = 지금 그대로 · `shadow` = 판정만 해 측정 줄([`KIND_SECRET_DEVICE`])을 남기고 꺼내기는 그대로 ·
//! `on` = 막는다(에이전트 응답은 `wrong_operator`, 접근 기록의 사유는 [`DENY_REASON`]). `on` 에서 읽기가 실패하면 꺼내기를 막는다.
//! 켤 때 `main.rs` 가 [`settle`] 로 정한다: 허용 표 기능이 꺼져 있거나 읽기 권한이 모자라면 `on` 을 받지 않고 내린다(크게 로그).
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

pub const SWITCH_ENV: &str = "HARKROOM_SECRET_DEVICE";
/// 측정 종류 — 막았을 꺼내기 한 건. `detail.secretId`·`detail.verdict`(`would_deny`)·`detail.branch`(`bound`·`unbound`·`both`),
/// `account_id` 는 에이전트, `ref_id` 는 기기. 비밀 이름·값은 싣지 않는다.
pub const KIND_SECRET_DEVICE: &str = "secret.device_shadow";
/// `on` 에서 막았을 때 접근 기록(`secret_access_log.reason`)에 적는 사유 — 「기기 불일치」(`wrong_operator`)와 나눠 본다.
pub const DENY_REASON: &str = "operator_not_allowed";
/// `on` 에서 판정을 못 읽어 막았을 때 접근 기록의 사유(security n1).
pub const CHECK_FAILED_REASON: &str = "device_check_failed";

/// 판정이 읽는 칸(쓰기 풀). 하나라도 없으면 [`settle`] 이 켜지 않는다.
pub const SECRET_DEVICE_PRIVILEGES: &[(&str, &str)] = &[
    ("operator.id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.credential_scope", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("agent_operator_allow.agent_id", "SELECT"),
    ("agent_operator_allow.operator_id", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
}

/// 스위치 글자 → 방식(순수).
pub fn parse_switch(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Mode::Shadow,
        Some("on") => Mode::On,
        _ => Mode::Off,
    }
}

pub fn switch_from_env() -> Mode {
    parse_switch(crate::env_once::get(&crate::env_once::SECRET_DEVICE))
}

/// 기동 때 쓸 방식(순수) — 권한이 모자라면 꺼짐, 허용 표 기능이 꺼져 있으면 `on` 을 `shadow` 로 내린다.
pub fn settle(want: Mode, device_allow_on: bool, privileges_ok: bool) -> Mode {
    match want {
        Mode::Off => Mode::Off,
        _ if !privileges_ok => Mode::Off,
        Mode::On if !device_allow_on => Mode::Shadow,
        m => m,
    }
}

static MODE: OnceLock<Mode> = OnceLock::new();

/// 방식을 정한다(프로세스에 한 번). `main.rs` 가 [`settle`] 의 답으로 부른다.
pub fn enable(mode: Mode) {
    let _ = MODE.set(mode);
}

/// 지금 방식 — 정하지 않았으면 꺼짐.
pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Off)
}

/// (에이전트 `$1`, 기기 `$2`, 비밀 `$3`) — 기기가 쓸 만한가(회수·개인 자격증명), 배정 기기인가, 허용 표에 있나, 기기 소유자가 비밀
/// 소유자인가. 기기가 없으면 0줄(= 전부 아님).
pub const DEVICE_SQL: &str = "select \
       (o.revoked_at is null and (coalesce(c.credential_scope, 'none') <> 'personal' \
                                  or c.owner_account_id = o.owner_account_id)) as usable, \
       exists (select 1 from agent_assignment s where s.agent_id = $1::uuid and s.operator_id = o.id) as assigned, \
       exists (select 1 from agent_operator_allow al where al.agent_id = $1::uuid and al.operator_id = o.id) as allowed, \
       coalesce(o.owner_account_id = (select x.owner_account_id from secret x where x.id = $3::uuid), false) as own_device \
     from operator o left join agent_config c on c.account_id = $1::uuid \
    where o.id = $2::uuid";

/// [`DEVICE_SQL`] 의 줄 판 — 「허용」이 줄에서 셈한 「돌 수 있다」이고 「배정」은 늘 거짓이다. 바인드·칸은 같다.
pub const LINES_DEVICE_SQL: &str = concat!(
    "select \
       (o.revoked_at is null and (coalesce(c.credential_scope, 'none') <> 'personal' \
                                  or c.owner_account_id = o.owner_account_id)) as usable, \
       false as assigned, ",
    super::run_device::runs_on_sql!("a.id = $1::uuid", "o.id"),
    " as allowed, \
       coalesce(o.owner_account_id = (select x.owner_account_id from secret x where x.id = $3::uuid), false) as own_device \
     from operator o left join agent_config c on c.account_id = $1::uuid \
    where o.id = $2::uuid"
);

/// [`DEVICE_SQL`] 한 줄.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Device {
    pub usable: bool,
    pub assigned: bool,
    pub allowed: bool,
    pub own_device: bool,
}

/// 기기에 묶인 부여가 이 기기에서 열리나(순수).
pub fn bound_ok(d: Device) -> bool {
    d.usable && (d.assigned || d.allowed)
}

/// 기기를 고르지 않은 부여가 이 기기에서 열리나(순수).
pub fn unbound_ok(d: Device) -> bool {
    d.usable && (d.assigned || (d.allowed && d.own_device))
}

/// 꺼내기 판정(순수). `bound`·`unbound` 는 이 채널·이 기기에 걸리는 **살아 있는**(정지 아닌) 부여 중 기기에 묶인 것·안 묶인 것이
/// 있는가. 둘 중 하나라도 이 기기에서 열리면 된다.
pub fn allows(bound: bool, unbound: bool, d: Device) -> bool {
    (bound && bound_ok(d)) || (unbound && unbound_ok(d))
}

/// 살아 있는 부여 갈래(순수) — `judge_grants` 와 같은 거르개(채널 null 또는 같음, 기기 null 또는 같음, 정지 아님).
pub fn live_kinds(
    grants: &[(Option<String>, Option<String>, bool)],
    channel: &str,
    operator: &str,
) -> (bool, bool) {
    live_kinds_in(grants, channel, operator, false)
}

/// `live_kinds` — `any_channel` 이면 `judge_grants_in` 과 같은 완화 집합(채널 거르개만 푼다, R2 C2). 안 그러면 MO4 가 켜졌을 때
/// 채널 밖 grant 만 있는 정리 회차가 `wrong_operator` 로 막힌다.
pub fn live_kinds_in(
    grants: &[(Option<String>, Option<String>, bool)],
    channel: &str,
    operator: &str,
    any_channel: bool,
) -> (bool, bool) {
    let live = grants
        .iter()
        .filter(|g| (any_channel || g.0.as_deref().is_none_or(|c| c == channel)) && !g.2);
    let (mut bound, mut unbound) = (false, false);
    for g in live {
        match g.1.as_deref() {
            Some(o) if o == operator => bound = true,
            Some(_) => {}
            None => unbound = true,
        }
    }
    (bound, unbound)
}

/// 읽는다 — 쓰지 않는다.
pub async fn read(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    secret: &str,
) -> sqlx::Result<Device> {
    let row: Option<(bool, bool, bool, bool)> = sqlx::query_as(if super::run_device::on() {
        LINES_DEVICE_SQL
    } else {
        DEVICE_SQL
    })
    .bind(agent)
    .bind(operator)
    .bind(secret)
    .fetch_optional(pool)
    .await?;
    Ok(row.map_or_else(
        Device::default,
        |(usable, assigned, allowed, own_device)| Device {
            usable,
            assigned,
            allowed,
            own_device,
        },
    ))
}

/// 그림자 측정 줄(순수).
pub fn shadow_event(
    secret: &str,
    agent: &str,
    operator: &str,
    bound: bool,
    unbound: bool,
) -> super::measure::Event {
    let branch = match (bound, unbound) {
        (true, true) => "both",
        (true, false) => "bound",
        _ => "unbound",
    };
    super::measure::Event {
        kind: KIND_SECRET_DEVICE,
        account_id: Some(agent.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(operator.to_owned()),
        value: None,
        detail: Some(json!({ "secretId": secret, "verdict": "would_deny", "branch": branch })),
    }
}

/// 부여에서 `operator: <기기 id>` 를 고를 때와 그 부여를 다시 승인할 때 — 그 기기가 이 에이전트에 대해 [`bound_ok`] 인가(`$1` 에이전트, `$2` 기기). 부여 쓰기와
/// 같은 문장 안에서 다시 읽는다([`crate::core::secret_grant_give`]).
macro_rules! bound_ok_sql {
    ($agent:literal, $op:literal) => {
        concat!(
            "exists (select 1 from operator so left join agent_config sc on sc.account_id = ",
            $agent,
            " where so.id = ",
            $op,
            " and so.revoked_at is null \
               and (coalesce(sc.credential_scope, 'none') <> 'personal' or sc.owner_account_id = so.owner_account_id) \
               and (exists (select 1 from agent_assignment ss where ss.agent_id = ",
            $agent,
            " and ss.operator_id = so.id) \
                    or exists (select 1 from agent_operator_allow sal where sal.agent_id = ",
            $agent,
            " and sal.operator_id = so.id)))"
        )
    };
}

pub(crate) use bound_ok_sql;

macro_rules! give_on_device_sql {
    ($ok:expr) => {
        concat!(
            "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
       select $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid where ",
            $ok,
            " on conflict (secret_id, agent_id, coalesce(channel_id, '00000000-0000-0000-0000-000000000000'::uuid)) \
       do update set operator_id = excluded.operator_id, granted_by = excluded.granted_by, \
                     granted_at = now() \
       where secret_grant.suspended_at is null \
       returning id::text"
        )
    };
}

/// 기기를 골라 주는 부여 쓰기 — 그 기기가 [`bound_ok`] 일 때만 넣는다(아니면 0줄). 인자는 `secret_grant_give::UPSERT_SQL` 과 같다.
pub const GIVE_ON_DEVICE_SQL: &str = give_on_device_sql!(bound_ok_sql!("$2::uuid", "$4::uuid"));
/// [`GIVE_ON_DEVICE_SQL`] 의 줄 판.
pub const GIVE_ON_DEVICE_LINES_SQL: &str = give_on_device_sql!(super::run_device::runs_on_sql!(
    "a.id = $2::uuid",
    "$4::uuid"
));

macro_rules! suspend_on_move_sql {
    () => {
        "update secret_grant set suspended_at = now(), suspend_reason = 'assignment_changed' \
          where agent_id = $1::uuid and suspended_at is null and operator_id is not null and operator_id <> $2::uuid"
    };
}

/// 배정 기기가 `$2` 로 바뀔 때 — 다른 기기에 묶인 이 에이전트(`$1`)의 부여를 세운다. 비밀 소유자가 믿은 것은 그 기기였다.
const SUSPEND_ON_MOVE_SQL: &str = suspend_on_move_sql!();
/// [`SUSPEND_ON_MOVE_SQL`] 의 줄 판 — 배정이 바뀌어도 줄에 근거가 남은 기기의 부여는 그대로 둔다. 로그인이 풀린 기기도 근거는 있다.
const SUSPEND_ON_MOVE_LINES_SQL: &str = concat!(
    suspend_on_move_sql!(),
    " and operator_id not in (",
    super::run_device::run_device_ctes!("a.id = $1::uuid"),
    " select b.operator_id from basis b)"
);

/// 배정이 바뀐 에이전트의 부여를 세운다 — 배정을 쓴 트랜잭션 안에서, 쓴 뒤에 부른다.
pub async fn suspend_on_move(
    tx: &mut sqlx::PgConnection,
    agent: &str,
    device: &str,
) -> sqlx::Result<()> {
    let sql = if super::run_device::on() {
        SUSPEND_ON_MOVE_LINES_SQL
    } else {
        SUSPEND_ON_MOVE_SQL
    };
    sqlx::query(sql)
        .bind(agent)
        .bind(device)
        .execute(tx)
        .await?;
    Ok(())
}

/// 허용 표에서 기기를 뺄 때 — 그 기기에 묶인 이 에이전트의 부여를 세운다(화면 위생: 막는 곳은 꺼내기 판정이다).
pub const SUSPEND_ON_REMOVE_SQL: &str = "update secret_grant set suspended_at = now(), suspend_reason = 'allow_removed' \
      where agent_id = $1::uuid and operator_id = $2::uuid and suspended_at is null";

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(usable: bool, assigned: bool, allowed: bool, own_device: bool) -> Device {
        Device {
            usable,
            assigned,
            allowed,
            own_device,
        }
    }

    #[test]
    fn switch_has_three_values() {
        assert_eq!(parse_switch(None), Mode::Off);
        assert_eq!(parse_switch(Some("1")), Mode::Off);
        assert_eq!(parse_switch(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_switch(Some("ON")), Mode::On);
    }

    #[test]
    fn settle_never_turns_on_without_what_it_reads() {
        assert_eq!(settle(Mode::On, true, true), Mode::On);
        // 허용 표 기능이 꺼져 있으면 모든 꺼내기를 막지 않도록 내린다.
        assert_eq!(settle(Mode::On, false, true), Mode::Shadow);
        assert_eq!(settle(Mode::On, true, false), Mode::Off);
        assert_eq!(settle(Mode::Shadow, false, true), Mode::Shadow);
        assert_eq!(settle(Mode::Shadow, true, false), Mode::Off);
        assert_eq!(settle(Mode::Off, true, true), Mode::Off);
    }

    #[test]
    fn unbound_grants_open_on_the_assigned_device_or_the_secret_owners_allowed_device() {
        assert!(unbound_ok(dev(true, true, true, false)));
        // 허용 표 맞추기가 늦어도 배정 기기는 열린다.
        assert!(unbound_ok(dev(true, true, false, false)));
        assert!(unbound_ok(dev(true, false, true, true)));
        // 관리자가 더한 남의 기기에서는 열리지 않는다.
        assert!(!unbound_ok(dev(true, false, true, false)));
        assert!(!unbound_ok(dev(true, false, false, true)));
        // 회수·개인 자격증명 남의 기기.
        assert!(!unbound_ok(dev(false, true, true, true)));
    }

    #[test]
    fn bound_grants_open_on_an_assigned_or_allowed_device() {
        assert!(bound_ok(dev(true, true, false, false)));
        assert!(bound_ok(dev(true, false, true, false)));
        // 허용에서 빠진 기기는 묶인 부여가 있어도 닫힌다.
        assert!(!bound_ok(dev(true, false, false, true)));
        assert!(!bound_ok(dev(false, true, true, true)));
    }

    #[test]
    fn either_live_grant_is_enough() {
        let other = dev(true, false, true, false);
        assert!(allows(true, false, other));
        assert!(!allows(false, true, other));
        assert!(allows(true, true, other));
        assert!(!allows(false, false, dev(true, true, true, true)));
    }

    #[test]
    fn live_kinds_follow_the_grant_filter() {
        let g =
            |c: Option<&str>, o: Option<&str>, s: bool| (c.map(Into::into), o.map(Into::into), s);
        assert_eq!(
            live_kinds(&[g(None, Some("op"), false)], "ch", "op"),
            (true, false)
        );
        assert_eq!(
            live_kinds(&[g(Some("ch"), None, false)], "ch", "op"),
            (false, true)
        );
        // 다른 채널·다른 기기·정지는 빠진다.
        assert_eq!(
            live_kinds(
                &[
                    g(Some("x"), None, false),
                    g(None, Some("other"), false),
                    g(None, None, true)
                ],
                "ch",
                "op"
            ),
            (false, false)
        );
    }

    #[test]
    fn sql_shapes() {
        assert!(DEVICE_SQL.starts_with("select "));
        assert!(!DEVICE_SQL.contains("insert ") && !DEVICE_SQL.contains("update "));
        assert!(GIVE_ON_DEVICE_SQL.contains("where exists (select 1 from operator so"));
        assert!(GIVE_ON_DEVICE_SQL.contains("so.revoked_at is null"));
        assert!(SUSPEND_ON_REMOVE_SQL.contains("'allow_removed'"));
        assert!(SECRET_DEVICE_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn the_line_statements_never_read_the_device_tables() {
        for sql in [
            LINES_DEVICE_SQL,
            GIVE_ON_DEVICE_LINES_SQL,
            SUSPEND_ON_MOVE_LINES_SQL,
        ] {
            assert!(!sql.contains("agent_operator_allow"), "{sql}");
            // 남은 배정 읽기는 옛 줄 조건뿐이다.
            assert_eq!(sql.matches("agent_assignment").count(), 1, "{sql}");
        }
        // 쓰기의 나머지는 끈 판과 같다.
        let tail = |q: &'static str| &q[q.find(" on conflict").unwrap()..];
        assert_eq!(tail(GIVE_ON_DEVICE_LINES_SQL), tail(GIVE_ON_DEVICE_SQL));
        assert!(SUSPEND_ON_MOVE_LINES_SQL.starts_with(SUSPEND_ON_MOVE_SQL));
    }

    #[test]
    fn shadow_line_carries_ids_only() {
        let e = shadow_event("s", "a", "o", false, true);
        assert_eq!(e.kind, KIND_SECRET_DEVICE);
        let d = e.detail.unwrap();
        assert_eq!(d["secretId"], "s");
        assert_eq!(d["branch"], "unbound");
        assert_eq!(d.as_object().unwrap().len(), 3);
    }
}
