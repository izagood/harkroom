//! 외부 실행 에이전트에게 이벤트를 보내는 워커와 기한 훑기.
//!
//! - **보내기**: 때가 된 줄 하나를 봇 → 허용 → 이벤트(`for update skip locked`) 순서로 잠그고, 보내기 직전 다시 확인한 뒤
//!   `sending` 으로 커밋하고 나서 보낸다. 서버가 여럿이어도 한 줄을 둘이 보내지 않는다. 그래서 문지기 없이 돈다.
//! - 웹훅 본문은 `{"event_id": …}` 뿐이다. 글 내용은 상대가 봇 입구로 읽어 갈 때 권한을 다시 보고 준다.
//! - **2xx 만 성공이다.** 쓰기 시작한 뒤 끊긴 것([`Outcome::Uncertain`])과 `sending` 에서 멈춘 것은 상대가 받았을 수 있어 다시
//!   보내지 않고 답을 기다린다.
//! - **기한**: 접수 뒤 3분 동안 답이 없으면 줄과 알림으로 알린다. 7일 지난 줄은 전체 스위치가 꺼져 있어도 지운다.
//! - 주소·키·상대의 응답은 로그에 남기지 않는다.
use super::{GateResult, run_gated};
use crate::core::external_agent::{can, lock_bot, on};
use crate::core::external_line::{self, State};
use crate::core::external_live::{self, Purpose, live, lock_allow};
use crate::core::external_seal::{Sealed, WebhookBox};
use crate::core::external_webhook::{Outcome, post_json};
use crate::write::{AuditEntry, record_audit};
use bytes::Bytes;
use serde_json::json;
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// 놓친 줄을 집는 훑기.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(5);
pub const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// 한 번 훑을 때 보내는 수.
const BATCH: usize = 50;
/// 첫 시도까지 모두 4번.
const RETRY_SECONDS: [i32; 3] = [10, 60, 300];
/// 잇단 실패가 이만큼이면 봇을 멈춘다.
const PAUSE_AFTER: i32 = 5;

/// 보내기·줄 쓰기·기한에 드는 권한([`crate::core::external_write::WRITE_PRIVILEGES`] 와 함께).
pub const WORKER_PRIVILEGES: &[(&str, &str)] = &[
    ("external_agent", "SELECT"),
    ("external_agent.state", "UPDATE"),
    ("external_agent.paused_reason", "UPDATE"),
    ("external_agent.consecutive_failures", "UPDATE"),
    ("external_agent.updated_at", "UPDATE"),
    ("external_agent_channel", "SELECT"),
    ("external_agent_channel.ended_at", "UPDATE"),
    ("external_delivery", "SELECT"),
    ("external_delivery.status", "UPDATE"),
    ("external_delivery.reason", "UPDATE"),
    ("external_delivery.attempts", "UPDATE"),
    ("external_delivery.next_attempt_at", "UPDATE"),
    ("external_delivery.locked_until", "UPDATE"),
    ("external_delivery.first_sent_at", "UPDATE"),
    ("external_delivery.answer_due_at", "UPDATE"),
    ("external_delivery.last_http_status", "UPDATE"),
    ("external_delivery.line_message_id", "UPDATE"),
];
pub const PRUNE_PRIVILEGES: &[(&str, &str)] = &[
    ("external_delivery", "SELECT"),
    ("external_delivery", "DELETE"),
];

/// 보내는 길 — 운영은 [`Webhook`], 시험은 가짜.
pub trait Send1: Send + Sync + 'static {
    fn send<'a>(
        &'a self,
        url: &'a str,
        key: &'a str,
        body: Bytes,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>>;
}

pub struct Webhook;

impl Send1 for Webhook {
    fn send<'a>(
        &'a self,
        url: &'a str,
        key: &'a str,
        body: Bytes,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        Box::pin(post_json(url, key, body))
    }
}

pub struct Worker {
    pool: PgPool,
    seal: Arc<WebhookBox>,
    sender: Arc<dyn Send1>,
}

struct Claimed {
    id: String,
    agent: String,
    event: String,
    attempt: i16,
    version: i32,
    sealed: Sealed,
}

enum Claim {
    Send(Claimed),
    /// 취소했거나 다른 워커가 잡았다.
    Skip,
}

impl Worker {
    pub fn new(pool: PgPool, seal: Arc<WebhookBox>, sender: Arc<dyn Send1>) -> Self {
        Self { pool, seal, sender }
    }

    /// 한 번 훑는다. 보낸 수. 전체 스위치가 꺼져 있으면 아무것도 하지 않는다.
    pub async fn sweep(&self) -> sqlx::Result<usize> {
        if !on() {
            return Ok(0);
        }
        self.recover().await?;
        self.expire().await?;
        let due: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "select id::text, agent_id::text, allow_id::text from external_delivery \
              where status = 'queued' and next_attempt_at <= now() order by next_attempt_at, id limit $1",
        )
        .bind(BATCH as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut n = 0;
        for (id, agent, allow) in due {
            let Claim::Send(c) = self.claim(&id, &agent, allow.as_deref()).await? else {
                continue;
            };
            n += 1;
            let out = match self.seal.open(&c.agent, c.version, &c.sealed) {
                Some(o) => {
                    let body = Bytes::from(json!({ "event_id": c.event }).to_string());
                    self.sender.send(&o.url, &o.key, body).await
                }
                None => Outcome::Rejected("key_unreadable"),
            };
            self.settle(&c, out).await?;
        }
        Ok(n)
    }

    async fn claim(&self, id: &str, agent: &str, allow: Option<&str>) -> sqlx::Result<Claim> {
        let mut tx = self.pool.begin().await?;
        lock_bot(&mut tx, agent, false).await?;
        if let Some(a) = allow {
            lock_allow(&mut tx, a).await?;
        }
        let mine: Option<i32> = sqlx::query_scalar(
            "select 1 from external_delivery where id = $1::uuid and status = 'queued' and next_attempt_at <= now() \
              for update skip locked",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if mine.is_none() {
            return Ok(Claim::Skip);
        }
        if let Err(why) = live(&mut tx, id, Purpose::Send).await? {
            // 훑는 사이 스위치가 꺼졌으면 그대로 둔다 — 다시 켰을 때 나이로 가른다.
            if why == "switch_off" {
                return Ok(Claim::Skip);
            }
            sqlx::query(
                "update external_delivery set status = 'canceled', reason = $2, locked_until = null where id = $1::uuid",
            )
            .bind(id)
            .bind(why)
            .execute(&mut *tx)
            .await?;
            external_line::set(&mut tx, id, State::Canceled, false).await?;
            tx.commit().await?;
            return Ok(Claim::Skip);
        }
        let (event, attempt): (String, i16) = sqlx::query_as(
            "update external_delivery set status = 'sending', attempts = attempts + 1, \
                    first_sent_at = coalesce(first_sent_at, now()), locked_until = now() + interval '30 seconds' \
              where id = $1::uuid returning event_id, attempts",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let (url, key, version): (Option<String>, Option<String>, i32) = sqlx::query_as(
            "select webhook_url_sealed, webhook_key_sealed, webhook_version from external_agent where account_id = $1::uuid",
        )
        .bind(agent)
        .fetch_one(&mut *tx)
        .await?;
        if attempt == 1 {
            external_line::set(&mut tx, id, State::Waiting, false).await?;
        }
        tx.commit().await?;
        Ok(Claim::Send(Claimed {
            id: id.to_owned(),
            agent: agent.to_owned(),
            event,
            attempt,
            version,
            sealed: Sealed {
                url: url.unwrap_or_default(),
                key: key.unwrap_or_default(),
            },
        }))
    }

    /// 보낸 결과를 적는다. 그 사이 답이 왔으면(`answered`) 상태는 건드리지 않는다.
    async fn settle(&self, c: &Claimed, out: Outcome) -> sqlx::Result<()> {
        let http = match out {
            Outcome::Status(s) => Some(s as i16),
            _ => None,
        };
        let (status, reason) = match out {
            Outcome::Status(200..=299) => ("accepted", None),
            Outcome::Uncertain(_) => ("uncertain", None),
            Outcome::Status(401 | 403) => ("failed", Some("key_rejected")),
            Outcome::Status(429 | 500..=599) | Outcome::NotSent(_)
                if (c.attempt as usize) <= RETRY_SECONDS.len() =>
            {
                ("queued", None)
            }
            Outcome::NotSent(_) => ("failed", Some("unreachable")),
            Outcome::Status(_) => ("failed", Some("http_error")),
            Outcome::Rejected(r) => ("failed", Some(r)),
        };
        let wait = RETRY_SECONDS
            .get((c.attempt as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0);
        let mut tx = self.pool.begin().await?;
        lock_bot(&mut tx, &c.agent, true).await?;
        let moved = sqlx::query(
            "update external_delivery set status = $2, reason = $3, last_http_status = $4, locked_until = null, \
                    next_attempt_at = case when $2 = 'queued' then now() + make_interval(secs => $5::int) else next_attempt_at end, \
                    answer_due_at = case when $2 in ('accepted', 'uncertain') then now() + interval '3 minutes' end \
              where id = $1::uuid and status = 'sending' and attempts = $6",
        )
        .bind(&c.id)
        .bind(status)
        .bind(reason)
        .bind(http)
        .bind(wait)
        .bind(c.attempt)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        let mut paused: Option<String> = None;
        if status == "accepted" {
            sqlx::query(
                "update external_agent set consecutive_failures = 0 where account_id = $1::uuid and consecutive_failures <> 0",
            )
            .bind(&c.agent)
            .execute(&mut *tx)
            .await?;
        } else if status == "failed" && moved {
            // 보내는 사이 주소·키를 새로 넣었으면 옛 키의 실패로 새 키를 멈추지 않는다.
            paused = sqlx::query_scalar(
                "with n as (update external_agent set consecutive_failures = consecutive_failures + 1, updated_at = now() \
                             where account_id = $1::uuid and webhook_version = $3 returning account_id, consecutive_failures, state) \
                 select case when n.state <> 'on' then null when $2 then 'key_rejected' \
                             when n.consecutive_failures >= $4 then 'repeated_failure' end from n",
            )
            .bind(&c.agent)
            .bind(reason == Some("key_rejected"))
            .bind(c.version)
            .bind(PAUSE_AFTER)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
            if let Some(why) = &paused {
                sqlx::query(
                    "update external_agent set state = 'paused', paused_reason = $2 where account_id = $1::uuid",
                )
                .bind(&c.agent)
                .bind(why)
                .execute(&mut *tx)
                .await?;
            }
            external_line::set(&mut tx, &c.id, State::Failed, true).await?;
        }
        tx.commit().await?;
        if let Some(why) = paused {
            record_audit(
                &self.pool,
                AuditEntry {
                    action: "external_agent.paused",
                    actor_id: None,
                    actor_handle: None,
                    target: Some(&c.agent),
                    ip: None,
                    detail: json!({ "reason": why }),
                },
            )
            .await;
        }
        Ok(())
    }

    /// 보내다 멈춘 줄 — 이미 갔을 수 있으니 다시 보내지 않고 답을 기다린다.
    async fn recover(&self) -> sqlx::Result<u64> {
        Ok(sqlx::query(
            "update external_delivery set status = 'uncertain', locked_until = null, answer_due_at = now() + interval '3 minutes' \
              where id in (select id from external_delivery where status = 'sending' and locked_until < now() for update skip locked)",
        )
        .execute(&self.pool)
        .await?
        .rows_affected())
    }

    /// 3분 동안 답이 없는 줄을 한 번 알린다. 답과 겹치면 이벤트 줄 잠금이 한쪽만 통과시킨다.
    pub async fn expire(&self) -> sqlx::Result<u64> {
        let due: Vec<String> = sqlx::query_scalar(
            "select id::text from external_delivery where status in ('accepted', 'uncertain') and answer_due_at <= now() \
              order by answer_due_at limit 100",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut n = 0;
        for id in due {
            let mut tx = self.pool.begin().await?;
            let moved = sqlx::query(
                "update external_delivery set status = 'no_answer' \
                  where id = $1::uuid and status in ('accepted', 'uncertain') and answer_due_at <= now()",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if moved == 1 {
                external_line::set(&mut tx, &id, State::NoAnswer, true).await?;
                n += 1;
            }
            tx.commit().await?;
        }
        Ok(n)
    }
}

/// 7일 지난 줄을 지운다. 전체 스위치를 보지 않는다.
pub async fn prune(pool: &PgPool) -> sqlx::Result<u64> {
    Ok(
        sqlx::query("delete from external_delivery where created_at < now() - interval '7 days'")
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// 기동 한 번. 권한이 모자라거나 비밀 보관소의 키를 못 쓰면 그 일만 띄우지 않는다.
pub async fn load(write: Option<&PgPool>) {
    let Some(pool) = write else { return };
    if can(pool, "cleanup", &[PRUNE_PRIVILEGES]).await {
        spawn_prune(pool.clone(), pool.clone());
    }
    let Ok(Some(seal)) = WebhookBox::from_env(pool).await else {
        eprintln!("front: external agents delivery off — secret store has no usable key");
        return;
    };
    if can(
        pool,
        "delivery",
        &[
            WORKER_PRIVILEGES,
            crate::core::external_write::WRITE_PRIVILEGES,
        ],
    )
    .await
    {
        spawn(Worker::new(pool.clone(), Arc::new(seal), Arc::new(Webhook)));
    }
}

pub fn spawn(worker: Worker) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(SWEEP_INTERVAL) => {}
                _ = external_live::QUEUED.notified() => {}
            }
            if let Err(e) = worker.sweep().await {
                eprintln!(
                    "loop external.delivery: failed ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    })
}

/// 7일 정리 — 뜨자마자 한 번, 그 뒤 한 시간마다. 문지기 이름 `external.prune`.
pub fn spawn_prune(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PRUNE_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let p = &pool;
            let r = run_gated(&gate, "external.prune", || async move {
                prune(p).await.map(|_| ())
            })
            .await;
            if let GateResult::Gate(e) | GateResult::Sweep(e) = r {
                eprintln!(
                    "loop external.prune: failed ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    })
}
