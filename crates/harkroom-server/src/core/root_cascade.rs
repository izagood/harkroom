//! F1c-3 — **목적 닫기 연쇄의 그림자 셈**. 사람이 멈춤 카드에서 [목적 닫기]를 고르면 지금은 뿌리 작업만 `canceled` 로 닫힌다
//! ([`super::objective_stall::CLOSE_SQL`]). 그 뿌리 아래에서 넘겨진 일(열린 위임 의무)·그 위임 글로 선 깨움·그 위임 글을 원인으로 도는
//! 턴은 그대로 남는다. 연쇄로 그것들까지 닫기 전에, 닫았다면 **무엇이 닫혔을지**를 측정 한 줄로만 센다.
//!
//! 이 모듈은 **읽기만 한다** — 문장은 [`TALLY_SQL`] 하나(SELECT)이고, 닫기·접기·끊기 호출이 없다. 스위치가 `on` 이어도 그림자로 읽는다
//! (연쇄를 실제로 하는 것은 따로 검토받는 다음 PR 몫이다).
//!
//! 고르는 범위(검토 조건):
//! - ⓐ 의무: `work.root_id` 가 그 뿌리이고, 그 하위 작업을 낳은 위임의 스레드가 **뿌리 스레드와 같은** 위임에서, 그 하위 작업 담당의
//!   의무가 아직 열린 것(`outcome is null`)만.
//! - ⓑ 깨움: 그 위임 글(`team_delegation.message_id`)로 그 담당에게 선 열린 깨움 행(`wake`, pending·delivered)만 — 담당의 안 읽은 글 전부가
//!   아니다. 번호는 러너에게 나간 `wire_id`(E3-5 부터 에이전트 inbox 줄은 없다).
//! - ⓒ 턴: 그 위임 글을 원인(`cause_message_id`)으로 그 담당에게 선 살아 있는 임대만. 같은 스레드에서 그 담당의 살아 있는 임대인데 원인이
//!   그 위임 글이 아닌 것은 나무에 속하는지 판별할 수 없으므로 끊을 목록에 넣지 않고 `skipped` 수로만 센다.
//! - 주체: 누른 사람이 뿌리의 원인 사람(`work.cause_account_id`), 뿌리 source 글의 사람 작성자, 또는 워크스페이스 관리자(`owner`·`admin`)
//!   일 때만 연쇄 대상이다. 아니면 `wouldCascadeDenied: true` 로 센다(뿌리만 닫힌다). 채널에는 관리자 역할 칸이 없어 채널 관리자는 따로 보지 않는다.
//! - 두 번 누름: 카드 답은 한 번만 적히고(`answeredWith is null`), 이 셈은 뿌리를 **이번에 닫았을 때만** 돈다 — 두 번째는 아무것도 하지 않는다.
//!
//! 스위치 `HARKROOM_ROOT_CASCADE`: 없으면 꺼짐(읽지도 않는다) · `shadow`·`on` 은 셈 한 줄. 실패해도 카드 답은 깨지 않는다 — 세이브포인트 안에서
//! 돌고, 못 세면 되돌린 뒤 종류만 로그에 남긴다.
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

/// 측정 종류 — `ref_id` 는 뿌리 작업, `value` 는 열린 의무 수, `detail` 은 [`detail`] 의 꼴.
pub const KIND_ROOT_CASCADE: &str = "objective.root_cascade";

/// 목록 하나에 싣는 id 의 상한 — 넘으면 자르고 수는 그대로 센다.
pub const LIST_MAX: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
}

/// 스위치 글자 — `shadow`·`on` 은 둘 다 그림자다(이 PR 에는 연쇄하는 길이 없다). 없거나 다른 값이면 꺼짐.
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("on" | "shadow") => Mode::Shadow,
        _ => Mode::Off,
    }
}

/// 프로세스에 한 번 읽은 값([`crate::env_once`]).
pub fn mode() -> Mode {
    parse_mode(crate::env_once::ROOT_CASCADE.as_deref())
}

/// 그림자 셈 — `$1` 뿌리 작업, `$2` 누른 사람. 한 줄: 채널, 뿌리 스레드, 연쇄 허락, 열린 의무(`위임:담당`), 접을 깨움(`wire_id`),
/// 끊을 임대 id, 판별 못 한 임대 수. 읽기만 한다.
pub const TALLY_SQL: &str = "with r as ( \
       select w.id, w.channel_id, w.thread_root_id, w.cause_account_id, w.source_message_id from work w \
        where w.id = $1::uuid and w.parent_id is null \
     ), o as ( \
       select distinct d.id as delegation_id, d.message_id, i.delegate_account_id from r \
         join work c on c.root_id = r.id and c.delegation_id is not null \
         join team_delegation d on d.id = c.delegation_id and d.thread_root_id = r.thread_root_id \
         join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = c.assignee_account_id \
        where i.outcome is null \
     ), k as ( \
       select n.wire_id as id from wake n join o on n.message_id = o.message_id and n.account_id = o.delegate_account_id \
        where n.state in ('pending', 'delivered') and n.wire_id is not null \
     ), l as ( \
       select s.id from secret_turn_lease s join o on s.cause_message_id = o.message_id and s.agent_id = o.delegate_account_id \
        where s.ended_at is null and s.expires_at > now() \
     ), u as ( \
       select s.id from secret_turn_lease s join r on s.thread_root_id = r.thread_root_id \
        where s.ended_at is null and s.expires_at > now() \
          and s.agent_id in (select delegate_account_id from o) and s.id not in (select id from l) \
     ) \
     select r.channel_id::text, r.thread_root_id::text, \
            ( exists (select 1 from account a where a.id = $2::uuid and a.kind = 'human' \
                        and a.deleted_at is null and a.disabled_at is null \
                        and (a.id = r.cause_account_id or a.role in ('owner', 'admin'))) \
              or exists (select 1 from message m join account a on a.id = m.author_id \
                          where m.id = r.source_message_id and m.author_id = $2::uuid and a.kind = 'human') ) as allowed, \
            coalesce((select array_agg(o.delegation_id::text || ':' || o.delegate_account_id::text order by 1) from o), '{}'), \
            coalesce((select array_agg(k.id::text order by 1) from k), '{}'), \
            coalesce((select array_agg(l.id::text order by 1) from l), '{}'), \
            (select count(*) from u) \
       from r";

/// 셈 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    pub channel_id: String,
    pub thread_root_id: String,
    pub allowed: bool,
    pub obligations: Vec<String>,
    pub wakes: Vec<String>,
    pub turns: Vec<String>,
    pub skipped: i64,
}

type Row = (
    String,
    String,
    bool,
    Vec<String>,
    Vec<String>,
    Vec<String>,
    i64,
);

/// [`TALLY_SQL`] 을 돌린다 — 뿌리 작업이 없거나 뿌리가 아니면 `None`.
pub async fn tally(
    conn: &mut PgConnection,
    root: &str,
    actor: &str,
) -> sqlx::Result<Option<Tally>> {
    let row: Option<Row> = sqlx::query_as(TALLY_SQL)
        .bind(root)
        .bind(actor)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(
        |(channel_id, thread_root_id, allowed, obligations, wakes, turns, skipped)| Tally {
            channel_id,
            thread_root_id,
            allowed,
            obligations,
            wakes,
            turns,
            skipped,
        },
    ))
}

fn capped(v: &[String]) -> Value {
    Value::from(v.iter().take(LIST_MAX).cloned().collect::<Vec<_>>())
}

/// 측정 줄의 `detail` — `via: root_closed`, 누른 사람·카드, 닫았을/접었을/끊었을 목록과 수, 판별 못 한 수, 주체 거절.
pub fn detail(t: &Tally, actor: &str, card: &str) -> Value {
    json!({
        "mode": "shadow",
        "via": "root_closed",
        "actorId": actor,
        "cardId": card,
        "wouldCascadeDenied": !t.allowed,
        "obligations": capped(&t.obligations),
        "obligationCount": t.obligations.len(),
        "wakes": capped(&t.wakes),
        "wakeCount": t.wakes.len(),
        "turns": capped(&t.turns),
        "turnCount": t.turns.len(),
        "skipped": t.skipped,
    })
}

/// 뿌리를 이번에 닫은 뒤(같은 트랜잭션) 부른다. 꺼져 있으면 아무것도 읽지 않는다. 실패는 삼킨다.
pub async fn shadow(conn: &mut PgConnection, mode: Mode, root: &str, actor: &str, card: &str) {
    if mode == Mode::Off {
        return;
    }
    let run = async {
        let mut sp = conn.begin().await?;
        let r = tally(&mut sp, root, actor).await;
        // 읽기만 했으므로 늘 되돌린다 — 세이브포인트는 실패가 바깥 tx 를 깨지 않게 하는 칸이다.
        sp.rollback().await?;
        r
    };
    match run.await {
        Ok(Some(t)) => super::measure::record(super::measure::Event {
            kind: KIND_ROOT_CASCADE,
            account_id: Some(actor.to_owned()),
            channel_id: Some(t.channel_id.clone()),
            thread_root_id: Some(t.thread_root_id.clone()),
            ref_id: Some(root.to_owned()),
            value: Some(t.obligations.len() as i64),
            detail: Some(detail(&t, actor, card)),
        }),
        Ok(None) => {}
        Err(e) => eprintln!(
            "front: root cascade shadow skipped ({})",
            e.as_database_error().map_or("io", |_| "db")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_reads_on_as_shadow() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("yes")), Mode::Off);
        assert_eq!(parse_mode(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("ON")), Mode::Shadow);
    }

    /// 읽기만 한다 — 고치는 낱말이 없고, 잠그지도 않는다.
    #[test]
    fn tally_is_select_only() {
        let s = TALLY_SQL.to_ascii_lowercase();
        assert!(s.starts_with("with r as ( select "));
        for w in [
            "update ",
            "insert ",
            "delete ",
            "for update",
            "truncate",
            "token",
        ] {
            assert!(!s.contains(w), "{w}");
        }
    }

    /// 검토 조건 ⓐⓑⓒ 와 주체 — 범위를 좁히는 술어가 빠지지 않는다.
    #[test]
    fn tally_stays_inside_the_tree() {
        // ⓐ 같은 뿌리 + 같은 뿌리 스레드 + 열린 의무, 담당은 그 하위 작업의 담당.
        assert!(TALLY_SQL.contains("c.root_id = r.id"));
        assert!(TALLY_SQL.contains("d.thread_root_id = r.thread_root_id"));
        assert!(TALLY_SQL.contains("i.delegate_account_id = c.assignee_account_id"));
        assert!(TALLY_SQL.contains("where i.outcome is null"));
        // ⓑ 그 위임 글로 그 담당에게 선 열린 깨움 행만(번호는 wire_id).
        assert!(
            TALLY_SQL
                .contains("n.message_id = o.message_id and n.account_id = o.delegate_account_id")
        );
        assert!(TALLY_SQL.contains("from wake n join o"));
        assert!(
            TALLY_SQL.contains("n.state in ('pending', 'delivered') and n.wire_id is not null")
        );
        assert!(!TALLY_SQL.contains("from inbox"));
        // ⓒ 그 위임 글을 원인으로 그 담당에게 선 살아 있는 임대만. 나머지는 수만.
        assert!(
            TALLY_SQL.contains(
                "s.cause_message_id = o.message_id and s.agent_id = o.delegate_account_id"
            )
        );
        assert!(TALLY_SQL.contains("s.id not in (select id from l)"));
        // 주체 — 원인 사람·source 글의 사람 작성자·워크스페이스 관리자.
        assert!(TALLY_SQL.contains("a.id = r.cause_account_id or a.role in ('owner', 'admin')"));
        assert!(TALLY_SQL.contains("m.id = r.source_message_id and m.author_id = $2::uuid"));
        assert!(TALLY_SQL.contains("w.parent_id is null"));
    }

    #[test]
    fn detail_carries_the_audit_fields_and_caps_lists() {
        let t = Tally {
            channel_id: "c".into(),
            thread_root_id: "r".into(),
            allowed: false,
            obligations: (0..LIST_MAX + 5).map(|i| format!("d{i}:a")).collect(),
            wakes: vec!["1".into()],
            turns: vec![],
            skipped: 2,
        };
        let d = detail(&t, "p", "card");
        assert_eq!(d["via"], "root_closed");
        assert_eq!(d["mode"], "shadow");
        assert_eq!(d["actorId"], "p");
        assert_eq!(d["cardId"], "card");
        assert_eq!(d["wouldCascadeDenied"], true);
        assert_eq!(d["obligations"].as_array().unwrap().len(), LIST_MAX);
        assert_eq!(d["obligationCount"], LIST_MAX + 5);
        assert_eq!(d["wakeCount"], 1);
        assert_eq!(d["turnCount"], 0);
        assert_eq!(d["skipped"], 2);
    }
}
