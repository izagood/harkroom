use super::*;

const SINCE: i64 = 1_800_000_000_000;

fn at(offset_s: i64) -> String {
    // SINCE = 2027-01-15T08:00:00Z
    format!(
        "2027-01-15T08:{:02}:{:02}.000Z",
        offset_s / 60,
        offset_s % 60
    )
}

fn rec(id: &str, ts: &str, usage: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{ts}","message":{{"id":"{id}","model":"model-a","usage":{usage}}}}}"#
    )
}

/// 본 기록 하나만 읽는다.
fn sum_claude_usage<S: AsRef<str>>(
    lines: impl IntoIterator<Item = S>,
    since_ms: i64,
) -> Option<TurnTokens> {
    let mut t = Tally::new(since_ms);
    let model = t.read_claude(lines);
    t.finish(model)
}

fn rec_of(model: &str, id: &str, ts: &str, input: u64, output: u64) -> String {
    rec(
        id,
        ts,
        &format!(r#"{{"input_tokens":{input},"output_tokens":{output}}}"#),
    )
    .replace("model-a", model)
}

/// 본 기록 `s.jsonl` 과 `s/subagents/` 를 둔 임시 폴더. 떨어질 때 지운다.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("turn-tokens-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("s/subagents")).unwrap();
        Self(d)
    }

    fn write(&self, name: &str, lines: &[String]) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        // 시험의 기준 시각은 앞날이다 — 파일도 이 턴에 고쳐진 것으로 맞춘다.
        self.touch(name, SINCE + 60_000);
    }

    fn touch(&self, name: &str, at_ms: i64) {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(at_ms as u64);
        std::fs::File::options()
            .write(true)
            .open(self.0.join(name))
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    fn read(&self) -> Option<TurnTokens> {
        read_turn_tokens(
            AgentHarness::ClaudeCode,
            Some(&self.0.join("s.jsonl")),
            &[],
            SINCE,
        )
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn since_matches_the_fixture_clock() {
    assert_eq!(parse_iso_offset_ms(&at(0)), Some(SINCE));
}

#[test]
fn sums_several_messages() {
    let lines = [
        rec(
            "m1",
            &at(1),
            r#"{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":7}"#,
        ),
        r#"{"type":"user","timestamp":"2027-01-15T08:00:02.000Z","message":{"content":"has \"usage\" word"}}"#.to_owned(),
        rec(
            "m2",
            &at(3),
            r#"{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4}"#,
        ),
    ];
    let t = sum_claude_usage(&lines, SINCE).unwrap();
    let all = Counts {
        input: 11,
        output: 7,
        cache_read: 103,
        cache_write: 11,
        messages: 2,
    };
    assert_eq!(
        t,
        TurnTokens {
            total: all,
            model: Some("model-a".into()),
            models: vec![(Some("model-a".into()), all)],
        }
    );
}

#[test]
fn same_message_id_counts_once_with_the_last_usage() {
    // 같은 응답이 내용 조각마다 적힌다 — 마지막 줄의 수만 센다.
    let lines = [
        rec("m1", &at(1), r#"{"input_tokens":10,"output_tokens":1}"#),
        rec("m1", &at(1), r#"{"input_tokens":10,"output_tokens":9}"#),
        rec("m2", &at(2), r#"{"input_tokens":1,"output_tokens":1}"#),
    ];
    let t = sum_claude_usage(&lines, SINCE).unwrap();
    assert_eq!(
        (t.total.input, t.total.output, t.total.messages),
        (11, 10, 2)
    );
}

#[test]
fn missing_cache_fields_are_zero_and_broken_lines_are_skipped() {
    let lines = [
        r#"{"type":"assistant","usage": broken"#.to_owned(),
        String::new(),
        rec("m1", &at(1), r#"{"input_tokens":4,"output_tokens":6}"#),
        // usage 가 객체가 아니거나 수가 음수·문자열이면 그 칸은 0.
        rec("m2", &at(2), r#""none""#),
        rec("m3", &at(3), r#"{"input_tokens":-5,"output_tokens":"x"}"#),
    ];
    let t = sum_claude_usage(&lines, SINCE).unwrap();
    assert_eq!(
        {
            let c = t.total;
            (c.input, c.output, c.cache_read, c.cache_write, c.messages)
        },
        (4, 6, 0, 0, 2)
    );
}

#[test]
fn earlier_turns_and_untimed_records_are_not_counted() {
    let lines = [
        rec(
            "old",
            "2027-01-15T07:59:59.000Z",
            r#"{"input_tokens":999,"output_tokens":999}"#,
        ),
        r#"{"type":"assistant","message":{"id":"x","usage":{"input_tokens":5,"output_tokens":5}}}"#
            .to_owned(),
    ];
    // 하나도 못 세면 「모름」이다 — 0 이 아니다.
    assert_eq!(sum_claude_usage(&lines, SINCE), None);
    assert_eq!(sum_claude_usage(Vec::<String>::new(), SINCE), None);
}

#[test]
fn model_id_is_kept_verbatim_but_clipped_and_synthetic_is_ignored() {
    let long = "m".repeat(200);
    let lines = [
        format!(
            r#"{{"type":"assistant","timestamp":"{}","message":{{"id":"a","model":"{long}","usage":{{"input_tokens":1}}}}}}"#,
            at(1)
        ),
        format!(
            r#"{{"type":"assistant","timestamp":"{}","message":{{"id":"b","model":"<synthetic>","usage":{{"input_tokens":0}}}}}}"#,
            at(2)
        ),
    ];
    let t = sum_claude_usage(&lines, SINCE).unwrap();
    assert_eq!(t.model.unwrap().chars().count(), MODEL_ID_MAX_CHARS);
}

#[test]
fn reads_a_file_and_refuses_other_harnesses_and_missing_files() {
    let dir = std::env::temp_dir().join(format!("turn-tokens-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.jsonl");
    std::fs::write(
        &path,
        format!(
            "{}\nnot json \"usage\"\n{}\n",
            rec("m1", &at(1), r#"{"input_tokens":2,"output_tokens":3}"#),
            rec("m2", &at(2), r#"{"input_tokens":5,"output_tokens":7}"#),
        ),
    )
    .unwrap();
    let t = read_turn_tokens(AgentHarness::ClaudeCode, Some(&path), &[], SINCE).unwrap();
    assert_eq!(
        (t.total.input, t.total.output, t.total.messages),
        (7, 10, 2)
    );
    assert_eq!(
        read_turn_tokens(AgentHarness::Codex, Some(&path), &[], SINCE),
        None
    );
    assert_eq!(
        read_turn_tokens(AgentHarness::ClaudeCode, None, &[], SINCE),
        None
    );
    assert_eq!(
        read_turn_tokens(
            AgentHarness::ClaudeCode,
            Some(&dir.join("none.jsonl")),
            &[],
            SINCE
        ),
        None
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 넣을 것 1 — 한 턴에서 모델이 바뀌면 모델마다 나눈다. 줄들을 더하면 합계와 같다.
#[test]
fn a_model_switch_splits_the_turn_by_model() {
    let lines = [
        rec_of("model-a", "m1", &at(1), 10, 1),
        rec_of("model-b", "m2", &at(2), 100, 5),
        rec_of("model-a", "m3", &at(3), 20, 2),
    ];
    let t = sum_claude_usage(&lines, SINCE).unwrap();
    let row = |input, output, messages| Counts {
        input,
        output,
        messages,
        ..Counts::default()
    };
    assert_eq!(
        t.models,
        [
            (Some("model-b".into()), row(100, 5, 1)),
            (Some("model-a".into()), row(30, 3, 2)),
        ]
    );
    assert_eq!(t.total, row(130, 8, 3));
    assert_eq!(
        t.model.as_deref(),
        Some("model-a"),
        "맨 위 모델은 마지막 것"
    );
}

/// 지어낸 줄은 토큰이 0 이면 모델 줄이 없다 — 이름 없는 줄은 토큰이 있을 때만 선다.
#[test]
fn unnamed_rows_exist_only_with_tokens() {
    let zero = [rec_of("<synthetic>", "a", &at(1), 0, 0)];
    let t = sum_claude_usage(&zero, SINCE).unwrap();
    assert_eq!((t.total.messages, t.models.len()), (1, 0));
    let used = [rec_of("", "a", &at(1), 3, 1)];
    let t = sum_claude_usage(&used, SINCE).unwrap();
    assert_eq!(t.models.len(), 1);
    assert_eq!((&t.models[0].0, t.models[0].1.input), (&None, 3));
}

#[test]
fn too_many_models_fold_into_one_unnamed_row() {
    let mut lines: Vec<String> = (0..20u64)
        .map(|i| {
            rec_of(
                &format!("model-{i:02}"),
                &format!("m{i}"),
                &at(1),
                100 - i,
                0,
            )
        })
        .collect();
    let check = |lines: &[String], rows: usize, unnamed: u64| {
        let t = sum_claude_usage(lines, SINCE).unwrap();
        assert_eq!(t.models.len(), rows);
        let none: Vec<_> = t.models.iter().filter(|(m, _)| m.is_none()).collect();
        assert_eq!(none.len(), 1, "이름 없는 줄은 하나다");
        assert_eq!(none[0].1.input, unnamed);
        let sum: u64 = t.models.iter().map(|(_, c)| c.input).sum();
        assert_eq!(sum, t.total.input, "합계는 그대로다");
    };
    // 100..=86 이 남고 85..=81 이 합쳐진다.
    check(&lines, MAX_MODEL_ROWS, 85 + 84 + 83 + 82 + 81);
    // 이름 없는 줄이 남는 쪽에 있으면 거기에 합친다. 그만큼 86 도 밀려난다.
    lines.push(rec_of("", "x", &at(1), 1000, 0));
    check(
        &lines,
        MAX_MODEL_ROWS - 1,
        1000 + 86 + 85 + 84 + 83 + 82 + 81,
    );
}

/// 넣을 것 2 — 하위 에이전트 기록을 함께 세고, 다른 파일이 옮겨 적은 응답은 다시 세지 않는다.
#[test]
fn subagent_records_count_once() {
    let d = Dir::new("sub");
    d.write(
        "s.jsonl",
        &[
            rec_of("model-a", "old", "2027-01-15T07:00:00.000Z", 999, 999),
            rec_of("model-a", "m1", &at(1), 10, 1),
        ],
    );
    d.write(
        "s/subagents/agent-1.jsonl",
        &[
            // 본 기록의 이번 턴 응답과 지난 턴 응답을 옮겨 적은 줄.
            rec_of("model-a", "m1", &at(1), 10, 1),
            rec_of("model-a", "old", &at(2), 999, 999),
            rec_of("model-b", "s1", &at(3), 5, 1),
            rec_of("model-b", "s1", &at(3), 5, 7),
        ],
    );
    d.write(
        "s/subagents/nested/agent-2.jsonl",
        &[
            rec_of("model-b", "s1", &at(3), 5, 7),
            rec_of("model-a", "s2", &at(4), 1, 1),
        ],
    );
    d.write(
        "s/subagents/notes.txt",
        &[rec_of("model-a", "n", &at(4), 7, 7)],
    );
    let t = d.read().unwrap();
    let (a, b) = (
        t.models[0].clone(),
        t.models.get(1).cloned().expect("모델 두 줄"),
    );
    assert_eq!(
        (a.0.as_deref(), a.1.input, a.1.output, a.1.messages),
        (Some("model-a"), 11, 2, 2)
    );
    assert_eq!(
        (b.0.as_deref(), b.1.input, b.1.output, b.1.messages),
        (Some("model-b"), 5, 7, 1)
    );
    assert_eq!((t.total.input, t.total.messages), (16, 3));
    assert_eq!(
        t.model.as_deref(),
        Some("model-a"),
        "맨 위 모델은 본 기록의 것이다"
    );
}

/// 이 턴에 고쳐지지 않은 파일·심링크는 읽지 않는다. 폴더가 없으면 본 기록만 센다.
#[test]
fn stale_and_linked_subagent_files_are_not_read() {
    let d = Dir::new("stale");
    d.write("s.jsonl", &[rec_of("model-a", "m1", &at(1), 10, 1)]);
    d.write(
        "s/subagents/agent-1.jsonl",
        &[rec_of("model-a", "s1", &at(2), 100, 1)],
    );
    d.touch("s/subagents/agent-1.jsonl", SINCE - 1);
    #[cfg(unix)]
    {
        d.write("else.jsonl", &[rec_of("model-a", "e1", &at(2), 500, 1)]);
        std::os::unix::fs::symlink(
            d.0.join("else.jsonl"),
            d.0.join("s/subagents/agent-2.jsonl"),
        )
        .unwrap();
    }
    assert_eq!(d.read().unwrap().total.input, 10);
    d.touch("s/subagents/agent-1.jsonl", SINCE);
    assert_eq!(d.read().unwrap().total.input, 110);
    std::fs::remove_dir_all(d.0.join("s")).unwrap();
    assert_eq!(d.read().unwrap().total.input, 10);
}

/// 넣을 것 3·4·6 — 옛 칸은 그대로 두고 시도 id 와 모델별 줄만 더한다. 그 밖의 칸(키·연결 id·경로)은 없다.
#[test]
fn activity_body_keeps_the_old_fields_and_adds_only_two() {
    let c = Counts {
        input: 1,
        output: 2,
        cache_read: 3,
        cache_write: 4,
        messages: 5,
    };
    let t = TurnTokens {
        total: c,
        model: Some("model-a".into()),
        models: vec![(Some("model-a".into()), c), (None, c)],
    };
    let body = activity_body(
        AgentHarness::ClaudeCode,
        &t,
        900,
        Some("lease-1"),
        Some("attempt-1"),
    );
    assert_eq!(
        body,
        json!({ "tokens": {
            "harness": "claude-code", "model": "model-a", "turnLeaseId": "lease-1",
            "input": 1, "output": 2, "cacheRead": 3, "cacheWrite": 4, "messages": 5, "durationMs": 900,
            "attemptId": "attempt-1",
            "models": [
                { "model": "model-a", "input": 1, "output": 2, "cacheRead": 3, "cacheWrite": 4, "messages": 5 },
                { "input": 1, "output": 2, "cacheRead": 3, "cacheWrite": 4, "messages": 5 }
            ]
        }})
    );
    // 모르는 꼬리표는 칸이 없다. 토큰을 쓰지 않았으면 모델 줄은 빈 배열이다.
    let bare = activity_body(
        AgentHarness::ClaudeCode,
        &TurnTokens::default(),
        1,
        Some(""),
        None,
    );
    for k in ["model", "turnLeaseId", "attemptId"] {
        assert!(bare["tokens"].get(k).is_none(), "{k}");
    }
    assert_eq!(bare["tokens"]["models"], json!([]));
}

fn counts(input: u64, output: u64, cache_read: u64, cache_write: u64, messages: u64) -> Counts {
    Counts {
        input,
        output,
        cache_read,
        cache_write,
        messages,
    }
}

fn named(m: &str) -> Option<String> {
    Some(m.to_owned())
}

/// claude 가 대화를 줄이려고 부른 호출 하나 — 실측 꼴(`sent` → 사람 줄 → `came`).
fn model_call(n: &str, model: &str, request: &str, ts: &str, input: u64) -> Vec<String> {
    vec![
        format!(
            r#"{{"type":"attachment","uuid":"{n}-1","parentUuid":null,"timestamp":"{ts}","attachment":{{"type":"model_call","source":"compact","sent":{{"model":"{model}","max_tokens":1}}}}}}"#
        ),
        format!(
            r#"{{"type":"user","uuid":"{n}-2","parentUuid":"{n}-1","timestamp":"{ts}","message":{{"role":"user","content":"x"}}}}"#
        ),
        format!(
            r#"{{"type":"attachment","uuid":"{n}-3","parentUuid":"{n}-2","timestamp":"{ts}","attachment":{{"type":"model_call","source":"compact","came":{{"requestId":"{request}","isAborted":false,"usage":{{"input_tokens":{input},"output_tokens":2,"cache_read_input_tokens":30,"cache_creation_input_tokens":4}}}}}}}}"#
        ),
    ]
}

const CALLS: &str = "s/subagents/model-calls/calls.jsonl.record";

/// 대화를 줄이는 호출을 보낸 줄의 모델로 센다. 섞여 적혀도 제 모델을 찾고, 지난 턴 것과 답이 없는 것은 세지 않는다.
#[test]
fn claude_compaction_calls_are_counted_under_their_model() {
    let d = Dir::new("calls");
    d.write("s.jsonl", &[rec_of("model-a", "m1", &at(1), 10, 1)]);
    let (a, b) = (
        model_call("a", "model-a", "r1", &at(2), 100),
        model_call("b", "model-b", "r2", &at(3), 200),
    );
    let mut lines = vec![a[0].clone(), b[0].clone(), b[1].clone(), a[1].clone()];
    lines.extend([b[2].clone(), a[2].clone()]);
    lines.extend(model_call(
        "old",
        "model-a",
        "r0",
        "2027-01-15T07:00:00.000Z",
        999,
    ));
    // 답을 받지 못한 호출 — 보낸 줄만 있다.
    lines.push(model_call("c", "model-a", "r3", &at(4), 999)[0].clone());
    d.write(CALLS, &lines);
    let t = d.read().unwrap();
    assert_eq!(
        t.models,
        [
            (named("model-b"), counts(200, 2, 30, 4, 1)),
            (named("model-a"), counts(110, 3, 30, 4, 2)),
        ]
    );
}

/// 본 기록이나 하위 에이전트 기록에 이미 있는 응답(같은 요청 id)이면 다시 세지 않는다. 경로 순서와 무관하다.
#[test]
fn claude_compaction_calls_already_in_another_record_count_once() {
    let d = Dir::new("callsdup");
    let with_request = |id: &str, r: &str| {
        rec_of("model-a", id, &at(1), 10, 1).replace(
            r#"{"type":"assistant","#,
            &format!(r#"{{"type":"assistant","requestId":"{r}","#),
        )
    };
    d.write("s.jsonl", &[with_request("m1", "r1")]);
    // 이름이 `model-calls` 보다 뒤다.
    d.write("s/subagents/z.jsonl", &[with_request("m2", "r2")]);
    let mut lines = model_call("a", "model-a", "r1", &at(2), 100);
    lines.extend(model_call("b", "model-a", "r2", &at(2), 100));
    d.write(CALLS, &lines);
    assert_eq!(d.read().unwrap().total, counts(20, 2, 0, 0, 2));
}

/// 폴더가 심링크면 그 아래를 읽지 않는다 — 세션 폴더든 `subagents` 든, 그 안의 폴더든.
#[cfg(unix)]
#[test]
fn linked_folders_are_not_followed() {
    use std::os::unix::fs::symlink;
    let d = Dir::new("linkdir");
    d.write("s.jsonl", &[rec_of("model-a", "m1", &at(1), 10, 1)]);
    let other = [rec_of("model-a", "e1", &at(2), 500, 1)];
    d.write("other/subagents/agent-1.jsonl", &other);
    let (session, sub) = (d.0.join("s"), d.0.join("s/subagents"));

    symlink(d.0.join("other/subagents"), sub.join("in")).unwrap();
    assert_eq!(d.read().unwrap().total.input, 10, "안쪽 폴더");
    std::fs::remove_dir_all(&session).unwrap();
    std::fs::create_dir(&session).unwrap();
    symlink(d.0.join("other/subagents"), &sub).unwrap();
    assert_eq!(d.read().unwrap().total.input, 10, "subagents");
    std::fs::remove_dir_all(&session).unwrap();
    symlink(d.0.join("other"), &session).unwrap();
    assert_eq!(d.read().unwrap().total.input, 10, "세션 폴더");
    // 같은 내용이 진짜 폴더면 센다.
    std::fs::remove_file(&session).unwrap();
    d.write("s/subagents/agent-1.jsonl", &other);
    assert_eq!(d.read().unwrap().total.input, 510);
}

/// 너무 긴 줄과 UTF-8 이 아닌 줄만 건너뛰고 나머지는 센다.
#[test]
fn oversized_and_broken_lines_are_skipped_one_by_one() {
    let max = usize::try_from(MAX_LINE_BYTES).unwrap();
    let (a, b) = (
        rec_of("model-a", "m1", &at(1), 10, 1),
        rec_of("model-a", "m2", &at(1), 20, 1),
    );
    let padded = |len: usize| {
        let l = rec_of("model-a", "big", &at(1), 500, 1);
        format!("{l}{}", " ".repeat(len - l.len()))
    };
    let read = |bytes: &[u8]| {
        let mut t = Tally::new(SINCE);
        let m = t.read_claude(Lines(BufReader::new(bytes)));
        t.finish(m).unwrap().total.input
    };
    let mut bytes = format!("{a}\n{}\n", padded(max)).into_bytes();
    bytes.extend(b"\"usage\" \xff\n");
    bytes.extend(b.as_bytes());
    assert_eq!(read(&bytes), 30);
    // 줄바꿈까지 상한에 꼭 맞으면 읽는다. 끝에 줄바꿈이 없어도 마지막 줄은 읽는다.
    assert_eq!(read(format!("{}\n{b}", padded(max - 1)).as_bytes()), 520);
    // 상한을 넘는 줄로 끝나도 멈추지 않는다.
    assert_eq!(read(format!("{a}\n{}", padded(max * 2)).as_bytes()), 10);
}

/// 연 뒤에 덧붙은 줄은 읽지 않는다.
#[test]
fn only_the_size_seen_at_open_is_read() {
    use std::io::Write;
    let d = Dir::new("grow");
    d.write("s.jsonl", &[rec_of("model-a", "m1", &at(1), 10, 1)]);
    let path = d.0.join("s.jsonl");
    let len = std::fs::metadata(&path).unwrap().len();
    let mut budget = Budget(len + 1);
    let lines = budget.open(&path).unwrap();
    let mut f = std::fs::File::options().append(true).open(&path).unwrap();
    writeln!(f, "{}", rec_of("model-a", "m2", &at(1), 500, 1)).unwrap();
    assert_eq!(lines.count(), 1);
    assert_eq!(budget.0, 1);
    assert!(
        budget.open(&path).is_none(),
        "남은 상한보다 크면 열지 않는다"
    );
}

/// 일반 파일만 연다. 다른 것은 기다리지 않고 「모름」이다.
#[cfg(unix)]
#[test]
fn only_regular_files_are_opened() {
    use std::os::unix::ffi::OsStrExt;
    let d = Dir::new("regular");
    d.write("real.jsonl", &[rec_of("model-a", "m1", &at(1), 10, 1)]);
    let (link, pipe) = (d.0.join("link.jsonl"), d.0.join("pipe.jsonl"));
    std::os::unix::fs::symlink(d.0.join("real.jsonl"), &link).unwrap();
    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` 은 NUL 로 끝나는 살아 있는 문자열이다.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    for p in [&link, &pipe, &d.0] {
        assert_eq!(
            read_turn_tokens(AgentHarness::ClaudeCode, Some(p), &[], SINCE),
            None,
            "{}",
            p.display()
        );
    }
    let real = d.0.join("real.jsonl");
    assert!(read_turn_tokens(AgentHarness::ClaudeCode, Some(&real), &[], SINCE).is_some());
}

const ROOT: &str = "00000000-0000-4000-8000-000000000001";
const CHILD: &str = "00000000-0000-4000-8000-000000000002";

fn codex_context(model: &str, ts: &str) -> String {
    format!(r#"{{"timestamp":"{ts}","type":"turn_context","payload":{{"model":"{model}"}}}}"#)
}

/// 실측 꼴 — 입력에 캐시 읽기·쓰기가 들어 있고 출력에 추론이 들어 있다.
fn codex_usage(thread: &str, ts: &str, input: u64, cached: u64, written: u64) -> String {
    format!(
        r#"{{"timestamp":"{ts}","type":"token_usage_record","payload":{{"thread_id":"{thread}","response_id":"r","usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"cache_write_input_tokens":{written},"output_tokens":7,"reasoning_output_tokens":3,"total_tokens":{}}},"thread_token_usage":{{"input_tokens":99999}}}}}}"#,
        input + 7
    )
}

/// codex: 응답마다 한 줄을 바로 앞 `turn_context` 의 모델로 센다. 캐시 몫은 입력에서 빼고, 하위 세션을 더하고, 옮겨 적은
/// 줄·지난 턴 줄·누적 줄(`token_count`)은 세지 않는다.
#[test]
fn codex_rollouts_are_summed_by_model() {
    let d = Dir::new("codex");
    let (root, child) = (
        format!("rollout-2027-01-15T07-00-00-{ROOT}.jsonl"),
        format!("rollout-2027-01-15T08-00-02-{CHILD}.jsonl"),
    );
    let old = "2027-01-15T07:00:00.000Z";
    d.write(
        &root,
        &[
            codex_context("model-a", old),
            codex_usage(ROOT, old, 999, 0, 0),
            // 이 턴의 첫 호출(대화 줄이기)은 이 턴의 `turn_context` 보다 앞에 적힌다.
            codex_usage(ROOT, &at(1), 100, 40, 10),
            codex_context("model-b", &at(2)),
            codex_usage(ROOT, &at(3), 1000, 400, 0),
            format!(
                r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":5000}}}}}}}}"#,
                at(3)
            ),
        ],
    );
    d.write(
        &child,
        &[
            codex_context("model-a", &at(4)),
            codex_usage(ROOT, &at(4), 1000, 400, 0),
            codex_usage(CHILD, &at(5), 20, 5, 0),
        ],
    );
    d.write("codex-tui.log", &[codex_usage(ROOT, &at(5), 7777, 0, 0)]);
    let records = [root.as_str(), &child, "codex-tui.log"].map(|n| LateRecord::File(d.0.join(n)));
    let t = read_turn_tokens(AgentHarness::Codex, None, &records, SINCE).unwrap();
    assert_eq!(
        t.models,
        [
            (named("model-b"), counts(600, 7, 400, 0, 1)),
            (named("model-a"), counts(65, 14, 45, 10, 2)),
        ]
    );
    assert_eq!(t.model, named("model-b"), "맨 위 세션의 마지막 모델");
    assert_eq!(
        read_turn_tokens(AgentHarness::Codex, None, &[], SINCE),
        None
    );
}

fn pi_message(model: &str, id: &str, ts: &str, input: u64) -> String {
    format!(
        r#"{{"type":"message","id":"e","timestamp":"{ts}","message":{{"role":"assistant","model":"{model}","usage":{{"input":{input},"output":5,"cacheRead":40,"cacheWrite":3,"reasoning":2,"totalTokens":1}},"timestamp":17,"responseId":"{id}"}}}}"#
    )
}

/// pi: 응답과 요약 호출을 센다. 요약 줄에는 모델이 없어 그때 쓰던 모델로, 모델이 적힌 `usage` 줄은 그 모델로 센다.
#[test]
fn pi_sessions_count_replies_and_summaries() {
    let d = Dir::new("pi");
    let extra = |kind: &str, more: &str| {
        format!(
            r#"{{"type":"{kind}","timestamp":"{}",{more}"usage":{{"input":100,"output":1,"cacheRead":0,"cacheWrite":0}}}}"#,
            at(5)
        )
    };
    d.write(
        "s.jsonl",
        &[
            pi_message("model-a", "r0", "2027-01-15T07:00:00.000Z", 999),
            extra("compaction", ""),
            pi_message("model-a", "r1", &at(2), 10),
            r#"{"type":"message","timestamp":"2027-01-15T08:00:03.000Z","message":{"role":"toolResult","usage":{"input":999}}}"#.to_owned(),
            r#"{"type":"model_change","timestamp":"2027-01-15T08:00:03.000Z","modelId":"model-b"}"#.to_owned(),
            extra("branch_summary", ""),
            extra("usage", r#""kind":"cache_warm","model":"model-c","#),
            // 요약이 토큰을 적지 않은 줄(omp)은 세지 않는다.
            format!(r#"{{"type":"compaction","timestamp":"{}","summary":"\"usage\""}}"#, at(6)),
        ],
    );
    let t = read_turn_tokens(AgentHarness::Pi, Some(&d.0.join("s.jsonl")), &[], SINCE).unwrap();
    assert_eq!(
        t.models,
        [
            (named("model-a"), counts(110, 6, 40, 3, 2)),
            (named("model-b"), counts(100, 1, 0, 0, 1)),
            (named("model-c"), counts(100, 1, 0, 0, 1)),
        ]
    );
}

/// omp: 하위 에이전트 기록은 `<기록 이름>/` 바로 아래에 있다. 본 기록에서 옮겨 적은 응답은 다시 세지 않는다.
#[test]
fn omp_subagent_sessions_count_once() {
    let d = Dir::new("omp");
    d.write("s.jsonl", &[pi_message("model-a", "r1", &at(1), 10)]);
    d.write(
        "s/A1.jsonl",
        &[
            pi_message("model-a", "r1", &at(2), 10),
            pi_message("model-b", "r2", &at(2), 20),
        ],
    );
    let t = read_turn_tokens(AgentHarness::Omp, Some(&d.0.join("s.jsonl")), &[], SINCE).unwrap();
    assert_eq!(t.total, counts(30, 10, 80, 6, 2));
    assert_eq!(t.model, named("model-a"));
}

/// 한 기록 안에서 응답 id 가 늘 같은 제공자도 응답마다 센다.
#[test]
fn pi_replies_with_a_repeated_response_id_are_all_counted() {
    let second = pi_message("model-a", "same", &at(2), 20).replace(":17,", ":18,");
    let mut t = Tally::new(SINCE);
    let m = t.read_pi([pi_message("model-a", "same", &at(1), 10), second]);
    assert_eq!(t.finish(m).unwrap().total.input, 30);
}

/// opencode·kilo: 이 턴 세션들의 `step-finish` 조각만 센다. 추론 토큰은 출력에 더한다.
#[test]
fn opencode_steps_are_summed_by_model() {
    let d = Dir::new("oc");
    let db = d.0.join("opencode.db");
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute_batch(
        "CREATE TABLE session (id text PRIMARY KEY, parent_id text);
         CREATE TABLE message (id text PRIMARY KEY, session_id text, data text);
         CREATE TABLE part (id text PRIMARY KEY, message_id text, session_id text, time_created integer, data text);
         INSERT INTO session VALUES ('ses_a', NULL), ('ses_b', 'ses_a'), ('ses_x', NULL);
         INSERT INTO message VALUES
           ('m1', 'ses_a', '{\"role\":\"assistant\",\"modelID\":\"model-a\"}'),
           ('m2', 'ses_b', '{\"role\":\"assistant\",\"modelID\":\"model-b\"}'),
           ('m3', 'ses_x', '{\"role\":\"assistant\",\"modelID\":\"model-x\"}');",
    )
    .unwrap();
    let mut n = 0;
    let mut part = |msg: &str, ses: &str, at: i64, data: &str| {
        n += 1;
        c.execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![format!("p{n}"), msg, ses, at, data],
        )
        .unwrap();
    };
    let step = |input: u64| {
        format!(
            r#"{{"type":"step-finish","tokens":{{"total":1,"input":{input},"output":10,"reasoning":3,"cache":{{"read":40,"write":2}}}}}}"#
        )
    };
    part("m1", "ses_a", SINCE - 1, &step(999));
    part("m1", "ses_a", SINCE, &step(10));
    // 한 메시지에 호출이 둘일 수 있다.
    part("m1", "ses_a", SINCE + 1, &step(20));
    part("m2", "ses_b", SINCE + 2, &step(5));
    part("m3", "ses_x", SINCE + 2, &step(999));
    part(
        "m1",
        "ses_a",
        SINCE + 3,
        r#"{"type":"text","tokens":{"input":999}}"#,
    );
    part("m1", "ses_a", SINCE + 3, "not json");
    let long = " ".repeat(usize::try_from(MAX_LINE_BYTES).unwrap());
    part("m1", "ses_a", SINCE + 3, &format!("{}{long}", step(999)));
    let records = [LateRecord::Store {
        db: db.clone(),
        sessions: ["ses_a", "ses_b"].map(String::from).into(),
        tool_output: None,
    }];
    for h in [AgentHarness::Opencode, AgentHarness::Kilo] {
        let t = read_turn_tokens(h, None, &records, SINCE).unwrap();
        assert_eq!(
            t.models,
            [
                (named("model-a"), counts(30, 26, 80, 4, 2)),
                (named("model-b"), counts(5, 13, 40, 2, 1)),
            ]
        );
        assert_eq!(t.model, named("model-a"), "맨 위 세션의 모델");
    }
    // 표가 다른 판이면 「모름」이다.
    c.execute_batch("DROP TABLE part").unwrap();
    assert_eq!(
        read_turn_tokens(AgentHarness::Opencode, None, &records, SINCE),
        None
    );
}
