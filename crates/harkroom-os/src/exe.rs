//! 실행 파일 판정과 PATH 풀기. 유닉스는 실행 비트, Windows 는 실행 비트가 없어 보통 파일이면 후보로 본다.
//!
//! Windows 에서 무엇을 실제로 띄울지는 [`resolve_launch`] 가 정한다(W4). `PATHEXT` 는 믿지 않는다 — `.exe`·`.com` 과
//! npm 이 만든 `.cmd` shim 만 본다. `.cmd` 는 cmd.exe 로 띄우지 않고, shim 이 가리키는 대상(`node.exe <스크립트>` 또는
//! `.exe`)을 직접 띄운다(cmd.exe 가 인자를 다시 해석하는 길을 열지 않는다, W1 설계 §3.3).

use std::path::{Path, PathBuf};

/// 실행할 수 있는 보통 파일인가(심링크는 따라간다).
#[cfg(unix)]
pub fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// 실행할 수 있는 보통 파일인가(심링크는 따라간다). Windows 에는 실행 비트가 없다.
#[cfg(windows)]
pub fn is_executable_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// PATH 값을 찾을 폴더 목록으로 나눈다.
/// - 유닉스: `:` 로 나누고 빈 칸만 버린다(옛 `split(':')` 동작 그대로).
/// - Windows: [`path_dirs_win`].
pub fn path_dirs(path: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        path_dirs_win(path)
    }
    #[cfg(not(windows))]
    {
        path.split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect()
    }
}

/// [`path_dirs`] 의 Windows 규칙: `;` 로 나누고 앞뒤 공백·감싼 큰따옴표를 걷은 뒤 빈 칸과 **상대 경로**를 버린다
/// (작업 폴더를 찾지 않는다 — 러너가 하네스를 띄우는 규칙과 같다). 어느 OS 에서나 시험할 수 있게 따로 둔다.
pub fn path_dirs_win(path: &str) -> Vec<PathBuf> {
    path.split(';')
        .map(|d| d.trim().trim_matches('"').trim())
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
        .collect()
}

/// 띄울 것: `program` 을, `args` 를 앞에 붙여 띄운다(npm shim 이면 `node.exe <스크립트>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// `command` 를 띄울 자리로 푼다. Windows 는 [`resolve_launch_win`] 규칙이고, 유닉스는 이름을 그대로 둔다(execvp 가 PATH 를
/// 찾는다) — OS 를 가리지 않고 부르게 하는 겉이다.
pub fn resolve_launch(command: &str, path: Option<&str>) -> Option<Launch> {
    #[cfg(windows)]
    {
        resolve_launch_win(command, &path_dirs_win(path.unwrap_or("")))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        (!command.is_empty()).then(|| Launch {
            program: PathBuf::from(command),
            args: Vec::new(),
        })
    }
}

/// Windows 규칙으로 `command` 를 푼다(어느 OS 에서나 시험할 수 있게 OS 를 묻지 않는다).
/// - 이름에 `\`·`/` 가 있으면 **절대 경로**만 받는다.
/// - 아니면 `dirs` 를 차례로 보고, 한 폴더 안에서는 `<이름>.exe` → `<이름>.cmd`(npm shim) 순서로 본다.
/// - 확장자가 이미 붙었으면 `.exe`·`.com` 은 그 파일, `.cmd` 는 npm shim 으로만 받는다. `.bat` 등은 받지 않는다.
pub fn resolve_launch_win(command: &str, dirs: &[PathBuf]) -> Option<Launch> {
    if command.is_empty() {
        return None;
    }
    if command.contains(['\\', '/']) {
        let p = PathBuf::from(command);
        return if p.is_absolute() {
            launch_at(&p, dirs)
        } else {
            None
        };
    }
    dirs.iter().find_map(|d| launch_at(&d.join(command), dirs))
}

fn ext_is(p: &Path, want: &str) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(want))
}

fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

fn launch_at(p: &Path, dirs: &[PathBuf]) -> Option<Launch> {
    let exe = |p: PathBuf| {
        is_file(&p).then(|| Launch {
            program: p,
            args: Vec::new(),
        })
    };
    if ext_is(p, "exe") || ext_is(p, "com") {
        return exe(p.to_path_buf());
    }
    if ext_is(p, "cmd") {
        return npm_shim_launch(p, dirs);
    }
    // 확장자가 없거나 `.bat`·`claude.v2` 처럼 다른 것이면 `.exe` → `.cmd` 를 붙여 본다.
    exe(with_ext(p, "exe")).or_else(|| npm_shim_launch(&with_ext(p, "cmd"), dirs))
}

/// shim 은 몇 줄짜리다 — 큰 파일은 shim 이 아니다.
const MAX_SHIM_BYTES: u64 = 16 * 1024;

/// npm `cmd-shim` 이 가리키는 것. 상대 경로는 낱말 목록이다(`..`·빈 낱말 없음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimTarget {
    /// `node <shim 폴더>\<상대 경로>`.
    Node(Vec<String>),
    /// `<shim 폴더>\<상대 경로>`(.exe)를 바로 띄운다.
    Exe(Vec<String>),
}

/// npm `cmd-shim` 본문에서 대상을 읽는다. 모양이 정확히 맞을 때만 받는다 — 아니면 `None`(띄우지 않는다).
/// 받는 꼴(cmd-shim 이 내는 그대로):
/// - node 스크립트: 첫 줄 `@ECHO off`, `SET "_prog=node"` 가 있고, 끝 명령이 `… "%_prog%"  "%dp0%\<상대>" %*`.
/// - 실행 파일: 첫 줄 `@ECHO off`, 끝 명령이 `"%dp0%\<상대>.exe"   %*`.
///
/// 상대 경로에 `%`·`"`·`:`·`..`·빈 낱말이 있으면 받지 않는다(shim 폴더 밖·다른 드라이브를 가리킬 수 없다).
pub fn npm_shim_target(text: &str) -> Option<ShimTarget> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    if !lines.first()?.eq_ignore_ascii_case("@ECHO off") {
        return None;
    }
    let quoted_rel_then_args = |s: &str| -> Option<Vec<String>> {
        let rest = s.strip_prefix("\"%dp0%\\")?;
        let (rel, tail) = rest.split_once('"')?;
        if tail.trim() != "%*" {
            return None;
        }
        rel_segments(rel)
    };
    let node_prog = lines
        .iter()
        .any(|l| l.eq_ignore_ascii_case("SET \"_prog=node\""));
    for l in lines.iter().rev() {
        if let Some(i) = l.find("\"%_prog%\"") {
            if !node_prog {
                return None;
            }
            let after = l[i + "\"%_prog%\"".len()..].trim_start();
            return quoted_rel_then_args(after).map(ShimTarget::Node);
        }
        if l.starts_with("\"%dp0%\\") {
            let segs = quoted_rel_then_args(l)?;
            let is_exe = segs.last().is_some_and(|s| ext_is(Path::new(s), "exe"));
            return is_exe.then_some(ShimTarget::Exe(segs));
        }
    }
    None
}

fn rel_segments(rel: &str) -> Option<Vec<String>> {
    if rel.is_empty() || rel.contains(['%', '"', ':']) {
        return None;
    }
    let segs: Vec<String> = rel.split(['\\', '/']).map(str::to_string).collect();
    if segs.iter().any(|s| s.is_empty() || s == "." || s == "..") {
        return None;
    }
    Some(segs)
}

fn npm_shim_launch(cmd: &Path, dirs: &[PathBuf]) -> Option<Launch> {
    let meta = std::fs::metadata(cmd).ok()?;
    if !meta.is_file() || meta.len() > MAX_SHIM_BYTES {
        return None;
    }
    // metadata 뒤에 파일이 커질 수 있다 — 읽기에도 상한을 건다.
    let mut text = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(std::fs::File::open(cmd).ok()?, MAX_SHIM_BYTES + 1),
        &mut text,
    )
    .ok()?;
    if text.len() as u64 > MAX_SHIM_BYTES {
        return None;
    }
    let base = cmd.parent()?;
    let join = |segs: &[String]| {
        let mut p = base.to_path_buf();
        p.extend(segs);
        p
    };
    match npm_shim_target(&text)? {
        ShimTarget::Exe(segs) => {
            let p = join(&segs);
            is_file(&p).then_some(Launch {
                program: p,
                args: Vec::new(),
            })
        }
        ShimTarget::Node(segs) => {
            let script = join(&segs);
            if !is_file(&script) {
                return None;
            }
            // shim 과 같은 폴더의 node.exe 가 먼저다(cmd-shim 과 같은 순서). 없으면 PATH 의 node.exe.
            let node = std::iter::once(base)
                .chain(dirs.iter().map(PathBuf::as_path))
                .map(|d| d.join("node.exe"))
                .find(|p| is_file(p))?;
            Some(Launch {
                program: node,
                args: vec![script.to_string_lossy().into_owned()],
            })
        }
    }
}

/// 셸 명령 글(hook 명령·허용 규칙·지시문)에 넣을 실행 파일 경로. Windows 의 드라이브 경로(`C:\…`)는 `/` 로 바꾼다 —
/// Claude Code 는 Windows 에서 hook·Bash 도구를 Git Bash 로 돌리고, bash 는 `\` 를 풀어 버린다. Win32 는 `C:/…` 를 같은
/// 경로로 받는다. `\\?\`·UNC 처럼 드라이브 경로가 아니면 그대로 둔다(부르는 쪽 검사가 `\` 를 거절한다). 유닉스는 그대로다.
pub fn shell_path(p: &str) -> String {
    #[cfg(windows)]
    {
        shell_path_win(p)
    }
    #[cfg(not(windows))]
    {
        p.to_string()
    }
}

/// [`shell_path`] 의 Windows 규칙(어느 OS 에서나 시험할 수 있게 따로 둔다).
pub fn shell_path_win(p: &str) -> String {
    let b = p.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if drive {
        p.replace('\\', "/")
    } else {
        p.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";

    const EXE_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\x\\bin\\tool.exe\"   %*\r\n";

    fn segs(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn shim_node_target() {
        assert_eq!(
            npm_shim_target(NODE_SHIM),
            Some(ShimTarget::Node(segs(&[
                "node_modules",
                "@openai",
                "codex",
                "bin",
                "codex.js"
            ])))
        );
    }

    #[test]
    fn shim_exe_target() {
        assert_eq!(
            npm_shim_target(EXE_SHIM),
            Some(ShimTarget::Exe(segs(&[
                "node_modules",
                "x",
                "bin",
                "tool.exe"
            ])))
        );
    }

    #[test]
    fn shim_rejects_other_shapes() {
        let none = |s: String| assert_eq!(npm_shim_target(&s), None, "{s}");
        // 첫 줄이 다르다
        none(NODE_SHIM.replacen("@ECHO off", "@echo on", 1));
        // 상위 폴더로 나간다 · 다른 드라이브 · 변수
        none(NODE_SHIM.replace("node_modules\\@openai", "..\\..\\evil"));
        none(NODE_SHIM.replace("node_modules\\@openai", "C:\\x"));
        none(NODE_SHIM.replace("node_modules\\@openai", "%TEMP%"));
        // 뒤에 다른 명령이 붙는다
        none(NODE_SHIM.replace("codex.js\" %*", "codex.js\" %* & calc"));
        // node 가 아닌 해석기(sh 등)
        none(NODE_SHIM.replace("SET \"_prog=node\"", "SET \"_prog=sh\""));
        // 실행 파일 shim 인데 .exe 가 아니다
        none(EXE_SHIM.replace("tool.exe", "tool.bat"));
        none(String::new());
    }

    #[test]
    fn path_dirs_win_rules() {
        let abs = if cfg!(windows) { r"C:\bin" } else { "/bin" };
        let got = path_dirs_win(&format!(" ;.;relative; \"{abs}\" ;;"));
        assert_eq!(got, vec![PathBuf::from(abs)]);
    }

    #[cfg(not(windows))]
    #[test]
    fn path_dirs_unix_keeps_old_split() {
        assert_eq!(
            path_dirs("/a::rel:/b"),
            vec![
                PathBuf::from("/a"),
                PathBuf::from("rel"),
                PathBuf::from("/b")
            ]
        );
    }

    #[test]
    fn shell_path_win_rules() {
        assert_eq!(
            shell_path_win(r"C:\Users\a b\AppData\Local\Harkroom\harkroom-operator.exe"),
            "C:/Users/a b/AppData/Local/Harkroom/harkroom-operator.exe"
        );
        assert_eq!(shell_path_win(r"\\?\C:\x.exe"), r"\\?\C:\x.exe");
        assert_eq!(shell_path_win(r"\\srv\share\x.exe"), r"\\srv\share\x.exe");
        assert_eq!(shell_path_win("/usr/local/bin/op"), "/usr/local/bin/op");
    }

    /// 실제 파일로 Windows 규칙 풀기 — 폴더 순서·.exe 먼저·shim 대상·node 찾기.
    #[test]
    fn resolve_launch_win_on_disk() {
        let root = std::env::temp_dir().join(format!(
            "harkroom-os-exe-{}-{}",
            std::process::id(),
            crate::rand::hex(8).unwrap()
        ));
        let a = root.join("a");
        let npm = root.join("npm");
        let nodedir = root.join("node");
        let script_dir = npm
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("bin");
        for d in [&a, &script_dir, &nodedir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(npm.join("codex.cmd"), NODE_SHIM).unwrap();
        std::fs::write(script_dir.join("codex.js"), "").unwrap();
        std::fs::write(nodedir.join("node.exe"), "").unwrap();
        std::fs::write(a.join("claude.exe"), "").unwrap();
        std::fs::write(a.join("evil.bat"), "").unwrap();
        let dirs = vec![a.clone(), npm.clone(), nodedir.clone()];

        let claude = resolve_launch_win("claude", &dirs).unwrap();
        assert_eq!(claude.program, a.join("claude.exe"));
        assert!(claude.args.is_empty());

        let codex = resolve_launch_win("codex", &dirs).unwrap();
        assert_eq!(codex.program, nodedir.join("node.exe"));
        assert_eq!(
            codex.args,
            vec![script_dir.join("codex.js").to_string_lossy().into_owned()]
        );

        // shim 옆 node.exe 가 PATH 의 것보다 먼저다.
        std::fs::write(npm.join("node.exe"), "").unwrap();
        assert_eq!(
            resolve_launch_win("codex", &dirs).unwrap().program,
            npm.join("node.exe")
        );
        // 같은 폴더에 .exe 가 있으면 shim 보다 먼저다.
        std::fs::write(npm.join("codex.exe"), "").unwrap();
        assert_eq!(
            resolve_launch_win("codex", &dirs).unwrap().program,
            npm.join("codex.exe")
        );

        assert_eq!(resolve_launch_win("evil", &dirs), None);
        assert_eq!(resolve_launch_win("evil.bat", &dirs), None);
        assert_eq!(resolve_launch_win("missing", &dirs), None);
        assert_eq!(resolve_launch_win("rel/claude.exe", &dirs), None);
        assert_eq!(
            resolve_launch_win(&a.join("claude").to_string_lossy(), &[])
                .unwrap()
                .program,
            a.join("claude.exe")
        );

        // node 를 어디에서도 못 찾으면 shim 을 띄우지 않는다.
        std::fs::remove_file(npm.join("codex.exe")).unwrap();
        std::fs::remove_file(npm.join("node.exe")).unwrap();
        assert_eq!(
            resolve_launch_win("codex", std::slice::from_ref(&npm)),
            None
        );

        std::fs::remove_dir_all(&root).unwrap();
    }
}
