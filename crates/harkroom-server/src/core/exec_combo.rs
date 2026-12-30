//! API 키 연결(표 `exec_key_link`, migration 185·202)과 실행 자격 관리 길이 같이 쓰는 권한·입력 조각.
//!
//! 파일·형 이름의 `combo` 는 옛 「실행 조합」에서 남은 이름이다 — 조합 자체(하네스 × 모델 × 자격 묶음)의 읽기·쓰기는
//! 걷어 냈고, 자격은 [`super::exec_credential`] 의 자격 줄이 맡는다.
//!
//! - 누가 쓰나: 키 연결 = 소유자·관리자인 **사람**([`can_manage`]). 에이전트 계정·오퍼레이터 토큰으로 선 요청은 전부
//!   거절한다([`is_human`]). MCP 도구로는 내놓지 않는다.
//! - 키 연결은 주소(https)와 **비밀 id**(`secret_id`, 202)만 담는다 — 키 값은 여기 없다. 연결을 만들거나 고치는 사람은
//!   **자기 소유 비밀**만 가리킬 수 있다(`secret.owner_account_id`, 같은 문장에서 본다). `secret_name` 은 그때 베낀 표시용
//!   이름이고 판정에는 쓰지 않는다 — 비밀이 지워지면 `secret_id` 가 null 이 되고, 같은 이름의 새 비밀로 다시 이어지지 않는다.
//! - 키 연결은 **그 비밀의 소유자 것**이다. 관리자라도 남의 비밀을 가리키는 연결은 고치지도 지우지도 못한다.
//! - 쓰기 풀에 [`EXEC_COMBO_PRIVILEGES`]·[`EXEC_COMBO_LOOKUP_PRIVILEGES`] 가 다 있을 때만 `main.rs` 가 길을 붙인다.
//!   HTTP 길은 [`super::exec_combo_routes`] 다(사람만).
use crate::auth::{Account, Auth, Via};
use serde_json::Value;
use sqlx::PgPool;

/// 이 기능이 쓰는 권한 — homelab GRANT 와 같아야 한다. 없으면 켜지 않는다(나머지는 그대로 돈다).
pub const EXEC_COMBO_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_link", "SELECT"),
    ("exec_key_link", "INSERT"),
    ("exec_key_link", "UPDATE"),
    ("exec_key_link", "DELETE"),
];

/// 소유자 판정·감사에 드는 권한 — 키 연결 표 밖의 것. 비밀은 id·이름·소유자 칸만 읽는다(값·판은 읽지 않는다).
pub const EXEC_COMBO_LOOKUP_PRIVILEGES: &[(&str, &str)] = &[
    ("secret.id", "SELECT"),
    ("secret.name", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    // 넣은 키는 전용 길(`exec_key_edit`)로만 고친다.
    ("secret.exec_entered", "SELECT"),
    ("audit_log", "INSERT"),
];

// ---------------------------------------------------------------------------------------------
// 권한
// ---------------------------------------------------------------------------------------------

/// 사람이 직접 선 요청인가 — 계정 종류가 `human` 이고 오퍼레이터 토큰으로 서지 않았다.
pub fn is_human(account: &Account, auth: &Auth) -> bool {
    account.kind == "human" && auth.operator.is_none() && auth.via != Some(Via::Operator)
}

/// 조합·키 연결을 만들고 고칠 수 있나 — 소유자·관리자인 사람만.
pub fn can_manage(account: &Account, auth: &Auth) -> bool {
    is_human(account, auth)
        && account.is_admin
        && matches!(account.role.as_str(), "owner" | "admin")
}

#[derive(Debug)]
pub enum ComboError {
    /// 권한 없음 — 사람이 아니거나, 관리자가 아니거나, 그 에이전트·비밀의 소유자가 아니다. 대상이 없는 것과 구분하지 않는다.
    Forbidden,
    /// 내 에이전트에 내 계정 풀을 넣으려는데, 그 풀이 그 에이전트가 일하는 기기에 없다. 에이전트와 풀이 **둘 다 부른 사람 것일 때만**
    /// 쓴다 — 하나라도 아니면 `Forbidden` 이다(풀이 있다는 것도, 어느 기기에 있는지도 알려 주지 않는다).
    PoolNotOnDevice,
    /// 내 에이전트에 내가 넣은 키를 넣으려는데 부여를 세울 수 없다(기기 판정이 꺼졌거나 이 서버가 그 권한을 갖추지 못함). 줄도 넣지 않는다.
    DeviceGateOff,
    /// 내 에이전트에 내가 넣은 키를 새로 넣으려는데, 그 비밀의 허락이 멈춰 있다. 줄도 넣지 않는다 — 먼저 다시 승인한다.
    GrantSuspended,
    /// 입력이 틀렸다(칸 이름).
    Invalid(&'static str),
    NotFound,
    /// 이름 겹침, 또는 조합이 쓰는 키 연결을 지우려 함.
    Conflict,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ComboError {
    fn from(e: sqlx::Error) -> Self {
        match e.as_database_error().and_then(|d| d.code()).as_deref() {
            // unique_violation · foreign_key_violation
            Some("23505") | Some("23503") => Self::Conflict,
            _ => Self::Db(e),
        }
    }
}

fn manager<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    can_manage(account, auth)
        .then_some(account.id.as_str())
        .ok_or(ComboError::Forbidden)
}

pub(crate) fn human<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    is_human(account, auth)
        .then_some(account.id.as_str())
        .ok_or(ComboError::Forbidden)
}

pub(crate) fn uuid(s: &str, field: &'static str) -> Result<(), ComboError> {
    crate::lists::is_zod_uuid(s)
        .then_some(())
        .ok_or(ComboError::Invalid(field))
}

// ---------------------------------------------------------------------------------------------
// 입력
// ---------------------------------------------------------------------------------------------

/// 앞뒤 공백을 뗀 한 줄 글 — 비거나 `max` 자를 넘거나 제어 문자가 있으면 `None`.
pub(crate) fn label(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    (!t.is_empty() && t.chars().count() <= max && !t.chars().any(char::is_control))
        .then(|| t.to_owned())
}

/// 키 연결 주소 — https 만, 사용자 정보·질의·조각 없음, 경로는 받는다. api connector 의 주소 검증을 그대로 쓴다.
pub fn base_url_ok(s: &str) -> Option<String> {
    super::connectors_upsert::normalize_token_url(s)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLinkInput {
    pub name: String,
    pub base_url: String,
    /// 가리킬 비밀의 id — 이름으로는 받지 않는다.
    pub secret_id: String,
}

impl KeyLinkInput {
    pub fn parse(body: &Value) -> Result<Self, ComboError> {
        let s = |k: &'static str| {
            body.get(k)
                .and_then(Value::as_str)
                .ok_or(ComboError::Invalid(k))
        };
        let secret_id = s("secretId")?;
        uuid(secret_id, "secretId")?;
        Ok(Self {
            name: label(s("name")?, 64).ok_or(ComboError::Invalid("name"))?,
            base_url: base_url_ok(s("baseUrl")?).ok_or(ComboError::Invalid("baseUrl"))?,
            secret_id: secret_id.to_owned(),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------------------------

/// 키 연결 목록. 비밀은 id 와 이름만 나간다 — 이름은 지금 이름이고, 비밀이 지워졌으면(`secretId` null) 베껴 둔 옛 이름이다.
pub const KEY_LINK_LIST_SQL: &str = concat!(
    "select coalesce(json_agg(json_build_object(\
       'id', k.id, 'name', k.name, 'baseUrl', k.base_url, 'secretId', k.secret_id, \
       'secretName', coalesce(s.name, k.secret_name), \
       'createdBy', k.created_by, 'createdAt', ",
    crate::iso!("k.created_at"),
    ") order by k.name), '[]'::json)::text \
       from exec_key_link k left join secret s on s.id = k.secret_id"
);

/// 쓰는 사람(`$1`)이 그 비밀(`$4`, id)의 소유자일 때만 들어간다 — 남의 비밀을 꽂지 못한다. 이름은 그 줄에서 베낀다.
pub const KEY_LINK_INSERT_SQL: &str = "insert into exec_key_link (name, base_url, secret_id, secret_name, created_by) \
     select $2, $3, s.id, s.name, $1::uuid \
       from secret s where s.id = $4::uuid and s.owner_account_id = $1::uuid and not s.exec_entered \
     returning id::text";

/// 고칠 때는 소유자 검사가 둘이다 — 고치는 사람이 **지금 가리키는 비밀**(`cur`)과 **새로 가리킬 비밀**(`s`) 둘 다의 소유자여야 한다.
/// 앞의 것이 없으면 남의 연결을 자기 비밀·자기 주소로 돌려 꽂을 수 있다.
/// 가리키던 비밀이 지워진 연결(`secret_id` null)은 `cur` 가 없어 아무도 고치지 못한다 — 지우고 새로 만든다.
pub const KEY_LINK_UPDATE_SQL: &str = "update exec_key_link k \
        set name = $3, base_url = $4, secret_id = s.id, secret_name = s.name, updated_at = now() \
       from secret s \
      where k.id = $2::uuid \
        and s.id = $5::uuid and s.owner_account_id = $1::uuid and not s.exec_entered \
        and exists (select 1 from secret cur where cur.id = k.secret_id and cur.owner_account_id = $1::uuid and not cur.exec_entered) \
     returning k.id::text";

pub const KEY_LINK_EXISTS_SQL: &str =
    "select exists (select 1 from exec_key_link where id = $1::uuid)";

/// 지우는 사람(`$1`)이 그 연결이 가리키는 비밀의 소유자일 때만 지운다. 가리키던 비밀이 이미 지워진 연결(주인 없는 줄)은
/// 관리자 누구나 치울 수 있다 — 남의 비밀이 **있는** 연결만 막는다.
pub const KEY_LINK_DELETE_SQL: &str = "delete from exec_key_link k \
      where k.id = $2::uuid \
        and not exists (select 1 from secret s where s.id = k.secret_id and s.owner_account_id <> $1::uuid)";

// ---------------------------------------------------------------------------------------------
// 읽기·쓰기
// ---------------------------------------------------------------------------------------------

async fn json_rows(
    pool: &PgPool,
    sql: &'static str,
    arg: Option<&str>,
) -> Result<Vec<Value>, ComboError> {
    let q = sqlx::query_scalar::<_, String>(sql);
    let text = match arg {
        Some(a) => q.bind(a).fetch_one(pool).await?,
        None => q.fetch_one(pool).await?,
    };
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// 키 연결 목록 — 관리자만.
pub async fn list_key_links(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
) -> Result<Vec<Value>, ComboError> {
    manager(account, auth)?;
    json_rows(pool, KEY_LINK_LIST_SQL, None).await
}

/// 키 연결 만들기. 가리키는 비밀이 쓰는 사람 소유가 아니면(또는 없으면) `Forbidden` — 둘을 구분해 알려 주지 않는다.
pub async fn create_key_link(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    input: &KeyLinkInput,
) -> Result<String, ComboError> {
    let actor = manager(account, auth)?;
    sqlx::query_scalar::<_, String>(KEY_LINK_INSERT_SQL)
        .bind(actor)
        .bind(&input.name)
        .bind(&input.base_url)
        .bind(&input.secret_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ComboError::Forbidden)
}

pub async fn update_key_link(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    id: &str,
    input: &KeyLinkInput,
) -> Result<(), ComboError> {
    let actor = manager(account, auth)?;
    uuid(id, "id")?;
    let hit = sqlx::query_scalar::<_, String>(KEY_LINK_UPDATE_SQL)
        .bind(actor)
        .bind(id)
        .bind(&input.name)
        .bind(&input.base_url)
        .bind(&input.secret_id)
        .fetch_optional(pool)
        .await?;
    if hit.is_some() {
        return Ok(());
    }
    Err(missing_or_forbidden(pool, KEY_LINK_EXISTS_SQL, id).await?)
}

/// 키 연결 지우기. 자격 줄이 쓰고 있으면 `Conflict`, 남의 비밀을 가리키는 연결이면 `Forbidden`.
pub async fn delete_key_link(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    id: &str,
) -> Result<(), ComboError> {
    let actor = manager(account, auth)?;
    uuid(id, "id")?;
    let n = sqlx::query(KEY_LINK_DELETE_SQL)
        .bind(actor)
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected();
    if n > 0 {
        return Ok(());
    }
    Err(missing_or_forbidden(pool, KEY_LINK_EXISTS_SQL, id).await?)
}

/// 쓰기가 한 줄도 못 건드렸을 때 — 줄이 있으면 소유자 조건에 걸린 것(`Forbidden`), 없으면 `NotFound`.
async fn missing_or_forbidden(
    pool: &PgPool,
    exists_sql: &'static str,
    id: &str,
) -> Result<ComboError, ComboError> {
    let exists: bool = sqlx::query_scalar(exists_sql)
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(if exists {
        ComboError::Forbidden
    } else {
        ComboError::NotFound
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(kind: &str, role: &str) -> Account {
        Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: kind.into(),
            is_admin: matches!(role, "owner" | "admin"),
            role: role.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    fn via(v: Via) -> Auth {
        Auth {
            via: Some(v),
            ..Auth::default()
        }
    }

    fn lazy_pool() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://u@127.0.0.1:1/none")
            .expect("lazy pool")
    }

    #[test]
    fn only_human_owner_or_admin_manages() {
        for v in [Via::Session, Via::Pat] {
            assert!(can_manage(&account("human", "owner"), &via(v)));
            assert!(can_manage(&account("human", "admin"), &via(v)));
            assert!(!can_manage(&account("human", "member"), &via(v)));
            assert!(!can_manage(&account("human", "guest"), &via(v)));
            // 에이전트 계정은 역할이 무엇이든 못 쓴다.
            assert!(!can_manage(&account("agent", "admin"), &via(v)));
            assert!(!is_human(&account("agent", "member"), &via(v)));
        }
        // 오퍼레이터 토큰으로 선 요청은 계정이 사람이어도 거절한다.
        assert!(!can_manage(&account("human", "owner"), &via(Via::Operator)));
        let with_operator = Auth {
            operator: Some(crate::auth::Operator {
                id: "o".into(),
                owner_account_id: "a".into(),
                name: "n".into(),
            }),
            via: Some(Via::Pat),
            ..Auth::default()
        };
        assert!(!is_human(&account("human", "owner"), &with_operator));
        // is_admin 과 role 이 어긋난 줄은 관리자로 치지 않는다.
        let mut odd = account("human", "member");
        odd.is_admin = true;
        assert!(!can_manage(&odd, &via(Via::Session)));
    }

    /// 권한 거절은 DB 에 닿기 전에 난다 — 닿았다면 연결 실패(`Db`)가 났을 것이다.
    #[tokio::test]
    async fn writes_refuse_before_touching_the_db() {
        let pool = lazy_pool();
        let id = "00000000-0000-4000-8000-000000000002";
        let link = KeyLinkInput::parse(
            &json!({"name": "k", "baseUrl": "https://api.example.com/v1", "secretId": id}),
        )
        .unwrap();
        let forbidden = |r: Result<(), ComboError>| matches!(r, Err(ComboError::Forbidden));
        // 에이전트 계정(관리자 역할이어도)·일반 사람 → 키 연결 전부 거절.
        for (acct, auth) in [
            (account("agent", "admin"), via(Via::Pat)),
            (account("human", "member"), via(Via::Session)),
            (account("human", "owner"), via(Via::Operator)),
        ] {
            assert!(forbidden(
                create_key_link(&pool, &acct, &auth, &link).await.map(drop)
            ));
            assert!(forbidden(
                update_key_link(&pool, &acct, &auth, id, &link).await
            ));
            assert!(forbidden(delete_key_link(&pool, &acct, &auth, id).await));
            assert!(forbidden(
                list_key_links(&pool, &acct, &auth).await.map(drop)
            ));
        }
    }

    #[test]
    fn key_link_writes_require_owning_the_secret() {
        for sql in [KEY_LINK_INSERT_SQL, KEY_LINK_UPDATE_SQL] {
            assert!(sql.contains("s.owner_account_id = $1::uuid"), "{sql}");
        }
        // 고치기·지우기는 **지금 가리키는 비밀**의 소유자도 본다 — 남의 연결을 돌려 꽂거나 지우지 못한다.
        assert!(
            KEY_LINK_UPDATE_SQL
                .contains("cur.id = k.secret_id and cur.owner_account_id = $1::uuid")
        );
        assert!(
            KEY_LINK_DELETE_SQL.contains("s.id = k.secret_id and s.owner_account_id <> $1::uuid")
        );
    }

    #[test]
    fn key_link_input_checks_url_and_secret_id() {
        let sid = "00000000-0000-4000-8000-000000000009";
        let ok = |url: &str, secret: &str| {
            KeyLinkInput::parse(&json!({"name": " k ", "baseUrl": url, "secretId": secret}))
        };
        let v = ok("https://api.example.com/v1", sid).unwrap();
        assert_eq!(v.name, "k");
        assert_eq!(v.base_url, "https://api.example.com/v1");
        assert_eq!(v.secret_id, sid);
        for bad in [
            "http://api.example.com/v1",
            "https://user:pw@api.example.com",
            "https://api.example.com/v1?key=1",
            "https://api.example.com/a/../b",
            "ftp://api.example.com",
            "api.example.com",
            "",
        ] {
            assert!(
                matches!(ok(bad, sid), Err(ComboError::Invalid("baseUrl"))),
                "{bad}"
            );
        }
        // 비밀은 id 로만 받는다 — 이름을 넣으면 거절한다.
        for bad in ["", "openai-key", "not-a-uuid"] {
            assert!(
                matches!(
                    ok("https://api.example.com", bad),
                    Err(ComboError::Invalid("secretId"))
                ),
                "{bad}"
            );
        }
        assert!(matches!(
            KeyLinkInput::parse(
                &json!({"name": "k", "baseUrl": "https://api.example.com", "secretName": "key"})
            ),
            Err(ComboError::Invalid("secretId"))
        ));
    }

    #[test]
    fn privileges_cover_the_key_link_table_only() {
        for (t, _) in EXEC_COMBO_PRIVILEGES {
            assert_eq!(*t, "exec_key_link");
        }
        // 걷어 낸 조합 표·스레드 지정 표의 권한은 더 요구하지 않는다(그 GRANT 가 사라져도 이 길은 뜬다).
        for (t, _) in EXEC_COMBO_LOOKUP_PRIVILEGES {
            assert!(!t.contains("exec_combo") && !t.starts_with("thread_agent_model"));
        }
        // 오퍼레이터 코어 권한 묶음에 넣지 않는다 — GRANT 가 늦어도 나머지는 떠야 한다.
        for (t, _) in crate::write::OPERATOR_PRIVILEGES {
            assert!(!t.contains("exec_"));
        }
    }
}
