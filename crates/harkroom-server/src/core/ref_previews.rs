//! 앱 안 링크(글·첨부) 미리보기 요약 조회 — 본문의 `harkroom://message/<id>` 링크와 첨부 id 를 칩·카드로 그리려고 앱이 한 번에 묻는다.
//!
//! - `POST /messages/previews` `{ids}`(uuid, 1~50) → `{previews: [{id, state, …}]}` — 요청 순서대로, 같은 id 는 한 번.
//! - `POST /attachments/meta` `{ids}`(uuid, 1~50) → `{attachments: [{id, state, …}]}`.
//! - state: `ok`(칸을 싣는다) · `locked`(볼 수 없음) · `deleted`(지운 글) · `missing`(없음). `ok` 가 아니면 **`id`·`state` 말고는
//!   아무 칸도 싣지 않는다**.
//! - 순서가 규칙이다: 행이 없으면 missing → **볼 수 있는지 먼저**(못 보면 지웠든 아니든 locked) → 지웠으면 deleted → ok.
//!   지움 여부를 가시성보다 먼저 보면 못 보는 채널의 글이 지워졌다는 사실이 샌다.
//! - 가시성 술어는 `GET /messages/{id}` 와 같은 TS 골든(`channel_visible_c_p1uuid`). 읽기 풀만 쓴다(마이그레이션 없음).
//! - https 링크 펼침(`link_preview_*`)과는 다른 줄이다. 한 서버 = 한 커뮤니티라 다른 커뮤니티의 글 id 는 이 서버 DB 에 없다 → missing.
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};

/// 한 번에 물을 수 있는 id 수.
pub const MAX_IDS: usize = 50;
/// `ok` 줄에 싣는 본문 앞부분(글자 수).
pub const EXCERPT_CHARS: i32 = 120;

struct Sql {
    messages: String,
    attachments: String,
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let vis = v["channel_visible_c_p1uuid"]
            .as_str()
            .expect("golden fragment channel_visible_c_p1uuid")
            .to_string();
        // 채널 행이 없으면(실제로는 FK 라 없다) 볼 수 없는 것으로 친다 — 술어가 null 이 되어 ok 로 새지 않게.
        let messages = format!(
            "select i.id::text, \
               case when m.id is null then 'missing' \
                    when c.id is null or not coalesce({vis}, false) then 'locked' \
                    when m.deleted_at is not null then 'deleted' \
                    else 'ok' end, \
               m.channel_id::text, m.thread_root_id::text, m.author_id::text, \
               {created}, m.kind, left(m.body, {EXCERPT_CHARS}), \
               (select count(*)::int from attachment a where a.message_id = m.id) \
             from unnest($2::uuid[]) with ordinality as i(id, ord) \
             left join message m on m.id = i.id \
             left join channel c on c.id = m.channel_id \
             order by i.ord",
            created = crate::iso!("m.created_at"),
        );
        // 첨부: 글에 안 붙은 업로드는 올린 사람만 — `GET /attachments/{id}` 와 같은 규칙. 붙은 것은 그 글의 채널 가시성.
        let attachments = format!(
            "select i.id::text, \
               case when a.id is null then 'missing' \
                    when a.message_id is null then \
                      case when a.uploader_id = $1::uuid then 'ok' else 'locked' end \
                    when m.id is null then 'missing' \
                    when c.id is null or not coalesce({vis}, false) then 'locked' \
                    when m.deleted_at is not null then 'deleted' \
                    else 'ok' end, \
               a.filename, a.content_type, a.size_bytes::int, a.message_id::text \
             from unnest($2::uuid[]) with ordinality as i(id, ord) \
             left join attachment a on a.id = i.id \
             left join message m on m.id = a.message_id \
             left join channel c on c.id = m.channel_id \
             order by i.ord"
        );
        Sql {
            messages,
            attachments,
        }
    })
}

type MsgRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
);

type AttRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<String>,
);

/// 본문 `{ids: [...]}` 을 읽는다 — uuid 만, 1~50 개, 같은 id 는 처음 것만 남긴다(소문자로 맞춤).
pub fn parse_ids(body: &[u8]) -> Result<Vec<String>, &'static str> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "body: invalid json")?;
    let Some(arr) = v.get("ids").and_then(Value::as_array) else {
        return Err("ids: expected array");
    };
    if arr.is_empty() {
        return Err("ids: at least 1");
    }
    if arr.len() > MAX_IDS {
        return Err("ids: at most 50");
    }
    let mut out: Vec<String> = Vec::with_capacity(arr.len());
    for x in arr {
        let Some(s) = x.as_str() else {
            return Err("ids: expected uuid strings");
        };
        if !super::msg_read::is_uuid(s) {
            return Err("ids: invalid uuid");
        }
        let s = s.to_ascii_lowercase();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

/// 글 요약 — 요청 순서대로 한 줄씩.
pub async fn message_previews(pool: &PgPool, me: &str, ids: &[String]) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<MsgRow> = sqlx::query_as(sql().messages.as_str())
        .bind(me)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, state, channel, root, author, created, kind, excerpt, att)| {
                if state != "ok" {
                    return json!({ "id": id, "state": state });
                }
                json!({
                    "id": id,
                    "state": state,
                    "channelId": channel,
                    "threadRootId": root,
                    "authorId": author,
                    "createdAt": created,
                    "kind": kind,
                    "excerpt": excerpt.unwrap_or_default(),
                    "attachmentCount": att.unwrap_or(0),
                })
            },
        )
        .collect())
}

/// 첨부 이름표 — 요청 순서대로 한 줄씩.
pub async fn attachment_meta(pool: &PgPool, me: &str, ids: &[String]) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<AttRow> = sqlx::query_as(sql().attachments.as_str())
        .bind(me)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, state, filename, content_type, size, message)| {
            if state != "ok" {
                return json!({ "id": id, "state": state });
            }
            json!({
                "id": id,
                "state": state,
                "filename": filename,
                "contentType": content_type,
                "sizeBytes": size,
                "messageId": message,
            })
        })
        .collect())
}

fn bad(msg: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "invalid_request", msg)
}

/// `POST /messages/previews`.
pub async fn previews(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    body: Bytes,
) -> Response {
    let ids = match parse_ids(&body) {
        Ok(v) => v,
        Err(m) => return bad(m),
    };
    match message_previews(&pool, &me.id, &ids).await {
        Ok(v) => json_ok(json!({ "previews": v }).to_string()),
        Err(e) => internal(e),
    }
}

/// `POST /attachments/meta`.
pub async fn meta(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    body: Bytes,
) -> Response {
    let ids = match parse_ids(&body) {
        Ok(v) => v,
        Err(m) => return bad(m),
    };
    match attachment_meta(&pool, &me.id, &ids).await {
        Ok(v) => json_ok(json!({ "attachments": v }).to_string()),
        Err(e) => internal(e),
    }
}

/// 코어 라우터에 합칠 줄 — `msg_read.rs` 와 같은 길(읽기 풀, 인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .post("/messages/previews", previews)
        .post("/attachments/meta", meta)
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
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn ids_parse_dedupe_and_limits() {
        let up = A.to_ascii_uppercase();
        let b = format!(r#"{{"ids":["{A}","{up}"]}}"#);
        assert_eq!(parse_ids(b.as_bytes()).unwrap(), vec![A.to_string()]);
        assert!(parse_ids(br#"{"ids":[]}"#).is_err());
        assert!(parse_ids(br#"{"ids":["nope"]}"#).is_err());
        assert!(parse_ids(br#"{"ids":[1]}"#).is_err());
        assert!(parse_ids(b"{}").is_err());
        let many: Vec<String> = (0..51)
            .map(|i| format!("\"00000000-0000-4000-8000-{i:012}\""))
            .collect();
        let body = format!(r#"{{"ids":[{}]}}"#, many.join(","));
        assert_eq!(parse_ids(body.as_bytes()), Err("ids: at most 50"));
    }

    #[test]
    fn visibility_is_checked_before_deletion() {
        for s in [&sql().messages, &sql().attachments] {
            let locked = s.find("then 'locked'").unwrap();
            let deleted = s.find("then 'deleted'").unwrap();
            assert!(locked < deleted, "locked must win over deleted");
            assert!(s.contains("cm_vis.account_id = $1::uuid"));
        }
    }
}
