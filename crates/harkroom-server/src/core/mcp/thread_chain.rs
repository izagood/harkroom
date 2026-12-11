//! 스레드 이어 가기(마이그 256 `thread_continuation`) — 앞 스레드 사슬 읽기와, 앞 스레드의 살아 있는 줄을 **참조로** 합치기.
//!
//! - 줄은 복사하지 않는다. 결정 장부·요지판 읽기가 사슬을 따라 앞 스레드를 같은 `render` 로 읽고(뒤집힌 줄·끝난 단계 줄·닫힌
//!   한 번짜리 줄은 그 스레드의 규칙대로 이미 빠진다) 줄마다 `fromThread`(그 줄이 사는 스레드 머리 id)를 붙여 앞에 놓는다.
//! - 사슬은 **같은 채널**의 지워지지 않은 스레드 머리만 따른다 — 읽는 계정의 가시성이 이 스레드와 같다. 장부 줄의 근거 채널
//!   가시성 검사(`hidden`)는 그대로 줄마다 한다.
//! - 깊이는 [`CHAIN_MAX`] 까지. 돌아오는 사슬(순환)도 그 깊이에서 끊기고 같은 스레드는 한 번만 센다.
//! - 표가 없거나 못 읽으면 사슬은 비어 있다(보조 층 — 이 스레드의 줄은 그대로 나간다).
use serde_json::{Value, json};
use sqlx::PgPool;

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
    fn nothing_to_inherit_leaves_the_answer_untouched() {
        let own = json!({"decisions": [{"id": "c1"}], "omitted": {}});
        let empty = ("p".to_owned(), json!({"decisions": []}));
        assert_eq!(merge(own.clone(), "decisions", &[empty]), own);
        assert_eq!(merge(own.clone(), "decisions", &[]), own);
    }
}
