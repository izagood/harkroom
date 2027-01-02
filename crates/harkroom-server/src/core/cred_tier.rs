//! X3 — 단계(tier) 거름 · 점수로 자격 고르기(자격 설계 최종판 harkroom://message/2974cf31-a1ec-4d62-8600-86c05c3a9fe2, D1·D7·D8·D9).
//!
//! 스위치 [`SWITCH_ENV`](`shadow`·`on`, 없으면 꺼짐). 꺼져 있으면 아무것도 하지 않는다 — 임대 발급 고르기는 X3a 그대로다.
//! - `shadow`: 단계 고르기가 냈을 답을 [`KIND_SHADOW`] 한 줄로 적기만 한다(X0 `run.resolve_shadow` 의 `detail.tier` 와 같은
//!   스레드·에이전트로 견준다). 답은 그대로다.
//! - `on`: 임대 발급 tx 에서 이 고르기로 답한다([`super::lease_pick::pick_for_lease`]).
//!
//! 규칙([`pick_with`] → [`pick`], 순수):
//! 0. P2(s47) — 사람(`human`)·에이전트(`agent`)가 고른 스레드 자격은 **자격 선호**다([`prefer`]). 그 줄이 이 기기에서
//!    **지금** 쓸 수 있고 바쁘지 않으면 단계와 상관없이 그 줄(D4). 못 쓰거나 바쁘면 기다리지 않고 아래 단계 규칙으로 고르고,
//!    빗나간 까닭을 돌려준다(D5) — 부르는 쪽이 스레드에 ↪ 줄을 남긴다([`super::cred_route`]). 1단계 밖 자격을 고르는 것은
//!    에이전트 주인만이다(X3b). 후보는 **허용 목록 안의 줄뿐**이다. 첫 턴이 저절로 적은 `turn` 고정은 선호가 아니다(D3).
//! 1. 스레드 모델의 하네스는 **하네스 선호**다 — 누가 모델을 고르든 적히므로 단계를 건너뛰지 못한다(소유자 결정 a).
//!    아래 3 의 `T*` 를 그대로 두고 4 에서 그 하네스 줄을 먼저 본다([`pick_in`]). `T*` 에 없거나 못 쓰면 버린다.
//! 2. 줄마다 「어디서든 쓸 수 있음」(`anywhere`)·「이 기기에서 쓸 수 있음」(`here`)을 본다. 쓸 수 있음 = 판정(`judge`) 통과
//!    (허용·하네스·풀 이름·키 주소) ∧ 한도 표지 없음 ∧ 로그인 살아 있음(있음 줄 `usable` ≠ 0) ∧ 기기 살아 있음.
//! 3. `T*` = 「어디서든 쓸 수 있는」 줄이 있는 가장 앞 단계. 없으면 [`Tier::Exhausted`] — 부르는 쪽이 정한 줄 하나
//!    ([`super::agent_exec_credential`])로 답하고, 그 줄이 한도면 한도 대기 길이 받는다.
//! 4. `T*` 안에서 이 기기에서 쓸 수 있고 바쁘지 않은(살아 있는 임대 수 < 용량) 줄 중 점수가 가장 높은 줄. 점수 =
//!    `usable − 임대 수 / 용량`(같으면 목록 순서). 하나도 없으면 [`Tier::Wait`] — **다음 단계로 넘기지 않는다**(바쁨은 기다림, D1 카드 답).
//!    N3 — [`NO_BUSY_ENV`] 가 `on` 이면 「바쁨」을 보지 않는다(임대 수는 점수에만 남는다): 남는 기다림은 「`T*` 줄이 이 기기에
//!    없음」 하나다. 선호 ⓪ 의 `busy` 빗나감도 나지 않는다. 기본은 꺼짐(지금 그대로).
//! 5. `T*` 가 목록의 가장 앞 단계보다 뒤면 넘김이다 — 가장 앞 단계 첫 줄에서 넘어온 것으로 [`super::cred_line::Over`] 를 단다
//!    (부르는 쪽이 스레드 시스템 줄·감사를 남긴다).
//!
//! 판정 재료([`TIER_SQL`]):
//! - `allowed` 는 **고를 때** 다시 본다: 풀·기기 로그인 줄은 허용 줄 넣은 이 = 자격 주인 ∧ 자격 안 폐기(D9).
//! - 있음 줄은 기기 주인 = 자격 주인인 것만 · 기기는 `revoked_at` 없음 ∧ `last_seen_at` 이 [`LIVE_SECS`] 안.
//!   `credential_presence.seen_at` 은 hello·`account.pools` 보고가 **값이 바뀔 때만** 고친다(심장박동이 아니다) — 그래서 낡은 줄은
//!   `seen_at` 이 아니라 기기의 `last_seen_at`(붙어 있는 동안 30초마다 씀)으로 거른다. `seen_at` 으로 거르면 오래 붙은 기기가 다 못 씀이 된다.
//! - 키 줄은 점수 앞에서 비밀 부여(`secret_grant`, 안 멈춤, 기기·채널 맞음)로 거른다.
//!   `anywhere` 도 같은 채널 조건을 쓰고, 기기를 적은 부여는 그 기기가 살아 있을 때만 센다(security C4) — 다른 채널 부여만
//!   있는 키가 `T*` 가 돼 이 채널에서 늘 기다리는 일을 막는다.
//! - 기기 로그인 줄(`local` + `operator_id`)은 그 기기에 묶여 있다(security C3): `here` = 줄의 기기 = 이 턴의 기기 ∧ 그 기기
//!   살아 있음 ∧ 기기 주인 = 자격 주인. 있음 줄은 **없어도 된다** — 줄 자체가 그 기기의 로그인이라 있음 줄이 겹치는 정보이고,
//!   238 뒤에 만든 로그인 줄에는 있음 줄이 서지 않는다(`PRESENCE_UPSERT_SQL` 은 풀만). 있음 줄이 있으면 `usable` 만 따른다.
use super::agent_exec_credential::{Chosen, Denial, Row, Source, judge};
use super::cred_limit::Limit;
use super::cred_line::Over;
use super::run_pick::{self, Kind, TurnPick};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_CRED_TIER";

/// 측정 종류 — 단계 고르기 한 번.
pub const KIND_SHADOW: &str = "cred.tier_pick";

/// H2 D8′ — `T*` 안에서 지난 하네스 줄을 먼저 볼 점수 차(H0 시안 「차 ≤ 0.25」).
pub const STICKY_SCORE: f64 = 0.25;

/// 기기가 살아 있다고 보는 `operator.last_seen_at` 의 나이(초, D8). 오퍼레이터는 붙어 있는 동안 30초마다 적는다.
pub const LIVE_SECS: i64 = 120;

/// 스위치 단계.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Shadow,
    On,
}

/// 스위치 글자(순수) — `shadow`·`on` 만 켠다.
pub fn parse_mode(raw: Option<&str>) -> Option<Mode> {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Some(Mode::Shadow),
        Some("on") => Some(Mode::On),
        _ => None,
    }
}

static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();

/// 켠다(프로세스에 한 번) — `main.rs` 가 권한([`CRED_TIER_PRIVILEGES`])을 본 뒤 부른다.
pub fn enable(mode: Mode) {
    let _ = MODE.set(mode);
}

pub fn mode() -> Option<Mode> {
    MODE.get().copied()
}

pub fn mode_from_env() -> Option<Mode> {
    parse_mode(crate::env_once::get(&crate::env_once::CRED_TIER))
}

/// 단계 고르기가 더 읽는 칸. 하나라도 없으면 켜지 않는다.
pub const CRED_TIER_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential_limit", "SELECT"),
    ("credential_presence", "SELECT"),
    ("agent_exec_credential.tier", "SELECT"),
    ("exec_credential.owner_account_id", "SELECT"),
    ("exec_credential_limit.operator_id", "SELECT"),
    ("operator.last_seen_at", "SELECT"),
    ("secret_turn_lease.credential_id", "SELECT"),
];

/// X5b — 하네스 집합으로 고르기([`TIER_SQL_MULTI`])가 더 쓰는 칸. 없으면 고르기는 첫 하네스 하나로만 본다(지금 그대로).
/// `secret_turn_lease.harness`(migration 245)는 고른 하네스를 임대에 적는 칸이다.
pub const HARNESS_PICK_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_harness", "SELECT"),
    ("operator_capability", "SELECT"),
    ("secret_turn_lease.harness", "SELECT"),
    ("secret_turn_lease.harness", "UPDATE"),
    // 「어디서든」을 (h, c) 짝으로 볼 때 — 키·기기 없는 로컬은 그 에이전트를 잡을 수 있는 기기에 h 가 깔렸나(배정 ∪ 허용 표, personal 이면 주인 기기만).
    ("agent_assignment", "SELECT"),
    ("agent_operator_allow", "SELECT"),
    ("agent_config.credential_scope", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    // P2(s47) — 스레드 모델의 하네스를 선호로 읽는다(하네스 집합 판에서만 — 모델 칸은 [`TIER_SQL`] 이 어느 판에서나 읽는다).
    ("thread_agent_model", "SELECT"),
    // H2 — 줄 하네스(migration 247)로 후보를 짓고, D8′ 지난 하네스를 임대에서 읽는다.
    ("agent_exec_credential.harness", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    // H2 r7 — D8′ `last_harness` 가 (에이전트, 스레드)로 지난 임대를 찾는다. 없으면 기동 때 꺼진다(고르기 때 SQL 오류로 임대가 멈추지 않게).
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
];

static HARNESS_PICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 하네스 집합 고르기를 켠다(프로세스에 한 번) — `main.rs` 가 [`HARNESS_PICK_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_harness_pick() {
    HARNESS_PICK.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn harness_pick_enabled() -> bool {
    HARNESS_PICK.load(std::sync::atomic::Ordering::Relaxed)
}

/// 하네스 집합으로 고르나(순수) — 스위치가 `on` 이고 권한이 있을 때만. 꺼짐·그림자는 첫 하네스 하나(지금 그대로).
pub fn multi_of(mode: Option<Mode>, harness_pick: bool) -> bool {
    mode == Some(Mode::On) && harness_pick
}

/// 후보 한 줄.
#[derive(Debug, Clone, PartialEq)]
pub struct TierRow {
    /// 판정 재료 — 풀·기기 로그인 줄의 `operator_id` 는 이 턴의 기기다(있음 줄로 본다, 판정은 `here` 가 가른다).
    pub row: Row,
    pub tier: i16,
    /// 이 기기에 살아 있는 있음 줄(풀·기기 로그인) · 기기에 맞는 부여(키) · 기기 없는 로컬은 참.
    pub here: bool,
    /// 살아 있는 기기 어디든 한도 표지 없이 있음(기기 로그인, 풀은 그 에이전트가 돌 수 있는 기기만) · 키는 부여 있음 ∧ 키 상한 없음.
    pub anywhere: bool,
    /// 이 기기에서 살아 있는 한도 표지.
    pub limited_here: Option<Limit>,
    /// 이 기기의 있음 줄이 보고한 쓸 수 있는 계정 수 · 용량(없으면 모름).
    pub usable: Option<i32>,
    pub capacity: Option<i32>,
    /// 이 기기에서 이 줄로 살아 있는 임대 수.
    pub leases: i64,
    /// H2 D8′ — 그 (에이전트, 스레드)의 가장 최근 임대 하네스(모든 줄에 같다). 줄 하네스 판에서만 찬다.
    pub last_harness: Option<String>,
    /// 이 줄에서 쓸 수 없다고 아는 모델([`super::model_pair`]). 있으면 이 줄은 못 쓴다([`fits`]). 스레드 없는 물음에서는 늘 비어 있다.
    pub misfit: Option<super::model_pair::Misfit>,
}

/// 고른 결과.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // 한 번 고르고 바로 푸는 값이다 — 상자에 담을 까닭이 없다.
pub enum Tier {
    /// 그 줄을 쓴다. `over` 가 있으면 앞 단계가 다 못 써서 넘어온 줄이다.
    Use {
        index: usize,
        chosen: Chosen,
        /// 고른 줄의 하네스(X5b) — 하네스 집합 판이면 집합 중 하나, 아니면 첫 하네스.
        harness: String,
        t_star: i16,
        over: Option<Over>,
    },
    /// `T*` 에 쓸 줄이 있지만 이 기기에서는 다 바쁘거나 없다 — 다음 단계로 넘기지 않고 기다린다.
    Wait { t_star: i16 },
    /// 쓸 줄이 어느 단계에도 없다.
    Exhausted,
    /// 「꼭 이 연결로」 지정한 줄을 쓸 수 없다 — 다른 줄로 넘기지 않는다([`super::run_pick`]).
    Refused(Miss),
}

impl Tier {
    pub fn tag(&self) -> &'static str {
        match self {
            Tier::Use { .. } => "use",
            Tier::Wait { .. } => "wait",
            Tier::Exhausted => "exhausted",
            Tier::Refused(_) => "refused",
        }
    }
}

/// 판정만 — 풀 줄은 이 기기 것으로 놓고 본다(어느 기기에 있는지는 `here`·`anywhere` 가 따로 본다).
/// 기기 로그인 줄(`local` + `operator_id`)은 **그 기기에 묶인 줄**이라 덮지 않는다 — 다른 기기의 턴이면 `judge` 가
/// `WrongOperator` 로 떨군다(security C3). 기기 생존은 SQL 의 `live` 가 이미 봤다.
fn fits(r: &TierRow, operator_id: &str, lease_channel: Option<&str>) -> Option<Chosen> {
    if r.misfit.is_some() {
        return None;
    }
    judged(r, operator_id, lease_channel)
}

/// [`fits`] 에서 모델과의 짝만 뺀 판정.
fn judged(r: &TierRow, operator_id: &str, lease_channel: Option<&str>) -> Option<Chosen> {
    let mut row = r.row.clone();
    match row.kind.as_deref() {
        Some("pool") => {
            row.operator_id = Some(operator_id.to_owned());
            row.operator_live = true;
        }
        Some("local") if row.operator_id.is_some() => row.operator_live = true,
        _ => {}
    }
    match judge(&row, operator_id, lease_channel) {
        Ok(Chosen::Local { id: None }) => None,
        Ok(c) => Some(c),
        Err(_) => None,
    }
}

/// 기기와 무관한 판정 — `T*` 후보용(security B1). 기기 로그인 줄은 **그 줄 자신의 기기**로 판정한다: 기기 A 의 로그인
/// 줄은 B 의 턴에서도 1단계를 살아 있게 한다(B 는 그 줄을 못 쓰니 기다린다, 2단계로 넘기지 않는다). 그 기기가 살아
/// 있는지·로그인이 살아 있는지는 SQL 의 `anywhere` 가 본다. 풀·키는 기기를 가리지 않으니 [`fits`] 와 같다.
fn fits_anywhere(r: &TierRow, operator_id: &str, lease_channel: Option<&str>) -> Option<Chosen> {
    fits(r, device_of(r, operator_id), lease_channel)
}

/// 기기와 무관한 판정이 볼 기기 — 기기 로그인 줄은 그 줄 자신의 기기다.
fn device_of<'a>(r: &'a TierRow, operator_id: &'a str) -> &'a str {
    match (r.row.kind.as_deref(), r.row.operator_id.as_deref()) {
        (Some("local"), Some(own)) => own,
        _ => operator_id,
    }
}

/// `T*`(순수) — 어디서든 쓸 수 있는 줄이 있는 가장 앞 단계.
///
/// 에이전트 주인이 아닌 사람이 고른 스레드 모델 때문에만 못 쓰는 줄([`super::model_pair::Misfit::holds_tier`])도 그 단계를 살아 있게
/// 한다: 1단계 밖 연결은 주인만 고를 수 있으므로(X3b) 모델 고르기로도 뒤 단계에 갈 수 없어야 한다. 그 단계에 모델과 맞는 줄이
/// 하나도 없으면 `Err` 다 — 풀릴 것이 없으니 기다리지 않고 거절한다([`settle_exhausted`]).
fn t_star_of(
    rows: &[TierRow],
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<Result<i16, i16>> {
    let usable = |r: &&TierRow| {
        r.anywhere
            && r.misfit.as_ref().is_none_or(|m| m.holds_tier)
            && judged(r, device_of(r, operator_id), lease_channel).is_some()
    };
    let t = rows.iter().filter(usable).map(|r| r.tier).min()?;
    let fitting = rows
        .iter()
        .filter(usable)
        .any(|r| r.tier == t && r.misfit.is_none());
    Some(if fitting { Ok(t) } else { Err(t) })
}

/// N3 — 「바쁨」 규칙을 걷는 스위치. `on` 이면 「그 풀로 도는 턴 수 ≥ 그 풀의 계정 수」를 바쁨으로 보지 않는다
/// (구독 풀은 한도가 막힌 것이 아니면 바쁨이 없다). 없음·그 밖의 값은 꺼짐 — 지금 그대로다.
pub const NO_BUSY_ENV: &str = super::switches::CRED_NO_BUSY.key;

/// 스위치 글자(순수) — `on` 만 켠다.
pub fn parse_no_busy(raw: Option<&str>) -> bool {
    raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() == Some("on")
}

#[cfg(test)]
thread_local! {
    /// 시험이 스위치를 그 스레드에서만 바꾼다.
    static NO_BUSY_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// 「바쁨」 규칙을 걷었나 — 값은 스위치 등록부가 읽는다(`switches::read`: 스위치 표 → env). 단계 고르기
/// (`HARKROOM_CRED_TIER` 가 `shadow`·`on`)가 돌 때만 불린다.
pub fn no_busy() -> bool {
    #[cfg(test)]
    if let Some(v) = NO_BUSY_TEST.with(|c| c.get()) {
        return v;
    }
    parse_no_busy(Some(super::switches::read(&super::switches::CRED_NO_BUSY)))
}

/// 바쁨 판정(순수) — 살아 있는 임대 수 ≥ 용량. 규칙을 걷었으면(`no_busy`) 늘 거짓이다. 용량을 모르면 바쁘지 않다.
pub fn busy_with(r: &TierRow, no_busy: bool) -> bool {
    if no_busy {
        return false;
    }
    match r.capacity {
        Some(c) => r.leases >= i64::from(c.max(0)),
        None => false,
    }
}

fn busy(r: &TierRow) -> bool {
    busy_with(r, no_busy())
}

/// 점수 — 높을수록 먼저. 용량을 모르면 1 로 본다.
pub fn score(r: &TierRow) -> f64 {
    let usable = f64::from(r.usable.unwrap_or(1).max(0));
    let cap = f64::from(r.capacity.unwrap_or(1).max(1));
    usable - (r.leases as f64) / cap
}

/// 단계 고르기(순수). `rows` 는 목록 순서(단계, 자리)다.
pub fn pick(rows: &[TierRow], operator_id: &str, lease_channel: Option<&str>) -> Tier {
    pick_in(rows, operator_id, lease_channel, None).0
}

/// 단계 고르기 + `T*` 안의 하네스 선호(순수, P2 security ①). `T*` 는 하네스 선호와 **무관하게** 단계 규칙으로 정하고,
/// 그 단계 안에서만 그 하네스 줄을 먼저 본다 — 모델 고르기(누구나 적힌다)로 단계 넘김 조건(X3b)을 돌아갈 수 없다.
/// 둘째 값은 하네스 선호를 봤을 때만 `Some`: 그 하네스 줄로 골랐으면 `Ok`, 못 골랐으면 까닭.
///
/// 자동 전환에서 뺀 하네스([`NO_SWITCH_HARNESSES`])의 줄이 있으면 볼 줄을 먼저 좁힌다([`switchable`]).
pub fn pick_in(
    rows: &[TierRow],
    operator_id: &str,
    lease_channel: Option<&str>,
    harness: Option<&str>,
) -> (Tier, Option<Result<(), Miss>>) {
    on_lines(rows, switchable(rows, harness), |r| {
        pick_ranked(r, operator_id, lease_channel, harness, false)
    })
}

/// 한도가 찼을 때 다른 연결로 넘기지도, 다른 연결에서 넘겨받지도 않는 하네스. 구독을 여러 개 이어 쓰는 꼴이 되지 않게
/// 구독·API 키 줄을 가리지 않고 뺀다.
pub const NO_SWITCH_HARNESSES: &[&str] = &["grok"];

fn no_switch(r: &TierRow) -> bool {
    NO_SWITCH_HARNESSES.contains(&r.row.harness.as_str())
}

/// 고르기가 볼 줄의 자리. 전환에서 뺀 줄이 없으면 `None`(전부 본다). 목록의 첫 줄이 그런 줄이거나 스레드가 첫 단계의 그런 하네스를
/// 골랐으면 그 줄 하나만, 아니면 그런 줄을 모두 뺀 나머지다.
fn switchable(rows: &[TierRow], harness: Option<&str>) -> Option<Vec<usize>> {
    if !rows.iter().any(no_switch) {
        return None;
    }
    let first_tier = rows.iter().map(|r| r.tier).min();
    let asked = rows.iter().position(|r| {
        no_switch(r) && Some(r.tier) == first_tier && harness == Some(r.row.harness.as_str())
    });
    Some(match asked {
        Some(i) => vec![i],
        None if no_switch(&rows[0]) => vec![0],
        None => without_no_switch(rows),
    })
}

fn without_no_switch(rows: &[TierRow]) -> Vec<usize> {
    (0..rows.len()).filter(|&i| !no_switch(&rows[i])).collect()
}

/// `keep` 자리의 줄만 놓고 고른다(`None` 이면 전부). 돌려주는 `index` 는 `rows` 의 자리다.
fn on_lines<T>(
    rows: &[TierRow],
    keep: Option<Vec<usize>>,
    pick: impl FnOnce(&[TierRow]) -> (Tier, T),
) -> (Tier, T) {
    let Some(keep) = keep else {
        return pick(rows);
    };
    let kept: Vec<TierRow> = keep.iter().map(|&i| rows[i].clone()).collect();
    let (mut tier, out) = pick(&kept);
    if let Tier::Use { index, .. } = &mut tier {
        *index = keep[*index];
    }
    (tier, out)
}

/// 그 자격 줄이 전환에서 뺀 하네스의 것이면 그 자리.
fn no_switch_line(rows: &[TierRow], id: Option<&str>) -> Option<usize> {
    rows.iter()
        .position(|r| id.is_some() && no_switch(r) && r.row.id.as_deref() == id)
}

/// 못 써도 다른 줄로 넘기지 않는 턴 지정인가 — 「꼭 이 연결로」이거나 전환에서 뺀 하네스의 줄이다.
fn stays(rows: &[TierRow], turn: &TurnPick) -> bool {
    turn.required || no_switch_line(rows, turn.credential_id.as_deref()).is_some()
}

/// 이 턴을 한 줄에 묶어 둔 지정([`stays`]). 칩이 고른 줄이 전환에서 뺀 하네스면 지정은 보지 않으므로 없다.
fn binding_turn<'a>(rows: &[TierRow], pref: &'a Pref) -> Option<&'a TurnPick> {
    let chip_own = no_switch_line(rows, pref.credential_id.as_deref()).is_some();
    pref.turn.as_ref().filter(|t| !chip_own && stays(rows, t))
}

/// 칩·턴 지정이 빗나간 뒤 선호 종류와 단계 규칙이 볼 줄의 자리(`None` 이면 전부). 고르기와 기다림 안내가 같이 쓴다.
/// 칩이 고른 줄이 전환에서 뺀 하네스면 그 줄 하나다. 칩이나 턴이 고른 줄이 한도면 그런 줄을 모두 뺀다 — 이때 1단계에 쓸 수 있는 그런
/// 줄이 있었고 에이전트 주인이 고른 것이 아니면 1단계 줄만 남긴다. 1단계 밖은 주인만 고를 수 있어서(X3b), 한도에 닿은 줄을 고르는
/// 것으로도 뒤 단계에 가지 못한다. 그 밖에는 [`switchable`] 이다 —
/// 선호 종류로 거르기 **전의** 목록으로 정하므로, 종류를 거르고 남은 첫 줄이 그런 줄이 되어 넘어가는 일이 없다.
fn lanes(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<Vec<usize>> {
    if !rows.iter().any(no_switch) {
        return None;
    }
    if let Some(i) = no_switch_line(rows, pref.credential_id.as_deref()) {
        return Some(vec![i]);
    }
    let turn = pref.turn.as_ref().map(TurnPick::as_pref);
    let limited = |p: &Pref| {
        p.credential_id.is_some()
            && prefer(rows, p, operator_id, lease_channel) == Err(Miss::Limited)
    };
    let chip = limited(pref);
    let asked = turn.as_ref().is_some_and(limited);
    if chip || asked {
        let by_owner =
            (!chip || pref.by_owner) && (!asked || pref.turn.as_ref().is_some_and(|t| t.by_owner));
        let mut keep = without_no_switch(rows);
        if !by_owner && let Some(first) = held_first_tier(rows, operator_id, lease_channel) {
            keep.retain(|&i| rows[i].tier == first);
        }
        return Some(keep);
    }
    switchable(rows, pref.harness.as_deref())
}

/// 전환에서 뺀 하네스의 줄이 첫 단계를 살려 두고 있으면 그 단계(순수) — 그 줄을 빼면 단계 규칙이 첫 단계를 다 못 쓰는 것으로 본다.
fn held_first_tier(
    rows: &[TierRow],
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<i16> {
    let first = rows.iter().map(|r| r.tier).min()?;
    let lines: Vec<TierRow> = rows
        .iter()
        .filter(|r| r.tier == first && no_switch(r))
        .cloned()
        .collect();
    t_star_of(&lines, operator_id, lease_channel).map(|_| first)
}

/// [`lanes`] 가 남긴 줄만.
fn seen_rows(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Vec<TierRow> {
    match lanes(rows, pref, operator_id, lease_channel) {
        Some(keep) => keep.into_iter().map(|i| rows[i].clone()).collect(),
        None => rows.to_vec(),
    }
}

/// 두 줄 가운데 먼저 쓸 것(순수) — `sub_first` 면 구독이 API 키보다 먼저고, 그다음은 점수다.
fn ahead(
    rows: &[TierRow],
    sub_first: bool,
    (i, s): (usize, f64),
    best: Option<(usize, f64)>,
) -> bool {
    let sub = |i: usize| sub_first && Kind::of(&rows[i]) == Some(Kind::Subscription);
    best.is_none_or(|(b, bs)| match (sub(i), sub(b)) {
        (true, false) => true,
        (false, true) => false,
        _ => s > bs,
    })
}

/// 받은 줄 전부를 놓고 고른다(전환에서 뺀 하네스는 부르는 쪽이 [`on_lines`] 로 거른다). `sub_first` 면 `T*` 안에서 구독을
/// API 키보다 먼저 본다. 단계는 그대로다.
fn pick_ranked(
    rows: &[TierRow],
    operator_id: &str,
    lease_channel: Option<&str>,
    harness: Option<&str>,
    sub_first: bool,
) -> (Tier, Option<Result<(), Miss>>) {
    // `T*` 는 기기와 무관하게 정한다(security B1) — 이 기기 판정(`fit`)은 아래 고르기 반복에만 쓴다.
    let t_star = match t_star_of(rows, operator_id, lease_channel) {
        Some(Ok(t)) => t,
        Some(Err(_)) => return (Tier::Exhausted, harness.map(|_| Err(Miss::Model))),
        None => return (Tier::Exhausted, harness.map(|_| Err(Miss::NoHarness))),
    };
    let fit: Vec<Option<Chosen>> = rows
        .iter()
        .map(|r| fits(r, operator_id, lease_channel))
        .collect();
    let mut best: Option<(usize, f64)> = None;
    let mut best_h: Option<(usize, f64)> = None;
    let (mut h_seen, mut h_limited, mut h_busy) = (false, false, false);
    for (i, r) in rows.iter().enumerate() {
        if r.tier != t_star {
            continue;
        }
        // 그 하네스를 받는(판정을 어디서든 지나는) 줄만 「그 하네스 줄」로 센다.
        let want = harness.is_some_and(|h| r.row.harness == h)
            && fits_anywhere(r, operator_id, lease_channel).is_some();
        h_seen |= want;
        if want && r.limited_here.is_some() {
            h_limited = true;
        }
        if fit[i].is_none() || !r.here || r.limited_here.is_some() {
            continue;
        }
        if busy(r) {
            h_busy |= want;
            continue;
        }
        let s = score(r);
        if ahead(rows, sub_first, (i, s), best) {
            best = Some((i, s));
        }
        if want && ahead(rows, sub_first, (i, s), best_h) {
            best_h = Some((i, s));
        }
    }
    let h_out = harness.map(|_| match best_h {
        Some(_) => Ok(()),
        None if !h_seen => Err(
            if harness.is_some_and(|h| {
                rows.iter()
                    .any(|r| r.row.harness == h && r.misfit.is_some())
            }) {
                Miss::Model
            } else {
                Miss::NoHarness
            },
        ),
        None if h_limited => Err(Miss::Limited),
        None if h_busy => Err(Miss::Busy),
        None => Err(Miss::NotHere),
    });
    // D8′ — 하네스 선호로 고르지 못했으면, `T*` 안 점수 차가 [`STICKY_SCORE`] 안인 지난 하네스 줄을 먼저 본다
    // (하네스를 넘으면 늘 새 세션이라 캐시를 못 쓰고 첫 입력이 크다, H0 D6′). 단계는 그대로다.
    let best = match (
        best_h,
        best,
        rows.first().and_then(|r| r.last_harness.as_deref()),
    ) {
        (None, Some((bi, bs)), Some(last)) if rows[bi].row.harness != last => rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                r.tier == t_star
                    && r.row.harness == last
                    && (!sub_first || Kind::of(r) == Kind::of(&rows[bi]))
                    && fit[*i].is_some()
                    && r.here
                    && r.limited_here.is_none()
                    && !busy(r)
            })
            .map(|(i, r)| (i, score(r)))
            .filter(|(_, s)| *s >= bs - STICKY_SCORE)
            .fold(None, |acc: Option<(usize, f64)>, (i, s)| match acc {
                Some((_, b)) if b >= s => acc,
                _ => Some((i, s)),
            })
            .or(best),
        _ => best,
    };
    let Some((index, _)) = best_h.or(best) else {
        return (Tier::Wait { t_star }, h_out);
    };
    let chosen = fit[index].clone().expect("fit checked");
    let first_tier = rows.iter().map(|r| r.tier).min().unwrap_or(t_star);
    let over = (t_star > first_tier)
        .then(|| {
            let lead = rows.iter().find(|r| r.tier == first_tier)?;
            Some(Over {
                from: lead.row.id.clone()?,
                to: chosen.id()?.to_owned(),
                reason: lead.limited_here.unwrap_or(Limit::Quota),
            })
        })
        .flatten();
    (
        Tier::Use {
            index,
            chosen,
            harness: rows[index].row.harness.clone(),
            t_star,
            over,
        },
        h_out,
    )
}

/// 그림자·판정 한 줄(순수). 줄 id·단계·까닭뿐이다.
pub fn event(
    agent_id: &str,
    thread_root_id: Option<&str>,
    lease_id: Option<&str>,
    mode: Mode,
    rows: &[TierRow],
    t: &Tier,
) -> super::measure::Event {
    let (pick, t_star, failover) = match t {
        Tier::Use {
            chosen,
            t_star,
            over,
            ..
        } => (
            chosen.id().map(str::to_owned),
            Some(*t_star),
            over.is_some(),
        ),
        Tier::Wait { t_star } => (None, Some(*t_star), false),
        Tier::Exhausted | Tier::Refused(_) => (None, None, false),
    };
    super::measure::Event {
        kind: KIND_SHADOW,
        account_id: Some(agent_id.to_owned()),
        channel_id: rows.first().and_then(|r| r.row.channel.clone()),
        thread_root_id: thread_root_id.map(str::to_owned),
        ref_id: lease_id.map(str::to_owned),
        value: Some(i64::from(failover)),
        detail: Some(serde_json::json!({
            "mode": if mode == Mode::On { "on" } else { "shadow" },
            // 단계 기준 — X3 는 허용 줄의 tier 칸(풀 1·로컬 2·키 100 기본). X0 그림자 줄은 "position"(목록 자리).
            "basis": "tier",
            "verdict": t.tag(),
            "pick": pick,
            "tStar": t_star,
            "failover": failover,
            "lines": rows.len(),
            "here": rows.iter().filter(|r| r.here).count(),
            "limited": rows.iter().filter(|r| r.limited_here.is_some()).count(),
            // N3 — 옛 규칙으로 바쁜(임대 수 ≥ 용량) 이 기기 줄 수와, 그 규칙을 걷었는지. 걷기 전·후를 이 두 칸으로 견준다.
            "busy": rows.iter().filter(|r| r.here && busy_with(r, false)).count(),
            "noBusy": no_busy(),
        })),
    }
}

/// 두 판이 같이 쓰는 몸통 — `a`(하네스 후보: harness·h_here·h_ops·h_run)와 `live` 를 앞에서 정한다.
/// 「어디서든」(`anywhere`)은 (h, c) **짝**으로 본다(security X5b 막음 1) — 그 자격을 실제로 쓰는 기기에 h 가 깔렸나:
/// - `h_ops`: h 가 깔린 살아 있는 기기 id 들. `null` 이면 가리지 않음(첫 하네스·집합 판이 아님).
/// - `h_run`: 그 에이전트를 **잡을 수 있는** 살아 있는 기기 중 h 가 깔린 것들(`null` 이면 가리지 않음) — 잡기 `work_claim::entitled!` 와 같은 조건:
///   허용 줄이 있고, personal 이면 주인 기기, 여러 기기 잡기가 꺼져 있으면 그 기기가 배정이어야 한다
///   (켜지면 [`super::work_claim::multi_sql`] 로 `ASSIGNED_HERE` 한 조각만 빠진다 — [`load_with_devices`]).
///   배정 ∪ 허용 표로 넓게 보면 「허용 표에만 있는 기기에 h」가 anywhere=참을 만들어, 아무도 못 잡는데 다음 단계로 안 넘긴다.
///
/// - `run_ops`: `h_run` 과 이 턴의 기기(`$3`, h 가 깔렸을 때). `null` 이면 가리지 않음.
///
/// 기기 로그인 줄은 `c.operator_id`, 기기를 적은 키 부여는 `sg.operator_id` 가 `h_ops` 안에 있어야 한다. 풀 줄은 있음 줄의
/// `p.operator_id` 가 `run_ops` 안에 있어야 한다 — 풀 하나를 여러 기기가 같이 쓰므로, 그 에이전트가 못 도는 기기에 남은 풀을 세면
/// 아무도 못 쓰는 줄을 기다리며 다음 단계로 안 넘어간다. 키(기기 안 적은 부여)·기기 없는 로컬은 `h_run` 에 기기가 하나라도 있어야 한다.
///
/// 키 줄은 사람이 고른 기기(`kd.ids`, `exec_key_devices` — migration 327)로 한 번 더 좁힌다: `here` 는 이 턴의 기기가, `anywhere` 는
/// 살아 있고 이 에이전트를 잡을 수 있고 모델 서버에 닿는 기기 하나가 그 안에 있어야 한다. 고른 기기가 다 꺼지면 그 단계는 「쓸 줄 없음」이라 다음
/// 단계로 넘긴다. `kd.ids` 가 `null` 이면 아직 안 고른 옛 줄이거나 스위치(`$5`)가 꺼져 있다(전처럼).
///
/// 한도 표지(L1, [`super::exec_line_status::mark_hits`]): 키는 어느 기기 표지든 걸린다 — 다만 `unreachable`(그 기기에서 모델
/// 서버에 닿지 못함)은 그 기기에만 걸린다. 그 에이전트가 돌 수 있는 기기가 모두 닿지 못해야 다음 단계로 간다. 기기 없는 로컬(공유 줄)은
/// **이 턴의 기기(`$3`) 표지만** 걸린다(H12-A) — 그 줄은 기기마다 다른 로그인이라 한 기기의 한도로 다른 기기·에이전트의
/// 로컬을 막지 않는다. `anywhere` 도 같은 기기로 본다: 이 기기에서 로컬이 한도면 그 단계의 다른 줄로, 단계에 남은 줄이
/// 없으면 다음 단계로 넘긴다(전에 표지가 줄 전체에 걸리던 때와 같은 넘김).
///
/// 로그인 없음 표지(`auth`)는 (줄, 기기)만으로 걸지 않는다 — 로컬 줄은 다른 에이전트·하네스도 같이 쓰고 그 로그인은 멀쩡할 수 있다.
/// 여기서는 빼고 읽고, 알린 에이전트와 하네스에만 거는 조건은 [`with_login_missing`] 이 넣는다.
macro_rules! tier_body {
    ($join:literal) => {
        concat!("select c.id::text, c.kind, a.harness, \
              (a.in_set and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses))) as harness_ok, \
              (c.kind = 'key' or (c.kind = 'local' and c.operator_id is null) \
                 or (c.owner_account_id is not null and x.added_by = c.owner_account_id)) as allowed, \
              c.operator_id::text, c.pool_harness, c.pool_name, l.base_url, l.secret_id::text, \
              (select m.channel_id::text from message m where m.id = $2::uuid) as channel, \
              coalesce((select t.model from thread_agent_model t where t.agent_id = $1::uuid and t.thread_root_id = $2::uuid \
                          and t.credential_id = c.id and t.harness = a.harness), x.model) as line_model, x.needs_model, \
              l.env::text as key_env, l.command::text as key_command, \
              x.tier, \
              case when c.kind = 'key' then exists (select 1 from secret_grant sg \
                     where sg.secret_id = l.secret_id and sg.agent_id = $1::uuid and sg.suspended_at is null \
                       and (sg.operator_id is null or sg.operator_id = $3::uuid) \
                       and (sg.channel_id is null or sg.channel_id = $4::uuid)) and a.h_here \
                     and coalesce($3::uuid = any (kd.ids), true) \
                   when c.kind = 'local' and c.operator_id is null then a.h_here \
                   when c.kind = 'local' then c.operator_id = $3::uuid and a.h_here \
                     and exists (select 1 from live o where o.id = c.operator_id and o.owner_account_id = c.owner_account_id) \
                     and coalesce((select p.usable from credential_presence p \
                       where p.credential_id = c.id and p.operator_id = c.operator_id), 1) > 0 \
                   else exists (select 1 from credential_presence p join live o on o.id = p.operator_id \
                     where p.credential_id = c.id and p.operator_id = $3::uuid \
                       and o.owner_account_id = c.owner_account_id and coalesce(p.usable, 1) > 0) and a.h_here \
              end as here, \
              case when c.kind = 'key' then exists (select 1 from secret_grant sg \
                       where sg.secret_id = l.secret_id and sg.agent_id = $1::uuid and sg.suspended_at is null \
                         and (sg.channel_id is null or sg.channel_id = $4::uuid) \
                         and (case when sg.operator_id is not null then exists (select 1 from live o where o.id = sg.operator_id) \
                                and (a.h_ops is null or sg.operator_id = any (a.h_ops)) \
                                and (kd.ids is null or (sg.operator_id = any (kd.ids) \
                                  and (coalesce(a.h_run, a.k_run) is null or sg.operator_id = any (coalesce(a.h_run, a.k_run))))) \
                                and not exists (select 1 from exec_credential_limit lm \
                                  where lm.credential_id = c.id and lm.until > now() \
                                    and lm.reason = 'unreachable' and lm.operator_id = sg.operator_id) \
                              when kd.ids is null then (a.h_run is null or cardinality(a.h_run) > 0) and exists ( \
                                select 1 from unnest(coalesce(a.run_ops, array[$3::uuid])) as d(id) \
                                 where not exists (select 1 from exec_credential_limit lm \
                                   where lm.credential_id = c.id and lm.until > now() \
                                     and lm.reason = 'unreachable' and lm.operator_id = d.id)) \
                              else exists (select 1 from live o where o.id = any (kd.ids) \
                                and (coalesce(a.h_run, a.k_run) is null or o.id = any (coalesce(a.h_run, a.k_run))) \
                                and not exists (select 1 from exec_credential_limit lm \
                                  where lm.credential_id = c.id and lm.until > now() \
                                    and lm.reason = 'unreachable' and lm.operator_id = o.id)) end)) \
                     and not exists (select 1 from exec_credential_limit lm \
                       where lm.credential_id = c.id and lm.until > now() and lm.reason not in ('key_cap', 'unreachable')) \
                   when c.kind = 'local' and c.operator_id is null then (a.h_run is null or cardinality(a.h_run) > 0) and not exists (select 1 from exec_credential_limit lm \
                       where lm.credential_id = c.id and lm.until > now() and lm.reason <> 'auth' \
                         and (lm.operator_id is null or lm.operator_id = $3::uuid)) \
                   when c.kind = 'local' then exists (select 1 from live o \
                       where o.id = c.operator_id and o.owner_account_id = c.owner_account_id) \
                     and (a.h_ops is null or c.operator_id = any (a.h_ops)) \
                     and coalesce((select p.usable from credential_presence p \
                       where p.credential_id = c.id and p.operator_id = c.operator_id), 1) > 0 \
                     and not exists (select 1 from exec_credential_limit lm \
                       where lm.credential_id = c.id and lm.until > now() and lm.reason <> 'auth' \
                         and (lm.operator_id is null or lm.operator_id = c.operator_id)) \
                   else exists (select 1 from credential_presence p join live o on o.id = p.operator_id \
                     where p.credential_id = c.id and o.owner_account_id = c.owner_account_id \
                       and coalesce(p.usable, 1) > 0 \
                       and (a.run_ops is null or p.operator_id = any (a.run_ops)) \
                       and not exists (select 1 from exec_credential_limit lm \
                         where lm.credential_id = c.id and lm.until > now() \
                           and (lm.operator_id is null or lm.operator_id = p.operator_id))) \
              end as anywhere, \
              (select lm.reason from exec_credential_limit lm \
                where lm.credential_id = c.id and lm.until > now() and lm.reason <> 'key_cap' and lm.reason <> 'auth' \
                  and (lm.operator_id is null or lm.operator_id = $3::uuid \
                       or ((c.kind = 'key') and lm.reason <> 'unreachable')) \
                order by lm.until desc limit 1) as limited, \
              (select p.usable from credential_presence p where p.credential_id = c.id and p.operator_id = $3::uuid) as usable, \
              (select p.capacity from credential_presence p where p.credential_id = c.id and p.operator_id = $3::uuid) as capacity, \
              (select count(*) from secret_turn_lease s \
                where s.credential_id = c.id and s.operator_id = $3::uuid \
                  and s.ended_at is null and s.expires_at > now()) as leases, \
              (select p.set_by_kind from thread_agent_credential p \
                where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid) as pin_kind, \
              a.last_harness \
         from agent_exec_credential x \
         join exec_credential c on c.id = x.credential_id ", $join, " \
         left join exec_key_link l on l.id = c.key_link_id \
         left join lateral (select exec_key_devices(x.agent_id, c.id) as ids where c.kind = 'key' and $5::boolean) kd on true \
        where x.agent_id = $1::uuid \
        order by x.tier, x.position, x.is_default desc, x.added_at, x.credential_id \
        limit 256")
    };
}

/// 그 (에이전트 `$1`, 스레드 `$2`, 이 턴의 기기 `$3`, 임대 채널 `$4`)의 허용 줄 전부와 단계 고르기 재료. 목록 순서는
/// (단계, 자리, 기본, 넣은 때, 줄 id). 고정 줄의 `set_by_kind` 는 맨 끝 칸(모든 줄에 같다).
pub const TIER_SQL: &str = concat!(
    "with live as ( \
         select o.id, o.owner_account_id from operator o \
          where o.revoked_at is null and o.last_seen_at > now() - make_interval(secs => 120) \
       ), a as ( \
         select coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code') as harness, \
                true as h_here, null::uuid[] as h_ops, null::uuid[] as run_ops, null::uuid[] as h_run, null::uuid[] as k_run, true as in_set, null::text as last_harness \
       ) ",
    tier_body!("cross join a")
);

/// [`TIER_SQL`] 의 키 기기 판 — 고르지 않은 기기를 막을 때([`super::exec_line_device::enforced`])만 쓴다. 다른 것은 `k_run` 하나다:
/// 그 에이전트를 잡을 수 있는 살아 있는 기기([`TIER_SQL_MULTI`] 의 `h_run` 과 같은 조건, 하네스는 안 본다). 고른 기기가 켜져 있어도
/// 그 에이전트를 못 잡으면 아무도 못 쓰는 줄을 기다리지 않고 다음 단계로 넘긴다. 키가 아닌 줄은 이 칸을 읽지 않는다.
pub const TIER_SQL_KEY_RUN: &str = concat!(
    "with live as ( \
         select o.id, o.owner_account_id from operator o \
          where o.revoked_at is null and o.last_seen_at > now() - make_interval(secs => 120) \
       ), a as ( \
         select coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code') as harness, \
                true as h_here, null::uuid[] as h_ops, null::uuid[] as run_ops, null::uuid[] as h_run, \
                array(select i.id from live i \
                     join agent_operator_allow al on al.agent_id = $1::uuid and al.operator_id = i.id \
                     and exists (select 1 from agent_assignment aa where aa.agent_id = al.agent_id and aa.operator_id = al.operator_id) \
                   where not exists (select 1 from agent_config g where g.account_id = $1::uuid \
                       and g.credential_scope = 'personal' and g.owner_account_id is distinct from i.owner_account_id)) as k_run, \
                true as in_set, null::text as last_harness \
       ) ",
    tier_body!("cross join a")
);

/// [`TIER_SQL_KEY_RUN`] 이 더 읽는 것. 없으면 [`TIER_SQL`] 로 고른다(고른 기기가 켜져 있는지만 본다).
pub const KEY_RUN_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_assignment", "SELECT"),
    ("agent_operator_allow", "SELECT"),
    ("agent_config.credential_scope", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];

static KEY_RUN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `main.rs` 가 [`KEY_RUN_PRIVILEGES`] 를 본 뒤 한 번 부른다.
pub fn enable_key_run() {
    KEY_RUN.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// H2 — [`TIER_SQL`] 의 **줄 하네스** 판(`CRED_TIER=on` ∧ [`HARNESS_PICK_PRIVILEGES`] 있을 때만, H0 D1·D8′·D9).
/// 후보 = 허용 줄 하나 = (자격, 줄 하네스 `agent_exec_credential.harness`) — X5b 의 「하네스 집합 × 줄」 곱은 없앴다(security r2).
/// - 줄 하네스가 비면(247 앞 줄) 기본 하네스(`agent_config.harness`)로 본다.
/// - `in_set`: 줄 하네스가 에이전트 하네스 집합(`agent_harness`, 비면 기본 하네스 하나) 안인가. **밖이면 허용 안 함**
///   (`harness_ok` 거짓) — 247 옮기기가 기본 하네스 밖으로 채운 옛 키 줄이 배포만으로 열리지 않는다(security #3).
/// - D9: 기기의 「그 하네스 있음」은 **모든 하네스**를 hello 의 `harnesses[h].installed` 로 본다(X5b 의 자리 1 면제 없앰).
///   하네스 보고가 아예 없는 옛 기기는 기본 하네스만 있다고 본다.
/// - `T*` 재료(`anywhere`)는 (h, c) 짝으로 본다 — `h_ops`(h 가 깔린 살아 있는 기기)·`h_run`(그 에이전트를 잡을 수 있는
///   기기에 h, [`tier_body!`] 머리말).
/// - D8′: `last_harness` = 그 (에이전트, 스레드)의 가장 최근 임대 하네스 — [`pick_in`] 이 `T*` 안 점수 차가
///   [`STICKY_SCORE`] 안이면 그 하네스 줄을 먼저 본다.
pub const TIER_SQL_MULTI: &str = concat!(
    "with live as ( \
         select o.id, o.owner_account_id from operator o \
          where o.revoked_at is null and o.last_seen_at > now() - make_interval(secs => 120) \
       ), d as ( \
         select coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code') as harness, \
                exists (select 1 from agent_harness h0 where h0.agent_id = $1::uuid) as has_set, \
                (select s.harness from secret_turn_lease s \
                  where s.agent_id = $1::uuid and s.thread_root_id = $2::uuid and s.harness is not null \
                  order by s.created_at desc limit 1) as last_harness \
       ), inst as ( \
         select o.id, o.owner_account_id, oc.body -> 'harnesses' as hs \
           from live o left join operator_capability oc on oc.operator_id = o.id \
       ), runs as ( \
         select i.id from inst i \
           join agent_operator_allow al on al.agent_id = $1::uuid and al.operator_id = i.id \
            and exists (select 1 from agent_assignment aa where aa.agent_id = al.agent_id and aa.operator_id = al.operator_id) \
          where not exists (select 1 from agent_config g where g.account_id = $1::uuid \
              and g.credential_scope = 'personal' and g.owner_account_id is distinct from i.owner_account_id) \
       ) ",
    tier_body!(
        "cross join lateral ( \
         select lh.harness, \
                exists (select 1 from inst i where i.id = $3::uuid \
                   and (i.hs -> lh.harness ->> 'installed' = 'true' or (i.hs is null and lh.harness = d.harness))) as h_here, \
                array(select i.id from inst i \
                   where i.hs -> lh.harness ->> 'installed' = 'true' or (i.hs is null and lh.harness = d.harness)) as h_ops, \
                array(select i.id from inst i \
                   where (i.hs -> lh.harness ->> 'installed' = 'true' or (i.hs is null and lh.harness = d.harness)) \
                     and (i.id = $3::uuid or i.id in (select r.id from runs r))) as run_ops, \
                array(select i.id from inst i join runs r on r.id = i.id \
                   where i.hs -> lh.harness ->> 'installed' = 'true' or (i.hs is null and lh.harness = d.harness)) as h_run, null::uuid[] as k_run, \
                (exists (select 1 from agent_harness ah where ah.agent_id = $1::uuid and ah.harness = lh.harness) \
                   or (not d.has_set and lh.harness = d.harness)) as in_set, \
                d.last_harness \
           from d, lateral (select coalesce(x.harness, d.harness) as harness) lh \
       ) a"
    )
);

/// [`tier_body!`] 가 로그인 없음 표지를 빼는 조각.
const NO_AUTH_MARK: &str = "lm.reason <> 'auth'";

/// 로그인 없음 표지를 **알린 에이전트와 그 하네스**에만 거는 판 — 그 에이전트가 같은 줄·기기의 임대에서
/// [`super::cred_limit::LOGIN_MISSING_MINUTES`] 안에 알렸을 때만 걸린다. 알리는 하네스는 Claude Code 뿐이라, 하네스가 안 적힌 임대는
/// 그것으로 읽는다. [`super::cred_limit::login_missing_on`] 일 때만 쓴다(임대의 칸을 더 읽는다).
///
/// 임대의 때(`limit_noted_at`)는 사용 한도 알림도 적는다. 그래서 15분 안에 한도를 알렸고 그 한도가 이미 풀린 에이전트는, 이웃의 로그인
/// 없음 표지가 그 사이 서면 남은 몇 분을 같이 비켜 간다.
pub fn with_login_missing(sql: &str) -> String {
    sql.replace(
        NO_AUTH_MARK,
        &format!(
            "({NO_AUTH_MARK} or exists (select 1 from secret_turn_lease n \
                where n.agent_id = $1::uuid and n.credential_id = lm.credential_id and n.operator_id = lm.operator_id \
                  and coalesce(n.harness, 'claude-code') = a.harness \
                  and n.limit_noted_at > now() - interval '{} minutes'))",
            super::cred_limit::LOGIN_MISSING_MINUTES
        ),
    )
}

/// 고르기 문장(단일 판·집합 판 · `key_run` 이면 단일 판의 키 기기 판) — 로그인 없음 표지를 쓰는 서버면 그것을 거는 판이다.
fn tier_sql(multi: bool, key_run: bool) -> &'static str {
    static SINGLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static MULTI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let (sql, on) = match (multi, key_run) {
        (true, _) => (TIER_SQL_MULTI, &MULTI),
        (false, true) => (TIER_SQL_KEY_RUN, &KEY),
        (false, false) => (TIER_SQL, &SINGLE),
    };
    if super::cred_limit::login_missing_on() {
        on.get_or_init(|| with_login_missing(sql))
    } else {
        sql
    }
}

/// 재료를 읽는다. 목록이 비면 `None`(지금 고르기로 답한다). P2 부터 사람·에이전트 고정도 `None` 이 아니다 — 선호로 읽는다.
pub async fn load(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    lease_channel: &str,
) -> sqlx::Result<Option<Vec<TierRow>>> {
    load_with(
        conn,
        agent_id,
        thread_root_id,
        operator_id,
        lease_channel,
        false,
    )
    .await
}

/// [`load`] — `multi` 면 하네스 집합 판([`TIER_SQL_MULTI`], 후보 = (하네스, 자격)). 부르는 쪽이 [`multi_of`] 로 정한다.
pub async fn load_with(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    lease_channel: &str,
    multi: bool,
) -> sqlx::Result<Option<Vec<TierRow>>> {
    load_with_devices(
        conn,
        agent_id,
        thread_root_id,
        operator_id,
        lease_channel,
        multi,
        super::work_claim::multi_device_now(),
    )
    .await
}

/// [`load_with`] — 여러 기기 잡기(`multi_device`, X4a-2)를 부르는 쪽이 정한다(시험용). 켜져 있으면 집합 판의 `h_run` 가
/// 잡기 문장처럼 「이 기기가 배정」 조각([`super::work_claim::ASSIGNED_HERE`])을 뺀 판을 쓴다. 단일 판(`multi` 거짓)은
/// `h_run` 이 늘 `null` 이라 바뀌지 않는다 — 키 기기 판([`TIER_SQL_KEY_RUN`])의 `k_run` 만 같은 조각을 뺀다.
pub async fn load_with_devices(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    lease_channel: &str,
    multi: bool,
    multi_device: bool,
) -> sqlx::Result<Option<Vec<TierRow>>> {
    load_rows(
        conn,
        agent_id,
        Some(thread_root_id),
        operator_id,
        Some(lease_channel),
        multi,
        multi_device,
        false,
    )
    .await
}

/// [`load_with`] — `pinned` 면 턴이 이 기기로 정해졌다([`super::device_pick`]): 다른 기기는 없는 것으로 보고 단계를 센다.
/// 다른 기기에만 있는 앞 단계 줄을 기다리지 않는다.
pub async fn load_pinned(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    lease_channel: &str,
    multi: bool,
    pinned: bool,
) -> sqlx::Result<Option<Vec<TierRow>>> {
    load_rows(
        conn,
        agent_id,
        Some(thread_root_id),
        operator_id,
        Some(lease_channel),
        multi,
        super::work_claim::multi_device_now(),
        pinned,
    )
    .await
}

const LIVE_CTE_END: &str = "make_interval(secs => 120)";

/// 단계 문장의 살아 있는 기기(`live`)를 묻는 기기 하나로 좁힌 판(순수).
pub fn pinned_text(sql: &str) -> String {
    let out = sql.replacen(
        LIVE_CTE_END,
        "make_interval(secs => 120) and o.id = $3::uuid",
        1,
    );
    assert!(out.len() > sql.len(), "live cte anchor");
    out
}

fn pinned_sql(sql: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static MADE: Mutex<Option<HashMap<usize, &'static str>>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(|p| p.into_inner());
    made.get_or_insert_default()
        .entry(sql.as_ptr() as usize)
        .or_insert_with(|| Box::leak(pinned_text(sql).into_boxed_str()))
}

/// [`load_with_devices`] 의 몸통. 스레드 없는 물음([`threadless_guide`])은 스레드·채널을 `None` 으로 준다 — 채널에 묶인 키 부여와
/// 지난 하네스는 없는 것으로 읽힌다.
#[allow(clippy::too_many_arguments)]
async fn load_rows(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: Option<&str>,
    operator_id: &str,
    lease_channel: Option<&str>,
    multi: bool,
    multi_device: bool,
    pinned: bool,
) -> sqlx::Result<Option<Vec<TierRow>>> {
    use sqlx::Row as _;
    let by_device = super::exec_line_device::enforced();
    let key_run = by_device && KEY_RUN.load(std::sync::atomic::Ordering::Relaxed);
    let sql = match (multi, multi_device) {
        (true, true) => super::work_claim::multi_sql(tier_sql(true, false)),
        (false, true) if key_run => super::work_claim::multi_sql(tier_sql(false, true)),
        (multi, _) => tier_sql(multi, key_run),
    };
    let sql = if pinned { pinned_sql(sql) } else { sql };
    let rows = sqlx::query(sql)
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(operator_id)
        .bind(lease_channel)
        .bind(by_device)
        .fetch_all(&mut *conn)
        .await?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    // P2(s47) — 사람·에이전트 고정도 단계 고르기로 온다(선호는 [`load_pref`]·[`pick_with`] 가 ⓪ 로 본다).
    let _ = first;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let limited: Option<String> = r.try_get("limited")?;
        out.push(TierRow {
            row: Row {
                source: Some(Source::Default),
                id: r.try_get(0)?,
                kind: r.try_get(1)?,
                harness: r.try_get(2)?,
                configured: true,
                harness_ok: r.try_get(3)?,
                allowed: r.try_get(4)?,
                operator_id: r.try_get(5)?,
                operator_live: true,
                pool_harness: r.try_get(6)?,
                pool_name: r.try_get(7)?,
                base_url: r.try_get(8)?,
                secret_id: r.try_get(9)?,
                line_model: r.try_get("line_model")?,
                needs_model: r.try_get("needs_model")?,
                key_env: r.try_get("key_env")?,
                key_command: r.try_get("key_command")?,
                // 이 기기에서 쓰나는 `here` 가, 고른 기기가 살아 있나는 `anywhere` 가 본다.
                key_device: true,
                channel: r.try_get(10)?,
            },
            tier: r.try_get("tier")?,
            here: r.try_get("here")?,
            anywhere: r.try_get("anywhere")?,
            // `auth`(로그인 끊김) 표지도 넘김 까닭이다 — 줄에는 구독 한도로 적는다(`Limit` 은 한 갈래뿐). 옛 서버가 적은 `key_cap` 은 읽기에서 뺐다.
            limited_here: limited
                .as_deref()
                .map(|t| Limit::from_tag(t).unwrap_or(Limit::Quota)),
            usable: r.try_get("usable")?,
            capacity: r.try_get("capacity")?,
            leases: r.try_get("leases")?,
            last_harness: r.try_get("last_harness")?,
            misfit: None,
        });
    }
    // 모델과 안 맞는 줄을 표시한다. 고르기·문지기·기동 답·임대 발급이 모두 이 재료를 쓰므로 넷의 답이 같다.
    if let Some(root) = thread_root_id
        && let Some(picks) = super::model_pair::load(conn, agent_id, root).await?
    {
        for r in &mut out {
            r.misfit = super::model_pair::misfit(&r.row, &picks);
        }
    }
    Ok(Some(out))
}

/// 턴을 시작해도 되나(X4a·security C2) — 잡기와 임대 발급이 같은 판정을 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// 시작한다 — 스위치가 `on` 이 아니거나, 고정·빈 목록이거나, 이 기기에서 `T*` 줄을 쓸 수 있거나, 어느 단계도 못 써서
    /// 지금 고르기(한도 대기 길)로 가는 경우.
    Go,
    /// `T*` 에 쓸 줄은 있지만 이 기기에서는 다 바쁘거나 없다(`T_o ≠ T*`) — 이 기기는 그 일을 잡지도, 턴을 시작하지도 않는다.
    Wait { t_star: i16 },
}

/// 고른 결과 → 문지기(순수). `on` 일 때만 기다림이 문을 닫는다.
pub fn gate_of(mode: Option<Mode>, tier: Option<&Tier>) -> Gate {
    match (mode, tier) {
        (Some(Mode::On), Some(Tier::Wait { t_star })) => Gate::Wait { t_star: *t_star },
        _ => Gate::Go,
    }
}

/// 이 기기(`operator_id`)가 그 (에이전트, 스레드, 채널)의 턴을 지금 시작해도 되나 — 읽기만 한다. `mode` 가 `on` 이 아니면
/// 읽지도 않고 [`Gate::Go`] 다(꺼짐·그림자에서 잡기·발급은 그대로).
pub async fn gate_with(
    conn: &mut sqlx::PgConnection,
    mode: Option<Mode>,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    channel_id: &str,
) -> sqlx::Result<Gate> {
    gate_pinned(
        conn,
        mode,
        agent_id,
        thread_root_id,
        operator_id,
        channel_id,
        false,
    )
    .await
}

/// [`gate_with`] — `pinned` 면 이 기기 안에서만 센다([`load_pinned`]).
pub async fn gate_pinned(
    conn: &mut sqlx::PgConnection,
    mode: Option<Mode>,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    channel_id: &str,
    pinned: bool,
) -> sqlx::Result<Gate> {
    if mode != Some(Mode::On) {
        return Ok(Gate::Go);
    }
    let multi = multi_of(mode, harness_pick_enabled());
    let Some(rows) = load_pinned(
        conn,
        agent_id,
        thread_root_id,
        operator_id,
        channel_id,
        multi,
        pinned,
    )
    .await?
    else {
        return Ok(Gate::Go);
    };
    let pref = load_pref_or_none(conn, agent_id, thread_root_id, multi).await?;
    let (tier, _) = pick_with(&rows, &pref, operator_id, Some(channel_id));
    Ok(gate_of(mode, Some(&tier)))
}

/// P1(s45) — 기동 답이 쓸 줄(순수). 임대 발급과 **같은** [`pick`] 을 쓴다 — 러너의 자격 모드(키·풀·로컬)는 기동 답 하나로
/// 정해지므로, 기동 답과 임대가 같은 고르기를 써야 모드와 임대 줄이 맞는다(s42).
/// - [`Tier::Use`] → 그 줄.
/// - [`Tier::Wait`] → `T*` 안에서 이 기기에서 쓸 수 있는 줄 중 점수 1등(바쁨은 보지 않는다). 그 턴의 임대는 기다림으로
///   나가지 않고(C2) 다음 폴의 기동 답이 다시 고른다 — 여기서는 「풀리면 쓸 줄」의 모드만 알려 준다. 없으면 `None`.
/// - [`Tier::Exhausted`] → `None`(부르는 쪽이 지금 고르기로 간다 — 임대 발급도 같은 길이다).
pub fn guide(rows: &[TierRow], operator_id: &str, lease_channel: Option<&str>) -> Option<Chosen> {
    guide_with(rows, &Pref::default(), operator_id, lease_channel)
}

/// [`guide`] — P2: 선호 ⓪ 를 먼저 본다(임대 발급과 같은 [`pick_with`]).
pub fn guide_with(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<Chosen> {
    guide_with_harness(rows, pref, operator_id, lease_channel).map(|(c, _)| c)
}

/// [`guide_with`] 에 고른 줄의 하네스(`agent_exec_credential.harness`, 비면 기본 하네스)를 같이 돌려준다(H4) — 기동 답이
/// 오퍼레이터에 그 하네스를 실어, 오퍼레이터가 풀 이름을 **그 하네스의** 풀로 보고(`pool_known`) 턴 칸 답에 싣는다.
pub fn guide_with_harness(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<(Chosen, String)> {
    match pick_with(rows, pref, operator_id, lease_channel).0 {
        Tier::Use {
            chosen, harness, ..
        } => Some((chosen, harness)),
        Tier::Exhausted | Tier::Refused(_) => None,
        Tier::Wait { t_star } => {
            let lines = wait_lines(rows, pref, operator_id, lease_channel);
            let mut best: Option<(Chosen, &str, f64, bool)> = None;
            for r in lines.into_iter().map(|i| &rows[i]) {
                if r.tier != t_star || !r.here || r.limited_here.is_some() {
                    continue;
                }
                let Some(c) = fits(r, operator_id, lease_channel) else {
                    continue;
                };
                let s = score(r);
                let sub = pref.sub_first && Kind::of(r) == Some(Kind::Subscription);
                if best
                    .as_ref()
                    .is_none_or(|(_, _, b, bsub)| (sub && !bsub) || (sub == *bsub && s > *b))
                {
                    best = Some((c, r.row.harness.as_str(), s, sub));
                }
            }
            best.map(|(c, h, _, _)| (c, h.to_owned()))
        }
    }
}

/// 이 기기에 있지만 한도 표지가 선 **구독 줄**(풀·로컬) 중 목록의 첫 줄과 그 하네스(순수). 어느 단계도 못 쓰고 정한 줄이 다른
/// 기기의 것([`super::agent_exec_credential::Denial::WrongOperator`])일 때만 부르는 쪽이 쓴다: 풀 하나를 여러 기기가 같이 쓰면
/// 줄에는 한 기기만 적혀 있어, 한도에 닿은 다른 기기의 턴이 한도 대기가 아니라 「쓸 수 없는 줄」로 끝난다. 허용·하네스·있음은
/// 고를 때와 같은 판정([`fits`]·`here`)이고, 고르기가 보지 않은 줄([`lanes`])은 내지 않는다. 키 줄은 내지 않는다.
pub fn limited_line(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<(Chosen, String)> {
    seen_rows(rows, pref, operator_id, lease_channel)
        .iter()
        .filter(|r| r.here && r.limited_here.is_some() && r.row.kind.as_deref() != Some("key"))
        .find_map(|r| fits(r, operator_id, lease_channel).map(|c| (c, r.row.harness.clone())))
}

/// 어느 단계도 못 쓸 때 정한 줄 하나의 판정(`verdict`)을 마무리한다(순수) — 임대 발급과 기동 답이 같이 쓴다. 둘째 값은 정한 줄이
/// 아닌 줄로 바꿨을 때 그 줄의 하네스다.
/// - 정한 줄이 다른 기기의 것인데 이 기기에 한도에 닿은 구독이 있으면 그 줄([`limited_line`]).
/// - 정한 줄이 모델과 안 맞거나, 정한 줄도 못 쓰는데 남은 줄이 모델 때문에 빠졌으면: 모델과 맞는 이 기기의 한도 줄(키 포함)이 있으면
///   그 줄로 한도를 기다리고, 없으면 [`Denial::ModelMismatch`] 다 — 돌 수 없는 턴을 띄우지 않는다.
/// - 주인이 아닌 사람의 스레드 모델이 단계를 붙들었으면([`t_star_of`] 의 `Err`) 정한 줄과 상관없이 그 단계까지의 한도 줄만 보고,
///   없으면 [`Denial::ModelMismatch`] 다. 뒤 단계 줄은 고르지 않는다.
/// - 정한 줄이 고르기가 보지 않은 줄([`lanes`])이면 쓰지 않는다: 본 줄 가운데 이 기기의 한도 줄로 기다리고, 없으면
///   [`Denial::WrongOperator`] 다. 사람이 스레드에 고른 줄은 그대로 둔다.
/// - 그 밖에는 판정 그대로다.
///
/// 대신 고르는 줄은 고르기가 본 줄([`lanes`]) 안에서만 찾는다 — 전환에서 뺀 하네스의 줄로 넘어가 기다리지 않는다.
pub fn settle_exhausted(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
    verdict: Result<Chosen, Denial>,
) -> (Result<Chosen, Denial>, Option<String>) {
    let seen = seen_rows(rows, pref, operator_id, lease_channel);
    let held = match t_star_of(&seen, operator_id, lease_channel) {
        Some(Err(t)) => Some(t),
        _ => None,
    };
    if held.is_none()
        && verdict.as_ref().is_err_and(|d| d.off_device())
        && let Some((c, h)) = limited_line(rows, pref, operator_id, lease_channel)
    {
        return (Ok(c), Some(h));
    }
    let mismatch = match &verdict {
        Ok(c) => rows
            .iter()
            .any(|r| r.misfit.is_some() && r.row.id.as_deref() == c.id()),
        Err(_) => seen.iter().any(|r| r.misfit.is_some() && r.anywhere),
    };
    let unseen = rows.iter().any(no_switch)
        && verdict.as_ref().is_ok_and(|c| {
            pref.credential_id
                .as_deref()
                .is_none_or(|id| c.id() != Some(id))
                && !seen.iter().any(|r| r.row.id.as_deref() == c.id())
        });
    if held.is_none() && !mismatch && !unseen {
        return (verdict, None);
    }
    let none = if held.is_some() || mismatch {
        Denial::ModelMismatch
    } else {
        Denial::WrongOperator
    };
    seen.iter()
        .filter(|r| r.here && r.limited_here.is_some() && held.is_none_or(|t| r.tier <= t))
        .find_map(|r| fits(r, operator_id, lease_channel).map(|c| (c, r.row.harness.clone())))
        .map_or((Err(none), None), |(c, h)| (Ok(c), Some(h)))
}

/// 실패 글에 적을 안 맞는 짝 — 목록의 첫 줄 id 와 그 모델. 고르기가 갈 단계에 모델과 맞는 줄이 있으면 그 실패는 짝 때문이
/// 아니므로 `None` 이다. 스레드 모델이 단계를 붙들었으면 그 단계의 안 맞는 줄을 적는다. 스위치가 `on` 이 아니면 읽지 않는다.
pub async fn mismatch_now(
    pool: &sqlx::PgPool,
    agent_id: &str,
    thread_root_id: &str,
    channel_id: &str,
) -> sqlx::Result<Option<(String, super::model_pair::Misfit)>> {
    if mode() != Some(Mode::On) {
        return Ok(None);
    }
    let multi = multi_of(mode(), harness_pick_enabled());
    let mut c = pool.acquire().await?;
    // 기기를 가리지 않는 물음이라 없는 기기 id 로 읽는다 — `anywhere` 와 짝 판정만 본다.
    let rows = load_with(
        &mut c,
        agent_id,
        thread_root_id,
        NO_DEVICE,
        channel_id,
        multi,
    )
    .await?
    .unwrap_or_default();
    Ok(mismatch_of(&rows, channel_id))
}

/// 실패 글이 볼, 턴에 지정한 줄의 지금.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnNow {
    /// 못 써도 다른 줄로 넘기지 않는 지정인가([`binding_turn`]).
    pub binds: bool,
    /// 못 쓰는 까닭. 살아 있는 지정이 없거나 지금은 쓸 수 있으면 `None`.
    pub miss: Option<Miss>,
}

/// 실패 글에 적을, 턴에 지정한 줄의 지금. 기기를 가리지 않는 물음이라 그 줄이
/// 있던 기기의 한도(기기마다 다르다)는 표지를 따로 본다.
pub async fn turn_now(
    pool: &sqlx::PgPool,
    agent_id: &str,
    thread_root_id: &str,
    channel_id: &str,
) -> sqlx::Result<TurnNow> {
    let multi = multi_of(mode(), harness_pick_enabled());
    let mut c = pool.acquire().await?;
    let pref = load_pref_or_none(&mut c, agent_id, thread_root_id, multi).await?;
    let Some(turn) = &pref.turn else {
        return Ok(TurnNow::default());
    };
    let rows = load_with(
        &mut c,
        agent_id,
        thread_root_id,
        NO_DEVICE,
        channel_id,
        multi,
    )
    .await?
    .unwrap_or_default();
    let binds = binding_turn(&rows, &pref).is_some();
    let miss = turn_miss(&mut c, &rows, turn, channel_id).await?;
    Ok(TurnNow { binds, miss })
}

async fn turn_miss(
    conn: &mut sqlx::PgConnection,
    rows: &[TierRow],
    turn: &TurnPick,
    channel_id: &str,
) -> sqlx::Result<Option<Miss>> {
    let Some(id) = &turn.credential_id else {
        return Ok(Some(Miss::NotListed));
    };
    let Some(r) = rows.iter().find(|r| r.row.id.as_deref() == Some(id)) else {
        return Ok(Some(Miss::NotListed));
    };
    if r.misfit.is_some() {
        return Ok(Some(Miss::Model));
    }
    if judged(r, device_of(r, NO_DEVICE), Some(channel_id)).is_none() {
        return Ok(Some(Miss::NoHarness));
    }
    if r.anywhere {
        return Ok(None);
    }
    let limited: bool = sqlx::query_scalar(
        "select exists (select 1 from exec_credential_limit where credential_id = $1::uuid and until > now())",
    )
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(Some(if limited {
        Miss::Limited
    } else {
        Miss::NotHere
    }))
}

const NO_DEVICE: &str = "00000000-0000-0000-0000-000000000000";

/// [`mismatch_now`] 의 판정(순수).
pub fn mismatch_of(
    rows: &[TierRow],
    channel_id: &str,
) -> Option<(String, super::model_pair::Misfit)> {
    let held = match t_star_of(rows, NO_DEVICE, Some(channel_id)) {
        Some(Ok(_)) => return None,
        Some(Err(t)) => Some(t),
        None => None,
    };
    rows.iter()
        .filter(|r| r.row.allowed && r.row.harness_ok)
        .filter(|r| {
            held.is_none_or(|t| r.tier == t && r.misfit.as_ref().is_some_and(|m| m.holds_tier))
        })
        .find_map(|r| Some((r.row.id.clone()?, r.misfit.clone()?)))
}

/// 기다림인데 `T*` 의 줄이 **이 기기에 하나도 없는가**(순수) — 그러면 그 단계. [`guide_with_harness`] 가 줄을 못 내는 기다림이
/// 이것이다(`T*` 줄이 다른 기기에만 있다). 임대 발급([`gate_with`])은 같은 고르기로 기다림(409)을 낸다 — 기동 답이 여기서
/// 다른 줄을 판정해 거절하면 러너는 그 기다림까지 가지 못한다.
pub fn waits_off_device(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Option<i16> {
    match pick_with(rows, pref, operator_id, lease_channel).0 {
        Tier::Wait { t_star }
            if guide_with_harness(rows, pref, operator_id, lease_channel).is_none() =>
        {
            Some(t_star)
        }
        _ => None,
    }
}

/// 스레드 임대를 잡으려는 기기.
#[derive(Debug, Clone, Copy)]
pub struct ClaimAsk<'a> {
    pub agent: &'a str,
    pub channel: &'a str,
    pub root: &'a str,
    pub holder: &'a str,
    pub work: &'a str,
    pub operator: &'a str,
}

/// 이 holder 가 이 (스레드, 작업)의 임대 줄을 이미 쥐고 있나 — 도는 턴의 하트비트는 양보하지 않는다.
const CLAIM_HOLDS_SQL: &str = "select exists (select 1 from agent_thread_claim c \
      where c.agent_id = $1::uuid and c.channel_id = $2::uuid and c.thread_root_id = $3::uuid \
        and c.holder = $4 and c.work_key = $5)";

/// 새 스레드 임대를 다른 기기에 양보하나 — 이 기기에는 `T*` 줄이 없고([`waits_off_device`]) 그 줄을 쓸 수 있는, 이 에이전트를
/// 잡을 자격이 있는 살아 있는 다른 기기가 있을 때만 참이다. 잡게 두면 이 기기의 러너가 턴 자리에서 거절당해 실패 글을 올리고
/// 요청을 닫아, 쓸 줄이 있는 기기가 받을 일이 없어진다. 그런 기기가 없으면 거짓이다 — 잡고 지금처럼 실패를 알린다.
/// 읽기만 한다. 자격·부여는 넓히지 않는다(잡기를 줄이기만 한다).
pub async fn yields_claim(conn: &mut sqlx::PgConnection, ask: ClaimAsk<'_>) -> sqlx::Result<bool> {
    let holds: bool = sqlx::query_scalar(CLAIM_HOLDS_SQL)
        .bind(ask.agent)
        .bind(ask.channel)
        .bind(ask.root)
        .bind(ask.holder)
        .bind(ask.work)
        .fetch_one(&mut *conn)
        .await?;
    if holds {
        return Ok(false);
    }
    let multi = multi_of(Some(Mode::On), harness_pick_enabled());
    let ch = Some(ask.channel);
    let Some(rows) = load_with_devices(
        conn,
        ask.agent,
        ask.root,
        ask.operator,
        ask.channel,
        multi,
        true,
    )
    .await?
    else {
        return Ok(false);
    };
    let pref = load_pref_or_none(conn, ask.agent, ask.root, multi).await?;
    if waits_off_device(&rows, &pref, ask.operator, ch).is_none() {
        return Ok(false);
    }
    let others: Vec<String> = sqlx::query_scalar(super::work_claim::multi_sql(
        super::work_claim::OTHER_DEVICES_SQL,
    ))
    .bind(ask.agent)
    .bind(ask.operator)
    .bind(LIVE_SECS as i32)
    .fetch_all(&mut *conn)
    .await?;
    for other in others {
        let rows =
            load_with_devices(conn, ask.agent, ask.root, &other, ask.channel, multi, true).await?;
        if rows.is_some_and(|r| guide_with(&r, &pref, &other, ch).is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 양보를 이어 가는 상한. 이 시간이 지나도 아무도 그 스레드를 잡지 않았으면 더 양보하지 않는다 — 양보받을 기기가 배정을 거절 중이거나
/// 턴 자리가 찼으면 서버는 그것을 모르므로, 물은 기기가 잡아 실패를 알린다(요청이 말없이 남지 않게).
pub const YIELD_MAX: std::time::Duration = std::time::Duration::from_secs(120);
/// 이만큼 다시 묻지 않은 양보는 끝난 것으로 보고 새로 센다. 러너가 다시 묻는 가장 긴 간격(pull 물러서기 10분)보다 길어야 한다.
pub const YIELD_GAP: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// 양보 표에 두는 열쇠 수 상한.
const YIELDS_MAX: usize = 2048;

/// (에이전트, 채널, 스레드)마다 양보를 시작한 때와 마지막으로 물은 때. 프로세스 메모리다 — 서버가 다시 뜨거나 여럿이면 저마다 새로
/// 세고, 그래도 저마다 [`YIELD_MAX`] 에서 끝난다.
#[derive(Debug, Default)]
pub struct YieldClock(std::collections::HashMap<String, (std::time::Instant, std::time::Instant)>);

impl YieldClock {
    fn key(agent: &str, channel: &str, root: &str) -> String {
        format!("{agent}/{channel}/{root}").to_ascii_lowercase()
    }

    /// 아직 양보해도 되나. 처음 묻는 것이면 여기서부터 센다.
    fn may_yield(&mut self, key: String, now: std::time::Instant) -> bool {
        if self.0.len() >= YIELDS_MAX && !self.0.contains_key(&key) {
            self.0
                .retain(|_, (_, last)| now.saturating_duration_since(*last) <= YIELD_GAP);
            // 그래도 찼으면 가장 오래 안 물은 것 하나만 뺀다 — 이 표는 모든 에이전트가 함께 쓴다. 전부 지우면 상관없는
            // 에이전트의 시간까지 처음부터 다시 센다.
            if self.0.len() >= YIELDS_MAX
                && let Some(oldest) = self
                    .0
                    .iter()
                    .min_by_key(|(_, (_, last))| *last)
                    .map(|(k, _)| k.clone())
            {
                self.0.remove(&oldest);
            }
        }
        let e = self.0.entry(key).or_insert((now, now));
        if now.saturating_duration_since(e.1) > YIELD_GAP {
            e.0 = now;
        }
        e.1 = now;
        now.saturating_duration_since(e.0) < YIELD_MAX
    }

    /// 누가 그 스레드를 잡았다 — 다음 양보는 새로 센다.
    pub fn forget(&mut self, agent: &str, channel: &str, root: &str) {
        self.0.remove(&Self::key(agent, channel, root));
    }
}

static YIELDS: std::sync::LazyLock<std::sync::Mutex<YieldClock>> =
    std::sync::LazyLock::new(Default::default);

fn yields() -> std::sync::MutexGuard<'static, YieldClock> {
    YIELDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 스레드 임대가 잡혔다(하트비트 포함) — 그 스레드의 양보 시계를 지운다.
pub fn claim_held(agent: &str, channel: &str, root: &str) {
    yields().forget(agent, channel, root);
}

/// 다른 holder 가 이 스레드에 산 임대를 쥐고 있나 — 다른 기기가 돌리는 중이면 양보 시간을 세지 않는다.
const CLAIM_BUSY_SQL: &str = "select exists (select 1 from agent_thread_claim c \
      where c.agent_id = $1::uuid and c.channel_id = $2::uuid and c.thread_root_id = $3::uuid \
        and c.holder <> $4 and c.expires_at > now())";

/// 이 스레드에서 이 에이전트를 부른, 아직 안 닫힌 깨움 가운데 가장 오래된 것의 나이(초). 없으면 `null`.
const OLDEST_CALL_SQL: &str = "select extract(epoch from now() - min(w.created_at))::float8 \
       from wake w join message m on m.id = w.message_id \
      where w.account_id = $1::uuid and w.state in ('pending', 'delivered') \
        and m.channel_id = $2::uuid and coalesce(m.thread_root_id, m.id) = $3::uuid";

/// [`yields_claim`] 에 시간 상한([`YIELD_MAX`])을 씌운 판정. 시계는 스레드마다 하나라, 앞 요청이 아무도 안 잡은 채 사라지거나 다른
/// 서버에서 잡혔으면 앞 요청의 시간이 남아 있다 — 상한이 지났어도 기다리는 요청이 모두 상한보다 새것이면 더 양보한다.
pub async fn yields_claim_within(
    conn: &mut sqlx::PgConnection,
    ask: ClaimAsk<'_>,
    clock: &std::sync::Mutex<YieldClock>,
    now: std::time::Instant,
) -> sqlx::Result<bool> {
    if !yields_claim(conn, ask).await? {
        return Ok(false);
    }
    let busy: bool = sqlx::query_scalar(CLAIM_BUSY_SQL)
        .bind(ask.agent)
        .bind(ask.channel)
        .bind(ask.root)
        .bind(ask.holder)
        .fetch_one(&mut *conn)
        .await?;
    {
        let mut clock = clock.lock().unwrap_or_else(|e| e.into_inner());
        if busy {
            clock.forget(ask.agent, ask.channel, ask.root);
            return Ok(true);
        }
        if clock.may_yield(YieldClock::key(ask.agent, ask.channel, ask.root), now) {
            return Ok(true);
        }
    }
    let oldest: Option<f64> = sqlx::query_scalar(OLDEST_CALL_SQL)
        .bind(ask.agent)
        .bind(ask.channel)
        .bind(ask.root)
        .fetch_one(&mut *conn)
        .await?;
    Ok(oldest.is_some_and(|age| age < YIELD_MAX.as_secs_f64()))
}

/// 이 잡는 쪽이 그 잡기를 이미 쥐고 있나(하트비트인가).
pub async fn holds_claim(pool: &sqlx::PgPool, ask: &ClaimAsk<'_>) -> sqlx::Result<bool> {
    sqlx::query_scalar(CLAIM_HOLDS_SQL)
        .bind(ask.agent)
        .bind(ask.channel)
        .bind(ask.root)
        .bind(ask.holder)
        .bind(ask.work)
        .fetch_one(pool)
        .await
}

/// [`yields_claim_within`] — 여러 기기 잡기가 켜졌고([`super::work_claim::multi_device_now`]) 오퍼레이터를 거친 요청일 때만 본다.
/// 읽기가 실패하면 양보하지 않는다(잡기는 지금 그대로, 턴 발급이 자격을 다시 본다) — 로그 한 줄.
pub async fn yields_claim_now(pool: &sqlx::PgPool, ask: ClaimAsk<'_>) -> bool {
    if !super::work_claim::multi_device_now() {
        return false;
    }
    let res = async {
        let mut conn = pool.acquire().await?;
        yields_claim_within(&mut conn, ask, &YIELDS, std::time::Instant::now()).await
    }
    .await;
    res.unwrap_or_else(|e| {
        eprintln!(
            "front: thread claim yield read failed — claim let through ({})",
            crate::db_trace::kind(&e)
        );
        false
    })
}

/// 기동 답의 단계 고르기 결과([`startup_guide`]).
#[derive(Debug, Clone, PartialEq)]
pub enum StartupGuide {
    /// 쓸 줄(지금 쓰거나, 바쁨이 풀리면 쓸 줄)과 그 하네스.
    Line(Chosen, Option<String>),
    /// 기다림인데 `T*` 의 줄이 이 기기에 없다([`waits_off_device`]).
    WaitOffDevice { t_star: i16 },
    /// 어느 단계도 못 쓴다 — 부르는 쪽이 정한 줄을 판정한 뒤 이 재료로 마무리한다([`settle_exhausted`]). 셋째 값은 줄 하네스 판인가.
    Exhausted(Vec<TierRow>, Pref, bool, String),
    /// 「꼭 이 연결로」 지정한 줄을 쓸 수 없다 — 다른 줄을 판정하지 않는다.
    Refused(Miss),
    /// 턴 답인데 지정 때문에 기다려야 한다(다른 줄로 넘기지 않는 지정([`stays`])의 줄이 다른 기기에만 있음 · 지정을 못 읽음). 임대가 이미 나가 기다릴 수
    /// 없으므로 거절한다 — 정한 줄로 대신 돌지 않는다.
    Held,
}

/// 기동 답의 채널 — 스레드 뿌리 글의 채널(임대 발급은 임대의 채널을 쓴다. 키 부여의 채널 조건이 같아야 둘이 맞는다).
pub const ROOT_CHANNEL_SQL: &str =
    "select channel_id::text from message where id = $1::uuid and deleted_at is null";

/// P1(s45) — 기동 답의 단계 고르기(P2: 선호 ⓪ 포함). 스위치가 `on` 이 아니거나, 스레드가 없거나, 빈 목록이거나, 어느
/// 줄도 고르지 못하면 `None`(어느 단계도 못 쓰면 [`StartupGuide::Exhausted`]) — 부르는 쪽이 정한 줄(고정 줄·기본 줄)로 간다.
/// 읽기만 한다.
/// 턴 답은 임대의 채널(`lease_channel`)을 준다 — 기동 답은 뿌리 글의 채널로 본다.
/// 줄을 못 낸 까닭 중 「기다림인데 이 기기에 `T*` 줄이 없음」은 [`StartupGuide::WaitOffDevice`] 로 따로 알린다 — 부르는 쪽(기동 답)이
/// 그때 무엇을 답할지 정한다.
pub async fn startup_guide(
    pool: &sqlx::PgPool,
    agent_id: &str,
    thread_root_id: Option<&str>,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> sqlx::Result<Option<StartupGuide>> {
    let (Some(Mode::On), Some(root)) = (mode(), thread_root_id) else {
        return Ok(None);
    };
    let mut c = pool.acquire().await?;
    let channel: Option<String> = match lease_channel {
        Some(ch) => Some(ch.to_owned()),
        None => {
            sqlx::query_scalar(ROOT_CHANNEL_SQL)
                .bind(root)
                .fetch_optional(&mut *c)
                .await?
        }
    };
    let Some(channel) = channel else {
        return Ok(None);
    };
    let multi = multi_of(mode(), harness_pick_enabled());
    let pinned = super::device_pick::pinned(&mut c, agent_id, root, operator_id).await?;
    let Some(rows) =
        load_pinned(&mut c, agent_id, root, operator_id, &channel, multi, pinned).await?
    else {
        return Ok(None);
    };
    let pref = load_pref_or_none(&mut c, agent_id, root, multi).await?;
    let tier = pick_with(&rows, &pref, operator_id, Some(&channel)).0;
    let held = lease_channel.is_some() && matches!(tier, Tier::Wait { .. });
    if held && pref.unread {
        return Ok(Some(StartupGuide::Held));
    }
    // H4 — 하네스는 줄 하네스 판(`multi`)에서만 싣는다. 아니면 늘 기본 하네스라 오퍼레이터의 정의 하네스와 같다(답 모양 그대로).
    if let Some((c, h)) = guide_with_harness(&rows, &pref, operator_id, Some(&channel)) {
        return Ok(Some(StartupGuide::Line(c, multi.then_some(h))));
    }
    if let Tier::Refused(m) = tier {
        return Ok(Some(StartupGuide::Refused(m)));
    }
    if held && pref.turn.as_ref().is_some_and(|t| stays(&rows, t)) {
        return Ok(Some(StartupGuide::Held));
    }
    if let Some(t_star) = waits_off_device(&rows, &pref, operator_id, Some(&channel)) {
        return Ok(Some(StartupGuide::WaitOffDevice { t_star }));
    }
    Ok(Some(StartupGuide::Exhausted(rows, pref, multi, channel)))
}

/// 에이전트의 기본 하네스 — [`TIER_SQL`] 의 `a.harness` 와 같은 값.
const BASE_HARNESS_SQL: &str = "select coalesce((select g.harness from agent_config g \
     where g.account_id = $1::uuid), 'claude-code')";

/// 스레드 없는 물음의 후보(순수) — 기본 하네스로 도는 **구독 줄**(풀·로컬)만. 정리 회차는 기본 하네스로만 돌아 다른 하네스의
/// 줄을 받으면 실패한다. 키 줄은 후보가 아니다(값은 턴 임대로만 열린다).
pub fn threadless_rows(rows: Vec<TierRow>, base_harness: &str) -> Vec<TierRow> {
    rows.into_iter()
        .filter(|r| r.row.harness == base_harness && r.row.kind.as_deref() != Some("key"))
        .collect()
}

/// 스레드 없는 물음(정리 회차·러너 기동)의 고르기 — [`threadless_rows`] 를 스레드 턴과 같은 단계 규칙([`guide_with_harness`])으로
/// 고른다. 기본 표지(`is_default`)는 보지 않는다. 스위치가 `on` 이 아니거나 이 기기에서 쓸 줄이 없으면 `None` 이다 — 스레드 턴과 달리
/// 「이 기기에 없는 기다림」을 따로 알리지 않는다: 정리 회차에는 기다림을 낼 임대가 없어, 그 답(로컬)이면 이 기기 로그인으로 돌아 버린다.
/// 둘째 값은 이 기기에서 쓸 줄이 없을 때의 한도 줄([`limited_line`])인가 — 부르는 쪽이 정한 줄이 다른 기기의 것일 때만 쓴다.
pub async fn threadless_guide(
    pool: &sqlx::PgPool,
    agent_id: &str,
    operator_id: &str,
) -> sqlx::Result<Option<((Chosen, Option<String>), bool)>> {
    if mode() != Some(Mode::On) {
        return Ok(None);
    }
    let multi = multi_of(mode(), harness_pick_enabled());
    let mut c = pool.acquire().await?;
    let device = super::work_claim::multi_device_now();
    let Some(rows) = load_rows(
        &mut c,
        agent_id,
        None,
        operator_id,
        None,
        multi,
        device,
        false,
    )
    .await?
    else {
        return Ok(None);
    };
    let base: String = sqlx::query_scalar(BASE_HARNESS_SQL)
        .bind(agent_id)
        .fetch_one(&mut *c)
        .await?;
    let rows = threadless_rows(rows, &base);
    Ok(
        guide_with_harness(&rows, &Pref::default(), operator_id, None)
            .map(|l| (l, false))
            .or_else(|| limited_line(&rows, &Pref::default(), operator_id, None).map(|l| (l, true)))
            .map(|((c, h), limited)| ((c, multi.then_some(h)), limited)),
    )
}

// ---------------------------------------------------------------------------------------------
// P2(s47) — 스레드 고정 → 선호(D4·D5). harkroom://message/5deacf38-54d7-4ddb-895a-779f3e3dd5ad
// ---------------------------------------------------------------------------------------------

/// 스레드 선호 — 사람·에이전트가 고른 자격 줄과 스레드 모델의 하네스. 둘 다 없으면 선호 없음.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pref {
    pub credential_id: Option<String>,
    /// 그 줄을 에이전트 주인이 골랐나. 모르면 거짓이다.
    pub by_owner: bool,
    pub harness: Option<String>,
    /// 에이전트가 이 턴에 지정한 줄([`super::run_pick`]).
    pub turn: Option<TurnPick>,
    /// 사람이 정한 에이전트의 선호 종류.
    pub kind: Option<Kind>,
    /// 같은 단계 안에서 구독을 먼저 쓴다. 위 둘과 함께 스위치가 켜졌을 때만 참이다.
    pub sub_first: bool,
    /// 이 턴의 지정을 못 읽었다 — 있는지 모르므로 없는 것으로 보고 고르지 않는다. 사람이 스레드에 고른 줄로 돌 수 있을 때만 시작하고,
    /// 아니면 기다린다. 스위치가 켜졌을 때만 참이다.
    pub unread: bool,
}

impl Pref {
    pub fn is_empty(&self) -> bool {
        self.credential_id.is_none()
            && self.harness.is_none()
            && self.turn.is_none()
            && self.kind.is_none()
            && !self.unread
    }
}

/// 선호가 빗나간 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miss {
    /// 선호한 자격 줄이 허용 목록에 없다(지워짐·빠짐).
    NotListed,
    /// 선호한 하네스가 에이전트의 하네스 집합에 없거나, 그 자격 줄과 맞지 않는다.
    NoHarness,
    /// 한도 표지(사용 한도·키 상한·로그인 끊김)가 살아 있다.
    Limited,
    /// 이 기기에서 못 쓴다(기기에 하네스 없음·다른 기기의 줄·비밀 부여 없음·로그인 없음).
    NotHere,
    /// 쓸 수 있지만 바쁘다(D5 — 기다리지 않는다).
    Busy,
    /// 그 줄에서 쓸 수 없다고 아는 모델이다.
    Model,
}

impl Miss {
    pub fn tag(self) -> &'static str {
        match self {
            Miss::NotListed => "not_listed",
            Miss::NoHarness => "no_harness",
            Miss::Limited => "limited",
            Miss::NotHere => "not_here",
            Miss::Busy => "busy",
            Miss::Model => "model",
        }
    }
}

/// 선호를 본 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefOut {
    /// 선호가 없다 — 단계 규칙 그대로.
    Unset,
    /// 선호한 줄로 돈다.
    Hit,
    /// 선호를 못 써서 단계 규칙으로 골랐다.
    Miss(Miss),
    /// 턴에 지정한 줄로 돈다.
    TurnHit,
    /// 턴에 지정한 줄을 못 써서 아래 차례로 골랐다.
    TurnMiss(Miss),
    /// 선호 종류의 줄로 돈다.
    KindHit,
    /// 선호 종류를 못 써서 단계 규칙으로 골랐다.
    KindMiss(Miss),
}

/// 선호 ⓪(순수) — 선호에 맞는 줄 중 이 기기에서 지금 쓸 수 있고 바쁘지 않은 줄의 점수 1등. 없으면 까닭.
pub fn prefer(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Result<usize, Miss> {
    let cred_ok = |r: &TierRow| {
        pref.credential_id
            .as_deref()
            .is_none_or(|id| r.row.id.as_deref() == Some(id))
    };
    let harness_ok = |r: &TierRow| pref.harness.as_deref().is_none_or(|h| r.row.harness == h);
    let cands: Vec<usize> = (0..rows.len())
        .filter(|&i| cred_ok(&rows[i]) && harness_ok(&rows[i]))
        .collect();
    if cands.is_empty() {
        return Err(
            if pref.credential_id.is_some() && !rows.iter().any(cred_ok) {
                Miss::NotListed
            } else {
                Miss::NoHarness
            },
        );
    }
    let mut best: Option<(usize, f64)> = None;
    let (mut limited, mut busy_seen) = (false, false);
    for &i in &cands {
        let r = &rows[i];
        if fits(r, operator_id, lease_channel).is_none() || !r.here {
            continue;
        }
        if r.limited_here.is_some() {
            limited = true;
            continue;
        }
        if busy(r) {
            busy_seen = true;
            continue;
        }
        let s = score(r);
        if best.is_none_or(|(_, b)| s > b) {
            best = Some((i, s));
        }
    }
    if let Some((i, _)) = best {
        return Ok(i);
    }
    if cands.iter().all(|&i| rows[i].misfit.is_some()) {
        return Err(Miss::Model);
    }
    // 한도 표지는 「이 기기에서 쓸 수 있음」 판정 전에도 보인다 — 키·기기 없는 로컬의 한도는 `here` 와 무관하다.
    if limited || cands.iter().any(|&i| rows[i].limited_here.is_some()) {
        return Err(Miss::Limited);
    }
    Err(if busy_seen { Miss::Busy } else { Miss::NotHere })
}

/// 선호 ⓪ → 단계 규칙(순수). 임대 발급·문지기·기동 답이 모두 이것을 쓴다(고르는 함수 하나, P1).
///
/// 단계를 건너뛰는 선호는 **자격 선호뿐**이다(소유자 결정 a) — 1단계 밖 자격을 스레드에 고르는 것은 에이전트 주인만
/// 할 수 있다(X3b `thread_credential`). 하네스 선호(스레드 모델의 하네스)는 채널 멤버·다른 에이전트가 모델을 고르기만 해도
/// 적히므로 단계 규칙이 고른 `T*` 안에서만 본다([`pick_in`]) — 그 단계에 그 하네스 줄이 없으면 버리고 `T*` 안에서 고른다.
pub fn pick_with(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> (Tier, PrefOut) {
    if pref.credential_id.is_some() {
        return match prefer(rows, pref, operator_id, lease_channel) {
            Ok(index) => {
                let chosen =
                    fits(&rows[index], operator_id, lease_channel).expect("prefer checked fit");
                (
                    Tier::Use {
                        index,
                        chosen,
                        harness: rows[index].row.harness.clone(),
                        t_star: rows[index].tier,
                        // 선호로 고른 줄은 넘김이 아니다 — 단계 넘어감 줄을 달지 않는다.
                        over: None,
                    },
                    PrefOut::Hit,
                )
            }
            Err(m) => {
                // 고른 연결이 전환에서 뺀 하네스면 턴 지정으로도 넘기지 않는다([`lanes`] 가 그 줄 하나만 남긴다).
                let own = no_switch_line(rows, pref.credential_id.as_deref()).is_some();
                let (tier, out) = if own {
                    pick_kind(rows, pref, operator_id, lease_channel)
                } else {
                    // 고른 연결의 한도 때문에 그런 줄로 가지도 않는다.
                    pick_below(rows, pref, operator_id, lease_channel, m == Miss::Limited)
                };
                // 칩이 빗나간 뒤에도 턴 지정이 정했으면 그쪽을 알린다.
                let out = match out {
                    PrefOut::TurnHit | PrefOut::TurnMiss(_) => out,
                    _ => PrefOut::Miss(m),
                };
                (tier, out)
            }
        };
    }
    pick_below(rows, pref, operator_id, lease_channel, false)
}

/// 칩 아래의 차례(순수) — 턴 지정 → 선호 종류 → 단계 규칙. 앞의 둘이 없으면 단계 규칙 그대로다.
/// `chip_limited` 면 칩이 고른 연결이 한도라, 턴 지정이라도 전환에서 뺀 하네스의 줄로는 가지 않는다.
fn pick_below(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
    chip_limited: bool,
) -> (Tier, PrefOut) {
    if pref.unread {
        let t_star = rows.iter().map(|r| r.tier).min().unwrap_or(1);
        return (Tier::Wait { t_star }, PrefOut::Unset);
    }
    let Some(turn) = &pref.turn else {
        return pick_kind(rows, pref, operator_id, lease_channel);
    };
    // 스레드 모델의 하네스는 보지 않는다 — 에이전트가 줄을 콕 집었고, 하네스는 그 줄의 것이다.
    let asked = turn.as_pref();
    let own = no_switch_line(rows, turn.credential_id.as_deref()).is_some();
    let miss = if asked.credential_id.is_none() {
        Miss::NotListed
    } else if own && chip_limited {
        return (
            Tier::Refused(Miss::Limited),
            PrefOut::TurnMiss(Miss::Limited),
        );
    } else {
        match prefer(rows, &asked, operator_id, lease_channel) {
            Ok(index) => {
                return (
                    Tier::Use {
                        index,
                        chosen: fits(&rows[index], operator_id, lease_channel)
                            .expect("prefer checked fit"),
                        harness: rows[index].row.harness.clone(),
                        t_star: rows[index].tier,
                        over: None,
                    },
                    PrefOut::TurnHit,
                );
            }
            Err(m) => m,
        }
    };
    // 전환에서 뺀 하네스의 줄을 지정했으면 「꼭 이 연결로」가 아니어도 다른 줄로 넘기지 않는다.
    if !turn.required && !own {
        let (tier, _) = pick_kind(rows, pref, operator_id, lease_channel);
        // 「어느 단계도 못 씀」이면 부르는 쪽이 정한 줄(목록의 첫 줄)로 간다 — 그 줄이 전환에서 뺀 하네스면 거기로 넘기지 않는다.
        let tier = match tier {
            Tier::Exhausted
                if miss == Miss::Limited && pref.credential_id.is_none() && no_switch(&rows[0]) =>
            {
                Tier::Refused(miss)
            }
            t => t,
        };
        return (tier, PrefOut::TurnMiss(miss));
    }
    // 그 줄을 쓸 수 있는 기기가 켜져 있으면(이 기기의 자리가 찼을 때 포함) 그 자리를 기다린다.
    let waits = rows.iter().find(|r| {
        turn.credential_id.is_some()
            && r.row.id == turn.credential_id
            && r.anywhere
            && fits_anywhere(r, operator_id, lease_channel).is_some()
    });
    let tier = match waits {
        Some(r) => Tier::Wait { t_star: r.tier },
        None => Tier::Refused(miss),
    };
    (tier, PrefOut::TurnMiss(miss))
}

/// 선호 종류의 줄만 놓고 단계 규칙으로 고른다(순수). 그 종류의 줄이 어디서도 못 쓰는 것이면 까닭 — 부르는 쪽이 전체에서 다시 고른다.
/// 그 종류의 줄을 다른 기기만 쓸 수 있으면 단계 규칙처럼 기다린다.
fn within_kind(
    rows: &[TierRow],
    kind: Kind,
    harness: Option<&str>,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Result<Tier, Miss> {
    let (at, sub): (Vec<usize>, Vec<TierRow>) = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| Kind::of(r) == Some(kind))
        .map(|(i, r)| (i, r.clone()))
        .unzip();
    if sub.is_empty() {
        return Err(Miss::NotListed);
    }
    match pick_ranked(&sub, operator_id, lease_channel, harness, false).0 {
        Tier::Use {
            index,
            chosen,
            harness,
            t_star,
            over,
        } => Ok(Tier::Use {
            index: at[index],
            chosen,
            harness,
            t_star,
            over,
        }),
        Tier::Exhausted if sub.iter().any(|r| r.limited_here.is_some()) => Err(Miss::Limited),
        Tier::Exhausted if sub.iter().any(|r| r.misfit.is_some()) => Err(Miss::Model),
        Tier::Exhausted => Err(Miss::NotHere),
        t => Ok(t),
    }
}

fn pick_kind(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> (Tier, PrefOut) {
    on_lines(rows, lanes(rows, pref, operator_id, lease_channel), |r| {
        pick_kind_in(r, pref, operator_id, lease_channel)
    })
}

/// [`pick_kind`] — 볼 줄을 이미 거른 뒤.
fn pick_kind_in(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> (Tier, PrefOut) {
    let harness = pref.harness.as_deref();
    let missed = match pref.kind {
        None => None,
        Some(k) => match within_kind(rows, k, harness, operator_id, lease_channel) {
            Ok(t) => return (t, PrefOut::KindHit),
            Err(m) => Some(m),
        },
    };
    let (tier, h) = pick_ranked(rows, operator_id, lease_channel, harness, pref.sub_first);
    if let Some(m) = missed {
        return (tier, PrefOut::KindMiss(m));
    }
    let out = match h {
        None => PrefOut::Unset,
        Some(Ok(())) => PrefOut::Hit,
        Some(Err(m)) => PrefOut::Miss(m),
    };
    (tier, out)
}

/// 기다림이 기다리는 줄의 자리(순수) — 「꼭 이 연결로」면 그 줄, 선호 종류를 쓸 수 있으면 그 종류, 아니면 그 단계의 모든 줄.
/// 고르기가 보지 않은 줄([`lanes`])은 기다리지도 않는다.
fn wait_lines(
    rows: &[TierRow],
    pref: &Pref,
    operator_id: &str,
    lease_channel: Option<&str>,
) -> Vec<usize> {
    if let Some(t) = binding_turn(rows, pref) {
        return (0..rows.len())
            .filter(|&i| rows[i].row.id == t.credential_id)
            .collect();
    }
    let seen =
        lanes(rows, pref, operator_id, lease_channel).unwrap_or_else(|| (0..rows.len()).collect());
    let kept: Vec<TierRow> = seen.iter().map(|&i| rows[i].clone()).collect();
    let kind = pref.kind.filter(|k| {
        within_kind(
            &kept,
            *k,
            pref.harness.as_deref(),
            operator_id,
            lease_channel,
        )
        .is_ok()
    });
    seen.into_iter()
        .filter(|&i| kind.is_none() || Kind::of(&rows[i]) == kind)
        .collect()
}

/// 선호를 읽는다. `turn` 고정은 선호가 아니다(D3). 하네스 선호는 하네스 집합 판(`multi`)에서만 본다 — 첫 하네스 하나로
/// 고르는 판에서는 고를 하네스가 하나뿐이라 선호가 고르기를 바꾸지 못하므로 읽지 않는다.
pub const PREF_SQL: &str = "select p.credential_id::text, coalesce(p.set_by = \
       (select g.owner_account_id from agent_config g where g.account_id = p.agent_id), false) \
     from thread_agent_credential p \
     where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid and p.set_by_kind in ('human', 'agent')";

/// 연결까지 고른 스레드 모델(`credential_id`)은 뺀다 — 그 하네스는 그 연결의 것이고, 뒤에 다른 연결을 고르면 그 연결을 막는다.
pub const PREF_HARNESS_SQL: &str = "select m.harness from thread_agent_model m \
     where m.agent_id = $1::uuid and m.thread_root_id = $2::uuid and m.credential_id is null";

pub async fn load_pref(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    multi: bool,
) -> sqlx::Result<Pref> {
    let chip: Option<(Option<String>, bool)> = sqlx::query_as(PREF_SQL)
        .bind(agent_id)
        .bind(thread_root_id)
        .fetch_optional(&mut *conn)
        .await?;
    let (credential_id, by_owner) = chip.unwrap_or_default();
    let harness: Option<String> = if multi {
        sqlx::query_scalar(PREF_HARNESS_SQL)
            .bind(agent_id)
            .bind(thread_root_id)
            .fetch_optional(&mut *conn)
            .await?
            .flatten()
    } else {
        None
    };
    // 꺼져 있으면 표를 읽지 않는다.
    let sub_first = run_pick::on(agent_id);
    let mut pref = Pref {
        credential_id,
        by_owner,
        harness,
        sub_first,
        ..Pref::default()
    };
    if sub_first {
        load_run_pick(conn, agent_id, thread_root_id, &mut pref).await?;
    }
    Ok(pref)
}

/// 턴 지정과 선호 종류를 `pref` 에 채운다. 저장점을 따로 둔다 — 못 읽어도 사람이 스레드에 고른 연결은 남는다. 지정을 못 읽으면
/// [`Pref::unread`] 이고, 선호 종류만 못 읽으면 정하지 않은 것으로 본다.
async fn load_run_pick(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    pref: &mut Pref,
) -> sqlx::Result<()> {
    use sqlx::Connection as _;
    let mut sp = conn.begin().await?;
    pref.unread = true;
    let read = async {
        pref.turn = run_pick::load_live(&mut sp, agent_id, thread_root_id).await?;
        pref.unread = false;
        pref.kind = run_pick::load_kind(&mut sp, agent_id).await?;
        Ok::<_, sqlx::Error>(())
    }
    .await;
    match read {
        Ok(()) => sp.commit().await,
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: turn credential pick read failed ({})",
                crate::db_trace::kind(&e)
            );
            Ok(())
        }
    }
}

/// [`load_pref`] 를 안쪽 저장점에서 읽는다 — 읽기가 실패해도 바깥 tx(임대 발급)를 깨뜨리지 않고 선호 없음으로 간다.
/// 임대 발급·문지기·기동 답이 모두 이것을 써서, 읽기 실패 때도 셋이 같은 답을 낸다. 연결 고르기가 켜져 있으면 지정도 못 읽은 것이라
/// 선호 없음이 아니라 [`Pref::unread`] 다.
pub async fn load_pref_or_none(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    multi: bool,
) -> sqlx::Result<Pref> {
    use sqlx::Connection as _;
    let mut sp = conn.begin().await?;
    match load_pref(&mut sp, agent_id, thread_root_id, multi).await {
        Ok(p) => {
            sp.commit().await?;
            Ok(p)
        }
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: credential preference read failed ({})",
                crate::db_trace::kind(&e)
            );
            Ok(Pref {
                unread: run_pick::on(agent_id),
                ..Pref::default()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OP: &str = "00000000-0000-4000-8000-0000000000aa";

    #[test]
    fn gate_closes_only_when_on_and_waiting() {
        let wait = Tier::Wait { t_star: 1 };
        assert_eq!(
            gate_of(Some(Mode::On), Some(&wait)),
            Gate::Wait { t_star: 1 }
        );
        assert_eq!(
            gate_of(Some(Mode::Shadow), Some(&wait)),
            Gate::Go,
            "그림자는 문을 닫지 않는다"
        );
        assert_eq!(gate_of(None, Some(&wait)), Gate::Go, "꺼짐은 그대로");
        assert_eq!(
            gate_of(Some(Mode::On), Some(&Tier::Exhausted)),
            Gate::Go,
            "다 못 쓰면 지금 고르기(한도 대기)로"
        );
        assert_eq!(
            gate_of(Some(Mode::On), None),
            Gate::Go,
            "고정·빈 목록은 그대로"
        );
    }

    fn row(id: &str, kind: &str, tier: i16) -> TierRow {
        TierRow {
            row: Row {
                source: Some(Source::Default),
                id: Some(id.into()),
                kind: Some(kind.into()),
                harness: "claude-code".into(),
                configured: true,
                harness_ok: true,
                allowed: true,
                operator_id: (kind == "pool")
                    .then(|| "00000000-0000-4000-8000-0000000000bb".into()),
                operator_live: true,
                pool_harness: (kind == "pool").then(|| "claude-code".into()),
                pool_name: (kind == "pool").then(|| "default".into()),
                base_url: None,
                secret_id: None,
                line_model: None,
                needs_model: false,
                key_device: true,
                key_env: None,
                key_command: None,
                channel: None,
            },
            tier,
            here: true,
            anywhere: true,
            limited_here: None,
            usable: Some(2),
            capacity: Some(2),
            leases: 0,
            last_harness: None,
            misfit: None,
        }
    }

    fn picked(t: &Tier) -> Option<String> {
        match t {
            Tier::Use { chosen, .. } => chosen.id().map(str::to_owned),
            _ => None,
        }
    }

    fn pref(id: Option<&str>, h: Option<&str>) -> Pref {
        Pref {
            credential_id: id.map(Into::into),
            harness: h.map(Into::into),
            ..Pref::default()
        }
    }

    fn api(id: &str, tier: i16) -> TierRow {
        key_row(id, tier)
    }

    fn turn(id: &str, required: bool) -> Pref {
        Pref {
            turn: Some(TurnPick {
                credential_id: Some(id.into()),
                required,
                by_owner: false,
            }),
            sub_first: true,
            ..Pref::default()
        }
    }

    fn liking(kind: Kind) -> Pref {
        Pref {
            kind: Some(kind),
            sub_first: true,
            ..Pref::default()
        }
    }

    fn go(rows: &[TierRow], p: &Pref) -> (Option<String>, PrefOut) {
        let (t, out) = pick_with(rows, p, OP, None);
        (picked(&t), out)
    }

    fn some(id: &str) -> Option<String> {
        Some(id.into())
    }

    #[test]
    fn a_subscription_goes_before_a_key_only_within_the_tier() {
        let mut busy = row("p", "pool", 1);
        busy.leases = 1;
        let on = Pref {
            sub_first: true,
            ..Pref::default()
        };
        let rows = [api("k", 1), busy.clone()];
        assert_eq!(go(&rows, &on), (some("p"), PrefOut::Unset));
        // 단계가 다르면 사람이 정한 단계가 먼저다.
        let mut later = busy;
        later.tier = 2;
        assert_eq!(go(&[api("k", 1), later], &on).0, some("k"));
        // 키만 허용됐으면 그 키로 돈다.
        assert_eq!(go(&[api("k", 1)], &on), (some("k"), PrefOut::Unset));
        // 스위치가 꺼져 있으면 점수뿐이다 — 예전 고르기와 같다.
        assert_eq!(
            pick_with(&rows, &Pref::default(), OP, None).0,
            pick_in(&rows, OP, None, None).0
        );
    }

    #[test]
    fn the_last_tool_does_not_pull_a_key_over_a_subscription() {
        let mut k = api("k", 1);
        k.row.harness = "codex".into();
        k.last_harness = Some("codex".into());
        let mut p = row("p", "pool", 1);
        p.last_harness = Some("codex".into());
        let on = Pref {
            sub_first: true,
            ..Pref::default()
        };
        assert_eq!(go(&[k, p], &on).0, some("p"));
    }

    #[test]
    fn a_kind_preference_comes_before_the_tier_and_falls_back() {
        let rows = [row("p", "pool", 1), api("k", 2)];
        let key = liking(Kind::ApiKey);
        assert_eq!(go(&rows, &key), (some("k"), PrefOut::KindHit));
        let rows = [row("p", "pool", 1), limited(api("k", 2))];
        assert_eq!(
            go(&rows, &key),
            (some("p"), PrefOut::KindMiss(Miss::Limited))
        );
        let rows = [row("p", "pool", 1)];
        assert_eq!(
            go(&rows, &key),
            (some("p"), PrefOut::KindMiss(Miss::NotListed))
        );
    }

    #[test]
    fn a_turn_pick_beats_the_kind_and_loses_to_the_chip() {
        let rows = [row("p", "pool", 1), api("k", 1), api("j", 1)];
        let mut p = turn("k", false);
        p.kind = Some(Kind::Subscription);
        assert_eq!(go(&rows, &p), (some("k"), PrefOut::TurnHit));
        p.credential_id = Some("j".into());
        assert_eq!(go(&rows, &p), (some("j"), PrefOut::Hit));
    }

    #[test]
    fn an_unread_turn_pick_waits_unless_the_chip_line_works() {
        let rows = [row("p", "pool", 1), api("k", 2)];
        let unread = Pref {
            sub_first: true,
            unread: true,
            ..Pref::default()
        };
        let wait = Tier::Wait { t_star: 1 };
        assert_eq!(pick_with(&rows, &unread, OP, None).0, wait);
        assert_eq!(
            gate_of(Some(Mode::On), Some(&wait)),
            Gate::Wait { t_star: 1 }
        );
        assert!(!unread.is_empty());
        let chip = Pref {
            credential_id: some("k"),
            ..unread
        };
        assert_eq!(go(&rows, &chip), (some("k"), PrefOut::Hit));
        let rows = [row("p", "pool", 1), limited(api("k", 2))];
        assert_eq!(pick_with(&rows, &chip, OP, None).0, wait);
    }

    #[test]
    fn a_missed_turn_pick_hands_over_unless_it_is_required() {
        let rows = [row("p", "pool", 1), limited(api("k", 1))];
        assert_eq!(
            go(&rows, &turn("k", false)),
            (some("p"), PrefOut::TurnMiss(Miss::Limited))
        );
        let refused = |rows: &[TierRow], p: &Pref| pick_with(rows, p, OP, None).0;
        assert_eq!(
            refused(&rows, &turn("k", true)),
            Tier::Refused(Miss::Limited)
        );
        // 목록에서 빠졌거나 지워진 줄.
        assert_eq!(
            refused(&rows, &turn("gone", true)),
            Tier::Refused(Miss::NotListed)
        );
        let mut deleted = turn("k", true);
        deleted.turn.as_mut().unwrap().credential_id = None;
        assert_eq!(refused(&rows, &deleted), Tier::Refused(Miss::NotListed));
    }

    #[test]
    fn a_required_pick_waits_for_a_device_that_can_run_it() {
        let mut away = api("k", 2);
        away.here = false;
        let rows = [row("p", "pool", 1), away.clone()];
        assert_eq!(
            pick_with(&rows, &turn("k", true), OP, None).0,
            Tier::Wait { t_star: 2 }
        );
        away.anywhere = false;
        let rows = [row("p", "pool", 1), away];
        assert!(matches!(
            pick_with(&rows, &turn("k", true), OP, None).0,
            Tier::Refused(_)
        ));
    }

    #[test]
    fn preference_wins_over_tier_when_usable_now() {
        let rows = vec![row("p", "pool", 1), row("l", "local", 2)];
        let (t, out) = pick_with(&rows, &pref(Some("l"), None), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("l"), PrefOut::Hit),
            "D4"
        );
        match t {
            Tier::Use { over, t_star, .. } => {
                assert_eq!((over, t_star), (None, 2), "선호는 넘김이 아니다")
            }
            _ => unreachable!(),
        }
        let (t, out) = pick_with(&rows, &Pref::default(), OP, None);
        assert_eq!((picked(&t).as_deref(), out), (Some("p"), PrefOut::Unset));
    }

    #[test]
    fn preference_miss_falls_back_to_tier_rule_with_reason() {
        let mut rows = vec![row("p", "pool", 1), row("l", "local", 2)];
        rows[1].limited_here = Some(Limit::Quota);
        let (t, out) = pick_with(&rows, &pref(Some("l"), None), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::Limited))
        );

        rows[1].limited_here = None;
        rows[1].leases = 2; // 용량 2 — 바쁨
        let (t, out) = pick_with(&rows, &pref(Some("l"), None), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::Busy)),
            "D5 — 바쁘면 기다리지 않고 지금 쓸 수 있는 것으로"
        );

        rows[1].leases = 0;
        rows[1].here = false;
        let (_, out) = pick_with(&rows, &pref(Some("l"), None), OP, None);
        assert_eq!(out, PrefOut::Miss(Miss::NotHere));

        let (t, out) = pick_with(&rows, &pref(Some("gone"), None), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::NotListed)),
            "목록 밖 줄을 열지 않는다"
        );

        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::NoHarness))
        );
    }

    #[test]
    fn grok_lines_are_never_switched_to_or_from() {
        let grok = |id: &str, kind: &str, tier| {
            let mut r = row(id, kind, tier);
            r.row.harness = "grok".into();
            r.row.pool_harness = Some("grok".into());
            r
        };
        let limit = |r: &mut TierRow| {
            r.limited_here = Some(Limit::Quota);
            r.anywhere = false;
        };
        let pick = |rows: &[TierRow], p: &Pref| picked(&pick_with(rows, p, OP, None).0);
        let none = Pref::default();
        // 첫 줄 grok: 쓸 수 있으면 그 줄, 한도면 뒤 줄로 가지 않는다(같은 단계·다음 단계 모두).
        let mut rows = vec![
            grok("g", "pool", 1),
            row("p", "pool", 1),
            row("l", "local", 2),
        ];
        assert_eq!(pick(&rows, &none).as_deref(), Some("g"));
        limit(&mut rows[0]);
        assert_eq!(pick(&rows, &none), None);
        // 앞 줄이 한도여도 grok 으로 오지 않고, 그다음 줄로는 지금처럼 간다.
        let mut rows = vec![
            row("p", "pool", 1),
            grok("g", "pool", 2),
            row("l", "local", 3),
        ];
        limit(&mut rows[0]);
        assert_eq!(pick(&rows, &none).as_deref(), Some("l"));
        rows.truncate(2);
        assert_eq!(pick(&rows, &none), None);
        // 사람이 고른 것은 따른다 — 그 연결이 한도여도 다른 연결로 넘기지 않는다.
        let mut rows = vec![row("p", "pool", 1), grok("g", "pool", 2)];
        assert_eq!(pick(&rows, &pref(Some("g"), None)).as_deref(), Some("g"));
        limit(&mut rows[1]);
        assert_eq!(pick(&rows, &pref(Some("g"), None)), None);
        // 고른 claude 연결이 한도일 때 첫 줄 grok 으로 오지 않는다.
        let mut rows = vec![grok("g", "pool", 1), row("p", "pool", 2)];
        limit(&mut rows[1]);
        assert_eq!(pick(&rows, &pref(Some("p"), None)), None);
    }

    fn grok(mut r: TierRow) -> TierRow {
        r.row.pool_harness = r.row.pool_harness.map(|_| "grok".into());
        r.row.harness = "grok".into();
        r
    }

    #[test]
    fn subscription_first_keeps_grok_out_of_the_switch() {
        let on = Pref {
            sub_first: true,
            ..Pref::default()
        };
        // 구독이 먼저여도 앞 키에서 grok 구독으로 가지 않고, 그다음 구독은 키보다 먼저다.
        let g = || grok(row("g", "pool", 1));
        assert_eq!(go(&[api("k", 1), g()], &on).0, some("k"));
        assert_eq!(
            go(&[api("k", 1), g(), row("p", "pool", 1)], &on).0,
            some("p")
        );
        assert_eq!(go(&[limited(api("k", 1)), g()], &on).0, None);
        // 첫 줄이 grok 키면 구독이 있어도 그 줄이고, 한도여도 넘기지 않는다.
        let first = grok(api("g", 1));
        assert_eq!(go(&[first.clone(), row("p", "pool", 1)], &on).0, some("g"));
        assert_eq!(go(&[limited(first), row("p", "pool", 1)], &on).0, None);
    }

    #[test]
    fn a_kind_preference_never_switches_to_or_from_grok() {
        for (kind, line) in [
            (Kind::ApiKey, api as fn(&str, i16) -> TierRow),
            (Kind::Subscription, |id, t| row(id, "pool", t)),
        ] {
            let p = liking(kind);
            // 한도에 닿은 연결에서 같은 종류의 grok 으로 가지 않는다.
            let rows = [limited(line("a", 1)), grok(line("g", 2))];
            assert_eq!(go(&rows, &p).0, None);
            // 다른 종류의 첫 줄 뒤에 있는 grok 도 그 종류의 첫 줄로 읽히지 않는다.
            let other = match kind {
                Kind::ApiKey => row("o", "pool", 1),
                Kind::Subscription => api("o", 1),
            };
            assert_eq!(go(&[other.clone(), grok(line("g", 2))], &p).0, some("o"));
            assert_eq!(go(&[limited(other), grok(line("g", 2))], &p).0, None);
            // 첫 줄 grok 이 한도면 같은 종류의 다른 연결로도 가지 않는다.
            let rows = [limited(grok(line("g", 1))), line("a", 2)];
            assert_eq!(go(&rows, &p).0, None);
        }
    }

    #[test]
    fn a_turn_pick_reaches_grok_only_when_it_names_it() {
        let g = || grok(row("g", "pool", 2));
        let rows = [row("p", "pool", 1), g()];
        assert_eq!(
            go(&rows, &turn("g", false)),
            (some("g"), PrefOut::TurnHit),
            "index 는 전체 목록의 자리다"
        );
        // 지정한 grok 이 한도면 「꼭」이 아니어도 다른 연결로 넘기지 않는다.
        let rows = [row("p", "pool", 1), limited(g())];
        for required in [false, true] {
            assert_eq!(
                pick_with(&rows, &turn("g", required), OP, None),
                (
                    Tier::Refused(Miss::Limited),
                    PrefOut::TurnMiss(Miss::Limited)
                )
            );
        }
        // 지정한 연결이 한도면 grok 을 건너뛴 다음 줄로 간다.
        let rows = [
            grok(row("g", "pool", 1)),
            limited(api("k", 2)),
            row("l", "local", 3),
        ];
        let mut by_owner = turn("k", false);
        by_owner.turn.as_mut().unwrap().by_owner = true;
        assert_eq!(
            go(&rows, &by_owner),
            (some("l"), PrefOut::TurnMiss(Miss::Limited))
        );
        // 주인이 시킨 턴이 아니면 쓸 수 있는 1단계를 두고 뒤 단계로 가지 않는다.
        assert_eq!(
            pick_with(&rows, &turn("k", false), OP, None).0,
            Tier::Refused(Miss::Limited)
        );
        // 남은 것이 grok 뿐이면 거절한다 — `Exhausted` 로 답하면 부르는 쪽이 첫 줄(grok)로 돈다.
        assert_eq!(
            pick_with(&rows[..2], &turn("k", false), OP, None).0,
            Tier::Refused(Miss::Limited)
        );
    }

    /// 1단계에 쓸 수 있는 grok 이 있을 때, 한도에 닿은 1단계 줄을 고르는 것으로 뒤 단계에 가는 것은 주인만 된다.
    #[test]
    fn picking_a_limited_line_next_to_grok_leaves_the_tier_only_for_the_owner() {
        let chip = |by_owner| Pref {
            credential_id: Some("a".into()),
            by_owner,
            ..Pref::default()
        };
        let asked = |by_owner| {
            let mut p = turn("a", false);
            p.turn.as_mut().unwrap().by_owner = by_owner;
            p
        };
        let g = || grok(row("g", "pool", 1));
        let a = || limited(row("a", "pool", 1));
        for lines in [[g(), a()], [a(), g()]] {
            let mut rows = lines.to_vec();
            rows.push(key_row("k", 2));
            for p in [chip(true), asked(true)] {
                assert_eq!(go(&rows, &p).0, some("k"), "{p:?}");
            }
            for p in [chip(false), asked(false)] {
                let t = pick_with(&rows, &p, OP, None).0;
                assert!(
                    matches!(t, Tier::Exhausted | Tier::Refused(Miss::Limited)),
                    "{p:?} {t:?}"
                );
                assert_eq!(guide_with(&rows, &p, OP, None), None);
            }
            // 둘 다 한도에 닿은 줄을 골랐으면 둘 다 주인의 것이어야 한다.
            for (c, t) in [(true, false), (false, true)] {
                let mut p = asked(t);
                p.credential_id = Some("a".into());
                p.by_owner = c;
                assert_eq!(go(&rows, &p).0, None);
            }
            // 1단계에 남은 다른 줄로는 누구나 간다.
            rows.push(row("b", "pool", 1));
            for p in [chip(false), asked(false)] {
                assert_eq!(go(&rows, &p).0, some("b"));
            }
        }
        // grok 도 못 쓰면 1단계가 정말 다 막힌 것이라 전처럼 넘어간다. grok 이 없을 때도 같다.
        for rows in [
            vec![limited(g()), a(), key_row("k", 2)],
            vec![a(), key_row("k", 2)],
        ] {
            assert_eq!(go(&rows, &chip(false)).0, some("k"));
            assert_eq!(go(&rows, &asked(false)).0, some("k"));
        }
    }

    /// 어느 단계도 못 써서 한도 줄을 대신 고를 때도 grok 으로 넘어가지 않는다.
    #[test]
    fn a_stand_in_limited_line_is_never_another_harness_across_grok() {
        let none = Pref::default();
        let g = |t| limited(grok(row("g", "pool", t)));
        let settle = |rows: &[TierRow], p: &Pref, v| {
            settle_exhausted(rows, p, OP, None, v)
                .0
                .map(|c| c.id().map(str::to_owned))
        };
        let off = || Err(Denial::WrongOperator);
        let refused = || Err(Denial::WrongOperator);
        // 첫 줄이 다른 기기의 것.
        let mut away = limited(row("p", "pool", 1));
        away.here = false;
        assert_eq!(settle(&[away.clone(), g(2)], &none, off()), refused());
        let rows = [away.clone(), g(2), limited(row("q", "pool", 3))];
        assert_eq!(settle(&rows, &none, off()), Ok(some("q")));
        assert_eq!(
            limited_line(&rows, &none, OP, None).unwrap().0.id(),
            Some("q")
        );
        // 첫 줄이 모델과 안 맞음.
        let misfit = || unfit(row("p", "pool", 1));
        let p = || Ok(fits(&row("p", "pool", 1), OP, None).unwrap());
        assert_eq!(
            settle(&[misfit(), g(2)], &none, p()),
            Err(Denial::ModelMismatch)
        );
        let rows = [misfit(), g(2), limited(key_row("k", 3))];
        assert_eq!(settle(&rows, &none, p()), Ok(some("k")));
        // 첫 줄이 grok 이면 그 줄만 기다리고 다른 줄로 가지 않는다.
        let rows = [g(1), limited(row("q", "pool", 2))];
        assert_eq!(settle(&rows, &none, off()), Ok(some("g")));
        let mut far = g(1);
        far.here = false;
        let rows = [far, limited(row("q", "pool", 2))];
        assert_eq!(settle(&rows, &none, off()), refused());
        // 주인이 아닌 사람이 고른 한도 줄이 이 기기의 것이 아니어도 뒤 단계의 한도 줄로 기다리지 않는다.
        let chip = |by_owner| Pref {
            credential_id: Some("p".into()),
            by_owner,
            ..Pref::default()
        };
        let rows = [
            away,
            grok(row("g", "pool", 1)),
            limited(row("q", "pool", 2)),
        ];
        assert_eq!(settle(&rows, &chip(false), off()), refused());
        assert_eq!(settle(&rows, &chip(true), off()), Ok(some("q")));
    }

    /// 스레드 모델로 고른 grok 이 한도면 기본 줄로 돌지 않고 grok 을 기다린다. 스레드에 고른 연결은 그대로 둔다.
    #[test]
    fn a_limited_grok_model_does_not_run_on_the_default_line() {
        let g = || limited(grok(row("g", "pool", 1)));
        let ok = |id: &str| Ok(fits(&row(id, "pool", 1), OP, None).unwrap());
        let settle = |rows: &[TierRow], p: &Pref, v| {
            let (v, h) = settle_exhausted(rows, p, OP, None, v);
            (v.map(|c| c.id().map(str::to_owned)), h)
        };
        let model = pref(None, Some("grok"));
        let waits = || (Ok(some("g")), Some("grok".to_owned()));
        // 기본 줄이 한도든 아니든 같다.
        for base in [row("p", "pool", 1), limited(row("p", "pool", 1))] {
            let rows = [base.clone(), g()];
            assert_eq!(pick_with(&rows, &model, OP, None).0, Tier::Exhausted);
            assert_eq!(settle(&rows, &model, ok("p")), waits());
            // 그 grok 이 이 기기에 없으면 거절한다.
            let mut far = g();
            far.here = false;
            assert_eq!(
                settle(&[base, far], &model, ok("p")),
                (Err(Denial::WrongOperator), None)
            );
        }
        // 한도에 닿은 연결을 스레드에 직접 골랐으면 모델이 grok 이어도 그 연결을 기다린다.
        let rows = [limited(row("p", "pool", 1)), g()];
        let chip = pref(Some("p"), Some("grok"));
        assert_eq!(pick_with(&rows, &chip, OP, None).0, Tier::Exhausted);
        assert_eq!(settle(&rows, &chip, ok("p")), (Ok(some("p")), None));
        // 기본 줄이 아닌 연결을 골랐을 때도 같다.
        let rows = [row("o", "pool", 1), limited(row("p", "pool", 1)), g()];
        assert_eq!(settle(&rows, &chip, ok("p")), (Ok(some("p")), None));
        // grok 이 없으면 판정 그대로다.
        let rows = [limited(row("p", "pool", 1))];
        assert_eq!(settle(&rows, &model, ok("x")), (Ok(some("x")), None));
    }

    #[test]
    fn a_turn_pick_binds_when_it_is_required_or_names_grok() {
        let rows = [row("p", "pool", 1), grok(row("g", "pool", 2))];
        let binds = |p: &Pref| binding_turn(&rows, p).is_some();
        assert!(binds(&turn("g", false)) && binds(&turn("p", true)));
        assert!(!binds(&turn("p", false)) && !binds(&Pref::default()));
        // 칩이 고른 grok 이 먼저다.
        let mut p = turn("g", false);
        p.credential_id = Some("g".into());
        assert!(!binds(&p));
    }

    #[test]
    fn the_chip_outranks_a_turn_pick_across_grok() {
        // 칩이 고른 grok 이 한도면 턴 지정으로도 다른 연결로 가지 않는다.
        let rows = [row("p", "pool", 1), limited(grok(row("g", "pool", 2)))];
        for required in [false, true] {
            let mut p = turn("p", required);
            p.credential_id = Some("g".into());
            assert_eq!(
                pick_with(&rows, &p, OP, None),
                (Tier::Exhausted, PrefOut::Miss(Miss::Limited))
            );
        }
        // 칩이 고른 연결이 한도면 턴 지정으로도 grok 으로 가지 않는다.
        let rows = [limited(row("p", "pool", 1)), grok(row("g", "pool", 2))];
        let mut p = turn("g", false);
        p.credential_id = Some("p".into());
        assert_eq!(
            pick_with(&rows, &p, OP, None).0,
            Tier::Refused(Miss::Limited)
        );
    }

    #[test]
    fn waiting_for_grok_does_not_start_another_line() {
        // grok 은 다른 기기에만 있다 — 기동 답이 같은 단계의 다른 연결을 내지 않는다.
        let mut away = grok(row("g", "pool", 1));
        away.here = false;
        let rows = [away, row("p", "pool", 1)];
        let mut chip = turn("p", true);
        chip.credential_id = Some("g".into());
        for p in [Pref::default(), turn("g", false), chip] {
            assert_eq!(pick_with(&rows, &p, OP, None).0, Tier::Wait { t_star: 1 });
            assert_eq!(guide_with(&rows, &p, OP, None), None);
        }
        // 반대로 다른 연결을 기다릴 때 grok 을 내지 않는다.
        let mut away = row("p", "pool", 1);
        away.here = false;
        let rows = [away, grok(row("g", "pool", 1))];
        assert_eq!(guide_with(&rows, &Pref::default(), OP, None), None);
    }

    #[test]
    fn harness_preference_never_skips_a_tier() {
        // security ①: 1단계 풀 일부 사용(점수 0.5) · 3단계 codex 줄(점수 2) · 하네스 선호 codex → 1단계 풀.
        let mut p = row("p", "pool", 1);
        p.leases = 1;
        let mut key = row("k", "local", 3);
        key.row.harness = "codex".into();
        let rows = vec![p, key];
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::NoHarness)),
            "모델 고르기로 단계를 넘지 못한다"
        );
        assert!(matches!(
            t,
            Tier::Use {
                t_star: 1,
                over: None,
                ..
            }
        ));
        assert_eq!(
            guide_with(&rows, &pref(None, Some("codex")), OP, None)
                .and_then(|c| c.id().map(str::to_owned))
                .as_deref(),
            Some("p"),
            "기동 답도 같은 고르기"
        );
        // H4 — 기동 답은 고른 줄의 하네스를 같이 낸다(오퍼레이터가 그 하네스의 풀로 본다).
        let mut cx = row("c", "local", 1);
        cx.row.harness = "codex".into();
        assert_eq!(
            guide_with_harness(&[cx], &Pref::default(), OP, None)
                .map(|(c, h)| (c.id().map(str::to_owned), h)),
            Some((Some("c".to_owned()), "codex".to_owned()))
        );

        // 1단계가 다른 하네스 줄뿐이어도 같다. 1단계가 다 바빠도 기다림이지 3단계가 아니다.
        let mut rows = rows;
        rows[0].leases = 2;
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(t, Tier::Wait { t_star: 1 });
        assert_eq!(out, PrefOut::Miss(Miss::NoHarness));
    }

    #[test]
    fn harness_preference_picks_that_harness_inside_t_star() {
        // 같은 단계 안에서는 점수가 낮아도 그 하네스 줄이 먼저다.
        let p = row("p", "pool", 1);
        let mut codex = row("c", "local", 1);
        codex.row.harness = "codex".into();
        codex.leases = 1;
        let rows = vec![p, codex];
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(out, PrefOut::Hit);
        match &t {
            Tier::Use {
                harness, t_star, ..
            } => assert_eq!((harness.as_str(), *t_star), ("codex", 1)),
            _ => unreachable!(),
        }
        // 그 하네스 줄이 T* 안에서 바쁘면 기다리지 않고 T* 안 다른 줄(D5).
        let mut rows = rows;
        rows[1].leases = 2;
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("p"), PrefOut::Miss(Miss::Busy))
        );
        rows[1].leases = 0;
        rows[1].limited_here = Some(Limit::Quota);
        let (_, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(out, PrefOut::Miss(Miss::Limited));
    }

    #[test]
    fn harness_preference_follows_t_star_when_first_tier_is_exhausted() {
        // 1단계가 「모두 못 씀」(한도)이라 단계 규칙이 2단계로 넘어갔을 때만 2단계의 그 하네스 줄.
        let mut p = row("p", "pool", 1);
        p.anywhere = false;
        p.limited_here = Some(Limit::Quota);
        let l = row("l", "local", 2);
        let mut codex = row("c", "local", 2);
        codex.row.harness = "codex".into();
        let rows = vec![p, l, codex];
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(out, PrefOut::Hit);
        match t {
            Tier::Use {
                harness,
                t_star,
                over,
                ..
            } => {
                assert_eq!((harness.as_str(), t_star), ("codex", 2));
                assert!(over.is_some(), "단계 넘김은 넘김이다");
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn credential_preference_still_skips_tiers_with_harness_preference() {
        // 자격 선호(주인만 1단계 밖을 고름)는 단계를 건너뛴다 — 하네스 선호가 같이 있어도.
        let p = row("p", "pool", 1);
        let mut key = row("k", "local", 3);
        key.row.harness = "codex".into();
        let rows = vec![p, key];
        let (t, out) = pick_with(&rows, &pref(Some("k"), Some("codex")), OP, None);
        assert_eq!((picked(&t).as_deref(), out), (Some("k"), PrefOut::Hit));
    }

    #[test]
    fn switch_knows_shadow_and_on_only() {
        assert_eq!(parse_mode(Some(" On ")), Some(Mode::On));
        assert_eq!(parse_mode(Some("shadow")), Some(Mode::Shadow));
        assert_eq!(parse_mode(Some("off")), None);
        assert_eq!(parse_mode(None), None);
    }

    #[test]
    fn same_tier_is_split_by_score() {
        let mut a = row("a", "pool", 1);
        a.leases = 1;
        let b = row("b", "pool", 1);
        let t = pick(&[a, b], OP, None);
        assert_eq!(picked(&t).as_deref(), Some("b"));
        assert!(matches!(
            t,
            Tier::Use {
                t_star: 1,
                over: None,
                ..
            }
        ));
    }

    #[test]
    fn second_tier_only_when_every_first_tier_line_is_limited_or_logged_out() {
        let mut a = row("a", "pool", 1);
        a.anywhere = false;
        a.limited_here = Some(Limit::Quota);
        let mut b = row("b", "pool", 1);
        b.anywhere = false; // 로그인 끊김(usable 0) — 어디서도 못 씀
        let z = row("z", "pool", 2);
        let t = pick(&[a, b, z], OP, None);
        assert_eq!(picked(&t).as_deref(), Some("z"));
        match t {
            Tier::Use { t_star, over, .. } => {
                assert_eq!(t_star, 2);
                let o = over.expect("failover");
                assert_eq!((o.from.as_str(), o.to.as_str()), ("a", "z"));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn busy_first_tier_waits_instead_of_moving_on() {
        let mut a = row("a", "pool", 1);
        a.leases = 2;
        let z = row("z", "pool", 2);
        assert_eq!(pick(&[a, z], OP, None), Tier::Wait { t_star: 1 });
    }

    /// N3 — 스위치를 그 시험 스레드에서만 바꾸고 끝나면 되돌린다.
    fn with_no_busy<T>(on: bool, f: impl FnOnce() -> T) -> T {
        NO_BUSY_TEST.with(|c| c.set(Some(on)));
        let out = f();
        NO_BUSY_TEST.with(|c| c.set(None));
        out
    }

    #[test]
    fn no_busy_switch_reads_only_on() {
        assert!(parse_no_busy(Some("on")));
        assert!(parse_no_busy(Some(" ON ")));
        for off in [
            None,
            Some(""),
            Some("off"),
            Some("shadow"),
            Some("1"),
            Some("true"),
        ] {
            assert!(!parse_no_busy(off), "{off:?}");
        }
        assert_eq!(NO_BUSY_ENV, "HARKROOM_CRED_NO_BUSY");
    }

    #[test]
    fn no_busy_lets_a_full_first_tier_line_take_the_turn() {
        let mut a = row("a", "pool", 1);
        a.leases = 2; // 용량 2 — 옛 규칙으로는 바쁨
        let z = row("z", "pool", 2);
        let rows = [a, z];
        // 꺼짐: 지금 그대로 기다린다.
        assert_eq!(
            with_no_busy(false, || pick(&rows, OP, None)),
            Tier::Wait { t_star: 1 }
        );
        // 켬: 그 줄로 돈다 — 다음 단계로 넘기지도 않는다.
        let t = with_no_busy(true, || pick(&rows, OP, None));
        assert_eq!(picked(&t).as_deref(), Some("a"));
        assert!(matches!(
            t,
            Tier::Use {
                t_star: 1,
                over: None,
                ..
            }
        ));
    }

    #[test]
    fn no_busy_keeps_leases_in_the_score_only() {
        let mut a = row("a", "pool", 1);
        a.leases = 3; // 2 − 3/2 = 0.5
        let mut b = row("b", "pool", 1);
        b.leases = 2; // 2 − 2/2 = 1.0
        let t = with_no_busy(true, || pick(&[a, b], OP, None));
        assert_eq!(picked(&t).as_deref(), Some("b"), "덜 쓰인 줄이 먼저다");
    }

    #[test]
    fn no_busy_still_waits_when_the_line_is_not_on_this_device() {
        let mut a = row("a", "pool", 1);
        a.here = false;
        a.leases = 2;
        let z = row("z", "pool", 2);
        assert_eq!(
            with_no_busy(true, || pick(&[a, z], OP, None)),
            Tier::Wait { t_star: 1 },
            "남는 기다림은 「이 기기에 없음」 하나다"
        );
    }

    #[test]
    fn no_busy_still_skips_a_limited_line() {
        let mut a = row("a", "pool", 1);
        a.leases = 2;
        a.limited_here = Some(Limit::Quota);
        let mut b = row("b", "pool", 1);
        b.leases = 2;
        let t = with_no_busy(true, || pick(&[a, b], OP, None));
        assert_eq!(
            picked(&t).as_deref(),
            Some("b"),
            "한도 표지는 그대로 거른다"
        );
    }

    #[test]
    fn no_busy_preference_hits_a_full_line() {
        let mut p = row("p", "pool", 1);
        p.leases = 2;
        let rows = [row("a", "pool", 1), p];
        let pref = Pref {
            credential_id: Some("p".into()),
            harness: None,
            ..Pref::default()
        };
        assert_eq!(
            with_no_busy(false, || prefer(&rows, &pref, OP, None)),
            Err(Miss::Busy)
        );
        assert_eq!(with_no_busy(true, || prefer(&rows, &pref, OP, None)), Ok(1));
    }

    #[test]
    fn event_counts_old_rule_busy_lines_either_way() {
        let mut a = row("a", "pool", 1);
        a.leases = 2;
        let rows = [a, row("b", "pool", 1)];
        for on in [false, true] {
            let d = with_no_busy(on, || {
                let t = pick(&rows, OP, None);
                event("ag", None, None, Mode::On, &rows, &t).detail.unwrap()
            });
            assert_eq!(d["busy"], 1);
            assert_eq!(d["noBusy"], on);
        }
    }

    #[test]
    fn first_tier_usable_on_another_device_only_waits_here() {
        let mut a = row("a", "pool", 1);
        a.here = false;
        let z = row("z", "pool", 2);
        assert_eq!(pick(&[a, z], OP, None), Tier::Wait { t_star: 1 });
    }

    #[test]
    fn disallowed_or_wrong_harness_lines_do_not_count_for_t_star() {
        let mut a = row("a", "pool", 1);
        a.row.allowed = false;
        let mut b = row("b", "pool", 1);
        b.row.harness_ok = false;
        let z = row("z", "pool", 2);
        assert_eq!(picked(&pick(&[a, b, z], OP, None)).as_deref(), Some("z"));
    }

    #[test]
    fn device_login_line_only_fits_on_its_own_device() {
        // security C3 — 기기 로그인 줄은 이 기기로 덮지 않는다.
        let mut r = row("login", "local", 1);
        r.row.operator_id = Some("00000000-0000-4000-8000-0000000000bb".into());
        assert!(
            fits(&r, OP, None).is_none(),
            "다른 기기의 로그인 줄은 못 씀"
        );
        assert!(
            fits_anywhere(&r, OP, None).is_some(),
            "다른 기기의 로그인 줄도 T* 후보에는 든다(B1)"
        );
        r.row.operator_id = Some(OP.into());
        assert!(fits(&r, OP, None).is_some(), "제 기기의 로그인 줄은 씀");
    }

    #[test]
    fn other_device_login_line_holds_first_tier_and_waits() {
        // security B1 — 기기 A 의 1단계 로그인 줄이 살아 있으면 B 의 턴은 2단계로 넘기지 않고 기다린다.
        let mut login = row("login", "local", 1);
        login.row.operator_id = Some("00000000-0000-4000-8000-0000000000bb".into());
        login.here = false;
        let z = row("z", "pool", 2);
        assert_eq!(
            pick(&[login.clone(), z.clone()], OP, None),
            Tier::Wait { t_star: 1 }
        );
        // A 의 로그인이 못 씀(anywhere 거짓)이면 그때만 2단계로 넘어간다.
        login.anywhere = false;
        assert_eq!(picked(&pick(&[login, z], OP, None)).as_deref(), Some("z"));
    }

    #[test]
    fn nothing_usable_is_exhausted() {
        let mut a = row("a", "pool", 1);
        a.anywhere = false;
        assert_eq!(pick(&[a], OP, None), Tier::Exhausted);
        assert_eq!(pick(&[], OP, None), Tier::Exhausted);
    }

    #[test]
    fn unknown_capacity_is_not_busy_and_scores_as_one() {
        let mut a = row("a", "pool", 1);
        a.capacity = None;
        a.usable = None;
        a.leases = 5;
        assert!(!busy(&a));
        assert!((score(&a) - (1.0 - 5.0)).abs() < 1e-9);
    }

    #[test]
    fn sql_orders_by_tier_and_gates_on_live_devices_and_owner() {
        assert!(TIER_SQL.contains("order by x.tier, x.position"));
        assert!(TIER_SQL.contains("o.last_seen_at > now() - make_interval(secs => 120)"));
        assert!(TIER_SQL.contains("x.added_by = c.owner_account_id"));
        assert!(TIER_SQL.contains("o.owner_account_id = c.owner_account_id"));
        assert!(TIER_SQL.contains("s.ended_at is null"));
        assert_eq!(LIVE_SECS, 120);
    }

    #[test]
    fn local_limit_is_read_per_device_so_a_shared_local_line_only_blocks_the_marked_device() {
        // H12-A — 기기 없는 로컬 줄의 표지는 이 턴의 기기(`$3`) 것만 본다: `limited`·`anywhere` 둘 다.
        assert!(TIER_SQL.contains(
            "when c.kind = 'local' and c.operator_id is null then (a.h_run is null or cardinality(a.h_run) > 0) and not exists (select 1 from exec_credential_limit lm \
                       where lm.credential_id = c.id and lm.until > now() and lm.reason <> 'auth' \
                         and (lm.operator_id is null or lm.operator_id = $3::uuid))"
        ));
        assert!(TIER_SQL.contains(
            "or lm.operator_id = $3::uuid \
                       or ((c.kind = 'key') and lm.reason <> 'unreachable')) \
                order by lm.until desc limit 1) as limited"
        ));
        assert!(TIER_SQL_MULTI.contains(
            "or ((c.kind = 'key') and lm.reason <> 'unreachable')) \
                order by lm.until desc limit 1) as limited"
        ));
    }

    #[test]
    fn a_login_missing_mark_counts_only_for_the_agent_and_harness_that_reported_it() {
        for sql in [TIER_SQL, TIER_SQL_KEY_RUN, TIER_SQL_MULTI] {
            // 켜지 않은 서버는 표지를 보지 않고, 더 읽는 칸도 없다.
            assert_eq!(sql.matches(NO_AUTH_MARK).count(), 3);
            assert!(!sql.contains("limit_noted_at"));
            let on = with_login_missing(sql);
            assert_eq!(on.matches("n.agent_id = $1::uuid").count(), 3);
            assert_eq!(
                on.matches("coalesce(n.harness, 'claude-code') = a.harness")
                    .count(),
                3
            );
            assert!(on.contains("n.limit_noted_at > now() - interval '15 minutes'"));
        }
    }

    #[test]
    fn same_tier_moves_from_a_limited_local_to_the_codex_pool_on_that_device_only() {
        // s60 — 1단계에 로컬(claude-code)·codex 풀. 이 기기에서 로컬이 한도면 같은 단계의 codex 풀을 고른다.
        let mut local = row("l", "local", 1);
        local.last_harness = Some("claude-code".into());
        let mut codex = row("c", "pool", 1);
        codex.row.harness = "codex".into();
        codex.row.pool_harness = Some("codex".into());
        codex.last_harness = Some("claude-code".into());
        let mut rows = vec![local, codex];
        rows[0].limited_here = Some(Limit::Quota);
        let t = pick(&rows, OP, None);
        assert_eq!(
            picked(&t).as_deref(),
            Some("c"),
            "D8′ 끌림도 한도 줄로는 안 간다"
        );
        match t {
            Tier::Use { over, t_star, .. } => {
                assert_eq!((over, t_star), (None, 1), "같은 단계 안 — 넘김 아님")
            }
            _ => unreachable!(),
        }
        // 다른 기기(그 기기 표지 없음)에서는 공유 로컬 줄을 그대로 쓴다.
        rows[0].limited_here = None;
        assert_eq!(picked(&pick(&rows, OP, None)).as_deref(), Some("l"));
    }

    #[test]
    fn multi_harness_only_when_on_with_privileges() {
        assert!(multi_of(Some(Mode::On), true));
        assert!(
            !multi_of(Some(Mode::On), false),
            "권한 없으면 첫 하네스 하나"
        );
        assert!(!multi_of(Some(Mode::Shadow), true), "그림자는 지금 그대로");
        assert!(!multi_of(None, true), "꺼짐은 지금 그대로");
    }

    #[test]
    fn multi_sql_reads_the_line_harness_and_device_install_for_every_harness() {
        assert!(
            !TIER_SQL.contains("agent_harness"),
            "단일 판은 새 표를 안 읽는다"
        );
        assert!(!TIER_SQL.contains("operator_capability"));
        assert!(
            !TIER_SQL.contains("x.harness"),
            "단일 판은 줄 하네스 칸을 안 읽는다"
        );
        // H2 — 후보는 줄 하네스 하나(곱 없음), 집합 밖이면 허용 안 함.
        assert!(TIER_SQL_MULTI.contains("coalesce(x.harness, d.harness)"));
        assert!(!TIER_SQL_MULTI.contains("from agent_harness h where h.agent_id = $1::uuid"));
        assert!(TIER_SQL_MULTI.contains("as in_set"));
        assert!(TIER_SQL_MULTI.contains("(a.in_set and (cardinality(c.harnesses) = 0"));
        // D9 — 자리 1 면제 없음. 보고가 없는 옛 기기는 기본 하네스만.
        assert!(!TIER_SQL_MULTI.contains("position = 1 or exists"));
        assert!(TIER_SQL_MULTI.contains("->> 'installed' = 'true'"));
        assert!(TIER_SQL_MULTI.contains("i.hs is null and lh.harness = d.harness"));
        assert!(TIER_SQL_MULTI.contains("i.id = $3::uuid"));
        // H9 — `agent_harness.position` 은 고르기에 뜻이 없다(줄마다 하네스가 하나라 자리 차례가 갈라 줄 것이 없었다).
        assert!(!TIER_SQL_MULTI.contains("hpos"));
        assert!(!TIER_SQL_MULTI.contains("position from agent_harness"));
        // D8′ — 지난 하네스.
        assert!(TIER_SQL_MULTI.contains("as last_harness"));
        // h_run 는 잡기 entitled! 와 같다 — 허용 줄 필수 · 「이 기기가 배정」 조각은 h_run 에 한 번만(여러 기기 판은 그것만 뺀다).
        use super::super::work_claim::{ASSIGNED_HERE, multi_text};
        assert_eq!(TIER_SQL_MULTI.matches(ASSIGNED_HERE).count(), 1);
        assert!(TIER_SQL_MULTI.contains("join agent_operator_allow al on al.agent_id = $1::uuid"));
        let wide = multi_text(TIER_SQL_MULTI);
        assert!(!wide.contains(ASSIGNED_HERE));
        assert!(wide.contains("from agent_assignment aa where aa.agent_id = al.agent_id)"));
        assert!(!TIER_SQL.contains(ASSIGNED_HERE), "단일 판은 그대로");
        // 풀의 「어디서든」은 그 에이전트가 돌 수 있는 기기만 센다. 단일 판은 허용 표를 안 읽는다.
        assert!(TIER_SQL_MULTI.contains("p.operator_id = any (a.run_ops)"));
        assert!(TIER_SQL.contains("null::uuid[] as run_ops"));
        assert!(!TIER_SQL.contains("agent_operator_allow"));
        // 몸통(select … from agent_exec_credential … join exec_credential)은 두 판이 같다.
        let body = |q: &str| {
            let a = q.find(") select").unwrap();
            q[a..q
                .find("join exec_credential c on c.id = x.credential_id")
                .unwrap()]
                .to_owned()
        };
        assert_eq!(body(TIER_SQL), body(TIER_SQL_MULTI));
        assert_eq!(body(TIER_SQL), body(TIER_SQL_KEY_RUN));
        // 키 기기 판만 단일 판에서 허용 표를 읽고, 「이 기기가 배정」 조각도 한 번이다.
        assert!(!TIER_SQL.contains("agent_operator_allow"));
        assert_eq!(TIER_SQL_KEY_RUN.matches(ASSIGNED_HERE).count(), 1);
    }

    #[test]
    fn picked_line_carries_its_harness() {
        // 같은 줄이 두 하네스로 두 후보 — 자격이 codex 만 받으면(claude-code 후보 harness_ok=false) codex 후보가 골린다.
        let mut cc = row("l", "local", 1);
        cc.row.harness_ok = false;
        let mut cx = row("l", "local", 1);
        cx.row.harness = "codex".into();
        match pick(&[cc, cx], OP, None) {
            Tier::Use { index, harness, .. } => {
                assert_eq!(index, 1);
                assert_eq!(harness, "codex");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn equal_score_keeps_the_primary_harness_first() {
        let a = row("l", "local", 1);
        let mut b = a.clone();
        b.row.harness = "codex".into();
        // 같은 점수면 목록 순서(단계·자리·기본·넣은 때·줄 id).
        match pick(&[a, b], OP, None) {
            Tier::Use { harness, .. } => assert_eq!(harness, "claude-code"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn harness_not_installed_here_waits_not_moves_on() {
        // 1단계 줄의 하네스가 다른 기기에만 깔려 있으면(here=false, anywhere=true) 기다린다 — 2단계로 넘기지 않는다.
        let mut a = row("a", "local", 1);
        a.row.harness = "codex".into();
        a.here = false;
        let b = row("b", "local", 2);
        assert_eq!(pick(&[a, b], OP, None), Tier::Wait { t_star: 1 });
    }

    /// H2 D8′ — `T*` 안 점수 차가 0.25 안이면 지난 하네스 줄. 차가 크거나 하네스 선호가 맞으면 그것을 따른다. 단계는 넘지 않는다.
    #[test]
    fn sticky_last_harness_within_score_gap() {
        let mut claude = row("c", "pool", 1);
        claude.usable = Some(2);
        claude.capacity = Some(4);
        claude.leases = 1; // 2 − 0.25 = 1.75
        let mut codex = row("x", "pool", 1);
        codex.row.harness = "codex".into();
        codex.row.pool_harness = Some("codex".into());
        codex.usable = Some(2); // 2.0
        let mut rows = vec![claude, codex];
        assert_eq!(
            picked(&pick(&rows, OP, None)).as_deref(),
            Some("x"),
            "지난 하네스 없음 → 점수"
        );
        for r in &mut rows {
            r.last_harness = Some("claude-code".into());
        }
        assert_eq!(
            picked(&pick(&rows, OP, None)).as_deref(),
            Some("c"),
            "차 0.25 → 지난 하네스"
        );
        rows[0].leases = 2; // 1.5 — 차 0.5
        assert_eq!(
            picked(&pick(&rows, OP, None)).as_deref(),
            Some("x"),
            "차가 크면 점수"
        );
        rows[0].leases = 1;
        let (t, out) = pick_with(&rows, &pref(None, Some("codex")), OP, None);
        assert_eq!(
            (picked(&t).as_deref(), out),
            (Some("x"), PrefOut::Hit),
            "하네스 선호가 먼저"
        );
        // 지난 하네스 줄이 뒤 단계뿐이면 단계를 넘지 않는다.
        rows[0].tier = 2;
        assert_eq!(picked(&pick(&rows, OP, None)).as_deref(), Some("x"));
    }

    fn key_row(id: &str, tier: i16) -> TierRow {
        let mut r = row(id, "key", tier);
        r.row.base_url = Some("https://api.example.com".into());
        r.row.secret_id = Some("00000000-0000-4000-8000-0000000000cc".into());
        r
    }

    fn unfit(mut r: TierRow) -> TierRow {
        r.misfit = Some(crate::core::model_pair::Misfit {
            model: "glm-4.6".into(),
            from: crate::core::model_pair::From::Agent,
            holds_tier: false,
        });
        r
    }

    /// 에이전트 주인이 아닌 사람이 고른 스레드 모델과 안 맞는 줄.
    fn held(r: TierRow) -> TierRow {
        let mut r = unfit(r);
        let m = r.misfit.as_mut().unwrap();
        m.from = crate::core::model_pair::From::Thread;
        m.holds_tier = true;
        r
    }

    fn limited(mut r: TierRow) -> TierRow {
        r.limited_here = Some(Limit::Quota);
        r.anywhere = false;
        r
    }

    #[test]
    fn a_thread_model_picked_by_someone_else_does_not_leave_the_tier() {
        const CH: &str = "00000000-0000-4000-8000-0000000000dd";
        let settle = |rows: &[TierRow], v| settle_exhausted(rows, &Pref::default(), OP, None, v).0;
        // 줄은 모두 그 채널의 것이다.
        let in_ch = |mut r: TierRow| {
            r.row.channel = Some(CH.into());
            r
        };
        let row = |id: &str, kind: &str, tier| in_ch(row(id, kind, tier));
        let key_row = |id: &str, tier| in_ch(key_row(id, tier));
        let refused = Err(Denial::ModelMismatch);
        // 뒤 단계에 맞는 키가 있어도 가지 않고, 기다리지도 않는다. 정한 줄이 무엇이든 거절이다.
        let rows = vec![held(row("p", "pool", 1)), key_row("k", 2)];
        assert_eq!(pick(&rows, OP, None), Tier::Exhausted);
        assert_eq!(waits_off_device(&rows, &Pref::default(), OP, None), None);
        let key = fits(&rows[1], OP, None).unwrap();
        for v in [Ok(key.clone()), Err(Denial::WrongOperator)] {
            assert_eq!(settle(&rows, v), refused);
        }
        let (id, m) = mismatch_of(&rows, CH).unwrap();
        assert_eq!((id.as_str(), m.model.as_str()), ("p", "glm-4.6"));
        // 한도에 걸린 뒤 단계 줄도 고르지 않는다. 같은 단계의 한도 줄로는 기다린다.
        let rows = vec![held(row("p", "pool", 1)), limited(key_row("k", 2))];
        assert_eq!(settle(&rows, Ok(key.clone())), refused);
        let rows = vec![held(row("p", "pool", 1)), limited(row("l", "pool", 2))];
        assert_eq!(settle(&rows, Err(Denial::WrongOperator)), refused);
        let rows = vec![held(row("p", "pool", 1)), limited(key_row("k", 1))];
        assert_eq!(settle(&rows, Err(Denial::WrongOperator)), Ok(key));
        // 같은 단계의 맞는 키가 모델 서버에 닿지 못해도 뒤 단계로 풀리지 않는다. 다른 기기에서만 닿으면 그 기기를 기다린다.
        let mut far = key_row("k", 1);
        far.limited_here = Some(Limit::Unreachable);
        let mut rows = vec![held(row("p", "pool", 1)), far, key_row("z", 2)];
        assert_eq!(pick(&rows, OP, None), Tier::Wait { t_star: 1 });
        rows[1].anywhere = false;
        assert_eq!(pick(&rows, OP, None), Tier::Exhausted);
        let near = fits(&rows[1], OP, None).unwrap();
        let later = fits(&rows[2], OP, None).unwrap();
        assert_eq!(settle(&rows, Ok(later)), Ok(near));
        // 같은 단계의 맞는 줄로는 가고, 그 줄이 다른 기기에만 있으면 기다린다.
        let mut rows = vec![held(row("p", "pool", 1)), key_row("k", 1), key_row("z", 2)];
        assert_eq!(picked(&pick(&rows, OP, None)).as_deref(), Some("k"));
        assert_eq!(mismatch_of(&rows, CH), None);
        rows[1].here = false;
        assert_eq!(pick(&rows, OP, None), Tier::Wait { t_star: 1 });
        // 앞 단계가 정말 한도면 전처럼 뒤 단계로 간다. 주인이 고른 모델이면 뒤 단계로 간다.
        for first in [
            limited(held(row("p", "pool", 1))),
            unfit(row("p", "pool", 1)),
        ] {
            let t = pick(&[first, key_row("k", 2)], OP, None);
            assert_eq!(picked(&t).as_deref(), Some("k"));
        }
    }

    #[test]
    fn a_line_that_cannot_use_the_model_is_passed_over() {
        // 앞 단계가 안 맞으면 다음 단계로, 같은 단계면 옆 줄로 간다.
        let rows = vec![unfit(row("p", "pool", 1)), key_row("k", 2)];
        let t = pick(&rows, OP, None);
        assert_eq!(picked(&t).as_deref(), Some("k"));
        let now = crate::core::cred_route::now_of(&rows, &t, &Pref::default(), PrefOut::Unset);
        assert_eq!(now.unwrap().model.as_deref(), Some("glm-4.6"));
        // 앞 단계에 안 맞는 줄과 다른 까닭으로 못 쓰는 줄이 섞여도 넘어간다. ⤵ 줄은 「모두」라고 하지 않는다(`cred_route`).
        let mut off = key_row("off", 1);
        (off.here, off.anywhere) = (false, false);
        let rows = vec![off, unfit(row("p", "pool", 1)), key_row("k", 2)];
        let t = pick(&rows, OP, None);
        assert_eq!(picked(&t).as_deref(), Some("k"));
        let now = crate::core::cred_route::now_of(&rows, &t, &Pref::default(), PrefOut::Unset);
        let route = crate::core::cred_route::route_of(&now.unwrap(), None).unwrap();
        let name = |_: &str| Some(("team key".to_owned(), "key".to_owned()));
        let (body, _) = crate::core::cred_route::route_line("a", "bot", &route, &name).unwrap();
        assert!(
            body.ends_with("까닭: 1단계에 지금 glm-4.6 모델로 돌 수 있는 연결이 없음"),
            "{body}"
        );
        let rows = vec![unfit(row("p", "pool", 1)), key_row("k", 1)];
        assert_eq!(picked(&pick(&rows, OP, None)).as_deref(), Some("k"));
        // 사람이 고른 줄이 안 맞아도 다음 줄로 가고 까닭을 돌려준다.
        let pref = Pref {
            credential_id: Some("p".into()),
            harness: None,
            ..Pref::default()
        };
        let (t, out) = pick_with(&rows, &pref, OP, None);
        assert_eq!(picked(&t).as_deref(), Some("k"));
        assert_eq!(out, PrefOut::Miss(Miss::Model));
        // 하네스 선호가 안 맞는 줄뿐이면 까닭은 하네스가 아니라 모델이다.
        let mut other = key_row("k", 1);
        other.row.harness = "codex".into();
        let pref = Pref {
            credential_id: None,
            harness: Some("claude-code".into()),
            ..Pref::default()
        };
        let (_, out) = pick_with(&[unfit(row("p", "pool", 1)), other], &pref, OP, None);
        assert_eq!(out, PrefOut::Miss(Miss::Model));
    }

    #[test]
    fn no_line_left_for_the_model_is_refused_unless_a_fitting_line_is_only_limited() {
        let pool = || Chosen::Pool {
            id: "p".into(),
            name: "default".into(),
        };
        let settle = |rows: &[TierRow], v| settle_exhausted(rows, &Pref::default(), OP, None, v).0;
        let rows = vec![unfit(row("p", "pool", 1))];
        assert_eq!(pick(&rows, OP, None), Tier::Exhausted);
        assert_eq!(settle(&rows, Ok(pool())), Err(Denial::ModelMismatch));
        assert_eq!(
            settle(&rows, Err(Denial::WrongOperator)),
            Err(Denial::ModelMismatch)
        );
        // 맞는 키가 한도에 걸렸을 뿐이면 그 키로 기다린다.
        let mut k = key_row("k", 2);
        k.limited_here = Some(Limit::Quota);
        k.anywhere = false;
        let rows = vec![unfit(row("p", "pool", 1)), k];
        assert_eq!(settle(&rows, Ok(pool())).unwrap().id(), Some("k"));
        // 짝 문제가 없으면 정한 줄의 판정 그대로다.
        let mut p = row("p", "pool", 1);
        p.limited_here = Some(Limit::Quota);
        p.anywhere = false;
        assert_eq!(settle(&[p], Ok(pool())), Ok(pool()));
        assert_eq!(settle(&[], Err(Denial::Blocked)), Err(Denial::Blocked));
    }

    fn kind_of(c: &Chosen) -> &'static str {
        match c {
            Chosen::Local { .. } => "local",
            Chosen::Pool { .. } => "pool",
            Chosen::Key { .. } => "key",
        }
    }

    /// P1(s45) — 기동 답(러너 모드)과 임대가 같은 줄을 고른다. 자격 종류가 key↔local·pool 로 바뀌는 길도 같다.
    #[test]
    fn startup_guide_matches_lease_pick_across_kinds() {
        // ① s42 그대로: 위치 0 이 키(단계 3)이고 1단계가 풀 — 둘 다 풀.
        let cases: Vec<(Vec<TierRow>, &str, &str)> = vec![
            (
                vec![row("p", "pool", 1), row("l", "local", 2), key_row("k", 3)],
                "p",
                "pool",
            ),
            // ② 1단계 키가 한도 → 2단계 로컬(key → local).
            (
                {
                    let mut k = key_row("k", 1);
                    k.anywhere = false;
                    k.limited_here = Some(Limit::Quota);
                    vec![k, row("l", "local", 2)]
                },
                "l",
                "local",
            ),
            // ③ 1단계 로컬이 로그인 끊김 → 2단계 키(local → key).
            (
                {
                    let mut l = row("l", "local", 1);
                    l.anywhere = false;
                    l.here = false;
                    vec![l, key_row("k", 2)]
                },
                "k",
                "key",
            ),
            // ④ 한 단계 안에 키·로컬이 섞이면 점수 — 같은 점수면 목록 순서.
            (vec![key_row("k", 1), row("l", "local", 1)], "k", "key"),
        ];
        for (rows, id, kind) in cases {
            let lease = match pick(&rows, OP, None) {
                Tier::Use { chosen, .. } => chosen,
                t => panic!("lease pick {t:?}"),
            };
            let start = guide(&rows, OP, None).expect("guide");
            assert_eq!(start, lease, "기동 답 = 임대");
            assert_eq!((start.id(), kind_of(&start)), (Some(id), kind));
        }
    }

    /// 기다림이면 기동 답은 `T*` 의 줄(바쁨 무시)로 모드만 알린다 — 다음 단계 줄로 모드를 바꾸지 않는다.
    #[test]
    fn startup_guide_on_wait_stays_in_t_star() {
        let mut p = row("p", "pool", 1);
        p.leases = 2;
        let rows = vec![p, key_row("k", 2)];
        assert_eq!(pick(&rows, OP, None), Tier::Wait { t_star: 1 });
        let g = guide(&rows, OP, None).expect("guide");
        assert_eq!((g.id(), kind_of(&g)), (Some("p"), "pool"));
    }

    /// 기다림인데 `T*` 줄이 이 기기에 없으면 줄은 없고(`guide` 가 `None`) 그 단계를 따로 알린다 — 다음 단계 줄이 이 기기에
    /// 있어도 그 줄로 넘기지 않는다. 바쁨 기다림(이 기기에 줄이 있다)·어느 단계도 못 씀은 이것이 아니다.
    #[test]
    fn wait_with_no_line_on_this_device_is_told_apart() {
        let mut a = row("a", "pool", 1);
        a.here = false;
        let rows = vec![a.clone(), row("z", "local", 2)];
        assert_eq!(pick(&rows, OP, None), Tier::Wait { t_star: 1 });
        assert_eq!(guide(&rows, OP, None), None);
        assert_eq!(waits_off_device(&rows, &Pref::default(), OP, None), Some(1));
        // 다른 기기의 로그인 줄이 첫 단계를 쥔 경우도 같다(security B1).
        let mut login = row("login", "local", 1);
        login.row.operator_id = Some("00000000-0000-4000-8000-0000000000bb".into());
        login.here = false;
        assert_eq!(
            waits_off_device(&[login, row("z", "pool", 2)], &Pref::default(), OP, None),
            Some(1)
        );
        // 이 기기에 줄이 있는 바쁨 기다림 — 기동 답이 그 줄을 낸다.
        let mut busy = row("p", "pool", 1);
        busy.leases = 2;
        assert_eq!(waits_off_device(&[busy], &Pref::default(), OP, None), None);
        // 어느 단계도 못 씀 — 기다림이 아니다.
        a.anywhere = false;
        assert_eq!(waits_off_device(&[a], &Pref::default(), OP, None), None);
        // 지금 쓸 줄이 있다.
        assert_eq!(
            waits_off_device(&[row("u", "pool", 1)], &Pref::default(), OP, None),
            None
        );
    }

    #[test]
    fn startup_guide_is_none_when_exhausted() {
        let mut p = row("p", "pool", 1);
        p.anywhere = false;
        assert_eq!(guide(&[p], OP, None), None);
    }

    /// 표가 차면 가장 오래 안 물은 것 하나만 빠진다 — 다른 에이전트의 시간은 그대로 간다.
    #[test]
    fn a_full_yield_clock_drops_only_the_oldest() {
        let mut c = YieldClock::default();
        let t0 = std::time::Instant::now();
        let at = |s: u64| t0 + std::time::Duration::from_secs(s);
        assert!(c.may_yield("oldest".into(), at(0)));
        assert!(c.may_yield("waiting".into(), at(1)));
        for i in 2..YIELDS_MAX {
            assert!(c.may_yield(format!("k{i}"), at(2)));
        }
        assert_eq!(c.0.len(), YIELDS_MAX);
        assert!(c.may_yield("new".into(), at(60)));
        assert_eq!(c.0.len(), YIELDS_MAX);
        assert!(!c.0.contains_key("oldest"));
        assert!(
            !c.may_yield("waiting".into(), at(121)),
            "처음부터 세던 시간이 남는다"
        );
    }

    #[test]
    fn root_channel_sql_reads_only() {
        assert!(ROOT_CHANNEL_SQL.starts_with("select channel_id::text from message"));
    }
}
