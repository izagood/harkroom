//! 작업 원장의 위임장(G1) — `shadow` 는 기록만 하고 머지 판정을 바꾸지 않는다. `on` 은 아래 관문 안에서 줄 찾기에 쓰인다.
//!
//! - 지금 머지 판정은 턴 임대에 실린 위임장(`turn_lease.mandate_id`)으로 줄을 찾는다. 원장은 같은 줄을
//!   「이 턴의 작업 → 그 작업이 속한 스레드의 위임장」으로도 찾을 수 있어야 한다.
//!   여기서는 두 길을 나란히 돌려 갈래와 사실만 `measure_event`([`super::measure::KIND_LEDGER_MANDATE`])에 남긴다.
//! - **스레드의 위임장은 조회 때 읽는다**([`THREAD_MANDATE_SQL`]) — 작업 행에 적어 두지 않는다(쓰는 길 0). 머리 글의
//!   `mandate_id` 하나만 믿지 않고 위임장 쪽도 대조한다: 그 위임장의 머리가 이 스레드 머리이고 자동화 위임장이 아니어야 한다
//!   (에이전트가 연 머리 글에는 다른 스레드의 위임장이 적힐 수 있다).
//! - **턴 → 작업은 임대의 원인 글로 찾는다**([`super::turn_end_judge::WORK_SQL`], 찾은 길 `via`). `routed`·`source` 만 정밀한 길이다 —
//!   `thread`(스레드의 가장 새 열린 작업, 근삿값)·못 찾음·원인 글 없음은 지금 길의 결과를 그대로 적는다([`precise`]).
//! - 판정은 내리지 않고 **사실**을 남긴다: 찾은 길·작업 자신의 키·임대의 키·스레드 위임장 유무·턴을 깨운 사람(principal)과
//!   「좁힘이면 줄을 찾나」「넓힘이면 줄을 찾나」 두 값([`would`]). 어느 쪽으로 켤지는 이 기록의 건수로 정한다.
//! - 판정 밖에서 돈다 — [`merge_shadow`] 는 `tokio::spawn` 으로 다른 연결에서 읽기만 하고, 실패는 `error` 갈래 한 줄과
//!   로그(오류 종류만)로 삼킨다. 부른 쪽의 응답·트랜잭션·지연에 닿지 않는다.
//! - 기록에는 id(에이전트·채널·스레드)와 갈래만 싣는다 — 이름·저장소·글은 싣지 않는다.
//! - 언제나 켬(옛 스위치 `HARKROOM_LEDGER_MANDATE` 는 운영 3곳 모두 `on` 이라 걷었다). 권한이 있으면 기록에 더해 **위임 스위치가 켜진 머지 판정에서, 임대에 위임장이 없을 때만**
//!   스레드 위임장으로 줄을 찾는다([`resolve_for_merge`]). 임대에 위임장이 있으면 지금 길 그대로다(자동화 위임장 포함).
//! - `on` 의 관문([`resolve_for_merge`]) — 하나라도 어긋나면 지금 길(줄 없음)로 닫는다:
//!   턴의 작업을 정밀한 길로 찾았을 것([`precise`]) · 스레드 위임장이 그 머리에서 선 것([`THREAD_MANDATE_SQL`]) ·
//!   턴을 깨운 사람(임대의 principal)이 **있고** 에이전트 소유자이거나 그 위임장을 맡긴 사람일 것([`principal_gate`]).
//!   principal 을 모르면(서버 깨움 줄 등) 닫는다 — 허락 쪽 기본값은 없다. 끝난·쉰 위임장과 회수된 줄, PR·머리(head) 대조는
//!   줄 찾기([`mandate_line_match`])가 지금 꼴 그대로 거른다.
use super::mandate_line_match::{self, MergeAction};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 그림자가 쓰는 권한 — 전부 읽기다. 줄 찾기는 [`mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES`] 를 따로 본다(`main.rs`).
/// 하나라도 없으면 `main.rs` 가 그림자를 켜지 않는다(머지 판정은 그대로 돈다).
pub const LEDGER_MANDATE_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    // 원인 글이 라우팅된 작업 찾기(`WORK_SQL` 의 `message.routed` 줄).
    ("work_event", "SELECT"),
    // 스레드 머리 글 → 위임장.
    ("message.id", "SELECT"),
    ("message.mandate_id", "SELECT"),
    ("mandate.id", "SELECT"),
    ("mandate.root_message_id", "SELECT"),
    ("mandate.automation_id", "SELECT"),
    // 턴을 깨운 사람과 그 에이전트의 소유자.
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 그림자를 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

static JUDGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 스레드 위임장으로 실제 판정하는 갈래를 켠다(권한이 다 있을 때만 `main.rs` 가 부른다).
pub fn enable_judge() {
    JUDGE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 실제 판정 갈래가 켜졌나.
pub fn judge_enabled() -> bool {
    JUDGE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 스레드 `$1`(머리 글 id)의 위임장. 머리 글의 `mandate_id` 가 가리키는 위임장이 **그 머리에서 선 것**이고 자동화 위임장이
/// 아닐 때만 돌려준다 — 머리 글 값 하나만 믿지 않는다. 줄이 없으면 그 스레드에는 물려줄 위임장이 없다.
pub const THREAD_MANDATE_SQL: &str = "select m.id::text from message h join mandate m on m.id = h.mandate_id \
      where h.id = $1::uuid and m.root_message_id = h.id and m.automation_id is null";

/// 작업 `$1` 자신에 적힌 위임장(하위 작업은 위임 글의 값, 뿌리는 빈 칸).
pub const WORK_KEY_SQL: &str = "select mandate_id::text from work where id = $1::uuid";

/// 임대 `$1` 의 턴을 깨운 사람과, 그 사람이 이 에이전트의 소유자인가. 모르면 둘 다 null.
pub const PRINCIPAL_SQL: &str = "select l.principal_account_id::text, l.principal_account_id = c.owner_account_id \
       from secret_turn_lease l left join agent_config c on c.account_id = l.agent_id \
      where l.id = $1::uuid";

/// 관문이 읽는 세 사람 — 임대 `$1`(에이전트 `$3` 의 것)의 턴을 깨운 사람, 그 에이전트의 소유자, 위임장 `$2` 를 맡긴 사람.
/// 임대가 그 에이전트의 것이 아니면 0줄이다.
pub const GATE_SQL: &str = "select l.principal_account_id::text, c.owner_account_id::text,             coalesce(m.delegator_account_id, m.owner_account_id)::text        from secret_turn_lease l        left join agent_config c on c.account_id = l.agent_id        left join mandate m on m.id = $2::uuid       where l.id = $1::uuid and l.agent_id = $3::uuid";

/// principal 관문 — 턴을 깨운 사람이 **있고**, 에이전트 소유자이거나 위임장을 맡긴 사람일 때만 참.
/// 모르면(null) 닫는다.
pub fn principal_gate(
    principal: Option<&str>,
    owner: Option<&str>,
    delegator: Option<&str>,
) -> bool {
    match principal {
        Some(p) if !p.is_empty() => owner == Some(p) || delegator == Some(p),
        _ => false,
    }
}

/// `on` 판정 — 임대에 위임장이 없을 때 줄 찾기에 쓸 스레드 위임장. `None` 이면 지금 길(임대의 값 그대로)이다.
/// 둘째 값은 까닭(감사·시험용): `off`·`lease_key`·`no_thread`·`no_cause`·`no_work`·`imprecise`·`no_mandate`·`gate`·`ledger`.
/// 읽기만 한다. 줄의 유효성(끝난 위임장·회수·PR·머리)은 이 값으로 도는 줄 찾기가 본다.
pub async fn resolve_for_merge(
    pool: &PgPool,
    lease: &str,
    agent: &str,
    thread: Option<&str>,
    cause: Option<&str>,
    lease_mandate: Option<&str>,
) -> sqlx::Result<(Option<String>, &'static str)> {
    if lease_mandate.is_some() {
        return Ok((None, "lease_key"));
    }
    let Some(thread) = thread else {
        return Ok((None, "no_thread"));
    };
    let Some(cause) = cause else {
        return Ok((None, "no_cause"));
    };
    let found: Option<(String, bool, String)> = sqlx::query_as(super::turn_end_judge::WORK_SQL)
        .bind(thread)
        .bind(agent)
        .bind(cause)
        .fetch_optional(pool)
        .await?;
    let Some((_, _, via)) = found else {
        return Ok((None, "no_work"));
    };
    if !precise(&via) {
        return Ok((None, "imprecise"));
    }
    let Some(mandate) = thread_mandate(pool, thread).await? else {
        return Ok((None, "no_mandate"));
    };
    let who: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(GATE_SQL)
        .bind(lease)
        .bind(&mandate)
        .bind(agent)
        .fetch_optional(pool)
        .await?;
    let (principal, owner, delegator) = who.unwrap_or((None, None, None));
    if !principal_gate(principal.as_deref(), owner.as_deref(), delegator.as_deref()) {
        return Ok((None, "gate"));
    }
    Ok((Some(mandate), "ledger"))
}

/// 이 턴의 작업으로 닿은 스레드 위임장.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootMandate {
    /// 이 턴의 작업 행을 찾지 못했다.
    NoWork,
    /// 그 스레드에 물려줄 위임장이 없다.
    NoMandate,
    Mandate(String),
}

/// [`THREAD_MANDATE_SQL`] 을 돈다. 읽기만 한다.
pub async fn thread_mandate(pool: &PgPool, thread: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(THREAD_MANDATE_SQL)
        .bind(thread)
        .fetch_optional(pool)
        .await
}

/// 턴의 작업을 찾은 길이 정밀한가 — 원인 글이 라우팅된 작업(`routed`)·원인 글이 낳은 작업(`source`)만.
/// `thread` 는 지금 근삿값과 같은 줄이라 치지 않는다.
pub fn precise(via: &str) -> bool {
    matches!(via, "routed" | "source")
}

/// 「좁힘이면 줄을 찾나」「넓힘이면 줄을 찾나」 — 판정이 아니라 견줄 값이다.
///
/// - 임대에 위임장이 있으면 두 값 모두 지금 길(`current`)이다(자동화 위임장은 임대에만 있다).
/// - 작업을 정밀하게 못 찾았으면(`precise == false`) 두 값 모두 지금 길이다.
/// - 임대에 위임장이 없을 때만 스레드 위임장으로 채운다: 넓힘은 그대로(`ledger`), 좁힘은 작업 자신에 키가 있을 때만(`work_key`).
pub fn would(
    precise: bool,
    lease_key: bool,
    work_key: bool,
    current: bool,
    ledger: Option<bool>,
) -> (bool, bool) {
    if lease_key || !precise {
        return (current, current);
    }
    let ledger = ledger.unwrap_or(false);
    (work_key && ledger, ledger)
}

/// 두 길의 결과 → 갈래. `current` 는 임대의 위임장으로 줄을 찾았나, `ledger` 는 스레드 위임장으로 찾았나
/// (`None` = 스레드 위임장이 없어 찾을 것이 없었다).
///
/// | 갈래 | 뜻 | 일치 |
/// |---|---|---|
/// | `no_work` | 턴의 작업 행이 없다(대조 못 함) | — |
/// | `both_none` | 임대에도 스레드에도 위임장이 없다 | 일치 |
/// | `same_mandate` | 두 길이 같은 위임장에 닿았다 | 일치 |
/// | `match_line` · `match_no_line` | 위임장은 다르지만 줄 찾기 결과가 같다 | 일치 |
/// | `ledger_only` | 스레드 위임장 길만 줄을 찾았다(원장이 더 넓다) | 불일치 |
/// | `current_only` | 지금 길만 줄을 찾았다(원장이 더 좁다) | 불일치 |
pub fn branch(
    root: &RootMandate,
    lease_mandate: Option<&str>,
    current: bool,
    ledger: Option<bool>,
) -> (&'static str, Option<bool>) {
    match (root, lease_mandate) {
        (RootMandate::NoWork, _) => ("no_work", None),
        (RootMandate::NoMandate, None) => ("both_none", Some(true)),
        (RootMandate::Mandate(m), Some(l)) if m == l => ("same_mandate", Some(true)),
        _ => match (current, ledger.unwrap_or(false)) {
            (true, true) => ("match_line", Some(true)),
            (false, false) => ("match_no_line", Some(true)),
            (false, true) => ("ledger_only", Some(false)),
            (true, false) => ("current_only", Some(false)),
        },
    }
}

/// 대조 한 건에서 읽은 사실. id 는 사람(principal) 하나뿐이고 이름·저장소·글은 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// 작업을 찾은 길 — `routed`·`source`·`thread`, 못 찾았으면 `none`, 임대에 원인 글이 없으면 `no_cause`, 스레드가 없으면 `no_thread`.
    pub via: &'static str,
    /// 찾은 작업이 뿌리인가(못 찾았으면 없음).
    pub work_root: Option<bool>,
    /// 작업 자신에 위임장이 적혀 있나.
    pub work_key: bool,
    /// 임대에 위임장이 있나.
    pub lease_key: bool,
    /// 스레드에 물려줄 위임장이 있나.
    pub thread_mandate: bool,
    /// 턴을 깨운 사람(모르면 없음)과 그 사람이 에이전트 소유자인가.
    pub principal: Option<String>,
    pub principal_owner: Option<bool>,
    /// [`would`] 의 두 값.
    pub narrow: bool,
    pub wide: bool,
}

/// 기록 한 줄의 `detail` — 갈래·일치 여부·지금 판정이 허락이었나 + [`Seen`] + 읽는 데 든 시간(ms).
pub fn detail(branch: &str, agree: Option<bool>, allowed: bool, seen: &Seen, ms: u64) -> Value {
    json!({
        "branch": branch,
        "agree": agree,
        "allowed": allowed,
        "via": seen.via,
        "workRoot": seen.work_root,
        "workKey": seen.work_key,
        "leaseKey": seen.lease_key,
        "threadMandate": seen.thread_mandate,
        "principal": seen.principal,
        "principalOwner": seen.principal_owner,
        "narrow": seen.narrow,
        "wide": seen.wide,
        "ms": ms,
    })
}

/// 머지 판정 하나의 그림자 대조에 드는 사실(소유 값 — 요청 밖으로 들고 나간다).
#[derive(Debug, Clone)]
pub struct MergeFacts {
    pub agent: String,
    pub channel: Option<String>,
    pub thread: Option<String>,
    /// 임대 id — 턴을 깨운 사람을 읽는 데 쓴다.
    pub lease: String,
    /// 임대의 원인 글. 없으면 작업을 찾지 않는다.
    pub cause: Option<String>,
    pub lease_mandate: Option<String>,
    /// 지금 판정이 허락이었나.
    pub allowed: bool,
    /// 지금 판정이 이미 쓴 줄이 있나(있으면 지금 길은 다시 찾지 않는다 — 방금 쓴 한 번짜리 줄을 놓치지 않게).
    pub used_line: bool,
    pub repo: String,
    pub pr: Option<i64>,
    pub head: Option<String>,
    pub gh_user: Option<String>,
}

/// [`compare`] 가 돌려주는 것 — 갈래, 일치 여부, 읽은 사실.
pub type Compared = (&'static str, Option<bool>, Seen);

/// 대조 한 건 — 갈래·일치 여부·읽은 사실. 읽기만 한다(기록은 [`merge_shadow_with`]).
pub async fn compare(pool: &PgPool, f: &MergeFacts) -> sqlx::Result<Compared> {
    let principal: Option<(Option<String>, Option<bool>)> = sqlx::query_as(PRINCIPAL_SQL)
        .bind(&f.lease)
        .fetch_optional(pool)
        .await?;
    let (principal, principal_owner) = principal.unwrap_or((None, None));
    let mut seen = Seen {
        via: "no_thread",
        lease_key: f.lease_mandate.is_some(),
        principal,
        principal_owner,
        ..Seen::default()
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let action = MergeAction {
        repo: &f.repo,
        pr: f.pr,
        head: f.head.as_deref(),
        gh_user: f.gh_user.as_deref(),
        ci_override: false,
    };
    let current = f.used_line
        || (f.lease_mandate.is_some()
            && mandate_line_match::find_line(
                pool,
                f.lease_mandate.as_deref(),
                &f.agent,
                &f.lease,
                &action,
                now_ms,
            )
            .await?
            .is_some());
    (seen.narrow, seen.wide) = (current, current);
    let Some(thread) = f.thread.as_deref() else {
        return Ok(("no_work", None, seen));
    };
    // 원인 글이 없으면 빈 값을 조회에 넣지 않는다 — 못 찾은 것으로 넘긴다.
    let Some(cause) = f.cause.as_deref() else {
        seen.via = "no_cause";
        return Ok(("no_work", None, seen));
    };
    let found: Option<(String, bool, String)> = sqlx::query_as(super::turn_end_judge::WORK_SQL)
        .bind(thread)
        .bind(&f.agent)
        .bind(cause)
        .fetch_optional(pool)
        .await?;
    let Some((work, work_root, via)) = found else {
        seen.via = "none";
        return Ok(("no_work", None, seen));
    };
    seen.via = match via.as_str() {
        "routed" => "routed",
        "source" => "source",
        _ => "thread",
    };
    seen.work_root = Some(work_root);
    let key: Option<Option<String>> = sqlx::query_scalar(WORK_KEY_SQL)
        .bind(&work)
        .fetch_optional(pool)
        .await?;
    seen.work_key = key.flatten().is_some();
    let root = match thread_mandate(pool, thread).await? {
        Some(m) => RootMandate::Mandate(m),
        None => RootMandate::NoMandate,
    };
    seen.thread_mandate = matches!(root, RootMandate::Mandate(_));
    let ledger = match &root {
        // 같은 위임장이면 다시 찾지 않는다 — 지금 길의 결과가 곧 원장 길의 결과다.
        RootMandate::Mandate(m) if f.lease_mandate.as_deref() == Some(m.as_str()) => Some(current),
        RootMandate::Mandate(m) => Some(
            mandate_line_match::find_line(pool, Some(m), &f.agent, &f.lease, &action, now_ms)
                .await?
                .is_some(),
        ),
        _ => None,
    };
    (seen.narrow, seen.wide) = would(
        precise(seen.via),
        seen.lease_key,
        seen.work_key,
        current,
        ledger,
    );
    let (b, agree) = branch(&root, f.lease_mandate.as_deref(), current, ledger);
    Ok((b, agree, seen))
}

/// [`merge_shadow`] 의 몸통 — 대조하고 한 줄을 남긴다. 실패는 `error` 갈래와 로그(오류 종류만)다.
pub async fn merge_shadow_with(pool: &PgPool, f: MergeFacts) {
    let started = std::time::Instant::now();
    let (b, agree, seen) = match compare(pool, &f).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "ledger mandate: shadow skipped ({})",
                crate::db_trace::kind(&e)
            );
            (
                "error",
                None,
                Seen {
                    via: "error",
                    lease_key: f.lease_mandate.is_some(),
                    ..Seen::default()
                },
            )
        }
    };
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_LEDGER_MANDATE,
        account_id: Some(f.agent),
        channel_id: f.channel,
        thread_root_id: f.thread,
        value: agree.map(i64::from),
        detail: Some(detail(b, agree, f.allowed, &seen, ms)),
        ..super::measure::Event::default()
    });
}

/// 머지 판정이 난 자리에서 부른다 — 기다리지 않는다. 꺼져 있거나 런타임 밖이면 아무것도 하지 않는다.
pub fn merge_shadow(f: impl FnOnce() -> MergeFacts) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let f = f();
    rt.spawn(merge_shadow_with(pool, f));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_cover_agree_and_disagree() {
        let m = |s: &str| RootMandate::Mandate(s.to_string());
        assert_eq!(
            branch(&RootMandate::NoWork, Some("A"), true, None),
            ("no_work", None)
        );
        assert_eq!(
            branch(&RootMandate::NoMandate, None, false, None),
            ("both_none", Some(true))
        );
        assert_eq!(
            branch(&m("A"), Some("A"), false, None),
            ("same_mandate", Some(true))
        );
        assert_eq!(
            branch(&m("B"), Some("A"), true, Some(true)),
            ("match_line", Some(true))
        );
        assert_eq!(
            branch(&m("B"), Some("A"), false, Some(false)),
            ("match_no_line", Some(true))
        );
        // 임대엔 위임장이 없는데 스레드엔 있고 줄도 맞는다 — 원장이 더 넓다.
        assert_eq!(
            branch(&m("B"), None, false, Some(true)),
            ("ledger_only", Some(false))
        );
        // 스레드에 위임장이 없는데 지금 길은 줄을 찾았다 — 원장이 더 좁다.
        assert_eq!(
            branch(&RootMandate::NoMandate, Some("A"), true, None),
            ("current_only", Some(false))
        );
        assert_eq!(
            branch(&RootMandate::NoMandate, Some("A"), false, None),
            ("match_no_line", Some(true))
        );
    }

    #[test]
    fn detail_carries_branch_flags_and_facts() {
        let seen = Seen {
            via: "source",
            work_root: Some(false),
            work_key: true,
            lease_key: false,
            thread_mandate: true,
            principal: Some("p".into()),
            principal_owner: Some(false),
            narrow: true,
            wide: true,
        };
        assert_eq!(
            detail("ledger_only", Some(false), true, &seen, 3),
            json!({
                "branch": "ledger_only", "agree": false, "allowed": true,
                "via": "source", "workRoot": false, "workKey": true, "leaseKey": false,
                "threadMandate": true, "principal": "p", "principalOwner": false,
                "narrow": true, "wide": true, "ms": 3,
            })
        );
        let none = detail("no_work", None, false, &Seen::default(), 0);
        assert_eq!(none["agree"], Value::Null);
        assert_eq!(none["principal"], Value::Null);
        assert_eq!(none["workRoot"], Value::Null);
    }

    #[test]
    fn principal_gate_closes_on_unknown_and_strangers() {
        // 모르면 닫는다 — 소유자·맡긴 사람을 몰라도 마찬가지.
        assert!(!principal_gate(None, Some("o"), Some("d")));
        assert!(!principal_gate(None, None, None));
        assert!(!principal_gate(Some(""), Some(""), Some("")));
        // 소유자도 맡긴 사람도 아니다.
        assert!(!principal_gate(Some("x"), Some("o"), Some("d")));
        assert!(!principal_gate(Some("x"), None, None));
        assert!(principal_gate(Some("o"), Some("o"), Some("d")));
        assert!(principal_gate(Some("d"), Some("o"), Some("d")));
    }

    #[test]
    fn judge_is_off_until_enabled_and_gate_reads_only() {
        assert!(!judge_enabled());
        let l = GATE_SQL.to_ascii_lowercase();
        assert!(l.starts_with("select "));
        assert!(l.contains("l.agent_id = $3::uuid"));
        for w in ["insert ", "update ", "delete ", "for update"] {
            assert!(!l.contains(w));
        }
    }

    #[test]
    fn only_routed_and_source_are_precise() {
        assert!(precise("routed"));
        assert!(precise("source"));
        for v in ["thread", "none", "no_cause", "no_thread", "error", ""] {
            assert!(!precise(v), "{v}");
        }
    }

    #[test]
    fn would_fills_only_when_the_lease_has_no_mandate() {
        // 임대에 위임장이 있으면 스레드 위임장이 무엇이든 지금 길이다(자동화 위임장 포함).
        assert_eq!(would(true, true, true, false, Some(true)), (false, false));
        assert_eq!(would(true, true, false, true, Some(false)), (true, true));
        // 근삿값으로 찾았으면 지금 길이다.
        assert_eq!(would(false, false, true, false, Some(true)), (false, false));
        // 임대에 없고 정밀하게 찾았다 — 넓힘은 스레드 위임장 그대로, 좁힘은 작업 자신에 키가 있을 때만.
        assert_eq!(would(true, false, false, false, Some(true)), (false, true));
        assert_eq!(would(true, false, true, false, Some(true)), (true, true));
        assert_eq!(would(true, false, true, false, Some(false)), (false, false));
        assert_eq!(would(true, false, true, false, None), (false, false));
    }

    #[test]
    fn shadow_is_a_no_op_until_enabled() {
        // 켜지지 않았다 — 사실을 모으는 닫힘도 부르지 않는다.
        merge_shadow(|| unreachable!("facts must not be gathered while off"));
    }

    #[test]
    fn lookups_read_only_and_check_the_mandate_side() {
        // 머리 글 값 하나만 믿지 않는다 — 위임장의 머리가 그 스레드 머리이고 자동화 위임장이 아니어야 한다.
        assert!(THREAD_MANDATE_SQL.contains("m.root_message_id = h.id"));
        assert!(THREAD_MANDATE_SQL.contains("m.automation_id is null"));
        assert!(THREAD_MANDATE_SQL.contains("where h.id = $1::uuid"));
        for sql in [THREAD_MANDATE_SQL, WORK_KEY_SQL, PRINCIPAL_SQL] {
            let l = sql.to_ascii_lowercase();
            assert!(l.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete ", "for update"] {
                assert!(!l.contains(w), "{sql}");
            }
        }
        assert!(
            LEDGER_MANDATE_PRIVILEGES
                .iter()
                .all(|(_, p)| *p == "SELECT")
        );
        for t in [
            "work",
            "work_event",
            "message.mandate_id",
            "mandate.root_message_id",
        ] {
            assert!(LEDGER_MANDATE_PRIVILEGES.contains(&(t, "SELECT")), "{t}");
        }
    }

    /// 관문 재료(principal)는 서버만 쓴다 — 글에 적는 곳은 글 쓰기 한 모듈, 임대에 적는 곳은 임대 발급 문장 하나뿐이고,
    /// 임대의 값은 원인 글 조회(서버 문장)에서 나온다. 요청 입력이 이 칸을 정하는 새 길이 생기면 여기서 빨개진다.
    #[test]
    fn principal_is_written_only_by_the_server() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).expect("read src").flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let col = concat!("principal_", "account_id");
        let set = format!("{col} = $");
        let mut files = Vec::new();
        walk(&root.join("src"), &mut files);
        let mut writers: Vec<String> = files
            .iter()
            .filter(|p| {
                let src = std::fs::read_to_string(p).expect("read source");
                src.lines().any(|l| {
                    let l = l.to_ascii_lowercase();
                    l.contains(&set) || (l.contains("insert into") && l.contains(col))
                })
            })
            .map(|p| {
                p.strip_prefix(root)
                    .expect("under crate")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        writers.sort();
        // owner_ask 는 자기 표(owner_use_approval)에만 적고, 값은 임대 칸을 서버가 읽은 것이다(`WORK_SQL`). 글·임대에는 적지 않는다.
        assert_eq!(writers, ["src/core/msg_post.rs", "src/core/owner_ask.rs"]);
        let own = std::fs::read_to_string(root.join("src/core/owner_ask.rs"))
            .expect("read source")
            .to_ascii_lowercase();
        assert!(
            own.split("insert into ")
                .skip(1)
                .all(|s| s.starts_with("owner_use_approval "))
        );
        for table in ["message", "secret_turn_lease"] {
            assert!(!own.contains(&format!("update {table} ")), "{table}");
        }
        // R5 nit(#2649): 누름 도장 문장은 정의(msg_post)를 빼면 ui_action 에서만 부른다.
        let stamp = concat!("UI_ACTION_", "STAMP_SQL");
        let mut stampers: Vec<String> = files
            .iter()
            .filter(|p| {
                let src = std::fs::read_to_string(p).expect("read source");
                src.lines()
                    .any(|l| l.contains(stamp) && !l.contains(&format!("const {stamp}")))
            })
            .map(|p| {
                p.strip_prefix(root)
                    .expect("under crate")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        stampers.sort();
        assert_eq!(stampers, ["src/core/ui_action.rs", "src/core/ui_check.rs"]);

        let golden: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("golden/sql_fragments.json")).expect("read golden"),
        )
        .expect("golden json");
        let mut golden_writers: Vec<&str> = golden
            .as_object()
            .expect("golden object")
            .iter()
            .filter(|(_, v)| {
                let sql = v.as_str().unwrap_or_default().to_ascii_lowercase();
                let writes = sql.trim_start().starts_with("insert")
                    || sql.trim_start().starts_with("update");
                writes && sql.contains(col)
            })
            .map(|(k, _)| k.as_str())
            .collect();
        golden_writers.sort_unstable();
        // `post_insert` 의 principal 은 글 쓰기 한 모듈이 살아 있는 임대에서 읽어 싣는다.
        assert_eq!(golden_writers, ["post_insert", "turn_lease_insert"]);
        // 위 `writers` 는 칸 이름이 적힌 파일만 찾는다 — 그 문장을 이름으로 가져다 쓰는 파일도 묶는다(chat_lane 과 이 파일은 시험에서만 읽는다).
        let mut users: Vec<String> = files
            .iter()
            .filter(|p| {
                let src = std::fs::read_to_string(p).expect("read source");
                src.contains("\"post_insert\"")
            })
            .map(|p| {
                p.strip_prefix(root)
                    .expect("under crate")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        users.sort();
        assert_eq!(
            users,
            [
                "src/core/chat_lane.rs",
                "src/core/external_write.rs",
                "src/core/ledger_mandate.rs",
                "src/core/msg_post.rs"
            ]
        );
        // 외부 실행 에이전트의 글은 principal 을 싣지 않는다(언제나 null).
        let external = std::fs::read_to_string(root.join("src/core/external_write.rs"))
            .expect("read source");
        assert!(!external.contains("principal"));
        let post = std::fs::read_to_string(root.join("src/core/msg_post.rs")).expect("read source");
        assert!(post.contains(".bind(principal.as_ref().map(|(p, _)| p))"));
        assert!(post.contains(
            "cause_link::principal_for_agent_post(&mut tx, author, c, now_ms(), iso_ms)"
        ));
        // 임대의 principal 은 원인 글 조회가 정한다 — 그 문장이 principal 을 요청 인자가 아니라 글·계정에서 읽는다.
        let cause = golden["turn_lease_cause"].as_str().expect("cause sql");
        assert!(cause.contains("\"principalId\""));
        assert!(cause.contains(col));
    }
}
