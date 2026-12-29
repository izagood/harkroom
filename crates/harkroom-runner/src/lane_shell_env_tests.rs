use super::*;

fn lane(extra: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::from([
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            "https://gw.example.com".to_owned(),
        ),
        (MODEL_TOKEN_ENV.to_owned(), "model-key-value".to_owned()),
    ]);
    m.extend(
        extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    m
}

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("hk lane'shell-env-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn model_auth_names_and_values_holding_the_model_key_stay_hidden() {
    assert_eq!(shell_env_script(&lane(&[])), None);
    let s = shell_env_script(&lane(&[
        ("FOO_API_KEY", "v"),
        ("ANTHROPIC_API_KEY", "own-1"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "own-2"),
        ("AWS_BEARER_TOKEN_BEDROCK", "own-3"),
        ("COPY_TOKEN", "Bearer model-key-value"),
        ("npm_config_//r.example.com/:_authToken", "own-4"),
        ("1X", "own-5"),
        ("한글", "own-6"),
    ]))
    .unwrap();
    assert_eq!(s, "[ -n \"${FOO_API_KEY+x}\" ] || export FOO_API_KEY='v'\n");
}

/// hook 명령을 실제 셸로 돌리고, 그 결과를 셸 명령 앞에 붙여 읽는다 — 어떤 값도 풀리지 않고 그대로 온다.
#[cfg(unix)]
#[test]
fn hook_and_file_give_the_exact_values_to_a_shell() {
    let d = Dir::new("sh");
    let tricky = "a'b \"c\" $HOME `id` \\n\nline2;#";
    let env = lane(&[("MY_TOKEN", tricky), ("DB_PASSWORD", "p"), ("KEPT", "new")]);
    let file = write_shell_env(&d.0, "t-1", &env).unwrap().unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let hook = session_start_hook(file.to_str().unwrap());
    let command = hook[0]["hooks"][0]["command"].as_str().unwrap();
    assert!(!command.contains("line2"), "명령에는 경로만 간다");
    let env_file = d.0.join("claude-env.sh");
    let sh = |script: &str| {
        let o = std::process::Command::new("sh")
            .args(["-c", script])
            .env_clear()
            .env("CLAUDE_ENV_FILE", &env_file)
            .env("KEPT", "old")
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8(o.stdout).unwrap()
    };
    sh(command);
    let prefix = std::fs::read_to_string(&env_file).unwrap();
    assert_eq!(
        sh(&format!(
            "{prefix}printf '%s|%s|%s' \"$MY_TOKEN\" \"$DB_PASSWORD\" \"$KEPT\""
        )),
        format!("{tricky}|p|old")
    );
    // 턴이 끝나 파일이 없어져도 셸 명령은 그대로 돈다.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        sh(&format!(
            "set -e\n{prefix}printf '%s' \"${{MY_TOKEN-none}}\""
        )),
        "none"
    );
}

#[test]
fn sweep_keeps_files_of_a_living_runner_only() {
    let d = Dir::new("sweep");
    let mine = write_shell_env(&d.0, "t-1", &lane(&[("A_KEY", "v")]))
        .unwrap()
        .unwrap();
    let dir = d.0.join(LANE_SHELL_ENV_DIR);
    let dead = dir.join(format!("t-2.{}.sh", i32::MAX));
    let odd = dir.join("no-owner.sh");
    std::fs::write(&dead, "x").unwrap();
    std::fs::write(&odd, "x").unwrap();
    sweep(&d.0);
    assert!(mine.exists() && !dead.exists() && !odd.exists());
}

#[test]
fn file_label_is_carried_only_when_there_is_a_file() {
    assert!(!with_file(lane(&[]), None).contains_key(LANE_SHELL_ENV_FILE));
    let m = with_file(lane(&[]), Some(Path::new("/s/f.sh")));
    assert_eq!(m[LANE_SHELL_ENV_FILE], "/s/f.sh");
}
