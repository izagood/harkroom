//! 에이전트가 설정 REST 를 직접 부르지 못하게 막는다. 에이전트의 설정 변경은 판정([`super::setting_judge`])과 기록을 지나는 MCP 도구
//! 하나로만 한다.
//!
//! - 스위치 `HARKROOM_SETTING_CHANGE` 가 켜졌을 때만 막는다. 꺼져 있으면 REST 는 전과 같다.
//! - 지정됐는지는 보지 않는다 — 지정을 거둔 에이전트가 REST 로 돌아가지 못하게 모든 에이전트에 건다.
//! - 인증 층([`crate::auth::layer`])이 라우트마다 부른다. 지정하는 길은 원래 로그인한 사람만 쓴다. 자기 채널에서 나가기, 기억, 자동화 한 번 돌리기는 설정이 아니라 막지 않는다.
//! - 쓰기 라우트는 모두 아래 시험의 두 표(막음·열어 둠) 가운데 하나에 있어야 한다. 새 라우트를 더하면 시험이 실패하니 어느 쪽인지 정해 적는다.
use super::setting_delegate::on;
use crate::auth::Auth;
use axum::http::Method;

pub(crate) const CLOSED: &str = r#"{"error":{"code":"use_settings_change","message":"agents change Harkroom settings only with the settings.change tool"}}"#;

/// 이 요청을 막나.
pub(crate) fn closed(method: &Method, path: &str, auth: &Auth) -> bool {
    match &auth.account {
        Some(a) if a.kind == "agent" => is_setting(method, path, &a.id) && on(),
        _ => false,
    }
}

fn is_setting(method: &Method, path: &str, me: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts[..] {
        ["accounts", "agents"] | ["accounts", "agents", _] => true,
        [
            "accounts",
            "agents",
            _,
            "invokers" | "delegates" | "assignment" | "allowed-operators",
            ..,
        ] => true,
        // 기억의 내용이 아니라 에이전트 설정 값이다. 그 아래의 되돌리기는 기억을 고치는 일이라 열어 둔다.
        ["accounts", "agents", _, "background" | "memory-cleanup"] => true,
        // 기기가 스스로 쓰는 길(claim·self)은 열어 둔다.
        ["operators", "claim" | "self", ..] => false,
        ["operators", ..] => true,
        [
            "accounts",
            _,
            "handle" | "role" | "grants" | "expired-grants" | "pats",
            ..,
        ] => true,
        ["channels", _, "members"] | ["channels", _, "teams", _, "add"] => true,
        ["channels", _, "members", who] => !who.eq_ignore_ascii_case(me),
        ["channels", _, "auto-mentions", ..] => true,
        ["automations", _, "run"] => false,
        // 러너가 턴마다 에이전트 계정으로 부르는 사용 기록이다.
        ["skills", "usage"] => false,
        [
            "automations" | "skills" | "exec" | "teams" | "settings" | "mcp-servers"
            | "handle-groups" | "device-lines" | "external-agents",
            ..,
        ] => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    const ME: &str = "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f70";

    /// 막는 쓰기 라우트.
    const CLOSED_WRITES: &[&str] = &[
        "POST /accounts/agents",
        "DELETE /accounts/agents/{id}",
        "PATCH /accounts/agents/{id}",
        "DELETE /accounts/agents/{id}/allowed-operators/{operatorId}",
        "PUT /accounts/agents/{id}/allowed-operators/{operatorId}",
        "DELETE /accounts/agents/{id}/assignment",
        "PUT /accounts/agents/{id}/assignment",
        "PUT /accounts/agents/{id}/background",
        "DELETE /accounts/agents/{id}/delegates/{agentId}",
        "PUT /accounts/agents/{id}/delegates/{agentId}",
        "DELETE /accounts/agents/{id}/invokers/{accountId}",
        "PUT /accounts/agents/{id}/invokers/{accountId}",
        "PUT /accounts/agents/{id}/memory-cleanup",
        "PATCH /accounts/me/handle",
        "DELETE /accounts/{id}/expired-grants",
        "PUT /accounts/{id}/grants",
        "DELETE /accounts/{id}/grants/by-id/{grant}",
        "DELETE /accounts/{id}/grants/{capability}",
        "PATCH /accounts/{id}/handle",
        "POST /accounts/{id}/pats",
        "DELETE /accounts/{id}/pats/{label}",
        "PUT /accounts/{id}/role",
        "POST /automations",
        "DELETE /automations/{id}",
        "PATCH /automations/{id}",
        "POST /automations/{id}/approve",
        "DELETE /automations/{id}/edits/{editId}",
        "POST /automations/{id}/edits/{editId}/approve",
        "DELETE /automations/{id}/ingress",
        "POST /automations/{id}/ingress",
        "DELETE /channels/{id}/auto-mentions/{agentId}",
        "PUT /channels/{id}/auto-mentions/{agentId}",
        "POST /channels/{id}/members",
        "DELETE /channels/{id}/members/{accountId}",
        "POST /channels/{id}/teams/{teamId}/add",
        "POST /device-lines/{messageId}/start",
        "POST /device-lines/{messageId}/stop",
        "POST /external-agents",
        "DELETE /external-agents/{id}/channel",
        "PUT /external-agents/{id}/channel",
        "POST /external-agents/{id}/off",
        "POST /external-agents/{id}/on",
        "POST /external-agents/{id}/test",
        "POST /external-agents/{id}/tokens",
        "DELETE /external-agents/{id}/tokens/{tokenId}",
        "PUT /external-agents/{id}/webhook",
        "PUT /exec/agents/{agentId}/credential-preference",
        "PUT /exec/agents/{agentId}/credential-tiers",
        "PUT /exec/agents/{agentId}/device",
        "PUT /exec/agents/{agentId}/credentials/order",
        "PUT /exec/agents/{agentId}/credentials/tiers",
        "DELETE /exec/agents/{agentId}/credentials/{credentialId}",
        "PUT /exec/agents/{agentId}/credentials/{credentialId}",
        "PUT /exec/agents/{agentId}/credentials/{credentialId}/default",
        "PUT /exec/agents/{agentId}/credentials/{credentialId}/model",
        "POST /exec/agents/{agentId}/keys",
        "PUT /exec/agents/{agentId}/keys/{credentialId}/value",
        "POST /exec/credentials",
        "DELETE /exec/credentials/{id}",
        "PATCH /exec/credentials/{id}",
        "PUT /exec/credentials/{id}/account-side",
        "POST /exec/key-links",
        "DELETE /exec/key-links/{id}",
        "PUT /exec/key-links/{id}",
        "POST /exec/keys",
        "DELETE /exec/keys/{credentialId}",
        "PUT /exec/keys/{credentialId}/agents/{agentId}",
        "PUT /exec/keys/{credentialId}/agents/{agentId}/devices",
        "PUT /exec/keys/{credentialId}/models",
        "PUT /exec/keys/{credentialId}/settings",
        "PUT /exec/keys/{credentialId}/value",
        "POST /handle-groups",
        "DELETE /handle-groups/{id}",
        "PATCH /handle-groups/{id}",
        "DELETE /handle-groups/{id}/members",
        "POST /handle-groups/{id}/members",
        "DELETE /mcp-servers/{name}",
        "PUT /mcp-servers/{name}",
        "POST /operators/register-codes",
        "DELETE /operators/{id}",
        "PATCH /operators/{id}",
        "DELETE /operators/{id}/device-key",
        "PUT /operators/{id}/usage-upload",
        "PUT /settings/agent-defaults",
        "PUT /settings/agent-limits",
        "PUT /settings/memory-cleanup",
        "PUT /settings/projection",
        "PUT /settings/workspace-icon",
        "PUT /settings/workspace-limits",
        "DELETE /skills/{slug}",
        "POST /skills/{slug}/approve",
        "POST /skills/{slug}/confirm",
        "POST /skills/{slug}/restore",
        "POST /teams",
        "DELETE /teams/{id}",
        "PATCH /teams/{id}",
        "DELETE /teams/{id}/invokers/{accountId}",
        "PUT /teams/{id}/invokers/{accountId}",
        "PUT /teams/{id}/lead",
        "DELETE /teams/{id}/members/{accountId}",
        "PUT /teams/{id}/members/{accountId}",
        "PUT /teams/{id}/scope",
    ];

    /// 열어 둔 쓰기 라우트와 그 까닭.
    const OPEN_WRITES: &[(&str, &[&str])] = &[
        (
            "러너와 오퍼레이터가 에이전트 계정으로 부르는 길. 설정이 아니라 턴의 일이고, 막으면 턴이 돌지 않는다.",
            &[
                "POST /agent/activity",
                "POST /agent/api-checks",
                "POST /agent/api-results",
                "POST /agent/command-grants/match",
                "POST /agent/command-judge",
                "POST /agent/command-looks",
                "POST /agent/exec-combo/credential",
                "POST /agent/exec-combo/credential/limit",
                "POST /agent/mcp-tokens",
                "POST /agent/mcp-tokens/rejected",
                "POST /agent/merge-approvals/peek",
                "POST /agent/merge-checks",
                "POST /agent/merge-closed",
                "POST /agent/merge-results",
                "POST /agent/model-rejects",
                "POST /agent/pr-status-checks",
                "POST /agent/pr-usable/{id}",
                "POST /agent/pr-watches/{id}/status",
                "POST /agent/pushes",
                "POST /agent/pushes/{id}/pr",
                "POST /agent/review-verdicts",
                "POST /agent/secrets",
                "POST /agent/secrets/reveal",
                "POST /agent/secrets/rotate",
                "POST /agent/thread-claims",
                "POST /agent/thread-claims/release",
                "POST /agent/turn-leases",
                "POST /agent/turn-leases/{id}/end",
                "POST /agent/turn-leases/{id}/renew",
                "POST /mcp",
                "POST /skills/usage",
                "POST /uploads",
                "POST /agent/command-requests/state",
                "POST /agent/exec-combo/credential/models",
                "POST /agent/model-relay/usage",
            ],
        ),
        (
            "에이전트의 기억. 에이전트가 스스로 쓰는 것이고, 정리를 켜고 끄는 값은 막는다.",
            &[
                "POST /accounts/agents/{id}/background/runs/{runId}/revert",
                "POST /accounts/agents/{id}/memory/archive",
                "POST /accounts/agents/{id}/memory/unarchive",
                "DELETE /accounts/agents/{id}/memory/{slug}",
                "PUT /accounts/agents/{id}/memory/{slug}",
                "POST /accounts/agents/{id}/memory/{slug}/confirm",
            ],
        ),
        (
            "사진. 하는 일을 바꾸지 않는다.",
            &[
                "PUT /accounts/agents/{id}/avatar",
                "PUT /accounts/me/avatar",
            ],
        ),
        (
            "턴 멈추기·다시 시작·들여다보기. 설정 값은 그대로다.",
            &[
                "POST /accounts/agents/{id}/restart",
                "POST /accounts/agents/{id}/stop",
                "POST /accounts/agents/{id}/stop/undo",
                "POST /agent-sessions/interactive",
                "POST /agent-sessions/{id}/attach",
                "POST /agent-sessions/{id}/cancel",
            ],
        ),
        (
            "이미 있는 자동화를 한 번 돌린다. 내용은 바뀌지 않는다.",
            &["POST /automations/{id}/run"],
        ),
        (
            "글과 답. 대화 자체이고, 카드의 승인 칸은 따로 로그인한 사람만 받는다.",
            &[
                "POST /attachments/meta",
                "POST /attachments/{id}/preview",
                "POST /channels/{id}/messages",
                "DELETE /channels/{id}/messages/{messageId}",
                "PATCH /channels/{id}/messages/{messageId}",
                "POST /channels/{id}/messages/{messageId}/ask-answer",
                "POST /channels/{id}/messages/{messageId}/ask-bundle/accept-recommended",
                "POST /channels/{id}/messages/{messageId}/ask-bundle/answer",
                "POST /channels/{id}/messages/{messageId}/ask-close",
                "POST /channels/{id}/pins",
                "DELETE /channels/{id}/pins/{messageId}",
                "POST /channels/{id}/scheduled",
                "POST /dms",
                "POST /messages/previews",
                "POST /messages/{id}/report",
                "POST /messages/{id}/ui-action",
                "POST /messages/{id}/ui-check",
                "DELETE /scheduled/{id}",
                "PUT /saved/{messageId}",
                "PATCH /saved/{messageId}",
                "DELETE /saved/{messageId}",
                "DELETE /channels/{id}/messages/{messageId}/also-in-channel",
                "PUT /channels/{id}/messages/{messageId}/also-in-channel",
                "PUT /channels/{id}/messages/{messageId}/reactions/{emoji}",
                "DELETE /channels/{id}/messages/{messageId}/reactions/{emoji}",
            ],
        ),
        (
            "부른 계정 자신의 읽음·상태·보기·알림·서명 키. 남의 설정이 아니다.",
            &[
                "DELETE /accounts/me/blocks/{id}",
                "PUT /accounts/me/blocks/{id}",
                "PUT /accounts/me/status",
                "PUT /accounts/{id}/keys",
                "POST /channel-sections",
                "PUT /channel-sections/order",
                "DELETE /channel-sections/{id}",
                "PATCH /channel-sections/{id}",
                "PATCH /channels/sections/{name}",
                "PATCH /channels/{id}/pref",
                "PUT /channels/{id}/read",
                "PUT /channels/{id}/unread",
                "POST /inbox/read",
                "PUT /inbox/threads/{rootId}",
                "PUT /inbox/today/seen",
                "PUT /push/devices",
                "DELETE /push/devices/current",
                "POST /ws-ticket",
            ],
        ),
        (
            "로그인한 사람만 받는 스레드 조작. 에이전트는 핸들러가 거절한다.",
            &[
                "PUT /channels/{id}/threads/{rootId}/agent-credentials/{agentId}",
                "DELETE /channels/{id}/threads/{rootId}/agent-models/{agentId}",
                "PUT /channels/{id}/threads/{rootId}/agent-models/{agentId}",
                "DELETE /threads/{rootId}/continuation",
                "POST /threads/{rootId}/continuation",
                "DELETE /threads/{rootId}/plan/auto",
                "PUT /threads/{rootId}/plan/manager",
                "POST /threads/{rootId}/plan/start",
                "DELETE /threads/{rootId}/title",
                "PUT /threads/{rootId}/title",
            ],
        ),
        (
            "로그인한 사람만 받는 허락·승인. 에이전트는 핸들러가 거절한다.",
            &[
                "DELETE /agent-roles/{id}",
                "PUT /agent-roles/{id}",
                "DELETE /accounts/{id}/setting-delegate",
                "PUT /accounts/{id}/setting-delegate",
                "PUT /agents/{id}/merge-accounts/lines",
                "POST /agents/{id}/merge-denials/{denialId}/grant",
                "POST /agents/{id}/permission-requests/{requestId}/approve",
                "POST /agents/{id}/permission-requests/{requestId}/approve-once",
                "POST /agents/{id}/permission-requests/{requestId}/approve_hour",
                "POST /agents/{id}/permission-requests/{requestId}/approve_once",
                "POST /agents/{id}/permission-requests/{requestId}/deny",
                "POST /agents/{id}/permission-requests/{requestId}/{decision}",
                "POST /grants/{id}/approve",
                "DELETE /harness-passes/{id}",
                "POST /grants/{id}/decline",
                "POST /mandates/{id}/end",
                "DELETE /mandates/{id}/lines/{lineId}",
                "POST /owner-approvals/{messageId}/approve",
                "DELETE /permission-requests/{request}/line",
                "POST /setting-approvals/{messageId}/approve",
                "POST /setting-changes/withhold",
                "POST /setting-changes/{id}/revert",
            ],
        ),
        (
            "로그인한 사람만 받는 비밀·연결·공통 지시문. 에이전트는 핸들러가 거절한다.",
            &[
                "POST /connectors",
                "DELETE /connectors/{id}",
                "PATCH /connectors/{id}",
                "DELETE /mcp-logins/{provider}",
                "POST /mcp-logins/{provider}/finish",
                "POST /mcp-logins/{provider}/start",
                "PUT /mcp-logins/{provider}/use",
                "POST /secrets",
                "DELETE /secrets/{id}",
                "PATCH /secrets/{id}",
                "PUT /secrets/{id}/grants",
                "DELETE /secrets/{id}/grants/{grant_id}",
                "POST /secrets/{id}/grants/{grant_id}/reapprove",
                "POST /secrets/{id}/reveal",
                "PUT /secrets/{id}/value",
                "PUT /shared-instructions",
                "POST /shared-instructions/preview",
                "PUT /shared-instructions/receivers",
                "POST /shared-instructions/revert",
                "DELETE /shared-instructions/revisions/{revision}/body",
            ],
        ),
        (
            "가입·로그인과 사람 계정. 에이전트 계정으로는 할 수 없다.",
            &[
                "DELETE /accounts/me",
                "PUT /accounts/me/provider-usage/notice",
                "PUT /auth/device-key",
                "POST /accounts/me/provider-usage/refresh",
                "POST /auth/device-key/challenge",
                "DELETE /auth/devices/{id}",
                "POST /auth/login",
                "POST /auth/logout",
                "POST /auth/password",
                "POST /auth/password-reset",
                "POST /auth/password-reset-notices/ack",
                "POST /auth/register",
                "DELETE /auth/step-up",
                "POST /auth/step-up",
                "POST /bootstrap",
                "POST /claim",
            ],
        ),
        (
            "기기 자신의 토큰이나 한 번 쓰는 등록 코드로만 받는다.",
            &[
                "POST /operator/mcp-logins/cleared",
                "POST /operators/claim",
                "DELETE /operators/self/device-key",
                "PUT /operators/self/device-key",
                "POST /operators/self/device-key/challenge",
            ],
        ),
        (
            "밖에서 오는 웹훅. 계정이 아니라 서명으로 가린다.",
            &["POST /hooks/generic/{id}", "POST /hooks/github/{id}"],
        ),
        (
            "외부 실행 에이전트의 입구. 봇 토큰만 받고 공용 인증을 지나지 않는다.",
            &["POST /bot/mcp"],
        ),
        (
            "채널 만들기·고치기·지우기·문서. settings.change 가 아직 다루지 않아 원래 권한 판정에 맡긴다.",
            &[
                "POST /channels",
                "DELETE /channels/{id}",
                "PATCH /channels/{id}",
                "PUT /channels/{id}/doc",
            ],
        ),
        (
            "초대·비밀번호 재설정·신고 처리. settings.change 가 아직 다루지 않고, 관리자이거나 그 권한을 따로 받은 계정만 된다.",
            &[
                "DELETE /accounts/{id}/password-reset-code",
                "POST /accounts/{id}/password-reset-code",
                "POST /admin/reports/{id}/resolve",
                "POST /invites",
                "DELETE /invites/{id}",
                "POST /invites/{id}/resend",
            ],
        ),
    ];

    /// 경로를 글자가 아니라 이름으로 붙인 줄 — (파일, 적힌 이름, 경로).
    const NAMED: &[(&str, &str, &str)] = &[
        ("core/saved.rs", "one", "/saved/{messageId}"),
        ("core/external_bot.rs", "BOT_PATH", "/bot/mcp"),
        (
            "core/msg_delete.rs",
            "also",
            "/channels/{id}/messages/{messageId}/also-in-channel",
        ),
        (
            "core/msg_react.rs",
            "path",
            "/channels/{id}/messages/{messageId}/reactions/{emoji}",
        ),
        (
            "core/command_request_state.rs",
            "STATE_PATH",
            crate::core::command_request_state::STATE_PATH,
        ),
        (
            "core/agent_combo_credential.rs",
            "super::exec_key_models::REPORT_PATH",
            crate::core::exec_key_models::REPORT_PATH,
        ),
        (
            "core/agent_combo_credential.rs",
            "super::relay_usage::PATH",
            crate::core::relay_usage::PATH,
        ),
    ];

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("read src").flatten() {
            let p = e.path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// 인자가 둘 이상인 호출의 첫 인자. `text` 는 여는 괄호 바로 뒤부터다.
    fn first_of_many(text: &str) -> Option<&str> {
        let (mut depth, mut quoted, mut escaped) = (0, false, false);
        for (i, ch) in text.char_indices() {
            match ch {
                _ if escaped => escaped = false,
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                _ if quoted => {}
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => return None,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    let one = text[i + 1..].trim_start().starts_with(')');
                    return (!one).then(|| text[..i].trim());
                }
                _ => {}
            }
        }
        None
    }

    /// 파일 하나가 붙이는 쓰기 라우트. 경로를 알 수 없는 줄은 두 번째 값에 담는다.
    fn writes_in(file: &str, text: &str) -> (Vec<String>, Vec<String>) {
        let call = Regex::new(r"\.(post|put|patch|delete)\(").unwrap();
        let moved = Regex::new(r#"key:\s*"((?:POST|PUT|PATCH|DELETE) [^"]+)""#).unwrap();
        let (mut found, mut unknown) = (vec![], vec![]);
        for c in call.captures_iter(text) {
            // 인자가 하나뿐이면 라우트가 아니라 HTTP 요청이나 표 조회다.
            let Some(arg) = first_of_many(&text[c.get(0).unwrap().end()..]) else {
                continue;
            };
            let method = c[1].to_uppercase();
            if let Some(path) = arg.strip_prefix('"').and_then(|a| a.strip_suffix('"')) {
                if path.starts_with('/') {
                    found.push(format!("{method} {path}"));
                }
            } else if let Some(n) = NAMED.iter().find(|n| n.0 == file && n.1 == arg) {
                found.push(format!("{method} {}", n.2));
            } else if text.contains("route_table") {
                unknown.push(format!("{file}: {method} {arg}"));
            }
        }
        found.extend(moved.captures_iter(text).map(|c| c[1].to_owned()));
        (found, unknown)
    }

    fn closed_for_me(route: &str) -> bool {
        let (method, path) = route.split_once(' ').expect(route);
        let path: Vec<&str> = path
            .split('/')
            .map(|p| if p.starts_with('{') { "x" } else { p })
            .collect();
        is_setting(&method.parse().unwrap(), &path.join("/"), ME)
    }

    #[test]
    fn every_write_route_is_listed_as_closed_or_open() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![];
        sources(&src, &mut files);
        // 붙여 적으면 이 줄이 `tests/lints.rs` 의 같은 검사에 걸린다.
        const RAW_ROUTE: &str = concat!(".route", "(");
        let (mut real, mut unknown) = (BTreeSet::new(), vec![]);
        for f in files {
            let name = f.strip_prefix(&src).unwrap().to_str().unwrap().to_owned();
            if name == "route_table.rs" || name == "core/setting_guard.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            // 표를 거치지 않고 붙인 줄은 여기서 보이지 않는다.
            assert!(
                !text.contains(RAW_ROUTE)
                    || ["routes.rs", "proxy.rs", "direct.rs"].contains(&&*name),
                "{name}: 라우트는 route_table 의 Table 로 붙인다"
            );
            let (found, odd) = writes_in(&name, &text);
            real.extend(found);
            unknown.extend(odd);
        }
        assert!(unknown.is_empty(), "NAMED 에 경로를 적는다: {unknown:#?}");

        let mut listed = BTreeSet::new();
        let open = OPEN_WRITES.iter().flat_map(|(why, rows)| {
            assert!(!why.is_empty());
            rows.iter()
        });
        for r in CLOSED_WRITES.iter().chain(open) {
            assert!(listed.insert((*r).to_owned()), "두 번 적었다: {r}");
        }
        let missing: Vec<_> = real.difference(&listed).collect();
        assert!(
            missing.is_empty(),
            "막을지 열어 둘지 정해 CLOSED_WRITES 나 OPEN_WRITES 에 적는다: {missing:#?}"
        );
        let gone: Vec<_> = listed.difference(&real).collect();
        assert!(gone.is_empty(), "이제 없는 라우트다: {gone:#?}");
    }

    #[test]
    fn the_guard_agrees_with_both_lists() {
        for r in CLOSED_WRITES {
            assert!(closed_for_me(r), "막혀야 한다: {r}");
        }
        for r in OPEN_WRITES.iter().flat_map(|(_, rows)| rows.iter()) {
            assert!(!closed_for_me(r), "열려야 한다: {r}");
        }
    }

    #[test]
    fn a_new_route_is_seen_however_it_is_written() {
        let text = "use crate::route_table::Table;\n.post(\n  \"/new/{id}\",\n h)\n.put(NEW, h) key: \"DELETE /old\"";
        let (found, unknown) = writes_in("core/new.rs", text);
        assert_eq!(found, ["POST /new/{id}", "DELETE /old"]);
        assert_eq!(unknown, ["core/new.rs: PUT NEW"]);

        let text = r#"route_table .post(concat!("/a", "/b"), h) .put(&format!("/{x}"), h) .delete(url(a, b)).send() .post(
            format!("{a}/b,c", 1),
        )"#;
        let (found, unknown) = writes_in("core/new.rs", text);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(
            unknown,
            [
                r#"core/new.rs: POST concat!("/a", "/b")"#,
                r#"core/new.rs: PUT &format!("/{x}")"#,
            ]
        );
    }

    #[test]
    fn reads_and_leaving_a_channel_stay_open() {
        for p in [
            "/accounts/agents",
            "/automations",
            "/teams",
            "/settings/agent-defaults",
        ] {
            assert!(!is_setting(&Method::GET, p, ME), "{p}");
        }
        let leave = format!("/channels/c/members/{ME}");
        assert!(!is_setting(&Method::DELETE, &leave, ME));
    }
}
