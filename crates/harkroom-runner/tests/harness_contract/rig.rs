//! 시험 한 번의 자리 — 임시 폴더에 작업 폴더·설정 폴더·홈·가짜 오퍼레이터를 두고, **운영과 같은 함수**로 하네스를 띄운다.
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harkroom_runner::adapter::{AgentHarness, MentionPermission, adapter};
use harkroom_runner::pty_turn::{
    InjectPrompt, PromptHooks, PtyControls, PtyTurnOptions, PtyTurnSink, TurnResult,
};
use harkroom_runner::turn_assemble::{PtyTurnArgs, spawn_pty_turn};
use harkroom_runner::turn_command::TurnCommandOptions;
use harkroom_runner::turn_preset::TurnMode;
use harkroom_runner::workspace_trust::{ensure_lane_onboarding_done, trust_for_claude};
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
    /// 운영이 주는 MCP 설정 파일의 내용.
    pub mcp: Value,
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

fn executable(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Rig {
    pub fn new(judge: Judge) -> Self {
        let session = uuid();
        let root = std::env::temp_dir().join(format!("hk-contract-{session}"));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        // 작업 폴더는 한 단계 아래에 둔다 — 상위 폴더의 설정을 읽는지 볼 자리다.
        let work = root.join("top/work");
        for d in [
            &work,
            &root.join("config"),
            &root.join("home"),
            &root.join("asked"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let op = root.join("op");
        let rig = Self {
            work,
            config: root.join("config"),
            home: root.join("home"),
            op: op.to_string_lossy().into_owned(),
            permission: MentionPermission::Auto,
            allows: Vec::new(),
            trust: true,
            first: true,
            session,
            mcp: serde_json::json!({ "mcpServers": {} }),
            root,
        };
        rig.judge(judge);
        rig
    }

    /// 가짜 오퍼레이터를 (다시) 놓는다. 온 물음은 `asked/` 에 하나씩 적힌다.
    pub fn judge(&self, judge: Judge) {
        let act = match judge {
            Judge::Missing => {
                let _ = std::fs::remove_file(&self.op);
                return;
            }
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
                "#!/bin/sh\n[ \"$1 $2\" = 'hook pretool' ] || exit 0\nf=$(mktemp '{}/XXXXXX')\ncat > \"$f\"\n{act}\n",
                asked.display()
            ),
        );
    }

    /// 로그인 자리에 심는 값 — 진짜가 아니고 시험마다 다르다(나란히 도는 시험의 것과 섞이지 않게).
    pub fn planted(&self) -> String {
        format!("contract-planted-{}", self.session)
    }

    /// 판정에 온 물음들.
    pub fn asked(&self) -> Vec<Value> {
        std::fs::read_dir(self.root.join("asked"))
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
        // 이 기기의 환경은 실행 파일을 찾을 PATH 만 넘긴다.
        let parent: BTreeMap<String, String> = [
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            ("HOME", self.home.to_string_lossy().into_owned()),
            ("TERM", "xterm-256color".into()),
            ("LANG", "en_US.UTF-8".into()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into();
        let screen = &adapter(harness).unwrap().screen;
        let mut opts = PtyTurnOptions::at(self.work.clone());
        opts.timeout_ms = TURN.as_millis() as u64;
        opts.inject = Some(InjectPrompt {
            text: GO.to_owned(),
            ready_pattern: Some(screen.ready.clone()),
            gate_pattern: Some(screen.gate.clone()),
            unsent_hint: screen.unsent_hint.cloned(),
            ready_timeout_ms: 25_000,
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
                &base,
                PtyTurnArgs {
                    lane_env: &lane,
                    keys: None,
                    mcp_config_path: &mcp.to_string_lossy(),
                    parent_env: &parent,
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

impl Drop for Rig {
    fn drop(&mut self) {
        if std::env::var_os("HARKROOM_CONTRACT_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
