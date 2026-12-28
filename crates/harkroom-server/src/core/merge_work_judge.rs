//! 머지 판정이 보는 위임장 — 턴 임대에 적힌 권한용 일의 **뿌리**가 선 스레드의, 지금 살아 있는 위임장(소유자 결정 2026-12-25·27).
//!
//! - 일이 없거나, 모르거나, 멈췄거나, 뿌리의 위임장이 끝났으면 닫는다([`Closed`]). 다른 판정으로 이어 보지 않는다. 읽기·쓰기 실패도 닫는다.
//! - 판정과 줄 쓰기는 **한 트랜잭션**이다: 위임장을 잠그고(`for share`) 다시 본 뒤 줄을 센다. 끝내기·줄 빼기가 먼저 커밋했으면 닫힌다.
//! - 이 PR·이 head 만의 1회 승인은 이 판정보다 먼저 보고, 일과 무관하게 남는다(`merge_checks`).
//! - 감사에는 뿌리·사슬·쓴 줄과, 턴을 깨운 글, 턴이 선 뒤 다른 사람의 글이 왔는지를 적는다([`Judged::audit`]).
//! - [`enable`] 이 권한 카드([`super::card_work`])도 함께 켠다 — 카드가 말하는 범위와 판정이 갈라지지 않는다.
use super::auth_work_shadow::{Closed, LEASE_SQL, OTHERS_SQL, Seen, has, reach, recorded};
use super::mandate_line_match::{ConsumedLine, MergeAction, consume_line_on};
use super::mandate_line_write::LOCK_MANDATE_SHARE;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};

/// 판정이 더 쓰는 권한 — 위임장 잠금(`for share`)은 그 표의 칸 하나라도 UPDATE 가 있어야 하고, 이 칸은 임대 발급이 이미 쓴다.
/// 읽기는 [`super::auth_work_shadow::SHADOW_PRIVILEGES`]·[`super::wake_origin::AUTH_WORK_PRIVILEGES`], 줄은
/// [`super::mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES`]·[`super::mandate_line_match::MERGE_CHECKS_ENFORCE_PRIVILEGES`] 다.
pub const JUDGE_PRIVILEGES: &[(&str, &str)] = &[("mandate.last_activity_at", "UPDATE")];

static ON: AtomicBool = AtomicBool::new(false);

/// 머지 판정을 일로 바꾼다(프로세스에 한 번, 끄는 길은 없다). `pool` 은 머지 판정이 쓰는 풀이다.
pub fn enable(pool: PgPool) {
    ON.store(true, Ordering::Release);
    super::card_work::enable_merge(pool);
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// 일 `$1` 에서 뿌리까지 — (일, 담당, 담당의 지금 소유자), 아래부터.
const CHAIN_LIST_SQL: &str = "with recursive up as (\
       select k.id, k.parent_id, k.assignee_account_id, 1 as n from auth_work k where k.id = $1::uuid \
       union all \
       select p.id, p.parent_id, p.assignee_account_id, up.n + 1 from up join auth_work p on p.id = up.parent_id where up.n < 64) \
     select up.id::text, up.assignee_account_id::text, g.owner_account_id::text \
       from up left join agent_config g on g.account_id = up.assignee_account_id order by up.n";

/// 턴을 깨운 글의 글쓴이.
const WAKER_SQL: &str = "select author_id::text from message where id = $1::uuid";

/// 깨운 글 `$1` 이나 임대 `$2` 의 스레드 머리가 자동화 글인가 — 그런 턴에는 일이 없거나 위임장을 세울 수 없다.
pub(crate) const AUTOMATION_SQL: &str = "select exists (select 1 from message m where m.meta ? 'automation' \
       and m.id in ($1::uuid, (select l.thread_root_id from secret_turn_lease l where l.id = $2::uuid)))";

/// 판정 하나.
#[derive(Debug, Default)]
pub struct Judged {
    /// 쓴 줄 — 있으면 허락이다.
    pub line: Option<ConsumedLine>,
    /// 닫은 까닭([`Closed::code`]). 읽거나 쓰지 못했으면 `error`.
    pub closed: Option<&'static str>,
    pub seen: Seen,
    chain: Vec<(String, Option<String>, Option<String>)>,
    waker: Option<String>,
    automation: bool,
}

impl Judged {
    /// 머지 감사(`repo.merge.checked`·`repo.merge.denied`)의 `work` 칸.
    pub fn audit(&self, cause: Option<&str>) -> Value {
        let chain: Vec<Value> = self
            .chain
            .iter()
            .map(|(w, a, o)| json!({ "work": w, "agentId": a, "ownerId": o }))
            .collect();
        json!({
            "closed": self.closed,
            "id": self.seen.work,
            "root": self.seen.root,
            "requester": self.seen.requester,
            "chain": chain,
            "mandateId": self.seen.mandate,
            "lineId": self.line.as_ref().map(|l| l.id.as_str()),
            // 줄에 에이전트가 적혀 있나 — 거짓이면 그 일을 맡은 에이전트 모두가 쓰는 줄이다.
            "lineNamed": self.seen.line_named,
            "origins": self.seen.origins,
            "news": has(&self.seen.origins, "delegation_update"),
            "wokenBy": { "messageId": cause, "authorId": self.waker },
            "othersSpoke": self.seen.others_spoke,
            "automation": self.automation,
        })
    }
}

/// 임대 `lease` 로 도는 `agent` 의 머지를 판정하고, 허락이면 줄을 쓴다. 실패도 닫힌 판정으로 돌려준다.
pub async fn judge(
    pool: &PgPool,
    agent: &str,
    lease: &str,
    cause: Option<&str>,
    action: &MergeAction<'_>,
    now_ms: i64,
) -> Judged {
    let mut j = Judged::default();
    match decide(pool, agent, lease, action, now_ms, &mut j.seen).await {
        Ok(Ok(line)) => j.line = Some(line),
        Ok(Err(c)) => j.closed = Some(c.code()),
        Err(e) => {
            eprintln!("merge work: not judged ({})", crate::db_trace::kind(&e));
            j.closed = Some("error");
        }
    }
    // 감사에만 쓰는 사실이다 — 못 읽으면 비우고 판정은 그대로 둔다.
    if let Err(e) = facts(pool, lease, cause, &mut j).await {
        eprintln!("merge work: facts not read ({})", crate::db_trace::kind(&e));
    }
    j
}

async fn decide(
    pool: &PgPool,
    agent: &str,
    lease: &str,
    action: &MergeAction<'_>,
    now_ms: i64,
    seen: &mut Seen,
) -> sqlx::Result<Result<ConsumedLine, Closed>> {
    let mut tx = pool.begin().await?;
    type Row = (Option<String>, Option<String>, Option<bool>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(LEASE_SQL)
        .bind(lease)
        .bind(agent)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((work, origins, _, _)) = row else {
        return Ok(Err(Closed::NoWork));
    };
    seen.origins = origins;
    let Some(work) = work else {
        return Ok(Err(Closed::NoWork));
    };
    seen.work = Some(work.clone());
    if !recorded(&seen.origins) {
        return Ok(Err(Closed::Unrecorded));
    }
    let first = match reach(&mut tx, &work, agent, seen).await? {
        Ok(r) => r,
        Err(c) => return Ok(Err(c)),
    };
    let Some(mandate) = first.mandate.clone() else {
        return Ok(Err(Closed::NoMandate));
    };
    sqlx::query(LOCK_MANDATE_SHARE)
        .bind(&mandate)
        .execute(&mut *tx)
        .await?;
    // 잠근 뒤 다시 본다 — 앞의 읽기와 잠금 사이에 끝났거나 멈췄으면 닫는다.
    match reach(&mut tx, &work, agent, seen).await? {
        Ok(r) if r == first => {}
        Ok(_) => return Ok(Err(Closed::Broken)),
        Err(c) => return Ok(Err(c)),
    }
    let Some((line, named)) =
        consume_line_on(&mut tx, &mandate, agent, lease, action, now_ms).await?
    else {
        return Ok(Err(Closed::NoLine));
    };
    tx.commit().await?;
    seen.line = Some(line.id.clone());
    seen.line_named = Some(named);
    Ok(Ok(line))
}

async fn facts(
    pool: &PgPool,
    lease: &str,
    cause: Option<&str>,
    j: &mut Judged,
) -> sqlx::Result<()> {
    j.seen.others_spoke = sqlx::query_scalar::<_, Option<bool>>(OTHERS_SQL)
        .bind(lease)
        .bind(j.seen.requester.as_deref().unwrap_or(""))
        .fetch_optional(pool)
        .await?
        .flatten();
    if let Some(work) = &j.seen.work {
        j.chain = sqlx::query_as(CHAIN_LIST_SQL)
            .bind(work)
            .fetch_all(pool)
            .await?;
    }
    j.waker = sqlx::query_scalar(WAKER_SQL)
        .bind(cause)
        .fetch_optional(pool)
        .await?;
    j.automation = sqlx::query_scalar(AUTOMATION_SQL)
        .bind(cause)
        .bind(lease)
        .fetch_one(pool)
        .await?;
    Ok(())
}
