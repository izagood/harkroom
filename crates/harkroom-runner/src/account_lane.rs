//! 이 러너의 claude 계정 축(L3c-3b) — 정본 `main.ts` 의 `loadLane`·`createLiveAccountLane`·`presentAccounts`·`laneFor` 몫.
//!
//! - 풀 해석은 `harkroom-accounts`(L3c-3a, TS 실행 골든과 대조한 함수)를 그대로 부른다 — 오퍼레이터의 러너 고르기와 **같은 함수**다.
//! - 축은 **턴마다 다시 읽는다**(5초 안의 재요청은 앞 값). 지운 계정은 빠지고 새 계정은 들어온다. 다시 읽기가 실패하면 앞 목록에서
//!   지운 계정만 뺀다(경고는 같은 문구면 한 번). 디렉터리가 없는 계정을 축에 남기면 claude 가 그 경로를 새로 만들어 미로그인으로 뜬다.
//! - 스레드별 고르기(`AccountAssigner::lane_for`)도 이 축을 본다. 고른 뒤에도 지운 계정을 한 번 더 거른다(`present_accounts`).
//! - 시도마다의 `CLAUDE_CONFIG_DIR`·기록 홈은 이 축의 계정에서만 나온다(`turn_attempt_account::AttemptAccount`).
use crate::account_assign::{
    AccountAssigner, AccountAssignerDeps, ClaudeAccount, ClaudePoolLane, CurrentLane, Lane,
    create_account_assigner,
};
use crate::session_store::SessionStore;
use crate::turn_attempt_account::LaneSnapshot;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// lane 러너의 계정 폴더 이름(정본 `stateDir.ts` `providerLaneClaudeDir` = `<상태 폴더>/claude-provider-lane`).
pub const PROVIDER_LANE_CLAUDE_DIR: &str = "claude-provider-lane";
/// lane 러너의 계정 이름(정본 `providerLaneAccount.name`).
pub const PROVIDER_LANE_ACCOUNT: &str = "provider-lane";

/// lane 러너의 계정 축 — **이 에이전트 전용 폴더 하나**(정본 `providerLaneAccount`, security ⓒ). 풀·`~/.claude` 를 읽지 않는다.
/// 이 폴더는 비어 있어야 정상이다(로그인이 없다) — 키는 턴마다 env 로만 든다.
pub fn provider_lane_account(state_dir: &Path) -> ClaudeAccount {
    ClaudeAccount {
        name: PROVIDER_LANE_ACCOUNT.to_string(),
        config_dir: state_dir.join(PROVIDER_LANE_CLAUDE_DIR),
        pool: None,
    }
}

/// 이 러너의 기본 계정 축 — 축 묶음이 없을 때도 lane 러너는 **기본 로그인 축으로 띄우지 않는다**(L3c-3d, security 조건).
pub fn fallback_lane(runner_env: &BTreeMap<String, String>, state_dir: &Path) -> Lane {
    if runner_env.get("HARKROOM_PROVIDER_LANE").map(String::as_str) == Some("1") {
        vec![Some(provider_lane_account(state_dir))]
    } else {
        vec![None]
    }
}

/// 다시 읽기 최소 간격(정본 `minIntervalMs` 5초).
pub const LANE_REFRESH_MIN: Duration = Duration::from_secs(5);

fn account_of(a: harkroom_accounts::ClaudeAccount) -> ClaudeAccount {
    ClaudeAccount {
        name: a.name,
        config_dir: a.config_dir,
        pool: a.pool,
    }
}

/// 풀 해석의 입력(기동 때 한 번 정한다). env 는 러너 env 다 — 오퍼레이터가 판정할 때 본 값과 같다.
#[derive(Clone, Debug)]
pub struct LaneSource {
    pub root: PathBuf,
    pub agent_id: String,
    /// `HARKROOM_CLAUDE_POOL`.
    pub forced_pool: Option<String>,
    /// `HARKROOM_CLAUDE_ACCOUNTS`.
    pub order: Option<String>,
    pub env: BTreeMap<String, String>,
    /// 있으면 디스크를 읽지 않고 늘 이 축이다(lane 러너 — 정본 `loadLane` 의 `providerLaneOn` 갈래).
    pub fixed: Option<CurrentLane>,
    /// 풀 env 의 새 이름과 옛 이름이 서로 다른 값이다 — 어느 풀인지 짐작하지 않고 `load` 가 이 글로 실패한다(풀 이름은 없다).
    pub pool_env_conflict: Option<String>,
    /// 이 축이 어느 하네스의 계정 묶음인가(C1b). claude 가 기본 — codex 축은 [`LaneSource::codex_from_env`] 로만 만든다.
    pub harness: harkroom_accounts::AccountHarness,
}

impl LaneSource {
    /// lane 러너의 축 — lane 전용 폴더 하나. 폴더를 0700 으로 만든다(정본 `mkdir(providerLaneClaudeDir, 0o700)`). 링크·남의 폴더면 `Err`.
    pub fn provider_lane(state_dir: &Path) -> std::io::Result<Self> {
        let account = provider_lane_account(state_dir);
        ensure_lane_dir(&account.config_dir)?;
        Ok(LaneSource {
            root: account.config_dir.clone(),
            agent_id: String::new(),
            forced_pool: None,
            order: None,
            env: BTreeMap::new(),
            fixed: Some(CurrentLane {
                pool: None,
                lane: vec![Some(account)],
                chain: None,
            }),
            pool_env_conflict: None,
            harness: harkroom_accounts::AccountHarness::Claude,
        })
    }

    /// codex 계정 축(C1b) — 뿌리는 codex 계정 뿌리, 풀 설정은 codex 풀 파일이다. 풀 설정 파일이 없으면 축은 비고(`[None]`),
    /// codex 턴은 지금 길(`active.json` 계정 하나의 홈)로 돈다. 강제 풀·순서 env 는 claude 것이라 읽지 않는다 — 그 턴의 풀은
    /// 서버가 정하는 길(C2)이 따로 붙는다.
    pub fn codex_from_env(env: &BTreeMap<String, String>, home: &Path, agent_id: &str) -> Self {
        Self::harness_from_env(
            harkroom_accounts::AccountHarness::Codex,
            env,
            home,
            agent_id,
        )
    }

    /// claude 밖에서 러너가 자기 계정 축을 세울 하네스들(H11c-2 B1) — 등록부 `pool_turns` 줄 가운데 claude 를 뺀 것.
    /// C(H11c-2) 부터 codex·opencode·kilo·pi 다(omp 는 D 까지 `pool_turns` 거짓). lane 러너는 부르지 않는다.
    pub fn pool_axis_sources(
        env: &BTreeMap<String, String>,
        home: &Path,
        agent_id: &str,
    ) -> Vec<Self> {
        harkroom_accounts::AccountHarness::ALL
            .into_iter()
            .filter(|h| *h != harkroom_accounts::AccountHarness::Claude && h.spec().pool_turns)
            .map(|h| Self::harness_from_env(h, env, home, agent_id))
            .collect()
    }

    /// 등록부 하네스 하나의 계정 축(H11a) — claude 는 [`LaneSource::from_env`](강제 풀·순서 env 가 claude 것이다),
    /// 나머지는 등록부의 계정 뿌리·풀 설정 파일만 읽는 축이다.
    pub fn harness_from_env(
        harness: harkroom_accounts::AccountHarness,
        env: &BTreeMap<String, String>,
        home: &Path,
        agent_id: &str,
    ) -> Self {
        if harness == harkroom_accounts::AccountHarness::Claude {
            return Self::from_env(env, home, agent_id);
        }
        let get = |k: &str| env.get(k).cloned();
        LaneSource {
            root: harkroom_accounts::accounts_root(harness, get, home),
            agent_id: agent_id.to_string(),
            forced_pool: None,
            order: None,
            env: env.clone(),
            fixed: None,
            pool_env_conflict: None,
            harness,
        }
    }

    pub fn from_env(env: &BTreeMap<String, String>, home: &Path, agent_id: &str) -> Self {
        let get = |k: &str| env.get(k).cloned();
        // 새 이름(`HARKROOM_ACCOUNT_POOL`)과 한 릴리스 동안의 옛 이름을 한 함수로 읽는다 — 둘이 다르면 고르지 않는다.
        let (forced_pool, pool_env_conflict) = match harkroom_accounts::forced_pool_env(get) {
            Ok(p) => (p.filter(|s| !s.is_empty()), None),
            Err(e) => (None, Some(e.to_string())),
        };
        LaneSource {
            root: harkroom_accounts::claude_accounts_root(get, home),
            agent_id: agent_id.to_string(),
            forced_pool,
            order: env.get("HARKROOM_CLAUDE_ACCOUNTS").cloned(),
            env: env.clone(),
            fixed: None,
            pool_env_conflict,
            harness: harkroom_accounts::AccountHarness::Claude,
        }
    }

    /// 정본 `loadClaudeAccountLane` → `CurrentLane`(계정이 없으면 축 `[None]`).
    pub fn load(&self) -> Result<CurrentLane, String> {
        if let Some(f) = &self.fixed {
            return Ok(f.clone());
        }
        if let Some(conflict) = &self.pool_env_conflict {
            return Err(conflict.clone());
        }
        let mut l = harkroom_accounts::load_account_lane(
            self.harness,
            &self.root,
            &self.agent_id,
            self.forced_pool.as_deref(),
            self.order.as_deref(),
            |k| self.env.get(k).cloned(),
        )?;
        if self.harness == harkroom_accounts::AccountHarness::Codex {
            drop_signed_out(self.harness, &mut l);
        }
        if self.harness == harkroom_accounts::AccountHarness::Grok {
            only_first_account(&mut l);
        }
        let accounts: Vec<ClaudeAccount> = l.accounts.into_iter().map(account_of).collect();
        Ok(CurrentLane {
            pool: l.pool,
            lane: to_lane(accounts),
            chain: l.chain.map(|c| {
                c.into_iter()
                    .map(|p| ClaudePoolLane {
                        pool: p.pool,
                        accounts: p.accounts.into_iter().map(account_of).collect(),
                    })
                    .collect()
            }),
        })
    }
}

/// 로그인 파일이 없는 계정을 후보에서 뺀다 — 한도로 넘어간 턴이 로그인 화면에서 멈추지 않게. 축을 읽을 때마다 디스크로 다시
/// 판정하므로 로그인하면 다음 읽기에 돌아온다.
///
/// **하나도 안 남으면 거르지 않는다.** 빈 축은 `[None]`(활성 계정·시스템 기본 로그인)으로 풀려 풀 밖의 구독을 쓰게 된다 —
/// 그대로 두면 지금처럼 로그인 화면에서 「사람 손이 필요하다」로 멈추고, 사람이 그 터미널에서 로그인할 수 있다.
fn drop_signed_out(
    harness: harkroom_accounts::AccountHarness,
    l: &mut harkroom_accounts::ClaudeAccountLane,
) {
    let signed_in = |accounts: &[harkroom_accounts::ClaudeAccount]| -> Vec<_> {
        accounts
            .iter()
            .filter(|a| harkroom_accounts::account_logged_in(harness, &a.config_dir))
            .cloned()
            .collect()
    };
    let Some(chain) = l.chain.as_mut() else {
        let kept = signed_in(&l.accounts);
        if !kept.is_empty() {
            l.accounts = kept;
        }
        return;
    };
    let kept: Vec<_> = chain.iter().map(|p| signed_in(&p.accounts)).collect();
    // 대표값은 계정이 남은 첫 풀이다(`load_account_lane` 과 같은 규칙).
    let Some(head) = kept.iter().position(|k| !k.is_empty()) else {
        return;
    };
    l.pool = Some(chain[head].pool.clone());
    l.accounts = kept[head].clone();
    for (p, k) in chain.iter_mut().zip(kept) {
        p.accounts = k;
    }
}

/// 연결 하나에 계정 하나 — 한도가 차도 다음 계정·다음 풀로 넘어가지 않는다.
fn only_first_account(l: &mut harkroom_accounts::ClaudeAccountLane) {
    l.accounts.truncate(1);
    if let Some(chain) = l.chain.as_mut() {
        chain.retain(|p| Some(&p.pool) == l.pool.as_ref());
        chain.truncate(1);
        for p in chain {
            p.accounts.truncate(1);
        }
    }
}

fn to_lane(accounts: Vec<ClaudeAccount>) -> Lane {
    if accounts.is_empty() {
        vec![None]
    } else {
        accounts.into_iter().map(Some).collect()
    }
}

fn is_dir(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

/// 정본 `presentAccounts` — 디렉터리가 있는 계정만(링크는 따라간다). 전부 사라지면 `[None]`(시스템 기본 로그인).
pub fn present_accounts(lane: Lane) -> Lane {
    let kept: Lane = lane
        .into_iter()
        .filter(|a| a.as_ref().is_none_or(|a| is_dir(&a.config_dir)))
        .collect();
    if kept.is_empty() { vec![None] } else { kept }
}

fn present_chain(chain: Option<Vec<ClaudePoolLane>>) -> Option<Vec<ClaudePoolLane>> {
    chain.map(|c| {
        c.into_iter()
            .map(|p| ClaudePoolLane {
                pool: p.pool,
                accounts: p
                    .accounts
                    .into_iter()
                    .filter(|a| is_dir(&a.config_dir))
                    .collect(),
            })
            .collect()
    })
}

struct LiveState {
    last: CurrentLane,
    read_at: Option<Instant>,
    warned: Option<String>,
}

/// lane 폴더를 0700 으로 만들고(없으면) **링크가 아닌 진짜 폴더이며 내 소유**인지 본다. 아니면 `Err` — 그 자리에 링크가 놓이면
/// `CLAUDE_CONFIG_DIR` 가 링크 너머(예: 사람의 `~/.claude`)를 가리킬 수 있다(#2129 security 조건). 닫힌 쪽: 호출자는 띄우지 않는다.
#[cfg(unix)]
pub fn ensure_lane_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let m = std::fs::symlink_metadata(dir)?;
    let bad = |why: &str| Err(std::io::Error::other(why.to_owned()));
    if m.file_type().is_symlink() || !m.is_dir() {
        return bad("lane dir is not a real directory");
    }
    // SAFETY: geteuid 는 인자가 없고 실패하지 않는다.
    if m.uid() != unsafe { libc::geteuid() } {
        return bad("lane dir is not owned by this user");
    }
    Ok(())
}

/// Windows: 비공개 DACL 로 만들고(없으면) reparse point 아닌 폴더이며 소유자가 나이고 DACL 이 나·SYSTEM 에게만 열렸는지 본다.
/// 닫힌 쪽은 유닉스와 같다 — 아니면 `Err`, 호출자는 띄우지 않는다.
#[cfg(windows)]
pub fn ensure_lane_dir(dir: &Path) -> std::io::Result<()> {
    harkroom_os::privfs::ensure_owned_private_dir(dir)
}

/// 정본 `createLiveAccountLane` — 턴마다 다시 읽는 축.
pub struct LiveAccountLane {
    source: LaneSource,
    state: Mutex<LiveState>,
    log: Box<dyn Fn(&str) + Send + Sync>,
}

impl LiveAccountLane {
    pub fn new(
        source: LaneSource,
        initial: CurrentLane,
        log: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        LiveAccountLane {
            source,
            state: Mutex::new(LiveState {
                last: initial,
                read_at: Some(Instant::now()),
                warned: None,
            }),
            log,
        }
    }

    /// 지금 축. 5초 안이면 앞 값(지운 계정만 뺀다), 지났으면 다시 읽는다.
    pub fn current(&self) -> CurrentLane {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = st.read_at.is_some_and(|t| t.elapsed() < LANE_REFRESH_MIN);
        if !fresh {
            match self.source.load() {
                Ok(next) => {
                    st.last = next;
                    st.warned = None;
                }
                Err(e) => {
                    if st.warned.as_deref() != Some(e.as_str()) {
                        (self.log)(&format!(
                            "[claudeAccounts] 계정 축을 다시 읽지 못했다 — 앞 목록에서 지운 계정만 뺀다: {e}"
                        ));
                    }
                    st.warned = Some(e);
                }
            }
            st.read_at = Some(Instant::now());
        }
        let last = st.last.clone();
        // lane 러너: 축은 lane 전용 폴더 하나로 고정이다. 폴더가 사라져도 거르지 않고 다시 만든다 — 걸러서 `[None]`(기본 로그인)이
        // 되는 길을 막는다(L3c-3d, security 조건).
        if self.source.fixed.is_some() {
            // 링크·남의 폴더면 여기선 로그만 — 턴은 `ProviderLane` 이 키를 받기 전에 거른다(`claude_dir`).
            for a in last.lane.iter().flatten() {
                if let Err(e) = ensure_lane_dir(&a.config_dir) {
                    (self.log)(&format!(
                        "[claudeAccounts] lane 폴더를 쓸 수 없다({})",
                        e.kind()
                    ));
                }
            }
            return last;
        }
        CurrentLane {
            pool: last.pool,
            lane: present_accounts(last.lane),
            chain: present_chain(last.chain),
        }
    }

    /// 칩이 보는 몫(정본 `liveLane.snapshot()`).
    pub fn snapshot(&self) -> LaneSnapshot {
        let c = self.current();
        LaneSnapshot {
            pool: c.pool,
            chain: c.chain.unwrap_or_default(),
            lane: c.lane,
        }
    }
}

/// 러너 하나의 계정 축 묶음 — 다시 읽는 축 + 스레드별 고르기.
pub struct AccountLaneHub {
    live: Arc<LiveAccountLane>,
    assigner: AccountAssigner,
}

impl AccountLaneHub {
    /// 기동 때 축을 읽는다. 강제 풀이 없는 풀이면 `Err` — 정본처럼 러너가 뜨지 않는다(사람이 방금 친 의도를 무시하지 않는다).
    pub fn start(
        source: LaneSource,
        store: Arc<SessionStore>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Result<Self, String> {
        let initial = source.load()?;
        let root = source.root.clone();
        let log2 = Arc::clone(&log);
        let live = Arc::new(LiveAccountLane::new(
            source,
            initial.clone(),
            Box::new(move |l| log2(l)),
        ));
        let (s1, s2, s3) = (Arc::clone(&store), Arc::clone(&store), Arc::clone(&store));
        let mut deps = AccountAssignerDeps::new(initial.lane, initial.pool, root, move |k| {
            s1.get(k).and_then(|r| r.claude_account)
        });
        let cur = Arc::clone(&live);
        deps.current = Some(Box::new(move || cur.current()));
        deps.pinned_pool_of = Some(Box::new(move |k| {
            s2.get(k).and_then(|r| r.claude_pool).flatten()
        }));
        deps.session_id_of = Some(Box::new(move |k| s3.get(k).and_then(|r| r.session_id)));
        let log3 = Arc::clone(&log);
        deps.log = Some(Box::new(move |l| log3(l)));
        Ok(AccountLaneHub {
            live,
            assigner: create_account_assigner(deps),
        })
    }

    /// 이 스레드의 페일오버 순서(정본 `laneFor` → `presentAccounts`).
    pub fn lane_for(&self, thread_key: &str, model: Option<&str>) -> Lane {
        let lane = self.assigner.lane_for(thread_key, model);
        // lane 러너는 거르지 않는다(위 `current` 와 같은 까닭) — 기본 로그인 칸이 끼면 안 된다.
        if self.live.source.fixed.is_some() {
            return lane;
        }
        present_accounts(lane)
    }

    /// 그 턴의 계정 축(CR5). `turn_pool` 은 턴 칸 답에 실려 온 풀 — 있으면 **그 턴만** 그 풀을 강제 풀로 다시 읽는다(기동 때 값을
    /// 덮는다). 그 풀을 이 기기에서 풀지 못하면(읽기 실패·다른 풀로 풀림·계정 없음) 빈 축을 돌려 턴이 실패하게 한다 — 다른 풀·암묵 풀·
    /// 기본 로그인으로 넘어가지 않는다. lane 러너(`fixed`)는 이 값을 보지 않고 로그인 폴더도 읽지 않는다. 풀 이름은 로그에 적지 않는다.
    pub fn lane_for_turn(
        &self,
        thread_key: &str,
        model: Option<&str>,
        turn_pool: Option<&str>,
    ) -> Lane {
        let src = &self.live.source;
        let Some(pool) = turn_pool.filter(|_| src.fixed.is_none()) else {
            return self.lane_for(thread_key, model);
        };
        let turn_source = LaneSource {
            forced_pool: Some(pool.to_string()),
            // 그 턴의 풀은 오퍼레이터가 정했다 — 기동 env 의 충돌은 이 턴의 풀을 바꾸지 않는다.
            pool_env_conflict: None,
            ..src.clone()
        };
        let cur = match turn_source.load() {
            Ok(c) if c.pool.as_deref() == Some(pool) => c,
            // 오류 글에는 풀 이름·경로가 있다 — 싣지 않는다.
            _ => {
                (self.live.log)(
                    "[claudeAccounts] 이 턴에 정해진 계정 풀을 이 기기에서 풀지 못했다 — 턴을 실패로 닫는다",
                );
                return Vec::new();
            }
        };
        let accounts: Lane = cur
            .lane
            .into_iter()
            .filter(|a| a.as_ref().is_some_and(|a| is_dir(&a.config_dir)))
            .collect();
        if accounts.is_empty() {
            (self.live.log)(
                "[claudeAccounts] 이 턴에 정해진 계정 풀에 쓸 계정이 없다 — 턴을 실패로 닫는다",
            );
            return Vec::new();
        }
        let cur = CurrentLane {
            pool: cur.pool,
            lane: accounts,
            chain: None,
        };
        self.assigner
            .lane_for_in(thread_key, model, cur)
            .into_iter()
            .filter(|a| a.as_ref().is_some_and(|a| is_dir(&a.config_dir)))
            .collect()
    }

    /// 지금 축(스레드 고정 없이).
    pub fn current_lane(&self) -> Lane {
        self.live.current().lane
    }

    pub fn snapshot(&self) -> LaneSnapshot {
        self.live.snapshot()
    }
}

/// 터미널 턴의 계정 축(CR5). 정해진 풀이 없으면 기동 축(옛 동작), 있으면 **그 풀로만** — 풀을 턴마다 고를 수 없는 하네스·계정 축
/// 없는 러너·못 푼 풀은 `Err(고정 코드)` 로 띄우지 않는다. 풀 이름은 코드·로그에 싣지 않는다.
pub fn terminal_lane(
    pool: crate::rest::TerminalPool,
    hub: Option<&AccountLaneHub>,
    turn_pools: bool,
    key: &str,
    model: Option<&str>,
    fallback: impl FnOnce() -> Lane,
) -> Result<Lane, &'static str> {
    use crate::rest::TerminalPool;
    match (pool, hub) {
        (TerminalPool::Refused(code), _) => Err(code),
        (TerminalPool::Boot, Some(hub)) => Ok(hub.lane_for(key, model)),
        (TerminalPool::Boot, None) => Ok(fallback()),
        (TerminalPool::Pool(name), Some(hub)) if turn_pools => {
            let lane = hub.lane_for_turn(key, model, Some(&name));
            // lane 러너(`fixed`)는 풀을 보지 않고 제 폴더를 돌려준다 — 문지기가 그 모드에서 풀 조합을 막으므로 여기 오지 않는다.
            if lane
                .iter()
                .flatten()
                .all(|a| a.pool.as_deref() == Some(name.as_str()))
                && lane.iter().any(Option::is_some)
            {
                Ok(lane)
            } else {
                Err("combo_pool_unknown")
            }
        }
        (TerminalPool::Pool(_), _) => Err("combo_pool_unsupported"),
    }
}

#[cfg(test)]
#[path = "account_lane_tests.rs"]
mod tests;
