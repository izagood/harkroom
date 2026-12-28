//! 박동의 MCP 칸(`status.mcp`) — 옛 Node 오퍼레이터(P3 에서 지움) `heartbeat.ts::collectMcpStatus` 이식.
//!
//! 이름은 **부르는 쪽이 고른다**: 이 커뮤니티가 이 오퍼레이터에 배정한 에이전트가 켠 이름뿐이다(서버가 보낸 이름이라 새는
//! 것이 없다). 이 머신의 다른 정의를 덧붙이지 않는다. 싣는 것은 정의 유무·출처·transport·인증 상태 낱말·시각·지문뿐이다 —
//! URL·헤더·env·명령·토큰·Client ID 원문·오류 글은 싣지 않는다.
use crate::local_mcp::LocalMcp;
use crate::mcp_config::read_json_if_exists;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// 서버·화면이 받는 줄 수의 상한(shared `MAX_STATUS_MCP`).
pub const MAX_STATUS_MCP: usize = 64;

/// Client ID 지문 — 데스크톱 `mcpRemote.ts::clientIdFingerprint` 와 **같은 식**이다. 서버 주소를 섞어, 서버가 다르면 값이 갈린다.
pub fn client_id_fingerprint(base_url: &str, client_id: &str) -> String {
    let text = format!("harkroom-mcp-client:{base_url}\n{client_id}");
    let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    digest.as_ref()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `names` 의 상태. 이름이 없거나 오퍼레이터 표를 못 읽으면 `None`(칸을 뺀다 = 「모른다」).
/// claude 설정만 못 읽었으면 오퍼레이터 표에 있는 이름만 싣는다 — 나머지를 「없다」고 단정하지 않는다.
pub fn collect(names: &BTreeSet<String>, base_url: &str, mcp: &LocalMcp) -> Option<Vec<Value>> {
    if names.is_empty() {
        return None;
    }
    let operator = match read_json_if_exists(mcp.registry_path()).ok()? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let (claude, claude_read) = match mcp.claude_config_path().map(read_json_if_exists) {
        Some(Ok(Some(mut v))) => match v.get_mut("mcpServers").map(Value::take) {
            Some(Value::Object(m)) => (m, true),
            _ => (Map::new(), true),
        },
        Some(Err(_)) => (Map::new(), false),
        Some(Ok(None)) | None => (Map::new(), true),
    };
    let oauth = mcp.oauth();
    let mut out = Vec::new();
    for name in names.iter().take(MAX_STATUS_MCP) {
        let found = [("operator", &operator), ("claude", &claude)]
            .into_iter()
            .find_map(|(source, t)| Some((source, t.get(name)?.as_object()?)));
        let Some((source, def)) = found else {
            if claude_read {
                out.push(json!({ "name": name, "defined": false }));
            }
            continue;
        };
        let mut e = json!({ "name": name, "defined": true, "source": source });
        let Some(url) = def.get("url").and_then(Value::as_str) else {
            e["transport"] = json!("stdio");
            out.push(e);
            continue;
        };
        let sse = def.get("type").and_then(Value::as_str) == Some("sse");
        e["transport"] = json!(if sse { "sse" } else { "http" });
        let oauth_def = def.get("oauth").filter(|o| !o.is_null());
        e["oauth"] = json!(oauth_def.is_some());
        let client = oauth_def
            .and_then(|o| o.get("clientId"))
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty());
        if let Some(c) = client {
            e["clientIdFp"] = json!(client_id_fingerprint(base_url, c));
        }
        // 상태 낱말과 시각만 옮긴다 — `reason`(오류 글)·`agentId` 는 싣지 않는다.
        let st = oauth
            .status(name, url, client)
            .unwrap_or_else(|_| json!({ "state": "error" }));
        e["auth"] = st["state"].clone();
        if matches!(st["state"].as_str(), Some("ok" | "rejected"))
            && let Some(at) = st["at"].as_f64().filter(|a| *a > 0.0)
        {
            e["authAt"] = json!(crate::local_merge::iso_from_ms(at as u64));
        }
        out.push(e);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    const CLIENT: &str = "1111111111.2222222222";
    const BASE: &str = "https://work.example.com";

    fn root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-mcpstatus-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("operator/secrets")).unwrap();
        d
    }
    fn put(p: &Path, v: &Value) {
        fs::write(p, v.to_string()).unwrap();
    }
    fn names(xs: &[&str]) -> BTreeSet<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }
    fn local(d: &Path) -> LocalMcp {
        LocalMcp::new(d.to_str().unwrap(), Some(d.join("claude.json")))
    }

    #[test]
    fn carries_state_words_only_and_no_values() {
        let d = root("words");
        put(
            &d.join("operator/mcp-servers.json"),
            &json!({
                "remote": { "type": "http", "url": "https://mcp.example.com/mcp",
                    "headers": { "Authorization": "Bearer SECRET-HEADER" },
                    "oauth": { "clientId": CLIENT, "callbackPort": 3118 } },
                "gone": { "type": "http", "url": "https://gone.example.com/mcp", "oauth": {} },
                "local": { "command": "tool-mcp", "args": ["--x"], "env": { "API_KEY": "SECRET-ENV" } },
                "other": { "command": "not-enabled" },
            }),
        );
        put(
            &d.join("claude.json"),
            &json!({ "mcpServers": {
                "ctx": { "type": "sse", "url": "https://ctx.example.com/sse" },
                "remote": { "type": "http", "url": "https://shadowed.example.com" },
            } }),
        );
        put(
            &d.join("operator/secrets/mcp-oauth.json"),
            &json!({
                "remote": { "url": "https://mcp.example.com/mcp", "clientId": CLIENT, "status": "ok",
                    "accessToken": "SECRET-ACCESS", "refreshToken": "SECRET-REFRESH", "updatedAt": 1_700_000_000_123u64 },
                "gone": { "url": "https://gone.example.com/mcp", "clientId": "c", "status": "rejected",
                    "accessToken": "SECRET-OLD", "updatedAt": 1u64, "rejectedAt": 951_782_400_000u64, "rejectedBy": "agent-9" },
            }),
        );
        let out = collect(
            &names(&["remote", "local", "ctx", "jira", "gone"]),
            BASE,
            &local(&d),
        )
        .unwrap();
        assert_eq!(
            Value::Array(out.clone()),
            json!([
                { "name": "ctx", "defined": true, "source": "claude", "transport": "sse", "oauth": false, "auth": "none" },
                { "name": "gone", "defined": true, "source": "operator", "transport": "http", "oauth": true,
                    "auth": "rejected", "authAt": "2000-02-29T00:00:00.000Z" },
                { "name": "jira", "defined": false },
                { "name": "local", "defined": true, "source": "operator", "transport": "stdio" },
                { "name": "remote", "defined": true, "source": "operator", "transport": "http", "oauth": true,
                    "clientIdFp": client_id_fingerprint(BASE, CLIENT), "auth": "ok", "authAt": "2023-11-14T22:13:20.123Z" },
            ])
        );
        let text = Value::Array(out).to_string();
        for leak in [
            "SECRET",
            "example.com",
            CLIENT,
            "tool-mcp",
            "API_KEY",
            "agent-9",
            "other",
        ] {
            assert!(!text.contains(leak), "{leak}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unreadable_definitions_are_unknown_not_missing() {
        let d = root("broken");
        let on = names(&["remote", "ctx"]);
        // 아무 파일도 없으면 정의가 없는 것이다.
        assert_eq!(collect(&on, BASE, &local(&d)).unwrap().len(), 2);
        assert_eq!(collect(&names(&[]), BASE, &local(&d)), None);
        // claude 설정이 깨졌다 — 오퍼레이터 표에 있는 이름만 싣는다.
        put(
            &d.join("operator/mcp-servers.json"),
            &json!({ "remote": { "command": "x" } }),
        );
        fs::write(d.join("claude.json"), "{\"mcpServers\":{\"ctx\":").unwrap();
        let out = collect(&on, BASE, &local(&d)).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["name"], "remote");
        // 오퍼레이터 표가 깨졌다 — 칸을 뺀다.
        fs::write(d.join("operator/mcp-servers.json"), "{").unwrap();
        assert_eq!(collect(&on, BASE, &local(&d)), None);
        let _ = fs::remove_dir_all(&d);
    }

    /// 데스크톱(WebCrypto)과 같은 식인지 고정한다 — 값은 `sha256sum` 으로 따로 쟀다.
    #[test]
    fn fingerprint_matches_the_desktop_formula() {
        let fp = client_id_fingerprint(BASE, CLIENT);
        assert_eq!(fp, "6a277e99f7b16ce7");
        assert_ne!(
            fp,
            client_id_fingerprint("https://home.example.com", CLIENT)
        );
    }
}
