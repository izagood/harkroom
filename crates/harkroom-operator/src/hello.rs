//! 서버 링크 hello 조립 — TS `community.ts` 의 `hello: () => ({...})`·`announceOf`(communities.ts)·`readLoginPath`(loginPath.ts).
//!
//! hello 는 연결·재연결마다 새로 만든다 — 그 사이 러너가 바뀌었거나 사람이 하네스를 설치·로그인했을 수 있고,
//! 그 사실이 다음 hello 에 실려야 서버의 배정이 통한다.
//!
//! `runners` 에는 표의 러너와 **회수 중(물러나는) 러너**가 함께 실린다([`announce_of`]). 끝났는지 확인하지 못한 러너는
//! `unconfirmedRunners` 에 따로 실린다([`unconfirmed_of`]) — 서버는 두 목록 모두에 없는 러너만 끝난 것으로 읽는다.
//! `sessions` 는 러너 링크 다중화기가 아는 세션이고, harness 별 `models` 는 `harness_models.rs` 가 재고 serve.rs 가 싣는다.

#[cfg(not(windows))]
use std::io::Read;
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(not(windows))]
use std::time::Instant;

use harkroom_proto::p2::{OperatorToServerFrame, ProtocolOne, RunnerAnnounce};
use serde_json::{Map, Value, json};

use crate::runners::{RunnerTable, pid_alive};

/// TS `announceOf` — 살아 있는 표의 러너(`kill(pid,0)`, 시작 순) 뒤에 회수 중이고 살아 있는 앞 세대(`retiringRunners`).
/// 회수 중 러너도 우리 러너로 알려야 서버가 그 러너의 프레임을 받아 진행 중 턴을 끝내게 한다(TS #838).
pub fn announce_of(table: &RunnerTable) -> Vec<RunnerAnnounce> {
    let mut out: Vec<RunnerAnnounce> = table
        .records()
        .into_iter()
        .filter(|r| pid_alive(r.pid))
        .map(|r| RunnerAnnounce {
            agent_id: r.agent_id,
            runner_id: r.incarnation_id,
            pid: i64::from(r.pid),
        })
        .collect();
    out.extend(
        table
            .retiring_runners()
            .into_iter()
            .map(|(agent_id, pid, runner_id)| RunnerAnnounce {
                agent_id,
                runner_id,
                pid: i64::from(pid),
            }),
    );
    out
}

/// 끝났는지 확인하지 못한 러너들 — [`announce_of`] **뒤에** 부른다(표에서 이쪽으로 옮겨 온 러너를 놓치지 않는다). 없으면 None.
pub fn unconfirmed_of(table: &RunnerTable) -> Option<Vec<RunnerAnnounce>> {
    let out: Vec<RunnerAnnounce> = table
        .unconfirmed_runners()
        .into_iter()
        .map(|(agent_id, pid, runner_id)| RunnerAnnounce {
            agent_id,
            runner_id,
            pid: i64::from(pid),
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// `capabilities` — `{ agentIds, harnesses }`. agentIds 는 **이 커뮤니티의** 로컬 에이전트 키다(다른 커뮤니티 것을 싣지 않는다).
pub fn capabilities(agent_ids: &[String], harnesses: Map<String, Value>) -> Value {
    json!({ "agentIds": agent_ids, "harnesses": Value::Object(harnesses) })
}

/// 기기 표지(H1) — 이 오퍼레이터가 어떤 기기에 어떤 꼴로 깔려 있는지. 서버는 적어 두기만 한다(일 배정은 그대로).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceLabels {
    /// `macos`·`linux` …(`std::env::consts::OS`).
    pub platform: Option<String>,
    /// `aarch64`·`x86_64` …(`std::env::consts::ARCH`).
    pub arch: Option<String>,
    /// `app`(데스크톱 앱 번들) · `bundle`(릴리스 묶음) · `dev`(그 밖).
    pub install_kind: Option<String>,
    /// 업데이트 채널 — 띄운 쪽이 `--update-channel` 로 알려 줄 때만 싣는다(모르면 비운다).
    pub update_channel: Option<String>,
}

/// 표지 값 하나의 모양 — 소문자·숫자·`_`·`.`·`-` 1~32자. 서버도 같은 모양만 받는다(아니면 그 칸만 버린다).
pub fn label_ok(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// 설치 꼴 — 실행 파일이 앱 번들 안이면 `app`, 릴리스가 판을 구웠으면 `bundle`, 아니면 `dev`.
pub fn install_kind_of(exe: &str, app_launched: bool, release_build: bool) -> &'static str {
    if app_launched || exe.contains(".app/Contents/MacOS/") {
        "app"
    } else if release_build {
        "bundle"
    } else {
        "dev"
    }
}

/// 이 프로세스의 표지. `update_channel` 은 모양이 틀리면 싣지 않는다.
pub fn device_labels(app_launched: bool, update_channel: Option<&str>) -> DeviceLabels {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    DeviceLabels {
        platform: Some(std::env::consts::OS.to_string()),
        arch: Some(std::env::consts::ARCH.to_string()),
        install_kind: Some(
            install_kind_of(
                &exe,
                app_launched,
                option_env!("HARKROOM_BUILD_VERSION").is_some(),
            )
            .to_string(),
        ),
        update_channel: update_channel
            .map(str::to_ascii_lowercase)
            .filter(|c| label_ok(c)),
    }
}

/// 서버에 알리는 판(hello 의 `version`·러너에 심는 `AGENT_VERSION`) — 띄운 쪽이 준 판(`--app-version`)이 먼저고, 없으면
/// 릴리스가 구운 판이다. 묶음(Linux tarball)은 `--app-version` 없이 뜨므로 구운 판이 없으면 서버가 이 기기의 판을 모른다.
/// 둘 다 없으면(개발 빌드) 싣지 않는다 — 거짓 판보다 「모른다」가 낫다.
pub fn shown_version(app_version: Option<&str>, baked: Option<&str>) -> Option<String> {
    [app_version, baked]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|v| !v.is_empty())
        .map(str::to_string)
}

pub fn build_hello(
    capabilities: Value,
    runners: Vec<RunnerAnnounce>,
    sessions: Vec<Value>,
    version: Option<&str>,
) -> OperatorToServerFrame {
    build_hello_labeled(
        capabilities,
        runners,
        sessions,
        version,
        &DeviceLabels::default(),
    )
}

/// [`build_hello`] + 기기 표지(H1).
pub fn build_hello_labeled(
    capabilities: Value,
    runners: Vec<RunnerAnnounce>,
    sessions: Vec<Value>,
    version: Option<&str>,
    labels: &DeviceLabels,
) -> OperatorToServerFrame {
    OperatorToServerFrame::Hello {
        protocol: ProtocolOne,
        capabilities,
        runners,
        sessions,
        version: version.filter(|v| !v.is_empty()).map(str::to_string),
        platform: labels.platform.clone(),
        arch: labels.arch.clone(),
        install_kind: labels.install_kind.clone(),
        update_channel: labels.update_channel.clone(),
        // E2a — `wake` 프레임을 받을 줄 안다(받아 적고 `wake.ack` 만 답한다).
        wake_frames: Some(true),
        // I2b — 잡기 프레임을 보낼 줄 안다(실제로 보내는지는 서버 스위치와 그 에이전트의 `runnerPool` 이 정한다).
        work_claim: Some(true),
        work_nudge: Some(true),
        // 풀 에이전트 목록은 배정을 아는 쪽(serve)이 채운다 — 여기서는 비운다.
        pool_agents: None,
        // 계정 풀 이름도 기기 설정을 읽는 쪽(serve)이 채운다.
        account_pools: None,
        account_pool_sizes: None,
        account_pools_complete: None,
        account_pools_removed: None,
        // 러너 표를 아는 쪽(serve)이 채운다.
        unconfirmed_runners: None,
        // C1b — 이 판의 러너는 claude·codex 풀 계정을 턴마다 바꿔 돌린다. 플래그를 켠 기기는 serve 가 나머지까지 채운다.
        pool_harnesses: Some(pool_turn_harnesses(false).map(str::to_string).collect()),
    }
}

/// 러너가 턴마다 풀 계정을 바꿔 돌릴 줄 아는 하네스 — **서버 하네스 이름**(C1b). hello `poolHarnesses` 로 싣는다.
/// H11a — 하네스 등록부(`harkroom_accounts::HARNESS_REGISTRY`)의 러너 id 가운데 `pool_turns` 인 줄만(H11c — 러너 연결 전의
/// 줄은 싣지 않는다. 서버는 여기 없는 하네스의 풀 보고·풀 자격을 세우지 않는다).
/// 지금 안 쓰는 하네스는 플래그(`extra_on`)가 켜졌을 때만 싣는다.
pub fn pool_turn_harnesses(extra_on: bool) -> impl Iterator<Item = &'static str> {
    harkroom_accounts::HARNESS_REGISTRY
        .iter()
        .filter(move |r| r.pool_turns && harkroom_accounts::harness_open(r.runner_id, extra_on))
        .map(|r| r.runner_id)
}

/// 풀 이름을 올리는 하네스 — **서버 하네스 이름**이다. 등록부와 같다(계정 저장 하네스로는 등록부로만 잇는다).
pub fn pool_report_harnesses(extra_on: bool) -> impl Iterator<Item = &'static str> {
    pool_turn_harnesses(extra_on)
}

/// hello 의 `accountPools`(CR4) — 하네스마다 이 기기가 지금 쓸 수 있는 풀 **이름만**. 풀이 없는 하네스는 빈 목록으로 싣는다.
/// 이름은 `harkroom_accounts::known_pool_names` 가 고른 것뿐이다(문지기가 받는 이름과 같다). 로그에 적지 않는다.
pub fn account_pools(
    get: &dyn Fn(&str) -> Option<String>,
    home: &std::path::Path,
    extra_on: bool,
) -> std::collections::BTreeMap<String, Vec<String>> {
    pool_report(get, home, extra_on).0
}

/// 이 연결에서 마지막으로 올린 풀 이름(CR4). 붙을 때(hello) 새로 채우고, 붙어 있는 동안 바뀌면 다시 올린다.
pub type AccountPools = std::collections::BTreeMap<String, Vec<String>>;

/// 올리는 것 한 벌 — 풀 이름(CR4), 풀마다의 크기(X2, 계정 수·로그인 흔적 있는 계정 수), 끝까지 읽은 하네스, 사람이 지운 풀
/// 이름. 크기의 이름은 이름 목록과 같다.
pub type PoolReport = (
    AccountPools,
    harkroom_proto::p2::AccountPoolSizes,
    Vec<String>,
    AccountPools,
);

/// [`account_pools`] 에 풀마다의 크기를 붙여 한 번에 읽는다(X2). 계정 이름·경로는 싣지 않는다. 로그에 적지 않는다.
pub fn pool_report(
    get: &dyn Fn(&str) -> Option<String>,
    home: &std::path::Path,
    extra_on: bool,
) -> PoolReport {
    let mut names = AccountPools::new();
    let mut sizes = harkroom_proto::p2::AccountPoolSizes::new();
    let mut complete = Vec::new();
    let mut removed = AccountPools::new();
    for h in pool_report_harnesses(extra_on) {
        let Some(harness) = harkroom_accounts::account_harness_of_server(h) else {
            continue;
        };
        let scan = harkroom_accounts::scan_pools(harness, get, home);
        if scan.complete {
            complete.push((*h).to_string());
        }
        let found = scan.pools;
        let gone = harkroom_accounts::removed_pools(harness, get, home);
        if !gone.is_empty() {
            removed.insert((*h).to_string(), gone);
        }
        names.insert(
            (*h).to_string(),
            found.iter().map(|(n, _)| n.clone()).collect(),
        );
        sizes.insert(
            (*h).to_string(),
            found
                .into_iter()
                .map(|(n, s)| {
                    (
                        n,
                        harkroom_proto::p2::AccountPoolSize {
                            accounts: s.accounts,
                            usable: s.usable,
                        },
                    )
                })
                .collect(),
        );
    }
    (names, sizes, complete, removed)
}

/// 붙어 있는 동안 다시 올릴 프레임 — `last` 는 이 연결에서 마지막으로 올린 값(hello 포함)이다. `None` 이면 아직 hello 를
/// 보내지 않은 것이므로 hello 에 맡긴다. 같으면 보내지 않는다. 다르면(이름·크기·끝까지 읽음 어느 것이든) `last` 를 바꾸고 `account.pools` 프레임을 낸다.
pub fn pools_rereport(
    last: &mut Option<PoolReport>,
    now: PoolReport,
) -> Option<OperatorToServerFrame> {
    let prev = last.as_mut()?;
    if *prev == now {
        return None;
    }
    *prev = now.clone();
    Some(OperatorToServerFrame::AccountPools {
        account_pools: now.0,
        account_pool_sizes: Some(now.1),
        account_pools_complete: Some(now.2),
        account_pools_removed: Some(now.3).filter(|r| !r.is_empty()),
    })
}

/// `echo "$PATH"` 출력에서 PATH 를 고른다 — 로그인 셸이 앞에 무엇을 찍든 마지막 줄이고, `/` 가 없으면 PATH 가 아니다.
pub fn parse_login_path(stdout: &str) -> Option<String> {
    let line = stdout.trim().lines().last().unwrap_or("").trim();
    line.contains('/').then(|| line.to_string())
}

/// Windows 에는 로그인 셸이 없다 — 이 프로세스의 PATH(로그온 때 사용자·시스템 PATH 를 합친 값)를 그대로 쓴다.
/// 앱을 띄운 뒤 설치한 하네스는 오퍼레이터를 다시 띄워야 보인다(Explorer 가 물려준 PATH 가 그때 것이다).
#[cfg(windows)]
pub fn read_login_path(_shell: Option<&str>, _timeout: Duration) -> Option<String> {
    std::env::var("PATH").ok().filter(|p| !p.trim().is_empty())
}

/// TS `readLoginPath` — `$SHELL -lc 'echo "$PATH"'`(없으면 /bin/sh), 시간 넘기면 죽이고 `None`.
/// launchd 아래서 뜬 오퍼레이터는 로그인 셸 PATH 를 물려받지 않는다 — 이것이 없으면 러너가 `claude` 를 못 찾는다.
#[cfg(not(windows))]
pub fn read_login_path(shell: Option<&str>, timeout: Duration) -> Option<String> {
    let shell = shell.filter(|s| !s.is_empty()).unwrap_or("/bin/sh");
    let mut child = Command::new(shell)
        .args(["-lc", "echo \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                child.stdout.take()?.read_to_string(&mut out).ok()?;
                return parse_login_path(&out);
            }
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn pools_rereport_sends_only_when_changed() {
        use harkroom_proto::p2::AccountPoolSize;
        let pools = |names: &[&str]| -> PoolReport {
            let size = AccountPoolSize {
                accounts: 1,
                usable: 1,
            };
            (
                [(
                    "claude-code".to_string(),
                    names.iter().map(|n| n.to_string()).collect(),
                )]
                .into(),
                [(
                    "claude-code".to_string(),
                    names.iter().map(|n| (n.to_string(), size)).collect(),
                )]
                .into(),
                vec!["claude-code".to_string()],
                AccountPools::new(),
            )
        };
        // hello 전에는 보내지 않는다 — hello 가 싣는다.
        let mut last = None;
        assert_eq!(pools_rereport(&mut last, pools(&["a"])), None);
        assert_eq!(last, None);
        // hello 에 실은 값과 같으면 보내지 않는다.
        let mut last = Some(pools(&["a"]));
        assert_eq!(pools_rereport(&mut last, pools(&["a"])), None);
        // 바뀌면 한 번 보내고, 같은 값은 다시 보내지 않는다.
        let (n, z, c, _) = pools(&["a", "b"]);
        assert_eq!(
            pools_rereport(&mut last, pools(&["a", "b"])),
            Some(OperatorToServerFrame::AccountPools {
                account_pools: n,
                account_pool_sizes: Some(z),
                account_pools_complete: Some(c),
                account_pools_removed: None,
            })
        );
        assert_eq!(last, Some(pools(&["a", "b"])));
        assert_eq!(pools_rereport(&mut last, pools(&["a", "b"])), None);
        // 줄어도 바뀐 것이다.
        assert!(pools_rereport(&mut last, pools(&[])).is_some());
        // 이름이 같아도 크기가 바뀌면(로그인이 끊김 등) 다시 올린다.
        let mut last = Some(pools(&["a"]));
        let mut fewer = pools(&["a"]);
        fewer
            .1
            .get_mut("claude-code")
            .unwrap()
            .get_mut("a")
            .unwrap()
            .usable = 0;
        assert!(pools_rereport(&mut last, fewer).is_some());
        // 사람이 지운 풀이 생기면 그 이름을 싣는다.
        let mut last = Some(pools(&[]));
        let mut gone = pools(&[]);
        gone.3.insert("claude-code".into(), vec!["a".into()]);
        let sent = serde_json::to_value(pools_rereport(&mut last, gone).unwrap()).unwrap();
        assert_eq!(sent["accountPoolsRemoved"], json!({ "claude-code": ["a"] }));
    }
    use super::*;
    use std::sync::Arc;

    #[test]
    fn account_pools_are_absent_until_filled_and_carry_names_only() {
        let v = serde_json::to_value(build_hello(json!({}), vec![], vec![], None)).unwrap();
        assert!(v.get("accountPools").is_none());
        let home = std::env::temp_dir().join(format!("hk-hello-pools-{}", std::process::id()));
        let root = home.join("accts");
        std::fs::create_dir_all(root.join("team/acct-a")).unwrap();
        std::fs::write(root.join("pools.json"), "{}").unwrap();
        let dir = root.to_string_lossy().into_owned();
        let get = move |k: &str| (k == "HARKROOM_CLAUDE_ACCOUNTS_DIR").then(|| dir.clone());
        assert_eq!(
            serde_json::to_value(account_pools(&get, &home, false)).unwrap(),
            json!({"claude-code": ["team"], "codex": []}),
            "플래그가 꺼져 있으면 안 쓰는 하네스의 칸이 없다"
        );
        let pools = account_pools(&get, &home, true);
        // 하네스 칸은 서버 하네스 이름이고, 풀이 없는 하네스는 빈 목록이다. 계정 이름은 실리지 않는다.
        assert_eq!(
            serde_json::to_value(&pools).unwrap(),
            json!({"claude-code": ["team"], "codex": [], "opencode": [], "kilo": [], "pi": []})
        );
        // 크기(X2): 계정 하나, 로그인 흔적이 없으니 쓸 수 있는 계정 0 — 흔적을 두면 1.
        let (names, sizes, _, removed) = pool_report(&get, &home, true);
        assert_eq!(names, pools);
        assert!(removed.is_empty());
        assert_eq!(
            serde_json::to_value(&sizes).unwrap(),
            json!({"claude-code": {"team": {"accounts": 1, "usable": 0}}, "codex": {}, "opencode": {}, "kilo": {}, "pi": {}})
        );
        std::fs::write(
            root.join("team/acct-a/.claude.json"),
            r#"{"oauthAccount":{"emailAddress":"x"}}"#,
        )
        .unwrap();
        let (_, sizes, ..) = pool_report(&get, &home, true);
        assert_eq!(sizes["claude-code"]["team"].usable, 1);
        let mut hello = build_hello(json!({}), vec![], vec![], None);
        if let OperatorToServerFrame::Hello {
            account_pools,
            account_pool_sizes,
            ..
        } = &mut hello
        {
            *account_pools = Some(pools);
            *account_pool_sizes = Some(Box::new(sizes));
        }
        let v = serde_json::to_value(hello).unwrap();
        assert_eq!(v["accountPools"]["claude-code"], json!(["team"]));
        assert_eq!(v["accountPoolSizes"]["claude-code"]["team"]["accounts"], 1);
        assert!(!v.to_string().contains("acct-a"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn pool_agents_are_absent_until_filled_and_parked_frame_shape() {
        let v = serde_json::to_value(build_hello(json!({}), vec![], vec![], None)).unwrap();
        assert!(v.get("poolAgents").is_none());
        let parked = serde_json::to_value(OperatorToServerFrame::RunnerParked {
            agent_id: "a1".into(),
        })
        .unwrap();
        assert_eq!(parked, json!({"type": "runner.parked", "agentId": "a1"}));
    }

    #[test]
    fn hello_says_which_harnesses_rotate_pool_accounts() {
        // C1b — 서버(C2)가 codex 풀 줄을 이 기기에 「있음」으로 칠지 가르는 칸. opencode·kilo·pi 는 플래그를 켠 기기만 싣는다(omp 는 아직 풀 턴이 없다).
        let v = serde_json::to_value(build_hello(json!({}), vec![], vec![], None)).unwrap();
        assert_eq!(v["poolHarnesses"], json!(["claude-code", "codex"]));
        assert_eq!(
            pool_turn_harnesses(true).collect::<Vec<_>>(),
            ["claude-code", "codex", "opencode", "kilo", "pi"]
        );
    }

    #[test]
    fn device_labels_ride_hello_and_absent_ones_are_omitted() {
        let labels = DeviceLabels {
            platform: Some("linux".into()),
            arch: Some("x86_64".into()),
            install_kind: Some("bundle".into()),
            update_channel: None,
        };
        let v = serde_json::to_value(build_hello_labeled(
            capabilities(&[], Map::new()),
            vec![],
            vec![],
            Some("0.5.38"),
            &labels,
        ))
        .unwrap();
        assert_eq!(v["platform"], "linux");
        assert_eq!(v["arch"], "x86_64");
        assert_eq!(v["installKind"], "bundle");
        assert!(v.get("updateChannel").is_none());
        // 표지 없는 hello 는 예전 모양 그대로다.
        let old = serde_json::to_value(build_hello(
            capabilities(&[], Map::new()),
            vec![],
            vec![],
            None,
        ))
        .unwrap();
        for k in ["platform", "arch", "installKind", "updateChannel"] {
            assert!(old.get(k).is_none(), "{k}");
        }
    }

    #[test]
    fn install_kind_and_label_shape() {
        assert_eq!(
            install_kind_of("/Applications/X.app/Contents/MacOS/op", false, true),
            "app"
        );
        assert_eq!(install_kind_of("/home/u/.local/bin/op", true, false), "app");
        assert_eq!(
            install_kind_of("/home/u/.local/bin/op", false, true),
            "bundle"
        );
        assert_eq!(install_kind_of("/src/target/debug/op", false, false), "dev");
        assert!(label_ok("stable") && label_ok("x86_64") && label_ok("a-b.c"));
        assert!(
            !label_ok("") && !label_ok("Stable") && !label_ok("a b") && !label_ok(&"a".repeat(33))
        );
        let l = device_labels(false, Some("Stable"));
        assert_eq!(l.update_channel.as_deref(), Some("stable"));
        assert_eq!(
            device_labels(false, Some("bad channel")).update_channel,
            None
        );
        assert!(
            l.platform.as_deref().is_some_and(label_ok) && l.arch.as_deref().is_some_and(label_ok)
        );
    }

    #[test]
    fn login_path_takes_last_line_with_slash() {
        assert_eq!(
            parse_login_path("welcome banner\n/opt/homebrew/bin:/usr/bin\n").as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(parse_login_path("no path here\n"), None);
        assert_eq!(parse_login_path(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn login_path_reads_real_shell_and_times_out() {
        let p = read_login_path(Some("/bin/sh"), Duration::from_secs(5)).expect("sh 의 PATH");
        assert!(p.contains('/'));
        assert_eq!(
            read_login_path(Some("/nonexistent/shell"), Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn shown_version_falls_back_to_the_baked_release() {
        // 앱이 띄우면 앱이 준 판이 이긴다.
        assert_eq!(
            shown_version(Some("0.5.10"), Some("0.5.9")).as_deref(),
            Some("0.5.10")
        );
        // 묶음은 `--app-version` 없이 뜬다 — 구운 판을 싣는다(전에는 hello 에 판이 없었다).
        assert_eq!(shown_version(None, Some("0.5.9")).as_deref(), Some("0.5.9"));
        assert_eq!(
            shown_version(Some("  "), Some("0.5.9")).as_deref(),
            Some("0.5.9")
        );
        // 개발 빌드 — 모른다.
        assert_eq!(shown_version(None, None), None);
        assert_eq!(shown_version(Some(""), Some("")), None);
        // 그 판이 그대로 hello 에 실린다.
        let v = serde_json::to_value(build_hello(
            json!({}),
            vec![],
            vec![],
            shown_version(None, Some("0.5.9")).as_deref(),
        ))
        .unwrap();
        assert_eq!(v["version"], "0.5.9");
    }

    #[test]
    fn hello_matches_ts_shape() {
        let mut h = Map::new();
        h.insert(
            "claude".into(),
            json!({"installed": true, "loggedIn": false}),
        );
        let frame = build_hello(
            capabilities(&["a1".into()], h),
            vec![RunnerAnnounce {
                agent_id: "a1".into(),
                runner_id: "r1".into(),
                pid: 42,
            }],
            vec![],
            Some("0.4.473"),
        );
        let v = serde_json::to_value(&frame).unwrap();
        assert_eq!(
            v,
            json!({
                "type": "hello", "protocol": 1,
                "capabilities": {"agentIds": ["a1"], "harnesses": {"claude": {"installed": true, "loggedIn": false}}},
                "runners": [{"agentId": "a1", "runnerId": "r1", "pid": 42}],
                "sessions": [], "version": "0.4.473",
                // E2a — `wake` 프레임을 받을 줄 안다고 밝힌다.
                "wakeFrames": true,
                "workClaim": true,
                "workNudge": true,
                // C1b·H11c-2 C — 턴마다 풀 계정을 바꿔 돌리는 하네스.
                "poolHarnesses": ["claude-code", "codex"]
            })
        );
        let no_ver =
            serde_json::to_value(build_hello(json!({}), vec![], vec![], Some(""))).unwrap();
        assert!(
            no_ver.get("version").is_none(),
            "빈 version 은 싣지 않는다(TS `...(deps.version ? …)`)"
        );
    }

    #[test]
    fn announce_skips_dead_runners() {
        let table = RunnerTable::new(None, Arc::new(|_| {}));
        assert!(announce_of(&table).is_empty());
    }
}
