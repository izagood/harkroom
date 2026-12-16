//! V5 — 보고 「받음」 닫힘. 담당의 결과 글(`message.report`)로 `reported` 가 된 의무를, 그 보고를 받은 **위임자의 턴이 끝날 때**
//! 「받음」으로 닫는다.
//!
//! 지금까지: 보고된 의무는 위임자가 `delegation.close` 를 부르거나 같은 담당에게 새 위임을 낼 때까지 `reported`(보고됨·안 닫힘)로
//! 남는다. 위임자가 보고를 읽고 턴을 끝냈어도 그 의무는 열린 목록에 계속 실린다.
//!
//! - 자리: 턴 끝 판정 뒤([`super::turn_end_judge`] 의 `follow`) — 임대 끝내기가 성공한 보통의 턴 끝만이다. 늦은 판정(만료·놓친
//!   판정)이 주운 턴은 보지 않는다.
//! - 닫는 의무([`CANDIDATES_SQL`]): 그 턴의 에이전트가 위임자이고, 그 턴의 스레드에서 냈고, 결말이 `reported` 이고, 보고가
//!   **그 턴의 임대가 서기 전에** 섰다(보고는 `closed_at` 에 적힌다). 턴 도중에 온 보고는 그 턴이 읽었다는 근거가 없어 다음 턴 몫이다.
//! - 닫지 않는 것: 취소된 턴 · 실패(`message.fail`)로 끝난 턴(실패 글 없이 한도 대기 줄만 선 턴도 같다 — 그 턴은 보고를 읽고
//!   매듭지은 턴이 아니다) · 그 턴이 선 뒤 같은 담당에게 새 위임을 낸 의무(그 일은 이어지는
//!   중이다 — 앞 의무의 처분은 위임 쪽 규칙에 둔다).
//! - 닫힌 까닭은 `delegator_close` 다(`closed_reason` 의 받는 값이 넷뿐이라 새 값을 두지 않았다). 위임자가 스스로 닫은 것과는
//!   측정 [`KIND_REPORT_ACK`] 로 가른다. 닫은 뒤 늦은 결과 글의 창([`super::late_report`])은 위임자가 닫았을 때와 같이 흐른다.
//! - 스위치 [`super::switches::REPORT_ACK`](`HARKROOM_REPORT_ACK`, `off`(기본) | `on`). 꺼져 있어도 「닫혔을 건수」를 측정 한 줄로
//!   남긴다(`detail.mode = "off"`). 켬은 쓰기 풀이 있을 때만이다([`enable`] — `delegation.close` 와 같은 권한).
//! - 아무도 깨우지 않는다. 던지지 않는다 — 못 닫으면 되돌리고 로그에 오류 종류만 남긴다(의무는 `reported` 로 남는다).
use super::turn_end_judge::Judged;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 턴 하나가 「받음」으로 닫은(꺼져 있으면 닫았을) 의무 — `value` 는 건수, `ref_id` 는 임대 id, `detail.mode` 는 `off`·`on`,
/// `detail.closed` 는 실제로 닫은 수(꺼져 있으면 0).
pub const KIND_REPORT_ACK: &str = "delegation.report_ack";

/// 「받음」으로 닫을 의무(위임 id, 담당 id). `$1` 위임자, `$2` 스레드, `$3` 그 턴의 임대가 선 시각(timestamptz 글자).
pub const CANDIDATES_SQL: &str = "select i.delegation_id::text, i.delegate_account_id::text \
       from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
      where d.lead_account_id = $1::uuid and d.thread_root_id = $2::uuid \
        and i.outcome = 'reported' and i.closed_at <= $3::timestamptz \
        and not exists (select 1 from team_delegation d2 join team_delegation_item i2 on i2.delegation_id = d2.id \
                         where d2.lead_account_id = d.lead_account_id and d2.thread_root_id = d.thread_root_id \
                           and i2.delegate_account_id = i.delegate_account_id and d2.id <> d.id \
                           and d2.created_at >= $3::timestamptz) \
      order by 1, 2";

/// 그 임대가 선 시각(글자). 그 에이전트의 임대가 아니면 없다.
pub const LEASE_START_SQL: &str =
    "select created_at::text from secret_turn_lease where id = $1::uuid and agent_id = $2::uuid";

/// 닫기 — [`super::mcp::writes::CLOSE_ITEMS_SQL`] 과 같은 칸을 쓰되 **보고된 것만**, 고른 (위임, 담당) 짝만. `$1` 위임자,
/// `$2`·`$3` 짝의 두 배열(같은 자리끼리 한 짝). 읽는 칸은 `delegation.close` 가 읽는 칸 안이다.
pub const ACK_ITEMS_SQL: &str = "update team_delegation_item i \
            set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now(), \
                update_pending_message_id = null, update_pending_at = null \
           from team_delegation d \
          where d.id = i.delegation_id and d.lead_account_id = $1::uuid \
            and (i.delegation_id, i.delegate_account_id) in (select * from unnest($2::uuid[], $3::uuid[])) \
            and i.outcome = 'reported' \
          returning i.delegation_id::text, i.delegate_account_id::text";

static WRITE: OnceLock<PgPool> = OnceLock::new();

/// 닫는 쓰기 풀을 받는다(프로세스에 한 번) — `mcp::writes::DELEGATION_CLOSE_PRIVILEGES` 가 다 있는 풀이어야 한다.
pub fn enable(write: PgPool) {
    let _ = WRITE.set(write);
}

/// 스위치 글자 → 켬인가(순수). `on` 만 켬이다.
pub fn parse_switch(v: &str) -> bool {
    v == "on"
}

/// 지금 켜져 있는가.
pub fn on() -> bool {
    parse_switch(super::switches::read(&super::switches::REPORT_ACK))
}

/// 이 턴 끝이 「받음」을 칠 자리인가(순수) — 보통의 턴 끝이고, 취소되지 않았고, 실패로 끝나지 않았다(`posted_fail` 은 실패 글과
/// 이 턴이 세운 한도 대기 줄을 함께 센다 — [`super::turn_end_judge::FACTS_SQL`]).
pub fn eligible(j: &Judged, late: Option<&'static str>) -> bool {
    late.is_none() && !j.facts.turn_canceled && !j.facts.posted_fail
}

/// 「받음」으로 닫을 의무를 읽는다.
pub async fn candidates(
    read: &PgPool,
    lead: &str,
    thread: &str,
    since: &str,
) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(CANDIDATES_SQL)
        .bind(lead)
        .bind(thread)
        .bind(since)
        .fetch_all(read)
        .await
}

/// 고른 짝을 한 트랜잭션으로 닫는다. 그 사이 상태가 바뀐 짝은 건너뛴다(`outcome = 'reported'` 일 때만). 닫은 짝을 돌려준다.
/// 뒷일은 위임자 닫기(`delegation.close`)와 같다: 결말 측정 · 하위 작업 접기 · 묶음 알림 처리 · 위임 글의 열린 목록 맞춤 · 보류한
/// 형제 모으기.
pub async fn close(
    write: &PgPool,
    lead: &str,
    pairs: &[(String, String)],
) -> sqlx::Result<Vec<(String, String)>> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let (ds, ms): (Vec<String>, Vec<String>) = pairs.iter().cloned().unzip();
    let mut tx = write.begin().await?;
    let closed: Vec<(String, String)> = sqlx::query_as(ACK_ITEMS_SQL)
        .bind(lead)
        .bind(&ds)
        .bind(&ms)
        .fetch_all(&mut *tx)
        .await?;
    if !closed.is_empty() {
        let mut ids: Vec<String> = closed.iter().map(|(d, _)| d.clone()).collect();
        ids.sort();
        ids.dedup();
        sqlx::query(super::mcp::writes::NOTIFY_DELEGATIONS_SQL)
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        super::turn_settle::sync_open_announce(&mut tx, &ids).await?;
        super::split_collect::after_quiet_close(&mut tx, &ids).await?;
    }
    tx.commit().await?;
    // 커밋 뒤 — 기록만.
    for (d, m) in &closed {
        let one = std::slice::from_ref(d);
        super::measure::delegation_outcomes(one, "closed", Some("delegator_close"));
        super::work_shadow::delegation_closed(one, Some(m), "closed", Some("delegator_close"));
    }
    Ok(closed)
}

/// 한 턴의 「받음」 — 후보를 읽고, `on` 이면 닫는다. (후보 수, 닫은 수).
pub async fn ack_with(
    read: &PgPool,
    write: Option<&PgPool>,
    lead: &str,
    thread: &str,
    since: &str,
    on: bool,
) -> sqlx::Result<(usize, usize)> {
    let found = candidates(read, lead, thread, since).await?;
    let closed = match (on, write) {
        (true, Some(w)) => close(w, lead, &found).await?.len(),
        _ => 0,
    };
    Ok((found.len(), closed))
}

/// 턴 끝 판정 뒤에 부른다(`turn_end_judge` 의 `follow`). `read` 는 판정이 읽는 풀이다.
pub async fn after_judged(
    read: &PgPool,
    agent: &str,
    lease: &str,
    j: &Judged,
    late: Option<&'static str>,
) {
    if !eligible(j, late) {
        return;
    }
    let on = on();
    let r: sqlx::Result<(usize, usize)> = async {
        let since: Option<String> = sqlx::query_scalar(LEASE_START_SQL)
            .bind(lease)
            .bind(agent)
            .fetch_optional(read)
            .await?;
        let Some(since) = since else {
            return Ok((0, 0));
        };
        ack_with(read, WRITE.get(), agent, &j.thread_root_id, &since, on).await
    }
    .await;
    let (found, closed): (usize, usize) = match r {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "report ack: skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            return;
        }
    };
    if found == 0 {
        return;
    }
    super::measure::record(super::measure::Event {
        kind: KIND_REPORT_ACK,
        account_id: Some(agent.to_owned()),
        channel_id: Some(j.channel_id.clone()),
        thread_root_id: Some(j.thread_root_id.clone()),
        ref_id: Some(lease.to_owned()),
        value: Some(i64::try_from(found).unwrap_or(i64::MAX)),
        detail: Some(json!({
            "mode": if on { "on" } else { "off" },
            "closed": closed,
            "writable": WRITE.get().is_some(),
        })),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_turns_it_on() {
        assert!(parse_switch("on"));
        assert!(!parse_switch("off"));
        assert!(!parse_switch(""));
        assert!(!parse_switch("shadow"));
    }

    #[test]
    fn the_switch_is_registered_and_off_by_default() {
        let sw = super::super::switches::REPORT_ACK;
        assert_eq!(sw.key, "HARKROOM_REPORT_ACK");
        assert_eq!(sw.default, "off");
        assert!(!parse_switch(sw.default));
        assert!(super::super::switches::find(sw.key).is_some());
    }

    /// 열린 의무(`outcome is null`)는 어느 문장도 건드리지 않는다 — 보고된 것만이다.
    #[test]
    fn only_reported_items_are_read_and_closed() {
        for sql in [CANDIDATES_SQL, ACK_ITEMS_SQL] {
            assert!(sql.contains("i.outcome = 'reported'"), "{sql}");
            assert!(!sql.contains("outcome is null"), "{sql}");
        }
        // 턴이 서기 전에 선 보고만, 그 턴이 같은 담당에게 새로 낸 위임이 있으면 뺀다.
        assert!(CANDIDATES_SQL.contains("i.closed_at <= $3::timestamptz"));
        assert!(CANDIDATES_SQL.contains("d2.created_at >= $3::timestamptz"));
        // 남의 위임은 닫지 않는다.
        assert!(ACK_ITEMS_SQL.contains("d.lead_account_id = $1::uuid"));
        assert!(ACK_ITEMS_SQL.contains("closed_reason = 'delegator_close'"));
    }

    /// 닫기가 읽고 쓰는 칸은 `delegation.close` 의 권한 안이다 — 새 GRANT 가 필요 없다.
    #[test]
    fn closing_stays_inside_the_delegation_close_privileges() {
        let granted = super::super::mcp::writes::DELEGATION_CLOSE_PRIVILEGES;
        let has = |col: &str, p: &str| granted.iter().any(|(c, g)| *c == col && *g == p);
        for col in [
            "outcome",
            "closed_reason",
            "closed_at",
            "update_pending_message_id",
            "update_pending_at",
        ] {
            assert!(
                has(&format!("team_delegation_item.{col}"), "UPDATE"),
                "{col}"
            );
        }
        for col in [
            "team_delegation_item.delegation_id",
            "team_delegation_item.delegate_account_id",
            "team_delegation_item.outcome",
            "team_delegation.id",
            "team_delegation.lead_account_id",
        ] {
            assert!(has(col, "SELECT"), "{col}");
        }
    }
}
