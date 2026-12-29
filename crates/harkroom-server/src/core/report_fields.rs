//! 완료 보고(`message.report`)의 새 칸 셋 — 스위치 `HARKROOM_REPORT_FIELDS`(기본 꺼짐). 소식 번호 칸 `news` 는 보통 글(`message.post`)에도 있다.
//!
//! - `unverified`(확인하지 못한 것)·`process`(원인과 과정)는 글의 `meta.report` 에 남는다. 전부터 있던 칸 `result`(결과 한 줄)도 켜져 있으면
//!   함께 남긴다. 안 채운 보고도 그대로 받는다.
//! - `news`(소식 번호)는 이 글이 알린 소식(`report_news`, 307)의 id 다. 글과 같은 트랜잭션의 저장점 안에서 소식 줄에 이 글을 적는다(309).
//!   - 그 일을 **넘긴 에이전트**가 **처음 요청한 스레드**에 쓴 글만 적힌다([`super::untold_news::TELL_SQL`]). 남의 소식·모르는 id·다른 스레드의
//!     글은 말없이 건너뛴다 — 답으로 알리면 있는 id 인지가 샌다.
//!   - 먼저 적힌 글이 이긴다. 그 글이 지워졌으면 새 글로 바꿔 적는다.
//!   - 실패는 저장점까지만 되돌리고 로그 한 줄로 삼킨다. 보고는 그대로 선다.
//! - 꺼져 있으면 도구 목록·저장하는 meta·답이 전과 글자까지 같고, 보내온 칸은 모르는 키로 버린다.
use super::mcp::tool_error;
use super::msg_post::{BeforeCommit, BeforeCommitFuture};
use super::msg_read::is_uuid;
use serde_json::{Map, Value};
use sqlx::Connection;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// 소식 줄에 적는 권한(글 쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("report_news", "SELECT"),
    ("message", "SELECT"),
    ("report_news.told_message_id", "UPDATE"),
    ("report_news.told_at", "UPDATE"),
];

/// 목록 칸 둘의 상한(`remaining` 과 같다)과 한 줄·`process` 의 길이(UTF-16).
const MAX_ITEMS: usize = 20;
const MAX_LINE: usize = 300;
const MAX_PROCESS: usize = 2000;

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 받는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed) && super::switches::read(&super::switches::REPORT_FIELDS) == "on"
}

/// 보고에 실린 새 칸.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Fields {
    unverified: Vec<String>,
    process: Option<String>,
    /// 결과 한 줄. 꼴은 `message.report` 가 이미 봤다.
    result: Option<String>,
    news: Vec<String>,
}

fn len_ok(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.encode_utf16().count())
}

fn list(args: &Value, key: &str, ok: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    match args.get(key) {
        None => Some(Vec::new()),
        Some(Value::Array(a)) if a.len() <= MAX_ITEMS => a
            .iter()
            .map(|v| v.as_str().filter(|s| ok(s)).map(str::to_owned))
            .collect(),
        Some(_) => None,
    }
}

fn parse(args: &Value) -> Result<Fields, String> {
    let bad = |m: String| tool_error("bad_request", &m).to_string();
    let unverified = list(args, "unverified", |s| len_ok(s, MAX_LINE)).ok_or_else(|| {
        bad(format!(
            "unverified takes at most {MAX_ITEMS} strings of 1 to {MAX_LINE} characters"
        ))
    })?;
    let process = match args.get("process") {
        None => None,
        Some(Value::String(s)) if len_ok(s, MAX_PROCESS) => Some(s.clone()),
        Some(_) => {
            return Err(bad(format!(
                "process must be a string of 1 to {MAX_PROCESS} characters"
            )));
        }
    };
    let news = list(args, "news", is_uuid)
        .ok_or_else(|| bad(format!("news takes at most {MAX_ITEMS} uuids")))?;
    Ok(Fields {
        unverified,
        process,
        result: args
            .get("result")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        news,
    })
}

/// 보고 인자의 새 칸. 꺼져 있으면 읽지 않는다. 틀린 꼴이면 `Err(답)` — 글을 올리지 않는다.
pub(crate) fn read(args: &Value) -> Result<Fields, String> {
    if on() {
        parse(args)
    } else {
        Ok(Fields::default())
    }
}

impl Fields {
    /// `meta.report` 에 글 칸들을 싣는다. 빈 칸은 싣지 않는다.
    pub(crate) fn put_meta(&self, meta: &mut Map<String, Value>) {
        let Some(report) = meta.get_mut("report").and_then(Value::as_object_mut) else {
            return;
        };
        if !self.unverified.is_empty() {
            report.insert("unverified".into(), Value::from(self.unverified.clone()));
        }
        if let Some(p) = &self.process {
            report.insert("process".into(), Value::from(p.as_str()));
        }
        if let Some(r) = &self.result {
            report.insert("result".into(), Value::from(r.as_str()));
        }
    }

    /// 소식 번호가 있으면 글의 커밋 앞에 도는 기록.
    pub(crate) fn told(self, me: &str) -> Option<Told> {
        (!self.news.is_empty()).then(|| Told {
            me: me.to_owned(),
            news: self.news,
        })
    }
}

/// 이 보고가 알린 소식에 글을 적는 훅.
#[derive(Debug)]
pub(crate) struct Told {
    me: String,
    news: Vec<String>,
}

impl BeforeCommit for Told {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _notified: &'a std::collections::HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let Ok(mut sp) = tx.begin().await else {
                eprintln!("report fields: told skipped (savepoint)");
                return Ok(None);
            };
            let done = sqlx::query(super::untold_news::TELL_SQL)
                .bind(&self.me)
                .bind(&self.news)
                .bind(message_id)
                .execute(&mut *sp)
                .await
                .map(|_| ());
            super::report_ledger::finish(sp, "told", done).await;
            Ok(None)
        })
    }
}

/// `news` 칸만 — 틀린 꼴이면 `None`.
pub(crate) fn news_arg(args: &Value) -> Option<Vec<String>> {
    list(args, "news", is_uuid)
}

/// 보통 글(`message.post`)의 `news` 칸. 꺼져 있으면 읽지 않는다. 틀린 꼴이면 `Err(답)` — 글을 올리지 않는다.
pub(crate) fn read_news(args: &Value, me: &str) -> Result<Option<Told>, String> {
    if !on() {
        return Ok(None);
    }
    let news = news_arg(args).ok_or_else(|| {
        tool_error(
            "bad_request",
            &format!("news takes at most {MAX_ITEMS} uuids"),
        )
        .to_string()
    })?;
    let fields = Fields {
        news,
        ..Fields::default()
    };
    Ok(fields.told(me))
}

/// 도구 목록에서 `message.report` 의 마지막 칸. 이 바로 뒤에 새 칸을 끼운다.
const TOOL: &str = "\"name\":\"message.report\"";
const LAST_FIELD: &str = "\"result\":{\"type\":\"string\",\"minLength\":1,\"maxLength\":160}";

const POST_TOOL: &str = "\"name\":\"message.post\"";
const POST_FIRST_FIELD: &str = "\"properties\":{";

/// 소식 번호 칸 하나의 스키마.
fn news_field(what: &str) -> String {
    format!(
        "\"news\":{{\"type\":\"array\",\"items\":{{\"type\":\"string\",\"format\":\"uuid\"}},\"maxItems\":{MAX_ITEMS},\"description\":\"{what}\"}}"
    )
}

/// `tool` 뒤 첫 `mark` 바로 뒤에 `text` 를 끼운다.
fn insert(list: &str, tool: &str, mark: &str, text: &str) -> Option<String> {
    let at = list.find(tool)?;
    let at = at + list[at..].find(mark)? + mark.len();
    Some(format!("{}{text}{}", &list[..at], &list[at..]))
}

fn with_fields(list: &str) -> Option<String> {
    let fields = format!(
        ",\"unverified\":{{\"type\":\"array\",\"items\":{{\"type\":\"string\",\"minLength\":1,\"maxLength\":{MAX_LINE}}},\"maxItems\":{MAX_ITEMS},\
         \"description\":\"확인하지 못한 것 — 한 줄에 하나. 모두 확인했으면 「없음」 한 줄\"}},\
         \"process\":{{\"type\":\"string\",\"minLength\":1,\"maxLength\":{MAX_PROCESS},\
         \"description\":\"원인과 과정 — 왜 그랬고 어떻게 풀었는지\"}},{}",
        news_field(
            "이 보고로 알리는 소식의 id — 처음 요청한 스레드에 올릴 때만 적힌다. 받은 id 가 있을 때만 적는다"
        )
    );
    let list = insert(list, TOOL, LAST_FIELD, &fields)?;
    let post = format!(
        "{},",
        news_field(
            "이 글로 알리는 소식의 id(작업 사실 줄·untoldNews 가 준 것) — 처음 요청한 스레드에 올릴 때만 적힌다"
        )
    );
    let list = insert(&list, POST_TOOL, POST_FIRST_FIELD, &post)?;
    let told = format!(
        "{{\"name\":\"news.told\",\"description\":\"이미 올린 내 글에 소식 번호를 붙인다 — 그 글이 처음 요청한 스레드에서 그 소식을 알렸을 때만. 답의 told 가 적힌 번호다\",\
         \"inputSchema\":{{\"type\":\"object\",\"properties\":{{\"messageId\":{{\"type\":\"string\",\"format\":\"uuid\"}},{}}},\
         \"required\":[\"messageId\",\"news\"],\"additionalProperties\":false,\"$schema\":\"http://json-schema.org/draft-07/schema#\"}},\
         \"execution\":{{\"taskSupport\":\"forbidden\"}}}},",
        news_field("그 글이 알린 소식의 id")
    );
    insert(&list, "\"tools\"", "[", &told)
}

/// `tools/list` 의 글자 — 켜져 있으면 `message.report`·`message.post` 에 새 칸을, 목록에 `news.told` 를 더한 것, 꺼져 있으면 받은 그대로.
pub fn tools_list(list: Option<&'static str>) -> Option<&'static str> {
    static WITH: OnceLock<Option<String>> = OnceLock::new();
    if !on() {
        return list;
    }
    WITH.get_or_init(|| list.and_then(with_fields))
        .as_deref()
        .or(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fields_are_bounded() {
        let id = "11111111-2222-4333-8444-555555555555";
        assert_eq!(parse(&json!({ "checks": ["c"] })), Ok(Fields::default()));
        let f =
            parse(&json!({ "unverified": ["u"], "process": "p", "result": " r ", "news": [id] }))
                .unwrap();
        let mut meta = Map::from_iter([("report".to_owned(), json!({ "checks": ["c"] }))]);
        f.put_meta(&mut meta);
        assert_eq!(
            meta["report"],
            json!({ "checks": ["c"], "unverified": ["u"], "process": "p", "result": "r" })
        );
        assert_eq!(f.told("me").unwrap().news, [id]);
        assert!(
            parse(&json!({ "process": "가".repeat(MAX_PROCESS) })).is_ok()
                && parse(&json!({ "unverified": vec!["u"; MAX_ITEMS] })).is_ok()
        );
        for bad in [
            json!({ "unverified": "u" }),
            json!({ "unverified": [""] }),
            json!({ "unverified": ["u".repeat(MAX_LINE + 1)] }),
            json!({ "unverified": vec!["u"; MAX_ITEMS + 1] }),
            json!({ "process": "" }),
            json!({ "process": ["p"] }),
            json!({ "process": "p".repeat(MAX_PROCESS + 1) }),
            json!({ "news": ["x"] }),
            json!({ "news": vec![id; MAX_ITEMS + 1] }),
        ] {
            assert!(parse(&bad).unwrap_err().contains("bad_request"), "{bad}");
        }
    }

    /// 끼운 목록은 `message.report` 의 칸 셋·`message.post` 의 `news`·도구 `news.told` 만 다르다.
    #[test]
    fn only_the_new_fields_and_the_told_tool_are_added() {
        let base = super::super::mcp::lifecycle::tools_list(Some(true)).unwrap();
        let mut with: Value = serde_json::from_str(&with_fields(base).unwrap()).unwrap();
        let tools = with["tools"].as_array_mut().unwrap();
        assert_eq!(tools.remove(0)["name"], "news.told");
        for (name, keys) in [
            ("message.report", &["unverified", "process", "news"][..]),
            ("message.post", &["news"]),
        ] {
            let tool = tools.iter_mut().find(|t| t["name"] == name).unwrap();
            let props = tool["inputSchema"]["properties"].as_object_mut().unwrap();
            for k in keys {
                assert!(
                    props
                        .remove(*k)
                        .is_some_and(|v| v["description"].is_string()),
                    "{name}.{k}"
                );
            }
        }
        assert_eq!(with, serde_json::from_str::<Value>(base).unwrap());
        // 꺼져 있으면(시험 기본값) 같은 글자다.
        assert_eq!(tools_list(Some(base)), Some(base));
    }
}
