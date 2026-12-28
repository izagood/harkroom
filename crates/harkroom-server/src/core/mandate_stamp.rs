//! S5.3 C1c-2a — 사람이 세션으로 쓴 **새 스레드 머리**의 위임(TS `services/mandates.ts::stampHumanMandate` 의 `threadRootId` 없는
//! 갈래)과 그 갈래가 부르는 `deciders.ts::mayDecideFor`. 답글 갈래(스레드의 위임 잇기·새로 세우기)는 C1c-3a 의
//! [`stamp_reply`] 다.
//!
//! - 받은 계정(`notified`) 중 작성자 소유 에이전트가 있으면 주인 = 작성자. 없으면 받은 에이전트 중 이 사람이 이 채널에서 카드를
//!   **정할 수 있는**(소유자 아님) 첫 에이전트의 소유자가 주인, 작성자는 맡긴 사람이다(C-3). 둘 다 아니면 위임이 없다.
//! - 문장은 전부 TS 상수를 골든으로 받는다(`mandate_*`·`message_set_mandate`·`decider_*`). 호출자의 트랜잭션 안에서 돈다.
//! - 새로 만든 위임은 [`Created`] 로 돌려준다 — 호출자가 **커밋 뒤** `mandate.created` 감사로 남긴다(TS `auditMandateCreated`).
use super::readiness::Gate;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use std::sync::OnceLock;

/// 사람 글 `$1`(글쓴이 `$2`)이 `$which` 에 맞는 깨움으로 글쓴이 소유 에이전트를 깨웠으면 그 스레드의 머리 id 한 줄. 권한용 뿌리 일과 같은
/// 글·깨움을 고르되, 그 일이 적혔는지는 보지 않는다.
macro_rules! woke_own {
    ($which:literal) => {
        concat!(
            "select coalesce(m.thread_root_id, m.id)::text \
       from message m \
       join account h on h.id = m.author_id and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
       join wake w on w.message_id = m.id \
       join account a on a.id = w.account_id and a.kind = 'agent' \
       join agent_config c on c.account_id = a.id and c.owner_account_id = m.author_id \
      where m.id = $1::uuid and m.author_id = $2::uuid and m.kind = 'user' and m.deleted_at is null \
        and not coalesce(m.meta ?| array['automation', 'uiAction', 'uiCheck'], false) \
        and w.state <> 'canceled' and ",
            $which,
            " limit 1"
        )
    };
}

/// 새 글 — 부름뿐 아니라 머리 주인·DM 상대로 깬 것도 센다([`super::wake_origin::OPEN_ROOTS_SQL`] 과 같은 깨움).
const WOKE_OWN_SQL: &str = woke_own!("w.origin in ('human_post', 'human_reply')");

/// 고친 글 — 그 고침으로 새로 깬 계정들 `$3` 의 깨움만, 이 글로 이미 뿌리를 가진 에이전트는 뺀다
/// ([`super::wake_origin::OPEN_EDIT_ROOTS_SQL`] 과 같은 깨움).
const EDIT_WOKE_OWN_SQL: &str = woke_own!(
    "w.origin = 'message_edit' and w.account_id = any($3::uuid[]) \
        and not exists (select 1 from auth_work k where k.source_message_id = m.id \
              and k.assignee_account_id = w.account_id and k.parent_id is null)"
);

/// 위임장보다 머리 `$1` 을 먼저 잠근다 — 답글을 넣을 때 외래키가 잡는 것과 같은 잠금이다. 고친 답글은 위임장을 잡은 뒤 제 행을 한 번 더 고칠
/// 때 외래키가 머리를 다시 보는데, 카드 승인은 머리를 먼저 잠그고 위임장을 잡는다(순서가 엇갈리면 교착이다).
const HEAD_SHARE_SQL: &str = "select 1 from message where id = $1::uuid for key share";

struct Sql {
    own: String,
    root_insert: String,
    set_mandate: String,
    delegated: String,
    decider_row: String,
    decider_seen: String,
    decider_list: String,
    decider_channel: String,
    reply_continue: String,
    keyless_root: String,
    keyless_insert: String,
    keyless_find: String,
    root_stamp: String,
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            own: frag("mandate_own_agent"),
            root_insert: format!(
                "with r as ({}) select r.id::text, r.inserted from r",
                frag("mandate_root_insert")
            ),
            set_mandate: frag("message_set_mandate"),
            delegated: format!(
                "select d.id::text from ({}) d",
                frag("mandate_delegated_agents")
            ),
            decider_row: format!(
                "select d.\"ownerAccountId\"::text, d.scope, d.\"userDecide\", d.\"agentOff\", d.\"actorKind\", d.\"actorRole\", \
                 d.\"actorOff\" from ({}) d",
                frag("decider_row")
            ),
            decider_seen: frag("decider_seen"),
            decider_list: frag("decider_list"),
            decider_channel: frag("decider_channel"),
            // 고치는 문장의 `returning id`(uuid)는 글자로 받으려고 감싼다(데이터를 고치는 with 는 맨 위에서만 된다 — 여기가 맨 위다).
            reply_continue: format!(
                "with r as ({}) select r.id::text from r",
                frag("mandate_reply_continue")
            ),
            keyless_root: format!(
                "with r as ({}) select r.\"ownAuthor\" from r",
                frag("mandate_keyless_root")
            ),
            keyless_insert: format!(
                "with r as ({}) select r.id::text from r",
                frag("mandate_keyless_insert")
            ),
            keyless_find: format!(
                "select r.id::text from ({}) r",
                frag("mandate_keyless_find")
            ),
            root_stamp: frag("card_thread_root_stamp"),
        }
    })
}

/// 새로 만든 위임 — TS `MandateCreated`(via 'root' 새 머리 · 'owner_reply' 살아 있는 위임이 없는 스레드에 주인이 답함 ·
/// 'owner_edit' 그런 스레드의 글을 주인이 고쳐 자기 에이전트를 새로 부름).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub mandate_id: String,
    pub owner_id: String,
    pub root_message_id: String,
    pub channel_id: String,
    pub delegator_id: Option<String>,
    pub via: &'static str,
}

impl Created {
    /// TS `auditMandateCreated` 의 `detail`(jsonb 칸이라 키 순서는 저장에서 없어진다).
    pub fn audit_detail(&self) -> Value {
        let mut d = Map::new();
        d.insert("mandateId".into(), json!(self.mandate_id));
        d.insert("rootMessageId".into(), json!(self.root_message_id));
        d.insert("channelId".into(), json!(self.channel_id));
        d.insert("threadRootId".into(), json!(self.root_message_id));
        d.insert("via".into(), json!(self.via));
        if let Some(del) = &self.delegator_id {
            d.insert("ownerId".into(), json!(self.owner_id));
            d.insert("delegatorId".into(), json!(del));
        }
        Value::Object(d)
    }

    pub fn actor_id(&self) -> &str {
        self.delegator_id.as_deref().unwrap_or(&self.owner_id)
    }
}

type DeciderRow = (
    Option<String>,
    String,
    bool,
    bool,
    Option<String>,
    Option<String>,
    Option<bool>,
);

/// TS `mayDecideFor` 중 위임이 보는 것 — 정할 수 있고 소유자가 **아니면** 그 소유자를 돌려준다(`v.ok && !v.asOwner && v.ownerAccountId`).
async fn decides_as_user(
    conn: &mut PgConnection,
    agent: &str,
    actor: &str,
    channel: &str,
) -> Result<Option<String>, sqlx::Error> {
    let s = sql();
    let row: Option<DeciderRow> = sqlx::query_as(s.decider_row.as_str())
        .bind(agent)
        .bind(actor)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((owner, scope, user_decide, agent_off, actor_kind, actor_role, actor_off)) = row
    else {
        return Ok(None);
    };
    if actor_kind.as_deref() != Some("human") || actor_off != Some(false) {
        return Ok(None);
    }
    if owner.as_deref() == Some(actor) {
        return Ok(None);
    }
    if !user_decide || agent_off || actor_role.as_deref() == Some("guest") {
        return Ok(None);
    }
    let seen: Option<Option<bool>> = sqlx::query_scalar(s.decider_seen.as_str())
        .bind(channel)
        .bind(actor)
        .fetch_optional(&mut *conn)
        .await?;
    if seen.flatten() != Some(true) {
        return Ok(None);
    }
    match super::decide_stage::gate(agent) {
        Gate::Off => {}
        // 단계를 아직 읽을 수 없다 — 소유자의 위임장만 선다.
        Gate::Waiting => return Ok(None),
        Gate::Open => {
            // 위임장은 부를 수 있는 사람이면 선다 — 그 안의 줄은 줄마다 다시 본다.
            let stage = super::decide_stage::stage_in(conn, agent, actor, channel).await?;
            return Ok(if stage >= 1 { owner } else { None });
        }
    }
    let passes = match scope.as_str() {
        "community" => true,
        "list" => sqlx::query(s.decider_list.as_str())
            .bind(agent)
            .bind(actor)
            .fetch_optional(&mut *conn)
            .await?
            .is_some(),
        "channel" => sqlx::query(s.decider_channel.as_str())
            .bind(channel)
            .bind(actor)
            .fetch_optional(&mut *conn)
            .await?
            .is_some(),
        _ => false,
    };
    Ok(if passes { owner } else { None })
}

async fn woke_own(
    conn: &mut PgConnection,
    message_id: &str,
    author: &str,
) -> Result<bool, sqlx::Error> {
    let head: Option<String> = sqlx::query_scalar(WOKE_OWN_SQL)
        .bind(message_id)
        .bind(author)
        .fetch_optional(conn)
        .await?;
    Ok(head.is_some())
}

/// TS `stampHumanMandate` 의 새 머리 갈래. `called` 는 이 글이 부른 계정, 넣은 순서 그대로(TS `[...notified]`). `session` 이면(사람이 자기
/// 세션으로 지금 쓴 글) 부르지 않고 깨운 자기 에이전트(DM 상대)도 센다. 남의 에이전트는 부른 것만 본다. 깨움을 다 넣은 뒤 부른다.
pub async fn stamp_root(
    conn: &mut PgConnection,
    message_id: &str,
    author: &str,
    channel: &str,
    called: &[String],
    session: bool,
) -> Result<Option<Created>, sqlx::Error> {
    if called.is_empty() && !session {
        return Ok(None);
    }
    let s = sql();
    let own = sqlx::query(s.own.as_str())
        .bind(called)
        .bind(author)
        .fetch_optional(&mut *conn)
        .await?
        .is_some()
        || (session && woke_own(conn, message_id, author).await?);
    let owner = if own {
        Some(author.to_owned())
    } else {
        let agents: Vec<String> = sqlx::query_scalar(s.delegated.as_str())
            .bind(called)
            .fetch_all(&mut *conn)
            .await?;
        let mut found = None;
        for a in &agents {
            if let Some(o) = decides_as_user(conn, a, author, channel).await? {
                found = Some(o);
                break;
            }
        }
        found
    };
    let Some(owner) = owner else { return Ok(None) };
    let (mandate_id, inserted): (String, bool) = sqlx::query_as(s.root_insert.as_str())
        .bind(&owner)
        .bind(message_id)
        .bind(channel)
        .bind(super::operator_hub::now_iso())
        .bind(author)
        .fetch_one(&mut *conn)
        .await?;
    sqlx::query(s.set_mandate.as_str())
        .bind(message_id)
        .bind(&mandate_id)
        .execute(&mut *conn)
        .await?;
    Ok(inserted.then(|| Created {
        delegator_id: (owner != author).then(|| author.to_owned()),
        mandate_id,
        owner_id: owner,
        root_message_id: message_id.to_owned(),
        channel_id: channel.to_owned(),
        via: "root",
    }))
}

/// TS `stampHumanMandate` 의 답글 갈래. **이 스레드에서 선** 살아 있는 위임장(머지·도구 판정이 찾는 그것)을 그 주인·맡긴 사람이 답하면
/// 잇는다. 없으면, 사람이 자기 세션으로 지금 쓴 글(`session`)일 때만 새로 세운다([`open_thread`]). 머리 글에 적힌 다른 스레드의 위임장은
/// 잇지 않는다. 깨움을 다 넣은 뒤 부른다. 새로 만든 위임을 돌려준다.
pub async fn stamp_reply(
    conn: &mut PgConnection,
    message_id: &str,
    author: &str,
    channel: &str,
    root_id: &str,
    session: bool,
) -> Result<Option<Created>, sqlx::Error> {
    let s = sql();
    let now = super::operator_hub::now_iso();
    let mut created = None;
    let mut mandate: Option<String> = sqlx::query_scalar(s.reply_continue.as_str())
        .bind(root_id)
        .bind(author)
        .bind(&now)
        .fetch_optional(&mut *conn)
        .await?;
    if mandate.is_none() && session && woke_own(conn, message_id, author).await? {
        (mandate, created) =
            open_thread(conn, author, channel, root_id, &now, "owner_reply").await?;
    }
    let Some(mandate) = mandate else {
        return Ok(None);
    };
    sqlx::query(s.set_mandate.as_str())
        .bind(message_id)
        .bind(&mandate)
        .execute(&mut *conn)
        .await?;
    Ok(created)
}

/// 글쓴이가 자기 세션으로 방금 고친 글(머리든 답글이든)이 자기 에이전트를 새로 깨웠으면(`fresh`) 그 스레드의 위임장을 [`stamp_reply`] 처럼
/// 잇거나 세운다. 남의 에이전트만 새로 불렀거나 새로 부른 이가 없으면 아무것도 하지 않는다 — 활동 시각도 그대로다. 고친 글의 키는 머리 키와
/// 같은 조건에서만 바꾼다(그 글로 먼저 깬 에이전트도 그 키를 읽는다). 고치기와 같은 트랜잭션에서, 깨움을 다 넣은 뒤 뿌리 일을 적기 **전에**
/// 부른다. 새로 만든 위임을 돌려준다.
pub async fn stamp_edit(
    conn: &mut PgConnection,
    message_id: &str,
    author: &str,
    channel: &str,
    fresh: &[String],
) -> Result<Option<Created>, sqlx::Error> {
    // 권한용 일을 읽을 수 없는 서버에서는 이미 뿌리를 가진 에이전트를 가릴 수 없다.
    if fresh.is_empty() || !super::wake_origin::ready() {
        return Ok(None);
    }
    let head: Option<String> = sqlx::query_scalar(EDIT_WOKE_OWN_SQL)
        .bind(message_id)
        .bind(author)
        .bind(fresh)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(head) = head else { return Ok(None) };
    sqlx::query(HEAD_SHARE_SQL)
        .bind(&head)
        .execute(&mut *conn)
        .await?;
    let s = sql();
    let now = super::operator_hub::now_iso();
    let mut created = None;
    let mut mandate: Option<String> = sqlx::query_scalar(s.reply_continue.as_str())
        .bind(&head)
        .bind(author)
        .bind(&now)
        .fetch_optional(&mut *conn)
        .await?;
    if mandate.is_none() {
        (mandate, created) = open_thread(conn, author, channel, &head, &now, "owner_edit").await?;
    }
    if let Some(mandate) = mandate {
        sqlx::query(s.root_stamp.as_str())
            .bind(message_id)
            .bind(&mandate)
            .execute(&mut *conn)
            .await?;
    }
    Ok(created)
}

/// 살아 있는 위임장이 없는 스레드에 머리를 뿌리로 위임장을 세운다 — 머리가 답한 사람이나 그의 에이전트 글이고, 자동화 글이 아니며, 지워지지
/// 않았을 때만. 머리 행을 잠가 같은 머리의 동시 답글·카드 승인을 줄 세우고, 잠근 뒤 살아 있는 것을 다시 찾는다 — 그 사이 자기 것이 섰으면
/// 그것을 잇고, 남의 것이면 세우지도 머리 키를 바꾸지도 않는다. 답글을 넣을 때 이미 머리에 공유 잠금(FK)을 잡으므로 `for update` 로 올리지
/// 않는다(동시 답글끼리 서로를 기다린다).
async fn open_thread(
    conn: &mut PgConnection,
    author: &str,
    channel: &str,
    root_id: &str,
    now: &str,
    via: &'static str,
) -> Result<(Option<String>, Option<Created>), sqlx::Error> {
    let s = sql();
    let own_root: Option<bool> = sqlx::query_scalar(s.keyless_root.as_str())
        .bind(root_id)
        .bind(channel)
        .bind(author)
        .fetch_optional(&mut *conn)
        .await?;
    if own_root != Some(true) {
        return Ok((None, None));
    }
    let inserted: Option<String> = sqlx::query_scalar(s.keyless_insert.as_str())
        .bind(author)
        .bind(root_id)
        .bind(channel)
        .bind(now)
        .fetch_optional(&mut *conn)
        .await?;
    let made: Option<String> = sqlx::query_scalar(s.keyless_find.as_str())
        .bind(root_id)
        .bind(author)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(made) = made else {
        return Ok((None, None));
    };
    let created = (inserted.as_deref() == Some(made.as_str())).then(|| Created {
        mandate_id: made.clone(),
        owner_id: author.to_owned(),
        root_message_id: root_id.to_owned(),
        channel_id: channel.to_owned(),
        delegator_id: None,
        via,
    });
    sqlx::query(s.root_stamp.as_str())
        .bind(root_id)
        .bind(&made)
        .execute(&mut *conn)
        .await?;
    Ok((Some(made), created))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_loads() {
        let s = sql();
        assert!(s.root_insert.contains("insert into mandate"));
        assert!(s.decider_seen.contains("$2::uuid"));
    }

    #[test]
    fn audit_detail_like_ts() {
        let mut c = Created {
            mandate_id: "m".into(),
            owner_id: "o".into(),
            root_message_id: "r".into(),
            channel_id: "c".into(),
            delegator_id: None,
            via: "root",
        };
        assert_eq!(
            c.audit_detail(),
            json!({"mandateId":"m","rootMessageId":"r","channelId":"c","threadRootId":"r","via":"root"})
        );
        assert_eq!(c.actor_id(), "o");
        c.delegator_id = Some("d".into());
        assert_eq!(
            c.audit_detail(),
            json!({"mandateId":"m","rootMessageId":"r","channelId":"c","threadRootId":"r","via":"root","ownerId":"o","delegatorId":"d"})
        );
        assert_eq!(c.actor_id(), "d");
    }
}
