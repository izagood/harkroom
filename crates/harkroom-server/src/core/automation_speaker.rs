//! 자동화의 글을 누구 이름으로 내나(`automation.speaker_id`, 331). null 은 주인이다.
//!
//! - 설정을 맡은 에이전트가 만들거나 고치면 그 에이전트를 적고, 주인이 앱에서 본문을 저장하면 지운다.
//! - 이름만 정한다. 채널 권한과 누구를 부를 수 있나는 언제나 주인으로 판정하고, 글에는 자동화 표지가 남아 사람의 말로 읽히지 않는다.
//! - 칸의 권한이 없으면 모든 글이 주인 이름으로 나가고, 에이전트는 자동화를 바로 고치지 못한다([`ready`]·[`sweeps`]).
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

pub const PRIVILEGES: &[(&str, &str)] = &[
    ("automation.speaker_id", "SELECT"),
    ("automation.speaker_id", "UPDATE"),
];

static READY: AtomicBool = AtomicBool::new(false);
static SWEEP: AtomicBool = AtomicBool::new(false);

/// 기동 때 쓰기 풀에 [`PRIVILEGES`] 가 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 자동화를 보내는 풀에도 있으면 부른다.
pub fn enable_sweep() {
    SWEEP.store(true, Ordering::Release);
}

/// 이 칸을 읽고 쓸 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// 보낼 때 이 칸을 읽을 수 있나. 못 읽으면 주인 이름으로 나가므로, 그때는 에이전트가 바로 고치지도 못한다.
pub fn sweeps() -> bool {
    SWEEP.load(Ordering::Acquire)
}

/// 지금 글쓴이인 에이전트.
pub(crate) async fn get(conn: &mut PgConnection, automation: &str) -> sqlx::Result<Option<String>> {
    if !ready() {
        return Ok(None);
    }
    sqlx::query_scalar("select speaker_id::text from automation where id = $1::uuid")
        .bind(automation)
        .fetch_optional(conn)
        .await
        .map(Option::flatten)
}

pub(crate) async fn set(
    conn: &mut PgConnection,
    automation: &str,
    agent: Option<&str>,
) -> sqlx::Result<()> {
    if ready() {
        sqlx::query("update automation set speaker_id = $2::uuid where id = $1::uuid")
            .bind(automation)
            .bind(agent)
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// 이 에이전트의 이름으로 낼 수 없는 까닭. 채널은 부르는 쪽이 따로 본다.
pub(crate) async fn refuse(
    conn: &mut PgConnection,
    agent: &str,
    owner: &str,
) -> sqlx::Result<Option<&'static str>> {
    let row: Option<(bool, bool)> = sqlx::query_as(
        "select a.deleted_at is null and a.disabled_at is null, coalesce(c.owner_account_id = $2::uuid, false) \
           from account a left join agent_config c on c.account_id = a.id where a.id = $1::uuid",
    )
    .bind(agent)
    .bind(owner)
    .fetch_optional(conn)
    .await?;
    Ok(match row {
        Some((true, true)) => None,
        Some((true, false)) => Some("speaker_not_yours"),
        _ => Some("speaker_off"),
    })
}
