use std::cell::Cell;
use std::sync::Mutex;

use harkroom_proto::p1::RunnerLinkResponse;
use serde_json::json;

use super::*;
use crate::link::LinkRequest;
use crate::provider_lane::ProviderLaneDeps;
use crate::rest::{HttpReply, TURN_KEYS_END_PATH, TURN_KEYS_PATH, issue_turn_keys};
use crate::turn_launch::{LaunchGuard, LaunchPlan, Launched, launch_guarded};

/// 경로마다 정한 상태로 답하는 링크. 본 경로를 차례로 적는다.
struct Link {
    status: Mutex<BTreeMap<&'static str, u16>>,
    seen: Mutex<Vec<String>>,
}

impl Link {
    fn new(pairs: &[(&'static str, u16)]) -> Self {
        Link {
            status: Mutex::new(pairs.iter().copied().collect()),
            seen: Mutex::new(Vec::new()),
        }
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl RunnerLink for &Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Http { path, .. } = req else {
            panic!("mcp")
        };
        self.seen.lock().unwrap().push(path.clone());
        let status = self
            .status
            .lock()
            .unwrap()
            .get(path.as_str())
            .copied()
            .unwrap_or(0);
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status,
            body: "{}".into(),
        }
    }
}

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// claude lane — 비밀 파일 하나와 그 경로를 돌려주는 마운트.
fn lane(tag: &str, mount_status: u16) -> (ProviderLane, Tmp) {
    let root = std::env::temp_dir().join(format!("hk-launch-io-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("turn-secrets").join("lease-1");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("secret-1");
    std::fs::write(&file, "tok-lane-value-123\n").unwrap();
    let body =
        json!({ "lane": { "baseUrl": "https://gateway.example", "path": file.to_str().unwrap() } })
            .to_string();
    let mut d = ProviderLaneDeps::new(Box::new(move |_| HttpReply {
        status: mount_status,
        body: body.clone(),
    }));
    d.turn_secrets_dir = Some(root.join("turn-secrets"));
    (ProviderLane::new(d), Tmp(root))
}

const ALL: LaunchPlan = LaunchPlan {
    turn_keys: true,
    secrets: true,
    lane_keys: true,
};

fn turn() -> OpenTurn {
    OpenTurn {
        turn_id: "t1".into(),
        cause: Some("m1".into()),
        keys: issue_turn_keys(),
        workspace: None,
        boxed: false,
    }
}

#[test]
fn real_launch_registers_mounts_spawns_and_releases_once() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let (lane, _tmp) = lane("ok", 200);
    let slot = LaneSlot::default();
    let (mounted, ended) = (Cell::new(0), Cell::new(0));
    let mut io = RestLaunch {
        client: &client,
        turn: turn(),
        lane: Some(&lane),
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: Some(Box::new(|| {
            mounted.set(mounted.get() + 1);
            Ok(())
        })),
        spawn: Some(Box::new(|env: LaneEnv| {
            env.get("ANTHROPIC_AUTH_TOKEN").cloned()
        })),
    };
    let mut guard = LaunchGuard::new(RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot.clone(),
        end_lease: Some(Box::new(|| ended.set(ended.get() + 1))),
    });
    let r = launch_guarded(ALL, &mut io, &mut || Ok(()), &mut guard);
    assert_eq!(
        r.launched,
        Launched::Ran(Some("tok-lane-value-123".to_string())),
        "lane env 가 하네스에 간다"
    );
    assert!(r.turn_keys_registered);
    assert_eq!(mounted.get(), 1);
    assert!(guard.finish().is_empty());
    assert_eq!(ended.get(), 1);
    assert!(slot.get().is_none(), "lane env 를 거뒀다");
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
}

/// 열쇠 맡기기가 실패해도(응답만 놓쳤을 수 있다) 턴 끝에 거두기를 보낸다 · 그 뒤 단계는 하지 않는다.
#[test]
fn turn_keys_register_failure_still_ends_keys() {
    let link = Link::new(&[(TURN_KEYS_PATH, 500), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let slot = LaneSlot::default();
    let spawned = Cell::new(false);
    let mut io = RestLaunch {
        client: &client,
        turn: turn(),
        lane: None,
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: None,
        spawn: Some(Box::new(|_| spawned.set(true))),
    };
    let mut guard = LaunchGuard::new(RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: None,
        lane_slot: slot,
        end_lease: None,
    });
    let r = launch_guarded(ALL, &mut io, &mut || Ok(()), &mut guard);
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::TurnKeys));
    assert!(!spawned.get());
    assert!(guard.finish().is_empty());
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
}

/// lane 마운트 실패 사유는 접힌 코드만 — 경로·값이 섞이지 않는다. 받은 것(열쇠·비밀)은 거둔다.
#[test]
fn lane_failure_returns_code_only_and_releases_earlier_steps() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let (lane, tmp) = lane("fail", 0);
    let slot = LaneSlot::default();
    let ended = Cell::new(0);
    let mut io = RestLaunch {
        client: &client,
        turn: turn(),
        lane: Some(&lane),
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: Some(Box::new(|| Ok(()))),
        spawn: Some(Box::new(|_| ())),
    };
    let mut err = None;
    // prepare 를 직접 불러 오류 문자열을 본다.
    assert!(io.prepare(LaunchStep::TurnKeys).is_ok());
    if let Err(e) = io.prepare(LaunchStep::LaneKeys) {
        err = Some(e);
    }
    let e = err.expect("lane 실패");
    assert!(
        !e.contains('/') && !e.contains("tok-lane") && !e.contains(tmp.0.to_str().unwrap()),
        "{e}"
    );
    assert!(
        e.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
        "코드 꼴: {e}"
    );
    assert!(slot.get().is_none());
    let mut rel = RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot,
        end_lease: Some(Box::new(|| ended.set(ended.get() + 1))),
    };
    let failed = crate::turn_launch::release_launch(
        &[
            LaunchStep::TurnKeys,
            LaunchStep::Secrets,
            LaunchStep::LaneKeys,
        ],
        &mut rel,
    );
    assert!(
        failed.is_empty(),
        "받지 못한 lane env 를 거두는 것은 무해: {failed:?}"
    );
    assert_eq!(ended.get(), 1);
}

/// 거두기를 두 번 해도 무해하다 · 열쇠 끝이 실패하면 실패로 센다.
#[test]
fn release_twice_is_harmless_and_end_failure_counts() {
    let link = Link::new(&[(TURN_KEYS_END_PATH, 503)]);
    let client = HarkroomRestClient::new(&link);
    let (lane, _tmp) = lane("twice", 200);
    let slot = LaneSlot::default();
    slot.put(lane.env_for("m1", AgentHarness::ClaudeCode).unwrap());
    let ended = Cell::new(0);
    let mut rel = RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot.clone(),
        end_lease: Some(Box::new(|| ended.set(ended.get() + 1))),
    };
    let all = [
        LaunchStep::TurnKeys,
        LaunchStep::Secrets,
        LaunchStep::LaneKeys,
    ];
    let failed = crate::turn_launch::release_launch(&all, &mut rel);
    assert_eq!(failed, [LaunchStep::TurnKeys]);
    let failed = crate::turn_launch::release_launch(&all, &mut rel);
    assert_eq!(failed, [LaunchStep::TurnKeys]);
    assert_eq!(ended.get(), 1, "비밀 끝은 한 번만");
    assert!(slot.get().is_none());
}

/// lane 을 켰는데 lane 이 없으면 띄우지 않는다(닫히는 쪽).
#[test]
fn lane_step_without_lane_closes() {
    let link = Link::new(&[]);
    let client = HarkroomRestClient::new(&link);
    let mut io: RestLaunch<'_, &Link, ()> = RestLaunch {
        client: &client,
        turn: turn(),
        lane: None,
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: LaneSlot::default(),
        mount_secrets: None,
        spawn: None,
    };
    assert_eq!(
        io.prepare(LaunchStep::LaneKeys),
        Err("lane_off".to_string())
    );
}

/// 오퍼레이터가 키 파일을 임대 디렉터리에 마운트한 **뒤** 검증(`bad_path`)에서 실패한다.
fn lane_mounted_then_bad(tag: &str) -> (ProviderLane, Tmp, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("hk-launch-io-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let lease_dir = root.join("turn-secrets").join("lease-9");
    std::fs::create_dir_all(&lease_dir).unwrap();
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let ld = lease_dir.clone();
    let out = outside.join("k");
    let mut d = ProviderLaneDeps::new(Box::new(move |_| {
        // 마운트: 키 파일을 임대 디렉터리에 둔다(오퍼레이터 몫). 답의 경로는 루트 밖이라 검증에서 떨어진다.
        std::fs::write(ld.join("secret-1"), "tok-mounted-value-9\n").unwrap();
        std::fs::write(&out, "x").unwrap();
        HttpReply {
            status: 200,
            body: json!({ "lane": { "baseUrl": "https://gateway.example", "path": out.to_str().unwrap() } }).to_string(),
        }
    }));
    d.turn_secrets_dir = Some(root.join("turn-secrets"));
    (ProviderLane::new(d), Tmp(root), lease_dir)
}

/// #2017 security 낮음: 마운트 뒤 `bad_path` → 턴 끝에 키 파일이 남지 않는다.
#[test]
fn mount_then_bad_path_leaves_no_key_file() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let (lane, _tmp, lease_dir) = lane_mounted_then_bad("badpath");
    let slot = LaneSlot::default();
    let lane_ends = Cell::new(0);
    let mut io: RestLaunch<'_, &Link, ()> = RestLaunch {
        client: &client,
        turn: turn(),
        lane: Some(&lane),
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: None,
        spawn: Some(Box::new(|_| ())),
    };
    let ld = lease_dir.clone();
    let mut guard = LaunchGuard::new(RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot,
        // 오퍼레이터 `leaseEnded` 와 같이 임대 디렉터리째 지운다.
        end_lease: Some(Box::new(|| {
            lane_ends.set(lane_ends.get() + 1);
            let _ = std::fs::remove_dir_all(&ld);
        })),
    });
    let plan = LaunchPlan {
        turn_keys: true,
        secrets: false,
        lane_keys: true,
    };
    let r = launch_guarded(plan, &mut io, &mut || Ok(()), &mut guard);
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::LaneKeys));
    assert!(lease_dir.join("secret-1").exists(), "마운트는 일어났다");
    assert!(guard.finish().is_empty());
    assert_eq!(lane_ends.get(), 1);
    assert!(
        !lease_dir.join("secret-1").exists(),
        "턴 끝에 키 파일이 남지 않는다"
    );
}

/// #2018 security ⑦: 응답을 놓친 lane(오퍼레이터에 닿지 못함 — 실제로는 마운트됐을 수 있다)도 턴 끝에 임대를 끝낸다.
#[test]
fn lost_reply_lane_still_ends_lease_once() {
    let link = Link::new(&[]);
    let client = HarkroomRestClient::new(&link);
    let (lane, _tmp) = lane("lostreply", 0);
    let slot = LaneSlot::default();
    let lease_ends = Cell::new(0);
    let mut io: RestLaunch<'_, &Link, ()> = RestLaunch {
        client: &client,
        turn: turn(),
        lane: Some(&lane),
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: None,
        spawn: None,
    };
    assert_eq!(
        io.prepare(LaunchStep::LaneKeys),
        Err("operator_unreachable".to_string())
    );
    let mut rel = RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot,
        end_lease: Some(Box::new(|| lease_ends.set(lease_ends.get() + 1))),
    };
    assert!(rel.release(LaunchStep::LaneKeys).is_ok());
    assert!(rel.release(LaunchStep::LaneKeys).is_ok());
    assert_eq!(lease_ends.get(), 1);
}

/// 비밀·lane 둘 다 시도해도 임대 끝내기는 한 번 · 둘 다 안 했으면 부르지 않는다.
#[test]
fn lease_end_once_for_secrets_and_lane_and_never_without_them() {
    let link = Link::new(&[(TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let n = Cell::new(0);
    let mut rel: RestRelease<'_, &Link> = RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: None,
        lane_slot: LaneSlot::default(),
        end_lease: Some(Box::new(|| n.set(n.get() + 1))),
    };
    let failed = crate::turn_launch::release_launch(
        &[
            LaunchStep::TurnKeys,
            LaunchStep::Secrets,
            LaunchStep::LaneKeys,
        ],
        &mut rel,
    );
    assert!(failed.is_empty());
    assert_eq!(n.get(), 1);
    let m = Cell::new(0);
    let mut rel: RestRelease<'_, &Link> = RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: None,
        lane_slot: LaneSlot::default(),
        end_lease: Some(Box::new(|| m.set(m.get() + 1))),
    };
    crate::turn_launch::release_launch(&[LaunchStep::TurnKeys], &mut rel);
    assert_eq!(m.get(), 0, "열쇠만 맡긴 턴은 임대를 건드리지 않는다");
}

/// #2018 security ⑦ 시험: lane 성공·비밀 단계 없음 → 턴 끝에 임대 디렉터리가 없다.
#[test]
fn lane_ok_without_secrets_step_leaves_no_lease_dir() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let root = std::env::temp_dir().join(format!("hk-launch-io-laneok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _tmp = Tmp(root.clone());
    let lease_dir = root.join("turn-secrets").join("lease-7");
    std::fs::create_dir_all(&lease_dir).unwrap();
    let ld = lease_dir.clone();
    let mut d = ProviderLaneDeps::new(Box::new(move |_| {
        // 오퍼레이터 마운트 — 임대 디렉터리에 키 파일.
        let f = ld.join("secret-1");
        std::fs::write(&f, "tok-lane-ok-7\n").unwrap();
        HttpReply {
            status: 200,
            body: json!({ "lane": { "baseUrl": "https://gateway.example", "path": f.to_str().unwrap() } }).to_string(),
        }
    }));
    d.turn_secrets_dir = Some(root.join("turn-secrets"));
    let lane = ProviderLane::new(d);
    let slot = LaneSlot::default();
    let mut io = RestLaunch {
        client: &client,
        turn: turn(),
        lane: Some(&lane),
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        lane_slot: slot.clone(),
        mount_secrets: None,
        spawn: Some(Box::new(|env: LaneEnv| {
            env.contains_key("ANTHROPIC_AUTH_TOKEN")
        })),
    };
    let ld = lease_dir.clone();
    let mut guard = LaunchGuard::new(RestRelease {
        client: &client,
        turn_id: "t1".into(),
        lane: Some(&lane),
        lane_slot: slot,
        end_lease: Some(Box::new(move || {
            let _ = std::fs::remove_dir_all(&ld);
        })),
    });
    let plan = LaunchPlan {
        turn_keys: true,
        secrets: false,
        lane_keys: true,
    };
    let r = launch_guarded(plan, &mut io, &mut || Ok(()), &mut guard);
    assert_eq!(r.launched, Launched::Ran(true));
    assert!(lease_dir.join("secret-1").exists());
    assert!(guard.finish().is_empty());
    assert!(!lease_dir.exists(), "턴 끝에 임대 디렉터리가 없다");
}

/// #2018 security ⑧: 비밀 마운트 오류 문구는 코드·경로뿐이다.
#[test]
fn secret_mount_error_carries_code_and_path_only() {
    let e = SecretMountError {
        code: "mount_failed",
        path: Some("/r/turn-secrets/lease-1".into()),
    };
    assert_eq!(e.to_string(), "mount_failed (/r/turn-secrets/lease-1)");
    assert_eq!(
        SecretMountError {
            code: "no_lease",
            path: None
        }
        .to_string(),
        "no_lease"
    );
}

#[test]
fn after_mount_classifies_codes() {
    use crate::provider_lane::{LaneFileError, ProviderLaneError};
    for c in ["lane_unset", "bad_base_url", "bad_path", "bad_value"] {
        assert!(
            LaneFileError::Lane(ProviderLaneError::new(c)).after_mount(),
            "{c}"
        );
    }
    for c in [
        "harness_unsupported",
        "no_turn_secrets_dir",
        "harness_login_present",
        "operator_unreachable",
        "no_lease",
    ] {
        assert!(
            !LaneFileError::Lane(ProviderLaneError::new(c)).after_mount(),
            "{c}"
        );
    }
}
