//! opencode·kilo 러너 홈 배선(o1) — 정본 `main.ts` 369~378(기동 때 모든 XDG 앱)·`readTurnMcp`(턴마다 그 하네스 앱).
//! 홈 만들기는 [`crate::opencode_ensure`] 가 하고, 여기는 언제·무엇으로 부를지만 정한다.

use std::path::{Path, PathBuf};

use serde_json::Map;

use crate::adapter::{XdgApp, all_xdg_apps};
use crate::opencode_ensure::{EnsureOpencodeHome, LaneHome, ensure_opencode_home};
use crate::opencode_home::{source_opencode_config, source_opencode_data};
use crate::pool_login::PoolPrepError;

/// 한 러너의 opencode 홈 자리.
#[derive(Clone, Debug)]
pub struct OpencodePrep {
    /// 러너 전용 XDG 루트(`<state>/opencode-home`).
    pub home: PathBuf,
    /// API 키 연결 러너인가 — 사람 설정·로그인을 물리지 않고 lane 블록을 쓴다.
    pub lane: bool,
    /// 오퍼레이터가 쓴 MCP 표(`HARKROOM_MCP_CONFIG`) — 매번 다시 읽는다(표가 바뀔 수 있다).
    pub mcp_config_path: PathBuf,
    /// 사람 설정·data 를 찾을 자리(러너 env 의 `XDG_CONFIG_HOME`·`XDG_DATA_HOME`, 없으면 홈 기본).
    pub user_xdg_config: Option<String>,
    pub user_xdg_data: Option<String>,
    pub user_home: PathBuf,
    /// lane 턴의 스킬 자리(정본 `runnerSkillsDir(agentStateDir)`).
    pub skills_dir: Option<PathBuf>,
    /// 풀 계정 홈인가(H11c-2 C k2) — 참이면 사람 설정에서 물려받는 `provider` 블록의 키 칸(`apiKey`·`{env:}`·`{file:}`)을 뺀다.
    /// [`Self::for_pool_account`] 만 켠다.
    pub pool_account: bool,
}

impl OpencodePrep {
    fn ensure_app(&self, app: &XdgApp, lane: Option<LaneHome<'_>>) -> Result<PathBuf, String> {
        let mcp: Map<String, serde_json::Value> =
            crate::turn_files::read_mcp_servers(&self.mcp_config_path)
                .map_err(|e| format!("MCP 표를 읽지 못했다: {e}"))?;
        let user_config_dir =
            source_opencode_config(self.user_xdg_config.as_deref(), &self.user_home, app)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
        let user_data_dir =
            source_opencode_data(self.user_xdg_data.as_deref(), &self.user_home, app);
        ensure_opencode_home(&EnsureOpencodeHome {
            opencode_home: &self.home,
            mcp_servers: &mcp,
            app,
            user_config_dir: &user_config_dir,
            user_data_dir: &user_data_dir,
            provider_lane: lane,
            strip_provider_secrets: self.pool_account,
        })
        .map_err(|e| e.to_string())
    }

    /// 풀 계정 하나의 홈(H11c-2 B2) — `<opencode-home 형제>/opencode-pool-homes/<풀>/<계정>`. 설정은 지금처럼 사람 설정에서
    /// `provider`·`model` 만 물려받고, 로그인(`auth.json`)만 **그 계정 폴더**(XDG 데이터 뿌리, 등록부 `opencode/auth.json`)에서
    /// 링크한다. 세션(`opencode.db`)도 그 홈 안이라 계정마다 따로다(사람 결정 ① 「계정별 세션」). lane 러너는 풀 계정으로 돌지 않는다.
    /// 풀·계정 이름은 경로 칸이 된다 — 계정 이름 문법 밖이면 거절(턴을 띄우지 않는다). 계정 폴더와 그 로그인 원본
    /// (`<앱>/auth.json`, opencode·kilo 둘 다)은 [`crate::pool_login::verify_pool_login`](H11c-2 C k1)을 지나야 한다 — 원본이 링크거나
    /// 계정 폴더가 계정 뿌리 밖이면 [`PoolPrepError::Login`](그 계정 표지). 사람 설정에서 물려받는 `provider` 블록의 키 칸은
    /// 풀 홈에서 뺀다(k2, [`crate::opencode_ensure`]). 홈은 [`Self::before_turn`] 이 짓는다.
    pub fn for_pool_account(
        &self,
        pool: &str,
        account: &str,
        account_dir: &Path,
    ) -> Result<OpencodePrep, PoolPrepError> {
        if self.lane {
            return Err("lane 러너는 opencode 풀 계정으로 돌지 않는다".into());
        }
        if !harkroom_accounts::is_account_name(pool) || !harkroom_accounts::is_account_name(account)
        {
            return Err("풀·계정 이름이 계정 이름 문법 밖이다".into());
        }
        let logins: Vec<String> = all_xdg_apps()
            .iter()
            .map(|a| format!("{}/auth.json", a.dir))
            .collect();
        let logins: Vec<&str> = logins.iter().map(String::as_str).collect();
        crate::pool_login::verify_pool_login(account_dir, pool, account, &logins)?;
        let root = opencode_pool_homes_root(&self.home);
        harkroom_os::privfs::create_dir_all_private(&root.join(pool)).map_err(|e| {
            PoolPrepError::Other(format!("opencode 풀 홈 뿌리를 만들지 못했다: {}", e.kind()))
        })?;
        Ok(OpencodePrep {
            home: root.join(pool).join(account),
            user_xdg_data: Some(account_dir.to_string_lossy().into_owned()),
            pool_account: true,
            ..self.clone()
        })
    }

    /// 기동 때 — 모든 XDG 앱(opencode·kilo)의 설정을 쓴다. lane 러너는 모델 없이 lane 블록만.
    pub fn boot(&self) -> Result<(), String> {
        for app in all_xdg_apps() {
            let lane = self.lane.then_some(LaneHome {
                model: None,
                skills_dir: None,
                channel: None,
            });
            self.ensure_app(&app, lane)?;
        }
        Ok(())
    }

    /// lane 러너의 그 앱 data 폴더에 로그인(`auth.json`, 링크든 파일이든)이 남아 있나(정본 `opencodeLaneLoginPresent`).
    pub fn lane_login_present(&self, app: &XdgApp) -> bool {
        let p = crate::opencode_home::opencode_dirs(&self.home)
            .xdg_data_home
            .join(app.dir)
            .join("auth.json");
        std::fs::symlink_metadata(p).is_ok()
    }

    /// 턴 직전 — 그 하네스 앱의 설정을 지금 MCP 표로 다시 쓴다. lane 러너면 그 턴의 모델·채널 칸까지(정본 `readTurnMcp`).
    pub fn before_turn(
        &self,
        app: &XdgApp,
        model: Option<&str>,
        channel: Option<(&str, &[String])>,
    ) -> Result<(), String> {
        let lane = self.lane.then_some(LaneHome {
            model,
            skills_dir: self.skills_dir.as_deref(),
            channel,
        });
        self.ensure_app(app, lane).map(|_| ())
    }
}

/// 풀 계정 홈의 뿌리(H11c-2 B2) — 계정 없는 홈(`<state>/opencode-home`)의 형제. 계정 없는 홈과 이름이 겹치지 않게 따로 둔다.
pub fn opencode_pool_homes_root(base_home: &Path) -> PathBuf {
    base_home
        .parent()
        .unwrap_or(Path::new("/"))
        .join("opencode-pool-homes")
}

#[cfg(test)]
#[path = "opencode_prep_tests.rs"]
mod tests;
