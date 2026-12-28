//! 시험 값은 모두 합성이다 — 주소는 문서용(`example.com`·`192.0.2.0/24`·`2001:db8::/32`), 이름·id 는 지어낸 것.
use super::*;

#[test]
fn masks_addresses_mail_and_org_ids() {
    let uuid = "00000000-1111-2222-3333-444444444444";
    let cases: Vec<(String, String)> = [
        ("POST https://gw.example.com:8443/v1/messages?team=a failed", "POST (주소 가림) failed"),
        ("(see https://docs.example.com/errors).", "(see (주소 가림))."),
        (r#"{"url":"https:\/\/gw.example.com\/v1","code":404}"#, r#"{"url":"(주소 가림)","code":404}"#),
        ("lookup llm.svc.example: no such host", "lookup (주소 가림): no such host"),
        ("gw.example.com:443/v1 refused", "(주소 가림) refused"),
        ("getaddrinfo ENOTFOUND gateway", "getaddrinfo ENOTFOUND (주소 가림)"),
        ("Could not resolve host: gateway", "Could not resolve host: (주소 가림)"),
        ("connect ECONNREFUSED gateway:591", "connect ECONNREFUSED (주소 가림)"),
        ("proxy gateway:8443 closed", "proxy (주소 가림) closed"),
        ("connect ECONNREFUSED 192.0.2.10:8080", "connect ECONNREFUSED (주소 가림)"),
        ("주소192.0.2.10에서 거절", "주소(주소 가림)에서 거절"),
        ("node ip-192-0-2-10 down", "node (주소 가림) down"),
        ("dial [2001:db8::1]:443", "dial [(주소 가림)]:443"),
        ("addr:2001:db8::1 timeout", "addr:(주소 가림) timeout"),
        ("user alex.kim+dev@example.com is not allowed", "user (메일 가림) is not allowed"),
        ("login alex%40example.com", "login (메일 가림)"),
        ("Rate limit reached for gpt-5 in organization org-Ab12Cd34Ef56 on tokens", "Rate limit reached for gpt-5 in organization (id 가림) on tokens"),
        (r#"{"organization_id":"acme","status":403}"#, r#"{"organization_id":"(id 가림)","status":403}"#),
        ("project 'acme' is disabled", "project '(id 가림)' is disabled"),
        ("in organization acme-dev today", "in organization (id 가림) today"),
        ("projects/acme-dev/locations/x/models/claude-sonnet-4-5", "projects/(id 가림)/locations/x/models/claude-sonnet-4-5"),
        ("arn:aws:bedrock:us-east-1:000011112222:inference-profile/us.anthropic.claude-opus-4-1-v1:0", "arn:aws:bedrock:us-east-1:(id 가림):inference-profile/us.anthropic.claude-opus-4-1-v1:0"),
    ]
    .iter()
    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
    .chain([(format!("org {uuid} disabled"), "org (id 가림) disabled".to_owned())])
    .collect();
    for (raw, want) in &cases {
        let got = mask_error_details(raw);
        assert_eq!(&got, want, "{raw}");
        assert_eq!(mask_error_details(&got), got, "두 번 걸어도 같다: {raw}");
    }
}

#[test]
fn keeps_what_explains_the_failure() {
    for keep in [
        r#"API Error: 404 {"type":"error","error":{"type":"not_found_error","message":"model: claude-opus-4-1-20250805"}}"#,
        "issue with the selected model (claude-sonnet-4.5)",
        "The model `gpt-5.1-codex` does not exist or you do not have access to it. code: model_not_found",
        "us.anthropic.claude-sonnet-4-5-20250929-v1:0 is not available",
        "claude-sonnet-4@20250514 and claude-sonnet-4@default",
        "qwen2.5-coder:32b gpt-oss:120b llama3.1:8b not found",
        "messages.0.content.1.text: field required",
        "error.not_found status:429 code:1234 limit:20000",
        "This organization has been disabled",
        "org_level_disabled_until",
        "invalid settings.local.json at line 12:34",
        "opencode@1.2.3 std::fs 12:34:56 v0.5.711",
        "connect ECONNREFUSED while sending, HTTP 503 Service Unavailable",
        "harness 종료 1 (timeout)",
        "request req_abc failed: overloaded_error",
    ] {
        assert_eq!(mask_error_details(keep), keep);
    }
}
