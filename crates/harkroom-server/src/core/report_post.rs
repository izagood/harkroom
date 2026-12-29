//! 서버가 처음 요청한 스레드에 대신 쓰는 글 둘(마이그레이션 317).
//!
//! **끝 글** — 스위치 `HARKROOM_END_NOTE`(기본 꺼짐, `shadow` 는 세기만). 맡긴 일이 머지됐을 때 한 번, 쓸 수 있게 됐을 때 한 번, PR 이 없는
//! 일은 결과가 나왔을 때 한 번. 넘긴 에이전트가 [`GRACE`] 안에 알리지 않으면 그 에이전트의 이름으로 쓴다.
//! - 재료는 소식(`report_news`)이다. 소식마다 한 번만 다룬다(`report_post_news` 의 열쇠). PR 이 여럿이면 열린 것이 없을 때 하나로 쓴다. 머지와 함께
//!   쓸 수 있게 된 일도 글 하나다.
//! - 알렸다고 적힌 소식([`told_sql`])뿐이면 쓰지 않는다. 그 판단은 적어 두지 않고 훑을 때마다 다시 한다 — 알린 글이 지워지면 다시 쓴다.
//! - 글이 서는 트랜잭션의 커밋 직전에 소식 줄을 잠그고, **다른 문장으로** 사실을 통째로 다시 읽어 계획한 글과 다르면 되돌린다([`Commit`]).
//!   잠금 순서는 에이전트의 글과 같이 채널 다음 소식 줄이다.
//! - 번호 없이 알린 글은 알린 것으로 치지 않는다 — 겹치는 편이 빠지는 것보다 낫다. 그런 건수는 `untagged` 로 남는다.
//! - 하루가 지난 소식은 다루지 않는다 — 처음 켤 때 밀린 일의 글이 쏟아지지 않게.
//! - 칸은 담당의 보고에서 옮긴다: 결과 · 확인한 것 · 확인하지 못한 것 · 남은 일 · 원인과 과정. 담당이 적지 않은 칸은 적지 않았다고 쓴다.
//! - 처음 요청한 스레드를 보는 사람 가운데 작업 채널을 못 보는 사람이 있을 수 있으면 끝났다는 것만 쓰고 담당의 글과 PR 은 옮기지 않는다.
//!
//! **조용할 때 한 줄** — 스위치 `HARKROOM_QUIET_LINE`(기본 꺼짐). 처음 요청한 스레드가 [`QUIET`] 넘게 조용하고 일이 막히지 않고 돌고 있으면
//! 지금 하는 일을 한 줄 쓴다. 그 줄도 글이므로 계속 조용하면 같은 간격으로 한 줄씩 선다. 사람의 답·머지·새 버전을 기다리는 일에는 쓰지 않는다.
//! 알림도 깨움도 없는 진행 줄이다.
//!
//! `origin_*`·소식·PR 기록은 어디에 무엇을 쓸지만 정한다 — 허락이나 머지의 근거가 아니다. 쓰기 직전에 채널 접근과 저장소 읽기 허가를 다시 본다.
//! 던지지 않는다. 로그에는 까닭 낱말과 오류 종류만 남긴다.
use super::delegation_stuck::JOB_OWNER_SQL;
use super::msg_post::{BeforeCommit, BeforeCommitFuture, Rejection};
use super::secret_mask::mask_secret_shapes;
use super::stuck_card::{post, sees, span_text};
use super::untold_news::TOLD_OK;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::OnceLock;

/// 넘긴 에이전트가 먼저 알릴 시간.
macro_rules! grace {
    () => {
        "interval '10 minutes'"
    };
}
pub const GRACE: &str = grace!();
/// 이만큼 새 글이 없으면 조용한 것이다.
pub const QUIET: &str = "interval '30 minutes'";

/// 글 meta 의 표지 칸. 끝 글은 `meta.kind` 도 이것이다 — 푸시가 「완료」로 읽는다.
pub const END_KEY: &str = "endNote";
pub const QUIET_KEY: &str = "quietLine";

/// 글 올리기·푸시·막힘 카드의 권한 위에 더 쓰는 것(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("report_post", "SELECT"),
    ("report_post", "INSERT"),
    ("report_post_news", "SELECT"),
    ("report_post_news", "INSERT"),
    ("report_news", "SELECT"),
    // 소식 줄을 잠근다.
    ("report_news.told_message_id", "UPDATE"),
    ("report_duty", "SELECT"),
    ("delegation_pr", "SELECT"),
    ("delegation_state", "SELECT"),
    ("pr_usable", "SELECT"),
    ("work_push", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
];

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기동 때 권한이 다 있으면 켠다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

fn end_mode() -> &'static str {
    super::switches::read(&super::switches::END_NOTE)
}

fn quiet_on() -> bool {
    super::delegation_stuck::on() && super::switches::read(&super::switches::QUIET_LINE) == "on"
}

/// 훑을 것이 있나.
pub fn on() -> bool {
    POOL.get().is_some() && (end_mode() != "off" || quiet_on())
}

/// 끝 글을 볼 일 — 때가 된, 아직 다루지 않은 소식이 있는 맨 처음 위임들.
const DUE_SQL: &str = concat!(
    "with recursive up as ( \
       select n.id as news, d.id, d.parent_delegation_id as parent, d.origin_root_id as origin, 0 as n \
         from report_news n join team_delegation d on d.id = n.delegation_id \
        where n.kind in ('pr_merged', 'pr_usable', 'reported', 'failed') and n.created_at <= now() - ",
    grace!(),
    "   and n.created_at > now() - interval '1 day' and d.origin_requester_id is not null and d.origin_root_id is not null \
          and d.origin_channel_id is not null and not exists (select 1 from report_post_news x where x.news_id = n.id) \
       union all \
       select up.news, p.id, p.parent_delegation_id, up.origin, up.n + 1 from up join team_delegation p on p.id = up.parent \
        where p.origin_root_id = up.origin and up.n < 16) \
     select id::text from (select distinct on (news) news, id from up order by news, n desc) x group by id order by id limit 100"
);

/// `$1` 과 그 아래로 다시 넘긴 일들(같은 요청 안).
const TREE_SQL: &str = "tree as (select d.id, d.origin_root_id as origin, 0 as n from team_delegation d where d.id = $1::uuid \
       union all select c.id, t.origin, t.n + 1 from tree t join team_delegation c on c.origin_root_id = t.origin \
         and c.parent_delegation_id = t.id where t.n < 16)";

/// 소식 `n`(위임 `d`)을 넘긴 에이전트가 요청한 사람에게 알렸나. 다른 사람이 시킨 턴의 글은 이 사람에게 한 답이 아니다.
fn told_sql() -> String {
    format!(
        "({TOLD_OK} and not exists (select 1 from message t where t.id = n.told_message_id \
            and (t.principal_account_id <> d.origin_requester_id or t.shadow_principal_id <> d.origin_requester_id)))"
    )
}

/// 일 하나의 사실을 한 문장으로 읽는다 — `$1` 맨 처음 위임. 자리(사람·스레드·에이전트)가 하나라도 없으면 줄이 없다.
fn job_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let told = told_sql();
        let news = |filter: &str| {
            format!(
                "(select coalesce(jsonb_agg(jsonb_build_object('id', n.id, 'kind', n.kind, 'told', {told}, \
                    'covered', exists (select 1 from report_post_news x where x.news_id = n.id), \
                    'due', n.created_at <= now() - {GRACE}, 'fresh', n.created_at > now() - interval '1 day', \
                    'untagged', exists (select 1 from message m where m.thread_root_id = d.origin_root_id and m.author_id = a.id \
                        and m.kind = 'user' and m.deleted_at is null and m.created_at > n.created_at \
                        and not (m.meta ? '{END_KEY}' or m.meta ? 'stuckCard'))) order by n.id), '[]') \
                   from report_news n join team_delegation d on d.id = n.delegation_id where {filter})"
            )
        };
        let pr_news = news(
            "n.delegation_id = o.id and n.kind in ('pr_merged', 'pr_usable') and n.subject = substr(o.scope, 6) || '#' || o.number",
        );
        let top_news = news(
            "n.delegation_id = d0.id and (n.kind = 'reported' or (n.kind = 'failed' and not exists (select 1 from team_delegation l \
               where l.thread_root_id = d0.thread_root_id and l.lead_account_id = d0.lead_account_id and l.created_at > d0.created_at)))",
        );
        format!(
            "with recursive {TREE_SQL}, own as ({JOB_OWNER_SQL}) \
             select jsonb_build_object( \
               'channel', c.id, 'root', r.id, 'person', h.id, 'lead', a.id, \
               'wide', not exists (select 1 from tree t join team_delegation d on d.id = t.id join channel w on w.id = d.channel_id \
                    where w.id <> c.id and not (w.kind = 'standard' and w.visibility = 'public')), \
               'open', exists (select 1 from tree t join delegation_pr p on p.delegation_id = t.id where p.state = 'open'), \
               'any_pr', exists (select 1 from tree t join delegation_pr p on p.delegation_id = t.id), \
               'settled', exists (select 1 from report_duty y where y.delegation_id = d0.id and y.settled_at is not null), \
               'news', {top_news}, \
               'prs', (select coalesce(jsonb_agg(jsonb_build_object('delegation', o.id, 'repo', substr(o.scope, 6), 'number', o.number, \
                      'checks', p.checks, 'reader', p.agent_account_id, 'asker', p.requester_account_id, 'channel', w.channel_id, \
                      'known', coalesce(u.targets_known, false), 'server', u.server_state, 'release', u.release_state, \
                      'commit', u.server_commit, 'tag', u.release_tag, 'news', {pr_news}) order by o.scope, o.number), '[]') \
                    from own o join delegation_pr p on p.delegation_id = o.id and p.scope = o.scope and p.number = o.number and p.state = 'merged' \
                    join team_delegation w on w.id = o.id left join pr_usable u on u.scope = o.scope and u.number = o.number \
                   where o.id in (select id from tree)), \
               'reports', (select coalesce(jsonb_agg(x.v order by x.seq), '[]') from (select distinct on (d.id, i.delegate_account_id) m.seq, \
                      jsonb_build_object('delegation', d.id, 'message', m.id, 'body', left(m.body, 2000), 'report', m.meta->'report') as v \
                    from tree t join team_delegation d on d.id = t.id join team_delegation_item i on i.delegation_id = d.id \
                    join message m on m.thread_root_id = d.thread_root_id and m.author_id = i.delegate_account_id and m.deleted_at is null \
                         and m.created_at >= d.created_at and m.meta->>'kind' in ('report', 'failure') \
                   order by d.id, i.delegate_account_id, m.seq desc) x) \
             )::text \
             from team_delegation d0 \
             join account h on h.id = d0.origin_requester_id and h.kind = 'human' and h.deleted_at is null and h.disabled_at is null \
             join channel c on c.id = d0.origin_channel_id and c.archived_at is null \
             join message r on r.id = d0.origin_root_id and r.channel_id = c.id and r.deleted_at is null \
             join account a on a.id = d0.lead_account_id and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
            where d0.id = $1::uuid"
        )
    })
}

#[derive(Debug, Clone, Deserialize)]
struct News {
    id: String,
    kind: String,
    told: bool,
    covered: bool,
    due: bool,
    fresh: bool,
    untagged: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct Pr {
    delegation: String,
    repo: String,
    number: i32,
    checks: String,
    reader: String,
    asker: Option<String>,
    channel: String,
    known: bool,
    server: Option<String>,
    release: Option<String>,
    commit: Option<String>,
    tag: Option<String>,
    news: Vec<News>,
}

impl Pr {
    fn ships_nowhere(&self) -> bool {
        self.known && self.server.is_none() && self.release.is_none()
    }
    fn usable(&self) -> bool {
        self.ships_nowhere() || self.news.iter().any(|n| n.kind == "pr_usable")
    }
}

#[derive(Debug, Clone, Deserialize)]
struct Report {
    delegation: String,
    message: String,
    body: String,
    report: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct Job {
    channel: String,
    root: String,
    person: String,
    lead: String,
    wide: bool,
    open: bool,
    any_pr: bool,
    settled: bool,
    news: Vec<News>,
    prs: Vec<Pr>,
    reports: Vec<Report>,
}

/// 쓸 글 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    stage: &'static str,
    /// 이 글이 다루는 소식.
    news: Vec<String>,
    untagged: bool,
    body: String,
    pr_refs: Vec<(String, i32)>,
}

/// 무엇을 쓸 때인가(순수). `hide` 면 담당의 글과 PR 을 뺀다.
fn plan(j: &Job, hide: bool) -> Option<Plan> {
    let hide = hide || !j.wide;
    if j.open {
        return None;
    }
    // 다룰 소식. 모두 알렸으면 없는 것과 같다.
    let open = |all: Vec<&'_ News>| -> Vec<News> {
        let left: Vec<News> = all.into_iter().filter(|n| !n.covered).cloned().collect();
        if left.iter().all(|n| n.told) {
            Vec::new()
        } else {
            left
        }
    };
    let of = |kind: &str| {
        open(
            j.prs
                .iter()
                .flat_map(|p| &p.news)
                .filter(|n| n.kind == kind)
                .collect(),
        )
    };
    let ready = |n: &[News]| !n.is_empty() && n.iter().all(|x| x.due) && n.iter().any(|x| x.fresh);
    let (merged, usable) = (of("pr_merged"), of("pr_usable"));
    let all_usable = !j.prs.is_empty() && j.prs.iter().all(Pr::usable);
    let (stage, news) = if !j.any_pr {
        let news = open(j.news.iter().collect());
        if !j.settled || !ready(&news) {
            return None;
        }
        ("result", news)
    } else if !merged.is_empty() {
        if !ready(&merged) {
            return None;
        }
        if all_usable {
            ("merged_usable", [merged, usable].concat())
        } else {
            ("merged", merged)
        }
    } else if all_usable && ready(&usable) {
        ("usable", usable)
    } else {
        return None;
    };
    let ids: Vec<String> = news.iter().map(|n| n.id.clone()).collect();
    let prs: Vec<&Pr> = j
        .prs
        .iter()
        .filter(|p| p.news.iter().any(|n| ids.contains(&n.id)))
        .collect();
    let failed = stage == "result" && news.iter().all(|n| n.kind == "failed");
    Some(Plan {
        stage,
        untagged: news.iter().any(|n| n.untagged && !n.told),
        body: body_of(stage, failed, j, &prs, hide),
        pr_refs: if hide {
            Vec::new()
        } else {
            prs.iter().map(|p| (p.repo.clone(), p.number)).collect()
        },
        news: ids,
    })
}

/// 칸 하나에 싣는 줄 수와 한 줄의 길이.
const LINES_MAX: usize = 5;
const LINE_MAX: usize = 300;

/// 남이 쓴 글 한 조각 — 비밀 꼴을 가리고 한 줄로 접어 자른다.
fn piece(text: &str, max: usize) -> String {
    let flat = mask_secret_shapes(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max - 1).collect();
    format!("{cut}…")
}

/// 보고들의 목록 칸 하나를 모은다. 아무 보고도 그 칸을 적지 않았으면 `None`.
fn gather(reports: &[&Report], key: &str) -> Option<Vec<String>> {
    let lines: Vec<String> = reports
        .iter()
        .filter_map(|r| r.report.as_ref()?.get(key)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| piece(s, LINE_MAX))
        .collect();
    (!lines.is_empty()).then_some(lines)
}

fn section(out: &mut String, title: &str, lines: Vec<String>) {
    out.push_str(&format!("\n\n**{title}**"));
    let more = lines.len().saturating_sub(LINES_MAX);
    for l in lines.into_iter().take(LINES_MAX) {
        out.push_str(&format!("\n- {l}"));
    }
    if more > 0 {
        out.push_str(&format!("\n- 외 {more}개"));
    }
}

const NOT_WRITTEN: &str = "담당이 적지 않았습니다";

/// 머지 뒤에 남은 것.
fn shipping(prs: &[&Pr]) -> Vec<String> {
    let mut out = Vec::new();
    for p in prs.iter().filter(|p| !p.usable()) {
        let at = format!("{}#{}", p.repo, p.number);
        if !p.known {
            out.push(format!(
                "{at} — 언제 쓸 수 있게 되는지는 서버가 알 수 없습니다"
            ));
            continue;
        }
        for (state, what) in [(&p.server, "서버 배포"), (&p.release, "앱 새 버전")] {
            if state.as_deref().is_some_and(|s| s != "usable") {
                out.push(format!("{at} — {what}를 기다립니다", what = what));
            }
        }
    }
    out
}

fn body_of(stage: &str, failed: bool, j: &Job, prs: &[&Pr], hide: bool) -> String {
    let mut out = match (stage, failed) {
        ("merged", _) => "✅ 맡긴 일이 머지됐습니다",
        ("usable", _) => "🚀 맡긴 일을 이제 쓸 수 있습니다",
        ("merged_usable", _) => "🚀 맡긴 일이 머지됐고, 바로 쓸 수 있습니다",
        (_, true) => "⚠️ 맡긴 일을 끝내지 못했습니다",
        _ => "✅ 맡긴 일의 결과가 나왔습니다",
    }
    .to_owned();
    if hide {
        out.push_str(
            "\n이 채널에 작업 채널을 못 보는 사람이 있을 수 있어 결과·확인한 것·남은 일·원인과 과정은 싣지 않았습니다. \
             일을 넘긴 에이전트에게 물으면 보여도 되는 내용을 골라 알려 줍니다.",
        );
        return out;
    }
    // PR 을 올린 일의 보고가 먼저다. 없으면 맨 처음 넘긴 일을 포함한 모든 보고.
    let mut reports: Vec<&Report> = j
        .reports
        .iter()
        .filter(|r| prs.iter().any(|p| p.delegation == r.delegation))
        .collect();
    if reports.is_empty() {
        reports = j.reports.iter().collect();
    }
    let mut result: Vec<String> = reports
        .iter()
        .filter_map(|r| r.body.lines().find(|l| !l.trim().is_empty()))
        .map(|l| piece(l, LINE_MAX))
        .collect();
    for p in prs {
        let mut line = format!("PR {}#{} 머지됨", p.repo, p.number);
        if stage != "merged" {
            if let Some(c) = &p.commit {
                line.push_str(&format!(
                    " · 서버 {}",
                    c.chars().take(8).collect::<String>()
                ));
            }
            if let Some(t) = &p.tag {
                line.push_str(&format!(" · 앱 {t}"));
            }
        }
        result.push(line);
    }
    if result.is_empty() {
        result.push(NOT_WRITTEN.into());
    }
    section(&mut out, "결과", result);

    let mut checks = gather(&reports, "checks").unwrap_or_default();
    checks.truncate(LINES_MAX - 1);
    if !prs.is_empty() && prs.iter().all(|p| p.checks == "passed") {
        checks.insert(0, "CI 통과".into());
    }
    let or = |v: Option<Vec<String>>| v.unwrap_or_else(|| vec![NOT_WRITTEN.into()]);
    section(
        &mut out,
        "확인한 것",
        or((!checks.is_empty()).then_some(checks)),
    );
    section(
        &mut out,
        "확인하지 못한 것",
        or(gather(&reports, "unverified")),
    );
    let mut left = shipping(prs);
    left.extend(gather(&reports, "remaining").unwrap_or_default());
    section(&mut out, "남은 일", or((!left.is_empty()).then_some(left)));
    let process: Vec<String> = reports
        .iter()
        .filter_map(|r| r.report.as_ref()?.get("process")?.as_str())
        .map(|s| piece(s, 600))
        .collect();
    section(
        &mut out,
        "원인과 과정",
        or((!process.is_empty()).then_some(process)),
    );
    for r in reports.iter().take(3) {
        out.push_str(&format!("\n\n담당 보고: harkroom://message/{}", r.message));
    }
    out
}

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!("report post: {what} skipped ({})", crate::db_trace::kind(e));
}

async fn read_job(conn: &mut PgConnection, top: &str) -> sqlx::Result<Option<Job>> {
    let text: Option<String> = sqlx::query_scalar(job_sql())
        .bind(top)
        .fetch_optional(conn)
        .await?;
    text.map(|t| serde_json::from_str(&t).map_err(|e| sqlx::Error::Decode(e.into())))
        .transpose()
}

/// 글이 서는 트랜잭션에서 소식 줄을 잠그고 사실을 다시 읽는다 — 계획이 그대로일 때만 적는다. 참이면 적었다.
async fn record(
    conn: &mut PgConnection,
    top: &str,
    want: &Plan,
    hide: bool,
    outcome: &str,
    message: Option<&str>,
) -> sqlx::Result<bool> {
    sqlx::query("select 1 from report_news where id = any($1::uuid[]) order by id for update")
        .bind(&want.news)
        .execute(&mut *conn)
        .await?;
    let now = read_job(conn, top).await?.and_then(|j| plan(&j, hide));
    if now.as_ref() != Some(want) {
        return Ok(false);
    }
    sqlx::query(
        "with p as (insert into report_post (delegation_id, stage, outcome, message_id, untagged) \
              values ($1::uuid, $2, $3, $4::uuid, $5) returning id) \
         insert into report_post_news (news_id, post_id) select n, p.id from p, unnest($6::uuid[]) n",
    )
    .bind(top)
    .bind(want.stage)
    .bind(outcome)
    .bind(message)
    .bind(want.untagged)
    .bind(&want.news)
    .execute(conn)
    .await?;
    Ok(true)
}

/// 끝 글의 커밋 앞 — 계획이 바뀌었으면 거절해 글째로 되돌린다.
#[derive(Debug)]
struct Commit<'p> {
    top: &'p str,
    plan: &'p Plan,
    hide: bool,
}

impl BeforeCommit for Commit<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _notified: &'a std::collections::HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let kept = record(
                &mut *tx,
                self.top,
                self.plan,
                self.hide,
                "posted",
                Some(message_id),
            )
            .await?;
            Ok((!kept).then(changed))
        })
    }
}

fn changed() -> Rejection {
    Rejection {
        status: 409,
        code: "changed".into(),
        message: "the facts changed".into(),
    }
}

/// 받는 사람의 폰으로 — 글로 이미 알림을 받지 않았을 때만. 알림 설정은 스레드 답글의 것을 따른다.
const PUSH_SQL: &str = "insert into push_job (account_id, message_id, reason) select $1::uuid, $2::uuid, 'thread_reply' \
      where exists (select 1 from account where id = $1::uuid and kind = 'human') \
        and exists (select 1 from push_device where account_id = $1::uuid) \
        and not exists (select 1 from account_block b join message m on m.id = $2::uuid \
              where b.blocker_id = $1::uuid and b.blocked_id = m.author_id)";

/// 일 하나를 본다. 쓰지 않았으면 까닭.
async fn end_note(pool: &PgPool, top: &str) -> sqlx::Result<Result<(), &'static str>> {
    let job = {
        let mut conn = pool.acquire().await?;
        read_job(&mut conn, top).await?
    };
    let Some(j) = job else {
        return Ok(Err("gone"));
    };
    if !sees(pool, &j.person, &j.channel).await? || !sees(pool, &j.lead, &j.channel).await? {
        return Ok(Err("no_access"));
    }
    // 저장소를 읽을 허가가 하나라도 끝났으면 PR 을 싣지 않는다.
    let mut hide = false;
    for p in &j.prs {
        if !super::pr_watch_status::repo_readable(
            pool,
            &p.reader,
            &p.repo,
            &p.channel,
            p.asker.clone(),
        )
        .await?
        {
            hide = true;
        }
    }
    let Some(want) = plan(&j, hide) else {
        return Ok(Err("not_yet"));
    };
    if end_mode() != "on" {
        let mut tx = pool.begin().await?;
        let kept = record(&mut tx, top, &want, hide, "counted", None).await?;
        tx.commit().await?;
        return Ok(if kept { Ok(()) } else { Err("changed") });
    }
    let prs: Vec<Value> = want
        .pr_refs
        .iter()
        .map(|(repo, n)| json!({ "repo": repo, "number": n }))
        .collect();
    let meta = Map::from_iter([
        ("kind".to_owned(), json!(END_KEY)),
        (
            END_KEY.to_owned(),
            json!({ "stage": want.stage, "prs": prs, "hidden": hide || !j.wide }),
        ),
    ]);
    let hook = Commit {
        top,
        plan: &want,
        hide,
    };
    let posted = post(
        pool,
        &j.channel,
        &j.root,
        &j.lead,
        want.body.clone(),
        meta,
        false,
        Some(&hook),
    )
    .await?;
    let Some((message, notified)) = posted else {
        return Ok(Err("changed"));
    };
    if !notified.contains(&j.person) {
        sqlx::query(PUSH_SQL)
            .bind(&j.person)
            .bind(&message)
            .execute(pool)
            .await?;
    }
    Ok(Ok(()))
}

/// 조용한 스레드 — `$1` 이 있으면 그 스레드만. 스레드마다 하나: 막힌 일도 사람 앞 카드도 없고, 도는 일이 있고, 마지막 글이 오래됐다.
/// 돌려주는 칸: 스레드, 채널, 넘긴 에이전트, 맨 처음 위임, 도는 분, 담당 이름, 도는 까닭, 담당의 마지막 진행 줄, 작업 채널을 모두 보나.
fn quiet_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "with job as (select d.id, d.parent_delegation_id, d.origin_root_id as root, d.origin_channel_id as channel, d.lead_account_id, \
                    d.channel_id, d.thread_root_id, d.created_at, s.state, s.why, s.run_since \
                  from delegation_state s join team_delegation d on d.id = s.delegation_id \
                 where s.until_at is null and d.origin_requester_id is not null and d.origin_root_id is not null and d.origin_channel_id is not null \
                   and ($1::uuid is null or d.origin_root_id = $1::uuid)) \
             select distinct on (j.root) j.root::text, j.channel::text, a.id::text, t.id::text, \
                    (extract(epoch from now() - j.run_since) / 60)::int8, w.handle, j.why, p.line, \
                    (c.id = j.channel or (c.kind = 'standard' and c.visibility = 'public')) \
               from job j join channel c on c.id = j.channel_id \
               join channel o on o.id = j.channel and o.archived_at is null \
               join message r on r.id = j.root and r.channel_id = j.channel and r.deleted_at is null \
               join lateral (with recursive up as (select j.id, j.parent_delegation_id as parent, j.lead_account_id as who, j.created_at, 0 as n \
                     union all select q.id, q.parent_delegation_id, q.lead_account_id, q.created_at, up.n + 1 from up join team_delegation q on q.id = up.parent \
                      where q.origin_root_id = j.root and up.n < 16) select id, who, created_at from up order by n desc limit 1) t on true \
               join account a on a.id = t.who and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
               left join lateral (select x.handle, x.id from team_delegation_item i join account x on x.id = i.delegate_account_id and x.deleted_at is null \
                     where i.delegation_id = j.id order by i.outcome is null desc, x.id limit 1) w on true \
               left join lateral (select left(split_part(m.body, E'\\n', 1), 400) as line from message m where m.thread_root_id = j.thread_root_id \
                     and m.author_id = w.id and m.kind = 'progress' and m.deleted_at is null and m.created_at >= j.created_at \
                     order by m.seq desc limit 1) p on true \
              where j.state in ('working', 'long') and t.created_at <= now() - {QUIET} \
                and not exists (select 1 from job b where b.root = j.root and (b.state = 'blocked' or b.why = 'card')) \
                and not exists (select 1 from message m where (m.id = j.root or m.thread_root_id = j.root) and m.deleted_at is null \
                       and m.kind in ('user', 'progress') and m.created_at > now() - {QUIET}) \
              order by j.root, j.run_since, j.id limit 100"
        )
    })
}

type QuietRow = (
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    String,
    Option<String>,
    bool,
);

fn quiet_body(
    minutes: i64,
    who: Option<&str>,
    why: &str,
    line: Option<&str>,
    wide: bool,
) -> String {
    let long = span_text(minutes.max(1));
    if !wide {
        return format!(
            "⏱ 막히지 않고 {long}째 작업하고 있습니다 · 다른 채널에서 하는 일이라 내용은 싣지 않았습니다"
        );
    }
    let doing = match (why, line.filter(|l| !l.trim().is_empty())) {
        ("ci", _) => "PR 의 CI 가 도는 중".to_owned(),
        (_, Some(l)) => format!("마지막 진행: {}", piece(l, 200)),
        _ => "아직 올린 진행 글이 없습니다".to_owned(),
    };
    let who = who.map_or(String::new(), |w| format!(" · {w}"));
    format!("⏱ 막히지 않고 {long}째 작업하고 있습니다{who} · {doing}")
}

/// 한 줄의 커밋 앞 — 그 사이 새 글이 섰거나 막혔거나 기다리게 됐으면 되돌린다.
#[derive(Debug)]
struct QuietCommit<'p> {
    root: &'p str,
    top: &'p str,
}

impl BeforeCommit for QuietCommit<'_> {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _notified: &'a std::collections::HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            // 방금 넣은 이 줄은 빼고 본다.
            static S: OnceLock<String> = OnceLock::new();
            let sql: &'static str = S.get_or_init(|| {
                quiet_sql().replace(
                    "and m.kind in ('user', 'progress')",
                    "and m.id <> $2::uuid and m.kind in ('user', 'progress')",
                )
            });
            let still: Option<QuietRow> = sqlx::query_as(sql)
                .bind(self.root)
                .bind(message_id)
                .fetch_optional(&mut **tx)
                .await?;
            if still.is_none() {
                return Ok(Some(changed()));
            }
            sqlx::query("insert into report_post (delegation_id, stage, outcome, message_id) values ($1::uuid, 'quiet', 'posted', $2::uuid)")
                .bind(self.top)
                .bind(message_id)
                .execute(&mut **tx)
                .await?;
            Ok(None)
        })
    }
}

async fn quiet_line(pool: &PgPool, row: &QuietRow) -> sqlx::Result<Result<(), &'static str>> {
    let (root, channel, lead, top, minutes, who, why, line, wide) = row;
    if !sees(pool, lead, channel).await? {
        return Ok(Err("no_access"));
    }
    let body = quiet_body(*minutes, who.as_deref(), why, line.as_deref(), *wide);
    let meta = Map::from_iter([(
        QUIET_KEY.to_owned(),
        json!({ "minutes": minutes, "hidden": !wide }),
    )]);
    let hook = QuietCommit { root, top };
    let posted = post(pool, channel, root, lead, body, meta, true, Some(&hook)).await?;
    Ok(posted.map(|_| ()).ok_or("changed"))
}

/// 한 번 훑는다. 꺼져 있으면 아무 문장도 돌지 않는다. 하나의 실패는 그것만 건너뛴다.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    if !on() {
        return Ok(());
    }
    let log = |what: &str, r: sqlx::Result<Result<(), &'static str>>| match r {
        Ok(Ok(())) | Ok(Err("not_yet")) => {}
        Ok(Err(why)) => eprintln!("report post: {what} not posted ({why})"),
        Err(e) => skipped(what, &e),
    };
    if end_mode() != "off" {
        let due: Vec<String> = sqlx::query_scalar(DUE_SQL).fetch_all(pool).await?;
        for top in &due {
            log("end note", end_note(pool, top).await);
        }
    }
    if quiet_on() {
        let rows: Vec<QuietRow> = sqlx::query_as(quiet_sql())
            .bind(None::<String>)
            .fetch_all(pool)
            .await?;
        for row in &rows {
            log("quiet line", quiet_line(pool, row).await);
        }
    }
    Ok(())
}
