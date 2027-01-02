//! EC3(s92 결정 11) — 턴 맥락 층에 실을 글에서 **비밀 꼴 문자열을 가린다**. 사람 말 원문·카드 물음·답처럼 서버 원문을
//! 그대로 싣는 층은 사람이 채팅에 붙인 토큰도 매 턴 다시 싣는다. 저장된 글은 바꾸지 않고 **실을 때** 가리므로 옛 글도 덮인다.
//!
//! 쓰기 검사([`super::content_scan`])의 `secret` 규칙은 걸림 표시만 하고 위치를 주지 않아 그대로 쓰지 못한다. 이 표는 그
//! 규칙이 잡는 꼴을 모두 잡는 상위 집합이다(시험 `covers_content_scan_secret_golden` 이 골든으로 확인한다). 같은 표를
//! 러너 `secret_mask.rs`(서버 문서를 못 받을 때의 로컬 조립)도 쓴다 — 정본은 `crates/fixtures/secret-mask/rules.json` 이고
//! 두 크레이트 시험이 이 표와 한 글자씩 대조한다.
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
    let mut out: Cow<'_, str> = Cow::Borrowed(text);
    for (re, mask) in COMPILED.iter() {
        if let Cow::Owned(s) = re.replace_all(&out, mask.as_str()) {
            out = Cow::Owned(s);
        }
    }
    out
}

/// 글에서 알려진 비밀 꼴에 걸린 조각들.
pub fn secret_shapes(text: &str) -> Vec<String> {
    COMPILED
        .iter()
        .flat_map(|(re, _)| re.find_iter(text).map(|m| m.as_str().to_owned()))
        .collect()
}

/// 글 전체에서 비밀 꼴이 걸리는 바이트 구간(겹치거나 맞닿으면 합친다)과 그 꼴의 가림 글자.
fn secret_ranges(text: &str) -> Vec<(std::ops::Range<usize>, &'static str)> {
    let mut found: Vec<(std::ops::Range<usize>, &'static str)> = Vec::new();
    for (re, mask) in COMPILED.iter() {
        for m in re.find_iter(text) {
            found.push((m.range(), mask.as_str()));
        }
    }
    found.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
    let mut merged: Vec<(std::ops::Range<usize>, &'static str)> = Vec::new();
    for (r, label) in found {
        match merged.last_mut() {
            Some((last, _)) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push((r, label)),
        }
    }
    merged
}

/// s108 — 글의 [start, end) 글자 구간(char 단위)을 가려서 잘라 온다. 비밀 꼴은 **글 전체에서** 먼저 찾으므로, 구간 경계가
/// 값 한가운데를 지나도(앞머리 `ghp_` 가 구간 밖) 구간 안에 든 조각이 가려진다 — 자른 뒤에 가리면 접두가 없는 조각은 어느 꼴에도
/// 걸리지 않는다. 구간이 글 밖이거나 비면 `None`(자르기 `cut` 과 같은 판정).
pub fn mask_span(body: &str, start: usize, end: usize) -> Option<String> {
    if end <= start {
        return None;
    }
    let mut idx = body
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(body.len()));
    let bs = idx.nth(start)?;
    let be = idx.nth(end - start - 1)?;
    let mut out = String::new();
    let mut at = bs;
    for (r, label) in secret_ranges(body) {
        if r.end <= at || r.start >= be {
            continue;
        }
        if r.start > at {
            out.push_str(&body[at..r.start]);
        }
        out.push_str(label);
        at = r.end.min(be);
    }
    if at < be {
        out.push_str(&body[at..be]);
    }
    // 합친 구간 밖에서 가림 뒤에 새로 드러나는 꼴은 없지만, 한 번 더 걸어 `mask_secret_shapes` 와 같은 결과를 보장한다.
    Some(mask_secret_shapes(&out).into_owned())
}

#[cfg(test)]
#[path = "secret_mask_tests.rs"]
mod tests;
