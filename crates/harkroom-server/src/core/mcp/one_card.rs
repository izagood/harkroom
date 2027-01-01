//! 같은 권한 요청은 카드 한 장 — [`super::permission_request::accept`] 가 쓴다.
//!
//! - **같은 요청**: 에이전트·종류·대상·채널이 같고, 허가를 가르는 칸(시킨 사람·위치)도 같은 것. 하나라도 다르면 허락이 닿는 곳이 달라
//!   카드를 따로 세운다.
//! - 같은 스레드면 있던 카드를 가리킨다([`Same::waiting_here`]).
//! - 다른 스레드면 카드 대신 그 카드의 거울을 세운다([`point_at`]). 원래 카드가 정해지거나 닫히면
//!   [`crate::core::ask_sync::sync_ask_mirrors`] 가 거울도 닫고 거울을 세운 턴의 에이전트를 그 스레드에서 깨운다. 채널 전체에 7일 통하는
//!   도구 허가만 이렇게 묶는다 — 명령·머지 승인은 스레드나 위임장에 묶여, 한 카드의 답이 다른 스레드에 통하지 않는다.
//! - 거울은 허락을 넓히지 않는다: 요청 줄을 새로 만들지 않고, 카드를 세운 스레드 밖에 통하지 않는 답(「이번 턴만」)이면 깬 턴이 다시 청한다.
use crate::auth::Account;
use crate::core::msg_post::{BeforeCommit, BeforeCommitFuture, PostState, Rejection};
use crate::core::permission_card::STANDING_OPTION_IDS;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// 읽은 뒤 세우기 전에 사정이 바뀌었다 — 글을 되돌리고 처음부터 다시 본다.
#[derive(Debug, Default)]
pub(super) struct Raced(AtomicBool);

impl Raced {
    pub(super) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub(super) fn reject(&self) -> Rejection {
        self.0.store(true, Ordering::Relaxed);
        Rejection {
            status: 409,
            code: "request_raced".into(),
            message: "the same request changed while this card was being posted".into(),
        }
    }
}

/// 무엇이 같은 요청인가.
#[derive(Debug, Clone, Copy)]
pub(super) struct Same<'a> {
    pub agent: &'a str,
    pub kind: &'a str,
    pub target: &'a str,
    pub channel: &'a str,
    pub thread: &'a str,
    pub now: &'a str,
    /// 허가를 시킨 사람별로 가를 때만 `Some` — 안쪽이 `None` 이면 시킨 사람을 모른다.
    pub principal: Option<Option<&'a str>>,
    /// 허가를 위치에 묶을 때만 `Some` — 안쪽이 `None` 이면 묶을 위치가 없는 요청이다.
    pub place: Option<Option<&'a crate::core::grant_place::Place>>,
    /// kind=command 의 파일 해시.
    pub digests: Option<&'a str>,
}

/// 다른 스레드에서 기다리는 같은 요청 — 카드가 아직 열려 있고 오래 가는 승인을 내놓는 것만.
pub(super) struct Root {
    request: String,
    card: String,
}

fn elsewhere_sql(principal: bool, place: bool) -> String {
    let mut q = "select p.id::text, m.id::text from permission_request p join message m on m.id = p.card_message_id \
         where p.agent_id = $1::uuid and p.kind = $2 and p.target = $3 and p.thread_root_id <> $4::uuid and p.channel_id = $5::uuid \
           and p.status = 'pending' and p.expires_at > $6::timestamptz \
           and m.channel_id = p.channel_id and m.deleted_at is null \
           and m.meta->'ask'->>'answeredWith' is null and m.meta->'ask'->>'closedAt' is null \
           and exists (select 1 from jsonb_array_elements(case when jsonb_typeof(m.meta->'ask'->'options') = 'array' \
                 then m.meta->'ask'->'options' else '[]'::jsonb end) o where o->>'id' = any($7::text[]))"
        .to_owned();
    if principal {
        q.push_str(" and $8::uuid = p.principal_account_id");
    }
    if place {
        let n = if principal { 9 } else { 8 };
        q.push_str(&format!(
            " and p.repo is not distinct from ${n}::text and p.repo_path is not distinct from ${}::text",
            n + 1
        ));
    }
    // 가장 먼저 선 카드 하나로 모은다.
    q.push_str(" order by p.created_at, p.id limit 1");
    q
}

impl Same<'_> {
    /// 이 스레드에서 이미 기다리는 요청 (요청, 카드).
    pub(super) async fn waiting_here<'e, E>(
        &self,
        db: E,
    ) -> sqlx::Result<Option<(String, Option<String>)>>
    where
        E: sqlx::Executor<'e, Database = Postgres>,
    {
        let mut q = sqlx::query_as(super::permission_request::pending_sql(
            self.principal.is_some(),
            self.place.is_some(),
        ))
        .bind(self.agent)
        .bind(self.kind)
        .bind(self.target)
        .bind(self.thread)
        .bind(self.channel)
        .bind(self.now);
        if let Some(p) = self.principal {
            q = q.bind(p);
        }
        if let Some(at) = self.place {
            q = q.bind(at.map(|p| p.repo())).bind(at.map(|p| p.path()));
        }
        q.fetch_optional(db).await
    }

    /// 같은 채널의 다른 스레드에서 기다리는 같은 요청. 시킨 사람을 모르면 없다 — 그런 허가는 어느 턴에도 통하지 않는다.
    pub(super) async fn waiting_elsewhere<'e, E>(&self, db: E) -> sqlx::Result<Option<Root>>
    where
        E: sqlx::Executor<'e, Database = Postgres>,
    {
        if self.principal == Some(None) {
            return Ok(None);
        }
        let sql = elsewhere_sql(self.principal.is_some(), self.place.is_some());
        let mut q = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(self.agent)
            .bind(self.kind)
            .bind(self.target)
            .bind(self.thread)
            .bind(self.channel)
            .bind(self.now)
            .bind(&STANDING_OPTION_IDS[..]);
        if let Some(p) = self.principal {
            q = q.bind(p);
        }
        if let Some(at) = self.place {
            q = q.bind(at.map(|p| p.repo())).bind(at.map(|p| p.path()));
        }
        let row: Option<(String, String)> = q.fetch_optional(db).await?;
        Ok(row.map(|(request, card)| Root { request, card }))
    }

    /// 같은 요청을 세우는 tx 를 한 줄로 세운다(커밋·되돌림에서 풀린다). 스레드·사람·위치는 열쇠에 넣지 않는다.
    pub(super) async fn lock(&self, tx: &mut Transaction<'static, Postgres>) -> sqlx::Result<()> {
        sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!(
                "permission_request|{}|{}|{}|{}",
                self.agent, self.kind, self.channel, self.target
            ))
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// [`Same::lock`] 을 쥔 채 다시 본다 — 그 사이 같은 요청의 카드가 섰나. 파일이 바뀐 명령은 같은 요청이 아니다(새 카드가 옛 카드를 대신한다).
    pub(super) async fn already_waits(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        shares: bool,
    ) -> sqlx::Result<bool> {
        if let Some((id, _)) = self.waiting_here(&mut **tx).await? {
            let Some(d) = self.digests else {
                return Ok(true);
            };
            let same: Option<Option<bool>> =
                sqlx::query_scalar(super::permission_request::SAME_DIGESTS_SQL)
                    .bind(&id)
                    .bind(d)
                    .fetch_optional(&mut **tx)
                    .await?;
            if same.flatten() != Some(false) {
                return Ok(true);
            }
        }
        Ok(shares && self.waiting_elsewhere(&mut **tx).await?.is_some())
    }
}

/// 이 스레드에 이미 선, 그 카드의 열린 거울.
const MIRROR_HERE_SQL: &str = "select id::text from message \
     where meta->'ask'->>'mirrorOf' = $1 and thread_root_id = $2::uuid and author_id = $3::uuid and deleted_at is null \
       and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null and id::text <> $4 limit 1";

async fn mirror_here(
    conn: &mut PgConnection,
    same: &Same<'_>,
    card: &str,
    but: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(MIRROR_HERE_SQL)
        .bind(card)
        .bind(same.thread)
        .bind(same.agent)
        .bind(but)
        .fetch_optional(conn)
        .await
}

/// 거울을 세우는 tx — 원래 요청이 아직 기다릴 때만 커밋한다. 요청 줄을 공유로 잠가, 답은 이 거울이 보인 뒤에만 쓰인다: 그래야 답이 이
/// 스레드도 깨운다. 답하는 쪽이 이미 잠갔으면 기다리지 않고 다시 본다(서로 기다리는 일이 없게).
#[derive(Debug)]
struct MirrorHook<'a> {
    same: Same<'a>,
    request: &'a str,
    card: &'a str,
    raced: &'a Raced,
}

impl BeforeCommit for MirrorHook<'_> {
    fn run<'b>(
        &'b self,
        tx: &'b mut Transaction<'static, Postgres>,
        message_id: &'b str,
        _notified: &'b HashSet<String>,
    ) -> BeforeCommitFuture<'b> {
        Box::pin(async move {
            self.same.lock(tx).await?;
            let open: Option<i32> = sqlx::query_scalar(
                "select 1 from permission_request where id = $1::uuid and status = 'pending' and expires_at > $2::timestamptz \
                 for share skip locked",
            )
            .bind(self.request)
            .bind(self.same.now)
            .fetch_optional(&mut **tx)
            .await?;
            if open.is_none()
                || mirror_here(tx, &self.same, self.card, message_id)
                    .await?
                    .is_some()
            {
                return Ok(Some(self.raced.reject()));
            }
            // 카드가 어느 스레드들에서 기다리는지 — 고르는 사람이 허락이 미치는 곳을 버튼 옆에서 본다.
            // 이 쓰기가 카드 줄을 잠근다: 그 사이 사람이 답 없이 닫았거나 지운 카드면 한 줄도 안 잡히고, 닫는 쪽은 이 거울을 못 봤으므로 다시 본다.
            let marked = sqlx::query(ALSO_THREAD_SQL)
                .bind(self.card)
                .bind(self.same.thread)
                .execute(&mut **tx)
                .await?;
            if marked.rows_affected() == 0 {
                return Ok(Some(self.raced.reject()));
            }
            crate::core::ask_sync::announce_updated(tx, self.card).await?;
            Ok(None)
        })
    }
}

/// 아직 열린 원래 카드의 `permissionRequest.alsoThreads` 에 이 스레드를 더한다(이미 있으면 그대로). 닫혔거나 지운 카드면 0줄이다.
/// 거울은 카드와 같은 채널에만 서므로 카드를 보는 사람은 이 스레드도 본다.
const ALSO_THREAD_SQL: &str = "update message set meta = case \
       when jsonb_typeof(meta->'permissionRequest') = 'object' \
            and not coalesce(meta->'permissionRequest'->'alsoThreads', '[]'::jsonb) ? $2::text \
       then jsonb_set(meta, '{permissionRequest,alsoThreads}', \
              coalesce(meta->'permissionRequest'->'alsoThreads', '[]'::jsonb) || to_jsonb($2::text)) \
       else meta end \
     where id = $1::uuid and deleted_at is null \
       and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null";

fn result(root: &Root, mirror: &str) -> String {
    super::respond::text_result(
        &json!({
            "requestId": root.request, "cardMessageId": root.card, "mirrorMessageId": mirror, "pending": true,
            "message": "the same request already waits on a card in another thread of this channel, so no second card was posted — \
                        a line here points to it, and you are woken in this thread when it is decided",
        })
        .to_string(),
    )
}

/// 이 스레드에 원래 카드의 거울을 세운다(이미 있으면 그것을 답한다). 소유자에게 알림을 다시 보내지 않는다.
#[allow(clippy::too_many_arguments)]
pub(super) async fn point_at(
    read: &PgPool,
    st: &PostState,
    me: &Account,
    same: &Same<'_>,
    root: &Root,
    model: Option<&Value>,
    (cause, turn, operator): (Option<&str>, Option<&str>, bool),
    raced: &Raced,
) -> Option<String> {
    let here = {
        let mut conn = st.write.acquire().await.ok()?;
        mirror_here(&mut conn, same, &root.card, "").await.ok()?
    };
    if let Some(m) = here {
        return Some(result(root, &m));
    }
    let (body, meta) =
        super::message_ask::same_request_mirror(read, &root.card, same.channel, same.target)
            .await?;
    let mut sub = Map::new();
    sub.insert("channelId".into(), Value::from(same.channel));
    sub.insert("threadRootId".into(), Value::from(same.thread));
    sub.insert("body".into(), Value::from(body));
    if let Some(m) = model {
        sub.insert("model".into(), m.clone());
    }
    let hook = MirrorHook {
        same: *same,
        request: &root.request,
        card: &root.card,
        raced,
    };
    let posted = super::msg_post::post_card(
        st,
        me,
        &Value::Object(sub),
        meta,
        cause,
        turn,
        operator,
        Some(&hook),
    )
    .await?;
    Some(match posted {
        Ok((id, _)) => result(root, &id),
        Err(answer) => answer,
    })
}
