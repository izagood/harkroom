//! 스레드에 싣는 오류 문장에서 주소(URL·호스트·IP)·메일·조직 id·키 이름 뒤의 값을 가린다. 비밀·토큰 꼴은 [`crate::secret_mask`] 몫이고
//! [`crate::turn_notice`] 가 둘을 함께 건다. 오류 문장 전용이다.
//!
//! 원인을 찾는 데 쓰는 말은 남긴다: 모델 이름(`us.anthropic.claude-…-v1:0`)·HTTP 상태·오류 코드·요청 칸 경로
//! (`messages.0.content`)·설정 파일 이름. 가르기 애매하면 가린다.
//!
//! 자르기 **전에** 건다.
use std::borrow::Cow;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::turn_notice::MASK;

pub const ADDR_MASK: &str = "(주소 가림)";
pub const MAIL_MASK: &str = "(메일 가림)";
pub const ID_MASK: &str = "(id 가림)";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("error_mask 규칙")
}

// JSON 안의 `https:\/\/…` 꼴도 받는다.
static URL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?:[A-Za-z][A-Za-z0-9+.-]*)?:(?:\\?/){2}[^\s"'`<>]+"#));
/// 공통 표의 `url-cred` 와 같은 자리.
static URL_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(:(?:\\?/){2})[^\s:/@]{1,64}:[^\s]{1,256}@"));
/// 키 이름(1) · 구분 기호(2) · 값(3: 이미 가린 값, 4~8: `\"…\"`·`"…"`·`'…'`·`` `…` ``·맨 값).
static KEYED: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)(api[-_ ]?(?:key|키)s?",
        r"|(?:access|secret|private|auth|subscription|client|signing|encryption|master|account|license|shared)[-_ ]?key",
        r"|(?:access|auth|refresh|id|session|security|bearer|api|client)[-_ ]?token|token",
        r"|secret|passw(?:or)?d|passphrase|authorization|credentials?|[?&]key)",
        r"(?:[-_]?[0-9]+)?(?:\s+(?:provided|given|used|supplied))?",
        r#"\\?["'`]?\s*(=>|[:=])\s*(?:\\?["'`]?(?:(?:bearer|basic|token|apikey|digest)\s+)?(\(가림\)[^\s"'`<>,;&]*)"#,
        r#"|(?:(?:bearer|basic|token|apikey|digest)\s+)?(?:\\"((?:[^"\\]|\\[^"])+)|[bu]?"((?:[^"\\]|\\(?s:.))+)|[bu]?'([^'\n]+)|`([^`\n]+)|([^\s"'`<>,;&]+)))"#,
    ))
});
static MAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"[\w.+%-]+(?:@|%40)((?:[\w-]+\.)*[^\W\d_][\w-]*)"));
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i-u:\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b)")
});
static PREFIXED_ID: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?-u:\b)(?:org|proj|team|tenant|acct|account|wrkspc|workspace|user|usr|cus)[-_]([A-Za-z0-9_-]{4,})",
    )
});
/// `organization: x`·`"org_id":"x"`·`project=x`.
static NAMED_ID: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)((?-u:\b)(?:organi[sz]ation|org|tenant|workspace|project|account|subscription|team)(?:[ _-]?(?:id|name|uuid))?\\?["']?\s*[:=]\s*\\?["']?)([^\s"'\\,;(){}\[\]]+)"#,
    )
});
/// `in organization acme-corp`·`project 'acme'` — 뒤 낱말이 문장이면 두고 이름 꼴이면 가린다.
static SPOKEN_ID: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)((?-u:\b)(?:organi[sz]ation|org|tenant|workspace|project|account|subscription|team)(?:[ _-]?(?:id|name|uuid))?\s+)(?:(["'`])([^"'`\n]+)["'`]|([A-Za-z0-9][A-Za-z0-9_-]{3,}))"#,
    )
});
static PATH_ID: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)((?-u:\b)(?:organizations|orgs|projects|workspaces|accounts|tenants|teams|subscriptions)/)([^\s"'`/,;(){}\[\]]+)"#,
    )
});
/// 클라우드 계정 번호(열두 자리).
static ACCOUNT_NO: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u:\b)[0-9]{12}(?-u:\b)"));
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}|(?-u:\b)ip(?:-[0-9]{1,3}){4}(?-u:\b))(?::[0-9]{1,5})?(?:/[^\s"'`<>,;)]*)?"#,
    )
});
static COLONS: LazyLock<Regex> =
    LazyLock::new(|| re(r"[0-9A-Za-z_.%]*:[0-9A-Za-z_.%]*:[0-9A-Za-z_.%:]*"));
/// 이름만 있는 호스트 — 앞말이 호스트라고 말할 때.
static NAMED_HOST: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"((?-u:\b)(?:(?i:resolve host|(?:host(?:name)?|endpoint|base[_-]?url))\\?["']?\s*[:=]\s*\\?["']?|(?:ENOTFOUND|EAI_AGAIN)\s+|(?:ECONNREFUSED|ECONNRESET|ETIMEDOUT|EHOSTUNREACH|ENETUNREACH)\s+))([A-Za-z0-9_][^\s"'\\,;(){}\[\]]*)"#,
    )
});
static DOTTED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"((?:[A-Za-z0-9_][A-Za-z0-9_-]*\.)+)([A-Za-z][A-Za-z0-9_-]+)(?:\.[0-9]+)*(:[0-9]{1,5}(?-u:\b))?(/[^\s"'`<>,;)]*)?"#,
    )
});
/// ASCII 가 아닌 글자가 든 도메인. 한국어 조사가 바로 붙어도 끝 이름까지만 본다.
static INTL_HOST: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?:[\p{L}\p{N}_][\p{L}\p{M}\p{N}_-]*\.)+",
        r"(?:(한국(?:어|인)|(?:한국|닷컴|닷넷|삼성|中国|中國|公司|网络|香港|台湾|台灣|みんな|рф)",
        r"|(?:com|net|org|kr|io|ai|dev|app|cloud|co|jp|cn|local|internal|corp|lan|example)(?-u:\b))",
        r#"(?::[0-9]{1,5}(?-u:\b))?|[\p{L}][\p{L}\p{M}\p{N}-]*:(?:[0-9]{4,5}|80|443)(?-u:\b))(?:/[^\s"'`<>,;)]*)?"#,
    ))
});
/// 접속을 말하는 앞말 뒤의 점 있는 이름 — 끝이 파일 꼬리와 같아도 호스트다.
static CONNECT_HOST: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"((?-u:\b)(?i:lookup|getaddrinfo|connect(?:ing|ion)? to|dial(?: tcp)?|proxy)\s+)((?:[A-Za-z0-9_][A-Za-z0-9_-]*\.)+[A-Za-z][A-Za-z0-9-]+(?::[0-9]{1,5}(?-u:\b))?(?:/[^\s"'`<>,;)]*)?)"#,
    )
});
/// `gateway:8443` — 네 자리 넘는 포트나 80·443.
static HOST_PORT: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(\.)?(?-u:\b)([A-Za-z][A-Za-z0-9-]*):(?:[0-9]{4,5}|80|443)(?-u:\b)(?:/[^\s"'`<>,;)]*)?"#)
});
static MODEL_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:claude|gpt|o[0-9]|codex|gemini|gemma|llama|qwen|mistral|mixtral|ministral|nova|titan|command|deepseek|kimi|glm|grok|minimax|phi|opus|sonnet|haiku|fable)[A-Za-z0-9_-]*[0-9]",
    )
});
/// `제공자.모델` 이름의 제공자(앞에 지역이 붙을 수 있다)와 모델 계열.
static VENDOR: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:(?:us|eu|apac|global|jp|au|ca|us-gov)\.)?(?:anthropic|amazon|meta|mistral|cohere|ai21|deepseek|qwen|openai|moonshot(?:ai)?|minimax|google|nvidia|writer|zai)$",
    )
});
static VENDOR_MODEL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:[vr][0-9]|(?:claude|gpt|codex|gemini|gemma|llama|qwen|mistral|mixtral|ministral|magistral|devstral|pixtral|voxtral|nova|titan|command|embed|rerank|jamba|deepseek|kimi|glm|minimax|nemotron|palmyra)[0-9-])",
    )
});
/// 요청 칸 경로의 첫 낱말 — 뒤에 순번(`.0.`)이 있을 때만 칸 경로로 본다.
const FIELD_HEADS: [&str; 7] = [
    "messages", "tools", "input", "system", "content", "body", "choices",
];
/// 최상위 도메인이 아닌 파일 꼬리만 둔다.
const FILE_EXTS: [&str; 15] = [
    "json", "jsonl", "toml", "yaml", "yml", "js", "mjs", "cjs", "ts", "tsx", "txt", "log", "lock",
    "exe", "conf",
];
/// 줄 번호가 흔히 붙는 소스 파일 꼬리.
const SOURCE_EXTS: [&str; 5] = ["js", "mjs", "cjs", "ts", "tsx"];
/// 키 이름 뒤에 와도 값이 아닌 말.
const NOT_KEY_VALUES: [&str; 18] = [
    "null",
    "none",
    "true",
    "false",
    "undefined",
    "missing",
    "required",
    "invalid",
    "incorrect",
    "empty",
    "expired",
    "failed",
    "denied",
    "field",
    "header",
    "must",
    "not",
    "is",
];
/// `org-level` 처럼 id 가 아닌 말의 첫 낱말.
const ORG_WORDS: [&str; 44] = [
    "level",
    "wide",
    "owned",
    "owner",
    "owners",
    "specific",
    "based",
    "managed",
    "management",
    "admin",
    "admins",
    "scoped",
    "scope",
    "policy",
    "policies",
    "setting",
    "settings",
    "member",
    "members",
    "membership",
    "name",
    "role",
    "roles",
    "permission",
    "permissions",
    "limit",
    "limits",
    "quota",
    "plan",
    "billing",
    "token",
    "tokens",
    "disabled",
    "enabled",
    "restricted",
    "verified",
    "verification",
    "access",
    "account",
    "default",
    "unknown",
    "invalid",
    "missing",
    "not",
];
/// 이보다 긴 콜론 낱말은 주소를 찾지 않고 통째로 가린다(IPv6 표기는 길어야 45자).
const COLON_WORD_MAX: usize = 256;
/// `limit:20000` 처럼 수가 포트가 아닌 앞말.
const NOT_HOSTS: [&str; 16] = [
    "limit",
    "tokens",
    "used",
    "remaining",
    "line",
    "code",
    "status",
    "error",
    "count",
    "size",
    "max",
    "min",
    "total",
    "requested",
    "pid",
    "ms",
];

/// 문장 부호로 끝난 URL 은 그 부호를 남긴다.
fn mask_url(c: &Captures<'_>) -> String {
    let whole = &c[0];
    let kept = whole.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '\\', '!', '?']);
    format!("{ADDR_MASK}{}", &whole[kept.len()..])
}

/// `claude-…@default` 는 모델 판 이름이다(숫자 판 `@20250514` 는 꼴에 안 맞는다).
fn mask_mail(c: &Captures<'_>) -> String {
    if matches!(&c[1], "default" | "latest") {
        c[0].to_owned()
    } else {
        MAIL_MASK.to_owned()
    }
}

/// 공통 표가 `://아이디:비밀번호@` 를 통째로 바꾸기 전에 자격만 바꿔, 뒤의 호스트·경로가 [`URL`] 에 걸리게 한다.
/// 토큰 꼴 가림보다 **먼저** 건다.
pub fn mask_url_logins(text: &str) -> Cow<'_, str> {
    URL_LOGIN.replace_all(text, |c: &Captures<'_>| format!("{}{MASK}@", &c[1]))
}

/// 키 이름과 따옴표는 두고 값만 가린다. 문장으로 이어지는 말(`API key: please …`)과 짧은 수(`token: 12`)는 둔다.
fn mask_keyed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(c) = KEYED.captures_at(text, from) {
        let Some(value) = (3..=8).find_map(|i| c.get(i)) else {
            break;
        };
        // 값으로 보지 않은 말은 다음 키 이름일 수 있어 그 자리부터 다시 찾는다.
        from = value.start();
        if let Some(len) = keyed_value_len(&c, value.as_str()) {
            out.push_str(&text[copied..value.start()]);
            out.push_str(MASK);
            copied = value.start() + len;
            from = value.end();
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// 가릴 값의 길이(끝에 붙은 문장 부호는 뺀다). 값이 아니면 `None`.
fn keyed_value_len(c: &Captures<'_>, value: &str) -> Option<usize> {
    let bare = c.get(3).or(c.get(8)).is_some();
    let kept = if bare {
        value.trim_end_matches(['.', ':', ')', ']', '}', '\\', '!', '?'])
    } else {
        value
    };
    let name = c[1].to_lowercase();
    let spoken = name.contains(' ') || name == "token" || name.starts_with("credential");
    let word = bare
        && spoken
        && &c[2] == ":"
        && kept.chars().count() < 16
        && kept.chars().all(char::is_alphabetic);
    let number = spoken && kept.len() < 8 && !kept.chars().any(char::is_alphabetic);
    let skip = kept.is_empty()
        || word
        || number
        || MASK.strip_suffix(')') == Some(kept)
        || kept == MASK
        || NOT_KEY_VALUES.contains(&kept.to_ascii_lowercase().as_str());
    (!skip).then_some(kept.len())
}

fn mask_prefixed_id(c: &Captures<'_>) -> String {
    let body = &c[1];
    let org = c[0].starts_with("org") || c[0].starts_with("proj");
    let first = body.split(['-', '_']).next().unwrap_or_default();
    let plain_org = org
        && !ORG_WORDS.contains(&first)
        && (c[0].as_bytes()[c[0].len() - body.len() - 1] == b'-'
            || (body.len() >= 16 && !body.contains('_')));
    if plain_org || ((org || body.len() >= 6) && looks_like_id(body)) {
        ID_MASK.to_owned()
    } else {
        c[0].to_owned()
    }
}

fn looks_like_id(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_digit())
        || (s.len() >= 16 && !s.contains('_') && s.bytes().any(|b| b.is_ascii_uppercase()))
}

fn mask_spoken(c: &Captures<'_>) -> String {
    if let (Some(q), Some(_)) = (c.get(2), c.get(3)) {
        let q = q.as_str();
        return format!("{}{q}{ID_MASK}{q}", &c[1]);
    }
    let name = &c[4];
    if name.contains(['-', '_']) || name.bytes().any(|b| b.is_ascii_digit()) {
        format!("{}{ID_MASK}", &c[1])
    } else {
        c[0].to_owned()
    }
}

/// 콜론이 둘 넘는 낱말에서 IPv6 로 읽히는 뒷부분을 가린다. 시각(`12:34:56`)·`std::fs` 는 주소로 읽히지 않는다.
fn mask_ipv6(c: &Captures<'_>) -> String {
    let whole = &c[0];
    if whole.len() > COLON_WORD_MAX {
        return ADDR_MASK.to_owned();
    }
    let body = whole.trim_end_matches('.');
    let tail = &whole[body.len()..];
    // `::1:` 처럼 문장 부호 콜론이 붙은 것도 읽는다.
    for (body, tail) in [
        (body, tail.to_owned()),
        (body.strip_suffix(':').unwrap_or(body), format!(":{tail}")),
    ] {
        let starts = std::iter::once(0).chain(body.match_indices(':').map(|(i, _)| i + 1));
        for at in starts {
            let addr = body[at..].split('%').next().unwrap_or_default();
            if addr.parse::<Ipv6Addr>().is_ok_and(|a| !a.is_unspecified()) {
                return format!("{}{ADDR_MASK}{tail}", &body[..at]);
            }
        }
    }
    whole.to_owned()
}

fn mask_intl_host(c: &Captures<'_>) -> String {
    let language = c.get(1).is_some_and(|m| m.as_str().ends_with(['어', '인']));
    if c[0].is_ascii() || language {
        c[0].to_owned()
    } else {
        ADDR_MASK.to_owned()
    }
}

/// 끝이 파일 꼬리와 같은 이름에 포트나 경로가 붙어 호스트로 볼 것인가. `main.ts:1200` 은 줄 번호다.
fn file_like_host(labels: usize, ext: &str, port: Option<&str>, path: Option<&str>) -> bool {
    if SOURCE_EXTS.contains(&ext) {
        return false;
    }
    let by_port = port.is_some_and(|p| {
        p.len() > 4 || (labels > 1 && ext != "json" && matches!(p, ":80" | ":443"))
    });
    let by_path = path.is_some_and(|p| {
        // `app.log/error.log` 는 파일 이름을 늘어놓은 것이다.
        let listed = p
            .rsplit_once('.')
            .is_some_and(|(_, e)| FILE_EXTS.contains(&e.to_ascii_lowercase().as_str()));
        !listed && (labels > 1 || p.len() > 1)
    });
    by_port || by_path
}

fn mask_dotted(c: &Captures<'_>) -> String {
    let head = &c[1];
    let last = &c[2];
    let lower = last.to_ascii_lowercase();
    let labels: Vec<&str> = head.trim_end_matches('.').split('.').collect();
    let field_path = FIELD_HEADS.contains(&labels[0])
        && labels[1..]
            .iter()
            .any(|l| l.bytes().all(|b| b.is_ascii_digit()));
    let port = c.get(3).map(|m| m.as_str());
    let path = c.get(4).map(|m| m.as_str());
    let file =
        FILE_EXTS.contains(&lower.as_str()) && !file_like_host(labels.len(), &lower, port, path);
    // `:0` 은 모델 판 표지다. 다른 포트나 경로가 붙으면 호스트로 본다.
    let vendor_model = port.is_none_or(|p| p == ":0")
        && path.is_none()
        && VENDOR.is_match(head.trim_end_matches('.'))
        && VENDOR_MODEL.is_match(last);
    // 밑줄이 든 끝 낱말은 호스트가 될 수 없다(`error.not_found`).
    if last.contains('_') || file || vendor_model || field_path || MODEL_LABEL.is_match(last) {
        return c[0].to_owned();
    }
    ADDR_MASK.to_owned()
}

fn mask_host_port(c: &Captures<'_>) -> String {
    let name = c[2].to_ascii_lowercase();
    // 점 뒤의 파일 꼬리는 [`mask_dotted`] 가 이미 파일로 본 것이다.
    let file = c.get(1).is_some() && FILE_EXTS.contains(&name.as_str());
    if file || NOT_HOSTS.contains(&name.as_str()) {
        c[0].to_owned()
    } else {
        format!("{}{ADDR_MASK}", c.get(1).map_or("", |m| m.as_str()))
    }
}

/// 주소·메일·조직 id·키 이름 뒤의 값을 가린다. 두 번 걸어도 같다. 비밀 꼴 가림 **뒤에** 건다.
pub fn mask_error_details(text: &str) -> String {
    let id_after_head = |c: &Captures<'_>| format!("{}{ID_MASK}", &c[1]);
    let mut t = mask_keyed(text);
    let mut step = |r: &Regex, f: &dyn Fn(&Captures<'_>) -> String| {
        if let Cow::Owned(s) = r.replace_all(&t, |c: &Captures<'_>| f(c)) {
            t = s;
        }
    };
    step(&URL, &mask_url);
    step(&MAIL, &mask_mail);
    step(&UUID, &|_| ID_MASK.to_owned());
    step(&PREFIXED_ID, &mask_prefixed_id);
    step(&NAMED_ID, &id_after_head);
    step(&SPOKEN_ID, &mask_spoken);
    step(&PATH_ID, &id_after_head);
    step(&ACCOUNT_NO, &|_| ID_MASK.to_owned());
    step(&IPV4, &|_| ADDR_MASK.to_owned());
    step(&COLONS, &mask_ipv6);
    step(&NAMED_HOST, &|c| {
        let value = &c[2];
        // `ECONNREFUSED while …` 처럼 문장이 이어지면 둔다 — 포트가 붙었거나 이름을 못 찾았다는 오류일 때만 이름이다.
        let refused =
            c[1].starts_with("ECONN") || c[1].starts_with("ETIME") || c[1].contains("UNREACH");
        if refused && !value.contains(':') {
            c[0].to_owned()
        } else {
            format!("{}{ADDR_MASK}", &c[1])
        }
    });
    step(&CONNECT_HOST, &|c| format!("{}{ADDR_MASK}", &c[1]));
    step(&INTL_HOST, &mask_intl_host);
    step(&DOTTED, &mask_dotted);
    step(&HOST_PORT, &mask_host_port);
    t
}

#[cfg(test)]
#[path = "error_mask_tests.rs"]
mod tests;
