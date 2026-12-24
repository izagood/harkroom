//! 시킨 사람(principal) 잇기 그림자 — 임대와 에이전트 글에 **새 값을 옆 칸에 적기만** 한다(마이그레이션 265). 읽는 판정은 없다.
//!
//! - 지금 값(`principal_account_id`)과 그것을 정하는 골든 `turn_lease_cause` 는 건드리지 않는다. 이 모듈은 임대 발급 뒤에 같은
//!   원인 글을 한 번 더 읽어 새 값을 계산하고, 임대의 그림자 칸에 적고, 지금 값과 다른지를 돌려준다(측정 한 줄).
//! - 새 값이 지금 값과 갈리는 갈래는 다섯이다. 그 밖(사람이 직접 부름·그림 버튼·자동 진행)은 지금 값 그대로(`same`).
//!   - `ask` — 내가 세운 카드의 답으로 깬 턴: 카드를 세운 턴의 값(카드 글에 적힌 값).
//!   - `wake` — 내가 건 예약 줄로 깬 턴: 예약을 건 턴의 값(예약 줄에 적힌 값).
//!   - `loop` — 목적 다시 알림 줄로 깬 턴: 그 줄이 가리키는 내 작업의 목적 글에서 읽는다.
//!   - `followup` — 넘긴 일의 보고로 깬 턴: 같은 스레드에서 내가 맡은 열린 작업의 목적 글에서 읽는다.
//!   - `call` — 에이전트가 쓴 글로 깬 턴(위 갈래가 아닐 때): 그 글을 쓴 턴의 값(글에 적힌 값).
//! - 글에 적힌 값은 그림자 칸이 먼저고, 없으면(이 판 전의 글) 지금 칸이다. 목적 글이 사람 글이면 그 사람이다.
//! - 새 값도 지금 값처럼 살아 있는 사람 계정일 때만 남는다.
//! - 꺼짐: 기동 때 [`SHADOW_PRIVILEGES`] 가 다 있어야 켠다([`enable`]). 칸이 없는 DB·권한이 모자란 역할이면 아무 문장도 돌지 않는다.
//!   켜져 있어도 문장마다 savepoint 로 감싸 실패가 임대 발급·글 쓰기로 번지지 않는다(로그 한 줄).
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 적고 읽는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease.shadow_principal_id", "SELECT"),
    ("secret_turn_lease.shadow_principal_id", "UPDATE"),
    ("secret_turn_lease.shadow_principal_branch", "SELECT"),
    ("secret_turn_lease.shadow_principal_branch", "UPDATE"),
    ("message.shadow_principal_id", "SELECT"),
    ("message.shadow_principal_id", "UPDATE"),
    ("secret_turn_lease", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("wake", "SELECT"),
    ("work", "SELECT"),
];

/// 갈래 이름 — 임대의 `shadow_principal_branch` 와 측정 줄의 `detail.branch`.
pub const BRANCHES: &[&str] = &["same", "ask", "wake", "loop", "followup", "call"];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`SHADOW_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 적을 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// 목적 글 `os`(작성자 `oa`)에서 읽는 값 — 사람이 직접 쓴 글이면 그 사람, 에이전트 글이면 글에 적힌 값.
const SOURCE_VALUE: &str = "case when oa.kind = 'human' and os.kind = 'user' and not (os.meta ? 'automation') then os.author_id \
          when oa.kind = 'agent' then coalesce(os.shadow_principal_id, os.principal_account_id) end";

/// 에이전트 `$1`·원인 글 `$2` 의 갈래와 새 값. 갈래가 null 이면 지금 값 그대로인 갈래다(`same`).
///
/// 갈래를 고르는 순서는 지금 값을 정하는 문장과 같다: 그림 버튼 → 예약·후속 보고 깨움 → 자동 진행 → 내 카드 → 에이전트 글 → 나머지.
pub fn shadow_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(build_shadow_sql)
}

fn build_shadow_sql() -> String {
    format!(
        "select b.branch, \
           (select h.id::text from account h \
             where h.kind = 'human' and h.deleted_at is null and h.disabled_at is null and h.id = (case b.branch \
               when 'ask' then coalesce(b.shadow_principal_id, b.principal_account_id) \
               when 'wake' then coalesce(b.shadow_principal_id, b.principal_account_id) \
               when 'call' then coalesce(b.shadow_principal_id, b.principal_account_id) \
               when 'loop' then (select {SOURCE_VALUE} \
                    from work k join message os on os.id = k.source_message_id join account oa on oa.id = os.author_id \
                   where k.assignee_account_id = $1::uuid and os.deleted_at is null and k.id::text = b.loop_work \
                   limit 1) \
               when 'followup' then (select {SOURCE_VALUE} \
                    from work k join message os on os.id = k.source_message_id join account oa on oa.id = os.author_id \
                   where k.assignee_account_id = $1::uuid and k.closed_at is null and os.deleted_at is null \
                     and k.channel_id = b.channel_id and k.thread_root_id = b.root_id \
                     and os.channel_id = b.channel_id and coalesce(os.thread_root_id, os.id) = k.thread_root_id \
                   order by k.created_at desc limit 1) \
               end)) as id \
         from (select m.channel_id, coalesce(m.thread_root_id, m.id) as root_id, \
                      m.shadow_principal_id, m.principal_account_id, \
                      m.meta->'wake'->'loop'->>'workId' as loop_work, \
                      (case \
                         when m.kind = 'system' and m.meta ?| array['uiAction', 'uiCheck'] then null \
                         when exists (select 1 from wake fw where fw.state <> 'canceled' and fw.account_id = $1::uuid \
                                       and fw.message_id = m.id and fw.reason = 'delegation_followup') then 'followup' \
                         when exists (select 1 from wake lw where lw.state <> 'canceled' and lw.account_id = $1::uuid \
                                       and lw.message_id = m.id and lw.reason = 'wake') \
                           then (case when m.author_id <> $1::uuid then 'wake_other' \
                                      when m.meta->'wake' ? 'loop' then 'loop' else 'wake' end) \
                         when m.kind = 'system' and m.meta ? 'planAuto' then null \
                         when m.meta ? 'ask' and m.author_id = $1::uuid then 'ask' \
                         when exists (select 1 from account ca where ca.id = m.author_id and ca.kind = 'agent') then 'call' \
                         else null end) as branch \
                 from message m where m.id = $2::uuid and m.deleted_at is null) b"
    )
}

/// 임대 `$1` 의 그림자 칸에 새 값 `$2` 와 갈래 `$3` 을 적는다.
pub const LEASE_STAMP_SQL: &str = "update secret_turn_lease set shadow_principal_id = $2::uuid, shadow_principal_branch = $3 \
      where id = $1::uuid";

/// 에이전트 `$2` 가 원인 `$3` 으로 받은 살아 있는(`$4` 시각) 임대의 새 값을 글 `$1` 에 옮겨 적는다. 계산하지 않은 임대·빈 값은 0줄.
pub const POST_STAMP_SQL: &str = "update message m set shadow_principal_id = x.id \
       from (select l.shadow_principal_id as id from secret_turn_lease l \
              where l.agent_id = $2::uuid and l.cause_message_id = $3::uuid and l.ended_at is null \
                and l.expires_at > $4::timestamptz and l.shadow_principal_branch is not null \
              order by l.created_at desc limit 1) x \
      where m.id = $1::uuid and x.id is not null";

/// 그림자 칸이 찬 임대 가운데 지금 값과 다른 줄 수 — 갈래별. `$1` 시각 뒤에 낸 임대만.
pub const COUNT_SQL: &str = "select shadow_principal_branch as branch, count(*)::int8 as leases, \
            count(*) filter (where shadow_principal_id is distinct from principal_account_id)::int8 as differ \
       from secret_turn_lease \
      where shadow_principal_branch is not null and created_at > $1::timestamptz \
      group by 1 order by 1";

/// 임대 하나의 결과 — 측정 줄에 싣는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Noted {
    pub branch: &'static str,
    pub differs: bool,
}

/// 갈래 글자와 계산한 값, 지금 값 → (적을 갈래, 적을 값)(순수). 갈래가 없거나 모르는 글자면 지금 값 그대로(`same`)다 —
/// 내 것이 아닌 예약 줄(`wake_other`)은 이을 턴을 모르므로 지금처럼 비운다.
pub fn resolve(
    branch: Option<&str>,
    computed: Option<String>,
    current: Option<&str>,
) -> (&'static str, Option<String>) {
    match branch {
        Some("wake_other") => ("wake", None),
        Some(b) => match BRANCHES.iter().find(|k| **k == b && b != "same") {
            Some(k) => (k, computed),
            None => ("same", current.map(str::to_owned)),
        },
        None => ("same", current.map(str::to_owned)),
    }
}

/// 갓 낸 임대 `lease_id` 에 새 값을 계산해 적는다. `current` 는 그 임대에 적힌 지금 값. 꺼져 있거나 실패하면 `None`.
pub async fn stamp_lease(
    conn: &mut PgConnection,
    lease_id: &str,
    agent_id: &str,
    cause_message_id: &str,
    current: Option<&str>,
) -> Option<Noted> {
    use sqlx::Connection;
    if !ready() {
        return None;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: lease skipped (savepoint)");
        return None;
    };
    let run = async {
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(shadow_sql())
            .bind(agent_id)
            .bind(cause_message_id)
            .fetch_optional(&mut *sp)
            .await?;
        let Some((branch, computed)) = row else {
            return Ok::<_, sqlx::Error>(None);
        };
        let (branch, value) = resolve(branch.as_deref(), computed, current);
        sqlx::query(LEASE_STAMP_SQL)
            .bind(lease_id)
            .bind(value.as_deref())
            .bind(branch)
            .execute(&mut *sp)
            .await?;
        Ok(Some(Noted {
            branch,
            differs: value.as_deref() != current,
        }))
    };
    match run.await {
        Ok(noted) => {
            if sp.commit().await.is_err() {
                eprintln!("principal shadow: lease skipped (release)");
                return None;
            }
            noted
        }
        Err(e) => {
            eprintln!(
                "principal shadow: lease skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 에이전트 글 `message_id` 에 그 턴 임대의 새 값을 옮겨 적는다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn stamp_post(
    conn: &mut PgConnection,
    message_id: &str,
    agent_id: &str,
    cause_message_id: &str,
    now_iso: &str,
) {
    use sqlx::Connection;
    if !ready() {
        return;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("principal shadow: post skipped (savepoint)");
        return;
    };
    let r = sqlx::query(POST_STAMP_SQL)
        .bind(message_id)
        .bind(agent_id)
        .bind(cause_message_id)
        .bind(now_iso)
        .execute(&mut *sp)
        .await;
    match r {
        Ok(_) => {
            if sp.commit().await.is_err() {
                eprintln!("principal shadow: post skipped (release)");
            }
        }
        Err(e) => {
            eprintln!(
                "principal shadow: post skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_branches_keep_the_current_value() {
        assert_eq!(
            resolve(None, Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
        assert_eq!(resolve(None, None, None), ("same", None));
        // 모르는 글자는 지금 값 그대로다.
        assert_eq!(
            resolve(Some("other"), Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
        assert_eq!(
            resolve(Some("same"), Some("x".into()), Some("a")),
            ("same", Some("a".into()))
        );
    }

    #[test]
    fn carried_branches_take_the_computed_value_even_when_empty() {
        for b in ["ask", "wake", "loop", "followup", "call"] {
            assert_eq!(
                resolve(Some(b), Some("x".into()), Some("a")),
                (b, Some("x".into()))
            );
            assert_eq!(resolve(Some(b), None, Some("a")), (b, None));
        }
        // 남이 쓴 예약 줄은 이을 턴을 모른다 — 비운다.
        assert_eq!(
            resolve(Some("wake_other"), Some("x".into()), None),
            ("wake", None)
        );
    }

    #[test]
    fn statements_only_touch_the_shadow_columns() {
        let col = concat!("principal_", "account_id");
        for sql in [LEASE_STAMP_SQL, POST_STAMP_SQL] {
            assert!(sql.starts_with("update "), "{sql}");
            assert!(!sql.contains(&format!("set {col}")), "{sql}");
            assert!(!sql.contains(&format!(", {col} =")), "{sql}");
            assert!(sql.contains("set shadow_principal_id = "), "{sql}");
        }
        let read = shadow_sql();
        assert!(read.starts_with("select "));
        for w in ["insert ", "update ", "delete ", "for update"] {
            assert!(!read.contains(w), "{w}");
        }
        assert!(COUNT_SQL.starts_with("select "));
    }

    #[test]
    fn value_is_read_from_rows_and_must_be_a_live_human() {
        let read = shadow_sql();
        // 값은 요청 인자가 아니라 글·작업에서 온다 — 인자는 에이전트와 원인 글 둘뿐이다.
        assert!(read.contains("$1::uuid") && read.contains("$2::uuid"));
        assert!(!read.contains("$3"));
        assert!(
            read.contains("h.kind = 'human' and h.deleted_at is null and h.disabled_at is null")
        );
        // 닫힌 깨움은 세지 않는다.
        assert_eq!(read.matches("state <> 'canceled'").count(), 2);
        // 옮겨 적기는 살아 있는 임대에서만, 계산한 임대에서만.
        assert!(POST_STAMP_SQL.contains("l.ended_at is null"));
        assert!(POST_STAMP_SQL.contains("l.shadow_principal_branch is not null"));
    }

    #[test]
    fn off_until_enabled_privileges_cover_both_tables() {
        for t in [
            "secret_turn_lease.shadow_principal_id",
            "secret_turn_lease.shadow_principal_branch",
            "message.shadow_principal_id",
        ] {
            assert!(SHADOW_PRIVILEGES.contains(&(t, "UPDATE")), "{t}");
        }
    }
}
