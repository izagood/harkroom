//! C1 잡은 줄 그림자 — 턴 임대를 **낸 뒤에**, 그 (기기, 에이전트, 스레드)에 살아 있는 잡은 줄(`work_claim`)이 있었는지를
//! 읽어 측정 한 줄로 **기록만** 한다. 「줄이 없으면 임대를 안 낸다」(C3)를 켜기 전에, 줄 없이 뜨는 정당한 턴이 얼마나 되는지 재는 장치다.
//!
//! - 스위치 `HARKROOM_CLAIM_BASIS`(`off`(기본) | `shadow` | `on` | `enforce`, 등록부 [`super::switches::CLAIM_BASIS`]). `shadow` 와
//!   `on` 은 같다 — 둘 다 기록만 하고, 임대 발급·거절·답은 한 글자도 바뀌지 않는다.
//! - **기록만 하는 값에서는 턴이 그대로 나간다.** 읽기는 발급 tx 가 커밋된 뒤, 요청 밖(`spawn`)에서, 따로 돈다. 못 읽으면 `read_failed` 한 줄을 남기고 끝난다.
//! - **`enforce`(C3)는 좁히기만 한다.** 발급 tx 안에서 임대를 적기 **전에** 같은 자리를 읽어([`gate`]), 거절 규칙([`Rules`])에
//!   걸리면 임대를 만들지 않는다([`super::turn_lease::Issue::NoClaim`]). 다른 문지기(부름·다시 주기·단계 고르기)는 그대로 다 돈다 —
//!   이 길은 그 위에 거절을 **더할 뿐**이고, 줄이 있다고 통과시키는 자리는 없다. 못 읽으면 거절하지 않는다(아래).
//!   - 거절 규칙은 설정이다: [`REFUSE_ENV`] — 쉼표로 `other_live`·`not_held`·`no_work`, 기본 `other_live` ·
//!     [`GRACE_ENV`] — 이 기기의 줄이 막 만료된 것을 쥔 것으로 봐 주는 초, 기본 30, 0~600.
//!   - `other_live`: 이 기기는 안 쥐었고 **다른 기기**가 그 스레드·에이전트의 살아 있는 줄을 쥐고 있다 — 풀·상주를 가리지 않는다.
//!   - `not_held`·`no_work`: 이 기기가 그 에이전트를 풀 에이전트로 알렸을 때만(`pool = true`) 건다. 상주 러너는 잡기를 하지 않고,
//!     풀 표지를 모르면(소켓이 다른 서버 프로세스) 걸지 않는다.
//!   - **못 읽으면 임대는 나간다.** 이 줄은 권한의 근거가 아니라서(아래) 읽기 하나의 실패로 모든 턴을 세우지 않는다. 읽기는
//!     저장점 안에서 돌아 실패가 발급 tx 로 번지지 않는다.
//!   - 거절한 물음마다(러너가 되묻는 동안 (에이전트, 원인 글)에 1분에 한 번) 같은 종류의 줄을 남긴다: `refused = true`, `reason`.
//! - **잡은 줄은 권한의 근거가 아니다**([`super::work_claim`] 머리말). 이 모듈은 줄이 있다고 무엇을 열지 않는다.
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
/// 거절한 물음의 줄에만 실리는 `detail` 칸(`true`) — `enforce` 의 통과 조건이 이 칸으로 센다.
pub const REFUSED_FIELD: &str = "refused";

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

/// 스위치 글자 → 켬인가(순수). `shadow`·`on` 은 기록만 하고, `enforce` 는 기록에 더해 거절도 한다([`parse_enforce`]).
pub fn parse_switch(raw: &str) -> bool {
    matches!(raw, "shadow" | "on" | "enforce")
}

/// 스위치 글자 → 거절까지 하는가(순수). `enforce` 하나뿐이다.
pub fn parse_enforce(raw: &str) -> bool {
    raw == "enforce"
}

/// 거절 규칙의 env — 쉼표로 나눈 `other_live`·`not_held`·`no_work`. 없거나 아는 낱말이 하나도 없으면 기본(`other_live`)이고,
/// `none` 하나만 적으면 아무것도 거절하지 않는다(값은 `enforce` 인 채 기록만 본다).
pub const REFUSE_ENV: &str = "HARKROOM_CLAIM_BASIS_REFUSE";
/// 이 기기의 줄이 만료된 지 이 초 안이면 쥔 것으로 본다(갱신과 물음이 엇갈린 틈). 정수 0~600, 그 밖은 기본.
pub const GRACE_ENV: &str = "HARKROOM_CLAIM_BASIS_GRACE_SEC";
pub const GRACE_DEFAULT_SECS: i32 = 30;
pub const GRACE_MAX_SECS: i32 = 600;

/// 거절 까닭의 글자 — 측정 줄 `detail.reason` 과 [`REFUSE_ENV`] 의 낱말이 같다.
pub const REASON_OTHER_LIVE: &str = "other_live";
pub const REASON_NOT_HELD: &str = "not_held";
pub const REASON_NO_WORK: &str = "no_work";

/// `enforce` 가 거절하는 조건.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub other_live: bool,
    pub not_held: bool,
    pub no_work: bool,
    pub grace_secs: i32,
}

impl Rules {
    /// 기본 — 다른 기기가 쥔 경우만 거절한다.
    pub const DEFAULT: Rules = Rules {
        other_live: true,
        not_held: false,
        no_work: false,
        grace_secs: GRACE_DEFAULT_SECS,
    };
}

/// env 두 글자 → 규칙(순수).
pub fn parse_rules(refuse: Option<&str>, grace: Option<&str>) -> Rules {
    let grace_secs = grace
        .and_then(|g| g.trim().parse::<i32>().ok())
        .filter(|n| (0..=GRACE_MAX_SECS).contains(n))
        .unwrap_or(GRACE_DEFAULT_SECS);
    let words: Vec<String> = refuse
        .unwrap_or("")
        .split(',')
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.iter().any(|x| x == w);
    let known = has(REASON_OTHER_LIVE) || has(REASON_NOT_HELD) || has(REASON_NO_WORK);
    if !known {
        let none = words.len() == 1 && words[0] == "none";
        return Rules {
            other_live: !none,
            grace_secs,
            ..Rules::DEFAULT
        };
    }
    Rules {
        other_live: has(REASON_OTHER_LIVE),
        not_held: has(REASON_NOT_HELD),
        no_work: has(REASON_NO_WORK),
        grace_secs,
    }
}

/// 이 프로세스의 규칙 — env 는 한 번만 읽는다(파드가 뜬 뒤 바뀌지 않는다).
pub fn rules() -> Rules {
    static R: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();
    *R.get_or_init(|| {
        parse_rules(
            std::env::var(REFUSE_ENV).ok().as_deref(),
            std::env::var(GRACE_ENV).ok().as_deref(),
        )
    })
}

/// 거절 판정(순수) — 까닭 또는 None(임대를 막지 않는다). 쥐었으면 언제나 None 이다.
/// `pool` 은 그 기기가 이 에이전트를 풀 에이전트로 알렸는가(모르면 None) — `not_held`·`no_work` 는 `Some(true)` 일 때만 건다.
pub fn refusal(
    rules: &Rules,
    held: bool,
    other_live: bool,
    has_work: bool,
    pool: Option<bool>,
) -> Option<&'static str> {
    if held {
        None
    } else if other_live {
        rules.other_live.then_some(REASON_OTHER_LIVE)
    } else if pool != Some(true) {
        None
    } else if has_work {
        rules.not_held.then_some(REASON_NOT_HELD)
    } else {
        rules.no_work.then_some(REASON_NO_WORK)
    }
}

/// `enforce` 의 읽기 한 문장 — [`READ_SQL`] 과 같은 세 칸이고, 이 기기의 줄에만 `$5`(초)의 여유를 둔다. 다른 기기의 줄은 여유 없이
/// 본다(거절이 늘지 않는 쪽). 아무것도 고치지 않는다.
pub const GATE_SQL: &str = "select \
     exists (select 1 from work_claim c join work w on w.id = c.work_id \
              where c.operator_id = $1::uuid and c.agent_id = $2::uuid \
                and w.channel_id = $3::uuid and w.thread_root_id = $4::uuid \
                and c.released_at is null \
                and c.lease_expires_at > now() - make_interval(secs => $5::float8)), \
     exists (select 1 from work_claim c join work w on w.id = c.work_id \
              where c.operator_id <> $1::uuid and c.agent_id = $2::uuid \
                and w.channel_id = $3::uuid and w.thread_root_id = $4::uuid \
                and c.released_at is null and c.lease_expires_at > now()), \
     exists (select 1 from work w \
              where w.assignee_account_id = $2::uuid and w.channel_id = $3::uuid \
                and w.thread_root_id = $4::uuid and w.closed_at is null)";

/// 발급 tx 에 넘기는 문지기 — `enforce` 일 때만 만든다([`gate_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    pub rules: Rules,
    /// 그 기기가 이 에이전트를 풀 에이전트로 알렸는가(모르면 None).
    pub pool: Option<bool>,
    /// 시험 범위 줄로 켜졌는가 — 측정 줄의 시험 표지.
    pub trial: bool,
}

/// 거절 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub reason: &'static str,
    pub other_live: bool,
    pub pool: Option<bool>,
    pub trial: bool,
}

/// 이 (에이전트, 기기)에 지금 걸 문지기 — 스위치가 `enforce` 가 아니면 None(문장이 하나도 돌지 않는다).
pub fn gate_for(agent_id: &str, operator_id: &str) -> Option<Gate> {
    let traced = super::switches::read_traced(&super::switches::CLAIM_BASIS, Some(agent_id));
    if !parse_enforce(traced.value) {
        return None;
    }
    let pool = super::operator_hub::process_hub()
        .filter(|h| h.is_online(operator_id))
        .map(|h| h.wakes_pool_agent(operator_id, agent_id));
    Some(Gate {
        rules: rules(),
        pool,
        trial: traced.trial,
    })
}

/// 발급 tx 안에서 임대를 적기 전에 부른다 — 거절이면 `Some`. 읽기는 저장점 안에서 돌고, 못 읽으면 `None`(임대는 나간다)이다.
pub async fn gate(
    conn: &mut sqlx::PgConnection,
    g: &Gate,
    operator_id: &str,
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
) -> Option<Refused> {
    use sqlx::Connection;
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("claim basis: gate skipped (savepoint)");
        return None;
    };
    let row: Result<(bool, bool, bool), sqlx::Error> = sqlx::query_as(GATE_SQL)
        .bind(operator_id)
        .bind(agent_id)
        .bind(channel_id)
        .bind(thread_root_id)
        .bind(f64::from(g.rules.grace_secs))
        .fetch_one(&mut *sp)
        .await;
    match row {
        Ok((held, other_live, has_work)) => {
            if sp.commit().await.is_err() {
                eprintln!("claim basis: gate skipped (release)");
                return None;
            }
            refusal(&g.rules, held, other_live, has_work, g.pool).map(|reason| Refused {
                reason,
                other_live,
                pool: g.pool,
                trial: g.trial,
            })
        }
        Err(e) => {
            eprintln!(
                "claim basis: gate skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 거절 한 줄(순수) — `ref_id` 는 원인 글(임대가 없다). 글 내용은 싣지 않는다.
pub fn refused_event(
    agent_id: &str,
    operator_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    cause_message_id: &str,
    r: &Refused,
) -> super::measure::Event {
    let mut detail = json!({
        "verdict": if r.reason == REASON_NO_WORK { "no_work" } else { "not_held" },
        READ_FIELD: true,
        "mode": "enforce",
        "operatorId": operator_id,
        REFUSED_FIELD: true,
        "reason": r.reason,
        "otherLive": r.other_live,
    });
    if let Some(p) = r.pool {
        detail["pool"] = json!(p);
    }
    if r.trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_CLAIM_BASIS,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(cause_message_id.to_owned()),
        value: None,
        detail: Some(detail),
    }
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
    fn switch_records_on_shadow_on_enforce_and_refuses_on_enforce_only() {
        assert!(!parse_switch("off"));
        assert!(parse_switch("shadow"));
        assert!(parse_switch("on"));
        assert!(parse_switch("enforce"));
        for v in ["off", "shadow", "on", "", "Enforce", "1"] {
            assert!(!parse_enforce(v), "{v}");
        }
        assert!(parse_enforce("enforce"));
        let sw = &crate::core::switches::CLAIM_BASIS;
        assert_eq!(sw.default, "off");
        assert_eq!(sw.values, &["off", "shadow", "on", "enforce"]);
        // 임대를 거절하는 값이 생겼다 — 시험을 통과해도 사람 카드가 든다.
        assert_eq!(sw.grade, crate::core::switches::Grade::Card);
    }

    #[test]
    fn rules_default_to_other_live_and_read_the_two_envs() {
        assert_eq!(parse_rules(None, None), Rules::DEFAULT);
        assert_eq!(parse_rules(Some(""), Some("")), Rules::DEFAULT);
        // 모르는 낱말뿐이면 기본이다.
        assert_eq!(parse_rules(Some("all,yes"), Some("x")), Rules::DEFAULT);
        let r = parse_rules(Some(" Other_Live , not_held,no_work "), Some(" 0 "));
        assert_eq!(
            r,
            Rules {
                other_live: true,
                not_held: true,
                no_work: true,
                grace_secs: 0
            }
        );
        // 적은 낱말만 켠다 — `other_live` 를 빼면 꺼진다.
        let r = parse_rules(Some("not_held"), Some("600"));
        assert_eq!(
            r,
            Rules {
                other_live: false,
                not_held: true,
                no_work: false,
                grace_secs: 600
            }
        );
        // `none` 은 아무것도 거절하지 않는다.
        let r = parse_rules(Some("none"), None);
        assert!(!r.other_live && !r.not_held && !r.no_work);
        // 범위 밖 여유는 기본.
        for g in ["-1", "601", "1.5"] {
            assert_eq!(
                parse_rules(None, Some(g)).grace_secs,
                GRACE_DEFAULT_SECS,
                "{g}"
            );
        }
    }

    #[test]
    fn refusal_only_narrows() {
        let all = Rules {
            other_live: true,
            not_held: true,
            no_work: true,
            grace_secs: 0,
        };
        // 쥐었으면 어떤 규칙·어떤 표지에서도 막지 않는다.
        for other in [false, true] {
            for work in [false, true] {
                for pool in [None, Some(false), Some(true)] {
                    assert_eq!(refusal(&all, true, other, work, pool), None);
                }
            }
        }
        // 다른 기기가 쥐었으면 풀·상주를 가리지 않는다.
        for pool in [None, Some(false), Some(true)] {
            assert_eq!(refusal(&all, false, true, true, pool), Some("other_live"));
        }
        // 아무도 안 쥠 — 풀로 알린 기기만 건다.
        assert_eq!(
            refusal(&all, false, false, true, Some(true)),
            Some("not_held")
        );
        assert_eq!(
            refusal(&all, false, false, false, Some(true)),
            Some("no_work")
        );
        for pool in [None, Some(false)] {
            assert_eq!(refusal(&all, false, false, true, pool), None);
            assert_eq!(refusal(&all, false, false, false, pool), None);
        }
        // 기본 규칙은 다른 기기가 쥔 경우만이다.
        let d = Rules::DEFAULT;
        assert_eq!(refusal(&d, false, true, false, None), Some("other_live"));
        assert_eq!(refusal(&d, false, false, true, Some(true)), None);
        assert_eq!(refusal(&d, false, false, false, Some(true)), None);
        // 규칙을 다 끄면 `enforce` 여도 거절이 없다.
        let none = parse_rules(Some("none"), None);
        for other in [false, true] {
            for work in [false, true] {
                assert_eq!(refusal(&none, false, other, work, Some(true)), None);
            }
        }
    }

    #[test]
    fn gate_sql_reads_only_and_gives_grace_to_this_device_alone() {
        assert!(GATE_SQL.starts_with("select "));
        for w in ["update ", "insert ", "delete ", "for update"] {
            assert!(!GATE_SQL.contains(w), "{w}");
        }
        assert_eq!(GATE_SQL.matches("$5").count(), 1);
        assert!(GATE_SQL.contains("c.operator_id <> $1::uuid and c.agent_id = $2::uuid"));
        assert!(GATE_SQL.contains("c.released_at is null and c.lease_expires_at > now()),"));
        assert!(!GATE_SQL.contains("$6"));
    }

    #[test]
    fn refused_event_is_marked_and_never_fills_the_enforce_spec() {
        let r = Refused {
            reason: "other_live",
            other_live: true,
            pool: Some(false),
            trial: true,
        };
        let e = refused_event("a", "o", "c", "t", "m", &r);
        assert_eq!(e.kind, "lease.claim_basis");
        assert_eq!(e.ref_id.as_deref(), Some("m"));
        assert_eq!(
            e.detail,
            Some(json!({
                "verdict": "not_held", "read": true, "mode": "enforce", "operatorId": "o",
                "refused": true, "reason": "other_live", "otherLive": true, "pool": false, "trial": true,
            }))
        );
        // 낸 임대의 줄에는 `refused` 칸이 없다 — 거절 조건이 낸 줄을 세지 않는다.
        let issued = event(&turn(), "enforce", "held", Some(false), Some(true), true);
        assert!(issued.detail.unwrap().get(REFUSED_FIELD).is_none());
        let c =
            crate::core::switch_trial::spec_for(crate::core::switches::CLAIM_BASIS.key, "enforce")
                .expect("spec")
                .criteria;
        // 통과 조건은 「쥔 기기에 낸 임대」 하나다 — 거절 줄은 조건이 아니고(실기기 정상 흐름에서 못 만든다), 갈래가 `held` 가
        // 아니라서 그 조건을 채우지도 않는다.
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].detail, Some(("verdict", "held")));
        assert!(c.iter().all(|c| c.detail != Some((REFUSED_FIELD, "true"))));
        assert_ne!(e.detail.as_ref().unwrap()["verdict"], "held");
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
