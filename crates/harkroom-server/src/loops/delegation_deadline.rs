//! 위임 기한 스윕(S5.4 L1) — TS `services/delegations.ts` 의 `sweepV2` 와 그것이 부르는 `autoCloseDelegations`·
//! `flushDelegationUpdates`·`markSettledQuietly` 를 옮긴다. 문지기 이름 `delegation.deadline`.
//!
//! - **옛 침묵 기한은 없다(D3).** 기한(`deadline_at`)이 지난 위임을 훑어 밀거나·위임자에게 멈춤을 알리거나(v1)·무응답으로 닫던(v0)
//!   갈래(TS `expireOne`)를 걷었다. 말없이 끝난 담당은 목적 루프(`core::objective_loop`)가 다시 부르고, 멈추면 위임자에게
//!   알린다(`core::objective_stall::notify_lead`). 판정을 놓친 턴 끝은 아래 늦은 판정이 줍는다. `deadline_at` 칸은 남아 있지만
//!   이 루프는 읽지 않는다.
//! - 15초마다: 못 잡힌 위임 감시(스위치) → 닫힘 훅을 놓친 하위 작업 맞춤 → 늦은 판정(스위치) → 닫힌 부름의 보고처 목적 다시 부르기
//!   (P4, 목적 루프 `on`).
//! - v1(`HARKROOM_DELEGATION_V2` 켜짐)이면 이어서 `sweepV2`: 자동 닫힘(idle·max_age) + 턴 끝 update 를 한 트랜잭션으로.
//! - 신호(`inbox.updated`·`thread.reportWakes.changed`·대기 줄 `message.updated`)는 같은 트랜잭션의 outbox 로 — 커밋 뒤에만 나간다
//!   ([`announce`]). TS 는 커밋 뒤에 직접 친다. 순서는 같다.
//! - **스위치를 모르면 띄우지 않는다.** `HARKROOM_DELEGATION_V2` 가 없으면(`None`) v0/v1 을 고를 수 없으므로 `main.rs` 가 이 루프를
//!   띄우지 않는다(TS 에 남는다 — `msg_post.rs` 의 위임 갈래와 같은 선택). 권한 표가 모자라도 띄우지 않는다.
use super::{GateResult, run_gated};
use crate::core::turn_settle::fold_wakes_for_delegation;
use crate::core::wake_preempt::{Preempted, announce};
use sqlx::PgPool;
use std::time::Duration;

/// TS `DELEGATION_SWEEP_INTERVAL_MS`.
pub const DELEGATION_SWEEP_INTERVAL: Duration = Duration::from_secs(15);
/// TS `DELEGATION_SWEEP_BATCH`.
pub const DELEGATION_SWEEP_BATCH: i64 = 20;
/// TS `DELEGATION_IDLE_SEC`.
pub const DELEGATION_IDLE_SEC: i32 = 6 * 60 * 60;
/// TS `DELEGATION_MAX_AGE_SEC`.
pub const DELEGATION_MAX_AGE_SEC: i32 = 24 * 60 * 60;
/// TS `DELEGATION_UPDATE_QUIET_SEC`.
pub const DELEGATION_UPDATE_QUIET_SEC: i32 = 60;
/// TS `DELEGATION_UPDATE_LIMIT`.
pub const DELEGATION_UPDATE_LIMIT: i32 = 40;

/// 이 루프가 쓰는 권한 — homelab GRANT 와 같아야 한다. 없으면 `main.rs` 가 루프를 띄우지 않는다(TS 에 남는다).
pub const DELEGATION_DEADLINE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation.notified_at", "UPDATE"),
    ("team_delegation_item", "SELECT"),
    ("team_delegation_item.outcome", "UPDATE"),
    ("team_delegation_item.closed_at", "UPDATE"),
    ("team_delegation_item.closed_reason", "UPDATE"),
    ("team_delegation_item.update_pending_message_id", "UPDATE"),
    ("team_delegation_item.update_pending_at", "UPDATE"),
    ("team_delegation_item.update_count", "UPDATE"),
    ("agent_wake", "SELECT"),
    ("agent_wake.canceled_at", "UPDATE"),
    ("agent_wake.canceled_by_message_id", "UPDATE"),
    ("secret_turn_lease", "SELECT"),
    ("message", "SELECT"),
    ("message.meta", "UPDATE"),
    ("inbox", "SELECT"),
    ("inbox", "INSERT"),
    ("inbox", "DELETE"),
    ("inbox.reason", "UPDATE"),
    ("event_outbox", "INSERT"),
];
pub const DELEGATION_DEADLINE_SEQUENCE_PRIVILEGES: &[(&str, &str)] =
    &[("event_outbox_id_seq", "USAGE")];

/// TS `MARK_SETTLED_QUIETLY_SQL`.
const MARK_SETTLED_QUIETLY_SQL: &str = "update team_delegation d set notified_at = now() \
     where d.id = any($1::uuid[]) and d.notified_at is null \
       and not exists (select 1 from team_delegation_item i where i.delegation_id = d.id and i.outcome is null)";

/// TS `autoCloseDelegations` — 보고 뒤 idle, 만든 지 max_age 면 `closed`. 깨우지 않는다. 닫은 의무 수.
pub async fn auto_close(conn: &mut sqlx::PgConnection) -> Result<u64, sqlx::Error> {
    Ok(auto_close_ids(conn).await?.0)
}

/// [`auto_close`] 의 몸통 — 닫은 의무 수와 그 위임 id 들(F1b 가 마지막 자기 조각인지 본다).
async fn auto_close_ids(conn: &mut sqlx::PgConnection) -> Result<(u64, Vec<String>), sqlx::Error> {
    let idle: Vec<String> = sqlx::query_scalar(
        "update team_delegation_item \
            set outcome = 'closed', closed_reason = 'idle', update_pending_message_id = null, update_pending_at = null \
          where outcome = 'reported' and coalesce(last_activity_at, closed_at) < now() - make_interval(secs => $1) \
          returning delegation_id::text",
    )
    .bind(DELEGATION_IDLE_SEC)
    .fetch_all(&mut *conn)
    .await?;
    let aged: Vec<String> = sqlx::query_scalar(
        "update team_delegation_item i \
            set outcome = 'closed', closed_reason = 'max_age', closed_at = coalesce(i.closed_at, now()), \
                update_pending_message_id = null, update_pending_at = null \
           from team_delegation d \
          where d.id = i.delegation_id and (i.outcome is null or i.outcome = 'reported') \
            and d.created_at < now() - make_interval(secs => $1) \
          returning i.delegation_id::text",
    )
    .bind(DELEGATION_MAX_AGE_SEC)
    .fetch_all(&mut *conn)
    .await?;
    // A1 측정 — 위임 결말(자동 닫힘). 기록만. 롤백되면 한 번 더 적힐 수 있다(근삿값).
    crate::core::measure::delegation_outcomes(&idle, "closed", Some("idle"));
    crate::core::measure::delegation_outcomes(&aged, "closed", Some("max_age"));
    // D1 그림자 — 자동으로 닫힌 의무의 하위 작업(이미 끝난 작업은 그대로). 이 tx 밖(다른 연결)에서 돈다. 기록만.
    crate::core::work_shadow::delegation_closed(&idle, None, "closed", Some("idle"));
    crate::core::work_shadow::delegation_closed(&aged, None, "closed", Some("max_age"));
    let n = (idle.len() + aged.len()) as u64;
    let ids: Vec<String> = idle.into_iter().chain(aged).collect();
    if !ids.is_empty() {
        sqlx::query(MARK_SETTLED_QUIETLY_SQL)
            .bind(&ids)
            .execute(&mut *conn)
            .await?;
        // 나이로 닫힌 미결 담당을 위임 글의 열린 목록에서 뺀다(idle 은 이미 보고한 담당이라 목록이 그대로다).
        crate::core::turn_settle::sync_open_announce(conn, &ids).await?;
    }
    Ok((n, ids))
}

/// TS `flushDelegationUpdates` — 턴이 끝난 담당의 대기 중 update 를 위임자 inbox 로. 깨운 위임자는 `out.woke` 에.
pub async fn flush_updates(
    conn: &mut sqlx::PgConnection,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    let due: Vec<(String, String, String, String, String, i32)> = sqlx::query_as(
        "select i.delegation_id::text, i.delegate_account_id::text, i.update_pending_message_id::text, \
                d.lead_account_id::text, d.thread_root_id::text, i.update_count \
           from team_delegation_item i \
           join team_delegation d on d.id = i.delegation_id \
          where i.update_pending_message_id is not null \
            and d.lead_account_id <> i.delegate_account_id \
            and (i.update_pending_at <= now() - make_interval(secs => $1) \
                 or exists ( \
                   select 1 from secret_turn_lease l \
                    where l.agent_id = i.delegate_account_id and l.thread_root_id = d.thread_root_id \
                      and l.created_at <= i.update_pending_at \
                      and coalesce(l.ended_at, case when l.expires_at <= now() then l.expires_at end) >= i.update_pending_at)) \
          order by i.update_pending_at \
          limit $2 \
          for update of i skip locked",
    )
    .bind(DELEGATION_UPDATE_QUIET_SEC)
    .bind(DELEGATION_SWEEP_BATCH)
    .fetch_all(&mut *conn)
    .await?;
    for (delegation, delegate, message, lead, root, count) in due {
        sqlx::query(
            "update team_delegation_item set update_pending_message_id = null, update_pending_at = null \
              where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
        )
        .bind(&delegation)
        .bind(&delegate)
        .execute(&mut *conn)
        .await?;
        if count >= DELEGATION_UPDATE_LIMIT {
            sqlx::query(
                "update message set meta = coalesce(meta, '{}'::jsonb) || jsonb_build_object('delegationUpdateSkipped', 'limit') \
                  where id = $1::uuid",
            )
            .bind(&message)
            .execute(&mut *conn)
            .await?;
            continue;
        }
        // 읽지 않은 update 는 (위임자, 위임) 당 하나.
        let dropped: Vec<i64> = sqlx::query_scalar(
            "delete from inbox x using message m \
              where x.account_id = $1::uuid and x.reason = 'delegation_update' and x.read_at is null \
                and m.id = x.message_id and m.thread_root_id = $2::uuid and m.author_id = $3::uuid and x.message_id <> $4::uuid \
              returning x.id",
        )
        .bind(&lead)
        .bind(&root)
        .bind(&delegate)
        .bind(&message)
        .fetch_all(&mut *conn)
        .await?;
        // 지운 줄의 깨움도 닫는다 — 갈음된 부름이 깨움 행에만 열려 남지 않게.
        crate::core::wake_write::cancel_deleted(conn, &dropped).await;
        // 에이전트 inbox 줄은 없다(E3-4) — 같은 걸러내기로 깨움 행을 닫는다.
        sqlx::query(crate::core::wake_only::CANCEL_SUPERSEDED_SQL)
            .bind(&lead)
            .bind(&root)
            .bind(&delegate)
            .bind(&message)
            .execute(&mut *conn)
            .await?;
        let converted = sqlx::query(
            "update inbox set reason = 'delegation_update' \
              where account_id = $1::uuid and message_id = $2::uuid and reason in ('mention', 'delegation_update')",
        )
        .bind(&lead)
        .bind(&message)
        .execute(&mut *conn)
        .await?;
        if converted.rows_affected() == 0 {
            sqlx::query(
                "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'delegation_update')",
            )
            .bind(&lead)
            .bind(&message)
            .execute(&mut *conn)
            .await?;
        }
        // 넣었든 바꿔 적었든 깨움 행을 맞춘다.
        crate::core::wake_write::along_one(conn, &message, &lead).await?;
        sqlx::query(
            "update team_delegation_item set update_count = update_count + 1 \
              where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
        )
        .bind(&delegation)
        .bind(&delegate)
        .execute(&mut *conn)
        .await?;
        fold_wakes_for_delegation(conn, &delegation, &lead, &root, &message, out).await?;
        out.woke.push(lead);
    }
    Ok(())
}

/// TS `sweepV2` — 자동 닫힘과 턴 끝 update 를 한 트랜잭션으로.
async fn sweep_v2(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let (_, closed) = auto_close_ids(&mut tx).await?;
    let mut out = Preempted::default();
    // F1b — 자동 닫힘이 마지막 자기 조각을 닫았으면 보류해 둔 형제와 함께 한 번 깨운다. 스위치가 꺼져 있으면 아무것도 하지 않는다.
    out.woke
        .extend(crate::core::split_collect::after_quiet_close(&mut tx, &closed).await?);
    flush_updates(&mut tx, &mut out).await?;
    // TS 는 깨운 위임자를 `new Set` 으로 한 번씩만 친다.
    let mut seen = std::collections::HashSet::new();
    out.woke.retain(|a| seen.insert(a.clone()));
    announce(&mut tx, &out).await?;
    tx.commit().await
}

/// TS `sweep` — 기한이 지난 위임을 훑던 갈래(TS `expireOne`)는 없다(D3). 감시·맞춤·늦은 판정을 돌리고 v1 이면 `sweepV2`.
pub async fn sweep(pool: &PgPool, v2: bool) -> Result<(), sqlx::Error> {
    // 턴이 서지 않은 위임 감시 — 켜지 않았거나 위임자 알림이 꺼져 있으면 아무것도 하지 않는다. 실패는 그 안에서 삼킨다.
    crate::core::delegation_recall::sweep_unjudged().await;
    // FX2a — 닫힘 훅을 놓친 하위 작업을 다시 맞춘다(60초에 한 번, 작업 그림자가 꺼져 있으면 아무것도 하지 않는다). 실패는 그 안에서 삼킨다.
    crate::core::work_shadow::resync_closed().await;
    // FX2b — 판정을 놓친 턴 끝을 늦게 판정한다(60초에 한 번, 스위치 `HARKROOM_LATE_JUDGE` 가 꺼져 있으면 아무것도 하지 않는다).
    // 맞춤 뒤에 돈다 — 방금 뒤늦게 닫힌 아래 작업의 윗 작업을 다음 훑기에서 줍는다. 실패는 그 안에서 삼킨다.
    crate::core::turn_end_judge::late_sweep().await;
    // P4 — 닫힌 부름의 보고처 목적을 다시 부른다(닫힌 지 3분이 지나도록 위임자가 보고처에 쓰지 않았을 때 한 번). 기한이 조용히 닫은
    // 부름(idle·max_age)도 `notified_at` 을 찍으므로 여기서 보고처의 위임자가 깬다. 목적 루프가 `on` 이 아니면 아무것도 하지 않는다.
    crate::core::objective_loop::sweep_report_to().await;
    if v2 {
        sweep_v2(pool).await?;
    }
    Ok(())
}

/// `HARKROOM_DELEGATION_V2` 를 읽는다 — 값이 없으면 `None`(루프를 띄우지 않는다). 낱말은 TS 와 같다.
pub fn v2_switch(raw: Option<&str>) -> Option<bool> {
    crate::core::msg_post::delegation_v2(raw)
}

/// 15초마다 문지기 아래서 sweep. `v2` 는 기동 때 읽은 `HARKROOM_DELEGATION_V2`(값이 있을 때만 띄운다).
pub fn spawn(gate: PgPool, pool: PgPool, v2: bool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(DELEGATION_SWEEP_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            match run_gated(&gate, "delegation.deadline", || sweep(&pool, v2)).await {
                GateResult::Gate(e) => eprintln!("loop delegation.deadline: gate failed: {e}"),
                GateResult::Sweep(e) => eprintln!("loop delegation.deadline: sweep failed: {e}"),
                _ => {}
            }
        }
    })
}
