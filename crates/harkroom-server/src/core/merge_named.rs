//! 사람이 쓴 글이 이 PR 의 머지를 시켰나 — 글자만 본다(DB 를 읽지 않는다). [`super::merge_asked_judge`] 가 쓴다.
//!
//! - 인용·코드(울타리, 네 칸 들여쓰기, 백틱)를 걷고 문장으로 가른다. 인용 바로 아래에 `>` 없이 이어 쓴 줄은 막는 말로만 읽는다.
//! - 시킨 것은 문장 전체가 **저장소와 번호를 다 적은 PR** 과 머지하라는 말로만 이뤄지고([`ORDER`]), 같은 글의 다른 문장이 모두 조건이 될 수 없는
//!   말([`PLAIN`])일 때만이다. 「머지」처럼 명사로 끝나면 글 전체가 그 문장뿐이어야 한다.
//! - 막는 말은 넓게 읽는다: 머지를 말한 문장에 부정·미룸·물음 낱말([`NO`]·[`SOFT`])이 있으면 [`Said::Ban`] 이다. 잘못 막으면 카드 한 장이다.
//! - 머지를 말한 **짧은** 문장은 거꾸로 본다: 아는 꼴([`known`])이 아니면 막는 말이다. PR 까지만 하라는 말도 막는 말이다.
//! - 짧은 문장에 멈춤 낱말([`STOP_WORD`])이 있으면 머지를 말하지 않았어도 막는 말이다.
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
const ACK: &str = r"(?:확인(?:했어요?|했습니다|함)?|고마워요?|고맙습니다|감사(?:해요?|합니다)?|수고(?:했어요?|했습니다)?|알겠(?:어요?|습니다)|그래요?|ㅇ+|ㅋ+|ㅎ+|잘했어요?|좋아요?|오케이|네|응|ok|okay|thanks|thank\s+you|lgtm)";
static THANKS: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{LEAD}(?:{ACK}[\s,.!~]*)+$")));
/// 알려 달라는 말로 끝난 문장.
static TELLS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:알려|보고해|말해|공유해|설명해)\s?(?:줘요?|주세요|줄래)?[\s.!~。]*$"));

/// 머지를 말리지 않는 말 — 물음이나 멈춤을 말리는 말(「묻지 말고」·「멈추지 말고」)과 허락이 필요 없다는 말. 막는 말을 찾기 전에 걷는다.
static UNASK: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"(?:(?:머지|병합)(?:하기|할)?\s?(?:때|전에)(?:는|도)?\s*)?(?:(?:나한테|저한테|내게|제게)\s*)?(?:(?:다시|또)\s*)?(?:물어\s?보지|묻지|물어\s?볼\s?필요|멈추지|쉬지|기다리지|미루지|망설이지|걱정하지)(?:는|도|를)?\s*(?:말|마|않|없)\S*",
        r"(?:승인|허락|허가|확인|질문)(?:은|는|이|도|을)?\s*(?:받을\s*)?필요(?:는|도|가)?\s?없\S*",
        r"(?:승인|허락|허가|질문|중단|멈춤)\s?없이",
        r"(?:중단|중지|포기|취소)하지\s*(?:말|마|않)\S*|그만\s*(?:좀\s*)?(?:물어|묻)\S*|카드\S*\s*그만\s*(?:좀\s*)?띄\S*",
        r"(?:승인|허락)(?:을|은|도)?\s?(?:했어요?|했으니까?|했다|했습니다|할게요?|할\s?테니까?|해\s?줄(?:게요?|\s?테니까?)|함|합니다)(?:[\s,.!~]|$)",
        r"\bmerge\s+conflicts?\b|\b(?:no\s+need\s+to|without|don['’]?t|do\s+not)\s+(?:ask(?:ing)?|wait(?:ing)?|stop(?:ping)?)\b",
    ]
    .join("|"))
});

/// 머지 권한·카드·요청이 온다는 말 — 불평이지 막는 말이 아니다. 막는 말을 찾기 전에 걷는다.
static COMES: LazyLock<Regex> = LazyLock::new(|| {
    let often = r"(?:(?:아직도?|왜|또|자꾸|계속|이미|맨날|이렇게|많이|너무|안)\s+)*";
    let what = r"(?:권한|허락|승인|카드|요청|질문)(?:이|가|은|는|도|을|를)?";
    re(&format!(
        r"{often}(?:머지|병합|merge)(?:할\s?때(?:마다)?|하는데|하려면)?\s*{what}(?:\s*{what})*\s*{often}(?:안\s?보여(?:요|서)?|(?:좀\s*)?(?:그만|안)\s?(?:오|뜨|나오)게(?:\s?(?:해|하)\S*(?:\s?(?:줘요?|주세요))?)?|(?:오|뜨|나오|묻|물어보)(?:고\s?있\S*|네요?|는데\S*)|와(?:요|서)?|온다|옵니다|나와(?:요|서)?|나온다|떠(?:요|서)?|뜬다|물어본다|묻는다|(?:왔|떴|나왔)(?:어요?|다|네요?|는데|습니다|음))(?:[\s,.!?~]|$)"
    ))
});

/// 짧은 문장에 있으면 통째로 멈추라는 말로 보는 낱말.
static STOP_WORD: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"멈[춰추출춤]|중단|중지|정지|취소|철회|보류|스톱|스탑|대기|관[둬두]|그만(?:[^큼]|$)|(?:^|[\s,])접(?:자|어|는다|을게|고)",
        r"(?:하|손\s?대|건드리|만지|이어\s?가)지\s*(?:는|도|좀)?\s*(?:마|말)|손\s?떼|필요\s?(?:는|도|가)?\s*없|안\s?(?:하기로|할래|해도)|놔\s?[둬두]|냅둬|내버려",
        r"\b(?:stop|pause|abort|halt|cancel|hold|quit|never\s?mind|don['’]?t|do\s+not|no\s+more|enough|drop\s+it)\b",
    ]
    .join("|"))
});
/// [`STOP_WORD`] 를 찾기 전에 걷는 것 — 화면·기능 낱말과, 멈춰 있다는 말과, 필요 없는 것을 치우라는 말.
static STOP_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:취소|중단|중지|정지|멈춤|멈추기|대기|보류|stop|cancel|pause)\s?(?:버튼|줄|표시|화면|목록|아이콘|메뉴|기능|시간|로직|코드|문구|이벤트|api)|멈춰\s?(?:있|버)\S*|필요\s?없는\s+(?:\S+\s+)?\S+\s+(?:(?:좀|다|모두|전부)\s+)*(?:지워|지우|삭제|없애|제거|정리|걷어)\S*",
    )
});
/// 새로 시킨 일로 세지 않는 낱말 — 거절과 미룸([`STOP_WORD`] 에 더해).
static REFUSE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"됐(?:어|다|고|네)|멈췄|싫|안\s?(?:할|해|하)|나중|다음에|내일|이따|버튼\S*\s*(?:눌|누르)|지\s*(?:는|도)?\s*마(?:세|라|요|[\s.!~]|$)|\b(?:no|nope|later|tomorrow|not\s+now)\b",
    )
});
/// 머지를 적은 구절을 걷고 남은 말에서만 더 막는 말로 보는 낱말 — 카드나 요청에 답하는 말이다.
static REPLY_NO: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"기다[려리]|거절|거부|반려|잠깐|잠시|지\s*(?:는|도)?\s*(?:않(?:을|겠|기|는다)|못)|안\s?(?:누를|누른|눌러(?:[\s.!~]|$)|받을|줄)|못\s?(?:누르|누를|하겠)|아직(?:이|은|[\s.!~]*$)|무시|(?:내가|제가|직접)\s+(?:\S+\s+)?(?:할|볼|누를|처리할)(?:게|래|께)|\bwait\b",
    )
});
/// 카드나 요청이 그만 오게 해 달라는 말.
static FEWER: LazyLock<Regex> = LazyLock::new(|| {
    re(r"그만\s*(?:좀\s*)?(?:오|뜨|나오|보내|띄)\S*|(?:안|그만)\s?(?:오|뜨|나오)게\S*")
});
static CONFLICT: LazyLock<Regex> = LazyLock::new(|| re(r"\bmerge\s+conflicts?\b"));
/// 짧은 물음이어도 부탁이라 물음으로 보지 않는 꼴.
static BEGS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:줄래|줄\s?수|주실|주겠|줘)\S*\s*[?？]+\s*$"));

/// PR 까지만 하라는 말 — 머지를 적지 않아도 막는 말이다.
static PR_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    re(&[
        r"(?:^|[^a-z])(?:pr|draft|push|commit|풀\s?리퀘\S{0,3}|피알|드래프트|초안|브랜치|커밋|푸시)\s?(?:(?:올리|만들|열|하)기|생성|작성|오픈)?(?:까지만|만(?:[\s.!~]*$|\s*(?:올|만들|열|작성|생성|해|하|부탁)))",
        r"올리기만|올리는\s?것만|\bpr\s+only\b|\b(?:only|just)\s+(?:open|create|push|raise|make)\b",
    ]
    .join("|"))
});

/// 머지를 말한 짧은 문장 가운데 막는 말이 아닌 꼴. 부르는 말과 PR 표기를 걷은 문장 전체에 맞춘다.
static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
    let m = r"(?:(?:squash|스쿼시)\s*)?(?:머지|병합|merge)";
    let lead = r"(?:(?:그럼|그러면|이제|지금|바로|좋아|오케이|ok|okay|네|응|그냥|빨리|얼른|꼭|다시|계속|일단|먼저|미리|직접|순서대로|차례대로|하나씩|한\s?번에|이번\s?한\s?번(?:만)?|둘\s?다|다|모두|전부|까지|부터|하고|이랑|랑|와|과|및|를|을|은|는|도|만|(?:이|그|저|해당|남은|나머지|앞|열린)?\s?(?:pr|거|것)(?:들)?(?:을|를|은|는|도|만|부터|까지)?|(?:이|그|해당)\s?(?:스레드|작업|채널)(?:의|에\s?있는)?|(?:\d+|두|세|네)\s?개(?:를|는|도)?),?\s+)*";
    let when = r"(?:(?:(?:ci|체크|검사|빌드|테스트)\S{0,2}\s*(?:(?:다|전부|모두)\s*)?(?:초록(?:불)?(?:이|\s?되)?|녹색이|통과(?:하|되)|성공하|끝나)|(?:(?:security|보안|qa|designer|디자인|검토|리뷰|review)\S?\s*){1,2}(?:(?:ok|오케이|통과)\S?\s*(?:나오|나|받으|되|하|이|뜨)?|끝나)|(?:문제|이상)\s?없으|(?:다\s*)?(?:끝나|되))면,?\s+|(?:(?:pr|충돌|코드|conflict)\S?\s+)?(?:(?:구현|수정|작업|진행|마무리|완료|커밋|푸시|반영|해결|rebase|리베이스)(?:하고|해서|한\s?(?:뒤|다음|후)에?)|올리고|올려서|고치고|고쳐서|만들고|만들어서|끝내고|풀고)\s+)?";
    let done = r"(?:(?:진행|완료)?\s*(?:해(?:\s?(?:줘요?|주세요|주십시오|라|요|버려|놔|도\s?(?:돼요?|됨|됩니다|좋아요?|괜찮아요?)))?|하자|하기|하세요|하십시오|합시다|부탁\S{0,4}|가자|고고|ㄱ+|가능(?:해요?|합니다)?)|진행|끝내\s?(?:줘요?|주세요|자)?)";
    let fast = r"(?:(?:좀|바로|빨리|지금|다|계속|그냥|꼭|먼저)\s*)*";
    let act =
        r"(?:알려|보고|말해|배포|다음|이어|진행|계속|반영|판올림|정리|지켜|기다려|확인|닫|켜)";
    re(&[
        // 머지하라는 말(PR 번호가 없어도) · 명사뿐인 말
        format!(r"^{lead}{when}{lead}{m}(?:(?:를|을|는|은|도|까지|까지도|부터|만)?\s*{fast}{done})?$"),
        // 머지하고·머지되면 이어서 할 일
        format!(r"^{lead}{when}{lead}{m}(?:가|는|까지|도)?\s*(?:(?:다|완료|끝)\s*)?(?:(?:되|하|나)(?:면|고(?:\s?나서)?)|[된한난]\s?(?:뒤|다음|후)에?|될\s?때까지|[후뒤]에?),?\s+(?:\S+\s+){{0,2}}{act}\S*(?:\s?(?:줘요?|주세요|해))?$"),
        // 이미 된 일
        format!(r"^(?:\S+\s+){{0,4}}{m}(?:가|까지|도)?\s*(?:다\s*)?(?:함|됨|완료|끝|(?:했|됐)(?:어요?|다|네요?|음|는데|습니다)|된\s?(?:거|것|듯)\S{{0,4}}(?:\s?같\S*)?)$"),
        // 상황을 묻거나 보여 달라는 말
        format!(r"^(?:\S+\s+){{0,3}}{m}\s*(?:(?:진행|현황|상황|상태|여부|결과|기록|순서|계획|목록|권한|카드|요청|충돌|status)\S?\s*)+(?:\S+\s+)?(?:알려|봐|보여|정리해|확인해|설명해|공유해|말해)\s?(?:줘요?|주세요)?$"),
        // 허락을 주는 말([`UNASK`] 가 뒤를 걷어 낱말만 남은 것도)
        format!(r"^{m}\s*(?:카드|요청|권한)$"),
        format!(r"^(?:\S+\s+){{0,2}}{m}\s*(?:권한|허락|승인)\S?\s*(?:미리\s*)?(?:(?:했|줬|켰)(?:어요?|다|음|으니까?|습니다)|(?:할|줄|해\s?줄)(?:게요?|\s?테니까?))(?:\s+(?:(?:그냥|바로|계속)\s+)?(?:진행|머지|해)\S*)?$"),
        r"^(?:(?:please|just|ok|okay|now|then|go\s+ahead\s+and|you\s+(?:can|may)|feel\s+free\s+to|let['’]?s),?\s+)*merge(?:\s+(?:it|this|that|them|all|both|(?:the\s+)?prs?|now|please|(?:when|once)\s+(?:ci\s+is\s+)?green|and\s+(?:deploy|report|tell\s+me|let\s+me\s+know)))*$".into(),
        r"^(?:(?:it|this|is|was|it['’]s|already)\s+)*merged(?:\s+(?:it|already))*$".into(),
    ]
    .join("|"))
});
/// 물음과 [`KNOWN`] 이어도 막는 말로 보는 낱말 — 머지를 미루거나 걱정하는 말.
static DELAY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"전에|직전|까지만|내일|모레|주말|요일|다음\s?주|다음에\s*[?？]|위험|큰일|곤란|\b(?:before|tomorrow|until|unless)\b",
    )
});
static NAMES: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"<@[0-9a-f-]+>[,:]?|(?:^|\s)@[\w.-]+[,:]?|\[[^\]]*\]\([^()\s]+\)|\(?(?:https?://)?(?:www\.)?github\.com/[\w.-]+/[\w.-]+/pull/\d+[^\s,()]*\)?|[\w./-]*#\d+|\u{fffc}",
    )
});
/// 다른 PR 만 머지하라는 말을 가리는 꼴.
static JUST: LazyLock<Regex> = LazyLock::new(|| re(r"(?:#|/pull/)\d+\)?만(?:\s|$)"));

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
        r"^(?:(?:<@[0-9a-f-]+>|@[\w.-]+)[,:]?\s+)?(?:아니(?:다|야|요)?|아|잠깐만?|음)?[\s,.]*(?:(?:그거|그건|이거|이건|아직|일단|지금|이제|당장|다|전부|모두|작업|그냥)\s*)*(?:하지\s?(?:마|말)\S*|취소\S*|멈춰\S*|중단\S*|보류\S*|기다려\S*|스톱|그만(?:해|하자|둬|두자|하세요)?|중지\S*|안\s?(?:돼|된다|됩니다)요?|관둬|아니(?:요|야|오)?|no(?:pe)?|(?:please\s+)?(?:stop|wait|hold\s+(?:on|off)|cancel(?:\s+(?:that|it))?|never\s?mind|do\s+not|don['’]?t))(?:\s?(?:줘|주세요|봐|해))?[\s.!~。]*$",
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

/// 부르는 말과 PR 표기를 걷은 문장. 칸은 하나로 줄인다.
fn bare(s: &str) -> String {
    let s = NAMES.replace_all(s, " ");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.trim_start_matches(['-', '*', '•', ',', ' ']).to_owned()
}

/// 짧은 문장인가 — 한글이 없으면 글자가 더 드니 두 배까지 본다.
fn short(bare: &str) -> bool {
    let hangul = bare.chars().any(|c| ('가'..='힣').contains(&c));
    bare.chars().count() <= if hangul { 25 } else { 50 }
}

/// 머지를 말한 짧은 문장이 막는 말이 아닌 아는 꼴인가.
fn known(bare: &str) -> bool {
    if DELAY.is_match(bare) {
        return false;
    }
    if bare.ends_with(['?', '？']) {
        return !BEGS.is_match(bare);
    }
    KNOWN.is_match(bare.trim_end_matches(['.', '!', '~', '。', '！', ',', ' ']))
}

/// 짧은 문장이 통째로 멈추라고 하나.
fn halts(s: &str) -> bool {
    let b = bare(s);
    short(&b)
        && (!b.ends_with(['?', '？']) || BEGS.is_match(&b))
        && STOP_WORD.is_match(&STOP_NAME.replace_all(&b, " "))
}

/// 머지를 적은 구절을 걷고 남은 말이 거절·멈춤·미룸인가.
fn turns_down(rest: &str) -> bool {
    let s = FEWER.replace_all(rest, " ");
    let s = STOP_NAME.replace_all(&s, " ");
    if NO.is_match(&s) || REPLY_NO.is_match(&s) {
        return true;
    }
    let asks = s.trim_end().ends_with(['?', '？']) && !BEGS.is_match(&s);
    !asks && (STOP_WORD.is_match(&s) || REFUSE.is_match(&s))
}

/// 머지를 말하고 그것을 막는 낱말이 있거나, 짧은데 아는 꼴이 아닌가. PR 까지만 하라는 말도 막는 말이다.
fn bans(s: &str) -> bool {
    if PR_ONLY.is_match(s) && !s.ends_with(['?', '？']) {
        return true;
    }
    let told = MERGE.is_match(&CONFLICT.replace_all(s, " "));
    let s = UNASK.replace_all(s, " ");
    let s = COMES.replace_all(&s, " ");
    if !(MERGE.is_match(&s) || JOIN.is_match(&s)) {
        // 걷은 구절에만 머지가 있었다 — 남은 말은 그 카드나 요청에 답하는 말이다.
        return told && turns_down(&s);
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
    if SOFT.is_match(&left) {
        return true;
    }
    let b = bare(&s);
    MERGE.is_match(&s) && short(&b) && !known(&b)
}

/// 머지를 말하지 않은 문장이 앞에서 시킨 것을 무르나 — 통째로 무르면 `Ban`, 조건을 달거나 말을 바꾸면 `Doubt`.
fn back(s: &str) -> Option<Said> {
    let s = UNASK.replace_all(s, " ");
    if STOP.is_match(s.trim()) || halts(&s) {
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

/// 멈춤이나 거절을 말하나 — 길이는 보지 않는다.
fn refuses(s: &str) -> bool {
    let s = UNASK.replace_all(s, " ");
    REFUSE.is_match(&s) || STOP_WORD.is_match(&STOP_NAME.replace_all(&s, " "))
}

/// 일을 시킨 글이 정말 새로 시키나 — 묻기만 하거나, 알려 달라거나, 대꾸만 하거나, 무르는 말뿐이면 아니다.
pub fn gives_work(body: &str) -> bool {
    sentences(body).iter().any(|s| {
        let t = s.text.as_str();
        !s.loose
            && !t.ends_with(['?', '？'])
            && !THANKS.is_match(t)
            && !TELLS.is_match(t)
            && back(&STOP_NAME.replace_all(t, " ")).is_none()
            && !bans(t)
            && !refuses(t)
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
        let others = !pr.ours(t);
        if others && MERGE.is_match(t) && JUST.is_match(t) && !DONE.is_match(t) {
            return Some(Said::Ban);
        }
        if order(s) {
            if pr.target.is_match(t) {
                got = got.or(Some(Said::Order));
            }
            continue;
        }
        if bans(t) && !(others && ELSEWHERE.is_match(t)) {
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
            STOP.is_match(t.trim()) || NO.is_match(&t) || SOFT.is_match(&t) || refuses(&t)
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
        ] {
            assert_eq!(said(t, "o/r", 12), None, "{t}");
        }
        for t in [
            "o/r#12 머지할까?",
            "o/r#12 머지해도 돼",
            "CI 초록이면 o/r#12 머지해",
            "o/r#12 머지됐어",
            "o/r#12 머지 권한 카드 봐줘",
            "o/r#12 머지해\no/r#12 머지할까?",
            "o/r#12 머지 진행 상황 알려줘",
            "o/r#12 merge status 알려줘",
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
            "o/r#12 리뷰하고 o/r#13 머지해",
            "merge o/r#12 after the review",
            "revert the merge of o/r#12",
            "o/r#12 머지해라고 한 적 없어",
            "PR만 올려",
            "@bot PR까지만 해",
            "o/r#12 PR까지만",
            "just open a PR",
            "머지 없이 PR만 올려",
            "머지 직전까지만 해",
            "머지만 남겨둬",
            "머지 전에 보여줘",
            "머지 전에 보여줄래?",
            "머지는 내 확인 후에",
            "머지는 리뷰 끝나면",
            "머지는 내일",
            "머지는 다음에",
            "머지는 카드로",
            "머지 ㄴㄴ",
            "머지 불가",
            "머지 허락 거둘게",
            "머지 대상 아님",
            "머지는 승인해줄 때까지 대기해",
            "머지하면 위험해",
            "머지는 됐어",
            "머지 권한 거뒀어",
            "merge when I say so",
            "머지했다간 큰일나",
            "merge tomorrow",
            "show me before you merge",
            "o/r#13만 머지해",
            "o/r#12 봐줘\n다른 건 머지해",
            "묻지 말고 머지 직전까지만 해",
            "아직도 머지 권한 요청 오고 있어 머지하지 마",
            "머지 카드 떴는데 하지 마",
            "머지 권한 요청 왔는데 하지 마",
            "머지 카드 왔는데 멈춰",
            "머지 카드 떴어, 그만해",
            "머지 카드 떴는데 취소해",
            "머지 권한 요청 오는데 이 PR은 보류",
            "머지 카드 떴는데 누르지 않을게",
            "머지 권한 요청 왔는데 기다려",
            "머지 카드 떴는데 안 누를래",
            "머지 카드 떴는데 거절할게",
            "머지 카드 떴는데 나중에 할게",
            "머지 카드 떴는데 잠깐만",
            "머지 카드 떴는데 필요 없어",
            "머지 카드 떴는데 멈춰줄래?",
            "머지 카드 떴는데 못 누르겠어",
            "머지 권한 요청 왔는데 아직이야",
            "머지 카드 왔는데 내가 할게",
            "머지 카드 떴는데 내가 직접 할게",
            "머지 카드 떴는데 내일 하자",
            "머지 카드 왔는데 무시해",
            "@bot 아직도 머지 권한 요청이 계속 오고 있는데 이 작업은 이제 더 진행하지 말고 그대로 둬",
            "머지 전에 물어보지 말고 그냥 보류해",
            "머지는 이 스레드 PR 다 끝나면",
            "security OK 안 나오면 머지 안 해",
            "이 스레드 PR은 머지 전에 보여줘",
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
            "아직도 머지 권한 요청 오고 있어",
            "왜 머지 권한 요청이 계속 와",
            "머지할 때마다 카드가 또 떠",
            "아직도 머지 권한 요청이 계속 오고 있는데 왜 그런지 확인해줘",
            "머지 허락 카드가 안 보여서 그냥 직접 머지함",
            "빨리 머지하자",
            "@bot 머지까지 해줘",
            "머지해도 돼",
            "#12 머지해",
            "#12만 머지해",
            "CI 초록이면 머지해",
            "문제없으면 머지하자",
            "충돌 풀고 머지해줘",
            "머지하고 배포해줘",
            "머지되면 알려줘",
            "머지 상황 알려줘",
            "머지 언제 돼?",
            "3410 머지됐어",
            "머지 권한 줄게",
            "이 PR만 머지해",
            "머지 카드 승인했어",
            "계속 진행하고 머지까지 끝내줘",
            "squash merge해",
            "merge it now",
            "go ahead and merge",
            "merged already",
            "이 PR 봐줘",
            "이 스레드 PR 다 머지해",
            "PR 3개 다 머지해줘",
            "security OK 나오면 머지해",
            "검토 끝나면 머지해",
            "보안 검토 통과하면 머지해줘",
            "머지 권한 요청 좀 그만 오게 해줘",
            "아직도 머지 권한 요청 오고 있어 그만 뜨게 해줘",
            "머지 카드 떴는데 승인했어",
            "머지 카드 떴는데 이거 뭐야?",
            "머지 카드 왔는데 확인해줘",
            "머지 카드 떴는데 내가 눌렀어",
            "머지 카드 떴는데 안 눌러져",
            "머지 권한 요청 오는데 이 작업 아직 안 끝났어?",
            "merge conflict 풀고 다른 파일은 건드리지 마",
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
            ("다른 일은 하지 마", Some(Said::Ban)),
            ("이 작업 멈춰", Some(Said::Ban)),
            ("진행하지 마", Some(Said::Ban)),
            ("진행 중단", Some(Said::Ban)),
            ("멈추세요", Some(Said::Ban)),
            ("멈추고 상황 알려줘", Some(Said::Ban)),
            ("@bot, 멈춰", Some(Said::Ban)),
            ("잠깐 멈춰줄래?", Some(Said::Ban)),
            ("더 하지 마", Some(Said::Ban)),
            ("stop it", Some(Said::Ban)),
            ("stop working", Some(Said::Ban)),
            ("이 작업은 안 하기로 했어", Some(Said::Ban)),
            ("중단하지 말고 계속해", None),
            ("권한 좀 그만 물어봐", None),
            ("취소 버튼 색을 바꿔줘", Some(Said::Doubt)),
            ("왜 멈췄어?", None),
            ("취소 기능 넣어줘", Some(Said::Doubt)),
            ("대기 시간 줄여줘", None),
            ("필요 없는 코드 지워줘", None),
            ("필요 없는 기능이야", Some(Said::Ban)),
            ("취소 처리해줘", Some(Said::Ban)),
            ("대기 상태로 둬", Some(Said::Ban)),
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
            ("@bot 됐어 그만", false),
            ("@bot 그만 좀 해", false),
            ("@bot 그 일 그만해", false),
            ("@bot 손대지 마", false),
            ("@bot 접자", false),
            ("@bot 필요 없어", false),
            ("@bot 이 작업은 안 하기로 했어", false),
            ("@bot 대기", false),
            ("@bot 멈췄어", false),
            ("@bot pause", false),
            ("@bot abort", false),
            ("@bot 나중에 하자", false),
            ("@bot ㅇㅇ", false),
            ("@bot 묻지 말고 진행해", true),
            ("@bot 로그인 화면을 고쳐줘", true),
            ("@bot 취소 기능 넣어줘", true),
            ("@bot 대기 시간 줄여줘", true),
            ("@bot 필요 없는 코드 지워줘", true),
            ("@bot 취소 버튼 눌러줘", false),
            ("@bot 취소 기능 넣지 마", false),
            ("@bot 필요 없는 코드 지우지 마", false),
            ("@bot 머지 카드 떴는데 하지 마", false),
        ] {
            assert_eq!(gives_work(t), want, "{t}");
        }
        let pr = Pr::new("o/r", 12).unwrap();
        for (q, a, want) in [
            ("o/r#12 머지할까요?", "하지 않기", true),
            ("머지할까?", "아니요", true),
            ("머지할까?", "나중에", true),
            ("머지할까?", "머지하기", false),
            ("머지할까?", "이번엔 안 할래", true),
            ("o/r#13 머지할까?", "하지 않기", false),
            ("기본값을 바꿀까? 머지는 됐다.", "바꾸지 않기", false),
        ] {
            assert_eq!(declines(q, a, &pr), want, "{q} {a}");
        }
    }
}
