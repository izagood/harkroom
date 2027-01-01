//! 서버가 맡는 MCP 로그인의 시작과 끝(304 `mcp_login_pending`). 앱이 브라우저를 열고, localhost 로 받은 코드를 서버에 넘긴다.
//!
//! - 돌아올 주소는 서버가 만든 `http://localhost:<포트>/callback` 하나다.
//! - state 는 계정과 **로그인 세션**에 묶고, 코드를 토큰으로 바꾸기 전에 지운다(한 번). 로그아웃하면 그 세션이 없어 끝낼 수 없다.
//! - verifier 는 서버 밖으로 나가지 않는다.
use super::mcp_login_provider::{self as provider, Provider};
use super::mcp_login_refresh::Ctx;
use super::mcp_login_revoke as revoke;
use super::mcp_login_store::{self as store, Issued, StoreError, Token};
use super::mcp_login_wire::{self as wire, Grant};
use crate::secrets::keyring::{LoginAad, LoginPurpose};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use url::Url;

/// 시작한 로그인을 끝낼 수 있는 시간.
pub const PENDING_SEC: i32 = 600;

/// 로그인하는 사람 — 계정과 그 로그인 세션.
#[derive(Debug, Clone)]
pub struct Person {
    pub account_id: String,
    pub session_hash: String,
}

#[derive(Debug)]
pub enum FlowError {
    Store(StoreError),
    UnknownProvider,
    BadPort,
    /// 이 공급자의 클라이언트 id 가 서버에 없다.
    NoClient,
    /// 시작한 적 없거나, 다른 세션이거나, 늦었거나, 이미 썼다.
    BadState,
    /// 공급자가 코드를 거절했다.
    Refused,
    /// 공급자에게 닿지 못했거나 모르는 답.
    Upstream,
}

impl From<StoreError> for FlowError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<sqlx::Error> for FlowError {
    fn from(e: sqlx::Error) -> Self {
        Self::Store(e.into())
    }
}

#[derive(Debug)]
pub struct Started {
    pub auth_url: String,
    /// 앱이 돌아온 state 와 견준다.
    pub state: Token,
}

fn random() -> Token {
    let mut b = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut b[..]).expect("os random");
    Token::new(URL_SAFE_NO_PAD.encode(&b[..])).expect("not empty")
}

fn challenge(verifier: &Token) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.expose().as_bytes()))
}

async fn register(
    ctx: &Ctx,
    p: &Provider,
    redirect: &str,
) -> Result<(String, Option<Token>), FlowError> {
    let url = p.register_url.ok_or(FlowError::NoClient)?;
    let body = json!({
        "client_name": "Harkroom", "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    let (status, body) = wire::json(&ctx.wire, p, url, None, &body)
        .await
        .ok_or(FlowError::Upstream)?;
    let b: Value = serde_json::from_slice(&body).map_err(|_| FlowError::Upstream)?;
    match b["client_id"].as_str() {
        Some(id) if (200..300).contains(&status) && !id.is_empty() => Ok((
            id.to_owned(),
            b["client_secret"]
                .as_str()
                .and_then(|s| Token::new(s.to_owned())),
        )),
        _ => Err(FlowError::Upstream),
    }
}

/// 로그인을 시작한다. `client_id` 는 서버 설정의 것이고, 없으면 서버가 스스로 등록하는 공급자만 된다.
pub async fn start(
    ctx: &Ctx,
    who: &Person,
    provider_key: &str,
    port: u16,
    client_id: Option<&str>,
) -> Result<Started, FlowError> {
    let p = provider::find(provider_key).ok_or(FlowError::UnknownProvider)?;
    if port < 1024 {
        return Err(FlowError::BadPort);
    }
    let redirect = format!("http://localhost:{port}/callback");
    let (client_id, secret) = match client_id {
        Some(id) => (id.to_owned(), None),
        None => register(ctx, p, &redirect).await?,
    };
    let (verifier, state) = (random(), random());
    let mut tx = ctx.pool.begin().await?;
    let (login_id, owner_id): (String, String) =
        sqlx::query_as("select gen_random_uuid()::text, ($1::uuid)::text")
            .bind(&who.account_id)
            .fetch_one(&mut *tx)
            .await?;
    let aad = |purpose| LoginAad {
        purpose,
        owner_id: &owner_id,
        provider: p.key,
        row_id: &login_id,
        no: 0,
    };
    // 같은 도구의 앞 시도와 늦은 것을 치운다.
    sqlx::query(
        "delete from mcp_login_pending where expires_at <= now() or (account_id = $1::uuid and provider = $2)",
    )
    .bind(&owner_id)
    .bind(p.key)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into mcp_login_pending(state_hash, account_id, session_hash, provider, login_id, verifier_sealed, client_id, \
                                       client_secret_sealed, redirect_uri, expires_at) \
         values ($1, $2::uuid, $3, $4, $5::uuid, $6, $7, $8, $9, now() + make_interval(secs => $10))",
    )
    .bind(crate::auth::hash_token(state.expose()))
    .bind(&owner_id)
    .bind(&who.session_hash)
    .bind(p.key)
    .bind(&login_id)
    .bind(ctx.b.seal(&verifier, &aad(LoginPurpose::Verifier)))
    .bind(&client_id)
    .bind(secret.as_ref().map(|s| ctx.b.seal(s, &aad(LoginPurpose::ClientSecret))))
    .bind(&redirect)
    .bind(f64::from(PENDING_SEC))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut url = Url::parse(p.authorize_url).map_err(|_| FlowError::UnknownProvider)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state.expose())
        .append_pair("resource", p.mcp_url)
        .append_pair("scope", p.scope);
    Ok(Started {
        auth_url: url.into(),
        state,
    })
}

/// 코드를 토큰으로 바꿔 저장한다. 부른 요청이 끊겨도 받은 토큰을 잃지 않게 따로 띄운다.
pub async fn finish(
    ctx: &Ctx,
    who: &Person,
    provider_key: &str,
    state: Token,
    code: Token,
) -> Result<store::Login, FlowError> {
    let p = provider::find(provider_key).ok_or(FlowError::UnknownProvider)?;
    let (ctx, who) = (ctx.clone(), who.clone());
    tokio::spawn(async move { exchange(&ctx, &who, p, &state, &code).await })
        .await
        .unwrap_or(Err(FlowError::Upstream))
}

async fn exchange(
    ctx: &Ctx,
    who: &Person,
    p: &Provider,
    state: &Token,
    code: &Token,
) -> Result<store::Login, FlowError> {
    // 지우기가 곧 쓰기다 — 같은 state 를 둘이 가져가지 못한다.
    let row: Option<(String, String, String, String, Option<String>, String)> = sqlx::query_as(
        "delete from mcp_login_pending \
          where state_hash = $1 and account_id = $2::uuid and session_hash = $3 and provider = $4 and expires_at > now() \
          returning login_id::text, account_id::text, verifier_sealed, client_id, client_secret_sealed, redirect_uri",
    )
    .bind(crate::auth::hash_token(state.expose()))
    .bind(&who.account_id)
    .bind(&who.session_hash)
    .bind(p.key)
    .fetch_optional(&ctx.pool)
    .await?;
    let (login_id, owner_id, verifier, client_id, secret, redirect) =
        row.ok_or(FlowError::BadState)?;
    let aad = |purpose| LoginAad {
        purpose,
        owner_id: &owner_id,
        provider: p.key,
        row_id: &login_id,
        no: 0,
    };
    let verifier = ctx.b.open(&verifier, &aad(LoginPurpose::Verifier))?;
    let secret = secret
        .map(|s| ctx.b.open(&s, &aad(LoginPurpose::ClientSecret)))
        .transpose()?;
    let mut f = vec![
        ("grant_type", "authorization_code"),
        ("code", code.expose()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.expose()),
        ("resource", p.mcp_url),
    ];
    if let Some(s) = &secret {
        f.push(("client_secret", s.expose()));
    }
    let issued = match wire::grant_of(&wire::form(&ctx.wire, p, p.token_url, None, &f).await) {
        Grant::Issued(i) => i,
        Grant::Refused => return Err(FlowError::Refused),
        Grant::Unsure => return Err(FlowError::Upstream),
    };
    let row = (login_id.as_str(), owner_id.as_str(), client_id.as_str());
    keep(ctx, who, p, row, secret.as_ref(), &issued).await
}

/// 받은 토큰을 적는다. 잠깐 안 되거나 다른 로그인과 겹치면 다시 해 보고, 그래도 안 되면 취소 목록에 넣는다 — 아무도 모르는 산 토큰을 남기지 않는다.
async fn keep(
    ctx: &Ctx,
    who: &Person,
    p: &Provider,
    row: (&str, &str, &str),
    secret: Option<&Token>,
    issued: &Issued,
) -> Result<store::Login, FlowError> {
    let mut wait = Duration::from_millis(200);
    let failed = loop {
        match save(ctx, who, p, row, secret, issued).await {
            Err(FlowError::Store(StoreError::Db(_) | StoreError::AlreadyConnected))
                if wait < Duration::from_secs(10) => {}
            Err(e @ FlowError::Store(_)) => break e,
            r => return r,
        }
        tokio::time::sleep(wait).await;
        wait *= 3;
    };
    let late = async {
        let mut c = ctx.pool.acquire().await?;
        revoke::queue_late(&mut c, &ctx.b, (row.0, row.1, p.key, row.2), secret, issued).await
    };
    if let Err(e) = late.await {
        eprintln!("mcp login: a token could neither be stored nor queued for revoke: {e}");
    }
    Err(failed)
}

/// 시간이 지난 시작 줄을 지운다.
pub async fn prune(c: &mut sqlx::PgConnection) -> Result<(), StoreError> {
    sqlx::query("delete from mcp_login_pending where expires_at <= now()")
        .execute(c)
        .await?;
    Ok(())
}

async fn save(
    ctx: &Ctx,
    who: &Person,
    p: &Provider,
    row: (&str, &str, &str),
    secret: Option<&Token>,
    issued: &Issued,
) -> Result<store::Login, FlowError> {
    let (login_id, owner_id, client_id) = row;
    let mut tx = ctx.pool.begin().await?;
    // 계정 삭제·로그아웃과 겹치면 둘 중 하나가 기다린다. 그 사이 사라졌으면 받은 토큰은 취소 목록으로 간다.
    let alive: Option<bool> = sqlx::query_scalar(
        "select true from account a join session s on s.account_id = a.id \
          where a.id = $1::uuid and a.deleted_at is null and a.disabled_at is null \
            and s.token_hash = $2 and s.expires_at > now() for share",
    )
    .bind(owner_id)
    .bind(&who.session_hash)
    .fetch_optional(&mut *tx)
    .await?;
    if alive.is_none() {
        let late = (login_id, owner_id, p.key, client_id);
        revoke::queue_late(&mut tx, &ctx.b, late, secret, issued).await?;
        tx.commit().await?;
        return Err(FlowError::BadState);
    }
    // 다시 로그인하면 앞 연결의 토큰도 취소한다.
    revoke::end_login(&mut tx, owner_id, p.key, "disconnect").await?;
    let login = store::connect(
        &mut tx,
        &ctx.b,
        owner_id,
        p.key,
        (client_id, secret),
        issued,
    )
    .await?;
    tx.commit().await?;
    Ok(login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc7636() {
        let v = Token::new("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned()).unwrap();
        assert_eq!(challenge(&v), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_ne!(random().expose(), random().expose());
        assert_eq!(random().expose().len(), 43);
    }
}
