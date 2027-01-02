//! 위쪽 스레드에 보내는 진행 신호 — 맡긴 일의 턴이 시작하거나 끝나면, 그 일을 맡긴 스레드(중간과 처음)를 보는 쪽이 [`super::thread_progress`] 를
//! 바로 다시 읽게 한다. 스위치는 읽는 길과 같은 `HARKROOM_THREAD_PROGRESS` 다.
//!
//! **신호** `thread.progress.changed { channelId, rootId, audience }` — `rootId` 는 위쪽 스레드의 머리, `channelId` 는 그 채널이다. 무엇이 바뀌었는지,
//! 어느 스레드의 턴인지는 싣지 않는다. 턴이 도는 스레드 자신에게는 보내지 않는다 — 그쪽은 `thread.turns.changed` 가 말한다.
//!
//! 규율:
//! - 받는 사람은 위쪽 채널과 **턴이 도는 채널을 둘 다** 보는 사람뿐이다. 그래서 신호가 왔다는 것만으로 못 보는 채널의 일을 알 수 없다.
//! - 도는 채널이 다르면 받는 사람 목록을 합치지 않고 신호를 나눈다 — 목록은 받는 사람에게도 가므로, 합치면 다른 채널의 멤버가 드러난다.
//! - 보내는 때는 늘 같은 간격([`EVERY`])의 눈금이다. 앞 신호를 보고 늦추지 않는다 — 늦추면 그 늦음으로 못 보는 채널의 일이 드러난다.
//!   읽는 수에 상한을 두지 않는 것도 같은 까닭이다(바뀐 턴의 수와 그 위쪽 사슬만큼만 읽는다).
//! - 한 눈금에 바뀐 턴을 모아 읽기 하나·쓰기 트랜잭션 하나로 끝낸다. 연결은 한 번에 하나만 쥐고, 바뀐 턴이 없으면 DB 에 가지 않는다.
//! - 놓치면 그만이다. 실패해도 다시 보내지 않고, 보는 쪽의 느린 폴이 맞춘다. 턴이 아닌 것(PR·막힘·보고)이 바뀐 것은 알리지 않는다.
use super::relay_live::ErrorHook;
use serde_json::json;
use sqlx::PgPool;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 모아서 보내는 간격. 한 스레드를 다시 읽게 하는 것도 이보다 잦지 않다.
pub const EVERY: Duration = Duration::from_secs(2);

/// 시작했거나 끝난 턴 — (에이전트, 채널, 스레드 머리).
pub type Turn = (String, String, String);

/// 바뀐 턴을 모으는 자리. 놓으면 보내는 일꾼도 끝난다.
pub struct Signal {
    pending: Arc<Mutex<HashSet<Turn>>>,
}

impl Signal {
    /// `read` 는 [`super::thread_progress::PRIVILEGES`], `write` 는 [`super::thread_turns::THREAD_TURNS_SIGNAL_PRIVILEGES`] 를 가진 풀이다.
    pub fn start(read: PgPool, write: PgPool, every: Duration, on_error: ErrorHook) -> Self {
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let weak = Arc::downgrade(&pending);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(pending) = weak.upgrade() else {
                    return;
                };
                let turns = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
                drop(pending);
                let turns: Vec<Turn> = turns.into_iter().collect();
                if let Err(e) = send(&read, &write, &turns).await {
                    on_error("progress_signal", &e);
                }
            }
        });
        Self { pending }
    }

    pub fn changed(&self, turns: impl IntoIterator<Item = Turn>) {
        if super::thread_progress::on() {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(turns);
        }
    }
}

/// `$1` 에이전트들, `$2` 채널들, `$3` 스레드 머리들(같은 자리끼리 한 턴). 줄마다 (위쪽 채널, 위쪽 머리, 받는 사람) — 받는 사람이 null 이면 전원이다.
///
/// 위쪽을 찾는 길은 `thread_progress` 와 같다: 임대에 적힌 권한용 일의 부모들, 그리고 위임에 적힌 처음 스레드. 다만 턴이 끝날 때는 임대가 먼저
/// 끝나 있을 수 있어 막 끝난 것도 본다. 그래서 더 잡히는 스레드가 있어도 받는 사람이 같은 규칙이라 헛읽기 한 번뿐이다.
fn upper_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let up = |id: &str| {
            format!("select w.id, w.parent_id, w.channel_id, w.thread_root_id from auth_work w where w.id = {id} limit 1")
        };
        let open = |c: &str| format!("({c}.kind = 'standard' and {c}.visibility = 'public')");
        format!(
            "with recursive spot as materialized (select * from unnest($1::uuid[], $2::uuid[], $3::uuid[]) as s(agent, channel_id, root)), \
             climb as (select s.channel_id as at, s.root, w.* from spot s \
                 cross join lateral (select distinct l.auth_work_id from ( \
                      select t.auth_work_id, t.ended_at from secret_turn_lease t \
                       where t.agent_id = s.agent and t.thread_root_id = s.root order by t.created_at desc limit 4) l \
                    where l.auth_work_id is not null and (l.ended_at is null or l.ended_at > now() - interval '10 minutes')) l \
                 cross join lateral ({}) w \
                 union \
                 select c.at, c.root, w.* from climb c cross join lateral ({}) w), \
             upper as (select at, root, channel_id, thread_root_id from climb where thread_root_id <> root \
                 union \
                 select s.channel_id, s.root, d.origin_channel_id, d.origin_root_id from spot s \
                   join team_delegation d on d.thread_root_id = s.root and d.channel_id = s.channel_id \
                  where d.origin_root_id <> s.root and d.created_at > now() - interval '30 days' \
                    and (d.lead_account_id = s.agent or exists (select 1 from team_delegation_item i \
                           where i.delegation_id = d.id and i.delegate_account_id = s.agent))) \
             select distinct c.id::text, u.thread_root_id::text, case when {c_open} and {r_open} then null else array( \
                 select m.account_id::text from channel_member m where m.channel_id = case when {c_open} then r.id else c.id end \
                    and ({c_open} or {r_open} or exists (select 1 from channel_member n where n.channel_id = r.id and n.account_id = m.account_id)) \
                  order by 1) end \
               from upper u join channel c on c.id = u.channel_id join channel r on r.id = u.at \
               join message h on h.id = u.thread_root_id and h.channel_id = c.id and h.thread_root_id is null and h.deleted_at is null \
               join message t on t.id = u.root and t.channel_id = r.id and t.deleted_at is null",
            up("l.auth_work_id"),
            up("c.parent_id"),
            c_open = open("c"),
            r_open = open("r"),
        )
    })
}

/// 바뀐 턴들의 위쪽 스레드에 신호를 낸다. 같은 스레드가 전원에게 나가면 나눠 보낼 것은 없다.
async fn send(read: &PgPool, write: &PgPool, turns: &[Turn]) -> sqlx::Result<()> {
    if turns.is_empty() {
        return Ok(());
    }
    let col = |f: fn(&Turn) -> &String| turns.iter().map(f).cloned().collect::<Vec<_>>();
    let rows: Vec<(String, String, Option<Vec<String>>)> = sqlx::query_as(upper_sql())
        .bind(col(|t| &t.0))
        .bind(col(|t| &t.1))
        .bind(col(|t| &t.2))
        .fetch_all(read)
        .await?;
    let all: BTreeSet<String> = rows
        .iter()
        .filter(|r| r.2.is_none())
        .map(|r| r.1.clone())
        .collect();
    let out: Vec<_> = rows
        .into_iter()
        .filter(|(_, root, to)| {
            to.as_ref()
                .is_none_or(|t| !t.is_empty() && !all.contains(root))
        })
        .collect();
    if out.is_empty() {
        return Ok(());
    }
    let mut tx = write.begin().await?;
    for (channel, root, to) in out {
        let audience = to.map_or_else(|| json!("all"), |t| json!(t));
        crate::write::emit_event(
            &mut tx,
            &json!({ "type": "thread.progress.changed", "channelId": channel, "rootId": root, "audience": audience }),
        )
        .await?;
    }
    tx.commit().await
}
