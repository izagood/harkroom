//! s127 C — 스레드 「결과」 읽기 `GET /channels/{id}/threads/{rootId}/results?before=<seq>&limit=<n>`.
//! 앞으로 생길 「결과」 탭이 스레드 **전체**에서 결과 글만 받는다 — 스레드 목록의 200 줄 창에 묶이지 않고 `before` 로 끝까지 넘긴다.
//!
//! - 판정 순서는 스레드 모델 지정 읽기(`thread_models_read.rs`)와 같다: 인증(401) → 경로 두 id(400 `invalid_request`)
//!   → 쿼리(400 `invalid_request`) → 채널 가시성(403 `forbidden`, 스레드 목록과 같은 `channels::visible`)
//!   → 루트가 **이 채널**의 최상위 글인가(404 `not_a_root`). 볼 수 있는 채널 A 의 경로에 비공개 채널 B 의 rootId 를 넣어도
//!   B 의 글은 나오지 않는다 — 루트 판정과 본 문장 둘 다 `channel_id` 로 묶는다.
//! - 행은 스레드 목록 정본(`list_messages_threadBefore`, 골든)에 결과 조건([`RESULT_COND`])만 더한 문장으로 만든다 — 행 꼴(첨부의
//!   `artifact`·`latestVersion` 포함)이 스레드 목록과 같다. 답글만 본다(머리 글은 스레드 화면이 이미 갖고 있다).
//!   훑기는 기존 `message_thread_root_seq_idx`(thread_root_id, seq) — 새 색인·마이그레이션 없음.
//! - 결과 = 미리보기(artifact_version 에 걸린 첨부)가 있는 글 · 질문 카드(`meta.kind='ask'` 또는 `meta.ask`) · 머지 시스템 줄(`meta.merge`)
//!   · 사람 칸(`lane='human'`) 보고(`meta.kind='report'`). 지운 글은 빼다.
//! - 행마다 `result` 키를 붙인다: `{kind, artifacts:[{artifactId, version, latestVersion, isLatest}]}` — 앱이 같은 안의 버전을 접는다.
//! - `limit` 기본 100, 500 위는 500 으로 자른다. 한 줄 더 읽어 `hasMore`·`nextBefore`(받은 가장 옛 seq)를 정한다.
//! - 읽기 풀만 쓴다. 읽기 역할에 [`THREAD_RESULTS_READ_PRIVILEGES`] 의 SELECT 가 다 있을 때만 `main.rs` 가 붙인다.
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};

/// 읽기 역할이 이 줄에 필요한 SELECT — 채널 가시성, 스레드 목록 정본 문장이 읽는 표 전부.
pub const THREAD_RESULTS_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
    ("message_reaction", "SELECT"),
    ("attachment", "SELECT"),
    ("artifact", "SELECT"),
    ("artifact_version", "SELECT"),
    ("thread_status", "SELECT"),
];

pub const LIMIT_DEFAULT: i64 = 100;
pub const LIMIT_MAX: i64 = 500;

/// 이 채널의 **최상위** 글인가. 지운 머리도 스레드 목록처럼 받는다(살아 있는 답글은 여전히 보인다).
const ROOT_SQL: &str = "select 1 from message where id = $1::uuid and channel_id = $2::uuid and thread_root_id is null";

/// 답글을 고르는 기준 조건 — 골든 문장에서 이 바로 뒤에 결과 조건을 끼운다.
const REPLIES: &str = "m.channel_id = $1::uuid and m.thread_root_id = $2::uuid and";

/// 결과 글 조건. 끝의 `and` 는 기준 조건 뒤에 끼우기 위함.
pub const RESULT_COND: &str = "m.deleted_at is null and (\
     exists (select 1 from attachment ra join artifact_version rav on rav.attachment_id = ra.id \
             where ra.message_id = m.id) \
     or m.meta->>'kind' = 'ask' or m.meta ? 'ask' \
     or m.meta ? 'merge' \
     or (m.meta->>'kind' = 'report' and m.lane = 'human')) and";

fn results_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let branch = super::chat_lane::reply_count_sql(
            v["list_messages_threadBefore"]
                .as_str()
                .expect("golden fragment list_messages_threadBefore")
                .to_string(),
        );
        assert!(
            branch.contains(REPLIES),
            "thread_results_read: 기준 조건 `{REPLIES}` 이 없다"
        );
        super::msg_list::wrap(&branch.replace(REPLIES, &format!("{REPLIES} {RESULT_COND}")))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Query {
    pub before: i64,
    pub limit: i64,
}

/// `before`(양의 정수, 없으면 끝에서부터)·`limit`(양의 정수, 기본 100, 500 위는 500). 모르는 키는 버린다. 같은 키 둘은 거절.
pub fn parse_query(raw: Option<&str>) -> Result<Query, &'static str> {
    let mut before = None;
    let mut limit = None;
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        let slot = match k.as_str() {
            "before" => &mut before,
            "limit" => &mut limit,
            _ => continue,
        };
        if slot.is_some() {
            return Err("query: duplicate key");
        }
        let n: i64 = v.trim().parse().map_err(|_| "query: not an integer")?;
        if n < 1 {
            return Err("query: must be positive");
        }
        *slot = Some(n);
    }
    Ok(Query {
        before: before.unwrap_or(i64::MAX),
        limit: limit.unwrap_or(LIMIT_DEFAULT).min(LIMIT_MAX),
    })
}

/// 행 본문에서 결과 꼴을 정한다. 미리보기 > 질문 > 머지 > 보고 차례.
pub fn result_of(body: &Value) -> Value {
    let artifacts: Vec<Value> = body["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let ar = a.get("artifact")?;
            let version = ar["version"].as_i64()?;
            let latest = ar["latestVersion"].as_i64().unwrap_or(version);
            Some(json!({
                "artifactId": ar["artifactId"],
                "version": version,
                "latestVersion": latest,
                "isLatest": version >= latest,
            }))
        })
        .collect();
    let meta = &body["meta"];
    let kind = if !artifacts.is_empty() {
        "artifact"
    } else if meta["kind"] == "ask" || meta.get("ask").is_some() {
        "ask"
    } else if meta.get("merge").is_some() {
        "merge"
    } else {
        "report"
    };
    json!({ "kind": kind, "artifacts": artifacts })
}

/// `GET /channels/{id}/threads/{rootId}/results`.
pub async fn list_thread_results(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, root_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !crate::lists::is_zod_uuid(&id) || !crate::lists::is_zod_uuid(&root_id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid uuid",
        );
    }
    let q = match parse_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let pool = read.as_ref();
    match super::channels::visible(pool, &me.id, &id).await {
        Ok(true) => {}
        Ok(false) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "not a member of this dm channel",
            );
        }
        Err(e) => return internal(e),
    }
    match sqlx::query_scalar::<_, i32>(ROOT_SQL)
        .bind(&root_id)
        .bind(&id)
        .fetch_optional(pool)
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
    let rows = match sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(results_sql())
        .bind(&id)
        .bind(&root_id)
        .bind(q.before)
        .bind(q.limit + 1)
        .fetch_all(pool)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    json_ok(page_body(rows, q.limit))
}

/// 오름차순 행(한 줄 더 읽은 것)을 답 본문으로. 넘친 줄은 가장 옛 줄(맨 앞)이다.
fn page_body(mut rows: Vec<(String, String, i64, Option<String>, bool)>, limit: i64) -> String {
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.remove(0);
    }
    let next_before = if has_more {
        rows.first().map(|r| r.2)
    } else {
        None
    };
    let mut out = String::from("{\"messages\":[");
    for (i, (body, ..)) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let mut body = body.clone();
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        super::msg_list::put_key(&mut body, "result", &result_of(&parsed));
        out.push_str(&body);
    }
    out.push_str("],\"hasMore\":");
    out.push_str(if has_more { "true" } else { "false" });
    out.push_str(",\"nextBefore\":");
    match next_before {
        Some(s) => out.push_str(&s.to_string()),
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get(
            "/channels/{id}/threads/{rootId}/results",
            list_thread_results,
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
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_scopes_channel_thread_and_results() {
        let s = results_sql();
        assert!(s.contains(
            "m.channel_id = $1::uuid and m.thread_root_id = $2::uuid and m.deleted_at is null and ("
        ));
        assert!(s.contains("m.seq < $3"));
        assert!(s.contains("limit $4"));
        assert!(s.contains("join artifact_version rav on rav.attachment_id = ra.id"));
        assert!(s.contains("m.meta ? 'merge'"));
        assert!(s.contains("m.meta->>'kind' = 'report' and m.lane = 'human'"));
        assert!(s.contains("'latestVersion'"), "첨부의 artifact 칸");
    }

    #[test]
    fn root_check_binds_channel_and_top_level() {
        assert!(ROOT_SQL.contains("channel_id = $2::uuid"));
        assert!(ROOT_SQL.contains("thread_root_id is null"));
    }

    #[test]
    fn query_defaults_clamps_and_rejects() {
        assert_eq!(
            parse_query(None),
            Ok(Query {
                before: i64::MAX,
                limit: 100
            })
        );
        assert_eq!(
            parse_query(Some("before=42&limit=9999&x=1")),
            Ok(Query {
                before: 42,
                limit: 500
            })
        );
        assert!(parse_query(Some("limit=0")).is_err());
        assert!(parse_query(Some("before=-1")).is_err());
        assert!(parse_query(Some("before=abc")).is_err());
        assert!(parse_query(Some("limit=1&limit=2")).is_err());
    }

    #[test]
    fn result_kind_and_versions() {
        let a = json!({"meta":{}, "attachments":[{"id":"x","artifact":{"artifactId":"A","version":1,"latestVersion":3}}]});
        assert_eq!(
            result_of(&a),
            json!({"kind":"artifact","artifacts":[{"artifactId":"A","version":1,"latestVersion":3,"isLatest":false}]})
        );
        assert_eq!(result_of(&json!({"meta":{"kind":"ask"}}))["kind"], "ask");
        assert_eq!(result_of(&json!({"meta":{"ask":{}}}))["kind"], "ask");
        assert_eq!(result_of(&json!({"meta":{"merge":{}}}))["kind"], "merge");
        assert_eq!(
            result_of(&json!({"meta":{"kind":"report"}}))["kind"],
            "report"
        );
    }

    #[test]
    fn page_drops_oldest_overflow_and_sets_cursor() {
        let row = |seq: i64| {
            (
                format!("{{\"seq\":{seq},\"meta\":{{\"ask\":{{}}}}}}"),
                String::new(),
                seq,
                None,
                false,
            )
        };
        let full = page_body(vec![row(1), row(2), row(3)], 2);
        let v: Value = serde_json::from_str(&full).unwrap();
        assert_eq!(v["hasMore"], true);
        assert_eq!(v["nextBefore"], 2);
        assert_eq!(v["messages"].as_array().unwrap().len(), 2);
        assert_eq!(v["messages"][0]["seq"], 2);
        assert_eq!(v["messages"][0]["result"]["kind"], "ask");
        let last: Value = serde_json::from_str(&page_body(vec![row(1)], 2)).unwrap();
        assert_eq!(last["hasMore"], false);
        assert_eq!(last["nextBefore"], Value::Null);
    }

    #[test]
    fn privileges_cover_tables() {
        let tables: Vec<_> = THREAD_RESULTS_READ_PRIVILEGES
            .iter()
            .map(|(t, _)| *t)
            .collect();
        for t in [
            "message",
            "attachment",
            "artifact_version",
            "artifact",
            "message_reaction",
            "thread_status",
        ] {
            assert!(results_sql().contains(t), "{t}");
            assert!(tables.contains(&t), "{t}");
        }
    }
}
