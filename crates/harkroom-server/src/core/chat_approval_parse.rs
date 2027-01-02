//! 글 승인·선택 카드 글 답의 **순수 판정**(P3b·P3c 첫 층) — TS `services/chatApproval.ts` 의
//! `readChatBody`·`parseChatApproval`·`isExplicitApproval`·`parseAskPick`·`matchAskPick` 을 그대로 옮긴다.
//!
//! 이 파일은 DB 를 만지지 않는다. 어느 카드를 정할지·`decide` 를 부를지는 다음 층의 몫이고, 그 층이 붙기 전까지
//! `msg_post` 의 넓은 체(`CHAT_APPROVAL_GUARD_WORDS`)는 그대로 TS 로 넘긴다 — 이 파일만으로는 동작이 바뀌지 않는다.
//!
//! JS 정규식과 똑같이 읽히게 맞춘 곳(새 의존성 없이 `regex` 만 쓴다):
//! - `\s`·`\S`·`trim` 은 JS 의 공백 집합(`JS_WS`) — Rust `\s` 는 U+0085 를 넣고 U+FEFF 를 빼서 다르다.
//! - `\b` 는 JS(유니코드 플래그와 무관하게 ASCII 낱자 기준) — Rust `\b` 는 유니코드라 「승인approve」에서 갈린다.
//!   쓰이는 자리는 모두 `is_match` 이거나 앞 글자를 되살리는 치환이라, 경계 글자를 소비하는 꼴로 바꿔도 같다.
//! - 앞뒤 문맥 검사(lookbehind `(?<![미무불비])`·lookahead)는 `regex` 가 못 해서 손으로 본다.
//! - `.length` 는 UTF-16 길이, `^`·`$`·`.` 의 줄 끝은 JS 의 줄 끝 집합(\n \r U+2028 U+2029).
//! - `toLowerCase` 는 `str::to_lowercase`(둘 다 끝 시그마까지 유니코드 규칙).

use std::sync::LazyLock;

use regex::Regex;

use super::chat_approval_several::{Several, read_several};

pub const CHAT_APPROVAL_MAX_CARDS: usize = 5;

/// JS `\s` 집합(WhiteSpace + LineTerminator). 문자 클래스 **안**에 끼워 쓴다.
const WS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
const UUID: &str = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";

fn is_js_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}
fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_ws)
}
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `\s` → JS 공백 클래스, `\S` → 그 부정으로 바꿔 짓는다(패턴 안의 `\s`·`\S` 는 클래스 밖에서만 쓴다).
pub(super) fn re(p: &str) -> Regex {
    let p = p
        .replace(r"\s", &format!("[{WS}]"))
        .replace(r"\S", &format!("[^{WS}]"));
    Regex::new(&p).expect("chat_approval_parse regex")
}

/// ASCII 낱자(JS `\w`) — `\b` 를 손으로 볼 때 쓴다.
const NW: &str = "[^A-Za-z0-9_]";

static MENTION_TOKEN: LazyLock<Regex> = LazyLock::new(|| re(&format!("(?i)<@{UUID}>")));
static MESSAGE_LINK: LazyLock<Regex> =
    LazyLock::new(|| re(&format!("(?i)harkroom://message/({UUID})")));
static MD_MESSAGE_LINK: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)\[[^\]\n]{{0,200}}\]\(\s*harkroom://message/({UUID})\s*\)"
    ))
});
static CODE_BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)```.*?(?:```|$)"));
static CODE_INLINE: LazyLock<Regex> = LazyLock::new(|| re(r"`[^`\n]*`?"));
/// JS `/^[ \t]*>.*$/gm` — `^` 는 JS 줄 끝 뒤, `.` 는 JS 줄 끝 밖. 앞의 줄 끝 글자(\r 등)는 `$1` 로 되살린다.
static QUOTE_LINE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?m)(^|[\r\x{2028}\x{2029}])[ \t]*>[^\n\r\x{2028}\x{2029}]*"));
/// JS `/\bhttps?:\/\/\S+/gi` — 앞 경계 글자는 `$1` 로 되살린다.
static URL: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?i)(^|{NW})https?://\S+")));

/// `APPROVE_KO` 두 번째 갈래 — 「머지」·「진행」 + 동사 활용.
static APPROVE_KO_VERB: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:머지|진행)\s*(?:해|했|하자|합|할게|하세요|시켜)"));
/// `APPROVE_KO` 첫 갈래의 lookahead 몸통(`(?!\s*(?:요청|…))`) — 낱말 바로 뒤에서 앞붙임으로 본다.
static APPROVE_KO_NOT_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^\s*(?:요청|대기|받|을|된|되|필요|버튼|기다|여부|권한|카드|건|전에|후에)")
});
static APPROVE_EN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|{NW})(?:approve|approved|approves)(?:$|{NW})"
    ))
});
static DENY: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"거절|(?:^|{NW})(?:deny|denied|denies)(?:$|{NW})")));
static BYPASS: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"바이패스|(?:^|{NW})bypass")));
/// `NEGATION` — `(?:^|\s)안(?=\s)` 는 뒤 공백을 소비하는 꼴로(`is_match` 만 쓴다).
static NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"말고|없이|말아|하지\s*마|보류|취소|잠깐|기다려|아니|못|금지|불가|거부|중지|멈춰|멈춤|나중|이따|다음에|미뤄|미루|아직|ㄴㄴ|안\s*(?:해|함|돼|할|한|합)|(?:^|\s)안\s|않|(?:^|{NW})(?:don'?t|do not|not|no|wait|hold|cancel|stop|never|later)(?:$|{NW})"
    ))
});
static QUESTION: LazyLock<Regex> = LazyLock::new(|| re(r"[?？]"));
/// `QUESTION_KO`(m 플래그) — lookahead 를 소비하는 꼴로. JS `$`(m) 은 \r·U+2028·U+2029 앞에서도 맞아 클래스에 넣는다.
static QUESTION_KO: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:까|나|니|냐|는지)\s*(?:\z|[.,;:!~…\n\r\x{2028}\x{2029}]|ㅋ|ㅎ|ㅠ|ㅜ)|해도\s*(?:돼|될|되)",
    )
});
static TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("[{WS}.!~…ㅎㅋ👍]+$")).expect("tail"));
pub(super) const KO_END: &str = r"\s*(?:해|했어|했음|했다|했습니다|할게|합니다|한다|함|하자|하세요|해\s*(?:줘|주세요|줄게)|시켜(?:\s*줘)?|부탁(?:해|합니다|드립니다|드려)?)(?:요)?";
/// `(?:승인|허락)(?:KO_END)?$` 를 그 자리에서 앞붙임으로 본다(앞 글자 거르기는 손으로).
static FINAL_GRANT_AT: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^(?:승인|허락)(?:{KO_END})?$")));
static FINAL_VERB: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?:머지|진행){KO_END}$")));
static FINAL_APPROVE_EN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|{NW})approved?(?:\s+(?:it|this|that|them))?$"
    ))
});
static DENY_FINAL: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:거절(?:{KO_END})?|(?:^|{NW})(?:deny|denied)(?:\s+(?:it|this|that|them))?)$"
    ))
});
static CI_WORD: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"ci\s*무시|ignore\s*(?:the\s*)?ci(?:$|{NW})")));
/// 이레가 안 되는 동안.
const SHORT_EN: &str = r"(?:(?:(?:about|half)\s+)?(?:an?|one|two|three|a\s+few|[0-9]+)\s*(?:minutes?|mins?|hours?|hrs?)|(?:an?|one|two|three|a\s+few|[1-6])\s*days?)";
/// 한 번이나 짧은 동안을 그대로 가리키는 말. 넓게 읽는다 — 걸리면 허락이 좁아지기만 한다.
static ONCE_WORD: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"이번\s*(?:만|에는|에만|엔|은|턴|실행|(?:한|1)\s*(?:번|건|턴|회)|일\s*회)|[이요]번에도?\s*(?:(?:그냥|바로|다|모두|나는|내가|저는|제가)\s+|[이그저요](?:거|건|걸|것)[은는을를도]?\s*|(?:[이그저]|해당)\s+[^\t\n\r .,;:!~…]+\s+){{0,3}}(?:승인|허락|머지|진행|approve)|이\s*턴|한\s*번(?:[^에]|에만|에\s*한|$)|1\s*번만|(?:1|일)\s*회|(?:한|1)\s*(?:턴|차례)|(?:하나|한\s*[개건]|1\s*[개건])만|(?:지금|오늘)만|오늘\s*(?:하루|까지)|(?:하루|이틀|사흘|(?:^|[^0-9])[1-6]\s*일|(?:[0-9]|한|두|세|몇)\s*(?:분|시간))\s*(?:만|동안|승인|허락)|임시(?:로|\s*(?:승인|허락))|(?:^|{NW})(?:once|one[\s-]*(?:time|off)|single[\s-]*use|(?:this|one|single)\s+(?:time|turn|run)|for\s+now|temporarily|(?:for|just|only)\s+today|today\s+only|(?:for|just|only)\s+{SHORT_EN}|{SHORT_EN}\s+only)(?:$|{NW})"
    ))
});
/// 읽는 일을 가리키는 말. 뒤에 좁히는 말이 붙으면 읽기만 허락한 것이다.
const READ: &str = "(?:읽기|읽는|읽을|읽어\\s*보는|조회|열람|보기|보는|(?:^|[^가-힣])(?:리드|리딩|겟)|(?:^|[^A-Za-z0-9_])(?:read(?:ing|s)?|view(?:ing|s)?|gets?|list|select))(?:\\s*하는)?";
/// 읽는 일을 뜻할 때도 있고 사람이 살펴본 일을 뜻할 때도 있는 말 — 「확인까지 승인」은 좁히는 말로 읽지 않는다.
const LOOK: &str = r"(?:확인|체크|로그)(?:\s*하는)?";
/// 읽는 말과 「만」 사이에 끼는 말.
const OBJECT: &str = r"(?:\s*(?:권한|명령어|명령|작업|접근|용도|용|요청|허용|기능|도구|범위|부분|단계|동작|호출|실행|쿼리|구문|문|스크립트|api|것|거|건|걸|들|쪽|정도|수준|선|계열|류|성|관련|에\s*(?:대|관)(?:해서|해|한)))*";
/// 조사 「만」 — 「만료」·「만들기」의 첫 글자가 아니다.
const ONLY: &str = "만(?:$|[^료들약기족나])";

/// 일부만 허락한다는 말 — 읽기만이라는 말과 무엇을 빼는 말. 권한 카드에는 일부만 여는 선택지가 없다. 보기 전에 [`PLAIN`] 을 지운다.
/// 「읽기 권한 승인」처럼 좁히는 말이 없으면 카드를 가리킨 말로 보고 읽지 않는다.
static PARTIAL: LazyLock<Regex> = LazyLock::new(|| {
    const EN_READ: &str = r"(?:read|view)(?:s|ing)?";
    const EN_LINK: &str = r"(?:(?:allow|approve|permit|grant|give|let|limit|access|permissions?|for|to|the|a|any|it|them|this|that|you|do|run|use)\s+){0,4}";
    let parts = [
        // 읽기 + 만·전용·까지·로·에 한해.
        format!(
            r"{READ}{OBJECT}\s*(?:전용|온리|(?:까지|으로|로|에)?\s*{ONLY}|(?:까지|으로|로)\s*(?:승인|허락|머지|진행|approve)|에\s*한(?:해|하|정)|(?:으로|로|까지)?\s*한정|(?:으로|로|까지)\s*제한)"
        ),
        format!(
            r"{LOOK}{OBJECT}\s*(?:전용|(?:까지|으로|로|에)?\s*{ONLY}|에\s*한(?:해|하|정)|(?:으로|로|까지)?\s*한정|(?:으로|로|까지)\s*제한)|{LOOK}\s*용(?:도로|으로)\s*(?:승인|허락|머지|진행|approve)"
        ),
        format!(
            r"(?:볼|읽을|(?:조회|열람|확인)할)\s*(?:수\s*(?:있게|있도록|있는\s*(?:권한|정도|것|거|건))?|권한|명령어?|용도|것들?|거)\s*(?:으로|로)?\s*{ONLY}|(?:^|{NW})(?:only|오직|오로지)\s+(?:읽기|읽는|조회|열람|보기|보는)"
        ),
        // 무엇을 빼는 말. 무엇을 빼든 같다.
        format!(
            r"빼\s*(?:고|곤|면|자|세요|시고|줘|주|라|야|요|두고|놓고|서|기로|되|도록|[.,;:!~…]|승인|허락|$)|빼\s|빼는\s*(?:걸로|것으로|거로|조건|쪽|방향|식)|빼[둔둘]|뺀|뺄[게께]|[은는]\s*[뺄뺐]|제외|(?:^|[^가-힣]|[^해의과야대소예제국시]|[가-힣]시)외(?:에는|엔|에(?:$|[^도])|는|의)|(?:^|[{WS}이])외(?:$|[{WS}.,]|승인|허락)|(?:^|[^가-힣])(?:그|이)\s*밖(?:엔|의|에(?:$|[^도]))|예외로?\s*(?:하고|두고|치고)|[은는]\s*예외(?:야|이고|고|입니다|예요|다|$|[{WS}]*[.,])"
        ),
        r"[은는]\s*(?:일단\s*)?(?:막고|남기고|남겨\s*두고)|생략으로\s*(?:하고|승인|허락|머지|진행|[.,]|$)|[은는]\s*패스\s*(?:승인|허락|머지|진행)|막아\s*(?:두고|놓고|둔)|(?:생략|스킵)\s*(?:하고|하되|하면|하는|하자|해|한|할|[.,;:!~…]|승인|허락|머지|진행|$)|건너(?:뛰(?:고|면|되|어|자|는|기)|뛴|뛸|뜀)|패스\s*(?:하고|하되|할게)|막고\s*(?:[^\s있]|$)|막(?:되|은\s*채)|(?:^|[\s을를은는])제하고|(?:쓰기|쓰는|수정|변경|삭제)\S*\s*(?:막고|제한하고)|일부(?:분)?\s*(?:만|승인|허락)|(?:절반|반)만\s*(?:승인|허락)".to_string(),
        format!(
            r"(?:^|{NW})(?:except|exclud(?:e|es|ing)|without|minus|(?:other|rather)\s+than|(?:apart|aside)\s+from|(?:all|everything|anything)\s+but|(?:all|everything|anything)\s+(?:else\s+)?besides|exception\s+of|skip(?:ping)?|omit(?:s|ted|ting)?|excluded|leav(?:e|ing)\s+(?:[a-z]+\s+){{0,3}}out)(?:$|{NW})"
        ),
        // 영어의 read-only.
        format!(
            r"리드\s*온리|(?:^|{NW}){EN_READ}(?:[\s-]+(?:access|permissions?|commands?))?[\s-]*only(?:$|{NW})|(?:^|{NW})(?:only|just|solely|purely|strictly|exclusively)\s+{EN_LINK}{EN_READ}(?:$|{NW})|(?:^|{NW})(?:limit|restrict|confin)[a-z]*\s+(?:only\s+)?{EN_LINK}{EN_READ}(?:$|{NW})|(?:^|{NW})nothing\s+(?:but|beyond|more\s+than)\s+(?:the\s+)?{EN_READ}(?:$|{NW})|(?:^|{NW}){EN_READ}\s+(?:and\s+)?nothing\s+else(?:$|{NW})|(?:^|{NW})only\s+{EN_LINK}(?:select|get|list)s?\s+(?:quer(?:y|ies)|commands?|statements?|requests?|calls?|access)(?:$|{NW})"
        ),
    ];
    re(&parts.join("|"))
});
/// 좁히는 말처럼 보이지만 허락의 범위를 말하지 않는 말 — 「확인만 했어」처럼 이미 한 일, 「빼먹은 거 없네」처럼 빠진 것이 없다는 말.
static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:{READ}|{LOOK}){OBJECT}\s*만\s*(?:(?:대충|잠깐|간단히|빨리|쭉|슬쩍|일단|한\s*번)\s*)?(?:확인|체크|조회|훑어|살펴|열어|읽어|돌려|해)?\s*(?:했|봤|보았|읽었|훑었|돌렸)(?:어|네|고|는데|다|음|지만|습니다|으니까?|지|거든)요?(?:$|[{WS}.,;:!~…])|빼\s*먹|빼놓은|빼놓지|(?:뺀|뺄|제외(?:한|된|할))\s*(?:거|것|건|게|내용|부분)[은는이가도]?\s*(?:하나도\s*)?없(?:으니|[^으]|$)|(?:생략|스킵|건너)(?:한|뛴)\s*(?:거|것|건|게|내용|부분)[은는이가도]?\s*(?:하나도\s*)?없(?:으니|[^으]|$)|제외\s*(?:목록|규칙|패턴|대상)[은는이가을를도]?\s*(?:수정|추가|변경|삭제|정리|갱신|등록|업데이트|확인|검토|봤)|볼\s*(?:것|거)만\s*(?:다\s*)?봤|[해써려]\s*보기(?:로|까지)|(?:^|{NW})without\s+(?:any\s+|further\s+|a\s+)?(?:issues?|problems?|errors?|doubts?|questions?|hesitation|delay|ado)(?:$|{NW})|(?:^|{NW})exclude\s+(?:lists?|patterns?|rules?|filters?)\s+(?:looks?|is|are|updated?|changed?|fix(?:ed)?|edit(?:ed)?|added|checked)(?:$|{NW})|(?:^|{NW})nothing\s+(?:(?:is|was|got)\s+)?(?:excluded|omitted|skipped)(?:$|{NW})"
    ))
});
/// 「just read it」·「i read it」 — 이미 읽었다는 말. 뒤에 「only」가 오면 읽기만이라는 말이라 `read` 는 남긴다.
static JUST_READ_IT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(^|{NW})(?:just\s+(?:read|viewed)\s+(?:it|this|that|them|through|over)|i(?:\s*ve|\s+have)?\s+(?:just\s+|only\s+)?read(?:\s+(?:it|this|that|them))?)($|{NW})"
    ))
});
/// 낱말 사이에 끼는 따옴표·굵게 표시.
static MARKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"[*"'“”‘’「」『』\x{200B}]|__"#).expect("marks"));
/// 코드로 적은 말에 「만」이 바로 붙은 꼴. 코드는 지우고 읽지만 이때는 그 말이 허락의 대상이다.
static CODE_ONLY: LazyLock<Regex> =
    LazyLock::new(|| re(r"`([^`\n]{1,200})`(\s*(?:[가-힣]+\s*){0,2}만)"));

/// 닫는 괄호 바로 뒤의 말은 괄호 안의 말에 붙은 것이다 — 「(읽기)만」.
static CLOSE_PAREN: LazyLock<Regex> = LazyLock::new(|| re(r"[)\]）](\s*[가-힣])"));
/// 묻거나 살피는 일을 건너뛰라는 말 — 허락의 범위를 말하지 않는다. 다른 일과 함께 건너뛰라는 말([`JOINED`])이면 지우지 않는다.
static SKIP_ASKING: LazyLock<Regex> = LazyLock::new(|| {
    const ASKING: &str = r"(?:확인|검토|리뷰|설명|질문|카드|문서)(?:\s*(?:단계|과정|절차)|\s*(?:하는|받는)\s*(?:것|거|건|걸|일))?";
    re(&format!(
        r"{ASKING}(?:\s*(?:이?랑|이?나|와|과|및|또는|혹은|[/·+])\s*{ASKING})*[은는을를도]?\s*(?:일단\s*)?(?:생략|스킵|건너뛰|패스)|(?:^|{NW})skip(?:ping)?\s+(?:the\s+|this\s+|any\s+)?(?:reviews?|checks?|confirmations?|questions?|cards?|docs?)\s*(?:$|[.,;:!]*\s*(?:and\s+)?(?:approve|승인|허락|머지|진행))"
    ))
});
/// 다른 일에 이어 붙인 말(앞붙임 글의 끝). 사이에 꾸미는 낱말 하나까지 본다 — 「배포랑 결과 확인은 생략」.
static JOINED: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:랑|와|나|(?:^|[^결효성경통])과|및|또는|혹은|[/·,+&]|(?:^|{NW})(?:and|or))\s*(?:\S+\s+)?$"
    ))
});
/// 문장의 맨 앞.
static SENTENCE_START: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|[^0-9][.!…\n])\s*$"));
/// 건너뛴 카드 말고 다른 것을 가리키는 말.
static OTHER_CARDS: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"나머지|다른|딴|남은|남는|다음|(?:그|이)\s*밖|(?:위|아래|밑|앞|뒤|마지막|번째|첫째?|[둘셋넷]째|처음|[0-9]\s*번)(?:의|에|쪽)?\s*(?:있는\s*)?(?:거|것|건|걸|카드|명령|요청|pr|승인|허락|머지|진행)|(?:^|{NW})(?:rest|others?|remaining|next|(?:first|second|third|last)(?:\s+(?:one|card|command|request|pr))?)(?:$|{NW})"
    ))
});
/// 「카드는 생략하고」가 어느 카드를 가리킨 말이 아니라 묻지 말라는 말인가 — 문장 맨 앞에서 꾸미는 말 없이 쓴 때뿐이다.
fn skips_any_card(before: &str, said: &str, rest: &str) -> bool {
    SENTENCE_START.is_match(before)
        && !said.split(is_js_ws).any(|w| w == "this")
        && !OTHER_CARDS.is_match(rest)
}
/// 링크한 것 가운데 어느 것만이라는 말. 링크에 카드 아닌 글이 섞여 정할 카드가 하나일 때도 본다.
static ONE_OF_CARDS: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:하나|(?:한|1)\s*(?:개|건|장)|것|거|건|카드|명령어?|요청|작업|쪽|번째|(?:^|{NW})pr)\s*(?:{ONLY}|에\s*한(?:해|하|정)|한정)|(?:^|{NW})(?:only|just)\s+(?:this|that|one|the)(?:$|{NW})|(?:^|{NW})(?:this|that|one)\s+(?:[a-z]+\s+)?only(?:$|{NW})|놔\s*(?:두|둬|둔)|냅\s*두|됐고|대신|무시하고|(?:번째|중)\s*(?:하나|거|것|카드|승인|허락|머지|진행)|(?:^|{NW})(?:instead|ignor(?:e|ing))(?:$|{NW})"
    ))
});
/// 글이 카드 말고 따로 가리킨 것.
#[derive(Clone, Copy)]
struct Refs {
    /// 링크한 카드 수(같은 것은 한 번).
    links: usize,
    /// 다듬으며 지운 코드나 주소가 있다.
    erased: bool,
}

/// 일부만 허락한다는 말이 있는가. `rest` 는 [`read_chat_body`] 가 다듬은 글이다. 카드를 여러 장 링크했으면 건너뛰라는 말이나
/// 하나만이라는 말이 그중 어느 것인지 알 수 없어 일부만으로 읽는다.
fn says_partial(rest: &str, refs: Refs) -> bool {
    let s = MARKS.replace_all(rest, "").replace('_', " ");
    let s = CLOSE_PAREN.replace_all(&s, "${1}");
    let s = SKIP_ASKING.replace_all(&s, |c: &regex::Captures<'_>| {
        let m = c.get(0).expect("whole match");
        let said = m
            .as_str()
            .trim_start_matches(|c: char| !c.is_alphanumeric());
        let before = &s[..m.end() - said.len()];
        let names_card = said.contains("카드") || said.contains("card");
        if refs.links > 1
            || JOINED.is_match(&s[..m.start()])
            || names_card
                && (refs.links > 0 || refs.erased || !skips_any_card(before, said, &s[m.end()..]))
        {
            m.as_str().to_string()
        } else if m.as_str().ends_with("approve") {
            " approve".to_string()
        } else {
            " ".to_string()
        }
    });
    let s = PLAIN.replace_all(&s, " ");
    let s = JUST_READ_IT.replace_all(&s, "${1} read ${2}");
    PARTIAL.is_match(&s) || refs.links > 1 && ONE_OF_CARDS.is_match(&CI_WORD.replace_all(&s, " "))
}

/// 대상을 좁히는 말과 그 뒤에 끼는 말 — 「커밋만」·「커밋만 하고」·「커밋에 한해 일단」. `$1` 은 조사 「만」이다.
const NARROWING: &str = r"(?:(만)(?:은|큼은|이라도|이?요)?|에\s*한(?:해서?|하여|정해서?|정하여)|(?:으로|로)?\s*한정(?:해서?|하여|하고|으로)?|(?:으로|로)\s*제한(?:해서?|하여|하고)?)(?:\s*(?:(?:할\s*|하는\s*)?수\s*있(?:게|도록)|가능하?(?:게|도록)?|(?:(?:허용|허가|실행|처리|적용|반영|수행|사용)?\s*(?:하|되)|돌리|올리|쓰|열|풀|넣|보내)(?:게|도록|고|는\s*(?:걸로|것으로|거로|조건으로|쪽으로|식으로))|(?:허용|허가)?\s*(?:해(?:서|도|줘|주고|요)?|(?:돌려|올려|써|열어|풀어|넣어|보내)(?:서|줘|주고)?|돼(?:서|요)?|되면|하면)|허용|허가|으?로)){0,2}[\s.,;:!~…]*(?:(?:좀|일단|우선|먼저|바로|그냥|다|빨리|얼른|지금|모두|전부)[\s,]*){0,2}";
/// 대상을 좁히고 그것으로 할 일을 이어 말한 꼴 — 「커밋만 배포하고 승인」·「커밋만 서버에 올리게 승인」. `$1` 은 조사 「만」, `$2` 는 할 일,
/// `$3` 은 그 끝이다.
const NARROWED_DOING: &str = r"(?:(만)(?:은|이라도)?|에\s*한(?:해서?|하여|정해서?|정하여))(\s*(?:[^\s.,;:!~…]+\s+){0,3}?[가-힣a-z]+?)(고|게|도록|는\s*(?:걸로|것으로|거로|조건으로|쪽으로|식으로))(?:\s*(?:나서|하고))?[\s.,;:!~…]*(?:(?:좀|일단|우선|먼저|바로|그냥|다|빨리|얼른|지금|모두|전부)[\s,]*){0,2}";
static DOING_BEFORE_GRANT: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"{NARROWED_DOING}(?:승인|허락|머지|진행|approve)")));
static DOING_AT_END: LazyLock<Regex> = LazyLock::new(|| re(&format!("{NARROWED_DOING}$")));
/// 「-고」로 끝나도 허락할 일이 아니라 살펴본 일이나 바뀐 모습을 말하는 말(앞붙임 글의 끝).
static NOT_DOING: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:(?:확인|검토|체크|리뷰|점검|검증|대조|비교|참고|이해|질문|생각|말|언급|설명|무시|조심|주의|고려|감안|보고|답)(?:을|를|만|도)?\s*(?:(?:좀|다|한\s*번)\s*)?(?:하|해\s*보)|(?:필요|급|중요|이상|간단|충분|동일|비슷|사소)하|(?:변경|수정|추가|삭제|갱신|업데이트)\s*되|(?:^|\s)(?:보|읽|훑|듣|묻|살피|기다리|믿|그리|다르|같|있|없|바뀌|남|걸리|맞|틀리|많|적|작|크|길|짧|좋|괜찮|느리|늘|줄|나|뜨|생기)|(?:살펴|읽어|훑어|들여다|열어|둘러|물어)\s*보|알려\s*주)$",
    )
});
/// 말을 남긴다는 말 — 「댓글만 남기고 승인」·「질문만 하나 하고 승인」.
static LEAVES_WORDS_DOING: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(?:(?:하나|몇\s*개|좀|더)\s*)?(?:남기|달|적|하)$"));
static LEAVES_WORDS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:댓글|코멘트|의견|메모|기록|말|질문|한마디)$"));
/// 승인하는 말 바로 앞에서 대상을 좁히는 말 — 「커밋만 승인」·「커밋에 한해 승인」·「commits only, approve」.
static ONLY_BEFORE_GRANT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"{NARROWING}(?:승인|허락|머지|진행|approve)|(?:^|{NW})only\s*[.,;:!]*\s*(?:승인|허락|머지|진행|approve\s*(?:$|[^a-z\s]))|(?:^|{NW})only\s*[.,;:!]+\s*approve"
    ))
});
/// 영어로 앞에서 대상을 좁히는 말 — 「only push, approve」·「just 커밋 승인」. `$1` 이 앞 낱말, `$2` 가 only·just, `$3` 이 대상이다.
static ONLY_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|{NW})(?:([a-z]+)\s+)?(only|just|solely|exclusively|strictly)\s+([^.;:!…\n]+?)[\s.,;:!…]*(?:승인|허락|머지|진행|(?:and\s+)?approve)"
    ))
});
/// 대상이 때이거나 횟수인 말.
static TIME_EN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^(?:for\s+)?(?:now|today|once|one\s*(?:-\s*)?time|{SHORT_EN}|[0-9]+\s+days|(?:a|one)\s+week)$"
    ))
});
/// 허락의 대상이 아니라 이미 한 일이나 살펴본 느낌을 말하는 말.
static REMARK: LazyLock<Regex> = LazyLock::new(|| {
    let parts = [
        r"(?:did|done|ran|saw|got|looked|noticed|wanted|fyi|because|read\s+(?:it|this|that|them|through|over))(?:$|[\s,])",
        // 「checked commands」는 살펴본 명령이라는 이름이다.
        r"(?:checked|reviewed|tested|finished|verified|confirmed)(?:$|\s*,|\s+(?:it|this|that|them|these|those|the|an?|my|your|all|everything|over|through|with|in|on|and|[a-z]+ly|reading|reviewing|checking|testing|looking)(?:$|[\s,]))",
        r"(?:do\s+(?:it|this|that)|go(?:\s+(?:ahead|on|for\s+it))?)(?:\s+now)?(?:$|\s*,)",
        r"to\s+(?:be\s+(?:clear|safe|sure)|confirm|clarify|note|recap|make\s+sure|double[\s-]*check|let\s+you\s+know)(?:$|[\s,])",
        // 살펴본 느낌.
        r"(?:(?:an?|some|few|very|tiny|minor|small|cosmetic|quick|little)\s+)*(?:nits?|typos?)(?:$|\s*,)",
        r"(?:an?|minor|small|cosmetic)\s+(?:(?:an?|some|few|very|tiny|minor|small|cosmetic|quick|little)\s+)*(?:comments?|notes?|questions?|concerns?|suggestions?|remarks?|thoughts?|look|glance|formality|reminder|heads[\s-]*up)(?:$|\s*,)",
        r"(?:minor|small|cosmetic|lgtm|good|fine|(?:looks?|seems?)\s+(?:[a-z]+\s+)?(?:good|fine|ok|okay|great|right|correct|clean))(?:$|\s*,)",
    ];
    re(&format!(
        r"^(?:{})|(?:했|봤|됐)(?:어|네|고|음|다|지|는데|지만|거든|으니까?|습니다)요?(?:$|[\s,])",
        parts.join("|")
    ))
});
/// 「only」 뒤에서는 [`REMARK`] 꼴이어도 허락의 대상으로 읽는 말 — 「only」는 「just」와 달리 바로 뒤의 이름을 좁힌다. `$1` 이 살펴봤다는
/// 말 뒤의 이름이다.
static ONLY_NAMES: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:checked|reviewed|tested|finished|verified|confirmed)\s+(?:(?:all|the|this|that|these|those|an?|my|your)\s+)+([^,]+)|(?:(?:an?|some|few|very|tiny|quick|little)\s+)+(?:comments?|notes?|questions?|concerns?|suggestions?|remarks?|thoughts?)(?:$|\s*,))",
    )
});
/// 살펴본 것의 이름이나 어떻게 살펴봤는지 — 「only checked the diff」·「only tested this locally」.
static LOOKED_AT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|{NW})(?:diffs?|code|logs?|outputs?|results?|changes?|prs?|docs?|plans?|cards?|requests?|summary|descriptions?|tests?|titles?|body|messages?|files?|lists?|configs?|status|ci)(?:$|{NW})|^(?:[a-z]+ly|once|twice|now|today|so\s+far|with|in|on|at|for|and|over|through|myself)(?:$|{NW})"
    ))
});
/// 앞 낱말이 이러면 「only」·「just」는 말하는 이나 사실을 꾸민다 — 「i just checked」·「it is just docs」.
const NOT_ONLY_AFTER: [&str; 20] = [
    "i", "ive", "we", "weve", "it", "its", "this", "thats", "that", "is", "are", "was", "were",
    "has", "have", "the", "theres", "there", "not", "if",
];

enum Only {
    No,
    Merge,
    Other,
}
/// 영어로 앞에서 좁힌 말 하나가 무엇을 좁혔는가.
fn only_first(c: &regex::Captures<'_>) -> Only {
    if c.get(1)
        .is_some_and(|w| NOT_ONLY_AFTER.contains(&w.as_str()))
    {
        return Only::No;
    }
    let target = js_trim(&c[3]).trim_end_matches([',', ' ']);
    let names = &c[2] != "just"
        && ONLY_NAMES.captures(target).is_some_and(|n| {
            n.get(1)
                .is_none_or(|named| !LOOKED_AT.is_match(named.as_str()))
        });
    if target == "approve" || target.starts_with("approve ") || !names && REMARK.is_match(target) {
        return Only::No;
    }
    if TIME_EN.is_match(target) {
        return Only::No;
    }
    if MERGE_WHOLE.is_match(target) {
        return Only::Merge;
    }
    let bare = target.strip_suffix('만').unwrap_or(target);
    let whole = |r: &Regex| r.find(bare).is_some_and(|m| m.start() == 0);
    let this = if bare.is_ascii() {
        THIS_EN.is_match(bare)
    } else {
        whole(&THIS_CARD_END)
    };
    let named = [format!("{bare}만"), format!("only {bare}")]
        .iter()
        .any(|p| says_once(p) || SCOPE_WORDS.iter().any(|w| p.contains(w)));
    if this && named || whole(&TIME_END) {
        Only::No
    } else {
        Only::Other
    }
}
/// 「this command」·「for this mandate」처럼 가리키는 말뿐인 대상.
static THIS_EN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:for|in|on)\s+)?(?:this|that)(?:\s+[a-z]+)?(?:\s+(?:command|request|card|pr|time|turn|run))?$",
    )
});
static MERGE_WHOLE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:(?:the|a)\s+)?(?:머지|merges?|merging)$"));
/// 좁히는 말이 잇달아 온 꼴의 앞쪽 — 「커밋만 이번만 승인」의 「커밋만」.
static ONLY_AT_END: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"{NARROWING}$|(?:^|{NW})only[\s.,;:!]*$")));
/// 「볼만해」처럼 「만하다」가 붙는 말(앞붙임 글의 끝) — 「만」은 조사가 아니다.
static WORTH_END: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:^|[^가-힣])(?:볼|쓸|할|갈|믿을|먹을|들을|봐줄|받을|참을|그럴듯할)$"));
/// 「이 명령」처럼 카드가 청한 것을 가리키는 말(앞붙임 글의 끝). `$1` 이 대상의 첫 낱말이다.
static THIS_CARD_END: LazyLock<Regex> = LazyLock::new(|| {
    const NOUN: &str =
        "(?:명령어?|요청|작업|카드|건|거|것|실행|권한|채널|위임장|스레드|pr|에이전트)";
    re(&format!(
        r"(?:^|[^가-힣a-z0-9])(?:[이그저요]\s*(?:것|거|건)|(?:[이그저요]|해당|이번|요번)\s*{NOUN}|(?:[이그저요]|해당|이번|요번)\s+([^\s.,;:!~…]+)(?:\s+{NOUN})?|(?:[이그저요]|해당|이번|요번)|(?:this|that)(?:\s+[a-z]+){{0,3}})(?:\s*(?:하나|한\s*[개건번]))?(?:\s*(?:동안|안에서|내에서|에서))?$"
    ))
});
/// 때나 횟수를 가리키는 말(앞붙임 글의 끝).
static TIME_END: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:^|[^가-힣a-z0-9])(?:[이요]번에?|지금|오늘(?:\s*하루)?|하루|이틀|사흘|하나|일\s*회|once|one[\s-]*time|(?:한|1)\s*(?:번|회|턴|차례|개|건)|(?:[0-9]+|한|두|세|몇)\s*(?:분|시간)|[0-9]+\s*일|일주일|today)(?:\s*동안)?$",
    )
});
/// 하루하루 세는 한 번만([`ONCE_WORD`])보다 길어 오래 가는 허락의 기간을 그대로 담는 말.
static WEEK_END: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:일주일|(?:^|[^0-9])(?:[7-9]|[1-9][0-9]+)\s*일)(?:\s*동안)?$"));
static MERGE_END: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:^|[^가-힣a-z0-9])(?:머지|merges?)(?:\s*(?:권한|명령|작업|요청))?$"));
/// 「지」·「다」로 끝나는 이름 — 뒤에 붙은 「만」은 조사다(「하지만」·「합니다만」과 가른다). [`JI_NOUNS`] 에 더해 본다.
const MORE_NOUNS: [&str; 12] = [
    "까지",
    "유지",
    "정지",
    "해지",
    "감지",
    "방지",
    "배지",
    "엣지",
    "브리지",
    "스토리지",
    "편지",
    "람다",
];
const NOT_THIS_CARD: [&str; 6] = ["외", "나머지", "다음", "중", "위", "아래"];
static MENTION_ONLY: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?i)<@{UUID}>(\s*만)")));

/// 「있」 말고 받침이 ㅆ 인 글자가 있는가 — 「봤고」·「바뀌었으니」처럼 이미 있은 일을 말한다.
fn tells_past(s: &str) -> bool {
    s.chars()
        .any(|c| ('가'..='힣').contains(&c) && c != '있' && (c as u32 - '가' as u32) % 28 == 20)
}
/// `c`([`NARROWED_DOING`])가 `before` 끝의 대상으로 할 일을 말하는가.
fn says_doing(before: &str, c: &regex::Captures<'_>) -> bool {
    let (doing, ending) = (&c[2], &c[3]);
    if tells_past(doing) {
        return false;
    }
    if c.get(1).is_some() {
        // 「만들고」·「오랜만에」·「10만」·「그만」의 「만」은 조사가 아니다.
        let joined = !doing.starts_with(is_js_ws);
        if joined
            && (before.ends_with(is_js_ws)
                || doing.starts_with(['료', '들', '약', '기', '족', '나', '큼', '에', '지']))
            || before.ends_with(|c: char| c.is_ascii_digit() || "백천십".contains(c))
            || ["그", "이", "조금", "잠시"].contains(&before.rsplit(is_js_ws).next().unwrap_or(""))
        {
            return false;
        }
    }
    ending != "고"
        || !(NOT_DOING.is_match(doing)
            || LEAVES_WORDS_DOING.is_match(doing) && LEAVES_WORDS.is_match(before))
}

/// 승인하는 말 바로 앞에서 대상을 좁혔는가. 지금 한 번만이라는 말·허락의 범위를 가리키는 말은 빼고 본다. 머지만이라는 말은 따로 돌려준다
/// — 머지 카드에서는 카드가 청한 그대로다.
fn narrows_target(body: &str) -> (bool, bool) {
    let shown = CODE_BLOCK.replace_all(body, " ");
    let shown = CODE_INLINE.replace_all(&shown, "코드");
    let shown = MENTION_ONLY.replace_all(&shown, "멘션${1}");
    let Some(b) = read_chat_body(&shown) else {
        return (false, false);
    };
    let s = MARKS.replace_all(&b.rest, "").replace('_', " ");
    let s = CLOSE_PAREN.replace_all(&s, "${1}");
    let many = dedupe(b.ids).len() > 1;
    let (mut other, mut merge) = (false, false);
    for c in ONLY_BEFORE_GRANT.captures_iter(&s) {
        let mut c = c;
        let mut end = c.get(0).expect("whole match").start();
        loop {
            match narrowed_by(&s[..end], &c) {
                Narrowed::Other => other = true,
                Narrowed::Merge => merge = true,
                // 링크를 지운 자리에 「만」만 남았다 — 가리킨 것이 그 카드다. 여러 장이면 어느 것인지 알 수 없다.
                Narrowed::Link => other |= many,
                Narrowed::No => {}
                // 앞에서 대상을 또 좁혔을 수 있다.
                Narrowed::Within(start) => {
                    let before = &s[..start];
                    let doing = || {
                        DOING_AT_END.captures(before).filter(|d| {
                            says_doing(&before[..d.get(0).expect("whole match").start()], d)
                        })
                    };
                    if let Some(next) = ONLY_AT_END.captures(before).or_else(doing) {
                        end = next.get(0).expect("whole match").start();
                        c = next;
                        continue;
                    }
                }
            }
            break;
        }
    }
    let mut from = 0;
    while let Some(c) = DOING_BEFORE_GRANT.captures_at(&s, from) {
        let before = &s[..c.get(0).expect("whole match").start()];
        if says_doing(before, &c) {
            match narrowed_by(before, &c) {
                Narrowed::Other => other = true,
                Narrowed::Merge => merge = true,
                Narrowed::Link => other |= many,
                Narrowed::No | Narrowed::Within(_) => {}
            }
        }
        // 할 일로 읽은 말 안에 좁히는 말이 또 있을 수 있다.
        from = c.get(2).expect("doing").start();
    }
    let mut from = 0;
    while let Some(c) = ONLY_FIRST.captures_at(&s, from) {
        match only_first(&c) {
            Only::Other => other = true,
            Only::Merge => merge = true,
            Only::No => {}
        }
        from = c.get(2).expect("only or just").end();
    }
    (other, merge)
}

enum Narrowed {
    /// 대상이 글에 없다(링크·인용을 지운 자리).
    Link,
    /// 「하지만」처럼 좁히는 말이 아니다.
    No,
    /// 카드가 청한 것이나 때·범위를 가리킨 말이다. 그 말이 시작하는 자리.
    Within(usize),
    Merge,
    Other,
}

/// 좁히는 말 `c` 가 `raw` 끝의 무엇을 좁혔는가.
fn narrowed_by(raw: &str, c: &regex::Captures<'_>) -> Narrowed {
    let target = raw.trim_end_matches(is_js_ws);
    if js_trim(target).is_empty() {
        return Narrowed::Link;
    }
    let attached = c.get(1).is_some() && target.len() == raw.len();
    let named = JI_NOUNS
        .iter()
        .chain(MORE_NOUNS.iter())
        .any(|n| target.ends_with(n));
    let worth = c[0].starts_with("만해") && WORTH_END.is_match(target);
    if attached && (target.ends_with(['지', '다']) && !named || worth) {
        return Narrowed::No;
    }
    let marker = if c[0].contains("only") {
        " only"
    } else if c.get(1).is_some() {
        "만"
    } else {
        "에 한해"
    };
    let phrase = |from: usize| format!("{}{marker}", js_trim(&target[from..]));
    let this_card = THIS_CARD_END.captures(target).and_then(|t| {
        let start = t.get(0).expect("whole match").start();
        let p = phrase(start);
        let noun = t.get(1).map_or("", |n| n.as_str());
        (!NOT_THIS_CARD.contains(&noun)
            && (says_once(&p) || SCOPE_WORDS.iter().any(|w| p.contains(w))))
        .then_some(start)
    });
    let time = || {
        TIME_END
            .find(target)
            .filter(|t| ONCE_WORD.is_match(&phrase(t.start())) || WEEK_END.is_match(t.as_str()))
            .map(|t| t.start())
    };
    if let Some(start) = this_card.or_else(time) {
        Narrowed::Within(start)
    } else if MERGE_END.is_match(target) {
        Narrowed::Merge
    } else {
        Narrowed::Other
    }
}

/// 오래 가는 허락을 그대로 가리키는 말 — 있으면 「이 …만」은 기간이 아니라 대상을 좁힌 말로 읽는다.
static LONG_WORD: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"위임장\s*(?:동안|내내|기간)|(?:(?:^|[^0-9])7\s*일|일주일)\s*(?:동안|간|승인|허락)|(?:for|during)\s+(?:this|the)\s+mandate|(?:7|seven)\s+days",
    )
});
/// 가리키는 말 뒤에 오는 「대상 + 만」·「대상 + 에 한해」(대상은 네 낱말까지). `$1` 이 대상이다.
static ONLY_THIS_AT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^\s*((?:[^\t\n\r .,;:!~…]+\s+){0,3}[^\t\n\r .,;:!~…]*?)\s*(?:만(?:$|[^가-힣]|승인|허락|머지|진행|해|요)|에\s*한(?:해|하|정)|한정)",
    )
});
/// 「이번 + 대상(두 낱말까지) + 승인」. `$1` 이 대상이다.
static THIS_ROUND_AT: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^\s*((?:[^\t\n\r .,;:!~…]+\s+)?[^\t\n\r .,;:!~…]*?)\s*(?:승인|허락|머지|진행|approve)")
});
/// 영어의 「just this …」·「only approve this …」·「this … only」. `$1`·`$2` 가 대상이다.
static ONLY_THIS_EN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|{NW})(?:(?:just\s+(?:for\s+)?|only\s+(?:for\s+|approve\s+)?)(?:this|that)(?:$|\s+([a-z]+)|{NW})|(?:this|that)\s+((?:[a-z]+\s+){{0,3}})only(?:$|{NW}))"
    ))
});
/// 오래 가는 허락이 원래 갈리는 범위 — 「이 채널만」은 한 번만이라는 말이 아니다. 에이전트는 넣지 않는다: 오래 가는 허락은 일을 넘겨받은
/// 다른 에이전트에게도 통해, 「이 에이전트만」보다 넓다.
const SCOPE_WORDS: [&str; 4] = ["위임장", "채널", "mandate", "channel"];
/// 「지」로 끝나는 이름 — 뒤에 붙은 「만」은 조사다(「하지만」과 가른다).
const JI_NOUNS: [&str; 6] = ["메시지", "페이지", "이미지", "패키지", "머지", "공지"];
const THIS_WORDS: [&str; 7] = ["이번", "요번", "이", "요", "그", "저", "해당"];

fn names_scope(target: &str) -> bool {
    target
        .split(is_js_ws)
        .rfind(|w| !w.is_empty())
        .is_some_and(|w| SCOPE_WORDS.iter().any(|s| w.starts_with(s)))
}

/// 「이번에」 뒤에서 지난 일을 꾸미는 말 — 있으면 「이번에」는 때를 가리킬 뿐이다. 여기 없는 말은 한 번만으로 읽는다(허락이 좁아지는 쪽).
const PAST_WORDS: [&str; 10] = [
    "올린",
    "말한",
    "요청한",
    "부탁한",
    "보낸",
    "만든",
    "고친",
    "바꾼",
    "추가한",
    "세운",
];

/// 「이번에」와 승인하는 말 사이에 「올린」처럼 지난 일을 꾸미는 말이 있는가.
fn names_past_item(rest: &str) -> bool {
    let end = ["승인", "허락", "머지", "진행", "approve"]
        .iter()
        .filter_map(|w| rest.find(w))
        .min()
        .unwrap_or(rest.len());
    rest[..end].split(is_js_ws).any(|w| PAST_WORDS.contains(&w))
}

/// 한 번만 허락한다는 말이 있는가. 낱말([`ONCE_WORD`])이 없어도 「이·이번 + 대상 + 만」 꼴이면 그렇게 읽는다.
fn says_once(s: &str) -> bool {
    if ONCE_WORD.is_match(s) {
        return true;
    }
    if LONG_WORD.is_match(s) {
        return false;
    }
    if ONLY_THIS_EN.captures_iter(s).any(|c| {
        !c.get(1)
            .or_else(|| c.get(2))
            .is_some_and(|m| names_scope(m.as_str()))
    }) {
        return true;
    }
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        let starts_word = !prev.is_some_and(char::is_alphanumeric);
        prev = Some(c);
        if !starts_word {
            continue;
        }
        for this in THIS_WORDS {
            let Some(rest) = s[i..].strip_prefix(this) else {
                continue;
            };
            let only = ONLY_THIS_AT.captures(rest).is_some_and(|m| {
                let target = js_trim(&m[1]);
                // 「하지만」·「10만」의 「만」은 조사가 아니다.
                let particle = !target.ends_with(|c: char| c == '지' || c.is_ascii_digit())
                    || JI_NOUNS.iter().any(|n| target.ends_with(n));
                particle && !names_scope(target)
            });
            let round = this.ends_with('번')
                && !rest.starts_with('에')
                && THIS_ROUND_AT
                    .captures(rest)
                    .is_some_and(|m| !names_scope(&m[1]));
            let this_time = this.ends_with('번')
                && rest.strip_prefix('에').is_some_and(|r| !names_past_item(r));
            if only || round || this_time {
                return true;
            }
        }
    }
    false
}

const PICK_END: &str = r"(?:\s*(?:으로|로))?(?:\s*(?:해|해\s*줘|해\s*주세요|가자|갈게|하자|할게|합니다|진행해|진행|부탁해|부탁합니다|부탁드립니다|ㄱㄱ|고고))?(?:요)?";
static PICK_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^(?:\(\s*([1-9])\s*\)|([1-9])\s*번?(?:\s*안)?){PICK_END}$"
    ))
});
static PICK_LETTER: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^(?:\(\s*([가나다라마바])\s*\)|([가나다라마바])\s*안){PICK_END}$"
    ))
});
static PICK_RECOMMENDED: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^(?:추천(?:대로|안|한\s*(?:것|거|대로|안))|as\s+recommended|recommended|go\s+with\s+(?:the\s+)?recommend(?:ed|ation)){PICK_END}$"
    ))
});
static PICK_END_ONLY: LazyLock<Regex> = LazyLock::new(|| re(&format!("{PICK_END}$")));
static WS_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
static QUOTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^[「『"'“‘]+|[」』"'”’]+$"#).expect("quotes"));
const LETTERS: [char; 6] = ['가', '나', '다', '라', '마', '바'];

/// 글 승인 판정이 **볼 수도 있는** 글을 가르는 넓은 체 — TS `CHAT_APPROVAL_GUARD_WORDS` 와 같은 목록.
pub const CHAT_APPROVAL_GUARD_WORDS: [&str; 11] = [
    "승인",
    "허락",
    "머지",
    "진행",
    "approve",
    "거절",
    "deny",
    "deni",
    "바이패스",
    "bypass",
    "harkroom://message/",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatBlock {
    Negated,
    Question,
    Bypass,
    Conflict,
    NotFinal,
    DenyNotFinal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAction {
    Approve,
    Deny,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatApprovalParse {
    pub card_ids: Vec<String>,
    pub action: Option<ChatAction>,
    pub block: Option<ChatBlock>,
    pub ci_word: bool,
    /// 한 번만 허락한다는 말이 있다.
    pub once_word: bool,
    /// 일부만 허락한다는 말이 있다.
    pub partial: bool,
    /// 머지만 허락한다는 말이 있다 — 머지 카드에서는 카드가 청한 그대로고, 다른 카드에서는 일부만이다.
    pub merge_only: bool,
    /// 링크한 메시지가 여러 개일 때, 그 카드들을 모두 가리킨 글인가.
    several: Several,
}
impl ChatApprovalParse {
    /// 이 글로 카드 여러 장을 함께 정한다 — 모두 가리킨 글이 아니면 하나도 정하지 않는다.
    pub fn for_several(&mut self) {
        match self.several {
            Several::Unclear => self.partial = true,
            Several::Merges => self.merge_only = true,
            Several::All => {}
        }
    }
}

struct ChatBody {
    ids: Vec<String>,
    rest: String,
}

/// TS `readChatBody` — 인용·코드를 지우고, 카드 링크를 뽑고(마크다운 링크 먼저), 멘션·주소를 지운 뒤 소문자로. 2,000자 넘으면 None.
fn read_chat_body(body: &str) -> Option<ChatBody> {
    read_marked(body, " ")
}

/// 카드 링크가 있던 자리.
pub(super) const CARD_MARK: char = '\u{1}';
/// [`read_chat_body`] 와 같되 링크 자리에 [`CARD_MARK`] 를 남긴 글. 코드나 주소가 있으면 지운 말이 있으므로 None.
pub(super) fn marked_text(body: &str) -> Option<String> {
    if body.contains('`') || URL.is_match(body) {
        return None;
    }
    let b = read_marked(body, "\u{1}")?;
    Some(MARKS.replace_all(&b.rest, "").replace('_', " "))
}

fn read_marked(body: &str, mark: &str) -> Option<ChatBody> {
    if utf16_len(body) > 2000 {
        return None;
    }
    let s = CODE_BLOCK.replace_all(body, " ");
    let s = CODE_INLINE.replace_all(&s, " ");
    let s = QUOTE_LINE.replace_all(&s, "${1} ");
    let mut ids = Vec::new();
    let mut take = |caps: &regex::Captures<'_>| {
        ids.push(caps[1].to_lowercase());
        mark.to_string()
    };
    let s = MD_MESSAGE_LINK.replace_all(&s, &mut take).into_owned();
    let s = MESSAGE_LINK.replace_all(&s, &mut take).into_owned();
    let s = MENTION_TOKEN.replace_all(&s, " ");
    let s = URL.replace_all(&s, "${1} ");
    Some(ChatBody {
        ids,
        rest: s.to_lowercase(),
    })
}

fn strip_tail(s: &str) -> std::borrow::Cow<'_, str> {
    TAIL.replace(s, "")
}

/// `(?<![미무불비])(?:승인|허락)` 자리마다 `at` 을 불러 하나라도 맞으면 true.
fn any_grant_word(s: &str, mut at: impl FnMut(usize) -> bool) -> bool {
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        let rest = &s[i..];
        if (rest.starts_with("승인") || rest.starts_with("허락"))
            && !matches!(prev, Some('미' | '무' | '불' | '비'))
            && at(i)
        {
            return true;
        }
        prev = Some(c);
    }
    false
}

fn approve_ko(s: &str) -> bool {
    APPROVE_KO_VERB.is_match(s)
        || any_grant_word(s, |i| {
            !APPROVE_KO_NOT_AFTER.is_match(&s[i + "승인".len()..])
        })
}
fn final_grant(s: &str) -> bool {
    any_grant_word(s, |i| FINAL_GRANT_AT.is_match(&s[i..]))
}
fn approve_final(s: &str) -> bool {
    final_grant(s) || FINAL_VERB.is_match(s) || FINAL_APPROVE_EN.is_match(s)
}
fn approve_explicit_final(s: &str) -> bool {
    final_grant(s) || FINAL_APPROVE_EN.is_match(s)
}

/// TS `isExplicitApproval` — 링크 없이도 승인으로 셀 꼴(n15).
pub fn is_explicit_approval(body: &str) -> bool {
    read_chat_body(body).is_some_and(|r| approve_explicit_final(&strip_tail(&r.rest)))
}

/// 글 본문이 가리킨 메시지 링크(`harkroom://message/<id>`, 마크다운 링크 포함)의 id — 인용·코드 안 링크는 빼고 소문자·중복 없이.
/// 2,000자 넘는 글은 빈 목록이다([`read_chat_body`] 와 같은 한도). 카드를 글로 닫을 때 「이 글이 그 카드를 가리켰나」를 본다.
pub fn linked_message_ids(body: &str) -> Vec<String> {
    read_chat_body(body)
        .map(|b| dedupe(b.ids))
        .unwrap_or_default()
}

fn dedupe(ids: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// TS `parseChatApproval`.
pub fn parse_chat_approval(body: &str) -> Option<ChatApprovalParse> {
    let ChatBody { ids, rest } = read_chat_body(body)?;
    let card_ids = dedupe(ids);
    let refs = Refs {
        links: card_ids.len(),
        erased: body.contains('`') || URL.is_match(body),
    };
    let (narrowed, merge_only) = narrows_target(body);
    let partial = narrowed
        || says_partial(&rest, refs)
        || CODE_ONLY.is_match(body)
            && read_chat_body(&CODE_ONLY.replace_all(body, "${1}${2}"))
                .is_some_and(|b| says_partial(&b.rest, refs));
    let approve = approve_ko(&rest) || APPROVE_EN.is_match(&rest);
    let deny = DENY.is_match(&rest);
    let bypass = BYPASS.is_match(&rest);
    if !approve && !deny && !bypass && card_ids.is_empty() {
        return None;
    }
    let mut block = None;
    if approve || deny || bypass {
        block = if bypass {
            Some(ChatBlock::Bypass)
        } else if QUESTION.is_match(&rest) {
            Some(ChatBlock::Question)
        } else if NEGATION.is_match(&rest) {
            Some(ChatBlock::Negated)
        } else if QUESTION_KO.is_match(&rest) {
            Some(ChatBlock::Question)
        } else if approve && deny {
            Some(ChatBlock::Conflict)
        } else {
            let tail = strip_tail(&rest);
            let fin = if approve {
                approve_final(&tail)
            } else {
                DENY_FINAL.is_match(&tail)
            };
            (!fin).then_some(if approve {
                ChatBlock::NotFinal
            } else {
                ChatBlock::DenyNotFinal
            })
        };
    }
    Some(ChatApprovalParse {
        several: read_several(body, card_ids.len()),
        card_ids,
        action: if approve {
            Some(ChatAction::Approve)
        } else if deny {
            Some(ChatAction::Deny)
        } else {
            None
        },
        block,
        ci_word: CI_WORD.is_match(&rest),
        once_word: says_once(&rest),
        partial,
        merge_only,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskPick {
    Index(usize),
    Recommended,
    Label { text: String, bare: String },
}
impl AskPick {
    /// 번호·추천은 명시적 고름(`explicit: true`), 이름은 아니다.
    pub fn explicit(&self) -> bool {
        !matches!(self, AskPick::Label { .. })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskPickParse {
    pub card_ids: Vec<String>,
    pub pick: AskPick,
}

/// TS `normLabel`.
pub fn norm_label(s: &str) -> String {
    let s = s.to_lowercase();
    let s = WS_RUN.replace_all(&s, " ");
    let s = strip_tail(&s);
    let s = QUOTES.replace_all(&s, "");
    js_trim(&s).to_string()
}

/// TS `parseAskPick`.
pub fn parse_ask_pick(body: &str) -> Option<AskPickParse> {
    let ChatBody { ids, rest } = read_chat_body(body)?;
    let collapsed = WS_RUN.replace_all(&rest, " ");
    let text = js_trim(&strip_tail(&collapsed)).to_string();
    if text.is_empty() || utf16_len(&text) > 200 {
        return None;
    }
    if QUESTION.is_match(&text)
        || NEGATION.is_match(&text)
        || QUESTION_KO.is_match(&text)
        || BYPASS.is_match(&text)
    {
        return None;
    }
    let card_ids = dedupe(ids);
    if let Some(c) = PICK_NUMBER.captures(&text) {
        let d = c.get(1).or_else(|| c.get(2))?.as_str();
        return Some(AskPickParse {
            card_ids,
            pick: AskPick::Index(d.parse().ok()?),
        });
    }
    if let Some(c) = PICK_LETTER.captures(&text) {
        let l = c.get(1).or_else(|| c.get(2))?.as_str().chars().next()?;
        let n = LETTERS.iter().position(|x| *x == l)? + 1;
        return Some(AskPickParse {
            card_ids,
            pick: AskPick::Index(n),
        });
    }
    if PICK_RECOMMENDED.is_match(&text) {
        return Some(AskPickParse {
            card_ids,
            pick: AskPick::Recommended,
        });
    }
    let bare = norm_label(&PICK_END_ONLY.replace(&text, ""));
    Some(AskPickParse {
        card_ids,
        pick: AskPick::Label {
            text: norm_label(&text),
            bare,
        },
    })
}

pub struct AskOptionRef<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub recommended: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskNoPick {
    NoMatch,
    NoRecommended,
}

/// TS `matchAskPick` — 선택지 **하나**에 맞을 때만 고른다.
pub fn match_ask_pick<'a>(
    options: &[AskOptionRef<'a>],
    pick: &AskPick,
) -> Result<&'a str, AskNoPick> {
    match pick {
        AskPick::Index(n) => n
            .checked_sub(1)
            .and_then(|i| options.get(i))
            .map(|o| o.id)
            .ok_or(AskNoPick::NoMatch),
        AskPick::Recommended => {
            let recs: Vec<_> = options.iter().filter(|o| o.recommended).collect();
            if recs.len() == 1 {
                Ok(recs[0].id)
            } else {
                Err(AskNoPick::NoRecommended)
            }
        }
        AskPick::Label { text, bare } => {
            let hits: Vec<_> = options
                .iter()
                .filter(|o| {
                    let l = norm_label(o.label);
                    !l.is_empty() && (&l == text || &l == bare)
                })
                .collect();
            if hits.len() == 1 {
                Ok(hits[0].id)
            } else {
                Err(AskNoPick::NoMatch)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(s: &str) -> Option<(Option<ChatAction>, Option<ChatBlock>)> {
        parse_chat_approval(s).map(|p| (p.action, p.block))
    }
    const A: Option<ChatAction> = Some(ChatAction::Approve);

    #[test]
    fn linked_ids_only_from_live_links() {
        let a = "0b1c2d3e-0000-4000-8000-00000000000a";
        let b = "0b1c2d3e-0000-4000-8000-00000000000b";
        // 링크 없는 글 — 빈 목록(카드를 닫지 않는다).
        assert!(linked_message_ids("@alice 이건 왜 필요해?").is_empty());
        // 맨 링크·마크다운 링크, 대문자는 소문자로, 중복은 하나로.
        let body = format!(
            "harkroom://message/{} 그리고 [카드](harkroom://message/{b}) harkroom://message/{a}",
            a.to_uppercase()
        );
        // 마크다운 링크를 먼저 뽑으므로 순서는 보지 않는다.
        let mut got = linked_message_ids(&body);
        got.sort();
        assert_eq!(got, vec![a.to_string(), b.to_string()]);
        // 인용·코드 안 링크는 치지 않는다.
        assert!(
            linked_message_ids(&format!(
                "> harkroom://message/{a}\n`harkroom://message/{b}` 뭐야"
            ))
            .is_empty()
        );
    }

    #[test]
    fn approve_basic() {
        assert_eq!(act("승인"), Some((A, None)));
        assert_eq!(act("승인해"), Some((A, None)));
        assert_eq!(act("ok 승인합니다!"), Some((A, None)));
        assert_eq!(act("approve"), Some((A, None)));
        assert_eq!(act("머지해"), Some((A, None)));
        assert_eq!(act("hello"), None);
    }
    #[test]
    fn approve_lookarounds() {
        // 「미승인」은 승인 낱말이 아니다 — 다른 낱말도 없으니 null.
        assert_eq!(act("미승인"), None);
        // 「승인 요청」은 승인 낱말이 아니다.
        assert_eq!(act("승인 요청 왔네"), None);
        // 앞의 「미승인」은 거르고 뒤의 「승인」은 센다.
        assert_eq!(act("미승인 건 승인"), Some((A, None)));
    }
    #[test]
    fn blocks() {
        assert_eq!(act("승인할까?"), Some((A, Some(ChatBlock::Question))));
        assert_eq!(act("승인할까"), Some((A, Some(ChatBlock::Question))));
        assert_eq!(act("승인하지 마"), Some((A, Some(ChatBlock::Negated))));
        assert_eq!(act("승인 안 해"), Some((A, Some(ChatBlock::Negated))));
        assert_eq!(act("바이패스 승인"), Some((A, Some(ChatBlock::Bypass))));
        assert_eq!(act("승인 거절"), Some((A, Some(ChatBlock::Conflict))));
        assert_eq!(act("승인 노"), Some((A, Some(ChatBlock::NotFinal))));
        assert_eq!(
            act("거절 이유는"),
            Some((Some(ChatAction::Deny), Some(ChatBlock::DenyNotFinal)))
        );
        assert_eq!(act("deny"), Some((Some(ChatAction::Deny), None)));
    }
    #[test]
    fn ascii_word_boundary() {
        // JS `\b` 는 ASCII 기준 — 한글 바로 뒤의 approve 도 낱말이다.
        assert_eq!(act("승인approve").map(|x| x.0), Some(A));
        assert_eq!(act("disapproves"), None);
        assert_eq!(act("not approve"), Some((A, Some(ChatBlock::Negated))));
    }
    #[test]
    fn once_words() {
        let once = |s: &str| parse_chat_approval(s).unwrap().once_word;
        for s in [
            "이번만 허락",
            "이번 만 승인",
            "이번 한 번 승인해",
            "이번 한번만 허락해줘",
            "이번 턴만 승인",
            "이번에만 허락",
            "이번엔 승인",
            "이번 실행만 허락",
            "이 턴만 승인",
            "딱 한 번만 허락",
            "1회 승인",
            "지금만 허락",
            "just once, approve",
            "Once: approve it",
            "one-time approve",
            "this time only, approve",
            "this turn approve",
        ] {
            assert!(once(s), "{s}");
        }
        for s in [
            "승인",
            "허락해줘",
            "approve it",
            "이 위임장 동안 승인",
            "이번 위임장 동안 허락",
            "한 번에 승인",
            "1번 승인",
            "이거 승인",
            "7일 허락",
            "`이번만` 허락",
        ] {
            assert!(!once(s), "{s}");
        }
    }
    #[test]
    fn once_by_shape() {
        let once = |s: &str| parse_chat_approval(s).unwrap().once_word;
        for s in [
            "이 명령만 승인",
            "이번 명령만 승인",
            "이것만 승인",
            "이거 하나만 승인해줘",
            "한 턴만 승인",
            "한 번에 한해 승인",
            "한 번에 한해서 허락",
            "이번에 한해 승인",
            "이번에 승인",
            "이번에 허락",
            "이번에 승인할게",
            "이번에 머지해",
            "이번에 진행해",
            "요번에 승인",
            "이번에 이거 승인",
            "이번에 이건 승인할게",
            "이번에 이 명령 승인",
            "이번에 이 PR 머지해",
            "이번에 해당 명령 승인",
            "이번에 그냥 승인",
            "이번에 그냥 이거 승인",
            "이번에 내가 바로 승인",
            "이번에도 승인",
            "이번에 배포 승인",
            "이번에 PR 승인",
            "이번에 이 명령 실행 승인",
            "이번에 우선 승인",
            "이번에 두 개 승인",
            "이 메시지만 승인",
            "이 페이지만 승인",
            "이 이미지만 승인",
            "이 패키지만 승인",
            "이 머지만 승인",
            "이 공지만 승인",
            "이번 건 승인",
            "이번 건은 승인",
            "이번 요청 승인",
            "이번 명령 실행 승인",
            "이번 승인",
            "2시간 승인",
            "이번 작업만 승인",
            "이번 PR만 승인",
            "이 건만 승인",
            "이 명령에 한해 승인",
            "이것만승인",
            "승인. 이 명령만",
            "승인, 이것만요",
            "그 명령만 승인",
            "해당 명령만 허락",
            "이 채널의 이 명령만 승인",
            "이번에 올린 거만 승인",
            "한 차례만 승인",
            "1턴만 승인",
            "임시로 승인",
            "하루만 승인",
            "10분만 허락",
            "한 시간 동안 허락",
            "single use, approve",
            "only 5 minutes, approve",
            "only for an hour, approve",
            "just 30 mins, approve",
            "for 2 hours, approve",
            "only a day, approve",
            "2 hours only, approve",
            "one-off approve",
            "just this one, approve",
            "only this command, approve",
            "this command only: approve",
            "for now, approve",
            "이번 배포 승인",
            "이번 머지 승인",
            "이 스레드만 승인",
            "이 에이전트만 승인",
            "approve only this agent",
            "only approve this",
            "only approve this command",
        ] {
            assert!(once(s), "{s}");
        }
        for s in [
            "이번에 올린 거 승인",
            "이번에 말한 명령 승인",
            "이번에 이미 올린 거 승인",
            "이번에 그 올린 거 승인",
            "이번에 다 올린 거 승인",
            "이번에 내가 올린 거 승인",
            "이번에 요청한 명령 승인",
            "이 명령 승인",
            "이 채널만 승인",
            "이 위임장만 승인",
            "이번 위임장 승인",
            "이번 위임장 동안 승인",
            "이번 주에 올린 배포 승인",
            "only approve this channel",
            "이 위임장 동안 이 명령만 승인",
            "이 명령만 7일 승인",
            "일주일 동안 허락",
            "이거 길지만 승인",
            "이거 급하지 않지만 필요하지만 승인",
            "이거 10만 줄이야 승인",
            "이거 만들어 승인",
            "임시 파일 지우기 승인",
            "16일 배포 승인",
            "approve just for this mandate",
            "approve only this channel",
            "this looks fine, approve",
            "only 7 days, approve",
            "for a week, approve",
        ] {
            assert!(!once(s), "{s}");
        }
    }
    #[test]
    fn partial_words() {
        let partial = |s: &str| parse_chat_approval(s).unwrap().partial;
        let mut wrong = Vec::new();
        for s in [
            "읽기만 승인",
            "읽기만승인",
            "읽기만 허락해줘",
            "읽기 권한만 승인",
            "읽는 것만 승인",
            "읽는 명령만 허락",
            "읽기까지만 승인",
            "읽기까지 승인",
            "읽기로만 승인",
            "읽기 전용으로 승인",
            "읽기 전용 승인",
            "읽기에 한해 승인",
            "읽기 한정 승인",
            "이번 턴에 읽기만 승인",
            "조회만 승인",
            "조회용으로만 허락",
            "조회하는 것만 승인",
            "보는 것만 승인",
            "확인하는 용도로만 승인",
            "쓰기 빼고 승인",
            "쓰기는 제외하고 승인",
            "수정하는 건 빼고 승인",
            "삭제 명령은 빼고 허락",
            "read only, approve",
            "read-only: approve",
            "read access only, approve",
            "only reads, approve",
            "just for reading, approve",
            "except writes, approve",
            "read만 승인",
            "read 권한만 승인",
            "리드만 승인",
            "get만 승인",
            "읽기 명령들만 승인",
            "읽기 쪽만 승인",
            "읽기 정도만 승인",
            "읽기에 대해서만 승인",
            "조회성 명령만 승인",
            "읽기로 한정해서 승인",
            "읽기로 제한해서 승인",
            "\"읽기\"만 승인",
            "「읽기」만 승인",
            "**읽기**만 승인",
            "`읽기`만 승인",
            "`read` 권한만 승인",
            "지우는 건 빼고 승인",
            "푸시 빼고 승인",
            "배포는 빼고 승인",
            "배포는 빼고 머지해",
            "배포는 빼 줘. 승인",
            "배포는 뺄게 승인",
            "배포 뺀 나머지 승인",
            "배포 제외 승인",
            "배포는 제외하고 허락해",
            "write 빼고 승인",
            "쓰기 외에는 승인",
            "배포 외에 승인",
            "배포 이외 승인",
            "배포는 예외로 하고 승인",
            "배포는 건너뛰고 승인",
            "쓰기는 막고 승인",
            "일부만 승인",
            "승인. 배포는 빼고",
            "빼먹은 거 없네, 배포는 빼고 승인",
            "확인만 승인",
            "확인까지만 승인",
            "확인용으로 승인",
            "로그만 허락",
            "로그 보는 것만 승인",
            "볼 수 있게만 승인",
            "읽기만 승인했어",
            "확인만 했고 읽기만 승인",
            "읽기만 했으면 좋겠어 승인",
            "only allow read, approve",
            "allow only reads, approve",
            "just allow reads, approve",
            "limited to reading, approve",
            "restrict it to read, approve",
            "nothing but reads, approve",
            "just read it only, approve",
            "i read only, approve",
            "쓰기 제외 조건으로 승인",
            "삭제 제외 옵션 승인",
            "볼 것만 승인",
            "쓰기 뺀 게 없으면 승인",
            "배포 생략하고 승인",
            "배포 건너뛰고 승인",
            "배포를 막고 승인",
            "배포를 제하고 승인",
            "배포랑 리뷰는 생략하고 승인",
            "배포는 빼서 승인",
            "배포는 빼는 걸로 하고 승인",
            "배포는 빼기로 하고 승인",
            "푸시외에는 승인",
            "배포 외의 명령 승인",
            "이외의 것 승인",
            "읽을 수만 있게 승인",
            "읽을 수 있게만 승인",
            "SELECT문만 승인",
            "(읽기)만 승인",
            "only 읽기 승인",
            "read_only approve",
            "everything besides deploy, approve",
            "omit deploy, approve",
            "deploy excluded, approve",
            "only select queries, approve",
            "skip the review and deploy, approve",
            "커밋만 승인",
            "커밋만, 승인",
            "커밋만 일단 승인",
            "커밋만은 허락",
            "커밋만 할 수 있게 승인",
            "커밋이랑 푸시만 승인",
            "커밋에 한해 승인",
            "빌드까지만 승인",
            "배포 해보기까지만 승인",
            "나머지만 승인",
            "페이지만 승인",
            "이벤트만 승인",
            "이번 턴에 커밋만 승인",
            "이 PR 커밋만 승인",
            "그 외 커밋만 승인",
            "그 나머지만 승인",
            "두 번만 승인",
            "테스트만 진행해",
            "`git commit`만 승인",
            "commits only, approve",
            "everything but deploy, approve",
            "without the deploy, approve",
            "excluding push, approve",
            "배포 카드는 건너뛰고 승인",
            "이 카드는 패스하고 나머지 승인",
            "카드는 건너뛰고 나머지 승인",
            "두 번째 카드는 건너뛰고 승인",
            "`배포` 카드는 건너뛰고 승인",
            "배포랑 카드는 생략하고 승인",
            "배포나 질문은 생략하고 승인",
            "배포 또는 질문은 생략하고 승인",
            "배포랑 결과 확인은 생략하고 승인",
            "배포 + 질문은 생략하고 승인",
            "skip this card, approve",
            "skip the deploy card, approve",
            "커밋만 하고 승인",
            "커밋만 하는 걸로 승인",
            "커밋만 하는 조건으로 승인",
            "커밋만 허용하고 승인",
            "커밋만 허용 승인",
            "커밋만요 승인",
            "커밋만 이 채널에서만 승인",
            "커밋만 이번만 승인",
            "커밋만, 이번 한 번만 승인",
            "커밋으로 한정하는 조건으로 승인",
            "푸시 생략으로 승인",
            "푸시는 패스 승인",
            "푸시 막아두고 승인",
            "커밋만 되는 걸로 승인",
            "커밋만 할 수 있게 하고 승인",
            "커밋만 가능하도록 하고 승인",
            "커밋만 허용해서 승인",
            "커밋만 허용하는 걸로 하고 승인",
            "커밋만으로 승인",
            "커밋만 해 승인",
            "파일만 해 승인",
            "커밋만 해 이번만 승인",
            "커밋만 해줘 이번 한 번만 승인",
            "커밋만 하고 이 채널에서만 승인",
            "카드는 건너뛰고 다른 거 승인",
            "카드는 건너뛰고 남은 거 승인",
            "카드는 생략하고 다음 거 승인",
            "skip the card, the rest approve",
            "only push, approve",
            "just push, approve",
            "ok, only push, approve",
            "you can just push, approve",
            "just the push, approve",
            "only commit and push, approve",
            "only push this time, approve",
            "only in this repo, approve",
            "it is only docs, only push, approve",
            "only 커밋 승인",
            "just 커밋 승인",
            "커밋 only 승인",
            "커밋 only 이번만 승인",
            "commit only approve",
            "commit only, this time only, approve",
            "let's just push, approve",
            "only do push, approve",
            "only do this push, approve",
            "only a commit, approve",
            "only small edits, approve",
            "only cosmetic changes, approve",
            "only good commits, approve",
            "only checked commands, approve",
            "only comments, approve",
            "just notes, approve",
            "only questions, approve",
            "only some comments, approve",
            "only comments 승인",
            "only to push, approve",
            "only push, looks good, approve",
            "only 확인했던 명령 승인",
            "커밋만 돌리고 승인",
            "커밋만 돌려서 승인",
            "커밋만 올리고 이번만 승인",
            "커밋만 처리하는 걸로 승인",
            "카드는 건너뛰고 아래 거 승인",
            "카드는 건너뛰고 마지막 카드 승인",
            "카드는 건너뛰고 그 밖의 거 승인",
            "그 밖의 거 승인",
            "그 밖에는 승인",
            "커밋만 배포하고 승인",
            "커밋만 만들고 승인",
            "문서만 공유하고 승인",
            "문서만 마무리하고 승인",
            "문서만 끝내고 승인",
            "문서만 마치고 승인",
            "커밋만 실행시키고 승인",
            "커밋만 서버에 올리고 승인",
            "커밋만 배포하고 나서 승인",
            "커밋만 배포하게 승인",
            "커밋만 배포하도록 승인",
            "커밋만 배포할 수 있게 승인",
            "커밋만 배포하는 걸로 승인",
            "커밋만 배포하고 이번만 승인",
            "이번만 커밋만 배포하고 승인",
            "커밋에 한해 배포하고 승인",
            "only checked the push, approve",
            "only confirmed the commits, approve",
            "only a comment, approve",
            "only a few comments, approve",
            "카드는 건너뛰고 첫 거 승인",
            "카드는 건너뛰고 첫째 승인",
            "카드는 건너뛰고 1번 승인",
            // 뜻이 갈리는 말은 정하지 않는다.
            "확인만 하고 승인",
            "로그만 보고 승인",
            "그 외엔 문제없네 승인",
            "other than that looks good, approve",
        ] {
            if !partial(s) {
                wrong.push(s);
            }
        }
        for s in [
            "승인",
            "승인해",
            "승인합니다",
            "허락",
            "허락해",
            "허락해줘",
            "머지해",
            "진행해",
            "approve",
            "approve it",
            "이거 승인",
            "이 명령만 승인",
            "이번만 승인",
            "이 위임장 동안 승인",
            "7일 허락",
            "읽기 권한 승인",
            "읽기 승인",
            "조회 명령 승인",
            "확인했어 승인",
            "확인했고 이 명령만 승인",
            "확인했지만 급하니 승인",
            "로그 봤어 승인",
            "조회 만들기 승인",
            "읽기 권한 만료된 카드 승인",
            "변경 사항 승인",
            "쓰기 권한 승인",
            "i read it, approve",
            "already read this, approve",
            "`읽기만` 승인",
            "이번 한 번만 승인",
            "이번 턴만 승인",
            "이거 하나만 승인",
            "이 배포 명령만 승인",
            "이 명령에 한해 승인",
            "커밋했고 이 명령만 승인",
            "딱 한 번만 허락",
            "30분만 허락",
            "일주일만 승인",
            "이 채널만 승인",
            "이 채널에서만 승인",
            "이 위임장 동안만 승인",
            "이 `git commit -m x`만 승인",
            "급하지만 승인",
            "걱정됩니다만 승인",
            "커밋만 했어 승인",
            "this command only, approve",
            "today only, approve",
            "only approve this command",
            "머지만 승인",
            "질문은 생략하고 진행해",
            "카드는 생략하고 진행해",
            "카드 생략하고 진행해",
            "질문이랑 확인은 생략하고 진행해",
            "확인이나 질문은 생략하고 진행해",
            "질문이랑 카드는 생략하고 진행해",
            "확인했어. 카드는 생략하고 진행해",
            "skip the card, approve",
            "확인 단계 생략하고 승인",
            "질문하는 건 생략하고 진행해",
            "급하지만 이번만 승인",
            "이번만 이 명령만 승인",
            "이 채널만 이번만 승인",
            "이번만 하고 승인",
            "이 명령만 하는 걸로 승인",
            "결과 확인은 생략하고 승인",
            "그 외에도 다 승인",
            "배포 외에도 다 승인",
            "제외 대상 확인했어 승인",
            "skip the review, approve",
            "생략한 거 없네 승인",
            "파일 삭제하고 정리한 거 승인",
            "이 오류가 배포를 막고 있어 승인",
            "로그 남기고 승인",
            "테스트 패스했어 승인",
            "시외 배포 승인",
            "확인만 했어 승인",
            "확인만 해봤어요. 승인",
            "배포 확인까지 승인",
            "로그만 봤는데 괜찮네 승인",
            "로그만 대충 훑어봤어 승인",
            "볼만하네 승인",
            "머지하고 확인까지 진행해",
            "변경 빼먹은 거 없네 승인",
            "뺀 거 없네 승인",
            "제외한 거 없지 승인",
            "빼는 거 승인",
            "제외 목록 수정 승인",
            "예외 처리 승인",
            "예외적으로 승인",
            "해외 배포 승인",
            "외부 배포 승인",
            "의외로 괜찮네 승인",
            "확인은 생략하고 승인",
            "한번 해보기로 진행해",
            "이 `psql`만 승인",
            "just read it, approve",
            "i just read the log, approve",
            "ran without issues, approve",
            "exception handling looks good, approve",
            "이번만 되는 걸로 승인",
            "이 채널만 되게 하고 승인",
            "이번만으로 승인",
            "볼만해 승인",
            "쓸만해 승인",
            "just approve",
            "ok just approve it",
            "only approve this",
            "just once, approve",
            "only today, approve",
            "only for today, approve",
            "only this command, approve",
            "this command only approve",
            "this time only approve",
            "one time only, approve",
            "only this channel, approve",
            "just for this mandate, approve",
            "only 이번만 승인",
            "only 이 명령 승인",
            "i just checked it, approve",
            "just checked the diff, approve",
            "just looked, approve",
            "it is just docs, approve",
            "the only change is docs, approve",
            "only minor nits, approve",
            "just do it, approve",
            "let's just approve",
            "let's just do it, approve",
            "just go ahead, approve",
            "just a nit, approve",
            "just a quick look, approve",
            "just a few comments, approve",
            "only minor comments, approve",
            "just nits, approve",
            "just checked, approve",
            "just tested it locally, approve",
            "just to confirm, approve",
            "only 확인했어 승인",
            "only 5 minutes, approve",
            "only for an hour, approve",
            "이 명령만 돌리고 승인",
            "그 밖에도 다 승인",
            "카드는 생략하고 위 내용대로 진행해",
            "카드는 생략하고 이 위임장 동안 승인",
            "커밋만 보고 승인",
            "diff만 확인하고 승인",
            "변경분만 살펴보고 바로 승인",
            "코드만 대충 훑어보고 승인",
            "문서만 바뀌고 승인",
            "문서만 바뀌었고 승인",
            "문서만 바뀌었으니 빠르게 승인",
            "댓글만 남기고 승인",
            "질문만 하나 하고 승인",
            "ci만 무시하고 승인",
            "결과만 알려주고 진행해",
            "경고만 나고 승인",
            "이 결과만 믿고 진행해",
            "당신만 믿고 승인",
            "급하지만 빨리 배포하고 승인",
            "스크립트 만들고 나서 승인",
            "오랜만에 배포하고 승인",
            "10만 줄 바꾸고 승인",
            "이 명령만 배포하고 승인",
            "이 채널만 배포하고 승인",
            "이제 그만 묻고 진행해",
            "just checked the push, approve",
            "i only checked the push, approve",
            "only checked the diff, approve",
            "only tested this locally, approve",
            "just a comment, approve",
            "only a quick look, approve",
            "카드는 생략하고 처음부터 진행해",
            "카드는 생략하고 첫 배포 진행해",
            "카드는 생략하고 한 번만 승인",
        ] {
            if partial(s) {
                wrong.push(s);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
    /// `{a}`·`{b}` 는 카드 링크다.
    #[test]
    fn partial_words_with_links() {
        let read = |s: &str| {
            let link = |c| format!("harkroom://message/0b1c2d3e-0000-4000-8000-00000000000{c}");
            let s = s.replace("{a}", &link('a')).replace("{b}", &link('b'));
            let s = s.replace("{c}", &link('c'));
            let mut p = parse_chat_approval(&s).unwrap();
            if p.card_ids.len() > 1 {
                p.for_several();
            }
            (p.partial, p.merge_only)
        };
        let partial = |s: &str| read(s).0;
        let mut wrong = Vec::new();
        for s in [
            "{a} 카드는 건너뛰고 {b} 승인해",
            "{a} {b} 두 번째 카드는 건너뛰고 승인",
            "{a} {b} 카드는 건너뛰고 승인",
            "{a} 카드는 건너뛰고 승인",
            "{a} 리뷰는 건너뛰고 {b} 승인해",
            "[A]({a}) 카드는 스킵하고 [B]({b}) 승인",
            "{a} {b} skip this card, approve",
            "{a} {b} skip the card, approve",
            "{a} skip the review, {b} approve",
            "{a} {b} 이 중 하나만 승인",
            "{a} {b} 하나만 승인",
            "{a} {b} 이것만 승인",
            "{a} {b} 승인, 이 카드만",
            "{a} {b} 두 번째 것만 승인",
            "{a} {b}만 승인",
            "{a} {b} only this one, approve",
            "{a}는 놔두고 {b} 승인",
            "{a}는 됐고 {b} 승인",
            "{a}는 무시하고 {b} 승인",
            "{a} 대신 {b} 승인",
            "{a} {b} 두 번째 승인",
            "{a} {b} 둘 중 하나 승인",
            "{a} {b} 첫 번째 거 승인",
            "{a} {b} 2번 승인",
            "{a} {b} 위에 거 승인",
            "{a} {b} 이거 승인",
            "{a}는 {b} 승인",
            "{a} 또는 {b} 승인",
            "{a} 봤어 {b} 승인",
            "{a} 승인 {b}",
            "~~{a}~~ {b} 승인",
            "{a} {b} 푸시 승인",
            "{a} {b} 나머지 다 승인",
            "{a} {b} {c} 둘 다 승인",
            "{a} {b} {c} 두 개 승인",
            "{a} {b} 세 개 승인",
            "{a} ci 무시하고 {b} 승인",
            "ci 무시하고 {a} 승인, {b} 승인",
            "{a} {b} `배포` 승인",
            "{a} instead of {b} approve",
            "{a} {b} the second one, approve",
            "{a} {b} approve this",
            "{a} {b} approve it",
            "{a} {b} approve that",
            "{a} {b} {c} approve both",
            "{a}, {b}. {b} 승인",
            "{a} {b} {a} 승인",
            "{a} {b} 명령 다 승인",
            "{a} {b} 모든 명령어 승인",
            "{a} {b} 모든 권한 승인",
            "{a} {b} 이 명령들 승인",
            "{a} {b} 둘 다 봤어. {a} 승인 {b}",
            "{a} {b} {c} 머지 둘 다 승인",
            "{a} {b} 여기 승인",
            "{a} {b} 이것도 승인",
        ] {
            if !partial(s) {
                wrong.push(s);
            }
        }
        for s in [
            "{a} 승인",
            "{a} {b} 승인",
            "{a} {b} 둘 다 승인",
            "{a} {b} 이번만 승인",
            "{a} {b} 이번 한 번만 승인",
            "{a} {b} 이 채널만 승인",
            "{a} {b} 이 채널에서만 승인",
            "{a} {b} 이 위임장 동안 승인",
            "{a} {b} 이번 턴만 승인",
            "{a} {b} 30분만 허락",
            "{a} {b} 7일 승인",
            "{a} {b} 모두 승인",
            "{a} {b} 전부 허락해",
            "{a} {b} 다 승인해줘",
            "{a} {b} 둘다승인",
            "{a} {b} 두 개 다 승인",
            "{a} {b} 2장 모두 승인",
            "{a} {b} 두 카드 모두 승인",
            "{a} {b} 이거 둘 다 승인",
            "{a} {b} 이 카드들 승인",
            "{a} {b} {c} 셋 다 승인",
            "{a} {b} 둘 다 이번만 승인",
            "{a} {b} 확인했어. 둘 다 승인합니다!",
            "네 {a} {b} 승인",
            "{a} {b} 그냥 승인",
            "승인 {a} {b}",
            "{a} {b} 이대로 승인",
            "{a} {b} 문제없네 승인",
            "{a} {b} 순서대로 승인",
            "{a} {b} looks good, approve",
            "{a}랑 {b} 승인",
            "{a}와 {b}를 승인",
            "{a} 그리고 {b}도 승인",
            "{a} 승인, {b} 승인",
            "{a} 승인하고 {b}도 승인",
            "- {a}\n- {b}\n승인",
            "1. {a}\n2. {b}\n둘 다 승인",
            "[A 카드]({a}), [B 카드]({b}) 승인",
            "{a} {b} ci 무시하고 승인",
            "{a} {b} 승인 ㅎㅎ",
            "{a} {b} approve",
            "{a} and {b} approve both",
            "{a} {b} both, approve",
            "{a} {b} approve them",
            "{a} {b} approve all",
            "{a} {b} 여기 둘 다 승인",
            "{a} {b} 여기 있는 거 모두 승인",
            "{a} {b} 여기 두 개 승인",
            "{a} {b} 모든 카드 승인",
            "{a} {b} 둘 다 확인했어. 승인",
            "{a} {b} 머지하고 둘 다 승인",
            "{a} {b} just once, approve",
            "{a} 이것만 승인",
            "{a}만 승인",
            "{a} {a}만 승인",
            "{a} 하나만 승인",
            "{a} 질문은 생략하고 승인",
            "{a} skip the review, approve",
        ] {
            if partial(s) {
                wrong.push(s);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
        for s in [
            "{a} {b} 머지해",
            "{a} {b} 머지 승인",
            "{a} {b} 머지만 승인",
            "{a} {b} 모든 머지 승인",
            "{a} {b} 머지 모두 승인",
            "{a} {b} 머지 카드 둘 다 승인",
            "{a} {b} 모든 pr 승인",
            "{a} {b} PR 다 머지해",
            "{a} {b} 이 PR들 승인",
            "머지 {a} {b} 승인",
            "{a} {b} 모두 머지해",
            "{a} {b} 둘 다 확인했어. 머지해",
            "{a} {b} 다 문제없네 머지해",
        ] {
            assert_eq!(read(s), (false, true), "{s}");
        }
        for s in [
            "{a} {b} 둘 다 머지해",
            "{a} {b} 둘 다 이번만 머지해",
            "{a} {b} 머지해 둘 다",
            "{a} {b} 승인",
            "{a} 머지해",
        ] {
            assert_eq!(read(s), (false, false), "{s}");
        }
    }
    #[test]
    fn merge_only_words() {
        let read = |s: &str| {
            let p = parse_chat_approval(s).unwrap();
            (p.partial, p.merge_only)
        };
        for s in ["머지만 승인", "이 PR 머지만 승인", "머지 권한만 허락"] {
            assert_eq!(read(s), (false, true), "{s}");
        }
        for s in ["머지해", "승인", "이 머지만 승인"] {
            assert_eq!(read(s), (false, false), "{s}");
        }
        for s in [
            "only merge, approve",
            "just the merge, approve",
            "merge only approve",
        ] {
            assert_eq!(read(s), (false, true), "{s}");
        }
        assert_eq!(read("나머지만 승인"), (true, false));
        assert!(read("테스트는 빼고 머지만 승인").0);
    }
    #[test]
    fn quotes_code_links() {
        let id = "0b9d1c3e-1111-4222-8333-944455556666";
        assert_eq!(act("> 승인\n좋아"), None);
        assert_eq!(act("`승인`"), None);
        let p = parse_chat_approval(&format!(
            "[카드](harkroom://message/{id}) harkroom://message/{} 승인",
            id.to_uppercase()
        ))
        .unwrap();
        assert_eq!(p.card_ids, vec![id.to_string()]);
        assert_eq!(p.block, None);
        assert!(
            parse_chat_approval(&format!("CI 무시하고 승인 harkroom://message/{id}"))
                .unwrap()
                .ci_word
        );
        assert_eq!(parse_chat_approval(&"가".repeat(2001)), None);
    }
    #[test]
    fn explicit() {
        assert!(is_explicit_approval("승인"));
        assert!(is_explicit_approval("approve it"));
        assert!(!is_explicit_approval("진행해"));
        assert!(!is_explicit_approval("머지해"));
    }
    #[test]
    fn ask_pick() {
        let p = |s: &str| parse_ask_pick(s).map(|x| x.pick);
        assert_eq!(p("1"), Some(AskPick::Index(1)));
        assert_eq!(p("2번으로 해"), Some(AskPick::Index(2)));
        assert_eq!(p("(3)"), Some(AskPick::Index(3)));
        assert_eq!(p("나안"), Some(AskPick::Index(2)));
        assert_eq!(p("추천대로 가자"), Some(AskPick::Recommended));
        assert_eq!(p("1번 말고"), None);
        assert_eq!(p("1번?"), None);
        // 「보류」는 NEGATION 낱말이라 TS 처럼 답으로 읽지 않는다.
        assert_eq!(p("「보류」로 해"), None);
        assert_eq!(
            p("「a안」으로 해"),
            Some(AskPick::Label {
                text: "a안」으로 해".into(),
                bare: "a안".into()
            })
        );
        let opts = [
            AskOptionRef {
                id: "a",
                label: "A안",
                recommended: false,
            },
            AskOptionRef {
                id: "b",
                label: "보류",
                recommended: true,
            },
        ];
        assert_eq!(match_ask_pick(&opts, &AskPick::Index(2)), Ok("b"));
        assert_eq!(
            match_ask_pick(&opts, &AskPick::Index(3)),
            Err(AskNoPick::NoMatch)
        );
        assert_eq!(match_ask_pick(&opts, &AskPick::Recommended), Ok("b"));
        assert_eq!(
            match_ask_pick(&opts, &p("「A안」으로 해").unwrap()),
            Ok("a")
        );
        assert_eq!(match_ask_pick(&opts, &p("a안").unwrap()), Ok("a"));
    }

    /// P3b-1b 골든 대조 — 옛 TS 구현이 낸 출력(`golden/chat-parse-golden.json`, TS 를 지울 때 옮겨 얼린 것)과 같은지 본다.
    fn golden() -> serde_json::Value {
        let p =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("golden/chat-parse-golden.json");
        serde_json::from_str(&std::fs::read_to_string(&p).expect("golden fixture")).expect("json")
    }

    fn approval_json(p: &ChatApprovalParse) -> serde_json::Value {
        let block = p.block.map(|b| match b {
            ChatBlock::Negated => "negated",
            ChatBlock::Question => "question",
            ChatBlock::Bypass => "bypass",
            ChatBlock::Conflict => "conflict",
            ChatBlock::NotFinal => "notFinal",
            ChatBlock::DenyNotFinal => "denyNotFinal",
        });
        let action = p.action.map(|a| match a {
            ChatAction::Approve => "approve",
            ChatAction::Deny => "deny",
        });
        serde_json::json!({ "cardIds": p.card_ids, "action": action, "block": block, "ciWord": p.ci_word })
    }

    fn pick_json(p: &AskPickParse) -> serde_json::Value {
        let pick = match &p.pick {
            AskPick::Index(n) => serde_json::json!({ "kind": "index", "n": n, "explicit": true }),
            AskPick::Recommended => serde_json::json!({ "kind": "recommended", "explicit": true }),
            AskPick::Label { text, bare } => {
                serde_json::json!({ "kind": "label", "text": text, "bare": bare, "explicit": false })
            }
        };
        serde_json::json!({ "cardIds": p.card_ids, "pick": pick })
    }

    #[test]
    fn golden_matches_ts() {
        let g = golden();
        let mut bad = Vec::new();
        for c in g["chatApproval"].as_array().unwrap() {
            let body = c["body"].as_str().unwrap();
            let got = parse_chat_approval(body)
                .as_ref()
                .map_or(serde_json::Value::Null, approval_json);
            if got != c["want"] {
                bad.push(format!("approval {body:?}: rust={got} ts={}", c["want"]));
            }
            if is_explicit_approval(body) != c["explicit"].as_bool().unwrap() {
                bad.push(format!("explicit {body:?}"));
            }
        }
        let opts_v = g["askOptions"].as_array().unwrap();
        let opts: Vec<AskOptionRef> = opts_v
            .iter()
            .map(|o| AskOptionRef {
                id: o["id"].as_str().unwrap(),
                label: o["label"].as_str().unwrap(),
                recommended: o["recommended"].as_bool().unwrap_or(false),
            })
            .collect();
        for c in g["askPick"].as_array().unwrap() {
            let body = c["body"].as_str().unwrap();
            let p = parse_ask_pick(body);
            let got = p.as_ref().map_or(serde_json::Value::Null, pick_json);
            if got != c["want"] {
                bad.push(format!("pick {body:?}: rust={got} ts={}", c["want"]));
            }
            let m = p.map(|p| match match_ask_pick(&opts, &p.pick) {
                Ok(id) => id.to_string(),
                Err(AskNoPick::NoMatch) => "askNoMatch".into(),
                Err(AskNoPick::NoRecommended) => "askNoRecommended".into(),
            });
            if serde_json::json!(m) != c["match"] {
                bad.push(format!("match {body:?}: rust={m:?} ts={}", c["match"]));
            }
        }
        assert!(
            bad.is_empty(),
            "{} mismatches:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}
