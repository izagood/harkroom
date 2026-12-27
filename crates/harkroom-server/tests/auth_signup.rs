//! 초대 가입(`POST /auth/register`)이 이미 쓰는 로그인 ID·불리는 이름을 어떻게 거절하는지 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다). 쓰기 풀은 `AUTH_SIGNUP_PRIVILEGES`
//! 만 가진 역할이다. 거절마다 어느 칸인지 code 로 알리고, 초대가 유효하지 않으면 겹쳤는지 알리지 않는다.
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use harkroom_server::auth::hash_token;
use harkroom_server::core::auth_signup::{AUTH_SIGNUP_PRIVILEGES, AuthSignupState, routes};
use harkroom_server::cors::Cors;
use harkroom_server::rate_limit::RateLimiter;
use harkroom_server::trust_proxy;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use tower_service::Service;

struct Rig {
    admin: PgPool,
    app: Router,
    /// 이미 있는 사람: 로그인 ID `Taken_Login`, 이름 `taken-name`.
    inviter: String,
}

async fn rig() -> Option<Rig> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let write = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&write, AUTH_SIGNUP_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");
    let inviter = sqlx::query_scalar(
        "insert into account (kind, handle, display_name, login_id) \
         values ('human', 'taken-name', 'Taken', 'Taken_Login') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let app = routes(
        AuthSignupState {
            write,
            trust: Arc::new(trust_proxy::parse(None).unwrap()),
            limiter: Arc::new(RateLimiter::new(Box::new(|| 0), 100)),
        },
        Arc::new(Cors::from_env_value(None)),
    )
    .router;
    Some(Rig {
        admin,
        app,
        inviter,
    })
}

impl Rig {
    async fn invite(&self, token: &str) {
        sqlx::query("insert into invite (token_hash, created_by) values ($1, $2::uuid)")
            .bind(hash_token(token))
            .bind(&self.inviter)
            .execute(&self.admin)
            .await
            .unwrap();
    }

    /// 상태와 거절 code(성공이면 빈 글자).
    async fn register(&self, login_id: &str, handle: &str, token: &str) -> (StatusCode, String) {
        let body = json!({ "loginId": login_id, "handle": handle, "displayName": "New",
            "password": "example-pass", "inviteToken": token });
        let req = Request::post("/auth/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self.app.clone().call(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let code = v["error"]["code"].as_str().unwrap_or_default().to_string();
        (status, code)
    }
}

fn bad(code: &str) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, code.to_string())
}

#[tokio::test]
async fn tells_which_field_is_taken_and_keeps_the_invite() {
    let Some(r) = rig().await else { return };
    r.invite("hrki_one").await;
    assert_eq!(
        r.register("fresh", "taken-name", "hrki_one").await,
        bad("handle_taken")
    );
    assert_eq!(
        r.register("Taken_Login", "fresh", "hrki_one").await,
        bad("login_id_taken")
    );
    // 대소문자만 달라도 이미 쓰는 로그인 ID 다.
    assert_eq!(
        r.register("tAKEN_lOGIN", "fresh", "hrki_one").await,
        bad("login_id_taken")
    );
    // 거절은 초대를 쓰지 않는다 — 고쳐서 같은 초대로 들어간다.
    assert_eq!(
        r.register("fresh", "fresh", "hrki_one").await,
        (StatusCode::CREATED, String::new())
    );
    // 이제 쓴 초대다. 겹친 이름을 대도 초대 거절만 나온다.
    assert_eq!(
        r.register("Taken_Login", "taken-name", "hrki_one").await,
        bad("invalid_invite")
    );
}

#[tokio::test]
async fn without_a_valid_invite_taken_and_free_names_look_the_same() {
    let Some(r) = rig().await else { return };
    r.invite("hrki_revoked").await;
    r.invite("hrki_expired").await;
    for (sql, token) in [
        (
            "update invite set revoked_at = now() where token_hash = $1",
            "hrki_revoked",
        ),
        (
            "update invite set expires_at = now() - interval '1 hour' where token_hash = $1",
            "hrki_expired",
        ),
    ] {
        sqlx::query(sql)
            .bind(hash_token(token))
            .execute(&r.admin)
            .await
            .unwrap();
    }
    for token in ["hrki_unknown", "hrki_revoked", "hrki_expired"] {
        for (login_id, handle) in [("Taken_Login", "taken-name"), ("free", "free")] {
            assert_eq!(
                r.register(login_id, handle, token).await,
                bad("invalid_invite"),
                "{token} {login_id}"
            );
        }
    }
}

#[tokio::test]
async fn two_people_joining_at_once_with_the_same_name() {
    let Some(r) = rig().await else { return };
    for t in ["hrki_a", "hrki_b", "hrki_c", "hrki_d"] {
        r.invite(t).await;
    }
    // 가입 트랜잭션이 끝나기 전에 둘 다 INSERT 에 닿게 한다: 초대 소진(update)을 0.5초 늦춘다.
    sqlx::raw_sql(
        "create function slow_invite() returns trigger language plpgsql as \
           $$ begin perform pg_sleep(0.5); return new; end $$; \
         create trigger slow_invite before update on invite for each row execute function slow_invite();",
    )
    .execute(&r.admin)
    .await
    .unwrap();
    for (a, b, code) in [
        (
            ("one", "same", "hrki_a"),
            ("two", "same", "hrki_b"),
            "handle_taken",
        ),
        (
            ("Same", "three", "hrki_c"),
            ("same", "four", "hrki_d"),
            "login_id_taken",
        ),
    ] {
        let (x, y) = tokio::join!(r.register(a.0, a.1, a.2), r.register(b.0, b.1, b.2));
        let (won, lost) = if x.0 == StatusCode::CREATED {
            (x, y)
        } else {
            (y, x)
        };
        assert_eq!(won.0, StatusCode::CREATED);
        assert_eq!(lost, bad(code));
    }
}
