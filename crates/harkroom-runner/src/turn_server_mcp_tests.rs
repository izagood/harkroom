use super::*;

const TOKEN: &str = "server-token-value-aaaaaaaaaaaa";

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmp(tag: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("hk-server-mcp-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}

fn reply(status: u16, body: Value) -> HttpReply {
    HttpReply {
        status,
        body: body.to_string(),
    }
}

/// 받은 도구는 서버의 주소·헤더로 통째로 바뀌고, 못 받은 도구는 빠진다. 기기의 정의는 섞이지 않는다.
#[test]
fn server_definition_replaces_and_missing_one_is_dropped() {
    let t = tmp("apply");
    let p = t.0.join("mcp-slack");
    fs::write(&p, TOKEN).unwrap();
    let got = read_reply(&reply(
        200,
        json!({"tools": {"slack": {"url": "https://s.example/mcp", "path": p}}, "drop": ["jira", "slack"]}),
    ));
    let mut servers = json!({
        "harkroom": {"command": "x"},
        "slack": {"type": "sse", "url": "https://device.example", "headers": {"Authorization": "Bearer old", "X-A": "1"}},
        "jira": {"type": "http", "url": "https://device.example/j"},
        "other": {"type": "http", "url": "https://o.example"},
    })
    .as_object()
    .unwrap()
    .clone();
    got.apply(&mut servers);
    assert_eq!(
        servers["slack"],
        json!({"type": "http", "url": "https://s.example/mcp", "headers": {"Authorization": format!("Bearer {TOKEN}")}})
    );
    assert!(!servers.contains_key("jira"));
    assert!(servers.contains_key("harkroom") && servers.contains_key("other"));
    assert!(!format!("{got:?}").contains(TOKEN));
}

/// https 가 아니거나 파일을 못 읽으면 뺀다. 늘 싣는 이름은 바꾸지 않는다. 옛 오퍼레이터의 답은 빈 것이다.
#[test]
fn bad_answers_drop_the_tool_and_never_touch_builtin_names() {
    let t = tmp("bad");
    let p = t.0.join("v");
    fs::write(&p, TOKEN).unwrap();
    let got = read_reply(&reply(
        200,
        json!({"tools": {
            "slack": {"url": "http://s.example/mcp", "path": p},
            "jira": {"url": "https://j.example/mcp", "path": t.0.join("none")},
            "harkroom": {"url": "https://x.example", "path": p},
        }, "drop": ["avcs"]}),
    ));
    assert!(got.tools.is_empty());
    let mut d = got.drop.clone();
    d.sort();
    assert_eq!(d, ["jira", "slack"]);
    for s in [0, 403, 404, 500] {
        assert_eq!(
            read_reply(&reply(s, json!({"drop": ["slack"]}))),
            ServerMcp::default()
        );
    }
}

/// 강제 종료 뒤 다시 뜬 러너: 앞서 남은 파일만 지우고 그 뒤에 쓴 것은 둔다.
#[test]
fn restart_sweeps_only_files_left_before() {
    let t = tmp("sweep");
    let dir = t.0.join(TURN_MCP_DIR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("old.json"), TOKEN).unwrap();
    assert_eq!(sweep_turn_files(&t.0, SystemTime::UNIX_EPOCH), 0);
    std::thread::sleep(Duration::from_millis(30));
    let start = SystemTime::now();
    std::thread::sleep(Duration::from_millis(30));
    fs::write(dir.join("new.json"), "x").unwrap();
    assert_eq!(sweep_turn_files(&t.0, start), 1);
    assert!(!dir.join("old.json").exists() && dir.join("new.json").exists());
    assert_eq!(sweep_turn_files(&t.0.join("none"), start), 0);
}
