//! N4-6 — **닫힌 위임에 늦게 온 결과 글**(`message.report`·`message.fail`)도 위임자에게 알린다.
//!
//! 지금까지: 담당의 결과 글은 **안 닫힌** 의무를 닫으며 위임자를 깨우고(`delegation_done`), 이미 `reported` 인 의무에는 「대기 중
//! update」로 실려 턴 끝에 위임자에게 간다(`delegation_update` — [`crate::loops::delegation_deadline::flush_updates`]). 그런데 위임자가
//! 첫 보고를 받고 그 의무를 닫은 뒤(`closed`·`delegator_close`) 담당이 보고를 하나 더 올리면 두 길 어디에도 걸리지 않아, 그 글은
//! 본문의 글자 멘션으로만 위임자를 깨웠다. 글자 멘션 깨움을 끄면 아무도 못 깨운다.
//!
//! 여기서는 그 글을 **같은 update 길**에 태운다 — 새 알림 길을 만들지 않는다. 그래서 중복·상한은 그 길의 것을 그대로 받는다:
//! 안 읽은 update 는 (위임자, 스레드, 담당)마다 하나, 의무 하나에 update 는 `DELEGATION_UPDATE_LIMIT` 번까지, 담당 턴이 끝나거나
//! 60초 조용하면 한 번에 나간다. 같은 글에 글자 멘션 inbox 가 이미 있으면 그 줄을 바꿔 적는다(두 번 깨우지 않는다).
//!
//! 고르는 의무는 **하나**다: 그 스레드에서 이 담당이 받은 가장 최근 위임(남이 넘긴 것만 — 자기 조각은 뺀다). 그것이
//! - 위임자가 닫았거나(`closed`·`delegator_close`) 담당의 실패 보고로 닫혔고(`failed`),
//! - 닫힌 지 [`LATE_REPORT_WINDOW_SEC`] 안일 때만 싣는다.
//!
//! 싣지 않는 닫힘: `canceled`(사람이 턴을 멈췄다 — 깨우면 멈춘 일이 되살아난다) · `idle`·`max_age`(오래돼 자동으로 닫힘) ·
//! `superseded`(같은 위임자의 새 위임이 더 최근이라 고를 일이 없다). 열린 의무가 있으면 이 길에 오지 않는다(결과 글이 그것을 닫는다).
//!
//! N4-7 — **사람에게 쓴 결과 글은 싣지 않는다.** 고른 의무와 이 글을 잇는 것은 (스레드, 담당, 가장 최근)뿐이라, 사람이 맡긴 일
//! (위임 행이 없다)을 끝내고 그 사람에게 쓴 보고가 같은 스레드의 남의 옛 위임에 붙었다. 그래서 글이 **사람을 부르는데 그 위임자는
//! 한 번도 짚지 않았으면** 그 위임의 보고가 아닌 것으로 본다([`FIND_SQL`] 의 넷째 칸) — 싣지 않고 [`KIND_LATE_REPORT_SKIPPED`] 로만
//! 센다. 아무도 부르지 않은 글·위임자를 짚은 글은 예전대로 싣는다(위임받은 턴의 보고는 사람을 부르지 않는 것이 약속이다).
//!
//! 창은 **위임자가 닫은 때**부터다 — 보고된 의무를 위임자가 닫으면 `closed_at` 이 그때로 다시 적힌다
//! ([`crate::core::mcp::writes::CLOSE_ITEMS_SQL`]).
//!
//! 스위치 `HARKROOM_LATE_REPORT_NOTIFY`: 없으면 꺼짐(지금 그대로) · `shadow` 는 「실었을 것」을 측정 한 줄로만 · `on` 은 싣는다.
//! 실패해도 글 쓰기는 깨지 않는다 — 세이브포인트 안에서 돌고, 못 실으면 되돌린 뒤 종류만 로그에 남긴다.
use serde_json::json;
use sqlx::Connection;

/// 닫힌 뒤 이 시간 안에 온 결과 글만 알린다 — 6시간. 위임자가 닫지 않았다면 보고된 의무가 update 를 받던 기간
/// (`DELEGATION_IDLE_SEC`)·위임 기한 상한과 같다. 「닫았다」는 것 때문에 늦은 보고가 더 오래 살지는 않게.
pub const LATE_REPORT_WINDOW_SEC: i32 = 6 * 60 * 60;

/// 「늦은 결과 글」 한 건(N4-6) — `ref_id` 는 위임 id, `value` 는 닫힌 뒤 지난 초, `detail.mode`(`shadow`·`on`)·`detail.outcome`.
pub const KIND_LATE_REPORT: &str = "delegation.late_report";

/// 「늦은 결과 글이지만 사람에게 쓴 글이라 싣지 않음」 한 건(N4-7) — 칸은 [`KIND_LATE_REPORT`] 와 같고 `detail.why` 가 까닭이다.
pub const KIND_LATE_REPORT_SKIPPED: &str = "delegation.late_report_skipped";

/// 싣지 않은 까닭 — 글이 사람을 부르고 위임자는 짚지 않았다.
pub const WHY_HUMAN_ADDRESSED: &str = "human_addressed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
}

/// 스위치 글자를 읽는다 — `on`·`shadow` 만 뜻이 있고, 없거나 다른 값이면 꺼짐. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("on") => Mode::On,
        Some("shadow") => Mode::Shadow,
        _ => Mode::Off,
    }
}

/// 프로세스에 한 번 읽은 값([`crate::env_once`]).
pub fn mode() -> Mode {
    parse_mode(crate::env_once::LATE_REPORT_NOTIFY.as_deref())
}

/// 담당(`$1`)이 스레드(`$2`)에서 받은 가장 최근 위임 — 그것이 닫힌 지 `$3` 초 안의 `delegator_close`·`failed` 일 때만 한 줄.
/// (위임 id, 결말, 닫힌 뒤 지난 초, 사람에게 쓴 글인가). `$4` 는 글 본문이 짚은 계정 id 들(글자 — uuid 로 캐스트하지 않는다):
/// 그 안에 사람 계정이 있고 위임자는 없으면 넷째 칸이 참이다.
pub const FIND_SQL: &str = "select t.id, t.outcome, extract(epoch from (now() - t.closed_at))::bigint, \
            (t.lead <> all($4::text[]) \
             and exists (select 1 from account a where a.id::text = any($4::text[]) and a.kind = 'human')) \
       from (select d.id::text as id, d.lead_account_id::text as lead, i.outcome, i.closed_reason, i.closed_at \
               from team_delegation d \
               join team_delegation_item i on i.delegation_id = d.id \
              where d.thread_root_id = $2::uuid and i.delegate_account_id = $1::uuid \
                and d.lead_account_id <> $1::uuid \
              order by d.created_at desc, d.id desc \
              limit 1) t \
      where ((t.outcome = 'closed' and t.closed_reason = 'delegator_close') or t.outcome = 'failed') \
        and t.closed_at >= now() - make_interval(secs => $3)";

/// 그 의무에 대기 중 update 로 싣는다 — 결말을 다시 대 본다(그 사이 바뀌었으면 0 줄).
pub const MARK_SQL: &str = "update team_delegation_item \
        set update_pending_message_id = $3::uuid, update_pending_at = now() \
      where delegation_id = $1::uuid and delegate_account_id = $2::uuid \
        and ((outcome = 'closed' and closed_reason = 'delegator_close') or outcome = 'failed')";

/// 고른 의무 — (위임 id, 결말, 닫힌 뒤 지난 초, 사람에게 쓴 글이라 싣지 않음).
type Hit = (String, String, i64, bool);

/// 결과 글 `message` 가 열린 의무도 보고된 의무도 못 찾았을 때 부른다. 실은 위임 id(그림자면 실었을 위임 id).
/// 넷째 칸이 참이면 싣지 않았다(고르기만 했다).
async fn note_in(
    conn: &mut sqlx::PgConnection,
    mode: Mode,
    author: &str,
    root: &str,
    message: &str,
    mentioned: &[String],
) -> Result<Option<Hit>, sqlx::Error> {
    let found: Option<Hit> = sqlx::query_as(FIND_SQL)
        .bind(author)
        .bind(root)
        .bind(LATE_REPORT_WINDOW_SEC)
        .bind(mentioned)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(hit) = found else { return Ok(None) };
    if hit.3 {
        return Ok(Some(hit));
    }
    if mode == Mode::On {
        let n = sqlx::query(MARK_SQL)
            .bind(&hit.0)
            .bind(author)
            .bind(message)
            .execute(&mut *conn)
            .await?;
        if n.rows_affected() == 0 {
            return Ok(None);
        }
    }
    Ok(Some(hit))
}

/// 늦은 결과 글을 위임자에게 가는 update 길에 싣는다(`on`) 또는 세기만 한다(`shadow`). 꺼져 있으면 아무것도 읽지 않는다.
/// 실었으면(그림자면 실었을 것이면) 그 위임 id. **던지지 않는다** — 글 쓰기 tx 를 깨지 않게 세이브포인트 안에서 돈다.
/// `mentioned` 는 저장되는 본문이 짚은 계정 id 들([`crate::core::mention_parse::mentioned_ids`]) — 사람에게 쓴 글을 가린다.
pub async fn note(
    conn: &mut sqlx::PgConnection,
    mode: Mode,
    author: &str,
    channel: &str,
    root: &str,
    message: &str,
    mentioned: &[String],
) -> Option<String> {
    if mode == Mode::Off {
        return None;
    }
    let run = async {
        let mut sp = conn.begin().await?;
        match note_in(&mut sp, mode, author, root, message, mentioned).await {
            Ok(hit) => {
                sp.commit().await?;
                Ok::<_, sqlx::Error>(hit)
            }
            Err(e) => {
                sp.rollback().await?;
                Err(e)
            }
        }
    };
    match run.await {
        Ok(Some((delegation, outcome, age, true))) => {
            // 사람에게 쓴 글 — 싣지 않았다. 그림자 셈이 「뺀 것」을 따로 볼 수 있게 한 줄만 남긴다.
            super::measure::record(super::measure::Event {
                kind: KIND_LATE_REPORT_SKIPPED,
                account_id: Some(author.to_owned()),
                channel_id: Some(channel.to_owned()),
                thread_root_id: Some(root.to_owned()),
                ref_id: Some(delegation),
                value: Some(age),
                detail: Some(json!({
                    "mode": if mode == Mode::On { "on" } else { "shadow" },
                    "outcome": outcome,
                    "why": WHY_HUMAN_ADDRESSED,
                })),
            });
            None
        }
        Ok(Some((delegation, outcome, age, false))) => {
            // 측정 — 기록만. 글 tx 가 뒤에서 롤백되면 한 번 더 적힐 수 있다(근삿값).
            super::measure::record(super::measure::Event {
                kind: KIND_LATE_REPORT,
                account_id: Some(author.to_owned()),
                channel_id: Some(channel.to_owned()),
                thread_root_id: Some(root.to_owned()),
                ref_id: Some(delegation.clone()),
                value: Some(age),
                detail: Some(json!({
                    "mode": if mode == Mode::On { "on" } else { "shadow" },
                    "outcome": outcome,
                })),
            });
            Some(delegation)
        }
        Ok(None) => None,
        Err(e) => {
            // 값·id 를 남기지 않는다 — 종류만.
            eprintln!(
                "front: late report notify skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_off_unless_named() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("1")), Mode::Off);
        assert_eq!(parse_mode(Some("true")), Mode::Off);
        assert_eq!(parse_mode(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("ON")), Mode::On);
    }

    #[test]
    fn only_delegator_close_and_failed_are_late_targets() {
        // 사람이 멈춘 것(`canceled`)·자동 닫힘(`idle`·`max_age`)·대체(`superseded`)·보고됨(`reported`, 옛 update 길 몫)은 고르지 않는다.
        for sql in [FIND_SQL, MARK_SQL] {
            assert!(sql.contains("closed_reason = 'delegator_close'"), "{sql}");
            assert!(sql.contains("outcome = 'failed'"), "{sql}");
            for other in ["canceled", "idle", "max_age", "superseded", "reported"] {
                assert!(!sql.contains(other), "{other}: {sql}");
            }
        }
        // 싣는 칸은 글 쓰기 풀이 이미 고칠 수 있는 칸뿐이다 — 새 GRANT 가 없다.
        for col in ["update_pending_message_id", "update_pending_at"] {
            assert!(MARK_SQL.contains(&format!("{col} = ")), "{col}");
            assert!(
                crate::core::msg_post::MESSAGE_POST_PRIVILEGES
                    .contains(&(format!("team_delegation_item.{col}").as_str(), "UPDATE")),
                "{col}"
            );
        }
        let set = MARK_SQL.split(" where ").next().unwrap();
        assert_eq!(set.matches(" = ").count(), 2, "{set}");
        // 자기 조각은 뺀다 · 가장 최근 위임 하나만 · 창은 닫힌 때부터.
        assert!(FIND_SQL.contains("d.lead_account_id <> $1::uuid"));
        assert!(FIND_SQL.contains("order by d.created_at desc, d.id desc"));
        assert!(FIND_SQL.contains("limit 1"));
        assert!(FIND_SQL.contains("t.closed_at >= now() - make_interval(secs => $3)"));
    }

    /// N4-7 — 사람에게 쓴 글 판정은 「사람을 짚었고 위임자는 안 짚었다」 하나다. 짚은 id 는 글자로만 견준다(uuid 캐스트 오류가 없게).
    #[test]
    fn human_addressed_reports_are_told_apart_in_the_find() {
        assert!(FIND_SQL.contains("t.lead <> all($4::text[])"));
        assert!(FIND_SQL.contains(
            "exists (select 1 from account a where a.id::text = any($4::text[]) and a.kind = 'human')"
        ));
        assert!(!FIND_SQL.contains("$4::uuid"));
        // 싣는 문장은 그대로다 — 가르기는 고르는 쪽에서만 한다.
        assert!(!MARK_SQL.contains("$4"));
        assert_ne!(KIND_LATE_REPORT, KIND_LATE_REPORT_SKIPPED);
    }
}
