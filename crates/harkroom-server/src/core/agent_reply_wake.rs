//! V8 — 에이전트가 쓴 답글이 **에이전트인 머리 주인**을 깨우던 것(`thread_reply`)을 걷는다.
//!
//! 스레드 머리 글의 주인은 답글마다 inbox `thread_reply` 를 받는다([`super::msg_post`]). 사람에게는 알림이지만, 머리 주인이
//! 에이전트이고 답글도 에이전트가 썼으면 그 줄은 턴 하나를 띄운다 — 넘긴 일의 결말·물음은 제 길(`delegation_done`·
//! `delegation_update`·`ask_answered`·부름)로 이미 가므로 이 깨움은 같은 글로 한 번 더 깨우거나, 답할 것이 없는 턴을 띄운다.
//! 사람이 연 스레드에서는 처음부터 없던 깨움이다(위임자가 머리 주인이 아니다).
//!
//! - 스위치 [`NO_AGENT_REPLY_WAKE`](`off`(기본) | `shadow` | `on`). 주체는 머리 주인(깨움을 받는 쪽)이다.
//! - `off`: 아무것도 읽지 않고 예전 그대로 깨운다.
//! - `shadow`: 예전 그대로 깨우고 꼴만 적는다([`KIND_AGENT_REPLY_WAKE`]).
//! - `on`: 깨우지 않는다 — **둘만 남긴다**: ① 결과 글(`message.report`·`message.fail`)인데 그 작성자가 이 머리 주인에게서 받은
//!   열린(또는 보고된) 의무가 이 스레드에 없을 때([`Shape::ResultNoDuty`]). 그 글은 위임 길로 가지 않아 이 깨움이 유일한 길일 수 있다
//!   (닫힌 위임에 늦게 온 보고 — 늦은 보고 길은 따로 켜야 듣는다). ② 받는 계정이 이 머리 주인인 카드(`message.ask` 의 `to`,
//!   [`Shape::AskTo`]). `to` 는 부름 목록을 만들지 않고 카드 푸시는 사람에게만 가므로, 본문에 부름이 없는 카드는 이 깨움이 유일한 길이다.
//! - **DM 방**은 같은 판정을 한 번 더 탄다([`decide_dm`], 스위치 [`NO_AGENT_DM_WAKE`]). DM 에서는 `thread_reply` 를 걷어도 바로 뒤의
//!   `dm` 알림이 같은 상대를 깨우고, 머리 주인이 아닌 에이전트 상대도 에이전트 글마다 깬다. 주체는 깨움을 받는 상대이고 꼴·남기는 것은
//!   같다(스레드 밖 글은 의무를 읽을 스레드가 없어 의무 없음으로 본다). 줄은 [`KIND_AGENT_DM_WAKE`] 로 따로 적는다.
//! - 사람이 쓴 답글, 사람인 머리 주인, 시스템 줄은 이 모듈까지 오지 않는다. 호출 게이트를 못 지난 답글도 오지 않는다 — 여기서
//!   세는 것은 「예전이면 깨웠을 것」뿐이다.
use super::measure;
use super::msg_read::is_uuid;
use super::switches::{self, NO_AGENT_DM_WAKE, NO_AGENT_REPLY_WAKE};
use serde_json::json;

/// 에이전트 답글·에이전트 머리 주인 한 건 — `detail.mode`(`shadow`·`on`) · `detail.shape`([`Shape::name`]) ·
/// `detail.outcome`(`woken`·`dropped`·`kept`). `account_id` 는 머리 주인, `ref_id` 는 답글 id, `value` 는 깨웠으면 1·아니면 0.
/// 글 본문·핸들은 싣지 않는다.
pub const KIND_AGENT_REPLY_WAKE: &str = "thread_reply.agent";

/// DM 방에서 에이전트 글·에이전트 상대 한 건 — `detail` 은 [`KIND_AGENT_REPLY_WAKE`] 와 같다. `account_id` 는 깨움을 받는 상대,
/// `ref_id` 는 그 글 id, `thread_root_id` 는 스레드 안 글일 때만 싣는다.
pub const KIND_AGENT_DM_WAKE: &str = "dm.agent";

/// 답글 작성자(`$3`)가 머리 주인(`$2`)에게서 이 스레드(`$1`)에서 받은 의무 가운데 열렸거나 보고된 것이 있는가.
/// 보고된 의무까지 세는 까닭: 그 의무에 온 다음 글은 `delegation_update` 길로 위임자에게 간다.
pub const DUTY_SQL: &str = "select exists (select 1 from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id \
      where d.thread_root_id = $1::uuid and d.lead_account_id = $2::uuid and i.delegate_account_id = $3::uuid \
        and (i.outcome is null or i.outcome = 'reported'))";

/// 머리 주인(`$2`)이 이 스레드(`$1`)에서 그 작성자(`$3`)를 **의무 없이 부른 적이 있는가**(`delegation_implicit_log` — 알리기 부름
/// `agent.call(expect: "none")` 등이 한 줄씩 남긴다, [`super::implicit_delegation`]). 의무가 없는 보통 글을 「알리기 부름에 달린
/// 답글」([`Shape::CalledNoDuty`])과 「부른 적 없는 에이전트의 글」([`Shape::NoDuty`])로 가르는 데만 쓴다 — 깨울지에는 닿지 않는다.
/// 그 기록을 쓸 수 있는 서버에서만 읽는다(못 쓰는 서버에는 줄이 없다 — 그때는 모두 `no_duty` 로 적힌다).
pub const CALLED_SQL: &str = "select exists (select 1 from delegation_implicit_log l \
      where l.thread_root_id = $1::uuid and l.delegator_account_id = $2::uuid and l.delegate_account_id = $3::uuid)";

/// 스위치 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
}

/// 글자 → 값(순수). `shadow`·`on` 밖은 모두 꺼짐이다.
pub fn parse_mode(v: &str) -> Mode {
    match v {
        "shadow" => Mode::Shadow,
        "on" => Mode::On,
        _ => Mode::Off,
    }
}

/// 그 머리 주인에게 유효한 값과, 그 값이 시험 범위 줄에서 왔는가. **`owner` 는 서버가 머리 글에서 읽은 작성자다.**
pub fn mode_for(owner: &str) -> (Mode, bool) {
    let r = switches::read_traced(&NO_AGENT_REPLY_WAKE, is_uuid(owner).then_some(owner));
    (parse_mode(r.value), r.trial)
}

/// DM 상대(깨움을 받는 쪽)에게 유효한 값과, 그 값이 시험 범위 줄에서 왔는가. **`peer` 는 서버가 방 멤버에서 읽은 계정이다.**
pub fn dm_mode_for(peer: &str) -> (Mode, bool) {
    let r = switches::read_traced(&NO_AGENT_DM_WAKE, is_uuid(peer).then_some(peer));
    (parse_mode(r.value), r.trial)
}

/// 답글의 꼴.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// 받는 계정이 이 깨움을 받는 쪽인 카드(`meta.ask.to.accountId`) — 다른 것보다 먼저 본다. 카드를 세운 쪽이 그 답을 기다린다.
    AskTo,
    /// 결과 글이고 그 의무가 있다 — 닫으며(`delegation_done`) 또는 턴 끝 update 로 위임자에게 간다.
    ResultDuty,
    /// 결과 글인데 의무가 없다 — 위임 길로 가지 않는다.
    ResultNoDuty,
    /// 결과 글이 아니고 의무가 있다 — 진행 소식, 또는 묻기 부름의 첫 답(의무를 닫으며 깨운다).
    OpenDuty,
    /// 결과 글이 아니고 의무도 없는데, 머리 주인이 이 스레드에서 그 작성자를 의무 없이 부른 적이 있다 — 알리기 부름에 달린 답글.
    /// `on` 에서 **잃는 깨움**이다.
    CalledNoDuty,
    /// 결과 글이 아니고 의무도 부른 적도 없다 — 위임과 무관한 에이전트의 글. 걷으려는 소음이다.
    NoDuty,
}

impl Shape {
    /// `ask_to` 는 그 글이 깨움을 받는 쪽 앞으로 선 카드인가 — 참이면 나머지를 보지 않는다.
    /// `called` 는 의무 없는 보통 글만 가른다 — 의무가 있거나 결과 글이면 보지 않는다.
    pub fn of(ask_to: bool, result: bool, duty: bool, called: bool) -> Self {
        if ask_to {
            return Self::AskTo;
        }
        match (result, duty, called) {
            (true, true, _) => Self::ResultDuty,
            (true, false, _) => Self::ResultNoDuty,
            (false, true, _) => Self::OpenDuty,
            (false, false, true) => Self::CalledNoDuty,
            (false, false, false) => Self::NoDuty,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AskTo => "ask_to",
            Self::ResultDuty => "result_duty",
            Self::ResultNoDuty => "result_no_duty",
            Self::OpenDuty => "open_duty",
            Self::CalledNoDuty => "called_no_duty",
            Self::NoDuty => "no_duty",
        }
    }
}

/// 이 답글로 머리 주인을 깨우는가(순수). `on` 에서 남는 것은 [`Shape::ResultNoDuty`] 와 [`Shape::AskTo`] 둘이다.
pub fn wakes(mode: Mode, shape: Shape) -> bool {
    match mode {
        Mode::Off | Mode::Shadow => true,
        Mode::On => matches!(shape, Shape::ResultNoDuty | Shape::AskTo),
    }
}

/// 측정 줄의 `outcome`(순수) — `shadow` 는 늘 `woken`, `on` 은 걷었으면 `dropped`·남겼으면 `kept`.
pub fn outcome_name(mode: Mode, woke: bool) -> &'static str {
    match (mode, woke) {
        (Mode::On, true) => "kept",
        (Mode::On, false) => "dropped",
        _ => "woken",
    }
}

/// 한 건의 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// 측정 종류 — 스레드 머리 주인 길은 [`KIND_AGENT_REPLY_WAKE`], DM 상대 길은 [`KIND_AGENT_DM_WAKE`].
    pub kind: &'static str,
    pub owner: String,
    pub channel: String,
    /// DM 의 스레드 밖 글은 없다.
    pub root: Option<String>,
    pub message_id: String,
    pub mode: Mode,
    pub trial: bool,
    pub shape: Shape,
}

impl Judged {
    pub fn wakes(&self) -> bool {
        wakes(self.mode, self.shape)
    }
}

/// 측정 한 줄(순수) — id·갈래뿐이다. 스위치 값이 시험 범위 줄에서 왔을 때만 시험 표지를 붙인다.
pub fn event(j: &Judged) -> measure::Event {
    let woke = j.wakes();
    let mut detail = json!({
        "mode": if j.mode == Mode::On { "on" } else { "shadow" },
        "shape": j.shape.name(),
        "outcome": outcome_name(j.mode, woke),
    });
    if j.trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    measure::Event {
        kind: j.kind,
        account_id: Some(j.owner.clone()),
        channel_id: Some(j.channel.clone()),
        thread_root_id: j.root.clone(),
        ref_id: Some(j.message_id.clone()),
        value: Some(i64::from(woke)),
        detail: Some(detail),
    }
}

/// 에이전트 답글이 에이전트 머리 주인을 깨우려는 자리(게이트를 지난 뒤)에서 부른다 — 깨울지 돌려준다.
/// 꺼져 있으면 읽지 않고 참이다. 의무 읽기는 글과 같은 tx 에서 돈다 — 실패하면 그 tx 가 이미 못 쓰게 됐으니 오류를 그대로 올린다
/// (읽는 표는 글 쓰기가 이미 읽는 위임 표 둘과 암묵 위임 기록뿐이다).
#[allow(clippy::too_many_arguments)]
pub async fn decide(
    conn: &mut sqlx::PgConnection,
    owner: &str,
    author: &str,
    channel: &str,
    root: &str,
    message_id: &str,
    result: bool,
    call_log: bool,
    ask_to: bool,
) -> Result<bool, sqlx::Error> {
    let (mode, trial) = mode_for(owner);
    if mode == Mode::Off {
        return Ok(true);
    }
    // 이 머리 주인 앞으로 선 카드는 읽지 않고 남긴다.
    let duty: bool = if ask_to {
        false
    } else {
        sqlx::query_scalar(DUTY_SQL)
            .bind(root)
            .bind(owner)
            .bind(author)
            .fetch_one(&mut *conn)
            .await?
    };
    // 갈래 이름에만 쓰는 읽기 — 의무 없는 보통 글일 때만, 그 기록이 있는 서버에서만.
    let called: bool = if call_log && !ask_to && !result && !duty {
        sqlx::query_scalar(CALLED_SQL)
            .bind(root)
            .bind(owner)
            .bind(author)
            .fetch_one(&mut *conn)
            .await?
    } else {
        false
    };
    let j = Judged {
        kind: KIND_AGENT_REPLY_WAKE,
        owner: owner.to_owned(),
        channel: channel.to_owned(),
        root: Some(root.to_owned()),
        message_id: message_id.to_owned(),
        mode,
        trial,
        shape: Shape::of(ask_to, result, duty, called),
    };
    measure::record(event(&j));
    Ok(j.wakes())
}

/// DM 방에서 에이전트 글이 에이전트 상대를 깨우려는 자리(게이트를 지난 뒤)에서 부른다 — 깨울지 돌려준다.
/// 꺼져 있으면 읽지 않고 참이다. 의무·부른 적 읽기는 스레드 안 글일 때만 한다(같은 SQL, 머리 주인 자리에 상대를 넣는다) —
/// 스레드 밖 글은 의무 없음·부른 적 없음으로 본다. 읽기 실패는 [`decide`] 와 같이 그대로 올린다.
#[allow(clippy::too_many_arguments)]
pub async fn decide_dm(
    conn: &mut sqlx::PgConnection,
    peer: &str,
    author: &str,
    channel: &str,
    root: Option<&str>,
    message_id: &str,
    result: bool,
    call_log: bool,
    ask_to: bool,
) -> Result<bool, sqlx::Error> {
    let (mode, trial) = dm_mode_for(peer);
    if mode == Mode::Off {
        return Ok(true);
    }
    // 이 상대 앞으로 선 카드는 읽지 않고 남긴다.
    let duty: bool = match root {
        Some(r) if !ask_to => {
            sqlx::query_scalar(DUTY_SQL)
                .bind(r)
                .bind(peer)
                .bind(author)
                .fetch_one(&mut *conn)
                .await?
        }
        _ => false,
    };
    let called: bool = match root {
        Some(r) if call_log && !ask_to && !result && !duty => {
            sqlx::query_scalar(CALLED_SQL)
                .bind(r)
                .bind(peer)
                .bind(author)
                .fetch_one(&mut *conn)
                .await?
        }
        _ => false,
    };
    let j = Judged {
        kind: KIND_AGENT_DM_WAKE,
        owner: peer.to_owned(),
        channel: channel.to_owned(),
        root: root.map(str::to_owned),
        message_id: message_id.to_owned(),
        mode,
        trial,
        shape: Shape::of(ask_to, result, duty, called),
    };
    measure::record(event(&j));
    Ok(j.wakes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_by_default_and_reads_three_values() {
        assert_eq!(NO_AGENT_REPLY_WAKE.default, "off");
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_REPLY_WAKE, None)),
            Mode::Off
        );
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_REPLY_WAKE, Some("1"))),
            Mode::Off
        );
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_REPLY_WAKE, Some(" Shadow "))),
            Mode::Shadow
        );
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_REPLY_WAKE, Some("ON"))),
            Mode::On
        );
    }

    #[test]
    fn off_and_shadow_wake_as_before_and_on_keeps_a_result_without_a_duty_and_a_card_to_the_owner()
    {
        let shapes = [
            Shape::AskTo,
            Shape::ResultDuty,
            Shape::ResultNoDuty,
            Shape::OpenDuty,
            Shape::CalledNoDuty,
            Shape::NoDuty,
        ];
        for s in shapes {
            assert!(wakes(Mode::Off, s));
            assert!(wakes(Mode::Shadow, s));
            assert_eq!(
                wakes(Mode::On, s),
                matches!(s, Shape::ResultNoDuty | Shape::AskTo)
            );
        }
        for called in [false, true] {
            assert_eq!(Shape::of(false, true, true, called), Shape::ResultDuty);
            assert_eq!(Shape::of(false, true, false, called), Shape::ResultNoDuty);
            assert_eq!(Shape::of(false, false, true, called), Shape::OpenDuty);
        }
        assert_eq!(Shape::of(false, false, false, true), Shape::CalledNoDuty);
        assert_eq!(Shape::of(false, false, false, false), Shape::NoDuty);
        assert_eq!(Shape::CalledNoDuty.name(), "called_no_duty");
    }

    /// 깨움을 받는 쪽 앞으로 선 카드는 의무·부른 적과 상관없이 한 꼴이고, `on` 에서도 남는다 — 본문에 부름이 없으면 이 깨움이 유일한 길이다.
    #[test]
    fn a_card_addressed_to_the_recipient_is_kept_when_on() {
        for result in [false, true] {
            for duty in [false, true] {
                for called in [false, true] {
                    assert_eq!(Shape::of(true, result, duty, called), Shape::AskTo);
                }
            }
        }
        assert_eq!(Shape::AskTo.name(), "ask_to");
        assert!(wakes(Mode::On, Shape::AskTo));
        for kind in [KIND_AGENT_REPLY_WAKE, KIND_AGENT_DM_WAKE] {
            let e = event(&Judged {
                kind,
                owner: "o".into(),
                channel: "c".into(),
                root: None,
                message_id: "m".into(),
                mode: Mode::On,
                trial: false,
                shape: Shape::AskTo,
            });
            assert_eq!(e.value, Some(1));
            assert_eq!(
                e.detail,
                Some(json!({"mode": "on", "shape": "ask_to", "outcome": "kept"}))
            );
        }
    }

    #[test]
    fn the_line_carries_ids_and_branches_only() {
        let j = |mode, shape, trial| Judged {
            kind: KIND_AGENT_REPLY_WAKE,
            owner: "o".into(),
            channel: "c".into(),
            root: Some("r".into()),
            message_id: "m".into(),
            mode,
            trial,
            shape,
        };
        let e = event(&j(Mode::On, Shape::NoDuty, true));
        assert_eq!(e.kind, KIND_AGENT_REPLY_WAKE);
        assert_eq!(e.account_id.as_deref(), Some("o"));
        assert_eq!(e.ref_id.as_deref(), Some("m"));
        assert_eq!(e.value, Some(0));
        assert_eq!(
            e.detail,
            Some(json!({"mode": "on", "shape": "no_duty", "outcome": "dropped", "trial": true}))
        );
        let e = event(&j(Mode::On, Shape::ResultNoDuty, false));
        assert_eq!(e.value, Some(1));
        assert_eq!(
            e.detail,
            Some(json!({"mode": "on", "shape": "result_no_duty", "outcome": "kept"}))
        );
        let e = event(&j(Mode::Shadow, Shape::OpenDuty, false));
        assert_eq!(e.value, Some(1));
        assert_eq!(
            e.detail,
            Some(json!({"mode": "shadow", "shape": "open_duty", "outcome": "woken"}))
        );
    }

    #[test]
    fn the_dm_switch_is_off_by_default_and_its_line_has_its_own_kind() {
        assert_eq!(NO_AGENT_DM_WAKE.default, "off");
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_DM_WAKE, None)),
            Mode::Off
        );
        assert_eq!(
            parse_mode(switches::resolve(&NO_AGENT_DM_WAKE, Some("shadow"))),
            Mode::Shadow
        );
        assert_ne!(KIND_AGENT_DM_WAKE, KIND_AGENT_REPLY_WAKE);
        // 스레드 밖 DM 글 — 스레드 id 없이 적히고, 걷으면 값 0.
        let e = event(&Judged {
            kind: KIND_AGENT_DM_WAKE,
            owner: "p".into(),
            channel: "c".into(),
            root: None,
            message_id: "m".into(),
            mode: Mode::On,
            trial: false,
            shape: Shape::NoDuty,
        });
        assert_eq!(e.kind, KIND_AGENT_DM_WAKE);
        assert_eq!(e.account_id.as_deref(), Some("p"));
        assert_eq!(e.thread_root_id, None);
        assert_eq!(e.value, Some(0));
        assert_eq!(
            e.detail,
            Some(json!({"mode": "on", "shape": "no_duty", "outcome": "dropped"}))
        );
    }

    #[test]
    fn the_duty_read_is_a_single_select() {
        let s = DUTY_SQL.to_lowercase();
        assert!(s.starts_with("select exists"));
        for w in ["insert", "update ", "delete"] {
            assert!(!s.contains(w), "{w}");
        }
        assert!(s.contains("d.lead_account_id = $2::uuid"));
        assert!(s.contains("i.delegate_account_id = $3::uuid"));
        let c = CALLED_SQL.to_lowercase();
        assert!(c.starts_with("select exists"));
        for w in ["insert", "update ", "delete"] {
            assert!(!c.contains(w), "{w}");
        }
        assert!(c.contains("l.delegator_account_id = $2::uuid"));
        assert!(c.contains("l.delegate_account_id = $3::uuid"));
    }
}
