//! 실행 자격 줄의 회사/개인 표시(`core/account_side.rs`, 325)를 실제 스키마와 HTTP 길에서 본다: 누가 바꿀 수 있나, 누구에게 보이나,
//! 에이전트의 차례를 바꿀 때 회사와 개인을 넘나드는지의 판정. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::account_side::{Side, crosses, set};
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_combo_routes::ExecComboState;
use harkroom_server::core::exec_credential as xc;
use harkroom_server::core::exec_credential_routes;
use harkroom_server::core::operator_pools::PRESENCE_UPSERT_SQL;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

struct X {
    pool: PgPool,
    write: PgPool,
    base: String,
}

impl X {
    async fn id(&self, sql: &'static str, binds: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sql);
        for b in binds {
            q = q.bind(b.to_string());
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn run(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(b.to_string());
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// 사람 하나와 로그인 세션 — 토큰은 이름과 같다.
    async fn human(&self, name: &str, role: &str) -> String {
        let id = self
            .id(
                "insert into account(handle, display_name, kind, login_id, role, is_admin) \
                 values ($1, $1, 'human', $1, $2, $2 = 'admin') returning id::text",
                &[name, role],
            )
            .await;
        self.token("session", name, &id).await;
        id
    }

    async fn token(&self, table: &str, token: &str, account: &str) {
        let sql = match table {
            "session" => {
                "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')"
            }
            _ => "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')",
        };
        self.run(sql, &[&hash_token(token), account]).await;
    }

    async fn agent(&self, name: &str, owner: &str) -> String {
        let id = self
            .id(
                "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
                &[name],
            )
            .await;
        self.run(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&id, owner],
        )
        .await;
        id
    }

    async fn device(&self, name: &str, owner: &str) -> String {
        self.id(
            "insert into operator (owner_account_id, name, token_hash) values ($1::uuid, $2, $2) returning id::text",
            &[owner, name],
        )
        .await
    }

    async fn pool_line(&self, device: &str, name: &str) -> String {
        self.id(
            "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name) \
             values ($2, 'pool', '{claude-code}', $1::uuid, 'claude-code', $2) returning id::text",
            &[device, name],
        )
        .await
    }

    async fn login_line(&self, device: &str, name: &str) -> String {
        self.id(
            "insert into exec_credential (name, kind, harnesses, operator_id) \
             values ($2, 'local', '{codex}', $1::uuid) returning id::text",
            &[device, name],
        )
        .await
    }

    async fn secret(&self, owner: &str, name: &str) -> String {
        self.id(
            "insert into secret(name, kind, owner_account_id) values ($2, 'text', $1::uuid) returning id::text",
            &[owner, name],
        )
        .await
    }

    /// (줄, 키 연결).
    async fn key_line(&self, owner: &str, name: &str) -> (String, String) {
        let secret = self.secret(owner, name).await;
        let link = self
            .id(
                "insert into exec_key_link (name, base_url, secret_id, secret_name) \
                 values ($1, 'https://api.example.com/v1', $2::uuid, $1) returning id::text",
                &[name, &secret],
            )
            .await;
        let line = self
            .id(
                "insert into exec_credential (name, kind, harnesses, key_link_id) \
                 values ($1, 'key', '{claude-code}', $2::uuid) returning id::text",
                &[name, &link],
            )
            .await;
        (line, link)
    }

    async fn uses(&self, agent: &str, lines: &[&str]) {
        self.run(
            "delete from agent_exec_credential where agent_id = $1::uuid",
            &[agent],
        )
        .await;
        for l in lines {
            self.run(
                "insert into agent_exec_credential (agent_id, credential_id) values ($1::uuid, $2::uuid)",
                &[agent, l],
            )
            .await;
        }
    }

    async fn put(&self, token: &str, line: &str, body: Value) -> (StatusCode, Value) {
        let bearer = format!("Bearer {token}");
        let (s, _, b) = common::send(
            &self.base,
            Method::PUT,
            &format!("/exec/credentials/{line}/account-side"),
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        (s, serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn mark(&self, token: &str, line: &str, side: Value) -> StatusCode {
        self.put(token, line, json!({ "accountSide": side }))
            .await
            .0
    }

    async fn side(&self, line: &str) -> Option<String> {
        sqlx::query_scalar("select account_side from exec_credential where id = $1::uuid")
            .bind(line)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn crosses(&self, agent: &str, person: &str, after: &[&str]) -> Option<bool> {
        let after: Vec<String> = after.iter().map(|s| s.to_string()).collect();
        // 쓰기 역할로 — 줄 잠금이 이 기능의 GRANT 로 서는지 함께 본다.
        let mut tx = self.write.begin().await.unwrap();
        crosses(&mut tx, agent, person, &after).await.unwrap()
    }
}

async fn setup() -> Option<X> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let app = exec_credential_routes::routes(
        ExecComboState {
            write: write.clone(),
            trust: Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        },
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        false,
        false,
        true,
    )
    .router;
    let base = format!("http://{}", common::serve(app).await);
    Some(X { pool, write, base })
}

#[tokio::test]
async fn only_the_signed_in_owner_marks_a_line() {
    let Some(x) = setup().await else { return };
    let owner = x.human("as-owner", "member").await;
    x.human("as-other", "member").await;
    x.human("as-admin", "admin").await;
    let bot = x.agent("as-bot", &owner).await;
    // 에이전트가 가진 두 가지 자격과 사람의 API 토큰.
    x.token("session", "as-bot-session", &bot).await;
    x.token("pat", "as-bot-pat", &bot).await;
    x.token("pat", "as-owner-pat", &owner).await;
    let me = Account {
        id: owner.clone(),
        handle: "as-owner".into(),
        display_name: "as-owner".into(),
        kind: "human".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let dev = x.device("as-dev", &owner).await;
    let (key, _) = x.key_line(&owner, "as-key").await;
    let lines = [
        x.pool_line(&dev, "as-pool").await,
        x.login_line(&dev, "as-login").await,
        key,
    ];
    for line in &lines {
        assert_eq!(x.side(line).await, None, "새 줄은 표시 없음이다");
        for who in ["as-bot-session", "as-bot-pat", "as-other", "as-admin"] {
            assert_eq!(
                x.mark(who, line, json!("company")).await,
                StatusCode::FORBIDDEN,
                "{who}"
            );
        }
        // 사람 계정의 API 토큰은 인증에서 먼저 막힌다. 그 앞이 열려도 표시는 로그인 세션만 바꾼다.
        assert_eq!(
            x.mark("as-owner-pat", line, json!("company")).await,
            StatusCode::UNAUTHORIZED
        );
        for via in [Some(Via::Pat), Some(Via::Operator), None] {
            let auth = Auth {
                via,
                ..Auth::default()
            };
            let done = set(&x.write, &me, &auth, line, Some(Side::Company)).await;
            assert!(matches!(done, Err(ComboError::Forbidden)), "{via:?}");
        }
        assert_eq!(x.side(line).await, None);
        for side in [json!("company"), json!("personal"), Value::Null] {
            let s = x.mark("as-owner", line, side.clone()).await;
            assert_eq!(s, StatusCode::NO_CONTENT);
            assert_eq!(x.side(line).await.as_deref(), side.as_str());
        }
    }
    // 같은 값을 다시 적은 것은 감사에 남지 않는다.
    x.mark("as-owner", &lines[0], Value::Null).await;
    let audits: Vec<(String, Value)> = sqlx::query_as(
        "select actor_id::text, detail from audit_log where action = 'exec.credential.side_set' and target = $1 order by id",
    )
    .bind(&lines[0])
    .fetch_all(&x.pool)
    .await
    .unwrap();
    let want = [
        (Value::Null, json!("company")),
        (json!("company"), json!("personal")),
        (json!("personal"), Value::Null),
    ]
    .map(|(b, a)| {
        (
            owner.clone(),
            json!({ "kind": "pool", "before": b, "after": a }),
        )
    });
    assert_eq!(audits, want);

    // 기기를 가리지 않는 로컬 줄은 아무도 못 적고, 표도 받지 않는다.
    let local = x
        .id(
            "select id::text from exec_credential where kind = 'local' and operator_id is null",
            &[],
        )
        .await;
    for who in ["as-owner", "as-admin"] {
        assert_eq!(
            x.mark(who, &local, json!("company")).await,
            StatusCode::FORBIDDEN
        );
    }
    assert!(
        sqlx::query("update exec_credential set account_side = 'company' where id = $1::uuid")
            .bind(&local)
            .execute(&x.pool)
            .await
            .is_err()
    );
    let ghost = "00000000-0000-4000-8000-000000000000";
    assert_eq!(
        x.mark("as-owner", ghost, json!("company")).await,
        StatusCode::NOT_FOUND
    );
    // 빠진 칸을 「지우기」로 읽지 않는다.
    x.mark("as-owner", &lines[0], json!("company")).await;
    for bad in [json!({}), json!({ "accountSide": "work" })] {
        let (s, _) = x.put("as-owner", &lines[0], bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    assert_eq!(x.side(&lines[0]).await.as_deref(), Some("company"));
}

#[tokio::test]
async fn the_mark_is_shown_to_the_owner_and_admins_only() {
    let Some(x) = setup().await else { return };
    let owner = x.human("av-owner", "member").await;
    x.human("av-other", "member").await;
    x.human("av-admin", "admin").await;
    let dev = x.device("av-dev", &owner).await;
    let (key, _) = x.key_line(&owner, "av-key").await;
    let lines = [x.pool_line(&dev, "av-pool").await, key];
    for l in &lines {
        x.mark("av-owner", l, json!("company")).await;
    }
    for (who, want) in [
        ("av-owner", json!("company")),
        ("av-admin", json!("company")),
        ("av-other", Value::Null),
    ] {
        let bearer = format!("Bearer {who}");
        let h = [("authorization", bearer.as_str())];
        let (s, _, b) = common::send(&x.base, Method::GET, "/exec/credentials", &h, "").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let v: Value = serde_json::from_str(&b).unwrap();
        // 단계 고르기 판의 목록도 같은 칸을 같은 사람에게만 싣는다.
        let tier: String = sqlx::query_scalar(xc::CREDENTIAL_LIST_TIER_SQL)
            .bind(
                x.id("select id::text from account where handle = $1", &[who])
                    .await,
            )
            .bind(who == "av-admin")
            .fetch_one(&x.pool)
            .await
            .unwrap();
        let tier: Value = serde_json::from_str(&tier).unwrap();
        for rows in [&v["credentials"], &tier] {
            for l in &lines {
                let row = rows.as_array().unwrap().iter().find(|r| r["id"] == **l);
                let row = row.unwrap().as_object().unwrap();
                assert_eq!(row.get("accountSide"), Some(&want), "{who}");
            }
        }
    }
}

#[tokio::test]
async fn a_change_is_direct_only_within_one_marked_side() {
    let Some(x) = setup().await else { return };
    let owner = x.human("ac-owner", "member").await;
    let bot = x.agent("ac-bot", &owner).await;
    let dev = x.device("ac-dev", &owner).await;
    let c1 = x.pool_line(&dev, "ac-one").await;
    let c2 = x.login_line(&dev, "ac-two").await;
    let (p1, _) = x.key_line(&owner, "ac-three").await;
    let bare = x.pool_line(&dev, "ac-four").await;
    for (l, side) in [(&c1, "company"), (&c2, "company"), (&p1, "personal")] {
        let s = x.mark("ac-owner", l, json!(side)).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
    }

    // 한 번도 정하지 않은 에이전트는 도는 기기의 로그인으로 돈다 — 어느 쪽인지 모른다.
    assert_eq!(x.crosses(&bot, &owner, &[&c1]).await, None);
    x.uses(&bot, &[&c1]).await;
    assert_eq!(x.crosses(&bot, &owner, &[&c2, &c1]).await, Some(false));
    assert_eq!(x.crosses(&bot, &owner, &[&p1]).await, Some(true));
    assert_eq!(x.crosses(&bot, &owner, &[&c1, &p1]).await, Some(true));
    assert_eq!(x.crosses(&bot, &owner, &[&bare]).await, None);
    assert_eq!(x.crosses(&bot, &owner, &[&c1, &bare]).await, None);
    assert_eq!(x.crosses(&bot, &owner, &[]).await, None);
    let ghost = "00000000-0000-4000-8000-000000000000";
    assert_eq!(x.crosses(&bot, &owner, &[&c1, ghost]).await, None);
    // 지금 쓰는 쪽에 표시가 없어도 모른다.
    x.uses(&bot, &[&c1, &bare]).await;
    assert_eq!(x.crosses(&bot, &owner, &[&c1]).await, None);
    // 표시를 지우면 그때부터 모른다.
    x.uses(&bot, &[&c1]).await;
    x.mark("ac-owner", &c1, Value::Null).await;
    assert_eq!(x.crosses(&bot, &owner, &[&c2]).await, None);
    // 남이 주인인 키 줄의 표시는 믿지 않는다 — 넣을 때도, 이미 쓰고 있을 때도.
    let other = x.human("ac-other", "member").await;
    let (theirs, _) = x.key_line(&other, "ac-five").await;
    let s = x.mark("ac-other", &theirs, json!("company")).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    x.uses(&bot, &[&c2]).await;
    assert_eq!(x.crosses(&bot, &owner, &[&c2, &theirs]).await, None);
    x.uses(&bot, &[&c2, &theirs]).await;
    assert_eq!(x.crosses(&bot, &owner, &[&c2]).await, None);
}

#[tokio::test]
async fn pointing_a_key_line_elsewhere_clears_its_mark() {
    let Some(x) = setup().await else { return };
    let owner = x.human("ak-owner", "member").await;
    let (line, link) = x.key_line(&owner, "ak-key").await;
    let (kept, _) = x.key_line(&owner, "ak-kept").await;
    let next = x.secret(&owner, "ak-next").await;
    for l in [&line, &kept] {
        x.mark("ak-owner", l, json!("personal")).await;
    }
    // 이름만 바꾸면 남는다.
    x.run(
        "update exec_key_link set name = 'ak-renamed', secret_id = secret_id where id = $1::uuid",
        &[&link],
    )
    .await;
    assert_eq!(x.side(&line).await.as_deref(), Some("personal"));
    x.run(
        "update exec_key_link set secret_id = $2::uuid where id = $1::uuid",
        &[&link, &next],
    )
    .await;
    assert_eq!(x.side(&line).await, None);
    x.mark("ak-owner", &line, json!("personal")).await;
    x.run(
        "update exec_key_link set base_url = 'https://other.example.com/v1' where id = $1::uuid",
        &[&link],
    )
    .await;
    assert_eq!(x.side(&line).await, None);
    assert_eq!(x.side(&kept).await.as_deref(), Some("personal"));
}

#[tokio::test]
async fn a_new_device_on_a_marked_pool_clears_the_mark() {
    let Some(x) = setup().await else { return };
    let owner = x.human("ap-owner", "member").await;
    let (first, second) = (
        x.device("ap-first", &owner).await,
        x.device("ap-second", &owner).await,
    );
    let line = x.pool_line(&first, "ap-pool").await;
    let other = x.pool_line(&first, "ap-other").await;
    // 표시 칸의 GRANT 가 없는 자리에서도 지워지는지는 트리거가 맡는다 — 기기 보고가 쓰는 문장 그대로 쓴다.
    let report = async |device: &str, usable: i32| {
        sqlx::query(PRESENCE_UPSERT_SQL)
            .bind(device)
            .bind("claude-code")
            .bind("ap-pool")
            .bind(usable)
            .bind(4)
            .execute(&x.pool)
            .await
            .unwrap();
    };
    report(&first, 1).await;
    for l in [&line, &other] {
        x.mark("ap-owner", l, json!("personal")).await;
    }
    report(&first, 2).await;
    assert_eq!(x.side(&line).await.as_deref(), Some("personal"));
    report(&second, 1).await;
    assert_eq!(x.side(&line).await, None);
    assert_eq!(x.side(&other).await.as_deref(), Some("personal"));
    // 다시 적으면 두 기기가 수를 보고해도 남는다.
    x.mark("ap-owner", &line, json!("company")).await;
    report(&first, 3).await;
    report(&second, 3).await;
    assert_eq!(x.side(&line).await.as_deref(), Some("company"));
}

#[tokio::test]
async fn a_key_value_from_someone_else_clears_the_mark() {
    let Some(x) = setup().await else { return };
    let owner = x.human("an-owner", "member").await;
    let bot = x.agent("an-bot", &owner).await;
    let (line, link) = x.key_line(&owner, "an-key").await;
    let (kept, _) = x.key_line(&owner, "an-kept").await;
    let secret = x
        .id(
            "select secret_id::text from exec_key_link where id = $1::uuid",
            &[&link],
        )
        .await;
    for l in [&line, &kept] {
        x.mark("an-owner", l, json!("company")).await;
    }
    let put = async |version: i32, by: Option<&str>| {
        sqlx::query("insert into secret_version(secret_id, version, sealed, size_bytes, created_by) values ($1::uuid, $2, 'x', 1, $3::uuid)")
            .bind(&secret)
            .bind(version)
            .bind(by)
            .execute(&x.write)
            .await
            .unwrap();
    };
    put(1, Some(&owner)).await;
    assert_eq!(x.side(&line).await.as_deref(), Some("company"));
    for (version, by) in [(2, Some(bot.as_str())), (3, None)] {
        x.mark("an-owner", &line, json!("company")).await;
        put(version, by).await;
        assert_eq!(x.side(&line).await, None, "{by:?}");
    }
    assert_eq!(x.side(&kept).await.as_deref(), Some("company"));
}
