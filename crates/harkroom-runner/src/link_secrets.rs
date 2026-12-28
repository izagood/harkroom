//! 러너 링크 비밀(`linkSecret`) 가림 재료 — 턴이 러너 장부(`<뿌리>/operator/runners-v1.json`)를 출력하면 자기 러너와 **같은
//! 기기 다른 러너**의 값이 함께 하네스 기록에 남는다. 두 길로 모은다:
//!
//! 1. **장부**: 이 오퍼레이터의 장부(+ 개명 전 `daemon/`)와, 뿌리가 `…/c/<해시>` 꼴이면 옆 커뮤니티의 장부. 러너는 뜨고 지므로
//!    턴 시작과 끝에 읽어 합친다.
//! 2. **기록 속 이름표**: 기록에 `linkSecret`·`HARKROOM_RUNNER_SECRET` 바로 뒤에 적힌 값. 턴 도중에 떴다 끝난 러너나 모르는
//!    자리의 장부는 1 로는 못 잡는다.
//!
//! 한계: 이름표 없이 값만 뽑은 출력은 턴 시작·끝 장부에 있는 값만 가린다. 값은 로그·`Debug` 에 싣지 않는다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use memchr::memmem;

use crate::secret_scrub::{needles_of, visit_chunks, visit_record_files};

/// 장부 하나의 상한 — 러너 한 줄은 수백 바이트다.
const LEDGER_MAX_BYTES: u64 = 1024 * 1024;
/// 링크 비밀의 길이 — 24바이트 base64url(오퍼레이터 `assignments.rs` 의 `new_secret`). 이름표 뒤 글자가 이 길이일 때만 값으로
/// 본다: `linkSecret: someName` 같은 코드의 이름을 기록 전체에서 지우지 않으려고.
const LINK_SECRET_CHARS: usize = 32;
/// 이름표와 값 사이의 따옴표·역슬래시(jsonl 안에서 겹겹이 이스케이프된다)·`:`·`=`·공백의 상한.
const LABEL_GAP_MAX: usize = 32;
const LABELS: [&str; 2] = ["linkSecret", crate::turn_env::RUNNER_LINK_SECRET_ENV];

/// 이 턴의 링크 비밀 — 만들 때(턴 시작) 한 번 읽어 두고, [`LinkSecrets::needles`] 가 지금 장부를 다시 읽어 합친다.
#[derive(Clone, Default)]
pub struct LinkSecrets {
    ledger_dirs: Vec<PathBuf>,
    values: BTreeSet<String>,
}

impl std::fmt::Debug for LinkSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkSecrets")
            .field("ledger_dirs", &self.ledger_dirs.len())
            .field("values", &self.values.len())
            .finish()
    }
}

impl LinkSecrets {
    /// `own` = 이 러너의 링크 비밀(모르면 빈 글자), `turn_secrets_dir` = `<커뮤니티 뿌리>/turn-secrets`(장부 자리를 여기서 짓는다).
    pub fn read(own: &str, turn_secrets_dir: Option<&Path>) -> Self {
        let ledger_dirs = turn_secrets_dir
            .and_then(Path::parent)
            .map(ledger_dirs)
            .unwrap_or_default();
        let mut values = ledger_values(&ledger_dirs);
        values.insert(own.to_string());
        Self {
            ledger_dirs,
            values,
        }
    }

    /// 만들 때 본 값 ∪ 지금 장부의 값의 바늘(긴 것부터).
    pub fn needles(&self) -> Vec<String> {
        let now = ledger_values(&self.ledger_dirs);
        needles_of(self.values.union(&now).map(String::as_bytes))
    }
}

fn ledger_dirs(root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![root.to_path_buf()];
    if let Some(all) = root
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "c"))
        && let Ok(rd) = std::fs::read_dir(all)
    {
        roots.extend(rd.flatten().map(|e| e.path()).filter(|p| p != root));
    }
    roots
        .iter()
        .flat_map(|r| [r.join("operator"), r.join("daemon")])
        .collect()
}

/// `runners-v<수>.json` — 판이 올라가도 읽는다.
fn is_ledger_name(name: &str) -> bool {
    name.strip_prefix("runners-v")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
}

fn ledger_values(dirs: &[PathBuf]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in rd.flatten() {
            if !e.file_name().to_str().is_some_and(is_ledger_name) {
                continue;
            }
            let p = e.path();
            // 못 읽어도 턴은 계속한다 — 기록 속 이름표가 한 번 더 받는다. 경로와 종류만 남긴다.
            match read_ledger(&p) {
                Ok(v) => collect(&v, &mut out),
                Err(k) => eprintln!(
                    "[mentionTurn] 러너 장부를 읽지 못했다({}) — {k:?}",
                    p.display()
                ),
            }
        }
    }
    out
}

fn read_ledger(p: &Path) -> Result<serde_json::Value, std::io::ErrorKind> {
    let m = std::fs::symlink_metadata(p).map_err(|e| e.kind())?;
    if !m.file_type().is_file() || m.len() > LEDGER_MAX_BYTES {
        return Err(std::io::ErrorKind::InvalidInput);
    }
    let text = std::fs::read(p).map_err(|e| e.kind())?;
    serde_json::from_slice(&text).map_err(|_| std::io::ErrorKind::InvalidData)
}

fn collect(v: &serde_json::Value, out: &mut BTreeSet<String>) {
    match v {
        serde_json::Value::Array(a) => a.iter().for_each(|v| collect(v, out)),
        serde_json::Value::Object(o) => {
            for (k, v) in o {
                match v.as_str() {
                    Some(s) if k == LABELS[0] => {
                        out.insert(s.to_string());
                    }
                    _ => collect(v, out),
                }
            }
        }
        _ => {}
    }
}

/// 기록 파일들에서 이름표 뒤에 적힌 값의 바늘. 파일 고르기(심링크·깊이·크기)는 가리기와 같다.
pub fn labeled_needles(paths: &[PathBuf]) -> Vec<String> {
    let mut found: BTreeSet<Vec<u8>> = BTreeSet::new();
    for p in paths {
        visit_record_files(p, &mut |f| labeled_in_file(f, &mut found));
    }
    needles_of(found.iter().map(Vec::as_slice))
}

/// 파일 하나의 [`labeled_needles`].
pub fn labeled_file_needles(p: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();
    labeled_in_file(p, &mut found);
    needles_of(found.iter().map(Vec::as_slice))
}

fn labeled_in_file(p: &Path, out: &mut BTreeSet<Vec<u8>>) {
    // 이름표 + 사이 글자 + 값 + 값이 끝났는지 볼 한 글자.
    let overlap =
        LABELS.iter().map(|l| l.len()).max().unwrap_or(0) + LABEL_GAP_MAX + LINK_SECRET_CHARS + 2;
    // 못 읽는 파일은 가리기가 실패로 센다.
    let _ = visit_chunks(p, overlap, &mut |_, data, until| {
        labeled_values(data, until, out)
    });
}

/// `until` 앞에서 시작하는 이름표만 본다(뒤는 다음 조각이 본다).
pub(crate) fn labeled_values(data: &[u8], until: usize, out: &mut BTreeSet<Vec<u8>>) {
    for label in LABELS {
        for at in memmem::find_iter(data, label).take_while(|at| *at < until) {
            let rest = &data[at + label.len()..];
            let gap = rest
                .iter()
                .take(LABEL_GAP_MAX + 1)
                .take_while(|b| {
                    matches!(b, b'"' | b'\'' | b'`' | b'\\' | b':' | b'=' | b' ' | b'\t')
                })
                .count();
            if gap == 0 || gap > LABEL_GAP_MAX {
                continue;
            }
            let rest = &rest[gap..];
            let len = rest
                .iter()
                .take(LINK_SECRET_CHARS + 1)
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
            if len == LINK_SECRET_CHARS {
                out.insert(rest[..len].to_vec());
            }
        }
    }
}

#[cfg(test)]
#[path = "link_secrets_tests.rs"]
mod tests;
