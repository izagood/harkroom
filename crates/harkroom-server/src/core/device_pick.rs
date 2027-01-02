//! 턴이 돌 기기 고르기 — 부르는 쪽이 적은 기기, 스레드의 기기, 에이전트의 기본 기기(migration 355).
//!
//! 고르는 차례(위가 이긴다):
//! 1. 이 부름에 적은 기기(`turn_device_pick`) — 차례 있는 목록이고, 켜져 있는 첫 기기로 간다. 목록 밖으로는 가지 않는다.
//! 2. 스레드의 기기, 3. 에이전트의 기본 기기(`agent_device_pref`) — 꺼져 있으면 다음 차례로 넘어간다.
//! 4. 정한 것이 없으면 먼저 잡는 기기(지금 동작).
//!
//! - 「여기서만」(`only`)은 위 차례보다 먼저다. 부름에 적은 목록도 그 밖으로 못 나간다. 에이전트와 스레드의 「여기서만」 이
//!   서로 다른 기기면 갈 곳이 없다 — 어느 쪽도 고르지 않는다.
//! - 기기가 「켜져 있다」 = 오퍼레이터가 살아 있고([`super::cred_tier::LIVE_SECS`]) 그 에이전트가 돌 수 있다([`super::run_device`]).
//! - 설정을 못 읽으면 제한이 없는 것으로 보지 않는다 — 그 물음에는 내주지 않는다.
//! - 스위치 `HARKROOM_DEVICE_PICK`(기본 꺼짐)과 [`super::run_device`] 가 켜져야 돈다. 꺼져 있으면 정해 둔 기기(`agent_device_pref`)는
//!   읽지 않는다. 부름에 적은 기기(`turn_device_pick`)는 스위치를 내려도 권한과 `run_device` 가 있으면([`holds_ready`]) 예약 훑기와
//!   한도 대기가 계속 읽는다 — 앞서 적은 약속을 지킨다.
//! - 한도에 닿은 턴의 목록은 그 턴을 이을 대기 줄로 옮겨 적는다([`super::quota_wait`]).
//! - 백그라운드 회차도 정해 둔 기기에서만 집는다([`Call::Round`]).
//! - 기기를 옮기는 예약에는 상한이 있다([`Move`]).
//!   `shadow` 는 판정만 하고 측정 줄(`device.pick`)을 남긴다 — 막지 않는다.
use sqlx::PgPool;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// 쓰기 풀이 더 쓰는 권한 — 하나라도 없으면 켜지 않는다. homelab GRANT 와 같아야 한다.
pub const DEVICE_PICK_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_device_pref", "SELECT"),
    ("agent_device_pref", "INSERT"),
    ("agent_device_pref", "UPDATE"),
    ("agent_device_pref", "DELETE"),
    ("turn_device_pick", "SELECT"),
    ("turn_device_pick", "INSERT"),
    ("turn_device_pick", "UPDATE"),
    ("turn_device_pick", "DELETE"),
    ("operator", "SELECT"),
    ("agent_config", "SELECT"),
    ("audit_log", "INSERT"),
    // [`DROP_SQL`] — 정상으로 끝나지 않은 턴의 옮기기를 접는다.
    ("secret_turn_lease", "SELECT"),
    ("agent_wake.canceled_at", "UPDATE"),
    ("message.meta", "UPDATE"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// `main.rs` 가 권한을 본 뒤 한 번 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Shadow,
    On,
}

/// 이 에이전트에게 켜져 있나. 도는 기기를 줄에서 정하는 것이 꺼져 있으면 늘 꺼진 것이다.
pub fn mode(agent: &str) -> Option<Mode> {
    if !READY.load(Ordering::Acquire) || !super::run_device::on() {
        return None;
    }
    match super::switches::read_for(&super::switches::DEVICE_PICK, Some(agent)) {
        "on" => Some(Mode::On),
        "shadow" => Some(Mode::Shadow),
        _ => None,
    }
}

/// 주인이 정해 둔 기기 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pref {
    pub device: String,
    pub only: bool,
}

/// 판정의 재료.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// 이 부름에 적은 기기. 적지 않았으면 `None`.
    pub call: Option<Vec<String>>,
    pub thread: Option<Pref>,
    pub agent: Option<Pref>,
    /// 켜져 있고 이 에이전트가 돌 수 있는 기기.
    pub ready: HashSet<String>,
}

/// 갈 곳이 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nowhere {
    /// 에이전트와 스레드의 「여기서만」 이 서로 다르다.
    Conflict,
    /// 적은 목록에 「여기서만」 의 기기가 없다.
    OutsideOnly,
    /// 갈 수 있는 기기가 모두 꺼져 있다.
    Off,
}

impl Nowhere {
    pub fn code(self) -> &'static str {
        match self {
            Nowhere::Conflict => "device_settings_conflict",
            Nowhere::OutsideOnly => "device_outside_only",
            Nowhere::Off => "devices_off",
        }
    }
}

/// 어디로 가나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// 정한 것이 없다 — 먼저 잡는 기기.
    Anyone,
    Device(String),
    Nowhere(Nowhere),
}

/// 고르기(순수).
pub fn target(f: &Facts) -> Target {
    let only_of = |p: &Option<Pref>| p.as_ref().filter(|p| p.only).map(|p| p.device.clone());
    let only = match (only_of(&f.agent), only_of(&f.thread)) {
        (Some(a), Some(t)) if a != t => return Target::Nowhere(Nowhere::Conflict),
        (a, t) => a.or(t),
    };
    let on = |d: &String| f.ready.contains(d);
    if let Some(list) = &f.call {
        let inside: Vec<&String> = list
            .iter()
            .filter(|d| only.as_ref().is_none_or(|o| o == *d))
            .collect();
        if inside.is_empty() {
            return Target::Nowhere(Nowhere::OutsideOnly);
        }
        return match inside.into_iter().find(|d| on(d)) {
            Some(d) => Target::Device(d.clone()),
            None => Target::Nowhere(Nowhere::Off),
        };
    }
    if let Some(o) = only {
        return if on(&o) {
            Target::Device(o)
        } else {
            Target::Nowhere(Nowhere::Off)
        };
    }
    [&f.thread, &f.agent]
        .into_iter()
        .flatten()
        .find(|p| on(&p.device))
        .map_or(Target::Anyone, |p| Target::Device(p.device.clone()))
}

/// 한 기기가 묻는 자리의 답.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// 막지 않는다. `pinned` 면 이 기기로 정해졌다 — 자격 단계도 이 기기 안에서만 센다.
    Go { pinned: bool },
    /// 이 기기가 아니다.
    NotHere,
}

impl Gate {
    pub fn go(self) -> bool {
        self != Gate::NotHere
    }
    pub fn pinned(self) -> bool {
        self == Gate::Go { pinned: true }
    }
}

/// 답(순수). `me` 는 기기 id([`DEVICE_OF_SQL`]).
pub fn gate_of(t: &Target, me: Option<&str>) -> Gate {
    match t {
        Target::Anyone => Gate::Go { pinned: false },
        Target::Device(d) if me == Some(d.as_str()) => Gate::Go { pinned: true },
        _ => Gate::NotHere,
    }
}

/// 오퍼레이터 등록 → 기기. 다시 등록한 기기는 맨 처음 등록의 id 다(339).
const DEVICE_OF_SQL: &str =
    "select coalesce(first_operator_id, id)::text from operator where id = $1::uuid";

/// 정해 둔 기기 — 지금 주인이 정한 줄만.
const PREFS_SQL: &str = "select p.thread_root_id is not null, p.device_id::text, p.only_here from agent_device_pref p \
       join agent_config g on g.account_id = p.agent_id and g.owner_account_id = p.set_by \
      where p.agent_id = $1::uuid and (p.thread_root_id is null or p.thread_root_id = $2::uuid)";

/// 이 부름에 적은 기기. 주인이 바뀌었으면 빈 목록이다 — 제한이 없는 것이 아니라 갈 곳이 없는 것이다.
const CALL_SQL: &str = "select case when g.owner_account_id = p.owner_id then p.devices::text[] else '{}'::text[] end \
       from turn_device_pick p left join agent_config g on g.account_id = p.agent_id \
      where p.agent_id = $1::uuid and p.message_id = $2::uuid";

/// 이 스레드에서 아직 닫히지 않은 부름들이 적은 기기(적지 않은 부름은 빈 칸). 부른 글을 모르는 물음이 쓴다.
const WAITING_SQL: &str = "select distinct case when p.message_id is null then null \
              when g.owner_account_id = p.owner_id then p.devices::text[] else '{}'::text[] end \
       from wake w join message m on m.id = w.message_id \
       left join turn_device_pick p on p.agent_id = w.account_id and p.message_id = w.message_id \
       left join agent_config g on g.account_id = w.account_id \
      where w.account_id = $1::uuid and w.state in ('pending', 'delivered') \
        and coalesce(m.thread_root_id, m.id) = $2::uuid";

/// 주인의 기기 — (등록, 기기, 이름, 켜져 있나). 거둔 등록은 없다.
const MINE_SQL: &str = "select o.id::text, coalesce(o.first_operator_id, o.id)::text, \
            coalesce(nullif(o.label, ''), o.name), \
            coalesce(o.last_seen_at > now() - make_interval(secs => $2), false) \
       from operator o \
       join agent_config g on g.account_id = $1::uuid and g.owner_account_id = o.owner_account_id \
      where o.revoked_at is null order by o.created_at, o.id";

/// 이 에이전트가 돌 수 있는 주인의 기기 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub live: bool,
}

/// 주인의 기기 하나 — 이 에이전트가 돌 수 없는 것도 든다. 주인의 화면만 읽는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mine {
    /// 지금 등록의 id.
    pub operator: String,
    pub device: Device,
    /// 쓸 연결이 있어 이 에이전트가 돌 수 있나.
    pub usable: bool,
}

impl Mine {
    /// 지금 이 기기에서 시작할 수 있나.
    pub fn open(&self) -> bool {
        self.usable && self.device.live
    }

    /// 화면에 보낼 칸. 돌 수 없으면 까닭을 싣는다.
    pub fn view(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "id": self.device.id,
            "operatorId": self.operator,
            "name": self.device.name,
            "live": self.device.live,
            "usable": self.usable,
        });
        if !self.usable {
            v["why"] = "no_connection".into();
        }
        v
    }
}

/// 이 에이전트가 돌 수 있는 기기([`super::run_device`]). 꺼져 있는 기기도 든다.
pub async fn devices(c: &mut sqlx::PgConnection, agent: &str) -> Result<Vec<Device>, sqlx::Error> {
    Ok(mine(c, agent)
        .await?
        .into_iter()
        .filter(|m| m.usable)
        .map(|m| m.device)
        .collect())
}

/// 주인의 기기 모두.
pub async fn mine(c: &mut sqlx::PgConnection, agent: &str) -> Result<Vec<Mine>, sqlx::Error> {
    let mine: Vec<(String, String, String, bool)> = sqlx::query_as(MINE_SQL)
        .bind(agent)
        .bind(super::cred_tier::LIVE_SECS as f64)
        .fetch_all(&mut *c)
        .await?;
    let runs: Vec<(String, String)> = sqlx::query_as(super::run_device::DEVICES_SQL)
        .bind([agent.to_owned()])
        .fetch_all(&mut *c)
        .await?;
    let runs: HashSet<String> = runs.into_iter().map(|r| r.1).collect();
    Ok(mine
        .into_iter()
        .map(|(operator, id, name, live)| Mine {
            usable: runs.contains(&operator),
            operator,
            device: Device { id, name, live },
        })
        .collect())
}

/// 부름 — 어느 글의 것인지 아는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call<'a> {
    Message(&'a str),
    /// 모른다 — 이 스레드에서 기다리는 부름 가운데 하나라도 이 기기로 가면 된다.
    Waiting,
    /// 백그라운드 회차 — 아직 글도 스레드도 없다. 에이전트의 기본 기기만 본다.
    Round,
}

/// 재료를 읽는다 — 부름마다 한 벌. 정한 것이 하나도 없으면 기기 셈은 하지 않는다.
async fn facts(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    call: Call<'_>,
) -> Result<Vec<Facts>, sqlx::Error> {
    let mut calls: Vec<Option<Vec<String>>> = match call {
        Call::Message(m) => vec![
            sqlx::query_scalar(CALL_SQL)
                .bind(agent)
                .bind(m)
                .fetch_optional(&mut *c)
                .await?,
        ],
        Call::Waiting => {
            sqlx::query_scalar(WAITING_SQL)
                .bind(agent)
                .bind(thread)
                .fetch_all(&mut *c)
                .await?
        }
        Call::Round => vec![],
    };
    if calls.is_empty() {
        calls.push(None);
    }
    let base = prefs(c, agent, (call != Call::Round).then_some(thread)).await?;
    let asked = base.thread.is_some() || base.agent.is_some() || calls.iter().any(Option::is_some);
    let ready = if asked {
        ready(c, agent).await?
    } else {
        HashSet::new()
    };
    Ok(calls
        .into_iter()
        .map(|call| Facts {
            call,
            ready: ready.clone(),
            ..base.clone()
        })
        .collect())
}

/// 이 부름이 지금 갈 곳 — `message` 가 없으면 정해 둔 기기만 본다. 스위치는 보지 않는다.
pub async fn target_of(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    message: Option<&str>,
) -> Result<Target, sqlx::Error> {
    let f = match message {
        Some(m) => facts(c, agent, thread, Call::Message(m)).await?.pop(),
        None => {
            let base = prefs(c, agent, Some(thread)).await?;
            let ready = ready(c, agent).await?;
            Some(Facts { ready, ..base })
        }
    };
    Ok(f.as_ref().map_or(Target::Nowhere(Nowhere::Off), target))
}

async fn ready(c: &mut sqlx::PgConnection, agent: &str) -> Result<HashSet<String>, sqlx::Error> {
    let all = devices(c, agent).await?;
    Ok(all.into_iter().filter(|d| d.live).map(|d| d.id).collect())
}

/// 주인이 정해 둔 기기만 채운 재료.
pub async fn prefs(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: Option<&str>,
) -> Result<Facts, sqlx::Error> {
    let rows: Vec<(bool, String, bool)> = sqlx::query_as(PREFS_SQL)
        .bind(agent)
        .bind(thread)
        .fetch_all(&mut *c)
        .await?;
    let mut f = Facts::default();
    for (in_thread, device, only) in rows {
        let slot = if in_thread {
            &mut f.thread
        } else {
            &mut f.agent
        };
        *slot = Some(Pref { device, only });
    }
    Ok(f)
}

/// 묻는 자리 — 측정 줄의 이름이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    WakeSend,
    WorkClaim,
    ThreadClaim,
    InboxPoll,
    Lease,
    Round,
}

impl Place {
    fn tag(self) -> &'static str {
        match self {
            Place::WakeSend => "wake_send",
            Place::WorkClaim => "work_claim",
            Place::ThreadClaim => "thread_claim",
            Place::InboxPoll => "inbox_poll",
            Place::Lease => "lease",
            Place::Round => "round",
        }
    }
}

/// 이 기기가 이 부름을 받아도 되나. 꺼져 있으면 아무것도 읽지 않는다. `shadow` 면 적기만 하고 막지 않는다.
/// `on` 에서 읽기 오류는 그대로 올린다 — 부르는 쪽은 내주지 않는다.
pub async fn gate(
    c: &mut sqlx::PgConnection,
    place: Place,
    agent: &str,
    thread: &str,
    call: Call<'_>,
    operator: &str,
) -> Result<Gate, sqlx::Error> {
    const FREE: Gate = Gate::Go { pinned: false };
    let Some(mode) = mode(agent) else {
        return Ok(FREE);
    };
    match (mode, read_gate(c, agent, thread, call, operator).await) {
        (Mode::On, Err(e)) => Err(e),
        (Mode::Shadow, Err(e)) => {
            eprintln!(
                "device pick shadow read failed ({})",
                crate::db_trace::kind(&e)
            );
            Ok(FREE)
        }
        (m, Ok(g)) => {
            if g != FREE {
                note(m, place, agent, thread, operator, g);
            }
            Ok(if m == Mode::On { g } else { FREE })
        }
    }
}

/// 여러 부름의 답을 하나로(순수) — 하나라도 이 기기로 가면 된다. 간다는 부름이 모두 이 기기로 정해진 것일 때만 `pinned` 다.
pub fn any_of(gates: &[Gate]) -> Gate {
    let go: Vec<&Gate> = gates.iter().filter(|g| g.go()).collect();
    if go.is_empty() {
        Gate::NotHere
    } else {
        Gate::Go {
            pinned: go.iter().all(|g| g.pinned()),
        }
    }
}

async fn read_gate(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    call: Call<'_>,
    operator: &str,
) -> Result<Gate, sqlx::Error> {
    use sqlx::Connection as _;
    // 부르는 쪽 tx 안일 수 있다 — 저장점에서 읽어 실패가 그 tx 를 깨뜨리지 않게 한다.
    let mut sp = c.begin().await?;
    let targets: Vec<Target> = facts(&mut sp, agent, thread, call)
        .await?
        .iter()
        .map(target)
        .collect();
    let me: Option<String> = if targets.iter().any(|t| matches!(t, Target::Device(_))) {
        sqlx::query_scalar(DEVICE_OF_SQL)
            .bind(operator)
            .fetch_optional(&mut *sp)
            .await?
    } else {
        None
    };
    sp.commit().await?;
    let gates: Vec<Gate> = targets.iter().map(|t| gate_of(t, me.as_deref())).collect();
    Ok(any_of(&gates))
}

/// 측정 줄의 이름. `detail` 은 `place`·`mode`·`result`(`here`·`not_here`)다 — 기기 이름은 싣지 않는다.
pub const KIND: &str = "device.pick";

fn note(mode: Mode, place: Place, agent: &str, thread: &str, operator: &str, g: Gate) {
    let result = if g.go() { "here" } else { "not_here" };
    let tag = place.tag();
    // 같은 물음은 폴마다 되풀이된다 — (자리, 에이전트, 스레드, 기기, 답)마다 간격에 한 번.
    if !super::measure::due(
        format!("{KIND}:{tag}:{agent}:{thread}:{operator}:{result}"),
        super::measure::V10_NOTE_EVERY,
    ) {
        return;
    }
    super::measure::record(super::measure::Event {
        kind: KIND,
        account_id: Some(agent.to_owned()),
        channel_id: None,
        thread_root_id: (!thread.is_empty()).then(|| thread.to_owned()),
        ref_id: Some(operator.to_owned()),
        value: None,
        detail: Some(serde_json::json!({
            "place": tag,
            "mode": if mode == Mode::On { "on" } else { "shadow" },
            "result": result,
        })),
    });
}

/// 기동 답이 이 기기 안에서만 단계를 세나 — 아직 부른 글을 모른다.
pub async fn pinned(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    operator: &str,
) -> Result<bool, sqlx::Error> {
    if mode(agent) != Some(Mode::On) {
        return Ok(false);
    }
    Ok(read_gate(c, agent, thread, Call::Waiting, operator)
        .await?
        .pinned())
}

/// 임대의 고르기가 이 기기 안에서만 단계를 세나 — 부른 글은 임대에서 읽는다. 못 읽으면 지금처럼 모든 기기를 센다(기다림 쪽).
pub async fn pinned_lease(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    lease: &str,
    operator: &str,
) -> bool {
    use sqlx::Connection as _;
    if mode(agent) != Some(Mode::On) {
        return false;
    }
    let read = async {
        let mut sp = c.begin().await?;
        let cause: Option<String> = sqlx::query_scalar(
            "select cause_message_id::text from secret_turn_lease where id = $1::uuid",
        )
        .bind(lease)
        .fetch_one(&mut *sp)
        .await?;
        let g = match cause.as_deref() {
            Some(m) => read_gate(&mut sp, agent, thread, Call::Message(m), operator).await?,
            None => Gate::NotHere,
        };
        sp.commit().await?;
        Ok::<_, sqlx::Error>(g.pinned())
    };
    read.await.unwrap_or_else(|e| {
        eprintln!(
            "device pick lease read failed ({})",
            crate::db_trace::kind(&e)
        );
        false
    })
}

/// 이 부름의 임대를 이 기기에 내도 되나. 못 읽으면 아니다.
pub async fn lease_here(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    message: &str,
    operator: &str,
) -> bool {
    match gate(
        c,
        Place::Lease,
        agent,
        thread,
        Call::Message(message),
        operator,
    )
    .await
    {
        Ok(g) => g.go(),
        Err(e) => {
            eprintln!(
                "device pick lease gate failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    }
}

/// 임대 거절의 재료 — 러너가 아는 `lease_used` + `heldElsewhere` 로 나간다. 러너는 실패 글 없이 물러나 다시 묻는다.
pub fn refused() -> super::claim_basis::Refused {
    super::claim_basis::Refused {
        reason: "device_pick",
        other_live: true,
        pool: None,
        trial: false,
    }
}

/// 스레드 잡기 — 이미 쥔 잡기의 하트비트는 막지 않는다(부르는 쪽이 `holds` 로 준다). 못 읽으면 잡지 않는다.
pub async fn claim_gate(
    pool: &PgPool,
    agent: &str,
    thread: &str,
    message: Option<&str>,
    operator: &str,
) -> Gate {
    let read = async {
        let mut c = pool.acquire().await?;
        let call = message.map_or(Call::Waiting, Call::Message);
        gate(&mut c, Place::ThreadClaim, agent, thread, call, operator).await
    };
    read.await.unwrap_or_else(|e| {
        eprintln!(
            "device pick claim gate failed ({})",
            crate::db_trace::kind(&e)
        );
        Gate::NotHere
    })
}

/// 오퍼레이터를 모르는 물음의 기기 — 어느 기기와도 같지 않다.
const NO_DEVICE: &str = "00000000-0000-0000-0000-000000000000";

/// 백그라운드 회차를 이 기기가 집어도 되나 — 그 회차의 임대가 볼 답과 같다. 못 읽으면 집지 않는다.
pub async fn round_here(pool: &PgPool, agent: &str, operator: Option<&str>) -> bool {
    if mode(agent).is_none() {
        return true;
    }
    let read = async {
        let mut c = pool.acquire().await?;
        let op = operator.unwrap_or(NO_DEVICE);
        gate(&mut c, Place::Round, agent, "", Call::Round, op).await
    };
    match read.await {
        Ok(g) => g.go(),
        Err(e) => {
            eprintln!(
                "device pick round gate failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    }
}

/// 폴이 이 기기에 보일 글인가 — 글 id 마다. 못 읽은 글은 보이지 않는다. 오퍼레이터를 모르면 정한 기기가 있는 부름은 보이지 않는다.
pub async fn poll_hidden(
    pool: &PgPool,
    agent: &str,
    messages: &[String],
    operator: Option<&str>,
) -> Result<HashSet<String>, sqlx::Error> {
    let mut hidden = HashSet::new();
    if mode(agent).is_none() || messages.is_empty() {
        return Ok(hidden);
    }
    let mut c = pool.acquire().await?;
    let roots: Vec<(String, String)> = sqlx::query_as(
        "select id::text, coalesce(thread_root_id, id)::text from message where id = any($1::text[]::uuid[])",
    )
    .bind(messages)
    .fetch_all(&mut *c)
    .await?;
    for (id, root) in roots {
        let g = gate(
            &mut c,
            Place::InboxPoll,
            agent,
            &root,
            Call::Message(&id),
            operator.unwrap_or(NO_DEVICE),
        )
        .await?;
        if !g.go() {
            hidden.insert(id);
        }
    }
    Ok(hidden)
}

/// 기기를 적을 수 없는 까닭. 없는 기기·남의 기기·돌 수 없는 기기는 한 코드다 — 어느 것인지 알려 주지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotOwner,
    Unavailable,
    Nowhere(Nowhere),
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NotOwner => "device_owner_only",
            Refusal::Unavailable => "device_unavailable",
            Refusal::Nowhere(n) => n.code(),
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Refusal::NotOwner => {
                "devices can be picked only in a turn the owner of the called agent asked for"
            }
            Refusal::Unavailable => {
                "one of these devices cannot run this agent; call device.list to see the devices"
            }
            Refusal::Nowhere(Nowhere::Conflict) => {
                "the agent and this thread are each fixed to a different device; the owner has to change one"
            }
            Refusal::Nowhere(Nowhere::OutsideOnly) => {
                "this agent or thread is fixed to one device, and it is not in the list"
            }
            Refusal::Nowhere(Nowhere::Off) => "every device it could go to is off",
        }
    }
}

/// 이 턴을 시킨 사람이 `target` 의 주인인가 — 맞으면 그 주인. 시킨 사람을 모르면 아니다.
pub async fn owner_asked(
    pool: &PgPool,
    me: &str,
    cause: Option<&str>,
    target: &str,
) -> Result<Option<String>, sqlx::Error> {
    use super::principal_read::Asker;
    let people = match super::principal_read::asker(pool, me, cause).await? {
        Asker::Owner => super::owner_memory::owner(pool, me)
            .await
            .into_iter()
            .collect(),
        Asker::Others(p) => p,
        Asker::Unknown(_) => vec![],
    };
    let owner = super::owner_memory::owner(pool, target).await;
    Ok(owner.filter(|o| !people.is_empty() && people.iter().all(|p| p == o)))
}

/// 도구 인자의 `devices` — 없으면 `Ok(None)`. 기기 id 1~16개의 차례 있는 목록이다.
pub fn parse_list(args: &serde_json::Value) -> Result<Option<Vec<String>>, &'static str> {
    const SHAPE: &str = "devices must be a list of 1 to 16 device ids";
    let Some(v) = args.get("devices") else {
        return Ok(None);
    };
    let list = v
        .as_array()
        .filter(|l| (1..=16).contains(&l.len()))
        .ok_or(SHAPE)?;
    list.iter()
        .map(|d| {
            d.as_str()
                .filter(|s| crate::lists::is_zod_uuid(s))
                .map(str::to_lowercase)
        })
        .collect::<Option<Vec<_>>>()
        .map(Some)
        .ok_or(SHAPE)
}

/// 누가 어느 기기를 골랐나 — 감사 한 줄. `target` 은 도는 에이전트다.
pub async fn audit_pick(
    pool: &PgPool,
    me: &crate::auth::Account,
    target: &str,
    owner: &str,
    message: &str,
    devices: &[String],
    tool: &str,
) {
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "device.pick",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(target),
            ip: None,
            detail: serde_json::json!({
                "devices": devices, "messageId": message, "askedBy": owner, "tool": tool,
            }),
        },
    )
    .await;
}

/// 적은 목록을 본다 — 적어도 되면 기기 id 로 돌려준다.
pub async fn check(
    pool: &PgPool,
    agent: &str,
    thread: Option<&str>,
    list: &[String],
) -> Result<Result<Vec<String>, Refusal>, sqlx::Error> {
    let mut c = pool.acquire().await?;
    let all = devices(&mut c, agent).await?;
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for d in list {
        let d = d.to_lowercase();
        if !all.iter().any(|x| x.id == d) {
            return Ok(Err(Refusal::Unavailable));
        }
        if !out.contains(&d) {
            out.push(d);
        }
    }
    let f = Facts {
        call: Some(out.clone()),
        ready: all.into_iter().filter(|d| d.live).map(|d| d.id).collect(),
        ..prefs(&mut c, agent, thread).await?
    };
    Ok(match target(&f) {
        // 모두 꺼져 있으면 켜질 때까지 기다린다.
        Target::Nowhere(Nowhere::Off) if super::device_wait::ready() => Ok(out),
        Target::Nowhere(n) => Err(Refusal::Nowhere(n)),
        _ => Ok(out),
    })
}

/// 부름이 갈 기기를 적는다 — 그 부름의 글과 같은 tx 에서 부른다.
pub async fn write(
    c: &mut sqlx::PgConnection,
    agent: &str,
    message: &str,
    devices: &[String],
    owner: &str,
    by: &str,
    hold_lease: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into turn_device_pick (agent_id, message_id, devices, owner_id, picked_by, hold_lease_id) \
         values ($1::uuid, $2::uuid, $3::text[]::uuid[], $4::uuid, $5::uuid, $6::uuid)",
    )
    .bind(agent)
    .bind(message)
    .bind(devices)
    .bind(owner)
    .bind(by)
    .bind(hold_lease)
    .execute(c)
    .await
    .map(|_| ())
}

/// 글을 올리는 tx 에 끼우는 적기 — 못 적으면 글도 서지 않는다.
#[derive(Debug)]
pub struct OnPost<'a> {
    pub agent: &'a str,
    pub devices: &'a [String],
    pub owner: &'a str,
    pub by: &'a str,
    /// 선 글의 id — 감사 줄이 읽는다.
    pub posted: std::sync::OnceLock<String>,
}

impl super::msg_post::BeforeCommit for OnPost<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _notified: &'a HashSet<String>,
    ) -> super::msg_post::BeforeCommitFuture<'a> {
        Box::pin(async move {
            write(
                tx,
                self.agent,
                message_id,
                self.devices,
                self.owner,
                self.by,
                None,
            )
            .await?;
            let _ = self.posted.set(message_id.to_owned());
            Ok(None)
        })
    }
}

/// 부름 하나에 적힌 기기 목록 — 그 부름을 이을 글로 옮겨 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    devices: Vec<String>,
    owner: String,
    by: String,
}

/// 이 부름에 적힌 목록. 부름을 모르는데 이 스레드에서 기다리는 부름에 목록이 있으면 어느 것인지 가릴 수 없어 `Err` 다.
pub async fn written(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    call: Option<&str>,
) -> Result<Option<Written>, sqlx::Error> {
    if !holds_ready() {
        return Ok(None);
    }
    let Some(call) = call else {
        let waiting: Vec<Option<Vec<String>>> = sqlx::query_scalar(WAITING_SQL)
            .bind(agent)
            .bind(thread)
            .fetch_all(c)
            .await?;
        return if waiting.iter().any(Option::is_some) {
            Err(sqlx::Error::Protocol(
                "the call whose devices to carry is not known".into(),
            ))
        } else {
            Ok(None)
        };
    };
    let row: Option<(Vec<String>, String, String)> = sqlx::query_as(
        "select devices::text[], owner_id::text, picked_by::text from turn_device_pick \
          where agent_id = $1::uuid and message_id = $2::uuid",
    )
    .bind(agent)
    .bind(call)
    .fetch_optional(c)
    .await?;
    Ok(row.map(|(devices, owner, by)| Written { devices, owner, by }))
}

impl Written {
    /// 이 목록을 글 `message` 의 부름에 적는다 — 그 글과 같은 tx 에서 부른다. 못 적으면 글도 서지 않는다.
    pub async fn carry_to(
        &self,
        c: &mut sqlx::PgConnection,
        agent: &str,
        message: &str,
    ) -> Result<(), sqlx::Error> {
        write(
            c,
            agent,
            message,
            &self.devices,
            &self.owner,
            &self.by,
            None,
        )
        .await
    }
}

/// 걸려 있는 한도 대기 줄에 기댈 수 있나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lean {
    /// 걸린 줄이 모두 같은 목록이다(없음 포함) — 기기는 가리지 않는다.
    Any,
    /// 이 줄에만 — 목록도 일도 같다.
    Line(String),
    /// 기댈 줄이 없다 — 따로 세운다.
    Own,
}

/// 줄마다 (글, 목록이 같나, 일이 같나) → 어디에 기대나(순수).
pub fn lean_of(lines: Vec<(String, bool, bool)>) -> Lean {
    if lines.iter().all(|l| l.1) {
        return Lean::Any;
    }
    lines
        .into_iter()
        .find(|l| l.1 && l.2)
        .map_or(Lean::Own, |l| Lean::Line(l.0))
}

/// 목록이 다른 부름은 대기 줄을 나눠 쓰지 않는다 — 한 줄이 깨우는 턴은 기기 하나에서 돈다.
pub async fn lean(
    c: &mut sqlx::PgConnection,
    agent: &str,
    thread: &str,
    mine: Option<&Written>,
    work: Option<&str>,
) -> Result<Lean, sqlx::Error> {
    if !holds_ready() {
        return Ok(Lean::Any);
    }
    let lines = sqlx::query_as(
        "select m.id::text, p.devices is not distinct from $3::text[]::uuid[] \
                and p.owner_id is not distinct from $4::uuid, \
                k.auth_work_id is not distinct from $5::uuid \
           from agent_wake k join message m on m.id = k.message_id \
           left join turn_device_pick p on p.agent_id = k.account_id and p.message_id = m.id \
          where k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
            and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait' \
          order by k.wake_at",
    )
    .bind(agent)
    .bind(thread)
    .bind(mine.map(|w| w.devices.as_slice()))
    .bind(mine.map(|w| w.owner.as_str()))
    .bind(work)
    .fetch_all(c)
    .await?;
    Ok(lean_of(lines))
}

/// 주인의 마지막 글 뒤로 한 스레드에서 이어 옮길 수 있는 수.
pub const MOVES_PER_THREAD: i64 = 5;
/// 에이전트 하나가 한 시간에 옮길 수 있는 수 — 스레드를 가리지 않는다.
pub const MOVES_PER_HOUR: i64 = 20;
pub const MOVE_LIMIT_CODE: &str = "device_move_limit";

/// (스레드에서 주인의 마지막 글 뒤로 옮긴 수, 한 시간 안에 옮긴 수). `$1` 에이전트, `$2` 스레드, `$3` 주인.
const MOVES_SQL: &str = "select count(*) filter (where coalesce(m.thread_root_id, m.id) = $2::uuid and p.created_at > coalesce( \
              (select max(h.created_at) from message h where (h.id = $2::uuid or h.thread_root_id = $2::uuid) \
                  and h.author_id = $3::uuid and h.kind = 'user'), '-infinity')), \
            count(*) filter (where p.created_at > now() - interval '1 hour') \
       from turn_device_pick p join message m on m.id = p.message_id \
      where p.agent_id = $1::uuid and p.picked_by = $1::uuid and m.author_id = $1::uuid \
        and jsonb_typeof(m.meta->'wake') = 'object' and not (m.meta->'wake' ? 'quotaWait')";

/// 기기를 옮기는 예약 — 대기 줄과 같은 tx 에서 상한을 보고 기기를 적는다. 상한에 닿았으면 줄도 서지 않는다.
#[derive(Debug)]
pub struct Move {
    pub agent: String,
    pub thread: String,
    pub devices: Vec<String>,
    pub owner: String,
    /// 지금 도는 턴의 임대. 이것이 정상으로 끝나야 예약이 울린다.
    pub lease: String,
}

impl super::msg_post::BeforeCommit for Move {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _notified: &'a HashSet<String>,
    ) -> super::msg_post::BeforeCommitFuture<'a> {
        Box::pin(async move {
            // 나란히 건 예약도 하나씩 센다.
            sqlx::query("select pg_advisory_xact_lock(hashtextextended('device_move:' || $1, 0))")
                .bind(&self.agent)
                .execute(&mut **tx)
                .await?;
            let (here, hour): (i64, i64) = sqlx::query_as(MOVES_SQL)
                .bind(&self.agent)
                .bind(&self.thread)
                .bind(&self.owner)
                .fetch_one(&mut **tx)
                .await?;
            if here >= MOVES_PER_THREAD || hour >= MOVES_PER_HOUR {
                return Ok(Some(super::msg_post::Rejection {
                    status: 409,
                    code: MOVE_LIMIT_CODE.into(),
                    message: format!(
                        "too many device moves: at most {MOVES_PER_THREAD} in a thread after the owner's last message and {MOVES_PER_HOUR} an hour; go on here, or wait for the owner to write in this thread"
                    ),
                }));
            }
            write(
                tx,
                &self.agent,
                message_id,
                &self.devices,
                &self.owner,
                &self.agent,
                Some(&self.lease),
            )
            .await?;
            Ok(None)
        })
    }
}

/// 옮기는 예약이 기다리는 임대를 볼 채비가 됐나 — 스위치를 내려도 앞서 건 예약의 약속은 지킨다.
pub fn holds_ready() -> bool {
    READY.load(Ordering::Acquire) && super::run_device::on()
}

/// 지금 도는 이 턴의 임대 — 옮기는 예약이 이것이 끝나기를 기다린다.
pub async fn running_lease(
    c: &mut sqlx::PgConnection,
    agent: &str,
    cause: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "select id::text from secret_turn_lease where agent_id = $1::uuid and cause_message_id = $2::uuid \
           and ended_at is null and expires_at > now() order by created_at desc limit 1",
    )
    .bind(agent)
    .bind(cause)
    .fetch_optional(c)
    .await
}

/// 턴이 정상으로 끝났다 — 이 임대를 기다리던 예약을 놓아 준다. 다음 예약 훑기가 울린다.
pub async fn lease_ended(pool: &PgPool, lease: &str, agent: &str) {
    if !holds_ready() {
        return;
    }
    let done = sqlx::query(
        "update turn_device_pick set hold_lease_id = null where hold_lease_id = $1::uuid and agent_id = $2::uuid",
    )
    .bind(lease)
    .bind(agent)
    .execute(pool)
    .await;
    if let Err(e) = done {
        eprintln!("device move not released ({})", crate::db_trace::kind(&e));
    }
}

/// 정상으로 끝나지 않은 턴의 옮기기를 접는다 — 연결이 끊기거나 임대가 만료된 턴은 저절로 옮기지 않는다. 대기 줄에 닫힌 시각을 적는다.
/// 끝난 임대는 2분을 기다린다(정상 끝이 [`lease_ended`] 로 놓아 줄 틈).
pub const DROP_SQL: &str = "with gone as ( \
       update turn_device_pick p set hold_lease_id = null from secret_turn_lease l \
        where l.id = p.hold_lease_id \
          and (l.ended_at < now() - interval '2 minutes' or (l.ended_at is null and l.expires_at < now())) \
       returning p.message_id \
     ), shut as ( \
       update agent_wake w set canceled_at = now() from gone \
        where w.message_id = gone.message_id and w.fired_at is null and w.canceled_at is null \
       returning w.message_id \
     ) \
     update message m set meta = jsonb_set(m.meta, '{wake,canceledAt}', \
         to_jsonb(to_char(now() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))) \
       from shut where m.id = shut.message_id and jsonb_typeof(m.meta->'wake') = 'object'";

/// 정한 기기를 바꾼다 — 주인이 아니면 `false`. `pick` 이 없으면 거둔다. `thread` 가 없으면 에이전트의 기본 기기다.
/// 그 사이 주인이 바뀌면 적힌 줄의 `set_by` 가 지금 주인이 아니라서 쓰이지 않는다([`PREFS_SQL`]) — 주인 줄을 잠그지 않는다.
pub async fn set_pref(
    pool: &PgPool,
    owner: &str,
    agent: &str,
    thread: Option<&str>,
    pick: Option<&Pref>,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mine: Option<bool> = sqlx::query_scalar(
        "select owner_account_id = $2::uuid from agent_config where account_id = $1::uuid",
    )
    .bind(agent)
    .bind(owner)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if mine != Some(true) {
        return Ok(false);
    }
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('device_pref:' || $1, 0))")
        .bind(agent)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "delete from agent_device_pref where agent_id = $1::uuid and thread_root_id is not distinct from $2::uuid",
    )
    .bind(agent)
    .bind(thread)
    .execute(&mut *tx)
    .await?;
    if let Some(p) = pick {
        sqlx::query(
            "insert into agent_device_pref (agent_id, thread_root_id, device_id, only_here, set_by) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid)",
        )
        .bind(agent)
        .bind(thread)
        .bind(&p.device)
        .bind(p.only)
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// 글에 넣을 기기 이름(순수) — 꼬리표·멘션·줄바꿈으로 읽힐 글자를 뺀다.
pub fn plain_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '@' | '`' | '[' | ']'))
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pref(d: &str, only: bool) -> Option<Pref> {
        Some(Pref {
            device: d.into(),
            only,
        })
    }

    fn facts(
        call: Option<&[&str]>,
        thread: Option<Pref>,
        agent: Option<Pref>,
        ready: &[&str],
    ) -> Facts {
        Facts {
            call: call.map(|l| l.iter().map(|s| s.to_string()).collect()),
            thread,
            agent,
            ready: ready.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn dev(d: &str) -> Target {
        Target::Device(d.into())
    }

    #[test]
    fn the_call_comes_first_then_thread_then_agent_then_anyone() {
        let (t, a) = (pref("t", false), pref("a", false));
        let all = &["a", "b", "c", "t"][..];
        let f = |call, t: &Option<Pref>, a: &Option<Pref>, r| {
            target(&facts(call, t.clone(), a.clone(), r))
        };
        assert_eq!(f(Some(&["c", "b"]), &t, &a, all), dev("c"));
        assert_eq!(f(None, &t, &a, all), dev("t"));
        assert_eq!(f(None, &None, &a, all), dev("a"));
        assert_eq!(f(None, &None, &None, all), Target::Anyone);
        // 꺼진 기기는 다음 차례로 넘긴다.
        assert_eq!(f(None, &t, &a, &["a", "b"]), dev("a"));
        assert_eq!(f(None, &t, &a, &["b"]), Target::Anyone);
    }

    #[test]
    fn a_written_list_is_ordered_and_never_left() {
        assert_eq!(
            target(&facts(Some(&["a", "b"]), None, None, &["b", "c"])),
            dev("b")
        );
        assert_eq!(
            target(&facts(Some(&["a", "b"]), None, None, &["c"])),
            Target::Nowhere(Nowhere::Off)
        );
        // 읽을 수 없게 된 목록은 제한 없음이 아니다.
        assert!(matches!(
            target(&facts(Some(&[]), None, None, &["c"])),
            Target::Nowhere(_)
        ));
    }

    #[test]
    fn only_here_binds_the_call_and_never_falls_through() {
        let only = pref("a", true);
        let t = |call, ready| target(&facts(call, None, only.clone(), ready));
        assert_eq!(t(Some(&["b", "a"]), &["a", "b"]), dev("a"));
        assert_eq!(
            t(Some(&["b"]), &["a", "b"]),
            Target::Nowhere(Nowhere::OutsideOnly)
        );
        assert_eq!(t(None, &["b"]), Target::Nowhere(Nowhere::Off));
        // 스레드의 기기가 달라도 「여기서만」 이 먼저다.
        let f = facts(None, pref("b", false), only.clone(), &["a", "b"]);
        assert_eq!(target(&f), dev("a"));
        let f = facts(None, pref("b", true), only.clone(), &["a", "b"]);
        assert_eq!(target(&f), Target::Nowhere(Nowhere::Conflict));
    }

    #[test]
    fn only_the_target_device_gets_it() {
        assert_eq!(gate_of(&Target::Anyone, None), Gate::Go { pinned: false });
        assert_eq!(gate_of(&dev("a"), Some("a")), Gate::Go { pinned: true });
        assert_eq!(gate_of(&dev("a"), Some("b")), Gate::NotHere);
        assert_eq!(gate_of(&dev("a"), None), Gate::NotHere);
        assert_eq!(
            gate_of(&Target::Nowhere(Nowhere::Off), Some("a")),
            Gate::NotHere
        );
    }

    #[test]
    fn several_waiting_calls_admit_a_device_when_one_does() {
        let (free, here) = (Gate::Go { pinned: false }, Gate::Go { pinned: true });
        assert_eq!(any_of(&[Gate::NotHere, here]), here);
        assert_eq!(any_of(&[free, here]), free);
        assert_eq!(any_of(&[Gate::NotHere]), Gate::NotHere);
    }

    #[test]
    fn the_lease_refusal_is_the_one_runners_already_know() {
        let v = super::super::turn_lease_routes::no_claim_body(&refused());
        assert_eq!(v["error"]["code"], "lease_used");
        assert_eq!(v["heldElsewhere"], true);
    }

    /// 이 기기로 정해진 턴은 단계를 이 기기 안에서만 센다 — 문장마다 `live` 한 곳만 좁힌다.
    #[test]
    fn a_pinned_turn_counts_only_its_own_device() {
        use super::super::cred_tier::{TIER_SQL, TIER_SQL_KEY_RUN, TIER_SQL_MULTI, pinned_text};
        for sql in [TIER_SQL, TIER_SQL_KEY_RUN, TIER_SQL_MULTI] {
            let p = pinned_text(sql);
            assert_eq!(p.replacen(" and o.id = $3::uuid", "", 1), sql);
            assert!(p.find("and o.id = $3::uuid") < p.find("), "), "live 안이다");
        }
    }

    #[test]
    fn waits_are_shared_only_by_calls_with_the_same_list() {
        let l = |id: &str, pick, work| (id.to_owned(), pick, work);
        assert_eq!(lean_of(vec![]), Lean::Any);
        assert_eq!(
            lean_of(vec![l("a", true, false), l("b", true, true)]),
            Lean::Any
        );
        assert_eq!(
            lean_of(vec![l("a", false, true), l("b", true, true)]),
            Lean::Line("b".into())
        );
        assert_eq!(
            lean_of(vec![l("a", false, true), l("b", true, false)]),
            Lean::Own
        );
    }

    #[test]
    fn names_carry_no_tags_or_mentions() {
        assert_eq!(plain_name("<b>@me\n`mac`"), "bmemac");
        assert_eq!(plain_name(&"가".repeat(80)).chars().count(), 60);
    }
}
