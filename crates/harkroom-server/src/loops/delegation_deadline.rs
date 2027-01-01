//! 위임 기한 스윕(S5.4 L1) — TS `services/delegations.ts` 의 `sweepV2` 와 그것이 부르는 `flushDelegationUpdates` 를 옮긴다
//! (`autoCloseDelegations`·`markSettledQuietly` 는 자동 닫힘과 함께 걷었다). 문지기 이름 `delegation.deadline`.
//!
//! - **옛 침묵 기한은 없다(D3).** 기한(`deadline_at`)이 지난 위임을 훑어 밀거나·위임자에게 멈춤을 알리거나(v1)·무응답으로 닫던(v0)
//!   갈래(TS `expireOne`)를 걷었다. 말없이 끝난 담당은 목적 루프(`core::objective_loop`)가 다시 부르고, 멈추면 위임자에게
//!   알린다(`core::objective_stall::notify_lead`). 판정을 놓친 턴 끝은 아래 늦은 판정이 줍는다. `deadline_at` 칸은 남아 있지만
//!   이 루프는 읽지 않는다.
//! - 15초마다: 못 잡힌 위임 감시(스위치) → 닫힘 훅을 놓친 하위 작업 맞춤 → 늦은 판정(스위치) → 닫힌 부름의 보고처 목적 다시 부르기
//!   (P4, 목적 루프 `on`).
//! - v1(언제나 — 옛 스위치 `HARKROOM_DELEGATION_V2` 는 걷었다)이면 이어서 `sweepV2`: 턴 끝 update 를 한 트랜잭션으로. 시간으로 닫던
//!   자동 닫힘(idle 6시간·max_age 24시간)은 걷었다 — 의무는 보고·실패·중단·위임자 닫기·대체로만 닫힌다.
//! - 신호(`inbox.updated`·`thread.reportWakes.changed`·대기 줄 `message.updated`)는 같은 트랜잭션의 outbox 로 — 커밋 뒤에만 나간다
//!   ([`announce`]). TS 는 커밋 뒤에 직접 친다. 순서는 같다.
//! - 권한 표가 모자라면 `main.rs` 가 띄우지 않는다.
use super::{GateResult, run_gated};
use crate::core::turn_settle::fold_wakes_for_delegation;
use crate::core::wake_preempt::{Preempted, announce};
use sqlx::PgPool;
use std::time::Duration;

/// TS `DELEGATION_SWEEP_INTERVAL_MS`.
pub const DELEGATION_SWEEP_INTERVAL: Duration = Duration::from_secs(15);
/// TS `DELEGATION_SWEEP_BATCH`.
pub const DELEGATION_SWEEP_BATCH: i64 = 20;
/// TS `DELEGATION_UPDATE_QUIET_SEC`.
pub const DELEGATION_UPDATE_QUIET_SEC: i32 = 60;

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

/// V3 — 진행 소식 깨움을 걷는 스위치의 이름(`HARKROOM_NO_PROGRESS_WAKE`, 기본 꺼짐).
pub const NO_PROGRESS_WAKE_ENV: &str = crate::core::switches::NO_PROGRESS_WAKE.key;

/// 스위치 글자 → 걷는가(순수). `on` 만 켬이다.
pub fn parse_no_progress_wake(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// 그 위임자에게 유효한 스위치와, 그 값이 시험 범위 줄에서 왔는가(`switches::read_traced`). 이 스위치가 바꾸는 것은 위임자의 깨움이라
/// 주체는 위임자다 — `lead` 는 위임 행(`team_delegation.lead_account_id`)에서 읽은 값만 준다.
pub fn no_progress_wake_for(lead: &str) -> (bool, bool) {
    let r =
        crate::core::switches::read_traced(&crate::core::switches::NO_PROGRESS_WAKE, Some(lead));
    (parse_no_progress_wake(Some(r.value)), r.trial)
}

/// update 로 실린 글이 「진행 소식」인가(순수) — 결과 글(`message.report`·`message.fail`, `meta.kind` 가 `report`·`failure`)이 아닌 것 전부.
/// 결과 글은 결말이다(보고된 의무에 온 다음 보고·닫힌 위임에 늦게 온 보고) — 스위치와 상관없이 위임자를 깨운다.
/// 물음은 이 길로 오지 않는다: `expect: "reply"` 의 첫 답은 의무를 닫으며 깨우고, 카드·`agent.call` 은 제 inbox 줄로 깨운다.
pub fn is_progress_news(meta_kind: Option<&str>) -> bool {
    !matches!(meta_kind, Some("report" | "failure"))
}

/// update 한 건의 측정 줄(순수) — 글 본문·핸들은 싣지 않는다. 스위치 값이 시험 범위 줄에서 왔을 때만(`trial`) 시험 표지를 붙인다.
pub fn update_event(
    delegation: &str,
    lead: &str,
    root: &str,
    progress: bool,
    woke: bool,
    (no_progress_wake, trial): (bool, bool),
) -> crate::core::measure::Event {
    let mut detail = serde_json::json!({
        "news": if progress { "progress" } else { "result" },
        "woke": woke,
        "noProgressWake": no_progress_wake,
    });
    if trial {
        detail[crate::core::switch_trial::TRIAL_MARK] = serde_json::json!(true);
    }
    crate::core::measure::Event {
        kind: crate::core::measure::KIND_DELEGATION_UPDATE,
        account_id: Some(lead.to_owned()),
        thread_root_id: Some(root.to_owned()),
        ref_id: Some(delegation.to_owned()),
        detail: Some(detail),
        ..Default::default()
    }
}

/// TS `flushDelegationUpdates` — 턴이 끝난 담당의 대기 중 update 를 위임자 inbox 로. 깨운 위임자는 `out.woke` 에.
/// 스위치 [`NO_PROGRESS_WAKE_ENV`] 가 켜져 있으면 진행 소식은 깨우지 않는다([`flush_updates_with`]).
pub async fn flush_updates(
    conn: &mut sqlx::PgConnection,
    out: &mut Preempted,
) -> Result<(), sqlx::Error> {
    flush_updates_with(conn, out, no_progress_wake_for).await
}

/// [`flush_updates`] 의 몸 — 스위치는 줄마다 그 위임자로 읽는다(`switch` 는 위임자 → (켬, 시험 값인가)). 켜져 있으면 진행 소식([`is_progress_news`])은 대기 표시만 비우고 위임자의 inbox·깨움·
/// update 횟수를 건드리지 않는다(V3). 그 글은 스레드에 그대로 있고 의무의 `last_activity_at` 도 글 쓸 때 이미 찍혔다 — 위임자는 다음에
/// 깨어날 때 작업 사실 줄에서 본다. 거짓이면 옛 동작 그대로다. 어느 쪽이든 측정 줄 하나를 남긴다.
pub async fn flush_updates_with(
    conn: &mut sqlx::PgConnection,
    out: &mut Preempted,
    switch: impl Fn(&str) -> (bool, bool),
) -> Result<(), sqlx::Error> {
    let due: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "select i.delegation_id::text, i.delegate_account_id::text, i.update_pending_message_id::text, \
                d.lead_account_id::text, d.thread_root_id::text \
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
    for (delegation, delegate, message, lead, root) in due {
        sqlx::query(
            "update team_delegation_item set update_pending_message_id = null, update_pending_at = null \
              where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
        )
        .bind(&delegation)
        .bind(&delegate)
        .execute(&mut *conn)
        .await?;
        // V3 — 결과 글이 아니면 진행 소식이다. 글이 지워졌으면(줄 없음) 옛 동작대로 둔다.
        let meta_kind: Option<Option<String>> =
            sqlx::query_scalar("select meta->>'kind' from message where id = $1::uuid")
                .bind(&message)
                .fetch_optional(&mut *conn)
                .await?;
        let progress = meta_kind
            .as_ref()
            .is_some_and(|k| is_progress_news(k.as_deref()));
        let (no_progress_wake, trial) = switch(&lead);
        let skip = no_progress_wake && progress;
        crate::core::measure::record(update_event(
            &delegation,
            &lead,
            &root,
            progress,
            !skip,
            (no_progress_wake, trial),
        ));
        if skip {
            continue;
        }
        // 읽지 않은 update 는 (위임자, 위임) 당 하나 — 의무 하나의 update 횟수 상한은 두지 않는다(갈음이 묶음을 맡는다).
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
        let stamp = crate::core::wake_origin::delegation_news(
            conn,
            &lead,
            &delegation,
            &delegate,
            &message,
        )
        .await;
        crate::core::wake_write::along_one(conn, &message, &lead, &stamp).await?;
        // W1 — update 로 위임자를 깨운 행에 그 위임 id 를 찍는다(찍기만).
        crate::core::delegation_thread::stamp_wake(conn, &message, &lead, &delegation).await;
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

/// TS `sweepV2` — 턴 끝 update 를 한 트랜잭션으로. 시간으로 의무를 닫던 자동 닫힘(보고 뒤 6시간 idle·만든 지 24시간 max_age)은
/// 걷었다 — 의무는 담당의 보고·실패·중단, 위임자의 닫기, 같은 담당에게 새로 넘김(superseded)으로만 닫힌다. 옛 행의 `idle`·`max_age`
/// 까닭은 그대로 읽힌다.
async fn sweep_v2(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut out = Preempted::default();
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
    // 사람이 멈춘 턴이 남긴 열린 뿌리를 마저 닫는다(60초에 한 번). 실패는 그 안에서 삼킨다.
    crate::core::turn_end_judge::stopped_sweep().await;
    // P4 — 닫힌 부름의 보고처 목적을 다시 부른다(닫힌 지 3분이 지나도록 위임자가 보고처에 쓰지 않았을 때 한 번).
    // 목적 루프가 `on` 이 아니면 아무것도 하지 않는다.
    crate::core::objective_loop::sweep_report_to().await;
    if v2 {
        sweep_v2(pool).await?;
    }
    Ok(())
}

/// 15초마다 문지기 아래서 sweep. `v2` 는 언제나 참이다(`main.rs`) — 시험이 v0 길을 볼 때만 거짓을 준다.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_drops_the_progress_wake() {
        for raw in [
            None,
            Some(""),
            Some("off"),
            Some("1"),
            Some("true"),
            Some("shadow"),
        ] {
            assert!(!parse_no_progress_wake(raw), "{raw:?}");
        }
        for raw in [Some("on"), Some(" ON\n")] {
            assert!(parse_no_progress_wake(raw), "{raw:?}");
        }
        assert_eq!(NO_PROGRESS_WAKE_ENV, "HARKROOM_NO_PROGRESS_WAKE");
    }

    #[test]
    fn result_posts_are_not_progress_news() {
        assert!(!is_progress_news(Some("report")));
        assert!(!is_progress_news(Some("failure")));
        assert!(is_progress_news(None));
        assert!(is_progress_news(Some("ask")));
        assert!(is_progress_news(Some("delegation")));
        assert!(is_progress_news(Some("")));
    }

    #[test]
    fn the_update_event_carries_ids_and_branches_only() {
        let e = update_event("d", "l", "r", true, false, (true, false));
        assert_eq!(e.kind, "delegation.update");
        assert_eq!(e.ref_id.as_deref(), Some("d"));
        assert_eq!(e.account_id.as_deref(), Some("l"));
        assert_eq!(e.thread_root_id.as_deref(), Some("r"));
        assert_eq!(
            e.detail,
            Some(serde_json::json!({ "news": "progress", "woke": false, "noProgressWake": true }))
        );
        let e = update_event("d", "l", "r", false, true, (false, false));
        assert_eq!(e.detail.unwrap()["news"], "result");
        // 시험 값이 적용된 줄에만 표지가 붙는다.
        let e = update_event("d", "l", "r", true, false, (true, true));
        assert_eq!(e.detail.unwrap()["trial"], true);
    }
}
