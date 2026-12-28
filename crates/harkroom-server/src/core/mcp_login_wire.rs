//! 서버가 맡는 MCP 로그인이 공급자에게 보내는 요청과 답 읽기. 주소는 공급자 표([`super::mcp_login_provider`])의 것만 받고,
//! 리다이렉트는 따라가지 않는다(3xx 는 「확인 못 함」). 요청·답의 값은 로그·오류에 싣지 않는다.
use super::mcp_login_provider::{Provider, Revoke};
use super::mcp_login_store::{Issued, Token};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use serde_json::Value;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use url::Url;
use zeroize::Zeroizing;

/// 요청 하나의 시한. 갱신 차례의 시한([`super::mcp_login_refresh::CLAIM_SEC`])보다 짧아야 한다.
pub const TIMEOUT: Duration = Duration::from_secs(20);
const BODY_MAX: usize = 256 * 1024;

/// 보낼 요청. `Debug` 는 주소만 보인다.
pub struct Call {
    pub url: Url,
    pub bearer: Option<Token>,
    pub content_type: &'static str,
    pub body: Zeroizing<String>,
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Call({})", self.url)
    }
}

/// 상태와 본문. 닿지 못했거나 시한을 넘기면 `None`.
pub type Reply = Option<(u16, Zeroizing<Vec<u8>>)>;
/// 보내는 함수 — 시험은 가짜 공급자를 끼운다.
pub type Wire = Arc<dyn Fn(Call) -> Pin<Box<dyn Future<Output = Reply> + Send>> + Send + Sync>;

/// 진짜 공급자로 보낸다(TLS 는 공개 루트로 검증).
pub fn real() -> Wire {
    let client = crate::avcs_http::client();
    Arc::new(move |call: Call| {
        let client = client.clone();
        Box::pin(async move {
            let mut req = hyper::Request::post(call.url.as_str())
                .header("content-type", call.content_type)
                .header("accept", "application/json, text/event-stream")
                .header("user-agent", "Harkroom");
            if let Some(t) = &call.bearer {
                let v = Zeroizing::new(format!("Bearer {}", t.expose()));
                let mut v = hyper::header::HeaderValue::from_str(&v).ok()?;
                v.set_sensitive(true);
                req = req.header("authorization", v);
            }
            let req = req
                .body(Full::new(Bytes::copy_from_slice(call.body.as_bytes())))
                .ok()?;
            tokio::time::timeout(TIMEOUT, async {
                let res = client.request(req).await.ok()?;
                let status = res.status().as_u16();
                let body = Limited::new(res.into_body(), BODY_MAX)
                    .collect()
                    .await
                    .ok()?
                    .to_bytes();
                Some((status, Zeroizing::new(body.to_vec())))
            })
            .await
            .ok()?
        })
    })
}

/// 폼 요청. 주소는 표의 상수만 받는다(`'static`) — 밖에서 온 주소는 호스트가 맞아도 여기에 들어오지 못한다.
pub async fn form(
    w: &Wire,
    p: &Provider,
    url: &'static str,
    bearer: Option<Token>,
    fields: &[(&str, &str)],
) -> Reply {
    let url = p.accept(url)?;
    let body = {
        let mut s = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in fields {
            s.append_pair(k, v);
        }
        Zeroizing::new(s.finish())
    };
    w(Call {
        url,
        bearer,
        content_type: "application/x-www-form-urlencoded",
        body,
    })
    .await
}

pub async fn json(
    w: &Wire,
    p: &Provider,
    url: &'static str,
    bearer: Option<Token>,
    body: &Value,
) -> Reply {
    w(Call {
        url: p.accept(url)?,
        bearer,
        content_type: "application/json",
        body: Zeroizing::new(body.to_string()),
    })
    .await
}

/// 토큰 요청의 결말.
#[derive(Debug)]
pub enum Grant {
    Issued(Box<Issued>),
    /// 공급자가 이 갱신용 토큰·코드를 거절했다 — 다시 로그인해야 한다.
    Refused,
    /// 시간 초과·429·5xx·모르는 답 — 토큰이 죽었는지 알 수 없다.
    Unsure,
}

/// 공급자가 준 수명의 상한 — 더 큰 값은 이만큼으로 자른다. 0·음수는 「모름」이다.
const LIFE_MAX_SEC: f64 = 90.0 * 86_400.0;

fn secs(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_f64)
        .filter(|s| *s >= 1.0)
        .map(|s| s.min(LIFE_MAX_SEC) as i64)
}

fn text(b: &Value, k: &str) -> Option<Token> {
    b.get(k)
        .and_then(Value::as_str)
        .and_then(|s| Token::new(s.to_owned()))
}

/// 토큰 답 읽기. slack 은 거절도 200 에 `ok:false` 로 준다.
pub fn grant_of(r: &Reply) -> Grant {
    let Some((status, body)) = r else {
        return Grant::Unsure;
    };
    let Ok(b) = serde_json::from_slice::<Value>(body) else {
        return Grant::Unsure;
    };
    if (200..300).contains(status)
        && b.get("ok") != Some(&Value::Bool(false))
        && let Some(access) = text(&b, "access_token")
    {
        return Grant::Issued(Box::new(Issued {
            access,
            access_life_sec: secs(b.get("expires_in")),
            refresh: text(&b, "refresh_token"),
            refresh_life_sec: secs(b.get("refresh_token_expires_in")),
        }));
    }
    let refused = matches!(
        b.get("error").and_then(Value::as_str),
        Some("invalid_grant" | "invalid_refresh_token")
    );
    // 429·5xx 는 본문이 무엇이든 거절로 읽지 않는다.
    if refused && *status != 429 && *status < 500 {
        Grant::Refused
    } else {
        Grant::Unsure
    }
}

/// 취소 요청의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// 공급자가 취소했거나 이미 죽은 토큰이라고 답했다.
    Done,
    /// 이 토큰의 취소를 받아 주지 않는다.
    Refused,
    Unsure,
}

pub async fn revoke(
    w: &Wire,
    p: &Provider,
    token: &Token,
    client: (&str, Option<&Token>),
    is_refresh: bool,
) -> Revoked {
    let r = match p.revoke {
        Revoke::Bearer(u) => form(w, p, u, Some(token.clone()), &[]).await,
        Revoke::Form(u) => {
            let hint = if is_refresh {
                "refresh_token"
            } else {
                "access_token"
            };
            let mut f = vec![
                ("token", token.expose()),
                ("token_type_hint", hint),
                ("client_id", client.0),
            ];
            if let Some(s) = client.1 {
                f.push(("client_secret", s.expose()));
            }
            form(w, p, u, None, &f).await
        }
    };
    revoked_of(p, &r)
}

fn revoked_of(p: &Provider, r: &Reply) -> Revoked {
    let Some((status, body)) = r else {
        return Revoked::Unsure;
    };
    if *status == 429 || *status >= 500 {
        return Revoked::Unsure;
    }
    match p.revoke {
        Revoke::Bearer(_) => {
            let Ok(b) = serde_json::from_slice::<Value>(body) else {
                return Revoked::Unsure;
            };
            // `revoked:false` 는 취소하지 않았다는 답이다.
            if b.get("ok") == Some(&Value::Bool(true)) {
                return if b.get("revoked") == Some(&Value::Bool(false)) {
                    Revoked::Refused
                } else {
                    Revoked::Done
                };
            }
            match b.get("error").and_then(Value::as_str) {
                Some("token_revoked" | "token_expired") => Revoked::Done,
                Some("ratelimited" | "internal_error" | "fatal_error" | "service_unavailable")
                | None => Revoked::Unsure,
                Some(_) => Revoked::Refused,
            }
        }
        // RFC 7009 — 200 이면 끝났다(모르는 토큰도 200).
        Revoke::Form(_) if *status == 200 => Revoked::Done,
        Revoke::Form(_) if (400..500).contains(status) => Revoked::Refused,
        Revoke::Form(_) => Revoked::Unsure,
    }
}

#[cfg(test)]
mod tests {
    use super::super::mcp_login_provider::{JIRA, SLACK};
    use super::*;

    fn r(status: u16, body: &str) -> Reply {
        Some((status, Zeroizing::new(body.as_bytes().to_vec())))
    }

    #[test]
    fn only_a_named_refusal_means_login_again() {
        for (status, body) in [(400, "invalid_grant"), (200, "invalid_refresh_token")] {
            let b = format!("{{\"ok\":false,\"error\":\"{body}\"}}");
            assert!(matches!(grant_of(&r(status, &b)), Grant::Refused), "{body}");
        }
        for reply in [
            None,
            r(500, "{\"error\":\"invalid_grant\"}"),
            r(429, "{\"error\":\"invalid_grant\"}"),
            r(302, ""),
            r(400, "{\"error\":\"invalid_client\"}"),
            r(200, "{\"ok\":false,\"error\":\"ratelimited\"}"),
            r(200, "{\"ok\":false,\"access_token\":\"x\"}"),
            r(200, "{}"),
            r(200, "<html>"),
        ] {
            assert!(matches!(grant_of(&reply), Grant::Unsure));
        }
        let Grant::Issued(i) = grant_of(&r(
            200,
            "{\"access_token\":\"A\",\"refresh_token\":\"R\",\"expires_in\":43200}",
        )) else {
            panic!("issued");
        };
        assert_eq!((i.access_life_sec, i.refresh_life_sec), (Some(43200), None));
        for (raw, want) in [
            ("0", None),
            ("-5", None),
            ("1e300", Some(7_776_000)),
            ("\"60\"", None),
        ] {
            let b: Value = serde_json::from_str(raw).unwrap();
            assert_eq!(secs(Some(&b)), want, "{raw}");
        }
    }

    #[test]
    fn revoke_answers() {
        for (p, reply, want) in [
            (
                &SLACK,
                r(200, "{\"ok\":true,\"revoked\":true}"),
                Revoked::Done,
            ),
            (
                &SLACK,
                r(200, "{\"ok\":true,\"revoked\":false}"),
                Revoked::Refused,
            ),
            (
                &SLACK,
                r(200, "{\"ok\":false,\"error\":\"token_revoked\"}"),
                Revoked::Done,
            ),
            (
                &SLACK,
                r(200, "{\"ok\":false,\"error\":\"not_allowed_token_type\"}"),
                Revoked::Refused,
            ),
            (
                &SLACK,
                r(200, "{\"ok\":false,\"error\":\"ratelimited\"}"),
                Revoked::Unsure,
            ),
            (&SLACK, r(503, "{\"ok\":true}"), Revoked::Unsure),
            (&JIRA, r(200, ""), Revoked::Done),
            (&JIRA, r(400, "{}"), Revoked::Refused),
            (&JIRA, r(302, ""), Revoked::Unsure),
            (&JIRA, None, Revoked::Unsure),
        ] {
            assert_eq!(revoked_of(p, &reply), want, "{} {reply:?}", p.key);
        }
    }
}
