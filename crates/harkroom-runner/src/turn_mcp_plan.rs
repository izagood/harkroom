//! 턴 환경 계획의 둘째 조각(B4-2e5b-2). 정본 `mentionTurn.ts` 1571~1606·1681~1701 의 조립 절반.
//!
//! - [`opencode_lane_agent_for`]·[`opencode_lane_agent_verified`]: opencode API 키 연결 auto 턴이 뜰 채널별 lane 에이전트 이름과,
//!   설정을 쓴 뒤 그 칸이 지금 규칙과 같은지 확인(security U2 — 못 맞추면 `lane_setup` 으로 띄우지 않는다).
//! - [`turn_readonly_tools`]: 허용 도구 목록으로 읽기 전용을 거는 하네스(omp·pi)의 `--tools` 값.
//! - [`turn_mcp_plan`]: 턴 열쇠를 낼지, 그 턴의 MCP 설정 경로(턴 열쇠 칸·lane 칸·기본)와 opencode 턴 설정 파일.
//!
//! `build_turn_command` 호출과 표식 파일 심기는 부르는 쪽(턴 루프 조각) 몫이다.
//!
//! **열쇠 값**: [`TurnMcpPlan`] 의 `Debug` 는 [`TurnKeys`] 의 가림을 그대로 쓴다. 이 모듈은 열쇠 값을 로그에 쓰지 않는다.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::adapter::{
    AgentHarness, MentionPermission, ReadonlyTools, TurnKeyDelivery, XdgApp, readonly_tools_for,
    turn_key_delivery_of, uses_xdg_home,
};
use crate::omp_home::omp_readonly_tool_list;
use crate::opencode_home::{
    opencode_config_file, opencode_lane_agent_matches_text, opencode_lane_agent_name,
};
use crate::pi_home::readonly_tool_list;
use crate::provider_lane::{
    LaneFileError, ProviderLaneError, lane_scrubs_subprocess_env, write_opencode_turn_mcp_config,
    write_turn_mcp_config,
};
use crate::rest::{TurnKeys, issue_turn_keys};

/// 정본 1572: opencode 계열(XDG 홈) API 키 연결 **auto** 턴만 채널별 lane 에이전트로 뜬다. 채널 id 가 이름 문법 밖이면 None.
pub fn opencode_lane_agent_for(
    provider_lane: bool,
    harness: AgentHarness,
    permission: MentionPermission,
    channel_id: &str,
) -> Option<String> {
    if provider_lane && uses_xdg_home(harness) && permission == MentionPermission::Auto {
        opencode_lane_agent_name(channel_id)
    } else {
        None
    }
}

/// 정본 `opencodeLaneAgentMatches` + 1577~1579: 쓴 설정 파일의 그 채널 칸이 primary 이고 `bash` 표가 지금 규칙과 같아야 띄운다.
/// 파일을 못 읽거나 해석 못 하거나 다르면 `lane_setup` — 거둔 규칙이 남은 칸으로 돌지 않게(security U2).
pub fn opencode_lane_agent_verified(
    opencode_home: &Path,
    channel_id: &str,
    tool_allows: &[impl AsRef<str>],
    app: &XdgApp,
) -> Result<(), ProviderLaneError> {
    let ok = fs::read_to_string(opencode_config_file(opencode_home, app))
        .is_ok_and(|text| opencode_lane_agent_matches_text(&text, channel_id, tool_allows));
    if ok {
        Ok(())
    } else {
        Err(ProviderLaneError::new("lane_setup"))
    }
}

/// 정본 1590~1606: 읽기 전용 턴의 닫힌 도구 목록. 허용 목록을 쓰지 않는 하네스나 읽기 전용이 아닌 턴은 None.
///
/// - 글롭이 먹는 하네스(omp, `list` 없음)는 묻지 않는다 — 서버 이름으로 좁힌 글롭이 곧 목록이다(security R).
/// - 이름을 다 적어야 하는 하네스(pi)는 `discover` 로 하네스에게 MCP 도구 이름을 묻는다(인자는 그 하네스의 목록 명령 인자).
///   못 받았거나 서버 하나라도 비면 경고 한 줄을 남기고 **내장 읽기 도구만** 연다 — 답할 길을 잃는 쪽이 쓰기가 열리는 쪽보다 낫다.
pub fn turn_readonly_tools<F>(
    key: &str,
    harness: AgentHarness,
    permission: MentionPermission,
    discover: F,
) -> Option<String>
where
    F: FnOnce(&[&'static str]) -> Option<BTreeMap<String, Vec<String>>>,
{
    if permission != MentionPermission::Readonly {
        return None;
    }
    let spec: ReadonlyTools = readonly_tools_for(harness)?;
    let Some(list_args) = spec.list else {
        return Some(omp_readonly_tool_list(&spec));
    };
    let discovered = discover(list_args);
    let missing = match &discovered {
        None => true,
        Some(d) => spec
            .mcp_servers
            .iter()
            .any(|s| d.get(*s).is_none_or(Vec::is_empty)),
    };
    if missing {
        // 도구 이름은 서버가 준 공개 이름뿐이라 그대로 남긴다(정본과 같다). 경로·열쇠는 없다.
        eprintln!(
            "[mentionTurn] {key}: {harness:?} 읽기 전용 — MCP 도구 이름을 못 받아 내장 읽기 도구만 연다 ({discovered:?})"
        );
    }
    Some(readonly_tool_list(&spec, discovered.as_ref()))
}

/// [`turn_mcp_plan`] 의 입력. **`Debug` 는 러너 env·lane env 의 값을 싣지 않는다**(손으로 짠다 — 이름만).
#[derive(Clone, Copy)]
pub struct TurnMcpInput<'a> {
    pub harness: AgentHarness,
    /// 서버에 턴 열쇠를 맡길 길이 있는가(정본 `deps.harkroom.registerTurnKeys` 가 있는가).
    pub can_register_turn_keys: bool,
    /// lane 이 그 턴에 준 env(없으면 lane 턴이 아니다). opencode lane 턴 파일(`OPENCODE_CONFIG`)을 여기서 읽는다.
    pub provider_env: Option<&'a BTreeMap<String, String>>,
    pub state_dir: &'a Path,
    /// 오퍼레이터가 쓴 기본 MCP 설정.
    pub mcp_config_path: &'a Path,
    pub turn_id: &'a str,
    /// 러너 env — 턴 열쇠가 없는 lane 턴의 브릿지 값을 lane 전용 MCP 설정 `env` 칸에 옮길 때만 읽는다.
    pub runner_env: &'a BTreeMap<String, String>,
    /// 서버가 맡은 MCP — 턴 MCP 설정 파일을 받는 하네스(claude)에만 얹는다. 그 밖의 하네스는 공용 설정에 이 도구가 없어 없이 뜬다.
    pub server_mcp: Option<&'a crate::turn_server_mcp::ServerMcp>,
}

impl std::fmt::Debug for TurnMcpInput<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnMcpInput")
            .field("harness", &self.harness)
            .field("can_register_turn_keys", &self.can_register_turn_keys)
            .field(
                "provider_env",
                &self.provider_env.map(crate::turn_env::EnvNames),
            )
            .field("state_dir", &self.state_dir)
            .field("mcp_config_path", &self.mcp_config_path)
            .field("turn_id", &self.turn_id)
            .field("runner_env", &crate::turn_env::EnvNames(self.runner_env))
            .field("server_mcp", &self.server_mcp)
            .finish()
    }
}

/// 턴 열쇠와 그 턴의 MCP 설정 자리.
#[derive(Debug)]
pub struct TurnMcpPlan {
    /// 낸 턴 열쇠. 맡기기(`register_turn_keys`)는 띄우기 바로 앞에서 부르는 쪽이 한다.
    pub turn_keys: Option<TurnKeys>,
    /// `build_turn_command` 의 `mcp_config_path` 칸.
    pub mcp_config_path: PathBuf,
    /// opencode 턴 설정 파일(다리 열쇠를 실은 것). lane 턴이면 lane 턴 파일 그 자체다.
    pub opencode_turn_config: Option<PathBuf>,
    /// 이 턴이 새로 만든 opencode 턴 설정 — 턴이 끝나면 부르는 쪽이 지운다. lane 턴 파일은 lane 이 치우므로 들지 않는다.
    pub owned_turn_config: Option<PathBuf>,
    /// API 키 연결 claude 턴의 셸 env 파일([`crate::lane_shell_env`]) — 턴이 끝나면 지운다. 되돌릴 값이 없으면 없다.
    pub lane_shell_env: Option<PathBuf>,
}

/// 정본 1683~1701·1729~1732. 순서: 턴 열쇠(맡길 길과 하네스의 전달 길이 다 있을 때만) → 열쇠 전달 길에 따라
/// 턴 MCP 설정(claude 계열) 또는 opencode 턴 설정 → 둘 다 아니면 lane 이 env 를 걷는 하네스는 lane 전용 MCP 설정, 그 밖은 기본.
pub fn turn_mcp_plan(i: &TurnMcpInput<'_>) -> Result<TurnMcpPlan, LaneFileError> {
    let delivery = turn_key_delivery_of(i.harness);
    let turn_keys = (i.can_register_turn_keys && delivery.is_some()).then(issue_turn_keys);
    let lane = i.provider_env.is_some();
    // API 키 연결 pi 턴은 턴 열쇠 없이 띄우지 않는다 — 다리가 러너 링크 열쇠로 붙는 길을 남기지 않는다(정본 `mentionTurn.ts` 1582,
    // claude lane 과 같은 꼴). 파일을 쓰기 전에 닫는다.
    // omp(lane 전용)도 같다.
    if lane
        && (crate::adapter::uses_pi_home(i.harness) || crate::adapter::uses_omp_home(i.harness))
        && turn_keys.is_none()
    {
        return Err(ProviderLaneError::new("turn_key_missing").into());
    }

    let turn_mcp_config = match (&turn_keys, delivery) {
        (Some(k), Some(TurnKeyDelivery::McpConfigEnv)) => Some(write_turn_mcp_config(
            i.state_dir,
            i.mcp_config_path,
            i.turn_id,
            &k.bridge,
            lane && lane_scrubs_subprocess_env(i.harness),
            i.server_mcp,
        )?),
        _ => None,
    };

    let lane_turn_file: Option<PathBuf> = i
        .provider_env
        .and_then(|e| {
            e.get(
                crate::provider_lane::lane_turn_file_env_name(i.harness)
                    .unwrap_or("OPENCODE_CONFIG"),
            )
        })
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let opencode_turn_config = match (&turn_keys, delivery) {
        (Some(k), Some(TurnKeyDelivery::TurnConfigEnv)) => Some(write_opencode_turn_mcp_config(
            i.state_dir,
            i.mcp_config_path,
            i.turn_id,
            &k.bridge,
            lane_turn_file.as_deref(),
        )?),
        _ => None,
    };
    let owned_turn_config = opencode_turn_config
        .as_ref()
        .filter(|p| lane_turn_file.as_ref() != Some(*p))
        .cloned();

    let mcp_config_path = match turn_mcp_config {
        Some(p) => p,
        // env 를 걷는 lane 턴(claude)은 턴 열쇠 MCP 설정으로만 브릿지가 붙는다 — 없으면 띄우지 않는다(정본 `turn_key_missing`, L3c-3c).
        // 옛 대체 길은 러너 링크 secret 을 파일에 실었다.
        None if lane && lane_scrubs_subprocess_env(i.harness) => {
            return Err(ProviderLaneError::new("turn_key_missing").into());
        }
        None => crate::mcp_away::config_file(i.state_dir, i.mcp_config_path)?,
    };

    let lane_shell_env = match i.provider_env {
        Some(env) if lane_scrubs_subprocess_env(i.harness) => {
            crate::lane_shell_env::write_shell_env(i.state_dir, i.turn_id, env)?
        }
        _ => None,
    };

    Ok(TurnMcpPlan {
        turn_keys,
        mcp_config_path,
        opencode_turn_config,
        owned_turn_config,
        lane_shell_env,
    })
}

/// 이 턴이 만든 설정 파일(다리 열쇠가 든 턴 MCP 설정 `turn-mcp/<turn_id>.json`·opencode 턴 설정)을 **턴 끝에 지운다**
/// (정본 `rm(turnMcpConfig)`, 턴 연결 nit ⑦ `owned_turn_config`). 어느 길로 끝나든(막힘·준비 실패·패닉) `Drop` 이 한 번 지운다.
/// 일반 파일만 지운다 — 링크·디렉터리는 건드리지 않는다. 로그에는 경로만 남긴다(값은 없다).
pub struct TurnFiles {
    paths: Vec<PathBuf>,
}

impl TurnFiles {
    pub fn of(plan: &TurnMcpPlan, state_dir: &Path, turn_id: &str) -> Self {
        let mut paths = Vec::new();
        if name_ok_for_file(turn_id) {
            let turn_cfg = state_dir
                .join(crate::provider_lane::TURN_MCP_DIR)
                .join(format!("{turn_id}.json"));
            if plan.mcp_config_path == turn_cfg {
                paths.push(turn_cfg);
            }
        }
        if let Some(p) = &plan.owned_turn_config {
            paths.push(p.clone());
        }
        paths.extend(plan.lane_shell_env.clone());
        Self { paths }
    }

    /// 지금 지운다(두 번째 부름은 할 일이 없다). 지운 수를 돌려준다.
    pub fn remove_now(&mut self) -> usize {
        let mut n = 0;
        for p in self.paths.drain(..) {
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if !m.file_type().is_file() {
                continue;
            }
            match std::fs::remove_file(&p) {
                Ok(()) => n += 1,
                Err(e) => eprintln!(
                    "[mentionTurn] 턴 설정 파일을 지우지 못했다({}) — {:?}",
                    p.display(),
                    e.kind()
                ),
            }
        }
        n
    }
}

impl Drop for TurnFiles {
    fn drop(&mut self) {
        self.remove_now();
    }
}

fn name_ok_for_file(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(test)]
#[path = "turn_mcp_plan_tests.rs"]
mod tests;
