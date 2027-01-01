//! 머지를 「시킨 일」로 본 판정의 기록(**적기만**) — 지금 판정이 답한 뒤 요청 밖에서 읽기만 하고, 두 결과를 나란히 적는다
//! ([`KIND_MERGE_ASKED`]). 지금 판정과 응답은 바꾸지 않는다.
//!
//! - 일·멈춤·시킨 사람·소유자·살아 있는 위임장은 지금 판정과 같은 함수([`reach`])로 본다. 다른 것은 하나다: 위임장의 **머지 줄을 찾지 않고**
//!   아래 둘 가운데 하나가 있는지를 본다.
//!   - `pushed`: 같은 사람이 같은 뿌리 스레드에서 시킨 일이 그 저장소·브랜치에 바로 이 head 를 올렸다(`work_push`, 299).
//!   - `named`: 시킨 사람이 그 스레드에서 일을 시킨 글에 저장소와 PR 번호를 적었다([`names_pr`]).
//! - 포크에서 온 PR 과, 어디서 왔는지 모르는 PR(옛 오퍼레이터는 싣지 않는다)은 닫는다.
//! - 계획 단계 카드의 답으로 담당이 깬 턴은 둘 다 근거로 치지 않는다(`step_answer`). 그 턴이 올린 head 도 `pushed` 로 세지 않는다.
//! - 닫혀도 `pushed`·`named` 는 읽은 만큼 적는다 — 위임장이 없어 닫힌 것 가운데 몇 건이 근거가 있었는지 센다.
//! - 자동화가 시작한 턴에는 일이 없어 닫힌다. 따로 세도록 `automation` 을 적는다.
//! - 기록에는 id 와 갈래만 싣는다 — 저장소·브랜치·글은 싣지 않는다. 읽는 법은 `docs/work-model.md`.
use super::auth_work_shadow::{LEASE_SQL, MergeFacts, Seen, reach, recorded};
use super::merge_approval_peek::repo_scope;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 견줌 하나 — `value` 는 두 판정이 같으면 1·다르면 0(1회 승인으로 지났거나 읽지 못했으면 없음), `ref_id` 는 임대 id.
pub const KIND_MERGE_ASKED: &str = "merge.asked_shadow";

/// [`super::auth_work_shadow::SHADOW_PRIVILEGES`]·위임장 줄 권한에 더해 드는 권한.
pub const ASKED_PRIVILEGES: &[(&str, &str)] = &[("work_push", "SELECT")];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기록을 켠다(프로세스에 한 번).
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 견줌에 쓰는 사실.
#[derive(Debug, Clone)]
pub struct AskedFacts {
    pub merge: MergeFacts,
    pub cause: Option<String>,
    /// PR 의 브랜치와 포크 여부 — 오퍼레이터가 읽었을 때만.
    pub head_ref: Option<String>,
    pub cross_repo: Option<bool>,
}

/// 뿌리 `$1` 의 스레드에서 그 뿌리를 시킨 사람이 시킨 일들이 `$2` 저장소의 `$3` 브랜치에 `$4` head 를 올렸나 / 다른 head 만 올렸나 /
/// 그 묶음 밖의 일이 같은 head 를 올렸나 /
/// 그 묶음 밖의 일이 그 브랜치에 무엇이든 올렸나. 계획 단계 담당으로 깬 턴이 올린 것은 앞의 둘로 세지 않는다.
const PUSHED_SQL: &str = "select \
        coalesce(bool_or(p.ours and not p.step and p.head_sha = $4), false), \
        coalesce(bool_or(p.ours and not p.step and p.head_sha <> $4), false), \
        coalesce(bool_or(not p.ours and p.head_sha = $4), false), \
        coalesce(bool_or(not p.ours), false) \
       from (select w.head_sha, coalesce(w.requester_account_id = r.requester_account_id and w.root_thread_id = r.thread_root_id, false) as ours, \
                    exists (select 1 from secret_turn_lease l join wake k on k.account_id = l.agent_id and k.message_id = l.cause_message_id \
                             where l.id = w.lease_id and k.origin = 'ask_step' and k.state <> 'canceled') as step \
               from auth_work r join work_push w on w.scope = $2 and w.branch = $3 where r.id = $1::uuid) p";

/// 뿌리 `$1` 의 스레드에서 같은 사람이 시킨, 멈추지 않은 일들의 글 — 고치거나 지운 글은 뺀다.
const SOURCES_SQL: &str = "select m.body from auth_work r \
       join auth_work k on k.parent_id is null and k.requester_account_id = r.requester_account_id \
                       and k.thread_root_id = r.thread_root_id and k.canceled_at is null \
       join message m on m.id = k.source_message_id and m.author_id = r.requester_account_id and m.kind = 'user' \
                     and m.deleted_at is null and m.edited_at is null \
      where r.id = $1::uuid";

/// 글에 그 저장소의 그 PR 이 적혔나 — `owner/name#N` 이나 `…github.com/owner/name/pull/N`. 저장소 없는 `#N` 은 치지 않는다.
/// 인용한 줄과 코드 블록 안은 뺀다. **적혔는지만 본다** — 「머지하지 마」도 적힌 것이다.
pub fn names_pr(body: &str, repo: &str, number: i64) -> bool {
    let mut fenced = false;
    let mut text = String::new();
    for line in body.lines() {
        let l = line.trim_start();
        if l.starts_with("```") || l.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced && !l.starts_with('>') {
            text.push_str(line);
            text.push('\n');
        }
    }
    let repo = regex::escape(&repo.trim().to_lowercase());
    let pattern = format!(
        r"(?:^|[^a-z0-9._/-])(?:(?:https?://)?(?:www\.)?github\.com/)?{repo}(?:#|/pull/){number}(?:[^0-9]|$)"
    );
    regex::Regex::new(&pattern).is_ok_and(|re| re.is_match(&text.to_lowercase()))
}

/// 읽은 것.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// 닫은 까닭 — 비면 새 판정은 허락이다.
    pub closed: Option<&'static str>,
    pub seen: Seen,
    /// 이 묶음의 일이 이 head 를 올렸나.
    pub pushed: Option<bool>,
    /// 같은 head 를 이 묶음 밖의 일도 올렸다고 적혔나.
    pub pushed_elsewhere: Option<bool>,
    /// 같은 브랜치에 이 묶음 밖의 일이 올린 기록이 있나(head 는 가리지 않는다).
    pub branch_shared: Option<bool>,
    pub named: Option<bool>,
    pub automation: bool,
}

fn source(f: &AskedFacts) -> &'static str {
    match (&f.head_ref, f.cross_repo) {
        (Some(_), Some(false)) => "same",
        (_, Some(true)) => "fork",
        _ => "unknown",
    }
}

/// 남이 세운 카드의 답으로 계획 단계 담당이 깬 턴인가 — 답한 사람이 이 턴을 콕 집어 시킨 것은 아니라서 근거로 치지 않는다.
fn step_turn(origins: &Option<String>) -> bool {
    origins
        .iter()
        .any(|o| o.split(',').any(|o| o == "ask_step"))
}

/// 새 판정. 읽기만 한다.
pub async fn judge(pool: &PgPool, f: &AskedFacts) -> sqlx::Result<Asked> {
    let mut a = Asked::default();
    let m = &f.merge;
    a.automation = sqlx::query_scalar(super::merge_work_judge::AUTOMATION_SQL)
        .bind(f.cause.as_deref())
        .bind(&m.lease)
        .fetch_one(pool)
        .await?;
    let mut conn = pool.acquire().await?;
    type Row = (Option<String>, Option<String>, Option<bool>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(LEASE_SQL)
        .bind(&m.lease)
        .bind(&m.agent)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((Some(work), origins, _, _)) = row else {
        a.closed = Some("no_work");
        return Ok(a);
    };
    a.seen.origins = origins;
    a.seen.work = Some(work.clone());
    if !recorded(&a.seen.origins) {
        a.closed = Some("unrecorded");
        return Ok(a);
    }
    a.closed = match reach(&mut conn, &work, &m.agent, &mut a.seen).await? {
        Err(c) => Some(c.code()),
        Ok(r) => match r.mandate {
            None => Some("no_mandate"),
            Some(id) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64);
                let live = super::mandate_line_match::still_valid(&mut conn, &id, now).await?;
                (!live).then_some("mandate_idle")
            }
        },
    };
    let (Some(root), Some(scope)) = (a.seen.root.clone(), repo_scope(&m.repo)) else {
        return Ok(a);
    };
    let (ours, other_head, elsewhere, shared): (bool, bool, bool, bool) =
        sqlx::query_as(PUSHED_SQL)
            .bind(&root)
            .bind(&scope)
            .bind(f.head_ref.as_deref())
            .bind(m.head.as_deref())
            .fetch_one(&mut *conn)
            .await?;
    if f.head_ref.is_some() {
        a.pushed = Some(ours);
        a.pushed_elsewhere = Some(elsewhere);
        a.branch_shared = Some(shared);
    }
    let texts: Vec<String> = sqlx::query_scalar(SOURCES_SQL)
        .bind(&root)
        .fetch_all(&mut *conn)
        .await?;
    let named =
        m.pr.is_some_and(|n| texts.iter().any(|t| names_pr(t, &m.repo, n)));
    a.named = Some(named);
    if a.closed.is_none() {
        a.closed = match source(f) {
            "fork" => Some("fork"),
            "unknown" => Some("source_unknown"),
            _ if step_turn(&a.seen.origins) => Some("step_answer"),
            _ if ours || named => None,
            _ if other_head => Some("other_head"),
            _ => Some("not_ours"),
        };
    }
    Ok(a)
}

/// (갈래, 같은가). `new_only` 는 새 판정만 허락, `old_only` 는 지금 판정만 허락. 1회 승인으로 지난 머지는 사람이 카드를 누른 것이라
/// 따로 둔다: `card_spared` 는 새 판정이면 그 카드가 없었을 것, `card_kept` 는 그래도 물었을 것.
pub fn branch(allowed: bool, approval: bool, closed: Option<&str>) -> (&'static str, Option<bool>) {
    match (allowed, closed.is_none()) {
        (_, true) if approval => ("card_spared", None),
        (_, false) if approval => ("card_kept", None),
        (true, true) => ("both_allow", Some(true)),
        (false, false) => ("both_deny", Some(true)),
        (false, true) => ("new_only", Some(false)),
        (true, false) => ("old_only", Some(false)),
    }
}

fn detail(branch: &str, f: &AskedFacts, a: &Asked, ms: u64) -> Value {
    json!({
        "branch": branch,
        "verdict": f.merge.verdict,
        "closed": a.closed,
        "pushed": a.pushed,
        "pushedElsewhere": a.pushed_elsewhere,
        "branchShared": a.branch_shared,
        "named": a.named,
        "source": source(f),
        "automation": a.automation,
        "work": a.seen.work,
        "root": a.seen.root,
        "requester": a.seen.requester,
        "origins": a.seen.origins,
        "mandate": a.seen.mandate,
        "ms": ms,
    })
}

/// 견주고 기록할 한 줄을 만든다. 읽지 못하면 `error` 갈래다.
pub async fn compare(pool: &PgPool, f: AskedFacts) -> super::measure::Event {
    let started = std::time::Instant::now();
    let ((branch, agree), a) = match judge(pool, &f).await {
        Ok(a) => (
            branch(f.merge.verdict == "allowed", f.merge.approval, a.closed),
            a,
        ),
        Err(e) => {
            eprintln!("merge asked shadow skipped ({})", crate::db_trace::kind(&e));
            (("error", None), Asked::default())
        }
    };
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    super::measure::Event {
        kind: KIND_MERGE_ASKED,
        value: agree.map(i64::from),
        detail: Some(detail(branch, &f, &a, ms)),
        account_id: Some(f.merge.agent),
        channel_id: f.merge.channel,
        thread_root_id: f.merge.thread,
        ref_id: Some(f.merge.lease),
    }
}

/// 머지 판정이 난 자리에서 부른다 — 기다리지 않는다. 꺼져 있으면 아무것도 하지 않고, 끝난 임대의 거절은 견주지 않는다.
pub fn note(f: impl FnOnce() -> AskedFacts) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let f = f();
    if f.merge.verdict == "lease_invalid" {
        return;
    }
    rt.spawn(async move { super::measure::record(compare(pool, f).await) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pr_is_named_only_with_its_repo_and_number() {
        let yes = [
            "o/r#12 머지해",
            "O/R#12를 머지",
            "https://github.com/o/r/pull/12",
            "[PR](https://github.com/o/r/pull/12/files) 봐줘",
            "(github.com/o/r/pull/12)",
            "```\nx\n```\no/r#12",
        ];
        let no = [
            "#12 머지해",
            "o/r#123",
            "o/r 12",
            "xo/r#12",
            "z/o/r#12",
            "https://example.com/o/r/pull/12",
            "https://github.com.example.com/o/r/pull/12",
            "https://github.com/o/r/issues/12",
            "> o/r#12",
            "```\no/r#12\n```",
        ];
        for t in yes {
            assert!(names_pr(t, "O/r", 12), "{t}");
        }
        for t in no {
            assert!(!names_pr(t, "o/r", 12), "{t}");
        }
        assert!(!names_pr("oxr/a#1", "o.r/a", 1));
    }

    #[test]
    fn branches_name_who_would_allow() {
        for (allowed, approval, closed, want) in [
            (true, false, None, ("both_allow", Some(true))),
            (false, false, Some("fork"), ("both_deny", Some(true))),
            (false, false, None, ("new_only", Some(false))),
            (true, false, Some("not_ours"), ("old_only", Some(false))),
            (true, true, None, ("card_spared", None)),
            (true, true, Some("not_ours"), ("card_kept", None)),
        ] {
            assert_eq!(branch(allowed, approval, closed), want);
        }
    }
}
