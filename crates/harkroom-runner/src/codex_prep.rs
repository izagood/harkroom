//! codex 턴 직전 준비(c1) — 정본 `mentionTurn.ts` 의 `deps.syncCodexAuth`(2661)·`deps.sweepCodexRules`(1694).
//!
//! 1. 그 턴의 codex 홈(계정마다의 홈, 계정이 없으면 계정 없는 홈)의 로그인 링크를 맞춘다(lane 러너는 안 한다 — 로그인이
//!    아니라 그 턴 키로 돈다). **실패해도 턴을 죽이지 않는다** — 앞서 건 링크가 남아 그 로그인으로 돈다(정본과 같음).
//! 2. 남은 승인 명령 규칙 파일을 지운다(security F1) — Rust 러너는 아직 규칙 파일을 쓰지 않는다(`prepareCodexRules` 는 c2).
//!    잰 판 밖이면 지우고, 지우다 실패하면 턴을 띄우지 않는다(정본은 await 가 던진다).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::adapter::AgentHarness;
use crate::codex_rules::{
    CodexHookListEntry, CodexRulesDeps, CodexRulesError, ListHooksError, ListHooksOpts,
    PrepareCodexRules, codex_rules_path, list_codex_hooks, prepare_codex_rules, sweep_codex_rules,
};
use crate::config::Env;
use std::sync::Arc;

/// 러너 하나의 codex 홈 자리.
#[derive(Clone, Debug)]
pub struct CodexPrep {
    /// 격리 `CODEX_HOME`.
    pub home: PathBuf,
    /// 턴마다 활성 계정 링크를 맞추나(lane 러너는 `false`).
    pub sync_auth: bool,
    /// 활성 계정 자리를 읽을 러너 env(`HARKROOM_OPERATOR_ROOT` 등).
    pub env: Env,
    /// 이 턴이 쓰기로 정한 로그인([`CodexPrep::for_turn`] 이 채운다). `None` 은 아직 턴에 묶이지 않은 러너 자리.
    pub pin: Option<CodexPin>,
}

/// 턴 하나가 쓰는 로그인(security S5) — 턴을 만들 때 한 번 정하고, 그 뒤 활성 계정이 바뀌어도 이 턴은 바꾸지 않는다.
#[derive(Clone, Debug)]
pub struct CodexPin {
    /// 계정 이름. `None` 은 계정 없는 홈(시스템 기본 로그인).
    pub account: Option<String>,
    /// 계정 없는 홈(`<state>/codex-home`) — 계정마다의 홈 뿌리와 같이 쓰는 `sessions` 가 여기서 나온다.
    pub base: PathBuf,
    /// 계정 축의 풀 계정(C1b) — `(풀, 계정 폴더)`. 있으면 `account` 는 그 풀 안 계정 이름이고, 홈은
    /// `codex-pool-homes/<풀>/<계정>` 이며 로그인 원본은 그 계정 폴더의 `auth.json` 이다(`active.json` 을 읽지 않는다).
    pub pool: Option<(String, PathBuf)>,
}

impl CodexPrep {
    /// 이 턴의 codex 홈을 정한다(security S5) — **지금 활성인 계정**의 홈(`<state>/codex-homes/<계정>`)을 준비해 돌려준다.
    /// 활성 계정이 없으면 계정 없는 홈을 시스템 로그인에 맞춰 그대로 쓴다. lane 러너(`sync_auth == false`)는 손대지 않는다.
    /// `Err` 면 codex 턴을 띄우지 않는다(부르는 쪽이 홈을 비워 `codex_home_missing` 으로 막는다).
    pub fn for_turn(&self, log: &dyn Fn(&str)) -> Result<CodexPrep, String> {
        if !self.sync_auth {
            return Ok(self.clone());
        }
        let base = match &self.pin {
            Some(p) => p.base.clone(),
            None => self.home.clone(),
        };
        let account = crate::codex_home::codex_auth_source(&self.env).account;
        let mut turn = CodexPrep {
            home: base.clone(),
            sync_auth: true,
            env: self.env.clone(),
            pin: Some(CodexPin {
                account,
                base,
                pool: None,
            }),
        };
        turn.home = turn.sync_pinned(log).map_err(|e| e.to_string())?;
        Ok(turn)
    }

    /// 이 시도의 codex 홈을 계정 축의 풀 계정으로 정한다(C1b) — 시도마다 부른다. 계정이 바뀌면 홈도 그 계정 홈으로 바뀐다.
    /// lane 러너(`sync_auth == false`)는 풀 계정을 받지 않는다(`Err`). `Err` 면 그 시도를 띄우지 않는다.
    pub fn for_pool_account(
        &self,
        pool: &str,
        account: &str,
        account_dir: &std::path::Path,
        log: &dyn Fn(&str),
    ) -> Result<CodexPrep, String> {
        if !self.sync_auth {
            return Err("lane 러너는 codex 풀 계정으로 돌지 않는다".into());
        }
        let base = match &self.pin {
            Some(p) => p.base.clone(),
            None => self.home.clone(),
        };
        let mut turn = CodexPrep {
            home: base.clone(),
            sync_auth: true,
            env: self.env.clone(),
            pin: Some(CodexPin {
                account: Some(account.to_string()),
                base,
                pool: Some((pool.to_string(), account_dir.to_path_buf())),
            }),
        };
        turn.home = turn.sync_pinned(log).map_err(|e| e.to_string())?;
        Ok(turn)
    }

    /// 묶인 로그인으로 그 홈을 맞춘다 — 계정 홈의 링크는 그 계정만, 계정 없는 홈은 시스템 로그인만 가리킨다.
    fn sync_pinned(
        &self,
        log: &dyn Fn(&str),
    ) -> Result<PathBuf, crate::codex_home::CodexHomeError> {
        let Some(pin) = &self.pin else {
            return Ok(self.home.clone());
        };
        match &pin.account {
            Some(account) => {
                use crate::codex_home::AuthFileFix;
                let (home, fix) = match &pin.pool {
                    Some((pool, dir)) => crate::codex_home::ensure_codex_pool_account_home(
                        &pin.base, pool, account, dir,
                    )?,
                    None => {
                        crate::codex_home::ensure_codex_account_home(&pin.base, account, &self.env)?
                    }
                };
                match fix {
                    AuthFileFix::None => {}
                    AuthFileFix::WroteBack => log(
                        "[codexHome] 계정 홈의 auth.json 이 일반 파일이었다 — 그 계정 원본에 되써 넣고 로그인 링크로 되돌렸다",
                    ),
                    AuthFileFix::Discarded => log(
                        "[codexHome] 계정 홈의 auth.json 이 일반 파일이었다 — 버리고 그 계정의 로그인 링크로 되돌렸다",
                    ),
                }
                Ok(home)
            }
            None => {
                crate::codex_home::sync_codex_system_auth(&pin.base, &self.env)?;
                Ok(pin.base.clone())
            }
        }
    }

    /// 턴 직전 차례. `Err` 면 턴을 띄우지 않는다.
    pub fn run(&self, deps: &dyn CodexRulesDeps) -> Result<(), String> {
        self.sync_link("mentionTurn", &|l| deps.log(l));
        sweep_codex_rules(&self.home)
            .map_err(|e| format!("codex 규칙 파일을 지우지 못했다: {}", e.kind()))
    }
}

impl CodexPrep {
    /// 이 자리의 로그인 링크를 맞춘다(`sync_auth` 일 때만). 멘션 턴과 새 터미널 턴이 같이 쓴다.
    /// **실패는 경고만** — 앞서 건 링크가 남아 그 로그인으로 돈다(정본 `syncCodexAuth().catch(warn)`).
    ///
    /// 턴에 묶인 자리([`CodexPrep::for_turn`])는 **그 턴의 로그인으로만** 맞춘다(security S5) — 활성 계정을 다시 읽지 않는다.
    /// 턴에 묶이지 않은 자리는 계정 없는 홈이다 — 시스템 로그인에만 맞추고, 활성 계정으로 돌리지 않는다.
    pub fn sync_link(&self, tag: &str, log: &dyn Fn(&str)) {
        if !self.sync_auth {
            return;
        }
        let res = match self.pin {
            Some(_) => self.sync_pinned(log).map(|_| ()),
            None => crate::codex_home::sync_codex_system_auth(&self.home, &self.env),
        };
        if let Err(e) = res {
            log(&format!(
                "[{tag}] codex 계정 링크 갱신 실패 — 직전 링크로 돈다: {e}"
            ));
        }
    }
}

/// API 키 연결 러너의 codex 홈(`<state>/codex-provider-lane`). claude lane 폴더와 같은 검사로 만든다(security #2141 조건) —
/// 링크·폴더 아님·남의 소유면 거절한다(lane 키와 링크 너머 로그인이 섞이지 않게).
pub fn codex_lane_home(state_dir: &Path) -> std::io::Result<PathBuf> {
    let home = state_dir.join("codex-provider-lane");
    crate::account_lane::ensure_lane_dir(&home)?;
    Ok(home)
}

/// 한 러너의 codex 턴 준비 묶음 — 홈 자리와 바깥(판·hook 목록) 손잡이.
#[derive(Clone)]
pub struct CodexTurn {
    pub prep: CodexPrep,
    pub deps: Arc<dyn CodexRulesDeps + Send + Sync>,
}

impl CodexTurn {
    /// 이 시도의 풀 계정으로 묶은 준비 묶음(C1b) — 홈만 바뀌고 바깥 손잡이는 같다.
    pub fn for_pool_account(
        &self,
        pool: &str,
        account: &str,
        account_dir: &Path,
        log: &dyn Fn(&str),
    ) -> Result<CodexTurn, String> {
        Ok(CodexTurn {
            prep: self
                .prep
                .for_pool_account(pool, account, account_dir, log)?,
            deps: Arc::clone(&self.deps),
        })
    }

    /// 턴 직전(모든 codex 턴): 로그인 링크 맞추기 + 남은 규칙 지우기.
    pub fn before_turn(&self) -> Result<(), String> {
        self.prep.run(self.deps.as_ref())
    }

    /// 승인 명령 규칙·hook(c2, 정본 `prepareCodexRules`) — 열쇠 있는 auto 턴에만 부른다. `rules`·`reach` 는 **서버 승인 목록**
    /// (`tool_rule_sets` → `safe_tool_allows`)이다. 규칙을 쓰면 그 턴의 hook 판정 값(`HARKROOM_CODEX_HOOK_SPEC`)을 돌려준다.
    /// 둘째 값은 codex 가 승인 요청 hook(`PermissionRequest`)을 신뢰하는가 — 참일 때만 그 턴을 `on-request` 로 띄운다.
    pub fn rules(
        &self,
        workspace_dir: &Path,
        rules: &[String],
        reach: Option<&[String]>,
        operator_bin: &str,
    ) -> Result<(Option<String>, bool), CodexRulesError> {
        let ready = prepare_codex_rules(
            &PrepareCodexRules {
                codex_home: &self.prep.home,
                workspace_dir,
                operator_bin,
                rules,
                reach,
            },
            self.deps.as_ref(),
        )?;
        Ok((
            ready.env.get(crate::turn_env::CODEX_HOOK_SPEC_ENV).cloned(),
            ready.approval_hook,
        ))
    }

    /// 시도가 끝나면 규칙 파일을 지운다(c2) — 다음 턴은 그 턴의 서버 목록으로 다시 쓴다. hook(`hooks.json`)은 고정 명령이라 둔다
    /// (판정 값이 없는 턴의 hook 은 막는다).
    pub fn end_turn(&self) {
        let p = codex_rules_path(&self.prep.home);
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => self.deps.log(&format!(
                "[codexRules] 턴 뒤 규칙 파일을 지우지 못했다: {}",
                e.kind()
            )),
        }
    }
}

/// 실물 — `codex --version` 을 시한 안에서 묻고, hook 목록은 codex 자신(`app-server` 의 `hooks/list`)에게 묻는다.
pub struct SystemCodexDeps {
    path: String,
    home: PathBuf,
    /// 러너 codex 홈 — 판 묻기의 `CODEX_HOME`(codex 는 `--version` 에도 `$CODEX_HOME/tmp/arg0` 를 쓴다. 없으면 사람 `~/.codex`).
    codex_home: PathBuf,
}

impl SystemCodexDeps {
    pub fn new(base_path: Option<&str>, home: &Path, codex_home: &Path) -> Self {
        SystemCodexDeps {
            path: crate::turn_env::harness_path(AgentHarness::Codex, base_path, home),
            home: home.to_path_buf(),
            codex_home: codex_home.to_path_buf(),
        }
    }

    /// `codex --version` 을 물을 env — PATH·HOME·러너 `CODEX_HOME` 셋뿐.
    pub fn version_env(&self) -> Env {
        [
            ("PATH".to_string(), self.path.clone()),
            ("HOME".to_string(), self.home.to_string_lossy().into_owned()),
            (
                "CODEX_HOME".to_string(),
                self.codex_home.to_string_lossy().into_owned(),
            ),
        ]
        .into()
    }
}

impl CodexRulesDeps for SystemCodexDeps {
    fn version(&self) -> Option<String> {
        let bin = crate::pty_proc::resolve_executable("codex", Some(&self.path))?;
        let env = self.version_env();
        crate::pi_home::run_capped_with(
            &bin,
            &["--version".to_string()],
            &env,
            Path::new("/"),
            4096,
            Duration::from_secs(10),
        )
        .ok()
    }

    fn list_hooks(
        &self,
        codex_home: &Path,
        cwd: &Path,
    ) -> Result<Vec<CodexHookListEntry>, ListHooksError> {
        let Some(bin) = crate::pty_proc::resolve_executable("codex", Some(&self.path)) else {
            return Err(ListHooksError::Failed);
        };
        list_codex_hooks(&ListHooksOpts {
            codex_bin: &bin,
            codex_home,
            cwd,
            path: &self.path,
            home: Some(&self.home),
            timeout: Duration::from_secs(20),
        })
    }

    fn log(&self, line: &str) {
        eprintln!("{line}");
    }
}

#[cfg(test)]
#[path = "codex_prep_tests.rs"]
mod tests;
