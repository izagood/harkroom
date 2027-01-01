//! 서버가 맡는 MCP 로그인의 보관소(303) — 연결·호출용 토큰·「줬다」 기록. HTTP 길은 없고, 부르는 쪽이 트랜잭션을 쥔다.
//!
//! - 값은 [`LoginBox`] 로 봉인해 넣고, 봉투는 용도·주인·공급자·연결·번호에 묶인다([`LoginAad`]).
//! - 갱신([`rotate`])은 지금 번호가 기대한 번호일 때만 먹는다. 앞 호출용 토큰 줄은 만료까지 남는다.
//! - 준 기록([`note_handed`])은 기기 id·토큰 번호를 직접 적고, 지우는 길은 만료 정리([`prune`]) 하나다.
//! - 오류·`Debug` 에 값을 싣지 않는다.
use super::mcp_login_provider::{self as provider, Provider};
use crate::secrets::keyring::{LoginAad, LoginPurpose, SecretBytes, SecretKeyring};
use sqlx::{PgConnection, PgPool};
use std::fmt;
use zeroize::Zeroizing;

/// 쓰기 역할에 있어야 하는 권한. 키 확인(`secrets::verify`)의 권한은 따로다.
pub const MCP_LOGIN_STORE_PRIVILEGES: &[(&str, &str)] = &[
    ("mcp_login", "SELECT"),
    ("mcp_login", "INSERT"),
    ("mcp_login", "UPDATE"),
    ("mcp_login_token", "SELECT"),
    ("mcp_login_token", "INSERT"),
    ("mcp_login_token", "DELETE"),
    ("mcp_login_handed", "SELECT"),
    ("mcp_login_handed", "INSERT"),
    ("mcp_login_handed", "DELETE"),
];

/// 공급자가 수명을 알려 주지 않은 호출용 토큰을 남겨 두는 시간 — 짧게 잡으면 취소할 토큰을 잃으므로 넉넉히 둔다.
pub const UNKNOWN_LIFE_SEC: i64 = 24 * 60 * 60;

/// 원문 값. drop 하면 지우고 `Debug` 는 가린다.
#[derive(Clone)]
pub struct Token(Zeroizing<String>);

impl Token {
    /// 빈 값은 받지 않는다.
    pub fn new(v: String) -> Option<Self> {
        let v = Zeroizing::new(v);
        (!v.is_empty()).then_some(Self(v))
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// 공급자의 답 한 벌.
#[derive(Debug, Clone)]
pub struct Issued {
    pub access: Token,
    /// 호출용 토큰의 남은 수명(초). 답에 없으면 `None`.
    pub access_life_sec: Option<i64>,
    /// 갱신 답에 없으면 앞 갱신용을 그대로 쓴다.
    pub refresh: Option<Token>,
    pub refresh_life_sec: Option<i64>,
}

#[derive(Debug)]
pub enum StoreError {
    Db(sqlx::Error),
    /// 표에 없는 공급자.
    UnknownProvider,
    /// 이 사람에게 이미 살아 있는 연결이 있다.
    AlreadyConnected,
    /// 열리지 않는 값(키가 없거나 줄이 바뀜).
    Unreadable,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "mcp login store: {}", crate::db_trace::kind(e)),
            Self::UnknownProvider => f.write_str("mcp login store: unknown provider"),
            Self::AlreadyConnected => f.write_str("mcp login store: already connected"),
            Self::Unreadable => f.write_str("mcp login store: value does not open"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// 봉인하고 여는 상자 — 비밀 보관소와 같은 키 묶음을 쓰되 봉투가 다르다.
pub struct LoginBox(SecretKeyring);

impl fmt::Debug for LoginBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginBox(<redacted>)")
    }
}

impl LoginBox {
    /// 기동 한 번. 보관소가 꺼졌거나 키가 확인값과 맞지 않으면 `Ok(None)`.
    pub async fn from_env(pool: &PgPool) -> Result<Option<Self>, String> {
        let v = crate::secrets::verify::load_verified_from_env(pool).await?;
        Ok(v.and_then(|v| v.keyring).map(Self))
    }

    /// 아직 쓰는 값이 봉인된 키 가운데 지금 없는 것의 이름 — 옛 키를 뺄 때 이 표들도 비었는지 본다. 비어 있어야 갱신·취소가 다 된다.
    pub async fn missing_keys(&self, c: &mut PgConnection) -> Result<Vec<String>, StoreError> {
        let used: Vec<String> = sqlx::query_scalar(
            "select distinct split_part(v, '.', 2) from ( \
               select unnest(array[refresh_sealed, client_secret_sealed]) as v from mcp_login where ended_at is null \
               union all select sealed from mcp_login_token where expires_at > now() - interval '5 minutes' \
               union all select unnest(array[sealed, client_secret_sealed]) from mcp_login_revoke where state = 'wait') x where v is not null order by 1",
        )
        .fetch_all(c)
        .await?;
        Ok(used
            .into_iter()
            .filter(|k| !self.0.kids().any(|x| x == k))
            .collect())
    }

    pub(super) fn seal(&self, t: &Token, aad: &LoginAad<'_>) -> String {
        self.0.seal_login(t.expose().as_bytes(), aad)
    }

    pub(super) fn open(&self, sealed: &str, aad: &LoginAad<'_>) -> Result<Token, StoreError> {
        let b: SecretBytes = self
            .0
            .open_login(sealed, aad)
            .ok_or(StoreError::Unreadable)?;
        std::str::from_utf8(b.as_bytes())
            .ok()
            .and_then(|s| Token::new(s.to_owned()))
            .ok_or(StoreError::Unreadable)
    }
}

/// 연결 한 줄 — 값은 없다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub owner_account_id: String,
    pub provider: String,
    pub state: String,
    pub client_id: String,
    pub token_no: i64,
}

type LoginRow = (String, String, String, String, String, i64);

fn login_of(r: LoginRow) -> Login {
    Login {
        id: r.0,
        owner_account_id: r.1,
        provider: r.2,
        state: r.3,
        client_id: r.4,
        token_no: r.5,
    }
}

const LOGIN_COLS: &str = "id::text as id, owner_account_id::text as owner_account_id, provider, state, client_id, token_no";

/// 이 사람의 살아 있는 연결. `lock` 이면 끝까지 줄을 잡는다(갱신·끊기·주기가 한 줄로 선다).
pub async fn live(
    c: &mut PgConnection,
    owner_id: &str,
    provider: &str,
    lock: bool,
) -> Result<Option<Login>, StoreError> {
    let sql = format!(
        "select {LOGIN_COLS} from mcp_login \
          where owner_account_id = $1::uuid and provider = $2 and ended_at is null{}",
        if lock { " for update" } else { "" }
    );
    let row: Option<LoginRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(owner_id)
        .bind(provider)
        .fetch_optional(c)
        .await?;
    Ok(row.map(login_of))
}

async fn put_token(
    c: &mut PgConnection,
    b: &LoginBox,
    login: (&str, &str, &Provider),
    no: i64,
    issued: &Issued,
) -> Result<(), StoreError> {
    let (id, owner_id, p) = login;
    let aad = LoginAad {
        purpose: LoginPurpose::Access,
        owner_id,
        provider: p.key,
        row_id: id,
        no,
    };
    sqlx::query(
        "insert into mcp_login_token(login_id, no, owner_account_id, provider, sealed, expires_at, expires_known) \
         values ($1::uuid, $2, $3::uuid, $4, $5, now() + make_interval(secs => $6::float8), $7)",
    )
    .bind(id)
    .bind(no)
    .bind(owner_id)
    .bind(p.key)
    .bind(b.seal(&issued.access, &aad))
    .bind(issued.access_life_sec.unwrap_or(UNKNOWN_LIFE_SEC) as f64)
    .bind(issued.access_life_sec.is_some())
    .execute(c)
    .await?;
    Ok(())
}

/// 새 연결을 적는다. 이미 살아 있는 연결이 있으면 [`StoreError::AlreadyConnected`] — 앞 연결을 끊는 것은 부르는 쪽 몫이다.
pub async fn connect(
    c: &mut PgConnection,
    b: &LoginBox,
    owner_id: &str,
    provider_key: &str,
    client: (&str, Option<&Token>),
    issued: &Issued,
) -> Result<Login, StoreError> {
    let p = provider::find(provider_key).ok_or(StoreError::UnknownProvider)?;
    let (id, owner_id): (String, String) =
        sqlx::query_as("select gen_random_uuid()::text, ($1::uuid)::text")
            .bind(owner_id)
            .fetch_one(&mut *c)
            .await?;
    let aad = |purpose| LoginAad {
        purpose,
        owner_id: &owner_id,
        provider: p.key,
        row_id: &id,
        no: 1,
    };
    let secret = client
        .1
        .map(|t| b.seal(t, &aad(LoginPurpose::ClientSecret)));
    let refresh = issued
        .refresh
        .as_ref()
        .map(|t| b.seal(t, &aad(LoginPurpose::Refresh)));
    let sql = format!(
        "insert into mcp_login(id, owner_account_id, provider, client_id, client_secret_sealed, \
                               refresh_sealed, refresh_no, refresh_expires_at, token_no) \
         values ($1::uuid, $2::uuid, $3, $4, $5, $6, case when $6::text is null then null else 1 end, \
                 case when $6::text is null then null else now() + make_interval(secs => $7::float8) end, 1) \
         on conflict (owner_account_id, provider) where ended_at is null do nothing \
         returning {LOGIN_COLS}"
    );
    let login: Option<LoginRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&id)
        .bind(&owner_id)
        .bind(p.key)
        .bind(client.0)
        .bind(secret)
        .bind(refresh)
        .bind(issued.refresh_life_sec.map(|s| s as f64))
        .fetch_optional(&mut *c)
        .await?;
    let login = login.map(login_of).ok_or(StoreError::AlreadyConnected)?;
    put_token(c, b, (&id, &owner_id, p), 1, issued).await?;
    Ok(login)
}

/// 갱신 결과를 적는다. 지금 번호가 `expected_no` 이고 연결이 살아 있을 때만 먹고, 새 번호를 준다. 아니면 `None` —
/// 받은 토큰을 어떻게 할지는 부르는 쪽이 정한다(버리지 않는다).
pub async fn rotate(
    c: &mut PgConnection,
    b: &LoginBox,
    login_id: &str,
    expected_no: i64,
    issued: &Issued,
) -> Result<Option<i64>, StoreError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "select id::text, owner_account_id::text, provider from mcp_login \
          where id = $1::uuid and token_no = $2 and ended_at is null for update",
    )
    .bind(login_id)
    .bind(expected_no)
    .fetch_optional(&mut *c)
    .await?;
    let Some((id, owner_id, provider_key)) = row else {
        return Ok(None);
    };
    let p = provider::find(&provider_key).ok_or(StoreError::UnknownProvider)?;
    let no = expected_no + 1;
    let refresh = issued.refresh.as_ref().map(|t| {
        b.seal(
            t,
            &LoginAad {
                purpose: LoginPurpose::Refresh,
                owner_id: &owner_id,
                provider: p.key,
                row_id: &id,
                no,
            },
        )
    });
    put_token(c, b, (&id, &owner_id, p), no, issued).await?;
    // 새 갱신용이 없으면 봉투·번호·만료를 모두 앞 것 그대로 둔다.
    sqlx::query(
        "update mcp_login set token_no = $2, refreshed_at = now(), state = 'ok', \
                refresh_sealed = coalesce($3, refresh_sealed), \
                refresh_no = case when $3::text is null then refresh_no else $2 end, \
                refresh_expires_at = case when $3::text is null then refresh_expires_at \
                                          else now() + make_interval(secs => $4::float8) end \
          where id = $1::uuid",
    )
    .bind(&id)
    .bind(no)
    .bind(refresh)
    .bind(issued.refresh_life_sec.map(|s| s as f64))
    .execute(c)
    .await?;
    Ok(Some(no))
}

/// 갱신에 쓰는 값 — 갱신용 토큰과 client secret.
#[derive(Debug)]
pub struct RefreshWith {
    pub refresh: Token,
    pub client_secret: Option<Token>,
}

/// 살아 있는 연결의 갱신용 값을 연다. 연결이 없거나 갱신용이 없으면 `None`.
pub async fn open_refresh(
    c: &mut PgConnection,
    b: &LoginBox,
    login_id: &str,
) -> Result<Option<RefreshWith>, StoreError> {
    let row: Option<(String, String, String, String, i64, Option<String>)> = sqlx::query_as(
        "select id::text, owner_account_id::text, provider, refresh_sealed, refresh_no, client_secret_sealed \
           from mcp_login where id = $1::uuid and ended_at is null and refresh_sealed is not null",
    )
    .bind(login_id)
    .fetch_optional(c)
    .await?;
    let Some((id, owner_id, provider, refresh, no, secret)) = row else {
        return Ok(None);
    };
    let aad = |purpose, no| LoginAad {
        purpose,
        owner_id: &owner_id,
        provider: &provider,
        row_id: &id,
        no,
    };
    Ok(Some(RefreshWith {
        refresh: b.open(&refresh, &aad(LoginPurpose::Refresh, no))?,
        client_secret: secret
            .map(|s| b.open(&s, &aad(LoginPurpose::ClientSecret, 1)))
            .transpose()?,
    }))
}

/// 만료되지 않은 호출용 토큰 하나를 연다. 연결이 끝났어도 줄이 남아 있으면 열린다(취소에 쓴다).
pub async fn open_token(
    c: &mut PgConnection,
    b: &LoginBox,
    login_id: &str,
    no: i64,
) -> Result<Option<Token>, StoreError> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "select login_id::text, owner_account_id::text, provider, sealed from mcp_login_token \
          where login_id = $1::uuid and no = $2 and expires_at > now()",
    )
    .bind(login_id)
    .bind(no)
    .fetch_optional(c)
    .await?;
    let Some((id, owner_id, provider, sealed)) = row else {
        return Ok(None);
    };
    let aad = LoginAad {
        purpose: LoginPurpose::Access,
        owner_id: &owner_id,
        provider: &provider,
        row_id: &id,
        no,
    };
    b.open(&sealed, &aad).map(Some)
}

/// 이 연결의 아직 만료되지 않은 토큰 번호(지금 것과 앞 것).
pub async fn unexpired(c: &mut PgConnection, login_id: &str) -> Result<Vec<i64>, StoreError> {
    Ok(sqlx::query_scalar(
        "select no from mcp_login_token where login_id = $1::uuid and expires_at > now() - interval '5 minutes' order by no",
    )
    .bind(login_id)
    .fetch_all(c)
    .await?)
}

/// 토큰을 받는 자리 — 기기·임대·에이전트.
#[derive(Debug, Clone, Copy)]
pub struct HandedTo<'a> {
    pub operator_id: &'a str,
    pub lease_id: &'a str,
    pub agent_id: &'a str,
}

/// 「줬다」를 적는다. 만료된 토큰이면 적지 않고 `false` — 부르는 쪽은 그때 주지 않는다. 같은 임대에 다시 줘도 한 줄이다.
pub async fn note_handed(
    c: &mut PgConnection,
    login_id: &str,
    no: i64,
    to: HandedTo<'_>,
) -> Result<bool, StoreError> {
    // 이미 있는 줄은 기기가 같을 때만 「적혔다」로 본다 — 기기가 다르면 주지 않는다.
    let n: i64 = sqlx::query_scalar(
        "with t as (select login_id, no, expires_at from mcp_login_token \
                     where login_id = $1::uuid and no = $2 and expires_at > now()), \
              put as (insert into mcp_login_handed(login_id, token_no, operator_id, lease_id, agent_id, expires_at) \
                      select login_id, no, $3::uuid, $4::uuid, $5::uuid, expires_at from t \
                      on conflict (login_id, token_no, lease_id) do nothing returning 1) \
         select (select count(*) from put) + (select count(*) from mcp_login_handed h join t \
                    on h.login_id = t.login_id and h.token_no = t.no \
                  where h.lease_id = $4::uuid and h.operator_id = $3::uuid)",
    )
    .bind(login_id)
    .bind(no)
    .bind(to.operator_id)
    .bind(to.lease_id)
    .bind(to.agent_id)
    .fetch_one(c)
    .await?;
    Ok(n > 0)
}

/// 이 기기에 준 적 있고 아직 만료되지 않은 토큰 — (연결 id, 번호).
pub async fn handed_to_device(
    c: &mut PgConnection,
    operator_id: &str,
) -> Result<Vec<(String, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "select distinct login_id::text, token_no from mcp_login_handed \
          where operator_id = $1::uuid and expires_at > now() - interval '5 minutes' order by 1, 2",
    )
    .bind(operator_id)
    .fetch_all(c)
    .await?)
}

/// 만료되고 5분이 지난 토큰과 그 기록을 지운다 — 이 표들을 지우는 하나뿐인 길이다. 지운 토큰 수를 준다.
pub async fn prune(c: &mut PgConnection) -> Result<u64, StoreError> {
    sqlx::query("delete from mcp_login_handed where expires_at <= now() - interval '5 minutes'")
        .execute(&mut *c)
        .await?;
    let r =
        sqlx::query("delete from mcp_login_token where expires_at <= now() - interval '5 minutes'")
            .execute(c)
            .await?;
    Ok(r.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_errors_never_show_values() {
        let t = |s: &str| Token::new(s.to_owned()).expect("token");
        let issued = Issued {
            access: t("ACCESS-VALUE"),
            access_life_sec: Some(1),
            refresh: Some(t("REFRESH-VALUE")),
            refresh_life_sec: None,
        };
        let with = RefreshWith {
            refresh: t("REFRESH-VALUE"),
            client_secret: Some(t("SECRET-VALUE")),
        };
        let shown = format!(
            "{issued:?} {with:?} {} {} {} {}",
            StoreError::Unreadable,
            StoreError::AlreadyConnected,
            StoreError::UnknownProvider,
            StoreError::Db(sqlx::Error::RowNotFound)
        );
        assert!(!shown.contains("VALUE"), "{shown}");
        assert!(Token::new(String::new()).is_none());
    }
}
