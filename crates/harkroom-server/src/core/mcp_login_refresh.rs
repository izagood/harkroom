//! 서버가 맡는 MCP 로그인의 갱신 — 연결 하나에 한 번에 하나만(304 `mcp_login.refresh_claim`).
//!
//! 1. 줄을 잠그고 차례를 적은 뒤 커밋한다. 요청은 트랜잭션 밖에서 보낸다.
//! 2. 답이 오면 줄을 다시 잠근다. 번호가 그대로이고 연결이 살아 있으면 새 토큰을 적고, 아니면 받은 토큰을 취소 목록에 넣는다.
//!
//! 부른 요청이 끊겨도 받은 토큰을 잃지 않게 전체를 따로 띄워 돌린다.
use super::mcp_login_provider as provider;
use super::mcp_login_revoke as revoke;
use super::mcp_login_store::{self as store, Issued, LoginBox, RefreshWith, StoreError};
use super::mcp_login_wire::{self as wire, Grant, Wire};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;

/// 갱신 차례의 시한 — 요청 시한([`wire::TIMEOUT`])보다 넉넉하다.
pub const CLAIM_SEC: f64 = 60.0;
/// 결과를 모르는 실패 뒤 쉬는 시간.
const BACKOFF_SEC: f64 = 60.0;
/// 턴 임대 상한 — 줄 때 이만큼 남아 있지 않으면 먼저 갱신한다.
pub const LEASE_MAX_SEC: i64 = 70 * 60;
/// 기기가 401 을 알려 왔을 때 갱신하는 가장 짧은 간격.
const REJECT_GAP_SEC: f64 = 600.0;
/// 안 쓰는 연결도 이 날수마다 갱신한다(slack 갱신용 토큰은 30일이면 만료된다).
const IDLE_DAYS: i32 = 7;

#[derive(Clone)]
pub struct Ctx {
    pub pool: PgPool,
    pub b: Arc<LoginBox>,
    pub wire: Wire,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refreshed {
    New(i64),
    /// 이미 다른 번호다 — 요청을 보내지 않았다.
    Already(i64),
    /// 다른 곳이 갱신하는 중.
    Busy,
    /// 다시 로그인해야 한다.
    Relogin,
    /// 끊긴 연결.
    Gone,
    /// 확인 못 함 — 연결은 그대로다.
    Unsure,
}

/// `expected_no` 가 지금 번호일 때만 갱신한다.
pub async fn refresh(ctx: &Ctx, login_id: &str, expected_no: i64) -> Result<Refreshed, StoreError> {
    let (ctx, id) = (ctx.clone(), login_id.to_owned());
    tokio::spawn(async move { run(&ctx, &id, expected_no).await })
        .await
        .unwrap_or(Ok(Refreshed::Unsure))
}

struct Turn {
    claim: String,
    owner_id: String,
    provider: String,
    client_id: String,
    with: RefreshWith,
}

type Row = (
    String,
    String,
    String,
    String,
    i64,
    bool,
    bool,
    bool,
    bool,
    bool,
);

async fn relogin(c: &mut PgConnection, id: &str) -> Result<(), StoreError> {
    sqlx::query(
        "update mcp_login set state = 'relogin', refresh_claim = null, refresh_claim_until = null, refresh_retried = false \
          where id = $1::uuid and ended_at is null",
    )
    .bind(id)
    .execute(c)
    .await?;
    Ok(())
}

async fn claim(
    ctx: &Ctx,
    id: &str,
    expected_no: i64,
) -> Result<Result<Turn, Refreshed>, StoreError> {
    let mut tx = ctx.pool.begin().await?;
    let row: Option<Row> = sqlx::query_as(
        "select owner_account_id::text, provider, client_id, state, token_no, ended_at is not null, \
                refresh_claim is not null, coalesce(refresh_claim_until > now(), false), refresh_retried, \
                coalesce(refresh_not_before > now(), false) \
           from mcp_login where id = $1::uuid for update",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((owner_id, provider, client_id, state, no, ended, claimed, held, retried, wait)) = row
    else {
        return Ok(Err(Refreshed::Gone));
    };
    let stop = if ended {
        Some(Refreshed::Gone)
    } else if no != expected_no {
        Some(Refreshed::Already(no))
    } else if state != "ok" {
        Some(Refreshed::Relogin)
    } else if held {
        Some(Refreshed::Busy)
    } else if wait {
        Some(Refreshed::Unsure)
    } else {
        None
    };
    if let Some(s) = stop {
        return Ok(Err(s));
    }
    let with = store::open_refresh(&mut tx, &ctx.b, id).await?;
    // 보내다 끊긴 갱신을 이미 한 번 다시 보냈거나, 갱신용이 없다.
    let Some(with) = with.filter(|_| !(claimed && retried)) else {
        relogin(&mut tx, id).await?;
        tx.commit().await?;
        return Ok(Err(Refreshed::Relogin));
    };
    let claim: String = sqlx::query_scalar(
        "update mcp_login set refresh_claim = gen_random_uuid(), refresh_retried = $2, \
                refresh_claim_until = now() + make_interval(secs => $3::float8) \
          where id = $1::uuid returning refresh_claim::text",
    )
    .bind(id)
    .bind(claimed)
    .bind(CLAIM_SEC)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(Turn {
        claim,
        owner_id,
        provider,
        client_id,
        with,
    }))
}

async fn run(ctx: &Ctx, id: &str, expected_no: i64) -> Result<Refreshed, StoreError> {
    let turn = match claim(ctx, id, expected_no).await? {
        Ok(t) => t,
        Err(r) => return Ok(r),
    };
    let p = provider::find(&turn.provider).ok_or(StoreError::UnknownProvider)?;
    let mut f = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", turn.with.refresh.expose()),
        ("client_id", turn.client_id.as_str()),
        ("resource", p.mcp_url),
    ];
    if let Some(s) = &turn.with.client_secret {
        f.push(("client_secret", s.expose()));
    }
    let answer = wire::grant_of(&wire::form(&ctx.wire, p, p.token_url, None, &f).await);
    match answer {
        Grant::Issued(issued) => keep(ctx, id, expected_no, &turn, &issued).await,
        Grant::Refused => {
            let n = sqlx::query(
                "update mcp_login set state = 'relogin', refresh_claim = null, refresh_claim_until = null, refresh_retried = false \
                  where id = $1::uuid and ended_at is null and token_no = $2 and refresh_claim = $3::uuid",
            )
            .bind(id)
            .bind(expected_no)
            .bind(&turn.claim)
            .execute(&ctx.pool)
            .await?
            .rows_affected();
            Ok(if n > 0 {
                Refreshed::Relogin
            } else {
                Refreshed::Unsure
            })
        }
        Grant::Unsure => {
            sqlx::query(
                "update mcp_login set refresh_claim = null, refresh_claim_until = null, refresh_retried = false, \
                        refresh_not_before = now() + make_interval(secs => $3::float8) \
                  where id = $1::uuid and refresh_claim = $2::uuid",
            )
            .bind(id)
            .bind(&turn.claim)
            .bind(BACKOFF_SEC)
            .execute(&ctx.pool)
            .await?;
            Ok(Refreshed::Unsure)
        }
    }
}

/// 받은 토큰을 적는다. DB 가 잠깐 안 되면 몇 번 다시 해 본다 — 여기서 잃으면 아무도 모르는 살아 있는 토큰이 남는다.
async fn keep(
    ctx: &Ctx,
    id: &str,
    expected_no: i64,
    turn: &Turn,
    issued: &Issued,
) -> Result<Refreshed, StoreError> {
    let mut wait = Duration::from_millis(200);
    loop {
        match keep_once(ctx, id, expected_no, turn, issued).await {
            Err(StoreError::Db(_)) if wait < Duration::from_secs(10) => {
                tokio::time::sleep(wait).await;
                wait *= 3;
            }
            r => return r,
        }
    }
}

async fn keep_once(
    ctx: &Ctx,
    id: &str,
    expected_no: i64,
    turn: &Turn,
    issued: &Issued,
) -> Result<Refreshed, StoreError> {
    let mut tx = ctx.pool.begin().await?;
    let done = match store::rotate(&mut tx, &ctx.b, id, expected_no, issued).await? {
        Some(no) => {
            sqlx::query(
                "update mcp_login set refresh_claim = null, refresh_claim_until = null, refresh_retried = false, \
                        refresh_not_before = null where id = $1::uuid",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
            Refreshed::New(no)
        }
        None => {
            let login = (
                id,
                turn.owner_id.as_str(),
                turn.provider.as_str(),
                turn.client_id.as_str(),
            );
            revoke::queue_late(
                &mut tx,
                &ctx.b,
                login,
                turn.with.client_secret.as_ref(),
                issued,
            )
            .await?;
            Refreshed::Gone
        }
    };
    tx.commit().await?;
    Ok(done)
}

/// 기기가 「이 토큰이 거절됐다」고 알려 왔다. 지금 번호이고, 그 기기에 실제로 준 것이고, 막 받은 토큰이 아닐 때만 갱신한다.
pub async fn on_rejected(
    ctx: &Ctx,
    login_id: &str,
    no: i64,
    operator_id: &str,
) -> Result<Option<Refreshed>, StoreError> {
    let ok: bool = sqlx::query_scalar(
        "select exists (select 1 from mcp_login l join mcp_login_handed h on h.login_id = l.id and h.token_no = l.token_no \
                         where l.id = $1::uuid and l.token_no = $2 and l.ended_at is null and h.operator_id = $3::uuid \
                           and l.refreshed_at < now() - make_interval(secs => $4::float8))",
    )
    .bind(login_id)
    .bind(no)
    .bind(operator_id)
    .bind(REJECT_GAP_SEC)
    .fetch_one(&ctx.pool)
    .await?;
    if !ok {
        return Ok(None);
    }
    refresh(ctx, login_id, no).await.map(Some)
}

/// 주기 전에 갱신해야 하는가. 수명이 임대 상한보다 짧은 토큰은 절반 넘게 남았으면 그대로 쓴다 — 줄 때마다 갱신하지 않는다.
pub fn needs_refresh(left_sec: i64, life_sec: i64) -> bool {
    left_sec < LEASE_MAX_SEC && (life_sec > LEASE_MAX_SEC || left_sec * 2 < life_sec)
}

/// 안 쓰는 연결의 갱신용 토큰이 만료되지 않게 갱신한다.
pub async fn run_idle(ctx: &Ctx) -> Result<usize, StoreError> {
    let due: Vec<(String, i64)> = sqlx::query_as(
        "select id::text, token_no from mcp_login \
          where ended_at is null and state = 'ok' and refreshed_at < now() - make_interval(days => $1) \
            and coalesce(refresh_not_before <= now(), true) order by refreshed_at limit 20",
    )
    .bind(IDLE_DAYS)
    .fetch_all(&ctx.pool)
    .await?;
    let mut n = 0;
    for (id, no) in due {
        // 연결 하나의 오류로 뒤의 연결을 건너뛰지 않는다. 오류 난 줄이 계속 앞에 서지 않게 잠깐 미룬다.
        match refresh(ctx, &id, no).await {
            Ok(Refreshed::New(_)) => n += 1,
            Ok(_) => {}
            Err(e) => {
                eprintln!("mcp login refresh {id}: {e}");
                let put_off = "update mcp_login set refresh_not_before = now() + interval '1 hour' \
                                where id = $1::uuid and ended_at is null and token_no = $2";
                let r = sqlx::query(put_off).bind(&id).bind(no).execute(&ctx.pool);
                if let Err(e) = r.await {
                    eprintln!("mcp login refresh {id}: {}", crate::db_trace::kind(&e));
                }
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lived_tokens_are_not_refreshed_every_time() {
        assert!(!needs_refresh(43_200, 43_200));
        assert!(needs_refresh(4_000, 43_200));
        assert!(!needs_refresh(3_600, 3_600));
        assert!(!needs_refresh(1_800, 3_600));
        assert!(needs_refresh(1_799, 3_600));
        assert!(Duration::from_secs_f64(CLAIM_SEC) > wire::TIMEOUT * 2);
    }
}
