//! 외부 실행 에이전트가 글 쓰는 길과 같이 쓰는 채널 잠금.
use serde_json::Value;
use sqlx::PgConnection;
use std::sync::OnceLock;

struct Sql {
    lock: String,
    lock_class: i32,
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_owned()
        };
        Sql {
            lock: frag("post_seq_lock"),
            lock_class: frag("post_seq_lock_class").parse().expect("seq lock class"),
        }
    })
}

/// 글쓰기와 같은 채널 잠금 — 커밋에서 풀린다.
pub(crate) async fn lock_channel(c: &mut PgConnection, channel: &str) -> sqlx::Result<()> {
    sqlx::query(sql().lock.as_str())
        .bind(sql().lock_class)
        .bind(channel)
        .execute(c)
        .await?;
    Ok(())
}
