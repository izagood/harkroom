//! 추가 env 값 가운데 무엇을 비밀로 볼지 — 러너(기록 가림)와 서버(글 속 비밀 값 거절)가 같은 판정을 쓴다.
//!
//! 이름이 자유라 값에는 비밀도 보통 설정도 든다. 전부 비밀로 보면 `us-east-1` 같은 낱말이 든 글까지 막히고 기록을 읽을 수 없으므로
//! 고른다. 위에서부터 보고 먼저 맞는 것을 따른다.
//!
//! 1. [`SECRET_MIN_BYTES`] 바이트 미만이거나(`1`·`true`) 널리 알려진 기본값([`COMMON_VALUES`])이면 비밀이 아니다.
//! 2. 값에 알려진 비밀 꼴(표는 부르는 쪽이 준다 — `secret_mask`)이나 비밀번호가 든 URL 이 있으면 비밀이다.
//! 3. 이름에 비밀을 뜻하는 낱말([`name_says_secret`])이 있으면 비밀이다.
//! 4. 값에 무작위 토큰으로 보이는 덩어리([`random_runs`])가 있으면 비밀이다.
//! 5. 나머지는 보통 설정이다.
//!
//! 헤더 목록을 담는 이름은 통째로 보지 않고 헤더마다 그 이름과 값으로 판정한다([`headers`]).
//!
//! **놓치는 것**: 하한보다 짧은 비밀번호, 이름도 값도 평범한 비밀(`MY_VALUE=correct-horse-battery`). 둘을 잡으려면 보통 글이 막힌다.

/// 이보다 짧은 값(바이트)은 비밀로 보지 않는다 — 정상 글에 우연히 나온다. 보관소 비밀의 검사 하한과 같고, 떼어 낸 조각에도 건다.
pub const SECRET_MIN_BYTES: usize = 8;

/// 비밀번호 자리에 흔한 기본값과 설정 낱말. 비밀로 보면 그 낱말이 든 글이 모두 막힌다. 정확히 같을 때만 뺀다.
const COMMON_VALUES: &[&str] = &[
    "postgres",
    "password",
    "changeme",
    "minioadmin",
    "12345678",
    "disabled",
    "required",
];

/// 다른 글자에 붙어 있어도 비밀을 뜻하는 말(`PGPASSWORD`·`MYAPIKEY`·`CREDENTIALS`).
const SECRET_PARTS: &[&str] = &[
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "SECRET",
    "TOKEN",
    "APIKEY",
    "CREDENTIAL",
];
/// 짧아서 다른 낱말과 겹치는 것은 낱말 전체가 같을 때만.
const SECRET_WORDS: &[&str] = &[
    "KEY",
    "KEYS",
    "PASS",
    "PWD",
    "PAT",
    "AUTH",
    "AUTHORIZATION",
    "COOKIE",
    "COOKIES",
    "DSN",
];
/// 개수일 수도 있는 낱말(`MAX_TOKENS`) — 값이 숫자뿐이면 비밀로 보지 않는다.
const COUNT_WORDS: &[&str] = &["TOKENS", "KEYS"];
/// 마지막 낱말이 이것이면 값은 비밀을 **가리키거나 설명하는** 것이다 — 이름으로 정하지 않고 값을 본다.
const POINTER_WORDS: &[&str] = &[
    "FILE", "PATH", "DIR", "URL", "ID", "SOCK", "NAME", "TYPE", "MODE",
];

/// 이름을 낱말로 — 영숫자가 아닌 글자와 `aB` 경계에서 끊어 대문자로.
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() || (lower && c.is_ascii_uppercase()) {
            out.extend((!cur.is_empty()).then(|| std::mem::take(&mut cur)));
        }
        if c.is_ascii_alphanumeric() {
            cur.push(c.to_ascii_uppercase());
        }
        lower = c.is_ascii_lowercase();
    }
    out.extend((!cur.is_empty()).then_some(cur));
    out
}

/// 이름이 비밀이라고 말하는가. 셸의 작업 폴더(`PWD`·`OLDPWD`)와 [`POINTER_WORDS`] 로 끝나는 이름은 아니다.
fn name_says_secret(name: &str, value: &str) -> bool {
    if ["PWD", "OLDPWD"].contains(&name) {
        return false;
    }
    let w = words(name);
    if w.last()
        .is_some_and(|l| POINTER_WORDS.contains(&l.as_str()))
    {
        return false;
    }
    let number = value.trim().bytes().all(|b| b.is_ascii_digit());
    w.iter()
        .map(String::as_str)
        .filter(|w| !(number && COUNT_WORDS.contains(w)))
        .any(|w| SECRET_WORDS.contains(&w) || SECRET_PARTS.iter().any(|p| w.contains(p)))
}

/// 무작위 토큰으로 보이는 덩어리들 — 영문자와 숫자가 섞인 20자 이상, 또는 `-`·`_` 까지 이어서 32자 이상이고 대문자·소문자·숫자가
/// 모두 있는 것. 소문자뿐인 모델 이름·지역·UUID 는 걸리지 않는다.
fn random_runs(value: &str) -> Vec<&str> {
    let has = |r: &str, f: fn(&u8) -> bool| r.as_bytes().iter().any(f);
    let solid = value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|r| r.len() >= 20 && has(r, u8::is_ascii_digit) && has(r, u8::is_ascii_alphabetic));
    let dashed = value
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .filter(|r| {
            r.len() >= 32
                && has(r, u8::is_ascii_digit)
                && has(r, u8::is_ascii_lowercase)
                && has(r, u8::is_ascii_uppercase)
        });
    solid.chain(dashed).collect()
}

/// 글 속 URL 들의 비밀번호(적힌 그대로). 사용자 이름은 비어 있어도 된다(`redis://:…@host`). `host:포트/…@` 는 아니다.
fn url_passwords(value: &str) -> Vec<&str> {
    value
        .split_whitespace()
        .filter_map(|word| {
            let (user, password) = word
                .split_once("://")?
                .1
                .rsplit_once('@')?
                .0
                .split_once(':')?;
            let port = password
                .split_once('/')
                .is_some_and(|(p, _)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
            (!user.contains('/') && !password.is_empty() && !port).then_some(password)
        })
        .collect()
}

/// `%XX` 를 푼다. 바뀐 것이 없거나 글자가 되지 않으면 `None`.
fn percent_decoded(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let hex = |i: usize| char::from(*b.get(i)?).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok().filter(|d| d != s)
}

/// 헤더 목록을 담는 이름이면 `(헤더 이름, 값)` 들. 꼴이 어긋난 줄은 이름을 비워 값만 본다.
fn headers<'a>(name: &str, value: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let (lines, sep): (Vec<&str>, char) = if name == "ANTHROPIC_CUSTOM_HEADERS" {
        (value.lines().collect(), ':')
    } else if name.starts_with("OTEL_EXPORTER_OTLP_") && name.ends_with("HEADERS") {
        (value.split(',').collect(), '=')
    } else {
        return None;
    };
    Some(
        lines
            .into_iter()
            .map(|l| {
                l.split_once(sep)
                    .map_or(("", l.trim()), |(n, v)| (n.trim(), v.trim()))
            })
            .collect(),
    )
}

/// 값 하나를 판정해 비밀이면 값 전체와, 그 안에서 따로 떼어 쓰이는 조각(URL 비밀번호·`Bearer` 뒤·토큰 덩어리)을 담는다.
fn judge(
    name: &str,
    value: &str,
    known_shapes: &dyn Fn(&str) -> Vec<String>,
    out: &mut Vec<String>,
) {
    let value = value.trim();
    let mut add = |s: &str| {
        if s.len() >= SECRET_MIN_BYTES && !COMMON_VALUES.contains(&s) && !out.iter().any(|o| o == s)
        {
            out.push(s.to_owned());
        }
    };
    if value.len() < SECRET_MIN_BYTES || COMMON_VALUES.contains(&value) {
        return;
    }
    let shapes = known_shapes(value);
    let passwords = url_passwords(value);
    let runs = random_runs(value);
    if shapes.is_empty()
        && passwords.is_empty()
        && runs.is_empty()
        && !name_says_secret(name, value)
    {
        return;
    }
    add(value);
    if let Some((scheme, rest)) = value.split_once(char::is_whitespace)
        && ["bearer", "basic"].contains(&scheme.to_ascii_lowercase().as_str())
    {
        add(rest.trim());
    }
    for p in passwords {
        add(p);
        if let Some(d) = percent_decoded(p) {
            add(&d);
        }
    }
    // URL 꼴은 비밀번호만 따로 담았다 — 사용자 이름까지 붙은 조각은 쓸 데가 없다.
    for s in shapes.iter().filter(|s| !s.contains("://")) {
        add(s);
    }
    for r in runs {
        add(r);
    }
}

/// 추가 env 가운데 비밀로 볼 값들(모듈 문서의 기준). `known_shapes` 는 글에서 알려진 비밀 꼴에 걸린 조각들을 준다.
pub fn secret_values<'a>(
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
    known_shapes: &dyn Fn(&str) -> Vec<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (name, value) in env {
        match headers(name, value) {
            None => judge(name, value, known_shapes, &mut out),
            Some(list) => {
                for (n, v) in list {
                    judge(n, v, known_shapes, &mut out);
                    // OTLP 헤더 값은 퍼센트로 적는다 — 보낼 때 쓰이는 꼴도 본다.
                    if let Some(d) = percent_decoded(v) {
                        judge(n, &d, known_shapes, &mut out);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [&str; 0] = [];

    fn picked(name: &str, value: &str) -> Vec<String> {
        secret_values([(name, value)], &|v| {
            v.split(['"', ' '])
                .filter(|w| w.starts_with("sk-"))
                .map(str::to_owned)
                .collect()
        })
    }

    #[test]
    fn a_name_that_says_secret_makes_the_value_secret() {
        for n in [
            "MY_TOKEN",
            "DB_PASSWORD",
            "PGPASSWORD",
            "MYAPIKEY",
            "my_api_key",
            "clientSecret",
            "npm_config_//registry.example.com/:_authToken",
            "API_KEYS",
            "AUTH_TOKENS",
            "CREDENTIALS",
            "GITHUB_PAT",
            "BASIC_AUTH",
            "SESSION_COOKIE",
            "SENTRY_DSN",
            "DB_PWD",
        ] {
            assert_eq!(picked(n, "plain-value"), ["plain-value"], "{n}");
        }
        // 비밀번호는 숫자뿐이어도 비밀이다. 개수일 수 있는 복수형만 뺀다.
        assert_eq!(picked("DB_PASSWORD", "90817263"), ["90817263"]);
    }

    #[test]
    fn ordinary_settings_stay_readable() {
        for (n, v) in [
            ("MY_TOKEN", "1"),
            ("DB_PASSWORD", "short"),
            ("DEBUG", "true"),
            ("API_TIMEOUT_MS", "600000000"),
            ("AWS_REGION", "us-east-1"),
            ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "100000000"),
            ("ANTHROPIC_MODEL", "vendor.claude-sonnet-4-5-20250929-v1:0"),
            ("HTTPS_PROXY", "http://proxy.example.com:8080"),
            ("SSH_KEY_FILE", "/etc/app/key.pem"),
            ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
            ("SECRET_NAME", "billing-service"),
            ("AUTH_TYPE", "basic-login"),
            ("AUTH_MODE", "interactive"),
            ("PWD", "/work/project"),
            ("OLDPWD", "/work/project"),
            ("MONKEY", "bananas-are-good"),
            ("REQUEST", "123e4567-e89b-12d3-a456-426614174000"),
            ("NOTE", "https://db.example.com:8080/team/a@b"),
        ] {
            assert_eq!(picked(n, v), NONE, "{n}");
        }
    }

    #[test]
    fn well_known_defaults_are_not_secrets() {
        for v in ["postgres", "password", "changeme"] {
            assert_eq!(picked("DB_PASSWORD", v), NONE, "{v}");
        }
        // 정확히 같을 때만 뺀다.
        assert_eq!(picked("DB_PASSWORD", "postgres1"), ["postgres1"]);
        let url = "postgres://postgres:postgres@db.example.com/x";
        assert_eq!(picked("DB", url), [url]);
    }

    #[test]
    fn a_value_that_looks_random_is_a_secret_under_any_name() {
        let run = "a1b2c3d4e5f6a7b8c9d0";
        assert_eq!(picked("NOTE", run), [run]);
        assert_eq!(picked("NOTE", &run[1..]), NONE);
        assert_eq!(picked("CLIENT_KEY_ID", run), [run]);
        // 32자 이상 이어지고 대소문자·숫자가 모두 있으면 `-`·`_` 로 끊겨도 비밀이다.
        let dashed = "aB3-xYz_9Qw-eRt_5Uv-oPq_7Sd-fGh_1";
        assert_eq!(dashed.len(), 33);
        assert_eq!(picked("NOTE", dashed), [dashed]);
        assert_eq!(picked("NOTE", &dashed[2..]), NONE);
        assert_eq!(picked("NOTE", &dashed.to_lowercase()), NONE);
    }

    #[test]
    fn pieces_that_are_used_alone_are_listed_too() {
        let run = "a1b2c3d4e5f6a7b8c9d0";
        let doc = format!(r#"{{"user":"ci","value":"{run}"}}"#);
        assert_eq!(picked("CONFIG", &doc), [doc.as_str(), run]);
        let doc = r#"{"value":"sk-short-one"}"#;
        assert_eq!(picked("CONFIG", doc), [doc, "sk-short-one"]);
        assert_eq!(
            picked("SERVICE_AUTH", "Bearer opaque-value"),
            ["Bearer opaque-value", "opaque-value"]
        );
        // 떼어 낸 조각도 하한을 지킨다.
        assert_eq!(picked("SERVICE_AUTH", "Bearer abc"), ["Bearer abc"]);
    }

    #[test]
    fn url_passwords_are_listed_as_written_and_decoded() {
        for (url, want) in [
            (
                "postgres://app:pass/w0rd@db.example.com/x",
                vec!["pass/w0rd"],
            ),
            ("redis://:queue-pass@cache.example.com", vec!["queue-pass"]),
            (
                "amqp://app:p%40ssw0rd@mq.example.com",
                vec!["p%40ssw0rd", "p@ssw0rd"],
            ),
            ("redis://:short@cache.example.com", vec![]),
        ] {
            let mut all = vec![url];
            all.extend(want);
            assert_eq!(picked("STORE", url), all);
        }
    }

    #[test]
    fn header_lists_are_judged_one_header_at_a_time() {
        assert_eq!(
            picked(
                "ANTHROPIC_CUSTOM_HEADERS",
                "anthropic-beta: context-1m-2025-08-07\nX-Api-Key: opaque-value\r\nAuthorization: Bearer other-value"
            ),
            ["opaque-value", "Bearer other-value", "other-value"]
        );
        assert_eq!(
            picked(
                "OTEL_EXPORTER_OTLP_HEADERS",
                "x-team=platform-tools,authorization=Bearer%20other-value"
            ),
            ["Bearer%20other-value", "Bearer other-value", "other-value"]
        );
    }

    #[test]
    fn percent_decoding_leaves_broken_text_alone() {
        assert_eq!(percent_decoded("plain"), None);
        assert_eq!(percent_decoded("a%zz%4"), None);
        assert_eq!(percent_decoded("%ff"), None);
        assert_eq!(percent_decoded("한%20글").as_deref(), Some("한 글"));
    }
}
