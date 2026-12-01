//! 뿌리 예산 그림자(F1c-2a) — **기록만 한다.** 위임·작업·글·응답은 하나도 고치지 않는다.
//!
//! - 자리: 의무 있는 부름(`agent.call` — 자기 조각·남에게 넘김 둘 다)이 위임 행을 세우고 커밋한 **뒤**
//!   (`msg_post` 의 `work_shadow::delegation_created` 옆). 거절 갈래는 아직 없다 — 스위치가 `on` 이어도 지금은 그림자다.
//! - 나무 찾기: 그 글을 쓴 에이전트가 그 스레드에서 맡은 작업([`super::turn_end_judge::WORK_SQL`] — 원인 글이 있으면 그것부터)
//!   → 그 작업의 뿌리. 못 찾으면 `no_work` 로 적고 끝낸다(통과).
//! - 재는 것([`BUDGET_SQL`]):
//!   1. 나무의 열린 작업 수(뿌리 포함, 방금 선 위임의 작업은 뺀다 — 그 행은 커밋 뒤 따로 적혀 있을 수도 없을 수도 있다).
//!      [`OPEN_CAP`] 에 닿았으면 「거절했을 것」이다.
//!   2. 사람 신호(그 스레드의 마지막 사람 글) 뒤 나무의 턴 수 — 턴 끝 판정 사건(`turn.judged`)을 센다. 상한 숫자는 이 수를 본 뒤 정한다
//!      (지금은 수만 적는다). 도는 중인 턴은 안 센다(끝나야 사건이 남는다).
//!   3. 그 에이전트의 글이 **다른 스레드에** 세운 열린 뿌리 수 — 작업 나무는 스레드 하나 안이라 이 예산이 덮지 못하는 몫이다.
//!      나무별로 가르지 못한 윗값이다(만든 작업 칸 `created_by_work_id` 를 쓰는 곳이 아직 없다).
//! - 측정 [`KIND_ROOT_BUDGET`] 한 줄: `value` 는 거절했을 것이면 1, `detail.branch`(`would_refuse`·`pass`·`no_work`)·
//!   `detail.open`·`detail.turns`·`detail.foreignRoots`·`detail.cap`·`detail.self`·`detail.via`. `ref_id` 는 위임 id.
//! - 켬: 스위치 `HARKROOM_ROOT_BUDGET`(`shadow`·`on`, 없으면 꺼짐)이고 [`ROOT_BUDGET_PRIVILEGES`] 가 다 있을 때(`main.rs`).
use super::measure;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_ROOT_BUDGET";
/// 나무의 열린 작업 수 상한(소유자 결정 2026-11-17 의 기준값).
pub const OPEN_CAP: i64 = 16;
/// 측정 종류.
pub const KIND_ROOT_BUDGET: &str = "root.budget_shadow";

/// 읽기에 드는 권한 — 전부 턴 끝 판정·목적 루프가 이미 읽는 표다(새 GRANT 없음).
pub const ROOT_BUDGET_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work_event", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
];

/// 작업 하나가 속한 나무의 수치 — `$1` 작업, `$2` 세지 않을 위임(없으면 null), `$3` 에이전트. 작업이 없으면 0줄.
/// 돌려주는 칸: 뿌리 id, 열린 작업 수, 사람 신호 뒤 턴 수, 그 에이전트 글이 다른 스레드에 세운 열린 뿌리 수.
pub const BUDGET_SQL: &str = "select r.id::text, \
       (select count(*)::int8 from work c \
         where c.root_id = r.id and c.closed_at is null \
           and ($2::uuid is null or c.delegation_id is distinct from $2::uuid)), \
       (select count(*)::int8 from work_event e join work c on c.id = e.work_id \
         where c.root_id = r.id and e.kind = 'turn.judged' \
           and e.created_at > coalesce(( \
                 select max(hm.created_at) from message hm join account ha on ha.id = hm.author_id \
                  where hm.thread_root_id = r.thread_root_id and ha.kind = 'human' \
                    and hm.deleted_at is null and hm.kind = 'user'), r.created_at)), \
       (select count(*)::int8 from work f join message fm on fm.id = f.source_message_id \
         where f.parent_id is null and f.closed_at is null \
           and fm.author_id = $3::uuid and f.thread_root_id <> r.thread_root_id) \
     from work w join work r on r.id = w.root_id where w.id = $1::uuid";

/// 스위치 글자 → 켜졌는가(순수). `shadow`·`on` 만 켠다 — `on` 도 지금은 그림자다(거절 갈래가 아직 없다).
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

/// 환경에서 읽은 스위치.
pub fn switch_from_env() -> bool {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// [`BUDGET_SQL`] 이 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    pub root_id: String,
    /// 나무의 열린 작업 수(뿌리 포함).
    pub open: i64,
    /// 사람 신호 뒤 나무의 턴 수.
    pub turns: i64,
    /// 그 에이전트 글이 다른 스레드에 세운 열린 뿌리 수.
    pub foreign_roots: i64,
}

/// 새 위임을 거절했을 것인가(순수) — 열린 작업이 이미 상한에 닿았을 때다. 턴 수는 아직 판정에 쓰지 않는다.
pub fn would_refuse(open: i64, cap: i64) -> bool {
    open >= cap
}

/// 한 번의 부름.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    pub delegation_id: &'a str,
    pub agent_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
    /// 그 턴을 깨운 글(글 id 꼴일 때만). 없으면 그 스레드에서 맡은 열린 작업으로 찾는다.
    pub cause_message_id: Option<&'a str>,
    /// 자기 조각인가.
    pub self_piece: bool,
}

/// 측정 한 줄(순수). `found` 는 (찾은 길, 수치) — 작업을 못 찾았으면 `None`.
pub fn event(c: Call<'_>, found: Option<(&str, &Counts)>) -> measure::Event {
    let (value, detail) = match found {
        None => (0, json!({ "branch": "no_work", "self": c.self_piece })),
        Some((via, n)) => {
            let refuse = would_refuse(n.open, OPEN_CAP);
            (
                i64::from(refuse),
                json!({
                    "branch": if refuse { "would_refuse" } else { "pass" },
                    "open": n.open,
                    "turns": n.turns,
                    "foreignRoots": n.foreign_roots,
                    "cap": OPEN_CAP,
                    "self": c.self_piece,
                    "via": via,
                    "rootId": n.root_id,
                }),
            )
        }
    };
    measure::Event {
        kind: KIND_ROOT_BUDGET,
        account_id: Some(c.agent_id.to_string()),
        channel_id: Some(c.channel_id.to_string()),
        thread_root_id: Some(c.thread_root_id.to_string()),
        ref_id: Some(c.delegation_id.to_string()),
        value: Some(value),
        detail: Some(detail),
    }
}

/// 나무를 찾아 수치를 읽는다. 작업을 못 찾았으면 `None`.
pub async fn counts(pool: &PgPool, c: Call<'_>) -> sqlx::Result<Option<(String, Counts)>> {
    let found: Option<(String, bool, String)> = sqlx::query_as(super::turn_end_judge::WORK_SQL)
        .bind(c.thread_root_id)
        .bind(c.agent_id)
        .bind(c.cause_message_id)
        .fetch_optional(pool)
        .await?;
    let Some((work_id, _, via)) = found else {
        return Ok(None);
    };
    let row: Option<(String, i64, i64, i64)> = sqlx::query_as(BUDGET_SQL)
        .bind(&work_id)
        .bind(c.delegation_id)
        .bind(c.agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(root_id, open, turns, foreign_roots)| {
        (
            via,
            Counts {
                root_id,
                open,
                turns,
                foreign_roots,
            },
        )
    }))
}

/// 부름 한 건의 측정 줄 — 읽고 [`event`] 로.
pub async fn observe(pool: &PgPool, c: Call<'_>) -> sqlx::Result<measure::Event> {
    let found = counts(pool, c).await?;
    Ok(event(c, found.as_ref().map(|(via, n)| (via.as_str(), n))))
}

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 그림자 측정을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 위임이 커밋된 뒤 부른다 — 기다리지 않는다. 꺼져 있거나 런타임 밖이면 아무것도 하지 않는다. 실패는 로그 한 줄(오류 갈래만)로 삼킨다.
pub fn after_delegation(c: Call<'_>) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (d, a, ch, t) = (
        c.delegation_id.to_string(),
        c.agent_id.to_string(),
        c.channel_id.to_string(),
        c.thread_root_id.to_string(),
    );
    let (cause, self_piece) = (c.cause_message_id.map(str::to_string), c.self_piece);
    rt.spawn(async move {
        let call = Call {
            delegation_id: &d,
            agent_id: &a,
            channel_id: &ch,
            thread_root_id: &t,
            cause_message_id: cause.as_deref(),
            self_piece,
        };
        match observe(pool, call).await {
            Ok(e) => measure::record(e),
            Err(e) => eprintln!(
                "root budget: skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALL: Call<'static> = Call {
        delegation_id: "d",
        agent_id: "a",
        channel_id: "c",
        thread_root_id: "t",
        cause_message_id: None,
        self_piece: true,
    };

    #[test]
    fn switch_reads_shadow_and_on_only() {
        for v in ["shadow", " Shadow ", "on", "ON"] {
            assert!(parse_switch(Some(v)), "{v}");
        }
        for v in [None, Some(""), Some("off"), Some("1"), Some("true")] {
            assert!(!parse_switch(v), "{v:?}");
        }
    }

    #[test]
    fn refuses_only_at_the_cap() {
        assert!(!would_refuse(0, OPEN_CAP));
        assert!(!would_refuse(OPEN_CAP - 1, OPEN_CAP));
        assert!(would_refuse(OPEN_CAP, OPEN_CAP));
        assert!(would_refuse(OPEN_CAP + 5, OPEN_CAP));
    }

    #[test]
    fn event_carries_the_branch_and_counts() {
        let none = event(CALL, None);
        assert_eq!(none.kind, KIND_ROOT_BUDGET);
        assert_eq!(none.value, Some(0));
        assert_eq!(none.ref_id.as_deref(), Some("d"));
        assert_eq!(none.detail.as_ref().unwrap()["branch"], "no_work");

        let n = Counts {
            root_id: "r".into(),
            open: OPEN_CAP,
            turns: 7,
            foreign_roots: 2,
        };
        let hit = event(CALL, Some(("thread", &n)));
        let d = hit.detail.unwrap();
        assert_eq!(hit.value, Some(1));
        assert_eq!(d["branch"], "would_refuse");
        assert_eq!(
            (d["open"].as_i64(), d["turns"].as_i64()),
            (Some(OPEN_CAP), Some(7))
        );
        assert_eq!(d["foreignRoots"], 2);
        assert_eq!(d["self"], true);
        assert_eq!(d["via"], "thread");

        let under = Counts { open: 3, ..n };
        let pass = event(CALL, Some(("routed", &under)));
        assert_eq!(pass.value, Some(0));
        assert_eq!(pass.detail.unwrap()["branch"], "pass");
    }

    #[test]
    fn sql_stays_inside_one_tree_and_reads_only() {
        let q = BUDGET_SQL;
        assert!(q.contains("c.root_id = r.id and c.closed_at is null"));
        assert!(q.contains("c.delegation_id is distinct from $2::uuid"));
        assert!(q.contains("e.kind = 'turn.judged'"));
        assert!(q.contains("ha.kind = 'human'"));
        assert!(q.contains("f.thread_root_id <> r.thread_root_id"));
        for w in ["insert ", "update ", "delete "] {
            assert!(!q.contains(w), "{w}");
        }
    }
}
