//! 하네스 능력 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/harnesses.ts` 이식(s21a-2).
//!
//! hello 의 `capabilities.harnesses` 로 "이 머신에 어떤 하네스가 있고 로그인돼 있나"를 올린다.
//! 판정 재료는 파일 존재 둘뿐이다: 실행 파일이 로그인 셸 PATH(또는 설치 관례 자리)에 있나(installed),
//! 자격증명 파일이 있나(loggedIn). 로그인이 **유효**한지는 모른다 — 없는 것을 있다고 하지 않는 쪽으로만 잰다.
//! 예외 하나: pi 는 로그인 전에도 `auth.json` 을 `{}` 로 만들어 두므로 그 파일만은 내용(키가 하나 이상인 객체)까지 본다
//! — 계정 등록부의 `JsonObjectNonEmpty` 흔적과 같은 판정이다.
//! 표(실행 파일·PATH 밖 자리·자격증명 자리)는 TS 와 같아야 한다 — 시험이 칸마다 대조한다.
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// 러너가 실제로 부르는 실행 파일 이름(TS `HARNESS_BINARIES`). 순서도 TS 객체 순서와 같다.
pub const HARNESS_BINARIES: [(&str, &str); 7] = [
    ("claude-code", "claude"),
    ("codex", "codex"),
    ("opencode", "opencode"),
    ("kilo", "kilo"),
    ("pi", "pi"),
    ("omp", "omp"),
    ("grok", "grok"),
];

/// TS shared `harnessFallbackBinDirs` — PATH 밖에 설치되는 자리(홈 기준).
pub fn fallback_bin_dir(harness: &str) -> Option<&'static str> {
    match harness {
        "opencode" => Some(".opencode/bin"),
        "kilo" => Some(".kilo/bin"),
        "pi" => Some(".pi/agent/bin"),
        "omp" => Some(".local/bin"),
        "grok" => Some(".grok/bin"),
        _ => None,
    }
}

/// 빈 값은 없는 것으로 친다(TS `env.X || 기본`).
fn env_or(env: &dyn Fn(&str) -> Option<String>, key: &str, default: PathBuf) -> PathBuf {
    match env(key) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => default,
    }
}

/// TS `credentialFile`.
fn credential_file(harness: &str, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> PathBuf {
    let xdg = || env_or(env, "XDG_DATA_HOME", home.join(".local").join("share"));
    match harness {
        "claude-code" => {
            env_or(env, "CLAUDE_CONFIG_DIR", home.join(".claude")).join(".credentials.json")
        }
        "codex" => env_or(env, "CODEX_HOME", home.join(".codex")).join("auth.json"),
        "opencode" => xdg().join("opencode").join("auth.json"),
        "kilo" => xdg().join("kilo").join("auth.json"),
        "pi" => {
            env_or(env, "PI_CODING_AGENT_DIR", home.join(".pi").join("agent")).join("auth.json")
        }
        "grok" => env_or(env, "GROK_HOME", home.join(".grok")).join("auth.json"),
        // TS 와 같이 omp 도 PI_CODING_AGENT_DIR 를 본다(기본 `~/.omp/agent`).
        _ => env_or(env, "PI_CODING_AGENT_DIR", home.join(".omp").join("agent")).join("models.yml"),
    }
}

/// `dirs` 중 하나에 `bin` 이 있는가. 유닉스는 그 이름의 파일(`exists`), Windows 는 러너가 실제로 띄울 수 있는 것만 친다 —
/// `<bin>.exe` 또는 npm `<bin>.cmd` shim(`harkroom_os::exe::resolve_launch_win`, 띄우는 규칙과 같음). `.bat`·모양이 다른
/// `.cmd` 는 installed 가 아니다(있다고 올렸다가 턴에서 「못 찾음」이 나는 것보다 없다고 하는 쪽).
fn bin_in(dirs: &[PathBuf], bin: &str, exists: &dyn Fn(&Path) -> bool) -> bool {
    if cfg!(windows) {
        harkroom_os::exe::resolve_launch_win(bin, dirs).is_some()
    } else {
        dirs.iter().any(|d| exists(&d.join(bin)))
    }
}

/// TS `detectHarnesses` — `{ "<harness>": { installed, loggedIn } }`.
/// `path` 는 로그인 셸 PATH — `None` 이면 PATH 로는 아무것도 installed 가 아니다.
/// `read` 는 pi `auth.json` 내용을 볼 때만 쓴다(없거나 못 읽으면 `None`).
pub fn detect_harnesses(
    path: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
    home: &Path,
    exists: &dyn Fn(&Path) -> bool,
    read: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Map<String, Value> {
    let dirs: Vec<PathBuf> = path.map(harkroom_os::exe::path_dirs).unwrap_or_default();
    let mut out = Map::new();
    for (harness, bin) in HARNESS_BINARIES {
        let mut installed = bin_in(&dirs, bin, exists);
        if !installed && let Some(rel) = fallback_bin_dir(harness) {
            installed = bin_in(&[home.join(rel)], bin, exists);
        }
        if !installed && harness == "grok" {
            installed = bin_in(&[home.join(harkroom_accounts::GROK_BIN_DIR)], bin, exists);
        }
        let cred = credential_file(harness, env, home);
        let logged_in = if harness == "pi" {
            // `{}` 만 있는 auth.json 은 로그인 전이다. models.json(API 키 설정)은 있음만 본다.
            read(&cred).is_some_and(|b| harkroom_accounts::json_object_nonempty(&b))
                || exists(
                    &env_or(env, "PI_CODING_AGENT_DIR", home.join(".pi").join("agent"))
                        .join("models.json"),
                )
        } else {
            exists(&cred)
        };
        out.insert(
            harness.to_string(),
            json!({ "installed": installed, "loggedIn": logged_in }),
        );
    }
    out
}

/// 플래그가 꺼져 있으면 지금 안 쓰는 하네스를 잰 목록에서 뺀다 — 서버에 올리는 능력·모델 목록·`doctor` 가 같이 쓴다.
pub fn only_open(mut found: Map<String, Value>, extra_on: bool) -> Map<String, Value> {
    found.retain(|h, _| harkroom_accounts::harness_open(h, extra_on));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn closed_harnesses_leave_the_list_and_come_back_with_the_flag() {
        let all = detect_harnesses(None, &|_| None, Path::new("/none"), &|_| false, &|_| None);
        assert_eq!(all.len(), HARNESS_BINARIES.len());
        let off: Vec<String> = only_open(all.clone(), false)
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        assert_eq!(off, ["claude-code", "codex"]);
        assert_eq!(only_open(all.clone(), true), all);
    }

    /// 파일 내용은 시험 편의상 `{"k":1}` 로 본다 — 내용을 따로 줄 때는 [`run_with`].
    fn run(path: Option<&str>, env: &[(&str, &str)], files: &[&str]) -> Value {
        let files: Vec<(&str, &str)> = files.iter().map(|f| (*f, r#"{"k":1}"#)).collect();
        run_with(path, env, &files)
    }

    fn run_with(path: Option<&str>, env: &[(&str, &str)], files: &[(&str, &str)]) -> Value {
        let env: Vec<(String, String)> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let files: HashMap<PathBuf, String> = files
            .iter()
            .map(|(p, c)| (PathBuf::from(p), c.to_string()))
            .collect();
        let get = move |k: &str| env.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        Value::Object(detect_harnesses(
            path,
            &get,
            Path::new("/h"),
            &|p| files.contains_key(p),
            &|p| files.get(p).map(|c| c.clone().into_bytes()),
        ))
    }

    #[test]
    fn nothing_without_path_or_files() {
        let v = run(None, &[], &[]);
        assert_eq!(v.as_object().unwrap().len(), HARNESS_BINARIES.len());
        for (h, _) in HARNESS_BINARIES {
            assert_eq!(v[h], json!({"installed": false, "loggedIn": false}), "{h}");
        }
    }

    /// 유닉스 경로 꼴의 가짜 파일 표 — Windows 는 실제 파일로 재는 `windows_bin_rules` 가 맡는다.
    #[cfg(not(windows))]
    #[test]
    fn path_fallback_and_credentials_match_ts_table() {
        let v = run(
            Some("/usr/bin::/opt/bin"),
            &[("CODEX_HOME", "/c"), ("XDG_DATA_HOME", "")],
            &[
                "/opt/bin/claude",
                "/h/.claude/.credentials.json",
                "/c/auth.json",
                "/h/.opencode/bin/opencode",
                "/h/.local/share/opencode/auth.json",
                "/h/.kilo/bin/kilo",
                "/h/.pi/agent/models.json",
                "/h/.local/bin/omp",
                "/h/.omp/agent/models.yml",
            ],
        );
        assert_eq!(
            v["claude-code"],
            json!({"installed": true, "loggedIn": true})
        );
        assert_eq!(v["codex"], json!({"installed": false, "loggedIn": true}));
        assert_eq!(v["opencode"], json!({"installed": true, "loggedIn": true}));
        assert_eq!(v["kilo"], json!({"installed": true, "loggedIn": false}));
        assert_eq!(v["pi"], json!({"installed": false, "loggedIn": true}));
        assert_eq!(v["omp"], json!({"installed": true, "loggedIn": true}));
        // 하크룸이 전용 폴더에 받은 grok 도 설치된 것이다.
        let v = run(None, &[], &["/h/.harkroom-agent/tools/grok/bin/grok"]);
        assert_eq!(v["grok"]["installed"], json!(true));
    }

    #[test]
    fn env_overrides_credential_dirs() {
        let v = run(
            None,
            &[("CLAUDE_CONFIG_DIR", "/cc"), ("PI_CODING_AGENT_DIR", "/p")],
            &["/cc/.credentials.json", "/p/auth.json", "/p/models.yml"],
        );
        assert_eq!(v["claude-code"]["loggedIn"], json!(true));
        assert_eq!(v["pi"]["loggedIn"], json!(true));
        assert_eq!(v["omp"]["loggedIn"], json!(true));
    }

    #[test]
    fn pi_empty_auth_json_is_not_logged_in() {
        // pi 는 로그인 전에도 auth.json 을 `{}` 로 만든다 — 그것만으로는 로그인이 아니다.
        for body in ["{}", "", "[]", "not json", " { } "] {
            let v = run_with(None, &[], &[("/h/.pi/agent/auth.json", body)]);
            assert_eq!(v["pi"]["loggedIn"], json!(false), "{body:?}");
        }
        let v = run_with(
            None,
            &[],
            &[(
                "/h/.pi/agent/auth.json",
                r#"{"anthropic":{"type":"oauth"}}"#,
            )],
        );
        assert_eq!(v["pi"]["loggedIn"], json!(true));
        // models.json(API 키 설정)은 auth.json 이 `{}` 여도 그대로 로그인으로 본다.
        let v = run_with(
            None,
            &[],
            &[
                ("/h/.pi/agent/auth.json", "{}"),
                ("/h/.pi/agent/models.json", "{}"),
            ],
        );
        assert_eq!(v["pi"]["loggedIn"], json!(true));
        // 다른 하네스는 여전히 있음만 본다(codex auth.json 이 `{}` 여도 참 — 지금 동작 그대로).
        let v = run_with(None, &[], &[("/h/.codex/auth.json", "{}")]);
        assert_eq!(v["codex"]["loggedIn"], json!(true));
    }

    /// Windows 규칙: `.exe`·npm shim 은 installed, `.bat`·확장자 없는 파일은 아니다. 자격증명 판정은 OS 와 같다.
    #[cfg(windows)]
    #[test]
    fn windows_bin_rules() {
        let root = std::env::temp_dir().join(format!(
            "harkroom-harness-{}-{}",
            std::process::id(),
            harkroom_os::rand::hex(8).unwrap()
        ));
        let bin = root.join("bin");
        std::fs::create_dir_all(bin.join("node_modules").join("c")).unwrap();
        std::fs::write(bin.join("claude.exe"), "").unwrap();
        std::fs::write(bin.join("node.exe"), "").unwrap();
        std::fs::write(bin.join("node_modules").join("c").join("x.js"), "").unwrap();
        std::fs::write(
            bin.join("codex.cmd"),
            "@ECHO off\r\nSET \"_prog=node\"\r\n\"%_prog%\"  \"%dp0%\\node_modules\\c\\x.js\" %*\r\n",
        )
        .unwrap();
        std::fs::write(bin.join("opencode.bat"), "").unwrap();
        std::fs::write(bin.join("kilo"), "").unwrap();
        let path = format!("relative;{}", bin.display());
        let v = Value::Object(detect_harnesses(
            Some(&path),
            &|_| None,
            &root,
            &|p| p.exists(),
            &|p| std::fs::read(p).ok(),
        ));
        assert_eq!(v["claude-code"]["installed"], json!(true));
        assert_eq!(v["codex"]["installed"], json!(true));
        assert_eq!(v["opencode"]["installed"], json!(false));
        assert_eq!(v["kilo"]["installed"], json!(false));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
