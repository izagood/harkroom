//! F1e-1 위임이 건드릴 경로 — `agent.call` 의 `paths` 인자를 정규화해 위임 행(`team_delegation.paths`, 마이그레이션 212)에 적는다.
//!
//! - **정본은 위임 행이다.** 작업 행(`work.paths`)은 커밋 뒤 따로 적히는 사본이라([`super::work_shadow`]) 늦거나 빠질 수 있다 —
//!   경로가 겹치는 일의 순서를 볼 곳은 위임 행이다.
//! - **이 모듈은 적기만 한다.** 경로로 무엇을 막거나 미루는 판정은 여기 없다. 경로를 안 적은 위임은 지금과 한 줄도 다르지 않다.
//! - **정규화는 쓸 때 한 번**([`normalize`]): 앞의 `./`·`/` 와 끝의 `/` 를 떼고, 마디가 비었거나 `.`·`..` 이면 거절한다. 글자는
//!   영숫자와 `._-/@+` 만(별표·공백·역슬래시 없음). 겹치는 것은 하나로 접는다. 저장소가 여럿이면 `저장소/경로` 로 적는 약속이다.
//! - **겹침**([`overlaps`]): 마디 단위 앞머리 겹침 — 같거나 한쪽이 다른 쪽의 윗 폴더다. `src/a` 와 `src/ab` 는 겹치지 않는다.
//! - 칸이 아직 없는 DB(마이그레이션 전)에서는 [`write_ready`] 가 거짓이고 `paths` 를 준 부름은 거절된다 — 경로 없이 조용히 세우지 않는다.
use std::sync::atomic::{AtomicBool, Ordering};

/// 한 위임에 적는 경로 수 상한.
pub const MAX_PATHS: usize = 16;
/// 경로 하나의 글자 수 상한(정규화 앞).
pub const MAX_PATH_CHARS: usize = 200;

/// 위임 행에 경로를 적는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const PATHS_WRITE_PRIVILEGES: &[(&str, &str)] = &[("team_delegation.paths", "INSERT")];
/// 작업 행으로 옮겨 적을 때 읽는 권한(그림자 풀).
pub const PATHS_READ_PRIVILEGES: &[(&str, &str)] = &[("team_delegation.paths", "SELECT")];

static WRITE_READY: AtomicBool = AtomicBool::new(false);
static READ_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PATHS_WRITE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_write() {
    WRITE_READY.store(true, Ordering::Relaxed);
}

/// `agent.call` 이 `paths` 를 받아 적을 수 있나.
pub fn write_ready() -> bool {
    WRITE_READY.load(Ordering::Relaxed)
}

/// 기동 때 [`PATHS_READ_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_read() {
    READ_READY.store(true, Ordering::Relaxed);
}

/// 위임 행의 경로를 읽어 작업 행으로 옮길 수 있나.
pub fn read_ready() -> bool {
    READ_READY.load(Ordering::Relaxed)
}

/// 경로를 적은 위임 행을 만드는 문장 — [`super::delegate_write::insert_row`] 가 경로가 있을 때만 쓴다(없으면 옛 문장 그대로).
/// `$1`~`$8` 은 옛 문장과 같고 `$9` 닫는 조건, `$10` 경로.
pub const INSERT_WITH_PATHS_SQL: &str = "insert into team_delegation \
       (message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, plan_step_id, close_on, paths) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::timestamptz, $7, $8, $9, $10::text[]) \
     returning id::text";

/// 위임 행의 경로 읽기 — `$1` 위임 id.
pub const READ_SQL: &str = "select paths from team_delegation where id = $1::uuid";

/// 정규화가 거절한 까닭. [`PathError::message`] 가 응답에 실을 글이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    /// [`MAX_PATHS`] 를 넘는다.
    TooMany,
    /// 비었거나 [`MAX_PATH_CHARS`] 를 넘는다.
    Length,
    /// 허용하지 않는 글자(별표·공백·역슬래시 등).
    Charset,
    /// 빈 마디·`.`·`..` 마디.
    Segment,
}

impl PathError {
    pub fn message(self) -> &'static str {
        match self {
            PathError::TooMany => "paths 는 16개까지다",
            PathError::Length => "paths 의 경로는 1~200자다",
            PathError::Charset => {
                "paths 의 경로에는 영숫자와 . _ - / @ + 만 쓴다(별표·공백 없음) — 폴더를 적으면 그 아래 전부다"
            }
            PathError::Segment => "paths 의 경로에 빈 마디나 . · .. 마디를 쓸 수 없다",
        }
    }
}

fn char_ok(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '@' | '+')
}

/// 경로 하나를 정규화한다 — 앞의 `./`·`/` 와 끝의 `/` 를 뗀 뒤 마디를 본다.
pub fn normalize_one(raw: &str) -> Result<String, PathError> {
    let n = raw.chars().count();
    if n == 0 || n > MAX_PATH_CHARS {
        return Err(PathError::Length);
    }
    if !raw.chars().all(char_ok) {
        return Err(PathError::Charset);
    }
    let mut s = raw;
    loop {
        if let Some(rest) = s.strip_prefix("./") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix('/') {
            s = rest;
        } else {
            break;
        }
    }
    let s = s.trim_end_matches('/');
    if s.is_empty() {
        return Err(PathError::Segment);
    }
    if s.split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(PathError::Segment);
    }
    Ok(s.to_owned())
}

/// 인자 목록을 정규화한다 — 순서를 지키고 같은 경로는 하나로 접는다.
pub fn normalize<S: AsRef<str>>(raw: &[S]) -> Result<Vec<String>, PathError> {
    if raw.len() > MAX_PATHS {
        return Err(PathError::TooMany);
    }
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for r in raw {
        let p = normalize_one(r.as_ref())?;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    Ok(out)
}

/// 정규화된 두 경로가 겹치나 — 같거나 한쪽이 다른 쪽의 윗 폴더다(마디 단위).
pub fn overlaps(a: &str, b: &str) -> bool {
    let under = |child: &str, parent: &str| {
        child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    a == b || under(a, b) || under(b, a)
}

/// 두 목록에 겹치는 경로 쌍이 하나라도 있나. 한쪽이 비면 겹치지 않는다.
pub fn any_overlap<A: AsRef<str>, B: AsRef<str>>(a: &[A], b: &[B]) -> bool {
    a.iter()
        .any(|x| b.iter().any(|y| overlaps(x.as_ref(), y.as_ref())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_edges_and_folds_duplicates() {
        assert_eq!(normalize_one("./src/a.rs").unwrap(), "src/a.rs");
        assert_eq!(normalize_one("/src/core/").unwrap(), "src/core");
        assert_eq!(normalize_one(".//./x").unwrap(), "x");
        assert_eq!(
            normalize_one("repo/@scope/pkg+x").unwrap(),
            "repo/@scope/pkg+x"
        );
        assert_eq!(
            normalize(&["src/a", "./src/a/", "docs"]).unwrap(),
            vec!["src/a".to_owned(), "docs".to_owned()]
        );
        assert_eq!(normalize::<&str>(&[]).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn normalize_refuses_bad_shapes() {
        assert_eq!(normalize_one(""), Err(PathError::Length));
        assert_eq!(normalize_one(&"a".repeat(201)), Err(PathError::Length));
        assert!(normalize_one(&"a".repeat(200)).is_ok());
        for bad in [
            "src/*",
            "a b",
            "a\\b",
            "src/한글",
            "a?b",
            "a%b",
            "a'b",
            "a_%",
        ] {
            assert_eq!(normalize_one(bad), Err(PathError::Charset), "{bad}");
        }
        for bad in ["/", "./", "..", "a/../b", "a//b", "a/./b", "../x", "."] {
            assert_eq!(normalize_one(bad), Err(PathError::Segment), "{bad}");
        }
        let many: Vec<String> = (0..17).map(|i| format!("p{i}")).collect();
        assert_eq!(normalize(&many), Err(PathError::TooMany));
        assert_eq!(normalize(&many[..16]).unwrap().len(), 16);
        // 하나라도 틀리면 전부 거절이다.
        assert_eq!(normalize(&["ok", "no*"]), Err(PathError::Charset));
    }

    #[test]
    fn overlap_is_by_segment_prefix() {
        assert!(overlaps("src", "src"));
        assert!(overlaps("src", "src/a.rs"));
        assert!(overlaps("src/a/b", "src/a"));
        assert!(!overlaps("src/a", "src/ab"));
        assert!(!overlaps("src/a", "src/b"));
        assert!(!overlaps("a_b", "a/b"));
        assert!(any_overlap(&["docs", "src/a"], &["src"]));
        assert!(!any_overlap(&["docs"], &["src"]));
        assert!(!any_overlap::<&str, &str>(&[], &["src"]));
        assert!(!any_overlap::<&str, &str>(&["src"], &[]));
    }

    #[test]
    fn sql_names_the_column_once() {
        assert!(INSERT_WITH_PATHS_SQL.contains("close_on, paths)"));
        assert!(INSERT_WITH_PATHS_SQL.contains("$10::text[]"));
        assert!(READ_SQL.contains("paths from team_delegation"));
    }
}
