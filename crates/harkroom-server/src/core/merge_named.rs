//! 사람이 쓴 글이 이 PR 의 머지를 시켰나 — 글자만 본다(DB 를 읽지 않는다). [`super::merge_asked_judge`] 가 쓴다.
//!
//! - 인용·코드(울타리, 네 칸 들여쓰기, 백틱)를 걷고 문장으로 가른다. 인용 바로 아래에 `>` 없이 이어 쓴 줄은 막는 말로만 읽는다.
//! - 시킨 것은 문장 전체가 **저장소와 번호를 다 적은 PR** 과 머지하라는 말로만 이뤄지고([`ORDER`]), 같은 글의 다른 문장이 모두 조건이 될 수 없는
//!   말([`PLAIN`])일 때만이다. 「머지」처럼 명사로 끝나면 글 전체가 그 문장뿐이어야 한다.
//! - 막는 말은 넓게 읽는다: 머지를 말한 문장에 부정·미룸·물음 낱말([`NO`]·[`SOFT`])이 있으면 [`Said::Ban`] 이다. 잘못 막으면 카드 한 장이다.
//! - 그 밖에 이 PR 의 머지를 말한 문장은 [`Said::Doubt`] 다.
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

static MERGE: LazyLock<Regex> =
    LazyLock::new(|| re(r"머지|병합|(?:^|[^a-z])merg(?:e|ed|es|ing)(?:[^a-z]|$)"));
/// 막는 말에서만 머지로 읽는 낱말.
static JOIN: LazyLock<Regex> = LazyLock::new(|| re(r"합치|합쳐|합칠"));

const LEAD: &str = r"(?:(?:<@[0-9a-f-]+>|@[\w.-]+|그럼|그러면|이제|지금|바로|좋아|오케이|ok|okay|네|응|please|pr|[-*])[,:]?\s+)*";
const ONE: &str = r"(?:\[[^\]]*\]\([^()\s]+\)|\(?(?:https?://)?(?:www\.)?github\.com/[\w.-]+/[\w.-]+/pull/\d+[^\s,()]*\)?|(?:[\w.-]+/[\w.-]+)?#\d+)(?:을|를|은|는|도|만)?";

fn prs() -> String {
    format!(r"{ONE}(?:\s*(?:,|·|&|및|하고|이랑|랑|와|과|\band\b)?\s*{ONE})*")
}

/// 시킨 문장의 꼴 — 부르는 말, 나란히 적은 PR 들, 머지하라는 말로 **문장 전체**가 이뤄져야 한다.
static ORDER: LazyLock<Regex> = LazyLock::new(|| {
    let list = prs();
    let how = r"(?:(?:둘\s?다|모두|전부|다|지금|바로|이제|그냥|빨리|얼른|꼭|(?:다시\s)?(?:묻지|물어보지)\s?말고)\s+)*";
    let end = r"(?:(?:진행\s*)?(?:해(?:\s?(?:줘요?|주세요|주십시오|라|요))?|하자|하세요|하십시오|부탁(?:해요?|합니다|드려요|드립니다)?)|진행|하고\s*(?:나한테\s*)?(?:알려|보고해)\s?(?:줘|주세요))?";
    re(&format!(
        r"^{LEAD}(?:{list}\s*{how}(?:머지|병합|merge)(?:를|을)?\s*{end}|merge\s+(?:pr\s+)?{list}(?:\s+(?:now|please))?\s*{end})[\s.!~。]*$"
    ))
});

/// 명사로 끝난 시킨 문장 — 할 일 목록의 한 줄일 수 있다.
static NOUN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:머지|병합|merge|진행)(?:를|을)?[\s.!~。]*$"));

/// 시킨 문장 곁에 있어도 조건이 아닌 문장 — 짧은 대꾸와 끝나면 알려 달라는 말.
static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^{LEAD}(?:{ACK}|(?:(?:다\s*)?(?:끝나면|되면|완료되면|머지되면)\s*)?(?:나한테\s*)?(?:알려|보고해|말해)\s?(?:줘요?|주세요)|let\s+me\s+know(?:\s+when\s+(?:it['’]?s\s+)?done)?)[\s.!~。]*$"
    ))
});
const ACK: &str = r"(?:확인(?:했어요?|했습니다|함)?|고마워요?|고맙습니다|감사(?:해요?|합니다)?|수고(?:했어요?|했습니다)?|잘했어요?|좋아요?|오케이|네|응|ok|okay|thanks|thank\s+you|lgtm)";
static THANKS: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{LEAD}(?:{ACK}[\s,.!~]*)+$")));
/// 알려 달라는 말로 끝난 문장.
static TELLS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:알려|보고해|말해|공유해|설명해)\s?(?:줘요?|주세요|줄래)?[\s.!~。]*$"));

/// 머지를 말리지 않는 말 — 물음이나 멈춤을 말리는 말(「묻지 말고」·「멈추지 말고」)과 허락이 필요 없다는 말. 막는 말을 찾기 전에 걷는다.
static UNASK: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"(?:(?:나한테|저한테|내게|제게)\s*)?(?:(?:다시|또)\s*)?(?:물어\s?보지|묻지|물어\s?볼\s?필요|멈추지|쉬지|기다리지|미루지|망설이지|걱정하지)(?:는|도|를)?\s*(?:말|마|않|없)\S*",
        r"(?:승인|허락|허가|확인|질문)(?:은|는|이|도|을)?\s*(?:받을\s*)?필요(?:는|도|가)?\s?없\S*",
        r"(?:승인|허락|허가|질문|중단|멈춤)\s?없이",
        r"(?:승인|허락)(?:을|은|도)?\s?(?:했어|했으니|했다|할게|할테니|할\s테니|해\s?줄\S*|함|합니다)",
        r"\bmerge\s+conflicts?\b|\b(?:no\s+need\s+to|without|don['’]?t|do\s+not)\s+(?:ask(?:ing)?|wait(?:ing)?|stop(?:ping)?)\b",
    ]
    .join("|"))
});

/// 머지를 말한 문장에 있으면 막는 말로 보는 낱말.
static NO: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"지\s*(?:는|를|도|좀|들)?\s*(?:마|말)",
        r"(?:^|[\s,(]|머지|병합|merge|는|은|를|을|도)(?:마(?:세요|셔|라|요|십시오|시오)?(?:[\s.!,~?]|$)|말(?:고|아|자|것|라))",
        r"금지|보류|중단|중지|취소|스톱|그만|멈[춰추춤출]|미[뤄루룰룬]|빼|제외|싫|됐고|필요\s?(?:는|도|가|까지)?\s*없|놔\s?[둬두]|냅둬|내버려",
        r"(?:^|[^지])막(?:아|자|고|는|기|혀|힌|을)",
        r"\b(?:not|never|no|without|stop|hold|pause|cancel|avoid|forbid(?:den)?|block(?:ed)?|skip|dont|except)\b|n['’]t\b",
    ]
    .join("|"))
});
/// [`NO`] 와 같지만, 이미 된 일을 말하거나([`DONE`]) 왜 안 됐는지 묻는([`WHY_NOT`]) 문장에서는 막는 말이 아닌 것.
static SOFT: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"(?:^|[\s,(]|머지|병합|merge|[면서가는은도])안(?:[\s.!?,]|돼|됐|되|된|됩|됨|할|해|하|한|했)|않|(?:^|[^잘])못",
        r"아직|나중|이따|잠깐|잠시|승인|허락\s?(?:을\s?)?받|확인\s?(?:을\s?)?받|물어|묻|(?:^|[\s,(])(?:내가|제가|직접|사람이)(?:\s|$)|\S(?:는|은)\s?사람이",
        r"\b(?:later|yet|wait|myself|ask|approval|i['’]ll|i\s+will|let\s+me\s+merge)\b",
    ]
    .join("|"))
});
static DONE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:머지|병합)(?:함|했어요?|했다|했음|됐어요?|됐다|됨|완료)[\s.!~。]*$"));
static WHY_NOT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:머지|병합|merge)(?:가|는|은|도|를)?\s*(?:왜\s*|아직\s*)*(?:안|못)\s?(?:(?:돼|됐|되|했)(?:요|어|어요|나|나요|지|지요|죠|니|냐|습니까)?|된\s?거\S{0,3}|한\s?거\S{0,3})\s*[?？]+\s*$",
    )
});

/// 다른 PR 만 말리는 문장 — 그 PR 들 바로 뒤에 머지하지 말라는 말만 있을 때다. 「#1 은 됐고 머지하지 마」 는 아니다.
static ELSEWHERE: LazyLock<Regex> = LazyLock::new(|| {
    let list = prs();
    re(&format!(
        r"^{LEAD}(?:{list}\s*(?:(?:아직|지금|일단|절대)\s+)?(?:머지|병합|merge)(?:는|를|을)?\s*(?:하지\s?(?:마|말)\S*|마(?:세요|라|요)?|금지|보류(?:해\s?\S*)?|취소(?:해\s?\S*)?|하면\s안\s?돼요?)|(?:do\s+not|don['’]?t|never)\s+merge\s+(?:pr\s+)?{list})[\s.!~。]*$"
    ))
});

/// 머지를 막는 말 — 낱말만으로는 못 가리는 꼴.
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

/// 앞에서 시킨 것을 통째로 무르는 문장.
static STOP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:<@[0-9a-f-]+>|@[\w.-]+)\s+)?(?:아니(?:다|야|요)?|아|잠깐만?|음)?[\s,.]*(?:(?:그거|그건|이거|이건|아직|일단|지금|이제|당장|다|전부|모두|작업|그냥)\s*)*(?:하지\s?(?:마|말)\S*|취소\S*|멈춰\S*|중단\S*|보류\S*|기다려\S*|스톱|그만(?:해|하자|둬|두자|하세요)?|중지\S*|안\s?(?:돼|된다|됩니다)요?|관둬|아니(?:요|야|오)?|no(?:pe)?|(?:please\s+)?(?:stop|wait|hold\s+(?:on|off)|cancel(?:\s+(?:that|it))?|never\s?mind|do\s+not|don['’]?t))(?:\s?(?:줘|주세요|봐|해))?[\s.!~。]*$",
    )
});

/// 앞에서 시킨 것을 무르거나 조건을 다는 낱말.
static HEDGE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"아니다|아니야|아닌데|하지\s?마|말고|말아|취소|기다|보류|멈[춰추]|중단|잠깐|잠시|대신|조건|먼저|받고|(?:^|\s)단[,\s]|\b(?:wait|hold|cancel|actually|unless|stop|don['’]?t|not|until|instead|never\s?mind|revert|but)\b",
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

/// 문장 하나(소문자). `loose` 는 인용 바로 아래에 `>` 없이 이어 쓴 줄 — 누구 말인지 몰라 시킨 말로는 읽지 않는다.
struct Line {
    text: String,
    loose: bool,
}

/// 사람이 제 말로 쓴 문장들.
fn sentences(body: &str) -> Vec<Line> {
    let mut open: Option<(char, usize)> = None;
    let mut quoted = false;
    // 이어진 같은 갈래의 줄 묶음 — 백틱은 줄을 넘어 짝지을 수 있다.
    let mut parts: Vec<(bool, String)> = vec![];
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
            continue;
        }
        if deep && !quoted {
            continue;
        }
        if let Some((c, n, _)) = fence(l) {
            open = Some((c, n));
            quoted = false;
            continue;
        }
        if l.trim_start().starts_with('>') {
            quoted = true;
            continue;
        }
        match parts.last_mut() {
            Some((q, t)) if *q == quoted => {
                t.push_str(l);
                t.push('\n');
            }
            _ => parts.push((quoted, format!("{l}\n"))),
        }
    }
    let mut out = vec![];
    for (loose, text) in parts {
        let text = without_spans(&text).to_lowercase();
        let mut cur = String::new();
        let mut push = |cur: &mut String| {
            let text = std::mem::take(cur);
            if !text.trim().is_empty() {
                out.push(Line {
                    text: text.trim().to_owned(),
                    loose,
                });
            }
        };
        let mut it = text.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\n' {
                cur.push(c);
            }
            let stop = matches!(c, '.' | '!' | '?' | '。' | '？' | '！')
                && it.peek().is_none_or(|n| n.is_whitespace());
            if c == '\n' || stop {
                push(&mut cur);
            }
        }
        push(&mut cur);
    }
    out
}

/// 머지를 말하고, 그것을 막는 낱말이 있나.
fn bans(s: &str) -> bool {
    let s = UNASK.replace_all(s, " ");
    if !(MERGE.is_match(&s) || JOIN.is_match(&s)) {
        return false;
    }
    if BAN.is_match(&s) || NO.is_match(&s) {
        return true;
    }
    if DONE.is_match(&s) {
        return false;
    }
    let left = WHY_NOT.replace(&s, " ");
    let asked = matches!(left, std::borrow::Cow::Owned(_));
    let left = if asked {
        left.replace("아직", " ")
    } else {
        left.into_owned()
    };
    SOFT.is_match(&left)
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
        .filter(|s| !MERGE.is_match(&s.text))
        .filter_map(|s| back(&s.text))
        .collect();
    all.iter()
        .find(|s| **s == Said::Ban)
        .or(all.first())
        .copied()
}

/// 일을 시킨 글이 정말 새로 시키나 — 묻기만 하거나, 알려 달라거나, 대꾸만 하거나, 무르는 말뿐이면 아니다.
pub fn gives_work(body: &str) -> bool {
    sentences(body).iter().any(|s| {
        let t = s.text.as_str();
        !s.loose
            && !t.ends_with(['?', '？'])
            && !THANKS.is_match(t)
            && !TELLS.is_match(t)
            && back(t).is_none()
            && !bans(t)
    })
}

/// 머지할 PR 하나.
pub struct Pr {
    target: Regex,
    number: i64,
}

impl Pr {
    /// `repo` 는 `owner/name`.
    pub fn new(repo: &str, number: i64) -> Option<Self> {
        let name = regex::escape(&repo.trim().to_lowercase());
        let target = Regex::new(&format!(
            r"(?:^|[\s(])(?:(?:https?://)?(?:www\.)?github\.com/{name}/pull/|{name}#){number}(?:[^0-9]|$)"
        ))
        .ok()?;
        Some(Self { target, number })
    }

    /// 번호를 적었는데 모두 다른 PR 이면 이 PR 의 말이 아니다.
    fn ours(&self, s: &str) -> bool {
        let mut numbers = NUMBERS.captures_iter(s).peekable();
        numbers.peek().is_none()
            || numbers.any(|c| c[1].parse::<i64>().is_ok_and(|n| n == self.number))
    }
}

/// 글이 이 PR 의 머지를 두고 한 말. 여럿이면 막는 쪽이 이긴다.
pub fn said(body: &str, pr: &Pr) -> Option<Said> {
    let all = sentences(body);
    let order = |s: &Line| !s.loose && ORDER.is_match(&s.text);
    let mut got = None;
    for s in &all {
        let t = s.text.as_str();
        if order(s) {
            if pr.target.is_match(t) {
                got = got.or(Some(Said::Order));
            }
            continue;
        }
        if bans(t) && (pr.ours(t) || !ELSEWHERE.is_match(t)) {
            return Some(Said::Ban);
        }
        if MERGE.is_match(t) {
            if !s.loose && pr.target.is_match(t) {
                got = Some(Said::Doubt);
            }
        } else if got.is_some() && pr.ours(t) && back(t) == Some(Said::Ban) {
            return Some(Said::Ban);
        }
    }
    if got != Some(Said::Order) {
        return got;
    }
    let plain = all.iter().all(|s| order(s) || PLAIN.is_match(&s.text));
    let noun = all.len() > 1 && all.iter().any(|s| order(s) && NOUN.is_match(&s.text));
    Some(if plain && !noun {
        Said::Order
    } else {
        Said::Doubt
    })
}

/// 카드의 물음 `question` 에 `answer` 로 답한 것이 이 PR 의 머지를 말리나 — 답에 머지를 적지 않아도, 머지할지 물은 카드면 부정하는 답을 막는 말로 본다.
pub fn declines(question: &str, answer: &str, pr: &Pr) -> bool {
    pr.ours(&question.to_lowercase())
        && sentences(question)
            .iter()
            .any(|s| MERGE.is_match(&s.text) && s.text.contains(['?', '？']))
        && sentences(answer).iter().any(|s| {
            let t = UNASK.replace_all(&s.text, " ");
            STOP.is_match(t.trim()) || NO.is_match(&t) || SOFT.is_match(&t)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(body: &str, repo: &str, number: i64) -> Option<Said> {
        super::said(body, &Pr::new(repo, number).unwrap())
    }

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
            "@bot o/r#12 머지",
            "o/r#12 머지해\no/r#13 머지해\n고마워",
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
            "CI 통과하면,\no/r#12 머지해",
            "리뷰 OK 나오면 아래대로 해줘.\n- o/r#12 머지해",
            "남은 일\n- o/r#12 머지\n- 문서",
            "o/r#12 머지\n이거 왜 안 됐어?",
            "o/r#12 머지\n끝나면 알려줘",
            "o/r#12 머지해\n리뷰 먼저 받고",
            "o/r#12 머지해. 리뷰 통과 시에만",
            "그만\no/r#12 머지해",
            "> 앞 글\n이러면\n\no/r#12 머지해",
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
            "merge는 하지 마",
            "> 앞 글\n머지 마",
            "머지까지는 하지 마",
            "머지는 승인받고 해",
            "머지는 물어보고 해",
            "머지할 때 물어봐",
            "머지하지 않았으면 좋겠어",
            "머지할 필요 없어",
            "머지 누르지 마",
            "머지 막아줘",
            "머지는 사람이 할게",
            "dont merge",
            "o/r#13은 됐고 머지하지 마",
            "#13 말고는 머지하지 마",
            "o/r#13 머지하고 나머지는 하지 마",
            "머지하고 배포는 하지 마",
            "머지가 안 돼",
            "머지 안 했으면?",
            "머지하면 안 돼?",
            "main에 합치지 마",
            "머지 안 해도 돼",
            "허락 필요 없지만 머지는 하지 마",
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
            "머지될 때까지 기다려",
            "작업 끝날 때까지 멈추지 말고 계속 해 머지 허락 미리 할테니까 물어보지 말고 진행해",
            "승인 없이 머지해",
            "머지 승인했어",
            "내가 직접 머지함",
            "아직 머지 안 된거야?",
            "이 마지막 PR까지 머지하고 정말 중요한 안내 문서 써줘",
            "내가 머지했어",
            "merge conflict 없이 올려",
        ] {
            assert_eq!(said(t, "o/r", 12), None, "{t}");
        }
        for (t, want) in [
            ("아니다 하지 마", Some(Said::Ban)),
            ("@bot 취소해줘", Some(Said::Ban)),
            ("wait", Some(Said::Ban)),
            ("그만", Some(Said::Ban)),
            ("그만해", Some(Said::Ban)),
            ("중지", Some(Said::Ban)),
            ("안 돼", Some(Said::Ban)),
            ("no", Some(Said::Ban)),
            ("> 앞 글\n일단 다 멈춰", Some(Said::Ban)),
            ("안 돼?", None),
            ("멈추지 마", None),
            ("CI 초록이면 해", Some(Said::Doubt)),
            ("다른 일은 하지 마", Some(Said::Doubt)),
            ("끝나면 알려줘", None),
            ("묻지 말고 진행해", None),
            ("고마워", None),
        ] {
            assert_eq!(takes_back(t), want, "{t}");
        }
    }

    #[test]
    fn new_work_and_card_answers() {
        for (t, want) in [
            ("@bot 진행해", true),
            ("이거 왜 이래? 고쳐줘", true),
            ("@bot 고마워!", false),
            ("@bot 네, 수고했어", false),
            ("@bot 진행상황 알려줘", false),
            ("@bot 됐어?", false),
            ("@bot 그만", false),
            ("@bot 머지하지 마", false),
        ] {
            assert_eq!(gives_work(t), want, "{t}");
        }
        let pr = Pr::new("o/r", 12).unwrap();
        for (q, a, want) in [
            ("o/r#12 머지할까요?", "하지 않기", true),
            ("머지할까?", "아니요", true),
            ("머지할까?", "나중에", true),
            ("머지할까?", "머지하기", false),
            ("o/r#13 머지할까?", "하지 않기", false),
            ("기본값을 바꿀까? 머지는 됐다.", "바꾸지 않기", false),
        ] {
            assert_eq!(declines(q, a, &pr), want, "{q} {a}");
        }
    }
}
