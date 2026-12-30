//! claude 의 설정 JSON(`.claude.json`·`settings.json`)을 다른 쓰기와 부딪히지 않게 고친다. 러너와 오퍼레이터가 같이 쓴다.
//! `.claude.json` 을 고칠 때는 부르는 쪽이 [`crate::claude_config_lock`] 을 쥔다.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// [`edit_person_json`] 의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonEdit {
    Written,
    /// 이미 그 값이라 쓰지 않았다.
    Unchanged,
    /// 링크·일반 파일 아님·못 읽음·깨짐·객체 아님, 또는 두 번 읽는 동안 하네스가 계속 고쳤다 — 쓰지 않았다.
    Skipped(&'static str),
}

/// 파일이 지금 어떤 모습인가 — 읽은 뒤 rename 직전까지 하네스가 고쳤는지 본다. 없으면 `None`.
fn stamp(path: &Path) -> io::Result<Option<(u64, Option<std::time::SystemTime>)>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some((m.len(), m.modified().ok()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn temp_beside(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.hk-{}-{nanos}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// **사람의 실제 설정 파일**(기본 로그인 `<home>/.claude.json`·`<home>/.claude/settings.json`)을 고친다. 하네스가 쉬지 않고
/// 고치는 파일이고 MCP 설정·계정 상태가 같이 산다(security T2 ①~④):
/// - 링크·일반 파일이 아니면 쓰지 않는다(rename 이 링크를 일반 파일로 바꾼다). 없으면 빈 문서로 새로 만든다.
/// - 못 읽거나 깨졌거나 객체가 아니면 **쓰지 않는다** — 빈 문서 위에 쓰면 사람 설정 전체가 덮인다.
/// - `edit` 가 `false` 면(이미 그 값) 쓰지 않는다. 다른 키·키 순서는 그대로다(`preserve_order`).
/// - 같은 폴더 임시 파일(0600, 새로 만듦) → rename. rename 직전에 크기·mtime 이 읽을 때와 다르면 한 번 다시 읽고 고친다.
///   두 번째도 다르면 쓰지 않는다.
pub fn edit_person_json(
    path: &Path,
    mut edit: impl FnMut(&mut Map<String, Value>) -> bool,
) -> io::Result<PersonEdit> {
    for _ in 0..2 {
        let before = stamp(path)?;
        let mut doc = match before {
            None => Map::new(),
            Some(_) => {
                let m = fs::symlink_metadata(path)?;
                if !m.file_type().is_file() {
                    return Ok(PersonEdit::Skipped("일반 파일이 아니다(링크 등)"));
                }
                let Ok(text) = fs::read_to_string(path) else {
                    return Ok(PersonEdit::Skipped("읽지 못했다"));
                };
                match serde_json::from_str::<Value>(&text) {
                    Ok(Value::Object(m)) => m,
                    _ => return Ok(PersonEdit::Skipped("JSON 객체가 아니다(깨졌거나 쓰는 중)")),
                }
            }
        };
        if !edit(&mut doc) {
            return Ok(PersonEdit::Unchanged);
        }
        let text = serde_json::to_string_pretty(&Value::Object(doc)).map_err(io::Error::other)?;
        if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(p)?;
        }
        let tmp = temp_beside(path);
        let wrote = (|| {
            let mut f = harkroom_os::privfs::create_new_private(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = wrote {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if stamp(path)? != before {
            let _ = fs::remove_file(&tmp);
            continue;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(PersonEdit::Written);
    }
    Ok(PersonEdit::Skipped("읽는 동안 하네스가 계속 고쳤다"))
}
