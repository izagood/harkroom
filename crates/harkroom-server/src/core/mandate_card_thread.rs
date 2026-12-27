//! S5.3 C2 — [이 스레드로 위임장 만들고 더하기](`approve_new_mandate`)의 위임장 세우기(TS `mandateForCardThread`).
//!
//! 승인 tx(요청 줄을 잠근 뒤, 잠금 순서 6단계 다음) 안에서 부른다(P3 B4a — 소유자가 아닌 사람이면 맡긴 사람으로). 순서:
//! 7. 카드 스레드의 **머리 글을 `for update of m`** 으로 잠근다 — 이 채널의 지워지지 않은 글이고, 자동화 글이 아니며, 소유자 본인이나
//!    그 소유자의 에이전트가 쓴 글이어야 한다(W1 불변식: 위임 키는 그런 글에만). 아니면 `None`(→ `mandate_unavailable`).
//!    예외 하나: **에이전트 소유자 본인이 승인**했고 그 사람이 워크스페이스 owner·admin 이면 머리 글을 누가 썼는지 보지 않는다
//!    (소유자 결정 2026-11-19, [`workspace_admin_sql`]). 잠금·채널·지움·자동화 조건은 그대로이고, 소유자가 아닌 관리자는 넓히지 않는다.
//! 8. 머리 키가 살아 있는 위임장을 가리키면 그것이 지금 유효하고(`grant_valid_mandate_owner`) 주인·맡긴 사람이 같을 때만 활동 시각을
//!    밀어 잇는다. 키가 없거나 **끝난 위임장**을 가리키면(S2 B) 새 위임장을 upsert(살아 있는 행과 충돌이면 활동만 민다 — 끝난 행은
//!    기록으로 남고 부딪히지 않는다)하고 주인·맡긴 사람·끝남을 대조한 뒤 머리 글 키를 새 위임장으로 적는다(끝난 키는 덮어쓴다).
//!
//! 새로 만든 위임장은 [`Made::inserted`] 로 돌려준다 — 호출자가 같은 tx 에 `mandate.created` 감사를 쓴다(TS 는 커밋 뒤에 쓰고 실패를 삼킨다).
//! 문장은 모두 TS 상수의 골든이다(`packages/server/test/rustSqlFragments.test.ts`).
use super::channels::frag;
use serde_json::{Value, json};
use sqlx::PgConnection;

/// 계정(`$p` 자리표시)이 워크스페이스 owner·admin 인 활성 사람인가.
macro_rules! workspace_admin_sql {
    ($p:literal) => {
        concat!(
            "exists (select 1 from account w where w.id = ",
            $p,
            "::uuid and w.kind = 'human' and w.role in ('owner', 'admin') and w.disabled_at is null and w.deleted_at is null)"
        )
    };
}
pub(crate) use workspace_admin_sql;

/// 버튼을 세우는 두 판정(`permission_card::CARD_THREAD_OPEN_SQL`, `card_work` 의 `OPENABLE_SQL`)이 **남이 연** 머리 글 `m` 에 쓰는 조건:
/// 소유자 `$p` 가 워크스페이스 owner·admin 이고, 그 머리에 주인이나 맡긴 사람이 다른 살아 있는 위임장이 없다(있으면 누름이 잇지 않는다 —
/// 버튼만 서고 늘 409 가 된다).
macro_rules! admin_open_sql {
    ($p:literal) => {
        concat!(
            "(",
            $crate::core::mandate_card_thread::workspace_admin_sql!($p),
            " and not exists (select 1 from mandate d where (d.id = m.mandate_id or d.root_message_id = m.id) and d.ended_at is null \
              and (d.owner_account_id <> ",
            $p,
            "::uuid or coalesce(d.delegator_account_id, d.owner_account_id) <> ",
            $p,
            "::uuid)))"
        )
    };
}
pub(crate) use admin_open_sql;

const WORKSPACE_ADMIN_SQL: &str = concat!("select ", workspace_admin_sql!("$1"));

/// 위임장이 끝났는가(행이 없으면 끝나지 않은 것으로 본다 — 키는 FK `on delete set null` 이라 없는 행을 가리키지 않는다).
const MANDATE_ENDED_SQL: &str =
    "select exists (select 1 from mandate where id = $1::uuid and ended_at is not null)";

/// TS `MANDATE_IDLE_MS`(7일).
const MANDATE_IDLE: &str = "7 days";

struct Sql {
    root: String,
    delegator: String,
    touch: &'static str,
    insert: String,
    root_stamp: &'static str,
    valid_owner: String,
}

fn sql() -> &'static Sql {
    static S: std::sync::OnceLock<Sql> = std::sync::OnceLock::new();
    S.get_or_init(|| Sql {
        // 머리 글 잠금(`for update of m`)은 FROM 안 하위 질의에서도 그대로 걸린다.
        root: format!(
            "select t.\"mandateId\"::text, t.\"ownAuthor\" from ({}) t",
            frag("card_thread_root")
        ),
        delegator: format!(
            "select t.delegator::text from ({}) t",
            frag("card_thread_delegator")
        ),
        touch: frag("card_thread_touch"),
        insert: format!(
            "with t as ({}) select t.id::text, t.owner::text, t.delegator::text, t.ended, t.inserted from t",
            frag("card_thread_insert")
        ),
        root_stamp: frag("card_thread_root_stamp"),
        valid_owner: format!(
            "select t.owner::text from ({}) t",
            frag("grant_valid_mandate_owner")
        ),
    })
}

/// P3 B4a — 위임장을 맡긴 사람(`coalesce(delegator, owner)`, TS `decidePermissionRequest` 의 C-3 대조와 같은 문장 골든).
pub async fn mandate_delegator(
    conn: &mut PgConnection,
    mandate_id: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(sql().delegator.as_str())
        .bind(mandate_id)
        .fetch_optional(conn)
        .await
}

/// 요청 줄·카드 글에 키를 적는 문장(TS `NEW_MANDATE_REQUEST_SQL`·`NEW_MANDATE_CARD_SQL` 골든).
pub fn request_stamp_sql() -> &'static str {
    frag("new_mandate_request")
}
pub fn card_stamp_sql() -> &'static str {
    frag("new_mandate_card")
}

/// `mandate.created` 감사(TS `auditMandateCreated` — actor 는 맡긴 사람, 여기서는 소유자 본인).
pub const MANDATE_CREATED_AUDIT: &str = "insert into audit_log (action, actor_id, target, detail) \
     values ('mandate.created', $1::uuid, $2, $3::jsonb)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub mandate_id: String,
    pub inserted: bool,
    /// P3 B4a — 소유자가 아닌 사람이 맡겨 세웠으면 (주인, 맡긴 사람). 소유자 본인이면 `None`.
    pub delegated: Option<(String, String)>,
}

impl Made {
    /// TS `auditMandateCreated` 의 detail — 소유자가 아닌 사람이 세웠을 때만 `ownerId`·`delegatorId` 칸이 붙는다.
    pub fn audit_detail(&self, channel_id: &str, thread_root_id: &str) -> Value {
        let mut d = json!({
            "mandateId": self.mandate_id, "rootMessageId": thread_root_id, "channelId": channel_id,
            "threadRootId": thread_root_id, "via": "card",
        });
        if let Some((owner, delegator)) = &self.delegated {
            d["ownerId"] = json!(owner);
            d["delegatorId"] = json!(delegator);
        }
        d
    }
}

/// 머리 글을 `root_sql` 로 읽어, 이 사람이 여기에 위임장을 둘 수 있나를 판정한다. `None` 이면 못 두고, 안쪽 값은 머리 글이 가리키는
/// 살아 있는 위임장이다.
async fn live_mandate(
    conn: &mut PgConnection,
    owner_id: &str,
    delegator_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    now: &str,
    root_sql: &'static str,
) -> sqlx::Result<Option<Option<String>>> {
    let s = sql();
    let by_owner = delegator_id == owner_id;
    let root: Option<(Option<String>, bool)> = sqlx::query_as(root_sql)
        .bind(thread_root_id)
        .bind(channel_id)
        .bind(owner_id)
        .bind(delegator_id)
        .bind(by_owner)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((root_mandate, own_author)) = root else {
        return Ok(None);
    };
    if !own_author {
        // 남이 연 스레드 — 소유자 본인이 승인했고 워크스페이스 owner·admin 일 때만 세운다.
        let admin: bool = by_owner
            && sqlx::query_scalar(WORKSPACE_ADMIN_SQL)
                .bind(owner_id)
                .fetch_one(&mut *conn)
                .await?;
        if !admin {
            return Ok(None);
        }
    }
    // S2 B — 끝난 위임장을 가리키는 머리 키는 없는 것으로 본다. 그 키가 다른 스레드의 위임장이어도 같다(에이전트 글은 원인 임대의
    // 위임 키를 스레드를 가리지 않고 받는다 — `msg_post` 의 `mandate_for_agent_post`).
    let root_mandate = match root_mandate {
        Some(m) => {
            let ended: bool = sqlx::query_scalar(MANDATE_ENDED_SQL)
                .bind(&m)
                .fetch_one(&mut *conn)
                .await?;
            (!ended).then_some(m)
        }
        None => None,
    };
    if let Some(m) = root_mandate {
        let cutoff: String = sqlx::query_scalar("select ($1::timestamptz - $2::interval)::text")
            .bind(now)
            .bind(MANDATE_IDLE)
            .fetch_one(&mut *conn)
            .await?;
        let owner: Option<String> = sqlx::query_scalar(s.valid_owner.as_str())
            .bind(&m)
            .bind(&cutoff)
            .fetch_optional(&mut *conn)
            .await?;
        if owner.as_deref() != Some(owner_id) {
            return Ok(None);
        }
        let d: Option<String> = sqlx::query_scalar(s.delegator.as_str())
            .bind(&m)
            .fetch_optional(&mut *conn)
            .await?;
        if d.as_deref() != Some(delegator_id) {
            return Ok(None);
        }
        return Ok(Some(Some(m)));
    }
    Ok(Some(None))
}

/// [`mandate_for_card_thread`] 가 세우거나 이을 수 있나 — 잠그지도 쓰지도 않는다. `None` 이면 못 하고, 안쪽 값은 이을 위임장이다
/// (`None` 이면 새로 세운다).
pub async fn can_open_mandate(
    conn: &mut PgConnection,
    owner_id: &str,
    delegator_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    now: &str,
) -> sqlx::Result<Option<Option<String>>> {
    let root = super::decide_approve::without_lock(sql().root.as_str(), " for update of m");
    let live = live_mandate(
        conn,
        owner_id,
        delegator_id,
        channel_id,
        thread_root_id,
        now,
        root,
    )
    .await?;
    if live != Some(None) {
        return Ok(live);
    }
    // 새로 세우는 문장이 부딪힐 살아 있는 위임장 — 주인과 맡긴 사람이 같아야 그것을 잇는다.
    let held: Option<(String, bool)> = sqlx::query_as(
        "select id::text, owner_account_id = $2::uuid and coalesce(delegator_account_id, owner_account_id) = $3::uuid \
           from mandate where root_message_id = $1::uuid and ended_at is null",
    )
    .bind(thread_root_id)
    .bind(owner_id)
    .bind(delegator_id)
    .fetch_optional(conn)
    .await?;
    Ok(match held {
        None => Some(None),
        Some((id, true)) => Some(Some(id)),
        Some((_, false)) => None,
    })
}

/// 카드 스레드에 위임장을 세우거나 잇는다(TS `mandateForCardThread`). `owner_id` 는 에이전트 소유자, `delegator_id` 는 승인한 사람
/// (소유자 본인이면 같다). P3 B4a — 소유자가 아닌 사람이 세우면 머리 글은 **그 사람 본인의 글**이어야 하고(C-3, `$5` 거짓), 머리에
/// 있던 위임장도 맡긴 사람이 같아야 잇는다. `now` 는 결정 시각(`timestamptz` 문자열).
pub async fn mandate_for_card_thread(
    conn: &mut PgConnection,
    owner_id: &str,
    delegator_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    now: &str,
) -> sqlx::Result<Option<Made>> {
    let s = sql();
    let by_owner = delegator_id == owner_id;
    let live = live_mandate(
        conn,
        owner_id,
        delegator_id,
        channel_id,
        thread_root_id,
        now,
        s.root.as_str(),
    )
    .await?;
    let Some(live) = live else {
        return Ok(None);
    };
    if let Some(m) = live {
        sqlx::query(s.touch)
            .bind(&m)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        return Ok(Some(Made {
            mandate_id: m,
            inserted: false,
            delegated: None,
        }));
    }
    let (id, owner, delegator, ended, inserted): (String, String, String, bool, bool) =
        sqlx::query_as(s.insert.as_str())
            .bind(owner_id)
            .bind(thread_root_id)
            .bind(channel_id)
            .bind(now)
            .bind(delegator_id)
            .fetch_one(&mut *conn)
            .await?;
    if owner != owner_id || delegator != delegator_id || ended {
        return Ok(None);
    }
    sqlx::query(s.root_stamp)
        .bind(thread_root_id)
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    Ok(Some(Made {
        mandate_id: id,
        inserted,
        delegated: (!by_owner).then(|| (owner_id.to_owned(), delegator_id.to_owned())),
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn audit_keys_follow_ts() {
        let m = super::Made {
            mandate_id: "m".into(),
            inserted: true,
            delegated: None,
        };
        let d = m.audit_detail("c", "r");
        let mut keys: Vec<_> = d.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "channelId",
                "mandateId",
                "rootMessageId",
                "threadRootId",
                "via"
            ]
        );
    }

    #[test]
    fn delegated_audit_adds_owner_and_delegator() {
        let m = super::Made {
            mandate_id: "m".into(),
            inserted: true,
            delegated: Some(("o".into(), "u".into())),
        };
        let d = m.audit_detail("c", "r");
        assert_eq!(d["ownerId"], "o");
        assert_eq!(d["delegatorId"], "u");
        assert_eq!(d.as_object().unwrap().len(), 7);
    }
}
