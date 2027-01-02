//! 판정기가 아는 하크룸 MCP 도구. 여기 없는 도구와 다른 서버의 도구는 판정하지 못한 것으로 다룬다.
//!
//! 서버의 도구 목록(`harkroom-server` 의 `core::mcp::TOOLS`)과 어긋나면 그쪽 시험이 실패한다.

/// 서버에 적힌 이름 그대로.
pub const HARKROOM_TOOLS: &[&str] = &[
    "workspace.guide",
    "account.me",
    "agent.modelOptions",
    "account.list",
    "channel.list",
    "channel.doc",
    "message.read",
    "message.search",
    "message.post",
    "message.progress",
    "message.notice",
    "artifact.publish",
    "message.ask",
    "message.askBundle",
    "message.askBundleResolve",
    "permission.request",
    "permission.revoke",
    "delegation.close",
    "message.fail",
    "agent.call",
    "message.report",
    "message.react",
    "message.unreact",
    "inbox.poll",
    "inbox.read",
    "memory.list",
    "memory.get",
    "memory.search",
    "memory.recalled",
    "memory.audit",
    "memory.set",
    "bg.claim",
    "bg.complete",
    "thread.note",
    "thread.note.list",
    "thread.plan",
    "thread.plan.item",
    "memory.archive",
    "memory.unarchive",
    "memory.merge",
    "memory.revisions",
    "memory.restore",
    "memory.lease",
    "skill.propose",
    "automation.propose",
    "automation.list",
    "automation.run",
    "workitem.upsert",
    "workitem.list",
    "workitem.remove",
    "turn.wake",
    "turn.cancel",
    "secret.list",
    "grant.delegate",
    "grant.revoke",
    "grant.list",
    "attachment.upload",
    "pr.status",
    "review.record",
    "pr.watch",
    "attachment.fetch",
    "objective.set",
    "piece.verdict",
    "turn.context",
    "turn.credential",
    "thread.decision",
    "thread.title",
    "thread.continue",
    "switch.trial",
    "news.told",
    "settings.get",
    "settings.change",
    "device.list",
    "harness.pass",
    "switch.change",
];

/// 하크룸 도구이지만 [`super::WrapperAct`] 로 묻는 것. MCP 도구로 온 물음은 판정하지 않는다.
pub const ASKED_AS_WRAPPERS: &[&str] = &[
    "secret.mount",
    "secret.generate",
    "secret.import",
    "secret.rotate",
];

/// 표에 있는 도구인가. 하네스는 이름의 `.` 을 `_` 로 바꿔 부른다.
pub(super) fn listed(server: &str, tool: &str) -> bool {
    server == "harkroom"
        && HARKROOM_TOOLS
            .iter()
            .any(|t| *t == tool || t.replace('.', "_") == tool)
}
