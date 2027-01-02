//! 셸 줄을 **훑는다** — 여러 명령을 이은 줄까지 조각으로 나누고, 낱말마다 읽었는지(글자 그대로인지) 표시를 단다.
//!
//! [`crate::command_line`] 의 읽기는 여는 데 쓰므로 모르는 문법이면 줄 전체를 닫는다. 이쪽은 걸리는 것을 찾는 데 쓰므로 끝까지
//! 나누고, 셸이 바꿔 읽을 자리는 [`Word::open`] 으로 남긴다. **여는 근거로 쓰지 않는다.**

/// 낱말 하나.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// 변수·치환처럼 셸이 바꿔 읽는 자리가 들었다 — `text` 를 그대로 믿지 못한다.
    pub open: bool,
    /// 따옴표 밖의 `*`·`?`·`[`·`{` 가 들었다.
    pub glob: bool,
    /// 따옴표나 `\\` 로 적은 글자가 들었다 — `'}'` 는 셸의 예약어가 아니다.
    pub quoted: bool,
    /// 따옴표 밖에 명령 치환(`$( )`·백틱)이 들었다 — 낱말이 여럿으로 나뉠 수 있다.
    pub subst: bool,
    /// 글자로 둔 `$` 나 백틱이 들었다.
    pub inert: bool,
}

impl Word {
    /// 따옴표 없이 적은 이 말인가.
    pub(crate) fn is(&self, text: &str) -> bool {
        !self.quoted && self.text == text
    }
}

/// 앞 조각과 이은 글자.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// 줄 처음·`;`·줄바꿈.
    Then,
    /// `&&`
    And,
    /// `|`
    Pipe,
    /// `&`
    Behind,
    /// `||`·괄호.
    Other,
}

/// 명령 하나.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub join: Join,
    pub words: Vec<Word>,
    /// 이 명령의 표준 입력으로 줄에 바로 적힌 글(`<<EOF`·`<<<`).
    pub stdin: Option<String>,
    /// 표준 입력이 파일이다(`< x`) — 내용은 줄에 없다.
    pub stdin_file: bool,
    /// 표준 입력을 처음 적은 자리 — 그 앞의 낱말 수. 묶음을 여는 말보다 앞이면 묶음이 받는다.
    pub stdin_at: Option<usize>,
    /// `stdin` 에 셸이 채워 넣는 자리(`$X`·`$( )`)가 있다.
    pub stdin_open: bool,
    /// 출력을 적는 파일들(`> x`·`>> x`·`&> x`). `2>&1` 처럼 다른 출력으로 잇는 것은 없다.
    pub writes: Vec<Word>,
    /// 괄호 안쪽 깊이.
    pub depth: usize,
    /// 앞 조각과 이 조각 사이에서 가장 얕았던 깊이. `depth` 보다 얕으면 그만큼 괄호가 새로 열렸다.
    pub floor: usize,
    /// 앞 조각과 괄호(`(`·zsh 의 `()`)만으로 이어졌다 — 사이에 `||`·`&`·`;` 가 없다.
    pub glued: bool,
    /// 바로 앞이 빈 괄호 `()` 다.
    pub unnamed: bool,
    /// 바로 앞이 묶음을 닫는 `)` 다 — 사이에 이음 글자나 줄바꿈이 없다.
    pub closed: bool,
}

/// 훑은 줄.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub pieces: Vec<Piece>,
    /// `$( )`·백틱 안의 줄. 바깥 줄보다 먼저 실행된다.
    pub nested: Vec<String>,
    /// `nested` 의 줄마다, 그것이 적힌 조각의 차례.
    pub nested_at: Vec<usize>,
    /// `nested` 의 줄마다, 바깥이 내는 것을 받는 치환(`>( )`)인가.
    pub nested_takes: Vec<bool>,
    /// 닫히지 않은 따옴표·괄호나, 읽지 못하는 꼴이 있다.
    pub broken: bool,
    /// 실행되지 않는 글로 적은 치환(`'$( )'`·`<<'E'` 의 본문)이 있다.
    pub held: bool,
    /// 셸이 값을 셈·첨자·이름으로 다시 읽는 자리가 있다.
    pub again: bool,
}

/// `coproc` 으로 띄운 것과 주고받는 자리의 이름(zsh 의 `p`).
const COPROC_FD: &str = "p";

impl Scan {
    fn nest(&mut self, inner: String, takes: bool) {
        let has = |word: &str| inner.split(|c: char| !is_name(c)).any(|w| w == word);
        // 갈래의 `)` 에서 치환이 일찍 닫힌 것으로 읽었을 수 있다.
        self.broken |= has("case") && (has("in") || inner.contains('{'));
        self.nested.push(inner);
        self.nested_at.push(self.pieces.len());
        self.nested_takes.push(takes);
    }
}

/// 줄을 잇는 `\\`+줄바꿈을 뺀 글. 여러 번 풀릴 수 있어, 빼고 나서 새로 붙은 것도 뺀다.
fn joined(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for x in text.chars() {
        if x == '\n' && out.ends_with('\\') {
            out.pop();
        } else {
            out.push(x);
        }
    }
    out
}

/// 글에 치환의 꼴이 들었는가.
fn shows_subst(text: &str) -> bool {
    let shows = |text: &str| {
        text.contains('`')
            || ["$(", "<(", ">(", "${|"].iter().any(|x| text.contains(x))
            || text
                .match_indices("${")
                .any(|(i, x)| text[i + x.len()..].starts_with(char::is_whitespace))
    };
    shows(text) || text.contains("\\\n") && shows(&joined(text))
}

/// 글자로 둔 치환이 든 낱말인가.
fn holds_subst(w: &Word) -> bool {
    (w.inert || w.quoted) && shows_subst(&w.text)
}

struct Heredoc {
    piece: usize,
    end: String,
    literal: bool,
    strip_tabs: bool,
}

/// 뒤에 명령이 바로 오는 셸 예약어.
pub(crate) const LEAD: &[&str] = &[
    "!", "{", "if", "then", "elif", "else", "while", "until", "do", "time", "coproc",
];

/// 아직 `esac` 이 안 나온 `case`.
struct Case {
    /// `case` 가 적힌 괄호 깊이.
    depth: usize,
    /// 갈래의 꼴(`a|b)`)을 읽는 중이다 — 여기의 `)` 는 괄호를 닫지 않는다.
    pattern: bool,
    /// 꼴 안에서 열린 괄호.
    opened: usize,
    /// 꼴이 `(` 로 시작했다.
    wrapped: bool,
}

struct Cur {
    word: Option<Word>,
    /// 명령 자리 앞의 예약어 수.
    lead: usize,
    cases: Vec<Case>,
    /// 읽지 못하는 문법이 나왔다.
    odd: bool,
    /// [`Scan::held`]
    held: bool,
    join: Join,
    words: Vec<Word>,
    stdin: Option<String>,
    stdin_file: bool,
    stdin_at: Option<usize>,
    writes: Vec<Word>,
    depth: usize,
    floor: usize,
    glued: bool,
    unnamed: bool,
    closed: bool,
}

impl Cur {
    fn new(join: Join, depth: usize) -> Self {
        Self {
            word: None,
            lead: 0,
            cases: Vec::new(),
            odd: false,
            held: false,
            join,
            words: Vec::new(),
            stdin: None,
            stdin_file: false,
            stdin_at: None,
            writes: Vec::new(),
            depth,
            floor: depth,
            glued: false,
            unnamed: false,
            closed: false,
        }
    }

    /// 지금 자리가 `case` 갈래의 꼴 안이면 그 `case`.
    fn pattern(&mut self) -> Option<&mut Case> {
        let depth = self.depth;
        self.cases
            .last_mut()
            .filter(|c| c.pattern && c.depth == depth)
    }
}

/// `i` 의 `#` 가 주석을 열 수 있으면, 그 줄의 끝과 그 줄에 짝을 맞추는 글자가 있는지.
fn noted(c: &[char], i: usize) -> Option<(usize, bool)> {
    let opens = c[i] == '#'
        && c[i - 1..i]
            .iter()
            .all(|x| x.is_whitespace() || "();&|<>`".contains(*x));
    let row = c[i..].iter().take_while(|x| **x != '\n');
    opens.then(|| {
        row.fold((i, false), |(end, pairs), x| {
            (end + 1, pairs || "'\"\\()`".contains(*x))
        })
    })
}

/// `$(` 바로 뒤에서 시작해 짝이 되는 `)` 까지. 돌려주는 자리는 `)` 다음이다. 주석 때문에 짝을 틀리게 맞췄을 수 있으면 읽은 것으로
/// 치지 않는다.
fn until_close(c: &[char], mut i: usize, out: &mut Scan) -> Option<(String, usize)> {
    let start = i;
    // `<<` 본문의 따옴표는 짝이 없을 수 있어, 그 뒤로는 따옴표 안팎을 가리지 않는다.
    let mut doc = false;
    // 여기까지는 이미 본 주석 줄이다.
    let mut seen = 0;
    let mut depth = 1;
    let mut quote: Option<char> = None;
    while i < c.len() {
        let x = c[i];
        doc |= x == '<' && c.get(i + 1) == Some(&'<');
        if i >= seen
            && (doc || quote.is_none())
            && let Some((end, pairs)) = noted(c, i)
        {
            seen = end;
            out.broken |= pairs;
        }
        match quote {
            Some('\'') => {
                if x == '\'' {
                    quote = None;
                }
            }
            _ if x == '\\' => i += 1,
            Some(q) if x == q => quote = None,
            Some(_) => {}
            None => match x {
                '\'' | '"' => quote = Some(x),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((c[start..i].iter().collect(), i + 1));
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// 여기에 적은 `=(` 가 치환인가 — 낱말 맨 앞이거나 `이름=` 바로 뒤다. `이름=(` 는 배열이라 아니다.
fn opens_file(before: Option<&Word>) -> bool {
    before.is_none_or(|w| {
        w.text
            .strip_suffix('=')
            .is_some_and(|name| !name.is_empty() && !name.contains('='))
    })
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `$'…'` 의 `\\` 뒤가 `wanted` 의 글자를 숫자로 적은 것인가.
fn coded(c: &[char], wanted: &[u32]) -> bool {
    let (skip, most, radix) = match c.first() {
        Some('x') => (1, 2, 16),
        Some('u') => (1, 4, 16),
        Some('U') => (1, 8, 16),
        _ => (0, 4, 8),
    };
    let mut n = 0;
    for x in c.iter().skip(skip).take(most) {
        let Some(digit) = x.to_digit(radix) else {
            break;
        };
        n = n * radix + digit;
        // 몇 자리까지 읽는지는 셸마다 다르다.
        if wanted.contains(&n) {
            return true;
        }
    }
    false
}

/// `$` 자리를 읽어 낱말에 붙인다. 돌려주는 값은 다음 자리다. `quoted` 는 큰따옴표나 `<<` 본문 안 — 거기서 `$'`·`$"` 의 `$` 는 글자다.
fn dollar(c: &[char], i: usize, quoted: bool, w: &mut Word, out: &mut Scan) -> usize {
    out.again |= indexed(c, i + 1);
    match c.get(i + 1) {
        Some('(') => {
            out.again |= c.get(i + 2) == Some(&'(');
            w.open = true;
            w.subst |= !quoted;
            match until_close(c, i + 2, out) {
                Some((inner, next)) => {
                    w.text.push_str("$(");
                    w.text.push_str(&inner);
                    w.text.push(')');
                    out.nest(inner, false);
                    next
                }
                None => {
                    out.broken = true;
                    c.len()
                }
            }
        }
        Some('{') => {
            w.open = true;
            out.again |= rereads(c, i + 2);
            let next = braced(c, i, quoted, out);
            let text = &c[i..next];
            w.subst |= !quoted && text.iter().any(|x| matches!(x, '(' | '`'));
            w.text.extend(text);
            next
        }
        // `$'…'`·`$"…"` 는 셸이 풀어 다른 글이 된다.
        Some('\'') if !quoted => {
            w.open = true;
            w.text.push_str("$'");
            let mut j = i + 2;
            // 푼 글이 무엇이 되는지는 셸마다 달라, 풀 자리와 치환을 여는 글자가 함께 있으면 치환이 든 글로 본다.
            let (mut escaped, mut opens) = (false, false);
            loop {
                match c.get(j) {
                    None => {
                        out.broken = true;
                        return j;
                    }
                    Some('\'') => {
                        out.held |= escaped && opens;
                        return j + 1;
                    }
                    Some('\\') => {
                        w.inert = true;
                        escaped = true;
                        out.broken |= coded(&c[j + 1..], &[0x24, 0x5b, 0x60]);
                        opens |= c.get(j + 1) == Some(&'`') || coded(&c[j + 1..], &[0x3c, 0x3e]);
                        w.text.extend(c.get(j + 1));
                        j += 2;
                    }
                    Some(x) => {
                        w.inert |= "$`<>".contains(*x);
                        opens |= "$`<>".contains(*x);
                        w.text.push(*x);
                        j += 1;
                    }
                }
            }
        }
        Some('"') if !quoted => {
            w.open = true;
            i + 1
        }
        Some(n) if is_name(*n) || "@*#?$!-".contains(*n) => {
            w.open = true;
            w.text.push('$');
            let mut j = i + 1;
            if is_name(*n) {
                while j < c.len() && is_name(c[j]) {
                    w.text.push(c[j]);
                    j += 1;
                }
            } else {
                w.text.push(*n);
                j += 1;
            }
            j
        }
        next => {
            // 옛 셈 자리다. 안의 따옴표를 여느 자리와 다르게 읽는다.
            out.broken |= next == Some(&'[') || !quoted && spreads(&c[i + 1..]);
            w.inert = true;
            w.text.push('$');
            i + 1
        }
    }
}

/// 줄을 잇는 `\\`+줄바꿈이 한 덩어리로 읽힐 글자 사이를 가르는가. `i` 는 그 `\\` 자리다.
fn cuts(c: &[char], i: usize) -> bool {
    // 앞 글자부터 본다 — 이어진 줄바꿈을 자리마다 다시 세지 않는다.
    let Some(before) = i.checked_sub(1).map(|n| c[n]) else {
        return false;
    };
    if !"$@=<>&|;(".contains(before) {
        return false;
    }
    let mut j = i;
    while c.get(j) == Some(&'\\') && c.get(j + 1) == Some(&'\n') {
        j += 2;
    }
    j > i
        && c.get(j).is_some_and(|after| match before {
            '$' | '@' => !after.is_whitespace(),
            _ => "<>&|;()".contains(*after),
        })
}

/// 열린 `${` 하나.
struct Brace {
    /// 큰따옴표나 `<<` 본문 안에서 열렸다.
    quoted: bool,
    /// 그 안에서 다시 큰따옴표를 열었다.
    inner: bool,
    /// 글자로 읽은 `'` 의 짝이 맞지 않는다.
    odd: bool,
}

/// `${` 에서 시작해 짝이 되는 `}` 다음 자리까지 — 안에 적힌 치환을 모은다. 어디서 끝나는지 셸마다 다를 수 있으면 읽은 것으로 치지 않는다.
fn braced(c: &[char], i: usize, quoted: bool, out: &mut Scan) -> usize {
    let open = |quoted| Brace {
        quoted,
        inner: false,
        odd: false,
    };
    // 안쪽 낱말의 글은 부르는 쪽이 통째로 가진다.
    let mut sink = Word::default();
    // 겹친 `${` 는 되부르지 않고 쌓는다 — 긴 줄에서 스택이 넘치지 않는다.
    let mut stack = vec![open(quoted)];
    let mut j = i + 2;
    out.broken |= special(c, j);
    while let (Some(&x), Some(b)) = (c.get(j), stack.last_mut()) {
        let plain = !b.quoted && !b.inner;
        match x {
            '\\' => {
                out.broken |= cuts(c, j) || c.get(j + 1).is_some_and(|x| "}$`".contains(*x));
                j += 2;
            }
            '}' if b.inner => {
                out.broken = true;
                j += 1;
            }
            '}' => {
                out.broken |= b.odd || c[..j].ends_with(&['@', 'P']);
                stack.pop();
                j += 1;
                if stack.is_empty() {
                    out.held |= sink.inert && shows_subst(&sink.text);
                    // 첫 `}` 뒤에 따옴표·치환·이음이 더 있으면 어디까지가 이 자리인지 틀리게 읽기 쉽다.
                    let rest = c[i..j].iter().skip_while(|x| **x != '}');
                    out.broken |= rest
                        .into_iter()
                        .any(|x| "'\"\\`()<>|&;#\n".contains(*x) || !quoted && x.is_whitespace());
                    return j;
                }
            }
            '"' => {
                b.inner = !b.inner;
                j += 1;
            }
            '\'' if plain => match c[j + 1..].iter().position(|x| *x == '\'') {
                Some(n) => {
                    // 자리에 따라 `'` 가 따옴표가 아닌 셸이 있다.
                    let text = &c[j + 1..j + 1 + n];
                    out.broken |= text.iter().any(|x| "}$`(".contains(*x));
                    j += n + 2;
                }
                None => break,
            },
            '\'' => {
                b.odd ^= b.quoted;
                j += 1;
            }
            '$' if c.get(j + 1) == Some(&'{') => {
                j += 2;
                out.broken |= special(c, j);
                out.again |= rereads(c, j);
                stack.push(open(!plain));
            }
            '$' => j = dollar(c, j, !plain, &mut sink, out),
            '`' => j = backtick(c, j, !plain, &mut sink, out),
            // 맨 앞의 표지는 `special` 이 보았다. 그 밖의 묶음은 뜻이 셸마다 다르다.
            '(' if plain && c[j - 1] != '{' => {
                out.broken = true;
                j += 1;
            }
            '{' => {
                out.broken = true;
                j += 1;
            }
            '<' | '>' | '=' if c.get(j + 1) == Some(&'(') => {
                out.broken = true;
                match until_close(c, j + 2, out) {
                    Some((inner, next)) => {
                        out.nest(inner, x == '>');
                        j = next;
                    }
                    None => break,
                }
            }
            _ => j += 1,
        }
    }
    out.broken = true;
    c.len()
}

/// 값을 파일 이름 꼴로 다시 읽으라는 표지(`~`)로 시작하는가.
fn spreads(c: &[char]) -> bool {
    let mut i = 0;
    loop {
        match c.get(i) {
            Some('=' | '^') => i += 1,
            Some('\\') if c.get(i + 1) == Some(&'\n') => i += 2,
            next => return next == Some(&'~'),
        }
    }
}

/// `i` 의 `[` 가 숫자나 `@`·`*` 만 든 첨자이면 그 다음 자리.
fn plain_index(c: &[char], i: usize) -> Option<usize> {
    let n = c[i + 1..]
        .iter()
        .take_while(|x| x.is_ascii_digit() || "@*-".contains(**x))
        .count();
    (c.get(i + 1 + n) == Some(&']')).then_some(i + n + 2)
}

/// `i` 부터 이어지는 첨자(`[1][2]`)가 모두 [`plain_index`] 이면 그 뒤의 자리. 첨자가 없으면 `i` 다.
fn plain_indexes(c: &[char], mut i: usize) -> Option<usize> {
    while c.get(i) == Some(&'[') {
        i = unjoined(c, plain_index(c, i)?);
    }
    Some(i)
}

/// 줄을 잇는 `\\`+줄바꿈을 건너뛴 자리.
fn unjoined(c: &[char], mut i: usize) -> usize {
    while c.get(i) == Some(&'\\') && c.get(i + 1) == Some(&'\n') {
        i += 2;
    }
    i
}

/// `i` 에서 시작하는 변수 이름 뒤의 자리. 이름이 아니면 `None`.
fn past_name(c: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    while c.get(j).is_some_and(|x| is_name(*x)) {
        j = unjoined(c, j + 1);
    }
    (j > i).then_some(j)
}

/// `$` 바로 뒤(`i`)가 zsh 의 `$이름[…]` 꼴인가 — 숫자만 적은 첨자는 아니다.
fn indexed(c: &[char], i: usize) -> bool {
    let start = unjoined(c, i);
    let mut j = start;
    while c.get(j).is_some_and(|x| "#=^~+".contains(*x)) {
        j = unjoined(c, j + 1);
    }
    let end = past_name(c, j).or_else(|| {
        let named = c.get(j).is_some_and(|x| "@*?$!-".contains(*x));
        // `$#[…]` 의 `#` 는 이름이다.
        named
            .then(|| unjoined(c, j + 1))
            .or((j > start).then_some(j))
    });
    end.is_some_and(|j| plain_indexes(c, j).is_none())
}

/// `${` 바로 뒤(`j`)가 값을 셈·첨자·이름으로 다시 읽는 꼴인가. 숫자만 적은 것은 아니다.
fn rereads(c: &[char], j: usize) -> bool {
    let mut j = unjoined(c, j);
    if c.get(j) == Some(&'(') {
        // 표지가 길면 `special` 이 못 읽은 것으로 둔다.
        let head = &c[j..c.len().min(j + 32)];
        let Some(n) = head.iter().position(|x| *x == ')') else {
            return true;
        };
        if head[..n].iter().any(|x| "PlrI#".contains(*x)) {
            return true;
        }
        j += n + 1;
    }
    let mut j = unjoined(c, j);
    let mut pointed = false;
    while let Some(x) = c.get(j).filter(|x| "#=^~+!".contains(**x)) {
        pointed |= *x == '!';
        j = unjoined(c, j + 1);
    }
    if let Some(next) = past_name(c, j) {
        if pointed {
            return true;
        }
        j = next;
    } else if c.get(j).is_some_and(|x| "@*?$-".contains(*x)) {
        // `${${…}…}`·`${$(…)…}` 의 뒤에 무엇이 붙는지는 따라가지 않는다.
        if c[j] == '$' && c.get(j + 1).is_some_and(|x| "{(".contains(*x)) {
            return true;
        }
        j = unjoined(c, j + 1);
    } else if matches!(c.get(j), Some('"' | '`' | '\\')) {
        return true;
    }
    let Some(j) = plain_indexes(c, j) else {
        return true;
    };
    c.get(j) == Some(&':')
        && c.get(j + 1).is_some_and(|x| !"-=+?".contains(*x))
        && c[j..]
            .iter()
            .take_while(|x| **x != '}')
            .any(|x| !(x.is_ascii_digit() || ": -".contains(*x)))
}

/// `${` 바로 뒤(`j`)가 이름이 아니라 명령이거나, 값을 다시 풀라는 표지인가.
fn special(c: &[char], j: usize) -> bool {
    match c.get(j) {
        Some('(') => {
            // 표지가 길면 끝까지 찾지 않고 그렇다고 본다.
            let head = &c[j..c.len().min(j + 32)];
            let end = head.iter().position(|x| *x == ')');
            end.is_none_or(|n| head[..n].contains(&'e') || spreads(&c[j + n + 1..]))
        }
        Some(x) => x.is_whitespace() || "|\\".contains(*x) || spreads(&c[j..]),
        None => false,
    }
}

/// 백틱 안의 줄에서 `set` 글자 앞의 `\\` 를 한 겹 푼다.
fn unescaped(text: &[char], set: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(&x) = text.get(i) {
        let next = text.get(i + 1).filter(|_| x == '\\');
        match next {
            Some(n) => {
                if !set.contains(*n) {
                    out.push(x);
                }
                out.push(*n);
                i += 2;
            }
            None => {
                out.push(x);
                i += 1;
            }
        }
    }
    out
}

/// 백틱 하나를 읽는다. `quoted` 는 큰따옴표나 `<<` 본문 안 — 거기서는 `\"` 도 풀릴 수 있어 두 가지로 다 읽는다.
fn backtick(c: &[char], i: usize, quoted: bool, w: &mut Word, out: &mut Scan) -> usize {
    w.open = true;
    let mut j = i + 1;
    while let Some(&x) = c.get(j) {
        match x {
            '`' => {
                let text = &c[i + 1..j];
                let mut lines = vec![text.iter().collect::<String>()];
                if text.contains(&'\\') {
                    lines.push(unescaped(text, "$`\\"));
                    if quoted {
                        lines.push(unescaped(text, "$`\\\""));
                    }
                    lines.dedup();
                }
                for line in lines {
                    out.nest(line, false);
                }
                return j + 1;
            }
            '\\' => {
                // 겹쳐 적은 백틱은 어디까지가 안쪽인지 틀리게 읽기 쉽다.
                out.broken |= c.get(j + 1) == Some(&'`');
                j += 2;
            }
            _ => j += 1,
        }
    }
    out.broken = true;
    c.len()
}

/// 글자로 둔 치환이 첨자(`이름[ ]`) 안에 있는가 — 값을 셈으로 다시 읽는 자리에서는 그 치환이 돈다.
fn subscripted(text: &str) -> bool {
    in_index(text) || text.contains("\\\n") && in_index(&joined(text))
}

fn in_index(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let (mut depth, mut unsure) = (0usize, false);
    for (i, x) in c.iter().enumerate() {
        match x {
            '[' if depth > 0 => depth += 1,
            '[' => {
                // 빈칸이나 이음 글자 뒤의 `[` 는 첨자가 아니라 조건이다. 맨 앞이면 이름이 다른 데 적혔을 수 있다.
                let blank = |n: usize| c.get(n).is_some_and(|x| x.is_whitespace());
                let test = match i.checked_sub(1).map(|n| c[n]) {
                    Some('[') => blank(i + 1),
                    Some(before) => before.is_whitespace() || ";&|(!".contains(before),
                    None => blank(1) || c.get(1) == Some(&'[') && blank(2),
                };
                depth += usize::from(!test);
            }
            ']' if !unsure => depth = depth.saturating_sub(1),
            '\'' | '"' | '\\' => unsure |= depth > 0,
            '`' if depth > 0 => return true,
            '$' if depth > 0 && c.get(i + 1) == Some(&'(') => return true,
            _ => {}
        }
    }
    false
}

/// 따옴표를 풀며 낱말 하나를 읽는다(보낼 곳·`<<` 의 끝 표지에 쓴다).
fn one_word(c: &[char], mut i: usize, out: &mut Scan) -> (Word, bool, usize) {
    while matches!(c.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    let mut w = Word::default();
    let mut quoted = false;
    while let Some(&x) = c.get(i) {
        if x.is_whitespace() || ";&|<>()".contains(x) {
            break;
        }
        i = match x {
            // 줄을 잇는 것은 따옴표가 아니다.
            '\\' if c.get(i + 1) == Some(&'\n') => {
                out.broken |= cuts(c, i);
                i + 2
            }
            '\'' | '"' | '\\' | '$' | '`' => {
                quoted |= x != '$' && x != '`';
                in_word(c, i, &mut w, out)
            }
            _ => {
                w.glob |= "*?[{".contains(x);
                w.open |= x == '~' && w.text.is_empty();
                w.text.push(x);
                i + 1
            }
        };
    }
    w.open |= w.text.contains('\u{1}');
    out.broken |= w.inert && subscripted(&w.text);
    out.held |= holds_subst(&w);
    // 보낼 곳에 괄호가 붙으면 어디까지가 그 낱말인지 셸마다 다르다.
    out.broken |= c.get(i) == Some(&'(');
    // 끝의 `\\` 는 줄 밖까지 센다.
    (w, quoted, i.min(c.len()))
}

/// zsh 의 `>! 파일`·`>!파일` 이면 그 파일도 쓰는 곳에 더한다. 다른 셸에서는 `!` 가 파일 이름이고 뒤의 낱말은 인자라서,
/// 뒤의 낱말을 없애지 않는다. `next` 는 `w` 다음 자리다.
fn forced(c: &[char], next: usize, w: &Word, quoted: bool, writes: &mut Vec<Word>) {
    let Some(rest) = w.text.strip_prefix('!').filter(|_| !quoted) else {
        return;
    };
    writes.push(if rest.is_empty() {
        // 치환은 이 낱말을 인자로 읽을 때 모은다.
        one_word(c, next, &mut Scan::default()).0
    } else {
        Word {
            text: rest.to_owned(),
            ..w.clone()
        }
    });
}

/// 낱말 안의 특별한 글자(따옴표·`\`·`$`·백틱) 하나를 읽는다.
fn in_word(c: &[char], i: usize, w: &mut Word, out: &mut Scan) -> usize {
    w.quoted |= matches!(c[i], '\\' | '\'' | '"');
    match c[i] {
        '\\' => {
            out.broken |= cuts(c, i);
            if let Some(n) = c.get(i + 1)
                && *n != '\n'
            {
                w.inert |= "$`".contains(*n);
                w.text.push(*n);
            }
            i + 2
        }
        '\'' => match c[i + 1..].iter().position(|x| *x == '\'') {
            Some(n) => {
                let text = &c[i + 1..i + 1 + n];
                w.inert |= text.iter().any(|x| "$`".contains(*x));
                w.text.extend(text);
                i + n + 2
            }
            None => {
                out.broken = true;
                w.text.extend(&c[i + 1..]);
                c.len()
            }
        },
        '"' => {
            let mut j = i + 1;
            loop {
                match c.get(j) {
                    None => {
                        out.broken = true;
                        return j;
                    }
                    Some('"') => return j + 1,
                    Some('$') => j = dollar(c, j, true, w, out),
                    Some('`') => j = backtick(c, j, true, w, out),
                    Some('\\') => {
                        out.broken |= c[j - 1] == '$' && cuts(c, j);
                        match c.get(j + 1) {
                            Some('\n') | None => {}
                            Some(n) if "\"\\$`".contains(*n) => {
                                w.inert |= "$`".contains(*n);
                                w.text.push(*n);
                            }
                            Some(n) => w.text.extend(['\\', *n]),
                        }
                        j += 2;
                    }
                    Some(x) => {
                        w.text.push(*x);
                        j += 1;
                    }
                }
            }
        }
        '$' => dollar(c, i, false, w, out),
        _ => {
            w.subst = true;
            backtick(c, i, false, w, out)
        }
    }
}

/// 글자로 둔 `i` 의 글자와, 셸이 그것에 바로 이어 읽을 두 글자.
fn escaped(c: &[char], i: usize) -> String {
    let mut out = String::new();
    let mut j = i;
    while let Some(x) = c.get(j).filter(|_| out.len() < 3) {
        // 뒤를 볼 필요가 없는 글자면 여기서 그친다 — 이은 줄을 자리마다 다시 세지 않는다.
        if out.is_empty() && !"$<>`".contains(*x) {
            break;
        }
        out.push(*x);
        j = unjoined(c, j + 1);
    }
    out
}

/// 표준 입력에 글을 더한다. 여러 번 적으면 zsh 는 차례로 모두 읽는다 — 앞의 글과 한 줄로 붙지 않는다.
fn add_input(stdin: &mut Option<String>, text: &str) {
    let all = stdin.get_or_insert_default();
    if !all.is_empty() && !all.ends_with('\n') {
        all.push('\n');
    }
    all.push_str(text);
}

/// 줄 하나를 훑는다.
pub fn scan(line: &str) -> Scan {
    let c: Vec<char> = line.chars().collect();
    let mut out = Scan::default();
    let mut cur = Cur::new(Join::Then, 0);
    let mut docs: Vec<Heredoc> = Vec::new();
    let mut i = 0;

    fn end_word(cur: &mut Cur) {
        if let Some(mut w) = cur.word.take() {
            // 부르는 쪽이 「줄에 없는 글」 자리에 넣는 표지다. 따옴표 안에 있어도 모르는 글이다.
            w.open |= w.text.contains('\u{1}');
            cur.odd |= w.inert && subscripted(&w.text);
            cur.held |= holds_subst(&w);
            // 어느 명령이 그것과 이어지는지는 따라가지 않는다.
            cur.odd |= w.is("coproc");
            cur.words.push(w);
            keyword(cur);
        }
    }
    /// 방금 넣은 낱말이 `case … in` 을 열거나 `esac` 으로 닫는지 본다.
    fn keyword(cur: &mut Cur) {
        let n = cur.words.len() - 1;
        let w = &cur.words[n];
        let is = |i: usize, text: &str| cur.words.get(i).is_some_and(|w| w.is(text));
        let case = is(cur.lead, "case") && n == cur.lead + 2;
        if case && w.is("in") {
            cur.cases.push(Case {
                depth: cur.depth,
                pattern: true,
                opened: 0,
                wrapped: false,
            });
        } else if case && w.is("{") {
            // zsh 의 `case x { … }` 는 읽지 않는다.
            cur.odd = true;
        } else if n == cur.lead && w.is("esac") {
            cur.cases
                .pop_if(|c| c.depth == cur.depth && c.opened == 0 && !c.wrapped);
        }
        let leads = n == cur.lead
            && !w.quoted
            && (LEAD.contains(&w.text.as_str())
                || w.text == "}"
                || w.text == "-p" && n > 0 && (is(n - 1, "time") || is(n - 1, "-p")));
        // zsh 는 `if [[ x ]] 명령` 처럼 조건 바로 뒤에 명령을 적을 수 있다. `if` 는 `&&` 앞의 조각에 있을 수 있어 따지지 않는다.
        let tested = w.is("]]") && is(cur.lead, "[[");
        if leads || tested || w.is("{") {
            cur.lead = n + 1;
        }
    }
    fn end_piece(cur: &mut Cur, out: &mut Scan, join: Join, depth: usize) {
        end_word(cur);
        let mut done = std::mem::replace(cur, Cur::new(join, depth));
        out.broken |= done.odd;
        out.held |= done.held;
        cur.cases = std::mem::take(&mut done.cases);
        cur.floor = depth.min(done.depth);
        if done.words.is_empty()
            && done.stdin.is_none()
            && !done.stdin_file
            && done.writes.is_empty()
        {
            // 빈 조각은 버리되 더 느슨한 이음은 남긴다(`&&` 뒤의 줄바꿈은 그대로 `&&` 다).
            if join == Join::Then && done.join != Join::Then {
                cur.join = done.join;
            }
            if done.join == Join::Pipe && depth != done.depth {
                // `| (` — 묶음이 앞의 출력을 받는다. zsh 의 `| () { … }` 도 그렇다.
                cur.join = Join::Pipe;
            }
            cur.floor = depth.min(done.floor);
            // 괄호 안팎의 줄바꿈은 빈칸이다.
            cur.glued = done.glued;
            cur.unnamed = done.unnamed;
            return;
        }
        out.pieces.push(Piece {
            join: done.join,
            words: done.words,
            stdin: done.stdin,
            stdin_file: done.stdin_file,
            stdin_at: done.stdin_at,
            stdin_open: false,
            writes: done.writes,
            depth: done.depth,
            floor: done.floor,
            glued: done.glued,
            unnamed: done.unnamed,
            closed: done.closed,
        });
    }

    while i < c.len() {
        let x = c[i];
        match x {
            '\n' if docs.is_empty()
                && cur.words.len() + usize::from(cur.word.is_some()) == cur.lead + 2
                && cur.words.get(cur.lead).is_some_and(|w| w.is("case")) =>
            {
                // `case x` 와 `in` 사이의 줄바꿈은 빈칸이다.
                end_word(&mut cur);
                i += 1;
            }
            '\n' => {
                let d = cur.depth;
                end_piece(&mut cur, &mut out, Join::Then, d);
                i += 1;
                for doc in std::mem::take(&mut docs) {
                    let mut body = String::new();
                    let mut closed = false;
                    // `\\` 로 이어진 앞줄들. 표지를 따옴표로 묶지 않으면 셸은 이은 뒤에 표지와 견준다.
                    let mut ahead: Option<String> = None;
                    while i < c.len() {
                        let end = c[i..]
                            .iter()
                            .position(|x| *x == '\n')
                            .map_or(c.len(), |n| i + n);
                        let row: String = c[i..end].iter().collect();
                        i = (end + 1).min(c.len());
                        let bare = if doc.strip_tabs {
                            row.trim_start_matches('\t')
                        } else {
                            row.as_str()
                        };
                        if !doc.literal {
                            let more = row.strip_suffix('\\');
                            let part = more.unwrap_or(&row);
                            let joined = ahead.is_some();
                            let mut all = ahead.take().unwrap_or_default();
                            // 이어진 줄의 탭을 떼는지는 셸마다 다르다.
                            all.extend(part.chars().filter(|x| !doc.strip_tabs || *x != '\t'));
                            out.broken |= joined && (all == doc.end || bare == doc.end);
                            ahead = more.map(|_| all);
                        }
                        if bare == doc.end {
                            closed = true;
                            break;
                        }
                        body.push_str(bare);
                        body.push('\n');
                    }
                    out.broken |= !closed;
                    let mut filled = false;
                    let from = out.nested.len();
                    if !doc.literal {
                        // 표지를 따옴표로 묶지 않으면 본문의 `$( )` 가 실행된다.
                        let b: Vec<char> = body.chars().collect();
                        let mut j = 0;
                        let mut sink = Word::default();
                        while j < b.len() {
                            j = match b[j] {
                                '\\' => {
                                    out.broken |= j > 0 && b[j - 1] == '$' && cuts(&b, j);
                                    out.held |= shows_subst(&escaped(&b, j + 1));
                                    j + 2
                                }
                                '$' => dollar(&b, j, true, &mut sink, &mut out),
                                '`' => backtick(&b, j, true, &mut sink, &mut out),
                                _ => j + 1,
                            };
                        }
                        filled = sink.open;
                        let body = joined(&body);
                        out.held |= body.contains("<(") || body.contains(">(");
                    }
                    out.held |= doc.literal && shows_subst(&body);
                    out.nested_at[from..].fill(doc.piece);
                    if let Some(p) = out.pieces.get_mut(doc.piece) {
                        add_input(&mut p.stdin, &body);
                        p.stdin_open |= filled;
                    }
                }
            }
            ' ' | '\t' | '\r' => {
                end_word(&mut cur);
                i += 1;
            }
            '#' if cur.word.is_none() => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '\\' if c.get(i + 1) == Some(&'\n') => {
                out.broken |= cuts(&c, i);
                i += 2;
            }
            '\'' | '"' | '\\' | '$' | '`' => {
                let mut w = cur.word.take().unwrap_or_default();
                i = in_word(&c, i, &mut w, &mut out);
                cur.word = Some(w);
            }
            ';' => {
                let d = cur.depth;
                end_piece(&mut cur, &mut out, Join::Then, d);
                i += 1;
                if matches!(c.get(i), Some(';' | '&' | '|'))
                    && let Some(case) = cur.cases.last_mut().filter(|case| case.depth == d)
                {
                    // `;;`·`;&`·`;|` 뒤는 다음 갈래의 꼴이다(bash 의 `;;&` 도 같다).
                    i += 1 + usize::from(c.get(i) == Some(&';') && c.get(i + 1) == Some(&'&'));
                    case.pattern = true;
                }
            }
            '&' if c.get(i + 1) == Some(&'>') => {
                end_word(&mut cur);
                let at = i + 2 + usize::from(c.get(i + 2) == Some(&'>'));
                let (w, quoted, next) = one_word(&c, at, &mut out);
                forced(&c, next, &w, quoted, &mut cur.writes);
                cur.writes.push(w);
                i = next;
            }
            '&' | '|' => {
                let twice = c.get(i + 1) == Some(&x);
                let join = match (x, twice) {
                    ('&', true) => Join::And,
                    ('&', false) => Join::Behind,
                    ('|', false) => Join::Pipe,
                    _ => Join::Other,
                };
                let d = cur.depth;
                end_piece(&mut cur, &mut out, join, d);
                i += 1 + usize::from(twice || (x == '|' && c.get(i + 1) == Some(&'&')));
            }
            '(' if cur.pattern().is_some() => {
                let first = cur.word.is_none() && cur.words.last().is_none_or(|w| w.is("in"));
                end_word(&mut cur);
                if let Some(case) = cur.pattern() {
                    case.wrapped |= first && case.opened == 0;
                    case.opened += 1;
                }
                i += 1;
            }
            '(' => {
                out.again |= c.get(i + 1) == Some(&'(');
                let d = cur.depth + 1;
                let before = out.pieces.len();
                let closed = cur.closed && cur.words.is_empty() && cur.word.is_none();
                end_piece(&mut cur, &mut out, Join::Other, d);
                cur.glued |= out.pieces.len() > before;
                cur.closed = closed;
                i += 1;
            }
            ')' => {
                end_word(&mut cur);
                i += 1;
                if let Some(case) = cur.pattern() {
                    let next = c[i..].iter().find(|x| !matches!(x, ' ' | '\t'));
                    let inner = case.opened > 1
                        || (case.opened == 1 && (!case.wrapped || next == Some(&')')));
                    case.opened = case.opened.saturating_sub(1);
                    if inner {
                        // zsh 의 `(a|b))` — 꼴 안의 괄호다.
                        case.wrapped &= case.opened > 0;
                        continue;
                    }
                    // `(a)b)` 인지 `(a) b` 인지는 셸마다 다르다.
                    out.broken |= case.wrapped && c.get(i).is_some_and(|x| !x.is_whitespace());
                    case.pattern = false;
                    case.wrapped = false;
                    let d = cur.depth;
                    end_piece(&mut cur, &mut out, Join::Other, d);
                    continue;
                }
                let d = cur.depth.saturating_sub(1);
                end_piece(&mut cur, &mut out, Join::Other, d);
                let before = c[..i - 1].iter().rfind(|x| !x.is_whitespace());
                cur.unnamed = before == Some(&'(');
                cur.closed = true;
                while cur.cases.pop_if(|case| case.depth > d).is_some() {
                    out.broken = true;
                }
            }
            '<' | '>' if c.get(i + 1) == Some(&'(') => {
                // `<( )`·`>( )` — 안쪽 줄도 실행된다.
                let mut w = cur.word.take().unwrap_or_default();
                w.open = true;
                match until_close(&c, i + 2, &mut out) {
                    Some((inner, next)) => {
                        out.nest(inner, x == '>');
                        i = next;
                    }
                    None => {
                        out.broken = true;
                        i = c.len();
                    }
                }
                cur.word = Some(w);
            }
            '<' | '>' => {
                // `2>` 의 숫자는 인자가 아니다.
                if cur
                    .word
                    .as_ref()
                    .is_some_and(|w| w.text.chars().all(|c| c.is_ascii_digit()))
                {
                    cur.word = None;
                }
                end_word(&mut cur);
                if x == '<' {
                    cur.stdin_at.get_or_insert(cur.words.len());
                }
                let run = c[i..].iter().take_while(|y| **y == x).count();
                // 괄호에 붙은 마지막 `>` 는 `>( )` 의 것이다.
                let run = run - usize::from(x == '>' && run > 1 && c.get(i + run) == Some(&'('));
                i += run;
                if x == '<' && run == 2 {
                    let strip_tabs = c.get(i) == Some(&'-');
                    let (w, literal, next) = one_word(&c, i + usize::from(strip_tabs), &mut out);
                    // 끝 표지가 줄을 넘으면 무엇이 표지인지 틀리게 읽기 쉽다.
                    out.broken |= c[i..next].contains(&'\n');
                    docs.push(Heredoc {
                        piece: out.pieces.len(),
                        end: w.text,
                        literal,
                        strip_tabs,
                    });
                    cur.stdin.get_or_insert_default();
                    i = next;
                } else {
                    let dup = c.get(i) == Some(&'&');
                    if matches!(c.get(i), Some('&' | '|')) {
                        i += 1;
                    }
                    let (w, quoted, next) = one_word(&c, i, &mut out);
                    i = next;
                    out.broken |= dup && w.text == COPROC_FD;
                    // 이 자리의 글을 한 번 더 푸는 셸이 있다.
                    out.again |= dup && (w.open || w.inert || w.text.contains('['));
                    if x == '>' {
                        forced(&c, next, &w, quoted, &mut cur.writes);
                    }
                    if x == '<' && run == 3 && !w.open {
                        add_input(&mut cur.stdin, &w.text);
                    } else if x == '<' {
                        cur.stdin_file = true;
                    } else if !(dup
                        && !w.open
                        && w.text.chars().all(|c| c.is_ascii_digit() || c == '-'))
                    {
                        cur.writes.push(w);
                    }
                }
            }
            '=' if c.get(i + 1) == Some(&'(') && opens_file(cur.word.as_ref()) => {
                // zsh 의 `=( )` — 안쪽 줄이 낸 것을 담은 파일의 이름이 된다. 다른 셸에서는 뜻이 달라 읽은 것으로 치지 않는다.
                out.broken = true;
                let mut w = cur.word.take().unwrap_or_default();
                w.open = true;
                match until_close(&c, i + 2, &mut out) {
                    Some((inner, next)) => {
                        out.nest(inner, false);
                        i = next;
                    }
                    None => i = c.len(),
                }
                cur.word = Some(w);
            }
            _ => {
                let w = cur.word.get_or_insert_default();
                w.glob |= "*?[{".contains(x);
                // 낱말 앞의 `~` 는 셸이 홈으로 바꾼다.
                w.open |= x == '~' && w.text.is_empty();
                w.text.push(x);
                i += 1;
            }
        }
    }
    let d = cur.depth;
    out.broken |= d != 0 || !docs.is_empty();
    end_piece(&mut cur, &mut out, Join::Then, 0);
    out.broken |= !cur.cases.is_empty();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(line: &str) -> Vec<Vec<String>> {
        scan(line)
            .pieces
            .into_iter()
            .map(|p| p.words.into_iter().map(|w| w.text).collect())
            .collect()
    }

    #[test]
    fn splits_joined_commands() {
        assert_eq!(
            texts("a 1 && b '2 3'; c \"x y\" | d 2>&1 >/dev/null\ne # f"),
            vec![
                vec!["a", "1"],
                vec!["b", "2 3"],
                vec!["c", "x y"],
                vec!["d"],
                vec!["e"]
            ]
        );
        let joins: Vec<Join> = scan("a && b || c | d; e")
            .pieces
            .iter()
            .map(|p| p.join)
            .collect();
        assert_eq!(
            joins,
            [Join::Then, Join::And, Join::Other, Join::Pipe, Join::Then]
        );
    }

    #[test]
    fn heredoc_body_is_input_not_commands() {
        let s = scan("cat > f <<'EOF' && b\nrm -r x $(c)\nEOF\nd");
        assert_eq!(
            texts("cat > f <<'EOF' && b\nrm -r x $(c)\nEOF\nd"),
            vec![vec!["cat"], vec!["b"], vec!["d"]]
        );
        assert_eq!(s.pieces[0].stdin.as_deref(), Some("rm -r x $(c)\n"));
        assert!(s.nested.is_empty() && !s.broken);
        assert_eq!(scan("cat <<EOF\n$(c d)\nEOF").nested, ["c d"]);
        assert!(scan("cat <<EOF\nx").broken);
    }

    #[test]
    fn marks_what_the_shell_rewrites() {
        let s = scan("a $X \"${Y}/z\" `b c` $(d $(e)) ~/x '$q' *.rs");
        let open: Vec<bool> = s.pieces[0].words.iter().map(|w| w.open).collect();
        assert_eq!(open, [false, true, true, true, true, true, false, false]);
        assert!(s.pieces[0].words[7].glob);
        assert_eq!(s.nested, ["b c", "d $(e)"]);
        assert!(scan("a 'b").broken);
        assert!(scan("a $(b").broken);
        assert!(scan("(a").broken);
    }

    #[test]
    fn dollar_quote_is_plain_inside_quotes() {
        assert_eq!(
            texts("a \"$'\"; b c; d \"'\""),
            vec![vec!["a", "$'"], vec!["b", "c"], vec!["d", "'"]]
        );
        assert_eq!(texts("a \"x$\"; b"), vec![vec!["a", "x$"], vec!["b"]]);
        assert_eq!(scan("a <<E\n$' $(b c)\nE\nd '").nested, ["b c"]);
        assert_eq!(texts("a $'x\\'y'; b"), vec![vec!["a", "$'x'y"], vec!["b"]]);
    }

    #[test]
    fn never_panics_on_cut_lines() {
        let line = "x=$(a \"b `c`\" <<E) && { d <<<'e' &>f; } | g\\\n<(h) ${i:-j} 'k' &";
        for n in 0..=line.len() {
            let _ = scan(&line[..n]);
            let _ = scan(&line[n..]);
        }
    }
}
