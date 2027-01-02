//! claude 계정 풀의 **해석**(L3c-3a) — TS `packages/shared/src/claudeAccountLane.ts`(와 그것이 부르는
//! `claudePools.ts`·`operatorRoots.ts::claudePoolsFilePath`)의 Rust 판.
//!
//! 러너가 어느 계정으로 도는지(`load_claude_account_lane`)와 오퍼레이터가 「이 에이전트가 계정 풀로 도는가」
//! (`claude_account_use`)를 **같은 함수**로 판정하려고 공용 crate 로 둔다 — 판정을 베껴 두면 한쪽만 바뀌는 날
//! 에이전트가 다른 계정·과금으로 조용히 돈다.
//!
//! 정본은 TS 다. `golden/lane.json` 은 TS 함수를 **실행해서** 만든 값이고(`packages/shared/test/claudeAccountLaneGolden.test.ts`),
//! `tests/lane_golden.rs` 가 같은 입력으로 이 판을 돌려 한 칸이라도 다르면 실패한다. TS 의 버릇(순서 env 의 겹친 이름,
//! `order` 의 겹친 이름이 그대로 두 번 나오는 것, 커뮤니티 뿌리가 틀리면 해석은 암묵 풀로·판정은 `unreadable` 로 가는 것)도
//! 그대로 옮겼다 — 고치려면 TS 와 같이 고친다.
//!
//! 아직 아무 데도 붙이지 않았다(러너 연결은 L3c-3b, 오퍼레이터 판정은 L3c-3e).

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

pub mod claude_config_edit;
pub mod claude_config_lock;
mod extra;
mod migrate;
mod pool_env;
pub mod reset_time;
pub mod tz;
pub use extra::{EXTRA_HARNESSES, EXTRA_HARNESSES_ENV, extra_harnesses_enabled, harness_open};
pub use migrate::{MigrateOutcome, legacy_store_dir, migrate_legacy_layout};
pub use pool_env::{
    ACCOUNT_POOL_ENV, ACCOUNT_POOL_ENV_ALIAS, PoolEnvConflict, account_harness_of_server,
    forced_pool_env,
};

/// TS `CLAUDE_ACCOUNT_PATTERN`·`CLAUDE_POOL_NAME_PATTERN` = `^[a-z0-9-]{1,32}$`. 이 이름이 경로 세그먼트가 된다.
pub fn is_account_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// TS `MAX_AGENT_POOLS`.
pub const MAX_AGENT_POOLS: usize = 16;

/// TS `ClaudeAccount`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeAccount {
    pub name: String,
    /// 이 계정의 `CLAUDE_CONFIG_DIR`.
    pub config_dir: PathBuf,
    /// 이 계정이 든 풀. `None` 은 뿌리(암묵 풀)다 — TS 는 이때 `pool` 칸을 아예 싣지 않는다.
    pub pool: Option<String>,
}

/// TS `ClaudePoolLane` — 에이전트 풀 순서의 한 칸.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudePoolLane {
    pub pool: String,
    pub accounts: Vec<ClaudeAccount>,
}

/// TS `loadClaudeAccountLane` 의 반환값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeAccountLane {
    pub pool: Option<String>,
    pub accounts: Vec<ClaudeAccount>,
    /// 배정·기본 풀로 정해졌을 때만 있다(강제 풀·암묵 풀·없음은 `None`).
    pub chain: Option<Vec<ClaudePoolLane>>,
}

/// TS `claudeAccountUse` 의 반환값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeAccountUse {
    None,
    Pool,
    /// 닫힌 쪽 — 부르는 쪽은 이것도 「풀로 돈다」로 다룬다.
    Unreadable,
}

impl ClaudeAccountUse {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pool => "pool",
            Self::Unreadable => "unreadable",
        }
    }
}

/// `ClaudePoolsConfig` 중 해석에 쓰는 칸. `assign`(배정 기준)은 여기서 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PoolsConfig {
    pub default_pool: Option<String>,
    pub order: HashMap<String, Vec<String>>,
    pub agents: HashMap<String, Vec<String>>,
}

impl ClaudeAccount {
    /// TS 가 `JSON.stringify` 하는 모양(골든 대조용).
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".into(), json!(self.name));
        m.insert("configDir".into(), json!(self.config_dir.to_string_lossy()));
        if let Some(p) = &self.pool {
            m.insert("pool".into(), json!(p));
        }
        Value::Object(m)
    }
}

impl ClaudeAccountLane {
    /// TS 가 `JSON.stringify` 하는 모양(골든 대조용).
    pub fn to_json(&self) -> Value {
        let accounts =
            |a: &[ClaudeAccount]| Value::Array(a.iter().map(ClaudeAccount::to_json).collect());
        let mut m = Map::new();
        m.insert("pool".into(), json!(self.pool));
        m.insert("accounts".into(), accounts(&self.accounts));
        if let Some(chain) = &self.chain {
            m.insert(
                "chain".into(),
                Value::Array(
                    chain
                        .iter()
                        .map(|c| json!({ "pool": c.pool, "accounts": accounts(&c.accounts) }))
                        .collect(),
                ),
            );
        }
        Value::Object(m)
    }
}

fn is_unsafe_key(k: &str) -> bool {
    matches!(k, "__proto__" | "constructor" | "prototype")
}

fn name_of(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| is_account_name(s))
        .map(str::to_string)
}

/// TS `parseClaudePoolsConfig`(해석에 쓰는 칸만) — 틀린 칸은 버리고 던지지 않는다.
pub fn parse_pools_config(raw: &Value) -> PoolsConfig {
    let Some(obj) = raw.as_object() else {
        return PoolsConfig::default();
    };
    let mut cfg = PoolsConfig {
        default_pool: obj.get("defaultPool").and_then(name_of),
        ..PoolsConfig::default()
    };
    if let Some(order) = obj.get("order").and_then(Value::as_object) {
        for (pool, list) in order {
            let (true, Some(list)) = (is_account_name(pool), list.as_array()) else {
                continue;
            };
            cfg.order
                .insert(pool.clone(), list.iter().filter_map(name_of).collect());
        }
    }
    if let Some(agents) = obj.get("agents").and_then(Value::as_object) {
        for (agent_id, pools) in agents {
            if is_unsafe_key(agent_id) {
                continue;
            }
            let items = match pools {
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            let mut list: Vec<String> = Vec::new();
            for n in items.iter().filter_map(name_of) {
                if !list.contains(&n) {
                    list.push(n);
                }
            }
            list.truncate(MAX_AGENT_POOLS);
            if !list.is_empty() {
                cfg.agents.insert(agent_id.clone(), list);
            }
        }
    }
    cfg
}

/// TS `agentPoolChain`.
pub fn agent_pool_chain<'a>(cfg: &'a PoolsConfig, agent_id: &str) -> &'a [String] {
    cfg.agents.get(agent_id).map(Vec::as_slice).unwrap_or(&[])
}

/// TS `orderAccounts` — 설정 순서(디스크에 있는 것만, 겹친 이름도 그대로) 뒤에 설정에 없는 것을 사전순으로.
pub fn order_accounts(cfg: &PoolsConfig, pool: &str, found: &[String]) -> Vec<String> {
    let wanted = cfg.order.get(pool).map(Vec::as_slice).unwrap_or(&[]);
    let in_order: Vec<String> = wanted
        .iter()
        .filter(|n| found.contains(n))
        .cloned()
        .collect();
    let mut rest: Vec<String> = found
        .iter()
        .filter(|n| !in_order.contains(n))
        .cloned()
        .collect();
    rest.sort();
    in_order.into_iter().chain(rest).collect()
}

/// TS `claudeAccountsRoot` — `HARKROOM_CLAUDE_ACCOUNTS_DIR`, 없으면 `<home>/.harkroom-agent/claude-accounts`.
pub fn claude_accounts_root(get: impl Fn(&str) -> Option<String>, home: &Path) -> PathBuf {
    match get("HARKROOM_CLAUDE_ACCOUNTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => home.join(".harkroom-agent").join("claude-accounts"),
    }
}

/// `path.resolve` 와 같은 글자 정규화(파일시스템을 보지 않는다).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// TS `claudePoolsFilePath` — `HARKROOM_OPERATOR_PER_COMMUNITY=1` 이면 `<HARKROOM_OPERATOR_ROOT>/claude-pools.json`,
/// 아니면 `<계정 뿌리>/pools.json`. 켜졌는데 뿌리가 절대 경로가 아니면 `Err`.
pub fn claude_pools_file_path(
    accounts_root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    if get("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() != Some("1") {
        return Ok(accounts_root.join("pools.json"));
    }
    match get("HARKROOM_OPERATOR_ROOT") {
        Some(r) if Path::new(&r).is_absolute() => {
            Ok(normalize(Path::new(&r)).join("claude-pools.json"))
        }
        _ => Err(
            "HARKROOM_OPERATOR_PER_COMMUNITY=1 인데 HARKROOM_OPERATOR_ROOT 가 절대 경로가 아니다"
                .into(),
        ),
    }
}

fn list_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "(없음)".into()
    } else {
        names.join(", ")
    }
}

/// TS `loadClaudeAccounts` — 뿌리 아래 계정(사전순, 문법에 맞고 `stat` 으로 디렉터리인 것 — 링크를 따라간다).
/// 뿌리가 없거나 읽히지 않으면 빈 목록. `order`(`HARKROOM_CLAUDE_ACCOUNTS`)가 있으면 그 순서·부분집합이고,
/// 없는 이름이 있으면 `Err`.
pub fn load_claude_accounts(
    root: &Path,
    order: Option<&str>,
) -> Result<Vec<ClaudeAccount>, String> {
    let Ok(rd) = fs::read_dir(root) else {
        return Ok(Vec::new());
    };
    let mut named: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_account_name(n))
        .collect();
    named.sort();
    let found: Vec<String> = named
        .into_iter()
        .filter(|n| fs::metadata(root.join(n)).is_ok_and(|m| m.is_dir()))
        .collect();

    let account = |name: &str| ClaudeAccount {
        name: name.to_string(),
        config_dir: root.join(name),
        pool: None,
    };
    let order: Vec<&str> = order
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if order.is_empty() {
        return Ok(found.iter().map(|n| account(n)).collect());
    }
    let missing: Vec<String> = order
        .iter()
        .filter(|n| !found.iter().any(|f| f == *n))
        .map(|n| n.to_string())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "HARKROOM_CLAUDE_ACCOUNTS 에 없는 계정이 있다: {}. {} 아래에 있는 계정은 {} 이다.",
            missing.join(", "),
            root.display(),
            list_or_none(&found),
        ));
    }
    Ok(order.iter().map(|n| account(n)).collect())
}

/// TS `readPoolsConfig` — **없으면(읽지 못하면) `None`, 깨졌으면 빈 설정**. 파일의 존재가 풀 모드 스위치다.
/// 커뮤니티 뿌리가 틀려 자리를 못 정해도 `None` 이다(TS 가 그 throw 를 읽기 실패로 받는다).
pub fn read_pools_config(root: &Path, get: impl Fn(&str) -> Option<String>) -> Option<PoolsConfig> {
    let path = claude_pools_file_path(root, get).ok()?;
    let bytes = fs::read(&path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(match serde_json::from_str::<Value>(&text) {
        Ok(v) => parse_pools_config(&v),
        Err(_) => {
            eprintln!(
                "[claudeAccounts] pools.json 을 읽을 수 없다 — 빈 설정으로 본다: {}",
                path.display()
            );
            PoolsConfig::default()
        }
    })
}

/// 풀 이름 문법에 맞으면서 JS `Object.prototype` 에 있는 이름(TS 가 이 풀의 순서를 읽다 던진다).
pub const JS_PROTO_POOL_NAME: &str = "constructor";

fn accounts_in(
    root: &Path,
    pool: &str,
    cfg: &PoolsConfig,
    order: Option<&str>,
) -> Result<Vec<ClaudeAccount>, String> {
    let dir = root.join(pool);
    let with_pool = |a: ClaudeAccount| ClaudeAccount {
        pool: Some(pool.to_string()),
        ..a
    };
    if let Some(o) = order.filter(|o| !o.trim().is_empty()) {
        return Ok(load_claude_accounts(&dir, Some(o))?
            .into_iter()
            .map(with_pool)
            .collect());
    }
    // TS `orderAccounts` 는 `cfg.order[pool]` 을 평범한 객체에서 읽어, 풀 이름이 `Object.prototype` 의 이름이면 함수를 받아
    // 던진다. 풀 이름 문법(`[a-z0-9-]`)에 맞는 그런 이름은 `constructor` 하나다 — TS 처럼 거절한다(security 권고, L3c-3b).
    if pool == JS_PROTO_POOL_NAME {
        return Err(format!(
            "풀 이름 {JS_PROTO_POOL_NAME} 은 쓸 수 없다 — 정본(TS)이 이 풀의 순서를 읽지 못한다"
        ));
    }
    let found: Vec<String> = load_claude_accounts(&dir, None)?
        .into_iter()
        .map(|a| a.name)
        .collect();
    Ok(order_accounts(cfg, pool, &found)
        .into_iter()
        .map(|name| ClaudeAccount {
            config_dir: dir.join(&name),
            name,
            pool: Some(pool.to_string()),
        })
        .collect())
}

/// TS `loadClaudeAccountLane` — 강제(`forced_pool` = `HARKROOM_CLAUDE_POOL`) → 에이전트 배정 → 기본 풀 → 암묵 풀 → 없음.
///
/// `order` 는 `HARKROOM_CLAUDE_ACCOUNTS`, `get` 은 env 읽기(`pools.json` 자리를 정한다). 강제 풀이 없는 풀이거나
/// `order` 에 없는 계정이 있으면 `Err`(TS 가 던지는 것과 같은 문구). 배정·기본 풀이 없는 풀이면 경고하고 건너뛴다.
pub fn load_claude_account_lane(
    root: &Path,
    agent_id: &str,
    forced_pool: Option<&str>,
    order: Option<&str>,
    get: impl Fn(&str) -> Option<String>,
) -> Result<ClaudeAccountLane, String> {
    lane_from(
        root,
        read_pools_config(root, get),
        agent_id,
        forced_pool,
        order,
    )
}

/// [`load_claude_account_lane`] 의 하네스판(C1b) — 계정 뿌리·풀 설정 자리를 하네스가 정하고 해석은 같은 몸통이다.
///
/// codex 는 풀 설정 파일이 **없으면** 풀 모드가 아니다 — 빈 축(`accounts` 비고 `pool` 없음)을 돌려 부르는 쪽이 지금 길
/// (`active.json` 계정 하나)로 돌게 한다. 뿌리 아래 평평한 계정을 축으로 삼지 않는다(그 자리는 `active.json` 이 고른다).
/// 예외 하나: 강제 풀이 예약된 [`CODEX_DEFAULT_POOL`] 이면 `active.json` 계정 하나짜리 축을 그 풀로 돌려준다(옮기기 전·중간).
/// 순서 env(`HARKROOM_CLAUDE_ACCOUNTS`)는 claude 에만 있다 — codex 에서는 `order` 를 보지 않는다.
pub fn load_account_lane(
    harness: AccountHarness,
    root: &Path,
    agent_id: &str,
    forced_pool: Option<&str>,
    order: Option<&str>,
    get: impl Fn(&str) -> Option<String>,
) -> Result<ClaudeAccountLane, String> {
    match harness {
        AccountHarness::Claude => load_claude_account_lane(root, agent_id, forced_pool, order, get),
        AccountHarness::Codex => {
            let cfg = codex_pools_config(root, &get)?;
            let Some(cfg) = cfg else {
                // 강제 풀이 예약된 기본 풀이면 오퍼레이터가 서버에 「있음」으로 알린 것과 **같은 조건**으로
                // `active.json` 의 계정 하나를 그 풀로 푼다(F4). 판정은 [`named_pool_size`] 도 이 함수를 거친다(F5).
                if forced_pool == Some(CODEX_DEFAULT_POOL)
                    && let Some(account) = codex_default_pool_account(root, &get)
                {
                    return Ok(ClaudeAccountLane {
                        pool: Some(CODEX_DEFAULT_POOL.to_string()),
                        accounts: vec![account],
                        chain: None,
                    });
                }
                return Ok(ClaudeAccountLane {
                    pool: None,
                    accounts: Vec::new(),
                    chain: None,
                });
            };
            let mut cfg = cfg;
            let forced = codex_resolve_pools(root, &mut cfg, forced_pool)?;
            lane_from(root, Some(cfg), agent_id, forced.as_deref(), None)
        }
        // H11c — 옛 꼴이 없는 하네스(opencode·kilo·pi·omp). 풀 설정 파일이 **없으면 빈 축**이다(codex 처럼 닫힌 쪽 —
        // claude 의 「뿌리 아래 평평한 계정 = 암묵 풀」은 claude 옛 꼴 몫이라 잇지 않는다). 순서 env·예약 풀 이름 없음.
        _ => match pools_config_of(harness, root, &get)? {
            Some(cfg) => lane_from(root, Some(cfg), agent_id, forced_pool, None),
            None => Ok(ClaudeAccountLane {
                pool: None,
                accounts: Vec::new(),
                chain: None,
            }),
        },
    }
}

/// codex 풀 설정이 있을 때 두 가지를 손 지정 없이 맞춘다(C1 덧붙임) — 오퍼레이터 [`named_pool_size`] 와 러너가 이
/// 함수를 같이 거친다(F5).
///
/// ① 기본 풀이 비었고 풀이 **하나뿐**이면 그 풀이 기본 풀이다. 풀은 뿌리 아래 디렉터리 가운데 그 자체가 로그인된
///    계정(`auth.json` 이 바로 있음)이 아닌 것이다 — 남은 평평한 계정(stray)은 세지 않는다.
/// ② 강제 풀이 예약된 [`CODEX_DEFAULT_POOL`] 인데 그 이름의 디렉터리가 없으면 기본 풀로 푼다. 서버의 옛 `default`
///    풀 자격(풀 설정 파일이 없던 때 세운 것)이 화면에서 풀을 만든 뒤에도 그대로 풀리게 하려는 것이다. 축의 풀
///    이름은 **진짜 풀 이름**이다 — 같은 계정에 격리 홈(`codex-pool-homes/<풀>/<계정>`)이 둘 생기지 않게.
///
/// 돌려주는 값이 lane 을 풀 강제 풀이다(바뀌지 않았으면 받은 그대로).
fn codex_resolve_pools(
    root: &Path,
    cfg: &mut PoolsConfig,
    forced_pool: Option<&str>,
) -> Result<Option<String>, String> {
    let pools: Vec<String> = load_claude_accounts(root, None)?
        .into_iter()
        .filter(|a| !account_logged_in(AccountHarness::Codex, &a.config_dir))
        .map(|a| a.name)
        .collect();
    if cfg.default_pool.is_none()
        && let [only] = pools.as_slice()
    {
        cfg.default_pool = Some(only.clone());
    }
    if forced_pool == Some(CODEX_DEFAULT_POOL)
        && !root.join(CODEX_DEFAULT_POOL).is_dir()
        && let Some(d) = cfg.default_pool.as_ref().filter(|d| pools.contains(d))
    {
        return Ok(Some(d.clone()));
    }
    Ok(forced_pool.map(str::to_string))
}

/// codex 풀 설정 — 파일이 없으면 `None`(풀 모드 아님), 깨졌으면 빈 설정(claude 와 같다), 자리를 못 정하면 `Err`.
fn codex_pools_config(
    root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Option<PoolsConfig>, String> {
    pools_config_of(AccountHarness::Codex, root, get)
}

/// 하네스의 풀 설정([`codex_pools_config`] 의 몸통, H11c) — 없으면 `None`, 깨졌으면 빈 설정, 못 읽으면 `Err`.
fn pools_config_of(
    harness: AccountHarness,
    root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Option<PoolsConfig>, String> {
    let path = pools_file_path(harness, root, get)?;
    match fs::read(&path) {
        Ok(b) => Ok(Some(
            serde_json::from_str::<Value>(&String::from_utf8_lossy(&b))
                .map(|v| parse_pools_config(&v))
                .unwrap_or_default(),
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        // 이름·경로는 싣지 않는다.
        Err(_) => Err(format!("{} 풀 설정을 읽지 못했다", harness.as_str())),
    }
}

/// [`load_claude_account_lane`] 의 몸통 — 설정을 어디서 읽었는지는 부르는 쪽(하네스)이 정한다.
fn lane_from(
    root: &Path,
    cfg: Option<PoolsConfig>,
    agent_id: &str,
    forced_pool: Option<&str>,
    order: Option<&str>,
) -> Result<ClaudeAccountLane, String> {
    let Some(cfg) = cfg else {
        return Ok(ClaudeAccountLane {
            pool: None,
            accounts: load_claude_accounts(root, order)?,
            chain: None,
        });
    };

    let pools: Vec<String> = load_claude_accounts(root, None)?
        .into_iter()
        .map(|p| p.name)
        .collect();

    if let Some(forced) = forced_pool.filter(|f| !f.is_empty()) {
        if !pools.iter().any(|p| p == forced) {
            return Err(format!(
                "HARKROOM_CLAUDE_POOL 이 없는 풀을 가리킨다: {forced}. {} 아래에 있는 풀은 {} 이다.",
                root.display(),
                list_or_none(&pools),
            ));
        }
        return Ok(ClaudeAccountLane {
            pool: Some(forced.to_string()),
            accounts: accounts_in(root, forced, &cfg, order)?,
            chain: None,
        });
    }

    let mut chain: Vec<ClaudePoolLane> = Vec::new();
    for candidate in agent_pool_chain(&cfg, agent_id) {
        if !pools.contains(candidate) {
            eprintln!(
                "[claudeAccounts] 에이전트 배정이 없는 풀을 가리킨다 — 건너뛴다: {candidate}"
            );
            continue;
        }
        chain.push(ClaudePoolLane {
            pool: candidate.clone(),
            accounts: accounts_in(root, candidate, &cfg, order)?,
        });
    }
    if !chain.is_empty() {
        // 대표값은 계정이 있는 첫 풀이다.
        let head = chain
            .iter()
            .find(|c| !c.accounts.is_empty())
            .unwrap_or(&chain[0])
            .clone();
        return Ok(ClaudeAccountLane {
            pool: Some(head.pool),
            accounts: head.accounts,
            chain: Some(chain),
        });
    }

    if let Some(default_pool) = &cfg.default_pool {
        if pools.contains(default_pool) {
            let accounts = accounts_in(root, default_pool, &cfg, order)?;
            return Ok(ClaudeAccountLane {
                pool: Some(default_pool.clone()),
                accounts: accounts.clone(),
                chain: Some(vec![ClaudePoolLane {
                    pool: default_pool.clone(),
                    accounts,
                }]),
            });
        }
        eprintln!("[claudeAccounts] 기본 풀이 없는 풀을 가리킨다 — 무시한다: {default_pool}");
    }
    Ok(ClaudeAccountLane {
        pool: None,
        accounts: Vec::new(),
        chain: None,
    })
}

/// TS `claudeAccountUse` — 이 에이전트의 러너가 계정 풀로 도는가. **닫힌 쪽으로 실패한다**: 뿌리가 있는데 읽지
/// 못하거나, `pools.json` 이 있는데 읽거나 해석하지 못하거나, 커뮤니티 뿌리가 틀리거나, 해석이 `Err` 면 `Unreadable`.
pub fn claude_account_use(
    agent_id: &str,
    forced_pool: Option<&str>,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> ClaudeAccountUse {
    let root = claude_accounts_root(&get, home);
    if let Err(e) = fs::read_dir(&root)
        && e.kind() != ErrorKind::NotFound
    {
        return ClaudeAccountUse::Unreadable;
    }
    let Ok(path) = claude_pools_file_path(&root, &get) else {
        return ClaudeAccountUse::Unreadable;
    };
    match fs::read(&path) {
        Ok(bytes) => {
            if serde_json::from_str::<Value>(&String::from_utf8_lossy(&bytes)).is_err() {
                return ClaudeAccountUse::Unreadable;
            }
        }
        Err(e) if e.kind() != ErrorKind::NotFound => return ClaudeAccountUse::Unreadable,
        Err(_) => {}
    }
    let order = get("HARKROOM_CLAUDE_ACCOUNTS");
    match load_claude_account_lane(&root, agent_id, forced_pool, order.as_deref(), &get) {
        Ok(lane) => {
            let any = !lane.accounts.is_empty()
                || lane.chain.iter().flatten().any(|c| !c.accounts.is_empty());
            if any {
                ClaudeAccountUse::Pool
            } else {
                ClaudeAccountUse::None
            }
        }
        Err(_) => ClaudeAccountUse::Unreadable,
    }
}

/// 강제 풀 이름이 **설정된 이름 있는 풀**인가 — 서버가 준 풀 이름을 받기 전에 묻는다(s34 J2c-2, security J1·B1).
///
/// [`claude_account_use`] 로는 이것을 알 수 없다: `pools.json` 이 없으면 해석이 강제 풀 이름을 보지 않고 뿌리 아래
/// 계정(암묵 풀)을 돌려주므로, 어떤 이름이든 「풀로 돈다」가 된다. 여기서는 넷이 다 맞을 때만 참이다 —
/// `pools.json` 이 있고 해석된다 · 그 이름이 풀 목록(뿌리 아래 디렉터리)에 있다 · 해석한 lane 의 풀이 그 이름이다 ·
/// 계정이 하나 이상이다. 읽지 못하거나 해석이 `Err` 면 거짓(닫힌 쪽).
pub fn claude_named_pool_known(
    name: &str,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> bool {
    named_pool_known(AccountHarness::Claude, name, get, home)
}

/// 계정 풀을 가진 하네스 — 풀은 (하네스, 이름)으로 가린다(CR3).
///
/// **닫힌 enum** 이다: 계정 뿌리의 디렉터리 이름·env 이름은 [`HARNESS_REGISTRY`] 의 고정 글자에서만 나오고, 밖에서 온
/// 글자는 경로에 닿지 않는다. 밖에서 온 이름은 [`AccountHarness::parse`]·[`AccountHarness::from_runner_id`] 로만 들인다.
/// 하네스마다 다른 것은 enum 의 `match` 가 아니라 등록부 줄 하나([`HarnessSpec`])에만 적는다(H11a).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountHarness {
    Claude,
    Codex,
    Opencode,
    Kilo,
    Pi,
    Omp,
    Grok,
}

/// 하크룸이 받은 grok 의 전용 폴더(홈 기준). 오퍼레이터가 받고 러너가 PATH **맨 앞**에 붙인다 — 사람 PATH 의 옛 1.x 보다 먼저다.
pub const GROK_TOOL_DIR: &str = ".harkroom-agent/tools/grok";
pub const GROK_BIN_DIR: &str = ".harkroom-agent/tools/grok/bin";

/// `grok --version`(`grok 2.0.31 (…) [unified]`)에서 판만 꺼낸다.
pub fn grok_version_number(raw: &str) -> Option<&str> {
    let v = raw
        .trim()
        .strip_prefix("grok ")?
        .split_whitespace()
        .next()?;
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(v)
}

/// 돌리는 grok 의 판 — 하나뿐이다. 올리려면 그 판으로 설정·화면·실행 시험을 다시 통과해야 한다.
pub const GROK_VERSION: &str = "2.0.31";

/// 돌려도 되는 grok 인가 — [`GROK_VERSION`] 만.
pub fn grok_version_supported(raw: &str) -> bool {
    grok_version_number(raw) == Some(GROK_VERSION)
}

#[cfg(test)]
mod grok_version_tests {
    use super::*;

    #[test]
    fn only_major_two_is_supported() {
        assert_eq!(
            grok_version_number("grok 2.0.31 (6601fc1d2a9d, public 1.0.122) [unified]\n"),
            Some("2.0.31")
        );
        assert!(grok_version_supported("grok 2.0.31 (x)"));
        assert!(!grok_version_supported("grok 2.4.0"));
        assert!(!grok_version_supported("grok 2.0.310"));
        for bad in [
            "grok 1.0.122",
            "grok 20.1.0",
            "grok 3.0.0",
            "2.0.31",
            "grok",
            "",
            "grok v2",
        ] {
            assert!(!grok_version_supported(bad), "{bad:?}");
        }
    }
}

/// 하네스 등록부(H11a) — 계정 풀을 가진 하네스마다 **줄 하나**. 하네스마다 다른 것은 여기 꽂음 칸뿐이고, 계정 저장소·
/// 데몬 RPC·hello·러너 계정 축은 이 표를 읽기만 한다. 새 하네스는 이 표에 줄 하나 + 시험 줄 하나로 넣는다.
pub const HARNESS_REGISTRY: &[HarnessSpec] = &[
    HarnessSpec {
        harness: AccountHarness::Claude,
        runner_id: "claude-code",
        id: "claude",
        accounts_dir: "claude-accounts",
        accounts_dir_env: "HARKROOM_CLAUDE_ACCOUNTS_DIR",
        community_pools_file: "claude-pools.json",
        home: HomeKind::Env("CLAUDE_CONFIG_DIR"),
        login: LoginKind::CodePaste,
        logged_in: LoggedInMarker::ClaudeCredentials,
        usage: UsageKind::ClaudeOauth,
        legacy: LegacyLayout::None,
        pool_turns: true,
    },
    HarnessSpec {
        harness: AccountHarness::Codex,
        runner_id: "codex",
        id: "codex",
        accounts_dir: "codex-accounts",
        accounts_dir_env: "HARKROOM_CODEX_ACCOUNTS_DIR",
        community_pools_file: "codex-pools.json",
        home: HomeKind::Env("CODEX_HOME"),
        login: LoginKind::Localhost,
        logged_in: LoggedInMarker::File("auth.json"),
        usage: UsageKind::CodexRateLimit,
        legacy: LegacyLayout::FlatActive,
        pool_turns: true,
    },
    // H11c — 아래 넷은 12-10 실측(opencode 1.19.4·kilo 7.8.17·pi 1.4.0·omp 18.12.6)으로 채웠다. 사용량 계측은 없다(K4).
    HarnessSpec {
        harness: AccountHarness::Opencode,
        runner_id: "opencode",
        id: "opencode",
        accounts_dir: "opencode-accounts",
        accounts_dir_env: "HARKROOM_OPENCODE_ACCOUNTS_DIR",
        community_pools_file: "opencode-pools.json",
        // 계정 폴더가 XDG 데이터 뿌리다 — 자격은 `<계정>/opencode/auth.json`(로그인 전엔 없다).
        home: HomeKind::Env("XDG_DATA_HOME"),
        login: LoginKind::Terminal("opencode auth login"),
        logged_in: LoggedInMarker::File("opencode/auth.json"),
        usage: UsageKind::Unknown,
        legacy: LegacyLayout::None,
        pool_turns: true,
    },
    HarnessSpec {
        harness: AccountHarness::Kilo,
        runner_id: "kilo",
        id: "kilo",
        accounts_dir: "kilo-accounts",
        accounts_dir_env: "HARKROOM_KILO_ACCOUNTS_DIR",
        community_pools_file: "kilo-pools.json",
        home: HomeKind::Env("XDG_DATA_HOME"),
        login: LoginKind::Terminal("kilo auth login"),
        logged_in: LoggedInMarker::File("kilo/auth.json"),
        usage: UsageKind::Unknown,
        legacy: LegacyLayout::None,
        pool_turns: true,
    },
    HarnessSpec {
        harness: AccountHarness::Pi,
        runner_id: "pi",
        id: "pi",
        accounts_dir: "pi-accounts",
        accounts_dir_env: "HARKROOM_PI_ACCOUNTS_DIR",
        community_pools_file: "pi-pools.json",
        home: HomeKind::Env("PI_CODING_AGENT_DIR"),
        // 터미널 로그인 명령이 없다 — `pi` 를 띄워 `/login`.
        login: LoginKind::Terminal("pi"),
        // `auth.json` 은 아무 명령에도 `{}` 로 생긴다 → 키가 하나 이상인 객체여야 로그인됨.
        logged_in: LoggedInMarker::JsonObjectNonEmpty("auth.json"),
        usage: UsageKind::Unknown,
        legacy: LegacyLayout::None,
        pool_turns: true,
    },
    HarnessSpec {
        harness: AccountHarness::Omp,
        runner_id: "omp",
        id: "omp",
        accounts_dir: "omp-accounts",
        accounts_dir_env: "HARKROOM_OMP_ACCOUNTS_DIR",
        community_pools_file: "omp-pools.json",
        // `PI_CODING_AGENT_DIR` 만으로 자격이 갈린다(HOME 은 그대로 — git·ssh 에 닿지 않는다).
        home: HomeKind::Env("PI_CODING_AGENT_DIR"),
        login: LoginKind::Terminal("omp login"),
        // 자격은 sqlite(`agent.db`)이고 그 파일은 실행만 해도 생긴다 → 파일로는 가릴 수 없다.
        logged_in: LoggedInMarker::Unknown,
        usage: UsageKind::Unknown,
        legacy: LegacyLayout::None,
        pool_turns: false,
    },
    // xAI grok CLI 2.x(2.0.31 실측). 자격은 `GROK_HOME/auth.json` 이고 로그인 전에는 없다.
    HarnessSpec {
        harness: AccountHarness::Grok,
        runner_id: "grok",
        id: "grok",
        accounts_dir: "grok-accounts",
        accounts_dir_env: "HARKROOM_GROK_ACCOUNTS_DIR",
        community_pools_file: "grok-pools.json",
        home: HomeKind::Env("GROK_HOME"),
        login: LoginKind::Terminal("grok login"),
        logged_in: LoggedInMarker::File("auth.json"),
        usage: UsageKind::GrokPlan,
        legacy: LegacyLayout::None,
        pool_turns: true,
    },
];

/// 등록부 한 줄 — 하네스 하나의 꽂음 칸(home·login·loggedIn·usage·legacy)과 고정 이름들.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessSpec {
    pub harness: AccountHarness,
    /// 러너·서버 하네스 id(`agent_harness.harness`) — 등록부의 키다.
    pub runner_id: &'static str,
    /// 계정 저장 이름(데몬 RPC `{harness}`·풀 설정의 하네스 칸).
    pub id: &'static str,
    /// `<home>/.harkroom-agent/` 아래 계정 뿌리 디렉터리 이름(K1: 하네스마다 `<dir>-accounts/`).
    pub accounts_dir: &'static str,
    /// 계정 뿌리를 바꾸는 env.
    pub accounts_dir_env: &'static str,
    /// 커뮤니티마다 프로세스 모드에서 커뮤니티 뿌리 아래 풀 설정 파일 이름.
    pub community_pools_file: &'static str,
    /// 계정 폴더를 하네스 홈으로 넘기는 꼴.
    pub home: HomeKind,
    /// 로그인 방식(화면·데몬 login.* 이 고른다).
    pub login: LoginKind,
    /// 계정 폴더에 로그인 흔적이 있는지 보는 법(파일 있음만 — 값을 읽지 않는다).
    pub logged_in: LoggedInMarker,
    /// 사용량 공급자. 없으면 [`UsageKind::Unknown`](K4: 화면은 「모름」, 한도는 서버 표지로 안다).
    pub usage: UsageKind,
    /// 풀 이전의 옛 디스크 꼴 — 있으면 첫 기동 때 `default` 풀로 옮긴다([`migrate_legacy_layout`]).
    pub legacy: LegacyLayout,
    /// 러너가 이 하네스의 풀 계정을 **턴마다 바꿔 돌릴 줄 아는가**(hello `poolHarnesses`). 거짓이면 서버가 이 하네스에
    /// 풀 자격을 정해 보내지 않는다 — 러너 연결이 들어오기 전의 줄은 거짓으로 둔다(H11c).
    pub pool_turns: bool,
}

/// 계정 폴더를 하네스 홈으로 넘기는 꼴.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeKind {
    /// 그 env 에 계정 폴더를 준다(`CLAUDE_CONFIG_DIR`·`CODEX_HOME`·`XDG_DATA_HOME`·`PI_CODING_AGENT_DIR`).
    Env(&'static str),
}

/// 로그인 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginKind {
    /// 브라우저에서 받은 코드를 붙여 넣는다.
    CodePaste,
    /// CLI 가 localhost 콜백을 연다.
    Localhost,
    /// 터미널에서 CLI 로그인 명령을 돌린다 — 고정 글자(그 하네스의 홈 env 를 계정 폴더로 준 채 사람에게 연다).
    Terminal(&'static str),
}

/// 로그인 흔적.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoggedInMarker {
    /// 이 파일이 있으면 로그인됨.
    File(&'static str),
    /// claude: `.credentials.json` 이 있거나 `.claude.json` 의 `oauthAccount` 가 객체.
    ClaudeCredentials,
    /// 이 파일이 **키가 하나 이상인 JSON 객체**면 로그인됨(pi — 빈 `{}` 가 저절로 생긴다). 값은 보지 않는다.
    JsonObjectNonEmpty(&'static str),
    /// 파일로 가릴 수 없다(omp). 「없다」고 하면 서버가 그 풀을 로그아웃으로 보고 일을 안 주므로, 계정마다 로그인됨으로
    /// 센다 — 끊긴 로그인은 턴의 인증 실패 표지로 드러난다.
    Unknown,
}

/// 사용량 공급자.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageKind {
    ClaudeOauth,
    CodexRateLimit,
    /// `grok usage --json` — 구독 전체의 한도 하나(주 단위).
    GrokPlan,
    /// 계측 없음 — 화면은 「모름」.
    Unknown,
}

/// 풀 이전의 옛 디스크 꼴.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyLayout {
    None,
    /// `<뿌리>/<계정>/` 평평한 꼴 + `active.json` 하나(codex).
    FlatActive,
}

impl LoginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodePaste => "codePaste",
            Self::Localhost => "localhost",
            Self::Terminal(_) => "terminal",
        }
    }
}

impl UsageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeOauth => "claudeOauth",
            Self::CodexRateLimit => "codexRateLimit",
            Self::GrokPlan => "grokPlan",
            Self::Unknown => "unknown",
        }
    }
}

impl HarnessSpec {
    /// 데몬 `accounts.harnesses` 가 화면에 싣는 모양 — 고정 글자뿐이다(경로·env 이름은 싣지 않는다).
    pub fn to_json(&self) -> Value {
        json!({
            "harness": self.id,
            "runnerHarness": self.runner_id,
            "login": self.login.as_str(),
            "usage": self.usage.as_str(),
        })
    }
}

impl AccountHarness {
    /// 등록부 순서 그대로.
    pub const ALL: [AccountHarness; 7] = [
        Self::Claude,
        Self::Codex,
        Self::Opencode,
        Self::Kilo,
        Self::Pi,
        Self::Omp,
        AccountHarness::Grok,
    ];

    /// 이 하네스의 등록부 줄.
    pub fn spec(self) -> &'static HarnessSpec {
        HARNESS_REGISTRY
            .iter()
            .find(|s| s.harness == self)
            .expect("every AccountHarness has a registry row")
    }

    /// 계정 저장 이름(`claude`·`codex`)과 **글자 그대로** 같을 때만 받는다 — 다듬지도 대소문자를 접지도 않는다.
    pub fn parse(s: &str) -> Option<Self> {
        HARNESS_REGISTRY
            .iter()
            .find(|r| r.id == s)
            .map(|r| r.harness)
    }

    /// 러너·서버 하네스 id(`claude-code`·`codex`)로 찾는다 — 등록부에 없으면 `None`.
    pub fn from_runner_id(s: &str) -> Option<Self> {
        HARNESS_REGISTRY
            .iter()
            .find(|r| r.runner_id == s)
            .map(|r| r.harness)
    }

    pub fn as_str(self) -> &'static str {
        self.spec().id
    }

    /// 러너·서버 하네스 id.
    pub fn runner_id(self) -> &'static str {
        self.spec().runner_id
    }

    /// `<home>/.harkroom-agent/` 아래 계정 뿌리의 디렉터리 이름.
    pub fn accounts_dir_name(self) -> &'static str {
        self.spec().accounts_dir
    }

    /// 계정 뿌리를 바꾸는 env.
    pub fn accounts_dir_env(self) -> &'static str {
        self.spec().accounts_dir_env
    }

    /// 커뮤니티마다 프로세스 모드에서 커뮤니티 뿌리 아래 풀 설정 파일 이름.
    fn community_pools_file(self) -> &'static str {
        self.spec().community_pools_file
    }
}

/// 하네스의 계정 뿌리. claude 는 [`claude_accounts_root`] 그대로고, codex 는 오퍼레이터·러너의
/// `codex_accounts_root` 와 같은 자리(`HARKROOM_CODEX_ACCOUNTS_DIR`, 없으면 `<home>/.harkroom-agent/codex-accounts`)다.
pub fn accounts_root(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> PathBuf {
    match harness {
        AccountHarness::Claude => claude_accounts_root(get, home),
        _ => match get(harness.accounts_dir_env()) {
            Some(d) => normalize(Path::new(&d)),
            None => home
                .join(".harkroom-agent")
                .join(harness.accounts_dir_name()),
        },
    }
}

/// 하네스의 풀 설정 파일 자리 — [`claude_pools_file_path`] 와 같은 규칙이고 codex 는 커뮤니티 뿌리 아래 이름만
/// `codex-pools.json` 이다. 모양은 claude `pools.json` 과 같다(`<뿌리>/<풀>/<계정>/`, 계정 디렉터리가 `CODEX_HOME`).
pub fn pools_file_path(
    harness: AccountHarness,
    accounts_root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    if get("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() != Some("1") {
        return Ok(accounts_root.join("pools.json"));
    }
    match get("HARKROOM_OPERATOR_ROOT") {
        Some(r) if Path::new(&r).is_absolute() => {
            Ok(normalize(Path::new(&r)).join(harness.community_pools_file()))
        }
        _ => Err(
            "HARKROOM_OPERATOR_PER_COMMUNITY=1 인데 HARKROOM_OPERATOR_ROOT 가 절대 경로가 아니다"
                .into(),
        ),
    }
}

/// codex 에 풀 설정이 **없을 때** `active.json` 의 계정 하나를 「계정 하나짜리 기본 풀」로 읽는 **예약된 풀 이름**.
///
/// 이 이름 하나만 `active.json` 에 닿는다 — 다른 이름은 풀 설정 없이는 어느 것도 풀이 아니다. 풀 설정이 있으면
/// 이 물러섬은 쓰지 않고 `default` 도 여느 풀 이름처럼 뿌리 아래 디렉터리로 해석한다. 물러섬은 `active.json` 이
/// 가리키는 계정을 볼 뿐 `<뿌리>/default` 를 보지 않으므로, 이름이 `default` 인 평평한 계정과도 섞이지 않는다.
pub const CODEX_DEFAULT_POOL: &str = "default";

/// 오퍼레이터·러너의 `active_file_path`·`codex_active_file_path` 와 같은 자리.
pub(crate) fn codex_active_file_path(
    root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    if get("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() != Some("1") {
        return Ok(root.join("active.json"));
    }
    match get("HARKROOM_OPERATOR_ROOT") {
        Some(r) if Path::new(&r).is_absolute() => {
            Ok(normalize(Path::new(&r)).join("codex-active.json"))
        }
        _ => Err(
            "HARKROOM_OPERATOR_PER_COMMUNITY=1 인데 HARKROOM_OPERATOR_ROOT 가 절대 경로가 아니다"
                .into(),
        ),
    }
}

/// 풀 설정이 없는 codex 의 기본 풀 — `active.json` 이 문법에 맞는 계정을 가리키고 그 계정에 로그인(`auth.json`)이
/// 있을 때만 계정 하나다(러너 `codex_auth_source` 가 그 계정을 쓰는 조건과 같다). 그 밖에는 빈 풀(`None`).
///
/// 옮기는 중(H11a)에는 활성 계정이 이미 `default/<active>` 로 갔고 풀 설정은 아직 없을 수 있다 — 두 자리를 다 보고,
/// 평평한 자리를 먼저 본다.
fn codex_default_pool_account(
    root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> Option<ClaudeAccount> {
    let active = codex_active_file_path(root, get)
        .ok()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_str::<Value>(&String::from_utf8_lossy(&b)).ok())
        .and_then(|v| v.get("active").and_then(name_of))?;
    codex_active_dirs(root, &active)
        .into_iter()
        .find(|dir| fs::symlink_metadata(dir.join("auth.json")).is_ok())
        .map(|config_dir| ClaudeAccount {
            name: active,
            config_dir,
            pool: Some(CODEX_DEFAULT_POOL.to_string()),
        })
}

/// [`codex_default_pool_account`] 가 활성 계정을 찾는 두 자리(평평한 자리 먼저).
fn codex_active_dirs(root: &Path, active: &str) -> [PathBuf; 2] {
    [
        root.join(active),
        root.join(CODEX_DEFAULT_POOL).join(active),
    ]
}

/// 풀 설정 파일을 **처음** 쓸 때 예약 풀 [`CODEX_DEFAULT_POOL`] 로 먼저 세울 계정(C1) — 옛 꼴(`legacy` 가
/// [`LegacyLayout::FlatActive`])인 하네스에서 풀 설정이 없을 때 「계정 하나짜리 기본 풀」로 대신 풀리던 그 계정 이름이다.
///
/// 화면에서 첫 풀을 만들면 풀 설정 파일이 생기고, 파일이 있으면 대신 풀기는 없어진다 — 그 전에 이 계정을
/// `<뿌리>/default/<계정>` + `order.default` 로 진짜 풀에 세워야 서버의 `default` 풀 자격이 계속 풀린다.
/// 풀 설정 파일이 이미 있거나, 대신 풀 계정이 없거나(로그인 흔적 없음 포함), 옛 꼴이 없는 하네스면 `None`.
pub fn legacy_default_pool_seed(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Option<String> {
    if harness.spec().legacy != LegacyLayout::FlatActive {
        return None;
    }
    let root = accounts_root(harness, &get, home);
    let pools = pools_file_path(harness, &root, &get).ok()?;
    if fs::symlink_metadata(&pools).is_ok() {
        return None;
    }
    codex_default_pool_account(&root, &get).map(|a| a.name)
}

/// [`claude_named_pool_known`] 의 하네스판 — 어느 하네스든 **같은 넷**이 다 맞을 때만 참이다: 풀 설정 파일이 있고
/// 해석된다 · 그 이름이 풀 목록(뿌리 아래 디렉터리)에 있다 · 해석한 lane 의 풀이 그 이름이다 · 계정이 하나 이상이다.
///
/// 하나만 다르다: codex 에 풀 설정 파일이 **없으면** 예약된 이름 [`CODEX_DEFAULT_POOL`] 에 한해 `active.json` 의
/// 계정을 계정 하나짜리 풀로 본다. 파일이 있으면(깨졌어도) 이 물러섬은 없다.
pub fn named_pool_known(
    harness: AccountHarness,
    name: &str,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> bool {
    named_pool_size(harness, name, get, home).is_some()
}

/// 이 기기에 있는 풀 하나의 크기(X2) — 계정 수와 그 가운데 로그인 흔적이 있는 계정 수. 계정 이름·경로는 싣지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSize {
    /// 그 풀의 계정 수. codex 러너는 이 가운데 로그인된 것만 쓴다(하나도 없으면 전부) — 그 수가 `usable` 이다.
    pub accounts: u32,
    /// 그 가운데 로그인 흔적이 있는 계정 수 — claude 는 `.credentials.json` 이 있거나 `.claude.json` 에 `oauthAccount` 가 있고,
    /// codex 는 `auth.json` 이 있다. 흔적은 파일 있음만 본다(값을 읽지 않는다 — `oauthAccount` 는 객체인지만 본다).
    pub usable: u32,
}

/// [`LoggedInMarker::JsonObjectNonEmpty`] 판정 — 키가 하나 이상인 JSON 객체일 때만 참.
/// pi 는 로그인 전에도 `auth.json` 을 `{}` 로 만들어 둔다. 오퍼레이터 hello 의 `loggedIn` 도 이것을 쓴다.
pub fn json_object_nonempty(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
}

/// 계정 디렉터리 하나에 로그인 흔적이 있나([`PoolSize::usable`]).
pub fn account_logged_in(harness: AccountHarness, dir: &Path) -> bool {
    match harness.spec().logged_in {
        LoggedInMarker::File(f) => fs::symlink_metadata(dir.join(f)).is_ok(),
        LoggedInMarker::JsonObjectNonEmpty(f) => fs::read(dir.join(f))
            .ok()
            .is_some_and(|b| json_object_nonempty(&b)),
        LoggedInMarker::Unknown => dir.is_dir(),
        LoggedInMarker::ClaudeCredentials => {
            fs::symlink_metadata(dir.join(".credentials.json")).is_ok()
                || fs::read(dir.join(".claude.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .is_some_and(|v| v.get("oauthAccount").is_some_and(Value::is_object))
        }
    }
}

/// [`named_pool_known`] 이 참일 때만 그 풀의 크기. 판정은 그 함수와 같다(아래 넷 + codex 기본 풀 물러섬).
pub fn named_pool_size(
    harness: AccountHarness,
    name: &str,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Option<PoolSize> {
    if !is_account_name(name) {
        return None;
    }
    let root = accounts_root(harness, &get, home);
    // 풀 설정 파일이 있는데 읽거나 해석하지 못하면 닫힌 쪽이다(러너는 깨진 설정을 빈 설정으로 읽지만, 서버에는 알리지 않는다).
    let path = pools_file_path(harness, &root, &get).ok()?;
    match fs::read(&path) {
        Ok(b) => {
            serde_json::from_str::<Value>(&String::from_utf8_lossy(&b)).ok()?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    // 순서 env 는 claude 에만 있다.
    let order = match harness {
        AccountHarness::Claude => get("HARKROOM_CLAUDE_ACCOUNTS"),
        _ => None,
    };
    // 판정은 러너가 그 풀로 턴을 돌릴 때와 **같은 함수**다(F5) — 서버에 「있음」으로 알린 풀 = 러너가 푸는 풀.
    // 배정·기본 풀은 강제 풀 앞에서 보지 않는다 — 에이전트 id 는 결과에 닿지 않는다.
    let lane = load_account_lane(harness, &root, "", Some(name), order.as_deref(), &get).ok()?;
    // codex 의 예약 이름 `default` 는 기본 풀로 풀릴 수 있다(C1 ②) — 그때 축의 풀 이름은 진짜 풀 이름이다.
    let alias =
        harness == AccountHarness::Codex && name == CODEX_DEFAULT_POOL && lane.pool.is_some();
    if (lane.pool.as_deref() != Some(name) && !alias) || lane.accounts.is_empty() {
        return None;
    }
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Some(PoolSize {
        accounts: count(lane.accounts.len()),
        usable: count(
            lane.accounts
                .iter()
                .filter(|a| account_logged_in(harness, &a.config_dir))
                .count(),
        ),
    })
}

/// 서버에 올릴 풀 이름을 하네스마다 이만큼까지만 싣는다.
pub const MAX_REPORTED_POOLS: usize = 16;

/// 이 기기에서 그 하네스가 **지금 쓸 수 있는** 풀 이름(사전순, [`MAX_REPORTED_POOLS`] 개까지) — 서버에 이름만 올리는 재료다(CR4).
///
/// 후보는 계정 뿌리 아래 디렉터리 이름과 codex 의 예약된 기본 풀 이름이고, 그 가운데 [`named_pool_known`] 이 참인 것만
/// 남긴다. 그래서 여기서 나온 이름은 서버가 풀 자격으로 돌려줬을 때 이 기기가 받는 이름과 같다. 풀 설정이 없거나
/// 깨졌으면 빈 목록이다. 이름·경로를 로그에 적지 않는다.
pub fn known_pool_names(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Vec<String> {
    known_pool_sizes(harness, get, home)
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

/// [`known_pool_names`] 와 같은 이름(같은 순서·상한)에 풀마다의 크기([`PoolSize`])를 붙인다(X2).
pub fn known_pool_sizes(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Vec<(String, PoolSize)> {
    scan_pools(harness, get, home).pools
}

/// 풀 목록 한 벌과 「끝까지 읽었나」.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolScan {
    /// [`known_pool_sizes`] 와 같다.
    pub pools: Vec<(String, PoolSize)>,
    /// `pools` 에 없는 이름은 **정말 이 기기에 없는 풀**인가. 하나라도 못 읽었거나 판정하지 못했거나 상한에서 잘렸으면 거짓이다 —
    /// 그때 빠진 이름은 「없음」이 아니라 「모름」이다.
    pub complete: bool,
}

/// [`known_pool_sizes`] 에 「끝까지 읽음」을 붙여 읽는다. 이름·경로를 로그에 적지 않는다.
pub fn scan_pools(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> PoolScan {
    let mut pools = all_pool_sizes(harness, &get, home);
    let complete = pools.len() <= MAX_REPORTED_POOLS
        && rest_is_absent(harness, &get, home, &pools).unwrap_or(false);
    pools.truncate(MAX_REPORTED_POOLS);
    PoolScan { pools, complete }
}

/// 사람이 지운 풀의 표식을 두는 자리 — 풀 이름마다 빈 파일 하나. 점으로 시작해 계정·풀 이름으로 읽히지 않는다.
/// 계정 뿌리는 한 기기의 오퍼레이터들이 같이 쓰므로, 여기 두면 저마다 제 서버에 알린다.
const REMOVED_POOLS_DIR: &str = ".removed-pools";

/// 사람이 이 풀을 지웠다고 적는다. 폴더가 안 보이는 것만으로는 지운 것인지 못 읽은 것인지 알 수 없어 따로 남긴다.
pub fn mark_pool_removed(root: &Path, pool: &str) -> std::io::Result<()> {
    if !is_account_name(pool) {
        return Err(std::io::Error::other("풀 이름이 문법에 맞지 않는다"));
    }
    let dir = root.join(REMOVED_POOLS_DIR);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(pool), b"")
}

/// [`mark_pool_removed`] 를 거둔다 — 지우기가 실패했거나 같은 이름의 풀이 다시 생겼다.
pub fn unmark_pool_removed(root: &Path, pool: &str) {
    if is_account_name(pool) {
        let _ = fs::remove_file(root.join(REMOVED_POOLS_DIR).join(pool));
    }
}

/// 사람이 이 기기에서 지웠고 지금도 없는 풀 이름(새로 지운 것부터 [`MAX_REPORTED_POOLS`] 개, 사전순).
///
/// 같은 이름의 풀이 다시 생겼으면 표식을 거두고 싣지 않는다. 계정 폴더가 남았거나 못 읽어 풀인지 모르면 싣지 않고 표식은
/// 둔다. 서버가 받았는지 알 수 없으므로 표식은 남겨 두고 붙을 때마다 다시 싣는다(서버는 되풀이해도 같다).
pub fn removed_pools(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Vec<String> {
    let root = accounts_root(harness, &get, home);
    let Ok(rd) = fs::read_dir(root.join(REMOVED_POOLS_DIR)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if !is_account_name(&name) {
            continue;
        }
        if named_pool_size(harness, &name, &get, home).is_some() {
            unmark_pool_removed(&root, &name);
            continue;
        }
        if !dir_names(&root.join(&name)).is_ok_and(|a| a.is_empty()) {
            continue;
        }
        let at = e.metadata().and_then(|m| m.modified()).ok();
        found.push((at, name));
    }
    found.sort_by(|a, b| b.cmp(a));
    found.truncate(MAX_REPORTED_POOLS);
    let mut names: Vec<String> = found.into_iter().map(|(_, n)| n).collect();
    names.sort();
    names
}

/// `NotFound` 가 난 자리가 **정말 없나** — 끊긴 링크(예: 빠진 외장 디스크)도 `NotFound` 라서, 남아 있는 가장 가까운
/// 윗자리까지 거슬러 본다. 링크가 끊겼거나 그새 다시 생겼으면 `Err`(모름)이고, 그새 지워진 것은 `Ok`(없음)다.
fn confirm_absent(path: &Path) -> std::io::Result<()> {
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(p) {
            Ok(_) if p == path => return Err(std::io::Error::other("링크가 끊겼거나 다시 생겼다")),
            // 윗자리가 링크면 그 대상까지 살아 있어야 아랫자리를 「없음」으로 본다.
            Ok(_) => return fs::metadata(p).map(|_| ()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// 목록에서 본 이름이 디렉터리인가. 그새 지워졌으면 거짓이고, 끊긴 링크거나 못 읽으면 `Err` 다.
fn is_dir_now(path: &Path) -> std::io::Result<bool> {
    match fs::metadata(path) {
        Ok(m) => Ok(m.is_dir()),
        Err(e) if e.kind() == ErrorKind::NotFound => confirm_absent(path).map(|()| false),
        Err(e) => Err(e),
    }
}

/// 뿌리 아래 디렉터리 이름 — [`load_claude_accounts`] 와 같은 것을 고르되 **못 읽음을 삼키지 않는다**. 뿌리가 없으면 빈
/// 목록이고, 뿌리나 그 아래 이름이 끊긴 링크면 `Err` 다.
fn dir_names(root: &Path) -> std::io::Result<Vec<String>> {
    let rd = match fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return confirm_absent(root).map(|()| Vec::new());
        }
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for e in rd {
        // UTF-8 이 아닌 이름은 계정 이름 문법에 맞을 수 없다.
        let Ok(n) = e?.file_name().into_string() else {
            continue;
        };
        if !is_account_name(&n) {
            continue;
        }
        if is_dir_now(&root.join(&n))? {
            out.push(n);
        }
    }
    Ok(out)
}

/// JSON 파일을 읽는다 — 없으면 `None`, 못 읽거나 깨졌거나 끊긴 링크면 `Err`.
fn json_if_present(path: &Path) -> std::io::Result<Option<Value>> {
    match fs::read(path) {
        Ok(b) => serde_json::from_str(&String::from_utf8_lossy(&b))
            .map(Some)
            .map_err(std::io::Error::other),
        Err(e) if e.kind() == ErrorKind::NotFound => confirm_absent(path).map(|()| None),
        Err(e) => Err(e),
    }
}

/// `pools` 에 없는 이름이 모두 「풀이 아님」으로 확인되나. 모르면 거짓이나 `Err` 다.
fn rest_is_absent(
    harness: AccountHarness,
    get: &dyn Fn(&str) -> Option<String>,
    home: &Path,
    pools: &[(String, PoolSize)],
) -> std::io::Result<bool> {
    let known = |n: &str| pools.iter().any(|(p, _)| p == n);
    let root = accounts_root(harness, get, home);
    let names = dir_names(&root)?;
    let path = pools_file_path(harness, &root, get).map_err(std::io::Error::other)?;
    if json_if_present(&path)?.is_none() {
        // 풀 설정이 없으면 뿌리 아래 디렉터리는 풀이 아니라 평평한 계정이다. 옛 꼴의 기본 풀만 `active.json` 에서 온다.
        if harness.spec().legacy == LegacyLayout::FlatActive && !known(CODEX_DEFAULT_POOL) {
            let active = codex_active_file_path(&root, get).map_err(std::io::Error::other)?;
            // [`codex_default_pool_account`] 는 `auth.json` 을 못 본 것도 「로그인 없음」으로 본다 — 여기서 가른다.
            let active = json_if_present(&active)?.and_then(|v| v.get("active").and_then(name_of));
            for dir in active.iter().flat_map(|a| codex_active_dirs(&root, a)) {
                let auth = dir.join("auth.json");
                match fs::symlink_metadata(&auth) {
                    // 앞에서는 못 봤는데 지금은 있다 — 그새 바뀌었다.
                    Ok(_) => return Ok(false),
                    Err(e) if e.kind() == ErrorKind::NotFound => confirm_absent(&auth)?,
                    Err(e) => return Err(e),
                }
            }
        }
        return Ok(true);
    }
    for n in names.iter().filter(|n| !known(n)) {
        // 계정이 없는 풀은 「없음」이다. 계정이 있는데 풀로 풀리지 않았으면 까닭을 모른다.
        if !dir_names(&root.join(n))?.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 상한 없이 전부 — [`scan_pools`] 가 상한에서 잘렸는지 알아야 한다.
fn all_pool_sizes(
    harness: AccountHarness,
    get: &dyn Fn(&str) -> Option<String>,
    home: &Path,
) -> Vec<(String, PoolSize)> {
    let root = accounts_root(harness, get, home);
    let mut names: Vec<String> = load_claude_accounts(&root, None)
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    if harness.spec().legacy == LegacyLayout::FlatActive {
        names.push(CODEX_DEFAULT_POOL.to_string());
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter_map(|n| named_pool_size(harness, &n, get, home).map(|s| (n, s)))
        .collect()
}

#[cfg(all(test, unix))]
mod scan_tests {
    use super::is_dir_now;
    use std::fs;

    /// 목록을 읽은 뒤 지워진 폴더는 「없음」이고, 이름이 남은 끊긴 링크는 「모름」이다.
    #[test]
    fn a_folder_deleted_after_listing_is_absent_but_a_broken_link_is_unknown() {
        let root = std::env::temp_dir().join(format!("hk-acct-vanish-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("team")).unwrap();
        let listed = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
        assert!(is_dir_now(&listed).unwrap());
        fs::remove_dir(&listed).unwrap();
        assert!(!is_dir_now(&listed).unwrap());
        std::os::unix::fs::symlink(root.join("gone"), &listed).unwrap();
        assert!(is_dir_now(&listed).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
