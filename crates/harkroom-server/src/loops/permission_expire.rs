//! 권한 요청 만료 sweep(S5.3 C5c-2b) — TS `services/permissionRequests.ts` 의 `createPermissionExpirySweeper`·
//! `expirePermissionRequests` 와, 그 뒤처리가 부르는 `messages.ts` 의 `syncAskMirrors`·`syncAskBundles`·`wakeAsker` 를 옮긴다.
//!
//! - 한 묶음(최대 [`PERMISSION_EXPIRE_BATCH`])을 한 트랜잭션에서: 시한이 지난 기다리는 요청을 `for update skip locked` 로 잡아
//!   `status = 'expired'`·`decided_at` → 그 카드 meta 의 `permissionRequest` 에 `{status:'expired', decidedAt}` →
//!   아직 열린(답·닫힘 없는) 선택 카드면 `ask` 에 `{closedAt, closedReason:'expired'}`(닫은 사람 없음). 커밋.
//! - 커밋 뒤 요청마다(실패는 기록만 — 만료는 이미 커밋됐다): 감사 `permission.expired`(actor 없음, detail `{requestId}`) →
//!   카드 `message.updated` → 거울·묶음 맞추기 → 이번에 카드를 닫았으면 요청한 에이전트를 한 번 깨운다(`ask_closed`).
//! - TS 는 시각을 앱 시계(`args.now`)로 쓴다. 여기서는 DB `now()` 하나(트랜잭션 안에서 같은 값)를 고르는 조건·`decided_at`·
//!   meta 의 시각 글자에 같이 쓴다(C5c-2a 와 같은 선택).
//! - 이중 실행: 평소엔 문지기(이름 `permission.expire`)가 한쪽만 돌린다. 그 아래에서도 행 단위 `skip locked` + `status = 'pending'`
//!   이 한 요청을 한 번만 만료하고(감사·깨움도 한 번), 카드 닫기는 `closedAt is null` 조건이라 두 번 써지지 않는다.
use super::{GateResult, run_gated};
use crate::core::ask_sync::{AskWake, announce_updated, sync_ask_mirrors, wake_asker};
use crate::write::{AuditEntry, record_audit};
use serde_json::json;
use sqlx::PgPool;
use std::time::Duration;

/// 실패 기록의 머리.
const LABEL: &str = "loop permission.expire";

/// TS `PERMISSION_EXPIRE_BATCH`.
pub const PERMISSION_EXPIRE_BATCH: i64 = 50;
/// TS `PERMISSION_EXPIRE_SWEEP_INTERVAL_MS`.
pub const PERMISSION_EXPIRE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// 이 루프가 쓰는 권한 — homelab GRANT 와 같아야 한다. 없으면 `main.rs` 가 루프를 띄우지 않는다(TS 에 남는다).
/// 칸 단위로 좁힌다: 요청은 `status`·`decided_at` 만, 카드·거울은 `meta` 만 고친다.
pub const PERMISSION_EXPIRE_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request.status", "UPDATE"),
    ("permission_request.decided_at", "UPDATE"),
    ("message.meta", "UPDATE"),
    ("inbox", "INSERT"),
    ("audit_log", "INSERT"),
    ("event_outbox", "INSERT"),
];
pub const PERMISSION_EXPIRE_SEQUENCE_PRIVILEGES: &[(&str, &str)] =
    &[("event_outbox_id_seq", "USAGE")];

/// 만료한 요청 한 줄.
#[derive(Debug, Clone)]
pub struct Expired {
    pub id: String,
    pub agent_id: String,
    pub card_message_id: Option<String>,
    /// 이번 만료가 카드를 실제로 닫았나(이미 사람이 닫은 카드는 그때 깨웠다).
    pub closed_card: bool,
}

/// TS `expirePermissionRequests` — 한 묶음을 만료하고(뒤처리까지 마친 뒤) 만료한 줄을 돌려준다.
/// `request_id` 가 있으면 그 요청만(결정 경로가 만료를 만났을 때 — 지금은 TS 만 부른다).
pub async fn expire_permission_requests(
    pool: &PgPool,
    request_id: Option<&str>,
) -> Result<Vec<Expired>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // TS `toISOString()` 꼴(밀리초·Z) — meta 의 시각 글자를 TS 가 쓴 것과 같은 모양으로.
    let at: String = sqlx::query_scalar(
        "select to_char(now() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .fetch_one(&mut *tx)
    .await?;
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "update permission_request set status = 'expired', decided_at = now() \
          where id in (select id from permission_request \
                        where status = 'pending' and expires_at <= now() and ($1::uuid is null or id = $1::uuid) \
                        order by expires_at limit $2 for update skip locked) \
          returning id::text, agent_id::text, card_message_id::text",
    )
    .bind(request_id)
    .bind(PERMISSION_EXPIRE_BATCH)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, agent_id, card) in rows {
        let mut closed_card = false;
        if let Some(card_id) = &card {
            closed_card = crate::core::card_state::close_card_copy(
                &mut tx,
                card_id,
                crate::core::card_state::CardClose::Expired,
                &at,
                true,
            )
            .await?
            .ask_closed;
        }
        out.push(Expired {
            id,
            agent_id,
            card_message_id: card,
            closed_card,
        });
    }
    tx.commit().await?;
    for r in &out {
        if let Err(e) = follow_up(pool, r).await {
            eprintln!("loop permission.expire: follow-up failed: {e}");
        }
    }
    Ok(out)
}

/// 커밋 뒤 한 줄의 뒤처리(TS 의 `for (const r of rows)` 몸통).
async fn follow_up(pool: &PgPool, r: &Expired) -> Result<(), sqlx::Error> {
    // 만료는 서버가 한 일이다 — 행위자는 없다(security n2). 대상은 그 에이전트.
    record_audit(
        pool,
        AuditEntry {
            action: "permission.expired",
            actor_id: None,
            actor_handle: None,
            target: Some(&r.agent_id),
            ip: None,
            detail: json!({ "requestId": r.id }),
        },
    )
    .await;
    let Some(card) = &r.card_message_id else {
        return Ok(());
    };
    // 트랜잭션 밖 연결 하나 — 문장마다 따로 커밋된다(옮기기 전과 같다). 공용 뒤처리는 `core/ask_sync.rs`.
    let mut conn = pool.acquire().await?;
    announce_updated(&mut conn, card).await?;
    sync_ask_mirrors(&mut conn, LABEL, card).await?;
    if r.closed_card {
        // 행위자는 서버다 — 빈 값이라 자기 깨움 거름에 걸리지 않는다.
        wake_asker(
            &mut conn,
            LABEL,
            Some(&r.agent_id),
            "",
            card,
            AskWake::Closed,
        )
        .await;
    }
    Ok(())
}

// ── 오래된 선택 카드 닫기 ──────────────────────────────────────────────
//
// 선택 카드(ask)에는 시한 칸이 없다 — 답을 못 받은 카드가 「내 차례」 목록에 끝없이 쌓였다(소유자 결정 2026-12-02).
// 그래서 나이로 닫는다: 보통 카드는 [`ASK_STALE_AFTER`], 옛 머지 거절 카드(`meta.mergeDenial`)는 거절 기록이 이미
// 그 시간에 만료돼 눌러도 소용없으므로 [`MERGE_DENIAL_ASK_STALE_AFTER`]. 닫는 모양은 권한 카드 만료와 같다
// (`closedReason: 'expired'`, 닫은 사람 없음) — 카드는 스레드에 남고, 물어본 에이전트를 한 번 깨워 다시 물을지 정하게 한다.
// 권한 카드(`permissionRequest`)는 위 시한 길이 닫고, 거울(`mirrorOf`)은 원본을 따라 `sync_ask_mirrors` 가 닫는다.

/// 보통 선택 카드를 닫는 나이(Postgres interval).
pub const ASK_STALE_AFTER: &str = "7 days";
/// 옛 머지 거절 카드를 닫는 나이(Postgres interval) — 거절 기록의 유효 시간과 같다.
pub const MERGE_DENIAL_ASK_STALE_AFTER: &str = "24 hours";

/// 한 묶음을 잡아 닫는다. 잡는 조건이 닫는 조건을 다 포함한다(답·닫힘 없음) — 잡힌 줄은 반드시 닫힌다.
/// 바깥 `created_at <=` 는 두 나이 중 짧은 것이라 색인(`message_open_ask_created_idx`) 범위로 쓰인다.
const STALE_ASK_SQL: &str = "update message set meta = jsonb_set(meta, '{ask}', (meta->'ask') || $1::jsonb) \
  where id in (select id from message \
                where meta->>'kind' = 'ask' and deleted_at is null \
                  and meta->'ask'->>'closedAt' is null and meta->'ask'->'answeredWith' is null \
                  and meta->'ask'->>'mirrorOf' is null and not (meta ? 'permissionRequest') \
                  and created_at <= now() - least($3::interval, $4::interval) \
                  and created_at <= now() - case when meta ? 'mergeDenial' then $4::interval else $3::interval end \
                order by created_at limit $2 for update skip locked) \
  returning id::text, author_id::text";

/// 나이로 닫은 선택 카드 한 장.
#[derive(Debug, Clone)]
pub struct StaleAsk {
    pub card_message_id: String,
    /// 물어본 쪽(카드를 쓴 계정) — 한 번 깨운다.
    pub asker_id: String,
}

/// 오래된 선택 카드 한 묶음(최대 [`PERMISSION_EXPIRE_BATCH`])을 닫고 뒤처리(알림·거울·묶음·깨움)까지 한다.
pub async fn expire_stale_asks(pool: &PgPool) -> Result<Vec<StaleAsk>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let at: String = sqlx::query_scalar(
        "select to_char(now() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
    )
    .fetch_one(&mut *tx)
    .await?;
    let patch = crate::core::card_state::CardClose::Expired.ask_patch(&at);
    let rows: Vec<(String, String)> = sqlx::query_as(STALE_ASK_SQL)
        .bind(patch.to_string())
        .bind(PERMISSION_EXPIRE_BATCH)
        .bind(ASK_STALE_AFTER)
        .bind(MERGE_DENIAL_ASK_STALE_AFTER)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let out: Vec<StaleAsk> = rows
        .into_iter()
        .map(|(card_message_id, asker_id)| StaleAsk {
            card_message_id,
            asker_id,
        })
        .collect();
    for r in &out {
        if let Err(e) = stale_ask_follow_up(pool, r).await {
            eprintln!("loop permission.expire: stale ask follow-up failed: {e}");
        }
    }
    Ok(out)
}

/// 닫은 카드 한 장의 뒤처리 — 권한 만료의 [`follow_up`] 과 같은 순서(감사 없음: 요청 줄이 없다).
async fn stale_ask_follow_up(pool: &PgPool, r: &StaleAsk) -> Result<(), sqlx::Error> {
    let mut conn = pool.acquire().await?;
    announce_updated(&mut conn, &r.card_message_id).await?;
    sync_ask_mirrors(&mut conn, LABEL, &r.card_message_id).await?;
    wake_asker(
        &mut conn,
        LABEL,
        Some(&r.asker_id),
        "",
        &r.card_message_id,
        AskWake::Closed,
    )
    .await;
    Ok(())
}

/// 카드 글이 지워졌는데 다른 스레드의 같은 요청 줄이 아직 열려 있는 요청의 카드.
const DELETED_SHARED_SQL: &str = "select c.id::text from permission_request p join message c on c.id = p.card_message_id \
  where p.status = 'pending' and c.deleted_at is not null \
    and exists (select 1 from message m where m.meta->'ask'->>'mirrorOf' = c.id::text and m.deleted_at is null \
          and m.meta->'permissionMirror'->>'sameRequest' = 'true' \
          and m.meta->'ask'->>'answeredWith' is null and m.meta->'ask'->>'closedAt' is null) \
  limit $1";

/// 지운 카드를 기다리는 다른 스레드의 줄을 닫고 그 스레드를 깨운다 — 요청의 시한을 기다리지 않는다. 지우기 길의 역할은 글 `meta` 를
/// 고치지 못하므로 그 권한이 있는 이 루프가 한다.
pub async fn close_lines_of_deleted_cards(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let cards: Vec<String> = sqlx::query_scalar(DELETED_SHARED_SQL)
        .bind(PERMISSION_EXPIRE_BATCH)
        .fetch_all(pool)
        .await?;
    for card in &cards {
        let mut tx = pool.begin().await?;
        sync_ask_mirrors(&mut tx, LABEL, card).await?;
        tx.commit().await?;
    }
    Ok(cards.len())
}

/// TS `sweep` — 묶음이 꽉 차는 동안 이어 돈다. 만료한 수(권한 요청 + 나이로 닫은 선택 카드).
pub async fn sweep(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let mut n = 0;
    if let Err(e) = close_lines_of_deleted_cards(pool).await {
        eprintln!("{LABEL}: lines of deleted cards not closed: {e}");
    }
    loop {
        let expired = expire_permission_requests(pool, None).await?.len();
        n += expired;
        if (expired as i64) < PERMISSION_EXPIRE_BATCH {
            break;
        }
    }
    loop {
        let closed = expire_stale_asks(pool).await?.len();
        n += closed;
        if (closed as i64) < PERMISSION_EXPIRE_BATCH {
            return Ok(n);
        }
    }
}

/// 1분마다 문지기 아래서 sweep. `gate` 는 문지기 풀, `pool` 은 sweep 풀(다른 루프와 같다).
pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PERMISSION_EXPIRE_SWEEP_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            match run_gated(&gate, "permission.expire", || async {
                sweep(&pool).await.map(|_| ())
            })
            .await
            {
                GateResult::Gate(e) => eprintln!("loop permission.expire: gate failed: {e}"),
                GateResult::Sweep(e) => eprintln!("loop permission.expire: sweep failed: {e}"),
                _ => {}
            }
        }
    })
}
