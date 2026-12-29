//! 카드 여러 장을 링크한 글 답이 그 카드들을 모두 가리키는가(순수 판정).
//!
//! 한 글이 링크한 카드는 함께 정해진다. 그래서 여러 장일 때는 카드 전부에 닿는다고 읽을 수 있는 말로만 이뤄진 글만 정하고, 모르는 말이
//! 하나라도 있으면 모두 기다리게 둔다.

use std::sync::LazyLock;

use regex::Regex;

use super::chat_approval_parse::{CARD_MARK, KO_END, marked_text, re};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Several {
    /// 어느 카드를 말하는지 분명하지 않다.
    Unclear,
    /// 「머지해」라고만 했다 — 머지 카드만 가리킨 말이다.
    Merges,
    All,
}

/// 쉼·줄바꿈처럼 뜻이 없는 글자.
const GAP: &str = r"(?:\s|[.,;:!…ㅎㅋ👍🙏])";
/// 카드 바로 뒤에 붙는 조사와 잇는 말.
const JOIN: &str = r"(?:이?랑|와|과|하고|도|을|를|및|그리고|또|&|\+|/|and|also|같이|함께)";
const NOUN: &str = r"(?:카드|요청|명령어?|작업|권한|머지|pr|건|개|장|가지)";

fn grant() -> String {
    format!(
        r"(?:(?:(?:승인|허락|머지|진행)(?:{KO_END}|하고|이?요)?|머지만)~?|(?:please\s+)?approved?(?:\s+(?:it|this|that|them|these|both|all))?)"
    )
}
/// 때·횟수·허락의 범위를 말하는 말 — 카드마다 똑같이 걸린다.
fn limit() -> String {
    r"(?:딱\s*)?(?:(?:이번|요번)(?:\s*(?:한\s*번|(?:한\s*)?턴|한\s*회|일\s*회))?(?:에만|에|만)?|이\s*턴(?:에만|에|만)?|(?:한|1)\s*(?:번|턴)만|(?:1|일)\s*회(?:만)?|(?:지금|오늘)만|오늘\s*(?:하루|까지)만?|(?:하루|이틀|사흘|일주일|(?:[0-9]{1,3}|한|두|세)\s*(?:분|시간|일))\s*(?:동안|간)?만?|임시로|이\s*(?:채널|위임장)(?:\s*(?:에서|동안))?만?|(?:just\s+)?once|(?:just\s+|only\s+)?this\s+(?:time|turn|channel)(?:\s+only)?|for\s+(?:now|today|this\s+mandate))".to_string()
}
/// 카드 전부를 가리키는 말. 수를 적었으면 링크한 카드 수와 같아야 한다.
fn every(cards: usize) -> String {
    let (alone, counting) = match cards {
        2 => ("둘", "두"),
        3 => ("셋", "세"),
        4 => ("넷", "네"),
        _ => ("다섯", "다섯"),
    };
    let both = if cards == 2 {
        r"|both(?:\s+of\s+them)?"
    } else {
        ""
    };
    let this = "(?:이|그|저|위)";
    format!(
        r"(?:(?:{this}\s*(?:거|것)?\s*)?(?:{NOUN}들?\s*)?(?:(?:{alone}|(?:{counting}|{cards})\s*{NOUN})\s*(?:모두|전부|다)?|모두|전부|다|모든\s*{NOUN})(?:를|을)?|{this}\s*(?:거|것|{NOUN})들(?:\s*(?:모두|전부|다))?(?:을)?|these|them|all(?:\s+(?:of\s+(?:them|these)|{cards}|cards))?{both})"
    )
}

/// 카드 사이에 오는 말 — 잇는 말과 승인하는 말뿐이다.
static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^{GAP}*(?:{JOIN}{GAP}*)*(?:(?:이(?:거|것)도|{}|{}){GAP}*(?:{JOIN}{GAP}*)*)*$",
        grant(),
        limit()
    ))
});
/// 첫 카드 앞과 끝 카드 뒤에 오는 말. 링크할 수 있는 카드 수(2~5)마다 하나다.
static AROUND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    (2..=5)
        .map(|n| {
            re(&format!(
                r"^{GAP}*(?:{JOIN}{GAP}*)*(?:(?:이(?:거|것)도|{}|{}|{}|ci\s*무시(?:하고|해)?|ignore\s+(?:the\s+)?ci|네|넵|예|응|그래|ㅇㅇ|ㅇㅋ|오케이|ok(?:ay)?|yes|좋아요?|(?:확인|검토)했(?:어|고|습니다)요?|봤(?:어|고|습니다)요?|(?:다\s*)?(?:문제\s*없|괜찮)(?:네|어|다|습니다)요?|looks?\s+good|lgtm|이대로|그대로|순서대로|차례로|계속|그냥|바로|빨리|얼른|일단|한\s*(?:번에|꺼번에)){GAP}*(?:{JOIN}{GAP}*)*)*$",
                grant(),
                limit(),
                every(n)
            ))
        })
        .collect()
});
static EVERY: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    (2..=5)
        .map(|n| re(&format!("(?:^|[^가-힣a-z]){}", every(n))))
        .collect()
});
static GRANT: LazyLock<Regex> = LazyLock::new(|| re("승인|허락|머지|진행|approve"));
static CI: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|[^a-z0-9])ci(?:$|[^a-z0-9])"));
/// 「머지해」·「머지 승인」 한 덩이.
static MERGE: LazyLock<Regex> =
    LazyLock::new(|| re(r"머지만?\s*(?:(?:권한|요청)(?:을|를)?\s*)?(?:승인|허락|진행)?"));
/// 줄 머리의 목록 표시.
static BULLET: LazyLock<Regex> =
    LazyLock::new(|| re(r"(^|\n)[ \t]*(?:[-•]|[0-9]{1,2}[.)])[ \t]*$"));

/// `cards` 는 링크한 메시지 수(같은 것은 한 번)다.
pub(super) fn read_several(body: &str, cards: usize) -> Several {
    // 코드와 주소는 지우고 읽으므로 무엇을 적었는지 모른다.
    let Some(text) = marked_text(body).filter(|_| (2..=5).contains(&cards)) else {
        return Several::Unclear;
    };
    let parts: Vec<String> = text
        .split(CARD_MARK)
        .map(|p| BULLET.replace(p, "${1}").into_owned())
        .collect();
    let [first, between @ .., last] = parts.as_slice() else {
        return Several::Unclear;
    };
    let around = &AROUND[cards - 2];
    if !around.is_match(first)
        || !around.is_match(last)
        || !between.iter().all(|p| BETWEEN.is_match(p))
    {
        return Several::Unclear;
    }
    let every = [first, last].iter().any(|p| EVERY[cards - 2].is_match(p));
    let grants = parts.iter().map(|p| GRANT.find_iter(p).count());
    // 「A 승인 B」 — B 에 무엇을 하라는 말인지 없다.
    if !every && !GRANT.is_match(first) && !GRANT.is_match(last) {
        return Several::Unclear;
    }
    // CI 를 무시하라는 말이 승인마다 따로 걸렸을 수 있다.
    if (CI.is_match(first) || CI.is_match(last)) && grants.sum::<usize>() > 1 {
        return Several::Unclear;
    }
    let only_merge = parts
        .iter()
        .all(|p| !GRANT.is_match(&MERGE.replace_all(p, " ")));
    if only_merge && !every {
        Several::Merges
    } else {
        Several::All
    }
}
