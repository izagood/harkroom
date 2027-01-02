//! 오퍼레이터가 받아 둔 저장소([`crate::turn_repo_fetch`])를 상자에 읽기로 연다. 명령마다 적어 준 것만 연다.

use std::path::Path;

use super::git::open_dir;
use super::guard::Pin;
use super::plan::{PlanError, REPOS};
use crate::turn_repo_fetch::{PER_TURN, is_store_name, store_in};

/// `dir` 은 이 에이전트의 저장소들이 있는 폴더다. 적힌 것을 하나라도 열 수 없으면 오류다.
pub(super) fn pins(dir: Option<&Path>, repos: &[String]) -> Result<Vec<Pin>, PlanError> {
    if repos.is_empty() {
        return Ok(Vec::new());
    }
    let dir = dir.ok_or(PlanError::Repo)?;
    if repos.len() > PER_TURN {
        return Err(PlanError::Repo);
    }
    repos
        .iter()
        .map(|r| {
            if !is_store_name(r) {
                return Err(PlanError::Repo);
            }
            Ok(Pin {
                source: open_dir(&store_in(dir, r)).map_err(|_| PlanError::Repo)?,
                dest: store_in(Path::new(REPOS), r),
                read_only: true,
            })
        })
        .collect()
}
