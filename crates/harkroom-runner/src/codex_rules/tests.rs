//! 정본 `packages/agent/test/codexRules.test.ts` 와 shared `providerLane.test.ts` 의 `codexRulesFile` 경우를 옮긴 것.
//! 턴 argv(`buildTurnCommand` codex 갈래)는 B3d 몫이다.
use super::*;
use std::cell::RefCell;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};

const RULE: &str = "Bash(gh pr list -R cli/cli --limit 3)";
const OTHER: &str = "Bash(kubectl get pods)";
const BIN: &str = "/opt/harkroom/harkroom-operator";

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tmpdir() -> Tmp {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "hk-codex-rules-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Tmp(fs::canonicalize(&d).unwrap())
}

struct Fx {
    _t: Tmp,
    root: PathBuf,
    home: PathBuf,
    work: PathBuf,
}
fn fx() -> Fx {
    let t = tmpdir();
    let root = t.0.clone();
    let home = root.join("codex-home");
    let work = root.join("work");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();
    Fx {
        _t: t,
        root,
        home,
        work,
    }
}

/// codex `hooks/list` 흉내 — config 에 적힌 hash 가 지금 hash 와 같으면 trusted.
struct Fake {
    hash: &'static str,
    version: Option<&'static str>,
    roots: Option<Vec<PathBuf>>,
    calls: RefCell<u32>,
    broken: bool,
    status: Option<&'static str>,
    /// 승인 요청 hook 줄을 `hooks/list` 에 싣는가(옛 판·신뢰 실패 흉내는 거짓).
    perm: bool,
}
fn fake() -> Fake {
    Fake {
        hash: "sha256:abc",
        version: Some("codex-cli 0.154.0"),
        roots: None,
        calls: RefCell::new(0),
        broken: false,
        status: None,
        perm: true,
    }
}
impl CodexRulesDeps for Fake {
    fn version(&self) -> Option<String> {
        self.version.map(str::to_string)
    }
    fn list_hooks(&self, h: &Path, _cwd: &Path) -> Result<Vec<CodexHookListEntry>, ListHooksError> {
        *self.calls.borrow_mut() += 1;
        if self.broken {
            return Ok(vec![]);
        }
        if fs::read_to_string(codex_hooks_path(h)).is_err() {
            return Ok(vec![]);
        }
        let config = fs::read_to_string(h.join("config.toml")).unwrap_or_default();
        let src = codex_hooks_path(h).to_string_lossy().into_owned();
        let entry = |slot: &str, event: &str| {
            let key = format!("{src}:{slot}:0:0");
            let trusted = config.contains(&format!("[hooks.state.{}]", json_str(&key)))
                && config.contains(&format!("trusted_hash = {}", json_str(self.hash)));
            let status = self
                .status
                .unwrap_or(if trusted { "trusted" } else { "untrusted" });
            CodexHookListEntry {
                key,
                source_path: src.clone(),
                event_name: event.into(),
                command: None,
                current_hash: self.hash.into(),
                trust_status: status.into(),
            }
        };
        let mut out = vec![entry("pre_tool_use", "preToolUse")];
        if self.perm {
            out.push(entry("permission_request", "permissionRequest"));
        }
        Ok(out)
    }
    fn writable_roots(&self, ws: &Path) -> Vec<PathBuf> {
        self.roots.clone().unwrap_or_else(|| vec![ws.to_path_buf()])
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn prepare(
    f: &Fx,
    deps: &Fake,
    reach: Option<&[String]>,
    rules: &[String],
) -> Result<BTreeMap<String, String>, CodexRulesError> {
    prepare_full(f, deps, reach, rules).map(|r| r.env)
}

fn prepare_full(
    f: &Fx,
    deps: &Fake,
    reach: Option<&[String]>,
    rules: &[String],
) -> Result<CodexRulesReady, CodexRulesError> {
    prepare_codex_rules(
        &PrepareCodexRules {
            codex_home: &f.home,
            workspace_dir: &f.work,
            operator_bin: BIN,
            rules,
            reach,
        },
        deps,
    )
}

fn decode(v: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(v).unwrap()).unwrap()
}

fn prefix_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| l.starts_with("prefix_rule"))
        .collect()
}

#[cfg(unix)]
#[test]
fn prepare_writes_hook_trust_then_rules_and_env() {
    let f = fx();
    let d = fake();
    let reach = s(&[RULE, OTHER]);
    let env = prepare(&f, &d, Some(&reach), &s(&[RULE])).unwrap();
    assert_eq!(*d.calls.borrow(), 2);
    let rules = fs::read_to_string(codex_rules_path(&f.home)).unwrap();
    assert_eq!(
        prefix_lines(&rules),
        vec![
            r#"prefix_rule(pattern = ["gh", "pr", "list", "-R", "cli/cli", "--limit", "3"], decision = "allow")"#,
            r#"prefix_rule(pattern = ["kubectl", "get", "pods"], decision = "allow")"#,
        ]
    );
    assert!(
        fs::read_to_string(f.home.join("config.toml"))
            .unwrap()
            .contains(r#"trusted_hash = "sha256:abc""#)
    );
    assert_eq!(
        decode(&env[CODEX_HOOK_SPEC_ENV]),
        json!({ "rules": [RULE], "reach": [RULE, OTHER], "codexHome": f.home.to_string_lossy() })
    );
    for p in [codex_rules_path(&f.home), codex_hooks_path(&f.home)] {
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        fs::metadata(f.home.join("rules"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    // 두 번째 턴은 이미 trusted — 한 번만 묻고 config 를 다시 쓰지 않는다.
    let before = fs::metadata(f.home.join("config.toml"))
        .unwrap()
        .modified()
        .unwrap();
    *d.calls.borrow_mut() = 0;
    prepare(&f, &d, Some(&reach), &s(&[RULE])).unwrap();
    assert_eq!(*d.calls.borrow(), 1);
    assert_eq!(
        fs::metadata(f.home.join("config.toml"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
}

#[test]
fn untrusted_hook_fails_closed_and_removes_rules() {
    let f = fx();
    let reach = s(&[RULE, OTHER]);
    prepare(&f, &fake(), Some(&reach), &s(&[RULE])).unwrap();
    let broken = Fake {
        broken: true,
        ..fake()
    };
    let e = prepare(&f, &broken, Some(&reach), &s(&[RULE])).unwrap_err();
    assert!(matches!(e, CodexRulesError::HookUntrusted));
    assert_eq!(e.code(), "codex_hook_untrusted");
    assert!(!codex_rules_path(&f.home).exists());
    let modified = Fake {
        status: Some("modified"),
        ..fake()
    };
    assert!(matches!(
        prepare(&f, &modified, Some(&reach), &s(&[RULE])),
        Err(CodexRulesError::HookUntrusted)
    ));
    assert!(!codex_rules_path(&f.home).exists());
}

#[test]
fn unmeasured_version_writes_nothing_and_removes_leftover() {
    let f = fx();
    let reach = s(&[RULE, OTHER]);
    prepare(&f, &fake(), Some(&reach), &s(&[RULE])).unwrap();
    for v in [Some("codex-cli 0.155.0"), None, Some("codex 0.154.0")] {
        fs::write(
            codex_rules_path(&f.home),
            "prefix_rule(pattern = [\"ls\"], decision = \"allow\")\n",
        )
        .unwrap();
        let d = Fake {
            version: v,
            ..fake()
        };
        assert!(
            prepare(&f, &d, Some(&reach), &s(&[RULE]))
                .unwrap()
                .is_empty()
        );
        assert!(!codex_rules_path(&f.home).exists(), "{v:?}");
    }
}

#[test]
fn old_server_or_home_inside_writable_writes_nothing() {
    let f = fx();
    assert!(prepare(&f, &fake(), None, &s(&[RULE])).unwrap().is_empty());
    assert!(!codex_rules_path(&f.home).exists());
    let inside = Fake {
        roots: Some(vec![f.root.clone()]),
        ..fake()
    };
    let reach = s(&[RULE]);
    assert!(
        prepare(&f, &inside, Some(&reach), &s(&[RULE]))
            .unwrap()
            .is_empty()
    );
    assert!(!codex_rules_path(&f.home).exists());
    assert!(!codex_hooks_path(&f.home).exists());
}

#[test]
fn sweep_always_removes_and_fails_when_it_cannot() {
    let f = fx();
    fs::create_dir_all(f.home.join("rules")).unwrap();
    fs::write(
        codex_rules_path(&f.home),
        "prefix_rule(pattern = [\"ls\"], decision = \"allow\")\n",
    )
    .unwrap();
    sweep_codex_rules(&f.home).unwrap();
    assert!(!codex_rules_path(&f.home).exists(), "판과 상관없이 지운다");
    // 지울 것이 없어도 오류가 아니다.
    sweep_codex_rules(&f.home).unwrap();
    // 지우지 못하면 오류 — 부르는 쪽은 띄우지 않는다.
    fs::create_dir_all(codex_rules_path(&f.home).join("x")).unwrap();
    assert!(sweep_codex_rules(&f.home).is_err());
}

#[cfg(unix)]
#[test]
fn home_outside_writable_checks_above_below_same() {
    let f = fx();
    assert!(codex_home_outside_writable(
        &f.home,
        std::slice::from_ref(&f.work)
    ));
    assert!(!codex_home_outside_writable(
        &f.home,
        std::slice::from_ref(&f.root)
    ));
    assert!(!codex_home_outside_writable(
        &f.home,
        std::slice::from_ref(&f.home)
    ));
    let sub = f.home.join("sub");
    assert!(codex_home_outside_writable(
        &f.home,
        std::slice::from_ref(&sub)
    ));
    fs::create_dir(&sub).unwrap();
    assert!(!codex_home_outside_writable(
        &f.home,
        std::slice::from_ref(&sub)
    ));
    assert!(!codex_home_outside_writable(
        &f.root.join("missing"),
        std::slice::from_ref(&f.work)
    ));
    // 마디 단위: `/x/codex-home2` 는 `/x/codex-home` 안이 아니다.
    let sib = f.root.join("codex-home2");
    fs::create_dir(&sib).unwrap();
    assert!(codex_home_outside_writable(&f.home, &[sib]));
    // 링크로 들어온 쓰기 자리도 실제 경로로 잡는다.
    let link = f.work.join("to-home");
    std::os::unix::fs::symlink(&f.home, &link).unwrap();
    assert!(!codex_home_outside_writable(&f.home, &[link]));
}

#[test]
fn hook_command_clears_env_and_reloads_only_spec_values() {
    let cmd = codex_hook_command(BIN);
    assert!(cmd.starts_with("/usr/bin/env -i "));
    assert!(cmd.contains(&format!("{CODEX_HOOK_SPEC_ENV}=\"${CODEX_HOOK_SPEC_ENV}\"")));
    for bad in ["BRIDGE", "LANE_API_KEY", "TURN_GRANT", "RUNNER"] {
        assert!(!cmd.contains(bad), "{bad}");
    }
    assert!(cmd.ends_with(r#"' sh "/opt/harkroom/harkroom-operator" || exit 2"#));
    // 정본 JSON.stringify(…, null, 2) 와 같은 꼴.
    let j = codex_hooks_json(BIN);
    assert!(j.ends_with("}\n"));
    let v: Value = serde_json::from_str(&j).unwrap();
    assert_eq!(v["hooks"]["PreToolUse"][0]["matcher"], ".*");
    assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][0]["command"], cmd);
    assert!(j.starts_with("{\n  \"hooks\": {\n"));
    let p = &v["hooks"]["PermissionRequest"][0];
    assert_eq!(p["matcher"], ".*");
    assert_eq!(p["hooks"][0]["timeout"], CODEX_PERMISSION_HOOK_TIMEOUT_SEC);
    assert_eq!(p["hooks"][0]["command"], codex_permission_hook_command(BIN));
}

/// `op` 을 오퍼레이터로 두고 hook 명령을 그 셸로 돌린다 — (종료 코드, stdout, stderr).
#[cfg(unix)]
fn run_hook_command(shell: &str, op: &str) -> (Option<i32>, String, String) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let dir = tmpdir();
    let bin = dir.0.join("op $x's");
    fs::write(&bin, format!("#!/bin/sh\n{op}\n")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    // 경로의 `$` 는 바깥 셸이 푼다 — 여기서는 같은 글자로 풀리게 둔다.
    let mut child = Command::new(shell)
        .args(["-c", &codex_hook_command(&bin.to_string_lossy())])
        .env("x", "$x")
        .env(CODEX_HOOK_SPEC_ENV, "spec")
        .env("LANE_SECRET", "no")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 입력을 읽지 않고 끝나는 경우도 있다.
    let _ = child.stdin.take().unwrap().write_all(b"ask");
    let out = child.wait_with_output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (out.status.code(), text(out.stdout), text(out.stderr))
}

#[cfg(unix)]
#[test]
fn hook_command_passes_answers_through() {
    for shell in ["/bin/sh", "/bin/bash"] {
        let run = |op| run_hook_command(shell, op);
        // 허락은 아무 말 없이 0 이다. 입력과 판정 값은 그대로 가고 나머지 env 는 가지 않는다.
        assert_eq!(run("exit 0"), (Some(0), "".into(), "".into()));
        assert_eq!(
            run(
                r#"[ "$*" = "hook pretool --codex" ] && [ "$(cat)" = ask ] && printf '%s' "$HARKROOM_CODEX_HOOK$LANE_SECRET""#
            ),
            (Some(0), "spec".into(), "".into())
        );
        // 막기는 stdout 의 답과 stderr 의 까닭이 글자 그대로다.
        assert_eq!(
            run(r#"echo '{"a":1}'; printf '까닭 %%s \\n "$x"\n둘째 줄\n' >&2; exit 2"#),
            (
                Some(2),
                "{\"a\":1}\n".into(),
                "까닭 %s \\n \"$x\"\n둘째 줄\n".into()
            )
        );
        assert_eq!(
            run("echo no >&2; exit 1"),
            (Some(2), "".into(), "no\n".into())
        );
    }
}

#[cfg(unix)]
#[test]
fn hook_command_blocks_with_a_line_when_there_is_no_answer() {
    let line = format!("{CODEX_HOOK_NO_ANSWER}\n");
    for shell in ["/bin/sh", "/bin/bash"] {
        for op in ["exit 2", "exit 1", "echo >&2; exit 2"] {
            assert_eq!(
                run_hook_command(shell, op),
                (Some(2), "".into(), line.clone()),
                "{shell}: {op}"
            );
        }
        // 강제로 끝나면 셸이 제 말을 덧붙일 수 있다.
        let (code, _, err) = run_hook_command(shell, "kill -9 $$");
        assert_eq!(code, Some(2));
        assert!(err.ends_with(&line), "{shell}: {err}");
    }
}

#[test]
fn permission_hook_command_reloads_only_link_and_turn_names() {
    let cmd = codex_permission_hook_command(BIN);
    assert!(cmd.starts_with("/usr/bin/env -i "));
    for k in CODEX_PERMISSION_HOOK_ENV {
        assert!(cmd.contains(&format!("{k}=\"${k}\"")), "{k}");
    }
    // 다리 열쇠·링크 열쇠·API 키·hook 판정 값은 싣지 않는다.
    for bad in [
        "BRIDGE",
        "LANE_API_KEY",
        "RUNNER_SECRET",
        CODEX_HOOK_SPEC_ENV,
    ] {
        assert!(!cmd.contains(bad), "{bad}");
    }
    // 판정은 stdout JSON 이다 — `|| exit 2` 를 붙이지 않는다.
    assert!(cmd.ends_with(r#""/opt/harkroom/harkroom-operator" hook permission-request --codex"#));
}

#[test]
fn approval_hook_only_when_permission_hook_trusted() {
    let f = fx();
    let reach = s(&[RULE]);
    let r = prepare_full(&f, &fake(), Some(&reach), &s(&[RULE])).unwrap();
    assert!(r.approval_hook);
    let config = fs::read_to_string(f.home.join("config.toml")).unwrap();
    assert!(config.contains(":pre_tool_use:0:0"));
    assert!(config.contains(":permission_request:0:0"));
    assert_eq!(config.matches("# harkroom:hook-trust begin").count(), 1);
    // 승인 요청 hook 이 목록에 없으면(옛 판 등) 턴은 띄우되 승인 정책은 never 다.
    let f2 = fx();
    let no_perm = Fake {
        perm: false,
        ..fake()
    };
    let r = prepare_full(&f2, &no_perm, Some(&reach), &s(&[RULE])).unwrap();
    assert!(!r.approval_hook);
    assert!(codex_rules_path(&f2.home).exists());
    // 규칙을 쓰지 않는 길도 never 다.
    assert!(
        !prepare_full(&f2, &fake(), None, &s(&[RULE]))
            .unwrap()
            .approval_hook
    );
}

#[test]
fn hook_trusts_writes_one_block_for_many() {
    let e = vec![
        ("a".to_string(), "h1".to_string()),
        ("b".to_string(), "h2".to_string()),
    ];
    let t = with_hook_trusts("", &e).unwrap();
    assert!(t.contains("[hooks.state.\"a\"]") && t.contains("[hooks.state.\"b\"]"));
    assert_eq!(with_hook_trusts(&t, &e), None);
    let one = with_hook_trusts(&t, &e[..1]).unwrap();
    assert!(!one.contains("[hooks.state.\"b\"]"));
}

#[test]
fn hook_trust_block_replaces_between_markers() {
    let key = "/h/hooks.json:pre_tool_use:0:0";
    let a = with_hook_trust(
        "[projects.\"/w\"]\ntrust_level = \"trusted\"\n",
        key,
        "sha256:1",
    )
    .unwrap();
    assert!(a.contains("[projects.\"/w\"]"));
    assert!(a.contains("\n\n# harkroom:hook-trust begin"));
    assert_eq!(with_hook_trust(&a, key, "sha256:1"), None);
    let b = with_hook_trust(&a, key, "sha256:2").unwrap();
    assert_eq!(b.matches("hooks.state").count(), 1);
    assert!(b.contains("sha256:2"));
    // 빈 글·끝 개행 없는 글.
    assert!(
        with_hook_trust("", key, "h")
            .unwrap()
            .starts_with("\n# harkroom:hook-trust begin")
    );
    assert!(
        with_hook_trust("x = 1", key, "h")
            .unwrap()
            .starts_with("x = 1\n\n# harkroom")
    );
    // 끝 표시 뒤에 개행이 없어도(손으로 고친 파일) 글자를 먹지 않고, 여러 바이트 글자에서 깨지지 않는다.
    let cut = format!("{STATE_BEGIN}\nold\n{STATE_END}é");
    let c = with_hook_trust(&cut, key, "h").unwrap();
    assert!(c.ends_with("# harkroom:hook-trust end\né"));
    // 키의 따옴표·개행은 JSON 이스케이프로 TOML 문자열 안에 남는다.
    let q = with_hook_trust("", "a\"b\nc", "h").unwrap();
    assert!(q.contains(r#"[hooks.state."a\"b\nc"]"#));
}

#[test]
fn version_line() {
    assert!(codex_rules_version_ok(Some("codex-cli 0.154.0\n")));
    assert!(codex_rules_version_ok(Some("codex-cli 0.153.2")));
    assert!(codex_rules_version_ok(Some("codex-cli 0.169.0")));
    assert!(!codex_rules_version_ok(Some("codex-cli 0.169.1")));
    assert!(!codex_rules_version_ok(Some("codex-cli 0.168.0")));
    assert!(!codex_rules_version_ok(Some("codex-cli 0.154.1")));
    assert!(!codex_rules_version_ok(Some("codex-cli 0.153.1")));
    assert!(!codex_rules_version_ok(Some("codex-cli 0.153.3")));
    assert!(!codex_rules_version_ok(Some("codex 0.154.0")));
    assert!(!codex_rules_version_ok(None));
    assert_eq!(
        codex_version_of(Some("codex-cli 0.169.0\n")).as_deref(),
        Some("0.169.0")
    );
    assert_eq!(codex_version_of(Some("codex 0.169.0")), None);
    assert_eq!(codex_version_of(None), None);
}

#[test]
fn rules_file_keeps_shell_rules_only() {
    let out = codex_rules_file(&[
        "Bash(gh pr list -R cli/cli --limit 3)",
        "Bash(kubectl --context lab get:*)",
        "mcp__github__get_issue",
        "WebFetch",
    ]);
    assert_eq!(
        prefix_lines(&out),
        vec![
            r#"prefix_rule(pattern = ["gh", "pr", "list", "-R", "cli/cli", "--limit", "3"], decision = "allow")"#,
            r#"prefix_rule(pattern = ["kubectl", "--context", "lab", "get"], decision = "allow")"#,
        ]
    );
    assert!(out.starts_with("# harkroom"));
    assert!(out.ends_with('\n'));
}

#[test]
fn rules_file_drops_rules_failing_validation() {
    let out = codex_rules_file(&[
        "Bash(gh pr list; rm -rf /)",
        "Bash(echo \"x\" foo)",
        "Bash(bash -lc id)",
        "Bash(harkroom-operator merge o/r 1)",
        "Bash(*)",
        "Bash(git:*)",
        "Bash(gh pr view 1\\ 2)",
    ]);
    assert!(!out.contains("prefix_rule"));
}

#[test]
fn rules_file_collapses_spaces_and_dedups() {
    let out = codex_rules_file(&["Bash(gh  pr view 1)", "Bash(gh pr view 1)"]);
    assert_eq!(out.matches("prefix_rule").count(), 1);
    assert!(out.contains(r#"["gh", "pr", "view", "1"]"#));
}

#[test]
fn rules_file_empty_is_header_only() {
    assert_eq!(
        codex_rules_file::<&str>(&[]),
        "# harkroom: owner-approved commands (written by the runner each turn; do not edit)\n"
    );
}

#[test]
fn hook_spec_drops_malformed_rules() {
    let v = decode(&encode_codex_hook_spec(
        &["Bash(ls)", "1bad", "mcp__a__b"],
        &["Bash(ls)"],
        Path::new("/h"),
    ));
    assert_eq!(
        v,
        json!({ "rules": ["Bash(ls)", "mcp__a__b"], "reach": ["Bash(ls)"], "codexHome": "/h" })
    );
}

#[test]
fn list_hooks_spawn_failure_has_no_path_in_display() {
    let t = tmpdir();
    let e = list_codex_hooks(&ListHooksOpts {
        codex_bin: &t.0.join("no-such-codex"),
        codex_home: &t.0,
        cwd: &t.0,
        path: "/usr/bin:/bin",
        home: None,
        timeout: Duration::from_secs(2),
    })
    .unwrap_err();
    assert!(matches!(e, ListHooksError::Spawn(_)));
    assert!(!e.to_string().contains(&*t.0.to_string_lossy()));
}

#[cfg(unix)]
/// 가짜 app-server(셸 스크립트)로 JSON-RPC 순서와 시한을 본다.
#[test]
fn list_hooks_talks_jsonrpc_and_times_out() {
    let t = tmpdir();
    let script = |name: &str, body: &str| -> PathBuf {
        let p = t.0.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        p
    };
    let ok = script(
        "codex-ok",
        r#"read a; echo 'noise'; echo '{"id":1,"result":{}}'; read b; read c
case "$c" in *'"hooks/list"'*) ;; *) exit 3;; esac
echo '{"id":2,"result":{"data":[{"hooks":[{"key":"k","sourcePath":"/h/hooks.json","eventName":"preToolUse","currentHash":"x","trustStatus":"trusted"},{"bad":1}]},{"cwd":"/w"}]}}'
sleep 5"#,
    );
    // 다른 시험 스레드가 fork 한 순간 이 스크립트의 쓰기 fd 를 물고 있으면 exec 가
    // ETXTBSY(Text file busy)로 실패한다(Linux). 그 경합만 잠깐 뒤 다시 띄운다.
    fn call(o: &ListHooksOpts<'_>) -> Result<Vec<CodexHookListEntry>, ListHooksError> {
        for _ in 0..50 {
            match list_codex_hooks(o) {
                Err(ListHooksError::Spawn(e))
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                r => return r,
            }
        }
        list_codex_hooks(o)
    }
    fn opts<'a>(bin: &'a Path, dir: &'a Path) -> ListHooksOpts<'a> {
        ListHooksOpts {
            codex_bin: bin,
            codex_home: dir,
            cwd: dir,
            path: "/usr/bin:/bin",
            home: None,
            timeout: Duration::from_secs(3),
        }
    }
    let got = call(&opts(&ok, &t.0)).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].key, "k");
    let err = script(
        "codex-err",
        r#"read a; echo '{"id":1}'; read b; read c; echo '{"id":2,"error":{"message":"no"}}'"#,
    );
    assert!(matches!(
        call(&opts(&err, &t.0)),
        Err(ListHooksError::Failed)
    ));
    let quit = script("codex-quit", "exit 0");
    assert!(matches!(
        call(&opts(&quit, &t.0)),
        Err(ListHooksError::Exited)
    ));
    let slow = script("codex-slow", "sleep 10");
    let start = Instant::now();
    let mut o = opts(&slow, &t.0);
    o.timeout = Duration::from_millis(300);
    assert!(matches!(call(&o), Err(ListHooksError::TimedOut)));
    assert!(start.elapsed() < Duration::from_secs(5));
}
