//! s121 P3 — 프롬프트 덤프(`harkroom-runner dump-prompt`). 턴 프롬프트를 **조립만** 하고 하네스는 띄우지 않는다.
//!
//! 입력은 미리 떠 둔 묶음 JSON 하나다(`message.read` 글·`turn.context` 답·지시문 재료). 네트워크·오퍼레이터 링크·상태 폴더를
//! 쓰지 않는다 — 원본 스레드에 아무것도 남지 않는다. 조립은 진짜 턴과 **같은 함수**를 부른다: 턴 본문 [`build_turn_prompt`],
//! 앞머리 [`attach_head`](턴 준비 `MentionParts::prepare` 도 이것을 쓴다), 지시문 [`build_system_prompt`], 하네스별 앞붙임
//! [`prefix_system_prompt`].
//!
//! 새 세션 첫 턴 기준이다: 계획판·메모는 서버 문서 층 전문, 커서는 0. 덤프가 재현하지 않는 것(기억 recall·목록 줄, 계획 단계
//! 펼치기, 하네스 메모리 알림, 이어받은 세션의 「바뀐 판」 알림, 위임·깨움 칸)은 묶음에 없으므로 싣지 않는다.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::adapter::AgentHarness;
use crate::memory_cache::MemoryRead;
use crate::memory_pin::MemoryContext;
use crate::prompt_system::{SystemPromptOpts, build_system_prompt};
use crate::prompt_turn::{TurnClock, TurnPromptInput, build_turn_prompt};
use crate::turn_parts::prefix_system_prompt;

/// 앞머리 붙이기 — 기억 줄 뒤에 층 묶음을 빈 줄로 이어 턴 본문 앞에 둔다(정본 차례: 기억 → 장부·사람 말 → 계획판 → 부모 계획 →
/// 단계 펼치기 → 메모 → 작업 사실 → 하네스 메모리 알림). 빈 묶음은 건너뛴다.
pub fn attach_head(memory_lines: &[String], groups: &[&[String]], prompt: &str) -> String {
    let mut head: Vec<String> = memory_lines.to_vec();
    for lines in groups {
        if !lines.is_empty() {
            head.push(String::new());
            head.extend(lines.iter().cloned());
        }
    }
    if head.is_empty() {
        return prompt.to_owned();
    }
    format!("{}\n\n{prompt}", head.join("\n").trim_start_matches('\n'))
}

/// 덤프 입력 묶음.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpBundle {
    pub me_id: String,
    pub handle: String,
    pub channel_id: String,
    pub channel_name: String,
    pub thread_root_id: String,
    /// 이 턴을 부른 글 id(없으면 「너를 부른 글」 표지 없이).
    #[serde(default)]
    pub mention_id: Option<String>,
    #[serde(default)]
    pub handles: HashMap<String, String>,
    /// `message.read` 의 `messages` 그대로(이 스레드 글).
    pub messages: Vec<Value>,
    /// `turn.context` 답 그대로(`{doc, layers}`). 없으면 서버 층 없이.
    #[serde(default)]
    pub turn_context: Option<Value>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub guide: String,
    /// 기억 core 본문(없으면 기억 절은 「못 읽음」).
    #[serde(default)]
    pub memory_core: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub turn_budget_ms: Option<u64>,
    /// 「지금 시각」 — 없으면 그 줄을 뺀다.
    #[serde(default)]
    pub now_ms: Option<i64>,
    #[serde(default)]
    pub time_zone: Option<String>,
    #[serde(default)]
    pub utc_offset_minutes: Option<i32>,
}

/// 덤프 결과 — 지시문·턴 프롬프트(앞머리 포함)·하네스가 실제로 받는 첫 입력.
#[derive(Debug, PartialEq, Eq)]
pub struct Dumped {
    pub system: String,
    pub turn: String,
    pub harness_input: String,
    /// 서버 문서에서 실은 층 이름(차례대로).
    pub layers: Vec<String>,
}

/// 묶음 → 프롬프트(순수 함수).
pub fn dump(b: &DumpBundle, harness: AgentHarness) -> Dumped {
    let layers = b
        .turn_context
        .as_ref()
        .and_then(crate::mcp::split_turn_context)
        .unwrap_or_default();
    let layer = |name: &str| -> Vec<String> {
        layers
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.text.split('\n').map(str::to_owned).collect())
            .unwrap_or_default()
    };
    // 장부 층은 사람 말 층 바로 앞(턴 준비와 같은 묶음).
    let mut human = crate::mcp::thread_decisions_lines(&layers);
    let words = layer("human-words");
    if !words.is_empty() {
        if !human.is_empty() {
            human.push(String::new());
        }
        human.extend(words);
    }
    // 요지판 층은 사람 말 층 바로 뒤(턴 준비와 같은 묶음).
    let board = crate::mcp::thread_facts_lines(&layers);
    if !board.is_empty() {
        if !human.is_empty() {
            human.push(String::new());
        }
        human.extend(board);
    }
    let plan = layer("thread-plan");
    let parent = crate::mcp::parent_plan_lines(&layers);
    let note = layer("thread-note");
    let facts = crate::mcp::work_facts_lines(&layers);

    let mention = b.mention_id.as_deref().and_then(|id| {
        b.messages
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(id))
    });
    let fed = crate::turn_prep::fill_asked_rows(b.messages.clone(), mention, &[], 0);
    let now = b.now_ms.map(|now_ms| TurnClock {
        now_ms,
        time_zone: b.time_zone.clone().unwrap_or_else(|| "UTC".into()),
        utc_offset_minutes: b.utc_offset_minutes.unwrap_or(0),
    });
    let body = build_turn_prompt(&TurnPromptInput {
        messages: &fed.thread,
        last_fed_seq: 0,
        me_id: &b.me_id,
        handles: &b.handles,
        channel_id: &b.channel_id,
        thread_root_id: Some(&b.thread_root_id),
        now,
        wake: None,
        watch_origin: None,
        canceled_wakes: None,
        started_in: None,
        team: None,
        delegation: None,
        delegation_followup: None,
        delegation_update: None,
        delegations: None,
        delegated_by: None,
        edited_mention: None,
        fresh_wake: false,
        unseen_own_after_seq: None,
        bundled_ids: None,
        mention_id: b.mention_id.as_deref(),
        gap_after_seq: None,
        after_cancel_by: None,
        quiet_window: crate::turn_prepare::quiet_recent_window(),
        lane_slots: crate::turn_prepare::lane_recent_window(),
    });
    let turn = attach_head(&[], &[&human, &plan, &parent, &note, &facts], &body.prompt);

    let memory = match &b.memory_core {
        Some(core) => MemoryContext::Read(MemoryRead {
            core: Some(core.clone()),
            descriptions: Some(BTreeMap::new()),
            kinds: Some(BTreeMap::new()),
            ..MemoryRead::default()
        }),
        None => MemoryContext::Unavailable,
    };
    let system = build_system_prompt(&SystemPromptOpts {
        handle: &b.handle,
        channel_name: &b.channel_name,
        instructions: &b.instructions,
        guide: &b.guide,
        memory: &memory,
        turn_budget_ms: b.turn_budget_ms,
        merge: None,
        permissions: None,
        api: None,
        secret_create: false,
        lane_model: None,
        mcp_left_out: &[],
        read_only: b.read_only,
    });
    let harness_input = prefix_system_prompt(harness, &system, &turn);
    Dumped {
        system,
        turn,
        harness_input,
        layers: layers.into_iter().map(|l| l.name).collect(),
    }
}

/// `dump-prompt --input <묶음.json> --harness <이름> --out <폴더>` — 세 파일을 쓰고 한 줄 요약을 돌려준다.
pub fn run_cli(args: &[String]) -> Result<String, String> {
    let mut input = None;
    let mut harness = None;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{a} 뒤에 값이 없다"));
        match a.as_str() {
            "--input" => input = Some(val()?),
            "--harness" => harness = Some(val()?),
            "--out" => out = Some(val()?),
            other => return Err(format!("모르는 인자: {other}")),
        }
    }
    const USAGE: &str = "쓰는 법: harkroom-runner dump-prompt --input <묶음.json> --harness <claude-code|codex|…> --out <폴더>";
    let (input, harness, out) = match (input, harness, out) {
        (Some(i), Some(h), Some(o)) => (i, h, o),
        _ => return Err(USAGE.into()),
    };
    let h = AgentHarness::parse(&harness).ok_or(format!("모르는 하네스: {harness}"))?;
    let raw = std::fs::read_to_string(&input).map_err(|e| format!("{input}: {e}"))?;
    let bundle: DumpBundle = serde_json::from_str(&raw).map_err(|e| format!("묶음 모양: {e}"))?;
    let d = dump(&bundle, h);
    let dir = Path::new(&out);
    std::fs::create_dir_all(dir).map_err(|e| format!("{out}: {e}"))?;
    for (name, text) in [
        ("system.md", &d.system),
        ("turn.md", &d.turn),
        ("harness-input.md", &d.harness_input),
    ] {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))?;
    }
    let prefixed = d.harness_input != d.turn;
    Ok(format!(
        "{harness}: system {}자 · turn {}자 · harness-input {}자(지시문 앞붙임 {}) · 서버 층 [{}]",
        d.system.chars().count(),
        d.turn.chars().count(),
        d.harness_input.chars().count(),
        if prefixed {
            "예"
        } else {
            "아니오 — 지시문 파일로"
        },
        d.layers.join(", ")
    ))
}

#[cfg(test)]
#[path = "prompt_dump_tests.rs"]
mod tests;
