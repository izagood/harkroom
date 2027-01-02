//! 이을 일이 없는 카드에 에이전트의 소유자가 직접 답했을 때 그 에이전트의 새 뿌리 일을 세운다. 시킨 사람은 답한 사람, 근거 글은 그 카드다.
//! 위임장과 허락은 만들지 않는다. 세우는 문장은 [`super::wake_origin::OPEN_CARD_ROOT_SQL`] 하나이고, 여기서는 세워도 되는지를 본다.
//!
//! 하나라도 어긋나거나 못 읽으면 지금처럼 비운다:
//!
//! - 답한 사람이 그 에이전트의 **지금** 소유자이고 살아 있는 사람 계정이다.
//! - 보통 선택 카드다([`NOT_PLAIN`] 의 표지와 권한 요청 줄이 없다). 고치거나 지운 카드가 아니다.
//! - 원본에서 로그인 세션으로 누르거나 쓴 답이다(`ask.answeredOn`). 거울·묶음·일괄·글로 한 답과 그 칸이 빈 답은 아니다.
//! - 카드에 적힌 일이 없다.
//! - 카드를 세운 턴에서 거슬러 올라간 턴들([`TURN_SQL`])에 자동화의 글도 다른 사람의 글·답도 없고, 거기 적힌 일은 모두 답한 사람이 시킨 살아
//!   있는 일이다. 기록이 끊긴 것은 괜찮지만 읽기 실패·되돌아옴·상한 초과는 비운다.
//! - 그 스레드에서 다른 사람이 이 에이전트를 깨운 적이 없고([`super::card_resume::MIXED_SQL`]), 스레드에 자동화의 글이 없고, 카드가 선 뒤 사람이
//!   턴을 멈추거나 이 에이전트의 턴이 멈춘 기록이 없다([`super::step_work::CLEAR_SQL`]).
//!
//! 카드의 글과 선택지는 에이전트가 쓴다. 그래서 이 일은 「사람이 답했다」이지 「사람이 그 말을 썼다」가 아니다 — 사람의 말을 근거로 삼는
//! 판정은 뿌리의 근거 글을 시킨 사람이 썼는지 따로 본다. 세웠든 비웠든 측정([`KIND_CARD_ROOT`])에 남긴다.
use super::wake_origin::{OPEN_CARD_ROOT_SQL, canceled, read, read_all};
use sqlx::PgConnection;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// [`super::wake_origin::AUTH_WORK_PRIVILEGES`] 에 더해 드는 권한. 없으면 일이 없는 카드의 답은 지금까지처럼 빈다.
pub const CARD_ROOT_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request", "SELECT"),
    ("pr_watch_work", "SELECT"),
    ("device_wait.agent_id", "SELECT"),
    ("device_wait.line_id", "SELECT"),
    ("device_wait.call_id", "SELECT"),
    ("message.edited_at", "SELECT"),
    ("message.cause_message_id", "SELECT"),
    ("wake.origin", "SELECT"),
    ("wake.state", "SELECT"),
    ("wake.delegation_id", "SELECT"),
    ("auth_work.canceled_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("account.last_off_at", "SELECT"),
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.detail", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`CARD_ROOT_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 거슬러 올라가며 보는 턴 수의 상한.
const MAX_TURNS: usize = 64;

/// 카드 답 한 건 — `account_id` 는 카드를 세운 에이전트, `ref_id` 는 카드, `value` 는 새 일을 세웠으면 1·비웠으면 0. `detail`: `why`(비운 까닭) ·
/// `turns`(거슬러 본 턴 수, 세운 턴을 모르면 0) · `work`(세운 일).
pub const KIND_CARD_ROOT: &str = "auth_work.card_root";

/// 보통 선택 카드가 아닌 표지.
macro_rules! not_plain {
    () => {
        "array['permissionRequest', 'permissionMirror', 'mergeDenial', 'chainBackstop', 'loopStall', 'stuckCard', \
               'deviceWaitCard', 'blocked', 'askBundle']"
    };
}

/// 시험이 카드 표지의 상수들과 맞추는 글자.
pub const NOT_PLAIN: &str = not_plain!();

/// 카드 `$1`(세운 에이전트 `$2`)에 `$3` 이 한 답이 새 일을 세울 만한가 — 맞으면 `ok:<스레드>:<카드를 쓴 턴의 원인 글>`(모르면 뒤가 빈다), 아니면
/// 까닭. 카드가 없으면 줄이 없다.
pub const CARD_SQL: &str = concat!(
    "select case \
              when m.meta->>'kind' is distinct from 'ask' or m.meta ?| ",
    not_plain!(),
    " or exists (select 1 from permission_request q where q.card_message_id = m.id) then 'kind' \
              when m.deleted_at is not null or m.edited_at is not null then 'changed' \
              when m.meta->'ask'->>'answeredWith' is null or m.meta->'ask'->>'answeredBy' is distinct from $3 \
                or m.meta->'ask'->>'answeredVia' is not null or m.meta->'ask'->>'mirrorOf' is not null \
                or m.meta->'ask'->>'answeredOn' is distinct from 'original' then 'place' \
              when exists (select 1 from auth_work_card c where c.message_id = m.id) then 'has_work' \
              when not exists (select 1 from agent_config g join account h on h.id = g.owner_account_id \
                     where g.account_id = m.author_id and h.id::text = $3 and h.kind = 'human' \
                       and h.disabled_at is null and h.deleted_at is null) then 'not_owner' \
              else 'ok:' || coalesce(m.thread_root_id, m.id)::text || ':' || coalesce(m.cause_message_id::text, '') end \
       from message m where m.id = $1::uuid and m.author_id = $2::uuid"
);

/// 에이전트 `$1` 이 원인 글 `$2` 로 받은 턴에서 보이는 것. 답한 사람은 `$3` 이다.
///
/// - `automation`·`others`: 그 턴을 깨운 글에 자동화의 것이나 다른 사람의 것(다른 사람의 카드 답도)이 있다.
/// - `work:<일>`: 그 턴의 임대나 깨움에 적힌 일. 다시 받은 임대까지 모두 낸다.
/// - `up:<에이전트>:<원인 글>`: 그 턴을 깨운 턴. 일이 빠짐없이 적혀 있으면 내지 않는다.
///
/// 위임의 끝·소식으로 깬 턴은 그 위임을 건 턴으로, 기기를 기다린 부름은 처음 부름으로, PR 감시는 건 때 그 에이전트가 돌던 턴 모두로 올라간다.
pub const TURN_SQL: &str = "with w as materialized (\
       select w.origin, w.auth_work_id, w.delegation_id from wake w \
        where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state <> 'canceled'), \
     known as materialized (\
       select w.auth_work_id from w union \
       select l.auth_work_id from secret_turn_lease l where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid), \
     called as materialized (\
       select d.message_id as id from team_delegation d \
        where d.lead_account_id = $1::uuid and exists (select 1 from w where w.origin in ('delegation_done', 'delegation_update')) \
          and (d.id in (select w.delegation_id from w) or d.message_id = $2::uuid \
            or d.id in (select i.delegation_id from team_delegation_item i where i.closed_by_message_id = $2::uuid))), \
     src as (\
       select $2::uuid as id, not exists (select 1 from called) as up \
       union select c.id, true from called c \
       union select v.call_id, true from device_wait v where v.agent_id = $1::uuid and v.line_id = $2::uuid), \
     seen as materialized (\
       select m.id, m.author_id, m.cause_message_id, m.created_at, m.meta, a.kind, bool_or(s.up) over (partition by m.id) as up \
         from src s join message m on m.id = s.id left join account a on a.id = m.author_id), \
     open as (select (select count(*) from known) = 0 or exists (select 1 from known k where k.auth_work_id is null) as yes) \
     select 'automation' where exists (select 1 from w where w.origin = 'automation') \
         or exists (select 1 from seen s where s.meta ? 'automation') \
     union all \
     select 'others' where exists (select 1 from seen s left join account b on b.id::text = s.meta->'ask'->>'answeredBy' \
         where (s.kind is distinct from 'agent' and s.author_id::text <> $3) \
            or (b.kind is distinct from 'agent' and s.meta->'ask'->>'answeredBy' <> $3)) \
     union all \
     select 'work:' || k.auth_work_id::text from known k where k.auth_work_id is not null \
     union all \
     select distinct 'up:' || s.author_id::text || ':' || s.cause_message_id::text from seen s cross join open o \
      where o.yes and s.up and s.kind = 'agent' and s.cause_message_id is not null \
     union all \
     select distinct 'up:' || $1 || ':' || t.cause_message_id::text from seen s cross join open o \
       join pr_watch_work p on p.watch_id::text = s.meta->'prWatch'->>'watchId' and p.account_id = $1::uuid and p.lane = '' \
        and p.armed_at <= s.created_at \
       join secret_turn_lease t on t.agent_id = $1::uuid and t.cause_message_id <> $2::uuid \
        and t.created_at <= p.armed_at and t.expires_at > p.armed_at and coalesce(t.ended_at, 'infinity') >= p.armed_at \
      where o.yes and s.id = $2::uuid";

/// 일 `$1` 의 뿌리를 시킨 사람이 `$2` 인가 — `true`·`false`, 일이나 뿌리가 없으면 줄이 없다(모름).
pub const ASKED_SQL: &str = "select (r.requester_account_id::text = $2)::text from auth_work k \
       join auth_work r on r.id = k.root_id and r.parent_id is null where k.id = $1::uuid";

/// 카드 `card` 의 답으로 `asker` 가 깰 때 세운 새 일. 꺼져 있거나 어긋나면 `None`.
pub(super) async fn opened(
    conn: &mut PgConnection,
    card: &str,
    asker: &str,
    actor: &str,
) -> Option<String> {
    if !READY.load(Ordering::Relaxed) {
        return None;
    }
    let mut turns = 0;
    let got = match may_open(conn, card, asker, actor, &mut turns).await {
        Ok(()) => read(conn, "card root", OPEN_CARD_ROOT_SQL, &[card, asker, actor])
            .await
            .ok_or("taken"),
        Err(why) => Err(why),
    };
    super::measure::record(super::measure::Event {
        kind: KIND_CARD_ROOT,
        account_id: Some(asker.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(card.to_owned()),
        value: Some(i64::from(got.is_ok())),
        detail: Some(serde_json::json!({
            "why": got.as_ref().err(), "turns": turns, "work": got.as_ref().ok(),
        })),
    });
    got.ok()
}

/// 세워도 되나 — 어긋나면 까닭. 멈춤은 마지막에 본다.
async fn may_open(
    conn: &mut PgConnection,
    card: &str,
    asker: &str,
    actor: &str,
    turns: &mut usize,
) -> Result<(), &'static str> {
    let at = read(conn, "card root card", CARD_SQL, &[card, asker, actor])
        .await
        .ok_or("unread")?;
    let (thread, cause) = match at.split_once(':') {
        Some(("ok", rest)) => rest.split_once(':').ok_or("unread")?,
        _ => return Err(known_why(&at)),
    };
    let binds = [asker, thread, actor];
    match read(
        conn,
        "card root mixed",
        super::card_resume::MIXED_SQL,
        &binds,
    )
    .await
    .as_deref()
    {
        Some("none") => {}
        Some("others") => return Err("others"),
        Some("automation") => return Err("automation"),
        _ => return Err("unread"),
    }
    if !cause.is_empty() {
        climb(conn, asker, cause, actor, turns).await?;
    }
    let binds = [card, asker, thread];
    match read(conn, "card root stops", super::step_work::CLEAR_SQL, &binds)
        .await
        .as_deref()
    {
        Some("ok") => Ok(()),
        Some("automation") => Err("automation"),
        Some(_) => Err("person_stopped"),
        None => Err("unread"),
    }
}

fn known_why(v: &str) -> &'static str {
    ["kind", "changed", "place", "has_work", "not_owner"]
        .into_iter()
        .find(|w| *w == v)
        .unwrap_or("unread")
}

/// 카드를 쓴 턴(`agent`, 원인 글 `cause`)과 그 위의 턴들을 모두 본다.
async fn climb(
    conn: &mut PgConnection,
    agent: &str,
    cause: &str,
    actor: &str,
    turns: &mut usize,
) -> Result<(), &'static str> {
    let mut all = vec![format!("{agent}:{cause}")];
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut works = BTreeSet::new();
    while *turns < all.len() {
        if *turns == MAX_TURNS {
            return Err("too_far");
        }
        let at = all[*turns].clone();
        let (who, why) = at.split_once(':').ok_or("unread")?;
        let lines = read_all(conn, "card root turn", TURN_SQL, &[who, why, actor])
            .await
            .ok_or("unread")?;
        for line in lines {
            let line = line.ok_or("unread")?;
            match line.split_once(':') {
                None if line == "automation" => return Err("automation"),
                None if line == "others" => return Err("others"),
                Some(("work", w)) => {
                    works.insert(w.to_owned());
                }
                Some(("up", t)) => {
                    let to = all.iter().position(|x| x == t).unwrap_or_else(|| {
                        all.push(t.to_owned());
                        all.len() - 1
                    });
                    edges.push((*turns, to));
                }
                _ => return Err("unread"),
            }
        }
        *turns += 1;
    }
    if loops(all.len(), &edges) {
        return Err("cycle");
    }
    for w in &works {
        match read(conn, "card root asked", ASKED_SQL, &[w, actor])
            .await
            .as_deref()
        {
            Some("true") => {}
            Some(_) => return Err("others"),
            None => return Err("work_unknown"),
        }
        if canceled(conn, w).await != Some(false) {
            return Err("work_stopped");
        }
    }
    Ok(())
}

/// 되돌아오는 길이 있나 — 나갈 곳이 없는 것부터 지워 남는 것이 있으면 그렇다.
fn loops(n: usize, edges: &[(usize, usize)]) -> bool {
    let mut left: BTreeSet<usize> = (0..n).collect();
    loop {
        let done: Vec<usize> = left
            .iter()
            .copied()
            .filter(|i| !edges.iter().any(|(a, b)| a == i && left.contains(b)))
            .collect();
        if done.is_empty() {
            return !left.is_empty();
        }
        for i in done {
            left.remove(&i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_parent_is_no_loop() {
        assert!(!loops(1, &[]));
        assert!(!loops(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]));
        assert!(loops(2, &[(0, 1), (1, 1)]));
        assert!(loops(3, &[(0, 1), (1, 2), (2, 0)]));
    }

    #[test]
    fn every_marker_of_a_special_card_is_left_out() {
        let keys = super::super::ask::TS_ONLY_MARKERS
            .iter()
            .chain(super::super::chat_lane::HUMAN_CARD_KEYS.iter())
            .copied()
            .chain(["loopStall", super::super::device_wait::CARD_KEY]);
        for k in keys {
            assert!(NOT_PLAIN.contains(&format!("'{k}'")), "{k}");
        }
    }

    /// 선택 카드를 짓는 자리 — 새 종류를 더하면 여기서 걸린다. 그 카드의 답이 사람의 새 일이 되어도 되는지 정하고, 아니면 제 표지를
    /// [`NOT_PLAIN`] 에 더한다.
    #[test]
    fn a_new_kind_of_card_has_to_be_looked_at() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                    continue;
                }
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if !name.ends_with(".rs") || name.ends_with("tests.rs") || name == "card_root.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                let text = text.split("#[cfg(test)]\nmod ").next().unwrap();
                let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let n = flat.matches(r#""kind":"ask""#).count()
                    + flat.matches(r#""kind".into(),Value::from("ask")"#).count()
                    + flat.matches(r#""kind".into(),Value::String("ask""#).count()
                    + flat.matches(r#""kind".into(),json!("ask")"#).count()
                    + flat.matches(r#"["kind"]=json!("ask")"#).count();
                if n > 0 {
                    out.push(format!("{name} {n}"));
                }
            }
        }
        let mut got = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut got,
        );
        got.sort();
        assert_eq!(
            got,
            [
                "device_wait.rs 1",
                "harness_pass.rs 1",
                // 짓지 않고 「오늘」 목록의 줄에 종류만 적는다.
                "inbox_today.rs 1",
                "message_ask.rs 2",
                "objective_stall.rs 1",
                "owner_ask.rs 1",
                "permission_card.rs 1",
                "setting_card.rs 1",
                "stuck_card.rs 1",
                "switch_card.rs 1",
            ]
        );
    }
}
