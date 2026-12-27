//! 스레드 이어 가기(마이그 256 `thread_continuation`) — 앞 스레드 사슬 읽기와, 앞 스레드의 살아 있는 줄을 **참조로** 합치기.
//!
//! - 줄은 복사하지 않는다. 결정 장부·요지판 읽기가 사슬을 따라 앞 스레드를 같은 `render` 로 읽고(뒤집힌 줄·끝난 단계 줄·닫힌
//!   한 번짜리 줄은 그 스레드의 규칙대로 이미 빠진다) 줄마다 `fromThread`(그 줄이 사는 스레드 머리 id)를 붙여 앞에 놓는다.
//! - 사슬은 **같은 채널**의 지워지지 않은 스레드 머리만 따른다 — 읽는 계정의 가시성이 이 스레드와 같다. 장부 줄의 근거 채널
//!   가시성 검사(`hidden`)는 그대로 줄마다 한다.
//! - 깊이는 [`CHAIN_MAX`] 까지. 돌아오는 사슬(순환)도 그 깊이에서 끊기고 같은 스레드는 한 번만 센다.
//! - 표가 없거나 못 읽으면 사슬은 비어 있다(보조 층 — 이 스레드의 줄은 그대로 나간다).
//!
//! 쓰기(MCP `thread.continue`, [`answer`]) — 이음 줄을 **한 번** 적는다:
//! - 에이전트만. 두 스레드 모두 부른 계정이 보는 스레드 머리여야 하고([`super::plan_write::gate`]) **같은 채널**이어야 한다
//!   (`other_channel`) — 이음으로 새로 보이게 되는 글이 없다.
//! - 자기 자신(`invalid_request`)·앞 스레드의 사슬에 이미 이 스레드가 있는 경우(`cycle`)는 거절.
//! - 이미 이어져 있으면 바꾸지 않는다 — 같은 앞 스레드면 `already: true`, 다른 스레드면 `already_continued`(지금 값과 함께).
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use serde_json::{Value, json};
use sqlx::PgPool;

/// 쓰기 역할에 있어야 하는 권한 — homelab GRANT 와 같아야 한다.
pub const THREAD_CONTINUATION_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_continuation", "SELECT"),
    ("thread_continuation", "INSERT"),
];

const INSERT_SQL: &str = "insert into thread_continuation (root_id, from_root_id, created_by) \
     values ($1::uuid, $2::uuid, $3::uuid) on conflict (root_id) do nothing";
const CURRENT_SQL: &str =
    "select from_root_id::text from thread_continuation where root_id = $1::uuid";

/// 이음 줄 쓰기 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linked {
    /// 새로 적었다.
    New,
    /// 같은 앞 스레드로 이미 이어져 있다.
    Already,
    /// 다른 앞 스레드로 이미 이어져 있다(그 스레드 머리 id) — 바꾸지 않는다.
    Other(String),
}

/// 이음 줄 한 번 적기 — 검사(머리·가시성·같은 채널·순환)는 부르는 쪽 몫이다([`answer`]).
pub async fn link(w: &PgPool, me_id: &str, root: &str, from: &str) -> sqlx::Result<Linked> {
    let n = sqlx::query(INSERT_SQL)
        .bind(root)
        .bind(from)
        .bind(me_id)
        .execute(w)
        .await?
        .rows_affected();
    if n == 1 {
        return Ok(Linked::New);
    }
    let cur: String = sqlx::query_scalar(CURRENT_SQL)
        .bind(root)
        .fetch_one(w)
        .await?;
    Ok(if cur == from {
        Linked::Already
    } else {
        Linked::Other(cur)
    })
}

fn parse(args: &Value) -> Result<(String, String), (&'static str, String)> {
    let o = args
        .as_object()
        .ok_or(("invalid_request", "arguments must be an object".to_string()))?;
    let id = |k: &str| match o.get(k) {
        Some(Value::String(s)) if crate::core::channels::is_uuid(s) => Ok(s.to_lowercase()),
        _ => Err(("invalid_request", format!("{k} must be a uuid"))),
    };
    let (root, from) = (id("threadRootId")?, id("fromRootId")?);
    if root == from {
        return Err((
            "invalid_request",
            "a thread cannot continue from itself".into(),
        ));
    }
    Ok((root, from))
}

/// `thread.continue` 답. `write_pool` 이 없으면 `unavailable`(쓰기 역할 GRANT 가 없다).
pub async fn answer(
    read: &PgPool,
    write_pool: Option<&PgPool>,
    me: &Account,
    args: &Value,
) -> Option<String> {
    let (root, from) = match parse(args) {
        Ok(p) => p,
        Err((code, m)) => return Some(err(code, &m)),
    };
    if me.kind != "agent" {
        return Some(err(
            "agents_only",
            "thread.continue is called by agents; people continue a thread in the app",
        ));
    }
    let channel = match super::plan_write::gate(read, me, &root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    let from_channel = match super::plan_write::gate(read, me, &from).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    if channel != from_channel {
        return Some(err(
            "other_channel",
            "a thread continues only from a thread in the same channel",
        ));
    }
    if ancestors(read, &from).await.iter().any(|a| a == &root) {
        return Some(err("cycle", "that thread already continues from this one"));
    }
    let Some(w) = write_pool else {
        return Some(err(
            "unavailable",
            "thread continuation is not writable on this server (missing grants)",
        ));
    };
    Some(match link(w, &me.id, &root, &from).await {
        Err(_) => err("internal", "the write failed; it was not retried"),
        // 지금 값은 거절 옆에 따로 싣는다(거절 꼴은 [`err`] 와 같다).
        Ok(Linked::Other(cur)) => text_result(
            &json!({ "error": { "code": "already_continued",
                "message": "this thread already continues from another thread; it is not changed" },
                "fromRootId": cur })
            .to_string(),
        ),
        Ok(l) => text_result(
            &json!({ "ok": true, "threadRootId": root, "fromRootId": from,
                "already": l == Linked::Already, "channelId": channel })
            .to_string(),
        ),
    })
}

/// 따라 올라가는 앞 스레드 수 상한.
pub const CHAIN_MAX: i32 = 3;

const CHAIN_SQL: &str = "with recursive c(root, depth) as ( \
       select t.from_root_id, 1 from thread_continuation t where t.root_id = $1::uuid \
       union all \
       select t.from_root_id, c.depth + 1 from c join thread_continuation t on t.root_id = c.root \
       where c.depth < $2 \
     ) \
     select c.root::text, min(c.depth) from c \
     join message m on m.id = c.root and m.deleted_at is null and m.thread_root_id is null \
     join message me on me.id = $1::uuid and me.channel_id = m.channel_id \
     where c.root <> $1::uuid \
     group by c.root order by min(c.depth), c.root";

/// 앞 스레드 머리 id — 가까운 것부터. 없거나 못 읽으면 빈 목록.
pub async fn ancestors(read: &PgPool, root: &str) -> Vec<String> {
    sqlx::query_as::<_, (String, i32)>(CHAIN_SQL)
        .bind(root)
        .bind(CHAIN_MAX)
        .fetch_all(read)
        .await
        .map(|v| v.into_iter().map(|r| r.0).collect())
        .unwrap_or_default()
}

/// 이 스레드의 읽기 답(`own`, `{<key>: [...], omitted}`)에 앞 스레드들의 읽기 답을 합친다. `parents` 는 가까운 것부터
/// `(스레드 머리 id, 그 스레드의 읽기 답)`. 결과의 줄 차례는 먼 앞 스레드 → 가까운 앞 스레드 → 이 스레드(오래된 것부터)이고,
/// 상속 줄에는 `fromThread` 가 붙는다. 줄을 낸 앞 스레드가 있으면 `inherited: {threads, lines}` 를 싣는다.
pub fn merge(mut own: Value, key: &str, parents: &[(String, Value)]) -> Value {
    let mut lines: Vec<Value> = Vec::new();
    let mut threads: Vec<&str> = Vec::new();
    for (root, read) in parents.iter().rev() {
        let Some(rows) = read.get(key).and_then(Value::as_array) else {
            continue;
        };
        if rows.is_empty() {
            continue;
        }
        threads.push(root);
        for r in rows {
            let mut r = r.clone();
            if let Some(o) = r.as_object_mut() {
                o.insert("fromThread".into(), json!(root));
            }
            lines.push(r);
        }
    }
    if lines.is_empty() {
        return own;
    }
    let n = lines.len();
    if let Some(mine) = own.get_mut(key).and_then(Value::as_array_mut) {
        lines.append(mine);
        *mine = lines;
    } else {
        return own;
    }
    threads.reverse();
    own["inherited"] = json!({ "threads": threads, "lines": n });
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_lines_come_first_farthest_thread_first_and_carry_their_thread() {
        let own = json!({"facts": [{"id": "c1"}], "omitted": {"superseded": 0}});
        let near = (
            "near".to_owned(),
            json!({"facts": [{"id": "b1"}, {"id": "b2"}]}),
        );
        let far = ("far".to_owned(), json!({"facts": [{"id": "a1"}]}));
        let v = merge(own, "facts", &[near, far]);
        let ids: Vec<(&str, Option<&str>)> = v["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["fromThread"].as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("a1", Some("far")),
                ("b1", Some("near")),
                ("b2", Some("near")),
                ("c1", None)
            ]
        );
        assert_eq!(
            v["inherited"],
            json!({"threads": ["near", "far"], "lines": 3})
        );
        assert_eq!(v["omitted"], json!({"superseded": 0}));
    }

    #[test]
    fn parse_wants_two_different_uuids() {
        let (a, b) = (
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
        );
        assert_eq!(
            parse(&json!({ "threadRootId": a, "fromRootId": b })),
            Ok((a.to_string(), b.to_string()))
        );
        assert!(parse(&json!({ "threadRootId": a, "fromRootId": a })).is_err());
        assert!(parse(&json!({ "threadRootId": a, "fromRootId": a.to_uppercase() })).is_err());
        assert!(parse(&json!({ "threadRootId": a })).is_err());
        assert!(parse(&json!({ "threadRootId": "x", "fromRootId": b })).is_err());
    }

    #[test]
    fn nothing_to_inherit_leaves_the_answer_untouched() {
        let own = json!({"decisions": [{"id": "c1"}], "omitted": {}});
        let empty = ("p".to_owned(), json!({"decisions": []}));
        assert_eq!(merge(own.clone(), "decisions", &[empty]), own);
        assert_eq!(merge(own.clone(), "decisions", &[]), own);
    }
}
