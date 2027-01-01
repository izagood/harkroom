//! 사람이 쓴 글이 이 PR 의 머지를 시켰나 — 글자만 본다(DB 를 읽지 않는다). [`super::merge_asked_judge`] 가 쓴다.
//!
//! - 인용·코드(울타리, 네 칸 들여쓰기, 백틱)를 걷고 문장으로 가른다.
//! - 시킨 것은 문장 전체가 **저장소와 번호를 다 적은 PR** 과 머지하라는 말로만 이뤄지고([`ORDER`]), 뒤에서 무르거나 조건을 달지 않았을 때만이다.
//! - 그 밖에 이 PR 의 머지를 말한 문장은 [`Said::Doubt`], 하지 말라는 문장은 [`Said::Ban`] 이다.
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

/// 시킨 문장의 꼴 — 부르는 말, 나란히 적은 PR 들, 머지하라는 말로 **문장 전체**가 이뤄져야 한다.
static ORDER: LazyLock<Regex> = LazyLock::new(|| {
    let lead = r"(?:(?:<@[0-9a-f-]+>|@[\w.-]+|그럼|그러면|이제|지금|바로|좋아|오케이|ok|okay|네|응|please|pr|[-*])[,:]?\s+)*";
    let one = r"(?:\[[^\]]*\]\([^()\s]+\)|\(?(?:https?://)?(?:www\.)?github\.com/[\w.-]+/[\w.-]+/pull/\d+[^\s,()]*\)?|(?:[\w.-]+/[\w.-]+)?#\d+)(?:을|를|은|는|도|만)?";
    let list = format!(r"{one}(?:\s*(?:,|·|&|및|하고|이랑|랑|와|과|\band\b)?\s*{one})*");
    let how = r"(?:(?:둘\s?다|모두|전부|다|지금|바로|이제|그냥|빨리|얼른|꼭|(?:다시\s)?(?:묻지|물어보지)\s?말고)\s+)*";
    let end = r"(?:(?:진행\s*)?(?:해(?:\s?(?:줘요?|주세요|주십시오|라|요))?|하자|하세요|하십시오|부탁(?:해요?|합니다|드려요|드립니다)?)|진행|하고\s*(?:나한테\s*)?(?:알려|보고해)\s?(?:줘|주세요))?";
    re(&format!(
        r"^{lead}(?:{list}\s*{how}(?:머지|병합|merge)(?:를|을)?\s*{end}|merge\s+(?:pr\s+)?{list}(?:\s+(?:now|please))?\s*{end})[\s.!~。]*$"
    ))
});

/// 「묻지 말고」 — 머지가 아니라 물음을 말리는 말이라 막는 말을 찾기 전에 걷는다.
static UNASK: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:(?:나한테|저한테|내게|제게)\s*)?(?:(?:다시|또)\s*)?(?:물어\s?보지|묻지|물어\s?볼\s?필요)(?:는|도|를)?\s*(?:말|마|않|없)\S*|\bmerge\s+conflicts?\b",
    )
});

/// 머지를 막는 말.
static BAN: LazyLock<Regex> = LazyLock::new(|| {
    let m = r"(?:머지|병합|\bmerge)";
    let p = r"(?:는|은|를|을|도|만)?";
    re(&[
        // 머지 마 · 머지하지 마 · 머지는 아직 하지 마 · 머지 금지
        format!(r"{m}{p}\s*(?:마(?:세요|셔|라|요|십시오|시오)?(?:[\s.!,~?]|$)|말(?:고|아|자|것|라))"),
        format!(r"{m}{p}(?:\s+[^\s.!?]+){{0,2}}?\s*[^\s.!?]{{0,3}}하지(?:는|를|도|좀)?\s*(?:마|말)"),
        format!(r"{m}{p}(?:\s+[^\s.!?]+){{0,2}}?\s*(?:금지|보류|멈[춰추]|중단|중지|취소|스톱|그만|stop\b)"),
        format!(r"{m}{p}\s*(?:빼(?:고|줘|자)|미뤄|미루|나중에)"),
        // 머지하면 안 돼 · 머지해선 안 된다
        format!(r"{m}\S{{0,4}}(?:하면|해선|해서는|하면은)\s*안"),
        // 머지하고 싶은데 기다려
        format!(r"{m}(?:{p}|하고\s*싶\S*|하지\s*말고)\s*(?:좀|잠깐|일단)?\s*(?:기다려|기다리|대기)"),
        // 머지는 내가 할게 · 내가 머지할게
        format!(r"{m}{p}\s*(?:내가|제가|직접)\s*(?:직접\s*)?(?:할|하겠|누를)"),
        format!(r"(?:내가|제가)\s*(?:직접\s*)?{m}{p}\s*(?:할|하겠|누를)"),
        // 머지 전에 나한테 물어봐
        format!(r"{m}\S{{0,3}}\s*전에\S{{0,2}}\s.*(?:나한테|저한테|내게|제게|내\s|물어\s?(?:봐|보고|줘)|(?:허락|승인|확인)\s?(?:받|맡))"),
        r"\b(?:not|never|n['’]t|no|without|stop|hold|pause|cancel|avoid)\s+(?:\w+\s+){0,2}merg(?:e|ing)\b|n['’]t\s+(?:\w+\s+)?merge\b".into(),
        r"\bmerg(?:e|ing)\s+(?:is\s+)?(?:forbidden|blocked|banned|on\s+hold)\b|\b(?:i|i['’]ll|let\s+me)\s+(?:will\s+)?(?:do\s+the\s+)?merge\b".into(),
        r"\b(?:ask|check\s+with)\s+me\b.*\bmerg|\bmerg.*\b(?:ask|check\s+with)\s+me\b".into(),
    ]
    .join("|"))
});

/// 물음이면 막는 말이 아닌 것 — 「머지 안 해」 는 막는 말이고 「머지 안 돼?」 는 물음이다.
static BAN_STATED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:머지|병합|\bmerge)(?:는|은|를|을|도)?\s*(?:하지\s*않(?:는|아|을|기)|안\s?(?:돼|된다|됩|할|해|하))",
    )
});

/// 앞에서 시킨 것을 통째로 무르는 문장.
static STOP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:<@[0-9a-f-]+>|@[\w.-]+)\s+)?(?:아니(?:다|야|요)?|아|잠깐만?|음)?[\s,.]*(?:그거|그건|아직|일단)?\s*(?:하지\s?(?:마|말)\S*|취소\S*|멈춰\S*|중단\S*|보류\S*|기다려\S*|스톱|(?:please\s+)?(?:stop|wait|hold\s+(?:on|off)|cancel(?:\s+(?:that|it))?|never\s?mind|do\s+not|don['’]?t))(?:\s?(?:줘|주세요|봐|해))?[\s.!~。]*$",
    )
});

/// 앞에서 시킨 것을 무르거나 조건을 다는 낱말.
static HEDGE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"아니다|아니야|아닌데|하지\s?마|말고|말아|취소|기다|보류|멈[춰추]|중단|잠깐|잠시|대신|조건|(?:^|\s)단[,\s]|\b(?:wait|hold|cancel|actually|unless|stop|don['’]?t|not|until|instead|never\s?mind|revert|but)\b",
    )
});
static WHEN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:면|까지|전에|뒤에|다음에|후에)(?:[\s,.!]|$)|\b(?:if|when|once|after|before)\b")
});
static TELL: LazyLock<Regex> =
    LazyLock::new(|| re(r"알려|보고|말해|답해|공유|let\s+me\s+know|tell\s+me|report"));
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

fn bans(s: &str) -> bool {
    let s = UNASK.replace_all(s, " ");
    BAN.is_match(&s) || (BAN_STATED.is_match(&s) && !s.contains(['?', '？']))
}

/// 머지를 말하지 않은 문장이 앞에서 시킨 것을 무르나 — 통째로 무르면 `Ban`, 조건을 달거나 말을 바꾸면 `Doubt`.
fn back(s: &str) -> Option<Said> {
    let s = UNASK.replace_all(s, " ");
    if STOP.is_match(s.trim()) {
        Some(Said::Ban)
    } else if HEDGE.is_match(&s) || (WHEN.is_match(&s) && !TELL.is_match(&s)) {
        Some(Said::Doubt)
    } else {
        None
    }
}

/// 시킨 글보다 나중에 쓴 글이 그것을 무르나([`back`]). 머지를 말한 문장은 [`said`] 가 본다.
pub fn takes_back(body: &str) -> Option<Said> {
    let all: Vec<Said> = sentences(body)
        .iter()
        .filter(|s| !MERGE.is_match(s))
        .filter_map(|s| back(s))
        .collect();
    all.iter()
        .find(|s| **s == Said::Ban)
        .or(all.first())
        .copied()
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
        let merge = MERGE.is_match(&s);
        // 번호를 적었는데 모두 다른 PR 이면 이 PR 의 말이 아니다.
        let mut numbers = NUMBERS.captures_iter(&s).peekable();
        let ours = numbers.peek().is_none()
            || numbers.any(|c| c[1].parse::<i64>().is_ok_and(|n| n == number));
        if merge && ours && bans(&s) {
            return Some(Said::Ban);
        }
        if merge && target.is_match(&s) {
            got = match (got, ORDER.is_match(s.trim())) {
                (None | Some(Said::Order), true) => Some(Said::Order),
                _ => Some(Said::Doubt),
            };
        } else if got.is_some() && ours {
            match back(&s) {
                Some(Said::Ban) if !merge => return Some(Said::Ban),
                Some(_) => got = Some(Said::Doubt),
                None => {}
            }
        }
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
            "<@11111111-2222-4333-8444-555555555555> o/r#12 머지해",
            "o/r#12, o/r#13 둘 다 머지해줘",
            "o/r#13하고 o/r#12 머지해",
            "o/r#12 묻지 말고 머지해",
            "please merge o/r#12 now.",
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
            "o/r#12 리뷰하고 o/r#13 머지해",
            "o/r#12 머지 진행 상황 알려줘",
            "o/r#12 merge status 알려줘",
            "revert the merge of o/r#12",
            "o/r#12 머지해라고 한 적 없어",
            "o/r#12 머지해?",
            "o/r#12 머지해. 단, CI 초록이면",
            "o/r#12 머지해. CI 통과하면 머지해",
            "o/r#12 왜 아직 머지 안 됐어?",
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
            "머지 마",
            "머지 마세요",
            "머지하지마",
            "머지는 아직 하지 마",
            "머지 진행하지 마",
            "머지하면 안 돼",
            "머지 안 돼",
            "머지 멈춰",
            "머지 취소",
            "머지하지 말아줄래?",
            "merge 하지 마",
            "merge 금지",
            "stop merging",
            "hold the merge",
            "I'll merge it myself",
            "머지는 내가 할게",
            "내가 머지할게",
            "머지 전에 나한테 물어봐",
            "ask me before merging",
            "o/r#12 머지하고 싶은데 기다려줘",
            "o/r#12 머지해. 아니다 하지 마",
            "o/r#12 머지해\n취소",
        ] {
            assert_eq!(said(t, "o/r", 12), Some(Said::Ban), "{t}");
        }
        for t in [
            "머지 허락 미리 할테니까 물어보지 말고 진행해",
            "묻지 말고 머지해",
            "o/r#13 머지하지 마",
            "> 머지하지 마",
            "머지 전에 나한테 물어보지 말고 진행해",
            "머지할 때 묻지 마",
            "아직 머지 안 됐어?",
            "왜 머지 안 돼?",
            "머지가 안 돼",
            "머지될 때까지 기다려",
            "머지하고 배포는 하지 마",
            "내가 머지했어",
            "merge conflict 없이 올려",
        ] {
            assert_eq!(said(t, "o/r", 12), None, "{t}");
        }
        for (t, want) in [
            ("아니다 하지 마", Some(Said::Ban)),
            ("@bot 취소해줘", Some(Said::Ban)),
            ("wait", Some(Said::Ban)),
            ("CI 초록이면 해", Some(Said::Doubt)),
            ("다른 일은 하지 마", Some(Said::Doubt)),
            ("끝나면 알려줘", None),
            ("묻지 말고 진행해", None),
            ("고마워", None),
        ] {
            assert_eq!(takes_back(t), want, "{t}");
        }
    }
}
