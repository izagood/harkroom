//! EC3(s92 결정 11) — 턴 맥락 층에 실을 글에서 비밀 꼴 문자열을 가린다. 서버 `core/secret_mask.rs` 와 **같은 표**다 —
//! 정본 `crates/fixtures/secret-mask/rules.json` 을 두 크레이트 시험이 대조한다. 이쪽은 서버 `turn.context` 문서를 못 받을 때
//! 러너가 사람 말 층을 로컬로 조립하는 길([`crate::human_words_pin`])에 쓴다.
//!
//! `\b` 는 ASCII 낱말 경계(`(?-u:\b)`)다 — 유니코드 경계면 `토큰sk-…` 처럼 한글에 붙은 값을 놓친다.
use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

pub struct MaskRule {
    pub id: &'static str,
    /// 가린 자리에 남는 이름 — 무슨 꼴이었는지만 알린다(값의 어느 부분도 남기지 않는다).
    pub label: &'static str,
    pub pattern: &'static str,
}

pub const RULES: [MaskRule; 16] = [
    MaskRule {
        id: "private-key",
        label: "개인 키",
        pattern: r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.*?)(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
    },
    MaskRule {
        id: "url-cred",
        label: "URL 안 자격",
        pattern: r"://[^\s:/@]{1,64}:[^\s]{1,256}@",
    },
    MaskRule {
        id: "harkroom",
        label: "Harkroom 토큰",
        pattern: r"(?-u:\b)(?:hrk[sitp]|hk(?:op|reg|hook)|murp)_[A-Za-z0-9_-]{16,}",
    },
    MaskRule {
        id: "sk",
        label: "API 키",
        pattern: r"(?-u:\b)sk-[A-Za-z0-9_-]{16,}",
    },
    MaskRule {
        id: "stripe",
        label: "Stripe 키",
        pattern: r"(?-u:\b)[sr]k_(?:live|test)_[A-Za-z0-9]{16,}",
    },
    MaskRule {
        id: "github",
        label: "GitHub 토큰",
        pattern: r"(?-u:\b)(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})",
    },
    MaskRule {
        id: "gitlab",
        label: "GitLab 토큰",
        pattern: r"(?-u:\b)glpat-[A-Za-z0-9_-]{20,}",
    },
    MaskRule {
        id: "aws",
        label: "AWS 키",
        pattern: r"(?-u:\b)(?:AKIA|ASIA)[0-9A-Z]{16}(?-u:\b)",
    },
    MaskRule {
        id: "slack",
        label: "Slack 토큰",
        pattern: r"(?-u:\b)(?:xox[a-z]|xapp)-[A-Za-z0-9-]{10,}",
    },
    MaskRule {
        id: "slack-webhook",
        label: "Slack 웹훅",
        pattern: r"hooks\.slack\.com/services/[A-Za-z0-9/_-]{16,}",
    },
    MaskRule {
        id: "google",
        label: "Google API 키",
        pattern: r"(?-u:\b)AIza[0-9A-Za-z_-]{35}",
    },
    MaskRule {
        id: "google-oauth",
        label: "Google OAuth 토큰",
        pattern: r"(?-u:\b)ya29\.[A-Za-z0-9_-]{20,}",
    },
    MaskRule {
        id: "npm",
        label: "npm 토큰",
        pattern: r"(?-u:\b)npm_[A-Za-z0-9]{36}",
    },
    MaskRule {
        id: "jwt",
        label: "JWT",
        pattern: r"(?-u:\b)eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
    },
    MaskRule {
        id: "bearer",
        label: "Bearer 값",
        pattern: r"(?i-u:\bbearer)[ \t]+[A-Za-z0-9._~+/=-]{16,}",
    },
    MaskRule {
        id: "basic",
        label: "Basic 값",
        pattern: r"(?i-u:\bbasic)[ \t]+[A-Za-z0-9+/]{16,}={0,2}",
    },
];

static COMPILED: LazyLock<Vec<(Regex, String)>> = LazyLock::new(|| {
    RULES
        .iter()
        .map(|r| {
            (
                Regex::new(r.pattern).expect("secret_mask 규칙"),
                format!("[비밀 가림: {}]", r.label),
            )
        })
        .collect()
});

/// 비밀 꼴을 `[비밀 가림: <꼴>]` 로 바꾼다. 걸린 것이 없으면 빌린 글 그대로다. 표 차례대로 건다(개인 키 덩어리 먼저).
/// 바꾼 글자에는 `<`·`&` 가 없어 이스케이프 앞뒤 어디에 걸어도 같다.
pub fn mask_secret_shapes(text: &str) -> Cow<'_, str> {
    replace_shapes(text, None)
}

/// 같은 표로 찾되 이름 없이 `mask` 하나로 바꾼다 — 한 줄로 줄이는 통지([`crate::turn_notice`])용.
pub fn mask_secret_shapes_as<'a>(text: &'a str, mask: &str) -> Cow<'a, str> {
    replace_shapes(text, Some(mask))
}

/// 글에서 알려진 비밀 꼴에 걸린 조각들.
pub fn secret_shapes(text: &str) -> Vec<String> {
    COMPILED
        .iter()
        .flat_map(|(re, _)| re.find_iter(text).map(|m| m.as_str().to_owned()))
        .collect()
}

/// lane 턴 env 에서 비밀로 볼 값들 — 사람이 키의 추가 설정에 적은 것이 여기 든다. 기준은 서버의 글 검사와 같다.
pub fn lane_secret_values(lane: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    harkroom_proto::exec_key_env_secret::secret_values(
        lane.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        &secret_shapes,
    )
}

fn replace_shapes<'a>(text: &'a str, mask: Option<&str>) -> Cow<'a, str> {
    let mut out: Cow<'a, str> = Cow::Borrowed(text);
    for (re, named) in COMPILED.iter() {
        let with = regex::NoExpand(mask.unwrap_or(named));
        if let Cow::Owned(s) = re.replace_all(&out, with) {
            out = Cow::Owned(s);
        }
    }
    out
}

#[cfg(test)]
#[path = "secret_mask_tests.rs"]
mod tests;
