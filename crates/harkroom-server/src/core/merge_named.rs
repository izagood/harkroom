//! 사람이 쓴 글이 이 PR 의 머지를 시켰나 — 글자만 본다(DB 를 읽지 않는다). [`super::merge_asked_judge`] 가 쓴다.
//!
//! - 인용·코드(울타리, 네 칸 들여쓰기, 백틱)를 걷고 문장으로 가른다.
//! - 시킨 것은 한 문장에 **저장소와 번호를 다 적은 PR** 과 머지하라는 말이 함께 있고, 부정·물음·조건이 없을 때만이다.
//! - 그 밖에 머지를 말한 문장은 [`Said::Doubt`], 하지 말라는 문장은 [`Said::Ban`] 이다.
use regex::Regex;
use std::sync::LazyLock;

/// 글 하나가 이 PR 의 머지를 두고 한 말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// 이 PR 을 콕 집어 머지하라고 했다.
    Order,
    /// 이 PR 의 머지를 말했지만 시킨 것인지 모른다.
    Doubt,
    /// 머지하지 말라고 했다(다른 PR 만 적은 문장은 빼고).
    Ban,
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static pattern")
}

static MERGE: LazyLock<Regex> = LazyLock::new(|| re(r"머지|병합|\bmerg(?:e|ed|es|ing)\b"));
static ORDER: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:머지|병합)(?:를|을)?\s*(?:해|하세요|하고|하자|진행|부탁|$)|\bmerge\b")
});
static UNSURE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\?|？|하지|않|말|금지|보류|빼고|제외|대신|안\s|못|까|[^머]지\s|는지|나요|인가|어때|면|해도|해야|했|됐|된|되었|전에|뒤|후에|다음|충돌|\b(?:not|never|no|without|except|unless|if|when|once|after|before|until|should|can|could|may|did|does|was|is|conflicts?|queue|commit|instead)\b|n['’]t\b",
    )
});
static BAN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:머지|병합)(?:는|은|를|을|도)?\s*(?:하지|안\s|금지|말|보류|빼)|\b(?:not|never|n['’]t|no|without)\s+(?:\w+\s+)?merg(?:e|ing)\b|n['’]t\s+(?:\w+\s+)?merge\b",
    )
});
static NUMBERS: LazyLock<Regex> = LazyLock::new(|| re(r"(?:#|/pull/)(\d+)"));

/// 울타리 줄이면 (글자, 길이, 뒤에 다른 글이 없나).
fn fence(line: &str) -> Option<(char, usize, bool)> {
    let c = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = line.chars().take_while(|x| *x == c).count();
    (n >= 3).then(|| (c, n, line[n..].trim().is_empty()))
}

/// 백틱 묶음을 표지 글자로 바꾼다. 짝이 없는 백틱은 글자로 남긴다.
fn without_spans(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let run = |i: usize| c[i..].iter().take_while(|x| **x == '`').count();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] != '`' {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let n = run(i);
        let mut j = i + n;
        let mut end = None;
        while j < c.len() {
            if c[j] == '`' {
                let m = run(j);
                if m == n {
                    end = Some(j + m);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match end {
            Some(e) => {
                out.push('\u{fffc}');
                i = e;
            }
            None => {
                out.extend(std::iter::repeat_n('`', n));
                i += n;
            }
        }
    }
    out
}

/// 사람이 제 말로 쓴 문장들(소문자).
fn sentences(body: &str) -> Vec<String> {
    let mut open: Option<(char, usize)> = None;
    let mut quoted = false;
    let mut text = String::new();
    for line in body.lines() {
        let l = line.trim_start_matches(' ');
        let deep = line.len() - l.len() >= 4 || l.starts_with('\t');
        if let Some((c, n)) = open {
            if !deep && fence(l).is_some_and(|(d, m, bare)| d == c && m >= n && bare) {
                open = None;
            }
            continue;
        }
        if l.trim().is_empty() {
            quoted = false;
            text.push('\n');
            continue;
        }
        if deep {
            continue;
        }
        if let Some((c, n, _)) = fence(l) {
            open = Some((c, n));
            quoted = false;
            continue;
        }
        quoted |= l.starts_with('>');
        if !quoted {
            text.push_str(l);
            text.push('\n');
        }
    }
    let text = without_spans(&text).to_lowercase();
    let mut out = vec![];
    let mut cur = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\n' {
            cur.push(c);
        }
        let stop = matches!(c, '.' | '!' | '?' | '。' | '？' | '！')
            && it.peek().is_none_or(|n| n.is_whitespace());
        if (c == '\n' || stop) && !cur.trim().is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// 글이 `repo`(`owner/name`)의 `number` 번 PR 머지를 두고 한 말. 여럿이면 막는 쪽이 이긴다.
pub fn said(body: &str, repo: &str, number: i64) -> Option<Said> {
    let name = regex::escape(&repo.trim().to_lowercase());
    let Ok(target) = Regex::new(&format!(
        r"(?:^|[\s(])(?:(?:https?://)?(?:www\.)?github\.com/{name}/pull/|{name}#){number}(?:[^0-9]|$)"
    )) else {
        return Some(Said::Doubt);
    };
    let mut got = None;
    for s in sentences(body) {
        if !MERGE.is_match(&s) {
            continue;
        }
        let named = target.is_match(&s);
        // 번호를 적었는데 모두 다른 PR 이면 이 PR 의 말이 아니다.
        let mut numbers = NUMBERS.captures_iter(&s).peekable();
        let ours = numbers.peek().is_none()
            || numbers.any(|c| c[1].parse::<i64>().is_ok_and(|n| n == number));
        if ours && BAN.is_match(&s) {
            return Some(Said::Ban);
        }
        if !named {
            continue;
        }
        let order = ORDER.is_match(s.trim()) && !UNSURE.is_match(&s);
        got = match (got, order) {
            (None | Some(Said::Order), true) => Some(Said::Order),
            _ => Some(Said::Doubt),
        };
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_order_with_the_full_name_counts() {
        for t in [
            "o/r#12 머지해",
            "O/R#12를 머지해줘",
            "@bot o/r#12 merge",
            "merge https://github.com/o/r/pull/12",
            "[PR](https://github.com/o/r/pull/12/files) 머지 부탁",
            "(github.com/o/r/pull/12) 머지 진행해",
            "확인했어.\no/r#12 머지하고 알려줘",
            "```\nx\n```\no/r#12 머지해",
            "````\n```\n````\no/r#12 머지해",
            "> 앞 글\n\no/r#12 머지해",
            "o/r#12 머지해. 끝나면 알려줘",
        ] {
            assert_eq!(said(t, "O/r", 12), Some(Said::Order), "{t}");
        }
        for t in [
            "#12 머지해",
            "머지해",
            "o/r#123 머지해",
            "xo/r#12 머지해",
            "z/o/r#12 머지해",
            "https://github.com/o/r/issues/12 머지해",
            "https://example.com/?x=o/r#12 머지해",
            "https://example.com/?u=https://github.com/o/r/pull/12 머지해",
            "https://github.com.example.com/o/r/pull/12 머지해",
            "[o/r#12](https://example.com) 머지해",
            "> o/r#12 머지해",
            "> 앞 글\no/r#12 머지해",
            "```\no/r#12 머지해\n```",
            "```\n~~~\no/r#12 머지해\n```",
            "````\n```\no/r#12 머지해\n````",
            "```\no/r#12 머지해",
            "    o/r#12 머지해",
            "\to/r#12 머지해",
            "`o/r#12` 머지해",
            "`` o/r#12 머지해 ``",
            "o/r#12 봐줘",
            "o/r#12 봐줘\n다른 건 머지해",
        ] {
            assert_eq!(said(t, "o/r", 12), None, "{t}");
        }
        for t in [
            "o/r#12 머지할까?",
            "o/r#12 머지해도 돼",
            "CI 초록이면 o/r#12 머지해",
            "o/r#12 머지됐어",
            "o/r#12 머지 권한 카드 봐줘",
            "merge o/r#12 after the review",
            "o/r#12 머지해\no/r#12 머지할까?",
        ] {
            assert_eq!(said(t, "o/r", 12), Some(Said::Doubt), "{t}");
        }
    }

    #[test]
    fn a_ban_wins_but_other_words_about_cards_do_not_ban() {
        for t in [
            "o/r#12 머지하지 마",
            "PR만 올리고 머지는 하지 마",
            "머지 금지",
            "머지는 보류",
            "don't merge yet",
            "do not merge o/r#12",
            "#12 머지하지 마",
            "o/r#12 머지해\n아니다 머지하지 마",
        ] {
            assert_eq!(said(t, "o/r", 12), Some(Said::Ban), "{t}");
        }
        for t in [
            "머지 허락 미리 할테니까 물어보지 말고 진행해",
            "묻지 말고 머지해",
            "o/r#13 머지하지 마",
            "> 머지하지 마",
        ] {
            assert_eq!(said(t, "o/r", 12), None, "{t}");
        }
    }
}
