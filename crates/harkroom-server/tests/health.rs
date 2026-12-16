//! S5.4 H1 — `/healthz`·`/readyz`·`/metrics` 를 앞단이 TS 와 같은 경로·꼴·코드·인증으로 답하는지.
//! DB 를 쓰는 `/metrics` 200 시험은 `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::http::{Method, StatusCode};
use common::{send, serve};
use harkroom_server::auth::{MetricsToken, hash_token};
use harkroom_server::health::{
    AVCS_STALL_MS, AvcsHealth, avcs_connected, avcs_health, canonical_avcs,
};
use harkroom_server::routes::{self, AppState, MOVED, OPEN};
use serde_json::Value;

fn lazy_pool(url: &str) -> sqlx::PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_secs(2))
        .connect_lazy(url)
        .unwrap()
}

async fn front(pool: sqlx::PgPool) -> String {
    front_with(pool, None).await
}

async fn front_with(pool: sqlx::PgPool, metrics_token: Option<&str>) -> String {
    let state = AppState {
        pool,
        write: None,
        trust: Default::default(),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        metrics_token: MetricsToken::from_env_value(metrics_token),
    };
    let app = routes::router(state, MOVED);
    format!("http://{}", serve(app).await)
}

const DEAD_DB: &str = "postgres://nobody@127.0.0.1:1/none";

fn env_or(k: &str) -> Option<String> {
    std::env::var(k)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 앞단이 TS 없이 내는 네 칸 — `version`(env → 구운 판)·`commit`(env → null)·`push`(sweeper 없음 → off)·`mail`(SMTP env 없음 → off).
fn assert_own_fields(v: &Value) {
    let conf: Value = serde_json::from_str(include_str!(
        "../../../packages/desktop/src-tauri/tauri.conf.json"
    ))
    .unwrap();
    // 구운 판은 정본 파일의 판과 같다(`build.rs`).
    assert_eq!(
        harkroom_server::health::BUILD_VERSION,
        conf["version"].as_str()
    );
    let want_version =
        env_or("HARKROOM_VERSION").unwrap_or_else(|| conf["version"].as_str().unwrap().into());
    assert_eq!(v["version"], Value::from(want_version));
    assert_eq!(
        v["commit"],
        env_or("HARKROOM_COMMIT").map_or(Value::Null, Value::from)
    );
    assert_eq!(v["push"], "off");
    let mail_env = std::env::vars().any(|(k, v)| {
        (k.starts_with("HARKROOM_SMTP_") || k == "HARKROOM_MAIL_FROM") && !v.trim().is_empty()
    });
    if !mail_env {
        assert_eq!(v["mail"], "off");
    }
    // startedAt 은 앞단 프로세스의 것(TS 의 것이 아니다), JS toISOString 꼴.
    let started = v["startedAt"].as_str().unwrap();
    assert_ne!(started, "2026-01-01T00:00:00.000Z");
    assert_eq!(started.len(), 24, "{started}");
    assert!(started.ends_with('Z') && started.as_bytes()[10] == b'T');
}

#[tokio::test]
async fn healthz_is_open_and_does_not_borrow_version_from_ts() {
    let base = front(lazy_pool(DEAD_DB)).await;
    let (s, h, t) = send(&base, Method::GET, "/healthz", &[], "").await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert!(
        h["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["ok"], true);
    // avcs 도 TS 에서 옮겨 싣지 않는다 — 가짜 TS 는 `connected: true` 지만 앞단은 `projection_status` 를 본다(DB 가 죽었으니 false, 설정 여부는 모름).
    assert_eq!(
        v["avcs"],
        serde_json::json!({ "connected": false, "configured": null })
    );
    // 가짜 TS 의 push·mail·version·commit(ok·off·9.9.9·abc1234)은 싣지 않는다.
    assert_ne!(v["version"], "9.9.9");
    assert_ne!(v["commit"], "abc1234");
    assert_own_fields(&v);
}

#[tokio::test]
async fn healthz_without_ts_still_answers_all_fields() {
    let base = front(lazy_pool(DEAD_DB)).await;
    let (s, _, t) = send(&base, Method::GET, "/healthz", &[], "").await;
    assert_eq!(s, StatusCode::OK);
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(
        v["avcs"],
        serde_json::json!({ "connected": false, "configured": null })
    );
    assert!(v["version"].is_string(), "{t}");
    assert_own_fields(&v);
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "avcs",
            "commit",
            "extraHarnesses",
            "mail",
            "ok",
            "push",
            "startedAt",
            "version"
        ]
    );
}

#[tokio::test]
async fn readyz_is_open_and_500s_when_db_is_down() {
    let base = front(lazy_pool(DEAD_DB)).await;
    let (s, _, t) = send(&base, Method::GET, "/readyz", &[], "").await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["error"]["code"], "internal");
}

#[tokio::test]
async fn metrics_requires_an_account() {
    let base = front(lazy_pool(DEAD_DB)).await;
    let (s, _, t) = send(&base, Method::GET, "/metrics", &[], "").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{t}");
}

const METRICS_TOKEN: &str = "scrape-only-test-token";

#[test]
fn metrics_token_env_parse_and_debug_hide_value() {
    assert!(!MetricsToken::from_env_value(None).is_on());
    assert!(!MetricsToken::from_env_value(Some("")).is_on());
    assert!(!MetricsToken::from_env_value(Some(" \t")).is_on());
    let on = MetricsToken::from_env_value(Some(" abc "));
    assert!(on.is_on());
    assert!(!format!("{on:?}").contains("abc"));
    let mut h = axum::http::HeaderMap::new();
    h.insert("authorization", "Bearer abc".parse().unwrap());
    assert!(on.matches(&h));
    assert!(!MetricsToken::from_env_value(None).matches(&h));
    h.insert("authorization", "Bearer abcd".parse().unwrap());
    assert!(!on.matches(&h));
    h.insert("authorization", "Bearer ab".parse().unwrap());
    assert!(!on.matches(&h));
}

#[test]
fn open_rows_are_in_the_table_and_projection_status_is_moved() {
    for k in OPEN {
        assert!(MOVED.iter().any(|m| m.key == *k), "{k}");
    }
    // a6f481561 이 GET /projection/status 를 Rust 로 옮겼다(TS 가 투영 루프를 돌 때는 빈 상태를 답한다).
    assert!(MOVED.iter().any(|m| m.path == "/projection/status"));
    assert_eq!(
        canonical_avcs("https://avcs.example.com/"),
        Some("https://avcs.example.com".into())
    );
    assert_eq!(
        canonical_avcs("http://avcs.example.com:8080/a/"),
        Some("http://avcs.example.com:8080/a".into())
    );
    assert_eq!(canonical_avcs("ftp://avcs.example.com"), None);
}

#[tokio::test]
async fn metrics_and_readyz_with_db() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let acct: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ('h1_me', 'h1_me', 'human', 'h1_me') \
         on conflict (handle) do update set handle = excluded.handle returning id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "h1-metrics-session-token";
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day') on conflict do nothing")
        .bind(hash_token(token))
        .bind(&acct)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "update projection_config set avcs_base_url = 'https://avcs.example.com/' where id = true",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("insert into projection_cursor(repo, avcs_base_url, last_log_index) values ('o/r', 'https://avcs.example.com', 42), ('o/r', 'https://old.example.com', 7) on conflict do nothing")
        .execute(&pool)
        .await
        .unwrap();
    let base = front(pool.clone()).await;
    let (s, _, t) = send(&base, Method::GET, "/readyz", &[], "").await;
    assert_eq!((s, t.as_str()), (StatusCode::OK, r#"{"ok":true}"#));
    let auth = format!("Bearer {token}");
    let (s, h, t) = send(
        &base,
        Method::GET,
        "/metrics",
        &[("authorization", &auth)],
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(
        h["content-type"],
        "text/plain; version=0.0.4; charset=utf-8"
    );
    for name in [
        "# TYPE harkroom_http_requests_total counter",
        "# TYPE harkroom_embed_requests_total counter",
        "# TYPE harkroom_embed_request_duration_seconds histogram",
        "# TYPE harkroom_memory_search_duration_seconds histogram",
        "# TYPE harkroom_memory_search_fallbacks_total counter",
        "# TYPE harkroom_db_pool_total gauge",
        "# TYPE harkroom_db_pool_idle gauge",
        "# TYPE harkroom_projection_cursor gauge",
        "# TYPE harkroom_agent_oldest_unread_seconds gauge",
    ] {
        assert!(t.contains(name), "{name} in {t}");
    }
    // 현재 avcs 서버(끝 `/` 를 뗀 값)의 커서만 — 다른 서버의 같은 repo 행은 싣지 않는다.
    assert!(
        t.contains("harkroom_projection_cursor{repo=\"o/r\"} 42\n"),
        "{t}"
    );
    assert!(!t.contains("} 7\n"), "{t}");

    // 지표 전용 토큰(`HARKROOM_METRICS_TOKEN`) — `/metrics` 하나에만 통하고, 계정 토큰은 그대로 통한다.
    let on = front_with(pool.clone(), Some(METRICS_TOKEN)).await;
    let scrape = format!("Bearer {METRICS_TOKEN}");
    let (s, _, t) = send(
        &on,
        Method::GET,
        "/metrics",
        &[("authorization", &scrape)],
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert!(
        t.contains("# TYPE harkroom_http_requests_total counter"),
        "{t}"
    );
    let (s, _, t) = send(
        &on,
        Method::GET,
        "/metrics",
        &[("authorization", &auth)],
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "account token still reads: {t}");
    for bad in [
        format!("Bearer {METRICS_TOKEN}x"),
        format!("Bearer {}", &METRICS_TOKEN[1..]),
        format!("bearer {METRICS_TOKEN}"),
        METRICS_TOKEN.to_string(),
        "Bearer ".to_string(),
    ] {
        let (s, _, t) = send(&on, Method::GET, "/metrics", &[("authorization", &bad)], "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{bad}: {t}");
        assert!(!t.contains(METRICS_TOKEN), "{t}");
    }
    let (s, _, _) = send(&on, Method::GET, "/metrics", &[], "").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // 다른 라우트에서는 계정이 아니다 — 계정 토큰은 같은 라우트에서 200 이다.
    let (s, _, t) = send(
        &on,
        Method::GET,
        "/teams",
        &[("authorization", &scrape)],
        "",
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "metrics token is not an account: {t}"
    );
    let (s, _, t) = send(&on, Method::GET, "/teams", &[("authorization", &auth)], "").await;
    assert_eq!(s, StatusCode::OK, "{t}");
    // env 가 없거나 비었으면 전용 토큰 경로는 꺼진다(지금 동작 그대로).
    for off in [None, Some(""), Some("  ")] {
        let base = front_with(pool.clone(), off).await;
        let (s, _, _) = send(
            &base,
            Method::GET,
            "/metrics",
            &[("authorization", &scrape)],
            "",
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{off:?}");
        let (s, _, _) = send(
            &base,
            Method::GET,
            "/metrics",
            &[("authorization", &auth)],
            "",
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{off:?}");
    }
}

/// `avcs.connected` 는 투영 루프가 쓴 줄에서 — 설정됐고·붙었고·마지막 폴링이 5분 안일 때만 true.
#[test]
fn avcs_connected_needs_configured_connected_and_fresh_poll() {
    let now = 10_000_000;
    assert!(avcs_connected(true, true, Some(now - 1_000), now));
    assert!(avcs_connected(true, true, Some(now - AVCS_STALL_MS), now));
    // 루프가 멈춘 뒤 남은 낡은 true 는 믿지 않는다.
    assert!(!avcs_connected(
        true,
        true,
        Some(now - AVCS_STALL_MS - 1),
        now
    ));
    assert!(!avcs_connected(true, true, None, now));
    assert!(!avcs_connected(false, true, Some(now), now));
    assert!(!avcs_connected(true, false, Some(now), now));
}

/// `avcs.configured` 는 줄의 `configured` 그대로 — 주소가 없으면 「끊김」이 아니라 「미설정」으로 읽힌다. 줄을 못 읽으면 모름(`None`).
#[test]
fn avcs_health_tells_unconfigured_from_disconnected() {
    let now = 10_000_000;
    // 주소가 없다: 루프가 configured=false 를 쓴다.
    assert_eq!(
        avcs_health(Some((false, false, None)), now),
        AvcsHealth {
            connected: false,
            configured: Some(false)
        }
    );
    // 주소는 있는데 붙지 못했다 · 폴링이 낡았다 → 끊김.
    for row in [
        (true, false, Some(now)),
        (true, true, Some(now - AVCS_STALL_MS - 1)),
    ] {
        assert_eq!(
            avcs_health(Some(row), now),
            AvcsHealth {
                connected: false,
                configured: Some(true)
            }
        );
    }
    assert_eq!(
        avcs_health(Some((true, true, Some(now))), now),
        AvcsHealth {
            connected: true,
            configured: Some(true)
        }
    );
    // 줄이 없거나 DB 가 답하지 않았다 — 설정 여부를 지어내지 않는다.
    assert_eq!(
        avcs_health(None, now),
        AvcsHealth {
            connected: false,
            configured: None
        }
    );
}

/// 요청 지표(s39 A) — `main.rs` 처럼 합친 라우터 바깥에 건 층이 경로 **틀**로 세고(원시 id 아님), 틀 밖은 `unmatched` 하나로.
/// 응답 글자·status 는 그대로다.
#[tokio::test]
async fn request_metrics_label_by_route_template() {
    let a = axum::Router::new().route(
        "/s39a/{id}/x",
        axum::routing::get(|| async { (StatusCode::CREATED, "made") }),
    );
    let b = axum::Router::new().route("/s39a-b", axum::routing::get(|| async { "b" }));
    let app = a
        .merge(b)
        .fallback(|| async { (StatusCode::NOT_FOUND, "nf") })
        .layer(axum::middleware::from_fn(
            harkroom_server::http_metrics::observe,
        ));
    let base = format!("http://{}", serve(app).await);
    let (s, _, t) = send(&base, Method::GET, "/s39a/secret-id-1/x", &[], "").await;
    assert_eq!((s, t.as_str()), (StatusCode::CREATED, "made"));
    send(&base, Method::GET, "/s39a/secret-id-2/x", &[], "").await;
    send(&base, Method::GET, "/s39a-b", &[], "").await;
    let (s, _, t) = send(&base, Method::GET, "/s39a-nope/secret-id-3", &[], "").await;
    assert_eq!((s, t.as_str()), (StatusCode::NOT_FOUND, "nf"));
    let mut out = String::new();
    harkroom_server::http_metrics::render(&mut out);
    assert!(
        out.contains(
            "harkroom_http_requests_total{method=\"GET\",route=\"/s39a/:id/x\",status=\"201\"} 2\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "harkroom_http_requests_total{method=\"GET\",route=\"/s39a-b\",status=\"200\"} 1\n"
        ),
        "{out}"
    );
    assert!(out.contains("route=\"unmatched\",status=\"404\""), "{out}");
    assert!(!out.contains("secret-id"), "{out}");
}
