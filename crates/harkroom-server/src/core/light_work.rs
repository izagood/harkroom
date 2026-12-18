//! 얇은 작업 행 — 작업 행 없이 뜨던 턴(예약으로 깬 턴 · 알리기 부름으로 깬 턴)에 뿌리 작업 한 줄을 세운다.
//!
//! 「줄이 없으면 임대를 안 낸다」(C3, [`super::claim_basis`])를 켜려면 정당한 턴마다 잡을 작업 행이 있어야 한다. 하루치 그림자
//! 기록에서 열린 작업 행 없이 뜬 턴은 두 길에 몰려 있었다: 예약 깨움(한도 대기 예약 · 뿌리가 닫힌 뒤 울린 보통 예약 · 목적 다시
//! 알림)과 알리기 부름(`agent.call` 의 `expect: "none"` — 라우팅이 일부러 건너뛴다, [`super::work_route`]).
//!
//! - 스위치 `HARKROOM_LIGHT_WORK`(`off`(기본) | `on`, 등록부 [`super::switches::LIGHT_WORK`]). 주체는 깨어나는 에이전트다.
//! - **세우는 자리 둘.** ① 예약이 울릴 때([`wake_fired`], `loops::wake` 의 울림 트랜잭션 안 — 세이브포인트라 실패해도 울림은
//!   그대로 간다) ② 알리기 부름 글이 커밋된 뒤([`call_posted`], 라우팅과 같은 줄·같은 잠금).
//! - **같은 글로는 한 번만.** 그 글의 라우팅 사건이 그 스레드의 그 에이전트 작업에 이미 있으면(닫힌 행이어도) 세우지 않는다.
//! - **이미 열린 작업이 있으면 아무것도 하지 않는다.** 그 스레드에서 그 에이전트가 맡은 안 닫힌 작업이 하나도 없을 때만 세운다 —
//!   있던 작업의 상태·사건·`updated_at` 은 건드리지 않는다.
//! - 세운 행은 보통의 뿌리 작업이다(잡기·읽기·정리가 그대로 본다). 표지는 사건 한 줄([`EVENT_LIGHT`])이고, 원인 글의 라우팅 사건
//!   (`message.routed`, `light: true`)도 같이 남겨 턴 끝 판정이 그 턴의 작업을 정밀한 길로 찾는다.
//! - **닫기**([`closes`]·[`STILL_LIGHT_SQL`]): 얇은 행은 목적을 받은 일이 아니다. 그 턴이 기다릴 것(카드·예약·넘긴 일) 없이 끝나면
//!   턴 끝 판정이 닫는다(`by: light`) — 글을 안 냈어도, 목적 루프가 켜져 있어도. 그러지 않으면 목적 루프가 끝 선언 없는 알림 턴을
//!   「목적을 다시 알림」으로 다시 부른다(알리기 부름을 라우팅에서 뺀 까닭과 같다). `waiting` 을 선언한 턴은 닫지 않는다.
//!   다른 글이 그 행으로 라우팅되면(사람이 그 스레드에 일을 시켰다) 더는 얇지 않다 — 보통의 닫기 규칙으로 돌아간다.
//! - 측정 [`KIND_LIGHT_WORK`]: 세운 한 건마다 한 줄(`detail.via` = `wake`·`call`). 본문은 싣지 않는다.
//! - 권한을 넓히지 않는다: 얇은 행에는 위임장·원인 사람 칸이 비어 있고, 작업 행은 권한의 근거가 아니다.
use super::mcp::objective::Objective;
use super::turn_end_judge::Close;
use super::work::{self, NewWork};
use super::work_shadow::Verdict;
use serde_json::json;
use sqlx::PgConnection;

/// 얇은 행의 표지 사건 — payload 에 `via`.
pub const EVENT_LIGHT: &str = "work.light";
/// 측정 종류 — `ref_id` 는 세운 작업 id, `value` 는 1, `detail.via`(`wake`·`call`).
pub const KIND_LIGHT_WORK: &str = "work.light";
/// 예약 깨움으로 세웠다.
pub const VIA_WAKE: &str = "wake";
/// 알리기 부름으로 세웠다.
pub const VIA_CALL: &str = "call";

/// 얇은 행을 닫는 판정.
pub const CLOSE: Close = Close {
    by: "light",
    state: "done",
};

/// 원인 글의 자리 — 채널, 스레드 뿌리(뿌리 글은 자기 자신), 작성자. 본문은 읽지 않는다.
pub const HEAD_SQL: &str = "select m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, m.author_id::text \
       from message m where m.id = $1::uuid";

/// 그 스레드에서 그 에이전트가 맡은 안 닫힌 작업이 있는가 — `$1` 스레드, `$2` 에이전트.
pub const OPEN_SQL: &str = "select exists (select 1 from work w \
          where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null)";

/// 그 작업이 아직 얇은가 — `$1` 작업. 표지 사건이 있고, 얇은 행을 세운 글 말고 다른 글이 라우팅된 적이 없다.
pub const STILL_LIGHT_SQL: &str = "select exists (select 1 from work_event e where e.work_id = $1::uuid and e.kind = 'work.light') \
          and not exists (select 1 from work_event r where r.work_id = $1::uuid and r.kind = 'message.routed' \
                            and coalesce(r.payload->>'light', '') <> 'true')";

/// 스위치 글자 → 켬인가(순수).
pub fn parse_switch(raw: &str) -> bool {
    raw == "on"
}

/// 그 에이전트에게 켜져 있는가와, 그 값이 시험 범위 줄에서 왔는가.
pub fn on_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::LIGHT_WORK, Some(agent));
    (parse_switch(r.value), r.trial)
}

/// 얇은 행을 이 턴 끝에서 닫는가(순수) — 매듭도 기다림도 없이 끝났고(`Silent`) `waiting` 선언이 없을 때.
/// 보고·실패·취소는 보통의 닫기 규칙이 이미 닫고, 기다리는 판정은 열어 둔다.
pub fn closes(v: Verdict, declared: Option<Objective>) -> bool {
    v == Verdict::Silent && declared != Some(Objective::Waiting)
}

/// 원인 글의 라우팅 사건 payload — 보통 라우팅과 같은 꼴에 `light` 표지를 더한다.
pub fn routed_payload(message_id: &str) -> serde_json::Value {
    json!({ "messageId": message_id, "decision": "new", "light": true })
}

/// 측정 한 줄(순수).
pub fn event(
    agent: &str,
    channel: &str,
    thread: &str,
    work_id: &str,
    via: &'static str,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({ "via": via });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_LIGHT_WORK,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: Some(work_id.to_owned()),
        value: Some(1),
        detail: Some(detail),
    }
}

/// 세운 한 건 — 측정에 쓸 자리.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub work_id: String,
    pub channel_id: String,
    pub thread_root_id: String,
}

/// 부르는 쪽의 연결(트랜잭션) 안에서: (스레드, 에이전트) 잠금 → 열린 작업이 없으면 뿌리 작업 + 표지 사건 + 라우팅 사건.
/// 열린 작업이 있거나 글이 없으면 `None`. 커밋은 부르는 쪽 몫이다 — 스위치는 여기서 보지 않는다.
pub async fn ensure_on(
    conn: &mut PgConnection,
    message_id: &str,
    agent: &str,
    via: &'static str,
) -> sqlx::Result<Option<Made>> {
    let head: Option<(String, String, String)> = sqlx::query_as(HEAD_SQL)
        .bind(message_id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((channel, thread, author)) = head else {
        return Ok(None);
    };
    sqlx::query(super::work_route::LOCK_SQL)
        .bind(&thread)
        .bind(agent)
        .execute(&mut *conn)
        .await?;
    let open: bool = sqlx::query_scalar(OPEN_SQL)
        .bind(&thread)
        .bind(agent)
        .fetch_one(&mut *conn)
        .await?;
    if open {
        return Ok(None);
    }
    // 같은 글로 두 번 불려도(라우팅 되풀이) 한 줄만 선다 — 그 글의 라우팅 사건이 이미 있으면(닫힌 행이어도) 세우지 않는다.
    let seen: bool = sqlx::query_scalar(super::work_route::ROUTED_SQL)
        .bind(&thread)
        .bind(agent)
        .bind(super::work_route::EVENT_ROUTED)
        .bind(message_id)
        .fetch_one(&mut *conn)
        .await?;
    if seen {
        return Ok(None);
    }
    let root = NewWork {
        channel_id: &channel,
        thread_root_id: &thread,
        source_message_id: Some(message_id),
        assignee_account_id: Some(agent),
        requester_account_id: Some(&author),
        ..Default::default()
    };
    let Some(work_id) = work::create_on(&mut *conn, &root, Some(&author)).await? else {
        return Ok(None);
    };
    work::append_event_on(
        &mut *conn,
        &work_id,
        EVENT_LIGHT,
        Some(&author),
        &json!({ "via": via }),
    )
    .await?;
    work::append_event_on(
        &mut *conn,
        &work_id,
        super::work_route::EVENT_ROUTED,
        Some(&author),
        &routed_payload(message_id),
    )
    .await?;
    Ok(Some(Made {
        work_id,
        channel_id: channel,
        thread_root_id: thread,
    }))
}

fn record(agent: &str, made: &Made, via: &'static str, trial: bool) {
    super::measure::record(event(
        agent,
        &made.channel_id,
        &made.thread_root_id,
        &made.work_id,
        via,
        trial,
    ));
}

/// 예약이 울리는 트랜잭션 안에서 부른다 — 스위치가 꺼져 있거나 라우팅이 안 켜졌으면(작업 표 권한이 없다) 아무것도 안 한다.
/// 세이브포인트 안에서 돈다: 실패하면 되돌리고 로그 한 줄만 남긴다 — 울림은 그대로 간다.
pub async fn wake_fired(tx: &mut PgConnection, message_id: &str, agent: &str) {
    let (on, trial) = on_for(agent);
    if !on || !super::work_route::enabled() {
        return;
    }
    let Ok(mut sp) = sqlx::Acquire::begin(&mut *tx).await else {
        return;
    };
    match ensure_on(&mut *sp, message_id, agent, VIA_WAKE).await {
        Ok(made) => {
            let kept = sp.commit().await.is_ok();
            if let (true, Some(m)) = (kept, made) {
                record(agent, &m, VIA_WAKE, trial);
            }
        }
        Err(e) => {
            let _ = sp.rollback().await;
            eprintln!(
                "light work: wake skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
        }
    }
}

/// 알리기 부름 글이 커밋된 뒤, 라우팅 줄에서 부른다 — 받은 에이전트 가운데 스위치가 켜진 이마다 한 번.
/// 세운 작업 id 를 돌려준다(없으면 빈 목록). 자기 트랜잭션을 쓴다.
pub async fn call_posted(
    pool: &sqlx::PgPool,
    message_id: &str,
    agents: &[String],
) -> sqlx::Result<Vec<String>> {
    let mut out = Vec::new();
    for agent in agents {
        let (on, trial) = on_for(agent);
        if !on {
            continue;
        }
        let mut tx = pool.begin().await?;
        let made = ensure_on(&mut *tx, message_id, agent, VIA_CALL).await?;
        tx.commit().await?;
        if let Some(m) = made {
            record(agent, &m, VIA_CALL, trial);
            out.push(m.work_id);
        }
    }
    Ok(out)
}

/// 그 작업이 아직 얇은가 — 턴 끝 판정이 닫기 전에 본다.
pub async fn still_light(pool: &sqlx::PgPool, work_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(STILL_LIGHT_SQL)
        .bind(work_id)
        .fetch_one(pool)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_off_unless_on() {
        assert!(!parse_switch("off"));
        assert!(parse_switch("on"));
        let sw = &crate::core::switches::LIGHT_WORK;
        assert_eq!(sw.default, "off");
        assert_eq!(sw.values, &["off", "on"]);
    }

    #[test]
    fn closes_only_a_turn_that_ended_with_nothing_to_wait_for() {
        assert!(closes(Verdict::Silent, None));
        assert!(closes(Verdict::Silent, Some(Objective::Done)));
        assert!(!closes(Verdict::Silent, Some(Objective::Waiting)));
        for v in [
            Verdict::Settled,
            Verdict::WaitingOnHuman,
            Verdict::WaitingOnWake,
            Verdict::WaitingOnChild,
        ] {
            assert!(!closes(v, None), "{}", v.as_str());
        }
        assert_eq!((CLOSE.by, CLOSE.state), ("light", "done"));
    }

    #[test]
    fn payloads_carry_ids_and_marks_only() {
        assert_eq!(
            routed_payload("m1"),
            json!({ "messageId": "m1", "decision": "new", "light": true })
        );
        let e = event("a", "c", "t", "w", VIA_WAKE, false);
        assert_eq!(e.kind, "work.light");
        assert_eq!(e.detail, Some(json!({ "via": "wake" })));
        assert_eq!(e.ref_id.as_deref(), Some("w"));
        let t = event("a", "c", "t", "w", VIA_CALL, true);
        assert_eq!(
            t.detail,
            Some(json!({ "via": "call", crate::core::switch_trial::TRIAL_MARK: true }))
        );
    }

    #[test]
    fn sql_reads_no_body_and_writes_nothing() {
        for sql in [HEAD_SQL, OPEN_SQL, STILL_LIGHT_SQL] {
            let low = sql.to_ascii_lowercase();
            assert!(low.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete ", " body"] {
                assert!(!low.contains(w), "{sql}");
            }
        }
        assert!(OPEN_SQL.contains("closed_at is null"));
        // 다른 글이 라우팅되면 더는 얇지 않다.
        assert!(STILL_LIGHT_SQL.contains("'message.routed'"));
        assert!(STILL_LIGHT_SQL.contains("payload->>'light'"));
    }
}
