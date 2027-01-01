//! AG3 — 고르기 새 규칙의 **그림자**. 「목록 순서로, 그 턴의 기기에서 쓸 수 있는 첫 줄」이 지금 고르기와 얼마나 다른 답을
//! 내는지 적기만 한다. 답은 한 글자도 바꾸지 않는다.
//!
//! 스위치 [`SWITCH_ENV`](`shadow`, 없으면 꺼짐). 이 판에는 `on` 이 없다 — 새 규칙으로 답하는 것은 건수를 본 뒤의 일이다.
//!
//! 새 규칙([`new_rule`], 순수):
//! 1. 사람이 고른 고정(`human`)·에이전트가 부르며 고른 고정(`agent`)은 지금과 같다 — 견주지 않는다
//!    ([`picked_pin`]).
//! 2. 그 밖(고정 없음 · 첫 턴이 저절로 적은 `turn` 고정)은 목록을 위에서부터 보고 [`usable_on`] 이 처음 지나는 줄.
//! 3. 한 번도 설정하지 않은 에이전트는 지금처럼 로컬.
//! 4. 쓸 줄이 없으면 [`NO_LINE`].
//!
//! 지금 규칙과 다른 점: 기본 표지(`is_default`)를 보지 않고 · `turn` 고정을 따르지 않고 · 못 쓰는 줄(다른 기기 풀·안 주어진
//! 키·하네스 안 맞음)을 건너뛴다. 한도 표지는 여기서 보지 않는다 — 단계 고르기([`super::cred_tier`])가 따로 본다.
//! 채널에 묶인 부여만 있는 키 줄은 [`usable_on`] 그대로 「쓸 수 있음」으로 친다(채널은 값 사슬이 본다).
//!
//! X0 — **단계(tier) 견줌**([`tier_rule`], 순수): 자격 설계 최종판(D1·D6)의 단계 고르기가 냈을 답도 같은 줄에 싣는다.
//! 아직 단계 칸이 없으니 D6 옮기기와 같게 「목록 순서 = 줄마다 단계 하나」(`tier = 목록 자리 + 1`)로 본다.
//! - `T*`(`tStar`) = 쓸 수 있는 줄이 하나라도 있는 가장 앞 단계. 쓸 수 있음 = 살아 있는 한도 표지 없음 ∧ 에이전트의 살아 있는
//!   기기 중 하나에서 [`usable_on`] 이 지남.
//! - `T_o`(`tDevice`) = 이 턴의 기기에서 쓸 수 있는 가장 앞 단계. `T_o = T*` 면 그 줄, `T_o > T*` 면 [`LOWER_TIER`](이 기기는
//!   잡지 않았을 것), 없으면 [`NO_LINE`].
//! - `failover` = `T* > 1`(1단계가 한도로 다 막혀 넘김이 났을 것). 「바쁨」은 아직 셀 재료가 없어 보지 않는다(X3·D7).
//!
//! 적는 것([`KIND_SHADOW`]): 물음마다 한 줄 — `value` 1 = 답이 다름. 줄 id·까닭 코드뿐이고 이름·주소·값은 없다.
use super::agent_exec_credential::{Chosen, Denial};
use super::exec_line_status::{DeviceRow, Material, usable_on};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_RUN_RESOLVE";

/// 측정 종류.
pub const KIND_SHADOW: &str = "run.resolve_shadow";

/// 새 규칙에서 「이 기기에서 쓸 줄이 없다」.
pub const NO_LINE: &str = "no_line_on_device";

/// 단계 견줌에서 「더 앞 단계를 쓸 수 있는 기기가 따로 있다 — 이 기기는 잡지 않는다」.
pub const LOWER_TIER: &str = "lower_tier_on_device";

/// 건너뛴 까닭을 적는 수의 상한.
pub const SKIPPED_MAX: usize = 16;

/// 스위치 글자(순수) — `shadow` 만 켠다(대소문자·앞뒤 공백 무시). `on` 은 이 판에 없어 꺼짐이다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() == Some("shadow")
}

/// 그 스레드의 고정 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// 자격 줄 — 지워졌으면 None.
    pub credential_id: Option<String>,
    pub set_by_kind: String,
}

/// 사람·에이전트가 고른 고정인가 — 고정이 없거나 예전에 턴이 저절로 적은 `turn` 줄이면 아니다. 모르는 값은 고른 것으로 본다.
fn picked_pin(pin: Option<&Pin>) -> bool {
    pin.is_some_and(|p| p.set_by_kind != "turn")
}

/// 답 하나를 견줄 수 있는 꼴로.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// 로컬(설정 안 함의 로컬과 목록의 로컬 줄은 같은 답이다 — 오퍼레이터에는 둘 다 `kind: none`).
    Local,
    /// 풀·키 줄.
    Line(String),
    /// 막힘 — 코드.
    Blocked(&'static str),
}

impl Pick {
    fn tag(&self) -> &str {
        match self {
            Pick::Local => "local",
            Pick::Line(id) => id,
            Pick::Blocked(code) => code,
        }
    }
}

/// 지금 고르기의 답 → 견줄 꼴(순수).
pub fn old_pick(v: &Result<Chosen, Denial>) -> Pick {
    match v {
        Ok(Chosen::Local { .. }) => Pick::Local,
        Ok(Chosen::Pool { id, .. } | Chosen::Key { id, .. }) => Pick::Line(id.clone()),
        Err(d) => Pick::Blocked(d.code()),
    }
}

/// 새 규칙의 답과 건너뛴 줄의 까닭.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPick {
    pub pick: Pick,
    /// 고른 줄 앞에서 건너뛴 줄마다의 까닭 코드(목록 순서, [`SKIPPED_MAX`] 까지).
    pub skipped: Vec<&'static str>,
}

/// 새 규칙(순수). 사람·에이전트가 고른 고정이면 `None` — 그 스레드는 지금과 같아 견주지 않는다.
/// `device` 는 이 턴의 기기(에이전트의 도는 기기 목록에 없으면 None).
pub fn new_rule(
    m: &Material,
    device: Option<&DeviceRow>,
    pin: Option<&Pin>,
    device_gate: bool,
) -> Option<NewPick> {
    if picked_pin(pin) {
        return None;
    }
    let blocked = |code, skipped| {
        Some(NewPick {
            pick: Pick::Blocked(code),
            skipped,
        })
    };
    if !m.configured {
        // 한 번도 설정하지 않았다 — 지금처럼 로컬. 지금 고르기는 로컬에 기기를 묻지 않는다.
        return Some(NewPick {
            pick: Pick::Local,
            skipped: Vec::new(),
        });
    }
    let Some(d) = device else {
        return blocked(NO_LINE, Vec::new());
    };
    let mut skipped = Vec::new();
    for line in &m.lines {
        match usable_on(m, line, d, device_gate) {
            Ok(()) => {
                let pick = if line.kind == "local" {
                    Pick::Local
                } else {
                    Pick::Line(line.id.clone())
                };
                return Some(NewPick { pick, skipped });
            }
            Err(why) => {
                if skipped.len() < SKIPPED_MAX {
                    skipped.push(why.code());
                }
            }
        }
    }
    blocked(NO_LINE, skipped)
}

/// 단계 견줌의 답.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierPick {
    pub pick: Pick,
    /// 쓸 수 있는 가장 앞 단계(1부터) — 없으면 None.
    pub t_star: Option<usize>,
    /// 이 기기에서 쓸 수 있는 가장 앞 단계 — 없으면 None.
    pub t_device: Option<usize>,
    /// 한도 표지로 빠진 줄 수(허용 목록 안).
    pub limited: usize,
}

impl TierPick {
    /// 1단계가 다 못 써서 넘김이 났을 답인가.
    pub fn failover(&self) -> bool {
        self.t_star.is_some_and(|t| t > 1)
    }
}

/// 단계 견줌(순수, X0). 고정 가름·설정 안 함은 [`new_rule`] 과 같다. `limited` 는 살아 있는 한도 표지(줄 id, 표지의 기기)다 —
/// 어느 기기에 걸리는지는 넘김·X3 와 같은 규칙 [`super::exec_line_status::limit_hits`](L1)로 본다.
/// 단계 = 목록 자리 + 1(D6 — 줄마다 단계 하나). 같은 단계가 여럿이 되는 것은 X1 의 tier 칸 뒤다.
pub fn tier_rule(
    m: &Material,
    device: Option<&DeviceRow>,
    pin: Option<&Pin>,
    device_gate: bool,
    limited: &[(String, Option<String>)],
) -> Option<TierPick> {
    if picked_pin(pin) {
        return None;
    }
    let n_limited = m
        .lines
        .iter()
        .filter(|l| limited.iter().any(|(id, _)| *id == l.id))
        .count();
    if !m.configured {
        return Some(TierPick {
            pick: Pick::Local,
            t_star: None,
            t_device: None,
            limited: n_limited,
        });
    }
    let usable_here = |line: &super::exec_line_status::LineRow, d: &DeviceRow| {
        let hit = limited.iter().any(|(id, op)| {
            *id == line.id
                && super::exec_line_status::limit_hits(
                    &line.kind,
                    line.operator_id.as_deref(),
                    op.as_deref(),
                    &d.id,
                )
        });
        !hit && usable_on(m, line, d, device_gate).is_ok()
    };
    let t_star = m
        .lines
        .iter()
        .position(|line| m.devices.iter().any(|d| usable_here(line, d)))
        .map(|i| i + 1);
    let t_device = device.and_then(|d| {
        m.lines
            .iter()
            .position(|line| usable_here(line, d))
            .map(|i| i + 1)
    });
    let pick = match (t_star, t_device) {
        (Some(s), Some(o)) if s == o => {
            let line = &m.lines[o - 1];
            if line.kind == "local" {
                Pick::Local
            } else {
                Pick::Line(line.id.clone())
            }
        }
        (Some(_), Some(_)) => Pick::Blocked(LOWER_TIER),
        _ => Pick::Blocked(NO_LINE),
    };
    Some(TierPick {
        pick,
        t_star,
        t_device,
        limited: n_limited,
    })
}

/// 두 답이 어떻게 다른가(순수). 같으면 `same`.
/// - `turn_pin_moved`: `turn` 고정 스레드가 다른 줄로 옮겨 간다.
/// - `other_line`: 고정 없는 물음이 다른 줄을 고른다(기본 줄이 맨 위가 아니거나 맨 위 줄을 이 기기에서 못 쓴다).
/// - `unblocked`: 지금은 막히는데 새 규칙은 돈다. · `blocked`: 지금은 도는데 새 규칙은 막힌다.
/// - `blocked_both`: 둘 다 막힌다(코드만 다르다) — 다른 답으로 세지 않는다.
pub fn class(old: &Pick, new: &Pick, turn_pinned: bool) -> &'static str {
    match (old, new) {
        (a, b) if a == b => "same",
        (Pick::Blocked(_), Pick::Blocked(_)) => "blocked_both",
        (Pick::Blocked(_), _) => "unblocked",
        (_, Pick::Blocked(_)) => "blocked",
        _ if turn_pinned => "turn_pin_moved",
        _ => "other_line",
    }
}

/// 다른 답으로 세나.
pub fn differs(class: &str) -> bool {
    !matches!(class, "same" | "blocked_both")
}

/// 그 물음에서 본 목록의 모양.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// 이 턴의 기기가 에이전트의 도는 기기 목록에 있나.
    pub device_listed: bool,
    /// 허용 줄 수.
    pub lines: usize,
}

/// 그림자 한 줄(순수). `asked` 는 물은 길(`startup`·`turn`).
#[allow(clippy::too_many_arguments)]
pub fn shadow_event(
    agent_id: &str,
    thread_root_id: Option<&str>,
    asked: &'static str,
    old: &Pick,
    new: &NewPick,
    pin: Option<&Pin>,
    seen: Seen,
    tier: Option<&TierPick>,
) -> super::measure::Event {
    let turn_pinned = pin.is_some();
    let cls = class(old, &new.pick, turn_pinned);
    let tier_detail = tier.map(|t| {
        let tcls = class(old, &t.pick, turn_pinned);
        serde_json::json!({
            "pick": t.pick.tag(),
            "class": tcls,
            "differs": differs(tcls),
            "tStar": t.t_star,
            "tDevice": t.t_device,
            "failover": t.failover(),
            "limited": t.limited,
            // 단계 기준 — 이 그림자는 목록 자리(줄마다 단계 하나)다. X3 의 `cred.tier_pick` 줄은 "tier"(tier 칸).
            "basis": "position",
        })
    });
    super::measure::Event {
        kind: KIND_SHADOW,
        account_id: Some(agent_id.to_owned()),
        channel_id: None,
        thread_root_id: thread_root_id.map(str::to_owned),
        ref_id: None,
        value: Some(i64::from(differs(cls))),
        detail: Some(serde_json::json!({
            "asked": asked,
            "class": cls,
            "old": old.tag(),
            "new": new.pick.tag(),
            "turnPinned": turn_pinned,
            "deviceListed": seen.device_listed,
            "lines": seen.lines,
            "skipped": new.skipped,
            // X0 단계 견줌 — 한도 표지를 못 읽는 서버면 null(「표지 없음」과 가른다).
            "tier": tier_detail,
        })),
    }
}

// ---------------------------------------------------------------------------------------------
// DB — 재료 읽기 · 따로 돌려 적기
// ---------------------------------------------------------------------------------------------

/// 그 (에이전트 `$1`, 스레드 `$2`)의 고정 줄.
pub const PIN_SQL: &str = "select credential_id::text, set_by_kind from thread_agent_credential \
      where agent_id = $1::uuid and thread_root_id = $2::uuid";

static ON: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 그림자를 켠다(프로세스에 한 번) — `main.rs` 가 스위치와 권한
/// ([`super::exec_line_status::LINE_STATUS_PRIVILEGES`] · 자격 고르기의 칸)을 본 뒤 부른다.
pub fn enable() {
    let _ = ON.set(());
}

pub fn enabled() -> bool {
    ON.get().is_some()
}

/// 환경에서 읽은 스위치(프로세스에 한 번).
pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::RUN_RESOLVE))
}

async fn read_pin(
    pool: &sqlx::PgPool,
    agent_id: &str,
    thread_root_id: Option<&str>,
) -> sqlx::Result<Option<Pin>> {
    use sqlx::Row as _;
    let Some(root) = thread_root_id else {
        return Ok(None);
    };
    let row = sqlx::query(PIN_SQL)
        .bind(agent_id)
        .bind(root)
        .fetch_optional(pool)
        .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some(Pin {
            credential_id: r.try_get(0)?,
            set_by_kind: r.try_get(1)?,
        })),
    }
}

/// 한 물음의 그림자 줄을 만든다 — 지금 고르기를 **읽기만** 다시 하고(고정하지 않는다) 새 규칙과 견준다.
/// 견주지 않는 물음(사람·에이전트 고정, 에이전트 설정 줄이 없음)이면 `None`.
pub async fn compare(
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
    device_gate: bool,
) -> sqlx::Result<Option<super::measure::Event>> {
    let pin = read_pin(pool, agent_id, thread_root_id).await?;
    // 보는 사람 조건은 화면 길의 것이다 — 여기는 서버 안의 판정이라 관리자 갈래로 읽는다.
    let Some(m) = super::exec_line_status::material(pool, agent_id, agent_id, true).await? else {
        return Ok(None);
    };
    let device = m.devices.iter().find(|d| d.id == operator_id);
    let Some(new) = new_rule(&m, device, pin.as_ref(), device_gate) else {
        return Ok(None);
    };
    // X0 — 한도 표지를 읽을 수 있을 때만 단계 견줌을 싣는다(못 읽으면 넘김을 볼 수 없다).
    let tier = if super::exec_line_status::limits_on() {
        let marks = super::exec_line_status::limits(pool, agent_id).await?;
        let ids: Vec<(String, Option<String>)> = marks
            .into_iter()
            .map(|r| (r.credential_id, r.operator_id))
            .collect();
        tier_rule(&m, device, pin.as_ref(), device_gate, &ids)
    } else {
        None
    };
    let old = super::agent_exec_credential::resolve_and_judge(
        pool,
        agent_id,
        operator_id,
        thread_root_id,
        lease_channel,
    )
    .await?;
    let asked = if lease_channel.is_some() {
        "turn"
    } else {
        "startup"
    };
    Ok(Some(shadow_event(
        agent_id,
        thread_root_id,
        asked,
        &old_pick(&old.verdict),
        &new,
        pin.as_ref(),
        Seen {
            device_listed: device.is_some(),
            lines: m.lines.len(),
        },
        tier.as_ref(),
    )))
}

/// 그림자 판정을 따로 돌려 적는다 — 기다리지 않는다. 꺼져 있으면 아무것도 안 한다. 읽기 실패는 로그 한 줄로 삼킨다.
pub fn shadow(
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
) {
    if !enabled() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (pool, agent, op) = (pool.clone(), agent_id.to_owned(), operator_id.to_owned());
    let (root, channel) = (
        thread_root_id.map(str::to_owned),
        lease_channel.map(str::to_owned),
    );
    let gate = super::secret_device::mode() == super::secret_device::Mode::On;
    rt.spawn(async move {
        match compare(
            &pool,
            &agent,
            &op,
            root.as_deref(),
            channel.as_deref(),
            gate,
        )
        .await
        {
            Ok(Some(e)) => super::measure::record(e),
            Ok(None) => {}
            Err(err) => eprintln!(
                "front: run resolve shadow skipped ({})",
                crate::db_trace::kind(&err)
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::exec_line_status::{GrantRow, LineRow};
    use super::*;

    const OWNER: &str = "owner-1";

    fn dev(id: &str) -> DeviceRow {
        DeviceRow {
            runs: None,
            id: id.into(),
            owner: Some(OWNER.into()),
            usable: true,
            assigned: true,
            allowed: false,
            installed: None,
        }
    }

    fn line(id: &str, kind: &str, default: bool) -> LineRow {
        LineRow {
            key_devices: None,
            by_owner: None,
            id: id.into(),
            kind: kind.into(),
            position: 0,
            is_default: default,
            harness_ok: true,
            line_harness: None,
            operator_id: None,
            operator_live: false,
            owner_added: false,
            pool_harness: None,
            pool_name: None,
            base_url: None,
            secret_id: None,
            secret_owner: None,
            secret_expired: false,
            owner_inactive: false,
            has_value: false,
            grants: Vec::new(),
            human_pins: 0,
            cred_owner: None,
            cred_owner_added: false,
            presence: None,
        }
    }

    fn pool(id: &str, op: &str, default: bool) -> LineRow {
        LineRow {
            operator_id: Some(op.into()),
            operator_live: true,
            owner_added: true,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            ..line(id, "pool", default)
        }
    }

    fn key(id: &str, granted: bool) -> LineRow {
        LineRow {
            base_url: Some("https://api.example.com".into()),
            secret_id: Some("s".into()),
            secret_owner: Some(OWNER.into()),
            has_value: true,
            grants: if granted {
                vec![GrantRow {
                    any_channel: true,
                    operator_id: None,
                    suspended: false,
                    reason: None,
                }]
            } else {
                Vec::new()
            },
            ..line(id, "key", false)
        }
    }

    fn mat(configured: bool, lines: Vec<LineRow>) -> Material {
        Material {
            harness: "claude-code".into(),
            multi: false,
            presence: false,
            configured,
            agent_owner: Some(OWNER.into()),
            devices: vec![dev("op-1"), dev("op-2")],
            lines,
            own_devices: None,
        }
    }

    fn pin(kind: &str) -> Pin {
        Pin {
            credential_id: Some("x".into()),
            set_by_kind: kind.into(),
        }
    }

    #[test]
    fn switch_knows_shadow_only() {
        assert!(parse_switch(Some(" Shadow ")));
        for off in [None, Some(""), Some("on"), Some("off"), Some("1")] {
            assert!(!parse_switch(off), "{off:?}");
        }
    }

    #[test]
    fn human_and_agent_pins_are_not_compared() {
        let m = mat(true, vec![line("l", "local", true)]);
        let d = dev("op-1");
        for k in ["human", "agent", "", "something"] {
            assert_eq!(new_rule(&m, Some(&d), Some(&pin(k)), true), None, "{k}");
        }
        assert!(new_rule(&m, Some(&d), Some(&pin("turn")), true).is_some());
        assert!(new_rule(&m, Some(&d), None, true).is_some());
    }

    #[test]
    fn unconfigured_agent_stays_local_without_asking_the_device() {
        let m = mat(false, Vec::new());
        assert_eq!(
            new_rule(&m, None, None, true).map(|n| n.pick),
            Some(Pick::Local)
        );
    }

    #[test]
    fn first_usable_line_in_list_order_wins_not_the_default() {
        // 기본 표지는 둘째 줄에 있지만 새 규칙은 맨 위 줄을 고른다.
        let m = mat(
            true,
            vec![pool("p1", "op-1", false), line("l", "local", true)],
        );
        let n = new_rule(&m, Some(&dev("op-1")), None, true).unwrap();
        assert_eq!(n.pick, Pick::Line("p1".into()));
        assert!(n.skipped.is_empty());
    }

    #[test]
    fn lines_unusable_on_this_device_are_skipped_with_their_reason() {
        let m = mat(
            true,
            vec![
                pool("p1", "op-1", true),
                key("k-off", false),
                key("k-on", true),
            ],
        );
        let n = new_rule(&m, Some(&dev("op-2")), None, true).unwrap();
        assert_eq!(n.pick, Pick::Line("k-on".into()));
        assert_eq!(n.skipped, vec!["other_device", "not_granted"]);
    }

    #[test]
    fn nothing_usable_or_unlisted_device_is_no_line_on_device() {
        let m = mat(true, vec![pool("p1", "op-1", true)]);
        let n = new_rule(&m, Some(&dev("op-2")), None, true).unwrap();
        assert_eq!(n.pick, Pick::Blocked(NO_LINE));
        assert_eq!(n.skipped, vec!["other_device"]);
        let n = new_rule(&m, None, None, true).unwrap();
        assert_eq!(n.pick, Pick::Blocked(NO_LINE));
        let empty = mat(true, Vec::new());
        assert_eq!(
            new_rule(&empty, Some(&dev("op-1")), None, true).map(|n| n.pick),
            Some(Pick::Blocked(NO_LINE))
        );
    }

    #[test]
    fn a_listed_local_line_and_the_unset_local_are_the_same_answer() {
        let m = mat(true, vec![line("l", "local", true)]);
        let n = new_rule(&m, Some(&dev("op-1")), None, true).unwrap();
        assert_eq!(n.pick, Pick::Local);
        assert_eq!(
            old_pick(&Ok(Chosen::Local {
                id: Some("l".into())
            })),
            Pick::Local
        );
        assert_eq!(old_pick(&Ok(Chosen::Local { id: None })), Pick::Local);
        assert_eq!(
            old_pick(&Err(Denial::Blocked)),
            Pick::Blocked("credential_blocked")
        );
    }

    #[test]
    fn classes_tell_how_the_answers_differ() {
        let a = Pick::Line("a".into());
        let b = Pick::Line("b".into());
        let no = Pick::Blocked(NO_LINE);
        let old_no = Pick::Blocked("combo_unusable");
        assert_eq!(class(&a, &a, true), "same");
        assert_eq!(class(&a, &b, true), "turn_pin_moved");
        assert_eq!(class(&a, &b, false), "other_line");
        assert_eq!(class(&Pick::Local, &a, false), "other_line");
        assert_eq!(class(&old_no, &a, true), "unblocked");
        assert_eq!(class(&a, &no, false), "blocked");
        assert_eq!(class(&old_no, &no, false), "blocked_both");
        for (c, d) in [
            ("same", false),
            ("blocked_both", false),
            ("turn_pin_moved", true),
            ("other_line", true),
            ("unblocked", true),
            ("blocked", true),
        ] {
            assert_eq!(differs(c), d, "{c}");
        }
    }

    #[test]
    fn event_carries_ids_and_codes_only() {
        let new = NewPick {
            pick: Pick::Line("k-on".into()),
            skipped: vec!["other_device"],
        };
        let e = shadow_event(
            "agent-1",
            Some("root-1"),
            "startup",
            &Pick::Line("p1".into()),
            &new,
            Some(&pin("turn")),
            Seen {
                device_listed: true,
                lines: 3,
            },
            None,
        );
        assert_eq!(e.kind, KIND_SHADOW);
        assert!(e.detail.as_ref().unwrap()["tier"].is_null());
        assert_eq!(e.value, Some(1));
        let d = e.detail.unwrap();
        assert_eq!(d["class"], "turn_pin_moved");
        assert_eq!(d["old"], "p1");
        assert_eq!(d["new"], "k-on");
        assert_eq!(d["skipped"][0], "other_device");
        let text = d.to_string();
        for leak in ["api.example.com", "main", "https://"] {
            assert!(!text.contains(leak), "{leak}");
        }
    }

    #[test]
    fn pin_sql_reads_one_thread_of_one_agent() {
        assert!(PIN_SQL.contains("agent_id = $1::uuid and thread_root_id = $2::uuid"));
        assert!(!PIN_SQL.to_ascii_lowercase().contains("insert"));
    }
    #[test]
    fn tier_star_is_the_first_unlimited_line_usable_on_any_live_device() {
        // 1단계 p1(op-1) · 2단계 p2(op-2) · 3단계 k-on(어디서나).
        let m = mat(
            true,
            vec![
                pool("p1", "op-1", true),
                pool("p2", "op-2", false),
                key("k-on", true),
            ],
        );
        let op1 = dev("op-1");
        let op2 = dev("op-2");
        // 표지 없음 — T*=1. op-1 은 1단계를 잡고, op-2 는 더 앞 단계가 따로 있어 잡지 않는다.
        let t = tier_rule(&m, Some(&op1), None, false, &[]).unwrap();
        assert_eq!(
            (t.t_star, t.t_device, t.failover()),
            (Some(1), Some(1), false)
        );
        assert_eq!(t.pick, Pick::Line("p1".into()));
        let t = tier_rule(&m, Some(&op2), None, false, &[]).unwrap();
        assert_eq!((t.t_star, t.t_device), (Some(1), Some(2)));
        assert_eq!(t.pick, Pick::Blocked(LOWER_TIER));
        // p1 에 한도 표지 — T*=2(넘김), op-2 가 2단계를 잡는다. op-1 은 3단계 키뿐이라 안 잡는다.
        let lim = vec![("p1".to_owned(), None)];
        let t = tier_rule(&m, Some(&op2), None, false, &lim).unwrap();
        assert_eq!(
            (t.t_star, t.t_device, t.failover(), t.limited),
            (Some(2), Some(2), true, 1)
        );
        assert_eq!(t.pick, Pick::Line("p2".into()));
        let t = tier_rule(&m, Some(&op1), None, false, &lim).unwrap();
        assert_eq!((t.t_star, t.t_device), (Some(2), Some(3)));
        assert_eq!(t.pick, Pick::Blocked(LOWER_TIER));
    }

    #[test]
    fn tier_marks_follow_rule_l1_like_failover_and_x3() {
        // D11: 키 줄에 기기를 적은 표지 → 어느 기기에서든 그 키를 못 쓴다.
        let m = mat(true, vec![key("k1", true), pool("p2", "op-2", false)]);
        let op2 = dev("op-2");
        let t = tier_rule(
            &m,
            Some(&op2),
            None,
            false,
            &[("k1".into(), Some("op-1".into()))],
        )
        .unwrap();
        assert_eq!((t.t_star, t.failover(), t.limited), (Some(2), true, 1));
        assert_eq!(t.pick, Pick::Line("p2".into()));
        // 풀 줄에 다른 기기 표지 → 그 풀의 기기에는 안 걸린다.
        let m = mat(true, vec![pool("p1", "op-1", true), key("k2", true)]);
        let op1 = dev("op-1");
        let t = tier_rule(
            &m,
            Some(&op1),
            None,
            false,
            &[("p1".into(), Some("op-2".into()))],
        )
        .unwrap();
        assert_eq!((t.t_star, t.failover()), (Some(1), false));
        let t = tier_rule(
            &m,
            Some(&op1),
            None,
            false,
            &[("p1".into(), Some("op-1".into()))],
        )
        .unwrap();
        assert_eq!(t.t_star, Some(2));
    }

    #[test]
    fn tier_skips_pins_like_the_list_rule_and_unset_stays_local() {
        let m = mat(true, vec![pool("p1", "op-1", true)]);
        assert!(tier_rule(&m, Some(&dev("op-1")), Some(&pin("human")), false, &[]).is_none());
        let u = tier_rule(&mat(false, vec![]), None, None, false, &[]).unwrap();
        assert_eq!(u.pick, Pick::Local);
        // 기기가 목록 밖 · 모든 줄 표지 — 쓸 줄 없음.
        let t = tier_rule(&m, None, None, false, &[]).unwrap();
        assert_eq!(t.pick, Pick::Blocked(NO_LINE));
        let t = tier_rule(&m, Some(&dev("op-1")), None, false, &[("p1".into(), None)]).unwrap();
        assert_eq!((t.t_star, t.pick), (None, Pick::Blocked(NO_LINE)));
    }

    #[test]
    fn tier_detail_rides_on_the_shadow_line_with_ids_only() {
        let m = mat(
            true,
            vec![pool("p1", "op-1", true), pool("p2", "op-2", false)],
        );
        let tier = tier_rule(&m, Some(&dev("op-2")), None, false, &[("p1".into(), None)]).unwrap();
        let new = NewPick {
            pick: Pick::Line("p2".into()),
            skipped: vec![],
        };
        let e = shadow_event(
            "agent-1",
            None,
            "turn",
            &Pick::Line("p2".into()),
            &new,
            None,
            Seen {
                device_listed: true,
                lines: 2,
            },
            Some(&tier),
        );
        let d = e.detail.unwrap();
        assert_eq!(d["tier"]["tStar"], 2);
        assert_eq!(d["tier"]["basis"], "position");
        assert_eq!(d["tier"]["failover"], true);
        assert_eq!(d["tier"]["class"], "same");
        assert_eq!(d["tier"]["differs"], false);
        assert!(!d.to_string().contains("main"));
    }
}
