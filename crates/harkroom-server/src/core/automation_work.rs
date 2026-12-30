//! 자동화가 시작한 일의 기록(마이그레이션 300) — 회차 글이 깨운 에이전트마다 한 줄. **적기만** 한다: 이 표를 읽어 판정하는 곳은 없다.
//!
//! - 사람의 일([`super::wake_origin`] 의 `auth_work`)에 섞지 않는다. 자동화로 깬 턴의 `auth_work_id` 는 지금처럼 비므로, 그 칸을 보는 판정
//!   (머지·도구 줄·7일 허가·채널 허가·카드)은 이 일을 모른다. 이 표를 판정에 이으려면 먼저 표지를 보고 가르는 길이 있어야 한다.
//! - 승인은 `approved_at` 이 아니라 사람이 앱에서 한 승인(`mandate_session_at`)과, 그때의 본문·채널·트리거 지문으로 적는다. 회차가 실제로
//!   보낸 것의 지문도 같이 적어, 승인한 것과 같은지 나중에 견준다.
//! - 회차가 이어 낳은 깨움(넘긴 일·예약)은 적지 않는다.
//! - 회차 글과 같은 트랜잭션의 저장점 안에서 쓴다. 권한이 없거나 실패하면 이 기록만 없고 회차는 그대로 나간다.
use sqlx::{Connection, PgConnection};
use std::sync::atomic::{AtomicBool, Ordering};

/// 적는 데 더 드는 권한(자동화 sweep 의 풀). 없으면 적지 않는다.
pub const AUTOMATION_WORK_PRIVILEGES: &[(&str, &str)] = &[
    ("automation_work", "SELECT"),
    ("automation_work", "INSERT"),
    ("automation.approved_print", "SELECT"),
    ("automation.mandate_session_at", "SELECT"),
    ("automation.trigger", "SELECT"),
    ("wake.message_id", "SELECT"),
    ("wake.account_id", "SELECT"),
    ("wake.origin", "SELECT"),
    ("wake.state", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`AUTOMATION_WORK_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 회차 `$1` 이 세운 글 `$2` 의 깨움마다 한 줄. `$3`·`$4` 는 회차를 잡을 때 읽어 실제로 보낸 본문·채널이다(다시 읽지 않는다).
/// 글의 표지가 그 회차의 것이고 글쓴이가 자동화의 주인(또는 그 이름으로 내기로 한 에이전트 `$5`)일 때만 적는다. 시킨 사람은 언제나 주인이다.
const NOTE_SQL: &str = "insert into automation_work (automation_id, run_id, requester_account_id, assignee_account_id, assignee_owner_id, \
                              source_message_id, channel_id, thread_root_id, trigger_kind, initiated_by, approved_at, approved_print, sent_print) \
     select distinct on (w.account_id) a.id, r.id, a.owner_id, w.account_id, g.owner_account_id, \
            m.id, m.channel_id, coalesce(m.thread_root_id, m.id), r.trigger_kind, r.initiated_by, \
            a.mandate_session_at, a.approved_print, automation_print($3, $4::uuid, a.trigger) \
       from automation_run r \
       join automation a on a.id = r.automation_id \
       join message m on m.id = $2::uuid and m.author_id = coalesce($5::uuid, a.owner_id) and m.meta->'automation'->>'runId' = r.id::text \
       join wake w on w.message_id = m.id and w.origin = 'automation' and w.state <> 'canceled' \
       left join agent_config g on g.account_id = w.account_id \
      where r.id = $1::uuid \
      order by w.account_id \
     on conflict on constraint automation_work_once do nothing";

/// 회차 글을 세운 뒤, 같은 트랜잭션에서 부른다.
pub async fn note(
    conn: &mut PgConnection,
    run: &str,
    message: &str,
    body: &str,
    channel: &str,
    speaker: Option<&str>,
) {
    if !READY.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("automation work: not written (savepoint)");
        return;
    };
    let wrote = sqlx::query(NOTE_SQL)
        .bind(run)
        .bind(message)
        .bind(body)
        .bind(channel)
        .bind(speaker)
        .execute(&mut *sp)
        .await;
    match wrote {
        Ok(_) => {
            if sp.commit().await.is_err() {
                eprintln!("automation work: not written (release)");
            }
        }
        Err(e) => {
            eprintln!(
                "automation work: not written ({})",
                crate::db_trace::kind(&e)
            );
            let _ = sp.rollback().await;
        }
    }
}
