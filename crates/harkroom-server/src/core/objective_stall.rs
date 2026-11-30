//! 목적 루프의 헛돎 멈춤(LP3) — 진전 없는 회차가 [`STALL_IDLE`] 번 이어지면 다시 부르기를 멈추고 사람에게 카드 한 장을 세운다.
//!
//! - 멈춤 판정은 루프([`super::objective_loop`])가 한다 — 여기는 카드의 꼴과, 그 카드에 답이 왔을 때 작업 행에 닿는 두 문장이다.
//! - 카드는 담당 에이전트 이름으로 서는 사람 앞 선택 카드다(`meta.loopStall.workId` 표지). 열려 있는 동안에는 턴 끝 판정의
//!   「열린 카드」가 기다릴 근거가 되어 루프가 쉰다. 표지는 서버만 싣는다 — 도구·REST 로 올린 글에는 실리지 않는다.
//! - 회차 상한(FX2c): 사람의 새 글 없이 회차 상한까지 다시 불렀을 때도 같은 카드를 세운다 — 본문([`cap_card_body`])과 표지의
//!   `cap: true` 만 다르고 답은 같은 길이다([계속] 이면 회차를 0 으로 돌려 다시 센다).
//! - 답: [`OPTION_CLOSE`] → 뿌리 작업을 `canceled` 로 닫고 담당을 **깨우지 않는다**(깨우면 그 턴이 새 뿌리 작업을 세운다).
//!   그 밖(계속·글로 쓴 답) → 회차 칸을 처음으로 돌리고 보통 카드처럼 담당을 깨운다.
//! - 두 문장 모두 카드 글에서 작성자·스레드를 읽어 **그 작성자가 담당인, 그 스레드의 작업**에만 닿는다 — 표지의 작업 id 만으로는
//!   남의 작업을 건드리지 못한다.
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

/// 진전 없는 회차가 이만큼 이어지면 멈춘다.
pub const STALL_IDLE: i32 = 3;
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

/// 회차 상한 카드 본문(FX2c) — 사람의 새 글 없이 `max` 번을 다시 불러 멈췄을 때. 진전이 있었어도 멈춘다 — 그래서 문장이 다르다.
pub fn cap_card_body(goal: &str, max: i32) -> String {
    format!(
        "⏸ 사람의 새 글 없이 {max}번 다시 불러 서버가 다시 부르기를 멈췄다 — 목적: {goal} · \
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
/// 닫으면 상태 사건 한 줄(`by: stall_card`)을 남기고 한 줄을 돌려준다.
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
     returning 1";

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

/// 멈춤 카드에 답이 적힌 뒤(같은 트랜잭션) 부른다. 돌려주는 값은 「담당을 깨울 것인가」 — 닫기면 `false`.
pub async fn on_answer(
    conn: &mut PgConnection,
    card_id: &str,
    work_id: &str,
    option: &str,
    actor: &str,
) -> sqlx::Result<bool> {
    if option == OPTION_CLOSE {
        sqlx::query(CLOSE_SQL)
            .bind(card_id)
            .bind(work_id)
            .bind(actor)
            .execute(conn)
            .await?;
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
        let body = cap_card_body("harkroom://message/x 「배포 확인」", 20);
        assert!(body.contains("20번") && body.contains("harkroom://message/x"));
        assert!(!body.contains("진전 없는") && !body.contains('@') && !body.contains('\n'));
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
