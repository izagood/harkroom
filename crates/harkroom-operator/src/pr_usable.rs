//! 머지된 PR 이 어디로 나가고 거기에 들었는지 GitHub 의 답에서 읽는다 — `pr_watch_poller` 의 `check_usable` 이 쓴다. 판정과 기록은 서버다.
//!
//! `get` 은 그 저장소 아래 GitHub API 경로 하나를 읽는다(`repos/{repo}/` 뒤). 못 읽으면 `None` 이고, 그때 답은 언제나 「모름」이다.
use crate::turn_git_pushed::is_sha;
use serde_json::Value;

pub type Get<'a> = &'a dyn Fn(String) -> Option<Value>;

/// 바뀐 파일을 읽는 쪽 수 상한(쪽마다 100개, GitHub 의 상한은 3000개). 넘으면 어디로 나가는지 모른다고 한다.
const FILE_PAGES: usize = 30;

/// 경로 `file` 이 규칙 `rule` 에 드나 — `/` 로 끝나면 그 폴더 아래, 아니면 그 파일.
fn under(file: &str, rule: &str) -> bool {
    if rule.ends_with('/') {
        file.starts_with(rule)
    } else {
        file == rule
    }
}

/// (머지 커밋, 서버로 나가나, 릴리스로 나가나). 이름을 바꾼 파일은 옛 경로도 본다. 머지되지 않았거나 파일을 다 못 읽었으면 `None`.
pub fn merged(get: Get, number: u64, paths: Option<&Value>) -> Option<(String, bool, bool)> {
    let list = |k: &str| -> Option<Vec<&str>> {
        paths?
            .get(k)?
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect()
    };
    let (server, release) = (list("server")?, list("release")?);
    let pr = get(format!("pulls/{number}"))?;
    if pr.get("merged") != Some(&Value::Bool(true)) {
        return None;
    }
    let sha = pr
        .get("merge_commit_sha")?
        .as_str()
        .filter(|s| is_sha(s))?
        .to_owned();
    let (mut s, mut r) = (false, false);
    for page in 1..=FILE_PAGES {
        let files = get(format!("pulls/{number}/files?per_page=100&page={page}"))?;
        let files = files.as_array()?;
        for f in files {
            let names = ["filename", "previous_filename"]
                .into_iter()
                .filter_map(|k| f.get(k)?.as_str());
            for n in names {
                s = s || server.iter().any(|p| under(n, p));
                r = r || release.iter().any(|p| under(n, p));
            }
        }
        if files.len() < 100 {
            return Some((sha, s, r));
        }
    }
    None
}

/// 공개된 릴리스의 태그. 초안·prerelease 이거나 태그가 주소에 넣기에 맞지 않으면 `None`.
pub fn published(release: &Value) -> Option<String> {
    let no = |k: &str| release.get(k) == Some(&Value::Bool(false));
    let tag = release.get("tag_name")?.as_str()?;
    let fits = (1..=100).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        && !tag.contains("..");
    (no("draft") && no("prerelease") && fits).then(|| tag.to_owned())
}

/// `at`(커밋이나 태그)에 커밋 `sha` 가 들어 있나.
pub fn contains(get: Get, sha: &str, at: &str) -> Option<bool> {
    let at = at.replace('+', "%2B");
    let v = get(format!("compare/{sha}...{at}?per_page=1"))?;
    match v.get("status")?.as_str()? {
        "ahead" | "identical" => Some(true),
        "behind" | "diverged" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn a_draft_is_not_a_release() {
        let r = |draft, pre, tag: &str| json!({"draft": draft, "prerelease": pre, "tag_name": tag});
        assert_eq!(published(&r(false, false, "v1.2")).as_deref(), Some("v1.2"));
        assert_eq!(published(&r(true, false, "v1.2")), None);
        assert_eq!(published(&r(false, true, "stable")), None);
        assert_eq!(published(&r(false, false, "v1/../../x")), None);
        assert_eq!(published(&r(false, false, "v1...x")), None);
        assert_eq!(published(&json!({"tag_name": "v1.2"})), None);
    }

    #[test]
    fn only_a_descendant_contains_the_merge() {
        let ask = |v: Option<Value>| contains(&move |_| v.clone(), SHA, "v1");
        for (status, want) in [
            ("ahead", Some(true)),
            ("identical", Some(true)),
            ("behind", Some(false)),
            ("diverged", Some(false)),
            ("?", None),
        ] {
            assert_eq!(ask(Some(json!({ "status": status }))), want);
        }
        assert_eq!(ask(None), None);
    }

    #[test]
    fn changed_paths_say_where_it_ships() {
        let paths = json!({"server": ["crates/server/"], "release": ["apps/", "Cargo.toml"]});
        let ask = |merged: bool, pages: Vec<Vec<&str>>| {
            let get = move |p: String| -> Option<Value> {
                if p == "pulls/7" {
                    return Some(json!({"merged": merged, "merge_commit_sha": SHA}));
                }
                let n: usize = p
                    .strip_prefix("pulls/7/files?per_page=100&page=")?
                    .parse()
                    .ok()?;
                let page = pages.get(n - 1)?;
                Some(page.iter().map(|f| json!({"filename": f})).collect())
            };
            merged_of(&get, &paths)
        };
        fn merged_of(get: Get, paths: &Value) -> Option<(String, bool, bool)> {
            merged(get, 7, Some(paths))
        }
        let sha = SHA.to_string();
        assert_eq!(
            ask(true, vec![vec!["crates/server/a.rs"]]),
            Some((sha.clone(), true, false))
        );
        assert_eq!(
            ask(true, vec![vec!["crates/server2/a.rs", "Cargo.toml"]]),
            Some((sha.clone(), false, true))
        );
        assert_eq!(
            ask(true, vec![vec!["docs/a.md"; 100], vec!["apps/x"]]),
            Some((sha, false, true))
        );
        assert_eq!(ask(true, vec![vec!["docs/a.md"; 100]]), None);
        assert_eq!(ask(false, vec![vec!["apps/x"]]), None);
    }
}
