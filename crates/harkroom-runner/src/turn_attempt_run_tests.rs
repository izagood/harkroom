use std::fs;
use std::sync::Mutex;

use harkroom_proto::p1::RunnerLinkResponse;
use serde_json::{Value, json};

use super::*;
use crate::link::LinkRequest;
use crate::mention_target::build_mention_target;
use crate::pty_turn::TurnResult;
use crate::rest::{TURN_KEYS_END_PATH, TURN_KEYS_PATH};

type Log = Arc<Mutex<Vec<String>>>;

fn push(log: &Log, s: String) {
    log.lock().unwrap().push(s);
}

/// 서버 길 — 열쇠 맡기기·거두기를 턴 id 와 함께 적는다. 둘째 칸이 서 있으면 첫 맡기기 하나를 거절한다.
/// 셋째 칸은 서버 MCP 물음의 답.
struct Link(Log, std::sync::atomic::AtomicBool, Mutex<String>);

fn link_of(log: Log) -> Link {
    Link(
        log,
        std::sync::atomic::AtomicBool::new(false),
        Mutex::new("{}".into()),
    )
}

impl RunnerLink for &Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Http { path, body, .. } = req else {
            panic!("mcp")
        };
        if path == crate::rest::TURN_MCP_PATH {
            return RunnerLinkResponse::HttpResponse {
                id: "x".into(),
                status: 200,
                body: self.2.lock().unwrap().clone(),
            };
        }
        let turn: Value = serde_json::from_str(body.as_deref().unwrap_or("{}")).unwrap();
        let id = turn["turnId"].as_str().unwrap_or("?").to_string();
        let tag = match path.as_str() {
            TURN_KEYS_PATH => "keys",
            TURN_KEYS_END_PATH => "keys_end",
            "/agent/activity" => "activity",
            _ => "other",
        };
        if tag == "keys" {
            assert_eq!(turn["workspace"], "/w/k", "맡길 때마다 작업 폴더를 싣는다");
        }
        if tag == "activity" {
            // 토큰을 실은 보고면 시도 id 와 출력 수도 적는다.
            let t = &turn["tokens"];
            push(
                &self.0,
                match t["attemptId"].as_str() {
                    Some(a) => format!("{tag} {a} {} {}", t["turnLeaseId"], t["output"]),
                    None => tag.to_string(),
                },
            );
        } else {
            push(&self.0, format!("{tag} {id}"));
        }
        let refuse = tag == "keys" && self.1.swap(false, std::sync::atomic::Ordering::SeqCst);
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status: if refuse { 500 } else { 200 },
            body: "{}".into(),
        }
    }
}

/// 임대 끝 — 오퍼레이터처럼 임대 디렉터리를 지운다.
struct Notice {
    log: Log,
    lease: PathBuf,
}

impl LeaseNotice for Notice {
    fn lease_ended(&self, cause: &str) {
        push(&self.log, format!("lease_ended {cause}"));
        let _ = fs::remove_dir_all(&self.lease);
    }
}

/// 시도마다 본 것.
#[derive(Default)]
struct Seen {
    /// 띄울 때 읽은 턴 MCP 설정.
    mcp_text: String,
    turn_id: String,
    keys: Option<(String, String)>,
    mcp_path: PathBuf,
    /// 이 시도를 준비할 때 앞 시도의 턴 설정 파일이 이미 지워졌나.
    prev_file_gone: Option<bool>,
}

struct Parts {
    log: Log,
    lease: PathBuf,
    secrets: bool,
    /// 시도마다 하네스 종료 코드(앞에서부터).
    exits: Vec<i32>,
    bound: Option<Arc<LiveTurn>>,
    lives: Vec<Arc<LiveTurn>>,
    seen: Vec<Seen>,
    needles_had_secret: Vec<bool>,
    /// 마지막 시도의 가림 목록.
    needles: Vec<String>,
    /// 띄우기 도중 패닉한다.
    panic_spawn: bool,
    /// 띄울 때 받은 lane env 표지.
    lane_envs: Vec<Option<String>>,
    /// 걸자마자 사람이 [중단] 한다.
    cancel_on_bind: bool,
    /// 듣기를 놓는 순간 중계 세션에 입력을 넣어 본다(그때 입력 통로가 이미 놓였나).
    probe_on_unbind: Option<(Arc<RelaySessions>, String)>,
    /// 중계 세션이 있으면 띄울 때 이 PTY 를 잇는다.
    pty: Option<Arc<RelayPty>>,
    /// 띄울 때 받은 감시용 가림 목록에 마운트한 비밀·PAT 가 있었나.
    spawn_notice: Vec<bool>,
    /// lane 판정 재료(없으면 lane 턴은 `lane_setup` 으로 접힌다).
    lane_pre: Option<LanePre>,
    /// 읽기 전용 목록을 하네스에게 묻는 시도인가(pi 읽기 전용).
    readonly_query: bool,
    /// 물을 때 받은 다리 열쇠.
    queried_bridge: Vec<String>,
    /// 정한 목록의 묻기 결과(`None` = 못 물음).
    readonly_set: Vec<Option<BTreeMap<String, Vec<String>>>>,
    /// 있으면 이 claude 설정 폴더의 세션 `sid` 를 쓰고, 띄울 때마다 응답 한 줄을 그 기록에 남긴다.
    record: Option<PathBuf>,
}

const SECRET: &str = "sk-live-rrrrrrrrrrrrrrrrrrrrrrrrrr";

impl AttemptParts for Parts {
    fn lane_notice(&mut self, _t: &MentionTarget, body: &str) {
        push(&self.log, format!("lane_notice {body}"));
    }

    fn bind_live(&mut self, live: Option<Arc<LiveTurn>>) {
        push(
            &self.log,
            if live.is_some() { "bind" } else { "unbind" }.into(),
        );
        if live.is_none()
            && let Some((relay, sid)) = &self.probe_on_unbind
        {
            push(&self.log, "probe".into());
            relay_input(relay, sid, b"probe");
        }
        if let Some(l) = &live {
            self.lives.push(Arc::clone(l));
            if self.cancel_on_bind {
                l.cancel("human-1");
            }
        }
        self.bound = live;
    }

    #[allow(clippy::result_large_err)]
    fn prepare(
        &mut self,
        _t: &MentionTarget,
        account: Option<&ClaudeAccount>,
        _last: bool,
        turn_id: &str,
    ) -> Result<AttemptPrep, AttemptError> {
        push(
            &self.log,
            format!(
                "prepare {turn_id} {}",
                account.map(|a| a.name.as_str()).unwrap_or("-")
            ),
        );
        let prev_file_gone = self.seen.last().map(|s| !s.mcp_path.exists());
        self.seen.push(Seen {
            turn_id: turn_id.into(),
            prev_file_gone,
            ..Seen::default()
        });
        Ok(AttemptPrep {
            workspace_dir: Some("/w/k".into()),
            key: "k".into(),
            cause: "m1".into(),
            secrets: self.secrets,
            lease_dir: Some(self.lease.clone()),
            lease_id: self.record.as_ref().map(|_| "lease-1".into()),
            session_id: self.record.as_ref().map(|_| "sid".into()),
            homes: OwnedHomes {
                claude_config_dir: self.record.clone(),
                ..OwnedHomes::default()
            },
            lane_pre: self.lane_pre.clone(),
        })
    }

    fn mount_secrets(&mut self, cause: &str) -> Result<(), SecretMountError> {
        push(&self.log, format!("mount {cause}"));
        fs::create_dir_all(&self.lease).unwrap();
        fs::write(self.lease.join("secret-1"), SECRET).unwrap();
        Ok(())
    }

    fn spawn(&mut self, args: SpawnArgs<'_>, delivered: &mut bool) -> PtyOut {
        let SpawnArgs {
            turn_id,
            keys,
            mcp_config_path,
            opencode_turn_config: _,
            lane_env,
            notice,
            relay,
        } = args;
        push(&self.log, format!("spawn {turn_id}"));
        self.lane_envs.push(lane_env.get("HK_LANE").cloned());
        if let (Some(r), Some(pty)) = (relay, &self.pty) {
            r.session().bind_input(pty.clone());
        }
        self.spawn_notice.push(
            notice.mounted.iter().any(|n| n == SECRET) && notice.pat == "hk_pat_secret_value_88",
        );
        assert!(!self.panic_spawn, "띄우기 도중 패닉");
        let s = self.seen.last_mut().unwrap();
        assert_eq!(s.turn_id, turn_id);
        s.keys = keys.map(|k| (k.bridge.clone(), k.shell.clone()));
        s.mcp_path = mcp_config_path.to_path_buf();
        assert!(
            mcp_config_path.exists(),
            "띄울 때 이 시도의 설정 파일이 있다"
        );
        s.mcp_text = fs::read_to_string(mcp_config_path).unwrap();
        *delivered = true;
        if let Some(cfg) = &self.record {
            let dir = cfg.join("projects/p");
            fs::create_dir_all(&dir).unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let line = json!({
                "type": "assistant", "timestamp": crate::pty_record::iso_utc(now),
                "message": { "id": turn_id, "model": "model-a", "usage": { "output_tokens": 7 } }
            });
            let path = dir.join("sid.jsonl");
            let before = fs::read_to_string(&path).unwrap_or_default();
            fs::write(&path, format!("{before}{line}\n")).unwrap();
            // 다음 시도가 같은 밀리초에 시작하지 않게 한다.
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let code = self.exits.remove(0);
        Ok(TurnResult {
            exit_code: code,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    }

    fn outcome(
        &mut self,
        attempted: Attempted<PtyOut>,
        secrets: &TurnSecrets,
        live: &LiveTurn,
    ) -> Result<TurnOk, AttemptError> {
        push(&self.log, "outcome".into());
        assert!(
            Arc::ptr_eq(
                self.bound.as_ref().unwrap(),
                &self.lives[self.lives.len() - 1]
            ) && std::ptr::eq(live, Arc::as_ptr(self.bound.as_ref().unwrap())),
            "결과 접기는 이 시도의 LiveTurn 을 본다"
        );
        self.needles = secrets.needles().iter().map(ToString::to_string).collect();
        self.needles_had_secret
            .push(secrets.needles().iter().any(|n| n == SECRET));
        match attempted {
            Attempted::Ran(Ok(r)) if r.exit_code == 0 => Ok(TurnOk::default()),
            Attempted::Blocked(_) => Err(AttemptError {
                message: "blocked".into(),
                ..AttemptError::default()
            }),
            Attempted::SetupFailed { code, .. } => {
                push(&self.log, format!("setup_failed {code}"));
                Err(AttemptError {
                    message: "setup".into(),
                    ..AttemptError::default()
                })
            }
            _ => Err(AttemptError {
                message: "fail".into(),
                ..AttemptError::default()
            }),
        }
    }

    fn after(&mut self, _s: &TurnSecrets) -> Result<(), String> {
        push(&self.log, "after".into());
        Ok(())
    }

    fn needs_readonly_tool_query(&self) -> bool {
        self.readonly_query
    }

    fn query_readonly_tools(&self, bridge_key: &str) -> Option<BTreeMap<String, Vec<String>>> {
        push(&self.log, "query".into());
        let mut m = BTreeMap::new();
        m.insert("harkroom".to_string(), vec![bridge_key.to_string()]);
        Some(m)
    }

    fn set_readonly_tools(&mut self, discovered: Option<&BTreeMap<String, Vec<String>>>) {
        push(&self.log, "set_readonly".into());
        if let Some(b) = discovered
            .and_then(|d| d.get("harkroom"))
            .and_then(|v| v.first())
        {
            self.queried_bridge.push(b.clone());
        }
        self.readonly_set.push(discovered.cloned());
    }
}

struct World {
    root: PathBuf,
    mcp: PathBuf,
    lease: PathBuf,
    env: BTreeMap<String, String>,
    /// lane 판정의 `~` 와 그 아래 작업 폴더.
    home: PathBuf,
    ws: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("hk-attempt-run-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let mcp = root.join("mcp.json");
    fs::write(
        &mcp,
        json!({ "mcpServers": { "harkroom": { "command": "/bin/harkroom-operator", "args": ["mcp"], "env": {} } } })
            .to_string(),
    )
    .unwrap();
    let home = root.join("home");
    let ws = home.join("ws");
    fs::create_dir_all(&ws).unwrap();
    World {
        home,
        ws,
        lease: root.join("lease"),
        root,
        mcp,
        env: BTreeMap::new(),
    }
}

fn parts(w: &World, log: &Log, secrets: bool, exits: Vec<i32>) -> Parts {
    Parts {
        log: Arc::clone(log),
        lease: w.lease.clone(),
        secrets,
        exits,
        bound: None,
        lives: Vec::new(),
        seen: Vec::new(),
        needles_had_secret: Vec::new(),
        needles: Vec::new(),
        panic_spawn: false,
        lane_envs: Vec::new(),
        cancel_on_bind: false,
        probe_on_unbind: None,
        pty: None,
        spawn_notice: Vec::new(),
        lane_pre: Some(LanePre {
            omp_thread_ready: false,
            model: None,
            workspace_dir: w.ws.clone(),
            home: w.home.clone(),
            turn_pi_home: None,
            sandbox_missing: false,
        }),
        readonly_query: false,
        queried_bridge: Vec::new(),
        readonly_set: Vec::new(),
        record: None,
    }
}

fn attempt<'a>(
    w: &'a World,
    client: &'a HarkroomRestClient<&'a Link>,
    notice: &'a Notice,
    can_keys: bool,
    p: Parts,
) -> PtyTurnAttempt<'a, &'a Link, Notice, Parts> {
    let mut n = 0;
    PtyTurnAttempt {
        client,
        notice,
        harness: AgentHarness::ClaudeCode,
        can_register_turn_keys: can_keys,
        state_dir: &w.root,
        mcp_config_path: &w.mcp,
        runner_env: &w.env,
        pat: "hk_pat_secret_value_88",
        new_turn_id: Box::new(move || {
            n += 1;
            format!("t-{n}")
        }),
        parts: RefCell::new(p),
        relay: None,
        lane: None,
    }
}

fn target() -> MentionTarget {
    let m = json!({ "id": "m1", "channelId": "c1", "body": "사유", "seq": 9, "meta": null });
    build_mention_target(&json!({ "id": "e1" }), &m, "root", &[])
}

fn account(name: &str) -> ClaudeAccount {
    ClaudeAccount {
        name: name.into(),
        config_dir: PathBuf::from("/nonexistent").join(name),
        pool: None,
    }
}

fn pos(log: &[String], item: &str) -> usize {
    log.iter()
        .position(|s| s == item)
        .unwrap_or_else(|| panic!("{item} 없음: {log:?}"))
}

/// security: 계정을 바꿔 다시 부를 때 시도마다 턴 id·열쇠·턴 설정 파일·`LiveTurn` 을 새로 만들고, 다음 시도는 앞 시도의
/// 정리(열쇠 거두기·임대 끝·설정 파일 지우기·듣기 놓기)가 끝난 **뒤에** 시작한다.
#[test]
fn account_retry_gets_fresh_attempt_after_previous_cleanup() {
    let w = world("retry");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = attempt(
        &w,
        &client,
        &notice,
        true,
        parts(&w, &log, true, vec![1, 0]),
    );
    let t = target();
    let (acc1, acc2) = (account("a1"), account("a2"));

    let mut d1 = false;
    let r1 = a.run(&t, Some(&acc1), false, &mut d1);
    assert_eq!(r1.unwrap_err().message, "fail");
    let mut d2 = false;
    let r2 = a.run(&t, Some(&acc2), true, &mut d2);
    assert!(r2.is_ok());
    assert!(d1 && d2);

    let log = log.lock().unwrap().clone();
    assert_eq!(
        log,
        [
            "bind",
            "prepare t-1 a1",
            "keys t-1",
            "mount m1",
            "spawn t-1",
            "activity",
            "lease_ended m1",
            "keys_end t-1",
            "outcome",
            "unbind",
            "bind",
            "prepare t-2 a2",
            "keys t-2",
            "mount m1",
            "spawn t-2",
            "activity",
            "lease_ended m1",
            "keys_end t-2",
            "outcome",
            "after",
            "unbind",
        ]
    );
    assert!(pos(&log, "keys_end t-1") < pos(&log, "prepare t-2 a2"));

    let p = a.parts.borrow();
    let (s1, s2) = (&p.seen[0], &p.seen[1]);
    assert_eq!((s1.turn_id.as_str(), s2.turn_id.as_str()), ("t-1", "t-2"));
    let (k1, k2) = (s1.keys.clone().unwrap(), s2.keys.clone().unwrap());
    assert!(k1.0 != k2.0 && k1.1 != k2.1, "열쇠를 다시 쓰지 않는다");
    assert_ne!(s1.mcp_path, s2.mcp_path, "턴 설정 파일을 다시 쓰지 않는다");
    assert_eq!(
        s2.prev_file_gone,
        Some(true),
        "다음 준비 전에 앞 설정 파일이 지워졌다"
    );
    assert!(!s2.mcp_path.exists());
    assert!(
        !Arc::ptr_eq(&p.lives[0], &p.lives[1]),
        "LiveTurn 을 새로 만든다"
    );
    assert!(p.bound.is_none(), "끝나면 듣기를 놓는다");
    assert_eq!(
        p.needles_had_secret,
        [true, true],
        "시도마다 마운트 뒤 목록"
    );
}

/// K2 — 다시 시도한 턴은 임대가 같아도 시도 id 가 다르고, 시도마다 제 몫만 싣는다(앞 시도의 응답을 다시 세지 않는다).
#[test]
fn each_attempt_reports_its_own_tokens_under_its_own_id() {
    let w = world("attempt-id");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![1, 0]);
    p.record = Some(w.root.join("cfg"));
    let mut a = attempt(&w, &client, &notice, true, p);
    let t = target();
    assert!(a.run(&t, None, false, &mut false).is_err());
    assert!(a.run(&t, None, true, &mut false).is_ok());
    let log = log.lock().unwrap();
    let reports: Vec<_> = log.iter().filter(|l| l.starts_with("activity")).collect();
    assert_eq!(
        reports,
        ["activity t-1 \"lease-1\" 7", "activity t-2 \"lease-1\" 7"]
    );
}

/// 앞 시도의 펜스 잃음·[중단] 이 다음 시도를 막지 않는다(새 `LiveTurn`) · 이 시도의 [중단] 은 이 시도를 막는다.
#[test]
fn previous_live_does_not_leak_into_next_attempt() {
    let w = world("live");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = attempt(
        &w,
        &client,
        &notice,
        true,
        parts(&w, &log, false, vec![1, 0]),
    );
    let t = target();
    let mut d = false;
    assert!(a.run(&t, None, false, &mut d).is_err());
    {
        let p = a.parts.borrow();
        p.lives[0].fence_lost();
        p.lives[0].cancel("human-1");
    }
    let mut d = false;
    assert!(a.run(&t, None, true, &mut d).is_ok());
    assert!(log.lock().unwrap().iter().any(|s| s == "spawn t-2"));
}

/// 턴 MCP 설정을 못 만들면 띄우지 않고 고정 문장으로 접는다(경로 없음) · 듣기는 놓는다.
#[test]
fn turn_mcp_failure_folds_to_fixed_message() {
    let w = world("mcpfail");
    fs::remove_file(&w.mcp).unwrap();
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = attempt(&w, &client, &notice, true, parts(&w, &log, true, vec![0]));
    let mut d = false;
    let e = a.run(&target(), None, true, &mut d).unwrap_err();
    assert_eq!(e.message, TURN_MCP_FAILED);
    assert!(!e.message.contains(w.root.to_str().unwrap()));
    assert_eq!(*log.lock().unwrap(), ["bind", "prepare t-1 -", "unbind"]);
    assert!(!d);
}

/// 열쇠를 맡길 길이 없으면 열쇠 단계 없이 기본 MCP 설정으로 띄운다.
#[test]
fn without_turn_keys_uses_base_config() {
    let w = world("nokeys");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = attempt(&w, &client, &notice, false, parts(&w, &log, false, vec![0]));
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    assert_eq!(
        *log.lock().unwrap(),
        [
            "bind",
            "prepare t-1 -",
            "spawn t-1",
            "activity",
            "outcome",
            "after",
            "unbind"
        ]
    );
    let p = a.parts.borrow();
    assert!(p.seen[0].keys.is_none());
    assert_eq!(p.seen[0].mcp_path, w.mcp);
    assert!(w.mcp.exists(), "기본 설정은 지우지 않는다");
}

/// security nit ①: 띄우기 도중 패닉해도 이 시도의 `LiveTurn` 듣기를 놓는다(drop 가드).
#[test]
fn panic_during_spawn_still_unbinds_live() {
    let w = world("panic");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![0]);
    p.panic_spawn = true;
    let mut a = attempt(&w, &client, &notice, true, p);
    let t = target();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut d = false;
        let _ = a.run(&t, None, true, &mut d);
    }));
    assert!(r.is_err(), "패닉이 밖으로 나온다");
    let log = log.lock().unwrap().clone();
    assert_eq!(log.last().map(String::as_str), Some("unbind"), "{log:?}");
    assert!(a.parts.borrow().bound.is_none(), "듣기를 놓았다");
    assert!(
        log.iter().any(|s| s == "keys_end t-1"),
        "열쇠도 거뒀다: {log:?}"
    );
}

/// security nit ②: 실물 생성자의 턴 id 는 시도마다 새로 뽑은 무작위 v4 다(카운터·고정값 아님).
#[test]
fn real_constructor_draws_random_v4_turn_ids() {
    let w = world("uuid");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = PtyTurnAttempt::new(
        AttemptBase {
            client: &client,
            notice: &notice,
            harness: AgentHarness::ClaudeCode,
            can_register_turn_keys: true,
            state_dir: &w.root,
            mcp_config_path: &w.mcp,
            runner_env: &w.env,
            pat: "hk_pat_secret_value_88",
        },
        parts(&w, &log, false, vec![0, 0, 0]),
    );
    let t = target();
    for _ in 0..3 {
        let mut d = false;
        assert!(a.run(&t, None, true, &mut d).is_ok());
    }
    let ids: Vec<String> = a
        .parts
        .borrow()
        .seen
        .iter()
        .map(|s| s.turn_id.clone())
        .collect();
    let v4 =
        regex::Regex::new("^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
            .unwrap();
    for id in &ids {
        assert!(v4.is_match(id), "v4 꼴: {id}");
    }
    let uniq: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!(uniq.len(), 3, "시도마다 다르다: {ids:?}");
}

// ---- 시도 범위의 중계 세션 가드 ----

use crate::relay_session::{OpenSessionInput, PtyInput, RelaySessions};
use base64::Engine;

#[derive(Default)]
struct RelayPty(Mutex<Vec<u8>>);
impl PtyInput for RelayPty {
    fn write(&self, chunk: &[u8]) {
        self.0.lock().unwrap().extend_from_slice(chunk);
    }
    fn resize(&self, _c: u16, _r: u16) {}
}

fn relay_input(l: &Arc<RelaySessions>, sid: &str, text: &[u8]) {
    l.on_frame(json!({"type": "input", "sessionId": sid,
        "data": base64::engine::general_purpose::STANDARD.encode(text)}));
}

/// security ①: `RelayAttempt` 는 `run` 의 시도 범위에서 만들어 `LiveBinding` 과 함께 떨어진다 — 정상 끝·패닉 둘 다,
/// 시도가 끝난 뒤 온 입력은 그 시도 PTY 로 가지 않는다. 세션(멘션 것)은 열려 있다.
#[test]
fn relay_attempt_lives_in_attempt_scope() {
    let w = world("relayscope");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let relay = RelaySessions::new(None, Box::new(|_| {}));
    let session = Arc::new(relay.open_session(OpenSessionInput {
        agent_account_id: "agent".into(),
        channel_id: "c".into(),
        harness: "claude-code".into(),
        accepts_input: true,
        ..Default::default()
    }));
    let sid = session.session_id().to_string();
    let (p1, p2) = (Arc::new(RelayPty::default()), Arc::new(RelayPty::default()));
    let mut parts1 = parts(&w, &log, false, vec![1, 0]);
    parts1.pty = Some(p1.clone());
    let mut a = attempt(&w, &client, &notice, true, parts1).with_relay(Arc::clone(&session));
    let t = target();
    let mut d = false;
    assert!(a.run(&t, None, false, &mut d).is_err());
    relay_input(&relay, &sid, b"after-1");
    // 다음 시도는 패닉한다 — 그래도 놓인다.
    {
        let mut p = a.parts.borrow_mut();
        p.pty = Some(p2.clone());
        p.panic_spawn = true;
    }
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut d = false;
        let _ = a.run(&t, None, true, &mut d);
    }));
    assert!(r.is_err());
    relay_input(&relay, &sid, b"after-2");
    assert!(
        p1.0.lock().unwrap().is_empty(),
        "정상 끝 뒤 입력은 a1 PTY 로 안 간다"
    );
    assert!(
        p2.0.lock().unwrap().is_empty(),
        "패닉 뒤 입력은 a2 PTY 로 안 간다"
    );
    assert!(a.parts.borrow().bound.is_none());
    assert_eq!(relay.len(), 1, "세션은 멘션 것이라 열려 있다");
}

// ---- lane env 는 턴 MCP 계획 앞에서 ----

struct FakeLane(Log);
/// 판 경고를 한 번 남기는 lane(정본 `takeNotice` — 꺼내면 지운다).
struct NoticeLane(FakeLane, std::sync::Mutex<Option<String>>);
impl crate::turn_lane_first::LaneSource for NoticeLane {
    fn env_for(
        &self,
        cause: &str,
        h: AgentHarness,
    ) -> Result<LaneEnv, crate::provider_lane::LaneFileError> {
        self.0.env_for(cause, h)
    }
    fn release(&self, env: &LaneEnv) -> std::io::Result<()> {
        self.0.release(env)
    }
    fn take_notice(&self, cause: &str) -> Option<String> {
        push(&self.0.0, format!("take_notice {cause}"));
        self.1.lock().unwrap().take()
    }
}

/// 키를 받은 바로 뒤 판 경고를 꺼내 진행 줄로 올리고(계획·띄우기 전), 시도가 다시 돌아도 같은 경고는 다시 올리지 않는다.
#[test]
fn lane_notice_is_posted_after_keys_once() {
    let w = world("lanenotice");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = NoticeLane(
        FakeLane(Arc::clone(&log)),
        std::sync::Mutex::new(Some("판 밖".into())),
    );
    let mut a = attempt(
        &w,
        &client,
        &notice,
        true,
        parts(&w, &log, false, vec![0, 0]),
    )
    .with_lane(&lane);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    let l = log.lock().unwrap().clone();
    let at = |s: &str| {
        l.iter()
            .position(|x| x == s)
            .unwrap_or_else(|| panic!("{s}: {l:?}"))
    };
    assert!(at("lane_env m1") < at("take_notice m1"));
    assert!(at("take_notice m1") < at("lane_notice 판 밖"));
    assert!(at("lane_notice 판 밖") < at("keys t-1"));
    drop(l);
    log.lock().unwrap().clear();
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    assert!(
        !log.lock()
            .unwrap()
            .iter()
            .any(|x| x.starts_with("lane_notice")),
        "두 번째는 꺼낼 경고가 없다"
    );
}

impl crate::turn_lane_first::LaneSource for FakeLane {
    fn env_for(
        &self,
        cause: &str,
        _h: AgentHarness,
    ) -> Result<LaneEnv, crate::provider_lane::LaneFileError> {
        push(&self.0, format!("lane_env {cause}"));
        Ok([("HK_LANE".to_string(), "on".to_string())].into())
    }
    fn release(&self, _env: &LaneEnv) -> std::io::Result<()> {
        push(&self.0, "lane_release".into());
        Ok(())
    }
}

/// lane 턴: env 를 계획·열쇠 맡기기·띄우기보다 먼저 받고, 띄울 때 그 env 가 간다. 시도가 끝난 뒤(결과 접기 뒤) 임대를
/// 끝내고 lane 턴 파일을 거둔다.
#[test]
fn lane_env_comes_before_plan_and_is_released_after() {
    let w = world("lanefirst");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = FakeLane(Arc::clone(&log));
    let mut a =
        attempt(&w, &client, &notice, true, parts(&w, &log, false, vec![0])).with_lane(&lane);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    assert_eq!(
        *log.lock().unwrap(),
        [
            "bind",
            "prepare t-1 -",
            "lane_env m1",
            "keys t-1",
            "spawn t-1",
            "activity",
            "keys_end t-1",
            "outcome",
            "after",
            "lease_ended m1",
            "lane_release",
            "unbind",
        ]
    );
    assert_eq!(a.parts.borrow().lane_envs, [Some("on".to_string())]);
}

/// lane 판정(키 받기 전)이 막으면 env 를 받지 않고 계획·띄우기도 없이 그 코드로 접는다 — 작업 폴더 보호 이름, 재료 빠짐.
#[test]
fn lane_preflight_refuses_before_keys() {
    for (tag, protect, pre) in [("laneprot", true, true), ("lanenopre", false, false)] {
        let w = world(tag);
        if protect {
            fs::write(w.ws.join("CLAUDE.md"), "x").unwrap();
        }
        let log: Log = Log::default();
        let link = link_of(Arc::clone(&log));
        let client = HarkroomRestClient::new(&link);
        let notice = Notice {
            log: Arc::clone(&log),
            lease: w.lease.clone(),
        };
        let lane = FakeLane(Arc::clone(&log));
        let mut p = parts(&w, &log, false, vec![0]);
        if !pre {
            p.lane_pre = None;
        }
        let mut a = attempt(&w, &client, &notice, true, p).with_lane(&lane);
        let mut d = false;
        assert!(a.run(&target(), None, true, &mut d).is_err());
        let want = if protect {
            "workspace_protected"
        } else {
            "lane_setup"
        };
        assert_eq!(
            *log.lock().unwrap(),
            [
                "bind".to_string(),
                "prepare t-1 -".into(),
                "outcome".into(),
                format!("setup_failed {want}"),
                "unbind".into(),
            ],
            "{tag}"
        );
        assert!(a.parts.borrow().lane_envs.is_empty());
    }
}

/// pi·omp lane 턴은 스레드 홈이 없으면 키를 받기 전에 `lane_setup` 으로 닫힌다(pi 홈·omp 스레드 자리는 `prepare` 가 짓는다 — p2-2·o2).
/// 스레드 홈이 채워지면 이 줄을 지나 다음 판정으로 간다.
#[test]
fn pi_omp_lane_without_thread_home_refuses_before_keys() {
    for (tag, h, pi_home) in [
        ("lanepi", AgentHarness::Pi, false),
        ("laneomp", AgentHarness::Omp, false),
        ("lanepihome", AgentHarness::Pi, true),
        ("laneompready", AgentHarness::Omp, true),
    ] {
        let mut w = world(tag);
        // 켠 길 — 플래그가 켜지면 pi·omp 도 전과 같이 준비까지 간다.
        w.env.insert("HARKROOM_EXTRA_HARNESSES".into(), "on".into());
        let log: Log = Log::default();
        let link = link_of(Arc::clone(&log));
        let client = HarkroomRestClient::new(&link);
        let notice = Notice {
            log: Arc::clone(&log),
            lease: w.lease.clone(),
        };
        let lane = FakeLane(Arc::clone(&log));
        let mut p = parts(&w, &log, false, vec![0]);
        if pi_home {
            let home = w.root.join("pi-thread");
            fs::create_dir_all(&home).unwrap();
            if let Some(pre) = p.lane_pre.as_mut() {
                if h == AgentHarness::Omp {
                    pre.omp_thread_ready = true;
                } else {
                    pre.turn_pi_home = Some(home);
                }
                // 모델이 비면 bad_model 로 접힌다 — 홈 줄을 지났다는 표지로 쓴다.
                pre.model = None;
            }
        }
        let mut a = attempt(&w, &client, &notice, true, p).with_lane(&lane);
        a.harness = h;
        let mut d = false;
        let res = a.run(&target(), None, true, &mut d);
        if tag == "laneompready" {
            // omp 는 모델 칸을 띄우기 직전(`omp_lane_turn_model`)에 본다 — 여기서는 홈 줄에서 닫히지 않았다는 것만 본다.
            assert!(
                !log.lock()
                    .unwrap()
                    .iter()
                    .any(|l| l == "setup_failed lane_setup"),
                "{tag}: {:?}",
                log.lock().unwrap()
            );
            let _ = fs::remove_dir_all(&w.root);
            continue;
        }
        assert!(res.is_err());
        let want = if pi_home { "bad_model" } else { "lane_setup" };
        assert_eq!(
            *log.lock().unwrap(),
            [
                "bind".to_string(),
                "prepare t-1 -".into(),
                "outcome".into(),
                format!("setup_failed {want}"),
                "unbind".into(),
            ],
            "{tag}"
        );
        assert!(a.parts.borrow().lane_envs.is_empty(), "{tag}");
    }
}

/// 지금 안 쓰는 하네스는 플래그가 없으면 준비·열쇠·비밀 전에 닫힌다 — 다른 하네스로 바꿔 돌리지 않는다.
#[test]
fn closed_harness_is_refused_before_anything_is_prepared() {
    for h in [
        AgentHarness::Opencode,
        AgentHarness::Kilo,
        AgentHarness::Pi,
        AgentHarness::Omp,
    ] {
        let w = world(&format!("off-{}", h.as_str()));
        let log: Log = Log::default();
        let link = link_of(Arc::clone(&log));
        let client = HarkroomRestClient::new(&link);
        let notice = Notice {
            log: Arc::clone(&log),
            lease: w.lease.clone(),
        };
        let p = parts(&w, &log, false, vec![0]);
        let mut a = attempt(&w, &client, &notice, true, p);
        a.harness = h;
        let mut d = false;
        let Err(err) = a.run(&target(), None, true, &mut d) else {
            panic!("{}: 꺼진 하네스인데 돌았다", h.as_str());
        };
        assert_eq!(err.harness_off, Some(h.as_str()));
        assert!(!d);
        assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
        assert_eq!(
            crate::mention_run::TurnError::into_turn_end(err),
            crate::mention_settle::TurnEnd::HarnessOff {
                harness: h.as_str()
            }
        );
    }
}

/// lane 이 아닌 턴은 판정 재료가 없어도 그대로 돈다.
#[test]
fn non_lane_attempt_ignores_missing_lane_pre() {
    let w = world("nolanepre");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![0]);
    p.lane_pre = None;
    let mut a = attempt(&w, &client, &notice, true, p);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
}

/// 관문이 막은 시도는 lane env 를 받지 않고 띄우지도 않는다.
#[test]
fn blocked_lane_attempt_mounts_nothing() {
    let w = world("laneblocked");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = FakeLane(Arc::clone(&log));
    let mut p = parts(&w, &log, false, vec![0]);
    p.cancel_on_bind = true;
    let mut a = attempt(&w, &client, &notice, true, p).with_lane(&lane);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_err());
    let log = log.lock().unwrap().clone();
    assert!(
        !log.iter()
            .any(|s| s.starts_with("lane_env") || s.starts_with("spawn")),
        "{log:?}"
    );
    assert!(a.parts.borrow().lane_envs.is_empty());
}

/// #2051 + #2053 함께: lane 턴 + 멘션 중계 세션. 차례 — 결과 접기 뒤 lane 가드(임대 끝 → lane 턴 파일) → 중계 가드(입력
/// 통로 놓기) → 듣기 놓기. 듣기를 놓는 순간 넣은 입력은 그 시도 PTY 로 가지 않는다.
#[test]
fn lane_and_relay_guards_both_release_in_order() {
    let w = world("lanerelay");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = FakeLane(Arc::clone(&log));
    let relay = RelaySessions::new(None, Box::new(|_| {}));
    let session = Arc::new(relay.open_session(OpenSessionInput {
        agent_account_id: "agent".into(),
        channel_id: "c".into(),
        harness: "claude-code".into(),
        accepts_input: true,
        ..Default::default()
    }));
    let sid = session.session_id().to_string();
    let pty = Arc::new(RelayPty::default());
    let mut p = parts(&w, &log, false, vec![0]);
    p.pty = Some(pty.clone());
    p.probe_on_unbind = Some((Arc::clone(&relay), sid));
    let mut a = attempt(&w, &client, &notice, true, p)
        .with_lane(&lane)
        .with_relay(Arc::clone(&session));
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    let log = log.lock().unwrap().clone();
    let tail: Vec<&str> = log.iter().rev().take(5).rev().map(String::as_str).collect();
    assert_eq!(
        tail,
        ["after", "lease_ended m1", "lane_release", "unbind", "probe"],
        "{log:?}"
    );
    assert!(
        pty.0.lock().unwrap().is_empty(),
        "듣기를 놓을 때는 입력 통로가 이미 놓였다"
    );
    assert_eq!(a.parts.borrow().lane_envs, [Some("on".to_string())]);
}

/// security: lane + 비밀 턴에서도 임대 끝 알림은 한 번 — 띄우기 정리(비밀)와 lane 가드가 한 자리를 같이 쓴다.
#[test]
fn lane_and_secrets_end_lease_once() {
    let w = world("leaseonce");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = FakeLane(Arc::clone(&log));
    let mut a =
        attempt(&w, &client, &notice, true, parts(&w, &log, true, vec![0])).with_lane(&lane);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    let log = log.lock().unwrap().clone();
    assert_eq!(
        log.iter().filter(|s| s.starts_with("lease_ended")).count(),
        1,
        "{log:?}"
    );
    assert!(
        log.iter().any(|s| s == "mount m1"),
        "비밀도 마운트한 턴이다"
    );
    assert!(log.iter().any(|s| s == "lane_release"));
}

/// security(멘션 단위 임대 전제): a1 비밀 턴 → 계정 전환 → a2 비밀 턴. a1 정리에서 임대가 끝난(비밀 파일이 지워진)
/// 뒤에도 a2 는 같은 원인으로 다시 마운트하고, a2 의 가림 목록·감시 목록에 그 비밀이 있다.
#[test]
fn secrets_mount_again_after_account_switch() {
    let w = world("remount");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut a = attempt(
        &w,
        &client,
        &notice,
        true,
        parts(&w, &log, true, vec![1, 0]),
    );
    let t = target();
    let (a1, a2) = (account("a1"), account("a2"));
    let mut d = false;
    assert!(a.run(&t, Some(&a1), false, &mut d).is_err());
    assert!(
        !w.lease.exists(),
        "a1 정리에서 임대가 끝나 비밀 파일이 지워졌다"
    );
    let mut d = false;
    assert!(a.run(&t, Some(&a2), true, &mut d).is_ok());
    let log = log.lock().unwrap().clone();
    let ended_a1 = log.iter().position(|s| s == "lease_ended m1").unwrap();
    let mounts: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, s)| *s == "mount m1")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(mounts.len(), 2, "{log:?}");
    assert!(
        mounts[1] > ended_a1,
        "a2 는 a1 임대 끝 뒤에 다시 마운트한다"
    );
    assert_eq!(
        log.iter().filter(|s| *s == "lease_ended m1").count(),
        2,
        "시도마다 한 번"
    );
    let p = a.parts.borrow();
    assert_eq!(
        p.needles_had_secret,
        [true, true],
        "a2 의 가림 목록에도 비밀"
    );
    assert_eq!(p.spawn_notice, [true, true], "a2 의 감시 목록에도 비밀");
}

/// security p2-2b ②·① — 읽기 전용 pi: 그 턴 열쇠를 맡긴다 → 묻는다(그 턴의 다리 열쇠로) → 거둔다 → 띄우기 앞에서 **같은** 턴
/// 열쇠를 다시 맡긴다. 띄우는 열쇠와 물을 때 쓴 다리 열쇠가 같다.
#[test]
fn readonly_query_registers_lists_ends_then_reregisters() {
    let w = world("ro-query");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![0]);
    p.readonly_query = true;
    let mut a = attempt(&w, &client, &notice, true, p);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_ok());
    let log = log.lock().unwrap().clone();
    let at = pos(&log, "query");
    assert_eq!(
        &log[at - 1..at + 5],
        [
            "keys t-1",
            "query",
            "keys_end t-1",
            "set_readonly",
            "keys t-1",
            "spawn t-1"
        ]
    );
    let p = a.parts.borrow();
    let (spawn_bridge, spawn_shell) = p.seen[0].keys.clone().unwrap();
    assert_eq!(
        p.queried_bridge,
        [spawn_bridge],
        "그 턴의 다리 열쇠로 묻는다"
    );
    assert_ne!(
        p.queried_bridge[0], spawn_shell,
        "셸 열쇠는 묻기에 가지 않는다"
    );
}

/// security p2-2b ③ — 맡기기가 실패하면 **묻지 않고** 내장 읽기 도구만으로 닫는다(거둘 것도 없다). 턴은 그 뒤 다시 맡겨 돈다.
#[test]
fn readonly_query_register_failure_does_not_ask() {
    let w = world("ro-fail");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    link.1.store(true, std::sync::atomic::Ordering::SeqCst);
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![0]);
    p.readonly_query = true;
    let mut a = attempt(&w, &client, &notice, true, p);
    let mut d = false;
    let _ = a.run(&target(), None, true, &mut d);
    let log = log.lock().unwrap().clone();
    assert!(!log.iter().any(|s| s == "query"), "{log:?}");
    let at = pos(&log, "set_readonly");
    assert_eq!(log[at - 1], "keys t-1");
    assert_eq!(a.parts.borrow().readonly_set, [None]);
}

/// 열쇠를 안 내는 턴(맡기는 길이 없다)은 묻지 않는다 — 러너 링크 열쇠로 묻는 길은 없다.
#[test]
fn readonly_query_without_turn_keys_does_not_ask() {
    let w = world("ro-nokeys");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let mut p = parts(&w, &log, false, vec![0]);
    p.readonly_query = true;
    let mut a = attempt(&w, &client, &notice, false, p);
    let mut d = false;
    let _ = a.run(&target(), None, true, &mut d);
    let log = log.lock().unwrap().clone();
    assert!(
        !log.iter().any(|s| s == "query" || s.starts_with("keys")),
        "{log:?}"
    );
    assert_eq!(a.parts.borrow().readonly_set, [None]);
}

/// 묻기가 패닉해도 열쇠는 거둔다.
#[test]
fn list_with_turn_keys_ends_even_on_panic() {
    let ended = std::cell::Cell::new(false);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        list_with_turn_keys::<()>(
            "k",
            || Ok(()),
            || {
                ended.set(true);
                Ok(())
            },
            || panic!("묻기 실패"),
        )
    }));
    assert!(r.is_err());
    assert!(ended.get());
}

/// B1 — linux 에서 격리 도구(bwrap)가 없으면 키를 받지 않고, 계획·띄우기 없이 `sandbox_missing` 으로 접는다.
#[test]
fn lane_without_bwrap_refuses_before_keys() {
    let w = world("lanebwrap");
    let log: Log = Log::default();
    let link = link_of(Arc::clone(&log));
    let client = HarkroomRestClient::new(&link);
    let notice = Notice {
        log: Arc::clone(&log),
        lease: w.lease.clone(),
    };
    let lane = FakeLane(Arc::clone(&log));
    let mut p = parts(&w, &log, false, vec![0]);
    p.lane_pre.as_mut().unwrap().sandbox_missing = true;
    let mut a = attempt(&w, &client, &notice, true, p).with_lane(&lane);
    let mut d = false;
    assert!(a.run(&target(), None, true, &mut d).is_err());
    assert_eq!(
        *log.lock().unwrap(),
        [
            "bind".to_string(),
            "prepare t-1 -".into(),
            "outcome".into(),
            "setup_failed sandbox_missing".into(),
            "unbind".into(),
        ]
    );
    assert!(a.parts.borrow().lane_envs.is_empty());
}

/// 서버 MCP 토큰: 띄울 때의 턴 설정에만 있고, 하네스가 돈 뒤 가림 목록에 있으며, 성공·실패 어느 쪽이든 설정 파일이 지워진다.
/// 공용 설정에는 쓰지 않는다.
#[test]
fn server_mcp_token_lives_only_in_the_turn_config_and_is_masked() {
    const TOKEN: &str = "server-token-value-bbbbbbbbbbbb";
    for exit in [0, 1] {
        let w = world(&format!("servermcp{exit}"));
        fs::create_dir_all(&w.lease).unwrap();
        let file = w.lease.join("mcp-slack");
        fs::write(&file, TOKEN).unwrap();
        let log: Log = Log::default();
        let link = link_of(Arc::clone(&log));
        *link.2.lock().unwrap() = json!({
            "tools": {"slack": {"url": "https://s.example/mcp", "path": file}},
            "drop": ["jira", "slack"],
        })
        .to_string();
        let client = HarkroomRestClient::new(&link);
        let notice = Notice {
            log: Arc::clone(&log),
            lease: w.lease.clone(),
        };
        let mut a = attempt(
            &w,
            &client,
            &notice,
            true,
            parts(&w, &log, false, vec![exit]),
        );
        let mut d = false;
        assert_eq!(a.run(&target(), None, true, &mut d).is_ok(), exit == 0);
        let p = a.parts.borrow();
        let seen = &p.seen[0];
        let doc: Value = serde_json::from_str(&seen.mcp_text).unwrap();
        assert_eq!(
            doc["mcpServers"]["slack"]["headers"]["Authorization"],
            format!("Bearer {TOKEN}")
        );
        assert!(!seen.mcp_path.exists(), "턴 끝에 지운다");
        assert!(p.needles.iter().any(|n| n == TOKEN), "가림 목록에 있다");
        assert!(!fs::read_to_string(&w.mcp).unwrap().contains(TOKEN));
    }
}
