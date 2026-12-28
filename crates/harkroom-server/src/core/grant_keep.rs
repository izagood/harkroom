//! 에이전트의 정의(지시문·하네스·작업 폴더·MCP·Chrome 제어·codex 샌드박스·멘션 권한)가 바뀔 때 비밀 허락을 남길지 정지할지 — 판정 하나, SQL 하나.
//! `PATCH /accounts/agents/{id}` 의 두 저장(보통 · 공통 지시문 받기와 함께)이 모두 [`suspend`] 를 부른다(`agent_create.rs`).
//!
//! - 남기는 것: 에이전트의 **지금 주인**이 **사람 로그인 세션**으로 고쳤고 주인 칸이 그대로일 때, **그 사람이 주인인 비밀**의
//!   허락. 하나라도 아니거나 모르면 전부 정지한다([`keeps`]).
//! - 이미 멈춘 허락은 누가 고쳐도 풀지 않는다. 푸는 길은 비밀 주인의 다시 승인뿐이다(`secret_grant_give.rs`).
//! - 남기기는 스위치다 — `main.rs` 가 [`KEEP_PRIVILEGES`] 를 확인하고 켠다. 꺼져 있으면 옛 규칙(전부 정지)이다.
//!   「키 넣기」의 지킴(`exec_key_guard`)과는 따로 켜진다.
//! - 끄기·삭제·기기 배정 변경의 정지와 새 하네스 줄의 DB 트리거는 이 규칙을 쓰지 않는다.
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 남기기가 더 읽는 칸 — 없으면 옛 규칙으로 돈다.
pub const KEEP_PRIVILEGES: &[(&str, &str)] = &[
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
];

static ON: AtomicBool = AtomicBool::new(false);

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// 주인이 고쳐도 자기 허락이 남는 정의 칸. 여기 없는 칸이 섞이면 전부 정지한다.
const KEEP_FIELDS: &[&str] = &[
    "instructions",
    "harness",
    "workingDir",
    "mcpServers",
    "chromeEnabled",
    "codexSandbox",
    "mentionPermission",
];

/// 누가 무엇을 고쳤나. `owner` 는 잠근 뒤 읽은 에이전트의 지금 주인이다.
pub struct Edit<'a> {
    pub editor: &'a str,
    pub human_session: bool,
    pub owner: Option<&'a str>,
    pub fields: &'a [&'a str],
}

/// 고친 사람의 비밀 허락을 남겨도 되는가.
fn keeps(on: bool, e: &Edit<'_>) -> bool {
    on && e.human_session
        && e.owner == Some(e.editor)
        && e.fields.iter().all(|f| KEEP_FIELDS.contains(f))
}

/// 고친 사람(`$2`)이 주인인 비밀의 허락만 남기고 정지한다. 시각은 트랜잭션 시작이 아니라 지금이다 — 저장끼리 줄을 서면 시작
/// 시각은 앞사람의 것보다 이를 수 있다.
macro_rules! suspend_others {
    () => {
        "update secret_grant g set suspended_at = clock_timestamp(), suspend_reason = 'definition_changed' \
          where g.agent_id = $1::uuid and g.suspended_at is null \
            and not exists (select 1 from secret s where s.id = g.secret_id and s.owner_account_id = $2::uuid)"
    };
}
macro_rules! suspend_all {
    () => {
        "update secret_grant g set suspended_at = clock_timestamp(), suspend_reason = 'definition_changed' \
          where g.agent_id = $1::uuid and g.suspended_at is null"
    };
}
const SUSPEND_OTHERS_SQL: &str = suspend_others!();
const SUSPEND_OTHERS_IDS_SQL: &str = concat!(suspend_others!(), " returning g.id::text");
const SUSPEND_ALL_SQL: &str = suspend_all!();
const SUSPEND_ALL_IDS_SQL: &str = concat!(suspend_all!(), " returning g.id::text");

/// 이번에 멈춘 것. `ids` 는 정지 알림([`super::grant_pause`])이 켜져 있을 때만 채운다 — 허락 id 를 읽을 권한이 없는 서버에서도
/// 정지는 된다.
#[derive(Debug, Default)]
pub struct Stopped {
    pub n: u64,
    pub ids: Vec<String>,
}

async fn run(
    conn: &mut PgConnection,
    plain: &'static str,
    with_ids: &'static str,
    agent: &str,
    editor: Option<&str>,
) -> sqlx::Result<Stopped> {
    if super::grant_pause::on() {
        let q = sqlx::query_scalar(with_ids).bind(agent);
        let q = if let Some(e) = editor { q.bind(e) } else { q };
        let ids: Vec<String> = q.fetch_all(conn).await?;
        return Ok(Stopped {
            n: ids.len() as u64,
            ids,
        });
    }
    let q = sqlx::query(plain).bind(agent);
    let q = if let Some(e) = editor { q.bind(e) } else { q };
    Ok(Stopped {
        n: q.execute(conn).await?.rows_affected(),
        ids: Vec::new(),
    })
}

/// 고친 사람의 비밀 허락만 남기고 정지한다 — 공통 지시문이 바뀔 때도 이 문장이다.
pub(crate) async fn suspend_others(
    conn: &mut PgConnection,
    agent: &str,
    editor: &str,
) -> sqlx::Result<Stopped> {
    run(
        conn,
        SUSPEND_OTHERS_SQL,
        SUSPEND_OTHERS_IDS_SQL,
        agent,
        Some(editor),
    )
    .await
}

/// 정의가 바뀐 에이전트의 허락을 정지하고 이번에 멈춘 것을 돌려준다. 정의를 쓴 트랜잭션 안에서 부른다.
pub async fn suspend(conn: &mut PgConnection, agent: &str, e: &Edit<'_>) -> sqlx::Result<Stopped> {
    if keeps(enabled(), e) {
        suspend_others(conn, agent, e.editor).await
    } else {
        run(conn, SUSPEND_ALL_SQL, SUSPEND_ALL_IDS_SQL, agent, None).await
    }
}

const LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('agent-definition:' || $1::uuid::text, 0))";

/// 한 에이전트의 정의 저장·공통 지시문 저장과 허락 주기·다시 승인·「키 넣기」를 줄 세운다(트랜잭션이 끝나면 풀린다). 잡은 뒤의 문장은
/// 앞사람이 커밋한 것을 본다.
///
/// 잠금 순서: 사용 허용 → 공통 지시문 → 허용 목록(`exec_credential::ALLOW_LOCK_SQL`) → **이것** → 자격 줄·키 주인 → 표의 줄.
/// 에이전트가 여럿이면 id 순으로 모두 잡은 뒤 다음 잠금으로 간다.
pub async fn lock(conn: &mut PgConnection, agent: &str) -> sqlx::Result<()> {
    sqlx::query(LOCK_SQL)
        .bind(agent)
        .execute(conn)
        .await
        .map(|_| ())
}

/// 이 비밀에 대해 이 에이전트가 받은 허락 가운데 멈춘 것이 있나 — 채널·기기를 가리지 않는다.
const PAUSED_SQL: &str = "select exists (select 1 from secret_grant \
      where secret_id = $1::uuid and agent_id = $2::uuid and suspended_at is not null)";

/// 멈춘 허락이 있으면 허락 주기와 「키 넣기」는 거절하고 다시 승인으로 보낸다 — 바뀐 것을 확인하는 길은 거기뿐이다.
/// [`lock`] 을 잡은 뒤, 줄을 넣기 앞에 부른다.
pub(crate) async fn paused(
    conn: &mut PgConnection,
    secret: &str,
    agent: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(PAUSED_SQL)
        .bind(secret)
        .bind(agent)
        .fetch_one(conn)
        .await
}

/// 그 거절의 코드와 문구 — 허락 주기·「키 넣기」·기기 더하기가 같이 쓴다.
pub const PAUSED_CODE: &str = "grant_suspended";
pub const PAUSED_MESSAGE: &str = "this agent has a paused grant for the secret; review what changed and re-approve it, or revoke it first";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_for_the_current_owners_session_edit() {
        let edit = |human_session, owner, fields| Edit {
            editor: "a",
            human_session,
            owner,
            fields,
        };
        assert!(keeps(true, &edit(true, Some("a"), KEEP_FIELDS)));
        assert!(!keeps(false, &edit(true, Some("a"), &["harness"])));
        assert!(!keeps(true, &edit(false, Some("a"), &["harness"])));
        assert!(!keeps(true, &edit(true, Some("b"), &["harness"])));
        assert!(!keeps(true, &edit(true, None, &["harness"])));
        assert!(!keeps(
            true,
            &edit(true, Some("a"), &["harness", "ownerAccountId"])
        ));
        // 모르는 칸은 남기지 않는다.
        assert!(!keeps(true, &edit(true, Some("a"), &["later"])));
    }
}
