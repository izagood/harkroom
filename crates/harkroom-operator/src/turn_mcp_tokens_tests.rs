use super::*;
use std::sync::Arc;

const TOKEN: &str = "server-token-value-cccccccccccc";
const OLD: &str = "old-device-token-value";

struct World {
    dir: PathBuf,
    root: SecretsRoot,
    t: TurnMcpTokens,
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn world(tag: &str) -> World {
    let d = std::env::temp_dir().join(format!("hk-turn-mcp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("mcp")).unwrap();
    let dir = std::fs::canonicalize(&d).unwrap();
    std::fs::write(
        dir.join("mcp/a1.json"),
        json!({"mcpServers": {
            "harkroom": {"command": "x"},
            "slack": {"type": "http", "url": "https://d.example/mcp", "headers": {"Authorization": format!("Bearer {OLD}")}},
        }})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("mcp-servers.json"),
        json!({"slack": {"type": "http", "url": "https://d.example/mcp"}}).to_string(),
    )
    .unwrap();
    let t = TurnMcpTokens::new(
        Arc::new(ServerManaged::load(managed_path(&dir))),
        Box::new(|_| BTreeSet::from(["slack".to_string(), "other".to_string()])),
        Arc::new(McpOAuth::new(dir.join("oauth.json"))),
        dir.join("mcp-servers.json"),
        None,
        dir.join("mcp"),
    );
    World {
        root: SecretsRoot {
            root: dir.join("turn-secrets"),
        },
        dir,
        t,
    }
}

fn lease() -> TurnLease {
    TurnLease {
        lease_id: "L-1".into(),
        token: "lease-token".into(),
        agent_id: "a1".into(),
    }
}

fn ask(
    w: &World,
    from: RunnerLinkKind,
    server: &str,
    lease_of: &dyn Fn(&str) -> Option<TurnLease>,
    post: Post<'_>,
) -> (u16, Value) {
    let req = RunnerLinkRequest::HttpForward {
        id: "h".into(),
        method: "POST".into(),
        path: TURN_MCP_PATH.into(),
        body: Some(json!({"cause": "m1"}).to_string()),
        body_base64: None,
        content_type: None,
    };
    match w
        .t
        .maybe_handle("a1", &req, from, server, lease_of, Some(&w.root), post)
    {
        Some(RunnerLinkResponse::HttpResponse { status, body, .. }) => {
            assert!(!body.contains(TOKEN), "답에는 값이 없다");
            (status, serde_json::from_str(&body).unwrap())
        }
        _ => panic!("답이 없다"),
    }
}

fn token_body(url: &str) -> String {
    json!({"loginId": "l1", "tokenNo": 7, "url": url, "token": TOKEN, "expiresAt": "x"}).to_string()
}

const SRV: &str = "https://h.example";
const RELAY: RunnerLinkKind = RunnerLinkKind::Relay;

fn shared(w: &World) -> String {
    std::fs::read_to_string(w.dir.join("mcp/a1.json")).unwrap()
}

/// 받은 토큰은 임대 폴더의 0600 파일로만 나가고, 공용 설정에서는 그 도구와 옛 기기 토큰이 빠진다. 임대가 끝나면 지워진다.
#[test]
fn token_goes_to_the_lease_dir_and_the_shared_config_loses_the_tool() {
    let w = world("ok");
    let seen = Mutex::new(Vec::new());
    let (s, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &|p, b| {
        lock(&seen).push((p.to_string(), b));
        Ok((200, token_body("https://s.example/mcp")))
    });
    assert_eq!(s, 200);
    assert_eq!(v["drop"], json!(["slack"]));
    assert_eq!(v["tools"]["slack"]["url"], "https://s.example/mcp");
    let path = PathBuf::from(v["tools"]["slack"]["path"].as_str().unwrap());
    assert!(path.starts_with(w.root.root.join("L-1")));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TOKEN);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let text = shared(&w);
    assert!(!text.contains(OLD) && !text.contains(TOKEN) && !text.contains("slack"));
    assert!(text.contains("harkroom"));
    // 켠 이름 가운데 서버가 맡을 수 있는 것만 묻는다.
    let seen = lock(&seen);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, TOKENS_PATH);
    let b: Value = serde_json::from_str(&seen[0].1).unwrap();
    assert_eq!(
        b,
        json!({"leaseId": "L-1", "token": "lease-token", "name": "slack"})
    );
    // 계정을 바꿔 다시 시도해도 같은 자리에 다시 쓴다.
    let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &|_, _| {
        Ok((200, token_body("https://s.example/mcp")))
    });
    assert!(v["tools"]["slack"].is_object());
    w.root.drop_lease("L-1");
    assert!(!path.exists());
}

/// 서버가 맡았는데 못 주면 뺀다. 한 번 맡은 것은 서버에 못 닿아도, 다시 띄운 뒤에도 기기 로그인으로 넘어가지 않는다.
#[test]
fn refused_or_unreachable_never_falls_back_to_the_device_login() {
    let w = world("refused");
    let refuse = |code: &'static str, status: u16| {
        move |_: &str, _: String| Ok((status, json!({"error": {"code": code}}).to_string()))
    };
    // 길이 살아 있다는 거절은 그 턴에서만 뺀다. 맡았는지는 모르므로 설정은 그대로다.
    let post = refuse("lease_invalid", 403);
    let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &post);
    assert_eq!(v, json!({"tools": {}, "drop": ["slack"]}));
    assert!(shared(&w).contains(OLD));
    let (_, v) = ask(
        &w,
        RELAY,
        SRV,
        &|_| Some(lease()),
        &refuse("login_required", 403),
    );
    assert_eq!(v, json!({"tools": {}, "drop": ["slack"]}));
    assert!(!shared(&w).contains(OLD));
    let down = |_: &str, _: String| Err("down".to_string());
    let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &down);
    assert_eq!(v["drop"], json!(["slack"]));
    let (_, v) = ask(&w, RELAY, SRV, &|_| None, &|_, _| {
        panic!("임대 없이 묻지 않는다")
    });
    assert_eq!(v["drop"], json!(["slack"]));
    let again = ServerManaged::load(managed_path(&w.dir));
    assert!(again.has("a1", "slack") && !again.has("a2", "slack"));
    assert_eq!(
        device_names(&again, "a1", &["slack".into(), "other".into()]),
        ["other"]
    );
}

/// 기기의 정의로 돌아가는 것은 `not_server_login` 코드일 때뿐이다. 코드 없는 404(스위치 끔·옛 서버)는 맡은 적 없는 도구를 그대로
/// 두고, 맡았던 도구는 계속 뺀다.
#[test]
fn not_server_login_keeps_or_restores_the_device_definition() {
    let w = world("device");
    let gone = |_: &str, _: String| Ok((404, "{}".to_string()));
    let no = |_: &str, _: String| {
        Ok((
            404,
            json!({"error": {"code": "not_server_login"}}).to_string(),
        ))
    };
    let before = shared(&w);
    for post in [&gone as Post<'_>, &no] {
        let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), post);
        assert_eq!(v, json!({"tools": {}, "drop": []}));
        assert_eq!(shared(&w), before);
    }
    ask(&w, RELAY, SRV, &|_| Some(lease()), &|_, _| {
        Ok((200, token_body("https://s.example/mcp")))
    });
    let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &gone);
    assert_eq!(v["drop"], json!(["slack"]));
    assert!(!shared(&w).contains("slack"));
    let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &no);
    assert_eq!(v["drop"], json!([]));
    assert!(shared(&w).contains("https://d.example/mcp"));
}

/// https 가 아닌 주소(서버·도구)와 헤더를 깨는 값은 받지 않는다. 다른 링크에서는 답하지 않는다.
#[test]
fn plain_http_bad_values_and_other_links_get_nothing() {
    let w = world("bad");
    let (_, v) = ask(
        &w,
        RELAY,
        "http://h.example",
        &|_| Some(lease()),
        &|_, _| panic!("평문 서버에 묻지 않는다"),
    );
    assert_eq!(v["tools"], json!({}));
    for body in [
        token_body("http://s.example/mcp"),
        token_body("https://s.example/mcp").replace(TOKEN, "a\\r\\nX: 1"),
        "not json".into(),
    ] {
        let (_, v) = ask(&w, RELAY, SRV, &|_| Some(lease()), &|_, _| {
            Ok((200, body.clone()))
        });
        assert_eq!(v, json!({"tools": {}, "drop": ["slack"]}));
    }
    assert!(!w.root.root.join("L-1").exists());
    let (s, _) = ask(
        &w,
        RunnerLinkKind::Bridge,
        SRV,
        &|_| Some(lease()),
        &|_, _| panic!("다리에서는 묻지 않는다"),
    );
    assert_eq!(s, 403);
}

/// 토큰을 쓰는 사이 턴이 끝났으면 방금 쓴 것도 지우고 주지 않는다.
#[test]
fn lease_that_ended_meanwhile_leaves_nothing_behind() {
    let w = world("ended");
    let asked = Mutex::new(0);
    let lease_of = |_: &str| {
        *lock(&asked) += 1;
        (*lock(&asked) == 1).then(lease)
    };
    let (_, v) = ask(&w, RELAY, SRV, &lease_of, &|_, _| {
        Ok((200, token_body("https://s.example/mcp")))
    });
    assert_eq!(v, json!({"tools": {}, "drop": ["slack"]}));
    assert!(!w.root.root.join("L-1").exists());
}

/// 거절 보고: 서버가 맡은 이름은 준 번호로 서버에 가고 기기 쪽 목록에서 빠진다. 턴이 시작한 뒤에 준 번호는 쓰지 않는다.
#[test]
fn rejection_of_a_server_token_is_reported_by_number() {
    let w = world("reject");
    ask(&w, RELAY, SRV, &|_| Some(lease()), &|_, _| {
        Ok((200, token_body("https://s.example/mcp")))
    });
    let later = crate::runners::now_ms() as f64 + 1000.0;
    let mut names = vec!["slack".to_string(), "other".to_string()];
    let out = w.t.split_rejected("a1", &mut names, later);
    assert_eq!(names, ["other"]);
    assert_eq!(out.len(), 1);
    let b: Value = serde_json::from_str(&out[0]).unwrap();
    assert_eq!(b, json!({"loginId": "l1", "tokenNo": 7}));
    let mut names = vec!["slack".to_string()];
    assert!(w.t.split_rejected("a1", &mut names, 1.0).is_empty());
    assert!(names.is_empty(), "기기 로그인의 거절로 넘기지 않는다");
    let mut names = vec!["slack".to_string()];
    assert!(w.t.split_rejected("a2", &mut names, later).is_empty());
    assert_eq!(names, ["slack"]);
}
