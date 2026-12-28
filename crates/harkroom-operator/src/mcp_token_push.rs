//! 새 MCP OAuth 토큰을 **이미 쓴 러너 설정**에 넣는다 — 옛 Node 오퍼레이터(P3 에서 지움) `run.ts` 의 `pushTokens`·1분 `refreshDue` 이식.
//!
//! 러너 설정(`<operator>/mcp/<agentId>.json`)의 `Authorization` 은 배정 때 한 번 구워진다. 이 배선이 없으면 데스크톱에서
//! 다시 인증하거나 토큰이 refresh 돼도 러너가 다시 뜰 때까지 옛 토큰이 남아 턴마다 401(`AUTH_HEADER_REJECTED`)이 난다.
//! - 인증 완료: `McpOAuth::set_on_token` 으로 그 자리에서 넣는다.
//! - 러너의 거절 보고(`mcp.authRejected`): [`on_rejected`] 가 상태를 고치고, 새 토큰을 받았으면 넣는다.
//! - 1분마다 만료가 가까운 것을 refresh 하고 새 토큰을 넣는다(턴이 없어도 돈다 — 긴 턴 도중 만료되지 않게).
use crate::bridge::{McpRejected, McpRejectedHook};
use crate::mcp_config::rewrite_mcp_config_tokens;
use crate::mcp_oauth::{McpOAuth, RejectOutcome};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

const REFRESH_EVERY: Duration = Duration::from_secs(60);

/// 토큰 값은 찍지 않는다 — 이름과 고친 파일 수만.
fn push(dir: &std::path::Path, updates: &BTreeMap<String, (String, String)>) {
    if updates.is_empty() {
        return;
    }
    let n = rewrite_mcp_config_tokens(dir, updates);
    if n > 0 {
        let names: Vec<&str> = updates.keys().map(String::as_str).collect();
        eprintln!("MCP OAuth: 러너 설정 {n}개에 새 토큰({})", names.join(", "));
    }
}

/// 인증 완료 통지를 걸고 1분 refresh 스레드를 띄운다. 프로세스가 끝날 때까지 돈다.
pub fn start(oauth: Arc<McpOAuth>, mcp_dir: PathBuf) {
    let dir = mcp_dir.clone();
    oauth.set_on_token(Box::new(move |name, url, token| {
        let mut u = BTreeMap::new();
        u.insert(name.to_string(), (url.to_string(), token.to_string()));
        push(&dir, &u);
    }));
    let _ = std::thread::Builder::new()
        .name("mcp-oauth-refresh".into())
        .spawn(move || {
            loop {
                std::thread::sleep(REFRESH_EVERY);
                match oauth.refresh_due() {
                    Ok(u) => push(&mcp_dir, &u),
                    Err(e) => eprintln!("MCP OAuth: refresh 주기 실패: {}", e.message),
                }
            }
        });
}

/// 처리를 기다리는 거절 보고의 상한 — 넘치면 버린다(다음 턴이 다시 알린다).
const REJECT_QUEUE: usize = 64;

/// 러너의 거절 보고를 받는 손잡이. refresh 는 HTTP 라 링크를 읽는 스레드가 아니라 작업 스레드 하나에서 차례로 한다.
pub fn on_rejected(oauth: Arc<McpOAuth>, mcp_dir: PathBuf) -> McpRejectedHook {
    let (tx, rx) = sync_channel::<McpRejected>(REJECT_QUEUE);
    let _ = std::thread::Builder::new()
        .name("mcp-oauth-reject".into())
        .spawn(move || {
            for r in rx {
                handle_rejected(&oauth, &mcp_dir, &r);
            }
        });
    Box::new(move |r| {
        let _ = tx.try_send(r);
    })
}

/// 로그에는 저장소에 있는 이름만 남긴다 — 보고의 문자열을 그대로 찍지 않는다.
fn handle_rejected(oauth: &McpOAuth, dir: &std::path::Path, r: &McpRejected) {
    for name in &r.servers {
        let what = match oauth.report_rejected(name, r.turn_started_at_ms, &r.agent_id) {
            Ok(RejectOutcome::Ignored("unknown")) => continue,
            Ok(RejectOutcome::Ignored(why)) => format!("무시({why})"),
            Ok(RejectOutcome::Expired) => "expired".into(),
            Ok(RejectOutcome::Rejected) => "rejected".into(),
            Ok(RejectOutcome::Refreshed { url, access_token }) => {
                push(dir, &BTreeMap::from([(name.clone(), (url, access_token))]));
                "refreshed".into()
            }
            Err(e) => {
                eprintln!("MCP OAuth: 거절 보고 처리 실패: {}", e.message);
                continue;
            }
        };
        eprintln!("MCP 인증 거절 보고: agent={} — {name}: {what}", r.agent_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_mcp::LocalMcp;
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    /// 토큰 엔드포인트만 있는 가짜 인가 서버 — 늘 `NEW` 를 준다. 요청 수를 센다.
    fn token_server() -> (u16, Arc<AtomicUsize>) {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let h = Arc::clone(&hits);
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; len];
                let _ = r.read_exact(&mut body);
                h.fetch_add(1, Ordering::SeqCst);
                let out = r#"{"access_token":"NEW","expires_in":3600}"#;
                let _ = write!(
                    s,
                    "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            }
        });
        (port, hits)
    }

    fn put(p: &std::path::Path, v: &Value) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v.to_string()).unwrap();
    }
    fn read(p: &std::path::Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }
    fn wait(what: &str, ok: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    const URL: &str = "https://mcp.example.com/mcp";

    /// 정의·토큰·러너 설정이 있는 뿌리. `client` 는 토큰을 받은 클라이언트.
    fn root(tag: &str, port: u16, client: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-mcpreject-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        put(
            &d.join("operator/mcp-servers.json"),
            &json!({ "s": { "type": "http", "url": URL, "oauth": { "clientId": "c1" } } }),
        );
        put(
            &d.join("operator/secrets/mcp-oauth.json"),
            &json!({ "s": { "url": URL, "clientId": client, "resource": URL, "status": "ok",
                "tokenEndpoint": format!("http://127.0.0.1:{port}/token"),
                "accessToken": "OLD", "refreshToken": "R1", "updatedAt": 1000 } }),
        );
        put(
            &d.join("operator/mcp/a1.json"),
            &json!({ "mcpServers": { "s": { "type": "http", "url": URL,
                "headers": { "Authorization": "Bearer OLD" } } } }),
        );
        d
    }
    fn report(at: f64) -> McpRejected {
        McpRejected {
            agent_id: "a1".into(),
            servers: vec!["nope".into(), "s".into()],
            turn_started_at_ms: at,
        }
    }

    /// 첫 거절은 새 토큰을 받아 러너 설정에 넣고, 그 토큰도 거절되면 앱이 읽는 상태가 `rejected` 가 된다.
    #[test]
    fn rejection_refreshes_once_then_shows_as_rejected() {
        let (port, hits) = token_server();
        let d = root("flow", port, "c1");
        let mcp = LocalMcp::new(d.to_str().unwrap(), None);
        let hook = on_rejected(mcp.oauth(), d.join("operator/mcp"));
        let state = || mcp.list().unwrap()["servers"][0]["auth"]["state"].clone();
        assert_eq!(state(), "ok");
        hook(report(2000.0));
        let conf = d.join("operator/mcp/a1.json");
        wait("새 토큰이 러너 설정에 들어간다", || {
            read(&conf)["mcpServers"]["s"]["headers"]["Authorization"] == "Bearer NEW"
        });
        assert_eq!(state(), "ok");
        // 옛 토큰으로 돌던 턴의 늦은 보고는 새 토큰의 거절이 아니다.
        hook(report(2000.0));
        let at = read(&d.join("operator/secrets/mcp-oauth.json"))["s"]["updatedAt"]
            .as_f64()
            .unwrap();
        hook(report(at + 1.0));
        wait("화면 상태가 rejected 가 된다", || {
            state() == "rejected"
        });
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 정의의 클라이언트를 갈아탄 뒤 옛 클라이언트의 토큰은 거절 보고로도, 1분 주기로도 돌리지 않는다.
    #[test]
    fn token_of_a_replaced_client_is_not_refreshed() {
        let (port, hits) = token_server();
        let d = root("client", port, "old-client");
        let oauth = LocalMcp::new(d.to_str().unwrap(), None).oauth();
        assert_eq!(
            oauth.report_rejected("s", 2000.0, "a1").unwrap(),
            RejectOutcome::Ignored("client_changed")
        );
        let store = d.join("operator/secrets/mcp-oauth.json");
        let mut v = read(&store);
        v["s"]["expiresAt"] = json!(1);
        put(&store, &v);
        assert!(oauth.refresh_due().unwrap().is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
