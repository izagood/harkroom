//! S5.4 — 에이전트가 다른 에이전트를 부르며 그 스레드의 모델을 고른다(`agentModels`). TS `services/agentModelPicks.ts` 의
//! `applyAgentPicks` 를 옮긴다 — 판정은 순수 함수, 쓰기는 [`apply`], 게시 tx 훅은 [`AgentPicks`](MCP `message.post` 가 쓴다).
//!
//! 판정 순서(TS 와 같다, 고른 것마다): `self_pick`(403) → `not_called`(403) → `bad_model_value`(400) → 허용 목록
//! `not_pickable`(403, 풀기는 건너뛴다) → 사람이 정한 행 `human_pinned`(409). 모두 지나면 실제로 바뀌는 것만 세어
//! 스레드 상한(`model_change_limit`, 429)을 본다.
use super::msg_post::Rejection;
use super::pickable_models::Entry;
use super::thread_model_set::axis_valid;
use serde_json::Value;
use std::collections::HashSet;

/// [`apply`] 이 글 올리기 권한 위에 더 쓰는 권한 — 다 있을 때만 Rust 가 답해야 한다(없으면 TS 로 넘긴다).
pub const AGENT_MODEL_PICKS_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_config.account_id", "SELECT"),
    ("agent_config.agent_pickable_models", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.handle", "SELECT"),
    ("thread_agent_model", "SELECT"),
    ("thread_agent_model", "INSERT"),
    ("thread_agent_model", "UPDATE"),
    ("thread_agent_model", "DELETE"),
    ("thread_agent_pick_count", "SELECT"),
    ("thread_agent_pick_count", "INSERT"),
    ("thread_agent_pick_count", "UPDATE"),
];

/// TS `AGENT_PICK_LIMIT_PER_THREAD`.
pub const AGENT_PICK_LIMIT_PER_THREAD: i32 = 3;

/// 다듬은 한 줄(TS `cleanPicks` 뒤). 두 축이 다 `None` 이면 풀기다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub agent_id: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// 실행 자격 줄(CR2). 모델 축과 따로 간다 — 그 스레드에서 그 에이전트의 자격을 **처음** 정할 때만 들어간다
    /// ([`super::agent_exec_credential::agent_pick`]).
    pub credential_id: Option<String>,
    /// H3(H0 D10) — 이 하네스로 고정한다. 그 에이전트의 허용 하네스(`agent_harness` 집합 · `agent_config.harness`) 안에서만.
    /// 없으면 지금처럼 기본 하네스.
    pub harness: Option<String>,
}

impl Pick {
    /// 모델 지정 풀기 — 두 축이 다 비고 자격·하네스도 고르지 않은 줄.
    pub fn clearing(&self) -> bool {
        self.model.is_none()
            && self.effort.is_none()
            && self.credential_id.is_none()
            && self.harness.is_none()
    }

    /// 하네스만 고른 줄(D10) — 모델은 고르지 않았다. 허용 모델 목록은 보지 않고(모델이 없으니) 허용 하네스만 본다.
    /// 쓰면 그 하네스로 고정하고 모델은 비운다 — 모델은 D5 차례(그 하네스 기본)로 정해진다.
    pub fn harness_only(&self) -> bool {
        self.harness.is_some() && self.model.is_none() && self.effort.is_none()
    }

    /// 자격만 고른 줄 — 모델 지정은 건드리지 않는다(풀기로 읽지 않는다).
    pub fn credential_only(&self) -> bool {
        self.credential_id.is_some() && self.model.is_none() && self.effort.is_none()
    }
}

fn reject(status: u16, code: &str, message: impl Into<String>) -> Rejection {
    Rejection {
        status,
        code: code.to_owned(),
        message: message.into(),
    }
}

/// 하네스 이름 꼴(`agent_harness.harness` 와 같은 1~32자, 소문자·숫자·`-`).
pub fn harness_name_ok(h: &str) -> bool {
    (1..=32).contains(&h.len())
        && h.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// D10 — 고른 하네스가 허용 하네스 안인가(순수). 고르지 않았으면 기본 하네스(`None` 이면 통과).
pub fn harness_verdict(picked: Option<&str>, allowed: &[String]) -> Option<Rejection> {
    let h = picked?;
    if allowed.iter().any(|a| a == h) {
        return None;
    }
    Some(reject(
        403,
        "harness_not_allowed",
        format!(
            "그 에이전트가 쓸 수 있는 하네스가 아니다({})",
            allowed.join("·")
        ),
    ))
}

pub fn human_pinned() -> Rejection {
    reject(
        409,
        "human_pinned",
        "사람이 정한 지정이다 — 에이전트는 덮지도 풀지도 못한다",
    )
}

/// TS `readPickable` — 저장된 jsonb. 모양이 틀린 줄은 버린다.
pub fn read_pickable(raw: Option<&Value>) -> Vec<Entry> {
    let Some(Value::Array(a)) = raw else {
        return Vec::new();
    };
    a.iter()
        .filter_map(|e| {
            let o = e.as_object()?;
            let model = o.get("model")?.as_str().filter(|m| !m.is_empty())?;
            let efforts = match o.get("efforts") {
                Some(Value::Array(es)) => es
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            };
            Some(Entry {
                model: model.to_owned(),
                efforts,
            })
        })
        .collect()
}

/// 대상·값 모양 판정(DB 없이) — `self_pick` → `not_called` → `bad_model_value`.
pub fn target_verdict(actor: &str, notified: &HashSet<String>, p: &Pick) -> Option<Rejection> {
    if p.agent_id == actor {
        return Some(reject(
            403,
            "self_pick",
            "자기 자신의 모델은 고를 수 없다 — 사람만 바꾼다",
        ));
    }
    if !notified.contains(&p.agent_id) {
        return Some(reject(
            403,
            "not_called",
            "이 글이 실제로 깨우는 에이전트의 모델만 고른다(멘션·호출 범위를 확인하라)",
        ));
    }
    if !axis_valid(p.model.as_deref()) || !axis_valid(p.effort.as_deref()) {
        return Some(reject(
            400,
            "bad_model_value",
            "모델·effort 는 영숫자로 시작하고 영숫자·._:/[]- 만 쓴다",
        ));
    }
    None
}

/// 허용 목록 판정(결정 11). 풀기는 목록을 보지 않는다.
pub fn pickable_verdict(pickable: &[Entry], p: &Pick) -> Option<Rejection> {
    if p.clearing() {
        return None;
    }
    // H2 security r5 — 하네스만 고르는 줄도 「고르기는 주인이 켠 경우만」(결정 11)을 따른다.
    if pickable.is_empty() {
        return Some(reject(
            403,
            "not_pickable",
            "그 에이전트의 소유자가 다른 에이전트가 고를 수 있는 모델을 켜지 않았다",
        ));
    }
    if p.harness_only() {
        return None;
    }
    let Some(model) = p.model.as_deref() else {
        return Some(reject(
            403,
            "not_pickable",
            "effort 만 고를 수는 없다 — 허용 목록의 모델을 함께 고른다",
        ));
    };
    let Some(entry) = pickable.iter().find(|e| e.model == model) else {
        let names: Vec<&str> = pickable.iter().map(|e| e.model.as_str()).collect();
        return Some(reject(
            403,
            "not_pickable",
            format!("허용 목록에 없는 모델이다({})", names.join("·")),
        ));
    };
    if let Some(e) = p.effort.as_deref()
        && !entry.efforts.iter().any(|x| x == e)
    {
        let msg = if entry.efforts.is_empty() {
            format!("{model} 은 effort 를 고를 수 없다(에이전트 설정 effort 그대로)")
        } else {
            format!(
                "{model} 에 허용된 effort 가 아니다({})",
                entry.efforts.join("·")
            )
        };
        return Some(reject(403, "not_pickable", msg));
    }
    None
}

/// 지금 행(`set_by_kind`, model, effort, harness). 사람이 정했으면 `human_pinned`.
pub type Existing = (String, Option<String>, Option<String>, Option<String>);

pub fn pinned_verdict(row: Option<&Existing>) -> Option<Rejection> {
    match row {
        Some((kind, _, _, _)) if kind == "human" => Some(human_pinned()),
        _ => None,
    }
}

/// 실제로 바뀌는가 — 없던 지정 풀기·같은 값 다시 정하기는 아니다.
pub fn is_effective(p: &Pick, row: Option<&Existing>) -> bool {
    match row {
        None => !p.clearing(),
        Some((_, m, e, h)) => {
            p.clearing()
                || !(m == &p.model && e == &p.effort)
                || p.harness.as_ref().is_some_and(|ph| h.as_ref() != Some(ph))
        }
    }
}

/// 스레드 상한(결정 5).
pub fn limit_verdict(used: i32, effective: usize) -> Option<Rejection> {
    let n = i32::try_from(effective).unwrap_or(i32::MAX);
    if used.saturating_add(n) > AGENT_PICK_LIMIT_PER_THREAD {
        return Some(reject(
            429,
            "model_change_limit",
            format!(
                "이 스레드에서 에이전트가 모델을 바꾼 것이 이미 {used}번이다(상한 {AGENT_PICK_LIMIT_PER_THREAD}) — 사람에게 넘겨라"
            ),
        ));
    }
    None
}

const PICKABLE_SQL: &str =
    "select agent_pickable_models from agent_config where account_id = $1::uuid";
const EXISTING_SQL: &str = "select set_by_kind, model, effort, harness from thread_agent_model \
     where thread_root_id = $1::uuid and agent_id = $2::uuid";
const COUNT_SQL: &str =
    "select n from thread_agent_pick_count where thread_root_id = $1::uuid for update";
const COUNT_UP_SQL: &str = "insert into thread_agent_pick_count (thread_root_id, n) values ($1::uuid, $2) \
     on conflict (thread_root_id) do update set n = thread_agent_pick_count.n + excluded.n";
const CLEAR_AGENT_SQL: &str = "delete from thread_agent_model where thread_root_id = $1::uuid \
     and agent_id = $2::uuid and set_by_kind = 'agent'";
const ROOT_SQL: &str = "select 1 from message where id = $1::uuid and channel_id = $2::uuid \
     and thread_root_id is null and deleted_at is null";
/// D10 — 허용 하네스: `agent_harness` 집합 ∪ `agent_config.harness`.
const HARNESSES_SQL: &str = "select h.harness from agent_harness h where h.agent_id = $1::uuid \
     union select c.harness from agent_config c where c.account_id = $1::uuid and c.harness is not null";
const AGENT_SQL: &str = "select a.kind, c.harness from account a left join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.deleted_at is null";
const UPSERT_AGENT_SQL: &str = "insert into thread_agent_model (thread_root_id, agent_id, harness, model, effort, set_by, set_by_kind) \
     values ($1::uuid, $2::uuid, $3, $4, $5, $6::uuid, 'agent') \
     on conflict (thread_root_id, agent_id) do update set \
       harness = excluded.harness, model = excluded.model, effort = excluded.effort, \
       set_by = excluded.set_by, set_by_kind = excluded.set_by_kind, set_at = now() \
     where thread_agent_model.set_by_kind = 'agent'";
/// 쓰기가 끝난 한 줄 — 바뀐 에이전트와 새 (model, effort)(풀기면 `None`). 시스템 줄·이벤트는 커밋 뒤 호출자 몫.
/// 바뀐 줄 — (에이전트, 모델·effort(None=풀기), 고른 하네스). 하네스는 시스템 줄에 함께 적는다(security n1 — 하네스만 고르면
/// 모델·effort 가 둘 다 비어 「설정 모델로 정함」처럼 읽혔다).
pub type Change = (
    String,
    Option<(Option<String>, Option<String>)>,
    Option<String>,
);

async fn existing(
    tx: &mut sqlx::PgConnection,
    root: &str,
    agent: &str,
) -> sqlx::Result<Option<Existing>> {
    sqlx::query_as(EXISTING_SQL)
        .bind(root)
        .bind(agent)
        .fetch_optional(tx)
        .await
}

/// TS `applyAgentPicks` — 게시 tx 안에서 판정하고 쓴다. `Err(Rejection)` 이면 호출자가 롤백한다.
pub async fn apply(
    tx: &mut sqlx::PgConnection,
    channel: &str,
    root: &str,
    actor: &str,
    picks: &[Pick],
    notified: &HashSet<String>,
) -> sqlx::Result<Result<Vec<Change>, Rejection>> {
    // 자격 줄을 고른 것은 먼저 따로 판정하고 쓴다 — 남은 모델 축만 아래 판정을 지난다.
    let mut resolved = Vec::with_capacity(picks.len());
    for p in picks {
        if let Some(r) = target_verdict(actor, notified, p) {
            return Ok(Err(r));
        }
        if let Some(credential) = p.credential_id.as_deref() {
            // 자격은 모델 축과 따로 판정하고 쓴다. 첫 지정뿐이라 스레드 상한(모델 바꿈 횟수)에는 세지 않는다.
            if let Err(d) = super::agent_exec_credential::agent_pick(
                &mut *tx,
                channel,
                root,
                actor,
                &p.agent_id,
                credential,
            )
            .await?
            {
                return Ok(Err(reject(d.status(), d.code(), d.message())));
            }
            if p.credential_only() {
                continue;
            }
        }
        resolved.push(Pick {
            credential_id: None,
            ..p.clone()
        });
    }
    let picks = &resolved[..];
    for p in picks {
        if !p.clearing() {
            let raw: Option<Option<Value>> = sqlx::query_scalar(PICKABLE_SQL)
                .bind(&p.agent_id)
                .fetch_optional(&mut *tx)
                .await?;
            let list = read_pickable(raw.flatten().as_ref());
            if let Some(r) = pickable_verdict(&list, p) {
                return Ok(Err(r));
            }
        }
        if p.harness.is_some() {
            let allowed: Vec<String> = sqlx::query_scalar(HARNESSES_SQL)
                .bind(&p.agent_id)
                .fetch_all(&mut *tx)
                .await?;
            if let Some(r) = harness_verdict(p.harness.as_deref(), &allowed) {
                return Ok(Err(r));
            }
        }
        let row = existing(&mut *tx, root, &p.agent_id).await?;
        if let Some(r) = pinned_verdict(row.as_ref()) {
            return Ok(Err(r));
        }
    }
    let mut effective = Vec::new();
    for p in picks {
        let row = existing(&mut *tx, root, &p.agent_id).await?;
        if is_effective(p, row.as_ref()) {
            effective.push(p);
        }
    }
    if effective.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    let used: Option<i32> = sqlx::query_scalar(COUNT_SQL)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(r) = limit_verdict(used.unwrap_or(0), effective.len()) {
        return Ok(Err(r));
    }
    sqlx::query(COUNT_UP_SQL)
        .bind(root)
        .bind(i32::try_from(effective.len()).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
    let mut changes = Vec::new();
    for p in effective {
        if p.clearing() {
            let n = sqlx::query(CLEAR_AGENT_SQL)
                .bind(root)
                .bind(&p.agent_id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            if n == 0 {
                return Ok(Err(human_pinned()));
            }
            changes.push((p.agent_id.clone(), None, None));
            continue;
        }
        // TS `setThreadAgentModel(…, setByKind: 'agent')` — 루트·에이전트 판정 뒤 에이전트 행만 덮는다.
        let is_root: Option<i32> = sqlx::query_scalar(ROOT_SQL)
            .bind(root)
            .bind(channel)
            .fetch_optional(&mut *tx)
            .await?;
        let agent: Option<(String, Option<String>)> = sqlx::query_as(AGENT_SQL)
            .bind(&p.agent_id)
            .fetch_optional(&mut *tx)
            .await?;
        let harness = match (is_root, agent) {
            (Some(_), Some((kind, h))) if kind == "agent" => p
                .harness
                .clone()
                .or(h)
                .unwrap_or_else(|| "claude-code".into()),
            _ => {
                return Ok(Err(reject(
                    403,
                    "not_called",
                    "그 대상에는 모델을 정할 수 없다",
                )));
            }
        };
        let n = sqlx::query(UPSERT_AGENT_SQL)
            .bind(root)
            .bind(&p.agent_id)
            .bind(&harness)
            .bind(&p.model)
            .bind(&p.effort)
            .bind(actor)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n == 0 {
            return Ok(Err(human_pinned()));
        }
        changes.push((
            p.agent_id.clone(),
            Some((p.model.clone(), p.effort.clone())),
            p.harness.clone(),
        ));
    }
    Ok(Ok(changes))
}

/// `message.post`·`agent.call` 의 TS `beforeCommit: applyAgentPicks(…)` — 글과 같은 tx 에서 고르기를 판정·쓴다.
/// 루트는 `threadRootId ?? 새 글 id`. 바뀐 줄은 [`AgentPicks::changes`] 로 꺼내 커밋 뒤 시스템 줄·이벤트를 낸다.
#[derive(Debug)]
pub(crate) struct AgentPicks {
    pub(crate) channel: String,
    pub(crate) root: Option<String>,
    pub(crate) actor: String,
    pub(crate) picks: Vec<Pick>,
    /// `notified` 에 더할 계정 — 자기 조각은 넘겨받는 담당(TS `[...ctx.notified, ...delegates]`).
    pub(crate) also_notified: Vec<String>,
    done: std::sync::Mutex<Option<(String, Vec<Change>)>>,
}

impl AgentPicks {
    pub(crate) fn new(channel: &str, root: Option<&str>, actor: &str, picks: Vec<Pick>) -> Self {
        Self {
            channel: channel.to_owned(),
            root: root.map(str::to_owned),
            actor: actor.to_owned(),
            picks,
            also_notified: Vec::new(),
            done: std::sync::Mutex::new(None),
        }
    }

    /// 자기 조각 — 넘겨받는 담당도 부른 것으로 센다.
    pub(crate) fn also_notify(mut self, ids: &[String]) -> Self {
        self.also_notified = ids.to_vec();
        self
    }

    /// 쓴 스레드 루트와 바뀐 줄(훅이 지났을 때만).
    pub(crate) fn changes(&self) -> Option<(String, Vec<Change>)> {
        self.done.lock().ok()?.clone()
    }
}

impl crate::core::msg_post::BeforeCommit for AgentPicks {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        notified: &'a HashSet<String>,
    ) -> crate::core::msg_post::BeforeCommitFuture<'a> {
        Box::pin(async move {
            let root = self.root.clone().unwrap_or_else(|| message_id.to_owned());
            let merged: HashSet<String>;
            let notified = if self.also_notified.is_empty() {
                notified
            } else {
                merged = notified
                    .iter()
                    .chain(self.also_notified.iter())
                    .cloned()
                    .collect();
                &merged
            };
            match apply(tx, &self.channel, &root, &self.actor, &self.picks, notified).await? {
                Err(r) => Ok(Some(r)),
                Ok(changes) => {
                    if let Ok(mut g) = self.done.lock() {
                        *g = Some((root, changes));
                    }
                    Ok(None)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn pick(m: Option<&str>, e: Option<&str>) -> Pick {
        Pick {
            agent_id: B.into(),
            model: m.map(Into::into),
            effort: e.map(Into::into),
            credential_id: None,
            harness: None,
        }
    }
    fn code(r: Option<Rejection>) -> Option<(u16, String)> {
        r.map(|r| (r.status, r.code))
    }

    #[test]
    fn hook_has_no_changes_until_run() {
        let h = AgentPicks::new(A, None, A, vec![pick(Some("opus"), None)]);
        assert!(h.changes().is_none());
        assert!(h.root.is_none());
        assert!(AGENT_MODEL_PICKS_PRIVILEGES.contains(&("account.handle", "SELECT")));
        let _: &dyn crate::core::msg_post::BeforeCommit = &h;
    }

    #[test]
    fn read_pickable_drops_bad_rows() {
        let v = json!([{ "model": "opus", "efforts": ["high", 1] }, { "model": "" }, 3, { "model": "s" }]);
        let got = read_pickable(Some(&v));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].efforts, vec!["high".to_owned()]);
        assert!(got[1].efforts.is_empty());
        assert!(read_pickable(Some(&json!({}))).is_empty());
        assert!(read_pickable(None).is_empty());
    }

    #[test]
    fn target_order() {
        let mut n = HashSet::new();
        assert_eq!(
            code(target_verdict(B, &n, &pick(Some("x"), None))),
            Some((403, "self_pick".into()))
        );
        assert_eq!(
            code(target_verdict(A, &n, &pick(Some("x"), None))),
            Some((403, "not_called".into()))
        );
        n.insert(B.into());
        assert_eq!(
            code(target_verdict(A, &n, &pick(Some("-x"), None))),
            Some((400, "bad_model_value".into()))
        );
        assert!(target_verdict(A, &n, &pick(Some("x"), Some("high"))).is_none());
        assert!(target_verdict(A, &n, &pick(None, None)).is_none());
    }

    #[test]
    fn pickable_combos() {
        let list = read_pickable(Some(
            &json!([{ "model": "opus", "efforts": ["high"] }, { "model": "s" }]),
        ));
        let np = |m, e| code(pickable_verdict(&list, &pick(m, e)));
        assert!(np(None, None).is_none());
        assert!(np(Some("opus"), None).is_none());
        assert!(np(Some("opus"), Some("high")).is_none());
        assert_eq!(
            np(Some("opus"), Some("low")),
            Some((403, "not_pickable".into()))
        );
        assert_eq!(
            np(Some("s"), Some("low")),
            Some((403, "not_pickable".into()))
        );
        assert_eq!(np(None, Some("high")), Some((403, "not_pickable".into())));
        assert_eq!(np(Some("x"), None), Some((403, "not_pickable".into())));
        assert_eq!(
            code(pickable_verdict(&[], &pick(Some("opus"), None))),
            Some((403, "not_pickable".into()))
        );
        let r = pickable_verdict(&list, &pick(Some("x"), None)).unwrap();
        assert_eq!(r.message, "허용 목록에 없는 모델이다(opus·s)");
    }

    #[test]
    fn pinned_effective_limit() {
        let human: Existing = ("human".into(), Some("opus".into()), None, None);
        let agent: Existing = ("agent".into(), Some("opus".into()), None, None);
        assert_eq!(
            code(pinned_verdict(Some(&human))),
            Some((409, "human_pinned".into()))
        );
        assert!(pinned_verdict(Some(&agent)).is_none());
        assert!(pinned_verdict(None).is_none());
        assert!(!is_effective(&pick(None, None), None));
        assert!(is_effective(&pick(None, None), Some(&agent)));
        assert!(!is_effective(&pick(Some("opus"), None), Some(&agent)));
        assert!(is_effective(
            &pick(Some("opus"), Some("high")),
            Some(&agent)
        ));
        assert!(is_effective(&pick(Some("opus"), None), None));
        assert!(limit_verdict(0, 3).is_none());
        assert!(limit_verdict(2, 1).is_none());
        assert_eq!(
            code(limit_verdict(2, 2)),
            Some((429, "model_change_limit".into()))
        );
    }

    #[test]
    fn credential_only_pick_is_not_a_clear() {
        // 자격만 고른 줄은 풀기도 아니고 모델 축도 아니다 — 모델 지정을 건드리지 않는다.
        let mut c = pick(None, None);
        c.credential_id = Some(A.into());
        assert!(!c.clearing() && c.credential_only());
        c.model = Some("opus".into());
        assert!(!c.credential_only());
        // 걷어 낸 조합 칸은 더 읽지도 쓰지도 않는다.
        assert!(!UPSERT_AGENT_SQL.contains("combo_id") && !EXISTING_SQL.contains("combo_id"));
    }

    #[test]
    fn harness_only_pick_is_not_a_clear() {
        // security r3 — 하네스만 준 줄을 풀기로 읽으면 에이전트 고정을 지운다.
        let mut h = pick(None, None);
        h.harness = Some("codex".into());
        assert!(!h.clearing() && h.harness_only());
        // H2 r5 — 주인이 고르기를 켜지 않았으면(빈 목록) 하네스만 고르기도 막는다. 켰으면 모델 목록은 보지 않는다.
        assert_eq!(
            code(pickable_verdict(&[], &h)),
            Some((403, "not_pickable".into()))
        );
        let some = vec![Entry {
            model: "opus".into(),
            efforts: Vec::new(),
        }];
        assert!(pickable_verdict(&some, &h).is_none());
        // 지운 줄(CLEAR)이 아니라 쓰는 줄이다: 행이 없으면 바뀜, 같은 하네스·같은 모델이면 안 바뀜, 하네스가 다르면 바뀜.
        assert!(is_effective(&h, None));
        let same: Existing = ("agent".into(), None, None, Some("codex".into()));
        let other: Existing = ("agent".into(), None, None, Some("claude-code".into()));
        assert!(!is_effective(&h, Some(&same)));
        assert!(is_effective(&h, Some(&other)));
        // 하네스를 안 고른 줄은 행 하네스와 견주지 않는다(지금처럼).
        assert!(!is_effective(&pick(None, None), None));
        h.model = Some("o".into());
        assert!(!h.harness_only());
    }

    #[test]
    fn harness_pick_only_within_allowed() {
        let allowed = vec!["claude-code".to_owned(), "codex".to_owned()];
        assert!(harness_verdict(None, &allowed).is_none());
        assert!(harness_verdict(Some("codex"), &allowed).is_none());
        assert_eq!(
            code(harness_verdict(Some("opencode"), &allowed)),
            Some((403, "harness_not_allowed".into()))
        );
        assert!(harness_name_ok("claude-code") && !harness_name_ok("../x") && !harness_name_ok(""));
    }
}
