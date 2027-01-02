use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "hrec-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(fs::canonicalize(&p).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const ID: &str = "0199aaaa-bbbb-4ccc-8ddd-eeeeffff0001";
const T0: i64 = 1_790_000_000_000; // 2026-09-21T…Z

fn iso(ms: i64) -> String {
    // 시험 시각은 T0 근처 초 단위만 쓴다.
    let secs = (ms - T0) / 1000;
    format!("2026-09-21T14:13:{:02}.000Z", 20 + secs)
}

fn jl(lines: &[serde_json::Value]) -> String {
    lines
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn assistant(at: i64, text: &str) -> serde_json::Value {
    json!({"type":"response_item","timestamp":iso(at),"payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}})
}

#[test]
fn iso_helper_matches_t0() {
    assert_eq!(parse_iso_offset_ms(&iso(T0)), Some(T0));
}

#[test]
fn codex_last_said_reads_final_assistant_text() {
    let text = jl(&[
        json!({"type":"response_item","timestamp":iso(T0+1000),"payload":{"type":"message","role":"user","content":[]}}),
        assistant(T0 + 2000, "  끝말입니다  "),
        json!({"type":"event_msg","timestamp":iso(T0+3000),"payload":{"type":"task_complete"}}),
        json!("not an object line"),
    ]);
    assert_eq!(
        last_said_from_codex_rollout(&text, T0).as_deref(),
        Some("끝말입니다")
    );
}

#[test]
fn codex_last_said_none_after_tool_call_or_before_since() {
    let after_call = jl(&[
        assistant(T0 + 1000, "혼잣말"),
        json!({"type":"response_item","timestamp":iso(T0+2000),"payload":{"type":"function_call"}}),
    ]);
    assert_eq!(last_said_from_codex_rollout(&after_call, T0), None);
    let old = jl(&[assistant(T0 - 5000, "앞 턴")]);
    assert_eq!(last_said_from_codex_rollout(&old, T0), None);
    let empty = jl(&[assistant(T0 + 1000, "   ")]);
    assert_eq!(last_said_from_codex_rollout(&empty, T0), None);
}

#[test]
fn codex_turn_end_markers() {
    let ev =
        |at: i64, k: &str| json!({"type":"event_msg","timestamp":iso(at),"payload":{"type":k}});
    let working = jl(&[
        ev(T0 + 1000, "task_started"),
        ev(T0 + 2000, "agent_message"),
    ]);
    assert_eq!(
        turn_end_from_codex_rollout(&working, T0),
        Some(RecordedTurnEnd::Working)
    );
    let done = jl(&[
        ev(T0 + 1000, "task_started"),
        ev(T0 + 2000, "task_complete"),
    ]);
    assert_eq!(
        turn_end_from_codex_rollout(&done, T0),
        Some(RecordedTurnEnd::Ended)
    );
    let aborted = jl(&[ev(T0 + 2000, "turn_aborted")]);
    assert_eq!(
        turn_end_from_codex_rollout(&aborted, T0),
        Some(RecordedTurnEnd::Ended)
    );
    // 되살린 세션의 앞 턴 끝은 이 턴의 것이 아니다.
    let stale = jl(&[ev(T0 - 1000, "task_complete")]);
    assert_eq!(turn_end_from_codex_rollout(&stale, T0), None);
    // 잘린 첫 줄(반쪽 JSON)은 건너뛴다.
    let cut = format!(
        "{{\"type\":\"event_m\n{}",
        jl(&[ev(T0 + 1000, "task_complete")])
    );
    assert_eq!(
        turn_end_from_codex_rollout(&cut, T0),
        Some(RecordedTurnEnd::Ended)
    );
}

#[test]
fn omp_turn_end() {
    let m = |at: i64, msg: serde_json::Value| json!({"type":"message","timestamp":iso(at),"message":msg});
    let tool = jl(&[m(
        T0 + 1000,
        json!({"role":"assistant","stopReason":"toolUse"}),
    )]);
    assert_eq!(
        turn_end_from_omp_session(&tool, T0),
        Some(RecordedTurnEnd::Working)
    );
    let result = jl(&[m(T0 + 1000, json!({"role":"toolResult"}))]);
    assert_eq!(
        turn_end_from_omp_session(&result, T0),
        Some(RecordedTurnEnd::Working)
    );
    let stop = jl(&[m(
        T0 + 1000,
        json!({"role":"assistant","stopReason":"stop"}),
    )]);
    assert_eq!(
        turn_end_from_omp_session(&stop, T0),
        Some(RecordedTurnEnd::Ended)
    );
    let no_reason = jl(&[m(T0 + 1000, json!({"role":"assistant"}))]);
    assert_eq!(turn_end_from_omp_session(&no_reason, T0), None);
    let stale = jl(&[m(
        T0 - 1000,
        json!({"role":"assistant","stopReason":"stop"}),
    )]);
    assert_eq!(turn_end_from_omp_session(&stale, T0), None);
}

fn export(info: serde_json::Value, parts: serde_json::Value) -> String {
    json!({"info":{},"messages":[{"info":{"role":"user"}},{"info":info,"parts":parts}]}).to_string()
}

#[test]
fn opencode_export_state_and_last_said() {
    let t = T0 as f64;
    let done = export(
        json!({"role":"assistant","time":{"created":t+1.0,"completed":t+2.0},"finish":"stop"}),
        json!([{"type":"text","text":"답"},{"type":"reasoning","text":"속"},{"type":"text","text":"둘째"}]),
    );
    assert_eq!(
        opencode_turn_state_from_export(&done, T0),
        Some(RecordedTurnEnd::Ended)
    );
    assert_eq!(
        last_said_from_opencode_export(&done, T0).as_deref(),
        Some("답\n둘째")
    );

    let calls = export(
        json!({"role":"assistant","time":{"created":t+1.0,"completed":t+2.0},"finish":"tool-calls"}),
        json!([{"type":"text","text":"x"}]),
    );
    assert_eq!(
        opencode_turn_state_from_export(&calls, T0),
        Some(RecordedTurnEnd::Working)
    );
    assert_eq!(last_said_from_opencode_export(&calls, T0), None);

    let running = export(
        json!({"role":"assistant","time":{"created":t+1.0},"finish":"stop"}),
        json!([]),
    );
    assert_eq!(
        opencode_turn_state_from_export(&running, T0),
        Some(RecordedTurnEnd::Working)
    );

    let stale = export(
        json!({"role":"assistant","time":{"created":t-10.0,"completed":t-5.0},"finish":"stop"}),
        json!([{"type":"text","text":"앞 턴"}]),
    );
    assert_eq!(
        opencode_turn_state_from_export(&stale, T0),
        Some(RecordedTurnEnd::Working)
    );
    assert_eq!(last_said_from_opencode_export(&stale, T0), None);

    assert_eq!(
        opencode_turn_state_from_export("{\"messages\":[]}", T0),
        None
    );
    assert_eq!(opencode_turn_state_from_export("not json", T0), None);
    assert_eq!(
        opencode_turn_state_from_export("{\"messages\":[{}]}", T0),
        None
    );
}

fn write_rollout(
    dir: &Path,
    name: &str,
    first: serde_json::Value,
    rest: &[serde_json::Value],
) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    let mut all = vec![first];
    all.extend_from_slice(rest);
    fs::write(&p, jl(&all)).unwrap();
    p
}

#[test]
fn codex_session_find_by_cwd_and_file_lookup() {
    let tmp = TempDir::new();
    let sessions = tmp.0.join("sessions");
    let ws = tmp.0.join("ws");
    let other = tmp.0.join("other");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&other).unwrap();
    let day = sessions.join("2026").join("11").join("12");
    let other_id = "0199aaaa-bbbb-4ccc-8ddd-eeeeffff0002";
    write_rollout(
        &day,
        &format!("rollout-2026-11-12T10-00-00-{other_id}.jsonl"),
        json!({"type":"session_meta","payload":{"id":other_id,"cwd":other.to_string_lossy()}}),
        &[],
    );
    let mine = write_rollout(
        &day,
        &format!("rollout-2026-11-12T10-00-01-{ID}.jsonl"),
        // `/./` 가 섞여도 실경로로 맞춘다.
        json!({"type":"session_meta","payload":{"id":ID,"cwd":format!("{}/./ws", tmp.0.display())}}),
        &[json!({"type":"event_msg","timestamp":iso(T0+1000),"payload":{"type":"task_complete"}})],
    );
    // 이름이 맞지 않는 파일은 훑지 않는다.
    fs::write(day.join("notes.jsonl"), "x").unwrap();

    assert_eq!(
        find_codex_session_id(&sessions, &ws, 0).as_deref(),
        Some(ID)
    );
    assert_eq!(
        find_codex_session_id(&sessions, &tmp.0.join("nope"), 0),
        None
    );
    // since 가 파일 시각보다 한참 뒤면 찾지 않는다.
    assert_eq!(find_codex_session_id(&sessions, &ws, i64::MAX / 2), None);
    assert_eq!(codex_rollout_file_for(&sessions, ID), Some(mine.clone()));
    assert_eq!(codex_rollout_file_for(&sessions, "../x"), None);
    assert_eq!(find_codex_session_id(&tmp.0.join("missing"), &ws, 0), None);

    // 파일명이 payload.id 와 다르면 파일명을 믿는다.
    let alt = tmp.0.join("alt");
    let ws2 = tmp.0.join("ws2");
    fs::create_dir_all(&ws2).unwrap();
    write_rollout(
        &alt,
        &format!("rollout-x-{ID}.jsonl"),
        json!({"type":"session_meta","payload":{"id":"other","cwd":ws2.to_string_lossy()}}),
        &[],
    );
    assert_eq!(find_codex_session_id(&alt, &ws2, 0).as_deref(), Some(ID));

    // read_harness_turn_end: 세션 id 없이 cwd 로 찾아 꼬리를 읽는다.
    let opts = HarnessTurnEndOpts {
        session_id: None,
        cwd: &ws,
        since_ms: T0,
        codex_sessions_dir: Some(&sessions),
        omp_home: None,
    };
    assert_eq!(
        read_harness_turn_end(AgentHarness::Codex, &opts),
        Some(RecordedTurnEnd::Ended)
    );
    // 기록을 안 쓰는 하네스는 묻지 않는다.
    assert_eq!(read_harness_turn_end(AgentHarness::ClaudeCode, &opts), None);
    let _ = mine;
}

#[test]
fn opencode_pick_session_by_directory_and_time() {
    let tmp = TempDir::new();
    let ws = tmp.0.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let rows = json!([
        {"id":"ses_old","directory":ws.to_string_lossy(),"created":(T0-10_000) as f64},
        {"id":"ses_a","directory":ws.to_string_lossy(),"created":(T0+1000) as f64},
        {"id":"ses_b","directory":format!("{}/./ws", tmp.0.display()),"updated":(T0+2000) as f64},
        {"id":"ses_other","directory":tmp.0.to_string_lossy(),"created":(T0+9000) as f64},
        {"directory":ws.to_string_lossy()},
    ])
    .to_string();
    assert_eq!(
        pick_opencode_session(&rows, &ws, T0).as_deref(),
        Some("ses_b")
    );
    assert_eq!(pick_opencode_session("{}", &ws, T0), None);
    assert_eq!(pick_opencode_session("[]", &ws, T0), None);
}

#[cfg(unix)]
#[test]
fn opencode_commands_run_in_workspace() {
    let tmp = TempDir::new();
    let ws = tmp.0.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let t = T0 + 1000;
    let list = json!([{"id":"ses_1","directory":ws.to_string_lossy(),"created":t}]).to_string();
    let exp = export(
        json!({"role":"assistant","time":{"created":t,"completed":t+1},"finish":"stop"}),
        json!([{"type":"text","text":"끝"}]),
    );
    fs::write(tmp.0.join("list.json"), list).unwrap();
    fs::write(tmp.0.join("export.json"), exp).unwrap();
    // 목록은 cwd 가 워크스페이스일 때만 낸다(정본 머리말의 프로젝트 단위 목록).
    let script = tmp.0.join("opencode");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n[ \"$(pwd -P)\" = \"{ws}\" ] || {{ echo '[]'; exit 0; }}\ncase \"$1\" in\n  session) cat \"{d}/list.json\";;\n  export) [ \"$2\" = ses_1 ] && cat \"{d}/export.json\";;\nesac\n",
            ws = ws.display(),
            d = tmp.0.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let env: Env = [("PATH".to_string(), "/usr/bin:/bin".to_string())]
        .into_iter()
        .collect();
    let call = OpencodeCall {
        command: &script,
        env: &env,
        cwd: &ws,
    };

    assert_eq!(find_opencode_session_id(call, T0).as_deref(), Some("ses_1"));
    assert_eq!(
        read_opencode_turn_state(call, None, T0),
        Some(RecordedTurnEnd::Ended)
    );
    assert_eq!(read_opencode_turn_state(call, Some("ses_x"), T0), None);
    let opts = HarnessLastSaidOpts {
        session_id: None,
        since_ms: T0,
        cwd: None,
        codex_sessions_dir: Some(&tmp.0),
        opencode: call,
        pi_home: None,
    };
    assert_eq!(
        read_harness_last_said(AgentHarness::Opencode, &opts).as_deref(),
        Some("끝")
    );

    // 명령을 못 부르면 None(던지지 않는다).
    let missing = tmp.0.join("no-such-opencode");
    let bad = OpencodeCall {
        command: &missing,
        env: &env,
        cwd: &ws,
    };
    assert_eq!(find_opencode_session_id(bad, T0), None);
}

#[test]
fn codex_last_said_via_session_file() {
    let tmp = TempDir::new();
    let sessions = tmp.0.join("s");
    write_rollout(
        &sessions,
        &format!("rollout-x-{ID}.jsonl"),
        json!({"type":"session_meta","payload":{"id":ID,"cwd":"/x"}}),
        &[assistant(T0 + 1000, "원문 끝말")],
    );
    let env = Env::new();
    let call = OpencodeCall {
        command: Path::new("/nonexistent"),
        env: &env,
        cwd: &tmp.0,
    };
    let mut opts = HarnessLastSaidOpts {
        session_id: Some(ID),
        since_ms: T0,
        cwd: None,
        codex_sessions_dir: Some(&sessions),
        opencode: call,
        pi_home: None,
    };
    assert_eq!(
        read_harness_last_said(AgentHarness::Codex, &opts).as_deref(),
        Some("원문 끝말")
    );
    opts.session_id = None;
    assert_eq!(read_harness_last_said(AgentHarness::Codex, &opts), None);
}

#[test]
fn omp_turn_end_via_session_file() {
    let tmp = TempDir::new();
    let opts = HarnessTurnEndOpts {
        session_id: Some(ID),
        cwd: &tmp.0,
        since_ms: T0,
        codex_sessions_dir: Some(&tmp.0),
        omp_home: None,
    };
    // omp 홈이 없으면 모른다.
    assert_eq!(read_harness_turn_end(AgentHarness::Omp, &opts), None);
}

/// security #1991 낮음: `export <id>` 에 들어갈 id 는 opencode 세션 꼴만 받는다(`-` 로 시작하는 값은 플래그로 읽힌다).
#[test]
fn opencode_session_id_shape_is_checked_before_argv() {
    for ok in ["ses_1", "ses_abc_DEF9", &format!("ses_{}", "a".repeat(124))] {
        assert!(is_opencode_session_id(ok), "{ok}");
    }
    for bad in [
        "",
        "ses_",
        "-h",
        "--help",
        "ses-1",
        "ses_a b",
        "ses_a/../b",
        "SES_1",
        &format!("ses_{}", "a".repeat(125)),
    ] {
        assert!(!is_opencode_session_id(bad), "{bad}");
    }
}

// ───────────────────────── pi 세션 기록 ─────────────────────────

/// pi 세션 기록 한 줄(실측 꼴 — 2026-12 pi 세션 jsonl 의 `type: message` 줄).
fn pi_msg(at: i64, message: serde_json::Value) -> serde_json::Value {
    json!({ "type": "message", "id": "a1", "parentId": "a0", "timestamp": iso(at), "message": message })
}

fn pi_turn(done_result: &str, last: serde_json::Value) -> String {
    jl(&[
        json!({ "type": "session", "timestamp": iso(T0) }),
        pi_msg(
            T0 + 1000,
            json!({ "role": "user", "content": [{ "type": "text", "text": "부름" }] }),
        ),
        pi_msg(
            T0 + 2000,
            json!({
                "role": "assistant", "stopReason": "toolUse",
                "content": [
                    { "type": "thinking", "thinking": "생각" },
                    { "type": "text", "text": "저장했다." },
                    { "type": "toolCall", "id": "t1", "name": "mcp__harkroom__objective_set",
                      "arguments": { "objective": "done" } }
                ]
            }),
        ),
        pi_msg(
            T0 + 3000,
            json!({
                "role": "toolResult", "toolCallId": "t1", "toolName": "mcp__harkroom__objective_set",
                "content": [{ "type": "text", "text": done_result }],
                "details": { "server": "harkroom", "tool": "objective.set" }, "isError": false
            }),
        ),
        pi_msg(T0 + 4000, last),
    ])
}

fn pi_stop(text: &str) -> serde_json::Value {
    json!({
        "role": "assistant", "stopReason": "stop",
        "content": [{ "type": "thinking", "thinking": "끝" }, { "type": "text", "text": text }]
    })
}

const DONE_OK: &str = r#"{"objective":"done","ok":true,"workId":"w1"}"#;

#[test]
fn pi_session_last_said_is_the_final_assistant_text() {
    let text = pi_turn(DONE_OK, pi_stop("\n\n완료. 기억에 저장했다."));
    assert_eq!(
        last_said_from_pi_session(&text, T0).as_deref(),
        Some("완료. 기억에 저장했다.")
    );
    // 이 턴 앞의 기록이면 끝말이 아니다.
    assert_eq!(last_said_from_pi_session(&text, T0 + 5000), None);
    // 마지막이 도구 결과·도구를 부르며 멈춘 assistant 면 아직 끝말이 없다.
    let working = pi_turn(
        DONE_OK,
        json!({ "role": "toolResult", "content": [{ "type": "text", "text": "{}" }] }),
    );
    assert_eq!(last_said_from_pi_session(&working, T0), None);
    let calling = pi_turn(
        DONE_OK,
        json!({ "role": "assistant", "stopReason": "toolUse", "content": [{ "type": "text", "text": "더" }] }),
    );
    assert_eq!(last_said_from_pi_session(&calling, T0), None);
    // 글 조각이 없으면(생각만) 끝말도 없다.
    let empty = pi_turn(
        DONE_OK,
        json!({ "role": "assistant", "stopReason": "stop", "content": [{ "type": "thinking", "thinking": "x" }] }),
    );
    assert_eq!(last_said_from_pi_session(&empty, T0), None);
}

#[test]
fn pi_session_done_counts_only_an_accepted_objective_set() {
    let text = pi_turn(DONE_OK, pi_stop("완료."));
    assert!(pi_session_declared_done(&text, T0));
    // 앞 턴의 선언은 이 턴의 것이 아니다.
    assert!(!pi_session_declared_done(&text, T0 + 3500));
    // 거절됐거나 waiting 이면 끝 선언이 아니다.
    for body in [
        r#"{"error":{"code":"objective_open","message":"x"}}"#,
        r#"{"objective":"waiting","ok":true}"#,
        r#"{"objective":"done","ok":false}"#,
        "not json",
    ] {
        assert!(
            !pi_session_declared_done(&pi_turn(body, pi_stop("끝")), T0),
            "{body}"
        );
    }
    // 다른 도구의 같은 꼴 결과는 세지 않는다.
    let other = pi_turn(DONE_OK, pi_stop("끝"))
        .replace("objective.set", "memory.set")
        .replace("mcp__harkroom__objective_set", "mcp__harkroom__memory_set");
    assert!(!pi_session_declared_done(&other, T0));
}

#[test]
fn pi_records_are_read_from_the_turn_pi_home_only() {
    let home = TempDir::new();
    let sessions = home.0.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(
        sessions.join(format!("2026-09-21T14-13-20-000Z_{ID}.jsonl")),
        pi_turn(DONE_OK, pi_stop("완료.")),
    )
    .unwrap();
    let env = Env::new();
    let opts = |pi_home| HarnessLastSaidOpts {
        session_id: Some(ID),
        since_ms: T0,
        codex_sessions_dir: None,
        cwd: None,
        opencode: OpencodeCall {
            command: Path::new("/nonexistent"),
            env: &env,
            cwd: Path::new("/nonexistent"),
        },
        pi_home,
    };
    assert_eq!(
        read_harness_last_said(AgentHarness::Pi, &opts(Some(&home.0))).as_deref(),
        Some("완료.")
    );
    assert_eq!(read_harness_last_said(AgentHarness::Pi, &opts(None)), None);
    assert!(read_harness_declared_done(
        AgentHarness::Pi,
        Some(ID),
        Some(&home.0),
        T0
    ));
    assert!(!read_harness_declared_done(
        AgentHarness::Pi,
        None,
        Some(&home.0),
        T0
    ));
    assert!(!read_harness_declared_done(
        AgentHarness::Pi,
        Some(ID),
        None,
        T0
    ));
    // pi 기록을 읽는 하네스는 pi 뿐이다.
    assert!(!read_harness_declared_done(
        AgentHarness::Codex,
        Some(ID),
        Some(&home.0),
        T0
    ));
}

// ───────────────────────── C1a: codex 구조값 오류 ─────────────────────────

fn ev(at: i64, payload: serde_json::Value) -> serde_json::Value {
    json!({"type":"event_msg","timestamp":iso(at),"payload":payload})
}

fn limits(id: &str, primary: serde_json::Value, secondary: serde_json::Value) -> serde_json::Value {
    json!({"type":"token_count","info":null,"rate_limits":{"limit_id":id,"primary":primary,"secondary":secondary}})
}

fn win(used: f64, resets_at: i64) -> serde_json::Value {
    json!({"used_percent":used,"window_minutes":10080,"resets_at":resets_at})
}

fn complete_err(info: serde_json::Value, message: &str) -> serde_json::Value {
    json!({"type":"task_complete","last_agent_message":null,"error":{"message":message,"codex_error_info":info}})
}

/// 2026-07-31 실측 rollout 의 꼴 — 다 쓴 창(codex 묶음)이 먼저 적히고, 오류 바로 앞 마지막 token_count 는 창이 빈
/// 다른 묶음(premium, primary null)이다. 마지막 한 줄만 보면 풀리는 때를 잃는다.
#[test]
fn codex_usage_limit_reads_resets_from_exhausted_window_not_last_snapshot() {
    let text = jl(&[
        ev(T0 + 1000, json!({"type":"task_started"})),
        ev(
            T0 + 2000,
            limits("codex", win(100.0, 1_785_910_168), serde_json::Value::Null),
        ),
        ev(
            T0 + 3000,
            limits("premium", serde_json::Value::Null, serde_json::Value::Null),
        ),
        ev(
            T0 + 4000,
            complete_err(
                json!("usage_limit_exceeded"),
                "You've hit your usage limit. … try again at Aug 5th, 2026 3:09 PM.",
            ),
        ),
    ]);
    let e = codex_turn_error_from_rollout(&text, T0).unwrap();
    assert_eq!(
        e.kind,
        HarnessErrorKind::Quota {
            resets_at_ms: Some(1_785_910_168_000)
        }
    );
    assert_eq!(e.info, "usage_limit_exceeded");
    assert!(e.message.starts_with("You've hit"));
    // Debug 에 문장을 싣지 않는다.
    assert!(!format!("{e:?}").contains("hit your"));
}

/// 다 쓴 창이 여럿이면 가장 늦게 풀리는 것 — 그때가 돼야 다 풀린다. 다 안 쓴 창·이 턴 앞의 창은 세지 않는다.
#[test]
fn codex_usage_limit_takes_latest_exhausted_window_of_this_turn() {
    let text = jl(&[
        ev(
            T0 - 5000,
            limits("codex", win(100.0, 9_999_999_999), serde_json::Value::Null),
        ),
        ev(T0 + 1000, json!({"type":"task_started"})),
        ev(
            T0 + 2000,
            limits("codex", win(100.0, 1_000), win(100.0, 3_000)),
        ),
        ev(
            T0 + 3000,
            limits("codex", win(99.5, 5_000), serde_json::Value::Null),
        ),
        ev(
            T0 + 4000,
            complete_err(json!("usage_limit_exceeded"), "limit"),
        ),
    ]);
    assert_eq!(
        codex_turn_error_from_rollout(&text, T0).unwrap().kind,
        HarnessErrorKind::Quota {
            resets_at_ms: Some(3_000_000)
        }
    );
}

fn seoul(_: i64) -> i64 {
    9 * 3600
}

/// 다 쓴 창이 안 적힌 한도 턴 — 풀리는 때는 같은 줄의 오류 문장에서 읽는다. 앞의 둘은 2026-12-30 실측 값(0.169.0)이다: 창이 98% 에서
/// 멈췄거나 빈 채 한도에 걸렸다. 다 쓴 창이 적혀 있으면 그것이 먼저다.
#[test]
fn codex_usage_limit_without_exhausted_window_reads_the_error_sentence() {
    const CLOCK: &str = "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at 11:04 PM.";
    const DATED: &str = "You’ve hit your usage limit. Try again at Jan 2nd, 2027 3:09 PM.";
    let null = serde_json::Value::Null;
    let kind = |done: &str, primary: serde_json::Value, secondary, message: &str| {
        let done = parse_iso_offset_ms(done).unwrap();
        let rec = |payload| json!({"type":"event_msg","timestamp":"2026-12-30T10:41:00.000Z","payload":payload});
        let mut end = rec(complete_err(json!("usage_limit_exceeded"), message));
        end["timestamp"] = json!(harkroom_accounts::reset_time::rfc3339_utc(done as f64).unwrap());
        let text = jl(&[
            rec(json!({"type":"task_started"})),
            rec(limits("codex", primary, secondary)),
            rec(limits("premium", null.clone(), null.clone())),
            end,
        ]);
        codex_turn_error_in_zone(&text, 0, &seoul).unwrap().kind
    };
    let first = "2026-12-30T10:41:06Z";
    let last = "2026-12-30T13:41:27Z";
    let at = |s: &str| parse_iso_offset_ms(s);
    for (done, primary, secondary, message, want) in [
        (
            first,
            win(98.0, 1_798_639_498),
            win(26.0, 1_799_207_428),
            CLOCK,
            at("2026-12-30T14:05:00Z"),
        ),
        (
            last,
            null.clone(),
            null.clone(),
            CLOCK,
            at("2026-12-30T14:05:00Z"),
        ),
        (
            last,
            null.clone(),
            null.clone(),
            DATED,
            at("2027-01-02T06:10:00Z"),
        ),
        (
            first,
            win(100.0, 1_798_639_498),
            null.clone(),
            CLOCK,
            Some(1_798_639_498_000),
        ),
        (
            last,
            null.clone(),
            null.clone(),
            "You’ve hit your usage limit. Try again later.",
            None,
        ),
    ] {
        assert_eq!(
            kind(done, primary, secondary, message),
            HarnessErrorKind::Quota { resets_at_ms: want },
            "{done} · {message}"
        );
    }
}

/// 같은 문장이라도 사람 글·모델의 말·한도가 아닌 오류에 있으면 한도가 아니다 — 이름(`codex_error_info`)이 정한다.
#[test]
fn a_retry_sentence_outside_a_usage_limit_error_is_not_a_quota() {
    let said = "You’ve hit your usage limit. Try again at 11:34 PM.";
    let user = ev(T0 + 2000, json!({"type":"user_message","message":said}));
    let agent = ev(T0 + 3000, json!({"type":"agent_message","message":said}));
    let start = ev(T0 + 1000, json!({"type":"task_started"}));
    let ok = jl(&[
        start.clone(),
        user.clone(),
        agent.clone(),
        ev(
            T0 + 4000,
            json!({"type":"task_complete","last_agent_message":said}),
        ),
    ]);
    assert!(codex_turn_error_in_zone(&ok, T0, &seoul).is_none());
    let other = jl(&[
        start.clone(),
        user.clone(),
        ev(T0 + 4000, complete_err(json!("other"), said)),
    ]);
    assert_eq!(
        codex_turn_error_in_zone(&other, T0, &seoul).unwrap().kind,
        HarnessErrorKind::Other
    );
    // 때 없는 한도 턴에 사람이 쓴 시각을 빌려 오지 않는다.
    let limit = jl(&[
        start,
        user,
        agent,
        ev(
            T0 + 4000,
            complete_err(json!("usage_limit_exceeded"), "Try again later."),
        ),
    ]);
    assert_eq!(
        codex_turn_error_in_zone(&limit, T0, &seoul).unwrap().kind,
        HarnessErrorKind::Quota { resets_at_ms: None }
    );
}

/// 2026-12-08 실측 — 로그인 토큰 갱신 실패(401)는 `unauthorized`. API 키 401 은 `other`(실측) — 자격증명으로 가르지 않는다.
#[test]
fn codex_unauthorized_is_credential_and_other_names_are_other() {
    let at = |info: serde_json::Value| {
        let text = jl(&[
            ev(T0 + 1000, json!({"type":"task_started"})),
            ev(T0 + 2000, complete_err(info, "x")),
        ]);
        codex_turn_error_from_rollout(&text, T0).map(|e| (e.kind, e.info))
    };
    assert_eq!(
        at(json!("unauthorized")),
        Some((HarnessErrorKind::Credential, "unauthorized".into()))
    );
    for name in [
        "other",
        "cyber_policy",
        "rate_limit_exceeded",
        "server_overloaded",
    ] {
        assert_eq!(
            at(json!(name)),
            Some((HarnessErrorKind::Other, name.into()))
        );
    }
    // 데이터가 붙은 꼴은 키가 이름이다.
    assert_eq!(
        at(json!({"http_connection_failed":{"http_status_code":502}})),
        Some((HarnessErrorKind::Other, "http_connection_failed".into()))
    );
    // 이름이 없어도 오류는 오류다(그 밖).
    assert_eq!(
        at(serde_json::Value::Null),
        Some((HarnessErrorKind::Other, "unknown".into()))
    );
    // 문장이 한도처럼 보여도 이름이 정한다(D2).
    let text = jl(&[ev(
        T0 + 2000,
        complete_err(json!("other"), "You've hit your usage limit"),
    )]);
    assert_eq!(
        codex_turn_error_from_rollout(&text, T0).unwrap().kind,
        HarnessErrorKind::Other
    );
}

/// 오류 없는 끝·일하는 중·중단·앞 턴의 끝은 오류가 아니다.
#[test]
fn codex_turn_error_only_for_this_turns_failed_completion() {
    let ok = jl(&[ev(
        T0 + 2000,
        json!({"type":"task_complete","last_agent_message":"hi","error":null}),
    )]);
    assert_eq!(codex_turn_error_from_rollout(&ok, T0), None);
    let no_field = jl(&[ev(T0 + 2000, json!({"type":"task_complete"}))]);
    assert_eq!(codex_turn_error_from_rollout(&no_field, T0), None);
    let working = jl(&[
        ev(T0 + 1000, complete_err(json!("usage_limit_exceeded"), "x")),
        ev(T0 + 2000, json!({"type":"task_started"})),
    ]);
    assert_eq!(
        codex_turn_error_from_rollout(&working, T0),
        None,
        "재촉 뒤 새 차례가 돌고 있다"
    );
    let aborted = jl(&[ev(T0 + 2000, json!({"type":"turn_aborted"}))]);
    assert_eq!(codex_turn_error_from_rollout(&aborted, T0), None);
    let old = jl(&[ev(
        T0 - 1000,
        complete_err(json!("usage_limit_exceeded"), "x"),
    )]);
    assert_eq!(
        codex_turn_error_from_rollout(&old, T0),
        None,
        "되살린 세션의 앞 턴 끝"
    );
}

/// 파일에서 읽기 — 세션 id 를 모르는 첫 턴은 작업 폴더·턴 시각으로 찾는다.
#[test]
fn codex_turn_error_is_read_from_this_turns_rollout_file() {
    let tmp = TempDir::new();
    let sessions = tmp.0.join("sessions");
    let work = tmp.0.join("work");
    fs::create_dir_all(sessions.join("2026/09/21")).unwrap();
    fs::create_dir_all(&work).unwrap();
    let file = sessions.join(format!("2026/09/21/rollout-2026-09-21T14-13-20-{ID}.jsonl"));
    let body = jl(&[
        json!({"type":"session_meta","payload":{"id":ID,"cwd":work.to_string_lossy()}}),
        ev(T0 + 1000, json!({"type":"task_started"})),
        ev(
            T0 + 2000,
            complete_err(
                json!("unauthorized"),
                "Your access token could not be refreshed.",
            ),
        ),
    ]);
    fs::write(&file, body).unwrap();
    let since = mtime_ms(&file).unwrap() - 1000;
    let found = codex_turn_rollout(&sessions, None, &work, since).unwrap();
    assert_eq!(found, file);
    assert_eq!(
        codex_turn_rollout(&sessions, Some(ID), &work, since),
        Some(file.clone())
    );
    let e = read_codex_turn_error(&found, T0).unwrap();
    assert_eq!(e.kind, HarnessErrorKind::Credential);
    assert_eq!(
        e.into_harness(AgentHarness::Codex).harness,
        AgentHarness::Codex
    );
}

/// H11c-2 B2 — 12-10 실측(opencode 1.19.4·kilo 7.8.17, 가짜 키): 죽은 자격은 마지막 assistant 메시지 `info.error` 에
/// `APIError` + `statusCode` 401 로 남는다 → `Credential`. `ProviderAuthError` 도 `Credential`. 그 밖 이름·상태는 `Other`,
/// 이 턴 앞 메시지·오류 없는 메시지·사용자 메시지는 `None`.
#[test]
fn opencode_export_401_is_credential_and_old_or_clean_messages_are_none() {
    use crate::adapter::AgentHarness::{Kilo, Opencode};
    let export = |role: &str, created: i64, error: serde_json::Value| {
        json!({"info": {}, "messages": [
            {"info": {"role": "user", "time": {"created": 1}}, "parts": []},
            {"info": {"role": role, "time": {"created": created, "completed": created + 5},
                      "finish": "stop", "error": error}, "parts": []}
        ]})
        .to_string()
    };
    let api401 = json!({"name": "APIError", "data": {
        "message": "invalid x-api-key", "statusCode": 401, "isRetryable": false,
        "responseHeaders": {"content-type": "application/json"}}});
    for h in [Opencode, Kilo] {
        let e =
            opencode_turn_error_from_export(h, &export("assistant", 2_000, api401.clone()), 1_000)
                .expect("이 턴 오류");
        assert_eq!(e.kind, HarnessErrorKind::Credential);
        assert_eq!(e.harness, h);
        assert_eq!(e.info, "APIError");
        assert_eq!(e.message, "invalid x-api-key");
    }
    let auth = json!({"name": "ProviderAuthError", "data": {"providerID": "x", "message": "m"}});
    assert_eq!(
        opencode_turn_error_from_export(Opencode, &export("assistant", 2_000, auth), 1_000)
            .unwrap()
            .kind,
        HarnessErrorKind::Credential
    );
    for other in [
        json!({"name": "APIError", "data": {"message": "overloaded", "statusCode": 529}}),
        json!({"name": "UnknownError", "data": {"message": "x"}}),
    ] {
        assert_eq!(
            opencode_turn_error_from_export(Opencode, &export("assistant", 2_000, other), 1_000)
                .unwrap()
                .kind,
            HarnessErrorKind::Other
        );
    }
    // 지난 턴의 오류·오류 없는 끝·assistant 아닌 끝은 이 시도 사실이 아니다.
    assert!(
        opencode_turn_error_from_export(Opencode, &export("assistant", 500, api401.clone()), 1_000)
            .is_none()
    );
    assert!(
        opencode_turn_error_from_export(Opencode, &export("assistant", 2_000, json!(null)), 1_000)
            .is_none()
    );
    assert!(
        opencode_turn_error_from_export(Opencode, &export("user", 2_000, api401), 1_000).is_none()
    );
    assert!(opencode_turn_error_from_export(Opencode, "not json", 1_000).is_none());
}

/// H11c-2 B3 — 12-10 실측(pi 1.4.0, 가짜 자격): pi 는 실패한 응답도 세션 기록에 `stopReason: "error"` + `errorMessage` 로 남긴다.
/// 죽은 API 키(`401 …authentication_error…`)·만료된 OAuth(`OAuth refresh failed for … (401)`)·로그인 없음(`No API key found for`)은
/// `Credential`, 그 밖(과부하·망 오류)은 `Other`. 이 턴 앞 기록·오류 없는 끝·사용자 끝은 `None`.
#[test]
fn pi_session_auth_errors_are_credential_and_others_are_not() {
    use crate::adapter::AgentHarness::Pi;
    let err = |at: i64, m: &str| {
        pi_msg(
            at,
            json!({"role":"assistant","content":[],"provider":"anthropic","stopReason":"error","errorMessage":m}),
        )
    };
    let user = pi_msg(
        T0 + 1000,
        json!({"role":"user","content":[{"type":"text","text":"hi"}]}),
    );
    for m in [
        r#"401 {"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"},"request_id":"req_x"}"#,
        "OAuth refresh failed for openai-codex: OpenAI Codex token refresh failed (401): {\n  \"error\": {\"code\": \"token_expired\"}\n}",
        "No API key found for anthropic.",
    ] {
        let e = pi_turn_error_from_session(Pi, &jl(&[user.clone(), err(T0 + 2000, m)]), T0)
            .expect("이 턴 오류");
        assert_eq!(e.kind, HarnessErrorKind::Credential, "{m}");
        assert_eq!(e.harness, Pi);
        assert_eq!(e.message, m);
    }
    for m in [
        r#"529 {"type":"error","error":{"type":"overloaded_error"}}"#,
        "OAuth refresh failed for openai-codex: fetch failed",
        "Request was aborted",
    ] {
        assert_eq!(
            pi_turn_error_from_session(Pi, &jl(&[user.clone(), err(T0 + 2000, m)]), T0)
                .unwrap()
                .kind,
            HarnessErrorKind::Other,
            "{m}"
        );
    }
    // 지난 턴 오류·오류 없는 끝·사용자 끝은 이 시도 사실이 아니다.
    let dead = r#"401 {"type":"error"}"#;
    assert!(pi_turn_error_from_session(Pi, &jl(&[err(T0 + 1000, dead)]), T0 + 5000).is_none());
    let ok = pi_msg(
        T0 + 2000,
        json!({"role":"assistant","content":[{"type":"text","text":"done"}],"stopReason":"stop"}),
    );
    assert!(pi_turn_error_from_session(Pi, &jl(&[user.clone(), ok]), T0).is_none());
    assert!(pi_turn_error_from_session(Pi, &jl(&[err(T0 + 1000, dead), user]), T0).is_none());
    assert!(pi_turn_error_from_session(Pi, "not json", T0).is_none());
}
