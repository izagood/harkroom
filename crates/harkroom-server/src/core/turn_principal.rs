//! 턴 맥락을 시킨 사람별로 가른다 — 스위치 `HARKROOM_TURN_PRINCIPAL`([`super::switches::TURN_PRINCIPAL`], 기본 꺼짐).
//!
//! 켜면 한 스레드에 여러 사람이 일을 시켰을 때 층마다 이렇게 갈린다.
//! - 사람 말·결정 장부·요지판: 같은 사람의 것만 본문에, 나머지는 「참고」 구획에.
//! - 인계 칸·최근 창: 「참고」로 싣고 쓴 턴의 시킨 사람을 같이 적는다.
//! - 스레드 메모·작업 사실: 다른 사람 일의 것은 뺀다. 메모는 (에이전트, 스레드, 시킨 사람)마다 따로 둔다.
//! - 쓰기: 소유자 아닌 사람이 시킨 턴은 소유자 쪽 메모·장부 줄·요지판 줄·인계 칸을 덮거나 뒤집지 못한다.
//! - 시킨 사람을 모르는 턴: 읽기는 예전 그대로, 쓰기는 소유자 쪽 것을 덮지 않고 따로 둔다.
//!
//! 시킨 사람은 서버가 원인 글에서 정한다([`side`]) — 부르는 쪽이 준 이름은 받지 않는다. 읽지 못하면 오류이고, 부르는 쪽은 닫는다.
use super::principal_read::{Asker, Unknown, asker};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::HashMap;

/// 소유자 쪽 것을 덮으려 한 쓰기의 거절 코드.
pub const CODE: &str = "other_asker";
/// 폴 줄의 칸 — `owner` · `unknown` · 시킨 사람 계정 id. 러너 `mention_target` 이 같은 글자로 읽는다. 꺼져 있으면 칸이 없다.
pub const ASKER_FIELD: &str = "contextAsker";
/// 시킨 사람을 모르는 턴의 메모 열쇠·표지.
pub const UNKNOWN: &str = "unknown";

/// 이 턴이 누구 쪽인가.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Side {
    /// 스위치가 꺼졌다 — 예전 그대로.
    #[default]
    Off,
    Owner(String),
    /// 소유자가 아닌 사람들(보통 하나, 정렬).
    Others(Vec<String>),
    /// 모름. 소유자는 그 사람 것을 덮지 않으려고 든다(못 정하면 `None`).
    Unknown(Option<String>),
}

pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::TURN_PRINCIPAL, Some(agent)) == "on"
}

impl Side {
    /// 층을 가르는 턴인가(소유자·남). 모름은 읽기를 가르지 않는다.
    pub fn splits(&self) -> bool {
        matches!(self, Side::Owner(_) | Side::Others(_))
    }

    /// `principal` 이 이 턴을 시킨 사람과 같은가. 여럿이 시킨 턴은 아무와도 같지 않다. 가르지 않는 턴은 늘 참이다.
    pub fn same(&self, principal: Option<&str>) -> bool {
        match self {
            Side::Off | Side::Unknown(_) => true,
            Side::Owner(o) => principal == Some(o),
            Side::Others(v) => matches!(v.as_slice(), [one] if principal == Some(one)),
        }
    }

    /// 작업 사실 줄을 싣는가 — 소유자 턴은 다른 사람 것이 **확실한** 줄만 뺀다(옛 글에는 시킨 사람이 없다).
    fn keeps_fact(&self, principal: Option<&str>) -> bool {
        self.same(principal) || (matches!(self, Side::Owner(_)) && principal.is_none())
    }

    /// 근거의 주체가 `principal` 인 줄을 이 턴이 뒤집어도 되는가.
    pub fn may_replace(&self, principal: Option<&str>) -> bool {
        match self {
            Side::Off | Side::Owner(_) => true,
            Side::Others(_) => self.same(principal),
            Side::Unknown(owner) => {
                principal.is_some() && owner.is_some() && principal != owner.as_deref()
            }
        }
    }

    /// 저장할 표지 — 소유자·남은 계정 id(여럿이면 `,` 로), 모름은 [`UNKNOWN`]. 꺼졌으면 `None`.
    pub fn label(&self) -> Option<String> {
        match self {
            Side::Off => None,
            Side::Owner(o) => Some(o.clone()),
            Side::Others(v) => Some(v.join(",")),
            Side::Unknown(_) => Some(UNKNOWN.to_owned()),
        }
    }

    /// 메모를 따로 두는 열쇠 — 소유자·꺼짐은 `None`(예전 표).
    pub fn note_key(&self) -> Option<String> {
        match self {
            Side::Off | Side::Owner(_) => None,
            _ => self.label(),
        }
    }

    /// 인계 칸을 이 턴이 바꿔도 되는가. `mark` 는 그 칸을 쓴 턴의 표지(없으면 옛 글), `unmarked` 는 [`unmarked_open`].
    pub fn may_edit_handoff(&self, mark: Option<&str>, unmarked: bool) -> bool {
        match self {
            Side::Off | Side::Owner(_) => true,
            Side::Others(_) => mark.is_some() && mark == self.label().as_deref(),
            Side::Unknown(_) => mark.map_or(unmarked, |m| m == UNKNOWN),
        }
    }
}

/// 이 턴의 쪽. 꺼졌으면 [`Side::Off`]. 임대가 아직 없으면 임대를 낼 때와 같은 문장으로 원인 글에서 정한다.
pub async fn side(pool: &PgPool, agent: &str, cause: Option<&str>) -> sqlx::Result<Side> {
    if !on(agent) {
        return Ok(Side::Off);
    }
    let owner: Option<String> = sqlx::query_scalar::<_, Option<String>>(
        "select owner_account_id::text from agent_config where account_id = $1::uuid",
    )
    .bind(agent)
    .fetch_optional(pool)
    .await?
    .flatten();
    let who = match (asker(pool, agent, cause).await?, cause) {
        (Asker::Unknown(Unknown::NoLease), Some(c)) => {
            match super::assign_principal::principal_of(pool, agent, c).await? {
                None => Asker::Unknown(Unknown::Blank),
                p if p == owner => Asker::Owner,
                Some(p) => Asker::Others(vec![p]),
            }
        }
        (a, _) => a,
    };
    Ok(match (who, owner) {
        (Asker::Owner, Some(o)) => Side::Owner(o),
        (Asker::Others(mut v), _) => {
            v.sort();
            v.dedup();
            Side::Others(v)
        }
        (_, owner) => Side::Unknown(owner),
    })
}

/// 소유자 아닌 사람도 이 에이전트에게 일을 시킨 스레드인가. 꺼졌으면 묻지 않고 거짓이다.
pub async fn shared(pool: &PgPool, agent: &str, root: &str, side: &Side) -> sqlx::Result<bool> {
    if matches!(side, Side::Off) {
        return Ok(false);
    }
    let roots = [root.to_owned()];
    Ok(!super::owner_memory::called_by_others(pool, agent, &roots)
        .await?
        .is_empty())
}

/// 표지 없는 옛 인계를 시킨 사람을 모르는 턴이 바꿔도 되는가 — 소유자만 일을 시킨 스레드에서만. 다른 턴은 이 값을 보지 않는다.
pub async fn unmarked_open(
    pool: &PgPool,
    agent: &str,
    root: &str,
    side: &Side,
) -> sqlx::Result<bool> {
    Ok(!matches!(side, Side::Unknown(_)) || !shared(pool, agent, root, side).await?)
}

/// 폴 줄에 실을 [`ASKER_FIELD`] 값(순수). 바깥 `None` 은 읽지 못함 — 러너가 서버 문서 없이는 띄우지 않게 남의 일로 적는다.
pub fn wire(principal: Option<Option<&str>>, owner: Option<&str>) -> String {
    match principal {
        None => "unread".to_owned(),
        Some(None) => UNKNOWN.to_owned(),
        Some(p) if p == owner => "owner".to_owned(),
        Some(Some(p)) => p.to_owned(),
    }
}

/// 글마다 시킨 사람(에이전트 글에 적힌 지금 값).
pub async fn principals(
    pool: &PgPool,
    ids: &[String],
) -> sqlx::Result<HashMap<String, Option<String>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(sqlx::query_as::<_, (String, Option<String>)>(
        "select id::text, principal_account_id::text from message where id = any($1::uuid[])",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect())
}

/// 층을 가르는 재료 — 이 턴의 쪽과 글마다 시킨 사람.
#[derive(Debug, Clone, Default)]
pub struct Split {
    pub side: Side,
    pub by_message: HashMap<String, Option<String>>,
}

impl Split {
    pub fn principal(&self, message: &str) -> Option<&str> {
        self.by_message.get(message).and_then(Option::as_deref)
    }

    /// 그 글이 이 턴과 같은 사람의 일에서 쓰였는가.
    pub fn same_message(&self, message: Option<&str>) -> bool {
        self.side.same(message.and_then(|m| self.principal(m)))
    }
}

/// 배열 칸 `key` 의 줄을 (같은 쪽, 참고)로 나눈 두 벌. 다른 칸은 그대로 둔다.
pub fn partition(read: &Value, key: &str, same: impl Fn(&Value) -> bool) -> (Value, Value) {
    let (mut a, mut b) = (read.clone(), read.clone());
    let rows = read
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let (mine, rest): (Vec<Value>, Vec<Value>) = rows.into_iter().partition(same);
    a[key] = Value::Array(mine);
    b[key] = Value::Array(rest);
    (a, b)
}

/// 살아 있는 임대의 (스레드, 시킨 사람). `$1` 에이전트.
const LIVE_SQL: &str = "select distinct l.thread_root_id::text, l.principal_account_id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.ended_at is null and l.expires_at > now() and l.thread_root_id is not null";

/// 작업 사실에서 다른 사람 일의 줄을 뺀다. 판정에 필요한 값을 못 읽으면 `None`(층을 뺀다).
pub async fn filter_work_facts(
    pool: &PgPool,
    agent: &str,
    side: &Side,
    mut facts: Value,
) -> Option<Value> {
    const BY_MESSAGE: &[&str] = &["delegatedIn", "delegatedOut", "cards", "wakes"];
    if !side.splits() {
        return Some(facts);
    }
    let id = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let ids: Vec<String> = BY_MESSAGE
        .iter()
        .filter_map(|k| facts.get(*k).and_then(Value::as_array))
        .flatten()
        .filter_map(|r| id(r, "messageId"))
        .collect();
    let by = principals(pool, &ids).await.ok()?;
    let live: Vec<(String, Option<String>)> = sqlx::query_as(LIVE_SQL)
        .bind(agent)
        .fetch_all(pool)
        .await
        .ok()?;
    for k in BY_MESSAGE {
        if let Some(rows) = facts.get_mut(*k).and_then(Value::as_array_mut) {
            rows.retain(|r| {
                let p = id(r, "messageId").and_then(|m| by.get(&m).cloned().flatten());
                side.keeps_fact(p.as_deref())
            });
        }
    }
    if let Some(rows) = facts.get_mut("turns").and_then(Value::as_array_mut) {
        rows.retain(|r| {
            let root = id(r, "threadRootId");
            let mut seen = live
                .iter()
                .filter(|l| Some(&l.0) == root.as_ref())
                .peekable();
            if seen.peek().is_none() {
                return side.keeps_fact(None);
            }
            seen.all(|l| side.keeps_fact(l.1.as_deref()))
        });
    }
    Some(facts)
}

/// 계획판 읽기 값의 인계 표지(`handoffFor`)를 이 턴에 맞춘다 — 같은 사람 것은 지우고, 남의 턴에서는 표지 없는 옛 글을 모름으로 적는다.
pub fn mark_handoffs(plan: &mut Value, side: &Side) {
    let Some(steps) = plan.pointer_mut("/doc/steps").and_then(Value::as_array_mut) else {
        return;
    };
    for o in steps.iter_mut().filter_map(Value::as_object_mut) {
        let mark = o
            .get("handoffFor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let own = match side {
            Side::Off => true,
            Side::Unknown(_) => false,
            _ => mark.is_some() && mark == side.label(),
        };
        if own {
            o.remove("handoffFor");
        } else if mark.is_none()
            && matches!(side, Side::Others(_))
            && o.get("handoff").is_some_and(Value::is_string)
        {
            o.insert("handoffFor".into(), Value::from(UNKNOWN));
        }
    }
}

/// 사람 말 id 가운데 이 턴이 처분해도 되는 것 — 말한 이(카드는 답한 이)로 본다.
pub async fn own_words(pool: &PgPool, side: &Side, ids: Vec<String>) -> sqlx::Result<Vec<String>> {
    if matches!(side, Side::Off | Side::Owner(_)) || ids.is_empty() {
        return Ok(ids);
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "select m.id::text, case when a.kind = 'human' then m.author_id::text else m.meta->'ask'->>'answeredBy' end \
           from message m join account a on a.id = m.author_id where m.id = any($1::uuid[])",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let who: HashMap<String, Option<String>> = rows.into_iter().collect();
    Ok(ids
        .into_iter()
        .filter(|i| side.may_replace(who.get(i).and_then(Option::as_deref)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn others(v: &[&str]) -> Side {
        Side::Others(v.iter().map(|s| (*s).to_owned()).collect())
    }

    #[test]
    fn same_person_is_judged_per_side() {
        let a = Side::Owner("a".into());
        assert!(a.same(Some("a")) && !a.same(Some("b")) && !a.same(None));
        let b = others(&["b"]);
        assert!(b.same(Some("b")) && !b.same(Some("a")) && !b.same(None));
        assert!(!others(&["b", "c"]).same(Some("b")));
        for s in [Side::Off, Side::Unknown(None)] {
            assert!(s.same(Some("a")) && s.same(None) && !s.splits());
        }
    }

    #[test]
    fn only_the_owner_replaces_the_owners_lines() {
        assert!(Side::Owner("a".into()).may_replace(Some("b")));
        assert!(!others(&["b"]).may_replace(Some("a")) && others(&["b"]).may_replace(Some("b")));
        let u = Side::Unknown(Some("a".into()));
        assert!(!u.may_replace(Some("a")) && !u.may_replace(None) && u.may_replace(Some("b")));
        assert!(!Side::Unknown(None).may_replace(Some("b")));
    }

    #[test]
    fn handoff_edits_follow_the_mark() {
        let b = others(&["b"]);
        assert!(b.may_edit_handoff(Some("b"), true));
        assert!(!b.may_edit_handoff(Some("a"), true) && !b.may_edit_handoff(None, true));
        let u = Side::Unknown(None);
        assert!(u.may_edit_handoff(None, true) && !u.may_edit_handoff(None, false));
        assert!(u.may_edit_handoff(Some(UNKNOWN), false) && !u.may_edit_handoff(Some("a"), true));
        assert!(Side::Owner("a".into()).may_edit_handoff(None, false));
    }

    #[test]
    fn wire_value_closes_when_unread() {
        assert_eq!(wire(None, Some("a")), "unread");
        assert_eq!(wire(Some(None), Some("a")), "unknown");
        assert_eq!(wire(Some(Some("a")), Some("a")), "owner");
        assert_eq!(wire(Some(Some("b")), Some("a")), "b");
        assert_eq!(wire(Some(Some("a")), None), "a");
    }

    #[test]
    fn handoff_marks_show_only_other_askers() {
        let plan = json!({"doc":{"steps":[
            {"id":"1","handoff":"x","handoffFor":"a"},{"id":"2","handoff":"y"},{"id":"3"}]}});
        let marks = |side: &Side| {
            let mut p = plan.clone();
            mark_handoffs(&mut p, side);
            (0..3)
                .map(|i| {
                    p["doc"]["steps"][i]["handoffFor"]
                        .as_str()
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(marks(&Side::Off), vec![None, None, None]);
        assert_eq!(marks(&Side::Owner("a".into())), vec![None, None, None]);
        assert_eq!(
            marks(&others(&["b"])),
            vec![Some("a".into()), Some("unknown".into()), None]
        );
    }
}
