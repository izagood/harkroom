//! 일 배정(`inbox.poll` 의 에이전트 줄)에 싣는 두 칸 — 이 부름을 시킨 사람과, 이 스레드가 소유자 아닌 사람에게 불린 적이 있는가.
//! 여기서는 실어 나르기만 한다 — 이 값으로 판정하는 곳은 [`super::owner_memory`](기본 꺼짐) 하나다.
//!
//! - [`PRINCIPAL_FIELD`]: 임대를 발급할 때와 **같은 계산**([`principals`])으로 읽는다: 지금 값(골든 `turn_lease_cause`)이고, 시킨 사람
//!   잇기 스위치가 켜진 갈래는 새 값이다. 정하지 못하면 `null` 이고 「모름」이라는 뜻이다 — 소유자로 읽지 않는다.
//! - [`OTHERS_FIELD`]: 이 에이전트가 이 스레드에서 소유자가 아닌 사람의 부름으로 턴을 돈 적이 있는가. 시킨 사람을 적어 둔 임대로
//!   정하고, 적혀 있지 않은 턴이 하나라도 있으면(시킨 사람이 빈 임대, 또는 첫 임대보다 앞선 이 에이전트의 글) 스레드에 소유자가
//!   아닌 사람(또는 소유자가 다른 에이전트)의 글이 하나라도 있는가로 넓게 잡는다. 내 카드(또는 내가 그것으로 깬 카드)에 소유자가 아닌 사람이 답한 것도 센다. 지금 온 부름은 세지 않는다 — 그것은 [`PRINCIPAL_FIELD`] 가 말한다.
//! - 못 읽으면 두 칸을 **싣지 않는다**(폴은 그대로 답한다). 칸이 없는 것도 받는 쪽에는 「모름」이다.
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 시킨 사람 계정 id(또는 `null` = 모름). 러너 `mention_target` 이 같은 글자로 읽는다.
pub const PRINCIPAL_FIELD: &str = "principalAccountId";
/// 소유자가 아닌 사람에게 불린 적이 있는 스레드인가. 러너 `mention_target` 이 같은 글자로 읽는다.
pub const OTHERS_FIELD: &str = "threadCalledByOthers";

/// 글마다 지금 값. `$1` 에이전트 · `$2` 글 id 들. 시각 하한은 두지 않는다 — 오래된 부름도 시킨 사람은 같다.
/// `carried` 면 시킨 사람 잇기의 갈래와 새 값(`principal_shadow::shadow_sql`)도 같이 읽는다.
fn build_principal_sql(carried: bool) -> String {
    let cause = super::wake_cause::swap(
        super::channels::frag("turn_lease_cause"),
        super::wake_cause::LEASE_CAUSE_SWAPS,
    )
    .replace("$2::uuid", "x.id")
    .replace("$3::timestamptz", "'-infinity'::timestamptz");
    let (cols, join) = if carried {
        let shadow = super::principal_shadow::shadow_sql().replace("$2::uuid", "x.id");
        (
            "s.found, s.branch, s.id",
            format!(" left join lateral (select n.*, true as found from ({shadow}) n) s on true"),
        )
    } else {
        ("null::bool, null::text, null::text", String::new())
    };
    format!(
        "select x.id::text, c.\"principalId\"::text, {cols} \
           from unnest($2::uuid[]) as x(id) cross join lateral ({cause}) c{join}"
    )
}

fn principal_sql(carried: bool) -> &'static str {
    static NOW: OnceLock<String> = OnceLock::new();
    static CARRIED: OnceLock<String> = OnceLock::new();
    if carried { &CARRIED } else { &NOW }.get_or_init(|| build_principal_sql(carried))
}

/// 글마다 그 글로 낼 임대에 적힐 시킨 사람(`None` = 모름) — 임대 발급과 같은 계산이다(지금 값, 시킨 사람 잇기가 켜진 갈래는 새 값).
/// 깨움이 없는 글은 빠진다. 새 값만 못 읽으면 발급처럼 모름이다.
pub async fn principals(
    pool: &PgPool,
    agent: &str,
    messages: &[String],
) -> sqlx::Result<HashMap<String, Option<String>>> {
    use super::principal_shadow::{Apply, Decided, Decision, effective, ready, resolve};
    type Row = (
        String,
        Option<String>,
        Option<bool>,
        Option<String>,
        Option<String>,
    );
    let apply = Apply::for_agent(agent);
    let carried = ready() && apply.any();
    let read = async |carried: bool| {
        sqlx::query_as::<_, Row>(principal_sql(carried))
            .bind(agent)
            .bind(messages)
            .fetch_all(pool)
            .await
    };
    let rows = match read(carried).await {
        Err(e) if carried => {
            eprintln!(
                "front: carried principal read failed — treated as unknown ({})",
                crate::db_trace::kind(&e)
            );
            read(false).await?
        }
        r => r?,
    };
    Ok(rows
        .into_iter()
        .map(|(id, current, found, branch, computed)| {
            let current = current.as_deref();
            let decided = match (carried, found) {
                (false, _) => Decided::Off,
                (true, Some(true)) => {
                    let (branch, value) = resolve(branch.as_deref(), computed, current);
                    Decided::Known(Decision { branch, value })
                }
                (true, _) => Decided::Failed,
            };
            (id, effective(&decided, apply, current))
        })
        .collect())
}

/// 글 하나의 지금 값 — 임대를 낼 때와 같은 문장이다. 줄이 없거나 빈 칸이면 `None`(모름).
pub async fn principal_of(
    pool: &PgPool,
    agent: &str,
    message: &str,
) -> sqlx::Result<Option<String>> {
    Ok(
        sqlx::query_as::<_, (String, Option<String>)>(principal_sql())
            .bind(agent)
            .bind([message.to_owned()].as_slice())
            .fetch_optional(pool)
            .await?
            .and_then(|r| r.1),
    )
}

/// 에이전트 `agent` 가 스레드 `root` 에서 소유자(`owner`) 아닌 사람에게 불린 적이 있는가 — [`OTHERS_FIELD`] 의 SQL 식.
/// 인자는 모두 SQL 식(자리표·칸 이름)이다 — 값을 끼우지 않는다. 안쪽 별칭(`ol`·`op`·`oh`·`oha`·`ohc`·`oc`·`oca`)은 부르는 문장의 별칭과 겹치면 안 된다.
pub fn others_expr(agent: &str, root: &str, owner: &str) -> String {
    format!(
        "(exists (select 1 from secret_turn_lease ol \
                 where ol.agent_id = {agent} and ol.thread_root_id = {root} \
                   and ol.principal_account_id is not null and ol.principal_account_id is distinct from {owner}) \
        or exists (select 1 from message oc join account oca on oca.id::text = oc.meta->'ask'->>'answeredBy' and oca.kind = 'human' \
                    where (oc.thread_root_id = {root} or oc.id = {root}) and oc.meta ? 'ask' \
                      and oca.id is distinct from {owner} \
                      and (oc.author_id = {agent} or exists (select 1 from secret_turn_lease ol \
                             where ol.agent_id = {agent} and ol.cause_message_id = oc.id))) \
        or ((exists (select 1 from secret_turn_lease ol \
                      where ol.agent_id = {agent} and ol.thread_root_id = {root} and ol.principal_account_id is null) \
             or exists (select 1 from message op \
                         where op.thread_root_id = {root} and op.author_id = {agent} and op.kind = 'user' \
                           and op.created_at < coalesce((select min(ol.created_at) from secret_turn_lease ol \
                                 where ol.agent_id = {agent} and ol.thread_root_id = {root}), 'infinity'::timestamptz))) \
            and {said}))",
        said = others_said_expr(agent, root, owner)
    )
}

/// 스레드 `root` 에 소유자(`owner`)가 아닌 사람, 또는 소유자가 다른 에이전트의 글이 있는가(SQL 식). 인자 규칙은 [`others_expr`] 와 같다.
pub fn others_said_expr(agent: &str, root: &str, owner: &str) -> String {
    format!(
        "exists (select 1 from message oh join account oha on oha.id = oh.author_id \
                  left join agent_config ohc on ohc.account_id = oha.id \
                  where (oh.thread_root_id = {root} or oh.id = {root}) and oh.kind = 'user' \
                    and oh.author_id <> {agent} \
                    and (case when oha.kind = 'human' then oha.id else ohc.owner_account_id end) is distinct from {owner})"
    )
}

/// 스레드마다 [`OTHERS_FIELD`] 값. `$1` 에이전트 · `$2` 스레드 머리 id 들.
pub fn others_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select t.root::text, {} from unnest($2::uuid[]) as t(root) \
             cross join (select (select c.owner_account_id from agent_config c where c.account_id = $1::uuid) as id) o",
            others_expr("$1::uuid", "t.root", "o.id")
        )
    })
}

/// 한 폴의 글·스레드에 대해 읽은 값.
#[derive(Debug, Default)]
pub struct Assigned {
    principals: HashMap<String, Option<String>>,
    others: HashMap<String, bool>,
}

impl Assigned {
    /// 그 글의 시킨 사람. 바깥 `None` 은 읽지 못함, 안쪽 `None` 은 「모름」이다.
    pub fn principal(&self, message_id: &str) -> Option<Option<&str>> {
        self.principals.get(message_id).map(Option::as_deref)
    }

    /// 줄 하나(JSON 객체 글자)의 끝에 두 칸을 붙인다. 읽지 못한 값의 칸은 붙이지 않는다.
    pub fn append(&self, entry: String, message_id: &str, root: &str) -> String {
        let mut out = entry;
        if let Some(p) = self.principals.get(message_id) {
            let v = serde_json::Value::from(p.clone()).to_string();
            out = super::inbox_list::append_key(out, PRINCIPAL_FIELD, &v);
        }
        if let Some(b) = self.others.get(root) {
            out = super::inbox_list::append_key(out, OTHERS_FIELD, &b.to_string());
        }
        out
    }
}

/// 에이전트 `agent` 의 폴에 실을 값을 읽는다. 두 물음은 따로 실패한다 — 하나를 못 읽어도 다른 칸은 싣는다.
pub async fn read(pool: &PgPool, agent: &str, messages: &[String], roots: &[String]) -> Assigned {
    let uniq = |v: &[String]| {
        let mut v = v.to_vec();
        v.sort();
        v.dedup();
        v
    };
    let (messages, roots) = (uniq(messages), uniq(roots));
    let (principals, others) = tokio::join!(
        principals(pool, agent, &messages),
        sqlx::query_as::<_, (String, bool)>(others_sql())
            .bind(agent)
            .bind(&roots)
            .fetch_all(pool),
    );
    Assigned {
        principals: kept("principal", principals.map(|m| m.into_iter().collect())),
        others: kept("thread callers", others),
    }
}

fn kept<T>(what: &str, r: sqlx::Result<Vec<(String, T)>>) -> HashMap<String, T> {
    match r {
        Ok(rows) => rows.into_iter().collect(),
        Err(e) => {
            eprintln!(
                "front: inbox.poll {what} read failed — sent without it ({})",
                crate::db_trace::kind(&e)
            );
            HashMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_is_read_with_the_lease_statements() {
        for carried in [false, true] {
            let s = principal_sql(carried);
            assert!(s.contains("i.message_id = x.id"));
            assert!(!s.contains("$3") && !s.contains("$2::uuid)"), "{s}");
            // 새 값은 스위치가 켜졌을 때의 문장에만 있다.
            assert_eq!(s.contains("shadow_principal"), carried);
        }
        assert!(!others_sql().contains("shadow_principal"));
    }

    #[test]
    fn unknown_is_null_and_unread_is_absent() {
        let a = Assigned {
            principals: HashMap::from([("m1".into(), Some("u1".into())), ("m2".into(), None)]),
            others: HashMap::from([("t1".into(), true)]),
        };
        assert_eq!(
            a.append("{\"id\":1}".into(), "m1", "t1"),
            "{\"id\":1,\"principalAccountId\":\"u1\",\"threadCalledByOthers\":true}"
        );
        assert_eq!(
            a.append("{\"id\":1}".into(), "m2", "t2"),
            "{\"id\":1,\"principalAccountId\":null}"
        );
        assert_eq!(a.append("{\"id\":1}".into(), "m3", "t2"), "{\"id\":1}");
    }
}
