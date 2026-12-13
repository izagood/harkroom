//! 목적 루프의 옛 헛돎 멈춤(LP3) 카드 — 진전 없는 회차 수로 멈추던 트리거는 걷었다(숫자 상한으로 폭주를 막지 않는다).
//! 이미 선 멈춤 카드의 답·위임자 알림 길은 그대로 남는다.
//!
//! - 멈춤 판정은 루프([`super::objective_loop`])가 한다 — 여기는 카드의 꼴과, 그 카드에 답이 왔을 때 작업 행에 닿는 두 문장이다.
//! - 카드는 담당 에이전트 이름으로 서는 사람 앞 선택 카드다(`meta.loopStall.workId` 표지). 열려 있는 동안에는 턴 끝 판정의
//!   「열린 카드」가 기다릴 근거가 되어 루프가 쉰다. 표지는 서버만 싣는다 — 도구·REST 로 올린 글에는 실리지 않는다.
//! - 회차 상한(FX2c): 사람의 새 글 없이 회차 상한까지 다시 불렀을 때도 같은 카드를 세운다 — 본문([`cap_card_body`])과 표지의
//!   `cap: true` 만 다르고 답은 같은 길이다([계속] 이면 회차를 0 으로 돌려 다시 센다).
//! - 답: [`OPTION_CLOSE`] → 뿌리 작업을 `canceled` 로 닫고 담당을 **깨우지 않는다**(깨우면 그 턴이 새 뿌리 작업을 세운다).
//!   그 밖(계속·글로 쓴 답) → 회차 칸을 처음으로 돌리고 보통 카드처럼 담당을 깨운다.
//! - 위임자 알림(FX1b, [`notify_lead`]): 위임받은 작업은 카드 없이 멈춘다 — 대신 그 위임의 위임자에게 알림 한 줄을 넣는다
//!   (inbox `delegation_update`, 위임 글을 가리킨다 — 위임 다시 부르기의 멈춤 알림과 같은 줄. 옛 침묵 기한의 멈춤 알림은 D3 에서 걷었다). 헛돎 멈춤과 회차 상한 멈춤
//!   둘 다 같다. **작업 하나에 한 번만** 알린다([`EVENT_LEAD_NOTIFIED`] 사건으로 가린다) — 위임자가 깨어나 담당을 다시 불러도 같은
//!   작업이 또 멈출 때 다시 알리지 않는다(에이전트 둘이 서로 깨우며 도는 것을 막는다). 위임은 닫지 않는다.
//! - 턴이 서지 않은 위임([`notify_lead_no_turn`]): 담당의 턴이 한 번도 서지 않으면 턴 끝 판정을 지나지 않아 위 길에 닿지 않는다.
//!   못 잡힌 위임 감시([`super::delegation_recall`])가 그런 위임을 찾으면 같은 알림 한 줄을 넣는다 — 같은 사건으로 가리므로
//!   작업 하나에 알림은 여전히 한 번이다.
//! - 두 문장 모두 카드 글에서 작성자·스레드를 읽어 **그 작성자가 담당인, 그 스레드의 작업**에만 닿는다 — 표지의 작업 id 만으로는
//!   남의 작업을 건드리지 못한다.
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

/// 카드 글 meta 의 표지 칸.
pub const META_KEY: &str = "loopStall";
/// 선택지 — 계속.
pub const OPTION_CONTINUE: &str = "continue";
/// 선택지 — 목적 닫기.
pub const OPTION_CLOSE: &str = "close";
/// 멈출 때 남기는 작업 사건.
pub const EVENT_STALLED: &str = "loop.stalled";
/// 사람이 계속을 골랐을 때 남기는 작업 사건.
pub const EVENT_RESUMED: &str = "loop.resumed";

/// 위임받은 작업이 멈춰 위임자에게 알렸을 때 남기는 작업 사건(FX1b) — 작업 하나에 한 줄뿐이다.
pub const EVENT_LEAD_NOTIFIED: &str = "loop.lead_notified";

/// 위임자 알림(FX1b)이 쓰는 권한 — [`notify_lead`] 의 문장이 닿는 것 전부다(멈춤 권한에 기대지 않는다). 작업 행 잠금
/// (`for update of w`)은 `work` 의 UPDATE 를 한 칸 이상 요구하고, 알린 사건은 `work_event` 에 넣는다.
/// 없으면 `main.rs` 가 알림을 켜지 않는다 — 알림만 빠지고 멈춤은 그대로다.
pub const LEAD_NOTICE_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work.state", "UPDATE"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("inbox", "SELECT"),
    ("inbox", "INSERT"),
    ("event_outbox", "INSERT"),
];
pub const LEAD_NOTICE_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// 멈춘 작업의 위임자 — `$1` 작업, `$2` 담당. 그 담당이 맡은 열린 작업이고, 그 작업을 낳은 위임에서 그 담당의 의무가 아직 열려 있고,
/// 자기 조각(담당 = 위임자)이 아니고, 아직 알린 적이 없을 때만 한 줄(그 작업 행을 잠근다). 돌려주는 칸: 위임자, 위임 글.
pub const LEAD_SQL: &str = "select d.lead_account_id::text, d.message_id::text \
       from work w join team_delegation d on d.id = w.delegation_id \
       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = w.assignee_account_id \
      where w.id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null \
        and i.outcome is null and i.delegate_account_id <> d.lead_account_id \
        and not exists (select 1 from work_event e where e.work_id = w.id and e.kind = 'loop.lead_notified') \
        for update of w";

/// 멈춤에 더 드는 권한 — 루프 켬 권한 위에. 카드 푸시(`permission_card::LINK_PUSH_PRIVILEGES`)는 켤 때 함께 본다.
/// 없으면 멈춤만 꺼지고 루프는 회차 상한까지 그대로 돈다.
pub const STALL_PRIVILEGES: &[(&str, &str)] = &[
    ("work.state", "UPDATE"),
    ("work.closed_at", "UPDATE"),
    ("work.updated_at", "UPDATE"),
    ("work_event", "INSERT"),
];

/// 카드 본문 — `goal` 은 목적 글 링크와 제목(멘션·줄바꿈이 빠진 것). 멘션은 풀리지 않는다(`no_mentions`).
pub fn card_body(goal: &str, idle: i32) -> String {
    format!(
        "⏸ 진전 없는 회차가 {idle}번 이어져 서버가 다시 부르기를 멈췄다 — 목적: {goal} · \
         [계속]을 고르면 다시 부르고, [목적 닫기]를 고르면 이 목적을 닫는다"
    )
}

/// 회차 상한 카드 본문(FX2c, 옛 길) — 회차 상한은 걷었다. 옛 표지(`cap: true`)의 카드 꼴만 남는다.
pub fn cap_card_body(goal: &str) -> String {
    format!(
        "⏸ 사람의 새 글 없이 여러 번 다시 불러 서버가 다시 부르기를 멈췄다 — 목적: {goal} · \
         [계속]을 고르면 회차를 처음부터 다시 세어 부르고, [목적 닫기]를 고르면 이 목적을 닫는다"
    )
}

/// 회차 상한 카드 meta — [`card_meta`] 에 `cap: true` 를 더한 것. 답은 같은 길로 간다([`on_answer`]).
pub fn cap_card_meta(work_id: &str, round: i32, idle: i32) -> Map<String, Value> {
    let mut meta = card_meta(work_id, round, idle);
    if let Some(mark) = meta.get_mut(META_KEY).and_then(Value::as_object_mut) {
        mark.insert("cap".into(), Value::Bool(true));
    }
    meta
}

/// 카드 meta — 보통의 사람 앞 선택 카드에 표지를 더한 것.
pub fn card_meta(work_id: &str, round: i32, idle: i32) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("ask"));
    meta.insert(
        "ask".into(),
        json!({
            "options": [
                { "id": OPTION_CONTINUE, "label": "계속" },
                { "id": OPTION_CLOSE, "label": "목적 닫기" },
            ],
            "to": { "kind": "human" },
            "prompt": "진전 없이 다시 부르기를 멈췄다. 어떻게 할까?",
        }),
    );
    meta.insert(
        META_KEY.into(),
        json!({ "workId": work_id, "round": round, "idle": idle }),
    );
    meta
}

/// 목적 닫기 — `$1` 카드 글, `$2` 표지의 작업 id, `$3` 답한 사람. 카드 작성자가 담당인 그 스레드의 열린 **뿌리** 작업만 닿는다.
/// 닫으면 상태 사건 한 줄(`by: stall_card`)을 남기고 닫은 작업 id 한 줄을 돌려준다(이미 닫혔으면 0줄 — 연쇄 셈은 그때 돌지 않는다).
pub const CLOSE_SQL: &str = "with m as ( \
       select author_id, coalesce(thread_root_id, id) as root from message where id = $1::uuid \
     ), o as ( \
       select w.id, w.state from work w join m on w.assignee_account_id = m.author_id and w.thread_root_id = m.root \
        where w.id::text = $2 and w.parent_id is null and w.delegation_id is null and w.closed_at is null \
          for update of w \
     ), u as ( \
       update work w set state = 'canceled', updated_at = now(), closed_at = now() from o where w.id = o.id \
       returning w.id, o.state as from_state \
     ) \
     insert into work_event (work_id, kind, actor_account_id, payload) \
     select id, 'state', $3::uuid, \
            jsonb_build_object('from', from_state, 'to', 'canceled', 'by', 'stall_card', 'cardId', $1::text) from u \
     returning work_id::text";

/// 계속 — `$1` 카드 글, `$2` 표지의 작업 id, `$3` 답한 사람, `$4` 답의 갈래(`continue`·`text`). 카드 작성자가 담당인 그 스레드의
/// 열린 작업의 회차 칸만 처음으로 돌린다(상태·닫힘은 건드리지 않는다).
pub const RESUME_SQL: &str = "with m as ( \
       select author_id, coalesce(thread_root_id, id) as root from message where id = $1::uuid \
     ), u as ( \
       update work w set loop_round = 0, loop_idle = 0, loop_mark = null from m \
        where w.id::text = $2 and w.assignee_account_id = m.author_id and w.thread_root_id = m.root \
          and w.closed_at is null \
       returning w.id \
     ) \
     insert into work_event (work_id, kind, actor_account_id, payload) \
     select id, $5, $3::uuid, jsonb_build_object('cardId', $1::text, 'by', $4::text) from u \
     returning 1";

/// 위임받은 작업이 멈췄을 때 위임자에게 알린다(FX1b). 알림 줄을 넣었으면 `true`.
/// 위임자를 못 찾았거나(위임이 낳은 작업이 아니다·의무가 이미 닫혔다·자기 조각이다) 이 작업으로 이미 알렸으면 아무것도 하지 않는다.
/// 위임자에게 같은 위임 글의 안 읽은 알림이 이미 있으면 줄은 넣지 않고 사건만 남긴다(`sent: false`). 한 트랜잭션이다 —
/// 사건·알림 줄·깨움 행·신호(outbox)가 같이 서거나 같이 안 선다.
pub async fn notify_lead(
    pool: &sqlx::PgPool,
    work_id: &str,
    agent_id: &str,
    lease_id: &str,
    cap: bool,
) -> sqlx::Result<bool> {
    notify(
        pool,
        work_id,
        agent_id,
        json!({ "cap": cap, "leaseId": lease_id }),
    )
    .await
}

/// 넘겨받은 일을 글 없이 끝낸 **첫** 턴에 위임자에게 알릴 것인가(순수, 2026-12-10). 위임 작업(뿌리가 아님)이고 이 턴이 아무
/// 글도 남기지 않았을 때다. 헛돎 멈춤까지 기다리면 회차 간격(2·10·30분…)만큼 위임자가 모른다.
/// 작업 하나에 한 번은 [`notify_lead`] 와 같은 사건([`EVENT_LEAD_NOTIFIED`])으로 가린다.
pub fn silent_notice_due(root: bool, posted_any: bool) -> bool {
    !root && !posted_any
}

/// [`silent_notice_due`] 가 참일 때 — [`notify_lead`] 와 같은 줄·같은 사건, 사건에 `silent: true`.
pub async fn notify_lead_silent(
    pool: &sqlx::PgPool,
    work_id: &str,
    agent_id: &str,
    lease_id: &str,
) -> sqlx::Result<bool> {
    notify(
        pool,
        work_id,
        agent_id,
        json!({ "silent": true, "leaseId": lease_id }),
    )
    .await
}

/// 그 위임에서 그 담당이 맡은 열린 하위 작업 — `$1` 위임, `$2` 담당. (위임, 담당) 유일 색인이라 많아야 한 줄이다.
pub const NO_TURN_WORK_SQL: &str = "select w.id::text from work w \
      where w.delegation_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null limit 1";

/// 담당의 턴이 한 번도 서지 않은 위임을 위임자에게 알린다 — [`notify_lead`] 와 같은 줄·같은 사건(작업 하나에 한 번)이다.
/// 그 위임의 열린 하위 작업이 없으면(작업 판이 꺼져 있었다·이미 닫혔다) `None`, 있으면 알림 줄을 넣었는가.
/// 사건에는 `noTurn: true` 를 싣는다(임대가 없다).
pub async fn notify_lead_no_turn(
    pool: &sqlx::PgPool,
    delegation_id: &str,
    agent_id: &str,
) -> sqlx::Result<Option<bool>> {
    let work: Option<String> = sqlx::query_scalar(NO_TURN_WORK_SQL)
        .bind(delegation_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    let Some(work_id) = work else {
        return Ok(None);
    };
    notify(pool, &work_id, agent_id, json!({ "noTurn": true }))
        .await
        .map(Some)
}

/// [`notify_lead`]·[`notify_lead_no_turn`] 의 몸통 — `extra` 는 사건에 더 싣는 칸(객체)이다.
async fn notify(
    pool: &sqlx::PgPool,
    work_id: &str,
    agent_id: &str,
    extra: Value,
) -> sqlx::Result<bool> {
    use super::delegation_recall::{NOTICE_SQL, notice_exists_sql};
    let mut tx = pool.begin().await?;
    let row: Option<(String, String)> = sqlx::query_as(LEAD_SQL)
        .bind(work_id)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((lead, message)) = row else {
        return Ok(false);
    };
    let exists: bool = sqlx::query_scalar(notice_exists_sql())
        .bind(&lead)
        .bind(&message)
        .fetch_one(&mut *tx)
        .await?;
    let mut p = json!({ "leadId": lead, "messageId": message, "sent": !exists });
    if let (Some(p), Value::Object(extra)) = (p.as_object_mut(), extra) {
        p.extend(extra);
    }
    sqlx::query("insert into work_event (work_id, kind, actor_account_id, payload) values ($1::uuid, $2, null::uuid, $3::jsonb)")
        .bind(work_id)
        .bind(EVENT_LEAD_NOTIFIED)
        .bind(p.to_string())
        .execute(&mut *tx)
        .await?;
    if !exists {
        sqlx::query(NOTICE_SQL)
            .bind(&lead)
            .bind(&message)
            .execute(&mut *tx)
            .await?;
        super::wake_write::along_one(&mut tx, &message, &lead).await?;
        let out = super::wake_preempt::Preempted {
            woke: vec![lead],
            ..Default::default()
        };
        super::wake_preempt::announce(&mut tx, &out).await?;
    }
    tx.commit().await?;
    Ok(!exists)
}

/// 멈춤 카드에 답이 적힌 뒤(같은 트랜잭션) 부른다. 돌려주는 값은 「담당을 깨울 것인가」 — 닫기면 `false`.
pub async fn on_answer(
    conn: &mut PgConnection,
    card_id: &str,
    work_id: &str,
    option: &str,
    actor: &str,
) -> sqlx::Result<bool> {
    if option == OPTION_CLOSE {
        let closed: Option<String> = sqlx::query_scalar(CLOSE_SQL)
            .bind(card_id)
            .bind(work_id)
            .bind(actor)
            .fetch_optional(&mut *conn)
            .await?;
        // F1c-3 그림자 — 이번에 닫았을 때만, 연쇄였다면 무엇이 닫혔을지 센다(읽기만, 스위치 꺼짐이면 읽지도 않는다).
        if let Some(root) = closed {
            super::root_cascade::shadow(conn, super::root_cascade::mode(), &root, actor, card_id)
                .await;
        }
        return Ok(false);
    }
    let by = if option == OPTION_CONTINUE {
        "continue"
    } else {
        "text"
    };
    sqlx::query(RESUME_SQL)
        .bind(card_id)
        .bind(work_id)
        .bind(actor)
        .bind(by)
        .bind(EVENT_RESUMED)
        .execute(conn)
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 첫 무발화 턴 알림은 위임 작업이고 글이 없을 때만 — 뿌리(사람이 맡긴 목적)·글을 남긴 턴은 알리지 않는다.
    #[test]
    fn silent_notice_only_for_delegated_work_without_posts() {
        assert!(silent_notice_due(false, false));
        assert!(!silent_notice_due(true, false));
        assert!(!silent_notice_due(false, true));
        assert!(!silent_notice_due(true, true));
    }

    #[test]
    fn card_is_a_plain_human_ask_with_the_mark() {
        let m = card_meta("w1", 3, 3);
        assert_eq!(m["kind"], "ask");
        assert_eq!(m["ask"]["to"]["kind"], "human");
        let ids: Vec<&str> = m["ask"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [OPTION_CONTINUE, OPTION_CLOSE]);
        assert_eq!(m[META_KEY]["workId"], "w1");
        assert_eq!(m[META_KEY]["idle"], 3);
        // 권한 카드 표지는 없다 — 보통 물음 길로 답한다.
        assert!(m.get("permissionRequest").is_none());
        let body = card_body("harkroom://message/x 「배포 확인」", 3);
        assert!(body.contains("3번") && body.contains("harkroom://message/x"));
        assert!(!body.contains('@') && !body.contains('\n'));
    }

    /// 기동 때 대조하는 목록이 알림 문장이 닿는 것을 다 담는다 — 행 잠금(`work` UPDATE 한 칸)과 알린 사건 넣기까지.
    /// 빠져 있으면 권한 없는 역할에서 켜진 채 알림마다 실패한다.
    #[test]
    fn lead_notice_privileges_cover_the_row_lock_and_the_event() {
        let has = |t: &str, p: &str| LEAD_NOTICE_PRIVILEGES.contains(&(t, p));
        assert!(LEAD_SQL.ends_with("for update of w"));
        assert!(
            LEAD_NOTICE_PRIVILEGES
                .iter()
                .any(|(t, p)| *p == "UPDATE" && (*t == "work" || t.starts_with("work."))),
            "row lock needs UPDATE on work"
        );
        assert!(has("work_event", "INSERT"));
        for t in [
            "work",
            "work_event",
            "team_delegation",
            "team_delegation_item",
            "inbox",
        ] {
            assert!(has(t, "SELECT"), "{t}");
        }
        assert!(has("inbox", "INSERT") && has("event_outbox", "INSERT"));
    }

    #[test]
    fn cap_card_is_the_same_ask_with_a_cap_mark() {
        let plain = card_meta("w1", 20, 1);
        let cap = cap_card_meta("w1", 20, 1);
        assert_eq!(cap["kind"], plain["kind"]);
        assert_eq!(cap["ask"], plain["ask"]);
        assert_eq!(cap[META_KEY]["workId"], "w1");
        assert_eq!(cap[META_KEY]["round"], 20);
        assert_eq!(cap[META_KEY]["cap"], true);
        assert!(plain[META_KEY].get("cap").is_none());
        let body = cap_card_body("harkroom://message/x 「배포 확인」");
        assert!(body.contains("여러 번") && body.contains("harkroom://message/x"));
        assert!(
            !body
                .chars()
                .any(|c| c.is_ascii_digit() && !"harkroom://message/x".contains(c))
        );
        assert!(!body.contains("진전 없는") && !body.contains('@') && !body.contains('\n'));
    }

    /// 위임자 알림은 그 담당이 맡은 열린 위임 작업에, 의무가 열려 있을 때, 작업 하나에 한 번만.
    #[test]
    fn lead_notice_stays_inside_the_assignees_open_delegated_work_and_fires_once() {
        assert!(LEAD_SQL.to_ascii_lowercase().starts_with("select "));
        assert!(LEAD_SQL.contains("d.id = w.delegation_id"));
        assert!(LEAD_SQL.contains("i.delegate_account_id = w.assignee_account_id"));
        assert!(LEAD_SQL.contains(
            "w.id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null"
        ));
        assert!(
            LEAD_SQL.contains("i.outcome is null and i.delegate_account_id <> d.lead_account_id")
        );
        assert!(LEAD_SQL.contains("e.work_id = w.id and e.kind = 'loop.lead_notified'"));
        assert!(LEAD_SQL.ends_with("for update of w"));
        assert_eq!(EVENT_LEAD_NOTIFIED, "loop.lead_notified");
        // 읽기만 한다 — 끝의 행 잠금 말고는 고치는 낱말이 없다.
        let read = LEAD_SQL
            .trim_end_matches("for update of w")
            .to_ascii_lowercase();
        for w in ["update ", "insert ", "delete ", " body", "token"] {
            assert!(!read.contains(w), "{w}");
        }
        // 위임 표는 읽기만 — 의무 칸을 고치지 않는다. 고치는 권한은 작업 행 잠금에 드는 한 칸뿐이다.
        for (t, p) in LEAD_NOTICE_PRIVILEGES {
            assert!(
                *p == "SELECT"
                    || matches!(*t, "inbox" | "event_outbox" | "work_event") && *p == "INSERT"
                    || (*t, *p) == ("work.state", "UPDATE"),
                "{t} {p}"
            );
        }
        // 알림 줄은 옛 멈춤 알림과 같은 줄이다.
        assert!(
            crate::core::delegation_recall::NOTICE_SQL
                .contains("values ($1::uuid, $2::uuid, 'delegation_update')")
        );
    }

    /// 턴이 안 선 위임의 작업 찾기는 읽기만 하고, 그 위임·그 담당의 열린 작업에만 닿는다 — 알림 권한 밖의 것을 읽지 않는다.
    #[test]
    fn no_turn_work_lookup_reads_only_the_delegates_open_work() {
        let sql = NO_TURN_WORK_SQL.to_ascii_lowercase();
        assert!(sql.starts_with("select w.id::text from work w "));
        assert!(sql.contains(
            "w.delegation_id = $1::uuid and w.assignee_account_id = $2::uuid and w.closed_at is null"
        ));
        for w in ["update ", "insert ", "delete ", " join "] {
            assert!(!sql.contains(w), "{w}");
        }
        assert!(LEAD_NOTICE_PRIVILEGES.contains(&("work", "SELECT")));
    }

    #[test]
    fn statements_stay_inside_the_card_authors_work_in_that_thread() {
        for s in [CLOSE_SQL, RESUME_SQL] {
            assert!(s.contains("w.assignee_account_id = m.author_id"), "{s}");
            assert!(s.contains("w.thread_root_id = m.root"), "{s}");
            assert!(s.contains("w.closed_at is null"), "{s}");
            assert!(s.contains("w.id::text = $2"), "{s}");
        }
        // 닫기는 뿌리만, 계속은 회차 칸만.
        assert!(CLOSE_SQL.contains("w.parent_id is null and w.delegation_id is null"));
        assert!(!RESUME_SQL.contains("state =") && !RESUME_SQL.contains("closed_at ="));
    }
}
