//! 옛 디스크 꼴 → `default` 풀 옮기기(H11a). 등록부 `legacy` 가 [`LegacyLayout::FlatActive`] 인 하네스(codex)만 탄다.
//!
//! 순서: 잠금 → `<뿌리>/default/` 만들기 → 활성이 **아닌** 계정부터 `rename`, 활성 계정은 맨 끝 → 풀 설정 쓰기(tmp→rename)
//! = **확정점** → 잠금 풀기. 확정점 앞에서 죽으면 다음 기동이 같은 순서로 이어 간다(이미 옮긴 계정은 건너뛴다). 그 사이
//! 풀 설정이 없으니 해석기는 옛 물러섬(`active.json` → 계정 하나짜리 `default` 풀)으로 돌고, 그 물러섬은
//! `default/<active>` 도 보므로 `default` 풀은 사라지지 않는다. 풀 이름은 처음부터 끝까지 `default` 라 서버 줄 정체
//! (주인, 하네스, `default`)가 그대로다.
//!
//! 같은 뿌리 안 `rename` 만 쓴다(복사 없음 — 로그인 파일을 두 벌 만들지 않는다). 계정 이름·경로는 로그에 싣지 않는다.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::{
    AccountHarness, CODEX_DEFAULT_POOL, LegacyLayout, accounts_root, codex_active_file_path,
    is_account_name, name_of, pools_file_path,
};

/// 잠금 파일 이름(계정 이름 문법 밖이라 계정·풀로 읽히지 않는다).
pub const MIGRATE_LOCK: &str = ".pool-migrate.lock";
/// 이보다 오래된 잠금은 죽은 프로세스가 남긴 것으로 보고 가져온다.
const STALE_LOCK: Duration = Duration::from_secs(300);

/// [`migrate_legacy_layout`] 의 결말.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrateOutcome {
    /// 옛 꼴이 없는 하네스이거나 이미 풀 설정이 있다.
    NotNeeded,
    /// 계정 뿌리가 없거나 옮길 계정이 없다(풀 설정도 쓰지 않는다 — 새 기기는 첫 로그인이 정한다).
    Empty,
    /// 커뮤니티마다 프로세스 모드 — 계정 뿌리를 여럿이 나눠 써서 여기서 옮기지 않는다.
    SkippedPerCommunity,
    /// 다른 프로세스가 옮기는 중.
    Locked,
    /// 옮겼다(계정 수).
    Migrated { accounts: usize },
}

/// 그 하네스의 옛 꼴을 `default` 풀로 옮긴다. 여러 번 불러도 같은 결과다.
pub fn migrate_legacy_layout(
    harness: AccountHarness,
    get: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Result<MigrateOutcome, String> {
    if harness.spec().legacy != LegacyLayout::FlatActive {
        return Ok(MigrateOutcome::NotNeeded);
    }
    if get("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() == Some("1") {
        return Ok(MigrateOutcome::SkippedPerCommunity);
    }
    let root = accounts_root(harness, &get, home);
    let pools = pools_file_path(harness, &root, &get)?;
    if fs::symlink_metadata(&pools).is_ok() {
        return Ok(MigrateOutcome::NotNeeded);
    }
    if !root.is_dir() {
        return Ok(MigrateOutcome::Empty);
    }
    let lock = root.join(MIGRATE_LOCK);
    if !take_lock(&lock)? {
        return Ok(MigrateOutcome::Locked);
    }
    let out = migrate_locked(harness, &root, &pools, &get);
    let _ = fs::remove_file(&lock);
    out
}

fn take_lock(lock: &Path) -> Result<bool, String> {
    for _ in 0..2 {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                return Ok(true);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let stale = fs::metadata(lock)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .is_some_and(|age| age > STALE_LOCK);
                if !stale {
                    return Ok(false);
                }
                let _ = fs::remove_file(lock);
            }
            Err(_) => return Err("계정 옮기기 잠금을 잡지 못했다".into()),
        }
    }
    Ok(false)
}

fn migrate_locked(
    harness: AccountHarness,
    root: &Path,
    pools: &Path,
    get: &impl Fn(&str) -> Option<String>,
) -> Result<MigrateOutcome, String> {
    let pool_dir = root.join(CODEX_DEFAULT_POOL);
    // 풀 자리가 링크·파일이면 그 너머로 옮기거나 권한을 바꾸지 않는다 — 진짜 디렉터리이거나 없을 때만 간다.
    match fs::symlink_metadata(&pool_dir) {
        Ok(m) if !m.is_dir() => {
            return Err("default 풀 자리가 디렉터리가 아니어서 옮기지 않았다".into());
        }
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err("default 풀 자리를 읽지 못했다".into()),
    }
    // 이름이 `default` 인 평평한 계정은 풀 폴더와 겹친다 — 손대지 않고 멈춘다(사람이 이름을 바꾼다).
    if crate::account_logged_in(harness, &pool_dir) {
        return Err("옛 계정 하나의 이름이 예약된 풀 이름과 같아 옮기지 않았다".into());
    }
    let active = codex_active_file_path(root, get)
        .ok()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("active").and_then(name_of));

    // 옮길 평평한 계정: 뿌리 바로 아래, 문법에 맞는 디렉터리(링크는 따르지 않는다), 풀 폴더 자신은 빼고.
    let mut flat: Vec<String> = fs::read_dir(root)
        .map_err(|_| "계정 뿌리를 읽지 못했다".to_string())?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_account_name(n) && n != CODEX_DEFAULT_POOL)
        .filter(|n| fs::symlink_metadata(root.join(n)).is_ok_and(|m| m.is_dir()))
        .collect();
    flat.sort();
    // 이미 옮긴 계정(앞 기동이 확정점 앞에서 죽음).
    let mut moved: Vec<String> = fs::read_dir(&pool_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| is_account_name(n))
                .collect()
        })
        .unwrap_or_default();
    if flat.is_empty() && moved.is_empty() {
        return Ok(MigrateOutcome::Empty);
    }
    mkdir_700(&pool_dir)?;
    // 활성 계정은 맨 끝 — 그 앞에서 죽어도 물러섬이 활성 계정을 제자리에서 찾는다.
    flat.sort_by_key(|n| Some(n) == active.as_ref());
    for name in &flat {
        let dest = pool_dir.join(name);
        if fs::symlink_metadata(&dest).is_ok() {
            return Err("옮길 계정과 같은 이름이 이미 default 풀에 있다".into());
        }
        fs::rename(root.join(name), &dest).map_err(|_| "계정 폴더를 옮기지 못했다".to_string())?;
        moved.push(name.clone());
    }
    moved.sort();
    moved.dedup();
    // 순서: 활성 계정을 맨 앞에 — 풀로 돌아도 첫 시도는 지금까지 쓰던 계정이다.
    let mut order: Vec<String> = active
        .iter()
        .filter(|a| moved.contains(a))
        .cloned()
        .collect();
    order.extend(
        moved
            .iter()
            .filter(|n| Some(*n) != active.as_ref())
            .cloned(),
    );
    let cfg = json!({
        "defaultPool": CODEX_DEFAULT_POOL,
        "order": { CODEX_DEFAULT_POOL: order },
    });
    write_atomic(pools, &cfg)?;
    Ok(MigrateOutcome::Migrated {
        accounts: order.len(),
    })
}

fn mkdir_700(p: &Path) -> Result<(), String> {
    fs::create_dir_all(p).map_err(|_| "풀 폴더를 만들지 못했다".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// 확정점 — tmp 에 쓰고 같은 디렉터리 안에서 rename.
fn write_atomic(path: &Path, v: &Value) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(v).map_err(|_| "풀 설정을 만들지 못했다".to_string())?;
    let write = || -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&body)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    };
    write().map_err(|_| {
        let _ = fs::remove_file(&tmp);
        "풀 설정을 쓰지 못했다".to_string()
    })
}

/// 옛 하네스별 계정 요청(`codexAccounts*`)이 계정 폴더를 놓는 자리 — 옮긴 뒤(풀 설정 있음)면 `<뿌리>/default`, 아니면 뿌리.
/// H11b 가 화면을 풀 단위 공통 요청으로 옮기기 전까지 옛 요청은 `default` 풀 하나를 다룬다(새 로그인도 그 풀에 든다).
pub fn legacy_store_dir(
    harness: AccountHarness,
    root: &Path,
    get: impl Fn(&str) -> Option<String>,
) -> std::path::PathBuf {
    // 커뮤니티마다 모드는 옮기기를 건너뛰므로([`migrate_legacy_layout`]) 여기서도 뿌리를 쓴다 — 같은 판정.
    if get("HARKROOM_OPERATOR_PER_COMMUNITY").as_deref() == Some("1") {
        return root.to_path_buf();
    }
    let pooled = harness.spec().legacy == LegacyLayout::FlatActive
        && pools_file_path(harness, root, get).is_ok_and(|p| fs::symlink_metadata(p).is_ok());
    if pooled {
        root.join(CODEX_DEFAULT_POOL)
    } else {
        root.to_path_buf()
    }
}
