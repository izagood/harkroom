//! PR 과 위임을 잇는 기록(마이그레이션 308) — 스위치 `HARKROOM_PR_LINK`(기본 꺼짐). **적기만** 한다: 깨움·글·허락은 이 기록을 읽지 않는다.
//!
//! - 잇는 근거는 push 기록([`super::work_push`])뿐이다. push 한 에이전트가 **받은** 위임을 서버가 찾아 적고([`pushed`]), 그 head 가 어떤 PR 의
//!   head 로 보이면 그 PR 을 위임에 잇는다([`seen`]). 남의 PR 을 지켜보거나 머지한 것만으로는 이어지지 않는다.
//! - PR 번호를 아는 길 셋: 손으로 건 감시의 보고([`super::pr_watch_status`]) · 머지 보고([`super::merge_checks`]) · 오퍼레이터가 브랜치로
//!   찾은 답(`POST /agent/pushes/{id}/pr`). 셋째는 `due` 응답의 `pushes` 칸을 아는 오퍼레이터만 한다.
//! - 이은 PR 은 감시(`pr_watch`)와 따로 계속 읽는다: `due` 에 같은 꼴로 실어 보내고 같은 보고 길로 받는다. 기한이 없고 새 커밋에도 이어지며
//!   머지되거나 닫힐 때만 끝난다. **줄도 깨움도 남기지 않는다** — 손으로 건 감시의 6시간 기한과 줄은 전과 같다.
//! - 같은 PR 에 내 열린 감시가 있으면 따로 내주지 않는다(그 보고가 여기로도 온다). 오래 안 바뀐 PR 은 드물게 읽는다([`EVERY`]).
//! - 저장소 읽기는 감시와 같은 머지 허가를 내줄 때와 받을 때 본다.
//! - 실패는 로그 한 줄(오류 종류만)로 삼킨다. push·머지·감시 보고는 그대로 된다.
use super::grant_reads::through_operator;
use super::merge_approval_peek::positive_int;
use super::msg_read::is_uuid;
use super::pr_watch_status::{Status, checks_state, repo_readable};
use super::work_push::PushBody;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 기록이 쓰는 권한(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("delegation_push", "SELECT"),
    ("delegation_push", "INSERT"),
    ("delegation_push.looked_at", "UPDATE"),
    ("delegation_push.looks", "UPDATE"),
    ("delegation_pr", "SELECT"),
    ("delegation_pr", "INSERT"),
    ("delegation_pr.state", "UPDATE"),
    ("delegation_pr.head_sha", "UPDATE"),
    ("delegation_pr.checks", "UPDATE"),
    ("delegation_pr.changed_at", "UPDATE"),
    ("delegation_pr.polled_at", "UPDATE"),
    ("delegation_pr.ended_at", "UPDATE"),
    ("work_push", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("message", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("report_duty", "SELECT"),
    ("report_news", "SELECT"),
    ("report_news", "INSERT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// 지금 적는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    ready() && super::switches::read(&super::switches::PR_LINK) == "on"
}

/// 임대 `$1` 이 `$2` 저장소의 `$3` 브랜치에 올린 `$4` 의 위임을 적는다. push 한 에이전트가 담당인 위임만 본다. GitHub 이 말한 올린 시각이
/// 임대보다 이르면 이 턴이 올린 것이 아니라 잇지 않는다.
const PUSHED_SQL: &str = "insert into delegation_push (push_id, delegation_id, via) \
     select p.id, c.id, c.via \
       from work_push p join secret_turn_lease l on l.id = p.lease_id \
       cross join lateral (select x.id, x.via from ( \
             select d.id, 'lease' as via, 1 as rank, d.created_at from team_delegation d where d.id = l.delegation_id \
             union all \
             select d.id, 'cause', 2, d.created_at from team_delegation d where d.message_id = l.cause_message_id \
             union all \
             select q.delegation_id, 'branch', 3, w.pushed_at from delegation_push q join work_push w on w.id = q.push_id \
              where w.agent_account_id = p.agent_account_id and w.scope = p.scope and w.branch = p.branch \
             union all \
             select (array_agg(d.id))[1], 'thread', 4, max(d.created_at) \
               from message m join team_delegation d on d.thread_root_id = coalesce(m.thread_root_id, m.id) \
               join team_delegation_item o on o.delegation_id = d.id and o.delegate_account_id = p.agent_account_id and o.outcome is null \
              where m.id = l.cause_message_id having count(*) = 1) x \
          where exists (select 1 from team_delegation_item i where i.delegation_id = x.id and i.delegate_account_id = p.agent_account_id) \
          order by x.rank, x.created_at desc limit 1) c \
      where p.lease_id = $1::uuid and p.scope = $2 and p.branch = $3 and p.head_sha = $4 \
        and (p.remote_at is null or p.remote_at >= l.created_at) \
     on conflict (push_id) do nothing";

/// `$1` 저장소에서 `$3` head 를 올린 위임들에 PR `$2` 를 잇는다. `$4` 가 있으면 그 push 하나만.
const LINK_SQL: &str = "insert into delegation_pr (delegation_id, scope, number, branch, agent_account_id, requester_account_id, head_sha) \
     select distinct on (q.delegation_id) q.delegation_id, w.scope, $2, w.branch, w.agent_account_id, w.requester_account_id, w.head_sha \
       from work_push w join delegation_push q on q.push_id = w.id \
      where w.scope = $1 and w.head_sha = $3 and ($4::uuid is null or w.id = $4::uuid) \
      order by q.delegation_id, w.pushed_at desc \
     on conflict on constraint delegation_pr_once do nothing";

/// 본 값을 적는다. 머지된 PR 은 더 바뀌지 않는다. `$5` 가 null 이면(머지 보고) 체크는 그대로 둔다.
const OBSERVE_SQL: &str = "update delegation_pr set state = $4, head_sha = $3, checks = coalesce($5, checks), changed_at = now(), \
            ended_at = case when $4 = 'open' then null else coalesce(ended_at, now()) end \
      where scope = $1 and number = $2 and state <> 'merged' \
        and (state, head_sha, checks) is distinct from ($4, $3, coalesce($5, checks))";

/// PR 의 지금 값에서 나는 소식 — 보고 의무가 있는 위임마다, 같은 소식은 한 번.
const NEWS_SQL: &str = "insert into report_news (delegation_id, kind, subject) \
     select p.delegation_id, k.kind, substr(p.scope, 6) || '#' || p.number || case when k.kind = 'pr_ci_failed' then '@' || p.head_sha else '' end \
       from delegation_pr p join report_duty r on r.delegation_id = p.delegation_id \
       cross join lateral (values ('pr_ci_failed', p.state = 'open' and p.checks = 'failed'), \
              ('pr_merged', p.state = 'merged'), ('pr_closed', p.state = 'closed')) k(kind, yes) \
      where p.scope = $1 and p.number = $2 and k.yes \
     on conflict on constraint report_news_once do nothing";

/// 읽을 때가 된 이은 PR 을 집는다 — 집으면서 `polled_at` 을 올려 두 기기가 같이 읽지 않는다. 마지막으로 바뀐 지 6시간 안이면 매번,
/// 7일 안이면 10분, 그 뒤로는 1시간마다. 내 열린 감시가 있는 PR 은 뺀다. 상한을 넘으면 **오래 안 읽은 것부터** 집는다 — 저장소·번호
/// 차례로 자르면 뒤 번호가 끝없이 밀린다.
const EVERY: &str = "case when changed_at > now() - interval '6 hours' then interval '55 seconds' \
           when changed_at > now() - interval '7 days' then interval '10 minutes' else interval '1 hour' end";

fn take_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "update delegation_pr t set polled_at = now() from (select y.id from ( \
                select distinct on (p.scope, p.number) p.id, p.polled_at, p.linked_at from delegation_pr p \
                 where p.agent_account_id = $1::uuid and p.state = 'open' \
                   and (p.polled_at is null or p.polled_at <= now() - ({EVERY})) \
                   and not exists (select 1 from pr_watch w join pr_watch_subscriber s on s.watch_id = w.id \
                          where w.repo = substr(p.scope, 6) and w.number = p.number and w.state = 'open' and w.expires_at > now() \
                            and s.account_id = $1::uuid) \
                 order by p.scope, p.number, p.linked_at desc) y \
                 order by y.polled_at nulls first, y.linked_at, y.id limit $2) x \
              where t.id = x.id \
             returning t.id::text, t.scope, t.number, t.head_sha, t.requester_account_id::text, \
                (select d.channel_id::text from team_delegation d where d.id = t.delegation_id)"
        )
    })
}

/// PR 번호를 아직 모르는 push 를 집는다 — 브랜치마다 마지막 것만, 7일 안의 것만. 처음 10번은 매번, 그 뒤로는 10분마다. 한 번에 `$2` 개까지,
/// 오래 안 물은 것부터.
const TAKE_PUSHES_SQL: &str = "update delegation_push t set looked_at = now(), looks = t.looks + 1 from (select * from ( \
        select distinct on (w.scope, w.branch) q.push_id, q.looked_at, q.looks, w.scope, w.branch, w.head_sha, w.requester_account_id, d.channel_id \
          from work_push w join delegation_push q on q.push_id = w.id join team_delegation d on d.id = q.delegation_id \
         where w.agent_account_id = $1::uuid and w.pushed_at > now() - interval '7 days' \
           and not exists (select 1 from delegation_pr p where p.delegation_id = q.delegation_id and p.scope = w.scope and p.branch = w.branch) \
         order by w.scope, w.branch, w.pushed_at desc) y \
        where y.looked_at is null or y.looked_at <= now() - case when y.looks < 10 \
              then interval '55 seconds' else interval '10 minutes' end \
        order by y.looked_at nulls first, y.push_id limit $2) x \
      where t.push_id = x.push_id \
     returning t.push_id::text, x.scope, x.branch, x.head_sha, x.requester_account_id::text, x.channel_id::text";

/// 한 번에 내줄 이은 PR 수와 번호를 찾을 push 수(따로 센다). 감시와 같은 한 바퀴에 읽히므로 작게 둔다.
const TAKE_MAX: i64 = 10;

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!("pr link: {what} skipped ({})", crate::db_trace::kind(e));
}

/// 저장소 범위(`repo:o/r`)에서 이름만.
fn repo_of(scope: &str) -> &str {
    scope.strip_prefix("repo:").unwrap_or(scope)
}

/// 방금 적힌 push 의 위임을 적는다. 꺼져 있으면 아무 문장도 돌지 않는다.
pub async fn pushed(pool: &PgPool, b: &PushBody) {
    if !on() {
        return;
    }
    let Some(scope) = super::merge_approval_peek::repo_scope(&b.repo) else {
        return;
    };
    let done = sqlx::query(PUSHED_SQL)
        .bind(&b.lease_id)
        .bind(&scope)
        .bind(&b.branch)
        .bind(&b.head_sha)
        .execute(pool)
        .await;
    if let Err(e) = done {
        skipped("push", &e);
    }
}

async fn seen_in(
    pool: &PgPool,
    scope: &str,
    number: i32,
    head: &str,
    state: &str,
    checks: Option<&str>,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(LINK_SQL)
        .bind(scope)
        .bind(number)
        .bind(head)
        .bind(None::<String>)
        .execute(&mut *tx)
        .await?;
    sqlx::query(OBSERVE_SQL)
        .bind(scope)
        .bind(number)
        .bind(head)
        .bind(state)
        .bind(checks)
        .execute(&mut *tx)
        .await?;
    sqlx::query(NEWS_SQL)
        .bind(scope)
        .bind(number)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// 오퍼레이터가 읽은 PR 상태를 이은 위임들에 적는다. `repo` 는 `owner/name`.
pub async fn seen(pool: &PgPool, repo: &str, number: i32, s: &Status) {
    if !on() {
        return;
    }
    let state = match s.state.as_str() {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => "open",
    };
    let scope = format!("repo:{}", repo.to_lowercase());
    if let Err(e) = seen_in(pool, &scope, number, &s.head, state, Some(checks_state(s))).await {
        skipped("status", &e);
    }
    super::delegation_stuck::seen(pool, &scope, number, s).await;
}

/// 머지 래퍼가 「머지됨」을 보고한 PR 을 적는다.
pub async fn merged(pool: &PgPool, scope: &str, number: i64, head: &str) {
    if !on() {
        return;
    }
    let Ok(number) = i32::try_from(number) else {
        return;
    };
    if let Err(e) = seen_in(pool, scope, number, head, "merged", None).await {
        skipped("merge", &e);
    }
    super::delegation_stuck::merged(pool, scope, number).await;
}

/// `due` 에 더 실을 것.
#[derive(Debug, Default, PartialEq)]
pub struct Due {
    /// 감시와 같은 꼴 — (id, repo, number, head).
    pub prs: Vec<(String, String, i32, String)>,
    /// PR 번호를 찾을 push — (id, repo, branch, head).
    pub pushes: Vec<(String, String, String, String)>,
}

type TakenPr = (String, String, i32, String, Option<String>, Option<String>);
type TakenPush = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

async fn due_in(pool: &PgPool, agent: &str) -> sqlx::Result<Due> {
    let mut out = Due::default();
    let prs: Vec<TakenPr> = sqlx::query_as(take_sql())
        .bind(agent)
        .bind(TAKE_MAX)
        .fetch_all(pool)
        .await?;
    for (id, scope, number, head, asker, channel) in prs {
        let repo = repo_of(&scope);
        let Some(channel) = channel else { continue };
        if repo_readable(pool, agent, repo, &channel, asker).await? {
            out.prs.push((id, repo.to_owned(), number, head));
        }
    }
    let pushes: Vec<TakenPush> = sqlx::query_as(TAKE_PUSHES_SQL)
        .bind(agent)
        .bind(TAKE_MAX)
        .fetch_all(pool)
        .await?;
    for (id, scope, branch, head, asker, channel) in pushes {
        let repo = repo_of(&scope);
        let Some(channel) = channel else { continue };
        if repo_readable(pool, agent, repo, &channel, asker).await? {
            out.pushes.push((id, repo.to_owned(), branch, head));
        }
    }
    Ok(out)
}

/// 이 에이전트의 오퍼레이터가 지금 읽을 이은 PR 과 번호를 찾을 push. 꺼져 있거나 실패하면 비어 있다.
pub async fn due(pool: &PgPool, agent: &str) -> Due {
    if !on() {
        return Due::default();
    }
    due_in(pool, agent).await.unwrap_or_else(|e| {
        skipped("due", &e);
        Due::default()
    })
}

/// 이은 PR 의 보고인가 — 아니면 `None`(감시의 보고다). `Some(Err)` 는 거절 코드, `Some(Ok)` 는 적은 뒤의 상태.
pub async fn report(
    pool: &PgPool,
    agent: &str,
    id: &str,
    s: &Status,
) -> sqlx::Result<Option<Result<&'static str, &'static str>>> {
    if !on() {
        return Ok(None);
    }
    let row: Option<(String, i32, Option<String>, String)> = sqlx::query_as(
        "select p.scope, p.number, p.requester_account_id::text, d.channel_id::text \
           from delegation_pr p join team_delegation d on d.id = p.delegation_id \
          where p.id = $1::uuid and p.agent_account_id = $2::uuid and p.state = 'open'",
    )
    .bind(id)
    .bind(agent)
    .fetch_optional(pool)
    .await?;
    let Some((scope, number, asker, channel)) = row else {
        return Ok(None);
    };
    let repo = repo_of(&scope);
    if !repo_readable(pool, agent, repo, &channel, asker).await? {
        return Ok(Some(Err("not_granted")));
    }
    seen(pool, repo, number, s).await;
    Ok(Some(Ok(if s.state == "OPEN" { "open" } else { "done" })))
}

/// 오퍼레이터가 찾은 PR 번호로 push `id` 의 위임을 잇는다. 내 push 가 아니면 거짓.
pub async fn found(pool: &PgPool, agent: &str, id: &str, number: i32) -> sqlx::Result<bool> {
    let row: Option<(String, String)> = sqlx::query_as(
        "select w.scope, w.head_sha from work_push w join delegation_push q on q.push_id = w.id \
          where w.id = $1::uuid and w.agent_account_id = $2::uuid",
    )
    .bind(id)
    .bind(agent)
    .fetch_optional(pool)
    .await?;
    let Some((scope, head)) = row else {
        return Ok(false);
    };
    sqlx::query(LINK_SQL)
        .bind(&scope)
        .bind(number)
        .bind(&head)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(true)
}

/// `POST /agent/pushes/{id}/pr` — 본문은 `{ number }` 뿐이다. 저장소와 head 는 서버가 적어 둔 push 의 것이다.
pub async fn found_route(
    State(write): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an agent through its operator can do this",
        );
    }
    let number = parsed
        .as_ref()
        .and_then(|b| positive_int(b.get("number").unwrap_or(&Value::Null)))
        .and_then(|n| i32::try_from(n).ok());
    let (true, Some(number)) = (is_uuid(&id), number) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "a positive number is required",
        );
    };
    let refused = |s, code: &str| json_err(s, code, &format!("pull request not linked: {code}"));
    if !on() {
        return refused(StatusCode::CONFLICT, "disabled");
    }
    match found(&write, &me.id, &id, number).await {
        Err(e) => internal(e),
        Ok(false) => refused(StatusCode::NOT_FOUND, "not_found"),
        Ok(true) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            json!({ "linked": true }).to_string(),
        )
            .into_response(),
    }
}

pub fn routes(
    write: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .post("/agent/pushes/{id}/pr", found_route)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(write)),
        http: t.http,
        sockets: t.sockets,
    }
}
