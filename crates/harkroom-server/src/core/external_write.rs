//! 외부 실행 에이전트의 답과 상태 줄을 쓰는 좁은 길. [`super::msg_post::post_tx`] 를 쓰지 않는다 — 카드·위임·깨움·회신권이 딸려 온다.
//! 글 넣기 문장과 채널 잠금만 같은 골든을 쓴다. 멘션을 해석하지 않고 링크 미리보기를 가져오지 않는다. 알림은 부르는 쪽이 따로 넣는다.
use super::audience::audience_on;
use super::msg_list::read_list_row;
use super::msg_read::message_by_id;
use crate::write::emit_event;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::sync::OnceLock;

/// 글 쓰기·고치기에 드는 권한(답과 상태 줄이 같이 쓴다).
pub const WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("message", "INSERT"),
    ("message.body", "UPDATE"),
    ("message.meta", "UPDATE"),
    ("inbox", "INSERT"),
    ("push_job", "INSERT"),
    ("channel_pref.hidden_at", "UPDATE"),
    ("event_outbox", "INSERT"),
];

struct Sql {
    lock: String,
    lock_class: i32,
    insert: String,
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
            lock_class: frag("post_seq_lock_class")
                .parse()
                .expect("seq lock class"),
            insert: format!(
                "with ins as ({}) select ins.id::text from ins",
                frag("post_insert")
            ),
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

pub(crate) struct Draft<'a> {
    pub channel: &'a str,
    pub root: &'a str,
    pub author: &'a str,
    pub body: &'a str,
    /// `user`(봇의 답) 또는 `system`(상태 줄).
    pub kind: &'a str,
    pub meta: Value,
}

/// 채널 잠금을 잡고 사람 칸에 글 하나를 넣고 `message.created` 를 낸다. 봇의 답이면 지워진 머리를 목록에 되돌린다.
pub(crate) async fn insert_message(c: &mut PgConnection, d: &Draft<'_>) -> sqlx::Result<String> {
    lock_channel(c, d.channel).await?;
    let none = None::<&str>;
    let id: String = sqlx::query_scalar(sql().insert.as_str())
        .bind(d.channel)
        .bind(d.root)
        .bind(d.author)
        .bind(d.body)
        .bind(d.kind)
        .bind(d.meta.to_string())
        .bind(false)
        .bind(none)
        .bind(none)
        .bind(super::chat_lane::Lane::Human.as_str())
        .bind(none)
        .bind(none)
        .bind(none)
        .bind(None::<Vec<String>>)
        .bind(none)
        .bind(none)
        .fetch_one(&mut *c)
        .await?;
    let audience = audience_on(c, d.channel).await?.to_json();
    let row = message_by_id(&mut *c, &id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    emit(c, "message.created", &row, &audience).await?;
    if d.kind == "user" {
        let gone: Option<bool> =
            sqlx::query_scalar("select deleted_at is not null from message where id = $1::uuid")
                .bind(d.root)
                .fetch_optional(&mut *c)
                .await?;
        if gone == Some(true)
            && let Some(back) = read_list_row(c, d.channel, d.root).await?
        {
            emit(c, "message.updated", &back, &audience).await?;
        }
    }
    Ok(id)
}

async fn emit(c: &mut PgConnection, ty: &str, row: &str, audience: &Value) -> sqlx::Result<()> {
    let row: Value = serde_json::from_str(row).map_err(|e| sqlx::Error::Decode(e.into()))?;
    emit_event(
        c,
        &json!({ "type": ty, "message": row, "audience": audience }),
    )
    .await
    .map(|_| ())
}
