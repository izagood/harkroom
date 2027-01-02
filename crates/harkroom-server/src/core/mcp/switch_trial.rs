//! MCP `switch.trial` — 스위치 시험을 연다(SW3, [`crate::core::switch_trial`]).
//!
//! - 인자: `key`(스위치 이름), `value`(시험할 값), `accountId`(시험 계정), `threadRootId`(결과 줄이 설 스레드).
//! - 에이전트만, 그 가운데 배포가 정한 여는 이 목록([`crate::core::switch_trial::OPENERS_ENV`])에 있는 계정만. 루트·가시성은
//!   계획판 도구와 같은 관문([`super::plan_write::gate`]).
//! - 이 도구가 쓰는 것은 시험 행과 **시험 범위 줄**뿐이다 — 전체 값은 서버 판정 루프만 쓴다. 장치가 꺼져 있거나
//!   ([`crate::core::switch_trial::DEVICE_ENV`]) 그 (키, 값)의 통과 조건이 코드에 없거나 시험 계정이 배포의 목록에 없으면 거절한다.
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::switch_trial::{self as trial, Refusal};
use crate::core::switches;
use serde_json::{Value, json};
use sqlx::PgPool;

/// 인자 — (키, 값, 시험 계정, 스레드 뿌리).
pub type Args = (String, String, String, String);

fn parse(args: &Value) -> Result<Args, (&'static str, String)> {
    let o = args
        .as_object()
        .ok_or(("invalid_request", "arguments must be an object".to_string()))?;
    let text = |name: &str, max: usize| match o.get(name) {
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= max => Ok(s.trim().to_owned()),
        _ => Err((
            "invalid_request",
            format!("{name} must be a non-empty string of at most {max} bytes"),
        )),
    };
    let uuid = |name: &str| match o.get(name) {
        Some(Value::String(s)) if crate::core::channels::is_uuid(s) => Ok(s.to_ascii_lowercase()),
        _ => Err(("invalid_request", format!("{name} must be a uuid"))),
    };
    Ok((
        text("key", 90)?,
        text("value", 64)?,
        uuid("accountId")?,
        uuid("threadRootId")?,
    ))
}

/// 거절 한 줄(순수) — 코드와 사람이 읽을 까닭.
pub fn refusal_text(r: Refusal) -> &'static str {
    match r {
        Refusal::TrialOff => "switch trials are off on this server",
        Refusal::UnknownSwitch => "that key is not in the switch registry",
        Refusal::BadValue => "that switch does not take this value",
        Refusal::NoSpec => "no pass criteria are registered for this switch and value",
        Refusal::AlreadySet => "the switch already has this value",
        Refusal::NotOpener => "this account may not open switch trials on this server",
        Refusal::NotTrialAccount => "that account is not one of this server's trial accounts",
        Refusal::SelfTrial => "the trial account must differ from the account that opens the trial",
        Refusal::NotAgent => "the trial account is not an agent",
        Refusal::TrialOpen => "a trial for this switch is already open",
        Refusal::TooManyTrials => "this switch was tried too many times in the last 24 hours",
        Refusal::CardManaged => {
            "this switch is changed by a person's card here (switch.change), not by a trial"
        }
    }
}

pub async fn answer(
    read: &PgPool,
    write_pool: Option<&PgPool>,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    let (key, value, account, root) = match parse(args) {
        Ok(p) => p,
        Err((code, m)) => return Some(err(code, &m)),
    };
    if me.kind != "agent" {
        return Some(err("agents_only", "switch.trial is called by agents"));
    }
    let channel = match super::plan_write::gate(read, me, &root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    let refuse = |r: Refusal| Some(err(r.code(), refusal_text(r)));
    let (sw, target, spec) = match trial::precheck(
        trial::device(),
        trial::SPECS,
        &key,
        &value,
        &account,
        &me.id,
        switches::read,
    ) {
        Ok(p) => p,
        Err(r) => return refuse(r),
    };
    let Some(w) = write_pool else {
        return Some(err(
            "unavailable",
            "switch trials are not writable on this server (missing grants)",
        ));
    };
    Some(
        match trial::open(
            w, sw, target, spec, &account, &me.id, &channel, &root, cause,
        )
        .await {
            Err(_) => err("internal", "the write failed; it was not retried"),
            Ok(Err(r)) => return refuse(r),
            Ok(Ok(o)) => text_result(
                &json!({ "ok": true, "trialId": o.id, "key": sw.key, "value": target,
                         "accountId": account, "deadlineAt": o.deadline_at,
                         "grade": match sw.grade { switches::Grade::Auto => "auto", switches::Grade::Card => "card", switches::Grade::CardOnly => "card_only" },
                         "criteria": spec.criteria.iter().map(|c| json!({ "name": c.name, "need": c.min })).collect::<Vec<_>>(),
                         "script": spec.script })
                .to_string(),
            ),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_checks_every_argument() {
        let acc = "11111111-1111-4111-8111-111111111111";
        let root = "22222222-2222-4222-8222-222222222222";
        let ok = json!({ "key": " HARKROOM_WAIT_BASIS ", "value": "on", "accountId": acc.to_uppercase(), "threadRootId": root });
        assert_eq!(
            parse(&ok),
            Ok((
                "HARKROOM_WAIT_BASIS".to_owned(),
                "on".to_owned(),
                acc.to_owned(),
                root.to_owned()
            ))
        );
        for bad in [
            json!({ "key": "", "value": "on", "accountId": acc, "threadRootId": root }),
            json!({ "key": "K", "value": "x".repeat(65), "accountId": acc, "threadRootId": root }),
            json!({ "key": "K", "value": "on", "accountId": "me", "threadRootId": root }),
            json!({ "key": "K", "value": "on", "accountId": acc }),
            json!("x"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_refusal_has_a_code_and_a_reason() {
        for r in [
            Refusal::TrialOff,
            Refusal::UnknownSwitch,
            Refusal::BadValue,
            Refusal::NoSpec,
            Refusal::AlreadySet,
            Refusal::NotOpener,
            Refusal::NotTrialAccount,
            Refusal::SelfTrial,
            Refusal::NotAgent,
            Refusal::TrialOpen,
            Refusal::TooManyTrials,
            Refusal::CardManaged,
        ] {
            assert!(!r.code().is_empty() && !refusal_text(r).is_empty());
        }
    }
}
