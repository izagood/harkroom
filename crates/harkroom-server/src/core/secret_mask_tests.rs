//! 시험 값은 모두 합성이다 — 진짜 토큰 꼴이 저장소 글자로 남지 않게 실행 때 조각을 이어 만든다(gitleaks).
use super::*;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../fixtures/secret-mask/rules.json"))
        .expect("fixtures/secret-mask/rules.json")
}

fn cat(parts: &[&str]) -> String {
    parts.concat()
}

/// 러너와 같은 표 — 정본 고정값과 한 글자도 다르지 않다.
#[test]
fn rules_match_fixture() {
    let f = fixture();
    let rows = f.as_array().unwrap();
    assert_eq!(rows.len(), RULES.len());
    for (row, r) in rows.iter().zip(RULES.iter()) {
        assert_eq!(row["id"], r.id);
        assert_eq!(row["label"], r.label, "{}", r.id);
        assert_eq!(row["pattern"], r.pattern, "{}", r.id);
    }
}

/// 쓰기 검사의 `secret` 규칙이 잡는 골든 입력은 모두 가려지고, 가린 글은 다시 걸리지 않는다(상위 집합).
#[test]
fn covers_content_scan_secret_golden() {
    let g: Value = serde_json::from_str(include_str!("../../golden/content_scan.json")).unwrap();
    let mut n = 0;
    for c in g["cases"].as_array().unwrap() {
        let secret = c["want"]["rules"]
            .as_array()
            .is_some_and(|r| r.iter().any(|x| x == "secret"));
        if !secret {
            continue;
        }
        for p in c["parts"].as_array().unwrap() {
            let Some(a) = p.as_array() else { continue };
            let text: String = a.iter().map(|x| x.as_str().unwrap()).collect();
            let masked = mask_secret_shapes(&text);
            let still = crate::core::content_scan::scan_write(&[Some(&masked)]);
            assert!(
                !still.is_some_and(|h| h.rules.contains(&"secret")),
                "가린 뒤에도 secret 에 걸린다: {masked}"
            );
            n += 1;
        }
    }
    assert!(n >= 10, "골든 secret 사례가 줄었다: {n}");
}

#[test]
fn masks_each_shape_and_keeps_the_rest() {
    let a = "A".repeat(40);
    let cases = [
        (cat(&["gh", "p_", &a]), "GitHub 토큰"),
        (cat(&["github", "_pat_", &a]), "GitHub 토큰"),
        (cat(&["sk", "-ant-", &a]), "API 키"),
        (cat(&["sk", "-proj-", &a]), "API 키"),
        (cat(&["AK", "IA", "ABCDEFGHIJKLMNOP"]), "AWS 키"),
        (cat(&["xo", "xb-", "1234567890-abc"]), "Slack 토큰"),
        (cat(&["AI", "za", &"B".repeat(35)]), "Google API 키"),
        (cat(&["hr", "kp_", &a]), "Harkroom 토큰"),
        (cat(&["hr", "ks_", &a]), "Harkroom 토큰"),
        (cat(&["hr", "ki_", &a]), "Harkroom 토큰"),
        (cat(&["hr", "kt_", &a]), "Harkroom 토큰"),
        (cat(&["hk", "op_", &a]), "Harkroom 토큰"),
        (cat(&["hk", "reg_", &a]), "Harkroom 토큰"),
        (cat(&["hk", "hook_", &a]), "Harkroom 토큰"),
        (cat(&["mu", "rp_", &a]), "Harkroom 토큰"),
        (cat(&["sk", "_live_", &a]), "Stripe 키"),
        (cat(&["rk", "_test_", &a]), "Stripe 키"),
        (cat(&["gl", "pat-", &a]), "GitLab 토큰"),
        (cat(&["AS", "IA", "ABCDEFGHIJKLMNOP"]), "AWS 키"),
        (cat(&["xa", "pp-", "1-A0123456789-abc"]), "Slack 토큰"),
        (
            cat(&["https://hooks.sl", "ack.com/services/", "T000/B000/", &a]),
            "Slack 웹훅",
        ),
        (cat(&["ya", "29.", &a]), "Google OAuth 토큰"),
        (cat(&["np", "m_", &"C".repeat(36)]), "npm 토큰"),
        (
            cat(&["Authorization: Bas", "ic ", "dXNlcjpwYXNzd29yZDEyMzQ="]),
            "Basic 값",
        ),
        (
            cat(&["ey", "JAAAAAAAAA.", "BBBBBBBBBB.", "CCCCCCCCCC"]),
            "JWT",
        ),
        (cat(&["Authorization: Bear", "er ", &a]), "Bearer 값"),
    ];
    for (secret, label) in cases {
        let text = format!("앞 글 {secret} 뒤 글");
        let out = mask_secret_shapes(&text);
        assert!(!out.contains(&secret), "{label}: {out}");
        assert!(
            out.contains(&format!("[비밀 가림: {label}]")),
            "{label}: {out}"
        );
        assert!(
            out.starts_with("앞 글 ") && out.ends_with(" 뒤 글"),
            "{out}"
        );
    }
}

/// 한글에 바로 붙은 값도 잡는다(ASCII 경계).
#[test]
fn masks_value_glued_to_hangul() {
    let v = cat(&["gh", "p_", &"Z".repeat(36)]);
    let text = format!("토큰{v}이야");
    let out = mask_secret_shapes(&text);
    assert_eq!(out, "토큰[비밀 가림: GitHub 토큰]이야");
}

/// 개인 키는 머리줄부터 끝줄까지 통째로, 끝줄이 없으면 글 끝까지 가린다.
#[test]
fn masks_whole_private_key_block() {
    let begin = cat(&["-----BEGIN OPENSSH PRI", "VATE KEY-----"]);
    let end = cat(&["-----END OPENSSH PRI", "VATE KEY-----"]);
    let text = format!("키:\n{begin}\nAAAA\nBBBB\n{end}\n끝");
    assert_eq!(mask_secret_shapes(&text), "키:\n[비밀 가림: 개인 키]\n끝");
    let cut = format!("키:\n{begin}\nAAAA\nBBBB");
    assert_eq!(mask_secret_shapes(&cut), "키:\n[비밀 가림: 개인 키]");
}

/// 평범한 글·짧은 꼴·id 는 건드리지 않는다(빌린 그대로).
#[test]
fn leaves_ordinary_text_alone() {
    for t in [
        "PR #2981 head c542af90 · sk-123 · ghp_x · task-manager",
        "harkroom://message/651bbea5-7a8d-4921-b212-86200b3b8cce",
        "Bearer 토큰을 회전해 줘",
        "risk-assessment-for-the-quarter",
    ] {
        assert!(matches!(mask_secret_shapes(t), Cow::Borrowed(_)), "{t}");
    }
}

/// URL 안 자격은 `://` 부터 `@` 까지만 가리고 앞뒤 주소는 남긴다.
#[test]
fn masks_url_userinfo() {
    let url = cat(&["https://bot:", "hunter2pass", "@git.example.com/r.git"]);
    let out = mask_secret_shapes(&url);
    assert_eq!(out, "https[비밀 가림: URL 안 자격]git.example.com/r.git");
}

/// s108(n4) — 비밀번호에 인코딩 안 된 `@`·`/` 가 있어도 호스트 앞 마지막 `@` 까지 가린다.
#[test]
fn masks_url_userinfo_with_at_and_slash_in_password() {
    for pass in ["hunt@er2", "hun/ter2", "a@b/c@d"] {
        let url = cat(&["https://bot:", pass, "@git.example.com/r.git"]);
        let out = mask_secret_shapes(&url);
        assert_eq!(
            out, "https[비밀 가림: URL 안 자격]git.example.com/r.git",
            "{pass}"
        );
    }
    // 공백에서 멈춘다 — 뒤 글의 `@` 까지 먹지 않는다.
    let t = cat(&["https://bot:", "pw", "@h.example.com 그리고 @someone"]);
    assert_eq!(
        mask_secret_shapes(&t),
        "https[비밀 가림: URL 안 자격]h.example.com 그리고 @someone"
    );
}

/// 서버가 실제로 발급하는 토큰은 모두 가려진다 — 발급 접두가 바뀌면 이 시험이 깨진다(#2999 security #1).
#[test]
fn masks_tokens_the_server_issues() {
    use std::time::Duration;
    let issued = [
        crate::core::auth_login::new_session_token().0,
        crate::core::invites_write::new_token().0,
        crate::core::tickets::TicketStore::<()>::new(Duration::from_secs(60)).issue(()),
        crate::core::operator_rest::RegisterCodes::new(Duration::from_secs(60))
            .issue("o")
            .0,
        format!(
            "{}{}",
            crate::core::automation_ingress_issue::INGRESS_KEY_PREFIX,
            "A".repeat(32)
        ),
    ];
    for t in issued {
        let text = format!("이거 {t} 써");
        let out = mask_secret_shapes(&text);
        assert_eq!(out, "이거 [비밀 가림: Harkroom 토큰] 써", "{t}");
    }
}

/// s108 — 구간 경계가 값 한가운데를 지나도(접두가 구간 밖) 구간 안 조각을 가린다. 자른 뒤에 가리면 놓치는 꼴이다.
#[test]
fn mask_span_hides_secret_cut_by_the_boundary() {
    let tok = cat(&["gh", "p_", &"Q".repeat(36)]);
    let body = format!("앞 {tok} 뒤");
    let start = body.chars().position(|c| c == 'Q').unwrap() + 3; // 접두를 지나 값 안에서 시작
    let n = body.chars().count();
    let tail: String = body.chars().skip(start).collect();
    assert!(
        matches!(mask_secret_shapes(&tail), Cow::Borrowed(_)),
        "자른 조각만으로는 안 걸린다"
    );
    assert_eq!(
        mask_span(&body, start, n).unwrap(),
        "[비밀 가림: GitHub 토큰] 뒤"
    );
    // 끝 경계가 값 안 — 앞머리 조각도 가린다.
    let end = body.chars().position(|c| c == 'Q').unwrap() + 2;
    assert_eq!(
        mask_span(&body, 0, end).unwrap(),
        "앞 [비밀 가림: GitHub 토큰]"
    );
    // 비밀 없는 구간은 그대로, 범위 밖은 None(cut 과 같은 판정).
    assert_eq!(mask_span("가나다", 0, 2).unwrap(), "가나");
    assert!(mask_span("가나다", 1, 4).is_none());
    assert!(mask_span("가나다", 2, 2).is_none());
}
