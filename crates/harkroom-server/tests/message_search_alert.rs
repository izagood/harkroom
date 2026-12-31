//! 검색이 새 표를 읽는데 그 표를 고치는 뒤쪽 작업이 못 뜨면 기동 로그에 `ALERT` 가 남는가 — 진짜 바이너리를 띄워 로그를 본다.
//! 시험 DB 는 글 없이 마이그레이션이 돈 새 DB 라 스위치가 없어도 새 표로 찾는다(312).
//! `HARKROOM_TEST_DATABASE_URL`(슈퍼유저)이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use sqlx::{AssertSqlSafe, PgPool};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const READS_TABLE: &str = "front: message search reads message_search";
const ON: &str = "front: loop message.search on";
const ALERT: &str = "front: ALERT loop message.search off — ";

fn test_url() -> Option<String> {
    let url = std::env::var("HARKROOM_TEST_DATABASE_URL").ok();
    if url.is_none() {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
    }
    url
}

/// 시험이 어떻게 끝나든 띄운 서버를 멈춘다.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 서버를 띄워 검색 작업을 켰는지 껐는지 적을 때까지의 로그 줄들.
async fn boot(read: &str, write: &str, envs: &[(&str, &str)]) -> Vec<String> {
    let id = hex::encode(getrandom::u64().unwrap().to_be_bytes());
    let log = std::env::temp_dir().join(format!("message-search-alert-{id}.log"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_harkroom-server"));
    for (k, _) in std::env::vars() {
        if k.starts_with("HARKROOM_") || k == "CLAIM_TOKEN_HASH" || k == "DATABASE_MIGRATE_URL" {
            cmd.env_remove(k);
        }
    }
    let mut server = Server(
        cmd.env("DATABASE_URL", read)
            .env("DATABASE_WRITE_URL", write)
            .env("PORT", "0")
            .envs(envs.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(40);
    let lines = loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        // 쓰는 중인 마지막 줄은 다음에 본다.
        let whole = text.rfind('\n').map_or("", |end| &text[..end]);
        if whole.lines().any(|l| l.contains("loop message.search o")) {
            break whole.lines().map(str::to_owned).collect();
        }
        let exited = server.0.try_wait().unwrap();
        assert!(
            exited.is_none() && Instant::now() < until,
            "no search worker line (exit {exited:?}): {text}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    drop(server);
    let _ = std::fs::remove_file(&log);
    lines
}

fn has(lines: &[String], line: &str) -> bool {
    lines.iter().any(|l| l == line)
}

/// 작업을 못 띄웠다는 `ALERT` 줄.
fn alerts(lines: &[String]) -> Vec<&String> {
    lines.iter().filter(|l| l.starts_with(ALERT)).collect()
}

/// 검색 표 권한(14-1)만 빠진 쓰기 역할.
struct Role {
    db: PgPool,
    name: String,
    url: String,
}

impl Role {
    async fn without_search_grants(url: &str) -> Role {
        let db = PgPool::connect(url).await.unwrap();
        let name = format!(
            "msa_{}",
            hex::encode(getrandom::u64().unwrap().to_be_bytes())
        );
        let (scheme, rest) = url.split_once("://").unwrap();
        let host = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
        let role = Role {
            url: format!("{scheme}://{name}:{name}@{host}"),
            name: name.clone(),
            db,
        };
        role.exec(format!(
            "create role {name} login password '{name}'; grant pg_read_all_data to {name}; \
             grant insert, update, delete on all tables in schema public to {name}; \
             grant all on all sequences in schema public to {name}; \
             revoke all on message_search, message_search_queue, message_search_copy from {name}"
        ))
        .await;
        role
    }

    async fn exec(&self, sql: String) {
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&self.db)
            .await
            .unwrap();
    }

    async fn drop(self) {
        // 멈춘 서버의 연결이 아직 닫히는 중일 수 있다.
        let name = &self.name;
        self.exec(format!(
            "select pg_terminate_backend(pid) from pg_stat_activity where usename = '{name}'; \
             drop owned by {name}; drop role {name}"
        ))
        .await;
    }
}

/// DB 앞에 서서 `application_name` 이 `refuse` 인 연결만 끊는다 — 요청용 쓰기 연결은 되고 작업 전용 연결만 안 되는 때를 만든다.
/// 이 길로 붙는 주소를 돌려준다.
async fn refusing(url: &str, refuse: &'static str) -> String {
    let (head, rest) = url.rsplit_once('@').unwrap();
    let (host, db) = rest.split_once('/').unwrap();
    let host = host.to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let host = host.clone();
            tokio::spawn(async move {
                // 첫 묶음: 길이(4바이트, 자신 포함) 뒤에 이름·값들. TLS 를 껐으므로 평문이다.
                let len = client.read_u32().await.unwrap();
                let mut start = vec![0; len as usize - 4];
                client.read_exact(&mut start).await.unwrap();
                let wanted = format!("application_name\0{refuse}\0");
                if start.windows(wanted.len()).any(|w| w == wanted.as_bytes()) {
                    return;
                }
                let mut server = TcpStream::connect(host).await.unwrap();
                server.write_u32(len).await.unwrap();
                server.write_all(&start).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    format!("{head}@127.0.0.1:{port}/{db}?sslmode=disable")
}

#[tokio::test]
async fn a_running_worker_does_not_alert() {
    let Some(url) = test_url() else { return };
    let lines = boot(&url, &url, &[]).await;
    assert!(has(&lines, READS_TABLE) && has(&lines, ON), "{lines:#?}");
    assert!(alerts(&lines).is_empty(), "{lines:#?}");
}

#[tokio::test]
async fn missing_write_privileges_alert() {
    let Some(url) = test_url() else { return };
    let role = Role::without_search_grants(&url).await;
    let lines = boot(&url, &role.url, &[]).await;
    role.drop().await;
    assert!(has(&lines, READS_TABLE) && !has(&lines, ON), "{lines:#?}");
    let alerts = alerts(&lines);
    assert_eq!(alerts.len(), 1, "{lines:#?}");
    assert!(
        alerts[0].contains("missing privileges") && alerts[0].contains("INSERT on message_search"),
        "{alerts:?}"
    );
}

#[tokio::test]
async fn a_failed_worker_connection_alerts() {
    let Some(url) = test_url() else { return };
    let write = refusing(&url, "hk-search").await;
    let lines = boot(&url, &write, &[]).await;
    assert!(has(&lines, READS_TABLE) && !has(&lines, ON), "{lines:#?}");
    let alerts = alerts(&lines);
    assert_eq!(alerts.len(), 1, "{lines:#?}");
    assert!(alerts[0].contains("connect failed"), "{alerts:?}");
}

/// 옛 검색으로 읽으면 작업이 못 떠도 검색에 지장이 없다 — 까닭만 적는다.
#[tokio::test]
async fn the_old_search_does_not_alert() {
    let Some(url) = test_url() else { return };
    let role = Role::without_search_grants(&url).await;
    let old = [("HARKROOM_MESSAGE_SEARCH_READ", "message")];
    let lines = boot(&url, &role.url, &old).await;
    role.drop().await;
    assert!(!has(&lines, READS_TABLE), "{lines:#?}");
    assert!(alerts(&lines).is_empty(), "{lines:#?}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("front: loop message.search off — missing privileges")),
        "{lines:#?}"
    );
}
