//! s245 W-B — 한도 대기 길. 「기다리면 풀리는」 실패(러너가 풀리는 때를 실은 구독 한도)는
//! 실패로 닫지 않고 기다림으로 남긴다: 실패 글은 그대로 서되 위임 의무를 닫지 않고, 풀리는 때에 대기 줄 + 예약 행
//! (`turn.wake` 와 같은 꼴)을 세운다. 턴 끝 판정은 걸린 예약을 기다림으로 읽는다(`turn_end_judge`).
//!
//! 스위치 `HARKROOM_QUOTA_WAIT=on`(기본 꺼짐, 등록부 [`super::switches::QUOTA_WAIT`] — 스위치 표 → env → 기본값).
//! 꺼져 있으면 실패 글은 지금처럼 의무를 닫는다. 켜져 있으면 스레드 안 에이전트 실패 글마다 측정 한 줄([`KIND_QUOTA_WAIT`])을 남긴다.
//! `shadow` 면 같은 판정을 하되 측정 한 줄([`KIND_QUOTA_WAIT_SHADOW`])만 남긴다 — 실패 글은 꺼졌을 때처럼 의무를 닫고 대기 줄·예약은 없다.
//! 사람의 새 발화 없이 이어진 대기 수에는 상한이 없다 — `turn.wake` 와 같다.
//! 풀리는 때는 서버가 정한다 — 러너가 실은 값은 [`MIN_WAIT_MS`]~[`MAX_WAIT_MS`] 안으로 자른다(턴이 스스로 건 예약의 상한과 같다).
//! 풀리는 때가 이미 지난 실패는 하한(1분 뒤)으로 잘린다 — 깨어난 턴이 같은 지난 시각으로 또 실패하면 1분마다 턴이 돈다.
//! [`super::switches::QUOTA_WAIT_BACKOFF`] 가 켜지면 그런 줄은 그 스레드의 최근 같은 줄 수만큼 벌려 세운다([`stale_wait_ms`]).
//!
//! 모델 회사의 429([`Wait::RateLimit`])는 풀리는 때를 아무도 모른다 — 때는 러너의 값을 읽지 않고 서버가 정한다: 1분에서 두 배씩 한 시간까지
//! ([`RATE_LIMIT_PRIOR_SQL`], 위 스위치와 상관없이). 줄과 예약이 먼저 서고, 못 서면 보통 실패로 닫는다. 구독 한도 표지(`limit_noted_at`)는
//! 적지 않는다 — 깨어난 턴은 대기 줄이라는 새 원인으로 새 허가를 받는다.
//! 시킨 사람이 빈 줄(두 사람의 일이 섞였거나 모름)은 구독 한도 대기와 같이 시킨 사람의 멈추기로 닫지 않는다 — 다른 사람의 일을 멈출 수 있다.
//! 소유자의 멈추기는 닫는다.

use super::audience::audience_for;
use super::device_pick::Lean;
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, channel_is_dm, iso_ms,
    now_ms, post_in_tx,
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// 가장 이른 깨움 — `turn.wake` 의 하한과 같다.
pub const MIN_WAIT_MS: i64 = 60_000;
/// 가장 늦은 깨움 — 하루.
pub const MAX_WAIT_MS: i64 = 86_400_000;

/// 지난 시각 물러서기의 가장 긴 간격 — 한 시간. 풀리는 때를 모르는 채로 다시 해 보는 간격이다.
pub const STALE_MAX_WAIT_MS: i64 = 3_600_000;

/// 429 대기가 이 번째에 이르면 사람에게 한 번 알린다 — 1+2+4+8+16+32분을 기다린 뒤라 한 시간이 넘었다.
pub const RATE_LIMIT_TELL_AT: i64 = 7;
/// 그때 사람이 보는 글.
pub const RATE_LIMIT_TOLD_BODY: &str = "(AI 서비스가 요청이 많다며 받지 않는 상태(429)가 한 시간 넘게 이어지고 있습니다 — 한 시간 안쪽 간격으로 계속 다시 시도합니다. \
     기다리지 않으려면 이 에이전트를 멈추거나 다른 모델로 바꿔 주세요. 이 알림은 한 번만 올립니다.)";

/// 이어진 429 대기의 앞 번호 — `$1` 에이전트, `$2` 스레드 뿌리, `$3` 멈춘 턴의 일. 같은 일의 줄만 본다(다른 사람의 대기가 간격을 벌리지 않게).
/// 앞 줄이 깨운 지 30분이 넘었으면 깨어난 턴이 그동안 일을 한 것이라 이어진 것으로 치지 않는다 — 다시 1분부터다.
pub const RATE_LIMIT_PRIOR_SQL: &str = "select coalesce(max((m.meta->'wake'->>'quotaRetry')::int8), 0) \
     from message m join agent_wake k on k.message_id = m.id \
     where m.author_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid and k.account_id = $1::uuid \
       and m.meta->'wake'->>'quotaWait' = 'rate_limit' and k.auth_work_id is not distinct from $3::uuid \
       and k.canceled_at is null and k.wake_at > now() - interval '30 minutes'";

/// 멈춘 부름이 429 로 접으려 할 때 서는 글 — 러너의 멈춤 통지(`CANCELED_NOTICE`)와 같은 글이다.
pub const STOPPED_BODY: &str = "(중단 요청을 받아 이 턴을 멈췄습니다 — 다시 시도하지 않습니다. 이어서 하려면 다시 불러 주세요.)";

/// 그 알림 글의 `meta.kind` — 실패가 아니라 기다림의 소식이다(실패 카드·[다시 부르기] 없음). 칸은 사람 채팅이다([`super::chat_lane`]).
pub const WAIT_NOTE_KIND: &str = "waitNote";

/// 429 가 오래 이어진다고 사람에게 알리는 보통 글 — 머리 주인(DM 이면 상대)이 받는다. 서버 알림이라 넘겨받은 일을 닫지도 밀지도 않는다.
/// 돌려주는 값은 글이 섰는가.
pub async fn tell_rate_limit(
    st: &PostState,
    channel: &str,
    thread: &str,
    agent: &str,
) -> sqlx::Result<bool> {
    let audience = audience_for(&st.write, channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, channel).await?;
    let input = PostBody {
        body: RATE_LIMIT_TOLD_BODY.to_owned(),
        attachment_ids: Vec::new(),
        thread_root: Some(thread.to_owned()),
        also_in_channel: false,
    };
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from(WAIT_NOTE_KIND));
    let origin = Origin {
        meta,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let out = post_in_tx(
        st, channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    Ok(matches!(out, Outcome::Posted { .. }))
}

/// 세운 대기 줄(행 JSON)이 몇 번째 이어진 대기인가.
pub fn retry_of(row: &str) -> Option<i64> {
    serde_json::from_str::<Value>(row)
        .ok()?
        .pointer("/meta/wake/quotaRetry")?
        .as_i64()
}

/// 풀리는 때가 이미 지난 실패인가(순수) — 러너가 실은 시각이 지금 이하일 때만.
pub fn is_stale(w: Wait, now: i64) -> bool {
    matches!(w, Wait::Until(ms) if ms <= now)
}

/// 지난 시각 실패의 대기 간격(ms, 순수) — `prior` 는 그 스레드에서 이 에이전트가 최근 세운 지난 시각 대기 줄 수.
/// 0이면 하한(1분), 하나 늘 때마다 두 배, [`STALE_MAX_WAIT_MS`] 에서 멈춘다.
pub fn stale_wait_ms(prior: i64) -> i64 {
    let doubled = MIN_WAIT_MS.saturating_mul(1_i64 << prior.clamp(0, 16));
    doubled.min(STALE_MAX_WAIT_MS)
}

/// 그 에이전트의 실패에 지난 시각 물러서기가 켜져 있는가와, 그 값이 시험 범위 줄에서 왔는가.
/// **`agent` 는 서버가 아는 글 작성자만 준다**([`super::switches::read_traced`]).
pub fn backoff_for(agent: Option<&str>) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::QUOTA_WAIT_BACKOFF, agent);
    (r.value == "on", r.trial)
}

/// 측정 종류 — 지난 시각 물러서기로 세운 대기 줄 한 건. `detail.retry` 는 그 스레드에서 몇 번째 지난 시각 줄인가(1부터),
/// `detail.waitMs` 는 건 간격, `detail.step` 은 `first`(하한 그대로) | `grew`(하한보다 벌어짐).
pub const KIND_QUOTA_WAIT_BACKOFF: &str = "quota.wait_backoff";

/// 물러서기 측정 줄(순수). 글 본문·핸들은 싣지 않는다 — id 와 횟수·간격만.
pub fn backoff_event(
    agent: &str,
    channel: &str,
    thread: &str,
    retry: i64,
    wait_ms: i64,
    trial: bool,
) -> super::measure::Event {
    let mut detail = Map::new();
    detail.insert("retry".into(), Value::from(retry));
    detail.insert("waitMs".into(), Value::from(wait_ms));
    let step = if wait_ms > MIN_WAIT_MS {
        "grew"
    } else {
        "first"
    };
    detail.insert("step".into(), Value::from(step));
    if trial {
        detail.insert(super::switch_trial::TRIAL_MARK.into(), Value::from(true));
    }
    super::measure::Event {
        kind: KIND_QUOTA_WAIT_BACKOFF,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: None,
        value: None,
        detail: Some(Value::Object(detail)),
    }
}

/// 그 스레드에서 이 에이전트가 최근 6시간에 세운 지난 시각 대기 줄 수 — `$1` 에이전트, `$2` 스레드 뿌리.
/// 줄의 `meta.wake.quotaRetry` 가 표지다(물러서기가 켜져 있을 때 세운 줄에만 붙는다). 6시간이 지나면 다시 1분부터다.
pub const STALE_COUNT_SQL: &str = "select count(*) from message m \
     where m.author_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid \
       and m.meta->'wake' ? 'quotaRetry' and m.created_at > now() - interval '6 hours'";

/// 측정 종류 — 스위치가 `shadow` 일 때, 켜져 있었다면 기다림이 됐을 실패 글 한 건.
/// `detail.wait` 는 갈래(`quota` | `rate_limit`), `detail.verdict` 는 `would_wait`(대기 줄을 세웠을 것),
/// `detail.wakeAt` 은 깨웠을 시각. 켜졌을 때는 한 스레드에 대기 줄이 하나지만 이 줄은 실패 글마다 선다.
pub const KIND_QUOTA_WAIT_SHADOW: &str = "quota.wait_shadow";

/// 스위치의 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Off,
    /// 판정만 적는다 — 의무는 지금처럼 닫히고 대기 줄·예약은 없다.
    Shadow,
    On,
}

impl Switch {
    /// 기동 로그에 적는 이름(`front: quota wait <이름>`).
    pub fn label(self) -> &'static str {
        match self {
            Switch::Off => "off",
            Switch::Shadow => "shadow",
            Switch::On => "on",
        }
    }
}

/// 스위치 글자 → 방식(순수, 대소문자·앞뒤 공백 무시). `shadow`·`on` 이 아니면 꺼짐이다.
pub fn parse_switch(raw: Option<&str>) -> Switch {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Switch::Shadow,
        Some("on") => Switch::On,
        _ => Switch::Off,
    }
}

/// `shadow` 판정 한 번의 측정 줄(순수). 글 본문·핸들은 싣지 않는다 — id 와 갈래·시각만.
pub fn shadow_event(
    agent: &str,
    channel: &str,
    thread: &str,
    w: Wait,
    now: i64,
) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_QUOTA_WAIT_SHADOW,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: None,
        value: None,
        detail: Some(json!({
            "wait": w.tag(),
            "verdict": "would_wait",
            "wakeAt": iso_ms(wake_at_ms(w, now)),
        })),
    }
}

/// 측정 종류 — 스위치가 `on` 일 때 스레드 안 에이전트 실패 글 한 건의 판정.
/// `detail.verdict` 는 [`Handled`] 의 이름(`waited` 대기 줄을 세움 · `already_waiting` 이미 걸려 있어 더 세우지 않음 ·
/// `closed` 기다림이 아니라 지금처럼 닫음 · `line_failed` 대기 줄을 못 세움 · `line_only` 실패 글 없이 대기 줄만 세움),
/// `detail.wait` 는 갈래(기다림일 때만).
pub const KIND_QUOTA_WAIT: &str = "quota.wait";

/// 켜진 길에서 실패 글 한 건이 어떻게 처리됐나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handled {
    Waited,
    AlreadyWaiting,
    Closed,
    LineFailed,
    /// 실패 글을 세우지 않고 대기 줄만 세웠다([`super::switches::QUOTA_WAIT_LINE_ONLY`]).
    LineOnly,
}

impl Handled {
    pub fn name(self) -> &'static str {
        match self {
            Handled::Waited => "waited",
            Handled::AlreadyWaiting => "already_waiting",
            Handled::Closed => "closed",
            Handled::LineFailed => "line_failed",
            Handled::LineOnly => "line_only",
        }
    }
}

/// 켜진 길의 측정 줄(순수). 글 본문·핸들은 싣지 않는다 — id 와 갈래·판정만.
/// `trial` 이면 시험 표지([`super::switch_trial::TRIAL_MARK`])를 붙인다 — 시험 판정은 그 표지가 있는 줄만 센다.
pub fn on_event(
    agent: &str,
    channel: &str,
    thread: &str,
    w: Option<Wait>,
    handled: Handled,
    trial: bool,
) -> super::measure::Event {
    let mut detail = Map::new();
    detail.insert("verdict".into(), Value::from(handled.name()));
    if let Some(w) = w {
        detail.insert("wait".into(), Value::from(w.tag()));
    }
    if trial {
        detail.insert(super::switch_trial::TRIAL_MARK.into(), Value::from(true));
    }
    super::measure::Event {
        kind: KIND_QUOTA_WAIT,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: None,
        value: None,
        detail: Some(Value::Object(detail)),
    }
}

/// 그 에이전트의 실패 글에 유효한 방식과, 그 값이 시험 범위 줄에서 왔는가(스위치 표 → env → 기본값).
/// **`agent` 는 서버가 아는 글 작성자만 준다**([`super::switches::read_traced`]). 모르면 전체 값이다.
pub fn switch_for(agent: Option<&str>) -> (Switch, bool) {
    let r = super::switches::read_traced(&super::switches::QUOTA_WAIT, agent);
    (parse_switch(Some(r.value)), r.trial)
}

/// 그 에이전트의 실패에 「대기 줄만」이 켜져 있는가와, 그 값이 시험 범위 줄에서 왔는가.
/// **`agent` 는 서버가 아는 글 작성자만 준다**([`super::switches::read_traced`]).
pub fn line_only_for(agent: Option<&str>) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::QUOTA_WAIT_LINE_ONLY, agent);
    (parse_line_only(r.value), r.trial)
}

/// 스위치 글자 → 대기 줄만인가(순수).
pub fn parse_line_only(v: &str) -> bool {
    v == "on"
}

/// 실패 글을 건너뛰어도 되는가(순수) — 방식이 `on` 이고, 「대기 줄만」이 켜져 있고, 기다림으로 읽혔고, 보낸 쪽이 「이유는 전부
/// 기다리면 풀리는 한도」라고 실었고(`wait_only` — 본문에 다른 이유가 섞였으면 그 글을 사람이 봐야 한다), 그 실패가 사람의 차례를
/// 알리는 글이 아닐 때만. 하나라도 아니면 실패 글은 지금처럼 선다.
pub fn skips_failure_post(
    mode: Switch,
    line_only: bool,
    waits: bool,
    wait_only: bool,
    tells_a_person: bool,
) -> bool {
    mode == Switch::On && line_only && waits && wait_only && !tells_a_person
}

/// 대기 줄 세우기의 결말.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scheduled {
    /// 줄과 예약이 섰다 — 줄의 행(JSON).
    Posted(String),
    /// 이미 걸린 한도 대기 예약이 있어 세우지 않았다.
    AlreadyWaiting,
    /// 줄이 서지 않았다(거절·행을 못 읽음).
    NotPosted,
}

/// 기다림의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// 러너가 풀리는 때(`waitUntil`)를 실은 실패 — 구독 한도.
    Until(i64),
    /// 모델 회사의 429 — 풀리는 때를 모른다. 간격은 서버가 벌린다([`stale_wait_ms`]).
    RateLimit,
}

/// `message.fail` 의 표지 — 429 로 이 부름을 접는다.
pub const RATE_LIMITED_CODE: &str = "rate_limited";

impl Wait {
    fn tag(self) -> &'static str {
        match self {
            Wait::Until(_) => "quota",
            Wait::RateLimit => "rate_limit",
        }
    }
}

/// 이 실패가 기다림인가(순수) — 러너가 풀리는 때를 실었을 때. `provider_lane` + `key_cap` 은 없앤 키 하루 상한에 막힌 턴이다
/// (판올림 사이에 옛 서버의 답을 받은 러너) — 이제 막는 것이 없으니 이미 풀린 것으로 보고 곧 다시 띄운다.
pub fn classify(
    code: Option<&str>,
    lane: Option<&str>,
    wait_until_ms: Option<i64>,
) -> Option<Wait> {
    if code == Some("provider_lane") && lane == Some("key_cap") {
        return Some(Wait::Until(0));
    }
    if code == Some(RATE_LIMITED_CODE) {
        return Some(Wait::RateLimit);
    }
    wait_until_ms.map(Wait::Until)
}

/// 깨울 시각(ms, 순수) — 하한·상한 안으로 자른다.
pub fn wake_at_ms(w: Wait, now: i64) -> i64 {
    let at = match w {
        Wait::Until(ms) => ms,
        Wait::RateLimit => now,
    };
    at.clamp(now + MIN_WAIT_MS, now + MAX_WAIT_MS)
}

/// 대기 줄 본문(순수) — 에이전트가 깨어나 읽는 사유다.
pub fn line_body(w: Wait) -> &'static str {
    match w {
        Wait::Until(_) => "사용 한도에 닿아 기다린다 — 한도가 풀리는 때 하던 일을 이어서 한다",
        Wait::RateLimit => {
            "AI 서비스가 요청이 많다며 받지 않아(429) 기다린다 — 잠시 뒤 같은 모델로 하던 일을 이어서 한다"
        }
    }
}

/// 대기 줄 meta(순수) — `turn.wake` 의 `wake` 에 갈래 표지 `quotaWait` 하나를 더한 것.
pub fn line_meta(w: Wait, wake_at: &str) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("wake"));
    meta.insert(
        "wake".into(),
        json!({ "wakeAt": wake_at, "reason": line_body(w), "quotaWait": w.tag() }),
    );
    meta
}

/// [`line_meta`] 에 지난 시각 줄의 표지 `quotaRetry`(그 스레드에서 몇 번째인가, 1부터)를 더한 것(순수). `None` 이면 [`line_meta`] 그대로다.
pub fn line_meta_retry(w: Wait, wake_at: &str, retry: Option<i64>) -> Map<String, Value> {
    let mut meta = line_meta(w, wake_at);
    if let (Some(n), Some(Value::Object(wake))) = (retry, meta.get_mut("wake")) {
        wake.insert("quotaRetry".into(), Value::from(n));
    }
    meta
}

/// 그 스레드에 이 에이전트의 한도 대기 예약이 이미 걸려 있는가 — `$1` 에이전트, `$2` 스레드 뿌리.
/// 같은 한도에 턴이 여러 번 부딪혀도 대기 줄은 하나다(턴이 스스로 건 다른 예약은 세지 않는다).
pub const PENDING_SQL: &str = "select exists (select 1 from agent_wake k join message m on m.id = k.message_id \
     where k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
       and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait')";

/// 예약 행 — `$1` 담당, `$2` 채널, `$3` 대기 줄, `$4` 깨울 시각(대기 줄 meta 의 `wakeAt` 과 같은 값), `$5` 멈춘 턴의 일.
const WAKE_SQL: &str = "insert into agent_wake (account_id, channel_id, message_id, wake_at, auth_work_id) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::timestamptz, $5::uuid)";

/// 대기 줄의 커밋 앞 같은 tx 에서 예약 행을 쓴다 — 줄과 예약이 함께 서거나 함께 없다. 예약을 못 쓰면 `Err` 로 올라가
/// 글 쓰기 tx 가 통째로 되돌려진다(예약 없는 대기 줄이 남으면 그 줄은 아무도 깨우지 않는다). 거절은 하지 않는다.
#[derive(Debug)]
struct WakeRow<'a> {
    agent: &'a str,
    channel: &'a str,
    wake_at: &'a str,
    /// 한도에 걸린 턴의 원인 글 — 그 턴을 시킨 사람을 줄에 옮겨 적는 데만 쓴다. 모르면 적지 않는다.
    cause: Option<&'a str>,
    /// 멈춘 턴의 일([`super::wake_origin::stopped_work`]).
    work: Option<&'a str>,
    thread: &'a str,
    /// 멈춘 턴에 지정한 연결 — 이 줄로 옮겨 단다. 못 옮기면 줄도 서지 않는다.
    pick: Option<&'a super::run_pick::Held>,
    /// 멈춘 턴의 부름에 적힌 기기 목록 — 이 줄로 옮겨 적는다. 못 옮기면 줄도 서지 않는다.
    devices: Option<&'a super::device_pick::Written>,
}

impl BeforeCommit for WakeRow<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        line_id: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            sqlx::query(WAKE_SQL)
                .bind(self.agent)
                .bind(self.channel)
                .bind(line_id)
                .bind(self.wake_at)
                .bind(self.work)
                .execute(&mut **tx)
                .await?;
            if let Some(held) = self.pick {
                super::run_pick::carry_to(tx, self.agent, self.thread, held, line_id).await?;
            }
            if let Some(w) = self.devices {
                w.carry_to(tx, self.agent, line_id).await?;
            }
            super::principal_shadow::stamp_wait_line(tx, line_id, self.agent, self.cause).await;
            Ok(None)
        })
    }
}

/// [`schedule_line`] — 줄이 올라갔으면 `true`, 이미 걸려 있어 올리지 않았으면 `false`.
pub async fn schedule(
    st: &PostState,
    channel: &str,
    thread: &str,
    agent: &str,
    w: Wait,
    cause: Option<&str>,
) -> sqlx::Result<bool> {
    Ok(matches!(
        schedule_line(st, channel, thread, agent, w, cause).await?,
        Scheduled::Posted(_)
    ))
}

/// [`schedule_picked`] — 지정한 연결이 없는 턴.
pub async fn schedule_line(
    st: &PostState,
    channel: &str,
    thread: &str,
    agent: &str,
    w: Wait,
    cause: Option<&str>,
) -> sqlx::Result<Scheduled> {
    schedule_picked(st, channel, thread, agent, w, cause, None).await
}

/// 대기 줄 + 예약 행. 작성자는 그 에이전트다(목적 루프의 다시 부름 줄과 같다) — 사람 글 갈래를 타지 않고, 깨어난 턴은 사람 턴으로 읽히지 않는다.
/// 줄과 예약 행은 한 tx 다([`WakeRow`]) — 예약 행을 못 쓰면 줄도 서지 않고 `Err` 다(부르는 쪽은 실패 글을 그대로 세운다).
/// `pick` 은 멈춘 턴에 지정한 연결이다 — 같은 tx 에서 그 줄로 옮겨 달고, 이미 걸린 줄에 기대면 그 줄로 옮긴다.
pub async fn schedule_picked(
    st: &PostState,
    channel: &str,
    thread: &str,
    agent: &str,
    w: Wait,
    cause: Option<&str>,
    pick: Option<&super::run_pick::Held>,
) -> sqlx::Result<Scheduled> {
    let mut conn = st.write.acquire().await?;
    let work = super::wake_origin::stopped_work(&mut conn, agent, cause, thread).await;
    let devices = super::device_pick::written(&mut conn, agent, thread, cause).await?;
    let lean =
        super::device_pick::lean(&mut conn, agent, thread, devices.as_ref(), work.as_deref())
            .await?;
    // 대기 줄은 사람별로 하나다 — 다른 사람의 턴이 걸어 둔 줄에 이 턴의 일을 얹지 않는다. 일이 다르면 걸린 예약의 일을 비운다.
    // 기기 목록이 다른 부름끼리도 줄을 나눠 쓰지 않는다.
    let pending: bool = match &lean {
        Lean::Own => false,
        Lean::Line(_) => true,
        Lean::Any => {
            match super::wake_origin::lean_on_wait(&mut conn, agent, thread, work.as_deref()).await
            {
                Some(p) => p,
                None => {
                    sqlx::query_scalar(PENDING_SQL)
                        .bind(agent)
                        .bind(thread)
                        .fetch_one(&mut *conn)
                        .await?
                }
            }
        }
    };
    if pending {
        // 시킨 사람 잇기 — 걸려 있는 줄이 이 턴의 일까지 잇게 되므로, 두 턴의 값이 다르거나 모르면 줄의 값을 비운다.
        super::principal_shadow::merge_wait_line(&mut conn, agent, thread, cause).await;
        if let Some(held) = pick {
            use super::run_pick::{carry_to, carry_to_waiting};
            match &lean {
                Lean::Line(l) => carry_to(&mut conn, agent, thread, held, l).await?,
                _ => carry_to_waiting(&mut conn, agent, thread, held, work.as_deref()).await?,
            }
        }
        return Ok(Scheduled::AlreadyWaiting);
    }
    drop(conn);
    let now = now_ms();
    // 풀리는 때가 이미 지났으면 하한으로 잘려 1분 뒤다 — 물러서기가 켜져 있으면 최근 같은 줄 수만큼 벌린다.
    let (backoff, backoff_trial) = backoff_for(Some(agent));
    let retry = if w == Wait::RateLimit {
        let prior: i64 = sqlx::query_scalar(RATE_LIMIT_PRIOR_SQL)
            .bind(agent)
            .bind(thread)
            .bind(work.as_deref())
            .fetch_one(&st.write)
            .await?;
        Some((prior + 1, stale_wait_ms(prior)))
    } else if backoff && is_stale(w, now) {
        let prior: i64 = sqlx::query_scalar(STALE_COUNT_SQL)
            .bind(agent)
            .bind(thread)
            .fetch_one(&st.write)
            .await?;
        Some((prior + 1, stale_wait_ms(prior)))
    } else {
        None
    };
    let wake_at = iso_ms(match retry {
        Some((_, wait_ms)) => now + wait_ms,
        None => wake_at_ms(w, now),
    });
    let audience = audience_for(&st.write, channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, channel).await?;
    let input = PostBody {
        body: line_body(w).to_owned(),
        attachment_ids: Vec::new(),
        thread_root: Some(thread.to_owned()),
        also_in_channel: false,
    };
    let wake_row = WakeRow {
        agent,
        channel,
        wake_at: &wake_at,
        cause,
        work: work.as_deref(),
        thread,
        pick,
        devices: devices.as_ref(),
    };
    let origin = Origin {
        ui: None,
        meta: line_meta_retry(w, &wake_at, retry.map(|r| r.0)),
        wake: true,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&wake_row),
        ..Origin::default()
    };
    let posted = post_in_tx(
        st, channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let Outcome::Posted { row, .. } = posted else {
        return Ok(Scheduled::NotPosted);
    };
    if let Some((n, wait_ms)) = retry.filter(|_| w != Wait::RateLimit) {
        super::measure::record(backoff_event(
            agent,
            channel,
            thread,
            n,
            wait_ms,
            backoff_trial,
        ));
    }
    Ok(Scheduled::Posted(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실패 글을 건너뛰는 것은 네 조건이 모두 맞을 때뿐이다 — 하나라도 아니면 실패 글이 선다.
    #[test]
    fn the_failure_post_is_skipped_only_when_everything_lines_up() {
        assert!(skips_failure_post(Switch::On, true, true, true, false));
        assert!(!skips_failure_post(Switch::Shadow, true, true, true, false));
        assert!(!skips_failure_post(Switch::Off, true, true, true, false));
        assert!(!skips_failure_post(Switch::On, false, true, true, false));
        // 풀리는 때를 못 읽은 실패는 기다림이 아니다.
        assert!(!skips_failure_post(Switch::On, true, false, true, false));
        // 보낸 쪽이 「이유는 전부 한도」라고 싣지 않았으면(칸을 모르는 러너 포함) 실패 글이 선다.
        assert!(!skips_failure_post(Switch::On, true, true, false, false));
        // 사람의 차례를 알리는 실패는 그 사람이 봐야 한다.
        assert!(!skips_failure_post(Switch::On, true, true, true, true));
        assert!(parse_line_only("on") && !parse_line_only("off"));
        assert_eq!(super::super::switches::QUOTA_WAIT_LINE_ONLY.default, "off");
        assert_eq!(Handled::LineOnly.name(), "line_only");
    }

    #[test]
    fn the_registry_row_reads_the_same_words_as_the_switch() {
        let sw = &crate::core::switches::QUOTA_WAIT;
        assert_eq!(sw.default, "off");
        assert_eq!(parse_switch(Some(sw.default)), Switch::Off);
        for v in sw.values {
            assert_eq!(parse_switch(Some(v)).label(), *v);
        }
        assert!(crate::core::switches::find(sw.key).is_some());
    }

    #[test]
    fn the_on_line_carries_the_verdict_and_marks_a_trial_only_when_told() {
        let e = on_event("a", "c", "t", Some(Wait::Until(5)), Handled::Waited, true);
        assert_eq!(e.kind, KIND_QUOTA_WAIT);
        assert_eq!(e.account_id.as_deref(), Some("a"));
        let d = e.detail.unwrap();
        assert_eq!(d["verdict"], "waited");
        assert_eq!(d["wait"], "quota");
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
        let d = on_event("a", "c", "t", None, Handled::Closed, false)
            .detail
            .unwrap();
        assert_eq!(d["verdict"], "closed");
        assert!(d.get("wait").is_none());
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
        let names: Vec<_> = [
            Handled::Waited,
            Handled::AlreadyWaiting,
            Handled::Closed,
            Handled::LineFailed,
        ]
        .iter()
        .map(|h| h.name())
        .collect();
        assert_eq!(
            names,
            ["waited", "already_waiting", "closed", "line_failed"]
        );
    }

    #[test]
    fn the_startup_label_names_each_mode() {
        assert_eq!(parse_switch(None).label(), "off");
        assert_eq!(parse_switch(Some("shadow")).label(), "shadow");
        assert_eq!(parse_switch(Some("on")).label(), "on");
    }

    #[test]
    fn switch_reads_shadow_and_on_and_anything_else_is_off() {
        assert_eq!(parse_switch(Some(" ON ")), Switch::On);
        assert_eq!(parse_switch(Some(" Shadow ")), Switch::Shadow);
        for off in [
            None,
            Some(""),
            Some("off"),
            Some("1"),
            Some("true"),
            Some("shadow,on"),
        ] {
            assert_eq!(parse_switch(off), Switch::Off, "{off:?}");
        }
    }

    #[test]
    fn shadow_line_carries_the_verdict_and_no_text() {
        let now = 1_796_358_008_000;
        let e = shadow_event("a", "c", "t", Wait::Until(0), now);
        assert_eq!(e.kind, KIND_QUOTA_WAIT_SHADOW);
        assert_eq!(e.account_id.as_deref(), Some("a"));
        assert_eq!(e.channel_id.as_deref(), Some("c"));
        assert_eq!(e.thread_root_id.as_deref(), Some("t"));
        let d = e.detail.unwrap();
        assert_eq!(d["wait"], "quota");
        assert_eq!(d["verdict"], "would_wait");
        assert_eq!(d["wakeAt"], iso_ms(now + MIN_WAIT_MS));
        let d = shadow_event("a", "c", "t", Wait::Until(now + 120_000), now)
            .detail
            .unwrap();
        assert_eq!(d["wait"], "quota");
        assert_eq!(d["verdict"], "would_wait");
        assert_eq!(d.as_object().unwrap().len(), 3);
    }

    #[test]
    fn an_old_key_cap_is_already_released_and_plain_failures_do_not_wait() {
        assert_eq!(
            classify(Some("provider_lane"), Some("key_cap"), Some(5)),
            Some(Wait::Until(0))
        );
        assert_eq!(classify(None, None, Some(5)), Some(Wait::Until(5)));
        // 표지가 죽었거나 다른 표지에 붙은 key_cap 은 기다림이 아니다.
        assert_eq!(classify(None, Some("key_cap"), None), None);
        assert_eq!(classify(Some("account_gate"), Some("key_cap"), None), None);
        assert_eq!(
            classify(Some("provider_lane"), Some("forbidden"), None),
            None
        );
    }

    /// 429 는 러너가 실은 때를 읽지 않는다. 사람에게 알리는 번째는 한 시간을 기다린 뒤다.
    #[test]
    fn a_rate_limit_waits_on_the_servers_clock() {
        let w = classify(Some(RATE_LIMITED_CODE), None, Some(i64::MAX));
        assert_eq!(w, Some(Wait::RateLimit));
        let now = 1_796_358_008_000;
        assert_eq!(wake_at_ms(Wait::RateLimit, now), now + MIN_WAIT_MS);
        assert!(!is_stale(Wait::RateLimit, now));
        let meta = Value::Object(line_meta_retry(Wait::RateLimit, "x", Some(3)));
        assert_eq!(meta["wake"]["quotaWait"], "rate_limit");
        assert_eq!(retry_of(&json!({ "meta": meta }).to_string()), Some(3));
        assert_eq!(retry_of("{}"), None);
        let waited: i64 = (0..RATE_LIMIT_TELL_AT - 1).map(stale_wait_ms).sum();
        assert!(waited > 3_600_000 && waited < 2 * 3_600_000, "{waited}");
    }

    #[test]
    fn wake_time_is_clamped() {
        let now = 1_796_358_008_000;
        // 지난 시각·너무 먼 시각은 하한·상한으로.
        assert_eq!(wake_at_ms(Wait::Until(0), now), now + MIN_WAIT_MS);
        assert_eq!(wake_at_ms(Wait::Until(i64::MAX), now), now + MAX_WAIT_MS);
        assert_eq!(wake_at_ms(Wait::Until(now + 120_000), now), now + 120_000);
    }

    /// 지난 시각만 물러선다 — 앞날의 시각은 아니다. 간격은 1분에서 두 배씩, 한 시간에서 멈춘다.
    #[test]
    fn a_past_release_time_backs_off_and_stops_at_an_hour() {
        let now = 1_796_358_008_000;
        assert!(is_stale(Wait::Until(now), now));
        assert!(is_stale(Wait::Until(0), now));
        assert!(!is_stale(Wait::Until(now + 1), now));
        let steps: Vec<_> = (0..8).map(stale_wait_ms).collect();
        assert_eq!(
            steps,
            [
                60_000, 120_000, 240_000, 480_000, 960_000, 1_920_000, 3_600_000, 3_600_000
            ]
        );
        assert_eq!(stale_wait_ms(-3), MIN_WAIT_MS);
        assert_eq!(stale_wait_ms(i64::MAX), STALE_MAX_WAIT_MS);
        assert_eq!(super::super::switches::QUOTA_WAIT_BACKOFF.default, "off");
    }

    #[test]
    fn the_backoff_line_names_the_step_and_marks_a_trial_only_when_told() {
        let d = backoff_event("a", "c", "t", 1, 60_000, false)
            .detail
            .unwrap();
        assert_eq!(d["retry"], 1);
        assert_eq!(d["waitMs"], 60_000);
        assert_eq!(d["step"], "first");
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
        let e = backoff_event("a", "c", "t", 2, 120_000, true);
        assert_eq!(e.kind, KIND_QUOTA_WAIT_BACKOFF);
        let d = e.detail.unwrap();
        assert_eq!(d["step"], "grew");
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
    }

    #[test]
    fn the_retry_tag_rides_on_the_wake_meta_only_when_given() {
        let m = Value::Object(line_meta_retry(Wait::Until(1), "x", Some(3)));
        assert_eq!(m["wake"]["quotaRetry"], 3);
        assert_eq!(m["wake"]["quotaWait"], "quota");
        assert_eq!(
            line_meta_retry(Wait::Until(1), "x", None),
            line_meta(Wait::Until(1), "x")
        );
    }

    #[test]
    fn line_meta_is_a_wake_line_with_a_tag() {
        let m = Value::Object(line_meta(Wait::Until(1), "2026-12-04T15:00:00.000Z"));
        assert_eq!(m["kind"], "wake");
        assert_eq!(m["wake"]["wakeAt"], "2026-12-04T15:00:00.000Z");
        assert_eq!(m["wake"]["quotaWait"], "quota");
        assert_eq!(
            Value::Object(line_meta(Wait::Until(1), "x"))["wake"]["quotaWait"],
            "quota"
        );
    }
}
