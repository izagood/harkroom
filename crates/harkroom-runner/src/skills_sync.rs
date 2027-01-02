//! 턴 직전 작업 폴더 손질 — 정본 `packages/agent/src/mentionTurn.ts` 의 `scrubWorkspaceSettings`·`laneSafeSkill`·
//! `withLaneSkillHeader`·`syncSkills`(+`removeStaleLinks`·`linkSkill`)와 `stateDir.ts::runnerSkillsDir` 의 이식(s8 B4-2e-3).
//!
//! 내장 스킬 목록(`@harkroom/shared/builtinSkills` 의 `BUILTIN_SKILLS`)은 Rust 에 두 벌로 적지 않는다. TS 시험
//! (`packages/shared/test/builtinSkillsGolden.test.ts`)이 정본을 `crates/harkroom-runner/golden/builtin_skills.json` 과 비교하고
//! (다르면 빨강), 이 모듈은 그 파일을 `include_str!` 로 싣는다 — 정본을 고치면 골든을 다시 써야 TS 시험이 지난다.
//!
//! 모든 실패는 **턴을 막지 않는다**(정본과 같이 stderr 한 줄). 아직 턴 흐름에 붙지 않았다 — 오퍼레이터는 계속 node 러너를 띄운다.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

/// 스킬 하나 — 슬러그와 frontmatter 를 포함한 SKILL.md 전문.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Skill {
    pub slug: String,
    pub body: String,
}

/// 정본 `BUILTIN_SKILL_PREFIX`.
pub const BUILTIN_SKILL_PREFIX: &str = "harkroom-";

#[derive(Deserialize)]
struct BuiltinGolden {
    prefix: String,
    skills: Vec<Skill>,
}

static BUILTIN_GOLDEN: &str = include_str!("../golden/builtin_skills.json");

fn builtin_golden() -> &'static BuiltinGolden {
    static CELL: OnceLock<BuiltinGolden> = OnceLock::new();
    CELL.get_or_init(|| {
        // 골든은 TS 시험이 쓰는 파일이다 — 깨졌으면 빌드한 판 자체가 잘못된 것이라 바로 멈춘다.
        let g: BuiltinGolden = serde_json::from_str(BUILTIN_GOLDEN)
            .expect("golden/builtin_skills.json 을 읽지 못했다");
        assert_eq!(
            g.prefix, BUILTIN_SKILL_PREFIX,
            "내장 스킬 접두가 정본과 다르다"
        );
        g
    })
}

/// 정본 `BUILTIN_SKILLS` — 러너가 코드와 같은 판으로 늘 다 까는 앱 기본 스킬.
pub fn builtin_skills() -> &'static [Skill] {
    &builtin_golden().skills
}

/// 정본 `isBuiltinSkillSlug`.
/// 러너가 깔 스킬 slug 모양 — 서버 `SKILL_SLUG_REGEX`(`^[a-z0-9-]{2,40}$`)와 같다.
pub fn is_runner_skill_slug(slug: &str) -> bool {
    (2..=40).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn is_builtin_skill_slug(slug: &str) -> bool {
    slug.starts_with(BUILTIN_SKILL_PREFIX)
}

/// 정본 `runnerSkillsDir` — 러너가 승인된 스킬을 까는 자리. 하네스의 스킬 폴더는 이 아래를 가리키는 링크다.
pub fn runner_skills_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("skills")
}

/// JS 정규식 `\s`·`String.prototype.trim` 이 공백으로 보는 글자(ECMAScript WhiteSpace + LineTerminator).
/// Rust `char::is_whitespace` 와는 U+0085(JS 는 공백 아님)·U+FEFF(JS 는 공백)가 다르다.
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JS `s.replace(/^\s*\n/, '')` — 앞머리 공백 덩어리 안의 **마지막** 줄바꿈까지 걷는다(욕심 많은 `\s*` 가 되짚는다).
fn strip_leading_blank_lines(s: &str) -> &str {
    let run = s.len() - s.trim_start_matches(is_js_space).len();
    match s[..run].rfind('\n') {
        Some(i) => &s[i + 1..],
        None => s,
    }
}

/// JS `s.split(/\r?\n/)`.
fn split_lines(s: &str) -> Vec<&str> {
    s.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

/// 정본 `LANE_SKILL_KEYS` — lane 에 깔아도 되는 frontmatter 키(허용 목록).
const LANE_SKILL_KEYS: &[&str] = &["name", "description"];

/// 정본 `laneSafeSkill` — API 키 연결 턴에 깔아도 되는 스킬인가(security F1, 허용 목록, fail-closed).
///
/// frontmatter 가 없으면 받는다. 있으면 닫는 `---` 까지의 줄이 전부 빈 줄이거나 들여쓰기 없는 `name: …`·`description: …`
/// 이어야 받는다. 모르는 키·따옴표 키·이어지는 줄·주석·닫히지 않은 블록은 모두 뺀다.
pub fn lane_safe_skill(body: &str) -> bool {
    let text = body.strip_prefix('\u{feff}').unwrap_or(body);
    // `\r\n?` → `\n`
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = strip_leading_blank_lines(&text).split('\n').collect();
    if lines.first().map(|l| js_trim(l)) != Some("---") {
        return true;
    }
    let Some(end) = lines
        .iter()
        .skip(1)
        .position(|l| *l == "---")
        .map(|i| i + 1)
    else {
        return false;
    };
    lines[1..end].iter().all(|line| {
        if js_trim(line).is_empty() {
            return true;
        }
        lane_key(line).is_some_and(|k| LANE_SKILL_KEYS.contains(&k))
    })
}

/// `/^([a-z]+):(?:[ \t]|$)/` 의 첫 묶음.
fn lane_key(line: &str) -> Option<&str> {
    let n = line.bytes().take_while(u8::is_ascii_lowercase).count();
    if n == 0 {
        return None;
    }
    let rest = line[n..].strip_prefix(':')?;
    match rest.as_bytes().first() {
        None | Some(b' ') | Some(b'\t') => Some(&line[..n]),
        _ => None,
    }
}

/// 정본 `withLaneSkillHeader` — frontmatter 가 없는 스킬에 `name`(slug)·`description`(본문 첫 줄, 200자)을 붙인다
/// (security L2 n1). 정본은 API 키 연결 턴에만 붙였지만 여기서는 모든 턴에 붙인다 — codex 는 머리말이 없는 스킬을
/// 목록에서 뺀다(codex-cli 0.154.0 실측). 이미 frontmatter 가 있으면 본문 그대로 돌려준다.
pub fn with_skill_header(slug: &str, body: &str) -> String {
    let text = body.strip_prefix('\u{feff}').unwrap_or(body);
    if split_lines(strip_leading_blank_lines(text))
        .first()
        .map(|l| js_trim(l))
        == Some("---")
    {
        return body.to_string();
    }
    let first = split_lines(text)
        .into_iter()
        .map(|l| js_trim(strip_heading(l)))
        .find(|l| !l.is_empty())
        .unwrap_or(slug);
    let first: String = first.chars().take(200).collect();
    // 큰따옴표 문자열(JSON 꼴은 YAML 로도 읽힌다)로 써서 `:`·`#` 이 섞여도 값 하나로 읽힌다.
    let desc = serde_json::to_string(&first).unwrap_or_else(|_| "\"\"".into());
    format!("---\nname: {slug}\ndescription: {desc}\n---\n{text}")
}

/// `l.replace(/^#+\s*/, '')`.
fn strip_heading(l: &str) -> &str {
    let rest = l.trim_start_matches('#');
    if rest.len() == l.len() {
        return l;
    }
    rest.trim_start_matches(is_js_space)
}

/// 경로가 있으면(링크 포함) 지운다 — `rm(path, { force: true, recursive: true })`. 링크는 링크만 지운다.
fn rm_rf(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_dir() => fs::remove_dir_all(path),
        Ok(_) => remove_link_or_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 파일·링크를 지운다(링크 너머는 건드리지 않는다). Windows 의 폴더 링크(`symlink_dir`)는 `remove_file` 이
/// 「Access is denied」로 거절하므로 `remove_dir` 로 링크만 지운다.
fn remove_link_or_file(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if let Ok(m) = fs::symlink_metadata(path) {
            if m.file_type().is_symlink_dir() {
                return fs::remove_dir(path);
            }
        }
    }
    fs::remove_file(path)
}

/// 정본 `scrubWorkspaceSettings` — 턴(멘션·터미널)을 띄우기 전에 작업 폴더의 Claude Code 설정 파일을 지운다(security R2).
///
/// 권한은 서버 grant → argv 로만 들어와야 한다. 에이전트가 지난 턴에 셸로 `.claude/settings*.json` 을 써 두면 그 allow 가
/// 다음 턴부터 산다. `.claude` 자체가 링크면 그 너머 사람의 설정을 지우지 않도록 **링크만** 지운다(security n1).
/// 설정 자리가 폴더면 지우지 않고 같은 `.claude` 안의 다른 이름으로 옮긴다 — 안에 든 것은 사본을 남기지 않은 사람의 파일일 수 있다.
/// 지우거나 옮기지 못하면, 또는 있는지 살피지 못하면 `Err` — 턴을 띄우지 않는다. 링크는 링크만 지운다.
/// 지우거나 옮긴 원래 경로들을 돌려준다.
pub fn scrub_workspace_settings(workspace_dir: &Path) -> Result<Vec<PathBuf>, SettingsInTheWay> {
    let mut removed = Vec::new();
    let dir = workspace_dir.join(".claude");
    match fs::symlink_metadata(&dir) {
        Ok(m) if m.file_type().is_symlink() => {
            gone(remove_link_or_file(&dir)).map_err(|why| SettingsInTheWay::file(&dir, why))?;
            eprintln!(
                "[workspace] 작업 폴더의 .claude 가 링크였다 — 링크만 지웠다: {}",
                dir.display()
            );
            return Ok(vec![dir]);
        }
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Ok(removed),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(removed),
        Err(why) => return Err(SettingsInTheWay::file(&dir, why)),
    }
    for name in ["settings.json", "settings.local.json"] {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => {
                move_folder_aside(&path)?;
                removed.push(path);
                continue;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(why) => return Err(SettingsInTheWay::file(&path, why)),
        }
        match gone(remove_link_or_file(&path)) {
            Ok(()) => {
                eprintln!(
                    "[workspace] 작업 폴더의 {name} 을 지웠다 — 권한은 서버 승인으로만 들어온다: {}",
                    path.display()
                );
                removed.push(path);
            }
            // 살핀 뒤 폴더로 바뀌었다.
            Err(_) if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) => {
                move_folder_aside(&path)?;
                removed.push(path);
            }
            Err(why) => return Err(SettingsInTheWay::file(&path, why)),
        }
    }
    Ok(removed)
}

/// 지우는 사이 이미 사라졌으면 지운 것과 같다.
fn gone(r: io::Result<()>) -> io::Result<()> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// 작업 폴더의 설정 자리를 비우지 못했다 — 턴을 띄우지 않는다.
#[derive(Debug)]
pub struct SettingsInTheWay {
    at: PathBuf,
    /// 그 자리에 폴더가 있었다(아니면 파일·링크).
    folder: bool,
    why: io::Error,
}

impl std::fmt::Display for SettingsInTheWay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if self.folder {
            "이 폴더인데 다른 이름으로 옮기지 못했다"
        } else {
            "을 지우지 못했다"
        };
        write!(f, "{} {what}: {}", self.at.display(), self.why)
    }
}

impl SettingsInTheWay {
    fn file(at: &Path, why: io::Error) -> Self {
        Self {
            at: at.to_path_buf(),
            folder: false,
            why,
        }
    }

    /// 스레드와 터미널에 보일 문장. 경로와 오류 원문은 싣지 않는다.
    pub fn notice(&self) -> &'static str {
        if self.folder {
            "작업 폴더의 .claude 안 설정 파일 자리에 폴더가 있는데 다른 이름으로 옮기지 못해 띄우지 않았다. 이 기기에서 settings.json 과 settings.local.json 이 폴더인지, .claude 폴더에 쓸 수 있는지 확인한 뒤 다시 시도해 주세요"
        } else {
            "작업 폴더의 .claude 안 설정 파일을 지우지 못해 띄우지 않았다. 이 기기에서 작업 폴더와 .claude 폴더에 쓸 수 있는지 확인한 뒤 다시 시도해 주세요"
        }
    }

    pub fn storage_full(&self) -> bool {
        crate::disk_full::is_storage_full(&self.why)
    }
}

/// 같은 폴더 안에서 `<이름>.folder` 로, 그 이름이 있으면 `<이름>.folder-<새 id>` 로 옮긴다.
fn move_folder_aside(path: &Path) -> Result<(), SettingsInTheWay> {
    let fail = |why| SettingsInTheWay {
        at: path.to_path_buf(),
        folder: true,
        why,
    };
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".folder");
    // 빈 폴더 위로의 rename 은 그것을 덮으므로, 없는 것이 분명한 이름으로만 옮긴다.
    let first = fs::symlink_metadata(path.with_file_name(&name));
    if !first.is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        name.push(format!("-{}", crate::link::random_uuid()));
    }
    let to = path.with_file_name(&name);
    fs::rename(path, &to).map_err(fail)?;
    eprintln!(
        "[workspace] 작업 폴더의 설정 자리에 폴더가 있어 이름을 바꿨다: {} → {}",
        path.display(),
        to.display()
    );
    Ok(())
}

/// [`sync_skills`] 의 고름.
#[derive(Debug, Default, Clone, Copy)]
pub struct SyncSkillsOpts<'a> {
    /// API 키 연결 턴(security, 2026-10-23): [`lane_safe_skill`] 을 지나는 스킬만 깐다.
    pub drop_tool_grants: bool,
    /// 내장 스킬. `None` 이면 [`builtin_skills`]. 시험이 바꿔 끼운다.
    pub builtins: Option<&'a [Skill]>,
}

/// 정본 `syncSkills` — 승인된 워크스페이스 스킬과 내장 스킬을 러너 상태 디렉터리에 쓰고, 하네스 스킬 폴더
/// (`.claude/skills`·`.agents/skills`)에 링크를 건다. 사라진 스킬은 파일과 링크를 **함께** 걷는다.
///
/// `list_skills` 가 실패하거나 파일 일이 실패해도 턴은 계속한다(stderr 한 줄).
pub fn sync_skills<F>(
    state_dir: &Path,
    workspace_dir: &Path,
    list_skills: F,
    opts: SyncSkillsOpts<'_>,
) where
    F: FnOnce() -> Result<Vec<Skill>, String>,
{
    if let Err(e) = sync_skills_inner(state_dir, workspace_dir, list_skills, opts) {
        eprintln!("[mentionTurn] 스킬 동기화 실패(턴은 계속한다): {e}");
    }
}

fn sync_skills_inner<F>(
    state_dir: &Path,
    workspace_dir: &Path,
    list_skills: F,
    opts: SyncSkillsOpts<'_>,
) -> Result<(), String>
where
    F: FnOnce() -> Result<Vec<Skill>, String>,
{
    let skills_dir = runner_skills_dir(state_dir);
    let harness_dirs = [
        workspace_dir.join(".claude").join("skills"),
        // Codex 공식 repo-scope 경로. `.codex/skills` 는 스캔 대상이 아니다.
        workspace_dir.join(".agents").join("skills"),
    ];
    let legacy_codex_dir = workspace_dir.join(".codex").join("skills");

    // slug 는 경로 조각이 된다. 서버(`SKILL_SLUG_REGEX`)가 이미 거르지만 러너도 한 겹 더 거른다(security #1981 낮음 1).
    let listed_approved = list_skills()?;
    let malformed = listed_approved
        .iter()
        .filter(|s| !is_runner_skill_slug(&s.slug))
        .count();
    if malformed > 0 {
        eprintln!("[mentionTurn] slug 모양이 맞지 않는 스킬 {malformed}개를 깔지 않았다");
    }
    let approved: Vec<Skill> = listed_approved
        .into_iter()
        .filter(|s| is_runner_skill_slug(&s.slug))
        .collect();
    let builtins: &[Skill] = match opts.builtins {
        Some(b) => b,
        None => builtin_skills(),
    };
    let shadowing: Vec<&str> = approved
        .iter()
        .filter(|s| is_builtin_skill_slug(&s.slug))
        .map(|s| s.slug.as_str())
        .collect();
    if !shadowing.is_empty() {
        eprintln!(
            "[mentionTurn] 내장 스킬 이름(harkroom-*)을 쓴 워크스페이스 스킬 {}개를 깔지 않았다: {}",
            shadowing.len(),
            shadowing.join(", ")
        );
    }
    let listed: Vec<&Skill> = builtins
        .iter()
        .chain(approved.iter().filter(|s| !is_builtin_skill_slug(&s.slug)))
        .collect();
    let skills: Vec<&Skill> = if opts.drop_tool_grants {
        listed
            .iter()
            .copied()
            .filter(|s| lane_safe_skill(&s.body))
            .collect()
    } else {
        listed.clone()
    };
    if skills.len() < listed.len() {
        eprintln!(
            "[mentionTurn] API 키 연결 턴 — 허용 목록 밖 frontmatter 를 가진 스킬 {}개를 깔지 않았다",
            listed.len() - skills.len()
        );
    }
    let wanted: HashSet<&str> = skills.iter().map(|s| s.slug.as_str()).collect();

    // 사라진 스킬(비활성·삭제): 상태 디렉터리의 파일과 하네스의 링크를 함께 지운다.
    if let Ok(entries) = fs::read_dir(&skills_dir) {
        for e in entries {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name();
            if wanted.contains(name.to_string_lossy().as_ref()) {
                continue;
            }
            rm_rf(&skills_dir.join(&name)).map_err(|e| e.to_string())?;
        }
    }
    for dir in &harness_dirs {
        remove_stale_links(dir, &skills_dir, &wanted).map_err(|e| e.to_string())?;
    }
    // 예전 구현이 만든 잘못된 경로의 **우리 링크만** 걷는다.
    remove_stale_links(&legacy_codex_dir, &skills_dir, &HashSet::new())
        .map_err(|e| e.to_string())?;

    for skill in skills {
        let skill_path = skills_dir.join(&skill.slug);
        fs::create_dir_all(&skill_path).map_err(|e| e.to_string())?;
        let body = with_skill_header(&skill.slug, &skill.body);
        fs::write(skill_path.join("SKILL.md"), body).map_err(|e| e.to_string())?;
        for dir in &harness_dirs {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            link_skill(&skill_path, &dir.join(&skill.slug)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// 정본 `removeStaleLinks` — 하네스 디렉터리에서 **우리가 만든** 링크(대상이 `skills_dir` 로 시작) 중 `wanted` 에 없는 것만 지운다.
/// 사람이 직접 넣은 스킬 디렉터리와 다른 도구의 링크는 건드리지 않는다. 앞머리 비교는 정본과 같은 글자 비교다.
fn remove_stale_links(
    harness_dir: &Path,
    skills_dir: &Path,
    wanted: &HashSet<&str>,
) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(harness_dir) else {
        return Ok(());
    };
    let prefix = without_verbatim(skills_dir);
    for e in entries.flatten() {
        let name = e.file_name();
        if wanted.contains(name.to_string_lossy().as_ref()) {
            continue;
        }
        let link_path = harness_dir.join(&name);
        let Ok(m) = fs::symlink_metadata(&link_path) else {
            continue;
        };
        if !m.file_type().is_symlink() {
            continue;
        }
        let Ok(target) = fs::read_link(&link_path) else {
            continue;
        };
        if without_verbatim(&target).starts_with(prefix.as_str()) {
            rm_rf(&link_path)?;
        }
    }
    Ok(())
}

/// 앞머리 비교용 글자 — Windows 는 같은 자리를 `\\?\C:\…`(verbatim)와 `C:\…` 두 꼴로 돌려줄 수 있어(canonicalize·
/// read_link) 그 접두를 떼고 견준다. 유닉스는 그대로다.
fn without_verbatim(p: &Path) -> String {
    let s = p.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_owned();
        }
    }
    s.into_owned()
}

/// 정본 `linkSkill` — 링크가 이미 올바르면 그대로 두고, 아니면(없거나·파일이거나·다른 곳을 가리키면) 다시 건다.
fn link_skill(target: &Path, link_path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(link_path).ok();
    if let Some(m) = &meta {
        if m.file_type().is_symlink() && fs::read_link(link_path).ok().as_deref() == Some(target) {
            return Ok(());
        }
        rm_rf(link_path)?;
    }
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link_path);
    // Windows 폴더 링크는 개발자 모드·관리자 권한이 없으면 실패한다 — 그때는 오류로 닫힌다(W4 실측에서 본다).
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link_path);
}

#[cfg(test)]
#[path = "skills_sync_tests.rs"]
mod tests;
