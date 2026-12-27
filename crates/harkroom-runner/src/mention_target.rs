//! 정본 `mentionScheduler.ts::runOne` 머리의 `MentionTarget` 만들기(B4-1b-2b-2b).
//!
//! inbox 대표 줄(entry)·멘션 글(row)·묶인 앞 글에서 멘션 턴이 받을 대상을 접는다. 사유(`reason`)마다 실리는 칸이
//! 다르고, **사유와 짝인 칸은 사유가 맞을 때만** 싣는다(팀 명단·위임 결말·넘겨받은 일 — 서버가 그 사이 지워
//! 맥락 없이 사유만 줄 수 있고, 빈 블록을 그리면 「없음」을 사실처럼 알리는 셈이다).
//!
//! 팀·위임 같은 하위 꼴은 받는 쪽(B4-2 멘션 턴 본체)이 읽으므로 여기서는 서버 줄 그대로(`Value`) 넘긴다.
//! 펜싱 신호는 [`crate::mention_admit::Launch`] 의 임대가 들고 있어 여기 칸이 없다.

use serde_json::Value;

use crate::mention_scheduler::{
    AskAnsweredWake, WakeReportTo, WakeTarget, ask_answered_wake, ask_closed_note, wake_target,
};

/// 델타 대신 실리는 깨움 사유(정본 `MentionTarget['wake']` — 세 사유가 같은 자리를 쓴다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetWake {
    /// 자기가 걸어 둔 예약(`reason: wake`). 이 턴은 큰 세션을 이어받지 않는다(`scheduledWake`).
    Scheduled(WakeTarget),
    /// 카드에 답이 왔다(`ask_answered`).
    AskAnswered(AskAnsweredWake),
    /// 카드가 답 없이 닫혔다(`ask_closed`).
    AskClosed(&'static str),
    /// 사람이 내가 그린 그림 버튼을 눌렀다(`ui_action`, R5). 서버가 세운 누름 줄의 `meta.uiAction` 을 데이터로만 싣는다.
    UiAction(UiActionWake),
}

/// 그림 버튼 누름(R5) — 누름 줄(`kind = 'system'`, `meta.uiAction`)에서 꺼낸 것. 라벨·값은 서버가 저장된 그림에서 다시 꺼낸
/// 값이지만 **에이전트가 쓴 글자**라 지시로 읽지 않게 JSON 한 줄(`<`·`>` escape)로만 넘긴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiActionWake {
    /// 누른 사람(줄 글쓴이) 계정 id.
    pub by: Option<String>,
    /// `{messageId, componentId, label, value}` JSON 한 줄. 체크 목록 알림이면 `{messageId, componentId, total}`.
    pub data: String,
    /// 체크 목록(`Checklist`, `notify = all_done`)이 다 찼다는 알림 줄(`meta.uiCheck`)이다 — 누름이 아니다.
    pub all_done: bool,
}

/// 누름 줄 → [`UiActionWake`]. 줄이 누름 꼴이 아니면(`meta.uiAction` 없음) `None` — 그때는 보통 멘션처럼 뜬다.
pub fn ui_action_wake(mention: &Value) -> Option<UiActionWake> {
    let by = || {
        mention
            .get("authorId")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let meta = mention.get("meta")?;
    // 체크 목록 알림 줄 — 라벨은 줄에 없다. 항목별 상태는 `message.read` 의 `uiState`(계정 id 만)로 읽는다.
    if let Some(uc) = meta.get("uiCheck").and_then(Value::as_object) {
        let pick = |k: &str| uc.get(k).and_then(Value::as_str).unwrap_or_default();
        let data = serde_json::json!({
            "messageId": pick("messageId"),
            "componentId": pick("componentId"),
            "total": uc.get("total").and_then(Value::as_u64).unwrap_or(0),
        })
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
        return Some(UiActionWake {
            by: by(),
            data,
            all_done: true,
        });
    }
    let ua = meta.get("uiAction")?.as_object()?;
    let pick = |k: &str| ua.get(k).and_then(Value::as_str).unwrap_or_default();
    let mut data = serde_json::json!({
        "messageId": pick("messageId"),
        "componentId": pick("componentId"),
        "label": pick("label"),
        "value": pick("value"),
    });
    // 카탈로그 v10: 입력칸 값(`values`) — 서버가 저장된 그림의 입력 제약으로 다시 검사한 것만 실린다.
    if let Some(values) = ua.get("values").filter(|v| v.is_object()) {
        data["values"] = values.clone();
    }
    let data = data
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    Some(UiActionWake {
        by: by(),
        data,
        all_done: false,
    })
}

/// 정본 `MentionTarget`.
#[derive(Debug, Clone, PartialEq)]
pub struct MentionTarget {
    pub channel_id: String,
    pub thread_root_id: String,
    pub mention_id: String,
    pub mention_row: Value,
    /// 묶여 함께 처리할 앞 글(오래된 순). 비었으면 혼자 뜬 턴.
    pub bundled_rows: Vec<Value>,
    pub wake: Option<TargetWake>,
    pub canceled_wakes: Vec<Value>,
    pub started_in: Option<Value>,
    pub team: Option<Value>,
    pub delegation: Option<Value>,
    /// 닫힌 위임의 후속 보고 — 멘션 글이 그 보고다.
    pub delegation_followup: Option<Value>,
    /// 넘긴 일의 진행/결과 — 멘션 글은 담당의 글이다.
    pub delegation_update: Option<Value>,
    pub delegations: Vec<Value>,
    pub delegated_by: Option<Value>,
    /// 수정으로 생긴 부름 — 고친 뒤의 본문을 델타와 무관하게 싣는다.
    pub edited_mention: Option<Value>,
    /// 정리 회차 글(inbox `bg_round`)이면 그 회차 — 글의 `meta.bgRound`(서버 마이그 233). 이 턴은 지시문·프롬프트·권한을
    /// 회차 것으로 갈아 끼운다([`crate::bg_executor::bg_round_prompt`]).
    pub bg_round: Option<crate::bg_executor::BgJob>,
    /// P2a C — 서버가 이 턴에 정한 작업(턴 키 `채널/뿌리#작업` 의 작업). 꺼짐·못 정함이면 `None`(스레드 전체).
    pub work_id: Option<String>,
    /// 이 부름을 시킨 사람(대표 줄의 `principalAccountId`). `None` 은 「모름」 — 소유자로 읽지 않는다. 아직 읽는 판정이 없다.
    pub principal_account_id: Option<String>,
    /// 이 스레드가 소유자 아닌 사람에게 불린 적이 있는가(`threadCalledByOthers`). `None` 은 「모름」(칸을 모르는 옛 서버 포함).
    pub thread_called_by_others: Option<bool>,
    /// 서버가 이 턴에 기억을 싣지 말라고 했다(`memoryWithheld`). 칸이 없으면 싣는다. 판정은 서버가 한다.
    pub memory_withheld: bool,
    /// 턴 맥락을 시킨 사람별로 가를 때 이 턴이 누구 쪽인가(`contextAsker` — `owner`·`unknown`·계정 id·`unread`). 칸이 없으면
    /// 예전 그대로다. 판정은 서버가 한다.
    pub context_asker: Option<String>,
}

impl MentionTarget {
    /// 서버가 가른 문서만 실어야 하는 턴인가 — 소유자 아닌 사람의 일이면 로컬 조립을 쓰지 않고, 서버 문서를 못 받으면 띄우지 않는다.
    pub fn context_required(&self) -> bool {
        self.context_asker
            .as_deref()
            .is_some_and(|a| a != "owner" && a != "unknown")
    }
}

/// 정리 회차 글의 inbox 사유.
pub const BG_ROUND_REASON: &str = "bg_round";

/// 사유는 `bg_round` 인데 글에서 회차를 읽지 못한다(서버 결함·판 어긋남) — 이 entry 는 **턴으로 띄우지 않는다**.
/// 띄우면 회차 지시문·읽기 전용 대신 에이전트 지시문·정의 권한의 보통 턴(사람 없는 턴)이 된다. admit 이 읽음 처리만 한다.
pub fn is_broken_bg_round(entry: &Value, mention: &Value) -> bool {
    str_of(entry, "reason") == BG_ROUND_REASON && bg_round_of(mention).is_none()
}

/// 회차 글의 `meta.bgRound` → 회차. 꼴이 다르면(회차 id·종류 없음) 없음 — 그 entry 는 admit 이 띄우지 않는다
/// ([`is_broken_bg_round`]).
pub fn bg_round_of(mention: &Value) -> Option<crate::bg_executor::BgJob> {
    let r = mention.get("meta")?.get("bgRound")?;
    Some(crate::bg_executor::BgJob {
        id: r.get("jobId")?.as_str()?.to_string(),
        kind: r.get("kind")?.as_str()?.to_string(),
        day: r
            .get("day")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        input: r
            .get("input")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    })
}

impl MentionTarget {
    /// P2a C — 턴 키에 붙은 작업을 싣는다(작업 없는 키면 그대로 `None`).
    #[must_use]
    pub fn with_turn_key(mut self, turn_key: &str) -> Self {
        self.work_id = crate::mention_ledger::work_of_turn_key(turn_key).map(str::to_owned);
        self
    }

    /// `scheduledWake` — 예약 깨움일 때만 참(선택 답은 앞 대화가 필요하다).
    pub fn scheduled_wake(&self) -> bool {
        matches!(self.wake, Some(TargetWake::Scheduled(_)))
    }

    /// 부름 결말(`delegation_done`·`call_done`)로 깬 턴의 보고처 — 결말 요약의 `reportTo` 가 있고 그 스레드가 **이 앵커와 다를
    /// 때만**(같은 스레드면 이 턴의 답이 곧 보고다). 부름 재설계 P3 의 안전줄·「보고하기로 했다」 줄이 읽는다.
    pub fn call_report_to(&self) -> Option<WakeReportTo> {
        let (channel_id, thread_root_id) = call_report_to_of(self.delegation.as_ref()?)?;
        (thread_root_id != self.thread_root_id).then(|| WakeReportTo {
            channel_id: channel_id.to_string(),
            thread_root_id: thread_root_id.to_string(),
        })
    }
}

fn present(v: Option<&Value>) -> Option<Value> {
    v.filter(|v| !v.is_null()).cloned()
}

fn nonempty_array(v: Option<&Value>) -> Vec<Value> {
    v.and_then(Value::as_array).cloned().unwrap_or_default()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// 정본 runOne 의 `target` 조립. `entry` 는 inbox 대표 줄, `mention` 은 그 멘션 글, `anchor` 는 스레드 앵커.
pub fn build_mention_target(
    entry: &Value,
    mention: &Value,
    anchor: &str,
    bundled: &[Value],
) -> MentionTarget {
    let reason = legacy_reason(str_of(entry, "reason"));
    let meta = mention.get("meta").filter(|m| !m.is_null());
    let wake = match reason {
        "wake" => Some(TargetWake::Scheduled(wake_target(mention))),
        "ask_answered" => Some(TargetWake::AskAnswered(ask_answered_wake(
            str_of(mention, "id"),
            meta,
        ))),
        "ask_closed" => Some(TargetWake::AskClosed(ask_closed_note(meta))),
        "ui_action" => ui_action_wake(mention).map(TargetWake::UiAction),
        _ => None,
    };
    let when = |want: &str, key: &str| {
        if reason == want {
            present(entry.get(key))
        } else {
            None
        }
    };
    MentionTarget {
        channel_id: str_of(mention, "channelId").to_string(),
        thread_root_id: anchor.to_string(),
        mention_id: str_of(mention, "id").to_string(),
        mention_row: mention.clone(),
        bundled_rows: bundled.to_vec(),
        wake,
        canceled_wakes: nonempty_array(entry.get("canceledWakes")),
        started_in: present(entry.get("startedIn")),
        team: when("team_mention", "team"),
        delegation: when("delegation_done", "delegation"),
        delegation_followup: (reason == "delegation_followup").then(|| mention.clone()),
        delegation_update: (reason == "delegation_update").then(|| mention.clone()),
        delegations: nonempty_array(entry.get("delegations")),
        delegated_by: when("team_delegated", "delegatedBy"),
        edited_mention: entry
            .get("viaEdit")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            .then(|| mention.clone()),
        bg_round: (reason == BG_ROUND_REASON)
            .then(|| bg_round_of(mention))
            .flatten(),
        work_id: None,
        principal_account_id: entry
            .get("principalAccountId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        thread_called_by_others: entry.get("threadCalledByOthers").and_then(Value::as_bool),
        memory_withheld: entry.get("memoryWithheld").and_then(Value::as_bool) == Some(true),
        context_asker: entry
            .get("contextAsker")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    }
}

/// 부름 재설계(agent.call 하나로)의 새 inbox 사유를 옛 이름으로 접는다 — 서버가 새 이름을 쓰기 전에 러너가 둘 다 받게(P2).
/// `call_received`=`team_delegated` · `call_done`=`delegation_done` · `call_update`=`delegation_update` ·
/// `call_followup`=`delegation_followup`. 그 밖의 사유는 그대로.
pub fn legacy_reason(reason: &str) -> &str {
    match reason {
        "call_received" => "team_delegated",
        "call_done" => "delegation_done",
        "call_update" => "delegation_update",
        "call_followup" => "delegation_followup",
        other => other,
    }
}

/// 부름 결말 요약(`InboxDelegationSummary`)의 부름 id — 새 이름 `callId` 가 있으면 그것, 없으면 옛 `delegationId`·`id`.
pub fn call_id_of(summary: &Value) -> Option<&str> {
    ["callId", "delegationId", "id"].iter().find_map(|k| {
        summary
            .get(*k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    })
}

/// 부름 결말 요약의 보고처(`reportTo: {channelId, threadRootId}`) — 둘 다 있어야 `Some`. 쓰임은 [`MentionTarget::call_report_to`].
pub fn call_report_to_of(summary: &Value) -> Option<(&str, &str)> {
    let r = summary.get("reportTo")?;
    let ch = r
        .get("channelId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let root = r
        .get("threadRootId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    Some((ch, root))
}

#[cfg(test)]
#[path = "mention_target_tests.rs"]
mod tests;
