//! C1 잡은 줄 그림자 — 턴 임대를 **낸 뒤에**, 그 (기기, 에이전트, 스레드)에 살아 있는 잡은 줄(`work_claim`)이 있었는지를
//! 읽어 측정 한 줄로 **기록만** 한다. 「줄이 없으면 임대를 안 낸다」(C3)를 켜기 전에, 줄 없이 뜨는 정당한 턴이 얼마나 되는지 재는 장치다.
//!
//! - 스위치 `HARKROOM_CLAIM_BASIS`(`off`(기본) | `shadow` | `on`, 등록부 [`super::switches::CLAIM_BASIS`]). 이 판에서는 `shadow` 와
//!   `on` 이 같다 — 둘 다 기록만 한다. 임대 발급·거절·답은 한 글자도 바뀌지 않는다.
//! - **턴은 그대로 나간다.** 읽기는 발급 tx 가 커밋된 뒤, 요청 밖(`spawn`)에서, 따로 돈다. 못 읽으면 `read_failed` 한 줄을 남기고 끝난다.
//! - **잡은 줄은 권한의 근거가 아니다**([`super::work_claim`] 머리말). 이 모듈은 줄이 있다고 무엇을 열지 않고, 없다고 막지도 않는다.
//! - 열쇠는 작업 id 가 아니라 (오퍼레이터, 에이전트, 스레드)다 — 잡은 작업과 턴이 맡은 작업이 다를 수 있다
//!   ([`super::turn_lease::HANDOVER_CLAIM_SQL`] 과 같은 꼴).
//! - 갈래(`detail.verdict`): `held`(이 기기가 쥠) · `not_held`(그 스레드에 이 에이전트의 열린 작업 행은 있는데 이 기기가 안 쥠) ·
//!   `no_work`(열린 작업 행이 없음) · `read_failed`.
//! - `detail.read`: 읽기에 성공했는가. `read_failed` 줄만 `false` 다 — 스위치 시험의 통과 조건은 `read = true` 인 줄만 센다
//!   (읽기가 전부 실패한 채 켜지지 않게).
//! - `detail.pool`: 그 기기가 이 에이전트를 풀 에이전트(깨움으로 러너를 빌려 띄움)로 알렸는가 — 이 프로세스의 오퍼레이터 소켓이
//!   아는 값이다([`super::operator_hub::OperatorHub::wakes_pool_agent`]). 소켓이 다른 서버 프로세스에 붙었거나 허브가 없으면 칸이 빠진다(모름).
//!   상주 러너는 잡기를 하지 않으므로 `pool = false` 의 `not_held`·`no_work` 는 빠짐이 아니다.
//! - `detail.otherLive`: 그 스레드·에이전트의 살아 있는 줄을 **다른 기기**가 쥐고 있었는가.
use serde_json::json;
use sqlx::PgPool;

/// 측정 종류 — `ref_id` 는 임대 id, `detail` 에 `verdict`·`read`·`mode`·`operatorId`·`pool`(알 때)·`otherLive`·`reissue`.
pub const KIND_CLAIM_BASIS: &str = "lease.claim_basis";

/// 못 읽었을 때의 갈래.
pub const READ_FAILED: &str = "read_failed";
/// 읽기에 성공했는가를 싣는 `detail` 칸 — 통과 조건이 이 칸으로 센다.
pub const READ_FIELD: &str = "read";

/// 읽기 한 문장 — `$1` 오퍼레이터, `$2` 에이전트, `$3` 채널, `$4` 스레드. (이 기기의 살아 있는 줄, 다른 기기의 살아 있는 줄,
/// 그 스레드에 이 에이전트가 담당인 안 닫힌 작업 행). 아무것도 고치지 않는다.
pub const READ_SQL: &str = "select \
     exists (select 1 from work_claim c join work w on w.id = c.work_id \
              where c.operator_id = $1::uuid and c.agent_id = $2::uuid \
                and w.channel_id = $3::uuid and w.thread_root_id = $4::uuid \
                and c.released_at is null and c.lease_expires_at > now()), \
     exists (select 1 from work_claim c join work w on w.id = c.work_id \
              where c.operator_id <> $1::uuid and c.agent_id = $2::uuid \
                and w.channel_id = $3::uuid and w.thread_root_id = $4::uuid \
                and c.released_at is null and c.lease_expires_at > now()), \
     exists (select 1 from work w \
              where w.assignee_account_id = $2::uuid and w.channel_id = $3::uuid \
                and w.thread_root_id = $4::uuid and w.closed_at is null)";

/// 읽는 권한(표, 권한) — 전부 읽기다. 쓰기 역할은 잡기 길([`super::work_claim::WORK_CLAIM_PRIVILEGES`])로 이미 가진다.
pub const CLAIM_BASIS_PRIVILEGES: &[(&str, &str)] = &[("work_claim", "SELECT"), ("work", "SELECT")];

/// 스위치 글자 → 켬인가(순수). `shadow`·`on` 이 켬이고 둘 다 기록만 한다.
pub fn parse_switch(raw: &str) -> bool {
    matches!(raw, "shadow" | "on")
}

/// 갈래(순수).
pub fn verdict(held: bool, has_work: bool) -> &'static str {
    if held {
        "held"
    } else if has_work {
        "not_held"
    } else {
        "no_work"
    }
}

/// 임대 하나의 자리.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub lease_id: String,
    pub agent_id: String,
    pub operator_id: String,
    pub channel_id: String,
    pub thread_root_id: String,
    pub reissue: bool,
}

/// 측정 한 줄(순수) — 글 내용은 싣지 않는다.
pub fn event(
    t: &Turn,
    mode: &'static str,
    verdict: &'static str,
    other_live: Option<bool>,
    pool: Option<bool>,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({
        "verdict": verdict,
        READ_FIELD: verdict != READ_FAILED,
        "mode": mode,
        "operatorId": t.operator_id,
        "reissue": t.reissue,
    });
    if let Some(o) = other_live {
        detail["otherLive"] = json!(o);
    }
    if let Some(p) = pool {
        detail["pool"] = json!(p);
    }
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_CLAIM_BASIS,
        account_id: Some(t.agent_id.clone()),
        channel_id: Some(t.channel_id.clone()),
        thread_root_id: Some(t.thread_root_id.clone()),
        ref_id: Some(t.lease_id.clone()),
        value: None,
        detail: Some(detail),
    }
}

/// 한 번 읽는다 — (갈래, 다른 기기의 살아 있는 줄). 못 읽으면 (`read_failed`, 모름).
pub async fn read(pool: &PgPool, t: &Turn) -> (&'static str, Option<bool>) {
    let row: Result<(bool, bool, bool), sqlx::Error> = sqlx::query_as(READ_SQL)
        .bind(&t.operator_id)
        .bind(&t.agent_id)
        .bind(&t.channel_id)
        .bind(&t.thread_root_id)
        .fetch_one(pool)
        .await;
    match row {
        Ok((held, other, has_work)) => (verdict(held, has_work), Some(other)),
        Err(_) => (READ_FAILED, None),
    }
}

/// 임대를 낸 뒤 부른다 — 스위치가 꺼져 있으면 아무것도 안 한다. 켜져 있으면 요청 밖에서 읽고 한 줄 적는다.
/// 돌려주는 값이 없다: 부르는 쪽의 답은 이 함수와 무관하다.
pub fn turn_issued(write: &PgPool, t: Turn) {
    let traced = super::switches::read_traced(&super::switches::CLAIM_BASIS, Some(&t.agent_id));
    if !parse_switch(traced.value) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    // 풀 표지는 이 프로세스의 소켓이 아는 값이다 — 모르면 칸을 뺀다.
    let pool_agent = super::operator_hub::process_hub()
        .filter(|h| h.is_online(&t.operator_id))
        .map(|h| h.wakes_pool_agent(&t.operator_id, &t.agent_id));
    let write = write.clone();
    let (mode, trial) = (traced.value, traced.trial);
    rt.spawn(async move {
        let (v, other) = read(&write, &t).await;
        super::measure::record(event(&t, mode, v, other, pool_agent, trial));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn() -> Turn {
        Turn {
            lease_id: "l".into(),
            agent_id: "a".into(),
            operator_id: "o".into(),
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            reissue: false,
        }
    }

    #[test]
    fn switch_records_on_shadow_and_on_only() {
        assert!(!parse_switch("off"));
        assert!(parse_switch("shadow"));
        assert!(parse_switch("on"));
        let sw = &crate::core::switches::CLAIM_BASIS;
        assert_eq!(sw.default, "off");
        assert_eq!(sw.values, &["off", "shadow", "on"]);
    }

    #[test]
    fn verdict_splits_three_ways() {
        assert_eq!(verdict(true, true), "held");
        // 줄을 쥐었으면 작업 행 읽기와 무관하게 쥠이다.
        assert_eq!(verdict(true, false), "held");
        assert_eq!(verdict(false, true), "not_held");
        assert_eq!(verdict(false, false), "no_work");
    }

    #[test]
    fn read_sql_reads_only_and_is_keyed_by_device_agent_thread() {
        assert!(READ_SQL.starts_with("select "));
        for w in ["update ", "insert ", "delete ", "for update"] {
            assert!(!READ_SQL.contains(w), "{w}");
        }
        assert!(READ_SQL.contains("c.operator_id = $1::uuid and c.agent_id = $2::uuid"));
        assert!(READ_SQL.contains("c.released_at is null and c.lease_expires_at > now()"));
        assert!(READ_SQL.contains("w.closed_at is null"));
        // 러너가 넘긴 작업 id 로 좁히지 않는다.
        assert!(!READ_SQL.contains("$5"));
        assert!(CLAIM_BASIS_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn event_carries_ids_and_marks_only() {
        let e = event(&turn(), "shadow", "held", Some(false), Some(true), true);
        assert_eq!(e.kind, "lease.claim_basis");
        assert_eq!(e.ref_id.as_deref(), Some("l"));
        assert_eq!(
            e.detail,
            Some(json!({
                "verdict": "held", "read": true, "mode": "shadow", "operatorId": "o", "reissue": false,
                "otherLive": false, "pool": true, "trial": true,
            }))
        );
        // 못 읽었거나 풀 표지를 모르면 그 칸이 빠진다.
        let e = event(&turn(), "on", "read_failed", None, None, false);
        assert_eq!(
            e.detail,
            Some(json!({
                "verdict": "read_failed", "read": false, "mode": "on", "operatorId": "o", "reissue": false,
            }))
        );
        // 통과 조건은 읽기에 성공한 줄만 센다 — 못 읽은 줄은 시험 표지가 붙어도 안 세진다.
        let c =
            crate::core::switch_trial::spec_for(crate::core::switches::CLAIM_BASIS.key, "shadow")
                .expect("spec")
                .criteria;
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].detail, Some((READ_FIELD, "true")));
        for v in ["held", "not_held", "no_work"] {
            let e = event(&turn(), "shadow", v, Some(false), None, true);
            assert_eq!(e.detail.unwrap()[READ_FIELD], json!(true), "{v}");
        }
    }
}
