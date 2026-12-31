//! 기준선 측정 기록(A1) — 표 `measure_event`(migration 178). 뒤 단계의 「켬」 판단이 비교할 지금 값을 쌓는다.
//!
//! - **기록만 한다.** 동작은 바꾸지 않는다: [`record`] 는 요청 밖(`tokio::spawn`)에서 한 줄을 넣고, 실패는 로그 한 줄로 삼킨다.
//!   부른 쪽의 트랜잭션·응답·지연에 닿지 않는다.
//! - 켜는 곳은 `main.rs` 한 군데([`enable`]) — 쓰기 풀에 [`MEASURE_PRIVILEGES`] 가 다 있을 때만. 안 켜졌으면 [`record`] 는 아무것도 안 한다.
//! - 글 본문·핸들은 싣지 않는다 — id 와 수, 갈래 이름만.
//! - 읽기는 [`summary`]·`GET /measure/summary`([`summary_route`], 관리자만) — 기간 안의 `kind`·갈래별 건수와 `value` 의 합·평균·p50·p95·최댓값.
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 승인을 찾는 데 걸린 µs(`value`) — `detail.branch` 는 `hit`·`miss`. [`super::judge_shadow`].
pub const KIND_JUDGE_MATCH: &str = "judge.match";
/// 새 판정을 지금 답과 견준 한 건 — `value` 는 판정에 걸린 µs, `detail.branch` 는 `same`·`stricter`·`looser`·`uncompared`,
/// `detail.reason` 은 연 승인의 종류나 닫은 까닭 코드. [`super::judge_shadow`].
pub const KIND_JUDGE_SHADOW: &str = "judge.shadow";
/// 멘션이 inbox 에 들어온 뒤 턴 임대가 나기까지 기다린 초(`value`). `turn_lease::issue`.
pub const KIND_QUEUE_WAIT: &str = "queue.wait";
/// 머지 권한 거절 한 건 — `detail.code`·`detail.branch`. `merge_checks` 의 거절 세 곳.
pub const KIND_MERGE_DENIED: &str = "merge.denied";
/// 위임 담당의 턴 끝 update 한 건(V3) — `ref_id` 는 위임 id, `detail.news` 는 `progress`(결과 글이 아닌 진행 소식)·`result`(늦은 보고 등
/// 결과 글), `detail.woke` 는 그 줄로 위임자를 깨웠는가, `detail.noProgressWake` 는 그때의 스위치. 스위치가 꺼져 있어도 적힌다 —
/// 켜기 전 값이다. `loops::delegation_deadline::flush_updates`.
pub const KIND_DELEGATION_UPDATE: &str = "delegation.update";
/// 위임 의무 하나가 닫힌 결말 — `detail.outcome`·`detail.reason`. 기한 스윕·위임자 닫기.
pub const KIND_DELEGATION_OUTCOME: &str = "delegation.outcome";
/// 에이전트 글이 `@핸들` 을 적었지만 깨우지 못한 호출 — `detail.reason`. `mention_calls::resolve`.
pub const KIND_CALL_MISSED: &str = "call.missed";
/// 글자 멘션 깨움을 걷은 글 한 건(C2) — `value` 는 걷은 수, `detail.branch` 는 `account`·`team`. `text_mention_wake::apply`.
pub const KIND_TEXT_WAKE_OFF: &str = "call.text_wake_off";
/// 턴 하나의 토큰 — `value` 는 합, `detail` 에 harness·model·input·output·cacheRead·cacheWrite·messages·durationMs(모르는 칸은 없음). [`turn_tokens`].
/// 러너가 임대 id 를 실었고 그 임대가 그 계정 것이면 채널·스레드 칸과 `detail.credentialId`·`detail.credentialKind`
/// (그 턴이 쓴 자격 줄과 종류 `key`·`pool`·`local`)가 붙는다([`tag_turn_tokens`], KB1).
pub const KIND_TURN_TOKENS: &str = "turn.tokens";
/// 세워진 의무 한 건(U3) — `ref_id` 는 위임 id, `detail.door` 는 어느 문(`call`·`mention` — 옛 행에는 걷힌 위임 도구의 `delegate` 도 있다),
/// `detail.expect` 는 닫는 조건(`report`·`reply`), `detail.expectOmitted` 는 `agent.call` 이 `expect` 를 비워 기본값으로 섰는가. 의무 없는 부름(`expect: "none"`)은 의무가 없어 적지 않는다.
pub const KIND_OBLIGATION_CREATED: &str = "obligation.created";

/// 머지 판정 한 건의 원장 위임장 대조(G1, 그림자) — `detail.branch`(`ledger_mandate::branch` 의 갈래)·`detail.agree`,
/// 찾은 길 `detail.via` 와 사실 칸(`ledger_mandate::Seen`)·`detail.narrow`·`detail.wide`,
/// `value` 는 일치 1·불일치 0(대조 못 했으면 없음). `ledger_mandate::merge_shadow`.
pub const KIND_LEDGER_MANDATE: &str = "ledger.mandate";

/// 턴 끝 판정 한 건(I2c-a, 그림자) — `detail.verdict`(`work_shadow::Verdict`)·`detail.work`(작업을 찾은 길, 못 찾았으면 `none`)·
/// `detail.closeBy`, `value` 는 뿌리 작업을 닫았을 것이면 1·아니면 0. `ref_id` 는 임대 id. `turn_end_judge::turn_ended`.
pub const KIND_TURN_JUDGED: &str = "turn.judged";
/// 에이전트별 동시 턴 상한에 막혀 기다린 잡기 — `value` 는 그때 다른 스레드에 쥔 살아 있는 임대 수, `detail.cap` 은 상한.
/// (에이전트, 스레드)마다 1분에 한 번. `turn_cap::note_wait`.
pub const KIND_TURN_CAP_WAIT: &str = "turn.cap_wait";
/// 줄이 차서 버린 턴 끝 판정 — `value` 는 그 1분 동안 버린 수. `turn_end_judge::turn_ended`.
pub const KIND_TURN_JUDGE_DROPPED: &str = "turn.judge_dropped";
/// 줄이 차서 버린 글 → 작업 라우팅 — `value` 는 그 1분 동안 버린 수, `detail.queueMax` 는 줄 상한. `work_route::after_post`.
pub const KIND_WORK_ROUTE_DROPPED: &str = "work.route_dropped";
/// 잡은 작업(`work_claim`)과 그 턴의 작업(턴 끝 판정 규칙)이 다른 턴 한 건 — `ref_id` 는 임대 id, `detail.via` 는 턴의 작업을 찾은 길.
/// `work_run::turn_started_with`(상태 스위치가 켜져 있을 때만).
pub const KIND_WORK_CLAIM_MISMATCH: &str = "work.claim_mismatch";
/// 늦은 판정이 주운 임대 한 건(FX2b) — `detail.case`(`unjudged`·`expired`·`resync`)·`detail.mode`(`shadow`·`on`). `ref_id` 는 임대 id.
/// `turn_end_judge::late_sweep`.
pub const KIND_TURN_JUDGE_LATE: &str = "turn.judge_late";
/// 목적 루프 그림자(LP0) — 종류 이름은 `loop_shadow::KIND_LOOP_SHADOW`(`loop.shadow`)·`loop_shadow::KIND_ANSWERED_CLOSE`
/// (`loop.answered_close`)에 있다. 턴 끝마다 「루프였다면 다시 불렀을까」와 「보통 글만으로 닫혔는가」를 한 줄씩 남긴다.
/// 임대·사슬 판정 대조(EC, 그림자)에서 inbox 문장과 깨움 행 문장의 답이 갈린 한 건 — `detail.q` 는 문장 이름,
/// `detail.diff` 는 갈린 칸 이름(깨움 행 문장이 실패했으면 `detail.error`). `ref_id` 는 원인 글 id. `wake_cause::note`.
pub const KIND_WAKE_CAUSE_MISMATCH: &str = "wake.cause_mismatch";
/// 같은 대조에서 답이 같았던 묶음 — `value` 는 묶음 크기(`wake_cause::SAME_BATCH`). 불일치 0 을 볼 때의 분모다.
pub const KIND_WAKE_CAUSE_SAME: &str = "wake.cause_same";
/// 턴 하나가 돈 하네스(TC0b) — 턴 임대를 낼 때 한 줄. `ref_id`·`detail.turnLeaseId` 는 임대 id, `detail.harness` 는 러너가 임대
/// 요청에 실은 하네스 이름, `detail.reissue` 는 다시 낸 임대인가. `value` 는 없다. 토큰을 못 읽은 턴(줄이 없는 [`KIND_TURN_TOKENS`])·
/// 하네스가 돌기 전에 끝난 턴도 임대마다 하네스를 남긴다 — 옛 러너(칸 없음)는 줄을 남기지 않는다. [`turn_harness`].
pub const KIND_TURN_HARNESS: &str = "turn.harness";

/// 턴 임대의 자격 칸(`secret_turn_lease.credential_id`)이 **비게 되는 길**(X0, 자격 설계 최종판 §2 E1~E5) — 길마다 한 줄.
/// `ref_id` 는 임대 id(모르면 없음), `detail.cause` 는 [`LeaseGap`] 코드, `detail.sub` 는 그 안의 갈래(코드뿐). 값·이름은 싣지 않는다.
/// 답은 바꾸지 않는다 — 셈만 한다. E6(기동 답과 임대 값 불일치)은 [`KIND_STARTUP_PICK`] 과 임대를 이어 세어 낸다.
pub const KIND_LEASE_CREDENTIAL_GAP: &str = "lease.credential_gap";
/// 기동 답(`GET /agent/exec-combo/credential`)이 고른 줄(X0 · E6 재료). `ref_id` 는 줄 id(로컬·막힘은 없음),
/// `detail.pick` 는 `local`·`line`·막힘 코드. 같은 (에이전트, 기기, 스레드)의 가까운 임대 `credential_id` 와 견줘 불일치를 센다.
pub const KIND_STARTUP_PICK: &str = "startup.credential_pick";

/// 다른 기기라서 거절한 턴 임대 요청(V10a) — 앞 임대가 아직 안 끝났고 묻는 오퍼레이터가 앞 임대의 오퍼레이터와 다르다.
/// `value` 는 앞 임대의 마지막 박동 뒤 지난 초, `detail.stale` 은 그 박동이 다시 주기 문턱을 넘었는가(같은 기기였다면 다시 줬을 것),
/// `detail.claimMoved` 는 스레드 임대가 넘어왔는가, `detail.total` 은 이 부름의 임대 수. `ref_id` 는 원인 글 id.
/// 답은 바꾸지 않는다(`lease_used` 그대로). (에이전트, 원인 글)마다 1분에 한 번. `turn_lease::issue`.
pub const KIND_LEASE_OTHER_DEVICE: &str = "lease.other_device";
/// 턴 임대를 낼 때 그 에이전트의 살아 있는 임대 수(V10a, 방금 낸 것 포함) — `value` 는 임대 수, `detail.threads`·`detail.devices` 는
/// 그 임대들이 걸친 스레드·오퍼레이터 수. `ref_id` 는 임대 id. `turn_lease::issue`(커밋 뒤, 요청 밖).
pub const KIND_TURN_PARALLEL: &str = "turn.parallel";
/// 단계 문지기가 「이 기기엔 없음·바쁨」(기다림)을 내서 건너뛴 잡기 후보(V10a) — `ref_id` 는 작업 id, `detail.operatorId` 는 묻는 기기.
/// 후보는 판에 그대로 남는다. (기기, 작업)마다 1분에 한 번. `work_claim::claim_tiered`.
pub const KIND_WORK_TIER_SKIP: &str = "work.tier_skip";

/// 되풀이되는 사건을 간격에 한 번만 적게 하는 문지기 — `key` 가 `every` 안에 이미 지나갔으면 `false`.
/// 프로세스 안 기억이다(재기동하면 비고, 서버가 여럿이면 서버마다 따로 센다) — 수치의 상한을 누를 뿐 정확한 셈이 아니다.
pub fn due(key: String, every: std::time::Duration) -> bool {
    due_at(key, every, std::time::Instant::now())
}

/// [`due`] 의 시각을 받는 판(시험용).
pub fn due_at(key: String, every: std::time::Duration, now: std::time::Instant) -> bool {
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> =
        OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if seen.len() >= DUE_MAX_KEYS {
        seen.retain(|_, at| now.saturating_duration_since(*at) < every);
        if seen.len() >= DUE_MAX_KEYS {
            seen.clear();
        }
    }
    match seen.get(&key) {
        Some(at) if now.saturating_duration_since(*at) < every => false,
        _ => {
            seen.insert(key, now);
            true
        }
    }
}

/// [`due`] 가 기억하는 열쇠 수 상한 — 넘으면 지난 것을 걷고, 그래도 넘으면 비운다(그 간격에 한 줄 더 적힐 뿐이다).
const DUE_MAX_KEYS: usize = 4096;
/// 스레드 임대의 하트비트를 줄을 잡은 오퍼레이터가 아닌 쪽이 했다(security n1) — 같은 holder 글자를 다른 오퍼레이터가 댔다. 답은 그대로
/// 200 이고 줄의 주인도 안 바뀐다([`super::turn_cap`]). holder 는 러너가 기동할 때 짓는 무작위 글자라 0 이어야 정상이다.
/// `detail.rowOperatorId`·`detail.operatorId` 는 줄의 주인과 묻는 쪽, `ref_id` 는 없다. holder 는 싣지 않는다.
/// (에이전트, 스레드, 묻는 쪽)마다 1분에 한 번.
pub const KIND_CLAIM_OTHER_OPERATOR: &str = "claim.other_operator";
/// 턴 임대의 기기 넘김(V10d, `HARKROOM_LEASE_HANDOVER`) 한 걸음 — `detail.outcome`: `held`(앞 기기의 박동이 살아 있어 기다리라고 답함,
/// `ref_id` 는 원인 글) · `handed`(다른 기기에게 넘겨 줌, `ref_id` 는 원인 글, `value` 는 앞 기기의 마지막 박동 뒤 지난 초) ·
/// `told`(밀려난 기기가 늘리기를 물어 「넘어갔다」고 답함, `ref_id` 는 옛 임대). `held`·`told` 는 같은 열쇠마다 1분에 한 번.
pub const KIND_LEASE_HANDOVER: &str = "lease.handover";

/// 시킨 사람(principal) 잇기 그림자 — 임대 하나에 한 줄. `detail.branch`(`same`·`ask`·`wake`·`loop`·`followup`·`call`) ·
/// `detail.differs`(새 값이 지금 값과 다른가), `value` 는 다르면 1·같으면 0, `ref_id` 는 임대. 견주는 지금 값은
/// 스위치와 무관하게 골든 문장의 값이다 — 새 값을 쓰기 시작한 뒤에도 같은 뜻으로 센다. 켜진 스위치가 임대의 값을 정했으면
/// `detail.step`(`갈래_바뀜`, 바뀜은 `principal_shadow::change`)이 붙고, 그 스위치가 시험 값이면 시험 표지도 붙는다.
pub const KIND_PRINCIPAL_SHADOW: &str = "principal.shadow";

/// 시킨 사람 잇기 그림자 한 줄(순수).
pub fn principal_shadow_event(
    agent_id: &str,
    place: (&str, &str),
    lease_id: &str,
    branch: &'static str,
    differs: bool,
    ruled: Option<(&'static str, bool)>,
) -> Event {
    let mut detail = json!({ "branch": branch, "differs": differs });
    if let Some((change, trial)) = ruled {
        detail["step"] = json!(format!("{branch}_{change}"));
        if trial {
            detail[super::switch_trial::TRIAL_MARK] = json!(true);
        }
    }
    Event {
        kind: KIND_PRINCIPAL_SHADOW,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(place.0.to_owned()),
        thread_root_id: Some(place.1.to_owned()),
        ref_id: Some(lease_id.to_owned()),
        value: Some(i64::from(differs)),
        detail: Some(detail),
    }
}

/// 줄의 주인이 아닌 오퍼레이터의 하트비트 한 줄(순수).
pub fn claim_other_operator_event(
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    row_operator_id: &str,
    operator_id: &str,
) -> Event {
    Event {
        kind: KIND_CLAIM_OTHER_OPERATOR,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: None,
        value: Some(1),
        detail: Some(json!({ "rowOperatorId": row_operator_id, "operatorId": operator_id })),
    }
}

/// 기기 넘김 한 줄(순수). `place` 는 (채널, 스레드) — 모르면 없음. `trial` 이면 시험 표지를 붙인다.
pub fn lease_handover_event(
    agent_id: &str,
    place: Option<(&str, &str)>,
    ref_id: &str,
    outcome: &'static str,
    value: Option<i64>,
    trial: bool,
) -> Event {
    let mut detail = json!({ "outcome": outcome });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    Event {
        kind: KIND_LEASE_HANDOVER,
        account_id: Some(agent_id.to_owned()),
        channel_id: place.map(|p| p.0.to_owned()),
        thread_root_id: place.map(|p| p.1.to_owned()),
        ref_id: Some(ref_id.to_owned()),
        value,
        detail: Some(detail),
    }
}

/// V10a 세 줄의 되풀이 간격.
pub const V10_NOTE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// 다른 기기라 거절한 임대 요청 한 줄(순수).
#[allow(clippy::too_many_arguments)]
pub fn lease_other_device_event(
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    cause_message_id: &str,
    since_last_beat_sec: i64,
    stale: bool,
    claim_moved: bool,
    total: i64,
) -> Event {
    Event {
        kind: KIND_LEASE_OTHER_DEVICE,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(cause_message_id.to_owned()),
        value: Some(since_last_beat_sec.max(0)),
        detail: Some(json!({ "stale": stale, "claimMoved": claim_moved, "total": total })),
    }
}

/// 건너뛴 잡기 후보 한 줄(순수).
pub fn work_tier_skip_event(
    operator_id: &str,
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    work_id: &str,
) -> Event {
    Event {
        kind: KIND_WORK_TIER_SKIP,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(work_id.to_owned()),
        value: Some(1),
        detail: Some(json!({ "operatorId": operator_id })),
    }
}

/// 그 에이전트의 살아 있는 임대 — (임대 수, 스레드 수, 오퍼레이터 수). 읽는 칸은 발급 문장이 이미 읽는 칸뿐이다.
pub const LIVE_LEASES_SQL: &str = "select count(*)::int8, count(distinct thread_root_id)::int8, count(distinct operator_id)::int8        from secret_turn_lease where agent_id = $1::uuid and ended_at is null and expires_at > now()";

/// best-effort — 방금 낸 임대(`lease_id`)를 기준으로 [`KIND_TURN_PARALLEL`] 한 줄. 요청 밖에서 읽고 적는다. 실패는 삼킨다.
pub fn turn_parallel(agent_id: &str, channel_id: &str, thread_root_id: &str, lease_id: &str) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let pool = pool.clone();
    let (agent, channel, thread, lease) = (
        agent_id.to_owned(),
        channel_id.to_owned(),
        thread_root_id.to_owned(),
        lease_id.to_owned(),
    );
    rt.spawn(async move {
        let row: Result<(i64, i64, i64), _> = sqlx::query_as(LIVE_LEASES_SQL)
            .bind(&agent)
            .fetch_one(&pool)
            .await;
        let Ok((live, threads, devices)) = row else {
            return;
        };
        record_with(
            &pool,
            turn_parallel_event(&agent, &channel, &thread, &lease, live, threads, devices),
        )
        .await;
    });
}

/// [`turn_parallel`] 의 한 줄(순수).
pub fn turn_parallel_event(
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    lease_id: &str,
    live: i64,
    threads: i64,
    devices: i64,
) -> Event {
    Event {
        kind: KIND_TURN_PARALLEL,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(lease_id.to_owned()),
        value: Some(live),
        detail: Some(json!({ "threads": threads, "devices": devices })),
    }
}

/// 자격 칸이 비는 길(X0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseGap {
    /// E1 — 한 번도 설정하지 않은 에이전트(로컬 id 없음).
    Unset,
    /// E2 — 넘김 스위치가 `on` 이 아닐 때 발급된 임대(발급 note 가 돌지 않음).
    SwitchOff,
    /// E3 — 키 줄이 턴 답에서 값 사슬을 지나지 못함(key_cap·거절·경합).
    KeyNotRevealed,
    /// E4 — 고르기가 거절(막힘).
    Refused,
    /// E5 — 비동기 note 가 못 돌았거나 실패·칸 권한 없음.
    NoteFailed,
}

impl LeaseGap {
    pub fn code(self) -> &'static str {
        match self {
            LeaseGap::Unset => "e1_unset",
            LeaseGap::SwitchOff => "e2_switch_off",
            LeaseGap::KeyNotRevealed => "e3_key_not_revealed",
            LeaseGap::Refused => "e4_refused",
            LeaseGap::NoteFailed => "e5_note_failed",
        }
    }
}

/// 자격 칸이 비는 길 한 줄(순수).
pub fn lease_gap_event(
    agent_id: &str,
    lease_id: Option<&str>,
    cause: LeaseGap,
    sub: &'static str,
) -> Event {
    Event {
        kind: KIND_LEASE_CREDENTIAL_GAP,
        account_id: Some(agent_id.to_owned()),
        ref_id: lease_id.map(str::to_owned),
        value: Some(1),
        detail: Some(json!({ "cause": cause.code(), "sub": sub })),
        ..Event::default()
    }
}

/// best-effort — [`lease_gap_event`] 를 적는다.
pub fn lease_gap(agent_id: &str, lease_id: Option<&str>, cause: LeaseGap, sub: &'static str) {
    record(lease_gap_event(agent_id, lease_id, cause, sub));
}

/// 기동 답 한 줄(순수). `credential_id` 는 고른 줄(로컬 id 없음·막힘이면 None), `pick` 은 `local`·`line`·막힘 코드.
pub fn startup_pick_event(
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    credential_id: Option<&str>,
    pick: &str,
    reason: Option<&str>,
) -> Event {
    let mut detail = json!({ "pick": pick, "operatorId": operator_id });
    if let Some(r) = reason {
        detail["reason"] = json!(r);
    }
    Event {
        kind: KIND_STARTUP_PICK,
        account_id: Some(agent_id.to_owned()),
        thread_root_id: thread_root_id.map(str::to_owned),
        ref_id: credential_id.map(str::to_owned),
        value: None,
        detail: Some(detail),
        ..Event::default()
    }
}

/// 기록이 쓰는 권한 — homelab GRANT 와 같아야 한다. 없으면 `main.rs` 가 기록을 켜지 않는다(나머지는 그대로 돈다).
pub const MEASURE_PRIVILEGES: &[(&str, &str)] =
    &[("measure_event", "SELECT"), ("measure_event", "INSERT")];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기록을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 켜졌을 때의 풀 — 읽기 길([`summary_route`])이 같은 역할로 읽는다. 안 켜졌으면 `None`.
pub fn pool() -> Option<&'static PgPool> {
    POOL.get()
}

/// 사건 한 줄. id 칸은 uuid 글자(아니면 그 줄은 버려진다 — 기록 실패로 삼킨다).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub kind: &'static str,
    pub account_id: Option<String>,
    pub channel_id: Option<String>,
    pub thread_root_id: Option<String>,
    pub ref_id: Option<String>,
    pub value: Option<i64>,
    pub detail: Option<Value>,
}

pub const INSERT_SQL: &str = "insert into measure_event (kind, account_id, channel_id, thread_root_id, ref_id, value, detail) \
     values ($1, $2::uuid, $3::uuid, $4::uuid, $5, $6, $7::jsonb)";

/// 한 줄을 넣는다. 실패는 종류만 로그에 남기고 삼킨다. 넣는 연결은 [`crate::lossy`] 가 켜져 있으면 그 풀이고, 꺼져 있을 때만 `pool` 이다.
pub async fn record_with(pool: &PgPool, e: Event) {
    let r = sqlx::query(INSERT_SQL)
        .bind(e.kind)
        .bind(e.account_id)
        .bind(e.channel_id)
        .bind(e.thread_root_id)
        .bind(e.ref_id)
        .bind(e.value)
        .bind(e.detail.unwrap_or_else(|| json!({})).to_string())
        .execute(crate::lossy::pool_or(pool))
        .await;
    if let Err(err) = r {
        eprintln!(
            "front: measure record failed ({}): {}",
            e.kind,
            crate::db_trace::kind(&err)
        );
    }
}

/// best-effort 기록 — 기다리지 않는다. 켜지지 않았거나 런타임 밖이면 아무것도 안 한다.
pub fn record(e: Event) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let pool = pool.clone();
    rt.spawn(async move { record_with(&pool, e).await });
}

/// 머지 거절 코드 → 끊긴 갈래. 모르는 코드는 `other`(코드 자체는 `detail.code` 에 남는다).
pub fn denial_branch(code: &str) -> &'static str {
    match code {
        "lease_invalid" => "lease",
        "bad_repo" => "repo",
        "not_granted" => "grant",
        "cause_not_human" => "cause_chain",
        "no_mandate_line" => "mandate_line",
        _ => "other",
    }
}

/// 머지 거절 한 건.
pub fn merge_denied(agent: &str, code: &str, channel: Option<&str>, root: Option<&str>) {
    record(Event {
        kind: KIND_MERGE_DENIED,
        account_id: Some(agent.to_string()),
        channel_id: channel.map(str::to_string),
        thread_root_id: root.map(str::to_string),
        detail: Some(json!({ "code": code, "branch": denial_branch(code) })),
        ..Event::default()
    });
}

/// 닫힌 위임 의무들 — 위임 id 하나에 한 줄(`ref_id`). `reason` 은 `closed_reason`(없으면 `None`).
pub fn delegation_outcomes(ids: &[String], outcome: &str, reason: Option<&str>) {
    for id in ids {
        record(Event {
            kind: KIND_DELEGATION_OUTCOME,
            ref_id: Some(id.clone()),
            detail: Some(json!({ "outcome": outcome, "reason": reason })),
            ..Event::default()
        });
    }
}

/// 세워진 의무 한 건 — 어느 문·어느 `expect` 로 섰나([`KIND_OBLIGATION_CREATED`]). `expect_omitted` 는 `agent.call` 이 `expect` 를
/// 비워 기본값으로 선 의무다(다른 문은 늘 `false`).
pub fn obligation_created(
    delegation_id: &str,
    lead: &str,
    channel: &str,
    root: &str,
    door: &'static str,
    expect: &'static str,
    expect_omitted: bool,
) {
    record(Event {
        kind: KIND_OBLIGATION_CREATED,
        account_id: Some(lead.to_string()),
        channel_id: Some(channel.to_string()),
        thread_root_id: Some(root.to_string()),
        ref_id: Some(delegation_id.to_string()),
        detail: Some(json!({ "door": door, "expect": expect, "expectOmitted": expect_omitted })),
        ..Event::default()
    });
}

/// 닫힌 호출 누락들 — 대상 하나에 한 줄(`ref_id`). `missed` 는 `mention_calls::Resolved::missed`(대상, 이유).
pub fn calls_missed<'a>(
    author: &str,
    channel: &str,
    missed: impl IntoIterator<Item = &'a (String, &'static str)>,
) {
    for (reference, reason) in missed {
        record(Event {
            kind: KIND_CALL_MISSED,
            account_id: Some(author.to_string()),
            channel_id: Some(channel.to_string()),
            ref_id: Some(reference.clone()),
            detail: Some(json!({ "reason": reason })),
            ..Event::default()
        });
    }
}

/// 걷은 글자 멘션 — 갈래(`account`·`team`)마다 한 줄, 수만. 걷은 것이 없으면 아무것도 적지 않는다.
pub fn text_wake_stripped(
    author: &str,
    channel: &str,
    s: crate::core::text_mention_wake::Stripped,
) {
    for (branch, n) in [("account", s.accounts), ("team", s.teams)] {
        if n == 0 {
            continue;
        }
        record(Event {
            kind: KIND_TEXT_WAKE_OFF,
            account_id: Some(author.to_string()),
            channel_id: Some(channel.to_string()),
            value: Some(n as i64),
            detail: Some(json!({ "branch": branch })),
            ..Event::default()
        });
    }
}

/// 토큰 수 한 칸의 상한 — 넘는 값은 그 칸만 버린다(턴 하나가 이만큼 쓸 수 없다).
pub const TOKEN_COUNT_MAX: i64 = 2_000_000_000;
/// 턴 길이 상한(ms) — 7일.
pub const TURN_DURATION_MAX_MS: i64 = 7 * 86_400_000;
/// 모델 id·하네스 이름 길이 상한(글자).
pub const MODEL_ID_MAX_CHARS: usize = 80;
pub const HARNESS_NAME_MAX_CHARS: usize = 32;

fn bounded(v: Option<&Value>, max: i64) -> Option<i64> {
    v.and_then(Value::as_i64).filter(|n| (0..=max).contains(n))
}

/// 러너가 보낸 하네스 이름 — 소문자·숫자·`-` 만, 1..=[`HARNESS_NAME_MAX_CHARS`] 바이트. 아니면 `None`(그 칸만 버린다).
pub fn harness_name(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|h| {
        !h.is_empty()
            && h.len() <= HARNESS_NAME_MAX_CHARS
            && h.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

/// 턴 임대 하나의 하네스 줄([`KIND_TURN_HARNESS`]). 하네스 이름이 없거나 틀리면 줄을 만들지 않는다(`None`) — 발급은 막지 않는다.
pub fn turn_harness_event(
    agent: &str,
    lease_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    harness: Option<&Value>,
    reissue: bool,
) -> Option<Event> {
    let h = harness_name(harness)?;
    Some(Event {
        kind: KIND_TURN_HARNESS,
        account_id: Some(agent.to_string()),
        channel_id: Some(channel_id.to_string()),
        thread_root_id: Some(thread_root_id.to_string()),
        ref_id: Some(lease_id.to_string()),
        value: None,
        detail: Some(json!({ "harness": h, "turnLeaseId": lease_id, "reissue": reissue })),
    })
}

/// [`turn_harness_event`] 을 요청 밖에서 적는다 — 기다리지 않는다(best-effort).
pub fn turn_harness(
    agent: &str,
    lease_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    harness: Option<&Value>,
    reissue: bool,
) {
    if let Some(e) = turn_harness_event(
        agent,
        lease_id,
        channel_id,
        thread_root_id,
        harness,
        reissue,
    ) {
        record(e);
    }
}

const TOKEN_KEYS: [&str; 4] = ["input", "output", "cacheRead", "cacheWrite"];

fn model_name(o: &serde_json::Map<String, Value>) -> Option<String> {
    let m = o.get("model").and_then(Value::as_str)?;
    super::provider_usage::clean_text(m, MODEL_ID_MAX_CHARS)
}

/// 러너가 턴 끝 보고(`POST /agent/activity`)의 선택 칸 `tokens` 로 보낸 값 → [`KIND_TURN_TOKENS`] 한 줄.
/// 거절하지 않는다: 음수·상한 넘는 수·수가 아닌 칸은 그 칸만 버리고, 모르는 칸은 무시한다. 토큰 수가 하나도
/// 남지 않으면 줄을 만들지 않는다(`None`). `value` 는 남은 토큰 수의 합. 글·경로는 싣지 않는다 — 수와 이름만.
pub fn turn_tokens_event(account: &str, tokens: &Value) -> Option<Event> {
    let t = tokens.as_object()?;
    let mut detail = serde_json::Map::new();
    let mut total: i64 = 0;
    let mut any = false;
    for key in TOKEN_KEYS {
        if let Some(n) = bounded(t.get(key), TOKEN_COUNT_MAX) {
            total = total.saturating_add(n);
            any = true;
            detail.insert(key.to_string(), json!(n));
        }
    }
    if !any {
        return None;
    }
    if let Some(n) = bounded(t.get("messages"), TOKEN_COUNT_MAX) {
        detail.insert("messages".into(), json!(n));
    }
    if let Some(n) = bounded(t.get("durationMs"), TURN_DURATION_MAX_MS) {
        detail.insert("durationMs".into(), json!(n));
    }
    // 하네스 이름은 소문자·숫자·`-` 만(아니면 버린다). 모델 id 는 하네스가 준 글자 그대로 — 제어 문자·방향을 바꾸는 문자·보이지 않는 문자를 빼고 길이를 자른다.
    if let Some(h) = harness_name(t.get("harness")) {
        detail.insert("harness".into(), json!(h));
    }
    if let Some(m) = model_name(t) {
        detail.insert("model".into(), json!(m));
    }
    // 모델마다 한 줄 — 이름과 네 칸만 골라 싣는다. 칸이 없으면(옛 러너) 싣지 않는다: 빈 배열은 「토큰을 쓰지 않았다」다.
    if let Some(list) = t.get("models").and_then(Value::as_array) {
        let rows: Vec<Value> = list
            .iter()
            .take(super::key_usage::MAX_MODELS)
            .filter_map(Value::as_object)
            .map(|o| {
                let mut row = serde_json::Map::new();
                for key in TOKEN_KEYS {
                    if let Some(n) = bounded(o.get(key), TOKEN_COUNT_MAX) {
                        row.insert(key.into(), json!(n));
                    }
                }
                if let Some(m) = model_name(o) {
                    row.insert("model".into(), json!(m));
                }
                Value::Object(row)
            })
            .collect();
        detail.insert("models".into(), json!(rows));
    }
    // F1c-5 — 이 턴의 임대 id(`secret_turn_lease.id`). uuid 꼴만 소문자로 싣고 아니면 버린다. 측정 꼬리표일 뿐이다 —
    // 러너가 고른 값이므로 임대와 잇는 쪽이 `lease.agent_id = account_id` 를 같이 본다.
    if let Some(l) = t
        .get("turnLeaseId")
        .and_then(Value::as_str)
        .filter(|l| super::channels::is_uuid(l))
    {
        detail.insert("turnLeaseId".into(), json!(l.to_ascii_lowercase()));
    }
    // 시도 id — 같은 보고가 두 번 오면 키 사용량이 한 번만 센다([`super::key_usage`]). 러너가 고른 값이라 그 에이전트 안에서만 뜻이 있다.
    if let Some(a) = t
        .get("attemptId")
        .and_then(Value::as_str)
        .filter(|a| super::channels::is_uuid(a))
    {
        detail.insert("attemptId".into(), json!(a.to_ascii_lowercase()));
    }
    Some(Event {
        kind: KIND_TURN_TOKENS,
        account_id: Some(account.to_string()),
        value: Some(total),
        detail: Some(Value::Object(detail)),
        ..Event::default()
    })
}

/// 임대 하나의 꼬리표(KB1) — `$1` 임대 id, `$2` 그 임대의 에이전트. 돌려주는 칸: 채널, 스레드, 그 턴이 쓴 자격 줄 id(없으면 null), 그 줄의 종류.
/// 임대가 **그 계정 것일 때만** 줄이 나온다 — 임대 id 는 러너가 고른 값이라 남의 임대를 적어 보내도 아무것도 붙지 않는다.
/// 끝난 임대도 읽는다(턴 끝 보고는 임대가 끝난 뒤에 온다). 읽기뿐이다.
pub const LEASE_TAG_SQL: &str = "select l.channel_id::text, l.thread_root_id::text, l.credential_id::text, c.kind        from secret_turn_lease l left join exec_credential c on c.id = l.credential_id       where l.id = $1::uuid and l.agent_id = $2::uuid";

/// 토큰 줄에 그 턴의 임대에서 읽은 채널·스레드·자격을 붙인다(KB1). 임대 id 가 없거나(옛 러너), 임대가 그 계정 것이 아니거나,
/// 읽지 못하면(권한·연결) 줄을 **그대로** 돌려준다 — 측정만 하므로 붙이지 못한 줄도 버리지 않는다.
pub async fn tag_turn_tokens(pool: &PgPool, mut e: Event) -> Event {
    let (Some(lease), Some(account)) = (
        e.detail
            .as_ref()
            .and_then(|d| d.get("turnLeaseId"))
            .and_then(Value::as_str)
            .map(str::to_string),
        e.account_id.clone(),
    ) else {
        return e;
    };
    type Row = (String, String, Option<String>, Option<String>);
    let row: Option<Row> = match sqlx::query_as(LEASE_TAG_SQL)
        .bind(&lease)
        .bind(&account)
        .fetch_optional(pool)
        .await
    {
        Ok(r) => r,
        Err(err) => {
            eprintln!(
                "front: measure lease tag skipped ({})",
                crate::db_trace::kind(&err)
            );
            None
        }
    };
    let Some((channel, thread, credential, kind)) = row else {
        return e;
    };
    e.channel_id = Some(channel);
    e.thread_root_id = Some(thread);
    if let (Some(Value::Object(d)), Some(c)) = (e.detail.as_mut(), credential) {
        d.insert("credentialId".into(), json!(c));
        if let Some(k) = kind {
            d.insert("credentialKind".into(), json!(k));
        }
    }
    e
}

/// 턴 끝 보고 본문에 `tokens` 가 있으면 한 줄 적는다. 없거나(옛 러너) 쓸 수 없으면 아무것도 안 한다.
/// 요청 밖에서 임대 꼬리표([`tag_turn_tokens`])를 붙인 뒤 적는다 — 기다리지 않는다.
pub fn turn_tokens(account: &str, body: Option<&Value>) {
    let Some(e) = body
        .and_then(|b| b.get("tokens"))
        .and_then(|t| turn_tokens_event(account, t))
    else {
        return;
    };
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        let e = tag_turn_tokens(pool, e).await;
        record_with(pool, e.clone()).await;
        // V9a — 이 토큰 줄을 그 임대의 비용 장부에 적는다(켜져 있을 때만, 실패는 삼킨다).
        super::work_cost::tokens(&e).await;
    });
}

macro_rules! summary_sql {
    ($cond:literal) => {
        concat!(
            "select kind, coalesce(detail->>'branch', detail->>'reason', detail->>'outcome', '') as branch, \
            count(*)::int8 as n, coalesce(sum(value), 0)::int8 as total, \
            coalesce(avg(value), 0)::float8 as mean, \
            coalesce(percentile_cont(0.5) within group (order by value), 0)::float8 as p50, \
            coalesce(percentile_cont(0.95) within group (order by value), 0)::float8 as p95, \
            coalesce(max(value), 0)::int8 as max \
       from measure_event where ",
            $cond,
            " group by 1, 2 order by 1, 2"
        )
    };
}

/// 기간(`$1` 초) 안의 `kind`·갈래별 집계. 갈래는 `detail` 의 `branch` → `reason` → `outcome` 순으로 처음 있는 값.
pub const SUMMARY_SQL: &str =
    summary_sql!("created_at >= now() - make_interval(secs => $1::float8)");

/// 같은 집계를 `[$1, $2)`(epoch ms) 구간으로.
pub const SUMMARY_BETWEEN_SQL: &str = summary_sql!(
    "created_at >= to_timestamp($1::float8 / 1000.0) and created_at < to_timestamp($2::float8 / 1000.0)"
);

type SummaryRow = (String, String, i64, i64, f64, f64, f64, i64);

fn summary_json(rows: Vec<SummaryRow>) -> Vec<Value> {
    rows.into_iter()
        .map(|(kind, branch, n, total, mean, p50, p95, max)| {
            json!({ "kind": kind, "branch": branch, "count": n, "sum": total, "mean": mean, "p50": p50, "p95": p95, "max": max })
        })
        .collect()
}

/// [`SUMMARY_SQL`] 을 돌려 JSON 줄로.
pub async fn summary(pool: &PgPool, window_sec: i64) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<SummaryRow> = sqlx::query_as(SUMMARY_SQL)
        .bind(window_sec as f64)
        .fetch_all(pool)
        .await?;
    Ok(summary_json(rows))
}

/// [`SUMMARY_BETWEEN_SQL`] — `[since_ms, until_ms)` 구간의 줄.
pub async fn summary_between(
    pool: &PgPool,
    since_ms: i64,
    until_ms: i64,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<SummaryRow> = sqlx::query_as(SUMMARY_BETWEEN_SQL)
        .bind(since_ms as f64)
        .bind(until_ms as f64)
        .fetch_all(pool)
        .await?;
    Ok(summary_json(rows))
}

/// 줄들을 `kind` 별 건수로 접는다(줄 순서 = `kind` 순서).
pub fn kind_counts(rows: &[Value]) -> Vec<Value> {
    let mut out: Vec<(String, i64)> = vec![];
    for r in rows {
        let (k, n) = (
            r["kind"].as_str().unwrap_or_default(),
            r["count"].as_i64().unwrap_or(0),
        );
        match out.last_mut() {
            Some((last, total)) if last == k => *total += n,
            _ => out.push((k.to_string(), n)),
        }
    }
    out.into_iter()
        .map(|(kind, count)| json!({ "kind": kind, "count": count }))
        .collect()
}

/// 읽기 창의 기본(7일)·상한(31일), ms.
pub const DEFAULT_WINDOW_MS: i64 = 7 * 86_400_000;
pub const MAX_WINDOW_MS: i64 = 31 * 86_400_000;

/// `since`·`until`(epoch ms, 숫자만) → `[since, until)`. 없으면 `until = now`, `since = until - 7일`. 창이 31일을 넘으면 `since` 를 당긴다.
/// 모르는 키는 버린다. 꼴이 틀리거나 `since >= until` 이면 `Err`.
pub fn parse_window(raw: Option<&str>, now_ms: i64) -> Result<(i64, i64), &'static str> {
    let (mut since, mut until): (Option<i64>, Option<i64>) = (None, None);
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        let slot = match k.as_str() {
            "since" => &mut since,
            "until" => &mut until,
            _ => continue,
        };
        if slot.is_some() {
            return Err("duplicate query key");
        }
        if v.is_empty() || v.len() > 15 || !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err("since/until must be epoch milliseconds");
        }
        *slot = v.parse().ok();
    }
    let until = until.unwrap_or(now_ms);
    let since = since.unwrap_or(until - DEFAULT_WINDOW_MS);
    if since >= until {
        return Err("since must be before until");
    }
    Ok((since.max(until - MAX_WINDOW_MS), until))
}

/// `GET /measure/summary` — 관리자만(`RequireAdmin`). 기록이 안 켜졌으면(권한 없음) 옮기지 않은 줄처럼 404 `not_found`.
pub async fn summary_route(
    _admin: crate::auth::RequireAdmin,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> axum::response::Response {
    use axum::http::StatusCode;
    let Some(pool) = pool() else {
        return crate::directory::json_err(StatusCode::NOT_FOUND, "not_found", "not found");
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let (since, until) = match parse_window(raw.as_deref(), now_ms) {
        Ok(w) => w,
        Err(m) => return crate::directory::json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    match summary_between(pool, since, until).await {
        Ok(rows) => crate::directory::json_ok(
            json!({ "since": since, "until": until, "kinds": kind_counts(&rows), "rows": rows })
                .to_string(),
        ),
        Err(e) => crate::directory::internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_tokens_keeps_valid_fields_and_drops_the_rest() {
        let e = turn_tokens_event(
            "a1",
            &json!({
                "harness": "claude-code", "model": "model-x", "input": 10, "output": 5,
                "cacheRead": 100, "cacheWrite": 7, "messages": 3, "durationMs": 1200,
                "prompt": "hello", "path": "/x"
            }),
        )
        .unwrap();
        assert_eq!(e.kind, KIND_TURN_TOKENS);
        assert_eq!(e.account_id.as_deref(), Some("a1"));
        assert_eq!(e.value, Some(122));
        assert_eq!(
            e.detail.unwrap(),
            json!({
                "harness": "claude-code", "model": "model-x", "input": 10, "output": 5,
                "cacheRead": 100, "cacheWrite": 7, "messages": 3, "durationMs": 1200
            })
        );
    }

    #[test]
    fn turn_tokens_keeps_model_rows_and_the_attempt_id() {
        let id = "0E5B1C2A-7F3D-4B8E-9A10-1234567890AB";
        let e = turn_tokens_event(
            "a1",
            &json!({ "input": 3, "attemptId": id, "models": [
                { "model": format!("m\n\u{202E}{}", "x".repeat(200)), "input": 1, "output": -2, "credentialId": "x" },
                { "input": 2 }, 7,
            ]}),
        )
        .unwrap();
        let d = e.detail.unwrap();
        assert_eq!(d["attemptId"], id.to_ascii_lowercase());
        let name = format!("m{}", "x".repeat(MODEL_ID_MAX_CHARS - 1));
        assert_eq!(
            d["models"],
            json!([{ "model": name, "input": 1 }, { "input": 2 }])
        );
        let d = turn_tokens_event("a1", &json!({ "input": 1, "attemptId": "../x" }))
            .unwrap()
            .detail
            .unwrap();
        assert!(d.get("attemptId").is_none() && d.get("models").is_none());
        let many: Vec<_> = (0..99).map(|_| json!({ "input": 1 })).collect();
        let d = turn_tokens_event("a1", &json!({ "input": 1, "models": many })).unwrap();
        let n = d.detail.unwrap()["models"].as_array().unwrap().len();
        assert_eq!(n, super::super::key_usage::MAX_MODELS);
    }

    #[test]
    fn turn_harness_keeps_valid_name_only() {
        let e =
            turn_harness_event("a1", "l1", "c1", "r1", Some(&json!("claude-code")), false).unwrap();
        assert_eq!(e.kind, KIND_TURN_HARNESS);
        assert_eq!(e.ref_id.as_deref(), Some("l1"));
        assert_eq!(e.account_id.as_deref(), Some("a1"));
        assert_eq!(e.channel_id.as_deref(), Some("c1"));
        assert_eq!(e.thread_root_id.as_deref(), Some("r1"));
        assert_eq!(e.value, None);
        assert_eq!(
            e.detail,
            Some(json!({ "harness": "claude-code", "turnLeaseId": "l1", "reissue": false }))
        );
        let reissued =
            turn_harness_event("a1", "l2", "c1", "r1", Some(&json!("codex")), true).unwrap();
        assert_eq!(reissued.detail.unwrap()["reissue"], json!(true));
        // 옛 러너(칸 없음)·틀린 이름은 줄이 없다.
        for bad in [
            None,
            Some(json!("")),
            Some(json!("Claude")),
            Some(json!("a b")),
            Some(json!("x".repeat(HARNESS_NAME_MAX_CHARS + 1))),
            Some(json!(7)),
        ] {
            assert!(
                turn_harness_event("a1", "l1", "c1", "r1", bad.as_ref(), false).is_none(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn turn_tokens_drops_bad_numbers_without_rejecting() {
        // 음수·상한 넘는 수·문자열·소수는 그 칸만 버린다. 캐시 칸이 없어도 된다.
        let e = turn_tokens_event(
            "a1",
            &json!({
                "input": -1, "output": 9, "cacheRead": TOKEN_COUNT_MAX + 1, "cacheWrite": "7",
                "durationMs": TURN_DURATION_MAX_MS + 1, "messages": 1.5,
                "harness": "Bad Name", "model": format!("m\n{}", "x".repeat(200))
            }),
        )
        .unwrap();
        assert_eq!(e.value, Some(9));
        let d = e.detail.unwrap();
        assert_eq!(d["output"], 9);
        for k in [
            "input",
            "cacheRead",
            "cacheWrite",
            "durationMs",
            "messages",
            "harness",
        ] {
            assert!(d.get(k).is_none(), "{k}");
        }
        let m = d["model"].as_str().unwrap();
        assert_eq!(m.chars().count(), MODEL_ID_MAX_CHARS);
        assert!(m.starts_with("mx"));
    }

    #[test]
    fn turn_tokens_keeps_uuid_lease_id_only() {
        let id = "0E5B1C2A-7F3D-4B8E-9A10-1234567890AB";
        let e = turn_tokens_event("a1", &json!({ "input": 1, "turnLeaseId": id })).unwrap();
        assert_eq!(e.detail.unwrap()["turnLeaseId"], id.to_ascii_lowercase());
        for bad in [
            json!("../x"),
            json!("not-a-uuid"),
            json!(7),
            json!(""),
            json!(format!("{id}0")),
        ] {
            let e = turn_tokens_event("a1", &json!({ "input": 1, "turnLeaseId": bad })).unwrap();
            assert!(e.detail.unwrap().get("turnLeaseId").is_none(), "{bad}");
        }
    }

    #[test]
    fn lease_tag_sql_is_scoped_to_the_account_and_reads_only() {
        let q = LEASE_TAG_SQL;
        assert!(q.contains("l.id = $1::uuid and l.agent_id = $2::uuid"));
        for w in ["insert ", "update ", "delete "] {
            assert!(!q.contains(w), "{w}");
        }
        // 러너가 보낸 본문의 자격 칸은 읽지 않는다 — 꼬리표는 서버가 임대에서만 붙인다.
        let e = turn_tokens_event(
            "a1",
            &json!({ "input": 1, "credentialId": "x", "credentialKind": "key", "threadRootId": "y" }),
        )
        .unwrap();
        let d = e.detail.unwrap();
        assert!(d.get("credentialId").is_none() && d.get("credentialKind").is_none());
        assert!(e.thread_root_id.is_none() && e.channel_id.is_none());
    }

    #[test]
    fn turn_tokens_without_counts_is_no_event() {
        assert!(turn_tokens_event("a1", &json!({ "model": "m", "durationMs": 5 })).is_none());
        assert!(turn_tokens_event("a1", &json!({ "input": "many" })).is_none());
        assert!(turn_tokens_event("a1", &json!([1, 2])).is_none());
        assert!(turn_tokens_event("a1", &json!(null)).is_none());
        // 0 은 「모름」이 아니라 잰 값이다.
        assert_eq!(
            turn_tokens_event("a1", &json!({ "input": 0 }))
                .unwrap()
                .value,
            Some(0)
        );
        // 본문이 없거나 `tokens` 칸이 없으면(옛 러너) 아무 일도 없다 — 기록이 꺼져 있어도 던지지 않는다.
        turn_tokens("a1", None);
        turn_tokens("a1", Some(&json!({})));
    }

    #[test]
    fn denial_codes_map_to_branches() {
        assert_eq!(denial_branch("lease_invalid"), "lease");
        assert_eq!(denial_branch("bad_repo"), "repo");
        assert_eq!(denial_branch("not_granted"), "grant");
        assert_eq!(denial_branch("cause_not_human"), "cause_chain");
        assert_eq!(denial_branch("no_mandate_line"), "mandate_line");
        assert_eq!(denial_branch("something_new"), "other");
    }

    #[test]
    fn due_passes_once_per_interval_and_per_key() {
        let every = std::time::Duration::from_secs(60);
        let t0 = std::time::Instant::now();
        assert!(due_at("v10-test:a".into(), every, t0));
        assert!(!due_at(
            "v10-test:a".into(),
            every,
            t0 + std::time::Duration::from_secs(59)
        ));
        assert!(due_at("v10-test:b".into(), every, t0));
        assert!(due_at(
            "v10-test:a".into(),
            every,
            t0 + std::time::Duration::from_secs(60)
        ));
    }

    #[test]
    fn v10a_events_carry_ids_and_counts_only() {
        let e = lease_other_device_event("a", "c", "t", "m", -3, true, false, 1);
        assert_eq!(e.kind, "lease.other_device");
        assert_eq!(e.ref_id.as_deref(), Some("m"));
        assert_eq!(e.value, Some(0));
        assert_eq!(
            e.detail,
            Some(json!({ "stale": true, "claimMoved": false, "total": 1 }))
        );
        let e = turn_parallel_event("a", "c", "t", "l", 3, 2, 2);
        assert_eq!((e.kind, e.value), ("turn.parallel", Some(3)));
        assert_eq!(e.detail, Some(json!({ "threads": 2, "devices": 2 })));
        let e = work_tier_skip_event("o", "a", "c", "t", "w");
        assert_eq!((e.kind, e.ref_id.as_deref()), ("work.tier_skip", Some("w")));
        assert_eq!(e.detail, Some(json!({ "operatorId": "o" })));
        assert!(LIVE_LEASES_SQL.contains("ended_at is null and expires_at > now()"));
    }

    #[test]
    fn v10d_events_mark_trial_only_when_the_value_came_from_a_trial() {
        let e = lease_handover_event("a", Some(("c", "t")), "m", "handed", Some(400), true);
        assert_eq!((e.kind, e.value), ("lease.handover", Some(400)));
        assert_eq!(e.channel_id.as_deref(), Some("c"));
        assert_eq!(
            e.detail,
            Some(json!({ "outcome": "handed", "trial": true }))
        );
        let e = lease_handover_event("a", None, "l", "told", None, false);
        assert_eq!((e.channel_id, e.thread_root_id), (None, None));
        assert_eq!(e.detail, Some(json!({ "outcome": "told" })));
        let e = claim_other_operator_event("a", "c", "t", "o1", "o2");
        assert_eq!(e.kind, "claim.other_operator");
        assert_eq!(
            e.detail,
            Some(json!({ "rowOperatorId": "o1", "operatorId": "o2" }))
        );
    }

    #[test]
    fn record_is_a_no_op_until_enabled() {
        // 켜지지 않았고 런타임도 없다 — 패닉 없이 돌아온다.
        record(Event {
            kind: KIND_QUEUE_WAIT,
            value: Some(3),
            ..Event::default()
        });
        merge_denied("a", "not_granted", None, None);
        delegation_outcomes(&["d".to_string()], "timeout", None);
    }

    #[test]
    fn window_defaults_caps_and_rejects() {
        let now = 1_800_000_000_000_i64;
        assert_eq!(parse_window(None, now), Ok((now - DEFAULT_WINDOW_MS, now)));
        assert_eq!(
            parse_window(Some("since=10&until=20&x=1"), now),
            Ok((10, 20))
        );
        // 상한을 넘는 창은 since 를 당긴다.
        assert_eq!(
            parse_window(Some("since=0"), now),
            Ok((now - MAX_WINDOW_MS, now))
        );
        assert_eq!(
            parse_window(Some("until=5000000000"), now),
            Ok((5_000_000_000 - DEFAULT_WINDOW_MS, 5_000_000_000))
        );
        for bad in [
            "since=abc",
            "since=",
            "since=-1",
            "since=20&until=10",
            "since=1&since=2",
        ] {
            assert!(parse_window(Some(bad), now).is_err(), "{bad}");
        }
    }

    #[test]
    fn kind_counts_fold_branches() {
        let rows = vec![
            json!({ "kind": "a", "branch": "x", "count": 2 }),
            json!({ "kind": "a", "branch": "y", "count": 3 }),
            json!({ "kind": "b", "branch": "", "count": 1 }),
        ];
        assert_eq!(
            kind_counts(&rows),
            vec![
                json!({ "kind": "a", "count": 5 }),
                json!({ "kind": "b", "count": 1 })
            ]
        );
    }

    #[test]
    fn privileges_cover_insert_and_summary() {
        assert!(
            SUMMARY_BETWEEN_SQL.contains("from measure_event where created_at >= to_timestamp")
        );
        assert!(SUMMARY_BETWEEN_SQL.ends_with("group by 1, 2 order by 1, 2"));
        for p in ["SELECT", "INSERT"] {
            assert!(MEASURE_PRIVILEGES.contains(&("measure_event", p)));
        }
        assert!(INSERT_SQL.starts_with("insert into measure_event"));
        assert!(SUMMARY_SQL.contains("from measure_event"));
    }
    #[test]
    fn lease_gap_lines_carry_codes_and_ids_only() {
        let e = lease_gap_event("a", Some("l"), LeaseGap::KeyNotRevealed, "key_cap");
        assert_eq!(e.kind, KIND_LEASE_CREDENTIAL_GAP);
        assert_eq!(e.ref_id.as_deref(), Some("l"));
        assert_eq!(e.value, Some(1));
        let d = e.detail.unwrap();
        assert_eq!(d["cause"], "e3_key_not_revealed");
        assert_eq!(d["sub"], "key_cap");
        let codes: Vec<&str> = [
            LeaseGap::Unset,
            LeaseGap::SwitchOff,
            LeaseGap::KeyNotRevealed,
            LeaseGap::Refused,
            LeaseGap::NoteFailed,
        ]
        .iter()
        .map(|g| g.code())
        .collect();
        assert_eq!(
            codes,
            [
                "e1_unset",
                "e2_switch_off",
                "e3_key_not_revealed",
                "e4_refused",
                "e5_note_failed"
            ]
        );
        let s = startup_pick_event("a", "o", Some("r"), None, "local", None);
        assert_eq!(s.kind, KIND_STARTUP_PICK);
        assert!(s.ref_id.is_none());
        let d = s.detail.unwrap();
        assert_eq!(d["pick"], "local");
        assert!(d.get("reason").is_none(), "거절이 아니면 칸이 없다");
        // 한 코드로 합쳐지는 거절도 까닭이 갈린다.
        use crate::core::agent_exec_credential::Denial;
        let why = |d: Denial| {
            let e = startup_pick_event("a", "o", None, None, d.code(), Some(d.reason()));
            let v = e.detail.unwrap();
            (v["pick"].clone(), v["reason"].clone())
        };
        assert_eq!(
            why(Denial::HarnessMismatch),
            (json!("combo_unusable"), json!("harness_mismatch"))
        );
        assert_eq!(
            why(Denial::WrongOperator),
            (json!("combo_unusable"), json!("wrong_operator"))
        );
    }
}
