//! 읽기 범위 = 에이전트와 시킨 사람이 **둘 다** 볼 수 있는 곳 — 스위치 `HARKROOM_PRINCIPAL_READ`
//! ([`super::switches::PRINCIPAL_READ`], 기본 꺼짐).
//!
//! 켜면 소유자 아닌 사람이 시킨 턴의 MCP 읽기가 그 사람에게도 보이는 채널로 좁아진다. 시킨 사람은 임대에 적은 지금 값
//! (`secret_turn_lease.principal_account_id`)이고, 에이전트가 이어 부른 일은 처음 시킨 사람을 따른다. 소유자가 시킨 일은 그대로다.
//!
//! - 채널·스레드·첨부 하나를 짚는 도구는 부르기 전에 거절한다([`refuse`], [`GATED`]).
//! - 여러 채널을 훑는 도구는 답을 좁힌다([`narrowed`], [`NARROWED`]).
//! - 첨부 미리보기 토큰은 내주지 않는다([`refuse_preview`]).
//! - 접힌 예약을 돌려주는 답은 시킨 사람도 보는 곳의 것만 다 싣는다([`hide_wakes`]).
//! - 임대가 없으면 원인 글에서 시킨 사람을 읽는다. 그래도 모르면 소유자 쪽만 쓴 스레드에서는 예전 그대로 두고 수를 세고
//!   ([`render`]), 아니면 거절한다 — 기억 지키기([`super::owner_memory`])와 같은 기준이다.
//! - 러너가 스스로 하는 요청(턴 표지 없음)은 턴이 아니라 그대로 두고 따로 센다.
//! - 판정에 필요한 값을 읽지 못하면 닫는다.
use super::mcp::writes::McpWrites;
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// 시킨 사람이 볼 수 없는 곳을 짚은 읽기의 거절 코드.
pub const CODE: &str = "asker_cannot_see";

/// 시킨 사람을 확인하지 못한 턴의 거절 코드.
pub const UNKNOWN_CODE: &str = "asker_unknown";

/// 인자가 짚은 채널·스레드·첨부를 시킨 사람도 보는지 먼저 확인하는 도구. `thread.*` 쓰기도 넣는다 — 거절·확인 답에 지금 값
/// (메모 글·인계 칸·제목)이 실린다. `inbox.poll` 은 에이전트에게 온 모든 글의 목록이라 통째로 거절한다.
/// `message.askBundle` 은 짚은 카드의 물음·선택지가 묶음 글에 실리고, 묶음을 고치는 부름은 둘 다 묶음 글을 답으로 준다.
pub const GATED: &[&str] = &[
    "message.read",
    "channel.doc",
    "thread.note",
    "thread.plan",
    "thread.plan.item",
    "thread.decision",
    "thread.title",
    "thread.continue",
    "turn.credential",
    "attachment.fetch",
    "inbox.poll",
    "message.askBundle",
    "message.askBundleResolve",
];

/// 답을 시킨 사람도 보는 채널로 좁히는 도구. `thread.plan`·`thread.decision` 은 읽기만 — 다른 스레드에서 온 줄이 섞인다.
pub const NARROWED: &[&str] = &[
    "message.search",
    "channel.list",
    "thread.note.list",
    "grant.list",
    "thread.plan",
    "thread.decision",
];

/// 이 턴을 시킨 사람.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asker {
    Owner,
    /// 소유자가 아닌 사람들(보통 하나). 여럿이면 모두가 볼 수 있어야 한다.
    Others(Vec<String>),
    Unknown(Unknown),
}

/// 시킨 사람을 모르는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    NoCause,
    NoLease,
    Blank,
}

/// 이 에이전트에게 켜져 있는가. `agent` 는 인증된 계정이다.
pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::PRINCIPAL_READ, Some(agent)) == "on"
}

/// 이 도구의 답이 시킨 사람을 따라 달라지는가.
pub fn applies(tool: &str) -> bool {
    GATED.contains(&tool) || NARROWED.contains(&tool)
}

/// 원인 글로 난 임대마다 (시킨 사람, 소유자인가). `$1` 에이전트 · `$2` 원인 글.
const ASKERS_SQL: &str = "select distinct l.principal_account_id::text, \
            l.principal_account_id is not distinct from c.owner_account_id \
       from secret_turn_lease l left join agent_config c on c.account_id = l.agent_id \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid";

/// 임대에서 읽은 줄 → 시킨 사람(순수). 남이 하나라도 있으면 남의 일이고, 그다음은 빈 칸이 이긴다.
fn asker_of(rows: Vec<(Option<String>, bool)>) -> Asker {
    if rows.is_empty() {
        return Asker::Unknown(Unknown::NoLease);
    }
    let blank = rows.iter().any(|r| r.0.is_none());
    let others: Vec<String> = rows
        .into_iter()
        .filter(|r| !r.1)
        .filter_map(|r| r.0)
        .collect();
    if !others.is_empty() {
        Asker::Others(others)
    } else if blank {
        Asker::Unknown(Unknown::Blank)
    } else {
        Asker::Owner
    }
}

/// 이 턴을 시킨 사람을 읽는다. 임대가 없으면 원인 글에서 발급과 같은 계산으로 읽는다.
pub async fn asker(pool: &PgPool, agent: &str, cause: Option<&str>) -> sqlx::Result<Asker> {
    let Some(cause) = cause else {
        return Ok(Asker::Unknown(Unknown::NoCause));
    };
    let rows = sqlx::query_as(ASKERS_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_all(pool)
        .await?;
    let read = asker_of(rows);
    if read != Asker::Unknown(Unknown::NoLease) {
        return Ok(read);
    }
    Ok(
        match super::owner_memory::cause_principal(pool, agent, cause).await? {
            None => read,
            Some(p) if super::owner_memory::owner(pool, agent).await.as_ref() == Some(&p) => {
                Asker::Owner
            }
            Some(p) => Asker::Others(vec![p]),
        },
    )
}

/// 이 턴이 볼 수 있는 범위.
enum View {
    /// 예전 그대로. 시킨 사람을 모르고 통과했으면 그 까닭.
    All(Option<Unknown>),
    /// 이 사람들도 모두 보는 곳만.
    Both(Vec<String>),
    /// 시킨 사람을 모르고, 소유자 쪽만 쓴 스레드도 아니다.
    Closed,
}

async fn view(pool: &PgPool, agent: &str, cause: Option<&str>) -> sqlx::Result<View> {
    Ok(match (asker(pool, agent, cause).await?, cause) {
        (Asker::Owner, _) => View::All(None),
        (Asker::Others(a), _) => View::Both(a),
        (Asker::Unknown(_), Some(c))
            if super::owner_memory::cause_doubtful(pool, agent, c).await? =>
        {
            View::Closed
        }
        (Asker::Unknown(u), _) => View::All(Some(u)),
    })
}

/// 채널 별칭 `c` 를 `$n`(계정 id 들) 모두가 보는가 — SQL 식. 술어는 채널 가시성 골든 그대로다(admin 예외 없음).
pub fn all_see_expr(n: u8) -> String {
    let seen =
        super::channels::frag("channel_visible_c_p1uuid").replace("$1::uuid", "asker_vis.id");
    format!(
        "not exists (select 1 from unnest(${n}::uuid[]) as asker_vis(id) where not coalesce({seen}, false))"
    )
}

/// 그 채널을 모두가 보는가.
pub async fn all_see(pool: &PgPool, askers: &[String], channel: &str) -> sqlx::Result<bool> {
    for a in askers {
        if !super::channels::visible(pool, a, channel).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 라우트가 도구를 부르기 전에 본다 — `Err` 는 거절 답, `Ok` 는 답을 좁힐 사람들(비면 예전 그대로).
/// `runner` 는 러너가 스스로 하는 요청인가(`mcp::bg_claim::runner`).
pub async fn before(
    pool: &PgPool,
    agent: &str,
    cause: Option<&str>,
    runner: bool,
    tool: &str,
    args: &Value,
) -> Result<Vec<String>, String> {
    if !applies(tool) {
        return Ok(Vec::new());
    }
    if runner {
        RUNNER.fetch_add(1, Relaxed);
        return Ok(Vec::new());
    }
    let askers = match view(pool, agent, cause).await {
        Ok(View::All(unknown)) => {
            if let Some(u) = unknown {
                UNKNOWN[u as usize].fetch_add(1, Relaxed);
            }
            return Ok(Vec::new());
        }
        Ok(View::Both(a)) => a,
        Ok(View::Closed) => {
            REFUSED_UNKNOWN.fetch_add(1, Relaxed);
            return Err(super::mcp::tool_error(
                UNKNOWN_CODE,
                "이 턴을 시킨 사람을 확인하지 못해 읽을 수 없다 — 그 내용 없이 일하고 다시 부르지 마라",
            )
            .to_string());
        }
        Err(_) => return Err(lookup_failed()),
    };
    match refuse(pool, &askers, tool, args).await {
        Ok(false) => Ok(askers),
        Ok(true) => {
            REFUSED.fetch_add(1, Relaxed);
            Err(super::mcp::tool_error(
                CODE,
                "이 턴을 시킨 사람이 볼 수 없는 곳이라 읽을 수 없다 — 그 내용 없이 일하고 다시 부르지 마라",
            )
            .to_string())
        }
        Err(_) => Err(lookup_failed()),
    }
}

/// 인자가 짚은 곳에 시킨 사람이 못 보는 채널이 있는가. 꼴이 틀리거나 없는 id 는 막지 않는다 — 도구가 제 말로 거절한다.
async fn refuse(pool: &PgPool, askers: &[String], tool: &str, args: &Value) -> sqlx::Result<bool> {
    if !GATED.contains(&tool) {
        return Ok(false);
    }
    if tool == "inbox.poll" {
        return Ok(true);
    }
    let id = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .filter(|s| super::channels::is_uuid(s))
    };
    if tool == "message.askBundle" || tool == "message.askBundleResolve" {
        // 새 묶음을 세울 곳은 보지 않는다 — 사본이 실릴 카드와, 답에 실릴 있던 묶음이 선 곳을 본다.
        let cards = args
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| i.get("mirrorOf")?.as_str())
            .filter(|s| super::channels::is_uuid(s));
        let copied: Vec<&str> = id("bundleId").into_iter().chain(cards).collect();
        for message in copied {
            if let Some(ch) = channel_of(pool, message).await?
                && !all_see(pool, askers, &ch).await?
            {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let mut channels: Vec<String> = id("channelId").map(str::to_owned).into_iter().collect();
    for k in ["threadRootId", "fromRootId"] {
        if let Some(root) = id(k) {
            channels.extend(channel_of(pool, root).await?);
        }
    }
    if tool == "attachment.fetch"
        && let Some(att) = id("attachmentId")
    {
        let row: Option<Option<String>> = sqlx::query_scalar(
            "select m.channel_id::text from attachment a left join message m on m.id = a.message_id \
              where a.id = $1::uuid",
        )
        .bind(att)
        .fetch_optional(pool)
        .await?;
        match row {
            None => {}
            // 글에 안 붙은 파일은 어느 일에서 올렸는지 모른다.
            Some(None) => return Ok(true),
            Some(Some(ch)) => channels.push(ch),
        }
    }
    for ch in &channels {
        if !all_see(pool, askers, ch).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 그 글이 선 채널. 없는 글이면 `None`.
async fn channel_of(pool: &PgPool, message: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("select channel_id::text from message where id = $1::uuid")
        .bind(message)
        .fetch_optional(pool)
        .await
}

/// 답에 싣는 접힌 예약들(`turn.wake` 의 `replaced`·`message.report` 의 `foldedWakes`) — 예약이 걸린 곳과 보고처를 시킨 사람도 보면
/// 그대로, 아니면 `id`·`wakeAt` 만 남긴다. 접는 동작은 이미 끝났고 여기서는 답만 줄인다. 읽지 못하면 줄이는 쪽이다.
pub async fn hide_wakes(
    pool: &PgPool,
    agent: &str,
    cause: Option<&str>,
    wakes: Vec<String>,
) -> Vec<String> {
    if wakes.is_empty() || !on(agent) {
        return wakes;
    }
    let askers = match view(pool, agent, cause).await {
        Ok(View::All(_)) => return wakes,
        Ok(View::Both(a)) => Some(a),
        Ok(View::Closed) | Err(_) => None,
    };
    let mut out = Vec::with_capacity(wakes.len());
    for w in wakes {
        let v: Value = serde_json::from_str(&w).unwrap_or_default();
        let seen = match &askers {
            Some(a) => wake_seen(pool, a, &v).await.unwrap_or(false),
            None => false,
        };
        out.push(if seen {
            w
        } else {
            format!("{{\"id\":{},\"wakeAt\":{}}}", v["id"], v["wakeAt"])
        });
    }
    out
}

/// 예약의 대기 줄이 선 채널과 보고처 채널을 모두가 보는가.
async fn wake_seen(pool: &PgPool, askers: &[String], wake: &Value) -> sqlx::Result<bool> {
    let at = match wake["messageId"].as_str() {
        Some(m) => channel_of(pool, m).await?,
        None => None,
    };
    let Some(at) = at else { return Ok(false) };
    if !all_see(pool, askers, &at).await? {
        return Ok(false);
    }
    match wake.get("reportTo") {
        None => Ok(true),
        Some(r) => match r["channelId"].as_str() {
            Some(ch) => all_see(pool, askers, ch).await,
            None => Ok(false),
        },
    }
}

/// 여러 채널을 훑는 도구를 좁혀 답한다. `None` 은 「여기서 답할 도구가 아니다」 — 라우트가 보통 길로 잇는다.
pub async fn narrowed(
    pool: &PgPool,
    writes: &McpWrites,
    me: &Account,
    tool: &str,
    args: &Value,
    askers: &[String],
    side: &super::turn_principal::Side,
) -> Option<Option<String>> {
    use super::mcp::{plan_read, reads2, reads4, search, thread_decision, tools};
    Some(match tool {
        "message.search" => search::answer_for(pool, me, args, askers).await,
        "channel.list" => tools::channel_list(pool, me, args, askers).await,
        "thread.note.list" => reads2::thread_note_list(pool, me, args, askers, side).await,
        "grant.list" => reads4::answer_for(pool, me, tool, args, askers).await,
        "thread.plan" if writes.plan_read && args.get("plan").is_none() => {
            plan_read::answer_for(pool, me, args, askers).await
        }
        "thread.decision" if writes.plan_read => {
            thread_decision::answer_for(pool, writes.decision.as_ref(), me, args, askers, side)
                .await
        }
        _ => return None,
    })
}

/// 살아 있는 임대 가운데 소유자 아닌 사람이 시킨 것이 있는가. `$1` 에이전트.
const LIVE_OTHER_SQL: &str = "select exists (select 1 from secret_turn_lease l \
       left join agent_config c on c.account_id = l.agent_id \
      where l.agent_id = $1::uuid and l.ended_at is null and l.expires_at > now() \
        and l.principal_account_id is not null \
        and l.principal_account_id is distinct from c.owner_account_id)";

/// 살아 있는 임대 가운데 시킨 사람을 모르는 것의 스레드들. `$1` 에이전트.
const LIVE_BLANK_SQL: &str = "select distinct l.thread_root_id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.ended_at is null and l.expires_at > now() \
        and l.principal_account_id is null";

/// 미리보기 토큰을 내주지 않을 것인가. 그 에이전트가 지금 남이 시킨 일을 하나라도 돌고 있으면 내주지 않는다. 시킨 사람을 모르는 일은
/// 읽기([`view`])처럼 그 스레드가 [`super::owner_memory::doubtful`] 이면 남의 일로 본다.
/// 사람 계정·꺼짐은 늘 거짓이다.
pub async fn refuse_preview(pool: &PgPool, me: &Account) -> sqlx::Result<bool> {
    if me.kind != "agent" || !on(&me.id) {
        return Ok(false);
    }
    let mut other: bool = sqlx::query_scalar(LIVE_OTHER_SQL)
        .bind(&me.id)
        .fetch_one(pool)
        .await?;
    if !other {
        let blank: Vec<String> = sqlx::query_scalar(LIVE_BLANK_SQL)
            .bind(&me.id)
            .fetch_all(pool)
            .await?;
        other = !blank.is_empty()
            && !super::owner_memory::doubtful(pool, &me.id, &blank)
                .await?
                .is_empty();
    }
    if other {
        REFUSED.fetch_add(1, Relaxed);
    } else {
        PREVIEW.fetch_add(1, Relaxed);
    }
    Ok(other)
}

fn lookup_failed() -> String {
    super::mcp::tool_error(
        "internal",
        "could not tell who asked for this turn; nothing was read",
    )
    .to_string()
}

static UNKNOWN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static RUNNER: AtomicU64 = AtomicU64::new(0);
static PREVIEW: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static REFUSED_UNKNOWN: AtomicU64 = AtomicU64::new(0);

/// `/metrics` — 좁히지 않고 통과한 읽기(턴은 까닭별로, 러너의 요청과 미리보기 발급은 따로)와 거절한 읽기의 수. 꺼져 있으면 0 에
/// 머문다. 계정·채널은 싣지 않는다.
pub fn render(out: &mut String) {
    out.push_str("# HELP harkroom_principal_read_unknown_total agent turn reads passed because the asker of the turn is unknown\n# TYPE harkroom_principal_read_unknown_total counter\n");
    for (n, why) in UNKNOWN.iter().zip(["no_cause", "no_lease", "blank"]) {
        let _ = writeln!(
            out,
            "harkroom_principal_read_unknown_total{{reason=\"{why}\"}} {}",
            n.load(Relaxed)
        );
    }
    for (name, help, n) in [
        (
            "runner",
            "reads the runner made itself, outside any turn",
            &RUNNER,
        ),
        (
            "preview",
            "attachment preview tokens issued with no live turn asked for by others",
            &PREVIEW,
        ),
        (
            "refused",
            "agent reads refused because the asker cannot see the place",
            &REFUSED,
        ),
        (
            "refused_unknown",
            "agent reads refused because the asker of the turn could not be confirmed",
            &REFUSED_UNKNOWN,
        ),
    ] {
        let _ = writeln!(
            out,
            "# HELP harkroom_principal_read_{name}_total {help}\n# TYPE harkroom_principal_read_{name}_total counter\nharkroom_principal_read_{name}_total {}",
            n.load(Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_win_then_blank() {
        let r = |p: Option<&str>, own: bool| (p.map(str::to_owned), own);
        assert_eq!(asker_of(vec![]), Asker::Unknown(Unknown::NoLease));
        assert_eq!(asker_of(vec![r(Some("a"), true)]), Asker::Owner);
        // 소유자 없는 에이전트의 빈 칸도 「모름」이다.
        assert_eq!(
            asker_of(vec![r(None, true)]),
            Asker::Unknown(Unknown::Blank)
        );
        assert_eq!(
            asker_of(vec![r(Some("a"), true), r(None, false)]),
            Asker::Unknown(Unknown::Blank)
        );
        assert_eq!(
            asker_of(vec![
                r(Some("a"), true),
                r(None, false),
                r(Some("b"), false)
            ]),
            Asker::Others(vec!["b".into()])
        );
    }

    #[test]
    fn default_is_off() {
        assert_eq!(super::super::switches::PRINCIPAL_READ.default, "off");
    }

    /// 읽기 도구가 새로 생기면 여기서 멈춘다 — 좁힐지, 왜 안 좁히는지를 정하고 줄을 더한다.
    #[test]
    fn every_read_tool_is_decided() {
        use super::super::mcp::{Access, TOOLS};
        // 채널·스레드 글을 싣지 않는 읽기, 또는 다른 스위치·길이 맡는 읽기.
        const LEFT: &[&str] = &[
            "workspace.guide",
            "account.me",
            "account.list",
            "agent.modelOptions",
            "automation.list",
            "workitem.list",
            "secret.list",
            "turn.context",
            // 글이 아니라 에이전트 설정이다. 지정한 사람의 요청인지는 `setting_judge::reader` 가 본다.
            "settings.get",
            // 글이 아니라 기기다. 주인이 시킨 턴인지는 `device_pick::owner_asked` 가 본다.
            "device.list",
        ];
        for t in TOOLS {
            if matches!(t.access, Access::Read | Access::ReadSide) && !t.name.starts_with("memory.")
            {
                assert!(
                    applies(t.name) != LEFT.contains(&t.name),
                    "{}: 읽기 범위를 정하지 않았다",
                    t.name
                );
            }
        }
        for t in GATED.iter().chain(NARROWED) {
            assert!(super::super::mcp::find(t).is_some(), "{t}");
        }
    }
}
