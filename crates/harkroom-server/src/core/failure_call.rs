//! 되풀이된 실패로 에이전트를 부른다(마이그레이션 317) — 스위치 `HARKROOM_FAILURE_REPEAT` 가 `on` 일 때만. `shadow` 에서는 아무 글도 쓰지 않는다.
//!
//! - 부르는 길은 자동화 하나뿐이다: 여기서는 회차(`automation_run`, `trigger_kind = 'failure'`)를 넣고, 글은 자동화 sweep(`loops::automation`)이
//!   주인 이름으로 세운다. 누구를 부를지는 자동화 본문이 정한다.
//! - **한 회차에 한 번**: 문제의 회차를 올리는 것과 부름을 넣는 것이 한 트랜잭션이다([`call_due`]). 장부 `failure_call` 의 열쇠와 회차의 유일
//!   열쇠가 같은 (원인, 회차)를 한 번만 받는다. 글은 재시도 열쇠로 한 번만 선다. 어디서 끊겨도 부름은 0번이나 1번이고, 0번이면 다음 훑기가 잇는다.
//! - **전체 상한**: 자동화가 몇이든 서버 전체로 [`GAP_MIN`]분에 한 번, 24시간에 [`PER_DAY`]번. 세기와 넣기를 [`LOCK_SQL`] 이 줄 세운다.
//!   간격에 걸린 것은 다음 훑기가 부르고, 하루 상한에 걸린 것은 `held_at` 에 적고 주인에게 한 줄로 묶어 알린다([`tell_held`]).
//! - **보내기 직전에 다시 본다**([`prepare`]): 스위치, 자동화의 켜짐·승인·시작 조건, 주인이 지금 볼 수 있는 채널. 아니면 보내지 않는다.
//! - 글에 싣는 것은 원인 이름·횟수·시각·실패 글 링크뿐이다([`facts`]). 링크는 주인이 지금 볼 수 있는 채널의 것만이다. 실패 글의 문장은 읽지 않는다.
//! - 닫힌 문제가 다시 되풀이되면 같은 스레드에 「다시 남」으로 잇는다.
//! - **부른 턴이 뜨지 못하면** 회차마다 한 번 주인에게 알린다([`tell_failed`]): 부른 지 [`START_MIN`]분이 지나도 시작하지 못했거나, 실패로 끝나고 다시
//!   시도하는 턴도 없을 때다. 같은 고장으로 부른 에이전트까지 멈추면 아무도 모르게 되기 때문이다.
//! - **위임장을 주지 않는다**: 이 회차로 뜬 턴은 자동화의 위임장(일정과 주인이 직접 돌린 회차에만 선다 — `turn_lease_automation_run`)을 받지 않는다.
//!   실패는 시계나 주인이 아니라 에이전트의 턴에서도 나오는 신호라, 주인이 시계에 준 권한을 잇게 하지 않는다. 머지 권한도 그대로다.
use super::audience::audience_for;
use super::automation_failure::{is_failure, sees_channel};
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use super::msg_read::channel_visible;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::atomic::{AtomicBool, Ordering};

/// 회차의 `trigger_kind`.
pub const KIND: &str = "failure";

/// 세는 권한([`super::failure_repeat::PRIVILEGES`])과 자동화 sweep 의 권한 위에 더 쓰는 것.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("failure_call", "SELECT"),
    ("failure_call", "INSERT"),
    ("failure_call", "UPDATE"),
    ("wake.message_id", "SELECT"),
    ("wake.account_id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 권한이 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 부르는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed) && super::switches::read(&super::switches::FAILURE_REPEAT) == "on"
}

/// 부름 사이의 간격(분).
const GAP_MIN: i32 = 10;
/// 24시간에 부르는 수.
const PER_DAY: i64 = 6;
/// 부른 턴이 이 시간(분) 안에 시작하지 않으면 주인에게 알린다.
const START_MIN: i32 = 10;
/// 글에 싣는 실패 글 링크의 수(새것부터).
const LINKS: i64 = 5;

/// 상한을 세고 부름을 넣는 일을 서버가 몇이든 줄 세운다. 트랜잭션이 끝나면 풀린다.
const LOCK_SQL: &str = "select pg_advisory_xact_lock(hashtextextended('failure.repeat.call', 0))";

/// 잠금을 기다린 뒤에 재므로 트랜잭션 시각(`now()`)이 아니라 지금 시각으로 견준다.
const SPENT_SQL: &str = "select count(*) filter (where at > clock_timestamp() - make_interval(mins => $1)), count(*) \
       from failure_call where at > clock_timestamp() - interval '24 hours'";

/// 자동화 `$1` 의 열린 문제 가운데 이 회차를 아직 부르지 않은 것 — 먼저 기준을 넘은 것부터. `held_at` 이 찼는지도 준다.
const DUE_SQL: &str = "select i.cause, i.round, i.hits, i.held_at is not null from failure_incident i \
     where i.automation_id = $1::uuid and i.closed_at is null and i.calls \
       and not exists (select 1 from failure_call c where c.automation_id = i.automation_id and c.cause = i.cause and c.round = i.round) \
     order by i.reached_at, i.cause";

const RUN_SQL: &str = "insert into automation_run (automation_id, event_key, trigger_kind, payload, not_before, initiated_by, cause_message_id) \
     values ($1::uuid, $2, 'failure', $3::jsonb, null, null, null) on conflict (automation_id, event_key) do nothing returning id::text";

const CALL_SQL: &str = "insert into failure_call (automation_id, cause, round, run_id) values ($1::uuid, $2, $3, $4::uuid) \
     on conflict (automation_id, cause, round) do nothing";

/// 부를 수 있는 자동화인가 — 켜짐·승인·주인.
const LIVE_SQL: &str = "select a.trigger from automation a \
      join account o on o.id = a.owner_id and o.kind = 'human' and o.deleted_at is null and o.disabled_at is null \
     where a.id = $1::uuid and a.enabled and a.deleted_at is null and a.approved_at is not null";

/// 그 회차의 문제와, 이을 스레드(지워졌거나 자동화의 채널이 바뀌었으면 비운다).
const INCIDENT_SQL: &str = "select i.hits, to_char(i.first_at at time zone 'UTC', 'YYYY-MM-DD HH24:MI'), \
        to_char(i.last_at at time zone 'UTC', 'YYYY-MM-DD HH24:MI'), \
        (select r.id::text from message r where r.id = i.thread_root_id and r.channel_id = $4::uuid and r.deleted_at is null) \
       from failure_incident i where i.automation_id = $1::uuid and i.cause = $2 and i.round = $3";

/// 그 회차의 실패 글 — `$4` 지금 볼 수 있는 채널. 문제 스레드 안에서 난 것은 세지 않았으니 싣지도 않는다.
const LINKS_SQL: &str = "select h.message_id::text from failure_incident i \
      join failure_hit h on h.cause = i.cause and h.channel_id = any($4::uuid[]) and h.at >= date_trunc('second', i.first_at) \
      join message m on m.id = h.message_id and m.deleted_at is null \
     where i.automation_id = $1::uuid and i.cause = $2 and i.round = $3 \
       and not exists (select 1 from failure_incident t where t.thread_root_id = h.thread_root_id) \
     order by h.at desc, h.message_id limit $5";

const POSTED_SQL: &str = "update failure_incident set thread_root_id = $4::uuid \
     where automation_id = $1::uuid and cause = $2 and round = $3";

const HELD_SQL: &str = "update failure_incident set held_at = clock_timestamp() where automation_id = $1::uuid and cause = any($2)";
const HELD_LATELY_SQL: &str = "select exists (select 1 from failure_incident where automation_id = $1::uuid \
       and held_at > clock_timestamp() - interval '1 hour')";

/// 부른 지, 또는 지난 한 줄에서 하루가 지났고 그 뒤로 또 난 열린 문제.
const NOTE_SQL: &str = "update failure_incident i set noted_at = clock_timestamp() from failure_call c \
     where i.automation_id = $1::uuid and i.closed_at is null and i.thread_root_id is not null \
       and c.automation_id = i.automation_id and c.cause = i.cause and c.round = i.round \
       and greatest(c.at, i.noted_at) < now() - interval '24 hours' and i.last_at > greatest(c.at, i.noted_at) \
     returning i.cause, i.hits, i.thread_root_id::text, i.round";

/// 뜨지 못했거나 실패로 끝난 부름 — 회차마다 한 번만 잡힌다(`alerted_at`). 돌려주는 칸: 원인, 회차, 스레드, 시작은 했나.
/// - 시작: 그 글이 원인인 실행 허가(`secret_turn_lease`)가 한 번이라도 나갔나. 글이 서지 못한 회차도 시작하지 못한 것이다.
/// - 실패: 불린 에이전트가 그 스레드에 마지막으로 쓴 글이 실패 글이고, 그 스레드에 살아 있는 허가가 없다. 다시 시도하는 턴은 허가를 이어 쥐므로
///   걸리지 않는다. 사람이 멈춘 턴은 알리지 않는다.
/// - 보내기 직전의 판정에서 건너뛴 회차(`skipped`)는 주인이 끄거나 고친 것이라 알리지 않는다.
const FAILED_SQL: &str = "update failure_call u set alerted_at = clock_timestamp() from ( \
       select c.automation_id, c.cause, c.round, p.id is not null and l.started as started, coalesce(p.thread_root_id, p.id)::text as root \
         from failure_call c left join automation_run r on r.id = c.run_id left join message p on p.id = r.message_id \
         cross join lateral (select exists (select 1 from secret_turn_lease s where s.cause_message_id = p.id) as started) l \
        where c.automation_id = $1::uuid and c.alerted_at is null and c.at > now() - interval '24 hours' \
          and coalesce(r.status, '') <> 'skipped' \
          and ((not l.started and c.at <= clock_timestamp() - make_interval(mins => $2)) \
            or exists (select 1 from wake w join lateral (select m.meta, m.created_at from message m \
                    where m.thread_root_id = coalesce(p.thread_root_id, p.id) and m.author_id = w.account_id and m.kind = 'user' \
                      and m.seq > p.seq and m.deleted_at is null order by m.seq desc limit 1) z on true \
                 where w.message_id = p.id and z.meta->>'kind' = 'failure' and coalesce(z.meta->'failure'->>'code', '') <> 'canceled' \
                   and z.created_at < clock_timestamp() - interval '1 minute' \
                   and not exists (select 1 from secret_turn_lease s where s.agent_id = w.account_id \
                         and s.thread_root_id = coalesce(p.thread_root_id, p.id) and s.ended_at is null and s.expires_at > now()))) \
        for update of c) f \
     where u.automation_id = f.automation_id and u.cause = f.cause and u.round = f.round and u.alerted_at is null \
     returning u.cause, u.round, f.root, f.started";

/// 알림을 세울 자리: 자동화의 채널, 주인, 글쓴이가 될 에이전트. 본문이 부르는 에이전트가 먼저고, 이름이 바뀌었거나 없으면 그 채널을 보는
/// 주인의 에이전트다 — 사람은 제 이름의 글로는 알림을 받지 않는다.
const PLACE_SQL: &str = "select c.id::text, o.id::text, o.handle, b.id::text from automation u \
      join account o on o.id = u.owner_id and o.deleted_at is null and o.disabled_at is null \
      join channel c on c.id = u.channel_id and c.archived_at is null \
      join lateral (select a.id from account a left join agent_config g on g.account_id = a.id \
            where a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
              and ((c.kind = 'standard' and c.visibility = 'public') \
                or exists (select 1 from channel_member m where m.channel_id = c.id and m.account_id = a.id)) \
              and (lower(a.handle) = lower($2) or a.id::text = $2 or g.owner_account_id = o.id) \
            order by (lower(a.handle) = lower($2) or a.id::text = $2) desc, a.created_at, a.id limit 1) b on true \
     where u.id = $1::uuid";

pub(super) async fn lock(tx: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query(LOCK_SQL).execute(tx).await.map(|_| ())
}

async fn spent(tx: &mut PgConnection) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as(SPENT_SQL).bind(GAP_MIN).fetch_one(tx).await
}

type Due = (String, i32, i32, bool);

async fn due(tx: &mut PgConnection, automation: &str) -> sqlx::Result<Vec<Due>> {
    sqlx::query_as(DUE_SQL).bind(automation).fetch_all(tx).await
}

/// 부를 문제 하나를 회차로 넣는다 — 문제를 여는 트랜잭션 안에서, [`lock`] 을 쥔 채 부른다. 상한이 찼으면 아무것도 하지 않는다.
pub(super) async fn call_due(tx: &mut PgConnection, automation: &str) -> sqlx::Result<()> {
    let waiting = due(&mut *tx, automation).await?;
    let Some((cause, round, hits, _)) = waiting.first() else {
        return Ok(());
    };
    let (lately, today) = spent(&mut *tx).await?;
    if lately > 0 || today >= PER_DAY {
        return Ok(());
    }
    let key = format!("failure:{cause}:{round}");
    let payload = json!({
        "vars": {}, "events": [{ "key": key, "summary": key }],
        "failure": { "cause": cause, "round": round },
    });
    let run: Option<String> = sqlx::query_scalar(RUN_SQL)
        .bind(automation)
        .bind(&key)
        .bind(payload.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    sqlx::query(CALL_SQL)
        .bind(automation)
        .bind(cause)
        .bind(round)
        .bind(&run)
        .execute(&mut *tx)
        .await?;
    eprintln!(
        "failure repeat: calling automation={automation} cause={cause} round={round} hits={hits}"
    );
    Ok(())
}

/// 회차가 가리키는 문제.
fn target(payload: &Value) -> Option<(&str, i32)> {
    let f = payload.get("failure")?;
    let round = i32::try_from(f.get("round")?.as_i64()?).ok()?;
    Some((f.get("cause")?.as_str()?, round))
}

/// 부르는 글에 붙이는 사실 — 원인 이름·횟수·시각·링크만.
fn facts(cause: &str, round: i32, hits: i32, first: &str, last: &str, links: &[String]) -> String {
    let head = if round > 1 {
        format!("**다시 남 ({round}회차)**")
    } else {
        "**같은 실패가 되풀이됐다**".to_owned()
    };
    let links: Vec<String> = links
        .iter()
        .map(|id| format!("harkroom://message/{id}"))
        .collect();
    format!(
        "{head}\n- 원인: `{cause}`\n- 횟수: {hits}번\n- 시각(UTC): {first} ~ {last}\n- 실패 글: {}",
        links.join(" · ")
    )
}

/// 보낼 글의 덧붙임과 이을 스레드.
pub(crate) struct Ready {
    pub facts: String,
    pub root: Option<String>,
}

/// 보내기 직전의 판정. `Err` 는 보내지 않는 까닭이고, 그 회차는 건너뛴 것으로 닫힌다(자동화는 멈추지 않는다).
pub(crate) async fn prepare(
    tx: &mut PgConnection,
    read: &PgPool,
    automation: &str,
    owner: &str,
    channel: &str,
    payload: &Value,
) -> sqlx::Result<Result<Ready, &'static str>> {
    if !on() {
        return Ok(Err("failure_switch_off"));
    }
    let Some((cause, round)) = target(payload) else {
        return Ok(Err("failure_unreadable"));
    };
    let trigger: Option<Value> = sqlx::query_scalar(LIVE_SQL)
        .bind(automation)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(trigger) = trigger.filter(is_failure) else {
        return Ok(Err("failure_automation_off"));
    };
    let mut channels = Vec::new();
    for ch in trigger["channelIds"].as_array().into_iter().flatten() {
        let Some(ch) = ch.as_str().filter(|c| super::msg_read::is_uuid(c)) else {
            continue;
        };
        if sees_channel(read, owner, ch).await? {
            channels.push(ch.to_owned());
        }
    }
    let links: Vec<String> = sqlx::query_scalar(LINKS_SQL)
        .bind(automation)
        .bind(cause)
        .bind(round)
        .bind(&channels)
        .bind(LINKS)
        .fetch_all(&mut *tx)
        .await?;
    let row: Option<(i32, String, String, Option<String>)> = sqlx::query_as(INCIDENT_SQL)
        .bind(automation)
        .bind(cause)
        .bind(round)
        .bind(channel)
        .fetch_optional(&mut *tx)
        .await?;
    let (Some((hits, first, last, root)), false) = (row, links.is_empty()) else {
        return Ok(Err("failure_nothing_to_show"));
    };
    Ok(Ok(Ready {
        facts: facts(cause, round, hits, &first, &last, &links),
        root,
    }))
}

/// 부른 글이 섰다 — 문제의 스레드로 적는다. 그 스레드 안의 실패는 더 세지 않는다.
pub(crate) async fn posted(
    tx: &mut PgConnection,
    automation: &str,
    payload: &Value,
    root: &str,
) -> sqlx::Result<()> {
    let Some((cause, round)) = target(payload) else {
        return Ok(());
    };
    sqlx::query(POSTED_SQL)
        .bind(automation)
        .bind(cause)
        .bind(round)
        .bind(root)
        .execute(tx)
        .await
        .map(|_| ())
}

/// 본문 맨 앞의 부름(`@이름` 또는 `<@id>`)이 가리키는 글자.
fn leading(body: &str) -> &str {
    let s = body.trim_start();
    let s = s
        .strip_prefix("<@")
        .or_else(|| s.strip_prefix('@'))
        .unwrap_or("");
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '>' | ',' | ':'))
        .unwrap_or(s.len());
    &s[..end]
}

/// 서버의 알림 한 줄. 에이전트는 깨우지 않는다. `call` 이면 주인을 부른다. 세울 자리가 없으면 `false`.
async fn say(
    pool: &PgPool,
    automation: &str,
    root: Option<&str>,
    text: &str,
    call: bool,
    key: &str,
) -> sqlx::Result<bool> {
    let body: Option<String> =
        sqlx::query_scalar("select body from automation where id = $1::uuid")
            .bind(automation)
            .fetch_optional(pool)
            .await?;
    let place: Option<(String, String, String, String)> = sqlx::query_as(PLACE_SQL)
        .bind(automation)
        .bind(leading(body.as_deref().unwrap_or_default()))
        .fetch_optional(pool)
        .await?;
    let Some((channel, owner, handle, author)) = place else {
        return Ok(false);
    };
    if !channel_visible(pool, &owner, &channel).await? {
        return Ok(false);
    }
    let input = PostBody {
        body: if call {
            format!("{text} @{handle}")
        } else {
            text.to_owned()
        },
        attachment_ids: Vec::new(),
        thread_root: root.map(str::to_owned),
        also_in_channel: false,
    };
    let mut meta = Map::new();
    // 사람 칸에 서는 표지는 `failureAlert` 뿐이다([`super::chat_lane::ACTIONABLE_SYSTEM_KEYS`]) — 다른 줄은 작업 칸이라 사람에게 알림이 가지 않는다.
    let mark = if call { "failureAlert" } else { "failureNote" };
    meta.insert(mark.into(), json!({ "automationId": automation }));
    let origin = Origin {
        meta,
        system: true,
        server_notice: true,
        no_mentions: !call,
        ..Origin::default()
    };
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: false,
    };
    let audience = audience_for(pool, &channel).await?.to_json();
    let is_dm = channel_is_dm(pool, &channel).await?;
    let out = post_in_tx(
        &st,
        &channel,
        &author,
        true,
        &input,
        Some(key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    Ok(matches!(out, Outcome::Posted { .. } | Outcome::Replayed(_)))
}

/// 하루 상한 때문에 부르지 못한 문제를 적고 주인에게 한 줄로 묶어 알린다 — 회차마다 한 번, 자동화마다 한 시간에 한 줄까지.
pub(super) async fn tell_held(pool: &PgPool, automation: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    lock(&mut tx).await?;
    let (_, today) = spent(&mut tx).await?;
    if today < PER_DAY {
        return tx.commit().await;
    }
    let mut new = due(&mut tx, automation).await?;
    new.retain(|(_, _, _, held)| !held);
    let lately: bool = sqlx::query_scalar(HELD_LATELY_SQL)
        .bind(automation)
        .fetch_one(&mut *tx)
        .await?;
    let Some((first, round, ..)) = new.first().filter(|_| !lately) else {
        return tx.commit().await;
    };
    let key = format!("failure-held:{automation}:{first}:{round}");
    let list: Vec<String> = new
        .iter()
        .map(|(c, _, hits, _)| format!("`{c}` {hits}번"))
        .collect();
    let text = format!(
        "⏸ 되풀이된 실패로 에이전트를 부르는 하루 상한({PER_DAY}번)이 찼다. 아직 부르지 않은 원인 {}개: {}. 자리가 나면 이어서 부른다",
        list.len(),
        list.join(", ")
    );
    let causes: Vec<&str> = new.iter().map(|(c, ..)| c.as_str()).collect();
    sqlx::query(HELD_SQL)
        .bind(automation)
        .bind(&causes)
        .execute(&mut *tx)
        .await?;
    if !say(pool, automation, None, &text, true, &key).await? {
        eprintln!("failure repeat: held automation={automation} but nobody was told");
    }
    tx.commit().await
}

/// 부른 뒤에도 하루 넘게 이어지는 문제에 횟수 한 줄을 남긴다. 다시 부르지 않고 에이전트를 깨우지도 않는다.
pub(super) async fn note_open(pool: &PgPool, automation: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(String, i32, String, i32)> = sqlx::query_as(NOTE_SQL)
        .bind(automation)
        .fetch_all(&mut *tx)
        .await?;
    for (cause, hits, root, round) in rows {
        let key = format!("failure-note:{automation}:{cause}:{round}:{hits}");
        let text = format!("아직 이어지고 있다: `{cause}`, 이 회차에 모두 {hits}번");
        say(pool, automation, Some(&root), &text, false, &key).await?;
    }
    tx.commit().await
}

/// 부른 턴이 뜨지 못했거나 실패로 끝났다고 주인에게 알린다. 문제의 스레드에 세우고, 글이 서지 못했으면 자동화의 채널에 세운다.
pub(super) async fn tell_failed(pool: &PgPool, automation: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(String, i32, Option<String>, bool)> = sqlx::query_as(FAILED_SQL)
        .bind(automation)
        .bind(START_MIN)
        .fetch_all(&mut *tx)
        .await?;
    for (cause, round, root, started) in rows {
        let key = format!("failure-alert:{automation}:{cause}:{round}");
        let what = if started {
            "부른 턴이 실패로 끝났다".to_owned()
        } else {
            format!("부른 턴이 {START_MIN}분 안에 시작하지 못했다")
        };
        let text = format!(
            "🔕 되풀이된 실패 `{cause}` 때문에 {what}. 에이전트와 실행 기기를 확인해야 한다. 이 회차는 다시 부르지 않는다"
        );
        if !say(pool, automation, root.as_deref(), &text, true, &key).await? {
            eprintln!(
                "failure repeat: called turn did not run automation={automation} cause={cause} round={round}, nobody was told"
            );
        }
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_called_name_is_read_from_the_front() {
        assert_eq!(leading("@fixer 봐 줘"), "fixer");
        assert_eq!(leading("  @fixer, 봐 줘"), "fixer");
        assert_eq!(leading("<@11-22> 봐 줘"), "11-22");
        assert_eq!(leading("봐 줘 @fixer"), "");
    }

    #[test]
    fn facts_say_again_from_the_second_round() {
        let ids = ["a".to_owned(), "b".to_owned()];
        assert_eq!(
            facts("harness_exited", 1, 3, "F", "L", &ids),
            "**같은 실패가 되풀이됐다**\n- 원인: `harness_exited`\n- 횟수: 3번\n- 시각(UTC): F ~ L\n\
             - 실패 글: harkroom://message/a · harkroom://message/b"
        );
        assert!(facts("c", 2, 3, "F", "L", &ids).starts_with("**다시 남 (2회차)**\n"));
    }
}
