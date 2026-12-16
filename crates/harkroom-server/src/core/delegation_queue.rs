//! 줄 세우기 그림자(DQ1) — 같은 위임자가 같은 스레드에서 같은 담당을 다시 부르면 앞 의무가 `superseded` 로 닫힌다
//! ([`super::delegate_write::create`]). 그때 닫힌 앞 의무가 **아직 열려 있었는지**(보고 전)와 **그 담당의 턴이 돌고 있었는지**를
//! **기록만** 한다. 대체는 그대로 일어난다 — 이 모듈은 아무것도 고치지 않고 응답도 바꾸지 않는다.
//!
//! - 스위치 `HARKROOM_DELEGATION_QUEUE`(`shadow`·`on` 이면 켬, 없으면 꺼짐). 두 값 모두 이 기록을 남긴다. 스위치 등록부
//!   ([`super::switches::DELEGATION_QUEUE`])로 읽는다 — 주체는 **담당**이다([`mode_for`]).
//!   `on` 이면 단계가 달라 열어 둔 앞 의무도 한 줄 적는다(`detail.queue = kept`, 대체한 것은 `replaced`).
//!   F3′: `on` 이면 대체 규칙도 바뀐다 — 앞 의무와 새 부름이 **같은 계획 단계**(둘 다 단계 없음 포함)일 때만 대체하고, 단계가 다르면
//!   앞 의무를 열어 둔다([`Mode::same_step`]). `shadow`·꺼짐이면 지금처럼 단계와 상관없이 대체한다.
//! - 이미 보고된(`reported`) 의무는 스위치와 상관없이 대체하지 않는다 — 끝난 일의 결말(`reported`)을 `superseded` 로 덮지 않는다.
//!   그런 의무는 위임자가 닫는다(시간으로 닫던 자동 닫힘 idle·max_age 는 걷었다).
//! - 읽는 때: 대체 문장 **직전**, 위임 tx 밖의 다른 연결로([`peek`]). tx 연결로 읽지 않는다 — 읽기가 실패해도 위임 쓰기가
//!   깨지지 않게. 직전에 읽는 까닭은 대체가 `outcome` 을 `closed` 로 덮어 열림·보고됨을 지우기 때문이다.
//!   읽기는 [`PEEK_TIMEOUT`] 안에 못 끝나면 버린다(그 부름은 재지 못한다).
//! - 적는 것: 대체가 실제로 닫은 위임 id 가운데 직전에 읽힌 것마다 한 줄([`KIND_DELEGATION_QUEUE`]).
//!   `detail.prev` 는 `open`(줄 세웠다면 남았을 의무)·`reported`(끝난 일이라 지금처럼 닫을 의무).
//! - 「턴이 돌고 있었다」는 둘로 적는다: `turnLive` 는 그 앞 위임 글이 원인인 산 턴 임대, `threadBusy` 는 그 담당의 그 스레드
//!   임대가 살아 있는지(원인 글이 다른 턴까지 잡는다).
//! - 권한([`DELEGATION_QUEUE_PRIVILEGES`])이 없으면 기록하지 않는다(대체 규칙은 그대로 돈다). 기록은 측정([`super::measure`])이 켜져 있을 때만 남는다.
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;
use std::time::Duration;

/// 측정 종류 — `ref_id` 는 대체된 앞 위임 id, `account_id` 는 담당, `value` 는 앞 위임이 선 뒤 흐른 초,
/// `detail` 에 `mode`·`prev`·`turnLive`·`threadBusy`.
pub const KIND_DELEGATION_QUEUE: &str = "delegation.queue_shadow";
/// 직전 읽기에 쓰는 시간 상한.
pub const PEEK_TIMEOUT: Duration = Duration::from_millis(500);

/// 직전 읽기 — `$1` 스레드 뿌리, `$2` 담당, `$3` 위임자. 대체 문장(`delegate_supersede`)이 닫을 수 있는 행의 **윗집합**을 읽는다
/// (보고된 것·다른 단계 것도 읽힌다 — 실제로 닫힌 것만 [`replaced`] 가 고른다). 새 위임은 아직 커밋 전이라 이 연결에 보이지 않는다.
pub const PEEK_SQL: &str = "select d.id::text, d.channel_id::text, (i.outcome is null), \
            exists (select 1 from secret_turn_lease l \
                     where l.agent_id = i.delegate_account_id and l.cause_message_id = d.message_id \
                       and l.ended_at is null and l.expires_at > now()), \
            exists (select 1 from agent_thread_claim c \
                     where c.agent_id = i.delegate_account_id and c.channel_id = d.channel_id \
                       and c.thread_root_id = d.thread_root_id and c.expires_at > now()), \
            greatest(extract(epoch from now() - d.created_at), 0)::int8 \
       from team_delegation_item i \
       join team_delegation d on d.id = i.delegation_id \
      where d.thread_root_id = $1::uuid and i.delegate_account_id = $2::uuid \
        and d.lead_account_id = $3::uuid and (i.outcome is null or i.outcome = 'reported')";

/// 직전 읽기가 읽는 권한(쓰기 풀의 역할) — 전부 읽기다.
pub const DELEGATION_QUEUE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("agent_thread_claim.agent_id", "SELECT"),
    ("agent_thread_claim.channel_id", "SELECT"),
    ("agent_thread_claim.thread_root_id", "SELECT"),
    ("agent_thread_claim.expires_at", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기동 때 스위치가 켜져 있고 권한이 다 있으면 켠다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 스위치(순수) — `shadow`·`on`(대소문자·앞뒤 공백 무시)만 켠다. 둘 다 기록만 한다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

/// F3′ 스위치(순수) — `on`(대소문자·앞뒤 공백 무시)일 때만 「같은 계획 단계일 때만 대체」. `shadow`·그 밖의 값·없음은 거짓.
pub fn parse_same_step(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("on")
    )
}

/// 한 부름에 유효한 스위치 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mode {
    /// 기록하는가(`shadow`·`on`).
    pub record: bool,
    /// 대체 문장의 `$5` — 참이면 앞 의무의 단계가 새 부름의 단계(`$6`)와 같을 때만 대체한다(`on`). 기록 켜짐(권한)과 따로 본다 —
    /// 대체 문장은 위임 tx 의 연결로 돌고 새 권한이 필요 없다.
    pub same_step: bool,
    /// 값이 시험 범위 줄에서 왔는가 — 참이면 측정 줄에 시험 표지를 붙인다.
    pub trial: bool,
}

/// 스위치 글자 → [`Mode`](순수).
pub fn mode_of(value: &str, trial: bool) -> Mode {
    Mode {
        record: parse_switch(Some(value)),
        same_step: parse_same_step(Some(value)),
        trial,
    }
}

/// 그 담당의 의무에 유효한 값([`super::switches::read_traced`]). 이 스위치가 바꾸는 것은 담당이 쥔 앞 의무가 닫히느냐라 주체는
/// 담당이다 — `delegate_id` 는 서버가 부름 대상에서 풀어낸 계정 id 다.
pub fn mode_for(delegate_id: &str) -> Mode {
    let r = super::switches::read_traced(
        &super::switches::DELEGATION_QUEUE,
        super::channels::is_uuid(delegate_id).then_some(delegate_id),
    );
    mode_of(r.value, r.trial)
}

/// 대체되기 직전의 앞 의무 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Prev {
    pub delegation_id: String,
    pub channel_id: String,
    /// 아직 보고 전(열림)이었나. 아니면 보고됨.
    pub open: bool,
    /// 그 앞 위임 글이 원인인 턴 임대가 살아 있었나.
    pub turn_live: bool,
    /// 그 담당의 그 스레드 임대가 살아 있었나.
    pub thread_busy: bool,
    pub age_secs: i64,
}

type PrevRow = (String, String, bool, bool, bool, i64);

/// 대체될 앞 의무를 읽는다 — 아무것도 고치지 않는다.
pub async fn peek_with(
    pool: &PgPool,
    thread_root_id: &str,
    delegate_id: &str,
    lead_id: &str,
) -> Result<Vec<Prev>, sqlx::Error> {
    let rows: Vec<PrevRow> = sqlx::query_as(PEEK_SQL)
        .bind(thread_root_id)
        .bind(delegate_id)
        .bind(lead_id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| Prev {
            delegation_id: r.0,
            channel_id: r.1,
            open: r.2,
            turn_live: r.3,
            thread_busy: r.4,
            age_secs: r.5,
        })
        .collect())
}

/// 대체 문장 직전에 부른다. 꺼져 있으면 읽지 않고 빈 목록. 실패·시간 초과는 종류만 로그에 남기고 빈 목록(위임은 그대로 선다).
pub async fn peek(mode: Mode, thread_root_id: &str, delegate_id: &str, lead_id: &str) -> Vec<Prev> {
    if !mode.record {
        return Vec::new();
    }
    let Some(pool) = POOL.get() else {
        return Vec::new();
    };
    let read = peek_with(pool, thread_root_id, delegate_id, lead_id);
    match tokio::time::timeout(PEEK_TIMEOUT, read).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            eprintln!(
                "front: delegation queue shadow read failed: {}",
                e.as_database_error().map_or("io", |_| "db")
            );
            Vec::new()
        }
        Err(_) => {
            eprintln!("front: delegation queue shadow read timed out");
            Vec::new()
        }
    }
}

/// 측정 한 줄 — 글 내용은 싣지 않는다. 그림자 값으로 대체된 앞 의무의 줄이다.
pub fn event(p: &Prev, delegate_id: &str, thread_root_id: &str) -> super::measure::Event {
    event_for(
        p,
        delegate_id,
        thread_root_id,
        mode_of("shadow", false),
        false,
    )
}

/// 측정 한 줄 — `on` 이면 `mode = on` 과 `queue`(`replaced` 대체함 · `kept` 단계가 달라 열어 둠)를, 시험 값이면 시험 표지를 싣는다.
pub fn event_for(
    p: &Prev,
    delegate_id: &str,
    thread_root_id: &str,
    mode: Mode,
    kept: bool,
) -> super::measure::Event {
    let mut detail = json!({
        "mode": if mode.same_step { "on" } else { "shadow" },
        "prev": if p.open { "open" } else { "reported" },
        "turnLive": p.turn_live,
        "threadBusy": p.thread_busy,
    });
    if mode.same_step {
        detail["queue"] = json!(if kept { "kept" } else { "replaced" });
    }
    if mode.trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_DELEGATION_QUEUE,
        account_id: Some(delegate_id.to_owned()),
        channel_id: Some(p.channel_id.clone()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(p.delegation_id.clone()),
        value: Some(p.age_secs),
        detail: Some(detail),
    }
}

/// 직전에 읽은 **열린** 앞 의무 가운데 대체가 닫지 않은 것 — 같은 단계만 대체할 때 단계가 달라 남은 의무다.
pub fn kept<'a>(peeked: &'a [Prev], closed: &[String]) -> Vec<&'a Prev> {
    peeked
        .iter()
        .filter(|p| p.open && !closed.contains(&p.delegation_id))
        .collect()
}

/// 직전에 읽은 것 가운데 대체가 실제로 닫은 것(`closed` = 위임 id)만 고른다.
pub fn replaced<'a>(peeked: &'a [Prev], closed: &[String]) -> Vec<&'a Prev> {
    peeked
        .iter()
        .filter(|p| closed.contains(&p.delegation_id))
        .collect()
}

/// 대체 문장 뒤에 부른다 — 실제로 닫힌 앞 의무마다, 그리고 `on` 이면 단계가 달라 열어 둔 앞 의무마다 측정 줄을 남긴다. 기다리지 않는다.
pub fn note(
    mode: Mode,
    peeked: &[Prev],
    closed: &[String],
    delegate_id: &str,
    thread_root_id: &str,
) {
    for e in events(mode, peeked, closed, delegate_id, thread_root_id) {
        super::measure::record(e);
    }
}

/// [`note`] 가 남길 줄(순수).
pub fn events(
    mode: Mode,
    peeked: &[Prev],
    closed: &[String],
    delegate_id: &str,
    thread_root_id: &str,
) -> Vec<super::measure::Event> {
    let mut out: Vec<_> = replaced(peeked, closed)
        .into_iter()
        .map(|p| event_for(p, delegate_id, thread_root_id, mode, false))
        .collect();
    if mode.same_step {
        out.extend(
            kept(peeked, closed)
                .into_iter()
                .map(|p| event_for(p, delegate_id, thread_root_id, mode, true)),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prev(id: &str, open: bool) -> Prev {
        Prev {
            delegation_id: id.into(),
            channel_id: "c".into(),
            open,
            turn_live: open,
            thread_busy: false,
            age_secs: 7,
        }
    }

    #[test]
    fn switch_reads_shadow_and_on_only() {
        for on in ["shadow", "on", " Shadow ", "ON"] {
            assert!(parse_switch(Some(on)), "{on}");
        }
        for off in ["", "off", "1", "true", "queue"] {
            assert!(!parse_switch(Some(off)), "{off}");
        }
        assert!(!parse_switch(None));
    }

    #[test]
    fn same_step_rule_only_on_on() {
        for on in ["on", " ON ", "On"] {
            assert!(parse_same_step(Some(on)), "{on}");
        }
        for off in ["", "shadow", "off", "1", "true"] {
            assert!(!parse_same_step(Some(off)), "{off}");
        }
        assert!(!parse_same_step(None));
    }

    /// `on` 이면 대체한 줄과 단계가 달라 열어 둔 줄을 가른다. `shadow` 는 옛 줄 그대로이고 열어 둔 줄이 없다. 보고된 앞 의무는 어느 쪽도 아니다.
    #[test]
    fn on_mode_marks_replaced_and_kept_and_shadow_stays_as_before() {
        let peeked = [prev("a", true), prev("b", true), prev("r", false)];
        let closed = vec!["a".to_owned()];
        let on = events(mode_of("on", true), &peeked, &closed, "agent", "root");
        let cells: Vec<(String, String, bool)> = on
            .iter()
            .map(|e| {
                let d = e.detail.as_ref().unwrap();
                (
                    e.ref_id.clone().unwrap(),
                    d["queue"].as_str().unwrap().to_owned(),
                    d["trial"] == json!(true) && d["mode"] == "on",
                )
            })
            .collect();
        assert_eq!(
            cells,
            [
                ("a".to_owned(), "replaced".to_owned(), true),
                ("b".to_owned(), "kept".to_owned(), true)
            ]
        );
        assert!(on.iter().all(|e| e.account_id.as_deref() == Some("agent")));
        let plain = events(mode_of("on", false), &peeked, &closed, "agent", "root");
        assert!(
            plain
                .iter()
                .all(|e| e.detail.as_ref().unwrap().get("trial").is_none())
        );
        let shadow = events(mode_of("shadow", false), &peeked, &closed, "agent", "root");
        assert_eq!(shadow.len(), 1);
        assert_eq!(
            shadow[0].detail.clone().unwrap(),
            json!({ "mode": "shadow", "prev": "open", "turnLive": true, "threadBusy": false })
        );
        assert_eq!(mode_of("off", false), Mode::default());
        assert!(mode_of("shadow", false).record && !mode_of("shadow", false).same_step);
        assert!(mode_of(" ON ", false).record && mode_of(" ON ", false).same_step);
    }

    #[test]
    fn peek_reads_only_and_picks_the_rows_the_supersede_closes() {
        assert!(PEEK_SQL.starts_with("select "));
        for w in ["update ", "insert ", "delete ", "for update"] {
            assert!(!PEEK_SQL.contains(w), "{w}");
        }
        // 대체 문장과 같은 고르기: 같은 스레드·같은 담당·같은 위임자·열림 또는 보고됨.
        assert!(PEEK_SQL.contains("d.thread_root_id = $1::uuid"));
        assert!(PEEK_SQL.contains("i.delegate_account_id = $2::uuid"));
        assert!(PEEK_SQL.contains("d.lead_account_id = $3::uuid"));
        assert!(PEEK_SQL.contains("(i.outcome is null or i.outcome = 'reported')"));
        assert!(
            DELEGATION_QUEUE_PRIVILEGES
                .iter()
                .all(|(_, p)| *p == "SELECT")
        );
    }

    #[test]
    fn only_rows_the_supersede_closed_are_counted() {
        let peeked = [prev("a", true), prev("b", false), prev("c", true)];
        let closed = vec!["b".to_owned(), "c".to_owned(), "z".to_owned()];
        let got: Vec<&str> = replaced(&peeked, &closed)
            .iter()
            .map(|p| p.delegation_id.as_str())
            .collect();
        assert_eq!(got, ["b", "c"]);
        assert!(replaced(&peeked, &[]).is_empty());
        assert!(replaced(&[], &closed).is_empty());
    }

    #[test]
    fn event_carries_no_message_content() {
        let e = event(&prev("d", true), "agent", "root");
        assert_eq!(e.kind, KIND_DELEGATION_QUEUE);
        assert_eq!(e.ref_id.as_deref(), Some("d"));
        assert_eq!(e.account_id.as_deref(), Some("agent"));
        assert_eq!(e.thread_root_id.as_deref(), Some("root"));
        assert_eq!(e.value, Some(7));
        assert_eq!(
            e.detail.unwrap(),
            json!({ "mode": "shadow", "prev": "open", "turnLive": true, "threadBusy": false })
        );
        let e = event(&prev("d", false), "agent", "root");
        assert_eq!(e.detail.unwrap()["prev"], "reported");
    }
}
