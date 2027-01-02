use super::*;
use serde_json::json;

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("new-{n}")
    }
}

fn rec(harness: AgentHarness) -> SessionRecord {
    SessionRecord {
        workspace_dir: "/w".into(),
        session_id: Some("old".into()),
        harness,
        last_fed_seq: 10,
        turns_run: 3,
        claude_account: Some("a1".into()),
        claude_pool: Some(Some("p1".into())),
        unseen_own_after_seq: None,
        canceled_by: None,
        parked: Default::default(),
        asker: None,
        sandboxed: false,
    }
}

const AX: AccountAxis<'static> = AccountAxis {
    account: Some("a1"),
    pool: Some("p1"),
};

fn used(c: RecordChoice) -> SessionRecord {
    match c {
        RecordChoice::Use(r) => r,
        RecordChoice::NeedWorkspace => panic!("기록이 있어야 한다"),
    }
}

#[test]
fn no_record_needs_workspace() {
    assert_eq!(
        reconcile_record(None, AgentHarness::ClaudeCode, AX, &mut ids()),
        RecordChoice::NeedWorkspace
    );
    let r = fresh_record("/w".into(), AgentHarness::ClaudeCode, AX, &mut ids());
    assert_eq!(r.session_id.as_deref(), Some("new-1"));
    assert_eq!(r.claude_pool, Some(Some("p1".into())));
    let r = fresh_record("/w".into(), AgentHarness::Codex, AX, &mut ids());
    assert_eq!(r.session_id, None, "codex 는 첫 턴 뒤에 id 를 안다");
}

#[test]
fn same_axis_keeps_session() {
    let r = used(reconcile_record(
        Some(rec(AgentHarness::ClaudeCode)),
        AgentHarness::ClaudeCode,
        AX,
        &mut ids(),
    ));
    assert_eq!(r, rec(AgentHarness::ClaudeCode));
}

#[test]
fn harness_change_drops_conversation_keeps_workspace() {
    let r = used(reconcile_record(
        Some(rec(AgentHarness::Codex)),
        AgentHarness::ClaudeCode,
        AX,
        &mut ids(),
    ));
    assert_eq!(r.workspace_dir, "/w");
    assert_eq!(r.session_id.as_deref(), Some("new-1"));
    assert_eq!((r.last_fed_seq, r.turns_run), (0, 0));
}

#[test]
fn account_or_pool_change_drops_only_for_pooled_harness() {
    let other = AccountAxis {
        account: Some("a2"),
        pool: Some("p1"),
    };
    let r = used(reconcile_record(
        Some(rec(AgentHarness::ClaudeCode)),
        AgentHarness::ClaudeCode,
        other,
        &mut ids(),
    ));
    assert_eq!(r.turns_run, 0);
    assert_eq!(r.claude_account.as_deref(), Some("a2"));
    let other_pool = AccountAxis {
        account: Some("a1"),
        pool: Some("p2"),
    };
    let r = used(reconcile_record(
        Some(rec(AgentHarness::ClaudeCode)),
        AgentHarness::ClaudeCode,
        other_pool,
        &mut ids(),
    ));
    assert_eq!(r.turns_run, 0, "같은 이름이 다른 풀에 있을 수 있다");
    // 풀이 없는 하네스(omp — 등록부 `pool_turns` 거짓)는 계정 축이 바뀌어도 세션을 잇는다(2026-09-25 실측).
    let r = used(reconcile_record(
        Some(rec(AgentHarness::Omp)),
        AgentHarness::Omp,
        other,
        &mut ids(),
    ));
    assert_eq!(r.turns_run, 3);
    // H11c-2 C — opencode·kilo·pi 는 이제 자기 축으로 돌고 세션이 계정 홈 안이다(계정별 세션) → 계정·풀이 바뀌면 새 세션.
    // 켜기 전 기록(claude 축을 빌리던 때의 계정 칸)도 첫 풀 턴에 계정이 달라 새 세션이 된다(C 뒤 실물 확인 몫).
    for h in [AgentHarness::Opencode, AgentHarness::Kilo, AgentHarness::Pi] {
        let r = used(reconcile_record(Some(rec(h)), h, other, &mut ids()));
        assert_eq!(r.turns_run, 0, "{h:?}");
        assert_eq!(r.claude_account.as_deref(), Some("a2"), "{h:?}");
        assert_eq!(r.claude_pool, Some(Some("p1".into())), "{h:?}");
    }
}

#[test]
fn old_record_without_pool_is_filled_not_dropped() {
    let old = SessionRecord {
        claude_pool: None,
        ..rec(AgentHarness::ClaudeCode)
    };
    let other_pool = AccountAxis {
        account: Some("a1"),
        pool: Some("p9"),
    };
    let r = used(reconcile_record(
        Some(old),
        AgentHarness::ClaudeCode,
        other_pool,
        &mut ids(),
    ));
    assert_eq!(r.turns_run, 3);
    assert_eq!(r.claude_pool, Some(Some("p9".into())));
    // 풀이 없는 하네스(omp)는 채우지도 않는다.
    let old = SessionRecord {
        claude_pool: None,
        ..rec(AgentHarness::Omp)
    };
    let r = used(reconcile_record(
        Some(old),
        AgentHarness::Omp,
        AX,
        &mut ids(),
    ));
    assert_eq!(r.claude_pool, None);
}

fn m(id: &str, seq: u64) -> Value {
    json!({ "id": id, "seq": seq, "createdAt": format!("t{seq}") })
}

#[test]
fn merge_pages_reports_gap_and_dedupes() {
    let oldest = [m("a", 11), m("b", 12)];
    let latest = [m("y", 50), m("z", 51)];
    let (msgs, gap) = merge_thread_pages(&oldest, &latest, 10);
    assert_eq!(
        msgs.iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a", "b", "y", "z"]
    );
    assert_eq!(gap, Some(12));
    // 최신 페이지가 옛 페이지에 겹치면(최신에만 있는 글이 옛 끝보다 앞) 틈이 없다 — 정본과 같은 판정.
    let latest = [m("b", 12), m("c", 12)];
    let (msgs, gap) = merge_thread_pages(&oldest, &latest, 10);
    assert_eq!(msgs.len(), 3);
    assert_eq!(gap, None);
    // 최신 페이지가 옛 페이지에 다 들어 있으면 틈이 없다.
    let (_, gap) = merge_thread_pages(&oldest, &[m("b", 12)], 10);
    assert_eq!(gap, None);
    // 한쪽이 커서 뒤에 아무것도 없으면 틈을 말하지 않는다.
    let (_, gap) = merge_thread_pages(&[], &latest, 10);
    assert_eq!(gap, None);
}

#[test]
fn merge_pages_later_value_wins() {
    let oldest = [json!({ "id": "a", "seq": 11, "body": "old" })];
    let latest = [json!({ "id": "a", "seq": 11, "body": "edited" })];
    let (msgs, _) = merge_thread_pages(&oldest, &latest, 10);
    assert_eq!(msgs[0]["body"], "edited");
}

#[test]
fn fill_asked_rows_adds_missing_mention_and_bundle() {
    let thread = vec![m("x", 20), m("y", 30)];
    let mention = m("men", 40);
    let bundled = [m("b1", 5), m("y", 30)];
    let out = fill_asked_rows(thread.clone(), Some(&mention), &bundled, 10);
    assert_eq!(
        out.thread
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["b1", "x", "y", "men"]
    );
    assert_eq!(out.bundled_ids, ["b1", "y"]);
    assert_eq!(out.oldest_asked_at.as_deref(), Some("t5"));
    assert!(!out.asked_already_seen);
    let seen = fill_asked_rows(thread.clone(), Some(&m("men", 9)), &[], 10);
    assert!(seen.asked_already_seen, "앞 턴이 본 글만 처리 — 빈 턴 후보");
    let first = fill_asked_rows(thread.clone(), Some(&m("men", 9)), &[], 0);
    assert!(!first.asked_already_seen, "첫 턴은 본 것이 없다");
    let wake = fill_asked_rows(thread.clone(), None, &bundled, 10);
    assert_eq!(
        wake.thread, thread,
        "깨움·위임 결말은 부른 글을 채우지 않는다"
    );
    assert!(wake.bundled_ids.is_empty());
}

#[test]
fn choose_session_resume_and_fresh_wake() {
    let s = choose_turn_session(rec(AgentHarness::ClaudeCode), false, &mut ids());
    assert!(!s.fresh_wake && !s.is_first_turn);
    let s = choose_turn_session(rec(AgentHarness::ClaudeCode), true, &mut ids());
    assert!(s.fresh_wake && s.is_first_turn);
    assert_eq!(s.rec.session_id.as_deref(), Some("new-1"));
    assert_eq!(s.rec.turns_run, 0);
    assert_eq!(s.stored.session_id.as_deref(), Some("old"));
    // 이어받을 세션이 없으면 깨움도 평소 경로다.
    let none = SessionRecord {
        session_id: None,
        ..rec(AgentHarness::Codex)
    };
    let s = choose_turn_session(none, true, &mut ids());
    assert!(!s.fresh_wake && s.is_first_turn);
    let zero = SessionRecord {
        turns_run: 0,
        ..rec(AgentHarness::ClaudeCode)
    };
    assert!(choose_turn_session(zero, false, &mut ids()).is_first_turn);
}

#[test]
fn persist_fresh_wake_keeps_stored_and_marks_boundary() {
    let stored = SessionRecord {
        unseen_own_after_seq: Some(30),
        ..rec(AgentHarness::ClaudeCode)
    };
    let s = choose_turn_session(stored.clone(), true, &mut ids());
    let next = SessionRecord {
        last_fed_seq: 99,
        ..s.rec.clone()
    };
    let out = record_to_persist(&s, next.clone(), true, 50, None);
    assert_eq!(out.session_id.as_deref(), Some("old"));
    assert_eq!(out.last_fed_seq, 10, "깨움 세션은 커서를 전진시키지 않는다");
    assert_eq!(out.unseen_own_after_seq, Some(30), "더 이른 경계를 지킨다");
    let fresh = SessionRecord {
        unseen_own_after_seq: None,
        ..stored
    };
    let s = choose_turn_session(fresh, true, &mut ids());
    let out = record_to_persist(&s, next, false, 50, Some("jb"));
    assert_eq!(out.unseen_own_after_seq, Some(50));
    assert_eq!(out.canceled_by.as_deref(), Some("jb"));
}

#[test]
fn persist_normal_turn_clears_marks_when_advanced() {
    let base = SessionRecord {
        unseen_own_after_seq: Some(5),
        canceled_by: Some("jb".into()),
        ..rec(AgentHarness::ClaudeCode)
    };
    let s = choose_turn_session(base.clone(), false, &mut ids());
    let out = record_to_persist(&s, base.clone(), true, 0, None);
    assert_eq!((out.unseen_own_after_seq, out.canceled_by), (None, None));
    let out = record_to_persist(&s, base.clone(), false, 0, None);
    assert_eq!(
        out.unseen_own_after_seq,
        Some(5),
        "보여 주지 않았으면 지우지 않는다"
    );
    assert_eq!(out.canceled_by.as_deref(), Some("jb"));
    let out = record_to_persist(&s, base, true, 0, Some("op2"));
    assert_eq!(out.canceled_by.as_deref(), Some("op2"));
    assert_eq!(out.unseen_own_after_seq, None);
}

#[test]
fn start_seq_is_thread_end() {
    assert_eq!(turn_start_seq(&[m("a", 3), m("b", 9), m("c", 4)]), 9);
    assert_eq!(turn_start_seq(&[]), 0);
}

/// H0 D6′: 하네스가 바뀌면 늘 새 세션 — 돌아와도 옛 하네스 세션(id·커서·횟수)을 잇지 않는다. 작업 폴더는 하나다.
#[test]
fn harness_switch_always_starts_fresh_session() {
    let mut new_id = ids();
    let to_codex = used(reconcile_record(
        Some(rec(AgentHarness::ClaudeCode)),
        AgentHarness::Codex,
        AX,
        &mut new_id,
    ));
    assert_eq!(to_codex.harness, AgentHarness::Codex);
    assert_eq!(to_codex.session_id, None, "codex 는 첫 턴 뒤에 id 를 안다");
    assert_eq!((to_codex.last_fed_seq, to_codex.turns_run), (0, 0));
    assert_eq!(to_codex.workspace_dir, "/w");
    assert!(
        to_codex.parked.is_empty(),
        "이을 일이 없으니 세션을 넣어 두지 않는다"
    );
    // codex 가 한 턴 돈 뒤 claude-code 로 돌아온다 — 옛 claude 세션("old")을 잇지 않고 새로.
    let ran = SessionRecord {
        session_id: Some("cx".into()),
        last_fed_seq: 20,
        turns_run: 1,
        ..to_codex
    };
    let back = used(reconcile_record(
        Some(ran),
        AgentHarness::ClaudeCode,
        AX,
        &mut new_id,
    ));
    assert_eq!(back.session_id.as_deref(), Some("new-1"));
    assert_eq!((back.last_fed_seq, back.turns_run), (0, 0));
    assert_eq!(back.workspace_dir, "/w");
    assert!(back.parked.is_empty());
}

/// H0 D6′: X5c 시절 디스크에 남은 parked 칸이 있어도 이어받지 않고 비운다(업데이트 뒤 첫 넘김).
#[test]
fn legacy_parked_session_is_not_resumed() {
    let mut r = rec(AgentHarness::Codex);
    r.parked.insert(
        "claude-code".into(),
        crate::session_store::ParkedSession {
            session_id: Some("cc".into()),
            last_fed_seq: 5,
            turns_run: 2,
            claude_account: Some("a1".into()),
            claude_pool: Some(Some("p1".into())),
        },
    );
    let got = used(reconcile_record(
        Some(r),
        AgentHarness::ClaudeCode,
        AX,
        &mut ids(),
    ));
    assert_eq!(got.session_id.as_deref(), Some("new-1"));
    assert_eq!((got.last_fed_seq, got.turns_run), (0, 0));
    assert!(got.parked.is_empty());
}

#[test]
fn codex_account_switch_keeps_session_and_moves_axis() {
    // C1b — codex 계정 홈들은 세션 폴더 하나를 같이 쓴다: 계정을 넘겨도 대화를 잇고 기록의 계정·풀만 옮긴다.
    let other = AccountAxis {
        account: Some("a2"),
        pool: Some("p2"),
    };
    let r = used(reconcile_record(
        Some(rec(AgentHarness::Codex)),
        AgentHarness::Codex,
        other,
        &mut ids(),
    ));
    assert_eq!(r.session_id.as_deref(), Some("old"));
    assert_eq!((r.last_fed_seq, r.turns_run), (10, 3));
    assert_eq!(r.claude_account.as_deref(), Some("a2"));
    assert_eq!(r.claude_pool, Some(Some("p2".into())));
}

#[test]
fn codex_without_pools_keeps_old_record() {
    // 풀 설정이 없으면 축은 `[None]` — 계정 칸이 없던 옛 codex 기록은 세션을 그대로 잇는다.
    let old = SessionRecord {
        claude_account: None,
        claude_pool: None,
        ..rec(AgentHarness::Codex)
    };
    let none = AccountAxis {
        account: None,
        pool: None,
    };
    let r = used(reconcile_record(
        Some(old.clone()),
        AgentHarness::Codex,
        none,
        &mut ids(),
    ));
    assert_eq!(r.session_id.as_deref(), Some("old"));
    assert_eq!((r.last_fed_seq, r.turns_run), (10, 3));
    assert_eq!(r.claude_account, None);
    assert_eq!(r.claude_pool, Some(None));
}

#[test]
fn adopt_materialized_session_resumes_first_turn_record_with_file() {
    // 대화형 턴이 남긴 「첫 턴」 기록 + 멘션 턴이 만든 세션 파일 → 이어받기로 고친다(충돌 재현: 12-11).
    let mut r = SessionRecord {
        turns_run: 0,
        ..rec(AgentHarness::ClaudeCode)
    };
    assert!(!resumable(&r));
    let mut asked = None;
    assert!(adopt_materialized_session(&mut r, |h, id| {
        asked = Some((h, id.to_string()));
        true
    }));
    assert_eq!(asked, Some((AgentHarness::ClaudeCode, "old".to_string())));
    assert_eq!(r.turns_run, 1);
    assert!(resumable(&r));
    // 다음 턴은 새 세션이 아니라 이어받기다.
    let s = choose_turn_session(r, false, &mut ids());
    assert!(!s.is_first_turn);
    assert_eq!(s.rec.session_id.as_deref(), Some("old"));
}

#[test]
fn adopt_materialized_session_leaves_other_records() {
    // 파일이 없으면 그대로(같은 id 로 첫 턴을 다시 시도한다).
    let mut r = SessionRecord {
        turns_run: 0,
        ..rec(AgentHarness::ClaudeCode)
    };
    assert!(!adopt_materialized_session(&mut r, |_, _| false));
    assert_eq!(r.turns_run, 0);
    // 이미 이어받는 기록은 묻지도 않는다.
    let mut r = rec(AgentHarness::ClaudeCode);
    assert!(!adopt_materialized_session(&mut r, |_, _| panic!(
        "묻지 않는다"
    )));
    assert_eq!(r.turns_run, 3);
    // id 가 없으면(codex 발견 전) 묻지 않는다.
    let mut r = SessionRecord {
        turns_run: 0,
        session_id: None,
        ..rec(AgentHarness::Codex)
    };
    assert!(!adopt_materialized_session(&mut r, |_, _| panic!(
        "묻지 않는다"
    )));
}

/// 시킨 사람이 바뀌면 앞 대화를 잇지 않고 작업 폴더만 잇는다. 서버가 가르지 않으면 그대로다.
#[test]
fn another_asker_starts_a_new_session() {
    let old = SessionRecord {
        turns_run: 3,
        last_fed_seq: 9,
        asker: Some("owner".into()),
        ..rec(AgentHarness::ClaudeCode)
    };
    let sep = |r: &SessionRecord, a: Option<&str>| separate_asker(r.clone(), a, AX, &mut ids());
    assert_eq!(sep(&old, None), old);
    assert_eq!(sep(&old, Some("owner")), old);
    let b = sep(&old, Some("u-2"));
    assert_ne!(b.session_id, old.session_id);
    assert_eq!((b.turns_run, b.last_fed_seq), (0, 0));
    assert_eq!(b.workspace_dir, old.workspace_dir);
    assert_eq!(b.asker.as_deref(), Some("u-2"));
    let unmarked = SessionRecord { asker: None, ..old };
    assert_ne!(
        sep(&unmarked, Some("owner")).session_id,
        unmarked.session_id
    );
}

/// 샌드박스 없이 시작한 grok 세션은 이어 열 수 없다 — 새 세션으로 열고, 그 뒤로는 잇는다. 다른 하네스는 그대로 잇는다.
#[test]
fn a_grok_session_started_without_the_sandbox_starts_over_once() {
    let mut old = fresh_record("/w".into(), AgentHarness::Grok, AX, &mut ids());
    assert!(old.sandboxed);
    old.session_id = Some("old".into());
    (old.turns_run, old.last_fed_seq) = (3, 40);
    let kept = |r: SessionRecord| {
        let h = r.harness;
        used(reconcile_record(Some(r), h, AX, &mut ids()))
    };
    assert_eq!(kept(old.clone()), old);

    // 옛 기록에는 칸이 없다.
    let mut text = serde_json::to_value(&old).unwrap();
    text.as_object_mut().unwrap().remove("sandboxed");
    let before = crate::session_store::parse_record(&text).unwrap();
    let mut new = kept(before);
    assert_ne!(new.session_id, old.session_id);
    assert_eq!((new.turns_run, new.last_fed_seq), (0, 0));
    assert_eq!(new.workspace_dir, "/w");
    assert!(choose_turn_session(new.clone(), false, &mut ids()).is_first_turn);
    new.turns_run = 1;
    let again = crate::session_store::parse_record(&serde_json::to_value(&new).unwrap()).unwrap();
    assert_eq!(kept(again), new);

    let claude = rec(AgentHarness::ClaudeCode);
    assert!(!claude.sandboxed);
    assert_eq!(kept(claude.clone()).session_id, claude.session_id);
}
