//! `POST /agent/pushes` — push 와 시킨 일을 잇는 기록(299). 오퍼레이터의 push 래퍼가 브랜치를 올린 뒤 부른다. **적기만** 한다.
//!
//! - 본문은 `leaseId`·`token`·`repo`·`branch`·`headSha` 와, 있으면 `remoteAt`(GitHub 이 말한 올린 시각) 뿐이다. 누가 시킨 어느 일인지는 서버가 턴 임대에서 읽는다 — 보내온 값으로
//!   받지 않는다.
//! - 묶는 열쇠는 뿌리 일이 아니라 (시킨 사람, 뿌리 스레드)다. 「계속 진행해」처럼 같은 스레드에서 다시 시키면 새 뿌리 일이 서지만
//!   같은 묶음이다.
//! - 일을 모르는 턴(자동화 등)과, 턴의 에이전트가 그 일의 담당이 아닌 턴은 일 칸을 비우고 적는다.
//! - `remoteAt` 이 없거나 시각 꼴이 아니면 비운 채 적는다 — 옛 오퍼레이터의 보고도 그대로 받는다.
//! - 같은 임대가 같은 head 를 같은 시각으로 다시 보고하면 줄을 더하지 않는다(200, 처음이면 201).
//! - 줄이 말하는 것은 「그 임대의 턴이 이 head 를 올렸다고 보고했고, 오퍼레이터가 GitHub 의 그 브랜치에서 같은 head 를 봤다」이다.
//! - fail-closed: 쓰기 풀에 [`WORK_PUSH_PRIVILEGES`] 가 다 있을 때만 붙는다(`main.rs`). 없어도 push 는 된다.
use super::grant_reads::through_operator;
use super::merge_approval_peek::{repo_scope, sha256_hex, str_len_ok};
use super::msg_read::is_uuid;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

pub const WORK_PUSH_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("auth_work", "SELECT"),
    ("work_push", "SELECT"),
    ("work_push", "INSERT"),
];

const FORBIDDEN: &str = "only an agent through its operator can do this";
const BAD: &str = "leaseId, token, repo, branch and a 40-hex headSha are required";

/// 살아 있는 임대인가 — `$1` 임대, `$2` 토큰 해시, `$3` 에이전트, `$4` 오퍼레이터.
const LEASE_SQL: &str = "select exists (select 1 from secret_turn_lease l \
      where l.id = $1::uuid and l.token_hash = $2 and l.agent_id = $3::uuid and l.operator_id = $4::uuid \
        and l.expires_at > now() and l.ended_at is null)";

/// 임대 `$1` 의 일에서 뿌리를 읽어 적는다. 뿌리가 온전하지 않으면(행이 없거나 시킨 사람이 다르다) 일 칸을 모두 비운다.
const INSERT_SQL: &str = "insert into work_push \
        (lease_id, agent_account_id, work_id, root_work_id, requester_account_id, root_thread_id, scope, branch, head_sha, remote_at) \
     select l.id, l.agent_id, w.work, w.root, w.requester, w.thread, $2, $3, $4, $5::timestamptz \
       from secret_turn_lease l \
       left join lateral (select k.id as work, r.id as root, r.requester_account_id as requester, r.thread_root_id as thread \
              from auth_work k join auth_work r on r.id = k.root_id and r.parent_id is null \
                                               and r.requester_account_id = k.requester_account_id \
             where k.id = l.auth_work_id and k.assignee_account_id = l.agent_id) w on true \
      where l.id = $1::uuid \
     on conflict on constraint work_push_once do nothing \
     returning root_work_id is not null";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushBody {
    pub lease_id: String,
    pub token: String,
    pub repo: String,
    pub branch: String,
    pub head_sha: String,
    /// GitHub 이 말한, 그 head 가 그 브랜치에 올라간 시각(RFC 3339).
    pub remote_at: Option<String>,
}

/// 래퍼가 받는 브랜치 이름의 글자만(`harkroom-operator` `push::is_branch` 와 같은 글자).
fn branch_ok(s: &str) -> bool {
    (1..=200).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'/'))
}

pub fn parse_body(body: Option<&Value>) -> Option<PushBody> {
    let o = body?.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    let lease_id = s("leaseId").filter(|v| is_uuid(v))?;
    let token = str_len_ok(o.get("token")?, 1, 200)?;
    let repo = str_len_ok(o.get("repo")?, 3, 201)?;
    let branch = s("branch").filter(|v| branch_ok(v))?;
    let head = s("headSha")
        .filter(|h| h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))?;
    Some(PushBody {
        lease_id: lease_id.to_owned(),
        token: token.to_owned(),
        repo: repo.to_owned(),
        branch: branch.to_owned(),
        head_sha: head.to_owned(),
        remote_at: s("remoteAt")
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.to_rfc3339()),
    })
}

/// 적은 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noted {
    LeaseInvalid,
    BadRepo,
    /// 이미 적힌 보고다.
    Already,
    /// 새로 적었다 — 시킨 일을 알았나.
    New {
        linked: bool,
    },
}

pub async fn note(pool: &PgPool, agent: &str, operator: &str, b: &PushBody) -> sqlx::Result<Noted> {
    let live: bool = sqlx::query_scalar(LEASE_SQL)
        .bind(&b.lease_id)
        .bind(sha256_hex(&b.token))
        .bind(agent)
        .bind(operator)
        .fetch_one(pool)
        .await?;
    if !live {
        return Ok(Noted::LeaseInvalid);
    }
    let Some(scope) = repo_scope(&b.repo) else {
        return Ok(Noted::BadRepo);
    };
    let linked: Option<bool> = sqlx::query_scalar(INSERT_SQL)
        .bind(&b.lease_id)
        .bind(&scope)
        .bind(&b.branch)
        .bind(&b.head_sha)
        .bind(&b.remote_at)
        .fetch_optional(pool)
        .await?;
    Ok(linked.map_or(Noted::Already, |linked| Noted::New { linked }))
}

/// `POST /agent/pushes`.
pub async fn push_route(
    State(write): State<Arc<PgPool>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(b) = parse_body(parsed.as_ref()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let operator = auth
        .operator
        .as_ref()
        .map(|o| o.id.as_str())
        .unwrap_or_default();
    let refused = |s, code: &str| json_err(s, code, &format!("push not recorded: {code}"));
    let noted = note(&write, &me.id, operator, &b).await;
    if matches!(noted, Ok(Noted::Already | Noted::New { .. })) {
        super::pr_link::pushed(&write, &b).await;
    }
    let (status, linked) = match noted {
        Err(e) => return internal(e),
        Ok(Noted::LeaseInvalid) => return refused(StatusCode::FORBIDDEN, "lease_invalid"),
        Ok(Noted::BadRepo) => return refused(StatusCode::BAD_REQUEST, "bad_repo"),
        Ok(Noted::Already) => (StatusCode::OK, None),
        Ok(Noted::New { linked }) => (StatusCode::CREATED, Some(linked)),
    };
    (
        status,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        json!({ "recorded": true, "linked": linked }).to_string(),
    )
        .into_response()
}

/// 코어 라우터에 합칠 줄 — `merge_closed.rs` 와 같은 길.
pub fn routes(
    write: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .post("/agent/pushes", push_route)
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
    fn the_body_is_read_strictly() {
        let good = json!({
            "leaseId": "11111111-2222-4333-8444-555555555555", "token": "t", "repo": "O/R",
            "branch": "feat/x", "headSha": "a".repeat(40),
        });
        assert_eq!(parse_body(Some(&good)).unwrap().branch, "feat/x");
        for (at, kept) in [
            (json!("2027-01-02T03:04:05Z"), true),
            (json!("yesterday"), false),
            (json!(1), false),
        ] {
            let mut b = good.clone();
            b["remoteAt"] = at;
            assert_eq!(parse_body(Some(&b)).unwrap().remote_at.is_some(), kept);
        }
        for (k, v) in [
            ("leaseId", json!("x")),
            ("token", json!("")),
            ("repo", json!(1)),
            ("branch", json!("a b")),
            ("branch", json!("")),
            ("headSha", json!("A".repeat(40))),
            ("headSha", json!("a".repeat(39))),
        ] {
            let mut bad = good.clone();
            bad[k] = v;
            assert_eq!(parse_body(Some(&bad)), None, "{k}");
        }
        assert_eq!(parse_body(None), None);
    }
}
