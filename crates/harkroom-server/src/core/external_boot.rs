//! 외부 실행 에이전트의 기동 배선. 권한을 부분마다 확인해, 모자란 부분만 끄고 까닭을 한 줄 남긴다. 전체 스위치는 여기서 보지 않는다 —
//! 켜고 끄는 것은 돌면서 본다.
use super::external_admin::{ADMIN_PRIVILEGES, AdminState};
use super::external_bot::{AUTH_PRIVILEGES, BotState, HTTPS_ENV, HttpsCheck, https_check};
use super::external_live::{RECORD_PRIVILEGES, set_ready};
use super::external_seal::WebhookBox;
use super::external_tools::TOOL_PRIVILEGES;
use super::external_write::WRITE_PRIVILEGES;
use super::msg_post::{MESSAGE_POST_SEQUENCE_PRIVILEGES, PostState};
use crate::loops::external_delivery as worker;
use crate::trust_proxy::TrustProxy;
use crate::write::missing_in;
use sqlx::PgPool;
use std::sync::Arc;

async fn can(pool: &PgPool, what: &str, need: &[&[(&str, &str)]]) -> bool {
    let all: Vec<(&str, &str)> = need.iter().flat_map(|p| p.iter().copied()).collect();
    match missing_in(pool, &all, MESSAGE_POST_SEQUENCE_PRIVILEGES).await {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: external agents {what} off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: external agents {what} off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    }
}

pub async fn load(
    read: &PgPool,
    write: Option<&PgPool>,
    trust: &Arc<TrustProxy>,
) -> (Option<Arc<BotState>>, Option<Arc<AdminState>>) {
    let Some(pool) = write else {
        return (None, None);
    };
    set_ready(can(pool, "calls", &[RECORD_PRIVILEGES]).await);
    if can(pool, "cleanup", &[worker::PRUNE_PRIVILEGES]).await {
        worker::spawn_prune(pool.clone(), pool.clone());
    }
    let https = https_check(std::env::var(HTTPS_ENV).ok().as_deref());
    let bot = match https {
        Err(why) => {
            eprintln!("front: external agents entry off — {why}");
            None
        }
        Ok(https) => can(
            pool,
            "entry",
            &[AUTH_PRIVILEGES, TOOL_PRIVILEGES, WRITE_PRIVILEGES],
        )
        .await
        .then(|| {
            if https == HttpsCheck::Off {
                eprintln!(
                    "front: external agents entry — plain http is not refused ({HTTPS_ENV}=off)"
                );
            }
            Arc::new(BotState {
                pool: pool.clone(),
                trust: trust.clone(),
                https,
                limiter: Default::default(),
                reads: Default::default(),
            })
        }),
    };
    let seal = match WebhookBox::from_env(pool).await {
        Ok(Some(b)) => Arc::new(b),
        Ok(None) => {
            eprintln!("front: external agents settings off — secret store has no usable key");
            return (bot, None);
        }
        Err(e) => {
            eprintln!("front: external agents settings off — {e}");
            return (bot, None);
        }
    };
    if can(
        pool,
        "delivery",
        &[worker::WORKER_PRIVILEGES, WRITE_PRIVILEGES],
    )
    .await
    {
        worker::spawn(worker::Worker::new(
            pool.clone(),
            seal.clone(),
            Arc::new(worker::Webhook),
        ));
    }
    let admin = can(pool, "settings", &[ADMIN_PRIVILEGES]).await.then(|| {
        Arc::new(AdminState {
            post: PostState {
                read: read.clone(),
                write: pool.clone(),
                implicit_ok: false,
            },
            seal,
            trust: trust.clone(),
            public_url: std::env::var("HARKROOM_PUBLIC_URL")
                .ok()
                .filter(|u| !u.is_empty()),
        })
    });
    (bot, admin)
}
