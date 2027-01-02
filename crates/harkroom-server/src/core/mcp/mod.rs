//! C4a 뼈대 — MCP(`POST /mcp`, TS `mcp/mcpPlugin.ts`)를 Rust 코어로 옮기는 자리. 라우트는 [`route`] (C4a-1: 게이트·한도 뒤 전부 TS 로 투명 전달).
//!
//! TS 쪽 사실(옮길 때 지킬 계약):
//! - 전송은 streamable HTTP **무상태**다(`sessionIdGenerator: undefined`, mcpPlugin.ts `registerMcp`). 요청마다 서버·전송을 새로 만들고
//!   `mcp-session-id` 를 주지도 받지도 않는다 → 한 JSON-RPC 요청 단위로 Rust/TS 를 갈라 보낼 수 있다.
//! - 인가는 전역 auth 훅(`auth/plugin.ts`)이 세운 `req.account` 가 `kind = 'agent'` 일 때만(에이전트 PAT · 오퍼레이터 토큰 +
//!   `X-Harkroom-Agent` 배정). 아니면 401/403 `{ error: { code: 'agent_only' } }`.
//! - 도구의 실패는 JSON-RPC 오류가 아니라 **성공 결과** `content[0].text = {"error":{code,message}}` 다([`tool_error`]).
//! - 모든 도구를 감싸는 층: 비밀 본문 거절(leakGuard) · 백그라운드 회차 허용 목록(`BG_ALLOWED_TOOLS`) · 쓰기 출처 ·
//!   presence mark(요청마다). Rust 가 도구를 받으려면 이 넷을 같이 가져야 한다.
pub mod artifact_publish;
pub mod artifact_write;
pub mod attachment_fetch;
pub mod automation_propose;
pub mod automation_run;
pub mod bg_claim;
pub mod bg_complete;
pub mod bg_write;
pub mod db_retry;
pub mod delegate_gate;
pub mod device_list;
pub mod disposal;
pub mod grant_delegate;
pub mod grant_writes;
pub mod harness_pass_ask;
pub mod image_downscale;
pub mod inbox_poll;
pub mod lifecycle;
pub mod mem_audit;
pub mod mem_body;
pub mod mem_recall;
pub mod mem_writes;
pub mod message_ask;
pub mod model_options;
pub mod msg_post;
pub mod note;
pub mod objective;
pub(crate) mod one_card;
pub mod operator_only;
pub mod permission_request;
pub mod permission_scope;
pub mod piece_verdict;
pub mod plan_auto;
pub mod plan_close;
pub mod plan_input;
pub mod plan_read;
pub mod plan_write;
pub mod pr_watch;
pub mod reads2;
pub mod reads3;
pub mod reads4;
pub mod respond;
pub mod route;
pub mod search;
pub mod settings;
pub mod skill_propose;
pub mod switch_change;
pub mod switch_trial;
pub mod thread_chain;
pub mod thread_decision;
pub mod thread_fact;
pub mod thread_title;
pub mod tools;
pub mod ts_down;
pub mod turn_cancel;
pub mod turn_context;
pub mod turn_credential;
pub mod turn_wake;
pub mod workitem;
pub mod writes;
pub mod zod_gate;

use serde_json::{Value, json};

/// 도구가 무엇을 하는가 — 갈라 보낼 때 Rust 가 받을 수 있는지의 첫 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// 순수 읽기(DB 를 바꾸지 않는다).
    Read,
    /// 읽기처럼 보이나 부수효과가 있다(읽음 표시·호출 셈·리스 등).
    ReadSide,
    Write,
    /// 서버가 아니라 오퍼레이터가 답한다(`operatorOnly`).
    Operator,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub name: &'static str,
    pub access: Access,
    /// 지금 코어 모듈(msg_list·channels·audience·auth)로 답할 수 있는 후보.
    pub core_candidate: bool,
}

const fn t(name: &'static str, access: Access, core_candidate: bool) -> ToolSpec {
    ToolSpec {
        name,
        access,
        core_candidate,
    }
}

use Access::{Operator as O, Read as R, ReadSide as S, Write as W};

/// TS 가 등록하는 도구 전부(등록 순서). `delegation.close` 는 스위치(`delegationV2Enabled`)가 켜졌을 때만 실린다.
pub const TOOLS: &[ToolSpec] = &[
    t("workspace.guide", R, true),
    t("account.me", R, true),
    // 걷은 도구 — `tools/list` 에는 없다. 옛 러너의 부름에만 빈 목록으로 답한다.
    t("agent.modelOptions", R, false),
    t("account.list", R, true),
    t("channel.list", R, true),
    t("channel.doc", R, true),
    t("message.read", R, true),
    t("message.search", R, false),
    t("message.post", W, false),
    t("message.progress", W, false),
    t("message.notice", W, false),
    t("artifact.publish", W, false),
    t("message.ask", W, false),
    t("message.askBundle", W, false),
    t("message.askBundleResolve", W, false),
    t("permission.request", W, false),
    t("permission.revoke", W, false),
    t("delegation.close", W, false),
    t("message.fail", W, false),
    t("agent.call", W, false),
    t("message.report", W, false),
    t("message.react", W, false),
    t("message.unreact", W, false),
    t("inbox.poll", S, false),
    t("inbox.read", W, false),
    t("memory.list", R, false),
    t("memory.get", S, false),
    t("memory.search", S, false),
    t("memory.recalled", W, false),
    t("memory.audit", R, false),
    t("memory.set", W, false),
    t("bg.claim", W, false),
    t("bg.complete", W, false),
    t("thread.note", S, false),
    t("thread.note.list", R, false),
    t("thread.plan", S, false),
    t("thread.plan.item", W, false),
    t("memory.archive", W, false),
    t("memory.unarchive", W, false),
    t("memory.merge", W, false),
    t("memory.revisions", R, false),
    t("memory.restore", W, false),
    t("memory.lease", W, false),
    t("skill.propose", W, false),
    t("automation.propose", W, false),
    t("automation.list", R, false),
    t("automation.run", W, false),
    t("workitem.upsert", W, false),
    t("workitem.list", R, false),
    t("workitem.remove", W, false),
    t("turn.wake", W, false),
    t("turn.cancel", W, false),
    t("secret.list", R, false),
    t("grant.delegate", W, false),
    t("grant.revoke", W, false),
    t("grant.list", R, false),
    t("secret.mount", O, false),
    t("secret.generate", O, false),
    t("secret.import", O, false),
    t("secret.rotate", O, false),
    t("attachment.upload", O, false),
    t("pr.status", O, false),
    t("review.record", O, false),
    t("pr.watch", W, false),
    t("attachment.fetch", R, false),
    // LP1 — 끝 선언(글 없이). `message.post` 의 `objective` 칸과 같은 선언이다.
    t("objective.set", W, false),
    // PX5 — 리더의 조각 판정(수락·재시도·버림). 스위치가 꺼져 있으면 `piece_verdict_disabled` 로만 답한다.
    t("piece.verdict", W, false),
    t("turn.context", R, false),
    // EC5 — 스레드 공용 결정 장부(쓰기·뒤집기·읽기).
    t("thread.decision", S, false),
    // 스레드 자동 제목 2단계 — 첫 답 에이전트가 제목 한 줄을 한 번 적는다.
    t("thread.title", W, false),
    // C7b — 스레드 이어 가기: 이 스레드의 앞 스레드를 한 번 적는다.
    t("thread.continue", W, false),
    t("switch.trial", W, false),
    // 이미 올린 글에 소식 번호를 붙인다. 스위치 `HARKROOM_REPORT_FIELDS` 가 켜졌을 때만 목록에 실리고 답한다([`crate::core::untold_news`]).
    t("news.told", W, false),
    // 지정된 에이전트의 설정 읽기·바꾸기. 스위치 `HARKROOM_SETTING_CHANGE` 가 켜졌을 때만 목록에 실린다([`settings`]).
    t("settings.get", R, false),
    t("settings.change", W, false),
    // 자기 다음 턴의 연결 지정. 스위치 `HARKROOM_RUN_PICK` 이 켜졌을 때만 목록에 실린다([`turn_credential`]).
    t(turn_credential::NAME, W, false),
    // 돌 수 있는 기기 읽기. 스위치 `HARKROOM_DEVICE_PICK` 이 `on` 일 때만 목록에 실린다([`device_list`]).
    t(device_list::NAME, R, false),
    // 스위치를 바꾸는 사람 카드 청하기. 장치 `HARKROOM_SWITCH_CARD` 가 켜졌을 때만 목록에 실린다([`switch_change`]).
    t(switch_change::NAME, W, false),
    // 하네스 통과 기록을 적는 사람 카드 청하기. 장치 `HARKROOM_HARNESS_PASS` 가 켜졌을 때만 목록에 실린다([`harness_pass_ask`]).
    t(harness_pass_ask::NAME, W, false),
];

pub fn find(name: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|s| s.name == name)
}

/// TS `jsonResult` 와 같은 모양 — 도구의 답은 JSON 한 덩이를 text 로 싣는다.
pub fn json_result(value: &Value) -> Value {
    json!({ "content": [{ "type": "text", "text": value.to_string() }] })
}

/// 도구의 거절. JSON-RPC 오류가 아니라 성공 결과 안의 `error` 다(TS 와 같다).
pub fn tool_error(code: &str, message: &str) -> Value {
    json_result(&json!({ "error": { "code": code, "message": message } }))
}

/// 한 JSON-RPC 요청을 어디서 답할지 — 무상태라 요청 하나씩 고른다. 지금은 모두 TS 다(라우트 미부착).
#[derive(Debug, PartialEq, Eq)]
pub enum Dispatch {
    Rust(&'static str),
    Ts,
}

/// `tools/call` 이고 `served` 에 든 도구만 Rust. `initialize`·`tools/list`·배치·알림은 TS 로 넘겨 스키마 정본을 하나로 둔다.
pub fn dispatch(body: &Value, served: &[&str]) -> Dispatch {
    if body.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Dispatch::Ts;
    }
    let Some(name) = body.pointer("/params/name").and_then(Value::as_str) else {
        return Dispatch::Ts;
    };
    match find(name) {
        Some(s) if served.contains(&s.name) => Dispatch::Rust(s.name),
        _ => Dispatch::Ts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_candidates_are_pure_reads() {
        for s in TOOLS.iter().filter(|s| s.core_candidate) {
            assert_eq!(s.access, Access::Read, "{}", s.name);
        }
    }

    #[test]
    fn dispatch_only_served_calls() {
        let call = |n: &str| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": n, "arguments": {} } });
        assert_eq!(
            dispatch(&call("channel.list"), &["channel.list"]),
            Dispatch::Rust("channel.list")
        );
        assert_eq!(
            dispatch(&call("message.post"), &["channel.list"]),
            Dispatch::Ts
        );
        assert_eq!(dispatch(&call("nope"), &["nope"]), Dispatch::Ts);
        assert_eq!(
            dispatch(
                &json!({ "method": "tools/list", "id": 1 }),
                &["channel.list"]
            ),
            Dispatch::Ts
        );
        assert_eq!(
            dispatch(&json!([call("channel.list")]), &["channel.list"]),
            Dispatch::Ts
        );
    }

    /// `tools/list`(골든 — TS 가 등록한 도구 전부)에 실린 도구는 모두 Rust 가 갈라 답한다. TS 가 내려간 뒤로 갈림
    /// (`TOOLS` 표 + 각 `SERVED` 목록)에서 빠진 도구는 보이기만 하고 늘 `unsupported_call` 이 된다(TC12a `turn.context` 가 그랬다).
    #[test]
    fn every_listed_tool_is_served() {
        let g: Value = serde_json::from_str(include_str!("../../../golden/mcp_tools_list.json"))
            .expect("golden/mcp_tools_list.json");
        let all = route::served(true, true);
        let mut checked = 0;
        for (_, list) in g.as_object().unwrap() {
            let Some(text) = list.as_str() else { continue };
            let v: Value = serde_json::from_str(text).unwrap();
            for t in v["tools"].as_array().unwrap() {
                let name = t["name"].as_str().unwrap();
                checked += 1;
                assert!(find(name).is_some(), "{name}: TOOLS 표에 없다");
                assert!(
                    all.contains(&name) || route::TURN_CANCEL.contains(&name),
                    "{name}: 어느 SERVED 목록에도 없다"
                );
            }
        }
        assert!(checked > 0);
    }

    /// 공통 판정기의 도구 표와 여기 [`TOOLS`] 가 같다. 도구를 더하거나 빼면 판정기 쪽 표도 고친다.
    #[test]
    fn the_judge_knows_every_tool() {
        use harkroom_proto::judge::{ASKED_AS_WRAPPERS, HARKROOM_TOOLS};
        let mut here: Vec<_> = TOOLS.iter().map(|t| t.name).collect();
        let mut judge = [HARKROOM_TOOLS, ASKED_AS_WRAPPERS].concat();
        here.sort_unstable();
        judge.sort_unstable();
        assert_eq!(here, judge);
    }

    #[test]
    fn error_shape() {
        let v = tool_error("agent_only", "x");
        let inner: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["error"]["code"], "agent_only");
    }
}
