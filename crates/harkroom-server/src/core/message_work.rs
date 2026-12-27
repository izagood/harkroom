//! CL-9 N5 — 글을 일에 붙인다(`message.work_id`, 마이그레이션 240).
//!
//! - **새 글만** 적는다. 옛 글(240 전)의 `work_id` 는 비어 있고, 채우기는 N2(옛 글 이관) 몫이다.
//! - 작업 로그 칸(`lane = 'work'`) 에이전트 글은 INSERT 때 [`author_work`] 로 쓴 이의 그 스레드 열린 작업을 싣는다 —
//!   위임으로 받은 하위 작업이 먼저, 없으면 가장 새 열린 작업. 채팅 칸 글·사람 글은 비운다.
//! - 위임 글은 [`delegation_in_tx`] 가 같은 트랜잭션에서 하위 작업 행을 세우고(옛 그림자는 커밋 뒤 따로 적었다) 그 글의
//!   `work_id` 를 첫 하위 작업(담당 순)으로 고친다 — 위임 글이 그 위임의 일에 붙는다.
//! - 실패 쪽: 둘 다 세이브포인트 안에서 돈다. 오류가 나면 되돌리고 글 쓰기는 이어진다 — `work_id` 는 비고, 위임 작업 행은
//!   예전처럼 커밋 뒤 따로 적는다([`super::work_shadow::delegation_created`]). 판정 실패가 글 쓰기 실패가 되지 않는다.
//! - 켜기: 기동 때 글 쓰기 풀에 [`WORK_ID_WRITE_PRIVILEGES`] 가 있고 위임 그림자([`super::work_shadow::enabled`])가 켜졌을 때만.
//!   꺼져 있으면 아무것도 하지 않는다(지금 동작 그대로).
//! - 칸을 고르는 재료는 서버 값뿐이다(작업 원장·위임 원장). 에이전트가 meta 로 `work_id` 를 고를 길은 없다.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 글 쓰기 풀에 드는 권한 — INSERT 때 싣기 + 위임 글 고치기. 작업 표 쓰기는 [`super::work_shadow::WORK_SHADOW_PRIVILEGES`].
pub const WORK_ID_WRITE_PRIVILEGES: &[(&str, &str)] =
    &[("message.work_id", "INSERT"), ("message.work_id", "UPDATE")];

static WRITE_READY: AtomicBool = AtomicBool::new(false);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// 기동 때 [`WORK_ID_WRITE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_write() {
    WRITE_READY.store(true, Ordering::Relaxed);
}

/// 글을 일에 붙이는가 — 권한 + 위임 그림자가 켜졌을 때만.
pub fn write_ready() -> bool {
    WRITE_READY.load(Ordering::Relaxed) && super::work_shadow::enabled()
}

/// 세이브포인트를 되돌린 수(지표 `harkroom_message_work_fallbacks_total`).
pub fn fallbacks() -> u64 {
    FALLBACKS.load(Ordering::Relaxed)
}

/// 지표 — 켜짐(gauge)과 되돌린 수(counter).
pub fn render(out: &mut String) {
    use std::fmt::Write as _;
    let n = "harkroom_message_work_on";
    let _ = writeln!(
        out,
        "# HELP {n} posts are attached to their work (message.work_id) in the post transaction\n# TYPE {n} gauge\n{n} {}",
        u8::from(write_ready())
    );
    let n = "harkroom_message_work_fallbacks_total";
    let _ = writeln!(
        out,
        "# HELP {n} posts whose work attach rolled back to a savepoint (post kept, work_id empty)\n# TYPE {n} counter\n{n} {}",
        fallbacks()
    );
}

fn record_failure(what: &str, e: &sqlx::Error) {
    FALLBACKS.fetch_add(1, Ordering::Relaxed);
    let code = e
        .as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()))
        .unwrap_or_else(|| "io".into());
    eprintln!("message work: {what} fell back ({code})");
}

/// 쓴 이의 그 스레드 열린 작업 — 위임으로 받은 하위 작업이 먼저, 그다음 가장 새것. `$1` 스레드 머리, `$2` 쓴 이.
pub const AUTHOR_WORK_SQL: &str = "select w.id::text from work w \
     where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null \
     order by (w.delegation_id is not null) desc, w.created_at desc, w.id desc limit 1";

/// 위임 글을 그 위임의 첫 하위 작업에 붙인다. `$1` 글, `$2` 작업.
pub const SET_WORK_SQL: &str = "update message set work_id = $2::uuid where id = $1::uuid";

/// INSERT 에 실을 `work_id` — 작업 로그 칸 에이전트 답글만. 못 읽으면 `None`(글 쓰기는 이어진다).
pub async fn author_work(
    tx: &mut sqlx::PgConnection,
    work_lane: bool,
    author_is_agent: bool,
    root: Option<&str>,
    author: &str,
) -> Result<Option<String>, sqlx::Error> {
    let Some(root) = root.filter(|r| super::msg_read::is_uuid(r)) else {
        return Ok(None);
    };
    if !(work_lane && author_is_agent && write_ready()) {
        return Ok(None);
    }
    let mut sp = sqlx::Acquire::begin(&mut *tx).await?;
    let got: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(AUTHOR_WORK_SQL)
        .bind(root)
        .bind(author)
        .fetch_optional(&mut *sp)
        .await;
    match got {
        Ok(w) => {
            sp.commit().await?;
            Ok(w)
        }
        Err(e) => {
            sp.rollback().await?;
            record_failure("author work", &e);
            Ok(None)
        }
    }
}

/// 위임 글과 같은 트랜잭션에서 하위 작업 행을 세우고 그 글을 첫 하위 작업에 붙인다.
/// `true` 면 섰다(커밋 뒤 따로 적지 않는다). `false` 면 꺼져 있거나 되돌렸다 — 부르는 쪽이 커밋 뒤 예전 길로 적는다.
pub async fn delegation_in_tx(
    tx: &mut sqlx::PgConnection,
    delegation_id: &str,
    message_id: &str,
) -> Result<bool, sqlx::Error> {
    if !write_ready() {
        return Ok(false);
    }
    let mut sp = sqlx::Acquire::begin(&mut *tx).await?;
    let r: Result<(), sqlx::Error> = async {
        let made = super::work_shadow::delegation_created_on(&mut sp, delegation_id).await?;
        if let Some(first) = made.first() {
            sqlx::query(SET_WORK_SQL)
                .bind(message_id)
                .bind(first)
                .execute(&mut *sp)
                .await?;
        }
        Ok(())
    }
    .await;
    match r {
        Ok(()) => {
            sp.commit().await?;
            Ok(true)
        }
        Err(e) => {
            sp.rollback().await?;
            record_failure("delegation work", &e);
            Ok(false)
        }
    }
}
