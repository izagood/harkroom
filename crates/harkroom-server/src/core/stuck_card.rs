//! 맡긴 일이 30분 막히면 서버가 요청한 사람에게 세우는 카드(마이그레이션 313) — 스위치 `HARKROOM_STUCK_CARD`(기본 꺼짐). 막힘 기록
//! ([`super::delegation_stuck`])이 켜져 있어야 돈다.
//!
//! - 세우는 곳은 1분마다 도는 훑기([`sweep`]) 하나뿐이다. 에이전트가 한도에 걸렸거나 멈춰도 서고, 에이전트와 서버가 함께 세울 일이 없다.
//! - 카드는 처음 요청한 스레드에 처음 일을 받은 에이전트의 이름으로 서고, 표지 `meta.stuckCard` 를 단다(서버만 싣는다). 요청한 사람을 모르는
//!   위임에는 세우지 않는다.
//! - 겹치지 않게: 열린 카드는 막힌 자리마다 하나, 위임마다 하나다(유일 색인). 담당과 PR 이 함께 막혔으면 PR 의 카드 하나다. 사람 앞 다른 카드가
//!   열려 있으면 세우지 않는다.
//! - 세우기 직전에 다시 본다: 아직 막혔나([`super::delegation_stuck::Now::held`]) · 사람·에이전트·채널·스레드가 살아 있고 그 둘이 채널을 보나
//!   ([`PLACE_SQL`]) · PR 이면 저장소를 읽을 허가가 남아 있나. 하나라도 아니면 세우지 않는다.
//! - `team_delegation.origin_*` 은 **어디에 누구에게 보일지**만 정한다. 카드의 답도 머지·명령의 허락이 아니다. 멈출 권리는 원래 있던 규칙으로 따로
//!   본다([`stop_right`]) — 단추를 실을 때와 누를 때, 실제로 멈출 때 모두.
//! - 처음 요청한 스레드를 보는 사람 가운데 작업 채널을 못 보는 사람이 있을 수 있으면 PR·담당·작업 스레드를 싣지 않는다.
//! - 답: 「더 기다리기」는 한 시간 뒤에도 막혀 있으면 다시 묻고 아무도 깨우지 않는다. 「돌아가는 방법」은 카드의 에이전트를 깨우고 30분 뒤에도
//!   그대로면 다시 묻는다. 「멈추기」는 서버가 위임을 닫고 도는 턴을 끊는다([`run_stops`]).
//! - 답하거나 닫는 것은 받는 사람만 한다. 에이전트의 새 카드(`supersedes`)·카드 링크를 적은 글·묶음 줄 닫기는 이 카드를 닫지 않는다.
//! - 답하기 전에 풀리면 카드를 닫고 「풀렸습니다」 한 줄을 남긴다. 아무도 깨우지 않는다.
//! - 던지지 않는다. 카드 하나의 실패는 그 카드만 건너뛰고 다음 훑기가 다시 본다. 로그에는 오류 종류만 남긴다.
use super::ask_sync::{announce_updated, sync_ask_mirrors};
use super::audience::audience_for;
use super::delegation_stuck::{self, Held, Now};
use super::msg_post::{
    BeforeCommit, Origin, Outcome, PostBody, PostState, channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::msg_read::visible_sql;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::borrow::Cow;
use std::sync::OnceLock;

/// 카드 글 meta 의 표지 칸.
pub const META_KEY: &str = "stuckCard";
pub const OPTION_WAIT: &str = "wait";
pub const OPTION_DETOUR: &str = "detour";
pub const OPTION_STOP: &str = "stop";
/// 서버가 닫은 카드의 표지 `stuckCard.ended` — 막힌 곳이 풀려서, 일이나 PR 이 끝나서. `ask.closedReason` 은 둘 다 `expired` 다(옛 앱도 아는 값).
pub const ENDED_RESOLVED: &str = "resolved";
pub const ENDED_OVER: &str = "over";

/// 글 올리기·카드 답·정리 권한 위에 이 카드가 더 쓰는 것(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("delegation_card", "SELECT"),
    ("delegation_card", "INSERT"),
    ("delegation_card", "UPDATE"),
    ("delegation_card", "DELETE"),
    ("account", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_wake", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기동 때 권한이 다 있으면 켠다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 지금 카드를 세우는가.
pub fn on() -> bool {
    POOL.get().is_some()
        && delegation_stuck::on()
        && super::switches::read(&super::switches::STUCK_CARD) == "on"
}

/// 세울 때가 된 막힌 자리 — 위임마다 하나, PR 의 자리가 먼저다. 열린 카드가 있거나, 「멈추기」를 골랐거나, 다시 물을 때가 안 됐으면 없다.
/// 돌려주는 칸: 자리 id, 위임, 자리, 단계, 까닭, 막힌 때(ms), 이 막힘으로 이미 물었나.
const DUE_SQL: &str = "select distinct on (b.delegation_id) b.id::text, b.delegation_id::text, b.place, b.stage, b.why, \
        (extract(epoch from b.blocked_since) * 1000)::int8, \
        exists (select 1 from delegation_card c where c.block_id = b.id and c.ended_how = 'answered') \
   from delegation_block b join team_delegation d on d.id = b.delegation_id \
  where b.cleared_at is null and b.blocked_since <= now() - interval '30 minutes' \
    and d.origin_requester_id is not null and d.origin_root_id is not null and d.origin_channel_id is not null \
    and not exists (select 1 from delegation_card c \
          where (c.place = b.place or c.delegation_id = b.delegation_id or c.block_id = b.id) \
            and (c.ended_at is null or c.ask_again_at > now() or (c.answer = 'stop' and c.delegation_id = b.delegation_id) \
              or (c.ended_how in ('answered', 'gone') and c.ask_again_at is null and c.block_id = b.id))) \
  order by b.delegation_id, (b.stage = 'agent'), b.blocked_since, b.id limit 200";

/// 카드가 설 자리 — `$1` 위임. 처음 요청한 스레드와 사람, 처음 일을 받은 에이전트(위임 사슬의 맨 위. 그 에이전트가 없으면 넘긴 쪽)가 모두
/// 살아 있을 때만 한 줄이다. 채널을 보는지는 [`sees`] 가 따로 본다. 마지막 칸은 처음 요청한 스레드를 보는 사람이 모두 작업 채널도 보는가.
const PLACE_SQL: &str = "with recursive up as ( \
       select d.id, d.parent_delegation_id, d.lead_account_id, 0 as n from team_delegation d where d.id = $1::uuid \
       union all \
       select p.id, p.parent_delegation_id, p.lead_account_id, up.n + 1 from up join team_delegation p on p.id = up.parent_delegation_id \
         join team_delegation me on me.id = $1::uuid and me.origin_root_id = p.origin_root_id where up.n < 16 \
     ) select o.id::text, r.id::text, h.id::text, a.id::text, w.id::text, t.id::text, \
          (w.id = o.id or (w.kind = 'standard' and w.visibility = 'public')) \
     from team_delegation d \
     join account h on h.id = d.origin_requester_id and h.kind = 'human' and h.deleted_at is null and h.disabled_at is null \
     join channel o on o.id = d.origin_channel_id and o.archived_at is null \
     join message r on r.id = d.origin_root_id and r.channel_id = o.id and r.deleted_at is null \
     join channel w on w.id = d.channel_id \
     join message t on t.id = d.thread_root_id and t.deleted_at is null \
     join lateral (select x.id from up join account x on x.id = up.lead_account_id \
           where x.kind = 'agent' and x.deleted_at is null and x.disabled_at is null order by up.n desc limit 1) a on true \
    where d.id = $1::uuid";

/// 자리의 PR 과, 그 PR 을 읽는 에이전트와 시킨 사람 — `$1` 위임, `$2` 자리.
const PR_SQL: &str = "select substr(p.scope, 6), p.number, p.agent_account_id::text, p.requester_account_id::text, d.channel_id::text \
   from delegation_pr p join team_delegation d on d.id = p.delegation_id \
  where p.delegation_id = $1::uuid and p.state = 'open' \
    and $2 like 'pr:%' and $2 = 'pr:' || substr(p.scope, 6) || '#' || p.number || ':' || split_part($2, ':', 3)";

/// 자리를 먼저 잡는다 — `$1` 막힌 자리, `$2` 위임, `$3` 받는 사람. 그 사이 풀렸거나 이미 열린 카드가 있으면 없다.
const CLAIM_SQL: &str = "with b as (select id, place from delegation_block where id = $1::uuid and delegation_id = $2::uuid \
          and cleared_at is null for update) \
     insert into delegation_card (delegation_id, block_id, place, recipient_id) select $2::uuid, b.id, b.place, $3::uuid from b \
     on conflict do nothing returning id::text";

/// 글을 올리다 끊긴 자리 — 글이 섰으면 잇고, 아니면 [`DROP_CLAIM_SQL`] 이 지운다.
const FIND_POSTED_SQL: &str = "update delegation_card c set message_id = m.id from team_delegation d, message m \
      where c.message_id is null and c.ended_at is null and d.id = c.delegation_id and m.thread_root_id = d.origin_root_id \
        and m.meta->'stuckCard'->>'id' = c.id::text";
const DROP_CLAIM_SQL: &str = "delete from delegation_card where message_id is null and raised_at < now() - interval '2 minutes'";

/// 열린 카드마다 지금 — (카드, 위임, 자리, 글, 막힘이 이 위임에서 아직 열려 있나, 풀린 길, 글이 지워졌나, 답했나, 닫힌 까닭).
const OPEN_SQL: &str = "select c.id::text, c.delegation_id::text, c.place, c.message_id::text, \
        b.cleared_at is null and b.delegation_id = c.delegation_id and b.place = c.place, b.cleared_how, \
        m.id is null or m.deleted_at is not null, m.meta->'ask'->>'answeredWith' is not null, m.meta->'ask'->>'closedReason' \
   from delegation_card c join delegation_block b on b.id = c.block_id left join message m on m.id = c.message_id \
  where c.ended_at is null and c.message_id is not null";

/// 답 없이 끝난 카드 — `$1` 카드, `$2` 끝난 길, `$3` 답 칸, `$4` 다시 묻기까지의 분(비면 다시 묻지 않는다).
const END_SQL: &str = "update delegation_card set ended_at = now(), ended_how = $2, answer = coalesce($3, answer), \
        ask_again_at = now() + make_interval(mins => $4::int) where id = $1::uuid and ended_at is null";

/// 카드 글을 닫는다 — `$1` 글, `$2` 표지 `ended`. 답이나 닫힘이 먼저 적혔으면 0줄이다.
const CLOSE_POST_SQL: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,closedAt}', to_jsonb(now())), \
        '{ask,closedReason}', '\"expired\"'), '{stuckCard,ended}', to_jsonb($2::text)) \
      where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null";

/// 답을 적는다 — `$1` 글, `$2` 답, `$3` 다시 묻기까지의 분. 보류·글로 답해 닫힌 카드의 늦은 답도 여기로 온다.
const ANSWER_SQL: &str = "update delegation_card set answer = $2, answered_at = now(), ended_at = coalesce(ended_at, now()), \
        ended_how = 'answered', ask_again_at = now() + make_interval(mins => $3::int) where message_id = $1::uuid";

/// 아직 처리하지 않은 「멈추기」 — (카드, 위임, 답한 사람, 그 handle, admin 인가).
const STOPS_SQL: &str = "select c.id::text, c.delegation_id::text, a.id::text, a.handle, a.is_admin \
   from delegation_card c join account a on a.id = c.recipient_id \
  where c.answer = 'stop' and c.stopped_at is null and a.deleted_at is null and a.disabled_at is null \
  order by c.answered_at limit 50";

/// `$1` 이 위임 `$2` 의 담당 모두의 소유자이거나 admin 인가.
const OWNS_SQL: &str = "select a.is_admin or not exists (select 1 from team_delegation_item i \
          left join agent_config g on g.account_id = i.delegate_account_id \
         where i.delegation_id = $2::uuid and g.owner_account_id is distinct from a.id) \
   from account a where a.id = $1::uuid and a.kind = 'human' and a.deleted_at is null and a.disabled_at is null";

/// 에이전트 `$1` 의 한도가 풀리는 때(ms) — 걸려 있는 한도 대기 가운데 가장 이른 것.
const QUOTA_SQL: &str = "select (extract(epoch from min(w.wake_at)) * 1000)::int8 from agent_wake w join message m on m.id = w.message_id \
      where w.account_id = $1::uuid and w.fired_at is null and w.canceled_at is null and m.meta->'wake' ? 'quotaWait'";

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!("stuck card: {what} skipped ({})", crate::db_trace::kind(e));
}

/// 멈출 권리가 어디서 오나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Right {
    /// 그 사람이 시킨 위임이다 — 그 사람이 시킨 것에만 닿는다.
    Requester,
    /// 담당 모두의 소유자이거나 admin 이다.
    Owner,
}

/// `who` 가 위임 `d` 를 멈출 수 있나. 처음 요청한 사람 칸(`origin_*`)은 보지 않는다 — 멈추기 단추와 같은 두 근거뿐이다.
pub(super) async fn stop_right(
    conn: &mut PgConnection,
    who: &str,
    d: &str,
) -> sqlx::Result<Option<Right>> {
    if !super::cancel_requester::only_theirs(&mut *conn, vec![d.to_owned()], who)
        .await?
        .is_empty()
    {
        return Ok(Some(Right::Requester));
    }
    let owns: Option<bool> = sqlx::query_scalar(OWNS_SQL)
        .bind(who)
        .bind(d)
        .fetch_optional(conn)
        .await?;
    Ok((owns == Some(true)).then_some(Right::Owner))
}

/// 이 카드에 이 사람이 이 답을 할 수 있나 — 받는 사람만이고, 「멈추기」는 멈출 권리가 지금도 있어야 한다.
pub(super) async fn may_answer(
    conn: &mut PgConnection,
    message: &str,
    actor: &str,
    option: &str,
) -> sqlx::Result<bool> {
    let row: Option<(String, String)> = sqlx::query_as(
        "select delegation_id::text, recipient_id::text from delegation_card where message_id = $1::uuid",
    )
    .bind(message)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((d, recipient)) = row else {
        return Ok(false);
    };
    if recipient != actor {
        return Ok(false);
    }
    Ok(option != OPTION_STOP || stop_right(conn, actor, &d).await?.is_some())
}

/// 답의 뜻(순수) — (적을 답, 다시 묻기까지의 분, 카드의 에이전트를 깨우나).
fn meaning(option: &str) -> (&'static str, Option<i32>, bool) {
    match option {
        OPTION_WAIT => ("wait", Some(60), false),
        OPTION_STOP => ("stop", None, false),
        OPTION_DETOUR => ("detour", Some(30), true),
        _ => ("text", Some(60), true),
    }
}

/// 답이 적힌 뒤 같은 트랜잭션에서 부른다. 돌려주는 값은 카드의 에이전트를 깨울 것인가.
pub(super) async fn on_answer(
    conn: &mut PgConnection,
    message: &str,
    option: &str,
) -> sqlx::Result<bool> {
    let (answer, again, wake) = meaning(option);
    sqlx::query(ANSWER_SQL)
        .bind(message)
        .bind(answer)
        .bind(again)
        .execute(conn)
        .await?;
    Ok(wake)
}

/// 막힌 곳 한 마디 — 에이전트도 읽는 고정 문장이다. 화면은 표지로 앱 언어를 고른다.
fn stage_text(stage: &str, why: Option<&str>) -> &'static str {
    match (stage, why) {
        ("checks", _) => "PR 체크 실패",
        ("conflict", _) => "main 과 충돌",
        ("queue", _) => "머지 큐에서 빠짐",
        ("review", _) => "검토에서 막힘",
        ("merge", _) => "머지 거절",
        (_, Some("quota")) => "담당 에이전트가 사용 한도에 걸림",
        (_, Some("failed")) => "담당 에이전트가 못 했다고 알림",
        _ => "담당 에이전트가 말없이 멈춤",
    }
}

/// 막힌 길이 — 60분부터 「1시간 35분」, 24시간부터 「1일 1시간」. 둘째 칸이 0 이면 뺀다.
pub(super) fn span_text(minutes: i64) -> String {
    let (big, small) = match minutes {
        ..60 => return format!("{minutes}분"),
        60..1440 => ((minutes / 60, "시간"), (minutes % 60, "분")),
        _ => ((minutes / 1440, "일"), (minutes / 60 % 24, "시간")),
    };
    match small {
        (0, _) => format!("{}{}", big.0, big.1),
        (n, unit) => format!("{}{} {n}{unit}", big.0, big.1),
    }
}

/// 카드에 실을 사실.
#[derive(Debug, Clone, Default)]
struct Facts {
    id: String,
    /// 답할 사람 — 처음 요청한 사람.
    to: String,
    stage: String,
    why: Option<String>,
    since_ms: i64,
    minutes: i64,
    again: bool,
    /// 카드의 에이전트가 한도에 걸려 있으면 풀리는 때.
    quota_until_ms: Option<i64>,
    /// 카드의 에이전트가 한도에 걸려 있나.
    quota: bool,
    /// 처음 요청한 스레드를 보는 사람이 모두 작업 채널도 볼 때만 채운다.
    pr: Option<(String, i32)>,
    thread: Option<String>,
    hidden: bool,
    can_stop: bool,
}

/// 본문 끝에 붙는, 깨어난 에이전트에게 하는 말.
const AGENT_NOTE: &str = "\n「돌아가는 방법 찾기」로 깨어난 에이전트는 막힌 곳을 피해 끝낼 방법을 찾아 진행하고, 사람이 정할 것이 있으면 카드(message.ask)로 묻는다. \
     이 카드의 답은 머지나 명령의 허락이 아니다.";
const THREAD_LINE: &str = "작업 스레드: harkroom://message/";

fn body_of(f: &Facts) -> String {
    let mut at = stage_text(&f.stage, f.why.as_deref()).to_owned();
    if let Some((repo, n)) = &f.pr {
        at = format!("{at} · {repo}#{n}");
    }
    let mut out = format!(
        "⏳ 맡긴 일이 {}째 막혀 있습니다\n막힌 곳: {at}",
        span_text(f.minutes)
    );
    if let Some(t) = &f.thread {
        out.push_str(&format!("\n{THREAD_LINE}{t}"));
    }
    if f.hidden {
        out.push_str(
            "\n이 채널에 작업 채널을 못 보는 사람이 있을 수 있어 자세한 내용은 싣지 않았습니다.",
        );
    }
    if f.quota {
        out.push_str("\n「돌아가는 방법 찾기」를 골라도, 방법을 찾을 에이전트의 사용 한도가 풀린 뒤에야 시작합니다.");
    }
    out.push_str(AGENT_NOTE);
    out
}

/// 본문에서 사람이 읽을 것만 — 푸시 미리보기용(앱은 표지로 다시 적는다). 이 카드의 본문이 아니면 그대로 돌려준다.
pub fn people_text(body: &str) -> Cow<'_, str> {
    let Some(rest) = body.strip_suffix(AGENT_NOTE) else {
        return Cow::Borrowed(body);
    };
    let lines: Vec<&str> = rest
        .split('\n')
        .filter(|l| !l.starts_with(THREAD_LINE))
        .collect();
    Cow::Owned(lines.join("\n"))
}

fn meta_of(f: &Facts) -> Map<String, Value> {
    let mut options = vec![
        json!({ "id": OPTION_WAIT, "label": "더 기다리기", "hint": "1시간 뒤에도 막혀 있으면 다시 묻습니다" }),
        json!({ "id": OPTION_DETOUR, "label": "돌아가는 방법 찾기", "hint": "에이전트를 깨워 다른 방법을 찾게 합니다. 30분 뒤에도 그대로면 다시 묻습니다" }),
    ];
    if f.can_stop {
        options.push(json!({ "id": OPTION_STOP, "label": "멈추기", "hint": "이 일을 닫고, 도는 작업이 있으면 끊습니다" }));
    }
    let mut mark = json!({ "id": f.id, "stage": f.stage, "since": iso_ms(f.since_ms), "minutes": f.minutes, "again": f.again });
    let mut put = |k: &str, v: Value| mark[k] = v;
    if let Some(w) = &f.why {
        put("why", json!(w));
    }
    if f.quota {
        put("quota", json!(true));
    }
    if let Some(at) = f.quota_until_ms {
        put("quotaUntil", json!(iso_ms(at)));
    }
    if let Some((repo, n)) = &f.pr {
        put("pr", json!({ "repo": repo, "number": n }));
    }
    if let Some(t) = &f.thread {
        put("threadId", json!(t));
    }
    if f.hidden {
        put("hidden", json!(true));
    }
    let mut meta = Map::new();
    meta.insert("kind".into(), json!("ask"));
    meta.insert(
        "ask".into(),
        json!({ "options": options, "to": { "kind": "account", "accountId": f.to }, "prompt": "어떻게 할까요?" }),
    );
    meta.insert(META_KEY.into(), mark);
    meta
}

pub(super) async fn sees(pool: &PgPool, who: &str, channel: &str) -> sqlx::Result<bool> {
    let v: Option<bool> = sqlx::query_scalar(visible_sql())
        .bind(who)
        .bind(channel)
        .fetch_optional(pool)
        .await?;
    Ok(v == Some(true))
}

type Due = (String, String, String, String, Option<String>, i64, bool);
type Spot = (String, String, String, String, String, String, bool);

fn state(pool: &PgPool) -> PostState {
    PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: false,
    }
}

/// 처음 요청한 스레드에 글 하나. 올라간 글의 id 와 이미 알림을 받은 사람들. `hook` 이 거절하면 글도 없다.
#[allow(clippy::too_many_arguments)]
pub(super) async fn post(
    pool: &PgPool,
    channel: &str,
    root: &str,
    author: &str,
    body: String,
    meta: Map<String, Value>,
    quiet: bool,
    hook: Option<&dyn BeforeCommit>,
) -> sqlx::Result<Option<(String, Vec<String>)>> {
    let audience = audience_for(pool, channel).await?.to_json();
    let is_dm = channel_is_dm(pool, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        meta,
        server_notice: true,
        no_mentions: true,
        // 진행 줄은 머리 주인에게 알리지 않는다.
        progress: quiet,
        lane_cause: Some(root.to_owned()),
        before_commit: hook,
        ..Origin::default()
    };
    let st = state(pool);
    let out = post_in_tx(
        &st, channel, author, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let Outcome::Posted { row, notified, .. } = out else {
        return Ok(None);
    };
    let id = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|m| m.get("id").and_then(Value::as_str).map(str::to_owned));
    Ok(id.map(|id| (id, notified)))
}

/// 막힌 자리 하나에 카드를 세운다. 세우지 않았으면 까닭.
async fn raise(pool: &PgPool, due: &Due) -> sqlx::Result<Result<(), &'static str>> {
    let (block, d, place, stage, why, since_ms, again) = due;
    let spot: Option<Spot> = sqlx::query_as(PLACE_SQL)
        .bind(d)
        .fetch_optional(pool)
        .await?;
    let Some((channel, root, person, author, work_channel, thread, wide)) = spot else {
        return Ok(Err("gone"));
    };
    if !sees(pool, &person, &channel).await? || !sees(pool, &author, &channel).await? {
        return Ok(Err("no_access"));
    }
    // 작업 채널에서 나간 사람에게는 그 일의 소식을 보내지 않는다.
    if !sees(pool, &person, &work_channel).await? {
        return Ok(Err("no_access"));
    }
    let mut pr = None;
    if stage != "agent" {
        let row: Option<(String, i32, String, Option<String>, String)> = sqlx::query_as(PR_SQL)
            .bind(d)
            .bind(place)
            .fetch_optional(pool)
            .await?;
        let Some((repo, number, reader, asker, ch)) = row else {
            return Ok(Err("pr_gone"));
        };
        if !super::pr_watch_status::repo_readable(pool, &reader, &repo, &ch, asker).await? {
            return Ok(Err("not_granted"));
        }
        pr = Some((repo, number));
    }
    // 맨 마지막에 다시 읽는다 — 위의 확인을 하는 사이 풀렸을 수 있다.
    match Now::read(pool).await?.held(d, place) {
        None => return Ok(Err("not_stuck")),
        Some(Held { card: true, .. }) => return Ok(Err("card_open")),
        Some(_) => {}
    }
    let quota: Option<i64> = sqlx::query_scalar(QUOTA_SQL)
        .bind(&author)
        .fetch_one(pool)
        .await?;
    let can_stop = {
        let mut conn = pool.acquire().await?;
        stop_right(&mut conn, &person, d).await?.is_some()
    };
    let claimed: Option<String> = sqlx::query_scalar(CLAIM_SQL)
        .bind(block)
        .bind(d)
        .bind(&person)
        .fetch_optional(pool)
        .await?;
    let Some(card) = claimed else {
        return Ok(Err("taken"));
    };
    let facts = Facts {
        id: card.clone(),
        to: person.clone(),
        stage: stage.clone(),
        why: why.clone(),
        since_ms: *since_ms,
        minutes: (now_ms() - since_ms).max(0) / 60_000,
        again: *again,
        quota_until_ms: quota.filter(|at| *at > now_ms()),
        quota: quota.is_some(),
        pr: pr.filter(|_| wide),
        thread: wide.then(|| thread.clone()),
        hidden: !wide,
        can_stop,
    };
    let posted = post(
        pool,
        &channel,
        &root,
        &author,
        body_of(&facts),
        meta_of(&facts),
        false,
        None,
    )
    .await;
    let (message, notified) = match posted {
        Ok(Some(p)) => p,
        // 올리지 못했으면 자리를 놓는다. 글이 섰는지 모르는 오류는 다음 훑기가 가린다([`FIND_POSTED_SQL`]).
        Ok(None) => {
            sqlx::query("delete from delegation_card where id = $1::uuid and message_id is null")
                .bind(&card)
                .execute(pool)
                .await?;
            return Ok(Err("refused"));
        }
        Err(e) => return Err(e),
    };
    sqlx::query("update delegation_card set message_id = $2::uuid where id = $1::uuid")
        .bind(&card)
        .bind(&message)
        .execute(pool)
        .await?;
    if !notified.contains(&person) {
        sqlx::query(super::permission_card::enqueue_ask_push_sql())
            .bind(&person)
            .bind(&message)
            .execute(pool)
            .await?;
    }
    Ok(Ok(()))
}

type OpenCard = (
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    bool,
    bool,
    Option<String>,
);

async fn end(
    conn: &mut PgConnection,
    card: &str,
    how: &str,
    answer: Option<&str>,
    again: Option<i32>,
) -> sqlx::Result<()> {
    sqlx::query(END_SQL)
        .bind(card)
        .bind(how)
        .bind(answer)
        .bind(again)
        .execute(conn)
        .await
        .map(|_| ())
}

/// 열린 카드 하나를 지금에 맞춘다 — 사람이 닫았거나 글이 지워졌으면 적고, 막힘이 풀렸으면 카드를 닫는다.
async fn settle(pool: &PgPool, now: &Now, c: &OpenCard) -> sqlx::Result<()> {
    let (card, d, place, message, open, cleared, deleted, answered, closed) = c;
    let mut tx = pool.begin().await?;
    if *deleted {
        end(&mut tx, card, "gone", None, None).await?;
        return tx.commit().await;
    }
    if *answered {
        end(&mut tx, card, "answered", Some("text"), Some(60)).await?;
        return tx.commit().await;
    }
    if let Some(reason) = closed {
        // 「답하지 않기」면 같은 막힘으로 다시 묻지 않는다. 보류·글로 한 답은 「더 기다리기」와 같다.
        let again = (reason != "declined").then_some(60);
        end(&mut tx, card, "answered", Some("closed"), again).await?;
        return tx.commit().await;
    }
    if *open && now.held(d, place).is_some() {
        return Ok(());
    }
    let resolved = !*open && matches!(cleared.as_deref(), Some("passed" | "moving"));
    let reason = if resolved { ENDED_RESOLVED } else { ENDED_OVER };
    let done = sqlx::query(CLOSE_POST_SQL)
        .bind(message)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        // 그 사이 사람이 답했다 — 답이 이긴다.
        return Ok(());
    }
    end(
        &mut tx,
        card,
        if resolved { "cleared" } else { "over" },
        None,
        None,
    )
    .await?;
    announce_updated(&mut tx, message).await?;
    sync_ask_mirrors(&mut tx, "stuck card", message).await?;
    tx.commit().await?;
    if resolved {
        let at: Option<(String, String, String)> = sqlx::query_as(
            "select m.channel_id::text, m.thread_root_id::text, m.author_id::text from message m \
               join channel c on c.id = m.channel_id and c.archived_at is null \
              where m.id = $1::uuid and m.deleted_at is null and m.thread_root_id is not null",
        )
        .bind(message)
        .fetch_optional(pool)
        .await?;
        if let Some((channel, root, author)) = at {
            let mut meta = Map::new();
            meta.insert("stuckResolved".into(), json!({ "cardId": message }));
            let body = format!("✓ 막힌 곳이 풀렸습니다 — harkroom://message/{message}");
            post(pool, &channel, &root, &author, body, meta, true, None).await?;
        }
    }
    Ok(())
}

/// 「멈추기」 하나 — 권리를 다시 보고, 위임을 닫고, 그 위임으로 도는 턴과 아래로 넘긴 일을 끊는다. 여러 번 불려도 같다.
async fn stop(
    pool: &PgPool,
    (card, d, who, handle, _): &(String, String, String, String, bool),
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let at: Option<(String, String, bool)> = sqlx::query_as(
        "select lead_account_id::text, thread_root_id::text, notified_at is null from team_delegation where id = $1::uuid for no key update",
    )
    .bind(d)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((lead, thread, live)) = at else {
        return Ok(());
    };
    let right = stop_right(&mut tx, who, d).await?;
    if right.is_some() && live {
        let mut out = super::wake_preempt::Preempted::default();
        super::turn_settle::close_led(&mut tx, d, &mut out).await?;
        super::wake_preempt::announce(&mut tx, &out).await?;
    }
    tx.commit().await?;
    if let Some(right) = right {
        let requester = right == Right::Requester;
        if let Some(hub) = super::relay::process_relay() {
            super::cancel_down::cut(
                &hub,
                pool,
                super::cancel_down::By {
                    id: who,
                    handle,
                    ip: None,
                    requester,
                    mention: true,
                },
                &lead,
                &thread,
                super::cancel_down::Led {
                    ids: vec![d.clone()],
                    scoped: true,
                    by_lease: false,
                },
                false,
                (true, false),
            )
            .await;
        }
        // 이미 끝난 위임이면 위의 끊기가 닿지 않는다 — 그 위임의 일로 담당에게 건 예약과 PR 감시를 닫는다.
        if requester {
            let agents: Vec<String> = sqlx::query_scalar(
                "select delegate_account_id::text from team_delegation_item where delegation_id = $1::uuid",
            )
            .bind(d)
            .fetch_all(pool)
            .await?;
            for agent in &agents {
                super::requester_wakes::close(
                    pool,
                    super::requester_wakes::Scope {
                        agent,
                        thread: &thread,
                        who,
                        delegation: Some(d),
                    },
                )
                .await;
            }
        }
    }
    sqlx::query("update delegation_card set stopped_at = now() where id = $1::uuid")
        .bind(card)
        .execute(pool)
        .await
        .map(|_| ())
}

/// 고른 「멈추기」를 처리한다. 스위치를 꺼도 이미 고른 것은 처리한다.
pub async fn run_stops(pool: &PgPool) -> sqlx::Result<()> {
    let rows: Vec<(String, String, String, String, bool)> =
        sqlx::query_as(STOPS_SQL).fetch_all(pool).await?;
    for row in &rows {
        if let Err(e) = stop(pool, row).await {
            skipped("stop", &e);
        }
    }
    Ok(())
}

/// 답이 커밋된 뒤 곧바로 [`run_stops`] 를 요청 밖에서 돌린다.
pub(super) fn stop_soon() {
    if let Some(pool) = POOL.get().cloned() {
        tokio::spawn(async move {
            if let Err(e) = run_stops(&pool).await {
                skipped("stop", &e);
            }
        });
    }
}

/// 한 번 훑는다 — 고른 멈추기, 열린 카드 맞추기, 새 카드 순서다. 권한이 없으면 아무 문장도 돌지 않고, 스위치만 꺼져 있으면 새 카드를 세우지 않는다.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    if POOL.get().is_none() {
        return Ok(());
    }
    run_stops(pool).await?;
    if !delegation_stuck::on() {
        return Ok(());
    }
    sqlx::query(FIND_POSTED_SQL).execute(pool).await?;
    sqlx::query(DROP_CLAIM_SQL).execute(pool).await?;
    let open: Vec<OpenCard> = sqlx::query_as(OPEN_SQL).fetch_all(pool).await?;
    if !open.is_empty() {
        let now = Now::read(pool).await?;
        for c in &open {
            if let Err(e) = settle(pool, &now, c).await {
                skipped("settle", &e);
            }
        }
    }
    if !on() {
        return Ok(());
    }
    let due: Vec<Due> = sqlx::query_as(DUE_SQL).fetch_all(pool).await?;
    for d in &due {
        match raise(pool, d).await {
            Ok(Ok(())) => {}
            // 까닭 낱말만 — 어느 위임인지는 적지 않는다.
            Ok(Err(why)) => eprintln!("stuck card: not raised ({why})"),
            Err(e) => skipped("raise", &e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            id: "c".into(),
            to: "h".into(),
            stage: "checks".into(),
            minutes: 31,
            pr: Some(("o/r".into(), 7)),
            thread: Some("t".into()),
            can_stop: true,
            ..Facts::default()
        }
    }

    #[test]
    fn the_push_preview_has_only_what_people_read() {
        let f = Facts {
            thread: Some("00000000-0000-4000-8000-000000000001".into()),
            ..facts()
        };
        let text = people_text(&body_of(&f)).into_owned();
        assert!(body_of(&f).contains("message.ask") && body_of(&f).contains("harkroom://"));
        assert!(
            text.starts_with('⏳') && text.contains("막힌 곳: ") && text.contains("o/r#7"),
            "{text}"
        );
        assert!(
            !text.contains("message.ask") && !text.contains("harkroom://"),
            "{text}"
        );
        assert_eq!(people_text("그냥 글"), "그냥 글");
    }

    #[test]
    fn only_a_detour_or_a_written_answer_wakes_the_agent() {
        assert_eq!(meaning(OPTION_WAIT), ("wait", Some(60), false));
        assert_eq!(meaning(OPTION_DETOUR), ("detour", Some(30), true));
        assert_eq!(meaning(OPTION_STOP), ("stop", None, false));
        assert_eq!(
            meaning(super::super::ask::ASK_TEXT_OPTION_ID),
            ("text", Some(60), true)
        );
    }

    #[test]
    fn the_card_is_addressed_to_the_person_who_asked() {
        let to = &meta_of(&facts())["ask"]["to"];
        assert_eq!(*to, json!({ "kind": "account", "accountId": "h" }));
    }

    #[test]
    fn a_long_block_is_told_in_two_units() {
        for (m, want) in [
            (31, "31분"),
            (60, "1시간"),
            (95, "1시간 35분"),
            (1440, "1일"),
            (1500, "1일 1시간"),
        ] {
            assert_eq!(span_text(m), want);
        }
    }

    #[test]
    fn the_stop_button_is_there_only_with_the_right_to_stop() {
        let ids = |f: &Facts| {
            let m = meta_of(f);
            m["ask"]["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&facts()), [OPTION_WAIT, OPTION_DETOUR, OPTION_STOP]);
        let without = Facts {
            can_stop: false,
            ..facts()
        };
        assert_eq!(ids(&without), [OPTION_WAIT, OPTION_DETOUR]);
    }

    #[test]
    fn a_hidden_card_names_neither_the_pr_nor_the_thread() {
        let f = Facts {
            pr: None,
            thread: None,
            hidden: true,
            ..facts()
        };
        let all = format!("{}{}", body_of(&f), Value::Object(meta_of(&f)));
        assert!(
            !all.contains("o/r") && !all.contains("harkroom://"),
            "{all}"
        );
        assert!(body_of(&facts()).contains("o/r#7"));
    }
}
