//! 외부 실행 에이전트를 부른 스레드에 세우는 상태 줄 — 이벤트마다 하나(`external_delivery.line_message_id`)이고, 그 뒤로는 같은 줄의
//! 본문만 고친다. 글쓴이는 부른 사람이고 칸은 `human` 이다. 연결 확인(`test`)에는 줄이 없다.
//!
//! 부르는 쪽이 이벤트 줄을 이미 잠갔다. 새 줄을 세울 때만 채널 글 잠금을 잡는다(순서: 이벤트 → 채널).
use super::audience::audience_on;
use super::external_write::{Draft, insert_message};
use super::mention_fanout::insert_inbox_many;
use super::msg_read::message_by_id;
use super::wake_origin::Stamp;
use crate::write::emit_event;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::HashSet;

/// 줄이 말하는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Answered,
    NoAnswer,
    Failed,
    Canceled,
}

impl State {
    fn key(self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Answered => "answered",
            State::NoAnswer => "noAnswer",
            State::Failed => "failed",
            State::Canceled => "canceled",
        }
    }
}

/// 고정 코드를 사람이 읽을 까닭으로. 모르는 코드는 그대로 둔다.
pub fn reason_text(code: &str) -> &str {
    match code {
        "too_old" => "10분 안에 보내지 못함",
        "message_deleted" => "부른 글이 지워짐",
        "mention_removed" => "글에서 멘션이 빠짐",
        "channel_not_allowed" => "이 채널의 허용이 끝남",
        "bot_off" | "bot_disabled" => "봇이 꺼져 있음",
        "caller_not_allowed" => "부른 사람이 더는 부를 수 없음",
        "switch_off" => "외부 에이전트 기능이 꺼져 있음",
        "key_rejected" => "상대가 웹훅 키를 거절함",
        "key_unreadable" => "저장한 웹훅 키를 열 수 없음",
        "blocked_address" | "bad_url" | "bad_key" => "웹훅 주소나 키가 잘못됨",
        "http_error" => "상대가 오류로 답함",
        "unreachable" => "상대 서버에 닿지 못함",
        other => other,
    }
}

fn body(name: &str, state: State, seconds: i64, reason: &str) -> String {
    match state {
        State::Waiting => format!("{name}에게 전달함. 답을 기다리는 중"),
        State::Answered => format!("{name}이 답함 · {seconds}초"),
        State::NoAnswer => format!(
            "{name}의 답이 3분 동안 오지 않음. 외부 앱에서 승인 대기나 오류를 확인해 주세요"
        ),
        State::Failed => format!("{name}에게 전달하지 못함 · {}", reason_text(reason)),
        State::Canceled => format!("{name} 호출을 취소함 · {}", reason_text(reason)),
    }
}

/// 이벤트 `delivery` 의 줄을 `state` 로. 줄이 없으면 세운다. `notify` 면 부른 사람에게 알림도 넣는다.
pub(crate) async fn set(
    c: &mut PgConnection,
    delivery: &str,
    state: State,
    notify: bool,
) -> sqlx::Result<()> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        i64,
        String,
    );
    let (kind, channel, root, line, caller, name, reason, seconds, agent): Row = sqlx::query_as(
        "select d.kind, d.channel_id::text, d.thread_root_id::text, d.line_message_id::text, d.caller_id::text, \
                a.display_name, d.reason, \
                coalesce(greatest(1, round(extract(epoch from (d.answered_at - d.first_sent_at)))), 0)::int8, d.agent_id::text \
           from external_delivery d join account a on a.id = d.agent_id where d.id = $1::uuid",
    )
    .bind(delivery)
    .fetch_one(&mut *c)
    .await?;
    let (Some(channel), Some(root)) = (channel, root) else {
        return Ok(());
    };
    if kind != "mention" {
        return Ok(());
    }
    let name = name.unwrap_or_default();
    let reason = reason.unwrap_or_default();
    let text = body(&name, state, seconds, &reason);
    let meta = json!({
        "externalCall": { "agentId": agent, "state": state.key(), "reason": reason, "seconds": seconds },
    });
    let id = match line {
        Some(id) => {
            let n = sqlx::query(
                "update message set body = $2, meta = meta || $3::jsonb where id = $1::uuid and deleted_at is null",
            )
            .bind(&id)
            .bind(&text)
            .bind(meta.to_string())
            .execute(&mut *c)
            .await?
            .rows_affected();
            if n == 0 {
                return Ok(());
            }
            if let Some(row) = message_by_id(&mut *c, &id).await? {
                let audience = audience_on(c, &channel).await?;
                let row: Value =
                    serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
                emit_event(
                    c,
                    &json!({ "type": "message.updated", "message": row, "audience": audience.to_json() }),
                )
                .await?;
            }
            id
        }
        None => {
            let id = insert_message(
                c,
                &Draft {
                    channel: &channel,
                    root: &root,
                    author: &caller,
                    body: &text,
                    kind: "system",
                    meta,
                },
            )
            .await?;
            sqlx::query(
                "update external_delivery set line_message_id = $2::uuid where id = $1::uuid",
            )
            .bind(delivery)
            .bind(&id)
            .execute(&mut *c)
            .await?;
            id
        }
    };
    if notify {
        tell(c, &caller, &id).await?;
    }
    Ok(())
}

/// 부른 사람 한 명에게만 알린다.
pub(crate) async fn tell(c: &mut PgConnection, caller: &str, message: &str) -> sqlx::Result<()> {
    let mut seen = HashSet::new();
    insert_inbox_many(
        c,
        &[caller.to_owned()],
        message,
        "thread_reply",
        &mut seen,
        None,
        &Stamp::unknown(super::wake_origin::WakeOrigin::SystemLine),
    )
    .await?;
    for a in &seen {
        emit_event(c, &json!({ "type": "inbox.updated", "accountId": a })).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_say_what_happened() {
        assert_eq!(body("봇", State::Answered, 8, ""), "봇이 답함 · 8초");
        assert!(body("봇", State::Canceled, 0, "too_old").ends_with("10분 안에 보내지 못함"));
        assert!(body("봇", State::NoAnswer, 0, "").contains("3분"));
    }
}
