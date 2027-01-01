//! 취소 목록 — 거둔 토큰을 공급자에 취소해 달라고 부탁하고, 끝나거나 만료될 때까지 이어 간다(304 `mcp_login_revoke`).
//!
//! - 적는 것([`end_login`]·[`end_account`]·[`queue_device`]·[`queue_late`])은 거두는 트랜잭션 안에서, 보내는 것([`run_due`])은 밖에서 한다.
//!   서버가 도중에 다시 떠도 목록이 남아 이어 간다.
//! - 기기 회수는 지금 토큰을 그 기기에 준 적이 있으면 먼저 갱신하고 옛 것만 취소한다. 갱신이 실패해도 취소는 한다.
//! - 만료는 5분 넉넉히 본다(`mcp_login_store::prune` 과 같다) — 받은 때와 적은 때가 어긋나도 아직 살아 있는 토큰을 놓치지 않는다.
//! - 목록에 든 번호는 다시 주지 않는다([`listed`]).
use super::mcp_login_provider as provider;
use super::mcp_login_refresh::{self as refresh, Ctx, Refreshed};
use super::mcp_login_store::{
    self as store, Issued, Login, LoginBox, StoreError, Token, UNKNOWN_LIFE_SEC,
};
use super::mcp_login_wire::{self as wire, Revoked};
use crate::secrets::keyring::{LoginAad, LoginPurpose};
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// 이 프로세스가 서버 로그인을 다루는가(`mcp_login_routes::load`) — 꺼져 있으면 표에 권한이 없을 수 있어 아래 두 길은 아무것도 하지 않는다.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn activate() {
    ACTIVE.store(true, Relaxed);
}

pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

fn db_only(e: StoreError) -> sqlx::Error {
    match e {
        StoreError::Db(e) => e,
        e => sqlx::Error::Protocol(e.to_string()),
    }
}

/// 기기를 거두는 트랜잭션에서, 기기 줄을 고친 **뒤에** 부른다 — 토큰을 주는 쪽은 같은 줄을 잡으므로 겹쳐 준 토큰도 목록에 든다.
pub async fn on_device_revoked(c: &mut PgConnection, operator_id: &str) -> sqlx::Result<()> {
    if active() {
        queue_device(c, operator_id).await.map_err(db_only)?;
    }
    Ok(())
}

/// 계정을 지우는 트랜잭션에서, 계정 줄을 잡은 **뒤에** 부른다. 그 사람의 기기에는 그 사람의 토큰만 가므로 기기마다 따로 적지 않는다.
pub async fn on_account_deleted(c: &mut PgConnection, owner_id: &str) -> sqlx::Result<()> {
    if active() {
        end_account(c, owner_id).await.map_err(db_only)?;
    }
    Ok(())
}

/// 살아 있는 호출용 토큰이 하나도 없을 때 갱신용 취소를 시도해 볼 시간.
const REFRESH_ONLY_SEC: f64 = 600.0;
/// 끝난 줄을 화면용으로 남기는 날수.
const KEEP_DAYS: i32 = 30;
/// 한 번 돌 때 보내는 취소 수.
const BATCH: usize = 50;

/// 연결 하나를 끝내고 살아 있는 토큰 전부를 목록에 옮긴다. 줄은 부르는 쪽이 `for update` 로 쥐고 있다.
async fn end(c: &mut PgConnection, login: &Login, reason: &str) -> Result<(), StoreError> {
    sqlx::query(
        "insert into mcp_login_revoke(login_id, token_no, what, owner_account_id, provider, client_id, sealed, reason, expires_at, client_secret_sealed) \
         select login_id, no, 'access', owner_account_id, provider, $2, sealed, $3, expires_at, \
                (select client_secret_sealed from mcp_login where id = $1::uuid) \
           from mcp_login_token where login_id = $1::uuid and expires_at > now() - interval '5 minutes' \
         on conflict do nothing",
    )
    .bind(&login.id)
    .bind(&login.client_id)
    .bind(reason)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "insert into mcp_login_revoke(login_id, token_no, what, owner_account_id, provider, client_id, sealed, reason, client_secret_sealed, expires_at) \
         select id, refresh_no, 'refresh', owner_account_id, provider, client_id, refresh_sealed, $2, client_secret_sealed, \
                coalesce((select max(t.expires_at) from mcp_login_token t where t.login_id = l.id and t.expires_at > now() - interval '5 minutes'), \
                         now() + make_interval(secs => $3::float8)) \
           from mcp_login l where id = $1::uuid and refresh_sealed is not null \
         on conflict do nothing",
    )
    .bind(&login.id)
    .bind(reason)
    .bind(REFRESH_ONLY_SEC)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "update mcp_login set state = 'ended', ended_at = now(), refresh_sealed = null, refresh_no = null, \
                refresh_expires_at = null, client_secret_sealed = null, refresh_claim = null, refresh_claim_until = null \
          where id = $1::uuid",
    )
    .bind(&login.id)
    .execute(c)
    .await?;
    Ok(())
}

/// 이 사람의 연결 하나를 끊는다. 없으면 `false`.
pub async fn end_login(
    c: &mut PgConnection,
    owner_id: &str,
    provider: &str,
    reason: &str,
) -> Result<bool, StoreError> {
    let Some(login) = store::live(c, owner_id, provider, true).await? else {
        return Ok(false);
    };
    end(c, &login, reason).await?;
    Ok(true)
}

/// 계정 삭제 — 연결 전부를 끊고 진행 중인 로그인도 지운다.
pub async fn end_account(c: &mut PgConnection, owner_id: &str) -> Result<(), StoreError> {
    sqlx::query("delete from mcp_login_pending where account_id = $1::uuid")
        .bind(owner_id)
        .execute(&mut *c)
        .await?;
    sqlx::query("delete from mcp_login_use where owner_account_id = $1::uuid")
        .bind(owner_id)
        .execute(&mut *c)
        .await?;
    for p in provider::PROVIDERS {
        end_login(c, owner_id, p.key, "account").await?;
    }
    Ok(())
}

/// 기기 회수·교체 — 그 기기에 준 적 있고 살아 있는 호출용 토큰을 목록에 적는다. 기기 줄을 거두는 같은 트랜잭션에서 부른다.
pub async fn queue_device(c: &mut PgConnection, operator_id: &str) -> Result<u64, StoreError> {
    let r = sqlx::query(
        "insert into mcp_login_revoke(login_id, token_no, what, owner_account_id, provider, client_id, sealed, reason, operator_id, expires_at, client_secret_sealed) \
         select t.login_id, t.no, 'access', t.owner_account_id, t.provider, l.client_id, t.sealed, 'device', $1::uuid, t.expires_at, l.client_secret_sealed \
           from mcp_login_token t join mcp_login l on l.id = t.login_id \
          where t.expires_at > now() - interval '5 minutes' \
            and exists (select 1 from mcp_login_handed h where h.operator_id = $1::uuid and h.login_id = t.login_id and h.token_no = t.no) \
         on conflict do nothing",
    )
    .bind(operator_id)
    .execute(c)
    .await?;
    Ok(r.rows_affected())
}

/// 이 서버가 꺼져 있던 동안(또는 꺼진 다른 서버에서) 거둔 기기의 산 토큰과 지운 계정의 연결을 목록에 넣는다. 넣은 것이 있던 기기·계정 수를 준다.
pub async fn catch_up(pool: &sqlx::PgPool) -> Result<usize, StoreError> {
    let devices: Vec<String> = sqlx::query_scalar(
        "select distinct h.operator_id::text from mcp_login_handed h \
          where h.expires_at > now() - interval '5 minutes' \
            and not exists (select 1 from operator o where o.id = h.operator_id and o.revoked_at is null) \
            and exists (select 1 from mcp_login_token t where t.login_id = h.login_id and t.no = h.token_no) \
            and not exists (select 1 from mcp_login_revoke r where r.login_id = h.login_id and r.token_no = h.token_no and r.what = 'access' \
                             and (r.operator_id = h.operator_id or r.operator_id is null))",
    )
    .fetch_all(pool)
    .await?;
    for d in &devices {
        queue_device(&mut *pool.acquire().await?, d).await?;
    }
    let owners: Vec<String> = sqlx::query_scalar(
        "select distinct l.owner_account_id::text from mcp_login l where l.ended_at is null \
            and not exists (select 1 from account a where a.id = l.owner_account_id and a.deleted_at is null)",
    )
    .fetch_all(pool)
    .await?;
    for o in &owners {
        let mut tx = pool.begin().await?;
        end_account(&mut tx, o).await?;
        tx.commit().await?;
    }
    Ok(devices.len() + owners.len())
}

/// 끊긴 뒤에 도착한 토큰을 버리지 않고 목록에 넣는다. 번호는 연결의 번호와 겹치지 않게 음수다.
pub async fn queue_late(
    c: &mut PgConnection,
    b: &LoginBox,
    login: (&str, &str, &str, &str),
    secret: Option<&Token>,
    issued: &Issued,
) -> Result<(), StoreError> {
    let (login_id, owner_id, provider, client_id) = login;
    let (row_id, owner_id, no): (String, String, i64) = sqlx::query_as(
        "select ($1::uuid)::text, ($2::uuid)::text, -1 - floor(random() * 1e15)::bigint",
    )
    .bind(login_id)
    .bind(owner_id)
    .fetch_one(&mut *c)
    .await?;
    let life = issued.access_life_sec.unwrap_or(UNKNOWN_LIFE_SEC) as f64;
    let secret = secret.map(|s| {
        let aad = LoginAad {
            purpose: LoginPurpose::ClientSecret,
            owner_id: &owner_id,
            provider,
            row_id: &row_id,
            no: 1,
        };
        b.seal(s, &aad)
    });
    for (what, purpose, t) in [
        ("access", LoginPurpose::Access, Some(&issued.access)),
        ("refresh", LoginPurpose::Refresh, issued.refresh.as_ref()),
    ] {
        let Some(t) = t else { continue };
        let aad = LoginAad {
            purpose,
            owner_id: &owner_id,
            provider,
            row_id: &row_id,
            no,
        };
        sqlx::query(
            "insert into mcp_login_revoke(login_id, token_no, what, owner_account_id, provider, client_id, sealed, reason, expires_at, client_secret_sealed) \
             values ($1::uuid, $2, $3, $4::uuid, $5, $6, $7, 'late', now() + make_interval(secs => $8::float8), $9)",
        )
        .bind(&row_id)
        .bind(no)
        .bind(what)
        .bind(&owner_id)
        .bind(provider)
        .bind(client_id)
        .bind(b.seal(t, &aad))
        .bind(life)
        .bind(&secret)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// 취소 목록에 오른 적이 있는 번호인가 — 그렇다면 다시 주지 않는다.
pub async fn listed(c: &mut PgConnection, login_id: &str, no: i64) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from mcp_login_revoke where login_id = $1::uuid and what = 'access' and token_no = $2)",
    )
    .bind(login_id)
    .bind(no)
    .fetch_one(c)
    .await?)
}

type Item = (
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
);

/// 만료된 줄을 닫고, 보낼 때가 된 취소를 보낸다. 끝낸(취소됨·받아 주지 않음) 수를 준다.
pub async fn run_due(ctx: &Ctx) -> Result<usize, StoreError> {
    let mut c = ctx.pool.acquire().await?;
    let expired: Vec<(String, String)> = sqlx::query_as(
        "update mcp_login_revoke set state = 'expired', sealed = null, client_secret_sealed = null, ended_at = now() \
          where state = 'wait' and expires_at <= now() - interval '5 minutes' returning id::text, provider",
    )
    .fetch_all(&mut *c)
    .await?;
    // 취소하지 못한 채 만료된 것은 화면에 없을 수 있어 여기에 남긴다.
    for (id, provider) in &expired {
        eprintln!("mcp login revoke {id}: {provider} token expired before it could be revoked");
    }
    sqlx::query("delete from mcp_login_revoke where ended_at < now() - make_interval(days => $1) and expires_at < now()")
        .bind(KEEP_DAYS)
        .execute(&mut *c)
        .await?;
    drop(c);
    let mut ended = 0;
    for _ in 0..BATCH {
        // 보내기 전에 다음 시각을 적는다 — 서버 둘이 같은 줄을 잡지 않고, 죽어도 다시 온다.
        let item: Option<Item> = sqlx::query_as(
            "update mcp_login_revoke r set tries = tries + 1, \
                    next_try_at = now() + make_interval(secs => least(30 * power(2, least(tries, 10)), 900)::float8) \
              where id = (select id from mcp_login_revoke where state = 'wait' and next_try_at <= now() and expires_at > now() - interval '5 minutes' \
                           order by next_try_at limit 1 for update skip locked) \
              returning id::text, login_id::text, token_no, what, owner_account_id::text, provider, client_id, sealed, reason, client_secret_sealed",
        )
        .fetch_optional(&ctx.pool)
        .await?;
        let Some(item) = item else { break };
        // 줄 하나의 오류가 나머지 취소를 세우지 않는다 — 다음 시각에 다시 온다.
        match send(ctx, &item).await {
            Ok(true) => ended += 1,
            Ok(false) => {}
            Err(e) => eprintln!("mcp login revoke {}: {e}", item.0),
        }
    }
    Ok(ended)
}

async fn send(ctx: &Ctx, item: &Item) -> Result<bool, StoreError> {
    let (id, login_id, no, what, owner_id, provider_key, client_id, sealed, reason, secret) = item;
    let p = provider::find(provider_key).ok_or(StoreError::UnknownProvider)?;
    let is_refresh = what == "refresh";
    if reason == "device" {
        // 번호가 이미 바뀌었으면 갱신은 요청 없이 끝난다. 다른 곳이 갱신하는 중이면 그 결과를 보고 다시 온다.
        // 갱신이 오류여도 취소는 보낸다.
        let r = refresh::refresh(ctx, login_id, *no).await;
        if let Err(e) = &r {
            eprintln!("mcp login revoke {id}: refresh failed: {e}");
        }
        if let Ok(Refreshed::Busy) = r {
            sqlx::query("update mcp_login_revoke set next_try_at = now() + interval '5 seconds' where id = $1::uuid")
                .bind(id)
                .execute(&ctx.pool)
                .await?;
            return Ok(false);
        }
    }
    let aad = LoginAad {
        purpose: if is_refresh {
            LoginPurpose::Refresh
        } else {
            LoginPurpose::Access
        },
        owner_id,
        provider: p.key,
        row_id: login_id,
        no: *no,
    };
    let token = match ctx.b.open(sealed, &aad) {
        Ok(t) => t,
        // 이 줄 하나 때문에 나머지 취소가 서지 않게 넘어간다 — 만료까지 다시 온다.
        Err(e) => {
            eprintln!("mcp login revoke {id}: {e}");
            return Ok(false);
        }
    };
    // 열리지 않으면 secret 없이 보낸다.
    let secret = secret.as_ref().and_then(|s| {
        let aad = LoginAad {
            purpose: LoginPurpose::ClientSecret,
            owner_id,
            provider: p.key,
            row_id: login_id,
            no: 1,
        };
        ctx.b.open(s, &aad).ok()
    });
    let client = (client_id.as_str(), secret.as_ref());
    let state = match wire::revoke(&ctx.wire, p, &token, client, is_refresh).await {
        Revoked::Done => "done",
        // 갱신용은 받아 주지 않으면 바로 지운다. 호출용은 만료까지 다시 시도한다.
        Revoked::Refused if is_refresh => "refused",
        Revoked::Refused | Revoked::Unsure => return Ok(false),
    };
    sqlx::query(
        "update mcp_login_revoke set state = $2, sealed = null, client_secret_sealed = null, ended_at = now() where id = $1::uuid and state = 'wait'",
    )
    .bind(id)
    .bind(state)
    .execute(&ctx.pool)
    .await?;
    Ok(true)
}
