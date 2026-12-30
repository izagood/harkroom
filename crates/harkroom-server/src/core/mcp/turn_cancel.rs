//! MCP `turn.cancel` — 일을 넘긴 에이전트가 그 팀원의 도는 턴을 멈춘다(TS `mcpPlugin.ts` `turn.cancel` 과 같다).
//!
//! 릴레이 허브가 Rust 오퍼레이터 코어와 함께 옮겨지면 TS 허브는 비어 있다. 그래서 이 도구는 Rust 가 Rust 허브로 답한다
//! (AC5 안전판의 `operator_core_moved` 거절을 대신한다). 순서·모양은 TS 그대로다:
//! 채널 멤버 확인 → 이 스레드에 내가 넘긴 열린 의무의 팀원(`openDelegatesOf`) → 그 채널·스레드(·sessionId)의 세션만
//! → 허브에 멈춤 신호 → `not_found`(누르는 사이 스스로 끝남)는 건너뜀 → 의무·예약 정리 → 감사 `via: 'delegator'`
//! → `{ canceled, failed, note? }`.
//!
//! F3: 멈춤 신호를 보냈다고 턴이 끊긴 것은 아니다. 신호를 보낸 뒤 [`CONFIRM_WAIT`] 동안 러너의 확인응답(F1
//! `session.cancel.ack{reached:true}`)이나 **cancel 시점 주인 러너**가 세션 끝을 알리는 것을 기다린다(남의 러너 frame·러너 끊김은 끝이 아니다). 확인되면 그 자리에서 의무를 닫고
//! (`confirmed: true`), 확인되지 않으면 결과에 `confirmed: false` 와 까닭을 싣고 **의무는 아직 닫지 않는다** — 뒤에서
//! [`LATE_WAIT`] 까지 더 지켜보다 턴이 끝나면(또는 그 시간이 다 되면) 닫는다 — 이때는 **cancel 을 부른 시각까지 만든**
//! 위임·예약만 닫는다(기다리는 사이 새로 생긴 일은 산다). 지켜보기는 sid 당 하나다. 판정이 끝나면 확인응답 칸을 닫는다.
//! 확인응답을 모르는 옛 러너는 기다리지 않고 예전처럼 바로 닫되 `confirmed: false`(`runner_cannot_ack`)로 적는다.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use super::tools::{err, uuid_arg};
use crate::auth::Account;
use crate::core::relay::{CancelOutcome, RelayHub};
use crate::core::relay_routes::RelayCore;
use crate::core::turn_settle::settle_canceled_turn_before;
use crate::write::{AuditEntry, record_audit};

/// 답하기 전에 확인을 기다리는 시간과 그 사이 들여다보는 간격.
const CONFIRM_WAIT: Duration = Duration::from_secs(5);
const CONFIRM_POLL: Duration = Duration::from_millis(100);
/// 확인되지 않은 멈춤을 뒤에서 더 지켜보는 시간(확인응답 칸 만료 15분 안)과 간격.
const LATE_WAIT: Duration = Duration::from_secs(10 * 60);
const LATE_POLL: Duration = Duration::from_secs(1);

/// 멈춤이 확인됐는가. `Some(까닭)` = 확인됨 — `ack`(러너가 끊었다고 답함) · `ended`(cancel 시점 주인 러너가 끝을 알림).
/// 러너가 「모르는 세션」(`reached:false`)이라 답해도 주인이 끝을 알리지 않았으면 확인이 아니다.
fn confirmed_by(ack: Option<bool>, ended: bool) -> Option<&'static str> {
    if ack == Some(true) {
        Some("ack")
    } else if ended {
        Some("ended")
    } else {
        None
    }
}

/// 기다려도 확인되지 않은 까닭.
fn unconfirmed_code(ack: Option<bool>) -> &'static str {
    if ack == Some(false) {
        "runner_unknown_session"
    } else {
        "no_ack"
    }
}

/// 확인 판정. 칸이 없거나 만료됐으면 확인 못 함(닫힌 쪽).
fn check(hub: &RelayHub, sid: &str) -> Option<&'static str> {
    hub.cancel_check(sid)
        .and_then(|c| confirmed_by(c.ack, c.ended))
}

/// 확인되지 않은 멈춤을 뒤에서 지켜보다 턴이 끝나거나 [`LATE_WAIT`] 가 다 되면 의무를 닫는다 — `cutoff`(cancel 을 부른
/// DB 시각)까지 만든 것만. 그 sid 를 이미 지켜보는 중이면 새로 띄우지 않고 기준 시각만 늦춘다(sid 당 하나).
fn settle_later(
    hub: RelayHub,
    write: PgPool,
    sid: String,
    cutoff: String,
    thread: String,
    agent: String,
    work: String,
) {
    if !hub.watch_late(&sid, &cutoff) {
        return;
    }
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + LATE_WAIT;
        let how = loop {
            // 바로 닫는 길(다시 눌러 확인됨)이 지켜보기를 내렸으면 그쪽이 이미 닫았다.
            if hub.late_cutoff(&sid).is_none() {
                return;
            }
            if let Some(how) = check(&hub, &sid) {
                break how;
            }
            if tokio::time::Instant::now() >= deadline {
                break "timeout";
            }
            tokio::time::sleep(LATE_POLL).await;
        };
        let Some(cutoff) = hub.unwatch_late(&sid) else {
            return;
        };
        hub.forget_cancel_ack(&sid);
        eprintln!("[turn.cancel] late settle session={sid} agent={agent} how={how}");
        settle_canceled_turn_before(&write, &thread, &agent, &work, Some(&cutoff)).await;
    });
}

/// 뒤늦은 정리의 기준 시각 — DB 시계로 잡는다(위임·예약의 `created_at` 과 같은 시계).
const NOW_TEXT: &str = "select clock_timestamp()::text";

/// TS `openDelegatesOf` — 이 스레드에서 `lead` 가 넘긴 **아직 열린** 의무의 팀원들.
const OPEN_DELEGATES: &str = "select distinct i.delegate_account_id::text \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id \
      where d.lead_account_id = $1::uuid \
        and d.thread_root_id = $2::uuid \
        and i.outcome is null";

/// 인자. `sessionId` 는 있으면 uuid 여야 한다. 틀린 인자는 `None` — TS(zod)가 검증 오류로 답한다(허브에 닿지 않는다).
struct Args<'a> {
    channel: &'a str,
    thread: &'a str,
    session: Option<&'a str>,
}

fn parse(args: &Value) -> Option<Args<'_>> {
    let channel = uuid_arg(args, "channelId")?;
    let thread = uuid_arg(args, "threadRootId")?;
    let session = match args.as_object()?.get("sessionId") {
        None => None,
        Some(_) => Some(uuid_arg(args, "sessionId")?),
    };
    Some(Args {
        channel,
        thread,
        session,
    })
}

fn outcome_code(o: &CancelOutcome) -> &'static str {
    match o {
        CancelOutcome::Ok => "ok",
        CancelOutcome::NotFound => "not_found",
        CancelOutcome::NoRunner => "no_runner",
        CancelOutcome::RunnerOutdated => "runner_outdated",
    }
}

/// 읽기 실패. TS 로 넘기면 빈 TS 허브가 「도는 턴 없음」으로 성공처럼 답하므로 넘기지 않는다. 사유는 되비추지 않는다.
fn read_failed() -> String {
    err(
        "internal",
        "could not look up the delegation; nothing was canceled",
    )
}

/// 답 글자. `None` 이면 TS 로 넘긴다(틀린 인자만 — zod 가 검증 오류로 답하고 허브에 닿지 않는다).
pub async fn answer(pool: &PgPool, rc: &RelayCore, me: &Account, args: &Value) -> Option<String> {
    let a = parse(args)?;
    match crate::core::msg_read::channel_visible(pool, &me.id, a.channel).await {
        Ok(true) => {}
        Ok(false) => return Some(err("forbidden", "not a member of this channel")),
        Err(_) => return Some(read_failed()),
    }
    let Ok(delegates) = sqlx::query_scalar::<_, String>(OPEN_DELEGATES)
        .bind(&me.id)
        .bind(a.thread)
        .fetch_all(pool)
        .await
    else {
        return Some(read_failed());
    };
    if delegates.is_empty() {
        return Some(err(
            "not_delegator",
            "그 스레드에 네가 넘긴 열린 의무가 없다 — 넘기지 않은 일은 멈출 수 없다(사람에게 [그만두기]를 부탁하라)",
        ));
    }
    let s = |m: &crate::core::relay::Session, k: &str| {
        m.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
    };
    // (세션, 에이전트, 작업, 멘션 턴이면 그 원인 글)
    let targets: Vec<(String, String, String, Option<String>)> = rc
        .link
        .relay()
        .list_sessions(Some(&delegates))
        .iter()
        .filter(|x| {
            s(x, "channelId") == a.channel
                && s(x, "threadRootId") == a.thread
                && a.session.is_none_or(|sid| s(x, "sessionId") == sid)
        })
        .map(|x| {
            let cause = (s(x, "mode") == "mention").then(|| s(x, "causeMessageId"));
            (
                s(x, "sessionId"),
                s(x, "agentAccountId"),
                s(x, "workId"),
                cause,
            )
        })
        .collect();
    let hub = rc.link.relay();
    // 신호를 보내기 **전에** 기준 시각을 잡는다 — 뒤늦은 정리는 이 시각까지 만든 것만 닫는다.
    let Ok(cutoff) = sqlx::query_scalar::<_, String>(NOW_TEXT)
        .fetch_one(&rc.write)
        .await
    else {
        return Some(read_failed());
    };
    let mut failed = Vec::new();
    // 1) 멈춤 신호를 한꺼번에 보낸다(기다림이 팀원 수만큼 늘지 않게).
    let mut sent = Vec::new();
    for (sid, agent, work, cause) in &targets {
        match hub.cancel_session(sid, &me.handle) {
            // 누르는 사이에 스스로 끝났다 — 원한 결과와 같다(사람의 문과 같은 판단).
            CancelOutcome::NotFound => {}
            CancelOutcome::Ok => sent.push((sid, agent, work, cause, hub.runner_acks_cancel(sid))),
            other => failed.push(
                json!({ "sessionId": sid, "agentAccountId": agent, "code": outcome_code(&other) }),
            ),
        }
    }
    // 멈춘 턴의 일을 취소로 적는다 — 확인을 기다리기 전이라 그 턴의 임대로 일을 찾을 수 있다. 못 적어도 멈춤은 그대로 간다.
    for (_, agent, _, cause, _) in &sent {
        if let Some(cause) = cause {
            crate::core::wake_origin::cancel_turn(
                &rc.write,
                agent,
                a.channel,
                a.thread,
                cause,
                &me.id,
                crate::core::wake_origin::StopVia::Delegator,
            )
            .await;
        }
    }
    // 2) 확인응답을 할 줄 아는 러너의 것만 기다린다 — 모두 확인되면 일찍 끝낸다.
    let deadline = tokio::time::Instant::now() + CONFIRM_WAIT;
    while sent
        .iter()
        .any(|(sid, _, _, _, acks)| *acks && check(hub, sid).is_none())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(CONFIRM_POLL).await;
    }
    // 3) 판정·정리·감사.
    let mut canceled = Vec::new();
    let mut unconfirmed = false;
    for (sid, agent, work, cause, acks) in sent {
        let (confirmed, confirm) = if acks {
            match check(hub, sid) {
                Some(how) => (true, how),
                None => (
                    false,
                    unconfirmed_code(hub.cancel_check(sid).and_then(|c| c.ack)),
                ),
            }
        } else {
            (false, "runner_cannot_ack")
        };
        canceled.push(json!({ "sessionId": sid, "agentAccountId": agent, "confirmed": confirmed, "confirm": confirm }));
        if confirmed || !acks {
            hub.unwatch_late(sid);
            hub.forget_cancel_ack(sid);
            (rc.settle)(a.thread.to_owned(), agent.clone(), work.clone(), None).await;
        } else {
            settle_later(
                hub.clone(),
                rc.write.clone(),
                sid.clone(),
                cutoff.clone(),
                a.thread.to_owned(),
                agent.clone(),
                work.clone(),
            );
        }
        if !confirmed {
            unconfirmed = true;
        }
        // 감사는 사람의 문과 **같은 액션**이다. `via` 로 문을 가른다(TS 는 MCP 문에서 ip 를 싣지 않는다).
        record_audit(
            &rc.write,
            AuditEntry {
                action: "agent.turn.canceled",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(agent),
                ip: None,
                detail: json!({ "sessionId": sid, "channelId": a.channel, "threadRootId": a.thread, "via": "delegator",
                                "confirmed": confirmed, "confirm": confirm,
                                // 확인을 기다린 뒤라 다음 턴이 이미 떴을 수 있다 — 어느 턴의 멈춤인지 적는다(`stop_record`).
                                "causeMessageId": cause.as_deref().filter(|c| !c.is_empty()) }),
            },
        )
        .await;
    }
    let mut out = json!({ "canceled": canceled, "failed": failed });
    if targets.is_empty() {
        out["note"] =
            Value::from("그 스레드에서 도는 팀원 턴이 없다 — 이미 끝났거나 아직 시작하지 않았다");
    } else if unconfirmed {
        out["note"] = Value::from(
            "confirmed:false 인 턴은 멈춤 신호만 보냈고 끊긴 것을 확인하지 못했다 — 사람에게 「끊었다」고 쓰지 마라. \
             확인응답이 있는 러너의 의무는 그 턴이 끝나거나 10분 뒤에 닫힌다",
        );
    }
    Some(super::respond::text_result(&out.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn parse_requires_uuids_and_checks_optional_session() {
        assert!(
            parse(&json!({ "channelId": U, "threadRootId": U }))
                .is_some_and(|a| a.session.is_none())
        );
        assert!(
            parse(&json!({ "channelId": U, "threadRootId": U, "sessionId": U }))
                .is_some_and(|a| a.session == Some(U))
        );
        assert!(parse(&json!({ "channelId": U, "threadRootId": U, "sessionId": "x" })).is_none());
        assert!(parse(&json!({ "channelId": U, "threadRootId": U, "sessionId": null })).is_none());
        assert!(parse(&json!({ "channelId": "x", "threadRootId": U })).is_none());
        assert!(parse(&json!({ "channelId": U })).is_none());
    }

    #[test]
    fn confirm_needs_ack_true_or_session_gone() {
        assert_eq!(confirmed_by(Some(true), false), Some("ack"));
        assert_eq!(confirmed_by(Some(true), true), Some("ack"));
        assert_eq!(confirmed_by(None, true), Some("ended"));
        assert_eq!(confirmed_by(Some(false), true), Some("ended"));
        // 러너가 모른다고 답해도 주인이 끝을 알리지 않았으면 확인이 아니다.
        assert_eq!(confirmed_by(Some(false), false), None);
        assert_eq!(confirmed_by(None, false), None);
        assert_eq!(unconfirmed_code(Some(false)), "runner_unknown_session");
        assert_eq!(unconfirmed_code(None), "no_ack");
    }

    #[test]
    fn late_wait_fits_inside_ack_slot_ttl() {
        // 칸이 먼저 만료되면 뒤늦은 ack 를 못 읽는다.
        const { assert!(LATE_WAIT.as_secs() < 15 * 60) };
        const { assert!(CONFIRM_WAIT.as_secs() < LATE_WAIT.as_secs()) };
    }

    #[test]
    fn outcome_codes_match_ts() {
        assert_eq!(outcome_code(&CancelOutcome::NoRunner), "no_runner");
        assert_eq!(
            outcome_code(&CancelOutcome::RunnerOutdated),
            "runner_outdated"
        );
    }
}
