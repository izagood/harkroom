//! MCP `piece.verdict` — 리더가 자기가 넘긴 조각에 수락·재시도·버림을 적는 도구(PX5 배선).
//!
//! - 판정 규칙은 [`crate::core::piece_verdict`] 가 지킨다(넘긴 쪽만·닫힌 조각만·재시도 1번·수락/버림은 끝). 여기서는 인자를 읽고
//!   조각을 찾아 그 함수를 부른다.
//! - 조각은 `workId`(조각 작업 id) 나 `delegationId`(`agent.call` 이 돌려준 값) 가운데 **하나**로 가리킨다. `delegationId` 는
//!   내가 넘긴 위임일 때만 풀리고, 그 위임이 낳은 조각이 여럿이면 `piece_ambiguous` 로 답한다(그때는 `workId`).
//! - 스위치 둘(`HARKROOM_SELF_SPLIT`·`HARKROOM_PIECE_VERDICT`)이 켜져 있고 쓰기 풀에 권한이 있을 때만 `main.rs` 가
//!   [`crate::core::piece_verdict::enable`] 로 연다. 아니면 늘 `piece_verdict_disabled` 다 — DB 를 읽지 않는다.
//! - 남의 조각은 없는 조각과 같은 코드로 답한다(조각 id 가 있는지 알려 주지 않는다).
use super::tools::{err, opt_uuid};
use crate::auth::Account;
use crate::core::piece_verdict::{Decided, Refusal, Verdict, decide_with};
use serde_json::{Value, json};
use sqlx::PgPool;

/// `delegationId` → 조각. `$1` 위임, `$2` 나(넘긴 쪽). 둘까지만 읽어 여럿인지 본다.
pub const PIECES_OF_SQL: &str = "select w.id::text from work w join team_delegation d on d.id = w.delegation_id \
      where d.id = $1::uuid and d.lead_account_id = $2::uuid order by w.created_at, w.id limit 2";

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Work(String),
    Delegation(String),
}

/// 인자 — 모양이 틀리면 `None`(인자 관문이 먼저 거른다). 가리키는 칸이 둘 다 있거나 둘 다 없으면 `Err`.
fn parse(args: &Value) -> Option<Result<(Target, Verdict), ()>> {
    args.as_object()?;
    let verdict = Verdict::parse(args.get("verdict")?.as_str()?)?;
    let work = opt_uuid(args, "workId")?;
    let delegation = opt_uuid(args, "delegationId")?;
    Some(match (work, delegation) {
        (Some(w), None) => Ok((Target::Work(w), verdict)),
        (None, Some(d)) => Ok((Target::Delegation(d), verdict)),
        _ => Err(()),
    })
}

fn refused(r: Refusal) -> String {
    // 남의 조각은 없는 조각과 같게 답한다.
    let r = if r == Refusal::NotLeader {
        Refusal::NotFound
    } else {
        r
    };
    let message = match r {
        Refusal::Disabled => "piece verdicts are not enabled on this server",
        Refusal::ComboUnimplemented => "promote is not available yet — accept, retry or discard",
        Refusal::NotFound | Refusal::NotLeader => "no such piece among the ones you handed off",
        Refusal::NotClosed => "the piece is still open — judge it after it closes",
        Refusal::RetryLimit => "this piece was already retried once — accept or discard it",
        Refusal::AlreadyDecided => "this piece was already accepted or discarded",
    };
    err(r.code(), message)
}

/// MCP `piece.verdict`. 에이전트만. 인자가 틀리면 `None`.
pub async fn answer(read: &PgPool, me: &Account, args: &Value) -> Option<String> {
    answer_with(read, crate::core::piece_verdict::pool(), me, args).await
}

/// [`answer`] 의 몸통 — 쓰기 풀을 인자로 받는다(시험). 풀이 없으면 꺼진 것이다.
pub async fn answer_with(
    read: &PgPool,
    write: Option<&PgPool>,
    me: &Account,
    args: &Value,
) -> Option<String> {
    let parsed = parse(args)?;
    if me.kind != "agent" {
        return Some(err(
            "agent_only",
            "piece.verdict is for agents — only the agent that handed a piece off judges it",
        ));
    }
    let Some(write) = write else {
        return Some(refused(Refusal::Disabled));
    };
    let Ok((target, verdict)) = parsed else {
        return Some(err(
            "bad_request",
            "give exactly one of workId or delegationId",
        ));
    };
    let work = match target {
        Target::Work(w) => w,
        Target::Delegation(d) => {
            let found: Vec<String> = match sqlx::query_scalar(PIECES_OF_SQL)
                .bind(&d)
                .bind(&me.id)
                .fetch_all(read)
                .await
            {
                Ok(v) => v,
                Err(_) => return Some(super::db_retry::unavailable("piece.verdict")),
            };
            match found.as_slice() {
                [] => return Some(refused(Refusal::NotFound)),
                [one] => one.clone(),
                _ => {
                    return Some(err(
                        "piece_ambiguous",
                        "that delegation produced more than one piece — name the piece with workId",
                    ));
                }
            }
        }
    };
    match decide_with(write, true, &me.id, &work, verdict, None).await {
        Ok(Ok(Decided {
            verdict,
            retry_count,
        })) => Some(super::respond::text_result(
            &json!({ "ok": true, "workId": work, "verdict": verdict.as_str(), "retryCount": retry_count })
                .to_string(),
        )),
        Ok(Err(r)) => Some(refused(r)),
        Err(_) => Some(err("internal", "the write failed; it was not retried")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn parse_takes_exactly_one_target() {
        assert_eq!(
            parse(&json!({"workId": U, "verdict": "accept"})),
            Some(Ok((Target::Work(U.into()), Verdict::Accept)))
        );
        assert_eq!(
            parse(&json!({"delegationId": U, "verdict": "retry"})),
            Some(Ok((Target::Delegation(U.into()), Verdict::Retry)))
        );
        assert_eq!(
            parse(&json!({"workId": U, "delegationId": U, "verdict": "discard"})),
            Some(Err(()))
        );
        assert_eq!(parse(&json!({"verdict": "discard"})), Some(Err(())));
        assert_eq!(parse(&json!({"workId": U})), None);
        assert_eq!(parse(&json!({"workId": U, "verdict": "Accept"})), None);
        assert_eq!(parse(&json!({"workId": "x", "verdict": "accept"})), None);
        assert_eq!(parse(&json!(null)), None);
    }

    #[test]
    fn someone_elses_piece_reads_as_missing() {
        assert_eq!(refused(Refusal::NotLeader), refused(Refusal::NotFound));
        assert!(refused(Refusal::NotLeader).contains("piece_not_found"));
        assert!(refused(Refusal::Disabled).contains("piece_verdict_disabled"));
        assert!(refused(Refusal::RetryLimit).contains("retry_limit"));
    }

    #[test]
    fn delegation_lookup_is_scoped_to_the_leader() {
        assert!(PIECES_OF_SQL.contains("d.lead_account_id = $2::uuid"));
        assert!(PIECES_OF_SQL.contains("limit 2"));
        let low = PIECES_OF_SQL.to_lowercase();
        assert!(!low.contains("update ") && !low.contains("insert ") && !low.contains("delete "));
    }
}
