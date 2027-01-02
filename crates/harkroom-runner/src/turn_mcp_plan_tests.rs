//! 정본 `mentionTurn.ts` 1571~1606·1681~1701 의 조립 판정. 정본 시험은 mentionTurn 통째 시험에 섞여 있어 판정마다 따로 세웠다.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use super::*;
use crate::opencode_home::{OPENCODE_APP, lane_opencode_bash_table};
use crate::turn_env::RUNNER_TURN_KEY_BRIDGE_ENV;

const CH: &str = "0b9c2a6e-1d2f-4c3b-8a7e-5f6d4c3b2a10";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "hk-turn-mcp-plan-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 오퍼레이터가 쓴 기본 MCP 설정(stdio harkroom 항목).
fn source(dir: &TempDir) -> PathBuf {
    let p = dir.path().join("mcp.json");
    fs::write(
        &p,
        json!({ "mcpServers": { "harkroom": { "command": "/bin/harkroom-operator", "args": ["mcp"], "env": { "A": "1" } } } })
            .to_string(),
    )
    .unwrap();
    p
}

fn runner_env() -> BTreeMap<String, String> {
    BTreeMap::from([("HARKROOM_RUNNER_SECRET".into(), "sec-1".into())])
}

fn read(p: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
}

fn input<'a>(
    harness: AgentHarness,
    can_register: bool,
    provider_env: Option<&'a BTreeMap<String, String>>,
    dir: &'a TempDir,
    src: &'a Path,
    env: &'a BTreeMap<String, String>,
) -> TurnMcpInput<'a> {
    TurnMcpInput {
        harness,
        can_register_turn_keys: can_register,
        provider_env,
        state_dir: dir.path(),
        mcp_config_path: src,
        turn_id: "turn-1",
        runner_env: env,
        server_mcp: None,
    }
}

// ── turn_mcp_plan ──

#[test]
fn claude_turn_key_goes_to_its_own_mcp_config() {
    let dir = TempDir::new("claude");
    let src = source(&dir);
    let env = runner_env();
    let plan = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        true,
        None,
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    let keys = plan.turn_keys.as_ref().expect("열쇠를 낸다");
    assert_eq!(
        plan.mcp_config_path,
        dir.path().join("turn-mcp").join("turn-1.json")
    );
    let doc = read(&plan.mcp_config_path);
    let h = &doc["mcpServers"]["harkroom"];
    assert_eq!(h["env"][RUNNER_TURN_KEY_BRIDGE_ENV], json!(keys.bridge));
    assert_eq!(h["env"]["A"], json!("1"), "있던 env 칸은 지킨다");
    assert!(
        h.get("alwaysLoad").is_none(),
        "lane 이 아니면 alwaysLoad 를 달지 않는다"
    );
    assert!(plan.opencode_turn_config.is_none() && plan.owned_turn_config.is_none());
}

#[test]
fn claude_lane_turn_key_config_sets_always_load() {
    let dir = TempDir::new("claude-lane");
    let src = source(&dir);
    let env = runner_env();
    let lane = BTreeMap::from([("ANTHROPIC_BASE_URL".into(), "https://gw".into())]);
    let plan = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert_eq!(
        read(&plan.mcp_config_path)["mcpServers"]["harkroom"]["alwaysLoad"],
        json!(true)
    );
}

/// 턴 열쇠가 없는 claude lane 턴은 띄우지 않는다(`turn_key_missing`, L3c-3c) — 러너 링크 secret 을 싣는 옛 `lane-mcp.json` 을 쓰지 않는다
#[test]
fn lane_turn_without_turn_keys_is_refused_and_writes_no_lane_config() {
    let dir = TempDir::new("lane-nokey");
    let src = source(&dir);
    let env = runner_env();
    let lane = BTreeMap::from([("ANTHROPIC_BASE_URL".into(), "https://gw".into())]);
    let err = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        false,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap_err();
    assert!(err.to_string().contains("turn_key_missing"), "{err}");
    assert!(!dir.path().join("lane-mcp.json").exists());
}

#[test]
fn no_register_path_no_lane_keeps_default_and_writes_nothing() {
    let dir = TempDir::new("plain");
    let src = source(&dir);
    let env = runner_env();
    let plan = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        false,
        None,
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert!(plan.turn_keys.is_none());
    assert_eq!(plan.mcp_config_path, src);
    assert!(!dir.path().join("turn-mcp").exists());
    assert!(!dir.path().join("lane-mcp.json").exists());
}

#[test]
fn codex_env_var_delivery_issues_keys_without_config_file() {
    let dir = TempDir::new("codex");
    let src = source(&dir);
    let env = runner_env();
    for h in [AgentHarness::Codex, AgentHarness::Pi] {
        let plan = turn_mcp_plan(&input(h, true, None, &dir, &src, &env)).unwrap();
        assert!(
            plan.turn_keys.is_some(),
            "env 로 넘기는 하네스도 열쇠는 낸다: {h:?}"
        );
        assert_eq!(plan.mcp_config_path, src);
        assert!(plan.opencode_turn_config.is_none());
        assert!(!dir.path().join("turn-mcp").exists());
    }
}

#[test]
fn harness_without_delivery_gets_no_keys() {
    let dir = TempDir::new("kilo");
    let src = source(&dir);
    let env = runner_env();
    // omp 도 env 로 넘기는 하네스다 — 열쇠는 내고 설정 파일은 안 쓴다.
    let plan = turn_mcp_plan(&input(AgentHarness::Omp, true, None, &dir, &src, &env)).unwrap();
    assert!(plan.turn_keys.is_some(), "omp");
    assert_eq!(plan.mcp_config_path, src);
}

#[test]
fn opencode_turn_config_is_owned_when_not_lane() {
    let dir = TempDir::new("oc");
    let src = source(&dir);
    let env = runner_env();
    let plan = turn_mcp_plan(&input(AgentHarness::Opencode, true, None, &dir, &src, &env)).unwrap();
    let keys = plan.turn_keys.as_ref().unwrap();
    let file = plan.opencode_turn_config.clone().expect("턴 설정을 쓴다");
    assert_eq!(
        plan.owned_turn_config.as_ref(),
        Some(&file),
        "새로 만든 파일은 이 턴이 치운다"
    );
    let doc = read(&file);
    assert_eq!(
        doc["mcp"]["harkroom"]["environment"][RUNNER_TURN_KEY_BRIDGE_ENV],
        json!(keys.bridge)
    );
    assert_eq!(plan.mcp_config_path, src);
}

#[test]
fn opencode_lane_turn_config_is_lane_file_and_not_owned() {
    let dir = TempDir::new("oc-lane");
    let src = source(&dir);
    let env = runner_env();
    let lane_file = dir.path().join("lane-turn.json");
    fs::write(
        &lane_file,
        json!({ "model": "harkroom-lane/m" }).to_string(),
    )
    .unwrap();
    let lane = BTreeMap::from([("OPENCODE_CONFIG".into(), lane_file.display().to_string())]);
    let plan = turn_mcp_plan(&input(
        AgentHarness::Opencode,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert_eq!(plan.opencode_turn_config.as_ref(), Some(&lane_file));
    assert!(
        plan.owned_turn_config.is_none(),
        "lane 턴 파일은 lane 이 치운다"
    );
    let doc = read(&lane_file);
    assert_eq!(
        doc["model"],
        json!("harkroom-lane/m"),
        "lane 턴 파일 칸은 지킨다"
    );
    assert!(doc["mcp"]["harkroom"]["environment"][RUNNER_TURN_KEY_BRIDGE_ENV].is_string());
}

/// a′: kilo lane 턴 파일은 `KILO_CONFIG` 에서 읽고 그 파일에 다리 열쇠 칸을 합친다. 같은 lane env 의 `OPENCODE_CONFIG` 는 kilo 턴 파일이 아니다.
#[test]
fn kilo_lane_turn_config_is_read_from_kilo_config() {
    let dir = TempDir::new("kilo-lane");
    let src = source(&dir);
    let env = runner_env();
    let lane_file = dir.path().join("kilo-lane-turn.json");
    let decoy = dir.path().join("oc-decoy.json");
    fs::write(
        &lane_file,
        json!({ "model": "harkroom-lane/k" }).to_string(),
    )
    .unwrap();
    fs::write(&decoy, json!({ "model": "decoy" }).to_string()).unwrap();
    let lane = BTreeMap::from([
        ("KILO_CONFIG".into(), lane_file.display().to_string()),
        ("OPENCODE_CONFIG".into(), decoy.display().to_string()),
    ]);
    let plan = turn_mcp_plan(&input(
        AgentHarness::Kilo,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert_eq!(plan.opencode_turn_config.as_ref(), Some(&lane_file));
    assert!(
        plan.owned_turn_config.is_none(),
        "lane 턴 파일은 lane 이 치운다"
    );
    let doc = read(&lane_file);
    assert_eq!(doc["model"], json!("harkroom-lane/k"), "lane 칸은 지킨다");
    assert!(doc["mcp"]["harkroom"]["environment"][RUNNER_TURN_KEY_BRIDGE_ENV].is_string());
    assert!(
        read(&decoy)["mcp"].is_null(),
        "OPENCODE_CONFIG 파일은 건드리지 않는다"
    );
}

#[test]
fn bad_turn_id_fails_before_writing() {
    let dir = TempDir::new("badid");
    let src = source(&dir);
    let env = runner_env();
    let mut i = input(AgentHarness::ClaudeCode, true, None, &dir, &src, &env);
    i.turn_id = "../x";
    assert!(matches!(
        turn_mcp_plan(&i),
        Err(LaneFileError::BadName { .. })
    ));
    assert!(!dir.path().join("x.json").exists());
}

#[test]
fn plan_debug_redacts_turn_keys() {
    let dir = TempDir::new("dbg");
    let src = source(&dir);
    let env = runner_env();
    let plan = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        true,
        None,
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    let keys = plan.turn_keys.as_ref().unwrap();
    let dbg = format!("{plan:?}");
    assert!(!dbg.contains(&keys.bridge) && !dbg.contains(&keys.shell));
}

// ── opencode lane 에이전트 ──

#[test]
fn lane_agent_only_for_xdg_auto_lane_turns() {
    use MentionPermission::{Auto, Readonly};
    let want = Some(format!("harkroom-lane-{CH}"));
    assert_eq!(
        opencode_lane_agent_for(true, AgentHarness::Opencode, Auto, CH),
        want
    );
    assert_eq!(
        opencode_lane_agent_for(true, AgentHarness::Kilo, Auto, CH),
        want
    );
    assert_eq!(
        opencode_lane_agent_for(true, AgentHarness::Opencode, Readonly, CH),
        None
    );
    assert_eq!(
        opencode_lane_agent_for(false, AgentHarness::Opencode, Auto, CH),
        None
    );
    assert_eq!(
        opencode_lane_agent_for(true, AgentHarness::ClaudeCode, Auto, CH),
        None
    );
    assert_eq!(
        opencode_lane_agent_for(true, AgentHarness::Opencode, Auto, "../x"),
        None
    );
}

fn write_oc_config(home: &Path, bash: Value, mode: &str) {
    let file = opencode_config_file(home, &OPENCODE_APP);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let doc = json!({ "agent": { format!("harkroom-lane-{CH}"): { "mode": mode, "permission": { "bash": bash } } } });
    fs::write(file, doc.to_string()).unwrap();
}

#[test]
fn lane_agent_verified_when_table_matches() {
    let dir = TempDir::new("oc-ok");
    let rules = ["Bash(git status)", "Bash(ls:*)"];
    write_oc_config(
        dir.path(),
        Value::Object(lane_opencode_bash_table(&rules)),
        "primary",
    );
    assert!(opencode_lane_agent_verified(dir.path(), CH, &rules, &OPENCODE_APP).is_ok());
}

#[test]
fn lane_agent_mismatch_or_missing_is_lane_setup() {
    let dir = TempDir::new("oc-bad");
    let lane_setup = Err(ProviderLaneError::new("lane_setup"));
    // 파일이 없다.
    assert_eq!(
        opencode_lane_agent_verified(dir.path(), CH, &["Bash(git status)"], &OPENCODE_APP),
        lane_setup
    );
    // 규칙을 거뒀는데 칸이 옛 규칙을 들고 있다.
    let old = ["Bash(git status)", "Bash(rm x)"];
    write_oc_config(
        dir.path(),
        Value::Object(lane_opencode_bash_table(&old)),
        "primary",
    );
    assert_eq!(
        opencode_lane_agent_verified(dir.path(), CH, &["Bash(git status)"], &OPENCODE_APP),
        lane_setup
    );
    // primary 가 아니다.
    let now = ["Bash(git status)"];
    write_oc_config(
        dir.path(),
        Value::Object(lane_opencode_bash_table(&now)),
        "subagent",
    );
    assert_eq!(
        opencode_lane_agent_verified(dir.path(), CH, &now, &OPENCODE_APP),
        lane_setup
    );
    // 해석할 수 없는 본문.
    fs::write(
        opencode_config_file(dir.path(), &OPENCODE_APP),
        "{ not json",
    )
    .unwrap();
    assert_eq!(
        opencode_lane_agent_verified(dir.path(), CH, &now, &OPENCODE_APP),
        lane_setup
    );
}

// ── 읽기 전용 도구 목록 ──

fn never(_: &[&'static str]) -> Option<BTreeMap<String, Vec<String>>> {
    panic!("묻지 않아야 한다")
}

#[test]
fn readonly_tools_none_for_auto_or_other_harness() {
    assert_eq!(
        turn_readonly_tools("k", AgentHarness::Pi, MentionPermission::Auto, never),
        None
    );
    assert_eq!(
        turn_readonly_tools(
            "k",
            AgentHarness::ClaudeCode,
            MentionPermission::Readonly,
            never
        ),
        None
    );
}

#[test]
fn omp_readonly_uses_glob_without_asking() {
    let got =
        turn_readonly_tools("k", AgentHarness::Omp, MentionPermission::Readonly, never).unwrap();
    assert_eq!(
        got,
        omp_readonly_tool_list(&readonly_tools_for(AgentHarness::Omp).unwrap())
    );
}

#[test]
fn pi_readonly_lists_discovered_tools() {
    let asked = Cell::new(false);
    let got = turn_readonly_tools("k", AgentHarness::Pi, MentionPermission::Readonly, |args| {
        asked.set(true);
        assert_eq!(args, ["mcp", "list", "--json"]);
        Some(BTreeMap::from([(
            "harkroom".into(),
            vec!["message.post".into(), "memory.get".into()],
        )]))
    })
    .unwrap();
    assert!(asked.get());
    assert_eq!(
        got,
        "read,grep,find,ls,mcp__harkroom__message_post,mcp__harkroom__memory_get"
    );
}

#[test]
fn pi_readonly_falls_back_to_builtins_when_discovery_fails_or_empty() {
    let none =
        turn_readonly_tools("k", AgentHarness::Pi, MentionPermission::Readonly, |_| None).unwrap();
    assert_eq!(none, "read,grep,find,ls");
    let empty = turn_readonly_tools("k", AgentHarness::Pi, MentionPermission::Readonly, |_| {
        Some(BTreeMap::from([("harkroom".into(), vec![])]))
    })
    .unwrap();
    assert_eq!(empty, "read,grep,find,ls");
    let other = turn_readonly_tools("k", AgentHarness::Pi, MentionPermission::Readonly, |_| {
        Some(BTreeMap::from([("avcs".into(), vec!["x".into()])]))
    })
    .unwrap();
    assert_eq!(other, "read,grep,find,ls", "다른 서버 도구는 열지 않는다");
}

#[cfg(unix)]
/// 턴 연결 nit ⑦·정본 `rm(turnMcpConfig)`: 이 턴이 만든 설정(다리 열쇠가 든 턴 MCP 설정·opencode 턴 설정)은 턴 끝에
/// 지운다 — 기본 설정·링크는 건드리지 않는다.
#[test]
fn turn_files_removed_at_turn_end_only_own_regular_files() {
    let root = std::env::temp_dir().join(format!("hk-turn-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mcp_dir = root.join(crate::provider_lane::TURN_MCP_DIR);
    std::fs::create_dir_all(&mcp_dir).unwrap();
    let turn_cfg = mcp_dir.join("t1.json");
    std::fs::write(
        &turn_cfg,
        r#"{"env":{"HARKROOM_TURN_KEY_BRIDGE":"bridge-key-value"}}"#,
    )
    .unwrap();
    let oc = root.join("oc-t1.json");
    std::fs::write(&oc, "{}").unwrap();
    let base = root.join("mcp.json");
    std::fs::write(&base, "{}").unwrap();
    let plan = TurnMcpPlan {
        turn_keys: None,
        mcp_config_path: turn_cfg.clone(),
        opencode_turn_config: Some(oc.clone()),
        owned_turn_config: Some(oc.clone()),
        lane_shell_env: None,
    };
    {
        let _files = TurnFiles::of(&plan, &root, "t1");
    }
    assert!(!turn_cfg.exists() && !oc.exists(), "Drop 이 지운다");
    assert!(base.exists());
    // 기본 설정을 쓰는 턴은 그 파일을 지우지 않는다 · 링크는 따라가지 않는다.
    let target = root.join("target.json");
    std::fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink(&target, &turn_cfg).unwrap();
    let plan = TurnMcpPlan {
        turn_keys: None,
        mcp_config_path: base.clone(),
        opencode_turn_config: None,
        owned_turn_config: None,
        lane_shell_env: None,
    };
    assert_eq!(TurnFiles::of(&plan, &root, "t1").remove_now(), 0);
    let plan = TurnMcpPlan {
        mcp_config_path: turn_cfg.clone(),
        ..plan
    };
    assert_eq!(
        TurnFiles::of(&plan, &root, "t1").remove_now(),
        0,
        "링크는 지우지 않는다"
    );
    assert!(base.exists() && target.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// p2-2: API 키 연결 pi 턴은 턴 열쇠 없이 띄우지 않는다(정본 `turn_key_missing`) — 열쇠가 있으면 지난다.
#[test]
fn pi_lane_turn_needs_turn_keys() {
    let dir = TempDir::new("pi-lane-nokey");
    let src = source(&dir);
    let env = runner_env();
    let lane = BTreeMap::from([("HARKROOM_PI_LANE_BASE_URL".into(), "https://gw".into())]);
    let err = turn_mcp_plan(&input(
        AgentHarness::Pi,
        false,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap_err();
    assert!(err.to_string().contains("turn_key_missing"), "{err}");
    let plan = turn_mcp_plan(&input(
        AgentHarness::Pi,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert!(plan.turn_keys.is_some());
    // lane 이 아닌 pi 는 열쇠가 없어도 그대로 돈다.
    assert!(turn_mcp_plan(&input(AgentHarness::Pi, false, None, &dir, &src, &env)).is_ok());
}

/// o1: omp(lane 전용)도 턴 열쇠 없이 띄우지 않는다 — 열쇠가 있으면 지나고, 다리 열쇠는 env 로만(설정 파일 안 씀).
#[test]
fn omp_lane_turn_needs_turn_keys() {
    let dir = TempDir::new("omp-lane-nokey");
    let src = source(&dir);
    let env = runner_env();
    let lane = BTreeMap::from([("HARKROOM_OMP_LANE_BASE_URL".into(), "https://gw".into())]);
    let err = turn_mcp_plan(&input(
        AgentHarness::Omp,
        false,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap_err();
    assert!(err.to_string().contains("turn_key_missing"), "{err}");
    assert!(!dir.path().join("turn-mcp").exists(), "거절은 파일 쓰기 전");
    let plan = turn_mcp_plan(&input(
        AgentHarness::Omp,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert!(plan.turn_keys.is_some());
    assert!(plan.opencode_turn_config.is_none());
    assert!(!dir.path().join("turn-mcp").exists());
}

/// API 키 연결 claude 턴의 추가 env 는 턴 파일에 실리고, 그 파일은 턴 끝에 지워진다. 추가 env 가 없으면 파일도 없다.
#[test]
fn claude_lane_extra_env_gets_a_turn_file_removed_at_turn_end() {
    let dir = TempDir::new("lane-shell-env");
    let src = source(&dir);
    let env = runner_env();
    let mut lane = BTreeMap::from([("ANTHROPIC_AUTH_TOKEN".to_string(), "model-key".to_string())]);
    let plan = turn_mcp_plan(&input(
        AgentHarness::ClaudeCode,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    ))
    .unwrap();
    assert_eq!(plan.lane_shell_env, None);
    lane.insert("MY_TOKEN".into(), "v".into());
    let i = input(
        AgentHarness::ClaudeCode,
        true,
        Some(&lane),
        &dir,
        &src,
        &env,
    );
    let plan = turn_mcp_plan(&i).unwrap();
    let file = plan.lane_shell_env.clone().unwrap();
    let body = fs::read_to_string(&file).unwrap();
    assert!(body.contains("MY_TOKEN") && !body.contains("model-key"));
    drop(TurnFiles::of(&plan, i.state_dir, i.turn_id));
    assert!(!file.exists());
}
