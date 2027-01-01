//! 직접 정한 주소의 API 키가 주는 모델 이름 목록을 받아 서버에 알린다(서버 `core::exec_key_models`). 고르는 화면용이다.
//!
//! - 서버가 턴의 자격 답에 `modelsAsk` 를 실었을 때만 부른다([`Ask::read`]). 키마다 하루 한 번은 서버가 지킨다. 턴은 기다리지 않는다.
//! - 부르는 곳은 「저장된 주소 + `/v1/models`」 하나다. `https` 만, 리다이렉트는 따라가지 않고, 다음 쪽도 따라가지 않는다. 전체 10초·1 MiB.
//! - 부르는 때는 둘이다: 서버가 턴에 청할 때([`Ask`])와, 사람이 앱에서 키를 등록하며 누를 때([`Register`]). 앞의 결과는 서버로, 뒤의 결과는 앱으로만 간다.
//! - 키는 턴이 쓰는 것과 같은 인증 머리 하나에만 싣는다. 줄의 추가 env 는 읽지 않는다. 키는 메모리에만 있다.
//! - 밖으로 나가는 것은 이름 목록이나 정해진 코드뿐이다. 주소·키·응답 본문은 로그·오류에 없다. 키가 든 이름은 버린다.
use base64::Engine;
use harkroom_proto::exec_key_models::{
    BAD_SHAPE, LIST_MAX, NO_ROUTE, REDIRECT, TIMEOUT, TOO_LARGE, UNAUTHORIZED, UNREACHABLE,
    list_name_ok,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;

/// 알리는 길(서버 `exec_key_models::REPORT_PATH`).
pub const REPORT_PATH: &str = "/agent/exec-combo/credential/models";
/// 자격 물음의 칸 — 이 오퍼레이터는 목록을 받아 올 수 있다.
pub const READY_FIELD: &str = "modelsReady";
const TIME_MAX: Duration = Duration::from_secs(10);
const BODY_MAX: u64 = 1024 * 1024;
/// 한 쪽에 다 받으려는 고정 질의 — 모르는 서버는 무시한다.
const LIST_PATH: &str = "/v1/models?limit=1000";

/// 서버가 청한 한 번. `Debug` 를 두지 않는다 — 키가 들어 있다.
pub struct Ask {
    id: String,
    base_url: String,
    key: String,
}

impl Ask {
    /// 서버가 준 자격 답(중계가 값을 바꾸기 **전**의 글)에서 읽는다. 청하지 않았거나 주소가 규칙 밖이면 `None`.
    pub fn read(status: u16, text: &str) -> Option<Self> {
        if status != 200 {
            return None;
        }
        let v: Value = serde_json::from_str(text).ok()?;
        let id = v.get("modelsAsk")?.as_str()?.to_string();
        if v.get("kind").and_then(Value::as_str) != Some("key") {
            return None;
        }
        let base_url = crate::turn_secrets::combo_base_url_ok(v.get("baseUrl")?.as_str()?)?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(v.get("valueBase64")?.as_str()?)
            .ok()?;
        let key = String::from_utf8(raw).ok()?.trim().to_string();
        (!key.is_empty()).then_some(Self { id, base_url, key })
    }

    /// 부르고, 서버에 보낼 칸을 짓는다.
    pub fn run(self) -> serde_json::Map<String, Value> {
        self.report(fetch(&self.base_url, &self.key))
    }

    fn report(&self, got: Result<Vec<String>, &'static str>) -> serde_json::Map<String, Value> {
        let (k, v) = outcome(got);
        serde_json::Map::from_iter([("askId".to_string(), json!(self.id)), (k.to_string(), v)])
    }
}

/// 밖으로 나가는 칸 하나 — 이름 목록이거나 정해진 코드다.
fn outcome(got: Result<Vec<String>, &'static str>) -> (&'static str, Value) {
    match got {
        Ok(models) => ("models", json!(models)),
        Err(code) => ("failed", json!(code)),
    }
}

/// 앱 소켓의 요청 이름. 앱 role 접속만 닿는다 — 러너·브릿지·CLI 에는 이 일을 하는 길이 없다.
pub const REGISTER_REQUEST: &str = "operatorKeyModelsFetch";
/// 앱이 보낼 수 있는 키의 길이(바이트).
const REGISTER_KEY_MAX: usize = 8 * 1024;

/// 등록 중인 키로 한 번 — 사람이 앱에서 눌렀을 때만 온다. 키는 저장하지 않는다. `Debug` 를 두지 않는다 — 키가 들어 있다.
pub struct Register {
    base_url: String,
    key: String,
}

impl Register {
    /// `{baseUrl, key}`. 주소는 앱을 믿지 않고 여기서 다시 본다. 까닭은 고정 글자다 — 받은 값을 되풀이하지 않는다.
    pub fn read(payload: Option<&Value>) -> Result<Self, &'static str> {
        let text = |k: &str| payload.and_then(|p| p.get(k)).and_then(Value::as_str);
        let base_url = text("baseUrl")
            .and_then(crate::turn_secrets::combo_base_url_ok)
            .ok_or("baseUrl 이 https 주소가 아니다")?;
        let key = text("key").map(str::trim).unwrap_or_default();
        if key.is_empty() || key.len() > REGISTER_KEY_MAX {
            return Err("key 가 없거나 너무 길다");
        }
        Ok(Self {
            base_url,
            key: key.to_string(),
        })
    }

    /// 부르고, 앱에 줄 답(`{models}` 또는 `{failed}`)을 짓는다.
    pub fn run(self) -> Value {
        let (k, v) = outcome(fetch(&self.base_url, &self.key));
        json!({ k: v })
    }
}

fn agent(https_only: bool, time: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .https_only(https_only)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(time))
            .build(),
    )
}

/// `base_url` 은 [`crate::turn_secrets::combo_base_url_ok`] 를 지난 것이다.
pub fn fetch(base_url: &str, key: &str) -> Result<Vec<String>, &'static str> {
    fetch_with(&agent(true, TIME_MAX), base_url, key)
}

fn code_of(e: &ureq::Error) -> &'static str {
    match e {
        ureq::Error::Timeout(_) => TIMEOUT,
        ureq::Error::BodyExceedsLimit(_) => TOO_LARGE,
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => TIMEOUT,
        _ => UNREACHABLE,
    }
}

fn fetch_with(a: &ureq::Agent, base_url: &str, key: &str) -> Result<Vec<String>, &'static str> {
    let mut auth =
        ureq::http::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| UNAUTHORIZED)?;
    auth.set_sensitive(true);
    let mut res = a
        .get(format!("{base_url}{LIST_PATH}"))
        .header("authorization", auth)
        .header("anthropic-version", "2023-06-01")
        .header("accept", "application/json")
        .call()
        .map_err(|e| code_of(&e))?;
    match res.status().as_u16() {
        200 => {}
        300..=399 => return Err(REDIRECT),
        401 | 403 => return Err(UNAUTHORIZED),
        404 | 405 | 501 => return Err(NO_ROUTE),
        _ => return Err(UNREACHABLE),
    }
    // 상한은 적힌 길이가 아니라 실제로 읽은 양으로 센다. 압축은 청하지도 풀지도 않는다(ureq 의 그 기능을 켜지 않았다).
    let body = res
        .body_mut()
        .with_config()
        .limit(BODY_MAX)
        .read_to_vec()
        .map_err(|e| code_of(&e))?;
    names(&body, key).ok_or(BAD_SHAPE)
}

/// `{data: [{id}]}` 의 이름들 — 겹침·규칙 밖·키가 든 이름은 버리고 [`LIST_MAX`] 개까지. 남는 이름이 없으면 `None`.
fn names(body: &[u8], key: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let mut seen = HashSet::new();
    let out: Vec<String> = v
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(|m| m.get("id")?.as_str())
        .filter(|m| list_name_ok(m) && !m.contains(key) && seen.insert(*m))
        .take(LIST_MAX)
        .map(str::to_owned)
        .collect();
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{Arc, Mutex};

    const KEY: &str = "sk-test-0123456789";

    /// 답 하나를 되풀이하는 HTTP 서버 — (주소, 받은 요청들).
    fn serve(reply: Vec<u8>, wait: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for c in l.incoming() {
                let mut c = c.unwrap();
                let mut buf = Vec::new();
                let mut b = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut b) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                        _ => break,
                    }
                }
                log.lock().unwrap().push(String::from_utf8(buf).unwrap());
                std::thread::sleep(wait);
                let _ = c.write_all(&reply);
            }
        });
        (base, seen)
    }

    fn reply(status: &str, extra: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn get(base: &str) -> Result<Vec<String>, &'static str> {
        fetch_with(&agent(false, Duration::from_secs(5)), base, KEY)
    }

    #[test]
    fn asks_one_fixed_path_with_the_key_in_one_header() {
        let body = json!({"data": [
            {"id": "m-1"}, {"id": "org/m-2", "x": 1}, {"id": "m-1"}, {"id": "-p"}, {"id": "a b"},
            {"id": format!("echo-{KEY}")}, {"id": 3}, {"name": "no-id"}],
            "has_more": true, "next": "https://elsewhere.example.com/"});
        let (base, seen) = serve(reply("200 OK", "", &body.to_string()), Duration::ZERO);
        assert_eq!(
            get(&format!("{base}/team/a")),
            Ok(vec!["m-1".to_string(), "org/m-2".to_string()])
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("GET /team/a/v1/models?limit=1000 HTTP/1.1\r\n"));
        assert_eq!(seen[0].matches(KEY).count(), 1);
        assert!(seen[0].contains(&format!("authorization: Bearer {KEY}\r\n")));
        assert!(!seen[0].to_ascii_lowercase().contains("accept-encoding"));
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let (there, reached) = serve(
            reply("200 OK", "", r#"{"data":[{"id":"m"}]}"#),
            Duration::ZERO,
        );
        for status in ["301 Moved", "302 Found", "307 Temporary", "308 Permanent"] {
            let to = format!("location: {there}/v1/models\r\n");
            let (base, _) = serve(reply(status, &to, ""), Duration::ZERO);
            assert_eq!(get(&base), Err(REDIRECT), "{status}");
        }
        assert!(reached.lock().unwrap().is_empty());
    }

    #[test]
    fn every_failure_is_a_fixed_code() {
        let leak = format!("{{\"error\":\"bad key {KEY}\"}}");
        for (status, body, code) in [
            ("401 Unauthorized", leak.as_str(), UNAUTHORIZED),
            ("403 Forbidden", "", UNAUTHORIZED),
            ("404 Not Found", "", NO_ROUTE),
            ("429 Too Many", "", UNREACHABLE),
            ("500 Oops", leak.as_str(), UNREACHABLE),
            ("200 OK", "<html>", BAD_SHAPE),
            ("200 OK", r#"{"models":["m"]}"#, BAD_SHAPE),
            ("200 OK", r#"{"data":[]}"#, BAD_SHAPE),
        ] {
            let (base, _) = serve(reply(status, "", body), Duration::ZERO);
            assert_eq!(get(&base), Err(code), "{status} {body}");
        }
        // 닫힌 포트.
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let gone = format!("http://{}", l.local_addr().unwrap());
        drop(l);
        assert_eq!(get(&gone), Err(UNREACHABLE));
        // `https` 만 부른다.
        assert_eq!(fetch(&gone, KEY), Err(UNREACHABLE));
    }

    #[test]
    fn size_is_counted_as_read_and_time_is_capped() {
        // 길이를 적지 않은 답 — 연결이 닫힐 때까지 읽는다.
        let mut big = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_vec();
        big.resize(big.len() + BODY_MAX as usize + 10, b' ');
        let (base, _) = serve(big, Duration::ZERO);
        assert_eq!(get(&base), Err(TOO_LARGE));

        let (base, _) = serve(reply("200 OK", "", "{}"), Duration::from_secs(3));
        let a = agent(false, Duration::from_millis(200));
        assert_eq!(fetch_with(&a, &base, KEY), Err(TIMEOUT));
    }

    #[test]
    fn a_register_ask_rechecks_the_address_and_never_echoes_input() {
        let ok = json!({"baseUrl": "https://gw.example.com/a/", "key": format!(" {KEY}\n")});
        let r = Register::read(Some(&ok)).ok().unwrap();
        assert_eq!(
            (r.base_url.as_str(), r.key.as_str()),
            ("https://gw.example.com/a", KEY)
        );
        for (k, bad) in [
            ("baseUrl", json!("http://gw.example.com")),
            ("baseUrl", json!("https://u:pw@gw.example.com")),
            ("baseUrl", json!("https://gw.example.com/?q=1")),
            ("baseUrl", Value::Null),
            ("key", json!("  ")),
            ("key", json!(7)),
            ("key", json!("k".repeat(REGISTER_KEY_MAX + 1))),
        ] {
            let mut v = ok.clone();
            v[k] = bad;
            let e = Register::read(Some(&v)).err().expect(k);
            assert!(!e.contains(KEY) && !e.contains("example.com"), "{e}");
        }
        assert!(Register::read(None).is_err());
    }

    #[test]
    fn only_an_asked_key_answer_is_read() {
        let v64 = base64::engine::general_purpose::STANDARD.encode(format!("{KEY}\n"));
        let ok = json!({"modelsAsk": "A1", "kind": "key", "baseUrl": "https://gw.example.com/a/",
            "env": {"MAX_THINKING_TOKENS": "1"}, "valueBase64": v64});
        let a = Ask::read(200, &ok.to_string()).unwrap();
        assert_eq!(
            (a.id.as_str(), a.base_url.as_str(), a.key.as_str()),
            ("A1", "https://gw.example.com/a", KEY)
        );
        let sent = Value::Object(a.report(Err(TIMEOUT))).to_string();
        assert_eq!(sent, r#"{"askId":"A1","failed":"timeout"}"#);
        assert!(Ask::read(403, &ok.to_string()).is_none());
        for (k, bad) in [
            ("modelsAsk", Value::Null),
            ("kind", json!("pool")),
            ("baseUrl", json!("http://gw.example.com")),
            ("baseUrl", json!("https://u@gw.example.com")),
            ("valueBase64", json!("")),
        ] {
            let mut v = ok.clone();
            v[k] = bad;
            assert!(Ask::read(200, &v.to_string()).is_none(), "{k}");
        }
    }
}
