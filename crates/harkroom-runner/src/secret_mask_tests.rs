//! 시험 값은 모두 합성이다 — 진짜 토큰 꼴이 저장소 글자로 남지 않게 실행 때 조각을 이어 만든다(gitleaks).
use super::*;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../fixtures/secret-mask/rules.json"))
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
