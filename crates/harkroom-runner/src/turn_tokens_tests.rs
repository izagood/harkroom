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
    let model = t.read(lines);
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
    let t = read_turn_tokens(AgentHarness::ClaudeCode, Some(&path), SINCE).unwrap();
    assert_eq!(
        (t.total.input, t.total.output, t.total.messages),
        (7, 10, 2)
    );
    assert_eq!(
        read_turn_tokens(AgentHarness::Codex, Some(&path), SINCE),
        None
    );
    assert_eq!(
        read_turn_tokens(AgentHarness::ClaudeCode, None, SINCE),
        None
    );
    assert_eq!(
        read_turn_tokens(
            AgentHarness::ClaudeCode,
            Some(&dir.join("none.jsonl")),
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
