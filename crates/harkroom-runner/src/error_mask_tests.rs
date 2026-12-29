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

fn check(masked: &[(&str, &str)], kept: &[&str]) {
    for (raw, want) in masked {
        let got = mask_error_details(raw);
        assert_eq!(&got, want, "{raw}");
        assert_eq!(mask_error_details(&got), got, "두 번 걸어도 같다: {raw}");
    }
    for keep in kept {
        assert_eq!(&mask_error_details(keep), keep);
    }
}

#[test]
fn values_after_key_names() {
    check(
        &[
            (
                "401 x-api-key: abc123def rejected",
                "401 x-api-key: (가림) rejected",
            ),
            (
                "401 x-api-key: qwertyuiop rejected",
                "401 x-api-key: (가림) rejected",
            ),
            ("api_key=abc123, model=gpt-5", "api_key=(가림), model=gpt-5"),
            ("EXAMPLE_API_KEY=abc123", "EXAMPLE_API_KEY=(가림)"),
            ("(apiKey=abc123).", "(apiKey=(가림))."),
            (
                r#"{"api_key":"ab c\"12","code":401}"#,
                r#"{"api_key":"(가림)","code":401}"#,
            ),
            (
                r#"{\"apiKey\":\"abc123\",\"code\":401}"#,
                r#"{\"apiKey\":\"(가림)\",\"code\":401}"#,
            ),
            (
                "{'x-api-key': b'abc123', 'n': 1}",
                "{'x-api-key': b'(가림)', 'n': 1}",
            ),
            (
                "Incorrect API key provided: abcd****wxyz. 401",
                "Incorrect API key provided: (가림). 401",
            ),
            (
                r#""authorization":"Bearer (가림) "api_key":"abc123" 404"#,
                r#""authorization":"Bearer (가림) "api_key":"(가림)" 404"#,
            ),
            (
                "invalid API key: Authorization: ab12 end",
                "invalid API key: Authorization: (가림) end",
            ),
            ("API 키: ab12cd34", "API 키: (가림)"),
            (
                "Authorization: Basic YWJj code 401",
                "Authorization: Basic (가림) code 401",
            ),
            ("authorization: ab12", "authorization: (가림)"),
            (
                "client_secret=abc password=abc access_token=abc token=abc1",
                "client_secret=(가림) password=(가림) access_token=(가림) token=(가림)",
            ),
            (
                "GET /v1/models?key=abc123&page=2",
                "GET /v1/models?key=(가림)&page=2",
            ),
        ],
        &[
            "invalid x-api-key",
            "x-api-key: header is required",
            r#"{"api_key":null,"code":401}"#,
            "Invalid API key: please check your settings",
            "API 키: 확인하세요",
            "Unexpected token: 12 at line 3",
            "max_tokens: 4096 tokens=20000 output_tokens: 12",
            "unknown key: temperature",
            "x-api-key: (가림) rejected",
            r#"{"authorization":"Bearer (가림) code 404"#,
        ],
    );
}

#[test]
fn colon_words() {
    let long = format!("{}2001:db8::1 end 503", "ab:".repeat(200));
    assert_eq!(mask_error_details(&long), "(주소 가림) end 503");
    let long = format!("503 2001:db8::1{} end", ":".repeat(400));
    assert_eq!(mask_error_details(&long), "503 (주소 가림) end");
    check(
        &[(
            "a:b:c:d:e:f:2001:db8:1111:2222:3333:4444:5555:6666",
            "a:b:c:d:e:f:(주소 가림)",
        )],
        &["12:34:56 a::std::fs ::: 503"],
    );
}

/// 길이가 여덟 배면 시간도 그 언저리여야 한다 — 넉넉히 여유를 두어 제곱(64배)만 가른다.
#[test]
fn long_input_stays_linear() {
    let time = |unit: &str, n: usize| {
        let text = unit.repeat(n / unit.len());
        (0..3)
            .map(|_| {
                let at = std::time::Instant::now();
                std::hint::black_box(mask_error_details(&text));
                at.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    time(":", 100); // 규칙 준비
    for unit in [
        ":",
        "a:",
        "1:%",
        "a.",
        "a@",
        "api_key=",
        "api key: ",
        "token: token: ",
        "org-",
        "://a:",
        "가.",
        "\\\"",
    ] {
        let small = time(unit, 25_000);
        let big = time(unit, 200_000);
        println!("{unit:?}: 25k {small:?} · 200k {big:?}");
        assert!(
            big < small * 30 + std::time::Duration::from_millis(50),
            "{unit:?}: {small:?} → {big:?}"
        );
    }
}

#[test]
fn vendor_model_names() {
    check(
        &[
            ("deepseek.v3.2.example.com refused", "(주소 가림) refused"),
            ("deepseek.v3.2:8443 refused", "(주소 가림) refused"),
            ("cohere.command-r-plus.internal down", "(주소 가림) down"),
            ("cohere.command-r-plus:443 down", "(주소 가림) down"),
            ("cohere.command-r-plus/v1 down", "(주소 가림) down"),
            (
                "api.deepseek.com cohere.ai mistral.command",
                "(주소 가림) (주소 가림) (주소 가림)",
            ),
            ("gw.command-r-plus down", "(주소 가림) down"),
            ("gw.cohere.command-r down", "(주소 가림) down"),
        ],
        &[
            "deepseek.v3.2 not found",
            "deepseek.r1-v1:0 and us.deepseek.r1-v1:0",
            "model cohere.command-r-plus, cohere.command-r-plus-v1:0",
            "mistral.mistral-large ai21.jamba-instruct moonshotai.kimi-k2.5",
        ],
    );
}

#[test]
fn international_hosts_and_file_names() {
    check(
        &[
            ("예시.한국에서 거절", "(주소 가림)에서 거절"),
            ("gw.예시.한국:8443/v1 503", "(주소 가림) 503"),
            ("예시.example.com 503", "(주소 가림) 503"),
            ("예시.회사:8443 503", "(주소 가림) 503"),
            ("gw.example.log:8443 refused", "(주소 가림) refused"),
            ("gw.example.log:443 refused", "(주소 가림) refused"),
            ("gw.example.log/v1/messages 404", "(주소 가림) 404"),
            (
                "lookup gw.example.log: no such host",
                "lookup (주소 가림): no such host",
            ),
            (
                "connect to gw.example.conf failed",
                "connect to (주소 가림) failed",
            ),
        ],
        &[
            "실패했습니다.다시 시도하세요",
            "실패했습니다.한국어로 답합니다",
            "로그.json 읽기 실패",
            "see app.log and runner.2026.log",
            "invalid settings.local.json:80 config.toml:12",
            "at main.ts:1200 (index.js:80:5)",
            "app.log/error.log",
            "Node.js/v20 failed",
        ],
    );
}

#[test]
fn lowercase_org_ids() {
    check(
        &[
            ("for org-abcdefghijkl on", "for (id 가림) on"),
            (
                "for org-acme on proj-abcdefgh",
                "for (id 가림) on (id 가림)",
            ),
            ("org_abcdefghijklmnopqrst", "(id 가림)"),
        ],
        &[
            "org-level limit, org-wide policy, org-specific",
            "org_level_disabled_until org_disabled",
            "team-based user-agent account-specific",
        ],
    );
}
