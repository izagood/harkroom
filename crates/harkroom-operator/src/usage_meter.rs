//! 공급자 사용률 요청(s21c3d-3) — TS `claudeAccounts.ts::providerUsage`·`codexAccounts.ts::providerUsage`·
//! `server.ts::readUsageRequest` 의 Rust 판.
//!
//! - 측정은 claude 는 `api_then_cli`(API 먼저, 안 되면 CLI), codex 는 `cli_then_api`(CLI 먼저), grok 은 CLI 만 **캐시**(`UsageCache`, TTL 2분) 너머로 한다.
//!   화면 요청과 폴러가 같은 계정을 따로 재지 않게 claude 캐시 하나를 함께 쓴다(TS `measureUsage`).
//! - 응답에는 잰 결과만 싣는다 — 토큰·URL·CLI 원문은 싣지 않는다(`Measured` 의 칸이 전부다).
//! - 계정마다 함께 잰다(TS `Promise.all`) — 다만 동시에 도는 측정은 `MAX_PARALLEL` 개까지다.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::claude_accounts::Layout;
use crate::provider_usage::cache::{CacheOpts, UsageCache, sign_in_cache_key};
use crate::provider_usage::cli::{
    CleanEnvRun, PROBE_TIMEOUT, StdRunCommand, StdSpawnRpc, claude_cli_usage, codex_cli_usage,
    default_usage_probe_dir, grok_cli_usage,
};
use crate::provider_usage::{
    Measured, UreqUsageHttp, api_then_cli, cli_then_api, fetch_claude_provider_usage,
    fetch_codex_provider_usage, read_claude_token, read_codex_token,
};

/// 동시에 도는 측정 상한. claude 는 대개 HTTP 한 번으로 끝나지만(`api_then_cli`) 폴백이면 CLI 자식 프로세스라,
/// 계정이 많아도 한꺼번에 수십 개 띄우지 않는다. 묶음은 가장 느린 칸을 기다리므로 흔한 계정 수는 한 묶음에 든다.
pub const MAX_PARALLEL: usize = 8;

/// TS `ProviderUsageRequest`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageRequest {
    pub force: bool,
    pub pool: Option<String>,
    pub account: Option<String>,
}

/// TS `readUsageRequest` — 객체가 아니면 빈 요청, 칸의 타입이 틀리면 거절.
pub fn read_usage_request(payload: Option<&Value>) -> Result<UsageRequest, String> {
    let Some(Value::Object(o)) = payload else {
        return Ok(UsageRequest::default());
    };
    let force = match o.get("force") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("force 가 boolean 이 아니다".into()),
    };
    let text = |k: &str, msg: &str| -> Result<Option<String>, String> {
        match o.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(msg.into()),
        }
    };
    let pool = text("pool", "pool 이 문자열이 아니다")?;
    let account = text("account", "account 가 문자열이 아니다")?;
    Ok(UsageRequest {
        force,
        pool,
        account,
    })
}

type MeasureDir = Arc<dyn Fn(&Path, f64) -> Measured + Send + Sync>;

/// (실행 파일, 계정 폴더, 지금) → 잰 값.
type MeasureGrok = Arc<dyn Fn(&Path, &Path, f64) -> Measured + Send + Sync>;
/// 판을 확인한 `grok`. 프로세스를 띄워 확인하므로 실제로 잴 때만 부른다.
pub type GrokExe = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// claude·codex·grok 사용률 측정기. 복제는 같은 캐시를 가리킨다.
#[derive(Clone)]
pub struct UsageMeters {
    pub claude_cache: Arc<UsageCache>,
    pub codex_cache: Arc<UsageCache>,
    grok_cache: Arc<UsageCache>,
    claude: MeasureDir,
    codex: MeasureDir,
    grok: MeasureGrok,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
}

fn wall_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

impl UsageMeters {
    /// 운영 배선 — CLI 는 `claude`·`codex`, API 는 ureq, 캐시는 TTL 2분, 시계는 벽시계.
    pub fn system() -> Self {
        let probe: Arc<PathBuf> = Arc::new(default_usage_probe_dir());
        let http = Arc::new(UreqUsageHttp::default());
        let (p1, h1) = (probe.clone(), http.clone());
        // Claude 는 API 먼저 — 냉 캐시(오퍼레이터를 새로 띄운 뒤 첫 화면)에 계정마다 node CLI 를 띄우면
        // 5계정이 16초 걸렸다(`api_then_cli` 주석의 실측).
        let claude: MeasureDir = Arc::new(move |dir: &Path, at: f64| {
            api_then_cli(
                || fetch_claude_provider_usage(dir, at, h1.as_ref(), &read_claude_token),
                || claude_cli_usage(dir, at, &StdRunCommand, &p1),
            )
        });
        let p2 = probe.clone();
        let codex: MeasureDir = Arc::new(move |home: &Path, at: f64| {
            cli_then_api(
                || codex_cli_usage(home, at, &StdSpawnRpc, &p2, PROBE_TIMEOUT),
                || fetch_codex_provider_usage(home, at, http.as_ref(), &read_codex_token),
            )
        });
        Self::with(
            UsageCache::system(),
            UsageCache::system(),
            claude,
            codex,
            Arc::new(wall_ms),
        )
        .with_grok(
            UsageCache::system(),
            Arc::new(move |exe: &Path, home: &Path, at: f64| {
                grok_cli_usage(exe, home, at, &CleanEnvRun, &probe)
            }),
        )
    }

    /// grok 을 재는 길을 꽂는다. 꽂지 않으면 늘 실패로 답한다.
    pub fn with_grok(mut self, cache: Arc<UsageCache>, grok: MeasureGrok) -> Self {
        self.grok_cache = cache;
        self.grok = grok;
        self
    }

    pub fn with(
        claude_cache: Arc<UsageCache>,
        codex_cache: Arc<UsageCache>,
        claude: MeasureDir,
        codex: MeasureDir,
        now: Arc<dyn Fn() -> f64 + Send + Sync>,
    ) -> Self {
        UsageMeters {
            claude_cache,
            codex_cache,
            grok_cache: UsageCache::system(),
            claude,
            codex,
            grok: Arc::new(|_: &Path, _: &Path, at| Measured::failed(at, "cli-unavailable")),
            now,
        }
    }

    /// TS `measureUsage(dir, at, mode)` — claude 계정 하나. 폴러도 이것을 쓴다(같은 캐시).
    pub fn measure_claude(&self, dir: &Path, at: f64, opts: CacheOpts) -> Measured {
        let f = self.claude.clone();
        let d = dir.to_path_buf();
        let key = sign_in_cache_key(
            &dir.to_string_lossy(),
            crate::claude_usage_poller::read_sign_in_key(dir).as_deref(),
        );
        self.claude_cache.get(&key, move || f(&d, at), opts)
    }

    fn measure_codex(&self, home: &Path, at: f64, opts: CacheOpts) -> Measured {
        let f = self.codex.clone();
        let h = home.to_path_buf();
        self.codex_cache
            .get(&home.to_string_lossy(), move || f(&h, at), opts)
    }

    /// 폴러 경로 — 지금 시각으로, 캐시 기본 모드(TS `port.measureUsage(configDir)`).
    /// `fresh` 는 사람이 누른 새로고침이다 — 2분 캐시 대신 [`REFRESH_SKIP_MS`](crate::claude_usage_poller::REFRESH_SKIP_MS) 안의 값만 그대로 쓴다.
    pub fn poller_measure(&self, dir: &Path, fresh: bool) -> Measured {
        let opts = CacheOpts {
            within_ms: fresh.then_some(crate::claude_usage_poller::REFRESH_SKIP_MS),
            ..CacheOpts::default()
        };
        self.measure_claude(dir, (self.now)(), opts)
    }

    /// TS `claudeAccounts.providerUsage(req)`.
    pub fn claude_snapshot(&self, layout: &Layout, req: &UsageRequest) -> Value {
        let at = (self.now)();
        let targets: Vec<(String, String, PathBuf)> = layout
            .pools
            .iter()
            .flat_map(|(pool, accounts)| {
                accounts
                    .iter()
                    .map(move |a| (pool.clone(), a.name.clone(), a.dir.clone()))
            })
            .collect();
        let want_pool = req.pool.clone().unwrap_or_default();
        let measured = in_batches(&targets, |(pool, name, dir)| {
            let forced = req.force
                && req
                    .account
                    .as_ref()
                    .is_none_or(|a| a == name && *pool == want_pool);
            self.measure_claude(dir, at, mode(forced))
        });
        let accounts = targets
            .iter()
            .zip(measured)
            .map(|((pool, name, _), m)| entry(name, Some(pool), &m))
            .collect::<Vec<_>>();
        json!({ "measuredAtMs": crate::provider_usage::ms_value(at), "accounts": accounts })
    }

    /// 시스템 기본 로그인(`''`) 먼저, 그다음 풀 구조의 계정마다(`pool` 을 싣는다 — 화면이 (풀, 계정)으로 찾는다).
    ///
    /// **로그인 파일이 없는 폴더에서는 codex 를 띄우지 않는다.** codex 는 `CODEX_HOME` 으로 받은 폴더에 `skills/`·`tmp/` 를
    /// 만든다 — 풀 폴더를 계정으로 잘못 보고 띄우면 그 둘이 풀의 계정으로 잡히고 러너가 그리로 넘어간다. 풀 설정 파일이
    /// 없는 옛 꼴에서는 로그인한 계정이 없는 풀 폴더와 계정 폴더가 이름만으로 갈리지 않아, 이 판정이 마지막 막이다.
    pub fn codex_snapshot(&self, system_home: &Path, layout: &Layout, req: &UsageRequest) -> Value {
        let at = (self.now)();
        let mut homes = vec![(None, String::new(), system_home.to_path_buf())];
        homes.extend(layout.pools.iter().flat_map(|(pool, accounts)| {
            accounts
                .iter()
                .map(move |a| (Some(pool.clone()), a.name.clone(), a.dir.clone()))
        }));
        let measured = in_batches(&homes, |(pool, account, home)| {
            if pool.is_some()
                && !harkroom_accounts::account_logged_in(
                    harkroom_accounts::AccountHarness::Codex,
                    home,
                )
            {
                return Measured::failed(at, "no-credentials");
            }
            // 풀을 안 싣는 앱이 있다 — 그때는 이름이 같은 계정을 풀마다 다 새로 잰다.
            let forced = req.force
                && req.account.as_ref().is_none_or(|a| a == account)
                && req
                    .pool
                    .as_ref()
                    .is_none_or(|p| p == pool.as_deref().unwrap_or_default());
            self.measure_codex(home, at, mode(forced))
        });
        let accounts = homes
            .iter()
            .zip(measured)
            .map(|((pool, account, _), m)| entry(account, pool.as_deref(), &m))
            .collect::<Vec<_>>();
        json!({ "measuredAtMs": crate::provider_usage::ms_value(at), "accounts": accounts })
    }

    /// 연결(풀)의 계정마다. 로그인 파일이 없는 폴더로는 grok 을 띄우지 않는다.
    ///
    /// 캐시 열쇠에 로그인 파일의 수정 시각을 섞는다 — 로그인은 사람이 터미널에서 해 끝났다는 통지가 없으므로, 다른 계정으로
    /// 다시 로그인한 뒤 앞 계정의 값이 남지 않게 하는 길이 이것뿐이다.
    pub fn grok_snapshot(&self, layout: &Layout, req: &UsageRequest, exe: GrokExe) -> Value {
        let at = (self.now)();
        let targets: Vec<(&str, &str, &Path)> = layout
            .pools
            .iter()
            .flat_map(|(pool, accounts)| {
                accounts
                    .iter()
                    .map(move |a| (pool.as_str(), a.name.as_str(), a.dir.as_path()))
            })
            .collect();
        let measured = in_batches(&targets, |(pool, name, dir)| {
            let grok = harkroom_accounts::AccountHarness::Grok;
            if !harkroom_accounts::account_logged_in(grok, dir) {
                return Measured::failed(at, "no-credentials");
            }
            let forced = req.force
                && req.account.as_ref().is_none_or(|a| a == name)
                && req.pool.as_ref().is_none_or(|p| p == pool);
            let (f, exe, home) = (self.grok.clone(), exe.clone(), dir.to_path_buf());
            let key = sign_in_cache_key(&dir.to_string_lossy(), grok_sign_in(dir).as_deref());
            self.grok_cache.get(
                &key,
                move || match exe() {
                    Some(exe) => f(&exe, &home, at),
                    None => Measured::failed(at, "cli-unavailable"),
                },
                mode(forced),
            )
        });
        let accounts = targets
            .iter()
            .zip(measured)
            .map(|((pool, name, _), m)| entry(name, Some(pool), &m))
            .collect::<Vec<_>>();
        json!({ "measuredAtMs": crate::provider_usage::ms_value(at), "accounts": accounts })
    }
}

/// 로그인 파일의 수정 시각 — 내용은 읽지 않는다.
fn grok_sign_in(dir: &Path) -> Option<String> {
    let t = std::fs::metadata(dir.join("auth.json"))
        .ok()?
        .modified()
        .ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(d.as_nanos().to_string())
}

/// 화면 경로 — 지난 값을 곧바로 돌려주고 뒤에서 다시 잰다(`stale`). 사람이 [Refresh usage] 를 눌렀으면 새 값을 기다린다.
fn mode(forced: bool) -> CacheOpts {
    if forced {
        CacheOpts {
            force: true,
            ..CacheOpts::default()
        }
    } else {
        CacheOpts {
            stale: true,
            ..CacheOpts::default()
        }
    }
}

/// TS `{ account, pool?, ...measured }` — `account`·`pool` 이 앞, 잰 칸이 뒤(키 순서도 TS 와 같다).
fn entry(account: &str, pool: Option<&str>, m: &Measured) -> Value {
    let mut o = Map::new();
    o.insert("account".into(), json!(account));
    if let Some(p) = pool {
        o.insert("pool".into(), json!(p));
    }
    if let Ok(Value::Object(rest)) = serde_json::to_value(m) {
        o.extend(rest);
    }
    Value::Object(o)
}

/// 차례를 지키며 `MAX_PARALLEL` 개씩 함께 돌린다. 한 측정이 panic 하면 그 칸은 `network` 실패로 친다.
fn in_batches<T: Sync>(items: &[T], f: impl Fn(&T) -> Measured + Sync) -> Vec<Measured> {
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(MAX_PARALLEL) {
        std::thread::scope(|s| {
            let hs: Vec<_> = chunk.iter().map(|t| s.spawn(|| f(t))).collect();
            for h in hs {
                out.push(
                    h.join()
                        .unwrap_or_else(|_| Measured::failed(wall_ms(), "network")),
                );
            }
        });
    }
    out
}

#[cfg(test)]
mod tests;
