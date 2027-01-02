//! 물음의 경로를 이 기기의 디스크에서 푼다. 물음을 만드는 쪽이 판정에 넘기기 전에 한 번 부른다.

use super::ask::{Act, Ask};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// 경로를 풀지 못했다. 이 물음은 판정하지 못한 것으로 다룬다. 경로의 글자는 싣지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotResolved;

impl Ask {
    /// 위치·작업 폴더·파일 경로의 링크를 모두 푼다. 상대 경로는 `place` 기준이다. 하나라도 풀지 못하면 물음을 만들지 않는다.
    pub fn on_disk(mut self) -> Result<Self, NotResolved> {
        self.place = real(Path::new(&self.place))?;
        self.turn_dir = real(Path::new(&self.turn_dir))?;
        let place = Path::new(&self.place);
        let fix = |path: &mut String| {
            if path.is_empty() {
                return Err(NotResolved);
            }
            *path = real(&place.join(&path))?;
            Ok(())
        };
        match &mut self.act {
            Act::Read { paths } | Act::Write { paths } => paths.iter_mut().try_for_each(fix)?,
            Act::Search { root } => [root].into_iter().try_for_each(fix)?,
            Act::Shell(_)
            | Act::Mcp { .. }
            | Act::Delegate { .. }
            | Act::Send { .. }
            | Act::Wrapper { .. }
            | Act::Unknown { .. } => {}
        }
        Ok(self)
    }
}

/// 링크를 푼 절대 경로. 아직 없는 이름은 있는 폴더까지 풀고 뒤에 붙인다.
fn real(path: &Path) -> Result<String, NotResolved> {
    if !path.is_absolute() {
        return Err(NotResolved);
    }
    // 끝의 `/` 와 `.` 를 떼어 같은 자리를 한 꼴로 본다.
    let path = &path.components().collect::<PathBuf>();
    let found = match path.canonicalize() {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // 이름은 있는데 풀리지 않으면 가리키는 곳이 없는 링크다.
            match path.symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                _ => return Err(NotResolved),
            }
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(NotResolved);
            };
            Path::new(&real(dir)?).join(name)
        }
        Err(_) => return Err(NotResolved),
    };
    found
        .into_os_string()
        .into_string()
        .map_err(|_| NotResolved)
}
