//! 승인 카드를 **단계별로** 누가 정하나 — 스위치 `HARKROOM_DECIDE_STAGE`([`super::switches::DECIDE_STAGE`], 기본 꺼짐).
//!
//! | 일을 시킨 사람의 단계 | 이번 한 번 | 7일·한 시간·위임장 줄 |
//! |---|---|---|
//! | 1(조사) | 소유자 | 소유자 |
//! | 2(작업) | 소유자 · 시킨 사람 | 소유자 |
//! | 3 | 소유자 · 시킨 사람 | 소유자 · 시킨 사람 |
//!
//! - **소유자**는 관계 함수로 묻지 않는다 — 꺼진 에이전트의 카드도 소유자가 정한다(함수는 `agent_off` 로 답한다).
//! - **시킨 사람**은 그 카드를 세운 일의 뿌리를 시킨 사람이다([`CARD_ASKER_SQL`]). 모르면 소유자만 정한다. 단계는
//!   `agent_use_relation`(275)이 그 카드의 채널에서 답한 값이다. 옛 범위로 부르는 사람은 1단계다.
//! - 시킨 사람이 누른 승인은 **그 사람이 시킨 일에만** 통한다. 쓸 때 준 사람이 소유자가 아니면 지금 임대의 시킨 사람과 같은지 본다.
//!   그 사람에게 묶을 칸이 없는 허가(시킨 사람별로 가르지 않는 7일 도구·머지)는 소유자가 준 것만 통한다.
//! - 거절은 [이번 한 번]과 같은 단계다.
//! - 끄면 옛 판정([`super::merge_checks::may_decide_sql`] 과 그 골든)이 글자까지 그대로 돈다.
//! - 켜졌는데 [`check`] 가 아직 통과하지 않았으면([`Gate::Waiting`]) 소유자만 정하고, 소유자가 아닌 사람이 준 승인은 통하지 않는다. 관계 함수와
//!   그 확인이 보는 칸은 쓰지 않는다([`owner_sql`]). 확인은 될 때까지 되풀이한다([`watch`]).
use super::readiness::Gate;
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// 「이번 한 번」을 정하는 단계.
pub const ONCE: i16 = 2;
/// 되풀이해 통하는 허가(7일·한 시간·위임장 줄)를 정하는 단계.
pub const STANDING: i16 = 3;

static READY: AtomicBool = AtomicBool::new(false);

/// 이 에이전트의 카드를 단계로 정하나. 부르는 쪽은 셋을 모두 다룬다.
pub fn gate(agent: &str) -> Gate {
    let on = super::switches::read_for(&super::switches::DECIDE_STAGE, Some(agent)) == "on";
    Gate::of(on, READY.load(Ordering::Relaxed))
}

/// 관계 함수가 읽는 표([`super::use_relation::RELATION_PRIVILEGES`]) 말고 더 읽는 칸.
pub const DECIDE_STAGE_PRIVILEGES: &[(&str, &str)] = &[
    ("auth_work_card", "SELECT"),
    ("auth_work", "SELECT"),
    ("permission_request.card_message_id", "SELECT"),
    ("account_grant.principal_id", "SELECT"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("secret_turn_lease.auth_work_id", "SELECT"),
];

/// 카드마다의 범위([`super::decide_check`])가 읽기 역할로 더 읽는 칸 — 승인의 쓰기 전 판정이 읽는 것과 같다.
pub const DECIDE_CARD_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request", "SELECT"),
    ("message", "SELECT"),
    ("mandate", "SELECT"),
    ("merge_denial", "SELECT"),
    ("thread_plan", "SELECT"),
    ("automation.id", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.approved_at", "SELECT"),
];

/// 한 번 확인한다 — 읽기·쓰기 역할에 모자란 것들. 둘 다 비었으면 켤 수 있다.
pub async fn check(read: &PgPool, write: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut missing = Vec::new();
    for (who, pool) in [("read", read), ("write", write)] {
        let mut m = super::use_relation::missing(pool).await?;
        m.extend(crate::write::missing_in(pool, DECIDE_STAGE_PRIVILEGES, &[]).await?);
        missing.extend(m.into_iter().map(|x| format!("{who}: {x}")));
    }
    let card = crate::write::missing_in(read, DECIDE_CARD_PRIVILEGES, &[]).await?;
    missing.extend(card.into_iter().map(|x| format!("read: {x}")));
    READY.store(missing.is_empty(), Ordering::Relaxed);
    Ok(missing)
}

/// [`check`] 를 될 때까지 되풀이한다.
pub async fn watch(read: PgPool, write: PgPool, every: std::time::Duration) {
    super::readiness::watch("decide stage", every, move || {
        let (read, write) = (read.clone(), write.clone());
        async move { check(&read, &write).await }
    })
    .await;
}

/// 정하려는 것 — 드는 단계와, 그 카드를 낳은 일을 시킨 사람.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need<'a> {
    pub stage: i16,
    pub asker: Asker<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker<'a> {
    /// 카드 하나를 두고 묻는 것이 아니다 — 단계만 본다. 이 답으로 승인을 쓰지 않는다.
    Any,
    /// 그 일을 시킨 사람. `None` 은 모름 — 소유자만 정한다.
    Is(Option<&'a str>),
}

impl<'a> Need<'a> {
    /// 단계만 본다(카드 하나를 정하는 자리가 아니다).
    pub const fn stage(stage: i16) -> Self {
        Self {
            stage,
            asker: Asker::Any,
        }
    }

    pub const fn card(stage: i16, asker: Option<&'a str>) -> Self {
        Self {
            stage,
            asker: Asker::Is(asker),
        }
    }

    /// 소유자가 아닌 `actor` 가 시킨 사람 조건을 지나나(순수).
    pub fn asked_by(&self, actor: &str) -> bool {
        match self.asker {
            Asker::Any => true,
            Asker::Is(a) => a.is_some_and(|a| a.eq_ignore_ascii_case(actor)),
        }
    }
}

/// 카드의 선택지가 드는 단계. 한 번만 통하는 것과 거절만 [`ONCE`] 이고, 모르는 선택지는 [`STANDING`] 이다.
pub fn stage_of(option: &str) -> i16 {
    match option {
        "approve_once" | "approve_turn" | "deny" => ONCE,
        _ => STANDING,
    }
}

/// 위임장의 저장된 도구 줄이 드는 단계 — 한 턴에 묶인 줄([이번 턴만])은 [`ONCE`], 나머지는 [`STANDING`].
pub fn line_stage(limits: &serde_json::Value) -> i16 {
    if limits.get("turnCause").is_some() {
        ONCE
    } else {
        STANDING
    }
}

/// 요청 `$1` 의 카드를 세운 일의 뿌리를 시킨 사람. 줄이 없으면 모름이다.
pub const CARD_ASKER_SQL: &str = "select r.requester_account_id::text \
       from permission_request p \
       join auth_work_card c on c.message_id = p.card_message_id \
       join auth_work k on k.id = c.auth_work_id \
       join auth_work r on r.id = k.root_id and r.parent_id is null \
      where p.id = $1::uuid";

pub async fn card_asker(conn: &mut PgConnection, request: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(CARD_ASKER_SQL)
        .bind(request)
        .fetch_optional(conn)
        .await
}

/// 허용 줄을 고치는 쪽([`super::use_grant_revoke::LOCK_SQL`])과 같은 열쇠의 나눠 쥐는 잠금 — 정하는 동안 단계가 바뀌지 않는다.
/// 정하는 트랜잭션에서 **다른 잠금보다 먼저** 잡는다.
pub const LOCK_SHARED_SQL: &str = "set local lock_timeout = '2s'; \
     select pg_advisory_xact_lock_shared(hashtextextended('use-grant', 0)); \
     set local lock_timeout to default";

pub async fn lock_shared(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::raw_sql(LOCK_SHARED_SQL)
        .execute(conn)
        .await
        .map(|_| ())
}

/// 지금 허용된 단계. 허용이 아니면(없음·만료·꺼짐) 0.
pub async fn stage_in(
    conn: &mut PgConnection,
    agent: &str,
    actor: &str,
    channel: &str,
) -> sqlx::Result<i16> {
    let r = super::use_relation::relation(conn, agent, actor, Some(channel)).await?;
    Ok(if r.relation == "allowed" { r.stage } else { 0 })
}

// ───────────────────────── 문장 안의 판정 갈아 끼우기 ─────────────────────────

/// 허가를 **쓰는** 문장마다 다른 것 — 드는 단계와, 소유자가 아닌 사람이 준 허가가 어느 일에 통하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Use {
    /// 답한 사람이 사람 원인이 되는가(임대의 물음 답, 원인 사슬의 뿌리).
    Cause,
    /// 시킨 사람에 묶이지 않은 허가 — 소유자가 준 것만.
    OwnerOnly,
    /// `account_grant.principal_id` 에 묶인 7일 도구·머지 허가 — 준 사람이 곧 그 시킨 사람일 때만.
    Principal,
    /// 명령 승인을 쓰기 — `$8` 은 지금 임대.
    Command,
    /// [`Use::Command`] 의 일로 보는 판 — 도구 판정이 켜져 있으면 [`pick`] 이 이것으로 고른다.
    CommandByWork,
    /// 임대에 묶인 명령 승인을 그 임대에서 쓰거나 보기.
    CommandHeld,
    /// [`Use::CommandHeld`] 의 일로 보는 판.
    CommandHeldByWork,
    /// 임대에 묶이지 않은 명령 승인이 이 턴에 통하는지 보기 — `$7` 은 이 턴을 시킨 사람.
    CommandAsker,
    /// 명령 승인을 보이기 — 통하는지는 쓸 때 다시 본다.
    CommandList,
}

const COMMAND_STAGE: &str =
    "case when command_grant.single_use or command_grant.lease_id is not null then 2 else 3 end";

impl Use {
    /// 명령 승인의 시킨 사람을 읽는 판 — 도구 판정이 켜져 있으면 일에서 읽는다. 「이미 허가됨」([`super::grant_key::command_asker`])과 같이 갈린다.
    fn by_work(self, on: bool) -> Use {
        match self {
            Use::Command if on => Use::CommandByWork,
            Use::CommandHeld if on => Use::CommandHeldByWork,
            u => u,
        }
    }

    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Use::Cause => ("2", "true"),
            Use::OwnerOnly => ("3", "false"),
            Use::Principal => ("3", "account_grant.granted_by = account_grant.principal_id"),
            Use::Command => (
                COMMAND_STAGE,
                "command_grant.granted_by = (select sl.principal_account_id from secret_turn_lease sl where sl.id = $8::uuid)",
            ),
            Use::CommandHeld => (
                COMMAND_STAGE,
                "command_grant.granted_by = (select sl.principal_account_id from secret_turn_lease sl where sl.id = command_grant.lease_id)",
            ),
            Use::CommandByWork => (COMMAND_STAGE, super::grant_key::COMMAND_BY_TURN_ASKER),
            Use::CommandHeldByWork => (COMMAND_STAGE, super::grant_key::COMMAND_BY_HELD_ASKER),
            Use::CommandAsker => (COMMAND_STAGE, "command_grant.granted_by = $7::uuid"),
            Use::CommandList => (COMMAND_STAGE, "true"),
        }
    }
}

/// `actor` 가 `channel` 에서 정할 수 있나 — 소유자이거나, `bind` 가 참이고 단계가 `stage` 이상인 사람. 모두 SQL 식이다.
/// 소유자면 관계 함수를 부르지 않는다.
pub fn stage_sql(agent: &str, actor: &str, channel: &str, stage: &str, bind: &str) -> String {
    format!(
        "coalesce((select case \
           when dp.kind <> 'human' or dp.disabled_at is not null or dp.deleted_at is not null then false \
           when dc.owner_account_id = dp.id then true \
           when not coalesce({bind}, false) or not dc.user_decide or dp.role = 'guest' then false \
           when not exists (select 1 from channel dch where dch.id = {channel} \
                 and ((dch.kind = 'standard' and dch.visibility = 'public') \
                      or exists (select 1 from channel_member cm_vis where cm_vis.channel_id = dch.id and cm_vis.account_id = dp.id))) then false \
           else (select dr.relation = 'allowed' and dr.stage >= {stage} \
                   from agent_use_relation(dc.account_id, dp.id, {channel}) dr) end \
          from agent_config dc join account dp on dp.id = {actor} where dc.account_id = {agent}), false)"
    )
}

/// `actor` 가 소유자인가 — 확인이 끝나기 전의 판정. [`stage_sql`] 의 소유자 갈래와 같다.
pub fn owner_sql(agent: &str, actor: &str) -> String {
    format!(
        "coalesce((select dp.kind = 'human' and dp.disabled_at is null and dp.deleted_at is null and dc.owner_account_id = dp.id \
          from agent_config dc join account dp on dp.id = {actor} where dc.account_id = {agent}), false)"
    )
}

fn between<'a>(s: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let a = s.find(from)? + from.len();
    let b = s[a..].find(to)? + a;
    Some(s[a..b].trim())
}

/// 옛 판정(`mayDecideSql` 꼴의 `exists ( … )`)을 모두 [`stage_sql`] 로 바꾼다. 꼴이 다르면 panic — 단위 시험이 쓰는 문장마다 부른다.
pub fn swap(sql: &str, how: Use) -> String {
    let (stage, bind) = how.parts();
    replace(sql, |agent, actor, channel| {
        stage_sql(agent, actor, channel, stage, bind)
    })
}

/// 옛 판정을 모두 [`owner_sql`] 로 바꾼다.
pub fn swap_owner(sql: &str) -> String {
    replace(sql, |agent, actor, _| owner_sql(agent, actor))
}

fn replace(sql: &str, with: impl Fn(&str, &str, &str) -> String) -> String {
    const MARK: &str = "select 1 from agent_config dc join account da";
    let mut out = String::new();
    let mut rest = sql;
    let mut n = 0;
    while let Some(m) = rest.find(MARK) {
        let start = rest[..m].rfind("exists (").expect("옛 판정의 앞머리");
        assert!(
            rest[start + "exists (".len()..m].trim().is_empty(),
            "옛 판정의 꼴이 바뀌었다"
        );
        let mut depth = 0usize;
        let end = rest[start..]
            .char_indices()
            .find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(start + i + 1);
                        }
                    }
                    _ => {}
                }
                None
            })
            .expect("옛 판정의 닫는 괄호");
        let old = &rest[start..end];
        let actor = between(old, "join account dp on dp.id = ", "where dc.account_id = ");
        let agent = between(old, "where dc.account_id = ", " and dp.kind = 'human'");
        let channel = between(old, "where dch.id = ", " and ((dch.kind");
        let (Some(actor), Some(agent), Some(channel)) = (actor, agent, channel) else {
            panic!("옛 판정의 꼴이 바뀌었다: {old}");
        };
        assert_eq!(
            old.split_whitespace().collect::<Vec<_>>(),
            super::merge_checks::may_decide_sql(agent, actor, channel)
                .split_whitespace()
                .collect::<Vec<_>>(),
            "옛 판정의 글자가 다르다"
        );
        out.push_str(&rest[..start]);
        out.push_str(&with(agent, actor, channel));
        rest = &rest[end..];
        n += 1;
    }
    assert!(n > 0, "바꿀 판정이 없다: {sql}");
    out.push_str(rest);
    out
}

/// 지금 쓸 문장 — 켜졌으면 [`swap`], 확인 전이면 [`swap_owner`], 꺼졌으면 `base` 그대로. `base` 는 `'static` 이라 바꾼 문장도 한 번만 만든다.
pub fn pick(agent: &str, base: &'static str, how: Use) -> &'static str {
    pick_in(gate(agent), base, how)
}

/// [`pick`] — 이미 읽은 상태로 고른다. 문장마다 묶는 값의 수가 다르면 그 상태로 함께 정한다.
pub fn pick_in(gate: Gate, base: &'static str, how: Use) -> &'static str {
    match gate {
        Gate::Off => base,
        Gate::Waiting => cached(base, None),
        Gate::Open => cached(base, Some(how.by_work(super::tool_work_judge::on()))),
    }
}

/// `how` 가 `None` 이면 소유자만 보는 판.
fn cached(base: &'static str, how: Option<Use>) -> &'static str {
    type Key = (usize, usize, Option<Use>);
    static S: OnceLock<Mutex<HashMap<Key, &'static str>>> = OnceLock::new();
    let key = (base.as_ptr() as usize, base.len(), how);
    let mut m = S
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(key).or_insert_with(|| {
        let s = match how {
            Some(how) => swap(base, how),
            None => swap_owner(base),
        };
        Box::leak(s.into_boxed_str())
    })
}

/// 머지 1회 승인을 찾는 문장(`merge_approval`, `$8` 까지 쓴다)에 준 사람의 조건을 더한다. [`Gate::Open`] 일 때만 `$9`(지금 임대)를 묶는다.
/// 시킨 사람은 머지 허가([`super::grant_key::merge_asker`])와 같은 값이다.
pub fn approval_sql(gate: Gate, base: &'static str) -> &'static str {
    if gate == Gate::Off {
        return base;
    }
    // `None` 은 소유자만 보는 판, 그 밖은 시킨 사람을 일에서 읽나.
    let by_work = (gate == Gate::Open).then(super::merge_work_judge::on);
    type Key = (usize, usize, Option<bool>);
    static S: OnceLock<Mutex<HashMap<Key, &'static str>>> = OnceLock::new();
    let mut m = S
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry((base.as_ptr() as usize, base.len(), by_work))
        .or_insert_with(|| Box::leak(with_approver(base, by_work).into_boxed_str()))
}

fn with_approver(base: &str, by_work: Option<bool>) -> String {
    let tail = "and (not ci_override or $8::boolean)";
    let (agent, by) = ("merge_approval.agent_id", "merge_approval.approved_by");
    let may = match by_work {
        None => owner_sql(agent, by),
        Some(by_work) => stage_sql(
            agent,
            by,
            "merge_approval.channel_id",
            "2",
            super::grant_key::merge_approved_by_asker(by_work),
        ),
    };
    let out = base.replacen(tail, &format!("{tail} and {may}"), 1);
    assert_ne!(out, base, "머지 승인 문장의 꼴이 바뀌었다");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::channels::frag;

    #[test]
    fn only_one_time_answers_need_stage_two() {
        for o in ["approve_once", "approve_turn", "deny"] {
            assert_eq!(stage_of(o), ONCE, "{o}");
        }
        for o in [
            "approve",
            "approve_hour",
            "approve_mandate",
            "approve_new_mandate",
            super::super::approval_line::OPTION_WEEK,
            super::super::card_work::OPTION,
            "approve_scope",
            "",
            "other",
        ] {
            assert_eq!(stage_of(o), STANDING, "{o}");
        }
    }

    #[test]
    fn only_a_line_for_one_turn_needs_stage_two() {
        use serde_json::json;
        assert_eq!(line_stage(&json!({ "turnCause": "m", "until": "x" })), ONCE);
        for l in [
            json!({}),
            json!(null),
            json!({ "until": "x" }),
            json!({ "uses": 1 }),
        ] {
            assert_eq!(line_stage(&l), STANDING, "{l}");
        }
    }

    #[test]
    fn an_unknown_asker_is_nobody() {
        assert!(Need::stage(2).asked_by("a"));
        assert!(Need::card(2, Some("a")).asked_by("a"));
        assert!(!Need::card(2, Some("b")).asked_by("a"));
        assert!(!Need::card(2, None).asked_by("a"));
    }

    #[test]
    fn every_statement_swaps_cleanly() {
        for (k, how) in [
            ("list_tool_rules", Use::Principal),
            ("grant_tool_allows", Use::OwnerOnly),
            ("grant_tool_allows", Use::Principal),
            ("grant_tool_reach", Use::OwnerOnly),
            ("grant_tool_reach", Use::Principal),
            ("repo_grant_for", Use::OwnerOnly),
            ("repo_grant_for", Use::Principal),
            ("grant_command_grants", Use::CommandList),
            ("grant_read_lease", Use::Cause),
            ("grant_match_command", Use::Command),
            ("grant_match_command", Use::CommandByWork),
            ("grant_match_command", Use::CommandHeldByWork),
        ] {
            let s = swap(frag(k), how);
            assert!(!s.contains("invoke_scope"), "{k}");
            assert_eq!(s.matches("agent_use_relation(").count(), 1, "{k}");
            assert_eq!(s.matches('(').count(), s.matches(')').count(), "{k}");
            // 확인 전의 판은 확인이 보는 함수·칸을 쓰지 않는다.
            let s = swap_owner(frag(k));
            for no in ["invoke_scope", "agent_use_relation", "principal_id"] {
                assert!(!s.contains(no), "{k} {no}");
            }
            assert_eq!(s.matches('(').count(), s.matches(')').count(), "{k}");
        }
        // 이번 실행 승인을 더한 문장도 — 더한 조건과 단계 판정이 함께 남는다.
        let turn = super::super::approval_line::with_turn_grants(frag("grant_match_command"));
        let s = swap(&turn, Use::Command);
        assert_eq!(s.matches("tr.grant_mode = 'turn'").count(), 1);
        assert_eq!(s.matches("agent_use_relation(").count(), 1);
        assert!(!s.contains("invoke_scope"));
        let chain = swap(super::super::merge_checks::cause_chain_sql(), Use::Cause);
        assert_eq!(chain.matches("agent_use_relation(").count(), 2);
        assert!(!chain.contains("invoke_scope"));
    }

    /// 위치가 적힌 줄을 빼는 조건과 단계 판정은 함께 걸린다 — 바꿔 끼워도 앞의 조건이 남는다.
    #[test]
    fn the_swap_keeps_the_place_condition() {
        use super::super::grant_key::{anywhere, matching};
        for (k, n) in [("grant_tool_allows", 5), ("grant_tool_reach", 3)] {
            for (sql, how) in [
                (anywhere(frag(k)), Use::OwnerOnly),
                (matching(frag(k), n), Use::Principal),
            ] {
                let s = swap(&sql, how);
                assert!(s.contains("repo = '' and repo_path = ''"), "{k}");
                assert_eq!(s.matches("agent_use_relation(").count(), 1, "{k}");
            }
        }
    }

    #[test]
    fn the_shared_lock_uses_the_same_key() {
        assert_eq!(
            LOCK_SHARED_SQL.replace("_lock_shared(", "_lock("),
            super::super::use_grant_revoke::LOCK_SQL
        );
    }
}
