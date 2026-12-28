//! S5.4 통합 — MCP `pr.watch`. TS `mcpPlugin.ts` 의 같은 도구와 `services/prWatch.ts::createWatch`(도구 길, `source: manual`)를 옮긴다:
//! 스위치 → 인자 → 채널 멤버·스레드 머리 → 머지 grant(`repoGrantFor('repo.merge', …, { channelId })`) → 위임 → 계정 잠금 안에서
//! 감시 넣기(같은 키면 만료만 늘림)·구독자 넣기(같은 키면 위임만 채움). 계정당 열린 감시 수 상한(옛 20)은 두지 않는다
//! — 소유자 결정 2026-12-14(단순 숫자 상한 걷기). 감시는 6시간 만료로 끝나고, 폴링은 `pr_watch_due` 가 오래 안 본 것부터 돌린다.
//!
//! - 문장은 전부 TS 정본을 골든(`golden/sql_fragments.json` — `repo_grant_for`·`pr_watch_*`)으로 받아 그대로 쓴다. 저장소 키는 TS
//!   `repoScope` 처럼 trim·소문자로 맞춘 뒤 비교·저장한다(대소문자가 달라도 같은 감시·같은 grant).
//! - **TS 로 넘기는 것**(`None` — 아무것도 쓰지 않았다): zod 가 받지 않을 인자 · `number`
//!   가 `integer` 칸 밖 · 커밋 전 DB 오류(거래째 버려짐). 커밋이 실패하면(쓰였는지 모름) `internal` 로 답한다.
//! - 거절 글자는 TS 와 같다: `{ error: { code, message: "pr watch not created: <code>" } }`. `not_granted` 는 TS 처럼 감사 줄
//!   (`pr.status.denied`, `via: pr.watch`)을 남긴다.
use super::tools::{err, opt_uuid, uuid_arg};
use crate::auth::Account;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::sync::OnceLock;

/// TS `PR_WATCH_TTL_SEC`.
pub const PR_WATCH_TTL_SEC: i32 = 6 * 60 * 60;

/// 쓰기 풀에 이 권한이 다 있을 때만 Rust 가 답한다(`main.rs`). 판정·상한이 읽는 표의 SELECT 도 본다 — 빠지면 거래 안에서 늘
/// 실패해 TS 로만 넘어가므로 처음부터 켜지 않는다. 운영 GRANT: `grant select, insert on pr_watch, pr_watch_subscriber` ·
/// `grant update (expires_at) on pr_watch` · `grant update (delegation_id) on pr_watch_subscriber`(나머지 SELECT·audit_log INSERT 는
/// 앞 묶음에서 이미 받았다).
pub const PR_WATCH_PRIVILEGES: &[(&str, &str)] = &[
    ("pr_watch", "SELECT"),
    ("pr_watch", "INSERT"),
    ("pr_watch.expires_at", "UPDATE"),
    ("pr_watch_subscriber", "SELECT"),
    ("pr_watch_subscriber", "INSERT"),
    ("pr_watch_subscriber.delegation_id", "UPDATE"),
    ("account_grant", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("audit_log", "INSERT"),
];

use crate::core::principal_shadow::WatchTurn;

struct Sql {
    grant: String,
    member: String,
    delegation: String,
    insert: String,
    subscribe: String,
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            grant: frag("repo_grant_for"),
            member: root_visible_sql(&frag("channel_visible_ac_p2uuid")),
            delegation: frag("pr_watch_delegation"),
            // 넣은 행의 `expires_at` 을 ms 로 받는다(node-pg 의 `Date` 처럼 μs 는 버린다) — 문장 자체는 정본 그대로.
            insert: format!(
                "with r as ({}) select r.id::text as id, floor(extract(epoch from r.expires_at) * 1000)::bigint as exp_ms, r.created from r",
                frag("pr_watch_insert")
            ),
            // 방금 넣은 행인가를 받는다 — 문장 자체는 정본 그대로.
            subscribe: format!("{} returning (xmax = 0)", frag("pr_watch_subscribe")),
        }
    })
}

/// 「이 계정이 볼 수 있는 채널의 스레드 머리인가」 — `$1` 채널 · `$2` 계정 · `$3` 스레드 머리. 채널 판정은 글 읽기·쓰기와 같은
/// 정본 조각(`channel_visible_ac_p2uuid`: 공개 standard 채널이거나 멤버)이다. 앞판은 `channel_member` 행만 봤는데, 에이전트는
/// 공개 채널에서 멤버 행 없이 불려 일한다 — 그 스레드에서는 `pr.watch` 가 `forbidden` 이었고 큐 감시도 조용히 걸리지 않았다.
fn root_visible_sql(visible: &str) -> String {
    format!(
        "select 1 from channel ac join message m on m.channel_id = ac.id \
          where ac.id = $1::uuid and m.id = $3::uuid and m.thread_root_id is null and {visible}"
    )
}

#[derive(Debug, PartialEq)]
struct Args {
    /// `repoScope` 로 맞춘 `owner/name`(소문자).
    repo: String,
    number: i32,
    head: String,
    until: &'static str,
    channel: String,
    thread: String,
    delegation: Option<String>,
}

/// zod `^[A-Za-z0-9][A-Za-z0-9._-]{0,99}\/[A-Za-z0-9._-]{1,100}$`.
fn repo_ok(s: &str) -> bool {
    let tail = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-');
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    let (ob, nb) = (owner.as_bytes(), name.as_bytes());
    !ob.is_empty()
        && ob.len() <= 100
        && ob[0].is_ascii_alphanumeric()
        && ob[1..].iter().all(|&c| tail(c))
        && (1..=100).contains(&nb.len())
        && nb.iter().all(|&c| tail(c))
}

/// zod 가 받는 모양만. `number` 는 `integer` 칸이라 i32 밖이면 TS 로(TS 는 넣다가 DB 오류로 던진다).
fn parse(args: &Value) -> Option<Args> {
    let o = args.as_object()?;
    let repo = o.get("repo")?.as_str().filter(|s| repo_ok(s))?;
    let number = o
        .get("number")?
        .as_u64()
        .filter(|n| *n > 0 && *n <= i32::MAX as u64)? as i32;
    let head = o
        .get("head")?
        .as_str()
        .filter(|h| h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))?;
    let until = match o.get("until")?.as_str()? {
        "checks" => "checks",
        "merged" => "merged",
        _ => return None,
    };
    let channel = uuid_arg(args, "channelId")?;
    let thread = uuid_arg(args, "threadRootId")?;
    let delegation = opt_uuid(args, "delegationId")?;
    Some(Args {
        repo: repo.trim().to_lowercase(),
        number,
        head: head.to_owned(),
        until,
        channel: channel.to_owned(),
        thread: thread.to_owned(),
        delegation,
    })
}

fn denied(code: &str) -> String {
    err(code, &format!("pr watch not created: {code}"))
}

/// TS `orgScopeOf` — `repo:<owner>/*`.
fn scopes(repo: &str) -> (String, String) {
    let scope = format!("repo:{repo}");
    let owner = repo.split_once('/').map_or(repo, |(o, _)| o);
    (scope, format!("repo:{owner}/*"))
}

enum Pre {
    Go,
    Refuse(String),
}

/// 쓰기 전 판정(멤버 → grant → 위임). 시킨 사람별로 가르면 이 턴(`cause`)을 시킨 사람의 허가만 본다. DB 오류는 `Err` — 호출부가 TS 로 넘긴다.
async fn pre_checks(
    pool: &PgPool,
    me: &str,
    a: &Args,
    cause: Option<&str>,
) -> Result<Pre, sqlx::Error> {
    let s = sql();
    let member = sqlx::query(s.member.as_str())
        .bind(&a.channel)
        .bind(me)
        .bind(&a.thread)
        .fetch_optional(pool)
        .await?;
    if member.is_none() {
        return Ok(Pre::Refuse(denied("forbidden")));
    }
    let (scope, org) = scopes(&a.repo);
    use crate::core::{grant_key, readiness::Gate};
    let key = grant_key::gate(me);
    let keyed = key == Gate::Open;
    let mut q = sqlx::query(grant_key::merge_read(me, s.grant.as_str(), keyed))
        .bind(me)
        .bind(vec![scope.clone(), org])
        .bind(&scope)
        .bind(&a.channel)
        .bind("repo.merge");
    if keyed {
        q = q.bind(grant_key::turn_principal(pool, grant_key::Kind::Merge, me, cause, None).await?);
    }
    // 가를 준비가 끝나지 않았으면 허가가 없는 것이다.
    let granted = key != Gate::Waiting && q.fetch_optional(pool).await?.is_some();
    if !granted {
        crate::write::record_audit(
            pool,
            crate::write::AuditEntry {
                action: "pr.status.denied",
                actor_id: Some(me),
                actor_handle: None,
                target: Some(&scope),
                ip: None,
                detail: json!({ "number": a.number, "code": "not_granted", "via": "pr.watch" }),
            },
        )
        .await;
        return Ok(Pre::Refuse(denied("not_granted")));
    }
    if let Some(d) = &a.delegation {
        let held = sqlx::query(s.delegation.as_str())
            .bind(d)
            .bind(&a.thread)
            .bind(me)
            .fetch_optional(pool)
            .await?;
        if held.is_none() {
            return Ok(Pre::Refuse(denied("delegation_not_found")));
        }
    }
    Ok(Pre::Go)
}

/// 커밋만 남은 쓰기.
struct Written<'c> {
    tx: sqlx::Transaction<'c, sqlx::Postgres>,
    id: String,
    created: bool,
    exp_ms: i64,
}

/// 감시 → 구독자. 커밋은 호출부가 한다 — 그 전 오류는 거래째 버려진다(아무것도 안 쓰임).
async fn write<'c>(
    pool: &'c PgPool,
    me: &str,
    a: &Args,
    source: &str,
    turn: Option<WatchTurn<'_>>,
) -> Result<Written<'c>, sqlx::Error> {
    let s = sql();
    let mut tx = pool.begin().await?;
    let w = sqlx::query(s.insert.as_str())
        .bind(&a.repo)
        .bind(a.number)
        .bind(&a.head)
        .bind(a.until)
        .bind(PR_WATCH_TTL_SEC)
        .fetch_one(&mut *tx)
        .await?;
    let id: String = w.try_get("id")?;
    let exp_ms: i64 = w.try_get("exp_ms")?;
    let created: bool = w.try_get("created")?;
    let fresh: bool = sqlx::query_scalar(s.subscribe.as_str())
        .bind(&id)
        .bind(me)
        .bind(&a.channel)
        .bind(&a.thread)
        .bind(a.delegation.as_deref())
        .bind(source)
        .fetch_one(&mut *tx)
        .await?;
    // 시킨 사람 잇기 — 감시 줄은 이 턴이 끝난 뒤에 서므로 지금 구독에 적어 둔다. 실패해도 감시는 걸린다(저장점).
    crate::core::principal_shadow::stamp_watch(&mut tx, &id, me, &a.thread, turn, fresh).await;
    // 권한용 일 — 건 사람별로 적는다. 있던 구독에 이 턴의 몫을 못 적으면 앞사람의 일에 얹히므로 거래째 되돌린다(앞 감시는 그대로 산다).
    let armed = crate::core::wake_origin::arm_watch(&mut tx, &id, me, &a.thread, turn, fresh).await;
    if !armed && !fresh {
        return Err(sqlx::Error::Protocol("pr watch work not recorded".into()));
    }
    Ok(Written {
        tx,
        id,
        created,
        exp_ms,
    })
}

/// `pr.watch` 하나의 답. `None` 이면 TS 가 답한다. `cause` 는 오퍼레이터가 실은 이 턴의 원인 글이다(시킨 사람을 읽는 데만 쓴다).
pub async fn answer(
    pool: &PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    let a = parse(args)?;
    match pre_checks(pool, &me.id, &a, cause).await.ok()? {
        Pre::Refuse(r) => return Some(r),
        Pre::Go => {}
    }
    let Written {
        tx,
        id,
        created,
        exp_ms,
    } = write(pool, &me.id, &a, "manual", cause.map(WatchTurn::Cause))
        .await
        .ok()?;
    // 커밋이 실패하면 쓰였는지 모른다 — TS 로 넘기지 않는다(넘기면 두 번 걸 수 있다).
    if tx.commit().await.is_err() {
        return Some(err("internal", "the write failed; it was not retried"));
    }
    Some(super::respond::text_result(&answer_text(
        &id,
        created,
        &crate::core::msg_post::iso_ms(exp_ms),
    )))
}

/// TS `autoWatchOnQueued` — 머지 래퍼가 `queued` 를 보고했을 때 머지한 에이전트 이름으로 그 머지 스레드에 `until: merged` 감시를
/// 건다(`source: merge_queue`). 스위치 판정은 호출부(`merge_checks`)가 한다. TS `createWatch(…, { skipGrant: true })` 처럼 grant 는
/// 다시 보지 않는다(방금 N1 관문이 봤다) — 모양(저장소·head·번호)과 채널 멤버·스레드 머리만 본다.
/// `Ok(Ok(id))` 면 감시를 걸었다, `Ok(Err(code))` 면 아무것도 안 쓴 갈래(`bad_request`·`forbidden`)다 — 호출부가 그
/// 코드를 감사 줄로 남긴다(앞판은 조용히 버려 감시가 안 걸린 것을 알 길이 없었다). 오류도 호출부가 삼킨다(실패해도 보고는 남는다).
#[allow(clippy::too_many_arguments)]
pub async fn auto_watch_on_queued(
    pool: &PgPool,
    agent: &str,
    repo: &str,
    number: i64,
    head: &str,
    channel: &str,
    thread: &str,
    lease: Option<&str>,
) -> Result<Result<String, &'static str>, sqlx::Error> {
    let repo = repo.trim().to_lowercase();
    let head_ok = head.len() == 40 && head.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    let Ok(number) = i32::try_from(number) else {
        return Ok(Err("bad_request"));
    };
    if !repo_ok(&repo) || !head_ok || number <= 0 {
        return Ok(Err("bad_request"));
    }
    let a = Args {
        repo,
        number,
        head: head.to_owned(),
        until: "merged",
        channel: channel.to_owned(),
        thread: thread.to_owned(),
        delegation: None,
    };
    let member = sqlx::query(sql().member.as_str())
        .bind(&a.channel)
        .bind(agent)
        .bind(&a.thread)
        .fetch_optional(pool)
        .await?;
    if member.is_none() {
        return Ok(Err("forbidden"));
    }
    let Written { tx, id, .. } =
        write(pool, agent, &a, "merge_queue", lease.map(WatchTurn::Lease)).await?;
    tx.commit().await?;
    Ok(Ok(id))
}

/// TS `jsonResult({ watchId, created, expiresAt })` 와 **키 순서까지** 같은 글자. 이 크레이트의 serde_json 은
/// `preserve_order` 가 없어 `json!` 이 키를 가나다순으로 늘어놓는다(대조 시험이 글자로 비교해 갈렸다).
fn answer_text(id: &str, created: bool, expires_at: &str) -> String {
    format!(
        "{{\"watchId\":{},\"created\":{created},\"expiresAt\":{}}}",
        Value::from(id),
        Value::from(expires_at)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_check_reads_channel_visibility_not_only_membership() {
        let q = sql().member.as_str();
        // 공개 standard 채널이면 멤버 행이 없어도 통과한다 — 멤버 행만 보던 앞판의 조인이 남아 있으면 안 된다.
        assert!(q.contains("ac.kind = 'standard' and ac.visibility = 'public'"));
        assert!(q.contains("cm_vis.account_id = $2::uuid"));
        assert!(!q.contains("from channel_member cm join"));
        // 스레드 머리여야 하고 그 채널의 글이어야 한다.
        assert!(q.contains("m.channel_id = ac.id"));
        assert!(q.contains("ac.id = $1::uuid and m.id = $3::uuid and m.thread_root_id is null"));
    }

    #[test]
    fn answer_keeps_ts_key_order() {
        assert_eq!(
            answer_text("u-1", true, "2026-01-01T00:00:00.000Z"),
            r#"{"watchId":"u-1","created":true,"expiresAt":"2026-01-01T00:00:00.000Z"}"#
        );
    }

    fn ok() -> Value {
        json!({
            "repo": "IzaGood/Harkroom",
            "number": 2353,
            "head": "71c117108b064ac51d6d1c6d20138c21794a367f",
            "until": "checks",
            "channelId": "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f70",
            "threadRootId": "4e8d1f20-9a3b-4c5e-8f12-7a6b5c4d3e21",
        })
    }

    #[test]
    fn parses_like_zod_and_normalises_repo() {
        let a = parse(&ok()).unwrap();
        assert_eq!(a.repo, "izagood/harkroom");
        assert_eq!(a.number, 2353);
        assert_eq!(a.delegation, None);
        let mut d = ok();
        d["delegationId"] = json!("4e8d1f20-9a3b-4c5e-8f12-7a6b5c4d3e21");
        d["extra"] = json!(1);
        assert!(parse(&d).unwrap().delegation.is_some());
    }

    #[test]
    fn hands_bad_shapes_to_ts() {
        for (k, v) in [
            ("repo", json!("-x/y")),
            ("repo", json!("a/b/c")),
            ("number", json!(0)),
            ("number", json!(-1)),
            ("number", json!(1.5)),
            ("number", json!(2_147_483_648u64)),
            ("head", json!("71C117108B064AC51D6D1C6D20138C21794A367F")),
            ("head", json!("71c1171")),
            ("until", json!("closed")),
            ("channelId", json!("nope")),
            ("threadRootId", Value::Null),
            ("delegationId", Value::Null),
        ] {
            let mut a = ok();
            a[k] = v.clone();
            assert!(parse(&a).is_none(), "{k}={v}");
        }
        for k in [
            "repo",
            "number",
            "head",
            "until",
            "channelId",
            "threadRootId",
        ] {
            let mut a = ok();
            a.as_object_mut().unwrap().remove(k);
            assert!(parse(&a).is_none(), "missing {k}");
        }
    }

    #[test]
    fn org_scope_like_ts() {
        assert_eq!(
            scopes("izagood/harkroom"),
            ("repo:izagood/harkroom".into(), "repo:izagood/*".into())
        );
    }

    #[test]
    fn denial_text_matches_ts() {
        let r = denied("forbidden");
        assert!(r.contains(r#"\"code\":\"forbidden\""#), "{r}");
        assert!(r.contains("pr watch not created: forbidden"));
    }

    #[test]
    fn golden_fragments_load() {
        let s = sql();
        assert!(s.grant.contains("capability = $5::text"));
        assert!(s.insert.starts_with("with r as (insert into pr_watch"));
        assert!(
            s.subscribe
                .contains("on conflict (watch_id, account_id, thread_root_id)")
        );
    }
}
