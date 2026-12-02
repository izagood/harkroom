//! CR2 — 사람이 그 스레드에서 에이전트가 쓸 **실행 자격**을 고르거나 바꾼다.
//!
//! | 길 | 누가 |
//! |---|---|
//! | `GET /channels/{id}/threads/{rootId}/agent-credentials` | 그 채널을 볼 수 있는 사람 |
//! | `GET /channels/{id}/threads/{rootId}/agent-credentials/{agentId}/options` | 그 채널을 볼 수 있는 사람 |
//! | `PUT /channels/{id}/threads/{rootId}/agent-credentials/{agentId}` `{ "credentialId": uuid }` | 그 채널에 글을 쓸 수 있는 사람 |
//! | `GET /exec/credentials/{id}/pins` | 사람 — **볼 수 있는 채널의** 고정 줄만 싣는다 |
//!
//! - 고를 수 있는 것은 **그 에이전트의 소유자가 허용한 줄**(`agent_exec_credential`)이고 지금 하네스로 쓸 수 있는 것뿐이다
//!   ([`super::agent_exec_credential::PICK_ALLOWED_SQL`] — 에이전트의 첫 지정과 같은 문).
//! - `thread_agent_credential` 을 고치는(update) 문장은 이 모듈에만 있다. 에이전트·턴은 넣기만 한다.
//! - 풀기(DELETE)는 없다. 고정 줄을 지우면 다음 턴이 그때의 기본값으로 조용히 다른 연결로 넘어간다 — 사람은 다른 줄로 **바꾼다**.
//! - 바뀌었으면(처음 정했거나 다른 줄로) 그 스레드에 시스템 줄을 남긴다 — 이후 스레드 내용이 어느 연결로 가는지 사람이 본다.
//!   새 이벤트 종류는 없다: 시스템 줄의 `message.created` 가 `meta.threadAgentCredential` 을 싣는다.
//! - 답·시스템 줄에 싣는 것은 자격 줄의 id·이름·종류뿐이다. 주소·비밀·풀 이름·기기는 읽지도 싣지도 않는다.
//! - 판정 순서: 인증(401) → 경로 id(400 `invalid_request`) → 사람만(403 `human_only`) → 본문(400 `bad_request`) → 채널 문
//!   (403 `forbidden`·`channel_archived`) → 뿌리 글(404 `not_a_root`) → 에이전트(404 `not_found`·400 `not_an_agent`) →
//!   허용 목록(403 `credential_not_allowed`) → 쓰기 → 시스템 줄 → 감사 `thread.agent_credential.set` → 200 `{ row }`.
use super::agent_exec_credential::PICK_ALLOWED_SQL;
use super::audience::audience_for;
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, gate_sql, post_in_tx};
use super::thread_model_set::{AGENT_SQL, ROOT_SQL, SetState};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use crate::write::{AuditEntry, record_audit};
use crate::writes_settings::ip_of;
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// 이 길들이 쓰기 풀에서 쓰는 권한(글 올리기 권한 위에) — homelab GRANT 와 같아야 한다.
/// CR2a 에 없던 것은 `thread_agent_credential` 의 UPDATE 하나다.
pub const THREAD_CREDENTIAL_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_agent_credential", "SELECT"),
    ("thread_agent_credential", "INSERT"),
    ("thread_agent_credential", "UPDATE"),
    ("exec_credential", "SELECT"),
    ("agent_exec_credential", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.handle", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("audit_log", "INSERT"),
];

const BODY_LIMIT: usize = 16 * 1024;
/// 시스템 줄에서 행위자 자리(`thread_model_set` 과 같다).
const PLACEHOLDER: &str = "{account}";

/// 지금 고정 줄의 자격(줄을 잡는다 — 같은 때의 두 바꿈이 「바뀜」을 똑같이 세지 않게).
const PREVIOUS_SQL: &str = "select credential_id::text from thread_agent_credential \
      where thread_root_id = $1::uuid and agent_id = $2::uuid for update";
/// 사람의 지정 — 없으면 넣고, 있으면 바꾼다. `$1` 스레드 · `$2` 에이전트 · `$3` 자격 줄 · `$4` 사람.
pub const UPSERT_SQL: &str = "insert into thread_agent_credential (thread_root_id, agent_id, credential_id, set_by, set_by_kind) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 'human') \
     on conflict (thread_root_id, agent_id) do update set \
       credential_id = excluded.credential_id, set_by = excluded.set_by, \
       set_by_kind = excluded.set_by_kind, set_at = now()";

macro_rules! row_json {
    () => {
        "json_build_object(\
         'threadRootId', t.thread_root_id, 'agentId', t.agent_id, 'credentialId', t.credential_id, \
         'name', c.name, 'kind', c.kind, 'setBy', t.set_by, 'setByKind', t.set_by_kind, \
         'setAt', to_char(t.set_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))"
    };
}
/// 한 줄 — 자격 줄이 지워졌으면 `credentialId`·`name`·`kind` 가 null 이다(막힌 스레드).
const ROW_SQL: &str = concat!(
    "select ",
    row_json!(),
    "::text from thread_agent_credential t left join exec_credential c on c.id = t.credential_id ",
    "where t.thread_root_id = $1::uuid and t.agent_id = $2::uuid"
);
const LIST_SQL: &str = concat!(
    "select coalesce(json_agg(",
    row_json!(),
    " order by t.set_at), '[]')::text ",
    "from thread_agent_credential t left join exec_credential c on c.id = t.credential_id ",
    "where t.thread_root_id = $1::uuid"
);
/// 자격 줄 하나가 고정된 곳(CR7 「자격 화면」) — `$1` 자격 줄 · `$2` 보는 사람. **보는 사람이 볼 수 있는 채널의 줄만** 싣는다
/// (술어는 `channel_visible_c_p1uuid` 골든과 같은 꼴, `$2` 로). 볼 수 없는 채널의 고정은 개수로도 드러내지 않는다.
/// 지워진 뿌리 글·지워진 에이전트는 빼고, 최근 것부터 200개.
pub const PINS_SQL: &str = "select coalesce(json_agg(json_build_object(\
       'threadRootId', x.thread_root_id, 'channelId', x.channel_id, 'agentId', x.agent_id, \
       'agentHandle', x.handle, 'setByKind', x.set_by_kind, \
       'setAt', to_char(x.set_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
       order by x.set_at desc), '[]')::text \
  from (select t.thread_root_id, m.channel_id, t.agent_id, a.handle, t.set_by_kind, t.set_at \
          from thread_agent_credential t \
          join message m on m.id = t.thread_root_id and m.deleted_at is null \
          join channel c on c.id = m.channel_id \
          join account a on a.id = t.agent_id and a.deleted_at is null \
         where t.credential_id = $1::uuid \
           and ((c.kind = 'standard' and c.visibility = 'public') \
                or exists (select 1 from channel_member cm_vis \
                            where cm_vis.channel_id = c.id and cm_vis.account_id = $2::uuid)) \
         order by t.set_at desc limit 200) x";
/// 그 에이전트에게 고를 수 있는 줄 — 소유자가 허용했고 지금 하네스로 쓸 수 있는 것. 고르는 데 드는 칸만 읽는다.
pub const OPTIONS_SQL: &str = "select c.id::text, c.name, c.kind, x.is_default \
       from agent_exec_credential x join exec_credential c on c.id = x.credential_id \
      where x.agent_id = $1::uuid \
        and (cardinality(c.harnesses) = 0 \
             or coalesce((select g.harness from agent_config g where g.account_id = x.agent_id), 'claude-code') = any (c.harnesses)) \
      order by x.is_default desc, c.name";
const NAME_SQL: &str = "select name from exec_credential where id = $1::uuid";
const HANDLE_SQL: &str = "select handle from account where id = $1::uuid";

/// 고를 수 있는 줄 하나 — (id, 이름, 종류, 기본인가).
pub type CredentialOption = (String, String, String, bool);

pub async fn options(pool: &sqlx::PgPool, agent_id: &str) -> sqlx::Result<Vec<CredentialOption>> {
    sqlx::query_as(OPTIONS_SQL)
        .bind(agent_id)
        .fetch_all(pool)
        .await
}

/// `[{"id","name","kind","isDefault"}]`.
pub fn options_text(opts: &[CredentialOption]) -> String {
    let items: Vec<String> = opts
        .iter()
        .map(|(id, name, kind, is_default)| {
            format!(
                "{{\"id\":{},\"name\":{},\"kind\":{},\"isDefault\":{is_default}}}",
                Value::from(id.as_str()),
                Value::from(name.as_str()),
                Value::from(kind.as_str()),
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// 본문 `{ "credentialId": uuid }` — 그 밖의 꼴은 받지 않는다(null 로 풀 수 없다).
pub fn parse_body(bytes: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let o = v.as_object()?;
    if o.keys().any(|k| k != "credentialId") {
        return None;
    }
    o.get("credentialId")?
        .as_str()
        .filter(|s| crate::lists::is_zod_uuid(s))
        .map(str::to_owned)
}

/// 시스템 줄의 본문과 meta. `changed` 는 앞 지정이 있었는가(바꿈) — 앞 대화까지 새 연결로 간다는 것을 밝힌다.
pub fn change_line(
    actor: &str,
    agent: &str,
    handle: &str,
    credential: &str,
    name: &str,
    changed: bool,
) -> (String, Map<String, Value>) {
    let mut meta = Map::new();
    meta.insert("accountId".into(), Value::String(actor.to_owned()));
    meta.insert(
        "threadAgentCredential".into(),
        json!({ "agentId": agent, "credentialId": credential, "byKind": "human" }),
    );
    meta.insert(
        "i18n".into(),
        json!({
            "key": if changed { "system.threadCredential.changed" } else { "system.threadCredential.set" },
            "args": { "accountId": actor, "agentId": agent, "value": name },
        }),
    );
    let body = if changed {
        format!(
            "{PLACEHOLDER}님이 이 스레드에서 {handle} 의 실행 자격을 {name} (으)로 바꿨습니다. 다음 턴부터 앞 대화를 포함해 이 스레드의 내용은 그 연결로 갑니다."
        )
    } else {
        format!(
            "{PLACEHOLDER}님이 이 스레드에서 {handle} 의 실행 자격을 {name} (으)로 정했습니다. 다음 턴부터 이 스레드의 내용은 그 연결로 갑니다."
        )
    };
    (body, meta)
}

fn bad_params() -> Response {
    json_err(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "params: invalid uuid",
    )
}

fn human_only() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "human_only",
        "스레드의 실행 자격은 사람만 보고 바꾼다",
    )
}

/// 읽는 두 길의 앞 판정 — 사람이고, 그 채널을 볼 수 있고, 그 채널의 뿌리 글이다.
async fn readable(
    st: &SetState,
    me: &crate::auth::Account,
    id: &str,
    root: &str,
) -> Option<Response> {
    if me.kind != "human" {
        return Some(human_only());
    }
    let w = &st.post.write;
    match super::channels::visible(w, &me.id, id).await {
        Ok(true) => {}
        Ok(false) => {
            return Some(json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "not a member of this dm channel",
            ));
        }
        Err(e) => return Some(internal(e)),
    }
    match sqlx::query_scalar::<_, i32>(ROOT_SQL)
        .bind(root)
        .bind(id)
        .fetch_optional(w)
        .await
    {
        Ok(Some(_)) => None,
        Ok(None) => Some(json_err(
            StatusCode::NOT_FOUND,
            "not_a_root",
            "그 채널의 최상위 글이 아니다",
        )),
        Err(e) => Some(internal(e)),
    }
}

/// `GET /channels/{id}/threads/{rootId}/agent-credentials`.
pub async fn list(
    State(st): State<Arc<SetState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, root)): Path<(String, String)>,
) -> Response {
    let uuid = crate::lists::is_zod_uuid;
    if !uuid(&id) || !uuid(&root) {
        return bad_params();
    }
    if let Some(r) = readable(&st, &me, &id, &root).await {
        return r;
    }
    match sqlx::query_scalar::<_, String>(LIST_SQL)
        .bind(&root)
        .fetch_one(&st.post.write)
        .await
    {
        Ok(rows) => json_ok(format!("{{\"agentCredentials\":{rows}}}")),
        Err(e) => internal(e),
    }
}

/// `GET /exec/credentials/{id}/pins` — 그 자격 줄이 어느 스레드·에이전트에 고정됐나(CR7).
/// 사람만(에이전트·오퍼레이터 토큰 403). 없는 줄이면 빈 목록이다 — 줄이 있는지는 `GET /exec/credentials` 가 이미 보인다.
pub async fn pins(
    State(st): State<Arc<SetState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(credential): Path<String>,
) -> Response {
    if !super::exec_combo::is_human(&me, &auth) {
        return human_only();
    }
    if !crate::lists::is_zod_uuid(&credential) {
        return bad_params();
    }
    match sqlx::query_scalar::<_, String>(PINS_SQL)
        .bind(&credential)
        .bind(&me.id)
        .fetch_one(&st.post.write)
        .await
    {
        Ok(rows) => json_ok(format!("{{\"pins\":{rows}}}")),
        Err(e) => internal(e),
    }
}

/// `GET /channels/{id}/threads/{rootId}/agent-credentials/{agentId}/options`.
pub async fn list_options(
    State(st): State<Arc<SetState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, root, agent)): Path<(String, String, String)>,
) -> Response {
    let uuid = crate::lists::is_zod_uuid;
    if !uuid(&id) || !uuid(&root) || !uuid(&agent) {
        return bad_params();
    }
    if let Some(r) = readable(&st, &me, &id, &root).await {
        return r;
    }
    match options(&st.post.write, &agent).await {
        Ok(o) => json_ok(format!("{{\"credentials\":{}}}", options_text(&o))),
        Err(e) => internal(e),
    }
}

/// `PUT /channels/{id}/threads/{rootId}/agent-credentials/{agentId}`.
pub async fn set(
    State(st): State<Arc<SetState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, root, agent)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        );
    };
    let uuid = crate::lists::is_zod_uuid;
    if !uuid(&id) || !uuid(&root) || !uuid(&agent) {
        return bad_params();
    }
    if me.kind != "human" {
        return human_only();
    }
    let Some(credential) = parse_body(&bytes) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "invalid body");
    };
    let w = &st.post.write;
    let gate: Option<(bool, bool)> = match sqlx::query_as(gate_sql())
        .bind(&id)
        .bind(&me.id)
        .fetch_optional(w)
        .await
    {
        Ok(g) => g,
        Err(e) => return internal(e),
    };
    match gate {
        Some((false, _)) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "not a member of this dm channel",
            );
        }
        Some((true, true)) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "channel_archived",
                "archived channels are read-only",
            );
        }
        _ => {}
    }
    match sqlx::query_scalar::<_, i32>(ROOT_SQL)
        .bind(&root)
        .bind(&id)
        .fetch_optional(w)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => {
            return json_err(
                StatusCode::NOT_FOUND,
                "not_a_root",
                "그 채널의 최상위 글이 아니다",
            );
        }
        Err(e) => return internal(e),
    }
    let found: Option<(String, Option<String>)> = match sqlx::query_as(AGENT_SQL)
        .bind(&agent)
        .fetch_optional(w)
        .await
    {
        Ok(f) => f,
        Err(e) => return internal(e),
    };
    match found {
        None => return json_err(StatusCode::NOT_FOUND, "not_found", "no such account"),
        Some((kind, _)) if kind != "agent" => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "not_an_agent",
                "에이전트에게만 실행 자격을 정한다",
            );
        }
        Some(_) => {}
    }
    // 허용 목록에 없는 것과 지금 하네스로 못 쓰는 것을 구분해 알려 주지 않는다(남의 자격 줄이 있는지 새지 않게).
    match sqlx::query_scalar::<_, bool>(PICK_ALLOWED_SQL)
        .bind(&agent)
        .bind(&credential)
        .fetch_optional(w)
        .await
    {
        Ok(Some(true)) => {}
        Ok(_) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "credential_not_allowed",
                "그 에이전트의 소유자가 허용한 자격이 아니거나 지금 하네스로 쓸 수 없다",
            );
        }
        Err(e) => return internal(e),
    }
    let previous = match write(w, &root, &agent, &credential, &me.id).await {
        Ok(p) => p,
        Err(e) => return internal(e),
    };
    // 같은 줄을 다시 고른 것은 바뀜이 아니다 — 시스템 줄·감사 없이 지금 줄만 답한다.
    let same = matches!(&previous, Some(Some(p)) if p == &credential);
    if !same {
        if let Err(e) = announce(
            &st.post,
            &id,
            &root,
            &me.id,
            &agent,
            &credential,
            previous.is_some(),
        )
        .await
        {
            return internal(e);
        }
        let ip = ip_of(&parts, &st.trust);
        record_audit(
            w,
            AuditEntry {
                action: "thread.agent_credential.set",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&root),
                ip: ip.as_deref(),
                detail: json!({ "agentId": agent, "credentialId": credential,
                    "previous": previous.clone().flatten() }),
            },
        )
        .await;
    }
    match sqlx::query_scalar::<_, String>(ROW_SQL)
        .bind(&root)
        .bind(&agent)
        .fetch_optional(w)
        .await
    {
        Ok(row) => json_ok(format!(
            "{{\"row\":{}}}",
            row.unwrap_or_else(|| "null".to_owned())
        )),
        Err(e) => internal(e),
    }
}

/// 쓰고, 앞 지정을 돌려준다 — 줄이 없었으면 `None`, 자격이 지워진 줄이었으면 `Some(None)`.
pub async fn write(
    w: &sqlx::PgPool,
    root: &str,
    agent: &str,
    credential: &str,
    actor: &str,
) -> sqlx::Result<Option<Option<String>>> {
    let mut tx = w.begin().await?;
    let previous: Option<Option<String>> = sqlx::query_scalar(PREVIOUS_SQL)
        .bind(root)
        .bind(agent)
        .fetch_optional(&mut *tx)
        .await?;
    sqlx::query(UPSERT_SQL)
        .bind(root)
        .bind(agent)
        .bind(credential)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(previous)
}

async fn announce(
    st: &PostState,
    channel: &str,
    root: &str,
    actor: &str,
    agent: &str,
    credential: &str,
    changed: bool,
) -> sqlx::Result<()> {
    let handle: Option<String> = sqlx::query_scalar(HANDLE_SQL)
        .bind(agent)
        .fetch_optional(&st.write)
        .await?;
    let name: Option<String> = sqlx::query_scalar(NAME_SQL)
        .bind(credential)
        .fetch_optional(&st.write)
        .await?;
    let (body, meta) = change_line(
        actor,
        agent,
        handle.as_deref().unwrap_or(""),
        credential,
        name.as_deref().unwrap_or(""),
        changed,
    );
    let audience = audience_for(&st.write, channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        no_mentions: true,
        ..Origin::default()
    };
    match post_in_tx(
        st, channel, actor, false, &input, None, &audience, is_dm, &origin,
    )
    .await?
    {
        Outcome::Posted { .. } => {}
        _ => eprintln!("[threadCredential] system line not posted"),
    }
    Ok(())
}

/// 코어 라우터에 합칠 줄 — 인증은 `route_layer`, CORS 는 `layer`.
pub fn routes(
    st: SetState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<SetState>>::new()
        .get("/channels/{id}/threads/{rootId}/agent-credentials", list)
        .get("/exec/credentials/{id}/pins", pins)
        .get(
            "/channels/{id}/threads/{rootId}/agent-credentials/{agentId}/options",
            list_options,
        )
        .put(
            "/channels/{id}/threads/{rootId}/agent-credentials/{agentId}",
            set,
        )
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn body_is_one_uuid_and_cannot_clear() {
        assert_eq!(
            parse_body(format!("{{\"credentialId\":\"{A}\"}}").as_bytes()),
            Some(A.to_owned())
        );
        for bad in [
            "",
            "null",
            "{}",
            "[]",
            "{\"credentialId\":null}",
            "{\"credentialId\":\"x\"}",
            "{\"credentialId\":1}",
        ] {
            assert_eq!(parse_body(bad.as_bytes()), None, "{bad}");
        }
        // 모르는 칸이 섞이면 받지 않는다.
        assert_eq!(
            parse_body(format!("{{\"credentialId\":\"{A}\",\"force\":true}}").as_bytes()),
            None
        );
    }

    #[test]
    fn line_names_the_credential_and_says_where_content_goes() {
        let (body, meta) = change_line(A, B, "bot", A, "team key", false);
        assert!(body.starts_with("{account}님이 이 스레드에서 bot 의 실행 자격을 team key"));
        assert!(body.contains("정했습니다") && !body.contains("앞 대화"));
        assert_eq!(meta["i18n"]["key"], "system.threadCredential.set");
        assert_eq!(meta["i18n"]["args"]["value"], "team key");
        assert_eq!(
            meta["threadAgentCredential"],
            json!({ "agentId": B, "credentialId": A, "byKind": "human" })
        );
        let (body, meta) = change_line(A, B, "bot", A, "team key", true);
        assert!(body.contains("바꿨습니다") && body.contains("앞 대화를 포함해"));
        assert_eq!(meta["i18n"]["key"], "system.threadCredential.changed");
    }

    #[test]
    fn sql_reads_only_pick_fields_and_only_this_module_updates() {
        // 고르는 데 드는 칸만 — 주소·비밀·풀 이름·기기는 읽지 않는다.
        for q in [ROW_SQL, LIST_SQL, OPTIONS_SQL] {
            for col in ["base_url", "secret", "pool_name", "operator_id", "key_link"] {
                assert!(!q.contains(col), "{col} in {q}");
            }
        }
        assert!(OPTIONS_SQL.contains("x.agent_id = $1::uuid"));
        assert!(UPSERT_SQL.contains("'human'") && UPSERT_SQL.contains("do update"));
        assert_eq!(
            THREAD_CREDENTIAL_PRIVILEGES
                .iter()
                .filter(|(_, p)| *p == "UPDATE")
                .map(|(t, _)| *t)
                .collect::<Vec<_>>(),
            ["thread_agent_credential"]
        );
        assert_eq!(
            options_text(&[
                (A.into(), "a \"b\"".into(), "key".into(), true),
                (B.into(), "local".into(), "local".into(), false),
            ]),
            format!(
                "[{{\"id\":\"{A}\",\"name\":\"a \\\"b\\\"\",\"kind\":\"key\",\"isDefault\":true}},{{\"id\":\"{B}\",\"name\":\"local\",\"kind\":\"local\",\"isDefault\":false}}]"
            )
        );
    }
}
