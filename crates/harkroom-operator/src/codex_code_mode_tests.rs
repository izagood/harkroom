use super::*;
use crate::codex_hook::check_codex_workdir;

const FIXTURE: &str =
    include_str!("../../../packages/shared/test/fixtures/codex-code-mode-hook.json");

/// TS `codexHook.test.ts` 와 같은 fixture — 각 경우의 기록을 codex 홈 아래에 쓰고 실행 위치 확인을 돌린다.
#[test]
fn shared_fixture_cases() {
    let doc: Value = serde_json::from_str(FIXTURE).unwrap();
    let root = std::env::temp_dir().join(format!("hk-ccm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (home, cwd, other) = (root.join("codex-home"), root.join("ws"), root.join("other"));
    for d in [&home.join("sessions"), &cwd, &other] {
        std::fs::create_dir_all(d).unwrap();
    }
    let cwd_s = cwd.canonicalize().unwrap().to_string_lossy().into_owned();
    let other_s = other.canonicalize().unwrap().to_string_lossy().into_owned();
    let transcript = home.join("sessions/rollout.jsonl");
    let tr_s = transcript.to_string_lossy().into_owned();
    // 자리표시는 글자 값 안에서 바꾼다. code mode 의 `input` 처럼 값이 JS 소스이고 자리표시가 그 안의 따옴표 문자열이면
    // 한 번 더 JSON 이스케이프한다 — codex 가 Windows 경로(`\\`)를 그렇게 적는다.
    fn fill_str(s: &str, subs: &[(&str, &str)]) -> String {
        let mut out = s.to_string();
        for (k, v) in subs {
            let quoted = format!("\"{k}\"");
            if out.contains(&quoted) {
                let j = serde_json::to_string(v).unwrap();
                out = out.replace(&quoted, &j);
            }
            out = out.replace(k, v);
        }
        out
    }
    fn fill_value(v: &Value, subs: &[(&str, &str)]) -> Value {
        match v {
            Value::String(s) => Value::String(fill_str(s, subs)),
            Value::Array(a) => Value::Array(a.iter().map(|x| fill_value(x, subs)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), fill_value(x, subs)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let subs = [
        ("{CWD}", cwd_s.as_str()),
        ("{OTHER}", other_s.as_str()),
        ("{TRANSCRIPT}", tr_s.as_str()),
    ];
    let fill = |v: &Value| fill_value(v, &subs);
    let mut seen = 0;
    for c in doc["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let lines: Vec<String> = c["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| fill(l).to_string())
            .collect();
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
        let input = fill(&c["input"]);
        let cmd = input["tool_input"]["command"].as_str().unwrap().to_string();
        let got = check_codex_workdir(&input, &cmd, &home.to_string_lossy(), 1 << 20);
        let want_pass = c["expect"] == "pass";
        assert_eq!(got.is_none(), want_pass, "{name}");
        if let Some(kind) = c["reason"].as_str() {
            let want = if kind == "form" {
                crate::codex_hook::codex_code_mode_reason(&cmd)
            } else {
                crate::codex_hook::codex_workdir_reason(
                    crate::codex_hook::WorkdirDeny::WorkdirMismatch,
                )
            };
            let reason = got
                .as_ref()
                .and_then(|g| g.pointer("/hookSpecificOutput/permissionDecisionReason"))
                .and_then(Value::as_str);
            assert_eq!(reason, Some(want.as_str()), "{name}");
        }
        seen += 1;
    }
    assert!(seen >= 20);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn parser_accepts_only_the_two_forms() {
    let ok = |s: &str| parse_exec_cell(s).map(|c| c.cmd);
    assert_eq!(ok("tools.exec_command({cmd:\"a\"})").as_deref(), Some("a"));
    assert_eq!(
        ok("  await tools.exec_command( { cmd : \"a\" , } ) ;\n").as_deref(),
        Some("a")
    );
    assert_eq!(
        ok("text(await tools.exec_command({cmd:\"a\"}))").as_deref(),
        Some("a")
    );
    for bad in [
        "text(tools.exec_command({cmd:\"a\"}))",
        "awaittools.exec_command({cmd:\"a\"})",
        "tools.exec_command({cmd:\"a\"});;",
        "tools.exec_command({cmd:\"a\"}) ; x",
        "tools . exec_command({cmd:\"a\"})",
        "tools.exec_command({workdir:\"/w\"})",
        "tools.exec_command({cmd:\"a\",})x",
        "tools.exec_command({cmd:\"\\ud800\"})",
    ] {
        assert_eq!(parse_exec_cell(bad), None, "{bad}");
    }
}
