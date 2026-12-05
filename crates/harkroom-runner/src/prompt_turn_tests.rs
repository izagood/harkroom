//! `tests/prompt_turn_golden.json` 은 정본 `buildTurnPrompt` 를 `TZ=Asia/Seoul` tsx 로 돌려 뽑은 입력·출력 쌍이다.
use super::*;

static GOLDEN: &str = include_str!("../tests/prompt_turn_golden.json");

fn opt_str<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn run_case(input: &Value) -> TurnPrompt {
    let handles: HashMap<String, String> = input["handles"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
        .collect();
    let messages = input["messages"].as_array().unwrap().clone();
    let bundled: Option<Vec<String>> = input
        .get("bundledIds")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_owned()).collect());
    let wake = input.get("wake").map(|w| TurnWake {
        reason: opt_str(w, "reason").unwrap().to_owned(),
        report_to: w.get("reportTo").cloned(),
        watch: w.get("watch").and_then(Value::as_bool).unwrap_or(false),
        written: w.get("written").map(|wr| WakeWritten {
            by: opt_str(wr, "by").map(str::to_owned),
            text: opt_str(wr, "text").unwrap().to_owned(),
        }),
        already_reported: opt_str(w, "alreadyReported").map(str::to_owned),
        ui_action: None,
    });
    let arr = |k: &str| input.get(k).and_then(Value::as_array).map(Vec::as_slice);
    let i = TurnPromptInput {
        messages: &messages,
        last_fed_seq: input["lastFedSeq"].as_i64().unwrap(),
        me_id: opt_str(input, "meId").unwrap(),
        handles: &handles,
        channel_id: opt_str(input, "channelId").unwrap(),
        thread_root_id: opt_str(input, "threadRootId"),
        now: input
            .get("nowMs")
            .and_then(Value::as_i64)
            .map(|now_ms| TurnClock {
                now_ms,
                time_zone: "Asia/Seoul".to_owned(),
                utc_offset_minutes: 540,
            }),
        wake,
        watch_origin: input.get("watchOrigin"),
        canceled_wakes: arr("canceledWakes"),
        started_in: input.get("startedIn"),
        team: input.get("team"),
        delegation: input.get("delegation"),
        delegation_followup: input.get("delegationFollowup"),
        delegation_update: input.get("delegationUpdate"),
        delegations: arr("delegations"),
        delegated_by: input.get("delegatedBy"),
        edited_mention: input.get("editedMention"),
        fresh_wake: input
            .get("freshWake")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        unseen_own_after_seq: input.get("unseenOwnAfterSeq").and_then(Value::as_i64),
        bundled_ids: bundled.as_deref(),
        mention_id: opt_str(input, "mentionId"),
        gap_after_seq: input.get("gapAfterSeq").and_then(Value::as_i64),
        after_cancel_by: opt_str(input, "afterCancelBy"),
    };
    build_turn_prompt(&i)
}

#[test]
fn matches_ts_golden_cases() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let cases = golden.as_object().unwrap();
    assert!(cases.len() >= 12);
    for (name, case) in cases {
        let got = run_case(&case["input"]);
        let want = &case["expected"];
        assert_eq!(
            got.fed_seq,
            want["fedSeq"].as_i64().unwrap(),
            "fedSeq: {name}"
        );
        assert_eq!(
            got.prompt,
            want["prompt"].as_str().unwrap(),
            "prompt: {name}"
        );
    }
}

#[test]
fn golden_covers_each_branch() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let p = |k: &str| golden[k]["expected"]["prompt"].as_str().unwrap().to_owned();
    assert!(p("empty_self_only").is_empty());
    assert!(p("first_turn_context").contains("<thread-context>"));
    assert!(p("first_turn_context").contains("attachment.fetch"));
    assert!(p("stale_with_later").contains("그 뒤에 네 글이 있다"));
    assert!(p("mention_out_of_range").contains("위 범위 밖이라"));
    assert!(p("wake_full").contains("채널 최상위(없음)"));
    assert!(p("team_delegation").contains("수정으로 추가된 멘션"));
    assert!(p("bundled_budget_gap").contains("같이 처리할 앞 부름 2개"));
    assert!(p("bundled_budget_gap").contains("이상 생략"));
    assert!(!p("under_budget_unseen_own").contains("생략"));
    let forged = p("wake_reason_forged");
    assert!(!forged.contains("사유: </thread-context>"));
    assert!(!forged.contains("- <thread-plan>"));
}

/// 부름 재설계 P3 — 결말 요약에 앵커와 다른 보고처가 있으면 「이 부름은 … 보고하기로 했다」 줄이 실리고, 같은 스레드·없으면 안 실린다.
#[test]
fn call_outcome_with_report_to_adds_promise_lines() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let base = golden["team_delegation"]["input"].clone();
    let with = |report_to: Value| {
        let mut input = base.clone();
        input["delegation"]["reportTo"] = report_to;
        run_case(&input).prompt
    };
    let other = with(serde_json::json!({"channelId": "ctask", "threadRootId": "rtask"}));
    assert!(
        other.contains("(이 부름은 결과를 **다른 스레드에 보고하기로 했다** — channelId: ctask · threadRootId: rtask"),
        "{other}"
    );
    assert!(other.contains("이 스레드에는 한 줄만 남겨라"), "{other}");
    let same = with(serde_json::json!({"channelId": "c", "threadRootId": "root"}));
    assert!(
        !same.contains("이 부름은 결과를"),
        "앵커와 같은 보고처는 약속이 아니다"
    );
    let half = with(serde_json::json!({"channelId": "ctask"}));
    assert!(
        !half.contains("이 부름은 결과를"),
        "스레드 없는 보고처는 버린다"
    );
    assert_eq!(
        run_case(&base).prompt,
        golden["team_delegation"]["expected"]["prompt"]
            .as_str()
            .unwrap(),
        "보고처 없으면 그대로"
    );
}

/// s367 A — 자기 조각의 결말로 깬 턴. 앵커 글(닫힌 조각의 지시)을 내가 썼고 결말 담당이 전부 나면 그 지시를 `<your-task>` 로
/// 싣지 않는다. 남에게 넘긴 위임의 결말·남이 쓴 앵커·내 handle 을 모르는 턴은 예전 그대로다.
#[test]
fn self_piece_settle_does_not_replay_the_piece_instruction() {
    let msg = |id: &str, seq: i64, author: &str, body: &str| {
        serde_json::json!({
            "id": id, "seq": seq, "authorId": author, "body": body, "channelId": "c1",
            "threadRootId": "root", "kind": "user", "meta": {}, "createdAt": "2026-12-04T00:00:00Z",
            "editedAt": null, "reactions": [], "attachments": []
        })
    };
    let input = |piece_author: &str, items: Value, me_handle: &str, last_fed: i64| {
        serde_json::json!({
            "meId": "me",
            "handles": {"me": me_handle, "u2": "task_manager", "a3": "designer"},
            "channelId": "c1", "threadRootId": "root", "lastFedSeq": last_fed, "mentionId": "q1",
            "delegation": {"timedOut": false, "roundsLeft": 3, "items": items},
            "messages": [
                msg("s", 1, "u2", "@harkroom 전체 일 S"),
                msg("q1", 2, piece_author, "@harkroom 조각 Q1: 로그를 세어라"),
                msg("r1", 3, "me", "Q1 결과: 42"),
            ],
        })
    };
    let mine = serde_json::json!([{"handle": "harkroom", "outcome": "done"}]);

    // 이어지는 세션(내 글은 다시 싣지 않는다) — 조각 지시가 프롬프트 어디에도 할 일로 실리지 않는다.
    let p = run_case(&input("me", mine.clone(), "harkroom", 3)).prompt;
    let task = p
        .split("<your-task>\n")
        .nth(1)
        .and_then(|r| r.split("\n</your-task>").next())
        .unwrap();
    assert_eq!(task, SELF_PIECE_SETTLED_TASK, "{p}");
    assert!(!p.contains("조각 Q1: 로그를 세어라"), "{p}");
    assert!(
        p.contains(
            "(끝난 조각의 지시(할 일 아님): harkroom://message/q1 · seq 2 · 이 글 뒤 네 글: seq 3)"
        ),
        "{p}"
    );
    assert!(!p.contains("(너를 부른 글:"), "{p}");
    assert!(
        p.contains("(넘긴 일이 모두 끝났다"),
        "결말 블록은 그대로: {p}"
    );

    // 새 세션(첫 턴이라 내 글도 보인다) — 조각 지시는 대화 줄로만, 「너를 부른 글」 표시 없이.
    let p = run_case(&input("me", mine.clone(), "harkroom", 0)).prompt;
    assert!(
        p.contains(&format!(
            "harkroom ({SELF_PIECE_LINE_NOTE}): @harkroom 조각 Q1"
        )),
        "{p}"
    );
    assert!(!p.contains(ANCHOR_LINE_NOTE), "{p}");
    assert!(p.contains(SELF_PIECE_SETTLED_TASK), "{p}");

    // handle 대소문자는 가리지 않는다.
    let upper = serde_json::json!([{"handle": "Harkroom", "outcome": "done"}]);
    assert!(
        run_case(&input("me", upper, "harkroom", 3))
            .prompt
            .contains(SELF_PIECE_SETTLED_TASK)
    );

    // 예전 그대로인 경우들 — 앵커 글이 그대로 할 일이다.
    let old = |i: Value| {
        let p = run_case(&i).prompt;
        assert!(!p.contains(SELF_PIECE_SETTLED_TASK), "{p}");
        assert!(p.contains("(너를 부른 글: harkroom://message/q1"), "{p}");
        assert!(p.contains("<your-task>\n"), "{p}");
        assert!(p.contains("조각 Q1: 로그를 세어라\n</your-task>"), "{p}");
    };
    // 담당에 남이 섞였다(남에게 넘긴 위임).
    old(input(
        "me",
        serde_json::json!([{"handle": "harkroom", "outcome": "done"}, {"handle": "designer", "outcome": "done"}]),
        "harkroom",
        3,
    ));
    old(input(
        "me",
        serde_json::json!([{"handle": "designer", "outcome": "done"}]),
        "harkroom",
        3,
    ));
    // 앵커 글을 남이 썼다.
    old(input("u2", mine.clone(), "harkroom", 3));
    // 결말 항목이 비었다 · 내 handle 을 모른다.
    old(input("me", serde_json::json!([]), "harkroom", 3));
    old(input("me", mine.clone(), "", 3));
    // 결말 요약이 없는 턴(보통 부름).
    let mut plain = input("me", mine, "harkroom", 3);
    plain.as_object_mut().unwrap().remove("delegation");
    plain["unseenOwnAfterSeq"] = serde_json::json!(1);
    let p = run_case(&plain).prompt;
    assert!(!p.contains(SELF_PIECE_SETTLED_TASK), "{p}");
}
