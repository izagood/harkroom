//! 옛 로그인 치우기를 임시 폴더와 가짜 서버로 본다.
use super::*;
use crate::turn_mcp_tokens::{ServerManaged, managed_path};
use std::path::PathBuf;

const LATER: Asked = Asked::Later { partly: false };

type Calls = Arc<Mutex<Vec<(String, Option<String>)>>>;

struct World {
    dir: PathBuf,
    gate: Arc<Gate>,
    m: Mover,
    calls: Calls,
    answer: Arc<Mutex<Result<(u16, String), String>>>,
}

fn world(tag: &str, revoked: Asked) -> World {
    let dir = std::env::temp_dir().join(format!("hk-mcp-move-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("mcp")).unwrap();
    let def = json!({"type": "http", "url": "https://mcp.slack.com/mcp"});
    std::fs::write(
        dir.join("mcp/a1.json"),
        json!({"mcpServers": {"slack": def, "wiki": def}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("mcp-oauth.json"),
        json!({"slack": {"url": "https://mcp.slack.com/mcp", "accessToken": "OLD", "status": "ok"},
               "wiki": {"accessToken": "W", "status": "ok"}})
        .to_string(),
    )
    .unwrap();
    let gate = Arc::new(Gate::default());
    let oauth = Arc::new(McpOAuth::new(dir.join("mcp-oauth.json")));
    let turn = Arc::new(TurnMcpTokens::new(
        Arc::new(ServerManaged::load(managed_path(&dir))),
        Box::new(|_| BTreeSet::new()),
        Arc::clone(&oauth),
        dir.join("mcp-servers.json"),
        None,
        dir.join("mcp"),
    ));
    let calls = Calls::default();
    let answer = Arc::new(Mutex::new(Err("down".to_string())));
    let (c, a) = (Arc::clone(&calls), Arc::clone(&answer));
    let http: Http = Box::new(move |m, path, body| {
        c.lock().unwrap().push((format!("{m} {path}"), body));
        if m == "POST" {
            return Ok((204, String::new()));
        }
        a.lock().unwrap().clone()
    });
    let m = Mover::new(
        Arc::clone(&gate),
        oauth,
        turn,
        http,
        Box::new(move |_, _| revoked),
    );
    World {
        dir,
        gate,
        m,
        calls,
        answer,
    }
}

impl World {
    fn say(&self, status: u16, moved: &[&str], ask: &[&str]) {
        *self.answer.lock().unwrap() =
            Ok((status, json!({"moved": moved, "ask": ask}).to_string()));
    }
    fn text(&self, f: &str) -> String {
        std::fs::read_to_string(self.dir.join(f)).unwrap()
    }
    fn posts(&self) -> Vec<String> {
        let c = self.calls.lock().unwrap();
        c.iter().filter_map(|(_, b)| b.clone()).collect()
    }
}

/// 답을 듣기 전과 옮긴 뒤에는 갱신을 멈추고, 이 길이 없는 서버에서는 지금처럼 갱신한다.
#[test]
fn refresh_waits_for_the_servers_word() {
    let mut w = world("gate", Asked::Done(true));
    assert!(w.gate.holds("slack") && w.gate.holds("jira") && !w.gate.holds("wiki"));
    assert_eq!(w.m.tick(), EVERY);
    assert!(w.gate.holds("slack"));
    w.say(404, &[], &[]);
    assert_eq!(w.m.tick(), EVERY_ABSENT);
    assert!(!w.gate.holds("slack"));
    w.say(200, &["slack"], &["slack"]);
    w.m.tick();
    assert!(w.gate.holds("slack") && !w.gate.holds("jira"));
    // 장애와 알 수 없는 답은 앞의 판단을 바꾸지 않는다.
    w.say(503, &[], &[]);
    w.m.tick();
    assert!(w.gate.holds("slack"));
}

#[test]
fn the_old_login_and_the_address_go_and_the_server_is_told_once() {
    let mut w = world("clear", Asked::Done(true));
    w.say(200, &["slack"], &["slack"]);
    w.m.tick();
    assert!(!w.text("mcp-oauth.json").contains("OLD"));
    assert!(w.text("mcp-oauth.json").contains("wiki"));
    assert!(!w.text("mcp/a1.json").contains("slack\""));
    assert!(w.text("mcp/a1.json").contains("wiki"));
    let want = json!({"provider": "slack", "accepted": true}).to_string();
    assert_eq!(w.posts(), [want]);
    w.say(200, &["slack"], &[]);
    w.m.tick();
    assert_eq!(w.posts().len(), 1);
    // 서버가 아직 모르면 지울 것이 없어도 다시 알린다.
    w.say(200, &["slack"], &["slack"]);
    w.m.tick();
    assert_eq!(
        w.posts()[1],
        json!({"provider": "slack", "accepted": null}).to_string()
    );
}

/// 공급자에 닿지 못하면 몇 번 더 해 본 뒤 지우고, 취소를 받았다고 하지 않는다.
#[test]
fn an_unreachable_provider_delays_but_does_not_keep_the_login() {
    let mut w = world("late", LATER);
    w.say(200, &["slack"], &["slack"]);
    for _ in 1..REVOKE_TRIES {
        w.m.tick();
        assert!(w.text("mcp-oauth.json").contains("OLD"));
        assert!(w.posts().is_empty());
    }
    w.m.tick();
    assert!(!w.text("mcp-oauth.json").contains("OLD"));
    assert_eq!(
        w.posts(),
        [json!({"provider": "slack", "accepted": false}).to_string()]
    );
}

/// 목록 파일이 없는 것과 못 읽는 것은 다르다 — 못 읽으면 서버가 아니라고 할 때까지 맡은 것으로 본다.
#[test]
fn an_unreadable_list_counts_as_managed() {
    let w = world("unread", LATER);
    let p = managed_path(&w.dir);
    assert!(!ServerManaged::load(p.clone()).has("a1", "slack"));
    std::fs::write(&p, "{broken").unwrap();
    let m = ServerManaged::load(p);
    assert!(m.has("a1", "slack") && m.has("a1", "jira") && !m.has("a1", "wiki"));
}

/// 멈춘 이름은 만료가 가까워도 공급자에 갱신을 보내지 않는다.
#[test]
fn a_held_name_is_not_refreshed() {
    let w = world("held", LATER);
    let p = w.dir.join("held.json");
    let soon = crate::runners::now_ms() as f64 + 60_000.0;
    std::fs::write(
        &p,
        json!({"slack": {"url": "u", "accessToken": "OLD", "refreshToken": "R", "status": "ok",
                         "tokenEndpoint": "http://127.0.0.1:1/t", "expiresAt": soon}})
        .to_string(),
    )
    .unwrap();
    let before = std::fs::read_to_string(&p).unwrap();
    let o = McpOAuth::new(p.clone());
    o.set_held(Box::new(|_| true));
    assert!(o.refresh_due().unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
}

/// 인가 서버 정보를 주는 가짜 공급자. `on_ask` 는 답하기 전에 부른다.
fn provider(on_ask: impl Fn() + Send + 'static) -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let b = base.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            on_ask();
            let (status, body) = if req.contains(" /.well-known/oauth-authorization-server") {
                let meta = json!({"authorization_endpoint": format!("{b}/authorize"),
                                  "token_endpoint": format!("{b}/token")});
                (200, meta.to_string())
            } else {
                (404, "{}".to_string())
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("{base}/mcp")
}

/// 옮긴 것을 아는 도구만 기기 로그인을 거절한다. 모르는 동안·옮기지 않은 도구·이 길이 없는 서버에서는 전처럼 시작한다.
#[test]
fn a_moved_tool_does_not_start_a_device_login() {
    let mut w = world("start", Asked::Done(true));
    w.gate.attach(&w.m.oauth);
    let url = provider(|| {});
    let oauth = Arc::clone(&w.m.oauth);
    let start = |name: &str| oauth.start(name, &url, Some("c"), None);
    let pending = |name: &str| oauth.status(name, &url, None).unwrap()["state"] == "pending";

    // 아직 답을 못 들었다.
    w.m.tick();
    start("slack").unwrap();
    assert!(pending("slack"));

    // 옮긴 것을 알게 되면 도는 흐름을 닫고 새로 시작하지 않는다.
    w.say(200, &["slack"], &[]);
    w.m.tick();
    assert!(!pending("slack"));
    let e = start("slack").unwrap_err();
    assert!(e.message.starts_with("server_login: "), "{}", e.message);
    assert!(!pending("slack"));
    for name in ["jira", "wiki"] {
        start(name).unwrap();
        assert!(pending(name));
    }

    // 서버에 닿지 못해도 아는 것은 남는다.
    w.say(503, &[], &[]);
    w.m.tick();
    assert!(start("slack").is_err());

    // 그만 쓰면 다시 된다.
    w.say(200, &[], &[]);
    w.m.tick();
    start("slack").unwrap();
    w.say(200, &["slack"], &[]);
    w.m.tick();
    w.say(404, &[], &[]);
    w.m.tick();
    start("slack").unwrap();
}

/// 공급자에 묻는 사이 옮겨도 흐름이 남지 않는다.
#[test]
fn a_tool_moved_while_starting_is_refused() {
    let w = world("race", Asked::Done(true));
    w.gate.attach(&w.m.oauth);
    let gate = Arc::clone(&w.gate);
    let url = provider(move || gate.set(BTreeSet::from(["slack".to_string()])));
    let e = w.m.oauth.start("slack", &url, Some("c"), None).unwrap_err();
    assert!(e.message.starts_with("server_login: "), "{}", e.message);
    assert_ne!(
        w.m.oauth.status("slack", &url, None).unwrap()["state"],
        "pending"
    );
}

/// 반만 취소된 채 끄면 마저 지우고 알린다. 아무것도 취소되지 않았으면 그대로 두어 계속 쓰게 한다.
#[test]
fn turning_it_off_finishes_a_half_done_revoke_only() {
    for (tag, partly) in [("half", true), ("whole", false)] {
        for off in [200, 404] {
            let mut w = world(&format!("{tag}{off}"), Asked::Later { partly });
            w.say(200, &["slack"], &["slack"]);
            w.m.tick();
            assert!(w.text("mcp-oauth.json").contains("OLD"));
            w.say(off, &[], &[]);
            w.m.tick();
            assert_eq!(w.text("mcp-oauth.json").contains("OLD"), !partly, "{off}");
            assert!(w.text("mcp-oauth.json").contains("wiki"));
            let told = json!({"provider": "slack", "accepted": false}).to_string();
            let want = if partly { vec![told] } else { vec![] };
            assert_eq!(w.posts(), want);
            // 그 뒤에 새로 한 로그인은 건드리지 않는다.
            let fresh = json!({"slack": {"url": "u", "accessToken": "NEW", "status": "ok"}});
            std::fs::write(w.dir.join("mcp-oauth.json"), fresh.to_string()).unwrap();
            w.m.tick();
            assert!(w.text("mcp-oauth.json").contains("NEW"));
        }
    }
}

/// 기록을 지우지 못하면 지울 때까지 다시 하고, 그동안은 막아 둔다 — 새로 한 로그인을 지우지 않게.
#[test]
fn a_half_done_revoke_is_retried_until_the_record_is_gone() {
    for (tag, answer) in [
        ("partly", Asked::Later { partly: true }),
        ("done", Asked::Done(true)),
    ] {
        for off in [200, 404] {
            let mut w = world(&format!("retry-{tag}{off}"), answer);
            let store = w.dir.join("mcp-oauth.json");
            let old = w.text("mcp-oauth.json");
            // 공급자에 묻는 사이 파일이 못 읽게 된다.
            let broken = store.clone();
            w.m.revoke = Box::new(move |_, _| {
                std::fs::write(&broken, "{broken").unwrap();
                answer
            });
            w.say(200, &["slack"], &["slack"]);
            w.m.tick();
            w.say(off, &[], &[]);
            for _ in 0..2 {
                // 지우기만 실패할 때와 읽기부터 실패할 때.
                assert_eq!(w.m.tick(), EVERY);
                assert!(w.gate.holds("slack") && !w.gate.holds("jira"));
                assert!(w.posts().is_empty());
            }
            std::fs::write(&store, &old).unwrap();
            w.m.revoke = Box::new(move |_, _| answer);
            w.m.tick();
            assert!(!w.text("mcp-oauth.json").contains("OLD"));
            assert_eq!(w.posts().len(), 1);
            assert!(!w.gate.holds("slack"));
            let fresh = json!({"slack": {"url": "u", "accessToken": "NEW", "status": "ok"}});
            std::fs::write(&store, fresh.to_string()).unwrap();
            w.m.tick();
            assert!(w.text("mcp-oauth.json").contains("NEW"));
        }
    }
}

/// 깨진 목록 뒤에 쓴 파일은 아는 것만 담겼다고 적는다 — 다시 띄워도 나머지를 「맡지 않음」으로 읽지 않는다.
#[test]
fn a_list_written_after_a_broken_one_is_still_partial_when_read_again() {
    let w = world("partial", LATER);
    let p = managed_path(&w.dir);
    std::fs::write(&p, "{broken").unwrap();
    let m = ServerManaged::load(p.clone());
    m.put("a1", "slack", true);
    m.put("a2", "slack", false);
    for m in [m, ServerManaged::load(p.clone())] {
        assert!(m.has("a1", "slack") && m.has("a1", "jira") && m.has("a3", "slack"));
        assert!(!m.has("a2", "slack") && !m.has("a1", "wiki"));
    }
    // 옛 판은 배열만 읽는다 — 이 파일을 못 읽은 것으로 본다.
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(serde_json::from_str::<BTreeSet<(String, String)>>(&text).is_err());
}
