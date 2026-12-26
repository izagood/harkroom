//! 읽기 범위 = 에이전트와 시킨 사람이 **둘 다** 볼 수 있는 곳 — 스위치 `HARKROOM_PRINCIPAL_READ`
//! ([`super::switches::PRINCIPAL_READ`], 기본 꺼짐).
//!
//! 켜면 소유자 아닌 사람이 시킨 턴의 MCP 읽기가 그 사람에게도 보이는 채널로 좁아진다. 시킨 사람은 임대에 적은 지금 값
//! (`secret_turn_lease.principal_account_id`)이고, 에이전트가 이어 부른 일은 처음 시킨 사람을 따른다. 소유자가 시킨 일은 그대로다.
//!
//! - 채널·스레드·첨부 하나를 짚는 도구는 부르기 전에 거절한다([`refuse`], [`GATED`]).
//! - 여러 채널을 훑는 도구는 답을 좁힌다([`narrowed`], [`NARROWED`]).
//! - 첨부 미리보기 토큰은 내주지 않는다([`refuse_preview`]).
//! - 시킨 사람을 모르면(원인 글 없음 · 임대 없음 · 빈 칸) 예전 그대로 두고 수를 센다([`render`]).
//! - 판정에 필요한 값을 읽지 못하면 닫는다.
use super::mcp::writes::McpWrites;
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// 시킨 사람이 볼 수 없는 곳을 짚은 읽기의 거절 코드.
pub const CODE: &str = "asker_cannot_see";

/// 인자가 짚은 채널·스레드·첨부를 시킨 사람도 보는지 먼저 확인하는 도구. `thread.*` 쓰기도 넣는다 — 거절·확인 답에 지금 값
/// (메모 글·인계 칸·제목)이 실린다. `inbox.poll` 은 에이전트에게 온 모든 글의 목록이라 통째로 거절한다.
pub const GATED: &[&str] = &[
    "message.read",
    "channel.doc",
    "thread.note",
    "thread.plan",
    "thread.plan.item",
    "thread.decision",
    "thread.title",
    "thread.continue",
    "attachment.fetch",
    "inbox.poll",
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

/// 이 턴을 시킨 사람을 읽는다.
pub async fn asker(pool: &PgPool, agent: &str, cause: Option<&str>) -> sqlx::Result<Asker> {
    let Some(cause) = cause else {
        return Ok(Asker::Unknown(Unknown::NoCause));
    };
    let rows = sqlx::query_as(ASKERS_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_all(pool)
        .await?;
    Ok(asker_of(rows))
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
pub async fn before(
    pool: &PgPool,
    agent: &str,
    cause: Option<&str>,
    tool: &str,
    args: &Value,
) -> Result<Vec<String>, String> {
    if !applies(tool) {
        return Ok(Vec::new());
    }
    let askers = match asker(pool, agent, cause).await {
        Ok(Asker::Owner) => return Ok(Vec::new()),
        Ok(Asker::Unknown(u)) => {
            count_unknown(u);
            return Ok(Vec::new());
        }
        Ok(Asker::Others(a)) => a,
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
    let mut channels: Vec<String> = id("channelId").map(str::to_owned).into_iter().collect();
    for k in ["threadRootId", "fromRootId"] {
        if let Some(root) = id(k) {
            let ch: Option<String> =
                sqlx::query_scalar("select channel_id::text from message where id = $1::uuid")
                    .bind(root)
                    .fetch_optional(pool)
                    .await?;
            channels.extend(ch);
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

/// 미리보기 토큰을 내주지 않을 것인가. 그 에이전트가 지금 남이 시킨 일을 하나라도 돌고 있으면 내주지 않는다.
/// 사람 계정·꺼짐은 늘 거짓이다.
pub async fn refuse_preview(pool: &PgPool, me: &Account) -> sqlx::Result<bool> {
    if me.kind != "agent" || !on(&me.id) {
        return Ok(false);
    }
    let other: bool = sqlx::query_scalar(LIVE_OTHER_SQL)
        .bind(&me.id)
        .fetch_one(pool)
        .await?;
    if other {
        REFUSED.fetch_add(1, Relaxed);
    } else {
        count_unknown(Unknown::NoCause);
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
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn count_unknown(u: Unknown) {
    UNKNOWN[u as usize].fetch_add(1, Relaxed);
}

/// `/metrics` — 시킨 사람을 몰라 그대로 통과한 읽기와 거절한 읽기의 수. 꺼져 있으면 0 에 머문다. 계정·채널은 싣지 않는다.
pub fn render(out: &mut String) {
    out.push_str("# HELP harkroom_principal_read_unknown_total agent reads passed because the asker of the turn is unknown\n# TYPE harkroom_principal_read_unknown_total counter\n");
    for (n, why) in UNKNOWN.iter().zip(["no_cause", "no_lease", "blank"]) {
        let _ = writeln!(
            out,
            "harkroom_principal_read_unknown_total{{reason=\"{why}\"}} {}",
            n.load(Relaxed)
        );
    }
    out.push_str("# HELP harkroom_principal_read_refused_total agent reads refused because the asker cannot see the place\n# TYPE harkroom_principal_read_refused_total counter\n");
    let _ = writeln!(
        out,
        "harkroom_principal_read_refused_total {}",
        REFUSED.load(Relaxed)
    );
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
