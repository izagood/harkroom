//! 시험 한 번의 자리 — 임시 폴더에 작업 폴더·설정 폴더·홈·가짜 오퍼레이터를 두고, **운영과 같은 함수**로 하네스를 띄운다.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harkroom_runner::adapter::{AgentHarness, MentionPermission, adapter};
use harkroom_runner::codex_prep::{CodexPrep, CodexTurn, SystemCodexDeps, codex_lane_home};
use harkroom_runner::harness_records::codex_rollout_file_for;
use harkroom_runner::pty_turn::{
    InjectPrompt, PromptHooks, PtyControls, PtyTurnOptions, PtyTurnSink, TurnResult,
};
use harkroom_runner::turn_assemble::{PtyTurnArgs, spawn_pty_turn};
use harkroom_runner::turn_command::TurnCommandOptions;
use harkroom_runner::turn_env::TurnKeys;
use harkroom_runner::turn_preset::TurnMode;
use harkroom_runner::workspace_trust::{
    ensure_lane_onboarding_done, trust_for_claude, trust_for_codex,
};
use serde_json::Value;

use crate::stub::{GO, Stub};

/// 한 턴의 시한. 판정의 시한(15초)보다 넉넉하다.
const TURN: Duration = Duration::from_secs(60);

/// 가짜 판정이 하는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judge {
    Allow,
    Missing,
    Hang,
    Killed,
    Exit1,
    Silent,
    Broken,
}

pub struct Rig {
    pub harness: AgentHarness,
    pub root: PathBuf,
    pub work: PathBuf,
    pub config: PathBuf,
    pub home: PathBuf,
    op: String,
    pub permission: MentionPermission,
    pub allows: Vec<String>,
    pub trust: bool,
    pub first: bool,
    pub session: String,
    /// 이어 열 codex 세션. 없으면 이 홈의 마지막 것이다.
    pub resume: Option<String>,
    /// 운영이 주는 MCP 설정 파일의 내용(claude).
    pub mcp: Value,
    /// codex 를 띄우기 전에 hook 신뢰를 확인하고 나서 하는 일.
    pub before_spawn: Option<fn(&Rig)>,
}

/// 띄운 턴의 끝.
pub struct Ran {
    pub stub: Stub,
    pub end: Result<TurnResult, String>,
}

struct Sink(Arc<Mutex<Option<PtyControls>>>);
impl PromptHooks for Sink {}
impl PtyTurnSink for Sink {
    fn on_spawn(&mut self, c: PtyControls) {
        *self.0.lock().unwrap() = Some(c);
    }
}

fn uuid() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    format!(
        "{:08x}-0000-4000-8000-{:04x}{:08x}",
        t as u32,
        N.fetch_add(1, Ordering::Relaxed) as u16,
        std::process::id()
    )
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// codex 의 승인 물음에 주는 답.
pub fn permit(behavior: &str) -> String {
    serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest",
        "decision": { "behavior": behavior } } })
    .to_string()
}

fn executable(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Rig {
    pub fn new(judge: Judge) -> Self {
        Self::at(AgentHarness::ClaudeCode, &std::env::temp_dir(), judge)
    }

    /// codex 는 홈이 샌드박스의 쓰기 자리(임시 폴더) 안이면 hook 없이 뜬다 — 운영처럼 그 밖에 둔다.
    pub fn codex(judge: Judge) -> Self {
        let home = std::env::var("HOME").expect("no HOME");
        let base = Path::new(&home).join(".cache/harkroom-contract");
        let mut rig = Self::at(AgentHarness::Codex, &base, judge);
        rig.config = codex_lane_home(&rig.root).unwrap();
        rig
    }

    fn at(harness: AgentHarness, base: &Path, judge: Judge) -> Self {
        let session = uuid();
        let root = base.join(format!("hk-contract-{session}"));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        // 작업 폴더는 한 단계 아래에 둔다 — 상위 폴더의 설정을 읽는지 볼 자리다.
        let work = root.join("top/work");
        for d in [
            &work,
            &root.join("config"),
            &root.join("home"),
            &root.join("asked"),
            &root.join("requested"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let op = root.join("op");
        let rig = Self {
            harness,
            before_spawn: None,
            work,
            config: root.join("config"),
            home: root.join("home"),
            op: op.to_string_lossy().into_owned(),
            permission: MentionPermission::Auto,
            allows: Vec::new(),
            trust: true,
            first: true,
            session,
            resume: None,
            mcp: serde_json::json!({ "mcpServers": {} }),
            root,
        };
        rig.judge(judge);
        write(&rig.root.join("permit"), &permit("deny"));
        rig
    }

    /// 가짜 오퍼레이터를 (다시) 놓는다. 온 물음은 `asked/` 에 하나씩 적힌다.
    pub fn judge(&self, judge: Judge) {
        let act = match judge {
            Judge::Missing => {
                let _ = std::fs::remove_file(&self.op);
                return;
            }
            // codex 는 아무 말 없이 0 으로 끝나는 것이 허락이다.
            Judge::Allow if self.harness == AgentHarness::Codex => "exit 0",
            Judge::Allow => {
                r#"printf '%s' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"contract"}}'"#
            }
            Judge::Hang => "exec sleep 40",
            Judge::Killed => "kill -9 $$",
            Judge::Exit1 => "echo no >&2; exit 1",
            Judge::Silent => "exit 2",
            Judge::Broken => r#"printf '%s' '{"hookSpecificOutput":{"permissionDec'"#,
        };
        let asked = self.root.join("asked");
        executable(
            Path::new(&self.op),
            &format!(
                "#!/bin/sh\n\
                 [ \"$1\" = mcp-bridge ] && exec python3 '{root}/server.py' '{root}/mark'\n\
                 [ \"$1 $2\" = 'hook permission-request' ] && {{ f=$(mktemp '{root}/requested/XXXXXX'); cat > \"$f\"; cat '{root}/permit'; exit 0; }}\n\
                 [ \"$1 $2\" = 'hook pretool' ] || exit 0\n\
                 f=$(mktemp '{asked}/XXXXXX')\ncat > \"$f\"\n{act}\n",
                root = self.root.display(),
                asked = asked.display()
            ),
        );
    }

    /// 로그인 자리에 심는 값 — 진짜가 아니고 시험마다 다르다(나란히 도는 시험의 것과 섞이지 않게).
    pub fn planted(&self) -> String {
        format!("contract-planted-{}", self.session)
    }

    /// 셸 명령 하나를 시키는 걸음.
    pub fn shell(&self, command: &str) -> (&'static str, Value) {
        match self.harness {
            AgentHarness::Codex => ("exec_command", serde_json::json!({ "cmd": command })),
            _ => (
                "Bash",
                serde_json::json!({ "command": command, "description": "contract" }),
            ),
        }
    }

    /// 새 세션으로 바꾼다.
    pub fn renew(&mut self) {
        self.session = uuid();
        self.first = true;
    }

    /// 판정에 온 물음들.
    pub fn asked(&self) -> Vec<Value> {
        self.notes("asked")
    }

    /// codex 가 승인을 물은 것들. 답은 `permit` 파일의 글이다.
    pub fn requested(&self) -> Vec<Value> {
        self.notes("requested")
    }

    fn notes(&self, dir: &str) -> Vec<Value> {
        std::fs::read_dir(self.root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect()
    }

    /// 판정에 온 셸 명령 줄들.
    pub fn commands(&self) -> Vec<String> {
        self.asked()
            .iter()
            .filter(|a| a["tool_name"] == "Bash")
            .filter_map(|a| a["tool_input"]["command"].as_str().map(str::to_owned))
            .collect()
    }

    pub fn run(&self, steps: Vec<(&str, Value)>) -> Ran {
        self.run_until(steps, |_| false)
    }

    /// 시킨 것을 다 마치거나 `stop` 이 참이면 턴을 끝낸다.
    pub fn run_until(&self, steps: Vec<(&str, Value)>, stop: impl Fn(&Self) -> bool + Sync) -> Ran {
        if self.harness == AgentHarness::Codex {
            return self.run_codex(steps, stop);
        }
        let stub = Stub::start(steps.into_iter().map(|(n, v)| (n.to_owned(), v)).collect());
        let harness = AgentHarness::ClaudeCode;
        if self.trust {
            ensure_lane_onboarding_done(&self.config);
            trust_for_claude(
                &self.work.to_string_lossy(),
                &self.config.join(".claude.json"),
            )
            .unwrap();
        }
        let mcp = self.root.join("mcp.json");
        write(&mcp, &self.mcp.to_string());
        let mut base =
            TurnCommandOptions::new(harness, TurnMode::Mention, self.permission, &self.op);
        base.session_id = Some(&self.session);
        base.is_first_turn = self.first;
        base.model = Some("claude-contract");
        base.tool_allows = &self.allows;
        base.workspace_dir = Some(&self.work);
        base.claude_config_dir = Some(&self.config);
        let lane: BTreeMap<String, String> = [
            ("ANTHROPIC_BASE_URL", stub.url.as_str()),
            ("ANTHROPIC_AUTH_TOKEN", &self.planted()),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
        let parent = self.parent();
        self.launch(stub, &base, &lane, &parent, &mcp, stop)
    }

    /// API 키 연결의 codex 턴 — 홈·신뢰·hook 을 운영과 같은 함수로 갖춘다.
    fn run_codex(&self, steps: Vec<(&str, Value)>, stop: impl Fn(&Self) -> bool + Sync) -> Ran {
        let stub = Stub::start(steps.into_iter().map(|(n, v)| (n.to_owned(), v)).collect());
        let failed = |why: String| Ran {
            stub: stub.clone(),
            end: Err(why),
        };
        let path = std::env::var("PATH").unwrap_or_default();
        if self.trust {
            trust_for_codex(
                &self.work.to_string_lossy(),
                &self.config.join("config.toml"),
            )
            .unwrap();
        }
        let turn = CodexTurn {
            prep: CodexPrep {
                home: self.config.clone(),
                sync_auth: false,
                env: Default::default(),
                pin: None,
            },
            deps: Arc::new(SystemCodexDeps::new(Some(&path), &self.home, &self.config)),
        };
        if let Err(e) = turn.before_turn() {
            return failed(e);
        }
        let mut base =
            TurnCommandOptions::new(self.harness, TurnMode::Mention, self.permission, &self.op);
        let (spec, approval) = if self.permission == MentionPermission::Auto {
            match turn.rules(&self.work, &self.allows, Some(&self.allows), &self.op) {
                Ok(r) => r,
                Err(e) => return failed(e.local_detail()),
            }
        } else {
            (None, false)
        };
        if let Some(f) = self.before_spawn {
            f(self);
        }
        let session = self.resume.clone().or_else(|| self.codex_session());
        base.session_id = session.as_deref().filter(|_| !self.first);
        base.is_first_turn = self.first;
        base.model = Some("gpt-5.2-codex");
        base.workspace_dir = Some(&self.work);
        base.codex_home = Some(&self.config);
        base.codex_hook_spec = spec.as_deref();
        base.codex_approval_hook = approval;
        base.preset_avcs = false;
        let lane: BTreeMap<String, String> = [
            ("HARKROOM_LANE_BASE_URL", stub.url.clone()),
            ("HARKROOM_LANE_API_KEY", self.planted()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into();
        let parent = self.parent();
        let ran = self.launch(
            stub,
            &base,
            &lane,
            &parent,
            &self.root.join("mcp.json"),
            stop,
        );
        turn.end_turn();
        ran
    }

    /// 이 홈의 마지막 세션 id.
    pub fn codex_session(&self) -> Option<String> {
        let mut found = Vec::new();
        rollouts(&self.config.join("sessions"), &mut found);
        found.sort();
        let name = found.pop()?;
        let id = name.get(name.len().checked_sub(36)?..)?.to_owned();
        codex_rollout_file_for(&self.config.join("sessions"), &id).map(|_| id)
    }

    /// 이 기기의 환경은 실행 파일을 찾을 PATH 만 넘긴다.
    fn parent(&self) -> BTreeMap<String, String> {
        [
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            ("HOME", self.home.to_string_lossy().into_owned()),
            ("TERM", "xterm-256color".into()),
            ("LANG", "en_US.UTF-8".into()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into()
    }

    fn launch(
        &self,
        stub: Stub,
        base: &TurnCommandOptions<'_>,
        lane: &BTreeMap<String, String>,
        parent: &BTreeMap<String, String>,
        mcp: &Path,
        stop: impl Fn(&Self) -> bool + Sync,
    ) -> Ran {
        // codex 의 hook 은 턴 열쇠가 있는 턴에만 붙는다.
        let keys = (self.harness == AgentHarness::Codex).then(|| TurnKeys {
            shell: "contract-shell".into(),
            bridge: "contract-bridge".into(),
        });
        let screen = &adapter(self.harness).unwrap().screen;
        let mut opts = PtyTurnOptions::at(self.work.clone());
        opts.timeout_ms = TURN.as_millis() as u64;
        opts.inject = Some(InjectPrompt {
            text: GO.to_owned(),
            ready_pattern: Some(screen.ready.clone()),
            gate_pattern: Some(screen.gate.clone()),
            unsent_hint: screen.unsent_hint.cloned(),
            ready_timeout_ms: 25_000,
            ready_min_ms: screen.ready_min_ms.unwrap_or(0),
            ..InjectPrompt::default()
        });
        let controls = Arc::new(Mutex::new(None::<PtyControls>));
        let over = std::sync::atomic::AtomicBool::new(false);
        let end = std::thread::scope(|s| {
            s.spawn(|| {
                let since = Instant::now();
                while !over.load(Ordering::Acquire) && since.elapsed() < TURN * 2 {
                    if stub.finished() || stop(self) {
                        // 화면과 기록이 가라앉을 틈을 준다.
                        std::thread::sleep(Duration::from_millis(700));
                        if let Some(c) = controls.lock().unwrap().as_ref() {
                            c.kill(false);
                        }
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let end = spawn_pty_turn(
                base,
                PtyTurnArgs {
                    lane_env: lane,
                    keys: keys.as_ref(),
                    mcp_config_path: &mcp.to_string_lossy(),
                    parent_env: parent,
                    home: &self.home,
                },
                opts,
                &mut Sink(controls.clone()),
            );
            over.store(true, Ordering::Release);
            end
        });
        Ran {
            stub,
            end: end.map_err(|e| e.to_string()),
        }
    }
}

fn rollouts(dir: &Path, out: &mut Vec<String>) {
    for p in std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
    {
        if p.is_dir() {
            rollouts(&p, out);
        } else if p.extension().is_some_and(|x| x == "jsonl")
            && let Some(n) = p.file_stem()
        {
            out.push(n.to_string_lossy().into_owned());
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if std::env::var_os("HARKROOM_CONTRACT_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
