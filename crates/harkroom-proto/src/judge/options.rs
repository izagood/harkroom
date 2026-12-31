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

/// 옵션과 이름 자리로 나눈 낱말들.
pub(super) struct Args<'a> {
    pub names: Vec<&'a str>,
    /// 앞에서부터 이만큼은 이름 자리가 맞다. 모르는 옵션 뒤의 낱말은 그 옵션의 값일 수 있다.
    pub sure: usize,
    pub opts: Vec<Opt<'a>>,
}

impl<'a> Args<'a> {
    pub fn read(words: &'a [Word], spec: &Spec) -> Self {
        let mut a = Self {
            names: Vec::new(),
            sure: usize::MAX,
            opts: Vec::new(),
        };
        let mut at = 0;
        while let Some(w) = words.get(at) {
            if w.text == "--" {
                a.names
                    .extend(words[at + 1..].iter().map(|w| w.text.as_str()));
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
