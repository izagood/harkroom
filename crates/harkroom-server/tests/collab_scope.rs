//! 협업 정보(제안·리스·투영 상태·지표·`lease.changed`)의 채널 가시성 조건과 저장소 연결 권한을 실제 Postgres + 가짜 avcs 로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use harkroom_server::auth::{AuthPools, MetricsToken, hash_token};
use harkroom_server::core::channel_create_update::{self, CreateUpdateState};
use harkroom_server::core::collab_read::{self, CollabState};
use harkroom_server::directory::PROJECTION_ERROR;
use harkroom_server::routes::{self, AppState, MOVED};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake {
    down: AtomicBool,
    /// 불린 경로 — 부른 계정이 볼 수 없는 저장소는 avcs 에 묻지도 않는다.
    seen: Mutex<Vec<String>>,
}

/// 저장소 `acme/<이름>` 마다 제안 하나(`title-<이름>`)와 리스 하나(`path-<이름>.rs`).
async fn avcs(State(f): State<Arc<Fake>>, uri: Uri) -> Response {
    let path = uri.path().to_owned();
    f.seen.lock().unwrap().push(path.clone());
    if f.down.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response();
    }
    let slug = ["open", "secret", "shared"]
        .into_iter()
        .find(|s| path.contains(s))
        .unwrap();
    let (intent, lease) = (format!("intent_{slug}"), format!("lease_{slug}"));
    let body = if path.ends_with("/events") {
        json!({ "oids": [intent] })
    } else if path.ends_with("/sync") {
        if uri.query().unwrap_or("").contains("since=0") {
            json!({ "cursor": 2, "oids": [intent, lease] })
        } else {
            json!({ "cursor": 2, "oids": [] })
        }
    } else if path.ends_with("/objects/fetch") {
        json!({ "objects": [
            { "oid": intent, "type": "intent", "owner": format!("key-{slug}"), "title": format!("title-{slug}") },
            { "oid": lease, "type": "lease", "actor": { "id": format!("key-{slug}") },
              "writeScopes": [format!("path-{slug}.rs")], "expiresAt": "2099-01-01T00:00:00Z" },
        ]})
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    ([("content-type", "application/json")], body.to_string()).into_response()
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

/// 계정과 세션(토큰 = 핸들).
async fn account(pool: &PgPool, handle: &str, kind: &str, role: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin, login_id) \
         values ($1, $1, $2, $3, $3 in ('owner','admin'), case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind, role],
    )
    .await;
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')")
        .bind(hash_token(handle))
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn channel(pool: &PgPool, name: &str, visibility: &str, repo: Option<&str>) -> String {
    sqlx::query_scalar(
        "insert into channel(name, kind, visibility, repo) values ($1, 'standard', $2, $3) returning id::text",
    )
    .bind(name)
    .bind(visibility)
    .bind(repo)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn join(pool: &PgPool, channel: &str, account: &str) {
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(channel)
        .bind(account)
        .execute(pool)
        .await
        .unwrap();
}

async fn grant(pool: &PgPool, account: &str, cap: &str, scope: &str) {
    sqlx::query(
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, $2, $3, $1::uuid)",
    )
    .bind(account)
    .bind(cap)
    .bind(scope)
    .execute(pool)
    .await
    .unwrap();
}

async fn serve(pool: &PgPool) -> String {
    let auth = AuthPools {
        read: pool.clone(),
        write: Some(pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let front = routes::router(
        AppState {
            pool: pool.clone(),
            write: None,
            trust: Default::default(),
            cors: cors.clone(),
            metrics_token: MetricsToken::from_env_value(Some("scrape")),
        },
        MOVED,
    );
    let collab = collab_read::routes(CollabState::new(pool.clone()), auth.clone(), cors.clone());
    let channels = channel_create_update::routes(
        CreateUpdateState {
            read: pool.clone(),
            write: pool.clone(),
            trust: harkroom_server::trust_proxy::parse(None).unwrap(),
        },
        auth,
        cors,
    );
    // 앞단의 fallback 은 하나뿐이다 — 나머지 둘은 fallback 이 없다.
    let app = collab.router.merge(channels.router).merge(front);
    format!("http://{}", common::serve(app).await)
}

async fn call(
    base: &str,
    m: Method,
    path: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value, String) {
    let auth = format!("Bearer {token}");
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    let (s, _, b) = common::send(base, m, path, &h, &body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null), b)
}

async fn get(base: &str, path: &str, token: &str) -> (Value, String) {
    let (s, v, raw) = call(base, Method::GET, path, token, Value::Null).await;
    assert_eq!(s, StatusCode::OK, "{token} {path}: {raw}");
    (v, raw)
}

fn repos(v: &Value) -> Vec<&str> {
    v["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repo"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn collab_reads_follow_channel_visibility() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let fake = Arc::new(Fake::default());
    let app = axum::Router::new().fallback(avcs).with_state(fake.clone());
    let avcs_url = format!("http://{}", common::serve(app).await);
    let base = serve(&pool).await;

    let member = account(&pool, "cs-member", "human", "member").await;
    let outsiders = ["cs-outsider", "cs-guest", "cs-agent", "cs-admin"];
    account(&pool, "cs-outsider", "human", "member").await;
    account(&pool, "cs-guest", "human", "guest").await;
    account(&pool, "cs-agent", "agent", "member").await;
    account(&pool, "cs-admin", "human", "admin").await;
    let open = channel(&pool, "cs-open", "public", Some("acme/open")).await;
    let secret = channel(&pool, "cs-secret", "private", Some("acme/secret")).await;
    let shared_pub = channel(&pool, "cs-shared-pub", "public", Some("acme/shared")).await;
    let shared_priv = channel(&pool, "cs-shared-priv", "private", Some("acme/shared")).await;
    join(&pool, &secret, &member).await;
    join(&pool, &shared_priv, &member).await;
    let members: i64 = sqlx::query_scalar("select count(*) from channel_member")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(members, 2, "멤버는 cs-member 하나뿐이다");

    // ---- 주소가 없으면 누구에게나 「연결 안 함」 ----
    for who in ["cs-member", "cs-admin"] {
        let (v, _) = get(&base, "/collab/proposals", who).await;
        assert_eq!(
            v,
            json!({ "baseUrl": null, "configured": false, "repos": [] })
        );
    }

    sqlx::query(
        "insert into projection_config(id, avcs_base_url) values (true, $1) \
         on conflict (id) do update set avcs_base_url = excluded.avcs_base_url",
    )
    .bind(&avcs_url)
    .execute(&pool)
    .await
    .unwrap();
    // 투영 한 바퀴 — 리스·커서·상태 줄·이벤트가 진짜 길로 쌓인다.
    let failed = harkroom_server::loops::projection::cycle(&pool, None)
        .await
        .unwrap();
    assert!(!failed);
    let events: Vec<String> = sqlx::query_scalar(
        "select event::text from event_outbox where event->>'type' = 'lease.changed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!events.is_empty());
    for e in &events {
        assert!(!e.contains("acme") && !e.contains("repo"), "{e}");
    }

    // ---- 볼 수 없는 계정이 먼저: avcs 에 그 저장소를 묻지 않는다 ----
    fake.seen.lock().unwrap().clear();
    get(&base, "/collab/proposals", "cs-outsider").await;
    let seen = fake.seen.lock().unwrap().join(" ");
    assert!(seen.contains("open") && seen.contains("shared"), "{seen}");
    assert!(!seen.contains("secret"), "{seen}");

    // ---- 멤버: 전부 보이고, 저장소 캐시가 찬다 ----
    let (v, raw) = get(&base, "/collab/proposals", "cs-member").await;
    assert_eq!(repos(&v), ["acme/open", "acme/secret", "acme/shared"]);
    assert!(raw.contains("title-secret"));
    let mut both = vec![shared_pub.clone(), shared_priv.clone()];
    both.sort();
    assert_eq!(v["repos"][2]["channelIds"], json!(both));
    assert_eq!(
        (&v["baseUrl"], &v["configured"]),
        (&json!(""), &json!(true))
    );
    let (v, _) = get(&base, "/leases", "cs-member").await;
    assert_eq!(v["leases"].as_array().unwrap().len(), 3);
    assert_eq!(v["leases"][1]["path"], "path-secret.rs");

    let hidden = [
        "acme/secret",
        "title-secret",
        "path-secret",
        "key-secret",
        "intent_secret",
        secret.as_str(),
        shared_priv.as_str(),
    ];
    let clean = |who: &str, raw: &str| {
        for h in hidden {
            assert!(!raw.contains(h), "{who}: {h} in {raw}");
        }
    };
    for who in outsiders {
        let (v, raw) = get(&base, "/collab/proposals", who).await;
        clean(who, &raw);
        assert_eq!(repos(&v), ["acme/open", "acme/shared"], "{who}");
        assert_eq!(v["repos"][0]["channelIds"], json!([open]), "{who}");
        assert_eq!(
            v["repos"][0]["proposals"][0]["title"], "title-open",
            "{who}"
        );
        assert_eq!(v["repos"][1]["channelIds"], json!([shared_pub]), "{who}");
        // 주소는 관리자만. 나머지는 빈 글자(옛 앱이 `null` 로 「연결 안 함」을 가린다).
        let want = if who == "cs-admin" {
            avcs_url.as_str()
        } else {
            ""
        };
        assert_eq!(v["baseUrl"], want, "{who}");
        assert_eq!(v["configured"], true, "{who}");
        let (v, raw) = get(&base, "/leases", who).await;
        clean(who, &raw);
        assert_eq!(v["leases"].as_array().unwrap().len(), 2, "{who}: {raw}");
    }

    // ---- 상태·지표에는 누구에게도 저장소 이름이 없다 ----
    for who in outsiders.into_iter().chain(["cs-member"]) {
        let (v, raw) = get(&base, "/projection/status", who).await;
        assert!(!raw.contains("acme"), "{who}: {raw}");
        assert_eq!(v["repo"], Value::Null);
        assert_eq!((&v["state"], &v["lastError"]), (&json!("ok"), &Value::Null));
    }
    for who in outsiders.into_iter().chain(["cs-member", "scrape"]) {
        let (_, raw) = get(&base, "/metrics", who).await;
        assert!(!raw.contains("acme"), "{who}");
        assert!(
            raw.contains("\nharkroom_projection_cursor 6\n"),
            "{who}: 저장소 셋 × 2"
        );
    }

    // ---- 멤버에서 빠진 직후 ----
    sqlx::query("delete from channel_member where channel_id = $1::uuid")
        .bind(&secret)
        .execute(&pool)
        .await
        .unwrap();
    for path in ["/collab/proposals", "/leases"] {
        let (_, raw) = get(&base, path, "cs-member").await;
        assert!(!raw.contains("secret"), "{path}: {raw}");
        assert!(raw.contains("acme/shared"), "{path}: {raw}");
    }

    // ---- avcs 가 답하지 않을 때 ----
    fake.down.store(true, Ordering::SeqCst);
    let (v, raw) = get(&base, "/collab/proposals", "cs-outsider").await;
    clean("down", &raw);
    assert_eq!(repos(&v), ["acme/open", "acme/shared"]);
    assert_eq!(v["repos"][0]["error"], "unreachable");
    assert!(
        harkroom_server::loops::projection::cycle(&pool, None)
            .await
            .unwrap()
    );
    let (v, raw) = get(&base, "/projection/status", "cs-admin").await;
    assert!(!raw.contains("acme") && !raw.contains("events"), "{raw}");
    assert_eq!(
        (&v["state"], &v["lastError"]),
        (&json!("stalled"), &json!(PROJECTION_ERROR))
    );
}

#[tokio::test]
async fn only_human_admins_link_repositories() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let base = serve(&pool).await;
    account(&pool, "rl-admin", "human", "admin").await;
    account(&pool, "rl-member", "human", "member").await;
    account(&pool, "rl-agent-admin", "agent", "admin").await;
    let ch = channel(&pool, "rl-ch", "public", Some("acme/a")).await;
    for (who, kind) in [("rl-manager", "human"), ("rl-agent", "agent")] {
        let id = account(&pool, who, kind, "member").await;
        grant(&pool, &id, "channel.create", "").await;
        grant(&pool, &id, "channel.manage", "").await;
    }
    let path = format!("/channels/{ch}");
    let row = || async {
        sqlx::query_as::<_, (String, String, Option<String>)>(
            "select name, topic, repo from channel where id = $1::uuid",
        )
        .bind(&ch)
        .fetch_one(&pool)
        .await
        .unwrap()
    };

    // ---- 권한 없는 멤버: 지금처럼 만들기도 고치기도 못 한다 ----
    let (s, v, _) = call(
        &base,
        Method::POST,
        "/channels",
        "rl-member",
        json!({ "name": "rl-x" }),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("forbidden"))
    );
    let (s, v, _) = call(
        &base,
        Method::PATCH,
        &path,
        "rl-member",
        json!({ "repo": "acme/b" }),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("forbidden"))
    );

    // ---- 채널을 만들고 관리할 수 있지만 사람 관리자가 아닌 계정 ----
    for who in ["rl-manager", "rl-agent", "rl-agent-admin"] {
        let name = format!("{who}-new");
        let (s, v, _) = call(
            &base,
            Method::POST,
            "/channels",
            who,
            json!({ "name": name, "repo": "acme/b" }),
        )
        .await;
        assert_eq!(
            (s, &v["error"]["code"]),
            (StatusCode::FORBIDDEN, &json!("repo_link_admin_only")),
            "{who}"
        );
        let n: i64 = sqlx::query_scalar("select count(*) from channel where name = $1")
            .bind(&name)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "{who}: 거절이면 채널도 서지 않는다");
        let (s, v, raw) = call(
            &base,
            Method::POST,
            "/channels",
            who,
            json!({ "name": name, "repo": "" }),
        )
        .await;
        assert_eq!(
            (s, &v["repo"]),
            (StatusCode::CREATED, &Value::Null),
            "{who}: {raw}"
        );

        // 바꾸기·풀기 — 함께 보낸 다른 칸도 쓰지 않는다.
        for repo in [json!("acme/b"), Value::Null, json!("")] {
            let (s, v, _) = call(
                &base,
                Method::PATCH,
                &path,
                who,
                json!({ "topic": "no", "repo": repo }),
            )
            .await;
            assert_eq!(
                (s, &v["error"]["code"]),
                (StatusCode::FORBIDDEN, &json!("repo_link_admin_only")),
                "{who} {repo}"
            );
        }
        assert_eq!(
            row().await,
            ("rl-ch".into(), "".into(), Some("acme/a".into())),
            "{who}"
        );
        // 같은 값을 함께 보내거나 안 보내면 다른 칸은 고쳐진다.
        for body in [
            json!({ "topic": who, "repo": "acme/a" }),
            json!({ "topic": "" }),
        ] {
            let (s, v, raw) = call(&base, Method::PATCH, &path, who, body.clone()).await;
            assert_eq!(
                (s, &v["topic"], &v["repo"]),
                (StatusCode::OK, &body["topic"], &json!("acme/a")),
                "{who}: {raw}"
            );
        }
        // 연결이 없는 채널에 새로 넣기 — 자기가 만든 채널이어도 같다.
        let own = one(
            &pool,
            "select id::text from channel where name = $1",
            &[&name],
        )
        .await;
        let own = format!("/channels/{own}");
        let (s, _, _) = call(&base, Method::PATCH, &own, who, json!({ "repo": "acme/b" })).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{who}");
        let (s, _, _) = call(
            &base,
            Method::PATCH,
            &own,
            who,
            json!({ "topic": "t", "repo": null }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{who}: 없음과 없음은 같은 값이다");
    }
    let gone = "/channels/00000000-0000-4000-8000-000000000000";
    let (s, _, _) = call(
        &base,
        Method::PATCH,
        gone,
        "rl-manager",
        json!({ "repo": "acme/b" }),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // ---- 관리자(사람): 만들기·바꾸기·풀기 ----
    let (s, v, _) = call(
        &base,
        Method::POST,
        "/channels",
        "rl-admin",
        json!({ "name": "rl-adm", "repo": "acme/b" }),
    )
    .await;
    assert_eq!((s, &v["repo"]), (StatusCode::CREATED, &json!("acme/b")));
    for repo in [json!("acme/c"), Value::Null] {
        let (s, v, _) = call(
            &base,
            Method::PATCH,
            &path,
            "rl-admin",
            json!({ "repo": repo }),
        )
        .await;
        assert_eq!((s, &v["repo"]), (StatusCode::OK, &repo));
    }
}
