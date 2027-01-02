use super::*;
use serde_json::json;

fn table() -> Map<String, Value> {
    let v = json!({
        "harkroom": {"type": "stdio", "command": "/op", "args": ["mcp-bridge"]},
        "avcs": {"type": "stdio", "command": "avcs", "args": ["mcp"]},
        "web": {"type": "http", "url": "https://x"},
        "pkg": {"command": "npx", "args": ["-y", "@a/b"], "env": {"K": "v"}},
        "near": {"command": "node", "args": ["./server.js"]},
        "here": {"command": "serve", "args": ["--root=."]},
        "inside": {"command": "/w/hk-away/bin/run"},
        "by-env": {"command": "python3", "env": {"PYTHONPATH": "/usr/lib:/w/hk-away/lib"}},
    });
    v.as_object().unwrap().clone()
}

#[test]
fn untouched_when_not_needed() {
    let mut t = table();
    apply(&mut t);
    assert_eq!(t, table());
    let p = Path::new("/none/mcp.json");
    assert!(left_out(p).is_empty());
    assert_eq!(config_file(Path::new("/none"), p).unwrap(), p);
}

// 경로가 유닉스 꼴이다(이 기능은 리눅스에서만 켜진다).
#[cfg(unix)]
#[test]
fn local_servers_are_wrapped_or_left_out() {
    crate::box_git::install("/op".into());
    let op = crate::box_git::operator_path().unwrap();
    note_folder(Path::new("/w/hk-away"));
    note_folder(Path::new("/"));
    FORCED.set(true);
    let d = std::env::temp_dir().join(format!("hk-away-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let src = d.join("mcp.json");
    std::fs::write(&src, json!({"mcpServers": table()}).to_string()).unwrap();

    assert_eq!(left_out(&src), ["near", "here", "inside", "by-env"]);
    let out = crate::provider_lane::read_json(&config_file(&d, &src).unwrap()).unwrap();
    let s = out["mcpServers"].as_object().unwrap();
    assert_eq!(s.len(), 4);
    for same in ["harkroom", "web"] {
        assert_eq!(s[same], table()[same]);
    }
    assert_eq!(s["pkg"]["command"], op.to_str().unwrap());
    assert_eq!(s["pkg"]["args"], json!([SUBCOMMAND, "npx", "-y", "@a/b"]));
    assert_eq!(s["pkg"]["env"], json!({"K": "v"}));
    // 모든 하네스가 읽는 자리도 같다. codex 의 avcs 는 프리셋 대신 여기서 온다.
    assert_eq!(&crate::turn_files::read_mcp_servers(&src).unwrap(), s);
    assert!(!crate::turn_files::codex_preset_avcs(&src));
    let extra = crate::turn_files::read_extra_mcp_servers(&src).unwrap();
    let names: Vec<&str> = extra.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["avcs", "web", "pkg"]);
    FORCED.set(false);
    let _ = std::fs::remove_dir_all(&d);
}
