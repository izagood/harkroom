//! 머지된 PR 이 나가는 곳에 닿았나(마이그레이션 311) — 스위치 `HARKROOM_PR_USABLE`(기본 꺼짐). **적기만** 한다: 이 기록으로 깨우거나 허락하지 않는다.
//! 나가는 곳 모두에 닿으면 이어진 위임마다 소식 `pr_usable`(316)을 한 번 적는다.
//!
//! - 어느 폴더가 어디로 나가는지는 저장소마다 [`RULES_ENV`] 에 적는다([`Rules`]). 적지 않은 저장소의 PR 은 보지 않는다.
//! - 나가는 곳은 둘이다.
//!   - `server`: **이 서버**. 지금 도는 커밋(`HARKROOM_COMMIT`)에 머지 커밋이 들어 있나. 다른 서버의 주소는 받지도 부르지도 않는다.
//!   - `release`: 그 저장소의 공개된 최신 GitHub 릴리스(초안·prerelease 제외)에 머지 커밋이 들어 있나.
//! - 버전 번호는 견주지 않는다 — 릴리스는 중간에 취소되고 다음 판에 합쳐지기도 한다.
//! - GitHub 은 PR 을 올린 에이전트의 오퍼레이터가 읽는다. 서버는 `due` 응답의 `usable` 칸으로 물을 것을 주고([`due`]) 답을 받아 적는다
//!   ([`answer`], `POST /agent/pr-usable/{id}`). 서버는 바깥에 요청하지 않는다. 읽어도 되는지는 PR 감시와 같은 머지 허가로 줄 때와 받을 때 본다.
//! - 확인이 실패하면 그 자리는 `unknown` 이다. `usable` 은 되돌리지 않는다.
//! - 실패는 로그 한 줄(오류 종류만)로 삼킨다. PR 감시는 그대로 된다.
use super::grant_reads::through_operator;
use super::merge_approval_peek::repo_scope;
use super::msg_read::is_uuid;
use super::pr_watch_status::repo_readable;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// 저장소마다 어느 폴더가 어디로 나가나. 꼴: `{"owner/name":{"server":["crates/server/"],"release":["apps/"]}}`.
pub const RULES_ENV: &str = "HARKROOM_PR_USABLE_RULES";

/// 이 기록이 쓰는 권한(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("pr_usable", "SELECT"),
    ("pr_usable", "INSERT"),
    ("pr_usable", "UPDATE"),
    ("delegation_pr", "SELECT"),
    ("team_delegation", "SELECT"),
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
    ready() && super::switches::read(&super::switches::PR_USABLE) == "on"
}

/// 저장소 하나의 규칙 — 나가는 곳마다 폴더(`/` 로 끝남)나 파일 경로.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paths {
    pub server: Vec<String>,
    pub release: Vec<String>,
}

/// 저장소 범위(`repo:o/r`) → 규칙.
pub type Rules = BTreeMap<String, Paths>;

/// 규칙 글자를 읽는다(순수). 꼴이 하나라도 틀리면 통째로 비운다 — 반만 읽힌 규칙으로 「다 나갔다」고 적지 않는다.
pub fn parse_rules(raw: Option<&str>) -> Rules {
    let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty()) else {
        return Rules::new();
    };
    let read = || -> Option<Rules> {
        let v: Value = serde_json::from_str(raw).ok()?;
        let mut out = Rules::new();
        for (repo, rule) in v.as_object()? {
            let mut p = Paths::default();
            for (to, list) in rule.as_object()? {
                let list = list
                    .as_array()?
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .filter(|x| !x.is_empty() && x.len() <= 300 && !x.starts_with('/'))
                            .map(str::to_owned)
                    })
                    .collect::<Option<Vec<_>>>()?;
                match to.as_str() {
                    "server" => p.server = list,
                    "release" => p.release = list,
                    _ => return None,
                }
            }
            out.insert(repo_scope(repo)?, p);
        }
        Some(out)
    };
    read().unwrap_or_else(|| {
        eprintln!("pr usable: {RULES_ENV} is not valid — no repository is checked");
        Rules::new()
    })
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| parse_rules(std::env::var(RULES_ENV).ok().as_deref()))
}

fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 이 서버의 커밋. 모르거나 온전한 sha 가 아니면 `None` — 그때 `server` 는 모름으로 남는다.
fn own_commit() -> Option<String> {
    std::env::var("HARKROOM_COMMIT")
        .ok()
        .map(|c| c.trim().to_owned())
        .filter(|c| is_commit(c))
}

/// 규칙이 있는 저장소에서 이 에이전트가 올려 7일 안에 머지된 PR 에 줄을 세운다.
const START_SQL: &str = "insert into pr_usable (scope, number, server_state, release_state) \
     select distinct p.scope, p.number, 'unknown', 'unknown' from delegation_pr p \
      where p.agent_account_id = $1::uuid and p.state = 'merged' and p.ended_at > now() - interval '7 days' and p.scope = any($2) \
     on conflict on constraint pr_usable_once do nothing";

/// 물을 때가 된 줄을 집는다 — 집으면서 `polled_at` 을 올린다. 6시간 안이면 5분, 그 뒤로는 30분마다, 30일까지. 오래 안 물은 것부터.
const TAKE_SQL: &str = "update pr_usable t set polled_at = now() from ( \
        select y.* from ( \
          select distinct on (u.id) u.id, u.polled_at, p.requester_account_id, d.channel_id \
            from pr_usable u join delegation_pr p on p.scope = u.scope and p.number = u.number \
            join team_delegation d on d.id = p.delegation_id \
           where p.agent_account_id = $1::uuid and p.state = 'merged' and u.scope = any($2) and u.usable_at is null \
             and (not u.targets_known or u.server_state is not null or u.release_state is not null) \
             and u.created_at > now() - interval '30 days' \
             and (u.polled_at is null or u.polled_at <= now() - case when u.created_at > now() - interval '6 hours' \
                    then interval '295 seconds' else interval '30 minutes' end) \
           order by u.id, p.linked_at desc) y order by y.polled_at nulls first, y.id limit 5) x \
      where t.id = x.id \
     returning t.id::text, t.scope, t.number, t.merge_sha, t.targets_known, t.server_state, t.release_state, \
        x.requester_account_id::text, x.channel_id::text";

type Taken = (
    String,
    String,
    i32,
    Option<String>,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!("pr usable: {what} skipped ({})", crate::db_trace::kind(e));
}

async fn due_in(
    pool: &PgPool,
    agent: &str,
    rules: &Rules,
    commit: Option<&str>,
) -> sqlx::Result<Vec<Value>> {
    let scopes: Vec<&String> = rules.keys().collect();
    sqlx::query(START_SQL)
        .bind(agent)
        .bind(&scopes)
        .execute(pool)
        .await?;
    let rows: Vec<Taken> = sqlx::query_as(TAKE_SQL)
        .bind(agent)
        .bind(&scopes)
        .fetch_all(pool)
        .await?;
    let mut out = Vec::new();
    for (id, scope, number, merge, known, server, release, asker, channel) in rows {
        let repo = scope.strip_prefix("repo:").unwrap_or(&scope);
        let Some(p) = rules.get(&scope) else { continue };
        if !repo_readable(pool, agent, repo, &channel, asker).await? {
            continue;
        }
        let mut v = json!({ "id": id, "repo": repo, "number": number });
        match merge {
            Some(m) if known => v["mergeSha"] = json!(m),
            _ => v["paths"] = json!({ "server": p.server, "release": p.release }),
        }
        let pending = |s: &Option<String>| s.as_deref().is_some_and(|s| s != "usable");
        if pending(&server)
            && let Some(c) = commit
        {
            v["serverCommit"] = json!(c);
        }
        v["release"] = json!(pending(&release));
        out.push(v);
    }
    Ok(out)
}

/// 이 에이전트의 오퍼레이터가 지금 물을 것. 꺼져 있거나 규칙이 없거나 실패하면 비어 있다.
pub async fn due(pool: &PgPool, agent: &str) -> Vec<Value> {
    if !on() || rules().is_empty() {
        return Vec::new();
    }
    due_in(pool, agent, rules(), own_commit().as_deref())
        .await
        .unwrap_or_else(|e| {
            skipped("due", &e);
            Vec::new()
        })
}

/// 오퍼레이터의 답. 칸이 없으면 못 읽은 것이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// 머지 커밋과 나가는 곳(서버, 릴리스) — 처음 한 번만 온다.
    pub merged: Option<(String, bool, bool)>,
    /// 견준 서버 커밋과, 머지가 들어 있나.
    pub server: Option<(String, bool)>,
    /// 견준 릴리스 태그와, 머지가 들어 있나.
    pub release: Option<(String, bool)>,
}

/// 릴리스 태그로 받을 글자 — 오퍼레이터가 GitHub 주소에 넣는 것과 같은 규칙이다.
fn is_tag(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        && !s.contains("..")
}

/// 본문을 읽는다(순수). 있는 칸의 꼴이 틀리면 `None` → 400.
pub fn parse_answer(body: Option<&Value>) -> Option<Answer> {
    let o = body?.as_object()?;
    let has = |k: &str, name: &str, ok: fn(&str) -> bool| -> Option<Option<(String, bool)>> {
        match o.get(k) {
            None | Some(Value::Null) => Some(None),
            Some(v) => Some(Some((
                v.get(name)?.as_str().filter(|s| ok(s))?.to_owned(),
                v.get("has")?.as_bool()?,
            ))),
        }
    };
    let merged = match o.get("merged") {
        None | Some(Value::Null) => None,
        Some(v) => Some((
            v.get("sha")?.as_str().filter(|s| is_commit(s))?.to_owned(),
            v.get("server")?.as_bool()?,
            v.get("release")?.as_bool()?,
        )),
    };
    Some(Answer {
        merged,
        server: has("server", "commit", is_commit)?,
        release: has("release", "tag", is_tag)?,
    })
}

/// 나가는 곳 하나의 다음 값. `known` 은 어디로 나가는지 아는가 — 모르면 견준 답도 쓰지 않는다.
fn next(was: Option<&str>, known: bool, has: Option<bool>) -> Option<&'static str> {
    match (was, has) {
        (None, _) => None,
        (Some("usable"), _) => Some("usable"),
        (_, Some(true)) if known => Some("usable"),
        (_, Some(false)) if known => Some("waiting"),
        _ => Some("unknown"),
    }
}

/// 「쓸 수 있게 됨」 소식(316) — `$1` 이 PR 이 이어진, 보고 의무가 있는 위임마다 한 번.
const NEWS_SQL: &str = "insert into report_news (delegation_id, kind, subject) \
     select p.delegation_id, 'pr_usable', substr(p.scope, 6) || '#' || p.number \
       from pr_usable u join delegation_pr p on p.scope = u.scope and p.number = u.number and p.state = 'merged' \
       join report_duty r on r.delegation_id = p.delegation_id \
      where u.id = $1::uuid and u.usable_at is not null \
     on conflict on constraint report_news_once do nothing";

/// 답을 적는다. `commit` 은 이 서버의 지금 커밋이고, 다른 커밋과 견준 답은 모름으로 친다. 내가 올린 PR 이 아니면 거짓.
pub async fn answer(
    pool: &PgPool,
    agent: &str,
    id: &str,
    a: &Answer,
    commit: Option<&str>,
) -> sqlx::Result<Result<(), &'static str>> {
    // 허가는 트랜잭션을 열기 전에 본다 — 연결을 쥔 채 같은 풀에서 하나를 더 빌리면 답이 겹칠 때 서로 기다린다.
    let row: Option<(String, Option<String>, String)> = sqlx::query_as(
        "select u.scope, p.requester_account_id::text, d.channel_id::text \
           from pr_usable u join delegation_pr p on p.scope = u.scope and p.number = u.number and p.state = 'merged' \
           join team_delegation d on d.id = p.delegation_id \
          where u.id = $1::uuid and p.agent_account_id = $2::uuid order by p.linked_at desc limit 1",
    )
    .bind(id)
    .bind(agent)
    .fetch_optional(pool)
    .await?;
    let Some((scope, asker, channel)) = row else {
        return Ok(Err("not_found"));
    };
    let repo = scope.strip_prefix("repo:").unwrap_or(&scope);
    if !repo_readable(pool, agent, repo, &channel, asker).await? {
        return Ok(Err("not_granted"));
    }
    let mut tx = pool.begin().await?;
    type Row = (bool, Option<String>, Option<String>, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "select targets_known, merge_sha, server_state, release_state from pr_usable where id = $1::uuid for update",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((known, sha, server, release)) = row else {
        return Ok(Err("not_found"));
    };
    // 나가는 곳은 처음 안 값으로 굳는다.
    let (known, sha, server, release) = match &a.merged {
        Some((m, s, r)) if !known => (
            true,
            Some(m.clone()),
            s.then(|| "unknown".to_owned()),
            r.then(|| "unknown".to_owned()),
        ),
        _ => (known, sha, server, release),
    };
    let on_server = a
        .server
        .as_ref()
        .filter(|(c, _)| Some(c.as_str()) == commit);
    let server_next = next(server.as_deref(), known, on_server.map(|(_, h)| *h));
    let release_next = next(
        release.as_deref(),
        known,
        a.release.as_ref().map(|(_, h)| *h),
    );
    let fresh = |was: &Option<String>, now: Option<&str>| {
        now == Some("usable") && was.as_deref() != Some("usable")
    };
    let states = [server_next, release_next];
    let all = known
        && states.iter().any(Option::is_some)
        && states.iter().flatten().all(|s| *s == "usable");
    sqlx::query(
        "update pr_usable set targets_known = $2, merge_sha = $3, server_state = $4, release_state = $5, \
                server_commit = coalesce($6, server_commit), release_tag = coalesce($7, release_tag), \
                usable_at = case when $8 then coalesce(usable_at, now()) else usable_at end \
          where id = $1::uuid",
    )
    .bind(id)
    .bind(known)
    .bind(&sha)
    .bind(server_next)
    .bind(release_next)
    .bind(on_server.filter(|_| fresh(&server, server_next)).map(|(c, _)| c))
    .bind(a.release.as_ref().filter(|_| fresh(&release, release_next)).map(|(t, _)| t))
    .bind(all)
    .execute(&mut *tx)
    .await?;
    if all {
        sqlx::query(NEWS_SQL).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(Ok(()))
}

/// `POST /agent/pr-usable/{id}` — 본문은 [`parse_answer`] 의 꼴이다. 저장소와 번호는 서버가 적어 둔 줄의 것이다.
pub async fn answer_route(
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
    let (true, Some(a)) = (is_uuid(&id), parse_answer(parsed.as_ref())) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the answer is not in the expected shape",
        );
    };
    let refused = |s, code: &str| json_err(s, code, &format!("not recorded: {code}"));
    if !on() {
        return refused(StatusCode::CONFLICT, "disabled");
    }
    match answer(&write, &me.id, &id, &a, own_commit().as_deref()).await {
        Err(e) => internal(e),
        Ok(Err("not_found")) => refused(StatusCode::NOT_FOUND, "not_found"),
        Ok(Err(code)) => refused(StatusCode::FORBIDDEN, code),
        Ok(Ok(())) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            json!({ "recorded": true }).to_string(),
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
        .post("/agent/pr-usable/{id}", answer_route)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_rules_check_nothing() {
        let ok = parse_rules(Some(
            r#"{"O/R":{"server":["crates/s/"],"release":["apps/","README.md"]}}"#,
        ));
        assert_eq!(ok["repo:o/r"].server, ["crates/s/"]);
        assert_eq!(ok["repo:o/r"].release, ["apps/", "README.md"]);
        for bad in [
            "{",
            "[]",
            r#"{"o":{}}"#,
            r#"{"o/r":{"serverr":["a/"]}}"#,
            r#"{"o/r":{"server":[""]}}"#,
            r#"{"o/r":{"server":["/a"]}}"#,
            r#"{"o/r":{"server":["a/"]},"x":{}}"#,
        ] {
            assert!(parse_rules(Some(bad)).is_empty(), "{bad}");
        }
        assert!(parse_rules(None).is_empty());
    }

    #[test]
    fn a_failed_check_is_unknown_and_usable_stays() {
        assert_eq!(next(Some("waiting"), true, None), Some("unknown"));
        assert_eq!(next(Some("unknown"), true, Some(false)), Some("waiting"));
        assert_eq!(next(Some("waiting"), true, Some(true)), Some("usable"));
        assert_eq!(next(Some("usable"), true, None), Some("usable"));
        assert_eq!(next(Some("unknown"), false, Some(true)), Some("unknown"));
        assert_eq!(next(None, true, Some(true)), None);
    }

    #[test]
    fn an_answer_in_a_wrong_shape_is_refused() {
        let sha = "a".repeat(40);
        let ok = json!({"merged": {"sha": sha, "server": true, "release": false}, "server": {"commit": sha, "has": true}, "release": null});
        let a = parse_answer(Some(&ok)).unwrap();
        assert_eq!(a.merged, Some((sha.clone(), true, false)));
        assert_eq!((a.server, a.release), (Some((sha.clone(), true)), None));
        assert_eq!(parse_answer(Some(&json!({}))), Some(Answer::default()));
        for bad in [
            json!([]),
            json!({"merged": {"sha": "abc", "server": true, "release": true}}),
            json!({"server": {"commit": sha}}),
            json!({"release": {"tag": "v1/../x", "has": true}}),
            json!({"release": {"tag": "v1...x", "has": true}}),
            json!({"release": {"tag": "v1", "has": "yes"}}),
        ] {
            assert_eq!(parse_answer(Some(&bad)), None, "{bad}");
        }
    }
}
