//! 명령의 옵션 읽기 — 어느 낱말이 옵션의 값이고 어느 낱말이 이름 자리인지 가른다. 세는 데만 쓴다([`super::needs`]).
use crate::shell_scan::Word;

/// 프로그램마다 다른 옵션의 모양.
pub(super) struct Spec {
    /// 값을 받는 짧은 옵션의 글자들.
    pub short: &'static str,
    /// 값을 받는 긴 옵션.
    pub long: &'static [&'static str],
    /// 값을 받지 않는 짧은 옵션의 글자들과 긴 옵션. 여기에도 위에도 없으면 [`Opt::known`] 이 거짓이다.
    pub switches: (&'static str, &'static [&'static str]),
}

pub(super) struct Opt<'a> {
    /// 값을 받는 짧은 옵션은 글자 하나(`d`), 나머지는 적힌 그대로(`--data`, `-v`).
    pub name: &'a str,
    /// 값과, 셸이 바꿔 읽는 자리가 들었나.
    pub value: Option<(&'a str, bool)>,
    /// 옵션과 값이 차지한 낱말의 수.
    pub used: usize,
    pub known: bool,
}

/// 맨 앞 낱말이 옵션이면 읽는다. `-` 하나는 옵션이 아니다.
pub(super) fn option<'a>(words: &'a [Word], spec: &Spec) -> Option<Opt<'a>> {
    let w = words.first()?;
    let text = w.text.as_str();
    if !text.starts_with('-') || text == "-" {
        return None;
    }
    let next = || words.get(1).map(|v| (v.text.as_str(), v.open));
    let used = words.len().min(2);
    let opt = |name, value, used, known| {
        Some(Opt {
            name,
            value,
            used,
            known,
        })
    };
    if text.starts_with("--") {
        if let Some((name, value)) = text.split_once('=') {
            return opt(name, Some((value, w.open)), 1, true);
        }
        if spec.long.contains(&text) {
            return opt(text, next(), used, true);
        }
        return opt(text, None, 1, spec.switches.1.contains(&text));
    }
    let mut known = true;
    for (at, c) in text.char_indices().skip(1) {
        let after = at + c.len_utf8();
        if spec.short.contains(c) {
            let name = &text[at..after];
            return match &text[after..] {
                "" => opt(name, next(), used, known),
                glued => opt(name, Some((glued, w.open)), 1, known),
            };
        }
        known &= spec.switches.0.contains(c);
    }
    opt(text, None, 1, known)
}

/// 값을 붙여서만 받는 짧은 옵션(`letters`)이 묶음에 있으면 그 글자와 자리, 붙은 값을 읽는다.
pub(super) fn glued<'a>(w: &'a Word, spec: &Spec, letters: &str) -> Option<(char, usize, &'a str)> {
    let group = w.text.strip_prefix('-').filter(|g| !g.starts_with('-'))?;
    let (at, c) = group
        .char_indices()
        .find(|(_, c)| letters.contains(*c) || spec.short.contains(*c))?;
    letters
        .contains(c)
        .then(|| (c, at + 1, &group[at + c.len_utf8()..]))
}

/// 앞부분만 적은 긴 옵션을 다 적은 이름으로 바꾼다. 여럿에 맞으면 `long` 의 앞쪽이다.
pub(super) fn full_names(words: &[Word], long: &[&str]) -> Vec<Word> {
    let mut ended = false;
    let full = |w: &Word| {
        ended |= w.text == "--";
        let name = w.text.split('=').next().unwrap_or_default();
        let found = long.iter().find(|l| l.starts_with(name));
        let mut w = w.clone();
        if let Some(l) = found.filter(|_| !ended && name.len() > 2 && !long.contains(&name)) {
            w.text.replace_range(..name.len(), l);
        }
        w
    };
    words.iter().map(full).collect()
}

/// 다른 프로그램이 채우는 자리를 적는 꼴. 셸이 채우는 자리처럼 읽히고, 줄에는 나오지 않는 글자가 들었다.
pub(super) const ITEM: &str = "${\u{1}item}";
/// 그 가운데 이 기기의 경로로 채우는 자리.
pub(super) const FOUND: &str = "${\u{1}found}";

/// `place` 가 든 낱말을 셸이 채우는 값처럼 읽히게 바꾼다.
pub(super) fn fill(words: &[Word], place: &str, with: &str) -> Vec<Word> {
    let full = |w: &Word| {
        let mut w = w.clone();
        if !place.is_empty() && w.text.contains(place) {
            w.text = w.text.replace(place, with);
            w.open = true;
        }
        w
    };
    words.iter().map(full).collect()
}

/// 셸이 채우지만 늘 이 기기의 경로인가.
pub(super) fn is_here(value: &str) -> bool {
    ["$PWD", "${PWD}", "$(pwd)", "`pwd`", FOUND]
        .iter()
        .filter_map(|here| value.strip_prefix(here))
        .any(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// 줄에 옵션만 있나.
pub(super) fn only_options(words: &[Word]) -> bool {
    words.iter().all(|w| w.text.starts_with('-'))
}

/// 옵션과 이름 자리로 나눈 낱말들.
pub(super) struct Args<'a> {
    pub names: Vec<&'a str>,
    /// 그 낱말마다 셸이 바꿔 읽는 자리가 들었나.
    pub open: Vec<bool>,
    /// 앞에서부터 이만큼은 이름 자리가 맞다. 모르는 옵션 뒤의 낱말은 그 옵션의 값일 수 있다.
    pub sure: usize,
    pub opts: Vec<Opt<'a>>,
}

impl<'a> Args<'a> {
    pub fn read(words: &'a [Word], spec: &Spec) -> Self {
        let mut a = Self {
            names: Vec::new(),
            open: Vec::new(),
            sure: usize::MAX,
            opts: Vec::new(),
        };
        let mut at = 0;
        while let Some(w) = words.get(at) {
            if w.text == "--" {
                a.names
                    .extend(words[at + 1..].iter().map(|w| w.text.as_str()));
                a.open.extend(words[at + 1..].iter().map(|w| w.open));
                break;
            }
            match option(&words[at..], spec) {
                Some(o) => {
                    if !o.known {
                        a.sure = a.sure.min(a.names.len());
                    }
                    at += o.used;
                    a.opts.push(o);
                }
                None => {
                    a.names.push(&w.text);
                    a.open.push(w.open);
                    at += 1;
                }
            }
        }
        a
    }

    /// 자리가 확실한 이름.
    pub fn name(&self, at: usize) -> Option<&'a str> {
        (at < self.sure)
            .then(|| self.names.get(at).copied())
            .flatten()
    }

    pub fn has(&self, names: &[&str]) -> bool {
        self.opts.iter().any(|o| names.contains(&o.name))
    }
}
