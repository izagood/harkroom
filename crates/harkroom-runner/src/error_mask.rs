//! 스레드에 싣는 오류 문장에서 주소(URL·호스트·IP)·메일·조직 id 를 가린다. 비밀·토큰 꼴은 [`crate::secret_mask`] 몫이고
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

pub const ADDR_MASK: &str = "(주소 가림)";
pub const MAIL_MASK: &str = "(메일 가림)";
pub const ID_MASK: &str = "(id 가림)";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("error_mask 규칙")
}

// JSON 안의 `https:\/\/…` 꼴도 받는다.
static URL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"[A-Za-z][A-Za-z0-9+.-]*:(?:\\?/){2}[^\s"'`<>]+"#));
static MAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"[\w.+%-]+(?:@|%40)((?:[\w-]+\.)*[^\W\d_][\w-]*)"));
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i-u:\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b)")
});
static PREFIXED_ID: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?-u:\b)(?:org|proj|team|tenant|acct|account|wrkspc|workspace|user|usr|cus)[-_]([A-Za-z0-9_-]{6,})",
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
        r#"((?:[A-Za-z0-9_][A-Za-z0-9_-]*\.)+)([A-Za-z][A-Za-z0-9_-]+)(:[0-9]{1,5}(?-u:\b))?(/[^\s"'`<>,;)]*)?"#,
    )
});
/// `gateway:8443` — 네 자리 넘는 포트나 80·443.
static HOST_PORT: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?-u:\b)([A-Za-z][A-Za-z0-9-]*):(?:[0-9]{4,5}|80|443)(?-u:\b)(?:/[^\s"'`<>,;)]*)?"#)
});
static MODEL_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:claude|gpt|o[0-9]|codex|gemini|gemma|llama|qwen|mistral|mixtral|ministral|nova|titan|command|deepseek|kimi|glm|grok|minimax|phi|opus|sonnet|haiku|fable)[A-Za-z0-9_-]*[0-9]",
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

fn mask_dotted(c: &Captures<'_>) -> String {
    let head = &c[1];
    let last = &c[2];
    let lower = last.to_ascii_lowercase();
    let labels: Vec<&str> = head.trim_end_matches('.').split('.').collect();
    let field_path = FIELD_HEADS.contains(&labels[0])
        && labels[1..]
            .iter()
            .any(|l| l.bytes().all(|b| b.is_ascii_digit()));
    // 밑줄이 든 끝 낱말은 호스트가 될 수 없다(`error.not_found`).
    if last.contains('_')
        || FILE_EXTS.contains(&lower.as_str())
        || field_path
        || MODEL_LABEL.is_match(last)
    {
        return c[0].to_owned();
    }
    ADDR_MASK.to_owned()
}

fn mask_host_port(c: &Captures<'_>) -> String {
    if NOT_HOSTS.contains(&c[1].to_ascii_lowercase().as_str()) {
        c[0].to_owned()
    } else {
        ADDR_MASK.to_owned()
    }
}

/// 주소·메일·조직 id 를 가린다. 두 번 걸어도 같다. 비밀 꼴 가림 **뒤에** 건다.
pub fn mask_error_details(text: &str) -> String {
    let id_after_head = |c: &Captures<'_>| format!("{}{ID_MASK}", &c[1]);
    let mut t = URL.replace_all(text, mask_url).into_owned();
    let mut step = |r: &Regex, f: &dyn Fn(&Captures<'_>) -> String| {
        if let Cow::Owned(s) = r.replace_all(&t, |c: &Captures<'_>| f(c)) {
            t = s;
        }
    };
    step(&MAIL, &mask_mail);
    step(&UUID, &|_| ID_MASK.to_owned());
    step(&PREFIXED_ID, &|c| {
        if looks_like_id(&c[1]) {
            ID_MASK.to_owned()
        } else {
            c[0].to_owned()
        }
    });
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
    step(&DOTTED, &mask_dotted);
    step(&HOST_PORT, &mask_host_port);
    t
}

#[cfg(test)]
#[path = "error_mask_tests.rs"]
mod tests;
