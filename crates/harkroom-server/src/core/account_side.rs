//! 실행 자격 줄(구독 풀·API 키·기기 로그인)의 「회사 / 개인」 표시 — `exec_credential.account_side`(325).
//!
//! - 비어 있으면 「표시 없음」이다. 서버는 이름이나 주소로 짐작하지 않는다 — 사람이 적은 것만 안다.
//! - **바꾸는 것은 그 줄의 주인이 로그인한 앱에서만** 된다([`set`]). 에이전트·API 토큰·오퍼레이터는 거절이고 MCP 도구는 없다. 관리자도 남의
//!   줄은 못 바꾼다: 어느 계정인지는 주인만 안다. 주인 = 풀·기기 로그인은 `owner_account_id`, 키는 그 비밀의 주인.
//! - 기기를 가리지 않는 로컬 줄에는 적지 못한다. 그 줄은 언제나 「표시 없음」이다.
//! - 읽기는 자격 줄 목록의 `accountSide` 로 나간다. 주인과 관리자에게만 싣는다([`super::exec_credential`]).
//! - [`crosses`] 는 에이전트의 「쓰는 차례」를 바꿀 때 회사와 개인을 넘나드는지 답한다. **모르면 `None`** 이고, 부르는 쪽은 `Some(false)` 일
//!   때만 묻지 않고 바꾼다.
//! - 이 표시는 턴이 쓸 자격을 고르는 데 쓰이지 않는다.
use super::decide_routes::human_session;
use super::exec_combo::{ComboError, uuid};
use super::exec_combo_routes::{ExecComboState, audit, body_json, fail};
use super::exec_credential::{ALLOW_LOCK_SQL, CREDENTIAL_EXISTS_SQL};
use crate::auth::{Account, Auth, RequireAccount};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;

/// 표시를 바꾸는 길이 자격 길([`super::exec_credential`])보다 더 쓰는 권한. 없으면 `main.rs` 가 이 길만 붙이지 않는다.
/// [`crosses`] 의 줄 잠금(`for share`)도 이 권한으로 선다.
pub const PRIVILEGES: &[(&str, &str)] = &[("exec_credential.account_side", "UPDATE")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Company,
    Personal,
}

impl Side {
    pub const fn as_str(self) -> &'static str {
        match self {
            Side::Company => "company",
            Side::Personal => "personal",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "company" => Some(Side::Company),
            "personal" => Some(Side::Personal),
            _ => None,
        }
    }
}

/// 본문 `{ "accountSide": "company" | "personal" | null }`. 칸이 빠진 것은 「표시 지우기」로 읽지 않는다. 다른 칸은 받지 않는다.
pub fn parse_body(body: &Value) -> Result<Option<Side>, ComboError> {
    let bad = ComboError::Invalid("accountSide");
    match body.as_object() {
        Some(o) if o.keys().any(|k| k != "accountSide") => Err(ComboError::Invalid("body")),
        Some(o) => match o.get("accountSide") {
            Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Side::parse(s).map(Some).ok_or(bad),
            _ => Err(bad),
        },
        None => Err(ComboError::Invalid("body")),
    }
}

/// 사람 `$1` 이 주인인 줄 `$2` 의 표시를 `$3` 으로. 종류와 앞 표시를 돌려준다(감사에 적는다).
pub const SET_SQL: &str = "with old as ( \
         select c.id, c.kind, c.account_side from exec_credential c \
          where c.id = $2::uuid and ( \
            (c.kind = 'key' and exists (select 1 from exec_key_link k join secret s on s.id = k.secret_id \
               where k.id = c.key_link_id and s.owner_account_id = $1::uuid)) \
            or ((c.kind = 'pool' or (c.kind = 'local' and c.operator_id is not null)) \
               and c.owner_account_id = $1::uuid)) \
          for update of c \
       ) \
       update exec_credential c set account_side = $3::text from old where c.id = old.id \
       returning old.kind, old.account_side";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub kind: String,
    pub before: Option<String>,
}

/// 표시 바꾸기. 로그인한 사람이 아니거나 그 줄의 주인이 아니면 `Forbidden`, 줄이 없으면 `NotFound`.
pub async fn set(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    id: &str,
    side: Option<Side>,
) -> Result<Changed, ComboError> {
    if !human_session(account, auth) {
        return Err(ComboError::Forbidden);
    }
    uuid(id, "id")?;
    let done: Option<(String, Option<String>)> = sqlx::query_as(SET_SQL)
        .bind(&account.id)
        .bind(id)
        .bind(side.map(Side::as_str))
        .fetch_optional(pool)
        .await?;
    if let Some((kind, before)) = done {
        return Ok(Changed { kind, before });
    }
    let exists: bool = sqlx::query_scalar(CREDENTIAL_EXISTS_SQL)
        .bind(id)
        .fetch_one(pool)
        .await?;
    Err(match exists {
        true => ComboError::Forbidden,
        false => ComboError::NotFound,
    })
}

/// `PUT /exec/credentials/{id}/account-side`. 감사에는 종류와 앞뒤 표시만 싣는다(줄·풀 이름 없음).
pub async fn set_route(
    State(st): State<Arc<ExecComboState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    // 본문보다 먼저 본다 — 못 쓰는 계정에게 본문 오류를 알려 주지 않는다.
    if !human_session(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let side = match body_json(&raw).and_then(|b| parse_body(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match set(&st.write, &me, &auth, &id, side).await {
            Ok(was) => {
                let after = side.map(Side::as_str);
                if was.before.as_deref() != after {
                    let detail = json!({ "kind": was.kind, "before": was.before, "after": after });
                    let action = "exec.credential.side_set";
                    audit(&st, &parts, &me, action, &id, detail).await;
                }
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

/// 바꾸기 앞뒤에 쓰는 줄들의 표시로 가른다. 한쪽이라도 줄이 없거나 표시 없는 줄이 섞이면 모른다(`None`).
/// 앞뒤를 합쳐서 본다 — 이미 회사와 개인이 섞인 에이전트는 차례만 바꿔도 다른 쪽 계정으로 돌 수 있다.
pub fn judge(before: &[Option<Side>], after: &[Option<Side>]) -> Option<bool> {
    let first = (*before.first()?)?;
    after.first()?;
    let mut crosses = false;
    for side in before.iter().chain(after) {
        crosses |= (*side)? != first;
    }
    Some(crosses)
}

/// 에이전트 `$1` 이 지금 쓰는 줄과, 바꾼 뒤 쓸 줄 `$2`. 표시는 `$3` 이 주인인 줄의 것만 준다. 표시가 판정과 쓰기 사이에 바뀌지 않게 줄을 잠근다.
const SIDES_SQL: &str = "select c.id::text, \
            case when (case when c.kind = 'key' then exists (select 1 from exec_key_link k join secret s on s.id = k.secret_id \
                              where k.id = c.key_link_id and s.owner_account_id = $3::uuid) \
                            else c.owner_account_id = $3::uuid end) then c.account_side end, \
            exists (select 1 from agent_exec_credential a where a.agent_id = $1::uuid and a.credential_id = c.id) \
       from exec_credential c \
      where c.id = any ($2::uuid[]) \
         or c.id in (select a.credential_id from agent_exec_credential a where a.agent_id = $1::uuid) \
      order by c.id for share of c";

/// 에이전트의 「쓰는 차례」를 `after` 로 바꾸면 회사와 개인을 넘나드나. `Some(false)` 같은 쪽 · `Some(true)` 넘는다 · `None` 모른다.
/// `person`(지정한 사람)이 주인이 아닌 줄은 표시 없음으로 센다 — 남이 적은 표시에 기대지 않고, 답으로 그 표시를 알려 주지도 않는다.
/// 차례를 쓰는 트랜잭션에서 부른다 — 그 에이전트의 차례 쓰기를 트랜잭션 끝까지 줄 세운다. id 는 부르는 쪽이 uuid 인지 본 뒤 넘긴다.
pub async fn crosses(
    conn: &mut PgConnection,
    agent: &str,
    person: &str,
    after: &[String],
) -> sqlx::Result<Option<bool>> {
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent)
        .execute(&mut *conn)
        .await?;
    let rows: Vec<(String, Option<String>, bool)> = sqlx::query_as(SIDES_SQL)
        .bind(agent)
        .bind(after)
        .bind(person)
        .fetch_all(&mut *conn)
        .await?;
    let side = |s: &Option<String>| s.as_deref().and_then(Side::parse);
    let before: Vec<_> = rows.iter().filter(|r| r.2).map(|r| side(&r.1)).collect();
    // 없는 줄은 표시 없음으로 센다.
    let next: Vec<_> = after
        .iter()
        .map(|id| {
            let row = rows.iter().find(|r| r.0.eq_ignore_ascii_case(id));
            row.and_then(|r| side(&r.1))
        })
        .collect();
    Ok(judge(&before, &next))
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: Option<Side> = Some(Side::Company);
    const P: Option<Side> = Some(Side::Personal);

    #[test]
    fn only_a_fully_marked_single_side_is_known_not_to_cross() {
        for (before, after, want) in [
            (vec![C], vec![C, C], Some(false)),
            (vec![P, P], vec![P], Some(false)),
            (vec![C], vec![P], Some(true)),
            (vec![P], vec![P, C], Some(true)),
            // 이미 섞여 있으면 한쪽만 남겨도 넘는 것이다.
            (vec![C, P], vec![C], Some(true)),
            (vec![C, P], vec![P, C], Some(true)),
            (vec![None], vec![C], None),
            (vec![C], vec![None], None),
            (vec![C, None], vec![C], None),
            (vec![C], vec![P, None], None),
            (vec![None], vec![None], None),
            // 지금 쓰는 줄이나 바꾼 뒤의 줄이 하나도 없다.
            (vec![], vec![C], None),
            (vec![C], vec![], None),
            (vec![], vec![], None),
        ] {
            assert_eq!(judge(&before, &after), want, "{before:?} -> {after:?}");
        }
    }

    #[test]
    fn body_takes_one_known_mark_or_an_explicit_null() {
        assert_eq!(parse_body(&json!({"accountSide": "company"})).unwrap(), C);
        assert_eq!(parse_body(&json!({"accountSide": "personal"})).unwrap(), P);
        assert_eq!(parse_body(&json!({"accountSide": null})).unwrap(), None);
        for bad in [
            json!({}),
            json!([]),
            json!({"accountSide": ""}),
            json!({"accountSide": "Company"}),
            json!({"accountSide": "none"}),
            json!({"accountSide": true}),
            json!({"accountSide": "company", "name": "x"}),
        ] {
            assert!(parse_body(&bad).is_err(), "{bad}");
        }
    }
}
