//! 턴을 시킨 본인의 멈추기 — `POST /agent-sessions/{id}/cancel` 을 소유자·admin 이 아닌 계정이 불렀을 때의 판정과 정리 범위.
//!
//! - 여는 것은 멈추기 하나다. 터미널 열기·붙기의 문([`super::relay_routes::Door::OwnerOnly`])은 이 모듈을 부르지 않는다.
//! - 시킨 사람은 서버가 발급 때 턴 임대에 적은 두 칸으로만 읽는다: 임대의 값(`principal_account_id`)과 시킨 사람 잇기가 계산한 값
//!   (`shadow_principal_id`). **둘 다** 나일 때만 내가 시킨 것이다([`asked_by`]) — 계산한 값이 비었거나 다르면 임대의 값으로 떨어지지 않는다.
//!   그래서 `HARKROOM_PRINCIPAL_ASK`·`HARKROOM_PRINCIPAL_WAKE` 를 꺼도 이 문이 더 열리지 않는다. 세션과 임대는
//!   러너가 세션에 실은 원인 글 id(`causeMessageId`, 임대를 청할 때 낸 것과 같은 값)로 잇는다: 그 글로 난 살아 있는 임대가 나의 것이어야 한다.
//!   칸이 없거나(옛 러너) 꼴이 틀리면 거절한다. 세션은 임대보다 먼저 열리므로 시각으로는 잇지 않는다.
//! - 같은 에이전트·채널·스레드의 살아 있는 임대가 **전부** 나의 것이고 그 자리에서 도는 멘션 세션이 임대보다 많지 않을 때만이다
//!   ([`leases_allow`]). 시킨 사람이 빈 임대·남의 임대가 하나라도 섞였거나 임대가 없으면 거절한다.
//! - 멘션 턴만이다. 사람이 연 터미널(`mode` 가 `mention` 이 아닌 세션)과 스레드 없는 세션은 거절한다.
//! - 정리도 그 사람이 시킨 것만 닫는다: 위임은 위임 글을 쓴 사람(사람 글) 또는 위임 글에 옮겨 적힌 시킨 사람이 나인 것
//!   ([`DELEGATIONS_SQL`]), 예약은 예약 줄에 옮겨 적힌 시킨 사람이 나인 것([`WAKES_COND`]). 글에서도 두 칸이 다 나여야 하고, 빈 값은
//!   남의 것으로 보고 남긴다.
//! - 넘긴 일의 담당까지 전하는 [`super::cancel_down`] 도 그 사람이 시킨 것에만 닿는다: 담당의 턴은 이 문과 같은 판정([`standing`])을 지나야
//!   끊고, 담당의 예약과 담당이 다시 넘긴 위임은 위와 같은 조건으로 거른다. 감사 줄에는 [`MARK`] 를 남긴다.
//! - 서버가 건 예약(사용 한도 대기·목적 다시 알림)과 PR 감시에는 그 두 칸이 없어 적힌 일로 가른다([`super::requester_wakes`]).
//! - 멈춘 턴의 일도 그 사람이 시킨 것일 때만 취소로 적는다([`super::wake_origin::StopVia::Requester`]).
//! - 이 모듈은 그 칸을 읽기만 한다. 값을 왼쪽에 두고 견주는 것은 칸에 적는 문장(`칸 = $n`)을 찾는 가드(`ledger_mandate`)와 가르려는 것이다.
use super::relay::Session;
use serde_json::Value;
use sqlx::PgPool;
use std::collections::HashMap;

/// 감사 줄의 `detail.via` — 이 길로 멈춘 줄. 턴 끝 판정은 이 줄을 멈춘 사람이 시킨 턴에만 취소로 읽는다.
pub const VIA: &str = "requester";

/// 감사 줄의 `detail.stoppedBy` — 시킨 본인의 멈춤이 아래로 전해져 끊긴 턴의 줄(`via` 는 [`super::cancel_down::VIA`]). 값은 [`VIA`] 와 같다.
pub const MARK: &str = "stoppedBy";

/// 감사 줄 `a` 가 시킨 본인의 멈춤이 **아닌가** — 바로 멈춘 줄([`VIA`])과 아래로 전해진 줄([`MARK`])을 같이 본다. 감사 줄로 턴의 취소를
/// 읽는 문장은 이것이 거짓이면 그 사람이 시킨 턴인지 더 본다.
macro_rules! not_by_requester {
    () => {
        "'requester' not in (coalesce(a.detail->>'via', ''), coalesce(a.detail->>'stoppedBy', ''))"
    };
}
pub(crate) use not_by_requester;

/// 이 줄(`$t` — 임대나 글의 별칭, 점까지)을 시킨 사람이 `$who` 인가. 문·목록·정리·턴 끝 판정이 같이 쓴다. 어느 칸이든 비면 참이 아니다.
macro_rules! asked_by {
    ($who:literal, $t:literal) => {
        concat!(
            "(",
            $who,
            " = ",
            $t,
            "principal_account_id and ",
            $who,
            " = ",
            $t,
            "shadow_principal_id)"
        )
    };
}
pub(crate) use asked_by;

/// `$1` 에이전트 · `$2` 채널 · `$3` 스레드 · `$4` 나 · `$5` 세션의 원인 글 —
/// (살아 있는 임대 수, 그 가운데 내가 시킨 수, 그 원인 글로 난 임대가 내가 시킨 것인가).
pub const LEASES_SQL: &str = concat!(
    "select count(*)::int8, count(*) filter (where ",
    asked_by!("$4::uuid", ""),
    ")::int8, coalesce(bool_or(cause_message_id = $5::uuid and ",
    asked_by!("$4::uuid", ""),
    "), false) \
       from secret_turn_lease \
      where agent_id = $1::uuid and channel_id = $2::uuid and thread_root_id = $3::uuid \
        and ended_at is null and expires_at > now()"
);

/// 위임 `$1` 가운데 `$2` 가 시킨 것.
pub const DELEGATIONS_SQL: &str = concat!(
    "select d.id::text from team_delegation d \
       join message m on m.id = d.message_id join account a on a.id = m.author_id \
      where d.id = any($1::uuid[]) \
        and (case when a.kind = 'human' then $2::uuid = m.author_id else ",
    asked_by!("$2::uuid", "m."),
    " end)"
);

/// 예약 닫기 문장(`cancel_wakes_for_turn`)에 더하는 조건 — `$3` 시킨 사람, `$4` 작업 id(`''` = 가리지 않음).
pub const WAKES_COND: &str = concat!(
    " and ",
    asked_by!("$3::uuid", "m."),
    " and ($4 = '' or w.work_key in ('', $4))"
);

/// 아래로 전하는 멈춤이 작업으로 예약을 닫는 문장에 더하는 조건 — `$4` 시킨 사람.
pub const WORK_WAKES_COND: &str = concat!(" and ", asked_by!("$4::uuid", "m."));

/// 아래로 전하는 멈춤이 원인 글로 예약을 닫는 문장에 더하는 조건 — `$5` 시킨 사람.
pub const CAUSE_WAKES_COND: &str = concat!(" and ", asked_by!("$5::uuid", "m."));

fn field<'a>(s: &'a Session, k: &str) -> &'a str {
    s.get(k).and_then(Value::as_str).unwrap_or("")
}

/// 이 세션이 멘션 턴이면 (에이전트, 채널, 스레드). 아니면 `None`.
fn place(s: &Session) -> Option<(&str, &str, &str)> {
    let p = (
        field(s, "agentAccountId"),
        field(s, "channelId"),
        field(s, "threadRootId"),
    );
    let ok = field(s, "mode") == "mention"
        && [p.0, p.1, p.2].iter().all(|v| super::channels::is_uuid(v));
    ok.then_some(p)
}

/// 임대 수로 하는 판정(순수) — `live` 살아 있는 임대, `mine` 내가 시킨 임대, `sessions` 같은 자리의 멘션 세션.
pub fn leases_allow(live: i64, mine: i64, sessions: usize) -> bool {
    live > 0 && live == mine && sessions as i64 <= live
}

/// 이 세션과 `me` 의 사이. 멈추기 문과 화면 목록이 같은 판정을 쓴다([`standing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// 내가 시킨 턴인지 알 수 없거나 아니다.
    No,
    /// 내가 시킨 턴이 그 자리에서 돌지만 다른 턴과 가를 수 없다 — 멈추기는 거절한다.
    Mixed,
    /// 내가 시킨 턴이다 — 멈출 수 있다.
    Mine,
}

/// 임대로 하는 판정(순수) — `linked` 는 이 세션의 원인 글로 난 임대가 내가 시킨 것인가.
pub fn standing_of(live: i64, mine: i64, sessions: usize, linked: bool) -> Standing {
    if !linked || mine <= 0 {
        Standing::No
    } else if leases_allow(live, mine, sessions) {
        Standing::Mine
    } else {
        Standing::Mixed
    }
}

/// `peers` 는 그 에이전트의 도는 세션 전부(이 세션 포함).
pub async fn standing(
    pool: &PgPool,
    me: &str,
    session: &Session,
    peers: &[Session],
) -> Result<Standing, sqlx::Error> {
    let Some(at) = place(session) else {
        return Ok(Standing::No);
    };
    // 러너가 적은 값이다. 없거나 꼴이 틀리면 어느 임대의 세션인지 모른다.
    let cause = field(session, "causeMessageId");
    if !super::channels::is_uuid(cause) {
        return Ok(Standing::No);
    }
    let sessions = peers.iter().filter(|s| place(s) == Some(at)).count();
    let (live, mine, linked): (i64, i64, bool) = sqlx::query_as(LEASES_SQL)
        .bind(at.0)
        .bind(at.1)
        .bind(at.2)
        .bind(me)
        .bind(cause)
        .fetch_one(pool)
        .await?;
    Ok(standing_of(live, mine, sessions, linked))
}

/// `me` 가 이 세션의 턴을 시킨 본인인가.
pub async fn is_requester(
    pool: &PgPool,
    me: &str,
    session: &Session,
    peers: &[Session],
) -> Result<bool, sqlx::Error> {
    Ok(standing(pool, me, session, peers).await? == Standing::Mine)
}

/// `$1` 이 시킨 살아 있는 임대의 자리(에이전트, 채널, 스레드) — 목록이 세션마다 묻지 않게 먼저 거른다.
pub const PLACES_SQL: &str = concat!(
    "select distinct agent_id::text, channel_id::text, thread_root_id::text \
       from secret_turn_lease \
      where ",
    asked_by!("$1::uuid", ""),
    " and thread_root_id is not null \
        and ended_at is null and expires_at > now()"
);

/// `candidates`(남의 에이전트의 보이는 세션) 가운데 내가 시킨 것 — 세션 id → 멈출 수 있는가. `all` 은 도는 세션 전부다.
pub async fn requested(
    pool: &PgPool,
    me: &str,
    candidates: &[&Session],
    all: &[Session],
) -> Result<HashMap<String, bool>, sqlx::Error> {
    let mut out = HashMap::new();
    if !candidates.iter().any(|s| place(s).is_some()) {
        return Ok(out);
    }
    let places: Vec<(String, String, String)> =
        sqlx::query_as(PLACES_SQL).bind(me).fetch_all(pool).await?;
    for s in candidates {
        let Some(at) = place(s) else { continue };
        if !places
            .iter()
            .any(|p| (p.0.as_str(), p.1.as_str(), p.2.as_str()) == at)
        {
            continue;
        }
        match standing(pool, me, s, all).await? {
            Standing::No => {}
            v => {
                out.insert(field(s, "sessionId").to_owned(), v == Standing::Mine);
            }
        }
    }
    Ok(out)
}

/// 위임 `ids` 가운데 `who` 가 시킨 것만 남긴다(순서 유지).
pub async fn only_theirs(
    conn: &mut sqlx::PgConnection,
    ids: Vec<String>,
    who: &str,
) -> Result<Vec<String>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(ids);
    }
    let keep: Vec<String> = sqlx::query_scalar(DELEGATIONS_SQL)
        .bind(&ids)
        .bind(who)
        .fetch_all(conn)
        .await?;
    Ok(ids.into_iter().filter(|i| keep.contains(i)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_place_where_every_live_lease_is_mine_opens() {
        assert!(leases_allow(1, 1, 1));
        assert!(leases_allow(2, 2, 2));
        assert!(!leases_allow(0, 0, 1), "임대가 없으면 모름");
        assert!(!leases_allow(1, 0, 1), "남이 시켰거나 빈 임대");
        assert!(!leases_allow(2, 1, 1), "섞이면 어느 세션인지 모른다");
        assert!(!leases_allow(1, 1, 2), "임대를 모르는 세션이 섞였다");
    }

    /// 시킨 사람을 읽는 자리마다 두 칸을 같이 본다 — 한 칸만 읽는 자리가 생기면 여기서 걸린다.
    #[test]
    fn every_read_of_the_asker_needs_both_columns() {
        for (sql, reads) in [
            (LEASES_SQL, 2),
            (PLACES_SQL, 1),
            (DELEGATIONS_SQL, 1),
            (WAKES_COND, 1),
            (WORK_WAKES_COND, 1),
            (CAUSE_WAKES_COND, 1),
            (super::super::turn_end_judge::FACTS_SQL, 1),
            (super::super::turn_end_judge::LATE_FACTS_SQL, 1),
        ] {
            assert_eq!(sql.matches("principal_account_id and ").count(), reads);
            assert_eq!(sql.matches("shadow_principal_id)").count(), reads, "{sql}");
            assert!(!sql.contains("coalesce(shadow_principal_id"), "{sql}");
        }
    }

    /// 감사 줄을 읽는 두 문장이 같은 표지를 본다.
    #[test]
    fn both_readers_of_the_stop_line_know_the_marks() {
        let cond = not_by_requester!();
        assert!(cond.contains(&format!("'{VIA}' not in")) && cond.contains(MARK));
        for sql in [
            super::super::turn_end_judge::FACTS_SQL,
            super::super::turn_end_judge::LATE_FACTS_SQL,
            super::super::stop_record::RECORDED_SQL,
        ] {
            assert_eq!(sql.matches(cond).count(), 1, "{sql}");
        }
    }

    #[test]
    fn the_list_and_the_door_share_one_judgement() {
        assert_eq!(standing_of(1, 1, 1, true), Standing::Mine);
        assert_eq!(standing_of(2, 1, 2, true), Standing::Mixed);
        assert_eq!(standing_of(1, 1, 2, true), Standing::Mixed);
        assert_eq!(standing_of(1, 0, 1, true), Standing::No);
        assert_eq!(standing_of(0, 0, 1, true), Standing::No);
        assert_eq!(
            standing_of(1, 1, 1, false),
            Standing::No,
            "이 세션의 임대가 내가 시킨 것이 아니다"
        );
    }

    #[test]
    fn terminals_and_threadless_sessions_have_no_place() {
        let id = "00000000-0000-4000-8000-00000000000a";
        let s = |mode: Value, thread: Value| {
            json!({ "agentAccountId": id, "channelId": id, "threadRootId": thread, "mode": mode })
                .as_object()
                .unwrap()
                .clone()
        };
        assert!(place(&s(json!("mention"), json!(id))).is_some());
        assert!(place(&s(json!("interactive"), json!(id))).is_none());
        assert!(place(&s(Value::Null, json!(id))).is_none());
        assert!(place(&s(json!("mention"), Value::Null)).is_none());
    }
}
