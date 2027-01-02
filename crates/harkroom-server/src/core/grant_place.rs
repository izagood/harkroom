//! 파일의 코드를 실행하는 명령(`make`·`npm run` 등)의 7일 허가를 저장소와 그 안의 위치에 묶는다. 스위치를 따로 두지 않는다 — 명령 판정
//! (`HARKROOM_JUDGE`)이 `on` 이면 함께 켜진다([`on`]). 칸 권한과 기본 키는 따로 확인한다([`prepare`]) — 켜졌는데 확인이 끝나지 않았으면
//! ([`ready`]) 위치에 묶는 7일은 새로 주지도 않고 이미 준 것도 통하지 않는다. 명령 승인도 쓰지 않고, 위치를 적어야 하는 카드도 세우지 않는다. 확인은 될 때까지 되풀이한다([`watch`]).
//!
//! 켜면:
//! - 위치는 오퍼레이터가 [`PLACE_HEADER`] 로 보낸 것만 쓴다([`from_headers`]). 도구 인자는 보지 않는다.
//! - 위치가 있어야 하는 허가([`need`])인데 위치가 없거나 명령이 다른 폴더를 가리키면 7일을 내놓지 않는다([`check`]). 저장할 때도 요청 줄에
//!   적힌 위치로 같은 판정을 다시 한다([`for_grant`]) — 재지 못한 것을 빈 값으로 저장하지 않는다.
//! - 위치가 적힌 허가는 `account_grant` 한 곳에만 적는다. 위임장의 줄에는 위치 칸이 없다.
//! - 위치가 적힌 줄은 턴에 싣는 규칙([`super::grant_key`] 의 읽기)에 들지 않는다. 명령을 실행하기 직전에 그 위치로 [`find`] 가 찾는다.
//! - 명령 카드에는 7일을 둘 수 없는 줄이어도 잰 위치를 적는다. 위치에 묶지 못한 도구 카드도 같다. 그 카드로 준 1회·이번 실행은 같은 위치에서만 통한다([`asked`]).
//!   위치가 적히지 않은 카드의 것은 지금 위치도 모를 때만 통한다.
//! - 위치 없이 이미 준 것은 [`leftover`] 가 정한다: 파일의 코드를 실행하는 명령의 앞부분 꼴은 싣지 않고, 정확 꼴은 원래 기한과 켠 날부터 7일
//!   가운데 빠른 쪽까지다. 위치를 따지지 않는 명령도 지금 카드가 7일로 받지 않는 규칙이면 싣지 않는다.
use super::approval_line::{self, NoWeek};
use super::readiness::Gate;
use harkroom_proto::command_line::Longest;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// 오퍼레이터가 잰 위치 — base64 로 싼 `{"repo": "owner/name" | "", "path": "…"}`.
pub const PLACE_HEADER: &str = "x-harkroom-command-place";
/// 카드 meta `permissionRequest` 의 칸 — [`Place::meta`].
pub const META_KEY: &str = "place";
/// 도구 카드 meta `permissionRequest` 의 칸 — 7일이 없는 까닭([`NoWeek::code`]). 명령 카드는 [`approval_line::META_KEY`] 안에 싣는다.
pub const NO_WEEK_KEY: &str = "noWeek";
/// 위치의 길이 한도(바이트) — `account_grant` 의 check 와 같다.
pub const PATH_MAX: usize = 1024;

static READY: AtomicBool = AtomicBool::new(false);

/// 이 에이전트의 7일 허가를 위치에 묶는가. 위치 칸을 써도 되는지는 [`ready`] 가 따로 답한다.
pub fn on(agent: &str) -> bool {
    approval_line::on(agent)
}

/// 위치 칸을 읽고 쓸 수 있다고 확인했는가. 아니면 그 칸을 쓰는 문장을 부르지 않는다.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// 읽기 풀이 드는 칸.
const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("command_grant.id", "SELECT"),
    ("command_grant.request_id", "SELECT"),
    ("mandate_line.id", "SELECT"),
    ("mandate_line.request_id", "SELECT"),
    ("permission_request.id", "SELECT"),
    ("permission_request.repo", "SELECT"),
    ("permission_request.repo_path", "SELECT"),
    ("account_grant.id", "SELECT"),
    ("account_grant.principal_id", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
];
/// 쓰기 풀이 [`REQUEST_PRIVILEGES`] 에 더해 드는 칸.
const WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("account_grant.principal_id", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
    ("account_grant.principal_id", "INSERT"),
    ("account_grant.repo", "INSERT"),
    ("account_grant.repo_path", "INSERT"),
    ("account_grant.expires_at", "UPDATE"),
];

/// 한 번 확인한다 — 모자란 것들. 비었으면 [`ready`] 다.
pub async fn prepare(read: &PgPool, write: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut missing = Vec::new();
    for (who, pool, privs) in [
        ("read", read, READ_PRIVILEGES.to_vec()),
        (
            "write",
            write,
            [REQUEST_PRIVILEGES, WRITE_PRIVILEGES].concat(),
        ),
    ] {
        let m = crate::write::missing_in(pool, &privs, &[]).await?;
        missing.extend(m.into_iter().map(|x| format!("{who}: {x}")));
    }
    if !super::grant_key::wide_pkey(write).await? {
        missing.push("account_grant_pkey (principal_id, repo, repo_path)".into());
    }
    READY.store(missing.is_empty(), Ordering::Relaxed);
    Ok(missing)
}

/// [`prepare`] 를 될 때까지 되풀이한다. 되면 [`spawn_cap`] 을 한 번 띄운다.
pub async fn watch(read: PgPool, write: PgPool) {
    watch_every(read, write, super::readiness::CHECK_EVERY).await;
}

/// [`watch`] 의 간격을 받는 꼴.
pub async fn watch_every(read: PgPool, write: PgPool, every: std::time::Duration) {
    super::readiness::watch("grant place", every, move || {
        let (read, write) = (read.clone(), write.clone());
        async move {
            let missing = prepare(&read, &write).await?;
            if missing.is_empty() {
                spawn_cap(write);
            }
            Ok(missing)
        }
    })
    .await;
}

/// 저장소와 그 안의 위치. 저장소가 아니면 `repo` 는 비고 `path` 가 절대 경로다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    repo: String,
    path: String,
}

/// 화면의 글자를 속일 수 있는 문자 — 제어 문자, 글자 방향을 바꾸는 문자, 폭 없는 문자, 줄 나눔 문자, 보통 빈칸(U+0020)이 아닌데 빈칸으로
/// 보이는 문자.
fn hides(c: char) -> bool {
    c.is_control()
        || matches!(c as u32,
            0xa0 | 0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x1680 | 0x17b4 | 0x17b5 | 0x180b..=0x180f | 0x2000..=0x200f
                | 0x2028..=0x202f | 0x205f..=0x206f | 0x2800 | 0x3000 | 0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0
                | 0xfff0..=0xfffb | 0x1bca0..=0x1bca3 | 0x1d159 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
}

impl Place {
    /// 꼴이 하나라도 틀리면 없는 것이다.
    pub fn new(repo: &str, path: &str) -> Option<Place> {
        if path.is_empty() || path.len() > PATH_MAX || path.chars().any(hides) {
            return None;
        }
        let clean = |p: &str| p.split('/').all(|s| !matches!(s, "" | "." | ".."));
        let repo = if repo.is_empty() {
            let rest = path.strip_prefix('/')?;
            if !rest.is_empty() && !clean(rest) {
                return None;
            }
            String::new()
        } else {
            if path != "." && !clean(path) {
                return None;
            }
            let scope = super::merge_approval_peek::repo_scope(repo)?;
            scope.strip_prefix("repo:")?.to_owned()
        };
        Some(Place {
            repo,
            path: path.to_owned(),
        })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn meta(&self) -> Value {
        json!({ "repo": self.repo, "path": self.path })
    }
}

/// 요청에 실린 위치. 오퍼레이터를 거치지 않았거나, 헤더가 둘 이상이거나, 꼴이 틀리면 없다.
pub fn from_headers(has_operator: bool, headers: &axum::http::HeaderMap) -> Option<Place> {
    use base64::Engine;
    let mut all = headers.get_all(PLACE_HEADER).iter();
    let (Some(raw), None, true) = (all.next(), all.next(), has_operator) else {
        return None;
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.as_bytes())
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Place::new(v.get("repo")?.as_str()?, v.get("path")?.as_str()?)
}

/// 이 규칙의 7일 허가에 위치가 있어야 하는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// 어느 폴더에서나 같은 일이다.
    No,
    /// 있는 곳의 파일을 실행한다.
    Place,
    /// 7일을 둘 수 없는 규칙이다.
    Never,
}

/// `rule` 은 정규 도구 규칙(`Bash(…)` 등).
pub fn need(rule: &str) -> Need {
    if !approval_line::tool_rule_ok(rule) {
        return Need::Never;
    }
    let body = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')'));
    match body {
        Some(b) if approval_line::longest(b) == Longest::SevenDaysExact => Need::Place,
        _ => Need::No,
    }
}

/// 이 규칙에 7일을 둘 수 있는가 — 되면 묶을 위치(묶지 않는 규칙이면 `None`).
pub fn check(rule: &str, place: Option<&Place>) -> Result<Option<Place>, NoWeek> {
    match need(rule) {
        Need::No => Ok(None),
        Need::Never => Err(NoWeek::NotListed),
        Need::Place if moves_folder(rule_body(rule)) => Err(NoWeek::MovesFolder),
        Need::Place => place.cloned().map(Some).ok_or(NoWeek::PlaceUnknown),
    }
}

fn rule_body(rule: &str) -> &str {
    rule.strip_prefix("Bash(")
        .and_then(|r| r.strip_suffix(')'))
        .unwrap_or(rule)
}

/// 프로그램마다 (폴더나 읽을 파일을 바꾸는 짧은 옵션, 값을 받는 다른 짧은 옵션, 그런 긴 옵션).
type Moves = (&'static str, &'static str, &'static [&'static str]);

fn moves_of(prog: &str) -> Moves {
    match prog {
        "make" => (
            "CfI",
            "EWjlo",
            &["--directory", "--file", "--makefile", "--include-dir"],
        ),
        "just" => (
            "fdgE",
            "",
            &[
                "--justfile",
                "--working-directory",
                "--global-justfile",
                "--dotenv-path",
            ],
        ),
        "npm" | "pnpm" | "yarn" => (
            "C",
            "",
            &[
                "--prefix",
                "--dir",
                "--cwd",
                "--userconfig",
                "--globalconfig",
            ],
        ),
        "cargo" => ("C", "FZjp", &["--manifest-path", "--config"]),
        "gradle" => (
            "pbcIg",
            "DPx",
            &[
                "--project-dir",
                "--build-file",
                "--settings-file",
                "--init-script",
                "--include-build",
                "--gradle-user-home",
            ],
        ),
        _ => ("", "", &[]),
    }
}

/// 한 줄기 `-` 로 긴 이름을 쓰는 프로그램의 옵션.
const GO_MOVES: &[&str] = &[
    "C", "modfile", "overlay", "exec", "toolexec", "pkgdir", "vettool",
];
const MVN_LONG: &[&str] = &[
    "--file",
    "--settings",
    "--global-settings",
    "--toolchains",
    "--global-toolchains",
    "--project-settings",
    "--install-settings",
    "--install-toolchains",
    "--at-file",
];
/// mvn 의 한 줄기 `-` 옵션 — 값을 붙여 쓸 수 있고 긴 이름도 한 줄기로 통해서 앞머리로 본다.
const MVN_MOVES: &[&str] = &[
    "f", "s", "t", "gs", "gt", "global-", "ps", "is", "it", "af", "project-", "install-", "at-file",
];
/// 위의 앞머리로 시작하지만 파일을 받지 않는 mvn 옵션.
const MVN_FLAGS: &[&str] = &[
    "ff",
    "fn",
    "fae",
    "fail-fast",
    "fail-never",
    "fail-at-end",
    "show-version",
    "strict-checksums",
    "threads",
    "itr",
];

/// 긴 옵션은 줄여 써도 통하는 프로그램이 있다.
fn long_moves(name: &str, long: &[&str]) -> bool {
    let n = name.to_lowercase();
    n.len() > 2 && long.iter().any(|l| l.starts_with(&n))
}

/// 명령이 지금 폴더가 아닌 곳의 코드를 실행할 수 있는가. 넓게 잡는다 — 틀려도 7일이 빠질 뿐이다.
pub fn moves_folder(command: &str) -> bool {
    let mut words = command.split_ascii_whitespace();
    let prog = words.next().unwrap_or("").to_lowercase();
    let (short, valued, long) = moves_of(&prog);
    words.any(|w| {
        // 위로 가는 경로와 절대 경로. go 의 `./...` 는 아래로만 간다.
        if w.replace("...", "").contains("..")
            || w.split(['=', ':', ',']).any(|v| v.starts_with(['/', '~']))
        {
            return true;
        }
        if !w.starts_with('-') {
            // `just 폴더/일` 은 그 폴더의 justfile 을 쓴다.
            return prog == "just" && w.contains('/');
        }
        let name = w.split('=').next().unwrap_or(w);
        match prog.as_str() {
            "go" => GO_MOVES.contains(&name.trim_start_matches('-')),
            "mvn" if name.starts_with("--") => long_moves(name, MVN_LONG),
            "mvn" => {
                let n = &name[1..];
                MVN_MOVES.iter().any(|m| n.starts_with(m)) && !MVN_FLAGS.contains(&n)
            }
            _ if name.starts_with("--") => long_moves(name, long),
            // 긴 이름을 한 줄기로 써도 통한다.
            "npm" | "pnpm" | "yarn" if name.len() > 2 && long_moves(&format!("-{name}"), long) => {
                true
            }
            _ => name[1..]
                .chars()
                .take_while(|c| !valued.contains(*c))
                .any(|c| short.contains(c)),
        }
    })
}

/// 요청에 더 쓰는 쓰기 풀 칸.
pub const REQUEST_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request.repo", "SELECT"),
    ("permission_request.repo_path", "SELECT"),
    ("permission_request.repo", "UPDATE"),
    ("permission_request.repo_path", "UPDATE"),
];

/// 요청 줄($1)에 위치를 적는다. 카드 글과 같은 tx 다.
pub const STAMP_SQL: &str =
    "update permission_request set repo = $2, repo_path = $3 where id = $1::uuid";

/// 「이미 기다리는 요청」 읽기를 같은 위치의 요청으로 좁힌다 — 다른 폴더에서 청한 카드를 가리키지 않는다. `n`·`n + 1` 이 저장소와 위치다.
pub fn pending_of_place(sql: &str, n: u8) -> String {
    let tail = " order by created_at desc limit 1";
    let m = n + 1;
    let out = sql.replacen(
        tail,
        &format!(
            " and repo is not distinct from ${n}::text and repo_path is not distinct from ${m}::text{tail}"
        ),
        1,
    );
    assert_ne!(out, sql, "기다리는 요청 읽기 문장의 꼴이 바뀌었다");
    out
}

const REQUEST_PLACE_SQL: &str =
    "select repo, repo_path from permission_request where id = $1::uuid";
/// 위치 칸 둘을 읽을 수 있는가. 못 읽으면 위치를 적은 적도 없다.
const PLACE_READABLE_SQL: &str = "select count(*) = 2 from pg_attribute a \
     where a.attrelid = 'permission_request'::regclass and a.attname in ('repo', 'repo_path') and not a.attisdropped \
       and has_column_privilege(a.attrelid, a.attnum, 'SELECT')";

/// 승인할 때 — 요청 줄에 적힌 위치로 [`check`] 를 다시 한다. 꺼져 있어도 위치가 적힌 요청이면 그 위치째로만 저장한다 — 카드에 보인
/// 것보다 넓은 허가가 되지 않는다. 꺼져 있고 위치도 없으면 묶지 않는다. 켜졌는데 [`ready`] 가 아니면 위치 칸을 읽지 않고, 위치가 있어야
/// 하는 규칙은 거절한다.
pub async fn for_grant(
    conn: &mut PgConnection,
    agent: &str,
    request: &str,
    rule: &str,
) -> sqlx::Result<Result<Option<Place>, NoWeek>> {
    let bound = on(agent);
    if bound && !ready() {
        return Ok(check(rule, None));
    }
    if !bound
        && !sqlx::query_scalar::<_, bool>(PLACE_READABLE_SQL)
            .fetch_one(&mut *conn)
            .await?
    {
        return Ok(Ok(None));
    }
    let (repo, path): (Option<String>, Option<String>) = sqlx::query_as(REQUEST_PLACE_SQL)
        .bind(request)
        .fetch_one(conn)
        .await?;
    if !bound && repo.is_none() && path.is_none() {
        return Ok(Ok(None));
    }
    let place = repo.zip(path).and_then(|(r, p)| Place::new(&r, &p));
    Ok(check(rule, place.as_ref()))
}

/// 위치가 적힌 7일 도구 허가. $5 시킨 사람(가르지 않으면 표지 값) · $6 저장소 · $7 위치.
pub const UPSERT: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, principal_id, repo, repo_path) \
     values ($1::uuid, 'tool.allow', $2, $3::uuid, $4::timestamptz, false, $5::uuid, $6, $7) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false \
     returning 1";

/// 소유자가 아닌 사람의 것($8 결정 시각) — 같은 위치에 살아 있는 줄이 있으면 덮지 않는다. 시킨 사람을 가르지 않을 때는 누구의 줄이든 본다.
pub const UPSERT_BY_USER: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, principal_id, repo, repo_path) \
     select $1::uuid, 'tool.allow', $2, $3::uuid, $4::timestamptz, false, $5::uuid, $6, $7 \
      where not exists (select 1 from account_grant o where o.account_id = $1::uuid and o.capability = 'tool.allow' and o.scope = $2 \
        and o.repo = $6 and o.repo_path = $7 \
        and ($5::uuid = '00000000-0000-0000-0000-000000000000' or o.principal_id = $5::uuid) \
        and (o.expires_at is null or o.expires_at > $8::timestamptz)) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false \
       where account_grant.expires_at is not null and account_grant.expires_at <= $8::timestamptz \
     returning 1";

/// 덮지 않은 줄의 기한. $3 시킨 사람 · $4 저장소 · $5 위치.
const KEPT_EXPIRES: &str = "select expires_at::text, \
     to_char(expires_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
     from account_grant where account_id = $1::uuid and capability = 'tool.allow' and scope = $2 \
       and ($3::uuid = '00000000-0000-0000-0000-000000000000' or principal_id = $3::uuid) and repo = $4 and repo_path = $5 \
     order by account_grant.expires_at desc nulls first limit 1";

/// 허가 줄 하나.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    pub agent: &'a str,
    pub scope: &'a str,
    pub actor: &'a str,
    pub as_owner: bool,
    /// 시킨 사람별로 가르지 않으면 `None`.
    pub principal: Option<&'a str>,
    pub expires: Option<&'a str>,
    pub now: &'a str,
}

/// 위치가 적힌 줄을 쓴다. 살아 있는 줄을 덮지 않았으면 그 줄의 기한(`timestamptz` 글자, ISO)을 돌려준다.
pub async fn write(
    conn: &mut PgConnection,
    r: Row<'_>,
    p: &Place,
) -> sqlx::Result<Option<(String, String)>> {
    let principal = r.principal.unwrap_or(super::grant_key::UNSET);
    let mut q = sqlx::query_scalar::<_, i32>(if r.as_owner { UPSERT } else { UPSERT_BY_USER })
        .bind(r.agent)
        .bind(r.scope)
        .bind(r.actor)
        .bind(r.expires)
        .bind(principal)
        .bind(&p.repo)
        .bind(&p.path);
    if !r.as_owner {
        q = q.bind(r.now);
    }
    if q.fetch_optional(&mut *conn).await?.is_some() {
        return Ok(None);
    }
    let kept: Option<(Option<String>, Option<String>)> = sqlx::query_as(KEPT_EXPIRES)
        .bind(r.agent)
        .bind(r.scope)
        .bind(principal)
        .bind(&p.repo)
        .bind(&p.path)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(kept.and_then(|(e, iso)| e.zip(iso)))
}

// ───────────────────────── 실행 직전에 찾기 ─────────────────────────

/// 명령 하나를 그 위치에서 실행해도 되는지 묻는 것.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    pub agent: &'a str,
    pub channel: &'a str,
    /// 그 턴을 시킨 사람([`super::grant_key::turn_principal`]). 시킨 사람별로 가를 때만 본다 — 그때 `None` 이면 맞는 줄이 없다.
    pub principal: Option<&'a str>,
    pub command: &'a str,
    pub place: Option<&'a Place>,
}

/// 맞는 허가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    /// 기한(epoch ms).
    pub expires_ms: i64,
}

/// $1 에이전트 · $2 scope · $3 저장소 · $4 위치 · $5 채널 (· $6 시킨 사람).
fn find_sql(by_principal: bool) -> &'static str {
    static S: OnceLock<[String; 2]> = OnceLock::new();
    let both = S.get_or_init(|| {
        ["", " and principal_id = $6::uuid and principal_id <> '00000000-0000-0000-0000-000000000000'"].map(|asker| {
            let giver = super::merge_checks::may_decide_sql(
                "account_grant.account_id",
                "account_grant.granted_by",
                "$5::uuid",
            );
            format!(
                "select id::text, (extract(epoch from expires_at) * 1000)::bigint from account_grant \
                  where account_id = $1::uuid and capability = 'tool.allow' and scope = $2 \
                    and repo = $3 and repo_path = $4 and repo_path <> '' and expires_at > now(){asker} and {giver} \
                  order by account_grant.expires_at desc limit 1"
            )
        })
    });
    &both[usize::from(by_principal)]
}

/// 이 명령을 이 위치에서 실행해도 된다는 살아 있는 7일 허가. 읽기만 한다. 위치가 없거나, 꺼져 있거나, 위치에 묶는 명령이 아니면 찾지 않는다.
///
/// 채널 허가는 사람에게서 이어진 턴에만 통한다([`super::tool_work_judge::starter`]) — 그것은 부르는 쪽이 본다.
pub async fn find(pool: &PgPool, a: Ask<'_>) -> sqlx::Result<Option<Found>> {
    use super::decide_stage::{Use, pick};
    if !on(a.agent) || !ready() {
        return Ok(None);
    }
    let rule = format!("Bash({})", a.command);
    let Ok(Some(p)) = check(&rule, a.place) else {
        return Ok(None);
    };
    let by_principal = match super::grant_key::gate(a.agent) {
        Gate::Waiting => return Ok(None),
        g => g == Gate::Open,
    };
    let how = if by_principal {
        Use::Principal
    } else {
        Use::OwnerOnly
    };
    let mut q = sqlx::query_as(pick(a.agent, find_sql(by_principal), how))
        .bind(a.agent)
        .bind(format!("tool:{}:{rule}", a.channel))
        .bind(p.repo)
        .bind(p.path)
        .bind(a.channel);
    if by_principal {
        q = q.bind(a.principal);
    }
    let row: Option<(String, i64)> = q.fetch_optional(pool).await?;
    Ok(row.map(|(id, expires_ms)| Found { id, expires_ms }))
}

/// 명령 승인과 위임장 줄 `$1` 마다 청한 요청에 적힌 위치. 요청 줄이 없으면 그 id 는 나오지 않는다.
const ASKED_PLACE_SQL: &str = "select g.id::text, r.repo, r.repo_path from ( \
       select id, request_id from command_grant where id = any($1::uuid[]) \
       union all select id, request_id from mandate_line where id = any($1::uuid[])) g join permission_request r on r.id = g.request_id";

/// 청한 위치와 지금 위치를 견준 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// 같은 위치다. 둘 다 위치를 모르는 것도 같다.
    Here,
    /// 청한 위치가 적혀 있고, 지금 위치가 다르거나 지금 위치를 모른다.
    Elsewhere,
    /// 지금 위치는 아는데 청한 위치가 적혀 있지 않다.
    Unmarked,
}

fn asked_as(asked: (Option<&str>, Option<&str>), now: Option<&Place>) -> Asked {
    if asked == (now.map(Place::repo), now.map(Place::path)) {
        Asked::Here
    } else if asked == (None, None) {
        Asked::Unmarked
    } else {
        Asked::Elsewhere
    }
}

/// 명령 승인과 위임장 줄들을 청한 위치로 가른다. 청한 요청이 없는 것과 그 밖의 id(7일 허가)는 답에 없다 — 부르는 쪽은 여기 있는 것 가운데
/// 써도 되는 것을 고른다. 요청의 위치는 카드를 세울 때 한 번만 적히므로 승인을 쓰기 전에 한 번 보면 된다. [`ready`] 일 때만 부른다.
pub async fn asked(
    read: &PgPool,
    ids: &[&str],
    place: Option<&Place>,
) -> sqlx::Result<HashMap<String, Asked>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(ASKED_PLACE_SQL)
        .bind(ids)
        .fetch_all(read)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, repo, path)| {
            let asked = asked_as((repo.as_deref(), path.as_deref()), place);
            (id, asked)
        })
        .collect())
}

// ───────────────────────── 위치 없이 이미 준 것 ─────────────────────────

/// 위치 없이 준 허가를 켠 뒤에 어떻게 하는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// 어느 폴더에서나 같은 일이다 — 그대로 통한다.
    Keep,
    /// 원래 기한과 켠 날부터 7일 가운데 빠른 쪽까지 통한다.
    Cap,
    /// 통하지 않는다.
    Close,
}

/// 어느 폴더에서나 같은 일을 하는 명령인가. `body` 는 규칙의 괄호 안이다.
fn placeless(body: &str) -> bool {
    approval_line::longest(body.strip_suffix(":*").unwrap_or(body)) == Longest::SevenDays
}

/// `rule` 은 정규 도구 규칙.
pub fn leftover(rule: &str) -> Leftover {
    let Some(body) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) else {
        return Leftover::Keep;
    };
    let prefix = body.strip_suffix(":*");
    if placeless(body) {
        // 켜기 전에는 더 넓은 규칙도 받았다 — 지금 카드와 같은 기준으로 다시 본다.
        if approval_line::tool_rule_ok(rule) {
            Leftover::Keep
        } else {
            Leftover::Close
        }
    } else if prefix.is_some() {
        Leftover::Close
    } else {
        Leftover::Cap
    }
}

fn scope_leftover(scope: &str) -> Leftover {
    super::mcp::reads4::parse_tool_scope(scope).map_or(Leftover::Keep, |(_, r)| leftover(r))
}

/// 위치 없이 준 이 규칙이 지금도 통할 수 있는가. 기한을 줄이는 일은 [`ready`] 뒤에야 돌아서, 그 전에는 [`Leftover::Cap`] 도 통하지 않는다.
pub fn stands(agent: &str, rule: &str) -> bool {
    stands_as(on(agent), ready(), leftover(rule))
}

fn stands_as(on: bool, ready: bool, left: Leftover) -> bool {
    !on || match left {
        Leftover::Keep => true,
        Leftover::Cap => ready,
        Leftover::Close => false,
    }
}

/// 허가 목록의 줄 하나를 위치로만 본 상태. 기한·시킨 사람·준 사람은 보지 않는다 — 여기서 통한다고 나와도 그쪽에서 막힐 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceState {
    /// 적힌 저장소와 위치에서만 통한다.
    Bound,
    /// 위치에 묶어야 하는 명령인데 위치가 적히지 않아 어느 폴더에서나 통한다.
    Anywhere,
    /// 통하지 않는다.
    Closed,
    /// 위치를 따지지 않는 줄이다.
    None,
}

impl PlaceState {
    pub fn code(self) -> &'static str {
        match self {
            PlaceState::Bound => "bound",
            PlaceState::Anywhere => "anywhere",
            PlaceState::Closed => "closed",
            PlaceState::None => "none",
        }
    }
}

/// `account_grant` 한 줄의 [`PlaceState`]. 실행 직전에 찾기([`find`])와 턴에 싣는 규칙([`stands`])이 쓰는 판정을 그대로 쓴다. 기한을
/// 줄이기 전([`cap_leftovers`], 길어야 1분)의 줄도 `Anywhere` 로 적는다.
pub fn state_of(agent: &str, capability: &str, scope: &str, repo: &str, path: &str) -> PlaceState {
    if capability != "tool.allow" {
        return PlaceState::None;
    }
    let Some((_, rule)) = super::mcp::reads4::parse_tool_scope(scope) else {
        return PlaceState::None;
    };
    row_state(on(agent), ready(), rule, repo, path)
}

fn row_state(on: bool, ready: bool, rule: &str, repo: &str, path: &str) -> PlaceState {
    if !path.is_empty() {
        let bound =
            on && ready && matches!(check(rule, Place::new(repo, path).as_ref()), Ok(Some(_)));
        return if bound {
            PlaceState::Bound
        } else {
            PlaceState::Closed
        };
    }
    let left = leftover(rule);
    let free = left == Leftover::Keep
        || rule
            .strip_prefix("Bash(")
            .and_then(|r| r.strip_suffix(')'))
            .is_some_and(placeless);
    match stands_as(on, ready, left) {
        false => PlaceState::Closed,
        true if free => PlaceState::None,
        true => PlaceState::Anywhere,
    }
}

/// 기한이 아직 줄지 않은 줄. $1 에이전트 · $2 scope 들.
const LONG_SQL: &str = "select scope from account_grant \
     where account_id = $1::uuid and capability = 'tool.allow' and scope = any($2::text[]) and repo = '' and repo_path = '' \
       and (expires_at is null or expires_at > now() + interval '7 days')";

/// 위치 없는 허가의 scope 가운데 지금도 통하는 것. 꺼져 있으면 그대로다. 기한을 아직 줄이지 않은 줄([`cap_leftovers`])은 줄일 때까지 뺀다.
pub async fn still_anywhere(
    pool: &PgPool,
    agent: &str,
    mut scopes: Vec<String>,
) -> sqlx::Result<Vec<String>> {
    if !on(agent) {
        return Ok(scopes);
    }
    scopes
        .retain(|s| super::mcp::reads4::parse_tool_scope(s).is_none_or(|(_, r)| stands(agent, r)));
    let capped: Vec<String> = scopes
        .iter()
        .filter(|s| scope_leftover(s) == Leftover::Cap)
        .cloned()
        .collect();
    if !capped.is_empty() {
        let long: Vec<String> = sqlx::query_scalar(LONG_SQL)
            .bind(agent)
            .bind(&capped)
            .fetch_all(pool)
            .await?;
        scopes.retain(|s| !long.contains(s));
    }
    Ok(scopes)
}

const LONG_ALL_SQL: &str = "select distinct account_id::text, scope from account_grant \
     where capability = 'tool.allow' and repo = '' and repo_path = '' \
       and (expires_at is null or expires_at > now() + interval '7 days')";
/// 줄이기만 한다. 감사 줄도 같은 문장으로 적는다.
const CAP_SQL: &str = "with cut as ( \
       update account_grant set expires_at = now() + interval '7 days' \
        where account_id = $1::uuid and capability = 'tool.allow' and scope = $2 and repo = '' and repo_path = '' \
          and (expires_at is null or expires_at > now() + interval '7 days') returning 1) \
     insert into audit_log (action, target, detail) \
     select 'grant.updated', $1::text, jsonb_build_object('capability', 'tool.allow', 'scope', $2::text, \
            'expiresAt', now() + interval '7 days', 'via', 'grant_place') \
      where exists (select 1 from cut)";

/// 켜진 에이전트의 [`Leftover::Cap`] 줄의 기한을 지금부터 7일로 줄인다 — 줄인 규칙 수. 이미 7일 안인 줄은 건드리지 않아서 되풀이하거나
/// 껐다가 다시 켜도 기한이 늘지 않는다.
pub async fn cap_leftovers(write: &PgPool) -> sqlx::Result<u64> {
    let rows: Vec<(String, String)> = sqlx::query_as(LONG_ALL_SQL).fetch_all(write).await?;
    let mut n = 0;
    for (agent, scope) in rows {
        if on(&agent) && scope_leftover(&scope) == Leftover::Cap {
            n += sqlx::query(CAP_SQL)
                .bind(&agent)
                .bind(&scope)
                .execute(write)
                .await?
                .rows_affected();
        }
    }
    Ok(n)
}

const CAP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// [`cap_leftovers`] 를 되풀이한다 — 스위치는 서버가 도는 중에도 켜진다.
pub fn spawn_cap(write: PgPool) {
    tokio::spawn(async move {
        loop {
            match cap_leftovers(&write).await {
                Ok(0) => {}
                Ok(n) => eprintln!("grant place: shortened {n} approvals without a place"),
                Err(e) => eprintln!(
                    "grant place: shorten failed ({})",
                    crate::db_trace::kind(&e)
                ),
            }
            tokio::time::sleep(CAP_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};
    use base64::Engine;

    fn header(v: &Value) -> HeaderValue {
        let b = base64::engine::general_purpose::STANDARD.encode(v.to_string());
        HeaderValue::from_str(&b).unwrap()
    }

    #[test]
    fn not_ready_until_prepared() {
        assert!(!on("a"));
        assert!(!ready());
    }

    #[test]
    fn place_shapes() {
        let p = Place::new("Acme/App", "crates/x").unwrap();
        assert_eq!((p.repo(), p.path()), ("acme/app", "crates/x"));
        assert!(Place::new("acme/app", ".").is_some());
        assert!(Place::new("", "/w/한글").is_some());
        assert!(Place::new("", "/").is_some());
        for (r, p) in [
            ("", ""),
            ("acme/app", ""),
            ("", "w"),
            ("acme/app", "/w"),
            ("acme/app", "../x"),
            ("acme/app", "a//b"),
            ("acme/app", "./a"),
            ("", "/w/../x"),
            ("", "/w/"),
            ("acme", "."),
            ("https://t@h/acme/app", "."),
            ("", "/w\n/x"),
            ("", "/w\u{202e}x"),
            ("", "/w\u{200b}x"),
        ] {
            assert_eq!(Place::new(r, p), None, "{r:?} {p:?}");
        }
        // 한도는 글자 수가 아니라 바이트다.
        let long = |n: usize| format!("/{}", "x".repeat(n - 1));
        assert!(Place::new("", &long(PATH_MAX)).is_some());
        assert_eq!(Place::new("", &long(PATH_MAX + 1)), None);
        assert_eq!(Place::new("", &format!("/{}", "가".repeat(342))), None);
    }

    #[test]
    fn paths_with_blank_looking_characters_are_refused() {
        for c in [
            '\u{a0}',
            '\u{34f}',
            '\u{115f}',
            '\u{1160}',
            '\u{1680}',
            '\u{180b}',
            '\u{2000}',
            '\u{200a}',
            '\u{202f}',
            '\u{205f}',
            '\u{2800}',
            '\u{3000}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{ffa0}',
            '\u{e0100}',
        ] {
            let at = format!("a{c}b");
            assert_eq!(Place::new("acme/app", &at), None, "{:x}", c as u32);
            assert_eq!(Place::new("", &format!("/{at}")), None, "{:x}", c as u32);
        }
        // 보통 빈칸과 글자는 그대로 받는다 — 풀어 쓴 한글도.
        for ok in [
            "a b",
            "가 나",
            "\u{1100}\u{1161}\u{11a8}",
            "é",
            "日本",
            "a—b",
            "a·b",
        ] {
            assert!(Place::new("acme/app", ok).is_some(), "{ok}");
        }
    }

    #[test]
    fn row_states() {
        use PlaceState::*;
        let at = ("acme/app", ".");
        let no = ("", "");
        for (rule, (repo, path), off, waiting, open) in [
            ("Bash(make a)", at, Closed, Closed, Bound),
            ("Bash(make a)", ("", "/w"), Closed, Closed, Bound),
            ("Bash(make a)", no, Anywhere, Closed, Anywhere),
            ("Bash(npm run:*)", no, Anywhere, Closed, Closed),
            ("Bash(git status:*)", no, None, None, None),
            ("mcp__a__b", no, None, None, None),
            // 위치를 따지지 않지만 지금 카드가 받지 않는 규칙 — 꺼져 있으면 전과 같다.
            ("Bash(kubectl get pods:*)", no, None, Closed, Closed),
            ("Bash(kubectl get pods)", no, None, None, None),
            // 위치가 적혔어도 찾지 않는 줄.
            ("Bash(make -C x a)", at, Closed, Closed, Closed),
            ("Bash(git status)", at, Closed, Closed, Closed),
        ] {
            let got = [(false, true), (true, false), (true, true)]
                .map(|(on, ready)| row_state(on, ready, rule, repo, path));
            assert_eq!(got, [off, waiting, open], "{rule} {repo} {path}");
        }
        assert_eq!(state_of("a", "repo.merge", "repo:acme/app", "", ""), None);
    }

    #[test]
    fn only_the_operators_single_header_counts() {
        let v = json!({ "repo": "acme/app", "path": "." });
        let mut h = HeaderMap::new();
        assert_eq!(from_headers(true, &h), None);
        h.insert(PLACE_HEADER, header(&v));
        assert_eq!(from_headers(true, &h), Place::new("acme/app", "."));
        assert_eq!(from_headers(false, &h), None);
        h.append(PLACE_HEADER, header(&v));
        assert_eq!(from_headers(true, &h), None);
        for bad in [
            HeaderValue::from_static("%%"),
            header(&json!([])),
            header(&json!({ "path": "/w" })),
            header(&json!({ "repo": null, "path": "/w" })),
        ] {
            h.insert(PLACE_HEADER, bad);
            assert_eq!(from_headers(true, &h), None);
        }
    }

    #[test]
    fn which_rules_need_a_place() {
        for (r, want) in [
            ("Bash(make test)", Need::Place),
            ("Bash(npm run build)", Need::Place),
            ("Bash(cargo test -p x)", Need::Place),
            ("Bash(make test:*)", Need::Never),
            ("Bash(./x.sh:*)", Need::Never),
            ("Bash(git status:*)", Need::No),
            ("Bash(kubectl get pods)", Need::No),
            ("mcp__a__b", Need::No),
        ] {
            assert_eq!(need(r), want, "{r}");
        }
    }

    #[test]
    fn week_needs_a_known_place() {
        let p = Place::new("acme/app", ".");
        assert_eq!(check("Bash(make test)", p.as_ref()), Ok(p.clone()));
        assert_eq!(check("Bash(make test)", None), Err(NoWeek::PlaceUnknown));
        assert_eq!(
            check("Bash(make -C x test)", p.as_ref()),
            Err(NoWeek::MovesFolder)
        );
        assert_eq!(check("Bash(git status:*)", p.as_ref()), Ok(None));
        assert_eq!(check("Bash(git status:*)", None), Ok(None));
    }

    #[test]
    fn folder_moving_commands() {
        for c in [
            "make -C sub test",
            "make -Csub test",
            "make -kC sub test",
            "make --directory=sub test",
            "make --dir sub test",
            "make -f M test",
            "make test OUT=../x",
            "make -f /w/M test",
            "just -f x build",
            "just sub/build",
            "just --working-directory x build",
            "npm run test --prefix sub",
            "npm run test --pref=sub",
            "npm test -C sub",
            "pnpm test --dir sub",
            "yarn run test --cwd sub",
            "cargo test --manifest-path sub/Cargo.toml",
            "cargo build --config x.toml",
            "gradle -p sub build",
            "gradle -ip sub build",
            "gradle --project-dir=sub build",
            "gradle -I x.gradle build",
            "mvn -f sub test",
            "mvn -fsub test",
            "mvn --file=sub test",
            "mvn -sx.xml test",
            "mvn -s/w/x.xml test",
            "mvn -tx.xml test",
            "mvn -gsx.xml test",
            "mvn -settings x.xml test",
            "mvn --set x.xml test",
            "mvn -is/w/x.xml test",
            "mvn -isx.xml test",
            "mvn -itx.xml test",
            "mvn -psx.xml test",
            "mvn -install-settings x.xml test",
            "mvn --project-settings=x.xml test",
            "mvn -af/w/args test",
            "npm run test -prefix sub",
            "npm run test -prefix=sub",
            "pnpm test -dir sub",
            "yarn run test -cwd sub",
            "go run ../x",
            "go run /w/x",
            "go test -C=sub ./...",
            "go test -modfile=x.mod ./...",
            "go test ./.../../x",
        ] {
            assert!(moves_folder(c), "{c}");
        }
        for c in [
            "make test",
            "make -j4 -k test CC=clang",
            "just build",
            "npm run build",
            "pnpm test",
            "cargo test -p x --locked",
            "cargo run -- sub/x",
            "go test ./...",
            "go run ./cmd/x",
            "go test -run TestC ./pkg",
            "gradle build -Pprofile=x",
            "mvn -fae -Dx=y test",
            "mvn -T4 --show-version -q test",
            "mvn -itr -pl a -am test",
            "npm test -w pkg",
            "pnpm test -r",
        ] {
            assert!(!moves_folder(c), "{c}");
        }
    }

    #[test]
    fn what_happens_to_rules_given_without_a_place() {
        for (r, want) in [
            ("Bash(git status:*)", Leftover::Keep),
            ("Bash(git log --oneline)", Leftover::Keep),
            ("Bash(kubectl get pods)", Leftover::Keep),
            ("Bash(kubectl --context c get pods)", Leftover::Keep),
            ("Bash(kubectl -n web exec p --:*)", Leftover::Keep),
            ("Bash(helm list)", Leftover::Keep),
            ("Bash(docker exec web:*)", Leftover::Keep),
            ("mcp__a__b", Leftover::Keep),
            ("Bash(kubectl get:*)", Leftover::Close),
            ("Bash(kubectl get pods:*)", Leftover::Close),
            ("Bash(kubectl apply:*)", Leftover::Close),
            ("Bash(kubectl apply -f /w/x.yaml)", Leftover::Close),
            (
                "Bash(kubectl --kubeconfig /k --context c get pods)",
                Leftover::Close,
            ),
            ("Bash(helm list:*)", Leftover::Close),
            ("Bash(helm upgrade x /w/chart)", Leftover::Close),
            ("Bash(docker exec:*)", Leftover::Close),
            ("Bash(make test)", Leftover::Cap),
            ("Bash(make -C x test)", Leftover::Cap),
            ("Bash(./x.sh a)", Leftover::Cap),
            ("Bash(make test:*)", Leftover::Close),
            ("Bash(npm run:*)", Leftover::Close),
            ("Bash(./x.sh:*)", Leftover::Close),
        ] {
            assert_eq!(leftover(r), want, "{r}");
        }
    }

    /// 준 사람의 조건을 단계 판정으로 바꿔 끼워도 위치·시킨 사람 조건이 남는다.
    #[test]
    fn the_lookup_keeps_its_conditions() {
        use super::super::decide_stage::{Use, swap};
        for (by, how) in [(false, Use::OwnerOnly), (true, Use::Principal)] {
            let s = swap(find_sql(by), how);
            assert!(s.contains("repo = $3 and repo_path = $4"));
            assert_eq!(s.contains("principal_id = $6::uuid"), by);
        }
    }

    #[test]
    fn asked_places_are_compared() {
        let web = Place::new("acme/app", "web");
        let asked = |r, p, now: &Option<Place>| asked_as((r, p), now.as_ref());
        let app = Some("acme/app");
        assert_eq!(asked(app, Some("web"), &web), Asked::Here);
        assert_eq!(asked(None, None, &None), Asked::Here);
        assert_eq!(asked(None, None, &web), Asked::Unmarked);
        for (r, p) in [
            (app, Some("api")),
            (app, Some(".")),
            (Some("acme/other"), Some("web")),
            (None, Some("web")),
            (app, None),
        ] {
            assert_eq!(asked(r, p, &web), Asked::Elsewhere, "{r:?} {p:?}");
            assert_eq!(asked(r, p, &None), Asked::Elsewhere, "{r:?} {p:?}");
        }
    }

    #[test]
    fn pending_is_split_by_place() {
        let q = pending_of_place(super::super::mcp::permission_request::PENDING_SQL, 7);
        assert!(q.contains("repo is not distinct from $7::text"));
        assert!(q.contains("repo_path is not distinct from $8::text order by"));
    }
}
