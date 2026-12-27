//! pi 러너 홈 배선(p2) — 정본 `main.ts` 382~386(기동 때)·`readTurnMcp`(턴마다 `ensurePiHome`).
//! 홈 만들기는 [`crate::pi_home::ensure_pi_home`] 이 하고, 여기는 언제·무엇으로 부를지만 정한다.
//!
//! - 보통 러너: `<state>/pi-home` — 사람 `auth.json`·`models.json` 을 링크하고 기본 제공자·모델만 고른다.
//! - API 키 연결(lane) 러너: `<state>/pi-provider-lane` — 사람 것을 하나도 물려받지 않는다. 폴더는 claude·codex lane 과
//!   같은 검사(`ensure_lane_dir` — 링크·폴더 아님·남의 소유면 거절)로 만든다. 턴마다 쓰는 스레드 홈은 `pi_lane`.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::pi_home::{LINKED_FILES, ensure_pi_home_with};
use crate::pool_login::PoolPrepError;

/// 한 러너의 pi 홈 자리.
#[derive(Clone, Debug)]
pub struct PiPrep {
    /// 러너 전용 pi 루트(`<state>/pi-home` 또는 lane 이면 `<state>/pi-provider-lane`).
    pub home: PathBuf,
    /// API 키 연결 러너인가 — 사람 설정·로그인·제공자를 물려받지 않는다.
    pub lane: bool,
    /// 오퍼레이터가 쓴 MCP 표(`HARKROOM_MCP_CONFIG`) — 매번 다시 읽는다(표가 바뀔 수 있다).
    pub mcp_config_path: PathBuf,
    /// 사람 pi 상태 루트(`PI_CODING_AGENT_DIR`, 없으면 `~/.pi/agent`). 읽기·링크 대상으로만 쓴다.
    pub source_dir: PathBuf,
    /// 로그인·제공자(`auth.json`·`models.json`)를 링크할 폴더(H11c-2 B3) — 풀 계정 홈이면 **그 계정 폴더**. `None` 이면 `source_dir`.
    pub login_dir: Option<PathBuf>,
}

/// 보통 러너의 pi 루트(정본 `piHomeDir`).
pub fn pi_home_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("pi-home")
}

/// lane 러너의 pi 루트(정본 `providerLanePiDir`). lane 폴더 검사를 지나야 돌려준다.
pub fn pi_lane_root(state_dir: &Path) -> std::io::Result<PathBuf> {
    let home = state_dir.join("pi-provider-lane");
    crate::account_lane::ensure_lane_dir(&home)?;
    Ok(home)
}

impl PiPrep {
    /// 지금 MCP 표로 루트를 맞춘다(멱등). 기동 때·pi 턴 직전에 부른다.
    pub fn ensure(&self) -> Result<PathBuf, String> {
        let mcp: Map<String, Value> = crate::turn_files::read_mcp_servers(&self.mcp_config_path)
            .map_err(|e| format!("MCP 표를 읽지 못했다: {e}"))?;
        ensure_pi_home_with(
            &self.home,
            &mcp,
            &self.source_dir,
            self.login_dir.as_deref().unwrap_or(&self.source_dir),
            self.lane,
        )
        .map_err(|e| e.to_string())
    }

    /// 풀 계정 하나의 홈(H11c-2 B3) — `<pi-home 형제>/pi-pool-homes/<풀>/<계정>`. 설정은 지금처럼 사람 pi 상태 루트에서
    /// `defaultProvider`·`defaultModel` 만 물려받고, 로그인·제공자(`auth.json`·`models.json`)는 **그 계정 폴더**(등록부
    /// `PI_CODING_AGENT_DIR` 뿌리)에서만 링크한다. 세션(`sessions/`)도 그 홈 안이라 계정마다 따로다(사람 결정 ① 「계정별 세션」).
    /// lane 러너는 풀 계정으로 돌지 않는다. 풀·계정 이름은 경로 칸이 된다 — 계정 이름 문법 밖이면 거절(턴을 띄우지 않는다).
    /// 계정 폴더와 그 로그인·제공자 원본은 [`crate::pool_login::verify_pool_login`](H11c-2 C k1)을 지나야 한다 — 원본이 링크거나
    /// 계정 폴더가 계정 뿌리 밖이면 [`PoolPrepError::Login`](그 계정 표지). `models.json` 의 `apiKey`·`headers` 값이나 `auth.json`
    /// 의 `api_key` 자격 `key` 가 리터럴이 아니어도(`$VAR`·`!명령`, k2-pi) 같다. 홈은 [`Self::ensure`] 가 짓는다.
    pub fn for_pool_account(
        &self,
        pool: &str,
        account: &str,
        account_dir: &Path,
    ) -> Result<PiPrep, PoolPrepError> {
        if self.lane {
            return Err("lane 러너는 pi 풀 계정으로 돌지 않는다".into());
        }
        if !harkroom_accounts::is_account_name(pool) || !harkroom_accounts::is_account_name(account)
        {
            return Err("풀·계정 이름이 계정 이름 문법 밖이다".into());
        }
        crate::pool_login::verify_pool_login(account_dir, pool, account, &LINKED_FILES)?;
        // k2-pi — 계정 auth.json 의 api_key `key`·models.json 의 키 칸이 env 치환·명령 꼴이면 띄우지 않는다(pi 1.4.0 이 푼다).
        crate::pool_login::verify_pi_login_literal(account_dir)?;
        let root = pi_pool_homes_root(&self.home);
        harkroom_os::privfs::create_dir_all_private(&root.join(pool)).map_err(|e| {
            PoolPrepError::Other(format!("pi 풀 홈 뿌리를 만들지 못했다: {}", e.kind()))
        })?;
        Ok(PiPrep {
            home: root.join(pool).join(account),
            login_dir: Some(account_dir.to_path_buf()),
            ..self.clone()
        })
    }
}

/// 풀 계정 홈의 뿌리(H11c-2 B3) — 계정 없는 홈(`<state>/pi-home`)의 형제. 계정 없는 홈·lane 루트와 이름이 겹치지 않게 따로 둔다.
pub fn pi_pool_homes_root(base_home: &Path) -> PathBuf {
    base_home
        .parent()
        .unwrap_or(Path::new("/"))
        .join("pi-pool-homes")
}

#[cfg(test)]
#[path = "pi_prep_tests.rs"]
mod tests;
