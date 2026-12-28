//! 클레임 토큰 해시 심기(`claim_seed.rs`)가 TS `seedClaimToken` 과 같은 규칙으로 도는지 본다.
//! - 기동 거절·빈 값: 진짜 바이너리를 띄운다(DB 없이 돈다 — 형식은 DB 에 닿기 전에 본다).
//! - 심지 못한 기동: 진짜 바이너리를 서버로 띄워, 거절하는지와 다시 심을 것이 없으면 뜨는지 본다.
//! - 심기·두 번 기동: `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//!   `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 쓰기 풀 심기는 그 역할(`CLAIM_SEED_PRIVILEGES` 만 가진 쓰기 역할)로 돈다.
use harkroom_server::claim_seed::{CLAIM_SEED_PRIVILEGES, seed};
use sqlx::PgPool;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn front() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_harkroom-server"));
    for k in [
        "CLAIM_TOKEN_HASH",
        "HARKROOM_RUST_MIGRATE",
        "DATABASE_MIGRATE_URL",
        "DATABASE_URL",
        "DATABASE_WRITE_URL",
        "UPSTREAM_URL",
        "HARKROOM_REQUIRE_GRANTS",
    ] {
        c.env_remove(k);
    }
    c
}

fn random_hash() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).unwrap();
    hex::encode(b)
}

#[test]
fn wrong_shape_refuses_start() {
    for bad in ["hk_claim_rawtoken", "abc", &"g".repeat(64)] {
        let out = front().env("CLAIM_TOKEN_HASH", bad).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{bad}: {err}");
        assert!(
            err.contains("refusing to start — CLAIM_TOKEN_HASH must be a sha256 hex digest"),
            "{bad}: {err}"
        );
    }
}

#[test]
fn empty_value_skips_seeding() {
    // 비면 심기를 건너뛰고 다음 단계(서버 env 읽기)로 간다 — 거기서 `DATABASE_URL` 이 없어 멈추는 것으로 본다.
    for empty in ["", "   "] {
        let out = front().env("CLAIM_TOKEN_HASH", empty).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("CLAIM_TOKEN_HASH"), "{err}");
        assert!(!err.contains("claim token"), "{err}");
        assert!(err.contains("DATABASE_URL is required"), "{err}");
    }
}

/// `used_at` 을 글자로(시각 형 없이 대조한다). 행이 없으면 `None`.
async fn row(pool: &PgPool, hash: &str) -> Option<(Option<String>,)> {
    sqlx::query_as("select used_at::text from claim_token where token_hash = $1")
        .bind(hash)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn seed_once_and_keep_used_at() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, CLAIM_SEED_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    // 쓰기 풀 심기: 처음엔 넣고, 소진된 뒤 다시 심어도 `used_at` 을 되살리지 않는다.
    let h = random_hash();
    assert!(seed(&w, &h).await.unwrap());
    assert_eq!(row(&admin, &h).await, Some((None,)));
    sqlx::query("update claim_token set used_at = now() - interval '1 hour' where token_hash = $1")
        .bind(&h)
        .execute(&admin)
        .await
        .unwrap();
    let used = row(&admin, &h).await.unwrap().0.unwrap();
    assert!(!seed(&w, &h).await.unwrap());
    assert_eq!(row(&admin, &h).await, Some((Some(used),)));
}

#[tokio::test]
async fn binary_seeds_on_start_and_second_start_keeps_used_at() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let h = random_hash();
    // 진짜 바이너리를 `HARKROOM_RUST_MIGRATE=only`(마이그레이션 Job 꼴)로 띄운다 — 마이그레이션 직후 심고 끝난다.
    // 대문자·공백을 섞어 TS 와 같이 다듬는지도 본다.
    let start = || {
        front()
            .env("HARKROOM_RUST_MIGRATE", "only")
            .env("DATABASE_MIGRATE_URL", &url)
            .env("CLAIM_TOKEN_HASH", format!(" {} ", h.to_uppercase()))
            .output()
            .unwrap()
    };
    let first = start();
    let err = String::from_utf8_lossy(&first.stderr);
    assert_eq!(first.status.code(), Some(0), "{err}");
    assert!(err.contains("front: claim token seeded"), "{err}");
    assert_eq!(row(&admin, &h).await, Some((None,)));

    // 클레임으로 소진된 뒤 재시작.
    sqlx::query("update claim_token set used_at = now() - interval '1 hour' where token_hash = $1")
        .bind(&h)
        .execute(&admin)
        .await
        .unwrap();
    let used = row(&admin, &h).await.unwrap().0.unwrap();
    let second = start();
    let err = String::from_utf8_lossy(&second.stderr);
    assert_eq!(second.status.code(), Some(0), "{err}");
    assert!(
        err.contains("front: claim token already present — left as is"),
        "{err}"
    );
    assert_eq!(row(&admin, &h).await, Some((Some(used),)));
}

/// 서버로 띄워 뜨거나(`listening`) 스스로 끝날 때까지 본다. `(떴나, stderr)` — 떴으면 바로 끈다.
fn serve(read_url: &str, write_url: &str, envs: &[(&str, &str)]) -> (bool, String) {
    let mut child = front()
        .env("DATABASE_URL", read_url)
        .env("DATABASE_WRITE_URL", write_url)
        .env("PORT", "0")
        .envs(envs.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let err = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut log, mut up) = (String::new(), false);
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                log.push_str(&line);
                log.push('\n');
                if line.contains("front: listening on") {
                    up = true;
                    break;
                }
            }
            // 스스로 끝나 stderr 가 닫혔다.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("server neither listened nor exited: {log}");
            }
        }
    }
    if up {
        let _ = child.kill();
        let _ = child.wait();
    } else {
        assert_eq!(child.wait().unwrap().code(), Some(1), "{log}");
    }
    (up, log)
}

/// `claim_token` 넣기만 뺀 쓰기 역할. 이름을 돌려준다(시험 끝에 [`drop_role`]).
async fn role_without_seed_grant(admin: &PgPool) -> String {
    let role = format!("rw_noseed_{}", &random_hash()[..12]);
    for q in [
        format!("create role {role} login password '{role}'"),
        format!("grant pg_read_all_data to {role}"),
        format!("grant insert, update, delete on all tables in schema public to {role}"),
        format!("grant usage on all sequences in schema public to {role}"),
        format!("revoke insert on claim_token from {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(admin)
            .await
            .unwrap();
    }
    role
}

async fn drop_role(admin: &PgPool, role: &str) {
    for q in [format!("drop owned by {role}"), format!("drop role {role}")] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(admin)
            .await
            .unwrap();
    }
}

fn url_as(url: &str, role: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap();
    let host = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    format!("{scheme}://{role}:{role}@{host}")
}

async fn add_human(admin: &PgPool) {
    sqlx::query(
        "insert into account (handle, login_id, display_name, kind, is_admin, role, password_hash) \
         values ('owner1', 'owner1', 'Owner', 'human', true, 'owner', 'x')",
    )
    .execute(admin)
    .await
    .unwrap();
}

const REFUSED: &str = "front: refusing to start — claim token not seeded:";

#[tokio::test]
async fn missing_privilege_refuses_start_unless_settled() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let role = role_without_seed_grant(&admin).await;
    let w = url_as(&url, &role);
    let h = random_hash();
    let claim = [("CLAIM_TOKEN_HASH", h.as_str())];

    // 해시를 주지 않은 설치는 그대로 뜬다.
    let (up, log) = serve(&url, &w, &[]);
    assert!(up, "{log}");
    assert!(!log.contains("claim token"), "{log}");

    // 심지 못했으면 권한 강제를 켜지 않아도(안 줌·끔) 거절한다.
    for extra in [None, Some(("HARKROOM_REQUIRE_GRANTS", "0"))] {
        let envs: Vec<_> = claim.into_iter().chain(extra).collect();
        let (up, log) = serve(&url, &w, &envs);
        assert!(!up, "{log}");
        assert!(log.contains(REFUSED), "{log}");
        assert_eq!(row(&admin, &h).await, None);
    }

    // 다른 해시의 행은 이 해시를 심은 것이 아니다.
    assert!(seed(&admin, &random_hash()).await.unwrap());
    let (up, log) = serve(&url, &w, &claim);
    assert!(!up, "{log}");

    // 이미 심겼으면 뜬다. 소진된 뒤에도 뜨고 `used_at` 은 그대로다.
    assert!(seed(&admin, &h).await.unwrap());
    let (up, log) = serve(&url, &w, &claim);
    assert!(up, "{log}");
    sqlx::query("update claim_token set used_at = now() - interval '1 hour' where token_hash = $1")
        .bind(&h)
        .execute(&admin)
        .await
        .unwrap();
    let used = row(&admin, &h).await;
    let (up, log) = serve(&url, &w, &claim);
    assert!(up, "{log}");
    assert_eq!(row(&admin, &h).await, used);

    // 행이 없어도 사람 계정이 있으면 뜬다.
    sqlx::query("delete from claim_token")
        .execute(&admin)
        .await
        .unwrap();
    add_human(&admin).await;
    let (up, log) = serve(&url, &w, &claim);
    assert!(up, "{log}");
    drop_role(&admin, &role).await;
}

#[tokio::test]
async fn failed_privilege_check_refuses_start_unless_claimed() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    // 표가 없으면 권한 확인 질의(`has_column_privilege`)가 오류를 낸다.
    sqlx::query("alter table claim_token rename to claim_token_away")
        .execute(&admin)
        .await
        .unwrap();
    let h = random_hash();
    for require in ["0", "1"] {
        let envs = [
            ("CLAIM_TOKEN_HASH", h.as_str()),
            ("HARKROOM_REQUIRE_GRANTS", require),
        ];
        let (up, log) = serve(&url, &url, &envs);
        assert!(!up, "{log}");
        assert!(log.contains(REFUSED), "{log}");
        assert!(log.contains("privilege check failed"), "{log}");
    }
    add_human(&admin).await;
    let (up, log) = serve(&url, &url, &[("CLAIM_TOKEN_HASH", &h)]);
    assert!(up, "{log}");
}

#[tokio::test]
async fn server_seeds_with_write_pool_and_restarts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let h = random_hash();
    let claim = [("CLAIM_TOKEN_HASH", h.as_str())];
    let (up, log) = serve(&url, &url, &claim);
    assert!(up, "{log}");
    assert!(log.contains("front: claim token seeded"), "{log}");
    assert_eq!(row(&admin, &h).await, Some((None,)));
    // 클레임이 끝난 뒤 다시 시작.
    add_human(&admin).await;
    sqlx::query("update claim_token set used_at = now() where token_hash = $1")
        .bind(&h)
        .execute(&admin)
        .await
        .unwrap();
    let used = row(&admin, &h).await;
    let (up, log) = serve(&url, &url, &claim);
    assert!(up, "{log}");
    assert!(log.contains("already present — left as is"), "{log}");
    assert_eq!(row(&admin, &h).await, used);
}
