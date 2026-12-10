use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmpdir() -> Tmp {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "hk-piprep-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("state")).unwrap();
    fs::create_dir_all(d.join("person/.pi/agent")).unwrap();
    Tmp(fs::canonicalize(&d).unwrap())
}

/// 사람 pi 루트의 파일 이름·내용·mtime 한 벌.
fn snapshot(d: &Path) -> Vec<(String, String, std::time::SystemTime)> {
    let mut v: Vec<_> = fs::read_dir(d)
        .unwrap()
        .flatten()
        .map(|e| {
            let m = fs::symlink_metadata(e.path()).unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read_to_string(e.path()).unwrap_or_default(),
                m.modified().unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

fn fixture(t: &Tmp, lane: bool) -> PiPrep {
    let person = t.0.join("person/.pi/agent");
    fs::write(person.join("auth.json"), r#"{"x":{"type":"api_key"}}"#).unwrap();
    fs::write(person.join("models.json"), r#"{"providers":{}}"#).unwrap();
    fs::write(
        person.join("settings.json"),
        r#"{"defaultProvider":"p","defaultModel":"m","packages":["evil"]}"#,
    )
    .unwrap();
    fs::write(
        person.join("mcp.json"),
        r#"{"mcpServers":{"mine":{"command":"/bin/x"}}}"#,
    )
    .unwrap();
    let mcp = t.0.join("state/mcp.json");
    fs::write(
        &mcp,
        r#"{"mcpServers":{"harkroom":{"command":"/bin/op","args":["mcp-bridge"]}}}"#,
    )
    .unwrap();
    let state = t.0.join("state");
    PiPrep {
        home: if lane {
            pi_lane_root(&state).unwrap()
        } else {
            pi_home_dir(&state)
        },
        lane,
        mcp_config_path: mcp,
        source_dir: person,
        login_dir: None,
    }
}

/// 보통 러너: 러너 루트 안에만 쓰고 사람 `~/.pi/agent` 는 이름·내용·mtime 이 그대로다. 로그인·제공자는 링크, 확장은 안 들인다.
#[test]
fn ensure_writes_only_inside_runner_root() {
    let t = tmpdir();
    let prep = fixture(&t, false);
    let before = snapshot(&prep.source_dir);
    prep.ensure().unwrap();
    prep.ensure().unwrap(); // 멱등
    assert_eq!(
        snapshot(&prep.source_dir),
        before,
        "사람 pi 루트는 안 건드린다"
    );
    assert_eq!(prep.home, t.0.join("state/pi-home"));
    for f in ["auth.json", "models.json"] {
        // Windows 에서는 `\\?\` 접두 유무가 갈린다 — 가리키는 실체로 견준다.
        assert_eq!(
            fs::canonicalize(fs::read_link(prep.home.join(f)).unwrap()).unwrap(),
            fs::canonicalize(prep.source_dir.join(f)).unwrap()
        );
    }
    let settings = fs::read_to_string(prep.home.join("settings.json")).unwrap();
    assert!(settings.contains("defaultModel") && !settings.contains("packages"));
    let mcp = fs::read_to_string(prep.home.join("mcp.json")).unwrap();
    assert!(
        mcp.contains("harkroom") && !mcp.contains("mine"),
        "사람 mcp.json 을 물려받지 않는다"
    );
}

/// 턴마다 다시 읽는다 — MCP 표가 바뀌면 다음 `ensure` 가 반영한다.
#[test]
fn ensure_rereads_mcp_table() {
    let t = tmpdir();
    let prep = fixture(&t, false);
    prep.ensure().unwrap();
    fs::write(
        &prep.mcp_config_path,
        r#"{"mcpServers":{"avcs":{"command":"/bin/avcs"}}}"#,
    )
    .unwrap();
    prep.ensure().unwrap();
    let mcp = fs::read_to_string(prep.home.join("mcp.json")).unwrap();
    assert!(mcp.contains("avcs") && !mcp.contains("harkroom"));
}

/// MCP 표를 못 읽으면 실패한다(기동이면 뜨지 않고, 턴이면 띄우지 않는다).
#[test]
fn ensure_fails_without_mcp_table() {
    let t = tmpdir();
    let mut prep = fixture(&t, false);
    prep.mcp_config_path = t.0.join("state/none.json");
    assert!(prep.ensure().is_err());
}

#[cfg(unix)]
/// lane 러너: lane 루트에 사람 로그인·제공자·설정을 하나도 들이지 않는다. 전에 걸린 링크도 뗀다.
#[test]
fn lane_root_inherits_nothing() {
    let t = tmpdir();
    let prep = fixture(&t, true);
    assert_eq!(prep.home, t.0.join("state/pi-provider-lane"));
    symlink(
        prep.source_dir.join("auth.json"),
        prep.home.join("auth.json"),
    )
    .unwrap();
    let before = snapshot(&prep.source_dir);
    prep.ensure().unwrap();
    assert_eq!(snapshot(&prep.source_dir), before);
    assert!(fs::symlink_metadata(prep.home.join("auth.json")).is_err());
    assert!(fs::symlink_metadata(prep.home.join("models.json")).is_err());
    let settings = fs::read_to_string(prep.home.join("settings.json")).unwrap();
    assert!(!settings.contains("defaultModel"));
}

#[cfg(unix)]
/// lane 루트 자리가 링크면 거절한다(링크 너머 사람 루트에 쓰지 않게, security #2141 조건과 같은 검사).
#[test]
fn lane_root_rejects_symlink() {
    let t = tmpdir();
    let state = t.0.join("state");
    symlink(t.0.join("person/.pi/agent"), state.join("pi-provider-lane")).unwrap();
    assert!(pi_lane_root(&state).is_err());
}

/// H11c-2 B3 — 풀 계정마다 홈이 따로다: 로그인·제공자 링크(`auth.json`·`models.json`)는 **그 계정 폴더**만 가리키고, 세션 자리
/// (`sessions/`)도 계정마다 다르다(계정별 세션). 설정은 사람 루트에서 기본 제공자·모델만 물려받는다(사람 로그인은 링크하지 않는다).
/// 이름이 문법 밖이거나 lane 러너면 거절한다. 사람 루트는 건드리지 않는다.
#[test]
fn pool_account_homes_are_per_account_and_link_only_that_account_login() {
    let t = tmpdir();
    let base = fixture(&t, false);
    let person = t.0.join("person/.pi/agent");
    let before = snapshot(&person);
    let mut sessions = Vec::new();
    for acc in ["a1", "a2"] {
        let dir = t.0.join("accounts/team").join(acc);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("auth.json"), r#"{"fake":{"type":"api_key"}}"#).unwrap();
        fs::write(dir.join("models.json"), r#"{"providers":{}}"#).unwrap();
        let p = base.for_pool_account("team", acc, &dir).unwrap();
        assert_eq!(p.home, t.0.join("state/pi-pool-homes/team").join(acc));
        p.ensure().unwrap();
        p.ensure().unwrap(); // 멱등
        for f in ["auth.json", "models.json"] {
            // Windows 에서는 `\\?\` 접두 유무가 갈린다 — 가리키는 실체로 견준다.
            assert_eq!(
                fs::canonicalize(fs::read_link(p.home.join(f)).unwrap()).unwrap(),
                fs::canonicalize(dir.join(f)).unwrap(),
                "{acc} {f}"
            );
        }
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(p.home.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            settings,
            serde_json::json!({"defaultProvider":"p","defaultModel":"m"})
        );
        sessions.push(crate::pi_home::pi_sessions_dir(&p.home));
    }
    assert_ne!(sessions[0], sessions[1], "세션 자리는 계정마다 다르다");
    assert!(sessions.iter().all(|d| d.is_dir()));
    // 로그인이 없는 계정 폴더는 링크도 없다(사람 로그인으로 대신하지 않는다).
    let empty = t.0.join("accounts/team/a3");
    fs::create_dir_all(&empty).unwrap();
    let p3 = base.for_pool_account("team", "a3", &empty).unwrap();
    p3.ensure().unwrap();
    assert!(fs::symlink_metadata(p3.home.join("auth.json")).is_err());
    assert_eq!(snapshot(&person), before, "사람 루트는 그대로");
    for bad in ["../x", "", "a/b"] {
        assert!(base.for_pool_account("team", bad, &t.0).is_err(), "{bad:?}");
        assert!(base.for_pool_account(bad, "a1", &t.0).is_err(), "{bad:?}");
    }
    let lane = fixture(&t, true);
    assert!(lane.for_pool_account("team", "a1", &t.0).is_err());
}

/// H11c-2 C k1 — 풀 계정 원본(`auth.json`·`models.json`)이 사람 pi 파일 링크면 홈을 짓지 않고 `Login` 으로 거절한다(그 계정 표지).
#[cfg(unix)]
#[test]
fn pool_account_rejects_login_or_models_linked_to_person() {
    let t = tmpdir();
    let base = fixture(&t, false);
    let person = t.0.join("person/.pi/agent");
    for f in ["auth.json", "models.json"] {
        let acc = format!("k1{}", f.len());
        let dir = t.0.join("accounts/team").join(&acc);
        fs::create_dir_all(&dir).unwrap();
        // 다른 하나는 정규 파일, 이 하나만 사람 파일 링크.
        for g in ["auth.json", "models.json"] {
            if g != f {
                fs::write(dir.join(g), "{}").unwrap();
            }
        }
        if !person.join(f).exists() {
            fs::write(person.join(f), "{\"person\":1}").unwrap();
        }
        symlink(person.join(f), dir.join(f)).unwrap();
        let e = base.for_pool_account("team", &acc, &dir).unwrap_err();
        assert_eq!(
            e,
            crate::pool_login::PoolPrepError::Login(crate::pool_login::PoolLoginError::LoginIsLink),
            "{f}"
        );
        assert!(
            !t.0.join("state/pi-pool-homes/team").join(&acc).exists(),
            "{f}: 홈을 짓지 않는다"
        );
    }
}

/// H11c-2 C nit — 계정 원본이 사라지면(로그아웃) 전에 걸어 둔 링크가 끊긴 채 남지 않는다. 다른 곳 링크·러너 전용 파일은 그대로.
#[test]
fn pool_home_drops_dangling_login_link_when_source_disappears() {
    let t = tmpdir();
    let base = fixture(&t, false);
    let dir = t.0.join("accounts/team/a1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("auth.json"), r#"{"fake":{"type":"api_key"}}"#).unwrap();
    fs::write(dir.join("models.json"), r#"{"providers":{}}"#).unwrap();
    let p = base.for_pool_account("team", "a1", &dir).unwrap();
    p.ensure().unwrap();
    assert!(fs::read_link(p.home.join("auth.json")).is_ok());
    fs::remove_file(dir.join("auth.json")).unwrap();
    let p = base.for_pool_account("team", "a1", &dir).unwrap();
    p.ensure().unwrap();
    assert!(
        fs::symlink_metadata(p.home.join("auth.json")).is_err(),
        "끊긴 링크는 뗐다"
    );
    assert!(
        fs::read_link(p.home.join("models.json")).is_ok(),
        "남은 원본 링크는 그대로"
    );
}

/// H11c-2 C k2-pi — 계정 models.json 의 키가 env 치환·명령 꼴이면 홈을 짓지 않고 `Login` 으로 거절한다(그 계정 표지).
#[test]
fn pool_account_rejects_models_json_with_resolvable_key() {
    let t = tmpdir();
    let base = fixture(&t, false);
    let dir = t.0.join("accounts/team/m1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("auth.json"), r#"{"fake":{"type":"api_key"}}"#).unwrap();
    fs::write(
        dir.join("models.json"),
        r#"{"providers":{"p":{"apiKey":"$PERSON_KEY"}}}"#,
    )
    .unwrap();
    assert_eq!(
        base.for_pool_account("team", "m1", &dir).unwrap_err(),
        crate::pool_login::PoolPrepError::Login(
            crate::pool_login::PoolLoginError::ModelsKeyNotLiteral
        )
    );
    fs::write(
        dir.join("models.json"),
        r#"{"providers":{"p":{"apiKey":"sk-literal"}}}"#,
    )
    .unwrap();
    base.for_pool_account("team", "m1", &dir).unwrap();
    // security s155 막음 1 — auth.json 의 api_key 자격 key 도 같다.
    fs::write(
        dir.join("auth.json"),
        r#"{"fake":{"type":"api_key","key":"!echo sk-x"}}"#,
    )
    .unwrap();
    assert_eq!(
        base.for_pool_account("team", "m1", &dir).unwrap_err(),
        crate::pool_login::PoolPrepError::Login(
            crate::pool_login::PoolLoginError::AuthKeyNotLiteral
        )
    );
}
