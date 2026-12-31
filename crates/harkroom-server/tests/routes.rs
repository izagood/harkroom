//! 라우트 표(`routes.rs`)가 옮긴 줄만 Rust 로 답하고 나머지는 404 `not_found`(TS 넘김 닫음)인지, 그리고 대조 시험 틀이 어긋남을 잡는지 본다.
//! DB 는 쓰지 않는다 — 풀은 연결하지 않는 lazy 풀이고, 익명 요청은 인증에서 DB 를 읽지 않는다.
mod common;

use axum::http::{Method, StatusCode};
use axum::routing::{get, post};
use common::{Case, contrast, send, serve};
use harkroom_server::routes::{self, AppState, MOVED, Moved};

fn lazy_pool() -> sqlx::PgPool {
    // 포트 1 — 쓰면 실패한다. 이 시험의 요청은 DB 를 읽지 않아야 한다.
    sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap()
}

async fn moved_handler() -> &'static str {
    "rust moved"
}

const TABLE: &[Moved] = &[
    Moved {
        key: "GET /moved",
        path: "/moved",
        route: || get(moved_handler),
    },
    Moved {
        key: "POST /items/{id}",
        path: "/items/{id}",
        route: || post(moved_handler),
    },
];

async fn front(table: &'static [Moved]) -> String {
    front_with(table, None).await
}

/// `origins` 는 env `CORS_ORIGINS` 값.
async fn front_with(table: &'static [Moved], origins: Option<&str>) -> String {
    let state = AppState {
        pool: lazy_pool(),
        write: None,
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(origins)),
        metrics_token: Default::default(),
    };
    let app = routes::router(state, table);
    format!("http://{}", serve(app).await)
}

async fn body(base: &str, m: Method, path: &str) -> (StatusCode, String) {
    let (s, _, t) = send(base, m, path, &[], "").await;
    (s, t)
}

/// 404 `not_found` 인지(넘김을 닫은 자리의 고정 답).
async fn closed(base: &str, m: Method, path: &str) -> bool {
    let (s, t) = body(base, m, path).await;
    s == StatusCode::NOT_FOUND && t.contains("\"not_found\"")
}

#[tokio::test]
async fn moved_rows_answer_here_and_everything_else_is_404() {
    let f = front(TABLE).await;
    assert_eq!(body(&f, Method::GET, "/moved").await.1, "rust moved");
    assert!(
        closed(&f, Method::POST, "/moved").await,
        "옮기지 않은 메서드는 405 가 아니라 404 not_found(상류로 가지 않음)"
    );
    assert_eq!(body(&f, Method::POST, "/items/abc").await.1, "rust moved");
    assert!(closed(&f, Method::GET, "/items/abc").await);
    assert!(closed(&f, Method::GET, "/other").await);
    let (s, t) = body(&f, Method::GET, "/front/healthz").await;
    assert_eq!(s, 200);
    assert!(t.contains("\"front\":\"rust\""));
}

#[test]
fn active_lists_every_row() {
    assert_eq!(
        routes::active(TABLE),
        vec!["GET /moved", "POST /items/{id}"]
    );
}

/// 표의 key 가 `"<메서드> <path>"` 와 같고 겹치지 않는지.
#[test]
fn moved_table_keys_are_method_and_path() {
    for table in [MOVED, TABLE] {
        let mut seen = std::collections::HashSet::new();
        for m in table {
            let (method, path) = m.key.split_once(' ').expect(m.key);
            assert_eq!(path, m.path, "{}", m.key);
            assert!(
                ["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method),
                "{}",
                m.key
            );
            assert!(seen.insert(m.key), "겹친 줄 {}", m.key);
        }
    }
}

#[tokio::test]
async fn contrast_harness_catches_status_media_and_body_drift() {
    use serde_json::json;
    // axum 의 json 기능은 켜지 않았다 — 손으로 JSON 응답을 만든다.
    #[allow(non_snake_case)]
    fn Json(v: serde_json::Value) -> ([(&'static str, &'static str); 1], String) {
        ([("content-type", "application/json")], v.to_string())
    }
    let ts = axum::Router::new()
        .route(
            "/same",
            get(|| async { Json(json!({"a":1,"b":[1,2],"at":"t1"})) }),
        )
        .route("/status", get(|| async { (StatusCode::FORBIDDEN, "no") }))
        .route("/body", get(|| async { Json(json!({"a":1})) }));
    let rs = axum::Router::new()
        // 키 순서·시각만 다르다 → 같다고 본다.
        .route(
            "/same",
            get(|| async { Json(json!({"at":"t2","b":[1,2],"a":1})) }),
        )
        .route(
            "/status",
            get(|| async { (StatusCode::UNAUTHORIZED, "no") }),
        )
        .route("/body", get(|| async { Json(json!({"a":2})) }));
    let ts = format!("http://{}", serve(ts).await);
    let rs = format!("http://{}", serve(rs).await);
    let diff = contrast(
        &ts,
        &rs,
        &[
            Case::get("same", "/same").ignore("/at"),
            Case::get("status", "/status"),
            Case::get("body", "/body"),
        ],
    )
    .await;
    assert_eq!(diff.len(), 2, "{diff:#?}");
    assert!(diff[0].starts_with("status"));
    assert!(diff[1].starts_with("body"));
}

/// 11-14 「Load failed」 장애 재발 막기 — 앞단이 직접 답하는 응답에 CORS 머리가 있어야 한다.
#[tokio::test]
async fn moved_responses_carry_cors() {
    let f = front(TABLE).await;
    let o = [("origin", "tauri://localhost")];
    let (s, h, _) = send(&f, Method::GET, "/moved", &o, "").await;
    assert_eq!(s, 200);
    assert_eq!(
        h.get("access-control-allow-origin").unwrap(),
        "tauri://localhost"
    );
    assert_eq!(h.get("vary").unwrap(), "Origin");
    assert!(
        h.get("access-control-expose-headers")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("x-harkroom-notified")
    );
    assert!(h.get("access-control-allow-credentials").is_none());
    // 출처가 없으면 Allow-Origin 은 없고 Vary·Expose 는 있다(@fastify/cors 와 같음).
    let (_, h, _) = send(&f, Method::GET, "/moved", &[], "").await;
    assert!(h.get("access-control-allow-origin").is_none());
    assert_eq!(h.get("vary").unwrap(), "Origin");
}

/// 답하는 줄의 응답과 견줄 CORS 머리 — 이름마다 값 전부(두 번 붙었으면 둘이 나온다).
fn cors_heads(h: &axum::http::HeaderMap) -> Vec<(&'static str, Vec<String>)> {
    [
        "access-control-allow-origin",
        "access-control-expose-headers",
        "access-control-allow-credentials",
        "vary",
    ]
    .into_iter()
    .map(|n| {
        let all = h.get_all(n).iter();
        (n, all.map(|v| v.to_str().unwrap().to_owned()).collect())
    })
    .collect()
}

/// 없는 경로·없는 메서드의 404 도 답하는 줄과 **같은** CORS 머리를 한 번만 싣는다. 머리가 없으면 새 데스크톱이 옛 서버의
/// 404(그런 기능 없음)를 읽지 못하고 `Failed to fetch` 로 끝난다. 상태·본문은 그대로다.
#[tokio::test]
async fn closed_404_carries_the_same_cors_as_served_rows() {
    const APP: &str = "tauri://localhost";
    let closed_body = harkroom_server::proxy::closed();
    let closed_body = http_body_util::BodyExt::collect(closed_body.into_body())
        .await
        .unwrap()
        .to_bytes();
    // (CORS_ORIGINS, 요청 출처, 기대하는 Allow-Origin)
    for (origins, origin, allow) in [
        (Some(APP), Some(APP), Some(APP)),
        (Some(APP), Some("https://other.example"), None),
        (Some(APP), None, None),
        (None, Some(APP), Some(APP)),
        (Some("*"), Some(APP), Some("*")),
    ] {
        let f = front_with(TABLE, origins).await;
        let o: Vec<(&str, &str)> = origin.map(|o| ("origin", o)).into_iter().collect();
        let (s, served, _) = send(&f, Method::GET, "/moved", &o, "").await;
        assert_eq!(s, StatusCode::OK);
        let want: Vec<String> = allow.iter().map(|s| s.to_string()).collect();
        assert_eq!(cors_heads(&served)[0].1, want, "{origins:?} {origin:?}");
        for (m, path) in [
            (Method::GET, "/other"),
            (Method::POST, "/other"),
            (Method::POST, "/moved"),
        ] {
            let (s, h, t) = send(&f, m.clone(), path, &o, "").await;
            let at = format!("{origins:?} {origin:?} {m} {path}");
            assert_eq!(s, StatusCode::NOT_FOUND, "{at}");
            assert_eq!(t.as_bytes(), &closed_body[..], "{at}");
            assert_eq!(h.get("content-type").unwrap(), "application/json", "{at}");
            assert_eq!(cors_heads(&h), cors_heads(&served), "{at}");
        }
    }
}

/// `main.rs` 가 합치는 꼴(코어 줄 + 앞단 라우터 + 전체 프리플라이트 층)에서도 같다: 코어 줄 옆의 없는 메서드, 어디에도 없는 경로,
/// 그리고 인증 머리를 실은 사전 요청.
#[tokio::test]
async fn closed_404_carries_cors_in_the_assembled_front() {
    use harkroom_server::cors::{Cors, layer, preflight_layer};
    use harkroom_server::route_table::{Table, ts_fallback};
    const APP: &str = "tauri://localhost";
    let cors = std::sync::Arc::new(Cors::from_env_value(Some(APP)));
    let core = Table::<()>::new()
        .get("/core/{id}", || async { "core" })
        .map(|r| r.layer(axum::middleware::from_fn_with_state(cors.clone(), layer)))
        .finish()
        .router;
    let state = AppState {
        pool: lazy_pool(),
        write: None,
        trust: Default::default(),
        cors: cors.clone(),
        metrics_token: Default::default(),
    };
    let app = ts_fallback(core, cors.clone())
        .merge(routes::router(state, TABLE))
        .layer(axum::middleware::from_fn_with_state(cors, preflight_layer));
    let f = format!("http://{}", serve(app).await);

    for (origin, allow) in [
        (APP, vec![APP.to_owned()]),
        ("https://other.example", vec![]),
    ] {
        let o = [("origin", origin)];
        let (s, served, t) = send(&f, Method::GET, "/core/1", &o, "").await;
        assert_eq!((s, t.as_str()), (StatusCode::OK, "core"));
        assert_eq!(cors_heads(&served)[0].1, allow);
        for (m, path) in [(Method::POST, "/core/1"), (Method::GET, "/other")] {
            let (s, h, t) = send(&f, m.clone(), path, &o, "").await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{m} {path}");
            assert!(t.contains("\"not_found\""), "{t}");
            assert_eq!(cors_heads(&h), cors_heads(&served), "{origin} {m} {path}");
        }
        let pre = [
            ("origin", origin),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "authorization"),
        ];
        for path in ["/core/1", "/other"] {
            let (s, h, _) = send(&f, Method::OPTIONS, path, &pre, "").await;
            assert_eq!(s, StatusCode::NO_CONTENT, "{path}");
            assert_eq!(cors_heads(&h)[0].1, allow, "{origin} {path}");
            let allowed = h.get("access-control-allow-headers").unwrap();
            assert!(allowed.to_str().unwrap().contains("authorization"));
        }
    }
}
