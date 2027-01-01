//! L3c-3b: 계정 축 — 풀 해석 → 스레드별 고르기 → 시도마다 그 계정의 `CLAUDE_CONFIG_DIR`·기록 홈.
use super::*;
use crate::adapter::{AgentHarness, MentionPermission};
use crate::turn_attempt_account::AttemptAccount;
use crate::turn_command::{TurnCommandOptions, build_turn_command};
use crate::turn_preset::TurnMode;
use std::fs;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-acct-lane-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// 이 Mac 모양을 자리표시로: operator.json 에 claudePool 이 없고 `pools.json` 기본 풀 `work` 에 계정 둘.
fn default_pool_root(name: &str) -> PathBuf {
    let root = tmp(name);
    fs::create_dir_all(root.join("work/acct-a")).unwrap();
    fs::create_dir_all(root.join("work/acct-b")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"work"}"#).unwrap();
    root
}

fn hub_at(root: &Path) -> AccountLaneHub {
    let env = BTreeMap::from([(
        "HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(),
        root.to_string_lossy().into_owned(),
    )]);
    let source = LaneSource::from_env(
        &env,
        Path::new("/nonexistent-home"),
        "00000000-0000-4000-8000-000000000001",
    );
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    AccountLaneHub::start(source, store, Arc::new(|_l: &str| {})).unwrap()
}

#[test]
fn default_pool_gives_both_accounts_in_failover_order() {
    let root = default_pool_root("order");
    let hub = hub_at(&root);
    let lane = hub.lane_for("thread-1", None);
    let dirs: Vec<PathBuf> = lane
        .iter()
        .flatten()
        .map(|a| a.config_dir.clone())
        .collect();
    assert_eq!(dirs.len(), 2, "{lane:?}");
    for d in &dirs {
        assert!(d.starts_with(root.join("work")), "{d:?}");
    }
    assert!(
        lane.iter()
            .flatten()
            .all(|a| a.pool.as_deref() == Some("work"))
    );
    let snap = hub.snapshot();
    assert_eq!(snap.pool.as_deref(), Some("work"));
    assert_eq!(snap.lane.iter().flatten().count(), 2);
    let _ = fs::remove_dir_all(&root);
}

/// 조건 b: `CLAUDE_CONFIG_DIR` 는 시도마다 **그 계정 폴더로만** 간다 — 앞 시도·부모 env·기본 옵션의 값이 넘어오지 않는다.
/// 계정을 넘길 때(failover) 기록 찾기 홈도 같이 바뀐다.
#[test]
fn each_attempt_gets_only_its_account_config_dir_and_history_home() {
    let root = default_pool_root("attempts");
    let hub = hub_at(&root);
    let lane = hub.lane_for("thread-1", None);
    let stale = root.join("stale-config");
    let parent_env = BTreeMap::from([(
        "CLAUDE_CONFIG_DIR".to_string(),
        stale.to_string_lossy().into_owned(),
    )]);
    let mut base = TurnCommandOptions::new(
        AgentHarness::ClaudeCode,
        TurnMode::Mention,
        MentionPermission::Auto,
        "/opt/harkroom/harkroom-operator",
    );
    base.session_id = Some("00000000-0000-4000-8000-0000000000aa");
    base.claude_config_dir = Some(&stale);
    let mut seen = Vec::new();
    for (i, acc) in lane.iter().enumerate() {
        let att = AttemptAccount::of(acc.as_ref(), i + 1 == lane.len());
        let want = acc.as_ref().unwrap().config_dir.clone();
        let opts = att.command(&base);
        assert_eq!(opts.claude_config_dir, Some(want.as_path()));
        let plan = build_turn_command(&opts, &parent_env, Path::new("/nonexistent-home")).unwrap();
        assert_eq!(
            plan.env.get("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            Some(want.clone()),
            "시도 {i}"
        );
        assert_eq!(
            att.homes(None, None, None).claude_config_dir,
            Some(want.clone()),
            "시도 {i} 기록 홈"
        );
        seen.push(want);
    }
    assert_eq!(seen.len(), 2);
    assert_ne!(seen[0], seen[1], "넘긴 시도는 다른 계정 폴더다");
    assert!(!seen.contains(&stale));
    let _ = fs::remove_dir_all(&root);
}

/// 지운 계정은 다음 턴의 축에서 빠진다 — 그 경로를 claude 가 새로 만들어 미로그인으로 뜨지 않게(정본 `presentAccounts`).
#[test]
fn deleted_account_drops_out_and_all_gone_is_default_login() {
    let root = default_pool_root("present");
    let hub = hub_at(&root);
    fs::remove_dir_all(root.join("work/acct-b")).unwrap();
    let lane = hub.lane_for("thread-1", None);
    assert_eq!(lane.iter().flatten().count(), 1, "{lane:?}");
    fs::remove_dir_all(root.join("work/acct-a")).unwrap();
    assert_eq!(hub.lane_for("thread-1", None), vec![None]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn no_accounts_root_is_default_login() {
    let root = tmp("none").join("missing");
    let hub = hub_at(&root);
    assert_eq!(hub.lane_for("thread-1", None), vec![None]);
}

/// security 권고: `constructor` 풀은 TS 처럼 거절한다 — 러너가 뜨지 않는다(기본 로그인으로 돌지 않는다).
#[test]
fn constructor_pool_refuses_to_start() {
    let root = tmp("ctor");
    fs::create_dir_all(root.join("constructor/acct-a")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"constructor"}"#).unwrap();
    let env = BTreeMap::from([(
        "HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(),
        root.to_string_lossy().into_owned(),
    )]);
    let source = LaneSource::from_env(&env, Path::new("/nonexistent-home"), "agent-1");
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    let err = AccountLaneHub::start(source, store, Arc::new(|_l: &str| {}))
        .err()
        .unwrap();
    assert!(err.contains("constructor"), "{err}");
    let _ = fs::remove_dir_all(&root);
}

// ── L3c-3d: lane 러너는 lane 전용 폴더로만 띄운다(기본 로그인 축 길 0, security 조건) ──

fn lane_hub(state: &Path) -> AccountLaneHub {
    let source = LaneSource::provider_lane(state).unwrap();
    let store = Arc::new(SessionStore::new(state.join("sessions.json")));
    AccountLaneHub::start(source, store, Arc::new(|_l: &str| {})).unwrap()
}

/// lane 러너 시도의 env 에는 lane 폴더(`<상태>/claude-provider-lane`)만 있다 — 기본 `~/.claude`(=`CLAUDE_CONFIG_DIR` 없음)가 아니다.
/// 계정 뿌리에 풀이 있어도(기본 풀 `work`) 읽지 않는다.
#[test]
fn lane_runner_attempt_env_has_only_the_lane_dir() {
    let state = tmp("lane-state");
    let pools = default_pool_root("lane-pools");
    let hub = lane_hub(&state);
    let want = state.join(PROVIDER_LANE_CLAUDE_DIR);
    assert!(want.is_dir(), "lane 폴더를 만든다");
    let lane = hub.lane_for("thread-1", None);
    assert_eq!(lane.len(), 1, "{lane:?}");
    let acc = lane[0].as_ref().expect("기본 로그인 칸(None)이 없다");
    assert_eq!(acc.config_dir, want);
    assert!(!acc.config_dir.starts_with(&pools));

    let fake_home = tmp("lane-home");
    let parent_env = BTreeMap::from([
        ("HOME".to_string(), fake_home.to_string_lossy().into_owned()),
        (
            "CLAUDE_CONFIG_DIR".to_string(),
            fake_home.join(".claude").to_string_lossy().into_owned(),
        ),
        (
            "HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(),
            pools.to_string_lossy().into_owned(),
        ),
    ]);
    let mut base = TurnCommandOptions::new(
        AgentHarness::ClaudeCode,
        TurnMode::Mention,
        MentionPermission::Auto,
        "/opt/harkroom/harkroom-operator",
    );
    base.session_id = Some("00000000-0000-4000-8000-0000000000bb");
    let att = AttemptAccount::of(Some(acc), true);
    let plan = build_turn_command(&att.command(&base), &parent_env, &fake_home).unwrap();
    let got = plan.env.get("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    assert_eq!(got, Some(want.clone()), "lane 폴더만");
    assert_ne!(got, Some(fake_home.join(".claude")));
    assert_eq!(att.homes(None, None, None).claude_config_dir, Some(want));
    let _ = fs::remove_dir_all(&state);
    let _ = fs::remove_dir_all(&pools);
    let _ = fs::remove_dir_all(&fake_home);
}

/// lane 폴더가 지워져도 축은 기본 로그인(`[None]`)으로 바뀌지 않는다 — 폴더를 다시 만든다.
#[test]
fn lane_runner_never_falls_back_to_default_login_when_dir_is_removed() {
    let state = tmp("lane-gone");
    let hub = lane_hub(&state);
    let dir = state.join(PROVIDER_LANE_CLAUDE_DIR);
    fs::remove_dir_all(&dir).unwrap();
    let lane = hub.lane_for("thread-1", None);
    assert_eq!(lane, vec![Some(provider_lane_account(&state))]);
    let snap = hub.snapshot();
    assert_eq!(snap.lane, vec![Some(provider_lane_account(&state))]);
    assert!(dir.is_dir(), "다시 만든다");
    let _ = fs::remove_dir_all(&state);
}

/// 축 묶음이 없는 짓개(시험 조립 등)의 기본 축도 lane 러너면 lane 폴더다.
#[test]
fn fallback_lane_is_lane_dir_for_lane_runner_and_default_login_otherwise() {
    let state = Path::new("/state/agent-1");
    let on = BTreeMap::from([("HARKROOM_PROVIDER_LANE".to_string(), "1".to_string())]);
    assert_eq!(
        fallback_lane(&on, state),
        vec![Some(provider_lane_account(state))]
    );
    let off = BTreeMap::from([("HARKROOM_PROVIDER_LANE".to_string(), "0".to_string())]);
    assert_eq!(fallback_lane(&off, state), vec![None]);
    assert_eq!(fallback_lane(&BTreeMap::new(), state), vec![None]);
}

#[cfg(unix)]
/// lane 축은 시작 때 lane 폴더 자리의 링크를 거절한다(#2129 security 조건) — 러너는 이 `Err` 로 뜨지 않는다
#[test]
fn lane_source_refuses_symlinked_lane_dir() {
    let state = tmp("lane-symlink");
    let target = state.join("someone-elses-claude");
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, state.join(PROVIDER_LANE_CLAUDE_DIR)).unwrap();
    assert!(LaneSource::provider_lane(&state).is_err());
    assert!(ensure_lane_dir(&state.join(PROVIDER_LANE_CLAUDE_DIR)).is_err());
    let _ = std::fs::remove_dir_all(&state);
}

// ── CR5: 턴 칸 답에 실려 온 풀은 그 턴만의 강제 풀이다 ──

/// 풀 둘(`work` 기본 · `side`). 턴에 `side` 가 정해지면 그 턴만 `side` 계정으로 돌고, 정해지지 않은 턴은 기동 때 값(`work`)이다.
#[test]
fn turn_pool_overrides_the_boot_pool_for_that_turn_only() {
    let root = default_pool_root("turn-pool");
    fs::create_dir_all(root.join("side/acct-s")).unwrap();
    let hub = hub_at(&root);
    let lane = hub.lane_for_turn("thread-1", None, Some("side"));
    let names: Vec<&str> = lane.iter().flatten().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["acct-s"], "{lane:?}");
    assert!(lane.iter().all(|a| {
        a.as_ref()
            .is_some_and(|a| a.pool.as_deref() == Some("side"))
    }));
    let boot = hub.lane_for_turn("thread-1", None, None);
    assert_eq!(boot.iter().flatten().count(), 2);
    assert!(
        boot.iter()
            .flatten()
            .all(|a| a.pool.as_deref() == Some("work"))
    );
    let _ = fs::remove_dir_all(&root);
}

/// 정해진 풀을 이 기기에서 풀지 못하면 빈 축이다(턴 실패) — 기동 풀·암묵 풀·기본 로그인으로 넘어가지 않고, 로그에 풀 이름이 없다.
#[test]
fn unresolvable_turn_pool_gives_an_empty_lane_and_logs_no_pool_name() {
    let root = default_pool_root("turn-pool-missing");
    fs::create_dir_all(root.join("hollow")).unwrap();
    let env = BTreeMap::from([(
        "HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(),
        root.to_string_lossy().into_owned(),
    )]);
    let source = LaneSource::from_env(&env, Path::new("/nonexistent-home"), "agent-1");
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&lines);
    let hub = AccountLaneHub::start(
        source,
        store,
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_string())),
    )
    .unwrap();
    // 없는 풀 · 계정이 없는 풀.
    assert!(hub.lane_for_turn("t", None, Some("ghost-pool")).is_empty());
    assert!(hub.lane_for_turn("t", None, Some("hollow")).is_empty());
    let logged = lines.lock().unwrap().join("\n");
    assert!(!logged.is_empty());
    assert!(
        !logged.contains("ghost-pool") && !logged.contains("hollow"),
        "{logged}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// 풀 설정이 없는 기기(평평한 계정 폴더)에서는 강제 풀이 조용히 무시된다 — 그 축을 정해진 풀로 치지 않는다.
#[test]
fn turn_pool_on_a_flat_layout_fails_instead_of_using_the_flat_accounts() {
    let root = tmp("turn-pool-flat");
    fs::create_dir_all(root.join("acct-a")).unwrap();
    let hub = hub_at(&root);
    assert_eq!(
        hub.lane_for_turn("t", None, None).iter().flatten().count(),
        1
    );
    assert!(hub.lane_for_turn("t", None, Some("side")).is_empty());
    let _ = fs::remove_dir_all(&root);
}

/// lane 러너는 턴의 풀을 보지 않는다 — 풀이 있어도 lane 전용 폴더 하나다.
#[test]
fn lane_runner_ignores_the_turn_pool() {
    let state = tmp("lane-turn-pool");
    let hub = lane_hub(&state);
    let lane = hub.lane_for_turn("t", None, Some("work"));
    assert_eq!(lane, vec![Some(provider_lane_account(&state))]);
    let _ = fs::remove_dir_all(&state);
}

/// 풀 env 의 새 이름과 옛 이름이 서로 다르면 축 읽기가 실패한다 — 어느 풀인지 짐작하지 않고, 오류 글에 풀 이름이 없다.
#[test]
fn conflicting_pool_env_names_fail_the_load_without_naming_a_pool() {
    let root = default_pool_root("env-conflict");
    fs::create_dir_all(root.join("side/acct-s")).unwrap();
    let dir = root.to_string_lossy().into_owned();
    let env = |pairs: &[(&str, &str)]| {
        let mut m = BTreeMap::from([("HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(), dir.clone())]);
        for (k, v) in pairs {
            m.insert(k.to_string(), v.to_string());
        }
        m
    };
    let home = Path::new("/nonexistent-home");
    let both = env(&[
        (harkroom_accounts::ACCOUNT_POOL_ENV, "side"),
        (harkroom_accounts::ACCOUNT_POOL_ENV_ALIAS, "work"),
    ]);
    let err = LaneSource::from_env(&both, home, "agent-1")
        .load()
        .unwrap_err();
    assert!(!err.contains("side") && !err.contains("work"), "{err}");
    // 새 이름만 · 옛 이름만 · 같은 값 둘은 그 풀이다.
    for e in [
        env(&[(harkroom_accounts::ACCOUNT_POOL_ENV, "side")]),
        env(&[(harkroom_accounts::ACCOUNT_POOL_ENV_ALIAS, "side")]),
        env(&[
            (harkroom_accounts::ACCOUNT_POOL_ENV, "side"),
            (harkroom_accounts::ACCOUNT_POOL_ENV_ALIAS, "side"),
        ]),
    ] {
        let cur = LaneSource::from_env(&e, home, "agent-1").load().unwrap();
        assert_eq!(cur.pool.as_deref(), Some("side"));
    }
    let _ = fs::remove_dir_all(&root);
}

// ── CR5: 대화형 터미널 턴도 그 스레드에 정해진 풀로만 돈다 ──

/// 풀 둘(`work` 기본 · `side`). 스레드에 `side` 가 정해졌으면 터미널 턴은 `side` 계정으로 돈다 — 기동 풀(`work`)로 돌지 않는다.
#[test]
fn terminal_turn_follows_the_thread_pool_not_the_boot_pool() {
    use crate::rest::TerminalPool;
    let root = default_pool_root("terminal-pool");
    fs::create_dir_all(root.join("side/acct-s")).unwrap();
    let hub = hub_at(&root);
    let no_fallback =
        || -> Lane { panic!("계정 축이 있으면 기본 축을 읽지 않는다") };
    let lane = terminal_lane(
        TerminalPool::Pool("side".into()),
        Some(&hub),
        true,
        "thread-1",
        None,
        no_fallback,
    )
    .unwrap();
    let names: Vec<&str> = lane.iter().flatten().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["acct-s"], "{lane:?}");
    assert!(
        lane.iter()
            .flatten()
            .all(|a| a.pool.as_deref() == Some("side"))
    );
    // 정해진 풀이 없으면 옛 동작(기동 축).
    let boot = terminal_lane(
        TerminalPool::Boot,
        Some(&hub),
        true,
        "thread-1",
        None,
        no_fallback,
    )
    .unwrap();
    assert!(
        boot.iter()
            .flatten()
            .all(|a| a.pool.as_deref() == Some("work"))
    );
    let _ = fs::remove_dir_all(&root);
}

/// 못 푸는 풀·풀을 턴마다 못 고르는 하네스·계정 축 없는 러너·거절은 띄우지 않는다 — 기동 축·기본 로그인으로 넘어가지 않고 코드에 풀 이름이 없다.
#[test]
fn terminal_turn_does_not_open_when_the_thread_pool_cannot_be_used() {
    use crate::rest::TerminalPool;
    let root = default_pool_root("terminal-pool-missing");
    let hub = hub_at(&root);
    let no_fallback = || -> Lane { panic!("거절된 턴은 기본 축을 읽지 않는다") };
    let pool = || TerminalPool::Pool("ghost-pool".into());
    let cases = [
        terminal_lane(pool(), Some(&hub), true, "t", None, no_fallback),
        terminal_lane(pool(), Some(&hub), false, "t", None, no_fallback),
        terminal_lane(pool(), None, true, "t", None, no_fallback),
        terminal_lane(
            TerminalPool::Refused("lane_pending"),
            Some(&hub),
            true,
            "t",
            None,
            no_fallback,
        ),
    ];
    for c in cases {
        let code = c.expect_err("띄우면 안 된다");
        assert!(!code.contains("ghost-pool"), "{code}");
    }
    let _ = fs::remove_dir_all(&root);
}

fn codex_hub_at(root: &Path) -> AccountLaneHub {
    let env = BTreeMap::from([
        (
            "HARKROOM_CODEX_ACCOUNTS_DIR".to_string(),
            root.to_string_lossy().into_owned(),
        ),
        // claude 뿌리는 다른 자리 — codex 축이 claude 계정을 읽지 않는지 본다. 시험마다 따로 둔다(병렬로 돌면 같은 폴더를 지운다).
        (
            "HARKROOM_CLAUDE_ACCOUNTS_DIR".to_string(),
            default_pool_root(&format!(
                "codex-claude-side-{}",
                root.file_name().unwrap().to_string_lossy()
            ))
            .to_string_lossy()
            .into_owned(),
        ),
    ]);
    let source = LaneSource::codex_from_env(
        &env,
        Path::new("/nonexistent-home"),
        "00000000-0000-4000-8000-000000000001",
    );
    assert_eq!(source.harness, harkroom_accounts::AccountHarness::Codex);
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    AccountLaneHub::start(source, store, Arc::new(|_l: &str| {})).unwrap()
}

/// C1b — codex 풀 설정이 없으면 축은 `[None]`: codex 턴은 지금 길(`active.json` 계정 하나)로 돈다. 평평한 계정을 축으로 삼지 않는다.
#[test]
fn codex_lane_without_pools_file_is_the_default_login() {
    let root = tmp("codex-nopools");
    fs::create_dir_all(root.join("acct-a")).unwrap();
    fs::write(root.join("active.json"), r#"{"account":"acct-a"}"#).unwrap();
    let hub = codex_hub_at(&root);
    assert_eq!(hub.lane_for("t1", None), vec![None]);
    assert_eq!(hub.snapshot().pool, None);
}

/// C1b — codex 풀 설정이 있으면 그 풀의 계정들이 축이 되고, 계정 폴더는 codex 뿌리 아래다(claude 계정이 섞이지 않는다).
#[test]
fn codex_lane_with_pools_file_rotates_codex_accounts() {
    let root = tmp("codex-pools");
    fs::create_dir_all(root.join("team/c1")).unwrap();
    fs::create_dir_all(root.join("team/c2")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"team"}"#).unwrap();
    let hub = codex_hub_at(&root);
    let lane = hub.lane_for("t1", None);
    assert_eq!(lane.iter().flatten().count(), 2, "{lane:?}");
    for a in lane.iter().flatten() {
        assert!(a.config_dir.starts_with(root.join("team")), "{a:?}");
        assert_eq!(a.pool.as_deref(), Some("team"));
    }
}

/// C2 — 서버가 턴에 정해 준 풀을 codex 축으로 푼다: 그 풀의 codex 계정만, 기동 풀이 아니다. claude 계정은 섞이지 않는다.
#[test]
fn codex_turn_pool_resolves_to_that_pools_codex_accounts() {
    let root = tmp("codex-turn-pool");
    fs::create_dir_all(root.join("team/c1")).unwrap();
    fs::create_dir_all(root.join("side/s1")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"team"}"#).unwrap();
    let hub = codex_hub_at(&root);
    let lane = hub.lane_for_turn("t1", None, Some("side"));
    let names: Vec<&str> = lane.iter().flatten().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["s1"], "{lane:?}");
    for a in lane.iter().flatten() {
        assert!(a.config_dir.starts_with(root.join("side")), "{a:?}");
        assert_eq!(a.pool.as_deref(), Some("side"));
    }
    let _ = fs::remove_dir_all(&root);
}

/// C2 · security C1b 후속 ① — 서버가 codex 풀을 정해 준 턴은 그 풀을 못 풀면(계정 폴더가 빔·없는 풀·풀 설정 파일 없음)
/// 빈 축 → 턴 실패다. `active.json` 기본 로그인(`[None]`)으로 넘어가지 않고, 로그에 풀 이름이 없다.
#[test]
fn codex_turn_pool_with_no_usable_account_fails_instead_of_the_default_login() {
    // 풀 설정은 있는데 그 풀 폴더가 비었다.
    let root = tmp("codex-turn-pool-hollow");
    fs::create_dir_all(root.join("hollow")).unwrap();
    fs::create_dir_all(root.join("acct-a")).unwrap();
    fs::write(root.join("active.json"), r#"{"account":"acct-a"}"#).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"hollow"}"#).unwrap();
    let env = BTreeMap::from([(
        "HARKROOM_CODEX_ACCOUNTS_DIR".to_string(),
        root.to_string_lossy().into_owned(),
    )]);
    let source = LaneSource::codex_from_env(&env, Path::new("/nonexistent-home"), "agent-1");
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&lines);
    let hub = AccountLaneHub::start(
        source,
        store,
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_string())),
    )
    .unwrap();
    // 정해진 풀이 없는 턴은 옛 동작 그대로(빈 풀 → 기본 로그인 `[None]`) — C2 는 정해진 풀의 턴만 닫는다.
    assert_eq!(hub.lane_for_turn("t", None, None), vec![None]);
    for pool in ["hollow", "ghost-pool"] {
        assert!(
            hub.lane_for_turn("t", None, Some(pool)).is_empty(),
            "{pool}"
        );
    }
    let logged = lines.lock().unwrap().join("\n");
    assert!(!logged.is_empty());
    assert!(
        !logged.contains("hollow") && !logged.contains("ghost-pool"),
        "{logged}"
    );
    let _ = fs::remove_dir_all(&root);

    // 풀 설정 파일이 없는 기기(평평한 계정 + active.json) — 정해진 풀은 못 푼다.
    let flat = tmp("codex-turn-pool-flat");
    fs::create_dir_all(flat.join("acct-a")).unwrap();
    fs::write(flat.join("active.json"), r#"{"account":"acct-a"}"#).unwrap();
    let hub = codex_hub_at(&flat);
    assert!(hub.lane_for_turn("t", None, Some("team")).is_empty());
    let _ = fs::remove_dir_all(&flat);
}

/// C2 — codex 터미널 턴도 스레드에 정해진 풀로만 연다. 못 풀면 띄우지 않는다.
#[test]
fn codex_terminal_turn_follows_the_thread_pool() {
    use crate::rest::TerminalPool;
    let root = tmp("codex-terminal-pool");
    fs::create_dir_all(root.join("team/c1")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"team"}"#).unwrap();
    let hub = codex_hub_at(&root);
    let capable = crate::adapter::turn_pool_capable(AgentHarness::Codex);
    assert!(capable);
    let no_fallback =
        || -> Lane { panic!("계정 축이 있으면 기본 축을 읽지 않는다") };
    let lane = terminal_lane(
        TerminalPool::Pool("team".into()),
        Some(&hub),
        capable,
        "t",
        None,
        no_fallback,
    )
    .unwrap();
    assert_eq!(lane.iter().flatten().count(), 1);
    let code = terminal_lane(
        TerminalPool::Pool("ghost-pool".into()),
        Some(&hub),
        capable,
        "t",
        None,
        no_fallback,
    )
    .expect_err("못 푼 풀은 띄우지 않는다");
    assert_eq!(code, "combo_pool_unknown");
    let _ = fs::remove_dir_all(&root);
}

/// C2 — 서버가 정한 풀을 턴마다 풀 수 있는 하네스는 claude·codex 뿐이다. 나머지는 풀이 정해져 오면 턴을 실패로 닫는다.
#[test]
fn turn_pool_capable_harnesses_are_claude_codex_opencode_kilo_pi() {
    // H11c-2 C — opencode·kilo·pi 를 켰다. omp 는 D(s148)까지 꺼져 있다.
    for h in AgentHarness::ALL {
        let want = matches!(
            h,
            AgentHarness::ClaudeCode
                | AgentHarness::Codex
                | AgentHarness::Opencode
                | AgentHarness::Kilo
                | AgentHarness::Pi
                | AgentHarness::Grok
        );
        assert_eq!(crate::adapter::turn_pool_capable(h), want, "{h:?}");
    }
}

/// H11c-2 B1·C — 자기 계정 축(`hub_for` 가 고르는 claude 밖 축)은 등록부 `pool_turns` ∧ 어댑터 `pooled` 일 때만이다. C 부터
/// codex·opencode·kilo·pi — omp 는 등록부도 어댑터도 거짓이라 `None`(D s148 몫).
#[test]
fn own_pool_axis_follows_registry_and_adapter() {
    use harkroom_accounts::AccountHarness as A;
    for h in AgentHarness::ALL {
        let got = crate::adapter::own_pool_axis(h);
        let want = match h {
            AgentHarness::Codex => Some(A::Codex),
            AgentHarness::Opencode => Some(A::Opencode),
            AgentHarness::Kilo => Some(A::Kilo),
            AgentHarness::Pi => Some(A::Pi),
            AgentHarness::Grok => Some(A::Grok),
            _ => None,
        };
        assert_eq!(got, want, "{h:?}");
        // 조건 자체가 등록부·어댑터 칸에서 온다 — 하네스 이름 match 가 아니다.
        if let Some(ah) = crate::adapter::account_pool_harness(h) {
            let by_table = ah != A::Claude
                && ah.spec().pool_turns
                && crate::adapter::has_account_pool(h).unwrap_or(false);
            assert_eq!(got.is_some(), by_table, "{h:?}");
            // turn_pool_capable 과 hub_for 는 같은 판정을 쓴다 — claude 밖에서는 자기 축이 있을 때만 풀을 받는다.
            if ah != A::Claude {
                assert_eq!(crate::adapter::turn_pool_capable(h), got.is_some(), "{h:?}");
            }
        }
    }
    // omp 는 등록부도 어댑터도 아직 거짓이다 — D 에서 둘 다 켜야 축이 선다.
    let ah = crate::adapter::account_pool_harness(AgentHarness::Omp).expect("등록부 줄이 있다");
    assert!(!ah.spec().pool_turns);
    assert!(!crate::adapter::has_account_pool(AgentHarness::Omp).unwrap());
}

/// H11c-2 B2 (security s146) — 축 없는 하네스는 claude 축을 빌리지 않는다: `hub_for` 가 `None` 이라 시도 계정이 없고, 인증 실패가
/// claude 계정 폴더에 표식을 세울 자리가 없다. 계정을 돌리는 것(기록 계정 칸·세션 버리기)도 claude·codex 뿐이다.
#[test]
fn harnesses_without_axis_never_borrow_the_claude_axis() {
    use crate::adapter::{AxisOf, axis_of, rotates_accounts};
    use harkroom_accounts::AccountHarness as A;
    for h in AgentHarness::ALL {
        let want = match h {
            AgentHarness::ClaudeCode => AxisOf::Claude,
            AgentHarness::Codex => AxisOf::Own(A::Codex),
            AgentHarness::Opencode => AxisOf::Own(A::Opencode),
            AgentHarness::Kilo => AxisOf::Own(A::Kilo),
            AgentHarness::Pi => AxisOf::Own(A::Pi),
            AgentHarness::Grok => AxisOf::Own(A::Grok),
            _ => AxisOf::None,
        };
        assert_eq!(axis_of(h), want, "{h:?}");
        assert_eq!(rotates_accounts(h), want != AxisOf::None, "{h:?}");
        if h != AgentHarness::ClaudeCode {
            assert_ne!(axis_of(h), AxisOf::Claude, "{h:?}");
        }
    }
}

/// H11c-2 B1·C — 러너가 기동 때 세우는 claude 밖 축은 등록부 `pool_turns` 줄마다다. C 부터 codex·opencode·kilo·pi(등록부 순서).
/// codex 줄은 옛 `codex_from_env` 와 같은 값이다.
#[test]
fn pool_axis_sources_are_registry_pool_turns_rows_without_claude() {
    let env = BTreeMap::from([(
        "HARKROOM_CODEX_ACCOUNTS_DIR".to_string(),
        "/acc-codex".to_string(),
    )]);
    let home = Path::new("/nonexistent-home");
    let got = LaneSource::pool_axis_sources(&env, home, "agent-1");
    let harnesses: Vec<_> = got.iter().map(|s| s.harness).collect();
    {
        use harkroom_accounts::AccountHarness as A;
        assert_eq!(
            harnesses,
            vec![A::Codex, A::Opencode, A::Kilo, A::Pi, A::Grok]
        );
    }
    let old = LaneSource::codex_from_env(&env, home, "agent-1");
    assert_eq!(got[0].root, old.root);
    assert_eq!(got[0].agent_id, old.agent_id);
    assert!(got[0].forced_pool.is_none() && got[0].order.is_none());
}

// ── codex: 로그인 파일이 없는 폴더는 후보가 아니다 ──

fn codex_hub(root: &Path, agent: &str) -> AccountLaneHub {
    let env = BTreeMap::from([(
        harkroom_accounts::AccountHarness::Codex
            .accounts_dir_env()
            .to_string(),
        root.to_string_lossy().into_owned(),
    )]);
    let source = LaneSource::codex_from_env(&env, Path::new("/nonexistent-home"), agent);
    let store = Arc::new(SessionStore::new(root.join("sessions.json")));
    AccountLaneHub::start(source, store, Arc::new(|_l: &str| {})).unwrap()
}

fn codex_accounts_at(root: &Path, pools: &str, accounts: &[(&str, bool)]) {
    for (path, signed_in) in accounts {
        fs::create_dir_all(root.join(path)).unwrap();
        if *signed_in {
            fs::write(root.join(path).join("auth.json"), "{}").unwrap();
        }
    }
    fs::write(root.join("pools.json"), pools).unwrap();
}

fn names(lane: &Lane) -> Vec<String> {
    let mut v: Vec<String> = lane
        .iter()
        .map(|a| a.as_ref().map_or("(기본)".into(), |a| a.name.clone()))
        .collect();
    v.sort();
    v
}

#[test]
fn codex_lane_skips_accounts_without_a_login_file() {
    let root = tmp("codex-signed-out");
    codex_accounts_at(
        &root,
        r#"{"defaultPool":"work"}"#,
        &[("work/a", true), ("work/b", true), ("work/tmp", false)],
    );
    let hub = codex_hub(&root, "agent");
    assert_eq!(names(&hub.lane_for("t", None)), ["a", "b"]);
    assert_eq!(
        names(&hub.lane_for_turn("t", None, Some("work"))),
        ["a", "b"]
    );
    // 로그인하면 다음 읽기에 후보로 들어온다.
    fs::write(root.join("work/tmp/auth.json"), "{}").unwrap();
    assert_eq!(
        names(&hub.lane_for_turn("t", None, Some("work"))),
        ["a", "b", "tmp"]
    );
    let _ = fs::remove_dir_all(&root);
}

/// 하나도 로그인되지 않았으면 거르지 않는다 — 풀 밖의 기본 로그인(`None`)으로 새지 않고, 그 계정의 터미널에서 로그인할 수 있다.
#[test]
fn codex_lane_with_no_login_at_all_keeps_the_pool_accounts() {
    let root = tmp("codex-all-out");
    codex_accounts_at(&root, r#"{"defaultPool":"work"}"#, &[("work/new", false)]);
    let hub = codex_hub(&root, "agent");
    assert_eq!(names(&hub.lane_for("t", None)), ["new"]);
    assert_eq!(names(&hub.lane_for_turn("t", None, Some("work"))), ["new"]);
    let _ = fs::remove_dir_all(&root);
}

/// 풀 사슬 — 앞 풀에 로그인된 계정이 없으면 다음 풀이 대표가 된다.
#[test]
fn codex_chain_moves_on_to_the_pool_that_has_a_login() {
    let root = tmp("codex-chain");
    codex_accounts_at(
        &root,
        r#"{"defaultPool":"one","agents":{"agent":["one","two"]}}"#,
        &[("one/new", false), ("two/a", true)],
    );
    let hub = codex_hub(&root, "agent");
    assert_eq!(names(&hub.lane_for("t", None)), ["a"]);
    assert_eq!(hub.snapshot().pool.as_deref(), Some("two"));
    let _ = fs::remove_dir_all(&root);
}

/// grok 은 연결 하나에 계정 하나다 — 풀에 계정이 더 있어도 축에 싣지 않아 한도 때 넘어갈 곳이 없다.
#[test]
fn grok_axis_has_one_account_and_no_next_pool() {
    let acc = |n: &str| harkroom_accounts::ClaudeAccount {
        name: n.into(),
        config_dir: Path::new("/a").join(n),
        pool: Some("p1".into()),
    };
    let pool = |n: &str| harkroom_accounts::ClaudePoolLane {
        pool: n.into(),
        accounts: vec![acc("a1"), acc("a2")],
    };
    let mut l = harkroom_accounts::ClaudeAccountLane {
        pool: Some("p1".into()),
        accounts: vec![acc("a1"), acc("a2")],
        chain: Some(vec![pool("p1"), pool("p2")]),
    };
    only_first_account(&mut l);
    assert_eq!(l.accounts.len(), 1);
    let chain = l.chain.unwrap();
    assert_eq!((chain.len(), chain[0].accounts.len()), (1, 1));
    assert_eq!(chain[0].pool, "p1");
}
