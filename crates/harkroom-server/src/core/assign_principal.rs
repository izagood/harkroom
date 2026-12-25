//! 일 배정(`inbox.poll` 의 에이전트 줄)에 싣는 두 칸 — 이 부름을 시킨 사람과, 이 스레드가 소유자 아닌 사람에게 불린 적이 있는가.
//! **실어 나르기만 한다** — 서버의 어떤 판정도 이 모듈의 값을 읽지 않는다.
//!
//! - [`PRINCIPAL_FIELD`]: 임대를 발급할 때와 **같은 문장**(골든 `turn_lease_cause`)으로 읽은 지금 값이다. 그림자 칸
//!   (`shadow_principal_id`)은 읽지 않는다. 정하지 못하면 `null` 이고 「모름」이라는 뜻이다 — 소유자로 읽지 않는다.
//! - [`OTHERS_FIELD`]: 이 에이전트가 이 스레드에서 소유자가 아닌 사람의 부름으로 턴을 돈 적이 있는가. 시킨 사람을 적어 둔 임대로
//!   정하고, 적혀 있지 않은 턴이 하나라도 있으면(시킨 사람이 빈 임대, 또는 첫 임대보다 앞선 이 에이전트의 글) 스레드에 소유자가
//!   아닌 사람의 글이 하나라도 있는가로 넓게 잡는다. 지금 온 부름은 세지 않는다 — 그것은 [`PRINCIPAL_FIELD`] 가 말한다.
//! - 못 읽으면 두 칸을 **싣지 않는다**(폴은 그대로 답한다). 칸이 없는 것도 받는 쪽에는 「모름」이다.
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 시킨 사람 계정 id(또는 `null` = 모름). 러너 `mention_target` 이 같은 글자로 읽는다.
pub const PRINCIPAL_FIELD: &str = "principalAccountId";
/// 소유자가 아닌 사람에게 불린 적이 있는 스레드인가. 러너 `mention_target` 이 같은 글자로 읽는다.
pub const OTHERS_FIELD: &str = "threadCalledByOthers";

/// 글마다 지금 값. `$1` 에이전트 · `$2` 글 id 들. 시각 하한은 두지 않는다 — 오래된 부름도 시킨 사람은 같다.
fn principal_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let cause = super::wake_cause::swap(
            super::channels::frag("turn_lease_cause"),
            super::wake_cause::LEASE_CAUSE_SWAPS,
        )
        .replace("$2::uuid", "x.id")
        .replace("$3::timestamptz", "'-infinity'::timestamptz");
        format!(
            "select x.id::text, c.\"principalId\"::text \
               from unnest($2::uuid[]) as x(id) cross join lateral ({cause}) c"
        )
    })
}

/// 스레드마다 [`OTHERS_FIELD`] 값. `$1` 에이전트 · `$2` 스레드 머리 id 들.
pub const OTHERS_SQL: &str = "select t.root::text, \
        exists (select 1 from secret_turn_lease l \
                 where l.agent_id = $1::uuid and l.thread_root_id = t.root \
                   and l.principal_account_id is not null and l.principal_account_id is distinct from o.id) \
        or ((exists (select 1 from secret_turn_lease l \
                      where l.agent_id = $1::uuid and l.thread_root_id = t.root and l.principal_account_id is null) \
             or exists (select 1 from message p \
                         where p.thread_root_id = t.root and p.author_id = $1::uuid and p.kind = 'user' \
                           and p.created_at < coalesce((select min(l.created_at) from secret_turn_lease l \
                                 where l.agent_id = $1::uuid and l.thread_root_id = t.root), 'infinity'::timestamptz))) \
            and exists (select 1 from message h join account ha on ha.id = h.author_id and ha.kind = 'human' \
                         where (h.thread_root_id = t.root or h.id = t.root) and h.kind = 'user' \
                           and h.author_id is distinct from o.id)) \
   from unnest($2::uuid[]) as t(root) \
   cross join (select (select c.owner_account_id from agent_config c where c.account_id = $1::uuid) as id) o";

/// 한 폴의 글·스레드에 대해 읽은 값.
#[derive(Debug, Default)]
pub struct Assigned {
    principals: HashMap<String, Option<String>>,
    others: HashMap<String, bool>,
}

impl Assigned {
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
        sqlx::query_as::<_, (String, Option<String>)>(principal_sql())
            .bind(agent)
            .bind(&messages)
            .fetch_all(pool),
        sqlx::query_as::<_, (String, bool)>(OTHERS_SQL)
            .bind(agent)
            .bind(&roots)
            .fetch_all(pool),
    );
    Assigned {
        principals: kept("principal", principals),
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
    fn principal_is_read_with_the_lease_statement_and_never_from_the_shadow_column() {
        let s = principal_sql();
        assert!(s.contains("i.message_id = x.id"));
        assert!(!s.contains("$3"), "{s}");
        assert!(!s.contains("shadow_principal") && !OTHERS_SQL.contains("shadow_principal"));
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
