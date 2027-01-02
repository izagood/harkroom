//! 외부 실행 에이전트([`super::external_agent`])에게 보내는 이벤트 — 적는 조건과 「지금도 유효한가」.
//!
//! - **적기**: 글쓰기 트랜잭션([`super::msg_post::post_tx`])이 채널 글 잠금 **앞**에서 [`open`] 으로 봇·허용 줄을 잠그고 조건을 보고,
//!   글을 넣은 뒤 [`record`] 로 한 줄을 적는다. 로그인한 사람이 지금 쓴 글의 직접 멘션만 온다.
//! - **다시 확인**: 보낼 때·읽을 때·답할 때 같은 [`live`] 를 부른다. 종류(`mention`·`test`)는 DB 의 칸에서만 읽는다.
//! - 잠금 순서는 어디서나 봇 → 허용 → 이벤트 → 채널 글 잠금이다([`lock_bot`] → [`lock_allow`] → …).
//!
//! 본문은 어디에도 남기지 않는다 — 표에는 글 id·고정 코드·시각뿐이다.
use super::mention_parse::mentioned_ids;
use serde_json::{Map, Value};
use sqlx::PgConnection;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;

/// 적기에 드는 권한. `for share` 잠금은 그 표 한 칸의 UPDATE 를 요구한다.
pub const RECORD_PRIVILEGES: &[(&str, &str)] = &[
    ("external_agent", "SELECT"),
    ("external_agent.state", "UPDATE"),
    ("external_agent_token", "SELECT"),
    ("external_agent_channel", "SELECT"),
    ("external_agent_channel.ended_at", "UPDATE"),
    ("external_delivery", "SELECT"),
    ("external_delivery", "INSERT"),
];

/// 스레드마다·봇마다 한 시간에 적는 이벤트 수.
pub const THREAD_PER_HOUR: i64 = 10;
pub const BOT_PER_HOUR: i64 = 60;

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 권한을 확인한 뒤 켠다. 꺼져 있으면 적지 않는다.
pub fn set_ready(ok: bool) {
    READY.store(ok, Ordering::Relaxed);
}

/// 전체 스위치.
pub fn on() -> bool {
    super::switches::read(&super::switches::EXTERNAL_AGENTS) == "on"
}

/// 새 이벤트가 커밋됐다 — 같은 프로세스의 워커를 바로 깨운다. 놓친 것은 워커의 훑기가 집는다.
pub static QUEUED: LazyLock<Notify> = LazyLock::new(Notify::new);

pub(crate) fn new_event_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("os random");
    format!("evt_{}", hex::encode(b))
}

/// 봇 줄을 잠근다. 바꾸는 쪽은 `update`, 읽고 기대는 쪽은 `share`.
pub(crate) async fn lock_bot(
    c: &mut PgConnection,
    agent: &str,
    write: bool,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(if write {
        "select state from external_agent where account_id = $1::uuid for update"
    } else {
        "select state from external_agent where account_id = $1::uuid for share"
    })
    .bind(agent)
    .fetch_optional(c)
    .await
}

pub(crate) async fn lock_allow(c: &mut PgConnection, allow: &str) -> sqlx::Result<()> {
    sqlx::query("select 1 from external_agent_channel where id = $1::uuid for share")
        .bind(allow)
        .execute(c)
        .await?;
    Ok(())
}

/// 조건을 지난 봇 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ready {
    agent_id: String,
    allow_id: String,
}

const OPEN_SQL: &str = "select x.id::text \
   from external_agent e \
   join agent_config c on c.account_id = e.account_id and c.execution = 'external' and c.owner_account_id = $2::uuid \
   join account b on b.id = e.account_id and b.deleted_at is null and b.disabled_at is null \
   join account o on o.id = $2::uuid and o.kind = 'human' and o.deleted_at is null and o.disabled_at is null \
        and o.role in ('owner', 'admin') \
   join external_agent_channel x on x.agent_id = e.account_id and x.channel_id = $3::uuid and x.ended_at is null \
   join channel ch on ch.id = x.channel_id and ch.kind = 'standard' and ch.archived_at is null \
  where e.account_id = $1::uuid and e.state = 'on' \
    and exists (select 1 from channel_member m where m.channel_id = ch.id and m.account_id = e.account_id) \
    and exists (select 1 from external_agent_token t where t.agent_id = e.account_id and t.revoked_at is null and t.expires_at > now())";

/// 채널 글 잠금 **앞**에서 부른다. `bots` 는 본문이 직접 멘션한 외부 봇 `(id, handle)`. 지난 봇은 `meta.mentionDenied` 에서 이름을 뺀다.
pub(crate) async fn open(
    c: &mut PgConnection,
    author: &str,
    channel: &str,
    root: Option<&str>,
    bots: &[(String, String)],
    meta: &mut Map<String, Value>,
) -> sqlx::Result<Vec<Ready>> {
    let mut out = vec![];
    if bots.is_empty() || !READY.load(Ordering::Relaxed) || !on() {
        return Ok(out);
    }
    // 여럿이면 잠그는 순서를 맞춘다.
    let mut bots: Vec<&(String, String)> = bots.iter().collect();
    bots.sort();
    for (id, handle) in bots {
        lock_bot(c, id, false).await?;
        let allow: Option<String> = sqlx::query_scalar(OPEN_SQL)
            .bind(id)
            .bind(author)
            .bind(channel)
            .fetch_optional(&mut *c)
            .await?;
        let Some(allow_id) = allow else { continue };
        lock_allow(c, &allow_id).await?;
        // 잠그는 사이 끝났을 수 있다.
        let still: bool =
            sqlx::query_scalar("select ended_at is null from external_agent_channel where id = $1::uuid")
                .bind(&allow_id)
                .fetch_one(&mut *c)
                .await?;
        let (in_bot, in_thread): (i64, i64) = sqlx::query_as(
            "select count(*), count(*) filter (where thread_root_id = $2::uuid) from external_delivery \
              where agent_id = $1::uuid and created_at > now() - interval '1 hour'",
        )
        .bind(id)
        .bind(root)
        .fetch_one(&mut *c)
        .await?;
        if !still || in_bot >= BOT_PER_HOUR || in_thread >= THREAD_PER_HOUR {
            continue;
        }
        let empty = match meta.get_mut("mentionDenied").and_then(Value::as_array_mut) {
            Some(names) => {
                names.retain(|n| n.as_str() != Some(handle));
                names.is_empty()
            }
            None => false,
        };
        if empty {
            meta.remove("mentionDenied");
        }
        out.push(Ready {
            agent_id: id.clone(),
            allow_id,
        });
    }
    Ok(out)
}

/// 넣은 글 하나를 봇마다 한 줄로 적는다.
pub(crate) async fn record(
    c: &mut PgConnection,
    ready: &[Ready],
    message: &str,
    root: &str,
    channel: &str,
    author: &str,
) -> sqlx::Result<()> {
    for r in ready {
        sqlx::query(
            "insert into external_delivery \
               (event_id, agent_id, kind, allow_id, channel_id, thread_root_id, message_id, message_seq, caller_id) \
             select $1, $2::uuid, 'mention', $3::uuid, $4::uuid, $5::uuid, m.id, m.seq, $7::uuid \
               from message m where m.id = $6::uuid \
             on conflict (agent_id, message_id) do nothing",
        )
        .bind(new_event_id())
        .bind(&r.agent_id)
        .bind(&r.allow_id)
        .bind(channel)
        .bind(root)
        .bind(message)
        .bind(author)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// 무엇을 하려고 묻는가. 만든 지 10분이 지난 것을 거르는 것은 보낼 때뿐이다 — 읽기와 답은 첫 전송부터 세는 기한이 따로 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Send,
    ReadOrReply,
}

const LIVE_SQL: &str = "select d.agent_id::text, d.kind, \
     d.created_at <= now() - interval '10 minutes' as old, \
     coalesce(b.deleted_at is null and b.disabled_at is null and bc.execution = 'external', false) as bot_ok, \
     coalesce(o.kind = 'human' and o.deleted_at is null and o.disabled_at is null and o.role in ('owner', 'admin') \
              and bc.owner_account_id = o.id, false) as caller_ok, \
     e.state = 'on' as on_, \
     coalesce(x.ended_at is null and ch.kind = 'standard' and ch.archived_at is null \
              and exists (select 1 from channel_member cm where cm.channel_id = d.channel_id and cm.account_id = d.agent_id), false) as channel_ok, \
     case when m.deleted_at is null then m.body end as body \
   from external_delivery d \
   join external_agent e on e.account_id = d.agent_id \
   left join account b on b.id = d.agent_id \
   left join agent_config bc on bc.account_id = d.agent_id \
   left join account o on o.id = d.caller_id \
   left join external_agent_channel x on x.id = d.allow_id \
   left join channel ch on ch.id = d.channel_id \
   left join message m on m.id = d.message_id \
  where d.id = $1::uuid";

type LiveRow = (
    String,
    String,
    bool,
    bool,
    bool,
    bool,
    bool,
    Option<String>,
);

/// 이 이벤트가 지금도 유효한가. 아니면 고정 코드. 부르는 쪽이 봇·허용·이벤트 줄을 먼저 잠근다.
pub async fn live(
    c: &mut PgConnection,
    delivery: &str,
    purpose: Purpose,
) -> sqlx::Result<Result<(), &'static str>> {
    if !on() {
        return Ok(Err("switch_off"));
    }
    let Some((agent, kind, old, bot_ok, caller_ok, state_on, channel_ok, body)) =
        sqlx::query_as::<_, LiveRow>(LIVE_SQL)
            .bind(delivery)
            .fetch_optional(&mut *c)
            .await?
    else {
        return Ok(Err("gone"));
    };
    if purpose == Purpose::Send && old {
        return Ok(Err("too_old"));
    }
    if !bot_ok {
        return Ok(Err("bot_disabled"));
    }
    if !caller_ok {
        return Ok(Err("caller_not_allowed"));
    }
    if kind == "test" {
        return Ok(Ok(()));
    }
    if !state_on {
        return Ok(Err("bot_off"));
    }
    if !channel_ok {
        return Ok(Err("channel_not_allowed"));
    }
    match body {
        None => Ok(Err("message_deleted")),
        Some(b) if !mentioned_ids(&b).contains(&agent) => Ok(Err("mention_removed")),
        Some(_) => Ok(Ok(())),
    }
}
